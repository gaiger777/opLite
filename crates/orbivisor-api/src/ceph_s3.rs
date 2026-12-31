//! S3 게이트웨이(계획 195)의 API: 켜기·보기·바꾸기·끄기(`/ceph/s3`)와 게이트웨이 노드 더하기·빼기(`/ceph/rgw`). 모두 클러스터 관리자의
//! 일이고 Task를 돌려준다. 다른 Ceph Task와 한 번에 하나다(409 `ceph_busy`).
//!
//! 게이트웨이는 사용자가 닿는 프로세스이고 `host`와 `*.host`의 개인 키를 쥔다. 그 키로 관리 API를 흉내 낼 수 없게 이름과 주소가 API나
//! 노드의 것과 겹치면 받지 않는다([`check_host`], [`check_addresses`]).

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::Cluster;
use orbivisor_driver::{VipAddress, on_link};
use orbivisor_types::acme::{CertificateInstall, CertificateSpec};
use orbivisor_types::bucket::BucketSpec;
use orbivisor_types::ceph::{
    CEPH_NAME, CephAdminOp, CephCluster, CephNodeRequest, CephPoolPolicy, CephRemoveQuery,
    CephSpec, node_has_ip,
};
use orbivisor_types::lb_proxy::LbCertRef;
use orbivisor_types::node::{CEPH_CRUSH_TOPOLOGY, CEPH_S3, Node, NodeSpec};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::s3::{CephS3, parse_address};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::tls_certificate::TlsCertificateSpec;
use orbivisor_types::vip::VipHolderSpec;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::acme::ari;
use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::backup_jobs::present;
use crate::backups::check_online;
use crate::ceph::{
    check_busy, create_exclusive, daemon_node, pool_node, replica_size, require_ceph,
    require_ready, run_admin, status_unreachable, status_view, unreachable,
};
use crate::ceph_fs::{check_keys_free, roomiest};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::resources::lookup;
use crate::state::AppState;
use crate::vip::S3_HOLDER_LABEL;

/// 노드를 고르지 않았을 때 게이트웨이를 두는 노드 수
const DEFAULT_GATEWAYS: usize = 2;

/// `POST /ceph/s3`의 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CephS3Request {
    pub s3: CephS3,
    /// 게이트웨이를 둘 노드(이름이나 id). 없으면 게이트웨이가 둘이 되게 여유 메모리가 많은 노드
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub nodes: Option<Vec<String>>,
    /// 복제 수 1~3(기본: min(3, OSD가 있는 호스트 수)). 이레이저 코딩이면 객체가 아닌 풀의 것이다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub size: Option<u8>,
    /// 객체를 두는 풀의 저장 정책
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub policy: Option<CephPoolPolicy>,
}

/// `PATCH /ceph/s3`의 본문(준 것만 바뀐다)
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CephS3Patch {
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub host: Option<String>,
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub addresses: Option<Vec<String>>,
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub port: Option<u16>,
    /// `null`이면 클러스터 CA가 낸다.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<LbCertRef>, nullable, default)]
    pub certificate: Option<Option<LbCertRef>>,
}

