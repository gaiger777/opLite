//! TPM 신원(계획 168) — 순수 함수. 리더가 노드의 [`TpmIdentity`]를 [`check_identity`]로 보고, [`make_credential`]로 EK와 AK
//! 이름에 묶인 비밀을 잠근다. 그 EK와 그 AK를 함께 가진 TPM만 `TPM2_ActivateCredential`로 비밀을 푼다.
//!
//! 바이트는 모두 big-endian. TPM 2.0 Part 1 §24(Credential Protection)·§11.4.10(KDFa·KDFe), Part 2 §12.2.4(`TPMT_PUBLIC`).

use aes::Aes128;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockEncrypt, KeyInit};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
use ring::digest::{SHA256, digest};
use ring::hmac;
use ring::rand::SystemRandom;

use crate::attest::{TPM_ALG_SHA256, ak_point, hex};
use crate::host_trust::TpmIdentity;

/// AK 공개 영역의 상한(P-256 ECDSA 키는 90바이트쯤)
const MAX_AREA: usize = 1024;
/// EK 인증서의 상한
pub const MAX_EK_CERT: usize = 8 * 1024;

const TPM_ALG_ECC: u16 = 0x0023;
const TPM_ALG_NULL: u16 = 0x0010;
const TPM_ALG_ECDSA: u16 = 0x0018;
const TPM_ECC_NIST_P256: u16 = 0x0003;

const FIXED_TPM: u32 = 1 << 1;
const FIXED_PARENT: u32 = 1 << 4;
const SENSITIVE_DATA_ORIGIN: u32 = 1 << 5;
const RESTRICTED: u32 = 1 << 16;
const DECRYPT: u32 = 1 << 17;
const SIGN: u32 = 1 << 18;

/// 확인한 신원
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedIdentity {
    /// AK의 이름(`nameAlg ‖ sha256(TPMT_PUBLIC)`)
    pub ak_name: Vec<u8>,
    /// AK의 지문
    pub ak: String,
    /// EK의 지문
    pub ek: String,
    /// EK의 비압축 점(65바이트)
    pub ek_point: Vec<u8>,
}

/// 비압축 P-256 점의 지문(sha256 hex)
pub fn fingerprint(point: &[u8]) -> String {
    hex(digest(&SHA256, point).as_ref())
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
    if rest.len() < n {
        return Err("the AK public area is truncated".into());
    }
    let (head, tail) = rest.split_at(n);
    *rest = tail;
    Ok(head)
}

fn u16_of(rest: &mut &[u8]) -> Result<u16, String> {
    let b = take(rest, 2)?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

fn sized<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], String> {
    let n = u16_of(rest)?;
    take(rest, usize::from(n))
}

/// 32바이트 좌표(짧으면 앞을 0으로 채운다)
fn coordinate(bytes: &[u8]) -> Result<[u8; 32], String> {
    if bytes.len() > 32 {
        return Err("the AK is not P-256".into());
    }
    let mut out = [0u8; 32];
    out[32 - bytes.len()..].copy_from_slice(bytes);
    Ok(out)
}

/// `TPMT_PUBLIC`이 TPM 안에서 만든 restricted 서명 키(ECC P-256, ECDSA-SHA256)인지 보고 비압축 점을 돌려준다.
fn ak_area_point(area: &[u8]) -> Result<Vec<u8>, String> {
    let mut r = area;
    if u16_of(&mut r)? != TPM_ALG_ECC {
        return Err("the AK is not an ECC key".into());
    }
    if u16_of(&mut r)? != TPM_ALG_SHA256 {
        return Err("the AK name algorithm is not SHA-256".into());
    }
    let attributes = u32::from_be_bytes(take(&mut r, 4)?.try_into().unwrap());
    let need = FIXED_TPM | FIXED_PARENT | SENSITIVE_DATA_ORIGIN | RESTRICTED | SIGN;
    if attributes & need != need || attributes & DECRYPT != 0 {
        return Err(format!(
            "the AK is not a restricted signing key made by the TPM (attributes {attributes:#010x})"
        ));
    }
    sized(&mut r)?; // authPolicy
    if u16_of(&mut r)? != TPM_ALG_NULL {
        return Err("the AK has a symmetric algorithm".into());
    }
    if (u16_of(&mut r)?, u16_of(&mut r)?) != (TPM_ALG_ECDSA, TPM_ALG_SHA256) {
        return Err("the AK does not sign with ECDSA SHA-256".into());
    }
    if u16_of(&mut r)? != TPM_ECC_NIST_P256 {
        return Err("the AK is not P-256".into());
    }
    if u16_of(&mut r)? != TPM_ALG_NULL {
        return Err("the AK has a key derivation scheme".into());
    }
    let mut point = vec![0x04];
    point.extend(coordinate(sized(&mut r)?)?);
    point.extend(coordinate(sized(&mut r)?)?);
    if !r.is_empty() {
        return Err("the AK public area has trailing bytes".into());
    }
    Ok(point)
}

