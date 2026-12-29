//! SAN Task(계획 181): 노드의 잠금 준비(`san-prepare`)와 볼륨 그룹 만들기(`san-volume-group-create`), 늘리기(계획 189
//! `san-volume-group-grow`·`san-volume-group-extend`).

use orbivisor_cluster::types::NodeId;
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::san::{SanLunSize, SanVgStep};
use orbivisor_types::storage::{
    PoolBackend, StoragePool, StoragePoolSpec, pool_listed_on, pool_state_on,
};
use orbivisor_types::task::Task;

use super::Ctx;
use super::restart::RestartMethod;

/// 설정을 쓰고, orbivisord를 멈춘 사이에 잠금 데몬을 켠다(orbivisord 밖의 일시 유닛). 다시 뜬 orbivisord가 이 Task를
/// 이어받아(`resume`) 데몬이 떴는지 보고 끝낸다.
pub(super) async fn prepare(
    ctx: &Ctx,
    task: &Task,
    host_id: u16,
    resume: bool,
) -> Result<(), String> {
    let san = &ctx.config.san;
    if resume {
        return san.check_locking().await;
    }
    let node = ctx.config.node;
    // API의 검사 뒤에 바뀌었을 수 있다. 다른 노드로 함께 온 요청이 같은 번호를 골랐으면 둘 다 물러날 수도 있다.
    let taken = crate::san::taken_host_ids(&ctx.cluster, node).map_err(|e| e.to_string())?;
    if taken.contains(&host_id) {
        return Err(format!(
            "host_id {host_id} was given to another node at the same time; try again"
        ));
    }
    let Some(RestartMethod::Systemd {
        systemd_run,
        systemctl,
        unit,
    }) = ctx.config.restart.clone()
    else {
        return Err("this node cannot restart itself".into());
    };
    let may_stop = || {
        let blocker = crate::san::restart_blocker(&ctx.cluster, node, Some(task.id));
        if let Some((_, text)) = blocker.map_err(|e| e.to_string())? {
            return Err(text);
        }
        let vms = crate::san::guarded_vms(&ctx.cluster, node).map_err(|e| e.to_string())?;
        if vms.is_empty() {
            return Ok(());
        }
        Err(format!(
            "HA or FT VMs came to this node ({}); drain it and try again",
            vms.join(", ")
        ))
    };
    may_stop()?;
    if !san.configure_locking(host_id).await? {
        return Ok(());
    }
    // 설정하는 사이에 왔을 수 있다.
    may_stop()?;
    let script = orbivisor_driver::san::SanHost::start_script(&systemctl, &unit);
    tracing::warn!(task = %task.id, "restarting orbivisord to start the lock daemons");
    let out = tokio::process::Command::new(&systemd_run)
        .arg(format!("--unit=orbivisor-san-{}", task.id.simple()))
        .args([
            "--collect",
            "--property=Type=exec",
            "/bin/sh",
            "-c",
            &script,
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| format!("cannot run {}: {e}", systemd_run.display()))?;
    if !out.status.success() {
        return Err(format!(
            "cannot start the lock daemons: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    // 곧 orbivisord가 멈춘다. 다시 뜬 쪽이 이어받으므로 여기서 끝내지 않는다(멈추지 않으면 Task 한도가 끝낸다).
    std::future::pending().await
}

/// 빈 LUN에 공유 볼륨 그룹을 만든다. 두 노드가 같은 LUN을 함께 비었다고 읽지 않게, 다른 Task가 만드는 중이면 물러난다(둘 다
/// 물러날 수도 있다).
pub(super) async fn create_vg(ctx: &Ctx, task: &Task, wwid: &str, vg: &str) -> Result<(), String> {
    if crate::san::creating_vg(&ctx.cluster, Some(task.id), wwid, vg).map_err(|e| e.to_string())? {
        return Err("another task makes a volume group with this LUN or name; try again".into());
    }
    ctx.config.san.create_vg(wwid, vg).await
}

/// 대상 풀과 그 볼륨 그룹의 이름·UUID(이 노드가 알린 것)
fn target_vg(ctx: &Ctx, task: &Task) -> Result<(StoragePool, String, String), String> {
    let pool = ctx.cluster.get::<StoragePoolSpec>(task.spec.target);
    let pool = pool
        .map_err(|e| e.to_string())?
        .ok_or("the storage pool is gone")?;
    let node = ctx.cluster.get::<NodeSpec>(ctx.config.node);
    let node = node
        .map_err(|e| e.to_string())?
        .ok_or("this node is not in the cluster")?;
    let uuid = pool_state_on(&pool, &node)
        .filter(|s| s.ready)
        .and_then(|s| s.shared_vg.as_ref())
        .map(|vg| vg.uuid.clone())
        .ok_or("the storage pool is not ready on this node")?;
    let vg = crate::san::shared_vg(&pool).ok_or("the storage pool has no shared volume group")?;
    let vg = vg.to_string();
    Ok((pool, vg, uuid))
}

/// 다른 노드가 `step`을 하고 본 크기
struct Seen {
    node: String,
    /// 그 노드에서 풀이 준비되어 있다: 볼륨 그룹의 LUN을 모두 봐야 한다.
    ready: bool,
    luns: Vec<SanLunSize>,
}

/// 풀을 쓰는 온라인 노드 모두가(이 노드는 따로) `step`을 하고 본 크기. 하나라도 못 하면 오류다. 크기는 풀이 준비되지 않은 노드에도
/// 묻는다: 볼륨이 켜져 있을 수 있다. 빈 LUN은 준비된 노드에만 묻는다: 나머지는 준비될 때 스스로 등록한다.
async fn ask_nodes(
    ctx: &Ctx,
    pool: &StoragePool,
    step: &SanVgStep,
) -> Result<(Vec<SanLunSize>, Vec<Seen>), String> {
    let ready = |n: &Node| pool_state_on(pool, n).is_some_and(|s| s.ready);
    let (_, mut nodes) = ctx.cluster.list::<NodeSpec>().map_err(|e| e.to_string())?;
    nodes.retain(|n| {
        n.id != ctx.config.node
            && n.status.online
            && !n.spec.witness
            && pool_listed_on(pool, n.id)
            && (ready(n) || matches!(step, SanVgStep::Resize { .. }))
    });
    let members = ctx.cluster.members();
    let asked = nodes.iter().map(|n| {
        let (members, peers) = (&members, ctx.config.peers.as_ref());
        async move {
            let ask = async {
                let addr = members.addr(NodeId(n.id)).ok_or("not a cluster member")?;
                let peers = peers.ok_or("no node-to-node connection")?;
                peers
                    .san_vg_step(NodeId(n.id), addr, step, crate::san::SCAN_TIMEOUT)
                    .await
                    .map_err(|s| s.message().to_string())
            };
            match ask.await {
                Ok(luns) => Ok(Seen {
                    node: n.name.clone(),
                    ready: ready(n),
                    luns,
                }),
                Err::<_, String>(e) => Err(format!("node {}: {e}", n.name)),
            }
        }
    });
    let (mine, others) = tokio::join!(
        ctx.config.san.vg_step(step),
        futures_util::future::join_all(asked)
    );
    Ok((mine?, others.into_iter().collect::<Result<_, _>>()?))
}

/// 다른 노드 `others`가 보는 크기가 이 노드가 본 `mine`과 모두 같은지. 옛 크기를 보는 노드가 새 자리의 볼륨을 켜면 입출력 오류가
/// 난다. 풀을 쓰는 노드가 답하지 않은 LUN은 크기를 모르는 것이다(경로가 바뀌는 중이라 읽지 못함). 풀을 쓰지 않는 노드는 LUN이 보이지 않아도
/// 된다.
fn same_sizes(mine: &[SanLunSize], others: &[Seen]) -> Result<(), String> {
    for Seen { node, ready, luns } in others {
        let unknown = |l: &&SanLunSize| *ready && !luns.iter().any(|s| s.wwid == l.wwid);
        if let Some(lun) = mine.iter().find(unknown) {
            return Err(format!(
                "node {node} uses this pool but cannot read LUN {}; check its paths and try again",
                lun.wwid
            ));
        }
        for lun in luns {
            let here = mine.iter().find(|l| l.wwid == lun.wwid);
            let here = here.ok_or_else(|| {
                format!("LUN {} is visible on node {node} but not here", lun.wwid)
            })?;
            if here.size_bytes != lun.size_bytes {
                return Err(format!(
                    "node {node} sees LUN {} with {} bytes but this node sees {}; every node must see the new size first",
                    lun.wwid, lun.size_bytes, here.size_bytes
                ));
            }
        }
    }
    Ok(())
}

/// 배열에서 키운 LUN만큼 볼륨 그룹을 늘린다.
pub(super) async fn grow_vg(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let (pool, _, uuid) = target_vg(ctx, task)?;
    let step = SanVgStep::Resize { uuid: uuid.clone() };
    let (mine, others) = ask_nodes(ctx, &pool, &step).await?;
    same_sizes(&mine, &others)?;
    match ctx.config.san.grow_vg(&uuid, &mine).await? {
        0 => Err("no LUN of this volume group has grown; enlarge it on the array first".into()),
        bytes => {
            tracing::info!(pool = %pool.name, bytes, "grew the shared volume group");
            Ok(())
        }
    }
}

/// 빈 LUN을 볼륨 그룹에 더한다. 다른 노드의 LVM에는 먼저 등록한다: 나중에 하면 그 사이 볼륨 그룹에 빠진 장치가 있는 것으로 보여
/// 그 노드가 볼륨을 만들지 못한다.
pub(super) async fn extend_vg(ctx: &Ctx, task: &Task, wwid: &str) -> Result<(), String> {
    let (pool, vg, uuid) = target_vg(ctx, task)?;
    if crate::san::creating_vg(&ctx.cluster, Some(task.id), wwid, &vg).map_err(|e| e.to_string())? {
        return Err("another task uses this LUN; try again".into());
    }
    let san = &ctx.config.san;
    // 더한 뒤 다시 시작했다.
    if san.in_vg(wwid, &uuid).await.unwrap_or(false) {
        return Ok(());
    }
    let target = match &pool.spec.backend {
        PoolBackend::LvmShared { iscsi, nvme, .. } => iscsi
            .as_ref()
            .map(|i| i.target.clone())
            .or_else(|| nvme.as_ref().map(|n| n.nqn.clone())),
        _ => None,
    };
    let step = SanVgStep::Offer {
        wwid: wwid.into(),
        uuid: uuid.clone(),
        target,
    };
    let (mine, others) = ask_nodes(ctx, &pool, &step).await?;
    same_sizes(&mine, &others)?;
    let lun = mine.first().ok_or("the LUN is not visible on this node")?;
    san.extend_vg(&vg, &uuid, lun).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_with_the_old_size_stops_the_growth() {
        let lun = |wwid: &str, size_bytes| SanLunSize {
            wwid: wwid.into(),
            size_bytes,
        };
        let mine = [lun("naa.1", 200), lun("naa.2", 100)];
        let node = |ready, luns| Seen {
            node: "b".into(),
            ready,
            luns,
        };
        let check = |luns: Vec<SanLunSize>| same_sizes(&mine, &[node(true, luns)]);
        assert_eq!(check(mine.to_vec()), Ok(()));
        // 풀을 쓰지 않는 노드는 보지 못해도 된다. 쓰는 노드가 하나라도 읽지 못했으면 크기를 모른다.
        assert_eq!(same_sizes(&mine, &[node(false, vec![])]), Ok(()));
        let error = check(vec![lun("naa.1", 200)]).unwrap_err();
        assert!(error.contains("cannot read LUN naa.2"), "{error}");
        let error = check(vec![lun("naa.2", 100), lun("naa.1", 100)]).unwrap_err();
        assert!(
            error.starts_with("node b sees LUN naa.1 with 100"),
            "{error}"
        );
        let more = [&mine[..], &[lun("naa.3", 1)]].concat();
        assert!(check(more).unwrap_err().contains("but not here"));
    }
}
