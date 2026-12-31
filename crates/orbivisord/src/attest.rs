//! TPM quote 만들기(계획 105 §3.2, Linux): `tpm2-tools` 명령으로 AK를 만들어 영구 핸들 [`AK_HANDLE`]에 두고, 리더의
//! challenge(`NodeTrust.status.challenge`)에 [`quote`]로 답한다. 검사 루프(`checks.rs`의 `AttestWatch`)가 새 nonce를 볼 때만
//! 부르고 결과를 `NodeStatus.attestation`에 쓴다. 검증은 리더가 한다(`orbivisor_types::attest::verify`).
//!
//! - AK: EK(ECC P-256, 표준 템플릿) 아래 AK(ECC P-256, ECDSA-SHA256, restricted sign). 이미 있으면 `tpm2_readpublic`으로
//!   공개 키만 다시 읽는다. 공개 키는 PEM `PUBLIC KEY`.
//! - 신원(계획 168): AK의 `TPMT_PUBLIC`, EK 공개 키, EK 인증서([`EK_CERT_NV`])를 함께 싣고, 리더가 EK와 AK 이름으로 잠근
//!   비밀이 있으면 `tpm2_activatecredential`로 풀어 싣는다. 신원을 읽거나 풀지 못해도 quote는 보낸다(까닭은 로그에).
//! - 서명: `tpm2_quote`의 `TPMT_SIGNATURE`(sigAlg·hashAlg·TPM2B r·TPM2B s)를 r‖s 64바이트로 바꾼다(32바이트보다 짧으면 앞을
//!   0으로 채움).
//! - `swtpm`에는 리소스 관리자가 없으므로 단계마다 `tpm2_flushcontext -t`·`-s`를 부른다(`/dev/tpmrm0`에서도 무해하다).
//!
//! 명령 경로·TCTI·작업 디렉터리는 [`AttestEnv`]로 바꿀 수 있다(시험은 가짜 셸 스크립트, 통합 시험 `tpm-it`·실험실은 `swtpm`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orbivisor_cluster::Cluster;
use orbivisor_types::host_trust::{HostTrustMode, NodeAttestation, NodeTrustSpec, TpmIdentity};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::tpm_identity::MAX_EK_CERT;
use uuid::Uuid;

/// AK의 영구 핸들(소유자 계층)
pub const AK_HANDLE: &str = "0x81010002";
/// EK 인증서의 NV 자리(TCG EK 프로파일 L-2 — ECC P-256 표준 템플릿, `tpm2_createek -G ecc`가 만드는 EK)
const EK_CERT_NV: &str = "0x01c0000a";
/// 명령 하나의 시간 한도
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
/// 부르는 tpm2-tools 명령
const TOOLS: [&str; 10] = [
    "tpm2_readpublic",
    "tpm2_createek",
    "tpm2_createak",
    "tpm2_evictcontrol",
    "tpm2_quote",
    "tpm2_flushcontext",
    "tpm2_nvread",
    "tpm2_startauthsession",
    "tpm2_policysecret",
    "tpm2_activatecredential",
];
/// `TPM_ALG_ECDSA`
const TPM_ALG_ECDSA: u16 = 0x0018;
/// `TPM_ALG_SHA256`
const TPM_ALG_SHA256: u16 = 0x000b;

/// TPM을 쓰는 일을 한 번에 하나로 한다: 검사 루프와 `ReadExecLog`가 같은 작업 디렉터리를 쓰고, 세션을 비우는 명령이 서로를 끊는다.
static TPM: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// TPM에 닿는 길
#[derive(Debug, Clone)]
pub struct AttestEnv {
    /// tpm2-tools의 TCTI(`TPM2TOOLS_TCTI` — `device:/dev/tpmrm0`, `swtpm:host=127.0.0.1,port=2321`)
    pub tcti: String,
    /// tpm2-tools 명령이 있는 디렉터리. None이면 `PATH`에서 찾는다.
    pub tools: Option<PathBuf>,
    /// 명령이 쓰는 파일을 두는 디렉터리(`{data_dir}/attest`)
    pub work: PathBuf,
}

impl AttestEnv {
    /// 설정 `[attest] tcti`와 데이터 디렉터리로
    pub fn new(tcti: &str, data_dir: &Path) -> Self {
        Self {
            tcti: tcti.to_string(),
            tools: None,
            work: data_dir.join("attest"),
        }
    }

    fn tool(&self, name: &str) -> PathBuf {
        match &self.tools {
            Some(dir) => dir.join(name),
            None => PathBuf::from(name),
        }
    }

    /// 장치 TCTI(`device:<경로>`, 경로가 없으면 `/dev/tpm0`)의 장치 경로. 다른 TCTI면 None.
    fn device(&self) -> Option<PathBuf> {
        let rest = self.tcti.strip_prefix("device")?;
        let path = if rest.is_empty() {
            ""
        } else {
            rest.strip_prefix(':')?
        };
        Some(PathBuf::from(if path.is_empty() {
            "/dev/tpm0"
        } else {
            path
        }))
    }
}

