//! `vm-ft-protect`(계획 177): VM이 도는 노드에서 보조 노드를 고르고, 그 노드에 디스크를 만들고, 관리자에게 이중화를 시키고, 쓰지 않게 된 보조의
//! 볼륨을 지운다.

use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_cluster::types::NodeId;
use orbivisor_driver::migration::{MirrorOptions, MirrorProgress};
use orbivisor_driver::qemu::ft::FtLinks;
use orbivisor_peer::{FtProgressReply, FtRound, Peers};
use orbivisor_types::ft::{FtReason, FtStatus, NodeFt};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{Volume, pool_listed_on};
use tokio::sync::watch;

use super::migrate::{DISK_STALL, addr_host, migration_network_host, report_copy, write_progress};
use super::volume_move::until_cancelled;
use super::*;
use crate::ft::FtPartner;

/// 보조의 볼륨에 다는 레이블. 값은 VM의 id다. 넘어가면 이긴 쪽의 볼륨에서 떼고 진 쪽의 볼륨에 단다.
pub(crate) const FT_VM_LABEL: &str = "orbivisor.io/ft-vm";
const PROGRESS_TIMEOUT: Duration = Duration::from_secs(5);

struct PeerPartner<'a> {
    ctx: &'a Ctx,
    peers: &'a Peers,
}

impl PeerPartner<'_> {
    fn addr(&self, to: Uuid) -> Result<String, String> {
        let members = self.ctx.cluster.members();
        let addr = members.addr(NodeId(to)).map(str::to_string);
        addr.ok_or_else(|| format!("node {to} has no cluster address"))
    }
}

#[async_trait]
impl FtPartner for PeerPartner<'_> {
    async fn prepare(&self, to: Uuid, round: FtRound) -> Result<(String, FtLinks), FtReason> {
        let addr = self.addr(to).map_err(FtReason::failed)?;
        let reply = self.peers.ft_prepare(&addr, round).await;
        let links = reply.map_err(|e| {
            FtReason::failed(format!("cannot ask the other node: {}", e.message()))
        })??;
        // 마이그레이션처럼 이동망이 정해졌으면 그 링크로, 아니면 지금 쓰는 클러스터 링크로 보낸다.
        let link = self.peers.active_link(&addr);
        let host = migration_network_host(self.ctx, to)
            .or_else(|| addr_host(&link).map(str::to_string))
            .ok_or_else(|| {
                FtReason::failed(format!("cannot tell the host of node address {link:?}"))
            })?;
        Ok((host, links))
    }

    async fn progress(&self, to: Uuid, round: FtRound) -> FtProgressReply {
        let addr = self.addr(to)?;
        let reply = self.peers.ft_progress(&addr, round, PROGRESS_TIMEOUT).await;
        reply.map_err(|e| e.message().to_string())?
    }
}

pub(super) async fn run(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let id = task.spec.target;
    let done = start(ctx, task).await;
    if let Err(e) = drop_unused(&ctx.cluster, id).await {
        tracing::warn!(vm = %id, error = %e, "cannot remove the volumes of an old secondary yet");
    }
    done
}

async fn start(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let id = task.spec.target;
    let read = ctx.cluster.get::<VmSpec>(id).map_err(|e| e.to_string())?;
    let vm = read.ok_or("the VM is gone")?;
    let ft = ctx.config.ft.as_ref();
    let ft = ft.ok_or("this node cannot run fault tolerant VMs")?;
    let peers = ctx.config.peers.as_deref();
    let peers = peers.ok_or("this node cannot reach other nodes")?;
    if vm.spec.ft.is_none() {
        return Err(format!("VM {:?} is not fault tolerant", vm.name));
    }
    let target = choose(&ctx.cluster, &vm, ctx.config.node)?;
    write_progress(ctx, task.id, "preparing", MirrorProgress::default()).await;
    let replicas = tokio::select! {
        made = replicas(&ctx.cluster, &vm, target) => made?,
        () = until_cancelled(&ctx.cluster, task.id) => return Err(failure::CANCELLED.into()),
    };
    let (tx, rx) = watch::channel(MirrorProgress::default());
    let opts = MirrorOptions {
        speed: ctx
            .config
            .migration_bandwidth
            .map(|b| b / replicas.len().max(1) as u64),
        timeout: ctx.config.migration_disk_timeout,
        stall: DISK_STALL,
        progress: Some(tx),
        cancel: None,
    };
    let partner = PeerPartner { ctx, peers };
    let cancel = until_cancelled(&ctx.cluster, task.id);
    let pairing = async {
        // 끝나면 opts(보내는 쪽)가 버려져 진행률 쓰기도 끝난다.
        ft.protect(id, (target, replicas), &partner, opts, cancel)
            .await
    };
    let (done, _) = tokio::join!(pairing, report_copy(ctx, task.id, "copying-disks", rx));
    done.map_err(|why| why.to_string())
}

