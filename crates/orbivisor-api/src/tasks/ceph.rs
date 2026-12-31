//! Ceph 자동 구성(계획 56)의 Task: 부트스트랩(`ceph-init`), mon·mgr·OSD 더하기, 풀 만들기와 등록, 클라이언트
//! 꾸러미 설치. 노드에서 하는 일은 [`CephHost`]의 단계 함수가 하고(모두 멱등), 여기서는 Raft에서 필요한 것을
//! 읽어 단계를 차례로 부르고, 데몬이 실제로 섰음을 확인한 뒤에만 `Ceph` 리소스의 상태에 그 노드를 더한다.
//! 단계마다 진행률 stage를 단계 이름으로 쓴다(바이트 0/0). 실패한 Task는 같은 요청을 다시 하면 이어서 한다.

use std::net::IpAddr;

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::MirrorProgress;
use orbivisor_driver::ceph::{
    CephHost, CephVersion, FIREWALL_DAEMONS, FIREWALL_MON, MonInit, MonmapSource, PoolPlan,
    check_release, parse_osd_tree, render_client_conf, render_conf,
};
use orbivisor_types::ceph::{
    CEPH_NAME, CephAdminOp, CephAdminReply, CephCluster, CephDaemon, CephKeys, CephMon, CephPhase,
    CephSpec, CephStatus, MAX_MONS, client_id, is_key256, mon_addr,
};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::task_failure::{TaskFailure, code};
use uuid::Uuid;

use super::Ctx;
use super::migrate::write_progress;
use crate::resources::{check_name, check_pool_spec};

mod fs;
mod keys;
mod s3;

/// Ceph Task를 돌린다.
pub(super) async fn perform(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let host = ctx
        .config
        .ceph
        .as_deref()
        .ok_or("this node cannot run Ceph tasks")?;
    let ceph = ctx
        .cluster
        .get::<CephSpec>(task.spec.target)
        .map_err(|e| e.to_string())?
        .ok_or("no Ceph cluster is set up")?;
    let me = ctx
        .cluster
        .get::<NodeSpec>(ctx.config.node)
        .map_err(|e| e.to_string())?
        .ok_or("this node is not registered")?;
    let run = Run {
        ctx,
        task: task.id,
        host,
        ceph,
        me,
    };
    match &task.spec.op {
        TaskOp::CephInit => run.init().await,
        TaskOp::CephMonAdd => run.add_mon().await,
        TaskOp::CephMgrAdd => run.add_mgr().await,
        TaskOp::CephOsdAdd { device, wipe } => run.add_osd(device, *wipe).await,
        TaskOp::CephPoolCreate {
            name,
            pool,
            size,
            policy,
        } => {
            run.create_pool(name, pool, *size, policy.clone().unwrap_or_default())
                .await
        }
        TaskOp::CephClientInstall => run.install_client().await,
        TaskOp::CephOsdRemove { id, zap } => run.remove_osd(*id, *zap, false).await,
        TaskOp::CephOsdReplace { id, device, wipe } => run.replace_osd(*id, device, *wipe).await,
        TaskOp::CephMonRemove => run.remove_mon().await,
        TaskOp::CephMgrRemove => run.remove_mgr().await,
        TaskOp::CephRollingRestart { upgrade } => run.rolling_restart(*upgrade).await,
        TaskOp::CephNodeRestart { daemons, upgrade } => run.node_restart(daemons, *upgrade).await,
        TaskOp::CephPoolChange { pool, change } => run.change_pool(pool, change).await,
        TaskOp::CephCrushSync { moves } => run.crush_sync(moves).await,
        TaskOp::CephKeyRotate { generation } => run.rotate_key(*generation).await,
        TaskOp::CephKeyRevoke { force } => run.revoke_key(*force).await,
        TaskOp::CephMdsAdd => run.add_mds().await,
        TaskOp::CephMdsRemove => run.remove_mds().await,
        TaskOp::CephFsCreate {
            name,
            size,
            policy,
            mds,
        } => run.create_fs(name, *size, policy, mds).await,
        TaskOp::CephRgwAdd => run.add_rgw().await,
        TaskOp::CephRgwRemove => run.remove_rgw().await,
        TaskOp::CephS3Enable {
            s3,
            size,
            policy,
            nodes,
        } => run.enable_s3(s3, *size, policy, nodes).await,
        TaskOp::CephS3Set { s3 } => run.set_s3(s3).await,
        TaskOp::CephS3Disable => run.disable_s3().await,
        op => Err(format!("{op:?} is not a Ceph task")),
    }
}

/// 끝난 Ceph Task(`error`면 실패)의 뒤처리: 이 Task가 잡은 자리(`pending`)를 놓고, 실패한 부트스트랩이면 그 이유를
/// `Ceph` 리소스에 남긴다(phase는 그대로 — 다시 하면 이어서 한다). 다른 노드로 옮겨 간 부트스트랩의 버려진 Task는
/// 이유를 남기지 않는다(지금 부트스트랩의 오류를 덮지 않게).
pub(super) async fn finished(ctx: &Ctx, task: &Task, error: Option<&str>) {
    let result = update_ceph(&ctx.cluster, |s| {
        let mut changed = false;
        if s.pending.as_ref().is_some_and(|p| p.task == task.id) {
            s.pending = None;
            changed = true;
        }
        if task.spec.op == TaskOp::CephInit
            && s.init_node == Some(task.spec.node)
            && let Some(error) = error
            && s.last_error.as_deref() != Some(error)
        {
            s.last_error = Some(error.to_string());
            changed = true;
        }
        changed
    })
    .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "cannot record the end of a Ceph task");
    }
    // MDS와 게이트웨이의 Task가 둔 admin 키링은 어떻게 끝났든(도는 중에 데몬이 다시 시작했어도) 남기지 않는다.
    let borrows = matches!(
        task.spec.op,
        TaskOp::CephMdsAdd | TaskOp::CephMdsRemove | TaskOp::CephRgwAdd | TaskOp::CephRgwRemove
    );
    if borrows
        && let Some(host) = &ctx.config.ceph
        && let Err(e) = drop_admin_keyring(&ctx.cluster, host, task.spec.node)
    {
        tracing::warn!(error = %e, "cannot remove the Ceph admin keyring");
    }
}

