use bytes::Bytes;
use futures_util::{stream, StreamExt as _};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use telers::{
    client::{
        session::{ClientResponse, ClientStreamResponse},
        telegram::{APIServer, PRODUCTION},
        Session, SessionManager,
    },
    errors::{SessionErrorKind, TelegramErrorKind},
    methods::{
        DeleteWebhook, GetChatMemberCount, Request, Response, TelegramMethod, UploadStickerFile,
    },
    middlewares::{
        request::{Logging, MiddlewareResult, Next},
        RequestContext, RequestMiddleware, RequestMiddlewareResult, RequestNext,
    },
    types::{File, InputFile},
    Bot,
};
use tracing::instrument::WithSubscriber as _;

const COUNT: &str = r#"{"ok":true,"result":42,"description":"members"}"#;
const FILE: &str =
    r#"{"ok":true,"result":{"file_id":"id","file_unique_id":"unique","file_path":"file.bin"}}"#;
const LIMIT: &str =
    r#"{"ok":false,"error_code":429,"description":"slow down","parameters":{"retry_after":0}}"#;

type Events = Arc<Mutex<Vec<&'static str>>>;

#[derive(Clone, Default)]
struct TestSession {
    replies: Arc<Mutex<VecDeque<ClientResponse>>>,
    events: Events,
}

impl TestSession {
    fn new(replies: &[(u16, &str)]) -> Self {
        Self {
            replies: Arc::new(Mutex::new(
                replies
                    .iter()
                    .map(|&(status, body)| ClientResponse::new(status, body))
                    .collect(),
            )),
            ..Self::default()
        }
    }
}

impl Session for TestSession {
    fn api(&self) -> &APIServer {
        &PRODUCTION
    }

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
        let request = method.build_request(bot);
        self.events.lock().unwrap().push(request.method_name);
        if request.method_name == "uploadStickerFile" {
            let InputFile::Stream(file) = request.files.unwrap().pop().unwrap() else {
                panic!("expected a streamed upload");
            };
            let mut stream = file
                .into_stream()
                .expect("middleware must not consume the upload");
            assert_eq!(stream.next().await.unwrap().unwrap(), "sticker");
        }
        if let Some(timeout) = timeout {
            assert_eq!(timeout, 7.0);
            self.events.lock().unwrap().push("timeout");
        }
        self.replies.lock().unwrap().pop_front().ok_or_else(|| {
            anyhow::anyhow!("transport error containing a sensitive URL /bot123:secret")
        })
    }

    async fn stream_content(
        &self,
        url: &str,
        timeout: Option<f32>,
    ) -> Result<ClientStreamResponse, anyhow::Error> {
        assert!(url.ends_with("/file.bin"));
        assert_eq!(timeout, Some(7.0));
        self.events.lock().unwrap().push("stream");
        Ok(ClientStreamResponse::new(
            200,
            Box::pin(stream::iter([Ok(Bytes::from_static(b"content"))])),
        ))
    }
}

#[derive(Clone)]
struct Record(&'static str, Events);

impl RequestMiddleware for Record {
    async fn call(
        &mut self,
        request: RequestContext,
        next: RequestNext<'_>,
    ) -> RequestMiddlewareResult {
        assert_eq!(request.bot_id, 123);
        self.1.lock().unwrap().push(self.0);
        let result = next(request).await;
        let event = match &result {
            Ok(response) => {
                assert!(response.ok);
                let value = response.result.as_ref().unwrap();
                match request.method_name {
                    "getChatMemberCount" => {
                        assert_eq!(response.description.as_deref(), Some("members"));
                        assert_eq!(value.downcast_ref::<i64>(), Some(&42));
                    }
                    "getFile" | "uploadStickerFile" => {
                        assert_eq!(value.downcast_ref::<File>().unwrap().file_id.as_ref(), "id");
                    }
                    _ => panic!("unexpected method {}", request.method_name),
                }
                self.0
            }
            Err(SessionErrorKind::Telegram(TelegramErrorKind::RetryAfter {
                retry_after: 0,
                ..
            })) => "retry",
            Err(SessionErrorKind::Telegram(_)) => "telegram",
            Err(SessionErrorKind::Parse(_)) => "parse",
            Err(SessionErrorKind::Client(_)) => "client",
        };
        self.1.lock().unwrap().push(event);
        result
    }
}

#[tokio::test]
async fn middleware_wraps_the_parsed_call_in_registration_order() {
    async fn timeout(mut request: RequestContext, next: Next<'_>) -> MiddlewareResult {
        assert_eq!(request.timeout, None);
        request.timeout = Some(7.0);
        next(request).await
    }

    let session = TestSession::new(&[(200, COUNT), (200, COUNT)]);
    let events = session.events.clone();
    let bot = Bot::with_client("123:token", session)
        .on_request_middleware(Record("outer", events.clone()));
    let clone = bot
        .clone()
        .on_request_middleware(Record("inner", events.clone()))
        .on_request_middleware(timeout);

    assert_eq!(clone.send(GetChatMemberCount::new(1)).await.unwrap(), 42);
    assert_eq!(bot.send(GetChatMemberCount::new(2)).await.unwrap(), 42);
    assert_eq!(
        *events.lock().unwrap(),
        [
            "outer",
            "inner",
            "getChatMemberCount",
            "timeout",
            "inner",
            "outer",
            "outer",
            "getChatMemberCount",
            "outer",
        ]
    );
}

#[tokio::test]
async fn session_registers_middleware_in_order_and_clones_it_per_call() {
    #[derive(Clone)]
    struct SetTimeout(Option<f32>);

    impl RequestMiddleware for SetTimeout {
        async fn call(
            &mut self,
            mut request: RequestContext,
            next: RequestNext<'_>,
        ) -> RequestMiddlewareResult {
            request.timeout = self.0.take();
            next(request).await
        }
    }

    let session = TestSession::new(&[(200, COUNT), (200, COUNT)]);
    let events = session.events.clone();
    let recorded = events.clone();
    let mut bot = Bot::with_client("123:token", session);
    bot.session
        .request_middlewares
        .register(
            async move |request: RequestContext, next: RequestNext<'_>| {
                assert_eq!(request.timeout, Some(7.0));
                recorded.lock().unwrap().push("observer");
                next(request).await
            },
        )
        .register_at_position(0, SetTimeout(Some(7.0)));

    for chat_id in [1, 2] {
        assert_eq!(
            bot.send(GetChatMemberCount::new(chat_id)).await.unwrap(),
            42
        );
    }
    assert_eq!(
        *events.lock().unwrap(),
        [
            "observer",
            "getChatMemberCount",
            "timeout",
            "observer",
            "getChatMemberCount",
            "timeout",
        ]
    );
}

