//! Tools for messages, links and bot setup.
//!
//! | Task | Use |
//! | --- | --- |
//! | Format outgoing text or recover formatting from a message | [`text`] |
//! | Arrange inline buttons or a reply keyboard | [`keyboard`] |
//! | Send photos or videos as an album | [`MediaGroupBuilder`] |
//! | Show a typing indicator during a slow operation | [`ChatActionSender`] |
//! | Pass a payload to `/start` or open a Mini App | [`deep_linking`] |
//! | Check a token's format or read the bot ID | [`token`] |
//!
//! With `signal`, pass `shutdown_signal()` to
//! [`with_graceful_shutdown`](crate::dispatcher::ServePolling::with_graceful_shutdown).
//! With `webapp-validation`, use `safe_parse_webapp_init_data` to verify and parse
//! Mini App data or `check_signature` to verify login widget fields.

mod error;
#[cfg(feature = "redis-storage")]
mod redis;

pub(crate) use error::format_error_report;
#[cfg(feature = "redis-storage")]
pub(crate) use redis::create_redis_pool;

pub mod chat_action;
pub mod deep_linking;
pub mod keyboard;
pub mod media_group;
pub mod text;
pub mod token;

pub use chat_action::{ChatActionGuard, ChatActionSender};
pub use deep_linking::{
    create_deep_link, create_start_link, create_startapp_link, create_startgroup_link,
    decode_payload, encode_payload, validate_payload, DeepLinkError, DEEPLINK_PAYLOAD_LENGTH,
};
pub use keyboard::{InlineKeyboardBuilder, KeyboardBuilder, ReplyKeyboardBuilder};
pub use media_group::MediaGroupBuilder;

#[cfg(feature = "signal")]
pub mod signal;

#[cfg(feature = "webapp-validation")]
pub mod web_app;

#[cfg(feature = "signal")]
pub use signal::shutdown_signal;

#[cfg(feature = "webapp-validation")]
pub use web_app::{
    check_signature, check_webapp_signature, safe_parse_webapp_init_data, WebAppChat,
    WebAppInitData, WebAppUser, WebAppValidationError,
};
