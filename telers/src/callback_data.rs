//! Pass typed data from an inline button to a callback handler.
//!
//! Give each action a distinct prefix with the [`CallbackData`](crate::CallbackData)
//! derive. [`pack`](CallbackData::pack) builds the string Telegram sends back
//! when someone presses the button. The [filter](crate::filters::CallbackData)
//! unpacks it and supplies the handler argument. Unrelated or malformed payloads
//! skip this handler.
//!
//! ```rust
//! use telers::{
//!     callback_data::CallbackData, filters, prelude::*,
//!     types::{InlineKeyboardButton, InlineKeyboardMarkup},
//! };
//!
//! #[derive(Clone, telers::CallbackData)]
//! #[callback_data(prefix = "page")]
//! struct Page {
//!     number: u32,
//! }
//!
//! let data = Page { number: 2 }.pack().unwrap();
//! assert_eq!(data, "page:2");
//! assert_eq!(Page::unpack(&data).unwrap().number, 2);
//! let next = InlineKeyboardButton::new("Next").callback_data(data);
//! let keyboard = InlineKeyboardMarkup::new([[next]]);
//!
//! async fn show_page(bot: Bot, query: CallbackQuery, page: Page) -> HandlerResult<()> {
//!     bot.send(query.answer().text(format!("Page {}", page.number))).await?;
//!     Ok(())
//! }
//!
//! let router: Router = Router::new("pages").on_callback_query(|observer| {
//!     observer.register(Handler::new(show_page).filter(filters::CallbackData::<Page>::new()))
//! });
//! # let message = telers::types::MessageText::new(1, 0, telers::types::ChatPrivate::new(42), "Hi");
//! # let _ = message.answer("Page 1").reply_markup(keyboard);
//! ```
//!
//! Attach the keyboard with `message.answer("Page 1").reply_markup(keyboard)`.
//! For more layouts, see the [keyboard builders](crate::utils::keyboard).
//!
//! Keep the packed string within [64 bytes](MAX_CALLBACK_LENGTH), including
//! the prefix. Neither the prefix nor values can contain the separator (`:` by default).
//! Use [`CallbackAnswer`](crate::middlewares::inner::CallbackAnswer) if every
//! matched handler should send the same acknowledgement.

/// Maximum length of the callback data string in bytes
/// (<https://core.telegram.org/bots/api#callbackquery>)
pub const MAX_CALLBACK_LENGTH: usize = 64;

/// Default separator used to join the prefix and values in the callback data string
pub const DEFAULT_SEPARATOR: char = ':';

/// An error that can occur while packing or unpacking [`CallbackData`].
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum CallbackDataError {
    /// The prefix or a value contains the separator character
    #[error("Value `{0}` contains the separator `{1}`")]
    SeparatorInValue(Box<str>, char),
    /// The callback data string is too long, the maximum length is [`MAX_CALLBACK_LENGTH`] bytes
    #[error("Callback data is too long: {length} bytes, but the maximum is {max} bytes")]
    TooLong {
        /// Length of the callback data string in bytes
        length: usize,
        /// Maximum length of the callback data string in bytes ([`MAX_CALLBACK_LENGTH`])
        max: usize,
    },
    /// The callback data string has a prefix that doesn't match the expected prefix
    #[error(
        "Callback data prefix mismatch: expected `{expected}`, but got `{actual}`. It looks like \
         this callback data belongs to another callback data type or was corrupted"
    )]
    PrefixMismatch {
        /// Expected prefix
        expected: Box<str>,
        /// Actual prefix of the callback data string
        actual: Box<str>,
    },
    /// The callback data string doesn't contain the expected number of values
    #[error("Callback data contains {actual} values, but {expected} are expected")]
    FieldCountMismatch {
        /// Number of expected values (the number of fields in the struct)
        expected: usize,
        /// Number of values in the callback data string
        actual: usize,
    },
    /// A field value can't be parsed from the callback data string
    #[error("Failed to parse value `{value}` of the field `{field}`")]
    InvalidValue {
        /// Name of the field
        field: &'static str,
        /// Value that can't be parsed
        value: Box<str>,
    },
}

/// Encodes a field value to a string representation and parses it back.
///
/// This trait is implemented for the primitive types which are safe to use
/// in callback data strings. Implement it for your types if you want to use them
/// as fields of [`CallbackData`] structs.
pub trait CallbackDataValue: Sized {
    /// Encodes the value to a string representation
    ///
    /// # Errors
    /// If the value can't be encoded, for example, if it contains the [`DEFAULT_SEPARATOR`]
    fn encode(&self) -> Result<String, CallbackDataError>;

