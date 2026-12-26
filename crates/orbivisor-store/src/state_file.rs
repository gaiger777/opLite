//! 클러스터 상태 백업 파일 `.osb`(계획 143-2). Raft 스냅숏 본문을 상태 백업 전용 키로 AES-256-GCM 봉인한다.
//!
//! 바이트 꼴: `b"OSB1\n"` ‖ u32 BE 머리 길이(64 KiB 이하) ‖ 머리 JSON ‖ nonce 12(무작위) ‖ 암호문 ‖ 태그 16.
//! 연관 데이터는 암호문 앞의 모든 바이트다 — 머리를 바꾸거나 다른 파일의 머리를 붙이면 풀리지 않는다. 머리는 키 없이
//! 읽을 수 있다(목록·복구 전 확인).
//!
//! 저장된 비밀을 잠근 클러스터(계획 172)는 머리의 판이 2이고, 봉인한 본문이 u32 BE 키 수 ‖ 32바이트 키들 ‖ 스냅숏이다. 스냅숏 안의
//! 비밀을 푸는 키이므로 이 파일 하나로 되살릴 수 있다. 옛 판은 2를 거절한다(그 스냅숏의 비밀을 풀 줄도 모른다).

use ring::digest;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::crypto::{MasterKey, NONCE_BYTES, StoreKeys, TAG_BYTES};

/// 파일 머리의 마법 바이트
pub const MAGIC: &[u8] = b"OSB1\n";
/// 머리의 형식 판
pub const FORMAT: u32 = 1;
/// 저장된 비밀의 키가 본문에 든 형식 판
pub const FORMAT_WITH_KEYS: u32 = 2;
const KEY_BYTES: usize = 32;
/// 머리 JSON 길이 상한
pub const MAX_HEADER: usize = 64 * 1024;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StateFileError {
    #[error("not an Orbivisor state backup file")]
    BadMagic,
    #[error("the state backup header is larger than {MAX_HEADER} bytes")]
    TooLarge,
    #[error("the state backup header is not valid: {0}")]
    BadHeader(String),
    #[error(
        "the key does not open this state backup (wrong recovery key, or the file was changed)"
    )]
    WrongKey,
    #[error("the state backup content does not match its SHA-256")]
    Digest,
    #[error("the keys inside the state backup are cut off")]
    BadKeys,
}

/// 파일 머리. 비밀은 없다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateFileHeader {
    /// [`FORMAT`] 또는 [`FORMAT_WITH_KEYS`]. [`encode`]가 채운다.
    pub format: u32,
    pub cluster_id: Uuid,
    pub cluster_name: String,
    /// 만든 때(unix 초)
    pub created_at: u64,
    pub last_log_index: u64,
    pub last_log_term: u64,
    /// 스냅숏 본문의 스키마 판(`orbivisor_cluster::store::SCHEMA_VERSION`)
    pub schema_version: u32,
    pub orbivisord_version: String,
    /// 평문 SHA-256(16진). [`encode`]가 채운다.
    pub sha256: String,
    /// 키 지문(`ab:cd:…`). [`encode`]가 채운다.
    pub key_fingerprint: String,
}

/// 봉인한다. 머리의 `format`·`sha256`·`key_fingerprint`는 여기서 채운다.
pub fn encode(h: &StateFileHeader, plain: &[u8], key: &MasterKey) -> Vec<u8> {
    seal_body(h, FORMAT, plain, key)
}

/// 저장된 비밀의 키들과 함께 봉인한다(계획 172).
pub fn encode_with_keys(
    h: &StateFileHeader,
    plain: &[u8],
    secret_keys: &[Zeroizing<[u8; KEY_BYTES]>],
    key: &MasterKey,
) -> Vec<u8> {
    // 자리를 미리 잡는다: 늘리며 옮기면 지우지 않은 사본이 남는다.
    let mut body = Zeroizing::new(Vec::with_capacity(
        4 + secret_keys.len() * KEY_BYTES + plain.len(),
    ));
    body.extend_from_slice(&(secret_keys.len() as u32).to_be_bytes());
    for k in secret_keys {
        body.extend_from_slice(&k[..]);
    }
    body.extend_from_slice(plain);
    seal_body(h, FORMAT_WITH_KEYS, &body, key)
}

