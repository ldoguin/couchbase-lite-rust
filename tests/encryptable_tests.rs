#![cfg(feature = "enterprise")]

extern crate couchbase_lite;

use self::couchbase_lite::{encryptable::Encryptable, *};
use crate::utils::default_collection;

pub mod utils;

fn doc_with_encrypted(id: &str) -> Document {
    let mut doc = Document::new_with_id(id);
    {
        let mut props = doc.mutable_properties();
        props.at("plain").put_string("visible");
        props
            .at("secret")
            .put_encrypt(&Encryptable::create_with_string("hidden"));
    }
    doc
}

// Asking a value for its Encryptable used to crash the process whenever Couchbase Lite had no
// object to give (it returned NULL, which the binding retained). Now it is simply `None`.
#[test]
fn get_encryptable_value_is_none_when_there_is_no_object() {
    utils::with_db(|db| {
        let mut doc = doc_with_encrypted("e1");

        // A plain value is not an encryptable
        let plain = doc.properties().get("plain");
        assert!(!plain.is_encryptable());
        assert!(plain.get_encryptable_value().is_none());
        assert!(plain.as_dict().get_encryptable_value().is_none());

        // Missing properties, and non-dict values of every kind, don't crash either
        assert!(
            doc.properties()
                .get("missing")
                .get_encryptable_value()
                .is_none()
        );
        assert!(Value::UNDEFINED.get_encryptable_value().is_none());

        // An encryptable in a document that never went through the database: this is the
        // case that crashed. It is recognised as one, but has no object yet.
        let secret = doc.properties().get("secret");
        assert!(secret.is_encryptable());
        assert!(secret.get_encryptable_value().is_none());

        // Once the document is saved and loaded, Couchbase Lite has the object
        default_collection(db).save_document(&mut doc).unwrap();
        let loaded = default_collection(db).get_document("e1").unwrap();
        let secret = loaded.properties().get("secret");
        assert!(secret.is_encryptable());
        let encryptable = secret
            .get_encryptable_value()
            .expect("a loaded encryptable has an object");
        assert_eq!(encryptable.get_value().as_string(), Some("hidden"));
        // The same through the dict accessor
        assert!(
            secret
                .as_dict()
                .get_encryptable_value()
                .is_some_and(|e| e.get_value().as_string() == Some("hidden"))
        );
        // ...and the plain value next to it still isn't one
        assert!(
            loaded
                .properties()
                .get("plain")
                .get_encryptable_value()
                .is_none()
        );
    });
}

// The object outlives the document it was read from (it holds its own reference).
#[test]
fn encryptable_object_outlives_its_document() {
    utils::with_db(|db| {
        let mut doc = doc_with_encrypted("e2");
        default_collection(db).save_document(&mut doc).unwrap();

        let encryptable = {
            let loaded = default_collection(db).get_document("e2").unwrap();
            loaded
                .properties()
                .get("secret")
                .get_encryptable_value()
                .expect("loaded encryptable")
        };
        assert_eq!(encryptable.get_value().as_string(), Some("hidden"));
    });
}
