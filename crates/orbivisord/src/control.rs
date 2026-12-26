//! 로컬 제어 소켓. `oplctl cluster init|join|leave`가 이 노드의 opld에 요청한다. 소켓은 opld를
//! 실행한 사용자만 쓸 수 있으므로(0600) 따로 인증하지 않는다.

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::bail;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use uuid::Uuid;

pub type Reply = oneshot::Sender<Result<Value, ControlError>>;

/// 제어 요청. 노드의 상태를 바꾸므로 main 루프가 하나씩 처리한다.
pub enum Request {
    /// `sdn`: SDN을 켜고 만들지(계획 92 §4.2 — 칸이 없으면 끔, 새 `orbivisorctl`은 늘 보낸다)
    Init {
        cluster_name: String,
        sdn: Option<bool>,
        /// CA 키를 복구 코드로 잠그고 만든다(계획 171). 답에 `recovery_code`가 한 번 있다.
        lock_ca: bool,
        reply: Reply,
    },
    Join {
        url: String,
        reply: Reply,
    },
    Leave {
        reply: Reply,
    },
    /// 연속 로그인 실패로 잠긴 로컬 사용자를 푼다(계획 127 — API에 들어갈 관리자가 모두 잠겼을 때 노드 root로)
    UnlockUser {
        name: String,
        reply: Reply,
    },
}

#[derive(Debug)]
pub struct ControlError {
    pub status: StatusCode,
    pub message: String,
    /// 기계가 읽는 까닭(API 오류의 `code`와 같은 이름). 있을 때만 본문에 쓴다.
    pub code: Option<&'static str>,
}

impl ControlError {
    /// 노드의 지금 상태에서는 할 수 없는 요청
    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
            code: None,
        }
    }

    /// 실패한 요청. 떠나기가 지금 상태로 거절됐으면([`LeaveConflict`](crate::member::LeaveConflict)) 409와 그 `code`다.
    pub fn failed(e: anyhow::Error) -> Self {
        if let Some(c) = e.downcast_ref::<crate::member::LeaveConflict>() {
            return Self {
                status: StatusCode::CONFLICT,
                message: c.message.clone(),
                code: Some(c.code),
            };
        }
        Self {
            status: StatusCode::BAD_REQUEST,
            message: format!("{e:#}"),
            code: None,
        }
    }
}

/// `GET /v1/status`의 내용
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub node: Uuid,
    pub name: String,
    /// `uninitialized` | `member`
    pub state: &'static str,
    pub cluster: Option<String>,
}

