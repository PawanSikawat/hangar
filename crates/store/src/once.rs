//! Notices that go out once: the claim is a unique key, so of any number of racing callers (in this process or another
//! one on the home) exactly one is told it took it.

use chrono::{DateTime, Utc};
use rusqlite::params;

use crate::{Result, Store};

impl Store {
    /// Claim `key`: `true` for the one caller that took it, `false` for every other, now or later.
    pub async fn claim_once(&self, key: &str, at: DateTime<Utc>) -> Result<bool> {
        let key = key.to_string();
        self.call(move |c| Ok(c.execute("INSERT INTO once (key, at) VALUES (?1, ?2) ON CONFLICT DO NOTHING", params![key, at])? == 1)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_key_is_claimed_by_exactly_one_of_many_racing_callers() {
        let store = Store::in_memory().expect("store");
        let at = Utc::now();
        let tasks: Vec<_> = (0..16)
            .map(|_| {
                let s = store.clone();
                tokio::spawn(async move { s.claim_once("budget.reached|budget:home:2026-12", at).await.expect("claim") })
            })
            .collect();
        let mut took = 0;
        for t in tasks {
            took += usize::from(t.await.expect("task"));
        }
        assert_eq!(took, 1);
        assert!(store.claim_once("budget.reached|budget:a:2026-12", at).await.expect("other key"));
    }
}
