use crate::{
    entities::{
        base_data, generate_id, ChatEvent, Context, Data, DataMap, EventContext, LaunchMode,
        OldMessage, RenderContext, ShowMode, Stack, StartMode, DEFAULT_STACK_ID, EVENT_CONTEXT_KEY,
    },
    errors::DialogError,
    message_manager::MessageManager,
    registry::DialogRegistry,
    widgets::{callback_intent_id, media::MediaId, ButtonAction, ClickContext},
};
use std::{
    collections::BTreeMap,
    mem,
    sync::{Arc, Weak},
};
use telers::{
    client::Session,
    enums::ReplyMarkupType,
    fsm::Storage,
    methods::AnswerCallbackQuery,
    serialization::{Deserialize, Serialize},
    types::{CallbackQuery, Message},
    Bot,
};
use tracing::{debug, error, trace, warn};

const STACK_LIMIT: usize = 100;
const STORAGE_KEY: &str = "td_storage";

mod background;
mod control;

pub use background::{BackgroundManager, BackgroundManagerFactory};
pub use control::DialogControl;
use control::DialogRuntime;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct DialogStorage {
    stacks: BTreeMap<String, Stack>,
    contexts: BTreeMap<String, Context>,
    current_stack: String,
    #[cfg_attr(not(feature = "deser"), serde(skip))]
    #[cfg_attr(feature = "deser", deser(skip))]
    selected_stack: Option<String>,
}

#[derive(Clone, Copy, Debug, Default)]
struct ActionOutcome {
    handled: bool,
    already_shown: bool,
}

impl DialogStorage {
    fn current_stack_mut(&mut self) -> &mut Stack {
        let id = self.selected_stack.as_ref().unwrap_or(&self.current_stack);
        self.stacks.entry(id.clone()).or_insert_with(|| Stack {
            id: id.clone(),
            ..Stack::default()
        })
    }

    fn current_stack(&self) -> Option<&Stack> {
        let id = self.selected_stack.as_ref().unwrap_or(&self.current_stack);
        self.stacks.get(id)
    }

    fn current_context(&self) -> Option<(&Stack, &Context)> {
        let stack = self.current_stack()?;
        let ctx = self.contexts.get(stack.last_intent_id()?)?;
        Some((stack, ctx))
    }

    fn current_context_mut(&mut self) -> Option<(&mut Stack, &mut Context)> {
        let id = self.selected_stack.as_ref().unwrap_or(&self.current_stack);
        let stack = self.stacks.get_mut(id)?;
        let ctx = self.contexts.get_mut(stack.last_intent_id()?)?;
        Some((stack, ctx))
    }

    fn message_stack<'a>(
        &'a self,
        message: &Message,
        bot_id: i64,
        target: Option<&'a str>,
    ) -> Option<&'a str> {
        let Some(reply) = message
            .reply_to_message()
            .filter(|reply| reply.from().is_some_and(|user| user.id == bot_id))
        else {
            return Some(target.unwrap_or(DEFAULT_STACK_ID));
        };
        if reply.chat().id() != message.chat().id() {
            return None;
        }
        let stack = self.stacks.values().find(|stack| {
            stack.last_message_id == Some(reply.message_id())
                && stack
                    .last_message_chat
                    .as_ref()
                    .is_some_and(|chat| chat.id() == message.chat().id())
                && stack.last_message_thread_id == message.message_thread_id()
                && stack.last_business_connection_id.as_deref() == message.business_connection_id()
                && !stack.is_empty()
        })?;
        target
            .is_none_or(|id| id == stack.id)
            .then_some(stack.id.as_str())
    }

    fn finish_stack(&mut self, id: &str) {
        let stack = self.current_stack_mut();
        if stack.is_empty() && id != DEFAULT_STACK_ID && stack.access_settings.is_none() {
            self.stacks.remove(id);
        } else {
            stack.clear_last_message();
        }
    }

    fn callback_context(
        &self,
        callback_query: &CallbackQuery,
        intent_id: &str,
    ) -> Option<(&Stack, &Context)> {
        let (stack, ctx) = self.active_intent(intent_id)?;
        if let (Some(expected_chat), Some(message)) =
            (&stack.last_message_chat, &callback_query.message)
        {
            let (chat, message_id, business) = match message.as_ref() {
                telers::types::MaybeInaccessibleMessage::Message(message) => (
                    message.chat(),
                    message.message_id(),
                    Some(message.business_connection_id()),
                ),
                telers::types::MaybeInaccessibleMessage::InaccessibleMessage(message) => {
                    (message.chat.as_ref(), message.message_id, None)
                }
            };
            if chat.id() != expected_chat.id()
                || stack.last_message_id != Some(message_id)
                || business.is_some_and(|business| {
                    business != stack.last_business_connection_id.as_deref()
                })
            {
                return None;
            }
        }
        Some((stack, ctx))
    }

    fn active_intent(&self, intent_id: &str) -> Option<(&Stack, &Context)> {
        let ctx = self.contexts.get(intent_id)?;
        let stack = self.stacks.get(&ctx.stack_id)?;
        (ctx.id == intent_id && stack.last_intent_id()? == intent_id).then_some((stack, ctx))
    }
}

/// Runtime dialog controller bound to one incoming event and FSM storage key.
///
/// A manager resolves the active context, applies widget actions, and delegates
/// rendering to the registered dialogs.
#[derive(Clone)]
pub struct DialogManager<S: Storage> {
    fsm: telers::fsm::Context<S>,
    registry: DialogRegistry,
    show_mode: ShowMode,
    context: telers::Context,
    event: ChatEvent,
    target_stack: Option<String>,
    foreground_scope: Option<Weak<()>>,
}

impl<S: Storage + Send + Sync> DialogManager<S> {
    /// Create a new dialog manager bound to FSM storage and runtime context.
    ///
    /// # Notes
    /// - `context` must contain `EventContext` under `EVENT_CONTEXT_KEY`.
    /// - `event` should match the same update used to build `EventContext`.
    #[inline]
    #[must_use]
    pub fn new(
        fsm: telers::fsm::Context<S>,
        registry: DialogRegistry,
        context: telers::Context,
        event: ChatEvent,
    ) -> Self {
        Self {
            fsm,
            registry,
            show_mode: ShowMode::Auto,
            context,
            event,
            target_stack: None,
            foreground_scope: None,
        }
    }

    /// Current event handled by this manager.
    ///
    /// # Notes
    /// Used for show mode calculation and extracting last message from callbacks.
    #[inline]
    #[must_use]
    pub fn event(&self) -> &ChatEvent {
        &self.event
    }

    /// Select a retained stack without changing the default target of incoming messages.
    #[must_use]
    pub fn for_stack(mut self, stack_id: impl Into<String>) -> Self {
        self.target_stack = Some(stack_id.into());
        self
    }

    /// Current show mode override.
    ///
    /// # Notes
    /// When not `Auto`, it forces show mode in `show()` and `done()`.
    #[inline]
    #[must_use]
    pub fn show_mode(&self) -> ShowMode {
        self.show_mode
    }

    /// Set show mode override.
    ///
    /// # Notes
    /// Affects subsequent `show()` calls, including implicit ones from `start()` and `done()`.
    #[inline]
    pub fn set_show_mode(&mut self, mode: ShowMode) {
        self.show_mode = mode;
    }

    /// Access registry used by this manager.
    ///
    /// # Notes
    /// Registry maps state strings to dialog instances.
    #[inline]
    #[must_use]
    pub fn registry(&self) -> &DialogRegistry {
        &self.registry
    }

    /// Get event context from runtime context.
    ///
    /// # Panics
    /// Panics if `EVENT_CONTEXT_KEY` is missing.
    #[inline]
    fn event_context(&self) -> &EventContext {
        self.context
            .get(EVENT_CONTEXT_KEY)
            .expect("Event context not found")
    }

    /// Build last shown message snapshot for the current stack.
    ///
    /// # Notes
    /// The persisted stack snapshot determines which message can be edited.
    fn get_last_message(&self, stack: &Stack, event_ctx: &EventContext) -> Option<OldMessage> {
        let id = stack.last_message_id?;
        Some(
            OldMessage::new(
                stack
                    .last_message_chat
                    .clone()
                    .unwrap_or_else(|| event_ctx.chat.clone()),
                id,
                stack.last_text.clone(),
                stack.has_protected_content,
                stack.last_reply_markup_type,
                stack.last_reply_markup.clone(),
                if stack.last_message_chat.is_some() {
                    stack.last_business_connection_id.clone()
                } else {
                    event_ctx
                        .business_connection_id
                        .as_deref()
                        .map(Box::<str>::from)
                },
                stack.message_type,
                stack.last_link_preview_options.clone(),
            )
            .with_media(
                stack.last_media_id.clone(),
                stack.last_media_unique_id.clone(),
                stack.last_media_content_type,
            )
            .with_render_options(
                stack.last_parse_mode.clone(),
                stack.last_media_options.clone(),
            )
            .with_message_thread_id(stack.last_message_thread_id),
        )
    }

    /// Calculate show mode based on chat type, stack state and current event.
    fn calc_show_mode(&self, stack: &Stack, event_ctx: &EventContext) -> ShowMode {
        if self.show_mode != ShowMode::Auto {
            return self.show_mode;
        }
        self.calc_default_show_mode(stack, event_ctx)
    }

    fn calc_default_show_mode(&self, stack: &Stack, event_ctx: &EventContext) -> ShowMode {
        let is_private = matches!(event_ctx.chat, telers::types::Chat::Private(_));
        if !is_private {
            return ShowMode::Edit;
        }
        if stack.last_reply_markup_type == Some(ReplyMarkupType::ReplyKeyboardMarkup) {
            return ShowMode::DeleteAndSend;
        }
        if stack.id != DEFAULT_STACK_ID {
            return ShowMode::Edit;
        }
        if let ChatEvent::Message(message) = &self.event {
            if message.media_group_id().is_none() {
                return ShowMode::Send;
            }
            let mg = message.media_group_id();
            if mg == stack.last_income_media_group_id.as_deref() {
                return ShowMode::Edit;
            }
            return ShowMode::Send;
        }
        ShowMode::Edit
    }

    fn render_context(&self, ctx: &Context) -> RenderContext {
        RenderContext {
            context: Arc::new(ctx.clone()),
            data: Arc::new(base_data(ctx)),
            event: Arc::new(self.event.clone()),
            event_context: Arc::new(self.event_context().clone()),
            runtime_context: Arc::new(self.context.clone()),
        }
    }

    fn check_scope(&self) -> Result<(), DialogError> {
        if self
            .foreground_scope
            .as_ref()
            .is_some_and(|scope| scope.strong_count() == 0)
        {
            return Err(DialogError::NoContext);
        }
        Ok(())
    }

    async fn read_storage(&self) -> Result<DialogStorage, DialogError> {
        self.check_scope()?;
        Ok(self
            .fsm
            .get_value::<_, DialogStorage>(STORAGE_KEY)
            .await
            .map_err(Into::into)?
            .unwrap_or_default())
    }

    async fn load_message_storage(
        &self,
        message: &Message,
    ) -> Result<Option<DialogStorage>, DialogError> {
        let mut storage = self.read_storage().await?;
        let Some(target) = storage.message_stack(
            message,
            self.event_context().bot_id,
            self.target_stack.as_deref(),
        ) else {
            return Ok(None);
        };
        storage.selected_stack = Some(target.to_owned());
        Ok(Some(storage))
    }

