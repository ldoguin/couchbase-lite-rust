// Filters and conflict resolvers set on a ReplicationCollection must be the ones that run for that
// collection (they used to be ignored in favour of the replicator-wide context, and a collection
// resolver with an empty context resolved every conflict by deleting the document).
#![cfg(feature = "enterprise")]
extern crate couchbase_lite;

use self::couchbase_lite::*;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

pub mod utils;

fn open(dir: &tempdir::TempDir, name: &str) -> Database {
    Database::open(
        name,
        Some(DatabaseConfiguration {
            directory: dir.path(),
            encryption_key: None,
        }),
    )
    .unwrap()
}

#[allow(deprecated)] // ReplicatorConfiguration::database, channels and document_ids: the struct must name them
fn replicator(
    _source: &Database,
    target: &Database,
    replicator_type: ReplicatorType,
    collection: ReplicationCollection,
) -> Replicator {
    Replicator::new(
        ReplicatorConfiguration {
            database: None,
            endpoint: Endpoint::new_with_local_db(target),
            replicator_type,
            continuous: false,
            disable_auto_purge: true,
            max_attempts: 1,
            max_attempt_wait_time: 10,
            heartbeat: 30,
            authenticator: None,
            proxy: None,
            headers: HashMap::new(),
            pinned_server_certificate: None,
            trusted_root_certificates: None,
            channels: MutableArray::default(),
            document_ids: MutableArray::default(),
            collections: Some(vec![collection]),
            accept_parent_domain_cookies: false,
            accept_only_self_signed_server_certificate: false,
        },
        // Nothing replicator-wide: only the collection's own callbacks are set
        Box::default(),
    )
    .unwrap()
}

fn collection_config(db: &Database) -> ReplicationCollection {
    ReplicationCollection {
        collection: db.default_collection_or_error().unwrap(),
        conflict_resolver: None,
        push_filter: None,
        pull_filter: None,
        channels: MutableArray::default(),
        document_ids: MutableArray::default(),
    }
}

fn save(db: &Database, id: &str, i: i64) {
    let collection = db.default_collection_or_error().unwrap();
    let mut doc = collection
        .get_document(id)
        .unwrap_or_else(|_| Document::new_with_id(id));
    doc.mutable_properties().at("i").put_i64(i);
    collection.save_document(&mut doc).unwrap();
}

fn read(db: &Database, id: &str) -> Option<i64> {
    db.default_collection_or_error()
        .unwrap()
        .get_document(id)
        .ok()
        // a deleted document still reads, with no properties
        .filter(|d| !d.is_deleted())
        .map(|d| d.properties().get("i").as_i64_or_0())
}

fn run_to_completion(mut replicator: Replicator) {
    replicator.start(false);
    assert!(utils::wait_for_replicator_stopped(&replicator, Some(20)));
}

#[test]
fn a_collection_push_filter_decides_what_is_pushed() {
    utils::init_logging();
    let tmp = tempdir::TempDir::new("repl-cb-filter").unwrap();
    let (source, target) = (open(&tmp, "source"), open(&tmp, "target"));
    save(&source, "keep", 1);
    save(&source, "skip", 2);

    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let mut collection = collection_config(&source);
    collection.push_filter = Some(Box::new(move |doc, _deleted, _removed| {
        seen.fetch_add(1, Ordering::SeqCst);
        doc.id() != "skip"
    }));
    run_to_completion(replicator(
        &source,
        &target,
        ReplicatorType::Push,
        collection,
    ));

    assert!(calls.load(Ordering::SeqCst) >= 2, "the filter never ran");
    assert_eq!(read(&target, "keep"), Some(1));
    assert_eq!(read(&target, "skip"), None, "the filter was ignored");
}

#[test]
fn a_collection_pull_filter_decides_what_is_pulled() {
    utils::init_logging();
    let tmp = tempdir::TempDir::new("repl-cb-pull").unwrap();
    let (local, remote) = (open(&tmp, "local"), open(&tmp, "remote"));
    save(&remote, "keep", 1);
    save(&remote, "skip", 2);

    let mut collection = collection_config(&local);
    collection.pull_filter = Some(Box::new(|doc, _deleted, _removed| doc.id() != "skip"));
    run_to_completion(replicator(
        &local,
        &remote,
        ReplicatorType::Pull,
        collection,
    ));

    assert_eq!(read(&local, "keep"), Some(1));
    assert_eq!(read(&local, "skip"), None, "the filter was ignored");
}

// Makes `i` differ on both sides of a document that was in sync
fn conflicting_databases(tmp: &tempdir::TempDir) -> (Database, Database) {
    let (local, remote) = (open(tmp, "local"), open(tmp, "remote"));
    save(&local, "doc", 0);
    let mut collection = collection_config(&local);
    collection.conflict_resolver = None;
    run_to_completion(replicator(
        &local,
        &remote,
        ReplicatorType::Push,
        collection,
    ));
    assert_eq!(read(&remote, "doc"), Some(0));
    save(&local, "doc", 1);
    save(&remote, "doc", 2);
    (local, remote)
}

#[test]
fn a_collection_conflict_resolver_can_return_a_document_it_made() {
    utils::init_logging();
    let tmp = tempdir::TempDir::new("repl-cb-merge").unwrap();
    let (local, remote) = conflicting_databases(&tmp);

    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let mut collection = collection_config(&local);
    collection.conflict_resolver = Some(Box::new(move |id, local_doc, remote_doc| {
        seen.fetch_add(1, Ordering::SeqCst);
        assert_eq!(id, "doc");
        let (l, r) = (local_doc.unwrap(), remote_doc.unwrap());
        let mut merged = l.mutable_copy();
        let sum = l.properties().get("i").as_i64_or_0() + r.properties().get("i").as_i64_or_0();
        merged.mutable_properties().at("i").put_i64(sum * 100);
        Some(merged)
    }));
    run_to_completion(replicator(
        &local,
        &remote,
        ReplicatorType::PushAndPull,
        collection,
    ));

    assert_eq!(calls.load(Ordering::SeqCst), 1, "the resolver was ignored");
    assert_eq!(read(&local, "doc"), Some(300));
}

#[test]
fn a_collection_conflict_resolver_can_choose_the_remote_or_delete() {
    utils::init_logging();
    for (keep_remote, expected) in [(true, Some(2)), (false, None)] {
        let tmp = tempdir::TempDir::new("repl-cb-choose").unwrap();
        let (local, remote) = conflicting_databases(&tmp);

        let mut collection = collection_config(&local);
        collection.conflict_resolver = Some(Box::new(
            move |_, _, remote_doc| {
                if keep_remote { remote_doc } else { None }
            },
        ));
        run_to_completion(replicator(
            &local,
            &remote,
            ReplicatorType::Pull,
            collection,
        ));
        assert_eq!(read(&local, "doc"), expected, "keep_remote={keep_remote}");
    }
}
