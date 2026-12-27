//! 업데이트 묶음(계획 152): 서명한 목록과 deb·rpm 패키지를 담은 파일 하나(`orbivisor-<판>.orbu`)를 올려 클러스터를 올린다.
//!
//! 묶음은 압축하지 않은 ustar이고 항목 차례가 정해져 있다 — [`MANIFEST_NAME`], [`SIGNATURE_NAME`], 그다음 목록 차례의 패키지.
//! 서명이 앞에 있어 받는 쪽은 패키지를 쓰기 전에 확인한다. 서명은 [`SIGNING_CONTEXT`] ‖ 목록 바이트의 Ed25519이고, 키는 권고
//! 파일과 같은 릴리스 키다(앞 글로 쓰임을 가른다). 리소스 [`UpdateBundle`]은 목록과 서명을 그대로 담으므로 노드마다 자기 키로
//! 다시 확인한다(받은 노드를 믿지 않는다).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::resource::{Kind, Resource, ResourceSpec};
use crate::state_check::StateReport;

pub const MANIFEST_NAME: &str = "manifest.json";
pub const SIGNATURE_NAME: &str = "manifest.sig";
/// 서명하는 바이트의 앞 글(쓰임 가르기)
pub const SIGNING_CONTEXT: &[u8] = b"orbivisor-update-bundle-v1\n";
/// 목록 크기 상한
pub const MAX_MANIFEST: usize = 1 << 20;
/// 패키지 수 상한
pub const MAX_PACKAGES: usize = 16;
/// 패키지 크기를 더한 것의 상한(2 GiB)
pub const MAX_BYTES: u64 = 2 << 30;
/// 함께 둘 수 있는 묶음 수
pub const MAX_BUNDLES: usize = 3;
/// 이 판에서 내려갈 수 있는 가장 낮은 판(계획 179): `check-state`가 든 첫 판이다. 자료가 읽혀도 내려가면 안 되는 바뀜(OVN 인증서를
/// 바꾼 0.1.18처럼)이 생기면 그 판으로 올린다.
pub const ROLLBACK_FLOOR: &str = "0.1.24";
/// 지금 아는 목록 꼴
const FORMAT: u32 = 1;

pub type UpdateBundle = Resource<UpdateBundleSpec, UpdateBundleStatus>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PackageKind {
    Deb,
    Rpm,
}

impl PackageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deb => "deb",
            Self::Rpm => "rpm",
        }
    }
}

/// 묶음 안의 패키지 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct BundlePackage {
    /// 파일 이름(경로 없음)
    pub file: String,
    pub kind: PackageKind,
    /// `x86_64`·`aarch64`(아키텍처와 상관없으면 `any`)
    pub arch: String,
    /// 깔 수 있는 OS(`<계열>:<큰 판>` — `rhel:10`, `debian:13`)
    pub os: Vec<String>,
    pub size: u64,
    /// 16진 소문자
    pub sha256: String,
}

/// 서명한 목록
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleManifest {
    pub format: u32,
    /// 이 묶음이 올리는 Orbivisor 판
    pub version: String,
    /// 만든 때(RFC 3339)
    pub created_at: String,
    /// 바뀐 점(보여 주기만 한다)
    #[serde(default)]
    pub notes: String,
    pub packages: Vec<BundlePackage>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BundleError {
    #[error("the signature of the update bundle does not match the release key")]
    BadSignature,
    #[error("invalid update bundle: {0}")]
    Invalid(String),
}

fn invalid(why: impl Into<String>) -> BundleError {
    BundleError::Invalid(why.into())
}

/// 파일 이름(ustar의 이름 칸에 들어가는 99자까지)·판에 쓸 수 있는 글자. 경로·셸·리소스 이름에 그대로 써도 안전한 것만이다.
fn plain(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+~-".contains(&b))
}

/// 서명(64바이트)을 `key`로 확인한 뒤에만 목록을 읽고 꼴을 본다.
pub fn verify(manifest: &[u8], sig: &[u8], key: &[u8; 32]) -> Result<BundleManifest, BundleError> {
    if manifest.len() > MAX_MANIFEST {
        return Err(invalid(format!(
            "the manifest is larger than {MAX_MANIFEST} bytes"
        )));
    }
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&[SIGNING_CONTEXT, manifest].concat(), sig)
        .map_err(|_| BundleError::BadSignature)?;
    parse(manifest)
}

