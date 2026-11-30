// Log sinks are process-wide, so these tests live in their own test binary.
extern crate couchbase_lite;

use self::couchbase_lite::logging::*;
use self::couchbase_lite::*;

pub mod utils;

#[test]
fn console_sink_can_be_read_back() {
    let original = console_log_sink();
    assert_eq!(original.level, Level::Warning, "warnings and up by default");

    set_console_log_sink(ConsoleLogSink {
        level: Level::Error,
        domains: DomainMask::DATABASE | DomainMask::QUERY,
    });
    let changed = console_log_sink();
    assert_eq!(changed.level, Level::Error);
    assert_eq!(changed.domains, DomainMask::DATABASE | DomainMask::QUERY);

    set_console_log_sink(original);
}

#[test]
fn file_sink_writes_log_files_and_can_be_read_back() {
    let disabled = file_log_sink();
    assert_eq!(disabled.level, Level::None, "disabled by default");

    let dir = tempdir::TempDir::new("cbl_logs").unwrap();
    let dir_path = dir.path().to_string_lossy().to_string();
    let sink = FileLogSink {
        max_kept_files: 3,
        max_size: 1 << 20,
        ..FileLogSink::new(Level::Verbose, dir_path.clone()).plaintext()
    };
    set_file_log_sink(&sink);
    assert_eq!(file_log_sink(), sink);

    // Generate some log traffic
    {
        let db_dir = tempdir::TempDir::new("cbl_logs_db").unwrap();
        let db = Database::open(
            "logged",
            Some(DatabaseConfiguration {
                directory: db_dir.path(),
                #[cfg(feature = "enterprise")]
                encryption_key: None,
            }),
        )
        .unwrap();
        let collection = db.default_collection_or_error().unwrap();
        let mut doc = Document::new_with_id("a");
        doc.mutable_properties().at("x").put_i64(1);
        collection.save_document(&mut doc).unwrap();
        db.delete().unwrap();
    }

    // Disable the sink, which releases the log files (an open file can't be removed on Windows)
    set_file_log_sink(&FileLogSink::new(Level::None, dir_path));
    assert_eq!(file_log_sink().level, Level::None);

    let files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        files.iter().any(|f| f.ends_with(".cbllog")),
        "expected log files, found {files:?}"
    );
}

#[test]
fn default_file_sink_settings_come_from_couchbase_lite() {
    let sink = FileLogSink::new(Level::Info, "somewhere");
    assert_eq!(sink.max_kept_files, 2);
    assert_eq!(sink.max_size, 512 * 1024);
    assert!(!sink.use_plaintext);
    assert!(sink.plaintext().use_plaintext);
}
