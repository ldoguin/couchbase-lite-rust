// Couchbase Lite Blob class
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

//! Blobs: binary content stored in a database and referenced from documents.
//!
//! Blob content is always stored in the database first, then referenced:
//!
//! ```ignore
//! let cover: BlobRef = db.create_blob(&png, "image/png")?;     // content stored now
//! doc.mutable_properties().at("cover").put_blob(&cover);       // just a reference
//! let bytes = cover.load(&db)?;
//! ```
//!
//! Large content can be streamed in with [`Database::blob_writer`] and read back as a stream
//! with [`BlobRef::open`] and [`Blob::open_content`].
//!
//! Couchbase Lite C also allows blobs whose content is only stored when their document is
//! saved. That content is silently lost if the blob object is released before the save, so this
//! API does not expose such blobs at all.

use crate::{
    CblRef, Database, Dict, FleeceReference, MutableDict, Result, Slot, check_io, check_ptr,
    failure, release, retain,
    slice::{from_bytes, from_str},
    c_api::{
        CBLBlob, CBLBlobReadStream, CBLBlobReader_Close, CBLBlobReader_Read, CBLBlobWriteStream,
        CBLBlobWriter_Close, CBLBlobWriter_Create, CBLBlobWriter_Write, CBLBlob_Content,
        CBLBlob_ContentType, CBLBlob_CreateWithData, CBLBlob_CreateWithStream, CBLBlob_Digest,
        CBLBlob_Length, CBLBlob_OpenContentStream, CBLBlob_Properties, CBLDatabase_GetBlob,
        CBLDatabase_SaveBlob, CBLError, FLDict_GetBlob, FLValue_AsDict,
    },
};

use std::ffi::c_void;

//////// CREATING BLOBS

impl Database {
    /// Stores `data` as a blob in this database and returns a reference to it, which documents
    /// can store with [`Slot::put_blob`] (or by serializing it, with feature `serde`).
    ///
    /// The content stays in the database while a document references it; unreferenced content
    /// is removed when the database is compacted.
    ///
    /// # Log warning
    ///
    /// The first time a document referencing the blob is saved, Couchbase Lite logs a warning at
    /// the `Database` domain: *"New blob instance looked up with digest … was not found; the blob
    /// might have already been installed"*. It is expected and harmless: Couchbase Lite looks for a
    /// new blob whose content the save has to install, and finds none because the content was
    /// installed here, which is what makes a lost blob impossible. Raise the console log level
    /// above `Warning` (see [`crate::logging`]) to hide it.
    pub fn create_blob(&self, data: &[u8], content_type: &str) -> Result<BlobRef> {
        let blob = unsafe {
            Blob {
                cbl_ref: CBLBlob_CreateWithData(
                    from_str(content_type).get_ref(),
                    from_bytes(data).get_ref(),
                ),
            }
        };
        blob.store(self)
    }

    /// Opens a stream to write a blob's content piece by piece; call [`BlobWriter::finish`]
    /// to store it and get its reference.
    pub fn blob_writer(&self) -> Result<BlobWriter<'_>> {
        unsafe {
            check_ptr(
                |err| CBLBlobWriter_Create(self.get_ref(), err),
                |stream| BlobWriter {
                    stream_ref: stream,
                    db: self,
                },
            )
        }
    }
}

//////// BLOB REFERENCES

/// A reference to blob content stored in a database, as it appears in document properties
/// (`{"@type":"blob", "digest":…, "length":…, "content_type":…}`).
///
/// It is obtained from [`Database::create_blob`], [`BlobWriter::finish`], [`Blob::to_ref`],
/// or by deserializing a stored document (feature `serde`), so it always names content that was
/// stored in some database. A reference read from untrusted input, or copied from another
/// database, may not: [`missing_blobs`] finds those.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(
        try_from = "crate::fleece_serde::BlobRepr",
        into = "crate::fleece_serde::BlobRepr"
    )
)]
pub struct BlobRef {
    pub(crate) digest: String,
    pub(crate) length: u64,
    pub(crate) content_type: Option<String>,
}

