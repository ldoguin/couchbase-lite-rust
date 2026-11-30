// Fleece API bindings, for Couchbase Lite document properties
//
// Copyright (c) 2020 Couchbase, Inc All rights reserved.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//

use crate::{
    Blob, CblRef, MutableArray, MutableDict, Timestamp,
    slice::{NULL_SLICE, from_bytes, from_str},
    error::{Error, Result},
    c_api::{
        FLArray, FLArrayIterator, FLArrayIterator_Begin, FLArrayIterator_GetCount,
        FLArrayIterator_GetValue, FLArrayIterator_GetValueAt, FLArrayIterator_Next, FLArray_Count,
        FLArray_Get, FLArray_IsEmpty, FLDict, FLDictIterator, FLDictIterator_Begin,
        FLDictIterator_GetCount, FLDictIterator_GetKeyString, FLDictIterator_GetValue,
        FLDictIterator_Next, FLDictKey, FLDictKey_GetString, FLDictKey_Init, FLDict_Count,
        FLDict_Get, FLDict_GetWithKey, FLDict_IsBlob, FLDict_IsEmpty, FLDoc, FLDoc_FromJSON,
        FLDoc_FromResultData, FLDoc_GetData, FLDoc_GetRoot, FLDoc_Release, FLDoc_Retain, FLError,
        FLError_kFLInvalidData, FLSlice_Copy, FLValue, FLValue_AsArray, FLValue_AsBool,
        FLValue_AsData, FLValue_AsDict, FLValue_AsDouble, FLValue_AsFloat, FLValue_AsInt,
        FLValue_AsString, FLValue_AsTimestamp, FLValue_AsUnsigned, FLValue_GetType,
        FLValue_IsEqual, FLValue_IsInteger, FLValue_IsUnsigned, FLValue_IsDouble,
        FLValue_IsMutable, FLValue_ToJSON, _FLValue, FLValue_FindDoc, FLDictIterator_End,
    },
};
#[cfg(feature = "enterprise")]
use crate::{
    c_api::{CBLEncryptable, FLDict_GetEncryptableValue, FLDict_IsEncryptableValue},
    encryptable::Encryptable,
};

use enum_primitive::FromPrimitive;
use std::collections::HashSet;
use std::fmt;
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::ptr;
use std::str;
use crate::retain;

//////// CONTAINER

pub enum Trust {
    Untrusted,
    Trusted,
}

/// Equivalent to FLDoc
pub struct Fleece {
    pub(crate) cbl_ref: FLDoc,
}

impl CblRef for Fleece {
    type Output = FLDoc;
    fn get_ref(&self) -> Self::Output {
        self.cbl_ref
    }
}

impl Fleece {
    pub fn parse(data: &[u8], trust: Trust) -> Result<Self> {
        unsafe {
            let copied = FLSlice_Copy(from_bytes(data).get_ref());
            let doc = FLDoc_FromResultData(
                copied,
                (trust as u32).try_into().unwrap(),
                ptr::null_mut(),
                NULL_SLICE,
            );
            if doc.is_null() {
                return Err(Error::fleece_error(FLError_kFLInvalidData));
            }
            Ok(Self { cbl_ref: doc })
        }
    }

    pub fn parse_json(json: &str) -> Result<Self> {
        unsafe {
            let mut error: FLError = 0;
            let doc = FLDoc_FromJSON(from_str(json).get_ref(), &mut error);
            if doc.is_null() {
                return Err(Error::fleece_error(error));
            }
            Ok(Self { cbl_ref: doc })
        }
    }

    /// The root value. It borrows this document: it can't outlive it.
    pub fn root(&self) -> Value<'_> {
        unsafe { Value::wrap(FLDoc_GetRoot(self.get_ref()), self) }
    }

    pub fn as_shared_key() {
        todo!("To be implemented when needed")
    }

    pub fn as_array(&self) -> Array<'_> {
        self.root().as_array()
    }

    pub fn as_dict(&self) -> Dict<'_> {
        self.root().as_dict()
    }

    pub fn data(&self) -> &[u8] {
        unsafe { FLDoc_GetData(self.get_ref()).as_byte_array().unwrap() }
    }

    pub fn wrap(doc: FLDoc) -> Self {
        Self {
            cbl_ref: unsafe { retain(doc) },
        }
    }
}

impl Drop for Fleece {
    fn drop(&mut self) {
        unsafe {
            FLDoc_Release(self.get_ref());
        }
    }
}