/// 끊긴 시작의 뒷정리
pub(super) async fn discard(ctx: &Ctx, task: &Task, error: &str) {
    let id = task.spec.target;
    if let Some(ft) = &ctx.config.ft {
        ft.fail_start(id, FtReason::failed(error)).await;
    }
    if let Err(e) = drop_unused(&ctx.cluster, id).await {
        tracing::warn!(vm = %id, error = %e, "cannot remove the volumes of an old secondary yet");
    }
}

/// `other`가 `mine`과 짝이 될 수 없는 까닭. QEMU는 우리 패치까지 같아야 한다.
pub(crate) fn cannot_pair(mine: Option<&NodeFt>, other: Option<&NodeFt>) -> Option<String> {
    let ready = |ft: Option<&NodeFt>| match ft {
        Some(ft) if ft.ready => Ok(ft.qemu.clone()),
        Some(ft) => Err(ft.reason.clone()),
        None => Err(None),
    };
    let unready = |why: Option<String>| why.unwrap_or("it is not prepared".into());
    match (ready(mine), ready(other)) {
        (Err(why), _) => Some(format!(
            "this node cannot run fault tolerant VMs: {}",
            unready(why)
        )),
        (_, Err(why)) => Some(format!(
            "it cannot run fault tolerant VMs: {}",
            unready(why)
        )),
        (Ok(a), Ok(b)) if a.is_none() || a != b => Some(format!(
            "the QEMU for fault tolerance differs ({} here, {} there)",
            a.unwrap_or("unknown".into()),
            b.unwrap_or("unknown".into())
        )),
        _ => None,
    }
}

/// 보조의 디스크를 둘 풀
fn replica_pool(cluster: &Cluster, vm: &Vm, disk: &Volume) -> Result<StoragePool, String> {
    let pool = match vm.spec.ft.as_ref().and_then(|ft| ft.pool) {
        Some(id) => cluster.get::<StoragePoolSpec>(id),
        None => cluster.get_by_name::<StoragePoolSpec>(&disk.spec.pool),
    };
    pool.map_err(|e| e.to_string())?
        .ok_or_else(|| "the storage pool of the second copy is gone".into())
}

fn disks(cluster: &Cluster, vm: &Vm) -> Result<Vec<Volume>, String> {
    let disks = vm.spec.disks.iter().map(|d| {
        let volume = cluster.get_by_name::<VolumeSpec>(&d.volume);
        let volume = volume.map_err(|e| e.to_string())?;
        volume.ok_or_else(|| format!("volume {:?} not found", d.volume))
    });
    disks.collect()
}

