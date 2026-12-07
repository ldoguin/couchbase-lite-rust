// Couchbase Lite replicator API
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

#![allow(non_upper_case_globals)]

use std::{
    fmt, ptr,
    collections::{HashMap, HashSet},
    sync::mpsc::channel,
    time::Duration,
};
use crate::{
    CblRef, Database, Dict, Document, Error, ListenerToken, MutableDict, Result, check_error,
    release,
    slice::{from_str, self},
    c_api::{
        CBLListener_Remove, CBLAuth_CreatePassword, CBLAuth_CreateSession, CBLAuth_Free,
        CBLAuthenticator, CBLDocument, CBLDocumentFlags, CBLEndpoint, CBLEndpoint_CreateWithURL,
        CBLEndpoint_Free, CBLError, CBLProxySettings, CBLProxyType, CBLReplicatedDocument,
        CBLReplicator, CBLReplicatorConfiguration, CBLReplicatorStatus, CBLReplicatorType,
        CBLReplicator_AddChangeListener, CBLReplicator_AddDocumentReplicationListener,
        CBLReplicator_Config, CBLReplicator_Create, CBLReplicator_IsDocumentPending,
        CBLReplicator_PendingDocumentIDs, CBLReplicator_SetHostReachable,
        CBLReplicator_CorrelationID, CBLReplicator_SetSuspended, CBLReplicator_Start,
        CBLReplicator_Status, CBLReplicator_Stop, FLDict, FLString, kCBLDocumentFlagsAccessRemoved,
        kCBLDocumentFlagsDeleted, kCBLProxyHTTP, kCBLProxyHTTPS, kCBLReplicatorBusy,
        kCBLReplicatorConnecting, kCBLReplicatorIdle, kCBLReplicatorOffline, kCBLReplicatorStopped,
        kCBLReplicatorTypePull, kCBLReplicatorTypePush, kCBLReplicatorTypePushAndPull,
        CBLReplicator_IsDocumentPending2, CBLReplicator_PendingDocumentIDs2,
        CBLReplicationCollection, CBLCollection, CBLDatabase_DefaultCollection,
    },
    MutableArray, Listener,
    collection::Collection,
};
#[cfg(feature = "enterprise")]
use crate::{
    CouchbaseLiteError, ErrorCode,
    c_api::{
        CBLEndpoint_CreateWithLocalDB, FLSlice, FLSliceResult, FLSliceResult_New, FLSlice_Copy,
        FLStringResult,
    },
    slice::from_bytes,
};

// WARNING: THIS API IS UNIMPLEMENTED SO FAR

//======== CONFIGURATION

/** Represents the location of a database to replicate with.

An endpoint owns a C object that must be freed exactly once, so cloning one creates a new
endpoint for the same target (the C object can't be shared). */
pub struct Endpoint {
    pub(crate) cbl_ref: *mut CBLEndpoint,
    pub url: Option<String>,
    /// The database a local-database endpoint targets: kept so the endpoint can be cloned.
    #[cfg(feature = "enterprise")]
    local_db: Option<Database>,
}

impl CblRef for Endpoint {
    type Output = *mut CBLEndpoint;
    fn get_ref(&self) -> Self::Output {
        self.cbl_ref
    }
}

impl Endpoint {
    pub fn new_with_url(url: &str) -> Result<Self> {
        unsafe {
            let mut error = CBLError::default();
            let endpoint: *mut CBLEndpoint =
                CBLEndpoint_CreateWithURL(from_str(url).get_ref(), std::ptr::addr_of_mut!(error));

            check_error(&error).map(|_| Self {
                cbl_ref: endpoint,
                url: Some(url.to_string()),
                #[cfg(feature = "enterprise")]
                local_db: None,
            })
        }
    }

    #[cfg(feature = "enterprise")]
    pub fn new_with_local_db(db: &Database) -> Self {
        unsafe {
            Self {
                cbl_ref: CBLEndpoint_CreateWithLocalDB(db.get_ref()),
                url: None,
                local_db: Some(db.clone()),
            }
        }
    }

    /// The database a local-database endpoint replicates with, `None` for a URL endpoint.
    #[cfg(feature = "enterprise")]
    pub fn local_database(&self) -> Option<&Database> {
        self.local_db.as_ref()
    }
}

impl Clone for Endpoint {
    /// Creates a new endpoint for the same target.
    fn clone(&self) -> Self {
        #[cfg(feature = "enterprise")]
        if let Some(db) = &self.local_db {
            return Self::new_with_local_db(db);
        }
        let url = self
            .url
            .as_deref()
            .expect("a URL endpoint was created from its URL");
        Self::new_with_url(url).expect("a URL that was valid once is still valid")
    }
}

impl PartialEq for Endpoint {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(feature = "enterprise")]
        if self.local_db.as_ref().map(CblRef::get_ref)
            != other.local_db.as_ref().map(CblRef::get_ref)
        {
            return false;
        }
        self.url == other.url
    }
}

impl Eq for Endpoint {}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Endpoint");
        s.field("url", &self.url);
        #[cfg(feature = "enterprise")]
        s.field("local_db", &self.local_db.is_some());
        s.finish()
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        // Endpoints aren't reference counted: they are freed with their own function.
        unsafe { CBLEndpoint_Free(self.cbl_ref) }
    }
}

/// What an authenticator was created from. The C API can't read credentials back, so they are
/// kept to be able to clone the authenticator.
#[derive(PartialEq, Eq)]
enum Credentials {
    Password {
        username: String,
        password: String,
    },
    Session {
        session_id: String,
        cookie_name: String,
    },
    #[cfg(feature = "enterprise")]
    Certificate(crate::tls_identity::TLSIdentity),
}

/** An opaque object representing authentication credentials for a remote server.

Like an [`Endpoint`], it owns a C object that must be freed exactly once, so cloning one creates a
new authenticator with the same credentials. Its `Debug` output hides the secrets. */
pub struct Authenticator {
    pub(crate) cbl_ref: *mut CBLAuthenticator,
    credentials: Credentials,
}

impl CblRef for Authenticator {
    type Output = *mut CBLAuthenticator;
    fn get_ref(&self) -> Self::Output {
        self.cbl_ref
    }
}

impl Authenticator {
    pub fn create_password(username: &str, password: &str) -> Self {
        unsafe {
            Self {
                cbl_ref: CBLAuth_CreatePassword(
                    from_str(username).get_ref(),
                    from_str(password).get_ref(),
                ),
                credentials: Credentials::Password {
                    username: username.to_string(),
                    password: password.to_string(),
                },
            }
        }
    }

    pub fn create_session(session_id: &str, cookie_name: &str) -> Self {
        unsafe {
            Self {
                cbl_ref: CBLAuth_CreateSession(
                    from_str(session_id).get_ref(),
                    from_str(cookie_name).get_ref(),
                ),
                credentials: Credentials::Session {
                    session_id: session_id.to_string(),
                    cookie_name: cookie_name.to_string(),
                },
            }
        }
    }
}

impl Clone for Authenticator {
    /// Creates a new authenticator with the same credentials.
    fn clone(&self) -> Self {
        match &self.credentials {
            Credentials::Password { username, password } => {
                Self::create_password(username, password)
            }
            Credentials::Session {
                session_id,
                cookie_name,
            } => Self::create_session(session_id, cookie_name),
            #[cfg(feature = "enterprise")]
            Credentials::Certificate(identity) => Self::create_certificate(identity),
        }
    }
}

impl PartialEq for Authenticator {
    fn eq(&self, other: &Self) -> bool {
        self.credentials == other.credentials
    }
}

impl Eq for Authenticator {}

