//! 매니페스트 내보내기(계획 73 §8.4): 지금 클러스터를 같은 매니페스트로 — id 대신 이름·폴더 경로, 비밀은 `secretRef`,
//! status는 뺀다. 차례는 적용 차례이고 볼 수 있는 것만이다. 내보낸 것을 그대로 같은 클러스터에 적용하면 모든 단계가
//! `unchanged`다(서버가 채운 MAC·주소도 내보낸다 — `minimal`이면 뺀다).

use std::collections::{BTreeMap, BTreeSet};

use orbivisor_types::apply_set::ApplySetSpec;
use orbivisor_types::manifest::{
    APPLY_SET_LABEL, MANAGED_BY_LABEL, Manifest, ManifestKind, folder_path,
};
use orbivisor_types::resource::Kind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::diff::{diff, strip_empty};
use super::kinds::load_balancer::certificates;
use super::kinds::{Live, ORDER, World, adapter, readable};
use crate::auth::Principal;
use crate::error::ApiError;
use crate::state::AppState;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ManifestQuery {
    /// 쉼표로 구분한 종류(`vm,volume` 또는 `Vm,Volume`). 없으면 다루는 종류 모두
    pub kinds: Option<String>,
    /// 이 폴더 경로와 그 아래만(`/prod/web` — 트리마다)
    pub folder: Option<String>,
    /// 이 적용 묶음이 기억하는 것만
    pub apply_set: Option<String>,
    /// 기본값과 같은 칸(빈 목록·`false`·`null`)과 서버가 만든 MAC·주소를 뺀다(사람이 읽을 파일).
    #[serde(default)]
    pub minimal: bool,
}

/// 내보낸 매니페스트와 그때의 revision
#[derive(Debug, Serialize, ToSchema)]
pub struct ManifestList {
    pub revision: u64,
    pub documents: Vec<Manifest>,
    /// `documents`와 같은 차례의 리소스 id(계획 77-7 — 화면이 이름이 바뀐 리소스를 묶음의 id로 짝짓는다). 파일에는 쓰지
    /// 않는다. 옛 노드는 없다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<Uuid>,
    /// 적용 묶음이나 Terraform이 관리하는 리소스의 id → 그 표시 레이블. 문서에는 넣지 않는다(파일에 남으면 다른 묶음에서
    /// 어긋남으로 보인다). 옛 노드는 없다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub owners: BTreeMap<Uuid, BTreeMap<String, String>>,
}

/// 종류 이름(`vm`·`floating-ip` 또는 `Vm`·`FloatingIp`)
pub(crate) fn parse_kind(s: &str) -> Result<ManifestKind, ApiError> {
    let s = s.trim();
    let kind = ManifestKind::ALL
        .into_iter()
        .find(|k| k.as_str() == s)
        .or_else(|| Kind::parse(s).and_then(ManifestKind::from_kind));
    match kind {
        Some(k) if ORDER.contains(&k) => Ok(k),
        Some(k) => Err(ApiError::bad_request(format!(
            "{} documents are not supported yet",
            k.as_str()
        ))
        .with_code("manifest_unsupported")),
        None => Err(ApiError::bad_request(format!(
            "unknown manifest kind {s:?}"
        ))),
    }
}

/// 내보내는 매니페스트 하나
fn document(
    state: &AppState,
    principal: &Principal,
    world: &World,
    live: &Live,
    minimal: bool,
) -> Manifest {
    let mut m = world.manifest_of(live);
    if live.kind == ManifestKind::LoadBalancer {
        // 부른 사용자가 볼 수 없는 인증서는 이름 대신 id로 둔다(부하 분산기의 보기와 같다).
        let hidden = |kind, name: &str| {
            let cert = world.objects.get(&(kind, name.to_string()))?;
            (!readable(state, principal, cert)).then(|| cert.id.to_string())
        };
        for (kind, v) in certificates(&mut m.spec) {
            if let Some(id) = v.as_str().and_then(|name| hidden(kind, name)) {
                *v = Value::String(id);
            }
        }
    }
    if minimal {
        if live.kind == ManifestKind::Vm
            && let Some(nics) = m.spec.get_mut("nics").and_then(Value::as_array_mut)
        {
            for nic in nics.iter_mut().filter_map(Value::as_object_mut) {
                nic.remove("mac");
                nic.remove("ips");
            }
        }
        if live.kind == ManifestKind::FloatingIp
            && let Some(obj) = m.spec.as_object_mut()
        {
            obj.remove("address");
        }
        // 빼도 같은 저장 spec이 되는 칸만 뺀다.
        let stored = |spec: &Value| {
            let a = adapter(live.kind)?;
            let store = a
                .to_store(spec, &live.name, live.folder(), m.state, world)
                .ok()?;
            a.normalize(&store).ok()
        };
        let full = stored(&m.spec);
        let same = |spec: &Value| match (&full, stored(spec)) {
            (Some(full), Some(now)) => diff(full, &now).is_empty(),
            _ => false,
        };
        let mut spec = m.spec.clone();
        strip_empty(&mut spec, same);
        m.spec = spec;
    }
    m
}

