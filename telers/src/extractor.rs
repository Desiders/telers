//! Get data by declaring it in a handler's arguments.
//!
//! Each argument tells the framework what to extract from the [`Request`].
//! Start with the event type for your observer. Add other arguments as needed.
//!
//! | I need | Handler argument |
//! | --- | --- |
//! | The bot that received the update | [`Bot`] |
//! | The original event | [`Update`](crate::types::Update) or `Arc<Update>` |
//! | A message or a button click | [`Message`](crate::types::Message) or [`CallbackQuery`](crate::types::CallbackQuery) |
//! | One kind of message | [`MessageText`](crate::types::MessageText), [`MessagePhoto`](crate::types::MessagePhoto), etc. |
//! | A parsed command or button payload | Your [command enum](crate::command) or [callback type](crate::callback_data) after its filter |
//! | Configuration, a database pool or middleware data | [`Extension<T>`](crate::extensions) by type, [`Context`] by key |
//! | Conversation state and data | [`FSMContext<S>`](crate::fsm) |
//! | The cause of a failure | [`EventErrorKind`] or [`EventError<E>`](EventError) in [`on_error`](crate::Router::on_error) |
//!
//! # Required or optional?
//!
//! A required argument that fails extraction sends the update to
//! [error handling](crate::router#error-handling). To skip non-text messages,
//! use a [`MessageType`](crate::filters::MessageType) filter before asking
//! for `MessageText`.
//!
//! ```rust
//! use telers::{enums::MessageType, filters, prelude::*, types::MessageText};
//!
//! async fn echo(bot: Bot, message: MessageText) -> HandlerResult<()> {
//!     bot.send(message.reply(message.text.as_ref())).await?;
//!     Ok(())
//! }
//!
//! let router: Router = Router::new("text").on_message(|observer| {
//!     observer.register(Handler::new(echo).filter(filters::MessageType::one(MessageType::Text)))
//! });
//! ```
//!
//! To handle more than one case in the same function, wrap the argument.
//!
//! - `Option<T>` turns **any** extraction error into `None`.
//! - `Result<T, E>` keeps the error for the handler, converted to `E`.
//! - [`Either<T, U>`](Either) tries `T` first, then `U`. If both fail, the
//!   second error reaches the router.
//!
//! ```rust
//! use telers::{prelude::*, types::MessageText};
//!
//! async fn preview(text: Option<MessageText>) {
//!     if let Some(message) = text {
//!         println!("{}", message.text);
//!     }
//! }
//! # let _: Router = Router::new("preview").on_message(|o| o.register(Handler::new(preview)));
//! ```
//!
//! # Custom arguments
//!
//! Use [`FromContext`](crate::FromContext) for a [named value](crate::context).
//! Use [`FromEvent`](crate::FromEvent) to convert an update with `From`
//! or `TryFrom`.
//!
//! ```rust
//! use telers::{prelude::*, FromEvent};
//!
//! #[derive(FromEvent)]
//! #[event(from = Update)]
//! struct UpdateId(i64);
//!
//! impl From<Update> for UpdateId {
//!     fn from(update: Update) -> Self {
//!         Self(update.update_id())
//!     }
//! }
//!
//! async fn log_update(UpdateId(id): UpdateId) -> EventReturn {
//!     println!("Received update {id}");
//!     EventReturn::Skip // Continue to the event-specific observer.
//! }
//!
//! let router: Router = Router::new("log").on_update(|o| o.register(Handler::new(log_update)));
//! ```
//!
//! Implement [`Extractor`] directly when a value needs several inputs or
//! asynchronous work. The [extractor example](https://github.com/Desiders/telers/tree/dev-1.x/examples/extractor)
//! combines values from different sources.

use crate::{
    client::{Bot, Reqwest},
    context::Context,
    either::Either,
    errors::{EventError, EventErrorKind, ExtractionError},
    extensions::Extension,
    Extensions, Request,
};

use std::{
    any::type_name,
    convert::Infallible,
    fmt::{Debug, Display},
    future::Future,
};

