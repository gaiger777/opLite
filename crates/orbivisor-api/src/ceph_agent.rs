//! Ceph 클라이언트 설정 에이전트(계획 56): 노드마다 `Ceph` 리소스를 지켜보며 관리 Ceph에 붙는 클라이언트
//! 설정(`{client_dir}/ceph.conf`·`ceph.client.orbivisor.keyring`)을 쓰고, 이 노드가 데몬 노드(mon·mgr·OSD)면
//! Orbivisor가 쓴 `/etc/ceph/ceph.conf`의 `mon_host`도 맞춘다. 리소스가 생기거나 바뀌거나 지워질 때마다 다시
//! 맞추고, 내용이 같으면 쓰지 않는다. 리소스가 없거나 mon이 아직 없으면 아무것도 하지 않는다(이미 쓴 파일은 남김).
//!
//! 계획 130-3: 온라인 mon 노드 가운데 id가 가장 작은 노드의 에이전트가 유지보수 중인 OSD 노드의 CRUSH 호스트에 `noout`을
//! 걸고(`ceph osd set-group noout HOST`) 유지보수가 끝나면 푼다. 건 것은 `Ceph` 상태 `noout`에 적어 Orbivisor가 건 것만
//! 푼다(사람이 건 noout은 건드리지 않는다). 리소스가 바뀔 때와 [`NOOUT_EVERY`]마다 맞춘다.
//!
//! 계획 131-3: 클라이언트 키링에는 지금·다음·옛 세대의 키를 모두 쓰고, 쓴 가장 새 세대를 노드 상태 `ceph_key_gen`에 알린다(키
//! 교체 Task가 모든 온라인 노드의 키링을 기다린다). 다른 쓰기가 상태를 덮어도 다음 맞추기에서 다시 알린다.
//!
//! 계획 194: CephFS가 있으면 같은 대표 노드가 RBD 클라이언트 키의 권한을 등록된 RBD 풀에 맞추고(손으로 만들어 등록한 풀도 되고,
//! 나중에 다른 용도가 된 풀은 닫힌다) MDS가 모자란 것을 상태 `fs_trouble`에 적는다.

use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_driver::ceph::{CephError, CephHost, is_managed, render_client_conf, render_conf};
use orbivisor_types::ceph::{CEPH_NAME, CephCluster, CephNoout, CephPhase, CephSpec};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::Kind;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

/// 구독이 끊긴 뒤 다시 구독하기까지 기다리는 시간
const RESUBSCRIBE: Duration = Duration::from_secs(10);

/// 유지보수 표시(노드 리소스)를 보고 `noout`을 맞추는 주기(계획 130-3)
const NOOUT_EVERY: Duration = Duration::from_secs(20);

