use std::sync::Arc;

use async_fn_traits::AsyncFn1;
use async_trait::async_trait;
use telers::types::Message;

use super::{Input, MessageInputContext};
use crate::{entities::Context, future::BoxFuture, widgets::ButtonAction};

type InputPredicate = dyn Fn(MessageInputContext) -> BoxFuture<'static, bool> + Send + Sync;

/// An async predicate checked before an input consumes a message.
#[derive(Clone)]
pub struct InputFilter(Arc<InputPredicate>);

impl InputFilter {
    #[inline]
    #[must_use]
    pub fn new<F>(predicate: F) -> Self
    where
        F: AsyncFn(MessageInputContext) -> bool
            + AsyncFn1<MessageInputContext, Output = bool>
            + Send
            + Sync
            + 'static,
        <F as AsyncFn1<MessageInputContext>>::OutputFuture: Send + 'static,
    {
        let predicate = Arc::new(predicate);
        Self(Arc::new(move |ctx| {
            let predicate = predicate.clone();
            Box::pin(async move { predicate(ctx).await })
        }))
    }

    pub(super) async fn check(&self, ctx: &Context, message: &Message) -> bool {
        (self.0)(MessageInputContext::new(ctx, message)).await
    }
}

/// An input guarded by an asynchronous predicate.
pub struct FilteredInput<I> {
    pub(super) input: I,
    pub(super) filter: InputFilter,
}

#[async_trait]
impl<I: Input> Input for FilteredInput<I> {
    async fn handle_message(&self, ctx: &Context, message: Message) -> Option<ButtonAction> {
        if !self.filter.check(ctx, &message).await {
            return None;
        }
        self.input.handle_message(ctx, message).await
    }
}
