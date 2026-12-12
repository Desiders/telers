use telers::{
    errors::HandlerError,
    event::telegram::HandlerResult,
    fsm::{MemoryEventIsolation, MemoryStorage},
    serialization::json,
    Bot, Extension,
};
use telers_dialog::{
    entities::{Context, DataMap},
    widgets::{format_text, keyboard, text, Button, ButtonAction, InlineKeyboard},
    window, AccessSettings, Dialog, DialogControl, DialogError, DialogManager, LaunchMode,
    StartMode,
};

use crate::common::main_menu_button;

pub const STATE: &str = "background_help";
pub const PROGRESS: &str = "background_progress";

async fn initialize(
    _context: Context,
    manager: &dyn DialogControl,
) -> Result<Option<ButtonAction>, DialogError> {
    manager.set_dialog_value("progress", json!(0)).await?;
    Ok(None)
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
                format_text("Background work: {progress}%\nClose this message to stop updates."),
                keyboard(
                    InlineKeyboard::builder()
                        .row([Button::done("close", "Close")])
                        .build(),
                ),
            ],
        ),
    ])
    .with_launch_mode(LaunchMode::SingleTop)
    .on_start(initialize)
}

pub async fn run(
    bot: Bot,
    manager: DialogManager<MemoryStorage>,
    Extension(isolation): Extension<MemoryEventIsolation>,
) -> HandlerResult<()> {
    let manager = manager.for_stack("jobs");
    let user_id = match manager.event() {
        telers_dialog::entities::ChatEvent::Message(message) => message.from().map(|user| user.id),
        _ => None,
    };
    manager
        .start_with_access_settings(
            &bot,
            PROGRESS,
            json!({}),
            StartMode::Normal,
            Some(AccessSettings {
                user_ids: user_id.into_iter().collect(),
                custom: None,
            }),
        )
        .await
        .map_err(HandlerError::new)?;
    let background = manager
        .background(&bot, isolation)
        .await
        .map_err(HandlerError::new)?;
    tokio::spawn(async move {
        for progress in [25, 50, 75, 100] {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            match background
                .update(DataMap::from([("progress".into(), json!(progress))]), None)
                .await
            {
                Ok(_) => {}
                Err(telers_dialog::DialogError::NoContext) => break,
                Err(error) => {
                    tracing::error!(%error, "Background dialog update failed");
                    break;
                }
            }
        }
    });
    Ok(())
}
