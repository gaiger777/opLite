//! GPU 풀(새 Raft 종류 `GpuPool`, 설계 §5): "같은 방식으로 쓰는 같은 종류 GPU의 모음". VM은 풀 이름과 프로필로 청하므로
//! 그 풀에 장치가 있는 노드면 어디든 갈 수 있다. 상태는 리더가 노드 `gpus`와 VM 할당을 합쳐 쓴다(94-3).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::node::GpuDevice;
use super::{
    GpuError, MAX_MIG_INSTANCES, check_description, check_name, is_false, is_mig_profile,
    is_pci_address, is_pci_id, is_type_name, yes,
};
use crate::resource::{Kind, Resource, ResourceSpec};

pub type GpuPool = Resource<GpuPoolSpec, GpuPoolStatus>;

/// GPU를 VM에 주는 방식
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GpuMode {
    /// 장치를 통째로(vfio-pci). 프로필이 없다.
    Passthrough,
    /// 시분할 vGPU(NVIDIA 형식 이름 — `L40S-4Q`)
    Vgpu,
    /// MIG 인스턴스(MIG 프로필 `3g.40gb` 또는 MIG-backed vGPU 형식 `A100-3-20C`)
    Mig,
}

impl GpuMode {
    pub fn as_str(self) -> &'static str {
        match self {
            GpuMode::Passthrough => "passthrough",
            GpuMode::Vgpu => "vgpu",
            GpuMode::Mig => "mig",
        }
    }
}

/// GPU 풀 설정(설계 §5.2)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GpuPoolSpec {
    pub mode: GpuMode,
    /// 장치를 조건으로 고른다. `devices`와 둘 중 하나만.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub select: Option<GpuSelector>,
    /// 장치를 하나하나 적는다. `select`와 둘 중 하나만.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub devices: Vec<PoolDevice>,
    /// 허용하는 vGPU 형식 이름(vgpu·mig). 비면 노드가 보이는 모든 형식.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vgpu_types: Vec<String>,
    /// mig: GPU마다 둘 MIG 배치(프로필 목록, 예: `["3g.40gb","2g.20gb","2g.20gb"]`)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub mig_layout: Vec<String>,
    /// VM GPU 청구를 넣을 수 있는 VM 폴더(`Folder` id). 비면 모두(설계 §11).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub allowed_folders: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub description: Option<String>,
    /// 끄면 새 청구에 장치를 주지 않는다(붙은 VM은 그대로).
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub enabled: bool,
}

/// 장치 고르는 조건. 모두 맞아야 한다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GpuSelector {
    /// PCI vendor id(예: `10de`)
    pub vendor_id: String,
    /// PCI device id 목록(예: `["20b5"]`). 비면 그 제조사의 모든 장치.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub device_ids: Vec<String>,
    /// 모델 이름에 든 글(대소문자 무시)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub model_contains: Option<String>,
    /// 이 노드 그룹의 노드만
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node_group: Option<String>,
    /// 이 노드들만. 비면 모든 노드.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: Vec<String>,
    /// passthrough에서 PF 대신 SR-IOV VF를 고른다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vf: bool,
}

/// 손으로 적은 장치
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PoolDevice {
    /// 노드 이름
    pub node: String,
    /// PCI 주소
    pub address: String,
}

impl ResourceSpec for GpuPoolSpec {
    const KIND: Kind = Kind::GpuPool;
    type Status = GpuPoolStatus;
}

/// GPU 풀 상태(리더가 씀)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct GpuPoolStatus {
    /// 장치가 있는 노드(이름 순)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: Vec<PoolNodeStatus>,
    /// 프로필마다의 자리
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub capacity: Vec<PoolCapacity>,
    /// 경고(`mixed_models`, 다른 풀과 겹친 장치 따위)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub warnings: Vec<String>,
}

