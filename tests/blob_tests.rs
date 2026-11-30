extern crate couchbase_lite;

use self::couchbase_lite::*;
use utils::{LeakChecker, default_collection, init_logging};
use std::io::{Read, Write};

pub mod utils;

// ── create / attach / read ────────────────────────────────────────────────────

// create_blob stores the content immediately; documents only hold the reference, so the
// content is readable whether or not any document is ever saved.
#[test]
fn create_blob_stores_content_immediately() {
    utils::with_db(|db| {
        let blob = db
            .create_blob(b"hello blob", "text/plain")
            .expect("create_blob");
        assert!(blob.digest().starts_with("sha1-"), "{}", blob.digest());
        assert_eq!(blob.length(), 10);
        assert_eq!(blob.content_type(), Some("text/plain"));
        assert!(blob.exists(db).unwrap());
        assert_eq!(blob.load(db).unwrap(), b"hello blob");
    });
}

// Attach a reference to a document, save, reload: the property is a blob whose content loads,
// both through BlobRef and through the document value's Blob handle.
#[test]
fn put_blob_round_trip() {
    utils::with_db(|db| {
        let blob = db.create_blob(b"attached", "text/plain").unwrap();
        let mut doc = Document::new_with_id("blob_doc");
        doc.mutable_properties().at("attachment").put_blob(&blob);
        assert!(doc.properties().get("attachment").is_blob());
        default_collection(db)
            .save_document(&mut doc)
            .expect("save");

        let doc = default_collection(db).get_document("blob_doc").unwrap();
        let stored = doc.properties().get("attachment").as_blob().expect("blob");
        assert_eq!(stored.to_ref(), blob);
        assert_eq!(stored.load_content().unwrap(), b"attached");
    });
}

// The Blob handle from a document stays valid after the Document is dropped (retain in
// Blob::from_value), and clones are independent.
#[test]
fn blob_handle_outlives_document_and_clones() {
    utils::with_db(|db| {
        let blob = db
            .create_blob(b"clone me", "application/octet-stream")
            .unwrap();
        let mut doc = Document::new_with_id("clone_doc");
        doc.mutable_properties().at("b").put_blob(&blob);
        default_collection(db).save_document(&mut doc).unwrap();

        let handle = {
            let doc = default_collection(db).get_document("clone_doc").unwrap();
            doc.properties().get("b").as_blob().expect("blob")
        };
        let cloned = handle.clone();
        drop(handle);
        assert_eq!(cloned.load_content().unwrap(), b"clone me");
    });
}

// as_blob() on a non-blob value must return None without panicking.
#[test]
fn as_blob_returns_none_for_non_blob() {
    init_logging();
    let _leak_checker = LeakChecker::new();

    let mut doc = Document::new_with_id("no_blob");
    doc.mutable_properties().at("x").put_i64(42);
    assert!(doc.properties().get("x").as_blob().is_none());
}

// The stored blob exposes the standard metadata keys.
#[test]
fn blob_properties() {
    utils::with_db(|db| {
        let blob = db
            .create_blob(b"digest me", "text/plain")
            .unwrap()
            .open(db)
            .unwrap();
        let props = blob.properties();
        assert_eq!(props.get("@type").as_string(), Some("blob"));
        assert_eq!(props.get("length").as_i64_or_0(), 9);
        assert_eq!(props.get("content_type").as_string(), Some("text/plain"));
        assert_eq!(props.get("digest").as_string(), Some(blob.digest()));
    });
}

// ── streaming ─────────────────────────────────────────────────────────────────

#[test]
fn blob_writer_multi_chunk() {
    utils::with_db(|db| {
        let chunks: &[&[u8]] = &[b"chunk-one-", b"chunk-two-", b"chunk-three"];
        let expected: Vec<u8> = chunks.concat();

        let mut writer = db.blob_writer().expect("blob_writer");
        for chunk in chunks {
            writer.write_all(chunk).unwrap();
        }
        let blob = writer.finish("text/plain").expect("finish");
        assert_eq!(blob.length(), expected.len() as u64);
        assert_eq!(blob.load(db).unwrap(), expected);
    });
}

// Dropping a writer without finishing discards it cleanly (with_db checks for leaks).
#[test]
fn blob_writer_dropped_without_finish() {
    utils::with_db(|db| {
        let mut writer = db.blob_writer().unwrap();
        writer.write_all(b"abandoned").unwrap();
        drop(writer);
    });
}

#[test]
fn blob_reader_streaming_and_small_buffer() {
    utils::with_db(|db| {
        let data = b"abcdefghijklmnopqrstuvwxyz";
        let blob = db
            .create_blob(data, "text/plain")
            .unwrap()
            .open(db)
            .unwrap();

        let mut buf = Vec::new();
        blob.open_content().unwrap().read_to_end(&mut buf).unwrap();
        assert_eq!(buf, data);

        let mut reader = blob.open_content().unwrap();
        let mut result = Vec::new();
        let mut chunk = [0u8; 4];
        loop {
            let n = reader.read(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            result.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(result, data);
    });
}

// ── lifecycle ─────────────────────────────────────────────────────────────────

// Unreferenced content is removed by compaction; referenced content is kept.
#[test]
fn compaction_keeps_only_referenced_blobs() {
    utils::with_db(|db| {
        let kept = db.create_blob(b"referenced blob", "text/plain").unwrap();
        let dropped = db.create_blob(b"orphan blob", "text/plain").unwrap();
        let mut doc = Document::new_with_id("ref_doc");
        doc.mutable_properties().at("b").put_blob(&kept);
        default_collection(db).save_document(&mut doc).unwrap();

        assert!(
            Blob::delete_from_database(db, kept.digest()).is_err(),
            "still referenced"
        );
        Blob::delete_from_database(db, dropped.digest()).expect("orphan is removed");
        assert!(kept.exists(db).unwrap());
        assert!(!dropped.exists(db).unwrap());
        assert!(dropped.open(db).is_err());
    });
}

// ── reference checks ──────────────────────────────────────────────────────────

const MISSING_DIGEST: &str = "sha1-AAAAAAAAAAAAAAAAAAAAAAAAAAA=";

#[test]
fn missing_blobs_reports_foreign_references_with_paths() {
    utils::with_db(|db| {
        let present = db.create_blob(b"present", "text/plain").unwrap();
        let mut doc = Document::new_with_id("refs");
        doc.set_properties_as_json(&format!(
            r#"{{"ok":{{"@type":"blob","digest":"{}","length":7}},
                "list":[1,{{"x":{{"@type":"blob","digest":"{MISSING_DIGEST}","length":3}}}}]}}"#,
            present.digest()
        ))
        .unwrap();

        let all = blob::blob_references(&doc);
        assert_eq!(all.len(), 2);
        let missing = blob::missing_blobs(db, &doc).unwrap();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].path, "list[1].x");
        assert_eq!(missing[0].digest, MISSING_DIGEST);
    });
}
