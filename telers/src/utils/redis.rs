use deadpool_redis::{Config, ConfigError, CreatePoolError, Pool, Runtime};
use redis::{ConnectionInfo, RedisError};

pub(crate) fn create_redis_pool(connection_info: ConnectionInfo) -> Result<Pool, RedisError> {
    let config = Config::from_connection_info(connection_info);
    match config.create_pool(Some(Runtime::Tokio1)) {
        Ok(pool) => Ok(pool),
        Err(CreatePoolError::Config(ConfigError::Redis(err))) => Err(err),
        Err(CreatePoolError::Config(ConfigError::UrlAndConnectionSpecified)) => {
            unreachable!("only connection info is configured")
        }
        Err(CreatePoolError::Build(_)) => unreachable!("the Tokio runtime is configured"),
    }
}
