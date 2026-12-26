//! This module contains the [`ErrorKind`] enum,
//! which is a wrapper for any error that can occur when processing sending request to the Telegram Bot API and parsing responses from it.
//! Usually it's a wrapper for [`TelegramErrorKind`] errors,
//! but it can also been a wrapper for any other error that can occur when sending request or parsing response, for example [`crate::serialization::Error`].
//!
//! Possible Telegram Bot API errors are described in enum [`TelegramErrorKind`], check it out.

use super::TelegramErrorKind;

use anyhow;
use thiserror;

/// A wrapper for any error that can occur when processing sending request to the Telegram Bot API and parsing responses from it.
/// Usually it's a wrapper for [`TelegramErrorKind`] errors,
/// but it can also been a wrapper for any other error that can occur when sending request or parsing response, for example [`crate::serialization::Error`].
/// Possible Telegram Bot API errors are described in enum [`TelegramErrorKind`], check it out.
#[derive(Debug, thiserror::Error, strum_macros::AsRefStr)]
#[strum(serialize_all = "snake_case")]
pub enum ErrorKind {
    /// Error while sending request or decoding response
    #[error(transparent)]
    Client(#[from] anyhow::Error),
    /// Error while parsing JSON
    #[error(transparent)]
    Parse(#[from] crate::serialization::Error),
    /// Error by Telegram API
    #[error(transparent)]
    Telegram(#[from] TelegramErrorKind),
}
