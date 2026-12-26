//! 서로 고정하는 OVN 인증서(계획 173)를 올리고 확인하기. 인증서와 키는 노드 TLS 디렉터리에 두고, 노드 신원 키로 보증한 인증서만
//! `NodeStatus.ovn_pins`에 올린다. 파일(`/etc/orbivisor/ovn`)은 [`crate::ensure_ovn_tls`]가 맞춘다.

use std::path::Path;

use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_peer::pki::{ApiTls, NodeTls, PkiError, cert_names, ovn_pin};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::node::{Node, NodeSpec, NodeStatus};
use orbivisor_types::sdn::pin::OvnPin;
use orbivisor_types::sdn::{
    SDN_NAME, SdnSpec, ovn_peers, ovn_pin_promotes, ovn_pins_on, ovn_tls_of,
};
use orbivisor_types::upgrade::ClusterUpgradeSpec;
use uuid::Uuid;

/// 지금 인증서가 이만큼(일) 안에 끝나면 다른 노드를 기다리지 않고 바꾼다.
pub(crate) const LAST_DAYS: i64 = 7;

/// 이 노드의 고정하는 인증서: 지금 것과 갈 때의 다음 것
pub(crate) struct Own {
    pub own: ApiTls,
    pub next: Option<ApiTls>,
}

/// 켜졌는지([`ovn_pins_on`])
pub(crate) fn enabled(cluster: &Cluster, nodes: &[Node]) -> Result<bool, ClusterError> {
    let (_, upgrades) = cluster.list::<ClusterUpgradeSpec>()?;
    let upgrading = upgrades.iter().any(|u| !u.status.state.is_finished());
    Ok(ovn_pins_on(nodes, upgrading))
}

/// `{pki}`에 이 노드의 인증서를 둔다: 없으면 만들고, 곧 끝나거나 노드 인증서와 이름이 다르면 다음 것을 만든다. `shown`은 OVN
/// 파일이 지금 내미는 인증서의 짧은 지문이다(내밀고 있는 다음 것은 다시 만들지 않는다).
pub(crate) fn files(
    pki: &Path,
    node_tls: &NodeTls,
    node: Uuid,
    shown: Option<&str>,
) -> Result<Own, PkiError> {
    let new = || ovn_pin::generate(node, &cert_names(&node_tls.cert_pem)?);
    let own = match ovn_pin::load(pki)? {
        Some(own) => own,
        None => {
            let own = new()?;
            ovn_pin::save(pki, &own)?;
            tracing::info!("made this node's own OVN certificate");
            own
        }
    };
    let mut next = ovn_pin::load_next(pki)?;
    let due = match &next {
        Some(n) => {
            ovn_pin::needs_new(&n.cert_pem, &node_tls.cert_pem)?
                && shown != Some(&ovn_pin::short_fingerprint(&n.cert_pem)?)
        }
        None => ovn_pin::needs_new(&own.cert_pem, &node_tls.cert_pem)?,
    };
    if due {
        let made = new()?;
        ovn_pin::save_next(pki, &made)?;
        tracing::info!("made this node's next OVN certificate");
        next = Some(made);
    }
    Ok(Own { own, next })
}

/// 위트니스가 아닌 노드들이 올린 인증서 가운데 믿을 것(노드 id 차례)과 뺀 까닭. `ca_pem`은 이 노드의 디스크에 있는 CA다.
pub fn trusted_pins(
    nodes: &[Node],
    ca_pem: &str,
    cluster: Uuid,
) -> (Vec<(Uuid, String)>, Vec<String>) {
    let mut members: Vec<&Node> = nodes.iter().filter(|n| !n.spec.witness).collect();
    members.sort_by_key(|n| n.id);
    let (mut pins, mut problems) = (Vec::new(), Vec::new());
    for n in members {
        for pin in n.status.ovn_pins.iter().take(2) {
            match ovn_pin::check_pin(ca_pem, cluster, n.id, pin) {
                Ok(cert_pem) => pins.push((n.id, cert_pem)),
                Err(e) => problems.push(format!("node {:?}: {e}", n.name)),
            }
        }
    }
    (pins, problems)
}