fn seal_body(h: &StateFileHeader, format: u32, plain: &[u8], key: &MasterKey) -> Vec<u8> {
    let keys = StoreKeys::new(key);
    let header = StateFileHeader {
        format,
        sha256: hex::encode(digest::digest(&digest::SHA256, plain)),
        key_fingerprint: keys.fingerprint().to_string(),
        ..h.clone()
    };
    let head = serde_json::to_vec(&header).expect("header serializes");
    let mut nonce = [0u8; NONCE_BYTES];
    getrandom::fill(&mut nonce).expect("system random source");
    let mut out =
        Vec::with_capacity(MAGIC.len() + 4 + head.len() + NONCE_BYTES + plain.len() + TAG_BYTES);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(head.len() as u32).to_be_bytes());
    out.extend_from_slice(&head);
    out.extend_from_slice(&nonce);
    let sealed = keys.seal(nonce, &out, plain);
    out.extend_from_slice(&sealed);
    out
}

/// 머리와 머리가 끝나는 곳
fn split_header(bytes: &[u8]) -> Result<(StateFileHeader, usize), StateFileError> {
    let rest = bytes.strip_prefix(MAGIC).ok_or(StateFileError::BadMagic)?;
    let len: [u8; 4] = rest
        .get(..4)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| StateFileError::BadHeader("the file ends before the header".into()))?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_HEADER {
        return Err(StateFileError::TooLarge);
    }
    let head = rest
        .get(4..4 + len)
        .ok_or_else(|| StateFileError::BadHeader("the file ends inside the header".into()))?;
    let header: StateFileHeader =
        serde_json::from_slice(head).map_err(|e| StateFileError::BadHeader(e.to_string()))?;
    if !(FORMAT..=FORMAT_WITH_KEYS).contains(&header.format) {
        return Err(StateFileError::BadHeader(format!(
            "format {} is not supported (this build reads up to {FORMAT_WITH_KEYS})",
            header.format
        )));
    }
    Ok((header, MAGIC.len() + 4 + len))
}

/// 키 없이 머리만 읽는다(머리는 아직 확인되지 않은 값이다 — 믿으려면 [`decode`]).
pub fn read_header(bytes: &[u8]) -> Result<StateFileHeader, StateFileError> {
    split_header(bytes).map(|(h, _)| h)
}

/// 푼 상태 백업
pub struct StateFile {
    pub header: StateFileHeader,
    /// 스냅숏 본문
    pub plain: Zeroizing<Vec<u8>>,
    /// 스냅숏 안의 비밀을 푸는 키들. 잠그지 않은 클러스터의 백업에는 없다.
    pub secret_keys: Vec<Zeroizing<[u8; KEY_BYTES]>>,
}

/// 풀고 머리·내용을 확인한 뒤 본문의 키를 가른다.
pub fn decode_with_keys(bytes: &[u8], key: &MasterKey) -> Result<StateFile, StateFileError> {
    let (header, body) = decode(bytes, key)?;
    let mut plain = Zeroizing::new(body);
    let mut secret_keys = Vec::new();
    if header.format == FORMAT_WITH_KEYS {
        let (count, rest) = plain
            .split_first_chunk::<4>()
            .ok_or(StateFileError::BadKeys)?;
        let len = (u32::from_be_bytes(*count) as usize)
            .checked_mul(KEY_BYTES)
            .filter(|len| *len <= rest.len())
            .ok_or(StateFileError::BadKeys)?;
        for k in rest[..len].as_chunks::<KEY_BYTES>().0 {
            secret_keys.push(Zeroizing::new(*k));
        }
        plain = Zeroizing::new(rest[len..].to_vec());
    }
    Ok(StateFile {
        header,
        plain,
        secret_keys,
    })
}

