// A value read from a row can't outlive the result set.
use couchbase_lite::*;

fn first_value(query: &Query) {
    let value = {
        let mut results = query.execute().unwrap();
        results.next_row().unwrap().get(0)
    };
    let _ = value.as_i64();
}

fn main() {}