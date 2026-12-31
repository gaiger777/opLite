//! 종류 폴더를 공간으로(계획 102-2, 설계 §4.2). 모든 노드가 `spaces-only`를 알면 리더의 정리 작업이 tick마다 남은
//! 종류 폴더(`vm`·`network`·`storage`·`host`)를 공간으로 바꾼다. 한 번에 한 걸음씩 지금 상태에서 다음 걸음을 다시
//! 정하므로(완료 표시 없이 "종류 폴더 없음"이 끝) 리더가 도중에 바뀌어도 새 리더가 이어 간다.
//!
//! - 위에서부터: 부모가 루트나 공간인 종류 폴더만 바꾼다(종류 폴더의 부모는 같은 종류나 공간이라, 바꾼 공간 아래의
//!   종류 폴더가 다음 차례가 된다).
//! - 공간 아래의 형제 이름은 종류와 상관없이 하나라(`FolderSpec::sibling_key`) 겹침은 맨 위에서만 생긴다. 맨 위에 같은
//!   이름(대소문자 무시)의 공간이 있으면, 두 폴더에 걸린 grant의 (주체, 역할, 아래로 내려감) 묶음이 같고 할당량이 겹치지
//!   않을 때만 그 공간에 합친다(할당량 → 하위 폴더 → 리소스 → grant → 폴더 지우기). 아니면 이름 뒤에 종류를 붙여 따로
//!   공간으로 둔다(`teamA (네트워크)`). 그래서 권한은 넓어지지 않는다.
//! - 합치기의 쓰기가 거절되면(할당량 등) 그 폴더는 이 리더에서 합치지 않고 따로 둔다.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use orbivisor_cluster::types::{RawResource, Rejection};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::authz::{GrantSpec, GrantTarget};
use orbivisor_types::folder::{FolderKind, FolderQuota, FolderSpec, MAX_FOLDER_NAME};
use orbivisor_types::node::{Node, SPACES_ONLY, all_have};
use orbivisor_types::resource::Kind;
use uuid::Uuid;

use crate::audit::system_entry;
use crate::state::AppState;

/// tick 하나에 적용할 걸음 수 상한(남으면 다음 tick)
const STEPS_PER_TICK: usize = 200;

/// 바꾸기에 쓰는 폴더 하나
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FolderInfo {
    pub id: Uuid,
    pub revision: u64,
    pub labels: BTreeMap<String, String>,
    pub spec: FolderSpec,
}

/// 폴더에 건 grant 하나
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GrantInfo {
    pub id: Uuid,
    pub folder: Uuid,
    /// (주체, 역할, 아래로 내려감)의 비교 열쇠
    pub key: String,
}

/// 폴더에 든 리소스 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Member {
    pub kind: Kind,
    pub id: Uuid,
    pub folder: Uuid,
}

/// 다음 걸음을 정하는 데 드는 클러스터 상태
#[derive(Debug, Clone, Default)]
pub(crate) struct Snapshot {
    pub folders: Vec<FolderInfo>,
    pub grants: Vec<GrantInfo>,
    pub members: Vec<Member>,
}

/// 걸음 하나. `folder`는 바꾸는 종류 폴더다(합치기가 거절되면 이것을 따로 둔다).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    /// 종류 폴더를 공간으로(이름이 있으면 그 이름으로 바꾸며)
    Convert { folder: Uuid, name: Option<String> },
    /// 합칠 공간의 할당량에 종류 폴더의 할당량을 더한다(겹치지 않는 차원).
    SetQuota {
        folder: Uuid,
        into: Uuid,
        quota: FolderQuota,
    },
    /// 하위 폴더의 이름을 바꾼다(합칠 공간에 같은 이름의 하위 폴더가 있어서).
    RenameChild {
        folder: Uuid,
        child: Uuid,
        name: String,
    },
    /// 하위 폴더를 합칠 공간 아래로
    MoveChild {
        folder: Uuid,
        child: Uuid,
        into: Uuid,
    },
    /// 리소스를 합칠 공간으로
    MoveMember {
        folder: Uuid,
        member: Member,
        into: Uuid,
    },
    /// 합칠 공간에 같은 것이 있는 grant를 지운다.
    DeleteGrant { folder: Uuid, grant: Uuid },
    /// 빈 종류 폴더를 지운다(합치기 끝).
    Delete { folder: Uuid, into: Uuid },
}

