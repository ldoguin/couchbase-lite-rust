#![cfg(feature = "serde")]

extern crate couchbase_lite;

use self::couchbase_lite::*;
use crate::utils::default_collection;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod utils;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct User {
    name: String,
    age: u32,
    #[serde(default)]
    tags: Vec<String>,
}

fn ada() -> User {
    User {
        name: "Ada".into(),
        age: 36,
        tags: vec!["math".into()],
    }
}

#[test]
fn insert_get_modify_save() {
    utils::with_db(|db| {
        let users = default_collection(db);

        let mut doc = users.insert("ada", ada()).expect("insert");
        assert_eq!(doc.id(), "ada");
        assert!(doc.revision_id().is_some());
        assert!(doc.sequence() > 0);
        let first_revision = doc.revision_id().map(str::to_owned);

        // The Doc derefs to the value, in both directions
        assert_eq!(doc.name, "Ada");
        doc.age += 1;
        doc.tags.push("engines".into());
        users.save(&mut doc).expect("save");
        assert_ne!(doc.revision_id().map(str::to_owned), first_revision);

        let loaded: Doc<User> = users.get("ada").expect("get");
        assert_eq!(loaded.age, 37);
        assert_eq!(loaded.tags, ["math", "engines"]);
        assert_eq!(loaded.revision_id(), doc.revision_id());
        assert_eq!(loaded.value(), doc.value());
        assert_eq!(loaded.into_inner().name, "Ada");
    });
}

#[test]
fn insert_fails_when_the_document_exists() {
    utils::with_db(|db| {
        let users = default_collection(db);
        users.insert("ada", ada()).unwrap();

        let err = users
            .insert(
                "ada",
                User {
                    name: "Other".into(),
                    ..ada()
                },
            )
            .unwrap_err();
        assert!(err.is_conflict(), "{err}");
        assert_eq!(
            users.get::<User>("ada").unwrap().name,
            "Ada",
            "left untouched"
        );
    });
}

#[test]
fn save_detects_conflicting_changes_and_save_overwriting_wins() {
    utils::with_db(|db| {
        let users = default_collection(db);
        users.insert("ada", ada()).unwrap();

        // Two readers load the same revision
        let mut a: Doc<User> = users.get("ada").unwrap();
        let mut b: Doc<User> = users.get("ada").unwrap();

        a.age = 40;
        users.save(&mut a).expect("first save wins");

        b.age = 50;
        let err = users.save(&mut b).unwrap_err();
        assert!(err.is_conflict(), "stale save must be refused: {err}");
        assert_eq!(
            users.get::<User>("ada").unwrap().age,
            40,
            "nothing was overwritten"
        );

        // Reload, reapply, save: fine
        let mut b: Doc<User> = users.get("ada").unwrap();
        b.age += 10;
        users.save(&mut b).expect("save after reload");
        assert_eq!(users.get::<User>("ada").unwrap().age, 50);

        // Overwriting on purpose
        a.age = 99;
        users.save_overwriting(&mut a).expect("overwrite");
        assert_eq!(users.get::<User>("ada").unwrap().age, 99);
    });
}

#[test]
fn upsert_creates_then_replaces() {
    utils::with_db(|db| {
        let users = default_collection(db);

        users.upsert("ada", ada()).expect("creates");
        let doc = users
            .upsert("ada", User { age: 1, ..ada() })
            .expect("replaces");
        assert_eq!(doc.age, 1);
        assert_eq!(users.get::<User>("ada").unwrap().age, 1);
        assert_eq!(users.count(), 1);
    });
}

#[test]
fn missing_documents() {
    utils::with_db(|db| {
        let users = default_collection(db);

        let err = users.get::<User>("nobody").unwrap_err();
        assert!(err.is_not_found(), "{err}");
        assert!(!err.is_conflict());
        assert!(users.try_get::<User>("nobody").unwrap().is_none());

        users.insert("ada", ada()).unwrap();
        assert!(users.try_get::<User>("ada").unwrap().is_some());
    });
}

#[test]
fn delete_is_checked_and_removes_the_document() {
    utils::with_db(|db| {
        let users = default_collection(db);
        let doc = users.insert("ada", ada()).unwrap();

        // A stale handle can't delete a document someone else changed
        let mut other: Doc<User> = users.get("ada").unwrap();
        other.age = 41;
        users.save(&mut other).unwrap();
        assert!(users.delete(&doc).unwrap_err().is_conflict());
        assert!(users.try_get::<User>("ada").unwrap().is_some());

        users.delete(&other).expect("delete current revision");
        assert!(users.try_get::<User>("ada").unwrap().is_none());
    });
}

