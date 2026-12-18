//! GPU 자리 셈(설계 §7.1) — 순수 함수 [`gpu_fits`]. 리더 배치기와 VM을 켜는 노드가 **같은 함수**를 쓴다.
//!
//! - passthrough: 풀 장치 중 안 쓰는 것이고 IOMMU 그룹이 격리돼(`isolated`) 있어야 한다.
//! - vgpu(시분할): GPU 하나에 형식 하나(첫 vGPU가 정함), 자리는 그 형식의 `max_instances`. 같은 형식이 있는 GPU를 먼저
//!   채우고(pack) 빈 GPU는 큰 형식이 들어갈 자리로 아낀다.
//! - mig: 그 프로필(또는 그 프로필 위 MIG-backed 형식)의 안 쓰는 MIG 인스턴스.
//! - NUMA: `prefer_numa`와 같은 NUMA 노드의 장치를 먼저(soft, 동점 깨기).
//! - 수동 고정 `device`: 그 장치만(hard), 안 되면 같은 풀의 다른 장치(soft).
//!
//! 같은 입력이면 같은 장치를 고른다(장치 주소 순으로 보고 정렬 키가 모두 정해져 있음).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use uuid::Uuid;

use super::Strictness;
use super::node::{GpuDevice, GpuIsolation, NodeGpus};
use super::pool::{GpuMode, GpuPool, owner_on};
use super::request::{GpuAssignment, GpuRequest, MigSlot, VgpuSlot};

/// 자리를 셀 노드
#[derive(Debug, Clone, Copy)]
pub struct GpuHost<'a> {
    /// 노드 이름(풀 셀렉터 `nodes`·장치 목록이 본다)
    pub name: &'a str,
    pub gpus: &'a NodeGpus,
    /// 이 노드가 든 노드 그룹(풀 셀렉터 `node_group`이 본다)
    pub groups: &'a BTreeSet<String>,
    /// 노드 설정의 제외 장치(`NodeGpuConfig.exclude`)
    pub exclude: &'a [String],
}

/// 고른 장치 하나(청구 `count`만큼 줄이 생긴다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    /// 청구 순번(`want`의 몇째)
    pub request: usize,
    pub pool: String,
    pub profile: Option<String>,
    /// 물리 GPU(passthrough VF는 VF) 주소
    pub address: String,
    /// vGPU 형식 id(vgpu·MIG-backed vGPU)
    pub vgpu_type: Option<String>,
    /// MIG 인스턴스
    pub mig: Option<MigSlot>,
    pub numa_node: Option<u32>,
}

impl Pick {
    /// 켠 노드가 쓸 할당(mdev UUID·VF는 만든 뒤 노드가 채운다)
    pub fn assignment(&self, node: Uuid) -> GpuAssignment {
        GpuAssignment {
            pool: self.pool.clone(),
            profile: self.profile.clone(),
            node,
            address: self.address.clone(),
            vgpu: self.vgpu_type.as_ref().map(|t| VgpuSlot {
                type_id: t.clone(),
                ..Default::default()
            }),
            mig: self.mig,
        }
    }
}

/// 자리 모자람: 무엇이 왜 모자란지(배치 실패 글)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuShortage {
    pub node: String,
    pub pool: String,
    pub profile: Option<String>,
    /// 청한 수
    pub want: u32,
    /// 이 노드에서 이 청구에 줄 수 있었던 수(앞 청구가 가져간 뒤)
    pub free: u32,
    /// 까닭(`GPU types in use: L40S-4Q×3` 따위, `; `로 이음)
    pub why: String,
}

impl GpuShortage {
    fn what(&self) -> String {
        match &self.profile {
            Some(p) => p.clone(),
            None if self.want == 1 => "GPU".into(),
            None => "GPUs".into(),
        }
    }

    /// 노드 여럿의 모자람을 한 글로(첫 줄의 청구 기준): "no node has 1 free L40S-12Q in gpu pool l40s (svc03: …; svc04: …)"
    pub fn summary(shortages: &[GpuShortage]) -> String {
        let Some(first) = shortages.first() else {
            return "no node has GPUs".into();
        };
        let nodes: Vec<String> = shortages
            .iter()
            .map(|s| format!("{}: {}", s.node, s.why))
            .collect();
        format!(
            "no node has {} free {} in gpu pool {} ({})",
            first.want,
            first.what(),
            first.pool,
            nodes.join("; ")
        )
    }
}

impl fmt::Display for GpuShortage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} of {} {} free in gpu pool {} ({})",
            self.node,
            self.free,
            self.want,
            self.what(),
            self.pool,
            self.why
        )
    }
}

