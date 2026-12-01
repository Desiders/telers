<div align="center">

# `telers`

[![docs.rs](https://img.shields.io/docsrs/telers?style=flat-square)](https://docs.rs/telers)
[![crates.io](https://shieldcn.dev/crates/telers.svg?variant=branded&size=xs)](https://crates.io/crates/telers)
<a href="https://core.telegram.org/bots/api" target="_blank" rel="noopener noreferrer"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/dynamic/json.svg?url=https://raw.githubusercontent.com/Desiders/telers/refs/heads/dev-1.x/telers-codegen/schemas/api.json&query=$.version&variant=outline&size=xs&logo=ri:FaTelegramPlane&logoColor=24A1DE&label=Telegram&mode=dark"><img alt="Telegram Bot API" src="https://shieldcn.dev/badge/dynamic/json.svg?url=https://raw.githubusercontent.com/Desiders/telers/refs/heads/dev-1.x/telers-codegen/schemas/api.json&query=$.version&variant=outline&size=xs&mode=light&theme=zinc&logo=ri:FaTelegramPlane&logoColor=24A1DE&label=Telegram"></picture></a>

### An asynchronous framework for Telegram Bot API written in Rust

</div>

</p>

<b>Telers make it easy to create Telegram bots</b> in Rust.

Before you start, make sure that you have a basic understanding of the [Telegram Bot API](https://core.telegram.org/bots/api), because types and methods in the library have the same fields and types as in the documentation.

More information about this crate can be found in the [crate documentation][docs].

## Highlights
 - **Asynchronous**. Built on top of [Tokio](https://tokio.rs/), a powerful asynchronous runtime.
 - **Easy to use**. Provides a simple and intuitive API for creating bots.
 - **Based on** [aiogram](https://github.com/aiogram/aiogram/). Inspired by the framework written in Python and tries to provide a similar functionality.
 - **Routers**, **Middlewares**, **Filters** and **Handlers**. Provides a powerful system of routers, middlewares, filters and handlers to make your code more readable and maintainable, and simplify the creation of bots.
 - **Extractors**. Have similar system of extractors as in [axum](https://docs.rs/axum/latest/axum/extract/) and [actix](https://actix.rs/docs/extractors/).
 - **Smart filters**. Typed paths into an incoming update with attached checks.

## Getting started

```shell
cargo add telers
```

`telers` is published as a pre-release, so `cargo add` is the reliable way to pick up the current version. Written by hand, the requirement has to carry the pre-release tag:

```toml
[dependencies]
telers = "1.0.0-beta.11"
tokio = { version = "1", features = ["macros", "rt"] }
```

Requires Rust 1.88 or newer.

To enable logging, you may also want to add `tracing` and `tracing-subscriber`.

Create a bot with [@BotFather](https://t.me/BotFather) to get a token, then put it in the `BOT_TOKEN` environment variable and run the following echo bot:

```rust,no_run
use telers::prelude::*;

async fn echo_handler(bot: Bot, message: Message) -> HandlerResult<()> {
    bot.send(message.copy_to(message.chat().id()))
        .await?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tracing_subscriber::fmt().init();

    let bot = Bot::from_env();

    let router =
        Router::new("main").on_message(|observer| observer.register(Handler::new(echo_handler)));

    let dispatcher = Dispatcher::builder()
        .main_router(router.configure_default())
        .bot(bot)
        .allowed_update(UpdateType::Message)
        .build();

    match dispatcher.run_polling().await {
        Ok(()) => tracing::info!("Bot stopped"),
        Err(err) => tracing::error!(error = %err, "Bot stopped"),
    }
}
```

For more, check out the [crate documentation][docs] and the [examples below][examples].

## Application data

Use extensions to pass configuration, database pools and other dependencies to handlers. Register a value with `.extension(...)`, then extract it by type with `Extension<T>`:

```rust
use telers::prelude::*;

#[derive(Clone)]
struct Config {
    welcome_text: &'static str,
}

async fn welcome(
    bot: Bot,
    message: Message,
    Extension(config): Extension<Config>,
) -> HandlerResult<()> {
    bot.send(message.answer(config.welcome_text)).await?;
    Ok(())
}

fn dispatcher(bot: Bot) -> Dispatcher {
    let router =
        Router::new("main").on_message(|observer| observer.register(Handler::new(welcome)));

    Dispatcher::builder()
        .main_router(router.configure_default())
        .bot(bot)
        .extension(Config {
            welcome_text: "Hello!",
        })
        .build()
}
```

Values must implement `Clone + Send + Sync + 'static`. Middlewares can add data for an update with `request.extensions.insert(value)`. See [the extensions example][examples/extensions] for middleware and filter usage.

## Message and callback shortcuts

The prelude imports helper traits that fill method fields from messages and callback queries. The shortcuts return the existing method builders, so optional fields can be chained as usual:

```rust
use telers::prelude::*;

async fn on_message(bot: Bot, message: Message) -> HandlerResult<()> {
    bot.send(message.answer("Hello!")).await?;
    bot.send(message.reply("This is a reply.").disable_notification(true))
        .await?;
    Ok(())
}

async fn on_callback_query(bot: Bot, query: CallbackQuery) -> HandlerResult<()> {
    bot.send(query.answer().text("Done")).await?;
    Ok(())
}
```

## Examples
 - [Echo bot][examples/echo_bot]. This example shows how to create an echo bot.
 - [Extensions][examples/extensions]. Pass application dependencies and request data to handlers by type.
 - [Context][examples/context]. Pass named values through the routing chain.
 - [Extractor][examples/extractor]. This example shows how to use extractor to extract data.
 - [Text formatting][examples/text_formatting]. This example shows how to format text.
 - [Text rendering][examples/text_rendering]. This example shows how to render a message's text and entities back to HTML or MarkdownV2.
 - [Smart filter][examples/smart_filter]. This example show how to use smart filter.
 - [Text case filters][examples/text_case_filters]. This example shows how to create text case filters.
 - [Stats updates middleware][examples/stats_incoming_updates_middleware]. This example shows how to create a middleware that count incoming updates.
 - [Throttling][examples/throttling]. This example shows how to limit how often a single user may trigger a handler.
 - [Input file][examples/input_file]. This example shows how to send files by the bot.
 - [Download file][examples/download_file]. This example shows how to download files sent to the bot.
 - [Ephemeral messages][examples/ephemeral_messages]. This example shows how to send, edit and delete ephemeral messages.
 - [Random sticker][examples/random_sticker]. This example shows how to reply with a random sticker from a sticker set.
 - [Serialize][examples/serialize]. This example shows how to serialize an update back into JSON.
 - [Skip updates][examples/skip_updates]. This example shows how to drop the updates that piled up before the bot started.
 - [Callback data][examples/callback_data]. This example shows how to pack structured data into inline keyboard buttons and unpack it in handlers.
 - [Widgets][examples/widgets]. This example shows how to send an HTML widget in a message.
 - [Commands][examples/commands]. This example shows how to declare commands with the `Command` derive, publish them to BotFather and parse their arguments.
 - [Finite state machine][examples/fsm]. This example shows how to use a finite state machine (conversation).
 - [Dialogs][examples/dialogs_mega]. This example shows how to build a multi-step dialog with `telers-dialog`.
 - [Business connection][examples/business_connection]. This example shows how to handle `business_connection` and `business_message` updates.
 - [Guest messages][examples/guest_messages]. This example shows how to receive guest messages and reply to guest queries.
 - [FSM and business connection][examples/fsm_and_business_connection]. This example shows how to keep a separate state machine per business connection.
 - [Error handling][examples/error_handling]. This example shows how to handle errors of handlers, filters and middlewares in one place.
 - [Router tree][examples/router_tree]. This example shows how to create a router tree.
 - [Bot http client][examples/bot_http_client]. This example shows how to set a custom bot HTTP client.
 - [Axum and echo bot][examples/axum_and_echo_bot]. This example shows how to create an echo bot and run it concurrently with polling `axum` server.
 - [Axum webhook][examples/axum_webhook]. This example shows how to setup webhooks for a bot using `axum` server.
 - [Managed bot][examples/managed_bot]. This example shows how to create a managed bot that echoes messages and handles managed bot creation events by spawning separate dispatchers with a shared shutdown signal.

You may consider checking out [this directory][examples] for more examples.

## Projects using telers

Found a project that uses `telers`? Open a pull request and add it here.

- [Juzo | Chat Manager](https://github.com/JuzoCode/juzo-cm)
- [ztx-calendar](https://codeberg.org/zxcdiana/ztx-calendar.git)
- [RedTokyo Bot](https://github.com/gausvanya/redtokyo_bot)

## Community
### Telegram
- 🇺🇸 [@telers_en](https://t.me/telers_en)
- 🇷🇺 [@telers_ru](https://t.me/telers_ru)

## License
This project is licensed under either of the following licenses, at your option:
 - [Apache License, Version 2.0][licence_apache]
 - [MIT License][licence_mit]

[examples]: https://github.com/Desiders/telers/tree/dev-1.x/examples
[examples/axum_and_echo_bot]: https://github.com/Desiders/telers/tree/dev-1.x/examples/axum_and_echo_bot
[examples/axum_webhook]: https://github.com/Desiders/telers/tree/dev-1.x/examples/axum_webhook
[examples/bot_http_client]: https://github.com/Desiders/telers/tree/dev-1.x/examples/bot_http_client
[examples/router_tree]: https://github.com/Desiders/telers/tree/dev-1.x/examples/router_tree
[examples/fsm]: https://github.com/Desiders/telers/tree/dev-1.x/examples/fsm
[examples/error_handling]: https://github.com/Desiders/telers/tree/dev-1.x/examples/error_handling
[examples/input_file]: https://github.com/Desiders/telers/tree/dev-1.x/examples/input_file
[examples/download_file]: https://github.com/Desiders/telers/tree/dev-1.x/examples/download_file
[examples/callback_data]: https://github.com/Desiders/telers/tree/dev-1.x/examples/callback_data
[examples/widgets]: https://github.com/Desiders/telers/tree/dev-1.x/examples/widgets
[examples/stats_incoming_updates_middleware]: https://github.com/Desiders/telers/tree/dev-1.x/examples/stats_incoming_updates_middleware
[examples/smart_filter]: https://github.com/Desiders/telers/tree/dev-1.x/examples/smart_filter
[examples/text_case_filters]: https://github.com/Desiders/telers/tree/dev-1.x/examples/text_case_filters
[examples/text_formatting]: https://github.com/Desiders/telers/tree/dev-1.x/examples/text_formatting
[examples/text_rendering]: https://github.com/Desiders/telers/tree/dev-1.x/examples/text_rendering
[examples/echo_bot]: https://github.com/Desiders/telers/tree/dev-1.x/examples/echo_bot
[examples/extractor]: https://github.com/Desiders/telers/tree/dev-1.x/examples/extractor
[examples/context]: https://github.com/Desiders/telers/tree/dev-1.x/examples/context
[examples/extensions]: https://github.com/Desiders/telers/tree/dev-1.x/examples/extensions
[examples/managed_bot]: https://github.com/Desiders/telers/tree/dev-1.x/examples/managed_bot
[examples/business_connection]: https://github.com/Desiders/telers/tree/dev-1.x/examples/business_connection
[examples/guest_messages]: https://github.com/Desiders/telers/tree/dev-1.x/examples/guest_messages
[examples/commands]: https://github.com/Desiders/telers/tree/dev-1.x/examples/commands
[examples/dialogs_mega]: https://github.com/Desiders/telers/tree/dev-1.x/examples/dialogs_mega
[examples/ephemeral_messages]: https://github.com/Desiders/telers/tree/dev-1.x/examples/ephemeral_messages
[examples/fsm_and_business_connection]: https://github.com/Desiders/telers/tree/dev-1.x/examples/fsm_and_business_connection
[examples/random_sticker]: https://github.com/Desiders/telers/tree/dev-1.x/examples/random_sticker
[examples/serialize]: https://github.com/Desiders/telers/tree/dev-1.x/examples/serialize
[examples/skip_updates]: https://github.com/Desiders/telers/tree/dev-1.x/examples/skip_updates
[examples/throttling]: https://github.com/Desiders/telers/tree/dev-1.x/examples/throttling
[licence_apache]: https://github.com/Desiders/telers/blob/dev-1.x/telers/LICENSE-APACHE
[licence_mit]: https://github.com/Desiders/telers/blob/dev-1.x/telers/LICENSE-MIT
[docs]: https://docs.rs/telers
