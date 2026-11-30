// Fleece encoder bindings
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//

//! A thin, safe wrapper around `FLEncoder`, for building Fleece data directly
//! (without going through JSON or mutable collections).

use crate::{
    CblRef, Fleece, FleeceReference,
    c_api::{
        FLEncoder, FLEncoder_BeginArray, FLEncoder_BeginDict, FLEncoder_EndArray,
        FLEncoder_EndDict, FLEncoder_FinishDoc, FLEncoder_Free, FLEncoder_GetError, FLEncoder_New,
        FLEncoder_WriteBool, FLEncoder_WriteData, FLEncoder_WriteDouble, FLEncoder_WriteFloat,
        FLEncoder_WriteInt, FLEncoder_WriteKey, FLEncoder_WriteNull, FLEncoder_WriteString,
        FLEncoder_WriteUInt, FLEncoder_WriteValue, FLError, FLError_kFLEncodeError,
    },
    error::{Error, Result},
    slice::{from_bytes, from_str},
};

/// Builds a Fleece document value by value.
///
/// Write calls must be well-formed: every `begin_array`/`begin_dict` needs a matching `end_*`,
/// and inside a dict each value must be preceded by `write_key`. Errors are sticky: once a call
/// fails, every later call fails too, and `finish` returns the error.
pub struct Encoder {
    cbl_ref: FLEncoder,
}

impl CblRef for Encoder {
    type Output = FLEncoder;
    fn get_ref(&self) -> Self::Output {
        self.cbl_ref
    }
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Encoder {
    pub fn new() -> Self {
        Self {
            cbl_ref: unsafe { FLEncoder_New() },
        }
    }

    fn check(&self, ok: bool) -> Result<()> {
        if ok {
            return Ok(());
        }
        let mut code: FLError = unsafe { FLEncoder_GetError(self.get_ref()) };
        if code == 0 {
            code = FLError_kFLEncodeError;
        }
        Err(Error::fleece_error(code))
    }

    pub fn write_null(&mut self) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteNull(self.get_ref()) })
    }

    pub fn write_bool(&mut self, value: bool) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteBool(self.get_ref(), value) })
    }

    pub fn write_i64(&mut self, value: i64) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteInt(self.get_ref(), value) })
    }

    pub fn write_u64(&mut self, value: u64) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteUInt(self.get_ref(), value) })
    }

    pub fn write_f32(&mut self, value: f32) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteFloat(self.get_ref(), value) })
    }

    pub fn write_f64(&mut self, value: f64) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteDouble(self.get_ref(), value) })
    }

    pub fn write_string(&mut self, value: &str) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteString(self.get_ref(), from_str(value).get_ref()) })
    }

    pub fn write_data(&mut self, value: &[u8]) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteData(self.get_ref(), from_bytes(value).get_ref()) })
    }

    /// Writes an existing Fleece value (deep-copied into the output).
    pub fn write_value<V: FleeceReference>(&mut self, value: &V) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteValue(self.get_ref(), value._fleece_ref()) })
    }

    pub fn begin_array(&mut self, reserve: usize) -> Result<()> {
        self.check(unsafe { FLEncoder_BeginArray(self.get_ref(), reserve) })
    }

    pub fn end_array(&mut self) -> Result<()> {
        self.check(unsafe { FLEncoder_EndArray(self.get_ref()) })
    }

    pub fn begin_dict(&mut self, reserve: usize) -> Result<()> {
        self.check(unsafe { FLEncoder_BeginDict(self.get_ref(), reserve) })
    }

    pub fn write_key(&mut self, key: &str) -> Result<()> {
        self.check(unsafe { FLEncoder_WriteKey(self.get_ref(), from_str(key).get_ref()) })
    }

    pub fn end_dict(&mut self) -> Result<()> {
        self.check(unsafe { FLEncoder_EndDict(self.get_ref()) })
    }

    /// Finishes encoding and returns the resulting Fleece document.
    pub fn finish(self) -> Result<Fleece> {
        let mut error: FLError = 0;
        let doc = unsafe { FLEncoder_FinishDoc(self.get_ref(), &mut error) };
        if doc.is_null() {
            if error == 0 {
                error = FLError_kFLEncodeError;
            }
            return Err(Error::fleece_error(error));
        }
        // FinishDoc returns a +1 reference, which `Fleece` takes ownership of.
        Ok(Fleece { cbl_ref: doc })
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { FLEncoder_Free(self.get_ref()) }
    }
}
