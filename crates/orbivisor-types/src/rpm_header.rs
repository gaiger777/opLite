//! RPM 헤더의 서명 확인(계획 170) — 순수 함수. `rpmdb --exportdb`가 내보낸 설치된 꾸러미의 헤더에서, 관리자가 믿는 키가 서명한
//! 파일 sha256만 꺼낸다([`verify`]).
//!
//! 설치된 헤더 = 머리 16바이트 + 항목 16바이트씩 + 자료. 첫 항목(`HEADERIMMUTABLE`)이 꾸러미를 만들 때의 원래 영역을 가리키고, 그
//! 뒤에 설치 때 덧붙인 항목이 온다. 서명은 원래 영역만 덮으므로 이름·해시는 **영역 안에서만** 읽고, 서명 자체는 덧붙은 항목
//! (`RSAHEADER`)에서 읽는다.
//!
//! 키는 OpenPGP v4 RSA의 **기본 키**만 받는다: 하위 키는 묶음 서명을 따로 봐야 하고, 쓰는 배포판(Rocky·EPEL·CentOS SIG)은 기본 키로
//! 서명한다. 바이트는 모두 big-endian이다.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use ring::signature::{
    RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_2048_8192_SHA512, RsaParameters, RsaPublicKeyComponents,
};

use crate::attest::hex;

const HEADER_MAGIC: [u8; 8] = [0x8e, 0xad, 0xe8, 0x01, 0, 0, 0, 0];
/// 머리(magic 8 + 항목 수 4 + 자료 길이 4)
const INTRO: usize = 16;
/// 항목 하나(태그·꼴·자리·개수)
const ENTRY: usize = 16;
/// rpm의 한도(`hdrblobInit`): 항목 65,535개, 자료 256 MiB. 자료는 여기서 더 작게 둔다.
const MAX_ENTRIES: usize = 0xffff;
const MAX_DATA: usize = 64 << 20;
/// 공개 키 글의 상한
pub const MAX_KEY: usize = 64 * 1024;

const TAG_IMMUTABLE: u32 = 63;
const TAG_RSA_HEADER: u32 = 268;
const TAG_NAME: u32 = 1000;
const TAG_VERSION: u32 = 1001;
const TAG_RELEASE: u32 = 1002;
const TAG_ARCH: u32 = 1022;
const TAG_FILE_DIGESTS: u32 = 1035;
const TAG_FILE_DIGEST_ALGO: u32 = 5011;

const TYPE_INT32: u32 = 4;
const TYPE_STRING: u32 = 6;
const TYPE_BIN: u32 = 7;
const TYPE_STRING_ARRAY: u32 = 8;

/// OpenPGP 해시 번호(SHA-256) — `FILEDIGESTALGO`도 같은 번호를 쓴다.
const PGP_SHA256: u8 = 8;
const PGP_SHA512: u8 = 10;
const PGP_RSA: u8 = 1;

/// 꾸러미에 서명하는 공개 키(OpenPGP v4 RSA 기본 키)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgpKey {
    /// v4 지문(sha1 hex 40자, 소문자)
    pub fingerprint: String,
    /// 첫 사용자 이름(없으면 빈 글). 키를 가진 쪽이 쓴 글이다.
    pub name: String,
    n: Vec<u8>,
    e: Vec<u8>,
}

/// 서명이 맞는 꾸러미
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// `이름-판-릴리스.아키텍처`
    pub nevra: String,
    /// 서명한 키의 지문
    pub key: String,
    /// 파일의 sha256(디렉터리·링크는 뺌). 해시 꼴이 sha256이 아니면 비었다.
    pub digests: Vec<[u8; 32]>,
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
    if rest.len() < n {
        return Err("truncated".into());
    }
    let (head, tail) = rest.split_at(n);
    *rest = tail;
    Ok(head)
}

fn be32(b: &[u8]) -> usize {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize
}

fn be16(b: &[u8]) -> usize {
    usize::from(u16::from_be_bytes([b[0], b[1]]))
}

