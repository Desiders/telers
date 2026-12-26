//! Run shared logic around routing, matched handlers, or outgoing Bot API calls.
//!
//! ```text
//! outer middleware → observer filters → handler filters → inner middleware → handler
//! ```
//!
//! - Use [outer middleware](outer) to prepare data for filters or to observe
//!   updates even when no handler matches. [`Router::on_update_middleware`](crate::Router::on_update_middleware)
//!   wraps the update observer and subsequent event-specific routing.
//! - Use [inner middleware](inner) for work that requires a match. If a
//!   handler returns [`Skip`](crate::event::EventReturn::Skip), the next
//!   matching handler runs its own inner chain.
//! - Use [request middleware](request) on [`Bot::on_request_middleware`](crate::Bot::on_request_middleware)
//!   to wrap outgoing calls, including calls made outside a handler.
//!
//! # Built-in middleware
//!
//! [`Router::configure_default`](crate::Router::configure_default) installs
//! [`outer::UserContext`] and [`inner::Logging`]. Add [`outer::FSMContext`]
//! for [conversations](crate::fsm), [`outer::MediaGroup`] for incoming albums,
//! [`inner::Throttling`] for rate limits or [`inner::CallbackAnswer`] to acknowledge button clicks.
//!
//! ```rust
//! use telers::{middlewares::inner::CallbackAnswer, prelude::*};
//!
//! async fn record_click(query: CallbackQuery) {
//!     println!("Received callback {}", query.id);
//! }
//!
//! let router: Router = Router::new("buttons").on_callback_query(|observer| {
//!     observer
//!         .register_inner_middleware(CallbackAnswer::new().pre(true))
//!         .register(Handler::new(record_click))
//! });
//! ```
//!
//! Here the middleware answers the query **before** the handler. Leave off
//! `.pre(true)` to answer afterwards. Avoid answering the same query again
//! in the handler.
//!
//! # Custom middleware
//!
//! Call `next(request).await` to continue. Code after the call can inspect the
//! result or clean up. Returning without calling `next` stops that chain.
//! [`OuterMiddleware`] and [`InnerMiddleware`] receive an incoming [`Request`](crate::Request).
//! [`RequestMiddleware`] receives a [`RequestContext`] for one outgoing call.
//!
//! ```rust
//! use telers::{middlewares::OuterNext, Request, Router};
//!
//! let router: Router = Router::new("timing").on_update_middleware(
//!     |request: Request, next: OuterNext| async move {
//!         let start = std::time::Instant::now();
//!         let result = next(request).await;
//!         println!("Routing took {:?}", start.elapsed());
//!         result
//!     },
//! );
//! ```

#![allow(clippy::module_name_repetitions)]

pub mod inner;
pub mod outer;
pub mod request;

pub use inner::{
    Middleware as InnerMiddleware, MiddlewareResponse as InnerMiddlewareResponse,
    MiddlewareResult as InnerMiddlewareResult, Next as InnerNext,
};
pub use outer::{
    Middleware as OuterMiddleware, MiddlewareResponse as OuterMiddlewareResponse,
    MiddlewareResult as OuterMiddlewareResult, Next as OuterNext,
};
pub use request::{
    Logging as RequestLogging, Middleware as RequestMiddleware,
    MiddlewareResponse as RequestMiddlewareResponse, MiddlewareResult as RequestMiddlewareResult,
    Next as RequestNext, RequestContext,
};
