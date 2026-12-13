use super::CHAT_ID;
use anyhow::{bail, Context};
use std::sync::{Arc, Mutex, OnceLock};
use telers::{
    client::{
        session::{ClientResponse, ClientStreamResponse},
        telegram::APIServer,
        Session,
    },
    methods::TelegramMethod,
    serialization::{from_value, json, to_string, to_value},
    types::{ChatPrivate, MessageText, User},
    Bot,
};

#[derive(Default)]
struct Chat {
    id: i64,
    message: Option<MessageText>,
}

#[derive(Clone, Default)]
pub(super) struct TestSession(Arc<Mutex<Chat>>);

impl TestSession {
    pub(super) fn next_id(&self) -> i64 {
        let mut chat = self.0.lock().unwrap();
        chat.id += 1;
        chat.id
    }

    pub(super) fn message(&self) -> Option<MessageText> {
        self.0.lock().unwrap().message.clone()
    }
}

impl Session for TestSession {
    fn api(&self) -> &APIServer {
        static API: OnceLock<APIServer> = OnceLock::new();
        API.get_or_init(APIServer::default)
    }

    async fn send_request<Client, T>(
        &self,
        bot: &Bot<Client>,
        method: T,
        _timeout: Option<f32>,
    ) -> anyhow::Result<ClientResponse>
    where
        Client: Session,
        T: TelegramMethod + Send + Sync,
        T::Method: Send + Sync,
    {
        let request = method.build_request(bot);
        let data = to_value(&request.data)?;
        let mut chat = self.0.lock().unwrap();
        let result = match request.method_name {
            "answerCallbackQuery" => json!(true),
            "deleteMessage" => {
                if chat
                    .message
                    .as_ref()
                    .is_some_and(|msg| data["message_id"] == json!(msg.message_id))
                {
                    chat.message = None;
                }
                json!(true)
            }
            "sendMessage" | "editMessageText" | "editMessageReplyMarkup" => {
                let mut message = if request.method_name == "sendMessage" {
                    chat.id += 1;
                    MessageText::new(chat.id, 1, ChatPrivate::new(CHAT_ID), "")
                        .from(User::new(bot.id, true, "bot"))
                } else {
                    chat.message
                        .clone()
                        .filter(|msg| data["message_id"] == json!(msg.message_id))
                        .context("Unknown dialog message")?
                };
                if request.method_name != "editMessageReplyMarkup" {
                    message.text = data["text"]
                        .as_str()
                        .context("Missing message text")?
                        .into();
                }
                message.reply_markup = data
                    .get("reply_markup")
                    .filter(|markup| markup.get("inline_keyboard").is_some())
                    .cloned()
                    .map(from_value)
                    .transpose()?;
                let result = to_value(&message)?;
                chat.message = Some(message);
                result
            }
            name => bail!("Unsupported test method: {name}"),
        };
        Ok(ClientResponse::new(
            200,
            to_string(&json!({"ok": true, "result": result}))?,
        ))
    }

    async fn stream_content(
        &self,
        _url: &str,
        _timeout: Option<f32>,
    ) -> anyhow::Result<ClientStreamResponse> {
        bail!("Dialog tests do not download media")
    }
}
