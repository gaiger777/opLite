//! 리스너의 TLS(계획 178-3 설계 §8): 인증서를 붙일 권한, HTTP-01로 받는 인증서의 조건, 쓰는 인증서 지키기, 보기.

use std::collections::HashSet;

use orbivisor_types::acme::{Certificate, CertificateInstall, CertificateSpec, ChallengeKind};
use orbivisor_types::alert::sdn::LbCertExpiry;
use orbivisor_types::ceph::{CEPH_NAME, CephSpec};
use orbivisor_types::lb_proxy::LbCertRef;
use orbivisor_types::node::LB_TLS;
use orbivisor_types::tls_certificate::TlsCertificateSpec;

use super::*;
use crate::auth::Action;

fn refs(spec: &LoadBalancerSpec) -> impl Iterator<Item = (&LbListener, LbCertRef)> {
    let certs = |l: &LbListener| l.tls.clone().map(|t| t.certificates).unwrap_or_default();
    (spec.listeners.iter()).flat_map(move |l| certs(l).into_iter().map(move |c| (l, c)))
}

/// 인증서를 붙일 수 있는지. 새로 붙이는 것만 권한을 본다(올린 것은 그 인증서의 `network.config`, ACME는 루트 `cluster.admin`):
/// 이미 붙은 것은 부하 분산기를 고치는 사람이 그대로 둘 수 있다. 울타리 토큰은 울타리 안의 올린 인증서만 새로 붙인다.
pub(super) fn check(
    state: &AppState,
    principal: &Principal,
    spec: &LoadBalancerSpec,
    old: Option<&LoadBalancerSpec>,
) -> Result<(), ApiError> {
    let redirects = |l: &LbListener| l.http.as_ref().is_some_and(|h| h.redirect_https);
    if !(spec.listeners.iter()).any(|l| l.tls.is_some() || redirects(l)) {
        return Ok(());
    }
    require_feature(&state.cluster, LB_TLS)?;
    let had: HashSet<LbCertRef> = old.iter().flat_map(|o| refs(o)).map(|(_, c)| c).collect();
    let new: HashSet<LbCertRef> = refs(spec).map(|(_, c)| c).collect();
    let fence = crate::fence::of(state, principal)?;
    for cert in new.difference(&had) {
        match cert {
            LbCertRef::Uploaded(id) => {
                let found = state.cluster.get::<TlsCertificateSpec>(*id)?;
                let Some(c) = found.filter(|c| !state.authz.hides(principal, c)) else {
                    return Err(invalid(format!("tls-certificate {id} not found")));
                };
                state
                    .authz
                    .require(principal, Privilege::NetworkConfig, &c)?;
                let what = format!("tls-certificate {:?}", c.name);
                crate::fence::require_inside(fence.as_ref(), &what, &c.labels)?;
            }
            LbCertRef::Acme(id) => {
                state
                    .authz
                    .require_root(principal, Privilege::ClusterAdmin)?;
                let Some(c) = state.cluster.get::<CertificateSpec>(*id)? else {
                    return Err(invalid(format!("certificate {id} not found")));
                };
                if c.spec.install != CertificateInstall::LoadBalancer {
                    return Err(invalid(format!(
                        "certificate {:?} is not for load balancers; set its install to load_balancer",
                        c.name
                    )));
                }
            }
        }
    }
    match http01_problem(spec, &state.cluster.list::<CertificateSpec>()?.1) {
        Some(why) => Err(invalid(why)),
        None => Ok(()),
    }
}

/// HTTP-01로 받는 인증서가 붙어 있을 때 도전에 답할 수 없는 까닭. 부하 분산기의 이름은 VIP를 가리키므로 프록시의 포트 80이 답하고,
/// 답은 계정 키의 지문이라 계정은 하나다.
fn http01_problem(spec: &LoadBalancerSpec, certs: &[Certificate]) -> Option<String> {
    let used: HashSet<LbCertRef> = refs(spec).map(|(_, c)| c).collect();
    let accounts: BTreeSet<&str> = certs
        .iter()
        .filter(|c| used.contains(&LbCertRef::Acme(c.id)))
        .filter(|c| c.spec.challenge == ChallengeKind::Http01)
        .map(|c| c.spec.account.as_str())
        .collect();
    let answers = |l: &LbListener| l.port == 80 && l.http.is_some() && l.tls.is_none();
    if accounts.len() > 1 {
        Some("the HTTP-01 certificates of one load balancer must use the same ACME account".into())
    } else if !accounts.is_empty() && !spec.listeners.iter().any(answers) {
        Some(
            "a certificate with the HTTP-01 challenge needs an HTTP listener without tls on port 80; add one or use DNS-01"
                .into(),
        )
    } else {
        None
    }
}

