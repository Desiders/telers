//! [`Dispatcher`] is the main part of the library, which contains functionality for handling updates and dispatching them to the router.
//! Use [`Dispatcher::from_router`] for one bot with subscriptions inferred from its router,
//! or [`Builder`] for custom configuration.
//!
//! Components of the dispatcher:
//! * [`Bot`]:
//!   Bot is used for sending requests to the Telegram API and receiving updates from the Telegram API.
//!   Usually you need only one bot and one dispatcher, but you can pass multiple bots to the dispatcher
//!   and it will work with all of them, each with its own polling process.
//! * `Propagator`:
//!   Propagator is an abstract component, which is used for propagating events, usually it's a [`Router`].
//!   The router combines services and observers, propagates events to them and allows creating complex event handling logic.
//!   See [`router module`] for more information (**recommended**).
//! * `Polling timeout`:
//!   Timeout in seconds for long polling.
//!   By default, it's 30 seconds, but you can change it with [`Builder::polling_timeout`] method.
//!   Polling sends [`GetUpdates`] request to the Telegram API and will wait for `polling_timeout` seconds.
//!   If there are no updates, it will send the same request again, as often as you set it in the [`Builder::backoff`] method.
//! * [`ExponentialBackoff`]:
//!   Backoff is used for handling server-side errors and network errors (like a connection reset or the Telegram server being down)
//!   and sets the timeout between requests to the Telegram server.
//! * `Allowed updates`:
//!   List the types of updates you want your bot to receive.
//!   For example, specify `message`, `edited_channel_post`, `callback_query` to only receive updates of these types.
//!   See [`UpdateType`] for a complete list of available update types.
//!   By default, all update types except [`ChatMember`] are enabled.
//!
//! Dispatcher supports startup and shutdown events.
//! You can register handlers for these observers (startup and shutdown) in the main router and handle them (see [`router module`]).
//! When you start long polling with the [`Dispatcher::run_polling`] method, it emits the main router startup event
//! and shutdown event when polling is stopped by signal (**SIGINT** and **SIGTERM** in Unix; **CTRL-C** and **CTRL-BREAK** in Windows).
//! Also, you can emit these events manually with [`Dispatcher::emit_startup`] and [`Dispatcher::emit_shutdown`] methods.
//! See [`Dispatcher::run_polling_without_startup_and_shutdown`] method if you don't need emitting these events.
//!
//! Use [`Dispatcher::feed_update`] and [`Dispatcher::feed_update_with_context`] methods for feeding updates to the dispatcher manually.
//! These methods are useful for testing or if you want to use your own update source.
//! The second method allows you to pass a [`Context`] with your own data, which will be used in the handlers, middlewares, etc. (see the [`context module`] for more information).
//!
//! If the propagation of an update fails, the dispatcher propagates the error to the `error` observers of the routers,
//! see the [`router module`] for how errors are handled.
//!
//! # Examples
//!
//! ```
//! use telers::{
//!     enums::UpdateType,
//!     event::telegram::{Handler, HandlerResult},
//!     types::Message,
//!     Bot, Dispatcher, Router,
//! };
//!
//! async fn ping_handler(_bot: Bot, message: Message) -> HandlerResult<()> {
//!     println!("update from chat {}", message.chat().id());
//!     Ok(())
//! }
//!
//! # async fn run() {
//! let bot = Bot::from_env();
//!
//! let router =
//!     Router::new("main").on_message(|observer| observer.register(Handler::new(ping_handler)));
//!
//! Dispatcher::builder()
//!     .main_router(router.configure_default())
//!     .bot(bot)
//!     // Ask Telegram only for the updates the routing tree can handle.
//!     .allowed_update(UpdateType::Message)
//!     // Seconds a single `getUpdates` call waits before it returns.
//!     .polling_timeout(30)
//!     .build()
//!     .run_polling()
//!     .await
//!     .expect("Polling failed");
//! # }
//! ```
//!
//! Check out the `examples` directory for usage examples.
//!
//! [`Router`]: telers::router::Router
//! [`UpdateType`]: telers::enums::UpdateType
//! [`ChatMember`]: telers::enums::UpdateType::ChatMember
//! [`router module`]: telers::router
//! [`context module`]: telers::context
//! [`Dispatcher::new`]: Dispatcher#method.new
//! [`Builder::polling_timeout`]: Builder#method.polling_timeout
//! [`Builder::backoff`]: Builder#method.backoff
//! [`Dispatcher::run_polling`]: Dispatcher#method.run_polling
//! [`Dispatcher::emit_startup`]: Dispatcher#method.emit_startup
//! [`Dispatcher::emit_shutdown`]: Dispatcher#method.emit_shutdown
//! [`Dispatcher::run_polling_without_startup_and_shutdown`]: Dispatcher#method.run_polling_without_startup_and_shutdown
//! [`Dispatcher::feed_update`]: Dispatcher#method.feed_update
//! [`Dispatcher::feed_update_with_context`]: Dispatcher#method.feed_update_with_context

