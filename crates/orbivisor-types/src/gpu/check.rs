//! 노드 GPU 준비 점검(설계 §4.3, `GET /nodes/{key}/gpu-check`는 94-7): 노드가 알린 GPU·노드 설정·풀로 줄마다
//! `ok|warn|fail`과 고칠 명령 한 줄을 낸다. 커널 명령 줄·모듈 설정은 바꾸지 않고 안내만 한다.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::node::{GpuIsolation, NodeGpuConfig, NodeGpus};
use super::pool::{GpuMode, GpuPool, owner};

/// 점검 줄의 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
// 스키마 이름은 `GpuCheckState`(같은 이름의 다른 스키마가 있다 — 94-7)
#[cfg_attr(feature = "openapi", schema(as = GpuCheckState))]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Ok,
    Warn,
    Fail,
}

/// 점검 줄 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CheckLine {
    /// 무엇(`iommu`, `vfio`, `0000:41:00.0 isolation` 따위)
    pub item: String,
    pub state: CheckState,
    pub detail: String,
    /// 고칠 명령 한 줄
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fix: Option<String>,
}

/// 커널 명령 줄에 IOMMU를 켜는 안내(Intel·AMD 둘 다 — 다른 쪽 인자는 커널이 무시한다)
pub const FIX_IOMMU: &str =
    "grubby --update-kernel=ALL --args=\"intel_iommu=on amd_iommu=on iommu=pt\" && reboot";
pub const FIX_INTERRUPTS: &str =
    "echo \"options vfio_iommu_type1 allow_unsafe_interrupts=1\" > /etc/modprobe.d/vfio.conf";
pub const FIX_VFIO: &str = "modprobe vfio-pci && echo vfio-pci > /etc/modules-load.d/vfio-pci.conf";