impl Step {
    fn folder(&self) -> Uuid {
        match self {
            Step::Convert { folder, .. }
            | Step::SetQuota { folder, .. }
            | Step::RenameChild { folder, .. }
            | Step::MoveChild { folder, .. }
            | Step::MoveMember { folder, .. }
            | Step::DeleteGrant { folder, .. }
            | Step::Delete { folder, .. } => *folder,
        }
    }
}

/// 이름 뒤에 붙이는 종류 이름
fn kind_label(kind: FolderKind) -> &'static str {
    match kind {
        FolderKind::Vm => "VM",
        FolderKind::Network => "네트워크",
        FolderKind::Storage => "스토리지",
        FolderKind::Host => "호스트",
        FolderKind::Workspace => "공간",
    }
}

/// 바꾸는 차례: 종류 폴더끼리 VM → 네트워크 → 스토리지 → 호스트(먼저 바뀐 것이 합칠 공간이 된다)
fn kind_order(kind: FolderKind) -> u8 {
    match kind {
        FolderKind::Vm => 0,
        FolderKind::Network => 1,
        FolderKind::Storage => 2,
        FolderKind::Host => 3,
        FolderKind::Workspace => 4,
    }
}

/// `taken`(소문자)에 없는 `"{name} ({종류})"`, 겹치면 `"{name} ({종류} 2)"`… 길이 상한에 맞게 앞을 자른다.
fn unique_name(name: &str, kind: FolderKind, taken: &BTreeSet<String>) -> String {
    for n in 1.. {
        let suffix = if n == 1 {
            format!(" ({})", kind_label(kind))
        } else {
            format!(" ({} {n})", kind_label(kind))
        };
        let room = MAX_FOLDER_NAME.saturating_sub(suffix.chars().count());
        let base: String = name.chars().take(room).collect();
        let candidate = format!("{}{suffix}", base.trim_end());
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    unreachable!()
}

/// 종류 폴더 `kind`의 할당량을 공간 `into`의 할당량에 겹치지 않게 합친 값. 그 종류의 차원에서 공간에 다른 상한이 있으면
/// None(합치면 상한이 바뀐다).
fn merged_quota(
    into: Option<&FolderQuota>,
    from: Option<&FolderQuota>,
    kind: FolderKind,
) -> Option<Option<FolderQuota>> {
    let empty = FolderQuota::default();
    let into_q = into.unwrap_or(&empty);
    let from_q = from.unwrap_or(&empty);
    let mut out = into_q.clone();
    for dim in kind.quota_dimensions() {
        match (dim.limit(into_q), dim.limit(from_q)) {
            (None, Some(v)) => set_limit(&mut out, *dim, v),
            (a, b) if a == b => {}
            _ => return None,
        }
    }
    if kind == FolderKind::Vm {
        if into_q.gpus.is_empty() {
            out.gpus = from_q.gpus.clone();
        } else if into_q.gpus != from_q.gpus {
            return None;
        }
    }
    Some((!out.is_empty()).then_some(out))
}

fn set_limit(q: &mut FolderQuota, dim: orbivisor_types::quota::QuotaDimension, v: u64) {
    use orbivisor_types::quota::QuotaDimension as D;
    let slot = match dim {
        D::Vcpus => &mut q.vcpus,
        D::MemoryMib => &mut q.memory_mib,
        D::DiskBytes => &mut q.disk_bytes,
        D::Vms => &mut q.vms,
        D::DedicatedVcpus => &mut q.dedicated_vcpus,
        D::Routers => &mut q.routers,
        D::FloatingIps => &mut q.floating_ips,
        D::Networks => &mut q.networks,
        D::LoadBalancers => &mut q.load_balancers,
        D::BackupBytes => &mut q.backup_bytes,
    };
    *slot = Some(v);
}

/// 다음 걸음. 종류 폴더가 없으면 None. `failed`는 합치기가 거절된 종류 폴더다(따로 둔다).
pub(crate) fn next_step(snap: &Snapshot, failed: &HashSet<Uuid>) -> Option<Step> {
    let by_id: BTreeMap<Uuid, &FolderInfo> = snap.folders.iter().map(|f| (f.id, f)).collect();
    let is_workspace = |id: Uuid| {
        by_id
            .get(&id)
            .is_some_and(|f| f.spec.kind == FolderKind::Workspace)
    };
    let depth = |f: &FolderInfo| {
        let mut d = 0usize;
        let mut at = f.spec.parent;
        while let Some(p) = at {
            d += 1;
            if d > orbivisor_types::folder::MAX_FOLDER_DEPTH {
                break;
            }
            at = by_id.get(&p).and_then(|f| f.spec.parent);
        }
        d
    };
    let f = snap
        .folders
        .iter()
        .filter(|f| f.spec.kind != FolderKind::Workspace)
        .filter(|f| f.spec.parent.is_none_or(is_workspace))
        .min_by_key(|f| {
            (
                depth(f),
                f.spec.name.to_lowercase(),
                kind_order(f.spec.kind),
                f.id,
            )
        })?;
    if f.spec.parent.is_some() {
        // 공간 아래의 형제 이름은 이미 하나뿐이다.
        return Some(Step::Convert {
            folder: f.id,
            name: None,
        });
    }
    let roots: Vec<&FolderInfo> = snap
        .folders
        .iter()
        .filter(|w| w.spec.parent.is_none() && w.spec.kind == FolderKind::Workspace)
        .collect();
    let lower = f.spec.name.to_lowercase();
    let Some(into) = roots.iter().find(|w| w.spec.name.to_lowercase() == lower) else {
        return Some(Step::Convert {
            folder: f.id,
            name: None,
        });
    };
    let grants_of = |id: Uuid| -> BTreeSet<&str> {
        snap.grants
            .iter()
            .filter(|g| g.folder == id)
            .map(|g| g.key.as_str())
            .collect()
    };
    let children = |id: Uuid| {
        snap.folders
            .iter()
            .filter(move |c| c.spec.parent == Some(id))
    };
    let members = |id: Uuid| snap.members.iter().filter(move |m| m.folder == id);
    let (mine, theirs) = (grants_of(f.id), grants_of(into.id));
    let empty = children(f.id).next().is_none() && members(f.id).next().is_none();
    // 빈 폴더는 grant가 공간의 것에 다 들면 된다(합치는 도중 grant를 몇 개 지운 뒤 리더가 바뀐 경우).
    let same = mine == theirs || (empty && mine.is_subset(&theirs));
    let quota = merged_quota(into.spec.quota.as_ref(), f.spec.quota.as_ref(), f.spec.kind);
    let (true, false, Some(quota)) = (same, failed.contains(&f.id), quota) else {
        let taken = roots.iter().map(|w| w.spec.name.to_lowercase()).collect();
        return Some(Step::Convert {
            folder: f.id,
            name: Some(unique_name(&f.spec.name, f.spec.kind, &taken)),
        });
    };
    if quota != into.spec.quota {
        return Some(Step::SetQuota {
            folder: f.id,
            into: into.id,
            quota: quota.unwrap_or_default(),
        });
    }
    if let Some(child) = children(f.id).next() {
        let taken: BTreeSet<String> = children(into.id)
            .chain(children(f.id))
            .filter(|c| c.id != child.id)
            .map(|c| c.spec.name.to_lowercase())
            .collect();
        let clash =
            children(into.id).any(|c| c.spec.name.to_lowercase() == child.spec.name.to_lowercase());
        return Some(if clash {
            Step::RenameChild {
                folder: f.id,
                child: child.id,
                name: unique_name(&child.spec.name, child.spec.kind, &taken),
            }
        } else {
            Step::MoveChild {
                folder: f.id,
                child: child.id,
                into: into.id,
            }
        });
    }
    if let Some(member) = members(f.id).next() {
        return Some(Step::MoveMember {
            folder: f.id,
            member: *member,
            into: into.id,
        });
    }
    if let Some(grant) = snap.grants.iter().find(|g| g.folder == f.id) {
        return Some(Step::DeleteGrant {
            folder: f.id,
            grant: grant.id,
        });
    }
    Some(Step::Delete {
        folder: f.id,
        into: into.id,
    })
}

/// 클러스터에서 지금 상태를 읽는다.
fn read(cluster: &Cluster) -> Result<Snapshot, ClusterError> {
    let folders = cluster
        .list::<FolderSpec>()?
        .1
        .into_iter()
        .map(|f| FolderInfo {
            id: f.id,
            revision: f.revision,
            labels: f.labels,
            spec: f.spec,
        })
        .collect();
    let grants = cluster
        .list::<GrantSpec>()?
        .1
        .into_iter()
        .filter_map(|g| match g.spec.target {
            GrantTarget::Folder { id } => Some(GrantInfo {
                id: g.id,
                folder: id,
                key: serde_json::to_string(&(g.spec.principal, g.spec.role, g.spec.propagate))
                    .unwrap_or_default(),
            }),
            _ => None,
        })
        .collect();
    let mut members = Vec::new();
    for kind in FolderKind::Workspace.member_kinds() {
        for raw in cluster.list_raw(*kind)?.1 {
            if let Some(folder) = folder_of(&raw) {
                members.push(Member {
                    kind: *kind,
                    id: raw.id,
                    folder,
                });
            }
        }
    }
    Ok(Snapshot {
        folders,
        grants,
        members,
    })
}

fn folder_of(raw: &RawResource) -> Option<Uuid> {
    raw.spec
        .get("folder")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
}

/// 리소스 하나의 `folder`를 바꾼다(그사이 바뀌었으면 revision 거절).
async fn move_member(state: &AppState, member: Member, into: Uuid) -> Result<(), ClusterError> {
    macro_rules! moved {
        ($spec:ty) => {{
            let Some(r) = state.cluster.get::<$spec>(member.id)? else {
                return Ok(());
            };
            let mut spec = r.spec.clone();
            spec.folder = Some(into);
            state
                .cluster
                .update_spec(r.id, Some(r.revision), r.labels.clone(), &spec)
                .await
                .map(|_| ())
        }};
    }
    match member.kind {
        Kind::Vm => {
            let _lock = state.vm_lock.lock().await;
            moved!(orbivisor_types::vm::VmSpec)
        }
        Kind::Network => moved!(orbivisor_types::network::NetworkSpec),
        Kind::Router => moved!(orbivisor_types::router::RouterSpec),
        Kind::FloatingIp => moved!(orbivisor_types::floating_ip::FloatingIpSpec),
        Kind::LoadBalancer => moved!(orbivisor_types::load_balancer::LoadBalancerSpec),
        Kind::NetworkMigration => moved!(orbivisor_types::network_migration::NetworkMigrationSpec),
        Kind::TlsCertificate => moved!(orbivisor_types::tls_certificate::TlsCertificateSpec),
        Kind::SharedFolder => moved!(orbivisor_types::share::ShareSpec),
        Kind::S3Bucket => moved!(orbivisor_types::bucket::BucketSpec),
        Kind::StoragePool => moved!(orbivisor_types::storage::StoragePoolSpec),
        Kind::SecurityGroup => moved!(orbivisor_types::security_group::SecurityGroupSpec),
        Kind::Node => moved!(orbivisor_types::node::NodeSpec),
        Kind::NodeGroup => moved!(orbivisor_types::gpu::NodeGroupSpec),
        _ => Ok(()),
    }
}

/// 폴더 하나의 스펙을 바꾼다.
async fn update_folder(
    cluster: &Cluster,
    f: &FolderInfo,
    change: impl FnOnce(&mut FolderSpec),
) -> Result<(), ClusterError> {
    let mut spec = f.spec.clone();
    change(&mut spec);
    cluster
        .update_spec(f.id, Some(f.revision), f.labels.clone(), &spec)
        .await
        .map(|_| ())
}

/// 걸음 하나를 쓰고, 감사 기록에 남길 말을 돌려준다.
async fn apply(state: &AppState, snap: &Snapshot, step: &Step) -> Result<String, ClusterError> {
    let cluster = &state.cluster;
    let folder = |id: Uuid| snap.folders.iter().find(|f| f.id == id);
    let path = |id: Uuid| crate::folders::folder_path(cluster, id);
    let missing = || {
        ClusterError::Rejected(Rejection::NotFound {
            kind: Kind::Folder,
            id: step.folder(),
        })
    };
    match step {
        Step::Convert { folder: id, name } => {
            let f = folder(*id).ok_or_else(missing)?;
            let before = path(f.id);
            update_folder(cluster, f, |s| {
                s.kind = FolderKind::Workspace;
                if let Some(name) = name {
                    s.name = name.clone();
                }
            })
            .await?;
            Ok(match name {
                Some(name) => format!(
                    "folder convert {before} -> workspace {name:?} (a workspace {:?} has other grants or quotas)",
                    f.spec.name
                ),
                None => format!("folder convert {before} -> workspace"),
            })
        }
        Step::SetQuota { into, quota, .. } => {
            let w = folder(*into).ok_or_else(missing)?;
            update_folder(cluster, w, |s| {
                s.quota = (!quota.is_empty()).then(|| quota.clone());
            })
            .await?;
            Ok(format!("folder quota {} (merging)", path(w.id)))
        }
        Step::RenameChild { child, name, .. } => {
            let c = folder(*child).ok_or_else(missing)?;
            let before = path(c.id);
            update_folder(cluster, c, |s| s.name = name.clone()).await?;
            Ok(format!("folder rename {before} -> {name:?} (merging)"))
        }
        Step::MoveChild { child, into, .. } => {
            let c = folder(*child).ok_or_else(missing)?;
            let before = path(c.id);
            update_folder(cluster, c, |s| s.parent = Some(*into)).await?;
            Ok(format!("folder move {before} -> {} (merging)", path(*into)))
        }
        Step::MoveMember {
            folder: from,
            member,
            into,
        } => {
            move_member(state, *member, *into).await?;
            Ok(format!(
                "move {} {} from {} to {} (merging)",
                member.kind.as_str(),
                member.id,
                path(*from),
                path(*into)
            ))
        }
        Step::DeleteGrant {
            folder: from,
            grant,
        } => {
            cluster.delete::<GrantSpec>(*grant, None).await?;
            Ok(format!(
                "grant {grant} on {} removed (the same grant is on the workspace)",
                path(*from)
            ))
        }
        Step::Delete { folder: id, into } => {
            let f = folder(*id).ok_or_else(missing)?;
            let before = path(f.id);
            cluster.delete::<FolderSpec>(f.id, Some(f.revision)).await?;
            Ok(format!(
                "folder merge {before} ({}) into workspace {}",
                f.spec.kind.as_str(),
                path(*into)
            ))
        }
    }
}

/// 리더의 정리 작업이 tick마다 부른다. 모든 노드가 `spaces-only`를 알 때만 바꾼다.
pub(crate) async fn upkeep(state: &AppState, nodes: &[Node], failed: &mut HashSet<Uuid>) {
    if !all_have(nodes, SPACES_ONLY) {
        return;
    }
    // 대개는 바꿀 것이 없다: 폴더만 보고 돌아간다(리소스 목록은 읽지 않는다).
    let pending = state
        .cluster
        .list::<FolderSpec>()
        .is_ok_and(|(_, folders)| folders.iter().any(|f| f.spec.kind != FolderKind::Workspace));
    if !pending {
        return;
    }
    let (mut converted, mut merged, mut apart) = (0usize, 0usize, 0usize);
    for _ in 0..STEPS_PER_TICK {
        let snap = match read(&state.cluster) {
            Ok(snap) => snap,
            Err(e) => {
                tracing::warn!(error = %e, "spaces: cannot read folders");
                return;
            }
        };
        let Some(step) = next_step(&snap, failed) else {
            break;
        };
        match apply(state, &snap, &step).await {
            Ok(detail) => {
                match &step {
                    Step::Convert { name: None, .. } => converted += 1,
                    Step::Convert { name: Some(_), .. } => apart += 1,
                    Step::Delete { .. } => merged += 1,
                    _ => {}
                }
                tracing::info!(%detail, "spaces");
                state.audit.record(system_entry(
                    "folder.convert",
                    AuditTarget {
                        kind: "folders".into(),
                        key: step.folder().to_string(),
                    },
                    detail,
                ));
            }
            // 그사이 바뀌었으면 다시 본다.
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(ClusterError::Rejected(r)) if !matches!(step, Step::Convert { .. }) => {
                tracing::warn!(?step, rejection = ?r, "spaces: not merging this folder");
                failed.insert(step.folder());
            }
            Err(e) => {
                tracing::warn!(?step, error = %e, "spaces: will try again");
                break;
            }
        }
    }
    if converted + merged + apart > 0 {
        let detail = format!(
            "kind folders to workspaces: {converted} converted, {merged} merged, {apart} kept apart"
        );
        tracing::info!(%detail, "spaces");
        state.audit.record(system_entry(
            "folder.convert",
            AuditTarget {
                kind: "folders".into(),
                key: String::new(),
            },
            detail,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(n: u128, name: &str, kind: FolderKind, parent: Option<u128>) -> FolderInfo {
        FolderInfo {
            id: Uuid::from_u128(n),
            revision: 1,
            labels: BTreeMap::new(),
            spec: FolderSpec {
                name: name.into(),
                kind,
                parent: parent.map(Uuid::from_u128),
                quota: None,
                trusted_hosts: false,
            },
        }
    }

    fn grant(n: u128, folder: u128, key: &str) -> GrantInfo {
        GrantInfo {
            id: Uuid::from_u128(n),
            folder: Uuid::from_u128(folder),
            key: key.into(),
        }
    }

    fn member(kind: Kind, n: u128, folder: u128) -> Member {
        Member {
            kind,
            id: Uuid::from_u128(n),
            folder: Uuid::from_u128(folder),
        }
    }

    /// 걸음을 상태에 그대로 적용한다(상태 머신이 받는다고 보고).
    fn run(snap: &mut Snapshot, failed: &HashSet<Uuid>) -> Vec<Step> {
        let mut steps = Vec::new();
        while let Some(step) = next_step(snap, failed) {
            assert!(steps.len() < 100, "{steps:?}");
            steps.push(step.clone());
            let find = |snap: &mut Snapshot, id: Uuid| {
                snap.folders
                    .iter_mut()
                    .find(|f| f.id == id)
                    .unwrap()
                    .spec
                    .clone()
            };
            let set = |snap: &mut Snapshot, id: Uuid, spec: FolderSpec| {
                snap.folders.iter_mut().find(|f| f.id == id).unwrap().spec = spec;
            };
            match step {
                Step::Convert { folder, name } => {
                    let mut s = find(snap, folder);
                    s.kind = FolderKind::Workspace;
                    if let Some(name) = name {
                        s.name = name;
                    }
                    set(snap, folder, s);
                }
                Step::SetQuota { into, quota, .. } => {
                    let mut s = find(snap, into);
                    s.quota = Some(quota);
                    set(snap, into, s);
                }
                Step::RenameChild { child, name, .. } => {
                    let mut s = find(snap, child);
                    s.name = name;
                    set(snap, child, s);
                }
                Step::MoveChild { child, into, .. } => {
                    let mut s = find(snap, child);
                    s.parent = Some(into);
                    set(snap, child, s);
                }
                Step::MoveMember { member, into, .. } => {
                    snap.members
                        .iter_mut()
                        .find(|m| m.id == member.id)
                        .unwrap()
                        .folder = into;
                }
                Step::DeleteGrant { grant, .. } => snap.grants.retain(|g| g.id != grant),
                Step::Delete { folder, .. } => snap.folders.retain(|f| f.id != folder),
            }
        }
        steps
    }

    fn names(snap: &Snapshot) -> Vec<(String, FolderKind, Option<Uuid>)> {
        let mut v: Vec<_> = snap
            .folders
            .iter()
            .map(|f| (f.spec.name.clone(), f.spec.kind, f.spec.parent))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    #[test]
    fn same_grants_merge_into_one_workspace() {
        let mut vm = folder(1, "teamA", FolderKind::Vm, None);
        vm.spec.quota = Some(FolderQuota {
            vcpus: Some(8),
            ..Default::default()
        });
        let mut net = folder(2, "TeamA", FolderKind::Network, None);
        net.spec.quota = Some(FolderQuota {
            routers: Some(2),
            ..Default::default()
        });
        let mut snap = Snapshot {
            folders: vec![
                vm,
                net,
                folder(3, "prod", FolderKind::Vm, Some(1)),
                folder(4, "prod", FolderKind::Network, Some(2)),
                folder(5, "edge", FolderKind::Network, Some(2)),
            ],
            grants: vec![
                grant(10, 1, "ops"),
                grant(11, 2, "ops"),
                grant(12, 4, "net-only"),
            ],
            members: vec![
                member(Kind::Vm, 20, 1),
                member(Kind::Network, 21, 2),
                member(Kind::Router, 22, 2),
            ],
        };
        let steps = run(&mut snap, &HashSet::new());
        let a = Uuid::from_u128(1);
        assert_eq!(
            names(&snap),
            [
                ("edge".to_string(), FolderKind::Workspace, Some(a)),
                ("prod".to_string(), FolderKind::Workspace, Some(a)),
                (
                    "prod (네트워크)".to_string(),
                    FolderKind::Workspace,
                    Some(a)
                ),
                ("teamA".to_string(), FolderKind::Workspace, None),
            ]
        );
        assert!(snap.members.iter().all(|m| m.folder == a), "{steps:?}");
        // 같은 grant는 하나만, 하위 폴더의 grant는 그대로
        assert_eq!(snap.grants.len(), 2);
        assert!(snap.grants.iter().any(|g| g.key == "net-only"));
        assert_eq!(
            snap.folders[0].spec.quota,
            Some(FolderQuota {
                vcpus: Some(8),
                routers: Some(2),
                ..Default::default()
            })
        );
    }

    #[test]
    fn different_grants_stay_apart_with_the_kind_in_the_name() {
        let mut snap = Snapshot {
            folders: vec![
                folder(1, "teamA", FolderKind::Vm, None),
                folder(2, "teamA", FolderKind::Network, None),
                folder(3, "teamA", FolderKind::Storage, None),
                folder(6, "teamA (네트워크)", FolderKind::Workspace, None),
            ],
            grants: vec![grant(10, 1, "ops"), grant(11, 2, "viewer")],
            members: vec![member(Kind::Network, 21, 2)],
        };
        run(&mut snap, &HashSet::new());
        let got: Vec<_> = names(&snap).into_iter().map(|n| n.0).collect();
        assert_eq!(got, ["teamA", "teamA (네트워크 2)", "teamA (네트워크)"]);
        // 빈 데다 grant가 공간의 것에 드는 스토리지 폴더는 합쳐져 없어진다(잃는 것이 없다).
        assert!(
            snap.folders
                .iter()
                .all(|f| f.spec.kind == FolderKind::Workspace)
        );
        assert_eq!(snap.grants.len(), 2);
        assert_eq!(snap.members[0].folder, Uuid::from_u128(2));
    }

    #[test]
    fn overlapping_quotas_and_failed_merges_stay_apart() {
        let mut ws = folder(1, "teamA", FolderKind::Workspace, None);
        ws.spec.quota = Some(FolderQuota {
            vms: Some(5),
            ..Default::default()
        });
        let snap = Snapshot {
            folders: vec![ws, folder(2, "teamA", FolderKind::Vm, None)],
            ..Default::default()
        };
        // 공간의 VM 상한 아래로 VM 폴더를 넣으면 상한이 바뀐다.
        assert_eq!(
            next_step(&snap, &HashSet::new()),
            Some(Step::Convert {
                folder: Uuid::from_u128(2),
                name: Some("teamA (VM)".into())
            })
        );
        let snap = Snapshot {
            folders: vec![
                folder(1, "teamA", FolderKind::Workspace, None),
                folder(2, "teamA", FolderKind::Vm, None),
            ],
            members: vec![member(Kind::Vm, 20, 2)],
            ..Default::default()
        };
        assert!(matches!(
            next_step(&snap, &HashSet::new()),
            Some(Step::MoveMember { .. })
        ));
        assert!(matches!(
            next_step(&snap, &[Uuid::from_u128(2)].into()),
            Some(Step::Convert { name: Some(_), .. })
        ));
    }

    #[test]
    fn nested_kind_folders_convert_top_down_and_partial_merges_finish() {
        let mut snap = Snapshot {
            folders: vec![
                folder(1, "team", FolderKind::Workspace, None),
                folder(2, "legacy", FolderKind::Vm, Some(1)),
                folder(3, "old", FolderKind::Vm, Some(2)),
            ],
            ..Default::default()
        };
        let steps = run(&mut snap, &HashSet::new());
        assert_eq!(
            steps,
            [
                Step::Convert {
                    folder: Uuid::from_u128(2),
                    name: None
                },
                Step::Convert {
                    folder: Uuid::from_u128(3),
                    name: None
                },
            ]
        );
        // 합치다가 grant 하나만 지운 채 멈춘 빈 폴더: 남은 grant가 공간의 것에 들면 마저 지운다.
        let mut snap = Snapshot {
            folders: vec![
                folder(1, "teamA", FolderKind::Workspace, None),
                folder(2, "teamA", FolderKind::Network, None),
            ],
            grants: vec![grant(10, 1, "a"), grant(11, 1, "b"), grant(12, 2, "b")],
            members: vec![],
        };
        run(&mut snap, &HashSet::new());
        assert_eq!(snap.folders.len(), 1);
        assert_eq!(snap.grants.len(), 2);
    }

    #[test]
    fn unique_names_fit_the_length_limit() {
        let long = "a".repeat(MAX_FOLDER_NAME);
        let name = unique_name(&long, FolderKind::Storage, &BTreeSet::new());
        assert_eq!(name.chars().count(), MAX_FOLDER_NAME);
        assert!(name.ends_with(" (스토리지)"));
        assert!(orbivisor_types::folder::validate_folder_name(&name).is_ok());
    }
}