#[test]
fn documents_that_dont_fit_the_type() {
    utils::with_db(|db| {
        let users = default_collection(db);
        let mut raw = Document::new_with_id("odd");
        raw.set_properties_as_json(r#"{"name":"Odd","age":"not a number"}"#)
            .unwrap();
        users.save_document(&mut raw).unwrap();

        let err = users.get::<User>("odd").unwrap_err();
        assert!(!err.is_not_found() && !err.is_conflict());
        assert!(
            err.to_string().contains("age") || err.to_string().contains("invalid type"),
            "{err}"
        );
    });
}

// A live document with no properties is not a deleted one, though `get_document` returns both as
// empty documents.
#[test]
fn empty_documents_are_not_deleted_documents() {
    utils::with_db(|db| {
        let docs = default_collection(db);
        let _empty = docs
            .upsert("empty", BTreeMap::<String, i32>::new())
            .unwrap();
        assert!(docs.document_exists("empty").unwrap());
        let loaded: Doc<BTreeMap<String, i32>> = docs.get("empty").expect("empty is not deleted");
        assert!(loaded.is_empty());

        docs.delete(&loaded).unwrap();
        assert!(
            !docs.document_exists("empty").unwrap(),
            "a deleted document doesn't exist"
        );
        assert!(
            docs.get::<BTreeMap<String, i32>>("empty")
                .unwrap_err()
                .is_not_found()
        );
    });
}

// A typed save replaces all the properties with the struct's: unknown ones are dropped, unless
// the struct collects them with #[serde(flatten)].
#[test]
fn unknown_properties_are_dropped_unless_collected() {
    utils::with_db(|db| {
        let users = default_collection(db);
        let mut raw = Document::new_with_id("extra");
        raw.set_properties_as_json(
            r#"{"name":"Ada","age":36,"nickname":"Countess","scores":[1,2.5,null],"meta":{"k":true}}"#,
        )
        .unwrap();
        users.save_document(&mut raw).unwrap();

        // Plain struct: unknown properties are lost on save
        let mut plain: Doc<User> = users.get("extra").unwrap();
        plain.age += 1;
        users.save(&mut plain).unwrap();
        let reloaded = users.get_document("extra").unwrap();
        assert!(
            !reloaded.properties().get("nickname"),
            "unknown property is gone"
        );
        assert_eq!(reloaded.properties().get("age").as_i64(), Some(37));

        // Flattened extras are preserved, whatever their type
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Open {
            name: String,
            #[serde(flatten)]
            other: BTreeMap<String, serde_json::Value>,
        }
        let mut raw = Document::new_with_id("extra2");
        raw.set_properties_as_json(
            r#"{"name":"Ada","nickname":"Countess","scores":[1,2.5,null],"meta":{"k":true}}"#,
        )
        .unwrap();
        users.save_document(&mut raw).unwrap();

        let mut open: Doc<Open> = users.get("extra2").unwrap();
        assert_eq!(open.other["nickname"], "Countess");
        open.name = "Augusta".into();
        users.save(&mut open).unwrap();

        let reloaded = users.get_document("extra2").unwrap();
        let json: serde_json::Value = serde_json::from_str(&reloaded.properties_as_json()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "name": "Augusta", "nickname": "Countess",
                "scores": [1, 2.5, null], "meta": {"k": true}
            })
        );
    });
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Photo {
    title: String,
    image: BlobRef,
}

#[test]
fn blobs_in_typed_documents() {
    utils::with_db(|db| {
        let photos = default_collection(db);
        let image = db.create_blob(b"png bytes", "image/png").unwrap();
        let mut photo = photos
            .insert(
                "cat",
                Photo {
                    title: "cat".into(),
                    image: image.clone(),
                },
            )
            .expect("insert with blob");

        photo.title = "a cat".into();
        photos.save(&mut photo).unwrap();

        let loaded: Doc<Photo> = photos.get("cat").unwrap();
        assert_eq!(loaded.image, image);
        assert_eq!(loaded.image.load(db).unwrap(), b"png bytes");

        // A reference to content that isn't stored is refused, with its path
        let dangling: BlobRef = serde_json::from_value(serde_json::json!({
            "@type": "blob", "digest": "sha1-AAAAAAAAAAAAAAAAAAAAAAAAAAA=", "length": 3
        }))
        .unwrap();
        let err = photos
            .insert(
                "bad",
                Photo {
                    title: "bad".into(),
                    image: dangling,
                },
            )
            .unwrap_err();
        assert!(
            matches!(err, SerdeError::MissingBlob(ref r) if r.path == "image"),
            "{err}"
        );
        assert!(
            photos.try_get::<Photo>("bad").unwrap().is_none(),
            "nothing saved"
        );
    });
}

// The collection handle is shared: the typed API doesn't need `mut`.
#[test]
fn collection_handles_are_shared() {
    utils::with_db(|db| {
        let a = default_collection(db);
        let b = a.clone();
        a.insert("ada", ada()).unwrap();
        let mut doc: Doc<User> = b.get("ada").unwrap();
        doc.age = 50;
        b.save(&mut doc).unwrap();
        assert_eq!(a.get::<User>("ada").unwrap().age, 50);
    });
}