/// 노드 `node`(든 노드 그룹 `groups`)의 GPU 준비 점검. 차례: 찾기 오류 → IOMMU → 인터럽트 재매핑 → vfio → NVIDIA(vgpu·mig
/// 풀이 이 노드 장치를 가질 때) → 장치마다(주소 순) → 노드 설정(VF 수·제외).
pub fn gpu_check(
    node: &str,
    groups: &BTreeSet<String>,
    gpus: &NodeGpus,
    config: &NodeGpuConfig,
    pools: &[&GpuPool],
) -> Vec<CheckLine> {
    let mut out = Vec::new();
    let mut push = |item: &str, state, detail: String, fix: Option<String>| {
        out.push(CheckLine {
            item: item.to_string(),
            state,
            detail,
            fix,
        })
    };
    if let Some(e) = &gpus.error {
        push("discovery", CheckState::Fail, e.clone(), None);
    }
    if gpus.iommu.enabled {
        push("iommu", CheckState::Ok, "IOMMU is on".into(), None);
        if gpus.iommu.interrupt_remapping {
            push(
                "interrupt remapping",
                CheckState::Ok,
                "interrupt remapping is on".into(),
                None,
            );
        } else {
            push(
                "interrupt remapping",
                CheckState::Warn,
                "interrupt remapping is off; vfio refuses devices unless unsafe interrupts are allowed"
                    .into(),
                Some(FIX_INTERRUPTS.into()),
            );
        }
    } else {
        push(
            "iommu",
            CheckState::Fail,
            "IOMMU is off".into(),
            Some(FIX_IOMMU.into()),
        );
    }
    if gpus.vfio {
        push("vfio", CheckState::Ok, "vfio-pci is loaded".into(), None);
    } else {
        push(
            "vfio",
            CheckState::Fail,
            "vfio-pci is not loaded".into(),
            Some(FIX_VFIO.into()),
        );
    }
    // 장치마다 가진 풀(제외 장치는 풀에 들지 않음)
    let owned: Vec<_> = gpus
        .devices
        .iter()
        .map(|d| {
            let pool = (!config.exclude.contains(&d.address))
                .then(|| owner(pools, node, groups, d))
                .flatten();
            (d, pool)
        })
        .collect();
    let needs_vgpu = owned
        .iter()
        .any(|(_, p)| p.is_some_and(|p| p.spec.mode != GpuMode::Passthrough));
    match &gpus.nvidia {
        None if needs_vgpu => push(
            "nvidia driver",
            CheckState::Fail,
            "the nvidia driver is not loaded".into(),
            None,
        ),
        None => {}
        Some(nv) => {
            if needs_vgpu {
                if nv.vgpu_manager {
                    push(
                        "nvidia vgpu manager",
                        CheckState::Ok,
                        format!("nvidia vGPU manager (driver {})", nv.driver),
                        None,
                    );
                } else {
                    push(
                        "nvidia vgpu manager",
                        CheckState::Fail,
                        format!("nvidia vGPU manager not found (driver {})", nv.driver),
                        None,
                    );
                }
            }
            if nv.nvml {
                push("nvml", CheckState::Ok, "NVML is available".into(), None);
            } else {
                push(
                    "nvml",
                    CheckState::Warn,
                    "NVML is not available; MIG is read with nvidia-smi and there are no GPU metrics"
                        .into(),
                    None,
                );
            }
        }
    }
    let mut devices = owned;
    devices.sort_by(|a, b| a.0.address.cmp(&b.0.address));
    for (d, pool) in devices {
        let a = d.address.as_str();
        if config.exclude.contains(&d.address) {
            push(a, CheckState::Ok, "excluded by node config".into(), None);
            continue;
        }
        let Some(pool) = pool else {
            push(a, CheckState::Ok, "not in a gpu pool".into(), None);
            continue;
        };
        let name = &pool.name;
        let (state, detail, fix) = match pool.spec.mode {
            GpuMode::Passthrough => match &d.isolation {
                GpuIsolation::NoIommu => (
                    CheckState::Fail,
                    "has no IOMMU group (IOMMU off)".to_string(),
                    None,
                ),
                GpuIsolation::Shared { others } => (
                    CheckState::Fail,
                    format!(
                        "shares its IOMMU group with {}; passthrough needs the whole group",
                        others.join(", ")
                    ),
                    None,
                ),
                GpuIsolation::Isolated if d.boot_vga => (
                    CheckState::Warn,
                    format!("boot VGA (host console) in passthrough gpu pool {name}"),
                    Some(format!("orbivisorctl node gpu set {node} --exclude {a}")),
                ),
                GpuIsolation::Isolated => {
                    let group = d.iommu_group.map(|g| g.to_string()).unwrap_or_default();
                    match d.driver.as_deref() {
                        Some("vfio-pci") => (
                            CheckState::Ok,
                            format!("passthrough gpu pool {name}, vfio-pci, IOMMU group {group}"),
                            None,
                        ),
                        other => (
                            CheckState::Warn,
                            format!(
                                "bound to {}; the node binds it to vfio-pci for gpu pool {name}",
                                other.unwrap_or("no driver")
                            ),
                            None,
                        ),
                    }
                }
            },
            GpuMode::Vgpu => {
                let types = d.vgpu_types.iter().filter(|t| !t.mig_backed()).count();
                if types == 0 {
                    (
                        CheckState::Warn,
                        format!("offers no vGPU types for vgpu gpu pool {name}"),
                        None,
                    )
                } else {
                    (
                        CheckState::Ok,
                        format!("vgpu gpu pool {name}, {types} vGPU types"),
                        None,
                    )
                }
            }
            GpuMode::Mig => match &d.mig {
                Some(m) if m.reset_required => (
                    CheckState::Warn,
                    "MIG mode changed; reset the GPU (or reboot the node) to apply it".to_string(),
                    Some(format!("nvidia-smi -r -i {a}")),
                ),
                Some(m) if m.enabled && m.layout_pending => (
                    CheckState::Warn,
                    format!(
                        "MIG layout differs from mig gpu pool {name}; it changes when no VM uses the GPU"
                    ),
                    None,
                ),
                Some(m) if m.enabled => (
                    CheckState::Ok,
                    format!("mig gpu pool {name}, {} MIG instances", m.instances.len()),
                    None,
                ),
                _ => (
                    CheckState::Warn,
                    "MIG is off; the node turns it on when the GPU is free (a GPU reset may be needed)"
                        .to_string(),
                    None,
                ),
            },
        };
        push(a, state, detail, fix);
    }
    for (address, want) in &config.vfs {
        let item = format!("{address} vfs");
        let (state, detail) = match gpus.device(address).map(|d| d.vfs) {
            None => (CheckState::Fail, "no such GPU on this node".to_string()),
            Some(None) => (CheckState::Fail, "the device has no SR-IOV".to_string()),
            Some(Some(v)) if v.total < *want => (
                CheckState::Fail,
                format!("the device supports only {} VFs", v.total),
            ),
            Some(Some(v)) if v.enabled != *want => (
                CheckState::Warn,
                format!(
                    "{} of {want} VFs enabled (device supports {})",
                    v.enabled, v.total
                ),
            ),
            Some(Some(_)) => (CheckState::Ok, format!("{want} VFs enabled")),
        };
        push(&item, state, detail, None);
    }
    for address in &config.exclude {
        if gpus.device(address).is_none() {
            push(
                &format!("{address} exclude"),
                CheckState::Warn,
                "no such GPU on this node".into(),
                None,
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::node::{GpuDevice, IommuState, MigState, NvidiaHost, SriovVfs};
    use crate::gpu::pool::{GpuPoolSpec, GpuSelector};

    fn line(item: &str, state: CheckState, detail: &str, fix: Option<&str>) -> CheckLine {
        CheckLine {
            item: item.into(),
            state,
            detail: detail.into(),
            fix: fix.map(str::to_string),
        }
    }

    fn pool(name: &str, mode: GpuMode, device_id: &str) -> GpuPool {
        GpuPool::new(
            name,
            GpuPoolSpec {
                mode,
                select: Some(GpuSelector {
                    vendor_id: "10de".into(),
                    device_ids: vec![device_id.into()],
                    ..Default::default()
                }),
                devices: vec![],
                vgpu_types: vec![],
                mig_layout: if mode == GpuMode::Mig {
                    vec!["7g.80gb".into()]
                } else {
                    vec![]
                },
                allowed_folders: vec![],
                description: None,
                enabled: true,
            },
        )
    }

    fn device(address: &str, device_id: &str) -> GpuDevice {
        GpuDevice {
            address: address.into(),
            vendor_id: "10de".into(),
            device_id: device_id.into(),
            iommu_group: Some(3),
            isolation: GpuIsolation::Isolated,
            driver: Some("vfio-pci".into()),
            ..Default::default()
        }
    }

    /// GPU 없는 노드(실험실 svc01·svc02 — aarch64 TCG): IOMMU 꺼짐·vfio 없음
    #[test]
    fn no_iommu_node() {
        let lines = gpu_check(
            "svc01",
            &BTreeSet::new(),
            &NodeGpus::default(),
            &NodeGpuConfig::default(),
            &[],
        );
        assert_eq!(
            lines,
            vec![
                line("iommu", CheckState::Fail, "IOMMU is off", Some(FIX_IOMMU)),
                line(
                    "vfio",
                    CheckState::Fail,
                    "vfio-pci is not loaded",
                    Some(FIX_VFIO)
                ),
            ]
        );
    }

    #[test]
    fn ready_and_broken_devices() {
        let mut shared = device("0000:42:00.0", "26b9");
        shared.isolation = GpuIsolation::Shared {
            others: vec!["0000:40:01.0".into()],
        };
        shared.driver = Some("nvidia".into());
        let mut console = device("0000:03:00.0", "26b9");
        console.boot_vga = true;
        let mut mig = device("0000:81:00.0", "20b5");
        mig.driver = Some("nvidia".into());
        mig.mig = Some(MigState::default());
        let mut pending = device("0000:82:00.0", "20b5");
        pending.mig = Some(MigState {
            enabled: true,
            layout_pending: true,
            ..Default::default()
        });
        let mut sriov = device("0000:c1:00.0", "0bad");
        sriov.vfs = Some(SriovVfs {
            total: 16,
            enabled: 4,
        });
        let gpus = NodeGpus {
            iommu: IommuState {
                enabled: true,
                interrupt_remapping: false,
            },
            vfio: true,
            nvidia: Some(NvidiaHost {
                driver: "550.90.05".into(),
                vgpu_manager: false,
                mode: None,
                nvml: false,
            }),
            devices: vec![
                console,
                device("0000:41:00.0", "26b9"),
                shared,
                mig,
                pending,
                sriov,
            ],
            error: Some("nvml timed out".into()),
        };
        let config = NodeGpuConfig {
            vfs: [
                ("0000:c1:00.0".to_string(), 8),
                ("0000:d1:00.0".to_string(), 2),
            ]
            .into(),
            exclude: vec!["0000:e1:00.0".into()],
        };
        let pt = pool("pt", GpuMode::Passthrough, "26b9");
        let m = pool("mig", GpuMode::Mig, "20b5");
        let lines = gpu_check("n1", &BTreeSet::new(), &gpus, &config, &[&pt, &m]);
        let want = vec![
            line("discovery", CheckState::Fail, "nvml timed out", None),
            line("iommu", CheckState::Ok, "IOMMU is on", None),
            line(
                "interrupt remapping",
                CheckState::Warn,
                "interrupt remapping is off; vfio refuses devices unless unsafe interrupts are allowed",
                Some(FIX_INTERRUPTS),
            ),
            line("vfio", CheckState::Ok, "vfio-pci is loaded", None),
            line(
                "nvidia vgpu manager",
                CheckState::Fail,
                "nvidia vGPU manager not found (driver 550.90.05)",
                None,
            ),
            line(
                "nvml",
                CheckState::Warn,
                "NVML is not available; MIG is read with nvidia-smi and there are no GPU metrics",
                None,
            ),
            line(
                "0000:03:00.0",
                CheckState::Warn,
                "boot VGA (host console) in passthrough gpu pool pt",
                Some("orbivisorctl node gpu set n1 --exclude 0000:03:00.0"),
            ),
            line(
                "0000:41:00.0",
                CheckState::Ok,
                "passthrough gpu pool pt, vfio-pci, IOMMU group 3",
                None,
            ),
            line(
                "0000:42:00.0",
                CheckState::Fail,
                "shares its IOMMU group with 0000:40:01.0; passthrough needs the whole group",
                None,
            ),
            line(
                "0000:81:00.0",
                CheckState::Warn,
                "MIG is off; the node turns it on when the GPU is free (a GPU reset may be needed)",
                None,
            ),
            line(
                "0000:82:00.0",
                CheckState::Warn,
                "MIG layout differs from mig gpu pool mig; it changes when no VM uses the GPU",
                None,
            ),
            line("0000:c1:00.0", CheckState::Ok, "not in a gpu pool", None),
            line(
                "0000:c1:00.0 vfs",
                CheckState::Warn,
                "4 of 8 VFs enabled (device supports 16)",
                None,
            ),
            line(
                "0000:d1:00.0 vfs",
                CheckState::Fail,
                "no such GPU on this node",
                None,
            ),
            line(
                "0000:e1:00.0 exclude",
                CheckState::Warn,
                "no such GPU on this node",
                None,
            ),
        ];
        for (got, want) in lines.iter().zip(&want) {
            assert_eq!(got, want);
        }
        assert_eq!(lines.len(), want.len(), "{lines:#?}");
    }
}
