// Full-text indexes. The log sink is process-wide and sealed by the first database, so this file
// configures it first and has its own test binary.
extern crate couchbase_lite;

use self::couchbase_lite::index::FullTextIndexConfiguration;
use self::couchbase_lite::logging::*;
use self::couchbase_lite::*;
use std::sync::Mutex;

static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn remember(_domain: Domain, level: Level, message: &str) {
    // Level is ordered by severity: Debug < Verbose < Info < Warning < Error < None
    if (level as u8) >= (Level::Warning as u8) && level != Level::None {
        WARNINGS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(message.to_string());
    }
}

fn search(db: &Database, index: &str, text: &str) -> Vec<String> {
    let query = Query::new(
        db,
        QueryLanguage::N1QL,
        &format!("SELECT META().id AS id FROM _ WHERE MATCH({index}, '{text}') ORDER BY RANK({index}) DESC"),
    )
    .expect("create the query");
    let mut results = query.execute().expect("run the query");
    let mut ids = Vec::new();
    while let Some(row) = results.next_row() {
        ids.push(row.get(0).as_string().unwrap().to_string());
    }
    ids
}

#[test]
fn full_text_index_without_a_language_logs_no_warning() {
    LogConfig::new()
        .custom(CustomLogSink {
            level: Level::Warning,
            callback: Some(remember),
            domains: DomainMask::ALL,
        })
        .init()
        .expect("nothing opened yet");

    let dir = tempdir::TempDir::new("cbl_fts").unwrap();
    let db = Database::open(
        "fts",
        Some(DatabaseConfiguration {
            directory: dir.path(),
            #[cfg(feature = "enterprise")]
            encryption_key: None,
        }),
    )
    .unwrap();
    let collection = db.default_collection_or_error().unwrap();
    for (id, text) in [
        ("a", "rust is fast"),
        ("b", "nushell pipelines"),
        ("c", "rust and nushell"),
    ] {
        let mut doc = Document::new_with_id(id);
        doc.mutable_properties().at("text").put_string(text);
        collection.save_document(&mut doc).unwrap();
    }

    // No language: no stemming, and no warning about a language code ''
    let plain = FullTextIndexConfiguration::new(QueryLanguage::N1QL, "text", false, None, None)
        .expect("configuration");
    collection
        .create_full_text_index("plain_idx", &plain)
        .expect("create the index");
    let mut ids = search(&db, "plain_idx", "rust");
    ids.sort();
    assert_eq!(ids, ["a", "c"]);

    // With a language, the same words are found and stemming applies ("pipeline" matches "pipelines")
    let english =
        FullTextIndexConfiguration::new(QueryLanguage::N1QL, "text", true, Some("en"), None)
            .expect("configuration");
    collection
        .create_full_text_index("english_idx", &english)
        .expect("create the index");
    assert_eq!(search(&db, "english_idx", "pipeline"), ["b"]);

    let warnings = WARNINGS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(
        warnings.iter().all(|w| !w.contains("stemming")),
        "unexpected warnings: {warnings:?}"
    );
    db.delete().unwrap();
}
