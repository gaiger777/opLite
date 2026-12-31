//! 경로표(계획 62 설계 §8): API의 모든 (메서드, 경로)가 요구하는 권한과 그 대상. 미들웨어 [`layer`]가 이 표대로
//! 핸들러보다 먼저 확인한다(경로의 객체를 찾아 읽을 수 없으면 404, 읽을 수 있으나 권한이 없으면 403). 표에 없는 경로는
//! 거절한다(403). OpenAPI의 모든 경로가 표에 있는지 시험이 본다.
//!
//! 본문의 대상(만들기의 폴더·풀·네트워크 등)과 목록 거르기는 핸들러가 하고, 표는 그 경로를 [`Rule::Handler`]·
//! [`Rule::List`]로 적는다.

use std::sync::Arc;

use axum::extract::{FromRequestParts, MatchedPath, RawPathParams, Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::Cluster;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::bucket::BucketSpec;
use orbivisor_types::floating_ip::FloatingIpSpec;
use orbivisor_types::folder::FolderSpec;
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::network_migration::NetworkMigrationSpec;
use orbivisor_types::ransomware::RansomwareIncidentSpec;
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::router::RouterSpec;
use orbivisor_types::share::ShareSpec;
use orbivisor_types::storage::{StoragePoolSpec, VolumeSnapshotSpec, VolumeSpec};
use orbivisor_types::task::TaskSpec;
use orbivisor_types::tls_certificate::TlsCertificateSpec;
use orbivisor_types::vm::VmSpec;
use orbivisor_types::vm_export::VmExportSpec;
use orbivisor_types::vm_import::VmImportSpec;

use crate::auth::Principal;
use crate::authz::{Found, Owned, Owners};
use crate::error::ApiError;
use crate::resources::lookup;
use crate::state::AppState;

/// 경로의 첫 인자(`{key}`·`{id}`)가 가리키는 객체의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Obj {
    Vm,
    Volume,
    Backup,
    VmImport,
    Network,
    StoragePool,
    Task,
    Folder,
    Router,
    FloatingIp,
    LoadBalancer,
    NetworkMigration,
    TlsCertificate,
    /// 공유 폴더(계획 194 2부 — 스토리지 폴더)
    SharedFolder,
    /// S3 버킷(계획 195 2부 — 스토리지 폴더)
    S3Bucket,
    /// VM 내보내기(계획 72) — 내보낸 VM이 주인
    Export,
    /// 랜섬웨어 사건(계획 203) — 그 VM이 주인
    RansomwareIncident,
    /// 볼륨 스냅샷(계획 88) — 그 볼륨의 풀이 주인
    VolumeSnapshot,
    /// 노드·노드 그룹(계획 101 — 호스트 폴더)
    Node,
    NodeGroup,
    /// 보안 그룹(계획 102-3 — 네트워크 폴더·공간, 루트면 공용)
    SecurityGroup,
}

/// 경로가 요구하는 것
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    /// 인증 없이(로그인·OIDC·합류·버전·헬스 — 핸들러가 따로 본다)
    Public,
    /// 인증만. 핸들러가 자기 것(토큰·whoami)이거나 본문의 대상(만들기의 폴더·풀·네트워크)을 확인한다.
    Handler,
    /// 인증만. 핸들러가 볼 수 있는 것만 돌려준다(목록 거르기).
    List,
    /// 루트(클러스터 객체)의 권한
    Root(Privilege),
    /// 경로 객체를 볼 권한(객체는 `system.read`, 객체 없는 Task는 `cluster.read`)
    Read(Obj),
    /// 경로 객체의 권한
    Object(Obj, Privilege),
    /// 경로의 영역에 등록된 SCIM 토큰(계획 193). 사용자도 API 토큰도 받지 않는다.
    Scim,
}

use Obj::*;
use Privilege::*;
use Rule::*;

