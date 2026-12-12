//! Exercise isolation through the dispatcher, including state filters and nested observers.

#![cfg(feature = "memory-storage")]

use telers::{
    errors::{EventErrorKind, HandlerError},
    event::{telegram::Handler, EventReturn},
    filters::State,
    fsm::{
        storage::Error, EventIsolation, MemoryEventIsolation, MemoryStorage, Storage, StorageKey,
        Strategy,
    },
    middlewares::outer::FSMContext as FSMContextMiddleware,
    types::{ChatPrivate, MessageText, Update, UpdateMessage, User},
    Bot, Context, Dispatcher, FSMContext, Router,
};

use std::{
    future::{pending, ready, Future},
    io,
    sync::Arc,
};
use tokio::sync::Notify;
use tokio_test::{assert_pending, assert_ready, task::spawn};

fn message(id: i64, chat: i64, user: Option<i64>) -> Arc<Update> {
    let mut message = MessageText::new(1, 0, ChatPrivate::new(chat), "hello");
    if let Some(user) = user {
        message = message.from(User::new(user, false, "Alex"));
    }
    Arc::new(Update::Message(UpdateMessage::new(id, message)))
}

#[tokio::test]
async fn state_filter_sees_the_previous_handlers_write() {
    let storage = MemoryStorage::new();
    let gate = Arc::new(Notify::new());
    let router: Router = Router::new("form")
        .on_update_middleware(
            FSMContextMiddleware::new(storage.clone())
                .strategy(Strategy::Chat)
                .isolation(MemoryEventIsolation::new())
                .destiny("form"),
        )
        .on_message(|observer| {
            let wait = gate.clone();
            observer
                .register(
                    Handler::new(move |form: FSMContext<MemoryStorage>| {
                        let wait = wait.clone();
                        async move {
                            wait.notified().await;
                            form.set_state("next").await.unwrap();
                        }
                    })
                    .filter(State::none()),
                )
                .register(
                    Handler::new(|form: FSMContext<MemoryStorage>| async move {
                        form.set_state("done").await.unwrap();
                    })
                    .filter(State::one("next")),
                )
        });

    // Two different senders share a conversation under Strategy::Chat.
    let mut first = Dispatcher::from_router(Bot::default(), router);
    let mut second = first.clone();
    let mut first_update = spawn(first.feed_update(Bot::default(), message(1, 42, Some(1))));
    let mut second_update = spawn(second.feed_update(Bot::default(), message(2, 42, Some(2))));
    assert_pending!(first_update.poll());
    assert_pending!(second_update.poll());

    gate.notify_waiters();
    assert_ready!(first_update.poll()).unwrap();
    assert_ready!(second_update.poll()).unwrap();
    let key = StorageKey::new(0, 42, 42, None, None).destiny("form");
    assert_eq!(
        storage.get_state(&key).await.unwrap().as_deref(),
        Some("done")
    );
}

#[tokio::test]
async fn nested_observers_share_one_lock() {
    let storage = MemoryStorage::new();
    let middleware =
        FSMContextMiddleware::new(storage.clone()).isolation(MemoryEventIsolation::new());
    let router: Router = Router::new("main")
        .on_all(|observer| observer.register_outer_middleware(middleware.clone()))
        .on_update_middleware(middleware.destiny("other"))
        .on_message(|observer| {
            observer.register(Handler::new(|ctx: FSMContext<MemoryStorage>| async move {
                ctx.set_state("handled").await.unwrap();
            }))
        });
    let mut dispatcher = Dispatcher::from_router(Bot::default(), router);
    let mut update = spawn(dispatcher.feed_update(Bot::default(), message(1, 42, Some(7))));
    assert_ready!(update.poll()).unwrap();
    let key = StorageKey::new(0, 42, 7, None, None);
    assert_eq!(
        storage.get_state(&key).await.unwrap().as_deref(),
        Some("handled")
    );
}

#[tokio::test]
async fn a_separate_update_in_the_same_task_waits_for_the_lock() {
    let middleware =
        FSMContextMiddleware::new(MemoryStorage::new()).isolation(MemoryEventIsolation::new());
    let nested: Router = Router::new("nested").on_update_middleware(middleware.clone());
    let nested = Dispatcher::from_router(Bot::default(), nested);
    let router: Router = Router::new("main")
        .on_update_middleware(middleware)
        .on_message(|observer| {
            observer.register(Handler::new(move || {
                let mut nested = nested.clone();
                async move {
                    let mut update =
                        spawn(nested.feed_update(Bot::default(), message(2, 42, Some(7))));
                    assert_pending!(update.poll());
                }
            }))
        });

    let mut dispatcher = Dispatcher::from_router(Bot::default(), router);
    dispatcher
        .feed_update(Bot::default(), message(1, 42, Some(7)))
        .await
        .unwrap();
}