/// OpenPGP 패킷 하나(꼬리표, 본문)
fn packet<'a>(rest: &mut &'a [u8]) -> Result<(u8, &'a [u8]), String> {
    let head = take(rest, 1)?[0];
    if head & 0x80 == 0 {
        return Err("not an OpenPGP packet".into());
    }
    let (tag, len) = if head & 0x40 == 0 {
        // 옛 꼴
        let len = match head & 3 {
            0 => usize::from(take(rest, 1)?[0]),
            1 => be16(take(rest, 2)?),
            2 => be32(take(rest, 4)?),
            _ => return Err("an OpenPGP packet without a length".into()),
        };
        ((head >> 2) & 0x0f, len)
    } else {
        let first = usize::from(take(rest, 1)?[0]);
        let len = match first {
            0..=191 => first,
            192..=223 => ((first - 192) << 8) + usize::from(take(rest, 1)?[0]) + 192,
            255 => be32(take(rest, 4)?),
            _ => return Err("a partial OpenPGP packet".into()),
        };
        (head & 0x3f, len)
    };
    Ok((tag, take(rest, len)?))
}

/// 여러 자리 정수(비트 수 u16 + 바이트), 앞의 0은 뺀다.
fn mpi<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], String> {
    let bits = be16(take(rest, 2)?);
    let bytes = take(rest, bits.div_ceil(8))?;
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    Ok(&bytes[zeros..])
}

impl PgpKey {
    /// ASCII 공개 키(`-----BEGIN PGP PUBLIC KEY BLOCK-----`)의 기본 키
    pub fn parse(armored: &str) -> Result<Self, String> {
        if armored.len() > MAX_KEY {
            return Err("the public key is too long".into());
        }
        let body: String = armored
            .lines()
            .map(str::trim)
            .skip_while(|l| *l != "-----BEGIN PGP PUBLIC KEY BLOCK-----")
            // 머리말(`Version:` 같은 줄)은 빈 줄에서 끝난다.
            .skip_while(|l| !l.is_empty())
            .skip(1)
            .take_while(|l| !l.starts_with('=') && !l.starts_with('-'))
            .collect();
        let bytes = STANDARD
            .decode(body)
            .map_err(|_| "the public key is not base64")?;
        let mut rest = bytes.as_slice();
        let (tag, key) = packet(&mut rest).map_err(|e| format!("the public key: {e}"))?;
        if tag != 6 {
            return Err("not an OpenPGP public key".into());
        }
        let mut k = key;
        let head = take(&mut k, 6).map_err(|e| format!("the public key: {e}"))?;
        if head[0] != 4 || head[5] != PGP_RSA {
            return Err("only OpenPGP v4 RSA keys are supported".into());
        }
        let n = mpi(&mut k)?.to_vec();
        let e = mpi(&mut k)?.to_vec();
        let len = u16::try_from(key.len()).map_err(|_| "the public key is too long")?;
        let hashed = [&[0x99][..], &len.to_be_bytes(), key].concat();
        let name = match packet(&mut rest) {
            Ok((13, id)) => String::from_utf8_lossy(id)
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect(),
            _ => String::new(),
        };
        Ok(Self {
            fingerprint: hex(digest(&SHA1_FOR_LEGACY_USE_ONLY, &hashed).as_ref()),
            name,
            n,
            e,
        })
    }
}

