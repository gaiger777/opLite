//! 사용량 지표. 노드마다 5초마다 노드와 그 노드에서 도는 VM을 재고 메모리에 1시간 둔다(Raft에 쓰지 않는다).
//! 비율은 직전 측정과의 차이를 걸린 시간으로 나눈 값이고, 읽지 못한 값은 `null`이다.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// 노드 점 하나
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeSample {
    /// 측정 시각(그 노드 벽시계의 유닉스 밀리초)
    pub t: i64,
    /// CPU 사용률 %(모든 코어를 합해 100)
    pub cpu: Option<f64>,
    pub mem_used_mib: Option<u64>,
    pub mem_total_mib: Option<u64>,
    /// 실제 디스크의 읽기 바이트/초(macOS는 `null`)
    pub disk_read_bps: Option<f64>,
    pub disk_write_bps: Option<f64>,
    /// 실제 NIC의 받기 바이트/초
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
    /// 데이터 디렉터리가 있는 파일 시스템
    pub fs_used_mib: Option<u64>,
    pub fs_total_mib: Option<u64>,
    /// 인터페이스별 트래픽·오류(계획 75 — 물리·본딩·VLAN·브리지만, 노드당 [`MAX_IFACE_SAMPLES`]개까지). 실시간 표본에만
    /// 있고 기록(RRD)에는 두지 않는다. 비면(옛 노드·macOS) 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub interfaces: Vec<IfaceSample>,
    /// CPU·보드 온도의 최댓값(°C, 계획 82 — hwmon 캐시 값, NVMe·드라이브 온도 빼고). 실시간 표본에만 있고 기록(RRD)에는
    /// 두지 않는다. 없으면(센서 없음·옛 노드·macOS) 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub temp_max_c: Option<f64>,
    /// 물리(이더넷) 포트의 받기·보내기 오류 합/초(계획 82 §7.4 — 경보 지표 `net_errors`). 실시간 표본에만 있고 기록에는
    /// 두지 않는다. 없으면(이더넷 표본 없음·옛 노드·macOS) 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub net_errors: Option<f64>,
    /// 노드 전력 W(계획 93-1 — 고른 원천의 마지막 값, BMC는 60초 값이 그대로 실린다). 없으면(원천 없음·옛 노드) 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power_w: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power_source: Option<crate::power::PowerSource>,
    /// `power_w` 값의 나이(초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power_age_s: Option<u64>,
    /// 원천이 추정이다(RAPL·모델)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub power_estimated: bool,
    /// 탄소율 g CO2e/h(계획 93-2 — `power_w` × 잰 때의 탄소 강도 ÷ 1000). 전력이나 탄소 설정이 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub co2_rate: Option<f64>,
    /// `power_w`에 더한 GPU W(계획 94-6 — 원천이 RAPL·모델일 때 GPU 전력의 합, 원천 글은 `rapl+gpu`처럼 보임). 없으면 쓰지
    /// 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power_gpu_w: Option<f64>,
    /// 노드 GPU마다의 표본(계획 94-6 — 주소 순). GPU를 읽지 못하는 노드(GPU 없음·옛 노드)는 비어 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpus: Vec<GpuSample>,
    /// 하이퍼바이저가 가져간 CPU %(이 노드가 VM일 때 — `/proc/stat` steal, 계획 111-3). 실시간 표본에만 있고 기록(RRD)에는
    /// 두지 않는다. 없으면(옛 노드·macOS) 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cpu_steal: Option<f64>,
    /// I/O를 기다린 쉼 %(`/proc/stat` iowait, 계획 111-3). 실시간 표본에만 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cpu_iowait: Option<f64>,
    /// 실제 디스크의 I/O 하나당 평균 시간 ms(`/proc/diskstats` — 그 사이 I/O가 없으면 없음, 계획 111-3). 실시간 표본에만 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub disk_latency_ms: Option<f64>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// 표본 하나에 담는 인터페이스 수의 상한
pub const MAX_IFACE_SAMPLES: usize = 64;

/// 인터페이스 하나의 표본(계획 75, `/sys/class/net/<if>/statistics`의 직전 표본과의 차). 첫 표본·카운터가 되감긴
/// 표본은 값이 없다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IfaceSample {
    pub name: String,
    /// 받기 바이트/초
    pub rx_bps: Option<f64>,
    /// 보내기 바이트/초
    pub tx_bps: Option<f64>,
    /// 직전 표본 뒤 늘어난 받기 오류 수
    pub rx_errors: Option<u64>,
    pub tx_errors: Option<u64>,
    /// 직전 표본 뒤 늘어난 버린 패킷 수
    pub rx_dropped: Option<u64>,
    pub tx_dropped: Option<u64>,
}

/// VM 점 하나
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmSample {
    /// 측정 시각(그 노드 벽시계의 유닉스 밀리초)
    pub t: i64,
    /// vCPU 대비 사용률 %(vCPU가 모두 바쁘면 100). QEMU 프로세스 전체라 100을 조금 넘을 수 있다.
    pub cpu: Option<f64>,
    /// QEMU 프로세스의 RSS
    pub mem_rss_mib: Option<u64>,
    /// 모든 디스크를 합한 값
    pub disk_read_bps: Option<f64>,
    pub disk_write_bps: Option<f64>,
    pub disk_read_iops: Option<f64>,
    pub disk_write_iops: Option<f64>,
    /// 게스트 기준 받기 바이트/초(tap이 없으면 `null`)
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
    /// 추정 전력 W(계획 93-1 — 노드 W의 몫: 바쁜 몫은 CPU 시간 비, 유휴 몫은 할당 메모리 비). 노드 W를 모르면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power_w: Option<f64>,
    /// VM의 GPU마다의 표본(계획 94-6 — vGPU는 호스트 NVML, 통째 넘긴 GPU는 게스트 에이전트). 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpus: Vec<VmGpuSample>,
    /// vCPU가 돌 준비가 됐는데 호스트 CPU를 기다린 몫 %(VMware "CPU ready" — QEMU 스레드들의 schedstat 기다림 ÷ vCPU 수,
    /// 계획 111-3). 실시간 표본에만 있다. 없으면(schedstat 없는 커널·옛 노드·macOS) 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cpu_wait: Option<f64>,
    /// 노드가 되찾은 메모리(계획 188). 실시간 표본에만 있다. 되찾은 것이 없거나 cgroup을 읽지 못하면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory: Option<VmReclaimSample>,
    /// 게스트 디스크 I/O 하나당 평균 시간 ms(QMP `query-blockstats`의 읽기·쓰기 총 시간 ÷ 수 — 그 사이 I/O가 없으면 없음,
    /// 계획 111-3). 실시간 표본에만 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub disk_latency_ms: Option<f64>,
}

/// VM에서 되찾은 메모리(계획 188)
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmReclaimSample {
    /// 노드 메모리에 압축해 둔 게스트 메모리(압축하기 전 크기, zswap)
    pub compressed_mib: u64,
    /// 노드 스왑(디스크)에 내려간 게스트 메모리
    pub swapped_mib: u64,
    /// 벌룬으로 게스트에서 가져온 메모리
    pub balloon_mib: u64,
    /// 내렸다가 되읽은 바이트/초: 크면 회수가 이 VM을 느리게 한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub refault_bps: Option<f64>,
}

/// 노드 GPU 하나의 표본(계획 94-6). 읽지 못한 값은 없다(쓰지 않음).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GpuSample {
    /// PCI 주소(`0000:41:00.0`)
    pub address: String,
    /// 사용률 %(NVML·AMD `gpu_busy_percent`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub util: Option<f64>,
    /// 메모리 사용률 %(NVML — 메모리를 읽고 쓴 시간의 몫)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mem_util: Option<f64>,
    /// 프레임버퍼(VRAM) 사용·전체 MiB
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fb_used_mib: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fb_total_mib: Option<u64>,
    /// 온도 °C
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub temp_c: Option<f64>,
    /// 최대 동작 온도 °C(NVML `GPU_MAX` 문턱 — 경보 `gpu_temperature` 기본 문턱의 바탕)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub max_temp_c: Option<f64>,
    /// 전력 W
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power_w: Option<f64>,
    /// SM 클럭 MHz(Intel은 `gt_act_freq_mhz`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sm_clock_mhz: Option<f64>,
    /// ECC 정정·비정정 오류 수(드라이버를 올린 뒤의 누적 — NVML volatile)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ecc_corrected: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ecc_uncorrected: Option<u64>,
    /// opld가 켜진 뒤 본 Xid 사건(Xid 번호 순). 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub xids: Vec<XidCount>,
}