/// 장치가 아닌 TCTI(`swtpm:`·`mssim:`)인지 — TCP로 닿는 TPM 2.0이라 sysfs에 보이지 않는다.
pub fn tcp_tpm(env: &AttestEnv) -> bool {
    env.device().is_none()
}

/// quote를 만들 수 있어 보이는지: 장치 TCTI면 장치가 있고, tpm2-tools 명령이 모두 있다. TPM에 닿아 보지는 않는다.
pub fn available(env: &AttestEnv) -> bool {
    env.device().is_none_or(|d| d.exists())
        && TOOLS
            .iter()
            .all(|t| crate::security::installed(&env.tool(t)))
}

/// 키 파일(계획 172)을 봉인할 TPM. 장치나 `systemd-creds`가 없으면 None이고 키 파일은 평문이다.
pub fn key_seal(tcti: &str, data_dir: &Path) -> Option<orbivisor_api::TpmSeal> {
    let env = AttestEnv::new(tcti, data_dir);
    let command = PathBuf::from("systemd-creds");
    (env.device().is_none_or(|d| d.exists()) && crate::security::installed(&command)).then(|| {
        orbivisor_api::TpmSeal {
            command,
            device: tcti.to_string(),
        }
    })
}

/// 리더가 이 노드에 바라는 답
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub nonce: String,
    /// PCR 선택
    pub pcrs: Vec<u8>,
    /// TPM으로 풀 비밀(base64 `cred.blob`, 계획 168)
    pub credential: Option<String>,
}

/// 이 노드가 답할 challenge: 호스트 신뢰 모드가 off가 아니고 리더가 이 노드의 `NodeTrust`에 challenge를 썼으면 그것.
/// 읽지 못하면 Err(없는 것으로 보지 않게).
pub fn wanted(cluster: &Cluster, node: Uuid) -> anyhow::Result<Option<Wanted>> {
    let settings = cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
        .map(|s| s.spec.host_trust())
        .unwrap_or_default();
    if settings.mode == HostTrustMode::Off {
        return Ok(None);
    }
    Ok(cluster.get::<NodeTrustSpec>(node)?.and_then(|t| {
        Some(Wanted {
            nonce: t.status.challenge?.nonce,
            pcrs: settings.pcrs,
            credential: t.status.credential.map(|c| c.blob),
        })
    }))
}

/// AK를 (없으면 만들어) 영구 핸들에 두고 PEM 공개 키를 돌려준다.
pub async fn ensure_ak(env: &AttestEnv) -> Result<String, String> {
    if !available(env) {
        return Err(format!(
            "no TPM ({}) or tpm2-tools are not installed",
            env.tcti
        ));
    }
    let dir = fresh_dir(env, "ak")?;
    let result = ensure_ak_in(env, &dir).await;
    let _ = std::fs::remove_dir_all(&dir);
    let pem = result?;
    orbivisor_types::attest::ak_point(&pem).map_err(|e| format!("the AK public key: {e}"))?;
    Ok(pem)
}

async fn ensure_ak_in(env: &AttestEnv, dir: &Path) -> Result<String, String> {
    let public = dir.join("ak.pub");
    let out = public.to_string_lossy().into_owned();
    flush(env).await;
    let found = run(
        env,
        "tpm2_readpublic",
        &["-c", AK_HANDLE, "-f", "pem", "-o", &out],
    )
    .await;
    flush(env).await;
    if found.is_err() {
        tracing::info!(handle = AK_HANDLE, "creating the TPM attestation key");
        let ek = dir.join("ek.ctx").to_string_lossy().into_owned();
        let ek_pub = dir.join("ek.pub").to_string_lossy().into_owned();
        let ak = dir.join("ak.ctx").to_string_lossy().into_owned();
        let name = dir.join("ak.name").to_string_lossy().into_owned();
        run(
            env,
            "tpm2_createek",
            &["-c", &ek, "-G", "ecc", "-u", &ek_pub],
        )
        .await?;
        flush(env).await;
        run(
            env,
            "tpm2_createak",
            &[
                "-C", &ek, "-c", &ak, "-G", "ecc", "-g", "sha256", "-s", "ecdsa", "-u", &out, "-f",
                "pem", "-n", &name,
            ],
        )
        .await?;
        flush(env).await;
        run(env, "tpm2_evictcontrol", &["-C", "o", "-c", &ak, AK_HANDLE]).await?;
        flush(env).await;
    }
    std::fs::read_to_string(&public).map_err(|e| format!("cannot read the AK public key: {e}"))
}