impl fmt::Debug for Authenticator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.credentials {
            Credentials::Password { username, .. } => f
                .debug_struct("Authenticator::Password")
                .field("username", username)
                .field("password", &"<hidden>")
                .finish(),
            Credentials::Session { cookie_name, .. } => f
                .debug_struct("Authenticator::Session")
                .field("session_id", &"<hidden>")
                .field("cookie_name", cookie_name)
                .finish(),
            #[cfg(feature = "enterprise")]
            Credentials::Certificate(_) => f.write_str("Authenticator::Certificate"),
        }
    }
}

impl Drop for Authenticator {
    fn drop(&mut self) {
        // Authenticators aren't reference counted: they are freed with their own function.
        unsafe { CBLAuth_Free(self.cbl_ref) }
    }
}
/** Direction of replication: push, pull, or both. */
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplicatorType {
    PushAndPull,
    Push,
    Pull,
}

impl From<CBLReplicatorType> for ReplicatorType {
    fn from(repl_type: CBLReplicatorType) -> Self {
        match u32::from(repl_type) {
            kCBLReplicatorTypePushAndPull => Self::PushAndPull,
            kCBLReplicatorTypePush => Self::Push,
            kCBLReplicatorTypePull => Self::Pull,
            _ => unreachable!(),
        }
    }
}
impl From<ReplicatorType> for CBLReplicatorType {
    fn from(repl_type: ReplicatorType) -> Self {
        match repl_type {
            ReplicatorType::PushAndPull => kCBLReplicatorTypePushAndPull as Self,
            ReplicatorType::Push => kCBLReplicatorTypePush as Self,
            ReplicatorType::Pull => kCBLReplicatorTypePull as Self,
        }
    }
}

/** Types of proxy servers, for CBLProxySettings. */
#[derive(Debug, PartialEq, Eq)]
pub enum ProxyType {
    HTTP,
    HTTPS,
}

impl From<CBLProxyType> for ProxyType {
    fn from(proxy_type: CBLProxyType) -> Self {
        match u32::from(proxy_type) {
            kCBLProxyHTTP => Self::HTTP,
            kCBLProxyHTTPS => Self::HTTPS,
            _ => unreachable!(),
        }
    }
}
impl From<ProxyType> for CBLProxyType {
    fn from(proxy_type: ProxyType) -> Self {
        match proxy_type {
            ProxyType::HTTP => kCBLProxyHTTP as Self,
            ProxyType::HTTPS => kCBLProxyHTTPS as Self,
        }
    }
}

/** Proxy settings for the replicator. */
#[derive(Debug)]
pub struct ProxySettings {
    pub hostname: Option<String>, // Proxy server hostname or IP address
    pub username: Option<String>, // Username for proxy auth
    pub password: Option<String>, // Password for proxy auth
    cbl: CBLProxySettings,
}

impl ProxySettings {
    pub fn new(
        proxy_type: ProxyType,
        hostname: Option<String>,
        port: u16,
        username: Option<String>,
        password: Option<String>,
    ) -> Self {
        let cbl = CBLProxySettings {
            type_: proxy_type.into(),
            hostname: hostname
                .as_ref()
                .map_or(slice::NULL_SLICE, |s| from_str(s).get_ref()),
            port,
            username: username
                .as_ref()
                .map_or(slice::NULL_SLICE, |s| from_str(s).get_ref()),
            password: password
                .as_ref()
                .map_or(slice::NULL_SLICE, |s| from_str(s).get_ref()),
        };

        Self {
            hostname,
            username,
            password,
            cbl,
        }
    }
}

impl CblRef for ProxySettings {
    type Output = *const CBLProxySettings;
    fn get_ref(&self) -> Self::Output {
        std::ptr::addr_of!(self.cbl)
    }
}

/** A callback that can decide whether a particular document should be pushed or pulled. */
pub type ReplicationFilter = Box<dyn Fn(&Document, bool, bool) -> bool + Send>;

/// Held while a replicator is being created, see [`Replicator::new`].
static CREATE_REPLICATOR: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// What the C callbacks receive as their `context`. The user's context comes first and the
/// struct is `repr(C)`, so a pointer to it is also a valid pointer to the user's context (the
/// property encryptor and decryptor callbacks rely on that).
#[repr(C)]
pub(crate) struct CallbackContext {
    user: ReplicationConfigurationContext,
    /// The per-collection callbacks, found again from a document's collection. The pointers
    /// target `ReplicatorConfiguration::collections`, which the replicator keeps (unchanged)
    /// for as long as the C replicator exists.
    collections: Vec<CollectionEntry>,
}

struct CollectionEntry {
    scope: String,
    name: String,
    callbacks: *const ReplicationCollection,
}

impl CallbackContext {
    fn new(
        user: ReplicationConfigurationContext,
        collections: Option<&Vec<ReplicationCollection>>,
    ) -> Self {
        let collections = collections
            .into_iter()
            .flatten()
            .map(|c| CollectionEntry {
                scope: c.collection.scope().name(),
                name: c.collection.name(),
                callbacks: c,
            })
            .collect();
        Self { user, collections }
    }

    /// The callbacks configured for the collection `document` belongs to.
    fn collection_of(&self, document: &Document) -> Option<&ReplicationCollection> {
        let collection = document.collection()?;
        let (scope, name) = (collection.scope().name(), collection.name());
        self.collections
            .iter()
            .find(|e| e.name == name && e.scope == scope)
            // SAFETY: see `collections`
            .map(|e| unsafe { &*e.callbacks })
    }
}

