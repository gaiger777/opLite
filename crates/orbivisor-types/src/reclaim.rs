//! 메모리 회수(계획 188, 기능 `memory-reclaim`): 노드의 메모리가 모자라기 전에 VM의 덜 쓰는 메모리를 되찾는다. VM마다 보장
//! 메모리([`guarantee_mib`])는 되찾지 않는다. 설계 `2026-12-29-plan188-memory-reclaim-design.md`.

use serde::{Deserialize, Serialize};

use crate::numa::CpuPolicy;
use crate::vm::{RunningHardware, VmSpec};

/// 보장 메모리를 정하지 않은 VM의 몫(지금 메모리의 %)
pub const DEFAULT_GUARANTEE_PCT: u32 = 50;

/// 클러스터 설정(`SettingsSpec.memory_reclaim`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct MemoryReclaimSettings {
    /// 노드의 메모리가 모자랄 때 VM의 덜 쓰는 메모리를 되찾는다.
    pub enabled: bool,
}

/// VM의 메모리를 되찾지 않는 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum NoReclaim {
    /// 컨테이너: 메모리 한도가 따로 있고 스왑이 막혀 있다.
    Container,
    /// GPU를 통째 넘김: 장치가 메모리를 모두 고정한다.
    Gpu,
    Hugepages,
    /// 기밀 VM: 노드가 메모리를 다룰 수 없다.
    Confidential,
    /// 무중단 이중화: 두 노드의 메모리가 같아야 한다.
    Ft,
    DedicatedCpu,
    /// 보장 메모리가 메모리 전체다.
    FullGuarantee,
}

/// 스펙 `spec`(도는 VM이면 그 하드웨어 기록 `hw`)의 메모리(MiB): 스펙과 도는 크기 가운데 큰 것
fn memory_mib(spec: &VmSpec, hw: Option<&RunningHardware>) -> u32 {
    spec.memory_mib
        .max(hw.map_or(0, RunningHardware::memory_now))
}

/// VM의 메모리가 hugepages에 있다: 보통 메모리를 쓰지 않는다.
pub fn on_hugepages(spec: &VmSpec, hw: Option<&RunningHardware>) -> bool {
    hw.map_or(spec.hugepages.is_some(), |hw| {
        hw.numa.as_ref().is_some_and(|n| n.page.is_some())
    })
}

/// VM의 메모리를 되찾지 않는 까닭(되찾으면 None). 도는 VM의 CPU 정책과 hugepages는 켤 때의 기록 `hw`를 본다.
pub fn no_reclaim(spec: &VmSpec, hw: Option<&RunningHardware>) -> Option<NoReclaim> {
    // 도는 VM에서 뺀 GPU는 다시 켤 때까지 메모리를 고정한다.
    let gpu =
        !spec.gpus.is_empty() || hw.is_some_and(|hw| hw.pending.iter().any(|p| p.field == "gpus"));
    let policy = hw.map_or(spec.cpu.policy, |hw| hw.cpu.policy);
    let full = spec
        .memory_guarantee_mib
        .is_some_and(|g| g >= memory_mib(spec, hw));
    [
        (spec.container.is_some(), NoReclaim::Container),
        (gpu, NoReclaim::Gpu),
        (on_hugepages(spec, hw), NoReclaim::Hugepages),
        (spec.confidential.is_some(), NoReclaim::Confidential),
        (spec.ft.is_some(), NoReclaim::Ft),
        (policy == CpuPolicy::Dedicated, NoReclaim::DedicatedCpu),
        (full, NoReclaim::FullGuarantee),
    ]
    .into_iter()
    .find_map(|(holds, why)| holds.then_some(why))
}

/// 되찾지 않는 메모리(MiB): 회수하지 않는 VM은 메모리 전체, 정한 값이 있으면 그것, 없으면 [`DEFAULT_GUARANTEE_PCT`] %(올림)
pub fn guarantee_mib(spec: &VmSpec, hw: Option<&RunningHardware>) -> u32 {
    let memory = memory_mib(spec, hw);
    if no_reclaim(spec, hw).is_some() {
        return memory;
    }
    spec.memory_guarantee_mib.unwrap_or_else(|| {
        (u64::from(memory) * u64::from(DEFAULT_GUARANTEE_PCT)).div_ceil(100) as u32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(json: serde_json::Value) -> VmSpec {
        let mut base = serde_json::json!({
            "machine": "q35", "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 1001, "disks": [], "nics": [], "power": "stopped"
        });
        base.as_object_mut()
            .unwrap()
            .extend(json.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    /// 정하지 않으면 메모리의 절반(올림), 정하면 그 값이고 0도 된다. 메모리 전체면 회수하지 않는다.
    #[test]
    fn the_guarantee_is_half_unless_set() {
        let of = |json| {
            let s = spec(json);
            (guarantee_mib(&s, None), no_reclaim(&s, None))
        };
        assert_eq!(of(serde_json::json!({})), (501, None));
        assert_eq!(
            of(serde_json::json!({ "memory_guarantee_mib": 0 })),
            (0, None)
        );
        assert_eq!(
            of(serde_json::json!({ "memory_guarantee_mib": 1001 })),
            (1001, Some(NoReclaim::FullGuarantee))
        );
    }

    /// 회수하지 않는 VM의 보장은 정한 값과 상관없이 메모리 전체다. 도는 VM은 켤 때의 CPU 정책을 보고, 꽂은 메모리까지 센다.
    #[test]
    fn vms_that_cannot_be_reclaimed_keep_all_their_memory() {
        let mut s = spec(serde_json::json!({ "memory_guarantee_mib": 100 }));
        let mut hw = RunningHardware::legacy(&s);
        s.cpu.policy = CpuPolicy::Dedicated;
        assert_eq!(guarantee_mib(&s, None), 1001);
        assert_eq!(no_reclaim(&s, None), Some(NoReclaim::DedicatedCpu));
        assert_eq!(guarantee_mib(&s, Some(&hw)), 100);
        s.memory_guarantee_mib = None;
        hw.memory_mib = 3000;
        assert_eq!(guarantee_mib(&s, Some(&hw)), 1500);
        hw.pending.push(crate::vm::PendingChange {
            field: "gpus".into(),
            running: "1".into(),
            wanted: "0".into(),
            reason: crate::vm::PendingReason::Restart,
            detail: None,
        });
        assert_eq!(no_reclaim(&s, Some(&hw)), Some(NoReclaim::Gpu));
        s.hugepages = Some(crate::numa::PageSize::Size2M);
        assert_eq!(no_reclaim(&s, None), Some(NoReclaim::Hugepages));
    }
}
