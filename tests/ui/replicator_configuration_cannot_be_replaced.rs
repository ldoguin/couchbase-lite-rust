// The C replicator keeps pointers into the configuration and callbacks it was created with:
// replacing or dropping them while it exists would leave it using freed memory.
use couchbase_lite::*;

fn replace(replicator: &mut Replicator) {
    replicator.config = None;
}

fn main() {}