    async fn load_storage(&self) -> Result<DialogStorage, DialogError> {
        let mut storage = self.read_storage().await?;
        let target = match (self.target_stack.as_deref(), &self.event) {
            (Some(stack), _) => Some(stack),
            (_, ChatEvent::DialogUpdateEvent(event)) => event.stack_id.as_deref(),
            (_, ChatEvent::Message(message)) if message.reply_to_message().is_some() => {
                storage.message_stack(message, self.event_context().bot_id, None)
            }
            (_, ChatEvent::CallbackQuery(callback)) => {
                match callback.data.as_deref().and_then(callback_intent_id) {
                    Some(id) => {
                        let (stack, _) = storage
                            .callback_context(callback, id)
                            .ok_or(DialogError::NoContext)?;
                        Some(stack.id.as_str())
                    }
                    None => None,
                }
            }
            _ => None,
        };
        storage.selected_stack = Some(target.unwrap_or(DEFAULT_STACK_ID).to_owned());
        Ok(storage)
    }

    #[cfg(any(test, feature = "test-tools"))]
    pub(crate) async fn test_context(
        &self,
        message_ids: &[i64],
    ) -> Result<(Option<i64>, Option<Context>), DialogError> {
        let storage = self.read_storage().await?;
        for &id in message_ids.iter().rev() {
            if let Some(ctx) = storage
                .stacks
                .values()
                .find(|stack| stack.last_message_id == Some(id))
                .and_then(Stack::last_intent_id)
                .and_then(|intent| storage.contexts.get(intent))
            {
                return Ok((Some(id), Some(ctx.clone())));
            }
        }
        Ok((None, storage.current_context().map(|(_, ctx)| ctx.clone())))
    }

    /// Save dialog storage to FSM.
    async fn save_storage(&self, storage: DialogStorage) -> Result<(), DialogError> {
        self.check_scope()?;
        self.fsm
            .set_value(STORAGE_KEY, storage)
            .await
            .map_err(Into::into)?;
        Ok(())
    }

    fn resolve_dialog(&self, state: &str) -> Result<Arc<dyn crate::dialog::Dialog>, DialogError> {
        self.registry
            .find_by_state(state)
            .ok_or(DialogError::DialogNotFound)
    }

    /// Check access for the current user against the active stack/context validator.
    fn check_access(
        &self,
        stack: &Stack,
        context: Option<&Context>,
        event_ctx: &EventContext,
    ) -> Result<(), DialogError> {
        if self
            .registry
            .access_validator()
            .is_allowed(stack, context, &self.event, event_ctx)
        {
            return Ok(());
        }
        warn!(
            user_id = event_ctx.user.id,
            "Access denied by dialog access settings"
        );
        Err(DialogError::AccessDenied {
            user_id: event_ctx.user.id,
        })
    }

    fn clear_current_stack(storage: &mut DialogStorage) {
        let ids = {
            let stack = storage.current_stack_mut();
            mem::take(&mut stack.intents)
        };
        for id in ids {
            storage.contexts.remove(&id);
        }
    }

    /// Discard the selected stack without running close or result handlers.
    ///
    /// # Errors
    /// Returns access, storage or message cleanup errors.
    pub async fn reset_stack<Client: Session>(&self, bot: &Bot<Client>) -> Result<(), DialogError> {
        let mut storage = match &self.event {
            ChatEvent::Message(message) => {
                let Some(storage) = self.load_message_storage(message).await? else {
                    return Ok(());
                };
                storage
            }
            _ => self.load_storage().await?,
        };
        let Some(stack) = storage.current_stack() else {
            return Ok(());
        };
        let event = self.event_context();
        let ctx = stack
            .last_intent_id()
            .and_then(|id| storage.contexts.get(id));
        self.check_access(stack, ctx, event)?;
        let id = stack.id.clone();
        let old_message = self.get_last_message(stack, event);
        let mode = self.calc_show_mode(stack, event);
        Self::clear_current_stack(&mut storage);
        storage.finish_stack(&id);
        self.save_storage(storage).await?;
        MessageManager::close_message(bot, mode, old_message.as_ref()).await
    }

    /// Check whether current stack has context.
    ///
    /// # Errors
    /// Returns storage errors.
    pub async fn has_context(&self) -> Result<bool, DialogError> {
        Ok(self.load_storage().await?.current_context().is_some())
    }

