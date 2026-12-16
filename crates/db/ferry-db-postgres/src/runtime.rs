//! The async runtime for PostgreSQL's client: one, made when first needed.

use std::future::Future;
use std::sync::LazyLock;
use tokio::runtime::Runtime;

static RT: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        // Only waits on sockets: two threads are plenty.
        .worker_threads(2)
        .thread_name("postgres-async")
        .enable_all()
        .build()
        .expect("the async runtime can't start")
});

/// Runs `f` to the end on the runtime, blocking this thread (never call it from inside the
/// runtime).
pub fn block_on<F: Future>(f: F) -> F::Output {
    RT.block_on(f)
}

/// Runs `f` on the runtime in the background.
pub fn spawn<F>(f: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    RT.spawn(f)
}
