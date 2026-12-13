use std::sync::Arc;

use telers::types::CallbackQuery;

use crate::entities::{ChatEvent, Context, DataMap, EventContext, RenderContext};

/// Runtime data available while resolving a keyboard callback.
///
/// It exposes stored dialog state, the current event, and request-scoped
/// runtime data inserted by middlewares.
#[derive(Clone, Debug)]
pub struct ClickContext {
    /// Stored dialog context for the active intent.
    pub context: Arc<Context>,
    /// Raw callback data received from Telegram.
    pub callback_data: String,
    /// Current event that triggered this callback.
    pub event: Arc<ChatEvent>,
    /// Normalized event metadata.
    pub event_context: Arc<EventContext>,
    /// Request-scoped context populated by telers middlewares and filters.
    pub runtime_context: Arc<telers::Context>,
    /// Current merged dialog and window getter data.
    pub data: Arc<DataMap>,
}

impl ClickContext {
    pub(crate) fn from_render_context(render: RenderContext, callback_data: &str) -> Self {
        Self {
            context: render.context,
            callback_data: callback_data.to_owned(),
            event: render.event,
            event_context: render.event_context,
            runtime_context: render.runtime_context,
            data: render.data,
        }
    }

    #[inline]
    #[must_use]
    pub fn new(
        context: &Context,
        callback_data: &str,
        event: &ChatEvent,
        event_context: &EventContext,
        runtime_context: &telers::Context,
    ) -> Self {
        Self {
            context: Arc::new(context.clone()),
            callback_data: callback_data.to_owned(),
            event: Arc::new(event.clone()),
            event_context: Arc::new(event_context.clone()),
            runtime_context: Arc::new(runtime_context.clone()),
            data: Arc::new(context.dialog_data.clone()),
        }
    }

    #[inline]
    #[must_use]
    pub fn with_data(mut self, data: DataMap) -> Self {
        self.data = Arc::new(data);
        self
    }

    #[inline]
    #[must_use]
    pub fn callback_query(&self) -> Option<&CallbackQuery> {
        match self.event.as_ref() {
            ChatEvent::CallbackQuery(callback_query) => Some(callback_query),
            ChatEvent::ChatJoinRequest(_)
            | ChatEvent::ChatMember(_)
            | ChatEvent::DialogUpdateEvent(_)
            | ChatEvent::Message(_) => None,
        }
    }

    #[inline]
    #[must_use]
    pub fn runtime_data<T: 'static>(&self, key: &'static str) -> Option<&T> {
        self.runtime_context.get(key)
    }

    #[inline]
    #[must_use]
    pub fn dialog_data(&self) -> &DataMap {
        &self.context.dialog_data
    }

    #[inline]
    #[must_use]
    pub fn widget_data(&self) -> &DataMap {
        &self.context.widget_data
    }
}

#[cfg(test)]
mod tests {
    use super::ClickContext;
    use crate::{
        entities::{ChatEvent, Context, EventContext},
        future::BoxFuture,
    };

    #[tokio::test]
    async fn click_reuses_render_context_and_getter_data() {
        use crate::entities::{DataMap, RenderContext};
        use std::sync::Arc;

        let ctx = Context::new("", "state", Default::default());
        let data = DataMap::from([("name".into(), "Alex".into())]);
        RenderContext::with_test(&ctx, &data, |render| {
            Box::pin(async move {
                let click = ClickContext::from_render_context(render.clone(), "td:id:pick");
                assert!(Arc::ptr_eq(&click.context, &render.context));
                assert!(Arc::ptr_eq(&click.data, &render.data));
                assert!(Arc::ptr_eq(&click.runtime_context, &render.runtime_context));
            })
        })
        .await;
    }

    impl ClickContext {
        #[allow(dead_code)]
        pub(crate) async fn with_test<R>(
            ctx: &Context,
            callback_data: &str,
            handle: impl FnOnce(ClickContext) -> BoxFuture<'static, R>,
        ) -> R {
            handle(Self::for_test(ctx, callback_data)).await
        }

        pub(crate) fn for_test(ctx: &Context, callback_data: &str) -> Self {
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
            Self::new(ctx, callback_data, &event, &event_context, &runtime_context)
        }
    }
}
