//! 클러스터 사이 옮기기(계획 90 설계 §8·§9): 받는 쪽 예약(VM 기록 `incoming`)과 보내는 쪽 표시(`fleet_move`)의 자료형,
//! 예약 요청·미리 보기, 순수 판정(맵 적용·L2 이어짐·CPU 검사·예약 전이). 기능 상수 `fleet-migrate`(양쪽 클러스터의
//! 모든 노드) 뒤에서만 쓴다.
//!
//! 90-1의 `fleet.rs`(요약·인벤토리)와 따로 둔다 — 두 단계가 나란히 만들어져 같은 새 파일을 두 번 만들지 않게.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cpu::{Accel, CpuCatalogSpec, NodeCpu, ResolvedCpu};
use crate::network::NetworkSpec;
use crate::runtime::ImageFormat;
use crate::vm::{RunningHardware, VmSpec, VmStatus};

/// 예약 규약 판(설계 §10.1 `fleet_protocol: 1`). 두 클러스터의 Orbivisor 판이 달라도 이 판이 같으면 옮긴다.
pub const INCOMING_PROTOCOL: u32 = 1;
/// 예약 임대(설계 §8.3): 보내는 쪽이 30초마다 늘린다. 지나면 받는 쪽 리더가 되돌린다.
pub const LEASE_SECS: u64 = 120;
/// 받는 쪽 클러스터마다 진행 중인 예약 상한(설계 §13 — 넘으면 409 `fleet_busy`)
pub const MAX_INCOMING: usize = 8;
/// 통로 표의 유효 시간(초). 표는 다시 주지 않는데, 앞 디스크를 다 복사한 뒤에야 여는 채널(다음 디스크·메모리·펌웨어 파일)이 있어
/// 가장 긴 복사보다 길어야 한다. 예약(임대 [`LEASE_SECS`])이 끝나면 그 전에도 무효다.
pub const TICKET_SECS: u64 = 7 * 24 * 60 * 60;
/// 예약마다 동시에 열린 통로 연결 상한(설계 §13 — 넘으면 429 `too_many_channels`)
pub const MAX_TUNNEL_CHANNELS: usize = 16;
/// 통로의 HTTP Upgrade 규약 이름(설계 §8.2 — `Upgrade: orbivisor-tunnel/1`)
pub const TUNNEL_PROTOCOL: &str = "orbivisor-tunnel/1";
/// 통로 표를 싣는 머리(설계 §8.2)
pub const TICKET_HEADER: &str = "x-orbivisor-ticket";

/// 통로 채널 이름인지: 영문 소문자·숫자·`-`·`_`·`:`, 1~48자(유닉스 소켓 파일 이름 `<채널>.sock`이 된다 — `/`·`.` 없음)
pub fn valid_channel(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b':')
        })
}

// ---------------------------------------------------------------------------------------------------------------
// 꺼진 채 옮기기(계획 90-8 — 설계 §9)의 통로 채널
// ---------------------------------------------------------------------------------------------------------------

/// UEFI 변수 파일 채널
pub const CHANNEL_UEFI_VARS: &str = "file:uefi-vars";
/// TPM 상태 파일 채널
pub const CHANNEL_TPM: &str = "file:tpm";
/// 파일 채널로 받는 파일의 크기 상한(설계 §9 — 256 MiB)
pub const MAX_FILE_BYTES: u64 = 256 << 20;

/// 꺼진 채 옮기기의 디스크 채널 이름 `nbd:<디스크 차례>`(대상 노드의 쓰기 `qemu-nbd` 하나에 연결 하나). 라이브의
/// `nbd`(받는 QEMU의 NBD 서버 — 90-7)와 다른 이름이다.
pub fn cold_disk_channel(index: usize) -> String {
    format!("nbd:{index}")
}

/// 꺼진 채 옮기기의 채널(`nbd:<i>`·`file:<이름>`)이면 디스크 차례(파일 채널은 `None`)와 함께 돌려준다. 대상 노드는 이
/// 채널들을 받는 소켓이 아니라 스스로(쓰기 `qemu-nbd`·파일 받기) 받는다.
pub fn cold_channel(channel: &str) -> Option<Option<usize>> {
    if let Some(i) = channel.strip_prefix("nbd:") {
        return i.parse().ok().map(Some);
    }
    channel.starts_with("file:").then_some(None)
}

/// 파일 채널의 대상 쪽 답(한 줄 JSON — 원본이 쓰기를 닫은 뒤 받는다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileReceipt {
    /// 받아 두었는지(버렸으면 `false`와 `warning`)
    pub kept: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// 받지 못함(크기 상한·쓰기 실패) — 원본이 옮기기를 실패로 한다
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 받은 UEFI 변수 파일을 쓸지(설계 §9 — 템플릿 크기가 다르면 펌웨어가 다른 빌드라 QEMU가 pflash 크기 다름으로 켜지
/// 못한다: 버리고 경고, 대상이 처음 켤 때 템플릿에서 새로 만든다). `template`은 대상 노드의 변수 템플릿 크기(모르면
/// 받아 둔다).
pub fn vars_fit(received: u64, template: Option<u64>) -> Result<(), String> {
    match template {
        Some(t) if t != received => Err(format!(
            "the UEFI variables ({received} bytes) do not fit the firmware of the target node (template \
             {t} bytes); the VM starts with fresh variables there"
        )),
        _ => Ok(()),
    }
}

/// 예약을 보낸 쪽(원본 클러스터·VM·Task·요청한 사람)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FleetOrigin {
    /// 원본 클러스터 이름
    pub cluster: String,
    /// 원본 클러스터 정보 리소스 id
    pub cluster_id: Uuid,
    /// 원본 클러스터 CA 지문(`sha256:<16진 소문자>`). 받는 쪽이 이 클러스터를 원격으로 등록했으면(같은 지문) 같은 저장소
    /// 모드를 허락한다(설계 §13).
    pub ca_fingerprint: String,
    /// 원본 VM id(받는 쪽도 같은 id)
    pub vm: Uuid,
    /// 원본 노드의 옮기기 Task. 예약의 renew·wait·commit·abort는 이 Task로만 된다.
    pub task: Uuid,
    /// 원본에서 옮기기를 요청한 사람(감사 detail에만)
    pub user: String,
}

/// 예약의 단계
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum FleetIncomingState {
    /// 기록을 만들었고 대상 노드가 받을 준비를 한다(90-7: 받는 QEMU·볼륨·NBD)
    Preparing,
    /// 받을 준비가 됐다 — 확정을 받는다.
    Ready,
    /// 되돌리는 중(abort·임대 끝). 확정과 같은 기록을 다투는 첫 쓰기라 둘 중 하나만 이긴다.
    Aborting,
}

/// 디스크를 옮기는 길(설계 §8.4)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum FleetDiskMode {
    /// NBD로 대상 풀에 복사한다.
    Copy,
    /// 두 클러스터가 같은 저장소(같은 [`crate::storage::pool_identity`])를 본다 — 복사 없이 같은 이미지를 넘긴다.
    /// 어떤 길에서도 백엔드 이미지를 지우지 않는다.
    Shared,
}