#[tokio::test]
async fn error_routing_reacquires_the_lock_and_releases_it_on_cancellation() {
    let storage = MemoryStorage::new();
    let isolation = MemoryEventIsolation::new();
    let middleware = FSMContextMiddleware::new(storage.clone()).isolation(isolation.clone());
    let router: Router = Router::new("main")
        .on_all(|observer| observer.register_outer_middleware(middleware.clone()))
        .on_message(|observer| {
            observer.register(Handler::new(|| async {
                Err::<EventReturn, _>(HandlerError::from_display("handler failed"))
            }))
        })
        .on_error(|observer| {
            observer.register(Handler::new(
                |err: EventErrorKind, form: FSMContext<MemoryStorage>| async move {
                    assert!(matches!(err, EventErrorKind::Handler(_)));
                    form.set_state("handling error").await.unwrap();
                    pending::<()>().await;
                },
            ))
        });
    let mut dispatcher = Dispatcher::from_router(Bot::default(), router);
    let mut update = spawn(dispatcher.feed_update(Bot::default(), message(1, 42, Some(7))));
    assert_pending!(update.poll());
    let key = StorageKey::new(0, 42, 7, None, None);
    assert_eq!(
        storage.get_state(&key).await.unwrap().as_deref(),
        Some("handling error")
    );
    let mut waiter = spawn(isolation.lock(&key));
    assert_pending!(waiter.poll());
    drop(update);
    drop(assert_ready!(waiter.poll()).unwrap());
}

#[derive(Clone)]
struct Unavailable;

impl From<Unavailable> for Error {
    fn from(_: Unavailable) -> Self {
        Self::new("lock unavailable", io::Error::other("offline"))
    }
}

impl EventIsolation for Unavailable {
    type Error = Self;
    type Guard = ();

    fn lock(&self, _: &StorageKey) -> impl Future<Output = Result<(), Self::Error>> + Send {
        ready(Err(Self))
    }
}

#[tokio::test]
async fn only_updates_with_a_conversation_need_a_lock() {
    let router: Router = Router::new("main")
        .on_update_middleware(
            FSMContextMiddleware::new(MemoryStorage::new()).isolation(Unavailable),
        )
        .on_message(|observer| {
            observer.register(Handler::new(|context: Context| async move {
                assert!(context.contains_key("fsm_storage"));
                assert!(!context.contains_key("fsm_context"));
            }))
        });
    let mut dispatcher = Dispatcher::from_router(Bot::default(), router);

    let result = dispatcher
        .feed_update(Bot::default(), message(1, 42, Some(7)))
        .await;
    assert!(matches!(result, Err(EventErrorKind::Middleware(_))));
    dispatcher
        .feed_update(Bot::default(), message(2, 42, None))
        .await
        .unwrap();
}

#[tokio::test]
async fn isolation_is_opt_in() {
    let started = Arc::new(Notify::new());
    let router: Router = Router::new("main")
        .on_update_middleware(FSMContextMiddleware::new(MemoryStorage::new()))
        .on_message(|observer| {
            let started = started.clone();
            observer.register(Handler::new(move || {
                let started = started.clone();
                async move { started.notified().await }
            }))
        });
    let mut first = Dispatcher::from_router(Bot::default(), router);
    let mut second = first.clone();
    let mut first_update = spawn(first.feed_update(Bot::default(), message(1, 42, Some(7))));
    let mut second_update = spawn(second.feed_update(Bot::default(), message(2, 42, Some(7))));
    assert_pending!(first_update.poll());
    assert_pending!(second_update.poll());
    started.notify_waiters();
    assert_ready!(first_update.poll()).unwrap();
    assert_ready!(second_update.poll()).unwrap();
}

#[tokio::test]
async fn a_nested_isolation_policy_still_takes_its_own_lock() {
    let router: Router = Router::new("main")
        .on_update_middleware(
            FSMContextMiddleware::new(MemoryStorage::new()).isolation(MemoryEventIsolation::new()),
        )
        .on_message(|observer| {
            observer.register_outer_middleware(
                FSMContextMiddleware::new(MemoryStorage::new()).isolation(Unavailable),
            )
        });
    let mut dispatcher = Dispatcher::from_router(Bot::default(), router);
    let result = dispatcher
        .feed_update(Bot::default(), message(1, 42, Some(7)))
        .await;
    assert!(matches!(result, Err(EventErrorKind::Middleware(_))));
}
