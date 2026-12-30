use std::collections::BTreeMap;
use std::fmt;
use std::io::Cursor;

use orbivisor_types::ha_check::CheckReport;
use orbivisor_types::history::ChangeMeta;
use orbivisor_types::numa::HostResource;
use orbivisor_types::placement::LoadSummary;
use orbivisor_types::quota::QuotaDimension;
use orbivisor_types::resource::{Kind, Resource};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// 클러스터 노드 식별자. `Node` 리소스의 id와 같은 UUID다.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct NodeId(pub Uuid);

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// openraft 저장소 테스트 모음(`openraft::testing::Suite`)이 숫자로 노드를 만들 때 쓴다.
impl From<u64> for NodeId {
    fn from(n: u64) -> Self {
        NodeId(Uuid::from_u64_pair(0, n))
    }
}

/// 저장소가 다루는 종류 없는 리소스. spec과 status는 JSON 그대로 둔다.
pub type RawResource = Resource<Value, Value>;

/// Raft 로그에 기록되는 명령. 상태 머신이 커밋 순서대로 적용한다.
///
/// 저장 형식이다. 변형이나 필드를 추가할 때는 설계 문서 3.1절의 호환성 규칙을 따른다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Command {
    /// 새 리소스. `resource.revision`은 무시하고 커밋 인덱스로 채운다.
    Create { kind: Kind, resource: RawResource },
    /// spec과 labels를 바꾼다. `expected_revision`이 있으면 현재 revision과 같아야 한다.
    UpdateSpec {
        kind: Kind,
        id: Uuid,
        expected_revision: Option<u64>,
        labels: BTreeMap<String, String>,
        spec: Value,
    },
    /// status만 바꾼다. reconciler가 쓰며 revision을 확인하지 않는다.
    UpdateStatus { kind: Kind, id: Uuid, status: Value },
    /// 현재 revision이 `expected_revision`일 때만 status를 바꾼다. `UpdateStatus`에 필드를 더하면
    /// 옛 노드가 그 필드를 버리고 확인 없이 덮어쓰므로 새 명령으로 둔다. 옛 노드는 모르는 명령을
    /// 오류로 처리한다(설계 3.1절).
    UpdateStatusIf {
        kind: Kind,
        id: Uuid,
        expected_revision: u64,
        status: Value,
    },
    Delete {
        kind: Kind,
        id: Uuid,
        expected_revision: Option<u64>,
    },
    /// 출처를 단 명령(계획 73 §7): 안의 명령을 그대로 적용하고, 기록 종류의 spec이 바뀌면 상태 머신 이력 표에 줄을
    /// 남긴다. `meta.at_ms`는 리더가 제안 직전에 찍는다. 옛 노드는 이 명령을 풀지 못하므로 기능 `config-history`가 모든
    /// 노드에 있을 때만 쓴다(`Cluster::write`).
    Attributed {
        meta: ChangeMeta,
        command: Box<Command>,
    },
    /// 노드 계량기가 닫은 시간 칸들(계획 87-3, 설계 §4.1·§5.5): 상태 머신은 `objects`에 두지 않고 곁 장부의 시간 칸 표에
    /// 칸 열쇠 `(vm, hour, node, instance)`로 덮어쓴다(낮은 `rev`는 무시). `at_ms`는 리더가 제안 직전에 찍고(노드는 0을
    /// 보낸다), 노드가 보낸 `sent_at_ms`와 60초 넘게 다르면 칸에 `clock_skew`를 단다. 옛 노드는 이 명령을 풀지 못하므로
    /// 기능 `metering`이 모든 노드에 있을 때만 낸다(`Cluster::meter`).
    Meter {
        node: Uuid,
        /// UTC 시간 번호(닫은 시간 — 정보용, 칸마다 자기 시간이 있다)
        hour: u64,
        sent_at_ms: u64,
        #[serde(default)]
        at_ms: u64,
        slots: Vec<orbivisor_types::metering::UsageSlot>,
    },
}