/// Xid 하나의 누적(계획 94-6)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct XidCount {
    pub xid: u64,
    pub count: u64,
    /// 마지막으로 본 때(유닉스 ms)
    pub last_t: i64,
}

/// VM GPU 지표를 어디서 읽었나
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GpuMetricSource {
    /// 호스트 NVML(vGPU 인스턴스)
    #[default]
    Host,
    /// 게스트 에이전트의 `nvidia-smi`(통째 넘긴 GPU — VM 설정 `gpu_guest_metrics`)
    Guest,
}

/// VM GPU 하나의 표본(계획 94-6)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmGpuSample {
    /// 장치 PCI 주소(할당의 `address`, 게스트 값은 게스트가 본 순서의 할당)
    pub address: String,
    /// vGPU 인스턴스(mdev UUID 또는 VF 주소)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub instance: Option<String>,
    pub source: GpuMetricSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub util: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mem_util: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fb_used_mib: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fb_total_mib: Option<u64>,
    /// 인코더·디코더 사용률 %(vGPU만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub enc_util: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub dec_util: Option<f64>,
}

/// 한 노드에 묻는 지표
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricsQuery {
    pub scope: MetricsScope,
    /// 이 `t`보다 뒤의 점만(그 노드 시계 기준). 없으면 남은 것 모두.
    pub since: Option<i64>,
}

/// 무엇의 지표인가
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MetricsScope {
    /// 그 노드 자신
    Nodes,
    /// 그 노드에서 잰 VM 하나
    Vm { id: Uuid },
    /// 그 노드에서 잰 VM 여럿(계획 80, `GET /metrics/vms`). VM마다 `since` 뒤의 점을 끝에서 `last`개까지. 옛 노드는 이
    /// 값을 풀지 못하므로 기능 `vm-metrics-list`를 알리는 노드에만 묻는다.
    Vms { ids: Vec<Uuid>, last: u32 },
}

/// 한 노드의 점들(시각 순)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeSeries {
    pub node: Uuid,
    pub samples: Vec<NodeSample>,
}

/// 한 노드에서 잰 VM 하나의 점들(시각 순)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmSeries {
    pub vm: Uuid,
    /// 잰 노드
    pub node: Uuid,
    pub samples: Vec<VmSample>,
}

/// `GET /metrics/nodes`의 응답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeMetricsResponse {
    /// 읽은 노드마다 하나(노드 이름 순)
    pub nodes: Vec<NodeSeries>,
    /// 답하지 않은 노드의 이름(정렬)
    pub unreachable: Vec<String>,
    /// 지표를 모르는 옛 노드의 이름(정렬)
    pub unsupported: Vec<String>,
}

/// `GET /vms/{key}/metrics`의 응답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmMetricsResponse {
    pub vm: Uuid,
    /// 모든 노드에서 잰 점을 시각 순으로 합친 것(마이그레이션 앞뒤가 이어진다)
    pub samples: Vec<VmSample>,
    /// 답하지 않은 노드의 이름(정렬)
    pub unreachable: Vec<String>,
    /// 지표를 모르는 옛 노드의 이름(정렬)
    pub unsupported: Vec<String>,
}

/// `GET /metrics/vms`의 VM 하나(계획 80): 할당(고정 값)과 사용(최근 점들)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmUsage {
    pub vm: Uuid,
    pub name: String,
    /// VM 상태의 단계(`running`·`stopped`…)
    pub phase: crate::vm::VmPhase,
    /// 도는 노드(VM 상태의 `node`). 꺼진 VM은 없다.
    pub node: Option<Uuid>,
    pub alloc: VmAlloc,
    pub usage: VmUsageState,
    /// `since` 뒤의 점(시각 순, 끝에서 [`VM_USAGE_POINTS`]개까지). 마지막 점이 최근 값이다. `usage`가 `ok`가 아니면 비고,
    /// `ok`여도 아직 잰 점이 없으면 빈다.
    pub samples: Vec<VmSample>,
}

/// VM의 할당(스펙에서 읽은 고정 값)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmAlloc {
    /// 켜진 vCPU 수(`sockets × cores`)
    pub vcpus: u32,
    pub memory_mib: u32,
    /// 디스크 볼륨 `size_bytes`의 합(CD-ROM 매체는 빼고, 찾지 못한 볼륨은 0)
    pub disk_bytes: u64,
}

/// VM 사용 값을 읽은 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum VmUsageState {
    /// 도는 노드에서 읽었다.
    Ok,
    /// 돌지 않는 VM(멈춤·실패·꺼지는 중 등): 사용 값이 없다.
    Stopped,
    /// 도는 노드가 답하지 않았다(꺼짐·닿지 않음·클러스터 멤버가 아님).
    Unavailable,
    /// 도는 노드가 이 읽기를 모른다(옛 노드·지표 소스가 없는 노드).
    Unsupported,
}

/// `GET /metrics/vms`의 정렬
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum VmUsageSort {
    /// 이름 순(기본)
    #[default]
    Name,
    /// 최근 CPU % 높은 순
    Cpu,
    /// 최근 메모리(RSS) 큰 순
    Memory,
    /// 최근 디스크 읽기 + 쓰기 바이트/초 큰 순
    DiskIo,
    /// 최근 네트워크 받기 + 보내기 바이트/초 큰 순
    Network,
}

/// VM마다 돌려주는 점의 최대 수(5초 × 10분)
pub const VM_USAGE_POINTS: u32 = 120;

/// `GET /metrics/vms`의 응답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmUsageResponse {
    /// 정렬한 뒤 `limit`개까지
    pub vms: Vec<VmUsage>,
    /// 거른 뒤(읽을 수 있고 `vms` 조건에 맞는) VM 수. `vms`보다 크면 `limit`에서 잘렸다.
    pub total: usize,
    /// 답하지 않은 노드의 이름(정렬). 그 노드의 VM은 `unavailable`이다.
    pub unreachable: Vec<String>,
    /// 이 읽기를 모르는 노드의 이름(정렬). 그 노드의 VM은 `unsupported`다.
    pub unsupported: Vec<String>,
}

impl VmUsage {
    /// 정렬 `sort`의 값(최근 점). 값이 없으면 `None`(맨 뒤로 간다).
    pub fn sort_value(&self, sort: VmUsageSort) -> Option<f64> {
        let last = self.samples.last()?;
        let sum = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        };
        match sort {
            VmUsageSort::Name => None,
            VmUsageSort::Cpu => last.cpu,
            VmUsageSort::Memory => last.mem_rss_mib.map(|m| m as f64),
            VmUsageSort::DiskIo => sum(last.disk_read_bps, last.disk_write_bps),
            VmUsageSort::Network => sum(last.net_rx_bps, last.net_tx_bps),
        }
        .filter(|v| v.is_finite())
    }
}

/// `vms`를 `sort`로 줄 세운다: 이름 순이면 이름, 아니면 값 큰 순(값이 없는 VM은 뒤에 이름 순).
pub fn sort_vm_usage(vms: &mut [VmUsage], sort: VmUsageSort) {
    vms.sort_by(|a, b| {
        let by_value = match (a.sort_value(sort), b.sort_value(sort)) {
            (Some(x), Some(y)) => y.total_cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        };
        by_value.then_with(|| a.name.cmp(&b.name))
    });
}