/// 노드 `me`(이 노드)에 mon도 mgr도 없으면 admin 키링을 지운다(admin 키는 mon·mgr 노드에만 둔다).
fn drop_admin_keyring(cluster: &Cluster, host: &CephHost, me: Uuid) -> Result<(), String> {
    let ceph = cluster
        .get_by_name::<CephSpec>(CEPH_NAME)
        .map_err(|e| e.to_string())?
        .ok_or("no Ceph cluster is set up")?;
    if ceph.status.mons.iter().any(|m| m.node == me) || ceph.status.mgrs.contains(&me) {
        return Ok(());
    }
    host.remove_admin_keyring().map_err(|e| e.to_string())
}

/// `Ceph` 리소스의 상태를 `change`로 바꾼다(읽은 revision 확인 — 다른 쓰기와 부딪치면 다시 읽어 바꾼다).
/// `change`가 거짓이면 쓰지 않는다. 리소스가 없으면 아무것도 하지 않는다.
pub(crate) async fn update_ceph(
    cluster: &Cluster,
    mut change: impl FnMut(&mut CephStatus) -> bool,
) -> Result<(), String> {
    loop {
        let Some(current) = cluster
            .get_by_name::<CephSpec>(CEPH_NAME)
            .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        let mut status = current.status;
        if !change(&mut status) {
            return Ok(());
        }
        match cluster
            .update_status_checked::<CephSpec>(current.id, current.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// 목록에 없으면 더한다(더했으면 참).
fn add_node(list: &mut Vec<Uuid>, node: Uuid) -> bool {
    if list.contains(&node) {
        return false;
    }
    list.push(node);
    true
}

/// OSD 빼기가 데이터 옮기기를 기다리는 가장 긴 시간(계획 130-2)
const SAFE_TO_DESTROY_LIMIT: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// `safe-to-destroy`의 까닭에서 PG 수(`OSD(s) 3 have 12 pgs currently mapped to them`의 12)
fn pg_count(detail: &str) -> Option<u64> {
    let words: Vec<&str> = detail.split_whitespace().collect();
    words
        .windows(2)
        .find(|w| w[1] == "pgs")
        .and_then(|w| w[0].parse().ok())
}

/// 다른 노드에 만든 Task(`ceph-node-restart`·`ceph-mds-add`)를 기다리는 가장 긴 시간(꾸러미 설치 포함, 계획 130-3)
const NODE_RESTART_LIMIT: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// 도는 Ceph Task 하나
struct Run<'a> {
    ctx: &'a Ctx,
    task: Uuid,
    host: &'a CephHost,
    ceph: CephCluster,
    /// 이 노드
    me: Node,
}

impl Run<'_> {
    fn spec(&self) -> &CephSpec {
        &self.ceph.spec
    }

    fn status(&self) -> &CephStatus {
        &self.ceph.status
    }

    fn name(&self) -> &str {
        &self.me.name
    }

    /// 진행률 stage를 쓴다(바이트 0/0).
    async fn stage(&self, stage: &str) {
        write_progress(self.ctx, self.task, stage, MirrorProgress::default()).await;
    }

    /// 이 부트스트랩 Task가 아직 이 클러스터의 부트스트랩인지: 부트스트랩 노드가 이 노드이고, 자리(`pending`)가 다른
    /// Task의 것이 아니다. 부트스트랩을 다른 노드로 옮기면(`POST /ceph` 다시 하기) 거짓이 된다.
    fn owns_init(&self, s: &CephStatus) -> bool {
        s.init_node == Some(self.me.id) && s.pending.as_ref().is_none_or(|p| p.task == self.task)
    }

    /// 부트스트랩을 다른 노드로 옮겼으면 멈춘다(이 노드가 같은 fsid로 두 번째 클러스터를 세우지 않게).
    fn moved(&self) -> String {
        format!(
            "the Ceph bootstrap was moved off node {:?}; this task stops",
            self.name()
        )
    }

    /// 새로 읽은 `Ceph` 리소스로 [`owns_init`](Self::owns_init)를 확인한다.
    fn check_init(&self) -> Result<(), String> {
        let ceph = self
            .ctx
            .cluster
            .get_by_name::<CephSpec>(CEPH_NAME)
            .map_err(|e| e.to_string())?
            .ok_or("no Ceph cluster is set up")?;
        if ceph.id != self.ceph.id || !self.owns_init(&ceph.status) {
            return Err(self.moved());
        }
        Ok(())
    }

    /// 부트스트랩 Task의 상태 바꾸기: [`update_ceph`]와 같되 이 Task가 부트스트랩이 아니게 됐으면 쓰지 않고 실패한다.
    async fn update_init(
        &self,
        mut change: impl FnMut(&mut CephStatus) -> bool,
    ) -> Result<(), String> {
        let mut lost = false;
        update_ceph(&self.ctx.cluster, |s| {
            if !self.owns_init(s) {
                lost = true;
                return false;
            }
            change(s)
        })
        .await?;
        if lost {
            return Err(self.moved());
        }
        Ok(())
    }

    /// 부트스트랩 뒤의 Task는 클러스터가 준비된 뒤에만 돈다.
    fn require_ready(&self) -> Result<(), String> {
        if self.status().phase != CephPhase::Ready {
            return Err("the Ceph cluster is not ready yet".into());
        }
        Ok(())
    }

    /// `checking`: Linux인지, 이 노드에 남의 Ceph가 없는지
    async fn check(&self) -> Result<(), String> {
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        self.host
            .check_foreign(self.name(), self.spec().fsid)
            .map_err(|e| e.to_string())
    }

    /// `installing-packages`: 데몬 꾸러미를 깔고 판이 클러스터와 같은지 본다.
    /// 꾸러미 설치 실패(원인 코드 — 계획 77-2)
    fn install_failed(&self, e: impl std::fmt::Display) -> String {
        super::failure::coded(
            TaskFailure::new(code::PACKAGE_INSTALL_FAILED).param("node", self.name()),
            e.to_string(),
        )
    }

    async fn install_daemon(&self) -> Result<CephVersion, String> {
        self.install(&self.host.options().packages).await
    }

    async fn install(&self, packages: &[String]) -> Result<CephVersion, String> {
        self.stage("installing-packages").await;
        let version = self
            .host
            .ensure_packages(packages)
            .await
            .map_err(|e| self.install_failed(e))?;
        check_release(self.name(), &version, self.status().release.as_deref())
            .map_err(|e| e.to_string())?;
        self.check_key_type(&version).await?;
        Ok(version)
    }

    /// 클러스터의 키가 `aes256k`면 이 노드의 Ceph(`version`)도 그 종류를 알아야 한다(모르면 mon에 붙지 못한다).
    async fn check_key_type(&self, version: &CephVersion) -> Result<(), String> {
        if !is_key256(&self.spec().keys.client)
            || self.host.knows_key256().await.map_err(|e| e.to_string())?
        {
            return Ok(());
        }
        Err(format!(
            "the Ceph on node {:?} ({}) does not know aes256k keys, which this Ceph cluster uses; \
             upgrade its Ceph packages first",
            self.name(),
            version.release()
        ))
    }

    /// `opening-firewall`: firewalld가 돌면 이 노드의 public 망 영역에 Ceph 서비스(`ceph-mon`·`ceph`)를 연다(계획 130-1).
    async fn open_firewall(&self, services: &[&str]) -> Result<(), String> {
        self.stage("opening-firewall").await;
        // public 망 주소가 없으면(OSD만 있는 노드) 엉뚱한 영역을 열지 않는다 — 포트는 사람이 연다.
        let Some(addr) = mon_addr(&self.me, &self.spec().public_network) else {
            tracing::warn!(
                "this node has no address in the Ceph public network; not opening the firewall"
            );
            return Ok(());
        };
        let opened = self
            .host
            .open_firewall(services, addr)
            .await
            .map_err(|e| e.to_string())?;
        if !opened.is_empty() {
            tracing::info!(services = ?opened, "opened the Ceph services in firewalld");
        }
        Ok(())
    }

    /// 이 노드의 mon(이름 = 노드 이름, 주소 = public 망 안의 주소)
    fn mon(&self) -> Result<CephMon, String> {
        let net = self.spec().public_network;
        let addr: IpAddr = mon_addr(&self.me, &net).ok_or_else(|| {
            format!(
                "node {:?} has no address in the Ceph public network {net}",
                self.name()
            )
        })?;
        Ok(CephMon {
            node: self.me.id,
            name: self.me.name.clone(),
            addr,
        })
    }

    /// 데몬 노드의 `/etc/ceph/ceph.conf`(`extra`는 아직 정족수에 들지 않은 이 노드의 mon)와 admin 키링
    fn write_daemon_conf(&self, extra: Option<&CephMon>) -> Result<(), String> {
        let conf = render_conf(self.spec(), &self.status().mons, extra);
        self.host.write_conf(&conf).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 이 노드의 클라이언트 설정(`mons`로). 에이전트도 쓰지만 Task가 그보다 먼저 쓸 수 있다.
    fn write_client_conf(&self, mons: &[CephMon]) -> Result<(), String> {
        let keyring = self.host.client_keyring().to_string_lossy().into_owned();
        let client = render_client_conf(self.spec(), mons, &keyring);
        self.host
            .write_client(&client, &self.spec().keys)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn write_admin_keyring(&self) -> Result<(), String> {
        self.host
            .write_admin_keyring(&self.spec().keys.admin)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// `ceph-init`: 첫 mon·mgr을 세우고 클러스터를 `ready`로 한다.
    async fn init(mut self) -> Result<(), String> {
        self.check().await?;
        let version = self.install_daemon().await?;
        let release = version.release();
        self.update_init(|s| {
            if s.release.as_deref() == Some(release.as_str()) {
                return false;
            }
            s.release = Some(release.clone());
            true
        })
        .await?;
        self.ceph.spec.keys = self.init_keys().await?;

        self.open_firewall(&[FIREWALL_MON, FIREWALL_DAEMONS])
            .await?;
        self.stage("writing-config").await;
        let mon = self.mon()?;
        self.write_daemon_conf(Some(&mon))?;
        self.write_admin_keyring()?;
        // 에이전트는 mon이 Raft에 오른 뒤에 쓰므로 그 전에 이 노드의 클라이언트 설정을 둔다.
        let mut mons = self.status().mons.clone();
        if !mons.iter().any(|m| m.name == mon.name) {
            mons.push(mon.clone());
        }
        self.write_client_conf(&mons)?;

        // mon 저장소를 만들기 바로 전에 다시 본다.
        self.check_init()?;
        self.start_mon(&mon, MonmapSource::New).await?;

        self.stage("creating-manager").await;
        self.start_mgr().await?;
        self.host.wait_manager().await.map_err(|e| e.to_string())?;

        self.update_init(|s| {
            if s.phase == CephPhase::Ready && s.last_error.is_none() {
                return false;
            }
            s.phase = CephPhase::Ready;
            s.last_error = None;
            true
        })
        .await
    }

    /// 첫 mon을 만들 키: 이 노드의 Ceph가 `aes256k`를 알면 저장된 키를 그 종류로 바꾼다(계획 194 — Ceph 19.2.9부터 새 mon은 그
    /// 종류만 받는다). 옛 종류의 키로 만든 mon 저장소가 있으면 바꾸지 않고 실패한다.
    async fn init_keys(&self) -> Result<CephKeys, String> {
        let keys = &self.spec().keys;
        // 빈 키는 풀지 못한 비밀이다(계획 172) — 덮어쓰지 않는다.
        if is_key256(&keys.admin) || keys.admin.is_empty() || !self.status().mons.is_empty() {
            return Ok(keys.clone());
        }
        if !self.host.knows_key256().await.map_err(|e| e.to_string())? {
            return Ok(keys.clone());
        }
        if let Some(store) = self.host.monitor_store(self.name()) {
            let store = store.display();
            return Err(format!(
                "{store} was made with older keys that this Ceph refuses; move it away and run this \
                 again: systemctl disable --now ceph-mon@{}; mv {store} {store}.old",
                self.name()
            ));
        }
        self.check_init()?;
        keys::update_keys(&self.ctx.cluster, |k| {
            if is_key256(&k.admin) {
                return Ok(false);
            }
            for key in [
                &mut k.mon,
                &mut k.admin,
                &mut k.bootstrap_osd,
                &mut k.client,
            ] {
                *key = crate::ceph::new_key256();
            }
            Ok(true)
        })
        .await
    }

    /// `creating-monitor`·`starting-monitor`·`waiting-for-quorum`: mon 저장소를 만들고 켜서 정족수에 들면
    /// Raft의 `mons`에 더한다. 기존 정족수에 더하면 정족수는 Raft의 mon들에만 묻는다. 부트스트랩(`New`)은 그사이
    /// 부트스트랩이 다른 노드로 옮겨 갔으면 `mons`에 더하지 않고 실패한다.
    async fn start_mon(&self, mon: &CephMon, monmap: MonmapSource) -> Result<(), String> {
        self.stage("creating-monitor").await;
        self.host
            .create_monitor(&MonInit {
                name: &mon.name,
                addr: mon.addr,
                fsid: self.spec().fsid,
                keys: &self.spec().keys,
                monmap,
                init_node: self.status().init_node == Some(self.me.id),
            })
            .await
            .map_err(|e| e.to_string())?;
        self.stage("starting-monitor").await;
        self.host
            .start_monitor(&mon.name)
            .await
            .map_err(|e| e.to_string())?;
        self.stage("waiting-for-quorum").await;
        let quorum: Vec<IpAddr> = match monmap {
            MonmapSource::New => Vec::new(),
            MonmapSource::Existing => self
                .status()
                .mons
                .iter()
                .filter(|m| m.node != mon.node)
                .map(|m| m.addr)
                .collect(),
        };
        self.host
            .wait_quorum(&mon.name, &quorum)
            .await
            .map_err(|e| {
                super::failure::coded(
                    TaskFailure::new(code::CEPH_NO_QUORUM).param("node", self.name()),
                    e.to_string(),
                )
            })?;
        let add = |s: &mut CephStatus| {
            if s.mons.iter().any(|m| m.node == mon.node) {
                return false;
            }
            s.mons.push(mon.clone());
            true
        };
        match monmap {
            MonmapSource::New => self.update_init(add).await,
            MonmapSource::Existing => update_ceph(&self.ctx.cluster, add).await,
        }
    }

    /// mgr을 만들고 켜서(유닛이 active) Raft의 `mgrs`에 더한다.
    async fn start_mgr(&self) -> Result<(), String> {
        self.host
            .create_manager(self.name(), self.spec().fsid)
            .await
            .map_err(|e| e.to_string())?;
        let node = self.me.id;
        update_ceph(&self.ctx.cluster, |s| add_node(&mut s.mgrs, node)).await
    }

    /// `ceph-mon-add`: 기존 정족수에 이 노드의 mon을 더한다.
    async fn add_mon(&self) -> Result<(), String> {
        self.require_ready()?;
        let mons = &self.status().mons;
        if !mons.iter().any(|m| m.node == self.me.id) && mons.len() >= MAX_MONS {
            return Err(format!(
                "a Ceph cluster here can have at most {MAX_MONS} monitors"
            ));
        }
        self.check().await?;
        self.install_daemon().await?;
        self.open_firewall(&[FIREWALL_MON]).await?;
        self.stage("writing-config").await;
        let mon = self.mon()?;
        self.write_daemon_conf(Some(&mon))?;
        self.write_admin_keyring()?;
        self.start_mon(&mon, MonmapSource::Existing).await
    }

    /// `ceph-mgr-add`: 이 노드에 (대기) mgr을 더한다.
    async fn add_mgr(&self) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        self.install_daemon().await?;
        self.open_firewall(&[FIREWALL_DAEMONS]).await?;
        self.stage("writing-config").await;
        self.write_daemon_conf(None)?;
        self.write_admin_keyring()?;
        self.stage("creating-manager").await;
        self.start_mgr().await
    }

    /// `ceph-osd-add`: 이 노드의 디스크 `device`에 OSD를 만든다(노드에서 디스크를 다시 가른다).
    async fn add_osd(&self, device: &str, wipe: bool) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        self.install_daemon().await?;
        self.open_firewall(&[FIREWALL_DAEMONS]).await?;
        self.stage("writing-config").await;
        self.write_daemon_conf(None)?;
        self.host
            .write_bootstrap_osd(&self.spec().keys.bootstrap_osd)
            .await
            .map_err(|e| e.to_string())?;
        // OSD가 up인지는 client.orbivisor로 본다(이 노드에 admin 키링이 없을 수 있다).
        self.write_client_conf(&self.status().mons)?;
        self.stage("preparing-osd").await;
        let pool_vgs = crate::ceph::pool_vgs(&self.ctx.cluster, self.me.id)?;
        let id = self
            .host
            .create_osd(device, wipe, self.spec().fsid, &pool_vgs)
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(osd = id, device, "Ceph OSD is up");
        let node = self.me.id;
        update_ceph(&self.ctx.cluster, |s| add_node(&mut s.osd_nodes, node)).await
    }

    /// `ceph-pool-create`: Ceph 풀을 만들어 Orbivisor RBD 풀 `name`(사용자 `orbivisor`, 관리 conf)으로 등록한다.
    async fn create_pool(
        &self,
        name: &str,
        pool: &str,
        size: u8,
        policy: orbivisor_types::ceph::CephPoolPolicy,
    ) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        // Ceph 풀을 만들기 전에 등록할 수 있는지 본다(이름·RBD 값).
        let mut spec = StoragePoolSpec {
            backend: PoolBackend::Rbd {
                pool: pool.to_string(),
                namespace: None,
                user: Some(client_id(self.spec().keys.client_gen)),
                conf: Some(crate::ceph::stored_conf(
                    &self.ctx.cluster,
                    &self.host.client_conf(),
                )),
            },
            nodes: Vec::new(),
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        };
        check_name(name).map_err(|e| e.message)?;
        check_pool_spec(&self.ctx.cluster, &mut spec, true).map_err(|e| e.message)?;
        let exists = self
            .ctx
            .cluster
            .get_by_name::<StoragePoolSpec>(name)
            .map_err(|e| e.to_string())?
            .is_some();
        if exists {
            return Err(format!("storage pool {name:?} already exists"));
        }

        self.stage("creating-pool").await;
        let osd_hosts = self.osd_hosts().await?;
        self.host
            .create_pool(&PoolPlan {
                pool: pool.to_string(),
                name: name.to_string(),
                size,
                osd_hosts,
                policy,
            })
            .await
            .map_err(|e| e.to_string())?;
        // 파일 시스템이 있으면 RBD 키의 권한은 풀마다다(계획 194) — 새 풀을 더한다.
        self.narrow_rbd_keys(Some(pool)).await?;

        self.stage("registering-pool").await;
        // 그사이 클라이언트 키를 바꿨으면(계획 131-3) 새 이름으로 등록한다.
        let user = client_id(self.current_client_gen());
        if let PoolBackend::Rbd { user: u, .. } = &mut spec.backend {
            *u = Some(user.clone());
        }
        let resource = Resource::new(name, spec);
        match self.ctx.cluster.create(&resource).await {
            Ok(_) => Ok(()),
            // 그사이 같은 이름의 풀을 만들었다. Ceph 풀은 남긴다.
            Err(ClusterError::Rejected(Rejection::NameTaken { .. })) => Err(format!(
                "storage pool {name:?} already exists; the Ceph pool {pool} was created — register \
                 it with: pool create NAME --rbd {pool} --rbd-user {user} --rbd-conf {}",
                self.host.client_conf().display()
            )),
            Err(e) => Err(e.to_string()),
        }
    }

    /// OSD가 up인 호스트의 수
    async fn osd_hosts(&self) -> Result<u32, String> {
        let tree = self
            .host
            .ceph(&["osd", "tree", "--format", "json"])
            .await
            .map_err(|e| e.to_string())?;
        let mut hosts: Vec<String> = parse_osd_tree(&tree)?
            .into_iter()
            .filter(|o| o.up)
            .map(|o| o.host)
            .collect();
        hosts.sort();
        hosts.dedup();
        Ok(hosts.len() as u32)
    }

    /// `ceph-pool-change`(계획 131-1): 이미 있는 Ceph 풀의 자리·size·min_size를 바꾼다(API가 확인한 값). 재조정은 기다리지 않는다.
    async fn change_pool(
        &self,
        pool: &str,
        change: &orbivisor_types::ceph::CephPoolChange,
    ) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        self.stage("changing-pool").await;
        self.host
            .change_pool(pool, change)
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(pool, ?change, "changed the Ceph pool policy");
        Ok(())
    }

    /// 계획 131-2: CRUSH 호스트들을 노드 레이블이 원하는 자리로 옮긴다(API가 확인한 이름).
    async fn crush_sync(
        &self,
        moves: &[orbivisor_types::ceph::CephCrushMove],
    ) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        self.stage("moving-hosts").await;
        self.host
            .crush_sync(moves)
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(hosts = moves.len(), "moved Ceph hosts in the CRUSH tree");
        Ok(())
    }

    /// mon 노드에 관리 일을 부탁한다(이 노드가 mon이면 직접 — 계획 130).
    async fn admin(&self, op: CephAdminOp) -> Result<CephAdminReply, String> {
        crate::ceph::run_admin(
            &self.ctx.cluster,
            self.me.id,
            Some(self.host),
            self.ctx.config.peers.as_deref(),
            &self.ceph,
            &op,
        )
        .await
    }

    /// 지우는 관리 일(`out`·`destroy`·`purge` — OSD `id`): Ceph가 그 OSD가 없다고 답하면(`osd.ID does not exist`) 된 것으로
    /// 본다(다시 하기). OSD가 아직 down이 아니라는 거절(유닛을 멈춘 직후)은 잠시 뒤 다시 한다.
    async fn admin_retry(&self, id: u32, op: CephAdminOp) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + self.host.options().wait_limit;
        let absent = format!("osd.{id} does not exist");
        loop {
            match self.admin(op.clone()).await {
                Ok(_) => return Ok(()),
                Err(e) if e.contains(&absent) => return Ok(()),
                Err(e)
                    if (e.contains("not down")
                        || e.contains("still up")
                        || e.contains("EBUSY"))
                        && tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(self.host.options().wait_step).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// `ceph-osd-remove`(계획 130-2): OSD `id`를 out하고 데이터가 옮겨질 때까지(`safe-to-destroy`) 기다린 뒤 유닛을 멈추고
    /// purge(`keep_id`면 destroy — id·CRUSH 자리 유지)한다. `zap`(바꾸기는 늘)이면 이 노드의 그 OSD LV를 지운다. 데이터가
    /// 30분(기다림 한도의 여섯 배) 동안 더 옮겨지지 않으면 실패한다 — 다시 부르면 이어서 기다린다.
    async fn remove_osd(&self, id: u32, zap: bool, keep_id: bool) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        let fsid = self.spec().fsid;
        self.stage("marking-out").await;
        self.admin_retry(id, CephAdminOp::OsdOut { id }).await?;
        self.stage("waiting-for-data").await;
        self.wait_safe_to_destroy(id).await?;
        self.stage("stopping-osd").await;
        self.host.stop_osd(id).await.map_err(|e| e.to_string())?;
        self.stage("removing-osd").await;
        let op = if keep_id {
            CephAdminOp::OsdDestroy { id }
        } else {
            CephAdminOp::OsdPurge { id }
        };
        self.admin_retry(id, op).await?;
        if zap || keep_id {
            self.stage("wiping-disk").await;
            let wiped = self
                .host
                .zap_osd(id, fsid)
                .await
                .map_err(|e| e.to_string())?;
            if !wiped {
                tracing::info!(
                    osd = id,
                    "no logical volume of the OSD left on this node to wipe"
                );
            }
        }
        if !keep_id
            && !self
                .host
                .has_local_osds(fsid)
                .await
                .map_err(|e| e.to_string())?
        {
            let node = self.me.id;
            update_ceph(&self.ctx.cluster, |s| {
                let before = s.osd_nodes.len();
                s.osd_nodes.retain(|n| *n != node);
                s.osd_nodes.len() != before
            })
            .await?;
        }
        tracing::info!(osd = id, keep_id, "Ceph OSD removed");
        Ok(())
    }

    /// `safe-to-destroy`가 될 때까지 기다린다. Ceph의 까닭(옮길 PG 수)이 기다림 한도의 여섯 배 동안 줄지 않거나(바뀌기만 하고
    /// 줄지 않아도) 모두 24시간이 지나면 실패한다. mon 노드에 잠시 닿지 못하는 것(다섯 번 연달아까지)은 다시 묻는다.
    async fn wait_safe_to_destroy(&self, id: u32) -> Result<(), String> {
        let stall = self.host.options().wait_limit * 6;
        let started = tokio::time::Instant::now();
        let mut best: Option<u64> = None;
        let mut last = String::new();
        let mut since = started;
        let mut errors = 0;
        loop {
            let reply = match self.admin(CephAdminOp::OsdSafeToDestroy { id }).await {
                Ok(reply) => {
                    errors = 0;
                    reply
                }
                Err(e) if errors < 5 => {
                    errors += 1;
                    tracing::warn!(osd = id, error = %e, "cannot ask whether the OSD is safe to destroy; retrying");
                    tokio::time::sleep(self.host.options().wait_step).await;
                    continue;
                }
                Err(e) => return Err(e),
            };
            if reply.ok {
                return Ok(());
            }
            // 까닭의 첫 수(옮길 PG 수)가 줄면 진행이다. 수가 없는 까닭은 글이 바뀌면 진행으로 본다.
            let pgs = pg_count(&reply.detail);
            let progressed = match (pgs, best) {
                (Some(n), Some(b)) => n < b,
                (Some(_), None) => true,
                (None, _) => reply.detail != last,
            };
            if progressed {
                tracing::info!(osd = id, detail = %reply.detail, "waiting for data to move off the OSD");
                if pgs.is_some() {
                    best = pgs;
                }
                since = tokio::time::Instant::now();
            }
            last = reply.detail;
            if since.elapsed() >= stall || started.elapsed() >= SAFE_TO_DESTROY_LIMIT {
                return Err(format!(
                    "data is not moving off osd.{id} ({last}); check that other OSDs have room and \
                     enough hosts for every pool's copies, then run the removal again"
                ));
            }
            tokio::time::sleep(self.host.options().wait_step).await;
        }
    }

    /// `ceph-osd-replace`(계획 130-2): OSD `id`를 destroy(id 유지)하고 옛 디스크의 LV를 지운 뒤 `device`에 같은 id로 다시
    /// 만든다. 그 id의 OSD가 이미 `device`에 있으면(다시 하기) 빼기를 건너뛰고 켜기만 한다.
    async fn replace_osd(&self, id: u32, device: &str, wipe: bool) -> Result<(), String> {
        self.require_ready()?;
        let fsid = self.spec().fsid;
        let done = self
            .host
            .osd_on_device(id, fsid, device)
            .await
            .map_err(|e| e.to_string())?;
        if !done {
            // 옛 OSD를 빼기 전에 새 디스크를 본다(API 확인 뒤 디스크가 쓰이게 됐으면 옛 OSD를 건드리지 않는다).
            let pool_vgs = crate::ceph::pool_vgs(&self.ctx.cluster, self.me.id)?;
            self.host
                .check_osd_disk(device, wipe, fsid, &pool_vgs)
                .await
                .map_err(|e| e.to_string())?;
            self.remove_osd(id, false, true).await?;
        }
        self.install_daemon().await?;
        self.stage("writing-config").await;
        self.write_daemon_conf(None)?;
        self.host
            .write_bootstrap_osd(&self.spec().keys.bootstrap_osd)
            .await
            .map_err(|e| e.to_string())?;
        self.write_client_conf(&self.status().mons)?;
        self.stage("preparing-osd").await;
        let pool_vgs = crate::ceph::pool_vgs(&self.ctx.cluster, self.me.id)?;
        let made = self
            .host
            .create_osd_as(device, wipe, fsid, &pool_vgs, Some(id))
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(osd = made, device, "Ceph OSD replaced");
        let node = self.me.id;
        update_ceph(&self.ctx.cluster, |s| add_node(&mut s.osd_nodes, node)).await
    }

    /// `ceph-mon-remove`(계획 130-2): 남는 mon으로 정족수가 서는지(`ceph mon ok-to-rm`) 보고 monmap에서 뺀 뒤 Raft `mons`에서
    /// 빼고(에이전트가 모든 노드의 conf를 고친다) 이 노드의 유닛을 멈추고 저장소를 옮긴다.
    async fn remove_mon(&self) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        let name = self.name().to_string();
        let listed = self.status().mons.iter().any(|m| m.node == self.me.id);
        if listed {
            self.stage("checking-quorum").await;
            let ok = self
                .host
                .check(&["mon", "ok-to-rm", &name])
                .await
                .map_err(|e| e.to_string())?;
            if !ok.ok {
                return Err(format!("cannot remove monitor {name}: {}", ok.detail));
            }
            self.stage("removing-monitor").await;
            self.host
                .ceph(&["mon", "remove", &name])
                .await
                .map_err(|e| e.to_string())?;
            let node = self.me.id;
            update_ceph(&self.ctx.cluster, |s| {
                let before = s.mons.len();
                s.mons.retain(|m| m.node != node);
                s.mons.len() != before
            })
            .await?;
        }
        self.stage("stopping-monitor").await;
        self.host
            .remove_monitor(&name)
            .await
            .map_err(|e| e.to_string())?;
        self.drop_admin_keyring()?;
        Ok(())
    }

    /// `ceph-mgr-remove`(계획 130-2): 이 노드의 mgr 유닛을 멈추고 디렉터리를 옮기고 키(`mgr.NAME`)를 지운 뒤 Raft `mgrs`에서
    /// 뺀다.
    async fn remove_mgr(&self) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        let name = self.name().to_string();
        self.stage("stopping-manager").await;
        self.host
            .remove_manager(&name)
            .await
            .map_err(|e| e.to_string())?;
        self.stage("removing-manager").await;
        let entity = format!("mgr.{name}");
        // 없는 키를 지우는 것은 Ceph가 성공으로 답한다.
        self.host
            .ceph(&["auth", "del", &entity])
            .await
            .map_err(|e| e.to_string())?;
        let node = self.me.id;
        update_ceph(&self.ctx.cluster, |s| {
            let before = s.mgrs.len();
            s.mgrs.retain(|n| *n != node);
            s.mgrs.len() != before
        })
        .await?;
        self.drop_admin_keyring()?;
        Ok(())
    }

    fn drop_admin_keyring(&self) -> Result<(), String> {
        drop_admin_keyring(&self.ctx.cluster, self.host, self.me.id)
    }

    /// `ceph-client-install`: 클라이언트 꾸러미만 깐다(클라이언트 설정은 에이전트가 쓴다).
    async fn install_client(&self) -> Result<(), String> {
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        self.stage("installing-packages").await;
        let version = self
            .host
            .ensure_packages(&self.host.options().client_packages)
            .await
            .map_err(|e| self.install_failed(e))?;
        self.check_key_type(&version).await
    }
}

