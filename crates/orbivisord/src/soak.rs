//! 장시간 측정 시험의 고리(계획 79, `soak-it` 빌드에만). 제어 소켓에 경로 하나를 더한다.
//!
//! - `GET /v1/test/runtime`: 실행기별 살아 있는 tokio 작업 수 `{"tasks": {"core": n, "api": n, "work": n}}`.
//!   새는 작업(끝나지 않고 쌓이는 spawn)을 시간에 따른 기울기로 찾는다.

use std::sync::OnceLock;

use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::runtime::Handles;

static RUNTIMES: OnceLock<Handles> = OnceLock::new();

/// 실행기를 만든 뒤 한 번 부른다.
pub fn install(rt: Handles) {
    assert!(
        RUNTIMES.set(rt).is_ok(),
        "the soak hooks are already installed"
    );
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route("/v1/test/runtime", get(runtime))
}

async fn runtime() -> Json<Value> {
    let tasks = RUNTIMES.get().map(|rt| {
        let alive = |h: &tokio::runtime::Handle| h.metrics().num_alive_tasks();
        json!({ "core": alive(&rt.core), "api": alive(&rt.api), "work": alive(&rt.work) })
    });
    Json(json!({ "tasks": tasks }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실행기를 알리기 전에는 작업 수가 없다(`null`). 알린 뒤에는 실행기 셋의 수를 준다.
    #[test]
    fn runtime_reports_the_alive_tasks_of_the_three_runtimes() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let Json(before) = rt.block_on(runtime());
        assert_eq!(before, json!({ "tasks": null }));
        let h = rt.handle().clone();
        install(Handles {
            core: h.clone(),
            api: h.clone(),
            work: h,
        });
        let Json(after) = rt.block_on(runtime());
        for name in ["core", "api", "work"] {
            assert!(after["tasks"][name].is_u64(), "{after}");
        }
    }
}
