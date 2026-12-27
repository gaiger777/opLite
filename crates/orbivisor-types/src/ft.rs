//! 무중단 이중화(FT, 계획 177): 두 노드에서 같은 VM을 함께 돌리고(QEMU COLO), 한쪽을 잃으면 남은 쪽이 재부팅 없이 이어 간다. 누가
//! 이어 가는지는 [`step`]을 거쳐 `status.ft`에 리비전 확인으로 쓰는 기록 하나로 정한다. 쓰지 못한 쪽은 이어 가지 않는다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::vm::VmSpec;

/// FT VM의 vCPU·디스크·NIC 한도
pub const MAX_FT_VCPUS: u32 = 4;
pub const MAX_FT_DISKS: usize = 4;
pub const MAX_FT_NICS: usize = 4;

/// 무중단 이중화 설정
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VmFt {
    /// 보조를 돌릴 노드. 없으면 고른다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub secondary_node: Option<Uuid>,
    /// 보조의 디스크를 둘 풀. 없으면 원본과 같은 이름의 풀
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub pool: Option<Uuid>,
}

/// 이중화의 기록(`VmStatus.ft`). [`step`]을 거쳐서만 바꾼다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FtStatus {
    /// 회차. 이중화를 시작할 때와 한쪽이 혼자 이어 갈 때 늘고 줄지 않는다.
    pub epoch: u64,
    pub state: FtState,
    /// VM을 돌리는(밖으로 말하는) 노드
    pub primary: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub secondary: Option<Uuid>,
    /// 보조였다가 이긴 노드에 아직 합치지 않은 쓰기가 있다. 합치기 전에는 VM을 켜지도 다시 이중화하지도 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub overlay: Option<FtOverlay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_failover: Option<FtFailover>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FtState {
    /// 한 노드에서만 돈다.
    Unprotected { reason: FtReason },
    /// 디스크와 메모리를 보조로 옮기는 중. 아직 보호되지 않는다.
    Seeding,
    /// 어느 쪽을 잃어도 이어진다.
    Protected,
    /// 상대를 잃고 `node`가 혼자 이어 간다.
    Solo { node: Uuid, reason: FtReason },
    /// 사용자가 풀었다.
    Paused,
}

/// 보호되지 않는 까닭
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "code", rename_all = "kebab-case")]
pub enum FtReason {
    /// 아직 시작하지 않았다.
    Waiting,
    /// 상대 노드의 심장 박동이 끊겼다.
    PeerLost,
    /// 박동은 이어지는데 두 QEMU의 이중화가 끊겼다(망, 상대 QEMU의 종료, 보조의 디스크 오류).
    LinkLost,
    /// 두 쪽이 다 꺼져 이 노드의 디스크로 다시 켰다.
    Restarted,
    /// 보조 노드에 덧씌움을 둘 자리가 없다.
    NoRoom,
    /// 보조의 손님이 나아가지 않는다.
    GuestStalled,
    Failed {
        message: String,
    },
}

/// 합칠 것이 남은 노드와 그 볼륨
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FtOverlay {
    pub node: Uuid,
    pub disks: Vec<Uuid>,
}

/// 마지막으로 넘어간 일
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FtFailover {
    /// 유닉스 ms
    pub at: u64,
    pub from: Uuid,
    pub to: Uuid,
    /// 상대에게서 마지막으로 들은 때부터 이어 가기로 기록하기까지
    pub took_ms: u64,
}

/// 노드가 FT VM을 돌릴 수 있는지(`NodeStatus.ft`)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeFt {
    pub ready: bool,
    /// 돌릴 수 없는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reason: Option<String>,
    /// FT용 QEMU의 판. 두 노드가 같아야 한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub qemu: Option<String>,
    /// 하드웨어 가상화 없이 돌리게 설정한 시험용 노드
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub emulated: bool,
}

