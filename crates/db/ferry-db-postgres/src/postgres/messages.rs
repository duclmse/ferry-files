//! PostgreSQL's errors as plain sentences.

use super::*;

pub(super) fn gone_cursor() -> String {
    "These results were closed. Run the query again.".into()
}

/// The server's message as a sentence: Postgres writes them in lower case without a full stop.
pub(super) fn sentence(s: &str) -> String {
    let mut c = s.chars();
    let mut out: String = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    };
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// Postgres's error in plain words where it has a common cause.
pub(super) fn plain(e: &tokio_postgres::Error) -> String {
    if let Some(db) = e.as_db_error() {
        let code = db.code();
        if *code == SqlState::QUERY_CANCELED {
            return "Stopped.".into();
        }
        if *code == SqlState::READ_ONLY_SQL_TRANSACTION {
            return "This connection is read-only, so it can't change the database.".into();
        }
        if *code == SqlState::INVALID_PASSWORD
            || *code == SqlState::INVALID_AUTHORIZATION_SPECIFICATION
        {
            return format!(
                "The server refused the user or password: {}",
                sentence(db.message())
            );
        }
        let mut s = sentence(db.message());
        if let Some(d) = db.detail() {
            let _ = write!(s, "\n{}", sentence(d));
        }
        if let Some(h) = db.hint() {
            let _ = write!(s, "\n{}", sentence(h));
        }
        return s;
    }
    if e.is_closed() {
        return "The connection to the server was lost. Connect again.".into();
    }
    sentence(&e.to_string())
}

/// As `plain`, naming the line of `sql` the error is on.
pub(super) fn plain_in(e: &tokio_postgres::Error, sql: &str) -> String {
    match e.as_db_error().and_then(|d| d.position()) {
        Some(ErrorPosition::Original(p)) => {
            let line = sql
                .chars()
                .take((*p as usize).saturating_sub(1))
                .filter(|&c| c == '\n')
                .count()
                + 1;
            format!("Line {line}: {}", plain(e))
        }
        _ => plain(e),
    }
}

/// Why connecting failed, in words that say what to check.
pub(super) fn connect_error(e: &tokio_postgres::Error, s: &Settings) -> String {
    if e.as_db_error().is_some() {
        return plain(e);
    }
    let mut why = e.to_string();
    let mut src = e.source();
    while let Some(x) = src {
        let _ = write!(why, ": {x}");
        src = x.source();
    }
    let at = if s.host.starts_with('/') {
        s.host.clone()
    } else {
        format!("{}:{}", s.host, s.port)
    };
    if why.contains("invalid peer certificate") {
        return format!(
            "The server's certificate isn't trusted ({why}). Choose the CA certificate it was made with, or, if you know this server, set TLS to “Required, certificate not checked”."
        );
    }
    if why.contains("server does not support TLS") {
        return format!(
            "{at} doesn't offer TLS. Set TLS to Off only if the network between you is trusted."
        );
    }
    if why.contains("Connection refused") {
        return format!(
            "Nothing answered at {at}. Check the server and port, and that Postgres is running there."
        );
    }
    if why.contains("timed out") || why.contains("timeout") {
        return format!(
            "{at} didn't answer in time. Check the address, and that a firewall lets you through."
        );
    }
    format!("Can't connect to {at}: {why}")
}
