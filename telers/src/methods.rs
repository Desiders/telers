//! Build a Telegram request, then send it with [`Bot::send`](crate::Bot::send).
//!
//! # Reply to an update
//!
//! Import [`telers::prelude::*`](crate::prelude) to use the shortcuts.
//! They fill in IDs from the event and return builders you can customize.
//!
//! | Shortcut | Request |
//! | --- | --- |
//! | `message.answer("Hi")` | [`SendMessage`] to the same chat |
//! | `message.reply("Hi")` | [`SendMessage`] as a reply to this message |
//! | `message.answer_photo(file)` | [`SendPhoto`] with an [`InputFile`](crate::types::InputFile) |
//! | `message.copy_to(chat_id)` or `message.forward(chat_id)` | [`CopyMessage`] or [`ForwardMessage`] |
//! | `message.edit_text().text("Updated")` | [`EditMessageText`] for this message |
//! | `query.answer().text("Done")` | [`AnswerCallbackQuery`] for a button click |
//!
//! ```rust
//! use telers::prelude::*;
//!
//! async fn reply(bot: Bot, message: Message) -> HandlerResult<()> {
//!     let request = message.reply("Hello!").disable_notification(true);
//!     let sent = bot.send(request).await?;
//!     bot.send(sent.edit_text().text("Updated")).await?;
//!     Ok(())
//! }
//! # use telers::types::{ChatPrivate, InputFile, MessageText};
//! # let message = MessageText::new(1, 0, ChatPrivate::new(42), "Hi");
//! # assert!(message.answer("Hi").reply_parameters.is_none());
//! # assert!(message.reply("Hi").reply_parameters.is_some());
//! # let _ = message.answer_photo(InputFile::fs("photo.jpg"));
//! # let _ = message.copy_to(42_i64);
//! # let _ = message.forward(42_i64);
//! ```
//!
//! # Send without an incoming message
//!
//! Construct the method directly and specify the destination. Use an
//! `_option` setter to pass an optional value or clear a field with `None`.
//!
//! ```rust
//! use telers::methods::SendMessage;
//!
//! let silent = Some(true);
//! let request = SendMessage::new("Daily report")
//!     .chat_id(42_i64)
//!     .disable_notification_option(silent);
//! assert_eq!(request.disable_notification, Some(true));
//! ```
//!
//! See [`client`](crate::client) for timeouts, retries and file transfers.
pub use telers_methods::methods::*;

pub(crate) mod non_telegram;
pub use non_telegram::{base, TelegramMethod};