#[tokio::test]
async fn middleware_keeps_a_borrowed_custom_method_and_its_response_parser() {
    struct Custom<'a>(&'a str);

    impl<'a> TelegramMethod for Custom<'a> {
        type Method = &'a str;
        type Return = i64;

        fn method_name(&self) -> &'static str {
            "custom"
        }

        fn build_request<Client>(self, _: &Bot<Client>) -> Request<Self::Method> {
            Request::new(self.method_name(), self.0, None)
        }

        fn build_response(content: &str) -> Result<Response<i64>, telers::serialization::Error> {
            assert_eq!(content, "custom framing");
            telers::methods::base::parse_response(COUNT)
        }
    }

    let data = String::from("non-static input");
    let session = TestSession::new(&[(200, "custom framing")]);
    let bot = Bot::with_client("123:token", session).on_request_middleware(
        async |request: RequestContext, next: Next<'_>| {
            assert_eq!(request.method_name, "custom");
            let response = next(request).await?;
            assert_eq!(response.description.as_deref(), Some("members"));
            Ok(response)
        },
    );
    assert_eq!(bot.send(Custom(&data)).await.unwrap(), 42);
}

#[tokio::test]
async fn one_chain_handles_different_result_types_and_leaves_file_streams_intact() {
    let session = TestSession::new(&[(200, COUNT), (200, FILE), (200, FILE)]);
    let events = session.events.clone();
    let bot = Bot::with_client("123:token", session)
        .on_request_middleware(Record("middleware", events.clone()));

    assert_eq!(bot.send(GetChatMemberCount::new(1)).await.unwrap(), 42);
    let file = InputFile::stream(stream::iter([Ok(Bytes::from_static(b"sticker"))]));
    let uploaded = bot
        .send(UploadStickerFile::new(1, file, "static"))
        .await
        .unwrap();
    let download = bot.download_with_timeout(&uploaded, 7.0).await.unwrap();
    assert_eq!(download.bytes().await.unwrap(), "content");
    assert_eq!(
        *events.lock().unwrap(),
        [
            "middleware",
            "getChatMemberCount",
            "middleware",
            "middleware",
            "uploadStickerFile",
            "middleware",
            "middleware",
            "getFile",
            "timeout",
            "middleware",
            "stream",
        ]
    );
}

#[tokio::test]
async fn middleware_sees_typed_failures_and_each_retry_attempt() {
    let session = TestSession::new(&[
        (429, LIMIT),
        (200, COUNT),
        (
            400,
            r#"{"ok":false,"error_code":400,"description":"bad request"}"#,
        ),
        (200, "invalid json"),
    ]);
    let events = session.events.clone();
    let bot = Bot::with_client("123:token", session)
        .on_request_middleware(Record("middleware", events.clone()));
    let method = GetChatMemberCount::new(1);
    assert_eq!(
        bot.send_with_timeout_and_retry(method.clone(), 7.0, 1)
            .await
            .unwrap(),
        42
    );
    assert!(matches!(
        bot.send(method.clone()).await,
        Err(SessionErrorKind::Telegram(
            TelegramErrorKind::BadRequest { .. }
        ))
    ));
    assert!(matches!(
        bot.send(method.clone()).await,
        Err(SessionErrorKind::Parse(_))
    ));
    assert!(matches!(
        bot.send(method).await,
        Err(SessionErrorKind::Client(_))
    ));
    assert_eq!(
        *events.lock().unwrap(),
        [
            "middleware",
            "getChatMemberCount",
            "timeout",
            "retry",
            "middleware",
            "getChatMemberCount",
            "timeout",
            "middleware",
            "middleware",
            "getChatMemberCount",
            "telegram",
            "middleware",
            "getChatMemberCount",
            "parse",
            "middleware",
            "getChatMemberCount",
            "client",
        ]
    );
}

