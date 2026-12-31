use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 모든 리소스가 공유하는 봉투. spec은 API가, status는 reconciler가 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Resource<S, T> {
    pub id: Uuid,
    pub name: String,
    /// 마지막 수정이 커밋된 Raft 로그 인덱스. 아직 저장되지 않았으면 0.
    pub revision: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    pub spec: S,
    pub status: T,
}

impl<S, T: Default> Resource<S, T> {
    pub fn new(name: impl Into<String>, spec: S) -> Self {
        Self {
            id: Uuid::now_v7(),
            name: name.into(),
            revision: 0,
            labels: BTreeMap::new(),
            spec,
            status: T::default(),
        }
    }
}

/// 클러스터 저장소가 구분하는 리소스 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Vm,
    StoragePool,
    Volume,
    Node,
    Task,
    User,
    ApiToken,
    Cluster,
    JoinToken,
    Network,
    Snapshot,
    SecurityGroup,
    Backup,
    BackupJob,
    VmImport,
    Settings,
    Realm,
    Remote,
    Session,
    VipHolder,
    HaGroup,
    PlacementRule,
    NodeFence,
    HaCheck,
    Ceph,
    AlertRule,
    NotificationTarget,
    Folder,
    Grant,
    AccessRole,
    Group,
    TwoFactor,
    CpuCatalog,
    Sdn,
    Router,
    FloatingIp,
    /// OVN 부하 분산기(계획 67)
    LoadBalancer,
    /// 단순 → SDN 네트워크 옮기기(계획 67)
    NetworkMigration,
    /// 백업 저장소(계획 68)
    BackupStore,
    /// 저장한 vCenter·ESXi 연결(계획 72)
    VmwareSource,
    /// VMware 이전 계획(계획 72)
    VmwareMigration,
    /// VMware 이전 계획 안의 VM 하나(계획 72)
    VmwareVm,
    /// VM의 OVA/OVF 내보내기(계획 72)
    VmExport,
    /// 선언형 적용 묶음 — 마지막 선언·드리프트(계획 73)
    ApplySet,
    /// ACME 계정(계획 73)
    AcmeAccount,
    /// ACME DNS-01 공급자(계획 73)
    AcmeDns,
    /// ACME로 받는 공개 인증서(계획 73)
    Certificate,
    /// DR 복구 계획(계획 76)
    RecoveryPlan,
    /// DR 실행 기록 — 시험·장애 조치·뒷정리(계획 76)
    DrRun,
    /// DR 계획의 VM 하나를 복제하는 것과 그 시점(계획 196)
    VmReplica,
    /// 복구 증명 일정(계획 202)
    RecoveryProof,
    /// 서명한 복구 증명 보고서(계획 202)
    RecoveryReport,
    /// 랜섬웨어 자동 대응의 정책(계획 203)
    RansomwarePolicy,
    /// 랜섬웨어 사건(계획 203)
    RansomwareIncident,
    /// 승인형 AI 운영의 정책(계획 204)
    RemediationPolicy,
    /// 경보를 조사해 올린 조치 제안(계획 204)
    Remediation,
    /// 노드 하드웨어 감시 설정 — BMC 연결(계획 82)
    NodeHardware,
    /// AI 운영 도우미 설정 — 싱글턴 `default`(계획 84)
    AiAssistant,
    /// 볼륨 하나의 스냅샷(계획 88)
    VolumeSnapshot,
    /// 흐름 관측 범위(계획 89)
    FlowWatch,
    /// 포트 미러링(계획 183)
    PortMirror,
    /// 흐름 → 보안 그룹 제안(계획 89)
    FlowSuggestion,
    /// 노드 전원 관리 — 깨우기 방법·DPM 단계(계획 93)
    NodePower,
    /// GPU 풀 — passthrough·vGPU·MIG(계획 94)
    GpuPool,
    /// 노드 그룹 — 호스트 집합(계획 94)
    NodeGroup,
    /// 키 공급자 — 디스크 암호화 KEK(계획 103)
    KeyProvider,
    /// 노드 신뢰 — 승인한 TPM AK·PCR과 리더의 판정(계획 105, 내부 상태)
    NodeTrust,
    /// 네트워크 영역 — 뒷받침·기본 MTU·태그 범위(계획 107)
    NetworkZone,
    /// 복구 시험 — 백업을 거품 네트워크에 복원해 부팅을 확인(계획 108)
    RecoveryCheck,
    /// 경보 무음 — 정한 시간 동안 맞는 경보의 알림만 보내지 않음(계획 111-2)
    AlertSilence,
    /// 클러스터 업그레이드 — 노드를 하나씩 비우고 올리고 되돌리는 조율(계획 118)
    ClusterUpgrade,
    /// 스마트 랙 PDU — 콘센트 계량·제어(계획 123)
    Pdu,
    /// 서명된 취약점 권고 파일 — 이름 `default` 하나(계획 143-5b)
    Advisories,
    /// 클러스터 상태 백업 설정 — 싱글턴 `default`(계획 143)
    StateBackup,
    /// 올린 업데이트 묶음 — 서명한 목록과 노드별 준비(계획 152)
    UpdateBundle,
    /// 사용자별 화면 설정(계획 161)
    UserPrefs,
    /// 노드가 올린 인증서 서명 요청(계획 171)
    CaRequest,
    /// 올린 TLS 인증서 — 부하 분산기의 TLS 리스너에 붙인다(계획 178-3)
    TlsCertificate,
    /// IdP가 SCIM으로 넣은 그룹(계획 193)
    ScimGroup,
    /// VM에 붙이는 공유 폴더(계획 194)
    SharedFolder,
    /// S3 버킷과 접근 키(계획 195)
    S3Bucket,
}

