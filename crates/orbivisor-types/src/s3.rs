//! S3 오브젝트 스토리지(계획 195): 관리형 Ceph의 게이트웨이(RGW) 설정. Ceph 리소스의 `s3`에 하나만 있고, 게이트웨이를 돌리는 노드는
//! 상태의 `rgw`다. 비밀은 여기 없다(게이트웨이의 키는 그 노드의 키링에만 있다).

use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::host::valid_host;
use crate::lb_proxy::LbCertRef;

/// S3 주소(VIP) 수의 상한
pub const MAX_ADDRESSES: usize = 8;
/// 기본 포트
pub const DEFAULT_PORT: u16 = 443;
/// `host`의 가장 긴 길이. 앞에 버킷 이름(63자)과 점이 붙어도 DNS 이름의 상한(253자) 안에 든다.
pub const MAX_HOST: usize = 253 - 64;
/// 관리 API의 포트(계획 13). 게이트웨이가 쓰면 API가 뜨지 못한다.
const API_PORT: u16 = 8006;

/// S3 게이트웨이의 설정. 옛 노드는 이 칸을 풀지 못하므로 기능 `ceph-s3`가 모든 노드에 있을 때만 적는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephS3 {
    /// 클라이언트가 쓰는 이름(`s3.example.com`). 버킷은 `버킷.host`로도 불린다.
    pub host: String,
    /// 게이트웨이가 답하는 노드에만 붙는 주소(`10.0.0.50/24`). 비면 노드의 주소를 쓴다(앞에 부하 분산기를 둔 곳).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub addresses: Vec<String>,
    #[serde(default = "default_port", skip_serializing_if = "is_default_port")]
    #[cfg_attr(feature = "openapi", schema(default = default_port))]
    pub port: u16,
    /// 쓸 인증서. 없으면 클러스터 CA가 낸다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub certificate: Option<LbCertRef>,
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

fn is_default_port(port: &u16) -> bool {
    *port == DEFAULT_PORT
}

/// 게이트웨이가 모자란 까닭(대표 게이트웨이 노드의 에이전트가 적고 경보가 본다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CephS3Trouble {
    /// 답하는 게이트웨이가 없다. S3가 멈췄다.
    NoneAnswers,
    /// 답하지 않는 게이트웨이가 있다.
    SomeDown,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum S3Error {
    #[error(
        "host {0:?} must be a lower-case DNS name with a dot, at most {MAX_HOST} characters long \
         (for example s3.example.com)"
    )]
    Host(String),
    #[error("{0:?} is not an IPv4 address with a prefix length (for example 10.0.0.50/24)")]
    Address(String),
    #[error("address {0} is listed twice")]
    Twice(Ipv4Addr),
    #[error("at most {MAX_ADDRESSES} addresses are allowed")]
    TooMany,
    #[error("port {0} cannot be used for S3")]
    Port(u16),
}

/// `10.0.0.50/24` 꼴의 주소와 접두사 길이
pub fn parse_address(text: &str) -> Result<(Ipv4Addr, u8), S3Error> {
    let bad = || S3Error::Address(text.to_string());
    let (ip, prefix) = text.split_once('/').ok_or_else(bad)?;
    let ip: Ipv4Addr = ip.parse().map_err(|_| bad())?;
    if prefix.is_empty() || prefix.len() > 2 || !prefix.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let prefix: u8 = prefix.parse().map_err(|_| bad())?;
    let special = ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_link_local();
    if !(1..=32).contains(&prefix) || special {
        return Err(bad());
    }
    Ok((ip, prefix))
}

impl CephS3 {
    pub fn validate(&self) -> Result<(), S3Error> {
        let host = &self.host;
        let named = host.contains('.')
            && host.len() <= MAX_HOST
            && valid_host(host)
            && host.parse::<std::net::IpAddr>().is_err()
            && !host.bytes().any(|b| b.is_ascii_uppercase());
        if !named {
            return Err(S3Error::Host(host.clone()));
        }
        if self.addresses.len() > MAX_ADDRESSES {
            return Err(S3Error::TooMany);
        }
        let mut seen = Vec::new();
        for text in &self.addresses {
            let (ip, _) = parse_address(text)?;
            if seen.contains(&ip) {
                return Err(S3Error::Twice(ip));
            }
            seen.push(ip);
        }
        if self.port == 0 || self.port == API_PORT {
            return Err(S3Error::Port(self.port));
        }
        Ok(())
    }

