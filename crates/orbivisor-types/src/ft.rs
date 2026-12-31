//! 무중단 이중화(FT, 계획 177): 두 노드에서 같은 VM을 함께 돌리고(QEMU COLO), 한쪽을 잃으면 남은 쪽이 재부팅 없이 이어 간다. 누가
//! 이어 가는지는 [`step`]을 거쳐 `status.ft`에 리비전 확인으로 쓰는 기록 하나로 정한다. 쓰지 못한 쪽은 이어 가지 않는다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::task::TaskOp;
use crate::vm::VmSpec;

/// FT VM의 vCPU·디스크·NIC 한도
pub const MAX_FT_VCPUS: u32 = 4;
pub const MAX_FT_DISKS: usize = 4;
pub const MAX_FT_NICS: usize = 4;
/// 한 노드에서 도는 FT 손님(주와 보조를 함께 셈)
pub const MAX_FT_GUESTS: usize = 4;

/// 무중단 이중화 설정
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VmFt {
    /// 보조를 돌릴 노드. 없으면 고른다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub secondary_node: Option<Uuid>,
    /// 보조의 디스크를 둘 풀. 없으면 원본과 같은 이름의 풀
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub pool: Option<Uuid>,
}

/// 이중화의 기록(`VmStatus.ft`). [`step`]을 거쳐서만 바꾼다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FtStatus {
    /// 회차. 이중화를 시작할 때와 한쪽이 혼자 이어 갈 때 늘고 줄지 않는다.
    pub epoch: u64,
    pub state: FtState,
    /// VM을 돌리는(밖으로 말하는) 노드
    pub primary: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub secondary: Option<Uuid>,
    /// 보조 노드의 볼륨(`spec.disks` 순). 넘어가면 진 쪽의 디스크가 다음 보조의 것이 된다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub replicas: Vec<Uuid>,
    /// 보조였다가 이긴 노드에 아직 합치지 않은 쓰기가 있다. 합치기 전에는 VM을 켜지도 다시 이중화하지도 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub overlay: Option<FtOverlay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_failover: Option<FtFailover>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FtState {
    /// 한 노드에서만 돈다.
    Unprotected { reason: FtReason },
    /// 디스크와 메모리를 보조로 옮기는 중. 아직 보호되지 않는다.
    Seeding,
    /// 어느 쪽을 잃어도 이어진다.
    Protected,
    /// 상대를 잃고 `node`가 혼자 이어 간다.
    Solo { node: Uuid, reason: FtReason },
    /// 풀었다. `task`가 있으면 그 Task가 끝날 때까지고, 없으면 사용자가 다시 켤 때까지다.
    Paused {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false))]
        task: Option<Uuid>,
    },
}

/// 보호되지 않는 까닭
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "code", rename_all = "kebab-case")]
pub enum FtReason {
    /// 아직 시작하지 않았다.
    Waiting,
    /// 상대 노드의 심장 박동이 끊겼다.
    PeerLost,
    /// 박동은 이어지는데 두 QEMU의 이중화가 끊겼다(망, 상대 QEMU의 종료, 보조의 디스크 오류).
    LinkLost,
    /// VM을 끄려고 풀었다.
    Stopped,
    /// 두 쪽이 다 꺼져 이 노드의 디스크로 다시 켰다.
    Restarted,
    /// 보조 노드에 덧씌움을 둘 자리가 없다.
    NoRoom,
    /// 보조의 손님이 나아가지 않는다.
    GuestStalled,
    /// 보조 노드를 비우려고 풀었다.
    Drained,
    Failed {
        message: String,
    },
}

impl std::fmt::Display for FtReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FtReason::Waiting => "not started yet",
            FtReason::PeerLost => "the other node stopped answering",
            FtReason::LinkLost => "the two copies of the VM lost each other",
            FtReason::Stopped => "the VM is being stopped",
            FtReason::Restarted => "the VM was restarted on this node after both copies stopped",
            FtReason::NoRoom => "the other node has no room for the standby of the VM",
            FtReason::GuestStalled => "the standby of the VM does not make progress",
            FtReason::Drained => "the other node is being drained",
            FtReason::Failed { message } => message,
        })
    }
}

impl FtReason {
    pub fn failed(message: impl ToString) -> Self {
        FtReason::Failed {
            message: message.to_string(),
        }
    }
}

/// 합칠 것이 남은 노드와 그 볼륨
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FtOverlay {
    pub node: Uuid,
    pub disks: Vec<Uuid>,
}

