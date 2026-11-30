// A row is only valid until the result set moves on.
use couchbase_lite::*;

fn use_rows(mut results: ResultSet) {
    let first = results.next_row().unwrap();
    let _second = results.next_row();
    let _ = first.get(0);
}

fn main() {}