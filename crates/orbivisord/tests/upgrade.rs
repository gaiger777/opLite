//! 롤링 업그레이드 시험(계획 79 §2): 앞 판 orbivisord(환경 변수 `ORBIVISOR_UPGRADE_FROM` — 앞 판 `orbivisord`가 든
//! 디렉터리)로 노드 셋을 띄워 사용자·토큰·dir 풀·백업 풀·볼륨·VM(켜지 않는다)·백업·알림 대상·경보 규칙을 만든 뒤, 한 노드씩
//! SIGTERM으로 멈추고 지금 판으로 다시 켠다. 각 단계에서
//! - 켜진 모든 노드로 읽기·쓰기(VM 만들기·지우기)가 되고, 앞 판에서 만든 자료(`id`·`spec`)가 그대로 읽히며 토큰이 통한다.
//! - 리더를 멈추면 다른 노드가 리더가 된다.
//! - 새 기능 = 이 빌드의 `FEATURES` − 앞 판 노드가 알린 기능. 그 가운데 `alert-safety`(대상 없는 경보 규칙)가 있으면(앞 판이
//!   계획 78) 섞인 판에서 그 쓰기가 새 노드에서 409 `cluster_upgrading`, 옛 노드에서 "give 1-16 targets"이고 기본 안전 규칙이
//!   깔리지 않는다. 새 기능이 없으면(앞 판이 같은 기능을 안다) 섞인 판 단언은 건너뛴다 — 다음 판의 새 기능 단언은 그 판이 더한다.
//!
//! 모두 바꾼 뒤에는 모든 노드가 이 빌드의 기능을 다 알리고, 기본 안전 규칙이 깔려 있으며, 대상 없는 규칙·기본 규칙에 대상
//! 붙이기·백업 잠금 정책(계획 78)이 된다. 마지막으로 노드 하나를 앞 판으로 되돌려 켠다(되돌리기는 지원하지 않는다 — 아래
//! `downgrade` 참고).
//!
//! 앞 판은 CI `upgrade` 작업이 고른다: PR이면 기준 가지(main)의 끝, main에 push면 push 전 main 끝(`github.event.before`, 없으면
//! `HEAD^1`). 늘 "직전 main → 이 커밋"이고, 릴리스에서 릴리스로 건너뛰는 업그레이드는 보지 않는다. 새 기능마다 섞인 판 단언이
//! 있어야 한다(`MIXED_CHECKED`).
//!
//! `ORBIVISOR_UPGRADE_FROM=… cargo test -p orbivisord --features upgrade-it --test upgrade -- --nocapture`
//! (qemu-img가 필요하다. 환경 변수가 없으면 건너뛴다 — CI `upgrade` 작업)
#![cfg(feature = "upgrade-it")]

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Daemon, eventually};
use orbivisor_types::alert::{DEFAULT_RULE_LABEL, default_safety_rules};
use orbivisor_types::node::{
    AI_ASSISTANT, AI_LOG_TOOLS, AI_MCP_CLIENT, AI_MCP_SERVER, AI_OPENAI_COMPATIBLE, AI_REMEDIATION,
    ALERT_SAFETY, ALERT_SILENCE, API_TOKEN_POLICY, AUDIT_CHAIN, AUDIT_HARDENING, BACKUP_API,
    CA_LOCK, CAPACITY_FORECAST, CEPH_CRUSH_TOPOLOGY, CEPH_FS, CEPH_KEY_ROTATION, CEPH_LIFECYCLE,
    CEPH_MAINTENANCE, CEPH_POOL_CHANGE, CEPH_POOL_POLICY, CEPH_S3, CLONE_SNAPSHOT, CLUSTER_UPGRADE,
    CONFIDENTIAL_VM, CONTAINER_VM, CONTAINERS, DEPLOY_GPUS, DISK_ENCRYPTION, DISK_MOVE, DPM,
    DR_REPLICATION, ENCRYPTED_DISK_MOVE, EVPN_ZONE, FC_SAN, FEATURES, FOLDER_HOSTS,
    FOLDER_WORKSPACES, FREE_PAGE_REPORTING, GPU, GPU_DEFAULT_POLICY, GUEST_AGENT_UPDATE,
    GUEST_TOOLS, GUEST_TOOLS_INJECT, GUEST_TOOLS_RERUN, HA_FLAP, HA_LIVE_ENABLE, HARDENED_VM,
    HARDWARE_HEALTH, HOST_RESERVE, HOST_TRUST, IMAGE_LIBRARY, KERNEL_IPAM, LB_AUTOSCALE,
    LB_METRICS, LB_PROXY, LB_TLS, LICENSE_KEYS, LIVE_NIC_IP, LOCKDOWN, LOGIN_POLICY,
    MEMORY_RECLAIM, METRICS_STREAM, MIGRATE_MACHINE_PIN, NETWORK_ZONES, NIC_ALLOWED_ADDRESSES,
    NIC_MULTIQUEUE, NODE_LOGS, OS_PATCHING, OVN_CA, OVN_PINS, PDU_FENCE, PDU_POWER,
    POOL_IMPORT_FILES, PORT_MIRROR, POWER_METRICS, RANSOMWARE_GUARD, RECOVERY_CHECK,
    RECOVERY_PROOF, RESTORE_RUNNING_ON, ROLE_MENUS, ROUTER_BGP, ROUTER_POLICIES, RULE_BUILDER,
    S3_BUCKETS, SAML_SCIM, SAN_CONNECT, SDN_BUILTIN, SDN_FAILOVER, SEALED_SECRETS,
    SECURITY_ADVISORIES, SHARED_DISKS, SHARED_FOLDERS, SINGLE_VOTER, SNAPSHOT_TIME, SPACES_ONLY,
    STATE_BACKUP, STORAGE_BALANCE, TRUST_PLACEMENT, UPDATE_BUNDLES, UPGRADE_ROLLBACK, USAGE_ENERGY,
    USB_REDIRECT, VM_BATCH, VM_FT, VM_SERIAL_LOG, VOLUME_RECLAIM, VOLUME_WIPE, WIRE_ENCRYPTION,
};
use serde_json::Value;

/// 섞인 판 단언이 있는 기능. 앞 판에 없던 기능(새 기능)이 여기 없으면 시험이 실패한다 — 새 기능을 더하는 계획은 그 기능이 섞인
/// 판에서 막히는지 보는 단언을 아래 `mixed_checks`에 더하고 이 목록에 적는다(리뷰 2 I6).
const MIXED_CHECKED: &[&str] = &[
    ALERT_SAFETY,
    OVN_CA,
    // 계획 173: OVN 인증서를 고정하지 않고 OVN CA를 그대로 둔다
    OVN_PINS,
    // 계획 175: 컨테이너 만들기가 섞인 판에서 409
    CONTAINERS,
    // 계획 176: 강한 격리도 섞인 판에서 409
    CONTAINER_VM,
    // 계획 177: 무중단 이중화를 켠 VM도 섞인 판에서 409
    VM_FT,
    // 계획 179: 앞 판 확인(롤백)이 섞인 판에서 409
    UPGRADE_ROLLBACK,
    // 계획 181: NVMe 접속이 든 풀이 섞인 판에서 409
    SAN_CONNECT,
    // 계획 189: 볼륨 그룹 늘리기가 섞인 판에서 409
    FC_SAN,
    // 계획 190: 스냅샷 공간 회수가 섞인 버전에서 409
    VOLUME_RECLAIM,
    // 계획 192: 설정 `storage_balance`가 섞인 버전에서 409
    STORAGE_BALANCE,
    // 계획 193: SAML 영역 만들기가 섞인 버전에서 409
    SAML_SCIM,
    // 계획 194: CephFS 풀 만들기와 공유 폴더 만들기가 섞인 버전에서 409
    CEPH_FS,
    // 계획 195: S3 켜기도 섞인 버전에서 409
    CEPH_S3,
    // 계획 195 2부: 버킷 만들기가 섞인 버전에서 409
    S3_BUCKETS,
    // 계획 196: 사슬 이름이 든 백업 세션이 섞인 버전에서 409
    DR_REPLICATION,
    // 계획 202: 정기 복구 테스트 만들기와 그 경보 조건이 섞인 버전에서 409
    RECOVERY_PROOF,
    // 계획 203: 랜섬웨어 대응 정책과 그 경보 조건이 섞인 버전에서 409
    RANSOMWARE_GUARD,
    // 계획 204: AI 조치 제안 정책과 그 경보 조건이 섞인 버전에서 409
    AI_REMEDIATION,
    // 계획 205: 신뢰된 노드를 요구하는 폴더와 그 경보 조건이 섞인 버전에서 409
    TRUST_PLACEMENT,
    // 예약 스냅샷의 시각이 든 VM이 섞인 버전에서 409
    SNAPSHOT_TIME,
    SHARED_FOLDERS,
    // 계획 199: 게스트 OS 패치와 그 경보 조건이 섞인 버전에서 409(노드 OS 패치와 설정 `os_patches`는 API 시험이 본다)
    OS_PATCHING,
    // 역할별 메뉴: 설정 `hidden_menus`가 섞인 버전에서 409
    ROLE_MENUS,
    // 계획 182~185·187·188: 켜기·만들기와 그 경보 조건이 섞인 버전에서 409. 라우터의 BGP 켜기와 설정 `memory_reclaim`은 보지
    // 않는다(BGP는 경보 조건, 메모리 회수는 VM의 보장과 경보 조건만).
    WIRE_ENCRYPTION,
    PORT_MIRROR,
    ROUTER_BGP,
    EVPN_ZONE,
    USB_REDIRECT,
    MEMORY_RECLAIM,
    // 계획 186: 바깥에서 부르는 길이 없다. 섞인 버전에서 자동 관리자가 하지 않는 것은 `sdn::auto`의 시험
    // `a_dead_sole_central_is_rebuilt`가 본다.
    SDN_FAILOVER,
    CAPACITY_FORECAST,
    FOLDER_WORKSPACES,
    RULE_BUILDER,
    HARDWARE_HEALTH,
    AI_ASSISTANT,
    SDN_BUILTIN,
    POWER_METRICS,
    DPM,
    USAGE_ENERGY,
    GPU,
    DEPLOY_GPUS,
    GPU_DEFAULT_POLICY,
    GUEST_TOOLS,
    POOL_IMPORT_FILES,
    FOLDER_HOSTS,
    SPACES_ONLY,
    METRICS_STREAM,
    FREE_PAGE_REPORTING,
    DISK_ENCRYPTION,
    HARDENED_VM,
    HOST_TRUST,
    CONFIDENTIAL_VM,
    // 계획 104: 잠금 경보 조건이 섞인 판에서 409(계획 114의 판 건너뛰기 시험이 빠진 단언을 찾음)
    LOCKDOWN,
    // 계획 107: `/network-zones`·커널 네트워크 서브넷이 섞인 판에서 409
    NETWORK_ZONES,
    KERNEL_IPAM,
    // 계획 108: 복구 시험 경보 규칙이 섞인 판에서 409(시험 API는 108-2)
    RECOVERY_CHECK,
    // 계획 111-2: `/alert-silences`가 섞인 판에서 409
    ALERT_SILENCE,
    // 계획 113: 백업 세션 열기가 섞인 판에서 409(계획 114의 판 건너뛰기 시험이 빠진 단언을 찾음)
    BACKUP_API,
    // 계획 116: 설정 `images`가 섞인 판에서 409
    IMAGE_LIBRARY,
    // 계획 117: 장애 미리보기·노드 불안정 경보 규칙·플랩 설정이 섞인 판에서 409
    HA_FLAP,
    // 계획 118: `/cluster-upgrades`·설정 `migration`이 섞인 판에서 409
    CLUSTER_UPGRADE,
    // 계획 119: `/license/keys`가 섞인 판에서 409
    LICENSE_KEYS,
    // 계획 123: `/pdus`가 섞인 판에서 409
    PDU_POWER,
    // 계획 121: 볼륨 옮기기·공유 디스크가 섞인 판에서 409
    DISK_MOVE,
    SHARED_DISKS,
    // 계획 122: API 토큰 정책 설정이 섞인 판에서 409
    API_TOKEN_POLICY,
    // 계획 124: `/vm-batches`가 섞인 판에서 409
    VM_BATCH,
    // 계획 125-1: AI 도우미의 OpenAI 호환 공급자 저장이 섞인 판에서 409
    AI_OPENAI_COMPATIBLE,
    // 계획 125-2: MCP 서버 켜기가 섞인 판에서 409
    AI_MCP_SERVER,
    // 계획 125-3: 바깥 MCP 서버 등록이 섞인 판에서 409
    AI_MCP_CLIENT,
    // 계획 128: 에이전트로 적용이 섞인 판에서 409(켜진 VM의 주소 바꾸기는 지금처럼 409 `vm_running`)
    LIVE_NIC_IP,
    // 계획 139-1: NIC 큐(`queues`)가 있는 VM 만들기가 섞인 판에서 409
    NIC_MULTIQUEUE,
    // 계획 130-2: Ceph OSD 빼기·바꾸기, mon·mgr 빼기가 섞인 판에서 409
    CEPH_LIFECYCLE,
    CEPH_MAINTENANCE,
    CEPH_POOL_POLICY,
    // 계획 127-5: 풀의 지울 때 지우기가 섞인 판에서 409
    VOLUME_WIPE,
    // 계획 127-1: 감사 사슬 경보 규칙이 섞인 판에서 409, 사슬 확인은 옛 노드를 `unsupported`로
    AUDIT_CHAIN,
    // 계획 127: 비밀번호·세션 정책과 로그인 경고문 설정이 섞인 판에서 409
    LOGIN_POLICY,
    // 계획 135: 목록의 HA 켜기·끄기(`POST /vms/{key}/ha`)가 섞인 판에서 409(켜진 VM의 HA 켜기는 PUT이 지금처럼 409 `vm_running`)
    HA_LIVE_ENABLE,
    // 계획 131-1: 이미 있는 Ceph 풀의 정책 바꾸기가 섞인 판에서 409
    CEPH_POOL_CHANGE,
    // 계획 131-2: CRUSH 맞추기와 랙 장애 영역이 섞인 판에서 409
    CEPH_CRUSH_TOPOLOGY,
    // 계획 131-3: 클라이언트 키 바꾸기·옛 키 지우기가 섞인 판에서 409
    CEPH_KEY_ROTATION,
    // 계획 139-3: 정책이 든 라우터 만들기가 섞인 판에서 409
    ROUTER_POLICIES,
    // 계획 138-1: 새 노드에서 옛 노드의 로그를 읽으면 409 `node_too_old`
    NODE_LOGS,
    // 계획 138-2: 옛 노드에 놓인 VM의 로그 읽기가 409 `node_too_old`
    VM_SERIAL_LOG,
    // 계획 139-2: NIC 허용 주소가 섞인 판에서 409
    NIC_ALLOWED_ADDRESSES,
    // 계획 140: 에이전트 업데이트가 섞인 판에서 409
    GUEST_AGENT_UPDATE,
    // 계획 141: 섞인 판의 다시 깔기는 표 없이(옛 노드가 상태를 풀 수 있게)
    GUEST_TOOLS_RERUN,
    // 2026-12-21: 옛 노드는 투표 멤버 상한 1을 모른다. 설정 `voters` 1은 400(계획 142-4 — 3·5만)
    SINGLE_VOTER,
    // 계획 143-4: 섞인 판에서는 옛 노드가 기능을 알리지 않아 QEMU 판 사이 라이브 이동을 받지 않는다(같은 판만)
    MIGRATE_MACHINE_PIN,
    // 계획 143-5b: 권고 파일 가져오기가 섞인 판에서 409
    SECURITY_ADVISORIES,
    // 계획 143-2: 상태 백업 설정이 섞인 판에서 409(옛 노드는 새 종류·Task를 풀지 못한다)
    STATE_BACKUP,
    // 계획 145: 암호화 볼륨 옮기기가 섞인 판에서 409(미리보기의 문제 줄)
    ENCRYPTED_DISK_MOVE,
    // 계획 147: 노드의 호스트 예약 메모리 설정이 섞인 판에서 409
    HOST_RESERVE,
    // 계획 138-4: AI 도우미의 도구 묶음 `logs` 켜기가 섞인 판에서 409(2026-12-24 판 건너뛰기 시험이 빠진 단언을 찾음)
    AI_LOG_TOOLS,
    // 계획 96-8: 템플릿에 에이전트 넣기가 섞인 판에서 409
    GUEST_TOOLS_INJECT,
    // 계획 143 남은 빈틈: 옛 노드가 기능을 알리지 않아 복구 보류에 `running_on`을 적지 않는다(위와 같이 찾음)
    RESTORE_RUNNING_ON,
    // 계획 151-4: 감사자(`auditor`) 사용자 만들기가 섞인 판에서 409(옛 노드는 그 역할을 풀지 못한다)
    AUDIT_HARDENING,
    // 계획 152: 업데이트 묶음 올리기가 섞인 판에서 409(본문을 보기 전에)
    UPDATE_BUNDLES,
    // 계획 154: 강제 차단 방법 `pdu` 저장이 섞인 판에서 409(콘센트 매핑을 보기 전에)
    PDU_FENCE,
    // 계획 157: 켜진 VM의 복제(`auto_snapshot`)가 섞인 판에서 409
    CLONE_SNAPSHOT,
    // 계획 156: 부하 분산 자동 확장 설정이 섞인 판에서 409(SDN·원본을 보기 전에)
    LB_AUTOSCALE,
    // 계획 178: 부하 분산 경보 조건 둘이 섞인 버전에서 409
    LB_METRICS,
    // 계획 178-2: 프록시 방식의 부하 분산기 만들기와 그 경보 조건이 섞인 버전에서 409
    LB_PROXY,
    // 계획 178-3: 인증서 올리기와 그 경보 조건이 섞인 버전에서 409
    LB_TLS,
    // 계획 171: CA 교체가 섞인 판에서 409
    CA_LOCK,
    // 계획 172: 저장된 비밀 잠그기 켜기가 섞인 판에서 409(옛 노드는 잠근 값을 비밀번호로 쓴다)
    SEALED_SECRETS,
];

