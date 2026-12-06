//! 토큰 레이블 울타리(계획 88 §7.5): 범위 토큰의 `scope.fence`(레이블 1~4개)가 있으면 그 토큰은
//! (a) VM·볼륨·볼륨 스냅샷·부하 분산기를 만들 때 그 레이블을 붙이고(요청이 다른 값을 주면 403 `fence_violation`),
//! (b) 그 종류의 바꾸기·지우기·붙이기·켜기/끄기는 그 레이블이 모두 있는 객체에만 하며,
//! (c) 볼륨 붙이기는 VM과 볼륨 둘 다 울타리 안이어야 하고,
//! (d) 울타리 레이블을 지우거나 바꾸지 못한다.
//! 읽기는 범위를 따른다. 경로표 미들웨어([`check_route`])가 울타리 토큰의 쓰기를 쿠버네티스 구성 요소가 쓰는 경로로만 열고
//! 경로 객체의 레이블을 보며, 만들기·붙이기·레이블 바꾸기는 핸들러가 이 모듈로 본다.

use std::collections::BTreeMap;

use axum::http::{Method, StatusCode};
use orbivisor_types::auth::ApiTokenSpec;
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::storage::{VolumeSnapshotSpec, VolumeSpec};
use orbivisor_types::vm::VmSpec;

use crate::auth::Principal;
use crate::authz_routes::Obj;
use crate::error::ApiError;
use crate::resources::lookup;
use crate::state::AppState;

pub(crate) type Fence = BTreeMap<String, String>;

/// 울타리 토큰이 쓸 수 있는 쓰기 경로(메서드, 경로 템플릿). 나머지 쓰기는 403 — 울타리를 모르는 경로(선언형 적용, 가져오기,
/// 백업 되살리기 등)가 울타리 밖 객체를 만들거나 바꾸지 않게 한다.
const FENCED_WRITES: &[(&str, &str)] = &[
    ("POST", "/vms"),
    ("POST", "/vm-checks"),
    ("PUT", "/vms/{key}"),
    ("DELETE", "/vms/{key}"),
    ("POST", "/vms/{key}/actions/{action}"),
    ("POST", "/vms/{key}/disks"),
    ("DELETE", "/vms/{key}/disks/{volume}"),
    ("POST", "/vms/{key}/clone"),
    ("POST", "/volumes"),
    ("DELETE", "/volumes/{key}"),
    ("POST", "/volumes/{key}/resize"),
    ("POST", "/volume-snapshots"),
    ("DELETE", "/volume-snapshots/{key}"),
    ("POST", "/load-balancers"),
    ("PATCH", "/load-balancers/{key}"),
    ("DELETE", "/load-balancers/{key}"),
    // 계획 89: 흐름 관측 — 범위는 울타리 안 VM만(핸들러가 본다)
    ("POST", "/flow-watches"),
    ("PATCH", "/flow-watches/{key}"),
    ("DELETE", "/flow-watches/{key}"),
    // 계획 89-6: 흐름 제안 — 범위는 관측과 같은 규칙(핸들러가 본다)
    ("POST", "/flow-suggestions"),
    ("PATCH", "/flow-suggestions/{key}"),
    ("DELETE", "/flow-suggestions/{key}"),
    // 계획 89-7: 제안 돌려 보기(읽기 — 바꾸지 않음). 적용·집행은 루트 그룹을 쓰므로 울타리 토큰은 못 한다.
    ("POST", "/flow-suggestions/{key}/simulate"),
];

/// 경로 객체가 울타리 안이어야 하는 쓰기가 아닌 것: 복제의 경로 객체는 원본(템플릿)이다 — 새 VM에 울타리를 붙인다.
const SOURCE_ROUTES: &[&str] = &["/vms/{key}/clone"];

pub(crate) fn violation(message: String) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "fence_violation", message)
}

fn describe(fence: &Fence) -> String {
    let pairs: Vec<String> = fence.iter().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.join(",")
}

/// 주체의 토큰 울타리(토큰이 아니거나 울타리가 없으면 없음)
pub(crate) fn of(state: &AppState, principal: &Principal) -> Result<Option<Fence>, ApiError> {
    let Some(id) = principal.token else {
        return Ok(None);
    };
    Ok(state
        .cluster
        .get::<ApiTokenSpec>(id)?
        .and_then(|t| t.spec.scope)
        .and_then(|s| s.fence))
}

/// 새 객체의 레이블에 울타리 레이블을 붙인다. 같은 키가 다른 값이면 403.
pub(crate) fn label_new(
    fence: Option<&Fence>,
    labels: &mut BTreeMap<String, String>,
) -> Result<(), ApiError> {
    for (k, v) in fence.into_iter().flatten() {
        match labels.get(k) {
            Some(given) if given != v => {
                return Err(violation(format!(
                    "this token can only create objects labelled {k}={v}, not {k}={given}"
                )));
            }
            Some(_) => {}
            None => {
                labels.insert(k.clone(), v.clone());
            }
        }
    }
    Ok(())
}

/// `what`(예: `volume "pv-1"`)이 울타리 안인지(레이블 `labels`가 울타리 레이블을 모두 같은 값으로 가짐)
pub(crate) fn require_inside(
    fence: Option<&Fence>,
    what: &str,
    labels: &BTreeMap<String, String>,
) -> Result<(), ApiError> {
    match fence {
        Some(f) if !f.iter().all(|(k, v)| labels.get(k) == Some(v)) => Err(violation(format!(
            "{what} is outside this token's fence ({})",
            describe(f)
        ))),
        _ => Ok(()),
    }
}