/// `GET /ceph/s3`의 답
#[derive(Debug, Serialize, ToSchema)]
pub struct CephS3View {
    pub settings: CephS3,
    pub gateways: Vec<S3GatewayView>,
    pub addresses: Vec<S3AddressView>,
    pub certificate: S3CertificateView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum S3GatewayState {
    /// 답한다.
    Ok,
    /// 노드는 켜져 있지만 게이트웨이가 답하지 않는다.
    Silent,
    /// 노드가 꺼져 있다.
    Offline,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct S3GatewayView {
    pub node: Uuid,
    pub name: String,
    pub state: S3GatewayState,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct S3AddressView {
    pub address: String,
    /// 지금 이 주소로 답하는 노드의 이름. 없으면 이 주소에 닿지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub node: Option<String>,
}

/// 게이트웨이의 인증서. 클러스터 CA가 내는 것은 노드마다 다르고 저절로 갱신되므로 이름만 있다.
#[derive(Debug, Default, Serialize, ToSchema)]
pub struct S3CertificateView {
    /// 올린 인증서나 ACME 인증서의 이름
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub name: Option<String>,
    /// 인증서에 적힌 이름들(SAN)
    pub names: Vec<String>,
    /// 끝나는 때(유닉스 초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub not_after: Option<i64>,
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::bad_request(message).with_code("invalid_s3")
}

fn enabled(ceph: &CephCluster) -> Result<&CephS3, ApiError> {
    let s3 = ceph.spec.s3.as_ref();
    s3.ok_or_else(|| ApiError::not_found("S3 is not enabled"))
}

fn ips(s3: &CephS3) -> Vec<Ipv4Addr> {
    let parsed = s3.addresses.iter().filter_map(|a| parse_address(a).ok());
    parsed.map(|(ip, _)| ip).collect()
}

/// `name`이 S3의 이름 `host`이거나 그 아래인지. 게이트웨이의 인증서에는 `*.host`가 있다.
fn under(name: &str, host: &str) -> bool {
    let name = name.trim_start_matches("*.").to_ascii_lowercase();
    name == host || name.ends_with(&format!(".{host}"))
}

/// 인증서의 이름 `cert`가 `name`을 증명하는지(`*.`은 한 마디)
fn proves(cert: &str, name: &str) -> bool {
    let (cert, name) = (cert.to_ascii_lowercase(), name.to_ascii_lowercase());
    cert == name
        || cert.strip_prefix("*.").is_some_and(|parent| {
            name.split_once('.')
                .is_some_and(|(first, rest)| !first.is_empty() && rest == parent)
        })
}

/// S3를 켰으면 관리 API가 쓰려는 이름 `names`가 S3의 이름과 겹치지 않고, S3의 인증서가 그것을 증명하지 않아야 한다(400).
pub(crate) fn check_api_names<'a>(
    cluster: &Cluster,
    mut names: impl Iterator<Item = &'a str>,
) -> Result<(), ApiError> {
    let ceph = cluster.get_by_name::<CephSpec>(CEPH_NAME)?;
    let Some(s3) = ceph.and_then(|c| c.spec.s3) else {
        return Ok(());
    };
    let held = certificate_view(cluster, &s3)?.names;
    let theirs = |n: &str| under(n, &s3.host) || held.iter().any(|c| proves(c, n));
    match names.find(|n| theirs(n)) {
        Some(n) => Err(ApiError::bad_request(format!(
            "{n:?} is a name of S3 ({}); the S3 gateway holds the certificate for it",
            s3.host
        ))),
        None => Ok(()),
    }
}

/// 관리 API와 노드의 이름과 주소
fn api_names(cluster: &Cluster, nodes: &[Node]) -> Result<Vec<String>, ApiError> {
    let settings = crate::settings::current(cluster)?.spec;
    let mut names = settings.api_names;
    let origins = settings.web_origins.iter();
    names.extend(origins.filter_map(|o| Some(crate::two_factor::origin_host(o)?.to_string())));
    for n in nodes {
        names.push(n.name.clone());
        names.push(crate::two_factor::host_name(&n.spec.address).to_string());
    }
    let (_, certs) = cluster.list::<CertificateSpec>()?;
    let api = certs
        .into_iter()
        .filter(|c| c.spec.install == CertificateInstall::Api);
    names.extend(api.flat_map(|c| c.spec.names));
    Ok(names)
}

/// `host`와 그 아래에 관리 API나 노드의 이름이 없어야 한다.
fn check_host(cluster: &Cluster, host: &str, nodes: &[Node]) -> Result<(), ApiError> {
    let names = api_names(cluster, nodes)?;
    match names.iter().find(|n| under(n, host)) {
        Some(n) => Err(invalid(format!(
            "host {host:?} covers {n:?}, a name of the management API or of a node; the S3 gateway would hold a \
             certificate for it. Choose another name"
        ))),
        None => Ok(()),
    }
}

/// S3의 새 주소가 노드나 관리 VIP의 것이 아니어야 한다. `ours`는 이미 S3의 것인 주소다(붙은 노드의 주소로도 보고된다).
fn check_addresses(
    cluster: &Cluster,
    s3: &CephS3,
    ours: &[Ipv4Addr],
    nodes: &[Node],
) -> Result<(), ApiError> {
    for ip in ips(s3).into_iter().filter(|ip| !ours.contains(ip)) {
        if let Some(n) = nodes.iter().find(|n| node_has_ip(n, IpAddr::V4(ip))) {
            return Err(invalid(format!("{ip} is an address of node {:?}", n.name)));
        }
        // S3에서 뺀 주소의 주인이 남아 있을 수 있다(바꾸기 Task가 도중에 끊김).
        let vip = cluster.get_by_name::<VipHolderSpec>(&ip.to_string())?;
        if vip.is_some_and(|h| !h.labels.contains_key(S3_HOLDER_LABEL)) {
            return Err(invalid(format!(
                "{ip} is a virtual IP of the management API"
            )));
        }
    }
    Ok(())
}

/// 노드 `node`가 쥘 수 있는 S3 주소
fn holds<'a>(node: &Node, s3: &'a CephS3) -> Vec<&'a str> {
    let addresses = (node.status.interfaces.iter()).flat_map(|i| {
        let parsed = i.addresses.iter().filter_map(|a| a.parse().ok());
        parsed.map(|a: VipAddress| (i.name.clone(), a))
    });
    let own: Vec<(String, VipAddress)> = addresses.collect();
    let floating = ips(s3);
    let can =
        |a: &&str| parse_address(a).is_ok_and(|(ip, _)| on_link(&own, ip, &floating).is_some());
    s3.addresses
        .iter()
        .map(String::as_str)
        .filter(can)
        .collect()
}