/// Build one handler argument from the current [`Request`].
///
/// For built-in arguments and optional values, see the [extractor guide](crate::extractor).
///
/// ```rust
/// use std::convert::Infallible;
/// use telers::{Extractor, Request};
///
/// struct UpdateId(i64);
///
/// impl Extractor for UpdateId {
///     type Error = Infallible;
///
///     async fn extract(request: &Request) -> Result<Self, Self::Error> {
///         Ok(UpdateId(request.update.update_id()))
///     }
/// }
/// ```
pub trait Extractor<Client = Reqwest>: Sized {
    type Error: Into<ExtractionError>;

    /// Extracts data to handler argument
    /// # Errors
    /// If extraction was unsuccessful
    ///
    /// Possible variants:
    /// * No found data in context by key
    /// * Data in context by key has wrong type. For example, you try to extract `i32` from `String`.
    /// * Custom user error
    fn extract(request: &Request<Client>)
        -> impl Future<Output = Result<Self, Self::Error>> + Send;
}

/// To be able to use [`Option`] as handler argument
/// This implementation will return `None` if extraction was unsuccessful, and `Some(value)` otherwise
impl<Client, T: Extractor<Client>> Extractor<Client> for Option<T>
where
    Client: Sync,
{
    type Error = Infallible;

    #[inline]
    async fn extract(request: &Request<Client>) -> Result<Self, Self::Error> {
        match T::extract(request).await {
            Ok(value) => Ok(Some(value)),
            Err(_) => Ok(None),
        }
    }
}

/// To be able to use [`Result`] as handler argument
/// This implementation will return `Ok(value)` if extraction was successful, and `Err(error)` otherwise,
/// where `error` is `T::Error` converted to `E`
impl<Client, T, E> Extractor<Client> for Result<T, E>
where
    T: Extractor<Client>,
    T::Error: Into<E>,
    Client: Sync,
{
    type Error = Infallible;

    #[inline]
    async fn extract(request: &Request<Client>) -> Result<Self, Self::Error> {
        Ok(T::extract(request).await.map_err(Into::into))
    }
}

/// To be able to use [`Either`] as handler argument
/// Extraction is attempted left-to-right: if `T` extracts successfully, [`Either::Left`] is
/// returned; otherwise `U` is tried and [`Either::Right`] is returned on success. If both
/// fail, the error from the last attempt (`U`) is returned.
impl<Client, T, U> Extractor<Client> for Either<T, U>
where
    T: Extractor<Client>,
    U: Extractor<Client>,
    Client: Sync,
{
    type Error = U::Error;

    #[inline]
    async fn extract(request: &Request<Client>) -> Result<Self, Self::Error> {
        if let Ok(value) = T::extract(request).await {
            return Ok(Either::Left(value));
        }
        U::extract(request).await.map(Either::Right)
    }
}

/// To be able to use handler without arguments
/// Handler without arguments will be called with `()` argument (unit type)
impl<Client> Extractor<Client> for () {
    type Error = Infallible;

    #[allow(clippy::manual_async_fn)]
    #[inline]
    fn extract(
        _request: &Request<Client>,
    ) -> impl Future<Output = Result<Self, Self::Error>> + Send {
        async move { Ok(()) }
    }
}

impl<Client> Extractor<Client> for Bot<Client>
where
    Client: Clone + Send,
{
    type Error = Infallible;

    #[inline]
    fn extract(
        request: &Request<Client>,
    ) -> impl Future<Output = Result<Self, Self::Error>> + Send {
        let bot = request.bot.clone();
        async move { Ok(bot) }
    }
}

impl<Client> Extractor<Client> for Context {
    type Error = Infallible;

    #[inline]
    fn extract(
        request: &Request<Client>,
    ) -> impl Future<Output = Result<Self, Self::Error>> + Send {
        let context = request.context.clone();
        async move { Ok(context) }
    }
}

impl<Client> Extractor<Client> for Extensions {
    type Error = Infallible;

    #[inline]
    fn extract(
        request: &Request<Client>,
    ) -> impl Future<Output = Result<Self, Self::Error>> + Send {
        let extensions = request.extensions.clone();
        async move { Ok(extensions) }
    }
}

