//! Choose which updates share a rate limit with [`Strategy`] and where to keep it with [`Storage`].
//!
//! [`Throttling`](crate::middlewares::inner::Throttling) uses [`MemoryStorage`] by default.
//! Enable `redis-storage` to share a limit across replicas with `RedisStorage`.

pub mod storage;
pub mod strategy;

#[cfg(feature = "redis-storage")]
pub use storage::Redis as RedisStorage;
pub use storage::{Memory as MemoryStorage, Storage};
pub use strategy::{IdPair, Strategy};

use std::time::Duration;

/// Information about a throttled request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThrottledInfo {
    /// How many times this key exceeded the rate in a row.
    pub exceeded_count: u64,
    /// How much time is left until the request would be allowed.
    pub time_left: Duration,
}