/// (메서드, `/api/v1` 아래 경로 템플릿, 규칙). `*`은 모든 메서드다(문서에 넣지 않는 원격 중계).
pub(crate) const ROUTES: &[(&str, &str, Rule)] = &[
    // 인증
    ("POST", "/auth/login", Public),
    ("POST", "/auth/logout", Public),
    ("GET", "/auth/oidc/callback", Public),
    ("GET", "/auth/oidc/{realm}/start", Public),
    ("GET", "/auth/saml/{realm}/start", Public),
    ("GET", "/auth/saml/{realm}/metadata", Public),
    ("POST", "/auth/saml/{realm}/acs", Public),
    ("GET", "/auth/realms", Public),
    // 로그인 경고문(계획 127)은 로그인 전에 읽는다. 정책은 로그인한 누구나(비밀번호 바꾸기 화면).
    ("GET", "/auth/login-notice", Public),
    ("GET", "/auth/password-policy", Handler),
    ("GET", "/auth/whoami", Handler),
    // 자기 화면 설정(계획 161): 핸들러가 본인 것만 다루고 토큰을 거절한다.
    ("GET", "/auth/preferences", Handler),
    ("PATCH", "/auth/preferences", Handler),
    ("POST", "/auth/tokens/self/rotate", Handler),
    // 2단계 인증(계획 62). 대기 세션이 쓰는 경로는 미들웨어가 인증하지 않고(`Public`) 핸들러의 추출기가 본다:
    // 둘째 단계는 대기 세션만(`PendingPrincipal`), 상태·등록은 정식 세션·토큰 또는 강제 등록 중인 대기 세션(`Enroller`).
    ("POST", "/auth/login/second-factor", Public),
    ("GET", "/auth/2fa", Public),
    ("POST", "/auth/2fa/totp", Public),
    ("POST", "/auth/2fa/totp/confirm", Public),
    ("POST", "/auth/2fa/webauthn/register", Public),
    ("POST", "/auth/2fa/webauthn/register/finish", Public),
    // 요소 빼기·복구 코드 다시 만들기는 정식 세션·토큰과 본인 확인(핸들러)
    ("DELETE", "/auth/2fa/totp", Handler),
    ("POST", "/auth/2fa/recovery", Handler),
    ("DELETE", "/auth/2fa/webauthn/{id}", Handler),
    ("DELETE", "/users/{key}/two-factor", Root(ClusterAdmin)),
    ("GET", "/users", Root(ClusterAdmin)),
    ("POST", "/users", Root(ClusterAdmin)),
    // 자기 비밀번호는 누구나 바꾼다(핸들러가 본다).
    ("PUT", "/users/{key}", Handler),
    ("DELETE", "/users/{key}", Root(ClusterAdmin)),
    ("POST", "/users/{key}/unlock", Root(ClusterAdmin)),
    ("GET", "/tokens", Handler),
    ("POST", "/tokens", Handler),
    ("DELETE", "/tokens/{key}", Handler),
    ("GET", "/realms", Root(ClusterAdmin)),
    ("POST", "/realms", Root(ClusterAdmin)),
    ("GET", "/realms/{key}", Root(ClusterAdmin)),
    ("PUT", "/realms/{key}", Root(ClusterAdmin)),
    ("DELETE", "/realms/{key}", Root(ClusterAdmin)),
    ("POST", "/realms/{key}/actions/test", Root(ClusterAdmin)),
    // SCIM 프로비저닝(계획 193)
    ("GET", "/realms/{key}/scim", Root(ClusterAdmin)),
    ("POST", "/realms/{key}/scim-tokens", Root(ClusterAdmin)),
    (
        "DELETE",
        "/realms/{key}/scim-tokens/{id}",
        Root(ClusterAdmin),
    ),
    ("*", "/scim/v2/{realm}/Users", Scim),
    ("*", "/scim/v2/{realm}/Users/{id}", Scim),
    ("*", "/scim/v2/{realm}/Groups", Scim),
    ("*", "/scim/v2/{realm}/Groups/{id}", Scim),
    ("*", "/scim/v2/{realm}/ServiceProviderConfig", Scim),
    ("*", "/scim/v2/{realm}/ResourceTypes", Scim),
    ("*", "/scim/v2/{realm}/Schemas", Scim),
    ("*", "/scim/v2/{realm}/{*path}", Scim),
    // 원격
    ("GET", "/remotes", Root(ClusterRead)),
    ("POST", "/remotes", Root(ClusterAdmin)),
    ("POST", "/remotes/probe", Root(ClusterAdmin)),
    ("POST", "/remotes/token", Root(ClusterAdmin)),
    ("GET", "/remotes/{key}", Root(ClusterRead)),
    ("PUT", "/remotes/{key}", Root(ClusterAdmin)),
    ("DELETE", "/remotes/{key}", Root(ClusterAdmin)),
    ("POST", "/remotes/{key}/actions/refresh", Root(ClusterAdmin)),
    // 메서드에 따라 읽기·쓰기(핸들러가 루트에서 본다)
    ("*", "/remotes/{key}/api/{*path}", Handler),
    // 여러 클러스터 한 화면 — 회원 쪽(계획 90-1): 지금 원격 수집이 읽는 `/nodes`와 같은 무게. 볼 수 없는 VM은 핸들러가 뺀다.
    ("GET", "/fleet/summary", Root(ClusterRead)),
    ("GET", "/fleet/inventory", Root(ClusterRead)),
    // 허브 쪽(계획 90-2): 전체 클러스터 화면의 것이라 관리자만 읽는다(계획 201). 원격 중계도 같다.
    ("GET", "/fleet", Root(ClusterAdmin)),
    ("GET", "/fleet/clusters/{cluster}", Root(ClusterAdmin)),
    ("GET", "/fleet/search", Root(ClusterAdmin)),
    // 들고 나는 옮기기(계획 90-7): VM 줄은 핸들러가 그 VM을 읽을 수 있는 것만 남긴다.
    ("GET", "/fleet/moves", Root(ClusterRead)),
    // `in_doubt` 풀기(계획 90-7): VM의 `vm.fleet_move`, `force`는 핸들러가 admin을 본다.
    (
        "POST",
        "/vms/{key}/fleet-migrate/resolve",
        Object(Vm, VmFleetMove),
    ),
    // 노드
    // 계획 101: 노드 목록·조회는 호스트 폴더를 따른다(목록은 볼 수 있는 것만, 루트 `cluster.read`면 모두).
    ("GET", "/nodes", List),
    ("GET", "/nodes/{key}", Read(Node)),
    ("PUT", "/nodes/{key}", Root(ClusterAdmin)),
    ("DELETE", "/nodes/{key}", Root(ClusterAdmin)),
    ("GET", "/nodes/{key}/disks", Root(ClusterRead)),
    ("POST", "/nodes/{key}/updates/refresh", Root(ClusterAdmin)),
    // CPU 탐침과 카탈로그(계획 63)
    ("GET", "/nodes/{key}/cpu", Root(ClusterRead)),
    ("POST", "/nodes/{key}/cpu/refresh", Root(ClusterAdmin)),
    // NUMA 토폴로지(계획 64): 노드 번호·pCPU를 보이므로 루트 `cluster.read`
    ("GET", "/nodes/{key}/topology", Root(ClusterRead)),
    ("GET", "/topology/usage", Root(ClusterRead)),
    // 운영자 대시보드(계획 75): 모든 노드의 포트·용량을 보이므로 루트 `cluster.read`
    ("GET", "/topology/physical", Root(ClusterRead)),
    ("GET", "/capacity", Root(ClusterRead)),
    ("POST", "/overcommit/preview", Root(ClusterRead)),
    // 용량 예측(계획 81): 모든 노드의 용량·기록을 보이므로 루트 `cluster.read`
    ("GET", "/forecast", Root(ClusterRead)),
    ("POST", "/nodes/{key}/upgrade", Root(ClusterAdmin)),
    ("GET", "/nodes/{key}/os-patches", Read(Node)),
    // 계획 199: 노드의 패키지 저장소에 묻는 명령을 돌린다.
    ("POST", "/nodes/{key}/os-patches/check", Root(ClusterAdmin)),
    // 노드에 설치된 패키지의 목록이 든다.
    ("GET", "/os-patches/script", Root(ClusterAdmin)),
    ("POST", "/os-patches/vms", Root(ClusterAdmin)),
    // 계획 101: 유지보수·비우기·얼림 풀기는 노드의 `node.maintain`(호스트 폴더로 위임)
    ("POST", "/nodes/{key}/drain", Object(Node, NodeMaintain)),
    ("POST", "/nodes/{key}/unfreeze", Object(Node, NodeMaintain)),
    (
        "POST",
        "/nodes/{key}/maintenance",
        Object(Node, NodeMaintain),
    ),
    ("POST", "/nodes/{key}/forget-ports", Root(ClusterAdmin)),
    ("GET", "/nodes/{key}/fence", Root(ClusterAdmin)),
    ("PUT", "/nodes/{key}/fence", Root(ClusterAdmin)),
    ("DELETE", "/nodes/{key}/fence", Root(ClusterAdmin)),
    ("POST", "/nodes/{key}/fence-test", Root(ClusterAdmin)),
    // 노드 하드웨어(계획 82): 부품 건강·센서 값은 루트 `cluster.read`
    ("GET", "/nodes/{key}/hardware", Read(Node)),
    ("GET", "/nodes/{key}/power", Read(Node)),
    // 노드 로그(계획 138-1): 다른 사용자의 VM 이름·IP·경로가 섞이므로 노드 설정 바꾸기(`PUT /nodes/{key}`)와 같은 루트 `cluster.admin`
    ("GET", "/nodes/{key}/logs", Root(ClusterAdmin)),
    ("GET", "/nodes/{key}/logs/sources", Root(ClusterAdmin)),
    // 원인 찾기(계획 138-3): 처리기가 대상 종류에 맞는 `Read(obj)`(경보는 대상의 `alert.read`)를 본다. 시간표는 기존 거르기
    ("GET", "/diagnose", Handler),
    // 호스트 신뢰(계획 105): 읽기는 노드 읽기, 승인·취소는 루트 `cluster.admin`
    ("GET", "/nodes/{key}/trust", Read(Node)),
    ("GET", "/node-trust", List),
    ("POST", "/nodes/{key}/trust/approve", Root(ClusterAdmin)),
    ("DELETE", "/nodes/{key}/trust/approve", Root(ClusterAdmin)),
    ("POST", "/nodes/{key}/trust/files", Root(ClusterAdmin)),
    (
        "DELETE",
        "/nodes/{key}/trust/files/{sha256}",
        Root(ClusterAdmin),
    ),
    // 하드웨어 감시 설정(BMC 비밀번호 — 펜싱과 같이 admin)
    ("GET", "/nodes/{key}/hardware-settings", Root(ClusterAdmin)),
    ("PUT", "/nodes/{key}/hardware-settings", Root(ClusterAdmin)),
    (
        "DELETE",
        "/nodes/{key}/hardware-settings",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/nodes/{key}/hardware-settings/test",
        Root(ClusterAdmin),
    ),
    // 노드 전원 관리(계획 93-5): 보기는 루트 `cluster.read`, 바꾸기·대기·깨우기·시험은 노드를 끄는 일이라 admin(명령 방법도)
    ("GET", "/nodes/{key}/power-settings", Root(ClusterRead)),
    ("PUT", "/nodes/{key}/power-settings", Root(ClusterAdmin)),
    ("DELETE", "/nodes/{key}/power-settings", Root(ClusterAdmin)),
    // 계획 101: 대기·깨우기·전원 시험은 노드의 `node.power`(호스트 폴더로 위임)
    ("POST", "/nodes/{key}/standby", Object(Node, NodePower)),
    ("POST", "/nodes/{key}/wake", Object(Node, NodePower)),
    ("POST", "/nodes/{key}/power-test", Object(Node, NodePower)),
    // DPM(계획 93-6): 상태·미리 보기는 루트 `cluster.read`, 추천 적용은 노드를 끄는 일이라 admin
    ("GET", "/dpm", Root(ClusterRead)),
    ("POST", "/dpm/preview", Root(ClusterRead)),
    (
        "POST",
        "/dpm/recommendations/{id}/apply",
        Root(ClusterAdmin),
    ),
    // AI 운영 도우미(계획 84): 설정은 API 키가 있어 admin, 공개는 `assistant.use`
    ("GET", "/ai/settings", Root(ClusterAdmin)),
    ("PUT", "/ai/settings", Root(ClusterAdmin)),
    ("DELETE", "/ai/settings", Root(ClusterAdmin)),
    ("POST", "/ai/settings/test", Root(ClusterAdmin)),
    ("POST", "/ai/mcp-servers/test", Root(ClusterAdmin)),
    ("GET", "/ai/disclosure", Root(AssistantUse)),
    // 대화: `assistant.use` + 처리기가 주인을 맞춘다(남의 대화는 404, admin은 메타만)
    ("GET", "/ai/conversations", Root(AssistantUse)),
    ("POST", "/ai/conversations", Root(AssistantUse)),
    ("GET", "/ai/conversations/{id}", Root(AssistantUse)),
    ("DELETE", "/ai/conversations/{id}", Root(AssistantUse)),
    ("GET", "/ai/conversations/{id}/sent", Root(AssistantUse)),
    (
        "POST",
        "/ai/conversations/{id}/messages",
        Root(AssistantUse),
    ),
    ("GET", "/ai/conversations/{id}/stream", Root(AssistantUse)),
    ("POST", "/ai/conversations/{id}/cancel", Root(AssistantUse)),
    // 제안(계획 84 §6.4): 그 대화의 주인만(처리기 — 남의 제안은 404). 승인은 저장된 요청을 승인한 사람의 주체로 보통
    // API에 보내므로 그 끝점의 규칙이 다시 적용된다.
    ("GET", "/ai/proposals/{id}", Root(AssistantUse)),
    ("POST", "/ai/proposals/{id}/approve", Root(AssistantUse)),
    ("POST", "/ai/proposals/{id}/reject", Root(AssistantUse)),
    ("GET", "/ai/usage", Root(AssistantUse)),
    // MCP 서버(계획 125-2): `assistant.use` + 처리기가 토큰만 받는다. 도구는 그 주체로 보통 API를 부르므로 그 규칙이 다시 적용된다.
    ("POST", "/mcp", Root(AssistantUse)),
    // 지표: 노드·클러스터는 루트 읽기, VM·풀은 그 객체
    ("GET", "/nodes/{key}/metrics", Read(Node)),
    ("GET", "/metrics/nodes", Root(ClusterRead)),
    ("GET", "/nodes/{key}/metrics/history", Read(Node)),
    ("GET", "/metrics/cluster", Root(ClusterRead)),
    // 에너지(계획 93-2): 노드 읽기와 같다.
    ("GET", "/energy", Root(ClusterRead)),
    ("GET", "/energy/history", Root(ClusterRead)),
    ("GET", "/metrics", Root(ClusterRead)),
    ("GET", "/vms/{key}/metrics", Read(Vm)),
    // VM 사용 목록(계획 80): 핸들러가 읽을 수 있는 VM만 돌려준다.
    ("GET", "/metrics/vms", List),
    ("GET", "/vms/{key}/metrics/history", Read(Vm)),
    // GPU 지표(계획 94-7): GPU는 노드 읽기, VM GPU는 그 VM
    ("GET", "/metrics/gpu/{key}/{address}", Root(ClusterRead)),
    ("GET", "/metrics/vm-gpu/{key}", Read(Vm)),
    (
        "GET",
        "/storage-pools/{key}/metrics/history",
        Read(StoragePool),
    ),
    // 경보
    ("GET", "/alert-rules", Root(AlertRead)),
    ("POST", "/alert-rules", Root(AlertManage)),
    // 지금 평가(계획 82): 저장하지 않으므로 읽기
    ("POST", "/alert-rules/-preview", Root(AlertRead)),
    ("POST", "/alert-rules/sdn-defaults", Root(AlertManage)),
    ("POST", "/alert-rules/link-defaults", Root(AlertManage)),
    ("POST", "/alert-rules/dr-defaults", Root(AlertManage)),
    ("POST", "/alert-rules/attach-defaults", Root(AlertManage)),
    ("GET", "/alert-rules/{key}", Root(AlertRead)),
    ("PUT", "/alert-rules/{key}", Root(AlertManage)),
    ("DELETE", "/alert-rules/{key}", Root(AlertManage)),
    // 경보 무음(계획 111-2)
    ("GET", "/alert-silences", Root(AlertRead)),
    ("POST", "/alert-silences", Root(AlertManage)),
    ("GET", "/alert-silences/{key}", Root(AlertRead)),
    ("DELETE", "/alert-silences/{key}", Root(AlertManage)),
    // 계획 204: 보기는 루트(요약에 다른 폴더의 이름이 있을 수 있다). 승인은 핸들러가 그 조치의 경로 규칙을 함께 본다.
    ("GET", "/remediation-policies", Root(ClusterRead)),
    ("POST", "/remediation-policies", Root(ClusterAdmin)),
    ("GET", "/remediation-policies/{key}", Root(ClusterRead)),
    ("PUT", "/remediation-policies/{key}", Root(ClusterAdmin)),
    ("DELETE", "/remediation-policies/{key}", Root(ClusterAdmin)),
    ("GET", "/remediations", Root(AlertRead)),
    ("GET", "/remediations/{key}", Root(AlertRead)),
    ("GET", "/remediations/{key}/preview", Root(AlertRead)),
    ("POST", "/remediations/{key}/approve", Root(AlertRead)),
    ("POST", "/remediations/{key}/reject", Root(AlertManage)),
    ("GET", "/alerts", List),
    ("GET", "/alerts/history", List),
    ("GET", "/notification-targets", Root(ClusterAdmin)),
    ("POST", "/notification-targets", Root(ClusterAdmin)),
    ("GET", "/notification-targets/{key}", Root(ClusterAdmin)),
    ("PUT", "/notification-targets/{key}", Root(ClusterAdmin)),
    ("DELETE", "/notification-targets/{key}", Root(ClusterAdmin)),
    (
        "POST",
        "/notification-targets/{key}/test",
        Root(ClusterAdmin),
    ),
    // 클러스터·설정
    ("GET", "/cluster", Root(ClusterRead)),
    ("GET", "/cluster/ca", Public),
    ("GET", "/cluster/ca/next", Public),
    // 계획 88-5: 이름·버전·기능(범위 토큰의 구성 요소가 시작할 때 — 멤버·주소 없음)
    ("GET", "/cluster/features", Handler),
    ("GET", "/version", Public),
    ("GET", "/health", Public),
    ("GET", "/cluster/api-endpoints", Root(ClusterRead)),
    ("POST", "/cluster/join-tokens", Root(ClusterAdmin)),
    ("POST", "/cluster/join-tokens/signed", Root(ClusterAdmin)),
    ("GET", "/cluster/join-tokens/node-id", Root(ClusterAdmin)),
    ("GET", "/cluster/ca/lock", Root(ClusterAdmin)),
    ("GET", "/cluster/ca/requests", Root(ClusterAdmin)),
    ("GET", "/cluster/ca/trust", Root(ClusterAdmin)),
    ("GET", "/cluster/ca/rotation", Root(ClusterAdmin)),
    ("GET", "/cluster/secrets", Root(ClusterAdmin)),
    ("GET", "/cluster/secrets/exposure", Root(ClusterAdmin)),
    ("POST", "/cluster/secrets/seal", Root(ClusterAdmin)),
    ("POST", "/cluster/secrets/rotate", Root(ClusterAdmin)),
    ("POST", "/cluster/ca/rotation", Root(ClusterAdmin)),
    ("POST", "/cluster/ca/rotation/advance", Root(ClusterAdmin)),
    ("POST", "/cluster/ca/rotation/abort", Root(ClusterAdmin)),
    (
        "POST",
        "/cluster/ca/requests/{id}/certificate",
        Root(ClusterAdmin),
    ),
    ("POST", "/cluster/join", Public),
    // 계획 142: 노드 2대 넘겨받기 — 상태는 읽기, 손으로 올리기는 노드 빼기처럼 관리자만
    ("GET", "/cluster/failover", Root(ClusterRead)),
    ("POST", "/cluster/promote", Root(ClusterAdmin)),
    // 계획 143-2: 클러스터 상태 백업 — 봉인 키·상태 전체를 다루므로 읽기까지 관리자만
    ("GET", "/cluster/state-backup", Root(ClusterAdmin)),
    // 계획 174: 클러스터 이름 바꾸기 — 관리자만
    ("PUT", "/cluster/name", Root(ClusterAdmin)),
    // 계획 143-3: 복구 보류 풀기 — 관리자만
    ("POST", "/cluster/restore-confirm", Root(ClusterAdmin)),
    ("PUT", "/cluster/state-backup", Root(ClusterAdmin)),
    ("POST", "/cluster/state-backup/key", Root(ClusterAdmin)),
    ("POST", "/cluster/state-backup/run", Root(ClusterAdmin)),
    ("GET", "/cluster/state-backup/files", Root(ClusterAdmin)),
    (
        "GET",
        "/cluster/state-backup/files/{name}",
        Root(ClusterAdmin),
    ),
    ("GET", "/settings", Root(ClusterRead)),
    ("PATCH", "/settings", Root(ClusterAdmin)),
    ("GET", "/cluster/wire-encryption", Root(ClusterRead)),
    ("POST", "/cluster/wire-encryption", Root(ClusterAdmin)),
    // 보안 기준 점검(계획 104): 클러스터·노드 항목은 루트 `cluster.read`, VM 항목은 볼 수 있는 VM만(핸들러가 거름)
    ("GET", "/security-baseline", List),
    // 취약점 권고 파일(계획 143-5b): 가져오기·요약·대조 모두 관리자만
    ("GET", "/advisories", Root(ClusterAdmin)),
    ("POST", "/advisories", Root(ClusterAdmin)),
    ("GET", "/advisories/findings", Root(ClusterAdmin)),
    ("POST", "/telemetry/reset-id", Root(ClusterAdmin)),
    // CPU 모델·플래그(계획 63): VM을 만들거나 고칠 수 있으면 읽고, 노드 이름은 루트 `cluster.read`만(핸들러)
    ("GET", "/cpu/models", Handler),
    ("GET", "/cpu/flags", Handler),
    ("GET", "/cpu/baseline", Root(ClusterRead)),
    ("GET", "/telemetry/preview", Root(ClusterAdmin)),
    ("GET", "/subscription", Root(ClusterRead)),
    ("PUT", "/subscription", Root(ClusterAdmin)),
    ("DELETE", "/subscription", Root(ClusterAdmin)),
    ("GET", "/license", Root(ClusterRead)),
    ("POST", "/license/keys", Root(ClusterAdmin)),
    ("POST", "/license/keys/preview", Root(ClusterAdmin)),
    ("DELETE", "/license/keys/{key}", Root(ClusterAdmin)),
    ("GET", "/license/join-check", Root(ClusterRead)),
    ("GET", "/license/report", Root(ClusterAdmin)),
    // Ceph
    ("GET", "/ceph", Root(ClusterRead)),
    ("POST", "/ceph", Root(ClusterAdmin)),
    ("GET", "/ceph/status", Root(ClusterRead)),
    ("POST", "/ceph/mons", Root(ClusterAdmin)),
    ("POST", "/ceph/mgrs", Root(ClusterAdmin)),
    ("POST", "/ceph/osds", Root(ClusterAdmin)),
    ("POST", "/ceph/osds/{id}/remove", Root(ClusterAdmin)),
    ("POST", "/ceph/osds/{id}/replace", Root(ClusterAdmin)),
    ("DELETE", "/ceph/mons/{node}", Root(ClusterAdmin)),
    ("DELETE", "/ceph/mgrs/{node}", Root(ClusterAdmin)),
    ("POST", "/ceph/mds", Root(ClusterAdmin)),
    ("DELETE", "/ceph/mds/{node}", Root(ClusterAdmin)),
    ("POST", "/ceph/fs", Root(ClusterAdmin)),
    ("GET", "/ceph/s3", Root(ClusterRead)),
    ("POST", "/ceph/s3", Root(ClusterAdmin)),
    ("PATCH", "/ceph/s3", Root(ClusterAdmin)),
    ("DELETE", "/ceph/s3", Root(ClusterAdmin)),
    ("POST", "/ceph/rgw", Root(ClusterAdmin)),
    ("DELETE", "/ceph/rgw/{node}", Root(ClusterAdmin)),
    ("POST", "/ceph/restart", Root(ClusterAdmin)),
    ("POST", "/ceph/pools", Root(ClusterAdmin)),
    ("POST", "/ceph/pools/{pool}/preview", Root(ClusterRead)),
    ("POST", "/ceph/pools/{pool}/policy", Root(ClusterAdmin)),
    ("GET", "/ceph/crush", Root(ClusterRead)),
    ("POST", "/ceph/crush", Root(ClusterAdmin)),
    ("POST", "/ceph/keys/rotate", Root(ClusterAdmin)),
    ("POST", "/ceph/keys/revoke", Root(ClusterAdmin)),
    ("POST", "/ceph/clients", Root(ClusterAdmin)),
    // SAN 연결(계획 181): 노드를 임의의 주소에 붙이고 장치에 쓴다
    ("POST", "/san/prepare", Root(ClusterAdmin)),
    ("POST", "/san/scan", Root(ClusterAdmin)),
    ("POST", "/san/volume-groups", Root(ClusterAdmin)),
    ("POST", "/san/volume-groups/{pool}/grow", Root(ClusterAdmin)),
    (
        "POST",
        "/san/volume-groups/{pool}/accept-paths",
        Root(ClusterAdmin),
    ),
    ("POST", "/san/volume-groups/{pool}/luns", Root(ClusterAdmin)),
    // 풀·네트워크·보안 그룹
    ("GET", "/storage-pools", List),
    ("POST", "/storage-pools", Handler),
    ("GET", "/storage-pools/{key}", Read(StoragePool)),
    (
        "PATCH",
        "/storage-pools/{key}",
        Object(StoragePool, StorageConfig),
    ),
    (
        "DELETE",
        "/storage-pools/{key}",
        Object(StoragePool, StorageConfig),
    ),
    ("GET", "/networks", List),
    ("POST", "/networks", Handler),
    ("GET", "/networks/{key}", Read(Network)),
    ("DELETE", "/networks/{key}", Object(Network, NetworkConfig)),
    // SDN 네트워크의 서브넷 바꾸기와 주소 목록(계획 65): 그 네트워크의 `network.config`·읽기
    ("PATCH", "/networks/{key}", Object(Network, NetworkConfig)),
    ("GET", "/networks/{key}/ips", Read(Network)),
    // IP 지도(계획 124): VM 이름은 읽을 수 있는 VM만
    ("GET", "/networks/{key}/ip-map", Read(Network)),
    // 네트워크 영역(계획 107): 읽기는 루트 `system.read`·공간 구성원, 쓰기는 기능 → 루트 `cluster.admin` 차례라 핸들러가 본다.
    ("GET", "/network-zones", Handler),
    ("POST", "/network-zones", Handler),
    ("GET", "/network-zones/{key}", Handler),
    ("PUT", "/network-zones/{key}", Handler),
    ("DELETE", "/network-zones/{key}", Handler),
    // 토폴로지(계획 67 §12): 읽을 수 있는 것만 그린다(핸들러)
    ("GET", "/network-topology", List),
    // 내 네트워크를 남의 라우터에서 떼기(계획 66 리뷰 2 I-2): 그 네트워크의 `network.config`
    (
        "DELETE",
        "/networks/{key}/router",
        Object(Network, NetworkConfig),
    ),
    // 라우터·유동 IP(계획 66): 네트워크 폴더의 객체. 만들기는 폴더의 `network.config`와 잇는 네트워크의
    // `network.assign`(핸들러), 바꾸기는 그 객체의 `network.config`(새로 잇는 네트워크·붙일 VM은 핸들러)
    ("GET", "/routers", List),
    ("POST", "/routers", Handler),
    ("GET", "/routers/{key}", Read(Router)),
    ("PATCH", "/routers/{key}", Object(Router, NetworkConfig)),
    ("DELETE", "/routers/{key}", Object(Router, NetworkConfig)),
    ("GET", "/floating-ips", List),
    ("POST", "/floating-ips", Handler),
    ("GET", "/floating-ips/{key}", Read(FloatingIp)),
    // 바꾸기는 유동 IP의 `network.config`, 떼기만은 붙은 VM의 `vm.config`로도(계획 67 §13 — 핸들러)
    ("PATCH", "/floating-ips/{key}", Handler),
    (
        "DELETE",
        "/floating-ips/{key}",
        Object(FloatingIp, NetworkConfig),
    ),
    // 부하 분산기(계획 67): 네트워크 폴더의 객체. 만들기는 폴더의 `network.config`와 VIP 네트워크의 `network.assign`,
    // 멤버 VM의 `vm.config`(핸들러), 바꾸기·지우기는 그 객체의 `network.config`(새 멤버·네트워크는 핸들러)
    ("GET", "/load-balancers", List),
    ("POST", "/load-balancers", Handler),
    ("GET", "/load-balancers/{key}", Read(LoadBalancer)),
    // 모니터링(계획 178): 목록은 핸들러가 읽을 수 있는 것만 돌려준다.
    ("GET", "/load-balancers/{key}/metrics", Read(LoadBalancer)),
    ("GET", "/metrics/load-balancers", List),
    (
        "PATCH",
        "/load-balancers/{key}",
        Object(LoadBalancer, NetworkConfig),
    ),
    (
        "DELETE",
        "/load-balancers/{key}",
        Object(LoadBalancer, NetworkConfig),
    ),
    // 올린 TLS 인증서(계획 178-3): 네트워크 폴더의 객체. 만들기는 폴더의 `network.config`(핸들러)
    ("GET", "/tls-certificates", List),
    ("POST", "/tls-certificates", Handler),
    ("GET", "/tls-certificates/{key}", Read(TlsCertificate)),
    (
        "PATCH",
        "/tls-certificates/{key}",
        Object(TlsCertificate, NetworkConfig),
    ),
    (
        "DELETE",
        "/tls-certificates/{key}",
        Object(TlsCertificate, NetworkConfig),
    ),
    // 공유 폴더(계획 194 2부): 스토리지 폴더의 객체. 만들기는 폴더와 풀의 `storage.allocate`(핸들러)
    ("GET", "/shares", List),
    ("POST", "/shares", Handler),
    ("GET", "/shares/{key}", Read(SharedFolder)),
    (
        "PATCH",
        "/shares/{key}",
        Object(SharedFolder, StorageAllocate),
    ),
    (
        "DELETE",
        "/shares/{key}",
        Object(SharedFolder, StorageAllocate),
    ),
    (
        "POST",
        "/shares/{key}/snapshots",
        Object(SharedFolder, StorageAllocate),
    ),
    (
        "DELETE",
        "/shares/{key}/snapshots/{name}",
        Object(SharedFolder, StorageAllocate),
    ),
    // S3 버킷(계획 195 2부): 스토리지 폴더의 객체. 접근 키를 만들 수 있으면 내용을 읽을 수 있으므로 권한이 따로다.
    ("GET", "/buckets", List),
    ("POST", "/buckets", Handler),
    ("GET", "/buckets/{key}", Read(S3Bucket)),
    ("GET", "/buckets/{key}/connection", Read(S3Bucket)),
    ("PATCH", "/buckets/{key}", Object(S3Bucket, StorageAllocate)),
    (
        "DELETE",
        "/buckets/{key}",
        Object(S3Bucket, StorageAllocate),
    ),
    ("POST", "/buckets/{key}/keys", Object(S3Bucket, BucketKeys)),
    (
        "PATCH",
        "/buckets/{key}/keys/{name}",
        Object(S3Bucket, BucketKeys),
    ),
    (
        "DELETE",
        "/buckets/{key}/keys/{name}",
        Object(S3Bucket, BucketKeys),
    ),
    (
        "POST",
        "/buckets/{key}/keys/{name}/rotate",
        Object(S3Bucket, BucketKeys),
    ),
    // 단순 → SDN 옮기기(계획 67): 원본 네트워크 폴더의 객체. 만들기와 걸음은 원본의 `network.config`·대상의
    // `network.assign`·VM마다 `vm.config`(핸들러), 걸음·지우기는 그 객체의 `network.config`도
    ("GET", "/network-migrations", List),
    ("POST", "/network-migrations", Handler),
    ("GET", "/network-migrations/{key}", Read(NetworkMigration)),
    (
        "DELETE",
        "/network-migrations/{key}",
        Object(NetworkMigration, NetworkConfig),
    ),
    (
        "POST",
        "/network-migrations/{key}/start",
        Object(NetworkMigration, NetworkConfig),
    ),
    (
        "POST",
        "/network-migrations/{key}/resume",
        Object(NetworkMigration, NetworkConfig),
    ),
    (
        "POST",
        "/network-migrations/{key}/pause",
        Object(NetworkMigration, NetworkConfig),
    ),
    (
        "POST",
        "/network-migrations/{key}/finish",
        Object(NetworkMigration, NetworkConfig),
    ),
    (
        "POST",
        "/network-migrations/{key}/rollback",
        Object(NetworkMigration, NetworkConfig),
    ),
    // SDN(OVN) 설치·구성(계획 65): 루트 객체
    ("GET", "/sdn", Root(ClusterRead)),
    ("POST", "/sdn", Root(ClusterAdmin)),
    ("DELETE", "/sdn", Root(ClusterAdmin)),
    ("PUT", "/sdn/auto", Root(ClusterAdmin)),
    ("DELETE", "/sdn/auto", Root(ClusterAdmin)),
    ("POST", "/sdn/centrals", Root(ClusterAdmin)),
    ("DELETE", "/sdn/centrals/{node}", Root(ClusterAdmin)),
    ("POST", "/sdn/chassis", Root(ClusterAdmin)),
    ("POST", "/sdn/lockdown", Root(ClusterAdmin)),
    // 계획 102-3: 보안 그룹은 폴더를 따른다(목록은 볼 수 있는 것만, 만들기는 핸들러가 대상 폴더에서 본다).
    ("GET", "/security-groups", List),
    ("POST", "/security-groups", Handler),
    ("GET", "/security-groups/{key}", Read(SecurityGroup)),
    ("GET", "/security-groups/{key}/hits", Read(SecurityGroup)),
    ("POST", "/security-groups/-simulate", Handler),
    // 통신 확인(계획 120): 끝 VM을 볼 수 있는지는 핸들러가
    ("POST", "/security-groups/-check", Handler),
    (
        "PATCH",
        "/security-groups/{key}",
        Object(SecurityGroup, NetworkConfig),
    ),
    (
        "DELETE",
        "/security-groups/{key}",
        Object(SecurityGroup, NetworkConfig),
    ),
    // GPU 풀·노드 그룹·GPU 표·준비 점검(계획 94-7 §11): 쓰기는 `cluster.admin`. 노드 GPU 설정은 `PUT /nodes/{key}`
    // (노드 쓰기 — `cluster.admin`)이다.
    ("GET", "/gpu-pools", Root(ClusterRead)),
    ("POST", "/gpu-pools", Root(ClusterAdmin)),
    ("GET", "/gpu-pools/{key}", Root(ClusterRead)),
    ("PUT", "/gpu-pools/{key}", Root(ClusterAdmin)),
    ("DELETE", "/gpu-pools/{key}", Root(ClusterAdmin)),
    ("GET", "/node-groups", List),
    ("POST", "/node-groups", Root(ClusterAdmin)),
    ("GET", "/node-groups/{key}", Read(NodeGroup)),
    ("PUT", "/node-groups/{key}", Root(ClusterAdmin)),
    ("DELETE", "/node-groups/{key}", Root(ClusterAdmin)),
    // 키 공급자(계획 103 — 루트, 바꾸기는 cluster.admin)
    ("GET", "/key-providers", Root(ClusterRead)),
    ("POST", "/key-providers", Root(ClusterAdmin)),
    ("POST", "/key-providers/restore", Root(ClusterAdmin)),
    ("GET", "/key-providers/{key}", Root(ClusterRead)),
    ("PUT", "/key-providers/{key}", Root(ClusterAdmin)),
    ("DELETE", "/key-providers/{key}", Root(ClusterAdmin)),
    ("POST", "/key-providers/{key}/rotate", Root(ClusterAdmin)),
    ("GET", "/gpus", Root(ClusterRead)),
    // 노드마다 게스트 도구 ISO(계획 96)
    ("GET", "/guest-tools", Root(ClusterRead)),
    ("GET", "/nodes/{key}/gpu-check", Root(ClusterRead)),
    // HA·배치
    ("GET", "/ha-groups", Root(ClusterRead)),
    ("POST", "/ha-groups", Root(ClusterAdmin)),
    ("GET", "/ha-groups/{key}", Root(ClusterRead)),
    ("PUT", "/ha-groups/{key}", Root(ClusterAdmin)),
    ("DELETE", "/ha-groups/{key}", Root(ClusterAdmin)),
    ("GET", "/ha-checks", Root(ClusterRead)),
    ("POST", "/ha-checks/-preview", Root(ClusterRead)),
    ("GET", "/ha-checks/-observed", Root(ClusterRead)),
    ("POST", "/ha-checks", Root(ClusterAdmin)),
    ("GET", "/ha-checks/{key}", Root(ClusterRead)),
    ("PUT", "/ha-checks/{key}", Root(ClusterAdmin)),
    ("DELETE", "/ha-checks/{key}", Root(ClusterAdmin)),
    ("GET", "/placement", Root(ClusterRead)),
    ("POST", "/simulate", Root(ClusterRead)),
    // 변경 예행(계획 180): 바뀜마다 저장할 권한을 핸들러가 본다.
    ("POST", "/rehearsals", Handler),
    ("GET", "/ha/readiness", Root(ClusterRead)),
    ("POST", "/ha/simulate", Root(ClusterRead)),
    ("GET", "/placement/recommendations", Root(ClusterRead)),
    // 스토리지 균형(계획 192): 볼 수 없는 풀·볼륨은 핸들러가 뺀다.
    ("GET", "/storage-balance", Root(ClusterRead)),
    // 추천의 VM에서 `vm.migrate`(핸들러가 본다)
    ("POST", "/placement/recommendations/{id}/apply", Handler),
    ("GET", "/placement-rules", Root(ClusterRead)),
    ("POST", "/placement-rules", Root(ClusterAdmin)),
    // 미리보기(계획 120): 만들기와 같은 권한(저장하지 않음)
    ("POST", "/placement-rules/-preview", Root(ClusterAdmin)),
    ("GET", "/placement-rules/{key}", Root(ClusterRead)),
    ("PUT", "/placement-rules/{key}", Root(ClusterAdmin)),
    ("DELETE", "/placement-rules/{key}", Root(ClusterAdmin)),
    // Task
    ("GET", "/tasks", List),
    ("GET", "/tasks/{key}", Read(Task)),
    // 취소(계획 121): 그 Task를 만드는 권한(마이그레이션은 VM `vm.migrate`, 디스크 옮기기는 볼륨 풀 `storage.allocate` — 핸들러)
    ("POST", "/tasks/{key}/cancel", Handler),
    // VM
    ("GET", "/vms", List),
    // 대상 폴더 `vm.create`, NIC마다 `network.assign`, 디스크 볼륨마다 `storage.allocate`
    ("POST", "/vms", Handler),
    // 만들기 미리 확인(계획 71): 대상 폴더 `vm.create`(403), 나머지는 문제 목록으로
    ("POST", "/vm-checks", Handler),
    // 여러 대 만들기(계획 124): 대마다 만들기와 같은 처리기 검사(대상 폴더 `vm.create`, NIC `network.assign`, 풀 `storage.allocate`)
    ("POST", "/vm-batch-checks", Handler),
    ("POST", "/vm-batches", Handler),
    ("GET", "/vms/{key}", Read(Vm)),
    // 새로 붙이는 네트워크·볼륨은 핸들러가 더 본다.
    ("PUT", "/vms/{key}", Object(Vm, VmConfig)),
    ("DELETE", "/vms/{key}", Object(Vm, VmDelete)),
    ("POST", "/vms/{key}/actions/{action}", Object(Vm, VmPower)),
    ("POST", "/vms/{key}/migrate", Object(Vm, VmMigrate)),
    ("POST", "/vms/{key}/move", Object(Vm, VmMigrate)),
    ("POST", "/vms/{key}/cdrom", Object(Vm, VmConfig)),
    // HA 켜기·끄기(계획 135): 고치기와 같은 권한
    ("POST", "/vms/{key}/ha", Object(Vm, VmConfig)),
    // 무중단 이중화(계획 177): 보조의 풀과 노드는 핸들러가 더 본다. 넘겨 보기는 전원처럼
    ("GET", "/vms/{key}/trust", Read(Vm)),
    ("PUT", "/vms/{key}/ft", Object(Vm, VmConfig)),
    ("DELETE", "/vms/{key}/ft", Object(Vm, VmConfig)),
    ("POST", "/vms/{key}/ft/pause", Object(Vm, VmConfig)),
    ("POST", "/vms/{key}/ft/resume", Object(Vm, VmConfig)),
    ("POST", "/vms/{key}/ft/test-failover", Object(Vm, VmPower)),
    ("POST", "/vms/{key}/ft/take-over", Object(Vm, VmConfig)),
    // 볼륨 붙이기·떼기(계획 88): VM의 `vm.disk` 또는 `vm.config`(핸들러), 붙일 볼륨 풀의 `storage.allocate`(핸들러)
    ("POST", "/vms/{key}/disks", Read(Vm)),
    ("DELETE", "/vms/{key}/disks/{volume}", Read(Vm)),
    ("POST", "/vms/{key}/replicate", Object(Vm, VmMigrate)),
    ("POST", "/vms/{key}/template", Object(Vm, VmConfig)),
    ("DELETE", "/vms/{key}/template", Object(Vm, VmConfig)),
    ("POST", "/vms/{key}/firmware/reset", Object(Vm, VmConfig)),
    // 암호화로 바꾸기·풀기(계획 103-3)
    ("POST", "/vms/{key}/encrypt", Object(Vm, VmConfig)),
    ("POST", "/vms/{key}/decrypt", Object(Vm, VmConfig)),
    ("GET", "/vms/{key}/guest", Read(Vm)),
    ("GET", "/vms/{key}/cpu", Read(Vm)),
    // VM 읽기. 루트 `cluster.read`가 없으면 핸들러가 노드 이름·pCPU를 뺀다(계획 64).
    ("GET", "/vms/{key}/numa", Read(Vm)),
    ("POST", "/vms/{key}/guest/password", Object(Vm, VmConfig)),
    // 게스트 에이전트 다시 깔기(계획 96): VM 설정 쓰기
    (
        "POST",
        "/vms/{key}/guest/tools/reinstall",
        Object(Vm, VmConfig),
    ),
    // 에이전트 업데이트(계획 140): 다시 깔기와 같은 VM 설정 쓰기
    (
        "POST",
        "/vms/{key}/guest/tools/update",
        Object(Vm, VmConfig),
    ),
    // 되돌려 쓰기 능력(계획 69 §13): VM 읽기(`system.read`)
    ("GET", "/vms/{key}/guest/restore-caps", Read(Vm)),
    // 계획 128: 게스트 안에서 NIC 주소를 다시 올림 — NIC 설정 바꾸기와 같은 무게
    (
        "POST",
        "/vms/{key}/nics/{index}/guest-apply",
        Object(Vm, VmConfig),
    ),
    ("GET", "/vms/{key}/console", Object(Vm, VmConsole)),
    // VM 로그(계획 138-2): 직렬 콘솔 기록은 콘솔 화면과 같은 내용이라 콘솔과 같은 권한
    ("GET", "/vms/{key}/logs", Object(Vm, VmConsole)),
    ("POST", "/vms/{key}/backups", Object(Vm, BackupCreate)),
    ("GET", "/snapshots", List),
    ("GET", "/vms/{key}/os-patches", Read(Vm)),
    ("POST", "/vms/{key}/os-patches/check", Root(ClusterAdmin)),
    ("GET", "/vms/{key}/snapshots", Read(Vm)),
    ("POST", "/vms/{key}/snapshots", Object(Vm, VmSnapshot)),
    ("GET", "/vms/{key}/snapshots/{name}", Read(Vm)),
    (
        "DELETE",
        "/vms/{key}/snapshots/{name}",
        Object(Vm, VmSnapshot),
    ),
    (
        "POST",
        "/vms/{key}/snapshots/{name}/revert",
        Object(Vm, VmSnapshot),
    ),
    // 원본 `vm.clone` + 대상 폴더 `vm.create`·풀 `storage.allocate`(핸들러)
    ("POST", "/vms/{key}/clone", Object(Vm, VmClone)),
    // 백업
    ("GET", "/backups", List),
    // 복구 지점 찾기(계획 108 §2): 볼 수 있는 백업만 센다.
    ("GET", "/backups/recovery-points", List),
    ("GET", "/backups/{key}", Read(Backup)),
    ("DELETE", "/backups/{key}", Object(Backup, BackupDelete)),
    // 백업 `backup.restore` + 대상 폴더 `vm.create`·풀·네트워크(핸들러)
    (
        "POST",
        "/backups/{key}/restore",
        Object(Backup, BackupRestore),
    ),
    (
        "POST",
        "/backups/{key}/actions/replicate",
        Object(Backup, BackupCreate),
    ),
    // 손 잠금(계획 78 §3.3): 루트 `backup.lock`(폴더로 물려받지 않는다 — 내장 admin만)
    ("POST", "/backups/{key}/actions/lock", Root(BackupLock)),
    // 오탐 표시(계획 78 §5.2): 자동 잠금처럼 보호를 거두는 일이라 같은 루트 `backup.lock`
    (
        "POST",
        "/backups/{key}/actions/dismiss-suspicion",
        Root(BackupLock),
    ),
    // 다른 클러스터가 보내는 사본(루트에 둔다)
    ("POST", "/backups/receive", Root(BackupCreate)),
    ("PUT", "/backups/{key}/files/{file}", Root(BackupCreate)),
    (
        "POST",
        "/backups/{key}/actions/complete",
        Root(BackupCreate),
    ),
    // 저장소 백업의 사본 받기(계획 68 §12.4 — 없는 청크만)
    ("POST", "/backups/{key}/chunks/missing", Root(BackupCreate)),
    ("PUT", "/backups/{key}/chunks/{id}", Root(BackupCreate)),
    // 백업 검증·옮기기·복사(계획 68): 백업 쓰기. 옮기기·복사는 백업을 새로 만든다.
    (
        "POST",
        "/backups/{key}/actions/verify",
        Object(Backup, BackupCreate),
    ),
    (
        "POST",
        "/backups/{key}/actions/convert",
        Object(Backup, BackupCreate),
    ),
    (
        "POST",
        "/backups/{key}/actions/copy",
        Object(Backup, BackupCreate),
    ),
    // 라이브 복원 취소: VM과 대상 볼륨을 지운다.
    (
        "POST",
        "/vms/{key}/live-restore/cancel",
        Object(Vm, VmDelete),
    ),
    // 백업 저장소(계획 68 §13): 루트 종류. 키·넘겨받기는 cluster.admin.
    // 파일 복원(계획 69): 열기는 백업 `backup.file_restore`. 세션 경로는 핸들러가 요청마다 세션 주인(남의 것은 루트
    // `cluster.admin`)과 그 백업의 `backup.file_restore`를 본다. 목록은 자기 세션(`all`은 루트 `cluster.admin`).
    (
        "POST",
        "/backups/{key}/file-restore",
        Object(Backup, BackupFileRestore),
    ),
    ("GET", "/file-restore/sessions", List),
    ("GET", "/file-restore/sessions/{id}", Handler),
    ("DELETE", "/file-restore/sessions/{id}", Handler),
    (
        "GET",
        "/file-restore/sessions/{id}/volumes/{volume}/entries",
        Handler,
    ),
    (
        "GET",
        "/file-restore/sessions/{id}/volumes/{volume}/stat",
        Handler,
    ),
    ("POST", "/file-restore/sessions/{id}/download-link", Handler),
    // 게스트로 되돌려 쓰기: 핸들러가 세션(위와 같음)과 대상 VM의 `vm.config`를 본다.
    ("POST", "/file-restore/sessions/{id}/restore-to-vm", Handler),
    (
        "GET",
        "/file-restore/sessions/{id}/download/{token}",
        Handler,
    ),
    // 공개 백업 API(계획 113 §5): 열기는 VM의 `backup.create`·볼륨의 `storage.allocate`, 세션 보기·닫기는 핸들러가 주인(남의
    // 것은 루트 `cluster.admin`)을 본다. 데이터 평면은 미들웨어가 인증하지 않고 핸들러가 티켓(`X-Backup-Ticket`)을 본다.
    (
        "POST",
        "/vms/{key}/backup-sessions",
        Object(Vm, BackupCreate),
    ),
    (
        "POST",
        "/volumes/{key}/restore-sessions",
        Object(Volume, StorageAllocate),
    ),
    ("GET", "/backup-sessions", List),
    ("GET", "/backup-sessions/{id}", Handler),
    ("DELETE", "/backup-sessions/{id}", Handler),
    ("GET", "/backup-data/{id}", Public),
    ("POST", "/backup-data/{id}/keepalive", Public),
    ("GET", "/backup-data/{id}/disks/{disk}/extents", Public),
    ("GET", "/backup-data/{id}/disks/{disk}/hashes", Public),
    ("GET", "/backup-data/{id}/firmware/{kind}", Public),
    ("GET", "/backup-data/{id}/disks/{disk}", Public),
    ("PUT", "/backup-data/{id}/disks/{disk}", Public),
    ("POST", "/backup-data/{id}/disks/{disk}/zero", Public),
    ("POST", "/backup-data/{id}/finish", Public),
    ("GET", "/backup-stores", Root(SystemRead)),
    ("POST", "/backup-stores", Root(StorageConfig)),
    ("GET", "/backup-stores/{key}", Root(SystemRead)),
    ("PATCH", "/backup-stores/{key}", Root(StorageConfig)),
    ("DELETE", "/backup-stores/{key}", Root(StorageConfig)),
    (
        "POST",
        "/backup-stores/{key}/actions/gc",
        Root(StorageConfig),
    ),
    (
        "POST",
        "/backup-stores/{key}/actions/verify",
        Root(StorageConfig),
    ),
    (
        "POST",
        "/backup-stores/{key}/actions/check",
        Root(StorageConfig),
    ),
    (
        "POST",
        "/backup-stores/{key}/actions/scan",
        Root(StorageConfig),
    ),
    (
        "POST",
        "/backup-stores/{key}/actions/recover",
        Root(BackupLock),
    ),
    (
        "POST",
        "/backup-stores/{key}/actions/take-over",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/backup-stores/{key}/key/export",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/backup-stores/{key}/key/escrow",
        Root(ClusterAdmin),
    ),
    ("GET", "/backup-jobs", Root(ClusterRead)),
    ("POST", "/backup-jobs", Root(BackupJob)),
    // 보관 미리보기(계획 120): 만들기와 같은 권한(저장하지 않음)
    ("POST", "/backup-jobs/-preview", Root(BackupJob)),
    ("GET", "/backup-jobs/{key}", Root(ClusterRead)),
    ("PATCH", "/backup-jobs/{key}", Root(BackupJob)),
    ("DELETE", "/backup-jobs/{key}", Root(BackupJob)),
    ("POST", "/backup-jobs/{key}/run", Root(BackupJob)),
    // 가져오기(가져오기 객체는 루트에 있다)
    ("GET", "/vm-imports", List),
    ("GET", "/vm-imports/{key}", Read(VmImport)),
    ("DELETE", "/vm-imports/{key}", Object(VmImport, VmCreate)),
    // + 대상 폴더 `vm.create`·풀·네트워크(핸들러)
    ("POST", "/vm-imports/{key}/run", Object(VmImport, VmCreate)),
    ("POST", "/vm-imports/ova", Root(VmCreate)),
    ("POST", "/vm-imports/ova/check", Root(VmCreate)),
    ("POST", "/vm-imports/esxi/browse", Root(VmCreate)),
    ("POST", "/vm-imports/esxi", Root(VmCreate)),
    // VMware 이전(계획 72 §13): 원본 연결은 루트 `cluster.read`·`cluster.admin`(vCenter 비밀번호를 든다), 찾아보기·계획·
    // 미리 확인·동작은 루트 `vm.create`(대상 폴더의 `vm.create`는 핸들러·미리 확인이 VM마다 본다)
    ("GET", "/vmware-sources", Root(ClusterRead)),
    ("POST", "/vmware-sources", Root(ClusterAdmin)),
    ("GET", "/vmware-sources/{key}", Root(ClusterRead)),
    ("PATCH", "/vmware-sources/{key}", Root(ClusterAdmin)),
    ("DELETE", "/vmware-sources/{key}", Root(ClusterAdmin)),
    (
        "POST",
        "/vmware-sources/{key}/actions/check",
        Root(ClusterAdmin),
    ),
    ("GET", "/vmware-sources/{key}/inventory", Root(VmCreate)),
    // 스마트 PDU(계획 123): 자격 증명을 들어 읽기·바꾸기 모두 `cluster.admin`
    ("GET", "/pdus", Root(ClusterAdmin)),
    ("POST", "/pdus", Root(ClusterAdmin)),
    ("POST", "/pdus/probe", Root(ClusterAdmin)),
    ("GET", "/pdus/{key}", Root(ClusterAdmin)),
    ("PUT", "/pdus/{key}", Root(ClusterAdmin)),
    ("DELETE", "/pdus/{key}", Root(ClusterAdmin)),
    ("POST", "/pdus/{key}/test", Root(ClusterAdmin)),
    // 계획 73: ACME 계정·DNS 공급자·인증서(루트 — 읽기는 가린 보기)
    ("GET", "/acme-accounts", Root(ClusterRead)),
    ("POST", "/acme-accounts", Root(ClusterAdmin)),
    ("GET", "/acme-accounts/{key}", Root(ClusterRead)),
    ("PATCH", "/acme-accounts/{key}", Root(ClusterAdmin)),
    ("DELETE", "/acme-accounts/{key}", Root(ClusterAdmin)),
    (
        "POST",
        "/acme-accounts/{key}/actions/check",
        Root(ClusterAdmin),
    ),
    ("GET", "/acme-dns", Root(ClusterRead)),
    ("POST", "/acme-dns", Root(ClusterAdmin)),
    ("GET", "/acme-dns/{key}", Root(ClusterRead)),
    ("PATCH", "/acme-dns/{key}", Root(ClusterAdmin)),
    ("DELETE", "/acme-dns/{key}", Root(ClusterAdmin)),
    ("GET", "/certificates", Root(ClusterRead)),
    ("POST", "/certificates", Root(ClusterAdmin)),
    ("GET", "/certificates/{key}", Root(ClusterRead)),
    ("PATCH", "/certificates/{key}", Root(ClusterAdmin)),
    ("DELETE", "/certificates/{key}", Root(ClusterAdmin)),
    (
        "POST",
        "/certificates/{key}/actions/renew",
        Root(ClusterAdmin),
    ),
    ("GET", "/vmware-migrations", Root(SystemRead)),
    ("POST", "/vmware-migrations", Root(VmCreate)),
    ("GET", "/vmware-migrations/{key}", Root(SystemRead)),
    ("PATCH", "/vmware-migrations/{key}", Root(VmCreate)),
    ("DELETE", "/vmware-migrations/{key}", Root(VmCreate)),
    ("POST", "/vmware-migrations/{key}/preflight", Root(VmCreate)),
    (
        "POST",
        "/vmware-migrations/{key}/actions/start",
        Root(VmCreate),
    ),
    (
        "POST",
        "/vmware-migrations/{key}/actions/pause",
        Root(VmCreate),
    ),
    (
        "POST",
        "/vmware-migrations/{key}/actions/resume",
        Root(VmCreate),
    ),
    (
        "POST",
        "/vmware-migrations/{key}/actions/cancel",
        Root(VmCreate),
    ),
    // 이전 보고서·실패 한꺼번에 다시(계획 113): 읽기와 항목 다시 하기와 같은 권한
    ("GET", "/vmware-migrations/{key}/report", Root(SystemRead)),
    (
        "POST",
        "/vmware-migrations/{key}/actions/retry-failed",
        Root(VmCreate),
    ),
    // DR 오케스트레이션(계획 76 §3.1): 읽기 `cluster.read`(viewer), 쓰기·실행 `cluster.admin`
    // 복구 시험(계획 108): 읽기는 백업 읽기와 같게 루트 `system.read`, 바꾸기는 루트 `backup.restore` + 풀·네트워크(핸들러)
    ("GET", "/recovery-checks", Root(SystemRead)),
    ("POST", "/recovery-checks", Root(BackupRestore)),
    ("GET", "/recovery-checks/{key}", Root(SystemRead)),
    ("DELETE", "/recovery-checks/{key}", Root(BackupRestore)),
    (
        "POST",
        "/recovery-checks/{key}/actions/cancel",
        Root(BackupRestore),
    ),
    (
        "POST",
        "/recovery-checks/{key}/actions/cleanup",
        Root(BackupRestore),
    ),
    (
        "POST",
        "/recovery-checks/{key}/actions/promote",
        Root(BackupRestore),
    ),
    // 랜섬웨어 자동 대응(계획 203)
    ("GET", "/ransomware-policies", Root(ClusterRead)),
    ("POST", "/ransomware-policies", Root(ClusterAdmin)),
    ("GET", "/ransomware-policies/{key}", Root(ClusterRead)),
    ("PUT", "/ransomware-policies/{key}", Root(ClusterAdmin)),
    ("DELETE", "/ransomware-policies/{key}", Root(ClusterAdmin)),
    ("GET", "/ransomware-watch", List),
    ("GET", "/ransomware-incidents", List),
    (
        "GET",
        "/ransomware-incidents/{key}",
        Read(RansomwareIncident),
    ),
    (
        "POST",
        "/ransomware-incidents/{key}/actions/contain",
        Root(BackupLock),
    ),
    (
        "POST",
        "/ransomware-incidents/{key}/actions/release",
        Root(BackupLock),
    ),
    (
        "POST",
        "/ransomware-incidents/{key}/actions/close",
        Root(BackupLock),
    ),
    // 복구 증명(계획 202): 회차는 클러스터가 하므로 폴더 권한으로는 만들 수 없다.
    ("GET", "/recovery-proofs", Root(ClusterRead)),
    ("POST", "/recovery-proofs", Root(ClusterAdmin)),
    ("GET", "/recovery-proofs/{key}", Root(ClusterRead)),
    ("PUT", "/recovery-proofs/{key}", Root(ClusterAdmin)),
    ("DELETE", "/recovery-proofs/{key}", Root(ClusterAdmin)),
    (
        "POST",
        "/recovery-proofs/{key}/actions/run",
        Root(ClusterAdmin),
    ),
    ("GET", "/recovery-proofs/{key}/coverage", Root(ClusterRead)),
    ("GET", "/recovery-proofs/{key}/reports", Root(ClusterRead)),
    (
        "GET",
        "/recovery-proofs/{key}/reports/{number}",
        Root(ClusterRead),
    ),
    // 이동 입장 제어·클러스터 업그레이드(계획 118): 읽기 `cluster.read`, 바꾸기 `cluster.admin`
    ("GET", "/migrations", Root(ClusterRead)),
    ("GET", "/update-bundles", Root(ClusterRead)),
    ("POST", "/update-bundles", Root(ClusterAdmin)),
    ("DELETE", "/update-bundles/{key}", Root(ClusterAdmin)),
    (
        "POST",
        "/update-bundles/{key}/actions/prepare",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/update-bundles/{key}/actions/check-rollback",
        Root(ClusterAdmin),
    ),
    ("GET", "/cluster-upgrades/check", Root(ClusterRead)),
    ("POST", "/cluster-upgrades/preview", Root(ClusterRead)),
    ("GET", "/cluster-upgrades", Root(ClusterRead)),
    ("POST", "/cluster-upgrades", Root(ClusterAdmin)),
    ("GET", "/cluster-upgrades/{key}", Root(ClusterRead)),
    ("DELETE", "/cluster-upgrades/{key}", Root(ClusterAdmin)),
    (
        "POST",
        "/cluster-upgrades/{key}/actions/pause",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/cluster-upgrades/{key}/actions/resume",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/cluster-upgrades/{key}/actions/abort",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/cluster-upgrades/{key}/actions/retry",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/cluster-upgrades/{key}/actions/skip",
        Root(ClusterAdmin),
    ),
    ("GET", "/dr-plans", Root(ClusterRead)),
    ("POST", "/dr-plans", Root(ClusterAdmin)),
    ("GET", "/dr-plans/{key}", Root(ClusterRead)),
    ("PUT", "/dr-plans/{key}", Root(ClusterAdmin)),
    ("DELETE", "/dr-plans/{key}", Root(ClusterAdmin)),
    ("GET", "/dr-plans/{key}/report", Root(ClusterRead)),
    ("GET", "/dr-plans/{key}/runs", Root(ClusterRead)),
    ("GET", "/dr-runs/{key}", Root(ClusterRead)),
    ("POST", "/dr-plans/{key}/actions/test", Root(ClusterAdmin)),
    (
        "POST",
        "/dr-plans/{key}/actions/failover",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/dr-plans/{key}/actions/cleanup",
        Root(ClusterAdmin),
    ),
    ("POST", "/dr-plans/{key}/actions/cancel", Root(ClusterAdmin)),
    (
        "POST",
        "/dr-plans/{key}/actions/reprotect",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/dr-plans/{key}/actions/fence-source",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/dr-plans/{key}/actions/clear-fence",
        Root(ClusterAdmin),
    ),
    ("GET", "/dr-replicas", Root(ClusterRead)),
    ("GET", "/dr-replicas/{key}", Root(ClusterRead)),
    (
        "POST",
        "/dr-replicas/{key}/actions/pause",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/dr-replicas/{key}/actions/resume",
        Root(ClusterAdmin),
    ),
    (
        "POST",
        "/dr-replicas/{key}/actions/sync",
        Root(ClusterAdmin),
    ),
    ("GET", "/vmware-vms", Root(SystemRead)),
    ("GET", "/vmware-vms/{key}", Root(SystemRead)),
    ("POST", "/vmware-vms/{key}/retry", Root(VmCreate)),
    ("POST", "/vmware-vms/{key}/cancel", Root(VmCreate)),
    // 전환·되돌리기·마무리: 대상 폴더의 `vm.create`·`vm.power`(핸들러가 본다)
    ("POST", "/vmware-vms/{key}/cutover", Handler),
    ("POST", "/vmware-vms/{key}/revert", Handler),
    ("POST", "/vmware-vms/{key}/finalize", Handler),
    // VM 내보내기(계획 72 §12): 만들기는 VM의 `vm.export`(+ 풀 `storage.allocate` — 핸들러), 나머지는 내보낸 VM의 것
    ("POST", "/vms/{key}/export", Object(Vm, VmExport)),
    ("GET", "/vm-exports", List),
    ("GET", "/vm-exports/{key}", Read(Export)),
    ("DELETE", "/vm-exports/{key}", Object(Export, VmExport)),
    (
        "POST",
        "/vm-exports/{key}/download-link",
        Object(Export, VmExport),
    ),
    (
        "GET",
        "/vm-exports/{key}/download/{token}",
        Object(Export, VmExport),
    ),
    // 볼륨: 만들기는 풀 `storage.allocate`(핸들러), 볼륨은 붙은 VM 또는 풀을 따른다.
    ("GET", "/volumes", List),
    ("POST", "/volumes", Handler),
    ("POST", "/volumes/import", Handler),
    ("POST", "/volumes/import/check", Handler),
    // 풀 가져오기 폴더(계획 97): 원본·대상 풀의 `storage.allocate`(핸들러)
    ("POST", "/volumes/import/pool-file", Handler),
    ("GET", "/storage-pools/{key}/import-files", Handler),
    ("POST", "/volumes/download", Handler),
    // 조각 업로드(계획 77-8): 여는 것은 풀 `storage.allocate`(핸들러 — 옛 업로드와 같음), 그 뒤는 연 사람만(핸들러).
    ("GET", "/uploads", List),
    ("POST", "/uploads", Handler),
    ("GET", "/uploads/{id}", Handler),
    ("PUT", "/uploads/{id}", Handler),
    ("DELETE", "/uploads/{id}", Handler),
    ("POST", "/uploads/{id}/complete", Handler),
    ("GET", "/volumes/{key}", Read(Volume)),
    ("DELETE", "/volumes/{key}", Object(Volume, StorageAllocate)),
    (
        "POST",
        "/volumes/{key}/resize",
        Object(Volume, StorageAllocate),
    ),
    (
        "POST",
        "/volumes/{key}/flatten",
        Object(Volume, StorageAllocate),
    ),
    (
        "POST",
        "/volumes/{key}/reclaim",
        Object(Volume, StorageAllocate),
    ),
    // 공유 디스크 켜고 끄기(계획 121)
    (
        "PUT",
        "/volumes/{key}/shared",
        Object(Volume, StorageAllocate),
    ),
    // 디스크 옮기기(계획 121): 볼륨 풀의 `storage.allocate`, 대상 풀의 `storage.allocate`는 핸들러
    (
        "POST",
        "/volumes/{key}/move",
        Object(Volume, StorageAllocate),
    ),
    (
        "POST",
        "/volumes/{key}/move/-preview",
        Object(Volume, StorageAllocate),
    ),
    // 이미지 표시(계획 116)
    (
        "PUT",
        "/volumes/{key}/role",
        Object(Volume, StorageAllocate),
    ),
    // 볼륨 스냅샷(계획 88): 그 볼륨의 풀을 따른다. 찍기는 볼륨 풀의 `storage.allocate`(핸들러).
    ("GET", "/volume-snapshots", List),
    ("POST", "/volume-snapshots", Handler),
    ("GET", "/volume-snapshots/{key}", Read(VolumeSnapshot)),
    (
        "DELETE",
        "/volume-snapshots/{key}",
        Object(VolumeSnapshot, StorageAllocate),
    ),
    // 클러스터 사이 옮기기(계획 90-5): 받는 쪽 예약은 본문의 폴더·풀·네트워크(핸들러 — `vm.fleet_move`·`vm.create`·
    // `storage.allocate`·`network.assign`), 예약 뒤는 그 VM의 `vm.fleet_move`(핸들러 — 없는 VM은 `absent`), 원본 쪽은 VM의
    // `vm.fleet_move`
    ("POST", "/fleet/incoming", Handler),
    ("GET", "/fleet/incoming/{vm}", Handler),
    ("POST", "/fleet/incoming/{vm}/renew", Handler),
    ("POST", "/fleet/incoming/{vm}/wait", Handler),
    ("POST", "/fleet/incoming/{vm}/commit", Handler),
    ("POST", "/fleet/incoming/{vm}/abort", Handler),
    // 통로(계획 90-6 — OpenAPI 밖): 그 VM의 `vm.fleet_move`와 표를 핸들러가 본다.
    ("GET", "/fleet/incoming/{vm}/tunnel/{channel}", Handler),
    ("POST", "/vms/{key}/fleet-migrate", Object(Vm, VmFleetMove)),
    ("POST", "/vms/{key}/fleet-move", Object(Vm, VmFleetMove)),
    // 계획 183: 복사본에는 통신 내용이 그대로 있다(쓰기는 클러스터 관리자만)
    ("GET", "/port-mirrors", Root(ClusterRead)),
    ("POST", "/port-mirrors", Root(ClusterAdmin)),
    ("GET", "/port-mirrors/{key}", Root(ClusterRead)),
    ("PUT", "/port-mirrors/{key}", Root(ClusterAdmin)),
    ("DELETE", "/port-mirrors/{key}", Root(ClusterAdmin)),
    ("GET", "/vms/{key}/port-mirrors", Read(Vm)),
    // 흐름 관측(계획 89): 범위의 VM마다 `network.flows`(핸들러 — 못 보는 관측은 404)
    ("GET", "/flow-watches", List),
    ("POST", "/flow-watches", Handler),
    ("GET", "/flow-watches/{key}", Handler),
    ("PATCH", "/flow-watches/{key}", Handler),
    ("DELETE", "/flow-watches/{key}", Handler),
    // 흐름 읽기(계획 89-5): 기록한 VM마다 `network.flows`(핸들러가 줄을 거름), 규칙 맞은 수는 그룹 읽기와 같다.
    ("GET", "/flows", List),
    ("GET", "/flows/live", List),
    // 흐름 제안(계획 89-6): 관측과 같다 — 범위의 VM마다 `network.flows`(핸들러 — 못 보는 제안은 404)
    ("GET", "/flow-suggestions", List),
    ("POST", "/flow-suggestions", Handler),
    ("GET", "/flow-suggestions/{key}", Handler),
    ("PATCH", "/flow-suggestions/{key}", Handler),
    ("DELETE", "/flow-suggestions/{key}", Handler),
    ("POST", "/flow-suggestions/{key}/simulate", Handler),
    ("POST", "/flow-suggestions/{key}/apply", Handler),
    ("POST", "/flow-suggestions/{key}/enforce", Handler),
    ("GET", "/flow-suggestions/{key}/manifest", Handler),
    // 이미지 카탈로그
    // 루트 `system.read` 또는 공간 구성원(핸들러, 계획 102)
    ("GET", "/image-catalog", Handler),
    // 닿음(계획 116): 카탈로그 목록과 같이 루트 또는 공간 구성원(핸들러)
    ("GET", "/image-catalog/reachability", Handler),
    ("POST", "/image-catalog", Root(ClusterAdmin)),
    ("DELETE", "/image-catalog/{id}", Root(ClusterAdmin)),
    // 받을 풀 `storage.allocate`(핸들러)
    ("POST", "/image-catalog/{id}/download", Handler),
    // 폴더의 `vm.create`·`vm.container`와 루트 볼륨을 둘 풀(핸들러)
    ("POST", "/containers", Handler),
    // 콘솔·watch·감사
    ("GET", "/watch", Handler),
    ("GET", "/audit", Root(AuditRead)),
    ("GET", "/audit/verify", Root(AuditRead)),
    // 폴더(계획 62)
    ("GET", "/folders", List),
    // 부모 폴더(없으면 루트)의 `inventory.folder`(핸들러)
    ("POST", "/folders", Handler),
    ("GET", "/folders/{id}", Read(Folder)),
    // 이름은 그 폴더 `inventory.folder`, 부모는 양쪽 `inventory.move`, 할당량은 부모 `inventory.quota`(핸들러)
    ("PATCH", "/folders/{id}", Read(Folder)),
    ("DELETE", "/folders/{id}", Object(Folder, InventoryFolder)),
    // 대상 폴더 `inventory.move`, 항목마다 원본 쪽 `inventory.move`(핸들러)
    (
        "POST",
        "/folders/{id}/members",
        Object(Folder, InventoryMove),
    ),
    ("GET", "/folders/{id}/usage", Read(Folder)),
    // 인벤토리 조회(계획 83): 볼 수 있는 것만 센다·돌려준다(`root-<종류>`도 받으므로 핸들러가 폴더를 찾는다).
    ("GET", "/folders/counts", List),
    ("GET", "/folders/{id}/contents", List),
    ("GET", "/inventory/search", List),
    // 역할·그룹·grant·유효 권한(계획 62)
    ("GET", "/access-roles", Handler),
    ("POST", "/access-roles", Root(ClusterAdmin)),
    ("GET", "/access-roles/{key}", Handler),
    ("PUT", "/access-roles/{key}", Root(ClusterAdmin)),
    ("DELETE", "/access-roles/{key}", Root(ClusterAdmin)),
    ("GET", "/groups", Root(ClusterAdmin)),
    ("POST", "/groups", Root(ClusterAdmin)),
    ("GET", "/groups/{key}", Root(ClusterAdmin)),
    ("PUT", "/groups/{key}", Root(ClusterAdmin)),
    ("DELETE", "/groups/{key}", Root(ClusterAdmin)),
    // 대상의 `permission.modify`(위임·상승 막기는 핸들러)
    ("GET", "/grants", List),
    ("POST", "/grants", Handler),
    ("GET", "/grants/{id}", Handler),
    ("DELETE", "/grants/{id}", Handler),
    ("GET", "/permissions/mine", Handler),
    ("GET", "/permissions/effective", Handler),
    ("GET", "/permissions/who", Handler),
    // 위임자의 주체 찾기(계획 83): 어딘가의 `permission.modify`·2자 이상(핸들러)
    ("GET", "/principals", Handler),
    // 선언형 적용(계획 73 §13): 핸들러가 루트 `system.read`와 단계마다 그 종류·대상의 지금 권한을 본다. 내보내기는 볼 수
    // 있는 것만, 적용 묶음 보기는 루트 `system.read`, 지우기는 묶음 객체 모두의 바꾸기 권한.
    ("POST", "/apply", Handler),
    ("GET", "/manifests", List),
    ("GET", "/manifests/{kind}/{key}", Handler),
    ("DELETE", "/manifests/{kind}/{key}", Handler),
    ("GET", "/apply-sets", Root(SystemRead)),
    ("GET", "/apply-sets/{key}", Root(SystemRead)),
    ("DELETE", "/apply-sets/{key}", Handler),
    // 드리프트 받아들이기(계획 73 §12.5): 묶음 객체 모두의 바꾸기 권한(핸들러)
    ("POST", "/apply-sets/{key}/adopt", Handler),
    // 사용량(계획 87-4): 구간마다 그때 폴더의 `system.read`(지운 폴더는 루트) — 핸들러가 거른다. 지운 VM도 id로 보므로
    // 경로 객체를 찾지 않는다.
    ("GET", "/usage/vms", List),
    ("GET", "/usage/vms/{key}", Handler),
    ("GET", "/usage/folders", List),
    ("GET", "/usage/volumes", List),
    ("GET", "/usage/export", List),
    ("GET", "/usage/ledger", Root(ClusterRead)),
    // 설정 이력(계획 73 §12): 보기는 그 리소스를 지금 읽을 수 있는 것만(핸들러가 거른다), 되돌리기는 단계마다 그 종류·대상의
    // 지금 쓰기 권한(선언형 계획).
    ("GET", "/history", Handler),
    ("POST", "/history/restore", Handler),
    ("GET", "/history/{kind}/{key}", Handler),
    ("GET", "/history/{kind}/{key}/{revision}", Handler),
    ("POST", "/history/{kind}/{key}/restore", Handler),
];