impl<Client, Value> Extractor<Client> for Extension<Value>
where
    Value: Clone + Send + Sync + 'static,
{
    type Error = ExtractionError;

    fn extract(
        request: &Request<Client>,
    ) -> impl Future<Output = Result<Self, Self::Error>> + Send {
        let res = match request.extensions.get::<Value>() {
            Some(value) => Ok(Self(value.clone())),
            None => Err(ExtractionError::new(if request.extensions.is_empty() {
                format!(
                    "Failed to extract data with type {}. Extensions are empty, it looks like you \
                     forgot to add a value.",
                    type_name::<Value>()
                )
            } else {
                format!(
                    "Failed to extract data with type {}. It looks like you forgot to add a value \
                     of this type.",
                    type_name::<Value>()
                )
            })),
        };
        async move { res }
    }
}

/// To be able to use the error of the event as handler argument in the `error` observer.
/// The error is put to [`Extensions`] by the [`Dispatcher`](crate::Dispatcher) before it propagates the error event,
/// so the extraction fails in the other observers.
impl<Client> Extractor<Client> for EventErrorKind {
    type Error = ExtractionError;

    fn extract(
        request: &Request<Client>,
    ) -> impl Future<Output = Result<Self, Self::Error>> + Send {
        let res = match request.extensions.get::<Self>() {
            Some(err) => Ok(err.clone()),
            None => Err(ExtractionError::new(
                "Failed to extract the error of the event. It's available only in the `error` \
                 observer.",
            )),
        };
        async move { res }
    }
}

/// To be able to use the error of the event downcast to `E` as handler argument in the `error` observer.
/// The extraction fails if the error isn't an `E`, see [`EventError`].
impl<Client, E> Extractor<Client> for EventError<E>
where
    E: Clone + Display + Debug + Send + Sync + 'static,
{
    type Error = ExtractionError;

    fn extract(
        request: &Request<Client>,
    ) -> impl Future<Output = Result<Self, Self::Error>> + Send {
        let res = match request.extensions.get::<EventErrorKind>() {
            Some(err) => match err.downcast_ref::<E>() {
                Some(err) => Ok(Self(err.clone())),
                None => Err(ExtractionError::new(format!(
                    "Failed to extract the error of the event as `{}`. The error is `{err}`.",
                    type_name::<E>()
                ))),
            },
            None => Err(ExtractionError::new(
                "Failed to extract the error of the event. It's available only in the `error` \
                 observer.",
            )),
        };
        async move { res }
    }
}

#[allow(non_snake_case)]
mod factory_extractor {
    //! This module is used to implement [`Extractor`] for tuple arguments, each of which implements it
    //! If one of the arguments fails to extract, the whole extraction fails, and the error is returned

    use super::{ExtractionError, Extractor, Request};

    macro_rules! factory ({ $($param:ident)* } => {
        impl<Client: Sync, $($param: Extractor<Client> + Send,)*> Extractor<Client> for ($($param,)*) {
            type Error = ExtractionError;

            async fn extract(request: &Request<Client>) -> Result<Self, Self::Error> {
                Ok(($($param::extract(request).await.map_err(Into::into)?,)*))
            }
        }
    });

    // To be able to extract tuple with 1 arguments
    factory! { A }
    // To be able to extract tuple with 2 arguments
    factory! { A B }
    // To be able to extract tuple with 3 arguments
    factory! { A B C }
    // To be able to extract tuple with 4 arguments
    factory! { A B C D }
    // To be able to extract tuple with 5 arguments
    factory! { A B C D E}
    // To be able to extract tuple with 6 arguments
    factory! { A B C D E F }
    // To be able to extract tuple with 7 arguments
    factory! { A B C D E F G}
    // To be able to extract tuple with 8 arguments
    factory! { A B C D E F G H }
    // To be able to extract tuple with 9 arguments
    factory! { A B C D E F G H I}
    // To be able to extract tuple with 10 arguments
    factory! { A B C D E F G H I J }
    // To be able to extract tuple with 11 arguments
    factory! { A B C D E F G H I J K}
    // To be able to extract tuple with 12 arguments
    factory! { A B C D E F G H I J K L }
    // To be able to extract tuple with 13 arguments
    factory! { A B C D E F G H I J K L M}
    // To be able to extract tuple with 14 arguments
    factory! { A B C D E F G H I J K L M N }
    // To be able to extract tuple with 15 arguments
    factory! { A B C D E F G H I J K L M N O}
    // To be able to extract tuple with 16 arguments
    factory! { A B C D E F G H I J K L M N O P }
}

