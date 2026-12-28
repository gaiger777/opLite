//! 노드 간 암호화(계획 182): VM 네트워크 터널(Geneve·VXLAN)을 노드 사이의 WireGuard로 보낸다. 여기에는 설정·노드 보고의
//! 자료형과, 켜고 끄는 단계를 옮겨도 되는지의 판단(순수 함수)만 있다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::node::Node;

/// 이보다 작은 물리망 MTU에서는 꽉 찬 터널 패킷(1500)이 WireGuard에 싸이며(IPv6에서 80바이트) 조각나 처리량이 줄어든다.
pub const RECOMMENDED_UNDERLAY_MTU: u32 = 1580;

/// 켜고 끄는 단계. 켤 때는 하나씩 오르고 끌 때는 하나씩 내려간다. 이웃한 두 단계의 노드끼리는 늘 통신한다.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireStage {
    /// 장치가 없다. 평문으로 주고받는다.
    #[default]
    Off,
    /// 장치가 있고 상대의 키를 안다. 평문으로 보내고 둘 다 받는다.
    Keys,
    /// 암호화해 보내고 둘 다 받는다.
    Sending,
    /// 암호화해 보내고 평문은 버린다.
    Enforced,
}

impl WireStage {
    fn up(self) -> Self {
        match self {
            Self::Off => Self::Keys,
            Self::Keys => Self::Sending,
            Self::Sending | Self::Enforced => Self::Enforced,
        }
    }

    fn down(self) -> Self {
        match self {
            Self::Off | Self::Keys => Self::Off,
            Self::Sending => Self::Keys,
            Self::Enforced => Self::Sending,
        }
    }
}

/// 클러스터 설정(`SettingsSpec.wire_encryption`). 다 꺼지면(`enabled`가 거짓이고 `off`) 설정에서 지운다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct WireEncryption {
    /// 사용자가 켰는지
    pub enabled: bool,
    /// 노드들이 맞출 단계. 리더가 하나씩 옮긴다.
    pub stage: WireStage,
}

/// 이 노드에서 암호화를 켤 수 없는 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireUnsupported {
    /// FIPS 모드다(WireGuard의 암호는 FIPS 승인 알고리즘이 아니다).
    Fips,
    /// 커널에 WireGuard 모듈이 없다.
    NoModule,
    /// `wg` 명령이 없다(패키지 `wireguard-tools`).
    NoTool,
}

/// 노드의 보고(`NodeStatus.wire`). 바뀔 때만 쓴다. 보여 주기와 단계 판단에만 쓰고, 공개 키는 싣지 않는다 — 구성원은 복제
/// 상태를 무엇이든 쓸 수 있으므로 키는 상대 노드에게서 직접 받는다(설계 §5).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodeWire {
    /// 이 노드가 마친 단계
    pub stage: WireStage,
    /// 터널 주소가 있는 장치의 MTU
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub underlay_mtu: Option<u32>,
    /// 켤 수 없는 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub unsupported: Option<WireUnsupported>,
    /// 키를 등록한 상대 노드
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<WirePeer>,
    /// 다음 단계로 가지 못한 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

/// 키를 등록한 상대 노드 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WirePeer {
    pub node: Uuid,
    /// WireGuard로 연결되지 않기 시작한 때(유닉스 초). 연결돼 있으면 없다. 마지막 연결 시각은 2분마다 바뀌므로 싣지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub lost_since: Option<u64>,
}

/// 단계를 옮기지 못하게 막는 노드
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WireBlocked {
    pub node: Uuid,
    pub reason: WireBlockedReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum WireBlockedReason {
    /// 노드가 오프라인이다.
    Offline,
    /// 노드가 아직 상태를 알리지 않았다.
    NotReported,
    /// 노드에서 켤 수 없다.
    Unsupported { cause: WireUnsupported },
    /// 지금 단계를 아직 마치지 못했다.
    Behind {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false))]
        error: Option<String>,
    },
    /// 이 상대들의 키를 아직 등록하지 못했다.
    MissingPeers { peers: Vec<Uuid> },
    /// 이 상대들과 WireGuard로 연결되지 않는다(흔히 방화벽이 UDP 51820을 막는다).
    Unreachable { peers: Vec<Uuid> },
}