/// 예약한 디스크 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IncomingDisk {
    /// 볼륨 id(원본과 같음)
    pub volume: Uuid,
    pub mode: FleetDiskMode,
}

/// 받는 쪽 VM 기록의 예약(`VmStatus.incoming`, 설계 §8.3). VM 기록 하나가 예약·잠금·확정의 유일한 근거다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetIncoming {
    pub from: FleetOrigin,
    /// 임대가 끝나는 시각(유닉스 초)
    pub lease_until: u64,
    /// 통로 표의 id(표에 서명해 담긴다 — 예약이 끝나면 그 표는 무효)
    pub ticket_id: Uuid,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub disks: Vec<IncomingDisk>,
    pub state: FleetIncomingState,
}

/// 보내는 쪽 옮기기의 단계(설계 §8.1·§8.9)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum FleetMoveState {
    Reserving,
    Copying,
    Migrating,
    /// commit을 보내기 직전에 쓴다 — 이 뒤로는 B에 확정이 아님을 확인한 뒤에만 원본을 다시 돌린다.
    Committing,
    Finalizing,
    /// commit 응답을 끝내 모름 — 사람이 푼다(`resolve`).
    InDoubt,
}

/// 보내는 쪽 VM 기록의 옮기기 표시(`VmStatus.fleet_move`, 설계 §8.1 2). 원본 노드의 옮기기 Task가 쓰고 지운다(90-7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetMove {
    /// 대상 `Remote` 이름
    pub remote: String,
    /// 대상 클러스터 이름(원격이 알린 이름)
    pub cluster: String,
    pub task: Uuid,
    pub state: FleetMoveState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub target_node: Option<Uuid>,
    /// 시작 시각(유닉스 초)
    pub started_at: u64,
}

/// L2 이어짐 판정에 쓰는 네트워크의 모양(설계 §8.5). 원본이 자기 네트워크마다 보내고 대상이 자기 것과 견준다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum NetworkL2 {
    /// QEMU 사용자 모드 NAT(`user`) — 게스트마다 따로라 L2가 없다.
    User,
    /// 노드의 Linux 브리지(+VLAN)
    Bridge {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false))]
        vlan: Option<u16>,
    },
    /// SDN 공급자 네트워크(물리 망 + VLAN)
    Provider {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false))]
        vlan: Option<u16>,
    },
    /// VXLAN·SDN Geneve — 클러스터마다 따로인 L2
    Overlay,
}

/// 네트워크 스펙의 L2 모양(`None`이면 사용자 모드 NAT)
pub fn network_l2(spec: Option<&NetworkSpec>) -> NetworkL2 {
    let Some(spec) = spec else {
        return NetworkL2::User;
    };
    if let Some(p) = spec.provider() {
        return NetworkL2::Provider { vlan: p.vlan };
    }
    if spec.is_sdn() || spec.vxlan.is_some() {
        return NetworkL2::Overlay;
    }
    NetworkL2::Bridge { vlan: spec.vlan }
}

/// 두 클러스터의 NIC 네트워크가 같은 L2인지(설계 §8.5 — 경고만, 막지 않는다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum L2 {
    Same,
    Unknown,
    Different,
}

/// 원본 `from`과 대상 `to` 네트워크의 L2 이어짐. 오버레이는 늘 다름(클러스터마다 따로), 공급자 네트워크 둘은 VLAN이
/// 같으면 같음, 브리지가 섞이면 망 바깥을 알 수 없어 VLAN이 같을 때 모름, VLAN이 다르면 다름. 사용자 모드끼리는
/// 같음(주소가 게스트마다 따로라 잃을 것이 없다).
pub fn l2_continuity(from: NetworkL2, to: NetworkL2) -> L2 {
    use NetworkL2::*;
    match (from, to) {
        (User, User) => L2::Same,
        (User, _) | (_, User) | (Overlay, _) | (_, Overlay) => L2::Different,
        (Provider { vlan: a }, Provider { vlan: b }) if a == b => L2::Same,
        (Provider { .. }, Provider { .. }) => L2::Different,
        (Bridge { vlan: a } | Provider { vlan: a }, Bridge { vlan: b } | Provider { vlan: b })
            if a == b =>
        {
            L2::Unknown
        }
        _ => L2::Different,
    }
}

/// 원본 이름 → 대상 이름 맵에서 이름을 찾는다(없으면 같은 이름 — 계획 76 복원 맵과 같은 꼴)
pub fn mapped<'a>(map: &'a BTreeMap<String, String>, name: &'a str) -> &'a str {
    map.get(name).map_or(name, String::as_str)
}

/// 원본 VM 스펙에 맵을 적용한 대상 스펙(설계 §8.3 3·§8.5): NIC 네트워크·NIC 보안 그룹 이름을 바꾸고 MAC·주소는 그대로,
/// 노드는 `node`, 폴더는 `folder`(대상 클러스터의 폴더 — 원본 폴더 id는 뜻이 없다), 전원은 `power`. 대상에 없는 것
/// (HA 그룹·복제 대상·배치 고정 — 원본 클러스터의 노드·그룹을 가리킴)은 빼고 그 경고를 돌려준다.
pub fn apply_maps(
    spec: &VmSpec,
    networks: &BTreeMap<String, String>,
    security_groups: &BTreeMap<String, String>,
    node: Option<Uuid>,
    folder: Option<Uuid>,
) -> (VmSpec, Vec<String>) {
    let mut out = spec.clone();
    let mut warnings = Vec::new();
    for nic in &mut out.nics {
        nic.network = mapped(networks, &nic.network).to_string();
        for g in &mut nic.security_groups {
            *g = mapped(security_groups, g).to_string();
        }
    }
    out.node = node;
    out.folder = folder;
    if !out.replication.is_empty() {
        warnings.push("replication targets stay in the source cluster".into());
        out.replication.clear();
    }
    // 신뢰된 노드 요구(계획 205)는 노드를 가리키지 않으므로 남긴다. 대상의 호스트 신뢰가 꺼져 있으면 대상이 거절한다.
    if let Some(placement) = out.placement.take() {
        let kept = crate::vm::VmPlacement {
            trusted_host: placement.trusted_host,
            ..Default::default()
        };
        if placement != kept {
            warnings.push("node pinning is dropped (it named a node of the source cluster)".into());
        }
        out.placement = kept.trusted_host.then_some(kept);
    }
    if let Some(ha) = &mut out.ha
        && let Some(group) = ha.group.take()
    {
        warnings.push(format!(
            "HA group {group:?} is dropped (groups are per cluster)"
        ));
    }
    (out, warnings)
}

/// CPU 검사가 막은 까닭: `code`는 409 오류 코드(`migration_unsupported`·`migration_incompatible`·`cpu_incompatible`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetCpuRefusal {
    pub code: &'static str,
    pub message: String,
}

/// 원본 노드의 CPU 문맥(예약 요청에 담겨 온다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FleetSourceCpu {
    /// 원본 노드 QEMU 판
    pub qemu: String,
    /// `kvm`·`hvf`·`tcg`
    pub accel: String,
    /// 원본 노드의 CPU 카탈로그 해시(없으면 빈 문자열)
    #[serde(default)]
    pub catalog: String,
}

