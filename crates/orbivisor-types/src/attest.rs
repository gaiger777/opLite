//! TPM quote 검증(계획 105 §3.3) — 순수 함수. 리더가 노드의 [`NodeAttestation`]을 [`verify`]로 판정한다:
//!
//! 1. `quote`를 `TPMS_ATTEST`로 푼다([`parse_quote`] — magic `0xff544347`, type `TPM_ST_ATTEST_QUOTE`).
//! 2. AK 공개 키(PEM SubjectPublicKeyInfo, P-256)로 `quote` 바이트의 ECDSA-SHA256 서명을 본다(`ring`). 서명은 **r‖s
//!    64바이트**(base64)다 — DER가 아니다.
//! 3. `extraData`가 challenge nonce, PCR 선택이 정책과 같고, `pcrDigest`가 알린 PCR 값을 번호 차례로 이은 것의 sha256이다.
//! 4. 승인이 있으면 AK와 PCR 값을 견준다.
//!
//! 바이트는 모두 big-endian(TPM 2.0 Part 2).

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use data_encoding::{HEXLOWER, HEXLOWER_PERMISSIVE};
use ring::digest::{SHA256, digest};
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

use crate::host_trust::{Challenge, NodeAttestation, TrustApproval, TrustVerdict};

/// `TPM_GENERATED_VALUE` — TPM이 만든 구조체의 머리
pub const TPM_GENERATED_VALUE: u32 = 0xff54_4347;
/// `TPM_ST_ATTEST_QUOTE`
pub const TPM_ST_ATTEST_QUOTE: u16 = 0x8018;
/// `TPM_ALG_SHA256`
pub const TPM_ALG_SHA256: u16 = 0x000b;

/// P-256 SubjectPublicKeyInfo DER의 머리(id-ecPublicKey + prime256v1, BIT STRING 66바이트). 뒤에 비압축 점 65바이트가 온다.
const P256_SPKI_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
/// 비압축 P-256 점 길이(`04 ‖ X ‖ Y`)
const P256_POINT: usize = 65;

/// 푼 `TPMS_ATTEST`(quote)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quote {
    /// `qualifiedSigner`(TPM2B_NAME)
    pub qualified_signer: Vec<u8>,
    /// `extraData` — challenge nonce
    pub extra_data: Vec<u8>,
    /// `clockInfo.clock`(ms)
    pub clock: u64,
    pub reset_count: u32,
    pub restart_count: u32,
    pub safe: bool,
    pub firmware_version: u64,
    /// `TPML_PCR_SELECTION`
    pub selections: Vec<PcrSelection>,
    /// `pcrDigest`
    pub pcr_digest: Vec<u8>,
}

/// PCR 뱅크 하나의 선택
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcrSelection {
    /// 해시 알고리즘(`TPM_ALG_ID`)
    pub hash: u16,
    /// 고른 PCR 번호(차례로)
    pub pcrs: Vec<u8>,
}

