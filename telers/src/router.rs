//! Route updates to handlers in registration order.
//!
//! Use [`Router::on_message`] for new messages, [`Router::on_callback_query`]
//! for inline button clicks, or another `on_*` method for the update you need.
//! Each one configures an [observer](crate::event::telegram::Observer).
//! The handler's [arguments](crate::extractor) select the data it receives.
//!
//! # Put specific handlers first
//!
//! A handler returning `Ok(())` finishes routing. Put a fallback **last** so
//! it only sees messages that earlier handlers leave unhandled.
//!
//! ```rust
//! use telers::{filters::Command, prelude::*};
//!
//! async fn ping(bot: Bot, message: Message) -> HandlerResult<()> {
//!     bot.send(message.reply("Pong!")).await?;
//!     Ok(())
//! }
//!
//! async fn help(bot: Bot, message: Message) -> HandlerResult<()> {
//!     bot.send(message.answer("Try /ping")).await?;
//!     Ok(())
//! }
//!
//! let router: Router = Router::new("main").on_message(|observer| {
//!     observer
//!         .register(Handler::new(ping).filter(Command::one("ping")))
//!         .register(Handler::new(help))
//! });
//! ```
//!
//! # How routing works
//!
//! 1. The router runs its [`on_update`](Router::on_update) observer first.
//!    A handler that finishes here consumes the update before `on_message` or
//!    any other event-specific observer can see it.
//! 2. The event-specific observer checks its common [filters](crate::filters),
//!    then each handler's filters. A failed match skips that handler.
//! 3. If the event is still unhandled, the router tries its [child routers](Router::include_router)
//!    in order. A fallback on the parent can therefore hide every child.
//!
//! To control what runs next, return [`HandlerResult`](crate::event::telegram::HandlerResult)
//! with an [`EventReturn`](crate::event::EventReturn).
//!
//! | Return | Effect |
//! | --- | --- |
//! | [`finish_event()`](crate::event::finish_event) | Stop routing, like `Ok(())` in `HandlerResult<()>`. |
//! | [`skip_event()`](crate::event::skip_event) | Try the next handler and its filters. |
//! | [`cancel_event()`](crate::event::cancel_event) | Skip this observer and its subtree. The parent can try the next child. |
//!
//! Rejecting an observer's common filter has the same routing effect as cancelling.
//! On the special `on_update` observer, both still allow event-specific routing.
//!
//! # Nested routers
//!
//! Group related handlers into a router, then attach it with [`Router::include_router`].
//! Parent [inner middleware](crate::middlewares) runs before the child's for the
//! same observer. Changes to the request in an unhandled child stay in that branch.
//!
//! ```rust
//! use telers::prelude::*;
//!
//! async fn confirm(bot: Bot, query: CallbackQuery) -> HandlerResult<()> {
//!     bot.send(query.answer().text("Confirmed")).await?;
//!     Ok(())
//! }
//!
//! let orders: Router =
//!     Router::new("orders").on_callback_query(|o| o.register(Handler::new(confirm)));
//! let router = Router::new("main").include_router(orders);
//! assert!(router
//!     .resolve_used_update_types()
//!     .contains("callback_query"));
//! ```
//!
//! # Error handling
//!
//! [`Router::on_error`] receives failures from filters, middleware, argument
//! extraction and handlers. Routing starts at the main router after outer
//! middleware cleanup, with the original update and the error available together.
//!
//! Pair [`ErrorType<E>`](crate::filters::ErrorType) with
//! [`EventError<E>`](crate::errors::EventError) for a specific error.
//! Take [`EventErrorKind`] to handle any error.
//!
//! ```rust
//! use telers::{
//!     errors::{EventError, EventErrorKind},
//!     filters::ErrorType,
//!     prelude::*,
//!     CommandArgsError,
//! };
//!
//! async fn bad_args(
//!     bot: Bot,
//!     message: Message,
//!     EventError(err): EventError<CommandArgsError>,
//! ) -> HandlerResult<()> {
//!     bot.send(message.reply(err.to_string())).await?;
//!     Ok(())
//! }
//!
//! let router: Router = Router::new("main").on_error(|observer| {
//!     observer
//!         .register(Handler::new(bad_args).filter(ErrorType::<CommandArgsError>::new()))
//!         .register(Handler::new(|err: EventErrorKind| async move {
//!             eprintln!("{err}")
//!         }))
//! });
//! ```
//!
//! Finishing an error handler replaces the failed result. An unhandled error
//! keeps its original result. Errors from error handlers are never routed again.
//!
//! # Startup and shutdown
//!
//! Use [simple handlers](crate::event::simple) for lifecycle events.
//! Supply their arguments at registration. They run in order, parent before
//! children, and stop on the first error. See [shutdown signals](crate::dispatcher#startup-and-shutdown).
//!
//! ```rust
//! use telers::{
//!     event::simple::{Handler, HandlerResult},
//!     Router,
//! };
//!
//! async fn log_status(status: &str) -> HandlerResult {
//!     println!("{status}");
//!     Ok(())
//! }
//!
//! let router: Router = Router::new("main")
//!     .on_startup(|o| o.register(Handler::new(log_status, ("Starting",))))
//!     .on_shutdown(|o| o.register(Handler::new(log_status, ("Stopping",))));
//! ```
//!
//! # Routing diagnostics
//!
//! Enable `telers::routing=trace` in your tracing subscriber to see router
//! and observer names, handler outcomes, rejected filters and middleware that
//! stops processing. `next_started=false` means the middleware did not call its continuation.

use crate::{
    client::Reqwest,
    enums::{
        telegram_observer_type::with_telegram_observer_variants, TelegramObserverType, UpdateType,
    },
    errors::EventErrorKind,
    event::{
        bases::PropagateEventResult,
        service::Service as _,
        simple::{HandlerResult as SimpleHandlerResult, Observer as SimpleObserver},
        telegram::{HandlerResponse, Observer as TelegramObserver},
    },
    middlewares::{
        inner::{
            boxed_middleware_factory as boxed_inner_middleware_factory,
            BoxedCloneMiddlewareService as BoxedCloneInnerMiddlewareService,
            Logging as LoggingMiddleware,
        },
        outer::{
            boxed_middleware_factory as boxed_outer_middleware_factory,
            BoxedCloneMiddlewareService as BoxedCloneOuterMiddlewareService,
            UserContext as UserContextMiddleware,
        },
        InnerMiddleware, OuterMiddleware,
    },
    Request,
};

