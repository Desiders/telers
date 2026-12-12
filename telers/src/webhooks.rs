//! Receive updates over HTTP.
//!
//! Enable `webhooks-axum` for the Axum adapter. Register your public HTTPS
//! URL with [`SetWebhook`](crate::methods::SetWebhook) and mount the matching path
//! on your server. Configure the same secret token on both sides.
//!
//! For other servers, deserialize the request body as an [`Update`](crate::types::Update)
//! after verifying the request, then call [`Dispatcher::feed_update`](crate::Dispatcher::feed_update).

pub(crate) mod secret;

#[cfg(feature = "axum")]
pub mod axum;
