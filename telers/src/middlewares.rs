//! Run shared logic around routing or around a matched handler.
//!
//! For outgoing Bot API calls, see [request middleware](crate::client::session::middleware).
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
//! See [`OuterMiddleware`] and [`InnerMiddleware`] for the two signatures.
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

pub use inner::{
    Middleware as InnerMiddleware, MiddlewareResponse as InnerMiddlewareResponse,
    MiddlewareResult as InnerMiddlewareResult, Next as InnerNext,
};
pub use outer::{
    Middleware as OuterMiddleware, MiddlewareResponse as OuterMiddlewareResponse,
    MiddlewareResult as OuterMiddlewareResult, Next as OuterNext,
};
