use super::{Middleware, MiddlewareResult, Next};
use crate::{
    context::Context as RequestContext,
    errors::{EventErrorKind, MiddlewareError},
    fsm::{
        storage::{base::DEFAULT_DESTINY, Error as StorageError},
        Context, DisabledEventIsolation, EventIsolation, Storage, StorageKey, Strategy,
    },
    types::{Chat, User},
    Request,
};

use std::{
    any::Any,
    fmt::{self, Debug, Formatter},
    sync::Arc,
};
use tokio::task_local;
use tracing::{event, instrument, Level};

// `on_all` nests event-specific routing inside the update observer. Scope the
// lock to this call so error routing can reacquire it with the same request.
task_local! {
    static ACTIVE_LOCK: Box<dyn Any + Send>;
}

fn already_locked<I: EventIsolation + 'static>(isolation: &I, key: &StorageKey) -> bool {
    ACTIVE_LOCK
        .try_with(|active| {
            active
                .downcast_ref::<(I, Arc<StorageKey>)>()
                .is_some_and(|(owner, held)| isolation.same_lock(key, owner, held))
        })
        .unwrap_or(false)
}

/// Middleware for creating FSM [`Context`]
#[derive(Clone)]
pub struct FSMContext<S, I = DisabledEventIsolation> {
    isolation: I,
    storage: S,
    strategy: Strategy,
    destiny: &'static str,
}

impl<S> FSMContext<S> {
    #[inline]
    #[must_use]
    pub fn new(storage: S) -> Self {
        Self {
            storage,
            isolation: DisabledEventIsolation,
            strategy: Strategy::default(),
            destiny: DEFAULT_DESTINY,
        }
    }

    /// Serialize updates for the same conversation, including state filters and handlers.
    ///
    /// By default, updates run concurrently. Register this middleware once on
    /// the update observer so one lock covers all event types and child routers.
    /// The conversation key follows [`strategy`](Self::strategy) and [`destiny`](Self::destiny).
    ///
    /// With `memory-storage`, share the isolation instance across routers.
    ///
    /// ```rust
    /// # #[cfg(feature = "memory-storage")]
    /// # {
    /// use telers::{
    ///     fsm::{MemoryEventIsolation, MemoryStorage},
    ///     middlewares::outer::FSMContext,
    ///     Router,
    /// };
    ///
    /// let fsm = FSMContext::new(MemoryStorage::new()).isolation(MemoryEventIsolation::new());
    /// let router: Router = Router::new("main").on_update_middleware(fsm);
    /// # }
    /// ```
    ///
    /// With `redis-storage`, derive the lock from the same storage and key builder.
    ///
    /// ```rust
    /// # #[cfg(feature = "redis-storage")]
    /// # {
    /// use telers::{fsm::RedisStorage, middlewares::outer::FSMContext};
    ///
    /// let storage = RedisStorage::new("redis://127.0.0.1/").unwrap();
    /// let isolation = storage.event_isolation();
    /// let fsm = FSMContext::new(storage).isolation(isolation);
    /// # }
    /// ```
    #[must_use]
    pub fn isolation<I: EventIsolation>(self, isolation: I) -> FSMContext<S, I> {
        FSMContext {
            isolation,
            storage: self.storage,
            strategy: self.strategy,
            destiny: self.destiny,
        }
    }
}

impl<S, I> FSMContext<S, I> {
    #[inline]
    #[must_use]
    pub fn strategy(self, val: Strategy) -> Self {
        Self {
            strategy: val,
            ..self
        }
    }

    #[inline]
    #[must_use]
    pub fn destiny(self, val: &'static str) -> Self {
        Self {
            destiny: val,
            ..self
        }
    }
}

impl<S> Default for FSMContext<S>
where
    S: Default,
{
    #[inline]
    fn default() -> Self {
        Self::new(S::default())
    }
}