/// 리더가 할 일
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireStep {
    /// 원하는 곳에 와 있다.
    Done,
    /// 모든 노드가 준비됐다. 설정의 단계를 이것으로 바꾼다.
    Move(WireStage),
    /// 이 노드들을 기다린다.
    Wait(Vec<WireBlocked>),
}

/// 터널로 VM 통신을 나르는 노드: 위트니스가 아니고 터널 주소가 있다.
pub fn wire_nodes(nodes: &[Node]) -> impl Iterator<Item = &Node> {
    nodes
        .iter()
        .filter(|n| !n.spec.witness && n.status.underlay.is_some())
}

/// 지금 설정과 노드들의 보고로 다음에 할 일을 정한다. 한 번에 한 단계만 옮긴다.
pub fn wire_step(set: WireEncryption, nodes: &[Node]) -> WireStep {
    let to = if set.enabled {
        set.stage.up()
    } else {
        set.stage.down()
    };
    if to == set.stage {
        return WireStep::Done;
    }
    let blocked = wire_blocked(set, nodes);
    if blocked.is_empty() {
        WireStep::Move(to)
    } else {
        WireStep::Wait(blocked)
    }
}

/// 지금 단계를 마치지 못했거나 상대와 연결되지 않는 노드(다 켜진 뒤에도 본다)
pub fn wire_blocked(set: WireEncryption, nodes: &[Node]) -> Vec<WireBlocked> {
    wire_nodes(nodes)
        .filter_map(|n| {
            let reason = blocked_by(set, n, nodes)?;
            Some(WireBlocked { node: n.id, reason })
        })
        .collect()
}

/// `node`가 단계 옮기기를 막는 까닭
fn blocked_by(set: WireEncryption, node: &Node, nodes: &[Node]) -> Option<WireBlockedReason> {
    if !node.status.online {
        return Some(WireBlockedReason::Offline);
    }
    let Some(wire) = &node.status.wire else {
        return Some(WireBlockedReason::NotReported);
    };
    let behind = || WireBlockedReason::Behind {
        error: wire.error.clone(),
    };
    if !set.enabled {
        // 아직 위 단계에 있는 노드가 없어야 내린다(평문을 버리는 노드에 평문을 보내지 않게).
        return (wire.stage > set.stage).then(behind);
    }
    if let Some(cause) = wire.unsupported {
        return Some(WireBlockedReason::Unsupported { cause });
    }
    // 단계를 마쳤어도 그 뒤에 맞추지 못했으면 다 된 것이 아니다.
    if wire.stage < set.stage || wire.error.is_some() {
        return Some(behind());
    }
    if set.stage == WireStage::Off {
        return None;
    }
    // 키를 등록한 뒤에 새 노드가 들어왔을 수 있으므로 지금의 상대가 모두 있는지 본다.
    let others = wire_nodes(nodes).map(|n| n.id).filter(|id| *id != node.id);
    let (known, missing): (Vec<Uuid>, Vec<Uuid>) =
        others.partition(|id| wire.peers.iter().any(|p| p.node == *id));
    if !missing.is_empty() {
        return Some(WireBlockedReason::MissingPeers { peers: missing });
    }
    // 연결되는 것을 보고 나서 통신을 옮긴다(막힌 채로 보내면 VM 통신이 끊긴다). 꺼진 상대는 그 노드의 까닭(`Offline`)으로 알린다.
    let lost = |id: &Uuid| {
        let mut peers = wire.peers.iter();
        peers.any(|p| p.node == *id && p.lost_since.is_some())
            && nodes.iter().any(|n| n.id == *id && n.status.online)
    };
    let peers: Vec<Uuid> = known.into_iter().filter(lost).collect();
    (!peers.is_empty()).then_some(WireBlockedReason::Unreachable { peers })
}