/// 클러스터 사이 라이브 CPU 검사(설계 §8.6, 순수): 가속기가 같아야(아니면 `migration_unsupported`), QEMU 판이 정확히
/// 같아야(`migration_incompatible`) 한다. `host`·`max`는 클러스터 안과 달리 막는다(`cpu_incompatible`) — 원본·대상
/// 카탈로그 해시가 같거나, 둘 다 TCG(같은 QEMU 판이면 같은 CPU)이거나, `force`(admin)면 통과. 그 밖은 대상 카탈로그로
/// [`crate::cpu::can_run`].
pub fn fleet_cpu_check(
    resolved: &ResolvedCpu,
    source: &FleetSourceCpu,
    target: &NodeCpu,
    catalog: Option<&CpuCatalogSpec>,
    force: bool,
) -> Result<(), FleetCpuRefusal> {
    if source.accel != target.accel {
        return Err(FleetCpuRefusal {
            code: "migration_unsupported",
            message: format!(
                "the source node runs {} and the target node {}; live migration needs the same accelerator \
                 (use fleet-move to move it powered off)",
                source.accel, target.accel
            ),
        });
    }
    if source.qemu != target.qemu {
        return Err(FleetCpuRefusal {
            code: "migration_incompatible",
            message: format!(
                "the source node runs QEMU {} and the target node QEMU {}; live migration needs the same \
                 version (use fleet-move to move it powered off)",
                source.qemu, target.qemu
            ),
        });
    }
    let host_or_max = matches!(resolved.model.as_str(), "host" | "max");
    if host_or_max {
        let same_catalog = !source.catalog.is_empty() && source.catalog == target.catalog;
        let tcg = Accel::parse(&target.accel) == Some(Accel::Tcg);
        if !(same_catalog || tcg || force) {
            return Err(FleetCpuRefusal {
                code: "cpu_incompatible",
                message: format!(
                    "the VM runs the {} CPU model and the target node has a different CPU catalog; \
                     an administrator may force it",
                    resolved.model
                ),
            });
        }
    }
    let Some(catalog) = catalog else {
        if host_or_max && resolved.flags.is_empty() {
            return Ok(());
        }
        return Err(FleetCpuRefusal {
            code: "cpu_incompatible",
            message: "the target node has no CPU catalog yet".into(),
        });
    };
    crate::cpu::can_run(resolved, catalog).map_err(|m| FleetCpuRefusal {
        code: "cpu_incompatible",
        message: m.to_string(),
    })
}

/// 예약 요청의 디스크 하나(설계 §8.3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FleetIncomingDisk {
    /// 볼륨 id(대상도 같은 id)
    pub volume: Uuid,
    /// 볼륨 이름(대상도 같은 이름 — VM 디스크가 이름으로 가리킨다)
    pub name: String,
    pub size_bytes: u64,
    pub format: ImageFormat,
    /// 원본 풀의 정체(NFS·RBD·sanlock 공유 LVM, [`crate::storage::pool_identity`]). 대상 풀과 같으면 같은 저장소 모드.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub pool_identity: Option<String>,
    /// 대상 풀 이름
    pub target_pool: String,
    /// 원본 풀이 공유 LVM이면 그 VG를 준비한 원본 노드들의 sanlock host_id(계획 91-4 §9.3 — 대상이 자기 노드들의 host_id와
    /// 겹치면 409 `lock_host_conflict`). 원본 노드 가운데 host_id를 모르는 것이 있으면 없다(대상은 같은 VG면 409
    /// `same_volume_group`). 공유 LVM이 아니면 없고 쓰지 않는다(기능 `lvm-shared-identity`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub lock_host_ids: Option<Vec<u16>>,
    /// 원본 풀이 공유 LVM이면 그 VG UUID(잠금 종류와 상관없이 — dlm VG도). 대상이 같은 VG에 복사하려 하면(같은 이름 LV가
    /// 부딪침) 미리 409 `same_volume_group`으로 막는 근거(계획 91-4 §9.3 4). 공유 LVM이 아니면 없고 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub volume_group_uuid: Option<String>,
}

/// 두 클러스터의 sanlock host_id 가운데 겹치는 것(계획 91-4 §9.3 2, 순수 — 작은 차례, 겹침 없으면 빔). 같은 VG를 보는 모든
/// 호스트의 host_id는 서로 달라야 sanlock이 LV 잠금을 지킨다.
pub fn lock_hosts_conflict(a: &[u16], b: &[u16]) -> Vec<u16> {
    let b: std::collections::BTreeSet<u16> = b.iter().copied().collect();
    let common: std::collections::BTreeSet<u16> =
        a.iter().copied().filter(|h| b.contains(h)).collect();
    common.into_iter().collect()
}

/// 대상 풀이 원본과 같은 공유 VG를 볼 때의 판정 입력(계획 91-4 §9.3)
#[derive(Debug, Clone)]
pub struct SameVgCheck<'a> {
    /// 디스크 이름(글에)
    pub disk: &'a str,
    /// 대상 VG 이름(글에)
    pub vg: &'a str,
    /// 두 정체(`lvm-shared://<UUID>`)가 같다 — sanlock VG
    pub identity_matches: bool,
    /// 대상이 원본 클러스터를 원격으로 등록했다(같은 CA 지문)
    pub trusted: bool,
    /// 대상 클러스터의 모든 노드가 `lvm-shared-identity`를 안다
    pub feature: bool,
    /// 원본이 보낸 host_id(없으면 원본이 옛 판이거나 모름)
    pub source_hosts: Option<&'a [u16]>,
    /// 대상 클러스터에서 그 VG를 준비한 노드들의 host_id(하나라도 모르면 없음)
    pub target_hosts: Option<&'a [u16]>,
}

/// 같은 VG를 보는 디스크의 모드(계획 91-4 §9.3, 순수): 정체가 같고(sanlock) 서로 등록했고 기능이 있고 양쪽 host_id를 모두
/// 알고 겹치지 않으면 같은 저장소(`Shared`). host_id가 겹치면 409 `lock_host_conflict`. 그 밖(dlm VG·등록 안 함·섞인 판·
/// host_id 모름)은 복사가 같은 VG에 같은 이름 LV를 만들려다 부딪치므로 409 `same_volume_group`.
pub fn same_vg_mode(c: &SameVgCheck<'_>) -> Result<FleetDiskMode, IncomingRefusal> {
    let (disk, vg) = (c.disk, c.vg);
    let blocked = |why: String| {
        refuse(
            "same_volume_group",
            format!(
                "disk {disk:?}: both clusters see volume group {vg:?}; copying into it would collide with the source \
                 volume — {why}"
            ),
        )
    };
    if !c.identity_matches {
        return Err(blocked(
            "only sanlock volume groups can be handed over between clusters (dlm locks are per cluster); \
             map the disk to another storage pool"
                .into(),
        ));
    }
    if !c.trusted {
        return Err(blocked(
            "register the source cluster as a remote in this cluster to hand the volume over without copying".into(),
        ));
    }
    if !c.feature {
        return Err(blocked(
            "this cluster is being upgraded; try again when every node runs the new version".into(),
        ));
    }
    let Some(source) = c.source_hosts else {
        return Err(blocked(
            "the source cluster did not report the lvmlockd host_id of its nodes (upgrade it, or set local/host_id \
             on every node)"
                .into(),
        ));
    };
    let Some(target) = c.target_hosts else {
        return Err(blocked(
            "a node of this cluster has not reported its lvmlockd host_id (set local/host_id in lvmlocal.conf)".into(),
        ));
    };
    let clash = lock_hosts_conflict(source, target);
    if !clash.is_empty() {
        let ids: Vec<String> = clash.iter().map(u16::to_string).collect();
        return Err(refuse(
            "lock_host_conflict",
            format!(
                "host_id {} {} used by nodes in both clusters; give every host that sees volume group {vg:?} its own \
                 host_id (lvmlocal.conf local/host_id)",
                ids.join(", "),
                if clash.len() == 1 { "is" } else { "are" }
            ),
        ));
    }
    Ok(FleetDiskMode::Shared)
}