/// 기록(계획 60)의 칸 하나. snake_case 이름이 API 열 이름이고, 단위는 점과 같다(MiB 칸은 기록에서도 MiB, 비율은
/// 초당 값, CPU는 %).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MetricField {
    /// 노드·VM CPU %
    Cpu,
    /// 노드 메모리(MiB)
    MemUsed,
    MemTotal,
    /// 노드·VM 디스크 바이트/초
    DiskRead,
    DiskWrite,
    /// 노드·VM 네트워크 바이트/초
    NetRx,
    NetTx,
    /// 노드 데이터 디렉터리 파일 시스템(MiB)
    FsUsed,
    FsTotal,
    /// VM QEMU 프로세스 RSS(MiB)
    MemRss,
    /// VM 디스크 IOPS
    DiskReadIops,
    DiskWriteIops,
    /// 풀 사용량·전체(MiB). `PoolState`의 바이트를 MiB로 줄여 둔다(f32 칸에 맞게).
    PoolUsed,
    PoolTotal,
    /// 노드·VM 할당 vCPU(계획 81: 노드는 자리 잡은 VM의 합, VM은 이 노드에서 도는 동안 그 VM). 기록 때 Raft에서 센다.
    VcpusAlloc,
    /// 노드·VM 할당 메모리(MiB, 핫플러그로 늘린 몫 포함 — `hotplug::allocated_memory_mib`)
    MemAlloc,
    /// 풀 프로비전(MiB): 그 풀 볼륨 `size_bytes`의 합(로컬 풀은 이 노드의 볼륨만)
    PoolProv,
    /// 노드 전력 W(계획 93 — `power/node.rrd`에만)
    PowerW,
    /// 탄소율 g CO2e/h(잰 때의 강도, 설정이 없으면 모름)
    Co2Rate,
    /// GPU·VM GPU 사용률 %(계획 94-6 — `gpu/`·`vm-gpu/` 기록에만)
    Util,
    /// GPU·VM GPU 메모리 사용률 %
    MemUtil,
    /// 프레임버퍼 사용·전체 MiB
    FbUsedMib,
    FbTotalMib,
    /// GPU 온도 °C
    TempC,
    /// GPU SM 클럭 MHz
    SmClockMhz,
    /// GPU ECC 정정·비정정 오류 누적
    EccCorrected,
    EccUncorrected,
    /// VM GPU 인코더·디코더 사용률 %
    EncUtil,
    DecUtil,
    /// 부하 분산기의 초당 새 연결(계획 178 — `lb/` 기록에만, 노드마다 자기가 나눈 몫)
    LbNew,
    /// 부하 분산기의 열린 연결 수
    LbOpen,
    /// 부하 분산기의 클라이언트 → 멤버, 멤버 → 클라이언트 바이트/초
    LbIn,
    LbOut,
    /// 자동 확장(계획 178 — `lb-scale/` 기록에만, 그때의 리더): 쓰는 멤버 수와 멤버의 평균 CPU·메모리 %
    LbMembers,
    LbCpu,
    LbMemory,
    /// 그 칸에 있은 늘림·줄임·실패 수
    LbScaleOut,
    LbScaleIn,
    LbScaleFailed,
    /// 부하 분산 프록시(계획 178-4 — `lb-proxy/` 기록에만, 노드마다 자기 프록시의 몫): 초당 HTTP 요청, 상태 코드마다의 초당 답,
    /// 초당 실패한 TLS 연결
    LbRequests,
    Lb2xx,
    Lb3xx,
    Lb4xx,
    Lb5xx,
    LbTlsFailed,
    /// 멤버가 답한 초당 요청과, 그 요청마다 답을 기다린 시간(ms)의 초당 합. 나누면 평균 응답 시간이다(노드와 칸을 더해도 맞다).
    LbAnswered,
    LbWaitMs,
}

impl MetricField {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::MemUsed => "mem_used",
            Self::MemTotal => "mem_total",
            Self::DiskRead => "disk_read",
            Self::DiskWrite => "disk_write",
            Self::NetRx => "net_rx",
            Self::NetTx => "net_tx",
            Self::FsUsed => "fs_used",
            Self::FsTotal => "fs_total",
            Self::MemRss => "mem_rss",
            Self::DiskReadIops => "disk_read_iops",
            Self::DiskWriteIops => "disk_write_iops",
            Self::PoolUsed => "pool_used",
            Self::PoolTotal => "pool_total",
            Self::VcpusAlloc => "vcpus_alloc",
            Self::MemAlloc => "mem_alloc",
            Self::PoolProv => "pool_prov",
            Self::PowerW => "power_w",
            Self::Co2Rate => "co2_rate",
            Self::Util => "util",
            Self::MemUtil => "mem_util",
            Self::FbUsedMib => "fb_used_mib",
            Self::FbTotalMib => "fb_total_mib",
            Self::TempC => "temp_c",
            Self::SmClockMhz => "sm_clock_mhz",
            Self::EccCorrected => "ecc_corrected",
            Self::EccUncorrected => "ecc_uncorrected",
            Self::EncUtil => "enc_util",
            Self::DecUtil => "dec_util",
            Self::LbNew => "lb_new",
            Self::LbOpen => "lb_open",
            Self::LbIn => "lb_in",
            Self::LbOut => "lb_out",
            Self::LbMembers => "lb_members",
            Self::LbCpu => "lb_cpu",
            Self::LbMemory => "lb_memory",
            Self::LbScaleOut => "lb_scale_out",
            Self::LbScaleIn => "lb_scale_in",
            Self::LbScaleFailed => "lb_scale_failed",
            Self::LbRequests => "lb_requests",
            Self::Lb2xx => "lb_2xx",
            Self::Lb3xx => "lb_3xx",
            Self::Lb4xx => "lb_4xx",
            Self::Lb5xx => "lb_5xx",
            Self::LbTlsFailed => "lb_tls_failed",
            Self::LbAnswered => "lb_answered",
            Self::LbWaitMs => "lb_wait_ms",
        }
    }
}

impl std::fmt::Display for MetricField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 노드 기록의 칸(이 순서가 [`NodeSample::values`]의 순서다)
pub const NODE_FIELDS: [MetricField; 9] = [
    MetricField::Cpu,
    MetricField::MemUsed,
    MetricField::MemTotal,
    MetricField::DiskRead,
    MetricField::DiskWrite,
    MetricField::NetRx,
    MetricField::NetTx,
    MetricField::FsUsed,
    MetricField::FsTotal,
];

/// VM 기록의 칸(이 순서가 [`VmSample::values`]의 순서다)
pub const VM_FIELDS: [MetricField; 8] = [
    MetricField::Cpu,
    MetricField::MemRss,
    MetricField::DiskRead,
    MetricField::DiskWrite,
    MetricField::DiskReadIops,
    MetricField::DiskWriteIops,
    MetricField::NetRx,
    MetricField::NetTx,
];

/// 노드·VM 할당 기록의 칸(계획 81, 이 순서가 [`alloc_values`]의 순서다). 노드·VM 기록 파일과 따로 둔다 — 앞 판(계획 80)이
/// 모르는 칸 id가 든 파일을 깨진 것으로 보지 않게 기존 파일의 칸 목록은 그대로다.
pub const ALLOC_FIELDS: [MetricField; 2] = [MetricField::VcpusAlloc, MetricField::MemAlloc];

/// 풀 기록의 칸(이 순서가 [`pool_values`]의 순서다)
pub const POOL_FIELDS: [MetricField; 2] = [MetricField::PoolUsed, MetricField::PoolTotal];

/// 풀 프로비전 기록의 칸(계획 81 — [`ALLOC_FIELDS`]처럼 풀 기록 파일과 따로 둔다)
pub const PROV_FIELDS: [MetricField; 1] = [MetricField::PoolProv];

/// 노드 전력 기록의 칸(계획 93 — 이 순서가 [`NodeSample::power_values`]의 순서다). 할당처럼 따로 둔 파일(`power/node.rrd`)이다.
pub const POWER_FIELDS: [MetricField; 2] = [MetricField::PowerW, MetricField::Co2Rate];

/// GPU 기록의 칸(계획 94-6 — 장치마다 `gpu/<주소>.rrd`, 이 순서가 [`GpuSample::values`]의 순서다)
pub const GPU_FIELDS: [MetricField; 9] = [
    MetricField::Util,
    MetricField::MemUtil,
    MetricField::FbUsedMib,
    MetricField::FbTotalMib,
    MetricField::TempC,
    MetricField::PowerW,
    MetricField::SmClockMhz,
    MetricField::EccCorrected,
    MetricField::EccUncorrected,
];

