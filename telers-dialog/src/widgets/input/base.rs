use async_fn_traits::AsyncFn1;
use async_trait::async_trait;
use telers::types::Message;

use super::{FilteredInput, MessageInputContext};
use crate::{entities::Context, widgets::ButtonAction};

/// Widget that consumes an incoming user [`Message`] for the active dialog.
///
/// Implementations decide whether they can interpret the message; returning
/// `None` means "this widget did not claim the message" and the runtime falls
/// through to other inputs registered on the window.
#[async_trait]
pub trait Input: Send + Sync + 'static {
    /// Attempt to handle `message` and emit a [`ButtonAction`] when claimed.
    async fn handle_message(&self, ctx: &Context, message: Message) -> Option<ButtonAction>;

    /// Only try this input when the predicate accepts the message.
    #[must_use]
    fn filter<F>(self, filter: F) -> FilteredInput<Self, F>
    where
        Self: Sized,
        F: AsyncFn(MessageInputContext) -> bool
            + AsyncFn1<MessageInputContext, Output = bool>
            + Send
            + Sync
            + 'static,
        <F as AsyncFn1<MessageInputContext>>::OutputFuture: Send + 'static,
    {
        FilteredInput {
            input: self,
            filter,
        }
    }

    #[cfg(test)]
    async fn handle_message_for_test(
        &self,
        ctx: &Context,
        message: Message,
    ) -> Option<ButtonAction> {
        self.handle_message(ctx, message).await
    }
}
