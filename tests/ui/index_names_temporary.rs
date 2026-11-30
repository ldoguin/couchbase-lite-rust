// The array of index names is owned by the caller, so values read from a temporary one can't be kept.
use couchbase_lite::collection::Collection;

fn first_index(collection: &Collection) {
    let name = collection
        .get_index_names()
        .unwrap()
        .iter()
        .next()
        .unwrap();
    let _ = name.as_string();
}

fn main() {}