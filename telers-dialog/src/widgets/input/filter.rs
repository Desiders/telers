use async_fn_traits::AsyncFn1;
use async_trait::async_trait;
use telers::types::Message;

use super::{Input, MessageInputContext};
use crate::{entities::Context, widgets::ButtonAction};

/// An input guarded by an asynchronous predicate.
pub struct FilteredInput<I, F> {
    pub(super) input: I,
    pub(super) filter: F,
}

#[async_trait]
impl<I, F> Input for FilteredInput<I, F>
where
    I: Input,
    F: AsyncFn(MessageInputContext) -> bool
        + AsyncFn1<MessageInputContext, Output = bool>
        + Send
        + Sync
        + 'static,
    <F as AsyncFn1<MessageInputContext>>::OutputFuture: Send + 'static,
{
    async fn handle_message(&self, ctx: &Context, message: Message) -> Option<ButtonAction> {
        if !(self.filter)(MessageInputContext::new(ctx, &message)).await {
            return None;
        }
        self.input.handle_message(ctx, message).await
    }
}