mod propagation;

pub(crate) use propagation::{routing_event, RoutingContext};

#[cfg(test)]
mod outer_tests;

use paste::paste;
use std::{
    collections::HashSet,
    fmt::{self, Debug, Formatter},
    future::Future,
    pin::Pin,
    sync::Arc,
};
use tracing::{event, instrument, Level};

/// Result of propagating an event through a router: the request as it was after the outer
/// middleware chain finished, together with how the propagation ended.
///
/// [`PropagateEventResult::Handled`] carries the response of the handler that ran,
/// [`PropagateEventResult::Rejected`] means a common filter or
/// [`EventReturn::Cancel`](crate::event::EventReturn::Cancel) stopped the propagation, and
/// [`PropagateEventResult::Unhandled`] means no handler matched.
pub struct Response<Client> {
    /// Request after routing and outer middleware cleanup.
    /// Modify this request during outer cleanup. Public propagation copies it into
    /// the nested handler response, if any, after the outer chain completes.
    pub request: Request<Client>,
    pub propagate_result: PropagateEventResult<Client>,
}

impl<Client> Response<Client> {
    #[inline]
    #[must_use]
    pub fn new(request: Request<Client>, propagate_result: PropagateEventResult<Client>) -> Self {
        Self {
            request,
            propagate_result,
        }
    }
}

impl<Client> fmt::Debug for Response<Client> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("request", &self.request)
            .field("propagate_result", &self.propagate_result)
            .finish()
    }
}

/// Routing of an event through a router: its update observer, the observer of every update type,
/// the `error` observer and all sub routers.
///
/// The [`Dispatcher`](crate::Dispatcher) propagates every incoming update through these methods,
/// so implementing them is what turns a router into something the dispatcher can run.
pub trait PropagateEvent<Client>: Clone + Send + Sync + 'static {
    /// Propagate event
    /// # Errors
    /// - If any outer middleware returns error
    /// - If any inner middleware returns error
    /// - If any handler returns error. Probably it's error to extract args to handler
    ///
    /// The result retains the request after outer middleware cleanup.
    fn propagate_event(
        &mut self,
        update_type: UpdateType,
        request: Request<Client>,
    ) -> impl Future<Output = Result<Response<Client>, (EventErrorKind, Request<Client>)>> + Send
    where
        Client: Send + Sync + Clone;

    /// Propagate update event
    /// # Notes
    /// This calls the special event observer that used to handle all telegram events.
    /// Direct calls run only this router's update observer and its outer middleware chain.
    /// During [`Self::propagate_event`], that chain also surrounds subsequent typed and child routing.
    /// # Errors
    /// - If any outer middleware returns error
    /// - If any inner middleware returns error
    /// - If any handler returns error. Probably it's error to extract args to handler
    ///
    /// The result retains the request after outer middleware cleanup.
    fn propagate_update_event(
        &mut self,
        request: Request<Client>,
    ) -> impl Future<Output = Result<Response<Client>, (EventErrorKind, Request<Client>)>> + Send
    where
        Client: Send + Sync + Clone;

    /// Propagate error event
    /// # Notes
    /// This calls the `error` observer of the router and its sub routers.
    /// The error must be put to [`Extensions`](crate::Extensions) of the request before the call,
    /// so filters, middlewares and handlers of the observer can get it,
    /// see [`PropagateEvent::propagate_event_with_error_handling`].
    /// # Errors
    /// - If any outer middleware returns error
    /// - If any inner middleware returns error
    /// - If any handler returns error. Probably it's error to extract args to handler
    ///
    /// The result retains the request after outer middleware cleanup.
    fn propagate_error_event(
        &mut self,
        request: Request<Client>,
    ) -> impl Future<Output = Result<Response<Client>, (EventErrorKind, Request<Client>)>> + Send
    where
        Client: Send + Sync + Clone;

    /// Propagate event and, if the propagation fails, propagate the error event
    /// # Notes
    /// This is what the [`Dispatcher`](crate::Dispatcher) calls for every update.
    /// A failed propagation has two shapes: a handled response carrying a handler error,
    /// or an extraction, filter or middleware error paired with its request.
    /// Both carry the request after outer middleware cleanup, and the error event is propagated with it.
    /// If a handler of the `error` observer finishes, its response replaces the failed one,
    /// otherwise the result of the propagation stays as it was.
    /// # Errors
    /// - If event propagation fails and no error handler handles the error
    /// - If the propagation of the error event fails
    fn propagate_event_with_error_handling(
        &mut self,
        update_type: UpdateType,
        request: Request<Client>,
    ) -> impl Future<Output = Result<Response<Client>, (EventErrorKind, Request<Client>)>> + Send
    where
        Client: Send + Sync + Clone,
    {
        async move {
            let result = self.propagate_event(update_type, request).await;

            let (mut request, err) = match &result {
                Ok(Response {
                    propagate_result:
                        PropagateEventResult::Handled(HandlerResponse {
                            request,
                            result: Err(err),
                        }),
                    ..
                }) => (request.clone(), EventErrorKind::Handler(err.clone())),
                Err((err, request)) => (request.clone(), err.clone()),
                Ok(_) => return result,
            };

            event!(Level::DEBUG, error = %err, "Propagate error event");

            request.extensions.insert(err);

            match self.propagate_error_event(request).await? {
                // If the error handled, then the response of the error handler replaces the failed one
                response @ Response {
                    propagate_result: PropagateEventResult::Handled(_),
                    ..
                } => Ok(response),
                // If the error unhandled, then the result stays as it was
                Response {
                    propagate_result:
                        PropagateEventResult::Unhandled | PropagateEventResult::Rejected,
                    ..
                } => result,
            }
        }
    }

    /// Emit startup events
    /// # Errors
    /// If any startup observer returns error
    fn emit_startup(&mut self) -> impl Future<Output = SimpleHandlerResult> + Send;

    fn startup_handlers_len(&self) -> usize;

    /// Emit shutdown events
    /// # Errors
    /// If any shutdown observer returns error
    fn emit_shutdown(&mut self) -> impl Future<Output = SimpleHandlerResult> + Send;

    fn shutdown_handlers_len(&self) -> usize;
}