/// 이 인증서를 쓰는 부하 분산기들
fn users(cluster: &Cluster, cert: LbCertRef) -> Result<Vec<LoadBalancer>, ApiError> {
    let mut lbs = cluster.list::<LoadBalancerSpec>()?.1;
    lbs.retain(|l| refs(&l.spec).any(|(_, c)| c == cert));
    Ok(lbs)
}

fn in_use(who: &str) -> ApiError {
    ApiError::conflict(
        "certificate_in_use",
        format!("the certificate is used by {who}; remove it there first"),
    )
}

/// S3 게이트웨이(계획 195)가 쓰는 인증서인지
fn s3_uses(cluster: &Cluster, cert: LbCertRef) -> Result<bool, ApiError> {
    let ceph = cluster.get_by_name::<CephSpec>(CEPH_NAME)?;
    Ok(ceph.is_some_and(|c| c.spec.s3.is_some_and(|s3| s3.certificate == Some(cert))))
}

/// 부하 분산기나 S3 게이트웨이가 쓰는 인증서면 409 `certificate_in_use`. 볼 수 없는 부하 분산기의 이름은 말하지 않는다.
pub(crate) fn refuse_used(
    state: &AppState,
    principal: &Principal,
    cert: LbCertRef,
) -> Result<(), ApiError> {
    if s3_uses(&state.cluster, cert)? {
        return Err(in_use("the S3 gateway"));
    }
    let lbs = users(&state.cluster, cert)?;
    if lbs.is_empty() {
        return Ok(());
    }
    let seen = lbs.iter().find(|l| !state.authz.hides(principal, l));
    let who = seen.map_or("a load balancer".into(), |l| {
        format!("load balancer {:?}", l.name)
    });
    Err(in_use(&who))
}

/// 부하 분산기나 S3 게이트웨이에 붙은 ACME 인증서를 `new`로 바꿔도 되는지
pub(crate) fn check_change(
    state: &AppState,
    principal: &Principal,
    new: &Certificate,
) -> Result<(), ApiError> {
    let cert = LbCertRef::Acme(new.id);
    match new.spec.install {
        CertificateInstall::S3 if s3_uses(&state.cluster, cert)? => {
            return crate::ceph_s3::check_replaced(&state.cluster, cert, &new.spec.names);
        }
        CertificateInstall::LoadBalancer if !s3_uses(&state.cluster, cert)? => {}
        _ => return refuse_used(state, principal, cert),
    }
    let lbs = users(&state.cluster, cert)?;
    if lbs.is_empty() {
        return Ok(());
    }
    let mut certs = state.cluster.list::<CertificateSpec>()?.1;
    certs.retain(|c| c.id != new.id);
    certs.push(new.clone());
    for lb in lbs {
        if let Some(why) = http01_problem(&lb.spec, &certs) {
            return Err(invalid(format!("load balancer {:?}: {why}", lb.name)));
        }
    }
    Ok(())
}

/// 부하 분산기에 붙은 ACME 인증서들
pub(crate) fn attached(cluster: &Cluster) -> Result<HashSet<Uuid>, ClusterError> {
    let lbs = cluster.list::<LoadBalancerSpec>()?.1;
    let certs = lbs.iter().flat_map(|l| refs(&l.spec));
    Ok(certs
        .filter_map(|(_, c)| match c {
            LbCertRef::Acme(id) => Some(id),
            LbCertRef::Uploaded(_) => None,
        })
        .collect())
}

