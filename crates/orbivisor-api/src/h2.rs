//! HTTP/2 앞 손질(계획 100-1). API는 ALPN으로 h2를 알리고(`orbivisor_peer::tls`), `axum::serve`는 h2 확장 CONNECT
//! (RFC 8441)를 알린다. 그러면 두 가지가 HTTP/1.1과 다르다:
//!
//! - h2 요청에는 `Host` 머리가 없고 `:authority`(요청 URI)에 있다. 같은 출처 확인·패스키 RP·OIDC 되돌아올 주소·믿는 프록시
//!   처리가 `Host`를 읽으므로 없으면 URI의 authority로 채운다.
//! - 브라우저는 h2 위 WebSocket을 `CONNECT` + `:protocol websocket`으로 연다. 라우트·권한 규칙·감사·쓰기 확인은 모두
//!   WebSocket을 `GET`(+ `Upgrade: websocket`)으로 본다. 그래서 라우팅 전에 `GET`과 그 머리로 바꾸고, axum의
//!   `WebSocketUpgrade`(h2에서는 `CONNECT`를 요구)를 꺼내는 [`WsUpgrade`]만 잠깐 `CONNECT`로 되돌린다.

use std::convert::Infallible;

use axum::Router;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{FromRequestParts, Request};
use axum::http::header::{HOST, UPGRADE};
use axum::http::request::Parts;
use axum::http::{HeaderValue, Method, Version};
use axum::middleware::{self, Next};
use axum::response::Response;

/// 라우팅 전에 `GET`으로 바꾼 h2 WebSocket 요청 표시
#[derive(Clone, Copy)]
struct WasConnect;

/// `app`을 h2 요청도 받게 감싼다. `into_make_service…` 바로 앞에 한 번 쓴다(웹 UI를 합친 뒤).
pub fn h2_compatible(app: Router) -> Router {
    // 바깥 라우터는 fallback 하나뿐이라 그 `layer`는 안쪽 라우팅 전에 돈다.
    Router::new()
        .fallback_service(app)
        .layer(middleware::from_fn(before_routing))
}

async fn before_routing(mut req: Request, next: Next) -> Response {
    if req.version() == Version::HTTP_2 {
        if !req.headers().contains_key(HOST)
            && let Some(value) = req
                .uri()
                .authority()
                .and_then(|a| HeaderValue::from_str(a.as_str()).ok())
        {
            req.headers_mut().insert(HOST, value);
        }
        if req.method() == Method::CONNECT
            && req
                .extensions()
                .get::<hyper::ext::Protocol>()
                .is_some_and(|p| p.as_str().eq_ignore_ascii_case("websocket"))
        {
            *req.method_mut() = Method::GET;
            req.headers_mut()
                .insert(UPGRADE, HeaderValue::from_static("websocket"));
            req.extensions_mut().insert(WasConnect);
        }
    }
    next.run(req).await
}

/// `Result<WebSocketUpgrade, WebSocketUpgradeRejection>`을 꺼내되 h2 WebSocket이면 그동안만 메서드를 `CONNECT`로 둔다.
pub(crate) struct WsUpgrade(pub Result<WebSocketUpgrade, WebSocketUpgradeRejection>);

impl<S: Send + Sync> FromRequestParts<S> for WsUpgrade {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let h2 = parts.extensions.get::<WasConnect>().is_some();
        if h2 {
            parts.method = Method::CONNECT;
        }
        let ws = WebSocketUpgrade::from_request_parts(parts, state).await;
        if h2 {
            parts.method = Method::GET;
        }
        Ok(Self(ws))
    }
}
