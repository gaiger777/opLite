//! 취약점 권고 파일(계획 143-5b): 릴리스 과정이 손으로 쓰고 Ed25519로 서명한 `advisories.json`을 가져와(서명을 확인한 뒤에만)
//! 리소스 `advisories/default`에 두고, 노드가 알린 구성 요소 판(`NodeStatus.components`, 143-5a)과 맞춰 본다.
//!
//! 서명은 도구 ISO의 `SHA256SUMS.sig`와 같은 꼴이다: 파일 바이트 그대로의 Ed25519 서명 64바이트(`openssl pkeyutl -sign -rawin`),
//! 키는 릴리스 빌드가 `ORBIVISOR_TOOLS_PUBKEY`로 박는 공개 키(`orbivisor-agent`의 `sign.rs`와 같은 값 — 에이전트는 C 의존성을
//! 들이지 않으므로 여기서는 이미 있는 `ring`으로 확인한다).
//!
//! 범위(`affected`)는 쉼표로 이은 조건(`<9.2.3`, `>=9.0.0,<9.2.3`, `=9.1.0`)이다. 판은 앞 `v`를 빼고 처음 `a.b.c`(또는 `a.b`)만
//! 읽는다(꼬리는 무시 — `6.12.0-55.el10`, `9.2.0 (qemu-9.2.0-3.el10)`). 읽지 못하는 노드 판은 대조하지 않는다.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::node::Node;
use crate::resource::{Kind, Resource, ResourceSpec};

/// 권고 리소스의 이름(하나뿐)
pub const ADVISORIES_NAME: &str = "default";
/// 권고 파일 크기 상한(1 MiB)
pub const MAX_BYTES: usize = 1 << 20;
/// 권고 항목 수 상한
pub const MAX_ENTRIES: usize = 5000;

/// 릴리스 공개 키(32바이트 16진). 릴리스 빌드가 `ORBIVISOR_TOOLS_PUBKEY`로 박는다(도구 ISO와 같은 키).
pub const RELEASE_PUBLIC_KEY_HEX: Option<&str> = option_env!("ORBIVISOR_TOOLS_PUBKEY");

/// 박힌 릴리스 키
pub fn release_key() -> Option<[u8; 32]> {
    parse_key(RELEASE_PUBLIC_KEY_HEX?)
}

/// 64글자 16진 → 공개 키 바이트
pub fn parse_key(hex: &str) -> Option<[u8; 32]> {
    let bytes = data_encoding::HEXLOWER_PERMISSIVE
        .decode(hex.trim().as_bytes())
        .ok()?;
    bytes.try_into().ok()
}

/// 권고의 심각도
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum AdvisorySeverity {
    Low,
    Medium,
    High,
    Critical,
}

impl AdvisorySeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }
}

/// 권고 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Advisory {
    /// 예: `CVE-2024-1234`
    pub id: String,
    /// 구성 요소(`NodeStatus.components`의 키 — `qemu`·`kernel`·`ovs`·`ovn`·`swtpm`·`redb`·`orbivisord`)
    pub component: String,
    /// 걸리는 판 범위(`<9.2.3`, `>=9.0.0,<9.2.3`)
    pub affected: String,
    /// 고친 판
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fixed: Option<String>,
    pub severity: AdvisorySeverity,
    #[serde(default)]
    pub summary: String,
}

/// 마지막으로 가져온 권고 파일(이름 [`ADVISORIES_NAME`] 하나). 서명을 확인한 파일 바이트와 서명을 그대로 둔다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AdvisoriesSpec {
    /// 서명한 `advisories.json` 그대로
    pub json: String,
    /// Ed25519 서명(64바이트 16진)
    pub signature: String,
    /// 가져온 때(유닉스 초)
    pub imported_at: u64,
    /// 항목 수
    pub count: u32,
}

impl AdvisoriesSpec {
    /// 저장한 파일의 항목(가져올 때 확인했으므로 읽지 못하면 빈 목록)
    pub fn advisories(&self) -> Vec<Advisory> {
        serde_json::from_str(&self.json).unwrap_or_default()
    }
}

