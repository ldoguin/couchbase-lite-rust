// Ownership of the objects the C API hands out: freed exactly once, never shared by a clone.
// A double free shows up as a crash (heap corruption), a missing free as a leak.
extern crate couchbase_lite;

use self::couchbase_lite::*;

pub mod utils;

// Cloning an Endpoint used to copy the C pointer, so dropping both freed it twice.
#[test]
fn cloned_endpoints_are_independent_objects() {
    let original = Endpoint::new_with_url("ws://127.0.0.1:4984/db").unwrap();
    let clone = original.clone();
    assert_eq!(original, clone);
    assert_eq!(clone.url.as_deref(), Some("ws://127.0.0.1:4984/db"));
    assert_ne!(
        original.get_ref(),
        clone.get_ref(),
        "a clone is its own C object"
    );

    drop(original);
    // The clone must still be a valid endpoint after the original is gone
    let again = clone.clone();
    drop(clone);
    assert_eq!(again.url.as_deref(), Some("ws://127.0.0.1:4984/db"));

    assert_ne!(
        again,
        Endpoint::new_with_url("ws://127.0.0.1:4984/other").unwrap()
    );
}

#[test]
fn endpoints_and_authenticators_can_be_created_and_dropped_in_bulk() {
    for i in 0..20_000 {
        let endpoint =
            Endpoint::new_with_url(&format!("ws://127.0.0.1:{}/db", 1000 + i % 100)).unwrap();
        drop(endpoint.clone());
        drop(endpoint);
        let auth = Authenticator::create_password("user", "secret");
        drop(auth.clone());
        drop(auth);
        drop(Authenticator::create_session(
            "session-id",
            "SyncGatewaySession",
        ));
    }
}

#[test]
fn authenticator_clones_keep_their_credentials_and_hide_secrets() {
    let password = Authenticator::create_password("ada", "correct horse battery staple");
    let session = Authenticator::create_session("0123456789abcdef", "SyncGatewaySession");

    let password_clone = password.clone();
    let session_clone = session.clone();
    assert_eq!(password, password_clone);
    assert_eq!(session, session_clone);
    assert_ne!(
        password,
        Authenticator::create_password("ada", "another password")
    );
    assert_ne!(password, session);
    assert_ne!(password.get_ref(), password_clone.get_ref());

    drop(password);
    drop(session);
    // Still usable after the originals are gone
    assert_eq!(
        password_clone,
        Authenticator::create_password("ada", "correct horse battery staple")
    );

    // Debug output can't leak the secrets
    let shown = format!("{password_clone:?} {session_clone:?}");
    assert!(
        shown.contains("ada") && shown.contains("SyncGatewaySession"),
        "{shown}"
    );
    assert!(
        !shown.contains("correct horse"),
        "password leaked in Debug: {shown}"
    );
    assert!(
        !shown.contains("0123456789abcdef"),
        "session id leaked in Debug: {shown}"
    );
}

// A cloned local-database endpoint is a working endpoint: replicate through it.
#[test]
#[cfg(feature = "enterprise")]
#[allow(deprecated)] // ReplicatorConfiguration::database, channels and document_ids: the struct must name them
fn replication_through_a_cloned_local_database_endpoint() {
    use std::collections::HashMap;

    utils::init_logging();
    let tmp = tempdir::TempDir::new("ownership").unwrap();
    let open = |name: &str| {
        Database::open(
            name,
            Some(DatabaseConfiguration {
                directory: tmp.path(),
                encryption_key: None,
            }),
        )
        .unwrap()
    };
    let source = open("source");
    let target = open("target");

    let mut doc = Document::new_with_id("doc");
    doc.mutable_properties().at("k").put_string("v");
    source
        .default_collection_or_error()
        .unwrap()
        .save_document(&mut doc)
        .unwrap();

    let endpoint = Endpoint::new_with_local_db(&target);
    assert!(endpoint.local_database().is_some());
    let cloned = endpoint.clone();
    assert_eq!(endpoint, cloned);
    drop(endpoint);

    let mut replicator = Replicator::new(
        ReplicatorConfiguration {
            database: Some(source.clone()),
            endpoint: cloned,
            replicator_type: ReplicatorType::Push,
            continuous: false,
            disable_auto_purge: true,
            max_attempts: 1,
            max_attempt_wait_time: 10,
            heartbeat: 30,
            authenticator: Some(Authenticator::create_password("u", "p").clone()),
            proxy: None,
            headers: HashMap::new(),
            pinned_server_certificate: None,
            trusted_root_certificates: None,
            channels: MutableArray::default(),
            document_ids: MutableArray::default(),
            collections: None,
            accept_parent_domain_cookies: false,
            accept_only_self_signed_server_certificate: false,
        },
        Box::default(),
    )
    .unwrap();
    replicator.start(false);

    assert!(
        utils::check_callback_with_wait(
            || target
                .default_collection_or_error()
                .unwrap()
                .get_document("doc")
                .is_ok(),
            Some(15)
        ),
        "the document did not replicate through the cloned endpoint"
    );
    assert!(utils::wait_for_replicator_stopped(&replicator, Some(10)));
    drop(replicator);
    source.delete().unwrap();
    target.delete().unwrap();
}

// An authenticator built from a TLS identity keeps the identity alive, and clones are separate.
#[test]
#[cfg(feature = "enterprise")]
fn certificate_authenticators_hold_their_identity() {
    let mut attrs = MutableDict::new();
    attrs.at("CN").put_string("ownership-test");
    let identity = TLSIdentity::create(false, &attrs, None, None).unwrap();

    let auth = Authenticator::create_certificate(&identity);
    let clone = auth.clone();
    assert_eq!(auth, clone);
    assert_ne!(auth.get_ref(), clone.get_ref());
    drop(identity); // the authenticator keeps its own reference
    drop(auth);
    assert_eq!(format!("{clone:?}"), "Authenticator::Certificate");
}
