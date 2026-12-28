//! 노드 그룹(계획 94-7 — 설계 §8·§12): `node-group create|list|get|set|delete`. 멤버는 손 목록 ∪ 레이블 셀렉터 ∪ GPU 자동이고
//! 리더가 계산해 상태에 쓴다. 배치 규칙·HA 그룹·GPU 풀·VM(`vm create --node-group`)이 그룹을 이름으로 가리킨다.

use std::io::Write;

use anyhow::Context;
use clap::{ArgGroup, Args, Subcommand};
use orbivisor_types::gpu::{GpuAuto, NodeGroupSpec, Reserve, ReserveFor, Strictness};
use serde_json::{Map, Value, json};

use crate::client::{Client, seg};
use crate::gpu::{StrictArg, set_or_remove};
use crate::output::{cell, json as print_json};

/// `node-group`
#[derive(Subcommand)]
pub(crate) enum NodeGroupCmd {
    List,
    Get {
        group: String,
    },
    /// 그룹을 생성한다(admin). 멤버는 `--node`(수동)·`--selector`(레이블)·`--auto-gpu`(GPU가 있는 노드)의 합집합이다.
    Create(Box<GroupCreate>),
    /// 지정한 값만 변경한다(노드 목록은 전체 교체).
    Set(Box<GroupSet>),
    /// 그룹을 삭제한다(사용 중인 규칙·HA 그룹·풀·VM이 있으면 서버가 거부한다).
    Delete {
        group: String,
    },
}

#[derive(Args)]
#[command(group(ArgGroup::new("members").required(true).multiple(true).args(["nodes", "selector", "auto_gpu"])))]
pub(crate) struct GroupCreate {
    name: String,
    /// 추가할 노드 이름(여러 번)
    #[arg(long = "node", value_name = "NAME")]
    nodes: Vec<String>,
    /// 이 레이블을 가진 노드(예: `gpu=a100`)
    #[arg(long, value_name = "KEY=VALUE")]
    selector: Option<String>,
    /// GPU가 있는 노드를 자동으로 추가(`--pool`이면 해당 풀의 장치가 있는 노드만)
    #[arg(long)]
    auto_gpu: bool,
    #[arg(long, value_name = "POOL", requires = "auto_gpu")]
    pool: Option<String>,
    /// 노드를 예약한다: `gpu`(GPU를 요청하지 않는 VM을 배제), `folder`(그룹 폴더 외부 VM을 배제 — 계획 101 공간 전용) 또는
    /// `KEY=VALUE`(해당 레이블이 없는 VM을 배제)
    #[arg(long, value_name = "gpu|folder|KEY=VALUE")]
    reserve: Option<String>,
    /// 예약 강도: soft(기본 — 벌점)·hard(배치 불가)
    #[arg(long, value_enum, requires = "reserve")]
    mode: Option<StrictArg>,
    /// soft 벌점(1~100, 기본 80)
    #[arg(long, requires = "reserve")]
    weight: Option<u8>,
    #[arg(long)]
    description: Option<String>,
}

#[derive(Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args([
    "nodes", "no_nodes", "selector", "auto_gpu", "no_auto_gpu", "pool", "reserve", "no_reserve",
    "mode", "weight", "description",
])))]
pub(crate) struct GroupSet {
    group: String,
    /// 노드 목록 전체를 교체한다.
    #[arg(long = "node", value_name = "NAME")]
    nodes: Vec<String>,
    /// 수동 노드 목록을 비운다.
    #[arg(long, conflicts_with = "nodes")]
    no_nodes: bool,
    /// 레이블 셀렉터(`""`이면 제거한다)
    #[arg(long, value_name = "KEY=VALUE")]
    selector: Option<String>,
    /// GPU 자동 멤버를 활성화한다(`--pool`이면 해당 풀만).
    #[arg(long)]
    auto_gpu: bool,
    /// GPU 자동 멤버를 비활성화한다.
    #[arg(long, conflicts_with_all = ["auto_gpu", "pool"])]
    no_auto_gpu: bool,
    /// GPU 자동 멤버의 풀(`""`이면 모든 GPU 노드). GPU 자동 멤버를 활성화한다.
    #[arg(long, value_name = "POOL")]
    pool: Option<String>,
    /// 예약 대상(`gpu`, `folder` 또는 `KEY=VALUE`)
    #[arg(long, value_name = "gpu|folder|KEY=VALUE")]
    reserve: Option<String>,
    /// 노드 예약을 해제한다.
    #[arg(long, conflicts_with_all = ["reserve", "mode", "weight"])]
    no_reserve: bool,
    #[arg(long, value_enum)]
    mode: Option<StrictArg>,
    #[arg(long)]
    weight: Option<u8>,
    /// 설명(`""`이면 제거한다)
    #[arg(long)]
    description: Option<String>,
}