/// quote·키를 풀지 못한 까닭
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttestError {
    #[error("the quote is truncated")]
    Truncated,
    #[error("bad magic {0:#010x} (not a TPM-generated structure)")]
    Magic(u32),
    #[error("attestation type {0:#06x} is not a quote")]
    NotAQuote(u16),
    #[error("{0} trailing bytes after the quote")]
    Trailing(usize),
    #[error("bad AK public key: {0}")]
    Key(&'static str),
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], AttestError> {
        if self.0.len() < n {
            return Err(AttestError::Truncated);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8, AttestError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, AttestError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, AttestError> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, AttestError> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    /// TPM2B: u16 길이 + 바이트
    fn sized(&mut self) -> Result<Vec<u8>, AttestError> {
        let n = self.u16()?;
        Ok(self.take(usize::from(n))?.to_vec())
    }
}

/// `TPMS_ATTEST` 바이트를 quote로 푼다. 남는 바이트가 있으면 오류다.
pub fn parse_quote(bytes: &[u8]) -> Result<Quote, AttestError> {
    let mut r = Reader(bytes);
    let magic = r.u32()?;
    if magic != TPM_GENERATED_VALUE {
        return Err(AttestError::Magic(magic));
    }
    let kind = r.u16()?;
    if kind != TPM_ST_ATTEST_QUOTE {
        return Err(AttestError::NotAQuote(kind));
    }
    let qualified_signer = r.sized()?;
    let extra_data = r.sized()?;
    // clockInfo(17바이트): clock u64, resetCount u32, restartCount u32, safe u8
    let clock = r.u64()?;
    let reset_count = r.u32()?;
    let restart_count = r.u32()?;
    let safe = r.u8()? != 0;
    let firmware_version = r.u64()?;
    let count = r.u32()?;
    let mut selections = Vec::new();
    for _ in 0..count {
        let hash = r.u16()?;
        let size = r.u8()?;
        let bitmap = r.take(usize::from(size))?;
        let pcrs = bitmap
            .iter()
            .enumerate()
            .flat_map(|(i, b)| {
                (0..8u8)
                    .filter(move |bit| b & (1 << bit) != 0)
                    .map(move |bit| i as u8 * 8 + bit)
            })
            .collect();
        selections.push(PcrSelection { hash, pcrs });
    }
    let pcr_digest = r.sized()?;
    if !r.0.is_empty() {
        return Err(AttestError::Trailing(r.0.len()));
    }
    Ok(Quote {
        qualified_signer,
        extra_data,
        clock,
        reset_count,
        restart_count,
        safe,
        firmware_version,
        selections,
        pcr_digest,
    })
}

/// 노드의 답에 TPM이 서명한 재시작 횟수. 서명은 [`verify`]가 본다. TPM이 키마다 다른 값을 더해 내므로 같은 AK끼리만 견준다.
pub fn reset_count(att: &NodeAttestation) -> Option<u32> {
    let bytes = STANDARD.decode(att.quote.trim()).ok()?;
    Some(parse_quote(&bytes).ok()?.reset_count)
}

/// sha256 PCR 선택 하나(`selection`)의 quote를 만든다 — 노드를 흉내 내는 시험(가짜 attestation)이 쓴다. `clockInfo`·
/// `firmwareVersion`은 0, `qualifiedSigner`는 비어 있다.
pub fn quote_bytes(extra_data: &[u8], selection: &[u8], pcr_digest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&TPM_GENERATED_VALUE.to_be_bytes());
    out.extend_from_slice(&TPM_ST_ATTEST_QUOTE.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&(extra_data.len() as u16).to_be_bytes());
    out.extend_from_slice(extra_data);
    out.extend_from_slice(&[0; 17]);
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&TPM_ALG_SHA256.to_be_bytes());
    let mut bitmap = [0u8; 3];
    for p in selection {
        bitmap[usize::from(p / 8)] |= 1 << (p % 8);
    }
    out.push(bitmap.len() as u8);
    out.extend_from_slice(&bitmap);
    out.extend_from_slice(&(pcr_digest.len() as u16).to_be_bytes());
    out.extend_from_slice(pcr_digest);
    out
}

/// PEM SubjectPublicKeyInfo(P-256)에서 비압축 점(65바이트)을 꺼낸다.
pub fn ak_point(pem: &str) -> Result<Vec<u8>, AttestError> {
    let body = pem
        .trim()
        .strip_prefix("-----BEGIN PUBLIC KEY-----")
        .and_then(|s| s.strip_suffix("-----END PUBLIC KEY-----"))
        .ok_or(AttestError::Key("not a PEM PUBLIC KEY"))?;
    let b64: String = body.split_whitespace().collect();
    let der = STANDARD
        .decode(b64)
        .map_err(|_| AttestError::Key("the PEM body is not base64"))?;
    match der.strip_prefix(&P256_SPKI_PREFIX[..]) {
        Some(point) if point.len() == P256_POINT && point[0] == 0x04 => Ok(point.to_vec()),
        _ => Err(AttestError::Key("not an uncompressed ECC P-256 key")),
    }
}

/// 비압축 P-256 점(65바이트)을 PEM SubjectPublicKeyInfo로 쓴다.
pub fn public_key_pem(point: &[u8]) -> String {
    let mut der = P256_SPKI_PREFIX.to_vec();
    der.extend_from_slice(point);
    let b64 = STANDARD.encode(der);
    let mut out = String::from("-----BEGIN PUBLIC KEY-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).unwrap());
        out.push('\n');
    }
    out.push_str("-----END PUBLIC KEY-----\n");
    out
}

