# Changelog

## Unreleased

### Deprecated

- `ReplicatorConfiguration::database`, `channels` and `document_ids`: Couchbase Lite 4 configures each
  collection on its own. Use `collections` with `ReplicationCollection::channels` and `document_ids`.
  Until the struct gets a constructor, every struct literal that names these fields warns; add
  `#[allow(deprecated)]` where you build it.

### Added

- `Query::compile`: like `Query::new`, but the `QueryCompileError` also carries the byte position of the
  problem in the query string.

### Changed

- Reading or writing a blob stream now reports the closest `std::io::ErrorKind` (`NotFound`,
  `PermissionDenied`, `StorageFull`, `ResourceBusy`, `InvalidInput`...) instead of always `NotFound`. The
  Couchbase Lite error stays available as the source of the `std::io::Error`.
- The `examples/ticket_70596.rs` example is now `examples/auto_purge.rs`, with a header that explains the
  scenario.

## 4.1.3-1 - 2026-11-30

A large release: a safer, more idiomatic API (several breaking changes) and a number of memory-safety
and concurrency fixes. Binds Couchbase Lite C 4.1.3, like 4.1.3-0.

### Breaking changes

- **Log sinks are configured once, before the first database is opened.** `set_console_log_sink`,
  `set_custom_log_sink` and `set_file_log_sink` are gone: use `LogConfig::new().console(..).custom(..)
  .file(..).init()`. The first `Database::open` seals the configuration and `init` then returns
  `LogInitError::AlreadySealed`, because Couchbase Lite 4.1.3 can deadlock when a sink changes while
  another thread logs. `LogConfig::apply_unchecked` (unsafe) bypasses the check; `is_sealed()` reports it.
- **Fleece values carry a lifetime.** `Value`, `Dict`, `Array` and their iterators borrow the data
  they point into (a document, a mutable collection, a result row...), so they can no longer
  outlive their owner or be used across a mutation. `Value::as_string` and `as_data` return
  `&'a str` / `&'a [u8]`.
- **`ResultSet` is a lending iterator.** `next_row()` returns a `Row<'_>` that borrows the result
  set (a `Row` used to dangle after the next row, and collecting rows gave N copies of the last
  one). `ResultSet` no longer implements `Iterator`; use `map_rows()`.
- **Blobs are stored when created.** `Database::create_blob` and `Database::blob_writer()?.finish()`
  return a `BlobRef`, which is what documents store. `Blob` is only a handle for reading content.
  Removed `Blob::new_from_data`, `new_from_stream` and `save_to_database`.
- `get_index_names` returns an owned `MutableArray` (the old binding leaked a reference and returned
  a view of a temporary). `Query::parameters()` is a borrowing view and `set_parameters` takes
  `&mut self`. `MutableDict::from_dict`, `MutableArray::from_array` and `mutable_copy` always make
  deep copies; the shallow variants are `unsafe`. `IndexUpdater` has `values()` instead of an
  `Iterator` impl.
- **`Listener` and `Replicator` fields are private**: safe code could free callbacks and
  configuration the C object still used. Read the configuration with `Replicator::configuration()`.
- `Endpoint` implements `Drop` and a deep `Clone` (a clone used to copy the C pointer, so dropping
  both freed it twice); `Authenticator` implements `Drop` and `Clone`.
- Collection document methods (`save`, `delete`, `purge`, expiration...) take `&self`.
- `ReplicationCollection::to_cbl_replication_collection` is private.

### Added

- **`serde` feature**: `to_fleece`, `from_value` (zero-copy: `&str` fields borrow from the
  document), `Document::properties_as`, `Collection::save_from` / `update_from`, and `Encrypted<T>`
  for properties encrypted by the replicator (enterprise).
- **Typed documents** (`serde`): `Doc<T>`, with `Collection::get`, `try_get`, `insert`, `upsert`,
  `save`, `save_overwriting` and `delete`. Saves are conflict-checked
  (`SerdeError::is_conflict`) and refuse references to blob content that isn't stored.
  `Collection::document_exists`.
- `Encoder`, a safe wrapper around the Fleece encoder; `blob::blob_references` and `missing_blobs`.
- **Replication**: filters and conflict resolvers set on a `ReplicationCollection` run for that
  collection (falling back to the replicator-wide ones). `Document::collection`,
  `Document::mutable_copy`, `Document::timestamp`, `Replicator::correlation_id`.
- **Logging**: `set_file_log_sink` / `FileLogSink`, and getters for the console, custom and file
  sinks.
- **TLS** (not on Linux and Android): `TLSIdentity::with_label`, `delete_with_label`, `with_certs`;
  `TLSIdentity` is `Clone`, `PartialEq` and `Eq`.
- `Endpoint` is `PartialEq`, `Eq` and `Debug`; `Authenticator` hides its secrets in `Debug`.

### Fixed

- Endpoint double free and `Authenticator` leak (see above).
- **Replicators created from several threads at once** corrupted the heap or aborted the process
  (the library's `CBLReplicator_Create` isn't safe to call concurrently): creation is serialized.
- A conflict resolver that returned a document it made left a dangling pointer, and a conflict with
  no resolver resolved by deleting the document: it keeps the local revision, the library default.
  The document a resolver returns is handed over to the replicator, which releases it.
- `QueryIndex::begin_update(usize::MAX)` failed with "datatype mismatch" (the library can't bind
  limits around `i64::MAX`): the limit is capped.
- `Slot::put_data` stored binary data as a string.
- `get_encryptable_value` crashed on an object Couchbase Lite hadn't loaded.
- The custom log callback was a `static mut` (a data race); the dead and wrong `free_cstr` is gone.
- Flaky replicator tests (encryption errors, conflict resolver timing).

### Notes

- With the vector search extension 2.0.0 on Windows, the database's files stay open after
  `IndexUpdater::finish` until the process ends, and releasing the updater after `finish` corrupts
  the heap, so `finish` keeps forgetting it.
- Code that builds a `ReplicatorConfiguration` by hand keeps compiling; code that read or replaced
  fields of `Replicator` or `Listener` does not.

## 4.1.3-0

Initial release for Couchbase Lite C 4.1.3.
