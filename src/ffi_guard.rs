//! Keeps a panic in user code from crossing the C boundary.
//!
//! Callbacks registered with Couchbase Lite (change listeners, replication filters, conflict
//! resolvers, ...) run on threads owned by the C library. Since Rust 1.81 a panic that escapes an
//! `extern "C"` function aborts the whole process. Each callback therefore runs its Rust body
//! through [`guard`] (or [`guard_with`]): a panic is caught, reported on stderr, and replaced by a
//! safe answer for the callback in question (cancel the save, keep the local revision, do not
//! replicate the document, ...).

use std::panic::{AssertUnwindSafe, catch_unwind};

/// Runs `f`. If it panics, reports it and returns `on_panic`.
pub(crate) fn guard<R>(callback: &str, on_panic: R, f: impl FnOnce() -> R) -> R {
    guard_with(callback, f, || on_panic)
}

/// Like [`guard`], when the fallback has to be computed (it may write an error out-parameter).
pub(crate) fn guard_with<R>(
    callback: &str,
    f: impl FnOnce() -> R,
    on_panic: impl FnOnce() -> R,
) -> R {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "(no message)".to_string());
            eprintln!("couchbase-lite: a panic in the {callback} callback was caught: {message}");
            on_panic()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_the_value_when_nothing_panics() {
        assert_eq!(guard("test", 0, || 7), 7);
    }

    #[test]
    fn returns_the_fallback_on_panic() {
        assert_eq!(guard("test", 3, || -> i32 { panic!("boom") }), 3);
        assert!(!guard("test", false, || -> bool {
            panic!("{}", String::from("boom"))
        }));
    }

    #[test]
    fn computes_the_fallback_lazily() {
        let mut called = false;
        let v = guard_with(
            "test",
            || 1,
            || {
                called = true;
                2
            },
        );
        assert_eq!(v, 1);
        assert!(!called);
    }
}
