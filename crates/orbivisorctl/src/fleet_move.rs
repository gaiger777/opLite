//! `orbivisorctl vm fleet-move`(계획 90-8 — 설계 §9·§11): 꺼진 VM을 다른 클러스터(원격)로 같은 id로 옮긴다. `--dry-run`은
//! 대상의 미리 보기(대상 노드·디스크 복사/같은 저장소·NIC·경고)를, 아니면 Task를 기다리며 단계·디스크 바이트를 표준 오류에
//! 찍는다. 경고(변수 버림·켜기 실패 등)는 `warning:` 줄로.

use std::collections::BTreeMap;
use std::io::Write;

use clap::Args;
use serde_json::{Value, json};

use crate::client::{Client, MIGRATE_WAIT, seg};
use crate::output::{cell, json as print_json};

/// `vm fleet-move`의 인자
#[derive(Args)]
pub(crate) struct FleetMoveArgs {
    /// 이동할 VM(꺼져 있어야 한다 — 아니면 `--shutdown`)
    vm: String,
    /// 대상 원격(이름이나 id)
    #[arg(long)]
    remote: String,
    /// 대상 노드(대상 클러스터의 이름이나 id, 없으면 대상이 선택한다)
    #[arg(long)]
    node: Option<String>,
    /// 대상 폴더 id(대상 클러스터의 것)
    #[arg(long)]
    folder: Option<String>,
    /// 대상에서 사용할 이름(없으면 원본 이름)
    #[arg(long)]
    name: Option<String>,
    /// 풀 매핑 `원본=대상`(여러 개, 없는 이름은 같은 이름)
    #[arg(long = "pool", value_name = "SRC=DST", value_parser = parse_map)]
    pools: Vec<(String, String)>,
    /// 네트워크 매핑 `원본=대상`(여러 개)
    #[arg(long = "network", value_name = "SRC=DST", value_parser = parse_map)]
    networks: Vec<(String, String)>,
    /// 보안 그룹 매핑 `원본=대상`(여러 개)
    #[arg(long = "security-group", value_name = "SRC=DST", value_parser = parse_map)]
    security_groups: Vec<(String, String)>,
    /// GPU 풀 매핑 `원본=대상`(여러 개, 계획 94 — 없는 이름은 같은 이름, 수동 고정 장치는 제외한다)
    #[arg(long = "gpu-pool", value_name = "SRC=DST", value_parser = parse_map)]
    gpu_pools: Vec<(String, String)>,
    /// 채널 대역폭 상한(MiB/s)
    #[arg(long, value_name = "MIB")]
    bandwidth_mib: Option<u64>,
    /// SDN NIC 주소를 대상 IPAM에서 새로 할당받는다.
    #[arg(long)]
    new_ips: bool,
    /// 이동 후 대상 클러스터에서 시작한다(시작하지 못하면 경고).
    #[arg(long)]
    start: bool,
    /// 켜진 VM이면 먼저 ACPI로 정지한다.
    #[arg(long)]
    shutdown: bool,
    /// 검사만 하고 미리 보기를 출력한다.
    #[arg(long)]
    dry_run: bool,
}

fn parse_map(s: &str) -> Result<(String, String), String> {
    match s.split_once('=') {
        Some((a, b)) if !a.is_empty() && !b.is_empty() => Ok((a.into(), b.into())),
        _ => Err(format!("{s:?}: expected SRC=DST")),
    }
}

fn map(pairs: &[(String, String)]) -> BTreeMap<&str, &str> {
    pairs
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect()
}

/// 요청 본문(`FleetMigrateRequest`)
fn body(a: &FleetMoveArgs) -> Value {
    let mut b = json!({ "remote": a.remote });
    for (key, v) in [("node", &a.node), ("folder", &a.folder), ("name", &a.name)] {
        if let Some(v) = v {
            b[key] = json!(v);
        }
    }
    for (key, pairs) in [
        ("pools", &a.pools),
        ("networks", &a.networks),
        ("security_groups", &a.security_groups),
        ("gpu_pools", &a.gpu_pools),
    ] {
        if !pairs.is_empty() {
            b[key] = json!(map(pairs));
        }
    }
    if let Some(m) = a.bandwidth_mib {
        b["bandwidth_mib"] = json!(m);
    }
    if a.new_ips {
        b["new_ips"] = json!(true);
    }
    if a.start {
        b["start"] = json!(true);
    }
    b
}

