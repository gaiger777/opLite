//! 클러스터 자체의 정보와 노드 합류 토큰. 클러스터를 만들고 노드를 더할 때만 쓴다.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use uuid::Uuid;

use crate::ca::{CaRotation, CaStep, LockedCaKey, PastCa, SharedKey, SignedJoin};
use crate::cpu::Baseline;
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::vm::Arch;

/// 클러스터에 하나만 있다. 리소스 이름이 클러스터 이름이다.
pub type ClusterInfo = Resource<ClusterSpec, ClusterStatus>;
/// 노드 합류 토큰. 한 번 쓰면 지운다. 리소스 이름은 id 문자열이다.
pub type JoinToken = Resource<JoinTokenSpec, JoinTokenStatus>;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterSpec {
    /// 클러스터 CA 인증서(PEM)
    pub ca_cert_pem: String,
    /// CA 개인키(PEM, 평문). 어느 노드든 합류 요청에 서명할 수 있게 복제한다. API로 내보내지 않는다. 계획 171부터 새
    /// 클러스터와 CA를 교체한 클러스터에는 없고(빈 글자) [`Self::ca_key_locked`]가 있다.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ca_key_pem: String,
    /// 복구 코드로 잠근 CA 개인 키(계획 171). 이 칸부터 `ca_history`까지는 모든 노드가 기능 `ca-lock`을 알릴 때만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_key_locked: Option<LockedCaKey>,
    /// 노드들이 함께 쓰는 HMAC 비밀([`Self::shared_secret`]). 없으면 옛 방식대로 CA 키에서 뽑는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_key: Option<SharedKey>,
    /// 굳힌 클러스터 id(`sha256:<16진수>` — 처음 CA의 지문). 없으면 지금 CA의 지문이다. 라이선스·백업 저장소의 주인·DR이
    /// 이것을 쓰므로 CA를 교체해도 그대로다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// 굳힌 클러스터 태그(VXLAN 장치·OVN 행의 주인 표시). 없으면 지금 CA 지문의 앞 12자다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// 교체해서 더 믿지 않는 CA들. 그때의 감사 줄을 확인할 때만 쓴다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ca_history: Vec<PastCa>,
    /// 도는 CA 교체
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_rotation: Option<CaRotation>,
    /// OVN 전용 CA(계획 79 리뷰 2). OVN(중앙 OVSDB·ovn-controller)의 인증서는 이 CA로만 내고 OVN은 이 CA만 믿는다 — 노드 간
    /// 통신·QEMU 마이그레이션·NBD는 클러스터 CA만 믿으므로 OVS 사용자가 읽는 OVN 키로는 그쪽에 붙지도, 그쪽인 척하지도 못한다.
    /// 모든 노드가 기능 `ovn-ca`를 알리면 리더가 한 번 만든다(옛 노드는 이 칸을 풀지 못한다). 없으면 아직 만들지 않았다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ovn_ca: Option<OvnCa>,
    /// 복구 보류(계획 143-3): `orbivisord restore-state`가 백업에서 되살린 클러스터다. 켜져 있는 동안 HA 다시 켜기·자동
    /// 시작·자동 배치·예약 작업을 하지 않는다 — 관리자가 확인(`restore-confirm`)하면 지운다. 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_hold: Option<RestoreHold>,
    /// 저장된 비밀을 잠그는 키의 id들(계획 172). 없으면 잠그지 않는 클러스터다. 위트니스까지 모든 노드가 기능
    /// `sealed-secrets`를 알릴 때만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<SecretKeys>,
    /// 바꾼 클러스터 이름(계획 174). 리소스 이름은 만들 때 그대로 남는다 — 쿠버네티스 CSI의 region과 CA의 이름이 그것이다.
    /// 없으면 리소스 이름을 보인다. 위트니스까지 모든 노드가 기능 `cluster-rename`을 알릴 때만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

impl ClusterInfo {
    /// 사람에게 보이는 클러스터 이름
    pub fn shown_name(&self) -> &str {
        self.spec.display_name.as_deref().unwrap_or(&self.name)
    }
}

/// 저장된 비밀을 잠그는 키의 id들. 키 자체는 노드의 키 고리(`{data_dir}/keys`)에만 있다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretKeys {
    /// 새로 쓰는 비밀을 잠그는 키. 없으면 아직 켜는 중이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// 노드들이 나눠 갖는 중인 키. 모두 가지면 `current`가 된다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// 물러난 키(id → 물러난 때, unix 초). 이 키로 잠근 기록이 없어지면 지운다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub retired: BTreeMap<String, u64>,
    /// 다 물러난 키: 어느 기록도 쓰지 않는다. 노드마다 이 키의 파일을 지운다(오래 꺼져 있던 노드도 돌아와서). 디스크 키와 같은
    /// 폴더에 있으므로 여기 적힌 것만 지운다.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub dropped: BTreeSet<String>,
}

