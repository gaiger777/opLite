//! VM의 GPU 청구(`VmSpec.gpus`, 설계 §6.1)·이동 정책(`VmSpec.gpu_policy`, §9)과 켠 노드가 쓰는 할당(`VmStatus.gpus`, §6.2).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::pool::{GpuMode, GpuPoolSpec};
use super::{
    GpuError, MAX_GPU_COUNT, MAX_GPU_REQUESTS, Strictness, check_name, is_false, is_pci_address,
};
use crate::vm::VmSpec;

/// GPU 청구 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GpuRequest {
    /// GPU 풀 이름
    pub pool: String,
    /// vGPU 형식(vgpu) 또는 MIG 프로필·MIG-backed 형식(mig). passthrough는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub profile: Option<String>,
    /// 1~8. 기본 1이면 쓰지 않는다.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    #[cfg_attr(feature = "openapi", schema(default = 1, minimum = 1, maximum = 8))]
    pub count: u8,
    /// 수동 고정: 이 PCI 주소의 장치(VM의 `node`도 있어야 함)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub device: Option<String>,
    /// 이 GPU를 주 화면으로(흉내 화면 끔)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub display: bool,
    /// 수동 고정의 세기: hard면 그 장치만, soft면 그 장치가 안 되면 같은 풀의 다른 장치. 기본 hard는 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Strictness::is_hard")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub pin: Strictness,
}

fn one() -> u8 {
    1
}

fn is_one(n: &u8) -> bool {
    *n == 1
}

impl GpuRequest {
    /// 풀 이름 하나로 된 청구(개수 1, 프로필 없음)
    pub fn new(pool: impl Into<String>) -> Self {
        GpuRequest {
            pool: pool.into(),
            profile: None,
            count: 1,
            device: None,
            display: false,
            pin: Strictness::Hard,
        }
    }

    /// 풀을 보지 않는 모양 검사
    pub fn validate(&self) -> Result<(), GpuError> {
        check_name(&self.pool, GpuError::Name)?;
        if !(1..=MAX_GPU_COUNT).contains(&self.count) {
            return Err(GpuError::Count);
        }
        if let Some(d) = &self.device
            && !is_pci_address(d)
        {
            return Err(GpuError::Address(d.clone()));
        }
        if self.device.is_none() && self.pin != Strictness::Hard {
            return Err(GpuError::PinWithoutDevice);
        }
        Ok(())
    }
}

/// GPU VM을 라이브로 옮길 수 없을 때(비우기·DPM·되돌아가기)의 정책(설계 §9). 없으면 설정, 그것도 없으면 `block`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GpuMovePolicy {
    /// 비우기·DPM을 멈추고 까닭을 보인다.
    #[default]
    Block,
    /// 정상 종료 → 다른 GPU 노드에서 켠다.
    Restart,
    /// 끄고 둔다.
    Stop,
}

/// VM의 GPU 하나에 실제로 준 것(켠 노드가 `running`과 함께 쓰고, 끄면 지움)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GpuAssignment {
    pub pool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub profile: Option<String>,
    /// 켠 노드
    pub node: Uuid,
    /// 물리 GPU의 PCI 주소(passthrough VF는 VF 주소)
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vgpu: Option<VgpuSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mig: Option<MigSlot>,
}

/// vGPU 인스턴스(mdev UUID 또는 벤더 VFIO VF)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VgpuSlot {
    /// 형식 id(`nvidia-1155`, 벤더 VFIO 번호)
    pub type_id: String,
    /// mdev UUID(VM id에서 만든 v5)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub uuid: Option<Uuid>,
    /// 벤더 VFIO VF의 PCI 주소
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vf: Option<String>,
}

/// MIG 인스턴스(GPU 인스턴스·계산 인스턴스)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MigSlot {
    pub gi: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ci: Option<u32>,
}