macro_rules! define_router_struct {
    ($(($variant:ident, $observer:ident)),+ $(,)?) => {
        /// Group handlers by event type and combine them into a [routing tree](crate::router).
        ///
        /// Register specific handlers before fallbacks. Pass this router to
        /// [`Dispatcher::from_router`](crate::Dispatcher::from_router) for polling,
        /// or use [`configure_default`](Self::configure_default) with a custom dispatcher.
        ///
        /// ```rust
        /// use telers::prelude::*;
        ///
        /// async fn greet(bot: Bot, message: Message) -> HandlerResult<()> {
        ///     bot.send(message.answer("Welcome!")).await?;
        ///     Ok(())
        /// }
        ///
        /// let router: Router = Router::new("main")
        ///     .on_message(|o| o.register(Handler::new(greet)));
        /// ```
        pub struct Router<Client = Reqwest> {
            name: &'static str,
            sub_routers: Vec<Router<Client>>,

            $(
                $observer: TelegramObserver<Client>,
            )+

            startup: SimpleObserver,
            shutdown: SimpleObserver,
        }
    };
}
with_telegram_observer_variants!(define_router_struct);

macro_rules! router_constructor {
    ($name:expr, $(($variant:ident, $observer:ident)),+ $(,)?) => {
        Self {
            name: $name,
            sub_routers: vec![],
            $(
                $observer: TelegramObserver::new(stringify!($observer)),
            )+
            startup: SimpleObserver::new("startup"),
            shutdown: SimpleObserver::new("shutdown"),
        }
    };
}

macro_rules! impl_router_on_methods {
    ($(($variant:ident, $observer:ident)),+ $(,)?) => {
        $(
            paste! {
                #[doc = concat!("Configure `", stringify!($observer), "` observer in builder style")]
                #[must_use]
                pub fn [<on_ $observer>]<F>(mut self, configure: F) -> Self
                where
                    F: FnOnce(TelegramObserver<Client>) -> TelegramObserver<Client>,
                {
                    self.$observer = configure(self.$observer);
                    self
                }
            }
        )+

        /// Apply the same observer configurator for every Telegram observer (including `update` and `error`).
        /// # Notes
        /// An outer middleware registered here may run for both the `update` and event-specific
        /// observers, and for the `error` observer if propagation fails. Use `on_update` or
        /// `on_<update type>` instead when it should run once.
        #[must_use]
        pub fn on_all<F>(mut self, mut configure: F) -> Self
        where
            F: FnMut(TelegramObserver<Client>) -> TelegramObserver<Client>,
        {
            $(
                self.$observer = configure(self.$observer);
            )+
            self
        }

        /// Configure startup observer in builder style.
        #[must_use]
        pub fn on_startup<F>(mut self, configure: F) -> Self
        where
            F: FnOnce(SimpleObserver) -> SimpleObserver,
        {
            self.startup = configure(self.startup);
            self
        }

        /// Configure shutdown observer in builder style.
        #[must_use]
        pub fn on_shutdown<F>(mut self, configure: F) -> Self
        where
            F: FnOnce(SimpleObserver) -> SimpleObserver,
        {
            self.shutdown = configure(self.shutdown);
            self
        }
    };
}

macro_rules! observer_refs_array {
    (ref, $ty:ident, $(($variant:ident, $observer:ident)),+ $(,)?) => {
        [
            $(
                &$ty.$observer,
            )+
        ]
    };
    (mut, $ty:ident, $(($variant:ident, $observer:ident)),+ $(,)?) => {
        [
            $(
                &mut $ty.$observer,
            )+
        ]
    };
}

impl<Client> Router<Client>
where
    Client: Send + Sync + 'static,
{
    with_telegram_observer_variants!(impl_router_on_methods);

    /// Register an outer middleware on the `update` observer.
    /// # Notes
    /// Shortcut for [`Router::on_update`] with [`TelegramObserver::register_outer_middleware`],
    /// so a middleware that has to see every update is registered with one call.
    #[inline]
    #[must_use]
    pub fn on_update_middleware(self, middleware: impl OuterMiddleware<Client>) -> Self {
        self.on_update(|observer| observer.register_outer_middleware(middleware))
    }

    /// # Arguments
    /// * `name` - Name of the router. It can be used for logging and debugging and code clarity.
    #[must_use]
    #[rustfmt::skip]
    pub fn new(name: &'static str) -> Self {
        with_telegram_observer_variants!(router_constructor, name)
    }

    /// Include a router to the current router as sub router
    /// # Notes
    /// Inner middlewares of this router will be registered to the sub router and its sub routers
    /// in the order of registration. Parent middlewares registers on the top of the stack,
    /// so parent middlewares calls before.
    #[must_use]
    pub fn include_router(mut self, router: impl Into<Router<Client>>) -> Self {
        self.sub_routers.push(router.into());
        self
    }

    /// Include a router to the current router as sub router
    /// # Notes
    /// Inner middlewares of this router will be registered to the sub router and its sub routers
    /// in the order of registration. Parent middlewares registers on the top of the stack,
    /// so parent middlewares calls before.
    ///
    /// Alias to [`Router::include_router`] method
    #[inline]
    #[must_use]
    pub fn include(self, router: impl Into<Router<Client>>) -> Self {
        self.include_router(router)
    }
}

impl<Client> Router<Client> {
    #[must_use]
    const fn telegram_observers(
        &self,
    ) -> [&TelegramObserver<Client>; TelegramObserverType::all().len()] {
        with_telegram_observer_variants!(observer_refs_array, ref, self)
    }

    #[inline]
    #[must_use]
    #[cfg(test)]
    const fn event_observers(&self) -> [&SimpleObserver; 2] {
        [&self.startup, &self.shutdown]
    }

    /// Resolve update types with handlers in this router and its sub routers, excluding the skip list.
    ///
    /// An [`Self::on_update`] handler selects all supported update types.
    /// Observers without handlers and the `error` observer do not add subscriptions.
    #[must_use]
    pub fn resolve_used_update_types_with_skip(
        &self,
        skip_update_types: impl IntoIterator<Item = &'static str>,
    ) -> HashSet<&'static str> {
        let skip_update_types = skip_update_types.into_iter().collect::<HashSet<_>>();
        if !self.update.handlers.is_empty() {
            return UpdateType::all()
                .into_iter()
                .map(Into::<&'static str>::into)
                .filter(|update_type| !skip_update_types.contains(update_type))
                .collect();
        }
        let mut used_update_types = HashSet::new();

        for observer in self.telegram_observers() {
            if observer.handlers.is_empty() {
                continue;
            }
            // The `update` and `error` observers aren't update types
            if matches!(observer.event_name, "update" | "error") {
                continue;
            }
            if skip_update_types.contains(observer.event_name) {
                continue;
            }
            used_update_types.insert(observer.event_name);
        }
        for router in &self.sub_routers {
            used_update_types
                .extend(router.resolve_used_update_types_with_skip(skip_update_types.clone()));
        }

        used_update_types
    }

