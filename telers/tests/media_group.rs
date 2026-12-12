use telers::{
    event::{bases::PropagateEventResult, telegram::Handler},
    filters::SmartFilter,
    middlewares::outer::{Album, MediaGroup},
    types::{
        ChatPrivate, Message, MessagePhoto, MessageText, MessageVideo, PhotoSize, Update,
        UpdateBusinessMessage, UpdateChannelPost, UpdateEditedMessage, UpdateMessage, Video,
    },
    Bot, Dispatcher, Router,
};

use futures_util::future::join_all;
use std::{sync::Arc, time::Duration};
use tokio::time::{advance, Instant};
use tokio_test::{assert_pending, assert_ready, task::spawn};

fn photo(id: i64, chat: i64, group: &str) -> MessagePhoto {
    MessagePhoto::new(
        id,
        0,
        ChatPrivate::new(chat),
        [PhotoSize::new("p", "p", 8, 8)],
    )
    .media_group_id(group)
}

fn message(id: i64, message: impl Into<Message>) -> Arc<Update> {
    Arc::new(Update::Message(UpdateMessage::new(id, message)))
}

fn assert_rejected(dispatcher: &mut Dispatcher, bot: &Bot, update: Arc<Update>) {
    let mut response = spawn(dispatcher.feed_update(bot.clone(), update));
    assert!(matches!(
        assert_ready!(response.poll()).unwrap().propagate_result,
        PropagateEventResult::Rejected
    ));
}

#[tokio::test(start_paused = true)]
async fn out_of_order_items_reach_the_handler_once_after_the_last_new_item() {
    let router: Router = Router::new("albums").on_message(|observer| {
        observer
            .register_outer_middleware(MediaGroup::new())
            .register(
                Handler::new(|message: Message, album: Album| async move {
                    assert_eq!(message.message_id(), 1);
                    assert_eq!(
                        album
                            .messages
                            .iter()
                            .map(Message::message_id)
                            .collect::<Vec<_>>(),
                        [1, 2, 3]
                    );
                    assert!(matches!(album.messages[1], Message::Video(_)));
                })
                .filter(SmartFilter::caption().is_some()),
            )
    });
    let bot = Bot::default();
    let mut dispatcher = Dispatcher::from_router(bot.clone(), router);
    let mut other = dispatcher.clone();
    let video = MessageVideo::new(2, 0, ChatPrivate::new(7), Video::new("v", "v", 8, 8, 1))
        .media_group_id("a");
    let mut waiting = spawn(other.feed_update(bot.clone(), message(2, video)));
    assert_pending!(waiting.poll());
    advance(Duration::from_millis(40)).await;
    let first = message(1, photo(1, 7, "a").caption("album"));
    assert_rejected(&mut dispatcher, &bot, first.clone());
    advance(Duration::from_millis(70)).await;
    assert_pending!(waiting.poll());

    assert_rejected(&mut dispatcher, &bot, message(3, photo(3, 7, "a")));
    advance(Duration::from_millis(50)).await;
    assert_pending!(waiting.poll());
    assert_rejected(&mut dispatcher, &bot, message(4, photo(3, 7, "a")));
    advance(Duration::from_millis(51)).await;
    let response = assert_ready!(waiting.poll()).unwrap();
    assert!(matches!(
        response.propagate_result,
        PropagateEventResult::Handled(_)
    ));
    assert!(Arc::ptr_eq(&response.request.update, &first));
}

#[tokio::test(start_paused = true)]
async fn unrelated_messages_and_edits_pass_through_immediately() {
    let router: Router = Router::new("albums").on_update_middleware(MediaGroup::new());
    let bot = Bot::default();
    let mut dispatcher = Dispatcher::from_router(bot.clone(), router);
    for update in [
        message(1, MessageText::new(1, 0, ChatPrivate::new(7), "text")),
        Arc::new(Update::EditedMessage(UpdateEditedMessage::new(
            2,
            photo(2, 7, "a"),
        ))),
    ] {
        let mut response = spawn(dispatcher.feed_update(bot.clone(), update));
        let response = assert_ready!(response.poll()).unwrap();
        assert!(matches!(
            response.propagate_result,
            PropagateEventResult::Unhandled
        ));
        assert!(!response.request.context.contains_key("media_group"));
    }
}