/// 예약 요청의 VM(설계 §8.3 — 스펙은 원본 그대로, 맵은 대상이 적용)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FleetIncomingVm {
    pub id: Uuid,
    /// 대상에서 쓸 이름(원본 이름 또는 바꾼 이름)
    pub name: String,
    pub spec: VmSpec,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub labels: BTreeMap<String, String>,
}

/// `POST /fleet/incoming` 본문(설계 §8.3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FleetIncomingRequest {
    /// 규약 판([`INCOMING_PROTOCOL`]). 모르면 409 `fleet_protocol_unsupported`.
    pub protocol: u32,
    pub from: FleetOrigin,
    pub vm: FleetIncomingVm,
    /// 대상 노드(id 또는 이름). 없으면 대상이 고른다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub node: Option<String>,
    /// 대상 폴더(id). 없으면 루트.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub folder: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub disks: Vec<FleetIncomingDisk>,
    /// 원본 네트워크 이름 → 대상 네트워크 이름(없는 이름은 같은 이름)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub networks: BTreeMap<String, String>,
    /// 원본 보안 그룹 이름 → 대상 보안 그룹 이름
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub security_groups: BTreeMap<String, String>,
    /// 원본 네트워크 이름 → L2 모양(L2 이어짐 판정용)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub network_l2: BTreeMap<String, NetworkL2>,
    /// 원본 보안 그룹 이름 → 규칙 해시(대상 그룹과 다르면 경고)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub security_group_rules: BTreeMap<String, String>,
    /// 켤 때 해석한 CPU(꺼진 채 옮기기는 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub cpu_resolved: Option<ResolvedCpu>,
    /// 원본 노드의 QEMU 판·가속기·카탈로그(라이브만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub source_cpu: Option<FleetSourceCpu>,
    /// `host`·`max` CPU 막기를 넘긴다(원본 쪽 admin만 — 원본이 보고 보낸다)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub force_cpu: bool,
    /// 원본 QEMU의 실행 중 하드웨어 기록(라이브만, 90-7): 받는 QEMU를 원본과 같은 모양(CPU·NUMA·장치·CD-ROM)으로 켠다.
    /// 대상이 맵을 적용해(NIC 네트워크·보안 그룹) 예약 기록의 `status.hardware`로 둔다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub hardware: Option<RunningHardware>,
    /// SDN NIC 주소를 대상 IPAM에서 새로 받는다(꺼진 채 옮기기만 — 계획 90-8)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub new_ips: bool,
}

/// 미리 보기 디스크 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetPreviewDisk {
    pub volume: Uuid,
    pub mode: FleetDiskMode,
    /// 대상 풀
    pub pool: String,
    pub format: ImageFormat,
    /// 옮길 바이트(같은 저장소면 0)
    pub bytes: u64,
}

/// 미리 보기 NIC 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetPreviewNic {
    pub index: usize,
    /// 대상 네트워크 이름
    pub network: String,
    pub l2: L2,
    /// 주소(SDN IPAM)를 그대로 쓰는지
    pub ip_kept: bool,
}

/// 클러스터 사이 옮기기 미리 보기(설계 §8.1 1). 대상의 `dry_run`이 대상 쪽을, 원본이 원본 쪽 경고를 더한다.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetMigratePreview {
    /// 대상 노드 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub target_node: Option<Uuid>,
    /// 대상 노드 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub target_node_name: Option<String>,
    #[serde(default)]
    pub disks: Vec<FleetPreviewDisk>,
    #[serde(default)]
    pub nics: Vec<FleetPreviewNic>,
    #[serde(default)]
    pub warnings: Vec<String>,
    /// 막는 까닭(지금은 늘 비어 있다 — 막히면 409로 답한다)
    #[serde(default)]
    pub blocked: Vec<String>,
}

/// 예약 응답(설계 §8.3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetReservation {
    /// 통로 표(HMAC, 예약이 끝나면 무효)
    pub ticket: String,
    /// 통로를 열 주소(대상 노드의 API `https://<주소>` — 원본은 그 뒤에 원격 URL을 붙여 앞에서부터 시도한다)
    #[serde(default)]
    pub endpoints: Vec<String>,
    pub target_node: Uuid,
    #[serde(default)]
    pub disks: Vec<IncomingDisk>,
    pub lease_secs: u64,
    /// 대상 쪽 경고(L2·보안 그룹 규칙 다름·빠진 것)
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// 받는 쪽 예약의 지금 모습(`GET /fleet/incoming/{vm}`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum FleetIncomingPhase {
    Preparing,
    Ready,
    Aborting,
    /// VM이 이 클러스터 것이 됐다(확정됨)
    Committed,
    /// 그 VM의 기록이 없다(되돌렸거나 예약한 적 없음)
    Absent,
}

/// `GET /fleet/incoming/{vm}` 응답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetIncomingStatus {
    pub vm: Uuid,
    pub phase: FleetIncomingPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub task: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub lease_until: Option<u64>,
}

/// renew·wait·commit·abort 본문: 예약한 Task
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FleetIncomingTask {
    pub task: Uuid,
}

/// `POST /vms/{key}/fleet-migrate` 본문(설계 §11)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FleetMigrateRequest {
    /// 대상 `Remote`(id 또는 이름)
    pub remote: String,
    /// 대상 노드(id 또는 이름, 대상 클러스터의 것)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub node: Option<String>,
    /// 대상 폴더 id(대상 클러스터의 것)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub folder: Option<Uuid>,
    /// 대상에서 쓸 이름(없으면 원본 이름)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub name: Option<String>,
    /// 원본 풀 이름 → 대상 풀 이름(없는 이름은 같은 이름)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub pools: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub networks: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub security_groups: BTreeMap<String, String>,
    /// 원본 GPU 풀 이름 → 대상 GPU 풀 이름(없는 이름은 같은 이름 — 계획 94-5)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpu_pools: BTreeMap<String, String>,
    /// 통로 대역폭 상한(MiB/s, 0·없음 = 설정값)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub bandwidth_mib: Option<u64>,
    /// `host`·`max` CPU 막기를 넘긴다(admin)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub force_cpu: bool,
    /// SDN NIC 주소를 대상 IPAM에서 새로 받는다(꺼진 채 옮기기 `fleet-move`만 — 라이브는 주소를 바꿀 수 없다)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub new_ips: bool,
    /// 확정 뒤 대상 클러스터에서 켠다(꺼진 채 옮기기만 — 켜지 못해도 옮기기는 성공, 경고)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub start: bool,
}

