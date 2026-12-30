//! 클라이언트 키 교체·옛 키 지우기 Task(계획 131-3). 한 Ceph 이름에는 키가 하나라 세대마다 새 이름(`client.orbivisor-N`)을 쓴다.
//! 키는 Raft(`CephKeys`)에만 적고 로그·Task 오류에 싣지 않는다.

use std::time::{SystemTime, UNIX_EPOCH};

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::ceph::{CEPH_NAME, CephKeys, CephOldKey, CephSpec, client_id, fs_client_id};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};

use super::Run;
use crate::ceph_fs::our_mount_user;

/// `Ceph` 리소스의 키를 `change`로 바꾼다([`update_spec`]).
pub(super) async fn update_keys(
    cluster: &Cluster,
    mut change: impl FnMut(&mut CephKeys) -> Result<bool, String>,
) -> Result<CephKeys, String> {
    let spec = update_spec(cluster, |spec| change(&mut spec.keys)).await?;
    Ok(spec.keys)
}

/// `Ceph` 리소스의 스펙을 `change`로 바꾼다(읽은 revision 확인 — 부딪치면 다시 읽어 바꾼다). `change`가 거짓이면 쓰지 않는다.
pub(super) async fn update_spec(
    cluster: &Cluster,
    mut change: impl FnMut(&mut CephSpec) -> Result<bool, String>,
) -> Result<CephSpec, String> {
    loop {
        let current = cluster
            .get_by_name::<CephSpec>(CEPH_NAME)
            .map_err(|e| e.to_string())?
            .ok_or("no Ceph cluster is set up")?;
        let mut spec = current.spec.clone();
        if !change(&mut spec)? {
            return Ok(spec);
        }
        match cluster
            .update_spec(
                current.id,
                Some(current.revision),
                current.labels.clone(),
                &spec,
            )
            .await
        {
            Ok(_) => return Ok(spec),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// Orbivisor가 만든 클라이언트 이름(`orbivisor`, `orbivisor-N`)인지
fn ours(user: &str) -> bool {
    user == client_id(0)
        || user
            .strip_prefix(&format!("{}-", client_id(0)))
            .is_some_and(|n| n.parse::<u32>().is_ok())
}

impl Run<'_> {
    /// 지금 `Ceph` 리소스의 클라이언트 키 세대(읽지 못하면 Task를 시작할 때의 것)
    pub(super) fn current_client_gen(&self) -> u32 {
        self.ctx
            .cluster
            .get_by_name::<CephSpec>(CEPH_NAME)
            .ok()
            .flatten()
            .map_or(self.spec().keys.client_gen, |c| c.spec.keys.client_gen)
    }

    /// `ceph-key-rotate`: 세대 `generation`의 키를 만들어 Raft에 적고(`client_next`) Ceph에 넣은 뒤, 온라인 노드가 모두 그 키를
    /// 키링에 썼다고 알리면 지금 키로 하고(옛 키는 `client_old`) 관리 RBD 풀의 사용자를 새 이름으로 바꾼다. 다시 하면 이어서 한다.
    pub(super) async fn rotate_key(&self, generation: u32) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        let cluster = &self.ctx.cluster;

        self.stage("adding-key").await;
        let keys = update_keys(cluster, |k| {
            if k.client_gen >= generation {
                return Ok(false);
            }
            if k.client_gen + 1 != generation {
                return Err(format!(
                    "the Ceph client key is at generation {}, not {}",
                    k.client_gen,
                    generation - 1
                ));
            }
            if k.client_next.is_some() {
                return Ok(false);
            }
            k.client_next = Some(crate::ceph::new_key_like(&k.client));
            let mount_key = crate::ceph::new_key_like(&k.client);
            if let Some(fs) = &mut k.fs {
                fs.next = Some(mount_key);
            }
            Ok(true)
        })
        .await?;
        if keys.client_gen < generation {
            let next = keys
                .client_next
                .as_deref()
                .ok_or("the next key is missing")?;
            // 파일 시스템이나 S3가 있으면 새 키도 풀마다의 권한으로 넣는다(계획 194·195).
            let narrow = if self.ceph.narrows_rbd() {
                let pools = self.registered_rbd()?;
                let fs = self.status().fs.as_deref();
                let caps = self.host.rbd_client_caps(&pools, fs).await;
                Some(caps.map_err(|e| e.to_string())?)
            } else {
                None
            };
            self.host
                .import_client_key(generation, next, narrow.as_deref())
                .await
                .map_err(|e| e.to_string())?;
            if let (Some(fs), Some(next)) = (
                &self.status().fs,
                keys.fs.as_ref().and_then(|f| f.next.as_deref()),
            ) {
                self.host
                    .import_fs_key(generation, fs, next)
                    .await
                    .map_err(|e| e.to_string())?;
            }

            self.stage("waiting-for-nodes").await;
            self.wait_key_gen(generation).await?;

            self.stage("switching-key").await;
            update_keys(cluster, |k| {
                if k.client_gen >= generation {
                    return Ok(false);
                }
                let Some(next) = k.client_next.take() else {
                    return Err("the next key is missing".into());
                };
                let old = std::mem::replace(&mut k.client, next);
                let retired_at = now();
                k.client_old.push(CephOldKey {
                    generation: k.client_gen,
                    key: old,
                    retired_at,
                });
                if let Some(fs) = &mut k.fs
                    && let Some(next) = fs.next.take()
                {
                    fs.old.push(CephOldKey {
                        generation: k.client_gen,
                        key: std::mem::replace(&mut fs.key, next),
                        retired_at,
                    });
                }
                k.client_gen = generation;
                Ok(true)
            })
            .await?;
        }

        self.stage("updating-pools").await;
        let (user, mount_user) = (client_id(generation), fs_client_id(generation));
        let (_, pools) = cluster
            .list::<StoragePoolSpec>()
            .map_err(|e| e.to_string())?;
        let conf = crate::ceph::stored_conf(cluster, &self.host.client_conf());
        for pool in pools {
            let mut spec = pool.spec.clone();
            let (u, c, user) = match &mut spec.backend {
                PoolBackend::Rbd {
                    user: Some(u),
                    conf: Some(c),
                    ..
                } if ours(u) => (u, c, &user),
                PoolBackend::Cephfs {
                    user: Some(u),
                    conf: Some(c),
                    ..
                } if our_mount_user(u) => (u, c, &mount_user),
                _ => continue,
            };
            if *c != conf || u == user {
                continue;
            }
            u.clone_from(user);
            // 그사이 바뀐 풀은 다음 다시 하기에서 바꾼다.
            if let Err(e) = cluster
                .update_spec(pool.id, Some(pool.revision), pool.labels.clone(), &spec)
                .await
            {
                return Err(format!("cannot switch storage pool {}: {e}", pool.name));
            }
        }
        tracing::info!(client = %user, "rotated the Ceph client key");
        Ok(())
    }

    /// 온라인·위트니스 아닌 노드가 모두 키링에 세대 `generation`을 썼다고 알릴 때까지 기다린다(기다림 한도의 두 배).
    async fn wait_key_gen(&self, generation: u32) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + self.host.options().wait_limit * 2;
        loop {
            let (_, nodes) = self
                .ctx
                .cluster
                .list::<NodeSpec>()
                .map_err(|e| e.to_string())?;
            let behind: Vec<String> = nodes
                .into_iter()
                .filter(|n| n.status.online && !n.spec.witness)
                .filter(|n| n.status.ceph_key_gen.unwrap_or(0) < generation)
                .map(|n| n.name)
                .collect();
            if behind.is_empty() {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "nodes {} did not write the new Ceph client key; the key was not switched — \
                     check those nodes and run the rotation again",
                    behind.join(", ")
                ));
            }
            tokio::time::sleep(self.host.options().wait_step).await;
        }
    }

    /// `ceph-key-revoke`: 옛 클라이언트 이름을 Ceph에서 지우고 Raft에서 뺀다. `force`가 아니면 mon마다 그 이름으로 붙은 세션이 없음을
    /// 먼저 확인한다(있으면 실패 — 그 VM을 다시 켜거나 옮긴 뒤 다시).
    pub(super) async fn revoke_key(&self, force: bool) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        let keys = self
            .ctx
            .cluster
            .get_by_name::<CephSpec>(CEPH_NAME)
            .map_err(|e| e.to_string())?
            .ok_or("no Ceph cluster is set up")?
            .spec
            .keys;
        let generations =
            |old: &[CephOldKey]| old.iter().map(|o| o.generation).collect::<Vec<u32>>();
        let old = generations(&keys.client_old);
        let old_mounts = keys
            .fs
            .as_ref()
            .map_or_else(Vec::new, |f| generations(&f.old));
        let clients: Vec<String> = old
            .iter()
            .map(|g| client_id(*g))
            .chain(old_mounts.iter().map(|g| fs_client_id(*g)))
            .collect();
        if clients.is_empty() {
            return Ok(());
        }
        if !force {
            self.stage("checking-sessions").await;
            let mut used = Vec::new();
            for mon in &self.status().mons {
                for client in &clients {
                    let entity = format!("client.{client}");
                    let addrs = self
                        .host
                        .client_sessions(&mon.name, &entity)
                        .await
                        .map_err(|e| {
                            format!("cannot list the sessions of mon {}: {e}", mon.name)
                        })?;
                    if !addrs.is_empty() {
                        used.push(format!("{entity} ({})", addrs.join(", ")));
                    }
                }
            }
            if !used.is_empty() {
                let mounted = used.iter().any(|u| u.contains(&fs_client_id(0)));
                return Err(format!(
                    "old Ceph client keys are still in use: {}; restart or migrate those VMs, then \
                     revoke again (or revoke with force){}",
                    used.join(", "),
                    if mounted {
                        "; a node mounts the file system with the new key when it enters \
                         maintenance"
                    } else {
                        ""
                    }
                ));
            }
        }

        self.stage("deleting-keys").await;
        for client in &clients {
            self.host
                .delete_client(client)
                .await
                .map_err(|e| e.to_string())?;
        }
        update_keys(&self.ctx.cluster, |k| {
            k.client_old.retain(|o| !old.contains(&o.generation));
            if let Some(fs) = &mut k.fs {
                fs.old.retain(|o| !old_mounts.contains(&o.generation));
            }
            Ok(true)
        })
        .await?;
        tracing::info!(
            revoked = clients.len(),
            force,
            "revoked old Ceph client keys"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 교체한 키는 클러스터가 받는 지금 키와 같은 종류다.
    #[test]
    fn a_rotated_key_keeps_the_key_type() {
        use crate::ceph::{new_key, new_key_like, new_key256};
        use orbivisor_types::ceph::{is_key256, valid_key};
        let (old, new) = (new_key_like(&new_key()), new_key_like(&new_key256()));
        assert!(valid_key(&old) && !is_key256(&old));
        assert!(is_key256(&new));
        assert_ne!(new_key256(), new_key256());
    }

    #[test]
    fn only_our_client_names() {
        assert!(ours("orbivisor"));
        assert!(ours("orbivisor-3"));
        assert!(!ours("orbivisor-x"));
        assert!(!ours("admin"));
        assert!(!ours("orbivisorx"));
        // 마운트 이름은 따로다(계획 194).
        assert!(!ours("orbivisor-fs") && !ours("orbivisor-fs-1"));
        assert!(our_mount_user("orbivisor-fs") && our_mount_user("orbivisor-fs-1"));
        assert!(!our_mount_user("orbivisor") && !our_mount_user("orbivisor-fs-x"));
    }
}
