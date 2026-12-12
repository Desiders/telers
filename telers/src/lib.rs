//! Build asynchronous bots for the [Telegram Bot API](https://core.telegram.org/bots/api).
//!
//! Use [`Bot`] alone to [send requests](client). For an interactive bot, a
//! [`Dispatcher`] feeds updates to a [`Router`]. The router checks [filters]
//! and calls a handler with the [arguments it declares](extractor).
//!
//! # Quick start
//!
//! Add `telers` and `tokio` (features `macros` and `rt`). Set `BOT_TOKEN`
//! to the token from [@BotFather](https://t.me/BotFather). Run this bot
//! and send it `/start`.
//!
//! ```no_run
//! use telers::{filters::CommandStart, prelude::*};
//!
//! async fn greet(bot: Bot, message: Message) -> HandlerResult<()> {
//!     bot.send(message.reply("Hello!")).await?;
//!     Ok(())
//! }
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() {
//!     let bot = Bot::from_env();
//!     let router = Router::new("main").on_message(|observer| {
//!         observer.register(Handler::new(greet).filter(CommandStart::default()))
//!     });
//!
//!     Dispatcher::from_router(bot, router)
//!         .run_polling()
//!         .await
//!         .expect("Polling failed");
//! }
//! ```
//!
//! The [prelude] imports the handler types and reply shortcuts.
//! `message.reply` builds a request. [`Bot::send`] sends it.
//!
//! # Build a bot
//!
//! | I want to… | Start here |
//! | --- | --- |
//! | Handle `/help`, typed arguments or a `/start` payload | [Commands](command) · [Deep links](utils::deep_linking) |
//! | Route text, photos or replies to different handlers | [Filters](filters) · [Handler order](router) |
//! | Add inline buttons and handle clicks | [Keyboards](utils::keyboard) · [Callback data](callback_data) |
//! | Share configuration or a database pool | [Extensions](extensions) |
//! | Pass data from middleware to a handler | [Middleware](middlewares) · [Named values](context) |
//! | Ask a series of questions or build menus | [Conversation state](fsm) · [Dialog example](https://github.com/Desiders/telers/tree/dev-1.x/examples/dialogs_mega) |
//! | Read, reply to or edit a message | [Types](types) · [Methods](methods) · [Formatting](utils::text) |
//! | Upload files, download photos or send albums | [Files](client#files) · [Media groups](utils::media_group) |
//!
//! # Run and troubleshoot
//!
//! - Choose [polling or webhooks](dispatcher), configure [shutdown](dispatcher#startup-and-shutdown)
//!   or [test a handler offline](Dispatcher::feed_update).
//! - Find out [why a handler was skipped](router#routing-diagnostics) or
//!   [handle errors](router#error-handling) from [requests and handlers](errors).
//! - Browse the [runnable examples](https://github.com/Desiders/telers/tree/dev-1.x/examples).
//!
//! # Cargo features
//!
//! Defaults are `serde` and `default-tls` (native TLS). When disabling defaults,
//! choose a serialization backend (`serde` or `deser`) and a TLS backend for HTTPS
//! (`default-tls` or `rustls-tls`). If both serializers are enabled, `deser` takes precedence.
//!
//! | Feature | Enables |
//! | --- | --- |
//! | `memory-storage` | In-memory [FSM storage](fsm::storage) |
//! | `redis-storage` | Redis for [FSM storage](fsm::storage) and shared [rate limits](throttling) |
//! | `storages` | Both storage backends |
//! | `signal`, `default-signal` | A shutdown future, or automatic signal handling respectively |
//! | `full` | `storages` and `default-signal` |
//! | `webhooks-axum` | [Axum webhook](https://github.com/Desiders/telers/tree/dev-1.x/examples/axum_webhook) support |
//! | `webapp-validation` | [Mini App and login widget verification](utils) |
//! | `socks` | SOCKS support for [proxies](client::Reqwest::with_proxy) |
//!
//! Enable webhooks, Web App validation and SOCKS separately even with `full`.

extern crate self as telers;

mod serializers;

pub(crate) mod any;

#[macro_use]
pub(crate) mod macros;

pub mod callback_data;
pub mod client;
pub mod command;
pub mod context;
pub mod dispatcher;
pub mod enums;
pub mod errors;
pub mod event;
pub mod extensions;
pub mod extractor;
pub mod filters;
pub mod fsm;
pub mod methods;
pub mod middlewares;
pub mod prelude;
pub mod request;
pub mod router;
pub mod throttling;
mod type_extractors;
pub mod types;
pub mod utils;

#[cfg(feature = "webhooks")]
pub mod webhooks;

pub use telers_macros::{CallbackData, Command, FromContext, FromEvent, State};
pub use telers_methods::{either, Either};
pub use telers_types::serialization;

pub use client::Bot;
pub use context::Context;
pub use dispatcher::{Builder as DispatcherBuilder, Dispatcher};
pub use extensions::{Extension, Extensions};
pub use extractor::Extractor;
pub use filters::{Filter, FilterResult};
pub use fsm::Context as FSMContext;
pub use request::Request;
pub use router::{Configured as RouterConfigured, Router};

pub use callback_data::{CallbackDataError, CallbackDataValue};
pub use command::{CommandArg, CommandArgsError};
