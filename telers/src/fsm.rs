//! Remember where a conversation left off between updates.
//!
//! A **state** identifies the next step. **Data** holds answers from earlier
//! steps. Use [`filters::State`](crate::filters::State) to select a handler
//! and [`FSMContext<S>`](Context) to change the state or read an answer.
//!
//! # Ask a question
//!
//! Enable `memory-storage` for this example. The [outer middleware](crate::middlewares::outer::FSMContext)
//! loads the conversation before filters run. Use the same storage type in
//! the middleware and handler arguments.
//!
//! ```rust
//! # #[cfg(feature = "memory-storage")]
//! # {
//! use telers::{
//!     enums::MessageType,
//!     filters,
//!     fsm::{MemoryEventIsolation, MemoryStorage},
//!     middlewares::outer,
//!     prelude::*,
//!     types::MessageText,
//!     FSMContext, State,
//! };
//!
//! type Form = FSMContext<MemoryStorage>;
//!
//! #[derive(Clone, State)]
//! enum Step {
//!     Name,
//! }
//!
//! async fn ask(bot: Bot, message: Message, form: Form) -> HandlerResult<()> {
//!     bot.send(message.answer("What's your name?")).await?;
//!     form.set_state(Step::Name).await?;
//!     Ok(())
//! }
//!
//! async fn greet(bot: Bot, message: MessageText, form: Form) -> HandlerResult<()> {
//!     bot.send(message.answer(format!("Hi, {}!", message.text)))
//!         .await?;
//!     form.finish().await?;
//!     Ok(())
//! }
//!
//! let fsm = outer::FSMContext::new(MemoryStorage::new()).isolation(MemoryEventIsolation::new());
//! let router: Router = Router::new("form")
//!     .on_update_middleware(fsm)
//!     .on_message(|o| {
//!         o.register(Handler::new(ask).filter(filters::CommandStart::default()))
//!             .register(
//!                 Handler::new(greet)
//!                     .filter(filters::State::one(Step::Name))
//!                     .filter(filters::MessageType::one(MessageType::Text)),
//!             )
//!     });
//! # assert!(router.resolve_used_update_types().contains("message"));
//! # }
//! ```
//!
//! Here `/start` always asks the question. Add [`State::none()`](crate::filters::State::none)
//! to the first handler to start only when no state is active.
//! The middleware needs a user. For updates without a sender, accept
//! `Option<Form>` if the handler can work without a conversation.
//!
//! For longer forms, [save a value](Context::set_value) and [read it](Context::get_value)
//! at a later step. [`set_previous_state`](Context::set_previous_state) goes back
//! one step. [`finish`](Context::finish) clears both the state history and data.
//!
//! [Event isolation](crate::middlewares::outer::FSMContext::isolation) makes the next
//! update wait for the previous handler before reading the conversation's state.
//!
//! # Who shares a conversation?
//!
//! Set [`strategy`](crate::middlewares::outer::FSMContext::strategy) on the middleware.
//!
//! | Scope | Strategy |
//! | --- | --- |
//! | Each user in each chat (default) | [`UserInChat`](Strategy::UserInChat) |
//! | Everyone in a chat | [`Chat`](Strategy::Chat) |
//! | One user across all chats | [`GlobalUser`](Strategy::GlobalUser) |
//! | Each user in each topic | [`UserInThread`](Strategy::UserInThread) |
//! | Everyone in a topic | [`ChatThread`](Strategy::ChatThread) |
//!
//! For separate business connections, use the corresponding `AndConnection`
//! variant. See [storage options](storage) and the [multi-step form](https://github.com/Desiders/telers/tree/dev-1.x/examples/fsm).

pub mod context;
pub mod storage;
pub mod strategy;

pub use context::Context;
pub use storage::{DisabledEventIsolation, EventIsolation, Storage, StorageKey};
pub use strategy::Strategy;

#[cfg(feature = "redis-storage")]
pub use storage::{
    KeyBuilderImpl as RedisDefaultKeyBuilder, Redis as RedisStorage, RedisEventIsolation,
};

#[cfg(feature = "memory-storage")]
pub use storage::{Memory as MemoryStorage, MemoryEventIsolation};