impl BlobRef {
    /// Base64 SHA-1 digest identifying the content, e.g. `"sha1-…"`.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Length of the content in bytes.
    pub fn length(&self) -> u64 {
        self.length
    }

    /// MIME type of the content, if known.
    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    /// Whether the content is stored in `db`.
    pub fn exists(&self, db: &Database) -> Result<bool> {
        Ok(Blob::get_from_database(db, &self.digest)?.is_some())
    }

    /// Opens the stored blob, to read its content (possibly as a stream).
    /// Fails with `NotFound` if the content is not in `db`.
    pub fn open(&self, db: &Database) -> Result<Blob> {
        Blob::lookup(db, &self.to_mutable_dict())?
            .ok_or_else(|| crate::Error::cbl_error(crate::CouchbaseLiteError::NotFound))
    }

    /// Reads the whole content from `db`. This can allocate a lot of memory for large blobs;
    /// use [`BlobRef::open`] and [`Blob::open_content`] to stream it instead.
    pub fn load(&self, db: &Database) -> Result<Vec<u8>> {
        self.open(db)?.load_content()
    }

    fn to_mutable_dict(&self) -> MutableDict {
        let mut dict = MutableDict::new();
        dict.at("@type").put_string("blob");
        dict.at("digest").put_string(&self.digest);
        dict.at("length").put_i64(self.length as i64);
        if let Some(content_type) = &self.content_type {
            dict.at("content_type").put_string(content_type);
        }
        dict
    }
}

impl Slot<'_> {
    /// Stores a reference to a stored blob in an Array or Dict. This is how documents get blobs.
    pub fn put_blob(self, blob: &BlobRef) {
        self.put_value(&blob.to_mutable_dict().as_dict());
    }
}

//////// STORED BLOBS

/// A handle on blob content stored in a database, for reading it.
/// Get one from [`BlobRef::open`], or from a document property with
/// [`FleeceReference::as_blob`].
pub struct Blob {
    pub(crate) cbl_ref: *const CBLBlob,
}

impl CblRef for Blob {
    type Output = *const CBLBlob;
    fn get_ref(&self) -> Self::Output {
        self.cbl_ref
    }
}

impl Blob {
    /// called by FleeceReference::as_blob()
    pub(crate) fn from_value<V: FleeceReference>(value: &V) -> Option<Self> {
        unsafe {
            let blob = FLDict_GetBlob(FLValue_AsDict(value._fleece_ref()));
            if blob.is_null() {
                None
            } else {
                // Retain so that Drop::drop can safely release
                retain(blob as *mut CBLBlob);
                Some(Self { cbl_ref: blob })
            }
        }
    }

    /// Saves a newly created blob's content and returns its reference.
    fn store(self, db: &Database) -> Result<BlobRef> {
        unsafe {
            let mut err = CBLError::default();
            if CBLDatabase_SaveBlob(db.get_ref(), self.get_ref() as *mut CBLBlob, &mut err) {
                Ok(self.to_ref())
            } else {
                failure(err)
            }
        }
    }

    //////// ACCESSORS

    /// The reference to store in documents.
    pub fn to_ref(&self) -> BlobRef {
        BlobRef {
            digest: self.digest().to_owned(),
            length: self.length(),
            content_type: self.content_type().map(str::to_owned),
        }
    }

    /// The length of the content data in bytes
    pub fn length(&self) -> u64 {
        unsafe { CBLBlob_Length(self.get_ref()) }
    }

    /// The unique digest of the blob: A base64-encoded SHA-1 digest of its data
    pub fn digest(&self) -> &str {
        unsafe { CBLBlob_Digest(self.get_ref()).as_str().unwrap() }
    }