    /// Get current dialog context.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn current_context(&self) -> Result<Context, DialogError> {
        self.load_storage()
            .await?
            .current_context()
            .map(|(_, ctx)| ctx.clone())
            .ok_or(DialogError::NoContext)
    }

    async fn apply_button_action<Client: Session>(
        &self,
        bot: &Bot<Client>,
        action: ButtonAction,
    ) -> Result<ActionOutcome, DialogError> {
        debug!(action = ?action, "Apply button action");
        let mut needs_show = false;
        let mut outcome = ActionOutcome::default();
        let mut pending = vec![action];
        while let Some(action) = pending.pop() {
            match action {
                ButtonAction::Noop => {
                    outcome.handled = true;
                    needs_show = true;
                }
                ButtonAction::SwitchTo(state) => {
                    self.switch_to(state).await?;
                    needs_show = true;
                    outcome.handled = true;
                }
                ButtonAction::Next => {
                    self.next().await?;
                    needs_show = true;
                    outcome.handled = true;
                }
                ButtonAction::Back => {
                    self.back().await?;
                    needs_show = true;
                    outcome.handled = true;
                }
                ButtonAction::Start {
                    state,
                    data,
                    mode,
                } => {
                    let _ = Box::pin(self.start(bot, state, data, mode)).await?;
                    if mode != StartMode::NewStack {
                        needs_show = false;
                    }
                    outcome.handled = true;
                    outcome.already_shown = true;
                }
                ButtonAction::ResetStack => {
                    self.reset_stack(bot).await?;
                    needs_show = false;
                    outcome.handled = true;
                    outcome.already_shown = true;
                }
                ButtonAction::Done => {
                    let _ = Box::pin(self.done(bot, None)).await?;
                    needs_show = false;
                    outcome.handled = true;
                    outcome.already_shown = true;
                }
                ButtonAction::DoneWithResult(result) => {
                    let _ = Box::pin(self.done_with_result(bot, None, result)).await?;
                    needs_show = false;
                    outcome.handled = true;
                    outcome.already_shown = true;
                }
                ButtonAction::SetDialogData(data) => {
                    self.set_dialog_data(data).await?;
                    needs_show = true;
                    outcome.handled = true;
                }
                ButtonAction::SetDialogValue {
                    key,
                    value,
                } => {
                    self.set_dialog_value(key, value).await?;
                    needs_show = true;
                    outcome.handled = true;
                }
                ButtonAction::ExtendDialogData(entries) => {
                    self.extend_dialog_data(entries).await?;
                    needs_show = true;
                    outcome.handled = true;
                }
                ButtonAction::SetWidgetData(data) => {
                    self.set_widget_data(data).await?;
                    needs_show = true;
                    outcome.handled = true;
                }
                ButtonAction::SetWidgetValue {
                    key,
                    value,
                } => {
                    self.set_widget_value(key, value).await?;
                    needs_show = true;
                    outcome.handled = true;
                }
                ButtonAction::ExtendWidgetData(entries) => {
                    self.extend_widget_data(entries).await?;
                    needs_show = true;
                    outcome.handled = true;
                }
                ButtonAction::Chain(actions) => {
                    pending.extend(actions.into_vec().into_iter().rev());
                }
            }
        }
        if needs_show && self.has_context().await? {
            let _ = self.show(bot, None).await?;
            outcome.already_shown = true;
        }
        Ok(outcome)
    }

    /// Start dialog and show it.
    ///
    /// # Notes
    /// - `StartMode::ResetStack` clears current stack and its contexts.
    /// - `StartMode::NewStack` opens a separate stack without redirecting later messages.
    ///   Use [`Self::for_stack`] with the returned context's stack ID to target it.
    ///
    /// # Errors
    /// - If storage error occurs.
    /// - If showing fails.
    pub async fn start<Client: Session>(
        &self,
        bot: &Bot<Client>,
        state: impl Into<String>,
        data: Data,
        mode: StartMode,
    ) -> Result<Context, DialogError> {
        self.start_with_access_settings(bot, state, data, mode, None)
            .await
    }

    pub async fn start_with_access_settings<Client: Session>(
        &self,
        bot: &Bot<Client>,
        state: impl Into<String>,
        data: Data,
        mode: StartMode,
        access_settings: Option<crate::AccessSettings>,
    ) -> Result<Context, DialogError> {
        let state = state.into();
        debug!(state = %state, mode = ?mode, "Start dialog");
        let target_dialog = self.resolve_dialog(&state)?;
        let effective_mode = if mode == StartMode::NewStack {
            mode
        } else {
            match target_dialog.launch_mode() {
                LaunchMode::Root | LaunchMode::Exclusive => StartMode::ResetStack,
                _ => mode,
            }
        };
        let mut storage = self.load_storage().await?;
        if let Some(stack) = storage.current_stack() {
            let current_ctx = stack
                .last_intent_id()
                .and_then(|id| storage.contexts.get(id));
            self.check_access(stack, current_ctx, self.event_context())?;
        }
        if let Some(current_ctx) = storage
            .current_stack()
            .and_then(Stack::last_intent_id)
            .and_then(|id| storage.contexts.get(id))
            .cloned()
        {
            let current_dialog = self.resolve_dialog(&current_ctx.state)?;
            if current_dialog.launch_mode() == LaunchMode::Exclusive
                && !current_dialog.contains_state(&state)
                && effective_mode == StartMode::Normal
            {
                error!(
                    current_state = %current_ctx.state,
                    requested_state = %state,
                    "Reject start because exclusive dialog is active"
                );
                return Err(DialogError::ExclusiveDialogActive);
            }
        }

        let inherited_access = storage.current_stack().and_then(|stack| {
            if effective_mode == StartMode::Normal {
                stack
                    .last_intent_id()
                    .and_then(|id| storage.contexts.get(id))
                    .and_then(|context| context.access_settings.clone())
                    .or_else(|| stack.access_settings.clone())
            } else if effective_mode == StartMode::ResetStack {
                stack.access_settings.clone()
            } else {
                None
            }
        });
        if target_dialog.launch_mode() == LaunchMode::SingleTop
            && effective_mode != StartMode::NewStack
        {
            let top_id = storage
                .current_stack()
                .and_then(Stack::last_intent_id)
                .map(str::to_owned);
            if let Some(top_id) = top_id {
                if storage
                    .contexts
                    .get(&top_id)
                    .is_some_and(|context| target_dialog.contains_state(&context.state))
                {
                    let _ = storage.current_stack_mut().pop();
                    storage.contexts.remove(&top_id);
                }
            }
        }

        match effective_mode {
            StartMode::Normal => {}
            StartMode::ResetStack => {
                debug!("Reset current dialog stack before start");
                Self::clear_current_stack(&mut storage);
            }
            StartMode::NewStack => {
                let stack_id = generate_id();
                debug!(stack_id = %stack_id, "Created new dialog stack");
                storage.selected_stack = Some(stack_id);
            }
        }
        let stack = storage.current_stack_mut();
        if stack.intents.len() >= STACK_LIMIT {
            return Err(DialogError::StackOverflow);
        }
        let mut ctx = stack.push(state, data);
        ctx.access_settings = access_settings.or(inherited_access);
        debug!(context_id = %ctx.id, state = %ctx.state, "Pushed new dialog context");
        storage.contexts.insert(ctx.id.clone(), ctx.clone());
        self.save_storage(storage).await?;
        if self.target_stack.as_deref() != Some(&ctx.stack_id) {
            self.clone()
                .for_stack(ctx.stack_id.clone())
                .finish_start(bot, target_dialog.as_ref(), ctx)
                .await
        } else {
            self.finish_start(bot, target_dialog.as_ref(), ctx).await
        }
    }

    async fn finish_start<Client: Session>(
        &self,
        bot: &Bot<Client>,
        dialog: &dyn crate::dialog::Dialog,
        ctx: Context,
    ) -> Result<Context, DialogError> {
        let runtime = DialogRuntime::new(self, bot);
        let mut already_shown = false;
        if let Some(action) = dialog.process_start(ctx.clone(), &runtime).await? {
            already_shown = self.apply_button_action(bot, action).await?.already_shown;
        }
        let current = match self.current_context().await {
            Ok(current) => Some(current),
            Err(DialogError::NoContext) => None,
            Err(err) => return Err(err),
        };
        if let Some(current) = current {
            if current.id == ctx.id {
                if !already_shown && !runtime.was_shown() {
                    let _ = self.show(bot, None).await?;
                }
                return Ok(current);
            }
        }
        Ok(ctx)
    }

    /// Switch current context state.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn switch_to(&self, state: impl Into<String>) -> Result<(), DialogError> {
        let state = state.into();
        debug!(state = %state, "Switch current dialog state");
        let mut storage = self.load_storage().await?;
        let stack = storage.current_stack_mut();
        let id = stack
            .last_intent_id()
            .ok_or(DialogError::NoContext)?
            .to_owned();
        let current_state = storage
            .contexts
            .get(&id)
            .map(|ctx| ctx.state.clone())
            .ok_or(DialogError::NoContext)?;
        let dialog = self.resolve_dialog(&current_state)?;
        if !dialog.contains_state(&state) {
            return Err(DialogError::InvalidState(state));
        }
        let ctx = storage
            .contexts
            .get_mut(&id)
            .ok_or(DialogError::NoContext)?;
        debug!(context_id = %ctx.id, from = %ctx.state, to = %state, "Dialog state switched");
        ctx.state = state;
        self.save_storage(storage).await?;
        Ok(())
    }

    /// Move to the next state of the current dialog.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If there is no next state.
    /// - If storage error occurs.
    pub async fn next(&self) -> Result<(), DialogError> {
        let ctx = self.current_context().await?;
        let dialog = self.resolve_dialog(&ctx.state)?;
        let next_state = dialog
            .next_state(&ctx.state)
            .ok_or_else(|| DialogError::TransitionNotFound(ctx.state.clone()))?;
        debug!(from = %ctx.state, to = %next_state, "Move to next dialog state");
        self.switch_to(next_state).await
    }

    /// Move to the previous state of the current dialog.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If there is no previous state.
    /// - If storage error occurs.
    pub async fn back(&self) -> Result<(), DialogError> {
        let ctx = self.current_context().await?;
        let dialog = self.resolve_dialog(&ctx.state)?;
        let prev_state = dialog
            .prev_state(&ctx.state)
            .ok_or_else(|| DialogError::TransitionNotFound(ctx.state.clone()))?;
        debug!(from = %ctx.state, to = %prev_state, "Move to previous dialog state");
        self.switch_to(prev_state).await
    }

    /// Try to handle a callback query with the current dialog keyboard.
    ///
    /// Returns `true` when callback data belongs to the current dialog and was handled.
    ///
    /// # Errors
    /// Returns storage, callback answering, or action-application errors.
    pub async fn handle_callback_query<Client: Session>(
        &self,
        bot: &Bot<Client>,
        callback_query: CallbackQuery,
    ) -> Result<bool, DialogError> {
        let Some(data) = callback_query.data.as_deref() else {
            return Ok(false);
        };
        let Some(intent_id) = callback_intent_id(data) else {
            return Ok(false);
        };
        let storage = self.read_storage().await?;
        let Some((stack, ctx)) = storage.callback_context(&callback_query, intent_id) else {
            return Ok(false);
        };
        if self
            .target_stack
            .as_ref()
            .is_some_and(|target| target != &ctx.stack_id)
        {
            return Ok(false);
        }
        debug!(callback_data = %data, "Handle dialog callback query");
        self.check_access(stack, Some(ctx), self.event_context())?;
        let dialog = self.resolve_dialog(&ctx.state)?;
        let render_ctx = dialog
            .load_data(&ctx.state, &self.render_context(ctx))
            .await?;
        let click = ClickContext::from_render_context(render_ctx, data);
        let Some(action) = dialog.handle_callback(&ctx.state, &click).await else {
            trace!(state = %ctx.state, "Callback does not belong to current dialog");
            return Ok(false);
        };
        self.answer_callback(bot, &callback_query).await?;
        self.clone()
            .for_stack(ctx.stack_id.clone())
            .apply_button_action(bot, action)
            .await
            .map(|outcome| outcome.handled)
    }

    /// Try to handle a message with the current dialog message input.
    ///
    /// Returns `true` when the current window accepted the message and produced an action.
    ///
    /// # Errors
    /// Returns storage, rendering, or action-application errors.
    pub async fn handle_message<Client: Session>(
        &self,
        bot: &Bot<Client>,
        message: Message,
    ) -> Result<bool, DialogError> {
        debug!(message_id = message.message_id(), "Handle dialog message");
        let Some(storage) = self.load_message_storage(&message).await? else {
            return Ok(false);
        };
        let Some((stack, ctx)) = storage.current_context() else {
            trace!("Ignoring message because no active dialog context exists");
            return Ok(false);
        };
        self.check_access(stack, Some(ctx), self.event_context())?;
        let dialog = self.resolve_dialog(&ctx.state)?;
        let Some(action) = dialog.handle_message(&ctx.state, ctx, message).await else {
            trace!(state = %ctx.state, "Message does not belong to current dialog");
            return Ok(false);
        };
        self.clone()
            .for_stack(ctx.stack_id.clone())
            .apply_button_action(bot, action)
            .await
            .map(|outcome| outcome.handled)
    }

    /// Answer a callback query without notification text.
    ///
    /// # Errors
    /// Returns telegram request errors as `DialogError`.
    pub async fn answer_callback<Client: Session>(
        &self,
        bot: &Bot<Client>,
        callback_query: &CallbackQuery,
    ) -> Result<(), DialogError> {
        trace!(callback_id = %callback_query.id, "Answer callback query");
        let answer = bot
            .send(AnswerCallbackQuery::new(callback_query.id.clone()))
            .await;
        match answer {
            Ok(_) => Ok(()),
            Err(telers::errors::SessionErrorKind::Telegram(
                telers::errors::TelegramErrorKind::BadRequest {
                    message,
                },
            )) if message.to_ascii_lowercase().contains("query is too old")
                || message.to_ascii_lowercase().contains("query id is invalid") =>
            {
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Close current dialog and show previous one if needed.
    ///
    /// # Notes
    /// Shows previous context only if the current context didn't change during close.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    /// - If showing fails.
    pub async fn done<Client: Session>(
        &self,
        bot: &Bot<Client>,
        show_mode: Option<ShowMode>,
    ) -> Result<Option<Context>, DialogError> {
        self.done_inner(bot, show_mode, None).await
    }

    /// Close current dialog and pass a result to the parent dialog if it exists.
    ///
    /// # Errors
    /// Same as [`Self::done`].
    pub async fn done_with_result<Client: Session>(
        &self,
        bot: &Bot<Client>,
        show_mode: Option<ShowMode>,
        result: Data,
    ) -> Result<Option<Context>, DialogError> {
        self.done_inner(bot, show_mode, Some(result)).await
    }

    async fn done_inner<Client: Session>(
        &self,
        bot: &Bot<Client>,
        show_mode: Option<ShowMode>,
        result: Option<Data>,
    ) -> Result<Option<Context>, DialogError> {
        debug!(show_mode = ?show_mode, "Close current dialog context");
        let closing_ctx = self.current_context().await?;
        let closing_dialog = self.resolve_dialog(&closing_ctx.state)?;
        let runtime = DialogRuntime::new(self, bot);
        closing_dialog
            .process_close(closing_ctx.clone(), result.clone(), &runtime)
            .await?;
        let mut storage = self.load_storage().await?;
        if !storage
            .current_stack()
            .and_then(Stack::last_intent_id)
            .is_some_and(|id| id == closing_ctx.id)
        {
            return Ok(Some(closing_ctx));
        }
        let event_ctx = self.event_context();
        let old_message = storage
            .current_stack()
            .and_then(|stack| self.get_last_message(stack, event_ctx));
        let close_show_mode = storage.current_stack().map_or(ShowMode::Auto, |stack| {
            let show_mode = show_mode.unwrap_or(self.show_mode);
            if show_mode == ShowMode::Auto {
                self.calc_show_mode(stack, event_ctx)
            } else {
                show_mode
            }
        });
        let id = {
            let stack = storage.current_stack_mut();
            stack.pop().ok_or(DialogError::NoContext)?
        };
        let closed_ctx = storage.contexts.remove(&id);
        trace!(
            context_id = %id,
            found = closed_ctx.is_some(),
            "Removed current dialog context"
        );
        let parent_ctx = storage
            .current_stack()
            .and_then(|stack| stack.last_intent_id())
            .and_then(|id| storage.contexts.get(id))
            .cloned();
        if parent_ctx.is_none() {
            storage.finish_stack(&closing_ctx.stack_id);
        }
        self.save_storage(storage).await?;

        runtime.reset_shown();
        let mut callback_outcome = ActionOutcome::default();
        if let (Some(parent_ctx), Some(closed_ctx)) = (parent_ctx.as_ref(), closed_ctx.as_ref()) {
            let parent_dialog = self.resolve_dialog(&parent_ctx.state)?;
            let result_ctx = crate::entities::ResultContext::new(
                parent_ctx,
                &closed_ctx.start_data,
                &result.unwrap_or_default(),
                &self.event,
                event_ctx,
                &self.context,
            );
            if let Some(action) = parent_dialog
                .process_result_with_manager(&parent_ctx.state, result_ctx, &runtime)
                .await?
            {
                callback_outcome = self.apply_button_action(bot, action).await?;
            }
        }

        if let Some(parent_ctx) = parent_ctx {
            if self
                .current_context()
                .await
                .is_ok_and(|current| current.id == parent_ctx.id)
                && !callback_outcome.already_shown
                && !runtime.was_shown()
            {
                trace!("Show previous dialog context after done");
                let _ = self.show(bot, show_mode).await?;
            }
        } else {
            MessageManager::close_message(bot, close_show_mode, old_message.as_ref()).await?;
        }
        Ok(closed_ctx)
    }

    /// Get dialog data for current context.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn dialog_data(&self) -> Result<DataMap, DialogError> {
        Ok(self.current_context().await?.dialog_data)
    }

    /// Get widget data for current context.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn widget_data(&self) -> Result<DataMap, DialogError> {
        Ok(self.current_context().await?.widget_data)
    }

    /// Replace dialog data for current context.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn set_dialog_data(&self, data: DataMap) -> Result<(), DialogError> {
        debug!(keys = data.len(), "Replace dialog data");
        let mut storage = self.load_storage().await?;
        let stack = storage.current_stack_mut();
        let id = stack
            .last_intent_id()
            .ok_or(DialogError::NoContext)?
            .to_string();
        let ctx = storage
            .contexts
            .get_mut(&id)
            .ok_or(DialogError::NoContext)?;
        ctx.dialog_data = data;
        self.save_storage(storage).await?;
        Ok(())
    }

    /// Replace widget data for current context.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn set_widget_data(&self, data: DataMap) -> Result<(), DialogError> {
        debug!(keys = data.len(), "Replace widget data");
        let mut storage = self.load_storage().await?;
        let stack = storage.current_stack_mut();
        let id = stack
            .last_intent_id()
            .ok_or(DialogError::NoContext)?
            .to_string();
        let ctx = storage
            .contexts
            .get_mut(&id)
            .ok_or(DialogError::NoContext)?;
        ctx.widget_data = data;
        self.save_storage(storage).await?;
        Ok(())
    }

    /// Set single value in dialog data for current context.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn set_dialog_value(
        &self,
        key: impl Into<String>,
        value: Data,
    ) -> Result<(), DialogError> {
        let key = key.into();
        debug!(key = %key, value = ?value, "Set dialog value");
        let mut storage = self.load_storage().await?;
        let stack = storage.current_stack_mut();
        let id = stack
            .last_intent_id()
            .ok_or(DialogError::NoContext)?
            .to_string();
        let ctx = storage
            .contexts
            .get_mut(&id)
            .ok_or(DialogError::NoContext)?;
        ctx.dialog_data.insert(key, value);
        self.save_storage(storage).await?;
        Ok(())
    }

    /// Set single value in widget data for current context.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn set_widget_value(
        &self,
        key: impl Into<String>,
        value: Data,
    ) -> Result<(), DialogError> {
        let key = key.into();
        debug!(key = %key, value = ?value, "Set widget value");
        let mut storage = self.load_storage().await?;
        let stack = storage.current_stack_mut();
        let id = stack
            .last_intent_id()
            .ok_or(DialogError::NoContext)?
            .to_string();
        let ctx = storage
            .contexts
            .get_mut(&id)
            .ok_or(DialogError::NoContext)?;
        ctx.widget_data.insert(key, value);
        self.save_storage(storage).await?;
        Ok(())
    }

    /// Merge many key/value pairs into dialog data with one storage round-trip.
    ///
    /// Each entry overwrites any existing value for the same key. Use this
    /// instead of repeated [`set_dialog_value`] calls when seeding several
    /// values at once.
    ///
    /// [`set_dialog_value`]: Self::set_dialog_value
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn extend_dialog_data<I, K>(&self, entries: I) -> Result<(), DialogError>
    where
        I: IntoIterator<Item = (K, Data)>,
        K: Into<String>,
    {
        let entries: Vec<_> = entries
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect();
        debug!(keys = entries.len(), "Extend dialog data");
        let mut storage = self.load_storage().await?;
        let (_, ctx) = storage
            .current_context_mut()
            .ok_or(DialogError::NoContext)?;
        ctx.dialog_data.extend(entries);
        self.save_storage(storage).await?;
        Ok(())
    }

    /// Merge many key/value pairs into widget data with one storage round-trip.
    ///
    /// Each entry overwrites any existing value for the same key.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If storage error occurs.
    pub async fn extend_widget_data<I, K>(&self, entries: I) -> Result<(), DialogError>
    where
        I: IntoIterator<Item = (K, Data)>,
        K: Into<String>,
    {
        let entries: Vec<_> = entries
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect();
        debug!(keys = entries.len(), "Extend widget data");
        let mut storage = self.load_storage().await?;
        let (_, ctx) = storage
            .current_context_mut()
            .ok_or(DialogError::NoContext)?;
        ctx.widget_data.extend(entries);
        self.save_storage(storage).await?;
        Ok(())
    }

    /// Merge entries into the active dialog and refresh its current window.
    ///
    /// The data is saved even if rendering or delivery fails. With [`ShowMode::NoUpdate`],
    /// only the data changes. Returns the last dialog message id, if any.
    ///
    /// # Errors
    /// Returns context, access, storage, rendering or delivery errors.
    pub async fn update<Client, I, K>(
        &self,
        bot: &Bot<Client>,
        entries: I,
        show_mode: Option<ShowMode>,
    ) -> Result<Option<i64>, DialogError>
    where
        Client: Session,
        I: IntoIterator<Item = (K, Data)>,
        K: Into<String>,
    {
        let data = entries
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect();
        let storage = match &self.event {
            ChatEvent::Message(message) => self
                .load_message_storage(message)
                .await?
                .ok_or(DialogError::NoContext)?,
            _ => self.load_storage().await?,
        };
        self.refresh(bot, storage, data, show_mode).await
    }

    /// Render and show current dialog.
    ///
    /// # Notes
    /// If `show_mode` is provided, it overrides `self.show_mode` for this call.
    ///
    /// # Errors
    /// - If there is no current context.
    /// - If dialog is not found.
    /// - If sending/editing message fails.
    pub async fn show<Client: Session>(
        &self,
        bot: &Bot<Client>,
        show_mode: Option<ShowMode>,
    ) -> Result<Option<i64>, DialogError> {
        let storage = self.load_storage().await?;
        self.refresh(bot, storage, DataMap::new(), show_mode).await
    }

    async fn refresh<Client: Session>(
        &self,
        bot: &Bot<Client>,
        mut storage: DialogStorage,
        data: DataMap,
        show_mode: Option<ShowMode>,
    ) -> Result<Option<i64>, DialogError> {
        let (stack, ctx) = storage
            .current_context_mut()
            .ok_or(DialogError::NoContext)?;
        self.check_access(stack, Some(ctx), self.event_context())?;
        let changed = !data.is_empty();
        ctx.dialog_data.extend(data);
        let previous = stack.last_message_id;
        let result = self.render_message(bot, stack, ctx, show_mode).await;
        if changed || matches!(result, Ok(Some(_))) {
            self.save_storage(storage).await?;
        }
        result.map(|id| id.or(previous))
    }

    async fn render_message<Client: Session>(
        &self,
        bot: &Bot<Client>,
        stack: &mut Stack,
        ctx: &Context,
        show_mode: Option<ShowMode>,
    ) -> Result<Option<i64>, DialogError> {
        debug!(show_mode = ?show_mode, "Render and show current dialog");
        let event_ctx = self.event_context();
        let override_mode = show_mode.unwrap_or(self.show_mode);
        if override_mode == ShowMode::NoUpdate {
            return Ok(None);
        }
        let dialog = self.resolve_dialog(&ctx.state)?;
        let render_ctx = dialog
            .load_data(&ctx.state, &self.render_context(ctx))
            .await?;
        let msg = dialog
            .render(&ctx.state, &render_ctx)
            .await
            .ok_or(DialogError::DialogNotFound)?;
        let mut msg = msg;
        if override_mode != ShowMode::Auto {
            msg.show_mode = override_mode;
        }
        if msg.show_mode == ShowMode::Auto {
            msg.show_mode = self.calc_default_show_mode(stack, event_ctx);
        }
        if msg.show_mode == ShowMode::NoUpdate {
            return Ok(None);
        }
        if stack.id != DEFAULT_STACK_ID
            && msg.reply_markup.as_ref().is_some_and(|markup| {
                matches!(markup, telers::types::ReplyMarkup::ReplyKeyboardMarkup(_))
            })
        {
            return Err(DialogError::IncompatibleReplyKeyboard);
        }
        let media_source = msg.media.as_ref().and_then(|media| {
            (media.path.is_some() || media.url.is_some()).then(|| {
                (
                    media.path.as_deref().map(Box::<str>::from),
                    media.url.as_deref().map(Box::<str>::from),
                    media.content_type,
                )
            })
        });
        if let Some(media) = msg.media.as_mut() {
            if media.file_id.is_none() {
                if let Some(cached) = self.registry.media_id_storage().get_media_id(
                    media.path.as_deref(),
                    media.url.as_deref(),
                    media.content_type,
                ) {
                    media.file_id = Some(cached);
                }
            }
        }
        let old_message = self.get_last_message(stack, event_ctx);
        let new_old = MessageManager::show_message(bot, msg, old_message).await?;
        if let Some((path, url, content_type)) = media_source {
            if let Some(file_id) = new_old.media_file_id.as_deref() {
                let media_id = match new_old.media_unique_id.as_deref() {
                    Some(unique_id) => {
                        MediaId::with_unique_id(file_id.to_owned(), unique_id.to_owned())
                    }
                    None => MediaId::new(file_id.to_owned()),
                };
                self.registry.media_id_storage().save_media_id(
                    path.as_deref(),
                    url.as_deref(),
                    content_type,
                    media_id,
                );
            }
        }
        stack.last_message_id = Some(new_old.message_id);
        stack.last_message_chat = Some(new_old.chat);
        stack.last_message_thread_id = new_old.message_thread_id;
        stack.last_business_connection_id = new_old.business_connection_id;
        stack.last_text = new_old.text;
        stack.last_parse_mode = new_old.parse_mode;
        stack.last_media_options = new_old.media_options_value;
        stack.last_reply_markup_type = new_old.reply_markup_type;
        stack.last_reply_markup = new_old.reply_markup_value;
        stack.last_link_preview_options = new_old.link_preview_options_value;
        stack.last_media_id = new_old.media_file_id.map(String::from);
        stack.last_media_unique_id = new_old.media_unique_id.map(String::from);
        stack.last_media_content_type = new_old.media_content_type;
        stack.has_protected_content = new_old.has_protected_content;
        stack.message_type = new_old.message_type;
        if let ChatEvent::Message(message) = &self.event {
            stack.last_income_media_group_id = message.media_group_id().map(ToOwned::to_owned);
        }
        debug!(
            message_id = new_old.message_id,
            "Updated last dialog message snapshot"
        );
        Ok(Some(new_old.message_id))
    }
}

