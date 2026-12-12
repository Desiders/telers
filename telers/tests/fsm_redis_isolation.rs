#![cfg(feature = "redis-storage")]

use telers::{
    event::telegram::Handler,
    fsm::{
        storage::redis::{KeyBuilder, Part},
        EventIsolation, RedisDefaultKeyBuilder, RedisStorage, StorageKey,
    },
    middlewares::outer::FSMContext,
    types::{ChatPrivate, MessageText, Update, UpdateMessage, User},
    Bot, Dispatcher, Router,
};

use std::{env, pin::pin, process, sync::Arc, time::Duration};
use tokio::time::timeout;

fn key(user: i64) -> StorageKey {
    StorageKey::new(0, process::id().into(), user, None, None)
}

fn builder() -> RedisDefaultKeyBuilder {
    RedisDefaultKeyBuilder::default().with_prefix("telers-test-nested")
}

#[derive(Clone)]
struct Wrapper(RedisDefaultKeyBuilder);

impl KeyBuilder for Wrapper {
    fn build(&self, key: &StorageKey, part: Part) -> Box<str> {
        self.0.build(key, part)
    }

    fn lock_key(&self, key: &StorageKey) -> Box<str> {
        self.0.lock_key(key)
    }
}

#[test]
fn redis_lock_identity_depends_on_the_server_database_and_key() {
    let url = "redis://127.0.0.1/0";
    let key = key(7);
    let isolation = RedisStorage::new_with_key_builder(url, builder())
        .unwrap()
        .event_isolation();
    let other = |url, builder| {
        RedisStorage::new_with_key_builder(url, Wrapper(builder))
            .unwrap()
            .event_isolation()
    };

    assert!(isolation.same_lock(&key, &other(url, builder()), &key));
    assert!(!isolation.same_lock(&key, &other("redis://127.0.0.1:6380/0", builder()), &key));
    assert!(!isolation.same_lock(&key, &other("redis://127.0.0.1/1", builder()), &key));
    assert!(!isolation.same_lock(&key, &other(url, builder().with_prefix("other")), &key));
}

async fn nested<K>(outer: RedisStorage, inner: RedisStorage<K>, key: &StorageKey)
where
    K: KeyBuilder + Clone + 'static,
{
    let outer_lock = outer.event_isolation();
    let inner_lock = inner.event_isolation();
    let router: Router = Router::new("nested")
        .on_update_middleware(FSMContext::new(outer).isolation(outer_lock))
        .on_message(|observer| {
            observer
                .register_outer_middleware(FSMContext::new(inner).isolation(inner_lock))
                .register(Handler::new(|| async {}))
        });
    let mut dispatcher = Dispatcher::from_router(Bot::default(), router);
    let user = User::new(key.user_id, false, "Alex");
    let message = MessageText::new(1, 0, ChatPrivate::new(key.chat_id), "hello").from(user);
    let update = Arc::new(Update::Message(UpdateMessage::new(1, message)));
    dispatcher
        .feed_update(Bot::default(), update)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires separate databases at REDIS_URL and SECOND_REDIS_URL"]
async fn identical_key_names_in_different_databases_do_not_share_a_lock() {
    let storage =
        |var: &str| RedisStorage::new_with_key_builder(env::var(var).unwrap(), builder()).unwrap();
    let outer = storage("REDIS_URL");
    let inner = storage("SECOND_REDIS_URL");
    let key = key(7);
    let isolation = inner.event_isolation();
    let guard = isolation.lock(&key).await.unwrap();

    let control = outer.event_isolation();
    let available = timeout(Duration::from_secs(2), control.lock(&key))
        .await
        .expect("Use separate Redis databases")
        .unwrap();
    control.unlock(available).await.unwrap();

    let mut update = pin!(nested(outer, inner, &key));
    let pending = timeout(Duration::from_millis(300), &mut update)
        .await
        .is_err();
    isolation.unlock(guard).await.unwrap();
    assert!(
        pending,
        "The inner observer bypassed a lock held in the second database"
    );
    timeout(Duration::from_secs(2), update).await.unwrap();
}

#[tokio::test]
#[ignore = "requires Redis at REDIS_URL"]
async fn different_builder_types_reuse_the_same_redis_lock() {
    let key = key(8);
    let url = env::var("REDIS_URL").unwrap();
    let outer = RedisStorage::new_with_key_builder(url.as_str(), builder()).unwrap();
    let inner = RedisStorage::new_with_key_builder(url, Wrapper(builder())).unwrap();

    timeout(Duration::from_secs(2), nested(outer, inner, &key))
        .await
        .expect("The inner observer waited for its own Redis lock");
}
