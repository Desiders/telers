//! Format outgoing text or recover formatting from a message.
//!
//! # Compose text
//!
//! Use [`Builder`] with [`HTMLFormatter`] or [`MarkdownFormatter`] and set
//! the matching [`ParseMode`](crate::enums::ParseMode) on the request.
//! [`quote`](Builder::quote) escapes input for that mode.
//! [`text`](Builder::text) appends it verbatim, including markup.
//!
//! ```rust
//! use telers::{
//!     enums::ParseMode,
//!     methods::SendMessage,
//!     utils::text::{Builder, HTMLFormatter},
//! };
//!
//! let text = Builder::new(HTMLFormatter::new())
//!     .bold("Team")
//!     .text(": ")
//!     .quote("Alice & Bob");
//! assert_eq!(text.get_text(), "<b>Team</b>: Alice &amp; Bob");
//!
//! let request = SendMessage::new(text.get_text())
//!     .chat_id(42_i64)
//!     .parse_mode(ParseMode::HTML);
//! ```
//!
//! # Recover formatting
//!
//! The [prelude](crate::prelude) brings [`MessageRenderers`](crate::types::MessageRenderers)
//! into scope. Use `html_text()` or `markdown_text()` for a message body
//! and `html_caption()` or `markdown_caption()` for a caption. If you already
//! have the text and its entities, use [`Renderer`] directly.
//!
//! ```rust
//! use telers::{enums::ParseMode, prelude::*};
//!
//! async fn repeat(bot: Bot, message: Message) -> HandlerResult<()> {
//!     if let Some(html) = message.html_text().or_else(|| message.html_caption()) {
//!         bot.send(message.answer(html).parse_mode(ParseMode::HTML))
//!             .await?;
//!     }
//!     Ok(())
//! }
//! ```

pub mod builder;
pub mod formatter;
pub mod html_formatter;
pub mod markdown_formatter;
pub mod render;

pub use builder::Builder;
pub use formatter::{ErrorKind as FormatterErrorKind, Formatter};
pub use html_formatter::{
    blockquote as html_blockquote, bold as html_bold, code as html_code,
    custom_emoji as html_custom_emoji, expandable_blockquote as html_expandable_blockquote,
    italic as html_italic, pre as html_pre, pre_language as html_pre_language, quote as html_quote,
    spoiler as html_spoiler, strikethrough as html_strikethrough, text_link as html_text_link,
    text_mention as html_text_mention, underline as html_underline, Formatter as HTMLFormatter,
};
pub use markdown_formatter::{
    blockquote as markdown_blockquote, bold as markdown_bold, code as markdown_code,
    custom_emoji as markdown_custom_emoji, expandable_blockquote as markdown_expandable_blockquote,
    italic as markdown_italic, pre as markdown_pre, pre_language as markdown_pre_language,
    quote as markdown_quote, spoiler as markdown_spoiler, strikethrough as markdown_strikethrough,
    text_link as markdown_text_link, text_mention as markdown_text_mention,
    underline as markdown_underline, Formatter as MarkdownFormatter,
};
pub use render::Renderer;
