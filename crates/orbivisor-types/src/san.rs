//! SAN 훑어보기와 공유 볼륨 그룹 만들기(계획 181)의 자료형

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::node::{FcPath, FcPort};
use crate::storage::{IscsiTarget, NvmeTarget};

/// 배열이 준 이름(WWID·제품 이름·볼륨 그룹 이름)의 최대 길이
pub const MAX_SAN_TEXT: usize = 128;

/// 배열이 준 글에서 제어 문자를 빼고 [`MAX_SAN_TEXT`]자로 자른다.
pub fn clean_text(text: &str) -> String {
    text.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_SAN_TEXT)
        .collect()
}

/// sysfs의 WWN(`0x5001438000000001`)을 `50:01:43:80:00:00:00:01` 꼴로. 16진수 16자가 아니면 없다.
pub fn wwn(raw: &str) -> Option<String> {
    let hex = raw.strip_prefix("0x").unwrap_or(raw);
    if hex.len() != 16 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let hex = hex.to_ascii_lowercase();
    let pairs: Vec<&str> = (0..16).step_by(2).map(|i| &hex[i..i + 2]).collect();
    Some(pairs.join(":"))
}

/// 붙을 배열. 둘 다 없으면 이미 보이는 LUN만 본다(FC 등).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SanAccess {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iscsi: Option<IscsiTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nvme: Option<NvmeTarget>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// 한 노드에서 본 LUN 하나(경로가 여럿이어도 하나)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SanLun {
    /// 배열이 매긴 고유 이름(`naa.…`, `eui.…`, `uuid.…`). 어느 노드에서나 같다.
    pub wwid: String,
    pub size_bytes: u64,
    /// 제조사와 제품 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub product: Option<String>,
    /// 이 노드에서 LUN으로 가는 경로 수
    pub paths: u32,
    /// FC로 보인다(계획 189). 아니면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub fc: bool,
    /// 배열에서 LUN을 키워 공유 볼륨 그룹이 더 쓸 수 있는 크기(계획 189 — `grow`). 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub growable_bytes: u64,
    pub content: LunContent,
}

/// LUN에 담긴 것
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LunContent {
    /// 아무 서명도 자료도 보이지 않는다. 볼륨 그룹을 만들 수 있다.
    Empty,
    /// 공유 볼륨 그룹(lvmlockd). 새로 만들지 않고 이 이름으로 풀을 만든다.
    SharedVg { name: String, uuid: String },
    /// 다른 것이 담겨 있다(또는 읽지 못했다). Orbivisor는 이런 LUN을 지우지 않는다.
    Other { what: String },
}

/// 한 노드가 훑어본 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanNodeScan {
    /// 배열의 허용 목록에 넣을 이 노드의 이름(iSCSI 이니시에이터 이름이나 호스트 NQN)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initiator: Option<String>,
    /// 붙지 못한 까닭. 그래도 이미 보이는 LUN은 `luns`에 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub luns: Vec<SanLun>,
    /// 이 노드의 FC HBA 포트(계획 189)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fc: Vec<FcPort>,
}

/// 볼륨 그룹을 늘리기 전에 노드마다 하는 일(계획 189). LUN에는 아무것도 쓰지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SanVgStep {
    /// 볼륨 그룹 `uuid`가 있는 LUN의 크기를 배열에서 다시 읽는다. 보이는 LUN이 없으면 빈 목록이다.
    Resize { uuid: String },
    /// 볼륨 그룹 `uuid`에 더할 LUN `wwid`가 비어 있는지 보고 이 노드의 LVM이 그 장치를 보게 한다. 풀이 스스로 붙는 타깃(IQN이나 NQN)이
    /// `target`이면 그 타깃의 LUN이어야 한다.
    Offer {
        wwid: String,
        uuid: String,
        target: Option<String>,
    },
}

/// 노드가 본 LUN의 크기
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanLunSize {
    pub wwid: String,
    pub size_bytes: u64,
}

/// 정상으로 받아들일 끊긴 FC 경로
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SanFcPath {
    /// 노드의 포트(WWPN)
    pub port: String,
    /// 배열의 포트(WWPN)
    pub target: String,
}

impl SanFcPath {
    pub fn is(&self, path: &FcPath) -> bool {
        self.port == path.port && self.target == path.target
    }
}

