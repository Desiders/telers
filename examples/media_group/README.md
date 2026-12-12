# media_group

Send two photos and a video as an album. The bot replies once with
`Received 3 media items (2 photos, 1 video).`

## How it works

The `MediaGroup` middleware collects messages with the same `media_group_id`.
Telegram sends no end marker, so by default the middleware waits 500 ms after
the last new item. Late items can arrive as a separate group.

The handler takes `Option<Album>`. It counts each message in `album.messages`
by media type and replies with a hint for individual messages.

## Running

```bash
BOT_TOKEN='<your_bot_token>' cargo run --package media_group
```