/// 보조를 돌릴 노드: 정해 둔 노드, 없으면 지난 짝, 그것도 안 되면 조건이 맞는 첫 노드
fn choose(cluster: &Cluster, vm: &Vm, me: Uuid) -> Result<Uuid, String> {
    let (_, nodes) = cluster.list::<NodeSpec>().map_err(|e| e.to_string())?;
    let mine = nodes.iter().find(|n| n.id == me);
    let mine = mine.and_then(|n| n.status.ft.as_ref());
    let disks = disks(cluster, vm)?;
    let pools = disks.iter().map(|d| replica_pool(cluster, vm, d));
    let pools = pools.collect::<Result<Vec<_>, _>>()?;
    let refusal = |n: &orbivisor_types::node::Node| {
        if n.id == me {
            return Some("it is the node the VM runs on".to_string());
        }
        if !n.status.online {
            return Some("it is offline".to_string());
        }
        let pool = pools.iter().find(|p| !pool_listed_on(p, n.id));
        cannot_pair(mine, n.status.ft.as_ref())
            .or_else(|| pool.map(|p| format!("storage pool {:?} is not on it", p.name)))
    };
    if let Some(wanted) = vm.spec.ft.as_ref().and_then(|ft| ft.secondary_node) {
        let node = nodes.iter().find(|n| n.id == wanted);
        let node = node.ok_or("the node chosen for the second copy is gone")?;
        return match refusal(node) {
            Some(why) => Err(format!(
                "node {:?} cannot hold the second copy: {why}",
                node.name
            )),
            None => Ok(wanted),
        };
    }
    let last = vm.status.ft.as_ref().and_then(|ft| ft.secondary);
    let mut fit: Vec<_> = nodes.iter().filter(|n| refusal(n).is_none()).collect();
    fit.sort_by_key(|n| (Some(n.id) != last, n.name.clone()));
    if let Some(node) = fit.first() {
        return Ok(node.id);
    }
    let others = nodes.iter().filter(|n| n.id != me);
    let why: Vec<String> = others
        .filter_map(|n| Some(format!("{}: {}", n.name, refusal(n)?)))
        .collect();
    Err(format!(
        "no node can hold the second copy of the VM ({})",
        why.join("; ")
    ))
}

/// 노드 `node`에 있는 보조의 볼륨(`spec.disks` 순). 지난번 것을 그대로 쓸 수 있으면 쓰고, 아니면 만들고 준비되기를 기다린다.
async fn replicas(cluster: &Cluster, vm: &Vm, node: Uuid) -> Result<Vec<Uuid>, String> {
    let last = vm.status.ft.as_ref().map_or(&[][..], |ft| &ft.replicas);
    let mut ids = Vec::new();
    for (i, disk) in disks(cluster, vm)?.iter().enumerate() {
        let pool = replica_pool(cluster, vm, disk)?;
        let old = match last.get(i) {
            Some(id) => cluster.get::<VolumeSpec>(*id).map_err(|e| e.to_string())?,
            None => None,
        };
        let same = |v: &Volume| {
            v.status.node == Some(node)
                && v.status.phase == VolumePhase::Ready
                && (&v.spec.pool, v.spec.size_bytes, v.spec.format)
                    == (&pool.name, disk.spec.size_bytes, disk.spec.format)
        };
        if let Some(old) = old.filter(same) {
            ids.push(old.id);
            continue;
        }
        let mut spec = disk.spec.clone();
        spec.pool = pool.name;
        // 내용은 주에서 통째로 복사한다.
        spec.base = None;
        let mut replica: Volume = Resource::new(free_name(cluster, &disk.name)?, spec);
        replica.labels.insert(FT_VM_LABEL.into(), vm.id.to_string());
        replica.status.node = Some(node);
        cluster.create(&replica).await.map_err(|e| e.to_string())?;
        let make = create_task(cluster, TaskOp::VolumeCreate, replica.id, node).await;
        let make = make.map_err(|e| e.message)?;
        wait_created(cluster, &make).await?;
        ids.push(replica.id);
    }
    Ok(ids)
}

/// 쓰지 않는 이름 `<디스크>-ft`. 넘어간 적이 있어 디스크가 이미 그런 이름이면 겹쳐 붙이지 않는다.
fn free_name(cluster: &Cluster, disk: &str) -> Result<String, String> {
    let base = disk.split_once("-ft").map_or(disk, |(base, _)| base);
    let names = (1..).map(|n| match n {
        1 => format!("{base}-ft"),
        n => format!("{base}-ft{n}"),
    });
    for name in names {
        let taken = cluster.get_by_name::<VolumeSpec>(&name);
        if taken.map_err(|e| e.to_string())?.is_none() {
            return Ok(name);
        }
    }
    unreachable!("the names do not end")
}