/// `--reserve`: `gpu`, `folder` 또는 `KEY=VALUE`
fn reserve_for(s: &str) -> ReserveFor {
    match s {
        "gpu" => ReserveFor::Gpu,
        "folder" => ReserveFor::Folder,
        _ => ReserveFor::Labels(s.to_string()),
    }
}

/// `node-group create`의 spec(모양 검사를 먼저 한다)
fn create_spec(a: &GroupCreate) -> anyhow::Result<NodeGroupSpec> {
    let spec = NodeGroupSpec {
        folder: None,
        ha_reserve: None,
        nodes: a.nodes.clone(),
        selector: a.selector.clone(),
        auto_gpu: a.auto_gpu.then(|| GpuAuto {
            pool: a.pool.clone(),
        }),
        reserve: a.reserve.as_deref().map(|r| Reserve {
            for_: reserve_for(r),
            mode: a.mode.map_or(Strictness::Soft, Strictness::from),
            weight: a
                .weight
                .unwrap_or(orbivisor_types::gpu::DEFAULT_RESERVE_WEIGHT),
        }),
        description: a.description.clone(),
        metadata: Default::default(),
    };
    spec.validate()
        .with_context(|| format!("node group {}", a.name))?;
    Ok(spec)
}

/// `node-group set`의 새 spec: 읽은 그룹의 spec에서 준 값만 바꾼다(모르는 칸은 그대로).
fn set_spec(a: &GroupSet, current: &Value) -> anyhow::Result<Value> {
    let mut spec = current["spec"].clone();
    let obj = spec.as_object_mut().context("the node group has no spec")?;
    if !a.nodes.is_empty() {
        obj.insert("nodes".into(), json!(a.nodes));
    }
    if a.no_nodes {
        obj.remove("nodes");
    }
    set_or_remove(obj, "selector", a.selector.as_deref());
    if a.auto_gpu || a.pool.is_some() {
        let mut auto = obj
            .get("auto_gpu")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        set_or_remove(&mut auto, "pool", a.pool.as_deref());
        obj.insert("auto_gpu".into(), Value::Object(auto));
    }
    if a.no_auto_gpu {
        obj.remove("auto_gpu");
    }
    if a.reserve.is_some() || a.mode.is_some() || a.weight.is_some() {
        let mut reserve: Map<String, Value> = obj
            .get("reserve")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some(r) = &a.reserve {
            reserve.insert("for".into(), json!(reserve_for(r)));
        }
        anyhow::ensure!(
            reserve.contains_key("for"),
            "node group {} does not reserve its nodes; give --reserve",
            a.group
        );
        if let Some(m) = a.mode {
            reserve.insert("mode".into(), json!(Strictness::from(m)));
        }
        if let Some(w) = a.weight {
            reserve.insert("weight".into(), json!(w));
        }
        obj.insert("reserve".into(), Value::Object(reserve));
    }
    if a.no_reserve {
        obj.remove("reserve");
    }
    set_or_remove(obj, "description", a.description.as_deref());
    Ok(spec)
}

const HEADERS: &[&str] = &[
    "NAME", "MEMBERS", "NODES", "SELECTOR", "AUTO_GPU", "RESERVE",
];

fn names(v: &Value) -> String {
    let items: Vec<String> = v.as_array().into_iter().flatten().map(cell).collect();
    if items.is_empty() {
        "-".into()
    } else {
        items.join(",")
    }
}

/// `node-group list`의 한 행. GPU 자동은 `any` 또는 `pool:P`, 아끼기는 `gpu soft 80`·`team=ml hard 80`
fn row(g: &Value) -> Vec<String> {
    let spec = &g["spec"];
    let auto = match &spec["auto_gpu"] {
        Value::Object(a) => match a.get("pool").and_then(Value::as_str) {
            Some(p) => format!("pool:{p}"),
            None => "any".into(),
        },
        _ => "-".into(),
    };
    let r = &spec["reserve"];
    let reserve = if r.is_object() {
        let target = match &r["for"] {
            Value::Object(o) => o.get("labels").map(cell).unwrap_or_else(|| "-".into()),
            v => cell(v),
        };
        format!("{target} {} {}", cell(&r["mode"]), cell(&r["weight"]))
    } else {
        "-".into()
    };
    vec![
        cell(&g["name"]),
        names(&g["status"]["members"]),
        names(&spec["nodes"]),
        cell(&spec["selector"]),
        auto,
        reserve,
    ]
}

