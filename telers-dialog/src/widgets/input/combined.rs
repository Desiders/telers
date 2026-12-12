use async_trait::async_trait;
use bon::bon;
use telers::types::Message;

use super::{Input, InputFilter, MultiInput};
use crate::{entities::Context, widgets::ButtonAction};

/// A group of inputs evaluated in declaration order, stopping at the first match.
pub struct CombinedInput {
    inputs: MultiInput,
    filter: Option<InputFilter>,
}

#[bon]
impl CombinedInput {
    #[builder]
    #[must_use]
    pub fn new(
        #[builder(field = MultiInput::new())] inputs: MultiInput,
        filter: Option<InputFilter>,
    ) -> Self {
        Self {
            inputs,
            filter,
        }
    }
}

impl<S> CombinedInputBuilder<S>
where
    S: combined_input_builder::State,
{
    pub fn input(mut self, input: impl Input) -> Self {
        self.inputs = self.inputs.input_boxed(Box::new(input));
        self
    }
}

#[async_trait]
impl Input for CombinedInput {
    async fn handle_message(&self, ctx: &Context, message: Message) -> Option<ButtonAction> {
        if let Some(filter) = &self.filter {
            if !filter.check(ctx, &message).await {
                return None;
            }
        }
        self.inputs.handle_message(ctx, message).await
    }
}
