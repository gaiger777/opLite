//! DPM(계획 93-6): `dpm status`(설정·리더의 마지막 판단·추천·노드 단계·아낀 Wh), `dpm set`(설정의 준 칸만 — `PATCH /settings`
//! `energy.dpm`), `dpm preview`(바꿀 설정을 얹어 판단해 봄), `dpm apply`(추천 적용).

use std::io::Write;

use anyhow::Context;
use clap::Subcommand;
use serde_json::{Map, Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

/// `dpm`
#[derive(Subcommand)]
pub(crate) enum DpmCmd {
    /// 설정·리더의 마지막 판단(전원 끄기를 중지한 사유·추천·최근 동작)·노드별 전원 단계와 절감한 Wh
    Status,
    /// DPM 설정에서 지정한 항목만 변경한다(admin): `KEY=VALUE`(예: `mode=auto target_low_pct=40 require_history=false`).
    /// 값은 JSON으로 읽고 아니면 문자열이다. 모드를 `off`로 변경하면 리더가 DPM이 전원을 끈 대기 노드를 깨운다
    /// (수동으로 전원을 끈 노드는 그대로).
    Set {
        #[arg(value_name = "KEY=VALUE", required = true)]
        values: Vec<String>,
    },
    /// 변경할 설정(`KEY=VALUE`, 없으면 현재 설정)으로 판단 결과를 미리 확인한다 — 아무것도 변경하지 않는다.
    Preview {
        #[arg(value_name = "KEY=VALUE")]
        values: Vec<String>,
    },
    /// 추천을 적용한다(admin, 리더가 다시 확인한 뒤 노드 비우기·깨우기 Task).
    Apply { id: String },
}

/// `KEY=VALUE` 목록 → 설정 조각(값은 JSON, 아니면 문자열)
fn settings_patch(values: &[String]) -> anyhow::Result<Map<String, Value>> {
    let mut patch = Map::new();
    for kv in values {
        let (k, v) = kv
            .split_once('=')
            .with_context(|| format!("{kv:?} is not KEY=VALUE"))?;
        let v = serde_json::from_str(v).unwrap_or_else(|_| Value::String(v.to_string()));
        patch.insert(k.trim().to_string(), v);
    }
    Ok(patch)
}

/// 노드 id → 이름(게시판의 `skipped`는 id만 있다)
fn node_name(status: &Value, id: &Value) -> String {
    status["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|n| n["node"] == *id)
        .map_or_else(|| cell(id), |n| cell(&n["name"]))
}

/// 이름표(`node_name`의 `status`): `/dpm`의 노드 줄은 전력 설정이 있는 노드뿐이라, 계획이 부르는 노드 가운데 그 줄에 없는 것이
/// 있으면 `/nodes`의 이름을 더한다(못 읽으면 id 그대로)
async fn names(client: &Client, status: &Value, plan: &Value) -> Value {
    let mut ids = vec![&plan["off"]["node"]];
    for key in ["wake", "skipped"] {
        ids.extend(
            plan[key]
                .as_array()
                .into_iter()
                .flatten()
                .map(|n| &n["node"]),
        );
    }
    let mut rows = status["nodes"].as_array().cloned().unwrap_or_default();
    let known = |id: &Value| id.is_null() || rows.iter().any(|n| n["node"] == *id);
    if ids.into_iter().all(known) {
        return json!({ "nodes": rows });
    }
    if let Ok(list) = client.get("/nodes").await {
        rows.extend(
            crate::cli::items(&list)
                .iter()
                .map(|n| json!({ "node": n["id"], "name": n["name"] })),
        );
    }
    json!({ "nodes": rows })
}

fn plan_lines(out: &mut (dyn Write + Send), plan: &Value, names: &Value) -> std::io::Result<()> {
    match plan["off"].get("node") {
        Some(id) => writeln!(
            out,
            "standby: {} ({})",
            node_name(names, id),
            plan["off"]["reasons"]
                .as_array()
                .map(|r| r.iter().map(cell).collect::<Vec<_>>().join("; "))
                .unwrap_or_default()
        )?,
        None => writeln!(out, "standby: none ({})", cell(&plan["hold"]))?,
    }
    for w in plan["wake"].as_array().into_iter().flatten() {
        writeln!(
            out,
            "wake: {} ({}{})",
            node_name(names, &w["node"]),
            cell(&w["reason"]),
            if w["auto"] == true {
                ""
            } else {
                ", recommended"
            }
        )?;
    }
    for s in plan["skipped"].as_array().into_iter().flatten() {
        writeln!(
            out,
            "  {}: {} — {}",
            node_name(names, &s["node"]),
            cell(&s["code"]),
            cell(&s["detail"])
        )?;
    }
    Ok(())
}

pub(crate) async fn dpm(
    client: &Client,
    cmd: DpmCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        DpmCmd::Status => {
            let status = client.get("/dpm").await?;
            if json_out {
                print_json(out, &status)?;
                return Ok(());
            }
            let board = &status["board"];
            writeln!(
                out,
                "mode: {}  standby: {}  saved: {} Wh",
                cell(&status["settings"]["mode"]),
                cell(&status["standby"]),
                cell(&status["saved_wh"])
            )?;
            if board.is_null() {
                writeln!(out, "leader: no decision yet")?;
            } else {
                if let Some(u) = board["cluster_u"].as_f64() {
                    writeln!(out, "cluster load: {u:.0}%")?;
                }
                let names = names(client, &status, board).await;
                plan_lines(out, board, &names)?;
                for r in board["recommendations"].as_array().into_iter().flatten() {
                    writeln!(
                        out,
                        "recommendation {}: {} {}",
                        cell(&r["id"]),
                        cell(&r["action"]),
                        cell(&r["name"])
                    )?;
                }
            }
            let rows: Vec<Vec<String>> = status["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|n| {
                    vec![
                        cell(&n["name"]),
                        cell(&n["phase"]),
                        cell(&n["dpm"]),
                        n["wake_verified"]["method"]
                            .as_str()
                            .unwrap_or("-")
                            .to_string(),
                        cell(&n["cycles"]),
                        cell(&n["saved_wh"]),
                    ]
                })
                .collect();
            if !rows.is_empty() {
                table(
                    out,
                    &["NODE", "PHASE", "DPM", "VERIFIED", "CYCLES", "SAVED_WH"],
                    &rows,
                )?;
            }
        }
        DpmCmd::Set { values } => {
            let patch = settings_patch(&values)?;
            let settings = client
                .patch("/settings", &json!({ "energy": { "dpm": patch } }))
                .await?;
            let mode = settings["spec"]["energy"]["dpm"]["mode"]
                .as_str()
                .unwrap_or("off");
            writeln!(out, "dpm settings updated (mode {mode})")?;
        }
        DpmCmd::Preview { values } => {
            let patch = settings_patch(&values)?;
            let body = if patch.is_empty() {
                json!({})
            } else {
                json!({ "settings": patch })
            };
            let preview = client.post("/dpm/preview", &body).await?;
            if json_out {
                print_json(out, &preview)?;
                return Ok(());
            }
            let status = client.get("/dpm").await.unwrap_or(Value::Null);
            let names = names(client, &status, &preview["plan"]).await;
            writeln!(out, "mode: {}", cell(&preview["settings"]["mode"]))?;
            plan_lines(out, &preview["plan"], &names)?;
        }
        DpmCmd::Apply { id } => {
            let task = client
                .post(
                    &format!("/dpm/recommendations/{}/apply", seg(&id)),
                    &json!({}),
                )
                .await?;
            if json_out {
                print_json(out, &task)?;
            } else {
                writeln!(
                    out,
                    "recommendation applied ({} task {})",
                    cell(&task["spec"]["op"]["kind"]),
                    cell(&task["id"])
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::fake_api;

    #[test]
    fn values_are_json_or_strings() {
        let p = settings_patch(&[
            "mode=auto".into(),
            "target_low_pct=40".into(),
            "require_history=false".into(),
        ])
        .unwrap();
        assert_eq!(
            Value::Object(p),
            json!({ "mode": "auto", "target_low_pct": 40, "require_history": false })
        );
        assert!(settings_patch(&["mode".into()]).is_err());
    }

    #[tokio::test]
    async fn status_set_preview_and_apply() {
        let status = json!({
            "settings": { "mode": "recommend" }, "standby": 1, "saved_wh": 280,
            "board": { "cluster_u": 22.4, "hold": "lookahead",
                "skipped": [{ "node": "n1", "code": "leader", "detail": "the Raft leader runs the power manager" }],
                "recommendations": [{ "id": "r1", "action": "wake", "name": "svc03", "node": "n3" }] },
            "nodes": [
                { "node": "n1", "name": "svc01", "phase": "active", "dpm": "auto", "cycles": 0, "saved_wh": 0 },
                { "node": "n3", "name": "svc03", "phase": "standby", "dpm": "auto", "cycles": 1, "saved_wh": 280,
                  "wake_verified": { "method": "wol" } }
            ]
        });
        let (client, seen) = fake_api(move |_, path| match path {
            "/api/v1/dpm" => (200, status.clone()),
            "/api/v1/settings" => (
                200,
                json!({ "spec": { "energy": { "dpm": { "mode": "auto" } } } }),
            ),
            "/api/v1/dpm/preview" => (
                200,
                json!({ "settings": { "mode": "auto" },
                "plan": { "off": { "node": "n3", "reasons": ["idle"] }, "skipped": [] } }),
            ),
            _ => (
                202,
                json!({ "id": "t1", "spec": { "op": { "kind": "node-wake" } } }),
            ),
        })
        .await;
        let mut out = Vec::new();
        dpm(&client, DpmCmd::Status, false, &mut out).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with(
                "mode: recommend  standby: 1  saved: 280 Wh\ncluster load: 22%\nstandby: none (lookahead)\n  svc01: leader — the Raft leader runs the power manager\nrecommendation r1: wake svc03\n"
            ),
            "{text}"
        );
        assert!(text.contains("svc03"), "{text}");
        let mut out = Vec::new();
        dpm(
            &client,
            DpmCmd::Set {
                values: vec!["mode=auto".into()],
            },
            false,
            &mut out,
        )
        .await
        .unwrap();
        dpm(
            &client,
            DpmCmd::Preview {
                values: vec!["mode=auto".into()],
            },
            false,
            &mut out,
        )
        .await
        .unwrap();
        dpm(&client, DpmCmd::Apply { id: "r1".into() }, false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            "dpm settings updated (mode auto)\nmode: auto\nstandby: svc03 (idle)\nrecommendation applied (node-wake task t1)\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[1].line, "PATCH /api/v1/settings HTTP/1.1");
        assert_eq!(
            seen[1].body,
            json!({ "energy": { "dpm": { "mode": "auto" } } })
        );
        assert_eq!(seen[2].body, json!({ "settings": { "mode": "auto" } }));
        assert_eq!(
            seen[4].line,
            "POST /api/v1/dpm/recommendations/r1/apply HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn status_names_nodes_without_power_settings() {
        let status = json!({
            "settings": {}, "standby": 0, "saved_wh": 0, "nodes": [],
            "board": { "cluster_u": 43.4, "hold": "mode_off",
                "skipped": [{ "node": "n1", "code": "leader", "detail": "the Raft leader runs the power manager" }] }
        });
        let (client, _) = fake_api(move |_, path| match path {
            "/api/v1/dpm" => (200, status.clone()),
            _ => (200, json!({ "items": [{ "id": "n1", "name": "svc01" }] })),
        })
        .await;
        let mut out = Vec::new();
        dpm(&client, DpmCmd::Status, false, &mut out).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.ends_with("  svc01: leader — the Raft leader runs the power manager\n"),
            "{text}"
        );
    }
}
