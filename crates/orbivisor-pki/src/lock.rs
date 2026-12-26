//! 복구 코드로 클러스터 CA 개인 키를 잠그고 푼다(계획 171 §3).
//!
//! 코드는 무작위 256비트라 느린 해시(argon2id) 없이 HKDF-SHA256으로 충분하다. 브라우저의 WebCrypto도 같은 셈을 한다.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orbivisor_types::ca::LockedCaKey;
use ring::{aead, hkdf};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{ClusterCa, PkiError, fingerprint, key_matches};

const CODE_PREFIX: &str = "OCA1-";
const CODE_BYTES: usize = 32;
const CHECK_BYTES: usize = 2;
const KEY_INFO: &[u8] = b"orbivisor-ca-key-v1";

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("this is not a recovery code; check for a missing or mistyped character")]
    BadCode,
    #[error("the recovery code does not open this cluster's CA key")]
    WrongCode,
    #[error("the unlocked key does not belong to the cluster CA certificate")]
    NotThisCa,
    #[error(transparent)]
    Pki(#[from] PkiError),
}

/// 클러스터 CA의 복구 코드. 만들 때 한 번만 보여 준다.
pub struct RecoveryCode(Zeroizing<[u8; CODE_BYTES]>);

impl fmt::Debug for RecoveryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryCode(<redacted>)")
    }
}

impl RecoveryCode {
    pub fn generate() -> Self {
        let mut code = Zeroizing::new([0u8; CODE_BYTES]);
        getrandom::fill(code.as_mut()).expect("system random source");
        Self(code)
    }

    /// 대소문자·공백·`-`는 가리지 않는다. 검사 글자가 틀리면 [`LockError::BadCode`]
    pub fn parse(text: &str) -> Result<Self, LockError> {
        let mut cleaned = Zeroizing::new(String::with_capacity(text.len()));
        cleaned.extend(
            text.chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .map(|c| c.to_ascii_uppercase()),
        );
        let body = cleaned
            .strip_prefix(CODE_PREFIX.trim_end_matches('-'))
            .ok_or(LockError::BadCode)?;
        let raw = Zeroizing::new(
            data_encoding::BASE32_NOPAD
                .decode(body.as_bytes())
                .map_err(|_| LockError::BadCode)?,
        );
        if raw.len() != CODE_BYTES + CHECK_BYTES {
            return Err(LockError::BadCode);
        }
        let (code, check) = raw.split_at(CODE_BYTES);
        if Sha256::digest(code)[..CHECK_BYTES] != *check {
            return Err(LockError::BadCode);
        }
        let mut out = Zeroizing::new([0u8; CODE_BYTES]);
        out.copy_from_slice(code);
        Ok(Self(out))
    }

    /// 사람이 적어 둘 글자: `OCA1-` + base32(코드 ‖ SHA-256 앞 2바이트)를 네 자씩 `-`로 묶음
    pub fn reveal(&self) -> Zeroizing<String> {
        let mut raw = Zeroizing::new(self.0.to_vec());
        raw.extend_from_slice(&Sha256::digest(self.0.as_slice())[..CHECK_BYTES]);
        let body = Zeroizing::new(data_encoding::BASE32_NOPAD.encode(&raw));
        let mut out = Zeroizing::new(String::with_capacity(
            CODE_PREFIX.len() + body.len() * 5 / 4,
        ));
        out.push_str(CODE_PREFIX);
        for (i, c) in body.chars().enumerate() {
            if i > 0 && i % 4 == 0 {
                out.push('-');
            }
            out.push(c);
        }
        out
    }

    fn key(&self) -> aead::LessSafeKey {
        aead_key(self.0.as_slice(), KEY_INFO)
    }
}

/// `secret`에서 HKDF-SHA256(salt 없음)으로 뽑은 AES-256-GCM 키
pub(crate) fn aead_key(secret: &[u8], info: &[u8]) -> aead::LessSafeKey {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &[]).extract(secret);
    let info = [info];
    let okm = prk
        .expand(&info, &aead::AES_256_GCM)
        .expect("a 32-byte key is a valid HKDF length");
    aead::LessSafeKey::new(aead::UnboundKey::from(okm))
}

/// 무작위 nonce로 잠근 것: base64 (nonce, 암호문 ‖ 태그)
pub(crate) fn seal(key: &aead::LessSafeKey, aad: &[u8], plain: &[u8]) -> (String, String) {
    let mut nonce = [0u8; aead::NONCE_LEN];
    getrandom::fill(&mut nonce).expect("system random source");
    let mut buf = plain.to_vec();
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(aad),
        &mut buf,
    )
    .expect("AES-GCM seal");
    (STANDARD.encode(nonce), STANDARD.encode(buf))
}

/// [`seal`]한 것을 푼다. 키나 `aad`가 다르거나 바뀌었으면 None
pub(crate) fn open(
    key: &aead::LessSafeKey,
    aad: &[u8],
    nonce: &str,
    sealed: &str,
) -> Option<Zeroizing<Vec<u8>>> {
    let nonce: [u8; aead::NONCE_LEN] = STANDARD.decode(nonce).ok()?.try_into().ok()?;
    let mut buf = Zeroizing::new(STANDARD.decode(sealed).ok()?);
    let len = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(aad),
            &mut buf,
        )
        .ok()?
        .len();
    buf.truncate(len);
    Some(buf)
}