/// 부하 분산기들에 붙은 인증서가 끝나는 때(만료 경보). 아직 받지 않은 것은 없다.
pub(crate) fn expiries(
    cluster: &Cluster,
    lbs: &[LoadBalancer],
) -> Result<Vec<LbCertExpiry>, ClusterError> {
    let used: HashSet<LbCertRef> = lbs
        .iter()
        .flat_map(|l| refs(&l.spec))
        .map(|(_, c)| c)
        .collect();
    let mut out = Vec::new();
    for certificate in used {
        let found = match certificate {
            LbCertRef::Uploaded(id) => cluster
                .get::<TlsCertificateSpec>(id)?
                .and_then(|c| crate::acme::ari::leaf(&c.spec.chain_pem).ok())
                .map(|l| (l.names, l.not_after)),
            LbCertRef::Acme(id) => cluster
                .get::<CertificateSpec>(id)?
                .and_then(|c| c.status.shared)
                .map(|i| (i.names, i.not_after)),
        };
        if let Some((names, not_after)) = found {
            out.push(LbCertExpiry {
                certificate,
                domain: names.into_iter().next().unwrap_or_default(),
                not_after,
            });
        }
    }
    out.sort_by(|a, b| (a.not_after, &a.domain).cmp(&(b.not_after, &b.domain)));
    Ok(out)
}

/// 붙은 인증서의 지금 모양
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LbCertState {
    /// 쓸 수 있다.
    Ready,
    /// 아직 받지 못했다. 쓸 수 있는 인증서가 하나도 없으면 그 리스너는 닫혀 있다.
    Waiting,
    /// 인증서가 없어졌다.
    Missing,
}

/// 리스너에 붙은 인증서 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LbCertView {
    /// 리스너 `tcp/443`
    pub listener: String,
    pub certificate: LbCertRef,
    /// 인증서의 이름(부른 사용자가 읽을 수 있을 때만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub name: Option<String>,
    pub state: LbCertState,
    /// 끝나는 때(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub not_after: Option<i64>,
}

pub(super) fn views(
    state: &AppState,
    principal: &Principal,
    spec: &LoadBalancerSpec,
) -> Result<Vec<LbCertView>, ApiError> {
    let sees_acme = (state.authorize(principal, Action::Read, Kind::Certificate)).is_ok();
    let mut out = Vec::new();
    for (l, certificate) in refs(spec) {
        let mut view = LbCertView {
            listener: format!("{}/{}", l.protocol, l.port),
            certificate,
            name: None,
            state: LbCertState::Missing,
            not_after: None,
        };
        match certificate {
            LbCertRef::Uploaded(id) => {
                if let Some(c) = state.cluster.get::<TlsCertificateSpec>(id)? {
                    view.state = LbCertState::Ready;
                    let leaf = crate::acme::ari::leaf(&c.spec.chain_pem);
                    view.not_after = leaf.ok().map(|l| l.not_after);
                    view.name = (!state.authz.hides(principal, &c)).then_some(c.name);
                }
            }
            LbCertRef::Acme(id) => {
                if let Some(c) = state.cluster.get::<CertificateSpec>(id)? {
                    view.not_after = c.status.shared.as_ref().map(|i| i.not_after);
                    view.state = match view.not_after {
                        Some(_) => LbCertState::Ready,
                        None => LbCertState::Waiting,
                    };
                    view.name = sees_acme.then_some(c.name);
                }
            }
        }
        out.push(view);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cert(account: &str, challenge: serde_json::Value) -> Certificate {
        let spec = json!({ "account": account, "names": ["a.example.com"], "scope": { "kind": "shared" },
            "challenge": challenge, "install": "load_balancer" });
        Resource::new(account, serde_json::from_value(spec).unwrap())
    }

    #[test]
    fn http01_needs_port_80_and_one_account() {
        let http = json!({ "kind": "http01" });
        let certs = [
            cert("a", http.clone()),
            cert("b", http),
            cert("c", json!({ "kind": "dns01", "dns": "cf" })),
        ];
        let problem = |used: &[usize], port: u16| {
            let used: Vec<_> = (used.iter())
                .map(|i| LbCertRef::Acme(certs[*i].id))
                .collect();
            let spec = json!({ "network": "n", "proxy": {}, "listeners": [
                { "protocol": "tcp", "port": 443, "tls": { "certificates": used } },
                { "protocol": "tcp", "port": port, "http": {} }] });
            http01_problem(&serde_json::from_value(spec).unwrap(), &certs)
        };
        assert_eq!(problem(&[0, 2], 80), None);
        assert_eq!(problem(&[2], 8080), None);
        assert!(problem(&[0], 8080).unwrap().contains("port 80"));
        assert!(problem(&[0, 1], 80).unwrap().contains("same ACME account"));
    }
}
