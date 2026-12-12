mod isolation;

pub use isolation::{RedisEventIsolation, RedisGuard};

use super::{Error, Storage, StorageKey};

use crate::serialization::{self, DeserializeOwned, Serialize, Value as JsonValue};
use deadpool_redis::{Config, ConfigError, Connection, CreatePoolError, Pool, PoolError, Runtime};
use redis::{ConnectionAddr, IntoConnectionInfo, RedisError};
use std::{
    collections::HashMap,
    fmt::{self, Debug, Display, Formatter},
    sync::Arc,
};
use tracing::{event, field, instrument, Level, Span};

const DEFAULT_PREFIX: &str = "fsm";
const DEFAULT_SEPARATOR: &str = ":";

#[derive(Debug)]
pub enum Part {
    States,
    Data,
}

impl Part {
    #[inline]
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Part::States => "states",
            Part::Data => "data",
        }
    }
}

impl Display for Part {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

pub trait KeyBuilder: Send + Sync {
    /// Build redis key for specified key and part
    /// # Arguments
    /// * `key` - Specified key to build key
    /// * `part` - Specified part to build key
    /// # Returns
    /// Redis key for specified key and part
    #[must_use]
    fn build(&self, key: &StorageKey, part: Part) -> Box<str>;

    /// Build a separate lock key for updates sharing this state.
    /// Custom builders inherit the same grouping as their state keys.
    #[must_use]
    fn lock_key(&self, key: &StorageKey) -> Box<str> {
        format!("{}:lock", self.build(key, Part::States)).into()
    }
}

/// This is a default key builder implementation
/// # Notes
/// By default, this key builder will use `fsm` as prefix and `:` as separator,
/// if you want to set custom prefix and separator,
/// then you can use methods like [`KeyBuilderImpl::with_prefix`] and [`KeyBuilderImpl::with_separator`].
#[derive(Debug, Clone)]
pub struct KeyBuilderImpl {
    prefix: &'static str,
    separator: &'static str,
    with_bot_id: bool,
    with_destiny: bool,
}

impl KeyBuilderImpl {
    #[inline]
    #[must_use]
    pub fn new(
        prefix: &'static str,
        separator: &'static str,
        with_bot_id: bool,
        with_destiny: bool,
    ) -> Self {
        Self {
            prefix,
            separator,
            with_bot_id,
            with_destiny,
        }
    }

    #[inline]
    #[must_use]
    pub fn with_prefix(self, prefix: &'static str) -> Self {
        Self {
            prefix,
            ..self
        }
    }

    #[inline]
    #[must_use]
    pub fn with_separator(self, separator: &'static str) -> Self {
        Self {
            separator,
            ..self
        }
    }

    #[inline]
    #[must_use]
    pub fn with_bot_id(self, with_bot_id: bool) -> Self {
        Self {
            with_bot_id,
            ..self
        }
    }

    #[inline]
    #[must_use]
    pub fn with_destiny(self, with_destiny: bool) -> Self {
        Self {
            with_destiny,
            ..self
        }
    }

    fn build_part(&self, key: &StorageKey, part: &str) -> Box<str> {
        let bot_id = key.bot_id.to_string();
        let chat_id = key.chat_id.to_string();
        let user_id = key.user_id.to_string();
        // Prefix the optional ids with a marker (`t`/`b`) so their *presence* is unambiguous.
        // Without it, `thread = Some(2), business = None` and `thread = None, business = Some("2")`
        // both collapse to `...:2:...`, aliasing two distinct keys onto the same Redis entry. The
        // markers also keep a numeric thread id from ever matching a business connection id.
        let message_thread_id = key
            .message_thread_id
            .map(|message_thread_id| format!("t{message_thread_id}"));
        let business_connection_id = key
            .business_connection_id
            .as_ref()
            .map(|business_connection_id| format!("b{business_connection_id}"));

        let mut parts = vec![];

        parts.push(self.prefix);
        if self.with_destiny {
            parts.push(key.destiny);
        }
        if self.with_bot_id {
            parts.push(&bot_id);
        }

        parts.push(&chat_id);
        if let Some(message_thread_id) = &message_thread_id {
            parts.push(message_thread_id);
        }
        if let Some(business_connection_id) = &business_connection_id {
            parts.push(business_connection_id);
        }

        parts.push(&user_id);
        parts.push(part);

        parts.join(self.separator).into_boxed_str()
    }
}

impl Default for KeyBuilderImpl {
    #[inline]
    fn default() -> Self {
        Self::new(DEFAULT_PREFIX, DEFAULT_SEPARATOR, true, true)
    }
}

impl KeyBuilder for KeyBuilderImpl {
    fn build(&self, key: &StorageKey, part: Part) -> Box<str> {
        self.build_part(key, part.as_str())
    }

