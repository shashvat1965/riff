//! Bridge between gpui's executor and a tokio runtime.
//!
//! librespot and reqwest need tokio; gpui runs its own executor. Every async
//! backend call is spawned onto the tokio runtime and the UI awaits the
//! `JoinHandle`, which is executor-agnostic.

use std::future::Future;
use std::sync::OnceLock;

use tokio::runtime::Runtime;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

pub fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("riff-tokio")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

/// Run `fut` on tokio and return a future the gpui side can await.
pub fn run<F, T>(fut: F) -> impl Future<Output = anyhow::Result<T>> + 'static
where
    F: Future<Output = anyhow::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let handle = runtime().spawn(fut);
    async move { handle.await.map_err(anyhow::Error::from)? }
}