/// 권고 리소스에는 상태가 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct AdvisoriesStatus {}

impl ResourceSpec for AdvisoriesSpec {
    const KIND: Kind = Kind::Advisories;
    type Status = AdvisoriesStatus;
}

pub type Advisories = Resource<AdvisoriesSpec, AdvisoriesStatus>;

/// 가져오기 실패의 까닭
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdvisoryError {
    #[error("the advisory file is larger than {MAX_BYTES} bytes")]
    TooLarge,
    #[error("the advisory file has more than {MAX_ENTRIES} entries")]
    TooMany,
    #[error("the signature is not a 64-byte Ed25519 signature in hex")]
    BadSignatureFormat,
    #[error("the signature does not match the advisory file and the release key")]
    BadSignature,
    #[error("the advisory file is not a JSON list of advisories: {0}")]
    Parse(String),
    #[error("advisory {id}: {why}")]
    Invalid { id: String, why: String },
}

/// 서명(`sig_hex` — 64바이트 16진)을 `pubkey`로 확인한 뒤에만 파일을 읽는다. 크기는 확인 전에, 항목 수와 범위 꼴은 읽은 뒤 본다.
pub fn verify_and_parse(
    json: &[u8],
    sig_hex: &str,
    pubkey: &[u8; 32],
) -> Result<Vec<Advisory>, AdvisoryError> {
    if json.len() > MAX_BYTES {
        return Err(AdvisoryError::TooLarge);
    }
    let sig = data_encoding::HEXLOWER_PERMISSIVE
        .decode(sig_hex.trim().as_bytes())
        .ok()
        .filter(|s| s.len() == 64)
        .ok_or(AdvisoryError::BadSignatureFormat)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, pubkey)
        .verify(json, &sig)
        .map_err(|_| AdvisoryError::BadSignature)?;
    let list: Vec<Advisory> =
        serde_json::from_slice(json).map_err(|e| AdvisoryError::Parse(e.to_string()))?;
    if list.len() > MAX_ENTRIES {
        return Err(AdvisoryError::TooMany);
    }
    for a in &list {
        let invalid = |why: &str| AdvisoryError::Invalid {
            id: a.id.clone(),
            why: why.to_string(),
        };
        if a.id.trim().is_empty() || a.component.trim().is_empty() {
            return Err(invalid("id and component must not be empty"));
        }
        if parse_range(&a.affected).is_none() {
            return Err(invalid(&format!(
                "cannot read the affected range {:?} (use e.g. \"<9.2.3\" or \">=9.0.0,<9.2.3\")",
                a.affected
            )));
        }
    }
    Ok(list)
}

/// 노드 하나의 구성 요소가 권고 하나에 걸림
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Finding {
    /// 노드 이름
    pub node: String,
    pub component: String,
    /// 노드의 지금 판
    pub current: String,
    /// 고친 판
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fixed: Option<String>,
    /// 권고 id(CVE)
    pub id: String,
    pub severity: AdvisorySeverity,
    #[serde(default)]
    pub summary: String,
}

/// 위트니스가 아닌 노드마다 알린 구성 요소 판을 권고 범위와 맞춘다(노드 이름 → 심각도 높은 것부터 → id 순). 읽지 못하는 판은
/// 대조하지 않는다.
pub fn findings(advisories: &[Advisory], nodes: &[Node]) -> Vec<Finding> {
    let mut out = Vec::new();
    for n in nodes.iter().filter(|n| !n.spec.witness) {
        for a in advisories {
            let Some(current) = n.status.components.get(&a.component) else {
                continue;
            };
            if affects(&a.affected, current) == Some(true) {
                out.push(Finding {
                    node: n.name.clone(),
                    component: a.component.clone(),
                    current: current.clone(),
                    fixed: a.fixed.clone(),
                    id: a.id.clone(),
                    severity: a.severity,
                    summary: a.summary.clone(),
                });
            }
        }
    }
    out.sort_by(|x, y| {
        (&x.node, std::cmp::Reverse(x.severity), &x.id).cmp(&(
            &y.node,
            std::cmp::Reverse(y.severity),
            &y.id,
        ))
    });
    out
}

