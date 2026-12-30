use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{FromRequest, FromRequestParts};
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use serde::Serialize;
use serde_json::Value;
use utoipa::ToSchema;

/// API 오류. 응답 본문은 `{ "code": "...", "message": "...", "details": {...} }`이다(설계 4절).
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub details: Option<Value>,
    /// `Retry-After` 헤더로 보낼 초(429)
    pub retry_after: Option<u64>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            details: None,
            retry_after: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", message)
    }

    /// 같은 상태로 오류 종류만 바꾼다.
    pub fn with_code(mut self, code: &'static str) -> Self {
        self.code = code;
        self
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        )
    }

    pub fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", "permission denied")
    }

    /// 자세한 내용은 로그에만 남기고 클라이언트에는 드러내지 않는다.
    pub fn internal(e: impl std::fmt::Display) -> Self {
        tracing::error!(error = %e, "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        )
    }
}

/// 오류 응답 본문
#[derive(Debug, Serialize, ToSchema)]
pub struct ErrorBody {
    /// 기계가 읽는 오류 종류. 예: `not_found`, `revision_mismatch`, `cluster_no_quorum`
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorBody {
            code: self.code.to_string(),
            message: self.message,
            details: self.details,
        };
        let mut response = (self.status, axum::Json(body)).into_response();
        if let Some(secs) = self.retry_after {
            response
                .headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from(secs));
        }
        response
    }
}

impl From<ClusterError> for ApiError {
    fn from(e: ClusterError) -> Self {
        match e {
            ClusterError::Rejected(r) => {
                let message = r.to_string();
                match r {
                    Rejection::AlreadyExists { .. } => {
                        ApiError::conflict("already_exists", message)
                    }
                    Rejection::NameTaken { .. } => ApiError::conflict("name_taken", message),
                    Rejection::NotFound { .. } => ApiError::not_found(message),
                    Rejection::RevisionMismatch { .. } => ApiError::new(
                        StatusCode::PRECONDITION_FAILED,
                        "revision_mismatch",
                        message,
                    ),
                    // 배타 값: VM의 MAC·볼륨·SDN NIC 주소, 스냅샷의 VM 안 이름, 계획 66 라우팅 키
                    Rejection::InUse { field, .. } => ApiError::conflict(
                        match field.as_str() {
                            "mac" => "mac_in_use",
                            "ip" => "ip_in_use",
                            "name" => "name_taken",
                            // 계획 66: 같은 physnet·VLAN, 다른 라우터의 인터페이스인 네트워크, 유동 IP가 붙은 NIC
                            "physnet" => "physnet_conflict",
                            "router-net" => "network_in_use",
                            "fip-nic" => "fip_in_use",
                            // 계획 107: 같은 VNI의 VXLAN 네트워크, 같은 뒷받침의 영역
                            "vni" => "vni_in_use",
                            "usb" => "usb_in_use",
                            "zone-backing" => "zone_backing_in_use",
                            // 계획 67: 같은 원본·VM·다리 대상의 끝나지 않은 옮기기(리뷰 1 I1)
                            "migration-source" | "migration-vm" | "migration-target" => {
                                "migration_overlap"
                            }
                            // 계획 68: 같은 백업 풀·S3 버킷/접두사의 다른 저장소
                            "backup-store-target" => "store_target_in_use",
                            // 계획 72: 같은 원본 VM의 끝나지 않은 이전 항목
                            "vmware-vm" => "vm_in_migration",
                            // 계획 76: 같은 복구 계획의 도는 실행
                            "dr-run" => orbivisor_types::dr::ERR_RUN_ACTIVE,
                            // 계획 108: 같은 백업의 도는 복구 시험
                            "recovery-check-backup" => orbivisor_types::recovery_check::ERR_BUSY,
                            // 계획 194: 붙인 VM이 있는 공유 폴더
                            "share" => "share_in_use",
                            _ => "volume_in_use",
                        },
                        message,
                    ),
                    // 리스 갱신만 받는 거부라 API 요청에서는 나오지 않는다.
                    Rejection::Fenced { .. } => ApiError::conflict("node_fenced", message),
                    Rejection::FolderCycle { .. } => ApiError::conflict("folder_cycle", message),
                    Rejection::FolderTooDeep { .. } => {
                        ApiError::conflict("folder_too_deep", message)
                    }
                    Rejection::FolderNotEmpty { .. } => {
                        ApiError::conflict("folder_not_empty", message)
                    }
                    Rejection::QuotaExceeded {
                        folder,
                        dimension,
                        limit,
                        used,
                    } => crate::quota::exceeded(folder, dimension, limit, used, message),
                    Rejection::ShareGone { .. } => ApiError::conflict("share_gone", message),
                    // 노드 자원 장부(계획 64 §9): 그 노드에 전용 CPU·hugepages 자리가 없다.
                    Rejection::HostResourcesExceeded {
                        node,
                        resource,
                        limit,
                        used,
                    } => {
                        let mut e = ApiError::conflict("no_capacity", message);
                        e.details = Some(serde_json::json!({
                            "node": node,
                            "resource": resource,
                            "limit": limit,
                            "used": used,
                        }));
                        e
                    }
                }
            }
            ClusterError::Timeout | ClusterError::Unreachable(_) => ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "cluster_no_quorum",
                "the cluster has no quorum; the change may still be applied later",
            ),
            ClusterError::NotLeader {
                leader_id,
                leader_addr,
            } => {
                let mut e = ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "not_leader",
                    "this node is not the cluster leader",
                );
                e.details = Some(serde_json::json!({
                    "leader_id": leader_id.map(|id| id.0),
                    "leader_addr": leader_addr,
                }));
                e
            }
            e @ ClusterError::SecretsLocked => ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "secrets_locked",
                e.to_string(),
            ),
            other => ApiError::internal(other),
        }
    }
}

