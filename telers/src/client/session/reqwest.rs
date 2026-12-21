//! This module contains [`Reqwest`] struct that uses reqwest client to send requests to the Telegram Bot API.
//!
//! # Notes
//!
//! [`Reqwest`] is the default implementation of the [`Session`] trait in this library,
//! so it's used by default in the [`Bot`] struct and in trait methods that have a bot as a parameter.
//!
//! This structure is cheap to clone,
//! because it contains only [`reqwest::Client`] field which is wrapped in [`Arc`] and [`APIServer`] wrapped in [`Cow`].
//!
//! # Proxy
//!
//! Use [`Reqwest::with_proxy`] to send all requests through a proxy.
//! HTTP proxies are always supported, SOCKS proxies only with the `socks` feature:
//! without it a SOCKS URL is accepted by [`Proxy`], but requests are sent to it as to an HTTP proxy and fail.
//! ```no_run
//! use telers::{
//!     client::{Proxy, Reqwest},
//!     Bot,
//! };
//!
//! let proxy = Proxy::all("socks5://127.0.0.1:1080").expect("Failed to create proxy");
//! let bot = Bot::with_client("TOKEN", Reqwest::with_proxy(proxy));
//! ```
//!
//! [`Arc`]: std::sync::Arc
//! [`APIServer`]: telers::client::telegram::APIServer

use super::base::{ClientResponse, ClientStreamResponse, Session, DEFAULT_TIMEOUT};

use crate::{
    client::{telegram, Bot},
    methods::TelegramMethod,
    serialization::Serialize,
    serializers::reqwest::{Error as SerializerError, MultipartSerializer},
    types::InputFile,
    utils::format_error_report,
};

use futures_util::TryStreamExt as _;
use reqwest::{
    multipart::{Form, Part},
    Body, Client, ClientBuilder, Proxy,
};
use secrecy::ExposeSecret as _;
use std::{borrow::Cow, time::Duration};
use tracing::{event, field, instrument, Level, Span};

/// Session that sends every request to the Telegram Bot API over the [`reqwest`] client, the session
/// [`Bot`] uses unless another one is given to it.
#[derive(Debug, Clone)]
pub struct Reqwest {
    client: Client,
    api: Cow<'static, telegram::APIServer>,
}

impl Reqwest {
    #[must_use]
    pub fn new(client: Client) -> Self {
        Self {
            client,
            api: Cow::Borrowed(&telegram::PRODUCTION),
        }
    }

    /// Creates a client with [`DEFAULT_TIMEOUT`] that sends all requests through the proxy
    /// # Notes
    /// SOCKS proxies are supported only with the `socks` feature.
    /// Without it a SOCKS URL is accepted by [`Proxy`], but requests are sent to it as to an HTTP proxy and fail.
    /// # Panics
    /// This method panics if the client cannot be created
    #[must_use]
    pub fn with_proxy(proxy: Proxy) -> Self {
        Self::new(
            ClientBuilder::new()
                .timeout(Duration::from_secs_f32(DEFAULT_TIMEOUT))
                .proxy(proxy)
                .build()
                .unwrap(),
        )
    }

    #[must_use]
    pub fn with_api_server(self, api: impl Into<Cow<'static, telegram::APIServer>>) -> Self {
        Self {
            api: api.into(),
            ..self
        }
    }

    /// Builds a form data from the given data and files.
    /// # Notes
    /// This method uses [`MultipartSerializer`] to serialize the data in custom format that Telegram Bot API accepts.
    /// # Warnings
    /// Be aware that build [`InputFile::Stream`] will be taken and cannot be used again without set stream again.
    /// Check its documentation for more information.
    /// # Errors
    /// - If the form cannot be built
    /// - If file stream already taken
    #[instrument(skip(self, data))]
    async fn build_form_data<Data: Serialize>(
        &self,
        data: Data,
        files: Option<Vec<InputFile>>,
    ) -> Result<Form, SerializerError> {
        let mut form = MultipartSerializer::build(&data).inspect_err(|err| {
            event!(
                Level::ERROR,
                error = format_error_report(&err),
                "Cannot build a form"
            );
        })?;

        let Some(files) = files else {
            return Ok(form);
        };

        for file in files {
            match file {
                InputFile::FS(file) => {
                    let id = file.id().to_string();
                    let file_name = file.file_name().map(ToOwned::to_owned);
                    let body = Body::wrap_stream(file.stream());

                    let part = if let Some(file_name) = file_name {
                        Part::stream(body).file_name(file_name)
                    } else {
                        Part::stream(body).file_name(id.clone())
                    };

                    form = form.part(id, part);
                }
                InputFile::Buffered(file) => {
                    let id = file.id().to_string();
                    let file_name = file.file_name().map(ToOwned::to_owned);
                    let body = Body::from(file.into_bytes());

                    let part = if let Some(file_name) = file_name {
                        Part::stream(body).file_name(file_name)
                    } else {
                        Part::stream(body).file_name(id.clone())
                    };

                    form = form.part(id, part);
                }
                InputFile::Stream(file) => {
                    let id = file.id().to_string();
                    let file_name = file.file_name().map(ToOwned::to_owned);
                    let body = Body::wrap_stream(file.into_stream().expect("file stream is empty"));

                    let part = if let Some(file_name) = file_name {
                        Part::stream(body).file_name(file_name)
                    } else {
                        Part::stream(body).file_name(id.clone())
                    };

                    form = form.part(id, part);
                }
                InputFile::Id(_) | InputFile::Url(_) => {}
            }
        }

        Ok(form)
    }
}