use super::router::{PropagateEvent, Response};
use crate::{
    client::{Bot, Reqwest, Session},
    context::Context,
    either::Either,
    enums::UpdateType,
    errors::{EventErrorKind, HandlerError},
    methods::GetUpdates,
    types::Update,
    Extensions, Request, Router, RouterConfigured,
};

use backoff::{
    exponential::ExponentialBackoff, future::retry, ExponentialBackoffBuilder, SystemClock,
};
use futures_util::future::BoxFuture;
use std::{
    future::{Future, IntoFuture},
    sync::Arc,
};
use tokio::{
    select,
    sync::{mpsc, watch},
};
use tracing::{event, field, instrument, Level, Span};

const GET_UPDATES_SIZE: u8 = 100;
const CHANNEL_UPDATES_SIZE: usize = 100;

/// Default number of seconds a single `getUpdates` call waits before it returns.
pub const DEFAULT_POLLING_TIMEOUT: i64 = 30;

/// Dispatcher using to dispatch incoming updates to the main router
#[derive(Clone)]
pub struct Dispatcher<
    Client = Reqwest,
    Propagator = RouterConfigured,
    Backoff = ExponentialBackoff<SystemClock>,
> {
    propagator: Propagator,
    bots: Vec<Bot<Client>>,
    extensions: Extensions,
    context: Context,
    polling_timeout: Option<i64>,
    backoff: Backoff,
    allowed_updates: Vec<Box<str>>,
}

impl<Client> Dispatcher<Client, RouterConfigured<Client>>
where
    Client: Send + Sync + 'static,
{
    /// Creates a dispatcher for one bot with the default router configuration.
    ///
    /// Subscriptions are inferred with [`Router::resolve_used_update_types`], including child routers.
    /// An [`Router::on_update`] handler subscribes to all supported update types.
    /// Use [`Self::builder`] for explicit subscriptions or custom configuration.
    #[must_use]
    pub fn from_router(bot: Bot<Client>, router: Router<Client>) -> Self {
        let allowed_updates = router.resolve_used_update_types();

        Self::builder()
            .main_router(router.configure_default())
            .bot(bot)
            .allowed_updates(allowed_updates)
            .build()
    }
}

impl<Client, Propagator> Dispatcher<Client, Propagator>
where
    Propagator: Default,
{
    #[inline]
    #[must_use]
    /// Creates an empty builder with the defaults of this dispatcher.
    pub fn builder() -> Builder<Client, Propagator> {
        Builder::default()
    }
}

/// Builder for a [`Dispatcher`].
///
/// Use [`Dispatcher::builder`] instead of constructing this directly. It carries the
/// configuration for polling ([`Builder::polling_timeout`], [`Builder::backoff`]) and for
/// which updates the bot asks Telegram for ([`Builder::allowed_update`],
/// [`Builder::allowed_updates`]).
pub struct Builder<
    Client = Reqwest,
    Propagator = RouterConfigured,
    BackoffType = ExponentialBackoff<SystemClock>,
> {
    propagator: Propagator,
    bots: Vec<Bot<Client>>,
    context: Context,
    extensions: Extensions,
    polling_timeout: Option<i64>,
    backoff: BackoffType,
    allowed_updates: Vec<Box<str>>,
}

impl<Client, Propagator> Default for Builder<Client, Propagator>
where
    Propagator: Default,
{
    /// Creates a new dispatcher builder with default values
    fn default() -> Self {
        Self {
            propagator: Propagator::default(),
            bots: vec![],
            context: Context::new(),
            extensions: Extensions::new(),
            polling_timeout: Some(DEFAULT_POLLING_TIMEOUT),
            // Long-polling should survive prolonged outages, so the default backoff retries
            // indefinitely. `ExponentialBackoff::default()` caps `max_elapsed_time` at 15 minutes,
            // after which `retry` gives up and returns `Err` — see `listen_updates` for why that
            // must never terminate polling.
            backoff: ExponentialBackoffBuilder::new()
                .with_max_elapsed_time(None)
                .build(),
            allowed_updates: vec![],
        }
    }
}

impl<Client, Propagator, BackoffType> Builder<Client, Propagator, BackoffType> {
    #[inline]
    #[must_use]
    pub fn with_backoff(mut self, backoff: BackoffType) -> Self {
        self.backoff = backoff;
        self
    }
}

impl<Client, Propagator, BackoffType> Builder<Client, Propagator, BackoffType> {
    /// Main router, whose service will propagate updates to the other routers and its observers
    #[inline]
    #[must_use]
    pub fn main_router(self, val: Propagator) -> Self
    where
        Propagator: PropagateEvent<Client>,
    {
        Self {
            propagator: val,
            ..self
        }
    }