/// VM의 GPU 칸 검사(설계 §6.1): 청구마다 모양·풀·프로필 규칙, 한 풀 vgpu는 VM당 형식 하나, 수동 고정은 VM `node`가
/// 있어야 함, GPU VM은 메모리를 고정하므로 메모리 핫플러그(`max_memory_mib`)를 쓸 수 없음. `pool`은 풀 이름으로 설정을 찾는다.
/// GPU 칸이 비면 늘 통과한다.
pub fn validate_vm<'a>(
    spec: &VmSpec,
    pool: impl Fn(&str) -> Option<&'a GpuPoolSpec>,
) -> Result<(), GpuError> {
    if spec.gpus.is_empty() {
        return Ok(());
    }
    if spec.gpus.len() > MAX_GPU_REQUESTS {
        return Err(GpuError::TooManyRequests);
    }
    let mut vgpu_types: BTreeMap<&str, &str> = BTreeMap::new();
    for r in &spec.gpus {
        r.validate()?;
        let p = pool(&r.pool).ok_or_else(|| GpuError::PoolNotFound(r.pool.clone()))?;
        p.check_profile(&r.pool, r.profile.as_deref())?;
        if r.device.is_some() && spec.node.is_none() {
            return Err(GpuError::DeviceWithoutNode);
        }
        if p.mode == GpuMode::Vgpu
            && let Some(profile) = r.profile.as_deref()
            && *vgpu_types.entry(&r.pool).or_insert(profile) != profile
        {
            return Err(GpuError::MixedVgpuTypes(r.pool.clone()));
        }
    }
    if spec.max_memory_mib.is_some_and(|max| max > spec.memory_mib) {
        return Err(GpuError::MemoryNotPinnable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 검사 표의 줄: 이름(또는 모드), 고치기, 기대
    type Row<'a, K, T> = (K, &'a dyn Fn(&mut T), Result<(), GpuError>);
    use crate::gpu::pool::GpuSelector;

    #[test]
    fn request_wire_shape() {
        let r: GpuRequest = serde_json::from_value(serde_json::json!({"pool": "l40s"})).unwrap();
        assert_eq!(r, GpuRequest::new("l40s"));
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            serde_json::json!({"pool": "l40s"})
        );
        let full = GpuRequest {
            pool: "l40s".into(),
            profile: Some("L40S-4Q".into()),
            count: 2,
            device: Some("0000:41:00.0".into()),
            display: true,
            pin: Strictness::Soft,
        };
        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "pool": "l40s", "profile": "L40S-4Q", "count": 2, "device": "0000:41:00.0",
                "display": true, "pin": "soft"
            })
        );
        assert_eq!(serde_json::from_value::<GpuRequest>(json).unwrap(), full);
        assert!(
            serde_json::from_value::<GpuRequest>(serde_json::json!({"pool": "a", "n": 1})).is_err()
        );
        assert_eq!(
            serde_json::to_value(GpuMovePolicy::Restart).unwrap(),
            "restart"
        );
        assert_eq!(GpuMovePolicy::default(), GpuMovePolicy::Block);
        let a = GpuAssignment {
            pool: "l40s".into(),
            profile: Some("L40S-4Q".into()),
            node: Uuid::from_u128(1),
            address: "0000:41:00.0".into(),
            vgpu: Some(VgpuSlot {
                type_id: "nvidia-1155".into(),
                uuid: Some(Uuid::from_u128(9)),
                vf: None,
            }),
            mig: Some(MigSlot { gi: 1, ci: None }),
        };
        let json = serde_json::to_value(&a).unwrap();
        assert_eq!(
            json["vgpu"],
            serde_json::json!({"type_id": "nvidia-1155", "uuid": Uuid::from_u128(9)})
        );
        assert_eq!(json["mig"], serde_json::json!({"gi": 1}));
        assert_eq!(serde_json::from_value::<GpuAssignment>(json).unwrap(), a);
    }

    fn pool(mode: GpuMode) -> GpuPoolSpec {
        GpuPoolSpec {
            mode,
            select: Some(GpuSelector {
                vendor_id: "10de".into(),
                ..Default::default()
            }),
            devices: vec![],
            vgpu_types: vec![],
            mig_layout: if mode == GpuMode::Mig {
                vec!["3g.40gb".into()]
            } else {
                vec![]
            },
            allowed_folders: vec![],
            description: None,
            enabled: true,
        }
    }

    /// 400 표: 청구 모양, 풀 없음, 모드별 프로필, VM 규칙
    #[test]
    fn vm_gpu_validation_table() {
        use GpuError as E;
        let pt = pool(GpuMode::Passthrough);
        let vg = pool(GpuMode::Vgpu);
        let mig = pool(GpuMode::Mig);
        let lookup = |name: &str| match name {
            "pt" => Some(&pt),
            "vg" => Some(&vg),
            "mig" => Some(&mig),
            _ => None,
        };
        let req = |pool: &str, profile: Option<&str>| GpuRequest {
            profile: profile.map(str::to_string),
            ..GpuRequest::new(pool)
        };
        let base: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 4 }, "memory_mib": 8192, "machine": "q35"
        }))
        .unwrap();
        let check = |f: &dyn Fn(&mut VmSpec)| {
            let mut s = base.clone();
            f(&mut s);
            validate_vm(&s, lookup)
        };
        // 표의 닫힘이 빌린 값은 이 호출이 끝날 때까지 산다.
        let run = |table: Vec<Row<&str, VmSpec>>| {
            for (name, f, want) in table {
                assert_eq!(check(f), want, "{name}");
            }
        };
        run(vec![
            ("no gpus", &|_| {}, Ok(())),
            ("passthrough", &|s| s.gpus = vec![req("pt", None)], Ok(())),
            (
                "vgpu ×2 same type",
                &|s| s.gpus = vec![req("vg", Some("L40S-4Q")), req("vg", Some("L40S-4Q"))],
                Ok(()),
            ),
            (
                "mig profile",
                &|s| s.gpus = vec![req("mig", Some("3g.40gb"))],
                Ok(()),
            ),
            (
                "pool missing",
                &|s| s.gpus = vec![req("nope", None)],
                Err(E::PoolNotFound("nope".into())),
            ),
            (
                "bad pool name",
                &|s| s.gpus = vec![req("A", None)],
                Err(E::Name("A".into())),
            ),
            (
                "count 0",
                &|s| {
                    s.gpus = vec![GpuRequest {
                        count: 0,
                        ..req("pt", None)
                    }]
                },
                Err(E::Count),
            ),
            (
                "count 9",
                &|s| {
                    s.gpus = vec![GpuRequest {
                        count: 9,
                        ..req("pt", None)
                    }]
                },
                Err(E::Count),
            ),
            (
                "too many",
                &|s| s.gpus = vec![req("pt", None); 9],
                Err(E::TooManyRequests),
            ),
            (
                "profile on passthrough",
                &|s| s.gpus = vec![req("pt", Some("L40S-4Q"))],
                Err(E::ProfileOnPassthrough("pt".into())),
            ),
            (
                "vgpu without profile",
                &|s| s.gpus = vec![req("vg", None)],
                Err(E::ProfileRequired {
                    pool: "vg".into(),
                    mode: "vgpu",
                }),
            ),
            (
                "mig profile not in layout",
                &|s| s.gpus = vec![req("mig", Some("1g.10gb"))],
                Err(E::ProfileNotAllowed {
                    pool: "mig".into(),
                    profile: "1g.10gb".into(),
                }),
            ),
            (
                "mixed vgpu types",
                &|s| s.gpus = vec![req("vg", Some("L40S-4Q")), req("vg", Some("L40S-12Q"))],
                Err(E::MixedVgpuTypes("vg".into())),
            ),
            (
                "bad device",
                &|s| {
                    s.node = Some(Uuid::from_u128(1));
                    s.gpus = vec![GpuRequest {
                        device: Some("41:00.0".into()),
                        ..req("pt", None)
                    }]
                },
                Err(E::Address("41:00.0".into())),
            ),
            (
                "device without node",
                &|s| {
                    s.gpus = vec![GpuRequest {
                        device: Some("0000:41:00.0".into()),
                        ..req("pt", None)
                    }]
                },
                Err(E::DeviceWithoutNode),
            ),
            (
                "device with node",
                &|s| {
                    s.node = Some(Uuid::from_u128(1));
                    s.gpus = vec![GpuRequest {
                        device: Some("0000:41:00.0".into()),
                        pin: Strictness::Soft,
                        ..req("pt", None)
                    }]
                },
                Ok(()),
            ),
            (
                "soft pin without device",
                &|s| {
                    s.gpus = vec![GpuRequest {
                        pin: Strictness::Soft,
                        ..req("pt", None)
                    }]
                },
                Err(E::PinWithoutDevice),
            ),
            (
                "memory hotplug",
                &|s| {
                    s.max_memory_mib = Some(s.memory_mib * 2);
                    s.gpus = vec![req("pt", None)];
                },
                Err(E::MemoryNotPinnable),
            ),
        ]);
    }
}
