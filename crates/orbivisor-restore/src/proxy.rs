//! 부하 분산 프록시 VM(계획 178-2)의 에이전트와 orbivisord 사이의 규약. 틀은 [`crate::proto`]의 것을 쓴다: 데몬이 새 흐름
//! 번호로 `Req` 하나를 보내면 `Resp` 하나 이상과 `End`, 또는 `Err`가 온다. `Hello`·`Ack`는 없다.
//!
//! 데몬은 언제든 끊고 다시 붙을 수 있다. 에이전트는 끊긴 틀을 버리고, 데몬은 자기가 보낸 흐름 번호가 아닌 답을 버린다. 답이 없거나
//! 틀이 깨지면 데몬은 1초 넘게 끊었다가 다시 붙는다(에이전트는 끊긴 것을 보고 처음부터 읽는다).
//!
//! 답은 손님의 네트워크에서 온 바이트를 읽는 VM이 보낸 것이다. 데몬은 믿지 않는다.

use std::collections::HashMap;
use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

/// 프록시 VM의 virtio-serial 포트 이름
pub const PORT_NAME: &str = "org.orbivisor.proxy.0";
/// HAProxy 설정의 크기 상한(JSON에서 두 배가 되어도 틀 하나에 든다)
pub const MAX_CONFIG: usize = 480 << 10;
/// [`ProxyReply::Servers`] 하나의 줄 수 상한
pub const MAX_ROWS: usize = 1000;

/// 인증서 하나(사슬과 개인 키)의 크기 상한
pub const MAX_CERTIFICATE: usize = 128 << 10;
/// 프록시가 드는 인증서 파일의 수 상한(리스너 16개의 인증서 16개씩, 바꾸는 동안의 옛것까지)
pub const MAX_CERTIFICATES: usize = 512;

/// 인증서 파일의 이름: 내용의 SHA-256(16진수 소문자). 경로가 되므로 다른 글은 받지 않는다.
pub fn is_certificate_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProxyRequest {
    /// 다음 `Apply`의 설정이 이름으로 가리킬 인증서. 도는 설정은 바뀌지 않는다. 답: [`ProxyReply::Status`]
    Certificate {
        /// [`is_certificate_name`]을 지나는 이름
        name: String,
        /// 사슬과 개인 키(PEM)
        pem: String,
    },
    /// 주소를 주고 설정을 바꾼다. 설정이 틀리면 쓰던 것을 그대로 두고 `Err`로 까닭을 알린다. 답: [`ProxyReply::Status`]
    Apply {
        nic: ProxyNic,
        /// 이 설정의 이름(데몬이 정한다). 도는 것과 같으면 아무 일도 하지 않는다.
        revision: String,
        /// `global`을 뺀 HAProxy 설정. `global`은 에이전트가 쓴다.
        config: String,
    },
    /// 답: [`ProxyReply::Status`] 하나와 [`ProxyReply::Servers`] 0개 이상
    Status,
}

/// 개인 키는 찍지 않는다.
impl std::fmt::Debug for ProxyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Certificate { name, .. } => write!(f, "Certificate({name})"),
            Self::Apply { revision, .. } => write!(f, "Apply({revision})"),
            Self::Status => f.write_str("Status"),
        }
    }
}

/// 프록시의 하나뿐인 NIC
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyNic {
    pub address: Ipv4Addr,
    pub prefix: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<Ipv4Addr>,
    pub mtu: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum ProxyReply {
    Status(ProxyStatus),
    Servers { rows: Vec<ProxyRow> },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyStatus {
    pub image_version: String,
    /// 도는 설정. VM이 다시 켜지면 비어 있다(데몬이 다시 보낸다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// HAProxy가 돌고 있다
    pub running: bool,
    /// 죽거나 답하지 않아 다시 띄운 횟수
    pub restarts: u32,
    /// 마지막으로 다시 띄운 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// `show stat`의 한 줄. 설정을 다시 읽으면 0부터 다시 센다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyRow {
    /// 설정의 frontend·backend 이름
    pub proxy: String,
    /// `FRONTEND`·`BACKEND` 또는 서버 이름
    pub name: String,
    /// `OPEN`·`UP`·`DOWN`·`no check` 따위
    pub status: String,
    /// 지금 열린 연결
    pub current: u64,
    /// 지금까지의 연결
    pub total: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    /// 서버에 연결하지 못한 횟수
    pub connect_errors: u64,
    /// HTTP 답 1xx~5xx
    pub responses: [u64; 5],
    /// 받은 HTTP 요청(FRONTEND만)
    pub requests: u64,
    /// 실패한 TLS 연결(FRONTEND만)
    pub tls_failed: u64,
    /// 마지막 요청 수백 개에서 서버가 답을 시작하기까지의 평균 ms
    pub response_ms: u64,
}

/// CSV 한 줄. HAProxy는 쉼표나 따옴표가 든 칸을 큰따옴표로 감싸고 따옴표를 겹쳐 적는다.
fn csv_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                fields.last_mut().expect("never empty").push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(String::new()),
            c => fields.last_mut().expect("never empty").push(c),
        }
    }
    fields
}

