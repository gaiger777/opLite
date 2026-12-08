//! 클러스터 GPU 표 `GET /gpus`의 답(계획 94-7, 설계 §12): 노드가 찾은 장치 + 그 장치의 풀 + 할당 + 최신 표본.
//! API(94-7)가 만들고 CLI `gpu list`·웹(94-8)이 읽는다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::node::GpuDevice;
use super::request::GpuAssignment;
use crate::metrics::GpuSample;

/// `GET /gpus`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct GpuList {
    pub items: Vec<GpuRow>,
}

/// 장치 하나(노드·주소 차례)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GpuRow {
    pub node: Uuid,
    pub node_name: String,
    /// 노드가 찾은 그대로(`NodeStatus.gpus.devices`의 한 줄)
    pub device: GpuDevice,
    /// 이 장치를 가진 풀(장치가 겹치면 먼저 만든 풀)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub pool: Option<String>,
    /// 이 장치에 놓인 VM 할당
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<GpuUse>,
    /// 최신 5초 표본(없으면 안 씀)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sample: Option<GpuSample>,
}

/// 장치를 쓰는 VM 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GpuUse {
    pub vm: Uuid,
    pub vm_name: String,
    pub assignment: GpuAssignment,
}

/// `GET /nodes/{key}/gpu-check`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct GpuCheckReply {
    pub items: Vec<super::check::CheckLine>,
}

/// GPU 풀 만들기·바꾸기 미리 보기(`?dry_run=true`): 쓰지 않고, 이 풀이 가질 장치와 노드가 vfio-pci에 묶을 함수
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct GpuPoolPreview {
    /// 노드가 vfio-pci에 묶을 장치(passthrough만 — 격리됐고 비었고 아직 묶이지 않은 것)
    pub bind: Vec<GpuBind>,
    /// 이 풀이 가질 장치(노드·주소 차례)
    pub devices: Vec<super::pool::PoolDevice>,
}

/// 묶을 장치 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GpuBind {
    /// 노드 이름
    pub node: String,
    pub address: String,
    /// 함께 묶는 PCI 함수(장치 자신과 같은 slot의 함수)
    pub functions: Vec<String>,
}
