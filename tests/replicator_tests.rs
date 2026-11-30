// Couchbase Lite unit tests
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

extern crate couchbase_lite;

#[cfg(feature = "enterprise")]
use self::couchbase_lite::*;
#[cfg(feature = "enterprise")]
use encryptable::Encryptable;
#[cfg(feature = "enterprise")]
use std::{time::Duration, thread};

pub mod utils;
use crate::utils::default_collection;

//////// TESTS:

#[test]
#[cfg(feature = "enterprise")]
fn push_replication() {
    let mut tester = utils::ReplicationTwoDbsTester::new(
        utils::ReplicationTestConfiguration::default(),
        Box::new(ReplicationConfigurationContext::default()),
    );

    tester.test(|local_db, central_db, _| {
        // Save doc
        utils::add_doc(local_db, "foo", 1234, "Hello World!");

        // Check document is replicated to central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn pull_replication() {
    let mut tester = utils::ReplicationTwoDbsTester::new(
        utils::ReplicationTestConfiguration::default(),
        Box::new(ReplicationConfigurationContext::default()),
    );

    tester.test(|local_db, central_db, _| {
        // Save doc
        utils::add_doc(central_db, "foo", 1234, "Hello World!");

        // Check document replicated to local
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db).get_document("foo").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn push_pull_replication() {
    let mut tester = utils::ReplicationThreeDbsTester::new(
        utils::ReplicationTestConfiguration::default(),
        utils::ReplicationTestConfiguration::default(),
        Box::new(ReplicationConfigurationContext::default()),
        Box::new(ReplicationConfigurationContext::default()),
    );

    tester.test(|local_db1, local_db2, central_db, _, _| {
        // Save doc
        utils::add_doc(local_db1, "foo", 1234, "Hello World!");

        // Check document replicated to central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));

        // Check document replicated to local DB 2
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db2).get_document("foo").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn pull_type_not_pushing() {
    let config = utils::ReplicationTestConfiguration {
        replicator_type: ReplicatorType::Pull,
        ..Default::default()
    };

    let mut tester = utils::ReplicationTwoDbsTester::new(
        config,
        Box::new(ReplicationConfigurationContext::default()),
    );

    tester.test(|local_db, central_db, _| {
        // Save doc in DB 1
        utils::add_doc(local_db, "foo", 1234, "Hello World!");

        // Check the replication process is not pushing to central
        assert!(!utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn push_type_not_pulling() {
    let config = utils::ReplicationTestConfiguration {
        replicator_type: ReplicatorType::Push,
        ..Default::default()
    };

    let mut tester = utils::ReplicationTwoDbsTester::new(
        config,
        Box::new(ReplicationConfigurationContext::default()),
    );

    tester.test(|local_db, central_db, _| {
        // Save doc in central
        utils::add_doc(central_db, "foo", 1234, "Hello World!");

        // Check document not replicated in local
        assert!(!utils::check_callback_with_wait(
            || default_collection(local_db).get_document("foo").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn document_ids() {
    let mut document_ids = MutableArray::new();
    document_ids.append().put_string("foo");
    document_ids.append().put_string("foo3");

    let config = utils::ReplicationTestConfiguration {
        document_ids,
        ..Default::default()
    };

    let mut tester = utils::ReplicationTwoDbsTester::new(
        config,
        Box::new(ReplicationConfigurationContext::default()),
    );

    tester.test(|local_db, central_db, _| {
        // Save doc 'foo' and 'foo2'
        utils::add_doc(local_db, "foo", 1234, "Hello World!");
        utils::add_doc(local_db, "foo2", 1234, "Hello World!");

        // Check only 'foo' is replicated
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));
        assert!(!utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo2").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn push_and_pull_filter() {
    let context1 = ReplicationConfigurationContext {
        push_filter: Some(Box::new(|document, _is_deleted, _is_access_removed| {
            document.id() == "foo" || document.id() == "foo2"
        })),
        ..Default::default()
    };

    let context2 = ReplicationConfigurationContext {
        pull_filter: Some(Box::new(|document, _is_deleted, _is_access_removed| {
            document.id() == "foo2" || document.id() == "foo3"
        })),
        ..Default::default()
    };

    let mut tester = utils::ReplicationThreeDbsTester::new(
        utils::ReplicationTestConfiguration::default(),
        utils::ReplicationTestConfiguration::default(),
        Box::new(context1),
        Box::new(context2),
    );

    tester.test(|local_db1, local_db2, central_db, _, _| {
        // Save doc 'foo', 'foo2' & 'foo3'
        utils::add_doc(local_db1, "foo", 1234, "Hello World!");
        utils::add_doc(local_db1, "foo2", 1234, "Hello World!");
        utils::add_doc(local_db1, "foo3", 1234, "Hello World!");

        // Check only 'foo' and 'foo2' were replicated to central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo2").is_ok(),
            None
        ));
        assert!(!utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo3").is_ok(),
            None
        ));

        // Check only foo2' were replicated to DB 2
        assert!(!utils::check_callback_with_wait(
            || default_collection(local_db2).get_document("foo").is_ok(),
            None
        ));
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db2).get_document("foo2").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn conflict_resolver() {
    let (sender, receiver) = std::sync::mpsc::channel();

    let context1 = ReplicationConfigurationContext {
        conflict_resolver: Some(Box::new(
            move |_document_id, _local_document, remote_document| {
                sender.send(true).unwrap();
                remote_document
            },
        )),
        ..Default::default()
    };
    let context2 = ReplicationConfigurationContext::default();

    let mut tester = utils::ReplicationThreeDbsTester::new(
        utils::ReplicationTestConfiguration::default(),
        utils::ReplicationTestConfiguration::default(),
        Box::new(context1),
        Box::new(context2),
    );

    tester.test(|local_db1, local_db2, central_db, repl1, _| {
        let i = 1234;
        let i1 = 1;
        let i2 = 2;

        // Save doc 'foo'
        utils::add_doc(local_db1, "foo", i, "Hello World!");

        // Check 'foo' is replicated to central and DB 2
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db2).get_document("foo").is_ok(),
            None
        ));

        // Stop replication on DB 1
        repl1.stop(None);

        // Modify 'foo' in DB 1
        let mut foo = default_collection(local_db1).get_document("foo").unwrap();
        foo.mutable_properties().at("i").put_i64(i1);
        default_collection(local_db1)
            .save_document_with_concurency_control(&mut foo, ConcurrencyControl::FailOnConflict)
            .expect("save");

        // Modify 'foo' in DB 2
        let mut foo = default_collection(local_db2).get_document("foo").unwrap();
        foo.mutable_properties().at("i").put_i64(i2);
        default_collection(local_db2)
            .save_document_with_concurency_control(&mut foo, ConcurrencyControl::FailOnConflict)
            .expect("save");

        // Check DB 2 version is in central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db)
                .get_document("foo")
                .unwrap()
                .properties()
                .get("i")
                .as_i64_or_0()
                == i2,
            None
        ));

        // Restart DB 1 replication
        repl1.start(false);

        // Check conflict was detected
        receiver.recv_timeout(Duration::from_secs(15)).unwrap();

        // Check DB 2 version is in DB 1
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db1)
                .get_document("foo")
                .unwrap()
                .properties()
                .get("i")
                .as_i64_or_0()
                == i2,
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn conflict_resolver_save_keep_local() {
    let mut tester = utils::ReplicationTwoDbsTester::new(
        utils::ReplicationTestConfiguration::default(),
        Box::new(ReplicationConfigurationContext::default()),
    );

    tester.test(|local_db, central_db, repl| {
        let i = 1234;
        let i1 = 1;
        let i2 = 2;

        // Save doc 'foo'
        utils::add_doc(local_db, "foo", i, "Hello World!");

        // Check 'foo' is replicated to central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));

        // Stop replication on DB 1
        repl.stop(None);

        // Modify 'foo' in central
        let mut foo = default_collection(central_db).get_document("foo").unwrap();
        foo.mutable_properties().at("i").put_i64(i2);
        default_collection(central_db)
            .save_document_with_concurency_control(&mut foo, ConcurrencyControl::FailOnConflict)
            .expect("save");

        // Fetch 'foo' in DB 1
        let mut foo = default_collection(local_db).get_document("foo").unwrap();

        // Restart replication
        repl.start(false);

        // Check central version of 'foo' is replicated to DB 1
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db)
                .get_document("foo")
                .expect("foo exists")
                .properties()
                .get("i")
                .as_i64_or_0()
                == i2,
            None
        ));

        // Modify 'foo' in DB1 from outdated document
        foo.mutable_properties().at("i").put_i64(i1);
        assert!(
            default_collection(local_db)
                .save_document_resolving(&mut foo, move |_, _| true)
                .is_ok()
        );

        // Assert conflict was resolved by keeping latest version
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db)
                .get_document("foo")
                .expect("foo exists")
                .properties()
                .get("i")
                .as_i64_or_0()
                == i1,
            None
        ));

        // Check 'foo' new version replicated to central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db)
                .get_document("foo")
                .expect("foo exists")
                .properties()
                .get("i")
                .as_i64_or_0()
                == i1,
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn conflict_resolver_save_keep_remote() {
    let mut tester = utils::ReplicationTwoDbsTester::new(
        utils::ReplicationTestConfiguration::default(),
        Box::new(ReplicationConfigurationContext::default()),
    );

    tester.test(|local_db, central_db, repl| {
        let i = 1234;
        let i1 = 1;
        let i2 = 2;

        // Save doc 'foo'
        utils::add_doc(local_db, "foo", i, "Hello World!");

        // Check 'foo' is replicated to central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));

        // Stop replication on DB 1
        repl.stop(None);

        // Modify 'foo' in central
        let mut foo = default_collection(central_db).get_document("foo").unwrap();
        foo.mutable_properties().at("i").put_i64(i2);
        default_collection(central_db)
            .save_document_with_concurency_control(&mut foo, ConcurrencyControl::FailOnConflict)
            .expect("save");

        // Fetch 'foo' in DB 1
        let mut foo = default_collection(local_db).get_document("foo").unwrap();

        // Restart replication
        repl.start(false);

        // Check central version of 'foo' is replicated to DB 1
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db)
                .get_document("foo")
                .expect("foo exists")
                .properties()
                .get("i")
                .as_i64_or_0()
                == i2,
            None
        ));

        // Modify 'foo' in DB1 from outdated document
        foo.mutable_properties().at("i").put_i64(i1);
        assert!(
            default_collection(local_db)
                .save_document_resolving(&mut foo, move |_, _| false)
                .is_err()
        );

        // Assert conflict was resolved by keeping central's version
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db)
                .get_document("foo")
                .expect("foo exists")
                .properties()
                .get("i")
                .as_i64_or_0()
                == i2,
            None
        ));

        // Check 'foo' was unchanged in central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db)
                .get_document("foo")
                .expect("foo exists")
                .properties()
                .get("i")
                .as_i64_or_0()
                == i2,
            None
        ));
    });
}

// Built-in field_encryption_key (AES-256-GCM via aes-gcm crate)

#[test]
#[cfg(feature = "enterprise")]
fn field_encryption_key_roundtrip() {
    // 32-byte key for AES-256-GCM
    let key: [u8; 32] = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
        0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e,
        0x1f, 0x20,
    ];

    let context1 = ReplicationConfigurationContext {
        field_encryption_key: Some(key),
        ..Default::default()
    };
    let context2 = ReplicationConfigurationContext {
        field_encryption_key: Some(key),
        ..Default::default()
    };

    let mut tester = utils::ReplicationThreeDbsTester::new(
        utils::ReplicationTestConfiguration::default(),
        utils::ReplicationTestConfiguration::default(),
        Box::new(context1),
        Box::new(context2),
    );

    tester.test(|local_db1, local_db2, central_db, _, _| {
        // Save doc with an encryptable property in local_db1
        {
            let mut doc = Document::new_with_id("enc_doc");
            let mut props = doc.mutable_properties();
            props.at("plain").put_string("visible");
            props
                .at("secret")
                .put_encrypt(&Encryptable::create_with_string("top_secret_value"));
            default_collection(local_db1)
                .save_document_with_concurency_control(&mut doc, ConcurrencyControl::FailOnConflict)
                .expect("save");
        }

        // central_db receives the encrypted form: 'encrypted$secret' key must exist
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db)
                .get_document("enc_doc")
                .is_ok(),
            None
        ));
        {
            let doc = default_collection(central_db)
                .get_document("enc_doc")
                .unwrap();
            let dict = doc.properties();
            assert!(
                dict.to_keys_hash_set().contains("encrypted$secret"),
                "central_db should store the field in encrypted form"
            );
            assert!(
                dict.to_keys_hash_set().contains("plain"),
                "non-encryptable field must survive unchanged"
            );
        }

        // local_db2 receives the decrypted form: 'secret' is an Encryptable with the original value
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db2)
                .get_document("enc_doc")
                .is_ok(),
            None
        ));
        {
            let doc = default_collection(local_db2)
                .get_document("enc_doc")
                .unwrap();
            let dict = doc.properties();
            let value = dict.get("secret");
            assert!(
                value.is_encryptable(),
                "field should be decrypted back to Encryptable"
            );
            let enc = value
                .get_encryptable_value()
                .expect("a loaded encryptable has an object");
            assert_eq!(
                enc.get_value().as_string(),
                Some("top_secret_value"),
                "decrypted value must match original plaintext"
            );
            drop(enc);
        }
    });
}

