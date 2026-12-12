use super::Storage;
use crate::throttling::{IdPair, ThrottledInfo};

use std::{collections::HashMap, convert::Infallible, sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::Instant};

#[derive(Debug)]
struct Window {
    start: Instant,
    rate: Duration,
    exceeded_count: u64,
}

/// In-process limits shared by clones. Each new store starts empty.
#[derive(Debug, Default, Clone)]
pub struct Memory {
    windows: Arc<Mutex<HashMap<(i64, IdPair), Window>>>,
}

impl Memory {
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Storage for Memory {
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
