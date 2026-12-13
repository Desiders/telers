//! Build menus and multi-step forms for [`telers`](https://github.com/Desiders/telers).
//!
//! A [dialog](fn@dialog) groups [windows](fn@window). Each window has a state
//! name and [widgets] for content or input. Register the dialog once, then
//! open a window by name from a handler.
//!
//! # Open a menu with /start
//!
//! Enable `memory-storage` on `telers` for this example. The conversation
//! lives in FSM storage, so in-memory menus reset on restart.
//!
//! ```rust
//! use telers::{
//!     errors::HandlerError, filters::CommandStart, fsm::MemoryStorage, middlewares::outer,
//!     prelude::*,
//! };
//! use telers_dialog::{
//!     dialog,
//!     widgets::{keyboard, text, Button, InlineKeyboard},
//!     window, Data, DialogManager, DialogObserverExt, DialogRegistry, StartMode,
//! };
//!
//! async fn open(bot: Bot, manager: DialogManager<MemoryStorage>) -> HandlerResult<()> {
//!     manager
//!         .start(&bot, "menu", Data::default(), StartMode::ResetStack)
//!         .await
//!         .map_err(HandlerError::new)?;
//!     Ok(())
//! }
//!
//! fn dispatcher(bot: Bot) -> Dispatcher {
//!     let buttons = InlineKeyboard::builder()
//!         .row([Button::done("close", "Close")])
//!         .build();
//!     let menu = dialog([window("menu", [text("Welcome!"), keyboard(buttons)])]);
//!     let registry = DialogRegistry::new().register(menu).unwrap();
//!
//!     let router = Router::new("main")
//!         .on_update_middleware(outer::FSMContext::new(MemoryStorage::new()))
//!         .on_message(|o| {
//!             o.register(Handler::new(open).filter(CommandStart::default()))
//!                 .setup_dialogs::<MemoryStorage>()
//!         })
//!         .on_callback_query(DialogObserverExt::setup_dialogs::<MemoryStorage>);
//!
//!     Dispatcher::builder()
//!         .allowed_updates(router.resolve_used_update_types())
//!         .main_router(router.configure_default())
//!         .extension(registry)
//!         .bot(bot)
//!         .build()
//! }
//! # let _ = dispatcher(Bot::default());
//! ```
//!
//! Start polling with `dispatcher(bot).run_polling().await`.
//! Register commands before [`setup_dialogs`](DialogObserverExt::setup_dialogs)
//! so they take priority over dialog input. Use the same storage type in the
//! FSM middleware, the observers and [`DialogManager`].
//!
//! # Navigation
//!
//! - [`start`](DialogManager::start) opens a dialog. [`StartMode::ResetStack`]
//!   clears the current stack, so `/start` returns to the menu.
//! - Within a dialog, use [`next`](DialogManager::next) and [`back`](DialogManager::back)
//!   in window order, or [`switch_to`](DialogManager::switch_to) by name.
//!   When calling these methods directly, call [`show`](DialogManager::show)
//!   to display the new window.
//! - [`done`](DialogManager::done) closes the current dialog.
//!   [`done_with_result`](DialogManager::done_with_result) also passes a
//!   [result](ResultContext) to its parent.
//!
//! See the [dialog gallery](https://github.com/Desiders/telers/tree/dev-1.x/examples/dialogs_mega)
//! for menus, calendars, input fields and media.

mod dialog;
pub mod entities;
mod errors;
mod future;
mod manager;
mod message_manager;
mod registry;
mod setup;
#[cfg(any(test, feature = "test-tools"))]
pub mod test_tools;
pub mod widgets;
mod window;

pub use async_trait::async_trait;
pub use dialog::{dialog, Dialog, IntoDialog};
pub use entities::{
    AccessSettings, Data, DefaultAccessValidator, LaunchMode, ResultContext, ShowMode,
    StackAccessValidator, StartMode, DEFAULT_STACK_ID,
};
pub use errors::DialogError;
pub use manager::{BackgroundManager, BackgroundManagerFactory, DialogControl, DialogManager};
pub use message_manager::MessageManager;
pub use registry::DialogRegistry;
pub use setup::{DialogContextMiddleware, DialogManagerMiddleware, DialogObserverExt};
pub use widgets::media::{InMemoryMediaIdStorage, MediaIdStorage};
pub use window::{window, IntoWindow, Window};
