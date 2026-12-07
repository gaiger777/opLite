//! 프로세스 안의 가짜 Redfish BMC(127.0.0.1, 계획 51 펜싱 시험에서 옮김 — 계획 93 §17.1). `admin:pw`만 받고(아니면 401)
//! 부름을 기록한다. `Systems/{id}`(`PowerState`, 허용 값을 주면 `Actions.#ComputerSystem.Reset`의
//! `ResetType@Redfish.AllowableValues`), `Systems/{id}/Actions/ComputerSystem.Reset`(`ForceOff`는 끄고 `On`·`PushPowerButton`은
//! 켜며 켜기 고리를 부른다 — 허용 값 밖은 400), `Chassis/1/Power`(옛 `PowerControl`)·`Chassis/1/EnvironmentMetrics`(새 —
//! `watts`가 있을 때만).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use serde_json::{Value, json};

/// 켜기 고리
pub type OnHook = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Default)]
pub struct Bmc {
    pub systems: Arc<AtomicUsize>,
    pub off: Arc<AtomicBool>,
    /// `Reset`의 (시스템 id, 본문)
    pub resets: Arc<Mutex<Vec<(String, Value)>>>,
    pub slow: Arc<AtomicBool>,
    /// `Reset`에 409로 답하고 바꾸지 않는다(이미 꺼진 노드에 409를 주는 BMC).
    pub refuse: Arc<AtomicBool>,
    /// `Systems`의 멤버가 다른 출처(포트)를 가리킨다.
    pub foreign: Arc<AtomicBool>,
    /// 시스템 리소스가 1 MiB를 넘는 본문(1), JSON이 아닌 200(2)
    pub odd_body: Arc<AtomicUsize>,
    /// `ResetType@Redfish.AllowableValues`(없으면 목록을 내지 않고 무엇이든 받는다)
    pub allowed: Arc<Mutex<Option<Vec<String>>>>,
    /// 전력(W) — 있으면 `Chassis/1/Power`·`EnvironmentMetrics`가 답한다.
    pub watts: Arc<Mutex<Option<f64>>>,
    /// 받은 요청(`GET /redfish/v1/Systems/1`)
    pub calls: Arc<Mutex<Vec<String>>>,
    /// `On`·`PushPowerButton`으로 켤 때 부른다(여러 데몬 시험 — 데몬 다시 띄우기).
    pub on_hook: Arc<Mutex<Option<OnHook>>>,
}

impl Bmc {
    pub async fn start(systems: usize) -> (Bmc, String) {
        let bmc = Bmc::default();
        bmc.systems.store(systems, Ordering::SeqCst);
        let app = axum::Router::new()
            .route("/redfish/v1/Systems", get(list))
            .route("/redfish/v1/Systems/{id}", get(system))
            .route(
                "/redfish/v1/Systems/{id}/Actions/ComputerSystem.Reset",
                post(reset),
            )
            .route("/redfish/v1/Chassis/1/Power", get(power))
            .route("/redfish/v1/Chassis/1/EnvironmentMetrics", get(environment))
            .with_state(bmc.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (bmc, url)
    }

    /// 켜기 종류 가운데 받는 것만 둔다.
    pub fn allow(&self, values: &[&str]) {
        *self.allowed.lock().unwrap() = Some(values.iter().map(|v| v.to_string()).collect());
    }

    /// `Reset`의 `ResetType`들
    pub fn reset_types(&self) -> Vec<String> {
        self.resets
            .lock()
            .unwrap()
            .iter()
            .map(|(_, b)| b["ResetType"].as_str().unwrap_or("").to_string())
            .collect()
    }

    async fn check(&self, headers: &HeaderMap, call: String) -> Result<(), StatusCode> {
        self.calls.lock().unwrap().push(call);
        if self.slow.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let expected = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("admin:pw")
        );
        if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(&expected) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        Ok(())
    }
}

async fn list(State(bmc): State<Bmc>, headers: HeaderMap) -> Response {
    if let Err(s) = bmc.check(&headers, "GET /redfish/v1/Systems".into()).await {
        return s.into_response();
    }
    let prefix = if bmc.foreign.load(Ordering::SeqCst) {
        "http://127.0.0.1:9"
    } else {
        ""
    };
    let members: Vec<Value> = (1..=bmc.systems.load(Ordering::SeqCst))
        .map(|i| json!({ "@odata.id": format!("{prefix}/redfish/v1/Systems/{i}") }))
        .collect();
    axum::Json(json!({ "Members": members })).into_response()
}

async fn system(
    State(bmc): State<Bmc>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(s) = bmc
        .check(&headers, format!("GET /redfish/v1/Systems/{id}"))
        .await
    {
        return s.into_response();
    }
    match bmc.odd_body.load(Ordering::SeqCst) {
        1 => {
            return format!(
                "{{\"PowerState\":\"On\",\"Pad\":\"{}\"}}",
                "x".repeat(2 << 20)
            )
            .into_response();
        }
        2 => return "<html>login</html>".into_response(),
        _ => {}
    }
    let state = if bmc.off.load(Ordering::SeqCst) {
        "Off"
    } else {
        "On"
    };
    let mut body = json!({ "PowerState": state });
    if let Some(allowed) = bmc.allowed.lock().unwrap().clone() {
        body["Actions"] = json!({ "#ComputerSystem.Reset": {
            "target": format!("/redfish/v1/Systems/{id}/Actions/ComputerSystem.Reset"),
            "ResetType@Redfish.AllowableValues": allowed,
        } });
    }
    axum::Json(body).into_response()
}

async fn reset(
    State(bmc): State<Bmc>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    let path = format!("POST /redfish/v1/Systems/{id}/Actions/ComputerSystem.Reset");
    if let Err(s) = bmc.check(&headers, path).await {
        return s.into_response();
    }
    if bmc.refuse.load(Ordering::SeqCst) {
        return StatusCode::CONFLICT.into_response();
    }
    let kind = body["ResetType"].as_str().unwrap_or("").to_string();
    if let Some(allowed) = bmc.allowed.lock().unwrap().as_ref()
        && !allowed.contains(&kind)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    bmc.resets.lock().unwrap().push((id, body));
    match kind.as_str() {
        "On" | "PushPowerButton" => {
            bmc.off.store(false, Ordering::SeqCst);
            let hook = bmc.on_hook.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        _ => bmc.off.store(true, Ordering::SeqCst),
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn power(State(bmc): State<Bmc>, headers: HeaderMap) -> Response {
    if let Err(s) = bmc
        .check(&headers, "GET /redfish/v1/Chassis/1/Power".into())
        .await
    {
        return s.into_response();
    }
    match *bmc.watts.lock().unwrap() {
        Some(w) => {
            axum::Json(json!({ "PowerControl": [{ "PowerConsumedWatts": w }] })).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn environment(State(bmc): State<Bmc>, headers: HeaderMap) -> Response {
    if let Err(s) = bmc
        .check(
            &headers,
            "GET /redfish/v1/Chassis/1/EnvironmentMetrics".into(),
        )
        .await
    {
        return s.into_response();
    }
    match *bmc.watts.lock().unwrap() {
        Some(w) => axum::Json(json!({ "PowerWatts": { "Reading": w } })).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
