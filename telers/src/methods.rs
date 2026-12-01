//! Telegram Bot API methods and their request builders.
//!
//! This module re-exports all generated method structs from the `crate::methods` module.
//! Each method follows a builder style:
//! - required arguments are passed to `new(...)`
//! - optional arguments are set by chainable builder methods
//! - optional fields also have `_option(...)` variants to pass `Option<T>` directly
//!   (including `None` to clear/unset a field)
//!
//! When responding to an event, [`MessageShortcuts`](crate::types::MessageShortcuts) and
//! [`CallbackQueryShortcuts`](crate::types::CallbackQueryShortcuts) fill identifiers from the event.
//! They return these same method builders and are included in [`prelude`](crate::prelude).
//!
//! # Examples
//! ```rust
//! use telers::prelude::*;
//!
//! async fn reply(bot: Bot, message: Message) -> HandlerResult<()> {
//!     bot.send(message.reply("Hello!").disable_notification(true))
//!         .await?;
//!     Ok(())
//! }
//!
//! async fn answer_callback(bot: Bot, query: CallbackQuery) -> HandlerResult<()> {
//!     bot.send(query.answer().text("Done")).await?;
//!     Ok(())
//! }
//! ```
//!
//! ```rust
//! use telers::{errors::SessionErrorKind, methods::SendMessage, Bot};
//!
//! async fn send_text(bot: Bot) -> Result<(), SessionErrorKind> {
//!     let request = SendMessage::new("Hello world!")
//!         .chat_id(1_i64)
//!         // Regular builder setter.
//!         .disable_notification(true)
//!         // `_option(...)` variant for Option<T> values.
//!         .disable_notification_option(Some(true));
//!
//!     bot.send(request).await?;
//!     Ok(())
//! }
//! ```
pub use telers_methods::methods::*;

pub(crate) mod non_telegram;
pub use non_telegram::{base, TelegramMethod};