impl Clone for Fleece {
    fn clone(&self) -> Self {
        unsafe {
            Self {
                cbl_ref: FLDoc_Retain(self.get_ref()),
            }
        }
    }
}

//////// VALUE

enum_from_primitive! {
    #[derive(Debug, PartialEq, Eq, Clone, Copy)]
    pub enum ValueType {
        Undefined = -1,  // Type of a NULL pointer, i.e. no such value, like JSON `undefined`
        Null = 0,        // Equivalent to a JSON 'null'
        Bool,            // A `true` or `false` value
        Number,          // A numeric value, either integer or floating-point
        String,          // A string
        Data,            // Binary data (no JSON equivalent)
        Array,           // An array of values
        Dict             // A mapping of strings to values
    }
}

/** A trait for Value, Array and Dict. */
pub trait FleeceReference:
    Default + PartialEq + Eq + std::ops::Not + fmt::Debug + fmt::Display
{
    fn _fleece_ref(&self) -> FLValue; // not for public consumption

    /// This value as a Value, borrowing from self.
    fn as_value(&self) -> Value<'_> {
        Value::wrap(self._fleece_ref(), self)
    }

    fn to_json(&self) -> String {
        unsafe { FLValue_ToJSON(self._fleece_ref()).to_string().unwrap() }
    }

    // Blob accessors:

    fn is_blob(&self) -> bool {
        unsafe { FLDict_IsBlob(FLValue_AsDict(self._fleece_ref())) }
    }

    fn as_blob(&self) -> Option<Blob> {
        Blob::from_value(self)
    }
}

/** A Fleece value. It could be any type, including Undefined (empty).

The lifetime `'a` is the lifetime of the data the value points into (a document, a result
row, a mutable collection...): a `Value` can't outlive it, nor be used while it is mutated. */
#[derive(Clone, Copy)]
pub struct Value<'a> {
    pub(crate) cbl_ref: FLValue,
    owner: PhantomData<&'a ()>,
}

impl CblRef for Value<'_> {
    type Output = FLValue;
    fn get_ref(&self) -> Self::Output {
        self.cbl_ref
    }
}

impl Value<'static> {
    pub const UNDEFINED: Self = Self {
        cbl_ref: ptr::null(),
        owner: PhantomData,
    };
}

impl<'a> Value<'a> {
    /// A value that lives as long as `_owner` is borrowed.
    pub(crate) const fn wrap<T: ?Sized>(value: FLValue, _owner: &'a T) -> Self {
        Self {
            cbl_ref: value,
            owner: PhantomData,
        }
    }

    /// A value whose lifetime is chosen by the caller.
    ///
    /// # Safety
    /// alue must stay valid, unmodified, for the whole of 'a.
    pub(crate) const unsafe fn from_raw(value: FLValue) -> Self {
        Self {
            cbl_ref: value,
            owner: PhantomData,
        }
    }

    pub fn get_type(&self) -> ValueType {
        unsafe { ValueType::from_i32(FLValue_GetType(self.get_ref())).unwrap() }
    }

    pub fn is_type(&self, t: ValueType) -> bool {
        self.get_type() == t
    }

    pub fn is_number(&self) -> bool {
        self.is_type(ValueType::Number)
    }

    pub fn is_integer(&self) -> bool {
        unsafe { FLValue_IsInteger(self.get_ref()) }
    }

    pub fn is_unsigned(&self) -> bool {
        unsafe { FLValue_IsUnsigned(self.get_ref()) }
    }

    pub fn is_double(&self) -> bool {
        unsafe { FLValue_IsDouble(self.get_ref()) }
    }

    pub fn is_mutable(&self) -> bool {
        unsafe { FLValue_IsMutable(self.get_ref()) }
    }

    #[cfg(feature = "enterprise")]
    pub fn is_encryptable(&self) -> bool {
        unsafe { FLDict_IsEncryptableValue(FLValue_AsDict(self.get_ref())) }
    }

