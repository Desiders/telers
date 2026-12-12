//! Read Telegram objects and build message content.
//!
//! # Read an incoming message
//!
//! [`Message`] is an enum. Use its accessors to read fields across different
//! kinds of message. If a handler only accepts one kind, [filter and extract](crate::extractor)
//! a specific type such as [`MessageText`] or [`MessagePhoto`].
//!
//! ```rust
//! use telers::types::Message;
//!
//! fn preview(message: &Message) -> Option<&str> {
//!     message.text().or_else(|| message.caption())
//! }
//! ```
//!
//! The [prelude](crate::prelude) imports [`MessageShortcuts`] and
//! [`CallbackQueryShortcuts`] to [reply to an event](crate::methods), and
//! [`MessageRenderers`] to [recover formatted text](crate::utils::text).
//!
//! # Build a keyboard
//!
//! Pass required fields to `new`, then chain setters for optional fields.
//! Here the button opens a URL. For a button that sends data back to your
//! bot, see [callback data](crate::callback_data).
//!
//! ```rust
//! use telers::types::{InlineKeyboardButton, InlineKeyboardMarkup};
//!
//! let docs = InlineKeyboardButton::new("API docs").url("https://core.telegram.org/bots/api");
//! let keyboard = InlineKeyboardMarkup::new([[docs]]);
//! assert_eq!(keyboard.inline_keyboard.len(), 1);
//! ```
//!
//! For dynamic rows, use the [keyboard builders](crate::utils::keyboard).
//! The data types are also available separately in `telers-types`.
pub use telers_types::types::*;

pub(crate) mod to_methods;
pub use to_methods::{CallbackQueryShortcuts, MessageRenderers, MessageShortcuts};
