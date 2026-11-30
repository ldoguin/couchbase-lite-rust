// Typed documents
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//

//! Typed documents (feature `serde`): documents as your own structs.
//!
//! ```ignore
//! #[derive(Serialize, Deserialize)]
//! struct User { name: String, age: u32 }
//!
//! let users = db.default_collection_or_error()?;
//! let mut ada = users.insert("ada", User { name: "Ada".into(), age: 36 })?; // fails if it exists
//! ada.age += 1;                       // `Doc<User>` derefs to `User`
//! users.save(&mut ada)?;              // fails with a conflict if someone else changed it
//!
//! let again: Doc<User> = users.get("ada")?;
//! assert_eq!(again.age, 37);
//! ```
//!
//! A [`Doc<T>`] is your value plus the document's identity and revision, which is how saving
//! detects conflicts: [`Collection::save`] fails with a conflict (see
//! [`crate::SerdeError::is_conflict`]) if the document was changed in the database since it was loaded,
//! instead of silently overwriting. [`Collection::save_overwriting`] and [`Collection::upsert`]
//! overwrite on purpose.
//!
//! # What a typed save writes
//!
//! A save replaces *all* the document's properties with the serialized `T`. Properties the struct
//! doesn't know about are dropped. To keep them, collect them in the struct:
//!
//! ```ignore
//! #[derive(Serialize, Deserialize)]
//! struct User {
//!     name: String,
//!     #[serde(flatten)]
//!     other: BTreeMap<String, serde_json::Value>,   // everything else, preserved
//! }
//! ```
//!
//! Blob properties are [`crate::BlobRef`]s, and a save refuses (with
//! [`crate::SerdeError::MissingBlob`]) a reference to content that isn't in the database.
//!
//! For documents that don't fit a struct, use the untyped [`Document`] API.

use crate::{
    ConcurrencyControl, Document,
    collection::Collection,
    fleece_serde::{SerdeError, SerdeResult},
};

use serde::{Serialize, de::DeserializeOwned};
use std::fmt;
use std::ops::{Deref, DerefMut};

/// A document as a value of type `T`, with the identity and revision needed to save it safely.
///
/// It dereferences to `T`, so its fields can be read and modified directly. Get one with
/// [`Collection::get`] or [`Collection::insert`]; write it back with [`Collection::save`].
pub struct Doc<T> {
    document: Document,
    value: T,
}

impl<T> Doc<T> {
    /// The document's ID.
    pub fn id(&self) -> &str {
        self.document.id()
    }

    /// The revision this value was loaded from or last saved as; `None` before the first save.
    pub fn revision_id(&self) -> Option<&str> {
        self.document.revision_id()
    }

    /// The document's sequence number in the local database: it increases with every save, so it
    /// tells which of two saves is more recent. 0 before the first save.
    pub fn sequence(&self) -> u64 {
        self.document.sequence()
    }

    /// The value.
    pub fn value(&self) -> &T {
        &self.value
    }

    /// The value, for modification.
    pub fn value_mut(&mut self) -> &mut T {
        &mut self.value
    }

    /// Gives up the document identity and returns the value.
    pub fn into_inner(self) -> T {
        self.value
    }

    /// The underlying untyped document, for what the typed API doesn't cover (expiration,
    /// conflict handlers...). Its properties are those of the last load or save, not the current
    /// value.
    pub fn document(&self) -> &Document {
        &self.document
    }
}

impl<T> Deref for Doc<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Doc<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: fmt::Debug> fmt::Debug for Doc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Doc")
            .field("id", &self.id())
            .field("revision_id", &self.revision_id())
            .field("value", &self.value)
            .finish()
    }
}

impl Collection {
    /// Reads the document `id` as a `T`. Fails with a not-found error (see
    /// [`crate::SerdeError::is_not_found`]) if it doesn't exist, or with a deserialization error if its
    /// properties don't fit `T`.
    pub fn get<T: DeserializeOwned>(&self, id: &str) -> SerdeResult<Doc<T>> {
        if !self.document_exists(id)? {
            // `get_document` would return a deleted document as an empty one
            return Err(SerdeError::Fleece(crate::Error::cbl_error(
                crate::CouchbaseLiteError::NotFound,
            )));
        }
        let document = self.get_document(id)?;
        let value = document.properties_as()?;
        Ok(Doc { document, value })
    }

    /// Like [`Collection::get`], but `None` if the document doesn't exist.
    pub fn try_get<T: DeserializeOwned>(&self, id: &str) -> SerdeResult<Option<Doc<T>>> {
        match self.get(id) {
            Ok(doc) => Ok(Some(doc)),
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Creates the document `id` holding `value`. Fails with a conflict if it already exists.
    pub fn insert<T: Serialize>(&self, id: &str, value: T) -> SerdeResult<Doc<T>> {
        let mut doc = Doc {
            document: Document::new_with_id(id),
            value,
        };
        self.store(&mut doc, ConcurrencyControl::FailOnConflict)?;
        Ok(doc)
    }

    /// Creates the document `id` holding `value`, or replaces it if it already exists.
    pub fn upsert<T: Serialize>(&self, id: &str, value: T) -> SerdeResult<Doc<T>> {
        let mut doc = Doc {
            document: Document::new_with_id(id),
            value,
        };
        self.store(&mut doc, ConcurrencyControl::LastWriteWins)?;
        Ok(doc)
    }

    /// Saves `doc`. Fails with a conflict if the document was changed in the database since
    /// `doc` was loaded (or saved by this handle): reload it and apply your change again, or use
    /// [`Collection::save_overwriting`].
    pub fn save<T: Serialize>(&self, doc: &mut Doc<T>) -> SerdeResult<()> {
        self.store(doc, ConcurrencyControl::FailOnConflict)
    }

    /// Saves `doc`, replacing whatever is in the database even if it was changed since `doc` was
    /// loaded.
    pub fn save_overwriting<T: Serialize>(&self, doc: &mut Doc<T>) -> SerdeResult<()> {
        self.store(doc, ConcurrencyControl::LastWriteWins)
    }

    /// Deletes the document. Fails with a conflict if it was changed since `doc` was loaded.
    /// The deletion is replicated.
    pub fn delete<T>(&self, doc: &Doc<T>) -> SerdeResult<()> {
        self.delete_document_with_concurency_control(
            &doc.document,
            ConcurrencyControl::FailOnConflict,
        )?;
        Ok(())
    }

    fn store<T: Serialize>(
        &self,
        doc: &mut Doc<T>,
        concurrency: ConcurrencyControl,
    ) -> SerdeResult<()> {
        doc.document.set_properties_from(&doc.value)?;
        self.save_checked(&mut doc.document, concurrency)
    }
}
