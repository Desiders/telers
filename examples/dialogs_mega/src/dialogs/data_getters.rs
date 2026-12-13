//! Dialog and window getters compute fields for the current render.

use telers::serialization::json;
use telers_dialog::{
    entities::{DataMap, RenderContext},
    widgets::{format_text, keyboard, InlineKeyboard},
    window, Dialog, DialogError,
};

use crate::common::main_menu_button;

pub const STATE: &str = "data_getters";

async fn profile(ctx: RenderContext) -> Result<DataMap, DialogError> {
    let user = &ctx.event_context.user;
    Ok(DataMap::from([(
        "profile".into(),
        json!({"name": user.first_name.as_ref(), "id": user.id}),
    )]))
}

async fn greeting(ctx: RenderContext) -> Result<DataMap, DialogError> {
    let name = ctx.data["profile"]["name"].as_str().unwrap_or("visitor");
    Ok(DataMap::from([(
        "greeting".into(),
        json!(format!("Hello, {name}!")),
    )]))
}

pub fn dialog() -> impl Dialog {
    telers_dialog::dialog([window(
        STATE,
        [
            format_text(
                "Data getters\n\n{greeting}\nYour user ID is {profile[id]}.\n\nThe window builds \
                 this greeting from the profile supplied by the dialog.",
            ),
            keyboard(InlineKeyboard::builder().row([main_menu_button()]).build()),
        ],
    )
    .getter(greeting)])
    .getter(profile)
}