    pub fn as_i64(&self) -> Option<i64> {
        if self.is_integer() {
            Some(self.as_i64_or_0())
        } else {
            None
        }
    }
    pub fn as_u64(&self) -> Option<u64> {
        if self.is_integer() {
            Some(self.as_u64_or_0())
        } else {
            None
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        if self.is_number() {
            Some(self.as_f64_or_0())
        } else {
            None
        }
    }
    pub fn as_f32(&self) -> Option<f32> {
        if self.is_number() {
            Some(self.as_f32_or_0())
        } else {
            None
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        if self.is_type(ValueType::Bool) {
            Some(self.as_bool_or_false())
        } else {
            None
        }
    }

    pub fn as_i64_or_0(&self) -> i64 {
        unsafe { FLValue_AsInt(self.get_ref()) }
    }
    pub fn as_u64_or_0(&self) -> u64 {
        unsafe { FLValue_AsUnsigned(self.get_ref()) }
    }
    pub fn as_f64_or_0(&self) -> f64 {
        unsafe { FLValue_AsDouble(self.get_ref()) }
    }
    pub fn as_f32_or_0(&self) -> f32 {
        unsafe { FLValue_AsFloat(self.get_ref()) }
    }
    pub fn as_bool_or_false(&self) -> bool {
        unsafe { FLValue_AsBool(self.get_ref()) }
    }

    pub fn as_timestamp(&self) -> Option<Timestamp> {
        unsafe {
            let t = FLValue_AsTimestamp(self.get_ref());
            if t == 0 {
                return None;
            }
            Some(Timestamp::new(t))
        }
    }

    /// The string, borrowed from the data the value points into (not from this Value).
    pub fn as_string(&self) -> Option<&'a str> {
        unsafe { FLValue_AsString(self.get_ref()).as_str() }
    }

    /// The binary data, borrowed from the data the value points into.
    pub fn as_data(&self) -> Option<&'a [u8]> {
        unsafe { FLValue_AsData(self.get_ref()).as_byte_array() }
    }

    pub fn as_array(&self) -> Array<'a> {
        unsafe { Array::from_raw(FLValue_AsArray(self.get_ref())) }
    }

    pub fn as_dict(&self) -> Dict<'a> {
        unsafe { Dict::from_raw(FLValue_AsDict(self.get_ref())) }
    }

    /// The `Encryptable` behind this value, or `None` if the value isn't one *that Couchbase
    /// Lite has loaded*: a plain value, or an encryptable in a document that hasn't been saved or
    /// loaded from the database yet (`is_encryptable` can be true there, but there is no object to
    /// return until the document has gone through the database).
    #[cfg(feature = "enterprise")]
    pub fn get_encryptable_value(&self) -> Option<Encryptable> {
        self.as_dict().get_encryptable_value()
    }

    pub fn find_doc(&self) -> Option<Fleece> {
        let doc = unsafe { FLValue_FindDoc(self.get_ref()) };
        if doc.is_null() {
            return None;
        }
        Some(Fleece::wrap(doc))
    }
}

impl FleeceReference for Value<'_> {
    fn _fleece_ref(&self) -> FLValue {
        self.get_ref()
    }
}

impl Default for Value<'_> {
    fn default() -> Self {
        Value::UNDEFINED
    }
}

impl PartialEq for Value<'_> {
    fn eq(&self, other: &Self) -> bool {
        unsafe { FLValue_IsEqual(self.get_ref(), other.get_ref()) }
    }
}

impl Eq for Value<'_> {}

impl std::ops::Not for Value<'_> {
    type Output = bool;
    fn not(self) -> bool {
        self.get_ref().is_null()
    }
}

impl fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Value")
            .field("type", &self.get_type())
            .finish()
    }
}

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_json())
    }
}

//////// ARRAY

/** A Fleece array value. */
#[derive(Clone, Copy)]
pub struct Array<'a> {
    pub(crate) cbl_ref: FLArray,
    owner: PhantomData<&'a ()>,
}

impl CblRef for Array<'_> {
    type Output = FLArray;
    fn get_ref(&self) -> Self::Output {
        self.cbl_ref
    }
}

impl<'a> Array<'a> {
    /// An array that lives as long as `_owner` is borrowed.
    pub(crate) const fn wrap<T: ?Sized>(array: FLArray, _owner: &'a T) -> Self {
        Self {
            cbl_ref: array,
            owner: PhantomData,
        }
    }

    /// # Safety
    /// rray must stay valid, unmodified, for the whole of 'a.
    pub(crate) const unsafe fn from_raw(array: FLArray) -> Self {
        Self {
            cbl_ref: array,
            owner: PhantomData,
        }
    }