/// 마지막으로 넘어간 일
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FtFailover {
    /// 유닉스 ms
    pub at: u64,
    pub from: Uuid,
    pub to: Uuid,
    /// 상대에게서 마지막으로 들은 때부터 이어 가기로 기록하기까지
    pub took_ms: u64,
    /// 유지보수 중인 노드에서 넘어왔다(노드 비우기, 업그레이드). 장애가 아니므로 경보하지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub planned: bool,
}

/// 노드가 FT VM을 돌릴 수 있는지(`NodeStatus.ft`)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeFt {
    pub ready: bool,
    /// 돌릴 수 없는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reason: Option<String>,
    /// FT용 QEMU의 판. 두 노드가 같아야 한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub qemu: Option<String>,
    /// 하드웨어 가상화 없이 돌리게 설정한 시험용 노드
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub emulated: bool,
}

/// 기록을 바꾸는 일
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FtEvent {
    /// 이중화를 시작한다. `replicas`는 보조 노드의 볼륨(`spec.disks` 순)
    Seed {
        secondary: Uuid,
        replicas: Vec<Uuid>,
    },
    /// 첫 체크포인트가 끝났고 보조의 손님이 나아간다.
    Protect,
    /// `node`가 혼자 이어 가겠다. `disks`는 지금 `spec.disks`의 볼륨: 보조가 이기면 이것이 다음 보조의 디스크가 된다.
    Claim {
        node: Uuid,
        disks: Vec<Uuid>,
        reason: FtReason,
    },
    /// 덧씌움을 다 합쳤다.
    Merged,
    Fail(FtReason),
    /// 푼다. Task가 풀 때는 자기 id를 적는다.
    Pause {
        task: Option<Uuid>,
    },
    /// `task`가 푼 것을(없으면 사용자가 푼 것을) 되돌린다.
    Resume {
        task: Option<Uuid>,
    },
    /// HA나 관리자가 VM을 옮긴 노드가 자기를 주로 적는다. 부르는 쪽이 `spec.node`를 확인한다.
    Rehome,
    /// 이중화를 껐다. 푼 뒤에만 되고, 회차는 남긴다: 0부터 다시 세면 늦게 돌아온 노드가 옛 회차의 보조를 가리지 못한다.
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FtRefusal {
    #[error("the record moved on to epoch {current}")]
    Stale { current: u64 },
    #[error("the guest is not protected, so no node may take over")]
    NotProtected,
    #[error("this node may not record that")]
    NotYours,
    #[error("the last failover is not merged into the disk yet")]
    MergePending,
    #[error("not possible in the current state")]
    WrongState,
}

impl FtStatus {
    /// 아직 이중화하지 않은 첫 기록
    pub fn new(primary: Uuid) -> Self {
        Self {
            epoch: 0,
            state: FtState::Unprotected {
                reason: FtReason::Waiting,
            },
            primary,
            secondary: None,
            replicas: Vec::new(),
            overlay: None,
            last_failover: None,
        }
    }

    /// VM을 돌릴 노드를 이 기록이 정하는 중인지: 두 노드가 함께 돌리거나, 막 이긴 노드에 합칠 것이 남았다. 아니면 `spec.node`가 정한다.
    pub fn decides(&self) -> bool {
        self.state == FtState::Protected || self.overlay.is_some()
    }

    /// `spec.node`가 `node`인 VM의 주인. 주인이 아닌 노드는 VM의 상태도 전원도 쓰지 않는다.
    pub fn owner(&self, node: Option<Uuid>) -> Option<Uuid> {
        match self.decides() {
            true => Some(self.primary),
            false => node,
        }
    }
}

/// `by`가 `epoch`의 기록을 보고 하려는 일의 다음 기록. 부르는 쪽이 읽은 리비전으로만 써야 한다. `last_failover`는 바꾸지 않는다(시각을
/// 아는 쪽이 채운다).
pub fn step(cur: &FtStatus, by: Uuid, epoch: u64, ev: &FtEvent) -> Result<FtStatus, FtRefusal> {
    if epoch != cur.epoch {
        return Err(FtRefusal::Stale { current: cur.epoch });
    }
    let mut next = cur.clone();
    if let FtEvent::Claim {
        node,
        disks,
        reason,
    } = ev
    {
        if *node != by || (by != cur.primary && cur.secondary != Some(by)) {
            return Err(FtRefusal::NotYours);
        }
        if cur.state != FtState::Protected {
            return Err(FtRefusal::NotProtected);
        }
        next.epoch += 1;
        next.state = FtState::Solo {
            node: by,
            reason: reason.clone(),
        };
        if by != cur.primary {
            next.primary = by;
            next.secondary = Some(cur.primary);
            next.overlay = (!cur.replicas.is_empty()).then(|| FtOverlay {
                node: by,
                disks: cur.replicas.clone(),
            });
            next.replicas = disks.clone();
        }
        return Ok(next);
    }
    if *ev == FtEvent::Rehome {
        if by == cur.primary {
            return Err(FtRefusal::WrongState);
        }
        if cur.overlay.is_some() {
            return Err(FtRefusal::MergePending);
        }
        match cur.state {
            // 살아남은 쪽이 이겨야 한다. 옮겨서 켜면 두 벌이 된다.
            FtState::Protected => return Err(FtRefusal::WrongState),
            // 푼 것은 옮겨도 푼 것이다.
            FtState::Paused { .. } => {}
            FtState::Unprotected { .. } | FtState::Seeding | FtState::Solo { .. } => {
                next.state = FtState::Unprotected {
                    reason: FtReason::Waiting,
                }
            }
        }
        next.epoch += 1;
        next.primary = by;
        next.secondary = None;
        return Ok(next);
    }
    if by != cur.primary {
        return Err(FtRefusal::NotYours);
    }
    match (&cur.state, ev) {
        (
            FtState::Unprotected { .. } | FtState::Solo { .. },
            FtEvent::Seed {
                secondary,
                replicas,
            },
        ) => {
            if *secondary == by {
                return Err(FtRefusal::NotYours);
            }
            if cur.overlay.is_some() {
                return Err(FtRefusal::MergePending);
            }
            next.epoch += 1;
            next.state = FtState::Seeding;
            next.secondary = Some(*secondary);
            next.replicas = replicas.clone();
        }
        (FtState::Seeding, FtEvent::Protect) => next.state = FtState::Protected,
        (FtState::Paused { task: None }, FtEvent::Off) => {
            if cur.overlay.is_some() {
                return Err(FtRefusal::MergePending);
            }
            next = FtStatus {
                epoch: cur.epoch,
                last_failover: cur.last_failover.clone(),
                ..FtStatus::new(by)
            };
        }
        (_, FtEvent::Merged) if cur.overlay.is_some() => next.overlay = None,
        (
            FtState::Unprotected { .. } | FtState::Seeding | FtState::Solo { .. },
            FtEvent::Fail(reason),
        ) => {
            next.state = FtState::Unprotected {
                reason: reason.clone(),
            }
        }
        // 그 사이 사용자가 풀었으면 Task가 끝나도 풀린 채로 둔다.
        (FtState::Paused { task: by }, FtEvent::Resume { task }) if by == task => {
            next.state = FtState::Unprotected {
                reason: FtReason::Waiting,
            }
        }
        (FtState::Paused { task: None }, FtEvent::Pause { .. }) => {
            return Err(FtRefusal::WrongState);
        }
        (_, FtEvent::Pause { task }) => next.state = FtState::Paused { task: *task },
        _ => return Err(FtRefusal::WrongState),
    }
    Ok(next)
}

/// FT VM(이나 그 디스크)에 Task를 만들어도 되는지
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtRule {
    Allowed,
    /// Task가 이중화를 풀고 하고, 끝나면 다시 이중화한다
    PausesFirst,
    /// 이중화를 꺼야
    Refused,
}

/// 새 작업을 더하면 여기서 정하기 전에는 컴파일되지 않는다. 디스크·장치·노드를 바꾸거나 디스크의 한 시점을 잡는 것은 두 노드가 함께 하지 못한다.
pub fn ft_allows(op: &TaskOp) -> FtRule {
    match op {
        TaskOp::VmBackup { .. } => FtRule::PausesFirst,
        TaskOp::VmMigrate { .. }
        | TaskOp::VmReplicate { .. }
        | TaskOp::BackupApiSession { .. }
        | TaskOp::VmTemplateTools
        | TaskOp::VmFirmwareReset { .. }
        | TaskOp::VmEncrypt { .. }
        | TaskOp::VmDecrypt
        | TaskOp::VmExport { .. }
        | TaskOp::VmFleetMigrate { .. }
        | TaskOp::VmFleetMove { .. }
        | TaskOp::VmHotplug
        | TaskOp::VmMoveCold { .. }
        | TaskOp::VmClone { .. }
        | TaskOp::VmUntemplate
        | TaskOp::SnapshotCreate { .. }
        | TaskOp::SnapshotRevert { .. }
        | TaskOp::SnapshotDelete { .. }
        // 스냅샷과 패치 디스크를 붙이는 것이 이중화와 함께 되지 않는다.
        | TaskOp::VmOsPatchCheck { .. }
        | TaskOp::VmOsPatch { .. }
        | TaskOp::NetworkMigrate { .. }
        | TaskOp::VolumeResize { .. }
        | TaskOp::VolumeReclaim { .. }
        | TaskOp::VolumeMove { .. }
        | TaskOp::VolumeDelete
        | TaskOp::VolumeFlatten
        | TaskOp::VolumeSnapshot
        | TaskOp::VolumeSnapshotDelete
        | TaskOp::VolumeCopy { .. } => FtRule::Refused,
        TaskOp::BackupLiveRestore { .. }
        | TaskOp::FileRestoreToGuest { .. }
        | TaskOp::VmGuestAgentUpdate
        | TaskOp::VmFtProtect
        | TaskOp::VmFtDisable
        | TaskOp::VmFtTestFailover
        | TaskOp::VmStart
        | TaskOp::VmStop
        | TaskOp::VmForceStop
        | TaskOp::VmReboot
        | TaskOp::VmHaRecover { .. }
        | TaskOp::BackupRestore { .. }
        | TaskOp::ReplicaRecover { .. }
        | TaskOp::ContainerCreate { .. }
        | TaskOp::VolumeCreate
        | TaskOp::VolumeImport { .. }
        | TaskOp::VolumeImportPoolFile { .. }
        | TaskOp::VolumeDownload { .. }
        | TaskOp::BackupDelete
        | TaskOp::BackupReplicate { .. }
        | TaskOp::VmImport { .. }
        | TaskOp::VmImportDelete
        | TaskOp::NodeUpdateCheck
        | TaskOp::NodeUpgrade
        | TaskOp::NodeUpdatePrepare { .. }
        | TaskOp::NodePackageInstall { .. }
        | TaskOp::NodeRollbackCheck { .. }
        | TaskOp::NodeOsPatchCheck
        | TaskOp::NodeOsPatch { .. }
        | TaskOp::VmOsPatchMany { .. }
        | TaskOp::NodeRestart { .. }
        | TaskOp::SanPrepare { .. }
        | TaskOp::SanVolumeGroupCreate { .. }
        | TaskOp::SanVolumeGroupGrow
        | TaskOp::SanVolumeGroupExtend { .. }
        | TaskOp::NodeCpuProbe
        | TaskOp::NodeDrain
        | TaskOp::NodePowerOff { .. }
        | TaskOp::NodeLeaseLost { .. }
        | TaskOp::NodeStandby
        | TaskOp::NodeWake { .. }
        | TaskOp::HaCheck { .. }
        | TaskOp::HaCheckObserve { .. }
        | TaskOp::BondDegraded { .. }
        | TaskOp::CephInit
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
        | TaskOp::CephRgwAdd
        | TaskOp::CephRgwRemove
        | TaskOp::CephS3Enable { .. }
        | TaskOp::CephS3Set { .. }
        | TaskOp::CephS3Disable
        | TaskOp::ShareCreate
        | TaskOp::ShareUpdate
        | TaskOp::ShareDelete
        | TaskOp::ShareSnapshotCreate { .. }
        | TaskOp::ShareSnapshotDelete { .. }
        | TaskOp::BucketCreate
        | TaskOp::BucketApply
        | TaskOp::BucketDelete { .. }
        | TaskOp::CpuBaseline { .. }
        | TaskOp::SdnInit { .. }
        | TaskOp::SdnCentralAdd
        | TaskOp::SdnCentralRemove
        | TaskOp::SdnCentralKick { .. }
        | TaskOp::SdnCentralRebuild
        | TaskOp::SdnChassisInstall
        | TaskOp::SdnLockdown { .. }
        | TaskOp::BackupStoreInit
        | TaskOp::BackupStoreGc
        | TaskOp::BackupStoreVerify { .. }
        | TaskOp::BackupStoreScan
        | TaskOp::BackupStoreRecover { .. }
        | TaskOp::BackupConvert { .. }
        | TaskOp::BackupCopy { .. }
        | TaskOp::FileRestoreSession { .. }
        | TaskOp::VmwareSync { .. }
        | TaskOp::VmwareCutover
        | TaskOp::VmwareRevert
        | TaskOp::VmwareCleanup { .. }
        | TaskOp::VmExportDelete
        | TaskOp::Apply { .. }
        | TaskOp::AcmeOrder { .. }
        | TaskOp::FlowSuggest
        | TaskOp::FlowSuggestionApply
        | TaskOp::VmBatchCreate { .. }
        | TaskOp::StateBackup => FtRule::Allowed,
    }
}

impl crate::vm::VmStatus {
    /// 두 노드가 함께 돌리거나, 이긴 노드에 합칠 것이 남았다.
    pub fn ft_busy(&self) -> bool {
        self.ft.as_ref().is_some_and(|ft| {
            matches!(ft.state, FtState::Seeding | FtState::Protected) || ft.overlay.is_some()
        })
    }

    /// 이중화 기록이 누가 돌릴지 정하는 중인지([`FtStatus::decides`])
    pub fn ft_decides(&self) -> bool {
        self.ft.as_ref().is_some_and(FtStatus::decides)
    }

    /// 노드 `node`에서 이중화의 보조가 도는지(시작하는 중도)
    pub fn ft_pairs_on(&self, node: Uuid) -> bool {
        self.ft.as_ref().is_some_and(|ft| {
            matches!(ft.state, FtState::Seeding | FtState::Protected) && ft.secondary == Some(node)
        })
    }
}

impl VmSpec {
    /// FT와 함께 쓸 수 없는 칸(이름, 늘 이 순서). `ft`와 상관없이 센다. 볼륨만 암호화한 디스크는 스펙에 보이지 않아 API가 따로 본다.
    pub fn ft_conflicts(&self) -> Vec<&'static str> {
        let vcpus = self.cpu.max_vcpus.map_or(0, u32::from);
        [
            ("vcpus", self.cpu.vcpus().max(vcpus) <= MAX_FT_VCPUS),
            // 디스크가 없으면 이긴 노드에 합칠 것도 없어, 스펙이 따라오기 전에 옛 노드가 VM을 다시 켤 수 있다.
            ("no_disks", !self.disks.is_empty()),
            ("disks", self.disks.len() <= MAX_FT_DISKS),
            ("nics", self.nics.len() <= MAX_FT_NICS),
            // QEMU의 네트워크 필터는 큐가 여럿인 netdev에 붙지 않는다.
            (
                "nic_queues",
                self.nics.iter().all(|n| n.queues.unwrap_or(1) <= 1),
            ),
            // COLO는 IPv6를 비교하지 않고 내보낸다.
            (
                "ipv6",
                !self.nics.iter().flat_map(|n| &n.ips).any(|ip| ip.is_ipv6()),
            ),
            ("shared_disks", !self.disks.iter().any(|d| d.shared)),
            // 매체가 보조 노드에도 있다고 볼 수 없다.
            ("cdroms", self.cdroms.is_empty()),
            ("gpus", self.gpus.is_empty()),
            ("usb", self.usb.is_empty()),
            ("shares", self.shares.is_empty()),
            ("container", self.container.is_none()),
            // vTPM의 상태는 QEMU 밖에 있어 두 노드에서 갈라진다.
            ("tpm", !self.tpm),
            ("encryption", self.encryption.is_none()),
            ("hardened", !self.hardened),
            ("confidential", self.confidential.is_none()),
            ("template", !self.template),
            // 스냅샷과 복제본은 옛 주의 디스크에만 있어 넘어간 뒤에는 쓸 수 없다.
            ("snapshot_schedule", self.snapshot_schedule.is_none()),
            ("replication", self.replication.is_empty()),
        ]
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| name)
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: Uuid = Uuid::from_u128(1);
    const B: Uuid = Uuid::from_u128(2);
    const C: Uuid = Uuid::from_u128(3);
    const VOL: Uuid = Uuid::from_u128(9);
    const DISK: Uuid = Uuid::from_u128(8);
    const TASK: Uuid = Uuid::from_u128(7);
    const USER: FtState = FtState::Paused { task: None };

    fn seed(secondary: Uuid) -> FtEvent {
        FtEvent::Seed {
            secondary,
            replicas: vec![VOL],
        }
    }

    fn at(state: FtState) -> FtStatus {
        FtStatus {
            epoch: 5,
            state,
            secondary: Some(B),
            replicas: vec![VOL],
            ..FtStatus::new(A)
        }
    }

    fn solo(node: Uuid) -> FtState {
        FtState::Solo {
            node,
            reason: FtReason::PeerLost,
        }
    }

    fn unprotected(reason: FtReason) -> FtState {
        FtState::Unprotected { reason }
    }

    /// 상태 여섯과 사건 아홉의 모든 짝(주가 한다)
    #[test]
    fn every_state_and_event_pair() {
        use FtRefusal::{NotProtected, WrongState};
        let states = [
            unprotected(FtReason::Waiting),
            FtState::Seeding,
            FtState::Protected,
            solo(A),
            USER,
            FtState::Paused { task: Some(TASK) },
        ];
        let events = [
            seed(C),
            FtEvent::Protect,
            FtEvent::Claim {
                node: A,
                disks: vec![],
                reason: FtReason::PeerLost,
            },
            FtEvent::Merged,
            FtEvent::Fail(FtReason::NoRoom),
            FtEvent::Pause { task: None },
            FtEvent::Resume { task: None },
            FtEvent::Pause { task: Some(TASK) },
            FtEvent::Rehome,
        ];
        let failed = || Ok((5, unprotected(FtReason::NoRoom)));
        let seeded = || Ok((6, FtState::Seeding));
        let paused = || Ok((5, USER));
        let by_task = || Ok((5, FtState::Paused { task: Some(TASK) }));
        let want: [[Result<(u64, FtState), FtRefusal>; 9]; 6] = [
            // 보호되지 않음
            [
                seeded(),
                Err(WrongState),
                Err(NotProtected),
                Err(WrongState),
                failed(),
                paused(),
                Err(WrongState),
                by_task(),
                Err(WrongState),
            ],
            // 옮기는 중
            [
                Err(WrongState),
                Ok((5, FtState::Protected)),
                Err(NotProtected),
                Err(WrongState),
                failed(),
                paused(),
                Err(WrongState),
                by_task(),
                Err(WrongState),
            ],
            // 보호됨: 실패로는 풀리지 않는다. 혼자 이어 가려면 이겨야 한다.
            [
                Err(WrongState),
                Err(WrongState),
                Ok((6, solo(A))),
                Err(WrongState),
                Err(WrongState),
                paused(),
                Err(WrongState),
                by_task(),
                Err(WrongState),
            ],
            // 혼자
            [
                seeded(),
                Err(WrongState),
                Err(NotProtected),
                Err(WrongState),
                failed(),
                paused(),
                Err(WrongState),
                by_task(),
                Err(WrongState),
            ],
            // 사용자가 풂
            [
                Err(WrongState),
                Err(WrongState),
                Err(NotProtected),
                Err(WrongState),
                Err(WrongState),
                Err(WrongState),
                Ok((5, unprotected(FtReason::Waiting))),
                Err(WrongState),
                Err(WrongState),
            ],
            // Task가 풂
            [
                Err(WrongState),
                Err(WrongState),
                Err(NotProtected),
                Err(WrongState),
                Err(WrongState),
                paused(),
                Err(WrongState),
                by_task(),
                Err(WrongState),
            ],
        ];
        for (state, row) in states.iter().zip(want) {
            for (event, want) in events.iter().zip(row) {
                let got = step(&at(state.clone()), A, 5, event).map(|s| (s.epoch, s.state));
                assert_eq!(got, want, "{state:?} + {event:?}");
            }
        }
    }

    #[test]
    fn two_claims_from_one_record_give_one_winner() {
        let claim = |node, disks| FtEvent::Claim {
            node,
            disks,
            reason: FtReason::PeerLost,
        };
        let cur = at(FtState::Protected);
        // 보조가 먼저
        let won = step(&cur, B, 5, &claim(B, vec![DISK])).unwrap();
        assert_eq!((won.primary, won.secondary), (B, Some(A)));
        assert_eq!(won.state, solo(B));
        assert_eq!(
            won.overlay,
            Some(FtOverlay {
                node: B,
                disks: vec![VOL]
            })
        );
        assert_eq!(
            step(&won, A, 5, &claim(A, vec![])),
            Err(FtRefusal::Stale { current: 6 })
        );
        // 주가 먼저
        let won = step(&cur, A, 5, &claim(A, vec![])).unwrap();
        assert_eq!((won.primary, won.secondary), (A, Some(B)));
        assert_eq!(won.overlay, None);
        assert_eq!(won.replicas, [VOL]);
        assert_eq!(
            step(&won, B, 5, &claim(B, vec![DISK])),
            Err(FtRefusal::Stale { current: 6 })
        );
    }

    #[test]
    fn only_the_two_nodes_record_and_only_for_themselves() {
        let cur = at(FtState::Protected);
        let claim = |node| FtEvent::Claim {
            node,
            disks: vec![],
            reason: FtReason::PeerLost,
        };
        for (by, node) in [(A, B), (B, A), (C, C), (C, A)] {
            assert_eq!(
                step(&cur, by, 5, &claim(node)),
                Err(FtRefusal::NotYours),
                "{by} {node}"
            );
        }
        // 보조는 옮기는 중에 이기지 못한다.
        assert_eq!(
            step(&at(FtState::Seeding), B, 5, &claim(B)),
            Err(FtRefusal::NotProtected)
        );
        // 이기기 말고는 주만 쓴다. 자기 자신을 보조로 삼지 못한다.
        assert_eq!(
            step(&at(FtState::Seeding), B, 5, &FtEvent::Protect),
            Err(FtRefusal::NotYours)
        );
        assert_eq!(step(&at(solo(A)), A, 5, &seed(A)), Err(FtRefusal::NotYours));
    }

    #[test]
    fn an_unmerged_overlay_blocks_the_next_seed() {
        let won = step(
            &at(FtState::Protected),
            B,
            5,
            &FtEvent::Claim {
                node: B,
                disks: vec![VOL],
                reason: FtReason::PeerLost,
            },
        )
        .unwrap();
        let seed = seed(A);
        assert_eq!(step(&won, B, 6, &seed), Err(FtRefusal::MergePending));
        // 풀거나 실패해도 합칠 것은 남는다.
        let paused = step(&won, B, 6, &FtEvent::Pause { task: None }).unwrap();
        assert_eq!(paused.overlay, won.overlay);
        let merged = step(&paused, B, 6, &FtEvent::Merged).unwrap();
        assert_eq!((merged.overlay, merged.state), (None, USER));
        let merged = step(&won, B, 6, &FtEvent::Merged).unwrap();
        assert_eq!(merged.state, solo(B));
        let seeding = step(&merged, B, 6, &seed).unwrap();
        assert_eq!((seeding.epoch, seeding.secondary), (7, Some(A)));
    }

    /// 앞 회차에서 늦게 온 기록이 다음 회차에 닿지 않는다.
    #[test]
    fn a_late_protect_from_the_last_round_is_stale() {
        let seed = seed(B);
        let first = step(&FtStatus::new(A), A, 0, &seed).unwrap();
        let failed = step(&first, A, 1, &FtEvent::Fail(FtReason::PeerLost)).unwrap();
        let second = step(&failed, A, 1, &seed).unwrap();
        assert_eq!(
            step(&second, A, 1, &FtEvent::Protect),
            Err(FtRefusal::Stale { current: 2 })
        );
    }

    /// 이긴 쪽은 자기 볼륨을 합치고, 진 쪽의 디스크가 다음 보조의 디스크가 된다.
    #[test]
    fn the_winner_swaps_the_disks() {
        let claim = FtEvent::Claim {
            node: B,
            disks: vec![DISK],
            reason: FtReason::PeerLost,
        };
        let won = step(&at(FtState::Protected), B, 5, &claim).unwrap();
        assert_eq!(won.overlay.map(|o| (o.node, o.disks)), Some((B, vec![VOL])));
        assert_eq!(won.replicas, [DISK]);
    }

    /// 사용자가 푼 것은 Task가 덮지도 되돌리지도 못한다.
    #[test]
    fn a_task_does_not_take_over_a_user_pause() {
        let other = Some(Uuid::from_u128(6));
        let task = Some(TASK);
        let go = |from: &FtState, ev| step(&at(from.clone()), A, 5, &ev).map(|s| s.state);
        let wrong = Err(FtRefusal::WrongState);
        assert_eq!(go(&USER, FtEvent::Pause { task }), wrong);
        assert_eq!(go(&USER, FtEvent::Resume { task }), wrong);
        let held = FtState::Paused { task };
        assert_eq!(go(&held, FtEvent::Pause { task: None }), Ok(USER));
        assert_eq!(go(&held, FtEvent::Resume { task: None }), wrong);
        assert_eq!(go(&held, FtEvent::Resume { task: other }), wrong);
        assert_eq!(
            go(&held, FtEvent::Resume { task }),
            Ok(unprotected(FtReason::Waiting))
        );
        // 다음 Task는 이어받는다.
        let next = FtState::Paused { task: other };
        assert_eq!(go(&held, FtEvent::Pause { task: other }), Ok(next));
    }

    /// 새 노드는 누가 돌리는지가 정해진 뒤에만 주가 된다. 다른 노드에 남은 볼륨은 잊지 않는다.
    #[test]
    fn rehoming_needs_a_settled_record() {
        let waiting = unprotected(FtReason::Waiting);
        for (state, want) in [
            (unprotected(FtReason::NoRoom), waiting.clone()),
            (FtState::Seeding, waiting.clone()),
            (solo(A), waiting),
            (USER, USER),
        ] {
            let got = step(&at(state), C, 5, &FtEvent::Rehome).unwrap();
            let want = FtStatus {
                epoch: 6,
                primary: C,
                secondary: None,
                ..at(want)
            };
            assert_eq!(got, want);
        }
        assert_eq!(
            step(&at(FtState::Protected), C, 5, &FtEvent::Rehome),
            Err(FtRefusal::WrongState)
        );
        let mut unmerged = at(solo(A));
        unmerged.overlay = Some(FtOverlay {
            node: A,
            disks: vec![DISK],
        });
        assert_eq!(
            step(&unmerged, C, 5, &FtEvent::Rehome),
            Err(FtRefusal::MergePending)
        );
    }

    fn spec(change: impl FnOnce(&mut serde_json::Value)) -> VmSpec {
        let mut j = json!({
            "cpu": { "sockets": 1, "cores": 4 },
            "memory_mib": 1024,
            "machine": "q35",
            "disks": [{ "volume": "a", "bus": "virtio-blk" }],
            "nics": [{ "network": "lan", "model": "virtio", "ips": ["192.0.2.1"] }],
        });
        change(&mut j);
        serde_json::from_value(j).unwrap()
    }

    #[test]
    fn a_vm_without_ft_serialises_as_before() {
        let plain = spec(|_| {});
        assert!(!serde_json::to_string(&plain).unwrap().contains("\"ft\""));
        let status = crate::vm::VmStatus::default();
        assert!(!serde_json::to_string(&status).unwrap().contains("\"ft\""));
        let with = spec(|j| j["ft"] = json!({}));
        assert_eq!(with.ft, Some(VmFt::default()));
        assert_eq!(serde_json::to_value(&with).unwrap()["ft"], json!({}));
    }

    /// 끄면 짝은 잊고 회차는 남는다. 합칠 것이 있거나 풀지 않았으면 끄지 못한다.
    #[test]
    fn turning_off_keeps_the_epoch() {
        let off = |cur: &FtStatus| step(cur, A, cur.epoch, &FtEvent::Off);
        let mut cur = at(USER);
        let next = off(&cur).unwrap();
        let clean = FtStatus {
            epoch: cur.epoch,
            ..FtStatus::new(A)
        };
        assert_eq!(next, clean);
        cur.overlay = Some(FtOverlay {
            node: A,
            disks: vec![DISK],
        });
        assert_eq!(off(&cur), Err(FtRefusal::MergePending));
        for state in [
            FtState::Protected,
            FtState::Seeding,
            FtState::Paused { task: Some(TASK) },
        ] {
            assert_eq!(off(&at(state)), Err(FtRefusal::WrongState));
        }
    }

    #[test]
    fn ft_conflicts() {
        assert!(spec(|_| {}).ft_conflicts().is_empty());
        let disk = json!({ "volume": "a", "bus": "virtio-blk" });
        let nic = json!({ "network": "lan", "model": "virtio" });
        type Tweak = Box<dyn FnOnce(&mut serde_json::Value)>;
        let cases: Vec<(&str, Tweak)> = vec![
            ("vcpus", Box::new(|j| j["cpu"]["cores"] = 5.into())),
            ("no_disks", Box::new(|j| j["disks"] = json!([]))),
            ("vcpus", Box::new(|j| j["cpu"]["max_vcpus"] = 8.into())),
            (
                "disks",
                Box::new(move |j| j["disks"] = json!(vec![disk; 5])),
            ),
            ("nics", Box::new(move |j| j["nics"] = json!(vec![nic; 5]))),
            (
                "nic_queues",
                Box::new(|j| j["nics"][0]["queues"] = 2.into()),
            ),
            (
                "ipv6",
                Box::new(|j| j["nics"][0]["ips"] = json!(["2001:db8::1"])),
            ),
            (
                "shared_disks",
                Box::new(|j| j["disks"][0]["shared"] = true.into()),
            ),
            ("cdroms", Box::new(|j| j["cdroms"] = json!([{}]))),
            (
                "gpus",
                Box::new(|j| j["gpus"] = json!([{ "pool": "a100" }])),
            ),
            ("container", Box::new(|j| j["container"] = json!({}))),
            ("tpm", Box::new(|j| j["tpm"] = true.into())),
            (
                "encryption",
                Box::new(|j| j["encryption"] = json!({ "provider": "m", "kek_id": "k" })),
            ),
            ("hardened", Box::new(|j| j["hardened"] = true.into())),
            (
                "confidential",
                Box::new(|j| j["confidential"] = "tdx".into()),
            ),
            ("template", Box::new(|j| j["template"] = true.into())),
            (
                "snapshot_schedule",
                Box::new(|j| j["snapshot_schedule"] = json!({ "every": "daily", "keep": 3 })),
            ),
            (
                "replication",
                Box::new(|j| j["replication"] = json!([{ "node": B }])),
            ),
        ];
        for (name, tweak) in cases {
            assert_eq!(spec(tweak).ft_conflicts(), [name], "{name}");
        }
    }
}