/// `nonce`(hex)를 넣어 `selection`의 sha256 PCR을 AK로 quote하고 TPM 신원을 싣는다. `credential`이 있으면 풀어 싣는다.
pub async fn quote(
    env: &AttestEnv,
    nonce: &str,
    selection: &[u8],
    credential: Option<&str>,
) -> Result<NodeAttestation, String> {
    let _tpm = TPM.lock().await;
    let mut att = signed(env, nonce, selection).await?;
    (att.identity, att.activation) = identity(env, credential).await;
    Ok(att)
}

/// [`quote`]에서 신원을 뺀 것(실행 기록 확인, 계획 170-2)
pub async fn quote_pcrs(
    env: &AttestEnv,
    nonce: &str,
    selection: &[u8],
) -> Result<NodeAttestation, String> {
    let _tpm = TPM.lock().await;
    signed(env, nonce, selection).await
}

async fn signed(env: &AttestEnv, nonce: &str, selection: &[u8]) -> Result<NodeAttestation, String> {
    if nonce.is_empty() || hex::decode(nonce).is_err() {
        return Err(format!("the challenge nonce is not hex: {nonce:?}"));
    }
    let mut pcrs = selection.to_vec();
    pcrs.sort_unstable();
    pcrs.dedup();
    if pcrs.is_empty() {
        return Err("no PCR is selected".into());
    }
    let ak_public = ensure_ak(env).await?;
    let dir = fresh_dir(env, "quote")?;
    let result = quote_in(env, &dir, nonce, &pcrs).await;
    let _ = std::fs::remove_dir_all(&dir);
    let (message, signature, values) = result?;
    Ok(NodeAttestation {
        ak_public,
        nonce: nonce.to_string(),
        quote: STANDARD.encode(message),
        signature: STANDARD.encode(signature),
        pcrs: values,
        at: unix_ms(),
        identity: None,
        activation: None,
        boot_id: crate::host::boot_id(),
    })
}

/// TPM 신원과 푼 비밀. 읽지 못한 것은 None이다 — quote는 그대로 쓸모가 있다.
async fn identity(
    env: &AttestEnv,
    credential: Option<&str>,
) -> (Option<TpmIdentity>, Option<String>) {
    let warn = |what: &str, e: String| tracing::warn!(error = %e, "cannot {what}");
    let dir = match fresh_dir(env, "identity") {
        Ok(d) => d,
        Err(e) => {
            warn("read the TPM identity", e);
            return (None, None);
        }
    };
    let identity = identity_in(env, &dir)
        .await
        .map_err(|e| warn("read the TPM identity", e))
        .ok();
    let activation = match credential.filter(|_| identity.is_some()) {
        Some(blob) => activate_in(env, &dir, blob)
            .await
            .map_err(|e| warn("activate the host trust credential", e))
            .ok(),
        None => None,
    };
    flush(env).await;
    let _ = std::fs::remove_dir_all(&dir);
    (identity, activation)
}

/// 신원을 읽는다. EK 컨텍스트를 `{dir}/ek.ctx`에 남긴다.
async fn identity_in(env: &AttestEnv, dir: &Path) -> Result<TpmIdentity, String> {
    let path = |f: &str| dir.join(f).to_string_lossy().into_owned();
    let (area, ek, ek_pub, cert) = (
        path("ak.tss"),
        path("ek.ctx"),
        path("ek.pem"),
        path("ek.der"),
    );
    run(
        env,
        "tpm2_readpublic",
        &["-c", AK_HANDLE, "-f", "tss", "-o", &area],
    )
    .await?;
    flush(env).await;
    run(
        env,
        "tpm2_createek",
        &["-c", &ek, "-G", "ecc", "-u", &ek_pub, "-f", "pem"],
    )
    .await?;
    flush(env).await;
    // 인증서가 없는 TPM이 많다.
    let has_cert = run(env, "tpm2_nvread", &["-C", "o", EK_CERT_NV, "-o", &cert])
        .await
        .is_ok();
    flush(env).await;
    let read = |p: &str| std::fs::read(p).map_err(|e| format!("cannot read {p}: {e}"));
    // `TPM2B_PUBLIC` = 길이(u16) + `TPMT_PUBLIC`
    let area = read(&area)?;
    let body = match area.split_first_chunk::<2>() {
        Some((n, body)) if usize::from(u16::from_be_bytes(*n)) == body.len() => body,
        _ => return Err("the AK public area has a wrong size".into()),
    };
    let ek_cert = match has_cert.then(|| read(&cert)).transpose()? {
        Some(c) if c.is_empty() || c.len() > MAX_EK_CERT => None,
        c => c.map(|c| STANDARD.encode(c)),
    };
    Ok(TpmIdentity {
        ak_area: STANDARD.encode(body),
        ek_public: String::from_utf8(read(&ek_pub)?).map_err(|_| "the EK is not PEM")?,
        ek_cert,
    })
}