/// `node`가 멈추면 게이트웨이 `left` 가운데 맡을 노드가 없는 S3 주소
pub(crate) fn left_behind(ceph: &CephCluster, node: &Node, left: &[&Node]) -> Option<String> {
    let s3 = ceph.spec.s3.as_ref()?;
    let mut mine = holds(node, s3).into_iter();
    mine.find(|a| !left.iter().any(|n| holds(n, s3).contains(a)))
        .map(String::from)
}

/// 게이트웨이 노드 `nodes`가 저마다 S3 주소 하나는 쥘 수 있고, 어느 주소든 쥘 노드가 있어야 한다. 주소가 없으면 노드의 주소를 쓴다.
fn check_places<'a>(s3: &CephS3, nodes: impl Iterator<Item = &'a Node>) -> Result<(), ApiError> {
    if s3.addresses.is_empty() {
        return Ok(());
    }
    let mut held = Vec::new();
    for n in nodes {
        let can = holds(n, s3);
        if can.is_empty() {
            return Err(invalid(format!(
                "node {:?} has no address in the subnet of any S3 address, so it cannot serve them",
                n.name
            )));
        }
        held.extend(can);
    }
    let homeless = s3.addresses.iter().find(|a| !held.contains(&a.as_str()));
    match homeless {
        Some(a) => Err(invalid(format!(
            "no S3 gateway node has an address in the subnet of {a}"
        ))),
        None => Ok(()),
    }
}

/// 새로 고른 인증서가 있고 S3용이며 `host`를 증명해야 한다. 이미 쓰던 것은 이름만 본다.
fn check_certificate(
    cluster: &Cluster,
    s3: &CephS3,
    old: Option<LbCertRef>,
    nodes: &[Node],
) -> Result<(), ApiError> {
    let Some(cert) = s3.certificate else {
        return Ok(());
    };
    let names = match cert {
        LbCertRef::Uploaded(id) => {
            let Some(c) = cluster.get::<TlsCertificateSpec>(id)? else {
                return Err(invalid(format!("tls-certificate {id} not found")));
            };
            let leaf = ari::leaf(&c.spec.chain_pem);
            leaf.map_err(|e| invalid(format!("tls-certificate {:?}: {e}", c.name)))?
                .names
        }
        LbCertRef::Acme(id) => {
            let Some(c) = cluster.get::<CertificateSpec>(id)? else {
                return Err(invalid(format!("certificate {id} not found")));
            };
            if c.spec.install != CertificateInstall::S3 {
                return Err(invalid(format!(
                    "certificate {:?} is not for S3; set its install to s3",
                    c.name
                )));
            }
            match c.status.shared {
                Some(issued) => issued.names,
                // 쓰던 인증서는 이름을 바꿔 다시 받는 중일 수 있다.
                None if old == s3.certificate => return Ok(()),
                None => {
                    return Err(invalid(format!(
                        "certificate {:?} has not been issued yet",
                        c.name
                    )));
                }
            }
        }
    };
    check_cert_names(cluster, &s3.host, &names, nodes)
}

