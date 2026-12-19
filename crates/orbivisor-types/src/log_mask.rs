//! 로그 줄의 비밀 같은 값 가리기(계획 138 §보안): 노드 로그(138-1)·VM 로그(138-2)·AI 도구(138-4)가 줄마다 부른다. 정규식 없이
//! 바이트를 한 번 훑는다. 덜 가리기보다 더 가리기를 고른다(`token: invalid`의 `invalid`도 가린다).
//!
//! - 열쇠 뒤 값: `password`·`passwd`·`token`·`secret`·`api_key`(`api-key`·`apikey`)·`authorization` 다음에 (따옴표,) `=`나 `:`가
//!   오면 그 뒤 값(빈칸·따옴표·`,;&)}]<>`까지)을 가린다. `Authorization: Bearer x`는 방식 낱말(Bearer·Basic·…)을 두고 값만.
//! - `-----BEGIN … PRIVATE KEY-----`부터 `-----END`까지의 본문(끝이 없으면 줄 끝까지)
//! - cephx 키 `AQ[A-Za-z0-9+/]{36,38}==`(실제 키는 28바이트 → 40자, 설계의 42자 꼴도)

use std::borrow::Cow;

/// 가린 값 자리
pub const MASK: &str = "••••";

const KEYS: &[&str] = &[
    "password",
    "passwd",
    "token",
    "secret",
    "api_key",
    "api-key",
    "apikey",
    "authorization",
];

/// 인증 머리의 방식 낱말(두고 그 뒤 값을 가린다)
const SCHEMES: &[&str] = &["bearer", "basic", "digest", "negotiate", "token"];

/// cephx 키 `AQ` 뒤 base64 글자 수의 범위
const CEPHX_BODY: std::ops::RangeInclusive<usize> = 36..=38;

fn is_b64(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'+' || b == b'/'
}

fn ends_value(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'"' | b'\'' | b',' | b';' | b'&' | b')' | b'}' | b']' | b'<' | b'>'
        )
}

fn starts_with_ci(hay: &[u8], needle: &str) -> bool {
    hay.len() >= needle.len() && hay[..needle.len()].eq_ignore_ascii_case(needle.as_bytes())
}

/// `i`에 cephx 키가 있으면 그 길이(앞 글자가 base64 글자가 아니고 뒤도 이어지지 않음)
fn cephx_at(b: &[u8], i: usize) -> Option<usize> {
    if !b[i..].starts_with(b"AQ") || (i > 0 && is_b64(b[i - 1])) {
        return None;
    }
    let body = b[i + 2..].iter().take_while(|&&c| is_b64(c)).count();
    let end = i + 2 + body;
    (CEPHX_BODY.contains(&body)
        && b[end..].starts_with(b"==")
        && b.get(end + 2).is_none_or(|&c| c != b'='))
    .then_some(end + 2 - i)
}

/// 열쇠 `key`가 `i`에서 끝나면 가릴 값의 [시작, 끝)
fn value_after(b: &[u8], mut j: usize, key: &str) -> Option<(usize, usize)> {
    let skip = |j: &mut usize, f: fn(u8) -> bool| {
        while *j < b.len() && f(b[*j]) {
            *j += 1;
        }
    };
    skip(&mut j, |c| c == b'"' || c == b'\'');
    skip(&mut j, |c| c == b' ' || c == b'\t');
    if j >= b.len() || !matches!(b[j], b'=' | b':') {
        return None;
    }
    j += 1;
    skip(&mut j, |c| c == b' ' || c == b'\t');
    // 따옴표로 연 값은 같은 따옴표까지(빈칸이 들어도)
    let quote = b.get(j).copied().filter(|&c| c == b'"' || c == b'\'');
    if quote.is_some() {
        j += 1;
    }
    if key == "authorization" {
        for scheme in SCHEMES {
            let end = j + scheme.len();
            if starts_with_ci(&b[j..], scheme) && b.get(end).is_some_and(|&c| c == b' ') {
                j = end;
                skip(&mut j, |c| c == b' ');
                break;
            }
        }
    }
    let start = j;
    while j < b.len() && quote.map_or(!ends_value(b[j]), |q| b[j] != q) {
        j += 1;
    }
    (j > start).then_some((start, j))
}

