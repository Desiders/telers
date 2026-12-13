<div align="center">

# `telers-dialog`

[![telers](https://img.shields.io/crates/v/telers?style=flat-square)](https://crates.io/crates/telers)
<a href="https://core.telegram.org/bots/api" target="_blank" rel="noopener noreferrer"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/dynamic/json.svg?url=https://raw.githubusercontent.com/Desiders/telers/refs/heads/dev-1.x/telers-codegen/schemas/api.json&query=$.version&variant=outline&size=xs&logo=ri:FaTelegramPlane&logoColor=24A1DE&label=Telegram&mode=dark"><img alt="Telegram Bot API" src="https://shieldcn.dev/badge/dynamic/json.svg?url=https://raw.githubusercontent.com/Desiders/telers/refs/heads/dev-1.x/telers-codegen/schemas/api.json&query=$.version&variant=outline&size=xs&mode=light&theme=zinc&logo=ri:FaTelegramPlane&logoColor=24A1DE&label=Telegram"></picture></a>

### Dialog framework for [telers](https://crates.io/crates/telers)

</div>

## Highlights
 - **Windows and dialogs**. A dialog is a set of windows, each window is a set of widgets, and the dialog owns the navigation between them.
 - **Widget library**. Text, inline and reply keyboards, input fields, link previews, media, calendars, pagers and stateful widgets are included.
 - **Stack navigation**. Dialogs are kept on a stack, so `start`, `switch_to`, `next`, `back` and `done` behave like in `aiogram-dialog`.
 - **FSM storage**. Dialog data lives in `telers::fsm::Context`. Persistence follows your chosen storage backend; memory storage keeps conversations while the process runs.
 - **Extractors**. `DialogManager` is a handler argument, exactly like `FSMContext` in `telers`.
 - **Middleware integration**. One call, `setup_dialogs::<S>()`, registers the middlewares and the event handler on an observer.

## Getting started

`telers-dialog` is not on crates.io yet, so point Cargo at the repository for now:

```toml
[dependencies]
telers-dialog = { git = "https://github.com/Desiders/telers", branch = "dev-1.x" }
```

`telers-dialog` follows `telers` for serialization, so the backend features have to match the ones you enabled on `telers`. The default is serde, and the deser variant looks like this:

```toml
telers-dialog = { git = "https://github.com/Desiders/telers", branch = "dev-1.x", default-features = false, features = ["deser"] }
```

Once the crate gets published, replace the `git` part with `version = "0.1"`.

To enable logging, you may also want to add `tracing` and `tracing-subscriber`.

The optional `template` feature adds `TemplateText`, which renders messages with [MiniJinja](https://github.com/mitsuhiko/minijinja) templates.

Create a bot with [@BotFather](https://t.me/BotFather) to get a token, then put it in the `BOT_TOKEN` environment variable.

Build the registry once during startup, and put it into the dispatcher extensions. Register the `telers` FSM middleware yourself, since the storage is yours to choose:

```rust,ignore
use telers::{
    enums::UpdateType,
    errors::HandlerError,
    event::telegram::{Handler, HandlerResult},
    filters::CommandStart,
    fsm::{MemoryStorage, Strategy::UserInChat},
    middlewares::outer::FSMContext as FSMContextMiddleware,
    serialization::Value,
    Bot, Dispatcher, Router,
};
use telers_dialog::{DialogManager, DialogObserverExt, DialogRegistry, StartMode};

type Manager = DialogManager<MemoryStorage>;

/// `/start` resets the whole stack and shows the main menu.
async fn handle_start(bot: Bot, manager: Manager) -> HandlerResult<()> {
    manager
        .start(&bot, "main_menu".to_owned(), Value::default(), StartMode::ResetStack)
        .await
        .map_err(HandlerError::new)?;
    Ok(())
}

fn registry() -> DialogRegistry {
    DialogRegistry::new()
        .register(main_menu::dialog())
        .expect("all dialogs register without duplicate states")
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tracing_subscriber::fmt().init();

    let bot = Bot::from_env();
    let storage = MemoryStorage::new();
    let registry = registry();

    let router = Router::new("main")
        .on_update(|observer| {
            observer.register_outer_middleware(
                FSMContextMiddleware::new(storage).strategy(UserInChat),
            )
        })
        .on_message(|observer| {
            // Register your own handlers before `setup_dialogs`, so they win over dialog input.
            observer
                .register(Handler::new(handle_start).filter(CommandStart::default()))
                .setup_dialogs::<MemoryStorage>()
        })
        .on_callback_query(DialogObserverExt::setup_dialogs::<MemoryStorage>);

    let dispatcher = Dispatcher::builder()
        .main_router(router.configure_default())
        .bot(bot)
        .extension(registry)
        .allowed_updates([UpdateType::Message, UpdateType::CallbackQuery])
        .build();

    match dispatcher.run_polling().await {
        Ok(()) => tracing::info!("Bot stopped"),
        Err(err) => tracing::error!(error = %err, "Bot stopped"),
    }
}
```

A dialog is built from windows, and a window is built from widgets:

```rust,ignore
use telers::serialization::Value;
use telers_dialog::{
    dialog,
    widgets::{keyboard, text, Button, InlineKeyboard},
    window, Dialog, LaunchMode, StartMode,
};

/// A menu button that starts the feature dialog owning `state`.
fn link(id: &'static str, label: impl telers_dialog::widgets::Text, state: &'static str) -> Button {
    Button::start(id, label, state, Value::default(), StartMode::Normal)
}

pub fn dialog() -> impl Dialog {
    dialog([window(
        "main_menu",
        [
            text("Pick a feature below."),
            keyboard(
                InlineKeyboard::builder()
                    .row([link("m_text", "Text widgets", "text_widgets")])
                    .row([link("m_scroll", "Scrolling", "scrolls")])
                    .build(),
            ),
        ],
    )])
    // Root makes `/start` reset the current stack and return to a clean menu.
    .with_launch_mode(LaunchMode::Root)
}
```

`LaunchMode::Standard` allows dialogs to stack. `Root` resets the target stack. `Exclusive` also prevents opening another dialog on top. `SingleTop` replaces a repeated dialog with a fresh intent, so old callbacks and jobs expire. `StartMode::NewStack` opens a separate stack even for `Root` and `Exclusive` dialogs.

Each stack holds up to 100 dialogs. `manager.reset_stack(&bot).await?` or `ButtonAction::reset_stack()` clears the selected stack without calling close or result handlers. Use `done` to return a result to the parent.

## Widgets

| Task | Widgets |
| --- | --- |
| Display data | `text`, `FormatText`, `FnText`, `ListText`, `Progress`, `TemplateText` with the `template` feature |
| Combine or hide text | `MultiText`, `Case`, `Text::when`, `FirstText` |
| Build inline rows | `InlineKeyboard`, `Button`, `Group`, `KeyboardGroup`, `ListGroup` for repeated rows with independent item state |
| Control visibility and style | `WhenCondition`, `ButtonStyle`, `ButtonAppearance` |
| Collect selections | `Select`, `Checkbox`, `Counter`, `Radio`, `Multiselect`, `Toggle`, `TimeSelect`, `Calendar` |
| Page through content | `ScrollingGroup`, `ScrollingText`, `NumberedPager`, standalone page buttons, `StubScroll`, `sync_scroll` |
| Handle input | `MessageInput`, `TextInput` with a custom parser, `MultiInput` with async filters, `ForceReply` |
| Request a reply | `ReplyKeyboard`, `ReplyButton`, `ReplyKeyboardRemove`, `RequestContact`, `RequestLocation`, `RequestPoll` |
| Send media and previews | `StaticMedia`, `DynamicMedia`, `MediaScroll`, `LinkPreview` |

Use `.shared()` to keep a configured keyboard in a button handler. Return the action from `counter.set_value(&click, 0.0).await` to apply its bounds and change hook. See [counter reset](../examples/dialogs_mega/src/dialogs/counter.rs) and [updating an item on another page](../examples/dialogs_mega/src/dialogs/list_groups.rs).

## Runtime hooks and data

Dialog `.on_start`, `.on_close`, and `.on_process_result_with_manager` handlers receive a borrowed `DialogControl`, so hooks can read or update the active context without depending on a storage or client type. Action-returning result hooks support declarative transitions.

Use `manager.update(&bot, [("balance", json!(150))], None).await?` to merge fields into the active dialog and refresh its window. Pass `Some(ShowMode::NoUpdate)` to skip rendering. In hooks, [call `update` on `DialogControl`](../examples/dialogs_mega/src/dialogs/lifecycle.rs).

Dialog getters run before window getters. Pass an async function to [`.getter(...)`](../examples/dialogs_mega/src/dialogs/data_getters.rs) to compute fields for rendering and callbacks without saving them to the FSM. `FormatText` supports nested paths such as `{profile[name]}` and `{items[0].title}`, plus escaped braces.

`EventContext` exposes `bot_id`. To access the bot with its original session type, use `ctx.runtime_data::<Bot<Client>>(EVENT_BOT_KEY)` in a widget.

## Background updates

In a handler, `manager.background(&bot, isolation).await?` pins a job to the current dialog. Pass a clone of the isolation used by FSM middleware. Run the job in a separate task so the handler can release the lock.

For webhooks and scheduled jobs, create a [`BackgroundManagerFactory`](../examples/dialogs_mega/src/main.rs) with the bot, registry and a clone of the configured FSM middleware. Enable isolation on that middleware. Use trusted user and chat data for the target.

```rust
let factory = BackgroundManagerFactory::new(bot.clone(), registry.clone(), fsm.clone());
let job = factory.background(user, chat).stack_id("orders").intent_id(order.intent_id).build();
job.switch_to("paid", None).await?;
```

Omit `stack_id` for the default stack. Omit `intent_id` to target the current top dialog or start a new one. [Pinned jobs](../examples/dialogs_mega/src/dialogs/background.rs) return `DialogError::NoContext` if their dialog closes, restarts or is covered. Jobs also reject a mismatched chat, topic or business connection.

Use [`job.fg(...)`](../examples/dialogs_mega/src/dialogs/background.rs) to read and update dialog or widget data under one FSM lock. Clones of the supplied manager expire when the callback ends. Keep delays outside the callback and call `show` or `update` when you want to refresh the window.

A reply to the bot’s current dialog message goes to its stack in the same chat, topic and business connection. Dialog inputs ignore replies to older bot messages. Other messages and reply keyboards use the default stack. Inline callbacks target the stack that owns the active intent.

## Testing dialogs

Enable `test-tools` on your `telers-dialog` dev-dependency. [`DialogTestClient`](../examples/dialogs_mega/src/main.rs) runs a private text conversation in memory. Use `message("Alice")` for text input, `click("confirm")` for an inline button or `click_with_payload("fruit_select", "apple")` for a specific choice. Run `cargo test -p dialogs_mega` without a bot token.

## Examples

[Dialogs mega][examples/dialogs_mega] demonstrates the widgets in a single bot. Send `/start` to open the menu or `/background` to run a progress job alongside it.

You may consider checking out [this directory][examples] for more examples.

## Community
### Telegram
- 🇺🇸 [@telers_en](https://t.me/telers_en)
- 🇷🇺 [@telers_ru](https://t.me/telers_ru)

## License
This project is licensed under either of the following licenses, at your option:
 - [Apache License, Version 2.0][licence_apache]
 - [MIT License][licence_mit]

[examples]: https://github.com/Desiders/telers/tree/dev-1.x/examples
[examples/dialogs_mega]: https://github.com/Desiders/telers/tree/dev-1.x/examples/dialogs_mega
[licence_mit]: https://github.com/Desiders/telers/blob/dev-1.x/LICENSE-MIT
[licence_apache]: https://github.com/Desiders/telers/blob/dev-1.x/LICENSE-APACHE
