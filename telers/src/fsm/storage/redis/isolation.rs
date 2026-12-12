use super::{KeyBuilder, KeyBuilderImpl, Redis};
use crate::fsm::{storage::Error, EventIsolation, StorageKey};

use deadpool_redis::{Connection, Pool};
use getrandom::fill;
use redis::cmd;
use std::{io, time::Duration};
use tokio::{select, spawn, sync::oneshot, task::JoinHandle, time::sleep};
use tracing::{event, Level};

const LEASE: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_millis(50);

// A process that lost its lease must never touch a successor's lock.
const RENEW: &str = r"
    if redis.call('GET', KEYS[1]) == ARGV[1] then
        return redis.call('PEXPIRE', KEYS[1], ARGV[2])
    end
    return 0
";
const RELEASE: &str = r"
    if redis.call('GET', KEYS[1]) == ARGV[1] then
        return redis.call('DEL', KEYS[1])
    end
    return 0
";

/// Serialize updates across processes using the storage's Redis pool and key builder.
///
/// Create this with [`Redis::event_isolation`]. A running handler renews its lock
/// every 20 seconds. After 60 seconds without renewal, another worker can
/// acquire the lock. Losing the lock does not stop or roll back the handler.
#[derive(Clone)]
pub struct RedisEventIsolation<K = KeyBuilderImpl> {
    pool: Pool,
    key_builder: K,
}

impl<K: KeyBuilder + Clone> Redis<K> {
    /// Use the same Redis database and key settings for state and event isolation.
    #[must_use]
    pub fn event_isolation(&self) -> RedisEventIsolation<K> {
        RedisEventIsolation {
            pool: self.pool.clone(),
            key_builder: self.key_builder.clone(),
        }
    }
}

/// Dropping the guard signals the renewal task to release its lease.
pub struct RedisGuard {
    release: oneshot::Sender<()>,
    task: JoinHandle<Result<(), Error>>,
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
            .arg(LEASE.as_millis())
            .query_async::<Option<String>>(&mut connection)
            .await
            .map(|reply| reply.is_some())
            .map_err(|err| Error::new("Failed to acquire Redis event lock", err))
    }

    async fn update(&self, script: &str) -> Result<(), Error> {
        let mut connection = self.connection().await?;
        let owned: bool = cmd("EVAL")
            .arg(script)
            .arg(1)
            .arg(self.key.as_ref())
            .arg(self.token.as_slice())
            .arg(LEASE.as_millis())
            .query_async(&mut connection)
            .await
            .map_err(|err| Error::new("Failed to update Redis event lock", err))?;
        if !owned {
            return Err(Error::new(
                "Lost Redis event lock",
                io::Error::other("Lease expired or ownership changed"),
            ));
        }
        Ok(())
    }

    async fn maintain(self, mut release: oneshot::Receiver<()>) -> Result<(), Error> {
        loop {
            select! {
                _ = &mut release => return self.update(RELEASE).await,
                () = sleep(LEASE / 3) => {
                    // A transient connection failure can clear before the lease expires.
                    // Release still checks ownership even if every renewal failed.
                    if let Err(err) = self.update(RENEW).await {
                        event!(Level::WARN, error = %err, "Failed to renew Redis event lock");
                    }
                }
            }
        }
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
            sleep(RETRY).await;
        }

        let (release, receiver) = oneshot::channel();
        Ok(RedisGuard {
            release,
            task: spawn(lease.maintain(receiver)),
        })
    }

    async fn unlock(&self, guard: RedisGuard) -> Result<(), Error> {
        let _ = guard.release.send(());
        guard
            .task
            .await
            .map_err(|err| Error::new("Redis event lock task failed", err))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, process};
    use tokio::{
        task::yield_now,
        time::{advance, pause, resume, timeout},
    };

    fn test_storage() -> Redis {
        let builder = KeyBuilderImpl::new("isolation-test", "/", false, false);
        Redis::new_with_key_builder(env::var("REDIS_URL").unwrap(), builder).unwrap()
    }

    #[tokio::test]
    #[ignore = "requires a Redis server at REDIS_URL"]
    async fn a_running_handler_renews_its_lock() {
        let storage = test_storage();
        let isolation = storage.event_isolation();
        let key = StorageKey::new(1, process::id().into(), 9, None, None);
        let guard = isolation.lock(&key).await.unwrap();
        let mut conn = storage.get_connection().await.unwrap();
        let lock_key = storage.key_builder.lock_key(&key);
        cmd("EXPIRE")
            .arg(lock_key.as_ref())
            .arg(10)
            .query_async::<()>(&mut conn)
            .await
            .unwrap();

        // Only advance the worker clock. Redis should still see a live lease.
        pause();
        advance(LEASE / 3 + Duration::from_secs(1)).await;
        resume();
        timeout(Duration::from_secs(2), async {
            loop {
                let ttl: i64 = cmd("TTL")
                    .arg(lock_key.as_ref())
                    .query_async(&mut conn)
                    .await
                    .unwrap();
                if ttl > 10 {
                    break;
                }
                yield_now().await;
            }
        })
        .await
        .unwrap();
        isolation.unlock(guard).await.unwrap();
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
    async fn an_expired_owner_cannot_renew_or_delete_another_lease() {
        let storage = test_storage();
        let key = StorageKey::new(1, process::id().into(), 8, None, None);
        let first = Lease {
            pool: storage.pool.clone(),
            key: storage.key_builder.lock_key(&key),
            token: [1; 16],
        };
        let second = Lease {
            pool: first.pool.clone(),
            key: first.key.clone(),
            token: [2; 16],
        };
        assert!(first.acquire().await.unwrap());
        first.update(RENEW).await.unwrap();
        first.update(RELEASE).await.unwrap();
        assert!(second.acquire().await.unwrap());
        assert!(first.update(RENEW).await.is_err());
        assert!(first.update(RELEASE).await.is_err());
        second.update(RELEASE).await.unwrap();
    }
}
