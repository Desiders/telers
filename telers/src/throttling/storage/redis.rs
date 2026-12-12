use super::{Error, Storage};
use crate::{
    throttling::{IdPair, ThrottledInfo},
    utils::create_redis_pool,
};

use deadpool_redis::{Connection, Pool, PoolError};
use redis::{IntoConnectionInfo, RedisError};
use std::{sync::Arc, time::Duration};
use tracing::{event, instrument, Level, Span};

const DEFAULT_PREFIX: &str = "throttling";

const CHECK: &str = r"
    if redis.call('SET', KEYS[1], 0, 'NX', 'PX', ARGV[1]) then
        return {0, 0}
    end
    return {redis.call('INCR', KEYS[1]), redis.call('PTTL', KEYS[1])}
";

/// Share a limit across replicas using the same Redis database and key prefix.
/// Intervals round up to whole milliseconds.
///
/// ```no_run
/// use std::time::Duration;
/// use telers::{middlewares::inner::Throttling, throttling::RedisStorage, Router};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let storage = RedisStorage::new("redis://127.0.0.1/")?.with_prefix("messages");
/// let router: Router = Router::new("main").on_message(|observer| {
///     observer.register_inner_middleware(Throttling::new(Duration::from_secs(5)).storage(storage))
/// });
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Redis {
    pool: Pool,
    prefix: Arc<str>,
}

impl Redis {
    /// # Errors
    /// Returns an error if the Redis connection information is invalid.
    pub fn new<T>(connection_info: T) -> Result<Self, RedisError>
    where
        T: IntoConnectionInfo,
    {
        let connection_info = connection_info.into_connection_info()?;
        let pool = create_redis_pool(connection_info)?;

        Ok(Self {
            pool,
            prefix: DEFAULT_PREFIX.into(),
        })
    }

    /// Use different prefixes for independent limits. Defaults to `throttling`.
    #[inline]
    #[must_use]
    pub fn with_prefix(self, prefix: impl Into<Arc<str>>) -> Self {
        Self {
            prefix: prefix.into(),
            ..self
        }
    }

    #[must_use]
    fn build_key(&self, bot_id: i64, peer: &IdPair) -> String {
        let mut key = format!("{}:{bot_id}:{}:{}", self.prefix, peer.chat_id, peer.user_id);
        if let Some(thread) = peer.message_thread_id {
            key.push_str(":t");
            key.push_str(&thread.to_string());
        }
        if let Some(connection) = &peer.business_connection_id {
            key.push_str(":b");
            key.push_str(connection);
        }
        key
    }

    async fn get_connection(&self) -> Result<Connection, PoolError> {
        self.pool.get().await
    }
}

impl Storage for Redis {
    type Error = Error;

    #[instrument(skip_all, fields(key))]
    async fn check(
        &self,
        bot_id: i64,
        key: IdPair,
        rate: Duration,
    ) -> Result<Option<ThrottledInfo>, Self::Error> {
        if rate.is_zero() {
            return Ok(None);
        }

        let key = self.build_key(bot_id, &key);
        Span::current().record("key", &key);

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        let (exceeded_count, time_left) = redis::cmd("EVAL")
            .arg(CHECK)
            .arg(1)
            .arg(&key)
            .arg(rate.as_nanos().div_ceil(1_000_000))
            .query_async::<(u64, u64)>(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to check throttling limit");

                Error::new(
                    format!("Failed to check throttling limit. Storage key: {key}"),
                    err,
                )
            })?;

        Ok((exceeded_count > 0).then_some(ThrottledInfo {
            exceeded_count,
            time_left: Duration::from_millis(time_left),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Redis, Storage};
    use crate::throttling::Strategy;

    use std::time::Duration;

    #[test]
    fn thread_and_business_ids_do_not_share_a_key() {
        let storage = Redis::new("redis://127.0.0.1/").unwrap();
        let strategy = Strategy::UserInThreadAndConnection;
        let thread = strategy.apply(10, 20, Some(3), None);
        let connection = strategy.apply(10, 20, None, Some("3".into()));

        assert_ne!(
            storage.build_key(1, &thread),
            storage.build_key(1, &connection)
        );
        assert_ne!(storage.build_key(1, &thread), storage.build_key(2, &thread));
    }

    #[tokio::test]
    async fn connection_errors_include_the_storage_key() {
        let storage = Redis::new("redis://127.0.0.1/").unwrap();
        storage.pool.close();
        let key = Strategy::UserInChat.apply(10, 20, None, None);
        let err = storage
            .check(1, key, Duration::from_secs(5))
            .await
            .unwrap_err();

        assert_eq!(
            err.to_string(),
            "Storage error: Failed to get redis connection. Storage key: throttling:1:10:20"
        );
    }
}
