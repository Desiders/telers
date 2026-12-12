pub use crate::errors::StorageError as Error;

use crate::throttling::{IdPair, ThrottledInfo};

use std::{future::Future, time::Duration};

/// Throttling state shared by clones of the middleware.
pub trait Storage: Clone {
    type Error: Into<anyhow::Error>;

    /// Atomically allow the first request for a bot and peer, returning `None`.
    /// Return [`ThrottledInfo`] for later requests without extending the interval.
    /// A zero interval disables throttling.
    ///
    /// # Errors
    /// A storage error stops the handler and is reported as a middleware error.
    fn check(
        &self,
        bot_id: i64,
        key: IdPair,
        rate: Duration,
    ) -> impl Future<Output = Result<Option<ThrottledInfo>, Self::Error>> + Send;
}
