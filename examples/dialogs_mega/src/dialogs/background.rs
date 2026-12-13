//! A background job updates a separate stack while the menu stays open.

use std::time::Duration;

use telers::{
    client::Reqwest,
    errors::HandlerError,
    event::telegram::HandlerResult,
    fsm::{MemoryEventIsolation, MemoryStorage},
    serialization::{json, Value},
    types::{Message, MessageText},
    Bot, Extension,
};
use telers_dialog::{
    entities::Context,
    widgets::{
        format_text, input, keyboard, text, Button, ButtonAction, InlineKeyboard, MessageInput,
        MessageInputContext,
    },
    window, AccessSettings, BackgroundManagerFactory, Dialog, DialogControl, DialogError,
    DialogManager, LaunchMode, StartMode,
};

use crate::common::main_menu_button;

pub const STATE: &str = "background_help";
pub const PROGRESS: &str = "background_progress";

async fn initialize(
    _context: Context,
    manager: &dyn DialogControl,
) -> Result<Option<ButtonAction>, DialogError> {
    manager
        .set_dialog_value("job", json!("Background work"))
        .await?;
    manager.set_dialog_value("progress", json!(0)).await?;
    Ok(None)
}

async fn rename(_ctx: MessageInputContext, message: MessageText) -> ButtonAction {
    ButtonAction::set_dialog_value("job", message.text.to_string())
}

pub fn dialog() -> impl Dialog {
    telers_dialog::dialog([
        window(
            STATE,
            [
                text(
                    "Send /background to start a job in a separate message. You can keep using \
                     the menu while it runs.",
                ),
                keyboard(InlineKeyboard::builder().row([main_menu_button()]).build()),
            ],
        ),
        window(
            PROGRESS,
            [
                format_text("{job}: {progress}%\nReply to this message to rename the job."),
                input(MessageInput::new(rename)),
                keyboard(
                    InlineKeyboard::builder()
                        .row([Button::action(
                            "close",
                            "Stop and close",
                            ButtonAction::reset_stack(),
                        )])
                        .build(),
                ),
            ],
        ),
    ])
    .with_launch_mode(LaunchMode::SingleTop)
    .on_start(initialize)
}

type Factory = BackgroundManagerFactory<MemoryStorage, Reqwest, MemoryEventIsolation>;

pub async fn run(
    bot: Bot,
    manager: DialogManager<MemoryStorage>,
    message: Message,
    Extension(factory): Extension<Factory>,
) -> HandlerResult<()> {
    let Some(user) = message.from() else {
        return Ok(());
    };
    let context = manager
        .for_stack("jobs")
        .start_with_access_settings(
            &bot,
            PROGRESS,
            Value::default(),
            StartMode::Normal,
            Some(AccessSettings {
                user_ids: [user.id].into_iter().collect(),
                custom: None,
            }),
        )
        .await
        .map_err(HandlerError::new)?;
    let background = factory
        .background(user.clone(), message.chat().clone())
        .maybe_thread_id(message.message_thread_id())
        .maybe_business_connection_id(message.business_connection_id())
        .stack_id(context.stack_id)
        .intent_id(context.id)
        .build();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            match background
                .fg(async |manager, bot| {
                    let ctx = manager.current_context().await?;
                    let progress = ctx.dialog_value_as::<u32>("progress").unwrap_or_default() + 25;
                    manager
                        .update(bot, [("progress", json!(progress))], None)
                        .await?;
                    Ok(progress)
                })
                .await
            {
                Ok(progress) if progress < 100 => {}
                Ok(_) | Err(DialogError::NoContext) => break,
                Err(error) => {
                    tracing::error!(%error, "Background dialog update failed");
                    break;
                }
            }
        }
    });
    Ok(())
}