/// 풀의 노드 하나
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct PoolNodeStatus {
    pub node: String,
    pub devices: Vec<String>,
    /// 노드가 장치를 풀 방식대로 맞췄다(vfio 묶음·VF·MIG 배치).
    pub ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 프로필 하나의 자리
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
// 스키마 이름은 `GpuPoolCapacity`(같은 이름의 다른 스키마가 있다 — 94-7)
#[cfg_attr(feature = "openapi", schema(as = GpuPoolCapacity))]
#[serde(default)]
pub struct PoolCapacity {
    /// passthrough는 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub profile: Option<String>,
    pub total: u32,
    pub used: u32,
}

impl GpuPoolSpec {
    /// 모양 검사(설계 §5.2). 노드·노드 그룹이 있는지, 다른 풀과 겹치는지는 저장소를 보는 API가 한다.
    pub fn validate(&self) -> Result<(), GpuError> {
        match (&self.select, self.devices.is_empty()) {
            (Some(s), true) => {
                if !is_pci_id(&s.vendor_id) {
                    return Err(GpuError::PciId(s.vendor_id.clone()));
                }
                if let Some(bad) = s.device_ids.iter().find(|d| !is_pci_id(d)) {
                    return Err(GpuError::PciId(bad.clone()));
                }
                if s.model_contains
                    .as_ref()
                    .is_some_and(|m| m.trim().is_empty())
                {
                    return Err(GpuError::EmptyModel);
                }
                if let Some(g) = &s.node_group {
                    check_name(g, GpuError::Name)?;
                }
                let mut seen = BTreeSet::new();
                for n in &s.nodes {
                    check_name(n, GpuError::NodeName)?;
                    if !seen.insert(n) {
                        return Err(GpuError::DuplicateNode(n.clone()));
                    }
                }
                if s.vf && self.mode != GpuMode::Passthrough {
                    return Err(GpuError::VfNotPassthrough);
                }
            }
            (None, false) => {
                let mut seen = BTreeSet::new();
                for d in &self.devices {
                    check_name(&d.node, GpuError::NodeName)?;
                    if !is_pci_address(&d.address) {
                        return Err(GpuError::Address(d.address.clone()));
                    }
                    if !seen.insert((&d.node, &d.address)) {
                        return Err(GpuError::DuplicateDevice(d.address.clone()));
                    }
                }
            }
            _ => return Err(GpuError::PoolSelector),
        }
        match self.mode {
            GpuMode::Passthrough => {
                if !self.vgpu_types.is_empty() || !self.mig_layout.is_empty() {
                    return Err(GpuError::ProfilesOnPassthrough);
                }
            }
            GpuMode::Vgpu => {
                if !self.mig_layout.is_empty() {
                    return Err(GpuError::MigLayoutOnVgpu);
                }
            }
            GpuMode::Mig => {
                if self.mig_layout.is_empty() {
                    return Err(GpuError::MigLayoutMissing);
                }
                if self.mig_layout.len() > MAX_MIG_INSTANCES {
                    return Err(GpuError::MigLayoutTooLong);
                }
                if let Some(bad) = self.mig_layout.iter().find(|p| !is_mig_profile(p)) {
                    return Err(GpuError::MigProfile(bad.clone()));
                }
            }
        }
        let mut seen = BTreeSet::new();
        for t in &self.vgpu_types {
            if !is_type_name(t) {
                return Err(GpuError::TypeName(t.clone()));
            }
            if !seen.insert(t) {
                return Err(GpuError::DuplicateType(t.clone()));
            }
        }
        check_description(&self.description)
    }

    /// 노드 `node`(든 노드 그룹 `groups`)의 장치가 이 풀의 조건에 맞는지. 제외 장치(`NodeGpuConfig.exclude`)는 부르는
    /// 쪽이 먼저 뺀다. 여러 풀이 맞으면 먼저 만든 풀이 갖는다([`owner`]).
    pub fn matches(&self, node: &str, groups: &BTreeSet<String>, device: &GpuDevice) -> bool {
        match &self.select {
            Some(s) => {
                s.vendor_id == device.vendor_id
                    && (s.device_ids.is_empty() || s.device_ids.contains(&device.device_id))
                    && s.model_contains
                        .as_ref()
                        .is_none_or(|m| device.model.to_lowercase().contains(&m.to_lowercase()))
                    && s.node_group.as_ref().is_none_or(|g| groups.contains(g))
                    && (s.nodes.is_empty() || s.nodes.iter().any(|n| n == node))
                    && s.vf == device.vf_of.is_some()
            }
            None => self
                .devices
                .iter()
                .any(|d| d.node == node && d.address == device.address),
        }
    }

    /// 프로필이 이 풀에서 허용되는지(모드별 규칙, 설계 §5.2). passthrough는 프로필이 없어야 하고, vgpu·mig는 있어야 한다.
    pub fn check_profile(&self, pool: &str, profile: Option<&str>) -> Result<(), GpuError> {
        let not_allowed = |p: &str| GpuError::ProfileNotAllowed {
            pool: pool.to_string(),
            profile: p.to_string(),
        };
        match (self.mode, profile) {
            (GpuMode::Passthrough, None) => Ok(()),
            (GpuMode::Passthrough, Some(_)) => Err(GpuError::ProfileOnPassthrough(pool.into())),
            (mode, None) => Err(GpuError::ProfileRequired {
                pool: pool.into(),
                mode: mode.as_str(),
            }),
            (GpuMode::Mig, Some(p)) if is_mig_profile(p) => {
                if self.mig_layout.iter().any(|m| m == p) {
                    Ok(())
                } else {
                    Err(not_allowed(p))
                }
            }
            (_, Some(p)) => {
                if !is_type_name(p) {
                    Err(GpuError::TypeName(p.into()))
                } else if self.vgpu_types.is_empty() || self.vgpu_types.iter().any(|t| t == p) {
                    Ok(())
                } else {
                    Err(not_allowed(p))
                }
            }
        }
    }
}

/// 장치를 가진 풀: 조건이 맞는 풀 가운데 먼저 만든 것(id가 v7이라 작은 id가 먼저). 없으면 None.
pub fn owner<'a>(
    pools: &[&'a GpuPool],
    node: &str,
    groups: &BTreeSet<String>,
    device: &GpuDevice,
) -> Option<&'a GpuPool> {
    pools
        .iter()
        .copied()
        .filter(|p| p.spec.matches(node, groups, device))
        .min_by_key(|p| p.id)
}