/// VM GPU 기록의 칸(계획 94-6 — `vm-gpu/<id>.rrd`, VM의 모든 GPU 합, 이 순서가 [`vm_gpu_values`]의 순서다)
pub const VM_GPU_FIELDS: [MetricField; 5] = [
    MetricField::Util,
    MetricField::MemUtil,
    MetricField::FbUsedMib,
    MetricField::EncUtil,
    MetricField::DecUtil,
];

/// 부하 분산기 통신 기록의 칸(계획 178 — `lb/<id>.rrd`)
pub const LB_FIELDS: [MetricField; 4] = [
    MetricField::LbNew,
    MetricField::LbOpen,
    MetricField::LbIn,
    MetricField::LbOut,
];

/// 자동 확장 기록의 칸(계획 178 — `lb-scale/<id>.rrd`)
pub const LB_SCALE_FIELDS: [MetricField; 6] = [
    MetricField::LbMembers,
    MetricField::LbCpu,
    MetricField::LbMemory,
    MetricField::LbScaleOut,
    MetricField::LbScaleIn,
    MetricField::LbScaleFailed,
];

/// 부하 분산 프록시 기록의 칸(계획 178-4 — `lb-proxy/<id>.rrd`)
pub const LB_PROXY_FIELDS: [MetricField; 8] = [
    MetricField::LbRequests,
    MetricField::Lb2xx,
    MetricField::Lb3xx,
    MetricField::Lb4xx,
    MetricField::Lb5xx,
    MetricField::LbTlsFailed,
    MetricField::LbAnswered,
    MetricField::LbWaitMs,
];

const MIB: f64 = 1024.0 * 1024.0;

fn f(v: Option<f64>) -> Option<f32> {
    v.filter(|v| v.is_finite()).map(|v| v as f32)
}

fn m(v: Option<u64>) -> Option<f32> {
    v.map(|v| v as f32)
}

impl NodeSample {
    /// [`NODE_FIELDS`] 순서의 값(유한하지 않은 값은 `None`)
    pub fn values(&self) -> [Option<f32>; 9] {
        [
            f(self.cpu),
            m(self.mem_used_mib),
            m(self.mem_total_mib),
            f(self.disk_read_bps),
            f(self.disk_write_bps),
            f(self.net_rx_bps),
            f(self.net_tx_bps),
            m(self.fs_used_mib),
            m(self.fs_total_mib),
        ]
    }

    /// [`POWER_FIELDS`] 순서의 값: 전력 W와 탄소율 g/h. 전력을 모르면 `None`(기록 파일에 쓰지 않는다).
    pub fn power_values(&self) -> Option<[Option<f32>; 2]> {
        let w = f(self.power_w)?;
        Some([Some(w), f(self.co2_rate)])
    }

    /// [`NodeSample::values`]를 되돌린다(기록 파일의 `Raw5s` 칸을 메모리 저장소로 되살릴 때). 값은 [`NODE_FIELDS`]
    /// 순서이고, MiB 칸은 반올림한다. 모자란 값은 `None`이다.
    pub fn from_values(t: i64, values: &[Option<f32>]) -> NodeSample {
        let v = |i: usize| values.get(i).copied().flatten().filter(|v| v.is_finite());
        NodeSample {
            t,
            cpu: v(0).map(f64::from),
            mem_used_mib: v(1).map(to_mib),
            mem_total_mib: v(2).map(to_mib),
            disk_read_bps: v(3).map(f64::from),
            disk_write_bps: v(4).map(f64::from),
            net_rx_bps: v(5).map(f64::from),
            net_tx_bps: v(6).map(f64::from),
            fs_used_mib: v(7).map(to_mib),
            fs_total_mib: v(8).map(to_mib),
            interfaces: Vec::new(),
            temp_max_c: None,
            net_errors: None,
            power_w: None,
            power_source: None,
            power_age_s: None,
            power_estimated: false,
            co2_rate: None,
            power_gpu_w: None,
            gpus: Vec::new(),
            cpu_steal: None,
            cpu_iowait: None,
            disk_latency_ms: None,
        }
    }
}

/// f32 MiB 값을 정수 MiB로(음수는 0)
fn to_mib(v: f32) -> u64 {
    v.max(0.0).round() as u64
}

impl VmSample {
    /// [`VM_FIELDS`] 순서의 값(유한하지 않은 값은 `None`)
    pub fn values(&self) -> [Option<f32>; 8] {
        [
            f(self.cpu),
            m(self.mem_rss_mib),
            f(self.disk_read_bps),
            f(self.disk_write_bps),
            f(self.disk_read_iops),
            f(self.disk_write_iops),
            f(self.net_rx_bps),
            f(self.net_tx_bps),
        ]
    }

    /// [`VmSample::values`]를 되돌린다([`NodeSample::from_values`]와 같다). 값은 [`VM_FIELDS`] 순서다.
    pub fn from_values(t: i64, values: &[Option<f32>]) -> VmSample {
        let v = |i: usize| values.get(i).copied().flatten().filter(|v| v.is_finite());
        VmSample {
            t,
            cpu: v(0).map(f64::from),
            mem_rss_mib: v(1).map(to_mib),
            disk_read_bps: v(2).map(f64::from),
            disk_write_bps: v(3).map(f64::from),
            disk_read_iops: v(4).map(f64::from),
            disk_write_iops: v(5).map(f64::from),
            net_rx_bps: v(6).map(f64::from),
            net_tx_bps: v(7).map(f64::from),
            power_w: None,
            gpus: Vec::new(),
            cpu_wait: None,
            memory: None,
            disk_latency_ms: None,
        }
    }
}

impl GpuSample {
    /// [`GPU_FIELDS`] 순서의 값(유한하지 않은 값은 `None`)
    pub fn values(&self) -> [Option<f32>; 9] {
        [
            f(self.util),
            f(self.mem_util),
            m(self.fb_used_mib),
            m(self.fb_total_mib),
            f(self.temp_c),
            f(self.power_w),
            f(self.sm_clock_mhz),
            m(self.ecc_corrected),
            m(self.ecc_uncorrected),
        ]
    }
}

/// VM GPU 표본들의 [`VM_GPU_FIELDS`] 순서 합. 표본이 없으면 `None`(기록 파일에 쓰지 않는다). 칸마다 아는 값만 더하고, 아무도
/// 모르면 그 칸은 `None`이다.
pub fn vm_gpu_values(gpus: &[VmGpuSample]) -> Option<[Option<f32>; 5]> {
    if gpus.is_empty() {
        return None;
    }
    let sum = |v: &dyn Fn(&VmGpuSample) -> Option<f64>| {
        gpus.iter()
            .filter_map(v)
            .fold(None, |acc: Option<f64>, x| Some(acc.unwrap_or(0.0) + x))
    };
    Some([
        f(sum(&|g| g.util)),
        f(sum(&|g| g.mem_util)),
        f(sum(&|g| g.fb_used_mib.map(|v| v as f64))),
        f(sum(&|g| g.enc_util)),
        f(sum(&|g| g.dec_util)),
    ])
}

/// 풀의 [`POOL_FIELDS`] 순서 값(MiB): 쓴 양(`total - available`)과 전체
pub fn pool_values(total_bytes: u64, available_bytes: u64) -> [Option<f32>; 2] {
    let used = total_bytes.saturating_sub(available_bytes);
    [
        Some((used as f64 / MIB) as f32),
        Some((total_bytes as f64 / MIB) as f32),
    ]
}

/// 풀의 [`PROV_FIELDS`] 순서 값(MiB): 볼륨 크기 합
pub fn prov_values(provisioned_bytes: u64) -> [Option<f32>; 1] {
    [Some((provisioned_bytes as f64 / MIB) as f32)]
}

/// [`ALLOC_FIELDS`] 순서 값: 할당 vCPU와 할당 메모리(MiB). 모르면(Raft를 읽지 못함) 둘 다 `None`이다.
pub fn alloc_values(alloc: Option<(u32, u64)>) -> [Option<f32>; 2] {
    match alloc {
        Some((vcpus, mem_mib)) => [Some(vcpus as f32), Some(mem_mib as f32)],
        None => [None, None],
    }
}

