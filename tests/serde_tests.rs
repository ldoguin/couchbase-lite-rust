#![cfg(feature = "serde")]

extern crate couchbase_lite;

use self::couchbase_lite::*;
use crate::utils::default_collection;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use utils::{init_logging, LeakChecker};

pub mod utils;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Status {
    Active,
    Suspended { reason: String, days: u32 },
    Tagged(String),
    Pair(i32, i32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Address {
    city: String,
    zip: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct UserId(u64);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct User {
    id: UserId,
    name: String,
    age: u8,
    score: f64,
    small: f32,
    negative: i64,
    big: u64,
    admin: bool,
    nickname: Option<String>,
    tags: Vec<String>,
    address: Address,
    statuses: Vec<Status>,
    counters: BTreeMap<String, i32>,
    by_number: HashMap<u32, String>,
    point: (i32, String),
    #[serde(with = "bytes_as_data")]
    avatar: Vec<u8>,
}

/// Serialize a Vec<u8> as Fleece binary data instead of an array of numbers.
mod bytes_as_data {
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Vec<u8>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Vec<u8>, E> {
                Ok(v.to_vec())
            }
        }
        d.deserialize_bytes(V)
    }
}

fn sample_user() -> User {
    User {
        id: UserId(42),
        name: "Ada".into(),
        age: 36,
        score: 98.5,
        small: 1.5,
        negative: -12,
        big: u64::MAX,
        admin: true,
        nickname: None,
        tags: vec!["math".into(), "engines".into()],
        address: Address {
            city: "London".into(),
            zip: Some("W1".into()),
        },
        statuses: vec![
            Status::Active,
            Status::Suspended {
                reason: "audit".into(),
                days: 3,
            },
            Status::Tagged("vip".into()),
            Status::Pair(1, -2),
        ],
        counters: BTreeMap::from([("a".into(), 1), ("b".into(), -2)]),
        by_number: HashMap::from([(7, "seven".into())]),
        point: (3, "z".into()),
        avatar: vec![0, 1, 2, 255],
    }
}

#[test]
fn roundtrip_through_fleece() {
    init_logging();
    let _leak_checker = LeakChecker::new();

    let user = sample_user();
    let fleece = to_fleece(&user).expect("serialize");
    let back: User = from_value(&fleece.root()).expect("deserialize");
    assert_eq!(back, user);
}

#[test]
fn encoded_shape_matches_serde_json() {
    init_logging();
    let _leak_checker = LeakChecker::new();

    // Same as the sample user, minus the binary field (JSON has no binary type).
    #[derive(Serialize)]
    struct NoBytes<'a> {
        user: &'a Address,
        statuses: &'a [Status],
        nickname: Option<String>,
        big: u64,
    }
    let user = sample_user();
    let value = NoBytes {
        user: &user.address,
        statuses: &user.statuses,
        nickname: None,
        big: u64::MAX,
    };

    let fleece = to_fleece(&value).expect("serialize");
    // `Value: Serialize`, so serde_json can read Fleece directly.
    let from_fleece = serde_json::to_value(fleece.root()).expect("fleece -> json value");
    let expected = serde_json::to_value(&value).expect("json value");
    assert_eq!(from_fleece, expected);
}

#[test]
fn document_set_and_get_properties() {
    utils::with_db(|db| {
        let user = sample_user();
        let mut doc = Document::from_serializable("ada", &user).expect("from_serializable");
        default_collection(db)
            .save_document(&mut doc)
            .expect("save");
        drop(doc);

        let doc = default_collection(db).get_document("ada").expect("get");
        assert_eq!(doc.properties_as::<User>().expect("properties_as"), user);
        assert_eq!(doc.properties().get("name").as_string(), Some("Ada"));
        assert_eq!(doc.properties().get("big").as_u64(), Some(u64::MAX));

        // Overwrite with another type, through the mutable API path
        let mut doc = default_collection(db).get_document("ada").expect("get");
        doc.set_properties_from(&Address {
            city: "Paris".into(),
            zip: None,
        })
        .expect("set_properties_from");
        default_collection(db)
            .save_document(&mut doc)
            .expect("save");

        let doc = default_collection(db).get_document("ada").expect("get");
        let address: Address = doc.properties_as().expect("properties_as");
        assert_eq!(
            address,
            Address {
                city: "Paris".into(),
                zip: None
            }
        );
        assert!(doc.properties().get("name").as_string().is_none());
    });
}

