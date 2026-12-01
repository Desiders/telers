//! Common types for handlers and routing, with message and callback query helper traits.
//!
//! ```rust
//! use telers::prelude::*;
//!
//! async fn greet(bot: Bot, message: Message) -> HandlerResult<()> {
//!     bot.send(message.reply("Hello!")).await?;
//!     Ok(())
//! }
//! ```

pub use crate::{
    enums::UpdateType,
    event::{
        telegram::{Handler, HandlerResult},
        EventReturn,
    },
    filters::Filter as _,
    types::{
        CallbackQuery, CallbackQueryShortcuts as _, Message, MessageRenderers as _,
        MessageShortcuts as _, Update,
    },
    Bot, Dispatcher, Extension, Extensions, Router,
};
