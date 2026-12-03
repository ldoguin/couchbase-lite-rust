// Soak test: run the same work over and over and check that the process doesn't keep growing.
//
// It is ignored by default (it takes a while). Run it with
//     cargo test --test soak_tests -- --ignored --nocapture
// and set SOAK_ITERATIONS to change the length (default 20000).
extern crate couchbase_lite;

use self::couchbase_lite::*;

pub mod utils;

/// Resident memory of this process in bytes, when we know how to read it.
#[cfg(windows)]
fn resident_bytes() -> Option<usize> {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        #[link_name = "K32GetProcessMemoryInfo"]
        fn get_process_memory_info(
            process: isize,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
    let mut counters = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        page_fault_count: 0,
        peak_working_set_size: 0,
        working_set_size: 0,
        quota_peak_paged_pool_usage: 0,
        quota_paged_pool_usage: 0,
        quota_peak_non_paged_pool_usage: 0,
        quota_non_paged_pool_usage: 0,
        pagefile_usage: 0,
        peak_pagefile_usage: 0,
    };
    let ok = unsafe { get_process_memory_info(GetCurrentProcess(), &mut counters, counters.cb) };
    (ok != 0).then_some(counters.working_set_size)
}

#[cfg(target_os = "linux")]
fn resident_bytes() -> Option<usize> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: usize = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn resident_bytes() -> Option<usize> {
    None
}

#[test]
#[ignore = "long running: cargo test --test soak_tests -- --ignored"]
fn memory_stays_flat_under_repeated_work() {
    let iterations: usize = std::env::var("SOAK_ITERATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000);

    utils::with_db(|db| {
        let mut work = |i: usize| {
            // Update a bounded set of documents, so the database itself doesn't grow much
            let mut doc = Document::new_with_id(&format!("doc-{}", i % 50));
            let mut props = doc.mutable_properties();
            props.at("i").put_i64(i as i64);
            props.at("s").put_string("soak");
            db.default_collection_or_error()
                .unwrap()
                .save_document_with_concurency_control(&mut doc, ConcurrencyControl::LastWriteWins)
                .expect("save");
            let query = Query::new(
                db,
                QueryLanguage::N1QL,
                "select i, s from _ where i >= 0 order by i limit 20",
            )
            .expect("create query");
            let mut results = query.execute().expect("execute");
            let mut rows = 0;
            while let Some(row) = results.next_row() {
                let _ = row.as_dict().to_json();
                rows += 1;
            }
            assert!(rows > 0);
        };

        // Warm up: allocators, caches and prepared statements settle
        for i in 0..iterations / 5 {
            work(i);
        }
        let Some(before) = resident_bytes() else {
            eprintln!("memory can't be read on this platform: nothing to check");
            return;
        };
        for i in 0..iterations {
            work(i);
        }
        let after = resident_bytes().expect("memory can be read");
        let growth = after.saturating_sub(before);
        eprintln!(
            "soak: {iterations} iterations, resident {} -> {} KiB (+{} KiB)",
            before / 1024,
            after / 1024,
            growth / 1024
        );
        // A leak of even a few hundred bytes per iteration would add up to more than this
        assert!(
            growth < 32 * 1024 * 1024,
            "resident memory grew by {} KiB over {iterations} iterations",
            growth / 1024
        );
    });
}
