use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::container::ContainerDraft;
use crate::cpu::BaselineSource;
use crate::fence::FenceKind;
use crate::ha_check::HaCheckAction;
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::storage::SourceFormat;
pub use crate::task_failure::TaskFailure;
use crate::template::{CloneOverrides, TemplateDraft};
use crate::vm::Arch;
use crate::vm_import::ImportRun;

/// 오래 걸리는 작업. API가 만들고 `node`의 작업 실행기가 실행해 status를 기록한다.
/// 리소스 이름은 id 문자열이다.
pub type Task = Resource<TaskSpec, TaskStatus>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct TaskSpec {
    pub op: TaskOp,
    /// 대상 리소스(VM 또는 Volume)의 id. 스냅샷·복제·백업 Task는 (원본) VM, 백업 지우기는 백업,
    /// 복원과 VM 가져오기는 새 VM, 가져오기 지우기는 가져오기다.
    pub target: Uuid,
    /// 작업을 실행할 노드
    pub node: Uuid,
}

impl ResourceSpec for TaskSpec {
    const KIND: Kind = Kind::Task;
    type Status = TaskStatus;
}

/// 복제 Task가 임시 스냅샷을 만들기 전에 적는 그 id(계획 157): 끊기면 지운다.
pub const CLONE_SNAPSHOT_LABEL: &str = "orbivisor.io/clone-snapshot";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case", tag = "kind", deny_unknown_fields)]
pub enum TaskOp {
    VmStart,
    VmStop,
    /// ACPI 없이 곧바로 끈다.
    VmForceStop,
    /// ACPI로 끈 뒤 다시 켠다.
    VmReboot,
    VolumeCreate,
    /// `source`(작업 노드의 로컬 파일)를 변환해 볼륨을 채우고, 끝나면 `source`를 지운다.
    VolumeImport {
        #[cfg_attr(feature = "openapi", schema(value_type = String))]
        source: PathBuf,
        source_format: SourceFormat,
    },
    /// 풀 `source_pool`의 가져오기 폴더 파일 `file`(작업 노드가 그 풀 루트의 `import/` 아래로 푼다)로 볼륨을 채운다(계획 97).
    /// 대상이 같은 파일 풀이고 형식을 바꾸지 않으면 파일을 볼륨 자리로 옮기기만 하고(실패하면 되돌림), 아니면 변환한 뒤
    /// 원본을 지운다. 기능 `pool-import-files`가 모든 노드에 있을 때만 만든다.
    VolumeImportPoolFile {
        source_pool: Uuid,
        file: String,
        source_format: SourceFormat,
    },
    /// `url`에서 받아(`sha256`이 있으면 확인) 볼륨을 채운다(계획 57). 받은 파일은 작업 노드의 업로드 디렉터리에
    /// 두었다가 가져오기처럼 변환하고 지운다.
    VolumeDownload {
        url: String,
        /// 받은 파일의 SHA-256(소문자 16진 64자). 없으면 확인하지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        sha256: Option<String>,
        source_format: SourceFormat,
        /// 받은 파일의 SHA-512(소문자 16진 128자, 계획 58). `sha256`·`checksum_url`과 함께 쓰지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        sha512: Option<String>,
        /// 체크섬 파일 URL(계획 58). 받기 전에 이 파일에서 이미지 파일 이름의 해시를 찾아 확인한다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        checksum_url: Option<String>,
        /// 가져오기가 끝나면 이 볼륨으로 만들 템플릿 VM(계획 58)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        template: Option<Box<TemplateDraft>>,
    },
    VolumeDelete,
    /// 연결 복제 볼륨(대상)을 기반과 떼어 독립 볼륨으로 만들고 `base`를 지운다(계획 58). 볼륨을 쓰는 VM은 꺼져 있다.
    VolumeFlatten,
    SnapshotCreate {
        snapshot: Uuid,
    },
    /// 디스크·UEFI 변수·VM 스펙을 스냅샷 것으로 되돌린다.
    SnapshotRevert {
        snapshot: Uuid,
    },
    SnapshotDelete {
        snapshot: Uuid,
        /// 예약 정리가 만든 삭제면 true. 이 삭제의 실패만 `schedule_error`에 남긴다.
        #[serde(default)]
        scheduled: bool,
    },
    /// 스냅샷을 지운 뒤 남은 공유 LVM qcow2 볼륨(대상)의 예약을 풀에 돌려준다(계획 190 — LV만 줄고 디스크 크기는 그대로다). 쓰는
    /// VM은 꺼져 있다. 모든 노드가 `volume-reclaim`을 알 때만 만든다.
    VolumeReclaim {
        /// 스냅샷을 지운 뒤 저절로 만든 것이면 true. 그사이 VM이 켜졌거나 돌려줄 것이 없으면 할 일 없이 끝난다.
        #[serde(default)]
        auto: bool,
    },
    /// 볼륨 크기를 늘린다(줄이지 않는다).
    VolumeResize {
        size_bytes: u64,
    },
    /// 대상 VM을 `name`으로 복제한다. `snapshot`이 없으면 지금 상태(꺼진 VM)에서,
    /// `pool`이 없으면 원본 볼륨의 풀에 디스크를 복사한다.
    VmClone {
        name: String,
        snapshot: Option<Uuid>,
        pool: Option<String>,
        /// 연결 복제(계획 58, 템플릿에서만): 없음 = 되는 디스크는 연결하고 안 되는 디스크는 전체 복사, 참 = 모두
        /// 연결(안 되면 실패), 거짓 = 전체 복사. 없으면 쓰지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        linked: Option<bool>,
        /// 배포 때 바꾸는 값(계획 58). 없으면 쓰지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        overrides: Option<Box<CloneOverrides>>,
        /// 임시 스냅샷을 찍어 거기서 복제하고 지운다(계획 157 — 원본의 전원과 상관없다). 거짓이면 쓰지 않는다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[cfg_attr(feature = "openapi", schema(default))]
        auto_snapshot: bool,
        /// `name` 다음으로 같은 원본에서 차례로 더 복제할 이름(계획 162). 비면 쓰지 않는다.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        more: Vec<String>,
    },
    /// 실행 중인 대상 VM을 `node`로 라이브 마이그레이션한다. 원본 노드(VM의 `spec.node`)에서 돈다.
    /// 노드 로컬 풀의 디스크는 `node`에 새로 만들어 복사한다.
    VmMigrate {
        node: Uuid,
        /// 로컬 디스크를 둘 `node`의 풀. 없으면 디스크마다 같은 이름의 풀이다. 없으면 빼고 쓰므로
        /// 옛 노드도 읽는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        pool: Option<String>,
        /// 디스크마다의 대상 풀(계획 121): 볼륨 id → `node`의 풀. 여기 없는 디스크는 `pool`(없으면 같은 이름)이다. 비면 쓰지
        /// 않아 옛 노드도 읽는다(넣기는 기능 `disk-move` 뒤).
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        pools: std::collections::BTreeMap<Uuid, String>,
    },
    /// 리더의 HA 복구 기록: 노드 `from`이 죽어 대상 VM을 Task의 `node`로 옮겼다. 처음부터 끝난
    /// 상태(Succeeded)로 만들고 실행기는 실행하지 않는다.
    VmHaRecover {
        from: Uuid,
    },
    /// 대상 VM을 백업 `backup`(`pending`으로 먼저 만든 Backup 리소스)에 담는다. VM의 노드에서 돈다.
    VmBackup {
        backup: Uuid,
    },
    /// 대상 백업의 파일과 리소스를 지운다.
    BackupDelete,
    /// 백업 `backup`을 대상 id(미리 정한 새 VM id)의 새 VM `name`으로 되살린다. 디스크는 `pool`에 만든다.
    BackupRestore {
        backup: Uuid,
        name: String,
        pool: String,
        /// 새 VM의 폴더(계획 62). API가 정한다: 요청의 폴더, 없으면 백업한 VM의 폴더(아직 있으면). 없으면 루트이고
        /// 쓰지 않아 옛 노드도 푼다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        folder: Option<Uuid>,
        /// 복원 맵(계획 76 §3.3 — 네트워크·보안 그룹·cloud-init). 없으면 쓰지 않아 옛 노드도 푼다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        remap: Option<crate::backup::RestoreRemap>,
    },
    /// 복제 `replica`(계획 196)의 시점 `point`로 대상 id(미리 정한 새 VM id)의 새 VM `name`을 만든다. 복제를 맡은 노드에서 돈다.
    /// `test`면 디스크를 복사하고 복제는 이어 간다. 아니면 복제를 멈추고 그 디스크를 그대로 쓴다. 넣기는 기능 `dr-replication` 뒤.
    ReplicaRecover {
        replica: Uuid,
        point: Uuid,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        folder: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        remap: Option<crate::backup::RestoreRemap>,
        test: bool,
    },
    /// 대상 백업(`ready`)을 원격 `remote`의 백업 풀 `pool`에 사본으로 보낸다. 백업 풀을 읽을 수 있는
    /// 노드에서 돈다.
    BackupReplicate {
        remote: String,
        pool: String,
    },
    /// 가져오기 `import`를 `run`의 값으로 대상 id(미리 정한 새 VM id)의 새 VM으로 만든다. 가져오기의
    /// 노드(원본이 있는 노드)에서 돈다.
    VmImport {
        import: Uuid,
        run: ImportRun,
    },
    /// 대상 가져오기의 원본 디렉터리와 리소스를 지운다.
    VmImportDelete,
    /// 대상 노드(Task의 `node`와 같다)의 APT 업데이트를 확인해 Node `status.updates`에 쓴다.
    NodeUpdateCheck,
    /// 대상 노드(Task의 `node`와 같다)의 패키지를 `apt-get dist-upgrade`로 올린다. orbivisord 밖의 일시
    /// systemd 유닛에서 돌므로 orbivisord가 다시 시작해도 이어서 지켜본다.
    NodeUpgrade,
    /// 올린 업데이트 묶음(계획 152)에서 이 노드에 맞는 패키지를 가져와 서명·해시와 설치 시험을 본다. 결과는 묶음 `status.nodes`.
    NodeUpdatePrepare {
        bundle: Uuid,
    },
    /// 준비한 묶음의 패키지를 이 노드에 깐다(계획 152). `NodeUpgrade`처럼 일시 유닛에서 돌고 이어 본다.
    NodePackageInstall {
        bundle: Uuid,
        /// 앞 판이 잃는 칸을 알고도 내려 깐다(계획 179). 모든 노드가 `upgrade-rollback`을 알 때만 적는다.
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        accept_loss: bool,
        /// 롤백이 만든 것이다. 없으면 이 노드의 지금 판보다 낮은 묶음을 깔지 않는다.
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        rollback: bool,
    },
    /// 준비한 묶음의 판이 이 노드의 지금 상태를 읽을 수 있는지 그 판의 `check-state`로 본다(계획 179). 결과는 묶음
    /// `status.nodes[].rollback`. 모든 노드가 `upgrade-rollback`을 알 때만 만든다.
    NodeRollbackCheck {
        bundle: Uuid,
    },
    /// 대상 노드(Task의 `node`와 같다)의 OS 보안 공지를 확인해 Node `status.os_patches`에 쓴다(계획 199). 모든 노드가
    /// `os-patching`을 알 때만 만든다.
    NodeOsPatchCheck,
    /// 대상 노드의 OS 패키지를 패치한다(계획 199, 클러스터 업그레이드의 패키지 단계 `os`). `NodeUpgrade`처럼 일시 유닛에서
    /// 돌고 이어 본다. 모든 노드가 `os-patching`을 알 때만 만든다.
    NodeOsPatch {
        scope: crate::os_patch::OsPatchScope,
    },
    /// 대상 노드(Task의 `node`와 같다)의 orbivisord를 다시 켠다 — `reboot`이면 호스트를 재부팅한다(계획 118 클러스터 업그레이드).
    /// Task를 `succeeded`로 쓰고 Raft에 닿은 것을 본 뒤 `systemd-run`으로 잠시 뒤에 한다. 다시 켜진 것은 노드 상태
    /// `started_at`으로 안다. 모든 노드가 `cluster-upgrade`를 알 때만 만든다.
    NodeRestart {
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        reboot: bool,
    },
    /// 대상 노드(Task의 `node`와 같다)가 공유 볼륨 그룹을 쓰도록 잠금 데몬(lvmlockd·sanlock)을 준비한다(계획 181). `host_id`는
    /// 그 노드의 sanlock 번호로, 이미 정한 노드에서는 바꾸지 않는다. orbivisord를 한 번 다시 시작한다. 모든 노드가
    /// `san-connect`를 알 때만 만든다.
    SanPrepare {
        host_id: u16,
    },
    /// 이 노드에서 LUN `wwid`에 공유 볼륨 그룹 `vg`를 만든다(계획 181). 비어 있지 않은 LUN은 거절하고 지우지 않는다. 대상은 이
    /// 노드다. 모든 노드가 `san-connect`를 알 때만 만든다.
    SanVolumeGroupCreate {
        wwid: String,
        vg: String,
    },
    /// 배열에서 키운 LUN만큼 공유 LVM 풀(대상)의 볼륨 그룹을 늘린다(계획 189). LUN을 보는 온라인 노드가 모두 새 크기를 본 뒤에만
    /// 한다. 모든 노드가 `fc-san`을 알 때만 만든다.
    SanVolumeGroupGrow,
    /// 빈 LUN `wwid`를 공유 LVM 풀(대상)의 볼륨 그룹에 더한다(계획 189). 풀을 쓰는 온라인 노드 모두에 보여야 한다. 비어 있지
    /// 않은 LUN은 거절하고 지우지 않는다. 모든 노드가 `fc-san`을 알 때만 만든다.
    SanVolumeGroupExtend {
        wwid: String,
    },
    /// 대상 노드(Task의 `node`와 같다)의 QEMU에 CPU 모델·플래그를 다시 묻는다(계획 63, 관리자 다시 읽기). 카탈로그를
    /// 올리고 Node `status.cpu`를 쓴다. 모든 노드가 `cpu-models`를 알릴 때만 만든다.
    NodeCpuProbe,
    /// 대상 노드(Task의 `node`와 같다)를 비운다: 실행 중인 VM을 하나씩 다른 노드로 라이브 마이그레이션한다.
    /// 노드는 API가 먼저 유지보수로 바꾼다.
    NodeDrain,
    /// 리더의 전원 끄기 펜싱 기록: 대상 노드(Task의 `node`와 같다)를 `reason` 때문에 껐다(`succeeded`, 끈 방법
    /// `method`) 또는 끄지 못했다(`failed`, 방법마다의 이유는 status `error`). 끝난 상태로 만들고 실행기는
    /// 실행하지 않는다.
    NodePowerOff {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        method: Option<FenceKind>,
        reason: String,
    },
    /// 리더의 리스 끊김 기록(계획 117 §b): 대상 노드(Task의 `node`와 같다)의 리스가 `secs`초 끊겼다가 돌아왔다(그 노드
    /// `fence_after`의 절반 넘게 끊긴 것만). 끝난(`succeeded`) 상태로 만들고 실행기는 실행하지 않는다. 모든 노드가 `ha-flap`을
    /// 알 때만 만든다.
    NodeLeaseLost {
        secs: u64,
    },
    /// 대기 들어가기(계획 93 §11.1): 대상 노드(Task의 `node`와 같다)가 비었고·유지보수이며 자기 `NodePower` 단계가
    /// `powering_off`인지 스스로 확인하고, WoL 깨우기가 있으면 그 포트에 WoL을 켠 뒤, 이 Task를 `succeeded`로 쓰고 Raft에
    /// 닿은 것을 본 다음 OS를 정상 종료한다. 모든 노드가 `dpm`을 알 때만 만든다.
    NodeStandby,
    /// 깨우기 시도 하나(계획 93 §11.2·§11.3). 대상(`target`)은 깨울 노드다. WoL(`wol`이 있음)은 같은 서브넷의 켜진 노드
    /// (Task의 `node`)가 매직 패킷을 보내는 실행 Task이고, BMC·명령은 리더가 한 뒤 끝난 상태로 만드는 기록 Task다
    /// (`NodePowerOff`와 같은 꼴). 모든 노드가 `dpm`을 알 때만 만든다.
    NodeWake {
        method: crate::dpm::WakeKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        wol: Option<crate::dpm::WolSend>,
    },
    /// 리더의 HA 검사 기록: 대상 노드(Task의 `node`와 같다)에서 검사 `check`가 실패해 `action`대로 대응했다
    /// (`succeeded`) 또는 대응하지 못했다(`failed`). `vms`는 대응한 VM의 이름이다. 끝난 상태로 만들고 실행기는
    /// 실행하지 않는다.
    HaCheck {
        check: String,
        action: HaCheckAction,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        vms: Vec<String>,
        detail: String,
    },
    /// 리더의 HA 검사 관찰 기록(계획 82 §8.4): 관찰 모드(`observe`)의 다중 조건 검사 `check`가 대상 노드(Task의 `node`와
    /// 같다)에서 grace 넘게 참이라 대응했을 일(`would` — 대응 이름이나 `warn`)을 적는다. 아무것도 하지 않았다. `branches`는
    /// 참이 된 가지(`link(bond0) and pool(nas)`), `leaves`는 잎마다 값(`link(bond0): failing`), `detail`은 했을 일의 설명이다.
    /// 끝난 상태로 만들고 실행기는 실행하지 않는다. 모든 노드가 `rule-builder`를 알 때만 쓴다.
    HaCheckObserve {
        check: String,
        would: HaCheckAction,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        branches: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        leaves: Vec<String>,
        detail: String,
    },
    /// 노드의 본딩 알림 기록: 대상 노드(Task의 `node`와 같다)의 본딩 `bond`가 `degraded`나 `down`이 되었다.
    /// `ports`는 `up`이 아닌 포트(`"eno2: down"`)다. 끝난 상태로 만들고 실행기는 실행하지 않는다.
    BondDegraded {
        bond: String,
        ports: Vec<String>,
    },
    /// 실행 중인 대상 VM의 하드웨어(vCPU·메모리·디스크·NIC)를 지금 스펙에 맞춘다(핫플러그). 실행 중에 할 수
    /// 없는 것은 VM `status.hardware.pending`에 남긴다. VM의 노드에서 돈다.
    VmHotplug,
    /// 실행 중인 대상 VM의 로컬 디스크를 복제 대상 노드 `node`로 복제한다(한 회차). VM의 노드에서 돈다.
    VmReplicate {
        node: Uuid,
    },
    /// 이 노드에 Ceph를 설치하고 첫 mon·mgr을 세운다(부트스트랩). 대상은 `Ceph` 리소스다.
    CephInit,
    /// 이 노드에 Ceph mon을 더한다. 대상은 `Ceph` 리소스다.
    CephMonAdd,
    /// 이 노드에 Ceph mgr을 더한다. 대상은 `Ceph` 리소스다.
    CephMgrAdd,
    /// 이 노드의 디스크 `device`에 OSD를 만든다. `wipe`면 디스크를 먼저 지운다. 대상은 `Ceph` 리소스다.
    CephOsdAdd {
        device: String,
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        wipe: bool,
    },
    /// Ceph 풀 `pool`을 복제 수 `size`로 만들어 Orbivisor RBD 풀 `name`으로 등록한다. mon 노드에서 돈다.
    /// 대상은 `Ceph` 리소스다. `policy`(계획 130-4, 기능 `ceph-pool-policy`)는 이레이저 코딩·장치 종류·장애 영역이다.
    CephPoolCreate {
        name: String,
        pool: String,
        size: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        policy: Option<crate::ceph::CephPoolPolicy>,
    },
    /// 이 노드에 Ceph 클라이언트 꾸러미를 설치한다. 대상은 `Ceph` 리소스다.
    CephClientInstall,
    /// 이 노드의 OSD `id`를 뺀다(계획 130-2): out → 데이터가 옮겨질 때까지(`safe-to-destroy`) → 유닛 멈춤 → purge →
    /// `zap`이면 디스크를 지운다. 대상은 `Ceph` 리소스다. 기능 `ceph-lifecycle`.
    CephOsdRemove {
        id: u32,
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        zap: bool,
    },
    /// 이 노드의 OSD `id`의 디스크를 바꾼다(계획 130-2): 빼기(destroy — id·CRUSH 자리 유지)와 옛 디스크 지우기 뒤 `device`에
    /// 같은 id로 다시 만든다. `wipe`면 새 디스크를 먼저 지운다. 대상은 `Ceph` 리소스다.
    CephOsdReplace {
        id: u32,
        device: String,
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        wipe: bool,
    },
    /// 이 노드의 Ceph mon을 뺀다(계획 130-2). 대상은 `Ceph` 리소스다.
    CephMonRemove,
    /// 이 노드의 Ceph mgr을 뺀다(계획 130-2). 대상은 `Ceph` 리소스다.
    CephMgrRemove,
    /// Ceph 데몬 차례 재시작(계획 130-3, mon 노드에서 돈다): mon 노드마다(정족수가 다 설 때까지) → mgr 노드마다 → OSD 노드마다
    /// (`noout`, PG가 모두 active+clean이 될 때까지) 차례로 다시 켠다. 다른 노드의 일은 그 노드의 `ceph-node-restart` Task가
    /// 한다. `upgrade`면 노드마다 처음 다시 켜기 전에 Ceph 꾸러미를 올린다. 대상은 `Ceph` 리소스다.
    CephRollingRestart {
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        upgrade: bool,
    },
    /// 이 노드의 Ceph 데몬 `daemons`를 다시 켠다(차례 재시작의 한 걸음, 계획 130-3). `upgrade`면 먼저 꾸러미를 올린다.
    CephNodeRestart {
        daemons: Vec<crate::ceph::CephDaemon>,
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        upgrade: bool,
    },
    /// Ceph 풀 `pool`의 정책을 바꾼다(계획 131-1, mon 노드에서 돈다): 자리(CRUSH 규칙)·size·min_size. 대상은 `Ceph` 리소스다.
    /// 기능 `ceph-pool-change`.
    CephPoolChange {
        pool: String,
        change: crate::ceph::CephPoolChange,
    },
    /// CRUSH 호스트들을 노드 레이블이 원하는 자리로 옮긴다(계획 131-2, mon 노드에서 돈다): 버킷 만들기·옮기기. 대상은 `Ceph`
    /// 리소스다. 기능 `ceph-crush-topology`.
    CephCrushSync {
        moves: Vec<crate::ceph::CephCrushMove>,
    },
    /// Ceph 클라이언트 키를 세대 `generation`(`client.orbivisor-N`)으로 바꾼다(계획 131-3, mon 노드에서 돈다): 새 키를 Raft에 적고
    /// Ceph에 넣은 뒤 온라인 노드가 모두 키링에 쓰면 지금 키로 하고 관리 RBD 풀의 사용자를 바꾼다. 대상은 `Ceph` 리소스다. 기능
    /// `ceph-key-rotation`.
    CephKeyRotate {
        generation: u32,
    },
    /// 바꾼 뒤 남은 옛 클라이언트 키를 지운다(계획 131-3): 옛 이름으로 붙은 mon 세션이 있으면 실패(`force`면 보지 않음).
    CephKeyRevoke {
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        force: bool,
    },
    /// 이 노드에 Ceph MDS(파일 시스템의 메타데이터 서버)를 더한다(계획 194). 대상은 `Ceph` 리소스다. 기능 `ceph-fs`.
    CephMdsAdd,
    /// 이 노드의 Ceph MDS를 뺀다(계획 194). 대상은 `Ceph` 리소스다.
    CephMdsRemove,
    /// CephFS 파일 시스템 `name`과 그 풀(`{name}-meta`, `{name}-data`)을 복제 수 `size`로 만들어 스토리지 풀 `name`으로
    /// 등록한다(계획 194, mon 노드에서 돈다). 먼저 노드 `mds`에 MDS를 더한다(노드마다 `ceph-mds-add`). `policy`는 복제
    /// 정책만(이레이저 코딩 없음). 대상은 `Ceph` 리소스다.
    CephFsCreate {
        name: String,
        size: u8,
        #[serde(
            default,
            skip_serializing_if = "crate::ceph::CephPoolPolicy::is_default"
        )]
        #[cfg_attr(feature = "openapi", schema(default))]
        policy: crate::ceph::CephPoolPolicy,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        mds: Vec<Uuid>,
    },
    /// 이 노드에 S3 게이트웨이(RGW)를 더한다(계획 195). 대상은 `Ceph` 리소스다. 기능 `ceph-s3`.
    CephRgwAdd,
    /// 이 노드의 S3 게이트웨이를 뺀다(계획 195). 대상은 `Ceph` 리소스다.
    CephRgwRemove,
    /// S3를 켠다(계획 195, mon 노드에서 돈다): 설정 `s3`를 적고 RBD 키를 좁힌 뒤 풀과 zone을 만들고 노드 `nodes`에 게이트웨이를
    /// 더한다(노드마다 `ceph-rgw-add`). `size`와 `policy`는 객체를 두는 풀의 것이다. 대상은 `Ceph` 리소스다.
    CephS3Enable {
        s3: crate::s3::CephS3,
        size: u8,
        #[serde(
            default,
            skip_serializing_if = "crate::ceph::CephPoolPolicy::is_default"
        )]
        #[cfg_attr(feature = "openapi", schema(default))]
        policy: crate::ceph::CephPoolPolicy,
        nodes: Vec<Uuid>,
    },
    /// S3의 설정을 바꾼다(계획 195, mon 노드에서 돈다). 대상은 `Ceph` 리소스다.
    CephS3Set {
        s3: crate::s3::CephS3,
    },
    /// S3를 끈다(계획 195, mon 노드에서 돈다): 게이트웨이를 모두 빼고 zone과 풀을 지운다. 버킷이 있으면 실패한다. 대상은 `Ceph`
    /// 리소스다.
    CephS3Disable,
    /// 공유 폴더를 만든다(계획 194 2부, 기능 `shared-folders`). 대상은 `SharedFolder`다. Orbivisor가 만든 CephFS면 mon 노드에서, 그 밖에는
    /// 풀을 마운트한 노드에서 돈다. 도중에 끊겼으면 다시 해서 잇는다.
    ShareCreate,
    /// 공유 폴더의 크기 제한을 스펙대로 맞춘다. 대상은 `SharedFolder`다.
    ShareUpdate,
    /// 공유 폴더와 그 안의 파일·스냅샷을 지운다. 대상은 `SharedFolder`다(만들 때 상태에 `deleting`을 적었다).
    ShareDelete,
    /// 공유 폴더의 스냅샷 `name`을 만든다. `scheduled`면 일정이 만든 것이고, 만든 뒤 `keep`을 넘은 일정 스냅샷을 지운다.
    ShareSnapshotCreate {
        name: String,
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        scheduled: bool,
    },
    /// 공유 폴더의 스냅샷 `name`을 지운다.
    ShareSnapshotDelete {
        name: String,
    },
    /// S3 버킷을 만들고 설정을 맞춘다(계획 195 2부, 기능 `s3-buckets`). 대상은 `S3Bucket`이고 답하는 게이트웨이 노드에서 돈다. 도중에 끊겼으면
    /// 다시 해서 잇는다.
    BucketCreate,
    /// 버킷의 설정과 접근 키를 스펙대로 맞춘다. 대상은 `S3Bucket`이다.
    BucketApply,
    /// 버킷과 그 키의 게이트웨이 사용자를 지운다. 대상은 `S3Bucket`이다(만들 때 상태에 `deleting`을 적었다). `purge`가 아니거나 객체 잠금이 켜진
    /// 버킷이면 비어 있을 때만 지운다.
    BucketDelete {
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        purge: bool,
    },
    /// 템플릿(대상 VM)을 보통 VM으로 되돌린다(계획 58): 디스크마다 기반 스냅샷을 풀고 마지막에 `template: false`를
    /// 쓴다. VM의 노드에서 돈다.
    VmUntemplate,
    /// 꺼진 대상 VM의 디스크에 도구 ISO의 Orbivisor 게스트 에이전트를 넣고 템플릿으로 바꾼다(계획 96-8 — cloud-init 없는
    /// Linux). VM의 노드에서 도우미 VM으로 쓴다. 이어 가지 않는다(다시 하면 된다). 기능 `guest-tools-inject`가 모든 노드에 있을
    /// 때만 만든다.
    VmTemplateTools,
    /// 꺼진 대상 VM의 펌웨어 상태를 초기화한다(계획 59): `uefi_vars`면 UEFI 변수, `tpm`이면 TPM 상태를 지우고
    /// `firmware_epoch`를 올린다. VM의 `firmware_node`(없거나 오프라인이면 요청 노드)에서 돈다.
    VmFirmwareReset {
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        uefi_vars: bool,
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        tpm: bool,
        /// 있으면 Task가 VM 스펙의 `secure_boot`도 이 값으로 바꾼다(UEFI 변수 초기화와 함께, 리뷰 1 M1). 스펙과 초기화를
        /// 한 Task가 쓰므로 API가 실패해도 둘 중 하나만 적용되지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secure_boot: Option<bool>,
    },
    /// 리더의 클러스터 CPU 기준 기록(계획 63): 아키텍처 `arch`의 기준 CPU가 `previous`에서 `current`로 바뀌었다
    /// (`Skylake-Server-v5 +pcid` 모양, 없으면 기준 없음 — `cluster` VM은 `host`처럼 켠다). `limited_by`는 기준을 낮춘
    /// 노드의 이름, `running_vms`는 바뀌기 전 기준으로 도는 `cluster` 모델 VM 수다(다음 전원 껐다 켜기에 새 기준이 된다).
    /// 대상은 클러스터 리소스, 노드는 리더다. 끝난 상태로 만들고 실행기는 실행하지 않는다. 모든 노드가 `cpu-models`를
    /// 알릴 때만 만든다.
    CpuBaseline {
        arch: Arch,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        mode: Option<BaselineSource>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        previous: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        current: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        limited_by: Vec<String>,
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        running_vms: u32,
    },
    /// 이 노드에 OVN을 설치하고 첫 중앙(NB·SB ovsdb 클러스터, northd)을 세운 뒤 chassis로 구성한다(계획 65). `address`는
    /// NB·SB가 들을 주소(없으면 노드 주소의 IP)다. 대상은 `Sdn` 리소스다.
    SdnInit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(
            feature = "openapi",
            schema(value_type = String, format = "ip", nullable = false, default)
        )]
        address: Option<std::net::IpAddr>,
    },
    /// 이 노드를 OVN 중앙으로 더한다(NB·SB Raft에 붙고 chassis로 구성). 대상은 `Sdn` 리소스다.
    SdnCentralAdd,
    /// 이 노드를 OVN 중앙에서 뺀다(Raft에서 나가고 단위를 멈춤, DB 파일은 이름만 바꿈). 대상은 `Sdn` 리소스다.
    SdnCentralRemove,
    /// 꺼졌거나 클러스터에서 지운 노드 `node`(Raft 주소 `address`)를 이 노드(살아 있는 중앙)가 NB·SB Raft 클러스터에서
    /// 내쫓고(`cluster/kick`) 중앙 목록에서 뺀다(리뷰 2 N-1·N-2). 대상은 `Sdn` 리소스다.
    SdnCentralKick {
        node: Uuid,
        #[cfg_attr(feature = "openapi", schema(value_type = String, format = "ip"))]
        address: std::net::IpAddr,
    },
    /// 하나뿐인 중앙이 죽었을 때 이 노드에 새 NB·SB 클러스터를 세워 그 자리를 바꾼다(계획 186). 대상은 `Sdn` 리소스다.
    SdnCentralRebuild,
    /// 대상 노드에 OVS·ovn-controller를 설치하고 chassis로 구성한다. 대상은 그 노드다(노드마다 함께 돈다).
    SdnChassisInstall,
    /// OVN 접근 잠금(계획 67 §10.4)을 켜거나 끈다: `SdnSpec.lockdown`을 `enabled`로 쓰고, 중앙마다의 SDN 에이전트가
    /// 하나씩(정족수를 지키며) SB 설정을 바꾸고 모든 노드가 주소 허용 목록을 맞출 때까지 기다린다. 대상은 `Sdn`
    /// 리소스이고, 실행 노드는 요청을 받은 노드다(OVN을 부르지 않는다).
    SdnLockdown {
        enabled: bool,
    },
    /// 단순 → SDN 옮기기(계획 67 §9)의 한 걸음: `start`(VM을 하나씩 옮김 — 멈춘 옮기기를 이어서 함), `rollback`(옮긴 VM을
    /// 원본으로 — `vms`가 비면 모두), `finish`(다리를 걷고 `router`가 있으면 대상 네트워크를 그 라우터에 붙임). 대상은
    /// `NetworkMigration` 리소스이고 실행 노드는 요청을 받은 노드다. VM마다 상태를 리소스에 적어 opld가 다시 떠도 이어서 한다.
    NetworkMigrate {
        step: crate::network_migration::MigrationStep,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        vms: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        router: Option<String>,
    },
    /// 백업 저장소(대상)를 만든다(계획 68): `store.json`·`owner.json`(쓰기 저장소)을 쓰거나, 붙이는 저장소면 읽어 키·주인을
    /// 확인하고 `phase: ready`를 쓴다. 저장소를 쓸 수 있는 노드에서 돈다.
    BackupStoreInit,
    /// 대상 저장소의 가비지 수집(계획 68 §10.2: 표시·기다림·쓸기 잠금·쓸기). 같은 저장소의 GC·검증은 차례로 돈다.
    BackupStoreGc,
    /// 대상 저장소의 검증(계획 68 §10.5). `backups`가 비면 일정대로(`verify::due`) 고른다.
    BackupStoreVerify {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        backups: Vec<Uuid>,
    },
    /// 대상 저장소(읽기 전용으로 붙인 저장소)의 매니페스트마다 `ready` Backup 리소스를 만든다(계획 68 §12.6).
    BackupStoreScan,
    /// 대상 S3 저장소(버전 관리 버킷)를 `before`(유닉스 초) 시점으로 되돌린다(계획 78 §4.2 — 키마다
    /// [`crate::store_recover::plan`]). `dry_run`이면 바꾸지 않고 셈만 Task 결과에 둔다(거짓이면 뺀다).
    BackupStoreRecover {
        before: u64,
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        dry_run: bool,
    },
    /// 대상 백업(옛 풀 백업, 체인 포함)을 저장소 `store`로 옮긴다(계획 68 §12.2). 원본은 남는다.
    BackupConvert {
        store: String,
    },
    /// 대상 저장소 백업을 같은 클러스터의 다른 저장소 `store`로 복사한다(계획 68 §12.5 — 없는 청크만).
    BackupCopy {
        store: String,
    },
    /// 백업 `backup`을 대상 id(미리 정한 새 VM id)의 새 VM `name`으로 라이브 복원한다(계획 68 §11): 디스크를 다 받기 전에
    /// VM을 켜고 뒤에서 `pool`의 대상 볼륨으로 옮긴 뒤 갈아탄다. opld가 다시 떠도 이어 가는 Task다.
    BackupLiveRestore {
        backup: Uuid,
        name: String,
        pool: String,
        /// 새 VM의 폴더(지금 복원과 같다). 없으면 쓰지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        folder: Option<Uuid>,
        /// 복원 맵(지금 복원과 같다). 없으면 쓰지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        remap: Option<crate::backup::RestoreRemap>,
    },
    /// 파일 복원 세션(계획 69 §10): 백업 `backup`을 일회용 도우미 VM에 읽기 전용으로 붙여 열고, 유휴·최대 시간·닫기
    /// 요청까지 기다린 뒤 치운다. 대상은 세션 id(새 UUID — 같은 백업의 세션 둘이 줄 서지 않게). 이어 가지 않는다.
    FileRestoreSession {
        backup: Uuid,
    },
    /// 세션 `session`(백업 `backup`)의 볼륨 `volume`에서 `paths`를 게스트 에이전트로 대상 VM의 `target_dir`에 되돌려
    /// 쓴다(계획 69 §12). 대상은 VM이고 세션 노드에서 돈다.
    FileRestoreToGuest {
        session: Uuid,
        backup: Uuid,
        volume: String,
        paths: Vec<crate::file_restore::EntryPath>,
        target_dir: String,
        conflict: crate::file_restore::GuestConflict,
    },
    /// VMware 이전 항목(대상 — `vmware-vm` id)의 동기화 회차 하나(계획 72 §9.2): `full`이면 전체 복사(첫 회차·CBT가
    /// 초기화된 디스크), 아니면 CBT 델타. 대상 노드에서 돌고 항목의 체크포인트로 이어 간다. 같은 항목의 Task는 그 항목의
    /// 줄에 선다.
    VmwareSync {
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        full: bool,
    },
    /// 항목의 전환(계획 72 §10.1): 원본 끄기·마지막 델타·VM 만들기·켜기. 걸음은 항목 상태에 먼저 적고 이어 간다.
    VmwareCutover,
    /// `Done` 항목을 원본으로 되돌린다(계획 72 §10.3 — 대상 VM 끄기, 원본 설정 되돌림, 원본 켜기).
    VmwareRevert,
    /// 항목의 정리(계획 72 §10.3): 우리 스냅샷을 지우고 우리가 켠 CBT를 끈다. `delete_target`이면(취소) 대상 볼륨도 지운다.
    VmwareCleanup {
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        delete_target: bool,
    },
    /// 대상 VM을 내보내기 `export`(`vm-export` id)의 OVF 패키지로 쓴다(계획 72 §12.1). VM의 줄에 선다.
    VmExport {
        export: Uuid,
    },
    /// 대상 내보내기(`vm-export`)의 디렉터리를 지운다(계획 72 §12.1).
    VmExportDelete,
    /// 저장한 계획 `plan`을 실행한다(계획 73 §8.3 — 받은 노드에서, 이어 가지 않음: 끊기면 실패로 끝나고 다시 적용하면
    /// 남은 것만 한다). `set`은 적용 묶음(`apply-set` id)이고, 대상도 묶음(없으면 계획 id)이다.
    Apply {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false))]
        set: Option<Uuid>,
        plan: Uuid,
    },
    /// 인증서 `certificate`의 ACME 주문 하나(계획 73 §11.2). 노드마다 인증서면 `node`의 것을 그 노드에서, 공유면 리더가
    /// 고른 노드에서 받는다. 대상은 인증서이고 그 줄에 선다(인증서 하나에 주문 하나).
    AcmeOrder {
        certificate: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false))]
        node: Option<Uuid>,
    },
    /// 대상 볼륨 스냅샷(`volume-snapshot` id)을 찍는다(계획 88 §7.3): 볼륨에 태그 `vs-<id>`. 실행 중인 VM의 qcow2 디스크는
    /// QMP로, 그 밖은 저장소로. 볼륨의 줄(쓰는 VM이 있으면 그 VM의 줄)에 선다.
    VolumeSnapshot,
    /// 대상 볼륨 스냅샷의 태그와 리소스를 지운다(계획 88 §7.3).
    VolumeSnapshotDelete,
    /// 대상(새 볼륨)을 같은 풀의 볼륨 `source`에서 전체 복사로 채운다(계획 88 §7.3). `snapshot`이 있으면 그 볼륨
    /// 스냅샷 때의 내용, 없으면 지금 내용(실행 중인 VM이 쓰면 잠깐 찍은 스냅샷에서 읽는다).
    VolumeCopy {
        source: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false))]
        snapshot: Option<Uuid>,
    },
    /// 대상 흐름 제안(`flow-suggestion` id)을 셈한다(계획 89 §8.1): 범위 VM의 기간 흐름을 모아 묶음·규칙·고치기를 status에
    /// 쓴다. 요청을 받은 API 노드에서 돈다(그 노드의 흐름 출처를 쓴다). 제안의 줄에 선다.
    FlowSuggest,
    /// 대상 흐름 제안을 적용한다(계획 89 §9.2): 지문 확인 → 새 그룹(규칙 없이 만들고 규칙 넣기) → 고른 고치기 → 그룹 없던 NIC에
    /// 새 그룹(VM마다 If-Match) → 적용한 VM에 막힘만 지켜보기 관측. 중간에 실패하면 한 것을 거꾸로 되돌린다. 요청을 받은 API
    /// 노드에서 요청한 주체로 돈다(그 노드가 다시 시작하면 실패). 제안의 줄에 선다.
    FlowSuggestionApply,
    /// 실행 중인 대상 VM을 다른 클러스터(`Remote` `remote`)로 라이브로 옮긴다(계획 90 설계 §8, 90-7). 원본 노드에서 돈다.
    /// 기능 `fleet-migrate`가 모든 노드에 있을 때만 만든다.
    VmFleetMigrate {
        remote: Uuid,
        request: crate::fleet_move::FleetMigrateRequest,
    },
    /// 꺼진 대상 VM을 다른 클러스터로 옮긴다(계획 90 설계 §9, 90-8). 원본 노드에서 돈다.
    VmFleetMove {
        remote: Uuid,
        request: crate::fleet_move::FleetMigrateRequest,
    },
    /// 대상 VM을 끄고 노드 `node`에서 다시 켠다(계획 94-5 — 꺼서 옮기기, GPU VM처럼 라이브로 옮길 수 없는 VM). 공유
    /// 디스크만 옮긴다(노드만 바꿈). 켜지 못하면 원래 노드에서 다시 켠다. 기능 `gpu`가 모든 노드에 있을 때만 만든다.
    VmMoveCold {
        node: Uuid,
    },
    /// 꺼진 평문 대상 VM을 암호화 VM으로 바꾼다(계획 103 §7): 디스크마다 같은 풀에 공급자 `provider`의 새 DEK로 암호화 볼륨을
    /// 만들어 내용을 옮기고(`qemu-img convert -n`) 바꿔 끼운 뒤 옛 볼륨을 지우고, VM에 vTPM DEK를 둔다. 디스크의 노드에서 돈다.
    VmEncrypt {
        provider: String,
    },
    /// 꺼진 암호화 대상 VM을 평문으로 바꾼다(계획 103 §7 — [`TaskOp::VmEncrypt`]의 거꾸로).
    VmDecrypt,
    /// 대상 볼륨을 풀 `pool`로 옮긴다(계획 121): 켜진 VM이 쓰면 그 노드에서 멈추지 않고(`blockdev-mirror` → 갈아타기), 아니면
    /// 복사해서(`qemu-img convert`). 볼륨 id·이름은 그대로이고 기록의 풀·형식을 고친 뒤 원본을 지운다. 기능 `disk-move`가 모든
    /// 노드에 있을 때만 만든다.
    VolumeMove {
        pool: String,
    },
    /// 공개 백업 API 세션(계획 113 §6): 읽기는 대상 VM의 디스크를 한 시점으로 얼려(실행 중이면 fleecing, 꺼졌으면
    /// 읽기 전용 qemu-nbd) 데이터 평면에 내놓고, 쓰기는 대상 볼륨을 쓰기로 연다. 끝내기·닫기 요청·리스 만료까지 기다린 뒤
    /// 닫는다. 세션 id는 Task id다. 이어 가지 않는다. 기능 `backup-api`가 모든 노드에 있을 때만 만든다.
    BackupApiSession {
        mode: crate::backup_api::SessionMode,
        /// 읽기 증분의 체크포인트(앞 세션 id)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        since: Option<Uuid>,
        /// 게스트 얼리기(읽기)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[cfg_attr(feature = "openapi", schema(default))]
        quiesce: bool,
        lease_s: u32,
        /// 데이터 평면 티켓의 SHA-256(16진)
        ticket_sha256: String,
        /// 백업 사슬(계획 196, 읽기). 옛 노드는 이 칸을 풀지 못하므로 기능 `dr-replication`이 모든 노드에 있을 때만 적는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        chain: Option<String>,
        /// 펌웨어 상태도 읽는다(계획 196, 읽기). `chain`과 같은 기능 뒤에서만 적는다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[cfg_attr(feature = "openapi", schema(default))]
        firmware: bool,
    },
    /// 여러 VM 한꺼번에 만들기(계획 124): 받은 노드 메모리의 묶음 계획 `batch`(대상과 같은 id)대로 대마다 새 볼륨 → VM을
    /// 만든 사용자로 만든다. 실패한 대는 그 볼륨을 지우고 다음 대로 간다. `names`는 만들 VM 이름(보이기용). 이어 가지 않는다.
    /// 기능 `vm-batch`가 모든 노드에 있을 때만 만든다.
    VmBatchCreate {
        batch: Uuid,
        names: Vec<String>,
    },
    /// 켜진 대상 VM의 Orbivisor 게스트 에이전트를 VM이 도는 노드의 도구 ISO 판으로 바꾼다(계획 140 — 다시 켜지 않음). 요청
    /// 노드에서 돌고 VM의 노드에 노드 사이 `GuestAgentOp::UpdateAgent`를 보낸다. 이어 가지 않는다. 기능 `guest-agent-update`가
    /// 모든 노드에 있을 때만 만든다.
    VmGuestAgentUpdate,
    /// 대상 VM의 게스트 OS에 설치하지 않은 보안 패치가 있는지 확인한다(계획 199). `source`면 그 패치 파일을 읽기 전용 디스크로 잠깐
    /// 붙인다. VM이 도는 노드에서 돈다. 이어 가지 않는다. 기능 `os-patching`이 모든 노드에 있을 때만 만든다.
    VmOsPatchCheck {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<Uuid>,
    },
    /// 대상 VM의 게스트 OS에 패치를 설치한다: 스냅샷 → 패치 → 다시 확인 → (고르면) 재부팅. 실패하면 스냅샷을 남긴다. VM이 도는 노드에서
    /// 돌고 이어 가지 않는다.
    VmOsPatch {
        install: crate::guest_patch::GuestPatchInstall,
    },
    /// 여러 VM을 `parallel`대씩 차례로 [`Self::VmOsPatch`]한다. 하나가 실패하면 남은 VM은 시작하지 않는다. 받은 노드에서 돌고 이어 가지
    /// 않는다.
    VmOsPatchMany {
        vms: Vec<Uuid>,
        parallel: u8,
        install: crate::guest_patch::GuestPatchInstall,
    },
    /// 대상 VM의 무중단 이중화(계획 177)를 시작한다: 보조 노드에 디스크를 만들고 보조를 띄워 디스크와 메모리를 옮긴 뒤 보호됨으로 적는다. VM이
    /// 도는 노드에서 돈다. 이어 가지 않는다(끊기면 VM은 보호되지 않은 채 그대로 돈다). 기능 `vm-ft`가 모든 노드에 있을 때만 만든다.
    VmFtProtect,
    /// 대상 VM의 무중단 이중화를 끈다: 짝을 풀고 합칠 것을 다 합친 뒤 설정과 보조의 디스크를 지운다. 주 노드에서 돌고 VM은 켜진 채다. 이어 가지
    /// 않는다(다시 부르면 남은 일을 한다).
    VmFtDisable,
    /// 대상 VM을 일부러 보조로 넘겨 본다. 주 노드에서 돈다. 이어 가지 않는다.
    VmFtTestFailover,
    /// 클러스터 상태 백업(계획 143-2): 상태 전체를 봉인해 대상 `StateBackup` 설정의 백업 저장소에 쓰고 보관 개수를 넘는 오래된
    /// 파일을 지운다. 저장소를 쓸 수 있는 노드에서 돈다. 기능 `state-backup`이 모든 노드에 있을 때만 만든다.
    StateBackup,
    /// 이미지를 받아 루트 볼륨을 만들고 그것으로 컨테이너(대상 — 아직 없는 새 VM의 id)를 만든다(계획 175). 실패하면 볼륨을
    /// 남기지 않는다. 기능 `containers`가 모든 노드에 있을 때만 만든다.
    ContainerCreate {
        draft: Box<ContainerDraft>,
    },
}

