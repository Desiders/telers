use super::{KeyBuilder, KeyBuilderImpl, Redis};
use crate::fsm::{storage::Error, EventIsolation, StorageKey};

use deadpool_redis::{Connection, Pool};
use getrandom::fill;
use redis::cmd;
use std::{io, time::Duration};
use tokio::{runtime::Handle, time::sleep};
use tracing::{event, Level};

const LOCK_TTL: Duration = Duration::from_secs(60);
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

const RELEASE: &str = r"
    if redis.call('GET', KEYS[1]) == ARGV[1] then
        return redis.call('DEL', KEYS[1])
    end
    return 0
";

/// Redis locks expire after 60 seconds, even if the handler is still running.
#[derive(Clone)]
pub struct RedisEventIsolation<K = KeyBuilderImpl> {
    pool: Pool,
    key_builder: K,
}

impl<K: KeyBuilder + Clone> Redis<K> {
    /// Isolate events using this storage's pool and key builder.
    #[inline]
    #[must_use]
    pub fn event_isolation(&self) -> RedisEventIsolation<K> {
        RedisEventIsolation {
            pool: self.pool.clone(),
            key_builder: self.key_builder.clone(),
        }
    }
}

#[must_use = "dropping the guard releases the Redis lock"]
pub struct RedisGuard {
    lease: Option<Lease>,
    handle: Handle,
}

impl Drop for RedisGuard {
    fn drop(&mut self) {
        // Cancellation can skip unlock or interrupt it while Redis is responding.
        if let Some(lease) = self.lease.take() {
            self.handle.spawn(async move {
                if let Err(err) = lease.release().await {
                    event!(Level::WARN, error = %err, "Failed to release Redis event lock");
                }
            });
        }
    }
}

struct Lease {
    pool: Pool,
    key: Box<str>,
    token: [u8; 16],
}

impl Lease {
    async fn connection(&self) -> Result<Connection, Error> {
        self.pool
            .get()
            .await
            .map_err(|err| Error::new("Failed to get Redis connection for event isolation", err))
    }

    async fn acquire(&self) -> Result<bool, Error> {
        let mut connection = self.connection().await?;
        cmd("SET")
            .arg(self.key.as_ref())
            .arg(self.token.as_slice())
            .arg("NX")
            .arg("PX")
            .arg(LOCK_TTL.as_millis())
            .query_async(&mut connection)
            .await
            .map_err(|err| Error::new("Failed to acquire Redis event lock", err))
    }

    async fn release(&self) -> Result<(), Error> {
        let mut connection = self.connection().await?;
        let released: bool = cmd("EVAL")
            .arg(RELEASE)
            .arg(1)
            .arg(self.key.as_ref())
            .arg(self.token.as_slice())
            .query_async(&mut connection)
            .await
            .map_err(|err| Error::new("Failed to release Redis event lock", err))?;
        if !released {
            return Err(Error::new(
                "Lost Redis event lock",
                io::Error::other("Lease expired or ownership changed"),
            ));
        }
        Ok(())
    }
}

impl<K: KeyBuilder + Clone> EventIsolation for RedisEventIsolation<K> {
    type Guard = RedisGuard;

    fn same_lock(&self, key: &StorageKey, other: &Self, other_key: &StorageKey) -> bool {
        self.key_builder.lock_key(key) == other.key_builder.lock_key(other_key)
    }

    async fn lock(&self, key: &StorageKey) -> Result<RedisGuard, Error> {
        let mut token = [0; 16];
        fill(&mut token).map_err(|err| Error::new("Failed to create Redis lock token", err))?;
        let lease = Lease {
            pool: self.pool.clone(),
            key: self.key_builder.lock_key(key),
            token,
        };
        while !lease.acquire().await? {
            sleep(RETRY_INTERVAL).await;
        }

        Ok(RedisGuard {
            lease: Some(lease),
            handle: Handle::current(),
        })
    }

    async fn unlock(&self, mut guard: RedisGuard) -> Result<(), Error> {
        let Some(lease) = &guard.lease else {
            return Ok(());
        };
        let result = lease.release().await;
        guard.lease = None;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{EventIsolation, KeyBuilder, KeyBuilderImpl, Redis, StorageKey};
    use redis::cmd;
    use std::{env, process, time::Duration};
    use tokio::time::timeout;

    fn test_storage() -> Redis {
        let builder = KeyBuilderImpl::new("isolation-test", "/", false, false);
        Redis::new_with_key_builder(env::var("REDIS_URL").unwrap(), builder).unwrap()
    }

    #[tokio::test]
    #[ignore = "requires a Redis server at REDIS_URL"]
    async fn independent_pools_contend_for_the_storage_key() {
        let storage = test_storage();
        let other = test_storage().event_isolation();
        let isolation = storage.event_isolation();
        let key = StorageKey::new(1, process::id().into(), 7, Some(3), Some("biz".into()));
        let mut alias = key.clone().destiny("other");
        alias.bot_id = 99;
        assert!(isolation.same_lock(&key, &other, &alias));
        let guard = isolation.lock(&key).await.unwrap();
        let mut conn = storage.get_connection().await.unwrap();
        let lock_key = storage.key_builder.lock_key(&key);
        let ttl: i64 = cmd("PTTL")
            .arg(lock_key.as_ref())
            .query_async(&mut conn)
            .await
            .unwrap();
        assert!(ttl > 0 && ttl <= 60_000);

        // A waiter may be cancelled without releasing the current owner's lock.
        assert!(timeout(Duration::from_millis(100), other.lock(&alias))
            .await
            .is_err());
        let mut another = key.clone();
        another.message_thread_id = Some(4);
        let independent = timeout(Duration::from_secs(2), other.lock(&another))
            .await
            .unwrap()
            .unwrap();
        other.unlock(independent).await.unwrap();

        isolation.unlock(guard).await.unwrap();
        let next = timeout(Duration::from_secs(2), other.lock(&alias))
            .await
            .unwrap()
            .unwrap();
        drop(next);
        let after_cancel = timeout(Duration::from_secs(2), isolation.lock(&key))
            .await
            .unwrap()
            .unwrap();
        isolation.unlock(after_cancel).await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a Redis server at REDIS_URL"]
    async fn an_expired_owner_cannot_release_a_new_lock() {
        let storage = test_storage();
        let isolation = storage.event_isolation();
        let key = StorageKey::new(1, process::id().into(), 8, None, None);
        let first = isolation.lock(&key).await.unwrap();

        let mut connection = storage.get_connection().await.unwrap();
        cmd("EXPIRE")
            .arg(storage.key_builder.lock_key(&key).as_ref())
            .arg(0)
            .query_async::<()>(&mut connection)
            .await
            .unwrap();

        let second = isolation.lock(&key).await.unwrap();
        assert!(isolation.unlock(first).await.is_err());
        isolation.unlock(second).await.unwrap();
    }
}
