use std::{fmt::Display, str::FromStr, sync::Arc};

use async_fn_traits::AsyncFn2;
use async_trait::async_trait;
use bon::bon;
use telers::types::Message;

use super::Input;
use crate::{entities::Context, future::BoxFuture, widgets::ButtonAction};

type TextParser<T, E> = dyn Fn(&str) -> Result<T, E> + Send + Sync;
type TextInputErrorHandler<ParserErr> =
    dyn Fn(TextInputContext, ParserErr) -> BoxFuture<'static, ButtonAction> + Send + Sync;

/// Runtime inputs available to [`TextInput`] success and error handlers.
#[derive(Clone, Debug)]
pub struct TextInputContext {
    /// Stored dialog context for the active intent.
    pub context: Arc<Context>,
    /// Original message before parsing.
    pub message: Arc<Message>,
}

/// Input widget that parses message text into a typed value via [`FromStr`] or
/// a custom parser closure.
///
/// On a successful parse, the raw message text is stored in `widget_data[id]`
/// and `on_success` is invoked with the parsed value. When the parser fails,
/// the optional `on_error` handler runs; if it is not set the widget returns
/// `None` so other inputs on the window may still claim the message.
///
/// [`FromStr`]: std::str::FromStr
pub struct TextInput<WidgetId, ParserOk, ParserErr, OnSuccess> {
    id: WidgetId,
    parser: Box<TextParser<ParserOk, ParserErr>>,
    on_success: OnSuccess,
    on_error: Option<Arc<TextInputErrorHandler<ParserErr>>>,
}

#[bon]
impl<WidgetId, ParserOk, ParserErr, OnSuccess> TextInput<WidgetId, ParserOk, ParserErr, OnSuccess>
where
    WidgetId: Display,
    ParserOk: Send + 'static,
    ParserErr: Send + 'static,
    OnSuccess: AsyncFn(TextInputContext, ParserOk) -> ButtonAction
        + AsyncFn2<TextInputContext, ParserOk, Output = ButtonAction>,
    <OnSuccess as AsyncFn2<TextInputContext, ParserOk>>::OutputFuture: Send + 'static,
{
    /// Parse input with the target type's [`FromStr`] implementation.
    pub fn builder(id: WidgetId) -> TextInputBuilder<WidgetId, ParserOk, ParserErr, OnSuccess>
    where
        ParserOk: FromStr<Err = ParserErr>,
    {
        Self::builder_with_parser(id, str::parse)
    }

    /// Build with a custom parser for values which need not implement [`FromStr`].
    pub fn builder_with_parser(
        id: WidgetId,
        parser: impl Fn(&str) -> Result<ParserOk, ParserErr> + Send + Sync + 'static,
    ) -> TextInputBuilder<WidgetId, ParserOk, ParserErr, OnSuccess> {
        Self::builder_from_boxed(id, Box::new(parser))
    }

    #[builder(
        start_fn(name = builder_from_boxed, vis = ""),
        builder_type(vis = "pub"),
        state_mod(vis = "pub"),
        finish_fn(vis = "pub")
    )]
    fn new(
        #[builder(start_fn)] id: WidgetId,
        #[builder(start_fn)] parser: Box<TextParser<ParserOk, ParserErr>>,
        #[builder(field)] on_error: Option<Arc<TextInputErrorHandler<ParserErr>>>,
        on_success: OnSuccess,
    ) -> Self {
        Self {
            id,
            parser,
            on_success,
            on_error,
        }
    }

    /// Parse the last accepted text stored for this widget.
    #[must_use]
    pub fn value(&self, ctx: &Context) -> Option<ParserOk> {
        let unparsed_value = ctx.widget_value(&self.id.to_string())?.as_str()?;
        (self.parser)(unparsed_value).ok()
    }
}

impl<WidgetId, ParserOk, ParserErr, OnSuccess, S>
    TextInputBuilder<WidgetId, ParserOk, ParserErr, OnSuccess, S>
where
    S: text_input_builder::State,
    WidgetId: Display,
    ParserOk: Send + 'static,
    ParserErr: Send + 'static,
    OnSuccess: AsyncFn(TextInputContext, ParserOk) -> ButtonAction
        + AsyncFn2<TextInputContext, ParserOk, Output = ButtonAction>,
    <OnSuccess as AsyncFn2<TextInputContext, ParserOk>>::OutputFuture: Send + 'static,
{
    /// Override the default parser.
    pub fn parser(
        mut self,
        parser: impl Fn(&str) -> Result<ParserOk, ParserErr> + Send + Sync + 'static,
    ) -> Self {
        self.parser = Box::new(parser);
        self
    }

    /// Register an async handler invoked when the parser returns `Err`.
    pub fn on_error<F>(mut self, on_error: F) -> Self
    where
        F: AsyncFn(TextInputContext, ParserErr) -> ButtonAction
            + AsyncFn2<TextInputContext, ParserErr, Output = ButtonAction>
            + Send
            + Sync
            + 'static,
        <F as AsyncFn2<TextInputContext, ParserErr>>::OutputFuture: Send + 'static,
    {
        let on_error = Arc::new(on_error);
        self.on_error = Some(Arc::new(move |ctx, err| {
            let on_error = on_error.clone();
            Box::pin(async move { on_error(ctx, err).await })
        }));
        self
    }
}

#[async_trait]
impl<WidgetId, ParserOk, ParserErr, OnSuccess> Input
    for TextInput<WidgetId, ParserOk, ParserErr, OnSuccess>
where
    WidgetId: Display + Send + Sync + 'static,
    ParserOk: Send + 'static,
    ParserErr: Send + 'static,
    OnSuccess: AsyncFn(TextInputContext, ParserOk) -> ButtonAction
        + AsyncFn2<TextInputContext, ParserOk, Output = ButtonAction>
        + Send
        + Sync
        + 'static,
    <OnSuccess as AsyncFn2<TextInputContext, ParserOk>>::OutputFuture: Send + 'static,
{
    async fn handle_message(&self, ctx: &Context, message: Message) -> Option<ButtonAction> {
        let text = message.text()?;
        match (self.parser)(text) {
            Ok(value) => {
                let mut input_context = ctx.clone();
                input_context
                    .widget_data
                    .insert(self.id.to_string(), text.into());
                Some(ButtonAction::chain([
                    ButtonAction::set_widget_value(self.id.to_string(), text),
                    (self.on_success)(
                        TextInputContext {
                            context: Arc::new(input_context),
                            message: Arc::new(message),
                        },
                        value,
                    )
                    .await,
                ]))
            }
            Err(err) => match &self.on_error {
                Some(on_error) => Some(
                    on_error(
                        TextInputContext {
                            context: Arc::new(ctx.clone()),
                            message: Arc::new(message),
                        },
                        err,
                    )
                    .await,
                ),
                None => None,
            },
        }
    }
}
