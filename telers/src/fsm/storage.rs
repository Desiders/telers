//! Choose where to keep [conversation state and data](crate::fsm).
//!
//! | Storage | Cargo feature | Lifetime |
//! | --- | --- | --- |
//! | `telers::fsm::MemoryStorage` | `memory-storage` | Shared by clones in one process. Lost on restart. |
//! | `telers::fsm::RedisStorage` | `redis-storage` | Shared via Redis. Retention depends on your Redis configuration. |
//!
//! Enable `storages` for both. Construct the storage once and pass it to
//! [`outer::FSMContext::new`](crate::middlewares::outer::FSMContext::new).
//! Use a custom [`Storage`] implementation for another backend.
//!
//! Conversation data is temporary. Save anything you want to keep before
//! calling [`finish`](crate::fsm::Context::finish).

pub mod base;
#[cfg(feature = "memory-storage")]
pub mod memory;
#[cfg(feature = "redis-storage")]
pub mod redis;

#[cfg(feature = "redis-storage")]
pub use self::redis::{KeyBuilderImpl, Redis, RedisEventIsolation};
#[allow(clippy::module_name_repetitions)]
pub use base::{DisabledEventIsolation, Error, EventIsolation, Storage, StorageKey};
#[cfg(feature = "memory-storage")]
pub use memory::{Memory, MemoryEventIsolation};
