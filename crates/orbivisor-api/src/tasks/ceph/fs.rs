//! CephFS(계획 194)의 Task: MDS 더하기·빼기, 파일 시스템 만들기와 등록, RBD 클라이언트 키의 권한 좁히기. 마운트 키는 Raft
//! (`CephKeys.fs`)에만 적고 로그·Task 오류에 싣지 않는다.

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_driver::ceph::fs::{FsPlan, MDS_PACKAGE};
use orbivisor_driver::ceph::{FIREWALL_DAEMONS, parse_osd_tree};
use orbivisor_types::ceph::{
    CEPH_NAME, CephDaemon, CephFsKeys, CephPoolPolicy, CephSpec, CephWideVm, mds_name,
};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::StoragePoolSpec;
use orbivisor_types::task::TaskOp;
use uuid::Uuid;

use super::keys::update_keys;
use super::{Run, add_node, update_ceph};
use crate::resources::check_name;

impl Run<'_> {
    /// `ceph-mds-add`: 이 노드에 MDS를 더한다. 파일 시스템이 없으면 standby로 기다린다. mon·mgr이 아닌 노드의 admin 키링은 Task가
    /// 끝난 뒤 [`finished`](super::finished)가 지운다.
    pub(super) async fn add_mds(&self) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        let mut packages = self.host.options().packages.clone();
        packages.push(MDS_PACKAGE.into());
        self.install(&packages).await?;
        self.open_firewall(&[FIREWALL_DAEMONS]).await?;
        self.stage("writing-config").await;
        self.write_daemon_conf(None)?;
        self.stage("creating-metadata-server").await;
        self.write_admin_keyring()?;
        self.host
            .create_mds(&mds_name(self.name()), self.spec().fsid)
            .await
            .map_err(|e| e.to_string())?;
        let node = self.me.id;
        update_ceph(&self.ctx.cluster, |s| add_node(&mut s.mds, node)).await
    }

    /// `ceph-mds-remove`: 이 노드의 MDS 유닛을 멈추고 디렉터리를 옮기고 키를 지운 뒤 Raft `mds`에서 뺀다. active였으면 standby가
    /// 이어받는다. 이어받을 것이 없다고 Ceph가 답하면 멈추지 않는다.
    pub(super) async fn remove_mds(&self) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        self.stage("removing-metadata-server").await;
        let name = mds_name(self.name());
        self.write_admin_keyring()?;
        // 등록된 다른 MDS가 살아 있지 않을 수 있다.
        let check = self
            .host
            .check(&["mds", "ok-to-stop", &name])
            .await
            .map_err(|e| e.to_string())?;
        if !check.ok {
            return Err(format!(
                "Ceph refuses to stop the metadata server {name}: {}; start or add another one first",
                check.detail.trim()
            ));
        }
        self.host
            .remove_mds(&name)
            .await
            .map_err(|e| e.to_string())?;
        let node = self.me.id;
        update_ceph(&self.ctx.cluster, |s| {
            let before = s.mds.len();
            s.mds.retain(|n| *n != node);
            s.mds.len() != before
        })
        .await
    }

    /// `ceph-fs-create`: MDS를 더하고(노드 `mds`), RBD 키의 권한을 좁히고, 파일 시스템과 마운트 키를 만들어 스토리지 풀 `name`으로
    /// 등록한다. 어디서 멈췄든 다시 하면 이어서 한다.
    pub(super) async fn create_fs(
        &self,
        name: &str,
        size: u8,
        policy: &CephPoolPolicy,
        mds: &[Uuid],
    ) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        check_name(name).map_err(|e| e.message)?;
        let cluster = &self.ctx.cluster;
        let registered = cluster
            .get_by_name::<StoragePoolSpec>(name)
            .map_err(|e| e.to_string())?
            .is_some();
        if registered {
            return Err(format!("storage pool {name:?} already exists"));
        }
        if self.spec().keys.client_next.is_some() {
            return Err("a Ceph client key rotation has not finished; run it again first".into());
        }
        if self.spec().keys.fs.is_some() && self.status().fs.as_deref() != Some(name) {
            return Err("the Ceph cluster already has another file system".into());
        }
        // 앞 Task가 파일 시스템까지 만들고 멈췄으면 그 이름으로 이어서 해야 한다(둘째 파일 시스템은 MDS를 나눠 쓴다).
        if let Some(before) = self.status().fs.as_deref().filter(|fs| *fs != name)
            && self
                .host
                .check_fs(before)
                .await
                .map_err(|e| e.to_string())?
                .0
        {
            return Err(format!(
                "the file system {before:?} was made but not finished; create it again with that name"
            ));
        }
        // 남의 풀이나 파일 시스템과 이름이 겹치면 아무것도 바꾸기 전에 멈춘다.
        self.host.check_fs(name).await.map_err(|e| e.to_string())?;

        self.stage("adding-metadata-servers").await;
        for id in mds.iter().filter(|id| !self.status().mds.contains(id)) {
            if *id == self.me.id {
                self.add_mds().await?;
                continue;
            }
            let node = cluster
                .get::<NodeSpec>(*id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("node {id} does not exist"))?;
            self.run_on(*id, &node.name, TaskOp::CephMdsAdd, "metadata server setup")
                .await?;
        }

        // 권한을 좁히기 전에 적는다: 좁힌 뒤에 만드는 RBD 풀은 이것을 보고 권한에 더한다.
        update_ceph(cluster, |s| {
            if s.fs.as_deref() == Some(name) {
                return false;
            }
            s.fs = Some(name.to_string());
            true
        })
        .await?;
        self.narrow_rbd_keys(None).await?;
        // 다 만든 파일 시스템을 다시 등록할 때는 이미 센 뒤다.
        if self.spec().keys.fs.is_none() {
            let wide = self.wide_qemus().await?;
            update_ceph(cluster, move |s| {
                let changed = s.wide != wide;
                s.wide.clone_from(&wide);
                changed
            })
            .await?;
        }

        self.stage("creating-file-system").await;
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
        self.host
            .create_fs(&FsPlan {
                name: name.to_string(),
                size,
                osd_hosts: hosts.len() as u32,
                policy: policy.clone(),
            })
            .await
            .map_err(|e| e.to_string())?;

        self.stage("adding-key").await;
        let keys = update_keys(cluster, |k| {
            if k.fs.is_some() {
                return Ok(false);
            }
            k.fs = Some(CephFsKeys {
                key: crate::ceph::new_key_like(&k.client),
                ..Default::default()
            });
            Ok(true)
        })
        .await?;
        let key = keys.fs.as_ref().map_or("", |f| f.key.as_str());
        self.host
            .import_fs_key(keys.client_gen, name, key)
            .await
            .map_err(|e| e.to_string())?;

        self.stage("registering-pool").await;
        let conf = crate::ceph::stored_conf(cluster, &self.host.client_conf());
        let spec = crate::ceph_fs::pool_spec(name, keys.client_gen, conf);
        match cluster.create(&Resource::new(name, spec)).await {
            Ok(_) => Ok(()),
            Err(ClusterError::Rejected(Rejection::NameTaken { .. })) => Err(format!(
                "storage pool {name:?} already exists; the Ceph file system {name} was created"
            )),
            Err(e) => Err(e.to_string()),
        }
    }

    /// RBD 키의 권한을 좁힌 뒤에 부른다: 관리 RBD 풀에 붙어 있어 좁히기 전의 권한을 쥐었을 수 있는 QEMU들. 그 사이에 켜진 VM이
    /// 섞여도 옮기라고 알릴 뿐이고, 앞에 세면 빠뜨린다. 처음 볼 때 켜는 중이거나 옮기는 중이던 것은 노드와 켠 때를 적을 때까지
    /// 기다린다(기다림 한도). 넘으면 옮기기는 실패로 하고, 켜기는 되풀이해 실패하는 VM으로 보고 넘어간다.
    async fn wide_qemus(&self) -> Result<Vec<CephWideVm>, String> {
        let cluster = &self.ctx.cluster;
        let options = self.host.options();
        let deadline = tokio::time::Instant::now() + options.wait_limit;
        cluster
            .read_index(options.wait_limit)
            .await
            .map_err(|e| e.to_string())?;
        let pools = crate::ceph::managed_rbd_pools(cluster, self.host)?;
        let pools: Vec<String> = pools.into_iter().map(|(name, _)| name).collect();
        let read = || crate::ceph_fs::rbd_qemus(cluster, &pools).map_err(|e| e.to_string());
        let first = read()?;
        loop {
            let now = read()?;
            let moving = first
                .moving
                .iter()
                .find(|(id, _)| now.moving.contains_key(id));
            if moving.is_none() && first.starting.is_disjoint(&now.starting) {
                return Ok(now.on);
            }
            if tokio::time::Instant::now() >= deadline {
                return match moving {
                    Some((_, what)) => Err(format!(
                        "{what} is still moving; create the file system again when it is done"
                    )),
                    None => Ok(now.on),
                };
            }
            tokio::time::sleep(options.wait_step).await;
        }
    }

    /// 파일 시스템이나 S3가 있거나 만드는 중이면 RBD 클라이언트 키(지금·옛 세대)의 권한을 풀마다로 좁힌다. `extra`는 아직 등록하지
    /// 않은 새 풀이다. 둘 다 없으면 아무것도 하지 않는다.
    pub(super) async fn narrow_rbd_keys(&self, extra: Option<&str>) -> Result<(), String> {
        let ceph = self
            .ctx
            .cluster
            .get_by_name::<CephSpec>(CEPH_NAME)
            .map_err(|e| e.to_string())?
            .ok_or("no Ceph cluster is set up")?;
        let fs = ceph.status.fs.as_deref();
        if fs.is_none() && ceph.spec.s3.is_none() {
            return Ok(());
        }
        self.stage("narrowing-keys").await;
        let mut registered = self.registered_rbd()?;
        registered.extend(extra.map(str::to_string));
        let entities = crate::ceph_fs::rbd_entities(&ceph.spec.keys);
        let narrow = async {
            let caps = self.host.rbd_client_caps(&registered, fs).await?;
            self.host.narrow_rbd_clients(&entities, &caps).await
        };
        narrow
            .await
            .map_err(|e| format!("cannot narrow the RBD client key to its pools: {e}"))
    }

    /// Orbivisor에 등록된 관리 RBD 풀의 Ceph 풀 이름
    pub(super) fn registered_rbd(&self) -> Result<Vec<String>, String> {
        let pools = crate::ceph::managed_rbd_pools(&self.ctx.cluster, self.host)?;
        Ok(pools.into_iter().map(|(_, ceph)| ceph).collect())
    }

    /// 차례 재시작의 끝: MDS 노드를 standby부터 한 노드씩 다시 켜고, 켤 때마다 MDS 수가 돌아오기를 기다린다. active는 맨 뒤라 파일
    /// 시스템은 한 번만 넘어간다. 파일 시스템이 없으면 기다리지 않는다.
    pub(super) async fn restart_mds(
        &self,
        nodes: &[Node],
        upgrade: bool,
        upgraded: &mut Vec<Uuid>,
    ) -> Result<(), String> {
        let status = self.status();
        let fs = status
            .fs
            .as_deref()
            .filter(|_| self.spec().keys.fs.is_some());
        let mut mds: Vec<(String, Uuid)> = status
            .mds
            .iter()
            .filter_map(|id| nodes.iter().find(|n| n.id == *id))
            .map(|n| (n.name.clone(), n.id))
            .collect();
        mds.sort();
        let mut running = 1;
        if let Some(fs) = fs.filter(|_| !mds.is_empty()) {
            let report = self.host.fs_status(fs).await.map_err(|e| e.to_string())?;
            let report = report.unwrap_or_default();
            running += report.standby.len();
            mds.sort_by_key(|(name, _)| report.active.as_deref() == Some(&mds_name(name)));
        }
        for (name, node) in mds {
            let first = !upgraded.contains(&node);
            if first {
                upgraded.push(node);
            }
            tracing::info!(node = %name, "rolling restart of a metadata server");
            self.restart_on(node, &name, CephDaemon::Mds, upgrade && first)
                .await?;
            if let Some(fs) = fs {
                self.stage("waiting-for-metadata-servers").await;
                self.host
                    .wait_mds(fs, running)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}