    /// Main router, whose service will propagate updates to the other routers and its observers
    /// # Notes
    /// Alias to [`Builder::main_router`] method
    #[inline]
    #[must_use]
    pub fn router(self, val: Propagator) -> Self
    where
        Propagator: PropagateEvent<Client>,
    {
        self.main_router(val)
    }

    /// Bots that will be used for getting updates and sending requests.
    /// All bots use the same dispatcher, but each bot has the own polling process.
    /// Polling process gets updates and propagates them to the main propagator.
    /// # Notes
    /// You can add multiple bots using [`Builder::bots`] method
    #[must_use]
    pub fn bot(self, val: Bot<Client>) -> Self {
        Self {
            bots: self.bots.into_iter().chain(Some(val)).collect(),
            ..self
        }
    }

    /// Bots that will be used for getting updates and sending requests.
    /// All bots use the same dispatcher, but each bot has the own polling process.
    /// Polling process gets updates and propagates them to the main propagator.
    /// # Notes
    /// You can add single bot using [`Builder::bot`] method
    #[must_use]
    pub fn bots(self, val: impl IntoIterator<Item = Bot<Client>>) -> Self {
        Self {
            bots: self.bots.into_iter().chain(val).collect(),
            ..self
        }
    }

    /// Adds a named value to each update's [`Context`].
    /// For application dependencies, use [`Self::extension`].
    #[must_use]
    pub fn context<T>(mut self, key: &'static str, val: T) -> Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.context.insert(key, val);
        self
    }

    /// Extend context of dispatcher
    #[must_use]
    pub fn context_extend(mut self, val: Context) -> Self {
        self.context.extend(val);
        self
    }

    /// Adds application data to each update's [`Extensions`].
    /// Handlers extract it by type with [`Extension<T>`](crate::Extension).
    #[must_use]
    pub fn extension<T>(mut self, val: T) -> Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.extensions.insert(val);
        self
    }

    /// Extend extensions of dispatcher
    #[must_use]
    pub fn extensions_extend(mut self, val: Extensions) -> Self {
        self.extensions.extend(val);
        self
    }

    /// Timeout in seconds for long polling
    /// # Default
    /// [`DEFAULT_POLLING_TIMEOUT`]
    #[inline]
    #[must_use]
    pub fn polling_timeout(self, val: i64) -> Self {
        Self {
            polling_timeout: Some(val),
            ..self
        }
    }

    /// Backoff used for handling server-side errors and network errors (like connection reset or telegram server is down, etc.)
    /// and set timeout between requests to telegram server
    #[inline]
    #[must_use]
    pub fn backoff(self, val: BackoffType) -> Self {
        Self {
            backoff: val,
            ..self
        }
    }

    /// Update type you want your bot to receive.
    /// For example, specify [`UpdateType::Message`] to only receive this update type.
    /// # Notes
    /// You can add multiple update types using [`Builder::allowed_updates`] method
    #[must_use]
    pub fn allowed_update(self, val: impl Into<Box<str>>) -> Self {
        Self {
            allowed_updates: self
                .allowed_updates
                .into_iter()
                .chain(Some(val.into()))
                .collect(),
            ..self
        }
    }

    /// List the types of updates you want your bot to receive.
    /// For example, specify [`UpdateType::Message`], [`UpdateType::EditedChannelPost`], [`UpdateType::CallbackQuery`]
    /// to only receive updates of these types.
    /// # Notes
    /// You can add single update type using [`Builder::allowed_update`] method
    #[must_use]
    pub fn allowed_updates<T, I>(self, val: I) -> Self
    where
        T: Into<Box<str>>,
        I: IntoIterator<Item = T>,
    {
        Self {
            allowed_updates: self
                .allowed_updates
                .into_iter()
                .chain(val.into_iter().map(Into::into))
                .collect(),
            ..self
        }
    }

    #[inline]
    #[must_use]
    pub fn build(self) -> Dispatcher<Client, Propagator, BackoffType> {
        Dispatcher {
            propagator: self.propagator,
            bots: self.bots,
            extensions: self.extensions,
            context: self.context,
            polling_timeout: self.polling_timeout,
            backoff: self.backoff,
            allowed_updates: self.allowed_updates,
        }
    }
}

impl<Client, Propagator, BackoffType> Clone for Builder<Client, Propagator, BackoffType>
where
    Propagator: Clone,
    Client: Clone,
    BackoffType: Clone,
{
    fn clone(&self) -> Self {
        Self {
            propagator: self.propagator.clone(),
            bots: self.bots.clone(),
            extensions: self.extensions.clone(),
            context: self.context.clone(),
            polling_timeout: self.polling_timeout,
            backoff: self.backoff.clone(),
            allowed_updates: self.allowed_updates.clone(),
        }
    }
}

