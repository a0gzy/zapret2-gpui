//! UI-neutral "something changed, draw again" handle.
//!
//! The backend runs on tokio threads and knows nothing about the UI
//! toolkit. Whoever builds it passes a callback that wakes the UI; the
//! backend calls it after every state change.

use std::sync::Arc;

#[derive(Clone)]
pub struct Repaint(Arc<dyn Fn() + Send + Sync>);

impl Repaint {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(wake))
    }

    /// Asks the UI to redraw. Cheap and callable from any thread.
    pub fn request_repaint(&self) {
        (self.0)();
    }
}
