use super::{MiddlewareResult, Next, RequestContext, RequestMiddleware};
use crate::errors::SessionErrorKind;

use std::time::Instant;
use tracing::{event, Level};

/// Log the bot ID, method name, outcome and duration of each Bot API request.
///
/// Logs successes at `INFO` and failures at `ERROR`. Request and response data,
/// tokens and error messages from custom sessions are omitted.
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

        let start = Instant::now();
        let result = next.run(request).await;
        let elapsed = start.elapsed();
        match &result {
            Ok(_) => event!(
                Level::INFO,
                bot_id,
                method_name,
                ?elapsed,
                "Bot API request succeeded"
            ),
            Err(error) => {
                let error_kind = match error {
                    SessionErrorKind::Client(_) => "client",
                    SessionErrorKind::Parse(_) => "parse",
                    SessionErrorKind::Telegram(_) => "telegram",
                };
                event!(
                    Level::ERROR,
                    bot_id,
                    method_name,
                    ?elapsed,
                    error_kind,
                    "Bot API request failed"
                );
            }
        }
        result
    }
}