#[tokio::test]
async fn short_circuit_skips_the_session_and_rejects_mismatched_results() {
    async fn cached(_: RequestContext, _: Next<'_>) -> MiddlewareResult {
        Ok(Response {
            ok: true,
            result: Some(Box::new(9_i64)),
            description: None,
            error_code: None,
            parameters: None,
        })
    }

    let session = TestSession::default();
    let events = session.events.clone();
    let bot = Bot::with_client("123:token", session)
        .on_request_middleware(cached)
        .on_request_middleware(Record("skipped", events.clone()));
    assert_eq!(bot.send(GetChatMemberCount::new(1)).await.unwrap(), 9);
    assert!(matches!(
        bot.send(DeleteWebhook::new()).await,
        Err(SessionErrorKind::Client(_))
    ));
    assert!(events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn malformed_middleware_responses_never_become_successful_bot_results() {
    async fn malformed(request: RequestContext, next: Next<'_>) -> MiddlewareResult {
        let mut response = next(request).await?;
        if request.timeout.is_some() {
            response.ok = false;
        } else {
            response.result = None;
        }
        Ok(response)
    }

    let session = TestSession::new(&[(200, COUNT), (200, COUNT)]);
    let bot = Bot::with_client("123:token", session).on_request_middleware(malformed);
    let method = GetChatMemberCount::new(1);
    assert!(matches!(
        bot.send(method.clone()).await,
        Err(SessionErrorKind::Client(_))
    ));
    assert!(matches!(
        bot.send_with_timeout(method, 7.0).await,
        Err(SessionErrorKind::Client(_))
    ));
}

#[tokio::test]
async fn manager_preserves_the_envelope_and_accepts_a_typed_replacement() {
    async fn increment(request: RequestContext, next: Next<'_>) -> MiddlewareResult {
        let mut response = next(request).await?;
        *response
            .result
            .as_mut()
            .unwrap()
            .downcast_mut::<i64>()
            .unwrap() += 1;
        Ok(response)
    }

    let mut manager = SessionManager::new(TestSession::new(&[(200, COUNT)]));
    manager.request_middlewares.register(increment);
    let response = manager
        .make_request(
            &Bot::<TestSession>::default(),
            GetChatMemberCount::new(1),
            None,
        )
        .await
        .unwrap();
    assert!(response.ok);
    assert_eq!(response.description.as_deref(), Some("members"));
    assert_eq!(response.result, Some(43));
}

#[tokio::test]
async fn logging_times_requests_and_omits_secrets_and_ignored_methods() {
    #[derive(Clone, Default)]
    struct Writer(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Writer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let output = Writer::default();
    let writer = output.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("off,telers::middlewares::request=debug")
        .without_time()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let session = TestSession::new(&[
        (200, COUNT),
        (200, r#"{"ok":true,"result":true}"#),
        (429, LIMIT),
        (200, "invalid json"),
    ]);
    let bot = Bot::with_client("123:secret", session)
        .on_request_middleware(Logging::new().ignore_method("deleteWebhook"));
    async {
        assert_eq!(
            bot.send_with_timeout(GetChatMemberCount::new(1), 7.0)
                .await
                .unwrap(),
            42
        );
        assert!(bot.send(DeleteWebhook::new()).await.unwrap());
        assert!(matches!(
            bot.send(GetChatMemberCount::new(1)).await,
            Err(SessionErrorKind::Telegram(_))
        ));
        assert!(matches!(
            bot.send(GetChatMemberCount::new(1)).await,
            Err(SessionErrorKind::Parse(_))
        ));
        assert!(matches!(
            bot.send(GetChatMemberCount::new(1)).await,
            Err(SessionErrorKind::Client(_))
        ));
    }
    .with_subscriber(subscriber)
    .await;

    let logs = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
    assert_eq!(logs.lines().count(), 4, "{logs}");
    for (index, line) in logs.lines().enumerate() {
        if index == 0 {
            assert!(line.contains("DEBUG"), "{line}");
            assert!(line.contains("Bot API request finished"), "{line}");
        } else {
            assert!(line.contains("ERROR"), "{line}");
            assert!(line.contains("Bot API request failed"), "{line}");
        }
        assert!(line.contains("bot_id=123"), "{line}");
        assert!(
            line.contains("method_name=\"getChatMemberCount\""),
            "{line}"
        );
        assert!(line.contains("Execution time: "), "{line}");
    }
    assert!(!logs.contains("error_kind"), "{logs}");
    assert!(!logs.contains("secret"), "{logs}");
    assert!(!logs.contains("members"), "{logs}");
    assert!(!logs.contains("slow down"), "{logs}");
    assert!(!logs.contains("deleteWebhook"), "{logs}");
}
