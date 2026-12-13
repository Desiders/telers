use std::{future::Future, sync::Arc};
use telers::{
    client::Session,
    fsm::{EventIsolation, Storage},
    Bot,
};

use super::{DialogManager, DialogStorage};
use crate::{
    entities::{
        ChatEvent, Context, Data, DataMap, DialogAction, DialogUpdateEvent, EventContext, ShowMode,
        StartMode, CHAT_EVENT_KEY,
    },
    DialogError,
};

mod factory;

pub use factory::BackgroundManagerFactory;

/// A background controller bound to an explicit stack and, optionally, an intent.
///
/// Create it before spawning work. A pinned controller rejects updates after
/// its dialog closes or another dialog covers it, so delayed work cannot modify
/// a newer conversation. Run operations outside the handler that holds the FSM lock.
#[derive(Clone)]
pub struct BackgroundManager<S: Storage, Client: Session, I> {
    isolation: I,
    manager: DialogManager<S>,
    bot: Bot<Client>,
    intent_id: Option<String>,
}

impl<S, Client, I> BackgroundManager<S, Client, I>
where
    S: Storage + Send + Sync,
    Client: Session + Clone,
    I: EventIsolation + Send + Sync,
{
    fn new(
        manager: DialogManager<S>,
        bot: Bot<Client>,
        intent_id: Option<String>,
        isolation: I,
    ) -> Self {
        Self {
            isolation,
            manager,
            bot,
            intent_id,
        }
    }

    async fn run_isolated<T, Fut>(
        &self,
        operation: impl FnOnce(DialogStorage) -> Fut,
    ) -> Result<T, DialogError>
    where
        Fut: Future<Output = Result<T, DialogError>>,
    {
        self.manager.check_scope()?;
        let guard = self
            .isolation
            .lock(self.manager.fsm.key())
            .await
            .map_err(Into::into)?;
        let result = match self.check_target().await {
            Ok(storage) => operation(storage).await,
            Err(err) => Err(err),
        };
        let unlock = self.isolation.unlock(guard).await.map_err(Into::into);
        match (result, unlock) {
            (Ok(_), Err(err)) => Err(err.into()),
            (Err(err), Err(unlock_err)) => {
                tracing::error!(error = %unlock_err, "Failed to release background dialog lock");
                Err(err)
            }
            (result, Ok(())) => result,
        }
    }

    fn operation(
        &self,
        action: DialogAction,
        data: Data,
        show_mode: Option<ShowMode>,
    ) -> DialogManager<S> {
        let mut manager = self.manager.clone();
        if let ChatEvent::DialogUpdateEvent(event) = &mut manager.event {
            event.action = action;
            event.data = data;
            event.show_mode = show_mode;
            manager
                .context
                .insert(CHAT_EVENT_KEY, manager.event.clone());
        }
        manager
    }

    async fn check_target(&self) -> Result<DialogStorage, DialogError> {
        let storage = self.manager.load_storage().await?;
        let stack = storage.current_stack();
        let context = stack
            .and_then(|stack| stack.last_intent_id())
            .and_then(|id| storage.contexts.get(id));
        if self
            .intent_id
            .as_ref()
            .is_some_and(|id| context.is_none_or(|context| &context.id != id))
        {
            return Err(DialogError::NoContext);
        }
        if let Some(stack) = stack {
            let target = self.manager.event_context();
            if stack.last_message_chat.as_ref().is_some_and(|chat| {
                chat.id() != target.chat.id()
                    || stack.last_message_thread_id != target.thread_id
                    || stack.last_business_connection_id.as_deref()
                        != target.business_connection_id.as_deref()
            }) {
                return Err(DialogError::NoContext);
            }
            self.manager.check_access(stack, context, target)?;
        }
        Ok(storage)
    }

    /// Run several dialog operations under one FSM lock.
    ///
    /// Manager clones expire when the callback ends. Calling a background
    /// operation for the same key here would wait for the lock you already hold.
    /// Changes made before an error are not rolled back.
    pub async fn fg<T>(
        &self,
        operation: impl AsyncFnOnce(&mut DialogManager<S>, &Bot<Client>) -> Result<T, DialogError>,
    ) -> Result<T, DialogError> {
        self.run_isolated(|_| async move {
            let mut manager = self.operation(DialogAction::Update, Data::default(), None);
            let scope = Arc::new(());
            manager.foreground_scope = Some(Arc::downgrade(&scope));
            operation(&mut manager, &self.bot).await
        })
        .await
    }

    pub async fn current_context(&self) -> Result<Context, DialogError> {
        self.run_isolated(|storage| async move {
            storage
                .current_context()
                .map(|(_, ctx)| ctx.clone())
                .ok_or(DialogError::NoContext)
        })
        .await
    }

    /// Merge data and refresh the bound dialog.
    pub async fn update(
        &self,
        data: DataMap,
        show_mode: Option<ShowMode>,
    ) -> Result<Option<i64>, DialogError> {
        self.run_isolated(|storage| async move {
            let manager = self.operation(
                DialogAction::Update,
                telers::serialization::to_value(&data).unwrap_or_default(),
                show_mode,
            );
            manager.refresh(&self.bot, storage, data, show_mode).await
        })
        .await
    }

    pub async fn show(&self, show_mode: Option<ShowMode>) -> Result<Option<i64>, DialogError> {
        self.run_isolated(|storage| async move {
            self.operation(DialogAction::Update, Data::default(), show_mode)
                .refresh(&self.bot, storage, DataMap::new(), show_mode)
                .await
        })
        .await
    }

    pub async fn switch_to(
        &self,
        state: impl Into<String>,
        show_mode: Option<ShowMode>,
    ) -> Result<Option<i64>, DialogError> {
        let state = state.into();
        self.run_isolated(|_| async {
            let manager = self.operation(
                DialogAction::Switch,
                telers::serialization::json!({"state": state.clone()}),
                show_mode,
            );
            manager.switch_to(state).await?;
            manager.show(&self.bot, show_mode).await
        })
        .await
    }

    pub async fn done(&self, result: Option<Data>) -> Result<Option<Context>, DialogError> {
        self.run_isolated(|_| async {
            let manager =
                self.operation(DialogAction::Done, result.clone().unwrap_or_default(), None);
            match result {
                Some(result) => manager.done_with_result(&self.bot, None, result).await,
                None => manager.done(&self.bot, None).await,
            }
        })
        .await
    }

    /// Start on the bound stack and pin subsequent operations to the new intent.
    pub async fn start(
        &mut self,
        state: impl Into<String>,
        data: Data,
        mode: StartMode,
    ) -> Result<Context, DialogError> {
        let state = state.into();
        let manager = self.operation(DialogAction::Start, data.clone(), None);
        let context = self
            .run_isolated(|_| manager.start(&self.bot, state, data, mode))
            .await?;
        self.intent_id = Some(context.id.clone());
        self.manager = manager.background_event(context.stack_id.clone(), self.intent_id.clone());
        Ok(context)
    }
}