/// 리더가 잠근 비밀을 푼다(hex). EK의 정책은 보증 계층 비밀(`PolicySecret(TPM_RH_ENDORSEMENT)`)이다.
async fn activate_in(env: &AttestEnv, dir: &Path, blob: &str) -> Result<String, String> {
    let path = |f: &str| dir.join(f).to_string_lossy().into_owned();
    let (ek, cred, session, secret) = (
        path("ek.ctx"),
        path("cred.blob"),
        path("session.ctx"),
        path("secret"),
    );
    let bytes = STANDARD
        .decode(blob)
        .map_err(|_| "the credential is not base64")?;
    std::fs::write(&cred, bytes).map_err(|e| format!("cannot write {cred}: {e}"))?;
    run(
        env,
        "tpm2_startauthsession",
        &["--policy-session", "-S", &session],
    )
    .await?;
    run(env, "tpm2_policysecret", &["-S", &session, "-c", "e"]).await?;
    run(
        env,
        "tpm2_activatecredential",
        &[
            "-c",
            AK_HANDLE,
            "-C",
            &ek,
            "-i",
            &cred,
            "-o",
            &secret,
            "-P",
            &format!("session:{session}"),
        ],
    )
    .await?;
    let secret = std::fs::read(&secret).map_err(|e| format!("cannot read {secret}: {e}"))?;
    Ok(hex::encode(secret))
}

type Quoted = (Vec<u8>, [u8; 64], BTreeMap<u8, String>);

async fn quote_in(env: &AttestEnv, dir: &Path, nonce: &str, pcrs: &[u8]) -> Result<Quoted, String> {
    let list = pcrs.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
    let path = |f: &str| dir.join(f).to_string_lossy().into_owned();
    let (msg, sig, values) = (path("quote.msg"), path("quote.sig"), path("pcrs.bin"));
    flush(env).await;
    let quoted = run(
        env,
        "tpm2_quote",
        &[
            "-c",
            AK_HANDLE,
            "-l",
            &format!("sha256:{list}"),
            "-q",
            nonce,
            "-m",
            &msg,
            "-s",
            &sig,
            "-o",
            &values,
            "-F",
            "values",
            "-g",
            "sha256",
        ],
    )
    .await;
    flush(env).await;
    quoted?;
    let read = |p: &str| std::fs::read(p).map_err(|e| format!("cannot read {p}: {e}"));
    let message = read(&msg)?;
    let signature = parse_signature(&read(&sig)?)?;
    let values = parse_pcrs(&read(&values)?, pcrs)?;
    Ok((message, signature, values))
}

