//! 디스크 키 감싸기(계획 103 설계 §2). DEK(볼륨·vTPM마다 무작위 32바이트)를 공급자의 KEK로 AES-256-GCM 감싼다 — 붙는
//! 자료는 볼륨(또는 VM) id와 용도(`disk`·`tpm`)라 다른 볼륨·용도의 기록으로 옮겨 붙이면 풀리지 않는다. 키는 버릴 때
//! 메모리에서 지운다(`zeroize`). QEMU LUKS 문구는 UTF-8이어야 해서 DEK의 base64 글을 문구로 쓴다([`Dek::passphrase`]).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::{aead, hmac};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::key_provider::VolumeEncryption;

/// 키 길이(AES-256)
pub const KEY_BYTES: usize = 32;
/// AES-256-GCM nonce 길이
const NONCE_BYTES: usize = 12;
/// 붙는 자료의 머리
const AAD_PREFIX: &[u8] = b"orbivisor-dek v1";
/// KEK id를 셈하는 HMAC 글
const KEK_ID_MESSAGE: &[u8] = b"orbivisor kek id";

/// DEK의 쓰임(붙는 자료에 들어간다)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// 볼륨(LUKS 문구)
    Disk,
    /// VM의 vTPM 상태(swtpm `--key`)
    Tpm,
}

impl Purpose {
    fn as_str(self) -> &'static str {
        match self {
            Purpose::Disk => "disk",
            Purpose::Tpm => "tpm",
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DiskKeyError {
    #[error("the wrapped key is not valid base64 of the right length")]
    Malformed,
    #[error(
        "the wrapped key does not open with this key encryption key (wrong key, volume or purpose)"
    )]
    Unwrap,
}

/// 키 암호화 키. `Debug`는 값을 보이지 않고 버릴 때 지운다.
#[derive(Clone, PartialEq, Eq)]
pub struct Kek([u8; KEY_BYTES]);

/// 데이터 키. `Debug`는 값을 보이지 않고 버릴 때 지운다.
#[derive(Clone, PartialEq, Eq)]
pub struct Dek([u8; KEY_BYTES]);

macro_rules! secret_key {
    ($t:ident) => {
        impl $t {
            /// 새 무작위 키
            pub fn generate() -> Self {
                let mut k = [0u8; KEY_BYTES];
                ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut k)
                    .expect("system random source");
                Self(k)
            }

            pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
                Self(bytes)
            }

            pub fn as_bytes(&self) -> &[u8; KEY_BYTES] {
                &self.0
            }
        }

        impl std::fmt::Debug for $t {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($t), "(<redacted>)"))
            }
        }

        impl Drop for $t {
            fn drop(&mut self) {
                self.0.zeroize();
            }
        }
    };
}

secret_key!(Kek);
secret_key!(Dek);

impl Kek {
    /// KEK의 id: HMAC-SHA256(KEK, 고정 글) 앞 12바이트의 16진(`kek-…`). 키를 알려 주지 않고, 복구 키로 되살린 KEK가
    /// 공급자의 것인지 이것으로 본다.
    pub fn id(&self) -> String {
        let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &self.0), KEK_ID_MESSAGE);
        let hex: String = tag.as_ref()[..12]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("kek-{hex}")
    }

    pub(crate) fn aead(&self) -> aead::LessSafeKey {
        aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, &self.0).expect("32-byte AES key"),
        )
    }

    /// `dek`를 감싼 기록(공급자 `provider`, 이 KEK의 id). `id`는 볼륨(또는 VM) id다.
    pub fn wrap(&self, provider: &str, dek: &Dek, id: Uuid, purpose: Purpose) -> VolumeEncryption {
        let mut nonce = [0u8; NONCE_BYTES];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
            .expect("system random source");
        let mut buf = dek.0.to_vec();
        self.aead()
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(aad(id, purpose)),
                &mut buf,
            )
            .expect("AES-GCM seal");
        let wrapped = STANDARD.encode(&buf);
        buf.zeroize();
        VolumeEncryption {
            provider: provider.to_string(),
            kek_id: self.id(),
            wrapped,
            nonce: STANDARD.encode(nonce),
            shared_from: None,
        }
    }

    /// `enc`의 DEK를 푼다. 다른 KEK·볼륨·용도면 실패한다.
    pub fn unwrap(
        &self,
        enc: &VolumeEncryption,
        id: Uuid,
        purpose: Purpose,
    ) -> Result<Dek, DiskKeyError> {
        let nonce: [u8; NONCE_BYTES] = STANDARD
            .decode(&enc.nonce)
            .ok()
            .and_then(|n| n.try_into().ok())
            .ok_or(DiskKeyError::Malformed)?;
        let mut buf = Zeroizing::new(
            STANDARD
                .decode(&enc.wrapped)
                .map_err(|_| DiskKeyError::Malformed)?,
        );
        let plain = self
            .aead()
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(aad(id, purpose)),
                &mut buf,
            )
            .map_err(|_| DiskKeyError::Unwrap)?;
        let key: [u8; KEY_BYTES] = (&*plain).try_into().map_err(|_| DiskKeyError::Malformed)?;
        Ok(Dek(key))
    }
}