/// `show stat`의 CSV. 칸은 머리줄의 이름으로 찾는다. 머리줄이 없으면 None.
pub fn parse_stats(text: &str) -> Option<Vec<ProxyRow>> {
    let mut lines = text.lines();
    let header = csv_fields(lines.next()?.strip_prefix("# ")?);
    let column: HashMap<&str, usize> = header
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    let rows = lines.filter(|l| !l.is_empty()).map(|line| {
        let fields = csv_fields(line);
        let text = |name: &str| -> String {
            column
                .get(name)
                .and_then(|i| fields.get(*i))
                .cloned()
                .unwrap_or_default()
        };
        let number = |name: &str| text(name).parse().unwrap_or(0);
        ProxyRow {
            proxy: text("pxname"),
            name: text("svname"),
            status: text("status"),
            current: number("scur"),
            total: number("stot"),
            bytes_in: number("bin"),
            bytes_out: number("bout"),
            connect_errors: number("econ"),
            responses: ["hrsp_1xx", "hrsp_2xx", "hrsp_3xx", "hrsp_4xx", "hrsp_5xx"].map(number),
            requests: number("req_tot"),
            tls_failed: number("ssl_failed_handshake"),
            response_ms: number("rtime"),
        }
    });
    Some(rows.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_are_read_by_column_name() {
        let text = "# pxname,svname,scur,stot,bin,bout,econ,status,last_chk,hrsp_1xx,hrsp_2xx,hrsp_3xx,hrsp_4xx,hrsp_5xx,req_tot,rtime,ssl_failed_handshake,\n\
            f0,FRONTEND,1,9,100,2000,,OPEN,,0,7,0,1,1,9,,4,\n\
            b0,s1,0,3,10,20,2,DOWN,\"refused, \"\"x\"\"\",0,1,0,0,2,3,12,0,\n\n";
        let rows = parse_stats(text).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].current, rows[0].total), (1, 9));
        assert_eq!(rows[0].connect_errors, 0);
        assert_eq!(rows[0].responses, [0, 7, 0, 1, 1]);
        // 따옴표 안의 쉼표가 뒤 칸을 밀지 않는다.
        assert_eq!(rows[1].status, "DOWN");
        assert_eq!(rows[1].connect_errors, 2);
        assert_eq!(rows[1].responses, [0, 1, 0, 0, 2]);
        assert_eq!((rows[0].requests, rows[0].tls_failed), (9, 4));
        assert_eq!(rows[1].response_ms, 12);
    }

    #[test]
    fn other_text_is_not_stats() {
        assert_eq!(parse_stats(""), None);
        assert_eq!(parse_stats("Can't connect to the target CLI!\n"), None);
    }

    #[test]
    fn a_full_reply_fits_in_a_frame() {
        let row = ProxyRow {
            proxy: "b".repeat(32),
            name: "s".repeat(32),
            status: "DOWN (agent)".into(),
            current: u64::MAX,
            total: u64::MAX,
            bytes_in: u64::MAX,
            bytes_out: u64::MAX,
            connect_errors: u64::MAX,
            responses: [u64::MAX; 5],
            requests: u64::MAX,
            tls_failed: u64::MAX,
            response_ms: u64::MAX,
        };
        let reply = ProxyReply::Servers {
            rows: vec![row; MAX_ROWS],
        };
        assert!(serde_json::to_vec(&reply).unwrap().len() < crate::proto::MAX_PAYLOAD);
    }

    #[test]
    fn a_certificate_name_is_never_a_path() {
        assert!(is_certificate_name(&"0a".repeat(32)));
        for name in [
            "",
            "../x",
            &"0A".repeat(32),
            &"0a".repeat(33),
            &format!("/{}", "a".repeat(63)),
        ] {
            assert!(!is_certificate_name(name), "{name}");
        }
    }

    #[test]
    fn a_request_never_prints_the_private_key() {
        let request = ProxyRequest::Certificate {
            name: "n".into(),
            pem: "SECRET".into(),
        };
        assert_eq!(format!("{request:?}"), "Certificate(n)");
        let pem = "\n".repeat(MAX_CERTIFICATE);
        let request = ProxyRequest::Certificate {
            name: "n".into(),
            pem,
        };
        assert!(serde_json::to_vec(&request).unwrap().len() <= crate::proto::MAX_PAYLOAD);
    }

    #[test]
    fn the_largest_config_fits_in_a_frame() {
        let request = ProxyRequest::Apply {
            nic: ProxyNic {
                address: Ipv4Addr::new(10, 0, 0, 2),
                prefix: 24,
                gateway: None,
                mtu: 1442,
            },
            revision: "r".into(),
            // JSON에서 두 글자가 되는 줄바꿈이 많아도
            config: "\n".repeat(MAX_CONFIG),
        };
        assert!(serde_json::to_vec(&request).unwrap().len() <= crate::proto::MAX_PAYLOAD);
    }
}