/// 기록 층. 칸 `b = floor(t / step)`(유닉스 기준)라서 모든 노드의 칸 경계가 같다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// 5초 × 720 = 1시간(값 하나, AVG=MAX=MIN)
    Raw5s,
    /// 1분 × 1440 = 1일
    Min1,
    /// 30분 × 336 = 1주
    Min30,
    /// 6시간 × 1460 = 1년
    Hour6,
}

/// 고운 층부터
pub const TIERS: [Tier; 4] = [Tier::Raw5s, Tier::Min1, Tier::Min30, Tier::Hour6];

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Raw5s => "raw5s",
            Self::Min1 => "min1",
            Self::Min30 => "min30",
            Self::Hour6 => "hour6",
        }
    }

    /// 칸 하나의 길이(ms)
    pub fn step_ms(self) -> i64 {
        match self {
            Self::Raw5s => 5_000,
            Self::Min1 => 60_000,
            Self::Min30 => 30 * 60_000,
            Self::Hour6 => 6 * 3_600_000,
        }
    }

    /// 칸 수
    pub fn rows(self) -> u32 {
        match self {
            Self::Raw5s => 720,
            Self::Min1 => 1440,
            Self::Min30 => 336,
            Self::Hour6 => 1460,
        }
    }

    /// 이 층이 담는 기간(ms) = 간격 × 칸 수
    pub fn span_ms(self) -> i64 {
        self.step_ms() * i64::from(self.rows())
    }

    /// 한 층 거친 층(가장 거친 층은 자기 자신)
    pub fn coarser(self) -> Tier {
        match self {
            Self::Raw5s => Self::Min1,
            Self::Min1 => Self::Min30,
            Self::Min30 | Self::Hour6 => Self::Hour6,
        }
    }
}

/// 조회 범위 이름(`range=`). 끝은 지금이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HistoryRange {
    Hour,
    Day,
    Week,
    /// 30일
    Month,
    /// 365일
    Year,
}

impl HistoryRange {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
        }
    }

    /// 범위의 길이(ms)
    pub fn ms(self) -> i64 {
        const DAY: i64 = 86_400_000;
        match self {
            Self::Hour => 3_600_000,
            Self::Day => DAY,
            Self::Week => 7 * DAY,
            Self::Month => 30 * DAY,
            Self::Year => 365 * DAY,
        }
    }

    /// `now`에서 끝나는 `(from, until)`
    pub fn window(self, now: i64) -> (i64, i64) {
        (now - self.ms(), now)
    }
}

/// `points`의 기본값과 최댓값
pub const DEFAULT_HISTORY_POINTS: u16 = 300;
pub const MAX_HISTORY_POINTS: u16 = 1000;
/// 클러스터 모으기의 점 수와 노드마다 돌려주는 상위 VM 수
pub const DIGEST_POINTS: u16 = 120;
pub const DIGEST_TOP: u8 = 10;
/// `Digest`의 `top` 최댓값
pub const MAX_DIGEST_TOP: u8 = 50;
/// 조회 범위의 최대 길이(ms, 366일). 가장 거친 층(1년)보다 조금 길다.
pub const MAX_HISTORY_RANGE_MS: i64 = 366 * 86_400_000;

/// 한 노드에 묻는 기록(peer RPC `ReadMetricsHistory`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HistoryQuery {
    pub scope: HistoryScope,
    /// 범위 시작·끝(유닉스 ms, `from < until`)
    pub from: i64,
    pub until: i64,
    /// 돌려줄 점 수의 상한(1~1000)
    pub points: u16,
}

/// 무엇의 기록인가
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryScope {
    /// 그 노드 자신
    Node,
    /// 그 노드가 가진 VM 하나
    Vm { id: Uuid },
    /// 그 노드에서 잰 풀 하나(풀 id)
    Pool { id: Uuid },
    /// 클러스터 모으기: 노드 열의 AVG와 범위 평균 CPU 상위 VM `top`개
    Digest { top: u8 },
    /// 노드 전력(계획 93-2): `power/node.rrd`의 `power_w`·`co2_rate` 열을 칸 그대로(점을 묶지 않음 — API가 kWh를 셈한다).
    /// 기능 `power-metrics`를 알리는 노드에만 묻는다.
    Power,
    /// 용량 예측(계획 81)의 VM 수요: 이 노드가 주인인 VM 기록을 `Hour6` 칸끼리 더한 열(`forecast::DEMAND_*`)과 이
    /// 노드의 호스트 몫(`host_mem_mib`). 기능 `capacity-forecast`를 알리는 노드에만 묻는다.
    Demand,
    /// 그 노드의 GPU 하나(계획 94-6 — `gpu/<주소>.rrd`). 기능 `gpu`를 알리는 노드에만 묻는다.
    Gpu { address: String },
    /// 그 노드가 가진 VM 하나의 GPU 합(계획 94-6 — `vm-gpu/<id>.rrd`)
    VmGpu { id: Uuid },
    /// 그 노드가 나눈 부하 분산기 하나의 통신(계획 178 — `lb/<id>.rrd`, 곁의 `lb-proxy/<id>.rrd`)과 멤버마다의 지난
    /// 1분([`HistoryReply::lb_members`]).
    /// 아래 둘과 함께 기능 `lb-metrics`를 알리는 노드에만 묻는다.
    Lb { id: Uuid },
    /// 그 노드가 리더일 때 적은 자동 확장(`lb-scale/<id>.rrd`)
    LbScale { id: Uuid },
    /// 모든 부하 분산기의 초당 새 연결(목록의 작은 그래프): 열 이름이 부하 분산기 id다(AVG만).
    LbList,
    /// 그 노드에서 도는 부하 분산 프록시들의 지금([`HistoryReply::lb_proxies`], 계획 178-4). 기능 `lb-proxy`를 알리는 노드에만
    /// 묻는다.
    LbProxies,
}

/// 프록시 VM 하나가 본 부하 분산기(계획 178-4)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LbProxyTraffic {
    pub lb: Uuid,
    pub vm: Uuid,
    /// 5분을 다 봤다. 데몬이나 프록시가 막 시작했으면 거짓이다.
    pub whole: bool,
    /// 지난 5분의 HTTP 답과 그 가운데 5xx
    pub answers: u64,
    pub errors: u64,
    pub members: Vec<LbMemberRate>,
}

/// 부하 분산기 `lb`의 멤버를 프록시들이 본 건강. 하나라도 살았다고 하면 산 것이다. 검사하지 않거나 본 프록시가 없으면 `None`
pub fn member_up(
    seen: &[LbProxyTraffic],
    lb: Uuid,
    port: u16,
    rule: Option<u32>,
    member: (std::net::Ipv4Addr, u16),
) -> Option<bool> {
    (seen.iter().filter(|t| t.lb == lb).flat_map(|t| &t.members))
        .filter(|m| (m.port, m.rule, (m.ip, m.member_port)) == (port, rule, member))
        .filter_map(|m| m.up)
        .max()
}

/// 부하 분산기 멤버 하나의 지난 1분(계획 178). 노드마다 자기가 나눈 몫이다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LbMemberRate {
    pub protocol: crate::load_balancer::LbProtocol,
    /// 리스너 포트
    pub port: u16,
    /// HTTP 규칙의 멤버면 몇째 규칙인지(1부터)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rule: Option<u32>,
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "ipv4"))]
    pub ip: std::net::Ipv4Addr,
    pub member_port: u16,
    /// 프록시의 건강 검사 결과. 검사하지 않거나 프록시가 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub up: Option<bool>,
    /// 초당 새 연결(프록시의 HTTP 리스너는 요청)
    pub new: f64,
    /// 열린 연결
    pub open: f64,
    /// 클라이언트 → 멤버, 멤버 → 클라이언트 바이트/초
    pub bytes_in: f64,
    pub bytes_out: f64,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum HistoryQueryError {
    #[error("from {from} must be before until {until}")]
    Order { from: i64, until: i64 },
    #[error("the range is too long: at most {MAX_HISTORY_RANGE_MS} ms (366 days)")]
    TooLong,
    #[error("points {0} is out of range: use 1-{MAX_HISTORY_POINTS}")]
    Points(u16),
    #[error("top {0} is out of range: use 1-{MAX_DIGEST_TOP}")]
    Top(u8),
}

