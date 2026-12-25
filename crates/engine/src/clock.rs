//! The clock the engine reads (#66): "now" and every timer (sleep, deadline, timeout).
//!
//! Production runs on the system clock. A test builds a [`Clock::manual`] and
//! advances it instantly, so a 60-second undo window is tested exactly without
//! waiting. The engine reads time only through this type; the few reads that
//! stay on the wall clock (file modified times, the racy-timestamp rule in
//! `manifest.rs`, which compares against the filesystem's own clock) are
//! listed in `tests/wall_clock.rs`, which fails on any other.

use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use tokio::sync::Notify;

/// A reading of the monotonic clock: how long after the clock started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Mono(Duration);

impl Mono {
    /// The time between `earlier` and this reading (zero when `earlier` is later).
    pub fn since(self, earlier: Mono) -> Duration {
        self.0.saturating_sub(earlier.0)
    }
}

impl std::ops::Add<Duration> for Mono {
    type Output = Mono;
    fn add(self, d: Duration) -> Mono {
        Mono(self.0.saturating_add(d))
    }
}

impl std::ops::Sub<Duration> for Mono {
    type Output = Mono;
    fn sub(self, d: Duration) -> Mono {
        Mono(self.0.saturating_sub(d))
    }
}

/// A timer that did not finish in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed;

#[derive(Debug)]
struct Manual {
    /// The wall-clock time the clock started at.
    start: DateTime<Utc>,
    /// How far it has been advanced.
    advanced: Mutex<Duration>,
    /// Time only the monotonic reading has passed (a stalled scheduler, a wall clock stepped back): a test hook.
    mono_skew: Mutex<Duration>,
    /// Woken on every advance, so sleepers look again.
    moved: Notify,
    /// Woken when a timer starts waiting (see [`Clock::until_timers`]).
    waiting: Notify,
    /// Timers asleep right now.
    sleepers: Mutex<usize>,
    /// Timers that ever started waiting (see [`Clock::until_started`]).
    started: Mutex<usize>,
}