/// sha256 PCR 값(hex)
fn pcr_value(hex: &str) -> Option<Vec<u8>> {
    HEXLOWER_PERMISSIVE
        .decode(hex.as_bytes())
        .ok()
        .filter(|v| v.len() == 32)
}

/// 선택한 PCR 값을 번호 차례로 이은 것의 sha256(quote의 `pcrDigest`). 값이 없거나 sha256 hex가 아니면 그 번호를 오류로 낸다.
pub fn pcr_digest(pcrs: &BTreeMap<u8, String>, selection: &[u8]) -> Result<[u8; 32], u8> {
    let sorted: BTreeSet<u8> = selection.iter().copied().collect();
    let mut all = Vec::with_capacity(sorted.len() * 32);
    for p in sorted {
        let v = pcrs.get(&p).and_then(|h| pcr_value(h)).ok_or(p)?;
        all.extend_from_slice(&v);
    }
    Ok(digest(&SHA256, &all).as_ref().try_into().unwrap())
}

/// [`verify`]의 답
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyOutcome {
    /// `trusted`·`untrusted`·`unapproved` 가운데 하나
    pub verdict: TrustVerdict,
    /// 까닭(영어). `trusted`면 없다.
    pub reason: Option<String>,
    /// 승인한 값과 다른 PCR(번호 순)
    pub changed_pcrs: Vec<u8>,
}

fn untrusted(reason: impl Into<String>) -> VerifyOutcome {
    VerifyOutcome {
        verdict: TrustVerdict::Untrusted,
        reason: Some(reason.into()),
        changed_pcrs: Vec::new(),
    }
}

fn list(pcrs: impl IntoIterator<Item = u8>) -> String {
    pcrs.into_iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// quote 하나를 판정한다(설계 §3.3). 서명·nonce·PCR 선택·다이제스트가 어긋나면 `untrusted`(까닭), 그것이 맞고 승인이
/// 없으면 `unapproved`, AK가 승인한 것과 다르면 `untrusted`("TPM key changed"), PCR 값이 다르면 `untrusted`와
/// `changed_pcrs`, 모두 같으면 `trusted`다. `selection`은 설정의 PCR 선택이다(차례는 상관없음).
///
/// 노드가 아직 지난 challenge의 quote만 가졌는지(`att.nonce != challenge.nonce` — 설계의 `unknown`)는 부르는 쪽이 먼저 본다.
/// 여기서는 그것도 `untrusted`다. `unavailable`·`unknown`은 내지 않는다.
pub fn verify(
    approval: Option<&TrustApproval>,
    challenge: &Challenge,
    att: &NodeAttestation,
    selection: &[u8],
) -> VerifyOutcome {
    let Ok(bytes) = STANDARD.decode(att.quote.trim()) else {
        return untrusted("the quote is not base64");
    };
    let quote = match parse_quote(&bytes) {
        Ok(q) => q,
        Err(e) => return untrusted(format!("malformed quote: {e}")),
    };
    let point = match ak_point(&att.ak_public) {
        Ok(p) => p,
        Err(e) => return untrusted(e.to_string()),
    };
    let signed = STANDARD
        .decode(att.signature.trim())
        .ok()
        .filter(|s| s.len() == 64)
        .is_some_and(|sig| {
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &point)
                .verify(&bytes, &sig)
                .is_ok()
        });
    if !signed {
        return untrusted("the quote signature does not verify with the AK");
    }
    let nonce = HEXLOWER_PERMISSIVE.decode(challenge.nonce.as_bytes()).ok();
    let answered = HEXLOWER_PERMISSIVE.decode(att.nonce.as_bytes()).ok();
    if nonce.is_none() || answered != nonce || nonce.as_deref() != Some(&quote.extra_data[..]) {
        return untrusted("the quote does not answer the latest challenge");
    }
    let want: BTreeSet<u8> = selection.iter().copied().collect();
    let selected = match &quote.selections[..] {
        [s] if s.hash == TPM_ALG_SHA256 => s.pcrs.iter().copied().collect::<BTreeSet<u8>>(),
        _ => return untrusted("the quote does not select one sha256 PCR bank"),
    };
    if selected != want {
        return untrusted(format!(
            "the quote selects PCRs [{}], the policy wants [{}]",
            list(selected),
            list(want)
        ));
    }
    if att.pcrs.keys().copied().collect::<BTreeSet<u8>>() != want {
        return untrusted("the reported PCR values do not match the selection");
    }
    match pcr_digest(&att.pcrs, selection) {
        Ok(d) if d[..] == quote.pcr_digest[..] => {}
        Ok(_) => return untrusted("the reported PCR values do not match the quote digest"),
        Err(p) => return untrusted(format!("PCR {p} is not a sha256 value")),
    }
    let Some(approval) = approval else {
        return VerifyOutcome {
            verdict: TrustVerdict::Unapproved,
            reason: Some("the node is not approved".into()),
            changed_pcrs: Vec::new(),
        };
    };
    if ak_point(&approval.ak_public).ok().as_deref() != Some(&point[..]) {
        return untrusted("TPM key changed");
    }
    let changed: Vec<u8> = want
        .into_iter()
        .filter(|p| {
            let now = att.pcrs.get(p).and_then(|h| pcr_value(h));
            let approved = approval.pcrs.get(p).and_then(|h| pcr_value(h));
            approved.is_none() || approved != now
        })
        .collect();
    if !changed.is_empty() {
        return VerifyOutcome {
            verdict: TrustVerdict::Untrusted,
            reason: Some(format!(
                "PCR {} changed since approval",
                list(changed.iter().copied())
            )),
            changed_pcrs: changed,
        };
    }
    VerifyOutcome {
        verdict: TrustVerdict::Trusted,
        reason: None,
        changed_pcrs: Vec::new(),
    }
}