impl<Client, Propagator, Backoff> Dispatcher<Client, Propagator, Backoff> {
    /// Main entry point for incoming updates.
    /// This method will propagate update to the main router.
    /// # Errors
    /// Returns an error when event propagation fails and no error handler handles the error,
    /// or when the propagation of the error event fails.
    #[instrument(skip_all, fields(update_id = update.update_id(), update_type))]
    pub async fn feed_update(
        &mut self,
        bot: Bot<Client>,
        update: Arc<Update>,
    ) -> Result<Response<Client>, EventErrorKind>
    where
        Client: Send + Sync + Clone + 'static,
        Propagator: PropagateEvent<Client>,
    {
        let update_type = UpdateType::from(update.as_ref());

        Span::current().record("update_type", field::display(&update_type));

        match self
            .propagator
            .propagate_event_with_error_handling(
                update_type,
                Request {
                    bot,
                    update,
                    context: self.context.clone(),
                    extensions: self.extensions.clone(),
                },
            )
            .await
        {
            Ok(response) => Ok(response),
            Err((err, _)) => Err(err),
        }
    }

    /// Start listening updates for the bot.
    /// [`Update`] is sent to the [`Sender`] channel.
    /// # Errors
    /// If sender channel is disconnected
    #[instrument(skip_all)]
    async fn listen_updates(
        bot: Bot<Client>,
        polling_timeout: Option<i64>,
        allowed_updates: Vec<Box<str>>,
        update_tx: mpsc::Sender<Update>,
        backoff: Backoff,
    ) -> mpsc::error::SendError<Update>
    where
        Client: Session,
        Backoff: backoff::backoff::Backoff + Clone,
    {
        event!(Level::TRACE, "Start listening updates");

        let mut method = GetUpdates::new()
            .limit(GET_UPDATES_SIZE)
            .timeout_option(polling_timeout)
            .allowed_updates(allowed_updates.clone());

        loop {
            let updates = match retry(backoff.clone(), || {
                let bot = &bot;
                let method = method.clone();

                async move {
                    match bot.send(method).await {
                        Ok(updates) => Ok(updates),
                        Err(err) => {
                            event!(Level::ERROR, %err, "Failed to fetch updates");
                            Err(backoff::Error::transient(err))
                        }
                    }
                }
            })
            .await
            {
                Ok(updates) => updates,
                Err(err) => {
                    event!(
                        Level::ERROR,
                        %err,
                        "Backoff exhausted its elapsed-time budget while fetching updates; restarting polling"
                    );
                    continue;
                }
            };

            let id = match updates.last() {
                Some(Either::Left(update)) => update.update_id(),
                Some(Either::Right(update)) => update.update_id,
                None => {
                    event!(Level::TRACE, "No updates received");
                    continue;
                }
            };

            method.offset = Some(id + 1);

            for update in updates {
                match update {
                    Either::Left(update) => {
                        if let Err(err) = update_tx.send(update).await {
                            return err;
                        }
                    }
                    Either::Right(update) => {
                        event!(
                            Level::ERROR,
                            update_id = update.update_id,
                            update = ?update.extra,
                            "Failed to parse update",
                        );
                    }
                }
            }
        }
    }

    /// Internal polling process.
    /// Start listening updates for the bot and propagate them to the main router.
    /// # Returns
    /// Guard just should be dropped to stop polling
    #[instrument(skip_all, fields(bot_id = bot.id))]
    fn polling(&self, bot: Bot<Client>) -> impl Drop
    where
        Client: Session + Clone + 'static,
        Propagator: PropagateEvent<Client> + Clone,
        Backoff: backoff::backoff::Backoff + Send + Sync + Clone + 'static,
    {
        let (signal_tx, signal_rx) = watch::channel(());
        let (update_tx, mut update_rx) = mpsc::channel(CHANNEL_UPDATES_SIZE);

        // `SecretString`'s `Debug` is redacted, so this logs the bot id without leaking the token.
        let bot_id = bot.id;

        tokio::spawn({
            let fut = Self::listen_updates(
                bot.clone(),
                self.polling_timeout,
                self.allowed_updates.clone(),
                update_tx,
                self.backoff.clone(),
            );

            async move {
                select! {
                    () = signal_tx.closed() => event!(Level::TRACE, "Select signal branch"),
                    _ = fut => event!(Level::TRACE, "Select future branch"),
                };
                event!(Level::WARN, "Graceful shutdown signal received");
            }
        });
        tokio::spawn({
            let dispatcher = self.clone();

            async move {
                while let Some(update) = update_rx.recv().await {
                    event!(
                        Level::TRACE,
                        update_id = update.update_id(),
                        "Received update from the listener"
                    );

                    let update = Arc::new(update);
                    let bot = bot.clone();
                    let mut dispatcher = dispatcher.clone();

                    tokio::spawn(async move { dispatcher.feed_update(bot, update).await });
                }
            }
        });

        event!(Level::INFO, bot_id, "Started");

        signal_rx
    }