/// 줄 `line`의 비밀 같은 값을 [`MASK`]로 바꾼다. 바꿀 것이 없으면 빌린 그대로다.
pub fn mask_secrets(line: &str) -> Cow<'_, str> {
    let b = line.as_bytes();
    let mut out = String::new();
    // `out`에 아직 옮기지 않은 원문의 시작
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        // 모든 규칙이 ASCII로 시작하므로 ASCII 자리만 본다(글자 경계).
        if !b[i].is_ascii() {
            i += 1;
            continue;
        }
        if let Some(len) = cephx_at(b, i) {
            out.push_str(&line[copied..i]);
            out.push_str(MASK);
            i += len;
            copied = i;
            continue;
        }
        if b[i] == b'-' && b[i..].starts_with(b"-----BEGIN ") {
            let head_end = line[i + 11..].find("-----").map(|p| i + 11 + p + 5);
            if let Some(head_end) = head_end
                && line[i..head_end].contains("PRIVATE KEY")
            {
                out.push_str(&line[copied..head_end]);
                out.push_str(MASK);
                let end = line[head_end..]
                    .find("-----END")
                    .map_or(b.len(), |p| head_end + p);
                // 끝 표시는 그대로 옮긴다.
                i = end;
                copied = end;
                if end < b.len() {
                    i += 8;
                }
                continue;
            }
        }
        let mut hit = None;
        for key in KEYS {
            if starts_with_ci(&b[i..], key) {
                hit = value_after(b, i + key.len(), key);
                if hit.is_some() {
                    break;
                }
            }
        }
        if let Some((start, end)) = hit {
            out.push_str(&line[copied..start]);
            out.push_str(MASK);
            i = end;
            copied = end;
            continue;
        }
        i += 1;
    }
    if copied == 0 && out.is_empty() {
        return Cow::Borrowed(line);
    }
    out.push_str(&line[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실제 꼴(28바이트 → 40자)
    const CEPHX: &str = "AQBhIeclNue2H2aNYAgTqDSb+Ns3rUME4CBgLg==";

    #[test]
    fn key_values_are_masked() {
        let cases = [
            ("login password=hunter2 ok", "login password=•••• ok"),
            ("PASSWORD = 'hunter2'", "PASSWORD = '••••'"),
            ("db_passwd:abc;next", "db_passwd:••••;next"),
            ("url?token=abc123&x=1", "url?token=••••&x=1"),
            ("client_secret=s3cr3t", "client_secret=••••"),
            (
                r#"{"password": "p@ss w", "user":"a"}"#,
                r#"{"password": "••••", "user":"a"}"#,
            ),
            ("api_key: XYZ", "api_key: ••••"),
            ("x-api-key=XYZ", "x-api-key=••••"),
            (
                "Authorization: Bearer eyJhbGci.x.y",
                "Authorization: Bearer ••••",
            ),
            (
                "authorization: Basic dXNlcjpwdw==",
                "authorization: Basic ••••",
            ),
            ("Authorization: opaque", "Authorization: ••••"),
            // 값이 없으면 그대로
            ("password=", "password="),
            ("token expired for user", "token expired for user"),
            ("tokens=5", "tokens=5"),
        ];
        for (input, want) in cases {
            assert_eq!(mask_secrets(input), want, "{input}");
        }
    }

    #[test]
    fn cephx_keys_are_masked() {
        assert_eq!(CEPHX.len(), 40);
        // 설계의 꼴(38자)
        let long = "AQBvXk5lAAAAABAAy3QKk3uQm1n7Yp2f4tT5bJ6w==";
        assert_eq!(long.len(), 42);
        assert_eq!(mask_secrets(long), MASK);
        assert_eq!(
            mask_secrets(&format!("key = {CEPHX}")),
            format!("key = {MASK}")
        );
        assert_eq!(
            mask_secrets(&format!("[client.admin]\n\tkey={CEPHX}\n")),
            format!("[client.admin]\n\tkey={MASK}\n")
        );
        // 더 긴 base64의 가운데는 cephx 키가 아니다.
        let longer = format!("x{CEPHX}");
        assert_eq!(mask_secrets(&longer), longer);
        let shorter = "AQBvXk5lAAAAABAAy3QKk3uQm1n7Yp2f4t==";
        assert_eq!(mask_secrets(shorter), shorter);
    }

    #[test]
    fn private_keys_are_masked() {
        let pem = "got -----BEGIN RSA PRIVATE KEY-----\nMIIEow\nIBAAK\n-----END RSA PRIVATE KEY----- done";
        assert_eq!(
            mask_secrets(pem),
            "got -----BEGIN RSA PRIVATE KEY-----••••-----END RSA PRIVATE KEY----- done"
        );
        // 잘린 줄: 끝까지 가린다.
        assert_eq!(
            mask_secrets("-----BEGIN PRIVATE KEY-----MIIE"),
            "-----BEGIN PRIVATE KEY-----••••"
        );
        // 인증서는 비밀이 아니다.
        let cert = "-----BEGIN CERTIFICATE-----MIIB-----END CERTIFICATE-----";
        assert_eq!(mask_secrets(cert), cert);
    }

    #[test]
    fn plain_and_non_ascii_lines_are_borrowed() {
        assert!(matches!(
            mask_secrets("Started orbivisord.service"),
            Cow::Borrowed(_)
        ));
        assert_eq!(
            mask_secrets("한글 password=비밀 끝"),
            "한글 password=•••• 끝"
        );
        // 가린 결과를 다시 가려도 같다.
        let once = mask_secrets("password=a token=b").into_owned();
        assert_eq!(mask_secrets(&once), once);
    }
}
