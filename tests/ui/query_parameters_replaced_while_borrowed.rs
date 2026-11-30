// The parameter bindings can't be replaced (which frees them) while a view of them is alive.
use couchbase_lite::*;

fn rebind(mut query: Query, params: &MutableDict) {
    let current = query.parameters();
    query.set_parameters(params);
    let _ = current.get("x");
}

fn main() {}