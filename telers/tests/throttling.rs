use telers::{
    event::telegram::Handler,
    middlewares::inner::Throttling,
    throttling::{MemoryStorage, Storage, Strategy, ThrottledInfo},
    types::{ChatPrivate, MessageText, Update, UpdateMessage},
    Bot, Dispatcher, Router,
};

use std::{sync::Arc, time::Duration};
use tokio::time::advance;

#[tokio::test(start_paused = true)]
async fn memory_clones_share_the_interval_without_extending_it() {
    let storage = MemoryStorage::new();
    let other = storage.clone();
    let key = Strategy::UserInChat.apply(10, 20, None, None);
    let rate = Duration::from_secs(5);

    assert_eq!(storage.check(1, key.clone(), rate).await.unwrap(), None);
    assert_eq!(other.check(2, key.clone(), rate).await.unwrap(), None);
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        other.check(1, key.clone(), rate).await.unwrap(),
        Some(ThrottledInfo {
            exceeded_count: 1,
            time_left: Duration::from_secs(3),
        })
    );
    advance(Duration::from_secs(3)).await;
    assert_eq!(storage.check(1, key.clone(), rate).await.unwrap(), None);
    assert_eq!(other.check(1, key, Duration::ZERO).await.unwrap(), None);
}

#[tokio::test(start_paused = true)]
async fn updates_without_a_sender_use_the_chat_id() {
    let storage = MemoryStorage::new();
    let rate = Duration::from_secs(5);
    let router: Router = Router::new("messages").on_message(|observer| {
        observer
            .register_inner_middleware(Throttling::new(rate).storage(storage.clone()))
            .register(Handler::new(|| async {}))
    });
    let bot = Bot::default();
    let mut dispatcher = Dispatcher::from_router(bot.clone(), router);
    let message = MessageText::new(1, 0, ChatPrivate::new(42), "hello");
    let update = Arc::new(Update::Message(UpdateMessage::new(1, message)));
    dispatcher.feed_update(bot, update).await.unwrap();

    let key = Strategy::UserInChat.apply(42, 42, None, None);
    let info = storage.check(0, key, rate).await.unwrap().unwrap();
    assert_eq!(info.exceeded_count, 1);
}