    /// External polling process runner for multiple bots and emit startup and shutdown observers
    /// # Errors
    /// - If any startup observer returns error
    /// - If any shutdown observer returns error
    /// # Panics
    /// - If failed to register exit signal handlers
    /// - If bots is empty
    #[inline]
    #[must_use]
    pub fn run_polling(self) -> ServePolling<Client, Propagator, Backoff>
    where
        Client: Session + Clone + 'static,
        Propagator: PropagateEvent<Client> + 'static,
        Backoff: backoff::backoff::Backoff + Send + Sync + Clone + 'static,
    {
        assert!(
            !self.bots.is_empty(),
            "You must add at least one bot to the dispatcher",
        );

        ServePolling::new(self)
    }

    /// External process runner for emit startup and shutdown observers
    /// # Warning
    /// This method doesn't start polling, you must call [`Dispatcher::run_polling`] method to start polling.
    ///
    /// Can be used for cases when you need to run startup and shutdown observers without polling, for example, for webhooks
    /// # Errors
    /// - If any startup observer returns error
    /// - If any shutdown observer returns error
    /// # Panics
    /// - If failed to register exit signal handlers
    #[inline]
    #[must_use]
    pub fn run_no_polling(self) -> Serve<Client, Propagator, Backoff>
    where
        Propagator: PropagateEvent<Client> + 'static,
    {
        Serve::new(self)
    }
}

/// Long polling, returned by [`Dispatcher::run_polling`].
pub struct ServePolling<Client, Propagator, BackoffType> {
    dispatcher: Dispatcher<Client, Propagator, BackoffType>,
}

impl<Client, Propagator, BackoffType> ServePolling<Client, Propagator, BackoffType> {
    #[inline]
    #[must_use]
    pub const fn new(dispatcher: Dispatcher<Client, Propagator, BackoffType>) -> Self {
        Self {
            dispatcher,
        }
    }

    #[inline]
    #[must_use]
    /// Stops the polling when the given signal resolves, after the startup and shutdown events
    /// have been emitted.
    ///
    /// # Arguments
    /// * `signal` - Future the polling waits for, the same one
    ///   [`shutdown_signal`](crate::utils::signal::shutdown_signal) returns.
    pub fn with_graceful_shutdown<Signal>(
        self,
        signal: Signal,
    ) -> ServePollingWithGracefulShutdown<Client, Propagator, BackoffType, Signal>
    where
        Signal: Future + Send + 'static,
        Signal::Output: Send,
    {
        ServePollingWithGracefulShutdown::new(self.dispatcher, signal)
    }
}

impl<Client, Propagator, BackoffType> IntoFuture for ServePolling<Client, Propagator, BackoffType>
where
    Client: Session + Clone + 'static,
    Propagator: PropagateEvent<Client>,
    BackoffType: backoff::backoff::Backoff + Send + Sync + Clone + 'static,
{
    type IntoFuture = BoxFuture<'static, Self::Output>;
    type Output = Result<(), HandlerError>;

    #[cfg(feature = "default-signal")]
    fn into_future(self) -> Self::IntoFuture {
        use crate::utils::shutdown_signal;

        self.with_graceful_shutdown(shutdown_signal()).into_future()
    }

    #[cfg(not(feature = "default-signal"))]
    fn into_future(self) -> Self::IntoFuture {
        if self.dispatcher.propagator.shutdown_handlers_len() != 0 {
            event!(
                // I'm use target instead of name here because: https://github.com/tokio-rs/tracing/discussions/1587#discussioncomment-1370883
                target: "telers:dispatcher:into_future",
                Level::WARN,
                "Shutdown observer can't be called without graceful shutdow. \
                You can off this log by `telers:dispatcher:into_future=off`.",
            );
        }

        self.with_graceful_shutdown(std::future::pending::<Self::Output>())
            .into_future()
    }
}

/// Long polling that stops on a signal, returned by [`ServePolling::with_graceful_shutdown`].
pub struct ServePollingWithGracefulShutdown<Client, Propagator, BackoffType, Signal> {
    dispatcher: Dispatcher<Client, Propagator, BackoffType>,
    signal: Signal,
}

impl<Client, Propagator, BackoffType, Signal>
    ServePollingWithGracefulShutdown<Client, Propagator, BackoffType, Signal>
{
    #[inline]
    #[must_use]
    pub const fn new(
        dispatcher: Dispatcher<Client, Propagator, BackoffType>,
        signal: Signal,
    ) -> Self {
        Self {
            dispatcher,
            signal,
        }
    }
}

impl<Client, Propagator, BackoffType, Signal> IntoFuture
    for ServePollingWithGracefulShutdown<Client, Propagator, BackoffType, Signal>