/// 이름이 `names`인 인증서를 S3 `host`에 써도 되는지. `host`를 증명해야 하고, 관리 API나 노드의 것까지 증명하면 안 된다: 게이트웨이가
/// 쥔 키로 그것을 흉내 낼 수 있다.
fn check_cert_names(
    cluster: &Cluster,
    host: &str,
    names: &[String],
    nodes: &[Node],
) -> Result<(), ApiError> {
    if !names.iter().any(|n| proves(n, host)) {
        return Err(invalid(format!(
            "the certificate is for {}, not for {host}",
            names.join(", ")
        )));
    }
    let api = api_names(cluster, nodes)?;
    match api.iter().find(|n| names.iter().any(|c| proves(c, n))) {
        Some(n) => Err(invalid(format!(
            "the certificate is also for {n:?}, a name of the management API or of a node; the S3 gateway would hold \
             the key for it. Use a certificate for {host} only"
        ))),
        None => Ok(()),
    }
}

/// S3가 인증서 `cert`를 쓰면, 그것을 이름이 `names`인 것으로 바꿔도 되는지 본다.
pub(crate) fn check_replaced(
    cluster: &Cluster,
    cert: LbCertRef,
    names: &[String],
) -> Result<(), ApiError> {
    let ceph = cluster.get_by_name::<CephSpec>(CEPH_NAME)?;
    let s3 = ceph.and_then(|c| c.spec.s3);
    let Some(s3) = s3.filter(|s3| s3.certificate == Some(cert)) else {
        return Ok(());
    };
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    check_cert_names(cluster, &s3.host, names, &nodes)
}

/// 설정 `s3`를 써도 되는지. `old`는 지금의 설정이다.
fn check_settings(
    cluster: &Cluster,
    s3: &CephS3,
    old: Option<&CephS3>,
    nodes: &[Node],
) -> Result<(), ApiError> {
    s3.validate().map_err(|e| invalid(e.to_string()))?;
    check_host(cluster, &s3.host, nodes)?;
    check_addresses(cluster, s3, &old.map(ips).unwrap_or_default(), nodes)?;
    check_certificate(cluster, s3, old.and_then(|o| o.certificate), nodes)
}

/// 게이트웨이를 더할 노드. 고르지 않았으면 S3 주소를 쥘 수 있는 노드 가운데서 고른다.
fn gateway_nodes(
    state: &AppState,
    ceph: &CephCluster,
    s3: &CephS3,
    asked: Option<&[String]>,
    nodes: &[Node],
) -> Result<Vec<Node>, ApiError> {
    let have = &ceph.status.rgw;
    let new = match asked {
        Some(keys) => {
            let mut out: Vec<Node> = Vec::new();
            for key in keys {
                let node = daemon_node(state, key)?;
                if !have.contains(&node.id) && !out.iter().any(|n| n.id == node.id) {
                    out.push(node);
                }
            }
            out
        }
        None => roomiest(
            state,
            have,
            DEFAULT_GATEWAYS.saturating_sub(have.len()),
            |n| s3.addresses.is_empty() || !holds(n, s3).is_empty(),
        )?,
    };
    let kept = nodes.iter().filter(|n| have.contains(&n.id));
    let all: Vec<&Node> = kept.chain(&new).collect();
    if all.is_empty() && asked.is_some() {
        return Err(invalid("S3 needs at least one gateway node"));
    }
    if all.is_empty() {
        return Err(invalid(format!(
            "no node can run a gateway: none is online with an address in the subnet of {}",
            s3.addresses.join(", ")
        )));
    }
    check_places(s3, all.into_iter())?;
    Ok(new)
}