/// (메서드, 경로 템플릿)의 규칙. HEAD는 GET으로 본다.
pub(crate) fn rule(method: &Method, path: &str) -> Option<Rule> {
    let method = if method == Method::HEAD {
        "GET"
    } else {
        method.as_str()
    };
    ROUTES
        .iter()
        .find(|(m, p, _)| *p == path && (*m == method || *m == "*"))
        .map(|(_, _, r)| *r)
}

/// 경로의 `{key}`가 가리키는 객체와 그 주인. 없으면 None(핸들러가 404를 낸다).
pub(crate) fn resolve(cluster: &Cluster, obj: Obj, key: &str) -> Result<Option<Found>, ApiError> {
    fn missing<S: ResourceSpec>(key: &str) -> String {
        format!("{} {key:?} not found", S::KIND.as_str())
    }
    fn get<S: ResourceSpec>(
        cluster: &Cluster,
        key: &str,
    ) -> Result<Option<orbivisor_cluster::Typed<S>>, ApiError> {
        match lookup::<S>(cluster, key) {
            Ok(found) => Ok(Some(found)),
            Err(e) if e.status == axum::http::StatusCode::NOT_FOUND => Ok(None),
            Err(e) => Err(e),
        }
    }
    let object = |target| Owned::object(target);
    Ok(match obj {
        Vm => get::<VmSpec>(cluster, key)?.map(|v| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&v)),
            missing: missing::<VmSpec>(key),
        }),
        Network => get::<NetworkSpec>(cluster, key)?.map(|n| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&n)),
            missing: missing::<NetworkSpec>(key),
        }),
        Router => get::<RouterSpec>(cluster, key)?.map(|r| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&r)),
            missing: missing::<RouterSpec>(key),
        }),
        FloatingIp => get::<FloatingIpSpec>(cluster, key)?.map(|f| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&f)),
            missing: missing::<FloatingIpSpec>(key),
        }),
        LoadBalancer => get::<LoadBalancerSpec>(cluster, key)?.map(|l| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&l)),
            missing: missing::<LoadBalancerSpec>(key),
        }),
        TlsCertificate => get::<TlsCertificateSpec>(cluster, key)?.map(|c| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&c)),
            missing: missing::<TlsCertificateSpec>(key),
        }),
        SharedFolder => get::<ShareSpec>(cluster, key)?.map(|s| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&s)),
            missing: missing::<ShareSpec>(key),
        }),
        S3Bucket => get::<BucketSpec>(cluster, key)?.map(|b| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&b)),
            missing: missing::<BucketSpec>(key),
        }),
        NetworkMigration => get::<NetworkMigrationSpec>(cluster, key)?.map(|m| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&m)),
            missing: missing::<NetworkMigrationSpec>(key),
        }),
        StoragePool => get::<StoragePoolSpec>(cluster, key)?.map(|p| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&p)),
            missing: missing::<StoragePoolSpec>(key),
        }),
        Node => get::<orbivisor_types::node::NodeSpec>(cluster, key)?.map(|n| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&n)),
            missing: missing::<orbivisor_types::node::NodeSpec>(key),
        }),
        SecurityGroup => get::<orbivisor_types::security_group::SecurityGroupSpec>(cluster, key)?
            .map(|g| Found {
                owned: object(crate::authz::AuthzObject::authz_target(&g)),
                missing: missing::<orbivisor_types::security_group::SecurityGroupSpec>(key),
            }),
        NodeGroup => get::<orbivisor_types::gpu::NodeGroupSpec>(cluster, key)?.map(|g| Found {
            owned: object(crate::authz::AuthzObject::authz_target(&g)),
            missing: missing::<orbivisor_types::gpu::NodeGroupSpec>(key),
        }),
        Folder => get::<FolderSpec>(cluster, key)?.map(|f| Found {
            owned: object(AuthzTarget::Folder(f.id)),
            missing: missing::<FolderSpec>(key),
        }),
        Export => match get::<VmExportSpec>(cluster, key)? {
            None => None,
            Some(e) => Some(Found {
                owned: object(Owners::around_export(cluster, e.spec.vm)?),
                missing: missing::<VmExportSpec>(key),
            }),
        },
        RansomwareIncident => match get::<RansomwareIncidentSpec>(cluster, key)? {
            None => None,
            Some(i) => Some(Found {
                owned: object(Owners::around_export(cluster, i.spec.vm)?),
                missing: missing::<RansomwareIncidentSpec>(key),
            }),
        },
        VolumeSnapshot => match get::<VolumeSnapshotSpec>(cluster, key)? {
            None => None,
            Some(v) => Some(Found {
                owned: object(Owners::around_volume_snapshot(cluster, v.spec.volume)?),
                missing: missing::<VolumeSnapshotSpec>(key),
            }),
        },
        VmImport => get::<VmImportSpec>(cluster, key)?.map(|i| Found {
            owned: object(Owners::import(i.id)),
            missing: missing::<VmImportSpec>(key),
        }),
        Volume => match get::<VolumeSpec>(cluster, key)? {
            None => None,
            Some(v) => Some(Found {
                owned: object(Owners::around_volume(
                    cluster,
                    &crate::authz::VolumeSpecRef::of(&v.name, &v.spec),
                )?),
                missing: missing::<VolumeSpec>(key),
            }),
        },
        Backup => match get::<BackupSpec>(cluster, key)? {
            None => None,
            Some(b) => {
                let folder = match cluster.get::<VmSpec>(b.spec.vm)? {
                    Some(vm) => vm.spec.folder,
                    None => b.spec.vm_spec.folder,
                };
                Some(Found {
                    owned: object(AuthzTarget::Object {
                        kind: VmSpec::KIND,
                        id: b.spec.vm,
                        folder,
                    }),
                    missing: missing::<BackupSpec>(key),
                })
            }
        },
        Task => match get::<TaskSpec>(cluster, key)? {
            None => None,
            Some(t) => Some(Found {
                owned: Owners::around_task(cluster, &t.spec)?.task(&t.spec),
                missing: missing::<TaskSpec>(key),
            }),
        },
    })
}