/// 풀고 머리·내용을 확인한다. 본문은 봉인된 그대로다(판 2면 앞에 키들이 있다 — [`decode_with_keys`]).
pub fn decode(bytes: &[u8], key: &MasterKey) -> Result<(StateFileHeader, Vec<u8>), StateFileError> {
    let (header, end) = split_header(bytes)?;
    let nonce: [u8; NONCE_BYTES] = bytes
        .get(end..end + NONCE_BYTES)
        .and_then(|b| b.try_into().ok())
        .ok_or(StateFileError::WrongKey)?;
    let aad = &bytes[..end + NONCE_BYTES];
    let plain = StoreKeys::new(key)
        .open(nonce, aad, &bytes[end + NONCE_BYTES..])
        .ok_or(StateFileError::WrongKey)?;
    if hex::encode(digest::digest(&digest::SHA256, &plain)) != header.sha256 {
        return Err(StateFileError::Digest);
    }
    Ok((header, plain))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> StateFileHeader {
        StateFileHeader {
            format: FORMAT,
            cluster_id: Uuid::from_u128(7),
            cluster_name: "lab".into(),
            created_at: 1_700_000_000,
            last_log_index: 42,
            last_log_term: 3,
            schema_version: 1,
            orbivisord_version: "0.1.0".into(),
            sha256: String::new(),
            key_fingerprint: String::new(),
        }
    }

    const PLAIN: &[u8] = br#"{"schema_version":1,"objects":[]}"#;

    #[test]
    fn round_trip() {
        let key = MasterKey::generate();
        let file = encode(&header(), PLAIN, &key);
        let (h, plain) = decode(&file, &key).unwrap();
        assert_eq!(plain, PLAIN);
        assert_eq!(h.cluster_id, Uuid::from_u128(7));
        assert_eq!(h.key_fingerprint, StoreKeys::new(&key).fingerprint());
        assert_eq!(h.sha256.len(), 64);
        // nonce는 무작위 — 같은 내용도 다른 파일
        assert_ne!(file, encode(&header(), PLAIN, &key));
    }

    #[test]
    fn keys_travel_inside_the_sealed_body() {
        let key = MasterKey::generate();
        let secret = [Zeroizing::new([0xa1; 32]), Zeroizing::new([0xb2; 32])];
        let file = encode_with_keys(&header(), PLAIN, &secret, &key);
        assert!(!file.windows(8).any(|w| w == [0xa1; 8] || w == [0xb2; 8]));
        assert_eq!(read_header(&file).unwrap().format, FORMAT_WITH_KEYS);
        let got = decode_with_keys(&file, &key).unwrap();
        assert_eq!(got.plain[..], *PLAIN);
        assert_eq!(got.secret_keys, secret);
        // 키 없는 파일(옛 판이 만든 것도)
        let got = decode_with_keys(&encode(&header(), PLAIN, &key), &key).unwrap();
        assert_eq!((got.header.format, got.secret_keys.len()), (FORMAT, 0));
        assert_eq!(got.plain[..], *PLAIN);
        // 키를 가진 쪽이 잘못 쓴 키 수
        for body in [&[0u8, 0][..], &[0, 0, 0, 9, 1], &[0xff; 40]] {
            let file = seal_body(&header(), FORMAT_WITH_KEYS, body, &key);
            assert!(matches!(
                decode_with_keys(&file, &key),
                Err(StateFileError::BadKeys)
            ));
        }
    }

    #[test]
    fn tampered_header_fails() {
        let key = MasterKey::generate();
        let mut file = encode(&header(), PLAIN, &key);
        let at = file
            .windows(3)
            .position(|w| w == b"lab")
            .expect("cluster name in header");
        file[at] = b'L';
        assert_eq!(decode(&file, &key), Err(StateFileError::WrongKey));
    }

    #[test]
    fn other_key_fails() {
        let file = encode(&header(), PLAIN, &MasterKey::generate());
        assert_eq!(
            decode(&file, &MasterKey::generate()),
            Err(StateFileError::WrongKey)
        );
    }

    #[test]
    fn truncated_fails() {
        let key = MasterKey::generate();
        let file = encode(&header(), PLAIN, &key);
        for cut in [
            0,
            3,
            MAGIC.len() + 2,
            MAGIC.len() + 10,
            file.len() - 20,
            file.len() - 1,
        ] {
            assert!(decode(&file[..cut], &key).is_err(), "cut at {cut}");
        }
        assert_eq!(decode(b"PK\x03\x04", &key), Err(StateFileError::BadMagic));
        let mut big = MAGIC.to_vec();
        big.extend_from_slice(&(MAX_HEADER as u32 + 1).to_be_bytes());
        assert_eq!(read_header(&big), Err(StateFileError::TooLarge));
    }

    #[test]
    fn header_readable_without_key() {
        let file = encode(&header(), PLAIN, &MasterKey::generate());
        let h = read_header(&file).unwrap();
        assert_eq!(h.cluster_id, Uuid::from_u128(7));
        assert_eq!(h.last_log_index, 42);
    }

    #[test]
    fn digest_checked() {
        // 머리의 SHA-256이 틀린 채로 봉인된 파일(키를 가진 쪽이 잘못 썼을 때) — 태그는 맞아도 거절
        let key = MasterKey::generate();
        let keys = StoreKeys::new(&key);
        let h = StateFileHeader {
            sha256: "00".repeat(32),
            key_fingerprint: keys.fingerprint().to_string(),
            ..header()
        };
        let head = serde_json::to_vec(&h).unwrap();
        let mut file = MAGIC.to_vec();
        file.extend_from_slice(&(head.len() as u32).to_be_bytes());
        file.extend_from_slice(&head);
        let nonce = [9u8; NONCE_BYTES];
        file.extend_from_slice(&nonce);
        let sealed = keys.seal(nonce, &file, PLAIN);
        file.extend_from_slice(&sealed);
        assert_eq!(decode(&file, &key), Err(StateFileError::Digest));
    }
}