/// `TPMT_SIGNATURE`(ECDSA, SHA-256) → r‖s 64바이트
pub fn parse_signature(bytes: &[u8]) -> Result<[u8; 64], String> {
    let u16_at = |at: usize| -> Result<u16, String> {
        bytes
            .get(at..at + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .ok_or_else(|| "the quote signature is truncated".to_string())
    };
    let alg = u16_at(0)?;
    if alg != TPM_ALG_ECDSA {
        return Err(format!("the quote signature is not ECDSA (0x{alg:04x})"));
    }
    let hash = u16_at(2)?;
    if hash != TPM_ALG_SHA256 {
        return Err(format!("the quote signature is not SHA-256 (0x{hash:04x})"));
    }
    let mut out = [0u8; 64];
    let mut at = 4;
    for half in out.chunks_mut(32) {
        let len = usize::from(u16_at(at)?);
        let value = bytes
            .get(at + 2..at + 2 + len)
            .ok_or("the quote signature is truncated")?;
        // 앞의 0바이트는 버리고, 짧으면 앞을 0으로 채운다.
        let value = &value[value.iter().take_while(|b| **b == 0).count()..];
        if value.len() > 32 {
            return Err("the quote signature is not P-256".into());
        }
        half[32 - value.len()..].copy_from_slice(value);
        at += 2 + len;
    }
    if at != bytes.len() {
        return Err("the quote signature has trailing bytes".into());
    }
    Ok(out)
}

/// `pcrs.bin`(`-F values` — 선택한 PCR 값 32바이트씩 번호 차례. 기본 `serialized`는 구조체라 쓰지 않는다) → 번호 → hex
fn parse_pcrs(bytes: &[u8], pcrs: &[u8]) -> Result<BTreeMap<u8, String>, String> {
    if bytes.len() != pcrs.len() * 32 {
        return Err(format!(
            "the PCR values have {} bytes, not {} for {} PCRs",
            bytes.len(),
            pcrs.len() * 32,
            pcrs.len()
        ));
    }
    Ok(pcrs
        .iter()
        .zip(bytes.chunks(32))
        .map(|(p, v)| (*p, orbivisor_types::attest::hex(v)))
        .collect())
}

/// 비운 작업 디렉터리 `{work}/{name}`(0700)
fn fresh_dir(env: &AttestEnv, name: &str) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = env.work.join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// 쌓인 일시 객체·세션을 비운다(실패는 상관없다).
async fn flush(env: &AttestEnv) {
    let _ = run(env, "tpm2_flushcontext", &["-t"]).await;
    let _ = run(env, "tpm2_flushcontext", &["-s"]).await;
}

/// tpm2-tools 명령 하나. 0이 아닌 끝은 표준 오류와 함께 Err.
async fn run(env: &AttestEnv, name: &str, args: &[&str]) -> Result<(), String> {
    let child = tokio::process::Command::new(env.tool(name))
        .args(args)
        .env("TPM2TOOLS_TCTI", &env.tcti)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(COMMAND_TIMEOUT, child).await {
        Ok(Ok(out)) if out.status.success() => Ok(()),
        Ok(Ok(out)) => Err(format!(
            "{name} failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Ok(Err(e)) => Err(format!("cannot run {name}: {e}")),
        Err(_) => Err(format!("{name} timed out")),
    }
}

fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// 가짜 tpm2-tools: 부른 명령과 인자를 `{dir}/log`에, 영구 AK를 `{dir}/tpm/persisted`에 둔다. `tpm2_quote`는 정해진
    /// 메시지·서명(r 31바이트, s 33바이트 — 앞 0)·PCR 값을 쓴다. `{dir}/fail-<명령>`이 있으면 그 명령이 실패한다.
    pub(crate) struct Fake {
        _tmp: tempfile::TempDir,
        pub(crate) dir: PathBuf,
        pub(crate) env: AttestEnv,
    }

    pub(crate) fn pem() -> String {
        let mut point = vec![0x04];
        point.extend([7u8; 64]);
        orbivisor_types::attest::public_key_pem(&point)
    }

    impl Fake {
        pub(crate) fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().to_path_buf();
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(dir.join("tpm")).unwrap();
            std::fs::write(dir.join("ak.pem"), pem()).unwrap();
            // 서명: ECDSA(0x0018)·SHA-256(0x000b)·r(31바이트 0x11)·s(33바이트 — 0x00 + 0x22 32개)
            let mut sig = vec![0x00, 0x18, 0x00, 0x0b, 0x00, 31];
            sig.extend([0x11; 31]);
            sig.extend([0x00, 33, 0x00]);
            sig.extend([0x22; 32]);
            std::fs::write(dir.join("sig.bin"), sig).unwrap();
            // `TPM2B_PUBLIC`: 길이 4 + 영역
            std::fs::write(dir.join("ak.tss"), [0, 4, 1, 2, 3, 4]).unwrap();
            let d = dir.display();
            let script = format!(
                r#"#!/bin/sh
name=$(basename "$0")
echo "$name $* tcti=$TPM2TOOLS_TCTI" >> '{d}/log'
[ -e '{d}/fail-'"$name" ] && {{ echo "$name broke" >&2; exit 1; }}
out() {{ while [ $# -gt 1 ]; do [ "$1" = "$want" ] && {{ echo "$2"; return; }}; shift; done; }}
case "$name" in
tpm2_readpublic) [ -e '{d}/tpm/persisted' ] || exit 1; want=-f; f=$(out "$@"); want=-o; cp '{d}/ak.'"$f" "$(out "$@")" ;;
tpm2_createek) want=-c; echo ek > "$(out "$@")"; want=-u; cp '{d}/ak.pem' "$(out "$@")" ;;
tpm2_nvread) [ -e '{d}/ek.der' ] || exit 1; want=-o; cp '{d}/ek.der' "$(out "$@")" ;;
tpm2_activatecredential) want=-i; i=$(out "$@"); want=-o; cp "$i" "$(out "$@")" ;;
tpm2_createak) want=-u; cp '{d}/ak.pem' "$(out "$@")"; want=-c; echo ak > "$(out "$@")" ;;
tpm2_evictcontrol) touch '{d}/tpm/persisted' ;;
tpm2_quote)
  want=-m; printf 'quote-message' > "$(out "$@")"
  want=-s; cp '{d}/sig.bin' "$(out "$@")"
  want=-l; n=$(out "$@" | tr ',' '\n' | wc -l)
  want=-o; head -c $((n * 32)) /dev/zero | LC_ALL=C tr '\000' '\252' > "$(out "$@")" ;;
esac
exit 0
"#
            );
            for tool in TOOLS {
                let path = bin.join(tool);
                std::fs::write(&path, &script).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let env = AttestEnv {
                tcti: "swtpm:host=127.0.0.1,port=1".into(),
                tools: Some(bin),
                work: dir.join("work"),
            };
            Self {
                _tmp: tmp,
                dir,
                env,
            }
        }

        fn log(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("log"))
                .unwrap_or_default()
                .lines()
                .map(|l| l.split(' ').next().unwrap().to_string())
                .collect()
        }
    }

    /// AK가 없으면 EK·AK를 만들어 영구 핸들에 두고(단계마다 비우기), 다음에는 공개 키만 다시 읽는다.
    #[tokio::test]
    async fn the_ak_is_created_once_and_then_read_back() {
        let f = Fake::new();
        assert_eq!(ensure_ak(&f.env).await.unwrap(), pem());
        let flush = "tpm2_flushcontext";
        assert_eq!(
            f.log(),
            [
                flush,
                flush,
                "tpm2_readpublic",
                flush,
                flush,
                "tpm2_createek",
                flush,
                flush,
                "tpm2_createak",
                flush,
                flush,
                "tpm2_evictcontrol",
                flush,
                flush
            ]
        );
        let log = std::fs::read_to_string(f.dir.join("log")).unwrap();
        assert!(log.contains("tpm2_evictcontrol -C o -c "), "{log}");
        assert!(
            log.contains(&format!("{AK_HANDLE} tcti=swtpm:host=127.0.0.1,port=1")),
            "{log}"
        );
        assert!(log.contains("-G ecc -g sha256 -s ecdsa"), "{log}");
        std::fs::remove_file(f.dir.join("log")).unwrap();
        assert_eq!(ensure_ak(&f.env).await.unwrap(), pem());
        assert_eq!(f.log(), [flush, flush, "tpm2_readpublic", flush, flush]);
        // 작업 디렉터리는 비운다.
        assert!(!f.env.work.join("ak").exists());
    }

    /// quote: 선택을 번호 차례로 넘기고, 서명을 r‖s(앞을 0으로 채움·앞 0 버림)로, PCR 값을 번호 → hex로 바꾼다.
    #[tokio::test]
    async fn a_quote_answers_the_nonce() {
        let f = Fake::new();
        let nonce = "ab".repeat(32);
        let att = quote(&f.env, &nonce, &[7, 0, 4], None).await.unwrap();
        assert_eq!(att.ak_public, pem());
        assert_eq!(att.nonce, nonce);
        assert_eq!(
            STANDARD.decode(&att.quote).unwrap(),
            b"quote-message".to_vec()
        );
        let mut want = vec![0u8];
        want.extend([0x11; 31]);
        want.extend([0x22; 32]);
        assert_eq!(STANDARD.decode(&att.signature).unwrap(), want);
        assert_eq!(att.pcrs.keys().copied().collect::<Vec<_>>(), [0, 4, 7]);
        assert!(att.pcrs.values().all(|v| *v == "aa".repeat(32)));
        assert!(att.at > 0);
        let log = std::fs::read_to_string(f.dir.join("log")).unwrap();
        assert!(
            log.contains(&format!(
                "tpm2_quote -c {AK_HANDLE} -l sha256:0,4,7 -q {nonce} -m "
            )),
            "{log}"
        );
        assert!(log.contains("-F values -g sha256 tcti="), "{log}");
        assert!(!f.env.work.join("quote").exists());
    }

    /// 신원: AK 영역(길이 머리를 떼고)·EK·인증서를 싣고, 비밀이 있으면 정책 세션으로 푼다. 신원·풀기가 실패해도 quote는 낸다.
    #[tokio::test]
    async fn a_quote_carries_the_identity_and_the_activation() {
        let f = Fake::new();
        let att = quote(&f.env, "00", &[0], None).await.unwrap();
        let id = att.identity.unwrap();
        assert_eq!(STANDARD.decode(&id.ak_area).unwrap(), [1, 2, 3, 4]);
        assert_eq!(id.ek_public, pem());
        assert_eq!(id.ek_cert, None);
        assert_eq!(att.activation, None);
        assert!(!f.log().contains(&"tpm2_activatecredential".to_string()));

        std::fs::write(f.dir.join("ek.der"), b"cert").unwrap();
        let blob = STANDARD.encode([0xab, 0xcd]);
        let att = quote(&f.env, "00", &[0], Some(&blob)).await.unwrap();
        assert_eq!(att.identity.unwrap().ek_cert, Some(STANDARD.encode("cert")));
        assert_eq!(att.activation.as_deref(), Some("abcd"));
        let log = f.log();
        let at = |n: &str| log.iter().rposition(|l| l == n).unwrap();
        assert!(at("tpm2_startauthsession") < at("tpm2_policysecret"));
        assert!(at("tpm2_policysecret") < at("tpm2_activatecredential"));
        assert!(!f.env.work.join("identity").exists());

        std::fs::write(f.dir.join("fail-tpm2_activatecredential"), "").unwrap();
        let att = quote(&f.env, "00", &[0], Some(&blob)).await.unwrap();
        assert!(att.identity.is_some() && att.activation.is_none());
        std::fs::write(f.dir.join("ak.tss"), [0, 9, 1]).unwrap();
        let att = quote(&f.env, "00", &[0], Some(&blob)).await.unwrap();
        assert!(att.identity.is_none() && att.activation.is_none());
    }

    /// 실패: hex가 아닌 nonce(명령을 부르지 않음), 빈 선택, 실패한 `tpm2_quote`(표준 오류를 실음), 장치가 없는 장치 TCTI.
    #[tokio::test]
    async fn failures_are_reported() {
        let f = Fake::new();
        assert!(
            quote(&f.env, "-x", &[0], None)
                .await
                .unwrap_err()
                .contains("not hex")
        );
        assert!(f.log().is_empty());
        assert!(
            quote(&f.env, "00", &[], None)
                .await
                .unwrap_err()
                .contains("no PCR")
        );
        std::fs::write(f.dir.join("fail-tpm2_quote"), "").unwrap();
        let err = quote(&f.env, "00", &[0], None).await.unwrap_err();
        assert!(
            err.contains("tpm2_quote failed") && err.contains("tpm2_quote broke"),
            "{err}"
        );
        let mut env = f.env.clone();
        env.tcti = format!("device:{}", f.dir.join("tpmrm0").display());
        assert!(!available(&env));
        assert!(ensure_ak(&env).await.unwrap_err().contains("no TPM"));
        std::fs::write(f.dir.join("tpmrm0"), "").unwrap();
        assert!(available(&env));
        env.tools = Some(f.dir.join("none"));
        assert!(!available(&env));
    }

    #[test]
    fn the_device_of_a_tcti() {
        let env = |tcti: &str| AttestEnv::new(tcti, Path::new("/d")).device();
        assert_eq!(env("device:/dev/tpmrm0"), Some("/dev/tpmrm0".into()));
        assert_eq!(env("device"), Some("/dev/tpm0".into()));
        assert_eq!(env("device:"), Some("/dev/tpm0".into()));
        assert_eq!(env("swtpm:host=127.0.0.1,port=2321"), None);
        assert_eq!(env("devicex"), None);
        assert_eq!(
            AttestEnv::new("x", Path::new("/d")).work,
            PathBuf::from("/d/attest")
        );
    }

    /// `TPMT_SIGNATURE` 풀기: ECDSA·SHA-256만, 잘림·남는 바이트·33바이트 넘는 값은 오류.
    #[test]
    fn signatures_are_parsed_to_r_and_s() {
        let sig = |alg: u16, r: &[u8], s: &[u8]| {
            let mut v = alg.to_be_bytes().to_vec();
            v.extend(TPM_ALG_SHA256.to_be_bytes());
            for x in [r, s] {
                v.extend((x.len() as u16).to_be_bytes());
                v.extend(x);
            }
            v
        };
        let got = parse_signature(&sig(TPM_ALG_ECDSA, &[1; 32], &[2; 32])).unwrap();
        assert_eq!(&got[..32], &[1; 32]);
        assert_eq!(&got[32..], &[2; 32]);
        let got = parse_signature(&sig(TPM_ALG_ECDSA, &[3], &[0, 0, 4])).unwrap();
        assert_eq!(got[31], 3);
        assert_eq!(got[63], 4);
        assert_eq!(got.iter().filter(|b| **b != 0).count(), 2);
        assert!(parse_signature(&sig(0x0014, &[1; 32], &[2; 32])).is_err());
        assert!(parse_signature(&sig(TPM_ALG_ECDSA, &[1; 33], &[2; 32])).is_err());
        let mut long = sig(TPM_ALG_ECDSA, &[1; 32], &[2; 32]);
        long.push(0);
        assert!(parse_signature(&long).is_err());
        let full = sig(TPM_ALG_ECDSA, &[1; 32], &[2; 32]);
        assert!(parse_signature(&full[..full.len() - 1]).is_err());
        assert!(parse_signature(&[0x00]).is_err());
    }
}

