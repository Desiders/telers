//! Router combines all event observers.
//!
//! Each event observer is a special unit that handles a specific event type.
//! There are two types of event observers.
//!
//! # Simple observer
//!
//! [`Simple observer`] handles simple events like startup and shutdown.
//! When you register a handler in this observer,
//! you specify the arguments that are passed to the handler when the event is triggered.
//! The return type of a handler is [`Result<(), HandlerError>`].
//! When the observer is triggered, it calls all handlers in order of registration
//! and stops if one of them returns an error.
//!
//! Registration of handlers looks like this:
//! ```rust
//! use telers::{
//!     event::simple::{Handler, HandlerResult},
//!     Router,
//! };
//!
//! async fn on_startup(message: &str) -> HandlerResult {
//!     todo!()
//! }
//!
//! async fn on_shutdown(message: &str) -> HandlerResult {
//!     todo!()
//! }
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() {
//!     let router: Router = Router::new("example")
//!         .on_startup(|observer| observer.register(Handler::new(on_startup, ("Hello, world!",))))
//!         .on_shutdown(|observer| {
//!             observer.register(Handler::new(on_shutdown, ("Goodbye, world!",)))
//!         });
//! }
//! ```
//!
//! # Telegram observer
//!
//! [`Telegram observer`] handles Telegram events like messages, callback queries, polls and all other event types.
//! You can register a handler with any arguments that implement the [`Extractor`] trait,
//! see the [`extractors module`] for more details.
//! The return type of a handler is [`Result<EventReturn, HandlerError>`],
//! where [`EventReturn`] is a special enum that controls propagation of the event (see below).
//! During router propagation, outer middlewares surround the observer,
//! which checks handlers in order of registration.
//! It calls the filters of each handler and skips the handler if any of them returns `false`.
//! If the handler passes the filters, the observer calls inner middlewares with the handler at the end of the chain.
//! By default, the first handler that passes the filters stops the propagation of the event,
//! so other handlers aren't called, but you can change this behaviour by returning another variant of [`EventReturn`].
//!
//! Registration of handlers looks like this:
//! ```rust
//! use telers::{
//!     event::telegram::{Handler, HandlerResult},
//!     types::{CallbackQuery, Message},
//!     Router,
//! };
//!
//! async fn on_message(message: Message) -> HandlerResult {
//!     todo!()
//! }
//!
//! async fn on_callback_query(callback_query: CallbackQuery) -> HandlerResult {
//!     todo!()
//! }
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() {
//!     let router: Router = Router::new("example")
//!         .on_message(|observer| observer.register(Handler::new(on_message)))
//!         .on_callback_query(|observer| observer.register(Handler::new(on_callback_query)));
//! }
//! ```
//!
//! # Routing diagnostics
//!
//! Enable `telers::routing=trace` in your tracing subscriber to see router and observer names,
//! handler outcomes, rejected filters, and middleware that stops processing. Routine success
//! messages are omitted. `next_started=false` means the middleware did not run its continuation.
//!
//! # Nested routers
//!
//! Routers can be nested, so you can create a tree of routers using the [`Router::include_router`] method.
//! Inner middlewares of the parent router are registered to the sub router and its sub routers
//! in the order of registration.
//! Parent middlewares are registered at the top of the stack, so they are called first.
//!
//! [`OuterMiddlewaresConfig`] and [`InnerMiddlewaresConfig`] configure outer and inner middlewares, respectively,
//! or use [`OuterMiddlewaresConfigBuilder`] and [`InnerMiddlewaresConfigBuilder`] to create a config step by step.
//! [`OuterMiddlewaresConfig::default`] and [`InnerMiddlewaresConfig::default`] create a default config
//! with [`LoggingMiddleware`] to log all incoming updates and [`UserContextMiddleware`] to set up the user context.
//! All config middlewares are registered in the order of registration and before other middlewares.
//!
//! # How routing works
//!
//! You can propagate an event with the [`PropagateEvent::propagate_event`], [`PropagateEvent::propagate_update_event`],
//! [`PropagateEvent::propagate_error_event`], [`PropagateEvent::emit_startup`] and [`PropagateEvent::emit_shutdown`] methods of [`Router`],
//! but it's better to use a [`Dispatcher`] that does it for you.
//!
//! Each router runs its `update` observer before the event-specific observer (`Message`,
//! `CallbackQuery`, etc.). Observers check common filters, then handlers and their filters
//! in registration order. Each matching handler runs inside its inner middleware chain.
//! If the observer leaves the event unhandled, routing continues through child routers in registration order.
//!
//! Outer middlewares call [`OuterNext`](crate::middlewares::OuterNext) to run the rest of the chain,
//! and can inspect the result or run cleanup after it returns. Update outer middlewares surround
//! both the update observer and subsequent typed routing. Typed outer middlewares surround
//! their observer and child routers; error outer middlewares surround error observers and child error routing.
//! Returning a [`Response`] without calling `next` short-circuits that work.
//! [`PropagateEventResult::Rejected`] stops propagation, while [`PropagateEventResult::Unhandled`]
//! lets the parent try its next child. Request changes from an unhandled child stay within that branch.
//!
//! Inner middlewares and handlers control processing with [`EventReturn`]:
//! * [`EventReturn::Finish`] finishes event propagation;
//! * [`EventReturn::Skip`] tries the next handler with a new inner middleware chain;
//! * [`EventReturn::Cancel`] skips the current router's subtree and lets its parent try the next child.
//!
//! A rejected common filter also skips the subtree. For the special `update` observer,
//! rejection or [`EventReturn::Cancel`] still allows the event-specific observer to run.
//! Direct [`PropagateEvent::propagate_update_event`] calls run only the current update observer and its middlewares.
//!
//! # Error observer
//!
//! The `error` observer receives the errors of the other observers.
//! When the propagation of an update fails, the [`Dispatcher`] propagates the error event
//! with the same rules as any other event, starting from the main router:
//! outer middlewares of the `error` observer, its handlers with their filters and inner middlewares, then the sub routers.
//! Error routing starts after the original outer middleware chain has unwound.
//! Error routing receives the request returned by failed propagation, including outer cleanup changes.
//! Data prepared by outer middlewares (for example, by [`UserContextMiddleware`]) is available to the error handlers.
//! The dispatched errors are:
//! * an error returned by a handler;
//! * an error returned by a filter or by an outer or inner middleware;
//! * an error while extracting the arguments of a handler.
//!
//! The error is available as [`EventErrorKind`] argument of the handlers, or downcast to a type as [`EventError`]
//! (filters and middlewares can get it from [`Extensions`] of the request),
//! and the update that caused the error is still the update of the request,
//! so the usual arguments and filters (for example, [`Message`] and [`Command`]) work as in the other observers.
//! [`ErrorType`] and [`ErrorMessage`] filters check the type and the text of the error.
//!
//! If a handler of the `error` observer finishes, its response replaces the failed one.
//! If no handler handles the error, the result of the propagation stays as it was.
//! An error returned by a handler of the `error` observer isn't dispatched again.
//! The `error` observer isn't an update type, so [`Router::resolve_used_update_types`] skips it.
//!
//! Registration of error handlers looks like this:
//! ```rust
//! use telers::{
//!     errors::{EventError, EventErrorKind},
//!     event::telegram::{Handler, HandlerResult},
//!     filters::ErrorType,
//!     types::Message,
//!     Router,
//! };
//!
//! #[derive(Debug, Clone, thiserror::Error)]
//! #[error("Invalid age")]
//! struct InvalidAge;
//!
//! async fn on_invalid_age(
//!     message: Message,
//!     EventError(err): EventError<InvalidAge>,
//! ) -> HandlerResult {
//!     todo!()
//! }
//!
//! async fn on_error(err: EventErrorKind) -> HandlerResult {
//!     todo!()
//! }
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() {
//!     let router: Router = Router::new("example").on_error(|observer| {
//!         observer
//!             .register(Handler::new(on_invalid_age).filter(ErrorType::<InvalidAge>::new()))
//!             .register(Handler::new(on_error))
//!     });
//! }
//! ```
//!
//! [`Simple observer`]: SimpleObserver
//! [`Telegram observer`]: TelegramObserver
//! [`Dispatcher`]: telers::dispatcher::Dispatcher
//! [`Extractor`]: telers::Extractor
//! [`extractors module`]: telers::extractor
//! [`Router::include_router`]: Router#method.include_router
//! [`Router::resolve_used_update_types`]: Router#method.resolve_used_update_types
//! [`EventError`]: telers::errors::EventError
//! [`Extensions`]: telers::Extensions
//! [`Message`]: telers::types::Message
//! [`Command`]: telers::filters::Command
//! [`ErrorType`]: telers::filters::ErrorType
//! [`ErrorMessage`]: telers::filters::ErrorMessage
//! [`EventReturn`]: crate::event::EventReturn
//! [`EventReturn::Finish`]: crate::event::EventReturn::Finish
//! [`EventReturn::Skip`]: crate::event::EventReturn::Skip
//! [`EventReturn::Cancel`]: crate::event::EventReturn::Cancel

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
        /// Router combines all event observers.
        ///
        /// Each event observer is a special unit that handles a specific event type.
        /// There are two types of event observers: the [`simple observer`](SimpleObserver)
        /// for events like startup and shutdown, and the [`Telegram observer`](TelegramObserver)
        /// for Telegram events like messages, callback queries and polls.
        /// See the [module docs](self) for details on observers and how routing works.
        ///
        /// Registration of handlers looks like this:
        /// ```rust
        /// use telers::{
        ///     types::{CallbackQuery, Message},
        ///     event::telegram::{HandlerResult, Handler},
        ///     Router,
        /// };
        ///
        /// async fn on_message(message: Message) -> HandlerResult {
        ///     todo!()
        /// }
        ///
        /// async fn on_callback_query(callback_query: CallbackQuery) -> HandlerResult {
        ///     todo!()
        /// }
        ///
        /// #[tokio::main(flavor = "current_thread")]
        /// async fn main() {
        ///     let router: Router = Router::new("example")
        ///         .on_message(|observer| observer.register(Handler::new(on_message)))
        ///         .on_callback_query(|observer| observer.register(Handler::new(on_callback_query)));
        /// }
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
    /// Configures the current [`Router`] instance using the provided middlewares configuration
    ///
    /// This method performs the following steps:
    /// 1. **Register Inner Middlewares to Sub Routers:**
    ///    For each observer field (e.g., `message`, `edited_message`, etc.), it iterates through
    ///    all sub-routers contained in `self.sub_routers` and registers each inner middleware
    ///    from the router's field into the corresponding field of the sub-router. This is done by
    ///    cloning the inner middleware list and then, for each middleware, calling
    ///    `register_boxed_at_position` with the appropriate index.
    ///
    /// 2. **Register Middlewares from the Configuration:**
    ///    For each observer field, the method registers:
    ///      - **Outer Middlewares:** Iterates over the middlewares defined in `config.outer_middlewares`
    ///        for that observer, cloning each middleware and registering it in the router's
    ///        corresponding `outer_middlewares` field.
    ///      - **Inner Middlewares:** Similarly, it iterates over the middlewares defined in
    ///        `config.inner_middlewares` and registers them in the router's `inner_middlewares` field.
    ///
    /// 3. **Reset the Outer Middlewares in the Configuration:**
    ///    Since the outer middlewares from the configuration have been applied to the router,
    ///    the configuration’s `outer_middlewares` is reset to a new, empty instance.
    ///
    /// 4. **Recursively Configure Sub Routers and Build the Final Router:**
    ///    Each sub-router is recursively configured by calling `configure` on it with a cloned
    ///    copy of the configuration. Finally, a new [`Configured`] instance is created,
    ///    incorporating all the updated fields and middleware registrations.
    ///
    /// # Parameters
    /// - `config`: A configuration that contains default outer and inner middlewares.
    ///
    /// # Returns
    /// A fully configured router instance ([`Configured`]) with all middleware registrations applied.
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

    /// Configures the current [`Router`] instance using default middlewares configuration
    /// # Docs
    /// More info about configuration process read in [`Self::configure`] method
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
