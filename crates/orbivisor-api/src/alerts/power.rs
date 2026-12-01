//! 오프라인 노드의 전원 읽기(계획 82 §7.4): 리더 경보 엔진이 리스를 잃은(오프라인) 노드에 `NodeFence`가 있으면 그 방법으로
//! **전원만** 읽는다(끄지 않는다). 결과는 `node_offline` 알림의 detail(`power: off (BMC)` …)과 조건 `node_power_off`에 쓴다.
//! 읽기는 노드마다 하나씩 백그라운드로(펜싱 실행기의 시한 — 방법마다 15초), 오프라인인 동안 5분마다 다시 읽는다. 다시
//! 온라인이 되거나 리더가 아니게 되면 잊는다(메모리에만).
//!
//! HA 검사의 `power_off` 잎(계획 82 §8.2)도 같은 읽기를 쓴다([`PowerReads::refresh_for`]): 리더의 HA 관리자가 리스가 오래된
//! 노드를 5초마다 읽는다(방법마다 시한 15초, 읽는 중에는 새로 시작하지 않음).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use orbivisor_cluster::Cluster;
use orbivisor_types::fence::{NodeFenceSpec, Power};
use orbivisor_types::node::Node;
use uuid::Uuid;

use crate::power_fence::{PowerFence, check};

/// 오프라인 노드의 전원을 다시 읽는 간격
pub(crate) const REREAD_MS: i64 = 300_000;

/// 노드 하나의 전원 읽기
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PowerSeen {
    /// 읽는 중(처음)
    Reading,
    /// 어느 방법이 꺼졌다고 답함(방법 이름)
    Off(String),
    /// 켜져 있다고 답함
    On,
    /// 읽지 못함(이유 — 펜싱 설정 없음·방법마다 일반 이유)
    Unknown(String),
}

impl PowerSeen {
    /// `node_power_off` 잎: 꺼짐이면 참, 켜짐이면 거짓, 그밖은 모름
    pub(crate) fn holds(&self) -> Option<bool> {
        match self {
            Self::Off(_) => Some(true),
            Self::On => Some(false),
            Self::Reading | Self::Unknown(_) => None,
        }
    }

    /// `node_offline` 알림 한 줄
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Off(method) => format!("power: off (BMC — {method})"),
            Self::On => "power: on — network or OS problem".into(),
            Self::Reading => "power: unknown (still reading the BMC)".into(),
            Self::Unknown(why) => format!("power: unknown ({why})"),
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    seen: PowerSeen,
    /// 마지막으로 읽기를 시작한 때(ms)
    started: i64,
    /// 읽는 중
    busy: bool,
}

/// 리더가 오프라인 노드마다 읽은 전원(엔진과 백그라운드 읽기가 나눠 씀)
#[derive(Clone, Default)]
pub(crate) struct PowerReads {
    map: Arc<Mutex<HashMap<Uuid, Entry>>>,
}

impl PowerReads {
    /// 노드의 마지막 결과(읽은 적이 없으면 None)
    pub(crate) fn get(&self, node: Uuid) -> Option<PowerSeen> {
        self.map.lock().unwrap().get(&node).map(|e| e.seen.clone())
    }

    /// 지금 결과들(트리·지금 평가)
    pub(crate) fn snapshot(&self) -> HashMap<Uuid, PowerSeen> {
        self.map
            .lock()
            .unwrap()
            .iter()
            .map(|(k, e)| (*k, e.seen.clone()))
            .collect()
    }

    pub(crate) fn clear(&self) {
        self.map.lock().unwrap().clear();
    }

    /// 온라인 노드·유지 보수 노드·사라진 노드는 잊고, 오프라인 노드는 처음이거나 [`REREAD_MS`]가 지났으면 읽기를 시작한다.
    pub(crate) fn refresh(
        &self,
        cluster: &Arc<Cluster>,
        fence: &Arc<dyn PowerFence>,
        nodes: &[Node],
        now: i64,
    ) {
        let mut map = self.map.lock().unwrap();
        map.retain(|id, _| {
            nodes
                .iter()
                .any(|n| n.id == *id && !n.status.online && !n.spec.maintenance)
        });
        for node in nodes
            .iter()
            .filter(|n| !n.status.online && !n.spec.maintenance && !n.spec.witness)
        {
            let due = map
                .get(&node.id)
                .is_none_or(|e| now - e.started >= REREAD_MS);
            if !due {
                continue;
            }
            let spec = match cluster.get::<NodeFenceSpec>(node.id) {
                Ok(Some(f)) => f.spec,
                Ok(None) => {
                    map.insert(
                        node.id,
                        Entry {
                            seen: PowerSeen::Unknown("no power fencing configured".into()),
                            started: now,
                            busy: false,
                        },
                    );
                    continue;
                }
                Err(_) => continue,
            };
            self.start(&mut map, fence, node, spec, now);
        }
    }

