//! Middleware for outgoing Bot API requests.
//!
//! Register middleware on [`Bot::on_middleware`](crate::Bot::on_middleware).
//! The first registered middleware runs first and receives the response last.
//! Each attempt made by [`Bot::send_with_retry`](crate::Bot::send_with_retry)
//! runs the chain again. [`Bot::download`](crate::Bot::download) runs middleware
//! for the `getFile` lookup. The file stream goes directly through the session.
//!
//! The session parses and checks the response before returning to middleware.
//! A rate limit, for example, reaches the middleware as
//! [`TelegramErrorKind::RetryAfter`](crate::errors::TelegramErrorKind::RetryAfter).
//!
//! ```rust
//! use telers::{
//!     client::session::{MiddlewareResult, Next, RequestContext, RequestLogging},
//!     Bot,
//! };
//!
//! async fn set_timeout(mut request: RequestContext, next: Next<'_>) -> MiddlewareResult {
//!     if request.method_name == "sendMessage" && request.timeout.is_none() {
//!         request.timeout = Some(10.0);
//!     }
//!     next.run(request).await
//! }
//!
//! let bot = Bot::new("123:token")
//!     .on_middleware(RequestLogging::new().ignore_method("getUpdates"))
//!     .on_middleware(set_timeout);
//! ```

mod logging;

pub use logging::RequestLogging;

use crate::{errors::SessionErrorKind, methods::Response};

use futures_util::future::BoxFuture;
use std::{any::Any, future::Future, sync::Arc};

/// Metadata for one outgoing Bot API call. Reading it never prepares a file upload.
#[derive(Debug, Clone, Copy)]
pub struct RequestContext {
    /// Numeric ID of the bot sending this request.
    pub bot_id: i64,
    /// Bot API method name, for example `sendMessage`.
    pub method_name: &'static str,
    /// Request timeout in seconds. Change it before calling [`Next::run`]
    /// or use `None` to leave the timeout to the session.
    pub timeout: Option<f32>,
}

/// A parsed [`Response`] for any Bot API method. The result retains its
/// concrete Rust type and can be inspected with `downcast_ref`.
///
/// ```rust
/// use telers::{client::session::MiddlewareResponse, types::Message};
///
/// fn message_id(response: &MiddlewareResponse) -> Option<i64> {
///     let message = response.result.as_deref()?.downcast_ref::<Message>()?;
///     Some(message.message_id())
/// }
/// ```
pub type MiddlewareResponse = Response<Box<dyn Any + Send>>;

/// A parsed response or the session's original transport, parse or Telegram error.
///
/// A replacement result must have the same type as the method's return value.
/// Return an error with `Err` and use `Ok` only for a successful response with a result.
pub type MiddlewareResult = Result<MiddlewareResponse, SessionErrorKind>;

/// An outgoing request middleware. An async function with the same arguments
/// as [`call`](Self::call) (without `self`) also implements this trait.
pub trait RequestMiddleware: Send + Sync + 'static {
    /// Call `next.run(request).await` to continue, or return early to skip
    /// the remaining middleware and the session.
    fn call(
        &self,
        request: RequestContext,
        next: Next<'_>,
    ) -> impl Future<Output = MiddlewareResult> + Send;
}

// An async function's future borrows Next, so its type depends on the call's lifetime.
trait MiddlewareFn<'a>: Fn(RequestContext, Next<'a>) -> Self::Fut {
    type Fut: Future<Output = MiddlewareResult> + Send;
}

impl<'a, F, Fut> MiddlewareFn<'a> for F
where
    F: Fn(RequestContext, Next<'a>) -> Fut,
    Fut: Future<Output = MiddlewareResult> + Send,
{
    type Fut = Fut;
}

impl<F> RequestMiddleware for F
where
    F: for<'a> MiddlewareFn<'a> + Send + Sync + 'static,
{
    fn call(
        &self,
        request: RequestContext,
        next: Next<'_>,
    ) -> impl Future<Output = MiddlewareResult> + Send {
        self(request, next)
    }
}

pub(super) trait DynMiddleware: Send + Sync {
    fn call<'a>(
        &'a self,
        request: RequestContext,
        next: Next<'a>,
    ) -> BoxFuture<'a, MiddlewareResult>;
}

impl<M: RequestMiddleware> DynMiddleware for M {
    fn call<'a>(
        &'a self,
        request: RequestContext,
        next: Next<'a>,
    ) -> BoxFuture<'a, MiddlewareResult> {
        Box::pin(RequestMiddleware::call(self, request, next))
    }
}

/// The remaining middleware and the session. Consuming this value ensures
/// that a single attempt can send a method with a one-shot upload just once.
pub struct Next<'a> {
    pub(super) middlewares: &'a [Arc<dyn DynMiddleware>],
    pub(super) send: Box<dyn FnOnce(Option<f32>) -> BoxFuture<'a, MiddlewareResult> + Send + 'a>,
}

impl<'a> Next<'a> {
    /// Run the rest of the chain and return the parsed response.
    pub fn run(mut self, request: RequestContext) -> BoxFuture<'a, MiddlewareResult> {
        if let Some((middleware, remaining)) = self.middlewares.split_first() {
            self.middlewares = remaining;
            middleware.call(request, self)
        } else {
            (self.send)(request.timeout)
        }
    }
}
