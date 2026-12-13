mod common;
mod dialogs;

use telers::{
    enums::UpdateType,
    errors::HandlerError,
    event::telegram::{Handler, HandlerResult},
    filters::{Command, CommandStart},
    fsm::{MemoryEventIsolation, MemoryStorage, Strategy::UserInChat},
    middlewares::outer::FSMContext as FSMContextMiddleware,
    serialization::Value,
    Bot, Dispatcher, Router,
};
use telers_dialog::{DialogManager, DialogObserverExt, DialogRegistry, StartMode};
use tracing_subscriber::{fmt, layer::SubscriberExt as _, util::SubscriberInitExt as _, EnvFilter};

type Manager = DialogManager<MemoryStorage>;

/// `/start` resets the whole stack and shows the main menu.
async fn handle_start(bot: Bot, manager: Manager) -> HandlerResult<()> {
    let _ = manager
        .start(
            &bot,
            common::MAIN_MENU_STATE.to_owned(),
            Value::default(),
            StartMode::ResetStack,
        )
        .await
        .map_err(HandlerError::new)?;
    Ok(())
}

fn registry() -> DialogRegistry {
    DialogRegistry::new()
        .register(dialogs::main_menu::dialog())
        .and_then(|r| r.register(dialogs::background::dialog()))
        .and_then(|r| r.register(dialogs::text_widgets::dialog()))
        .and_then(|r| r.register(dialogs::template::dialog()))
        .and_then(|r| r.register(dialogs::scrolls::dialog()))
        .and_then(|r| r.register(dialogs::layouts::dialog()))
        .and_then(|r| r.register(dialogs::lifecycle::dialog()))
        .and_then(|r| r.register(dialogs::lifecycle::child_dialog()))
        .and_then(|r| r.register(dialogs::selects::dialog()))
        .and_then(|r| r.register(dialogs::multiwidget::dialog()))
        .and_then(|r| r.register(dialogs::counter::dialog()))
        .and_then(|r| r.register(dialogs::composition::dialog()))
        .and_then(|r| r.register(dialogs::data_getters::dialog()))
        .and_then(|r| r.register(dialogs::calendar::dialog()))
        .and_then(|r| r.register(dialogs::switch::dialog()))
        .and_then(|r| r.register(dialogs::reply_kbd::dialog()))
        .and_then(|r| r.register(dialogs::inputs::dialog()))
        .and_then(|r| r.register(dialogs::buttons::dialog()))
        .and_then(|r| r.register(dialogs::button_actions::dialog()))
        .and_then(|r| r.register(dialogs::link_preview::dialog()))
        .and_then(|r| r.register(dialogs::list_groups::dialog()))
        .and_then(|r| r.register(dialogs::media::dialog()))
        .expect("all mega dialogs register without duplicate states")
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tracing_subscriber::registry()
        .with(fmt::layer())
        .with(EnvFilter::new("info,telers_dialog=trace"))
        .init();

    let bot = Bot::from_env();
    let storage = MemoryStorage::new();
    let registry = registry();
    let isolation = MemoryEventIsolation::new();

    let router = Router::new("dialogs_mega")
        .on_update(|observer| {
            observer.register_outer_middleware(
                FSMContextMiddleware::new(storage)
                    .strategy(UserInChat)
                    .isolation(isolation.clone()),
            )
        })
        .on_message(|observer| {
            observer
                .register(Handler::new(handle_start).filter(CommandStart::default()))
                .register(
                    Handler::new(dialogs::background::run)
                        .filter(Command::builder().commands(["background"]).build()),
                )
                .setup_dialogs::<MemoryStorage>()
        })
        .on_callback_query(DialogObserverExt::setup_dialogs::<MemoryStorage>);

    let dispatcher = Dispatcher::builder()
        .main_router(router.configure_default())
        .bot(bot)
        .extension(registry)
        .extension(isolation)
        .allowed_updates([UpdateType::Message, UpdateType::CallbackQuery])
        .build();

    match dispatcher.run_polling().await {
        Ok(()) => tracing::info!("Bot stopped"),
        Err(err) => tracing::error!(error = %err, "Bot stopped"),
    }
}

#[test]
fn menu_and_background_dialogs_are_registered() {
    let registry = registry();
    assert!(registry.find_by_state(common::MAIN_MENU_STATE).is_some());
    assert!(registry.find_by_state(dialogs::background::STATE).is_some());
    assert!(registry
        .find_by_state(dialogs::background::PROGRESS)
        .is_some());
}

#[tokio::test]
async fn complete_input_dialog() -> Result<(), telers_dialog::DialogError> {
    use telers_dialog::test_tools::DialogTestClient;

    let mut client = DialogTestClient::new(registry());
    client.start(common::MAIN_MENU_STATE).await?;
    client.click("m_inputs").await?;
    assert_eq!(client.state(), Some(dialogs::inputs::STATE));

    client.message("25").await?;
    client.message("Alice").await?;
    assert!(client.text().unwrap().contains("Age: 25\nNickname: Alice"));
    assert!(client.has_button("main_menu"));

    client.click("main_menu").await?;
    assert_eq!(client.state(), Some(common::MAIN_MENU_STATE));
    Ok(())
}

#[tokio::test]
async fn choose_fruit() -> Result<(), telers_dialog::DialogError> {
    use telers_dialog::test_tools::DialogTestClient;

    let mut client = DialogTestClient::new(registry());
    client.start(dialogs::selects::STATE).await?;
    client.click("s_select").await?;
    assert!(client.click("s_select").await.is_err());
    assert!(client.click("fruit_select").await.is_err());
    assert!(client
        .click_with_payload("fruit_select", "unknown")
        .await
        .is_err());

    client.click_with_payload("fruit_select", "apple").await?;
    let ctx = client.current_context().unwrap();
    assert_eq!(ctx.dialog_data["selected_fruit"].as_str(), Some("apple"));
    assert!(client.text().unwrap().contains("Selected: apple"));

    client.click("main_menu").await?;
    assert!(!client.has_context());
    assert!(!client.has_button("main_menu"));
    Ok(())
}