    /// Resolve update types with handlers in this router and its sub routers.
    /// An [`Self::on_update`] handler selects all supported update types.
    /// Observers without handlers and the `error` observer do not add subscriptions.
    #[inline]
    #[must_use]
    pub fn resolve_used_update_types(&self) -> HashSet<&'static str> {
        self.resolve_used_update_types_with_skip([])
    }
}

impl<Client> Router<Client> {
    /// Apply a [middleware configuration](Config) to this routing tree.
    ///
    /// Configured outer middleware wraps the root. Configured inner middleware
    /// runs on each router before any inner middleware registered on the observer.
    /// Child routers inherit their parent's inner middleware in registration order.
    ///
    /// For the built-in configuration, use [`Self::configure_default`].
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn configure(mut self, mut config: Config<Client>) -> Configured<Client> {
        macro_rules! register_inner_middlewares_to_sub_routers {
            ($(($variant:ident, $observer:ident)),+ $(,)?) => {
                $(
                    for sub_router in self.sub_routers.iter_mut() {
                        for (index, middleware) in self.$observer.inner_middlewares.middlewares.clone().into_iter().enumerate() {
                            sub_router.$observer.inner_middlewares.register_boxed_at_position(index, middleware);
                        }
                    }
                )+
            };
        }
        with_telegram_observer_variants!(register_inner_middlewares_to_sub_routers);

        macro_rules! register_middlewares_from_config {
            ($(($variant:ident, $observer:ident)),+ $(,)?) => {
                $(
                    for (index, middleware) in config.outer_middlewares.$observer.iter().enumerate() {
                        self.$observer.outer_middlewares.register_boxed_at_position(index, middleware.clone());
                    }
                    for (index, middleware) in config.inner_middlewares.$observer.iter().enumerate() {
                        self.$observer.inner_middlewares.register_boxed_at_position(index, middleware.clone());
                    }
                )+
            };
        }
        with_telegram_observer_variants!(register_middlewares_from_config);

        // We don't need to register config outer middlewares to sub routers
        config.outer_middlewares = OuterMiddlewaresConfig::new();

        macro_rules! router_constructor {
            ($(($variant:ident, $observer:ident)),+ $(,)?) => {
                Configured {
                    name: self.name,
                    sub_routers: self
                        .sub_routers
                        .into_iter()
                        .map(|router| router.configure(config.clone()))
                        .collect(),
                    $(
                        $observer: self.$observer,
                    )+
                    startup: self.startup,
                    shutdown: self.shutdown,
                }
            };
        }
        with_telegram_observer_variants!(router_constructor)
    }

    /// Enable [`UserContext`](crate::middlewares::outer::UserContext) for updates
    /// and [`Logging`](crate::middlewares::inner::Logging) for matched handlers.
    #[must_use]
    pub fn configure_default(self) -> Configured<Client>
    where
        Client: Send + Sync + 'static,
    {
        self.configure(Config::default())
    }
}

impl<Client> Debug for Router<Client> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Router")
            .field("router_name", &self.name)
            .field("sub_routers", &self.sub_routers)
            .finish_non_exhaustive()
    }
}

impl<Client> Default for Router<Client>
where
    Client: Send + Sync + 'static,
{
    fn default() -> Self {
        Self::new("default")
    }
}

impl<Client> Clone for Router<Client> {
    fn clone(&self) -> Self {
        macro_rules! router_construct {
            ($(($variant:ident, $observer:ident)),+ $(,)?) => {
                Self {
                    name: self.name,
                    sub_routers: self.sub_routers.clone(),
                    $(
                        $observer: self.$observer.clone(),
                    )+
                    startup: self.startup.clone(),
                    shutdown: self.shutdown.clone(),
                }
            };
        }
        with_telegram_observer_variants!(router_construct)
    }
}

macro_rules! define_configured_struct {
    ($(($variant:ident, $observer:ident)),+ $(,)?) => {
        /// A [`Router`] with its middleware chains already built, ready to propagate events.
        ///
        /// It comes from [`Router::configure`], which copies the inner middlewares of the router
        /// into its sub routers and applies a [`Config`]; cloning it is cheap because the sub
        /// routers are shared.
        pub struct Configured<Client = Reqwest> {
            name: &'static str,
            sub_routers: Arc<[Configured<Client>]>,

            $(
                $observer: TelegramObserver<Client>,
            )+

            pub startup: SimpleObserver,
            pub shutdown: SimpleObserver,
        }
    };
}
with_telegram_observer_variants!(define_configured_struct);

impl<Client> PropagateEvent<Client> for Configured<Client>
where
    Client: 'static,
{
    #[instrument(skip_all, fields(router = self.name))]
    async fn propagate_event(
        &mut self,
        update_type: UpdateType,
        request: Request<Client>,
    ) -> Result<Response<Client>, (EventErrorKind, Request<Client>)>
    where
        Client: Send + Sync + Clone,
    {
        let result = self
            .routing_service(propagation::Route::Event(update_type))
            .call(request)
            .await;
        propagation::finish(result)
    }

    #[instrument(skip_all, fields(router = self.name))]
    async fn propagate_update_event(
        &mut self,
        request: Request<Client>,
    ) -> Result<Response<Client>, (EventErrorKind, Request<Client>)>
    where
        Client: Send + Sync + Clone,
    {
        let result = self.update_service().call(request).await;
        propagation::finish(result)
    }

    #[instrument(skip_all, fields(router = self.name))]
    async fn propagate_error_event(
        &mut self,
        request: Request<Client>,
    ) -> Result<Response<Client>, (EventErrorKind, Request<Client>)>
    where
        Client: Send + Sync + Clone,
    {
        let result = self
            .routing_service(propagation::Route::Error)
            .call(request)
            .await;
        propagation::finish(result)
    }

    #[instrument(skip_all, fields(router = self.name))]
    async fn emit_startup(&mut self) -> SimpleHandlerResult {
        fn recurse<Client: 'static>(
            router: &mut Configured<Client>,
        ) -> Pin<Box<dyn Future<Output = SimpleHandlerResult> + Send + '_>> {
            Box::pin(async move {
                if let Err(err) = router.startup.trigger(()).await {
                    event!(Level::ERROR, error = %err, "Error while emit observers");
                    return Err(err);
                }

                for sub_router in Arc::make_mut(&mut router.sub_routers) {
                    recurse(sub_router).await?;
                }

                Ok(())
            })
        }

        event!(Level::DEBUG, "Start observers");
        recurse(self).await
    }

    #[instrument(skip_all, fields(router = self.name))]
    async fn emit_shutdown(&mut self) -> SimpleHandlerResult {
        fn recurse<Client: 'static>(
            router: &mut Configured<Client>,
        ) -> Pin<Box<dyn Future<Output = SimpleHandlerResult> + Send + '_>> {
            Box::pin(async move {
                if let Err(err) = router.shutdown.trigger(()).await {
                    event!(Level::ERROR, error = %err, "Error while emit observers");
                    return Err(err);
                }

                for sub_router in Arc::make_mut(&mut router.sub_routers) {
                    recurse(sub_router).await?;
                }

                Ok(())
            })
        }

        event!(Level::DEBUG, "Start observers");
        recurse(self).await
    }

    #[inline]
    fn startup_handlers_len(&self) -> usize {
        self.startup.handlers_len()
    }

    #[inline]
    fn shutdown_handlers_len(&self) -> usize {
        self.shutdown.handlers_len()
    }
}

