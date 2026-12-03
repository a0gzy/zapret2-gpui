//! Small bridge between the UI frame loop and the tokio runtime.
//!
//! A [`Job`] is a single in-flight background operation owned by a page:
//! the page starts it, renders a busy state while it runs and takes the
//! result exactly once when it lands. Completion requests a repaint, so the
//! UI never polls on a timer.

use std::future::Future;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use super::repaint::Repaint;
use tokio::runtime::Handle;

use super::backend::Core;

/// Everything a page needs to run background work.
#[derive(Clone)]
pub struct Rt {
    pub handle: Handle,
    pub ctx: Repaint,
    pub core: Arc<Core>,
}

impl Rt {
    /// Fire-and-forget task; the UI is repainted when it finishes.
    pub fn spawn<F>(&self, fut: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let ctx = self.ctx.clone();
        self.handle.spawn(async move {
            fut.await;
            ctx.request_repaint();
        });
    }
}

pub struct Job<T> {
    rx: Option<Receiver<T>>,
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Self { rx: None }
    }
}

impl<T: Send + 'static> Job<T> {
    /// Starts an async operation. A previous unfinished run is detached:
    /// its result is dropped.
    pub fn run<F>(&mut self, rt: &Rt, fut: F)
    where
        F: Future<Output = T> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let ctx = rt.ctx.clone();
        rt.handle.spawn(async move {
            let value = fut.await;
            let _ = tx.send(value);
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }

    /// Starts a blocking operation (process spawns, registry, file IO)
    /// on the blocking pool so the async workers stay free.
    pub fn run_blocking<F>(&mut self, rt: &Rt, work: F)
    where
        F: FnOnce() -> T + Send + 'static,
    {
        self.run(rt, async move {
            tokio::task::spawn_blocking(work)
                .await
                .expect("blocking UI job panicked")
        });
    }

    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Returns the result once, when it is ready.
    pub fn take(&mut self) -> Option<T> {
        let rx = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(value) => {
                self.rx = None;
                Some(value)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                None
            }
        }
    }
}