/// 실제 swtpm·tpm2-tools(CI `linux-kvm`, 실험실 svc01 — root 필요 없음): AK를 만들고 quote해 리더의 검증이 통과하는지,
/// PCR 4를 extend한 뒤 quote가 `untrusted`·`changed_pcrs [4]`인지, AK를 다시 읽으면 같은지 본다.
/// `cargo test -p orbivisord --features tpm-it --bins attest::real -- --nocapture`
#[cfg(all(test, feature = "tpm-it", target_os = "linux"))]
mod real {
    use super::*;
    use orbivisor_types::attest::verify;
    use orbivisor_types::host_trust::{Challenge, TrustApproval, TrustVerdict};

    const SELECTION: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

    /// `swtpm socket`(TCP, 끝에 죽인다)
    struct Swtpm {
        dir: tempfile::TempDir,
        port: u16,
    }

    impl Swtpm {
        fn start() -> Self {
            let dir = tempfile::tempdir().unwrap();
            // 비어 있는 이웃 포트 둘(서버·제어)
            let port = (0..50)
                .find_map(|_| {
                    let a = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
                    let port = a.local_addr().ok()?.port();
                    std::net::TcpListener::bind(("127.0.0.1", port.checked_add(1)?)).ok()?;
                    Some(port)
                })
                .expect("two free ports");
            let d = dir.path().display().to_string();
            let status = std::process::Command::new("swtpm")
                .args(["socket", "--tpm2", "--tpmstate", &format!("dir={d}")])
                .args(["--server", &format!("type=tcp,port={port}")])
                .args(["--ctrl", &format!("type=tcp,port={}", port + 1)])
                .args(["--flags", "not-need-init,startup-clear", "--daemon"])
                .args(["--pid", &format!("file={d}/pid")])
                .status()
                .expect("swtpm is installed");
            assert!(status.success(), "swtpm: {status}");
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "swtpm does not listen"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            Self { dir, port }
        }

