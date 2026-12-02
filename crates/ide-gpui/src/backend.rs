//! The in-process host and the bridge to the UI thread.
//!
//! The host runs on its own tokio runtime. Its events and the replies that must stay in order with
//! them (document edits) travel through one channel to a single foreground task, which emits them
//! from [`Events`]; the UI thread never waits for the host.

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::{App, AppContext as _, Entity, EventEmitter, Global, Task};
use ide_core::{DocId, IdeError, IdeEvent, IdeResult};
use ide_host::{Host, HostConfig};
use ide_workspace::DocumentInfo;
use ide_workspace::recent::RecentProjects;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const IDENTITY: &str = "ai.l0ng.openidea.gpui";
/// The one window label this front end uses.
pub const WINDOW: &str = "main";

pub const ENV_CONFIG_DIR: &str = "OPENIDEA_GPUI_CONFIG_DIR";
pub const ENV_DATA_DIR: &str = "OPENIDEA_GPUI_DATA_DIR";

/// Never the directories of the desktop app (`ai.l0ng.openidea`).
#[derive(Clone, Debug)]
pub struct Dirs {
    pub config: PathBuf,
    pub data: PathBuf,
}

impl Dirs {
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let under = |base: Option<PathBuf>| base.unwrap_or_else(std::env::temp_dir).join(IDENTITY);
        Self {
            config: var(ENV_CONFIG_DIR).unwrap_or_else(|| under(dirs::config_dir())),
            data: var(ENV_DATA_DIR).unwrap_or_else(|| under(dirs::data_dir())),
        }
    }

    pub fn under(base: &Path) -> Self {
        Self { config: base.join("config"), data: base.join("data") }
    }
}

/// What the host reports, in the order it happened.
#[derive(Clone, Debug)]
pub enum BackendEvent {
    Ide(IdeEvent),
    Edited { doc: DocId, result: IdeResult<u32> },
    Snapshot { doc: DocId, result: Box<IdeResult<DocumentInfo>> },
    Saved { doc: DocId, result: IdeResult<()> },
    Reloaded { doc: DocId, result: IdeResult<()> },
}

pub struct Events;

impl EventEmitter<BackendEvent> for Events {}

#[derive(Clone)]
pub struct Backend {
    pub host: Arc<Host>,
    pub recent: Arc<RecentProjects>,
    pub dirs: Dirs,
    pub events: Entity<Events>,
    runtime: Arc<tokio::runtime::Runtime>,
    tx: UnboundedSender<BackendEvent>,
}

impl Global for Backend {}

impl Backend {
    /// Builds the host and installs the backend as a global. No plugin host is attached.
    pub fn init(cx: &mut App, dirs: Dirs) -> IdeResult<Backend> {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .thread_name("ide-host")
                .build()
                .map_err(|e| IdeError::new(ide_core::error::ErrorKind::Internal, e.to_string()))?,
        );
        for dir in [&dirs.config, &dirs.data] {
            std::fs::create_dir_all(dir)?;
        }
        let languages = Arc::new(ide_language::LanguageRegistry::load(Some(&dirs.config.join("languages")))?);
        let (tx, mut rx) = unbounded::<BackendEvent>();
        let sink_tx = tx.clone();
        let sink: ide_core::SharedSink = Arc::new(move |event| {
            sink_tx.unbounded_send(BackendEvent::Ide(event)).ok();
        });
        let host = Arc::new(Host::new(HostConfig {
            config_dir: dirs.config.clone(),
            data_dir: dirs.data.clone(),
            local_data_dir: dirs.data.clone(),
            languages,
            syntax: Arc::default(),
            sink_for: Box::new(move |_| sink.clone()),
            owner: |w| w,
            runtime: runtime.handle().clone(),
            project_environment: true,
        }));
        let events = cx.new(|_| Events);
        let backend = Backend {
            host,
            recent: Arc::new(RecentProjects::load(&dirs.config)),
            dirs,
            events: events.clone(),
            runtime,
            tx,
        };
        cx.spawn(async move |cx| {
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while let Ok(Some(next)) = rx.try_next() {
                    batch.push(next);
                }
                events.update(cx, |_, cx| batch.into_iter().for_each(|event| cx.emit(event)));
            }
        })
        .detach();
        let on_quit = backend.clone();
        cx.on_app_quit(move |_| {
            let backend = on_quit.clone();
            async move { backend.shutdown().await }
        })
        .detach();
        cx.set_global(backend.clone());
        Ok(backend)
    }

    pub fn get(cx: &App) -> Backend {
        cx.global::<Backend>().clone()
    }

    /// Runs `f` on the host runtime and hands the result to the UI thread.
    pub fn call<T, Fut>(&self, cx: &App, f: impl FnOnce(Arc<Host>) -> Fut + Send + 'static) -> Task<IdeResult<T>>
    where
        T: Send + 'static,
        Fut: Future<Output = IdeResult<T>> + Send + 'static,
    {
        let (done, result) = futures::channel::oneshot::channel();
        let host = self.host.clone();
        self.runtime.spawn(async move {
            done.send(f(host).await).ok();
        });
        cx.spawn(async move |_| {
            result.await.unwrap_or_else(|_| Err(IdeError::new(ide_core::error::ErrorKind::Cancelled, "host stopped")))
        })
    }

    /// Direct calls skip the gate the RPC dispatcher applies, so a command that needs a trusted
    /// project checks it here first.
    pub fn call_trusted<T, Fut>(
        &self,
        cx: &App,
        f: impl FnOnce(Arc<Host>) -> Fut + Send + 'static,
    ) -> Task<IdeResult<T>>
    where
        T: Send + 'static,
        Fut: Future<Output = IdeResult<T>> + Send + 'static,
    {
        self.call(cx, move |host| async move {
            host.require_trust(WINDOW)?;
            f(host).await
        })
    }

    /// Like [`call`](Self::call), but the reply is emitted from [`Events`] right behind the events
    /// the host raised while it ran, so a listener sees them in the order they happened.
    pub fn call_ordered<Fut>(&self, f: impl FnOnce(Arc<Host>) -> Fut + Send + 'static)
    where
        Fut: Future<Output = BackendEvent> + Send + 'static,
    {
        let (host, tx) = (self.host.clone(), self.tx.clone());
        self.runtime.spawn(async move {
            tx.unbounded_send(f(host).await).ok();
        });
    }

    pub async fn shutdown(&self) {
        let host = self.host.clone();
        let (done, finished) = futures::channel::oneshot::channel();
        self.runtime.spawn(async move {
            host.close_project_detached(WINDOW);
            host.shutdown().await;
            done.send(()).ok();
        });
        finished.await.ok();
    }
}