impl From<JsonRejection> for ApiError {
    fn from(e: JsonRejection) -> Self {
        ApiError::bad_request(e.body_text())
    }
}

impl From<WebSocketUpgradeRejection> for ApiError {
    fn from(e: WebSocketUpgradeRejection) -> Self {
        ApiError::bad_request(e.body_text())
    }
}

impl From<QueryRejection> for ApiError {
    fn from(e: QueryRejection) -> Self {
        ApiError::bad_request(e.body_text())
    }
}

/// 본문 오류도 API 오류 형식으로 돌려주는 JSON 추출기·응답.
#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(ApiError))]
pub struct Json<T>(pub T);

/// 본문이 없어도 되는 요청(`Option<Json<T>>`). `Content-Type`이 없으면 `None`이다.
impl<T, S> axum::extract::OptionalFromRequest<S> for Json<T>
where
    T: serde::de::DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(
        req: axum::extract::Request,
        state: &S,
    ) -> Result<Option<Self>, ApiError> {
        let body =
            <axum::Json<T> as axum::extract::OptionalFromRequest<S>>::from_request(req, state)
                .await?;
        Ok(body.map(|axum::Json(value)| Json(value)))
    }
}

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        axum::Json(self.0).into_response()
    }
}

/// 쿼리 오류도 API 오류 형식으로 돌려주는 추출기.
#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(ApiError))]
pub struct Query<T>(pub T);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_used_by_another_vm_are_conflicts() {
        let e = ApiError::from(ClusterError::Rejected(Rejection::InUse {
            kind: orbivisor_types::resource::Kind::Vm,
            field: "mac".into(),
            value: "52:54:00:00:00:01".into(),
            holder: uuid::Uuid::nil(),
        }));
        assert_eq!(e.status, StatusCode::CONFLICT);
        assert_eq!(e.code, "mac_in_use");
        assert!(e.message.contains("52:54:00:00:00:01"));
        let e = ApiError::from(ClusterError::Rejected(Rejection::InUse {
            kind: orbivisor_types::resource::Kind::Vm,
            field: "ip".into(),
            value: "tenant-a/10.0.0.5".into(),
            holder: uuid::Uuid::nil(),
        }));
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "ip_in_use"));
        // 끝나지 않은 옮기기의 원본·VM·다리 대상 겹침(리뷰 1 I1)
        for field in ["migration-source", "migration-vm", "migration-target"] {
            let e = ApiError::from(ClusterError::Rejected(Rejection::InUse {
                kind: orbivisor_types::resource::Kind::NetworkMigration,
                field: field.into(),
                value: "t-lan".into(),
                holder: uuid::Uuid::nil(),
            }));
            assert_eq!(
                (e.status, e.code),
                (StatusCode::CONFLICT, "migration_overlap")
            );
        }
    }

    #[test]
    fn a_source_vm_in_another_migration_is_a_conflict() {
        let e = ApiError::from(ClusterError::Rejected(Rejection::InUse {
            kind: orbivisor_types::resource::Kind::VmwareVm,
            field: "vmware-vm".into(),
            value: "5003-aa".into(),
            holder: uuid::Uuid::nil(),
        }));
        assert_eq!(
            (e.status, e.code),
            (StatusCode::CONFLICT, "vm_in_migration")
        );
    }

    #[test]
    fn folder_rejections_are_conflicts() {
        let id = uuid::Uuid::nil();
        for (r, code) in [
            (Rejection::FolderCycle { id, parent: id }, "folder_cycle"),
            (
                Rejection::FolderTooDeep { id, depth: 17 },
                "folder_too_deep",
            ),
            (Rejection::FolderNotEmpty { id }, "folder_not_empty"),
        ] {
            let e = ApiError::from(ClusterError::Rejected(r));
            assert_eq!(e.status, StatusCode::CONFLICT);
            assert_eq!(e.code, code);
        }
        // 할당량은 409 `quota_exceeded`이고 `details`에 폴더·차원·상한·사용량을 싣는다.
        let e = ApiError::from(ClusterError::Rejected(Rejection::QuotaExceeded {
            folder: id,
            dimension: orbivisor_types::quota::QuotaDimension::Vcpus,
            limit: 32,
            used: 34,
        }));
        assert_eq!(e.status, StatusCode::CONFLICT);
        assert_eq!(e.code, "quota_exceeded");
        assert_eq!(e.message, format!("folder {id} would use 34 of 32 vCPUs"));
        assert_eq!(
            e.details,
            Some(serde_json::json!({"folder": id, "dimension": "vcpus", "limit": 32, "used": 34}))
        );
        // 형제 이름 겹침은 이름 겹침과 같다.
        let e = ApiError::from(ClusterError::Rejected(Rejection::InUse {
            kind: orbivisor_types::resource::Kind::Folder,
            field: "name".into(),
            value: "root-vm/prod".into(),
            holder: id,
        }));
        assert_eq!(e.code, "name_taken");
    }

    #[test]
    fn snapshot_name_in_its_vm_is_taken() {
        let e = ApiError::from(ClusterError::Rejected(Rejection::InUse {
            kind: orbivisor_types::resource::Kind::Snapshot,
            field: "name".into(),
            value: "0190/before".into(),
            holder: uuid::Uuid::nil(),
        }));
        assert_eq!(e.status, StatusCode::CONFLICT);
        assert_eq!(e.code, "name_taken");
    }

    #[test]
    fn internal_error_hides_details() {
        let e = ApiError::internal("disk /var/lib/orbivisor is full");
        assert_eq!(e.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(e.message, "internal error");
    }
}