/// 잠근 키가 어느 클러스터의 어느 CA 것인지: 클러스터 id ‖ CA 지문
fn aad(cluster: Uuid, ca_cert_pem: &str) -> Result<Vec<u8>, LockError> {
    let mut out = cluster.as_bytes().to_vec();
    out.extend_from_slice(fingerprint(ca_cert_pem)?.as_bytes());
    Ok(out)
}

/// `ca`의 개인 키를 `code`로 잠근다.
pub fn lock(ca: &ClusterCa, code: &RecoveryCode, cluster: Uuid) -> Result<LockedCaKey, LockError> {
    if key_matches(&ca.cert_pem, &ca.key_pem) != Some(true) {
        return Err(LockError::NotThisCa);
    }
    let (nonce, sealed) = seal(
        &code.key(),
        &aad(cluster, &ca.cert_pem)?,
        ca.key_pem.as_bytes(),
    );
    Ok(LockedCaKey { nonce, sealed })
}

/// 잠근 키를 풀어 `ca_cert_pem`(믿는 CA 인증서)의 CA를 돌려준다. 키가 그 인증서와 짝이 아니면 거절한다.
pub fn unlock(
    locked: &LockedCaKey,
    code: &RecoveryCode,
    cluster: Uuid,
    ca_cert_pem: &str,
) -> Result<ClusterCa, LockError> {
    let plain = open(
        &code.key(),
        &aad(cluster, ca_cert_pem)?,
        &locked.nonce,
        &locked.sealed,
    )
    .ok_or(LockError::WrongCode)?;
    let key_pem = std::str::from_utf8(&plain).map_err(|_| LockError::NotThisCa)?;
    if key_matches(ca_cert_pem, key_pem) != Some(true) {
        return Err(LockError::NotThisCa);
    }
    Ok(ClusterCa {
        cert_pem: ca_cert_pem.to_string(),
        key_pem: key_pem.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locked() -> (ClusterCa, RecoveryCode, Uuid, LockedCaKey) {
        let ca = ClusterCa::generate("prod").unwrap();
        let (code, cluster) = (RecoveryCode::generate(), Uuid::now_v7());
        let key = lock(&ca, &code, cluster).unwrap();
        (ca, code, cluster, key)
    }

    #[test]
    fn a_code_reads_back_in_any_case_and_spacing() {
        let (ca, code, cluster, key) = locked();
        let text = code.reveal();
        assert!(text.starts_with("OCA1-"), "{}", text.len());
        for typed in [
            text.to_string(),
            format!("\n  {} \n\n", text.to_lowercase()),
            text.replace('-', ""),
            text.replace('-', " "),
        ] {
            let back = RecoveryCode::parse(&typed).unwrap();
            let open = unlock(&key, &back, cluster, &ca.cert_pem).unwrap();
            assert_eq!(open.key_pem, ca.key_pem);
        }
    }

    #[test]
    fn one_wrong_letter_is_a_bad_code() {
        let text = RecoveryCode::generate().reveal().to_string();
        let i = 10;
        let other = if &text[i..=i] == "A" { "B" } else { "A" };
        let typo = format!("{}{other}{}", &text[..i], &text[i + 1..]);
        for bad in [
            typo.as_str(),
            "",
            "OCA1-",
            "OPK1-AAAA",
            &text[..text.len() - 1],
        ] {
            assert!(
                matches!(RecoveryCode::parse(bad), Err(LockError::BadCode)),
                "{bad}"
            );
        }
    }

    #[test]
    fn another_code_does_not_unlock() {
        let (ca, _, cluster, key) = locked();
        let other = RecoveryCode::generate();
        assert!(matches!(
            unlock(&key, &other, cluster, &ca.cert_pem),
            Err(LockError::WrongCode)
        ));
    }

    #[test]
    fn a_swapped_certificate_or_cluster_does_not_unlock() {
        let (ca, code, cluster, key) = locked();
        let twin = ClusterCa::generate("prod").unwrap();
        assert!(unlock(&key, &code, cluster, &twin.cert_pem).is_err());
        assert!(unlock(&key, &code, Uuid::now_v7(), &ca.cert_pem).is_err());
        let mixed = ClusterCa {
            cert_pem: ca.cert_pem,
            key_pem: twin.key_pem,
        };
        assert!(matches!(
            lock(&mixed, &code, cluster),
            Err(LockError::NotThisCa)
        ));
    }

    #[test]
    fn the_locked_key_has_no_plain_key_bytes() {
        let (ca, code, cluster, key) = locked();
        let sealed = STANDARD.decode(&key.sealed).unwrap();
        for line in ca.key_pem.lines().filter(|l| !l.is_empty()) {
            assert!(!sealed.windows(line.len()).any(|w| w == line.as_bytes()));
        }
        assert_ne!(key, lock(&ca, &code, cluster).unwrap());
    }

    #[test]
    fn debug_hides_the_code() {
        let code = RecoveryCode::generate();
        assert_eq!(format!("{code:?}"), "RecoveryCode(<redacted>)");
    }
}
