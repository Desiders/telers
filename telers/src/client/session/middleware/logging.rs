use super::{MiddlewareResult, Next, RequestContext, RequestMiddleware};

use std::time::Instant;
use tracing::{event, Level};

/// Log the bot ID, method name and execution time after each Bot API request.
///
/// Like [inner logging](crate::middlewares::inner::Logging), this logs successes
/// at `DEBUG` and failures at `ERROR`. It omits payloads and error messages
/// because custom sessions can include bot tokens in their errors.
#[derive(Debug, Clone, Default)]
pub struct RequestLogging {
    ignore_methods: Vec<&'static str>,
}

impl RequestLogging {
    /// Log all Bot API methods.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            ignore_methods: Vec::new(),
        }
    }

    /// Skip logging a method by its Bot API name, for example `getUpdates`.
    #[must_use]
    pub fn ignore_method(mut self, method_name: &'static str) -> Self {
        self.ignore_methods.push(method_name);
        self
    }
}

impl RequestMiddleware for RequestLogging {
    async fn call(&self, request: RequestContext, next: Next<'_>) -> MiddlewareResult {
        let RequestContext {
            bot_id,
            method_name,
            ..
        } = request;
        if self.ignore_methods.contains(&method_name) {
            return next.run(request).await;
        }

        let now = Instant::now();
        let result = next.run(request).await;
        let elapsed = now.elapsed();

        match result {
            Ok(_) => event!(
                Level::DEBUG,
                bot_id,
                method_name,
                "Bot API request finished. Execution time: {elapsed:.2?}",
            ),
            Err(_) => event!(
                Level::ERROR,
                bot_id,
                method_name,
                "Bot API request failed. Execution time: {elapsed:.2?}",
            ),
        }

        result
    }
}
