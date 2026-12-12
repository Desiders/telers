//! Storage backends for [`Throttling`](crate::middlewares::inner::Throttling).

pub mod base;
pub mod memory;
#[cfg(feature = "redis-storage")]
pub mod redis;

#[cfg(feature = "redis-storage")]
pub use self::redis::Redis;
pub use base::{Error, Storage};
pub use memory::Memory;
