//! Rate-limit handlers with [`Throttling`]. See [`crate::throttling`] for strategies and storage.

#[cfg(feature = "redis-storage")]
pub use crate::throttling::RedisStorage;
pub use crate::throttling::{strategy, IdPair, MemoryStorage, Storage, Strategy, ThrottledInfo};

use super::{Middleware, MiddlewareResult, Next};
use crate::{
    client::Reqwest,
    errors::MiddlewareError,
    event::{telegram::HandlerResponse, EventReturn},
    types::{Chat, User},
    Context, Request,
};

use futures_util::future::BoxFuture;
use std::{
    fmt::{self, Debug, Display, Formatter},
    future::Future,
    sync::Arc,
    time::Duration,
};
use tracing::{event, instrument, Level};

type OnThrottledCallback<Client> =
    dyn Fn(&Request<Client>, ThrottledInfo) -> BoxFuture<'static, ()> + Send + Sync;

/// Allow one update per interval for each user in a chat by default.
///
/// [`Strategy`] chooses which IDs from [`UserContext`] share a limit.
/// Updates with neither a user nor a chat pass through.
/// Skipped updates do not extend the interval.
///
/// [`UserContext`]: crate::middlewares::outer::UserContext
pub struct Throttling<Client = Reqwest, S = MemoryStorage> {
    strategy: Strategy,
    rate: Duration,
    storage: S,
    on_throttled: Option<Arc<OnThrottledCallback<Client>>>,
}

impl<Client> Throttling<Client> {
    #[inline]
    #[must_use]
    pub fn new(rate: Duration) -> Self {
        Self {
            strategy: Strategy::default(),
            rate,
            storage: MemoryStorage::new(),
            on_throttled: None,
        }
    }
}

impl<Client, S> Throttling<Client, S> {
    /// Replace the default [`MemoryStorage`]. Use `RedisStorage` to share limits across replicas.
    #[inline]
    #[must_use]
    pub fn storage<T>(self, storage: T) -> Throttling<Client, T>
    where
        T: Storage,
    {
        Throttling {
            strategy: self.strategy,
            rate: self.rate,
            storage,
            on_throttled: self.on_throttled,
        }
    }

    #[inline]
    #[must_use]
    pub fn strategy(self, val: Strategy) -> Self {
        Self {
            strategy: val,
            ..self
        }
    }

    /// Call `callback` when a request is throttled.
    ///
    /// ```rust
    /// use std::time::Duration;
    /// use telers::middlewares::inner::Throttling;
    ///
    /// let limit: Throttling =
    ///     Throttling::new(Duration::from_secs(2)).on_throttled(|request, info| {
    ///         let id = request.update.update_id();
    ///         async move {
    ///             println!("Skipped update {id}, retry in {:?}", info.time_left);
    ///         }
    ///     });
    /// ```
    #[inline]
    #[must_use]
    pub fn on_throttled<F, Fut>(self, callback: F) -> Self
    where
        F: Fn(&Request<Client>, ThrottledInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Self {
            on_throttled: Some(Arc::new(move |request, info| {
                Box::pin(callback(request, info))
            })),
            ..self
        }
    }
}

impl<Client, S> Clone for Throttling<Client, S>
where
    S: Clone,
{
    fn clone(&self) -> Self {
        Self {
            strategy: self.strategy,
            rate: self.rate,
            storage: self.storage.clone(),
            on_throttled: self.on_throttled.clone(),
        }
    }
}

impl<Client, S> Debug for Throttling<Client, S> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Throttling")
            .field("strategy", &self.strategy)
            .field("rate", &self.rate)
            .field("on_throttled", &self.on_throttled.is_some())
            .finish_non_exhaustive()
    }
}

impl<Client, S> Display for Throttling<Client, S> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Throttling")
    }
}

impl<Client, S> Throttling<Client, S> {
    #[must_use]
    fn resolve_key(&self, context: &Context) -> Option<IdPair> {
        let chat_id = context.get::<Chat>("event_chat").map(Chat::id);
        let user_id = context.get::<User>("event_user").map(|user| user.id);
        let message_thread_id = context.get("event_message_thread_id").copied();
        let business_connection_id = context.get("event_business_connection_id").cloned();
        let (chat_id, user_id) = match (chat_id, user_id) {
            (Some(chat_id), Some(user_id)) => (chat_id, user_id),
            (Some(id), None) | (None, Some(id)) => (id, id),
            (None, None) => return None,
        };

        Some(
            self.strategy
                .apply(chat_id, user_id, message_thread_id, business_connection_id),
        )
    }
}

