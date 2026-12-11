//! 계획 94-3 동치 성질 시험: GPU를 청하지 않는 VM의 배치 결과는 계획 94 전과 같아야 한다(노드 그룹 아끼기가 없을 때).
//!
//! 계획 86 동치 시험의 무작위 `Inventory`([`gen_inventory`] — 노드 2~5대, VM 0~12개, 규칙)에 GPU 세계를 얹는다: 노드 몇에
//! A100과 기능 `gpu`, 풀 하나, 아끼기 없는 노드 그룹(손·레이블), 도는 GPU VM(할당 있음·아직 없음·꺼짐). 같은 것에서 GPU와
//! 그룹을 모두 뺀 사본(계획 94 전 세계 — 노드 `gpus`·기능 `gpu`, 풀, 그룹, VM의 청구·할당)과 견줘, GPU 청구가 없는 VM마다
//! 새로 켤 노드(`schedule_with`)·후보와 점수·노드마다 노드 조건(켜기·옮기기·`node_fits`)·hard/soft 규칙·HA 우선순위가 같은지
//! 본다. 계획 94 전 코드와 바이트까지 같은지는 계획 86 시험([`crate::overcommit_equivalence`])의 GOLDEN이 GPU 없는 입력으로
//! 지킨다. GPU VM은 GPU 노드에만 놓이는지도 본다.

use orbivisor_types::gpu::{
    GpuAssignment, GpuDevice, GpuIsolation, GpuMode, GpuPool, GpuPoolSpec, GpuRequest, GpuSelector,
    NodeGpus, NodeGroup, NodeGroupSpec, NodeGroupStatus,
};
use orbivisor_types::node::GPU;
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::{PowerState, Vm};
use uuid::Uuid;

use crate::overcommit_equivalence::{Rng, gen_inventory};
use crate::placement::{self, Assign};
use crate::scheduler::{self, Inventory};
use crate::score::Scorer;

/// 만드는 무작위 Inventory 수
const RUNS: u64 = 1000;

