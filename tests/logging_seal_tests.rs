// The log configuration is process-wide and sealed by the first opened database, so this
// scenario has its own test binary and a single test.
extern crate couchbase_lite;

use self::couchbase_lite::logging::*;
use self::couchbase_lite::*;

pub mod utils;

#[test]
fn log_config_can_be_set_until_the_first_database_is_opened() {
    assert!(!is_sealed());
    LogConfig::new()
        .console(ConsoleLogSink {
            level: Level::Error,
            domains: DomainMask::ALL,
        })
        .init()
        .expect("nothing opened yet");
    assert_eq!(console_log_sink().level, Level::Error);

    let dir = tempdir::TempDir::new("cbl_seal").unwrap();
    let db = Database::open(
        "sealed",
        Some(DatabaseConfiguration {
            directory: dir.path(),
            #[cfg(feature = "enterprise")]
            encryption_key: None,
        }),
    )
    .unwrap();
    assert!(is_sealed());

    let refused = LogConfig::new()
        .console(ConsoleLogSink {
            level: Level::Debug,
            domains: DomainMask::ALL,
        })
        .init();
    assert_eq!(refused, Err(LogInitError::AlreadySealed));
    assert_eq!(console_log_sink().level, Level::Error, "unchanged");
    db.delete().unwrap();
}
