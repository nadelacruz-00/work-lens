//! LLM client trait and the OpenRouter implementation.

use std::time::Duration;

use reqwest::Url;
use serde_json::{Value, json};

use super::error::LlmError;
use super::types::{LlmCompletion, LlmRequest, LlmUsage};
use crate::BoxFuture;
use crate::secret::Secret;

pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const REFERER: &str = "https://github.com/nadelacruz-00/work-lens";
const TITLE: &str = "WorkLens";

/// Spend information for the configured API key.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyInfo {
    pub label: Option<String>,
    pub usage_usd: f64,
    pub limit_usd: Option<f64>,
    pub is_free_tier: bool,
}

pub trait LlmClient: Send + Sync {
    fn complete<'a>(
        &'a self,
        req: &'a LlmRequest,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>>;

    fn key_info<'a>(&'a self) -> BoxFuture<'a, Result<KeyInfo, LlmError>>;
}

pub struct OpenRouterClient {
    http: reqwest::Client,
    api_key: Secret<String>,
    base_url: Url,
}

impl std::fmt::Debug for OpenRouterClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenRouterClient")
            .field("api_key", &self.api_key)
            .field("base_url", &self.base_url.as_str())
            .finish()
    }
}

impl OpenRouterClient {
    pub fn new(api_key: Secret<String>, base_url: Url) -> Self {
        Self::with_timeout(api_key, base_url, REQUEST_TIMEOUT)
    }

    /// Client for the production OpenRouter endpoint.
    pub fn with_default_base(api_key: Secret<String>) -> Result<Self, LlmError> {
        let base = Url::parse(DEFAULT_BASE_URL).map_err(|e| LlmError::Network(e.to_string()))?;
        Ok(Self::new(api_key, base))
    }

    pub(crate) fn with_timeout(api_key: Secret<String>, base_url: Url, timeout: Duration) -> Self {
        // Building only fails when the TLS backend cannot initialise; fall back to the
        // default client (no timeout customisation) rather than panicking in core.
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .unwrap_or_default();
        Self {
            http,
            api_key,
            base_url,
        }
    }

    fn endpoint(&self, tail: &str) -> String {
        format!("{}/{tail}", self.base_url.as_str().trim_end_matches('/'))
    }

    async fn send_json(&self, builder: reqwest::RequestBuilder) -> Result<(u16, String), LlmError> {
        let resp = builder
            .bearer_auth(self.api_key.expose())
            .header("HTTP-Referer", REFERER)
            .header("X-Title", TITLE)
            .send()
            .await
            .map_err(map_transport)?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(map_transport)?;
        Ok((status, text))
    }

    async fn post_chat(&self, body: &Value) -> Result<(u16, String), LlmError> {
        let url = self.endpoint("chat/completions");
        self.send_json(self.http.post(url).json(body)).await
    }

    async fn complete_impl(&self, req: &LlmRequest) -> Result<LlmCompletion, LlmError> {
        let (mut status, mut text) = self.post_chat(&build_body(req, req.json_mode)).await?;
        if status == 400 && req.json_mode && text.to_lowercase().contains("response_format") {
            (status, text) = self.post_chat(&build_body(req, false)).await?;
        }
        if !(200..300).contains(&status) {
            return Err(map_status(status));
        }
        parse_completion(&text)
    }

    async fn key_info_impl(&self) -> Result<KeyInfo, LlmError> {
        let url = self.endpoint("key");
        let (status, text) = self.send_json(self.http.get(url)).await?;
        if !(200..300).contains(&status) {
            return Err(map_status(status));
        }
        let v: Value = serde_json::from_str(&text).map_err(|e| LlmError::bad_json(&e))?;
        let data = v
            .get("data")
            .filter(|d| d.is_object())
            .ok_or_else(|| LlmError::BadJson("missing data object".into()))?;
        Ok(KeyInfo {
            label: data.get("label").and_then(Value::as_str).map(str::to_owned),
            usage_usd: data.get("usage").and_then(Value::as_f64).unwrap_or(0.0),
            limit_usd: data.get("limit").and_then(Value::as_f64),
            is_free_tier: data
                .get("is_free_tier")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }
}

impl LlmClient for OpenRouterClient {
    fn complete<'a>(
        &'a self,
        req: &'a LlmRequest,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>> {
        Box::pin(self.complete_impl(req))
    }

    fn key_info<'a>(&'a self) -> BoxFuture<'a, Result<KeyInfo, LlmError>> {
        Box::pin(self.key_info_impl())
    }
}

