//! Middleware for outgoing Bot API requests.
//!
//! Use [`Bot::on_request_middleware`](crate::Bot::on_request_middleware) when building
//! a bot, or register middleware on an existing bot's session through [`Manager`].
//! The first registered middleware runs first and receives the response last.
//! Each attempt made by [`Bot::send_with_retry`](crate::Bot::send_with_retry)
//! runs the chain again. [`Bot::download`](crate::Bot::download) runs middleware
//! for the `getFile` lookup. The file stream goes directly through the session.
//!
//! Call `next(request).await` to get the parsed response or the session error.
//! For example, a rate limit reaches the middleware as
//! [`TelegramErrorKind::RetryAfter`](crate::errors::TelegramErrorKind::RetryAfter).
//!
//! ```rust
//! use telers::{
//!     middlewares::request::{Logging, MiddlewareResult, Next, RequestContext},
//!     Bot,
//! };
//!
//! async fn set_timeout(mut request: RequestContext, next: Next<'_>) -> MiddlewareResult {
//!     if request.method_name == "sendMessage" && request.timeout.is_none() {
//!         request.timeout = Some(10.0);
//!     }
//!     next(request).await
//! }
//!
//! let bot = Bot::new("123:token")
//!     .on_request_middleware(Logging::new().ignore_method("getUpdates"))
//!     .on_request_middleware(set_timeout);
//! ```
//!
//! Use [`Manager::register_at_position`] to insert middleware ahead of an
//! existing registration. Async closures work like async functions.
//!
//! ```rust
//! use telers::{
//!     middlewares::{RequestContext, RequestLogging, RequestNext},
//!     Bot,
//! };
//!
//! let mut bot = Bot::new("123:token");
//! bot.session
//!     .request_middlewares
//!     .register(async |request: RequestContext, next: RequestNext<'_>| next(request).await)
//!     .register_at_position(0, RequestLogging::new());
//! ```

pub mod base;
pub mod logging;
pub mod manager;

pub use base::{Middleware, MiddlewareResponse, MiddlewareResult, Next, RequestContext};
pub use logging::Logging;
pub use manager::Manager;
