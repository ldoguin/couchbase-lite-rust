// A Fleece value borrows the document it was read from.
use couchbase_lite::*;

fn main() {
    let name = {
        let doc = Document::new_with_id("a");
        doc.properties().get("name")
    };
    let _ = name.as_string();
}