    /// HA 검사의 `power_off`(계획 82 §8.2): `targets`(리스가 오래된 노드와 그 펜싱 설정)만 남기고, 읽는 중이 아니며 처음이거나
    /// `every_ms`가 지난 노드는 읽기를 시작한다. 펜싱 설정이 없으면 모름이다.
    pub(crate) fn refresh_for(
        &self,
        fence: &Arc<dyn PowerFence>,
        targets: Vec<(Node, Option<NodeFenceSpec>)>,
        now: i64,
        every_ms: i64,
    ) {
        let mut map = self.map.lock().unwrap();
        map.retain(|id, _| targets.iter().any(|(n, _)| n.id == *id));
        for (node, spec) in targets {
            let Some(spec) = spec else {
                map.insert(
                    node.id,
                    Entry {
                        seen: PowerSeen::Unknown("no power fencing configured".into()),
                        started: now,
                        busy: false,
                    },
                );
                continue;
            };
            let due = map
                .get(&node.id)
                .is_none_or(|e| !e.busy && now - e.started >= every_ms);
            if due {
                self.start(&mut map, fence, &node, spec, now);
            }
        }
    }

    /// 노드 하나의 읽기를 백그라운드로 시작한다(다시 읽는 동안은 지난 결과를 그대로 보인다).
    fn start(
        &self,
        map: &mut HashMap<Uuid, Entry>,
        fence: &Arc<dyn PowerFence>,
        node: &Node,
        spec: NodeFenceSpec,
        now: i64,
    ) {
        let seen = map
            .get(&node.id)
            .map_or(PowerSeen::Reading, |e| e.seen.clone());
        map.insert(
            node.id,
            Entry {
                seen,
                started: now,
                busy: true,
            },
        );
        let (reads, fence, node) = (self.clone(), fence.clone(), node.clone());
        tokio::spawn(async move {
            let seen = summarize(&check(fence.as_ref(), &node, &spec).await);
            if let Some(e) = reads.map.lock().unwrap().get_mut(&node.id) {
                e.seen = seen;
                e.busy = false;
            }
        });
    }
}

/// 방법마다 읽은 결과를 하나로: 하나라도 꺼짐이면 꺼짐, 아니면 하나라도 켜짐이면 켜짐, 아니면 모름(이유를 모음)
fn summarize(list: &[orbivisor_types::fence::FenceMethodStatus]) -> PowerSeen {
    if let Some(off) = list.iter().find(|s| s.power == Power::Off) {
        return PowerSeen::Off(off.kind.as_str().into());
    }
    if list.iter().any(|s| s.power == Power::On) {
        return PowerSeen::On;
    }
    let why: Vec<String> = list
        .iter()
        .map(|s| {
            format!(
                "{}: {}",
                s.kind.as_str(),
                s.error.as_deref().unwrap_or("power unknown")
            )
        })
        .collect();
    PowerSeen::Unknown(if why.is_empty() {
        "no power fencing method".into()
    } else {
        why.join("; ")
    })
}

#[cfg(test)]
mod tests {
    use orbivisor_types::fence::{FenceKind, FenceMethodStatus};

    use super::*;

    fn st(kind: FenceKind, power: Power, error: Option<&str>) -> FenceMethodStatus {
        FenceMethodStatus {
            kind,
            power,
            error: error.map(str::to_string),
        }
    }

    #[test]
    fn methods_fold_into_one_reading() {
        let off = summarize(&[
            st(FenceKind::Ipmi, Power::Unknown, Some("timed out")),
            st(FenceKind::Redfish, Power::Off, None),
        ]);
        assert_eq!(off, PowerSeen::Off("redfish".into()));
        assert_eq!(off.holds(), Some(true));
        assert_eq!(off.text(), "power: off (BMC — redfish)");
        let on = summarize(&[st(FenceKind::Ipmi, Power::On, None)]);
        assert_eq!(on.text(), "power: on — network or OS problem");
        assert_eq!(on.holds(), Some(false));
        let unknown = summarize(&[st(FenceKind::Ipmi, Power::Unknown, Some("timed out"))]);
        assert_eq!(unknown.text(), "power: unknown (ipmi: timed out)");
        assert_eq!(unknown.holds(), None);
        assert_eq!(PowerSeen::Reading.holds(), None);
    }
}
