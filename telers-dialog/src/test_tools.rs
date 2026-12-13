//! Exercise text dialogs in a private chat without connecting to Telegram.
//!
//! ```rust
//! use telers_dialog::{
//!     dialog,
//!     test_tools::DialogTestClient,
//!     widgets::{keyboard, text, Button, InlineKeyboard},
//!     window, DialogRegistry,
//! };
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), telers_dialog::DialogError> {
//! let buttons = InlineKeyboard::builder()
//!     .row([Button::done("close", "Close")])
//!     .build();
//! let menu = dialog([window("menu", [text("Welcome"), keyboard(buttons)])]);
//! let mut client = DialogTestClient::new(DialogRegistry::new().register(menu)?);
//!
//! client.start("menu").await?;
//! assert_eq!(client.text(), Some("Welcome"));
//! client.click("close").await?;
//! assert!(!client.has_context());
//! # Ok(())
//! # }
//! ```

mod session;

use crate::{
    entities::{
        ChatEvent, Context, EventContext, CHAT_EVENT_KEY, EVENT_BOT_KEY, EVENT_CONTEXT_KEY,
    },
    widgets::parse_callback_data,
    Data, DialogError, DialogManager, DialogRegistry, StartMode,
};
use session::TestSession;
use telers::{
    fsm::{Context as FSMContext, MemoryStorage, StorageKey},
    types::{CallbackQuery, ChatPrivate, Message, MessageText, User},
    Bot,
};

const CHAT_ID: i64 = 10;

/// An isolated conversation with one user, backed by in-memory FSM storage.
pub struct DialogTestClient {
    registry: DialogRegistry,
    fsm: FSMContext<MemoryStorage>,
    bot: Bot<TestSession>,
    session: TestSession,
    context: Option<Context>,
    message: Option<MessageText>,
}

fn user() -> User {
    User::new(CHAT_ID, false, "tester")
}

impl DialogTestClient {
    #[must_use]
    pub fn new(registry: DialogRegistry) -> Self {
        let session = TestSession::default();
        let bot = Bot::with_client("1:test", session.clone());
        let key = StorageKey::new(bot.id, CHAT_ID, CHAT_ID, None, None);
        Self {
            registry,
            fsm: FSMContext::new(MemoryStorage::new(), key),
            bot,
            session,
            context: None,
            message: None,
        }
    }

    fn manager(&self, event: ChatEvent) -> DialogManager<MemoryStorage> {
        let mut context = telers::Context::default();
        context.insert(EVENT_BOT_KEY, self.bot.clone());
        context.insert(CHAT_EVENT_KEY, event.clone());
        context.insert(
            EVENT_CONTEXT_KEY,
            EventContext::new(self.bot.clone(), event.clone()),
        );
        DialogManager::new(self.fsm.clone(), self.registry.clone(), context, event)
    }

    fn incoming(&self, text: &str) -> Message {
        MessageText::new(self.session.next_id(), 1, ChatPrivate::new(CHAT_ID), text)
            .from(user())
            .into()
    }

    async fn finish<T>(
        &mut self,
        manager: &DialogManager<MemoryStorage>,
        result: Result<T, DialogError>,
    ) -> Result<T, DialogError> {
        self.message = self.session.message();
        self.context = match manager.current_context().await {
            Ok(ctx) => Some(ctx),
            Err(DialogError::NoContext) => None,
            Err(err) => return Err(err),
        };
        result
    }

    /// Start a dialog as if the user sent `/start`.
    pub async fn start(&mut self, state: impl Into<String>) -> Result<(), DialogError> {
        let manager = self.manager(ChatEvent::Message(self.incoming("/start")));
        let result = manager
            .start(&self.bot, state, Data::default(), StartMode::Normal)
            .await;
        self.finish(&manager, result).await.map(|_| ())
    }

    /// Send text and return whether the window handled it.
    pub async fn message(&mut self, text: &str) -> Result<bool, DialogError> {
        let message = self.incoming(text);
        let manager = self.manager(ChatEvent::Message(message.clone()));
        let result = manager.handle_message(&self.bot, message).await;
        self.finish(&manager, result).await
    }

    fn buttons<'a>(
        &'a self,
        id: &'a str,
        payload: Option<&'a str>,
    ) -> impl Iterator<Item = &'a str> {
        self.message
            .as_ref()
            .and_then(|msg| msg.reply_markup.as_ref())
            .into_iter()
            .flat_map(|markup| markup.inline_keyboard.iter())
            .flat_map(|row| row.iter())
            .filter_map(|button| button.callback_data.as_deref())
            .filter(move |data| {
                self.context
                    .as_ref()
                    .and_then(|ctx| parse_callback_data(ctx, data))
                    .is_some_and(|parsed| {
                        parsed.target_id == id
                            && payload.is_none_or(|value| parsed.payload == Some(value))
                    })
            })
    }

    /// Click a unique inline button by widget id.
    pub async fn click(&mut self, id: &str) -> Result<(), DialogError> {
        self.press(id, None).await
    }

    /// Select a button when multiple choices share a widget id.
    pub async fn click_with_payload(&mut self, id: &str, payload: &str) -> Result<(), DialogError> {
        self.press(id, Some(payload)).await
    }

    async fn press(&mut self, id: &str, payload: Option<&str>) -> Result<(), DialogError> {
        let data = {
            let mut buttons = self.buttons(id, payload);
            let data = buttons.next().ok_or_else(|| {
                DialogError::Custom(format!("No matching button for `{id}`").into())
            })?;
            if buttons.next().is_some() {
                return Err(DialogError::Custom(
                    format!("Multiple buttons for `{id}`, specify a payload").into(),
                ));
            }
            data.to_owned()
        };
        let message: Message = self.message.clone().ok_or(DialogError::NoContext)?.into();
        let callback = CallbackQuery::new(self.session.next_id().to_string(), user(), "test")
            .message(message)
            .data(data);
        let manager = self.manager(ChatEvent::CallbackQuery(callback.clone()));
        let result = manager.handle_callback_query(&self.bot, callback).await;
        if !self.finish(&manager, result).await? {
            return Err(DialogError::Custom(
                format!("Unhandled button `{id}`").into(),
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn text(&self) -> Option<&str> {
        self.message.as_ref().map(|message| message.text.as_ref())
    }

    #[must_use]
    pub fn has_button(&self, id: &str) -> bool {
        self.buttons(id, None).next().is_some()
    }

    #[must_use]
    pub fn state(&self) -> Option<&str> {
        self.context.as_ref().map(|ctx| ctx.state.as_str())
    }

    #[must_use]
    pub fn current_context(&self) -> Option<&Context> {
        self.context.as_ref()
    }

    #[must_use]
    pub fn has_context(&self) -> bool {
        self.context.is_some()
    }
}