/// 노드 이름 → 그 노드의 높음 이상 결과(경보 `security_advisory`)
pub fn high_by_node(findings: &[Finding]) -> BTreeMap<&str, Vec<&Finding>> {
    let mut out: BTreeMap<&str, Vec<&Finding>> = BTreeMap::new();
    for f in findings
        .iter()
        .filter(|f| f.severity >= AdvisorySeverity::High)
    {
        out.entry(f.node.as_str()).or_default().push(f);
    }
    out
}

/// `version`이 범위 `affected`에 드는지. 둘 중 하나라도 읽지 못하면 None
pub fn affects(affected: &str, version: &str) -> Option<bool> {
    let v = parse_version(version)?;
    let conds = parse_range(affected)?;
    Some(conds.iter().all(|(op, bound)| match *op {
        "<" => v < *bound,
        "<=" => v <= *bound,
        ">" => v > *bound,
        ">=" => v >= *bound,
        _ => v == *bound,
    }))
}

type Version = (u32, u32, u32);

/// `<9.2.3` · `>=9.0.0,<9.2.3` · `=9.1.0` → (연산, 판) 목록. 하나라도 읽지 못하면 None
fn parse_range(range: &str) -> Option<Vec<(&'static str, Version)>> {
    let mut out = Vec::new();
    for part in range.split(',') {
        let part = part.trim();
        let (op, rest) = ["<=", ">=", "<", ">", "="]
            .into_iter()
            .find_map(|op| part.strip_prefix(op).map(|r| (op, r)))?;
        out.push((op, parse_version(rest.trim())?));
    }
    (!out.is_empty()).then_some(out)
}

