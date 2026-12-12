//! Mount a bot on an Axum server with the `webhooks-axum` feature.
//!
//! [`get_updates_router`] creates a POST route. [`UpdatesHandler`] checks the
//! configured secret, parses the update and passes it to the dispatcher.
//! By default, the handler acknowledges valid updates without waiting for processing to finish.
//!
//! ```rust
//! use telers::{
//!     prelude::*,
//!     webhooks::axum::{get_updates_router, UpdatesHandler},
//! };
//!
//! fn app(bot: Bot, router: Router, secret: String) -> axum::Router {
//!     let dispatcher = Dispatcher::from_router(bot.clone(), router);
//!     let handler = UpdatesHandler::new(bot, dispatcher).secret_token(secret);
//!     axum::Router::new().route("/updates", get_updates_router(handler))
//! }
//! ```
//!
//! Mounting a route does not register it with Telegram. Use
//! [`SetWebhook`](crate::methods::SetWebhook) with a URL ending in `/updates`,
//! the same secret and the update types you want. The dispatcher's polling
//! subscriptions do not configure the webhook.
//!
//! See the [webhook example](https://github.com/Desiders/telers/tree/dev-1.x/examples/axum_webhook)
//! for registration, startup and shutdown.

mod handler;

pub use handler::{get_updates_router, UpdatesHandler};
