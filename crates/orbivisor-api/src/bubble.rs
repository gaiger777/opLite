//! 거품 네트워크(밖과 끊긴 SDN 네트워크 — 라우터·업링크 없음): DR 시험 장애 조치(계획 76)와 복구 시험(계획 108)이 함께
//! 쓴다(계획 108 설계 §5). 거품은 만든 쪽의 라벨(`key=value`)을 달고, 지우기는 그 라벨이 맞는 것만 한다.

use std::collections::BTreeSet;
use std::sync::Arc;

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::network::{NetworkSpec, SdnNet, Subnet};
use orbivisor_types::resource::Resource;
use orbivisor_types::router::RouterSpec;
use orbivisor_types::vm::VmSpec;

use crate::error::ApiError;
use crate::state::AppState;

/// 거품의 서브넷으로 본뜬 `net`의 서브넷(유동 IP 풀·IPv6 알리기 빼고)
pub(crate) fn subnets_like(net: &NetworkSpec) -> Vec<Subnet> {
    net.subnets
        .iter()
        .cloned()
        .map(|mut s| {
            s.floating_pools.clear();
            s.ipv6_mode = None;
            s
        })
        .collect()
}

/// 거품 SDN 네트워크 `name`을 만든다(라우터·업링크 없음, 라벨 `label`). 이미 그 라벨의 네트워크면 그대로 두고, 같은 이름의
/// 다른 네트워크가 있으면 오류. SDN이 세워지지 않았으면 오류.
pub(crate) async fn ensure(
    state: &Arc<AppState>,
    name: &str,
    (key, value): (&str, &str),
    subnets: Vec<Subnet>,
    mtu: Option<u16>,
) -> Result<(), String> {
    let cluster = &state.cluster;
    let mine = |n: &Resource<NetworkSpec, _>| n.labels.get(key).map(String::as_str) == Some(value);
    let taken = || format!("a network named {name} exists and is not labelled {key}={value}");
    if let Some(n) = cluster
        .get_by_name::<NetworkSpec>(name)
        .map_err(|e| e.to_string())?
    {
        return if mine(&n) { Ok(()) } else { Err(taken()) };
    }
    crate::sdn::require_ready(cluster).map_err(|e| e.message)?;
    let spec = NetworkSpec {
        bridge: None,
        vlan: None,
        vxlan: None,
        sdn: Some(SdnNet::default()),
        mtu,
        subnets,
        folder: None,
    };
    spec.validate().map_err(|e| e.to_string())?;
    let mut net = Resource::new(name, spec);
    net.labels.insert(key.to_string(), value.to_string());
    match cluster.create(&net).await {
        Ok(_) => Ok(()),
        // 그새 누가 만들었다: 같은 라벨인지 다시 본다.
        Err(ClusterError::Rejected(Rejection::NameTaken { .. })) => match cluster
            .get_by_name::<NetworkSpec>(name)
            .map_err(|e| e.to_string())?
        {
            Some(n) if mine(&n) => Ok(()),
            _ => Err(taken()),
        },
        Err(e) => Err(e.to_string()),
    }
}

/// 거품 네트워크 `name`을 지운다(라벨 `label`이 맞는 것만, 쓰는 VM이 없어야). 이미 없으면 `Ok`.
pub(crate) async fn remove(
    state: &Arc<AppState>,
    name: &str,
    (key, value): (&str, &str),
) -> Result<(), String> {
    let cluster = &state.cluster;
    let Some(net) = cluster
        .get_by_name::<NetworkSpec>(name)
        .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    if net.labels.get(key).map(String::as_str) != Some(value) {
        return Err(format!(
            "network {name} is not labelled {key}={value}; not deleting it"
        ));
    }
    let (_, vms) = cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
    if let Some(vm) = vms
        .iter()
        .find(|vm| vm.spec.nics.iter().any(|n| n.network == name))
    {
        return Err(format!("network {name} is used by VM {}", vm.name));
    }
    match cluster.delete::<NetworkSpec>(net.id, None).await {
        Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
        Err(e) => return Err(e.to_string()),
    }
    crate::permissions::drop_orphans(cluster).await;
    Ok(())
}

/// `names` 가운데 밖과 닿을 수 있는 네트워크(이름 차례): 브리지(물리망) 네트워크, 공급자(업링크) SDN 네트워크, 라우터에
/// 붙은 네트워크. 없는 이름은 뺀다.
pub(crate) fn routed<'a>(
    state: &AppState,
    names: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<String>, ApiError> {
    let c = &state.cluster;
    let routers = c.list::<RouterSpec>()?.1;
    let mut out = BTreeSet::new();
    for to in names {
        let Some(net) = c.get_by_name::<NetworkSpec>(to)? else {
            continue;
        };
        let routed = routers.iter().any(|r| {
            r.spec.interfaces.iter().any(|i| i.network == to)
                || r.spec.external.as_ref().is_some_and(|x| x.network == to)
        });
        if net.spec.bridge.is_some() || net.spec.is_provider() || routed {
            out.insert(to.to_string());
        }
    }
    Ok(out.into_iter().collect())
}
