# Rust Bindings For Couchbase Lite

This is a Rust API of [Couchbase Lite][CBL], an embedded NoSQL document database engine with sync.

The crate wraps the [couchbase-lite-C][CBL_C] releases with an idiomatic Rust API.

## Disclaimer

This library is **NOT SUPPORTED BY COUCHBASE**, it was forked from Couchbase Labs' repo [couchbase-lite-rust][CBL_RUST] and finalized.
It is currently used and maintained by [Doctolib][DOCTOLIB] ([GitHub][DOCTOLIB_GH]).

The supported platforms are Windows, macOS, Linux, Android and iOS.

## Building

### 1. Install LLVM/Clang

In addition to [Rust][RUST], you'll need to install LLVM and Clang, which are required by the [bindgen][BINDGEN] tool that generates Rust FFI APIs from C headers.
Installation instructions are [here][BINDGEN_INSTALL].

### 2. Build!

There are two different editions of Couchbase Lite C: community & enterprise.
You can find the differences [here][CBL_EDITIONS_DIFF].

**By default, the community edition is used.** To enable enterprise features, use the `enterprise` cargo feature:

```shell
$ cargo build  # Uses community edition
```

```shell
$ cargo build --features=enterprise  # Uses enterprise edition
```

The enterprise feature is additive and provides additional capabilities:
- Database encryption
- P2P replication (local database endpoints)
- Document property encryption/decryption during replication
- TLS identity management

## Using the crate

See [CHANGELOG.md](CHANGELOG.md) for what changed between releases.

### Typed documents (`serde` feature)

With `--features serde`, documents are your own structs. A `Doc<T>` is your value plus the
document's identity and revision, which is how saving detects conflicts:

```rust
#[derive(Serialize, Deserialize)]
struct User { name: String, age: u32 }

let users = db.default_collection_or_error()?;
let mut ada = users.insert("ada", User { name: "Ada".into(), age: 36 })?; // fails if it exists
ada.age += 1;                     // `Doc<User>` derefs to `User`
users.save(&mut ada)?;            // fails with a conflict if someone else changed it

let again: Doc<User> = users.get("ada")?;
```

A save replaces *all* the document's properties with the serialized struct: collect the ones you
don't model with `#[serde(flatten)]` to keep them. Deserialization is zero-copy: `&str` fields
borrow from the document. The untyped `Document` API is still there for documents that don't fit
a struct.

### Blobs

A blob's content is stored as soon as it is created, and documents hold a `BlobRef` to it:

```rust
let blob = db.create_blob(b"hello", "text/plain")?;   // stored now
doc.mutable_properties().at("attachment").put_blob(&blob);
```

For large content use `db.blob_writer()?` and finish it with `finish("content/type")`. Read content
back with `BlobRef::open(&db)`.

### Replication

Filters and conflict resolvers are set per collection, with the replicator-wide ones in
`ReplicationConfigurationContext` as the fallback:

```rust
let collection = ReplicationCollection {
    collection: db.default_collection_or_error()?,
    // keep the revision that changed last, or build a merge from a mutable copy
    conflict_resolver: Some(Box::new(|_id, local, remote| match (local, remote) {
        (Some(l), Some(r)) => Some(if r.timestamp() > l.timestamp() { r } else { l }),
        (l, r) => l.or(r),
    })),
    push_filter: None,
    pull_filter: None,
    channels: MutableArray::default(),
    document_ids: MutableArray::default(),
};
```

The resolver returns `None` to resolve by deleting the document. Return a revision it was given,
or a `Document::mutable_copy()` with your changes (the library requires a merge to belong to the same
collection as the conflict); the replicator takes over a document the resolver made. Without a
resolver the local revision wins.

`Replicator::new` serializes the creation of replicators: the library's `CBLReplicator_Create`
isn't safe to call from several threads at once.

### Vector search (enterprise)

