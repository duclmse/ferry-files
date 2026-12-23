//! The built driver run as Ferry runs it: its own process, over its pipes. No server is needed.

use ferry_db_protocol::Client;
use ferry_db_protocol::wire::Request;
use std::path::Path;

#[test]
fn it_says_what_it_is_and_why_it_cant_connect() {
    let exe = Path::new(env!("CARGO_BIN_EXE_ferry-db-postgres"));
    let c = Client::spawn(exe, "postgres", |l| eprintln!("driver: {l}")).unwrap();
    assert_eq!(c.info().title, "PostgreSQL");
    // A port just let go of, so nothing answers there.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .unwrap()
        .port();
    let e = c
        .call::<()>(Request::Connect {
            fields: [
                ("host", "127.0.0.1".to_string()),
                ("port", port.to_string()),
                ("user", "me".to_string()),
            ]
            .map(|(k, v)| (k.to_string(), v))
            .into(),
            allow: false,
        })
        .unwrap_err();
    assert!(e.contains("Nothing answered at 127.0.0.1:"), "{e}");
}