impl HistoryQuery {
    /// 범위·점 수·`top`을 본다.
    pub fn validate(&self) -> Result<(), HistoryQueryError> {
        if self.from >= self.until {
            return Err(HistoryQueryError::Order {
                from: self.from,
                until: self.until,
            });
        }
        if self.until.saturating_sub(self.from) > MAX_HISTORY_RANGE_MS {
            return Err(HistoryQueryError::TooLong);
        }
        if !(1..=MAX_HISTORY_POINTS).contains(&self.points) {
            return Err(HistoryQueryError::Points(self.points));
        }
        if let HistoryScope::Digest { top } = self.scope
            && !(1..=MAX_DIGEST_TOP).contains(&top)
        {
            return Err(HistoryQueryError::Top(top));
        }
        Ok(())
    }
}

/// 열 하나의 AVG·MAX·MIN. 모르는 칸(NaN)은 `null`이다. `Raw5s`는 세 열이 같고, `Digest`는 AVG만 있다(MAX·MIN은
/// 비어 있고 쓰지 않는다).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Cf {
    pub avg: Vec<Option<f32>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub max: Vec<Option<f32>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub min: Vec<Option<f32>>,
}

/// 범위 전체의 요약. 아는 칸이 없으면 `null`이다.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Stat {
    /// 아는 칸 수로 가중한 평균
    pub avg: Option<f32>,
    /// MAX 열의 최대
    pub max: Option<f32>,
    /// MIN 열의 최소
    pub min: Option<f32>,
}

/// 백분위(최근순위)
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Pct {
    pub p50: Option<f32>,
    pub p95: Option<f32>,
    /// 5초 원본이 아니라 층의 AVG 값으로 셈한 근사(짧은 봉우리를 낮게 본다)
    pub approx: bool,
}

/// `Digest`의 상위 VM 하나(범위 평균)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TopVm {
    pub vm: Uuid,
    /// 범위 평균 CPU %
    pub cpu: Option<f32>,
    /// 범위 평균 RSS(MiB)
    pub mem_rss: Option<f32>,
}

/// 기록 조회의 답. 열은 웹 uPlot이 그대로 받는 배열이고, 점 `i`의 시각은 `start + i × step_ms`(칸 시작)다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HistoryReply {
    pub tier: Tier,
    /// 점 하나의 길이(층 간격 × 묶은 칸 수)
    pub step_ms: i64,
    /// 첫 점의 시각(유닉스 ms)
    pub start: i64,
    /// 칸 이름([`MetricField::as_str`]) → 열
    pub columns: BTreeMap<String, Cf>,
    /// 칸 이름 → 범위 요약
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub stats: BTreeMap<String, Stat>,
    /// 칸 이름 → p50·p95
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub pct: BTreeMap<String, Pct>,
    /// 기록이 범위 시작보다 늦게 시작하면 실제로 아는 가장 이른 시각(재시작 직후·마이그레이션 직후)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub covered_from: Option<i64>,
    /// `Digest`의 범위 평균 CPU 상위 VM(내림차순)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub top: Vec<TopVm>,
    /// `Demand`의 호스트 몫(MiB): 지금 노드 사용 메모리 − 이 노드 VM RSS 합(0 이상). 모르면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub host_mem_mib: Option<f32>,
    /// `Lb`의 멤버마다 지난 1분
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub lb_members: Vec<LbMemberRate>,
    /// `LbProxies`의 부하 분산기들
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub lb_proxies: Vec<LbProxyTraffic>,
}

/// 클러스터 모으기의 노드 줄은 이만큼까지다(넘으면 범위 평균 CPU 상위).
pub const MAX_CLUSTER_NODE_ROWS: usize = 20;

/// 클러스터 모으기(`GET /metrics/cluster`)의 답. 열은 노드 열을 시각 칸끼리 합친 AVG다(CPU %는 코어 수로 가중한
/// 평균, 나머지는 합). 점 `i`의 시각은 `start + i × step_ms`다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ClusterHistoryResponse {
    pub tier: Tier,
    pub step_ms: i64,
    pub start: i64,
    /// 칸 이름 → 클러스터 열(AVG만)
    pub columns: BTreeMap<String, Cf>,
    /// 답한 노드의 줄(이름 순). 20개 넘게 답했으면 범위 평균 CPU 상위 20개다.
    pub nodes: Vec<ClusterNodeRow>,
    /// 열을 합친 노드 수(줄을 줄이기 전)
    pub node_count: u32,
    /// 범위 평균 CPU 상위 VM(내림차순, 10개까지)
    pub top: Vec<ClusterTopVm>,
    /// 풀 사용량(Raft의 지금 값, 이름 순)
    pub pools: Vec<ClusterPoolUsage>,
    /// 답하지 않은 노드 이름
    pub unreachable: Vec<String>,
    /// 지표 기록을 모르는 옛 노드 이름
    pub unsupported: Vec<String>,
    /// 다른 노드와 다른 층·칸으로 답한 노드 이름(시계가 크게 어긋난 노드). 열과 줄에 넣지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub skewed: Vec<String>,
}

/// 클러스터 모으기의 노드 줄 하나
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ClusterNodeRow {
    pub node: Uuid,
    pub name: String,
    /// CPU 코어 수
    pub cpus: u32,
    /// 칸 이름 → 범위 평균
    pub avg: BTreeMap<String, Option<f32>>,
    /// CPU % 열(AVG, 클러스터 열과 같은 시각)
    pub cpu: Vec<Option<f32>>,
}

/// 클러스터 모으기의 상위 VM 하나(범위 평균)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ClusterTopVm {
    pub vm: Uuid,
    pub name: String,
    /// VM의 노드 이름(모르면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    /// 범위 평균 CPU %
    pub cpu: Option<f32>,
    /// 범위 평균 RSS(MiB)
    pub mem_rss: Option<f32>,
}