/// 규칙을 확인한다.
pub(crate) fn check(
    state: &AppState,
    principal: &Principal,
    rule: Rule,
    key: Option<&str>,
) -> Result<(), ApiError> {
    let (obj, privilege) = match rule {
        Public | Handler | List => return Ok(()),
        // SCIM 토큰은 사용자가 아니다. 미들웨어가 따로 본다.
        Scim => return Err(ApiError::forbidden()),
        // 플러그인 권한 검사(`Authorizer`)를 쓰면 루트 확인은 핸들러의 `AppState::authorize`가 플러그인으로 한다.
        Root(p) if state.authorizer.builtin() => return state.authz.require_root(principal, p),
        Root(_) => return Ok(()),
        Read(obj) => (obj, None),
        Object(obj, p) => (obj, Some(p)),
    };
    let Some(key) = key else {
        return Err(ApiError::internal(format!(
            "route rule {rule:?} without a path key"
        )));
    };
    let Some(found) = resolve(&state.cluster, obj, key)? else {
        // 없는 객체는 핸들러가 늘 같은 404를 낸다.
        return Ok(());
    };
    let privilege = privilege.unwrap_or(found.owned.read);
    state.authz.require(principal, privilege, &found)
}

/// 경로표 미들웨어. 라우트가 맞은 요청만 보고(`route_layer`), 인증한 주체를 요청에 넣어 핸들러가 다시 인증하지 않게 한다.
pub(crate) async fn layer(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let Some(template) = req
        .extensions()
        .get::<MatchedPath>()
        .map(|m| crate::audit::api_path(m.as_str()).to_string())
    else {
        return next.run(req).await;
    };
    let Some(rule) = rule(req.method(), &template) else {
        tracing::error!(method = %req.method(), path = %template, "route without an authorization rule");
        return ApiError::forbidden().into_response();
    };
    if rule == Public {
        return next.run(req).await;
    }
    let (mut parts, body) = req.into_parts();
    if rule == Scim {
        return match scim_caller(&state, &mut parts, &template, body).await {
            Ok((caller, body)) => {
                parts.extensions.insert(caller);
                next.run(Request::from_parts(parts, body)).await
            }
            Err(e) => e.into_response(),
        };
    }
    let principal = match Principal::from_request_parts(&mut parts, &state).await {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let key = match RawPathParams::from_request_parts(&mut parts, &state).await {
        Ok(params) => params.iter().next().map(|(_, v)| v.to_string()),
        Err(_) => None,
    };
    if let Err(e) = check(&state, &principal, rule, key.as_deref()) {
        return e.into_response();
    }
    // 토큰 레이블 울타리(계획 88 §7.5)
    let obj = match rule {
        Read(obj) | Object(obj, _) => Some(obj),
        _ => None,
    };
    if let Err(e) = crate::fence::check_route(
        &state,
        &principal,
        &parts.method,
        &template,
        obj,
        key.as_deref(),
    ) {
        return e.into_response();
    }
    // 부하 분산 프록시 VM(계획 178)
    if let Err(e) = crate::lb_proxy::check_route(&state, &parts.method, &template, key.as_deref()) {
        return e.into_response();
    }
    // 감사 로그를 쓰지 못하는 노드(계획 151-2): 인증·권한을 통과한 뒤에 봐 익명 요청에 상태를 알리지 않는다.
    let body = match refuse_unaudited(&state, &parts, &template, body).await {
        Ok(body) => body,
        Err(e) => return e.into_response(),
    };
    parts.extensions.insert(principal);
    next.run(Request::from_parts(parts, body)).await
}

/// SCIM 요청의 토큰을 확인하고, 다른 쓰기처럼 감사할 수 없으면 거절한다.
async fn scim_caller(
    state: &Arc<AppState>,
    parts: &mut axum::http::request::Parts,
    template: &str,
    body: axum::body::Body,
) -> Result<(crate::scim::ScimCaller, axum::body::Body), crate::scim::ScimError> {
    let realm = RawPathParams::from_request_parts(parts, state)
        .await
        .ok()
        .and_then(|params| params.iter().next().map(|(_, v)| v.to_string()))
        .unwrap_or_default();
    let caller = crate::scim::authenticate(state, parts, &realm)?;
    let body = refuse_unaudited(state, parts, template, body).await?;
    Ok((caller, body))
}

/// 감사에 남는 `GET`: 미들웨어([`crate::audit::layer`])가 적는 것과 핸들러가 따로 적는 것
/// (`record_action`·`record_stream`). OIDC 콜백은 로그인이라 뺀다.
const AUDITED_READS: &[&str] = &[
    "/vms/{key}/console",
    "/principals",
    "/cluster/state-backup/files/{name}",
    "/backup-data/{id}/firmware/{kind}",
    "/vms/{key}/logs",
    "/nodes/{key}/logs",
    "/diagnose",
    "/os-patches/script",
    "/usage/export",
    "/vm-exports/{key}/download/{token}",
    "/file-restore/sessions/{id}/download/{token}",
];

/// 감사 로그에 남는 요청인지. 아무것도 바꾸지 않아 적지 않는 미리 확인과 업로드 조각은 아니다.
pub(crate) fn audited(method: &Method, template: &str, path: &str) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return AUDITED_READS.contains(&template)
            || (template == "/remotes/{key}/api/{*path}" && crate::remote_proxy::is_console(path));
    }
    !crate::audit::quiet_route(method, template)
}

