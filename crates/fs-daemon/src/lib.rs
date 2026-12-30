/// fsd's version and the commit it was built from, as `fsd --version` shows it (build.rs).
pub const VERSION: &str = env!("BUILD_VERSION");

pub mod api;
pub mod archive;
pub mod code_index;
pub mod config;
pub mod config_edit;
pub mod daemon;
pub mod disk_book;
pub mod disks_kept;
pub mod error;
pub mod extensions;
pub mod index_file;
pub mod indexer;
pub mod process_memory;
pub mod query;
pub mod scheduler;
pub mod service;
pub mod stop;
pub mod store;
pub mod watch_list;
pub mod watcher;
pub mod zidx;
