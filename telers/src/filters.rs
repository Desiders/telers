//! Choose which updates reach a handler.
//!
//! Put a filter on [`Handler::filter`](crate::event::telegram::Handler::filter)
//! to skip just that handler when the check fails. Use
//! [`Observer::filter`](crate::event::telegram::Observer::filter) for a shared
//! condition. On a message observer this also gates [child routers](crate::router#nested-routers)
//! for that event.
//!
//! | Match | Filter |
//! | --- | --- |
//! | Exact text, a substring, a prefix, a suffix or a regex | [`Text`] |
//! | Content such as a photo or sticker | [`MessageType`] |
//! | A chat category or sender | [`ChatType`], [`User`] |
//! | A change in membership status | [`ChatMemberUpdated`] |
//! | A [bot command](crate::command) or [start link](crate::utils::deep_linking) | [`Command`], [`CommandStart`] |
//! | A [typed button payload](crate::callback_data) | [`CallbackData`] |
//! | A [conversation step](crate::fsm) | [`State`] |
//! | An [error](crate::router#error-handling) by type or text | [`ErrorType`], [`ErrorMessage`] |
//!
//! # Combine conditions
//!
//! Every filter on a handler must pass. Here only private messages that
//! reply to another message reach `on_reply`.
//!
//! ```rust
//! use telers::{
//!     enums::ChatType,
//!     filters::{self, SmartFilter},
//!     prelude::*,
//! };
//!
//! async fn on_reply(bot: Bot, message: Message) -> HandlerResult<()> {
//!     bot.send(message.answer("Reply received")).await?;
//!     Ok(())
//! }
//!
//! let router: Router = Router::new("main").on_message(|observer| {
//!     observer.register(
//!         Handler::new(on_reply)
//!             .filter(filters::ChatType::one(ChatType::Private))
//!             .filter(SmartFilter::update().message().reply_to_message().is_some()),
//!     )
//! });
//! ```
//!
//! Use [`Filter::and`], [`Filter::or`] and [`Filter::invert`] to combine
//! checks. For conditions on nested fields, follow a [`SmartFilter`] path
//! and add a [predicate](smart::core). Implement [`Filter`] for checks that
//! need the whole [request](crate::Request), such as looking up permissions.

pub mod base;
pub mod callback_data;
pub mod chat_member_updated;
pub mod chat_type;
pub mod command;
pub mod error;
pub mod logical;
pub mod message_type;
pub mod smart;
pub mod state;
pub mod text;
pub mod user;

pub use base::{Filter, FilterResult};
pub use callback_data::CallbackData;
pub use chat_member_updated::ChatMemberUpdated;
pub use chat_type::ChatType;
pub use command::{
    Builder as CommandBuilder, Command, CommandObject, CommandStart, DeepLink,
    StartBuilder as CommandStartBuilder,
};
pub use error::{ErrorMessage, ErrorType};
pub use logical::{And, Invert, Or};
pub use message_type::MessageType;
pub use smart::SmartFilter;
pub use state::State;
pub use text::{Builder as TextBuilder, Text};
pub use user::{Builder as UserBuilder, User};
