// Couchbase Lite logging API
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

use bitflags::bitflags;
use crate::c_api::{
    kCBLLogDomainMaskAll, kCBLLogDomainMaskDatabase, kCBLLogDomainMaskListener,
    kCBLLogDomainMaskNetwork, kCBLLogDomainMaskQuery, kCBLLogDomainMaskReplicator,
    CBLConsoleLogSink, CBLCustomLogSink, CBLFileLogSink, CBLLogDomain, CBLLogLevel,
    CBLLogSinks_Console, CBLLogSinks_CustomSink, CBLLogSinks_File, CBLLogSinks_SetConsole,
    CBLLogSinks_SetCustom, CBLLogSinks_SetFile, FLString,
};
use crate::{CblRef, slice::from_str};

use enum_primitive::FromPrimitive;
use std::sync::RwLock;

enum_from_primitive! {
    /** Logging domains: subsystems that generate log messages. */
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Domain {
        Database,
        Query,
        Replicator,
        Network,
        Listener,
        None
    }
}

enum_from_primitive! {
    /** Levels of log messages. Higher values are more important/severe.
        Each level includes the lower ones. */
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Level {
        Debug,
        Verbose,
        Info,
        Warning,
        Error,
        None
    }
}

bitflags! {
    /** A bitmask representing a set of logging domains.
     *
     *  Use this bitmask to specify one or more logging domains by combining the
     *  constants with the bitwise OR operator (`|`). This is helpful for enabling
     *  or filtering logs for specific domains. */
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct DomainMask: u32 {
        const DATABASE   = kCBLLogDomainMaskDatabase;
        const QUERY      = kCBLLogDomainMaskQuery;
        const REPLICATOR = kCBLLogDomainMaskReplicator;
        const NETWORK    = kCBLLogDomainMaskNetwork;
        const LISTENER   = kCBLLogDomainMaskListener;
        const ALL        = kCBLLogDomainMaskAll;
    }
}

/** Console log sink configuration for logging to the cosole. */
pub struct ConsoleLogSink {
    // The minimum level of message to write (Required).
    pub level: Level,
    // Bitmask for enabled log domains.
    pub domains: DomainMask,
}

pub type LogCallback = Option<fn(Domain, Level, &str)>;

/** Custom log sink configuration for logging to a user-defined callback. */
pub struct CustomLogSink {
    // The minimum level of message to write (Required).
    pub level: Level,
    // Custom log callback (Required).
    pub callback: LogCallback,
    // Bitmask for enabled log domains.
    pub domains: DomainMask,
}

/** File log sink configuration for logging to files. */
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLogSink {
    /// The minimum level of message to write (Required).
    pub level: Level,
    /// The directory where log files will be created (Required).
    pub directory: String,
    /// The maximum number of files to keep per log level.
    pub max_kept_files: u32,
    /// The size in bytes at which a file is rotated out (best effort).
    pub max_size: usize,
    /// Whether to log in plaintext instead of binary. Plaintext is slower and bigger.
    pub use_plaintext: bool,
}

// Couchbase Lite's defaults for a file log sink, as documented in CBLDefaults.h. They are not read
// from the library's `kCBLDefaultFileLogSink*` data symbols: those can't be read reliably through
// the Windows DLL.
const DEFAULT_MAX_KEPT_FILES: u32 = 2;
const DEFAULT_MAX_SIZE: usize = 512 * 1024;
const DEFAULT_USE_PLAINTEXT: bool = false;

impl FileLogSink {
    /// A sink writing to `directory` at `level`, with Couchbase Lite's default rotation settings
    /// (2 files per level, 512 KiB each, binary format).
    pub fn new(level: Level, directory: impl Into<String>) -> Self {
        Self {
            level,
            directory: directory.into(),
            max_kept_files: DEFAULT_MAX_KEPT_FILES,
            max_size: DEFAULT_MAX_SIZE,
            use_plaintext: DEFAULT_USE_PLAINTEXT,
        }
    }

    /// The same sink, writing plaintext instead of binary.
    pub fn plaintext(mut self) -> Self {
        self.use_plaintext = true;
        self
    }
}