    /// The MIME type assigned to the blob, if any
    pub fn content_type(&self) -> Option<&str> {
        unsafe { CBLBlob_ContentType(self.get_ref()).as_str() }
    }

    /// The blob's metadata properties as a dictionary
    pub fn properties(&self) -> Dict<'_> {
        unsafe { Dict::wrap(CBLBlob_Properties(self.get_ref()), self) }
    }

    //////// READING:

    /// Reads the blob's contents into memory and returns them as a byte array.
    /// This can potentially allocate a lot of memory!
    pub fn load_content(&self) -> Result<Vec<u8>> {
        unsafe {
            let mut err = CBLError::default();
            let content = CBLBlob_Content(self.get_ref(), &mut err).to_vec();
            content.map_or_else(|| failure(err), Ok)
        }
    }

    /// Opens a stream for reading a blob's content from disk.
    pub fn open_content(&self) -> Result<BlobReader<'_>> {
        check_ptr(
            |err| unsafe { CBLBlob_OpenContentStream(self.get_ref(), err) },
            |stream| BlobReader {
                blob: self,
                stream_ref: stream,
            },
        )
    }

    //////// DATABASE LOOKUP

    /// Delete a standalone blob from the database by compacting and verifying removal.
    ///
    /// Blobs that are not referenced by any document are removed when the database is
    /// compacted (`MaintenanceType::Compact`). This method triggers that compaction and
    /// then confirms the blob is gone.
    ///
    /// Returns `Ok(())` if the blob was removed.
    /// Returns an error if the blob is still present after compaction (i.e. it is still
    /// referenced by at least one document) or if the compact/get operations fail.
    pub fn delete_from_database(db: &mut Database, digest: &str) -> Result<()> {
        db.perform_maintenance(crate::database::MaintenanceType::Compact)?;
        match Self::get_from_database(db, digest)? {
            None => Ok(()),
            Some(_) => Err(crate::error::Error::cbl_error(
                crate::error::CouchbaseLiteError::NotFound,
            )),
        }
    }

    /// Retrieve a blob from the database by its SHA-1 digest string.
    /// Returns `None` if no such blob exists.
    /// The returned blob only knows its digest: its length and content type come from the
    /// document metadata, so prefer [`BlobRef::open`] when you have a reference.
    pub fn get_from_database(db: &Database, digest: &str) -> Result<Option<Blob>> {
        let mut props = MutableDict::new();
        props.at("@type").put_string("blob");
        props.at("digest").put_string(digest);
        Self::lookup(db, &props)
    }

    /// Looks up stored content; the blob's metadata is taken from `props`.
    fn lookup(db: &Database, props: &MutableDict) -> Result<Option<Blob>> {
        unsafe {
            let mut err = CBLError::default();
            let ptr = CBLDatabase_GetBlob(
                db.get_ref(),
                props.get_ref() as crate::c_api::FLDict,
                &mut err,
            );
            if ptr.is_null() {
                if err.code != 0 {
                    failure(err)
                } else {
                    Ok(None)
                }
            } else {
                Ok(Some(Blob { cbl_ref: ptr }))
            }
        }
    }
}

impl Drop for Blob {
    fn drop(&mut self) {
        unsafe {
            release(self.get_ref() as *mut CBLBlob);
        }
    }
}

impl Clone for Blob {
    fn clone(&self) -> Self {
        unsafe {
            Self {
                cbl_ref: retain(self.get_ref() as *mut CBLBlob),
            }
        }
    }
}

//////// BLOB REFERENCE CHECKS

/// A blob referenced from a document's properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobReference {
    /// Where the blob is in the document, e.g. `photo.thumbnails[0]`.
    pub path: String,
    /// The blob's digest.
    pub digest: String,
}

/// Lists every blob referenced by the document's properties, at any depth.
pub fn blob_references(doc: &crate::Document) -> Vec<BlobReference> {
    let mut out = Vec::new();
    collect_references(doc.properties().as_value(), String::new(), &mut out);
    out
}