#[tokio::test(start_paused = true)]
async fn concurrent_albums_are_scoped_to_the_bot_chat_connection_and_update_type() {
    let timeout = Duration::from_millis(250);
    let router: Router =
        Router::new("albums").on_update_middleware(MediaGroup::new().timeout(timeout));
    let bot = Bot::default();
    let dispatcher = Dispatcher::from_router(bot.clone(), router);
    let business = |id, connection: &str| {
        Arc::new(Update::BusinessMessage(UpdateBusinessMessage::new(
            id,
            photo(id, 7, "a").business_connection_id(connection),
        )))
    };
    let updates = [
        (1, message(1, photo(1, 7, "a"))),
        (2, message(2, photo(2, 7, "a"))),
        (1, message(3, photo(3, 8, "a"))),
        (1, message(4, photo(4, 7, "b"))),
        (1, business(5, "one")),
        (1, business(6, "two")),
        (
            1,
            Arc::new(Update::ChannelPost(UpdateChannelPost::new(
                7,
                photo(7, 7, "a"),
            ))),
        ),
    ];
    let start = Instant::now();
    join_all(updates.into_iter().map(|(id, update)| {
        let mut dispatcher = dispatcher.clone();
        let mut bot = bot.clone();
        bot.id = id;
        async move {
            let response = dispatcher.feed_update(bot, update).await.unwrap();
            let album = response
                .request
                .context
                .get::<Album>("media_group")
                .unwrap();
            assert_eq!(album.messages.len(), 1);
        }
    }))
    .await;
    assert_eq!(start.elapsed(), timeout);
}

#[tokio::test(start_paused = true)]
async fn the_same_update_can_start_an_album_after_cancellation_or_completion() {
    let router: Router = Router::new("albums")
        .on_all(|observer| observer.register_outer_middleware(MediaGroup::new()));
    let bot = Bot::default();
    let mut dispatcher = Dispatcher::from_router(bot.clone(), router);
    let mut other = dispatcher.clone();
    let update = message(2, photo(2, 7, "a"));
    let mut cancelled = spawn(other.feed_update(bot.clone(), update.clone()));
    assert_pending!(cancelled.poll());
    assert_rejected(&mut dispatcher, &bot, message(1, photo(1, 7, "a")));
    drop(cancelled);

    for _ in 0..2 {
        let start = Instant::now();
        let response = other
            .feed_update(bot.clone(), update.clone())
            .await
            .unwrap();
        let album = response
            .request
            .context
            .get::<Album>("media_group")
            .unwrap();
        assert_eq!(album.messages.len(), 1);
        assert_eq!(album.messages[0].message_id(), 2);
        assert_eq!(start.elapsed(), Duration::from_millis(100));
    }
}

#[tokio::test(start_paused = true)]
async fn items_join_the_album_until_the_waiting_request_takes_it() {
    let router: Router = Router::new("albums").on_update_middleware(MediaGroup::new());
    let bot = Bot::default();
    let mut dispatcher = Dispatcher::from_router(bot.clone(), router);
    let mut other = dispatcher.clone();
    let update = message(1, photo(1, 7, "a"));
    let mut first = spawn(dispatcher.feed_update(bot.clone(), update.clone()));
    assert_pending!(first.poll());
    advance(Duration::from_millis(101)).await;
    assert_rejected(&mut other, &bot, update);
    assert_rejected(&mut other, &bot, message(2, photo(2, 7, "a")));
    assert_pending!(first.poll());
    advance(Duration::from_millis(101)).await;
    let response = assert_ready!(first.poll()).unwrap();
    let album = response
        .request
        .context
        .get::<Album>("media_group")
        .unwrap();
    assert_eq!(album.messages.len(), 2);

    let response = other
        .feed_update(bot, message(3, photo(3, 7, "a")))
        .await
        .unwrap();
    let album = response
        .request
        .context
        .get::<Album>("media_group")
        .unwrap();
    assert_eq!(album.messages.len(), 1);
    assert_eq!(album.messages[0].message_id(), 3);
}