/// 목록을 읽고 꼴(이름·크기·해시)을 본다. 서명은 보지 않는다.
fn parse(manifest: &[u8]) -> Result<BundleManifest, BundleError> {
    let m: BundleManifest =
        serde_json::from_slice(manifest).map_err(|e| invalid(format!("manifest: {e}")))?;
    if m.format != FORMAT {
        return Err(invalid(format!(
            "format {} is not supported by this version",
            m.format
        )));
    }
    if !plain(&m.version, 64) {
        return Err(invalid("bad version"));
    }
    if m.packages.is_empty() || m.packages.len() > MAX_PACKAGES {
        return Err(invalid(format!(
            "a bundle holds 1 to {MAX_PACKAGES} packages"
        )));
    }
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    for p in &m.packages {
        if !plain(&p.file, 99) || p.file == MANIFEST_NAME || p.file == SIGNATURE_NAME {
            return Err(invalid(format!("bad package file name {:?}", p.file)));
        }
        if !p.file.ends_with(&format!(".{}", p.kind.as_str())) {
            return Err(invalid(format!(
                "{} is not a .{} file",
                p.file,
                p.kind.as_str()
            )));
        }
        if !names.insert(&p.file) {
            return Err(invalid(format!("{} is listed twice", p.file)));
        }
        if p.sha256.len() != 64
            || !p
                .sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(invalid(format!("{}: bad sha256", p.file)));
        }
        if p.size == 0 {
            return Err(invalid(format!("{}: empty package", p.file)));
        }
        total = total.saturating_add(p.size);
    }
    if total > MAX_BYTES {
        return Err(invalid(format!(
            "the packages are larger than {MAX_BYTES} bytes"
        )));
    }
    Ok(m)
}

impl BundleManifest {
    pub fn bytes(&self) -> u64 {
        self.packages.iter().map(|p| p.size).sum()
    }

    /// 이 노드(`targets` — [`os_targets`], `arch`)에 깔 패키지들
    pub fn pick(&self, targets: &[String], arch: &str) -> Vec<&BundlePackage> {
        self.packages
            .iter()
            .filter(|p| p.arch == arch || p.arch == "any")
            .filter(|p| p.os.iter().any(|o| targets.contains(o)))
            .collect()
    }
}

/// `/etc/os-release`의 글 → 맞출 이름들: `ID`와 `ID_LIKE`마다 `<이름>:<VERSION_ID의 큰 판>`(Rocky 10.3 → `rocky:10`, `rhel:10` …)
pub fn os_targets(os_release: &str) -> Vec<String> {
    let value = |key: &str| {
        os_release
            .lines()
            .find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim_matches(['"', '\'']))
            .unwrap_or("")
    };
    let major = value("VERSION_ID").split('.').next().unwrap_or("");
    if major.is_empty() {
        return Vec::new();
    }
    std::iter::once(value("ID"))
        .chain(value("ID_LIKE").split_whitespace())
        .filter(|id| !id.is_empty())
        .map(|id| format!("{id}:{major}"))
        .collect()
}

/// 올린 묶음. 목록과 서명은 받은 그대로다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateBundleSpec {
    /// 서명한 목록(JSON 글) 그대로
    pub manifest: String,
    /// Ed25519 서명(16진)
    pub signature: String,
    /// 파일을 받은 노드(다른 노드가 여기서 가져간다)
    pub node: Uuid,
    /// 올린 때(유닉스 초)
    pub uploaded_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub uploaded_by: Option<String>,
}

impl ResourceSpec for UpdateBundleSpec {
    const KIND: Kind = Kind::UpdateBundle;
    type Status = UpdateBundleStatus;
}

impl UpdateBundleSpec {
    /// 저장한 목록을 `key`로 다시 확인해 읽는다.
    pub fn verified(&self, key: &[u8; 32]) -> Result<BundleManifest, BundleError> {
        let sig = data_encoding::HEXLOWER
            .decode(self.signature.as_bytes())
            .map_err(|_| BundleError::BadSignature)?;
        verify(self.manifest.as_bytes(), &sig, key)
    }

    /// 저장한 목록(보여 주기·이름 찾기만 — 설치는 [`Self::verified`]). 서명은 보지 않지만 꼴은 본다: Raft에 바로 쓴 목록의
    /// 이름이라도 묶음 디렉터리 밖을 가리키지 못한다.
    pub fn shown(&self) -> Option<BundleManifest> {
        parse(self.manifest.as_bytes()).ok()
    }
}

/// 노드 하나의 준비
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BundleNode {
    /// 맞는 패키지를 받아 확인했고 설치 시험을 지났다.
    pub ready: bool,
    /// 준비하지 못한 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// 이 노드에 깔 파일
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub files: Vec<String>,
    /// 확인한 때(유닉스 초)
    pub at: u64,
    /// 이 판으로 내려갈 수 있는지 본 것(계획 179 — 노드가 이 판보다 새 판을 돌 때만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rollback: Option<RollbackSeen>,
}

/// 앞 판 확인의 결과(계획 179)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RollbackSeen {
    /// 확인한 때(유닉스 초)
    pub at: u64,
    /// 확인할 때 노드가 돌던 판
    pub from: String,
    /// 확인하지 못한 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// 앞 판의 답
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub report: Option<StateReport>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct UpdateBundleStatus {
    /// 노드 id → 준비
    pub nodes: BTreeMap<Uuid, BundleNode>,
}

#[cfg(test)]
mod tests {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    use super::*;