fn map_transport(e: reqwest::Error) -> LlmError {
    if e.is_timeout() {
        LlmError::Timeout
    } else {
        LlmError::Network(e.without_url().to_string())
    }
}

fn map_status(status: u16) -> LlmError {
    match status {
        401 => LlmError::Unauthorized,
        402 => LlmError::NoCredits,
        404 => LlmError::ModelUnavailable,
        429 => LlmError::RateLimited,
        500..=599 => LlmError::Server(status),
        other => LlmError::Rejected(other),
    }
}

fn build_body(req: &LlmRequest, json_mode: bool) -> Value {
    let mut content = vec![json!({"type": "text", "text": req.user_text})];
    // Every image is sent, in order: the user text promises the images match
    // the frame list one to one. Empty frames are rejected by summarise_batch.
    for image in &req.images {
        content.push(json!({
            "type": "image_url",
            "image_url": {"url": format!("data:image/jpeg;base64,{}", base64_encode(&image.jpeg))},
        }));
    }
    let mut body = json!({
        "model": req.model,
        "temperature": 0.2,
        "max_tokens": 4000,
        "messages": [
            {"role": "system", "content": req.system_prompt},
            {"role": "user", "content": content},
        ],
    });
    if !req.fallback_models.is_empty() {
        let mut models = vec![req.model.clone()];
        models.extend(req.fallback_models.iter().cloned());
        body["models"] = json!(models);
    }
    if json_mode {
        body["response_format"] = json!({"type": "json_object"});
    }
    body
}

fn parse_completion(text: &str) -> Result<LlmCompletion, LlmError> {
    let root: Value = serde_json::from_str(text).map_err(|e| LlmError::bad_json(&e))?;
    if let Some(err) = root.get("error").filter(|e| !e.is_null()) {
        // OpenRouter can report upstream failures inside a 200 body.
        let code = err.get("code").and_then(Value::as_u64).unwrap_or(0);
        return Err(u16::try_from(code).map_or_else(
            |_| LlmError::Server(502),
            |c| {
                if c == 0 {
                    LlmError::Server(502)
                } else {
                    map_status(c)
                }
            },
        ));
    }
    let choice = root.pointer("/choices/0");
    let message = choice.and_then(|c| c.get("message"));
    let finish = choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str);
    let refused = message
        .and_then(|m| m.get("refusal"))
        .is_some_and(|r| !r.is_null());
    if finish == Some("content_filter") || refused {
        return Err(LlmError::Refusal);
    }
    let content = message
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty())
        .ok_or(LlmError::Empty)?;
    let usage = root.get("usage");
    let tokens = |k: &str| {
        usage
            .and_then(|u| u.get(k))
            .and_then(Value::as_u64)
            .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX))
    };
    Ok(LlmCompletion {
        content: content.to_owned(),
        model: root
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned(),
        usage: LlmUsage {
            prompt_tokens: tokens("prompt_tokens"),
            completion_tokens: tokens("completion_tokens"),
            total_tokens: tokens("total_tokens"),
            cost_usd: usage.and_then(|u| u.get("cost")).and_then(Value::as_f64),
        },
    })
}