    /// 클러스터 CA가 낼 인증서의 이름: `host`, `*.host`, S3 주소. 노드 주소는 넣지 않는다. 게이트웨이가 쥔 키로 같은 주소의 관리
    /// API를 흉내 낼 수 있게 된다.
    pub fn cert_names(&self) -> Vec<String> {
        let ips = self
            .addresses
            .iter()
            .filter_map(|a| Some(parse_address(a).ok()?.0.to_string()));
        [self.host.clone(), format!("*.{}", self.host)]
            .into_iter()
            .chain(ips)
            .collect()
    }
}

/// 노드 `node`의 게이트웨이 이름(`client.{이름}`과 유닛 `ceph-radosgw@{이름}`에 쓴다)
pub fn rgw_name(node: &str) -> String {
    format!("rgw.{node}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s3(host: &str, addresses: &[&str]) -> CephS3 {
        CephS3 {
            host: host.into(),
            addresses: addresses.iter().map(|a| a.to_string()).collect(),
            port: DEFAULT_PORT,
            certificate: None,
        }
    }

    #[test]
    fn s3_storage_format_is_stable() {
        let json = serde_json::json!({ "host": "s3.example.com" });
        let small: CephS3 = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(small, s3("s3.example.com", &[]));
        assert_eq!(serde_json::to_value(&small).unwrap(), json);
        let id = uuid::Uuid::from_u128(7);
        let full = CephS3 {
            port: 8443,
            certificate: Some(LbCertRef::Uploaded(id)),
            ..s3("s3.example.com", &["10.0.0.50/24"])
        };
        let json = serde_json::json!({
            "host": "s3.example.com", "addresses": ["10.0.0.50/24"], "port": 8443,
            "certificate": { "uploaded": id },
        });
        assert_eq!(serde_json::to_value(&full).unwrap(), json);
        assert_eq!(serde_json::from_value::<CephS3>(json).unwrap(), full);
        assert_eq!(
            serde_json::to_value(CephS3Trouble::NoneAnswers).unwrap(),
            "none-answers"
        );
    }

    #[test]
    fn s3_settings_are_checked() {
        s3("s3.example.com", &["10.0.0.50/24", "10.0.0.51/24"])
            .validate()
            .unwrap();
        s3("s3.lab", &[]).validate().unwrap();
        let long = format!("{}.example.com", "a.".repeat(100));
        for host in [
            "",
            "s3",
            "S3.example.com",
            "10.0.0.50",
            "s3_x.example.com",
            "*.example.com",
            ".example.com",
            long.as_str(),
        ] {
            let got = s3(host, &[]).validate();
            assert_eq!(got, Err(S3Error::Host(host.into())), "{host}");
        }
        for address in [
            "10.0.0.50",
            "10.0.0.50/0",
            "10.0.0.50/33",
            "10.0.0.50/+8",
            "0.0.0.0/24",
            "127.0.0.1/8",
            "169.254.1.1/16",
            "224.0.0.1/24",
            "fd00::1/64",
        ] {
            let got = s3("s3.example.com", &[address]).validate();
            assert_eq!(got, Err(S3Error::Address(address.into())), "{address}");
        }
        // 접두사가 달라도 같은 주소다.
        assert_eq!(
            s3("s3.example.com", &["10.0.0.50/24", "10.0.0.50/16"]).validate(),
            Err(S3Error::Twice(Ipv4Addr::new(10, 0, 0, 50)))
        );
        let nine: Vec<String> = (1..=9).map(|i| format!("10.0.0.{i}/24")).collect();
        let nine: Vec<&str> = nine.iter().map(String::as_str).collect();
        s3("s3.example.com", &nine[..8]).validate().unwrap();
        assert_eq!(
            s3("s3.example.com", &nine).validate(),
            Err(S3Error::TooMany)
        );
        for port in [0, 8006] {
            let s3 = CephS3 {
                port,
                ..s3("s3.example.com", &[])
            };
            assert_eq!(s3.validate(), Err(S3Error::Port(port)));
        }
    }

    #[test]
    fn the_longest_host_leaves_room_for_a_bucket_name() {
        let label = "a".repeat(62);
        let host = format!("{label}.{label}.{label}");
        assert_eq!(host.len(), MAX_HOST - 1);
        let s3 = s3(&host, &[]);
        s3.validate().unwrap();
        assert!(valid_host(&format!("{}.{host}", "b".repeat(63))));
    }

    #[test]
    fn s3_certificate_names_have_no_node_address() {
        let names = s3("s3.example.com", &["10.0.0.50/24"]).cert_names();
        assert_eq!(names, ["s3.example.com", "*.s3.example.com", "10.0.0.50"]);
    }

    #[test]
    fn a_gateway_is_named_after_its_node() {
        assert_eq!(rgw_name("node1"), "rgw.node1");
    }
}