        fn env(&self) -> AttestEnv {
            AttestEnv {
                tcti: format!("swtpm:host=127.0.0.1,port={}", self.port),
                tools: None,
                work: self.dir.path().join("work"),
            }
        }
    }

    impl Drop for Swtpm {
        fn drop(&mut self) {
            if let Ok(pid) = std::fs::read_to_string(self.dir.path().join("pid")) {
                let _ = std::process::Command::new("kill").arg(pid.trim()).status();
            }
        }
    }

    fn nonce() -> String {
        format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
    }

    #[tokio::test]
    async fn quotes_from_swtpm_verify() {
        let tpm = Swtpm::start();
        let env = tpm.env();
        assert!(available(&env), "tpm2-tools are not installed");
        let ak = ensure_ak(&env).await.unwrap();
        println!("{ak}");
        let challenge = Challenge {
            nonce: nonce(),
            issued_at: 1,
        };
        let att = quote(&env, &challenge.nonce, &SELECTION, None)
            .await
            .unwrap();
        println!("{}", serde_json::to_string_pretty(&att).unwrap());
        assert_eq!(att.ak_public, ak);
        assert_eq!(
            verify(None, &challenge, &att, &SELECTION).verdict,
            TrustVerdict::Unapproved
        );
        let approval = TrustApproval {
            ak_public: att.ak_public.clone(),
            pcrs: att.pcrs.clone(),
            approved_at: 1,
            approved_by: "root".into(),
            ek: None,
        };
        let outcome = verify(Some(&approval), &challenge, &att, &SELECTION);
        assert_eq!(outcome.verdict, TrustVerdict::Trusted, "{outcome:?}");

        // PCR 4(부트 로더)를 바꾼다.
        let extended = std::process::Command::new("tpm2_pcrextend")
            .arg(format!("4:sha256={}", "ab".repeat(32)))
            .env("TPM2TOOLS_TCTI", &env.tcti)
            .status()
            .unwrap();
        assert!(extended.success());
        let challenge = Challenge {
            nonce: nonce(),
            issued_at: 2,
        };
        let att = quote(&env, &challenge.nonce, &SELECTION, None)
            .await
            .unwrap();
        let outcome = verify(Some(&approval), &challenge, &att, &SELECTION);
        assert_eq!(outcome.verdict, TrustVerdict::Untrusted, "{outcome:?}");
        assert_eq!(outcome.changed_pcrs, [4]);
        // 지난 challenge의 답은 맞지 않는다.
        let stale = Challenge {
            nonce: nonce(),
            issued_at: 3,
        };
        assert_eq!(
            verify(Some(&approval), &stale, &att, &SELECTION).verdict,
            TrustVerdict::Untrusted
        );
        // AK는 영구 핸들에 남아 같다.
        assert_eq!(ensure_ak(&env).await.unwrap(), ak);
    }

    /// 계획 168: 리더의 `make_credential`을 진짜 TPM 구현이 푼다. 다른 AK 이름으로 잠근 것은 풀지 않는다.
    #[tokio::test]
    async fn swtpm_opens_our_credential_only_for_its_ak() {
        use orbivisor_types::tpm_identity::{check_identity, make_credential};
        let tpm = Swtpm::start();
        let env = tpm.env();
        let att = quote(&env, &nonce(), &SELECTION, None).await.unwrap();
        let id = check_identity(&att.identity.unwrap(), &att.ak_public).unwrap();
        let secret = [0x5a; 32];
        let blob = STANDARD.encode(make_credential(&id, &secret).unwrap());
        let att = quote(&env, &nonce(), &SELECTION, Some(&blob))
            .await
            .unwrap();
        assert_eq!(att.activation, Some(hex::encode(secret)));
        let mut other = id.clone();
        other.ak_name[7] ^= 1;
        let blob = STANDARD.encode(make_credential(&other, &secret).unwrap());
        let att = quote(&env, &nonce(), &SELECTION, Some(&blob))
            .await
            .unwrap();
        assert!(att.identity.is_some());
        assert_eq!(att.activation, None);
    }
}
