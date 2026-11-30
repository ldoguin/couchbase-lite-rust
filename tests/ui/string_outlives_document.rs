// A string read from a value borrows the data it lives in, not the (temporary) value.
use couchbase_lite::*;

fn main() {
    let s: &str = {
        let doc = Document::new_with_id("a");
        doc.properties().get("name").as_string().unwrap_or_default()
    };
    println!("{s}");
}