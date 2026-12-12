use super::{IdPair, ThrottledInfo};

use std::{collections::HashMap, convert::Infallible, future::Future, sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::Instant};

/// Throttling state shared by clones of the middleware.
pub trait Storage: Clone + Send + Sync + 'static {
    type Error: Into<anyhow::Error>;

    /// Atomically allow the first request for a bot and peer, returning `None`.
    /// Return [`ThrottledInfo`] for later requests without extending the interval.
    /// A zero interval disables throttling.
    fn check(
        &self,
        bot_id: i64,
        key: IdPair,
        rate: Duration,
    ) -> impl Future<Output = Result<Option<ThrottledInfo>, Self::Error>> + Send;
}

#[derive(Debug)]
struct Window {
    start: Instant,
    rate: Duration,
    exceeded_count: u64,
}

/// In-process limits shared by clones. Each new store starts empty.
#[derive(Debug, Clone, Default)]
pub struct MemoryStorage {
    windows: Arc<Mutex<HashMap<(i64, IdPair), Window>>>,
}

impl MemoryStorage {
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Storage for MemoryStorage {
    type Error = Infallible;

    async fn check(
        &self,
        bot_id: i64,
        key: IdPair,
        rate: Duration,
    ) -> Result<Option<ThrottledInfo>, Self::Error> {
        if rate.is_zero() {
            return Ok(None);
        }

        let mut windows = self.windows.lock().await;
        let now = Instant::now();
        let key = (bot_id, key);
        if let Some(window) = windows.get_mut(&key) {
            let time_left = window.rate.saturating_sub(now.duration_since(window.start));
            if !time_left.is_zero() {
                window.exceeded_count += 1;
                return Ok(Some(ThrottledInfo {
                    exceeded_count: window.exceeded_count,
                    time_left,
                }));
            }
        } else {
            windows.retain(|_, window| now.duration_since(window.start) < window.rate);
        }

        windows.insert(
            key,
            Window {
                start: now,
                rate,
                exceeded_count: 0,
            },
        );
        Ok(None)
    }
}
