//! 계획 86-2 동치 성질 시험: 오버커밋 설정이 없는 클러스터의 결정은 계획 86 전과 같아야 한다(설계 §4.4·§6).
//!
//! 고정 씨앗으로 무작위 `Inventory`를 만들고(노드 2~5대 — 온라인·유지보수·위트니스·HA·hugepages 풀·전용 CPU 섞음, VM 0~12개 —
//! 켜짐·꺼짐·고정·전용·hugepages·핫플러그로 늘린 메모리·마이그레이션 중·HA·anti-affinity 규칙 섞음), 셈과 결정(남은 메모리,
//! 할당 메모리, 후보와 그 점수 — 표 있음·없음, 스케줄러, 마이그레이션 대상 조건, HA 고르기, 비우기 대상, 균형 조정 계획,
//! HA 예약 판정, 리뷰 뒤 더함: 죽은 노드의 HA 복구 고르기 `recovery_pick`, 노드 하나가 죽을 때의 `failure_outcome`(옮김·못
//! 옮김·HA 아님·받은 노드의 뒤 상태 — 계획 86 전에 있던 칸만), HA VM마다 HA 용량 예약 `ha_capacity`, 꺼진 채 두는 HA VM)을
//! 줄로 적어 FNV-1a로 묶는다. [`GOLDEN`]은 계획 86 전의 코드(86-1 `f80aa0e0`의 바로 앞 `ddb43b3c`)에 이 시험 파일을 넣어
//! (바뀐 함수 모양만 맞춤 — `ha::pick`의 `admission` 인자 없음) 돌려 얻은 값이다 — 같은 무작위 입력에 옛 코드와 새 코드가
//! 바이트 단위로 같은 답을 낸다.

use std::collections::BTreeMap;

use orbivisor_types::node::{Fencing, Node, NodeHa, NodeSpec, NodeStatus};
use orbivisor_types::numa::{self, HostResources, PageSize};
use orbivisor_types::placement::{PlacementRule, PlacementRuleSpec, RuleKind, VmLoad};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{HaReserve, PlacementSettings, SettingsSpec};
use orbivisor_types::vm::{
    Arch, CpuSpec, HaState, MachineType, MigrationStatus, PowerState, RunningHardware, Vm, VmHa,
    VmPhase, VmSpec,
};
use uuid::Uuid;

use crate::balance::{self, Model};
use crate::ha_health::Health;
use crate::placement::{self, Assign};
use crate::scheduler::{self, Inventory};
use crate::score::{Loads, NodeLoad, Scorer};

/// 계획 86 전 코드의 요약값(위 설명). 계획 112가 부하 요약이 있을 때의 배치 점수를 바꿔(요약 뒤에 놓인 VM과 놓을 VM의 메모리를
/// 셈, `score::node_use`) 그 줄(`schedule-loaded`, 26,298줄 가운데 360줄 — 50줄은 후보 순서까지)만 달라진 값으로 바꿨다.
/// 옛 값은 `0x9e64_30d5_f40c_3e5e`이고, 나머지 줄은 그 판과 바이트 단위로 같다(`OVERCOMMIT_EQ_DUMP`로 견줌).
/// 계획 187은 후보에 `usb` 칸을 더했다: 적은 줄에서 ` usb: false,`를 빼면 앞 값 `0x33e2_0bbb_be97_ed59`와 같다.
const GOLDEN: u64 = 0x612e_6aa1_838e_3636;
/// 만드는 무작위 Inventory 수
const RUNS: u64 = 200;

/// xorshift64* (씨앗 고정 — 같은 입력). 계획 94 GPU 동치 시험([`crate::gpu_equivalence`])도 쓴다.
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// 백분율 `p`의 확률로 참
    pub(crate) fn chance(&mut self, p: u64) -> bool {
        self.below(100) < p
    }

    pub(crate) fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

