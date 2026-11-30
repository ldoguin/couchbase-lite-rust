// Rows can't be collected: each one is invalidated by the next call to `next_row`.
use couchbase_lite::*;

fn collect(mut results: ResultSet) {
    let mut rows = Vec::new();
    while let Some(row) = results.next_row() {
        rows.push(row);
    }
    let _ = rows.len();
}

fn main() {}