impl Kind {
    /// 모든 종류(선언 순서). 종류마다 도는 시험과 권한 표가 쓴다.
    pub const ALL: [Kind; 81] = [
        Kind::Vm,
        Kind::StoragePool,
        Kind::Volume,
        Kind::Node,
        Kind::Task,
        Kind::User,
        Kind::ApiToken,
        Kind::Cluster,
        Kind::JoinToken,
        Kind::Network,
        Kind::Snapshot,
        Kind::SecurityGroup,
        Kind::Backup,
        Kind::BackupJob,
        Kind::VmImport,
        Kind::Settings,
        Kind::Realm,
        Kind::Remote,
        Kind::Session,
        Kind::VipHolder,
        Kind::HaGroup,
        Kind::PlacementRule,
        Kind::NodeFence,
        Kind::HaCheck,
        Kind::Ceph,
        Kind::AlertRule,
        Kind::NotificationTarget,
        Kind::Folder,
        Kind::Grant,
        Kind::AccessRole,
        Kind::Group,
        Kind::TwoFactor,
        Kind::CpuCatalog,
        Kind::Sdn,
        Kind::Router,
        Kind::FloatingIp,
        Kind::LoadBalancer,
        Kind::NetworkMigration,
        Kind::BackupStore,
        Kind::VmwareSource,
        Kind::VmwareMigration,
        Kind::VmwareVm,
        Kind::VmExport,
        Kind::ApplySet,
        Kind::AcmeAccount,
        Kind::AcmeDns,
        Kind::Certificate,
        Kind::RecoveryPlan,
        Kind::DrRun,
        Kind::VmReplica,
        Kind::RecoveryProof,
        Kind::RecoveryReport,
        Kind::RansomwarePolicy,
        Kind::RansomwareIncident,
        Kind::RemediationPolicy,
        Kind::Remediation,
        Kind::NodeHardware,
        Kind::AiAssistant,
        Kind::VolumeSnapshot,
        Kind::FlowWatch,
        Kind::PortMirror,
        Kind::FlowSuggestion,
        Kind::NodePower,
        Kind::GpuPool,
        Kind::NodeGroup,
        Kind::KeyProvider,
        Kind::NodeTrust,
        Kind::NetworkZone,
        Kind::RecoveryCheck,
        Kind::AlertSilence,
        Kind::ClusterUpgrade,
        Kind::Pdu,
        Kind::Advisories,
        Kind::StateBackup,
        Kind::UpdateBundle,
        Kind::UserPrefs,
        Kind::CaRequest,
        Kind::TlsCertificate,
        Kind::ScimGroup,
        Kind::SharedFolder,
        Kind::S3Bucket,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Vm => "vm",
            Kind::StoragePool => "storage-pool",
            Kind::Volume => "volume",
            Kind::Node => "node",
            Kind::Task => "task",
            Kind::User => "user",
            Kind::ApiToken => "api-token",
            Kind::Cluster => "cluster",
            Kind::JoinToken => "join-token",
            Kind::Network => "network",
            Kind::Snapshot => "snapshot",
            Kind::SecurityGroup => "security-group",
            Kind::Backup => "backup",
            Kind::BackupJob => "backup-job",
            Kind::VmImport => "vm-import",
            Kind::Settings => "settings",
            Kind::Realm => "realm",
            Kind::Remote => "remote",
            Kind::Session => "session",
            Kind::VipHolder => "vip-holder",
            Kind::HaGroup => "ha-group",
            Kind::PlacementRule => "placement-rule",
            Kind::NodeFence => "node-fence",
            Kind::HaCheck => "ha-check",
            Kind::Ceph => "ceph",
            Kind::AlertRule => "alert-rule",
            Kind::NotificationTarget => "notification-target",
            Kind::Folder => "folder",
            Kind::Grant => "grant",
            Kind::AccessRole => "access-role",
            Kind::Group => "group",
            Kind::TwoFactor => "two-factor",
            Kind::CpuCatalog => "cpu-catalog",
            Kind::Sdn => "sdn",
            Kind::Router => "router",
            Kind::FloatingIp => "floating-ip",
            Kind::LoadBalancer => "load-balancer",
            Kind::NetworkMigration => "network-migration",
            Kind::BackupStore => "backup-store",
            Kind::VmwareSource => "vmware-source",
            Kind::VmwareMigration => "vmware-migration",
            Kind::VmwareVm => "vmware-vm",
            Kind::VmExport => "vm-export",
            Kind::ApplySet => "apply-set",
            Kind::AcmeAccount => "acme-account",
            Kind::AcmeDns => "acme-dns",
            Kind::Certificate => "certificate",
            Kind::RecoveryPlan => "recovery-plan",
            Kind::DrRun => "dr-run",
            Kind::VmReplica => "vm-replica",
            Kind::RecoveryProof => "recovery-proof",
            Kind::RecoveryReport => "recovery-report",
            Kind::RansomwarePolicy => "ransomware-policy",
            Kind::RansomwareIncident => "ransomware-incident",
            Kind::RemediationPolicy => "remediation-policy",
            Kind::Remediation => "remediation",
            Kind::NodeHardware => "node-hardware",
            Kind::AiAssistant => "ai-assistant",
            Kind::VolumeSnapshot => "volume-snapshot",
            Kind::FlowWatch => "flow-watch",
            Kind::PortMirror => "port-mirror",
            Kind::FlowSuggestion => "flow-suggestion",
            Kind::NodePower => "node-power",
            Kind::GpuPool => "gpu-pool",
            Kind::NodeGroup => "node-group",
            Kind::KeyProvider => "key-provider",
            Kind::NodeTrust => "node-trust",
            Kind::NetworkZone => "network-zone",
            Kind::RecoveryCheck => "recovery-check",
            Kind::AlertSilence => "alert-silence",
            Kind::ClusterUpgrade => "cluster-upgrade",
            Kind::Pdu => "pdu",
            Kind::Advisories => "advisories",
            Kind::UpdateBundle => "update-bundle",
            Kind::UserPrefs => "user-prefs",
            Kind::CaRequest => "ca-request",
            Kind::TlsCertificate => "tls-certificate",
            Kind::ScimGroup => "scim-group",
            Kind::SharedFolder => "shared-folder",
            Kind::S3Bucket => "s3-bucket",
            Kind::StateBackup => "state-backup",
        }
    }

    /// 설정 이력(계획 73 §7.2)을 남기는 종류인지. 설정 리소스(사람·apply·Terraform이 spec을 고치는 것)만 남기고, 작업 기록
    /// (자기 status가 이력)·비밀 덩어리·클러스터 설치 상태·노드가 스스로 쓰는 것은 뺀다. 새 종류는 여기서 넣거나 빼야
    /// 시험(`every_kind_is_classified_for_history`)이 통과한다.
    pub fn history_tracked(self) -> bool {
        match self {
            Kind::Vm
            | Kind::StoragePool
            | Kind::Volume
            | Kind::Network
            | Kind::SecurityGroup
            | Kind::BackupJob
            | Kind::Settings
            | Kind::Realm
            | Kind::Remote
            | Kind::HaGroup
            | Kind::PlacementRule
            | Kind::NodeFence
            | Kind::NodeHardware
            | Kind::NodePower
            // 계획 123: PDU 등록(비밀은 이력에서 가린다)
            | Kind::Pdu
            | Kind::GpuPool
            | Kind::NodeGroup
            | Kind::KeyProvider
            | Kind::AiAssistant
            | Kind::HaCheck
            | Kind::AlertRule
            | Kind::NotificationTarget
            | Kind::Folder
            | Kind::Grant
            | Kind::AccessRole
            | Kind::Group
            | Kind::Router
            | Kind::FloatingIp
            | Kind::LoadBalancer
            | Kind::NetworkZone
            | Kind::BackupStore
            | Kind::VmwareSource
            | Kind::ApplySet
            | Kind::AcmeAccount
            | Kind::AcmeDns
            | Kind::Certificate
            | Kind::TlsCertificate
            | Kind::RecoveryPlan
            | Kind::RansomwarePolicy
            | Kind::RemediationPolicy
            | Kind::PortMirror
            | Kind::SharedFolder
            | Kind::S3Bucket
            | Kind::User => true,
            Kind::Node
            | Kind::Task
            | Kind::ApiToken
            | Kind::Cluster
            | Kind::JoinToken
            | Kind::Snapshot
            | Kind::Backup
            | Kind::VmImport
            | Kind::Session
            | Kind::VipHolder
            | Kind::Ceph
            | Kind::TwoFactor
            | Kind::CpuCatalog
            | Kind::Sdn
            | Kind::NetworkMigration
            | Kind::VmwareMigration
            | Kind::VmwareVm
            | Kind::VmExport
            | Kind::DrRun
            // 계획 196: 리더가 계획을 보고 만들며 회차마다 status가 바뀐다(이력은 계획에 있다).
            | Kind::VmReplica
            // 계획 108: 복구 시험은 DR 실행처럼 작업 기록이다(자기 status가 이력).
            | Kind::RecoveryCheck
            // 계획 202: 일정은 회차마다 status가 바뀌고 보고서는 그 자체가 기록이다(만들기·고치기는 감사 기록에 남는다).
            | Kind::RecoveryProof
            | Kind::RecoveryReport
            // 계획 203: 사건은 그 자체가 기록이다.
            | Kind::RansomwareIncident
            // 계획 204: 조치 제안도 그 자체가 기록이다.
            | Kind::Remediation
            // 계획 111-2: 무음은 운영 중의 짧은 조치다(만들기·끝내기는 감사 기록에 남는다).
            | Kind::AlertSilence
            // 계획 118: 업그레이드는 작업 기록이다(자기 status가 이력).
            | Kind::ClusterUpgrade
            | Kind::VolumeSnapshot
            | Kind::FlowWatch
            | Kind::FlowSuggestion
            // 계획 143: 상태 백업 설정은 비밀(봉인 키)을 담고 status가 실행마다 바뀐다(설정·실행은 감사 기록에 남는다).
            | Kind::StateBackup
            // 계획 105: 리더의 challenge가 10분마다 바뀐다(승인·취소는 감사 기록에 남는다).
            | Kind::NodeTrust
            // 계획 143-5b: 권고 파일은 서명한 덩어리 그대로다(가져오기는 감사 기록에 남는다).
            | Kind::Advisories
            // 계획 152: 올린 묶음도 서명한 덩어리 그대로다(올리기·지우기는 감사 기록에 남는다).
            | Kind::UpdateBundle
            // 계획 161: 화면 설정은 클러스터의 설정이 아니다.
            | Kind::UserPrefs
            // 계획 171: 기다리는 요청은 설정이 아니다.
            | Kind::CaRequest
            // 계획 193: IdP가 밀어 넣는 것이다(바뀐 것은 감사 기록에 남는다).
            | Kind::ScimGroup => false,
        }
    }

    /// 이름(`as_str`)으로 찾는다.
    pub fn parse(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.as_str() == name)
    }
}