// Encryption/Decryption (callback-based)

#[cfg(feature = "enterprise")]
fn encryptor(
    _document_id: Option<String>,
    _properties: Dict,
    _key_path: Option<String>,
    input: Vec<u8>,
    _algorithm: Option<String>,
    _kid: Option<String>,
    _error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError> {
    Ok(input.iter().map(|u| u ^ 48).collect())
}
#[cfg(feature = "enterprise")]
fn decryptor(
    _document_id: Option<String>,
    _properties: Dict,
    _key_path: Option<String>,
    input: Vec<u8>,
    _algorithm: Option<String>,
    _kid: Option<String>,
    _error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError> {
    Ok(input.iter().map(|u| u ^ 48).collect())
}
#[cfg(feature = "enterprise")]
fn encryptor_err_temporary(
    _document_id: Option<String>,
    _properties: Dict,
    _key_path: Option<String>,
    _: Vec<u8>,
    _algorithm: Option<String>,
    _kid: Option<String>,
    _error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError> {
    Err(EncryptionError::Temporary)
}
#[cfg(feature = "enterprise")]
fn decryptor_err_temporary(
    _document_id: Option<String>,
    _properties: Dict,
    _key_path: Option<String>,
    _: Vec<u8>,
    _algorithm: Option<String>,
    _kid: Option<String>,
    _error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError> {
    Err(EncryptionError::Temporary)
}
#[cfg(feature = "enterprise")]
fn encryptor_err_permanent(
    _document_id: Option<String>,
    _properties: Dict,
    _key_path: Option<String>,
    _: Vec<u8>,
    _algorithm: Option<String>,
    _kid: Option<String>,
    _error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError> {
    Err(EncryptionError::Permanent)
}
#[cfg(feature = "enterprise")]
fn decryptor_err_permanent(
    _document_id: Option<String>,
    _properties: Dict,
    _key_path: Option<String>,
    _: Vec<u8>,
    _algorithm: Option<String>,
    _kid: Option<String>,
    _error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError> {
    Err(EncryptionError::Permanent)
}

#[test]
#[cfg(feature = "enterprise")]
fn encryption_ok_decryption_ok() {
    let context1 = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor),
        default_collection_property_decryptor: Some(decryptor),
        ..Default::default()
    };
    let context2 = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor),
        default_collection_property_decryptor: Some(decryptor),
        ..Default::default()
    };

    let mut tester = utils::ReplicationThreeDbsTester::new(
        utils::ReplicationTestConfiguration::default(),
        utils::ReplicationTestConfiguration::default(),
        Box::new(context1),
        Box::new(context2),
    );

    tester.test(|local_db1, local_db2, central_db, _, _| {
        // Save doc 'foo' with an encryptable property
        {
            let mut doc_db1 = Document::new_with_id("foo");
            let mut props = doc_db1.mutable_properties();
            props.at("i").put_i64(1234);
            props
                .at("s")
                .put_encrypt(&Encryptable::create_with_string("test_encryption"));
            default_collection(local_db1)
                .save_document_with_concurency_control(
                    &mut doc_db1,
                    ConcurrencyControl::FailOnConflict,
                )
                .expect("save");
        }

        // Check document is replicated with data encrypted in central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));
        {
            let doc_central = default_collection(central_db).get_document("foo").unwrap();
            let dict = doc_central.properties();
            assert!(dict.to_keys_hash_set().get("encrypted$s").is_some());
        }

        // Check document is replicated with data decrypted in DB 2
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db2).get_document("foo").is_ok(),
            None
        ));
        {
            let doc_db2 = default_collection(local_db2).get_document("foo").unwrap();
            let dict = doc_db2.properties();
            let value = dict.get("s");
            assert!(value.is_encryptable());
            let encryptable = value
                .get_encryptable_value()
                .expect("a loaded encryptable has an object");
            assert!(encryptable.get_value().as_string() == Some("test_encryption"));
            drop(encryptable);
        }
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn encryption_error_temporary() {
    let config = utils::ReplicationTestConfiguration {
        continuous: false,
        ..Default::default()
    };

    let context = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor_err_temporary),
        default_collection_property_decryptor: Some(decryptor),
        ..Default::default()
    };

    let mut tester = utils::ReplicationTwoDbsTester::new(config.clone(), Box::new(context));

    tester.test(|local_db, central_db, repl| {
        // Save doc 'foo' with an encryptable property
        {
            let mut doc_db1 = Document::new_with_id("foo");
            let mut props = doc_db1.mutable_properties();
            props.at("i").put_i64(1234);
            props
                .at("s")
                .put_encrypt(&Encryptable::create_with_string("test_encryption"));
            default_collection(local_db)
                .save_document_with_concurency_control(
                    &mut doc_db1,
                    ConcurrencyControl::FailOnConflict,
                )
                .expect("save");
        }
        assert!(default_collection(local_db).get_document("foo").is_ok());

        // Manually trigger the replication
        repl.start(false);

        // Check document is not replicated in central because of the encryption error
        thread::sleep(Duration::from_secs(5));
        assert!(default_collection(central_db).get_document("foo").is_err());
    });

    // Change local DB 1 replicator to make the encryption work
    let context = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor),
        default_collection_property_decryptor: Some(decryptor),
        ..Default::default()
    };

    tester.change_replicator(config, Box::new(context));

    tester.test(|_, central_db, repl| {
        // Manually trigger the replication
        repl.start(false);

        // Check document is replicated in central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn decryption_error_temporary() {
    let config = utils::ReplicationTestConfiguration {
        continuous: false,
        ..Default::default()
    };

    let context = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor),
        default_collection_property_decryptor: Some(decryptor_err_temporary),
        ..Default::default()
    };

    let mut tester = utils::ReplicationTwoDbsTester::new(config.clone(), Box::new(context));

    tester.test(|local_db, central_db, repl| {
        // Save doc 'foo' with an encrypted property in central
        {
            let mut doc_db1 = Document::new_with_id("foo");

            let doc = r#"{"i":1234,"encrypted$s":{"alg":"CB_MOBILE_CUSTOM","ciphertext":"EkRVQ0RvVV5TQklARFlfXhI="}}"#;
            doc_db1.set_properties_as_json(&doc).unwrap();

            default_collection(central_db)
                .save_document_with_concurency_control(
                    &mut doc_db1,
                    ConcurrencyControl::FailOnConflict,
                )
                .expect("save");
        }

        assert!(default_collection(central_db).get_document("foo").is_ok());

        // Manually trigger the replication
        repl.start(false);

        // Check document is not replicated in local because of the decryption error
        thread::sleep(Duration::from_secs(5));
        assert!(default_collection(local_db).get_document("foo").is_err());
    });

    // Change local DB replicator to make the decryption work
    let context = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor),
        default_collection_property_decryptor: Some(decryptor),
        ..Default::default()
    };

    tester.change_replicator(config, Box::new(context));

    tester.test(|local_db, _, repl| {
        // Manually trigger the replication
        repl.start(false);

        // Check document is replicated in local
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db).get_document("foo").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn encryption_error_permanent() {
    let config = utils::ReplicationTestConfiguration {
        continuous: false,
        ..Default::default()
    };

    let context = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor_err_permanent),
        default_collection_property_decryptor: Some(decryptor),
        ..Default::default()
    };

    let mut tester = utils::ReplicationTwoDbsTester::new(config.clone(), Box::new(context));

    tester.test(|local_db, central_db, repl| {
        // Save doc 'foo' with an encryptable property
        {
            let mut doc_db1 = Document::new_with_id("foo");
            let mut props = doc_db1.mutable_properties();
            props.at("i").put_i64(1234);
            props
                .at("s")
                .put_encrypt(&Encryptable::create_with_string("test_encryption"));
            default_collection(local_db)
                .save_document_with_concurency_control(
                    &mut doc_db1,
                    ConcurrencyControl::FailOnConflict,
                )
                .expect("save");
        }
        assert!(default_collection(local_db).get_document("foo").is_ok());

        // Manually trigger the replication
        repl.start(false);

        // Check document is not replicated in central because of the encryption error
        thread::sleep(Duration::from_secs(5));
        assert!(default_collection(central_db).get_document("foo").is_err());
    });

    // Change local DB 1 replicator to make the encryption work
    let context = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor),
        default_collection_property_decryptor: Some(decryptor),
        ..Default::default()
    };

    tester.change_replicator(config, Box::new(context));

    tester.test(|_, central_db, repl| {
        // Manually trigger the replication
        repl.start(false);

        // Check document is not replicated in central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_err(),
            None
        ));
    });

    tester.test(|local_db, central_db, repl| {
        // Make sure the previous one-shot replication is over, otherwise `start` is a no-op
        assert!(utils::wait_for_replicator_stopped(repl, None));

        // Create new revision for document 'foo' in local
        let mut doc = default_collection(local_db).get_document("foo").unwrap();
        let mut props = doc.mutable_properties();
        props.at("i").put_i64(1235);

        default_collection(local_db)
            .save_document_with_concurency_control(&mut doc, ConcurrencyControl::FailOnConflict)
            .expect("save");

        // Manually trigger the replication
        repl.start(false);

        // Check document is replicated in central
        assert!(utils::check_callback_with_wait(
            || default_collection(central_db).get_document("foo").is_ok(),
            None
        ));
    });
}

