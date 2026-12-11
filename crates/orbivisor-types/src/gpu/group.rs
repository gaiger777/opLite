//! 노드 그룹(새 Raft 종류 `NodeGroup`, 설계 §8 — OpenStack 호스트 집합): 노드를 여러 그룹에 담고, 배치 규칙·HA 그룹·
//! GPU 풀·VM 배치가 그룹을 가리킨다. 멤버는 손 목록 ∪ 레이블 셀렉터 ∪ GPU 자동이고, 리더가 계산해 상태에 쓴다(94-3).
//! "아끼기"(`reserve`)는 GPU를 청하지 않는(또는 레이블이 없는) VM을 그룹 노드에서 밀어낸다.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::node::NodeGpus;
use super::pool::GpuPool;
use super::{
    DEFAULT_RESERVE_WEIGHT, GpuError, MAX_NAME_LEN, Strictness, check_description, check_name,
};
use crate::placement::{parse_tag, tag_matches};
use crate::resource::{Kind, Resource, ResourceSpec};

pub type NodeGroup = Resource<NodeGroupSpec, NodeGroupStatus>;

/// 노드 그룹 설정(설계 §8.2)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NodeGroupSpec {
    /// 손으로 넣은 노드 이름
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: Vec<String>,
    /// 이 레이블(`key=value`, 예: `gpu=a100`)을 가진 노드
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, example = "gpu=a100")
    )]
    pub selector: Option<String>,
    /// GPU가 있는 노드를 자동으로
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub auto_gpu: Option<GpuAuto>,
    /// GPU 노드 아끼기
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reserve: Option<Reserve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub description: Option<String>,
    /// 자유 메타데이터(OpenStack 집합 메타데이터 자리)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub metadata: BTreeMap<String, String>,
    /// 호스트 폴더나 공간(계획 101). 없으면 루트. 바꾸기는 `POST /folders/{id}/members`로만. `reserve.for = folder`면 이
    /// 폴더 하위 트리의 VM만 반긴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<uuid::Uuid>,
    /// 그룹 N+1(계획 101 §3.4): 이 그룹에 hard로 놓이는 VM을 켤 때 그룹 멤버만으로 남기는 HA 복구 자리
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ha_reserve: Option<crate::settings::HaReserve>,
}

/// GPU 자동 멤버
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GpuAuto {
    /// 이 풀의 장치가 있는 노드만. 없으면 GPU가 하나라도 있는 노드.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub pool: Option<String>,
}

/// GPU 노드 아끼기(설계 §8.2 — OpenStack 격리 집합)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Reserve {
    /// 누구를 위해 아끼나
    #[serde(rename = "for")]
    pub for_: ReserveFor,
    /// soft(기본)는 벌점, hard는 못 들어감
    #[serde(default = "soft")]
    #[cfg_attr(feature = "openapi", schema(default = "soft"))]
    pub mode: Strictness,
    /// soft 벌점 1~100(기본 80)
    #[serde(default = "default_weight")]
    #[cfg_attr(feature = "openapi", schema(default = 80, minimum = 1, maximum = 100))]
    pub weight: u8,
}

fn soft() -> Strictness {
    Strictness::Soft
}

fn default_weight() -> u8 {
    DEFAULT_RESERVE_WEIGHT
}

/// 아끼는 대상: GPU를 청하는 VM(`"gpu"`) 또는 이 레이블을 가진 VM(`{"labels": "team=ml"}`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReserveFor {
    Gpu,
    Labels(String),
    /// 그룹 폴더(`NodeGroupSpec.folder`)의 하위 트리에 있는 VM(계획 101 — 공간 전용)
    Folder,
}

impl ResourceSpec for NodeGroupSpec {
    const KIND: Kind = Kind::NodeGroup;
    type Status = NodeGroupStatus;
}

