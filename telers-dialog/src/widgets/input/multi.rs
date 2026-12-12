use async_trait::async_trait;
use bon::bon;
use telers::types::Message;

use super::Input;
use crate::{entities::Context, widgets::ButtonAction};

/// Try inputs in declaration order until one accepts the message.
pub struct MultiInput {
    inputs: Vec<Box<dyn Input>>,
}

#[bon]
impl MultiInput {
    #[builder]
    #[must_use]
    pub fn new(#[builder(field)] inputs: Vec<Box<dyn Input>>) -> Self {
        Self {
            inputs,
        }
    }
}

impl<S> MultiInputBuilder<S>
where
    S: multi_input_builder::State,
{
    pub fn input(mut self, input: impl Input) -> Self {
        self.inputs.push(Box::new(input));
        self
    }

    pub(crate) fn input_boxed(mut self, input: Box<dyn Input>) -> Self {
        self.inputs.push(input);
        self
    }
}

#[async_trait]
impl Input for MultiInput {
    async fn handle_message(&self, ctx: &Context, message: Message) -> Option<ButtonAction> {
        let (last, inputs) = self.inputs.split_last()?;
        for input in inputs {
            if let Some(action) = input.handle_message(ctx, message.clone()).await {
                return Some(action);
            }
        }
        last.handle_message(ctx, message).await
    }
}
