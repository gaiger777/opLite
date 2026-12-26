//! 시스템 컨테이너(계획 175): systemd가 도는 권한 없는 리눅스 컨테이너. [`VmSpec::container`]가 있는 VM을 노드가 QEMU 대신 `crun`으로
//! 돌린다. 노드의 커널을 함께 쓰므로 VM만큼 격리되지 않는다.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::cloud_init::CloudInit;
use crate::cpu::CpuModel;
use crate::task::TaskOp;
use crate::vm::VmSpec;

/// 컨테이너 설정. 만든 뒤에는 더하거나 뺄 수 없다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ContainerSpec {
    /// 컨테이너 안에서 컨테이너를 돌린다(`/proc` 가리기를 푼다). 기본 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nesting: bool,
}

/// 이미지로 만들 컨테이너(Task `container-create`의 내용). API가 모두 확인하고 채운 값이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ContainerDraft {
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub labels: BTreeMap<String, String>,
    /// 만들 스펙. 디스크는 만들 루트 볼륨 하나이고, `node`는 요청이 준 노드이거나 켜려고 고른 노드다.
    pub spec: VmSpec,
    pub pool: String,
    pub size_bytes: u64,
    /// 루트 파일 묶음. 아래 셋 가운데 하나로 확인한다.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sha512: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub checksum_url: Option<String>,
    /// 루트에 적을 값: `hostname`, root의 `password`(crypt 해시)와 `ssh_keys`, `networks`, `dns`
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub cloud_init: CloudInit,
}

/// 노드가 컨테이너를 켤 수 있는지(`NodeStatus.containers`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeContainers {
    pub ready: bool,
    /// 켤 수 없는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reason: Option<String>,
    /// `lxcfs`가 있어 컨테이너 안의 `free`가 제한값을 보인다. 없으면 노드 전체를 보인다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub lxcfs: bool,
    /// SELinux가 꺼져 있어 컨테이너끼리, 컨테이너와 노드의 파일을 가르는 겹 하나가 없다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub no_selinux: bool,
}

impl VmSpec {
    /// 컨테이너와 함께 쓸 수 없는 칸(이름, 늘 이 순서). `container`와 상관없이 센다.
    pub fn container_conflicts(&self) -> Vec<&'static str> {
        let root_only = self.disks.len() <= 1 && self.disks.iter().all(|d| !d.read_only);
        [
            ("disks", root_only),
            ("cdroms", self.cdroms.is_empty()),
            // 호스트 이름과 SSH 키는 루트를 만들 때 적는다.
            ("cloud_init", self.cloud_init.is_none()),
            ("tpm", !self.tpm),
            ("secure_boot", !self.secure_boot),
            ("gpus", self.gpus.is_empty()),
            ("hugepages", self.hugepages.is_none()),
            ("numa", self.numa.is_none()),
            (
                "max_memory_mib",
                self.max_memory_mib.is_none_or(|m| m == self.memory_mib),
            ),
            (
                "max_vcpus",
                self.cpu
                    .max_vcpus
                    .is_none_or(|m| u32::from(m) == self.cpu.vcpus()),
            ),
            // 컨테이너는 노드의 CPU를 그대로 본다. 숨긴다고 보이면 안 된다.
            (
                "cpu",
                self.cpu.model == CpuModel::Host && self.cpu.flags.is_empty(),
            ),
            ("confidential", self.confidential.is_none()),
            ("hardened", !self.hardened),
            ("encryption", self.encryption.is_none()),
            ("guest_agent", !self.agent_channel()),
            ("guest_os", self.guest_os.is_none()),
            ("replication", self.replication.is_empty()),
        ]
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| name)
        .collect()
    }
}