/// GPU 세계를 얹는다(위 설명).
fn add_gpus(rng: &mut Rng, inv: &mut Inventory) {
    let mut gpu_nodes = Vec::new();
    for n in &mut inv.nodes {
        if rng.chance(50) {
            n.status.features.push(GPU.into());
            n.status.gpus = Some(NodeGpus {
                devices: (0..1 + rng.below(3))
                    .map(|i| GpuDevice {
                        address: format!("0000:4{i}:00.0"),
                        vendor_id: "10de".into(),
                        device_id: "20b5".into(),
                        iommu_group: Some(i as u32),
                        isolation: GpuIsolation::Isolated,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            });
            gpu_nodes.push(n.id);
        }
        if rng.chance(30) {
            n.labels.insert("rack".into(), "r1".into());
        }
    }
    let mut pool: GpuPool = Resource::new(
        "a100",
        GpuPoolSpec {
            mode: GpuMode::Passthrough,
            select: Some(GpuSelector {
                vendor_id: "10de".into(),
                device_ids: vec!["20b5".into()],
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
    pool.id = Uuid::from_u128(0x6000);
    inv.gpu_pools.push(pool);
    for (i, name) in ["gpu", "rack"].into_iter().enumerate() {
        let members: Vec<String> = inv
            .nodes
            .iter()
            .filter(|_| rng.chance(50))
            .map(|n| n.name.clone())
            .collect();
        let mut g: NodeGroup = Resource::new(
            name,
            NodeGroupSpec {
                nodes: members.clone(),
                ..Default::default()
            },
        );
        g.id = Uuid::from_u128(0x7000 + i as u128);
        g.status = NodeGroupStatus {
            overlaps: vec![],
            members,
        };
        inv.node_groups.push(g);
    }
    for i in 0..rng.below(4) {
        let Some(&node) = gpu_nodes.get(rng.below(gpu_nodes.len().max(1) as u64) as usize) else {
            break;
        };
        let mut spec = inv
            .vms
            .first()
            .map(|v| v.spec.clone())
            .unwrap_or_else(sample_spec);
        spec.gpus = vec![GpuRequest::new("a100")];
        spec.ha = None;
        spec.node = Some(node);
        spec.power = if rng.chance(80) {
            PowerState::Running
        } else {
            PowerState::Stopped
        };
        spec.memory_mib = rng.pick(&[512u32, 1024, 2048]);
        let mut vm: Vm = Resource::new(format!("g{i}"), spec);
        vm.id = Uuid::from_u128(0x5000 + u128::from(i));
        if vm.spec.power == PowerState::Running && rng.chance(60) {
            vm.status.node = Some(node);
            vm.status.gpus = vec![GpuAssignment {
                pool: "a100".into(),
                profile: None,
                node,
                address: "0000:40:00.0".into(),
                vgpu: None,
                mig: None,
            }];
        }
        inv.vms.push(vm);
    }
}

/// VM이 없는 Inventory의 GPU VM 바탕 스펙
fn sample_spec() -> orbivisor_types::vm::VmSpec {
    serde_json::from_value(serde_json::json!({
        "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt"
    }))
    .unwrap()
}

/// GPU와 그룹을 모두 뺀 사본(계획 94 전 세계)
fn strip(inv: &Inventory) -> Inventory {
    let mut out = inv.clone();
    out.gpu_pools.clear();
    out.node_groups.clear();
    for n in &mut out.nodes {
        n.status.gpus = None;
        n.status.features.retain(|f| f != GPU);
    }
    for v in &mut out.vms {
        v.spec.gpus.clear();
        v.status.gpus.clear();
    }
    out
}

/// GPU 청구가 없는 VM `vm`의 배치 결정(줄)
fn decisions(vm: &Vm, inv: &Inventory, scorer: &Scorer) -> Vec<String> {
    let none = Assign::default();
    let mut out = Vec::new();
    let mut on = vm.clone();
    on.spec.power = PowerState::Running;
    on.spec.node = None;
    out.push(format!(
        "schedule {:?}",
        scheduler::schedule_with(&on, inv, scorer)
    ));
    out.push(format!(
        "candidates {:?}",
        placement::candidates_with(vm, inv, &none, scorer)
    ));
    for n in &inv.nodes {
        out.push(format!(
            "fits {} {:?} {:?} {:?} {:?}",
            n.name,
            scheduler::vm_fits(vm, inv, n, &none),
            scheduler::migration_fits(vm, inv, n, &[]),
            scheduler::node_fits(&vm.spec, inv, n),
            scheduler::replica_fits(vm, inv, n),
        ));
        out.push(format!(
            "rules {} {:?} {:?} {:?}",
            n.name,
            placement::hard_violations(vm, n, inv, &none),
            placement::soft_violations(vm, n, inv, &none),
            placement::priority(vm, n, inv),
        ));
    }
    out
}

#[test]
fn placements_of_vms_without_gpus_match_the_world_without_gpus() {
    let mut rng = Rng(0x94_94_94_94_94);
    let scorer = Scorer::default();
    let mut placements = 0;
    let mut gpu_placed = 0;
    for run in 0..RUNS {
        let mut inv = gen_inventory(&mut rng);
        add_gpus(&mut rng, &mut inv);
        let before = strip(&inv);
        for vm in inv.vms.iter().filter(|v| v.spec.gpus.is_empty()) {
            let plain = before.vms.iter().find(|v| v.id == vm.id).unwrap();
            assert_eq!(
                decisions(vm, &inv, &scorer),
                decisions(plain, &before, &scorer),
                "run {run}, VM {}",
                vm.name
            );
            placements += 1;
        }
        // GPU VM은 GPU 노드(기능 `gpu`)에만 놓인다.
        for vm in inv.vms.iter().filter(|v| !v.spec.gpus.is_empty()) {
            let mut on = vm.clone();
            on.spec.node = None;
            if let Ok(node) = scheduler::schedule_with(&on, &inv, &scorer) {
                let n = inv.nodes.iter().find(|n| n.id == node).unwrap();
                assert!(
                    n.status.gpus.is_some() && n.status.features.iter().any(|f| f == GPU),
                    "run {run}: GPU VM {} on {}",
                    vm.name,
                    n.name
                );
                gpu_placed += 1;
            }
        }
    }
    assert!(placements >= 1000, "{placements}");
    assert!(gpu_placed > 0);
}