/// Standard base64 with padding (a dependency for this alone is not worth it).
fn base64_encode(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let idx = |shift: u32| char::from(T[((n >> shift) & 63) as usize]);
        out.push(idx(18));
        out.push(idx(12));
        out.push(if chunk.len() > 1 { idx(6) } else { '=' });
        out.push(if chunk.len() > 2 { idx(0) } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::types::LlmImage;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const KEY: &str = "sk-or-v1-SECRETKEY123";

    fn client(server: &MockServer) -> OpenRouterClient {
        let base = Url::parse(&format!("{}/api/v1", server.uri())).unwrap();
        OpenRouterClient::new(Secret::new(KEY.into()), base)
    }

    fn request() -> LlmRequest {
        LlmRequest {
            model: "vendor/primary".into(),
            fallback_models: vec!["vendor/fb1".into(), "vendor/fb2".into()],
            system_prompt: "SYS".into(),
            user_text: "USER".into(),
            images: vec![LlmImage {
                jpeg: vec![0xFF, 0xD8, 0xFF, 0xE0, 0x01],
                annotation: "{}".into(),
            }],
            json_mode: true,
        }
    }

    #[test]
    fn body_sends_one_image_part_per_request_image() {
        // No silent skipping: dropping an image would shift every later
        // image against its annotation. Empty frames are rejected upstream.
        let mut r = request();
        r.images.push(LlmImage {
            jpeg: vec![],
            annotation: "{}".into(),
        });
        r.images.push(LlmImage {
            jpeg: vec![1],
            annotation: "{}".into(),
        });
        let body = build_body(&r, true);
        let parts = body["messages"][1]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 1 + r.images.len());
    }

    fn ok_body(content: Value) -> Value {
        json!({
            "model": "vendor/fb1",
            "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": content}}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15, "cost": 0.0123}
        })
    }

    async fn mount_chat(server: &MockServer, resp: ResponseTemplate) {
        Mock::given(method("POST"))
            .and(path("/api/v1/chat/completions"))
            .respond_with(resp)
            .mount(server)
            .await;
    }

    async fn body_of(server: &MockServer, idx: usize) -> Value {
        let reqs = server.received_requests().await.unwrap();
        serde_json::from_slice(&reqs[idx].body).unwrap()
    }

    #[tokio::test]
    async fn request_body_shape_and_headers() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/chat/completions"))
            .and(header("authorization", format!("Bearer {KEY}").as_str()))
            .and(header("http-referer", REFERER))
            .and(header("x-title", "WorkLens"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok_body(json!("hello"))))
            .expect(1)
            .mount(&server)
            .await;
        let out = client(&server).complete(&request()).await.unwrap();
        assert_eq!(out.content, "hello");
        assert_eq!(out.model, "vendor/fb1");

        let b = body_of(&server, 0).await;
        assert_eq!(b["model"], "vendor/primary");
        assert_eq!(
            b["models"],
            json!(["vendor/primary", "vendor/fb1", "vendor/fb2"])
        );
        assert_eq!(b["response_format"], json!({"type": "json_object"}));
        assert_eq!(
            b["messages"][0],
            json!({"role": "system", "content": "SYS"})
        );
        let user = &b["messages"][1];
        assert_eq!(user["role"], "user");
        assert_eq!(user["content"][0], json!({"type": "text", "text": "USER"}));
        assert_eq!(user["content"][1]["type"], "image_url");
        // base64 of FF D8 FF E0 01
        assert_eq!(
            user["content"][1]["image_url"]["url"],
            "data:image/jpeg;base64,/9j/4AE="
        );
    }

    #[tokio::test]
    async fn no_fallbacks_and_no_json_mode_omit_fields() {
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(200).set_body_json(ok_body(json!("x"))),
        )
        .await;
        let mut r = request();
        r.fallback_models.clear();
        r.json_mode = false;
        r.images.clear();
        client(&server).complete(&r).await.unwrap();
        let b = body_of(&server, 0).await;
        assert!(b.get("models").is_none());
        assert!(b.get("response_format").is_none());
        assert_eq!(b["messages"][1]["content"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn status_mapping() {
        for (status, expected) in [
            (401, LlmError::Unauthorized),
            (402, LlmError::NoCredits),
            (404, LlmError::ModelUnavailable),
            (429, LlmError::RateLimited),
            (500, LlmError::Server(500)),
            (503, LlmError::Server(503)),
        ] {
            let server = MockServer::start().await;
            mount_chat(
                &server,
                ResponseTemplate::new(status).set_body_string("nope"),
            )
            .await;
            let err = client(&server).complete(&request()).await.unwrap_err();
            assert_eq!(err, expected, "status {status}");
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn client_timeout_maps_to_timeout() {
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(200)
                .set_body_json(ok_body(json!("x")))
                .set_delay(Duration::from_millis(400)),
        )
        .await;
        let base = Url::parse(&format!("{}/api/v1", server.uri())).unwrap();
        let c = OpenRouterClient::with_timeout(
            Secret::new(KEY.into()),
            base,
            Duration::from_millis(50),
        );
        assert_eq!(c.complete(&request()).await.unwrap_err(), LlmError::Timeout);
    }

    #[tokio::test]
    async fn connect_error_maps_to_network() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let base = Url::parse(&format!("http://127.0.0.1:{port}/api/v1")).unwrap();
        let c = OpenRouterClient::new(Secret::new(KEY.into()), base);
        let err = c.complete(&request()).await.unwrap_err();
        assert!(
            matches!(&err, LlmError::Network(m) if !m.contains(KEY)),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn refusal_and_content_filter() {
        let cases = [
            json!({"choices": [{"finish_reason": "content_filter", "message": {"content": "partial"}}]}),
            json!({"choices": [{"finish_reason": "stop", "message": {"content": null, "refusal": "I can't"}}]}),
        ];
        for body in cases {
            let server = MockServer::start().await;
            mount_chat(&server, ResponseTemplate::new(200).set_body_json(body)).await;
            assert_eq!(
                client(&server).complete(&request()).await.unwrap_err(),
                LlmError::Refusal
            );
        }
    }

    #[tokio::test]
    async fn empty_content_maps_to_empty() {
        for content in [json!(""), json!("   "), Value::Null] {
            let server = MockServer::start().await;
            mount_chat(
                &server,
                ResponseTemplate::new(200).set_body_json(ok_body(content)),
            )
            .await;
            assert_eq!(
                client(&server).complete(&request()).await.unwrap_err(),
                LlmError::Empty
            );
        }
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(200).set_body_json(json!({"choices": []})),
        )
        .await;
        assert_eq!(
            client(&server).complete(&request()).await.unwrap_err(),
            LlmError::Empty
        );
    }

    #[tokio::test]
    async fn malformed_body_is_bad_json() {
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(200).set_body_string("<html>"),
        )
        .await;
        assert!(matches!(
            client(&server).complete(&request()).await.unwrap_err(),
            LlmError::BadJson(_)
        ));
    }

    #[tokio::test]
    async fn error_object_in_200_body_is_mapped() {
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(200)
                .set_body_json(json!({"error": {"code": 429, "message": "slow down"}})),
        )
        .await;
        assert_eq!(
            client(&server).complete(&request()).await.unwrap_err(),
            LlmError::RateLimited
        );
    }

    #[tokio::test]
    async fn usage_with_cost() {
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(200).set_body_json(ok_body(json!("x"))),
        )
        .await;
        let u = client(&server).complete(&request()).await.unwrap().usage;
        assert_eq!(
            u,
            LlmUsage {
                prompt_tokens: 10,
                completion_tokens: 5,
                total_tokens: 15,
                cost_usd: Some(0.0123)
            }
        );
    }

    #[tokio::test]
    async fn usage_without_cost_or_usage() {
        let server = MockServer::start().await;
        let mut body = ok_body(json!("x"));
        body["usage"].as_object_mut().unwrap().remove("cost");
        mount_chat(&server, ResponseTemplate::new(200).set_body_json(body)).await;
        let u = client(&server).complete(&request()).await.unwrap().usage;
        assert_eq!(u.cost_usd, None);
        assert_eq!(u.total_tokens, 15);

        let server = MockServer::start().await;
        let mut body = ok_body(json!("x"));
        body.as_object_mut().unwrap().remove("usage");
        mount_chat(&server, ResponseTemplate::new(200).set_body_json(body)).await;
        let c = client(&server).complete(&request()).await.unwrap();
        assert_eq!(c.usage, LlmUsage::default());
    }

    #[tokio::test]
    async fn response_format_rejection_retries_once_without_it() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(400).set_body_string(
                r#"{"error":{"message":"Provider does not support response_format"}}"#,
            ))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        mount_chat(
            &server,
            ResponseTemplate::new(200).set_body_json(ok_body(json!("ok"))),
        )
        .await;
        let out = client(&server).complete(&request()).await.unwrap();
        assert_eq!(out.content, "ok");
        assert!(body_of(&server, 0).await.get("response_format").is_some());
        assert!(body_of(&server, 1).await.get("response_format").is_none());
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn response_format_retry_happens_only_once() {
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(400).set_body_string("bad response_format"),
        )
        .await;
        let err = client(&server).complete(&request()).await.unwrap_err();
        assert_eq!(err, LlmError::Rejected(400));
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn other_4xx_is_rejected_after_one_request() {
        for status in [400, 403, 413] {
            let server = MockServer::start().await;
            mount_chat(
                &server,
                ResponseTemplate::new(status).set_body_string("bad prompt"),
            )
            .await;
            let err = client(&server).complete(&request()).await.unwrap_err();
            assert_eq!(err, LlmError::Rejected(status), "status {status}");
            assert!(!err.is_retryable());
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn error_code_in_200_body_below_500_is_rejected() {
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(200)
                .set_body_json(json!({"error": {"code": 400, "message": "bad"}})),
        )
        .await;
        assert_eq!(
            client(&server).complete(&request()).await.unwrap_err(),
            LlmError::Rejected(400)
        );
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(200)
                .set_body_json(json!({"error": {"code": 503, "message": "down"}})),
        )
        .await;
        assert_eq!(
            client(&server).complete(&request()).await.unwrap_err(),
            LlmError::Server(503)
        );
    }

    async fn key_server(resp: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/key"))
            .and(header("authorization", format!("Bearer {KEY}").as_str()))
            .respond_with(resp)
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn key_info_with_limit() {
        let server = key_server(ResponseTemplate::new(200).set_body_json(json!({
            "data": {"label": "work-lens", "usage": 12.4, "limit": 20.0, "is_free_tier": false,
                     "limit_remaining": 7.6, "rate_limit": {"requests": 1}}
        })))
        .await;
        assert_eq!(
            client(&server).key_info().await.unwrap(),
            KeyInfo {
                label: Some("work-lens".into()),
                usage_usd: 12.4,
                limit_usd: Some(20.0),
                is_free_tier: false
            }
        );
    }

    #[tokio::test]
    async fn key_info_with_null_limit() {
        let server = key_server(ResponseTemplate::new(200).set_body_json(json!({
            "data": {"label": null, "usage": 0, "limit": null, "is_free_tier": true}
        })))
        .await;
        assert_eq!(
            client(&server).key_info().await.unwrap(),
            KeyInfo {
                label: None,
                usage_usd: 0.0,
                limit_usd: None,
                is_free_tier: true
            }
        );
    }

    #[tokio::test]
    async fn key_info_401_and_503() {
        let server = key_server(ResponseTemplate::new(401)).await;
        assert_eq!(
            client(&server).key_info().await.unwrap_err(),
            LlmError::Unauthorized
        );
        let server = key_server(ResponseTemplate::new(503)).await;
        assert_eq!(
            client(&server).key_info().await.unwrap_err(),
            LlmError::Server(503)
        );
    }

    #[tokio::test]
    async fn key_info_malformed_is_bad_json() {
        let server = key_server(ResponseTemplate::new(200).set_body_json(json!({"nope": 1}))).await;
        assert!(matches!(
            client(&server).key_info().await.unwrap_err(),
            LlmError::BadJson(_)
        ));
    }

    #[tokio::test]
    async fn base_url_trailing_slash_is_tolerated() {
        let server = MockServer::start().await;
        mount_chat(
            &server,
            ResponseTemplate::new(200).set_body_json(ok_body(json!("x"))),
        )
        .await;
        let base = Url::parse(&format!("{}/api/v1/", server.uri())).unwrap();
        let c = OpenRouterClient::new(Secret::new(KEY.into()), base);
        assert!(c.complete(&request()).await.is_ok());
    }

    #[test]
    fn debug_output_never_contains_the_key() {
        let base = Url::parse(DEFAULT_BASE_URL).unwrap();
        let c = OpenRouterClient::new(Secret::new(KEY.into()), base);
        assert!(!format!("{c:?}").contains("SECRETKEY"));
        assert!(!format!("{:?}", request()).contains("SECRETKEY"));
    }

    #[test]
    fn base64_matches_known_vectors() {
        for (input, expected) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(input), expected);
        }
    }
}