/// 컨테이너에도 되는 작업인지. 새 작업을 더하면 여기서 정하기 전에는 컴파일되지 않는다. 켜진 채로만 안 되는 것(볼륨 옮기기)은 참이고
/// 부르는 쪽이 본다.
pub fn container_allows(op: &TaskOp) -> bool {
    match op {
        // QEMU나 게스트 에이전트, 펌웨어가 있어야 하는 것
        TaskOp::VmMigrate { .. }
        | TaskOp::VmReplicate { .. }
        | TaskOp::BackupLiveRestore { .. }
        | TaskOp::BackupApiSession { .. }
        | TaskOp::FileRestoreToGuest { .. }
        | TaskOp::VmTemplateTools
        | TaskOp::VmGuestAgentUpdate
        | TaskOp::VmFirmwareReset { .. }
        | TaskOp::VmEncrypt { .. }
        | TaskOp::VmDecrypt
        // 루트를 클러스터 밖으로 내거나 밖에서 받는 것
        | TaskOp::VmExport { .. }
        | TaskOp::VmFleetMigrate { .. }
        | TaskOp::VmFleetMove { .. } => false,
        TaskOp::VmStart
        | TaskOp::VmStop
        | TaskOp::VmForceStop
        | TaskOp::VmReboot
        | TaskOp::VmHotplug
        | TaskOp::VmHaRecover { .. }
        | TaskOp::VmMoveCold { .. }
        | TaskOp::VmClone { .. }
        | TaskOp::VmUntemplate
        | TaskOp::VmBackup { .. }
        | TaskOp::BackupRestore { .. }
        | TaskOp::SnapshotCreate { .. }
        | TaskOp::SnapshotRevert { .. }
        | TaskOp::SnapshotDelete { .. }
        | TaskOp::NetworkMigrate { .. }
        | TaskOp::VolumeResize { .. }
        | TaskOp::VolumeMove { .. } => true,
        // VM이 대상이 아닌 것
        TaskOp::ContainerCreate { .. }
        | TaskOp::VolumeCreate
        | TaskOp::VolumeImport { .. }
        | TaskOp::VolumeImportPoolFile { .. }
        | TaskOp::VolumeDownload { .. }
        | TaskOp::VolumeDelete
        | TaskOp::VolumeFlatten
        | TaskOp::BackupDelete
        | TaskOp::BackupReplicate { .. }
        | TaskOp::VmImport { .. }
        | TaskOp::VmImportDelete
        | TaskOp::NodeUpdateCheck
        | TaskOp::NodeUpgrade
        | TaskOp::NodeUpdatePrepare { .. }
        | TaskOp::NodePackageInstall { .. }
        | TaskOp::NodeRestart { .. }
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
        | TaskOp::CpuBaseline { .. }
        | TaskOp::SdnInit { .. }
        | TaskOp::SdnCentralAdd
        | TaskOp::SdnCentralRemove
        | TaskOp::SdnCentralKick { .. }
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
        | TaskOp::VolumeSnapshot
        | TaskOp::VolumeSnapshotDelete
        | TaskOp::VolumeCopy { .. }
        | TaskOp::FlowSuggest
        | TaskOp::FlowSuggestionApply
        | TaskOp::VmBatchCreate { .. }
        | TaskOp::StateBackup => true,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::auth::Role;
    use crate::authz::{Privilege, builtin_privileges};
    use crate::storage::{VolumeContent, VolumeSpec};

    fn base() -> Value {
        json!({
            "cpu": { "cores": 2 },
            "memory_mib": 512,
            "machine": "q35",
            "disks": [{ "volume": "ct-root", "bus": "virtio-blk" }],
            "nics": [{ "network": "lan", "model": "virtio" }],
        })
    }

    fn parse(json: Value) -> VmSpec {
        serde_json::from_value(json).unwrap()
    }

    type Tweak = fn(&mut Value);
    const CASES: &[(&str, Tweak)] = &[
        ("disks", |j| {
            let more = json!({ "volume": "data", "bus": "virtio-blk" });
            j["disks"].as_array_mut().unwrap().push(more);
        }),
        ("disks", |j| j["disks"][0]["read_only"] = true.into()),
        ("cdroms", |j| j["cdroms"] = json!([{}])),
        ("cloud_init", |j| j["cloud_init"] = json!({})),
        ("tpm", |j| j["tpm"] = true.into()),
        ("secure_boot", |j| j["secure_boot"] = true.into()),
        ("gpus", |j| j["gpus"] = json!([{ "pool": "a100" }])),
        ("hugepages", |j| j["hugepages"] = "2M".into()),
        ("numa", |j| j["numa"] = json!({ "nodes": 1 })),
        ("max_memory_mib", |j| j["max_memory_mib"] = 1024.into()),
        ("max_vcpus", |j| j["cpu"]["max_vcpus"] = 4.into()),
        ("cpu", |j| j["cpu"]["model"] = "x86-64-v3".into()),
        ("cpu", |j| j["cpu"]["flags"] = json!(["+aes"])),
        ("confidential", |j| j["confidential"] = "tdx".into()),
        ("hardened", |j| j["hardened"] = true.into()),
        ("encryption", |j| {
            j["encryption"] = json!({ "provider": "main", "kek_id": "kek-1" })
        }),
        ("guest_agent", |j| j["guest_agent"] = json!({})),
        ("guest_agent", |j| j["ha"] = json!({ "guest_watch": {} })),
        ("guest_os", |j| j["guest_os"] = "windows".into()),
        ("replication", |j| {
            j["replication"] = json!([{
                "node": "00000000-0000-0000-0000-000000000001",
                "schedule": "*/15",
            }])
        }),
    ];

    /// 함께 쓸 수 없는 칸마다 그 이름만 나오고, 모두 넣으면 늘 같은 순서로 나온다.
    #[test]
    fn conflicts_name_each_field() {
        assert!(parse(base()).container_conflicts().is_empty());
        let mut all = base();
        for (field, tweak) in CASES {
            let mut one = base();
            tweak(&mut one);
            assert_eq!(parse(one).container_conflicts(), [*field], "{field}");
            tweak(&mut all);
        }
        let mut names: Vec<&str> = CASES.iter().map(|(f, _)| *f).collect();
        names.dedup();
        assert_eq!(parse(all).container_conflicts(), names);
    }

    /// 켤 때와 같은 상한과 전용 vCPU는 컨테이너에서도 뜻이 있다.
    #[test]
    fn equal_limits_and_dedicated_cpus_are_allowed() {
        let mut ok = base();
        ok["max_memory_mib"] = 512.into();
        ok["cpu"]["max_vcpus"] = 2.into();
        ok["cpu"]["policy"] = "dedicated".into();
        assert!(parse(ok).container_conflicts().is_empty());
    }

    /// 새 칸은 없으면 쓰지 않는다: 컨테이너가 없는 클러스터의 저장 형식은 그대로다.
    #[test]
    fn the_new_fields_are_omitted_when_unset() {
        let vm = serde_json::to_value(parse(base())).unwrap();
        assert!(vm.get("container").is_none());
        let node = serde_json::to_value(crate::node::NodeStatus::default()).unwrap();
        assert!(node.get("containers").is_none());
        let mut ct = base();
        ct["container"] = json!({});
        let ct = parse(ct);
        assert_eq!(ct.container, Some(ContainerSpec { nesting: false }));
        assert_eq!(serde_json::to_value(&ct).unwrap()["container"], json!({}));
        let nested: ContainerSpec = serde_json::from_value(json!({ "nesting": true })).unwrap();
        assert_eq!(
            serde_json::to_value(nested).unwrap(),
            json!({ "nesting": true })
        );
    }

    /// 루트 볼륨은 디스크가 아니다: 연결 복제의 기반이나 공유 볼륨이 되지 않는다.
    #[test]
    fn a_rootfs_volume_is_not_a_disk() {
        let v: VolumeSpec = serde_json::from_value(json!({
            "pool": "p", "size_bytes": 1, "format": "raw", "content": "rootfs",
        }))
        .unwrap();
        assert_eq!(v.content, VolumeContent::Rootfs);
        assert!(!v.content.is_disk());
        assert!(v.check_base("ct-root", &v).is_err());
    }

    /// 컨테이너를 만드는 권한은 내장 역할 가운데 관리자만 갖는다.
    #[test]
    fn only_admins_may_create_containers_by_default() {
        // 새 권한은 목록 끝(비트 순서 유지)
        assert_eq!(Privilege::ALL.last(), Some(&Privilege::VmContainer));
        assert_eq!(
            Privilege::parse("vm.container"),
            Some(Privilege::VmContainer)
        );
        for role in [Role::Operator, Role::Viewer, Role::Auditor] {
            assert!(!builtin_privileges(role).contains(Privilege::VmContainer));
        }
        assert!(builtin_privileges(Role::Admin).contains(Privilege::VmContainer));
    }
}
