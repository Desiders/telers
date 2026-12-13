//! Repeated keyboard rows with independent per-item state and item pagination.

use telers::serialization::{json, Value};
use telers_dialog::{
    entities::DataMap,
    widgets::{
        keyboard, text, Button, ButtonAction, Checkbox, ClickContext, FormatText, InlineKeyboard,
        Keyboard, KeyboardGroup, ListGroup, NumberedPager, Scroll,
    },
    window, Dialog,
};

use crate::common::{main_menu_button, optional_line, FRUITS};

pub const STATE: &str = "list_groups";

fn fruits(_data: &DataMap) -> impl Iterator<Item = Value> {
    FRUITS
        .iter()
        .map(|fruit| json!({"id": fruit.id, "name": fruit.name, "emoji": fruit.emoji}))
}

async fn pick_fruit(click: ClickContext) -> ButtonAction {
    ButtonAction::set_dialog_value("last_item", click.data["item"]["name"].clone())
}

pub fn dialog() -> impl Dialog {
    let favorite = Checkbox::builder("favorite")
        .checked_text(FormatText::new("✓ {item.emoji} {item.name}"))
        .unchecked_text(FormatText::new("□ {item.emoji} {item.name}"))
        .build()
        .shared();
    let rows = ListGroup::builder("fruit_rows")
        .items_getter(fruits)
        .id_getter(|item: &Value| item["id"].as_str().unwrap_or_default().to_owned())
        .page_size(2)
        .kbd(
            KeyboardGroup::builder()
                .items_per_row(2)
                .keyboard(favorite.clone())
                .keyboard(
                    InlineKeyboard::builder()
                        .row([Button::on_click("pick", "Pick", pick_fruit)])
                        .build(),
                )
                .build(),
        )
        .build()
        .shared();
    let show_apple = Button::on_click("apple", "Favorite apple and show page 1", {
        let rows = rows.clone();
        move |click| {
            let favorite = favorite.clone();
            let rows = rows.clone();
            async move {
                let select = rows
                    .item_action(&click, "apple", |item| async move {
                        favorite.set_checked(&item, true).await
                    })
                    .await;
                let first = rows.set_page(&click, 0).await;
                ButtonAction::chain(select.into_iter().chain(first))
            }
        }
    });
    telers_dialog::dialog([window(
        STATE,
        [
            text(
                "Repeated keyboard rows\n\nEach fruit keeps its own checkbox state. Change pages \
                 and return to see it persist.",
            ),
            optional_line("last_item", "Last picked: {last_item}"),
            keyboard(rows.clone()),
            keyboard(
                NumberedPager::builder(rows)
                    .page_renderer(|page, _data| (page + 1).to_string())
                    .current_page_renderer(|page, _data| format!("[{}]", page + 1))
                    .build(),
            ),
            keyboard(
                InlineKeyboard::builder()
                    .row([show_apple])
                    .row([main_menu_button()])
                    .build(),
            ),
        ],
    )])
}
