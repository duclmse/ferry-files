//! Request files: read by every reader, and what an import holds written out again.
#![no_main]
use ferry_request::{
    BrunoAdapter, CurlAdapter, HarAdapter, OpenApiAdapter, OpenCollectionAdapter, PostmanAdapter,
    client_parser,
};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(all) = client_parser::request_collection_with_spans(s) {
        for (_, at) in all {
            // The editor cuts the text at these.
            let _ = (&s[at.line], &s[at.headers], &s[at.body]);
        }
    }
    if let Ok(t) = BrunoAdapter::import(s) {
        BrunoAdapter::export(&t);
        CurlAdapter::export(&t);
    }
    if let Ok(t) = CurlAdapter::import(s, None) {
        CurlAdapter::export(&t);
    }
    let _ = CurlAdapter::to_http(s, None);
    let _ = HarAdapter::import(s);
    let _ = OpenApiAdapter::import(s);
    let _ = OpenCollectionAdapter::import(s);
    let _ = PostmanAdapter::import(s);
});
