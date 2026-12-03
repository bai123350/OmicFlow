use super::Scope;
use crate::{models, research::byte_prefix};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::{Bytes, Incoming},
    header::{self, HeaderMap},
    Request, Response, StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{convert::Infallible, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

type Reply = Response<Full<Bytes>>;
const MAX_TURNS: usize = 16;
const MAX_QUESTIONS: u32 = 24;

pub(super) struct Bridge {
    scope: Scope,
    token: String,
    questions: Mutex<Questions>,
}

#[derive(Default)]
struct Questions {
    attempts: u32,
    turns: Vec<Turn>,
}

#[derive(Clone, Serialize)]
struct Turn {
    user: String,
    answer: String,
}

fn safe_text(value: &str, limit: usize, is_private: &impl Fn(&str) -> bool) -> String {
    if is_private(value) {
        return "（内容含凭据，已隐藏）".into();
    }
    let excerpt = byte_prefix(value, limit);
    if excerpt.len() < value.len() {
        format!("{excerpt}…")
    } else {
        value.to_owned()
    }
}

impl Turn {
    fn visible(&self, is_private: &impl Fn(&str) -> bool) -> Self {
        Self {
            user: safe_text(&self.user, 4096, is_private),
            answer: safe_text(&self.answer, 8192, is_private),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    question: String,
}

impl Bridge {
    pub(super) fn new(scope: Scope, token: String) -> Self {
        Self {
            scope,
            token,
            questions: Mutex::new(Questions::default()),
        }
    }

    fn origin_allowed(&self, value: &str) -> bool {
        value == format!("http://127.0.0.1:{}", self.scope.port)
            || value == format!("http://localhost:{}", self.scope.port)
            || self.scope.public_origin.as_deref() == Some(value)
    }

    fn host_allowed(&self, host: &str) -> bool {
        self.origin_allowed(&format!("http://{host}"))
            || self
                .scope
                .public_origin
                .as_deref()
                .and_then(|s| s.strip_prefix("https://"))
                == Some(host)
    }

    fn private_text(&self) -> impl Fn(&str) -> bool + '_ {
        let credentials = models::CredentialSnapshot::read();
        move |text| credentials.contains_key(text) || text.contains(&self.token)
    }

    async fn history(&self, is_private: &impl Fn(&str) -> bool) -> Result<Vec<Turn>, ()> {
        let transcript = self
            .scope
            .store
            .shared_transcript(self.scope.session_id)
            .await
            .map_err(|_| ())?;
        let turns = transcript.history();
        Ok(turns[turns.len().saturating_sub(MAX_TURNS)..]
            .iter()
            .map(|t| Turn {
                user: safe_text(&t.user, 4096, is_private),
                answer: safe_text(&t.answer, 4096, is_private),
            })
            .collect())
    }

    async fn ask(&self, body: Incoming) -> Reply {
        let Some(model) = &self.scope.model else {
            return error(StatusCode::FORBIDDEN);
        };
        if !self.questions_allowed().await {
            return error(StatusCode::FORBIDDEN);
        }
        let Ok(Ok(bytes)) = tokio::time::timeout(
            Duration::from_secs(5),
            Limited::new(body, 16 * 1024).collect(),
        )
        .await
        else {
            return error(StatusCode::PAYLOAD_TOO_LARGE);
        };
        let Ok(input) = serde_json::from_slice::<Ask>(&bytes.to_bytes()) else {
            return error(StatusCode::BAD_REQUEST);
        };
        let question = input.question.trim();
        let is_private = self.private_text();
        if question.is_empty() || question.len() > 4096 || is_private(question) {
            return error(StatusCode::BAD_REQUEST);
        }
        let Ok(mut ledger) = self.questions.try_lock() else {
            return error(StatusCode::TOO_MANY_REQUESTS);
        };
        if ledger.attempts >= MAX_QUESTIONS {
            return error(StatusCode::TOO_MANY_REQUESTS);
        }
        if self
            .scope
            .store
            .model_for_session(Some(self.scope.session_id), Some(model))
            .await
            .is_err()
        {
            return error(StatusCode::CONFLICT);
        }
        let Ok(history) = self.history(&is_private).await else {
            return error(StatusCode::SERVICE_UNAVAILABLE);
        };
        // The model gets short text excerpts. The normal chat dispatcher (files, tools,
        // jobs, approvals) is intentionally outside this protocol.
        let context = |t: &Turn| json!({"user":byte_prefix(&t.user,512),"answer":byte_prefix(&t.answer,1024)});
        let recent = |turns: &[Turn]| {
            turns[turns.len().saturating_sub(4)..]
                .iter()
                .map(context)
                .collect::<Vec<_>>()
        };
        let remote: Vec<_> = ledger
            .turns
            .iter()
            .map(|t| t.visible(&is_private))
            .collect();
        let data = json!({"desktop":recent(&history),"remote":recent(&remote)});
        let Ok(routes) = crate::network::load(&self.scope.store).await else {
            return error(StatusCode::SERVICE_UNAVAILABLE);
        };
        ledger.attempts += 1;
        let answer = tokio::time::timeout(
            Duration::from_secs(65),
            crate::network::scoped(
                routes,
                crate::token_usage::scope(
                    &self.scope.store,
                    Some(&self.scope.project_path),
                    Some(self.scope.session_id),
                    crate::token_usage::Origin::Remote,
                    crate::project_permissions::scope(
                        &self.scope.store,
                        Some(&self.scope.project_path),
                        models::run_text_task(
                            model,
                            question,
                            "围绕共享会话中的文字回答，区分引文与用户本次问题。",
                            data,
                            || {},
                        ),
                    ),
                ),
            ),
        )
        .await;
        let Ok(Ok(answer)) = answer else {
            return error(StatusCode::BAD_GATEWAY);
        };
        let now_private = self.private_text();
        if now_private(&answer) || now_private(question) {
            return error(StatusCode::BAD_GATEWAY);
        }
        let turn = Turn {
            user: question.to_owned(),
            answer: byte_prefix(&answer, 8192).into(),
        };
        ledger.turns.push(turn.clone());
        json_response(json!({"turn":turn}))
    }

    async fn questions_allowed(&self) -> bool {
        self.scope.model.is_some()
            && crate::project_permissions::ensure(
                &self.scope.store,
                Some(&self.scope.project_path),
                crate::project_permissions::Capability::Model,
            )
            .await
            .is_ok()
    }
}

fn response(status: StatusCode, content_type: &str, data: impl Into<Bytes>) -> Reply {
    Response::builder().status(status).header(header::CONTENT_TYPE,content_type)
        .header(header::CACHE_CONTROL,"no-store")
        .header("Referrer-Policy","no-referrer")
        .header("X-Content-Type-Options","nosniff")
        .header("X-Frame-Options","DENY")
        .header("Content-Security-Policy","default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'")
        .body(Full::new(data.into())).expect("static bridge response headers")
}

fn json_response(value: serde_json::Value) -> Reply {
    response(
        StatusCode::OK,
        "application/json; charset=utf-8",
        value.to_string(),
    )
}
fn error(status: StatusCode) -> Reply {
    response(
        status,
        "text/plain; charset=utf-8",
        status.canonical_reason().unwrap_or("Request failed"),
    )
}

pub(super) async fn serve(
    bridge: Arc<Bridge>,
    request: Request<Incoming>,
) -> Result<Reply, Infallible> {
    Ok(route(&bridge, request).await)
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        None
    } else {
        Some(value)
    }
}

async fn route(bridge: &Bridge, request: Request<Incoming>) -> Reply {
    let headers = request.headers();
    if !single_header(headers, "host").is_some_and(|host| bridge.host_allowed(host))
        || request.uri().scheme().is_some()
        || request.uri().authority().is_some()
        || request.uri().query().is_some()
    {
        return error(StatusCode::BAD_REQUEST);
    }
    let path = request.uri().path();
    let method = request.method().as_str();
    match (method, path) {
        ("GET", "/") => {
            return response(
                StatusCode::OK,
                "text/html; charset=utf-8",
                include_str!("client.html"),
            )
        }
        ("GET", "/remote.js") => {
            return response(
                StatusCode::OK,
                "text/javascript; charset=utf-8",
                include_str!("client.js"),
            )
        }
        ("GET", "/remote.css") => {
            return response(
                StatusCode::OK,
                "text/css; charset=utf-8",
                include_str!("client.css"),
            )
        }
        ("GET", "/api/history") | ("POST", "/api/ask") => {}
        _ => return error(StatusCode::NOT_FOUND),
    }
    if headers.contains_key("origin")
        && !single_header(headers, "origin").is_some_and(|o| bridge.origin_allowed(o))
        || single_header(headers, "sec-fetch-site") == Some("cross-site")
    {
        return error(StatusCode::FORBIDDEN);
    }
    let token = single_header(headers, "authorization")
        .and_then(|s| s.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !bool::from(token.as_bytes().ct_eq(bridge.token.as_bytes())) {
        return error(StatusCode::UNAUTHORIZED);
    }
    if method == "POST" {
        if single_header(headers, "content-type") != Some("application/json") {
            return error(StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
        return bridge.ask(request.into_body()).await;
    }
    let ledger = bridge.questions.lock().await;
    let is_private = bridge.private_text();
    let Ok(history) = bridge.history(&is_private).await else {
        return error(StatusCode::SERVICE_UNAVAILABLE);
    };
    let remote: Vec<_> = ledger
        .turns
        .iter()
        .map(|t| t.visible(&is_private))
        .collect();
    let project = safe_text(&bridge.scope.project_name, 512, &is_private);
    json_response(
        json!({"project":project,"session_id":bridge.scope.session_id,
        "allow_questions":bridge.questions_allowed().await,"history":history,"remote":remote}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_remote_turn_is_redacted_again_when_credentials_change() {
        let stored = Turn {
            user: "ordinary question".into(),
            answer: "previously public fixture text".into(),
        };
        assert_eq!(stored.visible(&|_| false).answer, stored.answer);
        let visible = stored.visible(&|text| text.contains("fixture text"));
        assert_eq!(visible.user, stored.user);
        assert_eq!(visible.answer, "（内容含凭据，已隐藏）");
    }
}
