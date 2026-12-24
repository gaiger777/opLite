//! 강제 차단 방법 `pdu`(계획 154): 노드에 전원을 주는 콘센트를 **모두** 끄고, 모두 꺼진 것을 읽어 확인한다.
//!
//! "꺼짐"은 곧 다른 노드가 VM을 켜거나 단독 투표 노드가 되어도 된다는 뜻이라, 조금이라도 의심스러우면 꺼짐이라 하지 않는다:
//! 콘센트가 노드의 매핑과 똑같지 않거나, 매핑 확인(`pdu_check`)이 어긋났거나, PDU 하나라도 읽지 못하면 오류다. 끄기 전에도 PDU를 모두
//! 읽어 본다(닿지 않는 PDU가 있으면 다른 쪽 전원만 끊어 놓지 않게). 켜고 끈 시도는 모두 감사 `pdu.outlet`에 남긴다.

use std::sync::Arc;
use std::time::Instant;

use futures_util::future::try_join_all;
use orbivisor_cluster::Cluster;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::fence::{PduFence, Power};
use orbivisor_types::node::Node;
use orbivisor_types::node_hardware::NodeHardwareSpec;
use orbivisor_types::pdu::{Pdu, PduSpec};
use uuid::Uuid;

use super::{OutletReading, PduMemory, READ_TIMEOUT};
use crate::audit::{AuditLog, system_entry};

/// 꺼진 콘센트가 재는 W의 상한(계량 잡음). 넘으면 꺼짐으로 보지 않는다.
const OFF_MAX_W: f64 = 5.0;

/// 방법 `pdu`의 실행기. 자물쇠(`memory`)는 폴러·시험·깨우기와 같은 것이다.
pub struct PduFencer {
    pub cluster: Arc<Cluster>,
    pub memory: Arc<PduMemory>,
    pub audit: Arc<AuditLog>,
}

/// 끌 콘센트를 PDU별로(PDU id 차례). 방법의 콘센트가 노드의 매핑과 똑같고 PDU마다 쓰기 계정이 있어야 한다.
pub fn targets(
    cluster: &Cluster,
    node: Uuid,
    fence: &PduFence,
) -> Result<Vec<(Pdu, Vec<String>)>, String> {
    let mapped = cluster
        .get::<NodeHardwareSpec>(node)
        .map_err(|e| e.to_string())?
        .and_then(|h| h.spec.power)
        .map(|p| p.outlets)
        .unwrap_or_default();
    if mapped.is_empty() {
        return Err("the node has no PDU outlets; map them first".into());
    }
    if !fence.covers(&mapped) {
        return Err(
            "outlets must be exactly the outlets mapped to the node (every power supply)".into(),
        );
    }
    let mut groups: Vec<(Pdu, Vec<String>)> = Vec::new();
    for o in mapped {
        if let Some((_, ids)) = groups.iter_mut().find(|(p, _)| p.name == o.pdu) {
            ids.push(o.outlet);
            continue;
        }
        let pdu = cluster
            .get_by_name::<PduSpec>(&o.pdu)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("PDU {} does not exist", o.pdu))?;
        if pdu.spec.control.is_none() {
            return Err(format!(
                "PDU {} has no control credential; give it a write account first",
                pdu.name
            ));
        }
        groups.push((pdu, vec![o.outlet]));
    }
    groups.sort_by_key(|(p, _)| p.id);
    Ok(groups)
}

/// 콘센트들의 전원: 하나라도 켜졌으면 켜짐, 상태를 모르는 것이 있으면 모름, 모두 꺼졌고 전력도 없으면 꺼짐.
fn judge(outlets: &[OutletReading]) -> Result<Power, String> {
    if outlets.iter().any(|o| o.on == Some(true)) {
        return Ok(Power::On);
    }
    if outlets.is_empty() || outlets.iter().any(|o| o.on.is_none()) {
        return Ok(Power::Unknown);
    }
    if outlets
        .iter()
        .any(|o| o.watts.is_some_and(|w| w.is_nan() || w > OFF_MAX_W))
    {
        return Err("an outlet reports off but still draws power".into());
    }
    Ok(Power::Off)
}

impl PduFencer {
    fn targets(&self, node: &Node, fence: &PduFence) -> Result<Vec<(Pdu, Vec<String>)>, String> {
        // 매핑이 틀렸을 수 있다: 다른 서버의 콘센트를 끄고 이 노드가 꺼졌다고 하지 않는다.
        if node
            .status
            .power
            .as_ref()
            .is_some_and(|p| p.pdu_check.is_some())
        {
            return Err(
                "the outlet readings disagree with the node's own power; check the outlet mapping"
                    .into(),
            );
        }
        targets(&self.cluster, node.id, fence).map_err(|e| {
            tracing::warn!(node = %node.name, error = %e, "power fencing cannot use the PDU outlets");
            "the node's outlets or PDUs changed; set the pdu method again".to_string()
        })
    }