#[test]
#[cfg(feature = "enterprise")]
fn decryption_error_permanent() {
    let config = utils::ReplicationTestConfiguration {
        continuous: false,
        ..Default::default()
    };

    let context = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor),
        default_collection_property_decryptor: Some(decryptor_err_permanent),
        ..Default::default()
    };

    let mut tester = utils::ReplicationTwoDbsTester::new(config.clone(), Box::new(context));

    tester.test(|local_db, central_db, repl| {
        // Save doc 'foo' with an encrypted property in central
        {
            let mut doc_db1 = Document::new_with_id("foo");

            let doc = r#"{"i":1234,"encrypted$s":{"alg":"CB_MOBILE_CUSTOM","ciphertext":"EkRVQ0RvVV5TQklARFlfXhI="}}"#;
            doc_db1.set_properties_as_json(&doc).unwrap();

            default_collection(central_db)
                .save_document_with_concurency_control(
                    &mut doc_db1,
                    ConcurrencyControl::FailOnConflict,
                )
                .expect("save");
        }

        assert!(default_collection(central_db).get_document("foo").is_ok());

        // Manually trigger the replication
        repl.start(false);

        // Check document is not replicated in local because of the decryption error
        thread::sleep(Duration::from_secs(5));
        assert!(default_collection(local_db).get_document("foo").is_err());
    });

    // Change local DB replicator to make the decryption work
    let context = ReplicationConfigurationContext {
        default_collection_property_encryptor: Some(encryptor),
        default_collection_property_decryptor: Some(decryptor),
        ..Default::default()
    };

    tester.change_replicator(config, Box::new(context));

    tester.test(|local_db, _, repl| {
        // Manually trigger the replication
        repl.start(false);

        // Check document is not replicated in local
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db).get_document("foo").is_err(),
            None
        ));
    });

    tester.test(|local_db, central_db, repl| {
        // Make sure the previous one-shot replication is over, otherwise `start` is a no-op
        assert!(utils::wait_for_replicator_stopped(repl, None));

        // Create new revision for document 'foo' in central
        let mut doc = default_collection(central_db).get_document("foo").unwrap();
        let mut props = doc.mutable_properties();
        props.at("i").put_i64(1235);

        default_collection(central_db)
            .save_document_with_concurency_control(&mut doc, ConcurrencyControl::FailOnConflict)
            .expect("save");

        // Manually trigger the replication
        repl.start(false);

        // Check document is replicated in local
        assert!(utils::check_callback_with_wait(
            || default_collection(local_db).get_document("foo").is_ok(),
            None
        ));
    });
}

#[cfg(feature = "unsafe-threads-test")]
mod unsafe_test {
    use super::*;

    #[test]
    #[cfg(feature = "enterprise")]
    fn continuous() {
        let config = utils::ReplicationTestConfiguration {
            continuous: false,
            ..Default::default()
        };

        let mut tester = utils::ReplicationTwoDbsTester::new(
            config.clone(),
            Box::new(ReplicationConfigurationContext::default()),
        );

        tester.test(|local_db, central_db, repl| {
            // Save doc
            utils::add_doc(local_db, "foo", 1234, "Hello World!");

            // Check the replication process is not running automatically
            assert!(!utils::check_callback_with_wait(
                || default_collection(central_db).get_document("foo").is_ok(),
                None
            ));

            // Manually trigger the replication
            repl.start(false);

            // Check the replication was successful
            assert!(utils::check_callback_with_wait(
                || default_collection(central_db).get_document("foo").is_ok(),
                None
            ));
        });
    }
}