impl<Client> Configured<Client> {
    #[must_use]
    #[cfg(test)]
    const fn telegram_observers(
        &self,
    ) -> [&TelegramObserver<Client>; TelegramObserverType::all().len()] {
        with_telegram_observer_variants!(observer_refs_array, ref, self)
    }

    #[must_use]
    fn telegram_observer_by_update_type(
        &self,
        update_type: UpdateType,
    ) -> &TelegramObserver<Client> {
        macro_rules! by_observer_type_match_arms {
            ($(($variant:ident, $observer:ident)),+ $(,)?) => {
                match TelegramObserverType::from(update_type) {
                    $(
                        TelegramObserverType::$variant => &self.$observer,
                    )+
                }
            };
        }
        with_telegram_observer_variants!(by_observer_type_match_arms)
    }
}

impl<Client> Debug for Configured<Client> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Router")
            .field("router_name", &self.name)
            .field("sub_routers", &self.sub_routers)
            .finish_non_exhaustive()
    }
}

impl<Client> Clone for Configured<Client> {
    fn clone(&self) -> Self {
        macro_rules! router_construct {
            ($(($variant:ident, $observer:ident)),+ $(,)?) => {
                Self {
                    name: self.name,
                    sub_routers: self.sub_routers.clone(),
                    $(
                        $observer: self.$observer.clone(),
                    )+
                    startup: self.startup.clone(),
                    shutdown: self.shutdown.clone(),
                }
            };
        }
        with_telegram_observer_variants!(router_construct)
    }
}

impl<Client> Default for Configured<Client>
where
    Client: Send + Sync + 'static,
{
    fn default() -> Self {
        Router::default().configure_default()
    }
}

/// Macro to generate a middleware configuration and builder.
///
/// # Parameters
/// - `$config`: The name of the generated config struct
/// - `$builder`: The name of the generated builder struct
/// - `$service`: The service type (e.g. `BoxedCloneOuterMiddlewareService<Client>`)
/// - `$middleware_trait`: The middleware trait (e.g. `OuterMiddleware`)
/// - `$factory`: The middleware factory function (e.g. `boxed_outer_middleware_factory`)
/// - `{ $($field),+ }`: A list of field names for which to generate methods
/// - `default_builder: $default_builder`: A closure that takes a builder and returns it after applying default middlewares
///
/// This macro generates:
/// - A configuration struct with a boxed slice for each middleware type
/// - A builder struct with a vector for each middleware type
/// - Methods on the builder for adding a middleware to each field
/// - An `all` method on the builder to add the same middleware to all fields
/// - A `Default` implementation for the config struct using the provided default builder
macro_rules! define_middleware_config {
    (
        $config:ident,
        $builder:ident,
        $service:ty,
        $middleware_trait:ident,
        $factory:ident,
        { $($field:ident),+ $(,)? }
        , default_builder: $default_builder:expr $(,)?
    ) => {
        #[doc = concat!("Middlewares implementing `", stringify!($middleware_trait), "` for every Telegram observer, stored as one boxed slice per observer.")]
        pub struct $config<Client> {
            $(pub $field: Box<[$service]>,)+
        }

        impl<Client> $config<Client> {
            #[must_use]
            pub fn new() -> Self {
                Self::builder().build()
            }

            #[must_use]
            pub fn builder() -> $builder<Client> {
                $builder::default()
            }
        }

        impl<Client> Clone for $config<Client> {
            fn clone(&self) -> Self {
                Self {
                    $($field: self.$field.clone(),)+
                }
            }
        }

        impl<Client: Send + Sync + 'static> Default for $config<Client> {
            fn default() -> Self {
                $default_builder(Default::default()).build()
            }
        }

        #[doc = concat!("Step by step builder of the `", stringify!($config), "` of `", stringify!($middleware_trait), "` middlewares, with one vector per observer.")]
        pub struct $builder<Client> {
            $(pub $field: Vec<$service>,)+
        }

        impl<Client: Send + Sync + 'static> $builder<Client> {
            $(
                #[doc = concat!("Adds a middleware to the `", stringify!($field), "` observser")]
                #[must_use]
                pub fn $field(mut self, val: impl $middleware_trait<Client>) -> Self {
                    self.$field.push($factory(val));
                    self
                }
            )+

            #[doc = "Adds the same middleware to all Telegram observsers"]
            #[must_use]
            pub fn all(mut self, middleware: impl $middleware_trait<Client>) -> Self {
                $(
                    self = self.$field(middleware.clone());
                )+
                self
            }
        }

        impl<Client> $builder<Client> {
            #[must_use]
            pub fn build(self) -> $config<Client> {
                $config {
                    $($field: self.$field.into(),)+
                }
            }
        }

        impl<Client> Default for $builder<Client> {
            fn default() -> Self {
                Self {
                    $($field: vec![],)+
                }
            }
        }
    }
}

macro_rules! define_outer_middleware_config_for_observers {
    ($(($variant:ident, $observer:ident)),+ $(,)?) => {
        define_middleware_config!(
            OuterMiddlewaresConfig,
            OuterMiddlewaresConfigBuilder,
            BoxedCloneOuterMiddlewareService<Client>,
            OuterMiddleware,
            boxed_outer_middleware_factory,
            { $($observer,)+ },
            default_builder: |builder: OuterMiddlewaresConfigBuilder<Client>| builder.update(UserContextMiddleware),
        );
    };
}
with_telegram_observer_variants!(define_outer_middleware_config_for_observers);

