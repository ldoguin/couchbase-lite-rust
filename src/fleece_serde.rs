// Serde support for Fleece values and documents
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//

//! Serde integration (feature `serde`).
//!
//! * [`to_fleece`] serializes any `T: Serialize` straight into Fleece with an [`Encoder`],
//!   without a JSON round trip.
//! * [`from_value`] deserializes any `T: DeserializeOwned` from a Fleece [`Value`],
//!   [`Dict`] or [`Array`].
//! * [`Document::properties_as`], [`Document::set_properties_from`] and
//!   [`Document::from_serializable`] apply both to document properties.
//! * `Value`, `Dict` and `Array` implement `Serialize`, so they convert into any serde format
//!   (for instance `serde_json::to_value(doc.properties())`).
//!
//! Enums use serde's externally tagged representation (the same as `serde_json`).
//!
//! Couchbase Lite's special dictionaries have dedicated types:
//! * [`crate::BlobRef`] for blob properties (`{"@type":"blob", "digest":…}`).
//! * [`Encrypted<T>`] (enterprise) for properties encrypted by the replicator
//!   (`{"@type":"encryptable", "value":…}`).

use crate::{Array, Dict, Document, MutableArray, Encoder, Fleece, MutableDict, Value, ValueType};

use serde::de::{
    self, Deserialize, DeserializeSeed, EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor,
    value::BorrowedStrDeserializer,
};
use serde::ser::{self, Serialize, SerializeMap, SerializeSeq};
use std::fmt;

//////// ERROR

/// Error returned by the serde layer.
#[derive(Debug)]
pub enum SerdeError {
    /// Message produced by serde or by this module (type mismatch, unsupported value, ...).
    Message(String),
    /// Error reported by Couchbase Lite or Fleece.
    Fleece(crate::Error),
    /// The value references a blob whose content is not stored in the database.
    MissingBlob(crate::blob::BlobReference),
}

impl fmt::Display for SerdeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(m) => f.write_str(m),
            Self::Fleece(e) => write!(f, "Couchbase Lite error: {e}"),
            Self::MissingBlob(r) => write!(
                f,
                "blob at `{}` ({}) is not stored in the database",
                r.path, r.digest
            ),
        }
    }
}

impl std::error::Error for SerdeError {}

impl ser::Error for SerdeError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self::Message(msg.to_string())
    }
}

impl de::Error for SerdeError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self::Message(msg.to_string())
    }
}

impl From<crate::Error> for SerdeError {
    fn from(e: crate::Error) -> Self {
        Self::Fleece(e)
    }
}

impl SerdeError {
    /// Whether the save was refused because the document changed in the database since it was
    /// loaded (or, for an insert, because it already exists).
    pub fn is_conflict(&self) -> bool {
        self.is_cbl_error(crate::CouchbaseLiteError::Conflict)
    }

    /// Whether the document doesn't exist.
    pub fn is_not_found(&self) -> bool {
        self.is_cbl_error(crate::CouchbaseLiteError::NotFound)
    }

    fn is_cbl_error(&self, wanted: crate::CouchbaseLiteError) -> bool {
        matches!(self, Self::Fleece(e) if e.code == crate::ErrorCode::CouchbaseLite(wanted))
    }
}

pub type SerdeResult<T> = std::result::Result<T, SerdeError>;

//////// PUBLIC API

/// Serializes `value` into a new Fleece document.
pub fn to_fleece<T: Serialize + ?Sized>(value: &T) -> SerdeResult<Fleece> {
    let mut encoder = Encoder::new();
    value.serialize(&mut encoder)?;
    Ok(encoder.finish()?)
}

/// Deserializes a `T` from a Fleece value, dict or array.
///
/// Strings, byte slices and map keys are borrowed from the Fleece data, not copied: `T` can have
/// `&'a str` and `&'a [u8]` fields, and then can't outlive the data (the document, row,
/// mutable collection...) it was read from.
pub fn from_value<'a, T: Deserialize<'a>>(value: impl Into<Value<'a>>) -> SerdeResult<T> {
    T::deserialize(ValueDeserializer(value.into()))
}