impl std::error::Error for GpuShortage {}

/// 노드 `host`에서 청구 `want`를 모두 줄 수 있으면 고른 장치를, 아니면 첫 모자람을 낸다. `running`은 이 노드에서 이미 쓰는
/// 할당이다(리더는 놓인 VM의 `status.gpus`에 아직 장치 없는 청구의 고른 결과를 더해 넘긴다). 청구는 차례대로 고르고, 앞
/// 청구가 고른 것은 뒤 청구에 쓰인 것으로 센다.
pub fn gpu_fits(
    host: &GpuHost<'_>,
    pools: &[&GpuPool],
    running: &[GpuAssignment],
    want: &[GpuRequest],
    prefer_numa: Option<u32>,
) -> Result<Vec<Pick>, GpuShortage> {
    let mut usage = Usage::default();
    for a in running {
        usage.add(&a.address, a.profile.as_deref(), a.mig.map(|m| m.gi));
    }
    let mut devices: Vec<(&GpuDevice, &GpuPool)> = host
        .gpus
        .devices
        .iter()
        .filter(|d| !host.exclude.contains(&d.address))
        .filter_map(|d| owner_on(pools, host.name, host.groups, host.gpus, d).map(|p| (d, p)))
        .collect();
    devices.sort_by(|a, b| a.0.address.cmp(&b.0.address));
    let mut picks = Vec::new();
    for (i, r) in want.iter().enumerate() {
        let short = |free: u32, why: String| GpuShortage {
            node: host.name.to_string(),
            pool: r.pool.clone(),
            profile: r.profile.clone(),
            want: u32::from(r.count),
            free,
            why,
        };
        let Some(pool) = pools.iter().find(|p| p.name == r.pool) else {
            return Err(short(0, format!("gpu pool {} not found", r.pool)));
        };
        if !pool.spec.enabled {
            return Err(short(0, format!("gpu pool {} is disabled", r.pool)));
        }
        let mine: Vec<&GpuDevice> = devices
            .iter()
            .filter(|(_, p)| p.id == pool.id)
            .map(|(d, _)| *d)
            .collect();
        if mine.is_empty() {
            return Err(short(
                0,
                format!("no device of gpu pool {} on this node", r.pool),
            ));
        }
        let pinned: Option<Vec<&GpuDevice>> = r.device.as_ref().map(|addr| {
            mine.iter()
                .copied()
                .filter(|d| &d.address == addr)
                .collect()
        });
        let slot = Slot {
            pool: &r.pool,
            mode: pool.spec.mode,
            profile: r.profile.as_deref(),
            types: &pool.spec.vgpu_types,
            prefer_numa,
        };
        for n in 0..u32::from(r.count) {
            let got = match &pinned {
                Some(only) if only.is_empty() && r.pin.is_hard() => Err(vec![format!(
                    "device {} is not in gpu pool {} on this node",
                    r.device.as_deref().unwrap_or_default(),
                    r.pool
                )]),
                Some(only) => match slot.pick(only, &usage) {
                    Err(_) if r.pin == Strictness::Soft => slot.pick(&mine, &usage),
                    got => got,
                },
                None => slot.pick(&mine, &usage),
            };
            match got {
                Ok(mut pick) => {
                    pick.request = i;
                    usage.add(
                        &pick.address,
                        pick.profile.as_deref(),
                        pick.mig.map(|m| m.gi),
                    );
                    picks.push(pick);
                }
                Err(why) => return Err(short(n, why.join("; "))),
            }
        }
    }
    Ok(picks)
}

/// 이 노드의 쓰임: 주소 → 프로필(passthrough는 빈 글)마다 수, 쓰인 MIG 인스턴스(주소, GI)
#[derive(Debug, Default)]
struct Usage {
    count: BTreeMap<String, BTreeMap<String, u32>>,
    mig: BTreeSet<(String, u32)>,
}

impl Usage {
    fn add(&mut self, address: &str, profile: Option<&str>, gi: Option<u32>) {
        match gi {
            Some(gi) => {
                self.mig.insert((address.to_string(), gi));
            }
            None => {
                *self
                    .count
                    .entry(address.to_string())
                    .or_default()
                    .entry(profile.unwrap_or_default().to_string())
                    .or_default() += 1;
            }
        }
    }