where
    Client: Session + Clone + 'static,
    Signal: Future + Send + 'static,
    Signal::Output: Send,
    Propagator: PropagateEvent<Client>,
    BackoffType: backoff::backoff::Backoff + Send + Sync + Clone + 'static,
{
    type IntoFuture = BoxFuture<'static, Self::Output>;
    type Output = Result<(), HandlerError>;

    fn into_future(mut self) -> Self::IntoFuture {
        Box::pin(async move {
            self.dispatcher.propagator.emit_startup().await?;

            let mut pollings = Vec::with_capacity(self.dispatcher.bots.len());
            for bot in self.dispatcher.bots.clone() {
                pollings.push(self.dispatcher.polling(bot));
            }

            self.signal.await;

            self.dispatcher.propagator.emit_shutdown().await?;
            Ok(())
        })
    }
}

/// A dispatcher without polling, returned by [`Dispatcher::run_no_polling`].
///
/// Polling has to be driven by the caller, usually with a web server.
pub struct Serve<Client, Propagator, BackoffType> {
    dispatcher: Dispatcher<Client, Propagator, BackoffType>,
}

impl<Client, Propagator, BackoffType> Serve<Client, Propagator, BackoffType> {
    #[inline]
    #[must_use]
    pub const fn new(dispatcher: Dispatcher<Client, Propagator, BackoffType>) -> Self {
        Self {
            dispatcher,
        }
    }

    #[inline]
    #[must_use]
    /// Stops the dispatcher when the given signal resolves.
    ///
    /// # Arguments
    /// * `signal` - Future the dispatcher waits for.
    pub fn with_graceful_shutdown<Signal>(
        self,
        signal: Signal,
    ) -> ServeWithGracefulShutdown<Client, Propagator, BackoffType, Signal>
    where
        Signal: Future + Send + 'static,
        Signal::Output: Send,
    {
        ServeWithGracefulShutdown::new(self.dispatcher, signal)
    }
}

impl<Client, Propagator, BackoffType> IntoFuture for Serve<Client, Propagator, BackoffType>
where
    Propagator: PropagateEvent<Client>,
{
    type IntoFuture = BoxFuture<'static, Self::Output>;
    type Output = Result<(), HandlerError>;

    #[cfg(feature = "default-signal")]
    fn into_future(self) -> Self::IntoFuture {
        use crate::utils::shutdown_signal;

        self.with_graceful_shutdown(shutdown_signal()).into_future()
    }

    #[cfg(not(feature = "default-signal"))]
    fn into_future(self) -> Self::IntoFuture {
        if self.dispatcher.propagator.shutdown_handlers_len() != 0 {
            event!(
                // I'm use target instead of name here because: https://github.com/tokio-rs/tracing/discussions/1587#discussioncomment-1370883
                target: "telers:dispatcher:into_future",
                Level::WARN,
                "Shutdown observer can't be called without graceful shutdow. \
                You can off this log by `telers:dispatcher:into_future=off`.",
            );
        }

        self.with_graceful_shutdown(std::future::pending::<Self::Output>())
            .into_future()
    }
}

/// A dispatcher without polling that stops on a signal, returned by
/// [`Serve::with_graceful_shutdown`].
pub struct ServeWithGracefulShutdown<Client, Propagator, BackoffType, Signal> {
    dispatcher: Dispatcher<Client, Propagator, BackoffType>,
    signal: Signal,
}

impl<Client, Propagator, BackoffType, Signal>
    ServeWithGracefulShutdown<Client, Propagator, BackoffType, Signal>
{
    #[inline]
    #[must_use]
    pub const fn new(
        dispatcher: Dispatcher<Client, Propagator, BackoffType>,
        signal: Signal,
    ) -> Self {
        Self {
            dispatcher,
            signal,
        }
    }
}

impl<Client, Propagator, BackoffType, Signal> IntoFuture
    for ServeWithGracefulShutdown<Client, Propagator, BackoffType, Signal>
