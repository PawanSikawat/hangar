//! Health says whether alerts can show as desktop notifications (#51), and a desktop that
//! cannot is a warning that points at chats, never a failure.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use hangar_core::enums::CheckStatus;
use hangar_engine::Engine;
use hangar_engine::notify::{DesktopStatus, Notifier};
use hangar_store::Store;

#[derive(Debug)]
struct Fixed(DesktopStatus);

#[async_trait]
impl Notifier for Fixed {
    fn notify(&self, _title: &str, _body: &str) {}

    async fn desktop_status(&self) -> DesktopStatus {
        self.0.clone()
    }
}

fn engine(root: &Path, status: DesktopStatus) -> Engine {
    std::fs::write(root.join("hangar.yaml"), "claude_binary: sh\n").expect("write");
    Engine::builder(root).store(Store::in_memory().expect("store")).notifier(Arc::new(Fixed(status))).build().expect("engine")
}

async fn row(status: DesktopStatus) -> Option<hangar_core::model::CheckResult> {
    let home = tempfile::tempdir().expect("tempdir");
    let e = engine(home.path(), status);
    e.health_all().await.remove(0).checks.into_iter().find(|c| c.id == "notifications")
}

#[tokio::test]
async fn health_reports_desktop_notifications_as_available() {
    let c = row(DesktopStatus::Available).await.expect("a row");
    assert_eq!((c.status, c.remedy), (CheckStatus::Pass, None));
}

#[tokio::test]
async fn health_says_why_there_is_no_desktop_and_points_at_chats() {
    let c = row(DesktopStatus::Unavailable("no session bus".into())).await.expect("a row");
    assert_eq!(c.status, CheckStatus::Warn);
    assert_eq!(c.detail, "no session bus");
    assert!(c.remedy.expect("remedy").contains("Slack, Telegram"));
}

#[tokio::test]
async fn a_home_without_desktop_notifications_has_no_row() {
    assert!(row(DesktopStatus::Off).await.is_none());
}

/// While the service is still being asked, Health shows no row rather than a guess, and does not wait.
#[tokio::test]
async fn a_status_still_being_checked_has_no_row_yet() {
    assert!(row(DesktopStatus::Checking).await.is_none());
}