/// 미리 보기의 줄들
fn preview_lines(vm: &str, p: &Value) -> Vec<String> {
    let node = p["target_node_name"]
        .as_str()
        .map_or_else(|| cell(&p["target_node"]), str::to_string);
    let mut lines = vec![format!("vm {vm}: can move to node {node}")];
    for d in p["disks"].as_array().into_iter().flatten() {
        let how = match d["mode"].as_str() {
            Some("shared") => "same storage, no copy".to_string(),
            _ => format!("copy to pool {}", cell(&d["pool"])),
        };
        lines.push(format!("  disk {}: {how}", cell(&d["volume"])));
    }
    for n in p["nics"].as_array().into_iter().flatten() {
        lines.push(format!(
            "  nic {}: network {} (L2 {})",
            cell(&n["index"]),
            cell(&n["network"]),
            cell(&n["l2"])
        ));
    }
    for w in p["warnings"].as_array().into_iter().flatten() {
        lines.push(format!("warning: {}", w.as_str().unwrap_or_default()));
    }
    for b in p["blocked"].as_array().into_iter().flatten() {
        lines.push(format!("blocked: {}", b.as_str().unwrap_or_default()));
    }
    lines
}

/// 진행 단계가 바뀌었을 때(디스크 복사는 5퍼센트 포인트 넘게) 알릴 줄
fn progress_line(vm: &str, progress: &Value, shown: &mut Option<(String, u64)>) -> Option<String> {
    let stage = progress["stage"].as_str()?;
    let done = progress["done_bytes"].as_u64().unwrap_or(0);
    let total = progress["total_bytes"].as_u64().unwrap_or(0);
    let percent = if total == 0 {
        0
    } else {
        (u128::from(done.min(total)) * 100 / u128::from(total)) as u64
    };
    if let Some((last, p)) = shown
        && last == stage
        && (stage != "copying-disks" || percent.abs_diff(*p) <= 5)
    {
        return None;
    }
    *shown = Some((stage.to_string(), percent));
    Some(match stage {
        "copying-disks" => format!(
            "vm {vm}: copying disks {percent}% ({} of {} MiB)",
            done >> 20,
            total >> 20
        ),
        other => format!("vm {vm}: {}", other.replace('-', " ")),
    })
}

