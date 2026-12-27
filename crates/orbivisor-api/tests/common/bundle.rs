//! 시험용 업데이트 묶음(계획 152): 고정 seed 키로 서명한 `.orbu`와, 가짜 `rpm`·systemd로 까는 설치기.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;

use orbivisor_api::{BundleFiles, BundleInstaller, BundleTools, Updates};
use orbivisor_peer::Peers;
use orbivisor_types::update_bundle::SIGNING_CONTEXT;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::fake_apt::{FakeApt, write_script};
use super::ustar::Tar;

pub const VERSION: &str = "9.9.9";
pub const RPM: &str = "orbivisor-9.9.9-1.el10.rpm";

pub fn key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[42u8; 32]).unwrap()
}

pub fn public() -> [u8; 32] {
    key().public_key().as_ref().try_into().unwrap()
}

/// 어느 아키텍처에나 맞는 패키지 하나의 목록 줄
pub fn package(file: &str, data: &[u8]) -> Value {
    json!({
        "file": file, "kind": file.rsplit('.').next().unwrap(), "arch": "any", "os": ["rhel:10"],
        "size": data.len(), "sha256": hex::encode(Sha256::digest(data)),
    })
}

pub fn manifest(version: &str, packages: Vec<Value>) -> String {
    json!({
        "format": 1, "version": version, "created_at": "2026-12-24T00:00:00Z",
        "notes": "test build", "packages": packages,
    })
    .to_string()
}

pub fn sign(manifest: &str) -> Vec<u8> {
    key()
        .sign(&[SIGNING_CONTEXT, manifest.as_bytes()].concat())
        .as_ref()
        .to_vec()
}

/// 목록·서명까지 담은 tar(패키지는 부르는 쪽이 더한다)
pub fn head(manifest: &str) -> Tar {
    Tar::new()
        .file("manifest.json", manifest.as_bytes())
        .file("manifest.sig", &sign(manifest))
}

/// 패키지 [`RPM`] 하나를 담은 바른 묶음
pub fn bundle(version: &str, data: &[u8]) -> Vec<u8> {
    head(&manifest(version, vec![package(RPM, data)]))
        .file(RPM, data)
        .finish()
}

/// 가짜 `rpmkeys`: 인자를 `rpmkeys.calls`에 더하고, `-K`는 `rpmkeys.bad`가 있으면 그것을 내고 실패한다.
const FAKE_RPMKEYS: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$*" >> "$d/rpmkeys.calls"
case "$*" in *-Kv*) if [ -f "$d/rpmkeys.bad" ]; then cat "$d/rpmkeys.bad"; exit 1; fi ;; esac
"#;

/// 가짜 `rpm`: 인자를 `rpm.calls`에 더하고, `rpm.stderr`가 있으면 그것을 내고 실패한다.
const FAKE_RPM: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$*" >> "$d/rpm.calls"
if [ -f "$d/rpm.stderr" ]; then cat "$d/rpm.stderr" >&2; exit 1; fi
"#;

/// 가짜 앞 판: 패키지의 바이트가 그대로 데몬이다. `check-state`의 표준 입력을 `<자기 이름>.input`에 남기고 `answer`를 낸다(`checked`가 0이면
/// 받은 기록 수로).
pub fn daemon(answer: &Value) -> Vec<u8> {
    format!("#!/bin/sh\n[ \"$1\" = check-state ] || exit 2\ncat > \"$0.input\"\nn=$(($(wc -l < \"$0.input\") - 1))\necho '{answer}' | sed \"s/\\\"checked\\\":0/\\\"checked\\\":$n/\"\n")
        .into_bytes()
}

pub fn report(version: &str, problems: Value) -> Value {
    json!({
        "format": 1, "version": version, "data_format": 1, "schema_version": 1,
        "features": ["node-drain"], "checked": 0, "problems": problems,
    })
}

pub fn installer(
    apt: &FakeApt,
    files: Arc<BundleFiles>,
    peers: Option<Arc<Peers>>,
) -> Arc<BundleInstaller> {
    installer_running(apt, files, peers, orbivisor_types::version::BUILD)
}

/// 노드가 `build`를 도는 설치기. 지금 판의 `check-state`는 `self`(문제 없음이 기본)
pub fn installer_running(
    apt: &FakeApt,
    files: Arc<BundleFiles>,
    peers: Option<Arc<Peers>>,
    build: &str,
) -> Arc<BundleInstaller> {
    if !apt.path("self").exists() {
        let answer = daemon(&report(build, json!([])));
        write_script(&apt.path("self"), std::str::from_utf8(&answer).unwrap());
    }
    write_script(&apt.path("rpm2cpio"), "#!/bin/sh\ncat \"$1\"\n");
    write_script(&apt.path("cpio"), "#!/bin/sh\ncat\n");
    let rpm: PathBuf = apt.path("rpm");
    write_script(&rpm, FAKE_RPM);
    write_script(&apt.path("rpmkeys"), FAKE_RPMKEYS);
    apt.set(
        "os-release",
        "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\nVERSION_ID=\"10.3\"\n",
    );
    Arc::new(BundleInstaller {
        peers,
        tools: BundleTools {
            root: files.root().into(),
            key: Some(public()),
            units: Arc::new(Updates::new(apt.config())),
            rpm,
            rpm_key: apt.path("RPM-GPG-KEY-orbivisor"),
            os_release: apt.path("os-release"),
            build: build.into(),
            data_format: 1,
            exe: apt.path("self"),
            local: None,
        },
        files,
    })
}