/// 기록을 바꾸는 일
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FtEvent {
    /// 이중화를 시작한다.
    Seed {
        secondary: Uuid,
    },
    /// 첫 체크포인트가 끝났고 보조의 손님이 나아간다.
    Protect,
    /// `node`가 혼자 이어 가겠다. `disks`는 이긴 뒤 합칠 `node`의 볼륨(주는 비운다)
    Claim {
        node: Uuid,
        disks: Vec<Uuid>,
        reason: FtReason,
    },
    /// 덧씌움을 다 합쳤다.
    Merged,
    Fail(FtReason),
    Pause,
    Resume,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FtRefusal {
    #[error("the record moved on to epoch {current}")]
    Stale { current: u64 },
    #[error("the guest is not protected, so no node may take over")]
    NotProtected,
    #[error("this node may not record that")]
    NotYours,
    #[error("the last failover is not merged into the disk yet")]
    MergePending,
    #[error("not possible in the current state")]
    WrongState,
}

impl FtStatus {
    /// 아직 이중화하지 않은 첫 기록
    pub fn new(primary: Uuid) -> Self {
        Self {
            epoch: 0,
            state: FtState::Unprotected {
                reason: FtReason::Waiting,
            },
            primary,
            secondary: None,
            overlay: None,
            last_failover: None,
        }
    }
}

/// `by`가 `epoch`의 기록을 보고 하려는 일의 다음 기록. 부르는 쪽이 읽은 리비전으로만 써야 한다. `last_failover`는 바꾸지 않는다(시각을
/// 아는 쪽이 채운다).
pub fn step(cur: &FtStatus, by: Uuid, epoch: u64, ev: &FtEvent) -> Result<FtStatus, FtRefusal> {
    if epoch != cur.epoch {
        return Err(FtRefusal::Stale { current: cur.epoch });
    }
    let mut next = cur.clone();
    if let FtEvent::Claim {
        node,
        disks,
        reason,
    } = ev
    {
        if *node != by || (by != cur.primary && cur.secondary != Some(by)) {
            return Err(FtRefusal::NotYours);
        }
        if cur.state != FtState::Protected {
            return Err(FtRefusal::NotProtected);
        }
        next.epoch += 1;
        next.state = FtState::Solo {
            node: by,
            reason: reason.clone(),
        };
        if by != cur.primary {
            next.primary = by;
            next.secondary = Some(cur.primary);
            next.overlay = (!disks.is_empty()).then(|| FtOverlay {
                node: by,
                disks: disks.clone(),
            });
        }
        return Ok(next);
    }
    if by != cur.primary {
        return Err(FtRefusal::NotYours);
    }
    match (&cur.state, ev) {
        (FtState::Unprotected { .. } | FtState::Solo { .. }, FtEvent::Seed { secondary }) => {
            if *secondary == by {
                return Err(FtRefusal::NotYours);
            }
            if cur.overlay.is_some() {
                return Err(FtRefusal::MergePending);
            }
            next.epoch += 1;
            next.state = FtState::Seeding;
            next.secondary = Some(*secondary);
        }
        (FtState::Seeding, FtEvent::Protect) => next.state = FtState::Protected,
        (_, FtEvent::Merged) if cur.overlay.is_some() => next.overlay = None,
        (
            FtState::Unprotected { .. } | FtState::Seeding | FtState::Solo { .. },
            FtEvent::Fail(reason),
        ) => {
            next.state = FtState::Unprotected {
                reason: reason.clone(),
            }
        }
        (FtState::Paused, FtEvent::Resume) => {
            next.state = FtState::Unprotected {
                reason: FtReason::Waiting,
            }
        }
        (state, FtEvent::Pause) if *state != FtState::Paused => next.state = FtState::Paused,
        _ => return Err(FtRefusal::WrongState),
    }
    Ok(next)
}

impl VmSpec {
    /// FT와 함께 쓸 수 없는 칸(이름, 늘 이 순서). `ft`와 상관없이 센다. 볼륨만 암호화한 디스크는 스펙에 보이지 않아 API가 따로 본다.
    pub fn ft_conflicts(&self) -> Vec<&'static str> {
        let vcpus = self.cpu.max_vcpus.map_or(0, u32::from);
        [
            ("vcpus", self.cpu.vcpus().max(vcpus) <= MAX_FT_VCPUS),
            ("disks", self.disks.len() <= MAX_FT_DISKS),
            ("nics", self.nics.len() <= MAX_FT_NICS),
            // QEMU의 네트워크 필터는 큐가 여럿인 netdev에 붙지 않는다.
            (
                "nic_queues",
                self.nics.iter().all(|n| n.queues.unwrap_or(1) <= 1),
            ),
            // COLO는 IPv6를 비교하지 않고 내보낸다.
            (
                "ipv6",
                !self.nics.iter().flat_map(|n| &n.ips).any(|ip| ip.is_ipv6()),
            ),
            ("shared_disks", !self.disks.iter().any(|d| d.shared)),
            // 매체가 보조 노드에도 있다고 볼 수 없다.
            ("cdroms", self.cdroms.is_empty()),
            ("gpus", self.gpus.is_empty()),
            ("container", self.container.is_none()),
            // vTPM의 상태는 QEMU 밖에 있어 두 노드에서 갈라진다.
            ("tpm", !self.tpm),
            ("encryption", self.encryption.is_none()),
            ("hardened", !self.hardened),
            ("confidential", self.confidential.is_none()),
        ]
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| name)
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: Uuid = Uuid::from_u128(1);
    const B: Uuid = Uuid::from_u128(2);
    const C: Uuid = Uuid::from_u128(3);
    const VOL: Uuid = Uuid::from_u128(9);

    fn at(state: FtState) -> FtStatus {
        FtStatus {
            epoch: 5,
            state,
            secondary: Some(B),
            ..FtStatus::new(A)
        }
    }

    fn solo(node: Uuid) -> FtState {
        FtState::Solo {
            node,
            reason: FtReason::PeerLost,
        }
    }

    fn unprotected(reason: FtReason) -> FtState {
        FtState::Unprotected { reason }
    }

    /// 상태 다섯과 사건 일곱의 모든 짝(주가 한다)
    #[test]
    fn every_state_and_event_pair() {
        use FtRefusal::{NotProtected, WrongState};
        let states = [
            unprotected(FtReason::Waiting),
            FtState::Seeding,
            FtState::Protected,
            solo(A),
            FtState::Paused,
        ];
        let events = [
            FtEvent::Seed { secondary: C },
            FtEvent::Protect,
            FtEvent::Claim {
                node: A,
                disks: vec![],
                reason: FtReason::PeerLost,
            },
            FtEvent::Merged,
            FtEvent::Fail(FtReason::NoRoom),
            FtEvent::Pause,
            FtEvent::Resume,
        ];
        let failed = || Ok((5, unprotected(FtReason::NoRoom)));
        let seeded = || Ok((6, FtState::Seeding));
        let paused = || Ok((5, FtState::Paused));
        let want: [[Result<(u64, FtState), FtRefusal>; 7]; 5] = [
            // 보호되지 않음
            [
                seeded(),
                Err(WrongState),
                Err(NotProtected),
                Err(WrongState),
                failed(),
                paused(),
                Err(WrongState),
            ],
            // 옮기는 중
            [
                Err(WrongState),
                Ok((5, FtState::Protected)),
                Err(NotProtected),
                Err(WrongState),
                failed(),
                paused(),
                Err(WrongState),
            ],
            // 보호됨: 실패로는 풀리지 않는다. 혼자 이어 가려면 이겨야 한다.
            [
                Err(WrongState),
                Err(WrongState),
                Ok((6, solo(A))),
                Err(WrongState),
                Err(WrongState),
                paused(),
                Err(WrongState),
            ],
            // 혼자
            [
                seeded(),
                Err(WrongState),
                Err(NotProtected),
                Err(WrongState),
                failed(),
                paused(),
                Err(WrongState),
            ],
            // 풀림
            [
                Err(WrongState),
                Err(WrongState),
                Err(NotProtected),
                Err(WrongState),
                Err(WrongState),
                Err(WrongState),
                Ok((5, unprotected(FtReason::Waiting))),
            ],
        ];
        for (state, row) in states.iter().zip(want) {
            for (event, want) in events.iter().zip(row) {
                let got = step(&at(state.clone()), A, 5, event).map(|s| (s.epoch, s.state));
                assert_eq!(got, want, "{state:?} + {event:?}");
            }
        }
    }

    #[test]
    fn two_claims_from_one_record_give_one_winner() {
        let claim = |node, disks| FtEvent::Claim {
            node,
            disks,
            reason: FtReason::PeerLost,
        };
        let cur = at(FtState::Protected);
        // 보조가 먼저
        let won = step(&cur, B, 5, &claim(B, vec![VOL])).unwrap();
        assert_eq!((won.primary, won.secondary), (B, Some(A)));
        assert_eq!(won.state, solo(B));
        assert_eq!(
            won.overlay,
            Some(FtOverlay {
                node: B,
                disks: vec![VOL]
            })
        );
        assert_eq!(
            step(&won, A, 5, &claim(A, vec![])),
            Err(FtRefusal::Stale { current: 6 })
        );
        // 주가 먼저
        let won = step(&cur, A, 5, &claim(A, vec![])).unwrap();
        assert_eq!((won.primary, won.secondary), (A, Some(B)));
        assert_eq!(won.overlay, None);
        assert_eq!(
            step(&won, B, 5, &claim(B, vec![VOL])),
            Err(FtRefusal::Stale { current: 6 })
        );
    }

    #[test]
    fn only_the_two_nodes_record_and_only_for_themselves() {
        let cur = at(FtState::Protected);
        let claim = |node| FtEvent::Claim {
            node,
            disks: vec![],
            reason: FtReason::PeerLost,
        };
        for (by, node) in [(A, B), (B, A), (C, C), (C, A)] {
            assert_eq!(
                step(&cur, by, 5, &claim(node)),
                Err(FtRefusal::NotYours),
                "{by} {node}"
            );
        }
        // 보조는 옮기는 중에 이기지 못한다.
        assert_eq!(
            step(&at(FtState::Seeding), B, 5, &claim(B)),
            Err(FtRefusal::NotProtected)
        );
        // 이기기 말고는 주만 쓴다. 자기 자신을 보조로 삼지 못한다.
        assert_eq!(
            step(&at(FtState::Seeding), B, 5, &FtEvent::Protect),
            Err(FtRefusal::NotYours)
        );
        assert_eq!(
            step(&at(solo(A)), A, 5, &FtEvent::Seed { secondary: A }),
            Err(FtRefusal::NotYours)
        );
    }

    #[test]
    fn an_unmerged_overlay_blocks_the_next_seed() {
        let won = step(
            &at(FtState::Protected),
            B,
            5,
            &FtEvent::Claim {
                node: B,
                disks: vec![VOL],
                reason: FtReason::PeerLost,
            },
        )
        .unwrap();
        let seed = FtEvent::Seed { secondary: A };
        assert_eq!(step(&won, B, 6, &seed), Err(FtRefusal::MergePending));
        // 풀거나 실패해도 합칠 것은 남는다.
        let paused = step(&won, B, 6, &FtEvent::Pause).unwrap();
        assert_eq!(paused.overlay, won.overlay);
        let merged = step(&paused, B, 6, &FtEvent::Merged).unwrap();
        assert_eq!((merged.overlay, merged.state), (None, FtState::Paused));
        let merged = step(&won, B, 6, &FtEvent::Merged).unwrap();
        assert_eq!(merged.state, solo(B));
        let seeding = step(&merged, B, 6, &seed).unwrap();
        assert_eq!((seeding.epoch, seeding.secondary), (7, Some(A)));
    }

    /// 앞 회차에서 늦게 온 기록이 다음 회차에 닿지 않는다.
    #[test]
    fn a_late_protect_from_the_last_round_is_stale() {
        let seed = FtEvent::Seed { secondary: B };
        let first = step(&FtStatus::new(A), A, 0, &seed).unwrap();
        let failed = step(&first, A, 1, &FtEvent::Fail(FtReason::PeerLost)).unwrap();
        let second = step(&failed, A, 1, &seed).unwrap();
        assert_eq!(
            step(&second, A, 1, &FtEvent::Protect),
            Err(FtRefusal::Stale { current: 2 })
        );
    }

    fn spec(change: impl FnOnce(&mut serde_json::Value)) -> VmSpec {
        let mut j = json!({
            "cpu": { "sockets": 1, "cores": 4 },
            "memory_mib": 1024,
            "machine": "q35",
            "disks": [{ "volume": "a", "bus": "virtio-blk" }],
            "nics": [{ "network": "lan", "model": "virtio", "ips": ["192.0.2.1"] }],
        });
        change(&mut j);
        serde_json::from_value(j).unwrap()
    }

    #[test]
    fn a_vm_without_ft_serialises_as_before() {
        let plain = spec(|_| {});
        assert!(!serde_json::to_string(&plain).unwrap().contains("\"ft\""));
        let status = crate::vm::VmStatus::default();
        assert!(!serde_json::to_string(&status).unwrap().contains("\"ft\""));
        let with = spec(|j| j["ft"] = json!({}));
        assert_eq!(with.ft, Some(VmFt::default()));
        assert_eq!(serde_json::to_value(&with).unwrap()["ft"], json!({}));
        assert!(!crate::node::FEATURES.contains(&crate::node::VM_FT));
    }

    #[test]
    fn ft_conflicts() {
        assert!(spec(|_| {}).ft_conflicts().is_empty());
        let disk = json!({ "volume": "a", "bus": "virtio-blk" });
        let nic = json!({ "network": "lan", "model": "virtio" });
        type Tweak = Box<dyn FnOnce(&mut serde_json::Value)>;
        let cases: Vec<(&str, Tweak)> = vec![
            ("vcpus", Box::new(|j| j["cpu"]["cores"] = 5.into())),
            ("vcpus", Box::new(|j| j["cpu"]["max_vcpus"] = 8.into())),
            (
                "disks",
                Box::new(move |j| j["disks"] = json!(vec![disk; 5])),
            ),
            ("nics", Box::new(move |j| j["nics"] = json!(vec![nic; 5]))),
            (
                "nic_queues",
                Box::new(|j| j["nics"][0]["queues"] = 2.into()),
            ),
            (
                "ipv6",
                Box::new(|j| j["nics"][0]["ips"] = json!(["2001:db8::1"])),
            ),
            (
                "shared_disks",
                Box::new(|j| j["disks"][0]["shared"] = true.into()),
            ),
            ("cdroms", Box::new(|j| j["cdroms"] = json!([{}]))),
            (
                "gpus",
                Box::new(|j| j["gpus"] = json!([{ "pool": "a100" }])),
            ),
            ("container", Box::new(|j| j["container"] = json!({}))),
            ("tpm", Box::new(|j| j["tpm"] = true.into())),
            (
                "encryption",
                Box::new(|j| j["encryption"] = json!({ "provider": "m", "kek_id": "k" })),
            ),
            ("hardened", Box::new(|j| j["hardened"] = true.into())),
            (
                "confidential",
                Box::new(|j| j["confidential"] = "tdx".into()),
            ),
        ];
        for (name, tweak) in cases {
            assert_eq!(spec(tweak).ft_conflicts(), [name], "{name}");
        }
    }
}
