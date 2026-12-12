use std::collections::BTreeMap;
use telers::{
    middlewares::outer::{Album, MediaGroup},
    prelude::*,
};

fn format_count(count: usize, name: &str) -> String {
    let suffix = if count == 1 { "" } else { "s" };
    format!("{count} {name}{suffix}")
}

fn album_summary(album: &Album) -> String {
    let mut counts = BTreeMap::new();
    for message in album.messages.iter() {
        let kind = match message {
            Message::Photo(_) => "photo",
            Message::LivePhoto(_) => "live photo",
            Message::Video(_) => "video",
            Message::Audio(_) => "audio file",
            Message::Document(_) => "document",
            _ => "other item",
        };
        *counts.entry(kind).or_default() += 1;
    }

    let total = format_count(album.messages.len(), "media item");
    let details = counts
        .into_iter()
        .map(|(kind, count)| format_count(count, kind))
        .collect::<Vec<_>>()
        .join(", ");

    format!("Received {total} ({details}).")
}

async fn album_handler(bot: Bot, message: Message, album: Option<Album>) -> HandlerResult<()> {
    let text = match album {
        Some(album) => album_summary(&album),
        None => "Send me a few photos or videos as an album.".to_owned(),
    };

    bot.send(message.reply(text)).await?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tracing_subscriber::fmt().init();

    let bot = Bot::from_env();
    let router = Router::new("main")
        .on_update_middleware(MediaGroup::new())
        .on_message(|observer| observer.register(Handler::new(album_handler)));

    let dispatcher = Dispatcher::from_router(bot, router);

    match dispatcher.run_polling().await {
        Ok(()) => tracing::info!("Bot stopped"),
        Err(err) => tracing::error!(error = %err, "Bot stopped"),
    }
}