impl Manual {
    fn elapsed(&self) -> Duration {
        *self.advanced.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mono_elapsed(&self) -> Duration {
        self.elapsed().saturating_add(*self.mono_skew.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[derive(Debug)]
enum Kind {
    System { started: std::time::Instant },
    Manual(Manual),
}

/// What the engine reads for "now" and for its timers. Cloning shares the clock.
#[derive(Clone)]
pub struct Clock(Arc<Kind>);

impl fmt::Debug for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.0 {
            Kind::System { .. } => f.write_str("Clock(system)"),
            Kind::Manual(_) => f.write_str("Clock(manual)"),
        }
    }
}

impl Default for Clock {
    fn default() -> Self {
        Clock::system()
    }
}

impl Clock {
    /// The real clock: what every production engine uses.
    pub fn system() -> Clock {
        Clock(Arc::new(Kind::System { started: std::time::Instant::now() }))
    }

    /// A clock that stands still at the current time until [`Clock::advance`] moves it.
    pub fn manual() -> Clock {
        Clock::manual_at(wall_now())
    }

    /// A manual clock starting at `start`.
    pub fn manual_at(start: DateTime<Utc>) -> Clock {
        Clock(Arc::new(Kind::Manual(Manual {
            start,
            advanced: Mutex::new(Duration::ZERO),
            mono_skew: Mutex::new(Duration::ZERO),
            moved: Notify::new(),
            waiting: Notify::new(),
            sleepers: Mutex::new(0),
            started: Mutex::new(0),
        })))
    }

    /// Whether this clock is a test's manual one.
    pub fn is_manual(&self) -> bool {
        matches!(&*self.0, Kind::Manual(_))
    }

    /// Now, in UTC.
    pub fn now(&self) -> DateTime<Utc> {
        match &*self.0 {
            Kind::System { .. } => wall_now(),
            Kind::Manual(m) => m.start + chrono::Duration::from_std(m.elapsed()).unwrap_or(chrono::Duration::MAX),
        }
    }

    /// Now, in the machine's time zone (days, months and quiet hours follow the owner's calendar).
    pub fn local(&self) -> DateTime<Local> {
        self.now().with_timezone(&Local)
    }

    /// Today's date in the machine's time zone.
    pub fn today(&self) -> chrono::NaiveDate {
        self.local().date_naive()
    }

    /// The ledger period of now: `YYYY-MM` in local time.
    pub fn period(&self) -> String {
        self.local().format("%Y-%m").to_string()
    }

    /// The monotonic clock, for measuring how long something took.
    pub fn mono(&self) -> Mono {
        match &*self.0 {
            Kind::System { started } => Mono(started.elapsed()),
            Kind::Manual(m) => Mono(m.mono_elapsed()),
        }
    }

    /// Wait for `d`. A manual clock waits until it has been advanced by that much.
    pub async fn sleep(&self, d: Duration) {
        match &*self.0 {
            Kind::System { .. } => tokio::time::sleep(d).await,
            Kind::Manual(m) => {
                let until = m.elapsed().saturating_add(d);
                let _asleep = Asleep::new(m);
                loop {
                    let mut moved = std::pin::pin!(m.moved.notified());
                    moved.as_mut().enable();
                    if m.elapsed() >= until {
                        return;
                    }
                    moved.await;
                }
            }
        }
    }

    /// Run `fut`, giving up after `d` on this clock.
    pub async fn timeout<F: Future>(&self, d: Duration, fut: F) -> Result<F::Output, Elapsed> {
        tokio::select! {
            out = fut => Ok(out),
            () = self.sleep(d) => Err(Elapsed),
        }
    }

    /// Move a manual clock forward and wake every timer that is now due. The system clock
    /// cannot be moved, so this does nothing on it.
    /// Move only the monotonic reading, as a scheduler that stalled or a wall clock stepped back would: the wall time and
    /// every timer stay where they are. For tests of what the monotonic clock catches that the wall clock does not.
    pub fn advance_mono_only(&self, d: Duration) {
        if let Kind::Manual(m) = &*self.0 {
            let mut s = m.mono_skew.lock().unwrap_or_else(PoisonError::into_inner);
            *s = s.saturating_add(d);
        }
    }

    pub fn advance(&self, d: Duration) {
        if let Kind::Manual(m) = &*self.0 {
            let mut a = m.advanced.lock().unwrap_or_else(PoisonError::into_inner);
            *a = a.saturating_add(d);
            drop(a);
            m.moved.notify_waiters();
        }
    }

    /// How many timers are asleep on this manual clock right now (zero on the system clock).
    pub fn timers_waiting(&self) -> usize {
        match &*self.0 {
            Kind::Manual(m) => *m.sleepers.lock().unwrap_or_else(PoisonError::into_inner),
            Kind::System { .. } => 0,
        }
    }

    /// Wait until at most `n` timers are asleep on this manual clock (the ones that were due have
    /// woken), then give the tasks that just woke
    /// their turn on a current-thread runtime, so what each did after its timer is done (a store
    /// call it made is queued before whatever the test reads next).
    pub async fn settle_timers(&self, n: usize) {
        if let Kind::Manual(m) = &*self.0 {
            loop {
                let mut w = std::pin::pin!(m.waiting.notified());
                w.as_mut().enable();
                if self.timers_waiting() <= n {
                    break;
                }
                w.await;
            }
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
        }
    }

    /// How many timers have ever started waiting on this manual clock (0 on the system clock).
    pub fn timers_started(&self) -> usize {
        match &*self.0 {
            Kind::Manual(m) => *m.started.lock().unwrap_or_else(PoisonError::into_inner),
            Kind::System { .. } => 0,
        }
    }

    /// Wait, in real time, until `n` timers in all have started waiting on this manual clock: what a task that
    /// sleeps again after its work has done, counted from [`timers_started`](Clock::timers_started) before an
    /// [`advance`](Clock::advance) woke it. Unlike [`until_timers`](Clock::until_timers), a timer that is due but
    /// has not yet woken does not count. Returns at once on the system clock.
    pub async fn until_started(&self, n: usize) {
        if let Kind::Manual(m) = &*self.0 {
            loop {
                let mut w = std::pin::pin!(m.waiting.notified());
                w.as_mut().enable();
                if self.timers_started() >= n {
                    return;
                }
                w.await;
            }
        }
    }

    /// Wait, in real time, until `n` timers are asleep on this manual clock: the moment after
    /// which an [`advance`](Clock::advance) is certain to reach them. Returns at once on the
    /// system clock.
    pub async fn until_timers(&self, n: usize) {
        if let Kind::Manual(m) = &*self.0 {
            loop {
                let mut w = std::pin::pin!(m.waiting.notified());
                w.as_mut().enable();
                if self.timers_waiting() >= n {
                    return;
                }
                w.await;
            }
        }
    }
}

/// Counts a sleeping timer for as long as it lives.
struct Asleep<'a>(&'a Manual);

impl<'a> Asleep<'a> {
    fn new(m: &'a Manual) -> Self {
        *m.sleepers.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        *m.started.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        m.waiting.notify_waiters();
        Asleep(m)
    }
}

impl Drop for Asleep<'_> {
    fn drop(&mut self) {
        let mut s = self.0.sleepers.lock().unwrap_or_else(PoisonError::into_inner);
        *s = s.saturating_sub(1);
        drop(s);
        self.0.waiting.notify_waiters();
    }
}

