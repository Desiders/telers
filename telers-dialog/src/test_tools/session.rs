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
    messages: Vec<MessageText>,
}

#[derive(Clone, Default)]
pub(super) struct TestSession(Arc<Mutex<Chat>>);

impl TestSession {
    pub(super) fn next_id(&self) -> i64 {
        let mut chat = self.0.lock().unwrap();
        chat.id += 1;
        chat.id
    }

    pub(super) fn message_ids(&self) -> Vec<i64> {
        self.0
            .lock()
            .unwrap()
            .messages
            .iter()
            .map(|msg| msg.message_id)
            .collect()
    }

    pub(super) fn message(&self, id: Option<i64>) -> Option<MessageText> {
        let chat = self.0.lock().unwrap();
        chat.messages
            .iter()
            .rev()
            .find(|msg| id.is_none_or(|id| id == msg.message_id))
            .cloned()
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
                chat.messages
                    .retain(|msg| data["message_id"] != json!(msg.message_id));
                json!(true)
            }
            "sendMessage" | "editMessageText" | "editMessageReplyMarkup" => {
                let mut message = if request.method_name == "sendMessage" {
                    chat.id += 1;
                    MessageText::new(chat.id, 1, ChatPrivate::new(CHAT_ID), "")
                        .from(User::new(bot.id, true, "bot"))
                } else {
                    let index = chat
                        .messages
                        .iter()
                        .position(|msg| data["message_id"] == json!(msg.message_id))
                        .context("Unknown dialog message")?;
                    chat.messages.remove(index)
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
                chat.messages.push(message);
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