/// 예약 전이를 막은 까닭(`code`는 409 오류 코드)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingRefusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse(code: &'static str, message: impl Into<String>) -> IncomingRefusal {
    IncomingRefusal {
        code,
        message: message.into(),
    }
}

/// 예약이 그 Task의 것인지 보고 예약을 돌려준다(아니면 409 `incoming_aborted` — 다른 예약이거나 이미 끝남)
fn owned(status: &VmStatus, task: Uuid) -> Result<&FleetIncoming, IncomingRefusal> {
    match &status.incoming {
        Some(i) if i.from.task == task => Ok(i),
        _ => Err(refuse(
            "incoming_aborted",
            "there is no reservation of this task for the VM (it was aborted or never made)",
        )),
    }
}

/// 확정 전이(설계 §8.8, 순수): 그 Task의 예약이 `ready`이고 임대 안이면 `phase: running`·`incoming` 지움·
/// `firmware_node = node`(UEFI)인 새 status. 되돌리는 중이면 409 `incoming_aborted`, 임대가 지났으면 409
/// `lease_expired`, 아직 준비 중이면 409 `incoming_not_ready`. 쓰는 쪽은 읽은 revision으로 확인 쓰기를 한다 — 되돌림의
/// 첫 쓰기([`abort_transition`])와 같은 기록을 다투므로 둘 중 하나만 이긴다.
pub fn commit_transition(
    status: &VmStatus,
    task: Uuid,
    node: Uuid,
    uefi: bool,
    now: u64,
) -> Result<VmStatus, IncomingRefusal> {
    let incoming = owned(status, task)?;
    match incoming.state {
        FleetIncomingState::Aborting => {
            return Err(refuse(
                "incoming_aborted",
                "the reservation is being rolled back",
            ));
        }
        FleetIncomingState::Preparing => {
            return Err(refuse(
                "incoming_not_ready",
                "the target node is not ready to receive the VM yet",
            ));
        }
        FleetIncomingState::Ready => {}
    }
    if incoming.lease_until <= now {
        return Err(refuse(
            "lease_expired",
            "the reservation lease has expired; the target cluster rolls it back",
        ));
    }
    let mut next = status.clone();
    next.incoming = None;
    next.phase = crate::vm::VmPhase::Running;
    next.node = Some(node);
    if uefi {
        next.firmware_node = Some(node);
    }
    Ok(next)
}

/// 되돌림의 첫 쓰기(설계 §8.3 임대, 순수): 그 예약을 `aborting`으로. 이미 되돌리는 중이면 `None`(쓸 것 없음). `task`가
/// `None`이면(리더 정리) 임대가 지난 예약만 되돌린다 — 아직 임대 안이면 409 `lease_active`.
pub fn abort_transition(
    status: &VmStatus,
    task: Option<Uuid>,
    now: u64,
) -> Result<Option<VmStatus>, IncomingRefusal> {
    let incoming = match task {
        Some(task) => owned(status, task)?,
        None => status
            .incoming
            .as_ref()
            .ok_or_else(|| refuse("incoming_aborted", "the VM has no reservation"))?,
    };
    if incoming.state == FleetIncomingState::Aborting {
        return Ok(None);
    }
    if task.is_none() && incoming.lease_until > now {
        return Err(refuse(
            "lease_active",
            "the reservation lease is still active",
        ));
    }
    let mut next = status.clone();
    if let Some(i) = &mut next.incoming {
        i.state = FleetIncomingState::Aborting;
    }
    Ok(Some(next))
}

/// 임대 늘리기(순수): 그 Task의 예약이 되돌리는 중이 아니고 임대 안이면 `lease_until = now + LEASE_SECS`
pub fn renew_transition(
    status: &VmStatus,
    task: Uuid,
    now: u64,
) -> Result<VmStatus, IncomingRefusal> {
    let incoming = owned(status, task)?;
    if incoming.state == FleetIncomingState::Aborting {
        return Err(refuse(
            "incoming_aborted",
            "the reservation is being rolled back",
        ));
    }
    if incoming.lease_until <= now {
        return Err(refuse(
            "lease_expired",
            "the reservation lease has expired; the target cluster rolls it back",
        ));
    }
    let mut next = status.clone();
    if let Some(i) = &mut next.incoming {
        i.lease_until = now + LEASE_SECS;
    }
    Ok(next)
}

/// 받는 쪽 VM 기록이 보이는 예약의 모습(`GET /fleet/incoming/{vm}`). VM 기록이 없으면 `Absent`, 예약 없는 기록은
/// `Committed`(같은 id는 예약만이 만든다).
pub fn incoming_phase(status: Option<&VmStatus>) -> FleetIncomingPhase {
    match status {
        None => FleetIncomingPhase::Absent,
        Some(s) => match &s.incoming {
            None => FleetIncomingPhase::Committed,
            Some(i) => match i.state {
                FleetIncomingState::Preparing => FleetIncomingPhase::Preparing,
                FleetIncomingState::Ready => FleetIncomingPhase::Ready,
                FleetIncomingState::Aborting => FleetIncomingPhase::Aborting,
            },
        },
    }
}

// ---------------------------------------------------------------------------------------------------------------
// 라이브 옮기기 Task(90-7): 하드웨어 맵·`in_doubt` 판정·옮기기 목록·풀기
// ---------------------------------------------------------------------------------------------------------------

/// 원본 QEMU의 하드웨어 기록에 맵을 적용한다(설계 §8.5, 순수): NIC 네트워크·보안 그룹 이름을 대상 이름으로, 호스트 배치는
/// 지운다(대상 노드가 고른다). 디스크 이름·MAC·주소는 같다.
pub fn map_hardware(
    hw: &RunningHardware,
    networks: &BTreeMap<String, String>,
    security_groups: &BTreeMap<String, String>,
) -> RunningHardware {
    let mut out = hw.clone();
    for nic in &mut out.nics {
        nic.network = mapped(networks, &nic.network).to_string();
        for g in &mut nic.security_groups {
            *g = mapped(security_groups, g).to_string();
        }
    }
    out.host_placement = None;
    out
}

/// commit 뒤 원본이 대상에 물어 얻은 판정(설계 §8.9)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitVerdict {
    /// 대상이 확정했다 — 원본을 정리한다.
    Committed,
    /// 확정되지 않았음이 확실하다(되돌렸거나, 없거나, 아직 준비 중·준비됨이라 되돌림을 보낼 수 있다) — 원본을 다시 돌린다.
    NotCommitted,
    /// 아직 모른다(대상에 닿지 못함·다른 Task의 예약) — 다시 묻는다.
    Unknown,
}

