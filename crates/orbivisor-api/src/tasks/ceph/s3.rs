//! S3 게이트웨이(계획 195)의 Task: 게이트웨이 더하기·빼기, S3 켜기·바꾸기·끄기. 게이트웨이의 키와 인증서의 개인 키는 그 노드에만
//! 있고 로그·Task 오류에 싣지 않는다.

use std::net::Ipv4Addr;

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_driver::ceph::rgw::{RGW_PACKAGE, S3Found, S3Plan};
use orbivisor_driver::on_link;
use orbivisor_types::ceph::{CEPH_NAME, CephCluster, CephDaemon, CephPoolPolicy, CephSpec};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::s3::{CephS3, parse_address, rgw_name};
use orbivisor_types::task::TaskOp;
use orbivisor_types::vip::VipHolderSpec;
use uuid::Uuid;

use super::keys::update_spec;
use super::{Run, add_node, update_ceph};
use crate::s3_agent::S3Gateway;

fn ips(s3: &CephS3) -> Vec<Ipv4Addr> {
    let parsed = s3.addresses.iter().map(|a| parse_address(a));
    parsed.filter_map(|a| Some(a.ok()?.0)).collect()
}

impl Run<'_> {
    fn gateway(&self) -> Result<&S3Gateway, String> {
        let gateway = self.ctx.config.s3.as_deref();
        gateway.ok_or_else(|| "this node cannot run the S3 gateway".into())
    }

    /// 지금의 `Ceph` 리소스. 켜기 Task는 도중에 설정과 `rgw`를 바꾼다.
    fn now(&self) -> Result<CephCluster, String> {
        self.ctx
            .cluster
            .get_by_name::<CephSpec>(CEPH_NAME)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "no Ceph cluster is set up".into())
    }

    fn enabled(&self) -> Result<CephS3, String> {
        let s3 = self.now()?.spec.s3;
        s3.ok_or_else(|| "S3 is not enabled".into())
    }

    /// `ceph-rgw-add`: 이 노드에 게이트웨이를 더하고 답할 때까지 기다린다. 이미 있으면 지금 설정에 맞춘다(설정 바꾸기가 쓴다).
    /// mon·mgr이 아닌 노드의 admin 키링은 Task가 끝난 뒤 [`finished`](super::finished)가 지운다.
    pub(super) async fn add_rgw(&self) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        let s3 = self.enabled()?;
        let gateway = self.gateway()?;
        let mut packages = self.host.options().packages.clone();
        packages.push(RGW_PACKAGE.into());
        self.install(&packages).await?;
        self.open_s3_port(&s3).await?;
        self.stage("writing-config").await;
        self.write_daemon_conf(None)?;
        self.write_admin_keyring()?;
        // 인증서보다 먼저 적는다: CA 키가 잠겼으면 `CertKeeper`가 이것을 보고 서명을 요청한다.
        let node = self.me.id;
        update_ceph(&self.ctx.cluster, |s| add_node(&mut s.rgw, node)).await?;
        self.stage("creating-gateway").await;
        gateway.write_cert(&s3).await?;
        let name = rgw_name(self.name());
        let changed = self.host.rgw_changed(&name, &s3).await;
        // 다시 답할 때까지 S3 주소를 쥐지 않는다.
        let _drain = if changed.map_err(|e| e.to_string())? {
            let drain = self.drain(gateway).await?;
            let stopped = self.host.stop_rgw(&name).await;
            stopped.map_err(|e| e.to_string())?;
            Some(drain)
        } else {
            None
        };
        let created = self.host.create_rgw(&name, &s3).await;
        created.map_err(|e| e.to_string())?;
        self.stage("waiting-for-gateway").await;
        gateway.wait_answers(s3.port).await
    }

    async fn drain<'g>(
        &self,
        gateway: &'g S3Gateway,
    ) -> Result<crate::s3_agent::Drain<'g>, String> {
        self.stage("moving-s3-addresses").await;
        let limit = self.host.options().wait_limit;
        gateway.health().drain(limit).await
    }

    /// S3 주소가 붙을 인터페이스의 영역에 포트를 연다. S3 주소가 없으면 public 망의 주소다.
    async fn open_s3_port(&self, s3: &CephS3) -> Result<(), String> {
        let port = format!("{}/tcp", s3.port);
        let addresses = ips(s3);
        if addresses.is_empty() {
            return self.open_firewall(&[&port]).await;
        }
        self.stage("opening-firewall").await;
        let mine = self.host.addresses().await.map_err(|e| e.to_string())?;
        let mut found = false;
        for ip in &addresses {
            let Some((_, own)) = on_link(&mine, *ip, &addresses) else {
                tracing::warn!(address = %ip, "this node has no interface in the subnet of an S3 address");
                continue;
            };
            found = true;
            let opened = self.host.open_firewall(&[&port], own.into()).await;
            opened.map_err(|e| e.to_string())?;
        }
        if !found {
            return Err(format!(
                "node {:?} has no address in the subnet of any S3 address, so it cannot serve them",
                self.name()
            ));
        }
        Ok(())
    }

    /// `ceph-rgw-remove`: S3 주소를 떼고 이 노드의 게이트웨이를 뺀다. 버킷이 있으면 마지막 게이트웨이는 남긴다.
    pub(super) async fn remove_rgw(&self) -> Result<(), String> {
        self.require_ready()?;
        self.check().await?;
        let gateway = self.gateway()?;
        self.write_admin_keyring()?;
        let node = self.me.id;
        if self.now()?.status.rgw == [node] {
            self.refuse_buckets().await?;
        }
        let _drain = self.drain(gateway).await?;
        self.stage("removing-gateway").await;
        gateway.remove().await?;
        update_ceph(&self.ctx.cluster, |s| {
            let before = s.rgw.len();
            s.rgw.retain(|n| *n != node);
            s.rgw_down.retain(|n| *n != node);
            s.rgw.len() != before
        })
        .await?;
        gateway.forget()
    }

    async fn refuse_buckets(&self) -> Result<(), String> {
        let buckets = self.host.s3_buckets().await.map_err(|e| e.to_string())?;
        if buckets.is_empty() {
            return Ok(());
        }
        Err(format!(
            "there are still {} S3 buckets; delete them first",
            buckets.len()
        ))
    }

    /// 노드 `node`에서 게이트웨이 Task `op`를 한다.
    async fn on_gateway(&self, node: Uuid, op: TaskOp) -> Result<(), String> {
        let add = op == TaskOp::CephRgwAdd;
        if node == self.me.id {
            return match add {
                true => self.add_rgw().await,
                false => self.remove_rgw().await,
            };
        }
        let found = self.ctx.cluster.get::<NodeSpec>(node);
        let name = found
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("node {node} does not exist"))?
            .name;
        let what = match add {
            true => "S3 gateway setup",
            false => "S3 gateway removal",
        };
        self.run_on(node, &name, op, what).await
    }

    /// `ceph-s3-enable`: 설정을 적고 RBD 키의 권한을 좁힌 뒤 객체 풀과 zone을 만들고 노드마다 게이트웨이를 더한다. 어디서 멈췄든 다시
    /// 하면 이어서 한다.
    pub(super) async fn enable_s3(
        &self,
        s3: &CephS3,
        size: u8,
        policy: &CephPoolPolicy,
        nodes: &[Uuid],
    ) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        s3.validate().map_err(|e| e.to_string())?;
        if self.spec().keys.client_next.is_some() {
            return Err("a Ceph client key rotation has not finished; run it again first".into());
        }
        if let S3Found::Foreign(what) = self.host.check_s3().await.map_err(|e| e.to_string())? {
            return Err(format!(
                "{what} was not made by Orbivisor; it is left as it is"
            ));
        }
        let cluster = &self.ctx.cluster;
        // 권한을 좁히기 전에 적는다: 좁힌 뒤에 만드는 RBD 풀은 이것을 보고 권한에 더한다.
        self.write_s3(Some(s3)).await?;
        self.narrow_rbd_keys(None).await?;
        self.count_wide().await?;

        self.stage("creating-pool").await;
        let plan = S3Plan {
            size,
            osd_hosts: self.osd_hosts().await?,
            policy: policy.clone(),
        };
        let made = self.host.create_s3_pools(&plan).await;
        made.map_err(|e| e.to_string())?;
        self.stage("creating-zone").await;
        let zone = self.host.create_s3_zone().await;
        zone.map_err(|e| e.to_string())?;

        // 모두 먼저 적는다: CA 키가 잠겼으면 관리자가 모든 노드의 인증서를 한 번에 서명한다.
        update_ceph(cluster, |s| {
            nodes
                .iter()
                .fold(false, |changed, n| add_node(&mut s.rgw, *n) | changed)
        })
        .await?;
        for node in nodes {
            self.on_gateway(*node, TaskOp::CephRgwAdd).await?;
        }
        Ok(())
    }

    async fn write_s3(&self, s3: Option<&CephS3>) -> Result<(), String> {
        let written = update_spec(&self.ctx.cluster, |spec| {
            let changed = spec.s3.as_ref() != s3;
            spec.s3 = s3.cloned();
            Ok(changed)
        });
        written.await.map(drop)
    }

    /// `ceph-s3-set`: 설정을 바꾸고 게이트웨이를 한 노드씩 맞춘다.
    pub(super) async fn set_s3(&self, s3: &CephS3) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        s3.validate().map_err(|e| e.to_string())?;
        self.enabled()?;
        self.write_s3(Some(s3)).await?;
        for node in self.now()?.status.rgw {
            self.on_gateway(node, TaskOp::CephRgwAdd).await?;
        }
        self.drop_holders(s3).await
    }

    /// `s3`에 없는 옛 S3 주소의 주인을 지운다. 노드는 설정에서 빠진 주소를 이미 뗐다.
    async fn drop_holders(&self, s3: &CephS3) -> Result<(), String> {
        let old = self.spec().s3.as_ref().map(ips).unwrap_or_default();
        let kept = ips(s3);
        self.delete_holders(old.into_iter().filter(|ip| !kept.contains(ip)))
            .await
    }

    async fn delete_holders(&self, ips: impl Iterator<Item = Ipv4Addr>) -> Result<(), String> {
        let cluster = &self.ctx.cluster;
        for ip in ips {
            let holder = cluster.get_by_name::<VipHolderSpec>(&ip.to_string());
            let Some(holder) = holder.map_err(|e| e.to_string())? else {
                continue;
            };
            match cluster.delete::<VipHolderSpec>(holder.id, None).await {
                Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }

    /// `ceph-s3-disable`: 버킷이 없으면 게이트웨이를 모두 빼고 zone과 풀을 지운다. CephFS도 없으면 RBD 키의 권한을 되돌린다.
    pub(super) async fn disable_s3(&self) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        self.host.check_platform().map_err(|e| e.to_string())?;
        self.refuse_buckets().await?;
        for node in self.now()?.status.rgw {
            self.on_gateway(node, TaskOp::CephRgwRemove).await?;
        }
        // 게이트웨이가 모두 멈춘 뒤 버킷을 다시 본다.
        self.stage("deleting-pools").await;
        self.host.delete_s3().await.map_err(|e| e.to_string())?;
        self.write_s3(None).await?;
        let ceph = self.now()?;
        if !ceph.narrows_rbd() {
            // 이제 새 RBD 풀은 권한에 더해지지 않는다.
            self.stage("restoring-keys").await;
            let entities = crate::ceph_fs::rbd_entities(&ceph.spec.keys);
            let widened = self.host.widen_rbd_clients(&entities).await;
            widened.map_err(|e| e.to_string())?;
        }
        update_ceph(&self.ctx.cluster, move |s| {
            let wide = s.fs.is_none() && !s.wide.is_empty();
            if wide {
                s.wide.clear();
            }
            wide
        })
        .await?;
        let old = self.spec().s3.as_ref().map(ips).unwrap_or_default();
        self.delete_holders(old.into_iter()).await
    }

    /// 이 노드의 게이트웨이를 다시 켠다. S3 주소는 답할 때까지 다른 노드가 쥔다.
    pub(super) async fn restart_rgw(&self) -> Result<(), String> {
        let name = rgw_name(self.name());
        // 켜기 Task가 도중에 멈췄으면 `rgw`에 있어도 아직 만들지 않았다.
        if !self.host.has_rgw(&name) {
            return Ok(());
        }
        let port = self.enabled()?.port;
        let gateway = self.gateway()?;
        let _drain = self.drain(gateway).await?;
        self.stage("restarting-gateway").await;
        let restarted = self.host.restart_daemon(CephDaemon::Rgw, &name).await;
        restarted.map_err(|e| e.to_string())?;
        gateway.wait_answers(port).await
    }

    /// 차례 재시작의 끝: 게이트웨이를 한 노드씩 다시 켠다.
    pub(super) async fn restart_gateways(
        &self,
        nodes: &[Node],
        upgrade: bool,
        upgraded: &mut Vec<Uuid>,
    ) -> Result<(), String> {
        let rgw = &self.status().rgw;
        for node in nodes.iter().filter(|n| rgw.contains(&n.id)) {
            let first = add_node(upgraded, node.id);
            tracing::info!(node = %node.name, "rolling restart of an S3 gateway");
            self.restart_on(node.id, &node.name, CephDaemon::Rgw, upgrade && first)
                .await?;
        }
        Ok(())
    }
}