/// Lists the blobs referenced by `doc` whose content is not stored in `db`. Only references
/// that came from outside this database (untrusted input, another database) can be missing.
/// Saving a document with such references succeeds, but reading those blobs later fails.
pub fn missing_blobs(db: &Database, doc: &crate::Document) -> Result<Vec<BlobReference>> {
    let mut missing = Vec::new();
    for reference in blob_references(doc) {
        if Blob::get_from_database(db, &reference.digest)?.is_none() {
            missing.push(reference);
        }
    }
    Ok(missing)
}

fn collect_references(value: crate::Value, path: String, out: &mut Vec<BlobReference>) {
    use crate::ValueType;
    match value.get_type() {
        ValueType::Dict => {
            if value.is_blob() {
                if let Some(digest) = value.as_dict().get("digest").as_string() {
                    out.push(BlobReference {
                        path,
                        digest: digest.to_owned(),
                    });
                }
                return;
            }
            for (key, v) in value.as_dict() {
                let child = if path.is_empty() {
                    key
                } else {
                    format!("{path}.{key}")
                };
                collect_references(v, child, out);
            }
        }
        ValueType::Array => {
            for (i, v) in value.as_array().iter().enumerate() {
                collect_references(v, format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

//////// BLOB READER

/// A stream for reading Blob conents
pub struct BlobReader<'r> {
    pub blob: &'r Blob,
    stream_ref: *mut CBLBlobReadStream,
}

impl CblRef for BlobReader<'_> {
    type Output = *mut CBLBlobReadStream;
    fn get_ref(&self) -> Self::Output {
        self.stream_ref
    }
}

impl std::io::Read for BlobReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        unsafe {
            check_io(|err| {
                CBLBlobReader_Read(
                    self.get_ref(),
                    buf.as_mut_ptr().cast::<c_void>(),
                    buf.len(),
                    err,
                )
            })
        }
    }
}

impl Drop for BlobReader<'_> {
    fn drop(&mut self) {
        unsafe {
            CBLBlobReader_Close(self.get_ref());
        }
    }
}

//////// BLOB WRITER

/// A stream for writing a blob's content piece by piece, from [`Database::blob_writer`].
/// Call [`BlobWriter::finish`] to store the content; dropping the writer discards it.
pub struct BlobWriter<'d> {
    stream_ref: *mut CBLBlobWriteStream,
    db: &'d Database,
}

impl CblRef for BlobWriter<'_> {
    type Output = *mut CBLBlobWriteStream;
    fn get_ref(&self) -> Self::Output {
        self.stream_ref
    }
}

impl BlobWriter<'_> {
    /// Stores the written content in the database and returns its reference.
    pub fn finish(mut self, content_type: &str) -> Result<BlobRef> {
        let blob = unsafe {
            let blob = CBLBlob_CreateWithStream(from_str(content_type).get_ref(), self.get_ref());
            // The stream now belongs to the blob: stop `drop` from closing it.
            self.stream_ref = std::ptr::null_mut();
            Blob { cbl_ref: blob }
        };
        blob.store(self.db)
    }
}

impl std::io::Write for BlobWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::result::Result<usize, std::io::Error> {
        unsafe {
            check_io(|err| {
                let ok = CBLBlobWriter_Write(
                    self.get_ref(),
                    data.as_ptr().cast::<c_void>(),
                    data.len(),
                    err,
                );
                if ok { data.len() as i32 } else { -1 }
            })
        }
    }

    fn flush(&mut self) -> std::result::Result<(), std::io::Error> {
        Ok(())
    }
}

impl Drop for BlobWriter<'_> {
    fn drop(&mut self) {
        if !self.stream_ref.is_null() {
            unsafe { CBLBlobWriter_Close(self.get_ref()) }
        }
    }
}
