//! 무중단 이중화(계획 177): `vm ft enable|disable|pause|resume|test-failover|status`.

use std::io::Write;

use clap::Subcommand;
use reqwest::Method;
use serde_json::{Value, json};

use crate::cli::unix_time;
use crate::client::{Client, seg, warning_header};
use crate::output::{cell, json as print_json};

#[derive(Subcommand)]
pub(crate) enum FtCmd {
    /// 다른 노드에서 같은 VM을 함께 실행해, 노드 하나를 잃어도 재부팅 없이 계속 실행되게 한다(미검증 실험 기능).
    /// Secondary 노드는 VM 메모리의 2배를 사용하고, IPv6·스냅샷·마이그레이션은 사용할 수 없다. 켜져 있는 VM은
    /// 재시작(전원 껐다 켜기)해야 이중화가 시작된다.
    Enable {
        vm: String,
        /// Secondary를 실행할 노드 이름이나 id. 없으면 자동으로 선택한다.
        #[arg(long)]
        node: Option<String>,
        /// Secondary의 디스크를 저장할 풀 이름이나 id. 없으면 디스크마다 같은 이름의 풀이다.
        #[arg(long)]
        pool: Option<String>,
    },
    /// 비활성화한다. VM은 현재 노드에서 계속 실행되고 Secondary 노드의 디스크는 삭제한다.
    Disable {
        vm: String,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 이중화를 일시 중지한다. `resume`까지 한 노드에서만 실행된다.
    Pause { vm: String },
    /// 일시 중지한 이중화를 재개한다.
    Resume { vm: String },
    /// 노드를 잃은 것처럼 Secondary로 테스트 장애 조치한다. 재부팅은 없고 1초쯤 끊긴다.
    TestFailover {
        vm: String,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 두 노드의 VM이 모두 꺼졌고 마지막으로 실행하던 노드가 복귀하지 않을 때, Secondary 노드의 디스크로 계속 실행한다.
    /// 실행 취소할 수 없다: 이전 노드가 복귀해도 그 노드의 디스크는 폐기한다.
    TakeOver {
        vm: String,
        /// VM 이름을 한 번 더 입력(실수 방지)
        #[arg(long)]
        confirm: String,
    },
    /// 상태, 보호되지 않는 사유, 두 노드, 마지막 장애 조치
    Status { vm: String },
}

/// 노드나 풀의 id(이름이면 읽어서 바꾼다)
async fn id_of(client: &Client, kind: &str, key: &str) -> anyhow::Result<Value> {
    let found = client.get(&format!("/{kind}/{}", seg(key))).await?;
    Ok(found["id"].clone())
}

async fn finish(
    client: &Client,
    task: &Value,
    no_wait: bool,
    done: String,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    if no_wait {
        writeln!(out, "task {} started", cell(&task["id"]))?;
    } else {
        client.wait_task(task).await?;
        writeln!(out, "{done}")?;
    }
    Ok(())
}

pub(crate) async fn run(
    client: &Client,
    cmd: FtCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |vm: &str, what: &str| format!("/vms/{}/ft{what}", seg(vm));
    match cmd {
        FtCmd::Enable { vm, node, pool } => {
            let mut body = json!({});
            if let Some(node) = node {
                body["secondary_node"] = id_of(client, "nodes", &node).await?;
            }
            if let Some(pool) = pool {
                body["pool"] = id_of(client, "storage-pools", &pool).await?;
            }
            let r = client.request(Method::PUT, &path(&vm, "")).json(&body);
            let (headers, _) = client.send_with_headers(r).await?;
            writeln!(out, "vm {vm}: fault tolerance on")?;
            if let Some(w) = warning_header(&headers) {
                writeln!(out, "warning: {w}")?;
            }
        }
        FtCmd::Disable { vm, no_wait } => {
            let done = format!("vm {vm}: fault tolerance off");
            let answer = client.delete(&path(&vm, "")).await?;
            // 이중화한 적이 없으면 Task가 아니라 VM이 온다.
            if answer["spec"]["op"].is_null() {
                writeln!(out, "{done}")?;
            } else {
                finish(client, &answer, no_wait, done, out).await?;
            }
        }
        FtCmd::Pause { vm } => {
            let r = client.request(Method::POST, &path(&vm, "/pause"));
            client.send(r).await?;
            writeln!(out, "vm {vm}: fault tolerance paused")?;
        }
        FtCmd::Resume { vm } => {
            let r = client.request(Method::POST, &path(&vm, "/resume"));
            client.send(r).await?;
            writeln!(out, "vm {vm}: fault tolerance resumed")?;
        }
        FtCmd::TestFailover { vm, no_wait } => {
            let r = client.request(Method::POST, &path(&vm, "/test-failover"));
            let task = client.send(r).await?;
            let done = format!("vm {vm}: handed over to the other node");
            finish(client, &task, no_wait, done, out).await?;
        }
        FtCmd::TakeOver { vm, confirm } => {
            let r = client.request(Method::POST, &path(&vm, "/take-over"));
            client.send(r.json(&json!({ "confirm": confirm }))).await?;
            writeln!(out, "vm {vm}: goes on with its second copy")?;
        }
        FtCmd::Status { vm } => {
            let found = client.get(&format!("/vms/{}", seg(&vm))).await?;
            if json_out {
                let view = json!({
                    "spec": found["spec"]["ft"],
                    "status": found["status"]["ft"],
                });
                print_json(out, &view)?;
                return Ok(());
            }
            // 노드 이름을 읽지 못하면(권한 없음) id 그대로 보인다.
            let nodes = client.get("/nodes").await.unwrap_or(Value::Null);
            print_status(out, &vm, &found, &nodes)?;
        }
    }
    Ok(())
}

/// 상태의 까닭 한 줄(서버 `FtReason`의 글과 같다)
fn reason(state: &Value) -> Option<String> {
    if state["kind"] == "paused" {
        return Some(match state["task"].as_str() {
            Some(task) => format!("until task {task} has finished"),
            None => "by a user; run `vm ft resume`".into(),
        });
    }
    let reason = &state["reason"];
    let code = reason["code"].as_str()?;
    Some(match code {
        "waiting" => "not started yet; a VM that was running must be stopped and started".into(),
        "peer-lost" => "the other node stopped answering".into(),
        "link-lost" => "the two copies of the VM lost each other".into(),
        "stopped" => "the VM is being stopped".into(),
        "restarted" => "the VM was restarted on this node after both copies stopped".into(),
        "no-room" => "the other node has no room for the second copy of the VM".into(),
        "guest-stalled" => "one copy of the VM does not make progress".into(),
        "drained" => "the other node is being drained".into(),
        "failed" => cell(&reason["message"]),
        other => other.into(),
    })
}

fn print_status(
    out: &mut (dyn Write + Send),
    name: &str,
    vm: &Value,
    nodes: &Value,
) -> anyhow::Result<()> {
    let on = !vm["spec"]["ft"].is_null();
    let ft = &vm["status"]["ft"];
    if !on && ft["secondary"].is_null() {
        writeln!(out, "vm {name}: fault tolerance off")?;
        return Ok(());
    }
    let node = |id: &Value| {
        let named = nodes["items"].as_array().into_iter().flatten();
        let found = named.into_iter().find(|n| n["id"] == *id);
        found.map_or_else(|| cell(id), |n| cell(&n["name"]))
    };
    let state = &ft["state"];
    writeln!(
        out,
        "state: {}",
        state["kind"].as_str().unwrap_or("not started")
    )?;
    if let Some(why) = reason(state) {
        writeln!(out, "reason: {why}")?;
    }
    if !ft.is_null() {
        writeln!(out, "primary: {}", node(&ft["primary"]))?;
        writeln!(out, "secondary: {}", node(&ft["secondary"]))?;
    }
    if !ft["overlay"].is_null() {
        writeln!(out, "merging the writes made since the failover")?;
    }
    let last = &ft["last_failover"];
    if let Some(at) = last["at"].as_u64() {
        // 관리자가 이어 가게 했으면 걸린 시간이 없다.
        let took = match last["took_ms"].as_u64() {
            Some(ms) if ms > 0 => format!(", {ms} ms"),
            _ => String::new(),
        };
        let planned = match last["planned"] == true {
            true => ", maintenance",
            false => "",
        };
        writeln!(
            out,
            "last failover: {} ({} -> {}{took}{planned})",
            unix_time((at / 1000) as i64),
            node(&last["from"]),
            node(&last["to"]),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::fake_api::fake_api;

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        cmd: FtCmd,
    }

    fn vm(ft: Value) -> Value {
        json!({ "id": "v1", "name": "web", "spec": { "ft": {} }, "status": { "ft": ft } })
    }

    fn answer(method: &str, path: &str) -> (u16, Value) {
        let task = json!({
            "id": "t1", "spec": { "op": { "kind": "vm-ft-disable" } },
            "status": { "state": "succeeded" },
        });
        match (method, path.trim_start_matches("/api/v1")) {
            ("GET", "/nodes/svc02") => (200, json!({ "id": "n2", "name": "svc02" })),
            ("GET", "/storage-pools/fast") => (200, json!({ "id": "p1", "name": "fast" })),
            ("GET", "/nodes") => (
                200,
                json!({ "items": [{ "id": "n1", "name": "svc01" }, { "id": "n2", "name": "svc02" }] }),
            ),
            ("GET", "/vms/web") => (
                200,
                vm(json!({
                    "epoch": 4, "primary": "n1", "secondary": "n2",
                    "state": { "kind": "solo", "node": "n1", "reason": { "code": "peer-lost" } },
                    "overlay": { "node": "n1", "disks": ["d"] },
                    "last_failover": { "at": 0, "from": "n2", "to": "n1", "took_ms": 840 },
                })),
            ),
            ("GET", "/vms/plain") => (200, json!({ "name": "plain", "spec": {}, "status": {} })),
            ("DELETE", "/vms/plain/ft") => (200, json!({ "name": "plain", "spec": {} })),
            ("DELETE", _) | ("GET", "/tasks/t1") => (200, task),
            ("POST", p) if p.ends_with("test-failover") => (202, task),
            _ => (200, vm(Value::Null)),
        }
    }

    async fn ran(args: &[&str], json_out: bool) -> (String, Vec<(String, Value)>) {
        let (client, seen) = fake_api(answer).await;
        let cmd = T::try_parse_from([&["ft"], args].concat()).unwrap().cmd;
        let mut out = Vec::new();
        run(&client, cmd, json_out, &mut out).await.unwrap();
        let seen = seen.lock().unwrap();
        let sent = seen.iter().filter(|s| s.method() != "GET");
        let sent = sent.map(|s| (format!("{} {}", s.method(), s.path()), s.body.clone()));
        (String::from_utf8(out).unwrap(), sent.collect())
    }

    #[tokio::test]
    async fn turns_it_on_and_off() {
        let args = ["enable", "web", "--node", "svc02", "--pool", "fast"];
        let (out, sent) = ran(&args, false).await;
        assert_eq!(out, "vm web: fault tolerance on\n");
        let body = json!({ "secondary_node": "n2", "pool": "p1" });
        assert_eq!(sent, [("PUT /api/v1/vms/web/ft".to_string(), body)]);
        assert_eq!(ran(&["enable", "web"], false).await.1[0].1, json!({}));
        for (vm, args, says) in [
            ("web", vec![], "vm web: fault tolerance off\n"),
            ("web", vec!["--no-wait"], "task t1 started\n"),
            ("plain", vec![], "vm plain: fault tolerance off\n"),
        ] {
            let (out, sent) = ran(&[&["disable", vm], &args[..]].concat(), false).await;
            assert_eq!(out, says);
            assert_eq!(sent[0].0, format!("DELETE /api/v1/vms/{vm}/ft"));
        }
    }

    #[tokio::test]
    async fn pauses_resumes_and_hands_over() {
        for (what, says) in [
            ("pause", "vm web: fault tolerance paused\n"),
            ("resume", "vm web: fault tolerance resumed\n"),
            ("test-failover", "vm web: handed over to the other node\n"),
        ] {
            let (out, sent) = ran(&[what, "web"], false).await;
            assert_eq!(out, says);
            assert_eq!(sent[0].0, format!("POST /api/v1/vms/web/ft/{what}"));
        }
    }

    #[tokio::test]
    async fn goes_on_with_the_second_copy() {
        let (out, sent) = ran(&["take-over", "web", "--confirm", "web"], false).await;
        assert_eq!(out, "vm web: goes on with its second copy\n");
        let body = json!({ "confirm": "web" });
        let path = "POST /api/v1/vms/web/ft/take-over".to_string();
        assert_eq!(sent, [(path, body)]);
        assert!(T::try_parse_from(["ft", "take-over", "web"]).is_err());
        let vm = vm(json!({
            "primary": "n1", "secondary": "n2", "state": { "kind": "protected" },
            "last_failover": { "at": 0, "from": "n2", "to": "n1", "took_ms": 0 },
        }));
        let mut out = Vec::new();
        print_status(&mut out, "web", &vm, &Value::Null).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.ends_with("(n2 -> n1)\n"), "{out}");
        let mut vm = vm;
        vm["status"]["ft"]["last_failover"]["planned"] = json!(true);
        let mut out = Vec::new();
        print_status(&mut out, "web", &vm, &Value::Null).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.ends_with("(n2 -> n1, maintenance)\n"), "{out}");
    }

    #[tokio::test]
    async fn status_says_why_and_where() {
        let (out, _) = ran(&["status", "web"], false).await;
        assert_eq!(
            out,
            "state: solo\nreason: the other node stopped answering\nprimary: svc01\nsecondary: svc02\n\
             merging the writes made since the failover\n\
             last failover: 1970-01-01 00:00 UTC (svc02 -> svc01, 840 ms)\n"
        );
        let (out, _) = ran(&["status", "web"], true).await;
        let view: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(view["status"]["state"]["kind"], "solo");
        assert_eq!(view["spec"], json!({}));
        let (out, _) = ran(&["status", "plain"], false).await;
        assert_eq!(out, "vm plain: fault tolerance off\n");
    }

    /// 서버의 까닭마다 코드가 아니라 글로 보인다.
    #[test]
    fn every_reason_has_words() {
        use orbivisor_types::ft::FtReason::*;
        let failed = Failed {
            message: "no node fits".into(),
        };
        for why in [
            Waiting,
            PeerLost,
            LinkLost,
            Stopped,
            Restarted,
            NoRoom,
            GuestStalled,
            Drained,
            failed,
        ] {
            let code = serde_json::to_value(&why).unwrap();
            let text = reason(&json!({ "kind": "solo", "reason": code })).unwrap();
            assert!(text.contains(' '), "{text}");
        }
        let paused = json!({ "kind": "paused", "task": "t1" });
        assert_eq!(reason(&paused).unwrap(), "until task t1 has finished");
        assert!(reason(&json!({ "kind": "protected" })).is_none());
    }
}
