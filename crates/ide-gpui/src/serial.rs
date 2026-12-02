//! One ordered queue of host calls: each runs after the one before has finished.

use crate::backend::Backend;
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::{App, Task};
use ide_core::IdeResult;
use ide_host::Host;
use std::future::Future;
use std::sync::Arc;

pub struct Serial<T> {
    tx: UnboundedSender<T>,
    _task: Task<()>,
}

impl<T: Send + 'static> Serial<T> {
    pub fn new<F>(
        backend: Backend,
        cx: &App,
        run: impl Fn(Arc<Host>, Arc<str>, T) -> F + Send + Sync + Clone + 'static,
    ) -> Self
    where
        F: Future<Output = IdeResult<()>> + Send + 'static,
    {
        let (tx, mut rx) = unbounded::<T>();
        let task = cx.spawn(async move |cx| {
            while let Some(item) = rx.next().await {
                let run = run.clone();
                let call = cx.update(|cx| backend.call(cx, move |host, w| run(host, w, item)));
                if let Err(e) = call.await {
                    tracing::warn!("queued host call: {}", e.message);
                }
            }
        });
        Self { tx, _task: task }
    }

    pub fn push(&self, item: T) {
        self.tx.unbounded_send(item).ok();
    }
}