/// RBD 클라이언트들의 이름과 권한
type RbdCaps = (Vec<String>, Vec<(&'static str, String)>);

/// 이 노드의 Ceph 설정 파일을 `Ceph` 리소스에 맞추는 에이전트. 위트니스가 아닌 노드에서 돈다.
pub struct CephAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl CephAgent {
    pub fn spawn(cluster: Arc<Cluster>, node: Uuid, host: Arc<CephHost>) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(cluster, node, host, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(
    cluster: Arc<Cluster>,
    node: Uuid,
    host: Arc<CephHost>,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut watch: Option<Watch> = None;
    let mut caps = None;
    loop {
        // 이번에 읽을 리소스 뒤의 변경을 놓치지 않게 먼저 구독한다.
        if watch.is_none() {
            watch = cluster
                .list::<CephSpec>()
                .ok()
                .and_then(|(revision, _)| cluster.watch(revision).ok());
        }
        // 파일 읽기·쓰기·fsync는 막는 I/O라 블로킹 스레드에서 한다.
        let (c, h) = (cluster.clone(), host.clone());
        match tokio::task::spawn_blocking(move || sync(&c, node, &h)).await {
            Ok(Some(generation)) => report_key_gen(&cluster, node, generation).await,
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "the Ceph config sync panicked"),
        }
        sync_noout(&cluster, node, &host).await;
        sync_fs(&cluster, node, &host, &mut caps).await;
        tokio::select! {
            _ = &mut shutdown => return,
            () = ceph_changed(&mut watch) => {}
            () = tokio::time::sleep(NOOUT_EVERY) => {}
        }
    }
}

/// `Ceph` 리소스나 스토리지 풀이 바뀔 때까지 기다린다. 구독이 끊기면 버리고 돌아가 다시 맞추게 한다. 구독이 없으면 잠시 뒤
/// 돌아가 다시 구독하게 한다.
async fn ceph_changed(watch: &mut Option<Watch>) {
    let Some(w) = watch else {
        return tokio::time::sleep(RESUBSCRIBE).await;
    };
    loop {
        match w.next().await {
            Ok(
                WatchEvent::Put {
                    kind: Kind::Ceph | Kind::StoragePool,
                    ..
                }
                | WatchEvent::Deleted {
                    kind: Kind::Ceph | Kind::StoragePool,
                    ..
                },
            ) => return,
            Ok(WatchEvent::Reset { .. }) | Err(_) => {
                *watch = None;
                return;
            }
            Ok(_) => {}
        }
    }
}

/// 노드 상태 `ceph_key_gen`을 `generation`으로 알린다(같으면 쓰지 않음 — 읽은 revision 확인, 부딪치면 다음 맞추기에서).
async fn report_key_gen(cluster: &Cluster, node: Uuid, generation: u32) {
    let Ok(Some(me)) = cluster.get::<NodeSpec>(node) else {
        return;
    };
    // 키를 한 번도 바꾸지 않았으면(0세대) 알릴 것이 없다.
    if me.status.ceph_key_gen.unwrap_or(0) == generation {
        return;
    }
    let mut status = me.status;
    status.ceph_key_gen = Some(generation);
    if let Err(e) = cluster
        .update_status_checked::<NodeSpec>(node, me.revision, &status)
        .await
    {
        tracing::debug!(error = %e, "cannot report the Ceph client key generation");
    }
}

/// 이 노드의 파일을 지금 리소스에 맞춘다. 실패는 로그만 남긴다(다음 변경 때 다시 한다). 클라이언트 키링을 썼으면(같아서
/// 쓰지 않았어도) 그 키링의 가장 새 키 세대를 돌려준다.
fn sync(cluster: &Cluster, node: Uuid, host: &CephHost) -> Option<u32> {
    // Ceph는 Linux 노드에만 세운다.
    if host.check_platform().is_err() {
        return None;
    }
    let ceph = match cluster.get_by_name::<CephSpec>(CEPH_NAME) {
        Ok(Some(ceph)) => ceph,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!(error = %e, "cannot read the Ceph cluster");
            return None;
        }
    };
    let status = &ceph.status;
    if status.mons.is_empty() {
        return None;
    }
    match cluster.get::<NodeSpec>(node) {
        Ok(Some(me)) if !me.spec.witness => {}
        Ok(_) => return None,
        Err(e) => {
            tracing::warn!(error = %e, "cannot read this node");
            return None;
        }
    }
    let keyring = host.client_keyring().to_string_lossy().into_owned();
    let client = render_client_conf(&ceph.spec, &status.mons, &keyring);
    let written = match host.write_client(&client, &ceph.spec.keys) {
        Ok(changed) => {
            if changed {
                tracing::info!(path = %host.client_conf().display(), "wrote the Ceph client config");
            }
            Some(ceph.spec.keys.newest_gen())
        }
        Err(e) => {
            tracing::warn!(error = %e, "cannot write the Ceph client config");
            None
        }
    };
    let daemon = status.mons.iter().any(|m| m.node == node)
        || status.mgrs.contains(&node)
        || status.osd_nodes.contains(&node)
        || status.mds.contains(&node)
        || status.rgw.contains(&node);
    if !daemon {
        return written;
    }
    // 데몬 설정은 Orbivisor가 쓴 파일만 다시 쓴다(처음 쓰는 것은 Task다). 이 노드에 mon을 더하는 Task가
    // 도는 동안(이 노드가 이미 mgr·OSD 노드면) 여기서 쓰는 conf에는 아직 정족수에 들지 않은 그 mon이 없다. mon
    // 저장소는 monmap을 따로 가지므로 상관없고, Task가 끝나 `mons`에 오르면 다시 맞춘다.
    let path = host.paths().etc_ceph.join("ceph.conf");
    match std::fs::read_to_string(&path) {
        Ok(text) if is_managed(&text) => {}
        Ok(_) => {
            tracing::warn!(
                path = %path.display(),
                "not updating a Ceph config that Orbivisor did not write"
            );
            return written;
        }
        Err(_) => return written,
    }
    match host.write_conf(&render_conf(&ceph.spec, &status.mons, None)) {
        Ok(true) => tracing::info!(path = %path.display(), "updated the Ceph monitors"),
        Ok(false) => {}
        Err(e) => tracing::warn!(error = %e, "cannot write the Ceph config"),
    }
    written
}

/// 이 노드가 Ceph 일을 대표로 하는 mon 노드(온라인 mon 노드 가운데 id가 가장 작은 노드)인지
fn represents(ceph: &CephCluster, nodes: &[Node], me: Uuid) -> bool {
    let online = |id: Uuid| nodes.iter().any(|n| n.id == id && n.status.online);
    let mons = ceph.status.mons.iter().map(|m| m.node);
    mons.filter(|id| online(*id)).min() == Some(me)
}

/// 지금도 RBD 클라이언트 키의 권한을 좁히는 클러스터인지. 읽지 못하면 그렇다고 본다.
async fn still_narrow(cluster: &Cluster) -> bool {
    let _ = cluster.read_index(RESUBSCRIBE).await;
    !matches!(cluster.get_by_name::<CephSpec>(CEPH_NAME), Ok(Some(c)) if !c.narrows_rbd())
}

/// 대표 노드가 CephFS가 있는 Ceph를 맞춘다(계획 194): RBD 클라이언트 키의 권한(클라이언트 이름들, 셈한 권한 — `applied`와 다를 때만)과
/// 상태 `fs_trouble`. 실패는 로그만 남긴다(다음에 다시 한다).
async fn sync_fs(cluster: &Cluster, me: Uuid, host: &CephHost, applied: &mut Option<RbdCaps>) {
    if host.check_platform().is_err() {
        return;
    }
    let (Ok(Some(ceph)), Ok((_, nodes))) = (
        cluster.get_by_name::<CephSpec>(CEPH_NAME),
        cluster.list::<NodeSpec>(),
    ) else {
        return;
    };
    let ready = ceph.status.phase == CephPhase::Ready && represents(&ceph, &nodes, me);
    if !ready || !ceph.narrows_rbd() {
        // 대표가 바뀌는 사이에 다른 노드가 바꿨을 수 있다.
        *applied = None;
        return;
    }
    let fs = ceph.status.fs.as_deref();
    match crate::ceph::managed_rbd_pools(cluster, host) {
        Ok(pools) => {
            let pools: Vec<String> = pools.into_iter().map(|(_, ceph)| ceph).collect();
            let entities = crate::ceph_fs::rbd_entities(&ceph.spec.keys);
            let narrow = async {
                let wanted = (entities, host.rbd_client_caps(&pools, fs).await?);
                if applied.as_ref() != Some(&wanted) {
                    host.narrow_rbd_clients(&wanted.0, &wanted.1).await?;
                    // 그사이 S3를 껐으면 Task가 되돌린 권한을 다시 좁혔을 수 있다.
                    if still_narrow(cluster).await {
                        *applied = Some(wanted);
                    } else {
                        host.widen_rbd_clients(&wanted.0).await?;
                    }
                }
                Ok::<_, CephError>(())
            };
            if let Err(e) = narrow.await {
                tracing::warn!(error = %e, "cannot limit the RBD client key");
            }
        }
        Err(e) => tracing::warn!(error = %e, "cannot read the storage pools"),
    }
    if ceph.spec.keys.fs.is_none() && ceph.status.rgw.is_empty() {
        return;
    }
    match crate::ceph_fs::still_wide(cluster, ceph.status.wide.clone()) {
        Ok(still) if still != ceph.status.wide => {
            let written = crate::tasks::update_ceph_status(cluster, move |s| {
                let before = s.wide.len();
                s.wide.retain(|w| still.contains(w));
                s.wide.len() != before
            })
            .await;
            if let Err(e) = written {
                tracing::warn!(error = %e, "cannot record the VMs with the old Ceph permissions");
            }
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "cannot read the VMs"),
    }
    let Some(fs) = fs.filter(|_| ceph.spec.keys.fs.is_some()) else {
        return;
    };
    match host.fs_trouble(fs).await {
        Ok(trouble) if trouble != ceph.status.fs_trouble => {
            let written = crate::tasks::update_ceph_status(cluster, move |s| {
                let changed = s.fs_trouble != trouble;
                s.fs_trouble = trouble;
                changed
            })
            .await;
            if let Err(e) = written {
                tracing::warn!(error = %e, "cannot record the Ceph file system state");
            }
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "cannot read the Ceph file system state"),
    }
}

/// 이 노드가 noout을 맞추는 mon 노드(온라인 mon 노드 가운데 id가 가장 작은 노드)면 유지보수 중인 OSD 노드의 CRUSH 호스트에
/// noout을 걸고, 유지보수가 끝난(또는 빠진) 노드의 것은 푼다. 걸기 전에 상태에 적고(멈춰도 풀 것을 잊지 않게) 푼 뒤에
/// 지운다. 실패는 로그만 남긴다(다음에 다시 한다). 모든 노드가 `ceph-maintenance`를 알아야 한다(옛 노드는 이 칸을 지운다).
async fn sync_noout(cluster: &Cluster, me: Uuid, host: &CephHost) {
    if host.check_platform().is_err() {
        return;
    }
    let Ok(Some(ceph)) = cluster.get_by_name::<CephSpec>(CEPH_NAME) else {
        return;
    };
    if ceph.status.phase != CephPhase::Ready {
        return;
    }
    let Ok((_, nodes)) = cluster.list::<NodeSpec>() else {
        return;
    };
    if !represents(&ceph, &nodes, me) {
        return;
    }
    if !crate::cluster::missing_feature(cluster, orbivisor_types::node::CEPH_MAINTENANCE)
        .is_ok_and(|old| old.is_empty())
    {
        return;
    }
    let wanted: Vec<Uuid> = nodes
        .iter()
        .filter(|n| n.spec.maintenance && ceph.status.osd_nodes.contains(&n.id))
        .map(|n| n.id)
        .collect();
    let recorded = &ceph.status.noout;
    // 차례 재시작이 도는 동안은 풀지 않는다(그 Task가 같은 호스트에 건 noout을 풀지 않게, 계획 130-3 보안 검토).
    let restarting = cluster
        .list::<orbivisor_types::task::TaskSpec>()
        .map(|(_, tasks)| {
            tasks.iter().any(|t| {
                matches!(
                    t.spec.op,
                    orbivisor_types::task::TaskOp::CephRollingRestart { .. }
                ) && !t.status.state.is_finished()
            })
        })
        .unwrap_or(true);
    let adding: Vec<Uuid> = wanted
        .iter()
        .filter(|id| !recorded.iter().any(|r| r.node == **id))
        .copied()
        .collect();
    let removing: Vec<CephNoout> = recorded
        .iter()
        .filter(|r| !wanted.contains(&r.node))
        .cloned()
        .collect();
    if !adding.is_empty() {
        // 노드의 CRUSH 호스트 이름은 Ceph에서 읽는다(호스트 이름이 노드 이름과 다를 수 있다).
        let report = match host.report(&[]).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "cannot read the Ceph OSDs to set noout");
                return;
            }
        };
        let mut add: Vec<CephNoout> = Vec::new();
        for osd in &report.osds {
            let Some(node) = crate::ceph::osd_node_of(&nodes, &osd.host, osd.addr) else {
                continue;
            };
            if adding.contains(&node.id) && !add.iter().any(|a| a.host == osd.host) {
                add.push(CephNoout {
                    node: node.id,
                    host: osd.host.clone(),
                });
            }
        }
        for entry in add {
            let e2 = entry.clone();
            if let Err(e) = crate::tasks::update_ceph_status(cluster, move |s| {
                if s.noout.contains(&e2) {
                    return false;
                }
                s.noout.push(e2.clone());
                true
            })
            .await
            {
                tracing::warn!(error = %e, "cannot record noout");
                continue;
            }
            match host.noout_group(&entry.host, true).await {
                Ok(()) => tracing::info!(host = %entry.host, "set noout for a node in maintenance"),
                Err(e) => tracing::warn!(host = %entry.host, error = %e, "cannot set noout"),
            }
        }
    }
    // 적었지만 걸지 못했을 수 있는 것(걸기가 실패한 뒤)은 다시 건다 — 이미 걸렸으면 Ceph가 그대로 성공으로 답한다.
    for entry in recorded.iter().filter(|r| wanted.contains(&r.node)) {
        if let Err(e) = host.noout_group(&entry.host, true).await {
            tracing::warn!(host = %entry.host, error = %e, "cannot set noout");
        }
    }
    for entry in removing.into_iter().filter(|_| !restarting) {
        if let Err(e) = host.noout_group(&entry.host, false).await {
            tracing::warn!(host = %entry.host, error = %e, "cannot clear noout");
            continue;
        }
        tracing::info!(host = %entry.host, "cleared noout after maintenance");
        if let Err(e) = crate::tasks::update_ceph_status(cluster, move |s| {
            let before = s.noout.len();
            s.noout.retain(|r| *r != entry);
            s.noout.len() != before
        })
        .await
        {
            tracing::warn!(error = %e, "cannot record cleared noout");
        }
    }
}