    /// 콘센트들을 읽는다(모두 있어야 한다). 오류는 모든 뷰어가 읽으므로 PDU 이름·까닭은 로그에만 남긴다.
    async fn read(&self, pdu: &Pdu, ids: &[String]) -> Result<Vec<OutletReading>, String> {
        let failed = |e: String| {
            tracing::warn!(pdu = %pdu.name, error = %e, "power fencing cannot read a PDU");
            "cannot read a PDU".to_string()
        };
        let reading = self
            .memory
            .client(&pdu.spec, false)
            .map_err(failed)?
            .read(ids)
            .await
            .map_err(failed)?;
        ids.iter()
            .map(|id| {
                reading
                    .outlets
                    .iter()
                    .find(|o| &o.id == id)
                    .cloned()
                    .ok_or_else(|| failed(format!("no outlet {id}")))
            })
            .collect()
    }

    async fn read_all(&self, groups: &[(Pdu, Vec<String>)]) -> Result<Vec<OutletReading>, String> {
        let read = try_join_all(groups.iter().map(|(pdu, ids)| async move {
            let lock = self.memory.lock(pdu.id);
            let _guard = lock.lock().await;
            self.read(pdu, ids).await
        }))
        .await?;
        Ok(read.into_iter().flatten().collect())
    }

    pub async fn off(&self, node: &Node, fence: &PduFence) -> Result<(), String> {
        let groups = self.targets(node, fence)?;
        // 상태를 모르는 콘센트는 끈 뒤에도 꺼짐을 확인할 수 없다: 끊어만 놓고 실패하지 않게 여기서 그만둔다.
        if self.read_all(&groups).await?.iter().any(|o| o.on.is_none()) {
            return Err("an outlet does not report its on/off state".into());
        }
        // 호출의 제한 시간이 이 future를 버려도 시작한 끄기와 그 감사는 끝까지 하도록 따로 돌린다.
        let tasks: Vec<_> = groups
            .into_iter()
            .map(|(pdu, ids)| {
                tokio::spawn(switch_off(
                    self.memory.clone(),
                    self.audit.clone(),
                    node.name.clone(),
                    pdu,
                    ids,
                ))
            })
            .collect();
        let mut result = Ok(());
        for task in tasks {
            let done = task
                .await
                .unwrap_or_else(|_| Err("switching off an outlet stopped".into()));
            result = result.and(done);
        }
        result
    }

    pub async fn status(&self, node: &Node, fence: &PduFence) -> Result<Power, String> {
        let groups = self.targets(node, fence)?;
        judge(&self.read_all(&groups).await?)
    }
}

/// PDU 하나의 콘센트들을 끈다. 시작하고 `READ_TIMEOUT`이 지나면 그만둔다(늦게 끄다가 돌아온 노드를 끊지 않게).
async fn switch_off(
    memory: Arc<PduMemory>,
    audit: Arc<AuditLog>,
    node: String,
    pdu: Pdu,
    ids: Vec<String>,
) -> Result<(), String> {
    let started = Instant::now();
    let lock = memory.lock(pdu.id);
    let _guard = lock.lock().await;
    let mut client = memory.client(&pdu.spec, true)?;
    let mut result = Ok(());
    for id in &ids {
        // 하나가 실패해도 나머지를 끈다(꺼짐은 어차피 모두 읽어 확인한다).
        let left = READ_TIMEOUT.saturating_sub(started.elapsed());
        let switched = if left.is_zero() {
            Err("not tried, out of time".into())
        } else {
            tokio::time::timeout(left, client.switch(id, false))
                .await
                .unwrap_or_else(|_| Err("no answer in time, result unknown".into()))
        };
        let what = match switched {
            Ok(()) => "off".to_string(),
            Err(e) => {
                result = Err("cannot switch off an outlet".to_string());
                format!("off failed ({e})")
            }
        };
        audit.record(system_entry(
            "pdu.outlet",
            AuditTarget {
                kind: "nodes".into(),
                key: node.clone(),
            },
            format!("fence: {}/{id} {what} (node {node})", pdu.name),
        ));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outlet(on: Option<bool>, watts: Option<f64>) -> OutletReading {
        OutletReading {
            on,
            watts,
            ..Default::default()
        }
    }

    #[test]
    fn only_every_outlet_off_and_idle_means_off() {
        let off = outlet(Some(false), Some(0.0));
        assert_eq!(judge(&[off.clone(), off.clone()]), Ok(Power::Off));
        assert_eq!(judge(&[outlet(Some(false), None)]), Ok(Power::Off));
        // 이중 전원의 한쪽이 켜졌거나 모르면 꺼짐이 아니다.
        assert_eq!(
            judge(&[off.clone(), outlet(Some(true), Some(90.0))]),
            Ok(Power::On)
        );
        assert_eq!(
            judge(&[off.clone(), outlet(None, None)]),
            Ok(Power::Unknown)
        );
        assert_eq!(judge(&[]), Ok(Power::Unknown));
        // 꺼졌다는데 전력을 쓴다(붙은 릴레이)
        assert!(judge(&[off, outlet(Some(false), Some(80.0))]).is_err());
        assert!(judge(&[outlet(Some(false), Some(f64::NAN))]).is_err());
    }
}
