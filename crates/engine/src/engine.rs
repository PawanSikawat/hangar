//! The engine handle and how it is built.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use hangar_core::layout::Layout;
use hangar_core::model::{AuditEntry, HealthReport};
use hangar_core::registry::Registry;
use hangar_store::Store;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::bus::Bus;
use crate::executor::Executors;
use crate::notify::{MacNotifier, Notifier, RecordingNotifier};

/// The engine. Cheap to clone; every clone shares the same state.
#[derive(Clone, Debug)]
pub struct Engine {
    pub(crate) inner: Arc<Inner>,
}

#[derive(Debug)]
pub(crate) struct Inner {
    pub layout: Layout,
    pub registry: RwLock<Arc<Registry>>,
    pub store: Store,
    pub bus: Bus,
    pub executors: Executors,
    pub notifier: Arc<dyn Notifier>,
    /// Cancellation for runs that are queued or executing.
    pub active: Mutex<HashMap<String, CancellationToken>>,
    /// Bounds how many runs execute at once.
    pub slots: Arc<Semaphore>,
    /// The latest health report per subject (`app`, `automation:<id>`).
    pub health: RwLock<BTreeMap<String, HealthReport>>,
    /// Event sources being polled right now (never two polls of one source at once).
    pub polling: Mutex<HashSet<String>>,
}

/// Configures an [`Engine`].
#[derive(Debug)]
pub struct EngineBuilder {
    home: PathBuf,
    store: Option<Store>,
    executors: Executors,
    notifier: Option<Arc<dyn Notifier>>,
}

impl EngineBuilder {
    /// Use this store instead of the home's `state/hangar.db`.
    pub fn store(mut self, store: Store) -> Self {
        self.store = Some(store);
        self
    }

    pub fn executors(mut self, executors: Executors) -> Self {
        self.executors = executors;
        self
    }

    pub fn notifier(mut self, notifier: Arc<dyn Notifier>) -> Self {
        self.notifier = Some(notifier);
        self
    }

    pub fn build(self) -> crate::Result<Engine> {
        let layout = Layout::new(self.home);
        let registry = Registry::load(layout.root());
        let store = match self.store {
            Some(s) => s,
            None => Store::open(&layout.db())?,
        };
        let notifier: Arc<dyn Notifier> = match self.notifier {
            Some(n) => n,
            None if registry.settings.notifications => Arc::new(MacNotifier),
            None => Arc::new(RecordingNotifier::default()),
        };
        let slots = Arc::new(Semaphore::new(registry.settings.max_concurrent_runs.max(1)));
        Ok(Engine {
            inner: Arc::new(Inner {
                layout,
                registry: RwLock::new(Arc::new(registry)),
                store,
                bus: Bus::default(),
                executors: self.executors,
                notifier,
                active: Mutex::new(HashMap::new()),
                slots,
                health: RwLock::new(BTreeMap::new()),
                polling: Mutex::new(HashSet::new()),
            }),
        })
    }
}

impl Engine {
    pub fn builder(home: impl Into<PathBuf>) -> EngineBuilder {
        EngineBuilder { home: home.into(), store: None, executors: Executors::default(), notifier: None }
    }

    /// The definitions as last loaded.
    pub fn registry(&self) -> Arc<Registry> {
        self.inner.registry.read().map(|r| Arc::clone(&r)).unwrap_or_else(|p| Arc::clone(&p.into_inner()))
    }

    /// Re-read every definition from disk.
    pub fn reload(&self) -> Arc<Registry> {
        let fresh = Arc::new(Registry::load(self.inner.layout.root()));
        if let Ok(mut r) = self.inner.registry.write() {
            *r = Arc::clone(&fresh);
        }
        if let Ok(mut h) = self.inner.health.write() {
            h.clear();
        }
        self.inner.bus.publish("registry", None);
        self.refresh_health_in_background();
        fresh
    }

    /// Recompute every health report without holding up the caller, so pages
    /// show real health instead of "unchecked". Outside a Tokio runtime (some
    /// tests) it does nothing; health is then computed on demand.
    pub fn refresh_health_in_background(&self) {
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let engine = self.clone();
            rt.spawn(async move {
                engine.health_all().await;
            });
        }
    }

    /// Reload only when a definition file changed. Returns whether it did.
    pub fn reload_if_changed(&self) -> bool {
        let current = self.registry().fingerprint;
        if hangar_core::registry::fingerprint(self.inner.layout.root()) == current {
            return false;
        }
        self.reload();
        true
    }

    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    pub fn bus(&self) -> &Bus {
        &self.inner.bus
    }

    pub fn layout(&self) -> &Layout {
        &self.inner.layout
    }

    pub(crate) fn notify(&self, title: &str, body: &str) {
        self.inner.notifier.notify(title, body);
    }

    /// Record an audit entry. Auditing never fails the operation it records.
    pub(crate) async fn audit(&self, actor: &str, action: &str, subject: String, detail: serde_json::Value) {
        if let Err(e) = self.inner.store.audit(AuditEntry::new(actor, action, subject, detail)).await {
            tracing::warn!("could not write the audit log: {e}");
        }
    }

    /// The cached health report for a subject, if one was computed.
    pub fn cached_health(&self, subject: &str) -> Option<HealthReport> {
        self.inner.health.read().ok().and_then(|h| h.get(subject).cloned())
    }

    pub(crate) fn cache_health(&self, report: &HealthReport) {
        if let Ok(mut h) = self.inner.health.write() {
            h.insert(report.subject.clone(), report.clone());
        }
        self.inner.bus.publish("health", Some(&report.subject));
    }

    /// Compute (and cache) one automation's health.
    pub async fn automation_health(&self, id: &str) -> HealthReport {
        let reg = self.registry();
        let report = crate::health::automation(&reg, &self.inner.store, id).await;
        self.cache_health(&report);
        report
    }

    /// Compute (and cache) the app's health and every automation's.
    pub async fn health_all(&self) -> Vec<HealthReport> {
        let reg = self.registry();
        let mut reports = vec![crate::health::app(&reg).await];
        let ids: Vec<String> = reg.automations.keys().cloned().collect();
        let autos = futures::future::join_all(ids.iter().map(|id| crate::health::automation(&reg, &self.inner.store, id))).await;
        reports.extend(autos);
        for r in &reports {
            self.cache_health(r);
        }
        reports
    }

    /// Fail runs interrupted by a restart and attach an investigate item to each.
    pub async fn recover(&self) -> crate::Result<usize> {
        let runs = self.inner.store.fail_interrupted_runs().await?;
        for run in &runs {
            self.attach_failure_item(run, run.error.as_deref().unwrap_or("interrupted")).await;
            self.refresh_closure(&run.id).await;
        }
        Ok(runs.len())
    }
}