#[test]
fn existing_json_documents_deserialize() {
    utils::with_db(|db| {
        let mut doc = Document::new_with_id("json");
        doc.set_properties_as_json(r#"{"city":"Lyon","zip":null,"extra":[1,2,3]}"#)
            .expect("json");
        default_collection(db)
            .save_document(&mut doc)
            .expect("save");

        let doc = default_collection(db).get_document("json").expect("get");
        let address: Address = doc.properties_as().expect("unknown fields are ignored");
        assert_eq!(address.city, "Lyon");
        assert_eq!(address.zip, None);

        // Missing optional field
        let mut doc = Document::new_with_id("json2");
        doc.set_properties_as_json(r#"{"city":"Nice"}"#)
            .expect("json");
        let address: Address = doc.properties_as().expect("missing Option is None");
        assert_eq!(address.zip, None);
    });
}

#[test]
fn errors_are_reported() {
    init_logging();
    let _leak_checker = LeakChecker::new();

    // Root must be a map for document properties
    let mut doc = Document::new();
    assert!(doc.set_properties_from(&vec![1, 2, 3]).is_err());
    assert!(Document::from_serializable("x", &"a string").is_err());

    // Non-string-like map keys are rejected
    let bad: HashMap<Vec<u8>, i32> = HashMap::from([(vec![1], 1)]);
    assert!(to_fleece(&bad).is_err());

    // Type mismatch on the way back
    let fleece = to_fleece(&Address {
        city: "Rome".into(),
        zip: None,
    })
    .unwrap();
    let wrong: SerdeResult<Vec<String>> = from_value(&fleece.root());
    assert!(wrong.is_err());
    let wrong: SerdeResult<User> = from_value(&fleece.root());
    let msg = wrong.unwrap_err().to_string();
    assert!(msg.contains("missing field"), "unexpected error: {msg}");
}

#[test]
fn encoder_can_be_used_directly() {
    init_logging();
    let _leak_checker = LeakChecker::new();

    let mut enc = Encoder::new();
    enc.begin_dict(2).unwrap();
    enc.write_key("n").unwrap();
    enc.write_i64(-5).unwrap();
    enc.write_key("list").unwrap();
    enc.begin_array(2).unwrap();
    enc.write_string("x").unwrap();
    enc.write_null().unwrap();
    enc.end_array().unwrap();
    enc.end_dict().unwrap();
    let fleece = enc.finish().unwrap();
    assert_eq!(fleece.root().to_json(), r#"{"list":["x",null],"n":-5}"#);

    // Unbalanced containers are an error, not a crash
    let mut enc = Encoder::new();
    enc.begin_array(0).unwrap();
    assert!(enc.finish().is_err());
}

//////// BLOBS

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Photo {
    title: String,
    image: BlobRef,
    thumbnails: Vec<BlobRef>,
}

#[test]
fn blob_ref_roundtrip_through_database() {
    utils::with_db(|db| {
        let image = db
            .create_blob(b"full image bytes", "image/png")
            .expect("create blob");
        let thumb = db.create_blob(b"thumb", "image/jpeg").expect("create blob");

        let photo = Photo {
            title: "cat".into(),
            image: image.clone(),
            thumbnails: vec![thumb.clone()],
        };
        let mut doc = Document::from_serializable("photo", &photo).expect("serialize");
        // CBL recognises the serialized dicts as blobs
        assert!(doc.properties().get("image").is_blob());
        default_collection(db)
            .save_document(&mut doc)
            .expect("save doc");

        let doc = default_collection(db).get_document("photo").expect("get");
        let back: Photo = doc.properties_as().expect("deserialize");
        assert_eq!(back, photo);
        assert_eq!(back.image.load(db).unwrap(), b"full image bytes");
        assert_eq!(back.thumbnails[0].load(db).unwrap(), b"thumb");
        // And the regular Blob API sees the same blob
        let blob = doc.properties().get("image").as_blob().expect("as_blob");
        assert_eq!(blob.to_ref(), image);
    });
}

// Serialized BlobRefs and put_blob write the same dictionary.
#[test]
fn blob_ref_serializes_like_put_blob() {
    utils::with_db(|db| {
        let blob = db.create_blob(b"attached", "text/plain").unwrap();
        let mut doc = Document::new_with_id("native");
        doc.mutable_properties().at("image").put_blob(&blob);
        let fleece = to_fleece(&blob).unwrap();
        assert_eq!(
            fleece.root().to_json(),
            doc.properties().get("image").to_json()
        );
    });
}

#[test]
fn blob_ref_rejects_other_dicts() {
    init_logging();
    let _leak_checker = LeakChecker::new();

    let fleece = to_fleece(&BTreeMap::from([("@type", "other"), ("digest", "x")])).unwrap();
    let err = from_value::<BlobRef>(&fleece.root()).unwrap_err();
    assert!(err.to_string().contains("expected a blob"), "{err}");
}
//////// ENCRYPTABLES

#[cfg(feature = "enterprise")]
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Account {
    owner: String,
    iban: Encrypted<String>,
    pin: Encrypted<u32>,
    secrets: Encrypted<Vec<String>>,
}

#[cfg(feature = "enterprise")]
#[test]
fn encrypted_matches_native_encryptable() {
    utils::with_db(|db| {
        let account = Account {
            owner: "Ada".into(),
            iban: Encrypted("FR76 0000".into()),
            pin: Encrypted(1234),
            secrets: Encrypted(vec!["a".into(), "b".into()]),
        };
        let mut doc = Document::from_serializable("acct", &account).expect("serialize");
        // CBL recognises the serialized dicts as encryptables
        let iban = doc.properties().get("iban");
        assert!(iban.is_encryptable());

        // Same Fleece shape as the native Encryptable API
        let mut native = Document::new_with_id("native");
        native.mutable_properties().at("iban").put_encrypt(
            &couchbase_lite::encryptable::Encryptable::create_with_string("FR76 0000"),
        );
        assert_eq!(native.properties().get("iban").to_json(), iban.to_json());

        default_collection(db)
            .save_document(&mut doc)
            .expect("save");
        let doc = default_collection(db).get_document("acct").expect("get");
        assert_eq!(
            doc.properties_as::<Account>().expect("deserialize"),
            account
        );
        // The native API reads it back too (only valid on a document loaded from the database)
        let encryptable = doc
            .properties()
            .get("iban")
            .get_encryptable_value()
            .expect("loaded encryptable");
        assert_eq!(encryptable.get_value().as_string(), Some("FR76 0000"));

        // A native encryptable deserializes as Encrypted<T>
        let iban: Encrypted<String> =
            from_value(&native.properties().get("iban")).expect("deserialize native");
        assert_eq!(*iban, "FR76 0000");
    });
}

#[cfg(feature = "enterprise")]
#[test]
fn encrypted_rejects_plain_values() {
    init_logging();
    let _leak_checker = LeakChecker::new();

    // A property that was left in the server's encrypted$ format, or a plain value
    let fleece = to_fleece(&BTreeMap::from([
        ("alg", "CB_MOBILE_CUSTOM"),
        ("ciphertext", "x"),
    ]))
    .unwrap();
    assert!(from_value::<Encrypted<String>>(&fleece.root()).is_err());
    let fleece = to_fleece(&"plain").unwrap();
    assert!(from_value::<Encrypted<String>>(&fleece.root()).is_err());
}

//////// SAVE_FROM AND REFERENCE CHECKS

// A digest no blob in the test databases has.
const MISSING_DIGEST: &str = "sha1-AAAAAAAAAAAAAAAAAAAAAAAAAAA=";

fn dangling_blob_ref() -> BlobRef {
    serde_json::from_value(serde_json::json!({
        "@type": "blob", "digest": MISSING_DIGEST, "length": 3
    }))
    .unwrap()
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Album {
    name: String,
    cover: BlobRef,
    pages: Vec<BlobRef>,
}

#[test]
fn save_from_and_update_from() {
    utils::with_db(|db| {
        let album = Album {
            name: "trip".into(),
            cover: db.create_blob(b"cover bytes", "image/png").unwrap(),
            pages: vec![db.create_blob(b"page one", "text/plain").unwrap()],
        };
        let mut collection = default_collection(db);
        collection.save_from("album", &album).expect("save_from");

        let mut doc = collection.get_document("album").expect("get");
        assert_eq!(doc.properties_as::<Album>().unwrap(), album);

        // update_from replaces the properties of a loaded document
        let update = Album {
            name: "trip v2".into(),
            cover: db.create_blob(b"new cover", "image/png").unwrap(),
            pages: vec![],
        };
        collection
            .update_from(&mut doc, &update)
            .expect("update_from");
        let doc = collection.get_document("album").expect("get");
        let back: Album = doc.properties_as().unwrap();
        assert_eq!(back, update);
        assert_eq!(back.cover.load(db).unwrap(), b"new cover");
    });
}

#[test]
fn save_from_rejects_dangling_blob_refs_with_their_path() {
    utils::with_db(|db| {
        #[derive(Serialize)]
        struct Holder {
            ok: BlobRef,
            nested: Vec<BTreeMap<String, BlobRef>>,
        }
        let value = Holder {
            ok: db.create_blob(b"fine", "text/plain").unwrap(),
            nested: vec![BTreeMap::from([("img".to_string(), dangling_blob_ref())])],
        };
        let mut collection = default_collection(db);
        match collection.save_from("dangling", &value) {
            Err(SerdeError::MissingBlob(r)) => {
                assert_eq!(r.path, "nested[0].img");
                assert_eq!(r.digest, MISSING_DIGEST);
            }
            other => panic!("expected MissingBlob, got {other:?}"),
        }
        assert!(
            collection.get_document("dangling").is_err(),
            "nothing must be saved"
        );
    });
}

//////// BORROWED DESERIALIZATION

#[derive(Debug, PartialEq, Deserialize)]
struct Borrowed<'a> {
    name: &'a str,
    tags: Vec<&'a str>,
    #[serde(borrow)]
    nested: BorrowedInner<'a>,
    #[serde(borrow)]
    by_key: BTreeMap<&'a str, i32>,
    status: BorrowedStatus<'a>,
}

#[derive(Debug, PartialEq, Deserialize)]
struct BorrowedInner<'a> {
    city: &'a str,
}

#[derive(Debug, PartialEq, Deserialize)]
enum BorrowedStatus<'a> {
    Tagged(&'a str),
}

// Strings and map keys are borrowed straight from the document: no copies, so the result can't
// outlive the document it was read from (tests/ui checks that the compiler enforces it).
#[test]
fn deserialization_borrows_from_the_document() {
    utils::with_db(|db| {
        let mut doc = Document::new_with_id("borrow");
        doc.set_properties_as_json(
            r#"{"name":"Ada","tags":["math","engines"],"nested":{"city":"London"},
                "by_key":{"a":1,"b":2},"status":{"Tagged":"vip"}}"#,
        )
        .unwrap();
        default_collection(db).save_document(&mut doc).unwrap();
        let doc = default_collection(db).get_document("borrow").unwrap();

        let props = doc.properties();
        let borrowed: Borrowed = from_value(props).expect("borrowed deserialization");
        assert_eq!(borrowed.name, "Ada");
        assert_eq!(borrowed.tags, ["math", "engines"]);
        assert_eq!(borrowed.nested.city, "London");
        assert_eq!(borrowed.by_key, BTreeMap::from([("a", 1), ("b", 2)]));
        assert_eq!(borrowed.status, BorrowedStatus::Tagged("vip"));
    });
}

// Zero-copy, proven on an immutable document: the borrowed strings are slices of the document's
// own data buffer.
#[test]
fn borrowed_strings_point_into_the_fleece_data() {
    init_logging();
    let _leak_checker = LeakChecker::new();

    #[derive(Serialize)]
    struct Source<'a> {
        name: &'a str,
        tags: Vec<&'a str>,
    }
    #[derive(Deserialize)]
    struct Target<'a> {
        name: &'a str,
        tags: Vec<&'a str>,
    }
    let fleece = to_fleece(&Source {
        name: "a rather long string that is stored once, as is, in the document",
        tags: vec!["first tag value", "second tag value"],
    })
    .unwrap();
    let data = fleece.data().as_ptr_range();
    let inside = |s: &str| data.contains(&s.as_ptr());

    let target: Target = from_value(fleece.root()).unwrap();
    assert!(
        inside(target.name),
        "name is a copy, not a slice of the data"
    );
    assert!(target.tags.iter().all(|t| inside(t)), "tags are copies");
}
// Owned types keep working through the same entry points, from any Fleece view.
#[test]
fn from_value_accepts_every_fleece_view() {
    init_logging();
    let _leak_checker = LeakChecker::new();

    let fleece = to_fleece(&BTreeMap::from([("k", vec![1, 2, 3])])).unwrap();
    let from_value_view: BTreeMap<String, Vec<i32>> = from_value(fleece.root()).unwrap();
    let from_dict: BTreeMap<String, Vec<i32>> = from_value(fleece.as_dict()).unwrap();
    let from_ref: BTreeMap<String, Vec<i32>> = from_value(&fleece.as_dict()).unwrap();
    assert_eq!(from_value_view, from_dict);
    assert_eq!(from_dict, from_ref);

    let mut mutable = MutableDict::new();
    mutable.at("n").put_i64(7);
    assert_eq!(from_value::<BTreeMap<&str, i64>>(&mutable).unwrap()["n"], 7);
    let mut list = MutableArray::new();
    list.append().put_null();
    list.append().put_i64(5);
    assert_eq!(
        from_value::<Vec<Option<i64>>>(&list).unwrap(),
        [None, Some(5)]
    );
}