/// commit 응답이 모호할 때 `GET /fleet/incoming/{vm}`의 답으로 판정한다(설계 §8.9, 순수). 그 Task의 예약이 `ready`·
/// `preparing`이면 commit이 닿지 않은 것이다 — 되돌림(`abort`)을 보내 확정을 막은 뒤에만 원본을 돌린다(부르는 쪽). 다른
/// Task의 예약이면 모른다(같은 id로 다른 옮기기 — 사람이 볼 일).
pub fn commit_verdict(status: Option<&FleetIncomingStatus>, task: Uuid) -> CommitVerdict {
    let Some(s) = status else {
        return CommitVerdict::Unknown;
    };
    match s.phase {
        FleetIncomingPhase::Committed => CommitVerdict::Committed,
        FleetIncomingPhase::Absent | FleetIncomingPhase::Aborting => CommitVerdict::NotCommitted,
        FleetIncomingPhase::Preparing | FleetIncomingPhase::Ready if s.task == Some(task) => {
            CommitVerdict::NotCommitted
        }
        FleetIncomingPhase::Preparing | FleetIncomingPhase::Ready => CommitVerdict::Unknown,
    }
}

/// 옮기기 방향
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum FleetMoveDirection {
    /// 이 클러스터에서 다른 클러스터로
    Out,
    /// 다른 클러스터에서 이 클러스터로
    In,
}

/// `GET /fleet/moves`의 줄 하나(설계 §11 — 진행 중 + 30일)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetMoveRow {
    pub vm: Uuid,
    /// VM 이름(끝난 옮기기는 Task의 대상 이름)
    pub name: String,
    pub direction: FleetMoveDirection,
    /// 상대 클러스터(나감: 원격 이름, 들어옴: 원본 클러스터 이름)
    pub peer: String,
    /// 옮기기 Task(들어옴은 원본 클러스터의 Task)
    pub task: Uuid,
    /// 진행 중이면 단계(`reserving|copying|migrating|committing|finalizing|in-doubt`, 들어옴은 `preparing|ready|aborting`),
    /// 끝났으면 `succeeded|failed`
    pub state: String,
    /// 진행 단계(Task 진행률 `stage`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub stage: Option<String>,
    #[serde(default)]
    pub done_bytes: u64,
    #[serde(default)]
    pub total_bytes: u64,
    /// 시작 시각(유닉스 초, 모르면 0)
    #[serde(default)]
    pub started_at: u64,
    /// 끝난 시각(유닉스 초, 진행 중이면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub finished_at: Option<u64>,
    /// 실패 까닭(끝난 실패만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

/// `POST /vms/{key}/fleet-migrate/resolve` 본문(설계 §8.9 `in_doubt` 풀기)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FleetResolveRequest {
    /// `keep-source`(admin): 대상에 묻지 않고 원본을 다시 돌린다 — 대상이 확정했다면 두 벌이 돈다. 확인 글로 이 값을 그대로
    /// 적는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub force: Option<String>,
}

/// 강제 풀기의 확인 값
pub const FORCE_KEEP_SOURCE: &str = "keep-source";