/// 리소스 이름 규칙: DNS 레이블처럼 1~63자의 영문 소문자, 숫자, `-`이고 `-`로 시작하거나 끝나지 않는다.
/// 저장소는 이름의 유일성만 보므로 API가 생성할 때 확인한다.
pub fn validate_name(name: &str) -> Result<(), NameError> {
    let ok = (1..=63).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-');
    if ok {
        Ok(())
    } else {
        Err(NameError(name.to_string()))
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "invalid name {0:?}: use 1-63 lowercase letters, digits and '-', not starting or ending with '-'"
)]
pub struct NameError(String);

impl NameError {
    pub(crate) fn new(name: &str) -> Self {
        Self(name.to_string())
    }
}

/// spec 타입과 리소스 종류, status 타입을 묶는다. 클러스터 저장소의 타입 있는 API가 쓴다.
pub trait ResourceSpec: Serialize + DeserializeOwned + Clone + Send + Sync + 'static {
    const KIND: Kind;
    type Status: Serialize + DeserializeOwned + Clone + Default + Send + Sync + 'static;
}

/// 쿠버네티스 클러스터 레이블(계획 88 §6): CAPI·CSI·CCM이 붙이고, 복제가 만든 디스크 볼륨에도 VM의 값을 붙인다.
pub const K8S_CLUSTER_LABEL: &str = "k8s.orbivisor.io/cluster";
/// 설명 레이블(계획 88 — VM에는 설명 칸이 없어 `CloneRequest.description`을 여기에 둔다)
pub const DESCRIPTION_LABEL: &str = "orbivisor.io/description";