impl TaskOp {
    /// 업데이트 묶음 Task(계획 152 — 옛 노드는 풀지 못한다)
    pub fn needs_update_bundles(&self) -> bool {
        matches!(
            self,
            TaskOp::NodeUpdatePrepare { .. } | TaskOp::NodePackageInstall { .. }
        )
    }

    /// 앞 판 확인 Task(계획 179 — 옛 노드는 풀지 못한다)
    pub fn needs_upgrade_rollback(&self) -> bool {
        matches!(self, TaskOp::NodeRollbackCheck { .. })
    }

    /// VM을 다른 노드나 클러스터로 옮기는 작업인지
    pub fn moves_vm(&self) -> bool {
        matches!(
            self,
            TaskOp::VmMigrate { .. }
                | TaskOp::VmMoveCold { .. }
                | TaskOp::VmFleetMigrate { .. }
                | TaskOp::VmFleetMove { .. }
        )
    }

    /// 작업이 도는 노드 말고 받는 쪽으로 함께 쓰는 노드
    pub fn target_node(&self) -> Option<Uuid> {
        match self {
            TaskOp::VmMigrate { node, .. }
            | TaskOp::VmMoveCold { node }
            | TaskOp::VmReplicate { node } => Some(*node),
            _ => None,
        }
    }