where
    Signal: Future + Send + 'static,
    Signal::Output: Send,
    Propagator: PropagateEvent<Client>,
{
    type IntoFuture = BoxFuture<'static, Self::Output>;
    type Output = Result<(), HandlerError>;

    fn into_future(mut self) -> Self::IntoFuture {
        Box::pin(async move {
            self.dispatcher.propagator.emit_startup().await?;

            self.signal.await;

            self.dispatcher.propagator.emit_shutdown().await?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::Reqwest,
        event::{
            bases::{EventReturn, PropagateEventResult},
            telegram::Handler,
        },
        methods::TelegramMethod as _,
        middlewares::{InnerNext, OuterNext},
        router::Router,
        serialization::{as_array, json, to_value},
        types::{Chat, ChatPrivate, Message, MessageText, UpdateGuestMessage, UpdateMessage, User},
    };

    use std::convert::Infallible;
    use tokio;

    #[tokio::test]
    async fn test_from_router() {
        let bot = Bot::new("123:token");
        let router = Router::new("main").include(Router::new("child").on_message(|observer| {
            observer.register(Handler::new(
                |message: Message, context: Context| async move {
                    assert_eq!(message.message_id(), 21);
                    assert_eq!(context.get::<Chat>("event_chat").unwrap().id(), 42);
                    EventReturn::Finish
                },
            ))
        }));
        let mut dispatcher = Dispatcher::from_router(bot.clone(), router);

        assert_eq!(dispatcher.bots.len(), 1);
        assert_eq!(dispatcher.bots[0].id, 123);
        assert_eq!(dispatcher.allowed_updates.len(), 1);
        assert_eq!(dispatcher.allowed_updates[0].as_ref(), "message");

        let update = Arc::new(Update::Message(UpdateMessage::new(
            0,
            MessageText::new(21, 0, ChatPrivate::new(42), "Hello!"),
        )));
        let response = dispatcher.feed_update(bot, update).await.unwrap();
        let PropagateEventResult::Handled(handler_response) = response.propagate_result else {
            panic!("The child handler should handle the update");
        };
        assert_eq!(handler_response.result.unwrap(), EventReturn::Finish);
    }

    #[test]
    fn test_from_router_resolves_update_types() {
        let router = Router::new("main")
            .on_update(|observer| {
                observer.register_outer_middleware(|request: Request, next: OuterNext| async move {
                    next(request).await
                })
            })
            .on_error(|observer| observer.register(Handler::new(|| async { EventReturn::Finish })))
            .on_message(|observer| {
                observer.register(Handler::new(|| async { EventReturn::Finish }))
            })
            .include(
                Router::new("child")
                    .on_message(|observer| {
                        observer.register(Handler::new(|| async { EventReturn::Finish }))
                    })
                    .on_chat_member(|observer| {
                        observer.register(Handler::new(|| async { EventReturn::Finish }))
                    })
                    .include(Router::new("grandchild").on_callback_query(|observer| {
                        observer.register(Handler::new(|| async { EventReturn::Finish }))
                    })),
            );
        let dispatcher = Dispatcher::from_router(Bot::<Reqwest>::default(), router);
        let allowed_updates = dispatcher
            .allowed_updates
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<&str>>();

        assert_eq!(allowed_updates.len(), 3);
        assert!(allowed_updates.contains(&"message"));
        assert!(allowed_updates.contains(&"chat_member"));
        assert!(allowed_updates.contains(&"callback_query"));
    }

    #[test]
    fn test_from_router_with_update_handler() {
        let router = Router::new("main").include(Router::new("child").on_update(|observer| {
            observer.register(Handler::new(|| async { EventReturn::Finish }))
        }));
        let dispatcher = Dispatcher::from_router(Bot::<Reqwest>::default(), router);
        let method = GetUpdates::new().allowed_updates(dispatcher.allowed_updates);
        let value = to_value(&method).unwrap();
        let allowed_updates = as_array(&value["allowed_updates"]).unwrap();

        assert_eq!(allowed_updates.len(), UpdateType::all().len());
        for update_type in UpdateType::all() {
            assert!(allowed_updates.contains(&json!(update_type.as_ref())));
        }
    }

    #[test]
    fn test_from_router_with_custom_client() {
        struct CustomClient;

        let bot = Bot::with_client("123:token", CustomClient);
        let router = Router::new("main").on_message(|observer| {
            observer.register(Handler::new(|| async { EventReturn::Finish }))
        });
        let dispatcher = Dispatcher::from_router(bot, router);

        assert_eq!(dispatcher.bots.len(), 1);
        assert_eq!(dispatcher.bots[0].id, 123);
        assert_eq!(dispatcher.allowed_updates.len(), 1);
        assert_eq!(dispatcher.allowed_updates[0].as_ref(), "message");
    }

    #[tokio::test]
    async fn test_feed_update() {
        let bot = Bot::<Reqwest>::default();
        let update = Arc::new(Update::Message(UpdateMessage::new(
            0,
            MessageText::new(0, 0, ChatPrivate::new(0), ""),
        )));

        let router = Router::new("main");
        let mut dispatcher = Dispatcher::builder()
            .main_router(router.configure_default())
            .build();

        let response = dispatcher
            .feed_update(bot.clone(), update.clone())
            .await
            .unwrap();

        // Event shouldn't be handled, because there is no any handler registered
        match response.propagate_result {
            PropagateEventResult::Unhandled => {}
            _ => panic!("Unexpected result"),
        }

        let router = Router::new("main").on_message(|observer| {
            observer.register(Handler::new(|| async {
                Ok::<_, Infallible>(EventReturn::Finish)
            }))
        });

        let mut dispatcher = Dispatcher::builder()
            .main_router(router.configure_default())
            .build();

        let response = dispatcher.feed_update(bot.clone(), update).await.unwrap();

        // Event should be handled
        match response.propagate_result {
            PropagateEventResult::Handled(_) => {}
            _ => panic!("Unexpected result"),
        }
    }

    #[test]
    fn test_guest_message_subscription_resolves_child_handler() {
        let router = Router::<Reqwest>::new("main").include(Router::new("guest").on_guest_message(
            |observer| observer.register(Handler::new(|| async { EventReturn::Finish })),
        ));
        let allowed_updates = router.resolve_used_update_types();
        assert_eq!(allowed_updates.len(), 1);
        assert!(allowed_updates.contains("guest_message"));

        let dispatcher = Dispatcher::builder()
            .allowed_updates(allowed_updates)
            .main_router(router.configure_default())
            .build();
        assert_eq!(dispatcher.allowed_updates.len(), 1);
        assert_eq!(dispatcher.allowed_updates[0].as_ref(), "guest_message");
        let method = GetUpdates::new().allowed_updates(dispatcher.allowed_updates);
        assert_eq!(
            to_value(&method).unwrap(),
            json!({"allowed_updates": ["guest_message"]})
        );
    }

    #[tokio::test]
    async fn test_guest_message_polling_response_dispatches_to_child_handler() {
        let content = r#"{
            "ok": true,
            "result": [{
                "update_id": 123,
                "guest_message": {
                    "message_id": 42,
                    "date": 1778198400,
                    "chat": {"id": -100123, "type": "supergroup", "title": "Guest chat"},
                    "from": {"id": 456, "is_bot": false, "first_name": "Guest"},
                    "text": "@guest_bot Hello 👋",
                    "guest_query_id": "9223372036854775806"
                }
            }]
        }"#;
        let updates = GetUpdates::build_response(content).unwrap().result.unwrap();
        assert_eq!(updates.len(), 1);
        let Either::Left(update) = updates.into_vec().pop().unwrap() else {
            panic!("The guest update should not fall back to UpdateUnparsed");
        };
        assert_eq!(UpdateType::from(&update), UpdateType::GuestMessage);

        let router = Router::new("main")
            .on_update(|observer| {
                observer.register_outer_middleware(
                    |mut request: Request, next: OuterNext| async move {
                        request.context.insert("outer", true);
                        next(request).await
                    },
                )
            })
            .on_guest_message(|observer| {
                observer.register_inner_middleware(
                    |mut request: Request, next: InnerNext| async move {
                        request.context.insert("inner", true);
                        let mut response = next(request).await?;
                        response.request.context.insert("cleanup", true);
                        Ok(response)
                    },
                )
            })
            .on_message(|observer| {
                observer.register(Handler::new(|| async { EventReturn::Cancel }))
            })
            .include(Router::new("guest").on_guest_message(|observer| {
                observer.register(Handler::new(
                    |update: UpdateGuestMessage, message: Message, context: Context| async move {
                        assert_eq!(update.update_id, 123);
                        assert_eq!(message.message_id(), 42);
                        assert_eq!(message.guest_query_id(), Some("9223372036854775806"));
                        assert_eq!(message.text(), Some("@guest_bot Hello 👋"));
                        assert_eq!(context.get::<User>("event_user").unwrap().id, 456);
                        assert_eq!(context.get::<Chat>("event_chat").unwrap().id(), -100_123);
                        assert_eq!(context.get::<bool>("outer"), Some(&true));
                        assert_eq!(context.get::<bool>("inner"), Some(&true));
                        EventReturn::Finish
                    },
                ))
            }));
        let mut dispatcher = Dispatcher::builder()
            .main_router(router.configure_default())
            .build();
        let response = dispatcher
            .feed_update(Bot::<Reqwest>::default(), Arc::new(update))
            .await
            .unwrap();
        let PropagateEventResult::Handled(handler_response) = response.propagate_result else {
            panic!("The child guest handler should handle the update");
        };
        assert_eq!(handler_response.result.unwrap(), EventReturn::Finish);
        assert_eq!(response.request.context.get::<bool>("cleanup"), Some(&true));
    }

    #[derive(Clone)]
    struct Test1;

    #[derive(Clone)]
    struct Test2;

    #[derive(Clone)]
    struct Test3;

    #[test]
    fn test_builder() {
        let bot = Bot::<Reqwest>::default();

        let dispatcher = Dispatcher::builder()
            .main_router(Router::new("main").configure_default())
            .bot(bot.clone())
            .bots([bot])
            .extension(Test1)
            .extension(Test2)
            .extensions_extend({
                let mut extensions = Extensions::new();
                extensions.insert(Test3);
                extensions
            })
            .context("1", Test1)
            .context("2", Test2)
            .context_extend({
                let mut context = Context::new();
                context.insert("3", Test3);
                context
            })
            .polling_timeout(123)
            .allowed_update(UpdateType::Message)
            .allowed_updates([UpdateType::InlineQuery, UpdateType::ChosenInlineResult])
            .build();

        assert_eq!(dispatcher.bots.len(), 2);
        assert_eq!(dispatcher.extensions.len(), 3);
        assert_eq!(dispatcher.context.len(), 3);
        assert_eq!(dispatcher.polling_timeout, Some(123));
        assert_eq!(dispatcher.allowed_updates.len(), 3);
    }
}