/// 노드 그룹 상태(리더가 계산해 바뀔 때만 씀)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodeGroupStatus {
    /// 멤버 노드 이름(이름 순)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub members: Vec<String>,
    /// 멤버가 겹치는 다른 공간 전용 그룹(계획 101 §3.3 — 셀렉터·GPU 자동 멤버가 나중에 겹친 때). 비면 없다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub overlaps: Vec<String>,
}

impl NodeGroupSpec {
    /// 모양 검사. 노드·풀이 있는지는 저장소를 보는 API가 한다.
    pub fn validate(&self) -> Result<(), GpuError> {
        if self.nodes.is_empty() && self.selector.is_none() && self.auto_gpu.is_none() {
            return Err(GpuError::EmptyGroup);
        }
        let mut seen = BTreeSet::new();
        for n in &self.nodes {
            check_name(n, GpuError::NodeName)?;
            if !seen.insert(n) {
                return Err(GpuError::DuplicateNode(n.clone()));
            }
        }
        if let Some(tag) = &self.selector
            && parse_tag(tag).is_none()
        {
            return Err(GpuError::Tag(tag.clone()));
        }
        if let Some(pool) = self.auto_gpu.as_ref().and_then(|a| a.pool.as_ref()) {
            check_name(pool, GpuError::Name)?;
        }
        if let Some(r) = &self.reserve {
            if let ReserveFor::Labels(tag) = &r.for_
                && parse_tag(tag).is_none()
            {
                return Err(GpuError::Tag(tag.clone()));
            }
            if !(1..=100).contains(&r.weight) {
                return Err(GpuError::Weight);
            }
            if r.for_ == ReserveFor::Folder && self.folder.is_none() {
                return Err(GpuError::ReserveNeedsFolder);
            }
        }
        if self.ha_reserve.is_some_and(|r| !r.valid()) {
            return Err(GpuError::HaReserve);
        }
        for (k, v) in &self.metadata {
            if k.is_empty() || k.len() > MAX_NAME_LEN || v.len() > 256 {
                return Err(GpuError::Metadata(k.clone()));
            }
        }
        check_description(&self.description)
    }
}

/// 멤버 계산에 쓰는 노드 하나
#[derive(Debug, Clone, Copy)]
pub struct GroupNode<'a> {
    pub name: &'a str,
    pub labels: &'a BTreeMap<String, String>,
    /// 노드가 알린 GPU(없으면 GPU 없음)
    pub gpus: Option<&'a NodeGpus>,
    /// 노드 설정의 제외 장치
    pub exclude: &'a [String],
}

/// 그룹 멤버 = 손 목록 ∪ 셀렉터에 맞는 노드 ∪ GPU 자동에 맞는 노드(설계 §8.2). 손 목록의 노드는 `nodes`에 없어도
/// 넣는다(아직 합류하지 않은 노드). GPU 자동의 풀 조건은 풀 셀렉터의 `node_group`을 보지 않는다 — 그룹이 풀을, 풀이 그룹을
/// 부르는 고리를 끊는다.
pub fn members(
    spec: &NodeGroupSpec,
    nodes: &[GroupNode<'_>],
    pools: &[&GpuPool],
) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = spec.nodes.iter().cloned().collect();
    let no_groups = BTreeSet::new();
    for n in nodes {
        let by_label = spec
            .selector
            .as_ref()
            .is_some_and(|tag| tag_matches(tag, n.labels));
        let by_gpu = spec.auto_gpu.as_ref().is_some_and(|auto| {
            let devices = n
                .gpus
                .into_iter()
                .flat_map(|g| &g.devices)
                .filter(|d| !n.exclude.contains(&d.address));
            match &auto.pool {
                None => devices.count() > 0,
                Some(name) => pools.iter().filter(|p| &p.name == name).any(|p| {
                    let mut spec = p.spec.clone();
                    if let Some(s) = spec.select.as_mut() {
                        s.node_group = None;
                    }
                    devices.clone().any(|d| spec.matches(n.name, &no_groups, d))
                }),
            }
        });
        if by_label || by_gpu {
            out.insert(n.name.to_string());
        }
    }
    out
}