#[allow(unreachable_code, clippy::extra_unused_type_parameters)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        errors::ConvertToTypeError,
        types::{Message, MessageText, Update},
    };

    use std::sync::Arc;

    #[test]
    fn test_arg_number() {
        fn assert_impl_handler<Client, T: Extractor<Client>>(_: T) {}

        assert_impl_handler::<Reqwest, _>(());
        assert_impl_handler::<Reqwest, _>((
            (), // 1
            (), // 2
            (), // 3
            (), // 4
            (), // 5
            (), // 6
            (), // 7
            (), // 8
            (), // 9
            (), // 10
            (), // 11
            (), // 12
            (), // 13
            (), // 14
            (), // 15
            (), // 16
        ));
    }

    fn _check_bounds<Client, T: Extractor<Client>>() {
        unimplemented!("This function is only used for checking bounds");

        _check_bounds::<Client, ()>();

        _check_bounds::<_, Bot>();
        _check_bounds::<Client, Update>();
        _check_bounds::<Client, Arc<Update>>();
        _check_bounds::<Client, Context>();
        _check_bounds::<Client, Extensions>();

        _check_bounds::<Client, Message>();
        _check_bounds::<Client, MessageText>();
    }

    fn _check_bounds_option<Client: Sync, T: Extractor<Client>>() {
        unimplemented!("This function is only used for checking bounds");

        _check_bounds::<Client, Option<()>>();

        _check_bounds::<_, Option<Bot>>();
        _check_bounds::<Client, Option<Update>>();
        _check_bounds::<Client, Option<Arc<Update>>>();
        _check_bounds::<Client, Option<Context>>();
        _check_bounds::<Client, Option<Extensions>>();

        _check_bounds::<Client, Option<Message>>();
        _check_bounds::<Client, Option<MessageText>>();
    }

    fn _check_bounds_result<Client: Sync, T: Extractor<Client>, Err: Into<ExtractionError>>() {
        unimplemented!("This function is only used for checking bounds");

        _check_bounds::<Client, Result<(), Infallible>>();

        _check_bounds::<_, Result<Bot, Infallible>>();
        _check_bounds::<Client, Result<Update, Infallible>>();
        _check_bounds::<Client, Result<Arc<Update>, Infallible>>();
        _check_bounds::<Client, Result<Context, Infallible>>();
        _check_bounds::<Client, Result<Extensions, Infallible>>();

        _check_bounds::<Client, Result<Message, ConvertToTypeError>>();
        _check_bounds::<Client, Result<MessageText, ConvertToTypeError>>();
    }

    fn _check_bounds_either<Client: Sync>() {
        unimplemented!("This function is only used for checking bounds");

        _check_bounds::<Client, Either<(), ()>>();

        _check_bounds::<_, Either<Bot, Bot>>();
        _check_bounds::<Client, Either<Update, Context>>();
        _check_bounds::<Client, Either<Message, MessageText>>();
        _check_bounds::<_, Either<Extension<i32>, Bot>>();
        _check_bounds::<Client, Either<Option<Message>, ()>>();
    }

    #[tokio::test]
    async fn extract_either_prefers_left_then_right() {
        use crate::types::{ChatPrivate, UpdateMessage};

        let request = Request::<Reqwest> {
            update: Arc::new(Update::Message(UpdateMessage::new(
                0,
                MessageText::new(0, 0, ChatPrivate::new(0), ""),
            ))),
            bot: Bot::default(),
            context: Context::default(),
            extensions: Extensions::default(),
        };

        // `Bot` always extracts, so the left side wins.
        let left = <Either<Bot, Extension<i32>> as Extractor>::extract(&request)
            .await
            .expect("left side is infallible");
        assert!(matches!(left, Either::Left(_)));

        // Left fails (no `i32` extension present), so the right side (`Bot`) is used.
        let right = <Either<Extension<i32>, Bot> as Extractor>::extract(&request)
            .await
            .expect("right side is infallible");
        assert!(matches!(right, Either::Right(_)));

        // Both sides fail -> the last attempt's error is returned.
        let result =
            <Either<Extension<i32>, Extension<String>> as Extractor>::extract(&request).await;
        assert!(result.is_err());
    }
}