    /// 장치의 시분할 형식 쓰임(형식 → 수). 기록이 없으면 노드가 알린 지금 형식(`current_vgpu_type`)을 쓴다.
    fn types(&self, d: &GpuDevice) -> BTreeMap<String, u32> {
        let mut types: BTreeMap<String, u32> = self
            .count
            .get(&d.address)
            .map(|m| {
                m.iter()
                    .filter(|(_, n)| **n > 0)
                    .map(|(t, n)| (t.clone(), *n))
                    .collect()
            })
            .unwrap_or_default();
        if types.is_empty()
            && let Some(t) = &d.current_vgpu_type
        {
            types.insert(t.clone(), d.in_use_by.len() as u32);
        }
        types
    }

    fn passthrough_used(&self, d: &GpuDevice) -> bool {
        !d.in_use_by.is_empty()
            || self
                .count
                .get(&d.address)
                .is_some_and(|m| m.values().any(|n| *n > 0))
    }
}

/// vGPU GPU 고르는 차례: 빈 GPU인지, NUMA가 먼지, 덜 찼는지(작을수록 먼저)
type VgpuKey = (bool, bool, Reverse<u32>);

/// 청구 한 단위를 고르는 틀
struct Slot<'a> {
    pool: &'a str,
    mode: GpuMode,
    profile: Option<&'a str>,
    /// 풀이 허용한 vGPU 형식(비면 모두)
    types: &'a [String],
    prefer_numa: Option<u32>,
}

