//! S3 게이트웨이(계획 195)의 Task: 게이트웨이 더하기·빼기, S3 켜기·바꾸기·끄기. 게이트웨이의 키와 인증서의 개인 키는 그 노드에만
//! 있고 로그·Task 오류에 싣지 않는다.

use std::net::{IpAddr, Ipv4Addr};

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_driver::ceph::rgw::{RGW_PACKAGE, S3Found, S3Plan};
use orbivisor_driver::on_link;
use orbivisor_types::ceph::{
    CEPH_NAME, CephCluster, CephDaemon, CephPoolPolicy, CephSpec, mon_addr,
};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::s3::{CephS3, parse_address, rgw_name};
use orbivisor_types::task::TaskOp;
use orbivisor_types::vip::VipHolderSpec;
use uuid::Uuid;

use super::keys::update_spec;
use super::{Run, add_node, update_ceph};
use crate::s3_agent::{OpenPort, S3Gateway};
use crate::vip::S3_HOLDER_LABEL;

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
        // 쓰던 게이트웨이를 멈추기 전에 본다. 옮기지 못한 노드는 옛 포트로 계속 답한다.
        if gateway.applied_port() != Some(s3.port) {
            let taken = self.host.port_taken(s3.port).await;
            if taken.map_err(|e| e.to_string())? {
                return Err(format!(
                    "port {} is already in use on node {:?}; choose another port for S3 or stop what uses it",
                    s3.port,
                    self.name()
                ));
            }
        }
        let mut packages = self.host.options().packages.clone();
        packages.push(RGW_PACKAGE.into());
        self.install(&packages).await?;
        let open = self.open_s3_port(&s3, gateway).await?;
        self.stage("writing-config").await;
        self.write_daemon_conf(None)?;
        self.write_admin_keyring()?;
        // 인증서보다 먼저 적는다: CA 키가 잠겼으면 `CertKeeper`가 이것을 보고 서명을 요청한다.
        let node = self.me.id;
        update_ceph(&self.ctx.cluster, |s| add_node(&mut s.rgw, node)).await?;
        self.stage("creating-gateway").await;
        gateway.obtain_cert(&s3).await?;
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
        // 켜기 전에 적는다: 켠 뒤에 끊기면 다시 할 때 우리 게이트웨이가 듣는 포트를 남의 것으로 본다.
        gateway.apply_port(s3.port)?;
        let created = self.host.create_rgw(&name, &s3).await;
        created.map_err(|e| e.to_string())?;
        self.stage("waiting-for-gateway").await;
        gateway.wait_answers(s3.port).await?;
        self.close_ports(gateway, &open).await
    }

    async fn drain<'g>(
        &self,
        gateway: &'g S3Gateway,
    ) -> Result<crate::s3_agent::Drain<'g>, String> {
        self.stage("moving-s3-addresses").await;
        let limit = self.host.options().wait_limit;
        gateway.health().drain(limit).await
    }

    /// S3 주소가 붙을 인터페이스의 영역에 포트를 열고, 이 설정에 필요한 (영역, 포트)를 돌려준다. S3 주소가 없으면 public 망의
    /// 주소다. 새로 연 것은 적어 두어 [`close_ports`](Self::close_ports)가 닫는다.
    async fn open_s3_port(
        &self,
        s3: &CephS3,
        gateway: &S3Gateway,
    ) -> Result<Vec<OpenPort>, String> {
        self.stage("opening-firewall").await;
        let port = format!("{}/tcp", s3.port);
        let addresses = ips(s3);
        let mut own: Vec<IpAddr> = Vec::new();
        if addresses.is_empty() {
            own.extend(mon_addr(&self.me, &self.spec().public_network));
            if own.is_empty() {
                tracing::warn!(
                    "this node has no address in the Ceph public network; not opening the firewall"
                );
            }
        } else {
            let mine = self.host.addresses().await.map_err(|e| e.to_string())?;
            for ip in &addresses {
                match on_link(&mine, *ip, &addresses) {
                    Some((_, ip)) => own.push(ip.into()),
                    None => {
                        tracing::warn!(address = %ip, "this node has no interface in the subnet of an S3 address")
                    }
                }
            }
            if own.is_empty() {
                return Err(format!(
                    "node {:?} has no address in the subnet of any S3 address, so it cannot serve them",
                    self.name()
                ));
            }
        }
        let mut open = Vec::new();
        for ip in own {
            let zone = self.host.open_zone(&[&port], ip).await;
            let Some((zone, new)) = zone.map_err(|e| e.to_string())? else {
                continue;
            };
            let this = OpenPort {
                zone,
                port: port.clone(),
            };
            if !new.is_empty() {
                gateway.opened(&this)?;
            }
            open.push(this);
        }
        Ok(open)
    }

    /// 이 노드에 S3가 연 포트 가운데 `keep`에 없는 것을 닫는다. 게이트웨이는 모든 인터페이스에서 들으므로, 열어 두면 S3 주소를 옮긴 뒤에도
    /// 옛 망에서 닿는다. 관리자가 연 것은 적혀 있지 않아 그대로 둔다.
    async fn close_ports(&self, gateway: &S3Gateway, keep: &[OpenPort]) -> Result<(), String> {
        for old in gateway.open_ports() {
            if keep.contains(&old) {
                continue;
            }
            let closed = self.host.close_port(&old.zone, &old.port).await;
            closed.map_err(|e| e.to_string())?;
            gateway.closed(&old)?;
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
        // 만든 적이 없는 게이트웨이로는 버킷이 생기지 않는다(꾸러미를 받지 못한 노드에는 `ceph` 명령도 없을 수 있다).
        if self.now()?.status.rgw == [node] && self.host.has_rgw(&rgw_name(self.name())) {
            self.refuse_buckets().await?;
        }
        let _drain = self.drain(gateway).await?;
        self.stage("removing-gateway").await;
        gateway.remove().await?;
        self.close_ports(gateway, &[]).await?;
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
        // 앞의 켜기가 적기만 하고 만들지 못한 노드도 있다. 이미 답하는 게이트웨이는 그대로다.
        for node in self.now()?.status.rgw {
            self.on_gateway(node, TaskOp::CephRgwAdd).await?;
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

    /// `ceph-s3-set`: 설정을 바꾸고 게이트웨이를 한 노드씩 맞춘다. 첫 노드에서 막히면 옛 설정으로 되돌린다: 적힌 설정이 클라이언트에게
    /// 알려 주는 주소라서, 아무 게이트웨이도 옮기지 않았는데 새 설정이 남으면 없는 주소를 알려 준다. 뒤의 노드에서 막히면 다시 하면
    /// 이어진다.
    pub(super) async fn set_s3(&self, s3: &CephS3) -> Result<(), String> {
        self.require_ready()?;
        self.stage("checking").await;
        s3.validate().map_err(|e| e.to_string())?;
        let old = self.enabled()?;
        self.write_s3(Some(s3)).await?;
        for (i, node) in self.now()?.status.rgw.into_iter().enumerate() {
            let Err(e) = self.on_gateway(node, TaskOp::CephRgwAdd).await else {
                continue;
            };
            if i == 0 && old != *s3 {
                self.write_s3(Some(&old)).await?;
                // 멈춘 뒤에 막혔을 수 있다. 이미 옛 설정대로면 아무것도 바꾸지 않는다.
                if let Err(e) = self.on_gateway(node, TaskOp::CephRgwAdd).await {
                    tracing::warn!(error = %e, "cannot put the S3 gateway back");
                }
            }
            return Err(e);
        }
        self.drop_holders(&ips(s3)).await
    }

    /// S3 주소의 주인 가운데 `kept`에 없는 것을 지운다. 노드는 설정에서 빠진 주소를 이미 뗐다. 표시로 찾으므로 앞의 Task가 도중에
    /// 끊겨 남긴 것도 지운다.
    async fn drop_holders(&self, kept: &[Ipv4Addr]) -> Result<(), String> {
        let cluster = &self.ctx.cluster;
        let kept: Vec<String> = kept.iter().map(|ip| ip.to_string()).collect();
        let (_, holders) = cluster.list::<VipHolderSpec>().map_err(|e| e.to_string())?;
        let s3 = holders
            .into_iter()
            .filter(|h| h.labels.contains_key(S3_HOLDER_LABEL) && !kept.contains(&h.name));
        for holder in s3 {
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
        // `s3`를 지우면 다시 끌 수 없다(404). 끊기면 남는 일을 먼저 한다: 좁은 키로는 새 RBD 풀에 닿지 못한다.
        self.drop_holders(&[]).await?;
        self.restore_rbd_keys().await?;
        self.write_s3(None).await?;
        // 그사이 에이전트가 다시 좁혔을 수 있다. 이제는 좁히지 않는다.
        self.restore_rbd_keys().await?;
        update_ceph(&self.ctx.cluster, move |s| {
            let wide = s.fs.is_none() && !s.wide.is_empty();
            if wide {
                s.wide.clear();
            }
            wide
        })
        .await
    }

    /// CephFS가 없으면 RBD 키의 권한을 S3를 켜기 전으로 되돌린다.
    async fn restore_rbd_keys(&self) -> Result<(), String> {
        let ceph = self.now()?;
        if ceph.status.fs.is_some() {
            return Ok(());
        }
        self.stage("restoring-keys").await;
        let entities = crate::ceph_fs::rbd_entities(&ceph.spec.keys);
        let widened = self.host.widen_rbd_clients(&entities).await;
        widened.map_err(|e| e.to_string())
    }

    /// 이 노드의 게이트웨이를 다시 켠다. S3 주소는 답할 때까지 다른 노드가 쥔다.
    pub(super) async fn restart_rgw(&self) -> Result<(), String> {
        let name = rgw_name(self.name());
        // 켜기 Task가 도중에 멈췄으면 `rgw`에 있어도 아직 만들지 않았다.
        if !self.host.has_rgw(&name) {
            return Ok(());
        }
        let gateway = self.gateway()?;
        let port = gateway.port(&self.enabled()?);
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