fn gen_node(rng: &mut Rng, i: u128) -> Node {
    let cpus = rng.pick(&[2u32, 4, 8, 16, 32]);
    let memory_mib = rng.pick(&[4096u64, 8192, 16384, 32768]);
    let mut n = Resource::new(
        format!("n{i}"),
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: Some(HostResources {
                reserved_memory_mib: Some(0),
                ..Default::default()
            }),
            address: "a".into(),
            maintenance: rng.chance(10),
            witness: rng.chance(5),
            roles: None,
            gpu: None,
        },
    );
    n.id = Uuid::from_u128(0x1000 + i);
    n.status = NodeStatus {
        online: rng.chance(90),
        cpus,
        memory_mib,
        arch: Some(Arch::Aarch64),
        ha: rng.chance(70).then_some(NodeHa {
            fencing: Fencing::Process,
            recover_after_secs: 7,
            fence_after_secs: Some(10),
        }),
        ..Default::default()
    };
    if rng.chance(40) {
        let pages = rng.pick(&[0u64, 256, 512, 1024]);
        n.status.topology = Some(
            serde_json::from_value(serde_json::json!({
                "sockets": 1, "threads_per_core": 1, "cpus": format!("0-{}", cpus - 1),
                "pinning": true, "cpuset": true, "probed_at": 1,
                "nodes": [{"id": 0, "cpus": format!("0-{}", cpus - 1), "memory_mib": memory_mib,
                           "hugepages": [{"size_kib": 2048, "total": pages}]}],
            }))
            .unwrap(),
        );
        if cpus >= 4 && rng.chance(50) {
            n.spec.host_resources = Some(HostResources {
                reserved_memory_mib: Some(0),
                reserved_cpus: "0".parse().unwrap(),
                dedicated_cpus: "1-2".parse().unwrap(),
                hugepages: Vec::new(),
            });
        }
    }
    n
}

fn gen_vm(rng: &mut Rng, i: u128, nodes: &[Node]) -> Vm {
    let running = rng.chance(70);
    let node = (running && rng.chance(90) || !running && rng.chance(30))
        .then(|| nodes[rng.below(nodes.len() as u64) as usize].id);
    let mut spec = VmSpec {
        encryption: None,
        guest_os: None,
        scsi_controller: false,
        hugepages: None,
        numa: None,
        cpu: CpuSpec {
            emulator: None,
            policy: Default::default(),
            thread_policy: None,
            flags: Vec::new(),
            sockets: 1,
            cores: rng.pick(&[1u16, 2, 4, 8]),
            model: Default::default(),
            max_vcpus: None,
        },
        memory_mib: rng.pick(&[512u32, 1024, 2048, 4096, 8192]),
        firmware: Default::default(),
        machine: MachineType::Virt,
        disks: vec![],
        nics: vec![],
        power: if running {
            PowerState::Running
        } else {
            PowerState::Stopped
        },
        restart: Default::default(),
        node,
        snapshot_schedule: None,
        ha: rng.chance(30).then(VmHa::default),
        placement: None,
        max_memory_mib: None,
        replication: Vec::new(),
        cdroms: vec![],
        cloud_init: None,
        template: false,
        tpm: false,
        secure_boot: false,
        guest_agent: None,
        folder: None,
        gpu_guest_metrics: false,
        usb: vec![],
        shares: vec![],
        memory_guarantee_mib: None,
        gpu_policy: None,
        gpus: vec![],
        hardened: false,
        confidential: None,
        container: None,
        ft: None,
        appliance: None,
    };
    if rng.chance(10) {
        spec.cpu.policy = numa::CpuPolicy::Dedicated;
        spec.cpu.cores = 1;
    }
    if rng.chance(10) {
        spec.hugepages = Some(PageSize::Size2M);
        spec.memory_mib = 512;
    }
    // 꺼진 채 두는 HA VM(`state: stopped`) — 씨앗을 더 쓰지 않게 순번으로
    if i % 4 == 3
        && let Some(ha) = spec.ha.as_mut()
    {
        ha.state = HaState::Stopped;
    }
    let mut vm: Vm = Resource::new(format!("v{i}"), spec);
    vm.id = Uuid::from_u128(0x2000 + i);
    if running && let Some(node) = node {
        vm.status.node = Some(node);
        if rng.chance(60) {
            let mut hw = RunningHardware::legacy(&vm.spec);
            if rng.chance(30) {
                hw.memory_mib += 1024;
            }
            vm.status.hardware = Some(hw);
            vm.status.phase = VmPhase::Running;
        }
        if rng.chance(10) {
            let to = nodes[rng.below(nodes.len() as u64) as usize].id;
            vm.status.migration = Some(MigrationStatus {
                node: to,
                task: Uuid::from_u128(0x3000 + i),
                disks: Vec::new(),
            });
        }
    }
    vm
}