    /// Parses the value from a string representation
    ///
    /// # Errors
    /// If the value can't be parsed from the string
    fn decode(value: &str, field: &'static str) -> Result<Self, CallbackDataError>;
}

/// A trait for types that can be packed to a callback data string and unpacked from it.
///
/// The easiest way to implement this trait is to use the [`CallbackData`] derive macro.
///
/// [`CallbackData`]: derive@crate::CallbackData
pub trait CallbackData: Sized {
    /// Prefix of the callback data string, which is used to identify the callback data type
    const PREFIX: &'static str;

    /// Separator used to join the prefix and values in the callback data string
    const SEPARATOR: char = DEFAULT_SEPARATOR;

    /// Packs the struct to a callback data string
    ///
    /// # Errors
    /// - If the prefix or a value contains the separator character
    /// - If the resulting string is longer than [`MAX_CALLBACK_LENGTH`] bytes
    fn pack(&self) -> Result<String, CallbackDataError>;

    /// Unpacks the callback data string to the struct
    ///
    /// # Errors
    /// - If the prefix of the callback data string doesn't match [`CallbackData::PREFIX`]
    /// - If the number of values doesn't match the number of fields
    /// - If a value can't be parsed to the field type
    fn unpack(value: &str) -> Result<Self, CallbackDataError>;
}

impl CallbackDataValue for String {
    #[inline]
    fn encode(&self) -> Result<String, CallbackDataError> {
        if self.contains(DEFAULT_SEPARATOR) {
            Err(CallbackDataError::SeparatorInValue(
                self.as_str().into(),
                DEFAULT_SEPARATOR,
            ))
        } else {
            Ok(self.clone())
        }
    }

    #[inline]
    fn decode(value: &str, _field: &'static str) -> Result<Self, CallbackDataError> {
        Ok(value.into())
    }
}

impl CallbackDataValue for Box<str> {
    #[inline]
    fn encode(&self) -> Result<String, CallbackDataError> {
        if self.contains(DEFAULT_SEPARATOR) {
            Err(CallbackDataError::SeparatorInValue(
                self.as_ref().into(),
                DEFAULT_SEPARATOR,
            ))
        } else {
            Ok(self.to_string())
        }
    }

    #[inline]
    fn decode(value: &str, _field: &'static str) -> Result<Self, CallbackDataError> {
        Ok(value.into())
    }
}

macro_rules! impl_callback_data_value_display_parse {
    ($($ty:ty),* $(,)?) => {
        $(
            impl CallbackDataValue for $ty {
                #[inline]
                fn encode(&self) -> Result<String, CallbackDataError> {
                    Ok(self.to_string())
                }

                #[inline]
                fn decode(value: &str, field: &'static str) -> Result<Self, CallbackDataError> {
                    value
                        .parse()
                        .map_err(|_| CallbackDataError::InvalidValue {
                            field,
                            value: value.into(),
                        })
                }
            }
        )*
    };
}

impl_callback_data_value_display_parse!(
    i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize
);

impl CallbackDataValue for bool {
    #[inline]
    fn encode(&self) -> Result<String, CallbackDataError> {
        Ok(if *self { "1" } else { "0" }.into())
    }

    #[inline]
    fn decode(value: &str, field: &'static str) -> Result<Self, CallbackDataError> {
        match value {
            "1" => Ok(true),
            "0" => Ok(false),
            _ => Err(CallbackDataError::InvalidValue {
                field,
                value: value.into(),
            }),
        }
    }
}

impl<T: CallbackDataValue> CallbackDataValue for Option<T> {
    #[inline]
    fn encode(&self) -> Result<String, CallbackDataError> {
        match self {
            Some(value) => value.encode(),
            None => Ok(String::new()),
        }
    }