/// 지문 꼴인지(소문자 hex 40자)
pub fn is_fingerprint(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 헤더 하나의 길이(머리에 적힌 대로)
fn header_len(bytes: &[u8]) -> Result<usize, String> {
    if bytes.len() < INTRO {
        return Err("the RPM header is truncated".into());
    }
    if bytes[..8] != HEADER_MAGIC {
        return Err("not an RPM header".into());
    }
    let (entries, data) = (be32(&bytes[8..12]), be32(&bytes[12..16]));
    if entries == 0 || entries > MAX_ENTRIES || data > MAX_DATA {
        return Err("the RPM header has an impossible size".into());
    }
    Ok(INTRO + entries * ENTRY + data)
}

/// `rpmdb --exportdb`의 출력을 헤더로 나눈다.
pub fn split_export(bytes: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut rest = bytes;
    let mut out = Vec::new();
    while !rest.is_empty() {
        let len = header_len(rest)?;
        out.push(take(&mut rest, len).map_err(|_| "the RPM header is truncated")?);
    }
    Ok(out)
}

struct Entry {
    tag: u32,
    kind: u32,
    offset: usize,
    count: usize,
}

fn entry(b: &[u8]) -> Entry {
    Entry {
        tag: be32(&b[..4]) as u32,
        kind: be32(&b[4..8]) as u32,
        offset: be32(&b[8..12]),
        count: be32(&b[12..16]),
    }
}

/// 항목의 글(문자열이나 문자열 배열) — `data` 안에서 NUL로 끝나는 것 `count`개
fn strings<'a>(data: &'a [u8], e: &Entry) -> Result<Vec<&'a [u8]>, String> {
    let mut rest = data.get(e.offset..).ok_or("a tag points outside")?;
    let mut out = Vec::new();
    for _ in 0..e.count {
        let end = rest
            .iter()
            .position(|b| *b == 0)
            .ok_or("a string does not end")?;
        out.push(&rest[..end]);
        rest = &rest[end + 1..];
    }
    Ok(out)
}

/// 헤더의 서명을 `keys`로 확인하고 서명된 영역의 파일 해시를 돌려준다. 서명이 없거나, 모르는 키거나, 맞지 않으면 Err.
pub fn verify(header: &[u8], keys: &[PgpKey]) -> Result<Package, String> {
    if header_len(header)? != header.len() {
        return Err("the RPM header has a wrong length".into());
    }
    let count = be32(&header[8..12]);
    let (index, data) = header[INTRO..].split_at(count * ENTRY);
    // 원래 영역: 첫 항목이 자료 안의 꼬리 16바이트를 가리키고, 꼬리의 자리 값(음수)이 영역의 항목 수를 말한다.
    let region = entry(&index[..ENTRY]);
    if (region.tag, region.kind, region.count) != (TAG_IMMUTABLE, TYPE_BIN, ENTRY) {
        return Err("the RPM header has no immutable region".into());
    }
    let end = region.offset.saturating_add(ENTRY);
    let trailer = entry(
        data.get(region.offset..end)
            .ok_or("the RPM header region is truncated")?,
    );
    let size = (trailer.offset as u32 as i32).unsigned_abs() as usize;
    let entries = size / ENTRY;
    if (trailer.tag, trailer.kind, trailer.count) != (TAG_IMMUTABLE, TYPE_BIN, ENTRY)
        || (trailer.offset as u32 as i32) >= 0
        || !size.is_multiple_of(ENTRY)
        || entries > count
    {
        return Err("the RPM header region is not valid".into());
    }
    let (signed_index, added) = index.split_at(entries * ENTRY);
    let signed_data = &data[..end];
    let message = [
        &HEADER_MAGIC[..],
        &(entries as u32).to_be_bytes(),
        &(end as u32).to_be_bytes(),
        signed_index,
        signed_data,
    ]
    .concat();

    let signature = added
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .map(|e| entry(e))
        .find(|e| e.tag == TAG_RSA_HEADER && e.kind == TYPE_BIN)
        .ok_or("the package is not signed")?;
    let signature = signature
        .offset
        .checked_add(signature.count)
        .and_then(|to| data.get(signature.offset..to))
        .ok_or("the package signature is truncated")?;
    let key = check_signature(message, signature, keys)?;

    let find = |tag: u32, kind: u32| {
        signed_index
            .as_chunks::<ENTRY>()
            .0
            .iter()
            .map(|e| entry(e))
            .find(|e| e.tag == tag && e.kind == kind)
    };
    let text = |tag: u32| -> Result<String, String> {
        let e = find(tag, TYPE_STRING).ok_or("the package has no name")?;
        let s = strings(signed_data, &Entry { count: 1, ..e })?;
        Ok(String::from_utf8_lossy(s[0]).into_owned())
    };
    let nevra = format!(
        "{}-{}-{}.{}",
        text(TAG_NAME)?,
        text(TAG_VERSION)?,
        text(TAG_RELEASE)?,
        text(TAG_ARCH)?
    );
    let sha256 = find(TAG_FILE_DIGEST_ALGO, TYPE_INT32)
        .and_then(|e| signed_data.get(e.offset..e.offset.checked_add(4)?))
        .is_some_and(|b| be32(b) == usize::from(PGP_SHA256));
    let digests = match find(TAG_FILE_DIGESTS, TYPE_STRING_ARRAY).filter(|_| sha256) {
        Some(e) => strings(signed_data, &e)?
            .into_iter()
            .filter_map(sha256_hex)
            .collect(),
        None => Vec::new(),
    };
    Ok(Package {
        nevra,
        key,
        digests,
    })
}