macro_rules! define_inner_middleware_config_for_observers {
    ($(($variant:ident, $observer:ident)),+ $(,)?) => {
        define_middleware_config!(
            InnerMiddlewaresConfig,
            InnerMiddlewaresConfigBuilder,
            BoxedCloneInnerMiddlewareService<Client>,
            InnerMiddleware,
            boxed_inner_middleware_factory,
            { $($observer,)+ },
            default_builder: |builder: InnerMiddlewaresConfigBuilder<Client>| builder.all(LoggingMiddleware),
        );
    };
}
with_telegram_observer_variants!(define_inner_middleware_config_for_observers);

/// Outer and inner middlewares applied to every observer of a router when it is configured.
///
/// [`Config::default`] fills both halves with the default middlewares and [`Config::new`] takes
/// them as they are; [`Router::configure`] registers them on the router itself, while the inner
/// middlewares already registered on the router are copied into the sub routers.
pub struct Config<Client> {
    outer_middlewares: OuterMiddlewaresConfig<Client>,
    inner_middlewares: InnerMiddlewaresConfig<Client>,
}

impl<Client> Config<Client> {
    /// Creates a configuration from the two halves of the chain.
    ///
    /// [`Default`] takes the defaults of both halves instead, which is what
    /// [`Router::configure`] uses when it is given no configuration.
    ///
    /// # Arguments
    /// * `outer_middlewares` - Middlewares registered on the router itself.
    /// * `inner_middlewares` - Middlewares copied from the router into its sub routers.
    #[must_use]
    pub const fn new(
        outer_middlewares: OuterMiddlewaresConfig<Client>,
        inner_middlewares: InnerMiddlewaresConfig<Client>,
    ) -> Self {
        Self {
            outer_middlewares,
            inner_middlewares,
        }
    }
}

impl<Client> Default for Config<Client>
where
    Client: Send + Sync + 'static,
{
    fn default() -> Self {
        Self {
            outer_middlewares: OuterMiddlewaresConfig::default(),
            inner_middlewares: InnerMiddlewaresConfig::default(),
        }
    }
}