impl Document {
    /// Deserializes the document's properties into a `T`, which can borrow strings from the
    /// document (`&'a str` fields) and then can't outlive it.
    pub fn properties_as<'a, T: Deserialize<'a>>(&'a self) -> SerdeResult<T> {
        from_value(self.properties())
    }

    /// Replaces the document's properties with `value`, which must serialize to a map
    /// (a struct, a map, ...).
    pub fn set_properties_from<T: Serialize + ?Sized>(&mut self, value: &T) -> SerdeResult<()> {
        let fleece = to_fleece(value)?;
        let root = fleece.root();
        if root.get_type() != ValueType::Dict {
            return Err(SerdeError::Message(format!(
                "document properties must serialize to a map, got {:?}",
                root.get_type()
            )));
        }
        // Deep copy so the properties no longer depend on the encoded Fleece buffer.
        let props = MutableDict::from_dict(&root.as_dict());
        self.set_properties(&props);
        Ok(())
    }

    /// Creates a new document with the given ID, whose properties are `value`.
    pub fn from_serializable<T: Serialize + ?Sized>(id: &str, value: &T) -> SerdeResult<Self> {
        let mut doc = Self::new_with_id(id);
        doc.set_properties_from(value)?;
        Ok(doc)
    }
}

//////// CONVERSIONS INTO A VALUE (for `from_value`)

impl<'a> From<Dict<'a>> for Value<'a> {
    fn from(dict: Dict<'a>) -> Self {
        dict.as_value()
    }
}

impl<'a> From<Array<'a>> for Value<'a> {
    fn from(array: Array<'a>) -> Self {
        array.as_value()
    }
}

impl<'a, 'b> From<&'b Value<'a>> for Value<'a> {
    fn from(value: &'b Value<'a>) -> Self {
        *value
    }
}

impl<'a, 'b> From<&'b Dict<'a>> for Value<'a> {
    fn from(dict: &'b Dict<'a>) -> Self {
        dict.as_value()
    }
}

impl<'a, 'b> From<&'b Array<'a>> for Value<'a> {
    fn from(array: &'b Array<'a>) -> Self {
        array.as_value()
    }
}

impl<'a> From<&'a MutableDict> for Value<'a> {
    fn from(dict: &'a MutableDict) -> Self {
        dict.as_dict().as_value()
    }
}

impl<'a> From<&'a MutableArray> for Value<'a> {
    fn from(array: &'a MutableArray) -> Self {
        array.as_array().as_value()
    }
}

//////// SERIALIZE FLEECE VALUES

impl Serialize for Value<'_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.get_type() {
            ValueType::Undefined | ValueType::Null => serializer.serialize_unit(),
            ValueType::Bool => serializer.serialize_bool(self.as_bool_or_false()),
            ValueType::Number => {
                if !self.is_integer() {
                    serializer.serialize_f64(self.as_f64_or_0())
                } else if self.is_unsigned() {
                    serializer.serialize_u64(self.as_u64_or_0())
                } else {
                    serializer.serialize_i64(self.as_i64_or_0())
                }
            }
            ValueType::String => serializer.serialize_str(self.as_string().unwrap_or_default()),
            ValueType::Data => serializer.serialize_bytes(self.as_data().unwrap_or_default()),
            ValueType::Array => self.as_array().serialize(serializer),
            ValueType::Dict => self.as_dict().serialize(serializer),
        }
    }
}

impl Serialize for Array<'_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.count() as usize))?;
        for item in self.iter() {
            seq.serialize_element(&item)?;
        }
        seq.end()
    }
}

impl Serialize for Dict<'_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.count() as usize))?;
        for (key, value) in self.iter() {
            map.serialize_entry(&key, &value)?;
        }
        map.end()
    }
}

//////// SERIALIZER (Rust -> Fleece)