/// 물리망 MTU가 작아 처리량이 줄어드는 노드(막지 않고 알리기만 한다)
pub fn small_mtu_nodes(nodes: &[Node]) -> Vec<Uuid> {
    wire_nodes(nodes)
        .filter(|n| {
            let mtu = n.status.wire.as_ref().and_then(|w| w.underlay_mtu);
            mtu.is_some_and(|m| m < RECOMMENDED_UNDERLAY_MTU)
        })
        .map(|n| n.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::NodeSpec;
    use crate::resource::Resource;
    use WireStage::*;

    fn node(stage: WireStage) -> Node {
        let spec: NodeSpec = serde_json::from_value(serde_json::json!({ "address": "a" })).unwrap();
        let mut n: Node = Resource::new("n", spec);
        n.status.online = true;
        n.status.underlay = Some("192.0.2.1".parse().unwrap());
        n.status.wire = Some(NodeWire {
            stage,
            ..Default::default()
        });
        n
    }

    /// 노드들이 서로를 모두 등록한다.
    fn cluster(stages: &[WireStage]) -> Vec<Node> {
        let mut nodes: Vec<Node> = stages.iter().map(|s| node(*s)).collect();
        let ids: Vec<Uuid> = nodes.iter().map(|n| n.id).collect();
        for n in &mut nodes {
            let others = ids.iter().filter(|id| **id != n.id);
            n.status.wire.as_mut().unwrap().peers = others
                .map(|id| WirePeer {
                    node: *id,
                    lost_since: None,
                })
                .collect();
        }
        nodes
    }

    fn step(enabled: bool, stage: WireStage, nodes: &[Node]) -> WireStep {
        wire_step(WireEncryption { enabled, stage }, nodes)
    }

    fn reasons(step: WireStep) -> Vec<WireBlockedReason> {
        match step {
            WireStep::Wait(b) => b.into_iter().map(|b| b.reason).collect(),
            other => panic!("not blocked: {other:?}"),
        }
    }

    #[test]
    fn stages_move_one_at_a_time_when_every_node_is_ready() {
        for (at, to) in [(Off, Keys), (Keys, Sending), (Sending, Enforced)] {
            assert_eq!(step(true, at, &cluster(&[at, at])), WireStep::Move(to));
            assert_eq!(step(false, to, &cluster(&[to, to])), WireStep::Move(at));
        }
        assert_eq!(step(true, Enforced, &cluster(&[Keys, Off])), WireStep::Done);
        assert_eq!(step(false, Off, &cluster(&[Keys, Off])), WireStep::Done);
    }

    #[test]
    fn one_slow_node_holds_the_stage_and_is_named() {
        let mut nodes = cluster(&[Sending, Keys]);
        nodes[1].status.wire.as_mut().unwrap().error = Some("no route".into());
        let WireStep::Wait(blocked) = step(true, Sending, &nodes) else {
            panic!("moved without the slow node");
        };
        assert_eq!(
            blocked,
            [WireBlocked {
                node: nodes[1].id,
                reason: WireBlockedReason::Behind {
                    error: Some("no route".into())
                },
            }]
        );
        // 끌 때: 평문을 버리는 노드가 남아 있으면 평문으로 보내기 시작하지 않는다.
        let nodes = cluster(&[Sending, Enforced]);
        assert_eq!(
            reasons(step(false, Sending, &nodes)),
            [WireBlockedReason::Behind { error: None }]
        );
    }

    /// 옮기는 도중에 마음을 바꿔도 이웃한 단계끼리만 섞인다.
    #[test]
    fn turning_around_midway_keeps_neighbouring_stages() {
        let nodes = cluster(&[Sending, Keys]);
        assert_eq!(step(false, Sending, &nodes), WireStep::Move(Keys));
        assert_eq!(step(true, Keys, &nodes), WireStep::Move(Sending));
        // 켜다가 되돌린 노드 하나가 아직 Sending이면 장치를 없애지 않는다.
        assert_eq!(reasons(step(false, Keys, &nodes)).len(), 1);
    }

    #[test]
    fn offline_and_silent_nodes_block_both_ways() {
        for enabled in [true, false] {
            let mut nodes = cluster(&[Sending, Sending]);
            nodes[0].status.online = false;
            nodes[1].status.wire = None;
            assert_eq!(
                reasons(step(enabled, Sending, &nodes)),
                [WireBlockedReason::Offline, WireBlockedReason::NotReported]
            );
        }
    }

    #[test]
    fn a_node_that_joined_after_the_keys_were_shared_is_waited_for() {
        let mut nodes = cluster(&[Keys, Keys]);
        nodes.push(node(Keys));
        let all: Vec<Uuid> = nodes.iter().map(|n| n.id).collect();
        assert_eq!(
            reasons(step(true, Keys, &nodes)),
            [
                WireBlockedReason::MissingPeers {
                    peers: vec![all[2]]
                },
                WireBlockedReason::MissingPeers {
                    peers: vec![all[2]]
                },
                WireBlockedReason::MissingPeers {
                    peers: vec![all[0], all[1]]
                },
            ]
        );
    }

    /// 통신을 옮기기 전에 WireGuard로 연결되는지 본다. 끄기는 막지 않는다.
    #[test]
    fn an_unreachable_peer_stops_the_move_before_traffic_uses_the_tunnel() {
        let mut nodes = cluster(&[Keys, Keys]);
        let peer = nodes[1].id;
        nodes[0].status.wire.as_mut().unwrap().peers[0].lost_since = Some(1);
        assert_eq!(
            reasons(step(true, Keys, &nodes)),
            [WireBlockedReason::Unreachable { peers: vec![peer] }]
        );
        assert_eq!(step(false, Keys, &nodes), WireStep::Move(Off));
        // 다 켜진 뒤에도 끊긴 것을 보인다. 상대가 꺼져 있으면 꺼진 노드만 알린다.
        let on = WireEncryption {
            enabled: true,
            stage: Enforced,
        };
        let mut nodes = cluster(&[Enforced, Enforced]);
        assert_eq!(wire_blocked(on, &nodes), []);
        nodes[0].status.wire.as_mut().unwrap().peers[0].lost_since = Some(1);
        assert_eq!(wire_blocked(on, &nodes)[0].node, nodes[0].id);
        nodes[1].status.online = false;
        let blocked = wire_blocked(on, &nodes);
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].reason, WireBlockedReason::Offline);
    }

    #[test]
    fn witnesses_and_nodes_without_a_tunnel_address_do_not_count() {
        let mut nodes = cluster(&[Keys, Keys]);
        let mut witness = node(Off);
        witness.spec.witness = true;
        witness.status.online = false;
        let mut bare = node(Off);
        bare.status.underlay = None;
        nodes.extend([witness, bare]);
        assert_eq!(step(true, Keys, &nodes), WireStep::Move(Sending));
    }

    /// 켤 수 없는 노드는 켜기만 막고 끄기는 막지 않는다.
    #[test]
    fn an_unsupported_node_blocks_only_turning_on() {
        let mut nodes = cluster(&[Off, Off]);
        nodes[0].status.wire.as_mut().unwrap().unsupported = Some(WireUnsupported::Fips);
        assert_eq!(
            reasons(step(true, Off, &nodes)),
            [WireBlockedReason::Unsupported {
                cause: WireUnsupported::Fips
            }]
        );
        assert_eq!(step(false, Keys, &nodes), WireStep::Move(Off));
    }

    #[test]
    fn small_underlay_mtu_is_reported() {
        let mut nodes = cluster(&[Off, Off, Off]);
        for (n, mtu) in nodes.iter_mut().zip([Some(1500), Some(1580), None]) {
            n.status.wire.as_mut().unwrap().underlay_mtu = mtu;
        }
        assert_eq!(small_mtu_nodes(&nodes), [nodes[0].id]);
    }

    #[test]
    fn shapes_on_the_wire() {
        assert_eq!(
            serde_json::to_value(WireEncryption {
                enabled: true,
                stage: Enforced
            })
            .unwrap(),
            serde_json::json!({ "enabled": true, "stage": "enforced" })
        );
        assert_eq!(
            serde_json::to_value(NodeWire::default()).unwrap(),
            serde_json::json!({ "stage": "off" })
        );
        assert_eq!(
            serde_json::to_value(WireBlockedReason::Unsupported {
                cause: WireUnsupported::NoTool
            })
            .unwrap(),
            serde_json::json!({ "kind": "unsupported", "cause": "no_tool" })
        );
    }
}