impl Command {
    /// 출처를 벗긴 명령
    pub fn inner(&self) -> &Command {
        match self {
            Command::Attributed { command, .. } => command.inner(),
            other => other,
        }
    }

    /// 명령이 다루는 종류. 리소스를 다루지 않는 명령(`Meter`)은 없다.
    pub fn kind(&self) -> Option<Kind> {
        match self.inner() {
            Command::Create { kind, .. }
            | Command::UpdateSpec { kind, .. }
            | Command::UpdateStatus { kind, .. }
            | Command::UpdateStatusIf { kind, .. }
            | Command::Delete { kind, .. } => Some(*kind),
            Command::Meter { .. } => None,
            Command::Attributed { .. } => unreachable!("inner() unwraps attributed commands"),
        }
    }

    /// spec을 만들거나 바꾸거나 지우는 명령(이력이 남을 수 있는 것)인지
    pub fn changes_spec(&self) -> bool {
        matches!(
            self.inner(),
            Command::Create { .. } | Command::UpdateSpec { .. } | Command::Delete { .. }
        )
    }
}

/// 상태 머신이 명령을 거부한 이유. 모든 노드에서 똑같이 결정된다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "reason", rename_all = "kebab-case")]
pub enum Rejection {
    #[error("{} {id} already exists", kind.as_str())]
    AlreadyExists { kind: Kind, id: Uuid },
    #[error("{} name {name:?} is already taken", kind.as_str())]
    NameTaken { kind: Kind, name: String },
    #[error("{} {id} not found", kind.as_str())]
    NotFound { kind: Kind, id: Uuid },
    #[error("revision mismatch: expected {expected}, actual {actual}")]
    RevisionMismatch { expected: u64, actual: u64 },
    /// 클러스터 안에서 하나만 쓸 수 있는 값(VM에 붙인 볼륨, MAC 주소)이 이미 쓰이고 있다.
    #[error("{field} {value} is already used by {} {holder}", kind.as_str())]
    InUse {
        kind: Kind,
        field: String,
        value: String,
        holder: Uuid,
    },
    /// 리더가 이 노드를 펜싱하는 중이라 리스를 갱신해 주지 않는다(설계 §4.2).
    #[error("node {node} is being fenced")]
    Fenced { node: NodeId },
    /// 폴더를 `parent` 아래로 옮기면 자기 자손 아래로 들어가 순환이 생긴다(계획 62). 폴더가 있을 때만 나온다.
    #[error("folder {id} cannot move under its own descendant {parent}")]
    FolderCycle { id: Uuid, parent: Uuid },
    /// 폴더 트리가 너무 깊어진다(`MAX_FOLDER_DEPTH`). `depth`는 쓰기 뒤 가장 깊은 폴더의 단계다.
    #[error("folder {id} would make the tree {depth} levels deep (limit 16)")]
    FolderTooDeep { id: Uuid, depth: usize },
    /// 자식 폴더나 그 폴더에 든 리소스가 있는 폴더는 지우거나 종류를 바꿀 수 없다.
    #[error("folder {id} is not empty")]
    FolderNotEmpty { id: Uuid },
    /// 폴더 할당량을 넘는다(계획 62 설계 §9): 쓰기 뒤 하위 트리 사용량 `used`가 상한 `limit`을 넘고 쓰기 전보다
    /// 늘었다. 할당량이 걸린 폴더가 있을 때만 나온다.
    #[error("folder {folder} would use {used} of {limit} {}", dimension.unit())]
    QuotaExceeded {
        folder: Uuid,
        dimension: QuotaDimension,
        limit: u64,
        used: u64,
    },
    /// VM이 붙이려는 공유 폴더가 없거나 지우는 중이다(계획 194). 공유 폴더를 붙이는 쓰기에서만 나온다.
    #[error("shared folder {name:?} does not exist or is being deleted")]
    ShareGone { name: String },
    /// 노드 `node`의 전용 CPU·hugepages가 모자란다(계획 64 설계 §9): 쓰기 뒤 그 노드에 켜기로 된 VM들의 합 `used`가
    /// 상한 `limit`을 넘고 쓰기 전보다 늘었다. 전용 CPU·hugepages를 쓰는 VM을 쓸 때만 나온다.
    #[error("node {node} would use {used} of {limit} {}", resource.unit())]
    HostResourcesExceeded {
        node: Uuid,
        resource: HostResource,
        limit: u64,
        used: u64,
    },
}

