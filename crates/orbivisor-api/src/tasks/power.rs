//! DPM 대기·깨우기 Task(계획 93 §11): `node-standby`는 끌 노드에서 돌며 스스로 확인한 뒤(비었음·유지보수·내 단계가
//! `powering_off`) WoL을 켜고, 이 Task의 성공을 Raft에 쓴 것을 본 다음 OS를 정상 종료한다. `node-wake`(WoL)는 같은
//! 서브넷의 켜진 노드에서 돌며 매직 패킷을 보낸다. BMC·명령 깨우기는 리더가 하고 끝난 기록 Task로 남긴다(실행하지 않는다).

use orbivisor_types::dpm::{
    NodePowerSpec, PowerPhase, StandbyFacts, WakeMethod, parse_mac, standby_check, wol_port,
};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::vm::{VmPhase, VmSpec};

use super::{Ctx, set_status};

/// 이 노드가 지금 대기에 들어가도 되는지의 사실(설계 §11.1 (1))
fn facts(ctx: &Ctx, task: &Task) -> Result<StandbyFacts, String> {
    let me = ctx.config.node;
    let node = ctx
        .cluster
        .get::<NodeSpec>(me)
        .map_err(|e| e.to_string())?
        .ok_or("this node is not registered")?;
    let power = ctx
        .cluster
        .get::<NodePowerSpec>(me)
        .map_err(|e| e.to_string())?;
    let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
    let (_, tasks) = ctx.cluster.list::<TaskSpec>().map_err(|e| e.to_string())?;
    let name = |id: uuid::Uuid| {
        vms.iter()
            .find(|v| v.id == id)
            .map_or_else(|| id.to_string(), |v| v.name.clone())
    };
    let open: Vec<&Task> = tasks
        .iter()
        .filter(|t| t.id != task.id && !t.status.state.is_finished())
        .collect();
    Ok(StandbyFacts {
        phase: power.map(|p| p.status.phase),
        maintenance: node.spec.maintenance,
        vms: vms
            .iter()
            .filter(|v| {
                v.status.node == Some(me)
                    && !matches!(v.status.phase, VmPhase::Stopped | VmPhase::Failed)
            })
            .map(|v| v.name.clone())
            .collect(),
        incoming: open
            .iter()
            .filter_map(|t| match t.spec.op {
                TaskOp::VmMigrate { node, .. } if node == me => Some(name(t.spec.target)),
                _ => None,
            })
            .collect(),
        tasks: open.iter().filter(|t| t.spec.node == me).count(),
    })
}

/// 리더가 `evacuating → powering_off`를 쓰는 쪽(`node_power::step`)은 대기 Task를 먼저 만들고 단계를 바로 뒤에 쓴다. 이 노드가
/// 그 사이에 Task를 보면 단계가 아직 `evacuating`이다 — Raft 차례상 다음 쓰기가 곧 오므로 그동안 기다린다(넘으면 그대로 판정).
const SETTLE: std::time::Duration = std::time::Duration::from_secs(10);

async fn settled_facts(ctx: &Ctx, task: &Task) -> Result<StandbyFacts, String> {
    let deadline = std::time::Instant::now() + SETTLE;
    loop {
        let f = facts(ctx, task)?;
        if f.phase != Some(PowerPhase::Evacuating) || std::time::Instant::now() >= deadline {
            return Ok(f);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// `node-standby`: 확인 → WoL 켜기(WoL 방법마다, 하나라도 실패하면 끄지 않음) → 성공 기록 → OS 정상 종료
pub(super) async fn standby(ctx: &Ctx, task: &Task) -> Result<Option<String>, String> {
    let host = ctx
        .config
        .host_power
        .clone()
        .ok_or("this node cannot power itself off (no host power control)")?;
    standby_check(&settled_facts(ctx, task).await?)?;
    let me = ctx.config.node;
    let spec = ctx
        .cluster
        .get::<NodePowerSpec>(me)
        .map_err(|e| e.to_string())?
        .ok_or("the node has no power settings")?
        .spec;
    let interfaces = ctx
        .cluster
        .get::<NodeSpec>(me)
        .map_err(|e| e.to_string())?
        .map(|n| n.status.interfaces)
        .unwrap_or_default();
    for method in spec
        .wake
        .iter()
        .filter(|m| matches!(m, WakeMethod::Wol { .. }))
    {
        let WakeMethod::Wol { mac, .. } = method else {
            continue;
        };
        let port = wol_port(method, &interfaces)
            .ok_or_else(|| format!("no port of this node has the wake MAC {mac}"))?;
        host.enable_wol(&port)
            .await
            .map_err(|e| format!("cannot enable Wake-on-LAN on {port}: {e}"))?;
    }
    // 성공이 Raft에 닿은 뒤에 끈다(끈 뒤에는 쓸 수 없다).
    set_status(ctx, task.id, TaskState::Succeeded, None, None).await;
    tracing::warn!(task = %task.id, "powering this host off for standby (DPM)");
    if let Err(e) = host.poweroff().await {
        // 성공은 이미 썼다 — 리더가 10분 안에 꺼지지 않은 것을 보고 되돌린다.
        tracing::error!(task = %task.id, error = %e, "cannot power this host off");
    }
    Ok(None)
}

/// `node-wake`(WoL): 매직 패킷을 보낸다. 깨어났는지는 리더가 노드의 등록으로 본다.
pub(super) async fn wake(ctx: &Ctx, task: &Task) -> Result<Option<String>, String> {
    let TaskOp::NodeWake { wol, .. } = &task.spec.op else {
        return Err("not a wake task".into());
    };
    let Some(wol) = wol else {
        return Err("a BMC or command wake task is a record and is not run".into());
    };
    let sender = ctx
        .config
        .wake
        .clone()
        .ok_or("this node cannot send Wake-on-LAN packets")?;
    let mac = parse_mac(&wol.mac).ok_or_else(|| format!("bad MAC {}", wol.mac))?;
    let address = wol
        .address
        .parse()
        .map_err(|_| format!("bad address {}", wol.address))?;
    sender.send(mac, address, &wol.iface).await?;
    Ok(None)
}