    fn key() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap()
    }

    fn public() -> [u8; 32] {
        key().public_key().as_ref().try_into().unwrap()
    }

    fn sign(text: &str) -> Vec<u8> {
        key()
            .sign(&[SIGNING_CONTEXT, text.as_bytes()].concat())
            .as_ref()
            .to_vec()
    }

    fn package(file: &str, arch: &str, os: &[&str]) -> serde_json::Value {
        let kind = file.rsplit('.').next().unwrap();
        serde_json::json!({"file": file, "kind": kind, "arch": arch, "os": os, "size": 3, "sha256": "ab".repeat(32)})
    }

    fn manifest(packages: Vec<serde_json::Value>) -> serde_json::Value {
        serde_json::json!({"format": 1, "version": "0.2.0", "created_at": "2026-12-24T00:00:00Z", "packages": packages})
    }

    fn check(v: &serde_json::Value) -> Result<BundleManifest, BundleError> {
        let text = v.to_string();
        verify(text.as_bytes(), &sign(&text), &public())
    }

    #[test]
    fn a_signed_manifest_is_read_and_picks_the_nodes_packages() {
        let m = check(&manifest(vec![
            package(
                "orbivisor-0.2.0-1.el10.aarch64.rpm",
                "aarch64",
                &["rhel:10"],
            ),
            package("orbivisor-0.2.0-1.el10.x86_64.rpm", "x86_64", &["rhel:10"]),
            package(
                "orbivisor_0.2.0_amd64.deb",
                "x86_64",
                &["debian:13", "ubuntu:24"],
            ),
            package("orbivisor-guest-tools_0.2.0_all.deb", "any", &["debian:13"]),
        ]))
        .unwrap();
        let files = |os: &str, arch: &str| -> Vec<String> {
            m.pick(&os_targets(os), arch)
                .iter()
                .map(|p| p.file.clone())
                .collect()
        };
        let rocky = "NAME=\"Rocky Linux\"\nID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\nVERSION_ID=\"10.3\"\n";
        assert_eq!(
            files(rocky, "aarch64"),
            ["orbivisor-0.2.0-1.el10.aarch64.rpm"]
        );
        assert_eq!(
            files(rocky, "x86_64"),
            ["orbivisor-0.2.0-1.el10.x86_64.rpm"]
        );
        assert_eq!(
            files("ID=debian\nVERSION_ID=\"13\"\n", "x86_64"),
            [
                "orbivisor_0.2.0_amd64.deb",
                "orbivisor-guest-tools_0.2.0_all.deb"
            ]
        );
        assert!(files("ID=debian\nVERSION_ID=\"12\"\n", "x86_64").is_empty());
        assert!(files("ID=arch\n", "x86_64").is_empty());
    }

    #[test]
    fn edited_or_foreign_signatures_are_refused_before_parsing() {
        let text = manifest(vec![package("a.rpm", "x86_64", &["rhel:10"])]).to_string();
        let sig = sign(&text);
        assert_eq!(
            verify(format!("{text} ").as_bytes(), &sig, &public()),
            Err(BundleError::BadSignature)
        );
        assert_eq!(
            verify(text.as_bytes(), &sig, &[9u8; 32]),
            Err(BundleError::BadSignature)
        );
        assert_eq!(
            verify(text.as_bytes(), b"", &public()),
            Err(BundleError::BadSignature)
        );
        // 권고 파일의 앞 글로 한 서명은 묶음에 쓰지 못한다.
        let other = key().sign(&[crate::advisory::SIGNING_CONTEXT, text.as_bytes()].concat());
        assert_eq!(
            verify(text.as_bytes(), other.as_ref(), &public()),
            Err(BundleError::BadSignature)
        );
        assert_eq!(
            verify(b"not json", &sign("x"), &public()),
            Err(BundleError::BadSignature)
        );
    }

    #[test]
    fn bad_names_sizes_and_formats_are_refused_even_when_signed() {
        for file in [
            "../x.rpm", "/x.rpm", ".x.rpm", "-x.rpm", "a b.rpm", "a'b.rpm", "x.exe", "",
        ] {
            let mut p = package("a.rpm", "x86_64", &["rhel:10"]);
            p["file"] = file.into();
            let m = manifest(vec![p]);
            assert!(check(&m).is_err(), "{file}");
            // 서명을 보지 않는 읽기도 이런 이름은 내지 않는다(노드 사이 RPC가 이 이름으로 파일을 연다).
            let spec = UpdateBundleSpec {
                manifest: m.to_string(),
                signature: String::new(),
                node: Uuid::nil(),
                uploaded_at: 0,
                uploaded_by: None,
            };
            assert_eq!(spec.shown(), None, "{file}");
        }
        let one = package("a.rpm", "x86_64", &["rhel:10"]);
        assert!(check(&manifest(vec![one.clone(), one.clone()])).is_err());
        assert!(check(&manifest(vec![])).is_err());
        for (field, value) in [
            ("size", serde_json::json!(0)),
            ("size", serde_json::json!(MAX_BYTES + 1)),
            ("sha256", serde_json::json!("AB".repeat(32))),
            ("kind", serde_json::json!("deb")),
        ] {
            let mut p = one.clone();
            p[field] = value;
            assert!(check(&manifest(vec![p])).is_err(), "{field}");
        }
        let mut m = manifest(vec![one.clone()]);
        m["format"] = 2.into();
        assert!(check(&m).is_err());
        let mut m = manifest(vec![one]);
        m["version"] = "0.2/..".into();
        assert!(check(&m).is_err());
    }
}