/// 풀 하나의 지금 사용량. 공유 풀은 한 노드의 값, 노드 로컬 풀은 준비된 노드 값의 합이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ClusterPoolUsage {
    pub pool: Uuid,
    pub name: String,
    pub shared: bool,
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_is_tagged_by_kind() {
        let id = Uuid::now_v7();
        let q = MetricsQuery {
            scope: MetricsScope::Vm { id },
            since: Some(5),
        };
        let json = serde_json::to_value(&q).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"scope": {"kind": "vm", "id": id}, "since": 5})
        );
        assert_eq!(serde_json::from_value::<MetricsQuery>(json).unwrap(), q);
        let nodes = serde_json::json!({"scope": {"kind": "nodes"}, "since": null});
        assert_eq!(
            serde_json::from_value::<MetricsQuery>(nodes).unwrap(),
            MetricsQuery {
                scope: MetricsScope::Nodes,
                since: None
            }
        );
    }

    /// 계획 80: VM 여럿 읽기는 `vms` 태그다.
    #[test]
    fn vm_list_scope_is_tagged() {
        let id = Uuid::from_u128(1);
        let q = MetricsQuery {
            scope: MetricsScope::Vms {
                ids: vec![id],
                last: 3,
            },
            since: None,
        };
        let json = serde_json::to_value(&q).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"scope": {"kind": "vms", "ids": [id], "last": 3}, "since": null})
        );
        assert_eq!(serde_json::from_value::<MetricsQuery>(json).unwrap(), q);
    }

    fn usage(name: &str, cpu: Option<f64>, rx: Option<f64>) -> VmUsage {
        VmUsage {
            vm: Uuid::now_v7(),
            name: name.into(),
            phase: crate::vm::VmPhase::Running,
            node: None,
            alloc: VmAlloc {
                vcpus: 1,
                memory_mib: 256,
                disk_bytes: 0,
            },
            usage: VmUsageState::Ok,
            samples: [1_000, 2_000]
                .into_iter()
                .map(|t| VmSample {
                    t,
                    // 정렬은 마지막 점만 본다.
                    cpu: if t == 2_000 { cpu } else { Some(99.0) },
                    mem_rss_mib: None,
                    disk_read_bps: None,
                    disk_write_bps: None,
                    disk_read_iops: None,
                    disk_write_iops: None,
                    net_rx_bps: rx,
                    net_tx_bps: None,
                    power_w: None,
                    gpus: Vec::new(),
                    cpu_wait: None,
                    memory: None,
                    disk_latency_ms: None,
                })
                .collect(),
        }
    }

    fn names(vms: &[VmUsage]) -> Vec<&str> {
        vms.iter().map(|v| v.name.as_str()).collect()
    }

    /// 값 큰 순, 값이 없으면(꺼진 VM·`null`) 뒤에 이름 순. 이름 순은 값을 보지 않는다.
    #[test]
    fn usage_sorts_by_the_last_value_then_name() {
        let mut stopped = usage("a-off", None, None);
        stopped.samples.clear();
        let mut vms = vec![
            usage("c", Some(10.0), Some(5.0)),
            stopped,
            usage("b", Some(80.0), None),
            usage("d", None, Some(1.0)),
            usage("e", Some(10.0), None),
        ];
        sort_vm_usage(&mut vms, VmUsageSort::Cpu);
        assert_eq!(names(&vms), ["b", "c", "e", "a-off", "d"]);
        sort_vm_usage(&mut vms, VmUsageSort::Network);
        assert_eq!(names(&vms), ["c", "d", "a-off", "b", "e"]);
        sort_vm_usage(&mut vms, VmUsageSort::Name);
        assert_eq!(names(&vms), ["a-off", "b", "c", "d", "e"]);
        let json = serde_json::to_value(VmUsageSort::DiskIo).unwrap();
        assert_eq!(json, "disk_io");
        assert_eq!(
            serde_json::to_value(VmUsageState::Unavailable).unwrap(),
            "unavailable"
        );
    }

    /// 읽지 못한 값은 빼지 않고 `null`로 보낸다(웹이 차트를 끊어 그린다).
    #[test]
    fn missing_values_are_null() {
        let series = VmSeries {
            vm: Uuid::now_v7(),
            node: Uuid::now_v7(),
            samples: vec![VmSample {
                t: 1_000,
                cpu: Some(12.5),
                mem_rss_mib: Some(512),
                disk_read_bps: None,
                disk_write_bps: None,
                disk_read_iops: None,
                disk_write_iops: None,
                net_rx_bps: Some(0.0),
                net_tx_bps: None,
                power_w: None,
                gpus: Vec::new(),
                cpu_wait: None,
                memory: None,
                disk_latency_ms: None,
            }],
        };
        let json = serde_json::to_value(&series).unwrap();
        assert_eq!(json["samples"][0]["cpu"], 12.5);
        assert_eq!(json["samples"][0]["disk_read_bps"], serde_json::Value::Null);
        assert_eq!(json["samples"][0]["net_rx_bps"], 0.0);
        assert_eq!(serde_json::from_value::<VmSeries>(json).unwrap(), series);
    }

    #[test]
    fn field_names_are_api_column_names() {
        for f in NODE_FIELDS.iter().chain(&VM_FIELDS).chain(&POOL_FIELDS) {
            assert_eq!(serde_json::to_value(f).unwrap(), f.as_str());
            assert_eq!(f.to_string(), f.as_str());
        }
        assert_eq!(MetricField::DiskReadIops.as_str(), "disk_read_iops");
        assert_eq!(MetricField::PoolUsed.as_str(), "pool_used");
        assert_eq!(MetricField::VcpusAlloc.as_str(), "vcpus_alloc");
        assert_eq!(MetricField::MemAlloc.as_str(), "mem_alloc");
        assert_eq!(MetricField::PoolProv.as_str(), "pool_prov");
        for f in POWER_FIELDS {
            assert_eq!(serde_json::to_value(f).unwrap(), f.as_str());
        }
        assert_eq!(
            POWER_FIELDS.map(MetricField::as_str),
            ["power_w", "co2_rate"]
        );
    }

    /// 계획 93-2: 전력 기록 값은 전력을 알 때만(탄소율은 모르면 `None`), `co2_rate`는 없으면 쓰지 않는다.
    #[test]
    fn power_values_need_a_power_reading() {
        let mut s = NodeSample::from_values(5_000, &[]);
        assert_eq!(s.power_values(), None);
        assert!(serde_json::to_value(&s).unwrap().get("co2_rate").is_none());
        s.power_w = Some(250.0);
        assert_eq!(s.power_values(), Some([Some(250.0), None]));
        s.co2_rate = Some(106.0);
        assert_eq!(s.power_values(), Some([Some(250.0), Some(106.0)]));
        assert_eq!(serde_json::to_value(&s).unwrap()["co2_rate"], 106.0);
        s.power_w = Some(f64::NAN);
        assert_eq!(s.power_values(), None);
    }

    /// 계획 75: 인터페이스 표본이 없으면 옛 노드 점 JSON 그대로, 있으면 그대로 오가고 기록 칸에는 들지 않는다.
    #[test]
    fn node_sample_interfaces_are_written_only_when_present() {
        let old = r#"{"t":1,"cpu":2.0,"mem_used_mib":3,"mem_total_mib":4,"disk_read_bps":null,"disk_write_bps":null,"net_rx_bps":5.0,"net_tx_bps":6.0,"fs_used_mib":null,"fs_total_mib":null}"#;
        let n: NodeSample = serde_json::from_str(old).unwrap();
        assert!(n.interfaces.is_empty());
        assert_eq!(serde_json::to_string(&n).unwrap(), old);
        let with = NodeSample {
            interfaces: vec![IfaceSample {
                name: "eno1".into(),
                rx_bps: Some(1250.0),
                tx_bps: Some(10.0),
                rx_errors: Some(0),
                tx_errors: Some(2),
                rx_dropped: None,
                tx_dropped: None,
            }],
            ..n.clone()
        };
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!(json["interfaces"][0]["name"], "eno1");
        assert_eq!(json["interfaces"][0]["tx_errors"], 2);
        assert_eq!(serde_json::from_value::<NodeSample>(json).unwrap(), with);
        assert_eq!(with.values(), n.values());
    }

    #[test]
    fn sample_values_follow_field_order() {
        let n = NodeSample {
            t: 0,
            cpu: Some(1.0),
            mem_used_mib: Some(2),
            mem_total_mib: Some(3),
            disk_read_bps: Some(4.0),
            disk_write_bps: Some(f64::NAN),
            net_rx_bps: Some(6.0),
            net_tx_bps: None,
            fs_used_mib: Some(8),
            fs_total_mib: Some(9),
            interfaces: Vec::new(),
            temp_max_c: None,
            net_errors: None,
            power_w: None,
            power_source: None,
            power_age_s: None,
            power_estimated: false,
            co2_rate: None,
            gpus: Vec::new(),
            power_gpu_w: None,
            cpu_steal: None,
            cpu_iowait: None,
            disk_latency_ms: None,
        };
        assert_eq!(
            n.values(),
            [
                Some(1.0),
                Some(2.0),
                Some(3.0),
                Some(4.0),
                None,
                Some(6.0),
                None,
                Some(8.0),
                Some(9.0)
            ]
        );
        let v = VmSample {
            t: 0,
            cpu: Some(1.0),
            mem_rss_mib: Some(2),
            disk_read_bps: Some(3.0),
            disk_write_bps: Some(4.0),
            disk_read_iops: Some(5.0),
            disk_write_iops: Some(6.0),
            net_rx_bps: Some(7.0),
            net_tx_bps: Some(f64::INFINITY),
            power_w: None,
            gpus: Vec::new(),
            cpu_wait: None,
            memory: None,
            disk_latency_ms: None,
        };
        assert_eq!(
            v.values(),
            [
                Some(1.0),
                Some(2.0),
                Some(3.0),
                Some(4.0),
                Some(5.0),
                Some(6.0),
                Some(7.0),
                None
            ]
        );
        let gib = 1024 * 1024 * 1024;
        assert_eq!(
            pool_values(10 * gib, 4 * gib),
            [Some(6.0 * 1024.0), Some(10.0 * 1024.0)]
        );
        assert_eq!(pool_values(1, 5), [Some(0.0), Some(1.0 / 1048576.0)]);
        assert_eq!(prov_values(12 * gib), [Some(12.0 * 1024.0)]);
        assert_eq!(alloc_values(Some((6, 8192))), [Some(6.0), Some(8192.0)]);
        assert_eq!(alloc_values(None), [None, None]);
        // 점이 채우는 칸은 계획 80 그대로다(할당은 따로 둔 파일, 계획 81 리뷰 1).
        assert_eq!(n.values().len(), NODE_FIELDS.len());
        assert_eq!(v.values().len(), VM_FIELDS.len());
    }

    /// 기록 파일에서 되살린 값은 같은 점이 된다(MiB는 반올림, 모르는 값은 `None`).
    #[test]
    fn samples_come_back_from_their_values() {
        let n = NodeSample {
            t: 5_000,
            cpu: Some(12.5),
            mem_used_mib: Some(2_048),
            mem_total_mib: Some(4_096),
            disk_read_bps: Some(1_000.0),
            disk_write_bps: None,
            net_rx_bps: Some(0.0),
            net_tx_bps: Some(3.0),
            fs_used_mib: Some(7),
            fs_total_mib: None,
            interfaces: Vec::new(),
            temp_max_c: None,
            net_errors: None,
            power_w: None,
            power_source: None,
            power_age_s: None,
            power_estimated: false,
            co2_rate: None,
            gpus: Vec::new(),
            power_gpu_w: None,
            cpu_steal: None,
            cpu_iowait: None,
            disk_latency_ms: None,
        };
        assert_eq!(NodeSample::from_values(5_000, &n.values()), n);
        let v = VmSample {
            t: 10_000,
            cpu: Some(50.0),
            mem_rss_mib: Some(512),
            disk_read_bps: None,
            disk_write_bps: Some(8.0),
            disk_read_iops: Some(1.0),
            disk_write_iops: None,
            net_rx_bps: Some(2.0),
            net_tx_bps: Some(4.0),
            power_w: None,
            gpus: Vec::new(),
            cpu_wait: None,
            memory: None,
            disk_latency_ms: None,
        };
        assert_eq!(VmSample::from_values(10_000, &v.values()), v);
        // 반올림·음수·NaN·모자란 값
        let short = NodeSample::from_values(0, &[Some(f32::NAN), Some(1.6), Some(-3.0)]);
        assert_eq!(short.cpu, None);
        assert_eq!(short.mem_used_mib, Some(2));
        assert_eq!(short.mem_total_mib, Some(0));
        assert_eq!(short.fs_total_mib, None);
    }

    #[test]
    fn tiers_hold_their_spans() {
        assert_eq!(Tier::Raw5s.span_ms(), 3_600_000);
        assert_eq!(Tier::Min1.span_ms(), 86_400_000);
        assert_eq!(Tier::Min30.span_ms(), 7 * 86_400_000);
        assert_eq!(Tier::Hour6.span_ms(), 365 * 86_400_000);
        assert_eq!(Tier::Raw5s.coarser(), Tier::Min1);
        assert_eq!(Tier::Hour6.coarser(), Tier::Hour6);
        for t in TIERS {
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        assert_eq!(
            HistoryRange::Week.window(1_000_000_000),
            (1_000_000_000 - 7 * 86_400_000, 1_000_000_000)
        );
        for r in [
            HistoryRange::Hour,
            HistoryRange::Day,
            HistoryRange::Week,
            HistoryRange::Month,
            HistoryRange::Year,
        ] {
            assert_eq!(serde_json::to_value(r).unwrap(), r.as_str());
        }
    }

    #[test]
    fn history_query_is_tagged_and_validated() {
        let id = Uuid::now_v7();
        let q = HistoryQuery {
            scope: HistoryScope::Pool { id },
            from: 0,
            until: 3_600_000,
            points: 300,
        };
        let json = serde_json::to_value(&q).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"scope": {"kind": "pool", "id": id}, "from": 0, "until": 3_600_000, "points": 300})
        );
        assert_eq!(serde_json::from_value::<HistoryQuery>(json).unwrap(), q);
        assert_eq!(
            serde_json::to_value(HistoryScope::Digest { top: 10 }).unwrap(),
            serde_json::json!({"kind": "digest", "top": 10})
        );
        assert_eq!(
            serde_json::to_value(HistoryScope::Node).unwrap(),
            serde_json::json!({"kind": "node"})
        );
        assert_eq!(
            serde_json::to_value(HistoryScope::Power).unwrap(),
            serde_json::json!({"kind": "power"})
        );
        assert_eq!(q.validate(), Ok(()));
        let bad = |f: fn(&mut HistoryQuery)| {
            let mut q = q.clone();
            f(&mut q);
            q.validate()
        };
        assert!(matches!(
            bad(|q| q.until = 0),
            Err(HistoryQueryError::Order { .. })
        ));
        assert_eq!(bad(|q| q.points = 0), Err(HistoryQueryError::Points(0)));
        assert_eq!(
            bad(|q| q.points = 1001),
            Err(HistoryQueryError::Points(1001))
        );
        assert_eq!(bad(|q| q.points = 1000), Ok(()));
        assert_eq!(
            bad(|q| q.from = q.until - MAX_HISTORY_RANGE_MS - 1),
            Err(HistoryQueryError::TooLong)
        );
        assert_eq!(bad(|q| q.from = i64::MIN), Err(HistoryQueryError::TooLong));
        assert_eq!(
            bad(|q| q.scope = HistoryScope::Digest { top: 0 }),
            Err(HistoryQueryError::Top(0))
        );
        assert_eq!(
            bad(|q| q.scope = HistoryScope::Digest { top: 51 }),
            Err(HistoryQueryError::Top(51))
        );
    }

    /// 모르는 칸은 `null`, 비어 있는 요약·백분위·`covered_from`·`top`은 쓰지 않는다.
    #[test]
    fn history_reply_json() {
        let reply = HistoryReply {
            tier: Tier::Min1,
            step_ms: 300_000,
            start: 60_000,
            columns: BTreeMap::from([(
                "cpu".to_string(),
                Cf {
                    avg: vec![Some(1.5), None],
                    max: vec![Some(2.0), None],
                    min: vec![Some(1.0), None],
                },
            )]),
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: vec![],
            host_mem_mib: None,
            lb_members: vec![],
            lb_proxies: vec![],
        };
        let json = serde_json::to_value(&reply).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "tier": "min1", "step_ms": 300_000, "start": 60_000,
                "columns": {"cpu": {"avg": [1.5, null], "max": [2.0, null], "min": [1.0, null]}}
            })
        );
        assert_eq!(serde_json::from_value::<HistoryReply>(json).unwrap(), reply);
        let digest = HistoryReply {
            columns: BTreeMap::from([(
                "cpu".to_string(),
                Cf {
                    avg: vec![Some(1.0)],
                    ..Cf::default()
                },
            )]),
            stats: BTreeMap::from([("cpu".to_string(), Stat::default())]),
            pct: BTreeMap::from([(
                "cpu".to_string(),
                Pct {
                    p50: Some(1.0),
                    p95: None,
                    approx: true,
                },
            )]),
            covered_from: Some(5),
            top: vec![TopVm {
                vm: Uuid::nil(),
                cpu: Some(3.0),
                mem_rss: None,
            }],
            ..reply
        };
        let json = serde_json::to_value(&digest).unwrap();
        assert_eq!(json["columns"]["cpu"], serde_json::json!({"avg": [1.0]}));
        assert_eq!(
            json["stats"]["cpu"],
            serde_json::json!({"avg": null, "max": null, "min": null})
        );
        assert_eq!(
            json["pct"]["cpu"],
            serde_json::json!({"p50": 1.0, "p95": null, "approx": true})
        );
        assert_eq!(json["covered_from"], 5);
        assert_eq!(json["top"][0]["cpu"], 3.0);
        assert_eq!(
            serde_json::from_value::<HistoryReply>(json).unwrap(),
            digest
        );
    }
}
