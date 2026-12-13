use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use telers::{client::Session, fsm::Storage, Bot};

use super::DialogManager;
use crate::{
    entities::{ChatEvent, Context, Data, DataMap, ShowMode, StartMode},
    DialogError,
};

/// Storage-independent manager access for async dialog hooks.
///
/// Navigation and updates use the same manager and bot as the current event.
/// This borrowed interface cannot outlive event processing.
#[async_trait]
pub trait DialogControl: Send + Sync {
    fn event(&self) -> &ChatEvent;
    fn runtime_context(&self) -> &telers::Context;

    /// # Errors
    /// Returns storage errors.
    async fn has_context(&self) -> Result<bool, DialogError>;

    /// # Errors
    /// Returns storage errors or [`DialogError::NoContext`].
    async fn current_context(&self) -> Result<Context, DialogError>;

    /// # Errors
    /// Returns storage errors or [`DialogError::NoContext`].
    async fn set_dialog_data(&self, data: DataMap) -> Result<(), DialogError>;

    /// # Errors
    /// Returns storage errors or [`DialogError::NoContext`].
    async fn set_widget_data(&self, data: DataMap) -> Result<(), DialogError>;

    /// # Errors
    /// Returns storage errors or [`DialogError::NoContext`].
    async fn extend_dialog_data(&self, data: DataMap) -> Result<(), DialogError>;

    /// # Errors
    /// Returns storage errors or [`DialogError::NoContext`].
    async fn extend_widget_data(&self, data: DataMap) -> Result<(), DialogError>;

    /// # Errors
    /// Returns storage errors or [`DialogError::NoContext`].
    async fn set_dialog_value(&self, key: &str, value: Data) -> Result<(), DialogError> {
        self.extend_dialog_data([(key.to_owned(), value)].into_iter().collect())
            .await
    }

    /// # Errors
    /// Returns storage errors or [`DialogError::NoContext`].
    async fn set_widget_value(&self, key: &str, value: Data) -> Result<(), DialogError> {
        self.extend_widget_data([(key.to_owned(), value)].into_iter().collect())
            .await
    }

    /// # Errors
    /// Returns storage, state-transition, or missing-context errors.
    async fn switch_to(&self, state: &str) -> Result<(), DialogError>;

    /// # Errors
    /// Returns storage, state-transition, or missing-context errors.
    async fn next(&self) -> Result<(), DialogError>;

    /// # Errors
    /// Returns storage, state-transition, or missing-context errors.
    async fn back(&self) -> Result<(), DialogError>;

    /// # Errors
    /// Returns storage, lifecycle-hook, access, or rendering errors.
    async fn start(&self, state: &str, data: Data, mode: StartMode)
        -> Result<Context, DialogError>;

    /// # Errors
    /// Returns storage, lifecycle-hook, or rendering errors.
    async fn done(&self, result: Option<Data>) -> Result<Option<Context>, DialogError>;

    /// Discard the selected stack without invoking result handlers.
    async fn reset_stack(&self) -> Result<(), DialogError>;

    /// Merge data and refresh the current window.
    ///
    /// # Errors
    /// Returns storage, access, or rendering errors.
    async fn update(
        &self,
        data: DataMap,
        show_mode: Option<ShowMode>,
    ) -> Result<Option<i64>, DialogError> {
        self.extend_dialog_data(data).await?;
        self.show(show_mode).await
    }

    /// # Errors
    /// Returns storage, access, or rendering errors.
    async fn show(&self, show_mode: Option<ShowMode>) -> Result<Option<i64>, DialogError>;
}

pub(super) struct DialogRuntime<'a, S: Storage, Client: Session> {
    manager: &'a DialogManager<S>,
    bot: &'a Bot<Client>,
    shown: AtomicBool,
}

impl<'a, S: Storage, Client: Session> DialogRuntime<'a, S, Client> {
    pub(super) fn new(manager: &'a DialogManager<S>, bot: &'a Bot<Client>) -> Self {
        Self {
            manager,
            bot,
            shown: AtomicBool::new(false),
        }
    }

    pub(super) fn reset_shown(&self) {
        self.shown.store(false, Ordering::Relaxed);
    }

    #[inline]
    pub(super) fn was_shown(&self) -> bool {
        self.shown.load(Ordering::Relaxed)
    }
}

#[async_trait]
impl<S: Storage + Send + Sync, Client: Session> DialogControl for DialogRuntime<'_, S, Client> {
    fn event(&self) -> &ChatEvent {
        self.manager.event()
    }

    fn runtime_context(&self) -> &telers::Context {
        &self.manager.context
    }

    async fn has_context(&self) -> Result<bool, DialogError> {
        self.manager.has_context().await
    }

    async fn current_context(&self) -> Result<Context, DialogError> {
        self.manager.current_context().await
    }

    async fn set_dialog_data(&self, data: DataMap) -> Result<(), DialogError> {
        self.manager.set_dialog_data(data).await
    }

    async fn set_widget_data(&self, data: DataMap) -> Result<(), DialogError> {
        self.manager.set_widget_data(data).await
    }

    async fn extend_dialog_data(&self, data: DataMap) -> Result<(), DialogError> {
        self.manager.extend_dialog_data(data).await
    }

    async fn extend_widget_data(&self, data: DataMap) -> Result<(), DialogError> {
        self.manager.extend_widget_data(data).await
    }

    async fn switch_to(&self, state: &str) -> Result<(), DialogError> {
        self.manager.switch_to(state).await
    }

    async fn next(&self) -> Result<(), DialogError> {
        self.manager.next().await
    }

    async fn back(&self) -> Result<(), DialogError> {
        self.manager.back().await
    }

    async fn start(
        &self,
        state: &str,
        data: Data,
        mode: StartMode,
    ) -> Result<Context, DialogError> {
        let context = self.manager.start(self.bot, state, data, mode).await?;
        self.shown.store(true, Ordering::Relaxed);
        Ok(context)
    }

    async fn reset_stack(&self) -> Result<(), DialogError> {
        self.manager.reset_stack(self.bot).await?;
        self.shown.store(true, Ordering::Relaxed);
        Ok(())
    }

    async fn done(&self, result: Option<Data>) -> Result<Option<Context>, DialogError> {
        let context = self.manager.done_inner(self.bot, None, result).await?;
        self.shown.store(true, Ordering::Relaxed);
        Ok(context)
    }

    async fn update(
        &self,
        data: DataMap,
        show_mode: Option<ShowMode>,
    ) -> Result<Option<i64>, DialogError> {
        let storage = self.manager.load_storage().await?;
        let message_id = self
            .manager
            .refresh(self.bot, storage, data, show_mode)
            .await?;
        self.shown.store(true, Ordering::Relaxed);
        Ok(message_id)
    }

    async fn show(&self, show_mode: Option<ShowMode>) -> Result<Option<i64>, DialogError> {
        let message_id = self.manager.show(self.bot, show_mode).await?;
        self.shown.store(true, Ordering::Relaxed);
        Ok(message_id)
    }
}