    /// 이 노드의 꾸러미를 올리는 Task(apt, 묶음, OS 패치)
    pub fn is_node_upgrade(&self) -> bool {
        matches!(
            self,
            TaskOp::NodeUpgrade | TaskOp::NodePackageInstall { .. } | TaskOp::NodeOsPatch { .. }
        )
    }

    /// OS 패치 Task(계획 199 — 옛 노드는 풀지 못한다)
    pub fn needs_os_patching(&self) -> bool {
        matches!(
            self,
            TaskOp::NodeOsPatchCheck
                | TaskOp::NodeOsPatch { .. }
                | TaskOp::VmOsPatchCheck { .. }
                | TaskOp::VmOsPatch { .. }
                | TaskOp::VmOsPatchMany { .. }
        )
    }

    /// 게스트 OS를 패치하거나 확인하는 동안(계획 199) VM의 디스크와 전원을 다루면 안 된다.
    pub fn is_guest_patch(&self) -> bool {
        matches!(
            self,
            TaskOp::VmOsPatchCheck { .. } | TaskOp::VmOsPatch { .. }
        )
    }

    /// Ceph 자동 구성 Task(대상이 `Ceph` 리소스)
    pub fn is_ceph(&self) -> bool {
        matches!(
            self,
            TaskOp::CephInit
                | TaskOp::CephMonAdd
                | TaskOp::CephMgrAdd
                | TaskOp::CephOsdAdd { .. }
                | TaskOp::CephPoolCreate { .. }
                | TaskOp::CephClientInstall
                | TaskOp::CephOsdRemove { .. }
                | TaskOp::CephOsdReplace { .. }
                | TaskOp::CephMonRemove
                | TaskOp::CephMgrRemove
                | TaskOp::CephRollingRestart { .. }
                | TaskOp::CephNodeRestart { .. }
                | TaskOp::CephPoolChange { .. }
                | TaskOp::CephCrushSync { .. }
                | TaskOp::CephKeyRotate { .. }
                | TaskOp::CephKeyRevoke { .. }
                | TaskOp::CephMdsAdd
                | TaskOp::CephMdsRemove
                | TaskOp::CephFsCreate { .. }
        ) || self.is_ceph_s3()
    }

