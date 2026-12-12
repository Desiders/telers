use super::{Database, KeyBuilder, Redis};
use crate::fsm::{storage::Error, EventIsolation, StorageKey};

use deadpool_redis::{Connection, Pool, PoolError};
use getrandom::fill;
use std::{io, sync::Arc, time::Duration};
use tokio::{runtime::Handle, time::sleep};
use tracing::{event, instrument, Level};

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
pub struct RedisEventIsolation {
    pool: Pool,
    database: Arc<Database>,
    key_builder: Arc<dyn KeyBuilder>,
}

impl<K: KeyBuilder + Clone + 'static> Redis<K> {
    /// Isolate events using this storage's pool and key builder.
    #[inline]
    #[must_use]
    pub fn event_isolation(&self) -> RedisEventIsolation {
        RedisEventIsolation {
            pool: self.pool.clone(),
            database: self.database.clone(),
            key_builder: Arc::new(self.key_builder.clone()),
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
                let _ = lease.release().await;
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
    async fn get_connection(&self) -> Result<Connection, PoolError> {
        self.pool.get().await
    }

    #[instrument(skip_all, fields(key = self.key.as_ref()))]
    async fn acquire(&self) -> Result<bool, Error> {
        let key = self.key.as_ref();
        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        redis::cmd("SET")
            .arg(key)
            .arg(self.token.as_slice())
            .arg("NX")
            .arg("PX")
            .arg(LOCK_TTL.as_millis())
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to acquire event lock");

                Error::new(
                    format!("Failed to acquire event lock. Storage key: {key}"),
                    err,
                )
            })
    }

    #[instrument(skip_all, fields(key = self.key.as_ref()))]
    async fn release(&self) -> Result<(), Error> {
        let key = self.key.as_ref();
        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        let released: bool = redis::cmd("EVAL")
            .arg(RELEASE)
            .arg(1)
            .arg(key)
            .arg(self.token.as_slice())
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to release event lock");

                Error::new(
                    format!("Failed to release event lock. Storage key: {key}"),
                    err,
                )
            })?;

        if !released {
            let err = io::Error::other("Lease expired or ownership changed");
            event!(Level::ERROR, error = %err, "Lost event lock");

            return Err(Error::new(
                format!("Lost event lock. Storage key: {key}"),
                err,
            ));
        }
        Ok(())
    }
}

impl EventIsolation for RedisEventIsolation {
    type Error = Error;
    type Guard = RedisGuard;

    fn same_lock(&self, key: &StorageKey, other: &Self, other_key: &StorageKey) -> bool {
        self.database == other.database
            && self.key_builder.lock_key(key) == other.key_builder.lock_key(other_key)
    }

    async fn lock(&self, key: &StorageKey) -> Result<Self::Guard, Self::Error> {
        let key = self.key_builder.lock_key(key);
        let mut token = [0; 16];
        fill(&mut token).map_err(|err| {
            event!(Level::ERROR, error = %err, key = %key, "Failed to create lock token");

            Error::new(
                format!("Failed to create lock token. Storage key: {key}"),
                err,
            )
        })?;

        let lease = Lease {
            pool: self.pool.clone(),
            key,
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

    async fn unlock(&self, mut guard: Self::Guard) -> Result<(), Self::Error> {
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
    use super::{EventIsolation, KeyBuilder, Lease, Redis, StorageKey};
    use crate::fsm::storage::redis::KeyBuilderImpl;

    use std::{env, process, time::Duration};
    use tokio::time::timeout;

    fn test_storage() -> Redis {
        let builder = KeyBuilderImpl::new("isolation-test", "/", false, false);
        Redis::new_with_key_builder(env::var("REDIS_URL").unwrap(), builder).unwrap()
    }

    #[tokio::test]
    async fn connection_errors_include_the_lock_key() {
        let storage = Redis::new("redis://127.0.0.1/").unwrap();
        storage.pool.close();
        let lease = Lease {
            pool: storage.pool,
            key: "fsm:1:lock".into(),
            token: [0; 16],
        };
        let expected = "Storage error: Failed to get redis connection. Storage key: fsm:1:lock";

        assert_eq!(lease.acquire().await.unwrap_err().to_string(), expected);
        assert_eq!(lease.release().await.unwrap_err().to_string(), expected);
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
        let mut connection = storage.get_connection().await.unwrap();
        let lock_key = storage.key_builder.lock_key(&key);
        let ttl: i64 = redis::cmd("PTTL")
            .arg(lock_key.as_ref())
            .query_async(&mut connection)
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
        redis::cmd("EXPIRE")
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