impl Default for Reqwest {
    /// # Panics
    /// This method panics if the client cannot be created
    fn default() -> Self {
        Self {
            client: ClientBuilder::new()
                .timeout(Duration::from_secs_f32(DEFAULT_TIMEOUT))
                .build()
                .unwrap(),
            api: Cow::Borrowed(&telegram::PRODUCTION),
        }
    }
}

/// Logs a failed request and strips the url, which embeds the bot token, from the error.
fn on_request_error(err: reqwest::Error) -> reqwest::Error {
    let err = err.without_url();
    if err.is_timeout() {
        event!(Level::WARN, error = %err, "Request timed out",);
    } else {
        event!(
            Level::ERROR,
            error = format_error_report(&err),
            "Cannot send a request",
        );
    }
    err
}

impl Session for Reqwest {
    fn api(&self) -> &telegram::APIServer {
        &self.api
    }

    /// Sends a request to the Telegram Bot API and returns a response.
    /// # Arguments
    /// * `bot` - The bot instance
    /// * `method` - The method instance
    /// * `timeout` - The request timeout
    /// # Warning
    /// If the timeout is not set, the default timeout will not be used.
    ///
    /// Uses always `POST` method to send a request and `multipart/form-data` content type even if files are not provided.
    /// # Errors
    /// Returns an error if the request cannot be sent or the response cannot be received.
    #[instrument(name = "send", skip_all, fields(files, method_name, timeout))]
    async fn send_request<Client, T>(
        &self,
        bot: &Bot<Client>,
        method: T,
        timeout: Option<f32>,
    ) -> Result<ClientResponse, anyhow::Error>
    where
        Client: Session,
        T: TelegramMethod + Send + Sync,
        T::Method: Send + Sync,
    {
        let req = method.build_request(bot);

        Span::current()
            .record("files", field::debug(&req.files))
            .record("method_name", req.method_name);

        let form = self.build_form_data(req.data, req.files).await?;

        let url = self
            .api
            .api_url(bot.token().expose_secret(), req.method_name);

        let response = if let Some(timeout) = timeout {
            Span::current().record("timeout", timeout);

            self.client
                .post(url.as_ref())
                .multipart(form)
                .timeout(Duration::from_secs_f32(timeout))
        } else {
            self.client.post(url.as_ref()).multipart(form)
        }
        .send()
        .await
        .map_err(on_request_error)?;

        let status_code = response.status().as_u16();

        let content = response.text().await.map_err(|err| {
            let err = err.without_url();
            event!(
                Level::ERROR,
                error = format_error_report(&err),
                status_code,
                "Cannot get a response content",
            );
            err
        })?;

        Ok(ClientResponse::new(status_code, content))
    }