/// 이전 출처 레이블(계획 80 리뷰 2): 새 이전 마법사가 만든 리소스에 서버가 단다(VM 만들기 `?migrated_from=disk_image`,
/// 복구 계획 만들기 `?migrated_from=orbivisor`). 사용자는 붙이거나 바꾸거나 지울 수 없다 — 만들기 요청의 값은 버리고, 고치기는
/// 지금 값을 둔다([`keep_migrated_from`]). 이전·가져오기 목록이 이 레이블로 그 줄을 찾는다.
pub const MIGRATED_FROM_LABEL: &str = "orbivisor.io/migrated-from";

/// 이전 출처(레이블 값은 [`MigratedFrom::as_str`])
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MigratedFrom {
    /// 디스크 이미지(qcow2·vmdk·raw)로 만든 VM
    DiskImage,
    /// 다른 Orbivisor 클러스터에서 옮기는 복구 계획
    Orbivisor,
}

impl MigratedFrom {
    pub fn as_str(self) -> &'static str {
        match self {
            MigratedFrom::DiskImage => "disk_image",
            MigratedFrom::Orbivisor => "orbivisor",
        }
    }
}

/// 만들기: 요청 레이블의 이전 출처를 버리고 서버가 정한 값(`from`)만 단다.
pub fn set_migrated_from(labels: &mut BTreeMap<String, String>, from: Option<MigratedFrom>) {
    labels.remove(MIGRATED_FROM_LABEL);
    if let Some(from) = from {
        labels.insert(MIGRATED_FROM_LABEL.into(), from.as_str().into());
    }
}