pub(crate) fn gen_inventory(rng: &mut Rng) -> Inventory {
    let nodes: Vec<Node> = (0..2 + rng.below(4))
        .map(|i| gen_node(rng, i.into()))
        .collect();
    let vms: Vec<Vm> = (0..rng.below(13))
        .map(|i| gen_vm(rng, i.into(), &nodes))
        .collect();
    let mut rules = Vec::new();
    if vms.len() >= 2 && rng.chance(40) {
        let a = &vms[rng.below(vms.len() as u64) as usize].name;
        let b = &vms[rng.below(vms.len() as u64) as usize].name;
        let mut r: PlacementRule = Resource::new(
            "apart",
            PlacementRuleSpec {
                kind: RuleKind::AntiAffinity,
                vms: vec![a.clone(), b.clone()],
                vm_tag: None,
                nodes: vec![],
                node_tag: None,
                weight: None,
                enabled: true,
                ha_may_violate: false,
                node_group: None,
            },
        );
        r.id = Uuid::from_u128(0x4000);
        rules.push(r);
    }
    Inventory {
        nodes,
        vms,
        rules,
        ..Inventory::default()
    }
}

fn gen_loads(rng: &mut Rng, inv: &Inventory) -> Loads {
    let mut nodes = BTreeMap::new();
    for n in &inv.nodes {
        if rng.chance(20) {
            continue;
        }
        let cpu = rng.below(1000) as f64 / 1000.0;
        let vms = inv
            .vms
            .iter()
            .filter(|v| v.spec.node == Some(n.id) && v.spec.power == PowerState::Running)
            .map(|v| {
                (
                    v.id,
                    VmLoad {
                        id: v.id,
                        cpu: Some(rng.below(1000) as u16),
                        mem: Some(rng.below(4096)),
                    },
                )
            })
            .collect();
        nodes.insert(
            n.id,
            NodeLoad {
                cpu1: Some(cpu),
                cpu5: Some(cpu),
                mem_used_mib: rng.chance(80).then(|| rng.below(n.status.memory_mib)),
                vms,
            },
        );
    }
    Loads::new(nodes)
}