/// 바꾼 레이블 `labels`가 울타리 레이블을 그대로 가졌는지(지우거나 바꾸면 403)
pub(crate) fn require_kept(
    fence: Option<&Fence>,
    labels: &BTreeMap<String, String>,
) -> Result<(), ApiError> {
    match fence {
        Some(f) if !f.iter().all(|(k, v)| labels.get(k) == Some(v)) => Err(violation(format!(
            "this token cannot remove or change its fence labels ({})",
            describe(f)
        ))),
        _ => Ok(()),
    }
}

/// 볼륨 이름들이 울타리 안인지(없는 볼륨은 넘긴다 — 붙이기 검사가 404를 낸다)
pub(crate) fn require_volumes<'a>(
    state: &AppState,
    fence: Option<&Fence>,
    names: impl IntoIterator<Item = &'a str>,
) -> Result<(), ApiError> {
    if fence.is_none() {
        return Ok(());
    }
    for name in names {
        if let Some(v) = state.cluster.get_by_name::<VolumeSpec>(name)? {
            require_inside(fence, &format!("volume {:?}", v.name), &v.labels)?;
        }
    }
    Ok(())
}

/// 경로표 미들웨어의 울타리 확인: 울타리 토큰의 읽기 아닌 요청은 [`FENCED_WRITES`]만, 경로 객체가 VM·볼륨·볼륨
/// 스냅샷·부하 분산기면 그 객체가 울타리 안이어야 한다(없는 객체는 핸들러가 404).
pub(crate) fn check_route(
    state: &AppState,
    principal: &Principal,
    method: &Method,
    template: &str,
    obj: Option<Obj>,
    key: Option<&str>,
) -> Result<(), ApiError> {
    if method == Method::GET || method == Method::HEAD || principal.token.is_none() {
        return Ok(());
    }
    let Some(fence) = of(state, principal)? else {
        return Ok(());
    };
    if !FENCED_WRITES
        .iter()
        .any(|(m, p)| *m == method.as_str() && *p == template)
    {
        return Err(violation(format!(
            "a fenced token ({}) cannot use {method} {template}",
            describe(&fence)
        )));
    }
    let (Some(obj), Some(key)) = (obj, key) else {
        return Ok(());
    };
    if SOURCE_ROUTES.contains(&template) {
        return Ok(());
    }
    let found = |r: Result<(String, BTreeMap<String, String>), ApiError>| match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.status == StatusCode::NOT_FOUND => Ok(None),
        Err(e) => Err(e),
    };
    let c = &state.cluster;
    let object = match obj {
        Obj::Vm => found(lookup::<VmSpec>(c, key).map(|o| (format!("VM {:?}", o.name), o.labels)))?,
        Obj::Volume => {
            found(lookup::<VolumeSpec>(c, key).map(|o| (format!("volume {:?}", o.name), o.labels)))?
        }
        Obj::VolumeSnapshot => found(
            lookup::<VolumeSnapshotSpec>(c, key)
                .map(|o| (format!("volume snapshot {:?}", o.name), o.labels)),
        )?,
        Obj::LoadBalancer => found(
            lookup::<LoadBalancerSpec>(c, key)
                .map(|o| (format!("load balancer {:?}", o.name), o.labels)),
        )?,
        _ => None,
    };
    match object {
        Some((what, labels)) => require_inside(Some(&fence), &what, &labels),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// 울타리 판정 표: 만들기는 붙이고(같은 값은 그대로, 다른 값은 403), 안팎 판정은 키와 값이 모두 맞아야 하며, 바꾸기는
    /// 울타리 레이블을 지우거나 바꾸지 못한다. 울타리가 없으면 모두 된다.
    #[test]
    fn fence_decisions() {
        let fence = labels(&[("k8s.orbivisor.io/cluster", "a")]);
        let f = Some(&fence);
        let mut new = labels(&[("csi.orbivisor.io/pv", "pv-1")]);
        label_new(f, &mut new).unwrap();
        assert_eq!(new["k8s.orbivisor.io/cluster"], "a");
        let mut same = labels(&[("k8s.orbivisor.io/cluster", "a")]);
        assert!(label_new(f, &mut same).is_ok());
        let mut other = labels(&[("k8s.orbivisor.io/cluster", "b")]);
        let err = label_new(f, &mut other).unwrap_err();
        assert_eq!(
            (err.status, err.code),
            (StatusCode::FORBIDDEN, "fence_violation")
        );

        assert!(require_inside(f, "volume \"x\"", &new).is_ok());
        for outside in [
            labels(&[]),
            labels(&[("k8s.orbivisor.io/cluster", "b")]),
            labels(&[("k8s.orbivisor.io/clusterx", "a")]),
        ] {
            let err = require_inside(f, "volume \"x\"", &outside).unwrap_err();
            assert_eq!(err.code, "fence_violation", "{outside:?}");
        }
        assert!(require_kept(f, &new).is_ok());
        assert!(require_kept(f, &labels(&[("csi.orbivisor.io/pv", "pv-1")])).is_err());
        assert!(require_kept(f, &labels(&[("k8s.orbivisor.io/cluster", "b")])).is_err());

        let mut free = labels(&[("x", "y")]);
        assert!(label_new(None, &mut free).is_ok());
        assert_eq!(free, labels(&[("x", "y")]));
        assert!(require_inside(None, "VM \"w\"", &labels(&[])).is_ok());
        assert!(require_kept(None, &labels(&[])).is_ok());
    }

    /// 울타리 토큰이 여는 쓰기 경로는 모두 경로표에 있는 문서화된 경로다.
    #[test]
    fn fenced_writes_are_routes() {
        for (m, p) in FENCED_WRITES.iter().copied() {
            let method = Method::from_bytes(m.as_bytes()).unwrap();
            assert!(crate::authz_routes::rule(&method, p).is_some(), "{m} {p}");
        }
    }
}