/// 끊긴 FC 경로를 받아들인 결과(`POST /san/volume-groups/{pool}/accept-paths`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SanAcceptedPaths {
    /// 끊긴 경로가 있던 노드(이름 순)
    pub nodes: Vec<SanAcceptedNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SanAcceptedNode {
    pub id: Uuid,
    pub name: String,
    /// 받아들인 경로
    pub paths: Vec<SanFcPath>,
    /// 받아들이지 못한 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 훑어보기 응답(`POST /san/scan`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SanScan {
    /// 이름(WWID) 순
    pub luns: Vec<SanScanLun>,
    /// 훑어본 노드(이름 순)
    pub nodes: Vec<SanScanNode>,
}

/// 여러 노드에서 본 LUN 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SanScanLun {
    #[serde(flatten)]
    pub lun: SanLun,
    /// 이 LUN이 보이는 노드
    pub nodes: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SanScanNode {
    pub id: Uuid,
    pub name: String,
    /// 배열의 허용 목록에 넣을 이름(iSCSI 이니시에이터 이름이나 호스트 NQN)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub initiator: Option<String>,
    /// 붙거나 훑어보지 못한 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// 공유 볼륨 그룹의 잠금 준비가 되었는지(`san-prepare`)
    pub locking: bool,
    /// FC HBA 포트(계획 189). 배열의 허용 목록에는 이 포트들의 WWPN을 넣는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub fc: Vec<FcPort>,
}

/// 노드마다의 결과를 LUN 하나에 한 줄로 모은다. 노드마다 담긴 것이 다르게 보이면(막 만든 볼륨 그룹을 아직 못 읽은 노드) 빈 것보다
/// 담긴 것을 믿는다.
pub fn merge_luns(scans: &[(Uuid, Vec<SanLun>)]) -> Vec<SanScanLun> {
    let mut all: std::collections::BTreeMap<String, SanScanLun> = Default::default();
    for (node, luns) in scans {
        for lun in luns {
            let seen = all.entry(lun.wwid.clone()).or_insert_with(|| SanScanLun {
                lun: lun.clone(),
                nodes: Vec::new(),
            });
            seen.nodes.push(*node);
            seen.lun.paths = seen.lun.paths.min(lun.paths);
            seen.lun.fc |= lun.fc;
            seen.lun.growable_bytes = seen.lun.growable_bytes.max(lun.growable_bytes);
            if seen.lun.content == LunContent::Empty {
                seen.lun.content = lun.content.clone();
            }
        }
    }
    all.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lun(wwid: &str, paths: u32, content: LunContent) -> SanLun {
        SanLun {
            wwid: wwid.into(),
            size_bytes: 1 << 40,
            product: None,
            paths,
            fc: false,
            growable_bytes: 0,
            content,
        }
    }

    #[test]
    fn text_from_the_array_is_cleaned() {
        assert_eq!(clean_text("  LIO-ORG\u{1b}[31m disk\n"), "LIO-ORG[31m disk");
        assert_eq!(clean_text(&"가".repeat(500)).chars().count(), MAX_SAN_TEXT);
    }

    #[test]
    fn only_a_wwn_becomes_a_wwn() {
        let shown = Some("50:01:43:80:0a:bc:de:f1".to_string());
        assert_eq!(wwn("0x500143800abcdef1"), shown);
        assert_eq!(wwn("500143800ABCDEF1"), shown);
        for bad in [
            "",
            "0x",
            "0x500143800abcdef",
            "0x500143800abcdef12",
            "0x500143800abcdeg1",
            "가나다라마1",
        ] {
            assert_eq!(wwn(bad), None, "{bad}");
        }
    }

    #[test]
    fn luns_seen_by_several_nodes_become_one() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let vg = LunContent::SharedVg {
            name: "san".into(),
            uuid: "u".into(),
        };
        let merged = merge_luns(&[
            (
                a,
                vec![
                    lun("naa.2", 2, LunContent::Empty),
                    lun("naa.1", 1, LunContent::Empty),
                ],
            ),
            (b, vec![lun("naa.2", 1, vg.clone())]),
        ]);
        let got: Vec<_> = merged
            .iter()
            .map(|l| (&*l.lun.wwid, l.lun.paths, &l.lun.content, l.nodes.clone()))
            .collect();
        // 한 노드라도 담긴 것을 보았으면 빈 LUN으로 보이지 않는다.
        assert_eq!(
            got,
            [
                ("naa.1", 1, &LunContent::Empty, vec![a]),
                ("naa.2", 1, &vg, vec![a, b])
            ]
        );
    }
}
