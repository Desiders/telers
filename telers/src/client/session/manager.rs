//! Run outgoing middleware around a session's [`Session::make_request`].

use super::{
    middleware::{DynMiddleware, Next, RequestContext, RequestMiddleware},
    Session,
};
use crate::{
    errors::SessionErrorKind,
    methods::{Response, TelegramMethod},
    Bot,
};

use std::{any::type_name, sync::Arc};

/// A session with outgoing middleware shared across bot clones.
///
/// [`Bot::with_client`] wraps any client automatically. Register middleware
/// with [`Bot::on_middleware`] or use a manager directly with [`Self::make_request`].
#[derive(Clone, Default)]
pub struct SessionManager<S> {
    session: S,
    middlewares: Arc<Vec<Arc<dyn DynMiddleware>>>,
}

impl<S> SessionManager<S> {
    /// Wrap a session without any middleware.
    #[must_use]
    pub fn new(session: S) -> Self {
        Self {
            session,
            middlewares: Arc::default(),
        }
    }

    /// Access the underlying session, for example to stream a file.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.session
    }

    /// Append middleware in registration order. Existing clones keep their chain.
    pub fn register(&mut self, middleware: impl RequestMiddleware) -> &mut Self {
        Arc::make_mut(&mut self.middlewares).push(Arc::new(middleware));
        self
    }
}

impl<S: Session> SessionManager<S> {
    /// Run middleware around a single request, including parsing and validation.
    ///
    /// # Errors
    /// Returns session and middleware errors, including a replacement result
    /// of the wrong type for the requested method.
    pub async fn make_request<Client, T>(
        &self,
        bot: &Bot<Client>,
        method: T,
        timeout: Option<f32>,
    ) -> Result<Response<T::Return>, SessionErrorKind>
    where
        Client: Session,
        T: TelegramMethod + Send + Sync,
        T::Method: Send + Sync,
        T::Return: Send + 'static,
    {
        if self.middlewares.is_empty() {
            return self.session.make_request(bot, method, timeout).await;
        }

        let request = RequestContext {
            bot_id: bot.id,
            method_name: method.method_name(),
            timeout,
        };
        let next = Next {
            middlewares: &self.middlewares,
            send: Box::new(move |timeout| {
                Box::pin(async move {
                    let response = self.session.make_request(bot, method, timeout).await?;
                    Ok(Response {
                        ok: response.ok,
                        result: response.result.map(|value| Box::new(value) as _),
                        description: response.description,
                        error_code: response.error_code,
                        parameters: response.parameters,
                    })
                })
            }),
        };
        let response = next.run(request).await?;
        // A middleware can return without reaching Session::check_response.
        let (true, Some(result)) = (response.ok, response.result) else {
            return Err(anyhow::anyhow!(
                "Middleware returned an invalid success response for {}",
                request.method_name
            )
            .into());
        };
        let result = result.downcast::<T::Return>().map_err(|_| {
            anyhow::anyhow!(
                "Middleware returned the wrong result type for {} (expected {})",
                request.method_name,
                type_name::<T::Return>(),
            )
        })?;
        Ok(Response {
            ok: response.ok,
            result: Some(*result),
            description: response.description,
            error_code: response.error_code,
            parameters: response.parameters,
        })
    }

    /// Run the request chain and extract the method's typed result.
    ///
    /// # Errors
    /// Returns errors from [`Self::make_request`] or an invalid middleware response.
    pub async fn make_request_and_get_result<Client, T>(
        &self,
        bot: &Bot<Client>,
        method: T,
        timeout: Option<f32>,
    ) -> Result<T::Return, SessionErrorKind>
    where
        Client: Session,
        T: TelegramMethod + Send + Sync,
        T::Method: Send + Sync,
        T::Return: Send + 'static,
    {
        if self.middlewares.is_empty() {
            return self
                .session
                .make_request_and_get_result(bot, method, timeout)
                .await;
        }

        let response = self.make_request(bot, method, timeout).await?;
        response
            .result
            .ok_or_else(|| anyhow::anyhow!("Middleware returned an empty result").into())
    }
}
