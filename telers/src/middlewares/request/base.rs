//! The request middleware trait and the chain around a Bot API call.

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
    /// Request timeout in seconds. Change it before calling `next(request)`
    /// or use `None` to leave the timeout to the session.
    pub timeout: Option<f32>,
}

/// A parsed [`Response`] for any Bot API method. The result retains its
/// concrete Rust type and can be inspected with `downcast_ref`.
///
/// ```rust
/// use telers::{middlewares::request::MiddlewareResponse, types::Message};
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

/// The remaining request middleware and the session. Call it at most once
/// because the method may borrow input or contain a one-shot upload.
pub type Next<'a> = Box<dyn FnOnce(RequestContext) -> BoxFuture<'a, MiddlewareResult> + Send + 'a>;

/// Middleware around an outgoing Bot API call.
///
/// Call `next(request).await` to continue or return early to skip the rest of
/// the chain. Each attempt gets its own clone of the middleware. Use [`Arc`]
/// for state shared across calls.
///
/// ```rust
/// use telers::middlewares::{
///     RequestContext, RequestMiddleware, RequestMiddlewareResult, RequestNext,
/// };
///
/// #[derive(Clone)]
/// struct Timeout(f32);
///
/// impl RequestMiddleware for Timeout {
///     async fn call(
///         &mut self,
///         mut request: RequestContext,
///         next: RequestNext<'_>,
///     ) -> RequestMiddlewareResult {
///         request.timeout.get_or_insert(self.0);
///         next(request).await
///     }
/// }
/// ```
pub trait Middleware: Clone + Send + Sync + 'static {
    /// Run this middleware and optionally pass the request to the next one.
    fn call(
        &mut self,
        request: RequestContext,
        next: Next<'_>,
    ) -> impl Future<Output = MiddlewareResult> + Send;
}

// The future returned by an async function depends on the lifetime of Next.
trait MiddlewareFn<'a>: FnOnce(RequestContext, Next<'a>) -> Self::Fut {
    type Fut: Future<Output = MiddlewareResult> + Send;
}

impl<'a, F, Fut> MiddlewareFn<'a> for F
where
    F: FnOnce(RequestContext, Next<'a>) -> Fut,
    Fut: Future<Output = MiddlewareResult> + Send,
{
    type Fut = Fut;
}

impl<F> Middleware for F
where
    F: for<'a> MiddlewareFn<'a> + Clone + Send + Sync + 'static,
{
    fn call(
        &mut self,
        request: RequestContext,
        next: Next<'_>,
    ) -> impl Future<Output = MiddlewareResult> + Send {
        self.clone()(request, next)
    }
}

/// A request middleware that can run with a borrowed session and method.
pub type BoxedCloneMiddlewareService =
    Arc<dyn for<'a> Fn(RequestContext, Next<'a>) -> BoxFuture<'a, MiddlewareResult> + Send + Sync>;

pub(crate) fn boxed_middleware_factory(middleware: impl Middleware) -> BoxedCloneMiddlewareService {
    Arc::new(move |request, next| {
        let mut middleware = middleware.clone();
        Box::pin(async move { middleware.call(request, next).await })
    })
}

pub(crate) fn wrap_to_next<'a>(
    session: Next<'a>,
    middlewares: &'a [BoxedCloneMiddlewareService],
) -> Next<'a> {
    let Some((middleware, remaining)) = middlewares.split_first() else {
        return session;
    };
    Box::new(move |request| middleware(request, wrap_to_next(session, remaining)))
}
