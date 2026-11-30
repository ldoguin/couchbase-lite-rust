// The callback behind a registered listener must outlive its token: moving it out of the
// `Listener` (and dropping it) would leave Couchbase Lite calling freed memory.
use couchbase_lite::*;

fn steal_callback(listener: Listener<Box<dyn Fn()>>) {
    let Listener { _listener, .. } = listener;
    drop(_listener);
}

fn main() {}