/// `GET /manifests`
pub(crate) fn list(
    state: &AppState,
    principal: &Principal,
    q: &ManifestQuery,
) -> Result<ManifestList, ApiError> {
    let kinds: Vec<ManifestKind> = match &q.kinds {
        Some(list) => list
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(parse_kind)
            .collect::<Result<_, _>>()?,
        None => ORDER.to_vec(),
    };
    if let Some(path) = &q.folder {
        folder_path(path).map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    let members: Option<BTreeSet<(Kind, Uuid)>> = match &q.apply_set {
        Some(name) => {
            let set = state
                .cluster
                .get_by_name::<ApplySetSpec>(name)?
                .ok_or_else(|| ApiError::not_found(format!("apply set {name:?} not found")))?;
            Some(set.status.objects.iter().map(|o| (o.kind, o.id)).collect())
        }
        None => None,
    };
    let world = World::load(&state.cluster)?;
    let mut documents = Vec::new();
    let mut ids = Vec::new();
    let mut owners = BTreeMap::new();
    for kind in ORDER.into_iter().filter(|k| kinds.contains(k)) {
        for ((k, _), live) in world.objects.iter().filter(|((k, _), _)| *k == kind) {
            if members
                .as_ref()
                .is_some_and(|m| !m.contains(&(k.kind(), live.id)))
            {
                continue;
            }
            if !readable(state, principal, live) {
                continue;
            }
            let m = document(state, principal, &world, live, q.minimal);
            if let Some(path) = q.folder.as_deref().filter(|p| *p != "/") {
                // 폴더 문서는 자기 경로, 그 밖은 든 폴더
                let at = if kind == ManifestKind::Folder {
                    m.metadata.folder.as_deref().map_or_else(
                        || format!("/{}", m.metadata.name),
                        |p| super::kinds::join_path(p, &m.metadata.name),
                    )
                } else {
                    m.metadata.folder.clone().unwrap_or_else(|| "/".into())
                };
                if at != path && !at.starts_with(&format!("{path}/")) {
                    continue;
                }
            }
            documents.push(m);
            ids.push(live.id);
            let owner: BTreeMap<String, String> = [APPLY_SET_LABEL, MANAGED_BY_LABEL]
                .iter()
                .filter_map(|k| Some((k.to_string(), live.labels.get(*k)?.clone())))
                .collect();
            if !owner.is_empty() {
                owners.insert(live.id, owner);
            }
        }
    }
    Ok(ManifestList {
        revision: world.revision,
        documents,
        ids,
        owners,
    })
}

/// 종류 `kind`의 `key`(id 또는 이름 — 폴더는 id 또는 `트리:경로`)인 볼 수 있는 객체
pub(crate) fn find(
    state: &AppState,
    principal: &Principal,
    world: &World,
    kind: ManifestKind,
    key: &str,
) -> Result<Live, ApiError> {
    let get = |key: &str| {
        match key.parse::<Uuid>() {
            Ok(id) => world.by_id(kind, id),
            Err(_) => world.objects.get(&(kind, key.to_string())),
        }
        .filter(|l| readable(state, principal, l))
        .cloned()
    };
    get(key)
        .or_else(|| legacy_key(state, kind, key).and_then(|(k, _)| get(&k)))
        .ok_or_else(|| ApiError::not_found(format!("{} {key:?} not found", kind.as_str())))
}

/// 종류 폴더 경로(`vm:/teamA`)를 공간 경로(`workspace:/teamA`)로. 종류 폴더 경로가 아니면 None
fn as_workspace_path(s: &str) -> Option<String> {
    let (tree, path) = s.split_once(':')?;
    matches!(tree, "vm" | "network" | "storage" | "host").then(|| format!("workspace:{path}"))
}

/// 종류 폴더가 없어진 뒤(계획 102, 모든 노드가 `spaces-only`) 옛 열쇠 — 폴더 `vm:/teamA`, 폴더 grant `user:a operator
/// vm:/teamA` — 를 같은 경로의 공간 열쇠로. (새 열쇠, 옛 경로)이고 해당이 없으면 None
fn legacy_key(state: &AppState, kind: ManifestKind, key: &str) -> Option<(String, String)> {
    if !crate::folders::spaces_only(state).unwrap_or(false) {
        return None;
    }
    match kind {
        ManifestKind::Folder => as_workspace_path(key).map(|k| (k, key.to_string())),
        ManifestKind::Grant => {
            let mut parts: Vec<&str> = key.split(' ').collect();
            let target = parts.get(2)?.to_string();
            let new = as_workspace_path(&target)?;
            parts[2] = &new;
            Some((parts.join(" "), target))
        }
        _ => None,
    }
}

/// `GET /manifests/{kind}/{key}`. 옛 열쇠로 공간을 찾았으면 문서도 물은 꼴로 돌려준다(폴더 `kind`, grant `target`·이름 —
/// Terraform 상태가 바뀐 것으로 보지 않게, 계획 102).
pub(crate) fn one(
    state: &AppState,
    principal: &Principal,
    kind: &str,
    key: &str,
) -> Result<Manifest, ApiError> {
    let kind = parse_kind(kind)?;
    let world = World::load(&state.cluster)?;
    let live = find(state, principal, &world, kind, key)?;
    let mut doc = document(state, principal, &world, &live, false);
    if !world.objects.contains_key(&(kind, key.to_string()))
        && let Some((_, old)) = legacy_key(state, kind, key)
    {
        match kind {
            ManifestKind::Folder => {
                let tree = old.split_once(':').map_or("", |(t, _)| t);
                doc.spec["kind"] = Value::String(tree.into());
            }
            ManifestKind::Grant => {
                doc.spec["target"] = Value::String(old);
                doc.metadata.name = super::kinds::grant::export_name(key);
            }
            _ => {}
        }
    }
    Ok(doc)
}
