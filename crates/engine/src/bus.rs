//! Change notifications for live views.
//!
//! The engine publishes a small event whenever a record changes; the server
//! forwards them to browsers (server-sent events), which refetch what they show.
//! Events carry ids, never content, so a slow subscriber can only miss a nudge.

use serde::Serialize;
use tokio::sync::broadcast;

/// The kind published once when the server is stopping: live feeds end on it
/// (#40 X1-F08), so an open browser tab cannot hold the shutdown.
pub const SHUTDOWN: &str = "shutdown";

/// What changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    /// `run`, `item`, `draft`, `case`, `health`, `registry`, `knowledge`, `trigger`, or [`SHUTDOWN`].
    pub kind: &'static str,
    pub id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Bus {
    tx: broadcast::Sender<Change>,
}

impl Default for Bus {
    fn default() -> Self {
        Self { tx: broadcast::channel(512).0 }
    }
}

impl Bus {
    pub fn publish(&self, kind: &'static str, id: Option<&str>) {
        // No subscribers is fine.
        let _ = self.tx.send(Change { kind, id: id.map(String::from) });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.tx.subscribe()
    }
}