impl ser::Serializer for &mut Encoder {
    type Ok = ();
    type Error = SerdeError;

    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    fn serialize_bool(self, v: bool) -> SerdeResult<()> {
        Ok(self.write_bool(v)?)
    }
    fn serialize_i8(self, v: i8) -> SerdeResult<()> {
        Ok(self.write_i64(v.into())?)
    }
    fn serialize_i16(self, v: i16) -> SerdeResult<()> {
        Ok(self.write_i64(v.into())?)
    }
    fn serialize_i32(self, v: i32) -> SerdeResult<()> {
        Ok(self.write_i64(v.into())?)
    }
    fn serialize_i64(self, v: i64) -> SerdeResult<()> {
        Ok(self.write_i64(v)?)
    }
    fn serialize_u8(self, v: u8) -> SerdeResult<()> {
        Ok(self.write_u64(v.into())?)
    }
    fn serialize_u16(self, v: u16) -> SerdeResult<()> {
        Ok(self.write_u64(v.into())?)
    }
    fn serialize_u32(self, v: u32) -> SerdeResult<()> {
        Ok(self.write_u64(v.into())?)
    }
    fn serialize_u64(self, v: u64) -> SerdeResult<()> {
        Ok(self.write_u64(v)?)
    }
    fn serialize_f32(self, v: f32) -> SerdeResult<()> {
        Ok(self.write_f32(v)?)
    }
    fn serialize_f64(self, v: f64) -> SerdeResult<()> {
        Ok(self.write_f64(v)?)
    }
    fn serialize_char(self, v: char) -> SerdeResult<()> {
        Ok(self.write_string(v.encode_utf8(&mut [0; 4]))?)
    }
    fn serialize_str(self, v: &str) -> SerdeResult<()> {
        Ok(self.write_string(v)?)
    }
    fn serialize_bytes(self, v: &[u8]) -> SerdeResult<()> {
        Ok(self.write_data(v)?)
    }
    fn serialize_none(self) -> SerdeResult<()> {
        Ok(self.write_null()?)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> SerdeResult<()> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> SerdeResult<()> {
        Ok(self.write_null()?)
    }
    fn serialize_unit_struct(self, _name: &'static str) -> SerdeResult<()> {
        Ok(self.write_null()?)
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> SerdeResult<()> {
        Ok(self.write_string(variant)?)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> SerdeResult<()> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> SerdeResult<()> {
        self.begin_dict(1)?;
        self.write_key(variant)?;
        value.serialize(&mut *self)?;
        Ok(self.end_dict()?)
    }
    fn serialize_seq(self, len: Option<usize>) -> SerdeResult<Self> {
        self.begin_array(len.unwrap_or(0))?;
        Ok(self)
    }
    fn serialize_tuple(self, len: usize) -> SerdeResult<Self> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> SerdeResult<Self> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> SerdeResult<Self> {
        self.begin_dict(1)?;
        self.write_key(variant)?;
        self.begin_array(len)?;
        Ok(self)
    }
    fn serialize_map(self, len: Option<usize>) -> SerdeResult<Self> {
        self.begin_dict(len.unwrap_or(0))?;
        Ok(self)
    }
    fn serialize_struct(self, _name: &'static str, len: usize) -> SerdeResult<Self> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> SerdeResult<Self> {
        self.begin_dict(1)?;
        self.write_key(variant)?;
        self.begin_dict(len)?;
        Ok(self)
    }
}

impl ser::SerializeSeq for &mut Encoder {
    type Ok = ();
    type Error = SerdeError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> SerdeResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> SerdeResult<()> {
        Ok(self.end_array()?)
    }
}

impl ser::SerializeTuple for &mut Encoder {
    type Ok = ();
    type Error = SerdeError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> SerdeResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> SerdeResult<()> {
        Ok(self.end_array()?)
    }
}

impl ser::SerializeTupleStruct for &mut Encoder {
    type Ok = ();
    type Error = SerdeError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> SerdeResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> SerdeResult<()> {
        Ok(self.end_array()?)
    }
}

impl ser::SerializeTupleVariant for &mut Encoder {
    type Ok = ();
    type Error = SerdeError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> SerdeResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> SerdeResult<()> {
        self.end_array()?;
        Ok(self.end_dict()?)
    }
}

impl ser::SerializeMap for &mut Encoder {
    type Ok = ();
    type Error = SerdeError;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> SerdeResult<()> {
        let key = key.serialize(MapKeySerializer)?;
        Ok(self.write_key(&key)?)
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> SerdeResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> SerdeResult<()> {
        Ok(self.end_dict()?)
    }
}

impl ser::SerializeStruct for &mut Encoder {
    type Ok = ();
    type Error = SerdeError;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> SerdeResult<()> {
        self.write_key(key)?;
        value.serialize(&mut **self)
    }
    fn end(self) -> SerdeResult<()> {
        Ok(self.end_dict()?)
    }
}

impl ser::SerializeStructVariant for &mut Encoder {
    type Ok = ();
    type Error = SerdeError;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> SerdeResult<()> {
        self.write_key(key)?;
        value.serialize(&mut **self)
    }
    fn end(self) -> SerdeResult<()> {
        self.end_dict()?;
        Ok(self.end_dict()?)
    }
}

/// Fleece dict keys are strings: accept strings, chars, integers and bools (stringified,
/// like `serde_json` does for integers), and unit enum variants.
struct MapKeySerializer;

fn key_must_be_a_string() -> SerdeError {
    SerdeError::Message("Fleece map keys must be strings".into())
}

impl ser::Serializer for MapKeySerializer {
    type Ok = String;
    type Error = SerdeError;
    type SerializeSeq = ser::Impossible<String, SerdeError>;
    type SerializeTuple = ser::Impossible<String, SerdeError>;
    type SerializeTupleStruct = ser::Impossible<String, SerdeError>;
    type SerializeTupleVariant = ser::Impossible<String, SerdeError>;
    type SerializeMap = ser::Impossible<String, SerdeError>;
    type SerializeStruct = ser::Impossible<String, SerdeError>;
    type SerializeStructVariant = ser::Impossible<String, SerdeError>;

    fn serialize_str(self, v: &str) -> SerdeResult<String> {
        Ok(v.to_owned())
    }
    fn serialize_char(self, v: char) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_bool(self, v: bool) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_i8(self, v: i8) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_i16(self, v: i16) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_i32(self, v: i32) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_i64(self, v: i64) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_u8(self, v: u8) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_u16(self, v: u16) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_u32(self, v: u32) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_u64(self, v: u64) -> SerdeResult<String> {
        Ok(v.to_string())
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> SerdeResult<String> {
        Ok(variant.to_owned())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> SerdeResult<String> {
        value.serialize(self)
    }

    fn serialize_f32(self, _v: f32) -> SerdeResult<String> {
        Err(key_must_be_a_string())
    }
    fn serialize_f64(self, _v: f64) -> SerdeResult<String> {
        Err(key_must_be_a_string())
    }
    fn serialize_bytes(self, _v: &[u8]) -> SerdeResult<String> {
        Err(key_must_be_a_string())
    }
    fn serialize_none(self) -> SerdeResult<String> {
        Err(key_must_be_a_string())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, _value: &T) -> SerdeResult<String> {
        Err(key_must_be_a_string())
    }
    fn serialize_unit(self) -> SerdeResult<String> {
        Err(key_must_be_a_string())
    }
    fn serialize_unit_struct(self, _name: &'static str) -> SerdeResult<String> {
        Err(key_must_be_a_string())
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> SerdeResult<String> {
        Err(key_must_be_a_string())
    }
    fn serialize_seq(self, _len: Option<usize>) -> SerdeResult<Self::SerializeSeq> {
        Err(key_must_be_a_string())
    }
    fn serialize_tuple(self, _len: usize) -> SerdeResult<Self::SerializeTuple> {
        Err(key_must_be_a_string())
    }
    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> SerdeResult<Self::SerializeTupleStruct> {
        Err(key_must_be_a_string())
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> SerdeResult<Self::SerializeTupleVariant> {
        Err(key_must_be_a_string())
    }
    fn serialize_map(self, _len: Option<usize>) -> SerdeResult<Self::SerializeMap> {
        Err(key_must_be_a_string())
    }
    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> SerdeResult<Self::SerializeStruct> {
        Err(key_must_be_a_string())
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> SerdeResult<Self::SerializeStructVariant> {
        Err(key_must_be_a_string())
    }
}

//////// DESERIALIZER (Fleece -> Rust)

/// Deserializes from a Fleece value. Strings, bytes and keys are borrowed from the Fleece data
/// (lifetime `'de`), so `T` can borrow from it too.
struct ValueDeserializer<'de>(Value<'de>);

impl ValueDeserializer<'_> {
    fn type_error(&self, expected: &str) -> SerdeError {
        SerdeError::Message(format!(
            "invalid type: expected {expected}, found Fleece {:?}",
            self.0.get_type()
        ))
    }
}

impl<'de> de::Deserializer<'de> for ValueDeserializer<'de> {
    type Error = SerdeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> SerdeResult<V::Value> {
        let v = self.0;
        match v.get_type() {
            ValueType::Undefined | ValueType::Null => visitor.visit_unit(),
            ValueType::Bool => visitor.visit_bool(v.as_bool_or_false()),
            ValueType::Number => {
                if !v.is_integer() {
                    visitor.visit_f64(v.as_f64_or_0())
                } else if v.is_unsigned() {
                    visitor.visit_u64(v.as_u64_or_0())
                } else {
                    visitor.visit_i64(v.as_i64_or_0())
                }
            }
            ValueType::String => visitor.visit_borrowed_str(v.as_string().unwrap_or_default()),
            ValueType::Data => visitor.visit_borrowed_bytes(v.as_data().unwrap_or_default()),
            ValueType::Array => visitor.visit_seq(ArrayAccess {
                iter: v.as_array().iter(),
            }),
            ValueType::Dict => visitor.visit_map(DictAccess {
                iter: v.as_dict().iter(),
                pending: None,
            }),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> SerdeResult<V::Value> {
        match self.0.get_type() {
            ValueType::Undefined | ValueType::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> SerdeResult<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> SerdeResult<V::Value> {
        match self.0.get_type() {
            // Unit variant: "Variant"
            ValueType::String => visitor.visit_enum(BorrowedStrDeserializer::<SerdeError>::new(
                self.0.as_string().unwrap_or_default(),
            )),
            // Other variants: {"Variant": content}
            ValueType::Dict => {
                let dict = self.0.as_dict();
                if dict.count() != 1 {
                    return Err(SerdeError::Message(
                        "an enum must be a string or a dict with exactly one key".into(),
                    ));
                }
                let (variant, content) = dict.iter().next_ref().expect("one entry");
                visitor.visit_enum(EnumDeserializer { variant, content })
            }
            _ => Err(self.type_error("enum (string or single-key dict)")),
        }
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> SerdeResult<V::Value> {
        match self.0.get_type() {
            ValueType::Data => visitor.visit_borrowed_bytes(self.0.as_data().unwrap_or_default()),
            _ => self.deserialize_any(visitor),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> SerdeResult<V::Value> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> SerdeResult<V::Value> {
        visitor.visit_unit()
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        unit unit_struct seq tuple tuple_struct map struct identifier
    }
}

struct ArrayAccess<'de> {
    iter: crate::ArrayIterator<'de>,
}

impl<'de> SeqAccess<'de> for ArrayAccess<'de> {
    type Error = SerdeError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> SerdeResult<Option<T::Value>> {
        match self.iter.next() {
            Some(v) => seed.deserialize(ValueDeserializer(v)).map(Some),
            None => Ok(None),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.iter.len())
    }
}

struct DictAccess<'de> {
    iter: crate::DictIterator<'de>,
    pending: Option<Value<'de>>,
}

impl<'de> MapAccess<'de> for DictAccess<'de> {
    type Error = SerdeError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> SerdeResult<Option<K::Value>> {
        match self.iter.next_ref() {
            Some((key, value)) => {
                self.pending = Some(value);
                seed.deserialize(MapKeyDeserializer(key)).map(Some)
            }
            None => Ok(None),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> SerdeResult<V::Value> {
        let value = self
            .pending
            .take()
            .ok_or_else(|| SerdeError::Message("value requested before key".into()))?;
        seed.deserialize(ValueDeserializer(value))
    }
}

/// Dict keys are always strings; integer and bool keys were stringified by the serializer,
/// so parse them back when the target type asks for one.
struct MapKeyDeserializer<'de>(&'de str);

macro_rules! parse_key {
    ($($method:ident => $visit:ident : $ty:ty),* $(,)?) => {
        $(
            fn $method<V: Visitor<'de>>(self, visitor: V) -> SerdeResult<V::Value> {
                match self.0.parse::<$ty>() {
                    Ok(v) => visitor.$visit(v),
                    Err(_) => Err(SerdeError::Message(format!(
                        "invalid map key {:?}: expected {}",
                        self.0,
                        stringify!($ty)
                    ))),
                }
            }
        )*
    };
}

impl<'de> de::Deserializer<'de> for MapKeyDeserializer<'de> {
    type Error = SerdeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> SerdeResult<V::Value> {
        visitor.visit_borrowed_str(self.0)
    }

    parse_key! {
        deserialize_bool => visit_bool: bool,
        deserialize_i8 => visit_i8: i8,
        deserialize_i16 => visit_i16: i16,
        deserialize_i32 => visit_i32: i32,
        deserialize_i64 => visit_i64: i64,
        deserialize_u8 => visit_u8: u8,
        deserialize_u16 => visit_u16: u16,
        deserialize_u32 => visit_u32: u32,
        deserialize_u64 => visit_u64: u64,
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> SerdeResult<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> SerdeResult<V::Value> {
        visitor.visit_enum(BorrowedStrDeserializer::<SerdeError>::new(self.0))
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> SerdeResult<V::Value> {
        visitor.visit_some(self)
    }

    serde::forward_to_deserialize_any! {
        i128 u128 f32 f64 char str string bytes byte_buf unit unit_struct seq tuple
        tuple_struct map struct identifier ignored_any
    }
}

struct EnumDeserializer<'de> {
    variant: &'de str,
    content: Value<'de>,
}

impl<'de> EnumAccess<'de> for EnumDeserializer<'de> {
    type Error = SerdeError;
    type Variant = VariantDeserializer<'de>;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> SerdeResult<(V::Value, Self::Variant)> {
        let variant = seed.deserialize(BorrowedStrDeserializer::<SerdeError>::new(self.variant))?;
        Ok((variant, VariantDeserializer(self.content)))
    }
}

struct VariantDeserializer<'de>(Value<'de>);

impl<'de> VariantAccess<'de> for VariantDeserializer<'de> {
    type Error = SerdeError;

    fn unit_variant(self) -> SerdeResult<()> {
        match self.0.get_type() {
            ValueType::Undefined | ValueType::Null => Ok(()),
            _ => Err(ValueDeserializer(self.0).type_error("unit variant")),
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> SerdeResult<T::Value> {
        seed.deserialize(ValueDeserializer(self.0))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> SerdeResult<V::Value> {
        de::Deserializer::deserialize_seq(ValueDeserializer(self.0), visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> SerdeResult<V::Value> {
        de::Deserializer::deserialize_map(ValueDeserializer(self.0), visitor)
    }
}

//////// BLOBS

// `BlobRef` (defined in `blob.rs`) (de)serializes through this representation.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct BlobRepr {
    #[serde(rename = "@type")]
    kind: String,
    digest: String,
    #[serde(default)]
    length: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_type: Option<String>,
}

const BLOB_TYPE: &str = "blob";

impl TryFrom<BlobRepr> for crate::BlobRef {
    type Error = String;
    fn try_from(repr: BlobRepr) -> Result<Self, String> {
        if repr.kind != BLOB_TYPE {
            return Err(format!(
                "expected a blob (\"@type\":\"{BLOB_TYPE}\"), found \"@type\":{:?}",
                repr.kind
            ));
        }
        Ok(Self {
            digest: repr.digest,
            length: repr.length,
            content_type: repr.content_type,
        })
    }
}

impl From<crate::BlobRef> for BlobRepr {
    fn from(blob: crate::BlobRef) -> Self {
        Self {
            kind: BLOB_TYPE.to_owned(),
            digest: blob.digest,
            length: blob.length,
            content_type: blob.content_type,
        }
    }
}

//////// ENCRYPTABLES

/// A document property that the push replicator encrypts with the replicator's property
/// encryptor, and the pull replicator decrypts with its property decryptor
/// (`{"@type":"encryptable", "value":…}`; see [`crate::encryptable::Encryptable`]).
///
/// Locally the value is stored unencrypted. If a pulled property could not be decrypted (no
/// decryptor, or the decryptor skipped it), it stays in the server's `encrypted$<key>` format,
/// which does not deserialize as `Encrypted<T>`.
#[cfg(feature = "enterprise")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Encrypted<T>(pub T);

#[cfg(feature = "enterprise")]
const ENCRYPTABLE_TYPE: &str = "encryptable";

#[cfg(feature = "enterprise")]
impl<T> Encrypted<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

#[cfg(feature = "enterprise")]
impl<T> std::ops::Deref for Encrypted<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

#[cfg(feature = "enterprise")]
impl<T> std::ops::DerefMut for Encrypted<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

#[cfg(feature = "enterprise")]
impl<T> From<T> for Encrypted<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

#[cfg(feature = "enterprise")]
impl<T: Serialize> Serialize for Encrypted<T> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use ser::SerializeStruct;
        let mut s = serializer.serialize_struct("Encryptable", 2)?;
        s.serialize_field("@type", ENCRYPTABLE_TYPE)?;
        s.serialize_field("value", &self.0)?;
        s.end()
    }
}

#[cfg(feature = "enterprise")]
impl<'de, T: de::Deserialize<'de>> de::Deserialize<'de> for Encrypted<T> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Repr<T> {
            #[serde(rename = "@type")]
            kind: String,
            value: T,
        }
        let repr = Repr::<T>::deserialize(deserializer)?;
        if repr.kind != ENCRYPTABLE_TYPE {
            return Err(de::Error::custom(format!(
                "expected an encryptable (\"@type\":\"{ENCRYPTABLE_TYPE}\"), found \"@type\":{:?}",
                repr.kind
            )));
        }
        Ok(Self(repr.value))
    }
}

//////// SAVING SERIALIZED VALUES

impl crate::collection::Collection {
    /// Creates or replaces the document `id` with the properties of `value`, then saves it.
    ///
    /// Every blob reference is checked first: if one points to content that is not in the
    /// database (a [`crate::BlobRef`] from untrusted input or another database), nothing is
    /// saved and [`SerdeError::MissingBlob`] says where it is.
    pub fn save_from<T: Serialize + ?Sized>(&self, id: &str, value: &T) -> SerdeResult<Document> {
        let mut doc = Document::new_with_id(id);
        self.update_from(&mut doc, value)?;
        Ok(doc)
    }

    /// Replaces `doc`'s properties with `value` and saves it, like [`Self::save_from`].
    /// The save fails on conflict if `doc` was changed in the database since it was loaded.
    pub fn update_from<T: Serialize + ?Sized>(
        &self,
        doc: &mut Document,
        value: &T,
    ) -> SerdeResult<()> {
        doc.set_properties_from(value)?;
        self.save_checked(doc, crate::ConcurrencyControl::FailOnConflict)
    }

    /// Saves `doc` after checking that every blob it references is stored in the database.
    pub(crate) fn save_checked(
        &self,
        doc: &mut Document,
        concurrency: crate::ConcurrencyControl,
    ) -> SerdeResult<()> {
        let db = self.database();
        if let Some(missing) = crate::blob::missing_blobs(&db, doc)?.into_iter().next() {
            return Err(SerdeError::MissingBlob(missing));
        }
        self.save_document_with_concurency_control(doc, concurrency)?;
        Ok(())
    }
}