    /// S3 게이트웨이(계획 195)의 Task인지
    pub fn is_ceph_s3(&self) -> bool {
        matches!(
            self,
            TaskOp::CephRgwAdd
                | TaskOp::CephRgwRemove
                | TaskOp::CephS3Enable { .. }
                | TaskOp::CephS3Set { .. }
                | TaskOp::CephS3Disable
        )
    }

    /// RBD 클라이언트 키의 권한을 좁히거나 되돌리는 Task인지(계획 194·195). 그동안은 키 교체와 새 RBD 풀을 받지 않는다.
    pub fn changes_rbd_caps(&self) -> bool {
        matches!(
            self,
            TaskOp::CephFsCreate { .. } | TaskOp::CephS3Enable { .. } | TaskOp::CephS3Disable
        )
    }

    /// S3 게이트웨이(계획 195, `node::CEPH_S3`)를 모르는 노드가 풀지 못하는 Ceph Task인지
    pub fn needs_ceph_s3(&self) -> bool {
        match self {
            TaskOp::CephNodeRestart { daemons, .. } => {
                daemons.contains(&crate::ceph::CephDaemon::Rgw)
            }
            op => op.is_ceph_s3(),
        }
    }

    /// CephFS(계획 194, `node::CEPH_FS`)를 모르는 노드가 풀지 못하는 Ceph Task인지
    pub fn needs_ceph_fs(&self) -> bool {
        match self {
            TaskOp::CephMdsAdd | TaskOp::CephMdsRemove | TaskOp::CephFsCreate { .. } => true,
            TaskOp::CephNodeRestart { daemons, .. } => {
                daemons.contains(&crate::ceph::CephDaemon::Mds)
            }
            _ => false,
        }
    }

    /// 공유 폴더(계획 194 2부, `node::SHARED_FOLDERS`)의 Task인지
    pub fn is_share(&self) -> bool {
        matches!(
            self,
            TaskOp::ShareCreate
                | TaskOp::ShareUpdate
                | TaskOp::ShareDelete
                | TaskOp::ShareSnapshotCreate { .. }
                | TaskOp::ShareSnapshotDelete { .. }
        )
    }

    /// S3 버킷(계획 195 2부, `node::S3_BUCKETS`)의 Task인지
    pub fn is_bucket(&self) -> bool {
        matches!(
            self,
            TaskOp::BucketCreate | TaskOp::BucketApply | TaskOp::BucketDelete { .. }
        )
    }