    fn lock_key(&self, key: &StorageKey) -> Box<str> {
        self.build_part(key, "lock")
    }
}

#[derive(PartialEq, Eq)]
struct Database {
    addr: ConnectionAddr,
    db: i64,
}

/// This is a thread-safe storage implementation for redis
#[derive(Clone)]
pub struct Redis<K = KeyBuilderImpl> {
    pool: Pool,
    database: Arc<Database>,
    key_builder: K,
}

impl<K: KeyBuilder> Redis<K> {
    /// # Notes
    /// This method will use custom key builder,
    /// if you want to use default key builder, then you can use [`Redis::new`] method instead
    /// # Errors
    /// This method will return error if config is invalid
    pub fn new_with_key_builder<T>(connection_info: T, key_builder: K) -> Result<Self, RedisError>
    where
        T: IntoConnectionInfo,
    {
        let connection_info = connection_info.into_connection_info()?;
        let database = Database {
            addr: connection_info.addr().clone(),
            db: connection_info.redis_settings().db(),
        };
        let config = Config::from_connection_info(connection_info);
        let pool = match config.create_pool(Some(Runtime::Tokio1)) {
            Ok(pool) => pool,
            Err(err) => match err {
                CreatePoolError::Config(err) => match err {
                    ConfigError::UrlAndConnectionSpecified => unreachable!(
                        "This error should not be occurred because we use `IntoConnectionInfo` \
                         where it will use only one of them.If you see this error, then report it \
                         to the library maintainer."
                    ),
                    ConfigError::Redis(err) => return Err(err),
                },
                CreatePoolError::Build(_) => unreachable!(
                    "This error should not be occurred because we specify runtime in \
                     `create_pool` method.If you see this error, then report it to the library \
                     maintainer."
                ),
            },
        };

        Ok(Self {
            pool,
            database: Arc::new(database),
            key_builder,
        })
    }

    #[inline]
    #[must_use]
    pub fn key_builder(self, key_builder: K) -> Self {
        Self {
            key_builder,
            ..self
        }
    }
}

impl Redis {
    /// # Notes
    /// By default, this method will use [`KeyBuilderImpl`] as key builder,
    /// if you want to use custom key builder, then you can use [`Redis::new_with_key_builder`] method instead
    /// or you can use [`Redis::key_builder`] method to set custom key builder
    /// # Errors
    /// This method will return error if config is invalid
    pub fn new<T>(connection_info: T) -> Result<Self, RedisError>
    where
        T: IntoConnectionInfo,
    {
        Self::new_with_key_builder(connection_info, KeyBuilderImpl::default())
    }
}

impl<K> Redis<K> {
    async fn get_connection(&self) -> Result<Connection, PoolError> {
        self.pool.get().await
    }
}

impl<K: KeyBuilder + Clone> Storage for Redis<K> {
    type Error = Error;