/// The wall clock: only [`Clock`] reads it.
fn wall_now() -> DateTime<Utc> {
    Utc::now()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn a_manual_clock_stands_still_until_advanced() {
        let c = Clock::manual();
        let (t0, m0) = (c.now(), c.mono());
        assert_eq!(c.now(), t0);
        c.advance(Duration::from_secs(90));
        assert_eq!(c.now(), t0 + chrono::Duration::seconds(90));
        assert_eq!(c.mono().since(m0), Duration::from_secs(90));
        assert_eq!(m0.since(c.mono()), Duration::ZERO);
        assert_eq!((m0 + Duration::from_secs(5)) - Duration::from_secs(5), m0);
        assert_eq!(c.today(), c.local().date_naive());
        assert!(c.is_manual() && !Clock::system().is_manual());
        assert_eq!(Clock::manual_at(t0).now(), t0);
        assert_eq!(format!("{c:?} {:?}", Clock::default()), "Clock(manual) Clock(system)");
    }

    /// A due timer that has not woken still counts as asleep, but not as started again: only a task that woke, did its
    /// work and slept again moves the count of started timers.
    #[tokio::test]
    async fn a_timer_counts_as_started_again_only_once_its_task_has_slept_again() {
        let c = Clock::manual();
        let rounds = Arc::new(Mutex::new(0usize));
        let task = {
            let (c, rounds) = (c.clone(), rounds.clone());
            tokio::spawn(async move {
                for _ in 0..2 {
                    c.sleep(Duration::from_secs(1)).await;
                    *rounds.lock().expect("rounds") += 1;
                }
                c.sleep(Duration::from_secs(60)).await;
            })
        };
        c.until_started(1).await;
        let before = c.timers_started();
        c.advance(Duration::from_secs(1));
        assert_eq!(c.timers_waiting(), 1, "due, not yet woken: still counted asleep");
        c.until_started(before + 1).await;
        assert_eq!(*rounds.lock().expect("rounds"), 1, "it woke and did its work before it slept again");
        c.advance(Duration::from_secs(1));
        c.until_started(before + 2).await;
        assert_eq!((*rounds.lock().expect("rounds"), c.timers_started()), (2, 3));
        task.abort();
        assert_eq!(Clock::system().timers_started(), 0);
        Clock::system().until_started(5).await;
    }

    #[tokio::test]
    async fn a_sleep_ends_when_the_clock_has_been_advanced_far_enough() {
        let c = Clock::manual();
        let done = Arc::new(AtomicBool::new(false));
        let task = {
            let (c, done) = (c.clone(), done.clone());
            tokio::spawn(async move {
                c.sleep(Duration::from_secs(60)).await;
                done.store(true, Ordering::SeqCst);
            })
        };
        c.until_timers(1).await;
        assert_eq!(c.timers_waiting(), 1);
        c.advance(Duration::from_secs(59));
        tokio::task::yield_now().await;
        assert!(!done.load(Ordering::SeqCst), "one second early");
        c.advance(Duration::from_secs(1));
        task.await.expect("joined");
        assert!(done.load(Ordering::SeqCst));
        c.settle_timers(0).await;
        assert_eq!(c.timers_waiting(), 0);
        Clock::system().settle_timers(0).await;
    }

    #[tokio::test]
    async fn a_timeout_gives_up_only_when_the_clock_says_so() {
        let c = Clock::manual();
        assert_eq!(c.timeout(Duration::from_secs(5), async { 7 }).await, Ok(7));
        let waiting = {
            let c = c.clone();
            tokio::spawn(async move { c.timeout(Duration::from_secs(5), std::future::pending::<()>()).await })
        };
        c.until_timers(1).await;
        c.advance(Duration::from_secs(5));
        assert_eq!(waiting.await.expect("joined"), Err(Elapsed));
    }

    #[tokio::test(start_paused = true)]
    async fn the_system_clock_sleeps_through_tokio_and_ignores_advance() {
        let c = Clock::system();
        c.advance(Duration::from_secs(1000));
        assert_eq!(c.timers_waiting(), 0);
        c.until_timers(3).await;
        let t = tokio::time::Instant::now();
        c.sleep(Duration::from_secs(2)).await;
        assert!(t.elapsed() >= Duration::from_secs(2));
        assert!((c.now() - wall_now()).num_seconds().abs() < 5);
    }
}