/// 노드가 알린 신원을 본다: AK의 속성과 점(quote를 확인한 `ak_public`과 같음), EK가 P-256.
pub fn check_identity(id: &TpmIdentity, ak_public: &str) -> Result<CheckedIdentity, String> {
    if id.ak_area.len() > MAX_AREA * 2 {
        return Err("the AK public area is too long".into());
    }
    let area = STANDARD
        .decode(id.ak_area.trim())
        .map_err(|_| "the AK public area is not base64")?;
    let point = ak_area_point(&area)?;
    if ak_point(ak_public).ok().as_deref() != Some(&point[..]) {
        return Err("the AK public area is for another key".into());
    }
    let ek_point = ak_point(&id.ek_public).map_err(|_| "the EK is not a P-256 public key")?;
    let mut ak_name = TPM_ALG_SHA256.to_be_bytes().to_vec();
    ak_name.extend_from_slice(digest(&SHA256, &area).as_ref());
    Ok(CheckedIdentity {
        ak_name,
        ak: fingerprint(&point),
        ek: fingerprint(&ek_point),
        ek_point,
    })
}

/// KDFa(HMAC-SHA256, 한 블록 — `bits`는 256까지)
fn kdfa(key: &[u8], label: &str, context: &[u8], bits: u32) -> Vec<u8> {
    let mut ctx = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    ctx.update(&1u32.to_be_bytes());
    ctx.update(label.as_bytes());
    ctx.update(&[0]);
    ctx.update(context);
    ctx.update(&bits.to_be_bytes());
    ctx.sign().as_ref()[..(bits / 8) as usize].to_vec()
}

/// KDFe(SHA-256, 256비트) — ECDH의 Z에서 씨앗을 만든다.
fn kdfe(z: &[u8], label: &str, party_u: &[u8], party_v: &[u8]) -> Vec<u8> {
    let mut input = 1u32.to_be_bytes().to_vec();
    input.extend_from_slice(z);
    input.extend_from_slice(label.as_bytes());
    input.push(0);
    input.extend_from_slice(party_u);
    input.extend_from_slice(party_v);
    digest(&SHA256, &input).as_ref().to_vec()
}

/// AES-128-CFB로 잠근다(IV 0 — 키를 한 번만 쓴다).
fn cfb_encrypt(key: &[u8], data: &mut [u8]) {
    let cipher = Aes128::new(GenericArray::from_slice(key));
    let mut feedback = [0u8; 16];
    for chunk in data.chunks_mut(16) {
        let mut stream = GenericArray::from(feedback);
        cipher.encrypt_block(&mut stream);
        for (b, s) in chunk.iter_mut().zip(stream) {
            *b ^= s;
        }
        feedback[..chunk.len()].copy_from_slice(chunk);
    }
}