async fn wait_created(cluster: &Cluster, make: &Task) -> Result<(), String> {
    loop {
        let task = cluster
            .get::<TaskSpec>(make.id)
            .map_err(|e| e.to_string())?;
        match task.map(|t| t.status) {
            Some(s) if s.state == TaskState::Succeeded => return Ok(()),
            Some(s) if !s.state.is_finished() => {}
            failed => {
                let why = failed.and_then(|s| s.error).unwrap_or_default();
                return Err(format!("cannot create a disk of the second copy: {why}"));
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// `vm`의 기록이 쓰는 볼륨
pub(crate) fn held(ft: &FtStatus) -> impl Iterator<Item = Uuid> {
    let unmerged = ft.overlay.iter().flat_map(|o| &o.disks);
    ft.replicas.iter().chain(unmerged).copied()
}

/// 보조로 만들었는데 기록도 VM도 쓰지 않는 볼륨을, 그것이 있는 노드에서 지운다. 그 노드가 꺼져 있으면 돌아온 뒤에 지워진다.
pub(crate) async fn drop_unused(cluster: &Cluster, vm: Uuid) -> Result<(), String> {
    let current = cluster.get::<VmSpec>(vm).map_err(|e| e.to_string())?;
    let mut used: HashSet<Uuid> = HashSet::new();
    let mut named: HashSet<String> = HashSet::new();
    if let Some(current) = &current {
        used.extend(current.status.ft.iter().flat_map(held));
        let running = current.status.hardware.iter().flat_map(|hw| &hw.disks);
        let disks = current.spec.disks.iter().chain(running);
        named.extend(disks.map(|d| d.volume.clone()));
    }
    let id = vm.to_string();
    let (_, volumes) = cluster.list::<VolumeSpec>().map_err(|e| e.to_string())?;
    let (_, tasks) = cluster.list::<TaskSpec>().map_err(|e| e.to_string())?;
    let going = |v: &Volume| {
        tasks.iter().any(|t| {
            t.spec.target == v.id
                && t.spec.op == TaskOp::VolumeDelete
                && !t.status.state.is_finished()
        })
    };
    for v in volumes {
        let ours = v.labels.get(FT_VM_LABEL) == Some(&id);
        let Some(node) = v.status.node.filter(|_| ours) else {
            continue;
        };
        if used.contains(&v.id) || named.contains(&v.name) || going(&v) {
            continue;
        }
        tracing::info!(%vm, volume = %v.name, "removing a volume no secondary uses");
        let delete = create_task(cluster, TaskOp::VolumeDelete, v.id, node).await;
        delete.map_err(|e| e.message)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::tasks::tests::one_node_cluster;

    const NODE: Uuid = Uuid::from_u128(2);

    async fn volume(cluster: &Cluster, name: &str, size: u64) -> Volume {
        let spec = json!({ "pool": "p", "size_bytes": size, "format": "raw" });
        let mut v: Volume = Resource::new(name, serde_json::from_value(spec).unwrap());
        v.status.node = Some(NODE);
        v.status.phase = VolumePhase::Ready;
        cluster.create(&v).await.unwrap();
        cluster
            .update_status::<VolumeSpec>(v.id, &v.status)
            .await
            .unwrap();
        v
    }

    async fn deletes(cluster: &Cluster) -> Vec<Uuid> {
        let (_, tasks) = cluster.list::<TaskSpec>().unwrap();
        let deletes = tasks.iter().filter(|t| t.spec.op == TaskOp::VolumeDelete);
        deletes.map(|t| t.spec.target).collect()
    }

    /// 지난 보조의 볼륨은 크기·풀·노드가 맞으면 다시 쓰고, 만들다 실패하면 까닭을 알리고, 아무도 안 쓰는 것만 지운다.
    #[tokio::test]
    async fn replicas_are_reused() {
        let dir = tempfile::tempdir().unwrap();
        let cluster = one_node_cluster(dir.path()).await;
        let pool = json!({ "backend": { "kind": "dir", "path": "/p" } });
        let pool: StoragePool = Resource::new("p", serde_json::from_value(pool).unwrap());
        cluster.create(&pool).await.unwrap();
        volume(&cluster, "a", 1 << 20).await;
        let old = volume(&cluster, "a-ft", 1 << 20).await;
        let spec = json!({
            "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 64, "firmware": "uefi", "machine": "virt",
            "ft": {}, "disks": [{ "volume": "a", "bus": "virtio-blk" }],
        });
        let mut vm: Vm = Resource::new("web", serde_json::from_value(spec).unwrap());
        let mut ft = FtStatus::new(Uuid::from_u128(1));
        ft.replicas = vec![old.id];
        vm.status.ft = Some(ft);
        assert_eq!(replicas(&cluster, &vm, NODE).await, Ok(vec![old.id]));

        // 다른 노드면 새로 만든다. 이름은 겹치지 않는다.
        let elsewhere = Uuid::from_u128(3);
        let made = async {
            loop {
                let (_, tasks) = cluster.list::<TaskSpec>().unwrap();
                if let Some(t) = tasks.iter().find(|t| t.spec.op == TaskOp::VolumeCreate) {
                    assert_eq!(t.spec.node, elsewhere);
                    let v = cluster.get::<VolumeSpec>(t.spec.target).unwrap().unwrap();
                    let failed = TaskStatus {
                        state: TaskState::Failed,
                        error: Some("disk full".into()),
                        ..TaskStatus::default()
                    };
                    cluster
                        .update_status::<TaskSpec>(t.id, &failed)
                        .await
                        .unwrap();
                    return v;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let (got, new) = tokio::join!(replicas(&cluster, &vm, elsewhere), made);
        assert!(got.unwrap_err().contains("disk full"));
        assert_eq!((&new.name[..], new.spec.size_bytes), ("a-ft2", 1 << 20));

        // 기록에 적힌 것, VM의 디스크, 레이블이 없는 것은 두고 남은 것만 한 번 지운다.
        cluster.create(&vm).await.unwrap();
        cluster
            .update_status::<VmSpec>(vm.id, &vm.status)
            .await
            .unwrap();
        for name in ["a", "a-ft"] {
            let v = cluster.get_by_name::<VolumeSpec>(name).unwrap().unwrap();
            let label = (FT_VM_LABEL.to_string(), vm.id.to_string());
            let labels = [label].into_iter().collect();
            cluster
                .update_spec(v.id, None, labels, &v.spec)
                .await
                .unwrap();
        }
        volume(&cluster, "mine", 1 << 20).await;
        drop_unused(&cluster, vm.id).await.unwrap();
        assert_eq!(deletes(&cluster).await, [new.id]);
        drop_unused(&cluster, vm.id).await.unwrap();
        assert_eq!(deletes(&cluster).await, [new.id]);
    }

    /// 판이 같아도 우리 패치가 다르면 다른 QEMU다.
    #[test]
    fn different_qemu_builds_do_not_pair() {
        let node = |qemu: &str| NodeFt {
            ready: true,
            qemu: Some(qemu.into()),
            ..NodeFt::default()
        };
        let mine = node("11.1.2 (orbivisor-2)");
        assert_eq!(cannot_pair(Some(&mine), Some(&mine)), None);
        let why = cannot_pair(Some(&mine), Some(&node("11.1.2 (orbivisor-1)"))).unwrap();
        assert!(
            why.contains("orbivisor-1") && why.contains("orbivisor-2"),
            "{why}"
        );
        let nameless = NodeFt {
            qemu: None,
            ..mine.clone()
        };
        assert!(cannot_pair(Some(&nameless), Some(&nameless)).is_some());
        let unready = NodeFt {
            ready: false,
            reason: Some("no KVM".into()),
            ..mine.clone()
        };
        let why = cannot_pair(Some(&mine), Some(&unready)).unwrap();
        assert!(why.contains("no KVM"), "{why}");
        assert!(cannot_pair(Some(&unready), Some(&mine)).is_some());
        assert!(cannot_pair(Some(&mine), None).is_some());
    }
}
