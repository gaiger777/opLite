//! 여러 클러스터 한 화면(계획 90, 기능 `fleet-view`): 회원 클러스터가 허브에 답하는 요약(`GET /fleet/summary`)과 조밀한
//! 인벤토리(`GET /fleet/inventory`)의 모양. 둘 다 답하는 노드의 로컬 상태로 셈한다(리더에 묻지 않음). 허브는 요약을 자주
//! 읽고, 요약의 `inventory_etag`가 바뀌었을 때만 인벤토리를 다시 읽는다(`If-None-Match` → 304).
//!
//! 허브가 이 판을 모르는 회원의 답도 읽을 수 있게 모르는 칸은 버리고, 열거형은 모르는 값을 `other`로 받는다.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 요약·예약 본문의 규약 판. 두 클러스터의 Orbivisor 판이 달라도 이 판이 같으면 서로 읽는다.
pub const FLEET_PROTOCOL: u32 = 1;
/// 인벤토리 한 번에 싣는 줄 상한(넘으면 `truncated`)
pub const INVENTORY_MAX_ROWS: usize = 20_000;
/// 인벤토리 한 번에 싣는 줄의 JSON 바이트 상한(넘으면 `truncated`)
pub const INVENTORY_MAX_BYTES: usize = 8 << 20;

/// `GET /fleet/summary`의 응답: 이 클러스터의 작은 요약(노드 64대에서 ~16 KiB)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetSummary {
    pub cluster: FleetClusterInfo,
    /// 답한 노드가 적용한 Raft 리비전
    pub revision: u64,
    /// 이 주체에게 보이는 인벤토리의 판(`GET /fleet/inventory`의 `ETag`와 같은 값, 따옴표 없이). 바뀌었을 때만 인벤토리를
    /// 다시 읽는다.
    pub inventory_etag: String,
    /// 노드 건강 칸(이름 순)
    pub nodes: Vec<FleetNodeTile>,
    pub vms: FleetVmCounts,
    /// `firing` 경보 수
    pub alerts: FleetAlertCounts,
    pub capacity: FleetCapacity,
    pub ha: FleetHa,
    /// 노드의 orbivisord 판이 섞였다(롤링 업그레이드 중이거나 판을 적지 않은 옛 노드가 있음)
    pub upgrading: bool,
    /// 답을 만든 때(유닉스 ms, 답한 노드의 시계 — 허브는 나이를 받은 시각으로 잰다)
    pub generated_at: i64,
}

/// 요약의 클러스터 정보
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetClusterInfo {
    pub name: String,
    /// 클러스터 정보 리소스의 id(클러스터를 만들 때 정해져 바뀌지 않는다)
    pub id: Uuid,
    /// 답한 노드의 orbivisord 빌드 판
    pub version: String,
    /// 노드들 가운데 가장 낮은 판(판을 적은 노드가 없으면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub min_version: Option<String>,
    /// 모든 노드가 알리는 기능(이름 순, `GET /cluster/features`와 같은 셈)
    pub features: Vec<String>,
    /// [`FLEET_PROTOCOL`]
    pub fleet_protocol: u32,
}

/// 노드 하나의 건강 칸
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetNodeTile {
    pub id: Uuid,
    pub name: String,
    pub online: bool,
    pub maintenance: bool,
    pub role: FleetNodeRole,
    /// 지난 1분 CPU 사용률(%, 모든 코어 합 100). 부하 요약은 리더 메모리에만 있어 리더가 아닌 노드가 답하면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cpu_pct: Option<u16>,
    /// 사용 메모리(부하 요약 — `cpu_pct`와 같이 없을 수 있다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mem_used_mib: Option<u64>,
    pub mem_total_mib: u64,
    /// 이 노드에서 도는 VM 수
    pub vms_running: u32,
    /// 이 노드에 걸린 `firing` 경보 수
    pub alerts: FleetNodeAlerts,
}

/// 노드가 클러스터에 무엇으로 참여하는지(learner는 투표 멤버가 되는 중이라 `voter`로 보인다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FleetNodeRole {
    Voter,
    Observer,
    /// VM을 돌리지 않는 투표 멤버
    Witness,
    /// 이 판이 모르는 값
    #[serde(other)]
    Other,
}

/// 노드 칸의 경보 수
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetNodeAlerts {
    pub critical: u32,
    pub warning: u32,
}

/// VM 수(템플릿 빼고)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetVmCounts {
    pub total: u64,
    pub running: u64,
    /// 클러스터 안 라이브 마이그레이션 중
    pub migrating: u64,
    /// 다른 클러스터에서 옮겨 오는 중(받는 쪽 예약)
    pub incoming: u64,
}

/// 클러스터의 `firing` 경보 수
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetAlertCounts {
    pub critical: u64,
    pub warning: u64,
    pub info: u64,
}