/// 무작위 Inventory 하나의 셈과 결정을 줄로 적는다.
fn decisions(rng: &mut Rng, out: &mut Vec<String>) {
    let inv = gen_inventory(rng);
    let none = Assign::default();
    let indexed = Assign::indexed(&inv);
    let ids: Vec<Uuid> = inv.vms.iter().map(|v| v.id).chain([Uuid::nil()]).collect();
    for n in &inv.nodes {
        for id in &ids {
            out.push(format!(
                "free {} {id} {}",
                n.name,
                inv.free_memory_mib(n, *id)
            ));
        }
        out.push(format!(
            "allocated {} {} {}",
            n.name,
            placement::allocated_mib(n, &inv, &none, &[]),
            placement::allocated_mib(n, &inv, &indexed, &[])
        ));
        out.push(format!(
            "small {} {}",
            n.name,
            scheduler::small_memory_mib(n)
        ));
    }
    let scorer = Scorer::default();
    for vm in &inv.vms {
        out.push(format!(
            "small-vm {} {}",
            vm.name,
            scheduler::vm_small_mib(vm)
        ));
        out.push(format!(
            "candidates {} {:?}",
            vm.name,
            placement::candidates(vm, &inv, &none)
        ));
        out.push(format!(
            "candidates-indexed {} {:?}",
            vm.name,
            placement::candidates(vm, &inv, &indexed)
        ));
        let mut on = vm.clone();
        on.spec.power = PowerState::Running;
        on.spec.node = None;
        out.push(format!(
            "schedule {} {:?}",
            vm.name,
            scheduler::schedule_with(&on, &inv, &scorer)
        ));
        for n in &inv.nodes {
            out.push(format!(
                "fits {} {} {:?} {:?}",
                vm.name,
                n.name,
                scheduler::vm_fits(vm, &inv, n, &none),
                scheduler::node_fits(&vm.spec, &inv, n)
            ));
        }
        out.push(format!(
            "ha-pick {} {:?}",
            vm.name,
            crate::ha::pick(
                vm,
                &inv,
                &indexed,
                |_| true,
                &scorer,
                true,
                scheduler::Admission::Normal
            )
        ));
        if vm.spec.power == PowerState::Running
            && let Some(from) = vm.spec.node
        {
            for n in &inv.nodes {
                out.push(format!(
                    "migrate {} {} {:?}",
                    vm.name,
                    n.name,
                    scheduler::migration_fits(vm, &inv, n, &[])
                ));
            }
            let bundle = crate::tasks::drain::bundle(vm, from, &inv);
            let moves = vec![Vec::new(); bundle.len()];
            out.push(format!(
                "drain {} {:?}",
                vm.name,
                crate::tasks::drain::pick_target(&bundle, &inv, &moves, &scorer)
            ));
        }
    }
    for reserve in [HaReserve::Nodes(1), HaReserve::Percent(30)] {
        out.push(format!(
            "reserve {:?}",
            scheduler::reserve_check(&inv, reserve)
        ));
        let settings = SettingsSpec {
            ha_reserve: Some(reserve),
            ..SettingsSpec::default()
        };
        for vm in inv.vms.iter().filter(|v| v.spec.ha.is_some()) {
            // 계획 101의 `group`(그룹 N+1 — 여기서는 늘 None)은 옛 줄 모양에 없으므로 뺀다.
            out.push(
                format!(
                    "ha-capacity {reserve:?} {} {:?}",
                    vm.name,
                    scheduler::ha_capacity(&inv, &settings, vm)
                )
                .replace(", group: None", ""),
            );
        }
    }
    // 노드 하나가 죽을 때: 복구 고르기(VM마다)와 HA 복구 전체(미리 고르기·N+1·시뮬레이션이 쓰는 것)
    for n in &inv.nodes {
        let others = |m: &Node| m.id != n.id;
        for vm in inv
            .vms
            .iter()
            .filter(|v| v.spec.node == Some(n.id) && v.spec.ha_active())
        {
            out.push(format!(
                "recovery-pick {} {} {:?}",
                n.name,
                vm.name,
                crate::ha::recovery_pick(vm, &inv, &indexed, others, &scorer, n)
            ));
        }
        let o = crate::simulate::failure_outcome(&inv, &[n.id], |_| true, &scorer);
        out.push(format!(
            "failure {} moves {:?} stranded {:?} not-ha {:?}",
            n.name,
            o.moves
                .iter()
                .map(|m| (
                    m.vm,
                    m.from,
                    m.to,
                    &m.broken_rules,
                    m.replica_at,
                    m.stays_stopped
                ))
                .collect::<Vec<_>>(),
            o.stranded
                .iter()
                .map(|s| (s.vm, s.from, &s.reason, s.stays_stopped))
                .collect::<Vec<_>>(),
            o.not_ha
        ));
        for a in &o.nodes_after {
            out.push(format!(
                "after {} {} {} {} {} {} {:?} {} {} {} {}",
                n.name,
                a.name,
                a.received,
                a.vcpus_alloc,
                a.mem_alloc_mib,
                a.mem_usable_mib,
                a.mem_used_est_mib,
                a.dedicated_used,
                a.hugepages_used_mib,
                a.overcommitted,
                a.oom_risk
            ));
        }
    }
    let loads = gen_loads(rng, &inv);
    let reports = BTreeMap::new();
    let health = Health::new(vec![], &reports);
    let live = inv.nodes.iter().map(|n| (n.id, true)).collect();
    let model = Model::new(
        &inv,
        &loads,
        &health,
        &[],
        &BTreeMap::new(),
        1_000_000,
        &live,
    );
    let settings = PlacementSettings {
        threshold: 5,
        ..Default::default()
    };
    out.push(format!(
        "plan {:?}",
        balance::plan(&model, &settings, 5, false)
    ));
    let scorer = Scorer {
        loads: &loads,
        policy: settings.policy,
    };
    for vm in &inv.vms {
        let mut on = vm.clone();
        on.spec.power = PowerState::Running;
        on.spec.node = None;
        out.push(format!(
            "schedule-loaded {} {:?} {:?}",
            vm.name,
            scheduler::schedule_with(&on, &inv, &scorer),
            placement::candidates_with(vm, &inv, &indexed, &scorer)
        ));
    }
}

fn fnv(lines: &[String]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for line in lines {
        for b in line.bytes().chain(*b"\n") {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// 설정 없는 클러스터의 셈·결정이 계획 86 전과 바이트 단위로 같다.
#[test]
fn decisions_without_an_overcommit_setting_match_the_code_before_plan_86() {
    let mut rng = Rng(0x86_86_86_86_86);
    let mut lines = Vec::new();
    for _ in 0..RUNS {
        decisions(&mut rng, &mut lines);
    }
    let digest = fnv(&lines);
    // 어긋나면 `OVERCOMMIT_EQ_DUMP=파일`로 줄을 적어 옛 판의 줄과 견준다.
    if let Ok(path) = std::env::var("OVERCOMMIT_EQ_DUMP") {
        std::fs::write(path, lines.join("\n")).unwrap();
    }
    assert!(lines.len() > 10_000, "{}", lines.len());
    assert_eq!(
        digest,
        GOLDEN,
        "digest {digest:#x} over {} lines",
        lines.len()
    );
}
