// Replicators created from several threads at once (the library's CBLReplicator_Create isn't safe
// to call concurrently: `Replicator::new` takes a lock around it).
#![cfg(feature = "enterprise")]
extern crate couchbase_lite;

use self::couchbase_lite::*;
use std::collections::HashMap;

pub mod utils;

#[allow(deprecated)] // ReplicatorConfiguration::database, channels and document_ids: the struct must name them
fn config(source: &Database, target: &Database) -> ReplicatorConfiguration {
    ReplicatorConfiguration {
        database: None,
        endpoint: Endpoint::new_with_local_db(target),
        replicator_type: ReplicatorType::Push,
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
        collections: Some(vec![ReplicationCollection {
            collection: source.default_collection_or_error().unwrap(),
            conflict_resolver: None,
            push_filter: None,
            pull_filter: None,
            channels: MutableArray::default(),
            document_ids: MutableArray::default(),
        }]),
        accept_parent_domain_cookies: false,
        accept_only_self_signed_server_certificate: false,
    }
}

#[test]
fn replicators_can_be_created_from_many_threads_at_once() {
    const THREADS: usize = 12;
    const PER_THREAD: usize = 15;

    let barrier = std::sync::Arc::new(std::sync::Barrier::new(THREADS));
    let workers: Vec<_> = (0..THREADS)
        .map(|n| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let tmp = tempdir::TempDir::new(&format!("repl-threads-{n}")).unwrap();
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
                let (source, target) = (open("source"), open("target"));
                // every thread starts creating at the same moment
                barrier.wait();
                for _ in 0..PER_THREAD {
                    let replicator = Replicator::new(config(&source, &target), Box::default())
                        .expect("create a replicator");
                    drop(replicator);
                }
                drop((source, target));
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("a thread failed");
    }
}