impl<Client> Clone for Config<Client> {
    fn clone(&self) -> Self {
        Self {
            outer_middlewares: self.outer_middlewares.clone(),
            inner_middlewares: self.inner_middlewares.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::Reqwest,
        event::{
            simple::Handler as SimpleHandler,
            telegram::{Handler as TelegramHandler, HandlerResult as TelegramHandlerResult},
            EventReturn,
        },
        middlewares::{InnerNext, OuterNext},
        types::{ChatPrivate, MessageText, Update, UpdateMessage},
        Bot, Context, Extensions,
    };

    use std::{convert::Infallible, sync::Arc};
    use tokio;

    #[test]
    fn test_include_router() {
        let inner_middleware = |request, next: InnerNext<_>| next(request);
        let outer_middleware = |request, next: OuterNext<_>| next(request);

        let router = Router::<Reqwest>::new("main")
            .on_message(|observer| {
                observer
                    .register_inner_middleware(inner_middleware)
                    .register_outer_middleware(outer_middleware)
            })
            .include(
                Router::new("sub1")
                    .include(Router::new("sub1.1"))
                    .include(Router::new("sub1.2")),
            )
            .include(
                Router::new("sub2")
                    .include(Router::new("sub2.1"))
                    .include(Router::new("sub2.2")),
            )
            .include(
                Router::new("sub3")
                    .include(Router::new("sub3.1"))
                    .include(Router::new("sub3.2")),
            );

        let router_configured = router.configure(Config::new(
            OuterMiddlewaresConfig::new(),
            InnerMiddlewaresConfig::new(),
        ));

        assert_eq!(router_configured.sub_routers.len(), 3);
        assert_eq!(router_configured.name, "main");

        let message_observer_name = UpdateType::Message.as_ref();

        router_configured
            .sub_routers
            .iter()
            .for_each(|router_configured| {
                assert_eq!(router_configured.sub_routers.len(), 2);

                router_configured
                    .telegram_observers()
                    .into_iter()
                    .for_each(|observer| {
                        if observer.event_name == message_observer_name {
                            assert_eq!(observer.inner_middlewares.middlewares.len(), 1);
                        } else {
                            assert_eq!(observer.inner_middlewares.middlewares.len(), 0);
                        }
                        // Router outer middlewares don't clone to children routers
                        assert_eq!(observer.outer_middlewares.middlewares.len(), 0);
                    });

                router_configured
                    .sub_routers
                    .iter()
                    .for_each(|router_configured| {
                        assert_eq!(router_configured.sub_routers.len(), 0);

                        router_configured
                            .telegram_observers()
                            .into_iter()
                            .for_each(|observer| {
                                if observer.event_name == message_observer_name {
                                    assert_eq!(observer.inner_middlewares.middlewares.len(), 1);
                                } else {
                                    assert_eq!(observer.inner_middlewares.middlewares.len(), 0);
                                }
                                // Router outer middlewares don't clone to children routers
                                assert_eq!(observer.outer_middlewares.middlewares.len(), 0);
                            });
                    });
            });
    }

    #[rustfmt::skip]
    #[test]
    fn test_observer_register() {
        async fn telegram_handler() -> TelegramHandlerResult {
            Ok(EventReturn::Finish)
        }

        async fn simple_handler() -> SimpleHandlerResult {
            Ok(())
        }

        let mut router = Router::<Reqwest>::new("main")
            .on_all(|observer| observer.register(TelegramHandler::new(telegram_handler)))
            .on_startup(|observer| observer.register(SimpleHandler::new(simple_handler, ())))
            .on_shutdown(|observer| observer.register(SimpleHandler::new(simple_handler, ())));

        // Check telegram event observers
        router
            .telegram_observers()
            .into_iter()
            .for_each(|observer| {
                assert_eq!(observer.handlers.len(), 1);

                observer.handlers.iter().for_each(|handler| {
                    assert!(handler.filters.is_empty());
                });
            });

        // Check event observers
        router.event_observers().into_iter().for_each(|observer| {
            assert_eq!(observer.handlers.len(), 1);
        });

        let inner_middleware = |request, next: InnerNext| next(request);
        let outer_middleware = |request, next: OuterNext| next(request);

        router = router.on_message(|observer| {
            observer
                .register_inner_middleware(inner_middleware)
                .register_outer_middleware(outer_middleware)
        });

        let message_observer = router
            .telegram_observers()
            .into_iter()
            .find(|observer| observer.event_name == UpdateType::Message.as_ref())
            .unwrap();

        assert_eq!(message_observer.inner_middlewares.middlewares.len(), 1);
        assert_eq!(message_observer.outer_middlewares.middlewares.len(), 1);
    }

    #[tokio::test]
    async fn test_propagate_event() {
        let request = Request::<Reqwest> {
            update: Arc::new(Update::Message(UpdateMessage::new(
                0,
                MessageText::new(0, 0, ChatPrivate::new(0), ""),
            ))),
            bot: Bot::default(),
            context: crate::Context::default(),
            extensions: Extensions::default(),
        };

        let router = Router::new("test_handler").on_message(|observer| {
            observer.register(TelegramHandler::new(|| async move {
                Ok::<_, Infallible>(EventReturn::Finish)
            }))
        });

        let mut router_configured = router.configure_default();
        let response = router_configured
            .propagate_event(UpdateType::Message, request.clone())
            .await
            .unwrap();

        // Handler should be called, because it's registered for this event
        match response.propagate_result {
            PropagateEventResult::Handled(response) => match response.result {
                Ok(EventReturn::Finish) => {}
                _ => panic!("Unexpected result"),
            },
            _ => panic!("Unexpected result"),
        }

        let response = router_configured
            .propagate_event(UpdateType::CallbackQuery, request.clone())
            .await
            .unwrap();

        // Handler shouldn't be called, because it's not registered for this event
        match response.propagate_result {
            PropagateEventResult::Unhandled => {}
            _ => panic!("Unexpected result"),
        }

        let router = Router::new("test_middleware_and_handler")
            .on_update(|observer| {
                observer.register_outer_middleware(
                    |mut request: Request<Reqwest>, next: OuterNext| async move {
                        request.context.insert("test", "test");

                        next(request).await
                    },
                )
            })
            .on_message(|observer| {
                observer.register(TelegramHandler::new(|context: Context| async move {
                    println!("{}", context.len());

                    // Check that middleware was called and context was modified
                    assert_eq!(context.get::<&str>("test").unwrap(), &"test");

                    Ok::<_, Infallible>(EventReturn::Finish)
                }))
            });

        let mut router_configured = router.configure_default();

        let response = router_configured
            .propagate_event(UpdateType::Message, request.clone())
            .await
            .unwrap();

        // Handler should be called, because it's registered for this event
        match response.propagate_result {
            PropagateEventResult::Handled(response) => match response.result {
                Ok(EventReturn::Finish) => {}
                _ => panic!("Unexpected result"),
            },
            _ => panic!("Unexpected result"),
        }

        let router = Router::new("test_skip_handler")
            .on_message(|observer| {
                observer.register(TelegramHandler::new(|| async move {
                    Ok::<_, Infallible>(EventReturn::Skip)
                }))
            })
            .on_message(|observer| {
                observer.register(TelegramHandler::new(|| async move {
                    Ok::<_, Infallible>(EventReturn::Finish)
                }))
            });

        let mut router_configured = router.configure_default();

        let response = router_configured
            .propagate_event(UpdateType::Message, request.clone())
            .await
            .unwrap();

        // Handler should be called, because it's registered for this event.
        // First handler skipped, so second handler should be called.
        match response.propagate_result {
            PropagateEventResult::Handled(response) => match response.result {
                Ok(EventReturn::Finish) => {}
                _ => panic!("Unexpected result"),
            },
            _ => panic!("Unexpected result"),
        }

        let router = Router::new("test_skip_handler_without_next").on_message(|observer| {
            observer.register(TelegramHandler::new(|| async move {
                Ok::<_, Infallible>(EventReturn::Skip)
            }))
        });

        let mut router_configured = router.configure_default();

        let response = router_configured
            .propagate_event(UpdateType::Message, request.clone())
            .await
            .unwrap();

        // Handler should be called, because it's registered for this event.
        // First handler skipped, but there is no next handler, so event should be unhandled.
        match response.propagate_result {
            PropagateEventResult::Unhandled => {}
            _ => panic!("Unexpected result"),
        }
    }

    #[tokio::test]
    async fn test_propagate_event_with_filter() {
        let request = Request::<Reqwest> {
            update: Arc::new(Update::Message(UpdateMessage::new(
                0,
                MessageText::new(0, 0, ChatPrivate::new(0), ""),
            ))),
            bot: Bot::default(),
            context: crate::Context::default(),
            extensions: Extensions::default(),
        };

        let router = Router::new("test_handler_with_filter").on_message(|observer| {
            observer.register(
                TelegramHandler::new(|| async move { Ok::<_, Infallible>(EventReturn::Finish) })
                    .filter(|_req: &mut Request| async move { Ok::<_, Infallible>(true) }),
            )
        });

        let mut router_configured = router.configure_default();
        let response = router_configured
            .propagate_event(UpdateType::Message, request.clone())
            .await
            .unwrap();

        // Handler should be called, because filter returns `true`
        match response.propagate_result {
            PropagateEventResult::Handled(response) => match response.result {
                Ok(EventReturn::Finish) => {}
                _ => panic!("Unexpected result"),
            },
            _ => panic!("Unexpected result"),
        }

        let router = Router::new("test_handler_with_fail_filter").on_message(|observer| {
            observer.register(
                TelegramHandler::new(|| async move { Ok::<_, Infallible>(EventReturn::Finish) })
                    .filter(|_req: &mut Request| async move { Ok::<_, Infallible>(false) }),
            )
        });

        let mut router_configured = router.configure_default();
        let response = router_configured
            .propagate_event(UpdateType::Message, request.clone())
            .await
            .unwrap();

        // Handler shouldn't be called, because filter returns `false`
        match response.propagate_result {
            PropagateEventResult::Unhandled => {}
            _ => panic!("Unexpected result"),
        }

        let router = Router::new("test_handler_with_filters_and_one_fail").on_message(|observer| {
            observer.register(
                TelegramHandler::new(|| async move { Ok::<_, Infallible>(EventReturn::Finish) })
                    .filter(|_req: &mut Request| async move { Ok::<_, Infallible>(true) })
                    .filter(|_req: &mut Request| async move { Ok::<_, Infallible>(true) })
                    .filter(|_req: &mut Request| async move { Ok::<_, Infallible>(false) }),
            )
        });

        let mut router_configured = router.configure_default();
        let response = router_configured
            .propagate_event(UpdateType::Message, request.clone())
            .await
            .unwrap();

        // Handler shouldn't be called, because one filter returns `false`
        match response.propagate_result {
            PropagateEventResult::Unhandled => {}
            _ => panic!("Unexpected result"),
        }
    }

    #[test]
    fn test_resolve_used_update_types() {
        let router = Router::<Reqwest>::new("test")
            .on_message(|observer| {
                observer.register(TelegramHandler::new(|| async {
                    Ok::<_, Infallible>(EventReturn::Finish)
                }))
            })
            .on_edited_message(|observer| {
                observer.register(TelegramHandler::new(|| async {
                    Ok::<_, Infallible>(EventReturn::Finish)
                }))
            });

        let update_types = router.resolve_used_update_types();

        assert_eq!(update_types.len(), 2);
        assert!(update_types.contains(UpdateType::Message.as_ref()));
        assert!(update_types.contains(UpdateType::EditedMessage.as_ref()));

        let router2 = Router::<Reqwest>::new("test2")
            .on_message(|observer| {
                observer.register(TelegramHandler::new(|| async {
                    Ok::<_, Infallible>(EventReturn::Finish)
                }))
            })
            .on_channel_post(|observer| {
                observer.register(TelegramHandler::new(|| async {
                    Ok::<_, Infallible>(EventReturn::Finish)
                }))
            });

        assert_eq!(router2.resolve_used_update_types().len(), 2);

        let router = router.include(router2);

        let update_types = router.resolve_used_update_types();

        println!("{update_types:?}");

        assert_eq!(update_types.len(), 3);
        assert!(update_types.contains(UpdateType::Message.as_ref()));
        assert!(update_types.contains(UpdateType::EditedMessage.as_ref()));
        assert!(update_types.contains(UpdateType::ChannelPost.as_ref()));

        let update_types =
            router.resolve_used_update_types_with_skip([UpdateType::Message.as_ref()]);

        assert_eq!(update_types.len(), 2);
        assert!(update_types.contains(UpdateType::EditedMessage.as_ref()));
        assert!(update_types.contains(UpdateType::ChannelPost.as_ref()));
    }

    #[test]
    fn test_resolve_used_update_types_with_update_handler() {
        let router = Router::<Reqwest>::new("update").on_update(|observer| {
            observer.register(TelegramHandler::new(|| async { EventReturn::Finish }))
        });
        let routers = [
            router.clone(),
            router.clone().on_message(|observer| {
                observer.register(TelegramHandler::new(|| async { EventReturn::Finish }))
            }),
            Router::new("main")
                .on_message(|observer| {
                    observer.register(TelegramHandler::new(|| async { EventReturn::Finish }))
                })
                .include(Router::new("child").include(router)),
        ];

        for router in routers {
            let update_types = router.resolve_used_update_types();

            assert_eq!(update_types.len(), UpdateType::all().len());
            for update_type in UpdateType::all() {
                assert!(update_types.contains(update_type.as_ref()));
            }
        }
    }

    #[test]
    fn test_resolve_used_update_types_with_update_handler_and_skip() {
        let router = Router::<Reqwest>::new("update").on_update(|observer| {
            observer.register(TelegramHandler::new(|| async { EventReturn::Finish }))
        });
        let routers = [
            router.clone(),
            Router::new("main")
                .on_message(|observer| {
                    observer.register(TelegramHandler::new(|| async { EventReturn::Finish }))
                })
                .include(Router::new("child").include(router)),
        ];
        let skipped = [
            UpdateType::Message,
            UpdateType::ChatMember,
            UpdateType::MessageReaction,
            UpdateType::MessageReactionCount,
        ];

        for router in routers {
            let update_types =
                router.resolve_used_update_types_with_skip(skipped.map(Into::<&'static str>::into));

            assert_eq!(update_types.len(), UpdateType::all().len() - skipped.len());
            for update_type in UpdateType::all() {
                assert_eq!(
                    update_types.contains(update_type.as_ref()),
                    !skipped.contains(&update_type),
                );
            }
        }
    }

    #[test]
    fn test_resolve_used_update_types_with_update_middlewares() {
        let router = Router::<Reqwest>::new("middleware")
            .on_update(|observer| {
                observer
                    .filter(|_: &mut Request| async { Ok::<_, Infallible>(true) })
                    .register_outer_middleware(|request: Request, next: OuterNext| async move {
                        next(request).await
                    })
                    .register_inner_middleware(|request: Request, next: InnerNext| async move {
                        next(request).await
                    })
            })
            .on_error(|observer| {
                observer.register(TelegramHandler::new(|| async { EventReturn::Finish }))
            });

        assert!(router.resolve_used_update_types().is_empty());

        for router in [router.clone(), Router::new("main").include(router)] {
            let router = router.on_message(|observer| {
                observer.register(TelegramHandler::new(|| async { EventReturn::Finish }))
            });
            let update_types = router.resolve_used_update_types();

            assert_eq!(update_types.len(), 1);
            assert!(update_types.contains(UpdateType::Message.as_ref()));
        }
    }

    struct DummyClient;

    #[test]
    fn test_outer_middlewares_config_default() {
        let config = OuterMiddlewaresConfig::<DummyClient>::default();
        assert_eq!(config.update.len(), 1);
        assert_eq!(config.message.len(), 0);
        assert_eq!(config.edited_message.len(), 0);
    }

    #[test]
    fn test_inner_middlewares_config_default() {
        let config = InnerMiddlewaresConfig::<DummyClient>::default();
        assert_eq!(config.message.len(), 1);
        assert_eq!(config.edited_message.len(), 1);
        assert_eq!(config.callback_query.len(), 1);
    }

    #[test]
    fn test_middlewares_config_default() {
        let config = Config::<DummyClient>::default();
        assert_eq!(config.outer_middlewares.update.len(), 1);
        assert_eq!(config.outer_middlewares.message.len(), 0);
        assert_eq!(config.outer_middlewares.edited_message.len(), 0);
        assert_eq!(config.inner_middlewares.message.len(), 1);
        assert_eq!(config.inner_middlewares.edited_message.len(), 1);
        assert_eq!(config.inner_middlewares.callback_query.len(), 1);
    }
}