/// 차례 재시작(계획 130-3)
impl Run<'_> {
    /// `ceph-node-restart`: (`upgrade`면 꾸러미를 올린 뒤) 이 노드의 데몬 `daemons`를 차례로 다시 켠다. OSD는 이 노드의 OSD
    /// 모두를 하나씩 켜고 Ceph에서 up이 될 때까지 기다린다.
    async fn node_restart(&self, daemons: &[CephDaemon], upgrade: bool) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        if upgrade {
            self.stage("upgrading-packages").await;
            let mut packages = self.host.options().packages.clone();
            if self.status().mds.contains(&self.me.id) {
                packages.push(orbivisor_driver::ceph::fs::MDS_PACKAGE.into());
            }
            if self.status().rgw.contains(&self.me.id) {
                packages.push(orbivisor_driver::ceph::rgw::RGW_PACKAGE.into());
            }
            let version = self
                .host
                .upgrade_packages(&packages)
                .await
                .map_err(|e| self.install_failed(e))?;
            tracing::info!(release = %version.release(), "Ceph packages upgraded");
        }
        let name = self.name().to_string();
        for daemon in daemons {
            match daemon {
                CephDaemon::Mon => {
                    self.stage("restarting-mon").await;
                    self.host.restart_daemon(*daemon, &name).await
                }
                CephDaemon::Mgr => {
                    self.stage("restarting-mgr").await;
                    self.host.restart_daemon(*daemon, &name).await
                }
                CephDaemon::Mds => {
                    self.stage("restarting-mds").await;
                    let name = orbivisor_types::ceph::mds_name(&name);
                    self.host.restart_daemon(*daemon, &name).await
                }
                CephDaemon::Rgw => {
                    self.restart_rgw().await?;
                    Ok(())
                }
                CephDaemon::Osd => {
                    self.stage("restarting-osds").await;
                    let ids = self
                        .host
                        .local_osd_ids(self.spec().fsid)
                        .await
                        .map_err(|e| e.to_string())?;
                    let mut result = Ok(());
                    for id in ids {
                        result = self.host.restart_daemon(*daemon, &id.to_string()).await;
                        if result.is_err() {
                            break;
                        }
                    }
                    result
                }
            }
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// `ceph-rolling-restart`(mon 노드에서 돈다): mon 노드마다 → mgr 노드마다 → OSD 노드마다 → MDS 노드마다 한 노드씩 다시 켠다. mon 뒤에는
    /// 정족수가 다 설 때까지, OSD 노드 뒤에는 PG가 모두 active+clean이 될 때까지 기다린다. OSD 노드는 그동안 그 CRUSH
    /// 호스트에 `noout`을 건다(유지보수로 Orbivisor가 건 것은 그대로 둔다). 실패하면 그 자리에서 멈춘다 — 다시 하면
    /// 처음부터(이미 켠 노드도 다시) 한다.
    async fn rolling_restart(&self, upgrade: bool) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        let (_, _, health) = self.host.pg_clean().await.map_err(|e| e.to_string())?;
        if health.stops_restart() {
            return Err("Ceph is in HEALTH_ERR; fix it before restarting the daemons".into());
        }
        let (_, nodes) = self
            .ctx
            .cluster
            .list::<NodeSpec>()
            .map_err(|e| e.to_string())?;
        let report = self.host.report(&[]).await.map_err(|e| e.to_string())?;
        let status = self.status();
        let mut mons: Vec<Uuid> = status.mons.iter().map(|m| m.node).collect();
        let mut mgrs = status.mgrs.clone();
        let mut osds = status.osd_nodes.clone();
        mons.sort_unstable();
        mgrs.sort_unstable();
        osds.sort_unstable();
        let steps = mons
            .into_iter()
            .map(|n| (n, CephDaemon::Mon))
            .chain(mgrs.into_iter().map(|n| (n, CephDaemon::Mgr)))
            .chain(osds.into_iter().map(|n| (n, CephDaemon::Osd)));
        let mut upgraded: Vec<Uuid> = Vec::new();
        for (node, daemon) in steps {
            let first = !upgraded.contains(&node);
            if first {
                upgraded.push(node);
            }
            let name = nodes
                .iter()
                .find(|n| n.id == node)
                .map_or_else(|| node.to_string(), |n| n.name.clone());
            tracing::info!(node = %name, ?daemon, "rolling restart");
            if daemon != CephDaemon::Osd {
                self.restart_on(node, &name, daemon, upgrade && first)
                    .await?;
                if daemon == CephDaemon::Mon {
                    self.stage("waiting-for-quorum").await;
                    self.wait_quorum().await?;
                }
                continue;
            }
            // 이 노드의 CRUSH 호스트(이름이 노드 이름과 다를 수 있다)
            let mut hosts: Vec<String> = Vec::new();
            for osd in &report.osds {
                if crate::ceph::osd_node_of(&nodes, &osd.host, osd.addr)
                    .is_some_and(|n| n.id == node)
                    && !hosts.contains(&osd.host)
                {
                    hosts.push(osd.host.clone());
                }
            }
            // 앞 노드(또는 시작 전)의 PG가 다 깨끗해진 뒤에 다음 노드를 멈춘다.
            self.stage("waiting-for-clean").await;
            self.wait_clean().await?;
            self.stage("setting-noout").await;
            for (i, host) in hosts.iter().enumerate() {
                if let Err(e) = self.host.noout_group(host, true).await {
                    // 이미 건 것은 풀고 멈춘다(noout이 남으면 그 호스트가 죽어도 데이터를 다시 채우지 않는다).
                    for done in &hosts[..i] {
                        let _ = self.host.noout_group(done, false).await;
                    }
                    return Err(e.to_string());
                }
            }
            let restarted = self.restart_on(node, &name, daemon, upgrade && first).await;
            // 유지보수로 Orbivisor가 건 noout은 유지보수가 끝날 때 푼다.
            let kept = fresh_noout(&self.ctx.cluster);
            for host in hosts.iter().filter(|h| !kept.contains(h)) {
                if let Err(e) = self.host.noout_group(host, false).await {
                    tracing::warn!(host = %host, error = %e, "cannot clear noout after the restart");
                }
            }
            restarted?;
            self.stage("waiting-for-clean").await;
            self.wait_clean().await?;
        }
        self.restart_mds(&nodes, upgrade, &mut upgraded).await?;
        self.restart_gateways(&nodes, upgrade, &mut upgraded)
            .await?;
        if upgrade {
            let version = self.host.ceph_version().await.map_err(|e| e.to_string())?;
            let release = version.release();
            update_ceph(&self.ctx.cluster, |s| {
                if s.release.as_deref() == Some(release.as_str()) {
                    return false;
                }
                s.release = Some(release.clone());
                true
            })
            .await?;
        }
        tracing::info!(upgrade, "Ceph rolling restart finished");
        Ok(())
    }

    /// 노드 `node`의 데몬 `daemon`을 다시 켠다: 이 노드면 바로, 아니면 그 노드에 `ceph-node-restart` Task를 만들어 끝날 때까지
    /// 기다린다([`NODE_RESTART_LIMIT`]).
    async fn restart_on(
        &self,
        node: Uuid,
        name: &str,
        daemon: CephDaemon,
        upgrade: bool,
    ) -> Result<(), String> {
        if node == self.me.id {
            return self.node_restart(&[daemon], upgrade).await;
        }
        let op = TaskOp::CephNodeRestart {
            daemons: vec![daemon],
            upgrade,
        };
        self.run_on(node, name, op, "restart").await
    }

    /// 다른 노드 `node`(이름 `name`)에 Ceph Task `op`를 만들어 끝날 때까지 기다린다([`NODE_RESTART_LIMIT`]). `what`은 오류 글의 하는
    /// 일이다.
    async fn run_on(&self, node: Uuid, name: &str, op: TaskOp, what: &str) -> Result<(), String> {
        let task = super::create_task(&self.ctx.cluster, op, self.ceph.id, node)
            .await
            .map_err(|e| format!("cannot start the {what} on node {name:?}: {}", e.message))?;
        let deadline = tokio::time::Instant::now() + NODE_RESTART_LIMIT;
        loop {
            let current = self
                .ctx
                .cluster
                .get::<TaskSpec>(task.id)
                .map_err(|e| e.to_string())?;
            match current.map(|t| t.status) {
                Some(s) if s.state == TaskState::Succeeded => return Ok(()),
                Some(s) if s.state == TaskState::Failed => {
                    return Err(format!(
                        "the {what} on node {name:?} failed: {}",
                        s.error.unwrap_or_default()
                    ));
                }
                None => return Err(format!("the {what} task on node {name:?} disappeared")),
                Some(_) if tokio::time::Instant::now() >= deadline => {
                    return Err(format!(
                        "the {what} on node {name:?} did not finish in time (task {})",
                        task.id
                    ));
                }
                Some(_) => tokio::time::sleep(self.host.options().wait_step).await,
            }
        }
    }

    /// monmap의 mon이 모두 정족수에 들 때까지 기다린다(기다림 한도).
    async fn wait_quorum(&self) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + self.host.options().wait_limit;
        loop {
            match self.host.quorum_complete().await {
                Ok(true) => return Ok(()),
                Ok(false) | Err(_) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(self.host.options().wait_step).await;
                }
                Ok(false) => return Err("not every Ceph monitor came back into quorum".into()),
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    /// PG가 모두 active+clean이 될 때까지 기다린다(기다림 한도의 여섯 배).
    async fn wait_clean(&self) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + self.host.options().wait_limit * 6;
        loop {
            let last = match self.host.pg_clean().await {
                Ok((total, clean, _)) if clean >= total => return Ok(()),
                Ok((total, clean, _)) => {
                    format!("{clean} of {total} placement groups active+clean")
                }
                Err(e) => e.to_string(),
            };
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "placement groups did not become active+clean ({last}); check ceph status, then \
                     run the restart again"
                ));
            }
            tokio::time::sleep(self.host.options().wait_step).await;
        }
    }
}

/// 유지보수로 Orbivisor가 noout을 건 CRUSH 호스트(지금 상태)
fn fresh_noout(cluster: &Cluster) -> Vec<String> {
    cluster
        .get_by_name::<CephSpec>(CEPH_NAME)
        .ok()
        .flatten()
        .map(|c| c.status.noout.into_iter().map(|n| n.host).collect())
        .unwrap_or_default()
}