/// 리더가 처리하는 요청. 팔로워는 받은 쓰기와 멤버십 변경을 이것으로 리더에 전달한다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum LeaderRequest {
    Write {
        command: Command,
    },
    /// 노드를 learner로 더한다. 따라잡기를 기다리지 않는다.
    AddLearner {
        id: NodeId,
        /// 첫 링크
        addr: String,
        /// 모든 링크(앞이 우선, 첫 것이 `addr`). 링크가 하나면 비운다(옛 형식 그대로). 옛 리더는 이것을
        /// 모르고 `addr` 하나로 더한다.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        addrs: Vec<String>,
    },
    /// learner가 로그를 따라잡으면 투표 멤버로 올린다.
    AddVoter {
        id: NodeId,
    },
    /// 노드를 멤버십에서 뺀다(투표 멤버이든 learner이든).
    Remove {
        id: NodeId,
    },
    /// 노드의 HA 리스를 갱신한다. 리더는 과반수의 리더인지 확인한 뒤 받은 시각을 적고 자기가
    /// 적용한 마지막 로그 인덱스를 돌려준다. 로그에는 아무것도 쓰지 않는다.
    RenewLease {
        node: NodeId,
        /// 이 노드의 최신 HA 검사 결과(설계 §8.2). 리더가 갱신과 함께 통째로 바꿔 적는다. 비면 옛 형식
        /// 그대로이고, 옛 리더는 이 필드를 버린다.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        checks: Vec<CheckReport>,
        /// 이 노드의 새 부하 요약(설계 §8.3). 지난 갱신 뒤 바뀐 때만 싣고, 없으면 옛 형식 그대로다. 리더는 실리지
        /// 않은 갱신에서 그 노드의 지난 요약을 그대로 둔다. 옛 리더는 이 필드를 버린다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        load: Option<LoadSummary>,
    },
    /// 노드의 VIP 리스를 갱신한다(설계 §4 내장 VIP). `vips`는 이 노드가 가질 수 있는 VIP 주소(IP)다.
    /// 헬스 체크가 200인 노드만 보낸다. 리더는 `RenewLease`처럼 과반수의 리더인지 확인한 뒤 받은 시각을
    /// 적고 자기가 적용한 마지막 로그 인덱스를 돌려준다. 로그에는 아무것도 쓰지 않는다.
    RenewVip {
        node: NodeId,
        vips: Vec<String>,
    },
    /// 리더가 과반수의 리더인지 확인하고(선형화 읽기) 그 시점까지 적용한 로그 인덱스를 돌려준다(계획 59 리뷰 2). 보낸
    /// 노드는 그 인덱스까지 적용하면 그때까지 커밋된 것을 모두 본다. 로그에는 아무것도 쓰지 않는다. 옛 리더는 이 요청을
    /// 읽지 못해 실패한다(보낸 쪽은 확인하지 못한 것으로 본다).
    ReadIndex,
}

/// 명령 적용 결과. 성공하면 새 revision(커밋된 로그 인덱스)을 담는다.
/// 명령이 아닌 엔트리(빈 엔트리, 멤버십 변경)도 `Ok(인덱스)`를 돌려준다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response(pub Result<u64, Rejection>);

/// Raft 구성원 노드 값. 노드에 닿는 클러스터 링크들(`host:port`)이고 앞이 우선이다(설계 §7).
///
/// 저장 형식이다(로그·스냅샷·노드 간 gRPC). 늘 `addr`(첫 링크)를 쓰고 링크가 둘 이상일 때만
/// `addrs`를 더 쓴다. 링크 하나면 `openraft::BasicNode`와 바이트까지 같고, 옛 노드는 여러 링크
/// 항목을 첫 링크 하나로 읽는다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrbNode {
    pub addrs: Vec<String>,
}