impl Dek {
    /// QEMU `secret` 객체의 LUKS 문구: DEK의 base64 글(QEMU는 문구가 UTF-8이어야 한다)
    pub fn passphrase(&self) -> Zeroizing<String> {
        Zeroizing::new(STANDARD.encode(self.0))
    }
}

/// 노드가 가진 KEK를 찾는다(계획 103 — opld의 KEK 고리). VM을 켜는 쪽이 볼륨의 DEK를 풀 때 쓴다.
pub trait KekLookup: Send + Sync {
    fn kek(&self, kek_id: &str) -> Option<Kek>;
}

/// 디스크 LUKS 문구(DEK의 base64 글, [`Dek::passphrase`]) — 노드가 풀어 드라이버에 넘긴다. 직렬화하지 않고(실행 정의의
/// 칸은 `#[serde(skip)]`) `Debug`는 값을 보이지 않으며 버릴 때 지운다.
#[derive(Clone, PartialEq, Eq)]
pub struct DiskSecret(Zeroizing<String>);

impl DiskSecret {
    pub fn new(passphrase: Zeroizing<String>) -> Self {
        Self(passphrase)
    }

    /// 문구 글(QEMU `secret` 객체·qemu-img 비밀 파일에만 쓴다)
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl From<&Dek> for DiskSecret {
    fn from(dek: &Dek) -> Self {
        Self(dek.passphrase())
    }
}

impl std::fmt::Debug for DiskSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DiskSecret(<redacted>)")
    }
}

/// 붙는 자료: 머리 ‖ 0 ‖ 용도 ‖ 0 ‖ id(16바이트)
fn aad(id: Uuid, purpose: Purpose) -> Vec<u8> {
    let mut a = Vec::with_capacity(AAD_PREFIX.len() + 22);
    a.extend_from_slice(AAD_PREFIX);
    a.push(0);
    a.extend_from_slice(purpose.as_str().as_bytes());
    a.push(0);
    a.extend_from_slice(id.as_bytes());
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_then_unwrap_gives_the_same_key() {
        let kek = Kek::generate();
        let dek = Dek::generate();
        let id = Uuid::now_v7();
        let enc = kek.wrap("p", &dek, id, Purpose::Disk);
        assert_eq!(enc.provider, "p");
        assert_eq!(enc.kek_id, kek.id());
        assert!(!enc.wrapped.contains(&*dek.passphrase()));
        assert_eq!(kek.unwrap(&enc, id, Purpose::Disk).unwrap(), dek);
        // 같은 DEK도 감쌀 때마다 nonce가 달라 암호문이 다르다.
        let again = kek.wrap("p", &dek, id, Purpose::Disk);
        assert_ne!(again.wrapped, enc.wrapped);
        assert_eq!(kek.unwrap(&again, id, Purpose::Disk).unwrap(), dek);
    }

    #[test]
    fn wrong_kek_volume_or_purpose_fails() {
        let kek = Kek::generate();
        let dek = Dek::generate();
        let id = Uuid::now_v7();
        let enc = kek.wrap("p", &dek, id, Purpose::Disk);
        assert_eq!(
            Kek::generate().unwrap(&enc, id, Purpose::Disk),
            Err(DiskKeyError::Unwrap)
        );
        assert_eq!(
            kek.unwrap(&enc, Uuid::now_v7(), Purpose::Disk),
            Err(DiskKeyError::Unwrap)
        );
        assert_eq!(
            kek.unwrap(&enc, id, Purpose::Tpm),
            Err(DiskKeyError::Unwrap)
        );
        let mut bad = enc.clone();
        bad.nonce = "AAAA".into();
        assert_eq!(
            kek.unwrap(&bad, id, Purpose::Disk),
            Err(DiskKeyError::Malformed)
        );
        let mut redacted = enc;
        redacted.redact();
        assert_eq!(
            kek.unwrap(&redacted, id, Purpose::Disk),
            Err(DiskKeyError::Malformed)
        );
    }

    #[test]
    fn passphrase_is_utf8_base64_and_debug_hides_keys() {
        let dek = Dek::from_bytes([0xff; KEY_BYTES]);
        let p = dek.passphrase();
        assert!(p.is_ascii());
        assert_eq!(
            STANDARD.decode(p.as_bytes()).unwrap(),
            vec![0xff; KEY_BYTES]
        );
        assert_eq!(format!("{dek:?}"), "Dek(<redacted>)");
        assert_eq!(
            format!("{:?}", DiskSecret::from(&dek)),
            "DiskSecret(<redacted>)"
        );
        assert_eq!(DiskSecret::from(&dek).expose(), &*p);
        assert_eq!(format!("{:?}", Kek::from_bytes([1; 32])), "Kek(<redacted>)");
    }

    #[test]
    fn kek_id_is_stable_and_differs_per_key() {
        let a = Kek::from_bytes([7; KEY_BYTES]);
        assert_eq!(a.id(), Kek::from_bytes([7; KEY_BYTES]).id());
        assert_ne!(a.id(), Kek::from_bytes([8; KEY_BYTES]).id());
        assert!(
            a.id().starts_with("kek-") && a.id().len() == 4 + 24,
            "{}",
            a.id()
        );
    }
}