/// 설정이 `block`이고 이 노드가 감사 로그를 쓰지 못하면 감사에 남는 요청을 503으로 거절한다. 되돌리는 설정 하나
/// ([`crate::settings::is_audit_unblock`])만 받는다 — 그것을 보려고 읽은 본문은 돌려준다.
async fn refuse_unaudited(
    state: &AppState,
    parts: &axum::http::request::Parts,
    template: &str,
    body: axum::body::Body,
) -> Result<axum::body::Body, ApiError> {
    use orbivisor_types::settings::AuditOnFailure;
    /// 되돌리는 설정의 본문은 이보다 훨씬 짧다.
    const UNBLOCK_BYTES: usize = 1024;
    let Some(failing) = state.audit.failing() else {
        return Ok(body);
    };
    if !audited(&parts.method, template, parts.uri.path())
        || crate::settings::current(&state.cluster)?
            .spec
            .audit()
            .on_failure
            != AuditOnFailure::Block
    {
        return Ok(body);
    }
    if parts.method == Method::PATCH
        && template == "/settings"
        && let Ok(bytes) = axum::body::to_bytes(body, UNBLOCK_BYTES).await
        && crate::settings::is_audit_unblock(&bytes)
    {
        return Ok(bytes.into());
    }
    // 거절만으로 대기열이 차지 않게 줄로 쌓지 않는다.
    state.audit.count_refused();
    crate::audit::note_quiet(parts);
    let mut e = ApiError::new(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "audit_unavailable",
        format!(
            "this node cannot write its audit log ({}) and the cluster is set to refuse changes that cannot be recorded; use another node or fix the disk",
            failing.reason.as_str()
        ),
    );
    e.retry_after = Some(5);
    Err(e)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// OpenAPI 문서의 (메서드, 경로) 모두
    fn documented() -> BTreeSet<(String, String)> {
        let doc = crate::openapi();
        let mut out = BTreeSet::new();
        for (path, item) in doc.paths.paths {
            for (method, op) in [
                ("GET", &item.get),
                ("POST", &item.post),
                ("PUT", &item.put),
                ("PATCH", &item.patch),
                ("DELETE", &item.delete),
                ("HEAD", &item.head),
                ("OPTIONS", &item.options),
                ("TRACE", &item.trace),
            ] {
                if op.is_some() {
                    out.insert((method.to_string(), path.clone()));
                }
            }
        }
        out
    }

    /// 설계 §8·§14: OpenAPI의 모든 경로에 규칙이 있다(없으면 미들웨어가 403으로 막지만 시험이 먼저 잡는다).
    #[test]
    fn every_openapi_path_has_a_rule() {
        let missing: Vec<_> = documented()
            .into_iter()
            .filter(|(m, p)| rule(&Method::from_bytes(m.as_bytes()).unwrap(), p).is_none())
            .collect();
        assert!(missing.is_empty(), "routes without a rule: {missing:?}");
    }

    /// 표에 문서에 없는 낡은 경로가 없고(문서에 넣지 않는 원격 중계 `*`와 옮기기 통로만), 같은 (메서드, 경로)가 두 번 없다.
    #[test]
    fn every_rule_is_a_documented_route() {
        let documented = documented();
        let mut seen = BTreeSet::new();
        for (m, p, _) in ROUTES {
            assert!(seen.insert((*m, *p)), "duplicate rule {m} {p}");
            if *m == "*" {
                assert!(*p == "/remotes/{key}/api/{*path}" || p.starts_with("/scim/v2/{realm}/"));
                continue;
            }
            if *p == "/fleet/incoming/{vm}/tunnel/{channel}" {
                continue;
            }
            assert!(
                documented.contains(&(m.to_string(), p.to_string())),
                "rule for an unknown route {m} {p}"
            );
        }
    }

    /// 객체 규칙은 경로에 객체 인자가 있다. 쓰기 경로는 `system.read`만으로 열리지 않는다.
    #[test]
    fn object_rules_have_a_path_key_and_writes_need_more_than_read() {
        for (m, p, r) in ROUTES {
            if matches!(r, Read(_) | Object(..)) {
                assert!(p.contains('{'), "{m} {p} has no key");
            }
            if matches!(
                r,
                Root(Privilege::SystemRead) | Object(_, Privilege::SystemRead)
            ) {
                assert_eq!(*m, "GET", "{m} {p} opens a write with system.read");
            }
            if *m != "GET" && *m != "*" {
                assert!(
                    !matches!(r, Read(_) | List | Root(Privilege::SystemRead))
                        || *p == "/folders/{id}"
                        // 볼륨 붙이기·떼기(계획 88): 핸들러가 `vm.disk` 또는 `vm.config`를 본다.
                        || p.starts_with("/vms/{key}/disks"),
                    "{m} {p} is a write guarded by read only"
                );
            }
        }
    }

    /// 계획 151-4: 경로표 전부에서 감사자와 viewer의 권한이 갈리는 곳은 감사 읽기 둘뿐이고, 감사자가 권한으로 여는 쓰기는
    /// viewer의 것과 같다.
    #[test]
    fn auditor_differs_from_viewer_only_on_the_audit_routes() {
        use orbivisor_types::auth::Role;
        use orbivisor_types::authz::builtin_privileges;
        let (viewer, auditor) = (
            builtin_privileges(Role::Viewer),
            builtin_privileges(Role::Auditor),
        );
        let differ: Vec<_> = ROUTES
            .iter()
            .filter(|(_, _, r)| {
                matches!(r, Root(p) | Object(_, p) if viewer.contains(*p) != auditor.contains(*p))
            })
            .map(|(m, p, _)| (*m, *p))
            .collect();
        assert_eq!(differ, [("GET", "/audit"), ("GET", "/audit/verify")]);
    }

    #[test]
    fn head_follows_get_and_any_matches_every_method() {
        assert_eq!(rule(&Method::HEAD, "/vms"), Some(List));
        assert_eq!(
            rule(&Method::PATCH, "/remotes/{key}/api/{*path}"),
            Some(Handler)
        );
        assert_eq!(rule(&Method::GET, "/no/such/route"), None);
    }
}