unsafe fn run_filter(
    context: *mut ::std::os::raw::c_void,
    document: *mut CBLDocument,
    flags: CBLDocumentFlags,
    push: bool,
) -> bool {
    unsafe {
        let context = &*(context as *const CallbackContext);
        let document = Document::reference(document.cast::<CBLDocument>());
        let (is_deleted, is_access_removed) = read_document_flags(flags);
        let (own, shared) = if push {
            (
                context
                    .collection_of(&document)
                    .and_then(|c| c.push_filter.as_ref()),
                context.user.push_filter.as_ref(),
            )
        } else {
            (
                context
                    .collection_of(&document)
                    .and_then(|c| c.pull_filter.as_ref()),
                context.user.pull_filter.as_ref(),
            )
        };
        // The collection's own filter wins over the replicator-wide one. With neither, the
        // document is replicated.
        own.or(shared)
            .is_none_or(|callback| callback(&document, is_deleted, is_access_removed))
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn c_replication_push_filter(
    context: *mut ::std::os::raw::c_void,
    document: *mut CBLDocument,
    flags: CBLDocumentFlags,
) -> bool {
    // On a panic, do not replicate the document (fail closed).
    crate::ffi_guard::guard("push filter", false, || unsafe {
        run_filter(context, document, flags, true)
    })
}
unsafe extern "C" fn c_replication_pull_filter(
    context: *mut ::std::os::raw::c_void,
    document: *mut CBLDocument,
    flags: CBLDocumentFlags,
) -> bool {
    crate::ffi_guard::guard("pull filter", false, || unsafe {
        run_filter(context, document, flags, false)
    })
}
fn read_document_flags(flags: CBLDocumentFlags) -> (bool, bool) {
    (flags & DELETED != 0, flags & ACCESS_REMOVED != 0)
}

/** Conflict-resolution callback for use in replications. This callback will be invoked
when the replicator finds a newer server-side revision of a document that also has local
changes. The local and remote changes must be resolved before the document can be pushed
to the server.

The arguments are the document ID and the local and remote revisions (`None` for one that was
deleted). Return `remote`, `local`, a [`Document::mutable_copy`] of either with your changes, or
`None` to resolve the conflict by deleting the document. The replicator takes over a document
the resolver made, so don't keep using it afterwards. Build a merge from a mutable copy rather
than from a new document: the library rejects a resolved document that isn't in the same
collection as the conflicting one. */
pub type ConflictResolver =
    Box<dyn Fn(&str, Option<Document>, Option<Document>) -> Option<Document> + Send>;

unsafe extern "C" fn c_replication_conflict_resolver(
    context: *mut ::std::os::raw::c_void,
    document_id: FLString,
    local_document: *const CBLDocument,
    remote_document: *const CBLDocument,
) -> *const CBLDocument {
    // On a panic, keep the local revision, which is also what no resolver at all does.
    crate::ffi_guard::guard("conflict resolver", local_document, || unsafe {
        let context = &*(context as *const CallbackContext);
        let doc_id = document_id.to_string().unwrap_or_default();
        let local = (!local_document.is_null())
            .then(|| Document::reference(local_document as *mut CBLDocument));
        let remote = (!remote_document.is_null())
            .then(|| Document::reference(remote_document as *mut CBLDocument));

        // The collection's own resolver wins over the replicator-wide one.
        let own = local
            .as_ref()
            .or(remote.as_ref())
            .and_then(|d| context.collection_of(d))
            .and_then(|c| c.conflict_resolver.as_ref());
        let Some(resolver) = own.or(context.user.conflict_resolver.as_ref()) else {
            // No resolver: keep the library default, which is the local revision. (Returning
            // null here would resolve the conflict by deleting the document.)
            return local_document;
        };

        match resolver(&doc_id, local, remote) {
            // The resolver chose to delete the document
            None => ptr::null(),
            Some(resolved) => {
                let resolved_ref = resolved.get_ref() as *const CBLDocument;
                if resolved_ref != local_document && resolved_ref != remote_document {
                    // A document the resolver made: the replicator releases it once it has
                    // saved it, so our reference is handed over instead of dropped.
                    std::mem::forget(resolved);
                }
                resolved_ref
            }
        }
    })
}

/// Runs a property encryptor/decryptor. If it panics, the document fails with a crypto error (it
/// is never replicated unencrypted or undecrypted) instead of aborting the process.
#[cfg(feature = "enterprise")]
fn guard_crypto(cbl_error: *mut CBLError, f: impl FnOnce() -> FLSliceResult) -> FLSliceResult {
    crate::ffi_guard::guard_with("property encryptor/decryptor", f, || {
        // SAFETY: the library passes a valid out-parameter, or null.
        if let Some(error) = unsafe { cbl_error.as_mut() } {
            *error = Error::cbl_error(CouchbaseLiteError::Crypto).as_cbl_error();
        }
        FLSliceResult::null()
    })
}

#[derive(Debug, PartialEq)]
pub enum EncryptionError {
    Temporary, // The replicator will stop the replication when encountering this error, then restart and try encrypting/decrypting the document again
    Permanent, // The replicator will bypass the document and not try encrypting/decrypting the document until a new revision is created
}

/** Callback that encrypts encryptable properties in documents pushed by the replicator.
\note   If a null result or an error is returned, the document will be failed to
        replicate with the kCBLErrorCrypto error. For security reason, the encryption
        cannot be skipped. */
#[deprecated(note = "please use `CollectionPropertyEncryptor` on default collection instead")]
#[cfg(feature = "enterprise")]
pub type DefaultCollectionPropertyEncryptor = fn(
    document_id: Option<String>,
    properties: Dict,
    key_path: Option<String>,
    input: Vec<u8>,
    algorithm: Option<String>,
    kid: Option<String>,
    error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError>;
#[unsafe(no_mangle)]
#[cfg(feature = "enterprise")]
pub extern "C" fn c_default_collection_property_encryptor(
    context: *mut ::std::os::raw::c_void,
    scope: FLString,
    collection: FLString,
    document_id: FLString,
    properties: FLDict,
    key_path: FLString,
    input: FLSlice,
    algorithm: *mut FLStringResult,
    kid: *mut FLStringResult,
    cbl_error: *mut CBLError,
) -> FLSliceResult {
    guard_crypto(cbl_error, || {
        c_default_collection_property_encryptor_inner(
            context,
            scope,
            collection,
            document_id,
            properties,
            key_path,
            input,
            algorithm,
            kid,
            cbl_error,
        )
    })
}

#[cfg(feature = "enterprise")]
// Mirrors the C callback signature
#[allow(clippy::too_many_arguments)]
fn c_default_collection_property_encryptor_inner(
    context: *mut ::std::os::raw::c_void,
    _scope: FLString,
    _collection: FLString,
    document_id: FLString,
    properties: FLDict,
    key_path: FLString,
    input: FLSlice,
    algorithm: *mut FLStringResult,
    kid: *mut FLStringResult,
    cbl_error: *mut CBLError,
) -> FLSliceResult {
    unsafe {
        let repl_conf_context = context as *const ReplicationConfigurationContext;
        let mut error = cbl_error.as_ref().map_or(Error::default(), Error::new);

        let mut result = FLSliceResult_New(0);
        if let Some(input) = input.to_vec() {
            result = (*repl_conf_context)
                .default_collection_property_encryptor
                .map(|callback| {
                    callback(
                        document_id.to_string(),
                        Dict::wrap(properties, &properties),
                        key_path.to_string(),
                        input,
                        algorithm.as_ref().and_then(|s| s.clone().to_string()),
                        kid.as_ref().and_then(|s| s.clone().to_string()),
                        &error,
                    )
                })
                .map_or(FLSliceResult_New(0), |v| match v {
                    Ok(v) => FLSlice_Copy(from_bytes(&v[..]).get_ref()),
                    Err(err) => {
                        match err {
                            EncryptionError::Temporary => {
                                error = Error {
                                    code: ErrorCode::WebSocket(503),
                                    internal_info: None,
                                };
                            }
                            EncryptionError::Permanent => {
                                error = Error::cbl_error(CouchbaseLiteError::Crypto);
                            }
                        }

                        FLSliceResult::null()
                    }
                });
        } else {
            error = Error::cbl_error(CouchbaseLiteError::Crypto);
        }

        if error != Error::default() {
            *cbl_error = error.as_cbl_error();
        }
        result
    }
}

/** Callback that encrypts encryptable properties in documents pushed by the replicator.
\note   If a null result or an error is returned, the document will be failed to
        replicate with the kCBLErrorCrypto error. For security reason, the encryption
        cannot be skipped. */
#[cfg(feature = "enterprise")]
pub type CollectionPropertyEncryptor = fn(
    scope: Option<String>,
    collection: Option<String>,
    document_id: Option<String>,
    properties: Dict,
    key_path: Option<String>,
    input: Vec<u8>,
    algorithm: Option<String>,
    kid: Option<String>,
    error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError>;
#[unsafe(no_mangle)]
#[cfg(feature = "enterprise")]
pub extern "C" fn c_collection_property_encryptor(
    context: *mut ::std::os::raw::c_void,
    scope: FLString,
    collection: FLString,
    document_id: FLString,
    properties: FLDict,
    key_path: FLString,
    input: FLSlice,
    algorithm: *mut FLStringResult,
    kid: *mut FLStringResult,
    cbl_error: *mut CBLError,
) -> FLSliceResult {
    guard_crypto(cbl_error, || {
        c_collection_property_encryptor_inner(
            context,
            scope,
            collection,
            document_id,
            properties,
            key_path,
            input,
            algorithm,
            kid,
            cbl_error,
        )
    })
}

#[cfg(feature = "enterprise")]
// Mirrors the C callback signature
#[allow(clippy::too_many_arguments)]
fn c_collection_property_encryptor_inner(
    context: *mut ::std::os::raw::c_void,
    scope: FLString,
    collection: FLString,
    document_id: FLString,
    properties: FLDict,
    key_path: FLString,
    input: FLSlice,
    algorithm: *mut FLStringResult,
    kid: *mut FLStringResult,
    cbl_error: *mut CBLError,
) -> FLSliceResult {
    unsafe {
        let repl_conf_context = context as *const ReplicationConfigurationContext;
        let mut error = cbl_error.as_ref().map_or(Error::default(), Error::new);

        // Built-in AES-256-GCM field encryption.
        if let Some(key) = (*repl_conf_context).field_encryption_key {
            if let Some(plaintext) = input.to_vec() {
                use aes_gcm::{
                    Aes256Gcm, KeyInit,
                    aead::{Aead, generic_array::GenericArray},
                };

                let mut nonce_bytes = [0u8; 12];
                if getrandom::getrandom(&mut nonce_bytes).is_err() {
                    if !cbl_error.is_null() {
                        *cbl_error = Error::cbl_error(CouchbaseLiteError::Crypto).as_cbl_error();
                    }
                    return FLSliceResult::null();
                }

                let cipher = Aes256Gcm::new(GenericArray::from_slice(&key));
                let nonce = GenericArray::from_slice(&nonce_bytes);

                return match cipher.encrypt(nonce, plaintext.as_ref()) {
                    Ok(ciphertext) => {
                        let mut out = nonce_bytes.to_vec();
                        out.extend(ciphertext);
                        FLSlice_Copy(from_bytes(&out).get_ref())
                    }
                    Err(_) => {
                        if !cbl_error.is_null() {
                            *cbl_error =
                                Error::cbl_error(CouchbaseLiteError::Crypto).as_cbl_error();
                        }
                        FLSliceResult::null()
                    }
                };
            } else {
                if !cbl_error.is_null() {
                    *cbl_error = Error::cbl_error(CouchbaseLiteError::Crypto).as_cbl_error();
                }
                return FLSliceResult::null();
            }
        }

        let mut result = FLSliceResult_New(0);
        if let Some(input) = input.to_vec() {
            result = (*repl_conf_context)
                .collection_property_encryptor
                .map(|callback| {
                    callback(
                        scope.to_string(),
                        collection.to_string(),
                        document_id.to_string(),
                        Dict::wrap(properties, &properties),
                        key_path.to_string(),
                        input,
                        algorithm.as_ref().and_then(|s| s.clone().to_string()),
                        kid.as_ref().and_then(|s| s.clone().to_string()),
                        &error,
                    )
                })
                .map_or(FLSliceResult_New(0), |v| match v {
                    Ok(v) => FLSlice_Copy(from_bytes(&v[..]).get_ref()),
                    Err(err) => {
                        match err {
                            EncryptionError::Temporary => {
                                error = Error {
                                    code: ErrorCode::WebSocket(503),
                                    internal_info: None,
                                };
                            }
                            EncryptionError::Permanent => {
                                error = Error::cbl_error(CouchbaseLiteError::Crypto);
                            }
                        }

                        FLSliceResult::null()
                    }
                });
        } else {
            error = Error::cbl_error(CouchbaseLiteError::Crypto);
        }

        if error != Error::default() {
            *cbl_error = error.as_cbl_error();
        }
        result
    }
}

/** Callback that decrypts encrypted encryptable properties in documents pulled by the replicator.
\note   The decryption will be skipped (the encrypted data will be kept) when a null result
        without an error is returned. If an error is returned, the document will be failed to replicate
        with the kCBLErrorCrypto error. */
#[deprecated(note = "please use `CollectionPropertyDecryptor` on default collection instead")]
#[cfg(feature = "enterprise")]
pub type DefaultCollectionPropertyDecryptor = fn(
    document_id: Option<String>,
    properties: Dict,
    key_path: Option<String>,
    input: Vec<u8>,
    algorithm: Option<String>,
    kid: Option<String>,
    error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError>;
#[unsafe(no_mangle)]
#[cfg(feature = "enterprise")]
pub extern "C" fn c_default_collection_property_decryptor(
    context: *mut ::std::os::raw::c_void,
    scope: FLString,
    collection: FLString,
    document_id: FLString,
    properties: FLDict,
    key_path: FLString,
    input: FLSlice,
    algorithm: FLString,
    kid: FLString,
    cbl_error: *mut CBLError,
) -> FLSliceResult {
    guard_crypto(cbl_error, || {
        c_default_collection_property_decryptor_inner(
            context,
            scope,
            collection,
            document_id,
            properties,
            key_path,
            input,
            algorithm,
            kid,
            cbl_error,
        )
    })
}

#[cfg(feature = "enterprise")]
// Mirrors the C callback signature
#[allow(clippy::too_many_arguments)]
fn c_default_collection_property_decryptor_inner(
    context: *mut ::std::os::raw::c_void,
    _scope: FLString,
    _collection: FLString,
    document_id: FLString,
    properties: FLDict,
    key_path: FLString,
    input: FLSlice,
    algorithm: FLString,
    kid: FLString,
    cbl_error: *mut CBLError,
) -> FLSliceResult {
    unsafe {
        let repl_conf_context = context as *const ReplicationConfigurationContext;
        let mut error = cbl_error.as_ref().map_or(Error::default(), Error::new);

        let mut result = FLSliceResult_New(0);
        if let Some(input) = input.to_vec() {
            result = (*repl_conf_context)
                .default_collection_property_decryptor
                .map(|callback| {
                    callback(
                        document_id.to_string(),
                        Dict::wrap(properties, &properties),
                        key_path.to_string(),
                        input.to_vec(),
                        algorithm.to_string(),
                        kid.to_string(),
                        &error,
                    )
                })
                .map_or(FLSliceResult_New(0), |v| match v {
                    Ok(v) => FLSlice_Copy(from_bytes(&v[..]).get_ref()),
                    Err(err) => {
                        match err {
                            EncryptionError::Temporary => {
                                error = Error {
                                    code: ErrorCode::WebSocket(503),
                                    internal_info: None,
                                };
                            }
                            EncryptionError::Permanent => {
                                error = Error::cbl_error(CouchbaseLiteError::Crypto);
                            }
                        }

                        FLSliceResult::null()
                    }
                });
        } else {
            error = Error::cbl_error(CouchbaseLiteError::Crypto);
        }

        if error != Error::default() {
            *cbl_error = error.as_cbl_error();
        }
        result
    }
}

/** Callback that decrypts encrypted encryptable properties in documents pulled by the replicator.
\note   The decryption will be skipped (the encrypted data will be kept) when a null result
        without an error is returned. If an error is returned, the document will be failed to replicate
        with the kCBLErrorCrypto error. */
#[cfg(feature = "enterprise")]
pub type CollectionPropertyDecryptor = fn(
    scope: Option<String>,
    collection: Option<String>,
    document_id: Option<String>,
    properties: Dict,
    key_path: Option<String>,
    input: Vec<u8>,
    algorithm: Option<String>,
    kid: Option<String>,
    error: &Error,
) -> std::result::Result<Vec<u8>, EncryptionError>;
#[unsafe(no_mangle)]
#[cfg(feature = "enterprise")]
pub extern "C" fn c_collection_property_decryptor(
    context: *mut ::std::os::raw::c_void,
    scope: FLString,
    collection: FLString,
    document_id: FLString,
    properties: FLDict,
    key_path: FLString,
    input: FLSlice,
    algorithm: FLString,
    kid: FLString,
    cbl_error: *mut CBLError,
) -> FLSliceResult {
    guard_crypto(cbl_error, || {
        c_collection_property_decryptor_inner(
            context,
            scope,
            collection,
            document_id,
            properties,
            key_path,
            input,
            algorithm,
            kid,
            cbl_error,
        )
    })
}

#[cfg(feature = "enterprise")]
// Mirrors the C callback signature
#[allow(clippy::too_many_arguments)]
fn c_collection_property_decryptor_inner(
    context: *mut ::std::os::raw::c_void,
    scope: FLString,
    collection: FLString,
    document_id: FLString,
    properties: FLDict,
    key_path: FLString,
    input: FLSlice,
    algorithm: FLString,
    kid: FLString,
    cbl_error: *mut CBLError,
) -> FLSliceResult {
    unsafe {
        let repl_conf_context = context as *const ReplicationConfigurationContext;
        let mut error = cbl_error.as_ref().map_or(Error::default(), Error::new);

        // Built-in AES-256-GCM field decryption.
        if let Some(key) = (*repl_conf_context).field_encryption_key {
            if let Some(ciphertext) = input.to_vec() {
                use aes_gcm::{
                    Aes256Gcm, KeyInit,
                    aead::{Aead, generic_array::GenericArray},
                };

                // 12-byte nonce + 16-byte GCM tag is the minimum valid ciphertext.
                if ciphertext.len() < 28 {
                    if !cbl_error.is_null() {
                        *cbl_error = Error::cbl_error(CouchbaseLiteError::Crypto).as_cbl_error();
                    }
                    return FLSliceResult::null();
                }
                let (nonce_bytes, ct_with_tag) = ciphertext.split_at(12);
                let cipher = Aes256Gcm::new(GenericArray::from_slice(&key));
                let nonce = GenericArray::from_slice(nonce_bytes);

                return match cipher.decrypt(nonce, ct_with_tag) {
                    Ok(plaintext) => FLSlice_Copy(from_bytes(&plaintext).get_ref()),
                    Err(_) => {
                        if !cbl_error.is_null() {
                            *cbl_error =
                                Error::cbl_error(CouchbaseLiteError::Crypto).as_cbl_error();
                        }
                        FLSliceResult::null()
                    }
                };
            } else {
                if !cbl_error.is_null() {
                    *cbl_error = Error::cbl_error(CouchbaseLiteError::Crypto).as_cbl_error();
                }
                return FLSliceResult::null();
            }
        }

        let mut result = FLSliceResult_New(0);
        if let Some(input) = input.to_vec() {
            result = (*repl_conf_context)
                .collection_property_decryptor
                .map(|callback| {
                    callback(
                        scope.to_string(),
                        collection.to_string(),
                        document_id.to_string(),
                        Dict::wrap(properties, &properties),
                        key_path.to_string(),
                        input.to_vec(),
                        algorithm.to_string(),
                        kid.to_string(),
                        &error,
                    )
                })
                .map_or(FLSliceResult_New(0), |v| match v {
                    Ok(v) => FLSlice_Copy(from_bytes(&v[..]).get_ref()),
                    Err(err) => {
                        match err {
                            EncryptionError::Temporary => {
                                error = Error {
                                    code: ErrorCode::WebSocket(503),
                                    internal_info: None,
                                };
                            }
                            EncryptionError::Permanent => {
                                error = Error::cbl_error(CouchbaseLiteError::Crypto);
                            }
                        }

                        FLSliceResult::null()
                    }
                });
        } else {
            error = Error::cbl_error(CouchbaseLiteError::Crypto);
        }

        if error != Error::default() {
            *cbl_error = error.as_cbl_error();
        }
        result
    }
}

#[derive(Default)]
pub struct ReplicationConfigurationContext {
    /// Applies to every collection that has no `push_filter` of its own.
    pub push_filter: Option<ReplicationFilter>,
    /// Applies to every collection that has no `pull_filter` of its own.
    pub pull_filter: Option<ReplicationFilter>,
    /// Applies to every collection that has no `conflict_resolver` of its own.
    pub conflict_resolver: Option<ConflictResolver>,
    /// The `documentPropertyEncryptor` of the C replicator configuration.
    #[cfg(feature = "enterprise")]
    pub default_collection_property_encryptor: Option<DefaultCollectionPropertyEncryptor>,
    /// The `documentPropertyDecryptor` of the C replicator configuration.
    #[cfg(feature = "enterprise")]
    pub default_collection_property_decryptor: Option<DefaultCollectionPropertyDecryptor>,
    #[cfg(feature = "enterprise")]
    pub collection_property_encryptor: Option<CollectionPropertyEncryptor>,
    #[cfg(feature = "enterprise")]
    pub collection_property_decryptor: Option<CollectionPropertyDecryptor>,
    /// AES-256-GCM key for built-in field-level encryption.
    /// When set, the encryptor/decryptor callbacks are automatically registered
    /// and use this key directly — no need to set collection_property_encryptor/decryptor.
    #[cfg(feature = "enterprise")]
    pub field_encryption_key: Option<[u8; 32]>,
}

pub struct ReplicationCollection {
    pub collection: Collection,
    pub conflict_resolver: Option<ConflictResolver>, // Optional conflict-resolver callback.
    pub push_filter: Option<ReplicationFilter>, // Optional callback to filter which docs are pushed.
    pub pull_filter: Option<ReplicationFilter>, // Optional callback to validate incoming docs.
    pub channels: MutableArray,                 // Optional set of channels to pull from
    pub document_ids: MutableArray,             // Optional set of document IDs to replicate
}

impl ReplicationCollection {
    /// A callback is installed when this collection has one of its own, or when the
    /// replicator-wide `shared` context has one, which then applies to every collection.
    fn to_cbl_replication_collection(
        &self,
        shared: &ReplicationConfigurationContext,
    ) -> CBLReplicationCollection {
        CBLReplicationCollection {
            collection: self.collection.get_ref(),
            conflictResolver: self
                .conflict_resolver
                .as_ref()
                .or(shared.conflict_resolver.as_ref())
                .and(Some(c_replication_conflict_resolver)),
            pushFilter: self
                .push_filter
                .as_ref()
                .or(shared.push_filter.as_ref())
                .and(Some(c_replication_push_filter)),
            pullFilter: self
                .pull_filter
                .as_ref()
                .or(shared.pull_filter.as_ref())
                .and(Some(c_replication_pull_filter)),
            channels: self.channels.get_ref(),
            documentIDs: self.document_ids.get_ref(),
        }
    }
}

/** The configuration of a replicator. */
pub struct ReplicatorConfiguration {
    #[deprecated(
        note = "use `collections`: Couchbase Lite 4 configures each collection on its own"
    )]
    pub database: Option<Database>, // The database to replicate. When setting the database, ONLY the default collection will be used for replication.
    pub endpoint: Endpoint, // The address of the other database to replicate with
    pub replicator_type: ReplicatorType, // Push, pull or both
    pub continuous: bool,   // Continuous replication?
    //-- Auto Purge:
    /**
    If auto purge is active, then the library will automatically purge any documents that the replicating
    user loses access to via the Sync Function on Sync Gateway.  If disableAutoPurge is true, this behavior
    is disabled and an access removed event will be sent to any document listeners that are active on the
    replicator.

    IMPORTANT: For performance reasons, the document listeners must be added *before* the replicator is started
    or they will not receive the events.
    */
    pub disable_auto_purge: bool,
    //-- Retry Logic:
    pub max_attempts: u32, //< Max retry attempts where the initial connect to replicate counts toward the given value.
    //< Specify 0 to use the default value, 10 times for a non-continuous replicator and max-int time for a continuous replicator. Specify 1 means there will be no retry after the first attempt.
    pub max_attempt_wait_time: u32, //< Max wait time between retry attempts in seconds. Specify 0 to use the default value of 300 seconds.
    //-- WebSocket:
    pub heartbeat: u32, //< The heartbeat interval in seconds. Specify 0 to use the default value of 300 seconds.
    pub authenticator: Option<Authenticator>, // Authentication credentials, if needed
    pub proxy: Option<ProxySettings>, // HTTP client proxy settings
    pub headers: HashMap<String, String>, // Extra HTTP headers to add to the WebSocket request
    //-- TLS settings:
    pub pinned_server_certificate: Option<Vec<u8>>, // An X.509 cert to "pin" TLS connections to (PEM or DER)
    pub trusted_root_certificates: Option<Vec<u8>>, // Set of anchor certs (PEM format)
    //-- Filtering:
    #[deprecated(note = "use `ReplicationCollection::channels` in `collections`")]
    pub channels: MutableArray, // Optional set of channels to pull from
    #[deprecated(note = "use `ReplicationCollection::document_ids` in `collections`")]
    pub document_ids: MutableArray, // Optional set of document IDs to replicate
    pub collections: Option<Vec<ReplicationCollection>>, // The collections to replicate with the target's endpoint (Required if the database is not set).
    //-- Advanced HTTP settings:
    /** The option to remove the restriction that does not allow the replicator to save the parent-domain
    cookies, the cookies whose domains are the parent domain of the remote host, from the HTTP
    response. For example, when the option is set to true, the cookies whose domain are “.foo.com”
    returned by “bar.foo.com” host will be permitted to save. This is only recommended if the host
    issuing the cookie is well trusted.
    This option is disabled by default (see \ref kCBLDefaultReplicatorAcceptParentCookies) which means
    that the parent-domain cookies are not permitted to save by default. */
    pub accept_parent_domain_cookies: bool,
    /** Specify the replicator to accept only self-signed certs. Any non-self-signed certs will be rejected
    to avoid accidentally using this mode with the non-self-signed certs in production. */
    #[cfg(feature = "enterprise")]
    pub accept_only_self_signed_server_certificate: bool,
}

//======== LIFECYCLE

type ReplicatorsListeners<T> = Vec<Listener<Box<T>>>;

/** A background task that syncs a \ref Database with a remote server or peer. */
pub struct Replicator {
    cbl_ref: *mut CBLReplicator,
    // The configuration, headers and callbacks the C replicator was created with. The C object
    // keeps pointers into them, so they are private: dropping or replacing one while the
    // replicator exists would leave it calling freed memory.
    config: Option<ReplicatorConfiguration>,
    _headers: Option<MutableDict>,
    _context: Option<Box<CallbackContext>>,
    change_listeners: ReplicatorsListeners<ReplicatorChangeListener>,
    document_listeners: ReplicatorsListeners<ReplicatedDocumentListener>,
    // Keeps the default collection alive when using the legacy `database` config path,
    // ensuring its refcount stays balanced until the replicator is dropped.
    _legacy_col: Option<Collection>,
}

// SAFETY: CBLReplicator is documented as thread-safe for all operations used
// across threads (CBLReplicator_Start, CBLReplicator_Stop, CBLReplicator_Status,
// CBLReplicator_AddChangeListener). The raw pointer fields (cbl_ref, MutableDict,
// MutableArray, ListenerToken) wrap C objects whose reference-counting and mutation
// are protected by CBL's internal locks. The closure fields (change_listeners,
// document_listeners, context) are now bounded by + Send on their type aliases,
// ensuring any closures stored here are themselves Send.
unsafe impl Send for Replicator {}

impl CblRef for Replicator {
    type Output = *mut CBLReplicator;
    fn get_ref(&self) -> Self::Output {
        self.cbl_ref
    }
}

impl Replicator {
    /** The configuration this replicator was created with. */
    pub fn configuration(&self) -> Option<&ReplicatorConfiguration> {
        self.config.as_ref()
    }

    /** Creates a replicator with the given configuration. */
    // The context stays boxed in the signature (callers already pass a `Box`); it is moved into
    // the replicator's own callback context.
    #[allow(clippy::boxed_local)]
    pub fn new(
        config: ReplicatorConfiguration,
        context: Box<ReplicationConfigurationContext>,
    ) -> Result<Self> {
        unsafe {
            let context = Box::new(CallbackContext::new(*context, config.collections.as_ref()));
            let headers = MutableDict::from_hashmap(&config.headers);

            // Build the CBLCollectionConfiguration list.
            // If explicit collections are provided, use them directly.
            // If the legacy `database` field is set, derive the default collection from it
            // and apply the top-level filter/channel fields to that collection.
            //
            // When using the legacy database path, we get a retained collection pointer from
            // CBLDatabase_DefaultCollection. We pass it to CBLReplicator_Create (which retains
            // it internally), then immediately release our own retain so the replicator holds
            // the only reference. This avoids keeping the collection alive beyond the replicator.
            let legacy_col_ptr: Option<*mut CBLCollection> = if config.collections.is_none() {
                if let Some(db) = config.database.as_ref() {
                    let mut error = CBLError::default();
                    let col = CBLDatabase_DefaultCollection(db.get_ref(), &mut error);
                    check_error(&error)?;
                    Some(col)
                } else {
                    None
                }
            } else {
                None
            };

            let mut cbl_collections: Vec<CBLReplicationCollection> =
                if let Some(collections) = config.collections.as_ref() {
                    collections
                        .iter()
                        .map(|c| c.to_cbl_replication_collection(&context.user))
                        .collect()
                } else if let Some(col_ptr) = legacy_col_ptr {
                    vec![CBLReplicationCollection {
                        collection: col_ptr,
                        conflictResolver: context
                            .user
                            .conflict_resolver
                            .as_ref()
                            .and(Some(c_replication_conflict_resolver)),
                        pushFilter: context
                            .user
                            .push_filter
                            .as_ref()
                            .and(Some(c_replication_push_filter)),
                        pullFilter: context
                            .user
                            .pull_filter
                            .as_ref()
                            .and(Some(c_replication_pull_filter)),
                        channels: config.channels.get_ref(),
                        documentIDs: config.document_ids.get_ref(),
                    }]
                } else {
                    vec![]
                };

            let cbl_config = CBLReplicatorConfiguration {
                endpoint: config.endpoint.get_ref(),
                replicatorType: config.replicator_type.clone().into(),
                continuous: config.continuous,
                disableAutoPurge: config.disable_auto_purge,
                maxAttempts: config.max_attempts,
                maxAttemptWaitTime: config.max_attempt_wait_time,
                heartbeat: config.heartbeat,
                authenticator: config
                    .authenticator
                    .as_ref()
                    .map_or(ptr::null_mut(), CblRef::get_ref),
                proxy: config
                    .proxy
                    .as_ref()
                    .map_or(ptr::null_mut(), CblRef::get_ref),
                headers: headers.as_dict().get_ref(),
                pinnedServerCertificate: config
                    .pinned_server_certificate
                    .as_ref()
                    .map_or(slice::NULL_SLICE, |c| slice::from_bytes(c).get_ref()),
                trustedRootCertificates: config
                    .trusted_root_certificates
                    .as_ref()
                    .map_or(slice::NULL_SLICE, |c| slice::from_bytes(c).get_ref()),
                #[cfg(feature = "enterprise")]
                documentPropertyEncryptor: if context.user.collection_property_encryptor.is_some()
                    || context.user.field_encryption_key.is_some()
                {
                    Some(c_collection_property_encryptor)
                } else if context.user.default_collection_property_encryptor.is_some() {
                    Some(c_default_collection_property_encryptor)
                } else {
                    None
                },
                #[cfg(feature = "enterprise")]
                documentPropertyDecryptor: if context.user.collection_property_decryptor.is_some()
                    || context.user.field_encryption_key.is_some()
                {
                    Some(c_collection_property_decryptor)
                } else if context.user.default_collection_property_decryptor.is_some() {
                    Some(c_default_collection_property_decryptor)
                } else {
                    None
                },
                collections: if cbl_collections.is_empty() {
                    ptr::null_mut()
                } else {
                    cbl_collections.as_mut_ptr()
                },
                collectionCount: cbl_collections.len(),
                acceptParentDomainCookies: config.accept_parent_domain_cookies,
                #[cfg(feature = "enterprise")]
                acceptOnlySelfSignedServerCertificate: config
                    .accept_only_self_signed_server_certificate,
                context: std::ptr::addr_of!(*context) as *mut _,
            };

            let mut error = CBLError::default();
            // `CBLReplicator_Create` isn't safe to call from several threads at once: with
            // replicators created concurrently the library sometimes throws an uncaught C++
            // exception (the process aborts) or corrupts the heap, about once in a few hundred
            // runs of a test binary whose tests create replicators in parallel, and in about half
            // of the runs of a test that creates them from 12 threads (tests/replicator_threads_tests).
            // One at a time it didn't happen once in 888 + 40 runs.
            let create_guard = CREATE_REPLICATOR.lock().unwrap_or_else(|e| e.into_inner());
            let replicator = CBLReplicator_Create(&cbl_config, std::ptr::addr_of_mut!(error));
            drop(create_guard);

            // Wrap the legacy collection pointer back into a Collection so it is properly
            // released when the Replicator is dropped. We keep it alive here to ensure the
            // collection's refcount stays balanced: the database holds one ref, we hold one,
            // and CBLReplicator_Create holds one. When the database is freed first (as happens
            // in the test harness), the collection's refcount drops to 2; when the replicator
            // is freed, it drops to 1; when our Collection wrapper drops, it reaches 0.
            let legacy_col: Option<Collection> = legacy_col_ptr.map(Collection::take_ownership);

            check_error(&error).map(move |_| Self {
                cbl_ref: replicator,
                config: Some(config),
                _headers: Some(headers),
                _context: Some(context),
                change_listeners: vec![],
                document_listeners: vec![],
                _legacy_col: legacy_col,
            })
        }
    }

    /** Starts a replicator, asynchronously. Does nothing if it's already started. */
    pub fn start(&mut self, reset_checkpoint: bool) {
        unsafe {
            CBLReplicator_Start(self.get_ref(), reset_checkpoint);
        }
    }

    /** Stops a running replicator, asynchronously. Does nothing if it's not already started.
    The replicator will call your \ref CBLReplicatorChangeListener with an activity level of
    \ref kCBLReplicatorStopped after it stops. Until then, consider it still active.
    The parameter timout_seconds has a default value of 10. */
    pub fn stop(&mut self, timeout_seconds: Option<u64>) -> bool {
        unsafe {
            let timeout_seconds = timeout_seconds.unwrap_or(10);
            let (sender, receiver) = channel();
            let callback: ReplicatorChangeListener = Box::new(move |status| {
                if status.activity == ReplicatorActivityLevel::Stopped {
                    let _ = sender.send(true);
                }
            });

            let token = CBLReplicator_AddChangeListener(
                self.get_ref(),
                Some(c_replicator_change_listener),
                std::mem::transmute(&callback),
            );

            let mut success = true;
            if self.status().activity != ReplicatorActivityLevel::Stopped {
                CBLReplicator_Stop(self.get_ref());
                success = receiver
                    .recv_timeout(Duration::from_secs(timeout_seconds))
                    .is_ok();
            }
            CBLListener_Remove(token);
            success
        }
    }

    /** Informs the replicator whether it's considered possible to reach the remote host with
    the current network configuration. The default value is true. This only affects the
    replicator's behavior while it's in the Offline state:
    * Setting it to false will cancel any pending retry and prevent future automatic retries.
    * Setting it back to true will initiate an immediate retry.*/
    pub fn set_host_reachable(&mut self, reachable: bool) {
        unsafe {
            CBLReplicator_SetHostReachable(self.get_ref(), reachable);
        }
    }

    /** Puts the replicator in or out of "suspended" state. The default is false.
    * Setting suspended=true causes the replicator to disconnect and enter Offline state;
      it will not attempt to reconnect while it's suspended.
    * Setting suspended=false causes the replicator to attempt to reconnect, _if_ it was
      connected when suspended, and is still in Offline state. */
    pub fn set_suspended(&mut self, suspended: bool) {
        unsafe {
            CBLReplicator_SetSuspended(self.get_ref(), suspended);
        }
    }

    /** Returns the ID used to correlate this replication session with the remote endpoint, for
    logging and diagnostics. It is `None` until the replicator receives one from the remote
    endpoint (so before it has connected, and for endpoints that don't send one). */
    pub fn correlation_id(&self) -> Option<String> {
        unsafe { CBLReplicator_CorrelationID(self.get_ref()).to_string() }
    }

    /** Returns the replicator's current status. */
    pub fn status(&self) -> ReplicatorStatus {
        unsafe { CBLReplicator_Status(self.get_ref()).into() }
    }

    /** Indicates which documents have local changes that have not yet been pushed to the server
    by this replicator. This is of course a snapshot, that will go out of date as the replicator
    makes progress and/or documents are saved locally.
    Uses the first collection registered with this replicator. */
    #[deprecated(note = "please use `pending_document_ids_2` instead")]
    pub fn pending_document_ids(&self) -> Result<HashSet<String>> {
        unsafe {
            let cfg = CBLReplicator_Config(self.get_ref());
            if cfg.is_null() || (*cfg).collectionCount == 0 || (*cfg).collections.is_null() {
                return Err(Error::default());
            }
            let collection = (*(*cfg).collections).collection;
            let mut error = CBLError::default();
            let docs: FLDict = CBLReplicator_PendingDocumentIDs(
                self.get_ref(),
                collection,
                std::ptr::addr_of_mut!(error),
            );

            check_error(&error).and_then(|()| {
                if docs.is_null() {
                    return Err(Error::default());
                }

                let dict = Dict::wrap(docs, self);
                Ok(dict.to_keys_hash_set())
            })
        }
    }

    /** Indicates which documents have local changes that have not yet been pushed to the server
    by this replicator. This is of course a snapshot, that will go out of date as the replicator
    makes progress and/or documents are saved locally. */
    pub fn pending_document_ids_2(&self, collection: Collection) -> Result<HashSet<String>> {
        unsafe {
            let mut error = CBLError::default();
            let docs: FLDict = CBLReplicator_PendingDocumentIDs2(
                self.get_ref(),
                collection.get_ref(),
                std::ptr::addr_of_mut!(error),
            );

            check_error(&error).and_then(|()| {
                if docs.is_null() {
                    return Err(Error::default());
                }

                let dict = Dict::wrap(docs, self);
                Ok(dict.to_keys_hash_set())
            })
        }
    }

    /** Indicates whether the document with the given ID has local changes that have not yet been
    pushed to the server by this replicator.
    Uses the first collection registered with this replicator.

    This is equivalent to, but faster than, calling \ref pending_document_ids and
    checking whether the result contains \p docID. See that function's documentation for details. */
    #[deprecated(note = "please use `is_document_pending_2` instead")]
    pub fn is_document_pending(&self, doc_id: &str) -> Result<bool> {
        unsafe {
            let cfg = CBLReplicator_Config(self.get_ref());
            if cfg.is_null() || (*cfg).collectionCount == 0 || (*cfg).collections.is_null() {
                return Ok(false);
            }
            let collection = (*(*cfg).collections).collection;
            let mut error = CBLError::default();
            let result = CBLReplicator_IsDocumentPending(
                self.get_ref(),
                from_str(doc_id).get_ref(),
                collection,
                std::ptr::addr_of_mut!(error),
            );
            check_error(&error).map(|_| result)
        }
    }

    /** Indicates whether the document with the given ID has local changes that have not yet been
    pushed to the server by this replicator.
    This is equivalent to, but faster than, calling \ref pending_document_ids and
    checking whether the result contains \p docID. See that function's documentation for details. */
    pub fn is_document_pending_2(&self, collection: Collection, doc_id: &str) -> Result<bool> {
        unsafe {
            let mut error = CBLError::default();
            let result = CBLReplicator_IsDocumentPending2(
                self.get_ref(),
                from_str(doc_id).get_ref(),
                collection.get_ref(),
                std::ptr::addr_of_mut!(error),
            );
            check_error(&error).map(|_| result)
        }
    }

    /**
     Adds a listener that will be called when the replicator's status changes.
    */
    #[must_use]
    pub fn add_change_listener(mut self, listener: ReplicatorChangeListener) -> Self {
        let listener = unsafe {
            let listener = Box::new(listener);
            let ptr = Box::into_raw(listener);
            Listener::new(
                ListenerToken::new(CBLReplicator_AddChangeListener(
                    self.get_ref(),
                    Some(c_replicator_change_listener),
                    ptr.cast(),
                )),
                Box::from_raw(ptr),
            )
        };
        self.change_listeners.push(listener);
        self
    }

    /** Adds a listener that will be called when documents are replicated. */
    #[must_use]
    pub fn add_document_listener(mut self, listener: ReplicatedDocumentListener) -> Self {
        let listener = unsafe {
            let listener = Box::new(listener);
            let ptr = Box::into_raw(listener);

            Listener::new(
                ListenerToken::new(CBLReplicator_AddDocumentReplicationListener(
                    self.get_ref(),
                    Some(c_replicator_document_change_listener),
                    ptr.cast(),
                )),
                Box::from_raw(ptr),
            )
        };
        self.document_listeners.push(listener);
        self
    }
}

impl Drop for Replicator {
    fn drop(&mut self) {
        // Drop _legacy_col before releasing the replicator. The replicator's internal
        // CBLReplicator_Release will release its own reference to the collection. If we
        // release our _legacy_col after that, the collection may already be freed (if the
        // database was freed first), causing a double-free. By dropping it first, we ensure
        // our reference is released while the replicator still holds the collection alive.
        drop(self._legacy_col.take());
        unsafe { release(self.get_ref()) }
    }
}

//======== STATUS AND PROGRESS

/** The possible states a replicator can be in during its lifecycle. */
#[derive(Debug, PartialEq, Eq)]
pub enum ReplicatorActivityLevel {
    Stopped,    // The replicator is unstarted, finished, or hit a fatal error.
    Offline,    // The replicator is offline, as the remote host is unreachable.
    Connecting, // The replicator is connecting to the remote host.
    Idle,       // The replicator is inactive, waiting for changes to sync.
    Busy,       // The replicator is actively transferring data.
}

impl From<u8> for ReplicatorActivityLevel {
    fn from(level: u8) -> Self {
        match u32::from(level) {
            kCBLReplicatorStopped => Self::Stopped,
            kCBLReplicatorOffline => Self::Offline,
            kCBLReplicatorConnecting => Self::Connecting,
            kCBLReplicatorIdle => Self::Idle,
            kCBLReplicatorBusy => Self::Busy,
            _ => unreachable!(),
        }
    }
}

/** The current progress status of a Replicator. The `fraction_complete` ranges from 0.0 to 1.0 as
replication progresses. The value is very approximate and may bounce around during replication;
making it more accurate would require slowing down the replicator and incurring more load on the
server. It's fine to use in a progress bar, though. */
#[derive(Debug)]
pub struct ReplicatorProgress {
    pub fraction_complete: f32, // Very-approximate completion, from 0.0 to 1.0
    pub document_count: u64,    // Number of documents transferred so far
}

/** A replicator's current status. */
#[derive(Debug)]
pub struct ReplicatorStatus {
    pub activity: ReplicatorActivityLevel, // Current state
    pub progress: ReplicatorProgress,      // Approximate fraction complete
    pub error: Result<()>,                 // Error, if any
}

impl From<CBLReplicatorStatus> for ReplicatorStatus {
    fn from(status: CBLReplicatorStatus) -> Self {
        Self {
            activity: status.activity.into(),
            progress: ReplicatorProgress {
                fraction_complete: status.progress.complete,
                document_count: status.progress.documentCount,
            },
            error: check_error(&status.error),
        }
    }
}

/** A callback that notifies you when the replicator's status changes. */
pub type ReplicatorChangeListener = Box<dyn Fn(ReplicatorStatus) + Send>;
#[unsafe(no_mangle)]
unsafe extern "C" fn c_replicator_change_listener(
    context: *mut ::std::os::raw::c_void,
    _replicator: *mut CBLReplicator,
    status: *const CBLReplicatorStatus,
) {
    let callback = context as *const ReplicatorChangeListener;
    crate::ffi_guard::guard("replicator change listener", (), || unsafe {
        let status: ReplicatorStatus = (*status).into();
        (*callback)(status);
    })
}

/** A callback that notifies you when documents are replicated. */
pub type ReplicatedDocumentListener = Box<dyn Fn(Direction, Vec<ReplicatedDocument>) + Send + Sync>;
unsafe extern "C" fn c_replicator_document_change_listener(
    context: *mut ::std::os::raw::c_void,
    _replicator: *mut CBLReplicator,
    is_push: bool,
    num_documents: u32,
    documents: *const CBLReplicatedDocument,
) {
    let callback = context as *const ReplicatedDocumentListener;

    let direction = if is_push {
        Direction::Pushed
    } else {
        Direction::Pulled
    };

    crate::ffi_guard::guard("replicated document listener", (), || unsafe {
        let repl_documents = std::slice::from_raw_parts(documents, num_documents as usize)
            .iter()
            .filter_map(|document| {
                document.ID.to_string().map(|doc_id| ReplicatedDocument {
                    id: doc_id,
                    flags: document.flags,
                    error: check_error(&document.error),
                    scope: document.scope.to_string(),
                    collection: document.collection.to_string(),
                })
            })
            .collect();

        (*callback)(direction, repl_documents);
    })
}

/** Flags describing a replicated document. */
pub static DELETED: u32 = kCBLDocumentFlagsDeleted;
pub static ACCESS_REMOVED: u32 = kCBLDocumentFlagsAccessRemoved;

/** Information about a document that's been pushed or pulled. */
#[derive(Debug)]
pub struct ReplicatedDocument {
    pub id: String,        // The document ID
    pub flags: u32,        // Indicates whether the document was deleted or removed
    pub error: Result<()>, // Error, if document failed to replicate
    pub scope: Option<String>,
    pub collection: Option<String>,
}

/** Direction of document transfer. */
#[derive(Debug)]
pub enum Direction {
    Pulled,
    Pushed,
}

// ── Enterprise extensions ─────────────────────────────────────────────────────

#[cfg(feature = "enterprise")]
impl Authenticator {
    /// Creates an authenticator that presents a client TLS certificate to the
    /// server during the SSL/TLS handshake.
    ///
    /// Used for authenticating with `UrlEndpointListener`.
    pub fn create_certificate(identity: &crate::tls_identity::TLSIdentity) -> Self {
        use crate::c_api::CBLAuth_CreateCertificate;
        unsafe {
            Self {
                cbl_ref: CBLAuth_CreateCertificate(identity.get_ref()),
                // Hold the identity: the authenticator is only valid while it exists
                credentials: Credentials::Certificate(identity.clone()),
            }
        }
    }
}

#[cfg(feature = "enterprise")]
impl Replicator {
    /// Returns the TLS certificate presented by the server during the last
    /// connection, or `None` if no TLS was used (e.g. local-DB replication).
    pub fn server_certificate(&self) -> Option<crate::tls_identity::Cert> {
        use crate::c_api::CBLReplicator_ServerCertificate;
        unsafe {
            let ptr = CBLReplicator_ServerCertificate(self.get_ref());
            if ptr.is_null() {
                None
            } else {
                // CBLReplicator_ServerCertificate returns a new reference.
                Some(crate::tls_identity::Cert::take_ownership(ptr))
            }
        }
    }
}
