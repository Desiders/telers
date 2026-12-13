use async_trait::async_trait;
use std::sync::Arc;
use telers::types::{InlineKeyboardMarkup, ReplyMarkup};
use tracing::warn;

use super::{ButtonAction, ClickContext};
#[cfg(test)]
use crate::entities::{ChatEvent, EventContext};
use crate::entities::{Context, DataMap, RenderContext};

/// Keyboard widget rendered inside a dialog window.
///
/// Implementors are responsible for producing reply markup and resolving
/// callback data that belongs to the widget.
#[async_trait]
pub trait Keyboard: Send + Sync + 'static {
    /// Share a configured keyboard with handlers that update it.
    #[must_use]
    fn shared(self) -> Arc<Self>
    where
        Self: Sized,
    {
        Arc::new(self)
    }

    /// Render reply markup for the current dialog context.
    async fn render_keyboard(&self, render_ctx: &RenderContext) -> Option<ReplyMarkup>;

    #[cfg(test)]
    async fn render_keyboard_for_test(&self, ctx: &Context, data: &DataMap) -> Option<ReplyMarkup> {
        use telers::{
            client::Reqwest,
            types::{ChatPrivate, MessageText, User},
            Bot,
        };

        let event = ChatEvent::Message(
            MessageText::new(1, 1, ChatPrivate::new(10), "/test")
                .from(User::new(10, false, "tester"))
                .into(),
        );
        let event_context = EventContext::new(Bot::<Reqwest>::default(), event.clone());
        let render_ctx = RenderContext::new(ctx, data, &event, &event_context);
        self.render_keyboard(&render_ctx).await
    }

    /// Return whether this keyboard should render and handle callbacks.
    #[inline]
    async fn is_visible(&self, _ctx: &Context, _data: &DataMap) -> bool {
        true
    }

    /// Resolve callback data into a dialog action.
    async fn handle_callback(&self, click: &ClickContext) -> Option<ButtonAction>;

    #[cfg(test)]
    async fn handle_callback_for_test(
        &self,
        ctx: &Context,
        callback_data: &str,
    ) -> Option<ButtonAction> {
        use telers::{
            client::Reqwest,
            types::{ChatPrivate, MessageText, User},
            Bot,
        };

        let event = ChatEvent::Message(
            MessageText::new(1, 1, ChatPrivate::new(10), "/test")
                .from(User::new(10, false, "tester"))
                .into(),
        );
        let event_context = EventContext::new(Bot::<Reqwest>::default(), event.clone());
        let runtime_context = telers::Context::default();
        let click = ClickContext::new(ctx, callback_data, &event, &event_context, &runtime_context);
        self.handle_callback(&click).await
    }
}

#[async_trait]
impl<K: Keyboard + ?Sized> Keyboard for Arc<K> {
    async fn render_keyboard(&self, ctx: &RenderContext) -> Option<ReplyMarkup> {
        (**self).render_keyboard(ctx).await
    }

    async fn is_visible(&self, ctx: &Context, data: &DataMap) -> bool {
        (**self).is_visible(ctx, data).await
    }

    async fn handle_callback(&self, click: &ClickContext) -> Option<ButtonAction> {
        (**self).handle_callback(click).await
    }
}

pub(crate) struct MultiKeyboard {
    keyboards: Vec<Box<dyn Keyboard>>,
}

impl MultiKeyboard {
    #[inline]
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            keyboards: Vec::new(),
        }
    }

    #[must_use]
    pub(crate) fn kbd_boxed(mut self, keyboard: Box<dyn Keyboard>) -> Self {
        self.keyboards.push(keyboard);
        self
    }
}

#[async_trait]
impl Keyboard for MultiKeyboard {
    async fn render_keyboard(&self, render_ctx: &RenderContext) -> Option<ReplyMarkup> {
        let mut inline_rows = Vec::new();
        let mut non_inline_markup = None;

        for keyboard in &self.keyboards {
            if !keyboard
                .is_visible(render_ctx.context.as_ref(), render_ctx.data.as_ref())
                .await
            {
                continue;
            }
            let Some(markup) = keyboard.render_keyboard(render_ctx).await else {
                continue;
            };
            match markup {
                ReplyMarkup::InlineKeyboardMarkup(markup) => {
                    if non_inline_markup.is_some() {
                        warn!("Cannot combine inline and non-inline reply markups in one window");
                        continue;
                    }
                    inline_rows.extend(markup.inline_keyboard.into_vec());
                }
                other_markup => {
                    if !inline_rows.is_empty() {
                        warn!("Cannot combine non-inline reply markup with inline keyboard rows");
                        continue;
                    }
                    if non_inline_markup.is_some() {
                        warn!("Only one non-inline reply markup can be used in a window");
                        continue;
                    }
                    non_inline_markup = Some(other_markup);
                }
            }
        }

        if inline_rows.is_empty() {
            non_inline_markup
        } else {
            Some(ReplyMarkup::InlineKeyboardMarkup(
                InlineKeyboardMarkup::new(inline_rows),
            ))
        }
    }

    async fn handle_callback(&self, click: &ClickContext) -> Option<ButtonAction> {
        for keyboard in &self.keyboards {
            if keyboard
                .is_visible(click.context.as_ref(), click.data.as_ref())
                .await
            {
                if let Some(action) = keyboard.handle_callback(click).await {
                    return Some(action);
                }
            }
        }
        None
    }
}