/// sha256 PCR 값을 hex로 쓴다(노드·시험).
pub fn hex(bytes: &[u8]) -> String {
    HEXLOWER.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

    const SELECTION: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

    struct Tpm {
        key: EcdsaKeyPair,
        rng: SystemRandom,
    }

    impl Tpm {
        fn new() -> Self {
            let rng = SystemRandom::new();
            let pkcs8 =
                EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
            let key =
                EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
                    .unwrap();
            Self { key, rng }
        }

        fn pem(&self) -> String {
            public_key_pem(self.key.public_key().as_ref())
        }

        /// `quote` 바이트에 서명해 attestation을 만든다.
        fn attest(
            &self,
            nonce: &str,
            pcrs: &BTreeMap<u8, String>,
            quote: Vec<u8>,
        ) -> NodeAttestation {
            let sig = self.key.sign(&self.rng, &quote).unwrap();
            assert_eq!(sig.as_ref().len(), 64);
            NodeAttestation {
                ak_public: self.pem(),
                nonce: nonce.into(),
                quote: STANDARD.encode(&quote),
                signature: STANDARD.encode(sig.as_ref()),
                pcrs: pcrs.clone(),
                at: 1,
                identity: None,
                activation: None,
                boot_id: None,
            }
        }

        /// 맞는 quote
        fn good(&self, nonce: &str, pcrs: &BTreeMap<u8, String>) -> NodeAttestation {
            let digest = pcr_digest(pcrs, &SELECTION).unwrap();
            let quote = quote_bytes(
                &HEXLOWER.decode(nonce.as_bytes()).unwrap(),
                &SELECTION,
                &digest,
            );
            self.attest(nonce, pcrs, quote)
        }
    }

    fn pcrs(seed: u8) -> BTreeMap<u8, String> {
        SELECTION
            .iter()
            .map(|p| (*p, hex(&[seed + p; 32])))
            .collect()
    }

    fn challenge() -> Challenge {
        Challenge {
            nonce: hex(&[0xab; 32]),
            issued_at: 0,
        }
    }

    fn approval(tpm: &Tpm, pcrs: &BTreeMap<u8, String>) -> TrustApproval {
        TrustApproval {
            ak_public: tpm.pem(),
            pcrs: pcrs.clone(),
            approved_at: 0,
            approved_by: "admin".into(),
            ek: None,
        }
    }

    fn untrusted_because(out: VerifyOutcome, why: &str) {
        assert_eq!(out.verdict, TrustVerdict::Untrusted, "{out:?}");
        assert!(out.reason.as_deref().unwrap().contains(why), "{out:?}");
    }

    #[test]
    fn a_good_quote_is_trusted_with_approval_and_unapproved_without() {
        let tpm = Tpm::new();
        let ch = challenge();
        let att = tpm.good(&ch.nonce, &pcrs(1));
        let ok = approval(&tpm, &pcrs(1));
        assert_eq!(
            verify(Some(&ok), &ch, &att, &SELECTION),
            VerifyOutcome {
                verdict: TrustVerdict::Trusted,
                reason: None,
                changed_pcrs: vec![],
            }
        );
        // 선택 차례는 상관없다.
        let reversed: Vec<u8> = SELECTION.iter().rev().copied().collect();
        assert_eq!(
            verify(Some(&ok), &ch, &att, &reversed).verdict,
            TrustVerdict::Trusted
        );
        let out = verify(None, &ch, &att, &SELECTION);
        assert_eq!(out.verdict, TrustVerdict::Unapproved);
        assert!(out.changed_pcrs.is_empty());
    }

    #[test]
    fn a_quote_for_another_nonce_is_untrusted() {
        let tpm = Tpm::new();
        let ch = challenge();
        let old = hex(&[0x01; 32]);
        // 지난 nonce로 서명한 quote
        let att = tpm.good(&old, &pcrs(1));
        untrusted_because(verify(None, &ch, &att, &SELECTION), "latest challenge");
        // 필드만 지금 nonce로 바꿔도 서명된 extraData는 옛것이다.
        let mut att = tpm.good(&old, &pcrs(1));
        att.nonce = ch.nonce.clone();
        untrusted_because(verify(None, &ch, &att, &SELECTION), "latest challenge");
    }

    #[test]
    fn a_quote_with_another_selection_is_untrusted() {
        let tpm = Tpm::new();
        let ch = challenge();
        let att = tpm.good(&ch.nonce, &pcrs(1));
        untrusted_because(
            verify(None, &ch, &att, &[0, 1, 2, 3, 4, 5, 6, 7, 8]),
            "the policy wants [0, 1, 2, 3, 4, 5, 6, 7, 8]",
        );
    }

    #[test]
    fn reported_values_must_match_the_signed_digest() {
        let tpm = Tpm::new();
        let ch = challenge();
        let mut att = tpm.good(&ch.nonce, &pcrs(1));
        // TPM이 서명한 다이제스트와 다른 값을 알림
        att.pcrs.insert(4, hex(&[0xee; 32]));
        untrusted_because(verify(None, &ch, &att, &SELECTION), "quote digest");
        // 다이제스트 자체가 틀린 quote(서명은 맞음)
        let quote = quote_bytes(&[0xab; 32], &SELECTION, &[0; 32]);
        let att = tpm.attest(&ch.nonce, &pcrs(1), quote);
        untrusted_because(verify(None, &ch, &att, &SELECTION), "quote digest");
        // 값이 빠짐
        let mut att = tpm.good(&ch.nonce, &pcrs(1));
        att.pcrs.remove(&0);
        untrusted_because(verify(None, &ch, &att, &SELECTION), "match the selection");
    }

    #[test]
    fn a_corrupted_signature_is_untrusted() {
        let tpm = Tpm::new();
        let ch = challenge();
        let mut att = tpm.good(&ch.nonce, &pcrs(1));
        let mut sig = STANDARD.decode(&att.signature).unwrap();
        sig[10] ^= 1;
        att.signature = STANDARD.encode(&sig);
        untrusted_because(verify(None, &ch, &att, &SELECTION), "signature");
        // DER 꼴·잘린 서명도 받지 않는다.
        att.signature = STANDARD.encode(&sig[..63]);
        untrusted_because(verify(None, &ch, &att, &SELECTION), "signature");
        // 다른 키의 이름으로 낸 quote
        let mut att = tpm.good(&ch.nonce, &pcrs(1));
        att.ak_public = Tpm::new().pem();
        untrusted_because(verify(None, &ch, &att, &SELECTION), "signature");
    }

    #[test]
    fn another_ak_is_a_changed_tpm_key() {
        let approved = Tpm::new();
        let other = Tpm::new();
        let ch = challenge();
        let att = other.good(&ch.nonce, &pcrs(1));
        untrusted_because(
            verify(Some(&approval(&approved, &pcrs(1))), &ch, &att, &SELECTION),
            "TPM key changed",
        );
    }

    #[test]
    fn changed_pcrs_are_listed() {
        let tpm = Tpm::new();
        let ch = challenge();
        let mut now = pcrs(1);
        now.insert(4, hex(&[0x44; 32]));
        now.insert(7, hex(&[0x77; 32]));
        let att = tpm.good(&ch.nonce, &now);
        let out = verify(Some(&approval(&tpm, &pcrs(1))), &ch, &att, &SELECTION);
        assert_eq!(out.verdict, TrustVerdict::Untrusted);
        assert_eq!(out.changed_pcrs, vec![4, 7]);
        assert_eq!(
            out.reason.as_deref(),
            Some("PCR 4, 7 changed since approval")
        );
        // 승인에 없는 PCR(정책에 나중에 더함)도 바뀐 것이다.
        let mut old = approval(&tpm, &pcrs(1));
        old.pcrs.remove(&0);
        let att = tpm.good(&ch.nonce, &pcrs(1));
        assert_eq!(
            verify(Some(&old), &ch, &att, &SELECTION).changed_pcrs,
            vec![0]
        );
        // 대문자 hex도 같은 값이다.
        let mut upper = approval(&tpm, &pcrs(1));
        for v in upper.pcrs.values_mut() {
            *v = v.to_uppercase();
        }
        assert_eq!(
            verify(Some(&upper), &ch, &att, &SELECTION).verdict,
            TrustVerdict::Trusted
        );
    }

    #[test]
    fn bad_bytes_are_untrusted() {
        let tpm = Tpm::new();
        let ch = challenge();
        let mut att = tpm.good(&ch.nonce, &pcrs(1));
        att.quote = "***".into();
        untrusted_because(verify(None, &ch, &att, &SELECTION), "base64");
        let att = tpm.attest(&ch.nonce, &pcrs(1), vec![0xff, 0x54]);
        untrusted_because(verify(None, &ch, &att, &SELECTION), "malformed quote");
        let mut att = tpm.good(&ch.nonce, &pcrs(1));
        att.ak_public = "not a key".into();
        untrusted_because(verify(None, &ch, &att, &SELECTION), "bad AK public key");
    }

    #[test]
    fn parse_round_trips_and_rejects_bad_bytes() {
        let bytes = quote_bytes(&[1, 2, 3], &[0, 7, 8, 23], &[9; 32]);
        let q = parse_quote(&bytes).unwrap();
        assert_eq!(q.extra_data, [1, 2, 3]);
        assert_eq!(
            q.selections,
            [PcrSelection {
                hash: TPM_ALG_SHA256,
                pcrs: vec![0, 7, 8, 23],
            }]
        );
        assert_eq!(q.pcr_digest, [9; 32]);
        assert!(q.qualified_signer.is_empty() && !q.safe && q.clock == 0);
        // 어느 자리에서 잘려도 오류
        for n in 0..bytes.len() {
            assert_eq!(parse_quote(&bytes[..n]), Err(AttestError::Truncated), "{n}");
        }
        let mut long = bytes.clone();
        long.push(0);
        assert_eq!(parse_quote(&long), Err(AttestError::Trailing(1)));
        let mut magic = bytes.clone();
        magic[0] = 0;
        assert_eq!(parse_quote(&magic), Err(AttestError::Magic(0x0054_4347)));
        let mut kind = bytes.clone();
        kind[5] = 0x17; // TPM_ST_ATTEST_CERTIFY
        assert_eq!(parse_quote(&kind), Err(AttestError::NotAQuote(0x8017)));
    }

    #[test]
    fn the_pem_round_trips() {
        let tpm = Tpm::new();
        let point = tpm.key.public_key().as_ref().to_vec();
        assert_eq!(ak_point(&tpm.pem()).unwrap(), point);
        // 줄바꿈이 없어도 된다.
        let one_line: String = tpm.pem().lines().collect();
        assert_eq!(ak_point(&one_line).unwrap(), point);
        assert!(ak_point("-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----").is_err());
    }
}
