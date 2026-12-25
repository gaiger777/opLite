//! 커널의 IMA 측정 기록 읽기(계획 170) — 순수 함수. `/sys/kernel/security/ima/binary_runtime_measurements`를 [`parse`]로 풀고
//! [`extend`]로 sha256 PCR 10을 다시 계산한다.
//!
//! 텍스트 기록은 쓰지 않는다: 파일 이름의 줄바꿈이 그대로 나와 가짜 줄을 끼울 수 있다.
//!
//! 한 줄 = PCR(u32) + 틀 해시(sha1 20바이트) + 틀 이름(u32 길이) + 자료(u32 길이). 자료 = 칸마다 u32 길이 + 바이트, `ima-ng`·`ima-sig`의
//! 첫 칸은 `알고리즘:\0` + 해시, 둘째는 경로 + `\0`. 길이는 노드의 바이트 차례다(지원하는 x86_64·aarch64는 little-endian).

use ring::digest::{SHA256, digest};

/// 커널이 쓰는 PCR(`CONFIG_IMA_MEASURE_PCR_IDX`)
pub const IMA_PCR: u8 = 10;
/// 첫 줄의 이름(부팅 PCR을 모은 값 — 파일이 아니다)
pub const BOOT_AGGREGATE: &str = "boot_aggregate";
/// 한 줄 자료의 상한(경로는 `PATH_MAX` 4096, 서명은 몇백 바이트)
const MAX_DATA: usize = 64 * 1024;

/// 기록 한 줄
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// PCR에 더한 값(자료의 sha256, 위반이면 `ff`×32)
    pub extended: [u8; 32],
    /// 파일을 가리키는 값: 보통 파일의 sha256이다. `note`가 있으면 sha256이 아니라 이 줄만의 값이라 꾸러미의 것과 같을 수 없고,
    /// 승인은 된다.
    pub hash: [u8; 32],
    /// 파일의 sha256을 모르는 까닭: root는 `security.ima` 속성으로 다른 해시를 쓰게 하거나, 쓰는 도중에 실행할 수 있다.
    pub note: Option<String>,
    /// 경로. 커널이 빈칸을 `_`로 바꾼다. 제어 문자는 그대로다 — 보일 때 [`printable`]을 쓴다.
    pub path: String,
    /// 재는 동안 파일을 쓰는 쪽이 있었다(해시를 믿을 수 없음).
    pub violation: bool,
    /// 기록에서 차지하는 바이트 수
    pub size: usize,
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, tail) = rest.split_at_checked(n)?;
    *rest = tail;
    Some(head)
}

fn le32(rest: &mut &[u8]) -> Option<usize> {
    take(rest, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

fn sized<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = le32(rest).filter(|n| *n <= MAX_DATA)?;
    take(rest, n)
}

/// 기록을 줄로 푼다. 잘렸거나 모르는 틀이면 Err(몇째 줄인지).
pub fn parse(bytes: &[u8]) -> Result<Vec<Entry>, String> {
    let mut rest = bytes;
    let mut out = Vec::new();
    while !rest.is_empty() {
        let e =
            parse_one(&mut rest).map_err(|e| format!("IMA measurement {}: {e}", out.len() + 1))?;
        out.push(e);
    }
    Ok(out)
}

fn parse_one(rest: &mut &[u8]) -> Result<Entry, &'static str> {
    const CUT: &str = "truncated";
    let start = rest.len();
    let pcr = le32(rest).ok_or(CUT)?;
    if pcr != usize::from(IMA_PCR) {
        return Err("not in PCR 10");
    }
    let violation = take(rest, 20).ok_or(CUT)?.iter().all(|b| *b == 0);
    let template = sized(rest).ok_or(CUT)?;
    if !matches!(template, b"ima-ng" | b"ima-sig") {
        return Err("an unknown template");
    }
    let data = sized(rest).ok_or(CUT)?;
    let mut fields = data;
    let hash = sized(&mut fields).ok_or(CUT)?;
    let path = sized(&mut fields).ok_or(CUT)?;
    let path = path.strip_suffix(&[0]).unwrap_or(path);
    let sha256 = hash
        .strip_prefix(b"sha256:\0")
        .and_then(|h| h.try_into().ok())
        .filter(|_| !violation);
    let own = |parts: &[&[u8]]| -> [u8; 32] {
        let bytes = parts.concat();
        digest(&SHA256, &bytes).as_ref().try_into().expect("sha256")
    };
    let (hash, note) = match sha256 {
        Some(h) => (h, None),
        // 위반 줄에는 해시가 없다: 경로로 가리킨다.
        None if violation => (
            own(&[b"violation\0", path]),
            Some("written to while in use".to_string()),
        ),
        None => {
            let name = hash.split(|b| *b == b':').next().unwrap_or_default();
            let name = String::from_utf8_lossy(name);
            (
                own(&[b"other\0", hash]),
                Some(format!("measured with {name}, not sha256")),
            )
        }
    };
    Ok(Entry {
        extended: if violation {
            [0xff; 32]
        } else {
            digest(&SHA256, data).as_ref().try_into().expect("sha256")
        },
        hash,
        note,
        path: String::from_utf8_lossy(path).into_owned(),
        violation,
        size: start - rest.len(),
    })
}

