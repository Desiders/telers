//! A child dialog returns the chosen color to its parent.

use telers::serialization::{json, Value};
use telers_dialog::{
    entities::{Context, DataMap},
    widgets::{format_text, keyboard, text, Button, ButtonAction, InlineKeyboard},
    window, Dialog, DialogControl, DialogError, ResultContext, StartMode,
};

use crate::common::main_menu_button;

pub const STATE: &str = "lifecycle_parent";
const SUMMARY: &str = "lifecycle_summary";
const CHILD: &str = "lifecycle_color";

async fn initialize(
    _ctx: Context,
    manager: &dyn DialogControl,
) -> Result<Option<ButtonAction>, DialogError> {
    manager
        .set_dialog_value("selection", json!("No color selected"))
        .await?;
    Ok(None)
}

async fn receive_color(
    ctx: ResultContext,
    manager: &dyn DialogControl,
) -> Result<Option<ButtonAction>, DialogError> {
    let color = ctx.result().as_str().unwrap_or("Selection cancelled");
    manager.switch_to(SUMMARY).await?;
    manager
        .update(DataMap::from([("selection".into(), json!(color))]), None)
        .await?;
    Ok(None)
}

async fn close_color(
    ctx: Context,
    result: Option<Value>,
    _manager: &dyn DialogControl,
) -> Result<(), DialogError> {
    tracing::info!(state = %ctx.state, result = ?result, "Color picker closed");
    Ok(())
}

fn color_keyboard() -> InlineKeyboard {
    InlineKeyboard::builder()
        .row([Button::start(
            "choose",
            "Choose color",
            CHILD,
            Value::default(),
            StartMode::Normal,
        )])
        .row([main_menu_button()])
        .build()
}

pub fn dialog() -> impl Dialog {
    telers_dialog::dialog([
        window(
            STATE,
            [
                format_text("Color preference: {selection}"),
                keyboard(color_keyboard()),
            ],
        ),
        window(
            SUMMARY,
            [
                format_text("Your selection: {selection}"),
                keyboard(color_keyboard()),
            ],
        ),
    ])
    .on_start(initialize)
    .on_process_result_with_manager(receive_color)
}

pub fn child_dialog() -> impl Dialog {
    telers_dialog::dialog([window(
        CHILD,
        [
            text("Pick a color."),
            keyboard(
                InlineKeyboard::builder()
                    .row([
                        Button::done_with_result("blue", "Blue", "Blue"),
                        Button::done_with_result("green", "Green", "Green"),
                    ])
                    .row([Button::done("cancel", "Cancel")])
                    .build(),
            ),
        ],
    )])
    .on_close(close_color)
}