#[cfg(test)]
mod tests {
    use super::{DialogControl, DialogManager};
    use crate::{
        dialog,
        dialog::DialogImpl,
        entities::{
            AccessSettings, ChatEvent, Context, DataMap, EventContext, LaunchMode, RenderContext,
            ResultContext, ShowMode, Stack, StartMode, EVENT_CONTEXT_KEY,
        },
        test_tools::DialogTestClient,
        widgets::{
            fn_text, input, keyboard, text, Button, ButtonAction, InlineKeyboard, MessageInput,
            MessageInputContext, WhenCondition,
        },
        window, DialogError, DialogRegistry, IntoDialog, IntoWindow, StackAccessValidator,
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use telers::{
        client::Reqwest,
        enums::ReplyMarkupType,
        fsm::{Context as FSMContext, MemoryStorage, StorageKey},
        serialization::{json, Value},
        types::{CallbackQuery, ChatPrivate, Message, MessageText, User},
        Bot, Context as RuntimeContext,
    };

    const TEST_CHAT_ID: i64 = 10;
    const TEST_USER_ID: i64 = 10;

    pub(super) fn test_bot() -> Bot<Reqwest> {
        Bot::default()
    }

    pub(super) fn test_user() -> User {
        User::new(TEST_USER_ID, false, "tester")
    }

    pub(super) fn message_event(text: &str) -> ChatEvent {
        let message: Message = MessageText::new(1, 1, ChatPrivate::new(TEST_CHAT_ID), text)
            .from(test_user())
            .into();
        ChatEvent::Message(message)
    }

    fn message_event_with_media_group(text: &str, media_group_id: &str) -> ChatEvent {
        let message: Message = MessageText::new(1, 1, ChatPrivate::new(TEST_CHAT_ID), text)
            .media_group_id(media_group_id)
            .from(test_user())
            .into();
        ChatEvent::Message(message)
    }

    async fn store_input_name(_ctx: MessageInputContext, message: MessageText) -> ButtonAction {
        let name = message.text.to_string();
        ButtonAction::chain([
            ButtonAction::set_widget_value("input.name", name.clone()),
            ButtonAction::set_dialog_value("name", name),
            ButtonAction::next(),
        ])
    }

    pub(super) fn runtime_context(event: &ChatEvent) -> RuntimeContext {
        let mut context = RuntimeContext::default();
        context.insert(
            EVENT_CONTEXT_KEY,
            EventContext::new(Bot::<Reqwest>::default(), event.clone()),
        );
        context
    }

    pub(super) fn manager_for_event(
        fsm: FSMContext<MemoryStorage>,
        registry: DialogRegistry,
        event: ChatEvent,
    ) -> DialogManager<MemoryStorage> {
        let mut manager = DialogManager::new(fsm, registry, runtime_context(&event), event);
        manager.set_show_mode(ShowMode::NoUpdate);
        manager
    }

    pub(super) fn test_fsm(bot_id: i64) -> FSMContext<MemoryStorage> {
        let key = StorageKey::new(bot_id, TEST_CHAT_ID, TEST_USER_ID, None, None);
        FSMContext::new(MemoryStorage::new(), key)
    }

    pub(super) fn registry_with<D>(dialogs: impl IntoIterator<Item = D>) -> DialogRegistry
    where
        D: IntoDialog,
    {
        let mut registry = DialogRegistry::new();
        for dialog in dialogs {
            registry = registry.register(dialog).expect("dialog registration");
        }
        registry
    }

    pub(super) fn text_dialog(state: &str, label: &str) -> DialogImpl {
        dialog([window(state, [text(label.to_owned())])])
    }

    fn child_dialog(button: Button) -> DialogImpl {
        let buttons = InlineKeyboard::builder().row([button]).build();
        dialog([window("child", [text("Child"), keyboard(buttons)])])
    }

    fn counting_window(
        state: &str,
        label: &'static str,
        counter: Arc<AtomicUsize>,
    ) -> impl IntoWindow {
        window(
            state,
            [fn_text(move |_: &DataMap| {
                counter.fetch_add(1, Ordering::SeqCst);
                label.to_owned()
            })],
        )
        .show_mode(ShowMode::NoUpdate)
    }

    pub(super) async fn prime_last_message(
        manager: &DialogManager<MemoryStorage>,
        message_id: i64,
    ) {
        let mut storage = manager.load_storage().await.expect("load storage");
        let stack = storage.current_stack_mut();
        stack.last_message_id = Some(message_id);
        stack.last_text = Some("seed".into());
        stack.last_reply_markup_type = None;
        stack.last_reply_markup = None;
        stack.last_link_preview_options = None;
        stack.has_protected_content = None;
        manager.save_storage(storage).await.expect("save storage");
    }

    #[tokio::test]
    async fn get_last_message_restores_media_snapshot_from_stack() {
        let event = message_event("/start");
        let registry = registry_with([text_dialog("state", "State")]);
        let manager = manager_for_event(test_fsm(1), registry, event.clone());
        let event_ctx = EventContext::new(Bot::<Reqwest>::default(), event);
        let mut stack = Stack::new();
        stack.last_message_id = Some(42);
        stack.last_text = Some("caption".into());
        stack.last_media_id = Some("file-photo".to_owned());
        stack.last_media_unique_id = Some("unique-photo".to_owned());
        stack.last_media_content_type = Some(telers::enums::MessageType::Photo);

        let old = manager
            .get_last_message(&stack, &event_ctx)
            .expect("old message");

        assert!(old.has_media());
        assert_eq!(old.media_file_id.as_deref(), Some("file-photo"));
        assert_eq!(old.media_unique_id.as_deref(), Some("unique-photo"));
        assert_eq!(
            old.media_content_type,
            Some(telers::enums::MessageType::Photo)
        );
    }

    #[derive(Clone, Copy)]
    struct DenyAllValidator;

    impl StackAccessValidator for DenyAllValidator {
        fn is_allowed(
            &self,
            _stack: &Stack,
            _context: Option<&Context>,
            _event: &ChatEvent,
            _event_ctx: &EventContext,
        ) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn next_and_back_follow_dialog_transitions() {
        let registry = registry_with([dialog(["first", "second", "third"].map(|state| {
            let navigation = InlineKeyboard::builder()
                .row([Button::back("back", "Back"), Button::next("next", "Next")])
                .build();
            window(state, [text(state), keyboard(navigation)])
        }))]);
        let mut client = DialogTestClient::new(registry);
        client.start("first").await.unwrap();
        assert_eq!(client.state(), Some("first"));

        for state in ["second", "third"] {
            client.click("next").await.unwrap();
            assert_eq!(client.state(), Some(state));
            assert_eq!(client.text(), Some(state));
        }
        assert!(matches!(
            client.click("next").await,
            Err(DialogError::TransitionNotFound(state)) if state == "third"
        ));

        for state in ["second", "first"] {
            client.click("back").await.unwrap();
            assert_eq!(client.state(), Some(state));
            assert_eq!(client.text(), Some(state));
        }
        assert!(matches!(
            client.click("back").await,
            Err(DialogError::TransitionNotFound(state)) if state == "first"
        ));
    }

    #[tokio::test]
    async fn single_top_replaces_top_context_and_resets_context_data() {
        let bot = test_bot();
        let registry = registry_with([dialog([
            window("main", [text("Main")]),
            window("other", [text("Other")]),
        ])
        .with_launch_mode(LaunchMode::SingleTop)]);
        let manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        prime_last_message(&manager, 60).await;

        let first = manager
            .start(&bot, "main", json!({ "step": 1 }), StartMode::Normal)
            .await
            .expect("start main");

        let mut storage = manager.load_storage().await.expect("load storage");
        let top = storage.current_stack_mut().pop().unwrap();
        for _ in 1..super::STACK_LIMIT {
            let ctx = storage.current_stack_mut().push("main", Value::default());
            storage.contexts.insert(ctx.id.clone(), ctx);
        }
        storage.current_stack_mut().intents.push(top);
        let ctx = storage.contexts.get_mut(&first.id).expect("context");
        ctx.dialog_data.insert("dialog".into(), json!(1));
        ctx.widget_data.insert("widget".into(), json!(2));
        ctx.access_settings = Some(AccessSettings {
            user_ids: vec![TEST_USER_ID],
            custom: Some(json!({ "role": "admin" })),
        });
        manager.save_storage(storage).await.expect("save storage");

        let second = manager
            .start(&bot, "other", json!({ "step": 2 }), StartMode::Normal)
            .await
            .expect("start other");

        assert_ne!(second.id, first.id);

        let current = manager.current_context().await.expect("current context");
        assert_eq!(current.id, second.id);
        assert_eq!(current.state, "other");
        assert_eq!(current.start_data, json!({ "step": 2 }));
        assert!(current.dialog_data.is_empty());
        assert!(current.widget_data.is_empty());
        assert_eq!(
            current.access_settings.as_ref().unwrap().user_ids,
            [TEST_USER_ID]
        );
    }

    #[tokio::test]
    async fn exclusive_dialog_resets_stack_and_blocks_other_dialogs() {
        let bot = test_bot();
        let registry = registry_with([
            text_dialog("before", "Before"),
            dialog([window("locked", [text("Locked")])]).with_launch_mode(LaunchMode::Exclusive),
            text_dialog("other", "Other"),
        ]);
        let manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        prime_last_message(&manager, 70).await;

        let _ = manager
            .start(&bot, "before", Value::default(), StartMode::Normal)
            .await
            .expect("start before");
        let _ = manager
            .start(&bot, "locked", Value::default(), StartMode::Normal)
            .await
            .expect("start locked");

        let storage = manager.load_storage().await.expect("load storage");
        assert_eq!(storage.contexts.len(), 1);
        assert_eq!(
            manager.current_context().await.expect("context").state,
            "locked"
        );

        let err = manager
            .start(&bot, "other", Value::default(), StartMode::Normal)
            .await
            .expect_err("exclusive dialog must block other dialogs");
        assert!(matches!(err, DialogError::ExclusiveDialogActive));
    }

    #[tokio::test]
    async fn stack_limit_allows_reset_and_independent_stacks() {
        let bot = test_bot();
        let manager = manager_for_event(
            test_fsm(bot.id),
            registry_with([text_dialog("main", "Main")]),
            message_event("/start"),
        );
        let mut storage = manager.load_storage().await.unwrap();
        for _ in 0..super::STACK_LIMIT - 1 {
            let ctx = storage.current_stack_mut().push("main", Value::default());
            storage.contexts.insert(ctx.id.clone(), ctx);
        }
        manager.save_storage(storage).await.unwrap();
        let top = manager
            .start(&bot, "main", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        assert!(matches!(
            manager
                .start(&bot, "main", Value::default(), StartMode::Normal)
                .await,
            Err(DialogError::StackOverflow)
        ));
        assert_eq!(manager.current_context().await.unwrap().id, top.id);
        let other = manager
            .start(&bot, "main", Value::default(), StartMode::NewStack)
            .await
            .unwrap();
        let separate = manager.clone().for_stack(other.stack_id);
        manager
            .start(&bot, "main", Value::default(), StartMode::ResetStack)
            .await
            .unwrap();
        assert_eq!(manager.load_storage().await.unwrap().contexts.len(), 2);
        manager
            .start(&bot, "main", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        manager
            .apply_button_action(&bot, ButtonAction::reset_stack())
            .await
            .unwrap();
        manager.reset_stack(&bot).await.unwrap();
        assert!(!manager.has_context().await.unwrap());
        assert_eq!(separate.current_context().await.unwrap().id, other.id);
        separate.reset_stack(&bot).await.unwrap();
        let storage = manager.load_storage().await.unwrap();
        assert!(storage.contexts.is_empty());
        assert_eq!(storage.stacks.len(), 1);
    }

    #[tokio::test]
    async fn replies_target_only_the_current_message_of_the_addressed_stack() {
        let bot = test_bot();
        let registry = registry_with([dialog([
            window(
                "ask",
                [text("Name?"), input(MessageInput::new(store_input_name))],
            ),
            window("done", [text("Done")]),
        ])]);
        let fsm = test_fsm(bot.id);
        let manager = manager_for_event(fsm.clone(), registry.clone(), message_event("/start"));
        let other = manager.clone().for_stack("other");
        for (target, id) in [(&manager, 20), (&other, 21)] {
            target
                .start(&bot, "ask", Value::default(), StartMode::Normal)
                .await
                .unwrap();
            let mut storage = target.load_storage().await.unwrap();
            let stack = storage.current_stack_mut();
            stack.last_message_id = Some(id);
            stack.last_message_chat = Some(ChatPrivate::new(TEST_CHAT_ID).into());
            target.save_storage(storage).await.unwrap();
        }
        for (id, thread, handled) in [(19, None, false), (21, Some(99), false), (21, None, true)] {
            let reply: Message = MessageText::new(id, 1, ChatPrivate::new(TEST_CHAT_ID), "Name?")
                .from(User::new(bot.id, true, "Bot"))
                .into();
            let message = MessageText::new(22, 1, ChatPrivate::new(TEST_CHAT_ID), "Alice")
                .from(test_user())
                .reply_to_message(reply);
            let message: Message = match thread {
                Some(id) => message.message_thread_id(id),
                None => message,
            }
            .into();
            let input = manager_for_event(
                fsm.clone(),
                registry.clone(),
                ChatEvent::Message(message.clone()),
            );
            assert_eq!(input.handle_message(&bot, message).await.unwrap(), handled);
            if !handled {
                input.reset_stack(&bot).await.unwrap();
            }
            assert_eq!(manager.current_context().await.unwrap().state, "ask");
        }
        let ctx = other.current_context().await.unwrap();
        assert_eq!(ctx.state, "done");
        assert_eq!(ctx.dialog_data["name"], json!("Alice"));
    }

    #[tokio::test]
    async fn stale_callback_cannot_update_the_replacement_dialog() {
        let bot = test_bot();
        let fsm = test_fsm(bot.id);
        let registry = registry_with([text_dialog("menu", "Menu")]);
        let manager = manager_for_event(fsm.clone(), registry.clone(), message_event("/start"));
        let old = manager
            .start(&bot, "menu", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        let new = manager
            .start(&bot, "menu", Value::default(), StartMode::ResetStack)
            .await
            .unwrap();
        let mut storage = manager.load_storage().await.unwrap();
        let stack = storage.current_stack_mut();
        stack.last_message_id = Some(20);
        stack.last_message_chat = Some(ChatPrivate::new(TEST_CHAT_ID).into());
        manager.save_storage(storage).await.unwrap();
        let callback = |data: String, message_id: i64| {
            let message: Message =
                MessageText::new(message_id, 1, ChatPrivate::new(TEST_CHAT_ID), "Menu")
                    .from(User::new(bot.id, true, "Bot"))
                    .into();
            let query = CallbackQuery::new("callback", test_user(), "instance")
                .message(message)
                .data(data);
            manager_for_event(
                fsm.clone(),
                registry.clone(),
                ChatEvent::CallbackQuery(query),
            )
        };
        for stale in [
            callback(format!("td:{}:submit", old.id), 20),
            callback(format!("td:{}:submit", new.id), 19),
        ] {
            assert!(matches!(
                stale.update(&bot, [("late", json!(true))], None).await,
                Err(DialogError::NoContext)
            ));
            assert!(manager.dialog_data().await.unwrap().is_empty());
        }
        assert_eq!(
            callback("custom".into(), 19)
                .current_context()
                .await
                .unwrap()
                .id,
            new.id
        );
        callback(format!("td:{}:submit", new.id), 20)
            .update(&bot, [("ok", json!(true))], None)
            .await
            .unwrap();
        assert_eq!(manager.dialog_data().await.unwrap()["ok"], json!(true));
    }

    #[tokio::test]
    async fn start_hook_updates_selected_stack_when_command_replies_to_old_message() {
        async fn init(
            _: Context,
            control: &dyn DialogControl,
        ) -> Result<Option<ButtonAction>, DialogError> {
            control
                .update(DataMap::from([("ready".into(), json!(true))]), None)
                .await?;
            Ok(None)
        }
        let bot = test_bot();
        let registry = registry_with([text_dialog("menu", "Menu").on_start(init)]);
        let old: Message = MessageText::new(1, 1, ChatPrivate::new(TEST_CHAT_ID), "Old")
            .from(User::new(bot.id, true, "Bot"))
            .into();
        let command = MessageText::new(2, 1, ChatPrivate::new(TEST_CHAT_ID), "/start")
            .from(test_user())
            .reply_to_message(old);
        let manager = manager_for_event(
            test_fsm(bot.id),
            registry,
            ChatEvent::Message(command.into()),
        );
        let orders = manager.clone().for_stack("orders");
        let ctx = orders
            .start(&bot, "menu", Value::default(), StartMode::ResetStack)
            .await
            .unwrap();
        assert_eq!(ctx.dialog_data["ready"], json!(true));
        assert_eq!(ctx.stack_id, "orders");
        assert!(matches!(
            orders.update(&bot, [("late", json!(true))], None).await,
            Err(DialogError::NoContext)
        ));
        assert!(!manager.has_context().await.unwrap());
    }

    #[tokio::test]
    async fn test_client_tracks_the_visible_stack_and_restores_its_parent() {
        let open = Button::start(
            "open",
            "Open",
            "child",
            Value::default(),
            StartMode::NewStack,
        );
        let menu = dialog([window(
            "menu",
            [
                text("Menu"),
                keyboard(InlineKeyboard::builder().row([open]).build()),
            ],
        )]);
        let mut client = DialogTestClient::new(registry_with([
            menu,
            child_dialog(Button::done("close", "Close")),
        ]));
        client.start("menu").await.unwrap();
        client.click("open").await.unwrap();
        assert_eq!(client.text(), Some("Child"));
        assert_eq!(client.state(), Some("child"));
        assert!(client.has_button("close"));
        client.click("close").await.unwrap();
        assert_eq!(client.text(), Some("Menu"));
        assert_eq!(client.state(), Some("menu"));
        client.click("open").await.unwrap();
    }

    #[tokio::test]
    async fn update_merges_before_render_and_preserves_the_active_intent() {
        use crate::message_manager::tests::{mock_bot, requests};
        let bot = mock_bot(&[(
            200,
            r#"{"ok":true,"result":{"message_id":42,"date":1,"chat":{"id":10,"type":"private"},"text":"Alice 2"}}"#,
        )]);
        let registry = registry_with([dialog([window(
            "profile",
            [crate::widgets::format_text("{name} {balance}")],
        )])]);
        let manager = manager_for_event(test_fsm(bot.id), registry, message_event("/profile"));
        assert!(matches!(
            manager.update(&bot, [("balance", json!(1))], None).await,
            Err(DialogError::NoContext)
        ));
        let initial = manager
            .start(&bot, "profile", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        manager
            .extend_dialog_data([("name", json!("Alice")), ("balance", json!(1))])
            .await
            .unwrap();
        let id = manager
            .update(&bot, [("balance", json!(2))], Some(ShowMode::Send))
            .await
            .unwrap();
        assert_eq!(id, Some(42));
        assert_eq!(requests(&bot)[0].1["text"], json!("Alice 2"));
        let id = manager
            .update(&bot, [("balance", json!(3))], Some(ShowMode::NoUpdate))
            .await
            .unwrap();
        assert_eq!(id, Some(42));
        assert_eq!(requests(&bot).len(), 1);
        let storage = manager.load_storage().await.unwrap();
        let (stack, ctx) = storage.current_context().unwrap();
        assert_eq!(ctx.id, initial.id);
        assert_eq!(ctx.state, initial.state);
        assert_eq!(ctx.dialog_data["balance"], json!(3));
        assert_eq!(stack.last_text.as_deref(), Some("Alice 2"));
    }

    #[tokio::test]
    async fn failed_update_keeps_new_data_and_previous_message() {
        use crate::message_manager::tests::mock_bot;
        let bot = mock_bot(&[(
            403,
            r#"{"ok":false,"error_code":403,"description":"Forbidden: bot was blocked by the user"}"#,
        )]);
        let registry = registry_with([text_dialog("main", "Main")]);
        let manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        manager
            .start(&bot, "main", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        prime_last_message(&manager, 20).await;
        assert!(manager
            .update(&bot, [("balance", json!(7))], Some(ShowMode::Send))
            .await
            .is_err());
        let storage = manager.load_storage().await.unwrap();
        let (stack, ctx) = storage.current_context().unwrap();
        assert_eq!(ctx.dialog_data["balance"], json!(7));
        assert_eq!(stack.last_message_id, Some(20));
        assert_eq!(stack.last_text.as_deref(), Some("seed"));
    }

    #[tokio::test]
    async fn handle_message_applies_message_input_actions() {
        let registry = registry_with([dialog([
            window(
                "ask_name",
                [
                    text("Send your name"),
                    input(MessageInput::new(store_input_name)),
                ],
            ),
            window("done", [text("Done")]),
        ])]);

        let mut client = DialogTestClient::new(registry);
        client.start("ask_name").await.unwrap();
        assert_eq!(client.text(), Some("Send your name"));

        assert!(client.message("Alice").await.unwrap());
        assert_eq!(client.text(), Some("Done"));
        let current = client.current_context().unwrap();
        assert_eq!(current.state, "done");
        assert_eq!(current.dialog_data.get("name"), Some(&json!("Alice")));
        assert_eq!(current.widget_data.get("input.name"), Some(&json!("Alice")));
    }

    #[tokio::test]
    async fn done_rerenders_previous_context_after_pop() {
        let bot = test_bot();
        let root_renders = Arc::new(AtomicUsize::new(0));
        let child_renders = Arc::new(AtomicUsize::new(0));
        let registry = registry_with([dialog([
            counting_window("root", "Root", root_renders.clone()),
            counting_window("child", "Child", child_renders.clone()),
        ])]);
        let mut manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        manager.set_show_mode(ShowMode::Auto);
        prime_last_message(&manager, 80).await;

        let _ = manager
            .start(&bot, "root", Value::default(), StartMode::Normal)
            .await
            .expect("start root");
        let _ = manager
            .start(&bot, "child", Value::default(), StartMode::Normal)
            .await
            .expect("start child");
        assert_eq!(root_renders.load(Ordering::SeqCst), 1);
        assert_eq!(child_renders.load(Ordering::SeqCst), 1);

        let closed = manager
            .done(&bot, None)
            .await
            .expect("done")
            .expect("closed context");

        assert_eq!(closed.state, "child");
        assert_eq!(
            manager
                .current_context()
                .await
                .expect("current context")
                .state,
            "root"
        );
        assert_eq!(root_renders.load(Ordering::SeqCst), 2);
        assert_eq!(child_renders.load(Ordering::SeqCst), 1);

        let storage = manager.load_storage().await.expect("load storage");
        assert_eq!(
            storage
                .current_stack()
                .and_then(|stack| stack.last_message_id),
            Some(80)
        );
    }

    #[tokio::test]
    async fn done_removes_a_separate_stack_only_after_its_last_dialog_closes() {
        let bot = test_bot();
        let registry = registry_with([text_dialog("state", "State")]);
        let manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        let original = manager
            .start(&bot, "state", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        let separate = manager
            .start(&bot, "state", Value::default(), StartMode::NewStack)
            .await
            .unwrap();
        let other = manager.clone().for_stack(separate.stack_id.clone());
        other
            .start(&bot, "state", Value::default(), StartMode::Normal)
            .await
            .unwrap();

        other.done(&bot, None).await.unwrap();
        assert_eq!(other.current_context().await.unwrap().id, separate.id);
        other.done(&bot, None).await.unwrap();

        let storage = manager.load_storage().await.unwrap();
        assert!(!storage.stacks.contains_key(&separate.stack_id));
        assert_eq!(storage.contexts.len(), 1);
        assert_eq!(manager.current_context().await.unwrap().id, original.id);
    }

    #[tokio::test]
    async fn done_with_result_calls_parent_process_result() {
        use crate::entities::ResultContext;

        async fn handle_result(ctx: ResultContext) -> Option<ButtonAction> {
            Some(ButtonAction::chain([
                ButtonAction::set_dialog_value("child_start", ctx.start_data().clone()),
                ButtonAction::set_dialog_value("child_result", ctx.result().clone()),
            ]))
        }

        let bot = test_bot();
        let registry = registry_with([
            dialog([window("parent", [text("Parent")])]).on_process_result(handle_result),
            dialog([window("child", [text("Child")])]),
        ]);
        let manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        prime_last_message(&manager, 85).await;

        let _ = manager
            .start(&bot, "parent", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        let _ = manager
            .start(&bot, "child", json!({ "step": 2 }), StartMode::Normal)
            .await
            .unwrap();

        let closed = manager
            .done_with_result(&bot, None, json!({ "accepted": true }))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(closed.state, "child");

        let parent = manager.current_context().await.unwrap();
        assert_eq!(parent.state, "parent");
        assert_eq!(
            parent.dialog_data.get("child_start"),
            Some(&json!({ "step": 2 }))
        );
        assert_eq!(
            parent.dialog_data.get("child_result"),
            Some(&json!({ "accepted": true }))
        );
    }

    #[tokio::test]
    async fn start_hook_mutates_persisted_context_before_first_render() {
        async fn initialize(
            ctx: Context,
            manager: &dyn DialogControl,
        ) -> Result<Option<ButtonAction>, DialogError> {
            assert_eq!(manager.current_context().await?.id, ctx.id);
            manager
                .set_dialog_value("name", ctx.start_data.clone())
                .await?;
            manager.next().await?;
            Ok(None)
        }

        let bot = test_bot();
        let renders = Arc::new(AtomicUsize::new(0));
        let first_renders = Arc::new(AtomicUsize::new(0));
        let registry = registry_with([dialog([
            counting_window("initial", "Initial", first_renders.clone()),
            counting_window("ready", "Ready", renders.clone()),
        ])
        .on_start(initialize)]);
        let mut manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        manager.set_show_mode(ShowMode::Auto);
        prime_last_message(&manager, 201).await;

        let started = manager
            .start(&bot, "initial", json!("Alice"), StartMode::Normal)
            .await
            .unwrap();

        assert_eq!(started.state, "ready");
        assert_eq!(started.dialog_data.get("name"), Some(&json!("Alice")));
        assert_eq!(first_renders.load(Ordering::SeqCst), 0);
        assert_eq!(renders.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn callback_visibility_uses_current_getter_data_without_persisting_it() {
        let bot = crate::message_manager::tests::mock_bot(&[(200, r#"{"ok":true,"result":true}"#)]);
        let getter_calls = Arc::new(AtomicUsize::new(0));
        let calls = getter_calls.clone();
        let registry = registry_with([dialog([window(
            "parent",
            [
                text("Parent"),
                keyboard(
                    InlineKeyboard::builder()
                        .push(
                            Button::action(
                                "visible",
                                "Visible",
                                ButtonAction::set_dialog_value("clicked", true),
                            )
                            .when(WhenCondition::data_field("allowed")),
                        )
                        .build(),
                ),
            ],
        )
        .show_mode(ShowMode::NoUpdate)
        .getter(move |_ctx: RenderContext| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(DataMap::from([("allowed".to_owned(), json!(true))]))
            }
        })])]);
        let mut manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        manager.set_show_mode(ShowMode::Auto);
        prime_last_message(&manager, 208).await;
        let ctx = manager
            .start(&bot, "parent", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        manager
            .set_dialog_value("allowed", json!(false))
            .await
            .unwrap();
        let callback = CallbackQuery::new("callback", test_user(), "instance")
            .data(format!("td:{}:visible", ctx.id));

        assert!(manager.handle_callback_query(&bot, callback).await.unwrap());

        let data = manager.dialog_data().await.unwrap();
        assert_eq!(data.get("clicked"), Some(&json!(true)));
        assert_eq!(data.get("allowed"), Some(&json!(false)));
        assert_eq!(getter_calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn stale_callbacks_do_not_load_getters() {
        let bot = test_bot();
        let getter_calls = Arc::new(AtomicUsize::new(0));
        let calls = getter_calls.clone();
        let registry = registry_with([dialog([
            window("parent", [text("Parent")]).show_mode(ShowMode::NoUpdate)
        ])
        .getter(move |_ctx: RenderContext| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(DataMap::new())
            }
        })]);
        let mut manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        manager.set_show_mode(ShowMode::Auto);
        prime_last_message(&manager, 209).await;
        manager
            .start(&bot, "parent", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        let ctx = manager.current_context().await.unwrap();
        for data in [
            "td:stale:visible".to_owned(),
            format!("td:{}", ctx.id),
            format!("other:{}:visible", ctx.id),
        ] {
            let callback = CallbackQuery::new("callback", test_user(), "instance").data(data);
            assert!(!manager.handle_callback_query(&bot, callback).await.unwrap());
        }
        assert_eq!(getter_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn start_hook_action_renders_only_once() {
        async fn initialize(
            _ctx: Context,
            _manager: &dyn DialogControl,
        ) -> Result<Option<ButtonAction>, DialogError> {
            Ok(Some(ButtonAction::set_dialog_value("initialized", true)))
        }
        let renders = Arc::new(AtomicUsize::new(0));
        let registry =
            registry_with([
                dialog([counting_window("ready", "Ready", renders.clone())]).on_start(initialize)
            ]);
        let mut client = DialogTestClient::new(registry);
        client.start("ready").await.unwrap();

        assert_eq!(renders.load(Ordering::SeqCst), 1);
        let ctx = client.current_context().unwrap();
        assert_eq!(ctx.dialog_data.get("initialized"), Some(&json!(true)));
    }

    #[tokio::test]
    async fn update_in_start_hook_renders_only_once() {
        async fn initialize(
            _ctx: Context,
            manager: &dyn DialogControl,
        ) -> Result<Option<ButtonAction>, DialogError> {
            manager
                .update(DataMap::from([("initialized".into(), json!(true))]), None)
                .await?;
            Ok(None)
        }
        let renders = Arc::new(AtomicUsize::new(0));
        let registry =
            registry_with([
                dialog([counting_window("ready", "Ready", renders.clone())]).on_start(initialize)
            ]);
        let mut client = DialogTestClient::new(registry);
        client.start("ready").await.unwrap();

        assert_eq!(renders.load(Ordering::SeqCst), 1);
        let ctx = client.current_context().unwrap();
        assert_eq!(ctx.dialog_data.get("initialized"), Some(&json!(true)));
    }

    #[tokio::test]
    async fn start_hook_can_finish_dialog_without_rendering_closed_context() {
        async fn finish(
            _ctx: Context,
            manager: &dyn DialogControl,
        ) -> Result<Option<ButtonAction>, DialogError> {
            manager.done(Some(json!("immediate"))).await?;
            Ok(None)
        }
        let renders = Arc::new(AtomicUsize::new(0));
        let registry =
            registry_with([
                dialog([counting_window("ready", "Ready", renders.clone())]).on_start(finish)
            ]);
        let mut client = DialogTestClient::new(registry);
        client.start("ready").await.unwrap();

        assert!(!client.has_context());
        assert_eq!(client.text(), None);
        assert_eq!(renders.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn close_hook_sees_child_and_parent_receives_empty_results() {
        async fn close(
            ctx: Context,
            result: Option<Value>,
            manager: &dyn DialogControl,
        ) -> Result<(), DialogError> {
            assert_eq!(ctx.id, manager.current_context().await?.id);
            assert!(result.is_none());
            manager.set_dialog_value("closed", json!(true)).await
        }
        async fn result(
            ctx: ResultContext,
            manager: &dyn DialogControl,
        ) -> Result<Option<ButtonAction>, DialogError> {
            assert_eq!(manager.current_context().await?.state, "parent");
            manager
                .set_dialog_value("result", ctx.result().clone())
                .await?;
            manager
                .set_dialog_value("child_start", ctx.start_data().clone())
                .await?;
            Ok(None)
        }
        let bot = test_bot();
        let registry = registry_with([
            dialog([window("parent", [text("Parent")])]).on_process_result_with_manager(result),
            dialog([window("child", [text("Child")])]).on_close(close),
        ]);
        let manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        prime_last_message(&manager, 204).await;
        manager
            .start(&bot, "parent", Value::default(), StartMode::Normal)
            .await
            .unwrap();
        manager
            .start(&bot, "child", json!("launch"), StartMode::Normal)
            .await
            .unwrap();

        let closed = manager.done(&bot, None).await.unwrap().unwrap();

        assert_eq!(closed.dialog_data.get("closed"), Some(&json!(true)));
        let parent = manager.current_context().await.unwrap();
        assert_eq!(parent.dialog_data.get("result"), Some(&Value::default()));
        assert_eq!(
            parent.dialog_data.get("child_start"),
            Some(&json!("launch"))
        );
    }

    #[tokio::test]
    async fn failing_close_hook_keeps_child_open() {
        async fn reject(
            _ctx: Context,
            _result: Option<Value>,
            _manager: &dyn DialogControl,
        ) -> Result<(), DialogError> {
            Err(DialogError::InvalidState("cannot_close".to_owned()))
        }
        let registry =
            registry_with([child_dialog(Button::done("close", "Close")).on_close(reject)]);
        let mut client = DialogTestClient::new(registry);
        client.start("child").await.unwrap();
        let id = client.current_context().unwrap().id.clone();

        assert!(matches!(
            client.click("close").await,
            Err(DialogError::InvalidState(_)),
        ));
        assert_eq!(client.current_context().unwrap().id, id);
        assert!(client.has_button("close"));
    }

    #[tokio::test]
    async fn managed_result_hook_refreshes_window_context_after_state_changes() {
        async fn result(
            ctx: ResultContext,
            manager: &dyn DialogControl,
        ) -> Result<Option<ButtonAction>, DialogError> {
            manager
                .set_dialog_value("selection", ctx.result().clone())
                .await?;
            manager.switch_to("accepted").await?;
            Ok(None)
        }
        async fn window_result(ctx: ResultContext) -> Option<ButtonAction> {
            assert_eq!(ctx.context.state, "accepted");
            assert_eq!(ctx.dialog_data().get("selection"), Some(&json!("Alice")));
            Some(ButtonAction::set_dialog_value("window_processed", true))
        }
        let registry = registry_with([
            dialog([
                window("parent", [text("Parent")]),
                window("accepted", [text("Accepted")]).on_process_result(window_result),
            ])
            .on_process_result_with_manager(result),
            child_dialog(Button::done_with_result("close", "Close", json!("Alice"))),
        ]);
        let mut client = DialogTestClient::new(registry);
        client.start("parent").await.unwrap();
        client.start("child").await.unwrap();
        client.click("close").await.unwrap();

        assert_eq!(client.text(), Some("Accepted"));
        let parent = client.current_context().unwrap();
        assert_eq!(parent.state, "accepted");
        assert_eq!(
            parent.dialog_data.get("window_processed"),
            Some(&json!(true))
        );
    }

    #[tokio::test]
    async fn result_hook_can_close_parent_without_processing_its_window() {
        async fn result(
            _ctx: ResultContext,
            manager: &dyn DialogControl,
        ) -> Result<Option<ButtonAction>, DialogError> {
            manager.done(None).await?;
            Ok(None)
        }
        async fn unexpected(_ctx: ResultContext) -> Option<ButtonAction> {
            panic!("closed parent window must not process the child result")
        }
        let registry = registry_with([
            dialog([window("parent", [text("Parent")]).on_process_result(unexpected)])
                .on_process_result_with_manager(result),
            child_dialog(Button::done("close", "Close")),
        ]);
        let mut client = DialogTestClient::new(registry);
        client.start("parent").await.unwrap();
        client.start("child").await.unwrap();
        client.click("close").await.unwrap();

        assert!(!client.has_context());
    }

    #[tokio::test]
    async fn done_cleans_up_last_dialog_message_when_stack_becomes_empty() {
        let bot = test_bot();
        let only_renders = Arc::new(AtomicUsize::new(0));
        let registry = registry_with([dialog([counting_window(
            "only",
            "Only",
            only_renders.clone(),
        )])]);
        let mut manager = manager_for_event(test_fsm(bot.id), registry, message_event("/start"));
        manager.set_show_mode(ShowMode::Auto);
        prime_last_message(&manager, 90).await;

        let _ = manager
            .start(&bot, "only", Value::default(), StartMode::Normal)
            .await
            .expect("start only");
        assert_eq!(only_renders.load(Ordering::SeqCst), 1);

        let closed = manager.done(&bot, None).await.expect("done");
        assert!(closed.is_some());
        assert_eq!(only_renders.load(Ordering::SeqCst), 1);
        assert!(matches!(
            manager.current_context().await,
            Err(DialogError::NoContext)
        ));

        let storage = manager.load_storage().await.expect("load storage");
        let stack = storage.current_stack().expect("stack");
        assert!(storage.contexts.is_empty());
        assert!(stack.last_message_id.is_none());
        assert!(stack.last_text.is_none());
        assert!(stack.last_reply_markup.is_none());
        assert!(stack.last_reply_markup_type.is_none());
    }

    #[tokio::test]
    async fn calc_show_mode_uses_delete_and_send_after_reply_keyboard() {
        let event = message_event("hello");
        let mut manager = DialogManager::new(
            test_fsm(test_bot().id),
            DialogRegistry::new(),
            runtime_context(&event),
            event,
        );
        manager.set_show_mode(ShowMode::Auto);
        let mut stack = Stack::new();
        stack.last_reply_markup_type = Some(ReplyMarkupType::ReplyKeyboardMarkup);

        assert_eq!(
            manager.calc_show_mode(&stack, manager.event_context()),
            ShowMode::DeleteAndSend
        );
    }

    #[tokio::test]
    async fn calc_show_mode_sends_for_new_private_media_group() {
        let event = message_event_with_media_group("photo 1", "album-2");
        let mut manager = DialogManager::new(
            test_fsm(test_bot().id),
            DialogRegistry::new(),
            runtime_context(&event),
            event,
        );
        manager.set_show_mode(ShowMode::Auto);
        let mut stack = Stack::new();
        stack.last_income_media_group_id = Some("album-1".into());

        assert_eq!(
            manager.calc_show_mode(&stack, manager.event_context()),
            ShowMode::Send
        );
    }

    #[tokio::test]
    async fn calc_show_mode_edits_when_private_media_group_matches_previous() {
        let event = message_event_with_media_group("photo 2", "album-2");
        let mut manager = DialogManager::new(
            test_fsm(test_bot().id),
            DialogRegistry::new(),
            runtime_context(&event),
            event,
        );
        manager.set_show_mode(ShowMode::Auto);
        let mut stack = Stack::new();
        stack.last_income_media_group_id = Some("album-2".into());

        assert_eq!(
            manager.calc_show_mode(&stack, manager.event_context()),
            ShowMode::Edit
        );
    }

    #[tokio::test]
    async fn get_last_message_restores_inline_keyboard_type_from_stored_snapshot() {
        let event = message_event("/start");
        let manager = manager_for_event(
            test_fsm(test_bot().id),
            DialogRegistry::new(),
            event.clone(),
        );
        let event_ctx = manager.event_context().clone();
        let mut stack = Stack::new();
        stack.last_message_id = Some(42);
        stack.last_text = Some("summary".into());
        stack.last_reply_markup_type = Some(ReplyMarkupType::InlineKeyboardMarkup);
        stack.last_reply_markup = Some(telers::serialization::json!({
            "inline_keyboard": [[{"text": "Close", "callback_data": "td:intent:done"}]]
        }));

        let old = manager
            .get_last_message(&stack, &event_ctx)
            .expect("old message");

        assert_eq!(
            old.reply_markup_type,
            Some(ReplyMarkupType::InlineKeyboardMarkup)
        );
    }

    // ---- Access control tests ----

    fn group_message_event(text: &str, user_id: i64) -> ChatEvent {
        let message: Message =
            MessageText::new(1, 1, telers::types::ChatGroup::new(TEST_CHAT_ID), text)
                .from(User::new(user_id, false, "tester"))
                .into();
        ChatEvent::Message(message)
    }

    fn group_runtime_context(event: &ChatEvent, _user_id: i64) -> RuntimeContext {
        let mut context = RuntimeContext::default();
        context.insert(
            EVENT_CONTEXT_KEY,
            EventContext::new(Bot::<Reqwest>::default(), event.clone()),
        );
        context
    }

    fn group_manager(
        fsm: FSMContext<MemoryStorage>,
        registry: DialogRegistry,
        user_id: i64,
    ) -> DialogManager<MemoryStorage> {
        let event = group_message_event("/start", user_id);
        let mut manager =
            DialogManager::new(fsm, registry, group_runtime_context(&event, user_id), event);
        manager.set_show_mode(ShowMode::NoUpdate);
        manager
    }

    #[tokio::test]
    async fn access_check_allows_when_no_settings() {
        let event = message_event("/start");
        let manager = manager_for_event(test_fsm(test_bot().id), DialogRegistry::new(), event);
        let event_ctx = manager.event_context();
        assert!(manager.check_access(&Stack::new(), None, event_ctx).is_ok());
    }

    #[tokio::test]
    async fn access_check_allows_in_private_chat_regardless_of_user_ids() {
        let event = message_event("/start");
        let manager = manager_for_event(test_fsm(test_bot().id), DialogRegistry::new(), event);
        let event_ctx = manager.event_context();
        let settings = AccessSettings {
            user_ids: vec![999], // not the test user
            custom: None,
        };
        let mut ctx = Context::new("", "state", Value::default());
        ctx.access_settings = Some(settings);
        assert!(manager
            .check_access(&Stack::new(), Some(&ctx), event_ctx)
            .is_ok());
    }

    #[tokio::test]
    async fn access_check_denies_in_group_chat_when_user_not_in_list() {
        let bot = test_bot();
        let manager = group_manager(test_fsm(bot.id), DialogRegistry::new(), TEST_USER_ID);
        let event_ctx = manager.event_context();
        let settings = AccessSettings {
            user_ids: vec![999],
            custom: None,
        };
        let mut ctx = Context::new("", "state", Value::default());
        ctx.access_settings = Some(settings);
        let err = manager
            .check_access(&Stack::new(), Some(&ctx), event_ctx)
            .expect_err("should deny");
        assert!(matches!(err, DialogError::AccessDenied { user_id } if user_id == TEST_USER_ID));
    }

    #[tokio::test]
    async fn access_check_allows_in_group_chat_when_user_in_list() {
        let bot = test_bot();
        let manager = group_manager(test_fsm(bot.id), DialogRegistry::new(), TEST_USER_ID);
        let event_ctx = manager.event_context();
        let settings = AccessSettings {
            user_ids: vec![TEST_USER_ID],
            custom: None,
        };
        let mut ctx = Context::new("", "state", Value::default());
        ctx.access_settings = Some(settings);
        assert!(manager
            .check_access(&Stack::new(), Some(&ctx), event_ctx)
            .is_ok());
    }

    #[tokio::test]
    async fn access_check_allows_in_group_chat_when_user_ids_empty() {
        let bot = test_bot();
        let manager = group_manager(test_fsm(bot.id), DialogRegistry::new(), TEST_USER_ID);
        let event_ctx = manager.event_context();
        let settings = AccessSettings {
            user_ids: vec![],
            custom: None,
        };
        let mut ctx = Context::new("", "state", Value::default());
        ctx.access_settings = Some(settings);
        assert!(manager
            .check_access(&Stack::new(), Some(&ctx), event_ctx)
            .is_ok());
    }

    #[tokio::test]
    async fn custom_access_validator_can_override_default_behavior() {
        let event = message_event("/start");
        let registry = DialogRegistry::new().with_access_validator(DenyAllValidator);
        let manager = manager_for_event(test_fsm(test_bot().id), registry, event);
        let event_ctx = manager.event_context();

        let err = manager
            .check_access(&Stack::new(), None, event_ctx)
            .expect_err("custom validator must deny access");

        assert!(matches!(err, DialogError::AccessDenied { user_id } if user_id == TEST_USER_ID));
    }

    #[tokio::test]
    async fn access_denied_blocks_handle_message_in_group() {
        let bot = test_bot();
        let fsm = test_fsm(bot.id);
        let registry = registry_with([dialog([window("ask", [text("Ask")])])]);

        // Start dialog as allowed user in private chat
        let private_manager =
            manager_for_event(fsm.clone(), registry.clone(), message_event("/start"));
        prime_last_message(&private_manager, 100).await;
        let ctx = private_manager
            .start(&bot, "ask", Value::default(), StartMode::Normal)
            .await
            .expect("start ask");

        // Set access settings restricting to another user
        let mut storage = private_manager.load_storage().await.expect("load");
        let dialog_ctx = storage.contexts.get_mut(&ctx.id).expect("context");
        dialog_ctx.access_settings = Some(AccessSettings {
            user_ids: vec![999],
            custom: None,
        });
        private_manager.save_storage(storage).await.expect("save");

        // Now try from a group chat with TEST_USER_ID (not in allowed list)
        let group_event = group_message_event("hello", TEST_USER_ID);
        let group_msg: Message =
            MessageText::new(2, 1, telers::types::ChatGroup::new(TEST_CHAT_ID), "hello")
                .from(User::new(TEST_USER_ID, false, "tester"))
                .into();
        let group_mgr = DialogManager::new(
            fsm,
            registry,
            group_runtime_context(&group_event, TEST_USER_ID),
            group_event,
        );

        assert!(matches!(
            group_mgr.reset_stack(&bot).await,
            Err(DialogError::AccessDenied { .. })
        ));
        assert!(private_manager.has_context().await.unwrap());
        assert!(matches!(
            group_mgr
                .update(&bot, [("denied", json!(true))], Some(ShowMode::NoUpdate))
                .await,
            Err(DialogError::AccessDenied { .. })
        ));
        assert!(!private_manager
            .dialog_data()
            .await
            .unwrap()
            .contains_key("denied"));
        let err = group_mgr
            .handle_message(&bot, group_msg)
            .await
            .expect_err("access denied");
        assert!(matches!(
            err,
            DialogError::AccessDenied { user_id } if user_id == TEST_USER_ID
        ));
    }
}
