# telers-dialog progress

Updated 2026-12-13

## Runtime

- Register dialogs by state in a shared `DialogRegistry` dispatcher extension. Register commands before `setup_dialogs::<S>()`. It runs the context middleware before the manager middleware.
- The FSM holds the stacks, contexts, access rules and message snapshots. Serde is the default. Enable `deser` for native Deser and keep the backend in sync with `telers`. Older stacks without a stored destination or render options still load.
- Use `start`, `switch_to`, `next`, `back`, `done` and `done_with_result` for navigation. `Root` and `Exclusive` reset the target stack. `SingleTop` replaces a repeated dialog with a fresh intent, invalidating stale buttons and jobs.
- `DialogManager::update`, `DialogControl::update` and background updates share one FSM read and at most one write per call. Updates reject stale dialog callbacks. Lifecycle hooks update the selected stack even when a command replies to an older message. New fields persist even if delivery fails. The [color picker](../examples/dialogs_mega/src/dialogs/lifecycle.rs) updates its parent from the result hook.
- The manager limits each stack to 100 dialogs. `reset_stack` discards its contexts and cleans up the last message without running lifecycle hooks.
- Replies to the latest bot message select its stack by chat, message, thread and business connection within the current FSM key. Inputs ignore unmatched replies to this bot. Other messages use the default stack. Inline callbacks use `td:{intent_id}:{widget_id}[:payload]` and target the stack where that intent is on top. Reply keyboards apply to the entire chat and are limited to the default stack.
- `EventContext` now carries `bot_id` independently of the session type. Widgets can retrieve the typed bot with `runtime_data::<Bot<Client>>(EVENT_BOT_KEY)`.

## Comparison with aiogram-dialog

The reference is [aiogram-dialog at 0831da4](https://github.com/Tishka17/aiogram_dialog/tree/0831da4a90d543bcb7c64636f7a3d01e8f2588d8/src/aiogram_dialog). The table maps behavior to the public Rust API.

| Reference | Implemented in telers-dialog |
| --- | --- |
| `dialog.py`, `window.py` | Dialog and window builders accept async functions directly with `.getter(handler)`. Dialog getters run first. Rendering and callbacks use fresh derived data without persisting it. Start, close and child-result hooks can use a borrowed `DialogControl`. |
| `manager/manager.py`, `manager/bg_manager.py`, `context/storage.py` | `for_stack` selects a stack. `background` pins a job to the current intent. `background_for_stack` can start another dialog. Clones of the manager passed to `fg` expire when the callback ends. Each operation takes the FSM lock before checking access, the active intent and its destination. |
| `widgets/kbd/list_group.py`, `widgets/kbd/pager.py` | `ListGroup` repeats a nested keyboard with separate item state and pagination. Removed items, hidden pages and stale callbacks are ignored. `KeyboardGroup` combines rows. |
| `widgets/text`, `widgets/input` | `FormatText` supports nested fields and escaped braces. `Text::when` and `FirstText` handle conditional content. `MultiInput` tries filtered inputs in order. Apply `.filter(predicate)` to one input or the whole group. Filters and message handlers share `MessageInputContext`. `TextInput` supports custom parsers. |
| `widgets/kbd`, `widgets/style` | Selections, counters and time pickers support state-change hooks. `ButtonAppearance` combines dynamic styles and emoji. Calendar and pager callbacks respect current bounds. |
| `widgets/markup/reply_keyboard.py` | `ReplyKeyboard` builds native rows with plain text and request buttons. `MessageInput` receives Telegram messages. `ReplyKeyboardRemove` removes the keyboard explicitly. |
| `manager/message_manager.py`, `widgets/media` | Voice messages, stickers, video notes and dice use their own send methods. Message reuse accounts for chat, topic, business connection, parse mode and media options. Deleted or uneditable messages can be replaced. |

## Design choices and known gaps

- `BackgroundManager::fg` lends the dialog manager and bot to an async callback after checking the target under the FSM lock. The [progress job](../examples/dialogs_mega/src/dialogs/background.rs) reads and advances progress in one scope. Earlier writes survive callback errors.
- Share the FSM middleware's isolation instance with background jobs. All stacks for a storage key share one FSM value, so a lock per stack could lose concurrent writes. A bot-wide lock would also block unrelated conversations. Start the job in a separate task and return from the handler before awaiting updates.
- `BackgroundManagerFactory` targets a user and chat outside handlers. It uses the router's FSM strategy, destiny and isolation. The [job example](../examples/dialogs_mega/src/dialogs/background.rs) binds a named stack and intent to its topic and business connection. Use distributed isolation when multiple workers share the same storage.
- Shared keyboards expose typed actions for checkbox, radio, toggle, multiselect, counter, time, calendar, pagination and list items. Setters use the current click context and return actions for the handler to apply. Raw data writes do not fire widget hooks. Window result handlers return actions. Manager-aware result handlers belong to the dialog.
- Manager tests use `DialogTestClient` for navigation, text input and lifecycle hooks. The client follows the latest active message across stacks and restores the previous one on close. Enable `test-tools` to use the same client in downstream tests. [Example tests](../examples/dialogs_mega/src/main.rs) cover input and inline callbacks. Media and dispatcher middleware are outside this client.
- The Python HTML preview and diagram tools are outside the runtime.

## Examples

[dialogs_mega](../examples/dialogs_mega) has a root menu, text and optional MiniJinja templates, input and reply keyboards, selections, calendars, scrolling and standalone pagers, link previews and media. New screens demonstrate [data getters](../examples/dialogs_mega/src/dialogs/data_getters.rs), [lifecycle hooks](../examples/dialogs_mega/src/dialogs/lifecycle.rs), [repeated keyboards](../examples/dialogs_mega/src/dialogs/list_groups.rs) and [conditional widgets](../examples/dialogs_mega/src/dialogs/composition.rs). Send [`/background`](../examples/dialogs_mega/src/dialogs/background.rs) to run a progress job.

## Missing Examples

All feature groups above have a runnable example. Reply to the progress message to rename the job or stop it to reset the named stack. The counter and repeated keyboard demos show programmatic changes.

## Validation

- `cargo test -p telers-dialog --lib` passes 464 tests with default features. `cargo test -p telers-dialog --all-features` passes 472 unit tests and 19 rustdoc examples. With `--features template`, the test client example is disabled and 18 rustdoc examples run.
- The three `dialogs_mega` tests pass with default Serde and with `--no-default-features --features deser`.
- `cargo check -p telers-dialog --all-features` and the all-features rustdoc build pass. Clippy passes with warnings denied for both packages and all targets using `--no-deps`. The core `telers` crate emits an existing unreachable-call warning in `command.rs`.
- Telegram requests are checked with a mock session. Live bot polling was not exercised.
