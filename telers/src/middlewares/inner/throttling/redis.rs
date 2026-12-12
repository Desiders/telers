use super::{IdPair, Storage, ThrottledInfo};
use crate::utils::create_redis_pool;

use anyhow::Context as _;
use deadpool_redis::{Connection, Pool, PoolError};
use redis::{IntoConnectionInfo, RedisError};
use std::{sync::Arc, time::Duration};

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
/// use telers::{
///     middlewares::inner::{throttling::RedisStorage, Throttling},
///     Router,
/// };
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
pub struct RedisStorage {
    pool: Pool,
    prefix: Arc<str>,
}

impl RedisStorage {
    /// # Errors
    /// Returns an error if the Redis connection information is invalid.
    pub fn new<T>(connection_info: T) -> Result<Self, RedisError>
    where
        T: IntoConnectionInfo,
    {
        Ok(Self {
            pool: create_redis_pool(connection_info.into_connection_info()?)?,
            prefix: "throttling".into(),
        })
    }

    /// Use different prefixes for independent limits. Defaults to `throttling`.
    #[inline]
    #[must_use]
    pub fn with_prefix(mut self, prefix: impl Into<Arc<str>>) -> Self {
        self.prefix = prefix.into();
        self
    }

    fn key(&self, bot_id: i64, peer: &IdPair) -> String {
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

impl Storage for RedisStorage {
    type Error = anyhow::Error;

    async fn check(
        &self,
        bot_id: i64,
        key: IdPair,
        rate: Duration,
    ) -> Result<Option<ThrottledInfo>, Self::Error> {
        if rate.is_zero() {
            return Ok(None);
        }

        let key = self.key(bot_id, &key);
        let mut connection = self
            .get_connection()
            .await
            .context("Failed to get redis connection for throttling")?;
        let (exceeded_count, time_left) = redis::cmd("EVAL")
            .arg(CHECK)
            .arg(1)
            .arg(&key)
            .arg(rate.as_nanos().div_ceil(1_000_000))
            .query_async::<(u64, u64)>(&mut connection)
            .await
            .context("Failed to check throttling limit")?;

        Ok((exceeded_count > 0).then_some(ThrottledInfo {
            exceeded_count,
            time_left: Duration::from_millis(time_left),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::middlewares::inner::Strategy;

    #[test]
    fn thread_and_business_ids_do_not_share_a_key() {
        let storage = RedisStorage::new("redis://127.0.0.1/").unwrap();
        let strategy = Strategy::UserInThreadAndConnection;
        let thread = strategy.apply(10, 20, Some(3), None);
        let connection = strategy.apply(10, 20, None, Some("3".into()));

        assert_ne!(storage.key(1, &thread), storage.key(1, &connection));
        assert_ne!(storage.key(1, &thread), storage.key(2, &thread));
    }
}