pub(crate) async fn node_group(
    client: &Client,
    cmd: NodeGroupCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |g: &str| format!("/node-groups/{}", seg(g));
    match cmd {
        NodeGroupCmd::List => {
            let list = client.get("/node-groups").await?;
            crate::cli::print_list(out, json_out, &list, HEADERS, row)?;
        }
        NodeGroupCmd::Get { group } => print_json(out, &client.get(&path(&group)).await?)?,
        NodeGroupCmd::Create(a) => {
            let body = json!({ "name": a.name, "spec": create_spec(&a)? });
            client.post("/node-groups", &body).await?;
            writeln!(out, "node group {} created", a.name)?;
        }
        NodeGroupCmd::Set(a) => {
            let p = path(&a.group);
            let current = client.get(&p).await?;
            let spec = set_spec(&a, &current)?;
            crate::gpu::put_spec_at(client, &p, &current, spec).await?;
            writeln!(out, "node group {} updated", a.group)?;
        }
        NodeGroupCmd::Delete { group } => {
            client.delete(&path(&group)).await?;
            writeln!(out, "node group {group} deleted")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::fake_api::{Reply, fake_api_with};

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        cmd: NodeGroupCmd,
    }

    fn parse(args: &[&str]) -> Result<NodeGroupCmd, clap::Error> {
        T::try_parse_from(std::iter::once("node-group").chain(args.iter().copied())).map(|t| t.cmd)
    }

    fn create(args: &[&str]) -> GroupCreate {
        match parse(&[&["create", "gpu"][..], args].concat()).unwrap() {
            NodeGroupCmd::Create(a) => *a,
            _ => unreachable!(),
        }
    }

    fn set(args: &[&str]) -> GroupSet {
        match parse(&[&["set", "gpu"][..], args].concat()).unwrap() {
            NodeGroupCmd::Set(a) => *a,
            _ => unreachable!(),
        }
    }

    /// 만들기: 멤버 셋 중 하나 이상, `--pool`은 `--auto-gpu`와, `--mode`·`--weight`는 `--reserve`와
    #[test]
    fn create_parsing_and_spec() {
        let a = create(&[
            "--node",
            "svc01",
            "--node",
            "svc02",
            "--selector",
            "gpu=a100",
            "--auto-gpu",
            "--pool",
            "a100",
            "--reserve",
            "gpu",
            "--mode",
            "hard",
            "--description",
            "A100 nodes",
        ]);
        assert_eq!(
            json!(create_spec(&a).unwrap()),
            json!({
                "nodes": ["svc01", "svc02"], "selector": "gpu=a100", "auto_gpu": { "pool": "a100" },
                "reserve": { "for": "gpu", "mode": "hard", "weight": 80 }, "description": "A100 nodes"
            })
        );
        let a = create(&["--auto-gpu", "--reserve", "team=ml", "--weight", "30"]);
        assert_eq!(
            json!(create_spec(&a).unwrap()),
            json!({ "auto_gpu": {}, "reserve": { "for": { "labels": "team=ml" }, "mode": "soft", "weight": 30 } })
        );
        for bad in [
            &["create", "gpu"][..],
            &["create", "gpu", "--pool", "a100", "--node", "a"],
            &["create", "gpu", "--node", "a", "--mode", "soft"],
            &["create", "gpu", "--node", "a", "--weight", "5"],
            &[
                "create",
                "gpu",
                "--node",
                "a",
                "--reserve",
                "gpu",
                "--mode",
                "firm",
            ],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        for (args, why) in [
            (&["--selector", "nokey"][..], "must be key=value"),
            (
                &["--node", "a", "--reserve", "gpu", "--weight", "0"],
                "weight must be between 1 and 100",
            ),
            (&["--node", "Bad_Name"], "not a valid node name"),
        ] {
            let err = format!("{:#}", create_spec(&create(args)).unwrap_err());
            assert!(err.contains(why), "{args:?}: {err}");
        }
    }

    /// 바꾸기는 준 값만(모르는 칸은 그대로), 아끼기가 없던 그룹에 세기만 주면 오류
    #[test]
    fn set_changes_given_values() {
        let g = json!({ "spec": {
            "nodes": ["svc01"], "selector": "gpu=a100", "auto_gpu": { "pool": "a100" },
            "reserve": { "for": "gpu", "mode": "soft", "weight": 80 }, "metadata": { "rack": "a" }
        } });
        assert_eq!(
            set_spec(
                &set(&[
                    "--node",
                    "svc03",
                    "--selector",
                    "",
                    "--pool",
                    "",
                    "--mode",
                    "hard",
                    "--weight",
                    "50"
                ]),
                &g
            )
            .unwrap(),
            json!({
                "nodes": ["svc03"], "auto_gpu": {}, "reserve": { "for": "gpu", "mode": "hard", "weight": 50 },
                "metadata": { "rack": "a" }
            })
        );
        assert_eq!(
            set_spec(
                &set(&[
                    "--no-nodes",
                    "--no-auto-gpu",
                    "--no-reserve",
                    "--description",
                    "x"
                ]),
                &g
            )
            .unwrap(),
            json!({ "selector": "gpu=a100", "description": "x", "metadata": { "rack": "a" } })
        );
        let bare = json!({ "spec": { "nodes": ["svc01"] } });
        assert_eq!(
            set_spec(&set(&["--auto-gpu", "--reserve", "team=ml"]), &bare).unwrap(),
            json!({ "nodes": ["svc01"], "auto_gpu": {}, "reserve": { "for": { "labels": "team=ml" } } })
        );
        let err = set_spec(&set(&["--mode", "hard"]), &bare).unwrap_err();
        assert!(err.to_string().contains("give --reserve"), "{err}");
        assert!(parse(&["set", "gpu"]).is_err());
        assert!(parse(&["set", "gpu", "--no-auto-gpu", "--pool", "a"]).is_err());
        assert!(parse(&["set", "gpu", "--no-reserve", "--mode", "soft"]).is_err());
    }

    /// 목록 표와 만들기·바꾸기·지우기 요청
    #[tokio::test]
    async fn list_and_requests() {
        let list = json!({ "items": [
            { "name": "gpu", "spec": { "auto_gpu": {}, "reserve": { "for": "gpu", "mode": "soft", "weight": 80 } },
              "status": { "members": ["svc01", "svc02"] } },
            { "name": "ml", "spec": { "nodes": ["svc03"], "selector": "team=ml", "auto_gpu": { "pool": "a100" },
                                      "reserve": { "for": { "labels": "team=ml" }, "mode": "hard", "weight": 80 } } }
        ] });
        let group = json!({ "name": "gpu", "revision": 3, "spec": { "auto_gpu": {} } });
        let (client, seen) = fake_api_with(move |s| match (s.method(), s.path()) {
            ("GET", "/api/v1/node-groups") => Reply::Json(200, list.clone()),
            ("GET", _) => Reply::Json(200, group.clone()),
            _ => Reply::Json(200, json!({})),
        })
        .await;
        let mut out = Vec::new();
        node_group(&client, NodeGroupCmd::List, false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME  MEMBERS      NODES  SELECTOR  AUTO_GPU   RESERVE\n\
             gpu   svc01,svc02  -      -         any        gpu soft 80\n\
             ml    -            svc03  team=ml   pool:a100  team=ml hard 80\n"
        );
        let mut out = Vec::new();
        for cmd in [
            parse(&["create", "gpu", "--auto-gpu"]).unwrap(),
            parse(&["set", "gpu", "--reserve", "gpu"]).unwrap(),
            parse(&["delete", "gpu"]).unwrap(),
        ] {
            node_group(&client, cmd, false, &mut out).await.unwrap();
        }
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node group gpu created\nnode group gpu updated\nnode group gpu deleted\n"
        );
        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().skip(1).map(|s| s.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "POST /api/v1/node-groups HTTP/1.1",
                "GET /api/v1/node-groups/gpu HTTP/1.1",
                "PUT /api/v1/node-groups/gpu HTTP/1.1",
                "DELETE /api/v1/node-groups/gpu HTTP/1.1",
            ]
        );
        assert_eq!(
            seen[1].body,
            json!({ "name": "gpu", "spec": { "auto_gpu": {} } })
        );
        assert_eq!(seen[3].if_match.as_deref(), Some("3"));
        assert_eq!(
            seen[3].body,
            json!({ "labels": {}, "spec": { "auto_gpu": {}, "reserve": { "for": "gpu" } } })
        );
    }
}
