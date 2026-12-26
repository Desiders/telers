<div align="center">

# `telers`

[![docs.rs](https://img.shields.io/docsrs/telers?style=flat-square)](https://docs.rs/telers)
[![crates.io](https://shieldcn.dev/crates/telers.svg?variant=branded&size=xs)](https://crates.io/crates/telers)
<a href="https://core.telegram.org/bots/api" target="_blank" rel="noopener noreferrer"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/dynamic/json.svg?url=https://raw.githubusercontent.com/Desiders/telers/refs/heads/dev-1.x/telers-codegen/schemas/api.json&query=$.version&variant=outline&size=xs&logo=ri:FaTelegramPlane&logoColor=24A1DE&label=Telegram&mode=dark"><img alt="Telegram Bot API" src="https://shieldcn.dev/badge/dynamic/json.svg?url=https://raw.githubusercontent.com/Desiders/telers/refs/heads/dev-1.x/telers-codegen/schemas/api.json&query=$.version&variant=outline&size=xs&mode=light&theme=zinc&logo=ri:FaTelegramPlane&logoColor=24A1DE&label=Telegram"></picture></a>

### An async framework for building Telegram bots in Rust

[API reference][docs] · [Examples][examples] · [Telegram Bot API](https://core.telegram.org/bots/api)

</div>

Use `Bot` to send notifications or build an interactive bot on [Tokio](https://tokio.rs/).
Inspired by [aiogram](https://github.com/aiogram/aiogram/), telers uses routers
and filters to decide which handler receives an update. Each handler declares
the data it needs through its arguments, from a message to a database pool.

## Getting started

Start with stable Rust. The `telers` crate requires Rust 1.88 or later.

```sh
cargo new hello_bot
cd hello_bot
cargo add telers
cargo add tokio --features macros,rt
```

Replace `src/main.rs` with the following code. The `CommandStart` filter sends
only `/start` commands to `greet`.

```rust
use telers::{filters::CommandStart, prelude::*};

async fn greet(bot: Bot, message: Message) -> HandlerResult<()> {
    bot.send(message.reply("Hello!")).await?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let bot = Bot::from_env();
    let router = Router::new("main").on_message(|observer| {
        observer.register(Handler::new(greet).filter(CommandStart::default()))
    });

    Dispatcher::from_router(bot, router)
        .run_polling()
        .await
        .expect("Polling failed");
}
```

Create a bot with [@BotFather](https://t.me/BotFather) and set the `BOT_TOKEN`
environment variable to its token. Start the bot with `cargo run`, then send
it `/start` in Telegram. It should reply with **Hello!**

## Message and callback shortcuts

The [prelude][api/prelude] brings these shortcuts into scope.
`message.reply("Hello!")` builds a reply to the incoming message.
Use `message.answer("Hello!")` to send a new message in the same chat or
`query.answer().text("Done")` to acknowledge a button click.
Send the resulting request with `bot.send(request).await?`.

## Outgoing requests

Use `Bot::on_request_middleware` to run code around each Bot API call. This example
skips polling and logs the method, bot ID and execution time through `tracing`.
Successful calls log at `DEBUG` and failures at `ERROR`.

```rust
use telers::{middlewares::request::Logging, Bot};

let bot = Bot::from_env().on_request_middleware(Logging::new().ignore_method("getUpdates"));
```

[Custom middleware][api/request-middleware] can inspect parsed responses and
Telegram errors with either the default client or your own session.

## Application data

Register shared configuration or a database pool with `.extension(value)` on the dispatcher builder.
A handler can then take `Extension<T>` to [read it by type][api/extensions].
Use [context][api/context] for named values that middleware passes to a handler.

## Examples

From the repository root, set `BOT_TOKEN` and run `cargo run -p echo_bot`.
See each example's README for its setup instructions.

| Task | API reference | Examples |
| --- | --- | --- |
| Route messages | [Router][api/router] · [Filters][api/filters] | [Echo bot][examples/echo_bot] · [Nested routers][examples/router_tree] · [Smart filters][examples/smart_filter] · [Custom filters][examples/text_case_filters] |
| Parse commands and button clicks | [Commands][api/command] · [Callback data][api/callback_data] | [Typed arguments][examples/commands] · [Inline buttons][examples/callback_data] |
| Pass data to handlers | [Extractors][api/extractor] | [Handler arguments][examples/extractor] · [Shared configuration][examples/extensions] · [Named values][examples/context] |
| Build forms and menus | [Conversation state][api/fsm] | [Multi-step form][examples/fsm] · [`telers-dialog` widgets][examples/dialogs_mega] |
| Format and send messages | [Text formatting][api/text] · [Methods][api/methods] | [Compose text][examples/text_formatting] · [Recover formatting][examples/text_rendering] · [HTML widgets][examples/widgets] · [Ephemeral messages][examples/ephemeral_messages] |
| Work with files | [Client][api/client] | [Upload][examples/input_file] · [Download][examples/download_file] · [Receive albums][examples/media_group] · [Random sticker][examples/random_sticker] |
| Inspect updates and handle errors | [Middleware][api/middlewares] · [Errors][api/errors] | [Count updates][examples/stats_incoming_updates_middleware] · [Updates as JSON][examples/serialize] · [Rate limits][examples/throttling] · [Error handling][examples/error_handling] |
| Handle business and guest messages | [Types][api/types] | [Business accounts][examples/business_connection] · [State per connection][examples/fsm_and_business_connection] · [Guest messages][examples/guest_messages] |
| Receive updates | [Dispatcher][api/dispatcher] · [Webhooks][api/webhooks] | [Skip pending updates][examples/skip_updates] · [Polling alongside Axum][examples/axum_and_echo_bot] · [Axum webhook][examples/axum_webhook] |
| Configure bots | [Bot][api/bot] | [Managed bots][examples/managed_bot] · [Custom HTTP client skeleton][examples/bot_http_client] |

## Cargo features

The quick start uses the defaults, `serde` and `default-tls`. To keep conversation
state in memory, run `cargo add telers --features memory-storage`.

| To use | Enable |
| --- | --- |
| Conversation state in memory or Redis | `memory-storage` or `redis-storage` |
| [Rate limits][examples/throttling] shared across bot replicas | `redis-storage` |
| Graceful shutdown on Ctrl+C while polling | `default-signal` |
| Webhooks with Axum | `webhooks-axum` |
| Telegram Mini App or login widget verification | `webapp-validation` |

`full` enables both storage backends and `default-signal`. Enable webhooks and verification separately.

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
Choose either the [Apache License, Version 2.0][licence_apache] or the [MIT License][licence_mit].

[api/prelude]: https://docs.rs/telers/latest/telers/prelude/
[api/bot]: https://docs.rs/telers/latest/telers/client/bot/struct.Bot.html
[api/router]: https://docs.rs/telers/latest/telers/router/
[api/filters]: https://docs.rs/telers/latest/telers/filters/
[api/command]: https://docs.rs/telers/latest/telers/command/
[api/callback_data]: https://docs.rs/telers/latest/telers/callback_data/
[api/extractor]: https://docs.rs/telers/latest/telers/extractor/
[api/extensions]: https://docs.rs/telers/latest/telers/extensions/
[api/context]: https://docs.rs/telers/latest/telers/context/
[api/fsm]: https://docs.rs/telers/latest/telers/fsm/
[api/text]: https://docs.rs/telers/latest/telers/utils/text/
[api/methods]: https://docs.rs/telers/latest/telers/methods/
[api/client]: https://docs.rs/telers/latest/telers/client/
[api/request-middleware]: https://docs.rs/telers/latest/telers/middlewares/request/
[api/middlewares]: https://docs.rs/telers/latest/telers/middlewares/
[api/errors]: https://docs.rs/telers/latest/telers/errors/
[api/types]: https://docs.rs/telers/latest/telers/types/
[api/dispatcher]: https://docs.rs/telers/latest/telers/dispatcher/
[api/webhooks]: https://docs.rs/telers/latest/telers/webhooks/
[examples]: https://github.com/Desiders/telers/tree/dev-1.x/examples
[examples/axum_and_echo_bot]: https://github.com/Desiders/telers/tree/dev-1.x/examples/axum_and_echo_bot
[examples/axum_webhook]: https://github.com/Desiders/telers/tree/dev-1.x/examples/axum_webhook
[examples/bot_http_client]: https://github.com/Desiders/telers/tree/dev-1.x/examples/bot_http_client
[examples/router_tree]: https://github.com/Desiders/telers/tree/dev-1.x/examples/router_tree
[examples/fsm]: https://github.com/Desiders/telers/tree/dev-1.x/examples/fsm
[examples/error_handling]: https://github.com/Desiders/telers/tree/dev-1.x/examples/error_handling
[examples/input_file]: https://github.com/Desiders/telers/tree/dev-1.x/examples/input_file
[examples/download_file]: https://github.com/Desiders/telers/tree/dev-1.x/examples/download_file
[examples/media_group]: https://github.com/Desiders/telers/tree/dev-1.x/examples/media_group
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