    pub fn as_value(&self) -> Value<'a> {
        unsafe { Value::from_raw(self.get_ref().cast::<_FLValue>()) }
    }

    pub fn count(&self) -> u32 {
        unsafe { FLArray_Count(self.get_ref()) }
    }
    pub fn empty(&self) -> bool {
        unsafe { FLArray_IsEmpty(self.get_ref()) }
    }

    pub fn get(&self, index: u32) -> Value<'a> {
        unsafe { Value::from_raw(FLArray_Get(self.get_ref(), index)) }
    }

    pub fn iter(&self) -> ArrayIterator<'a> {
        unsafe {
            let mut i = MaybeUninit::<FLArrayIterator>::uninit();
            FLArrayIterator_Begin(self.get_ref(), i.as_mut_ptr());
            ArrayIterator {
                innards: i.assume_init(),
                len: self.count() as usize,
                owner: PhantomData,
            }
        }
    }
}

impl FleeceReference for Array<'_> {
    fn _fleece_ref(&self) -> FLValue {
        self.get_ref().cast::<_FLValue>()
    }
}

impl Default for Array<'_> {
    fn default() -> Self {
        Self {
            cbl_ref: ptr::null(),
            owner: PhantomData,
        }
    }
}

impl PartialEq for Array<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.as_value() == other.as_value()
    }
}

impl Eq for Array<'_> {}

impl std::ops::Not for Array<'_> {
    type Output = bool;
    fn not(self) -> bool {
        self.get_ref().is_null()
    }
}

impl fmt::Debug for Array<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Array")
            .field("count", &self.count())
            .finish()
    }
}

impl fmt::Display for Array<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_value().to_json())
    }
}

impl<'a> IntoIterator for Array<'a> {
    type Item = Value<'a>;
    type IntoIter = ArrayIterator<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

// This doesn't work because it requires the return value be a ref!
// impl std::ops::Index<usize> for Array {
//     type Output = Value;
//     fn index(&self, index: usize) -> Value { self.get(index) }
// }

//////// ARRAY ITERATOR

pub struct ArrayIterator<'a> {
    innards: FLArrayIterator,
    len: usize,
    owner: PhantomData<&'a ()>,
}

impl<'a> ArrayIterator<'a> {
    pub fn count(&self) -> u32 {
        unsafe { FLArrayIterator_GetCount(&self.innards) }
    }

    pub fn get(&self, index: usize) -> Value<'a> {
        unsafe { Value::from_raw(FLArrayIterator_GetValueAt(&self.innards, index as u32)) }
    }
}

impl<'a> Iterator for ArrayIterator<'a> {
    type Item = Value<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        unsafe {
            let val = FLArrayIterator_GetValue(&self.innards);
            if val.is_null() {
                return None;
            }
            FLArrayIterator_Next(&mut self.innards);
            Some(Value::from_raw(val))
        }
    }
}

impl std::iter::FusedIterator for ArrayIterator<'_> {}

impl ExactSizeIterator for ArrayIterator<'_> {
    fn len(&self) -> usize {
        self.len
    }
}

impl<'a> std::iter::FromIterator<Value<'a>> for MutableArray {
    fn from_iter<I: IntoIterator<Item = Value<'a>>>(iter: I) -> Self {
        let mut c = Self::new();
        for v in iter {
            c.append().put_value(&v);
        }
        c
    }
}

//////// DICT

/** A Fleece dictionary (object) value. */
#[derive(Clone, Copy)]
pub struct Dict<'a> {
    pub(crate) cbl_ref: FLDict,
    owner: PhantomData<&'a ()>,
}

impl CblRef for Dict<'_> {
    type Output = FLDict;
    fn get_ref(&self) -> Self::Output {
        self.cbl_ref
    }
}

impl<'a> Dict<'a> {
    /// A dict that lives as long as `_owner` is borrowed.
    pub(crate) const fn wrap<T: ?Sized>(dict: FLDict, _owner: &'a T) -> Self {
        Self {
            cbl_ref: dict,
            owner: PhantomData,
        }
    }

    /// # Safety
    /// dict must stay valid, unmodified, for the whole of 'a.
    pub(crate) const unsafe fn from_raw(dict: FLDict) -> Self {
        Self {
            cbl_ref: dict,
            owner: PhantomData,
        }
    }