/** Set the console log sink. To disable the console log sink, set the log level to None. */
pub fn set_console_log_sink(log_sink: ConsoleLogSink) {
    unsafe {
        CBLLogSinks_SetConsole(CBLConsoleLogSink {
            level: log_sink.level as u8,
            domains: log_sink.domains.bits() as u16,
        })
    }
}

/** Set the custom log sink. To disable the custom log sink, set the log level to None. */
pub fn set_custom_log_sink(log_sink: CustomLogSink) {
    unsafe {
        *LOG_CALLBACK.write().unwrap_or_else(|e| e.into_inner()) = log_sink.callback;

        CBLLogSinks_SetCustom(CBLCustomLogSink {
            level: log_sink.level as u8,
            callback: Some(invoke_log_callback),
            domains: log_sink.domains.bits() as u16,
        })
    }
}

/** Set the file log sink. To disable the file log sink (the default), set the log level to None.
Log files are written to the sink's directory, which must exist.

Configure the log sinks once, at startup, before other threads use Couchbase Lite. With Couchbase
Lite 4.1.3, changing a sink while another thread is logging (opening a database, replicating, ...)
can deadlock inside the library: two threads end up waiting on each other's logging locks. */
pub fn set_file_log_sink(log_sink: &FileLogSink) {
    let directory = from_str(&log_sink.directory);
    unsafe {
        CBLLogSinks_SetFile(CBLFileLogSink {
            level: log_sink.level as u8,
            directory: directory.get_ref(),
            maxKeptFiles: log_sink.max_kept_files,
            maxSize: log_sink.max_size,
            usePlaintext: log_sink.use_plaintext,
        })
    }
}

/** The current console log sink (by default, warnings and up in all domains). */
pub fn console_log_sink() -> ConsoleLogSink {
    let sink = unsafe { CBLLogSinks_Console() };
    ConsoleLogSink {
        level: Level::from_u8(sink.level).unwrap_or(Level::None),
        domains: DomainMask::from_bits_retain(u32::from(sink.domains)),
    }
}

/** The current custom log sink (disabled by default). */
pub fn custom_log_sink() -> CustomLogSink {
    let sink = unsafe { CBLLogSinks_CustomSink() };
    CustomLogSink {
        level: Level::from_u8(sink.level).unwrap_or(Level::None),
        callback: *LOG_CALLBACK.read().unwrap_or_else(|e| e.into_inner()),
        domains: DomainMask::from_bits_retain(u32::from(sink.domains)),
    }
}

/** The current file log sink (disabled by default, with level None and an empty directory). */
pub fn file_log_sink() -> FileLogSink {
    let sink = unsafe { CBLLogSinks_File() };
    FileLogSink {
        level: Level::from_u8(sink.level).unwrap_or(Level::None),
        directory: unsafe { sink.directory.as_str() }
            .unwrap_or_default()
            .to_owned(),
        max_kept_files: sink.maxKeptFiles,
        max_size: sink.maxSize,
        use_plaintext: sink.usePlaintext,
    }
}

//////// INTERNALS:

// Written by `set_custom_log_sink` while Couchbase Lite threads may be logging: needs a lock.
static LOG_CALLBACK: RwLock<LogCallback> = RwLock::new(None);

unsafe extern "C" fn invoke_log_callback(
    c_domain: CBLLogDomain,
    c_level: CBLLogLevel,
    msg: FLString,
) {
    // Copy the callback out so the lock isn't held while it runs (it may reconfigure logging)
    let callback = *LOG_CALLBACK.read().unwrap_or_else(|e| e.into_inner());
    if let Some(cb) = callback {
        let domain = Domain::from_u8(c_domain).unwrap_or(Domain::None);
        let level = Level::from_u8(c_level).unwrap_or(Level::None);
        // Don't log the panic through the logger that just panicked: it goes to stderr.
        crate::ffi_guard::guard("log", (), || {
            cb(
                domain,
                level,
                unsafe { msg.as_str() }.unwrap_or("Empty error"),
            )
        });
    }
}