    /// Sends a `GET` request to the given URL and returns a response with the content stream.
    /// # Arguments
    /// * `url` - The file URL
    /// * `timeout` - The request timeout
    /// # Warning
    /// If the timeout is not set, the default timeout will not be used.
    /// # Errors
    /// Returns an error if the request cannot be sent.
    #[instrument(name = "stream", skip_all, fields(timeout))]
    async fn stream_content(
        &self,
        url: &str,
        timeout: Option<f32>,
    ) -> Result<ClientStreamResponse, anyhow::Error> {
        let response = if let Some(timeout) = timeout {
            Span::current().record("timeout", timeout);

            self.client
                .get(url)
                .timeout(Duration::from_secs_f32(timeout))
        } else {
            self.client.get(url)
        }
        .send()
        .await
        .map_err(on_request_error)?;

        let status_code = response.status().as_u16();

        let content = response.bytes_stream().map_err(move |err| {
            let err = err.without_url();
            event!(
                Level::ERROR,
                error = format_error_report(&err),
                status_code,
                "Cannot get a response content",
            );
            anyhow::Error::from(err)
        });

        Ok(ClientStreamResponse::new(status_code, Box::pin(content)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        methods::{EditMessageText, SendPhoto, SendRichMessage},
        types::{
            InputMediaAnimation, InputMediaAudio, InputMediaDocument, InputMediaPhoto,
            InputMediaVideo, InputMediaVoiceNote, InputRichBlockAnimation, InputRichBlockAudio,
            InputRichBlockDocument, InputRichBlockPhoto, InputRichBlockVideo,
            InputRichBlockVoiceNote, InputRichMessage,
        },
    };

    /// The API url embeds the token, so every request error must lose its url
    /// before it reaches the logs or the caller.
    #[tokio::test]
    async fn request_error_without_url_hides_the_bot_token() {
        let err = Client::new()
            .get("http://127.0.0.1:1/bot123:secret/getMe")
            .send()
            .await
            .unwrap_err();

        assert!(
            format!("{err} {err:?}").contains("secret"),
            "reqwest no longer embeds the url in the error, so the fix below is dead code"
        );

        let err = err.without_url();
        assert!(!format!("{err} {err:?}").contains("secret"));
    }

    #[tokio::test]
    async fn multipart_upload_keeps_attachment_reference_and_file_bytes() {
        for file in [
            InputFile::buffered_with_name(&b"photo bytes"[..], "photo.jpg"),
            InputFile::stream_with_name(
                futures_util::stream::iter([Ok(bytes::Bytes::from_static(b"photo bytes"))]),
                "photo.jpg",
            ),
        ] {
            let reference = file.str_to_file().to_owned();
            let client = Reqwest::default();
            let bot = Bot::with_client("123:token", client.clone());
            let request = SendPhoto::new(file)
                .chat_id(123_i64)
                .caption("caption")
                .build_request(&bot);
            let form = client
                .build_form_data(request.data, request.files)
                .await
                .unwrap();
            let chunks: Vec<_> = form.into_stream().try_collect().await.unwrap();
            let bytes: Vec<_> = chunks.into_iter().flatten().collect();
            let body = String::from_utf8(bytes).unwrap();
            assert!(body.contains(&format!("\r\n\r\n{reference}\r\n")));
            assert!(body.contains(&format!(
                "name=\"{}\"",
                reference.trim_start_matches("attach://")
            )));
            assert!(body.contains("filename=\"photo.jpg\""));
            assert!(body.contains("\r\n\r\nphoto bytes\r\n"));
        }
    }

    #[tokio::test]
    async fn rich_message_multipart_includes_nested_media_types() {
        let photo = InputFile::buffered_with_name(&b"chart bytes"[..], "chart.png");
        let reference = photo.str_to_file().to_owned();
        let attachment_name = reference.strip_prefix("attach://").unwrap();
        let rich_message = InputRichMessage::new()
            .block(InputRichBlockPhoto::new(InputMediaPhoto::new(photo)))
            .block(InputRichBlockAnimation::new(InputMediaAnimation::new(
                InputFile::id("animation-id"),
            )))
            .block(InputRichBlockAudio::new(InputMediaAudio::new(
                InputFile::id("audio-id"),
            )))
            .block(InputRichBlockDocument::new(InputMediaDocument::new(
                InputFile::id("document-id"),
            )))
            .block(InputRichBlockVideo::new(
                InputMediaVideo::new(InputFile::id("video-id")).width(320_i64),
            ))
            .block(InputRichBlockVoiceNote::new(InputMediaVoiceNote::new(
                InputFile::id("voice-note-id"),
            )));
        let client = Reqwest::default();
        let bot = Bot::with_client("123:token", client.clone());
        let send = SendRichMessage::new(rich_message.clone())
            .chat_id(123_i64)
            .build_request(&bot);
        let edit = EditMessageText::new()
            .chat_id(123_i64)
            .message_id(1_i64)
            .rich_message(rich_message)
            .build_request(&bot);

        for (method, form) in [
            (
                send.method_name,
                client.build_form_data(send.data, send.files).await.unwrap(),
            ),
            (
                edit.method_name,
                client.build_form_data(edit.data, edit.files).await.unwrap(),
            ),
        ] {
            let boundary = format!("--{}", form.boundary());
            let chunks: Vec<_> = form.into_stream().try_collect().await.unwrap();
            let body = String::from_utf8(chunks.into_iter().flatten().collect()).unwrap();
            let mut parts = body
                .split(&boundary)
                .filter_map(|part| part.split_once("\r\n\r\n"));
            let (_, rich_message) = parts
                .clone()
                .find(|(headers, _)| headers.contains("name=\"rich_message\""))
                .unwrap();
            let value: serde_json::Value = serde_json::from_str(rich_message).unwrap();
            assert_eq!(
                value["blocks"],
                serde_json::json!([
                    {"type": "photo", "photo": {"type": "photo", "media": reference}},
                    {"type": "animation", "animation": {"type": "animation", "media": "animation-id"}},
                    {"type": "audio", "audio": {"type": "audio", "media": "audio-id"}},
                    {"type": "document", "document": {"type": "document", "media": "document-id"}},
                    {"type": "video", "video": {"type": "video", "media": "video-id", "width": 320}},
                    {"type": "voice_note", "voice_note": {"type": "voice_note", "media": "voice-note-id"}},
                ]),
                "{method}"
            );
            let upload_name = format!("name=\"{attachment_name}\"");
            assert!(
                parts.any(|(headers, bytes)| {
                    headers.contains(&upload_name)
                        && headers.contains("filename=\"chart.png\"")
                        && bytes == "chart bytes\r\n"
                }),
                "{method} attachment {reference}"
            );
        }
    }
}
