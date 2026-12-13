use bon::bon;
use telers::{
    client::Session,
    fsm::{EventIsolation, Storage},
    middlewares::outer::FSMContext,
    types::{Chat, User},
    Bot,
};

use super::{BackgroundManager, DialogManager};
use crate::{
    entities::{EventContext, DEFAULT_STACK_ID, EVENT_BOT_KEY, EVENT_CONTEXT_KEY},
    DialogRegistry,
};

/// Create background managers for jobs and webhooks outside update handlers.
///
/// Pass a clone of the FSM middleware registered on the router. Run operations
/// after leaving any handler that holds the same conversation lock.
#[derive(Clone)]
pub struct BackgroundManagerFactory<S, Client, I> {
    bot: Bot<Client>,
    registry: DialogRegistry,
    fsm: FSMContext<S, I>,
}

#[bon]
impl<S, Client, I> BackgroundManagerFactory<S, Client, I>
where
    S: Storage + Send + Sync,
    Client: Session + Clone + 'static,
    I: EventIsolation + Send + Sync,
{
    #[must_use]
    pub fn new(bot: Bot<Client>, registry: DialogRegistry, fsm: FSMContext<S, I>) -> Self {
        Self {
            bot,
            registry,
            fsm,
        }
    }

    /// Target the active dialog on a stack. Set `intent_id` to reject stale jobs.
    #[builder(finish_fn = build)]
    pub fn background(
        &self,
        #[builder(start_fn)] user: User,
        #[builder(start_fn)] chat: impl Into<Chat>,
        thread_id: Option<i64>,
        #[builder(into)] business_connection_id: Option<String>,
        #[builder(default = DEFAULT_STACK_ID.to_owned(), into)] stack_id: String,
        #[builder(into)] intent_id: Option<String>,
    ) -> BackgroundManager<S, Client, I> {
        let target = EventContext {
            bot_id: self.bot.id,
            user,
            chat: chat.into(),
            thread_id,
            business_connection_id,
        };
        let fsm = self.fsm.resolve_context(
            self.bot.id,
            target.chat.id(),
            target.user.id,
            thread_id,
            target.business_connection_id.clone(),
        );
        let event = target.background_event(stack_id.clone(), intent_id.clone());
        let mut context = telers::Context::default();
        context.insert(EVENT_CONTEXT_KEY, target);
        context.insert(EVENT_BOT_KEY, self.bot.clone());
        let manager =
            DialogManager::new(fsm, self.registry.clone(), context, event).for_stack(stack_id);
        BackgroundManager::new(
            manager,
            self.bot.clone(),
            intent_id,
            self.fsm.event_isolation().clone(),
        )
    }
}
