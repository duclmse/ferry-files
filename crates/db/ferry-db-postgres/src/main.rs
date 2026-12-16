//! A database driver for Ferry: PostgreSQL servers.
//!
//! Ferry starts it as `ferry-db-postgres serve` and speaks `ferry_db_protocol` with it. Put the
//! built executable in Ferry's drivers folder (Settings > Databases) and turn it on there.

mod postgres;
mod runtime;

fn main() {
    if std::env::args().nth(1).as_deref() != Some("serve") {
        eprintln!(
            "This is a database driver for Ferry. Ferry starts it as `ferry-db-postgres serve`."
        );
        std::process::exit(2);
    }
    if let Err(e) = ferry_db_protocol::serve(postgres::Postgres) {
        eprintln!("ferry-db-postgres: {e}");
        std::process::exit(1);
    }
}