    /// 클라이언트 키 교체(계획 131-3, `node::CEPH_KEY_ROTATION`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_ceph_key_rotation(&self) -> bool {
        matches!(
            self,
            TaskOp::CephKeyRotate { .. } | TaskOp::CephKeyRevoke { .. }
        )
    }

    /// CRUSH 계층(계획 131-2, `node::CEPH_CRUSH_TOPOLOGY`)을 모르는 노드가 풀지 못하는 Task인지: 맞추기, 장애 영역이 랙·줄·방인
    /// 풀 만들기·정책 바꾸기
    pub fn needs_ceph_crush_topology(&self) -> bool {
        match self {
            TaskOp::CephCrushSync { .. } => true,
            TaskOp::CephPoolCreate {
                policy: Some(p), ..
            } => p.failure_domain.is_topology(),
            TaskOp::CephPoolChange { change, .. } => change
                .placement
                .as_ref()
                .is_some_and(|p| p.failure_domain.is_topology()),
            _ => false,
        }
    }

    /// 풀 정책 바꾸기(계획 131-1, `node::CEPH_POOL_CHANGE`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_ceph_pool_change(&self) -> bool {
        matches!(self, TaskOp::CephPoolChange { .. })
    }

    /// 유지보수 연동·차례 재시작(계획 130-3, `node::CEPH_MAINTENANCE`)을 모르는 노드가 풀지 못하는 Ceph Task인지
    pub fn needs_ceph_maintenance(&self) -> bool {
        matches!(
            self,
            TaskOp::CephRollingRestart { .. } | TaskOp::CephNodeRestart { .. }
        )
    }

    /// 저장 정책(계획 130-4, `node::CEPH_POOL_POLICY`)을 모르는 노드가 바르게 풀지 못하는 Task인지(옛 노드는 정책을 버리고
    /// 복제 풀을 만든다)
    pub fn needs_ceph_pool_policy(&self) -> bool {
        matches!(
            self,
            TaskOp::CephPoolCreate {
                policy: Some(_),
                ..
            }
        )
    }

    /// 수명 관리(계획 130-2, `node::CEPH_LIFECYCLE`)를 모르는 노드가 풀지 못하는 Ceph Task인지
    pub fn needs_ceph_lifecycle(&self) -> bool {
        matches!(
            self,
            TaskOp::CephOsdRemove { .. }
                | TaskOp::CephOsdReplace { .. }
                | TaskOp::CephMonRemove
                | TaskOp::CephMgrRemove
        )
    }

    /// SDN(OVN) 설치·구성 Task(계획 65, `node::SDN`)
    pub fn is_sdn(&self) -> bool {
        matches!(
            self,
            TaskOp::SdnInit { .. }
                | TaskOp::SdnCentralAdd
                | TaskOp::SdnCentralRemove
                | TaskOp::SdnCentralKick { .. }
                | TaskOp::SdnCentralRebuild
                | TaskOp::SdnChassisInstall
                | TaskOp::SdnLockdown { .. }
        )
    }

    /// 템플릿 기능(계획 58, `node::TEMPLATES`)을 모르는 노드가 풀지 못하는 Task인지: 새 Task 종류와, 새 칸을 쓴
    /// `vm-clone`·`volume-download`
    pub fn needs_templates(&self) -> bool {
        match self {
            TaskOp::VolumeFlatten | TaskOp::VmUntemplate => true,
            TaskOp::VmClone {
                linked, overrides, ..
            } => linked.is_some() || overrides.is_some(),
            TaskOp::VolumeDownload {
                sha512,
                checksum_url,
                template,
                ..
            } => sha512.is_some() || checksum_url.is_some() || template.is_some(),
            _ => false,
        }
    }

    /// 임시 스냅샷에서 복제(계획 157, `node::CLONE_SNAPSHOT`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_clone_snapshot(&self) -> bool {
        matches!(
            self,
            TaskOp::VmClone {
                auto_snapshot: true,
                ..
            }
        )
    }

    /// 한 번에 여러 대 복제(계획 162, `node::CLONE_MANY`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_clone_many(&self) -> bool {
        matches!(self, TaskOp::VmClone { more, .. } if !more.is_empty())
    }

    /// vTPM 기능(계획 59, `node::VTPM`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_vtpm(&self) -> bool {
        matches!(self, TaskOp::VmFirmwareReset { .. })
    }

    /// 백업 저장소 기능(계획 68, `node::BACKUP_STORE`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_backup_store(&self) -> bool {
        matches!(
            self,
            TaskOp::BackupStoreInit
                | TaskOp::BackupStoreGc
                | TaskOp::BackupStoreVerify { .. }
                | TaskOp::BackupStoreScan
                | TaskOp::BackupStoreRecover { .. }
                | TaskOp::BackupConvert { .. }
                | TaskOp::BackupCopy { .. }
                | TaskOp::BackupLiveRestore { .. }
        )
    }

    /// 시점 되돌리기 기능(계획 78, `node::STORE_RECOVER`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_store_recover(&self) -> bool {
        matches!(self, TaskOp::BackupStoreRecover { .. })
    }

    /// 공개 백업 API(계획 113, `node::BACKUP_API`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_backup_api(&self) -> bool {
        matches!(self, TaskOp::BackupApiSession { .. })
    }

    /// 파일 복원 기능(계획 69, `node::FILE_RESTORE`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_file_restore(&self) -> bool {
        matches!(
            self,
            TaskOp::FileRestoreSession { .. } | TaskOp::FileRestoreToGuest { .. }
        )
    }

    /// VMware 이전 기능(계획 72, `node::VMWARE_MIGRATE`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_vmware_migrate(&self) -> bool {
        matches!(
            self,
            TaskOp::VmwareSync { .. }
                | TaskOp::VmwareCutover
                | TaskOp::VmwareRevert
                | TaskOp::VmwareCleanup { .. }
        )
    }

    /// 볼륨 스냅샷 기능(계획 88, `node::VOLUME_SNAPSHOTS`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_volume_snapshots(&self) -> bool {
        matches!(
            self,
            TaskOp::VolumeSnapshot | TaskOp::VolumeSnapshotDelete | TaskOp::VolumeCopy { .. }
        )
    }

    /// 흐름 제안 기능(계획 89, `node::FLOW_SUGGESTIONS`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_flow_suggestions(&self) -> bool {
        matches!(self, TaskOp::FlowSuggest | TaskOp::FlowSuggestionApply)
    }

    /// 클러스터 사이 옮기기 기능(계획 90, `node::FLEET_MIGRATE`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_fleet_migrate(&self) -> bool {
        matches!(
            self,
            TaskOp::VmFleetMigrate { .. } | TaskOp::VmFleetMove { .. }
        )
    }

    /// VM 내보내기 기능(계획 72, `node::VM_EXPORT`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_vm_export(&self) -> bool {
        matches!(self, TaskOp::VmExport { .. } | TaskOp::VmExportDelete)
    }

    /// 선언형 적용 기능(계획 73, `node::DECLARATIVE`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_declarative(&self) -> bool {
        matches!(self, TaskOp::Apply { .. })
    }

    /// ACME 기능(계획 73, `node::ACME`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_acme(&self) -> bool {
        matches!(self, TaskOp::AcmeOrder { .. })
    }

    /// SDN 서비스 기능(계획 67, `node::SDN_SERVICES`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_sdn_services(&self) -> bool {
        matches!(
            self,
            TaskOp::SdnLockdown { .. } | TaskOp::NetworkMigrate { .. }
        )
    }

    /// 디스크 옮기기 기능(계획 121, `node::DISK_MOVE`)을 모르는 노드가 풀지 못하는 Task인지: 볼륨 옮기기와 디스크마다 풀을
    /// 준 마이그레이션
    pub fn needs_disk_move(&self) -> bool {
        match self {
            TaskOp::VolumeMove { .. } => true,
            TaskOp::VmMigrate { pools, .. } => !pools.is_empty(),
            _ => false,
        }
    }

    /// 묶음 만들기(계획 124, `node::VM_BATCH`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_vm_batch(&self) -> bool {
        matches!(self, TaskOp::VmBatchCreate { .. })
    }

    /// 에이전트 업데이트(계획 140, `node::GUEST_AGENT_UPDATE`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_guest_agent_update(&self) -> bool {
        matches!(self, TaskOp::VmGuestAgentUpdate)
    }

    /// 무중단 이중화(계획 177, `node::VM_FT`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_ft(&self) -> bool {
        matches!(
            self,
            TaskOp::VmFtProtect | TaskOp::VmFtDisable | TaskOp::VmFtTestFailover
        )
    }

    /// 에이전트 넣기(계획 96-8, `node::GUEST_TOOLS_INJECT`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_guest_tools_inject(&self) -> bool {
        match self {
            TaskOp::VmTemplateTools => true,
            TaskOp::VolumeDownload { template, .. } => {
                template.as_ref().is_some_and(|t| t.guest_tools)
            }
            _ => false,
        }
    }

    /// 컨테이너(계획 175, `node::CONTAINERS`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_containers(&self) -> bool {
        matches!(self, TaskOp::ContainerCreate { .. })
    }

    /// SAN 연결(계획 181, `node::SAN_CONNECT`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_san_connect(&self) -> bool {
        matches!(
            self,
            TaskOp::SanPrepare { .. } | TaskOp::SanVolumeGroupCreate { .. }
        )
    }

    /// 볼륨 그룹 늘리기(계획 189, `node::FC_SAN`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_fc_san(&self) -> bool {
        matches!(
            self,
            TaskOp::SanVolumeGroupGrow | TaskOp::SanVolumeGroupExtend { .. }
        )
    }

    /// 스냅샷 공간 회수(계획 190, `node::VOLUME_RECLAIM`)를 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_volume_reclaim(&self) -> bool {
        matches!(self, TaskOp::VolumeReclaim { .. })
    }

    /// 상태 백업(계획 143, `node::STATE_BACKUP`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_state_backup(&self) -> bool {
        matches!(self, TaskOp::StateBackup)
    }

    /// GPU 기능(계획 94, `node::GPU`)을 모르는 노드가 풀지 못하는 Task인지
    pub fn needs_gpu(&self) -> bool {
        matches!(self, TaskOp::VmMoveCold { .. })
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct TaskStatus {
    pub state: TaskState,
    pub error: Option<String>,
    /// 실행 중인 Task의 진행률(지금은 로컬 디스크를 복사하는 마이그레이션만). Task가 끝나면 지운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub progress: Option<TaskProgress>,
    /// 실행기가 시작한 시각(유닉스 ms, 계획 77). 옛 노드가 쓴 status와 시작하지 않고 끝난 Task에는 없다
    /// (기록 Task는 끝 시각과 같다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub started_at: Option<u64>,
    /// 끝난 시각(유닉스 ms, 계획 77). 끝나지 않았거나 옛 노드가 끝낸 Task에는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub finished_at: Option<u64>,
    /// 실패의 원인 코드와 값(계획 77-2). `error` 원문은 그대로 남긴다(옛 노드·코드 없는 실패는 원문만).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub failure: Option<TaskFailure>,
}

impl TaskStatus {
    /// 실패의 원인 코드를 단다(계획 77-2).
    pub fn with_failure(mut self, failure: Option<TaskFailure>) -> Self {
        self.failure = failure;
        self
    }

    /// 끝난 상태: 지금을 `finished_at`에, 앞 상태(`prev`)의 `started_at`은 그대로 둔다.
    pub fn finished(state: TaskState, error: Option<String>, prev: Option<&TaskStatus>) -> Self {
        Self {
            state,
            error,
            progress: None,
            started_at: prev.and_then(|p| p.started_at),
            finished_at: Some(now_ms()),
            failure: None,
        }
    }

    /// 기록 Task(처음부터 끝난 채 만드는 Task — HA 복구·노드 끄기·검사·CPU 기준)의 상태: 시작과 끝이 지금이다.
    /// 시작 시각이 없으면 웹이 시작하지 않은 Task나 옛 노드의 Task로 읽는다(계획 77-1 리뷰 I1).
    pub fn record(state: TaskState, error: Option<String>) -> Self {
        let now = now_ms();
        Self {
            state,
            error,
            progress: None,
            started_at: Some(now),
            finished_at: Some(now),
            failure: None,
        }
    }

    /// 실행 중인 상태(진행률과 함께): 앞 상태의 `started_at`을 그대로 둔다(없으면 지금).
    pub fn running(progress: Option<TaskProgress>, prev: Option<&TaskStatus>) -> Self {
        Self {
            state: TaskState::Running,
            error: None,
            progress,
            started_at: Some(prev.and_then(|p| p.started_at).unwrap_or_else(now_ms)),
            finished_at: None,
            failure: None,
        }
    }
}

/// 지금 시각(유닉스 ms). 시계가 1970년 전이면 0
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Task의 진행률: 단계(`copying-disks`, `migrating-memory`, 계획 118의 `queued`)와 복사한 바이트
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TaskProgress {
    pub stage: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    /// 라이브 마이그레이션(계획 118): 시작 전에 잰 VM의 dirty rate(바이트/초). 옛 노드는 이 칸을 버린다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub dirty_bps: Option<u64>,
    /// 입장 제어가 준 칸과 몫(시작한 뒤)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub slots: Option<crate::admission::Slots>,
    /// 줄에서 기다리는 까닭(단계 `queued`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub waiting: Option<crate::admission::WaitReason>,
    /// 지금 보내는 속도(바이트/초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rate_bps: Option<u64>,
    /// 남은 시간 어림(초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub eta_secs: Option<u64>,
}

/// 취소 요청 레이블(계획 121): `POST /tasks/{id}/cancel`이 단다(값 [`CANCEL_REQUESTED`]). 레이블이라 옛 노드도 Task를 그대로 푼다.
/// 실행기가 보고 디스크 복사를 끊는다.
pub const CANCEL_LABEL: &str = "orbivisor.io/cancel";
/// [`CANCEL_LABEL`]의 값
pub const CANCEL_REQUESTED: &str = "requested";

/// Task에 취소 요청이 붙었는지
pub fn cancel_requested(task: &Task) -> bool {
    task.labels
        .get(CANCEL_LABEL)
        .is_some_and(|v| v == CANCEL_REQUESTED)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TaskState {
    #[default]
    Pending,
    Running,
    Succeeded,
    Failed,
}

impl TaskState {
    pub fn is_finished(self) -> bool {
        matches!(self, TaskState::Succeeded | TaskState::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_baseline_record_is_tagged_and_omits_empty_fields() {
        let op = TaskOp::CpuBaseline {
            arch: Arch::X86_64,
            mode: Some(BaselineSource::Auto),
            previous: Some("Cascadelake-Server-v5".into()),
            current: Some("Skylake-Server-v5 +pcid".into()),
            limited_by: vec!["n4".into()],
            running_vms: 3,
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "cpu-baseline",
                "arch": "x86_64",
                "mode": "auto",
                "previous": "Cascadelake-Server-v5",
                "current": "Skylake-Server-v5 +pcid",
                "limited_by": ["n4"],
                "running_vms": 3
            })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        let first = TaskOp::CpuBaseline {
            arch: Arch::Aarch64,
            mode: None,
            previous: None,
            current: None,
            limited_by: vec![],
            running_vms: 0,
        };
        assert_eq!(
            serde_json::to_value(&first).unwrap(),
            serde_json::json!({ "kind": "cpu-baseline", "arch": "aarch64", "running_vms": 0 })
        );
    }

    /// 계획 68의 저장소 Task 일곱: 태그와 빈 칸 빼기, 옛 Task JSON은 그대로 읽힌다.
    #[test]
    fn backup_store_ops_are_tagged_and_omit_empty_fields() {
        let backup = Uuid::now_v7();
        let folder = Uuid::now_v7();
        let cases = [
            (
                TaskOp::BackupStoreInit,
                serde_json::json!({ "kind": "backup-store-init" }),
            ),
            (
                TaskOp::BackupStoreGc,
                serde_json::json!({ "kind": "backup-store-gc" }),
            ),
            (
                TaskOp::BackupStoreVerify { backups: vec![] },
                serde_json::json!({ "kind": "backup-store-verify" }),
            ),
            (
                TaskOp::BackupStoreVerify {
                    backups: vec![backup],
                },
                serde_json::json!({ "kind": "backup-store-verify", "backups": [backup] }),
            ),
            (
                TaskOp::BackupStoreScan,
                serde_json::json!({ "kind": "backup-store-scan" }),
            ),
            (
                TaskOp::BackupStoreRecover {
                    before: 1_800_000_000,
                    dry_run: false,
                },
                serde_json::json!({ "kind": "backup-store-recover", "before": 1_800_000_000u64 }),
            ),
            (
                TaskOp::BackupStoreRecover {
                    before: 1_800_000_000,
                    dry_run: true,
                },
                serde_json::json!({ "kind": "backup-store-recover", "before": 1_800_000_000u64, "dry_run": true }),
            ),
            (
                TaskOp::BackupConvert { store: "st".into() },
                serde_json::json!({ "kind": "backup-convert", "store": "st" }),
            ),
            (
                TaskOp::BackupCopy { store: "s3".into() },
                serde_json::json!({ "kind": "backup-copy", "store": "s3" }),
            ),
            (
                TaskOp::BackupLiveRestore {
                    backup,
                    name: "web-2".into(),
                    pool: "local".into(),
                    folder: None,
                    remap: None,
                },
                serde_json::json!({ "kind": "backup-live-restore", "backup": backup, "name": "web-2", "pool": "local" }),
            ),
            (
                TaskOp::BackupLiveRestore {
                    backup,
                    name: "web-2".into(),
                    pool: "local".into(),
                    folder: Some(folder),
                    remap: Some(crate::backup::RestoreRemap {
                        networks: [("lan".to_string(), "dr-lan".to_string())].into(),
                        ..Default::default()
                    }),
                },
                serde_json::json!({ "kind": "backup-live-restore", "backup": backup, "name": "web-2", "pool": "local", "folder": folder, "remap": { "networks": { "lan": "dr-lan" } } }),
            ),
        ];
        for (op, json) in cases {
            assert!(op.needs_backup_store(), "{json}");
            assert_eq!(
                op.needs_store_recover(),
                json["kind"] == "backup-store-recover",
                "{json}"
            );
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        }
        assert!(!TaskOp::BackupDelete.needs_backup_store());
        let old = serde_json::json!({ "kind": "backup-restore", "backup": backup, "name": "web-2", "pool": "local" });
        let op: TaskOp = serde_json::from_value(old.clone()).unwrap();
        assert!(!op.needs_backup_store());
        assert_eq!(serde_json::to_value(&op).unwrap(), old);
    }

    /// 계획 69의 파일 복원 Task 둘: 태그와 칸 이름, 경로는 조각 목록(UTF-8이 아니면 b64), 옛 Task JSON은 그대로다.
    #[test]
    fn file_restore_ops_are_tagged() {
        use crate::file_restore::{EntryPath, GuestConflict, PathPart};
        let backup = Uuid::now_v7();
        let session = Uuid::now_v7();
        let raw = EntryPath::from_parts(vec![
            PathPart::new("etc").unwrap(),
            PathPart::new(vec![0xff]).unwrap(),
        ])
        .unwrap();
        let cases = [
            (
                TaskOp::FileRestoreSession { backup },
                serde_json::json!({ "kind": "file-restore-session", "backup": backup }),
            ),
            (
                TaskOp::FileRestoreToGuest {
                    session,
                    backup,
                    volume: "disk0p2".into(),
                    paths: vec![EntryPath::parse("/etc/nginx.conf").unwrap(), raw],
                    target_dir: "/etc".into(),
                    conflict: GuestConflict::Keep,
                },
                serde_json::json!({ "kind": "file-restore-to-guest", "session": session, "backup": backup,
                    "volume": "disk0p2", "paths": [["etc", "nginx.conf"], ["etc", { "b64": "/w==" }]],
                    "target_dir": "/etc", "conflict": "keep" }),
            ),
        ];
        for (op, json) in cases {
            assert!(op.needs_file_restore(), "{json}");
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        }
        // 문자열 경로도 받는다(조각 목록으로 되쓴다).
        let op: TaskOp = serde_json::from_value(serde_json::json!({ "kind": "file-restore-to-guest",
            "session": session, "backup": backup, "volume": "disk0", "paths": ["/a/b"], "target_dir": "/",
            "conflict": "overwrite" }))
        .unwrap();
        assert!(
            matches!(&op, TaskOp::FileRestoreToGuest { paths, .. } if paths[0] == EntryPath::parse("a/b").unwrap())
        );
        assert!(!TaskOp::BackupDelete.needs_file_restore());
        let old = serde_json::json!({ "kind": "backup-restore", "backup": backup, "name": "web-2", "pool": "local" });
        let op: TaskOp = serde_json::from_value(old.clone()).unwrap();
        assert!(!op.needs_file_restore());
        assert_eq!(serde_json::to_value(&op).unwrap(), old);
    }

    /// 계획 72의 VMware 이전 Task 넷과 내보내기 Task 둘: 태그와 칸 이름(거짓 칸은 쓰지 않는다), 옛 Task JSON은 그대로다.
    #[test]
    fn vmware_and_export_ops_are_tagged() {
        let export = Uuid::now_v7();
        let cases = [
            (
                TaskOp::VmwareSync { full: true },
                serde_json::json!({ "kind": "vmware-sync", "full": true }),
                true,
            ),
            (
                TaskOp::VmwareSync { full: false },
                serde_json::json!({ "kind": "vmware-sync" }),
                true,
            ),
            (
                TaskOp::VmwareCutover,
                serde_json::json!({ "kind": "vmware-cutover" }),
                true,
            ),
            (
                TaskOp::VmwareRevert,
                serde_json::json!({ "kind": "vmware-revert" }),
                true,
            ),
            (
                TaskOp::VmwareCleanup {
                    delete_target: true,
                },
                serde_json::json!({ "kind": "vmware-cleanup", "delete_target": true }),
                true,
            ),
            (
                TaskOp::VmExport { export },
                serde_json::json!({ "kind": "vm-export", "export": export }),
                false,
            ),
            (
                TaskOp::VmExportDelete,
                serde_json::json!({ "kind": "vm-export-delete" }),
                false,
            ),
        ];
        for (op, json, vmware) in cases {
            assert_eq!(op.needs_vmware_migrate(), vmware, "{json}");
            assert_eq!(op.needs_vm_export(), !vmware, "{json}");
            assert!(
                !op.needs_file_restore() && !op.needs_backup_store(),
                "{json}"
            );
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        }
        let old = serde_json::json!({ "kind": "vm-import-delete" });
        let op: TaskOp = serde_json::from_value(old.clone()).unwrap();
        assert!(!op.needs_vmware_migrate() && !op.needs_vm_export());
        assert_eq!(serde_json::to_value(&op).unwrap(), old);
    }

    /// 계획 73의 Task 둘: 태그와 칸(빈 칸은 쓰지 않음), 기능 판단.
    #[test]
    fn declarative_and_acme_ops_are_tagged() {
        let (set, plan, cert, node) = (
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            Uuid::from_u128(4),
        );
        let cases = [
            (
                TaskOp::Apply {
                    set: Some(set),
                    plan,
                },
                serde_json::json!({ "kind": "apply", "set": set, "plan": plan }),
            ),
            (
                TaskOp::Apply { set: None, plan },
                serde_json::json!({ "kind": "apply", "plan": plan }),
            ),
            (
                TaskOp::AcmeOrder {
                    certificate: cert,
                    node: Some(node),
                },
                serde_json::json!({ "kind": "acme-order", "certificate": cert, "node": node }),
            ),
            (
                TaskOp::AcmeOrder {
                    certificate: cert,
                    node: None,
                },
                serde_json::json!({ "kind": "acme-order", "certificate": cert }),
            ),
        ];
        for (op, json) in cases {
            let apply = matches!(op, TaskOp::Apply { .. });
            assert_eq!(op.needs_declarative(), apply, "{json}");
            assert_eq!(op.needs_acme(), !apply, "{json}");
            assert!(
                !op.needs_vm_export() && !op.needs_vmware_migrate(),
                "{json}"
            );
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        }
        let old = serde_json::json!({ "kind": "vm-export-delete" });
        let op: TaskOp = serde_json::from_value(old).unwrap();
        assert!(!op.needs_declarative() && !op.needs_acme());
    }

    #[test]
    fn op_is_tagged_by_kind() {
        let op = TaskOp::VolumeImport {
            source: "/var/lib/orbivisor/uploads/x".into(),
            source_format: SourceFormat::Vmdk,
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "volume-import",
                "source": "/var/lib/orbivisor/uploads/x",
                "source_format": "vmdk"
            })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        assert_eq!(
            serde_json::to_value(TaskOp::VmForceStop).unwrap(),
            serde_json::json!({ "kind": "vm-force-stop" })
        );
    }

    #[test]
    fn volume_download_is_tagged_and_omits_a_missing_checksum() {
        let json = serde_json::json!({
            "kind": "volume-download",
            "url": "https://x/a.iso",
            "source_format": "raw"
        });
        let op: TaskOp = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(
            op,
            TaskOp::VolumeDownload {
                url: "https://x/a.iso".into(),
                sha256: None,
                source_format: SourceFormat::Raw,
                sha512: None,
                checksum_url: None,
                template: None,
            }
        );
        assert_eq!(serde_json::to_value(&op).unwrap(), json);

        let sum = "ab".repeat(32);
        let op = TaskOp::VolumeDownload {
            url: "https://x/a.qcow2".into(),
            sha256: Some(sum.clone()),
            source_format: SourceFormat::Qcow2,
            sha512: None,
            checksum_url: None,
            template: None,
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(json["sha256"], sum);
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
    }

    #[test]
    fn snapshot_and_resize_ops_are_tagged_by_kind() {
        let snapshot = Uuid::now_v7();
        for (op, kind) in [
            (TaskOp::SnapshotCreate { snapshot }, "snapshot-create"),
            (TaskOp::SnapshotRevert { snapshot }, "snapshot-revert"),
        ] {
            let json = serde_json::to_value(&op).unwrap();
            assert_eq!(
                json,
                serde_json::json!({ "kind": kind, "snapshot": snapshot })
            );
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        }
        let op = TaskOp::SnapshotDelete {
            snapshot,
            scheduled: true,
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "snapshot-delete", "snapshot": snapshot, "scheduled": true })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        // 옛 Task에는 scheduled가 없다. 사용자 삭제로 읽는다.
        assert_eq!(
            serde_json::from_value::<TaskOp>(
                serde_json::json!({ "kind": "snapshot-delete", "snapshot": snapshot })
            )
            .unwrap(),
            TaskOp::SnapshotDelete {
                snapshot,
                scheduled: false
            }
        );
        let op = TaskOp::VolumeResize {
            size_bytes: 20 << 30,
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "volume-resize", "size_bytes": 20u64 << 30 })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
    }

    #[test]
    fn clone_op_is_tagged_by_kind() {
        let snapshot = Uuid::now_v7();
        let op = TaskOp::VmClone {
            name: "web-02".into(),
            snapshot: Some(snapshot),
            pool: Some("fast".into()),
            linked: None,
            overrides: None,
            auto_snapshot: false,
            more: Vec::new(),
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "vm-clone",
                "name": "web-02",
                "snapshot": snapshot,
                "pool": "fast"
            })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        let op = TaskOp::VmClone {
            name: "web-02".into(),
            snapshot: None,
            pool: None,
            linked: None,
            overrides: None,
            auto_snapshot: false,
            more: Vec::new(),
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
    }

    #[test]
    fn migrate_op_is_tagged_by_kind() {
        let node = Uuid::now_v7();
        // pool이 없으면 옛 노드가 읽는 지금 모양 그대로다.
        let op = TaskOp::VmMigrate {
            pools: Default::default(),
            node,
            pool: None,
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "vm-migrate", "node": node })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        let op = TaskOp::VmMigrate {
            pools: Default::default(),
            node,
            pool: Some("fast".into()),
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "vm-migrate", "node": node, "pool": "fast" })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
    }

    #[test]
    fn status_progress_is_written_only_while_known() {
        let json = serde_json::to_value(TaskStatus::default()).unwrap();
        assert!(json.get("progress").is_none(), "{json}");
        // 옛 노드가 쓴 status(진행률 없음)도 읽는다.
        let st: TaskStatus =
            serde_json::from_value(serde_json::json!({ "state": "running", "error": null }))
                .unwrap();
        assert_eq!(st.progress, None);
        let st = TaskStatus {
            state: TaskState::Running,
            error: None,
            progress: Some(TaskProgress {
                stage: "copying-disks".into(),
                done_bytes: 1 << 30,
                total_bytes: 4 << 30,
                ..Default::default()
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(
            json["progress"],
            serde_json::json!({
                "stage": "copying-disks",
                "done_bytes": 1u64 << 30,
                "total_bytes": 4u64 << 30
            })
        );
        assert_eq!(serde_json::from_value::<TaskStatus>(json).unwrap(), st);
    }

    /// 계획 77: 시작·끝 시각은 있을 때만 쓰고, 옛 노드의 status(시각 없음)도 읽는다. 끝낼 때 시작 시각을 잇는다.
    #[test]
    fn status_times_are_optional_and_carried_over() {
        let json = serde_json::to_value(TaskStatus::default()).unwrap();
        assert!(
            json.get("started_at").is_none() && json.get("finished_at").is_none(),
            "{json}"
        );
        let running = TaskStatus::running(None, None);
        let started = running.started_at.unwrap();
        assert!(started > 0);
        assert_eq!(
            TaskStatus::running(None, Some(&running)).started_at,
            Some(started)
        );
        let done = TaskStatus::finished(TaskState::Failed, Some("x".into()), Some(&running));
        assert_eq!(done.started_at, Some(started));
        assert!(done.finished_at.unwrap() >= started);
        assert_eq!(done.progress, None);
        let json = serde_json::to_value(&done).unwrap();
        assert_eq!(json["started_at"], serde_json::json!(started));
        assert_eq!(serde_json::from_value::<TaskStatus>(json).unwrap(), done);
        // 옛 노드가 시작한 Task(시각 없음)를 끝내면 끝 시각만 있다.
        let old = TaskStatus::finished(TaskState::Succeeded, None, Some(&TaskStatus::default()));
        assert_eq!(old.started_at, None);
        assert!(old.finished_at.is_some());
        // 기록 Task는 시작과 끝이 같다.
        let rec = TaskStatus::record(TaskState::Succeeded, None);
        assert!(rec.started_at.is_some());
        assert_eq!(rec.started_at, rec.finished_at);
    }

    #[test]
    fn ha_recover_op_is_tagged_by_kind() {
        let from = Uuid::now_v7();
        let op = TaskOp::VmHaRecover { from };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "vm-ha-recover", "from": from })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
    }

    /// 계획 93-5: 대기 들어가기와 깨우기 시도. BMC·명령 깨우기 기록은 `wol`이 없다.
    #[test]
    fn standby_and_wake_ops_are_tagged_by_kind() {
        use crate::dpm::{WakeKind, WolSend};
        let json = serde_json::json!({ "kind": "node-standby" });
        assert_eq!(serde_json::to_value(TaskOp::NodeStandby).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::NodeStandby
        );
        let op = TaskOp::NodeWake {
            method: WakeKind::Wol,
            wol: Some(WolSend {
                mac: "3c:ec:ef:12:34:56".into(),
                iface: "eno1".into(),
                address: "10.0.0.255".into(),
            }),
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "node-wake", "method": "wol",
                "wol": { "mac": "3c:ec:ef:12:34:56", "iface": "eno1", "address": "10.0.0.255" } })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        let bmc = TaskOp::NodeWake {
            method: WakeKind::Bmc,
            wol: None,
        };
        let json = serde_json::to_value(&bmc).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "node-wake", "method": "bmc" })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), bmc);
    }

    #[test]
    fn node_power_off_op_is_tagged_by_kind() {
        let op = TaskOp::NodePowerOff {
            method: Some(FenceKind::Ipmi),
            reason: "lease expired".into(),
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "node-power-off", "method": "ipmi", "reason": "lease expired" })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        // 끄지 못했으면 방법이 없다.
        let failed = TaskOp::NodePowerOff {
            method: None,
            reason: "lease expired".into(),
        };
        let json = serde_json::to_value(&failed).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "node-power-off", "reason": "lease expired" })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), failed);
    }

    #[test]
    fn ha_check_and_bond_ops_are_tagged_by_kind() {
        let op = TaskOp::HaCheck {
            check: "stor".into(),
            action: HaCheckAction::RestartElsewhere,
            vms: vec!["web-1".into(), "db-1".into()],
            detail: "also affects 1 VMs without HA".into(),
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "ha-check", "check": "stor", "action": "restart_elsewhere",
                                "vms": ["web-1", "db-1"], "detail": "also affects 1 VMs without HA" })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        // VM이 없으면 쓰지 않는다.
        let warn = TaskOp::HaCheck {
            check: "cluster-link-1".into(),
            action: HaCheckAction::Warn,
            vms: vec![],
            detail: "no interface has address 10.0.0.5".into(),
        };
        let json = serde_json::to_value(&warn).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "ha-check", "check": "cluster-link-1", "action": "warn",
                                "detail": "no interface has address 10.0.0.5" })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), warn);

        let observe = TaskOp::HaCheckObserve {
            check: "rack".into(),
            would: HaCheckAction::Fence,
            branches: vec!["link(bond0) and pool(nas)".into()],
            leaves: vec!["link(bond0): failing".into(), "pool(nas): failing".into()],
            detail: "would power off the node".into(),
        };
        let json = serde_json::to_value(&observe).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "ha-check-observe", "check": "rack", "would": "fence",
                                "branches": ["link(bond0) and pool(nas)"],
                                "leaves": ["link(bond0): failing", "pool(nas): failing"],
                                "detail": "would power off the node" })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), observe);
        let op = TaskOp::BondDegraded {
            bond: "bond0".into(),
            ports: vec!["eno2: down".into(), "eno3: lacp_mismatch".into()],
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "bond-degraded", "bond": "bond0",
                                "ports": ["eno2: down", "eno3: lacp_mismatch"] })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
    }

    #[test]
    fn backup_ops_are_tagged_by_kind() {
        let backup = Uuid::now_v7();
        for (op, json) in [
            (
                TaskOp::VmBackup { backup },
                serde_json::json!({ "kind": "vm-backup", "backup": backup }),
            ),
            (
                TaskOp::BackupDelete,
                serde_json::json!({ "kind": "backup-delete" }),
            ),
            (
                TaskOp::BackupRestore {
                    backup,
                    name: "web-2".into(),
                    pool: "local".into(),
                    folder: None,
                    remap: None,
                },
                serde_json::json!({
                    "kind": "backup-restore",
                    "backup": backup,
                    "name": "web-2",
                    "pool": "local"
                }),
            ),
            (
                TaskOp::BackupReplicate {
                    remote: "dr".into(),
                    pool: "backups".into(),
                },
                serde_json::json!({
                    "kind": "backup-replicate",
                    "remote": "dr",
                    "pool": "backups"
                }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        }
    }

    #[test]
    fn vm_import_ops_are_tagged_by_kind() {
        let import = Uuid::now_v7();
        let run: ImportRun = serde_json::from_value(serde_json::json!({
            "name": "web01",
            "pool": "local",
            "networks": { "VM Network": "lan" }
        }))
        .unwrap();
        for (op, json) in [
            (
                TaskOp::VmImport { import, run },
                serde_json::json!({
                    "kind": "vm-import",
                    "import": import,
                    "run": {
                        "name": "web01",
                        "pool": "local",
                        "networks": { "VM Network": "lan" },
                        "disk_bus": null,
                        "nic_model": null,
                        "firmware": null,
                        "sockets": null,
                        "cores": null,
                        "memory_mib": null,
                        "keep_macs": true
                    }
                }),
            ),
            (
                TaskOp::VmImportDelete,
                serde_json::json!({ "kind": "vm-import-delete" }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        }
    }

    #[test]
    fn node_update_check_op_is_tagged_by_kind() {
        let json = serde_json::json!({ "kind": "node-update-check" });
        assert_eq!(serde_json::to_value(TaskOp::NodeUpdateCheck).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::NodeUpdateCheck
        );
    }

    #[test]
    fn node_cpu_probe_op_is_tagged_by_kind() {
        let json = serde_json::json!({ "kind": "node-cpu-probe" });
        assert_eq!(serde_json::to_value(TaskOp::NodeCpuProbe).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::NodeCpuProbe
        );
    }

    #[test]
    fn node_upgrade_op_is_tagged_by_kind() {
        let json = serde_json::json!({ "kind": "node-upgrade" });
        assert_eq!(serde_json::to_value(TaskOp::NodeUpgrade).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::NodeUpgrade
        );
    }

    #[test]
    fn node_drain_op_is_tagged_by_kind() {
        let json = serde_json::json!({ "kind": "node-drain" });
        assert_eq!(serde_json::to_value(TaskOp::NodeDrain).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::NodeDrain
        );
    }

    #[test]
    fn vm_hotplug_op_is_tagged_by_kind() {
        let json = serde_json::json!({ "kind": "vm-hotplug" });
        assert_eq!(serde_json::to_value(TaskOp::VmHotplug).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::VmHotplug
        );
    }

    /// Ceph Task 여섯 가지. OSD 더하기의 `wipe`는 false면 쓰지 않는다.
    #[test]
    fn ceph_ops_are_tagged_by_kind() {
        let s3 = crate::s3::CephS3 {
            host: "s3.example.com".into(),
            addresses: Vec::new(),
            port: 443,
            certificate: None,
        };
        for (op, json) in [
            (TaskOp::CephInit, serde_json::json!({ "kind": "ceph-init" })),
            (
                TaskOp::CephMonAdd,
                serde_json::json!({ "kind": "ceph-mon-add" }),
            ),
            (
                TaskOp::CephMgrAdd,
                serde_json::json!({ "kind": "ceph-mgr-add" }),
            ),
            (
                TaskOp::CephOsdAdd {
                    device: "/dev/sdb".into(),
                    wipe: false,
                },
                serde_json::json!({ "kind": "ceph-osd-add", "device": "/dev/sdb" }),
            ),
            (
                TaskOp::CephOsdAdd {
                    device: "/dev/disk/by-id/wwn-0x5000c500a1b2c3d4".into(),
                    wipe: true,
                },
                serde_json::json!({ "kind": "ceph-osd-add",
                                    "device": "/dev/disk/by-id/wwn-0x5000c500a1b2c3d4",
                                    "wipe": true }),
            ),
            (
                TaskOp::CephPoolCreate {
                    name: "vmpool".into(),
                    pool: "rbd-vm".into(),
                    size: 3,
                    policy: None,
                },
                serde_json::json!({ "kind": "ceph-pool-create", "name": "vmpool",
                                    "pool": "rbd-vm", "size": 3 }),
            ),
            (
                TaskOp::CephPoolCreate {
                    name: "ec".into(),
                    pool: "ec".into(),
                    size: 2,
                    policy: Some(crate::ceph::CephPoolPolicy {
                        ec: Some(crate::ceph::CephEc { k: 2, m: 1 }),
                        device_class: Some("ssd".into()),
                        failure_domain: crate::ceph::CephFailureDomain::Osd,
                    }),
                },
                serde_json::json!({ "kind": "ceph-pool-create", "name": "ec", "pool": "ec",
                                    "size": 2, "policy": { "ec": { "k": 2, "m": 1 },
                                    "device_class": "ssd", "failure_domain": "osd" } }),
            ),
            (
                TaskOp::CephClientInstall,
                serde_json::json!({ "kind": "ceph-client-install" }),
            ),
            (
                TaskOp::CephOsdRemove { id: 3, zap: false },
                serde_json::json!({ "kind": "ceph-osd-remove", "id": 3 }),
            ),
            (
                TaskOp::CephOsdRemove { id: 3, zap: true },
                serde_json::json!({ "kind": "ceph-osd-remove", "id": 3, "zap": true }),
            ),
            (
                TaskOp::CephOsdReplace {
                    id: 3,
                    device: "/dev/sdc".into(),
                    wipe: true,
                },
                serde_json::json!({ "kind": "ceph-osd-replace", "id": 3, "device": "/dev/sdc",
                                    "wipe": true }),
            ),
            (
                TaskOp::CephMonRemove,
                serde_json::json!({ "kind": "ceph-mon-remove" }),
            ),
            (
                TaskOp::CephMgrRemove,
                serde_json::json!({ "kind": "ceph-mgr-remove" }),
            ),
            (
                TaskOp::CephRollingRestart { upgrade: false },
                serde_json::json!({ "kind": "ceph-rolling-restart" }),
            ),
            (
                TaskOp::CephNodeRestart {
                    daemons: vec![crate::ceph::CephDaemon::Mon, crate::ceph::CephDaemon::Osd],
                    upgrade: true,
                },
                serde_json::json!({ "kind": "ceph-node-restart", "daemons": ["mon", "osd"],
                                    "upgrade": true }),
            ),
            (
                TaskOp::CephPoolChange {
                    pool: "vms".into(),
                    change: crate::ceph::CephPoolChange {
                        size: Some(3),
                        min_size: Some(2),
                        placement: Some(crate::ceph::CephPlacement {
                            device_class: Some("ssd".into()),
                            failure_domain: crate::ceph::CephFailureDomain::Host,
                        }),
                    },
                },
                serde_json::json!({ "kind": "ceph-pool-change", "pool": "vms",
                                    "change": { "size": 3, "min_size": 2,
                                                "placement": { "device_class": "ssd" } } }),
            ),
            (
                TaskOp::CephCrushSync {
                    moves: vec![crate::ceph::CephCrushMove {
                        host: "node1".into(),
                        place: crate::ceph::CephCrushPlace {
                            rack: Some("r1".into()),
                            ..Default::default()
                        },
                    }],
                },
                serde_json::json!({ "kind": "ceph-crush-sync",
                                    "moves": [{ "host": "node1", "place": { "rack": "r1" } }] }),
            ),
            (
                TaskOp::CephKeyRotate { generation: 2 },
                serde_json::json!({ "kind": "ceph-key-rotate", "generation": 2 }),
            ),
            (
                TaskOp::CephKeyRevoke { force: false },
                serde_json::json!({ "kind": "ceph-key-revoke" }),
            ),
            (
                TaskOp::CephMdsAdd,
                serde_json::json!({ "kind": "ceph-mds-add" }),
            ),
            (
                TaskOp::CephMdsRemove,
                serde_json::json!({ "kind": "ceph-mds-remove" }),
            ),
            (
                TaskOp::CephFsCreate {
                    name: "files".into(),
                    size: 3,
                    policy: Default::default(),
                    mds: Vec::new(),
                },
                serde_json::json!({ "kind": "ceph-fs-create", "name": "files", "size": 3 }),
            ),
            (
                TaskOp::CephFsCreate {
                    name: "files".into(),
                    size: 2,
                    policy: crate::ceph::CephPoolPolicy {
                        device_class: Some("ssd".into()),
                        ..Default::default()
                    },
                    mds: vec![Uuid::nil()],
                },
                serde_json::json!({ "kind": "ceph-fs-create", "name": "files", "size": 2,
                                    "policy": { "device_class": "ssd" }, "mds": [Uuid::nil()] }),
            ),
            (
                TaskOp::CephRgwAdd,
                serde_json::json!({ "kind": "ceph-rgw-add" }),
            ),
            (
                TaskOp::CephRgwRemove,
                serde_json::json!({ "kind": "ceph-rgw-remove" }),
            ),
            (
                TaskOp::CephS3Enable {
                    s3: s3.clone(),
                    size: 3,
                    policy: Default::default(),
                    nodes: vec![Uuid::nil()],
                },
                serde_json::json!({ "kind": "ceph-s3-enable",
                                    "s3": { "host": "s3.example.com", "port": 443 },
                                    "size": 3, "nodes": [Uuid::nil()] }),
            ),
            (
                TaskOp::CephS3Set { s3 },
                serde_json::json!({ "kind": "ceph-s3-set",
                                    "s3": { "host": "s3.example.com", "port": 443 } }),
            ),
            (
                TaskOp::CephS3Disable,
                serde_json::json!({ "kind": "ceph-s3-disable" }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
            assert!(op.is_ceph(), "{op:?}");
        }
        assert!(!TaskOp::VmHotplug.is_ceph());
        // 계획 194: MDS를 다시 켜는 걸음은 옛 노드가 풀지 못한다.
        let restart = |daemon| TaskOp::CephNodeRestart {
            daemons: vec![daemon],
            upgrade: false,
        };
        assert!(restart(crate::ceph::CephDaemon::Mds).needs_ceph_fs());
        assert!(!restart(crate::ceph::CephDaemon::Osd).needs_ceph_fs());
        assert!(TaskOp::CephMdsAdd.needs_ceph_fs() && !TaskOp::CephMgrAdd.needs_ceph_fs());
        // 계획 195: 게이트웨이의 Task와 게이트웨이를 다시 켜는 걸음도 그렇다.
        assert!(restart(crate::ceph::CephDaemon::Rgw).needs_ceph_s3());
        assert!(!restart(crate::ceph::CephDaemon::Mds).needs_ceph_s3());
        assert!(TaskOp::CephRgwAdd.needs_ceph_s3() && !TaskOp::CephMdsAdd.needs_ceph_s3());
        assert!(!TaskOp::NodeUpgrade.is_ceph());
        // 계획 131-2: 랙·줄·방 장애 영역은 옛 노드가 풀지 못한다.
        let change = |domain| TaskOp::CephPoolChange {
            pool: "vms".into(),
            change: crate::ceph::CephPoolChange {
                placement: Some(crate::ceph::CephPlacement {
                    device_class: None,
                    failure_domain: domain,
                }),
                ..Default::default()
            },
        };
        assert!(change(crate::ceph::CephFailureDomain::Rack).needs_ceph_crush_topology());
        assert!(!change(crate::ceph::CephFailureDomain::Osd).needs_ceph_crush_topology());
        assert!(TaskOp::CephCrushSync { moves: vec![] }.needs_ceph_crush_topology());
    }

    /// SDN Task 네 가지(계획 65). `sdn-init`의 주소는 없으면 쓰지 않는다.
    #[test]
    fn sdn_ops_are_tagged_by_kind() {
        for (op, json) in [
            (
                TaskOp::SdnInit { address: None },
                serde_json::json!({ "kind": "sdn-init" }),
            ),
            (
                TaskOp::SdnInit {
                    address: Some("10.0.0.1".parse().unwrap()),
                },
                serde_json::json!({ "kind": "sdn-init", "address": "10.0.0.1" }),
            ),
            (
                TaskOp::SdnCentralAdd,
                serde_json::json!({ "kind": "sdn-central-add" }),
            ),
            (
                TaskOp::SdnCentralRemove,
                serde_json::json!({ "kind": "sdn-central-remove" }),
            ),
            (
                TaskOp::SdnCentralRebuild,
                serde_json::json!({ "kind": "sdn-central-rebuild" }),
            ),
            (
                TaskOp::SdnChassisInstall,
                serde_json::json!({ "kind": "sdn-chassis-install" }),
            ),
            (
                TaskOp::SdnCentralKick {
                    node: Uuid::nil(),
                    address: "10.0.0.9".parse().unwrap(),
                },
                serde_json::json!({
                    "kind": "sdn-central-kick",
                    "node": "00000000-0000-0000-0000-000000000000",
                    "address": "10.0.0.9"
                }),
            ),
            (
                TaskOp::SdnLockdown { enabled: true },
                serde_json::json!({ "kind": "sdn-lockdown", "enabled": true }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
            assert!(op.is_sdn(), "{op:?}");
            assert!(!op.is_ceph(), "{op:?}");
        }
        assert!(!TaskOp::CephInit.is_sdn());
        assert!(!TaskOp::VmHotplug.is_sdn());
    }

    /// 옮기기 Task(계획 67 §9): 빈 VM 목록·라우터는 쓰지 않는다.
    #[test]
    fn network_migrate_op_round_trips() {
        use crate::network_migration::MigrationStep;
        let vm = Uuid::from_u128(7);
        for (op, json) in [
            (
                TaskOp::NetworkMigrate {
                    step: MigrationStep::Start,
                    vms: vec![],
                    router: None,
                },
                serde_json::json!({ "kind": "network-migrate", "step": "start" }),
            ),
            (
                TaskOp::NetworkMigrate {
                    step: MigrationStep::Rollback,
                    vms: vec![vm],
                    router: None,
                },
                serde_json::json!({ "kind": "network-migrate", "step": "rollback", "vms": [vm] }),
            ),
            (
                TaskOp::NetworkMigrate {
                    step: MigrationStep::Finish,
                    vms: vec![],
                    router: Some("r1".into()),
                },
                serde_json::json!({ "kind": "network-migrate", "step": "finish", "router": "r1" }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
            assert!(op.needs_sdn_services() && !op.is_sdn(), "{op:?}");
        }
    }

    #[test]
    fn vm_replicate_op_is_tagged_by_kind() {
        let node = Uuid::now_v7();
        let json = serde_json::json!({ "kind": "vm-replicate", "node": node });
        assert_eq!(
            serde_json::to_value(TaskOp::VmReplicate { node }).unwrap(),
            json
        );
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::VmReplicate { node }
        );
    }

    #[test]
    fn new_task_is_pending() {
        assert_eq!(TaskStatus::default().state, TaskState::Pending);
        assert!(!TaskState::Running.is_finished());
        assert!(TaskState::Failed.is_finished());
    }

    #[test]
    fn state_backup_round_trips_and_needs_its_feature() {
        let json = serde_json::to_value(TaskOp::StateBackup).unwrap();
        assert_eq!(json, serde_json::json!({ "kind": "state-backup" }));
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::StateBackup
        );
        assert!(TaskOp::StateBackup.needs_state_backup());
        assert!(!TaskOp::VmDecrypt.needs_state_backup());
    }

    #[test]
    fn san_prepare_round_trips_and_needs_its_feature() {
        let json = serde_json::json!({ "kind": "san-prepare", "host_id": 3 });
        let op: TaskOp = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(op, TaskOp::SanPrepare { host_id: 3 });
        assert_eq!(serde_json::to_value(&op).unwrap(), json);
        assert!(op.needs_san_connect() && !TaskOp::StateBackup.needs_san_connect());
        let json =
            serde_json::json!({ "kind": "san-volume-group-create", "wwid": "naa.1", "vg": "san" });
        let op: TaskOp = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&op).unwrap(), json);
        assert!(op.needs_san_connect() && !op.needs_fc_san());
        for json in [
            serde_json::json!({ "kind": "san-volume-group-grow" }),
            serde_json::json!({ "kind": "san-volume-group-extend", "wwid": "naa.1" }),
        ] {
            let op: TaskOp = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert!(op.needs_fc_san());
        }
    }

    #[test]
    fn guest_agent_update_round_trips_and_needs_its_feature() {
        let json = serde_json::to_value(TaskOp::VmGuestAgentUpdate).unwrap();
        assert_eq!(json, serde_json::json!({ "kind": "vm-guest-agent-update" }));
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::VmGuestAgentUpdate
        );
        assert!(TaskOp::VmGuestAgentUpdate.needs_guest_agent_update());
        assert!(TaskOp::VmTemplateTools.needs_guest_tools_inject());
        assert_eq!(
            serde_json::to_value(TaskOp::VmTemplateTools).unwrap()["kind"],
            "vm-template-tools"
        );
        assert!(!TaskOp::VmUntemplate.needs_guest_tools_inject());
        assert!(!TaskOp::VmDecrypt.needs_guest_agent_update());
    }

    #[test]
    fn firmware_reset_round_trips_and_needs_vtpm() {
        let op = TaskOp::VmFirmwareReset {
            uefi_vars: true,
            tpm: false,
            secure_boot: None,
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "vm-firmware-reset", "uefi_vars": true, "tpm": false })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
        let tpm_only: TaskOp =
            serde_json::from_value(serde_json::json!({ "kind": "vm-firmware-reset", "tpm": true }))
                .unwrap();
        assert_eq!(
            tpm_only,
            TaskOp::VmFirmwareReset {
                uefi_vars: false,
                tpm: true,
                secure_boot: None,
            }
        );
        let sb = TaskOp::VmFirmwareReset {
            uefi_vars: true,
            tpm: false,
            secure_boot: Some(true),
        };
        assert_eq!(
            serde_json::to_value(&sb).unwrap()["secure_boot"],
            serde_json::json!(true)
        );
        assert!(op.needs_vtpm());
        assert!(!op.needs_templates());
        assert!(!TaskOp::VmUntemplate.needs_vtpm());
        assert!(!TaskOp::VolumeDelete.needs_vtpm());
    }

    #[test]
    fn plain_clone_and_download_stay_byte_identical_and_need_no_templates() {
        // 계획 57이 만든 모양 그대로 읽고 쓴다.
        for old in [
            r#"{"kind":"vm-clone","name":"web-02","snapshot":null,"pool":null}"#,
            r#"{"kind":"volume-download","url":"https://x/a.iso","sha256":"ab","source_format":"raw"}"#,
        ] {
            let op: TaskOp = serde_json::from_str(old).unwrap();
            assert_eq!(serde_json::to_string(&op).unwrap(), old);
            assert!(!op.needs_templates());
        }
        assert!(!TaskOp::VolumeDelete.needs_templates());
    }

    #[test]
    fn auto_snapshot_clone_round_trips_and_needs_its_feature() {
        let op = |auto_snapshot| TaskOp::VmClone {
            name: "web-2".into(),
            snapshot: None,
            pool: None,
            linked: None,
            overrides: None,
            auto_snapshot,
            more: Vec::new(),
        };
        let json = serde_json::to_value(op(true)).unwrap();
        assert_eq!(json["auto_snapshot"], true);
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op(true));
        assert!(op(true).needs_clone_snapshot());
        // 옛 노드가 읽는 모양 그대로다.
        let old = serde_json::to_value(op(false)).unwrap();
        assert!(old.get("auto_snapshot").is_none());
        assert!(!op(false).needs_clone_snapshot());
        assert!(old.get("more").is_none());
        assert!(!op(false).needs_clone_many());
        let mut many = op(true);
        if let TaskOp::VmClone { more, .. } = &mut many {
            more.push("web-3".into());
        }
        let json = serde_json::to_value(&many).unwrap();
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), many);
        assert!(many.needs_clone_many());
    }

    #[test]
    fn template_fields_round_trip_and_need_templates() {
        let clone = TaskOp::VmClone {
            name: "web-1".into(),
            snapshot: None,
            pool: None,
            linked: Some(true),
            overrides: Some(Box::new(CloneOverrides {
                vcpus: Some(4),
                start: true,
                ..CloneOverrides::default()
            })),
            auto_snapshot: false,
            more: Vec::new(),
        };
        let json = serde_json::to_value(&clone).unwrap();
        assert_eq!(json["linked"], true);
        assert_eq!(
            json["overrides"],
            serde_json::json!({ "vcpus": 4, "start": true })
        );
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), clone);
        assert!(clone.needs_templates());
        let full = TaskOp::VmClone {
            name: "web-1".into(),
            snapshot: None,
            pool: None,
            linked: Some(false),
            overrides: None,
            auto_snapshot: false,
            more: Vec::new(),
        };
        assert!(full.needs_templates());

        let download = TaskOp::VolumeDownload {
            url: "https://x/a.qcow2".into(),
            sha256: None,
            source_format: SourceFormat::Qcow2,
            sha512: None,
            checksum_url: Some("https://x/SHA256SUMS".into()),
            template: Some(Box::new(
                serde_json::from_value(serde_json::json!({ "name": "t", "network": "lan" }))
                    .unwrap(),
            )),
        };
        let json = serde_json::to_value(&download).unwrap();
        assert_eq!(json["checksum_url"], "https://x/SHA256SUMS");
        assert_eq!(json["template"]["name"], "t");
        assert!(json.get("sha512").is_none());
        assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), download);
        assert!(download.needs_templates());
        let sha512 = TaskOp::VolumeDownload {
            url: "https://x/a.qcow2".into(),
            sha256: None,
            source_format: SourceFormat::Qcow2,
            sha512: Some("cd".repeat(64)),
            checksum_url: None,
            template: None,
        };
        assert!(sha512.needs_templates());

        // 계획 88-3: 볼륨 스냅샷 Task
        let source = Uuid::now_v7();
        for (op, json) in [
            (
                TaskOp::VolumeSnapshot,
                serde_json::json!({ "kind": "volume-snapshot" }),
            ),
            (
                TaskOp::VolumeSnapshotDelete,
                serde_json::json!({ "kind": "volume-snapshot-delete" }),
            ),
            (
                TaskOp::VolumeCopy {
                    source,
                    snapshot: None,
                },
                serde_json::json!({ "kind": "volume-copy", "source": source }),
            ),
            (
                TaskOp::VolumeCopy {
                    source,
                    snapshot: Some(source),
                },
                serde_json::json!({ "kind": "volume-copy", "source": source, "snapshot": source }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
            assert!(op.needs_volume_snapshots() && !op.needs_templates());
        }
        assert!(!TaskOp::VolumeCreate.needs_volume_snapshots());

        // 계획 89-6: 흐름 제안 셈 Task
        let json = serde_json::json!({ "kind": "flow-suggest" });
        assert_eq!(serde_json::to_value(TaskOp::FlowSuggest).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::FlowSuggest
        );
        assert!(TaskOp::FlowSuggest.needs_flow_suggestions());
        assert!(!TaskOp::VolumeSnapshot.needs_flow_suggestions());
        // 계획 89-7: 흐름 제안 적용 Task
        let json = serde_json::json!({ "kind": "flow-suggestion-apply" });
        assert_eq!(
            serde_json::to_value(TaskOp::FlowSuggestionApply).unwrap(),
            json
        );
        assert_eq!(
            serde_json::from_value::<TaskOp>(json).unwrap(),
            TaskOp::FlowSuggestionApply
        );
        assert!(TaskOp::FlowSuggestionApply.needs_flow_suggestions());

        // 계획 190: 스냅샷 공간 회수
        let json = serde_json::json!({ "kind": "volume-reclaim", "auto": true });
        let op = TaskOp::VolumeReclaim { auto: true };
        assert_eq!(serde_json::to_value(&op).unwrap(), json);
        assert!(op.needs_volume_reclaim() && !TaskOp::VolumeFlatten.needs_volume_reclaim());
        assert_eq!(
            serde_json::from_value::<TaskOp>(serde_json::json!({ "kind": "volume-reclaim" }))
                .unwrap(),
            TaskOp::VolumeReclaim { auto: false }
        );

        for (op, kind) in [
            (TaskOp::VolumeFlatten, "volume-flatten"),
            (TaskOp::VmUntemplate, "vm-untemplate"),
        ] {
            let json = serde_json::to_value(&op).unwrap();
            assert_eq!(json, serde_json::json!({ "kind": kind }));
            assert_eq!(serde_json::from_value::<TaskOp>(json).unwrap(), op);
            assert!(op.needs_templates());
        }
    }
}