    pub fn as_value(&self) -> Value<'a> {
        unsafe { Value::from_raw(self.get_ref().cast::<_FLValue>()) }
    }

    pub fn count(&self) -> u32 {
        unsafe { FLDict_Count(self.get_ref()) }
    }
    pub fn empty(&self) -> bool {
        unsafe { FLDict_IsEmpty(self.get_ref()) }
    }

    #[cfg(feature = "enterprise")]
    pub fn is_encryptable(&self) -> bool {
        unsafe { FLDict_IsEncryptableValue(self.get_ref()) }
    }

    pub fn get(&self, key: &str) -> Value<'a> {
        unsafe { Value::from_raw(FLDict_Get(self.get_ref(), from_str(key).get_ref())) }
    }

    pub fn get_key(&self, key: &mut DictKey) -> Value<'a> {
        unsafe { Value::from_raw(FLDict_GetWithKey(self.get_ref(), &mut key.innards)) }
    }

    /// The `Encryptable` behind this dict, or `None`: see [`Value::get_encryptable_value`].
    #[cfg(feature = "enterprise")]
    pub fn get_encryptable_value(&self) -> Option<Encryptable> {
        unsafe {
            let encryptable = FLDict_GetEncryptableValue(self.get_ref());
            if encryptable.is_null() {
                None
            } else {
                Some(Encryptable::reference(encryptable as *mut CBLEncryptable))
            }
        }
    }

    pub fn iter(&self) -> DictIterator<'a> {
        unsafe {
            let mut i = MaybeUninit::<FLDictIterator>::uninit();
            FLDictIterator_Begin(self.get_ref(), i.as_mut_ptr());
            DictIterator {
                innards: i.assume_init(),
                len: self.count() as usize,
                owner: PhantomData,
            }
        }
    }

    pub fn to_keys_hash_set(&self) -> HashSet<String> {
        self.into_iter()
            .map(|tuple| tuple.0)
            .collect::<HashSet<String>>()
    }
}

impl FleeceReference for Dict<'_> {
    fn _fleece_ref(&self) -> FLValue {
        self.get_ref().cast::<_FLValue>()
    }
}

impl Default for Dict<'_> {
    fn default() -> Self {
        Self {
            cbl_ref: ptr::null(),
            owner: PhantomData,
        }
    }
}

impl PartialEq for Dict<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.as_value() == other.as_value()
    }
}

impl Eq for Dict<'_> {}

impl std::ops::Not for Dict<'_> {
    type Output = bool;
    fn not(self) -> bool {
        self.get_ref().is_null()
    }
}

impl fmt::Debug for Dict<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dict")
            .field("count", &self.count())
            .finish()
    }
}

impl fmt::Display for Dict<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_value().to_json())
    }
}

impl<'a> IntoIterator for Dict<'a> {
    type Item = (String, Value<'a>);
    type IntoIter = DictIterator<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

//////// DICT KEY

pub struct DictKey {
    pub(crate) innards: FLDictKey,
}

impl DictKey {
    pub fn new(key: &str) -> Self {
        unsafe {
            Self {
                innards: FLDictKey_Init(from_str(key).get_ref()),
            }
        }
    }

    pub fn string(&self) -> &str {
        unsafe { FLDictKey_GetString(&self.innards).as_str().unwrap() }
    }
}

//////// DICT ITERATOR

pub struct DictIterator<'a> {
    innards: FLDictIterator,
    len: usize,
    owner: PhantomData<&'a ()>,
}

impl<'a> DictIterator<'a> {
    pub fn count(&self) -> u32 {
        unsafe { FLDictIterator_GetCount(&self.innards) }
    }

    /// Like `next`, but the key borrows from the dict instead of being copied into a `String`.
    pub fn next_ref(&mut self) -> Option<(&'a str, Value<'a>)> {
        unsafe {
            let val = FLDictIterator_GetValue(&self.innards);
            if val.is_null() {
                return None;
            }
            let key = FLDictIterator_GetKeyString(&self.innards)
                .as_str()
                .unwrap_or_default();
            FLDictIterator_Next(&mut self.innards);
            Some((key, Value::from_raw(val)))
        }
    }
}

impl<'a> Iterator for DictIterator<'a> {
    type Item = (String, Value<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        self.next_ref().map(|(key, value)| (key.to_owned(), value))
    }
}

impl std::iter::FusedIterator for DictIterator<'_> {}

impl ExactSizeIterator for DictIterator<'_> {
    fn len(&self) -> usize {
        self.len
    }
}

impl Drop for DictIterator<'_> {
    fn drop(&mut self) {
        unsafe { FLDictIterator_End(&mut self.innards) };
    }
}

impl<'a> std::iter::FromIterator<(String, Value<'a>)> for MutableDict {
    fn from_iter<T: IntoIterator<Item = (String, Value<'a>)>>(iter: T) -> Self {
        let mut mut_dict = Self::new();
        for (key, value) in iter {
            mut_dict.at(&key).put_value(&value);
        }
        mut_dict
    }
}
