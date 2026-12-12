use super::{Error, EventIsolation, Storage, StorageKey};

use crate::serialization::{DeserializeOwned, Serialize};
use std::{
    collections::{hash_map::Entry, HashMap},
    sync::{Arc, Mutex as StdMutex, PoisonError, Weak},
};
use tokio::sync::{Mutex, OwnedMutexGuard};
use tracing::{event, instrument, Level, Span};

type Locks = HashMap<Arc<StorageKey>, Weak<Mutex<LockEntry>>>;

/// Serializes updates per conversation within one process.
/// Share a single instance or its clones across routers.
#[derive(Debug, Clone, Default)]
pub struct MemoryEventIsolation {
    locks: Arc<StdMutex<Locks>>,
}

impl MemoryEventIsolation {
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

// Both the current holder and queued waiters own the mutex. Dropping the
// last one removes its entry, including when a waiting future is cancelled.
#[derive(Debug)]
struct LockEntry {
    key: Arc<StorageKey>,
    isolation: MemoryEventIsolation,
}

impl Drop for LockEntry {
    fn drop(&mut self) {
        let mut locks = self
            .isolation
            .locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // A new mutex for this key may have replaced ours before we got here.
        if locks
            .get(&self.key)
            .is_some_and(|lock| lock.strong_count() == 0)
        {
            locks.remove(&self.key);
        }
    }
}

#[derive(Debug)]
#[must_use = "dropping the guard releases the in-memory lock"]
pub struct MemoryGuard {
    _guard: OwnedMutexGuard<LockEntry>,
}

impl EventIsolation for MemoryEventIsolation {
    type Error = Error;
    type Guard = MemoryGuard;

    fn same_lock(&self, key: &StorageKey, other: &Self, other_key: &StorageKey) -> bool {
        Arc::ptr_eq(&self.locks, &other.locks) && key == other_key
    }