/// S3를 켠다: `ceph-s3-enable` Task(202, mon 노드에서 돈다). RBD 클라이언트 키의 권한을 좁히고 객체 풀과 zone, 노드마다 게이트웨이를
/// 만든다. 이미 켰으면 같은 설정으로만 다시 부를 수 있다(실패한 데서 잇거나 게이트웨이를 더한다. 다르면 409 `ceph_s3_exists`). 설정이
/// 맞지 않거나 주소를 쥘 노드가 없으면 400 `invalid_s3`.
#[utoipa::path(post, path = "/ceph/s3", tag = "ceph",
    request_body = CephS3Request,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn enable_s3(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephS3Request>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_S3)?;
    let policy = req.policy.unwrap_or_default();
    if policy.failure_domain.is_topology() {
        require_feature(&state.cluster, CEPH_CRUSH_TOPOLOGY)?;
    }
    policy.validate().map_err(ApiError::bad_request)?;
    let ceph = require_ceph(&state.cluster)?;
    let s3 = req.s3;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        if ceph.spec.s3.as_ref().is_some_and(|now| *now != s3) {
            return Err(ApiError::conflict(
                "ceph_s3_exists",
                "S3 is already enabled with other settings; change them instead",
            ));
        }
        // 켜기는 있는 게이트웨이도 모두 맞춘다.
        for node in &ceph.status.rgw {
            check_online(&state, *node)?;
        }
        check_busy(&state.cluster, ceph, None)?;
        check_keys_free(&state.cluster, ceph)
    };
    check(&ceph)?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    check_settings(&state.cluster, &s3, ceph.spec.s3.as_ref(), &nodes)?;
    let gateways = gateway_nodes(&state, &ceph, &s3, req.nodes.as_deref(), &nodes)?;
    let view = status_view(&state, &ceph, false).await?;
    if view.stale {
        return Err(status_unreachable(&view.error.unwrap_or_default()));
    }
    let size = replica_size(&view.report, &policy, req.size)?;
    let node = pool_node(&state, &ceph)?;
    let names: Vec<&str> = gateways.iter().map(|n| n.name.as_str()).collect();
    audit.detail(format!(
        "ceph s3 enable {}{} size {size} nodes {}",
        s3.host,
        described(&s3.addresses),
        names.join(",")
    ));
    let op = TaskOp::CephS3Enable {
        s3: s3.clone(),
        size,
        policy,
        nodes: gateways.iter().map(|n| n.id).collect(),
    };
    let task = create_exclusive(&state, op, node, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

fn described(addresses: &[String]) -> String {
    match addresses {
        [] => String::new(),
        some => format!(" addresses {}", some.join(",")),
    }
}

/// S3의 설정과 게이트웨이·주소의 상태. 켜지 않았으면 404
#[utoipa::path(get, path = "/ceph/s3", tag = "ceph",
    responses((status = 200, body = CephS3View), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_s3(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<CephS3View>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::Ceph)?;
    let ceph = require_ceph(&state.cluster)?;
    let s3 = enabled(&ceph)?.clone();
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let gateways: Vec<S3GatewayView> = nodes
        .iter()
        .filter(|n| ceph.status.rgw.contains(&n.id))
        .map(|n| S3GatewayView {
            node: n.id,
            name: n.name.clone(),
            state: match () {
                () if !n.status.online => S3GatewayState::Offline,
                () if ceph.status.rgw_down.contains(&n.id) => S3GatewayState::Silent,
                () => S3GatewayState::Ok,
            },
        })
        .collect();
    let mut addresses = Vec::new();
    for address in &s3.addresses {
        let ip = parse_address(address).map(|(ip, _)| ip.to_string());
        let holder = match ip {
            Ok(ip) => state.cluster.get_by_name::<VipHolderSpec>(&ip)?,
            Err(_) => None,
        };
        // 답하지 않는 게이트웨이는 주소를 뗐다. 넘겨받을 노드가 없으면 주인은 그대로 적혀 있다.
        let serving = holder.and_then(|h| {
            let mut ok = gateways.iter().filter(|g| g.state == S3GatewayState::Ok);
            ok.find(|g| g.node == h.spec.node)
        });
        addresses.push(S3AddressView {
            address: address.clone(),
            node: serving.map(|g| g.name.clone()),
        });
    }
    Ok(Json(CephS3View {
        certificate: certificate_view(&state.cluster, &s3)?,
        settings: s3,
        gateways,
        addresses,
    }))
}

fn certificate_view(cluster: &Cluster, s3: &CephS3) -> Result<S3CertificateView, ApiError> {
    Ok(match s3.certificate {
        None => S3CertificateView {
            names: s3.cert_names(),
            ..Default::default()
        },
        Some(LbCertRef::Uploaded(id)) => {
            let cert = cluster.get::<TlsCertificateSpec>(id)?;
            let leaf = cert
                .as_ref()
                .and_then(|c| ari::leaf(&c.spec.chain_pem).ok());
            S3CertificateView {
                name: cert.map(|c| c.name),
                not_after: leaf.as_ref().map(|l| l.not_after),
                names: leaf.map(|l| l.names).unwrap_or_default(),
            }
        }
        Some(LbCertRef::Acme(id)) => {
            let cert = cluster.get::<CertificateSpec>(id)?;
            let issued = cert.as_ref().and_then(|c| c.status.shared.clone());
            S3CertificateView {
                name: cert.map(|c| c.name),
                not_after: issued.as_ref().map(|i| i.not_after),
                names: issued.map(|i| i.names).unwrap_or_default(),
            }
        }
    })
}

/// S3의 설정을 바꾼다: `ceph-s3-set` Task(202, mon 노드에서 돈다). 게이트웨이를 한 노드씩 맞춘다. 켜지 않았으면 404, 꺼진 게이트웨이
/// 노드가 있으면 409 `node_offline`.
#[utoipa::path(patch, path = "/ceph/s3", tag = "ceph",
    request_body = CephS3Patch,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn set_s3(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephS3Patch>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_S3)?;
    let ceph = require_ceph(&state.cluster)?;
    let old = enabled(&ceph)?.clone();
    let mut s3 = old.clone();
    let mut detail = "ceph s3 set".to_string();
    if let Some(host) = req.host {
        detail.push_str(&format!(" host {host}"));
        s3.host = host;
    }
    if let Some(addresses) = req.addresses {
        detail.push_str(match addresses.is_empty() {
            true => " no addresses",
            false => "",
        });
        detail.push_str(&described(&addresses));
        s3.addresses = addresses;
    }
    if let Some(port) = req.port {
        detail.push_str(&format!(" port {port}"));
        s3.port = port;
    }
    if let Some(certificate) = req.certificate {
        s3.certificate = certificate;
        let name = certificate_view(&state.cluster, &s3)?.name;
        let name = name.unwrap_or_else(|| "cluster-ca".into());
        detail.push_str(&format!(" certificate {name}"));
    }
    if detail == "ceph s3 set" {
        return Err(ApiError::bad_request(
            "give host, addresses, port or certificate",
        ));
    }
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    check_settings(&state.cluster, &s3, Some(&old), &nodes)?;
    let rgw = |n: &&Node| ceph.status.rgw.contains(&n.id);
    check_places(&s3, nodes.iter().filter(rgw))?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        // 두 사람이 함께 고치면 뒤의 것이 앞의 것을 되돌리지 않게 한다.
        if ceph.spec.s3.as_ref() != Some(&old) {
            return Err(ApiError::conflict(
                "conflict",
                "the S3 settings changed meanwhile; try again",
            ));
        }
        for node in &ceph.status.rgw {
            check_online(&state, *node)?;
        }
        check_busy(&state.cluster, ceph, None)
    };
    check(&ceph)?;
    let node = pool_node(&state, &ceph)?;
    audit.detail(detail);
    let op = TaskOp::CephS3Set { s3: s3.clone() };
    let task = create_exclusive(&state, op, node, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 버킷이 있으면 409 `ceph_s3_buckets`, 물을 수 없으면 503 `ceph_unreachable`
async fn refuse_buckets(state: &AppState, ceph: &CephCluster) -> Result<(), ApiError> {
    // 만들지 못한 버킷은 Ceph에 없고 Raft에만 있다. S3를 끄면 지울 길이 없어진다.
    let (_, buckets) = state.cluster.list::<BucketSpec>()?;
    if !buckets.is_empty() {
        return Err(ApiError::conflict(
            "ceph_s3_buckets",
            format!(
                "there are still {} S3 buckets; delete them first",
                buckets.len()
            ),
        ));
    }
    let (host, peers) = (state.ceph.as_deref(), state.peers.as_deref());
    let op = CephAdminOp::S3Empty;
    let reply = run_admin(&state.cluster, state.node, host, peers, ceph, &op).await;
    let reply = reply.map_err(|e| {
        tracing::warn!(error = %e, "cannot list the S3 buckets");
        unreachable("cannot ask Ceph for the S3 buckets; see the logs of this node")
    })?;
    match reply.ok {
        true => Ok(()),
        false => Err(ApiError::conflict("ceph_s3_buckets", reply.detail)),
    }
}

/// S3를 끈다: `ceph-s3-disable` Task(202, mon 노드에서 돈다). 게이트웨이를 모두 빼고 객체 풀을 지운다. 켜지 않았으면 404, 버킷이 있으면
/// 409 `ceph_s3_buckets`, 꺼진 게이트웨이 노드가 있으면 409 `node_offline`.
#[utoipa::path(delete, path = "/ceph/s3", tag = "ceph",
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn disable_s3(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_S3)?;
    let ceph = require_ceph(&state.cluster)?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        enabled(ceph)?;
        for node in &ceph.status.rgw {
            check_online(&state, *node)?;
        }
        check_busy(&state.cluster, ceph, None)?;
        check_keys_free(&state.cluster, ceph)
    };
    check(&ceph)?;
    refuse_buckets(&state, &ceph).await?;
    let node = pool_node(&state, &ceph)?;
    audit.detail(format!("ceph s3 disable {}", enabled(&ceph)?.host));
    let task = create_exclusive(&state, TaskOp::CephS3Disable, node, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 노드 `node`에 S3 게이트웨이를 더하는 `ceph-rgw-add` Task(202). S3를 켜지 않았으면 404, 이미 있고 답하면 409 `ceph_exists`(답하지
/// 않으면 다시 맞춘다), S3 주소의 서브넷에 이 노드의 주소가 없으면 400 `invalid_s3`.
#[utoipa::path(post, path = "/ceph/rgw", tag = "ceph",
    request_body = CephNodeRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn add_rgw(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephNodeRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_S3)?;
    require_ceph(&state.cluster)?;
    let node = daemon_node(&state, &req.node)?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        let s3 = enabled(ceph)?;
        // 만들다 만 게이트웨이는 답하지 않는다. 다시 하면 이어서 한다.
        let made = |n: &Uuid| ceph.status.rgw.contains(n) && !ceph.status.rgw_down.contains(n);
        if made(&node.id) {
            return Err(ApiError::conflict(
                "ceph_exists",
                format!("node {:?} already runs an S3 gateway", node.name),
            ));
        }
        if !s3.addresses.is_empty() && holds(&node, s3).is_empty() {
            return Err(invalid(format!(
                "node {:?} has no address in the subnet of any S3 address, so it cannot serve them",
                node.name
            )));
        }
        check_busy(&state.cluster, ceph, None)
    };
    audit.detail(format!("ceph rgw add {}", node.name));
    let task = create_exclusive(&state, TaskOp::CephRgwAdd, node.id, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 노드 `node`의 S3 게이트웨이를 빼는 `ceph-rgw-remove` Task(202). 버킷이 있으면 마지막 게이트웨이는 빼지 못하고(409
/// `ceph_s3_buckets`), 하나만 남거나 S3 주소를 쥘 노드가 없어지면 `force`가 있어야 한다(409 `ceph_limit`). 노드에 게이트웨이가 없으면 404.
#[utoipa::path(delete, path = "/ceph/rgw/{node}", tag = "ceph",
    params(("node" = String, Path, description = "node id or name"), CephRemoveQuery),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn remove_rgw(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(q): Query<CephRemoveQuery>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_S3)?;
    let ceph = require_ceph(&state.cluster)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    check_online(&state, node.id)?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        if !ceph.status.rgw.contains(&node.id) {
            return Err(ApiError::not_found(format!(
                "node {:?} runs no S3 gateway",
                node.name
            )));
        }
        check_busy(&state.cluster, ceph, None)?;
        if q.force {
            return Ok(());
        }
        let stays = |n: &&Node| n.id != node.id && ceph.status.rgw.contains(&n.id);
        let rest: Vec<&Node> = nodes.iter().filter(stays).collect();
        let why = match (&rest[..], &ceph.spec.s3) {
            (_, None) => return Ok(()),
            ([], _) => "this is the last S3 gateway, so S3 stops".to_string(),
            ([one], _) => format!(
                "it leaves one S3 gateway, so S3 stops when node {:?} stops",
                one.name
            ),
            (_, Some(s3)) => match check_places(s3, rest.into_iter()) {
                Ok(()) => return Ok(()),
                Err(e) => e.message,
            },
        };
        Err(ApiError::conflict(
            "ceph_limit",
            format!("{why}; add another gateway first, or pass force"),
        ))
    };
    if ceph.status.rgw == [node.id] {
        refuse_buckets(&state, &ceph).await?;
    }
    audit.detail(format!(
        "ceph rgw remove {}{}",
        node.name,
        if q.force { " (force)" } else { "" }
    ));
    let task = create_exclusive(&state, TaskOp::CephRgwRemove, node.id, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_under_the_host_are_covered_by_its_certificate() {
        for name in [
            "s3.example.com",
            "S3.Example.com",
            "a.s3.example.com",
            "*.s3.example.com",
        ] {
            assert!(under(name, "s3.example.com"), "{name}");
        }
        for name in [
            "example.com",
            "*.example.com",
            "xs3.example.com",
            "10.0.0.1",
            "",
        ] {
            assert!(!under(name, "s3.example.com"), "{name}");
        }
    }
}
