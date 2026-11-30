//! Compile-fail tests: the lifetime rules that make Fleece values, query rows and friends safe.
//! Each file in `tests/ui` is a program that used to compile (and read freed memory) and must now
//! be rejected, with the error recorded in the matching `.stderr` file.
//!
//! The expected messages come from rustc, so they can change with the compiler version. To
//! refresh them: `TRYBUILD=overwrite cargo test --test ui_tests`, then review the diff.

#[test]
fn lifetimes_are_enforced() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/*.rs");
}