fn put_sized(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// `TPM2_MakeCredential`: `secret`(32바이트까지)을 EK와 AK 이름으로 잠근다. 답은 tpm2-tools `cred.blob` 꼴
/// (`0xBADCC0DE`, 판 1, `TPM2B_ID_OBJECT`, `TPM2B_ENCRYPTED_SECRET`).
pub fn make_credential(id: &CheckedIdentity, secret: &[u8; 32]) -> Result<Vec<u8>, String> {
    let rng = SystemRandom::new();
    let key = EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| "no random numbers")?;
    let public = key.compute_public_key().map_err(|_| "no public key")?;
    let (x, y) = public.as_ref()[1..].split_at(32);
    let seed = agree_ephemeral(
        key,
        &UnparsedPublicKey::new(&ECDH_P256, &id.ek_point),
        |z| kdfe(z, "IDENTITY", x, &id.ek_point[1..33]),
    )
    .map_err(|_| "the EK is not a valid P-256 point")?;

    let mut locked = Vec::new();
    put_sized(&mut locked, secret);
    cfb_encrypt(&kdfa(&seed, "STORAGE", &id.ak_name, 128), &mut locked);
    let mut mac = hmac::Context::with_key(&hmac::Key::new(
        hmac::HMAC_SHA256,
        &kdfa(&seed, "INTEGRITY", &[], 256),
    ));
    mac.update(&locked);
    mac.update(&id.ak_name);

    let mut object = Vec::new();
    put_sized(&mut object, mac.sign().as_ref());
    object.extend_from_slice(&locked);
    let mut point = Vec::new();
    put_sized(&mut point, x);
    put_sized(&mut point, y);
    let mut out = 0xBADC_C0DEu32.to_be_bytes().to_vec();
    out.extend_from_slice(&1u32.to_be_bytes());
    put_sized(&mut out, &object);
    put_sized(&mut out, &point);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attest::public_key_pem;

    /// P-256 표준 기저점 G(개인 키 1) — 유효한 점이 필요한 곳에 쓴다.
    const G: &str = "046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296\
                     4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5";

    fn g() -> Vec<u8> {
        data_encoding::HEXLOWER.decode(G.as_bytes()).unwrap()
    }

    /// tpm2_createak와 같은 속성(실험실 swtpm에서 읽은 0x50072)의 `TPMT_PUBLIC`
    fn area(attributes: u32, point: &[u8]) -> Vec<u8> {
        let mut a = vec![0x00, 0x23, 0x00, 0x0b];
        a.extend(attributes.to_be_bytes());
        a.extend([
            0, 0, 0x00, 0x10, 0x00, 0x18, 0x00, 0x0b, 0x00, 0x03, 0x00, 0x10,
        ]);
        put_sized(&mut a, &point[1..33]);
        put_sized(&mut a, &point[33..]);
        a
    }

    fn identity(area: &[u8]) -> TpmIdentity {
        TpmIdentity {
            ak_area: STANDARD.encode(area),
            ek_public: public_key_pem(&g()),
            ek_cert: None,
        }
    }

    /// 개인 키 1인 EK로 푼다: ECDH의 Z가 상대 점의 x다. HMAC이 틀리면 None.
    fn activate(blob: &[u8], name: &[u8]) -> Option<Vec<u8>> {
        let mut r = &blob[8..];
        let object = sized(&mut r).unwrap();
        let mut point = sized(&mut r).unwrap();
        assert!(r.is_empty());
        let x = sized(&mut point).unwrap();
        let seed = kdfe(x, "IDENTITY", x, &g()[1..33]);
        let mut o = object;
        let tag = sized(&mut o).unwrap();
        let mut signed = o.to_vec();
        signed.extend_from_slice(name);
        let key = hmac::Key::new(hmac::HMAC_SHA256, &kdfa(&seed, "INTEGRITY", &[], 256));
        hmac::verify(&key, &signed, tag).ok()?;
        // CFB 풀기: 잠긴 블록을 되먹인다.
        let cipher = Aes128::new(GenericArray::from_slice(&kdfa(&seed, "STORAGE", name, 128)));
        let mut feedback = [0u8; 16];
        let mut plain = Vec::new();
        for chunk in o.chunks(16) {
            let mut stream = GenericArray::from(feedback);
            cipher.encrypt_block(&mut stream);
            plain.extend(chunk.iter().zip(stream).map(|(c, s)| c ^ s));
            feedback[..chunk.len()].copy_from_slice(chunk);
        }
        let mut p = &plain[..];
        Some(sized(&mut p).unwrap().to_vec())
    }

    #[test]
    fn a_credential_opens_only_with_the_ek_and_the_ak_name() {
        let a = area(0x50072, &g());
        let id = check_identity(&identity(&a), &public_key_pem(&g())).unwrap();
        assert_eq!(id.ak_name[..2], [0x00, 0x0b]);
        assert_eq!(id.ak_name[2..], *digest(&SHA256, &a).as_ref());
        assert_eq!(id.ek, fingerprint(&g()));
        let secret = [0x5a; 32];
        let blob = make_credential(&id, &secret).unwrap();
        assert_eq!(blob[..8], [0xba, 0xdc, 0xc0, 0xde, 0, 0, 0, 1]);
        assert_eq!(activate(&blob, &id.ak_name).unwrap(), secret);
        let mut other = id.ak_name.clone();
        other[5] ^= 1;
        assert_eq!(activate(&blob, &other), None);
        // 부를 때마다 다른 임시 키를 쓴다.
        assert_ne!(make_credential(&id, &secret).unwrap(), blob);
    }

    #[test]
    fn only_restricted_tpm_signing_keys_are_accepted() {
        let pem = public_key_pem(&g());
        for (attributes, why) in [
            (0x40072, "restricted 없음: 아무 바이트에나 서명한다"),
            (0x70072, "decrypt"),
            (0x50070, "fixedTPM 없음: 밖으로 옮길 수 있다"),
            (0x50052, "sensitiveDataOrigin 없음: 밖에서 넣은 키"),
            (0x10072, "sign 없음"),
        ] {
            let e = check_identity(&identity(&area(attributes, &g())), &pem).unwrap_err();
            assert!(e.contains("restricted signing key"), "{why}: {e}");
        }
    }

    #[test]
    fn bad_areas_are_refused() {
        let pem = public_key_pem(&g());
        let good = area(0x50072, &g());
        for n in 0..good.len() {
            assert!(check_identity(&identity(&good[..n]), &pem).is_err(), "{n}");
        }
        let mut long = good.clone();
        long.push(0);
        assert!(
            check_identity(&identity(&long), &pem)
                .unwrap_err()
                .contains("trailing")
        );
        let mut huge = identity(&good);
        huge.ak_area = "A".repeat(MAX_AREA * 2 + 4);
        assert!(
            check_identity(&huge, &pem)
                .unwrap_err()
                .contains("too long")
        );
        let mut other = g();
        other[40] ^= 1;
        let e = check_identity(&identity(&area(0x50072, &other)), &pem).unwrap_err();
        assert!(e.contains("another key"), "{e}");
        let mut rsa = identity(&good);
        rsa.ek_public = "nope".into();
        assert!(check_identity(&rsa, &pem).unwrap_err().contains("EK"));
        // 곡선 위에 없는 EK는 잠글 때 거절한다.
        let mut off_curve = identity(&good);
        off_curve.ek_public = public_key_pem(&other);
        let id = check_identity(&off_curve, &pem).unwrap();
        assert!(
            make_credential(&id, &[0; 32])
                .unwrap_err()
                .contains("valid P-256")
        );
    }
}