#[derive(Clone)]
struct Ctx {
    requests: mpsc::Sender<Request>,
    status: Arc<Mutex<Status>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InitBody {
    cluster_name: String,
    #[serde(default)]
    sdn: Option<bool>,
    /// 없으면 잠그지 않는다: 복구 코드를 보일 줄 모르는 옛 `orbivisorctl`이다.
    #[serde(default)]
    lock_ca: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JoinBody {
    url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnlockBody {
    name: String,
}

type Answer = Result<Json<Value>, (StatusCode, Json<Value>)>;

async fn ask(ctx: &Ctx, make: impl FnOnce(Reply) -> Request) -> Answer {
    let (reply, rx) = oneshot::channel();
    let gone = || {
        let body = json!({ "message": "orbivisord is shutting down" });
        (StatusCode::SERVICE_UNAVAILABLE, Json(body))
    };
    ctx.requests.send(make(reply)).await.map_err(|_| gone())?;
    match rx.await.map_err(|_| gone())? {
        Ok(v) => Ok(Json(v)),
        Err(e) => {
            let mut body = json!({ "message": e.message });
            if let Some(code) = e.code {
                body["code"] = json!(code);
            }
            Err((e.status, Json(body)))
        }
    }
}

fn router(ctx: Ctx) -> Router {
    let router = Router::new()
        .route(
            "/v1/status",
            get(|State(ctx): State<Ctx>| async move {
                Json(serde_json::to_value(ctx.status.lock().unwrap().clone()).unwrap())
            }),
        )
        .route(
            "/v1/init",
            post(
                |State(ctx): State<Ctx>, Json(b): Json<InitBody>| async move {
                    ask(&ctx, |reply| Request::Init {
                        cluster_name: b.cluster_name,
                        sdn: b.sdn,
                        lock_ca: b.lock_ca,
                        reply,
                    })
                    .await
                },
            ),
        )
        .route(
            "/v1/join",
            post(
                |State(ctx): State<Ctx>, Json(b): Json<JoinBody>| async move {
                    ask(&ctx, |reply| Request::Join { url: b.url, reply }).await
                },
            ),
        )
        .route(
            "/v1/leave",
            post(|State(ctx): State<Ctx>| async move {
                ask(&ctx, |reply| Request::Leave { reply }).await
            }),
        )
        .route(
            "/v1/unlock-user",
            post(
                |State(ctx): State<Ctx>, Json(b): Json<UnlockBody>| async move {
                    ask(&ctx, |reply| Request::UnlockUser {
                        name: b.name,
                        reply,
                    })
                    .await
                },
            ),
        );
    #[cfg(feature = "starve-it")]
    let router = router.merge(crate::starve::routes());
    #[cfg(feature = "ha-it")]
    let router = router.merge(crate::fault::routes());
    #[cfg(feature = "chaos-it")]
    let router = router.merge(crate::chaos::routes());
    #[cfg(feature = "soak-it")]
    let router = router.merge(crate::soak::routes());
    #[cfg(feature = "cpu-it")]
    let router = router.merge(crate::cpu_hook::routes());
    router.with_state(ctx)
}

/// 제어 소켓을 연다. 다른 opld가 이미 쓰고 있으면 실패한다. 이전 opld가 남긴 소켓 파일은 지운다.
/// 권한을 바꾸기 전에 다른 사용자가 연결하지 못하도록, 옆에 만든 주인만 들어갈 수 있는(0700) 임시
/// 디렉터리에서 소켓을 묶고 0600으로 바꾼 뒤 제자리로 옮긴다.
pub async fn serve(
    path: &Path,
    requests: mpsc::Sender<Request>,
    status: Arc<Mutex<Status>>,
) -> anyhow::Result<JoinHandle<()>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if path.exists() {
        if tokio::net::UnixStream::connect(path).await.is_ok() {
            bail!(
                "{} is in use; is another orbivisord running?",
                path.display()
            );
        }
        std::fs::remove_file(path)?;
    }
    // 유닉스 소켓 경로 길이 제한(104바이트) 때문에 임시 경로를 짧게 둔다.
    let tmp = path
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!(".opl{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::DirBuilder::new().mode(0o700).create(&tmp)?;
    let bound = (|| {
        let sock = tmp.join("s");
        let listener = UnixListener::bind(&sock)?;
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&sock, path)?;
        std::io::Result::Ok(listener)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    let listener = bound?;
    let app = router(Ctx { requests, status });
    Ok(tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!(error = %e, "control socket stopped");
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 계획 92 §4.2: `sdn` 칸이 없는 요청(옛 CLI·시험)은 끔(None), 새 CLI는 늘 보낸다.
    #[test]
    fn init_body_sdn_is_optional() {
        let b: InitBody = serde_json::from_str(r#"{"cluster_name":"c"}"#).unwrap();
        assert_eq!((b.cluster_name.as_str(), b.sdn), ("c", None));
        let b: InitBody = serde_json::from_str(r#"{"cluster_name":"c","sdn":true}"#).unwrap();
        assert_eq!(b.sdn, Some(true));
        assert!(serde_json::from_str::<InitBody>(r#"{"cluster_name":"c","x":1}"#).is_err());
    }

    /// 리뷰 2 N-1: 지금 상태로 거절한 떠나기는 409와 `code`, 그 밖의 실패는 400이다.
    #[test]
    fn leave_conflicts_carry_their_code() {
        let e = ControlError::failed(anyhow::Error::new(crate::member::LeaveConflict {
            code: "sdn_central_on_node",
            message: "this node is an OVN central".into(),
        }));
        assert_eq!(e.status, StatusCode::CONFLICT);
        assert_eq!(e.code, Some("sdn_central_on_node"));
        assert_eq!(e.message, "this node is an OVN central");
        let e = ControlError::failed(anyhow::anyhow!("VM \"a\" is still assigned"));
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert_eq!(e.code, None);
    }
}