    /// Set state for specified key
    /// # Arguments
    /// * `key` - Specified key to set state
    /// * `state` - State for specified key
    #[instrument(skip(self, key, state), fields(key, state))]
    async fn set_state<S>(&self, key: &StorageKey, state: S) -> Result<(), Self::Error>
    where
        S: AsRef<str> + Send,
    {
        let key = self.key_builder.build(key, Part::States);

        Span::current()
            .record("key", key.as_ref())
            .record("state", state.as_ref());

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        redis::cmd("RPUSH")
            .arg(key.as_ref())
            .arg(state.as_ref())
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to set state");

                Error::new(format!("Failed to set state. Storage key: {key}"), err)
            })
    }

    /// Set previous state as current state
    /// # Arguments
    /// * `key` - Specified key to set previous state
    /// # Notes
    /// States stack is used to store states history,
    /// when user set new state, then current state will be push to the states stack,
    /// so you can use this method to back to the previous state
    #[instrument(skip(self, key), fields(key))]
    async fn set_previous_state(&self, key: &StorageKey) -> Result<(), Self::Error> {
        let key = self.key_builder.build(key, Part::States);

        Span::current().record("key", key.as_ref());

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        redis::cmd("RPOP")
            .arg(key.as_ref())
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to remove state");

                Error::new(format!("Failed to remove state. Storage key: {key}"), err)
            })
    }

    /// Get state for specified key
    /// # Arguments
    /// * `key` - Specified key to get state
    /// # Returns
    /// State for specified key, if state is no exists, then `None` will be return
    #[instrument(skip(self, key), fields(key))]
    async fn get_state(&self, key: &StorageKey) -> Result<Option<Box<str>>, Self::Error> {
        let key = self.key_builder.build(key, Part::States);

        Span::current().record("key", key.as_ref());

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        redis::cmd("LINDEX")
            .arg(key.as_ref())
            .arg(-1)
            .query_async::<Option<String>>(&mut connection)
            .await
            .map(|state| state.map(Into::into))
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to get state");

                Error::new(format!("Failed to get state. Storage key: {key}"), err)
            })
    }

    /// Get states stack for specified key
    /// # Arguments
    /// * `key` - Specified key to get states stack
    /// # Note
    /// States stack is used to store states history,
    /// when user set new state, then current state will be push to the states stack,
    /// so you can use this method to get states history or back to the previous state
    /// # Returns
    /// States stack for specified key, if states stack is no exists, then empty slice will be return
    #[instrument(skip(self, key), fields(key))]
    async fn get_states(&self, key: &StorageKey) -> Result<Box<[Box<str>]>, Self::Error> {
        let key = self.key_builder.build(key, Part::States);

        Span::current().record("key", key.as_ref());

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        redis::cmd("LRANGE")
            .arg(key.as_ref())
            .arg(0)
            .arg(-1)
            .query_async::<Vec<String>>(&mut connection)
            .await
            .map(|states| states.into_iter().map(Into::into).collect())
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to get states");

                Error::new(format!("Failed to get states. Storage key: {key}"), err)
            })
    }

    /// Remove states stack for specified key
    /// # Arguments
    /// * `key` - Specified key to remove states stack
    /// # Note
    /// States stack is used to store states history,
    /// when user set new state, then current state will be push to the states stack,
    /// so you can use this method to clear states history
    #[instrument(skip(self, key), fields(key))]
    async fn remove_states(&self, key: &StorageKey) -> Result<(), Self::Error> {
        let key = self.key_builder.build(key, Part::States);

        Span::current().record("key", key.as_ref());

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        redis::cmd("DEL")
            .arg(key.as_ref())
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to remove states");

                Error::new(format!("Failed to remove states. Storage key: {key}"), err)
            })
    }

    /// Set data for specified key
    /// # Arguments
    /// * `key` - Specified key to set data
    /// * `data` - Data for specified key, if empty, then data will be clear
    #[instrument(skip(self, key, data), fields(key))]
    async fn set_data<Key, Value>(
        &self,
        key: &StorageKey,
        data: HashMap<Key, Value>,
    ) -> Result<(), Self::Error>
    where
        Value: Serialize + Send,
        Key: AsRef<str> + Send,
    {
        let key = self.key_builder.build(key, Part::Data);

        Span::current().record("key", key.as_ref());

        let plain_json = serialization::to_string(
            &data
                .into_iter()
                .map(|(k, v)| (k.as_ref().to_owned(), v))
                .collect::<HashMap<_, _>>(),
        )
        .map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to serialize data");

            Error::new(format!("Failed to serialize data. Storage key: {key}"), err)
        })?;
        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        redis::cmd("SET")
            .arg(key.as_ref())
            .arg(plain_json)
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to set data");

                Error::new(format!("Failed to set data. Storage key: {key}"), err)
            })
    }

    /// Set value to the data for specified key and value key
    /// # Arguments
    /// * `key` - Specified key to set data
    /// * `value_key` - Specified value key to set value to the data
    /// * `value` - Value for specified key and value key
    #[instrument(skip(self, key, value_key, value), fields(key, value_key, data))]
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
        let key = self.key_builder.build(key, Part::Data);

        Span::current().record("key", key.as_ref());

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        let plain_json: Option<String> = redis::cmd("GET")
            .arg(key.as_ref())
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to get data");

                Error::new(format!("Failed to get data. Storage key: {key}"), err)
            })?;

        let mut data = deserialize_data::<JsonValue>(&key, plain_json.as_deref())?;

        Span::current().record("value_key", value_key.as_ref());

        data.insert(
            value_key.as_ref().into(),
            serialization::to_value(&value).map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to convert value to JSON value");

                Error::new(
                    format!("Failed to convert value to JSON value. Storage key: {key}"),
                    err,
                )
            })?,
        );

        Span::current().record("data", field::debug(&data));

        let plain_json = serialization::to_string(&data).map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to serialize data");

            Error::new(format!("Failed to serialize data. Storage key: {key}"), err)
        })?;

        redis::cmd("SET")
            .arg(key.as_ref())
            .arg(plain_json)
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to set data");

                Error::new(format!("Failed to set data. Storage key: {key}"), err)
            })
    }

    /// Get data for specified key
    /// # Arguments
    /// * `key` - Specified key to get data
    /// # Returns
    /// Data for specified key, if data is no exists, then empty [`HashMap`] will be return
    #[instrument(skip(self, key))]
    async fn get_data<Value>(
        &self,
        key: &StorageKey,
    ) -> Result<HashMap<Box<str>, Value>, Self::Error>
    where
        Value: DeserializeOwned,
    {
        let key = self.key_builder.build(key, Part::Data);

        Span::current().record("key", key.as_ref());

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        let plain_json: Option<String> = redis::cmd("GET")
            .arg(key.as_ref())
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to get data");

                Error::new(format!("Failed to get data. Storage key: {key}"), err)
            })?;

        deserialize_data(&key, plain_json.as_deref())
    }

    /// Get value from the data for specified key and value key
    /// # Arguments
    /// * `key` - Specified key to get data
    /// * `value_key` - Specified value key to get value from the data
    /// # Returns
    /// Value for specified key and value key, if value is no exists, then `None` will be return
    #[instrument(skip(self, key, value_key), fields(key))]
    async fn get_value<Key, Value>(
        &self,
        key: &StorageKey,
        value_key: Key,
    ) -> Result<Option<Value>, Self::Error>
    where
        Value: DeserializeOwned,
        Key: AsRef<str> + Send,
    {
        let key = self.key_builder.build(key, Part::Data);

        Span::current().record("key", key.as_ref());

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        let plain_json: Option<String> = redis::cmd("GET")
            .arg(key.as_ref())
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to get data");

                Error::new(format!("Failed to get data. Storage key: {key}"), err)
            })?;

        let mut data = deserialize_data::<JsonValue>(&key, plain_json.as_deref())?;
        let Some(value) = data.remove(value_key.as_ref()) else {
            return Ok(None);
        };

        let value_str = serialization::to_string(&value).unwrap_or_default();
        let value = serialization::from_value(value).map_err(|err| {
            event!(
                Level::ERROR,
                error = %err,
                value = %value_str,
                "Failed to convert JSON value to value",
            );

            Error::new(
                format!("Failed to convert JSON value to value. Storage key: {key}"),
                err,
            )
        })?;
        Ok(Some(value))
    }

    /// Remove data for specified key
    /// # Arguments
    /// * `key` - Specified key to remove data
    #[instrument(skip(self, key), fields(key))]
    async fn remove_data(&self, key: &StorageKey) -> Result<(), Self::Error> {
        let key = self.key_builder.build(key, Part::Data);
        Span::current().record("key", key.as_ref());

        let mut connection = self.get_connection().await.map_err(|err| {
            event!(Level::ERROR, error = %err, "Failed to get redis connection");

            Error::new(
                format!("Failed to get redis connection. Storage key: {key}"),
                err,
            )
        })?;

        redis::cmd("DEL")
            .arg(key.as_ref())
            .query_async(&mut connection)
            .await
            .map_err(|err| {
                event!(Level::ERROR, error = %err, "Failed to remove data");

                Error::new(format!("Failed to remove data. Storage key: {key}"), err)
            })
    }
}