/// 확인하지 못해 묶음에서 뺀 인증서와 까닭(노드 SDN 오류로 알린다)
pub fn problems(
    cluster: &Cluster,
    host: &orbivisor_driver::ovn::OvnHost,
    nodes: &[Node],
) -> Vec<String> {
    let (Ok(Some(tls)), Ok((_, infos))) = (
        NodeTls::load(&host.paths().pki),
        cluster.list::<ClusterSpec>(),
    ) else {
        return Vec::new();
    };
    let Some(info) = infos.first() else {
        return Vec::new();
    };
    let (_, problems) = trusted_pins(nodes, &tls.ca_pem, info.id);
    let text = |p| format!("an OVN certificate is not trusted: {p}");
    problems.into_iter().map(text).collect()
}

/// 이 노드 `node`의 인증서를 보증해 노드 상태에 올린다(바뀔 때만). SDN이 없거나 아직 켜지지 않았거나 위트니스면 아무것도 하지
/// 않는다. [`crate::CertKeeper`]의 되풀이가 부른다: OVN이 없는 노드도 리더가 되면 중앙에 붙어야 한다.
pub async fn publish(cluster: &Cluster, node: Uuid, pki: &Path) -> Result<(), String> {
    let Some((revision, status)) = prepare(cluster, node, pki)? else {
        return Ok(());
    };
    // 그새 다른 곳이 상태를 썼으면 다음 번에 다시 쓴다.
    match cluster
        .update_status_checked::<NodeSpec>(node, revision, &status)
        .await
    {
        Ok(_) | Err(ClusterError::Rejected(_)) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// 올릴 것이 바뀌었으면 새 노드 상태와 그 바탕이 된 리비전
fn prepare(cluster: &Cluster, node: Uuid, pki: &Path) -> Result<Option<(u64, NodeStatus)>, String> {
    let text = |e: PkiError| e.to_string();
    let (_, nodes) = cluster.list::<NodeSpec>().map_err(|e| e.to_string())?;
    let Some(me) = nodes.iter().find(|n| n.id == node && !n.spec.witness) else {
        return Ok(None);
    };
    let sdn = cluster.get_by_name::<SdnSpec>(SDN_NAME);
    if sdn.map_err(|e| e.to_string())?.is_none() {
        // SDN을 지웠으면 올린 것도 지운다(다시 보증하지 않는 것이 남으면 CA 교체가 끝나지 않는다).
        let mut status = me.status.clone();
        let had = !std::mem::take(&mut status.ovn_pins).is_empty();
        return Ok(had.then_some((me.revision, status)));
    }
    if !enabled(cluster, &nodes).map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let (_, infos) = cluster.list::<ClusterSpec>().map_err(|e| e.to_string())?;
    let Some(info) = infos.first() else {
        return Ok(None);
    };
    let _one = crate::tasks::sdn::ovn_tls_lock();
    let Some(tls) = NodeTls::load(pki).map_err(text)? else {
        return Ok(None);
    };
    let mine = ovn_tls_of(me);
    let shown = mine.iter().flatten().find_map(|t| t.cert.as_deref());
    let Own { mut own, mut next } = files(pki, &tls, node, shown).map_err(text)?;
    if let Some(n) = &next {
        let fingerprint = ovn_pin::short_fingerprint(&n.cert_pem).map_err(text)?;
        let usable = !ovn_pin::expires_within(&own.cert_pem, LAST_DAYS).map_err(text)?;
        if ovn_pin_promotes(
            mine.as_ref(),
            &fingerprint,
            usable,
            &ovn_peers(&nodes, node),
        ) {
            ovn_pin::promote(pki).map_err(text)?;
            tracing::info!("replaced this node's OVN certificate");
            own = next.take().expect("just read");
        }
    }
    let mut pins: Vec<OvnPin> = Vec::new();
    for cert in [Some(own), next].into_iter().flatten() {
        // 서명은 할 때마다 다르므로 같은 것을 보증해 두었으면 그대로 둔다.
        let kept = me.status.ovn_pins.iter().find(|p| {
            p.cert_pem.trim() == cert.cert_pem.trim()
                && p.node_cert_pem.trim() == tls.cert_pem.trim()
        });
        pins.push(match kept {
            Some(pin) => pin.clone(),
            None => {
                ovn_pin::endorse(&tls, info.id, node, &cert.cert_pem).map_err(|e| e.to_string())?
            }
        });
    }
    if me.status.ovn_pins == pins {
        return Ok(None);
    }
    let mut status = me.status.clone();
    status.ovn_pins = pins;
    Ok(Some((me.revision, status)))
}