    #[inline]
    fn decode(value: &str, field: &'static str) -> Result<Self, CallbackDataError> {
        if value.is_empty() {
            Ok(None)
        } else {
            T::decode(value, field).map(Some)
        }
    }
}

/// Validates that the prefix and values don't contain the separator character,
/// joins the prefix and values with the separator,
/// and checks that the resulting string isn't longer than [`MAX_CALLBACK_LENGTH`] bytes.
///
/// This helper is used by the [`CallbackData`] implementations to pack values.
/// Prefer the [`CallbackData`] derive macro instead of implementing [`CallbackData`] manually.
///
/// # Errors
/// - If the prefix contains the separator character
/// - If a value contains the separator character
/// - If the resulting string is longer than [`MAX_CALLBACK_LENGTH`] bytes
pub fn pack_values(
    prefix: &'static str,
    separator: char,
    values: Vec<Result<String, CallbackDataError>>,
) -> Result<String, CallbackDataError> {
    if prefix.contains(separator) {
        return Err(CallbackDataError::SeparatorInValue(
            prefix.into(),
            separator,
        ));
    }

    let mut packed = Vec::with_capacity(values.len());
    for value in values {
        let value = value?;
        if value.contains(separator) {
            return Err(CallbackDataError::SeparatorInValue(value.into(), separator));
        }
        packed.push(value);
    }

    let callback_data = std::iter::once(prefix.to_string())
        .chain(packed)
        .collect::<Vec<_>>()
        .join(&separator.to_string());

    let length = callback_data.len();
    if length > MAX_CALLBACK_LENGTH {
        return Err(CallbackDataError::TooLong {
            length,
            max: MAX_CALLBACK_LENGTH,
        });
    }

    Ok(callback_data)
}

/// Splits the callback data string to the prefix and values by the separator
/// and checks that the prefix matches the expected prefix.
///
/// This helper is used by the [`CallbackData`] implementations to unpack values.
/// Prefer the [`CallbackData`] derive macro instead of implementing [`CallbackData`] manually.
///
/// # Errors
/// - If the prefix of the callback data string doesn't match the expected prefix
/// - If the number of values doesn't match the expected number of values
pub fn unpack_values<'a>(
    value: &'a str,
    prefix: &'static str,
    separator: char,
    expected_values: usize,
) -> Result<Box<[&'a str]>, CallbackDataError> {
    let mut parts = value.split(separator);

    let actual_prefix = parts.next().unwrap_or_default();
    if actual_prefix != prefix {
        return Err(CallbackDataError::PrefixMismatch {
            expected: prefix.into(),
            actual: actual_prefix.into(),
        });
    }

    let values = parts.collect::<Vec<&'a str>>();
    if values.len() != expected_values {
        return Err(CallbackDataError::FieldCountMismatch {
            expected: expected_values,
            actual: values.len(),
        });
    }

    Ok(values.into_boxed_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_values_with_separator_in_value() {
        assert!(matches!(
            pack_values("prefix", DEFAULT_SEPARATOR, vec!["value:with:separator".to_string().encode()]),
            Err(CallbackDataError::SeparatorInValue(value, ':')) if value.as_ref() == "value:with:separator",
        ));
    }

    #[test]
    fn pack_values_with_separator_in_prefix() {
        assert!(matches!(
            pack_values("pre:fix", DEFAULT_SEPARATOR, vec![]),
            Err(CallbackDataError::SeparatorInValue(value, ':')) if value.as_ref() == "pre:fix",
        ));
    }

    #[test]
    fn pack_values_too_long() {
        let values = vec!["a".repeat(MAX_CALLBACK_LENGTH).encode()];
        let expected_length = MAX_CALLBACK_LENGTH + "prefix".len() + 1;
        assert!(matches!(
            pack_values("prefix", DEFAULT_SEPARATOR, values),
            Err(CallbackDataError::TooLong {
                length,
                max: MAX_CALLBACK_LENGTH,
            }) if length == expected_length,
        ));
    }

    #[test]
    fn unpack_values_with_prefix_mismatch() {
        assert!(matches!(
            unpack_values("wrong_prefix:value", "prefix", DEFAULT_SEPARATOR, 1),
            Err(CallbackDataError::PrefixMismatch {
                ref expected,
                ref actual,
            }) if expected.as_ref() == "prefix" && actual.as_ref() == "wrong_prefix",
        ));
    }

    #[test]
    fn unpack_values_with_field_count_mismatch() {
        assert!(matches!(
            unpack_values("prefix:value1:value2", "prefix", DEFAULT_SEPARATOR, 1),
            Err(CallbackDataError::FieldCountMismatch {
                expected: 1,
                actual: 2,
            }),
        ));
    }

    #[test]
    fn pack_and_unpack_values() {
        assert_eq!(
            pack_values(
                "prefix",
                DEFAULT_SEPARATOR,
                vec!["value1".to_string().encode(), "value2".to_string().encode()]
            )
            .unwrap(),
            "prefix:value1:value2",
        );

        let values = unpack_values("prefix:value1:value2", "prefix", DEFAULT_SEPARATOR, 2).unwrap();
        assert_eq!(values.as_ref(), ["value1", "value2"]);
    }

    #[test]
    fn value_encode_decode_roundtrip() {
        assert_eq!(String::from("test").encode().unwrap(), "test");
        assert_eq!(Box::<str>::from("test").encode().unwrap(), "test");
        assert_eq!(1i32.encode().unwrap(), "1");
        assert_eq!(true.encode().unwrap(), "1");
        assert_eq!(false.encode().unwrap(), "0");
        assert_eq!(Some(1i32).encode().unwrap(), "1");
        assert_eq!(None::<i32>.encode().unwrap(), "");

        assert_eq!(i32::decode("42", "field").unwrap(), 42);
        assert!(bool::decode("1", "field").unwrap());
        assert!(!bool::decode("0", "field").unwrap());
        assert_eq!(Option::<i32>::decode("", "field").unwrap(), None);
        assert_eq!(Option::<i32>::decode("42", "field").unwrap(), Some(42));

        assert!(i32::decode("nope", "field").is_err());
        assert!(bool::decode("true", "field").is_err());
    }
}