impl<Client, S> Middleware<Client> for Throttling<Client, S>
where
    Client: Send + Sync + 'static,
    S: Storage + Send + Sync + 'static,
{
    #[instrument(skip_all)]
    async fn call(
        &mut self,
        request: Request<Client>,
        next: Next<Client>,
    ) -> MiddlewareResult<Client> {
        let Some(key) = self.resolve_key(&request.context) else {
            return next(request).await;
        };
        let Some(info) = self
            .storage
            .check(request.bot.id, key, self.rate)
            .await
            .map_err(MiddlewareError::new)?
        else {
            return next(request).await;
        };

        event!(
            Level::INFO,
            strategy = ?self.strategy,
            exceeded_count = info.exceeded_count,
            time_left = ?info.time_left,
            "Request is throttled"
        );
        if let Some(callback) = &self.on_throttled {
            callback(&request, info).await;
        }
        Ok(HandlerResponse {
            request,
            result: Ok(EventReturn::Skip),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::Reqwest,
        event::telegram::handler::boxed_handler_factory,
        middlewares::inner::wrap_to_next,
        types::{
            CallbackQuery, ChatPrivate, MessageText, Poll, PollOption, PollRegular, Update,
            UpdateCallbackQuery, UpdateMessage, UpdatePoll, User,
        },
        Bot, Context, Extensions,
    };

    use std::{
        convert::Infallible,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Mutex,
        },
    };

    fn request(user_id: i64, chat_id: i64) -> Request<Reqwest> {
        let mut context = Context::default();
        context.insert("event_user", User::new(user_id, false, "user"));
        context.insert("event_chat", Chat::from(ChatPrivate::new(chat_id)));
        Request {
            update: Arc::new(Update::Message(UpdateMessage::new(
                0,
                MessageText::new(0, 0, ChatPrivate::new(chat_id), "")
                    .from(User::new(user_id, false, "user")),
            ))),
            bot: Bot::default(),
            context,
            extensions: Extensions::default(),
        }
    }

    fn thread_request(user_id: i64, chat_id: i64, thread_id: i64) -> Request<Reqwest> {
        let mut context = Context::default();
        context.insert("event_user", User::new(user_id, false, "user"));
        context.insert("event_chat", Chat::from(ChatPrivate::new(chat_id)));
        context.insert("event_message_thread_id", thread_id);
        Request {
            update: Arc::new(Update::Message(UpdateMessage::new(
                0,
                MessageText::new(0, 0, ChatPrivate::new(chat_id), "")
                    .from(User::new(user_id, false, "user"))
                    .message_thread_id(thread_id),
            ))),
            bot: Bot::default(),
            context,
            extensions: Extensions::default(),
        }
    }

    fn callback_query_request(user_id: i64) -> Request<Reqwest> {
        let mut context = Context::default();
        context.insert("event_user", User::new(user_id, false, "user"));
        Request {
            update: Arc::new(Update::CallbackQuery(UpdateCallbackQuery::new(
                0,
                CallbackQuery::new("id", User::new(user_id, false, "user"), "chat_instance"),
            ))),
            bot: Bot::default(),
            context,
            extensions: Extensions::default(),
        }
    }

    fn no_message_request() -> Request<Reqwest> {
        Request {
            update: Arc::new(Update::Poll(UpdatePoll::new(
                0,
                Poll::Regular(PollRegular::new(
                    "id",
                    "question",
                    [PollOption::new("opt", "opt", 0)],
                    0,
                    false,
                    true,
                    false,
                    false,
                    false,
                )),
            ))),
            bot: Bot::default(),
            context: Context::default(),
            extensions: Extensions::default(),
        }
    }

    fn counting_service(
        calls: Arc<AtomicUsize>,
    ) -> crate::event::telegram::handler::BoxedCloneHandlerService<Reqwest> {
        boxed_handler_factory(move || {
            let calls = Arc::clone(&calls);
            async move {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok::<_, Infallible>(EventReturn::Finish)
            }
        })
    }

    #[tokio::test]
    async fn test_allows_first_request() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_service = counting_service(Arc::clone(&calls));
        let mut middleware = Throttling::new(Duration::from_secs(10));

        let response = middleware
            .call(request(1, 1), wrap_to_next(handler_service, [].into()))
            .await;

        assert!(response.is_ok());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn test_storage_error_stops_the_handler() {
        #[derive(Clone)]
        struct FailingStorage;

        impl Storage for FailingStorage {
            type Error = std::io::Error;

            fn check(
                &self,
                _: i64,
                _: IdPair,
                _: Duration,
            ) -> impl Future<Output = Result<Option<ThrottledInfo>, Self::Error>> + Send
            {
                std::future::ready(Err(std::io::Error::other("storage unavailable")))
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let handler = counting_service(Arc::clone(&calls));
        let mut middleware = Throttling::new(Duration::from_secs(5)).storage(FailingStorage);
        let result = middleware
            .call(request(1, 1), wrap_to_next(handler, [].into()))
            .await;

        let Err(crate::errors::EventErrorKind::Middleware(err)) = result else {
            panic!("expected a middleware error");
        };
        assert!(err.downcast_ref::<std::io::Error>().is_some());
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn test_skips_throttled_request() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_service = counting_service(Arc::clone(&calls));
        let mut middleware = Throttling::new(Duration::from_secs(10));

        middleware
            .call(
                request(1, 1),
                wrap_to_next(handler_service.clone(), [].into()),
            )
            .await
            .unwrap();
        let response = middleware
            .call(request(1, 1), wrap_to_next(handler_service, [].into()))
            .await
            .unwrap();

        assert_eq!(response.result.unwrap(), EventReturn::Skip);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn test_calls_callback_on_throttled_request() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_service = counting_service(Arc::clone(&calls));
        let infos = Arc::new(Mutex::new(Vec::new()));
        let callback_infos = Arc::clone(&infos);
        let mut middleware =
            Throttling::new(Duration::from_secs(10)).on_throttled(move |_, info| {
                let callback_infos = Arc::clone(&callback_infos);
                async move {
                    callback_infos.lock().unwrap().push(info);
                }
            });

        middleware
            .call(
                request(1, 1),
                wrap_to_next(handler_service.clone(), [].into()),
            )
            .await
            .unwrap();
        let response = middleware
            .call(request(1, 1), wrap_to_next(handler_service, [].into()))
            .await
            .unwrap();

        assert_eq!(response.result.unwrap(), EventReturn::Skip);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        let infos = infos.lock().unwrap();
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].exceeded_count, 1);
        assert!(infos[0].time_left <= Duration::from_secs(10));
        assert!(infos[0].time_left > Duration::ZERO);
    }

    #[tokio::test]
    async fn test_exceeded_count_increments() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_service = counting_service(Arc::clone(&calls));
        let infos = Arc::new(Mutex::new(Vec::new()));
        let callback_infos = Arc::clone(&infos);
        let mut middleware =
            Throttling::new(Duration::from_secs(10)).on_throttled(move |_, info| {
                let callback_infos = Arc::clone(&callback_infos);
                async move {
                    callback_infos.lock().unwrap().push(info);
                }
            });

        middleware
            .call(
                request(1, 1),
                wrap_to_next(handler_service.clone(), [].into()),
            )
            .await
            .unwrap();
        middleware
            .call(
                request(1, 1),
                wrap_to_next(handler_service.clone(), [].into()),
            )
            .await
            .unwrap();
        let response = middleware
            .call(request(1, 1), wrap_to_next(handler_service, [].into()))
            .await
            .unwrap();

        assert_eq!(response.result.unwrap(), EventReturn::Skip);
        let infos = infos.lock().unwrap();
        assert_eq!(infos.len(), 2);
        assert_eq!(infos[0].exceeded_count, 1);
        assert_eq!(infos[1].exceeded_count, 2);
    }

    #[tokio::test]
    async fn test_different_keys_are_not_throttled() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_service = counting_service(Arc::clone(&calls));
        let mut middleware = Throttling::new(Duration::from_secs(10));

        middleware
            .call(
                request(1, 1),
                wrap_to_next(handler_service.clone(), [].into()),
            )
            .await
            .unwrap();
        let response = middleware
            .call(request(2, 1), wrap_to_next(handler_service, [].into()))
            .await
            .unwrap();

        assert_eq!(response.result.unwrap(), EventReturn::Finish);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn test_threads_are_throttled_separately() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_service = counting_service(Arc::clone(&calls));
        let mut middleware =
            Throttling::new(Duration::from_secs(10)).strategy(Strategy::UserInThread);

        middleware
            .call(
                thread_request(1, 1, 1),
                wrap_to_next(handler_service.clone(), [].into()),
            )
            .await
            .unwrap();
        middleware
            .call(
                thread_request(1, 1, 2),
                wrap_to_next(handler_service.clone(), [].into()),
            )
            .await
            .unwrap();
        let response = middleware
            .call(
                thread_request(1, 1, 2),
                wrap_to_next(handler_service, [].into()),
            )
            .await
            .unwrap();

        assert_eq!(response.result.unwrap(), EventReturn::Skip);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn test_throttles_callback_query() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_service = counting_service(Arc::clone(&calls));
        let mut middleware = Throttling::new(Duration::from_secs(10));

        middleware
            .call(
                callback_query_request(1),
                wrap_to_next(handler_service.clone(), [].into()),
            )
            .await
            .unwrap();
        let response = middleware
            .call(
                callback_query_request(1),
                wrap_to_next(handler_service, [].into()),
            )
            .await
            .unwrap();

        assert_eq!(response.result.unwrap(), EventReturn::Skip);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn test_passes_through_without_message() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_service = counting_service(Arc::clone(&calls));
        let mut middleware = Throttling::new(Duration::from_secs(10));

        let response = middleware
            .call(
                no_message_request(),
                wrap_to_next(handler_service, [].into()),
            )
            .await;

        assert!(response.is_ok());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}