impl OrbNode {
    pub fn new<S: Into<String>>(addrs: impl IntoIterator<Item = S>) -> Self {
        Self {
            addrs: addrs.into_iter().map(Into::into).collect(),
        }
    }

    /// 링크 하나인 노드.
    pub fn single(addr: impl Into<String>) -> Self {
        Self {
            addrs: vec![addr.into()],
        }
    }

    /// 첫 링크. 이 계획 전의 "그 노드의 주소" 자리다. 링크가 없으면 `""`.
    pub fn addr(&self) -> &str {
        self.addrs.first().map_or("", String::as_str)
    }
}

impl fmt::Display for OrbNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.addrs.join(","))
    }
}

impl Serialize for OrbNode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let many = self.addrs.len() > 1;
        let mut st = serializer.serialize_struct("OrbNode", if many { 2 } else { 1 })?;
        st.serialize_field("addr", self.addr())?;
        if many {
            st.serialize_field("addrs", &self.addrs)?;
        }
        st.end()
    }
}

impl<'de> Deserialize<'de> for OrbNode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(default)]
            addr: String,
            #[serde(default)]
            addrs: Vec<String>,
        }
        let w = Wire::deserialize(deserializer)?;
        if !w.addrs.is_empty() {
            return Ok(Self { addrs: w.addrs });
        }
        // 빈 `addr`는 링크 없음(`Default`)으로 읽어 쓰고 읽기가 같은 값이 되게 한다.
        if w.addr.is_empty() {
            return Ok(Self::default());
        }
        Ok(Self::single(w.addr))
    }
}