Load the [Couchbase Lite Vector Search][CBL_VS] extension with `enable_vector_search("<directory>")`
before using vector indexes. Lazy indexes are filled with `QueryIndex::begin_update` and an
`IndexUpdater`.

## Maintaining

### Couchbase Lite For C

The Couchbase Lite For C shared library and headers ([Git repo][CBL_C]) are already embedded in this repo.
They are present in two directories, one for each edition: `libcblite_community` & `libcblite_enterprise`.

### Upgrade Couchbase Lite C

The different releases can be found in [this page][CBL_DOWNLOAD_PAGE].

When a new C release is available, a new Rust release must be created. Running the following script will download and setup the libraries locally:

```shell
$ ./update_cblite_c.sh -v 3.2.2
```

If the script fails (for example `declare: -A: invalid option`, you'll need bash >= version 4) on MacOS, you might need to install wget or a recent bash version:

```shell
$ brew install wget
$ brew install bash
```

If the script was successful:
- Fix the compilation in both editions
- Fix the tests in both editions
- Create pull request

New C features should also be added to the Rust API at some point.

### Test

Tests can be found in the `tests` subdirectory.
Tests are run in the GitHub workflow `Test`. You can find the commands used there.

There are three variations:

### Nominal run

```shell
$ cargo test  # Tests community edition
$ cargo test --features=enterprise  # Tests enterprise edition
```

The vector index tests need the vector search extension: set `CBLITE_VECTOR_SEARCH_PATH` to the
directory that holds it (they are skipped otherwise).

### Run with Couchbase Lite C leak check

Couchbase Lite C allows checking if instances of their objects are still alive through the functions `CBL_InstanceCount` & `CBL_DumpInstances`.
If the `LEAK_CHECK` environment variable is set, we check that the number of instances at the end of each test is 0.

If this step fails in one of your pull requests, you should look into the `take_ownership`/`reference` logic on CBL pointers in the constructor of the Rust structs:
- `take_ownership` takes ownership of the pointer, it will not increase the ref count of the `ref` CBL pointer so releasing it (in a `drop` for example) will free the pointer
- `reference` just references the pointer, it will increase the ref count of CBL pointers so releasing it will not free the pointer

```shell
$ LEAK_CHECK=y cargo test -- --test-threads 1
$ LEAK_CHECK=y cargo test --features=enterprise -- --test-threads 1
```

### Run with address sanitizer

```shell
$ LSAN_OPTIONS=suppressions=san.supp RUSTFLAGS="-Zsanitizer=address" cargo +nightly test  --features=enterprise
```

## Learning

[Official Couchbase Lite documentation][CBL_DOCS]

[C API reference][CBL_API_REFERENCE]

[Using Fleece][FLEECE]

[RUST]: https://www.rust-lang.org

[CBL_VS]: https://packages.couchbase.com/releases/couchbase-lite-vector-search/

[CBL]: https://www.couchbase.com/products/lite

[CBL_DOWNLOAD_PAGE]: https://www.couchbase.com/downloads/?family=couchbase-lite

[CBL_C]: https://github.com/couchbase/couchbase-lite-C

[CBL_RUST]: https://github.com/couchbaselabs/couchbase-lite-rust

[CBL_DOCS]: https://docs.couchbase.com/couchbase-lite/current/introduction.html

[CBL_API_REFERENCE]: https://docs.couchbase.com/mobile/4.1.3/couchbase-lite-c/C/html/modules.html

[CBL_EDITIONS_DIFF]: https://www.couchbase.com/products/editions/

[FLEECE]: https://github.com/couchbaselabs/fleece/wiki/Using-Fleece

[BINDGEN]: https://rust-lang.github.io/rust-bindgen/

[BINDGEN_INSTALL]: https://rust-lang.github.io/rust-bindgen/requirements.html

[DOCTOLIB]: https://www.doctolib.fr/

[DOCTOLIB_GH]: https://github.com/doctolib