/// [`owner`]와 같되 노드의 장치 목록 `gpus`를 보고, PF를 vgpu 풀이 가진 SR-IOV VF는 어느 풀에도 주지 않는다(계획 126 — 그 VF는
/// vGPU 하나가 되므로 `select.vf` passthrough 풀이 따로 잡으면 같은 VF를 두 번 준다). 노드 설정의 제외 장치는 부르는 쪽이 먼저 뺀다.
pub fn owner_on<'a>(
    pools: &[&'a GpuPool],
    node: &str,
    groups: &BTreeSet<String>,
    gpus: &super::node::NodeGpus,
    device: &GpuDevice,
) -> Option<&'a GpuPool> {
    if let Some(pf) = device.vf_of.as_deref().and_then(|a| gpus.device(a))
        && owner(pools, node, groups, pf).is_some_and(|p| p.spec.mode == GpuMode::Vgpu)
    {
        return None;
    }
    owner(pools, node, groups, device)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 검사 표의 줄: 이름(또는 모드), 고치기, 기대
    type Row<'a, K, T> = (K, &'a dyn Fn(&mut T), Result<(), GpuError>);

    pub(crate) fn spec(mode: GpuMode) -> GpuPoolSpec {
        GpuPoolSpec {
            mode,
            select: Some(GpuSelector {
                vendor_id: "10de".into(),
                device_ids: vec!["26b9".into()],
                ..Default::default()
            }),
            devices: vec![],
            vgpu_types: vec![],
            mig_layout: vec![],
            allowed_folders: vec![],
            description: None,
            enabled: true,
        }
    }

    #[test]
    fn pool_wire_shape() {
        let s: GpuPoolSpec = serde_json::from_value(serde_json::json!({
            "mode": "passthrough", "select": {"vendor_id": "10de", "device_ids": ["26b9"]}
        }))
        .unwrap();
        assert_eq!(s, spec(GpuMode::Passthrough));
        assert!(s.enabled);
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::json!({
                "mode": "passthrough",
                "select": {"vendor_id": "10de", "device_ids": ["26b9"]},
                "enabled": true
            })
        );
        assert!(
            serde_json::from_value::<GpuPoolSpec>(serde_json::json!({
                "mode": "passthrough", "devices": [], "profile": "x"
            }))
            .is_err()
        );
        let status = GpuPoolStatus {
            nodes: vec![PoolNodeStatus {
                node: "n1".into(),
                devices: vec!["0000:41:00.0".into()],
                ready: true,
                error: None,
            }],
            capacity: vec![PoolCapacity {
                profile: None,
                total: 1,
                used: 0,
            }],
            warnings: vec![],
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "nodes": [{"node": "n1", "devices": ["0000:41:00.0"], "ready": true}],
                "capacity": [{"total": 1, "used": 0}]
            })
        );
        assert_eq!(
            serde_json::from_value::<GpuPoolStatus>(json).unwrap(),
            status
        );
        assert_eq!(
            serde_json::to_value(GpuPoolStatus::default()).unwrap(),
            serde_json::json!({})
        );
    }

    /// 400 표: 셀렉터·장치 목록, 꼴, 모드별 프로필 규칙
    #[test]
    fn pool_validation_table() {
        use GpuError as E;
        let with = |mode, f: &dyn Fn(&mut GpuPoolSpec)| {
            let mut s = spec(mode);
            f(&mut s);
            s.validate()
        };
        let devices = |s: &mut GpuPoolSpec| {
            s.select = None;
            s.devices = vec![PoolDevice {
                node: "n1".into(),
                address: "0000:41:00.0".into(),
            }];
        };
        // 표의 닫힘이 빌린 값은 이 호출이 끝날 때까지 산다.
        let run = |table: Vec<Row<GpuMode, GpuPoolSpec>>| {
            for (i, (mode, f, want)) in table.into_iter().enumerate() {
                assert_eq!(with(mode, f), want, "row {i}");
            }
        };
        run(vec![
            (GpuMode::Passthrough, &|_| {}, Ok(())),
            (GpuMode::Passthrough, &devices, Ok(())),
            (
                GpuMode::Passthrough,
                &|s| {
                    devices(s);
                    s.select = Some(GpuSelector::default());
                },
                Err(E::PoolSelector),
            ),
            (
                GpuMode::Passthrough,
                &|s| s.select = None,
                Err(E::PoolSelector),
            ),
            (
                GpuMode::Passthrough,
                &|s| s.select.as_mut().unwrap().vendor_id = "10DE".into(),
                Err(E::PciId("10DE".into())),
            ),
            (
                GpuMode::Passthrough,
                &|s| s.select.as_mut().unwrap().device_ids = vec!["20b".into()],
                Err(E::PciId("20b".into())),
            ),
            (
                GpuMode::Passthrough,
                &|s| s.select.as_mut().unwrap().model_contains = Some(" ".into()),
                Err(E::EmptyModel),
            ),
            (
                GpuMode::Passthrough,
                &|s| s.select.as_mut().unwrap().node_group = Some("GPU".into()),
                Err(E::Name("GPU".into())),
            ),
            (
                GpuMode::Passthrough,
                &|s| s.select.as_mut().unwrap().nodes = vec!["a".into(), "a".into()],
                Err(E::DuplicateNode("a".into())),
            ),
            (
                GpuMode::Passthrough,
                &|s| {
                    devices(s);
                    s.devices[0].address = "0000:41:00.9".into();
                },
                Err(E::Address("0000:41:00.9".into())),
            ),
            (
                GpuMode::Passthrough,
                &|s| {
                    devices(s);
                    s.devices.push(s.devices[0].clone());
                },
                Err(E::DuplicateDevice("0000:41:00.0".into())),
            ),
            (
                GpuMode::Passthrough,
                &|s| s.vgpu_types = vec!["L40S-4Q".into()],
                Err(E::ProfilesOnPassthrough),
            ),
            (
                GpuMode::Passthrough,
                &|s| s.select.as_mut().unwrap().vf = true,
                Ok(()),
            ),
            (
                GpuMode::Vgpu,
                &|s| s.select.as_mut().unwrap().vf = true,
                Err(E::VfNotPassthrough),
            ),
            (
                GpuMode::Vgpu,
                &|s| s.vgpu_types = vec!["L40S-4Q".into()],
                Ok(()),
            ),
            (
                GpuMode::Vgpu,
                &|s| s.vgpu_types = vec!["L40S 4Q".into()],
                Err(E::TypeName("L40S 4Q".into())),
            ),
            (
                GpuMode::Vgpu,
                &|s| s.vgpu_types = vec!["a".into(), "a".into()],
                Err(E::DuplicateType("a".into())),
            ),
            (
                GpuMode::Vgpu,
                &|s| s.mig_layout = vec!["3g.40gb".into()],
                Err(E::MigLayoutOnVgpu),
            ),
            (GpuMode::Mig, &|_| {}, Err(E::MigLayoutMissing)),
            (
                GpuMode::Mig,
                &|s| s.mig_layout = vec!["3g.40gb".into(), "2g.20gb".into(), "2g.20gb".into()],
                Ok(()),
            ),
            (
                GpuMode::Mig,
                &|s| s.mig_layout = vec!["3g.40GB".into()],
                Err(E::MigProfile("3g.40GB".into())),
            ),
            (
                GpuMode::Mig,
                &|s| s.mig_layout = vec!["1g.10gb".into(); 8],
                Err(E::MigLayoutTooLong),
            ),
            (
                GpuMode::Passthrough,
                &|s| s.description = Some("x".repeat(201)),
                Err(E::Description),
            ),
        ]);
    }

    #[test]
    fn profile_rules_per_mode() {
        use GpuError as E;
        let pt = spec(GpuMode::Passthrough);
        assert_eq!(pt.check_profile("p", None), Ok(()));
        assert_eq!(
            pt.check_profile("p", Some("L40S-4Q")),
            Err(E::ProfileOnPassthrough("p".into()))
        );
        let mut vg = spec(GpuMode::Vgpu);
        assert_eq!(
            vg.check_profile("v", None),
            Err(E::ProfileRequired {
                pool: "v".into(),
                mode: "vgpu"
            })
        );
        assert_eq!(vg.check_profile("v", Some("L40S-12Q")), Ok(()));
        vg.vgpu_types = vec!["L40S-4Q".into()];
        assert_eq!(vg.check_profile("v", Some("L40S-4Q")), Ok(()));
        assert_eq!(
            vg.check_profile("v", Some("L40S-12Q")),
            Err(E::ProfileNotAllowed {
                pool: "v".into(),
                profile: "L40S-12Q".into()
            })
        );
        let mut mig = spec(GpuMode::Mig);
        mig.mig_layout = vec!["3g.40gb".into()];
        assert_eq!(mig.check_profile("m", Some("3g.40gb")), Ok(()));
        assert!(mig.check_profile("m", Some("2g.20gb")).is_err());
        assert_eq!(mig.check_profile("m", Some("A100-3-40C")), Ok(()));
        mig.vgpu_types = vec!["A100-3-40C".into()];
        assert!(mig.check_profile("m", Some("A100-7-80C")).is_err());
    }

    #[test]
    fn selector_matches_devices_and_first_pool_owns() {
        let dev = GpuDevice {
            address: "0000:41:00.0".into(),
            vendor_id: "10de".into(),
            device_id: "26b9".into(),
            model: "NVIDIA L40S".into(),
            ..Default::default()
        };
        let none = BTreeSet::new();
        let mut s = spec(GpuMode::Passthrough);
        assert!(s.matches("n1", &none, &dev));
        s.select.as_mut().unwrap().model_contains = Some("l40s".into());
        assert!(s.matches("n1", &none, &dev));
        s.select.as_mut().unwrap().nodes = vec!["n2".into()];
        assert!(!s.matches("n1", &none, &dev));
        s.select.as_mut().unwrap().nodes.clear();
        s.select.as_mut().unwrap().node_group = Some("gpu".into());
        assert!(!s.matches("n1", &none, &dev));
        assert!(s.matches("n1", &BTreeSet::from(["gpu".to_string()]), &dev));
        // VF 셀렉터는 VF만, 아니면 PF만
        let mut vf = spec(GpuMode::Passthrough);
        vf.select.as_mut().unwrap().vf = true;
        assert!(!vf.matches("n1", &none, &dev));
        let vf_dev = GpuDevice {
            vf_of: Some("0000:41:00.0".into()),
            address: "0000:41:00.4".into(),
            ..dev.clone()
        };
        assert!(vf.matches("n1", &none, &vf_dev));
        assert!(!spec(GpuMode::Passthrough).matches("n1", &none, &vf_dev));
        // 장치 목록
        let mut list = spec(GpuMode::Passthrough);
        list.select = None;
        list.devices = vec![PoolDevice {
            node: "n1".into(),
            address: "0000:41:00.0".into(),
        }];
        assert!(list.matches("n1", &none, &dev));
        assert!(!list.matches("n2", &none, &dev));
        // 둘이 맞으면 id가 작은(먼저 만든) 풀
        let mut a = GpuPool::new("a", spec(GpuMode::Passthrough));
        let mut b = GpuPool::new("b", list);
        a.id = Uuid::from_u128(2);
        b.id = Uuid::from_u128(1);
        assert_eq!(owner(&[&a, &b], "n1", &none, &dev).unwrap().name, "b");
        assert_eq!(owner(&[&a, &b], "n2", &none, &dev).unwrap().name, "a");
        assert!(owner(&[&b], "n2", &none, &dev).is_none());
    }

    /// 계획 126: PF를 vgpu 풀이 가지면 그 VF는 `select.vf` passthrough 풀에 들지 않는다.
    #[test]
    fn vfs_of_a_vgpu_pf_belong_to_no_pool() {
        let pf = GpuDevice {
            address: "0000:4d:00.0".into(),
            vendor_id: "8086".into(),
            device_id: "56c0".into(),
            ..Default::default()
        };
        let vf = GpuDevice {
            address: "0000:4d:00.1".into(),
            vf_of: Some(pf.address.clone()),
            device_id: "56c0".into(),
            ..pf.clone()
        };
        let gpus = super::super::node::NodeGpus {
            devices: vec![pf.clone(), vf.clone()],
            ..Default::default()
        };
        let none = BTreeSet::new();
        let intel = |mode, vf: bool| {
            let mut s = spec(mode);
            s.select = Some(GpuSelector {
                vendor_id: "8086".into(),
                vf,
                ..Default::default()
            });
            s
        };
        let mut vfs = GpuPool::new("vfs", intel(GpuMode::Passthrough, true));
        vfs.id = Uuid::from_u128(1);
        assert_eq!(
            owner_on(&[&vfs], "n1", &none, &gpus, &vf).unwrap().name,
            "vfs"
        );
        let mut share = GpuPool::new("flex", intel(GpuMode::Vgpu, false));
        share.id = Uuid::from_u128(2);
        assert!(owner_on(&[&vfs, &share], "n1", &none, &gpus, &vf).is_none());
        assert_eq!(
            owner_on(&[&vfs, &share], "n1", &none, &gpus, &pf)
                .unwrap()
                .name,
            "flex"
        );
        // PF를 passthrough 풀이 가지면 VF는 그대로 VF 풀의 것
        let mut whole = GpuPool::new("whole", intel(GpuMode::Passthrough, false));
        whole.id = Uuid::from_u128(3);
        assert_eq!(
            owner_on(&[&vfs, &whole], "n1", &none, &gpus, &vf)
                .unwrap()
                .name,
            "vfs"
        );
    }
}