/// VM 하나가 그룹 노드에 놓일 때 아끼기가 주는 영향
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReserveEffect {
    /// 아끼기 없음 또는 아끼는 대상인 VM
    None,
    /// soft: 벌점
    Penalty(u32),
    /// hard: 놓을 수 없음
    Forbidden,
}

/// 노드 `node`가 그룹 `group`(이름)의 상태 멤버(리더가 계산한 `status.members`)인지. 그룹이 없으면 아니다.
pub fn is_member(groups: &[NodeGroup], group: &str, node: &str) -> bool {
    groups
        .iter()
        .any(|g| g.name == group && g.status.members.iter().any(|m| m == node))
}

/// 노드 `node`가 든 그룹 이름(상태 멤버 — [`is_member`])
pub fn groups_of(groups: &[NodeGroup], node: &str) -> BTreeSet<String> {
    groups
        .iter()
        .filter(|g| g.status.members.iter().any(|m| m == node))
        .map(|g| g.name.clone())
        .collect()
}

/// 그룹의 아끼기가 이 VM(GPU를 청하는지, 레이블, 그룹 폴더의 하위 트리에 드는지 — 계획 101)에 주는 영향. 노드가 그룹
/// 멤버인지는 부르는 쪽이 본다.
pub fn reserve_effect(
    spec: &NodeGroupSpec,
    vm_has_gpu: bool,
    vm_labels: &BTreeMap<String, String>,
    vm_in_group_folder: bool,
) -> ReserveEffect {
    let Some(r) = &spec.reserve else {
        return ReserveEffect::None;
    };
    let wanted = match &r.for_ {
        ReserveFor::Gpu => vm_has_gpu,
        ReserveFor::Labels(tag) => tag_matches(tag, vm_labels),
        ReserveFor::Folder => vm_in_group_folder,
    };
    match (wanted, r.mode) {
        (true, _) => ReserveEffect::None,
        (false, Strictness::Soft) => ReserveEffect::Penalty(u32::from(r.weight)),
        (false, Strictness::Hard) => ReserveEffect::Forbidden,
    }
}

/// 이 그룹이 공간 전용(`reserve.for = folder`)이면 그 폴더(계획 101 §3.3)
pub fn dedicated_folder(spec: &NodeGroupSpec) -> Option<uuid::Uuid> {
    spec.reserve
        .as_ref()
        .filter(|r| r.for_ == ReserveFor::Folder)
        .and(spec.folder)
}

