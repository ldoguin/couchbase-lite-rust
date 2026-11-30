// A value read from a mutable collection can't be used while the collection is modified.
use couchbase_lite::*;

fn main() {
    let mut dict = MutableDict::new();
    dict.at("a").put_i64(1);
    let a = dict.get("a");
    dict.at("a").put_i64(2);
    let _ = a.as_i64();
}