    async fn lock(&self, key: &StorageKey) -> Result<Self::Guard, Self::Error> {
        let lock = {
            let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
            locks.get(key).and_then(Weak::upgrade).unwrap_or_else(|| {
                let key = Arc::new(key.clone());
                let lock = Arc::new(Mutex::new(LockEntry {
                    key: key.clone(),
                    isolation: self.clone(),
                }));
                locks.insert(key, Arc::downgrade(&lock));
                lock
            })
        };
        Ok(MemoryGuard {
            _guard: lock.lock_owned().await,
        })
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Record {
    states: Vec<Box<str>>,
    data: HashMap<Box<str>, Box<str>>,
}

/// This is a simple thread-safe in-memory storage implementation used for testing purposes usually
/// # Warning
/// This storage isn't recommended for production use, because it doesn't persist data between restarts. \
/// It's recommended to use a database instead and other storage implementations, like Redis
#[derive(Debug, Default, Clone)]
pub struct Memory {
    storage: Arc<Mutex<HashMap<StorageKey, Record>>>,
}

impl PartialEq for Memory {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.storage, &other.storage)
    }
}

impl Memory {
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Storage for Memory {
    type Error = Error;

    /// Set state for specified key
    /// # Arguments
    /// * `key` - Specified key to set state
    /// * `state` - State for specified key
    async fn set_state<S>(&self, key: &StorageKey, state: S) -> Result<(), Self::Error>
    where
        S: AsRef<str> + Send,
    {
        match self.storage.lock().await.entry(key.clone()) {
            Entry::Occupied(mut entry) => {
                entry
                    .get_mut()
                    .states
                    .push(state.as_ref().to_owned().into_boxed_str());
            }
            Entry::Vacant(entry) => {
                entry.insert(Record {
                    states: vec![state.as_ref().to_owned().into_boxed_str()],
                    data: HashMap::default(),
                });
            }
        }
        Ok(())
    }

    /// Set previous state as current state
    /// # Arguments
    /// * `key` - Specified key to set previous state
    /// # Notes
    /// States stack is used to store states history,
    /// when user set new state, then current state will be push to the states stack,
    /// so you can use this method to back to the previous state
    async fn set_previous_state(&self, key: &StorageKey) -> Result<(), Self::Error> {
        match self.storage.lock().await.entry(key.clone()) {
            Entry::Occupied(mut entry) => {
                entry.get_mut().states.pop();
            }
            Entry::Vacant(_) => {}
        }
        Ok(())
    }

    /// Get state for specified key
    /// # Arguments
    /// * `key` - Specified key to get state
    /// # Returns
    /// State for specified key, if state is no exists, then `None` will be return
    async fn get_state(&self, key: &StorageKey) -> Result<Option<Box<str>>, Self::Error> {
        Ok(self
            .storage
            .lock()
            .await
            .get(key)
            .and_then(|record| record.states.last().map(|state| state.as_ref().into())))
    }

    /// Get states stack for specified key
    /// # Arguments
    /// * `key` - Specified key to get states stack
    /// # Notes
    /// States stack is used to store states history,
    /// when user set new state, then current state will be push to the states stack,
    /// so you can use this method to get states history or back to the previous state
    /// # Returns
    /// States stack for specified key, if states stack is no exists, then empty slice will be return
    async fn get_states(&self, key: &StorageKey) -> Result<Box<[Box<str>]>, Self::Error> {
        Ok(self
            .storage
            .lock()
            .await
            .get(key)
            .map(|record| {
                record
                    .states
                    .iter()
                    .map(|state| state.as_ref().into())
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Remove states stack for specified key
    /// # Arguments
    /// * `key` - Specified key to remove states stack
    /// # Notes
    /// States stack is used to store states history,
    /// when user set new state, then current state will be push to the states stack,
    /// so you can use this method to clear states history
    async fn remove_states(&self, key: &StorageKey) -> Result<(), Self::Error> {
        match self.storage.lock().await.entry(key.clone()) {
            Entry::Occupied(mut entry) => {
                // We can't use `clear` method, because we don't need save allocated capacity
                entry.get_mut().states = vec![];
            }
            Entry::Vacant(_) => {}
        }
        Ok(())
    }

    /// Set data for specified key
    /// # Arguments
    /// * `key` - Specified key to set data
    /// * `data` - Data for specified key, if empty, then data will be clear
    #[instrument(skip(self, data))]
    async fn set_data<Key, Value>(
        &self,
        key: &StorageKey,
        data: HashMap<Key, Value>,
    ) -> Result<(), Self::Error>
    where
        Value: Serialize + Send,
        Key: AsRef<str> + Send,
    {
        let data_len = data.len();

        match self.storage.lock().await.entry(key.clone()) {
            Entry::Occupied(mut entry) => {
                if data_len == 0 {
                    // We don't use `clear` method, because we don't need save allocated capacity
                    entry.get_mut().data = HashMap::default();
                    return Ok(());
                }

                let mut new_data = HashMap::with_capacity(data_len);

                for (value_key, value) in data {
                    new_data.insert(
                        value_key.as_ref().to_owned().into_boxed_str(),
                        crate::serialization::to_string(&value)
                            .map_err(|err| {
                                event!(Level::ERROR, "Failed to serialize value");

                                Error::new(
                                    format!("Failed to serialize value. Storage key: `{key:?}`"),
                                    err,
                                )
                            })?
                            .into(),
                    );
                }

                entry.get_mut().data = new_data;
            }
            Entry::Vacant(entry) => {
                if data_len == 0 {
                    entry.insert(Record {
                        states: vec![],
                        data: HashMap::default(),
                    });
                    return Ok(());
                }

                let mut new_data = HashMap::with_capacity(data_len);

                for (value_key, value) in data {
                    new_data.insert(
                        value_key.as_ref().to_owned().into_boxed_str(),
                        crate::serialization::to_string(&value)
                            .map_err(|err| {
                                event!(Level::ERROR, "Failed to serialize value");

                                Error::new(
                                    format!("Failed to serialize value. Storage key: `{key:?}`"),
                                    err,
                                )
                            })?
                            .into(),
                    );
                }

                entry.insert(Record {
                    states: vec![],
                    data: new_data,
                });
            }
        }
        Ok(())
    }

    /// Set value to the data for specified key and value key
    /// # Arguments
    /// * `key` - Specified key to set data
    /// * `value_key` - Specified value key to set value to the data
    /// * `value` - Value for specified key and value key
    #[instrument(skip(self, value_key, value), fields(value_key))]
    async fn set_value<Key, Value>(
        &self,
        key: &StorageKey,
        value_key: Key,
        value: Value,
    ) -> Result<(), Self::Error>
    where
        Value: Serialize + Send,
        Key: AsRef<str> + Send,
    {
        Span::current().record("value_key", value_key.as_ref());

        match self.storage.lock().await.entry(key.clone()) {
            Entry::Occupied(mut entry) => {
                entry.get_mut().data.insert(
                    value_key.as_ref().to_owned().into_boxed_str(),
                    crate::serialization::to_string(&value)
                        .map_err(|err| {
                            event!(Level::ERROR, "Failed to serialize value");

                            Error::new(
                                format!("Failed to serialize value. Storage key: `{key:?}`"),
                                err,
                            )
                        })?
                        .into(),
                );
            }
            Entry::Vacant(entry) => {
                entry.insert(Record {
                    states: vec![],
                    data: HashMap::from_iter(Some((
                        value_key.as_ref().to_owned().into_boxed_str(),
                        crate::serialization::to_string(&value)
                            .map_err(|err| {
                                event!(Level::ERROR, "Failed to serialize value");

                                Error::new(
                                    format!("Failed to serialize value. Storage key: `{key:?}`"),
                                    err,
                                )
                            })?
                            .into(),
                    ))),
                });
            }
        }
        Ok(())
    }

    /// Get data for specified key
    /// # Arguments
    /// * `key` - Specified key to get data
    /// # Returns
    /// Data for specified key, if data is no exists, then empty [`HashMap`] will be return
    #[instrument(skip(self))]
    async fn get_data<Value>(
        &self,
        key: &StorageKey,
    ) -> Result<HashMap<Box<str>, Value>, Self::Error>
    where
        Value: DeserializeOwned,
    {
        // Read-only path: borrow with `get` instead of `entry(key.clone())`, which would clone the
        // whole `StorageKey` (incl. its heap `business_connection_id`) and take the mutable entry
        // API for nothing.
        match self.storage.lock().await.get(key) {
            Some(record) => {
                let entry_data = &record.data;
                let mut data = HashMap::with_capacity(entry_data.len());

                for (value_key, value) in entry_data {
                    data.insert(
                        value_key.as_ref().into(),
                        crate::serialization::from_str(value).map_err(|err| {
                            event!(Level::ERROR, "Failed to deserialize value");

                            Error::new(
                                format!("Failed to deserialize value. Storage key: `{key:?}`"),
                                err,
                            )
                        })?,
                    );
                }

                Ok(data)
            }
            None => Ok(HashMap::default()),
        }
    }

    /// Get value from the data for specified key and value key
    /// # Arguments
    /// * `key` - Specified key to get data
    /// * `value_key` - Specified value key to get value from the data
    /// # Returns
    /// Value for specified key and value key, if value is no exists, then `None` will be return
    #[instrument(skip(self, value_key), fields(value_key))]
    async fn get_value<Key, Value>(
        &self,
        key: &StorageKey,
        value_key: Key,
    ) -> Result<Option<Value>, Self::Error>
    where
        Value: DeserializeOwned,
        Key: AsRef<str> + Send,
    {
        Span::current().record("value_key", value_key.as_ref());

        match self.storage.lock().await.get(key) {
            Some(record) => record
                .data
                .get(value_key.as_ref())
                .map_or(Ok(None), |value| {
                    Ok(Some(crate::serialization::from_str(value).map_err(
                        |err| {
                            event!(Level::ERROR, "Failed to deserialize value");

                            Error::new(
                                format!("Failed to deserialize value. Storage key: `{key:?}`"),
                                err,
                            )
                        },
                    )?))
                }),
            None => Ok(None),
        }
    }

    /// Remove data for specified key
    /// # Arguments
    /// * `key` - Specified key to remove data
    async fn remove_data(&self, key: &StorageKey) -> Result<(), Self::Error> {
        match self.storage.lock().await.entry(key.clone()) {
            Entry::Occupied(mut entry) => {
                // We can't use `clear` method, because we don't need save allocated capacity
                entry.get_mut().data = HashMap::default();
            }
            Entry::Vacant(_) => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serialization::{Deserialize, Serialize};
    #[cfg(not(feature = "deser"))]
    use serde_with::skip_serializing_none;

    use tokio_test::{assert_pending, assert_ready, task::spawn};

    #[tokio::test]
    async fn locks_are_shared_by_clones_and_removed_after_the_last_waiter() {
        let isolation = MemoryEventIsolation::new();
        let other = isolation.clone();
        let key = StorageKey::new(1, 2, 3, None, None);
        assert!(isolation.same_lock(&key, &other, &key));
        assert!(!isolation.same_lock(&key, &MemoryEventIsolation::new(), &key));
        let holder = isolation.lock(&key).await.unwrap();
        let mut waiter = spawn(other.lock(&key));
        assert_pending!(waiter.poll());

        let different = key.clone().destiny("another");
        let mut independent = spawn(other.lock(&different));
        let independent = assert_ready!(independent.poll()).unwrap();
        drop(independent);
        drop(holder);

        // A new arrival must queue behind the woken waiter.
        let mut late = spawn(isolation.lock(&key));
        assert_pending!(late.poll());
        drop(waiter);
        drop(assert_ready!(late.poll()).unwrap());
        assert!(isolation.locks.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_state() {
        let storage = Memory::default();

        let key1 = StorageKey::new(0, 1, 2, None, None);
        let key2 = StorageKey::new(2, 1, 0, None, None);

        assert_eq!(storage.get_state(&key1).await.unwrap(), None);
        assert_eq!(storage.get_state(&key2).await.unwrap(), None);

        storage.set_state(&key1, "state1").await.unwrap();
        storage.set_state(&key2, "state2").await.unwrap();

        assert_eq!(
            storage.get_state(&key1).await.unwrap(),
            Some("state1".into())
        );
        assert_eq!(
            storage.get_state(&key2).await.unwrap(),
            Some("state2".into())
        );

        storage.set_previous_state(&key1).await.unwrap();

        assert_eq!(storage.get_state(&key1).await.unwrap(), None);
        assert_eq!(
            storage.get_state(&key2).await.unwrap(),
            Some("state2".into())
        );

        storage.set_previous_state(&key2).await.unwrap();

        assert_eq!(storage.get_state(&key1).await.unwrap(), None);
        assert_eq!(storage.get_state(&key2).await.unwrap(), None);

        storage.set_state(&key1, "state1").await.unwrap();
        storage.set_state(&key1, "state2").await.unwrap();

        assert_eq!(
            storage.get_states(&key1).await.unwrap(),
            ["state1".into(), "state2".into()].into()
        );

        storage.remove_states(&key1).await.unwrap();

        assert_eq!(storage.get_state(&key1).await.unwrap(), None);
        assert_eq!(storage.get_states(&key1).await.unwrap(), [].into());
    }

    #[tokio::test]
    async fn test_data() {
        let storage = Memory::default();

        let key1 = StorageKey::new(0, 1, 2, None, None);
        let key2 = StorageKey::new(2, 1, 0, None, None);

        assert_eq!(
            storage.get_data::<Box<str>>(&key1).await.unwrap(),
            HashMap::default()
        );
        assert_eq!(
            storage.get_data::<Box<str>>(&key2).await.unwrap(),
            HashMap::default()
        );

        let mut data1 = HashMap::new();
        data1.insert("key1", "value1");
        data1.insert("key2", "value2");

        let mut data2 = HashMap::new();
        data2.insert("key3", "value3");
        data2.insert("key4", "value4");

        storage.set_data(&key1, data1).await.unwrap();
        storage.set_data(&key2, data2).await.unwrap();

        let get_data1 = storage.get_data::<Box<str>>(&key1).await.unwrap();
        let get_data2 = storage.get_data::<Box<str>>(&key2).await.unwrap();

        assert_eq!(get_data1.len(), 2);
        assert_eq!(get_data2.len(), 2);

        assert_eq!(get_data1.get("key1").unwrap().as_ref(), "value1");
        assert_eq!(get_data1.get("key2").unwrap().as_ref(), "value2");
        assert_eq!(get_data2.get("key3").unwrap().as_ref(), "value3");
        assert_eq!(get_data2.get("key4").unwrap().as_ref(), "value4");
        assert_eq!(
            storage
                .get_value::<_, Box<str>>(&key1, "key1")
                .await
                .unwrap()
                .as_deref(),
            Some("value1")
        );
        assert_eq!(
            storage
                .get_value::<_, Box<str>>(&key1, "key2")
                .await
                .unwrap()
                .as_deref(),
            Some("value2")
        );
        assert_eq!(
            storage
                .get_value::<_, Box<str>>(&key2, "key3")
                .await
                .unwrap()
                .as_deref(),
            Some("value3")
        );
        assert_eq!(
            storage
                .get_value::<_, Box<str>>(&key2, "key4")
                .await
                .unwrap()
                .as_deref(),
            Some("value4")
        );

        storage.set_value(&key1, "key1", "value11").await.unwrap();
        storage.set_value(&key1, "key5", "value5").await.unwrap();

        assert_eq!(
            storage
                .get_value::<_, Box<str>>(&key1, "key1")
                .await
                .unwrap()
                .as_deref(),
            Some("value11")
        );
        assert_eq!(
            storage
                .get_value::<_, Box<str>>(&key1, "key5")
                .await
                .unwrap()
                .as_deref(),
            Some("value5")
        );

        storage.remove_data(&key1).await.unwrap();

        assert_eq!(storage.get_data::<Box<str>>(&key1).await.unwrap().len(), 0);
        assert_eq!(storage.get_data::<Box<str>>(&key2).await.unwrap().len(), 2);

        assert_eq!(
            storage
                .get_value::<_, Box<str>>(&key1, "key1")
                .await
                .unwrap(),
            None
        );

        storage.remove_data(&key2).await.unwrap();

        assert_eq!(storage.get_data::<Box<str>>(&key1).await.unwrap().len(), 0);
        assert_eq!(storage.get_data::<Box<str>>(&key2).await.unwrap().len(), 0);

        storage.set_value(&key1, "key1", "value1").await.unwrap();

        assert_eq!(
            storage
                .get_value::<_, Box<str>>(&key1, "key1")
                .await
                .unwrap()
                .as_deref(),
            Some("value1")
        );
    }

    /// Test for issue #27
    /// https://github.com/Desiders/telers/issues/27
    #[tokio::test]
    async fn test_data_issue_27() {
        #[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
        struct AOption {
            a: Option<String>,
        }

        #[cfg_attr(not(feature = "deser"), skip_serializing_none)]
        #[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
        #[cfg_attr(feature = "deser", deser(skip_serializing_optionals))]
        struct AOptionSkip {
            a: Option<String>,
        }

        let storage = Memory::default();

        let key1 = StorageKey::new(0, 1, 2, None, None);
        let key2 = StorageKey::new(2, 1, 0, None, None);
        let key3 = StorageKey::new(2, 2, 1, None, None);
        let key4 = StorageKey::new(1, 0, 0, None, None);

        let value1 = AOption {
            a: Some("a".to_owned()),
        };
        let value2 = AOption {
            a: None,
        };
        let value3 = AOptionSkip {
            a: Some("a".to_owned()),
        };
        let value4 = AOptionSkip {
            a: None,
        };

        storage
            .set_value(&key1, "key1", value1.clone())
            .await
            .unwrap();
        storage
            .set_value(&key2, "key2", value2.clone())
            .await
            .unwrap();
        storage
            .set_value(&key3, "key3", value3.clone())
            .await
            .unwrap();
        storage
            .set_value(&key4, "key4", value4.clone())
            .await
            .unwrap();

        assert_eq!(
            storage
                .get_value::<_, AOption>(&key1, "key1")
                .await
                .unwrap(),
            Some(value1)
        );
        assert_eq!(
            storage
                .get_value::<_, AOption>(&key2, "key2")
                .await
                .unwrap(),
            Some(value2)
        );
        assert_eq!(
            storage
                .get_value::<_, AOptionSkip>(&key3, "key3")
                .await
                .unwrap(),
            Some(value3)
        );
        assert_eq!(
            storage
                .get_value::<_, AOptionSkip>(&key4, "key4")
                .await
                .unwrap(),
            Some(value4)
        );
    }
}