/// 저장소 개발 키로 서명한 노드 기준 `opl2` 키(1년)
fn dev_license_key() -> String {
    use orbivisor_types::subscription::{
        Level, LicensePayloadV2, Metric, Term, decode_private_key, sign_v2,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    sign_v2(
        &decode_private_key(include_str!(
            "../../orbivisor-types/tests/fixtures/dev-license.key"
        ))
        .unwrap(),
        &LicensePayloadV2 {
            id: "upgrade-probe".into(),
            customer: "Upgrade".into(),
            level: Level::Standard,
            metric: Metric::Node,
            quantity: 8,
            term: Term::Subscription,
            issued_at: now,
            starts_at: None,
            expires_at: Some(now + 365 * 86_400),
            support_until: None,
            cluster_id: None,
            replaces: vec![],
        },
    )
    .unwrap()
}

/// 기본 안전 규칙은 리더의 경보 평가(5초 간격)가 깐다.
const SLOW: Duration = Duration::from_secs(60);

/// 앞 판 orbivisord. 환경 변수가 없으면 None(시험을 건너뛴다).
fn old_binary() -> Option<PathBuf> {
    let dir = std::env::var_os("ORBIVISOR_UPGRADE_FROM")?;
    let binary = PathBuf::from(dir).join("orbivisord");
    assert!(binary.is_file(), "{} is not a file", binary.display());
    Some(binary)
}

/// `what`이 맞을 때까지 `within` 동안 다시 본다.
async fn wait_for<F, Fut>(what: &str, within: Duration, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + within;
    while !check().await {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// `d`가 보는 리더의 이름(모르면 None)
async fn leader(d: &Daemon) -> Option<String> {
    let view = d.ctl_json(&["cluster", "status"]).await;
    view["members"]
        .as_array()?
        .iter()
        .find(|m| m["id"] == view["leader"])?["name"]
        .as_str()
        .map(str::to_string)
}

/// `d`가 보는 노드 `name`이 알리는 기능
async fn features_of(d: &Daemon, name: &str) -> Vec<String> {
    let node = d.ctl_json(&["node", "get", name]).await;
    node["status"]["features"]
        .as_array()
        .map(|f| {
            f.iter()
                .filter_map(|f| f.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// `d`가 보는 노드 `name`이 이 빌드의 기능(`FEATURES`)을 모두 알리는지(지금 판으로 켜졌는지)
async fn on_this_build(d: &Daemon, name: &str) -> bool {
    let have = features_of(d, name).await;
    FEATURES.iter().all(|f| have.iter().any(|h| h == f))
}

/// 앞 판에서 만든 자료의 지금 모습: 이름 → 응답. 비교는 [`assert_kept`]가 한다.
async fn snapshot(d: &Daemon) -> Vec<(&'static str, Value)> {
    let names = |v: Value| {
        let mut names: Vec<Value> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].clone())
            .collect();
        names.sort_by_key(|n| n.to_string());
        Value::Array(names)
    };
    let pick = |v: Value| serde_json::json!({ "id": v["id"], "spec": v["spec"] });
    vec![
        ("users", names(d.ctl_json(&["user", "list"]).await)),
        ("tokens", names(d.ctl_json(&["token", "list"]).await)),
        (
            "pool local",
            pick(d.ctl_json(&["pool", "get", "local"]).await),
        ),
        ("pool bk", pick(d.ctl_json(&["pool", "get", "bk"]).await)),
        (
            "volume root",
            pick(d.ctl_json(&["volume", "get", "root"]).await),
        ),
        ("vm web", pick(d.ctl_json(&["vm", "get", "web"]).await)),
        (
            "backup b1",
            pick(d.ctl_json(&["backup", "get", "b1"]).await),
        ),
        (
            "alert rule cpu-hot",
            pick(d.ctl_json(&["alert", "rule", "get", "cpu-hot"]).await),
        ),
    ]
}

/// `old`의 모든 칸이 `new`에 같은 값으로 있다(새 판이 더한 칸은 상관없다).
fn assert_kept(what: &str, old: &Value, new: &Value) {
    match (old, new) {
        (Value::Object(o), Value::Object(n)) => {
            for (k, v) in o {
                assert_kept(&format!("{what}.{k}"), v, n.get(k).unwrap_or(&Value::Null));
            }
        }
        (Value::Array(o), Value::Array(n)) if o.len() == n.len() => {
            for (i, (o, n)) in o.iter().zip(n).enumerate() {
                assert_kept(&format!("{what}[{i}]"), o, n);
            }
        }
        _ => assert_eq!(old, new, "{what} changed"),
    }
}

/// 토큰 `secret`으로 `d`의 API에 물으면 200이다.
async fn token_works(d: &Daemon, secret: &str) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .get(format!("{}/api/v1/auth/whoami", d.server()))
        .bearer_auth(secret)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK, "{}", d.name);
}

/// 토큰 `secret`으로 `d`의 watch를 `metrics=true`로 열고 노드 `name`을 구독하면 그 노드의 `metrics` 메시지가 온다(계획 100 — 옛
/// 노드는 API 노드가 `ReadMetrics`로 묻고, 새 노드는 `StreamMetrics`로 받는다).
async fn metrics_arrive(d: &Daemon, secret: &str, name: &str) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let node = d.ctl_json(&["node", "get", name]).await["id"].clone();
    let vms: Value = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .get(format!("{}/api/v1/vms", d.server()))
        .bearer_auth(secret)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let url = format!(
        "{}/api/v1/watch?kinds=vm&since={}&metrics=true",
        d.server().replacen("https", "wss", 1),
        vms["revision"]
    );
    let mut req = url.into_client_request().unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {secret}").parse().unwrap());
    let tls = native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async_tls_with_config(
        req,
        None,
        false,
        Some(tokio_tungstenite::Connector::NativeTls(tls)),
    )
    .await
    .unwrap();
    let subscribe = serde_json::json!({
        "type": "metrics-subscribe",
        "targets": [{ "kind": "node", "id": node }],
    });
    ws.send(Message::text(subscribe.to_string())).await.unwrap();
    let got = tokio::time::timeout(Duration::from_secs(40), async {
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg {
                let v: Value = serde_json::from_str(&text).unwrap();
                if v["type"] == "metrics" || v["type"] == "metrics-denied" {
                    return Some(v);
                }
            }
        }
        None
    })
    .await;
    let msg = got.unwrap_or_else(|_| panic!("{}: no metrics of {name}", d.name));
    let msg = msg.unwrap_or_else(|| panic!("{}: the watch closed", d.name));
    assert_eq!(msg["type"], "metrics", "{}: {msg}", d.name);
    assert_eq!(msg["id"], node, "{}: {msg}", d.name);
}

/// 토큰 `secret`으로 `d`의 `GET /ai/settings`를 부른 상태
async fn ai_settings_status(d: &Daemon, secret: &str) -> reqwest::StatusCode {
    reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .get(format!("{}/api/v1/ai/settings", d.server()))
        .bearer_auth(secret)
        .send()
        .await
        .unwrap()
        .status()
}

/// 토큰 `secret`으로 `d`에 노드 그룹 `probe`를 만든 응답(상태, 본문)
async fn create_node_group(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/node-groups", d.server()))
        .bearer_auth(secret)
        .json(&serde_json::json!({"name": "probe", "spec": {"nodes": [d.name]}}))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 컨테이너 `probe`를 만들어 달라고 한 응답(상태, 본문)
async fn create_container(d: &Daemon, secret: &str, spec: Value) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/containers", d.server()))
        .bearer_auth(secret)
        .json(&serde_json::json!({
            "name": "probe", "image": "ubuntu-24.04-container", "pool": "none", "size_bytes": 4u64 << 30,
            "spec": { "cpu": { "sockets": 1, "cores": 1, "threads": 1, "model": "host" },
                      "memory_mib": 256, "container": spec },
        }))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 무중단 이중화를 켠 VM을 만들어 달라고 한 응답(상태, 본문)
async fn create_ft_vm(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/vms", d.server()))
        .bearer_auth(secret)
        .json(&serde_json::json!({
            "name": "probe",
            "spec": { "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt", "ft": {} },
        }))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 앞 판 확인(계획 179)을 시켜 달라고 한 응답(상태, 본문)
async fn check_rollback(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let path = "/api/v1/update-bundles/0.0.1/actions/check-rollback";
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}{path}", d.server()))
        .bearer_auth(secret)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 NVMe로 붙는 풀(계획 181)을 만들어 달라고 한 응답(상태, 본문)
async fn create_nvme_pool(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/storage-pools", d.server()))
        .bearer_auth(secret)
        .json(
            &serde_json::json!({ "name": "nvme-probe", "spec": { "backend": {
            "kind": "lvm-shared", "vg": "probe",
            "nvme": { "portals": ["192.0.2.1"], "nqn": "nqn.2014-08.org.example:probe" } } } }),
        )
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 풀 `probe`의 볼륨 그룹을 늘려 달라고 한 응답(상태, 본문 — 계획 189)
async fn grow_volume_group(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!(
            "{}/api/v1/san/volume-groups/probe/grow",
            d.server()
        ))
        .bearer_auth(secret)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 볼륨 `probe`의 스냅샷 공간 회수를 청한 응답(상태, 본문). 볼륨이 없어도 기능 확인이 먼저다.
async fn reclaim_volume(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/volumes/probe/reclaim", d.server()))
        .bearer_auth(secret)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 조회자의 메뉴 하나를 숨겨 달라고 한 응답(상태, 본문)
async fn hide_menu(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .patch(format!("{}/api/v1/settings", d.server()))
        .bearer_auth(secret)
        .json(&serde_json::json!({"hidden_menus": {"viewer": ["network"]}}))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 builtin 키 공급자 `probe`를 만들어 달라고 한 응답(상태, 본문)
async fn create_key_provider(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/key-providers", d.server()))
        .bearer_auth(secret)
        .json(&serde_json::json!({"name": "probe", "kind": {"builtin": {}}}))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 강화 VM `hardened-probe`(꺼진 채)를 만들어 달라고 한 응답(상태, 본문)
async fn create_hardened_vm(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/vms", d.server()))
        .bearer_auth(secret)
        .json(&serde_json::json!({"name": "hardened-probe",
            "spec": {"cpu": {"cores": 1}, "memory_mib": 256, "hardened": true}}))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 기밀 VM `cvm-probe`(꺼진 채, SEV-SNP)를 만들어 달라고 한 응답(상태, 본문)
async fn create_confidential_vm(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/vms", d.server()))
        .bearer_auth(secret)
        .json(&serde_json::json!({"name": "cvm-probe",
            "spec": {"cpu": {"cores": 1}, "memory_mib": 256, "confidential": "sev-snp"}}))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 호스트 신뢰 경보 규칙 `trust-probe`(`node_untrusted`)를 만들어 달라고 한 응답(상태, 본문)
async fn create_trust_rule(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/alert-rules", d.server()))
        .bearer_auth(secret)
        .json(&serde_json::json!({"name": "trust-probe",
            "spec": {"condition": {"kind": "node_untrusted"}, "severity": "critical", "targets": []}}))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`의 `/api/v1{path}`에 `body`를 POST한 응답(상태, 본문)
async fn post_api(
    d: &Daemon,
    secret: &str,
    path: &str,
    body: Value,
) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1{path}", d.server()))
        .bearer_auth(secret)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// `d`에 GET(계획 138-2)
async fn get_api(d: &Daemon, secret: &str, path: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .get(format!("{}/api/v1{path}", d.server()))
        .bearer_auth(secret)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// `d`에 PATCH(계획 116 — 설정)
async fn patch_api(
    d: &Daemon,
    secret: &str,
    path: &str,
    body: Value,
) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .patch(format!("{}/api/v1{path}", d.server()))
        .bearer_auth(secret)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 토큰 `secret`으로 `d`에 VM `web`을 GPU 청구 없이(`gpus: []`) 복제해 달라고 한 응답(상태, 본문)
async fn clone_with_gpus(d: &Daemon, secret: &str) -> (reqwest::StatusCode, Value) {
    let resp = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("{}/api/v1/vms/web/clone", d.server()))
        .bearer_auth(secret)
        .json(&serde_json::json!({"name": "web-gpu-probe", "gpus": []}))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or(Value::Null))
}

/// 켜진 노드 모두로 읽고 쓰고, 앞 판 자료와 토큰을 본다.
async fn check_reads_and_writes(nodes: &[Daemon], step: &str, kept: &[(&str, Value)], token: &str) {
    for d in nodes.iter().filter(|d| d.is_running()) {
        let now = snapshot(d).await;
        for ((what, old), (_, new)) in kept.iter().zip(&now) {
            assert_kept(&format!("{step} {} {what}", d.name), old, new);
        }
        token_works(d, token).await;
        let vm = format!("probe-{step}-{}", d.name);
        d.ctl(&["vm", "create", &vm, "--memory", "128"])
            .await
            .unwrap_or_else(|e| panic!("{step}: vm create via {}: {e}", d.name));
        // 다른 노드는 자기 상태 머신을 읽으므로 쓰기가 닿을 때까지 조금 늦을 수 있다.
        for other in nodes.iter().filter(|o| o.is_running()) {
            eventually(&format!("{step}: {vm} on {}", other.name), || async {
                other.ctl(&["vm", "get", &vm]).await.is_ok()
            })
            .await;
        }
        d.ctl(&["vm", "delete", &vm]).await.unwrap();
    }
}

/// 기본 안전 규칙(라벨 `orbivisor.io/default`)의 이름들
async fn default_rules(d: &Daemon) -> Vec<String> {
    let rules = d.ctl_json(&["alert", "rule", "list"]).await;
    let mut names: Vec<String> = rules
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["labels"][DEFAULT_RULE_LABEL] == "true")
        .map(|r| r["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    names
}

/// 앞 판으로 노드 셋을 만들고 자료를 넣는다. 돌려주는 것은 API 토큰의 비밀.
async fn seed(nodes: &mut [Daemon]) -> String {
    nodes[0].init("upgrade").await;
    nodes[0].login().await;
    let url = nodes[0].join_url.clone().unwrap();
    nodes[1].join(&url).await.unwrap();
    let url = nodes[0].ctl(&["cluster", "join-token"]).await.unwrap();
    nodes[2].join(url.trim()).await.unwrap();
    let (password, fp) = (
        nodes[0].admin_password.clone().unwrap(),
        nodes[0].ca_fingerprint.clone().unwrap(),
    );
    for d in &nodes[1..] {
        d.login_with(&password, &fp).await;
    }
    let d = &nodes[0];

    let file = d.path("alice-password");
    std::fs::write(&file, "correct horse battery").unwrap();
    d.ctl(&[
        "user",
        "create",
        "alice",
        "--role",
        "operator",
        "--password-file",
        file.to_str().unwrap(),
    ])
    .await
    .unwrap();
    let token = d.ctl(&["token", "create", "ci"]).await.unwrap();
    let token = token
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap()
        .trim()
        .to_string();

    // 노드 셋이 한 호스트라 dir 풀의 경로는 모든 노드에서 같은 디렉터리다.
    for (name, extra) in [("local", None), ("bk", Some("--backups"))] {
        let dir = d.path(name);
        std::fs::create_dir(&dir).unwrap();
        let mut args = vec!["pool", "create", name, "--path", dir.to_str().unwrap()];
        args.extend(extra);
        d.ctl(&args).await.unwrap();
        for n in nodes.iter() {
            n.wait_pool_ready(name).await;
        }
    }
    d.ctl(&[
        "volume", "create", "root", "--pool", "local", "--size", "16M",
    ])
    .await
    .unwrap();
    d.ctl(&["vm", "create", "web", "--memory", "256", "--disk", "root"])
        .await
        .unwrap();
    d.ctl(&["backup", "create", "web", "--pool", "bk", "--name", "b1"])
        .await
        .unwrap();
    d.ctl(&[
        "notify",
        "target",
        "create",
        "hook",
        "webhook",
        "--url",
        "http://127.0.0.1:9/hook",
    ])
    .await
    .unwrap();
    d.ctl(&[
        "alert",
        "rule",
        "create",
        "cpu-hot",
        "--node-metric",
        "cpu",
        "--gt",
        "1000",
        "--target",
        "hook",
    ])
    .await
    .unwrap();
    token
}

/// 섞인 버전 확인이 기능마다 늘어 디버그 빌드의 poll 틀이 2 MiB 시험 스레드 스택을 넘는다(계획 190에서 넘쳤다). 큰 스택의
/// 스레드에서 돌린다.
#[test]
fn rolling_upgrade_from_the_previous_build() {
    let run = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(rolling_upgrade())
    };
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

async fn rolling_upgrade() {
    let Some(old) = old_binary() else {
        eprintln!("ORBIVISOR_UPGRADE_FROM is not set; skipping the rolling upgrade test");
        return;
    };
    let mut nodes = vec![
        Daemon::new("node1", ""),
        Daemon::new("node2", ""),
        Daemon::new("node3", ""),
    ];
    for d in &mut nodes {
        d.binary = Some(old.clone());
        d.start().await;
    }
    let token = seed(&mut nodes).await;
    let old_features = features_of(&nodes[0], &nodes[0].name).await;
    for d in &nodes[1..] {
        assert_eq!(features_of(&nodes[0], &d.name).await, old_features);
    }
    let new: Vec<&str> = FEATURES
        .iter()
        .copied()
        .filter(|f| !old_features.iter().any(|o| o == f))
        .collect();
    eprintln!("features new in this build: {new:?}");
    let unchecked: Vec<&&str> = new.iter().filter(|f| !MIXED_CHECKED.contains(f)).collect();
    assert!(
        unchecked.is_empty(),
        "new features without a mixed-version check in upgrade.rs: {unchecked:?} — add one and list it in MIXED_CHECKED"
    );
    let alert_safety_is_new = new.contains(&ALERT_SAFETY);
    let ovn_ca_is_new = new.contains(&OVN_CA);
    let ovn_pins_is_new = new.contains(&OVN_PINS);
    // 앞 판의 리더는 청소 틱에 OVN CA를 만든다. 섞인 판에서 그대로인지 보려면 먼저 있어야 한다.
    if ovn_pins_is_new && !ovn_ca_is_new {
        wait_for("the OVN CA of the old build", SLOW, || async {
            let view = nodes[0].ctl_json(&["cluster", "status"]).await;
            view["ovn_ca_fingerprint"].is_string()
        })
        .await;
    }
    let old_ovn_ca = nodes[0].ctl_json(&["cluster", "status"]).await["ovn_ca_fingerprint"].clone();
    let forecast_is_new = new.contains(&CAPACITY_FORECAST);
    let workspaces_is_new = new.contains(&FOLDER_WORKSPACES);
    let rule_builder_is_new = new.contains(&RULE_BUILDER);
    let hardware_is_new = new.contains(&HARDWARE_HEALTH);
    let ai_is_new = new.contains(&AI_ASSISTANT);
    let sdn_builtin_is_new = new.contains(&SDN_BUILTIN);
    let power_is_new = new.contains(&POWER_METRICS);
    let dpm_is_new = new.contains(&DPM);
    let ca_lock_is_new = new.contains(&CA_LOCK);
    let sealed_secrets_is_new = new.contains(&SEALED_SECRETS);
    let usage_energy_is_new = new.contains(&USAGE_ENERGY);
    let gpu_is_new = new.contains(&GPU);
    let containers_is_new = new.contains(&CONTAINERS);
    let container_vm_is_new = new.contains(&CONTAINER_VM);
    let vm_ft_is_new = new.contains(&VM_FT);
    let rollback_is_new = new.contains(&UPGRADE_ROLLBACK);
    let san_connect_is_new = new.contains(&SAN_CONNECT);
    let fc_san_is_new = new.contains(&FC_SAN);
    let volume_reclaim_is_new = new.contains(&VOLUME_RECLAIM);
    let storage_balance_is_new = new.contains(&STORAGE_BALANCE);
    let saml_scim_is_new = new.contains(&SAML_SCIM);
    let ceph_fs_is_new = new.contains(&CEPH_FS);
    let ceph_s3_is_new = new.contains(&CEPH_S3);
    let s3_buckets_is_new = new.contains(&S3_BUCKETS);
    let dr_replication_is_new = new.contains(&DR_REPLICATION);
    let recovery_proof_is_new = new.contains(&RECOVERY_PROOF);
    let ransomware_is_new = new.contains(&RANSOMWARE_GUARD);
    let remediation_is_new = new.contains(&AI_REMEDIATION);
    let trust_placement_is_new = new.contains(&TRUST_PLACEMENT);
    let snapshot_time_is_new = new.contains(&SNAPSHOT_TIME);
    let shares_is_new = new.contains(&SHARED_FOLDERS);
    let wire_encryption_is_new = new.contains(&WIRE_ENCRYPTION);
    let port_mirror_is_new = new.contains(&PORT_MIRROR);
    let router_bgp_is_new = new.contains(&ROUTER_BGP);
    let evpn_is_new = new.contains(&EVPN_ZONE);
    let usb_is_new = new.contains(&USB_REDIRECT);
    let os_patching_is_new = new.contains(&OS_PATCHING);
    let role_menus_is_new = new.contains(&ROLE_MENUS);
    let memory_reclaim_is_new = new.contains(&MEMORY_RECLAIM);
    let deploy_gpus_is_new = new.contains(&DEPLOY_GPUS);
    let gpu_default_policy_is_new = new.contains(&GPU_DEFAULT_POLICY);
    let guest_tools_is_new = new.contains(&GUEST_TOOLS);
    let pool_import_is_new = new.contains(&POOL_IMPORT_FILES);
    let folder_hosts_is_new = new.contains(&FOLDER_HOSTS);
    let spaces_only_is_new = new.contains(&SPACES_ONLY);
    let metrics_stream_is_new = new.contains(&METRICS_STREAM);
    let free_pages_is_new = new.contains(&FREE_PAGE_REPORTING);
    let disk_encryption_is_new = new.contains(&DISK_ENCRYPTION);
    let hardened_is_new = new.contains(&HARDENED_VM);
    let host_trust_is_new = new.contains(&HOST_TRUST);
    let lockdown_is_new = new.contains(&LOCKDOWN);
    let backup_api_is_new = new.contains(&BACKUP_API);
    let confidential_is_new = new.contains(&CONFIDENTIAL_VM);
    let zones_is_new = new.contains(&NETWORK_ZONES);
    let kernel_ipam_is_new = new.contains(&KERNEL_IPAM);
    let recovery_check_is_new = new.contains(&RECOVERY_CHECK);
    let alert_silence_is_new = new.contains(&ALERT_SILENCE);
    let image_library_is_new = new.contains(&IMAGE_LIBRARY);
    let ha_flap_is_new = new.contains(&HA_FLAP);
    let cluster_upgrade_is_new = new.contains(&CLUSTER_UPGRADE);
    let license_keys_is_new = new.contains(&LICENSE_KEYS);
    let pdu_power_is_new = new.contains(&PDU_POWER);
    let pdu_fence_is_new = new.contains(&PDU_FENCE);
    let clone_snapshot_is_new = new.contains(&CLONE_SNAPSHOT);
    let lb_autoscale_is_new = new.contains(&LB_AUTOSCALE);
    let lb_metrics_is_new = new.contains(&LB_METRICS);
    let lb_proxy_is_new = new.contains(&LB_PROXY);
    let lb_tls_is_new = new.contains(&LB_TLS);
    let api_token_policy_is_new = new.contains(&API_TOKEN_POLICY);
    let disk_move_is_new = new.contains(&DISK_MOVE);
    let shared_disks_is_new = new.contains(&SHARED_DISKS);
    let vm_batch_is_new = new.contains(&VM_BATCH);
    let ai_openai_is_new = new.contains(&AI_OPENAI_COMPATIBLE);
    let mcp_server_is_new = new.contains(&AI_MCP_SERVER);
    let mcp_client_is_new = new.contains(&AI_MCP_CLIENT);
    let live_nic_ip_is_new = new.contains(&LIVE_NIC_IP);
    let nic_multiqueue_is_new = new.contains(&NIC_MULTIQUEUE);
    let ceph_lifecycle_is_new = new.contains(&CEPH_LIFECYCLE);
    let ceph_maintenance_is_new = new.contains(&CEPH_MAINTENANCE);
    let ceph_pool_policy_is_new = new.contains(&CEPH_POOL_POLICY);
    let volume_wipe_is_new = new.contains(&VOLUME_WIPE);
    let audit_chain_is_new = new.contains(&AUDIT_CHAIN);
    let audit_hardening_is_new = new.contains(&AUDIT_HARDENING);
    let update_bundles_is_new = new.contains(&UPDATE_BUNDLES);
    let login_policy_is_new = new.contains(&LOGIN_POLICY);
    let ha_live_is_new = new.contains(&HA_LIVE_ENABLE);
    let ceph_pool_change_is_new = new.contains(&CEPH_POOL_CHANGE);
    let ceph_crush_is_new = new.contains(&CEPH_CRUSH_TOPOLOGY);
    let ceph_key_is_new = new.contains(&CEPH_KEY_ROTATION);
    let router_policies_is_new = new.contains(&ROUTER_POLICIES);
    let node_logs_is_new = new.contains(&NODE_LOGS);
    let vm_log_is_new = new.contains(&VM_SERIAL_LOG);
    let allowed_addresses_is_new = new.contains(&NIC_ALLOWED_ADDRESSES);
    let agent_update_is_new = new.contains(&GUEST_AGENT_UPDATE);
    let tools_inject_is_new = new.contains(&GUEST_TOOLS_INJECT);
    let tools_rerun_is_new = new.contains(&GUEST_TOOLS_RERUN);
    let single_voter_is_new = new.contains(&SINGLE_VOTER);
    let machine_pin_is_new = new.contains(&MIGRATE_MACHINE_PIN);
    let advisories_is_new = new.contains(&SECURITY_ADVISORIES);
    let state_backup_is_new = new.contains(&STATE_BACKUP);
    let encrypted_move_is_new = new.contains(&ENCRYPTED_DISK_MOVE);
    let host_reserve_is_new = new.contains(&HOST_RESERVE);
    let ai_logs_is_new = new.contains(&AI_LOG_TOOLS);
    let running_on_is_new = new.contains(&RESTORE_RUNNING_ON);
    let kept = snapshot(&nodes[0]).await;
    check_reads_and_writes(&nodes, "old", &kept, &token).await;

    for i in 0..nodes.len() {
        let step = format!("up{}", i + 1);
        let other = (i + 1) % nodes.len();
        let before = leader(&nodes[other]).await.unwrap();
        nodes[i].stop();
        // 노드 하나가 꺼진 동안에도 남은 둘로 읽고 쓴다. 멈춘 것이 리더였으면 다른 노드가 리더가 된다.
        wait_for(
            &format!("{step}: a leader"),
            Duration::from_secs(30),
            || async {
                leader(&nodes[other])
                    .await
                    .is_some_and(|l| l != nodes[i].name)
            },
        )
        .await;
        if before == nodes[i].name {
            eprintln!(
                "{step}: leader {before} stopped, new leader {}",
                leader(&nodes[other]).await.unwrap()
            );
        }
        check_reads_and_writes(&nodes, &format!("{step}-down"), &kept, &token).await;

        nodes[i].binary = None;
        nodes[i].start().await;
        let name = nodes[i].name.clone();
        wait_for(&format!("{step}: {name} on the new build"), SLOW, || {
            on_this_build(&nodes[other], &name)
        })
        .await;
        check_reads_and_writes(&nodes, &step, &kept, &token).await;

        if i + 1 < nodes.len() && !alert_safety_is_new {
            eprintln!("{step}: alert-safety is not new; skipping its mixed-version checks");
        }
        if i + 1 < nodes.len() && alert_safety_is_new {
            // 섞인 판: 새 노드는 새 기능 쓰기를 409 `cluster_upgrading`으로 거절하고, 옛 노드도 받지 않는다.
            let err = nodes[i]
                .ctl(&["alert", "rule", "create", "quiet", "--node-offline"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
            let old_node = &nodes[nodes.len() - 1];
            let err = old_node
                .ctl(&["alert", "rule", "create", "quiet", "--node-offline"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("give 1-16 targets, not 0"),
                "{step}: the previous build should refuse a rule without targets: {err}"
            );
            // 기본 안전 규칙은 리더의 경보 평가(5초 간격)가 까므로 한 번은 지나간 뒤에 본다.
            tokio::time::sleep(Duration::from_secs(7)).await;
            assert!(default_rules(&nodes[i]).await.is_empty(), "{step}");
        }
        if i + 1 < nodes.len() && forecast_is_new {
            // 섞인 판: 용량 조건(계획 81)은 옛 노드가 풀지 못하므로 새 노드도 409 `cluster_upgrading`으로 거절한다.
            let err = nodes[i]
                .ctl(&[
                    "alert",
                    "rule",
                    "create",
                    "runway",
                    "--condition",
                    "capacity_runway",
                    "--target",
                    "hook",
                ])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && rule_builder_is_new {
            // 섞인 판: 조건 트리(계획 82)는 옛 노드가 풀지 못하므로 새 노드도 409 `cluster_upgrading`으로 거절한다.
            let err = nodes[i]
                .ctl(&[
                    "alert",
                    "rule",
                    "create",
                    "tree",
                    "--when",
                    "node.cpu > 90 and node.mem_percent > 90",
                    "--target",
                    "hook",
                ])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && hardware_is_new {
            // 섞인 판: 옛 노드가 남아 있으면 새 노드의 하드웨어 수집기(계획 82)가 노드 상태에 요약을 쓰지 않는다(한 회차
            // 10초 뒤에도).
            tokio::time::sleep(Duration::from_secs(11)).await;
            let node = nodes[i].ctl_json(&["node", "get", &nodes[i].name]).await;
            assert!(node["status"].get("hardware").is_none(), "{step}: {node}");
        }
        if i + 1 < nodes.len() && ai_is_new {
            // 섞인 판: 옛 노드는 종류 `AiAssistant`·권한 `assistant.use`를 풀지 못하므로 새 노드도 `/ai/*`를 409
            // `cluster_upgrading`으로 거절한다(계획 84).
            assert_eq!(
                ai_settings_status(&nodes[i], &token).await,
                reqwest::StatusCode::CONFLICT,
                "{step}"
            );
        }
        if i + 1 < nodes.len() && sdn_builtin_is_new {
            // 섞인 판: 옛 노드는 SDN 자동 관리 칸(계획 92)을 풀지 못하므로 새 노드가 SDN 끄기·자동 관리를 409
            // `cluster_upgrading`으로 거절한다(SDN이 없어도 기능 검사가 먼저).
            let err = nodes[i].ctl(&["sdn", "disable"]).await.unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && power_is_new {
            // 섞인 판: 옛 노드는 설정 `energy.carbon`을 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다(계획 93).
            let err = nodes[i]
                .ctl(&["energy", "carbon", "set", "--intensity", "400"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && dpm_is_new {
            // 섞인 판: 옛 노드는 설정 `energy.dpm`을 풀지 못하므로 새 노드가 DPM 켜기를 409 `cluster_upgrading`으로
            // 거절한다(계획 93).
            let err = nodes[i]
                .ctl(&["dpm", "set", "mode=recommend"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && sealed_secrets_is_new {
            // 섞인 판: 저장된 비밀을 잠그지 않는다(계획 172).
            let err = nodes[i]
                .ctl(&["cluster", "secrets", "seal", "--yes"])
                .await
                .unwrap_err();
            assert!(err.to_string().ends_with("(cluster_upgrading)"), "{err:#}");
        }
        if i + 1 < nodes.len() && ca_lock_is_new {
            // 섞인 판: 옛 노드는 클러스터 정보의 새 칸을 풀지 못하므로 새 노드가 CA 교체를 409 `cluster_upgrading`으로
            // 거절한다(계획 171).
            let code = nodes[i].path("ca-code");
            let err = nodes[i]
                .ctl(&[
                    "cluster",
                    "ca",
                    "rotate",
                    "--yes",
                    "--new-recovery-code-file",
                    code.to_str().unwrap(),
                ])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && usage_energy_is_new {
            // 섞인 판: 계량기는 `usage-energy`가 모든 노드에 있을 때만 장부에 전력 칸을 쓴다(계획 93-3 — 그 판단은
            // `metering.rs`의 단위 시험). 여기서는 그 조건이 섞인 판에서 서지 않는 것(옛 노드가 기능을 알리지 않음)을 본다.
            let old_node = &nodes[nodes.len() - 1];
            assert!(
                !features_of(&nodes[i], &old_node.name)
                    .await
                    .iter()
                    .any(|f| f == USAGE_ENERGY),
                "{step}"
            );
            assert!(
                features_of(&nodes[i], &nodes[i].name)
                    .await
                    .iter()
                    .any(|f| f == USAGE_ENERGY),
                "{step}"
            );
        }
        if i + 1 < nodes.len() && gpu_is_new {
            // 섞인 판: 옛 노드는 종류 `NodeGroup`·`GpuPool`과 VM `gpus`를 풀지 못하므로 새 노드가 노드 그룹 만들기를 409
            // `cluster_upgrading`으로 거절한다(계획 94).
            let (status, body) = create_node_group(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && containers_is_new {
            // 섞인 판: 옛 노드는 VM의 `container`와 만들기 Task를 풀지 못하므로 새 노드가 컨테이너 만들기를 409
            // `cluster_upgrading`으로 거절한다(계획 175).
            let (status, body) = create_container(&nodes[i], &token, serde_json::json!({})).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && container_vm_is_new {
            // 섞인 판: 옛 노드는 `isolation`을 버려 노드 커널을 함께 쓰는 컨테이너로 켤 수 있으므로 새 노드가 강한 격리를 409
            // `cluster_upgrading`으로 거절한다(계획 176).
            let strong = serde_json::json!({ "isolation": "vm" });
            let (status, body) = create_container(&nodes[i], &token, strong).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && vm_ft_is_new {
            // 섞인 판: 옛 노드는 VM의 `ft`를 풀지 못하므로 새 노드가 무중단 이중화를 409 `cluster_upgrading`으로 거절한다(계획 177).
            let (status, body) = create_ft_vm(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && rollback_is_new {
            // 섞인 판: 옛 노드는 확인 Task와 업그레이드의 `rollback`을 풀지 못하므로 새 노드가 앞 판 확인을 409 `cluster_upgrading`으로
            // 거절한다(계획 179).
            let (status, body) = check_rollback(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && san_connect_is_new {
            // 섞인 판: 옛 노드는 `nvme`가 든 풀을 풀지 못하므로 새 노드가 만들기를 409 `cluster_upgrading`으로 거절한다(계획 181).
            let (status, body) = create_nvme_pool(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && fc_san_is_new {
            // 섞인 판: 옛 노드는 늘리기 Task를 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다(계획 189).
            let (status, body) = grow_volume_group(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && volume_reclaim_is_new {
            // 섞인 버전: 옛 노드는 회수 Task를 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다(계획 190).
            let (status, body) = reclaim_volume(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && storage_balance_is_new {
            // 섞인 버전: 옛 노드는 설정의 `storage_balance`를 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다(계획 192).
            let err = nodes[i]
                .ctl(&["storage-balance", "set", "--mode", "auto"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && role_menus_is_new {
            // 섞인 버전: 옛 노드는 설정의 `hidden_menus`를 버리므로 새 노드가 409 `cluster_upgrading`으로 거절한다.
            let (status, body) = hide_menu(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && saml_scim_is_new {
            // 섞인 버전: 옛 노드는 SAML 영역을 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다(계획 193).
            let err = nodes[i]
                .ctl(&[
                    "realm",
                    "add-saml",
                    "corp",
                    "--idp-entity-id",
                    "https://idp.example",
                    "--sso-url",
                    "https://idp.example/sso",
                    "--certificate-file",
                    concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../orbivisor-api/tests/fixtures/saml/p256.pem"
                    ),
                ])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && shares_is_new {
            // 섞인 버전: 옛 노드는 공유 폴더를 모르므로 새 노드가 풀을 찾기 전에 409 `cluster_upgrading`으로 거절한다(계획 194).
            let err = nodes[i]
                .ctl(&["share", "create", "data", "--pool", "files"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && ceph_fs_is_new {
            // 섞인 버전: 옛 노드는 CephFS 풀을 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다(계획 194).
            let err = nodes[i]
                .ctl(&["pool", "create", "files", "--cephfs", "files"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && ceph_s3_is_new {
            // 섞인 버전: 옛 노드는 Ceph의 S3 설정과 그 Task를 풀지 못하므로 새 노드가 Ceph를 찾기 전에 409로 거절한다(계획 195).
            let err = nodes[i]
                .ctl(&["ceph", "s3", "enable", "--host", "s3.example.com"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && s3_buckets_is_new {
            // 섞인 버전: 옛 노드는 버킷 종류와 그 Task를 풀지 못하므로 새 노드가 409로 거절한다(계획 195 2부).
            let err = nodes[i]
                .ctl(&["bucket", "create", "photos"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && deploy_gpus_is_new {
            // 섞인 판: 옛 노드는 복제 Task 덮어쓰기의 `gpus`를 풀지 못하므로 새 노드가 GPU를 고친 배포를 409
            // `cluster_upgrading`으로 거절한다(계획 94).
            let (status, body) = clone_with_gpus(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && gpu_default_policy_is_new {
            // 섞인 판: 옛 노드는 설정의 `gpu_policy`를 풀지 못하므로 새 노드가 클러스터 기본 GPU 이동 정책을 409
            // `cluster_upgrading`으로 거절한다(계획 94 남은 것).
            let err = nodes[i]
                .ctl(&["gpu", "policy", "restart"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && guest_tools_is_new {
            // 섞인 판: 옛 노드는 게스트 에이전트 설정의 새 칸을 풀지 못하므로 새 노드가 자동 설치 VM을 409
            // `cluster_upgrading`으로 거절한다(계획 96).
            let err = nodes[i]
                .ctl(&[
                    "vm",
                    "create",
                    "gt-mixed",
                    "--memory",
                    "128",
                    "--guest-agent-install",
                ])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && pool_import_is_new {
            // 섞인 판: 옛 노드는 가져오기 폴더를 읽지 않으므로 새 노드가 풀 파일 가져오기를 409 `cluster_upgrading`으로
            // 거절한다(계획 97).
            let err = nodes[i]
                .ctl(&[
                    "volume",
                    "import",
                    "pi-mixed",
                    "--pool",
                    "none",
                    "--pool-file",
                    "none/disk.qcow2",
                ])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && ovn_ca_is_new {
            // 섞인 판: 옛 노드는 ClusterSpec의 OVN CA 칸을 풀지 못하므로 리더가 만들지 않는다(청소 틱 10초 뒤에도).
            tokio::time::sleep(Duration::from_secs(11)).await;
            let view = nodes[i].ctl_json(&["cluster", "status"]).await;
            assert!(view.get("ovn_ca_fingerprint").is_none(), "{step}: {view}");
        }
        if i + 1 < nodes.len() && ovn_pins_is_new && !ovn_ca_is_new {
            // 섞인 판: 옛 노드의 OVN은 OVN CA의 인증서를 쓰므로 리더가 지우지 않는다(계획 173).
            tokio::time::sleep(Duration::from_secs(11)).await;
            let view = nodes[i].ctl_json(&["cluster", "status"]).await;
            assert_eq!(view["ovn_ca_fingerprint"], old_ovn_ca, "{step}: {view}");
        }
        if i + 1 < nodes.len() && forecast_is_new {
            // 섞인 판: 옛 노드가 할당 기록을 남기지 않으므로 새 노드도 용량 예측을 409 `cluster_upgrading`으로 거절한다(계획 81).
            let err = nodes[i].ctl(&["forecast"]).await.unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && folder_hosts_is_new {
            // 섞인 판: 옛 노드는 폴더 종류 `host`를 풀지 못하므로 새 노드가 호스트 폴더 만들기를 거절한다(계획 101).
            let err = nodes[i]
                .ctl(&["folder", "create", "/hosts-mixed", "--kind", "host"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
        if i + 1 < nodes.len() && free_pages_is_new {
            // 섞인 판: 올린 노드는 `free-page-reporting`을 알리고 옛 노드는 알리지 않는다 — 작업자는 모든 노드가 알릴 때만
            // 새로 켜는 VM에 빈 메모리 돌려주기 장치를 단다(계획 99 §4, 켜기는 reconciler `hotplug` 시험이 본다). 옛 노드는
            // 그 장치로 이주를 받지 못하므로 이 판단이 섞인 판을 지킨다.
            let up = features_of(&nodes[i], &nodes[i].name).await;
            let old = features_of(&nodes[i], &nodes[i + 1].name).await;
            assert!(
                up.iter().any(|f| f == FREE_PAGE_REPORTING),
                "{step}: {up:?}"
            );
            assert!(
                !old.iter().any(|f| f == FREE_PAGE_REPORTING),
                "{step}: {old:?}"
            );
        }
        if i + 1 < nodes.len() && disk_encryption_is_new {
            // 섞인 판: 옛 노드는 종류 `KeyProvider`와 볼륨·VM `encryption`을 풀지 못하므로 새 노드가 키 공급자 만들기를 409
            // `cluster_upgrading`으로 거절한다(계획 103).
            let (status, body) = create_key_provider(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && hardened_is_new {
            // 섞인 판: 옛 노드는 VM `hardened`를 풀지 못하므로 새 노드가 강화 VM 만들기를 409 `cluster_upgrading`으로
            // 거절한다(계획 104, 요구 칸 검사보다 먼저).
            let (status, body) = create_hardened_vm(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && confidential_is_new {
            // 섞인 판: 옛 노드는 VM `confidential`을 풀지 못하므로 새 노드가 기밀 VM 만들기를 409 `cluster_upgrading`으로
            // 거절한다(계획 106 — 충돌·가능 노드 검사보다 먼저, 106-3 API).
            let (status, body) = create_confidential_vm(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && zones_is_new {
            // 섞인 판: 옛 노드는 종류 `NetworkZone`을 풀지 못하므로 새 노드가 영역 만들기·영역 꼴 네트워크 만들기를 409
            // `cluster_upgrading`으로 거절한다(계획 107-2).
            for (path, body) in [
                (
                    "/network-zones",
                    serde_json::json!({"name": "vx-probe", "spec": {"backing": {"kind": "vxlan"}}}),
                ),
                (
                    "/networks",
                    serde_json::json!({"name": "zone-probe", "zone": "vxlan"}),
                ),
            ] {
                let (status, body) = post_api(&nodes[i], &token, path, body).await;
                assert_eq!(
                    status,
                    reqwest::StatusCode::CONFLICT,
                    "{step} {path}: {body}"
                );
                assert_eq!(body["code"], "cluster_upgrading", "{step} {path}: {body}");
            }
        }
        if i + 1 < nodes.len() && kernel_ipam_is_new {
            // 섞인 판: 옛 노드는 커널 네트워크 서브넷의 뜻을 모르므로 새 노드가 거절한다(계획 107-2).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/networks",
                serde_json::json!({"name": "ipam-probe",
                    "spec": {"vxlan": {"vni": 4090}, "subnets": [{"cidr": "10.250.0.0/24"}]}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && recovery_check_is_new {
            // 섞인 판: 옛 노드는 복구 시험 경보 조건을 풀지 못하므로 새 노드가 그 규칙 만들기를 409 `cluster_upgrading`으로
            // 거절한다(계획 108).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/alert-rules",
                serde_json::json!({"name": "recovery-check-probe",
                    "spec": {"condition": {"kind": "recovery_check_failed"}, "severity": "warning", "targets": []}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && lockdown_is_new {
            // 섞인 판: 옛 노드는 잠금 경보 조건을 풀지 못하므로 새 노드가 그 규칙 만들기를 409 `cluster_upgrading`으로
            // 거절한다(계획 104). 잠금 설정 자체는 실행 호스트의 sshd를 건드릴 수 있어 시험하지 않는다.
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/alert-rules",
                serde_json::json!({"name": "lockdown-probe",
                    "spec": {"condition": {"kind": "node_lockdown_overridden"}, "severity": "warning", "targets": []}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && backup_api_is_new {
            // 섞인 판: 옛 노드는 백업 세션 Task를 풀지 못하므로 새 노드가 세션 열기를 VM을 찾기 전에 409
            // `cluster_upgrading`으로 거절한다(계획 113).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms/web/backup-sessions",
                serde_json::json!({}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && dr_replication_is_new {
            // 섞인 버전: 옛 노드는 세션 Task의 `chain`을 풀지 못한다(계획 196).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms/web/backup-sessions",
                serde_json::json!({ "chain": "dr" }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && alert_silence_is_new {
            // 섞인 판: 옛 노드는 무음을 모른 채 알림을 보내므로 새 노드가 무음 만들기를 409 `cluster_upgrading`으로
            // 거절한다(계획 111-2).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/alert-silences",
                serde_json::json!({"name": "silence-probe",
                    "spec": {"starts_at": 0, "ends_at": 3_600_000, "comment": "upgrade"}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && image_library_is_new {
            // 섞인 판: 옛 노드는 설정의 `images`를 풀지 못하므로 새 노드가 그 설정을 409 `cluster_upgrading`으로 거절한다(계획 116).
            let (status, body) = patch_api(
                &nodes[i],
                &token,
                "/settings",
                serde_json::json!({"images": {"offline": true}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && ha_flap_is_new {
            // 섞인 판: 옛 노드는 리스 끊김을 세지 않고 노드 불안정 조건·플랩 설정을 풀지 못하므로 새 노드가 장애 미리보기·
            // 그 규칙 만들기를 409 `cluster_upgrading`으로 거절한다(계획 117).
            for (path, body) in [
                (
                    "/ha/simulate",
                    serde_json::json!({"scenario": {"kind": "power_loss", "node": nodes[i].name}}),
                ),
                (
                    "/alert-rules",
                    serde_json::json!({"name": "node-unstable-probe",
                        "spec": {"condition": {"kind": "node_unstable"}, "severity": "warning", "targets": []}}),
                ),
            ] {
                let (status, got) = post_api(&nodes[i], &token, path, body).await;
                assert_eq!(
                    status,
                    reqwest::StatusCode::CONFLICT,
                    "{step} {path}: {got}"
                );
                assert_eq!(got["code"], "cluster_upgrading", "{step} {path}: {got}");
            }
        }
        if i + 1 < nodes.len() && cluster_upgrade_is_new {
            // 섞인 판: 옛 노드는 업그레이드 기록과 설정 `migration`을 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로
            // 거절한다(계획 118).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/cluster-upgrades",
                serde_json::json!({"packages": "skip"}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .patch(format!("{}/api/v1/settings", nodes[i].server()))
                .bearer_auth(&token)
                .json(&serde_json::json!({"migration": {"send": 3}}))
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && update_bundles_is_new {
            // 섞인 판: 옛 노드는 묶음 리소스와 그 Task를 풀지 못한다(계획 152).
            let (status, body) =
                post_api(&nodes[i], &token, "/update-bundles", serde_json::json!({})).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && license_keys_is_new {
            // 섞인 판: 옛 노드는 키 목록(`licenses`)이 든 설정을 풀지 못하므로 새 노드가 키 더하기를 409
            // `cluster_upgrading`으로 거절한다(계획 119).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/license/keys",
                serde_json::json!({ "key": dev_license_key() }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && api_token_policy_is_new {
            // 섞인 판: 옛 노드는 설정의 `api_tokens`를 풀지 못하므로 새 노드가 토큰 정책 설정을 409 `cluster_upgrading`으로
            // 거절한다(계획 122).
            let (status, body) = patch_api(
                &nodes[i],
                &token,
                "/settings",
                serde_json::json!({"api_tokens": {"max_days": 30}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && login_policy_is_new {
            // 섞인 판: 옛 노드는 설정의 `passwords`를 풀지 못하므로 새 노드가 비밀번호 정책 설정을 409 `cluster_upgrading`으로
            // 거절한다(계획 127).
            let (status, body) = patch_api(
                &nodes[i],
                &token,
                "/settings",
                serde_json::json!({"passwords": {"min_length": 12}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && ha_live_is_new {
            // 섞인 판: 옛 리더는 보호 준비 중 표를 모르고 옛 노드는 status를 쓸 때 표를 버리므로 새 노드가 HA 켜기·끄기를 VM을
            // 찾기 전에 409 `cluster_upgrading`으로 거절한다(계획 135).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms/web/ha",
                serde_json::json!({"enabled": true}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && pdu_power_is_new {
            // 섞인 판: 옛 노드는 PDU 종류를 모르므로 새 노드가 PDU 등록을 409 `cluster_upgrading`으로 거절한다(계획 123).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/pdus",
                serde_json::json!({ "name": "rack1-a", "spec": {
                    "address": "192.0.2.10", "protocol": "snmp",
                    "read": { "user": "orbi", "password": "authpass1", "priv_password": "privpass1" }
                }}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && lb_autoscale_is_new {
            // 섞인 판: 옛 노드는 `autoscale`이 든 부하 분산기를 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다(계획 156).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/load-balancers",
                serde_json::json!({ "name": "scaled", "spec": { "network": "none",
                    "listeners": [{ "protocol": "tcp", "port": 80 }],
                    "autoscale": { "source": uuid::Uuid::nil() } } }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && lb_metrics_is_new {
            // 섞인 버전: 옛 노드는 이 경보 조건을 풀지 못한다(계획 178).
            for kind in ["sdn_lb_no_members", "sdn_lb_autoscale_max"] {
                let (status, body) = post_api(
                    &nodes[i],
                    &token,
                    "/alert-rules",
                    serde_json::json!({ "name": "lb", "spec": { "condition": { "kind": kind },
                        "severity": "warning", "targets": [] } }),
                )
                .await;
                assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
                assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
            }
        }
        let rule = |condition: Value| {
            serde_json::json!({ "name": "new", "spec": { "condition": condition,
                "severity": "warning", "targets": [] } })
        };
        // 섞인 버전: 옛 노드는 프록시 방식·인증서(계획 178-2·178-3), 노드 간 암호화·미러·BGP·EVPN·USB·메모리 회수(계획
        // 182~188)와 그 경보 조건을 풀지 못한다.
        for (is_new, path, body) in [
            (
                wire_encryption_is_new,
                "/cluster/wire-encryption",
                serde_json::json!({ "enabled": true }),
            ),
            (
                wire_encryption_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "wire_encryption_failed" })),
            ),
            (
                port_mirror_is_new,
                "/port-mirrors",
                serde_json::json!({ "name": "m", "spec": {
                    "source": { "network": uuid::Uuid::nil() }, "destination": { "kind": "vm",
                        "vm": uuid::Uuid::nil(), "mac": "52:54:00:00:00:01" }, "vni": 5 } }),
            ),
            (
                port_mirror_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "port_mirror_failed" })),
            ),
            (
                router_bgp_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "router_bgp_down" })),
            ),
            (
                evpn_is_new,
                "/network-zones",
                serde_json::json!({ "name": "fabric", "spec": { "backing": { "kind": "evpn" },
                    "tags": { "start": 100, "end": 199 }, "evpn": { "asn": 65010,
                        "neighbors": [{ "address": "192.0.2.3", "asn": 65000 }],
                        "vteps": ["192.0.2.3"] } } }),
            ),
            (
                evpn_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "evpn_down" })),
            ),
            (
                usb_is_new,
                "/vms",
                serde_json::json!({ "name": "usb", "spec": { "cpu": { "cores": 1 },
                    "memory_mib": 256, "usb": [{ "node": uuid::Uuid::nil(), "vendor_id": "0529",
                        "product_id": "0001", "serial": "A" }] } }),
            ),
            (
                usb_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "usb_disconnected" })),
            ),
            (
                os_patching_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "os_security_updates" })),
            ),
            (
                recovery_proof_is_new,
                "/recovery-proofs",
                serde_json::json!({ "name": "nightly", "spec": { "vms": { "all": true },
                    "schedule": { "at": "03:00" }, "pool": "local" } }),
            ),
            (
                recovery_proof_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "recovery_proof_failed" })),
            ),
            (
                ransomware_is_new,
                "/ransomware-policies",
                serde_json::json!({ "name": "guard", "spec": { "vms": { "all": true } } }),
            ),
            (
                ransomware_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "ransomware_suspected" })),
            ),
            (
                remediation_is_new,
                "/remediation-policies",
                serde_json::json!({ "name": "fix", "spec": { "account": uuid::Uuid::nil() } }),
            ),
            (
                remediation_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "remediation_waiting" })),
            ),
            (
                trust_placement_is_new,
                "/folders",
                serde_json::json!({ "name": "safe", "kind": "workspace", "trusted_hosts": true }),
            ),
            (
                trust_placement_is_new,
                "/alert-rules",
                rule(serde_json::json!({ "kind": "vm_trust_violated" })),
            ),
            (
                snapshot_time_is_new,
                "/vms",
                serde_json::json!({ "name": "timed", "spec": { "cpu": { "cores": 1 },
                    "memory_mib": 256, "snapshot_schedule": { "every": "daily", "keep": 3,
                        "time": { "at": "18:00" } } } }),
            ),
            (
                os_patching_is_new,
                "/os-patches/vms",
                serde_json::json!({ "vms": ["web"], "scope": "security" }),
            ),
            (
                memory_reclaim_is_new,
                "/vms",
                serde_json::json!({ "name": "reclaim", "spec": { "cpu": { "cores": 1 },
                    "memory_mib": 256, "memory_guarantee_mib": 128 } }),
            ),
            (
                memory_reclaim_is_new,
                "/alert-rules",
                rule(
                    serde_json::json!({ "kind": "vm_metric", "metric": "mem_refault",
                    "op": "gt", "value": 1 }),
                ),
            ),
            (
                lb_proxy_is_new,
                "/load-balancers",
                serde_json::json!({ "name": "l7", "spec": { "network": "none", "proxy": {},
                    "listeners": [{ "protocol": "tcp", "port": 80 }] } }),
            ),
            (
                lb_proxy_is_new,
                "/alert-rules",
                serde_json::json!({ "name": "lb", "spec": { "condition": {
                    "kind": "sdn_lb_server_errors", "percent": 5 },
                    "severity": "warning", "targets": [] } }),
            ),
            (
                lb_tls_is_new,
                "/tls-certificates",
                serde_json::json!({ "name": "web", "spec": { "chain_pem": "", "key_pem": "" } }),
            ),
            (
                lb_tls_is_new,
                "/alert-rules",
                serde_json::json!({ "name": "lb", "spec": { "condition": {
                    "kind": "sdn_lb_certificate_expiring", "days": 14 },
                    "severity": "warning", "targets": [] } }),
            ),
        ] {
            if i + 1 < nodes.len() && is_new {
                let (status, body) = post_api(&nodes[i], &token, path, body).await;
                assert_eq!(
                    status,
                    reqwest::StatusCode::CONFLICT,
                    "{step} {path}: {body}"
                );
                assert_eq!(body["code"], "cluster_upgrading", "{step} {path}: {body}");
            }
        }
        if i + 1 < nodes.len() && clone_snapshot_is_new {
            // 섞인 판: 옛 노드는 `auto_snapshot`이 든 복제 Task를 풀지 못하므로 새 노드가 켜진 VM의 복제를 409 `cluster_upgrading`으로
            // 거절한다(계획 157).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms/web/clone",
                serde_json::json!({ "name": "web-live" }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && pdu_fence_is_new {
            // 섞인 판: 옛 노드는 방법 `pdu`가 든 NodeFence를 풀지 못하므로 새 노드가 저장을 409 `cluster_upgrading`으로
            // 거절한다(계획 154).
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .put(format!(
                    "{}/api/v1/nodes/{}/fence",
                    nodes[i].server(),
                    nodes[i].name
                ))
                .bearer_auth(&token)
                .json(&serde_json::json!({ "methods": [
                    { "kind": "pdu", "outlets": [{ "pdu": "rack1-a", "outlet": "7" }] }
                ]}))
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && vm_batch_is_new {
            // 섞인 판: 옛 노드는 묶음 Task를 풀지 못하므로 새 노드가 여러 대 만들기를 본문 검사 전에 409
            // `cluster_upgrading`으로 거절한다(계획 124).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vm-batches",
                serde_json::json!({ "names": [], "spec": { "cpu": { "cores": 1 }, "memory_mib": 256 } }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && ai_openai_is_new {
            // 섞인 판: 옛 노드는 새 공급자 변형을 풀지 못하므로 새 노드가 OpenAI 호환 공급자 저장을 409
            // `cluster_upgrading`으로 거절한다(계획 125-1).
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .put(format!("{}/api/v1/ai/settings", nodes[i].server()))
                .bearer_auth(&token)
                .json(&serde_json::json!({ "provider": "openai_compatible",
                    "base_url": "http://127.0.0.1:11434/v1", "allow_http": true, "model": "qwen3:30b" }))
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && mcp_server_is_new {
            // 섞인 판: 옛 노드는 새 칸 `mcp_server`를 풀지 못하므로 새 노드가 MCP 서버 켜기를 409 `cluster_upgrading`으로
            // 거절한다(계획 125-2).
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .put(format!("{}/api/v1/ai/settings", nodes[i].server()))
                .bearer_auth(&token)
                .json(&serde_json::json!({ "mcp_server": true }))
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && mcp_client_is_new {
            // 섞인 판: 옛 노드는 새 칸 `mcp_servers`를 풀지 못하므로 새 노드가 바깥 MCP 서버 등록을 409
            // `cluster_upgrading`으로 거절한다(계획 125-3).
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .put(format!("{}/api/v1/ai/settings", nodes[i].server()))
                .bearer_auth(&token)
                .json(&serde_json::json!({ "mcp_servers": [
                    { "name": "wiki", "url": "https://wiki.example/mcp", "tools": ["search"] }] }))
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && live_nic_ip_is_new {
            // 섞인 판: 옛 노드는 NIC 칸 `ip_transition`을 풀지 못하므로 새 노드가 에이전트로 적용을 409
            // `cluster_upgrading`으로 거절한다(계획 128 — 켜진 VM의 주소 바꾸기도 409 `vm_running`).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms/web/nics/0/guest-apply",
                serde_json::json!({}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && nic_multiqueue_is_new {
            // 섞인 판: 옛 노드는 NIC 칸 `queues`를 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다(계획 139-1,
            // 검증보다 먼저 — user 네트워크의 400보다 판 확인이 먼저다).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms",
                serde_json::json!({ "name": format!("mq-{step}"), "spec": {
                    "cpu": { "cores": 2 }, "memory_mib": 128,
                    "nics": [{ "network": "user", "model": "virtio", "queues": 2 }] } }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && ceph_lifecycle_is_new {
            // 섞인 판: 옛 노드는 Ceph 수명 관리 Task를 풀지 못하므로 새 노드가 OSD 빼기를 409 `cluster_upgrading`으로
            // 거절한다(계획 130-2, Ceph가 없어도 판 확인이 먼저다).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/ceph/osds/0/remove",
                serde_json::json!({}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && ceph_pool_policy_is_new {
            // 섞인 판: 옛 노드는 풀 저장 정책을 버리므로 새 노드가 정책 있는 풀 만들기를 409 `cluster_upgrading`으로 거절한다
            // (계획 130-4, Ceph가 없어도 판 확인이 먼저다).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/ceph/pools",
                serde_json::json!({ "name": "ec", "policy": { "ec": { "k": 2, "m": 1 } } }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && node_logs_is_new {
            // 섞인 판: 옛 노드는 `ReadLogs`를 모르므로 새 노드가 그 노드의 로그를 묻지 않고 409 `node_too_old`(계획 138-1)
            let old = &nodes[i + 1].name;
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .get(format!(
                    "{}/api/v1/nodes/{old}/logs?source=kernel",
                    nodes[i].server()
                ))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::CONFLICT, "{step}");
            let body: Value = resp.json().await.unwrap();
            assert_eq!(body["code"], "node_too_old", "{step}: {body}");
        }
        if i + 1 < nodes.len() && vm_log_is_new {
            // 섞인 판: 옛 노드는 `ReadVmLog`를 모르므로 옛 노드에 놓인 VM의 로그 읽기는 409 `node_too_old`다(계획 138-2).
            let old_node = &nodes[nodes.len() - 1];
            let (status, node) =
                get_api(&nodes[i], &token, &format!("/nodes/{}", old_node.name)).await;
            assert_eq!(status, reqwest::StatusCode::OK, "{step}: {node}");
            let vm = format!("logs-{step}");
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms",
                serde_json::json!({ "name": vm, "spec": {
                    "cpu": { "cores": 1 }, "memory_mib": 128, "node": node["id"] } }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CREATED, "{step}: {body}");
            let (status, body) = get_api(&nodes[i], &token, &format!("/vms/{vm}/logs")).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "node_too_old", "{step}: {body}");
        }
        if i + 1 < nodes.len() && allowed_addresses_is_new {
            // 섞인 판: 옛 노드는 NIC 칸 `allowed_addresses`를 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다
            // (계획 139-2, 주소·네트워크 검사보다 먼저).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms",
                serde_json::json!({ "name": format!("vnf-{step}"), "spec": {
                    "cpu": { "cores": 1 }, "memory_mib": 128,
                    "nics": [{ "network": "user", "model": "virtio",
                               "allowed_addresses": ["0.0.0.0/0"] }] } }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && agent_update_is_new {
            // 섞인 판: 옛 노드는 에이전트 업데이트 Task·RPC를 풀지 못하므로 409 `cluster_upgrading`(계획 140, VM 찾기보다 먼저)
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms/no-such-vm/guest/tools/update",
                serde_json::json!({}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && tools_inject_is_new {
            // 섞인 판: 옛 노드는 새 Task를 풀지 못하므로 409(계획 96-8). 템플릿 바꾸기는 VM 찾기가 먼저라 꺼진 VM을 하나 만든다.
            let name = format!("inject-{step}");
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms",
                serde_json::json!({"name": name, "spec": {"cpu": {"cores": 1}, "memory_mib": 64,
                    "nics": [], "power": "stopped"}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CREATED, "{step}: {body}");
            let (status, body) = post_api(
                &nodes[i],
                &token,
                &format!("/vms/{name}/template?guest_tools=true"),
                serde_json::json!({}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && encrypted_move_is_new && !disk_encryption_is_new {
            // 섞인 판: 옛 실행기는 켜진 디스크의 새 사본을 평문으로 만들므로 새 노드가 암호화 볼륨 옮기기를 막는다
            // (미리보기의 `cluster_upgrading`, 계획 145). 공급자는 첫 단계에서 만든다(다음 단계는 이미 있다).
            let _ = create_key_provider(&nodes[i], &token).await;
            let name = format!("encmv-{step}");
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/volumes",
                serde_json::json!({"name": name, "spec": {"pool": "local", "size_bytes": 16 << 20,
                    "format": "qcow2", "encryption": {}}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::ACCEPTED, "{step}: {body}");
            let (status, plan) = post_api(
                &nodes[i],
                &token,
                &format!("/volumes/{name}/move/-preview"),
                serde_json::json!({"pool": "bk"}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::OK, "{step}: {plan}");
            assert!(
                plan["problems"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["code"] == "cluster_upgrading"),
                "{step}: {plan}"
            );
        }
        if i + 1 < nodes.len() && state_backup_is_new {
            // 섞인 판: 옛 노드는 종류 `state-backup`·Task를 풀지 못하므로 409 `cluster_upgrading`(계획 143-2)
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/cluster/state-backup/key",
                serde_json::json!({}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && single_voter_is_new {
            // 옛 노드는 투표 멤버 상한 1을 모른다. 계획 142-4부터 설정은 3·5만 받으므로(노드 2대는 저절로) 섞인 판에서도 1은
            // 400으로 거절되어 저장되지 않는다.
            let (status, body) = patch_api(
                &nodes[i],
                &token,
                "/settings",
                serde_json::json!({"voters": 1}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{step}: {body}");
            assert_eq!(body["code"], "invalid_request", "{step}: {body}");
        }
        if i + 1 < nodes.len() && ai_logs_is_new {
            // 섞인 판: 옛 노드는 도구 묶음 `logs`를 풀지 못하므로 새 노드가 켜기를 409 `cluster_upgrading`으로 거절한다
            // (계획 138-4).
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .put(format!("{}/api/v1/ai/settings", nodes[i].server()))
                .bearer_auth(&token)
                .json(&serde_json::json!({ "tools": ["inventory", "logs"] }))
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && running_on_is_new {
            // 섞인 판: 옛 노드는 `RestoreHold.running_on`을 풀지 못하므로 기능을 알리지 않고, 새 노드는 모든 멤버가 알릴 때만
            // 적는다(계획 143 — reconciler의 `restore_hold.rs`가 적기를 본다). 새 노드는 알린다.
            let old_node = &nodes[nodes.len() - 1];
            let old = features_of(&nodes[i], &old_node.name).await;
            assert!(
                !old.iter().any(|f| f == RESTORE_RUNNING_ON),
                "{step}: {old:?}"
            );
            let new = features_of(&nodes[i], &nodes[i].name).await;
            assert!(
                new.iter().any(|f| f == RESTORE_RUNNING_ON),
                "{step}: {new:?}"
            );
        }
        if i + 1 < nodes.len() && machine_pin_is_new {
            // 섞인 판: 옛 노드는 판 있는 머신 꼴을 모르므로 기능을 알리지 않고, 받는 쪽은 모든 노드가 알릴 때만 다른 QEMU 판
            // 사이 이동을 받는다(계획 143-4 — 단위 시험이 그 규칙을 본다). 새 노드는 알린다.
            let old_node = &nodes[nodes.len() - 1];
            let old = features_of(&nodes[i], &old_node.name).await;
            assert!(
                !old.iter().any(|f| f == MIGRATE_MACHINE_PIN),
                "{step}: {old:?}"
            );
            let new = features_of(&nodes[i], &nodes[i].name).await;
            assert!(
                new.iter().any(|f| f == MIGRATE_MACHINE_PIN),
                "{step}: {new:?}"
            );
        }
        if i + 1 < nodes.len() && advisories_is_new {
            // 섞인 판: 옛 노드는 종류 `advisories`를 풀지 못하므로 새 노드가 권고 파일 가져오기를 409 `cluster_upgrading`으로
            // 거절한다(서명 확인 전에).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/advisories",
                serde_json::json!({"json": "{}", "signature": "00"}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && tools_rerun_is_new && !guest_tools_is_new {
            // 섞인 판: 옛 노드는 `GuestToolsStatus.reinstall`을 풀지 못하므로 다시 깔기는 표 없이 `pending`만 쓰고(계획 141),
            // 옛 노드도 그 VM을 읽는다.
            // 게스트 도구도 새 기능이면(앞 판이 계획 96 앞) 자동 설치 자체가 409다 — 위 `guest_tools_is_new`가 본다.
            let vm = format!("rerun-{step}");
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/vms",
                serde_json::json!({ "name": vm, "spec": {
                    "cpu": { "cores": 1 }, "memory_mib": 128,
                    "guest_agent": { "install": true } } }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CREATED, "{step}: {body}");
            let (status, body) = post_api(
                &nodes[i],
                &token,
                &format!("/vms/{vm}/guest/tools/reinstall"),
                serde_json::json!({}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::OK, "{step}: {body}");
            assert_eq!(body["state"], "pending", "{step}: {body}");
            assert!(body.get("reinstall").is_none(), "{step}: {body}");
            let old_node = &nodes[nodes.len() - 1];
            let (status, body) = get_api(old_node, &token, &format!("/vms/{vm}")).await;
            assert_eq!(status, reqwest::StatusCode::OK, "{step}: {body}");
        }
        if i + 1 < nodes.len() && ceph_key_is_new {
            // 섞인 판: 옛 노드는 키 교체 칸(`CephKeys`)과 Task를 풀지 못하므로 409 `cluster_upgrading`(계획 131-3)
            for path in ["/ceph/keys/rotate", "/ceph/keys/revoke"] {
                let (status, body) = post_api(&nodes[i], &token, path, serde_json::json!({})).await;
                assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
                assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
            }
        }
        if i + 1 < nodes.len() && router_policies_is_new {
            // 섞인 판: 옛 노드는 라우터 스펙의 `policies`를 풀지 못하므로 새 노드가 정책 있는 라우터를 409
            // `cluster_upgrading`으로 거절한다(계획 139-3, SDN이 없어도 판 확인이 먼저다).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/routers",
                serde_json::json!({ "name": "policy-probe", "spec": { "policies": [
                    { "priority": 100, "protocol": "tcp", "action": { "type": "drop" } }] } }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && ceph_crush_is_new {
            // 섞인 판: 옛 노드는 CRUSH 맞추기 Task와 랙 장애 영역을 풀지 못하므로 409 `cluster_upgrading`(계획 131-2)
            for (path, body) in [
                ("/ceph/crush", serde_json::json!({})),
                (
                    "/ceph/pools",
                    serde_json::json!({ "name": "racked", "policy": { "failure_domain": "rack" } }),
                ),
            ] {
                let (status, body) = post_api(&nodes[i], &token, path, body).await;
                assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
                assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
            }
        }
        if i + 1 < nodes.len() && ceph_pool_change_is_new {
            // 섞인 판: 옛 노드는 정책 바꾸기 Task를 풀지 못하므로 새 노드가 미리 보기·바꾸기를 409 `cluster_upgrading`으로
            // 거절한다(계획 131-1, Ceph가 없어도 판 확인이 먼저다).
            for what in ["preview", "policy"] {
                let (status, body) = post_api(
                    &nodes[i],
                    &token,
                    &format!("/ceph/pools/vmpool/{what}"),
                    serde_json::json!({ "size": 3 }),
                )
                .await;
                assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
                assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
            }
        }
        if i + 1 < nodes.len() && ceph_maintenance_is_new {
            // 섞인 판: 옛 노드는 차례 재시작 Task를 풀지 못하므로 새 노드가 409 `cluster_upgrading`으로 거절한다(계획 130-3).
            let (status, body) =
                post_api(&nodes[i], &token, "/ceph/restart", serde_json::json!({})).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && volume_wipe_is_new {
            // 섞인 판: 옛 노드는 풀의 새 칸 `wipe_on_delete`를 풀지 못하므로 새 노드가 그 값을 409 `cluster_upgrading`으로
            // 거절한다(계획 127-5).
            let (status, body) = patch_api(
                &nodes[i],
                &token,
                "/storage-pools/local",
                serde_json::json!({ "wipe_on_delete": "zero" }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && audit_chain_is_new {
            // 섞인 판: 옛 노드는 감사 사슬 경보 조건을 풀지 못하므로 새 노드가 그 규칙 만들기를 409 `cluster_upgrading`으로
            // 거절하고, 사슬 확인은 아직 옛 판인 노드를 `unsupported`로 보인다(계획 127-1).
            let (status, got) = post_api(
                &nodes[i],
                &token,
                "/alert-rules",
                serde_json::json!({"name": "audit-chain-probe",
                    "spec": {"condition": {"kind": "audit_chain_broken"}, "severity": "critical", "targets": []}}),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {got}");
            assert_eq!(got["code"], "cluster_upgrading", "{step}: {got}");
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .get(format!("{}/api/v1/audit/verify", nodes[i].server()))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::OK, "{step}");
            let body: Value = resp.json().await.unwrap();
            let last = &nodes[nodes.len() - 1].name;
            let old = body["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["node"] == last.as_str())
                .unwrap_or_else(|| panic!("{step}: {body}"));
            assert_eq!(old["state"], "unsupported", "{step}: {body}");
        }
        if i + 1 < nodes.len() && audit_hardening_is_new {
            // 섞인 판: 옛 노드는 역할 `auditor`를 풀지 못하므로 새 노드가 그 사용자 만들기를 409 `cluster_upgrading`으로
            // 거절한다(계획 151-4).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/users",
                serde_json::json!({ "name": "auditor-probe", "password": "password-1", "role": "auditor" }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && disk_move_is_new {
            // 섞인 판: 옛 노드는 볼륨 옮기기 Task를 풀지 못하므로 새 노드가 옮기기를 409 `cluster_upgrading`으로
            // 거절한다(계획 121).
            let (status, body) = post_api(
                &nodes[i],
                &token,
                "/volumes/root/move",
                serde_json::json!({ "pool": "local" }),
            )
            .await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && host_reserve_is_new {
            // 섞인 판: 옛 노드는 `host_resources.reserved_memory_mib`가 든 Node를 풀지 못하므로 새 노드가 그 칸 쓰기를
            // 409 `cluster_upgrading`으로 거절한다(계획 147).
            let (status, node) =
                get_api(&nodes[i], &token, &format!("/nodes/{}", nodes[i].name)).await;
            assert_eq!(status, reqwest::StatusCode::OK, "{step}: {node}");
            let mut spec = node["spec"].clone();
            spec["host_resources"] = serde_json::json!({ "reserved_memory_mib": 1024 });
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .put(format!(
                    "{}/api/v1/nodes/{}",
                    nodes[i].server(),
                    nodes[i].name
                ))
                .bearer_auth(&token)
                .json(&serde_json::json!({ "spec": spec }))
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && shared_disks_is_new {
            // 섞인 판: 옛 노드는 볼륨의 공유 표시를 모르므로 새 노드가 공유 켜기를 409 `cluster_upgrading`으로
            // 거절한다(계획 121).
            let resp = reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .build()
                .unwrap()
                .put(format!("{}/api/v1/volumes/root/shared", nodes[i].server()))
                .bearer_auth(&token)
                .json(&serde_json::json!({ "shared": true }))
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && host_trust_is_new {
            // 섞인 판: 옛 노드는 호스트 신뢰 경보 조건을 풀지 못하므로 새 노드가 그 규칙 만들기를 409 `cluster_upgrading`으로
            // 거절한다(계획 105).
            let (status, body) = create_trust_rule(&nodes[i], &token).await;
            assert_eq!(status, reqwest::StatusCode::CONFLICT, "{step}: {body}");
            assert_eq!(body["code"], "cluster_upgrading", "{step}: {body}");
        }
        if i + 1 < nodes.len() && metrics_stream_is_new {
            // 섞인 판: 새 API 노드는 옛 노드의 지표를 묻기로 메워 실어 준다(계획 100).
            metrics_arrive(&nodes[i], &token, &nodes[i + 1].name).await;
        }
        if i == 0 && spaces_only_is_new {
            // 섞인 판: 옛 노드가 남았으면 종류 폴더를 그대로 만들고 바꾸지 않는다(계획 102). 모두 올리면 리더가 바꾼다(아래).
            let created = nodes[i]
                .ctl_json(&["folder", "create", "/vm-mixed", "--kind", "vm"])
                .await;
            assert_eq!(created["spec"]["kind"], "vm", "{step}: {created}");
        }
        if i + 1 < nodes.len() && workspaces_is_new {
            // 섞인 판: 옛 노드는 폴더 종류 `workspace`를 풀지 못하므로 새 노드가 공간 만들기를 거절한다(계획 83).
            let err = nodes[i]
                .ctl(&["folder", "create", "/ws-mixed", "--kind", "workspace"])
                .await
                .unwrap_err();
            assert!(
                err.to_string().ends_with("(cluster_upgrading)"),
                "{step}: {err}"
            );
        }
    }

    // 모두 지금 판: 모든 노드가 이 빌드의 기능을 다 알린다.
    for d in &nodes {
        let node = nodes[0].ctl_json(&["node", "get", &d.name]).await;
        for f in FEATURES {
            assert!(
                node["status"]["features"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|x| x == f),
                "{} lacks {f}: {node}",
                d.name
            );
        }
    }
    // 모두 새 판: OVN을 쓰는 노드가 없으므로 리더가 OVN 전용 CA를 지운다(계획 173).
    wait_for("the OVN CA to go away", SLOW, || async {
        nodes[0].ctl_json(&["cluster", "status"]).await["ovn_ca_fingerprint"].is_null()
    })
    .await;
    // 업그레이드로 처음 이 판이 되면 기본 안전 규칙이 한 번 깔린다(앞 판이 이미 알았으면 그때 깔려 있다).
    let mut want: Vec<String> = default_safety_rules()
        .into_iter()
        .map(|(n, _)| n.to_string())
        .collect();
    want.sort();
    wait_for("default safety rules", SLOW, || async {
        default_rules(&nodes[1]).await == want
    })
    .await;
    wait_for("the defaults_installed mark", SLOW, || async {
        let settings = nodes[2].ctl_json(&["settings", "get"]).await;
        settings["status"]["alerts"]["defaults_installed"] == true
    })
    .await;
    // 새 기능이 어느 노드로든 된다.
    assert_eq!(
        ai_settings_status(&nodes[1], &token).await,
        reqwest::StatusCode::OK
    );
    nodes[2]
        .ctl(&["alert", "rule", "create", "quiet", "--node-offline"])
        .await
        .unwrap();
    nodes[1]
        .ctl(&[
            "alert",
            "rule",
            "create",
            "tree",
            "--when",
            "node.cpu > 90 and node.mem_percent > 90",
        ])
        .await
        .unwrap();
    // 기본 규칙을 그사이 누가(올린 노드의 기본 규칙 손질) 바꾸면 409다 — 설계대로 다시 부르면 남은 것만 더한다.
    let mut tries = 0;
    loop {
        match nodes[1]
            .ctl(&["alert", "rule", "attach-defaults", "--target", "hook"])
            .await
        {
            Ok(_) => break,
            Err(e) if tries < 5 && e.to_string().contains("revision_mismatch") => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(e) => panic!("attach-defaults: {e}"),
        }
    }
    let rule = nodes[0]
        .ctl_json(&["alert", "rule", "get", "default-node-offline"])
        .await;
    assert_eq!(
        rule["spec"]["targets"],
        serde_json::json!(["hook"]),
        "{rule}"
    );
    // 백업 잠금 정책(계획 78)을 받고 새 백업이 잠긴다.
    nodes[1]
        .ctl(&[
            "pool",
            "set",
            "bk",
            "--backup-lock-days",
            "1",
            "--confirm",
            "bk",
        ])
        .await
        .unwrap();
    nodes[2]
        .ctl(&["backup", "create", "web", "--pool", "bk", "--name", "b2"])
        .await
        .unwrap();
    let b2 = nodes[0].ctl_json(&["backup", "get", "b2"]).await;
    assert_eq!(b2["status"]["lock"]["source"], "policy", "{b2}");
    let err = nodes[0].ctl(&["backup", "delete", "b2"]).await.unwrap_err();
    assert!(err.to_string().ends_with("(backup_locked)"), "{err}");
    // 모두 새 판: 리더가 종류 폴더를 공간으로 바꾼다(계획 102).
    if spaces_only_is_new {
        wait_for("kind folders converted to workspaces", SLOW, || async {
            let folders = nodes[1].ctl_json(&["folder", "list"]).await;
            let items = folders.as_array().cloned().unwrap_or_default();
            items.iter().any(|f| f["spec"]["name"] == "vm-mixed")
                && items.iter().all(|f| f["spec"]["kind"] == "workspace")
        })
        .await;
    }
    if metrics_stream_is_new {
        // 모두 올리면 다른 노드의 지표를 노드 사이 흐름으로 받는다(계획 100).
        metrics_arrive(&nodes[1], &token, &nodes[2].name).await;
    }
    // 용량 예측(계획 81)과 공간(계획 83)이 된다.
    nodes[1].ctl(&["forecast"]).await.unwrap();
    nodes[2]
        .ctl(&["folder", "create", "/ws", "--kind", "workspace"])
        .await
        .unwrap();
    check_reads_and_writes(&nodes, "new", &kept, &token).await;

    downgrade(&mut nodes, &old, &token).await;
}

/// 되돌리기(지금 판 → 앞 판): 노드 하나를 멈추고 같은 데이터 디렉터리로 앞 판을 켠다. 되돌리기는 지원하지 않는다 — 계획 79
/// 판부터는 데이터 디렉터리의 데이터 형식 번호(`{data_dir}/data-format`)가 앞 판의 것보다 크면 분명한 오류로 거절하지만(아래
/// [`a_data_directory_of_a_newer_build_is_refused`]), 형식이 같거나 그 검사가 없는 앞 판(계획 78 이하)은 켜진다. 그 동작을
/// 기록하고, 남은 두 노드가 그대로 돌며 그 노드를 다시 지금 판으로 켜면 돌아오는지 본다.
async fn downgrade(nodes: &mut [Daemon], old: &PathBuf, token: &str) {
    nodes[2].stop();
    let d = &nodes[2];
    d.write_qemu_user(true);
    let log = d.path("downgrade.log");
    let out = std::fs::File::create(&log).unwrap();
    let mut child = Command::new(old)
        .arg("--config")
        .arg(d.path("opld.toml"))
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let exited = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() > deadline {
            break None;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    let api = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
        .get(format!("{}/api/v1/settings", d.server()))
        .bearer_auth(token)
        .send()
        .await
        .map(|r| r.status());
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    eprintln!("downgrade: exited {exited:?}, GET /settings {api:?}\n{text}");
    if exited.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    // 남은 두 노드는 그대로 읽고 쓴다.
    nodes[0]
        .ctl(&["vm", "create", "after-downgrade", "--memory", "128"])
        .await
        .unwrap();
    // 다른 노드는 자기 상태 머신을 읽으므로 쓰기가 닿기를 기다린다.
    eventually("after-downgrade on node2", || async {
        nodes[1]
            .ctl(&["vm", "get", "after-downgrade"])
            .await
            .is_ok()
    })
    .await;
    nodes[1]
        .ctl(&["vm", "delete", "after-downgrade"])
        .await
        .unwrap();
    // 다시 지금 판으로 켜면 돌아온다.
    nodes[2].binary = None;
    nodes[2].start().await;
    let name = nodes[2].name.clone();
    wait_for("node3 back on the new build", SLOW, || {
        on_this_build(&nodes[0], &name)
    })
    .await;
    nodes[2].ctl(&["vm", "get", "web"]).await.unwrap();
}

/// 더 새 판(더 큰 데이터 형식 번호)이 쓴 데이터 디렉터리로는 켜지 않고 분명한 오류로 끝나며, 오류 글이 말하는 대로 그 파일을
/// 지우면 켜진다. 리뷰 1 전의 계획 79 빌드가 적은 기능 목록(`features`, 이 빌드가 모르는 이름)은 켜기를 막지 않는다 — 실험실은
/// 그런 디렉터리에서 올라온다. 앞 판이 없어도 돈다.
#[tokio::test]
async fn a_data_directory_of_a_newer_build_is_refused() {
    let mut d = Daemon::new("node1", "");
    d.start().await;
    d.init("future").await;
    d.stop();
    let format = d.data_dir().join("data-format");
    let mine: u32 = std::fs::read_to_string(&format)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    std::fs::write(&format, format!("{}\n", mine + 1)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_orbivisord"))
        .arg("--config")
        .arg(d.path("opld.toml"))
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(&format!(
            "was last used by a newer orbivisord (data format {}, this build reads up to {mine}); downgrading is not supported",
            mine + 1
        )) && stderr.contains(&format!("delete {}", format.display())),
        "{stderr}"
    );
    // 빠져나가는 길: 형식 파일을 지우면 켜진다. 옛 기능 목록 파일은 막지 않고 지워진다.
    std::fs::remove_file(&format).unwrap();
    let legacy = d.data_dir().join("features");
    std::fs::write(&legacy, "alert-safety\nfrom-a-branch-build\n").unwrap();
    d.start().await;
    d.login().await;
    d.ctl(&["cluster", "status"]).await.unwrap();
    assert!(!legacy.exists());
    assert_eq!(
        std::fs::read_to_string(&format).unwrap().trim(),
        mine.to_string()
    );
}