impl Entry {
    /// 기록의 첫 줄(`index` 0)인 `boot_aggregate`인지. 파일이 아니다. 다른 자리의 같은 이름은 파일이다 — 떼어 낸 마운트에서
    /// 실행한 파일은 이름만 남는다.
    pub fn is_boot(&self, index: u64) -> bool {
        index == 0 && self.path == BOOT_AGGREGATE
    }

    /// 화면에 쓸 경로([`printable`] 전): `note`가 있으면 붙인다.
    pub fn label(&self) -> String {
        let path: String = self.path.chars().take(400).collect();
        match &self.note {
            Some(note) => format!("{path} ({note})"),
            None => path,
        }
    }
}

/// 한 줄을 더한 뒤의 PCR 10(sha256 뱅크). 처음 값은 0×32다.
pub fn extend(pcr: [u8; 32], entry: &Entry) -> [u8; 32] {
    let both = [pcr, entry.extended].concat();
    digest(&SHA256, &both).as_ref().try_into().expect("sha256")
}

/// 화면·로그·상태에 쓸 경로: 제어 문자와 글 방향을 바꾸는 문자는 `\u{..}`로, 512자까지
pub fn printable(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars().take(512) {
        let hidden = matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
        if c.is_control() || hidden {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attest::hex;

    /// 노드와 같은 커널의 게스트(`swtpm`)에서 받은 기록. `PCR10`은 그때 TPM이 말한 sha256 PCR 10이다.
    const LOG: &[u8] = include_bytes!("../tests/fixtures/exec-watch/ima.bin");
    const PCR10: &str = "1d462e81387f5fa9a9adc8929bf23e9f174188937c9dd8b71249d720830a99f2";

    fn replay(entries: &[Entry]) -> String {
        hex(&entries.iter().fold([0; 32], extend))
    }

    #[test]
    fn a_real_log_replays_to_the_tpm_value() {
        let log = parse(LOG).unwrap();
        assert_eq!(log.len(), 8);
        assert_eq!(log.iter().map(|e| e.size).sum::<usize>(), LOG.len());
        assert_eq!(replay(&log), PCR10);
        assert_eq!(log[0].path, BOOT_AGGREGATE);
        assert_eq!(log[1].path, "/bin/busybox");
        // 이름을 바꿔도 같은 해시다.
        assert_eq!(log[5].path, "/tmp/a_b");
        assert_eq!(log[5].hash, log[1].hash);
        // 줄바꿈이 든 이름도 한 줄이다.
        assert_eq!(log[7].path, "/tmp/n\n10_fake");
        assert_eq!(printable(&log[7].path), "/tmp/n\\u{a}10_fake");
        assert!(log.iter().all(|e| !e.violation && e.note.is_none()));
    }

    #[test]
    fn a_changed_log_does_not_replay() {
        let log = parse(LOG).unwrap();
        let mut gone = log.clone();
        gone.remove(5);
        assert_ne!(replay(&gone), PCR10);
        let mut swapped = log.clone();
        swapped.swap(5, 6);
        assert_ne!(replay(&swapped), PCR10);
        let at = LOG.len() - 30;
        let mut edited = LOG.to_vec();
        edited[at] ^= 1;
        assert!(parse(&edited).map_or(true, |l| replay(&l) != PCR10));
    }

    #[test]
    fn broken_logs_are_rejected() {
        assert!(parse(&[]).unwrap().is_empty());
        let mut whole = 0;
        for n in 1..LOG.len() {
            whole += usize::from(parse(&LOG[..n]).is_ok());
        }
        // 줄이 딱 끝나는 자리에서만 풀린다.
        assert_eq!(whole, 7);
        let mut other = LOG.to_vec();
        other[0] = 11;
        assert!(parse(&other).unwrap_err().contains("measurement 1: not in"));
        let mut huge = LOG.to_vec();
        huge[24..28].fill(0xff);
        assert!(parse(&huge).is_err());
    }

    /// 위반 줄은 틀 해시가 0이고 PCR에는 `ff`×32가 더해진다.
    #[test]
    fn violations_have_no_hash() {
        let mut log = LOG.to_vec();
        log[4..24].fill(0);
        let e = &parse(&log).unwrap()[0];
        assert!(e.violation);
        assert_eq!(e.extended, [0xff; 32]);
        assert_eq!(e.label(), "boot_aggregate (written to while in use)");
        assert_ne!(e.hash, parse(LOG).unwrap()[0].hash);
        // 다른 해시로 잰 줄도 파일로 센다.
        let mut log = LOG.to_vec();
        let at = log.windows(8).position(|w| w == b"sha256:\0").unwrap();
        log[at..at + 6].copy_from_slice(b"sm3xyz");
        let e = &parse(&log).unwrap()[0];
        assert_eq!(
            e.label(),
            "boot_aggregate (measured with sm3xyz, not sha256)"
        );
        assert_ne!(e.hash, parse(LOG).unwrap()[0].hash);
        // 첫 줄만 부팅 값이다.
        assert!(e.is_boot(0) && !e.is_boot(1));
    }

    #[test]
    fn hidden_characters_are_escaped() {
        assert_eq!(
            printable("/a\u{202e}b\u{1b}[31m"),
            "/a\\u{202e}b\\u{1b}[31m"
        );
        assert_eq!(printable("/한글 이름"), "/한글 이름");
        assert_eq!(printable(&"가".repeat(600)).chars().count(), 512);
    }
}