/// sha256 hex 글(바이트) → 32바이트
pub fn sha256_hex(text: &[u8]) -> Option<[u8; 32]> {
    data_encoding::HEXLOWER_PERMISSIVE
        .decode(text)
        .ok()?
        .try_into()
        .ok()
}

/// 이진 서명(v4)을 확인하고 서명한 키의 지문을 돌려준다.
fn check_signature(
    mut message: Vec<u8>,
    signature: &[u8],
    keys: &[PgpKey],
) -> Result<String, String> {
    let bad = |e: String| format!("the package signature: {e}");
    let mut rest = signature;
    let (tag, body) = packet(&mut rest).map_err(bad)?;
    let mut s = body;
    let head = take(&mut s, 6).map_err(bad)?;
    // 판 4, 이진 문서 서명(0), RSA
    if tag != 2 || !rest.is_empty() || head[0] != 4 || head[1] != 0 || head[2] != PGP_RSA {
        return Err("the package signature is not an OpenPGP v4 RSA signature".into());
    }
    let params: &RsaParameters = match head[3] {
        PGP_SHA256 => &RSA_PKCS1_2048_8192_SHA256,
        PGP_SHA512 => &RSA_PKCS1_2048_8192_SHA512,
        _ => return Err("the package signature uses an unsupported hash".into()),
    };
    let hashed = 6 + be16(&head[4..6]);
    take(&mut s, hashed - 6).map_err(bad)?;
    let unhashed = be16(take(&mut s, 2).map_err(bad)?);
    take(&mut s, unhashed + 2).map_err(bad)?;
    let value = mpi(&mut s).map_err(bad)?;
    message.extend_from_slice(&body[..hashed]);
    message.extend_from_slice(&[4, 0xff]);
    message.extend_from_slice(&(hashed as u32).to_be_bytes());
    // 서명에 적힌 키 번호는 서명되지 않은 칸이라 보지 않고, 믿는 키를 하나씩 맞춰 본다.
    keys.iter()
        .filter(|k| value.len() <= k.n.len())
        .find(|k| {
            let mut sig = vec![0u8; k.n.len() - value.len()];
            sig.extend_from_slice(value);
            RsaPublicKeyComponents { n: &k.n, e: &k.e }
                .verify(params, &message, &sig)
                .is_ok()
        })
        .map(|k| k.fingerprint.clone())
        .ok_or_else(|| "the package is not signed by a trusted key".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &[u8] = include_bytes!("../tests/fixtures/exec-watch/rocky.hdr");
    const KEY: &str = include_str!("../tests/fixtures/exec-watch/rocky.asc");

    fn rocky() -> PgpKey {
        PgpKey::parse(KEY).unwrap()
    }

    /// 지문은 Rocky Linux 10이 알린 것과 같다.
    #[test]
    fn reads_the_distribution_key() {
        let key = rocky();
        assert_eq!(key.fingerprint, "fc226859c0860bf0ddb95b085b106c736fedfc85");
        assert!(is_fingerprint(&key.fingerprint));
        assert_eq!(
            key.name,
            "Release Engineering (Rocky Linux 10) <releng@rockylinux.org>"
        );
        assert!(!is_fingerprint(&key.fingerprint.to_uppercase()));
        assert!(!is_fingerprint("6fedfc85"));
        for bad in ["", "x", &KEY[..600], &KEY.replace("mQIN", "mQIM")] {
            assert!(PgpKey::parse(bad).is_err(), "{bad:.40}");
        }
        assert!(PgpKey::parse(&"x".repeat(MAX_KEY + 1)).is_err());
    }

    #[test]
    fn verifies_an_installed_package() {
        let p = verify(HEADER, &[rocky()]).unwrap();
        assert_eq!(p.key, rocky().fingerprint);
        assert!(p.nevra.contains(".el10"), "{}", p.nevra);
        assert!(!p.digests.is_empty());
        assert!(verify(HEADER, &[]).unwrap_err().contains("trusted key"));
        let mut other = rocky();
        let last = other.n.len() - 1;
        other.n[last] ^= 2;
        assert!(verify(HEADER, &[other.clone()]).is_err());
        assert!(verify(HEADER, &[other, rocky()]).is_ok());
    }

    /// 서명된 영역의 끝(자료 안의 자리)과 자료가 시작하는 자리
    fn region() -> (usize, usize) {
        let count = be32(&HEADER[8..12]);
        let data = INTRO + count * ENTRY;
        (entry(&HEADER[INTRO..INTRO + ENTRY]).offset + ENTRY, data)
    }

    /// 서명된 영역은 어느 바이트를 바꿔도 거절한다.
    #[test]
    fn any_change_in_the_signed_region_is_rejected() {
        let (end, data) = region();
        let entries = {
            let t = entry(&HEADER[data + end - ENTRY..data + end]);
            (t.offset as u32 as i32).unsigned_abs() as usize / ENTRY
        };
        let index = INTRO..INTRO + entries * ENTRY;
        for at in index.chain(data..data + end) {
            let mut h = HEADER.to_vec();
            h[at] ^= 1;
            assert!(verify(&h, &[rocky()]).is_err(), "byte {at}");
        }
    }

    /// 영역 밖에 덧붙인 파일 해시는 서명되지 않았으므로 읽지 않는다.
    #[test]
    fn unsigned_tags_are_ignored() {
        let (_, data) = region();
        let forged = "ab".repeat(32);
        let mut h = HEADER[..data].to_vec();
        for v in [TAG_FILE_DIGESTS, TYPE_STRING_ARRAY] {
            h.extend_from_slice(&v.to_be_bytes());
        }
        h.extend_from_slice(&((HEADER.len() - data) as u32).to_be_bytes());
        h.extend_from_slice(&1u32.to_be_bytes());
        h.extend_from_slice(&HEADER[data..]);
        h.extend_from_slice(forged.as_bytes());
        h.push(0);
        let count = be32(&HEADER[8..12]) as u32 + 1;
        h[8..12].copy_from_slice(&count.to_be_bytes());
        let len = (h.len() - data - ENTRY) as u32;
        h[12..16].copy_from_slice(&len.to_be_bytes());
        let p = verify(&h, &[rocky()]).unwrap();
        assert!(!p.digests.contains(&[0xab; 32]));
        assert_eq!(p, verify(HEADER, &[rocky()]).unwrap());
    }

    #[test]
    fn splits_an_export_and_rejects_broken_headers() {
        let two = [HEADER, HEADER].concat();
        assert_eq!(split_export(&two).unwrap(), [HEADER, HEADER]);
        assert!(split_export(&[]).unwrap().is_empty());
        assert!(split_export(&two[..two.len() - 1]).is_err());
        assert!(split_export(b"not a header at all").is_err());
        let mut huge = HEADER.to_vec();
        huge[8..16].fill(0xff);
        assert!(split_export(&huge).is_err());
        // 어디서 잘려도 패닉하지 않는다. 길이 칸을 맞춰 준 것도.
        for n in 0..HEADER.len() {
            assert!(verify(&HEADER[..n], &[rocky()]).is_err());
            let (_, data) = region();
            if n >= data {
                let mut h = HEADER[..n].to_vec();
                h[12..16].copy_from_slice(&((n - data) as u32).to_be_bytes());
                // 영역 밖의 덧붙은 자료만 잘렸으면 서명은 맞고, 그때도 읽는 것은 같다.
                if let Ok(p) = verify(&h, &[rocky()]) {
                    assert_eq!(p, verify(HEADER, &[rocky()]).unwrap());
                }
            }
        }
    }
}