/// 공간 전용 그룹 가운데 멤버가 겹치는데 폴더가 서로 조상·자손이 아닌 짝(계획 101 §3.3). `groups`는 (이름, 전용 폴더,
/// 멤버), `related(a, b)`는 폴더 `a`가 `b`이거나 그 조상·자손인지다. 그룹 이름 → 겹치는 다른 그룹 이름(이름 순)을 낸다.
pub fn dedicated_overlaps<'a>(
    groups: &[(&'a str, uuid::Uuid, &BTreeSet<String>)],
    related: impl Fn(uuid::Uuid, uuid::Uuid) -> bool,
) -> BTreeMap<&'a str, BTreeSet<&'a str>> {
    let mut out: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (i, (a, fa, ma)) in groups.iter().enumerate() {
        for (b, fb, mb) in &groups[i + 1..] {
            if related(*fa, *fb) || ma.is_disjoint(mb) {
                continue;
            }
            out.entry(a).or_default().insert(b);
            out.entry(b).or_default().insert(a);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 검사 표의 줄: 이름(또는 모드), 고치기, 기대
    type Row<'a, K, T> = (K, &'a dyn Fn(&mut T), Result<(), GpuError>);
    use crate::gpu::node::GpuDevice;
    use crate::gpu::pool::{GpuMode, GpuPoolSpec, GpuSelector};

    fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn gpus(device_id: &str) -> NodeGpus {
        NodeGpus {
            devices: vec![GpuDevice {
                address: "0000:41:00.0".into(),
                vendor_id: "10de".into(),
                device_id: device_id.into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn group_wire_shape_and_defaults() {
        let g: NodeGroupSpec = serde_json::from_value(serde_json::json!({
            "auto_gpu": {}, "reserve": {"for": "gpu"}
        }))
        .unwrap();
        let reserve = g.reserve.clone().unwrap();
        assert_eq!(reserve.mode, Strictness::Soft);
        assert_eq!(reserve.weight, 80);
        assert_eq!(
            serde_json::to_value(&g).unwrap(),
            serde_json::json!({
                "auto_gpu": {}, "reserve": {"for": "gpu", "mode": "soft", "weight": 80}
            })
        );
        let labelled: NodeGroupSpec = serde_json::from_value(serde_json::json!({
            "nodes": ["n1"], "reserve": {"for": {"labels": "team=ml"}, "mode": "hard"},
            "metadata": {"rack": "a"}, "description": "ML"
        }))
        .unwrap();
        assert_eq!(
            labelled.reserve.as_ref().unwrap().for_,
            ReserveFor::Labels("team=ml".into())
        );
        let json = serde_json::to_value(&labelled).unwrap();
        assert_eq!(
            serde_json::from_value::<NodeGroupSpec>(json).unwrap(),
            labelled
        );
        assert!(
            serde_json::from_value::<NodeGroupSpec>(serde_json::json!({"nodes": [], "x": 1}))
                .is_err()
        );
        let status = NodeGroupStatus {
            overlaps: vec![],
            members: vec!["n1".into()],
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({"members": ["n1"]})
        );
        assert_eq!(
            serde_json::to_value(NodeGroupStatus::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn group_validation_table() {
        use GpuError as E;
        let ok = NodeGroupSpec {
            nodes: vec!["n1".into()],
            ..Default::default()
        };
        let with = |f: &dyn Fn(&mut NodeGroupSpec)| {
            let mut g = ok.clone();
            f(&mut g);
            g.validate()
        };
        let reserve = |for_| Reserve {
            for_,
            mode: Strictness::Soft,
            weight: 80,
        };
        // 표의 닫힘이 빌린 값은 이 호출이 끝날 때까지 산다.
        let run = |table: Vec<Row<&str, NodeGroupSpec>>| {
            for (name, f, want) in table {
                assert_eq!(with(f), want, "{name}");
            }
        };
        run(vec![
            ("nodes", &|_| {}, Ok(())),
            ("empty", &|g| g.nodes.clear(), Err(E::EmptyGroup)),
            (
                "selector only",
                &|g| {
                    g.nodes.clear();
                    g.selector = Some("gpu=a100".into());
                },
                Ok(()),
            ),
            (
                "bad selector",
                &|g| g.selector = Some("gpu".into()),
                Err(E::Tag("gpu".into())),
            ),
            (
                "auto only",
                &|g| {
                    g.nodes.clear();
                    g.auto_gpu = Some(GpuAuto::default());
                },
                Ok(()),
            ),
            (
                "bad auto pool",
                &|g| {
                    g.auto_gpu = Some(GpuAuto {
                        pool: Some("A".into()),
                    })
                },
                Err(E::Name("A".into())),
            ),
            (
                "bad node",
                &|g| g.nodes = vec!["N1".into()],
                Err(E::NodeName("N1".into())),
            ),
            (
                "dup node",
                &|g| g.nodes = vec!["n1".into(), "n1".into()],
                Err(E::DuplicateNode("n1".into())),
            ),
            (
                "reserve gpu",
                &|g| g.reserve = Some(reserve(ReserveFor::Gpu)),
                Ok(()),
            ),
            (
                "reserve bad labels",
                &|g| g.reserve = Some(reserve(ReserveFor::Labels("ml".into()))),
                Err(E::Tag("ml".into())),
            ),
            (
                "weight 0",
                &|g| {
                    g.reserve = Some(Reserve {
                        weight: 0,
                        ..reserve(ReserveFor::Gpu)
                    })
                },
                Err(E::Weight),
            ),
            (
                "weight 101",
                &|g| {
                    g.reserve = Some(Reserve {
                        weight: 101,
                        ..reserve(ReserveFor::Gpu)
                    })
                },
                Err(E::Weight),
            ),
            (
                "metadata key",
                &|g| g.metadata = BTreeMap::from([(String::new(), "x".into())]),
                Err(E::Metadata(String::new())),
            ),
            (
                "description",
                &|g| g.description = Some("x".repeat(201)),
                Err(E::Description),
            ),
        ]);
    }

    #[test]
    fn members_are_the_union() {
        let a100 = gpus("20b5");
        let t4 = gpus("1eb8");
        let gpu_label = labels(&[("gpu", "a100")]);
        let none = BTreeMap::new();
        let nodes = [
            GroupNode {
                name: "n1",
                labels: &none,
                gpus: None,
                exclude: &[],
            },
            GroupNode {
                name: "n2",
                labels: &gpu_label,
                gpus: None,
                exclude: &[],
            },
            GroupNode {
                name: "n3",
                labels: &none,
                gpus: Some(&a100),
                exclude: &[],
            },
            GroupNode {
                name: "n4",
                labels: &none,
                gpus: Some(&t4),
                exclude: &[],
            },
            GroupNode {
                name: "n5",
                labels: &none,
                gpus: Some(&NodeGpus::default()),
                exclude: &[],
            },
        ];
        let mut pool = GpuPool::new(
            "a100",
            GpuPoolSpec {
                mode: GpuMode::Passthrough,
                select: Some(GpuSelector {
                    vendor_id: "10de".into(),
                    device_ids: vec!["20b5".into()],
                    // 그룹 계산은 풀의 node_group을 보지 않는다.
                    node_group: Some("gpu".into()),
                    ..Default::default()
                }),
                devices: vec![],
                vgpu_types: vec![],
                mig_layout: vec![],
                allowed_folders: vec![],
                description: None,
                enabled: true,
            },
        );
        pool.id = uuid::Uuid::from_u128(1);
        let pools = [&pool];
        let set =
            |names: &[&str]| -> BTreeSet<String> { names.iter().map(|s| s.to_string()).collect() };
        let group = |f: &dyn Fn(&mut NodeGroupSpec)| {
            let mut g = NodeGroupSpec::default();
            f(&mut g);
            members(&g, &nodes, &pools)
        };
        assert_eq!(
            group(&|g| g.nodes = vec!["n1".into(), "n9".into()]),
            set(&["n1", "n9"])
        );
        assert_eq!(
            group(&|g| g.selector = Some("gpu=a100".into())),
            set(&["n2"])
        );
        assert_eq!(
            group(&|g| g.auto_gpu = Some(GpuAuto::default())),
            set(&["n3", "n4"])
        );
        assert_eq!(
            group(&|g| {
                g.auto_gpu = Some(GpuAuto {
                    pool: Some("a100".into()),
                })
            }),
            set(&["n3"])
        );
        assert_eq!(
            group(&|g| {
                g.auto_gpu = Some(GpuAuto {
                    pool: Some("nope".into()),
                })
            }),
            set(&[])
        );
        assert_eq!(
            group(&|g| {
                g.nodes = vec!["n1".into()];
                g.selector = Some("gpu=a100".into());
                g.auto_gpu = Some(GpuAuto {
                    pool: Some("a100".into()),
                });
            }),
            set(&["n1", "n2", "n3"])
        );
        // 제외한 장치만 있는 노드는 GPU 노드가 아니다.
        let excluded = ["0000:41:00.0".to_string()];
        let only = [GroupNode {
            name: "n3",
            labels: &none,
            gpus: Some(&a100),
            exclude: &excluded,
        }];
        let auto = NodeGroupSpec {
            auto_gpu: Some(GpuAuto::default()),
            ..Default::default()
        };
        assert!(members(&auto, &only, &pools).is_empty());
    }

    #[test]
    fn reserve_soft_hard_labels() {
        let none = BTreeMap::new();
        let ml = labels(&[("team", "ml")]);
        let group = |for_, mode| NodeGroupSpec {
            nodes: vec!["n1".into()],
            reserve: Some(Reserve {
                for_,
                mode,
                weight: 80,
            }),
            ..Default::default()
        };
        let plain = NodeGroupSpec {
            nodes: vec!["n1".into()],
            ..Default::default()
        };
        assert_eq!(
            reserve_effect(&plain, false, &none, false),
            ReserveEffect::None
        );
        let soft = group(ReserveFor::Gpu, Strictness::Soft);
        assert_eq!(
            reserve_effect(&soft, false, &none, false),
            ReserveEffect::Penalty(80)
        );
        assert_eq!(
            reserve_effect(&soft, true, &none, false),
            ReserveEffect::None
        );
        let hard = group(ReserveFor::Gpu, Strictness::Hard);
        assert_eq!(
            reserve_effect(&hard, false, &none, false),
            ReserveEffect::Forbidden
        );
        assert_eq!(
            reserve_effect(&hard, true, &none, false),
            ReserveEffect::None
        );
        let lab = group(ReserveFor::Labels("team=ml".into()), Strictness::Hard);
        assert_eq!(
            reserve_effect(&lab, true, &none, false),
            ReserveEffect::Forbidden
        );
        assert_eq!(reserve_effect(&lab, false, &ml, false), ReserveEffect::None);
        let lab_soft = group(ReserveFor::Labels("team=ml".into()), Strictness::Soft);
        assert_eq!(
            reserve_effect(&lab_soft, true, &none, false),
            ReserveEffect::Penalty(80)
        );
    }

    /// 계획 101: `for: folder`는 그룹 폴더 하위 트리의 VM만 반기고, 그룹에 폴더가 없으면 검사가 거절한다.
    #[test]
    fn reserve_for_folder() {
        let none = BTreeMap::new();
        let mut g = NodeGroupSpec {
            nodes: vec!["n1".into()],
            reserve: Some(Reserve {
                for_: ReserveFor::Folder,
                mode: Strictness::Hard,
                weight: 80,
            }),
            ..Default::default()
        };
        assert_eq!(g.validate(), Err(GpuError::ReserveNeedsFolder));
        g.folder = Some(uuid::Uuid::from_u128(7));
        assert_eq!(g.validate(), Ok(()));
        assert_eq!(reserve_effect(&g, false, &none, true), ReserveEffect::None);
        assert_eq!(
            reserve_effect(&g, true, &none, false),
            ReserveEffect::Forbidden
        );
        g.ha_reserve = Some(crate::settings::HaReserve::Nodes(9));
        assert_eq!(g.validate(), Err(GpuError::HaReserve));
        // 직렬화: "folder"
        let json = serde_json::to_value(&g.reserve).unwrap();
        assert_eq!(json["for"], "folder");
    }

    #[test]
    fn dedicated_overlaps_skip_related_folders() {
        let (f1, f2, f3) = (
            uuid::Uuid::from_u128(1),
            uuid::Uuid::from_u128(2),
            uuid::Uuid::from_u128(3),
        );
        let set = |n: &[&str]| -> BTreeSet<String> { n.iter().map(|s| s.to_string()).collect() };
        let (a, b, c) = (set(&["n1", "n2"]), set(&["n2"]), set(&["n1"]));
        // f3은 f1의 자식
        let related =
            |x: uuid::Uuid, y: uuid::Uuid| x == y || (x, y) == (f1, f3) || (x, y) == (f3, f1);
        let out = dedicated_overlaps(&[("a", f1, &a), ("b", f2, &b), ("c", f3, &c)], related);
        assert_eq!(
            out.get("a").unwrap().iter().copied().collect::<Vec<_>>(),
            ["b"]
        );
        assert_eq!(
            out.get("b").unwrap().iter().copied().collect::<Vec<_>>(),
            ["a"]
        );
        assert!(!out.contains_key("c"));
    }
}