openraft::declare_raft_types!(
    /// Orbivisor의 openraft 타입 설정.
    pub TypeConfig:
        D = Command,
        R = Response,
        NodeId = NodeId,
        Node = OrbNode,
);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn node_id_is_a_plain_uuid_string() {
        let id = NodeId::from(7);
        assert_eq!(id.to_string(), "00000000-0000-0000-0000-000000000007");
        assert_eq!(serde_json::to_value(id).unwrap(), json!(id.to_string()));
    }

    /// Raft 로그에 남는 형식이다. 바뀌면 이미 기록된 로그를 읽지 못한다.
    #[test]
    fn command_storage_format_is_stable() {
        let id = Uuid::from_u128(1);
        let cmd = Command::Delete {
            kind: Kind::StoragePool,
            id,
            expected_revision: Some(3),
        };
        let value = serde_json::to_value(&cmd).unwrap();
        assert_eq!(
            value,
            json!({
                "op": "delete",
                "kind": "storage-pool",
                "id": id.to_string(),
                "expected_revision": 3
            })
        );
        assert_eq!(serde_json::from_value::<Command>(value).unwrap(), cmd);
    }

    #[test]
    fn create_and_update_spec_storage_format_is_stable() {
        let id = Uuid::from_u128(1);
        let cmd = Command::Create {
            kind: Kind::Volume,
            resource: Resource {
                id,
                name: "disk-a".into(),
                revision: 0,
                labels: BTreeMap::from([("tier".into(), "gold".into())]),
                spec: json!({"size_bytes": 1}),
                status: json!(null),
            },
        };
        let value = serde_json::to_value(&cmd).unwrap();
        assert_eq!(
            value,
            json!({
                "op": "create",
                "kind": "volume",
                "resource": {
                    "id": id.to_string(),
                    "name": "disk-a",
                    "revision": 0,
                    "labels": {"tier": "gold"},
                    "spec": {"size_bytes": 1},
                    "status": null
                }
            })
        );
        assert_eq!(serde_json::from_value::<Command>(value).unwrap(), cmd);

        let cmd = Command::UpdateSpec {
            kind: Kind::Vm,
            id,
            expected_revision: None,
            labels: BTreeMap::new(),
            spec: json!({"cpus": 2}),
        };
        let value = serde_json::to_value(&cmd).unwrap();
        assert_eq!(
            value,
            json!({
                "op": "update-spec",
                "kind": "vm",
                "id": id.to_string(),
                "expected_revision": null,
                "labels": {},
                "spec": {"cpus": 2}
            })
        );
        assert_eq!(serde_json::from_value::<Command>(value).unwrap(), cmd);
    }

    /// 노드 값은 저장 형식이다. 링크 하나는 `BasicNode`와 같고 옛 형식도 읽는다(계획 49).
    #[test]
    fn orb_node_storage_format() {
        let old: OrbNode = serde_json::from_value(json!({"addr": "a:8007"})).unwrap();
        assert_eq!(old, OrbNode::single("a:8007"));
        assert_eq!(old.addr(), "a:8007");
        assert_eq!(
            serde_json::to_string(&OrbNode::single("a:8007")).unwrap(),
            r#"{"addr":"a:8007"}"#
        );

        let two = OrbNode::new(["a", "b"]);
        let text = serde_json::to_string(&two).unwrap();
        assert_eq!(text, r#"{"addr":"a","addrs":["a","b"]}"#);
        assert_eq!(serde_json::from_str::<OrbNode>(&text).unwrap(), two);
        assert_eq!(two.to_string(), "a,b");
        // 옛 노드(openraft `BasicNode`)는 첫 링크 하나로 읽는다.
        let basic: openraft::BasicNode = serde_json::from_str(&text).unwrap();
        assert_eq!(basic.addr, "a");

        let empty: OrbNode = serde_json::from_value(json!({"addr": "a", "addrs": []})).unwrap();
        assert_eq!(empty, OrbNode::single("a"));
        assert_eq!(OrbNode::default().addr(), "");
        let none = serde_json::to_string(&OrbNode::default()).unwrap();
        assert_eq!(
            serde_json::from_str::<OrbNode>(&none).unwrap(),
            OrbNode::default()
        );
    }

    /// 계획 48(ebb8f75)까지 `BasicNode`로 쓴 멤버십 로그 항목·`StoredMembership`·스냅샷 메타를
    /// 새 노드 타입으로 읽는다.
    #[test]
    fn basic_node_membership_formats_still_read() {
        let n1 = NodeId::from(1);
        let n2 = NodeId::from(2);
        let want = BTreeMap::from([
            (n1, OrbNode::single("10.0.0.1:8007")),
            (n2, OrbNode::single("10.0.0.2:8007")),
        ]);
        let nodes_of = |m: &openraft::Membership<NodeId, OrbNode>| {
            m.nodes()
                .map(|(id, n)| (*id, n.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let membership = r#"{"configs":[["00000000-0000-0000-0000-000000000001"]],"nodes":{"00000000-0000-0000-0000-000000000001":{"addr":"10.0.0.1:8007"},"00000000-0000-0000-0000-000000000002":{"addr":"10.0.0.2:8007"}}}"#;
        let log_id = r#"{"leader_id":{"term":3,"node_id":"00000000-0000-0000-0000-000000000001"},"index":7}"#;

        let entry_text =
            format!(r#"{{"log_id":{log_id},"payload":{{"Membership":{membership}}}}}"#);
        let entry: openraft::Entry<TypeConfig> = serde_json::from_str(&entry_text).unwrap();
        assert_eq!(entry.log_id.index, 7);
        let openraft::EntryPayload::Membership(m) = &entry.payload else {
            panic!("not a membership entry: {entry:?}");
        };
        assert_eq!(nodes_of(m), want);
        // 링크 하나는 쓴 바이트도 같다.
        assert_eq!(serde_json::to_string(&entry).unwrap(), entry_text);

        let stored = format!(r#"{{"log_id":{log_id},"membership":{membership}}}"#);
        let stored: openraft::StoredMembership<NodeId, OrbNode> =
            serde_json::from_str(&stored).unwrap();
        assert_eq!(nodes_of(stored.membership()), want);

        let meta = format!(
            r#"{{"last_log_id":{log_id},"last_membership":{{"log_id":{log_id},"membership":{membership}}},"snapshot_id":"7-abc"}}"#
        );
        let meta: openraft::SnapshotMeta<NodeId, OrbNode> = serde_json::from_str(&meta).unwrap();
        assert_eq!(meta.snapshot_id, "7-abc");
        assert_eq!(nodes_of(meta.last_membership.membership()), want);
    }

    /// 확인하지 않는 status 쓰기는 예전 형식 그대로다. 확인하는 쓰기는 새 명령이다.
    #[test]
    fn update_status_storage_format_is_stable() {
        let id = Uuid::from_u128(1);
        let old = json!({
            "op": "update-status",
            "kind": "vm",
            "id": id.to_string(),
            "status": {"phase": "running"}
        });
        let cmd = Command::UpdateStatus {
            kind: Kind::Vm,
            id,
            status: json!({"phase": "running"}),
        };
        assert_eq!(serde_json::to_value(&cmd).unwrap(), old);
        assert_eq!(serde_json::from_value::<Command>(old).unwrap(), cmd);

        let cmd = Command::UpdateStatusIf {
            kind: Kind::Vm,
            id,
            expected_revision: 7,
            status: json!(null),
        };
        let value = serde_json::to_value(&cmd).unwrap();
        assert_eq!(
            value,
            json!({
                "op": "update-status-if",
                "kind": "vm",
                "id": id.to_string(),
                "expected_revision": 7,
                "status": null
            })
        );
        assert_eq!(serde_json::from_value::<Command>(value).unwrap(), cmd);
    }

    /// 노드 사이로 오가는 형식이다. 리스 갱신과 그 거부.
    #[test]
    fn lease_wire_format_is_stable() {
        let node = NodeId::from(2);
        let req = LeaderRequest::RenewLease {
            node,
            checks: vec![],
            load: None,
        };
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(
            value,
            json!({"op": "renew-lease", "node": node.to_string()})
        );
        assert_eq!(serde_json::from_value::<LeaderRequest>(value).unwrap(), req);

        let r = Rejection::Fenced { node };
        let value = serde_json::to_value(&r).unwrap();
        assert_eq!(value, json!({"reason": "fenced", "node": node.to_string()}));
        assert_eq!(serde_json::from_value::<Rejection>(value).unwrap(), r);
    }

    /// 노드 사이로 오가는 형식이다. 폴더 검사의 거부(계획 62).
    #[test]
    fn folder_rejection_wire_format_is_stable() {
        let (id, parent) = (Uuid::from_u128(1), Uuid::from_u128(2));
        for (r, want) in [
            (
                Rejection::FolderCycle { id, parent },
                json!({"reason": "folder-cycle", "id": id, "parent": parent}),
            ),
            (
                Rejection::FolderTooDeep { id, depth: 17 },
                json!({"reason": "folder-too-deep", "id": id, "depth": 17}),
            ),
            (
                Rejection::FolderNotEmpty { id },
                json!({"reason": "folder-not-empty", "id": id}),
            ),
            (
                Rejection::QuotaExceeded {
                    folder: id,
                    dimension: QuotaDimension::MemoryMib,
                    limit: 1024,
                    used: 2048,
                },
                json!({"reason": "quota-exceeded", "folder": id, "dimension": "memory_mib",
                       "limit": 1024, "used": 2048}),
            ),
            (
                Rejection::HostResourcesExceeded {
                    node: parent,
                    resource: HostResource::Hugepages1G,
                    limit: 4096,
                    used: 5120,
                },
                json!({"reason": "host-resources-exceeded", "node": parent,
                       "resource": "hugepages_1g", "limit": 4096, "used": 5120}),
            ),
        ] {
            let value = serde_json::to_value(&r).unwrap();
            assert_eq!(value, want);
            assert_eq!(serde_json::from_value::<Rejection>(value).unwrap(), r);
        }
    }

    /// 노드 사이로 오가는 형식이다. 검사 결과를 실은 리스 갱신: 결과가 있으면 `checks`를 더하고, 옛 노드의 갱신
    /// (필드 없음)은 결과 없음으로 읽는다.
    #[test]
    fn lease_with_checks_wire_format_is_stable() {
        use orbivisor_types::ha_check::CheckState;
        let node = NodeId::from(2);
        let req = LeaderRequest::RenewLease {
            node,
            checks: vec![
                CheckReport::new("stor", CheckState::Ok, None, None),
                CheckReport::new(
                    "vmnet",
                    CheckState::Failing,
                    Some("no carrier".into()),
                    Some(5),
                ),
            ],
            load: None,
        };
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(
            value,
            json!({"op": "renew-lease", "node": node.to_string(), "checks": [
                {"name": "stor", "state": "ok"},
                {"name": "vmnet", "state": "failing", "error": "no carrier", "since": 5}
            ]})
        );
        assert_eq!(serde_json::from_value::<LeaderRequest>(value).unwrap(), req);
        let old = json!({"op": "renew-lease", "node": node.to_string()});
        assert_eq!(
            serde_json::from_value::<LeaderRequest>(old).unwrap(),
            LeaderRequest::RenewLease {
                node,
                checks: vec![],
                load: None,
            }
        );
    }

    /// 노드 사이로 오가는 형식이다. 부하 요약을 실은 리스 갱신: 요약이 있으면 `load`를 더하고, 옛 노드의 갱신
    /// (필드 없음)은 요약 없음으로 읽는다.
    #[test]
    fn lease_with_load_wire_format_is_stable() {
        use orbivisor_types::placement::VmLoad;
        let node = NodeId::from(2);
        let vm = Uuid::from_u128(9);
        let req = LeaderRequest::RenewLease {
            node,
            checks: vec![],
            load: Some(LoadSummary {
                cpu1: Some(120),
                cpu5: Some(80),
                mem: Some(2048),
                vms: vec![VmLoad {
                    id: vm,
                    cpu: Some(450),
                    mem: Some(1024),
                }],
            }),
        };
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(
            value,
            json!({"op": "renew-lease", "node": node.to_string(), "load": {
                "cpu1": 120, "cpu5": 80, "mem": 2048,
                "vms": [{"id": vm.to_string(), "cpu": 450, "mem": 1024}]
            }})
        );
        assert_eq!(serde_json::from_value::<LeaderRequest>(value).unwrap(), req);
        let old = json!({"op": "renew-lease", "node": node.to_string()});
        assert!(matches!(
            serde_json::from_value::<LeaderRequest>(old).unwrap(),
            LeaderRequest::RenewLease { load: None, .. }
        ));
    }

    /// 노드 사이로 오가는 형식이다. learner 더하기: 링크가 하나면 옛 형식 그대로, 여럿이면 `addrs`를 더한다.
    #[test]
    fn add_learner_wire_format_is_stable() {
        let id = NodeId::from(4);
        let one = LeaderRequest::AddLearner {
            id,
            addr: "a:8007".into(),
            addrs: vec![],
        };
        let old = json!({"op": "add-learner", "id": id.to_string(), "addr": "a:8007"});
        assert_eq!(serde_json::to_value(&one).unwrap(), old);
        assert_eq!(serde_json::from_value::<LeaderRequest>(old).unwrap(), one);
        let two = LeaderRequest::AddLearner {
            id,
            addr: "a:8007".into(),
            addrs: vec!["a:8007".into(), "b:8007".into()],
        };
        let value = serde_json::to_value(&two).unwrap();
        assert_eq!(
            value,
            json!({"op": "add-learner", "id": id.to_string(), "addr": "a:8007",
                   "addrs": ["a:8007", "b:8007"]})
        );
        assert_eq!(serde_json::from_value::<LeaderRequest>(value).unwrap(), two);
    }

    /// 노드 사이로 오가는 형식이다. VIP 리스 갱신.
    #[test]
    fn vip_lease_wire_format_is_stable() {
        let node = NodeId::from(2);
        let req = LeaderRequest::RenewVip {
            node,
            vips: vec!["192.168.0.200".into()],
        };
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(
            value,
            json!({"op": "renew-vip", "node": node.to_string(), "vips": ["192.168.0.200"]})
        );
        assert_eq!(serde_json::from_value::<LeaderRequest>(value).unwrap(), req);
    }

    #[test]
    fn rejection_message_uses_wire_kind_name() {
        let r = Rejection::NotFound {
            kind: Kind::StoragePool,
            id: Uuid::from_u128(1),
        };
        assert_eq!(
            r.to_string(),
            "storage-pool 00000000-0000-0000-0000-000000000001 not found"
        );
    }

    /// 계획 73: 출처를 단 명령은 새 태그 `attributed`이고 안의 명령은 옛 형식 그대로다(옛 명령의 바이트는 바뀌지 않는다).
    #[test]
    fn attributed_storage_format() {
        use orbivisor_types::history::{Actor, ActorAuth, ChangeSource};
        let id = Uuid::from_u128(1);
        let inner = Command::Delete {
            kind: Kind::Vm,
            id,
            expected_revision: None,
        };
        let old = serde_json::to_value(&inner).unwrap();
        assert_eq!(
            old,
            json!({"op": "delete", "kind": "vm", "id": id.to_string(), "expected_revision": null})
        );
        let cmd = Command::Attributed {
            meta: ChangeMeta {
                at_ms: 7,
                actor: Actor {
                    user: Some("admin".into()),
                    user_id: None,
                    auth: ActorAuth::Session,
                    task: None,
                },
                source: ChangeSource::Web,
                ..ChangeMeta::default()
            },
            command: Box::new(inner.clone()),
        };
        let value = serde_json::to_value(&cmd).unwrap();
        assert_eq!(
            value,
            json!({"op": "attributed",
                   "meta": {"at_ms": 7, "actor": {"user": "admin", "auth": {"kind": "session"}},
                            "source": "web"},
                   "command": old})
        );
        assert_eq!(serde_json::from_value::<Command>(value).unwrap(), cmd);
        assert_eq!(cmd.inner(), &inner);
        assert_eq!(cmd.kind(), Some(Kind::Vm));
        assert!(cmd.changes_spec());
        let status = Command::UpdateStatus {
            kind: Kind::Task,
            id,
            status: json!(null),
        };
        assert!(!status.changes_spec());
        assert_eq!(status.kind(), Some(Kind::Task));
    }

    /// 계획 87-3: 사용 칸 명령은 새 태그 `meter`이고 리소스 종류가 없다. 리더 시각 `at_ms`가 없으면 0이다.
    #[test]
    fn meter_storage_format() {
        let node = Uuid::from_u128(2);
        let value = json!({"op": "meter", "node": node.to_string(), "hour": 5, "sent_at_ms": 9, "slots": []});
        let cmd: Command = serde_json::from_value(value).unwrap();
        assert_eq!(
            cmd,
            Command::Meter {
                node,
                hour: 5,
                sent_at_ms: 9,
                at_ms: 0,
                slots: Vec::new()
            }
        );
        assert_eq!(cmd.kind(), None);
        assert!(!cmd.changes_spec());
    }

    #[test]
    fn unknown_command_is_an_error_not_ignored() {
        let value = json!({"op": "rename", "kind": "vm"});
        assert!(serde_json::from_value::<Command>(value).is_err());
    }
}

/// 넘겨받기 판단(계획 142)에 쓰는 노드 하나의 Raft 자리([`crate::Cluster::failover_view`])
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailoverView {
    pub node: NodeId,
    /// 이 노드가 아는 리더(자기일 수 있다)
    pub leader: Option<NodeId>,
    pub voters: Vec<NodeId>,
    pub learners: Vec<NodeId>,
    /// 지금 임기
    pub term: u64,
    /// 선거를 꺼 두고 상대를 확인하는 중
    pub held: bool,
    /// 지금 멤버십이 든 로그 위치(옛 버전은 보내지 않는다). 돌아오는 노드가 리더의 멤버십까지 따라잡았는지 본다.
    #[serde(default)]
    pub membership: Option<u64>,
    /// 저장소를 옆으로 옮기고 돌아오는 중(선거 꺼짐, 리더가 될 수 없음). 옛 멤버십 스냅숏으로 잠깐 단독 투표 노드처럼
    /// 보여도 주 노드가 아니다.
    #[serde(default)]
    pub rejoining: bool,
}