impl Slot<'_> {
    fn far(&self, d: &GpuDevice) -> bool {
        self.prefer_numa.is_some() && d.numa_node != self.prefer_numa
    }

    fn pick_on(&self, d: &GpuDevice, vgpu_type: Option<String>, mig: Option<MigSlot>) -> Pick {
        Pick {
            request: 0,
            pool: self.pool.to_string(),
            profile: self.profile.map(str::to_string),
            address: d.address.clone(),
            vgpu_type,
            mig,
            numa_node: d.numa_node,
        }
    }

    /// 후보 장치(주소 순)에서 하나를 고른다. 못 고르면 까닭들.
    fn pick(&self, devices: &[&GpuDevice], usage: &Usage) -> Result<Pick, Vec<String>> {
        match self.mode {
            GpuMode::Passthrough => self.passthrough(devices, usage),
            GpuMode::Vgpu => self.vgpu(devices, usage),
            GpuMode::Mig => self.mig(devices, usage),
        }
    }

    fn passthrough(&self, devices: &[&GpuDevice], usage: &Usage) -> Result<Pick, Vec<String>> {
        let mut in_use = 0;
        let mut why = Vec::new();
        let mut best: Option<&GpuDevice> = None;
        for d in devices {
            if usage.passthrough_used(d) {
                in_use += 1;
                continue;
            }
            match &d.isolation {
                GpuIsolation::Isolated => {
                    // 주소 순으로 보므로 NUMA가 더 가까울 때만 바꾼다.
                    if best.is_none_or(|b| self.far(b) && !self.far(d)) {
                        best = Some(d);
                    }
                }
                GpuIsolation::Shared { others } => why.push(format!(
                    "{} shares its IOMMU group with {}",
                    d.address,
                    others.join(", ")
                )),
                GpuIsolation::NoIommu => {
                    why.push(format!("{} has no IOMMU group (IOMMU off)", d.address))
                }
            }
        }
        if let Some(d) = best {
            return Ok(self.pick_on(d, None, None));
        }
        if in_use > 0 {
            why.insert(0, format!("{in_use} in use"));
        }
        Err(why)
    }

    fn vgpu(&self, devices: &[&GpuDevice], usage: &Usage) -> Result<Pick, Vec<String>> {
        let Some(profile) = self.profile else {
            return Err(vec![format!("vgpu gpu pool {} needs a profile", self.pool)]);
        };
        let mut why = Vec::new();
        let mut blocking: BTreeMap<String, u32> = BTreeMap::new();
        // (빈 GPU, NUMA 먼 것, 덜 찬 것) 차례 — 같은 형식이 있는 GPU를 먼저 채운다.
        let mut best: Option<(VgpuKey, &GpuDevice, String)> = None;
        for d in devices {
            let Some(t) = d.vgpu_type(profile).filter(|t| !t.mig_backed()) else {
                why.push(format!("{} does not offer {profile}", d.address));
                continue;
            };
            let types = usage.types(d);
            let others: Vec<(&String, &u32)> =
                types.iter().filter(|(n, _)| *n != profile).collect();
            if !others.is_empty() {
                for (n, c) in others {
                    *blocking.entry(n.clone()).or_default() += c;
                }
                continue;
            }
            let used = types
                .get(profile)
                .copied()
                .unwrap_or(0)
                .max(d.in_use_by.len() as u32);
            if used >= t.max_instances {
                why.push(format!(
                    "{profile} full on {} ({used}/{})",
                    d.address, t.max_instances
                ));
                continue;
            }
            let key = (types.is_empty() && used == 0, self.far(d), Reverse(used));
            if best.as_ref().is_none_or(|b| key < b.0) {
                best = Some((key, d, t.id.clone()));
            }
        }
        if let Some((_, d, id)) = best {
            return Ok(self.pick_on(d, Some(id), None));
        }
        if !blocking.is_empty() {
            let list: Vec<String> = blocking.iter().map(|(t, n)| format!("{t}×{n}")).collect();
            why.push(format!("GPU types in use: {}", list.join(", ")));
        }
        Err(why)
    }

    fn mig(&self, devices: &[&GpuDevice], usage: &Usage) -> Result<Pick, Vec<String>> {
        let Some(profile) = self.profile else {
            return Err(vec![format!("mig gpu pool {} needs a profile", self.pool)]);
        };
        let mut why = Vec::new();
        let (mut total, mut used) = (0, 0);
        let mut best: Option<((bool, u32), &GpuDevice, Option<String>)> = None;
        let mut gi_profile = profile.to_string();
        for d in devices {
            let Some(state) = d.mig.as_ref().filter(|m| m.enabled) else {
                why.push(format!("MIG is off on {}", d.address));
                continue;
            };
            // 프로필이 MIG 인스턴스 프로필이면 그 위의 MIG-backed 형식(풀이 허용한 것, 이름 순 첫째)을 고르고,
            // 아니면 MIG-backed 형식 이름이다.
            let (instance_profile, type_id) = if super::is_mig_profile(profile) {
                let typed = d
                    .vgpu_types
                    .iter()
                    .filter(|t| t.mig_profile.as_deref() == Some(profile))
                    .filter(|t| self.types.is_empty() || self.types.contains(&t.name))
                    .min_by(|a, b| a.name.cmp(&b.name));
                let Some(t) = typed else {
                    why.push(format!(
                        "{} offers no MIG-backed vGPU type on {profile}",
                        d.address
                    ));
                    continue;
                };
                (profile.to_string(), Some(t.id.clone()))
            } else if let Some(t) = d.vgpu_type(profile).filter(|t| t.mig_backed()) {
                (
                    t.mig_profile.clone().unwrap_or_default(),
                    Some(t.id.clone()),
                )
            } else {
                why.push(format!("{} does not offer {profile}", d.address));
                continue;
            };
            gi_profile = instance_profile.clone();
            for inst in state
                .instances
                .iter()
                .filter(|i| i.profile == instance_profile)
            {
                total += 1;
                if usage.mig.contains(&(d.address.clone(), inst.gi)) {
                    used += 1;
                    continue;
                }
                let key = (self.far(d), inst.gi);
                if best.as_ref().is_none_or(|b| key < b.0) {
                    best = Some((key, d, type_id.clone()));
                }
            }
        }
        if let Some(((_, gi), d, type_id)) = best {
            return Ok(self.pick_on(d, type_id, Some(MigSlot { gi, ci: None })));
        }
        if total > 0 {
            why.push(format!("{gi_profile} instances in use: {used} of {total}"));
        }
        Err(why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::node::{MigInstance, MigState, VgpuType};
    use crate::gpu::pool::{GpuPoolSpec, GpuSelector};

    const A: &str = "0000:41:00.0";
    const B: &str = "0000:42:00.0";
    const C: &str = "0000:81:00.0";

    fn dev(address: &str, device_id: &str) -> GpuDevice {
        GpuDevice {
            address: address.into(),
            vendor_id: "10de".into(),
            device_id: device_id.into(),
            model: "NVIDIA test".into(),
            numa_node: Some(0),
            iommu_group: Some(1),
            isolation: GpuIsolation::Isolated,
            ..Default::default()
        }
    }

    /// L40S: 시분할 4Q(12개)·12Q(4개)
    fn l40s(address: &str) -> GpuDevice {
        GpuDevice {
            vgpu_types: vec![
                VgpuType {
                    id: "nvidia-1155".into(),
                    name: "L40S-4Q".into(),
                    framebuffer_mib: 4096,
                    max_instances: 12,
                    mig_profile: None,
                    vfs: None,
                },
                VgpuType {
                    id: "nvidia-1157".into(),
                    name: "L40S-12Q".into(),
                    framebuffer_mib: 12288,
                    max_instances: 4,
                    mig_profile: None,
                    vfs: None,
                },
            ],
            ..dev(address, "26b9")
        }
    }

    /// A100: MIG 3g.40gb(gi 1)·2g.20gb(gi 5)·2g.20gb(gi 6), MIG-backed 형식 A100-2-20C
    fn a100(address: &str) -> GpuDevice {
        GpuDevice {
            mig: Some(MigState {
                enabled: true,
                reset_required: false,
                layout_pending: false,
                instances: vec![
                    MigInstance {
                        gi: 1,
                        profile: "3g.40gb".into(),
                        placement: 0,
                    },
                    MigInstance {
                        gi: 5,
                        profile: "2g.20gb".into(),
                        placement: 4,
                    },
                    MigInstance {
                        gi: 6,
                        profile: "2g.20gb".into(),
                        placement: 6,
                    },
                ],
            }),
            vgpu_types: vec![VgpuType {
                id: "nvidia-700".into(),
                name: "A100-2-20C".into(),
                framebuffer_mib: 20480,
                max_instances: 1,
                mig_profile: Some("2g.20gb".into()),
                vfs: None,
            }],
            ..dev(address, "20b5")
        }
    }

    fn pool(name: &str, mode: GpuMode, device_id: &str, n: u128) -> GpuPool {
        let mut p = GpuPool::new(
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
                    vec!["3g.40gb".into(), "2g.20gb".into(), "2g.20gb".into()]
                } else {
                    vec![]
                },
                allowed_folders: vec![],
                description: None,
                enabled: true,
            },
        );
        p.id = Uuid::from_u128(n);
        p
    }

    fn req(pool: &str, profile: Option<&str>, count: u8) -> GpuRequest {
        GpuRequest {
            profile: profile.map(str::to_string),
            count,
            ..GpuRequest::new(pool)
        }
    }

    fn pinned(pool: &str, profile: Option<&str>, device: &str, pin: Strictness) -> GpuRequest {
        GpuRequest {
            device: Some(device.into()),
            pin,
            ..req(pool, profile, 1)
        }
    }

    fn used(pool: &str, profile: Option<&str>, address: &str) -> GpuAssignment {
        GpuAssignment {
            pool: pool.into(),
            profile: profile.map(str::to_string),
            node: Uuid::from_u128(100),
            address: address.into(),
            vgpu: None,
            mig: None,
        }
    }

    fn mig_used(gi: u32) -> GpuAssignment {
        GpuAssignment {
            mig: Some(MigSlot { gi, ci: None }),
            ..used("mig", Some("2g.20gb"), A)
        }
    }

    struct Rig {
        gpus: NodeGpus,
        pools: Vec<GpuPool>,
        groups: BTreeSet<String>,
        exclude: Vec<String>,
    }

    impl Rig {
        fn new(devices: Vec<GpuDevice>) -> Rig {
            Rig {
                gpus: NodeGpus {
                    devices,
                    ..Default::default()
                },
                pools: vec![
                    pool("pt", GpuMode::Passthrough, "1eb8", 1),
                    pool("vg", GpuMode::Vgpu, "26b9", 2),
                    pool("mig", GpuMode::Mig, "20b5", 3),
                ],
                groups: BTreeSet::new(),
                exclude: vec![],
            }
        }

        fn fit(
            &self,
            running: &[GpuAssignment],
            want: &[GpuRequest],
            numa: Option<u32>,
        ) -> Result<Vec<Pick>, GpuShortage> {
            let host = GpuHost {
                name: "svc03",
                gpus: &self.gpus,
                groups: &self.groups,
                exclude: &self.exclude,
            };
            let pools: Vec<&GpuPool> = self.pools.iter().collect();
            gpu_fits(&host, &pools, running, want, numa)
        }

        /// 고른 주소만
        fn addresses(&self, running: &[GpuAssignment], want: &[GpuRequest]) -> Vec<String> {
            self.fit(running, want, None)
                .unwrap()
                .into_iter()
                .map(|p| p.address)
                .collect()
        }
    }

    fn t4(address: &str) -> GpuDevice {
        dev(address, "1eb8")
    }

    #[test]
    fn passthrough_needs_an_unused_isolated_device() {
        let mut shared = t4(B);
        shared.isolation = GpuIsolation::Shared {
            others: vec!["0000:40:01.0".into()],
        };
        let rig = Rig::new(vec![t4(A), shared]);
        let picks = rig.fit(&[], &[req("pt", None, 1)], None).unwrap();
        assert_eq!(
            picks,
            vec![Pick {
                request: 0,
                pool: "pt".into(),
                profile: None,
                address: A.into(),
                vgpu_type: None,
                mig: None,
                numa_node: Some(0),
            }]
        );
        // shared는 고르지 않는다.
        let short = rig.fit(&[], &[req("pt", None, 2)], None).unwrap_err();
        assert_eq!((short.want, short.free), (2, 1));
        // 앞 단위가 가져간 A도 쓰는 것으로 센다.
        assert_eq!(
            short.why,
            "1 in use; 0000:42:00.0 shares its IOMMU group with 0000:40:01.0"
        );
        // 쓰는 장치도 고르지 않는다.
        let short = rig
            .fit(&[used("pt", None, A)], &[req("pt", None, 1)], None)
            .unwrap_err();
        assert_eq!(short.free, 0);
        assert_eq!(
            short.why,
            "1 in use; 0000:42:00.0 shares its IOMMU group with 0000:40:01.0"
        );
        // 노드가 알린 사용(in_use_by)도 쓰는 것으로 본다.
        let mut busy = Rig::new(vec![t4(A)]);
        busy.gpus.devices[0].in_use_by = vec![Uuid::from_u128(7)];
        assert!(busy.fit(&[], &[req("pt", None, 1)], None).is_err());
        // IOMMU가 꺼진 장치
        let mut off = Rig::new(vec![t4(A)]);
        off.gpus.devices[0].isolation = GpuIsolation::NoIommu;
        assert_eq!(
            off.fit(&[], &[req("pt", None, 1)], None).unwrap_err().why,
            "0000:41:00.0 has no IOMMU group (IOMMU off)"
        );
    }

    #[test]
    fn vgpu_packs_the_same_type_and_keeps_empty_gpus() {
        let rig = Rig::new(vec![l40s(A), l40s(B)]);
        let running = [used("vg", Some("L40S-4Q"), B)];
        // 같은 형식이 있는 B를 먼저 채운다(A가 주소로는 앞이어도).
        assert_eq!(
            rig.addresses(&running, &[req("vg", Some("L40S-4Q"), 1)]),
            vec![B]
        );
        // 다른 형식은 빈 A로 간다.
        let picks = rig
            .fit(&running, &[req("vg", Some("L40S-12Q"), 1)], None)
            .unwrap();
        assert_eq!(picks[0].address, A);
        assert_eq!(picks[0].vgpu_type.as_deref(), Some("nvidia-1157"));
        // 둘 다 비었으면 주소 순(A), 개수 3은 모두 같은 GPU에 채운다.
        assert_eq!(
            rig.addresses(&[], &[req("vg", Some("L40S-4Q"), 3)]),
            vec![A, A, A]
        );
        // 노드가 알린 지금 형식(current_vgpu_type)도 GPU의 형식으로 본다.
        let mut typed = Rig::new(vec![l40s(A), l40s(B)]);
        typed.gpus.devices[0].current_vgpu_type = Some("L40S-12Q".into());
        assert_eq!(
            typed.addresses(&[], &[req("vg", Some("L40S-4Q"), 1)]),
            vec![B]
        );
        // 할당은 형식 id를 싣는다.
        let a = picks[0].assignment(Uuid::from_u128(5));
        assert_eq!(a.vgpu.unwrap().type_id, "nvidia-1157");
        assert_eq!(a.node, Uuid::from_u128(5));
    }

    #[test]
    fn vgpu_max_instances_and_types_in_use() {
        let rig = Rig::new(vec![l40s(A), l40s(B)]);
        let mut running = vec![used("vg", Some("L40S-12Q"), A); 4];
        running.push(used("vg", Some("L40S-4Q"), B));
        // A는 12Q 4/4로 가득, B는 4Q가 있어 12Q를 둘 수 없다.
        let short = rig
            .fit(&running, &[req("vg", Some("L40S-12Q"), 1)], None)
            .unwrap_err();
        assert_eq!(
            short,
            GpuShortage {
                node: "svc03".into(),
                pool: "vg".into(),
                profile: Some("L40S-12Q".into()),
                want: 1,
                free: 0,
                why: "L40S-12Q full on 0000:41:00.0 (4/4); GPU types in use: L40S-4Q×1".into(),
            }
        );
        // 4Q는 B에 11 자리가 남았다.
        assert_eq!(
            rig.fit(&running, &[req("vg", Some("L40S-4Q"), 8)], None)
                .unwrap()
                .len(),
            8
        );
        let short = rig
            .fit(
                &running,
                &[req("vg", Some("L40S-4Q"), 8), req("vg", Some("L40S-4Q"), 4)],
                None,
            )
            .unwrap_err();
        assert_eq!((short.want, short.free), (4, 3));
        // GPU가 내지 않는 형식
        let short = rig
            .fit(&[], &[req("vg", Some("L40S-48Q"), 1)], None)
            .unwrap_err();
        assert_eq!(
            short.why,
            "0000:41:00.0 does not offer L40S-48Q; 0000:42:00.0 does not offer L40S-48Q"
        );
    }

    #[test]
    fn mig_picks_an_unused_instance_of_the_profile() {
        let rig = Rig::new(vec![a100(A)]);
        let picks = rig
            .fit(&[mig_used(5)], &[req("mig", Some("2g.20gb"), 1)], None)
            .unwrap();
        assert_eq!(picks[0].mig, Some(MigSlot { gi: 6, ci: None }));
        // 맨 프로필이면 그 프로필 위의 MIG-backed 형식을 고른다(VM에 닿으려면 형식이 있어야 함).
        assert_eq!(picks[0].vgpu_type.as_deref(), Some("nvidia-700"));
        // MIG-backed 형식 이름으로도 청한다.
        let picks = rig
            .fit(&[mig_used(5)], &[req("mig", Some("A100-2-20C"), 1)], None)
            .unwrap();
        assert_eq!(picks[0].mig, Some(MigSlot { gi: 6, ci: None }));
        assert_eq!(picks[0].vgpu_type.as_deref(), Some("nvidia-700"));
        // 2g.20gb는 둘뿐이다.
        let short = rig
            .fit(&[mig_used(5)], &[req("mig", Some("2g.20gb"), 2)], None)
            .unwrap_err();
        assert_eq!((short.want, short.free), (2, 1));
        assert_eq!(short.why, "2g.20gb instances in use: 2 of 2");
        // 그 프로필 위의 형식이 없으면 인스턴스가 있어도 못 준다.
        assert_eq!(
            rig.fit(&[], &[req("mig", Some("3g.40gb"), 1)], None)
                .unwrap_err()
                .why,
            "0000:41:00.0 offers no MIG-backed vGPU type on 3g.40gb"
        );
        // 풀이 허용한 형식만 고른다.
        let mut only = Rig::new(vec![a100(A)]);
        only.pools[2].spec.vgpu_types = vec!["A100-2-10C".into()];
        assert_eq!(
            only.fit(&[], &[req("mig", Some("2g.20gb"), 1)], None)
                .unwrap_err()
                .why,
            "0000:41:00.0 offers no MIG-backed vGPU type on 2g.20gb"
        );
        // MIG가 꺼진 GPU
        let mut off = Rig::new(vec![a100(A)]);
        off.gpus.devices[0].mig = None;
        assert_eq!(
            off.fit(&[], &[req("mig", Some("3g.40gb"), 1)], None)
                .unwrap_err()
                .why,
            "MIG is off on 0000:41:00.0"
        );
    }

    #[test]
    fn numa_breaks_ties() {
        let mut far = t4(C);
        far.numa_node = Some(1);
        let rig = Rig::new(vec![t4(A), far]);
        assert_eq!(
            rig.fit(&[], &[req("pt", None, 1)], Some(1)).unwrap()[0].address,
            C
        );
        assert_eq!(
            rig.fit(&[], &[req("pt", None, 1)], Some(0)).unwrap()[0].address,
            A
        );
        assert_eq!(
            rig.fit(&[], &[req("pt", None, 1)], None).unwrap()[0].address,
            A
        );
        // vgpu: 채우기가 NUMA보다 먼저다.
        let mut far = l40s(C);
        far.numa_node = Some(1);
        let rig = Rig::new(vec![l40s(A), far]);
        let running = [used("vg", Some("L40S-4Q"), A)];
        assert_eq!(
            rig.fit(&running, &[req("vg", Some("L40S-4Q"), 1)], Some(1))
                .unwrap()[0]
                .address,
            A
        );
        assert_eq!(
            rig.fit(&[], &[req("vg", Some("L40S-4Q"), 1)], Some(1))
                .unwrap()[0]
                .address,
            C
        );
    }

    #[test]
    fn several_requests_share_the_node() {
        let rig = Rig::new(vec![t4(A), t4(B), l40s(C), a100("0000:c1:00.0")]);
        let picks = rig
            .fit(
                &[],
                &[
                    req("pt", None, 1),
                    req("vg", Some("L40S-4Q"), 2),
                    req("pt", None, 1),
                    req("mig", Some("2g.20gb"), 1),
                ],
                None,
            )
            .unwrap();
        let got: Vec<(usize, &str)> = picks
            .iter()
            .map(|p| (p.request, p.address.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![(0, A), (1, C), (1, C), (2, B), (3, "0000:c1:00.0")]
        );
        // 셋째 passthrough는 자리가 없다(앞 청구가 가져감).
        let short = rig
            .fit(&[], &[req("pt", None, 2), req("pt", None, 1)], None)
            .unwrap_err();
        assert_eq!((short.want, short.free), (1, 0));
        assert_eq!(short.why, "2 in use");
    }

    #[test]
    fn manual_device_pins_hard_or_soft() {
        let rig = Rig::new(vec![t4(A), t4(B)]);
        // 비어 있으면 그 장치(주소 순으로 뒤여도)
        assert_eq!(
            rig.addresses(&[], &[pinned("pt", None, B, Strictness::Hard)]),
            vec![B]
        );
        let running = [used("pt", None, B)];
        let short = rig
            .fit(&running, &[pinned("pt", None, B, Strictness::Hard)], None)
            .unwrap_err();
        assert_eq!(short.why, "1 in use");
        assert_eq!(short.free, 0);
        assert_eq!(
            rig.addresses(&running, &[pinned("pt", None, B, Strictness::Soft)]),
            vec![A]
        );
        // 풀에 없는 장치
        let short = rig
            .fit(&[], &[pinned("pt", None, C, Strictness::Hard)], None)
            .unwrap_err();
        assert_eq!(
            short.why,
            "device 0000:81:00.0 is not in gpu pool pt on this node"
        );
    }

    #[test]
    fn pools_disabled_missing_excluded() {
        let mut rig = Rig::new(vec![t4(A), t4(B)]);
        assert_eq!(
            rig.fit(&[], &[req("nope", None, 1)], None).unwrap_err().why,
            "gpu pool nope not found"
        );
        rig.exclude = vec![A.into()];
        assert_eq!(rig.addresses(&[], &[req("pt", None, 1)]), vec![B]);
        rig.pools[0].spec.enabled = false;
        assert_eq!(
            rig.fit(&[], &[req("pt", None, 1)], None).unwrap_err().why,
            "gpu pool pt is disabled"
        );
        // 이 노드에 풀 장치가 없음
        let rig = Rig::new(vec![l40s(A)]);
        assert_eq!(
            rig.fit(&[], &[req("pt", None, 1)], None).unwrap_err().why,
            "no device of gpu pool pt on this node"
        );
        // 청구가 없으면 빈 결과
        assert_eq!(rig.fit(&[], &[], None), Ok(vec![]));
    }

    #[test]
    fn shortage_text() {
        let s = GpuShortage {
            node: "svc03".into(),
            pool: "l40s".into(),
            profile: Some("L40S-12Q".into()),
            want: 1,
            free: 0,
            why: "GPU types in use: L40S-4Q×3".into(),
        };
        assert_eq!(
            s.to_string(),
            "svc03: 0 of 1 L40S-12Q free in gpu pool l40s (GPU types in use: L40S-4Q×3)"
        );
        assert_eq!(
            GpuShortage::summary(std::slice::from_ref(&s)),
            "no node has 1 free L40S-12Q in gpu pool l40s (svc03: GPU types in use: L40S-4Q×3)"
        );
        let pt = GpuShortage {
            node: "svc04".into(),
            pool: "t4".into(),
            profile: None,
            want: 2,
            free: 1,
            why: "1 in use".into(),
        };
        assert_eq!(
            pt.to_string(),
            "svc04: 1 of 2 GPUs free in gpu pool t4 (1 in use)"
        );
        assert_eq!(
            GpuShortage::summary(&[
                pt.clone(),
                GpuShortage {
                    node: "svc05".into(),
                    why: "2 in use".into(),
                    ..pt
                }
            ]),
            "no node has 2 free GPUs in gpu pool t4 (svc04: 1 in use; svc05: 2 in use)"
        );
    }

    #[test]
    fn same_input_same_picks() {
        let devices = vec![l40s(C), l40s(A), t4(B), l40s("0000:c1:00.0")];
        let rig = Rig::new(devices.clone());
        let mut reversed = devices;
        reversed.reverse();
        let rig2 = Rig::new(reversed);
        let running = [used("vg", Some("L40S-4Q"), C)];
        let want = [
            req("vg", Some("L40S-4Q"), 3),
            req("vg", Some("L40S-4Q"), 2),
            req("pt", None, 1),
        ];
        let first = rig.fit(&running, &want, None).unwrap();
        for _ in 0..5 {
            assert_eq!(rig.fit(&running, &want, None).unwrap(), first);
        }
        assert_eq!(rig2.fit(&running, &want, None).unwrap(), first);
        assert!(first.iter().take(5).all(|p| p.address == C));
    }
}
