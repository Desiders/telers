//! Send Telegram requests with or without a dispatcher.
//!
//! [`Bot::from_env`] reads `BOT_TOKEN`. Use [`Bot::from_env_by_key`] for a
//! different variable or [`Bot::new`] for a token you already have.
//!
//! ```no_run
//! use telers::{methods::SendMessage, Bot};
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), telers::errors::SessionErrorKind> {
//!     let bot = Bot::from_env();
//!     bot.send(SendMessage::new("Build finished").chat_id("@my_channel"))
//!         .await?;
//!     Ok(())
//! }
//! ```
//!
//! # Requests
//!
//! - To reply in a handler, use the [message and callback shortcuts](crate::methods).
//! - To limit a request's duration, use [`Bot::send_with_timeout`] (seconds).
//!   For retries on selected Telegram errors, use [`Bot::send_with_retry`]
//!   with a [`RetryPolicy`]. [`Bot::send_with_timeout_and_retry`] combines both.
//! - To use a proxy or a local Bot API server, pass a [`Reqwest`] session
//!   configured with [`Reqwest::with_proxy`] or [`Reqwest::with_api_server`]
//!   to [`Bot::with_client`].
//! - To log outgoing requests, use [`Bot::on_request_middleware`] with
//!   [`Logging`](crate::middlewares::request::Logging).
//!   See [outgoing middleware](crate::middlewares::request) for a custom example.
//!
//! # Files
//!
//! Use [`InputFile`](crate::types::InputFile) to send a file by ID, URL, path,
//! bytes or stream. Use [`Bot::download`] with a file ID or a file object to
//! get a [`FileDownload`]. Save it with [`FileDownload::to_path`] or read its
//! [`bytes`](FileDownload::bytes).
//!
//! See the [upload](https://github.com/Desiders/telers/tree/dev-1.x/examples/input_file)
//! and [download](https://github.com/Desiders/telers/tree/dev-1.x/examples/download_file) examples.

pub mod bot;
pub mod session;
pub mod telegram;

pub use bot::{download::FileDownload, Bot, RetryPolicy};
pub use session::{Reqwest, Session, SessionManager};

// Re-exported because [`Bot::token`] returns a [`SecretString`], so users need these to read the
// token without adding a direct `secrecy` dependency.
pub use secrecy::{ExposeSecret, SecretString};

// Re-exported because [`Reqwest::with_proxy`] takes a [`Proxy`], so users need it to configure
// a proxy without adding a direct `reqwest` dependency.
pub use reqwest::Proxy;