impl<S, I> Debug for FSMContext<S, I> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("FSMContext")
            .field("strategy", &self.strategy)
            .field("destiny", &self.destiny)
            .finish_non_exhaustive()
    }
}

impl<S, I> FSMContext<S, I>
where
    S: Clone,
{
    #[must_use]
    fn resolve_event_context(&self, bot_id: i64, context: &RequestContext) -> Option<Context<S>> {
        let user_id = context.get::<User>("event_user").map(|user| user.id);
        let chat_id = context.get::<Chat>("event_chat").map(Chat::id);
        let message_thread_id = context.get("event_message_thread_id").copied();
        let business_connection_id = context.get("event_business_connection_id").cloned();

        self.resolve_context(
            bot_id,
            chat_id,
            user_id,
            message_thread_id,
            business_connection_id,
        )
    }

    #[must_use]
    fn resolve_context(
        &self,
        bot_id: i64,
        chat_id: Option<i64>,
        user_id: Option<i64>,
        message_thread_id: Option<i64>,
        business_connection_id: Option<String>,
    ) -> Option<Context<S>> {
        user_id.map(|user_id| {
            let id_pair = self.strategy.apply(
                chat_id.unwrap_or(user_id),
                user_id,
                message_thread_id,
                business_connection_id,
            );

            self.get_context(
                bot_id,
                id_pair.chat_id,
                id_pair.user_id,
                id_pair.message_thread_id,
                id_pair.business_connection_id,
            )
        })
    }

    #[must_use]
    fn get_context(
        &self,
        bot_id: i64,
        chat_id: i64,
        user_id: i64,
        message_thread_id: Option<i64>,
        business_connection_id: Option<String>,
    ) -> Context<S> {
        Context::new(
            self.storage.clone(),
            StorageKey {
                bot_id,
                chat_id,
                user_id,
                message_thread_id,
                business_connection_id,
                destiny: self.destiny,
            },
        )
    }
}

impl<Client, S, I> Middleware<Client> for FSMContext<S, I>
where
    Client: Send + Sync + 'static,
    S: Storage + Send + Sync + 'static,
    I: EventIsolation + Send + Sync + 'static,
{
    #[instrument(skip_all)]
    async fn call(
        &mut self,
        mut request: Request<Client>,
        next: Next<Client>,
    ) -> MiddlewareResult<Client> {
        request.context.insert("fsm_storage", self.storage.clone());
        let Some(context) = self.resolve_event_context(request.bot.id, &request.context) else {
            return next(request).await;
        };

        if !I::ENABLED || already_locked(&self.isolation, context.key()) {
            return route(request, context, next).await;
        }

        let guard = match self.isolation.lock(context.key()).await {
            Ok(guard) => guard,
            Err(err) => return Err((middleware_error(err), request)),
        };
        let active = Box::new((self.isolation.clone(), Arc::clone(&context.key)));
        let result = ACTIVE_LOCK
            .scope(active, route(request, context, next))
            .await;

        match (result, self.isolation.unlock(guard).await) {
            (Ok(response), Err(err)) => Err((middleware_error(err), response.request)),
            (Err(failure), Err(err)) => {
                event!(Level::ERROR, error = %err, "Failed to release FSM lock after routing failed");
                Err(failure)
            }
            (result, Ok(())) => result,
        }
    }
}

async fn route<Client, S>(
    mut request: Request<Client>,
    context: Context<S>,
    next: Next<Client>,
) -> MiddlewareResult<Client>
where
    S: Storage + Send + Sync + 'static,
{
    match context.get_state().await {
        Ok(Some(state)) => {
            request.context.insert("fsm_state", state);
        }
        Ok(None) => {
            request.context.remove::<Box<str>>("fsm_state");
        }
        Err(err) => return Err((middleware_error(err.into()), request)),
    }
    request.context.insert("fsm_context", context);
    next(request).await
}

fn middleware_error(err: StorageError) -> EventErrorKind {
    EventErrorKind::Middleware(MiddlewareError::from(err))
}