fn deserialize_data<Value: DeserializeOwned>(
    key: &str,
    plain_json: Option<&str>,
) -> Result<HashMap<Box<str>, Value>, Error> {
    let Some(plain_json) = plain_json else {
        return Ok(HashMap::new());
    };

    // Escaped JSON object keys need to be decoded into owned strings.
    serialization::from_str(plain_json).map_err(|err| {
        event!(
            Level::ERROR,
            error = %err,
            json = %plain_json,
            "Failed to deserialize data",
        );

        Error::new(
            format!("Failed to deserialize data. Storage key: {key}"),
            err,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{deserialize_data, KeyBuilder, KeyBuilderImpl, Part, StorageKey};
    use crate::serialization::{self, Value};

    #[test]
    fn stored_data_accepts_escaped_keys() {
        let json = r#"{"line\nbreak":42}"#;
        let mut data = deserialize_data::<Value>("fsm:data", Some(json)).unwrap();
        let value = data.remove("line\nbreak").unwrap();

        assert_eq!(serialization::from_value::<u64>(value).unwrap(), 42);
    }

    fn key(message_thread_id: Option<i64>, business_connection_id: Option<&str>) -> StorageKey {
        StorageKey {
            bot_id: 1,
            chat_id: 1,
            user_id: 3,
            message_thread_id,
            business_connection_id: business_connection_id.map(ToOwned::to_owned),
            destiny: "default",
        }
    }

    #[test]
    fn optional_ids_do_not_alias_across_presence() {
        let builder = KeyBuilderImpl::default();

        // Before the marker prefixes, both of these produced `fsm:default:1:1:2:3:states`, so a
        // forum-thread key and a business-connection key aliased onto the same Redis entry.
        let only_thread = builder.build(&key(Some(2), None), Part::States);
        let only_business = builder.build(&key(None, Some("2")), Part::States);

        assert_ne!(only_thread, only_business);
        assert_eq!(&*only_thread, "fsm:default:1:1:t2:3:states");
        assert_eq!(&*only_business, "fsm:default:1:1:b2:3:states");
    }

    #[test]
    fn lock_keys_follow_the_state_namespace() {
        let builder = KeyBuilderImpl::new("shop", "/", false, false);
        let key = key(Some(5), Some("abc"));
        let mut alias = key.clone().destiny("cart");
        alias.bot_id = 42;

        assert_eq!(&*builder.lock_key(&key), "shop/1/t5/babc/3/lock");
        assert_eq!(builder.lock_key(&key), builder.lock_key(&alias));
        assert_ne!(builder.lock_key(&key), builder.build(&key, Part::States));
        assert_ne!(builder.lock_key(&key), builder.build(&key, Part::Data));

        let default = KeyBuilderImpl::default();
        assert_ne!(default.lock_key(&key), default.lock_key(&alias));
    }

    #[test]
    fn key_without_optional_ids_keeps_its_format() {
        // The common case (no forum thread, no business connection) is unchanged, so existing FSM
        // state under those keys keeps working.
        let builder = KeyBuilderImpl::default();

        assert_eq!(
            &*builder.build(&key(None, None), Part::States),
            "fsm:default:1:1:3:states"
        );
    }
}
