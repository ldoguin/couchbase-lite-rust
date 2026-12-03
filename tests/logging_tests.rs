// Log sinks are process-wide, so these tests live in their own test binary.
extern crate couchbase_lite;

use self::couchbase_lite::logging::*;
use self::couchbase_lite::*;

pub mod utils;

// Couchbase Lite 4.1.3 can deadlock (two threads waiting on locks inside its logging code) when a
// log sink is reconfigured while another thread logs, so these tests, which reconfigure sinks and
// open databases, must not overlap. cargo runs tests in parallel: take this lock in every test.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

// The setters were removed from the public API (see `LogConfig`): these tests deliberately change
// sinks with databases open, which is only safe because they never overlap.
fn set_console_log_sink(sink: ConsoleLogSink) {
    unsafe { LogConfig::new().console(sink).apply_unchecked() }
}

fn set_custom_log_sink(sink: CustomLogSink) {
    unsafe { LogConfig::new().custom(sink).apply_unchecked() }
}

fn set_file_log_sink(sink: &FileLogSink) {
    unsafe { LogConfig::new().file(sink.clone()).apply_unchecked() }
}

fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn console_sink_can_be_read_back() {
    let _serial = one_at_a_time();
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
    let _serial = one_at_a_time();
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
    let _serial = one_at_a_time();
    let sink = FileLogSink::new(Level::Info, "somewhere");
    assert_eq!(sink.max_kept_files, 2);
    assert_eq!(sink.max_size, 512 * 1024);
    assert!(!sink.use_plaintext);
    assert!(sink.plaintext().use_plaintext);
}

static CUSTOM_MESSAGES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn count_messages(_domain: Domain, _level: Level, _message: &str) {
    CUSTOM_MESSAGES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

// The callback lives in a lock (it is written while Couchbase Lite threads may be logging).
#[test]
fn custom_sink_callback_is_called_and_can_be_read_back() {
    let _serial = one_at_a_time();
    assert!(custom_log_sink().callback.is_none(), "disabled by default");

    set_custom_log_sink(CustomLogSink {
        level: Level::Verbose,
        callback: Some(count_messages),
        domains: DomainMask::ALL,
    });
    let sink = custom_log_sink();
    assert_eq!(sink.level, Level::Verbose);
    assert!(sink.callback.is_some());

    {
        let db_dir = tempdir::TempDir::new("cbl_custom_log").unwrap();
        let db = Database::open(
            "custom",
            Some(DatabaseConfiguration {
                directory: db_dir.path(),
                #[cfg(feature = "enterprise")]
                encryption_key: None,
            }),
        )
        .unwrap();
        let mut doc = Document::new_with_id("a");
        doc.mutable_properties().at("x").put_i64(1);
        db.default_collection_or_error()
            .unwrap()
            .save_document(&mut doc)
            .unwrap();
        db.delete().unwrap();
    }
    assert!(
        CUSTOM_MESSAGES.load(std::sync::atomic::Ordering::SeqCst) > 0,
        "the custom sink received no messages"
    );

    // Replacing the callback while logging is going on elsewhere must be safe
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let noisy = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let dir = tempdir::TempDir::new("cbl_custom_log2").unwrap();
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                let db = Database::open(
                    "noisy",
                    Some(DatabaseConfiguration {
                        directory: dir.path(),
                        #[cfg(feature = "enterprise")]
                        encryption_key: None,
                    }),
                )
                .unwrap();
                db.delete().unwrap();
            }
        })
    };
    for i in 0..200 {
        set_custom_log_sink(CustomLogSink {
            level: Level::Verbose,
            callback: if i % 2 == 0 {
                Some(count_messages)
            } else {
                None
            },
            domains: DomainMask::ALL,
        });
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    noisy.join().unwrap();

    set_custom_log_sink(CustomLogSink {
        level: Level::None,
        callback: None,
        domains: DomainMask::ALL,
    });
}