impl ClusterSpec {
    /// 지금 노드 인증서를 내는 CA와 그 잠근 키: 교체에서 인증서를 바꾸는 동안은 새 CA다.
    pub fn issuing_ca(&self) -> (&str, Option<&LockedCaKey>) {
        match &self.ca_rotation {
            Some(r) if r.step == CaStep::Reissue => (&r.new_ca_pem, Some(&r.new_key)),
            _ => (&self.ca_cert_pem, self.ca_key_locked.as_ref()),
        }
    }

    /// 노드들이 함께 쓰는 HMAC 키의 재료. 공용 비밀이 없는 클러스터는 CA 키다(계획 171 전과 같은 값). 둘 다 없으면 None —
    /// 부르는 쪽은 빈 비밀로 서명하지 말고 실패해야 한다.
    pub fn shared_secret(&self) -> Option<&[u8]> {
        let secret = match &self.shared_key {
            Some(key) => key.as_str(),
            None => self.ca_key_pem.as_str(),
        };
        (!secret.is_empty()).then_some(secret.as_bytes())
    }
}

/// 복구 보류의 내용: 무엇을 언제 되살렸나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RestoreHold {
    /// 복구한 상태 백업 파일(이름 또는 S3 키)
    pub file: String,
    /// 백업을 만든 때(unix 초, 파일 머리)
    pub created_at: u64,
    /// 복구한 때(unix 초)
    pub restored_at: u64,
    /// `--as`로 새 하드웨어가 맡은 노드 이름(그 노드의 펜싱·PDU 설정을 확인해야 한다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub as_node: Option<String>,
    /// 리더가 감사 `cluster.restore`를 남겼다(한 번만 남기려고)
    #[serde(default, skip_serializing_if = "is_false")]
    pub audited: bool,
    /// 보류 중 관리자가 손으로 켠 VM(이 VM만 노드가 켠다 — 나머지는 확인 뒤)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub started: Vec<Uuid>,
    /// 되살린 상태에서는 다른 노드에 배정됐는데 실제로는 이 노드에서 도는 VM(VM id → 도는 노드 id) — 백업 뒤 옮긴 VM. 노드가
    /// 적는다(기능 `restore-running-on`). 보류 중 손으로 켜지 못하고(`started`와 겹치지 않음), 확인하면 그 노드에 켜진 채 배정한다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub running_on: BTreeMap<Uuid, Uuid>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// OVN 전용 CA 인증서와 키(PEM). 키는 클러스터 CA 키처럼 복제하고 내보내지 않는다.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OvnCa {
    pub cert_pem: String,
    pub key_pem: String,
}

impl fmt::Debug for OvnCa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OvnCa")
            .field("cert_pem", &self.cert_pem)
            .field("key_pem", &"<redacted>")
            .finish()
    }
}

/// 로그에 개인키가 찍히지 않게 한다.
impl fmt::Debug for ClusterSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClusterSpec")
            .field("ca_cert_pem", &self.ca_cert_pem)
            .field("ca_key_pem", &"<redacted>")
            .field("ca_key_locked", &self.ca_key_locked)
            .field("shared_key", &self.shared_key)
            .field("identity", &self.identity)
            .field("tag", &self.tag)
            .field("ca_history", &self.ca_history)
            .field("ca_rotation", &self.ca_rotation)
            .field("ovn_ca", &self.ovn_ca)
            .field("restore_hold", &self.restore_hold)
            .field("secrets", &self.secrets)
            .finish()
    }
}

impl ResourceSpec for ClusterSpec {
    const KIND: Kind = Kind::Cluster;
    type Status = ClusterStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ClusterStatus {
    /// Raft 밖에서 투표 멤버 하나를 따르는 관찰 노드(노드 id → 클러스터 주소). 리더의 `VoterKeeper`만 쓴다.
    /// 옛 노드는 모르는 필드를 무시한다.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub observers: BTreeMap<Uuid, String>,
    /// 링크가 둘 이상인 관찰 노드의 클러스터 링크(앞이 우선, 첫 것이 `observers`의 값). 없는 관찰 노드는
    /// `observers`의 주소 하나다. 옛 노드는 모르는 필드를 무시하고 첫 링크만 쓴다.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub observer_links: BTreeMap<Uuid, Vec<String>>,
    /// 아키텍처마다 클러스터 CPU 기준(계획 63). 리더가 노드·카탈로그·설정이 바뀌면 다시 셈해 달라졌을 때만 쓴다.
    /// `cluster` 모델 VM이 켤 때 읽는다. 옛 노드는 모르는 필드를 무시한다.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub cpu_baselines: BTreeMap<Arch, Baseline>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinTokenSpec {
    /// 비밀 값의 SHA-256 (16진수). `signed`가 있으면 비밀이 아니라 확인 값의 해시다 — 비밀은 서버에 오지 않는다.
    pub secret_hash: String,
    /// 만료 시각(유닉스 초)
    pub expires_at: u64,
    /// CA 키를 잠근 클러스터의 토큰(기능 `ca-lock`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<SignedJoin>,
}

impl ResourceSpec for JoinTokenSpec {
    const KIND: Kind = Kind::JoinToken;
    type Status = JoinTokenStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct JoinTokenStatus {}

#[cfg(test)]
mod tests {
    use super::*;