impl EventContext {
    fn background_event(&self, stack_id: String, intent_id: Option<String>) -> ChatEvent {
        ChatEvent::DialogUpdateEvent(DialogUpdateEvent {
            user: self.user.clone(),
            chat: self.chat.clone(),
            action: DialogAction::Update,
            data: Data::default(),
            intent_id,
            stack_id: Some(stack_id),
            thread_id: self.thread_id,
            business_connection_id: self.business_connection_id.clone(),
            show_mode: None,
        })
    }
}

impl<S> DialogManager<S>
where
    S: Storage + Send + Sync,
{
    fn background_event(&self, stack_id: String, intent_id: Option<String>) -> DialogManager<S> {
        let mut manager = self.clone().for_stack(stack_id.clone());
        manager.event = self.event_context().background_event(stack_id, intent_id);
        manager
    }

    /// Pin a job to the current dialog. Pass a clone of the isolation used by FSM middleware.
    /// Spawn the job and return from the handler before awaiting its operations.
    pub async fn background<Client: Session + Clone, I: EventIsolation + Send + Sync>(
        &self,
        bot: &Bot<Client>,
        isolation: I,
    ) -> Result<BackgroundManager<S, Client, I>, DialogError> {
        let context = self.current_context().await?;
        Ok(BackgroundManager::new(
            self.background_event(context.stack_id, Some(context.id.clone())),
            bot.clone(),
            Some(context.id),
            isolation,
        ))
    }

    /// Create an unpinned controller for a named stack in the current FSM scope.
    #[must_use]
    pub fn background_for_stack<Client: Session + Clone, I: EventIsolation + Send + Sync>(
        &self,
        bot: &Bot<Client>,
        stack_id: impl Into<String>,
        isolation: I,
    ) -> BackgroundManager<S, Client, I> {
        BackgroundManager::new(
            self.background_event(stack_id.into(), None),
            bot.clone(),
            None,
            isolation,
        )
    }
}

#[cfg(test)]
mod tests;