pub(crate) async fn vm_fleet_move(
    client: &Client,
    args: FleetMoveArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let mut query = Vec::new();
    if args.dry_run {
        query.push("dry_run=true");
    }
    if args.shutdown {
        query.push("shutdown=true");
    }
    let mut path = format!("/vms/{}/fleet-move", seg(&args.vm));
    if !query.is_empty() {
        path = format!("{path}?{}", query.join("&"));
    }
    let answer = client.post(&path, &body(&args)).await?;
    if args.dry_run {
        if json_out {
            print_json(out, &answer)?;
            return Ok(());
        }
        for line in preview_lines(&args.vm, &answer) {
            writeln!(out, "{line}")?;
        }
        return Ok(());
    }
    let vm = args.vm.as_str();
    let mut shown = None;
    let done = client
        .wait_task_watch(&answer, MIGRATE_WAIT, |t| {
            if let Some(line) = progress_line(vm, &t["status"]["progress"], &mut shown) {
                // 진행 줄을 쓰지 못해도(stderr가 닫힘) 옮기기는 계속 기다린다.
                let _ = writeln!(err, "{line}");
            }
            Ok(())
        })
        .await?;
    writeln!(out, "vm {vm}: moved to remote {}", args.remote)?;
    // 성공한 Task의 `error`는 경고들이다(`;`로 이음).
    if let Some(w) = done["status"]["error"].as_str() {
        for w in w.split("; ").filter(|w| !w.is_empty()) {
            writeln!(err, "warning: {w}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::{Reply, fake_api_with};

    fn args(extra: &[&str]) -> FleetMoveArgs {
        #[derive(clap::Parser)]
        struct P {
            #[command(flatten)]
            a: FleetMoveArgs,
        }
        let mut argv = vec!["p", "web", "--remote", "b"];
        argv.extend_from_slice(extra);
        <P as clap::Parser>::try_parse_from(argv).unwrap().a
    }

    #[test]
    fn request_body_carries_maps_and_switches() {
        let a = args(&[
            "--pool",
            "local=fast",
            "--network",
            "lan=vlan10",
            "--name",
            "web-b",
            "--new-ips",
            "--start",
            "--bandwidth-mib",
            "100",
            "--gpu-pool",
            "a100=b-a100",
        ]);
        assert_eq!(
            body(&a),
            json!({
                "remote": "b", "name": "web-b", "pools": { "local": "fast" },
                "networks": { "lan": "vlan10" }, "gpu_pools": { "a100": "b-a100" },
                "bandwidth_mib": 100, "new_ips": true, "start": true
            })
        );
        assert_eq!(body(&args(&[])), json!({ "remote": "b" }));
        assert!(parse_map("nope").is_err());
        assert!(parse_map("=x").is_err());
    }

    #[test]
    fn preview_and_progress_lines() {
        let p = json!({
            "target_node": "n-1", "target_node_name": "b1",
            "disks": [
                { "volume": "v-1", "mode": "copy", "pool": "fast" },
                { "volume": "v-2", "mode": "shared", "pool": "nfs" }
            ],
            "nics": [{ "index": 0, "network": "lan", "l2": "same" }],
            "warnings": ["backups stay behind"],
            "blocked": []
        });
        assert_eq!(
            preview_lines("web", &p),
            [
                "vm web: can move to node b1",
                "  disk v-1: copy to pool fast",
                "  disk v-2: same storage, no copy",
                "  nic 0: network lan (L2 same)",
                "warning: backups stay behind"
            ]
        );
        let mut shown = None;
        let pr = |stage: &str, done: u64| json!({ "stage": stage, "done_bytes": done, "total_bytes": 100u64 << 20 });
        assert_eq!(
            progress_line("web", &pr("reserving", 0), &mut shown).as_deref(),
            Some("vm web: reserving")
        );
        assert_eq!(progress_line("web", &pr("reserving", 0), &mut shown), None);
        assert_eq!(
            progress_line("web", &pr("copying-disks", 0), &mut shown).as_deref(),
            Some("vm web: copying disks 0% (0 of 100 MiB)")
        );
        assert_eq!(
            progress_line("web", &pr("copying-disks", 3 << 20), &mut shown),
            None
        );
        assert!(progress_line("web", &pr("copying-disks", 50 << 20), &mut shown).is_some());
        assert_eq!(
            progress_line("web", &pr("committing", 0), &mut shown).as_deref(),
            Some("vm web: committing")
        );
    }

    #[tokio::test]
    async fn moves_and_prints_warnings() {
        let (client, seen) = fake_api_with(|s| match s.path() {
            "/api/v1/tasks/t1" => Reply::Json(
                200,
                json!({ "id": "t1", "status": { "state": "succeeded", "error": "vars dropped; not started" } }),
            ),
            _ => Reply::Json(202, json!({ "id": "t1", "status": { "state": "pending" } })),
        })
        .await;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        vm_fleet_move(
            &client,
            args(&["--shutdown", "--start"]),
            false,
            &mut out,
            &mut err,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm web: moved to remote b\n"
        );
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "warning: vars dropped\nwarning: not started\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].path(), "/api/v1/vms/web/fleet-move?shutdown=true");
        assert_eq!(seen[0].body, json!({ "remote": "b", "start": true }));
    }

    #[tokio::test]
    async fn dry_run_prints_the_preview() {
        let (client, seen) = fake_api_with(|_| {
            Reply::Json(
                200,
                json!({ "target_node": "n-1", "disks": [], "nics": [], "warnings": [] }),
            )
        })
        .await;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        vm_fleet_move(&client, args(&["--dry-run"]), false, &mut out, &mut err)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm web: can move to node n-1\n"
        );
        assert_eq!(
            seen.lock().unwrap()[0].path(),
            "/api/v1/vms/web/fleet-move?dry_run=true"
        );
    }
}