/// 풀기 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetResolveResult {
    pub vm: Uuid,
    /// `committed`(대상이 확정 — 원본을 정리한다)·`rolled-back`(확정 안 됨 — 원본을 다시 돌린다)·`kept-source`(강제)
    pub outcome: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 계획 91-4: host_id 겹침은 작은 차례로 한 번씩, 없으면 빔.
    #[test]
    fn lock_host_ids_conflict_table() {
        assert_eq!(lock_hosts_conflict(&[1, 2], &[3, 4]), Vec::<u16>::new());
        assert_eq!(lock_hosts_conflict(&[3, 1, 2, 3], &[3, 2, 9]), [2, 3]);
        assert_eq!(lock_hosts_conflict(&[], &[1]), Vec::<u16>::new());
        assert_eq!(lock_hosts_conflict(&[1], &[]), Vec::<u16>::new());
    }

    /// 계획 91-4 §9.3: 같은 VG를 보는 디스크의 판정 차례 — 정체(sanlock)·등록·기능·원본 host_id·대상 host_id·겹침.
    #[test]
    fn same_vg_mode_table() {
        let ok = SameVgCheck {
            disk: "web-root",
            vg: "san",
            identity_matches: true,
            trusted: true,
            feature: true,
            source_hosts: Some(&[1, 2]),
            target_hosts: Some(&[3, 4]),
        };
        assert_eq!(same_vg_mode(&ok), Ok(FleetDiskMode::Shared));
        let refused = |c: SameVgCheck<'_>| same_vg_mode(&c).unwrap_err();
        let r = refused(SameVgCheck {
            target_hosts: Some(&[2, 3]),
            ..ok.clone()
        });
        assert_eq!(r.code, "lock_host_conflict");
        assert!(
            r.message
                .starts_with("host_id 2 is used by nodes in both clusters"),
            "{}",
            r.message
        );
        assert!(r.message.contains("\"san\""), "{}", r.message);
        let r = refused(SameVgCheck {
            target_hosts: Some(&[1, 2]),
            ..ok.clone()
        });
        assert!(
            r.message.starts_with("host_id 1, 2 are used"),
            "{}",
            r.message
        );
        for (c, why) in [
            (
                SameVgCheck {
                    identity_matches: false,
                    ..ok.clone()
                },
                "only sanlock",
            ),
            (
                SameVgCheck {
                    trusted: false,
                    ..ok.clone()
                },
                "register the source cluster",
            ),
            (
                SameVgCheck {
                    feature: false,
                    ..ok.clone()
                },
                "being upgraded",
            ),
            (
                SameVgCheck {
                    source_hosts: None,
                    ..ok.clone()
                },
                "source cluster did not report",
            ),
            (
                SameVgCheck {
                    target_hosts: None,
                    ..ok.clone()
                },
                "has not reported its lvmlockd host_id",
            ),
        ] {
            let r = refused(c);
            assert_eq!(r.code, "same_volume_group");
            assert!(
                r.message.contains("both clusters see volume group \"san\""),
                "{}",
                r.message
            );
            assert!(r.message.contains(why), "{}", r.message);
        }
    }

    /// 계획 91-4: 공유 LVM 칸이 없는 예약 디스크는 옛 바이트 그대로(옛 대상이 `deny_unknown_fields`로 거절하지 않게).
    #[test]
    fn incoming_disk_lvm_fields_are_optional() {
        let old = serde_json::json!({
            "volume": Uuid::nil(), "name": "d", "size_bytes": 1, "format": "raw", "target_pool": "p"
        });
        let disk: FleetIncomingDisk = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(disk.lock_host_ids, None);
        assert_eq!(disk.volume_group_uuid, None);
        assert_eq!(serde_json::to_value(&disk).unwrap(), old);
    }
    use crate::cpu::CpuSource;

    #[test]
    fn commit_verdicts() {
        let task = Uuid::now_v7();
        let st = |phase, t: Option<Uuid>| FleetIncomingStatus {
            vm: Uuid::nil(),
            phase,
            task: t,
            lease_until: None,
        };
        use FleetIncomingPhase::*;
        let cases = [
            (Some(st(Committed, None)), CommitVerdict::Committed),
            (Some(st(Absent, None)), CommitVerdict::NotCommitted),
            (Some(st(Aborting, Some(task))), CommitVerdict::NotCommitted),
            (Some(st(Ready, Some(task))), CommitVerdict::NotCommitted),
            (Some(st(Preparing, Some(task))), CommitVerdict::NotCommitted),
            (
                Some(st(Ready, Some(Uuid::now_v7()))),
                CommitVerdict::Unknown,
            ),
            (None, CommitVerdict::Unknown),
        ];
        for (status, want) in cases {
            assert_eq!(commit_verdict(status.as_ref(), task), want, "{status:?}");
        }
    }

    #[test]
    fn hardware_maps_rename_nics_and_drop_the_placement() {
        let hw: RunningHardware = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "firmware": "bios", "machine": "virt",
            "nics": [{ "network": "lan", "model": "virtio", "security_groups": ["web"] }],
            "host_placement": { "node": Uuid::nil() }
        }))
        .unwrap();
        let out = map_hardware(
            &hw,
            &BTreeMap::from([("lan".into(), "lan-b".into())]),
            &BTreeMap::from([("web".into(), "web-b".into())]),
        );
        assert_eq!(out.nics[0].network, "lan-b");
        assert_eq!(out.nics[0].security_groups, vec!["web-b".to_string()]);
        assert_eq!(out.host_placement, None);
    }

    #[test]
    fn cold_channels_and_vars_fit() {
        assert_eq!(cold_disk_channel(3), "nbd:3");
        assert!(valid_channel(&cold_disk_channel(15)));
        assert_eq!(cold_channel("nbd:0"), Some(Some(0)));
        assert_eq!(cold_channel(CHANNEL_UEFI_VARS), Some(None));
        assert_eq!(cold_channel(CHANNEL_TPM), Some(None));
        // 라이브 채널·이상한 차례는 꺼진 채 옮기기 채널이 아니다
        assert_eq!(cold_channel("nbd"), None);
        assert_eq!(cold_channel("migration"), None);
        assert_eq!(cold_channel("nbd:x"), None);
        assert!(vars_fit(540_672, Some(540_672)).is_ok());
        assert!(vars_fit(540_672, None).is_ok());
        let e = vars_fit(131_072, Some(540_672)).unwrap_err();
        assert!(e.contains("131072") && e.contains("540672"), "{e}");
        let r: FileReceipt = serde_json::from_str(r#"{"kept":true}"#).unwrap();
        assert_eq!(
            r,
            FileReceipt {
                kept: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn channel_names() {
        for ok in ["migration", "nbd", "file:uefi-vars", "file:tpm", "a_1"] {
            assert!(valid_channel(ok), "{ok}");
        }
        for bad in ["", "../x", "a/b", "a.sock", "Nbd", "a b", &"x".repeat(49)] {
            assert!(!valid_channel(bad), "{bad}");
        }
    }

    fn origin(task: Uuid) -> FleetOrigin {
        FleetOrigin {
            cluster: "a".into(),
            cluster_id: Uuid::nil(),
            ca_fingerprint: "ab".repeat(32),
            vm: Uuid::nil(),
            task,
            user: "admin".into(),
        }
    }

    fn reserved(task: Uuid, state: FleetIncomingState, lease_until: u64) -> VmStatus {
        VmStatus {
            phase: crate::vm::VmPhase::Incoming,
            incoming: Some(FleetIncoming {
                from: origin(task),
                lease_until,
                ticket_id: Uuid::nil(),
                disks: vec![],
                state,
            }),
            ..VmStatus::default()
        }
    }

    #[test]
    fn l2_table() {
        use NetworkL2::*;
        let cases = [
            (User, User, L2::Same),
            (User, Bridge { vlan: None }, L2::Different),
            (Bridge { vlan: None }, Bridge { vlan: None }, L2::Unknown),
            (
                Bridge { vlan: Some(7) },
                Bridge { vlan: Some(7) },
                L2::Unknown,
            ),
            (
                Bridge { vlan: Some(7) },
                Bridge { vlan: Some(8) },
                L2::Different,
            ),
            (
                Provider { vlan: Some(7) },
                Provider { vlan: Some(7) },
                L2::Same,
            ),
            (Provider { vlan: None }, Provider { vlan: None }, L2::Same),
            (
                Provider { vlan: Some(7) },
                Provider { vlan: None },
                L2::Different,
            ),
            (
                Bridge { vlan: Some(7) },
                Provider { vlan: Some(7) },
                L2::Unknown,
            ),
            (Overlay, Overlay, L2::Different),
            (Bridge { vlan: None }, Overlay, L2::Different),
        ];
        for (a, b, want) in cases {
            assert_eq!(l2_continuity(a, b), want, "{a:?} → {b:?}");
        }
    }

    #[test]
    fn network_shapes() {
        let bridge: NetworkSpec = serde_json::from_value(serde_json::json!({
            "bridge": "vmbr0", "vlan": 7
        }))
        .unwrap();
        assert_eq!(
            network_l2(Some(&bridge)),
            NetworkL2::Bridge { vlan: Some(7) }
        );
        let vxlan: NetworkSpec =
            serde_json::from_value(serde_json::json!({ "vxlan": { "vni": 5 } })).unwrap();
        assert_eq!(network_l2(Some(&vxlan)), NetworkL2::Overlay);
        let sdn: NetworkSpec = serde_json::from_value(serde_json::json!({ "sdn": {} })).unwrap();
        assert_eq!(network_l2(Some(&sdn)), NetworkL2::Overlay);
        let provider: NetworkSpec = serde_json::from_value(serde_json::json!({
            "sdn": { "provider": { "physnet": "lan", "vlan": 9 } }
        }))
        .unwrap();
        assert_eq!(
            network_l2(Some(&provider)),
            NetworkL2::Provider { vlan: Some(9) }
        );
        assert_eq!(network_l2(None), NetworkL2::User);
        // 직렬화 모양(요청 본문)
        assert_eq!(
            serde_json::to_value(NetworkL2::Bridge { vlan: Some(7) }).unwrap(),
            serde_json::json!({ "kind": "bridge", "vlan": 7 })
        );
    }

    #[test]
    fn maps_rename_networks_and_groups_and_drop_cluster_bound_fields() {
        let spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 },
            "memory_mib": 256,
            "machine": "virt",
            "node": Uuid::now_v7(),
            "folder": Uuid::now_v7(),
            "placement": { "pinned": true },
            "nics": [
                { "network": "lan", "model": "virtio", "mac": "52:54:00:00:00:01", "security_groups": ["web"] },
                { "network": "keep", "model": "virtio" }
            ]
        }))
        .unwrap();
        let networks = BTreeMap::from([("lan".to_string(), "lan-b".to_string())]);
        let groups = BTreeMap::from([("web".to_string(), "web-b".to_string())]);
        let node = Uuid::now_v7();
        let (out, warnings) = apply_maps(&spec, &networks, &groups, Some(node), None);
        assert_eq!(out.nics[0].network, "lan-b");
        assert_eq!(out.nics[0].security_groups, vec!["web-b".to_string()]);
        assert_eq!(out.nics[0].mac, spec.nics[0].mac);
        assert_eq!(out.nics[1].network, "keep");
        assert_eq!(out.node, Some(node));
        assert_eq!(out.folder, None);
        assert_eq!(out.placement, None);
        assert_eq!(warnings.len(), 1, "{warnings:?}");

        // 신뢰된 노드 요구(계획 205)는 남기고 고정만 버린다.
        let mut trusted = spec.clone();
        trusted.placement.as_mut().unwrap().trusted_host = true;
        let (out, warnings) = apply_maps(&trusted, &networks, &groups, Some(node), None);
        let kept = out.placement.unwrap();
        assert!(kept.trusted_host && !kept.pinned);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    fn cpu(model: &str) -> ResolvedCpu {
        ResolvedCpu {
            model: model.into(),
            flags: BTreeMap::new(),
            enforce: false,
            source: CpuSource::Spec,
            dropped_mask: vec![],
        }
    }

    fn node_cpu(qemu: &str, accel: &str, catalog: &str) -> NodeCpu {
        NodeCpu {
            catalog: catalog.into(),
            qemu: qemu.into(),
            accel: accel.into(),
            ..NodeCpu::default()
        }
    }

    fn src(qemu: &str, accel: &str, catalog: &str) -> FleetSourceCpu {
        FleetSourceCpu {
            qemu: qemu.into(),
            accel: accel.into(),
            catalog: catalog.into(),
        }
    }

    #[test]
    fn cpu_check_table() {
        let code = |r: Result<(), FleetCpuRefusal>| r.err().map(|e| e.code);
        // 가속기 다름 → 라이브 안 됨
        assert_eq!(
            code(fleet_cpu_check(
                &cpu("max"),
                &src("10.1.0", "kvm", "c1"),
                &node_cpu("10.1.0", "tcg", "c1"),
                None,
                false
            )),
            Some("migration_unsupported")
        );
        // QEMU 판 다름
        assert_eq!(
            code(fleet_cpu_check(
                &cpu("max"),
                &src("10.1.0", "kvm", "c1"),
                &node_cpu("10.2.0", "kvm", "c1"),
                None,
                false
            )),
            Some("migration_incompatible")
        );
        // host: 카탈로그 다르면 막고, 같거나 force면 통과
        let other = node_cpu("10.1.0", "kvm", "c2");
        let same = node_cpu("10.1.0", "kvm", "c1");
        let s = src("10.1.0", "kvm", "c1");
        assert_eq!(
            code(fleet_cpu_check(&cpu("host"), &s, &other, None, false)),
            Some("cpu_incompatible")
        );
        assert_eq!(
            code(fleet_cpu_check(&cpu("host"), &s, &same, None, false)),
            None
        );
        assert_eq!(
            code(fleet_cpu_check(&cpu("host"), &s, &other, None, true)),
            None
        );
        // 빈 카탈로그 해시는 같음으로 치지 않는다
        assert_eq!(
            code(fleet_cpu_check(
                &cpu("host"),
                &src("10.1.0", "kvm", ""),
                &node_cpu("10.1.0", "kvm", ""),
                None,
                false
            )),
            Some("cpu_incompatible")
        );
        // TCG끼리 max는 같은 QEMU 판이면 같음
        assert_eq!(
            code(fleet_cpu_check(
                &cpu("max"),
                &src("10.1.0", "tcg", "c1"),
                &node_cpu("10.1.0", "tcg", "c9"),
                None,
                false
            )),
            None
        );
        // 명명 모델인데 대상 카탈로그가 없으면 막음
        assert_eq!(
            code(fleet_cpu_check(&cpu("Haswell-v4"), &s, &same, None, false)),
            Some("cpu_incompatible")
        );
    }

    #[test]
    fn commit_and_abort_transitions() {
        let task = Uuid::now_v7();
        let node = Uuid::now_v7();
        let ready = reserved(task, FleetIncomingState::Ready, 100);
        // 확정: running·incoming 지움·firmware_node
        let next = commit_transition(&ready, task, node, true, 50).unwrap();
        assert_eq!(next.phase, crate::vm::VmPhase::Running);
        assert_eq!(next.incoming, None);
        assert_eq!(next.firmware_node, Some(node));
        assert_eq!(next.node, Some(node));
        // 다른 Task·임대 끝·준비 중·되돌리는 중
        let code = |r: Result<VmStatus, IncomingRefusal>| r.err().map(|e| e.code);
        assert_eq!(
            code(commit_transition(&ready, Uuid::now_v7(), node, false, 50)),
            Some("incoming_aborted")
        );
        assert_eq!(
            code(commit_transition(&ready, task, node, false, 100)),
            Some("lease_expired")
        );
        assert_eq!(
            code(commit_transition(
                &reserved(task, FleetIncomingState::Preparing, 100),
                task,
                node,
                false,
                50
            )),
            Some("incoming_not_ready")
        );
        let aborting = abort_transition(&ready, Some(task), 50).unwrap().unwrap();
        assert_eq!(
            aborting.incoming.as_ref().unwrap().state,
            FleetIncomingState::Aborting
        );
        assert_eq!(
            code(commit_transition(&aborting, task, node, false, 50)),
            Some("incoming_aborted")
        );
        // 되돌리기는 멱등
        assert_eq!(abort_transition(&aborting, Some(task), 50).unwrap(), None);
        // 리더 정리는 임대가 지난 것만
        assert_eq!(
            abort_transition(&ready, None, 50).unwrap_err().code,
            "lease_active"
        );
        assert!(abort_transition(&ready, None, 100).unwrap().is_some());
        // 늘리기
        let renewed = renew_transition(&ready, task, 50).unwrap();
        assert_eq!(renewed.incoming.unwrap().lease_until, 50 + LEASE_SECS);
        assert_eq!(
            code(renew_transition(&ready, task, 100)),
            Some("lease_expired")
        );
    }

    #[test]
    fn phases() {
        let task = Uuid::now_v7();
        assert_eq!(incoming_phase(None), FleetIncomingPhase::Absent);
        assert_eq!(
            incoming_phase(Some(&VmStatus::default())),
            FleetIncomingPhase::Committed
        );
        assert_eq!(
            incoming_phase(Some(&reserved(task, FleetIncomingState::Ready, 1))),
            FleetIncomingPhase::Ready
        );
    }

    #[test]
    fn status_round_trip() {
        let task = Uuid::now_v7();
        let status = reserved(task, FleetIncomingState::Preparing, 7);
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["phase"], "incoming");
        assert_eq!(json["incoming"]["state"], "preparing");
        assert_eq!(serde_json::from_value::<VmStatus>(json).unwrap(), status);
        // 비면 쓰지 않는다(옛 VM 기록 모양 그대로)
        let json = serde_json::to_value(VmStatus::default()).unwrap();
        assert!(json.get("incoming").is_none() && json.get("fleet_move").is_none());
    }
}