/// 용량 합(`GET /capacity`의 `totals`와 같은 셈 — 온라인 노드와 공유 풀)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetCapacity {
    /// 만든 VM의 vCPU 합(꺼진 것 포함, 템플릿 빼고)
    pub vcpus_alloc: u64,
    /// 노드 스레드 합
    pub vcpus_total: u64,
    /// 만든 VM의 메모리 합
    pub mem_alloc_mib: u64,
    pub mem_total_mib: u64,
    /// 디스크마다 한 번 센 사용(모르면 풀마다의 합)
    pub storage_used_bytes: u64,
    pub storage_total_bytes: u64,
}

/// HA 요약
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetHa {
    pub state: FleetHaState,
    /// HA로 지키는 VM 수(`ignored` 빼고, 템플릿 빼고)
    pub protected_vms: u64,
}

/// HA 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FleetHaState {
    /// HA로 지키는 VM이 없다
    Off,
    Ok,
    /// 지키는 VM이 있는데 펜싱이 켜진 온라인 노드가 둘이 안 되거나, 지키는 VM의 노드가 오프라인이다
    Degraded,
    /// 이 판이 모르는 값
    #[serde(other)]
    Other,
}

/// `GET /fleet/inventory`의 응답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetInventory {
    /// 이 답의 판(응답 머리 `ETag`의 따옴표 안 값)
    pub etag: String,
    /// 노드·네트워크·풀·VM 차례, 종류 안에서는 이름 순
    pub rows: Vec<InventoryRow>,
    /// 상한([`INVENTORY_MAX_ROWS`]줄·[`INVENTORY_MAX_BYTES`])을 넘어 뒤쪽 줄이 빠졌다
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub truncated: bool,
}

/// 인벤토리 줄의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum InventoryKind {
    Vm,
    Node,
    Network,
    Pool,
    /// 이 판이 모르는 값
    #[serde(other)]
    Other,
}

/// 인벤토리 한 줄(없는 칸은 빠진다)
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct InventoryRow {
    pub k: InventoryKind,
    pub id: Uuid,
    pub name: String,
    /// 보이는 폴더 경로(`/team-a/prod`). 루트에 있거나 볼 수 없는 폴더에 있으면 빠진다. 노드는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder_path: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub labels: BTreeMap<String, String>,
    /// VM은 단계(`running`·`stopped`·…), 노드는 `online`·`offline`·`maintenance`, 풀은 `ok`·`unknown`(크기를 아직 모름),
    /// 네트워크는 `ok`
    pub state: String,
    /// VM이 도는(없으면 정한) 노드 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    /// VM은 NIC 주소(SDN IPAM), 노드는 API 주소의 호스트
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub ips: Vec<String>,
    /// VM NIC의 MAC
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub macs: Vec<String>,
    /// VM vCPU, 노드 CPU 수
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vcpus: Option<u32>,
    /// VM 메모리, 노드 메모리
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mem_mib: Option<u64>,
    /// 풀 백엔드(`dir`·`nfs`·`rbd`·…)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub pool_kind: Option<String>,
    /// 네트워크 종류(`bridge`·`vlan`·`vxlan`·`sdn`·`provider`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub network_kind: Option<String>,
    /// 템플릿 VM
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub template: bool,
    /// 다른 클러스터와 들고 나는 중인 VM
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub moving: Option<FleetMoving>,
}

/// 클러스터 사이로 옮기는 중인 VM 줄의 표시
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FleetMoving {
    pub dir: MoveDir,
    /// 상대 클러스터 이름
    pub peer_cluster: String,
}

/// 옮기는 방향
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MoveDir {
    /// 이 클러스터로 들어오는 중
    In,
    /// 이 클러스터에서 나가는 중
    Out,
    /// 이 판이 모르는 값
    #[serde(other)]
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 빈 칸은 빠지고, 모르는 칸·모르는 열거 값은 받는다(허브와 회원의 판이 달라도 읽힘).
    #[test]
    fn rows_are_compact_and_tolerant() {
        let row = InventoryRow {
            k: InventoryKind::Network,
            id: Uuid::from_u128(1),
            name: "lan".into(),
            folder_path: None,
            labels: BTreeMap::new(),
            state: "ok".into(),
            node: None,
            ips: vec![],
            macs: vec![],
            vcpus: None,
            mem_mib: None,
            pool_kind: None,
            network_kind: Some("bridge".into()),
            template: false,
            moving: None,
        };
        let json = serde_json::to_value(&row).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "k": "network", "id": Uuid::from_u128(1), "name": "lan", "state": "ok",
                                "network_kind": "bridge" })
        );
        let later: InventoryRow = serde_json::from_value(serde_json::json!({
            "k": "router", "id": Uuid::from_u128(2), "name": "r", "state": "ok", "new_field": 1,
            "moving": { "dir": "sideways", "peer_cluster": "b" }
        }))
        .unwrap();
        assert_eq!(later.k, InventoryKind::Other);
        assert_eq!(later.moving.unwrap().dir, MoveDir::Other);
        let inv: FleetInventory =
            serde_json::from_value(serde_json::json!({ "etag": "x", "rows": [] })).unwrap();
        assert!(!inv.truncated);
    }
}