    /// 관찰 노드가 없으면 옛 모양(`{}`) 그대로 쓰고, 옛 모양도 읽는다.
    #[test]
    fn observers_are_optional_in_the_status() {
        assert_eq!(
            serde_json::to_string(&ClusterStatus::default()).unwrap(),
            "{}"
        );
        assert_eq!(
            serde_json::from_str::<ClusterStatus>("{}").unwrap(),
            ClusterStatus::default()
        );
        let id = Uuid::from_u128(7);
        let mut status = ClusterStatus {
            observers: BTreeMap::from([(id, "node-7:8007".to_string())]),
            ..ClusterStatus::default()
        };
        let json = serde_json::to_string(&status).unwrap();
        assert!(!json.contains("observer_links"), "{json}");
        assert_eq!(
            serde_json::from_str::<ClusterStatus>(&json).unwrap(),
            status
        );
        // 링크가 둘 이상인 관찰 노드만 링크 목록을 더 쓴다.
        status.observer_links = BTreeMap::from([(
            id,
            vec!["node-7:8007".to_string(), "node-7b:8007".to_string()],
        )]);
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(
            serde_json::from_str::<ClusterStatus>(&json).unwrap(),
            status
        );
    }

    #[test]
    fn debug_hides_the_ca_key() {
        let spec = ClusterSpec {
            ca_cert_pem: "CERT".into(),
            ca_key_pem: "SECRET-KEY".into(),
            ovn_ca: Some(OvnCa {
                cert_pem: "OVN-CERT".into(),
                key_pem: "OVN-SECRET".into(),
            }),
            ..Default::default()
        };
        let shown = format!("{spec:?}");
        assert!(shown.contains("CERT") && shown.contains("OVN-CERT"));
        assert!(!shown.contains("SECRET-KEY") && !shown.contains("OVN-SECRET"));
        // 옛 모양(OVN CA 없음)은 그대로 읽히고 그대로 쓰인다.
        let old = r#"{"ca_cert_pem":"C","ca_key_pem":"K"}"#;
        let parsed: ClusterSpec = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.ovn_ca, None);
        assert_eq!(serde_json::to_string(&parsed).unwrap(), old);
    }

    /// 계획 171의 칸은 없으면 쓰지 않고, 잠근 클러스터에는 평문 키 칸이 없다. Debug에 공용 비밀이 찍히지 않는다.
    #[test]
    fn locked_clusters_round_trip_without_a_plain_key() {
        let spec = ClusterSpec {
            ca_cert_pem: "C".into(),
            ca_key_locked: Some(LockedCaKey {
                nonce: "bm9uY2U=".into(),
                sealed: "c2VhbGVk".into(),
            }),
            shared_key: Some(SharedKey::new("SHARED-SECRET")),
            identity: Some("sha256:aa".into()),
            tag: Some("aa".into()),
            ca_history: vec![PastCa {
                cert_pem: "OLD".into(),
                node_certs: vec!["sha256:bb".into()],
                until: 7,
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&spec).unwrap();
        assert!(!json.contains("ca_key_pem"), "{json}");
        assert_eq!(serde_json::from_str::<ClusterSpec>(&json).unwrap(), spec);
        assert!(!format!("{spec:?}").contains("SHARED-SECRET"));
    }

    /// 공용 비밀이 없으면 CA 키(옛 값 그대로), 있으면 그것, 둘 다 없으면 없음
    #[test]
    fn the_shared_secret_falls_back_to_the_ca_key() {
        let mut spec: ClusterSpec =
            serde_json::from_str(r#"{"ca_cert_pem":"C","ca_key_pem":"K"}"#).unwrap();
        assert_eq!(spec.shared_secret(), Some(b"K".as_slice()));
        spec.shared_key = Some(SharedKey::new("S"));
        assert_eq!(spec.shared_secret(), Some(b"S".as_slice()));
        spec.shared_key = None;
        spec.ca_key_pem = String::new();
        assert_eq!(spec.shared_secret(), None);
    }

    /// 복구 보류는 없으면 쓰지 않고, 있으면 그대로 오간다.
    #[test]
    fn restore_hold_round_trips_and_is_optional() {
        let old = r#"{"ca_cert_pem":"C","ca_key_pem":"K"}"#;
        let mut spec: ClusterSpec = serde_json::from_str(old).unwrap();
        assert_eq!(spec.restore_hold, None);
        spec.restore_hold = Some(RestoreHold {
            file: "20261222T023000Z.osb".into(),
            created_at: 1,
            restored_at: 2,
            as_node: Some("node-a".into()),
            audited: true,
            started: vec![Uuid::from_u128(1)],
            running_on: BTreeMap::from([(Uuid::from_u128(2), Uuid::from_u128(3))]),
        });
        let json = serde_json::to_string(&spec).unwrap();
        assert!(json.contains("restore_hold"), "{json}");
        assert_eq!(serde_json::from_str::<ClusterSpec>(&json).unwrap(), spec);
    }
}