/// 고치기: 이전 출처는 요청과 상관없이 지금 값 그대로(레이블을 통째로 보내는 PUT이 지우지 않게)
pub fn keep_migrated_from(
    current: &BTreeMap<String, String>,
    mut next: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    next.remove(MIGRATED_FROM_LABEL);
    if let Some(v) = current.get(MIGRATED_FROM_LABEL) {
        next.insert(MIGRATED_FROM_LABEL.into(), v.clone());
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrated_from_is_set_by_the_server_only() {
        let mut labels = BTreeMap::from([
            (MIGRATED_FROM_LABEL.to_string(), "forged".to_string()),
            ("team".to_string(), "a".to_string()),
        ]);
        set_migrated_from(&mut labels, None);
        assert_eq!(labels.get(MIGRATED_FROM_LABEL), None);
        set_migrated_from(&mut labels, Some(MigratedFrom::DiskImage));
        assert_eq!(labels[MIGRATED_FROM_LABEL], "disk_image");
        // 고치기는 지금 값을 둔다: 빼도 남고, 바꿔도 그대로, 없던 것은 붙지 않는다
        let kept = keep_migrated_from(&labels, BTreeMap::new());
        assert_eq!(kept[MIGRATED_FROM_LABEL], "disk_image");
        let next = BTreeMap::from([(MIGRATED_FROM_LABEL.to_string(), "orbivisor".to_string())]);
        assert_eq!(
            keep_migrated_from(&labels, next)[MIGRATED_FROM_LABEL],
            "disk_image"
        );
        let next = BTreeMap::from([(MIGRATED_FROM_LABEL.to_string(), "x".to_string())]);
        assert!(keep_migrated_from(&BTreeMap::new(), next).is_empty());
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
    struct DummyStatus {
        ready: bool,
    }

    #[test]
    fn new_resource_has_v7_id_zero_revision_and_default_status() {
        let r: Resource<u32, DummyStatus> = Resource::new("web-01", 7);
        assert_eq!(r.id.get_version_num(), 7);
        assert_eq!(r.name, "web-01");
        assert_eq!(r.revision, 0);
        assert!(r.labels.is_empty());
        assert_eq!(r.spec, 7);
        assert_eq!(r.status, DummyStatus::default());
    }

    #[test]
    fn kind_serializes_as_its_str() {
        for kind in Kind::ALL {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
            assert_eq!(
                serde_json::from_value::<Kind>(kind.as_str().into()).unwrap(),
                kind
            );
        }
        // ALL은 빠짐없고 겹치지 않는다(새 종류를 더하면 길이와 함께 고친다).
        let set: std::collections::BTreeSet<Kind> = Kind::ALL.into_iter().collect();
        assert_eq!(set.len(), Kind::ALL.len());
        assert_eq!(
            Kind::ALL.last().map(|k| k.as_str()),
            Some("s3-bucket"),
            "새 종류는 ALL 끝에도 더한다"
        );
        assert_eq!(Kind::parse("apply-set"), Some(Kind::ApplySet));
        assert_eq!(Kind::parse("nope"), None);
    }

    /// 계획 73 §7.2: 모든 종류가 이력에 넣을지 뺄지 정해져 있다(`history_tracked`의 match가 빠짐없음을 컴파일러가 보고, 이
    /// 시험은 설계 표의 수를 고정한다).
    #[test]
    fn every_kind_is_classified_for_history() {
        let tracked: Vec<&str> = Kind::ALL
            .into_iter()
            .filter(|k| k.history_tracked())
            .map(Kind::as_str)
            .collect();
        assert_eq!(tracked.len(), 44, "{tracked:?}");
        for k in [
            "task",
            "session",
            "node",
            "cluster",
            "api-token",
            "two-factor",
            "snapshot",
            "dr-run",
            "recovery-check",
            "alert-silence",
        ] {
            assert!(!tracked.contains(&k), "{k}");
        }
        for k in [
            "vm",
            "user",
            "apply-set",
            "certificate",
            "settings",
            "recovery-plan",
        ] {
            assert!(tracked.contains(&k), "{k}");
        }
    }

    #[test]
    fn validates_names() {
        for ok in ["a", "web-01", "0", &"a".repeat(63)] {
            assert_eq!(validate_name(ok), Ok(()), "{ok}");
        }
        for bad in ["", "-a", "a-", "Web", "a_b", "a.b", "a b", &"a".repeat(64)] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn empty_labels_are_omitted_and_round_trip() {
        let r: Resource<u32, DummyStatus> = Resource::new("a", 1);
        let json = serde_json::to_value(&r).unwrap();
        assert!(json.get("labels").is_none());
        let back: Resource<u32, DummyStatus> = serde_json::from_value(json).unwrap();
        assert_eq!(back, r);
    }
}
