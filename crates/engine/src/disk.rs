//! Free disk space on the home's disk (#19). Health's Free disk row is
//! refreshed with the scheduler's 15-minute pass, and the owner is told when
//! it turns low or worse (a repeat of the same level at most once a day).
//! Below a fifth of `min_free_disk_gb`, runs wait, as with a reached budget
//! cap: new starts are refused, a queued run that gets its slot is blocked,
//! and the scheduler fires no trigger and refreshes no knowledge pack, so
//! nothing is written to a disk that is nearly full. A run already going
//! is #18's.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use std::sync::atomic::Ordering;
use std::time::Duration;

use hangar_core::enums::CheckStatus;

use crate::Engine;
use crate::health::{disk_check, disk_floor_gb, space_text};

/// How long one measurement is used (a refusal always measures again).
const DISK_CACHE: Duration = Duration::from_secs(10);
/// A repeat of the same "disk space low" level at most this often.
const DISK_ALARM_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

impl<S: crate::Scope> Engine<S> {
    /// Free GB on the home's disk (`None`: it could not be measured), from a
    /// measurement under ten seconds old unless `fresh`.
    pub(crate) async fn free_disk(&self, fresh: bool) -> Option<f64> {
        let cached =
            self.inner.disk.lock().ok().and_then(|c| *c).filter(|(at, _)| !fresh && self.inner.clock.mono().since(*at) < DISK_CACHE);
        if let Some((_, free)) = cached {
            return free;
        }
        let free = crate::health::free_disk_gb(self.layout().root()).await;
        let _ = self.inner.disk.lock().map(|mut c| *c = Some((self.inner.clock.mono(), free)));
        free
    }

    /// Why runs wait now, if the home's disk is nearly full. Unmeasured is
    /// never full, and a refusal is measured fresh, so space just freed
    /// counts at once.
    pub(crate) async fn disk_refusal(&self) -> Option<String> {
        self.disk_refusal_measured(true).await
    }

    /// [`Self::disk_refusal`], from the last measurement unless `fresh`: a
    /// page that only shows it (#29) never measures on every redraw.
    pub(crate) async fn disk_refusal_measured(&self, fresh: bool) -> Option<String> {
        if !self.inner.watch_disk {
            return None;
        }
        let floor = disk_floor_gb(self.registry().settings.min_free_disk_gb);
        if self.free_disk(false).await? >= floor {
            return None;
        }
        let free = self.free_disk(fresh).await?;
        (free < floor).then(|| {
            format!(
                "Only {} free on the disk that holds the Hangar home: runs wait until there is at least {}. Free some disk space.",
                space_text(free),
                space_text(floor)
            )
        })
    }

    /// The scheduler's gate: whether runs wait now. The log says so when
    /// that changes, not on every tick.
    pub(crate) async fn disk_waits(&self) -> bool {
        let why = self.disk_refusal().await;
        if self.inner.disk_waiting.swap(why.is_some(), Ordering::SeqCst) != why.is_some() {
            match &why {
                Some(why) => tracing::warn!("{why} Triggers and knowledge refreshes wait too."),
                None => tracing::info!("there is room on the disk again: triggers fire"),
            }
        }
        why.is_some()
    }
}

impl Engine {
    /// Remove the workspaces of finished runs older than `workspace_keep_days` (0: keep them), so
    /// they do not pile up for good (#40 Y5-F05). The run's record, transcript and drafts stay, and
    /// so does the workspace of a run that tripped an injection tripwire, which is evidence the
    /// owner may still look at. Returns how many were removed.
    pub async fn prune_workspaces(&self) -> usize {
        let days = self.registry().settings.workspace_keep_days;
        if days == 0 {
            return 0;
        }
        // A value past the calendar keeps everything (validation bounds it too).
        let Some(cutoff) = i64::try_from(days).ok().and_then(chrono::Duration::try_days).and_then(|d| self.now().checked_sub_signed(d))
        else {
            return 0;
        };
        let filter = hangar_store::RunFilter { include_evals: true, uncapped: true, ..Default::default() };
        let mut removed = 0;
        for run in self.store().list_runs(filter).await.unwrap_or_default() {
            let old = run.status.is_terminal() && run.finished_at.is_some_and(|t| t < cutoff);
            let dir = self.layout().run_dir(&run.id).join(crate::workspace::WORKSPACE_DIR);
            if !old || !dir.exists() || self.is_active(&run.id) || self.tripped(&run.id).await {
                continue;
            }
            // A run may have made a folder of its workspace unreadable: give the owner's access back
            // (never through a link) and try again, so one cannot keep its workspace for good.
            let remove = move || {
                std::fs::remove_dir_all(&dir)
                    .or_else(|_| hangar_confine::tree::unlock_tree(&dir).and_then(|()| std::fs::remove_dir_all(&dir)))
            };
            match tokio::task::spawn_blocking(remove).await {
                Ok(Ok(())) => removed += 1,
                Ok(Err(e)) => tracing::warn!("could not remove run {}'s old workspace: {e}", run.id),
                Err(e) => tracing::warn!("could not remove run {}'s old workspace: {e}", run.id),
            }
        }
        if removed > 0 {
            tracing::info!("removed {removed} workspace(s) of runs older than {days} day(s) (`workspace_keep_days`)");
            self.audit("hangar", "workspace.pruned", "home".into(), serde_json::json!({ "runs": removed, "older_than_days": days })).await;
        }
        removed
    }

    /// The scheduler's periodic pass: Health's Free disk row as it is now
    /// (the rest of the app's report is kept), and the owner told when it
    /// turns low or worse.
    pub async fn check_disk(&self) {
        let check = disk_check(self.registry().settings.min_free_disk_gb, self.free_disk(true).await);
        // The rest of the report is kept as it is. With none yet, one without the default AI
        // tool's row is made (that row starts the tool to ask its version, which the tick must
        // not wait for), and the full one follows in the background.
        let (mut checks, partial) = match self.cached_health("app") {
            Some(r) => (r.checks, r.partial),
            None => {
                self.refresh_health_in_background();
                (self.app_health_with(&self.registry(), false).await.checks, true)
            }
        };
        checks.retain(|c| c.id != "disk");
        checks.insert(0, check.clone());
        self.cache_health(&hangar_core::model::HealthReport { partial, ..hangar_core::model::HealthReport::new("app", checks) }).await;
        let level = check.status;
        let due = self.inner.disk_alarm.lock().map(|mut last| {
            let worse = |s: CheckStatus| matches!((s, level), (CheckStatus::Warn, CheckStatus::Fail));
            let due = match *last {
                _ if !matches!(level, CheckStatus::Warn | CheckStatus::Fail) => false,
                None => true,
                Some((at, was)) => worse(was) || self.inner.clock.mono().since(at) >= DISK_ALARM_EVERY,
            };
            // Room again: the next low is news (and a new episode, so never pre-snoozed: see `snooze`).
            *last = if due {
                Some((self.inner.clock.mono(), level))
            } else if matches!(level, CheckStatus::Pass) {
                None
            } else {
                *last
            };
            due
        });
        let due = due.unwrap_or(false);
        if matches!(level, CheckStatus::Pass) {
            let _ = self.inner.store.end_episode("disk").await;
        }
        if due && self.inner.watch_disk {
            self.alert(
                Alert::new(AlertKind::Disk, Rules::critical().about_need("disk", None)).at("health"),
                "Disk space low",
                &format!("{} on the disk that holds the Hangar home. Free some disk space.", check.detail),
            );
        }
    }
}