/// 앞 `v`를 빼고 처음 `a.b.c` 또는 `a.b`(셋째는 0)만 읽는다. 꼬리(`-rc1`, `-55.el10`, ` (qemu-…)`)는 무시한다.
fn parse_version(v: &str) -> Option<Version> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let end = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(v.len());
    let mut parts = v[..end].split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = match parts.next() {
        None | Some("") => 0,
        Some(p) => p.parse().ok()?,
    };
    Some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    use super::*;
    use crate::node::NodeSpec;

    fn key() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap()
    }

    fn public(k: &Ed25519KeyPair) -> [u8; 32] {
        k.public_key().as_ref().try_into().unwrap()
    }

    fn sign(k: &Ed25519KeyPair, json: &[u8]) -> String {
        data_encoding::HEXLOWER.encode(k.sign(json).as_ref())
    }

    const FILE: &str = r#"[
        {"id":"CVE-2024-0001","component":"qemu","affected":"<9.2.3","fixed":"9.2.3","severity":"high","summary":"virtio-net"},
        {"id":"CVE-2024-0002","component":"kernel","affected":">=6.0.0,<6.12.5","severity":"medium","summary":"x"}
    ]"#;

    #[test]
    fn verify_ok() {
        let k = key();
        let list =
            verify_and_parse(FILE.as_bytes(), &sign(&k, FILE.as_bytes()), &public(&k)).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].severity, AdvisorySeverity::High);
        assert_eq!(list[0].fixed.as_deref(), Some("9.2.3"));
    }

    #[test]
    fn verify_bad_sig() {
        let k = key();
        let sig = sign(&k, FILE.as_bytes());
        let mut changed = FILE.as_bytes().to_vec();
        changed[5] ^= 1;
        assert_eq!(
            verify_and_parse(&changed, &sig, &public(&k)),
            Err(AdvisoryError::BadSignature)
        );
        let other = Ed25519KeyPair::from_seed_unchecked(&[8u8; 32]).unwrap();
        assert_eq!(
            verify_and_parse(FILE.as_bytes(), &sig, &public(&other)),
            Err(AdvisoryError::BadSignature)
        );
        assert_eq!(
            verify_and_parse(FILE.as_bytes(), "abcd", &public(&k)),
            Err(AdvisoryError::BadSignatureFormat)
        );
    }

    #[test]
    fn too_large() {
        let k = key();
        let big = vec![b' '; MAX_BYTES + 1];
        assert_eq!(
            verify_and_parse(&big, &sign(&k, &big), &public(&k)),
            Err(AdvisoryError::TooLarge)
        );
    }

    #[test]
    fn too_many() {
        let k = key();
        let one = r#"{"id":"C","component":"qemu","affected":"<1.0","severity":"low"}"#;
        let json = format!("[{}]", vec![one; MAX_ENTRIES + 1].join(","));
        assert!(json.len() < MAX_BYTES);
        assert_eq!(
            verify_and_parse(json.as_bytes(), &sign(&k, json.as_bytes()), &public(&k)),
            Err(AdvisoryError::TooMany)
        );
    }

    #[test]
    fn rejects_unreadable_range_after_verifying() {
        let k = key();
        let json = r#"[{"id":"C","component":"qemu","affected":"before 9","severity":"low"}]"#;
        assert!(matches!(
            verify_and_parse(json.as_bytes(), &sign(&k, json.as_bytes()), &public(&k)),
            Err(AdvisoryError::Invalid { .. })
        ));
    }

    #[test]
    fn range_match() {
        assert_eq!(affects("<9.2.3", "9.2.0"), Some(true));
        assert_eq!(affects("<9.2.3", "9.2.3"), Some(false));
        assert_eq!(affects(">=9.0.0,<9.2.3", "9.1.7"), Some(true));
        assert_eq!(affects(">=9.0.0,<9.2.3", "8.2.2"), Some(false));
        assert_eq!(affects("<=9.2", "9.2.0"), Some(true));
        assert_eq!(affects("=9.1.0", "9.1.0"), Some(true));
        // 꼬리가 있는 판·앞 `v`
        assert_eq!(affects("<9.2.3", "9.2.0 (qemu-9.2.0-3.el10)"), Some(true));
        assert_eq!(affects("<6.12.5", "6.12.0-55.el10.aarch64"), Some(true));
        assert_eq!(affects("<9.2.3", "v9.2.0-rc1"), Some(true));
        assert_eq!(affects("<10.0.0", "10.0.50"), Some(false));
        // 읽지 못하면 대조하지 않는다.
        assert_eq!(affects("<9.2.3", "unknown"), None);
        assert_eq!(affects("before 9", "9.0.0"), None);
    }

    fn node(name: &str, components: &[(&str, &str)], witness: bool) -> Node {
        let mut n: Node = Resource::new(
            name,
            NodeSpec {
                witness,
                ..serde_json::from_value(serde_json::json!({ "address": "a" })).unwrap()
            },
        );
        n.status.components = components
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        n
    }

    #[test]
    fn findings_per_node() {
        let list: Vec<Advisory> = serde_json::from_str(FILE).unwrap();
        let nodes = [
            node(
                "b",
                &[("qemu", "9.2.0"), ("kernel", "6.12.0-55.el10")],
                false,
            ),
            node("a", &[("qemu", "9.2.3"), ("kernel", "weird")], false),
            node("w", &[("qemu", "9.0.0")], true),
        ];
        let got = findings(&list, &nodes);
        let ids: Vec<(&str, &str)> = got
            .iter()
            .map(|f| (f.node.as_str(), f.id.as_str()))
            .collect();
        // 심각도 높은 것부터, 고친 판·못 읽는 판·위트니스는 빠짐
        assert_eq!(ids, [("b", "CVE-2024-0001"), ("b", "CVE-2024-0002")]);
        assert_eq!(got[0].current, "9.2.0");
        let high = high_by_node(&got);
        assert_eq!(high.len(), 1);
        assert_eq!(high["b"].len(), 1);
    }

    #[test]
    fn stored_file_reads_back() {
        let spec = AdvisoriesSpec {
            json: FILE.into(),
            signature: "00".into(),
            imported_at: 1,
            count: 2,
        };
        assert_eq!(spec.advisories().len(), 2);
    }
}
