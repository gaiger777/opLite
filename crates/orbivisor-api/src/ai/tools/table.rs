//! 근거 표(계획 146): 목록 도구가 투영한 자료(`{"items": […], "more": n}`)에서 사용자에게 보일 표를 짓는 순수 함수들. 투영처럼
//! **빼기만** 한다 — 그 사용자가 REST로 받은 값의 부분이다. 표는 근거에 붙어 사용자에게만 가고 모델에게는 가지 않는다.

use std::collections::BTreeMap;

use orbivisor_types::ai::{AiCellKind, AiTable, AiTableColumn, AiTableRow};
use serde_json::Value;

use crate::ai::evidence::{EvidenceTarget, href};

/// 표 하나의 줄 상한
pub const MAX_ROWS: usize = 50;
/// 셀 하나의 글자 상한(넘으면 `…`로 끝난다)
pub const MAX_CELL: usize = 200;

/// 줄에서 셀 값을 꺼내는 함수
type Getter<'a> = Box<dyn Fn(&Value) -> Option<String> + 'a>;

/// 칸 하나: 이름과 줄에서 값을 꺼내는 함수
struct Col<'a> {
    code: &'static str,
    label: &'static str,
    kind: AiCellKind,
    get: Getter<'a>,
}

fn col<'a>(
    code: &'static str,
    label: &'static str,
    kind: AiCellKind,
    get: impl Fn(&Value) -> Option<String> + 'a,
) -> Col<'a> {
    Col {
        code,
        label,
        kind,
        get: Box::new(get),
    }
}

/// 값을 셀 글로(글·숫자·참거짓; 빈 글·목록·객체는 없음). [`MAX_CELL`]자에서 자른다.
fn cell(v: &Value) -> Option<String> {
    let text = match v {
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    Some(cut(text))
}

fn cut(text: String) -> String {
    if text.chars().count() <= MAX_CELL {
        return text;
    }
    let mut short: String = text.chars().take(MAX_CELL - 1).collect();
    short.push('…');
    short
}

fn field(key: &'static str) -> impl Fn(&Value) -> Option<String> {
    move |row: &Value| cell(&row[key])
}

/// 칸들로 표를 짓는다. 모든 줄이 빈 칸은 뺀다. 줄이 없으면 `None`.
fn build(
    data: &Value,
    cols: Vec<Col<'_>>,
    link: impl Fn(&Value) -> Option<String>,
) -> Option<AiTable> {
    let items = data["items"].as_array().map_or(&[][..], Vec::as_slice);
    if items.is_empty() {
        return None;
    }
    let shown = &items[..items.len().min(MAX_ROWS)];
    let values: Vec<Vec<Option<String>>> = shown
        .iter()
        .map(|row| cols.iter().map(|c| (c.get)(row)).collect())
        .collect();
    let keep: Vec<usize> = (0..cols.len())
        .filter(|&i| values.iter().any(|row| row[i].is_some()))
        .collect();
    let columns = keep
        .iter()
        .map(|&i| AiTableColumn {
            code: cols[i].code.into(),
            label: cols[i].label.into(),
            kind: cols[i].kind,
        })
        .collect();
    let rows = shown
        .iter()
        .zip(values)
        .map(|(row, cells)| AiTableRow {
            cells: keep.iter().map(|&i| cells[i].clone()).collect(),
            href: link(row),
        })
        .collect();
    let more = data["more"].as_u64().unwrap_or(0) + (items.len() - shown.len()) as u64;
    Some(AiTable {
        columns,
        rows,
        more,
    })
}

fn object_href(kind: &'static str, name: &str) -> String {
    href(
        &EvidenceTarget::Object {
            kind,
            name: name.to_string(),
        },
        None,
        None,
    )
}

/// 찾기 결과(`find_objects`): VM 상태와 노드 상태는 칸을 나눈다(칸마다 값의 종류가 하나). `nodes`는 노드 id → 이름(모르면 id
/// 앞 8자).
pub fn search_table(data: &Value, nodes: &BTreeMap<String, String>) -> Option<AiTable> {
    let is_node = |row: &Value| row["kind"] == "node";
    let cols = vec![
        col("kind", "Kind", AiCellKind::ObjectKind, field("kind")),
        col("name", "Name", AiCellKind::Text, field("name")),
        col("phase", "State", AiCellKind::VmPhase, move |row| {
            (!is_node(row))
                .then(|| cell(&row["summary"]["phase"]))
                .flatten()
        }),
        col(
            "node_state",
            "Node state",
            AiCellKind::NodeState,
            move |row| is_node(row).then(|| node_state(row)),
        ),
        col("node", "Node", AiCellKind::Text, move |row| {
            let id = row["summary"]["node"].as_str()?;
            Some(match nodes.get(id) {
                Some(name) => cut(name.clone()),
                None => id.chars().take(8).collect(),
            })
        }),
        col("vcpus", "vCPUs", AiCellKind::Number, move |row| {
            if is_node(row) {
                cell(&row["cpus"])
            } else {
                cell(&row["summary"]["vcpus"])
            }
        }),
        col(
            "memory_mib",
            "Memory (MiB)",
            AiCellKind::Number,
            move |row| {
                if is_node(row) {
                    cell(&row["memory_mib"])
                } else {
                    cell(&row["summary"]["memory_mib"])
                }
            },
        ),
    ];
    build(data, cols, |row| {
        let name = row["name"].as_str()?;
        match row["kind"].as_str()? {
            "vm" | "template" => Some(object_href("vm", name)),
            "node" => Some(object_href("node", name)),
            "storage-pool" => Some(object_href("storage_pool", name)),
            "network" => Some(object_href("network", name)),
            _ => None,
        }
    })
}

/// 노드 줄의 상태 낱말(인벤토리의 `state`와 같은 순서: 증인 → 유지 보수 → 온라인·오프라인)
fn node_state(row: &Value) -> String {
    if row["witness"] == true {
        "witness"
    } else if row["maintenance"] == true {
        "maintenance"
    } else if row["online"] == true {
        "online"
    } else {
        "offline"
    }
    .into()
}

/// 경보 대상의 이름(없으면 노드)
fn subject(row: &Value) -> Option<String> {
    let s = &row["subject"];
    if s.is_string() {
        return cell(s);
    }
    cell(&s["name"]).or_else(|| cell(&s["node"]))
}

/// 활성 경보(`alerts`)
pub fn alerts_table(data: &Value) -> Option<AiTable> {
    let cols = vec![
        col(
            "severity",
            "Severity",
            AiCellKind::AlertSeverity,
            field("severity"),
        ),
        col("rule", "Rule", AiCellKind::Text, field("rule")),
        col("subject", "Subject", AiCellKind::Text, subject),
        col("state", "State", AiCellKind::AlertState, field("state")),
        col("since", "Since", AiCellKind::Time, field("since")),
        col("value", "Value", AiCellKind::Number, field("value")),
    ];
    build(data, cols, |_| None)
}

/// 알림 기록(`alerts` history)
pub fn alert_history_table(data: &Value) -> Option<AiTable> {
    let cols = vec![
        col("at", "At", AiCellKind::Time, field("at")),
        col("rule", "Rule", AiCellKind::Text, field("rule")),
        col("subject", "Subject", AiCellKind::Text, subject),
        col("state", "State", AiCellKind::AlertState, field("state")),
    ];
    build(data, cols, |_| None)
}

/// Task 목록(`tasks`)
pub fn tasks_table(data: &Value) -> Option<AiTable> {
    let cols = vec![
        col("op", "Operation", AiCellKind::Text, field("op")),
        col("target", "Target", AiCellKind::Text, field("target")),
        col("state", "State", AiCellKind::TaskState, field("state")),
        col(
            "started_at",
            "Started",
            AiCellKind::Time,
            field("started_at"),
        ),
        col("error", "Error", AiCellKind::Text, field("error")),
    ];
    build(data, cols, |row| {
        let id = row["id"].as_str()?;
        Some(href(&EvidenceTarget::Task { id: id.into() }, None, None))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn codes(t: &AiTable) -> Vec<&str> {
        t.columns.iter().map(|c| c.code.as_str()).collect()
    }

    fn cells(t: &AiTable, row: usize) -> Vec<Option<&str>> {
        t.rows[row].cells.iter().map(Option::as_deref).collect()
    }

    #[test]
    fn search_mixed_rows_split_state_columns() {
        let data = json!({ "items": [
            { "kind": "node", "name": "node1", "id": "n-1", "online": true, "cpus": 4, "memory_mib": 8192 },
            { "kind": "vm", "name": "web", "id": "v-1",
              "summary": { "phase": "running", "node": "n-1", "vcpus": 1, "memory_mib": 512 } },
            { "kind": "vm", "name": "db", "id": "v-2",
              "summary": { "phase": "stopped", "node": "0123456789ab-unknown" } },
            { "kind": "network", "name": "lan", "id": "x-1", "summary": {} },
        ]});
        let nodes = BTreeMap::from([("n-1".to_string(), "node1".to_string())]);
        let t = search_table(&data, &nodes).unwrap();
        assert_eq!(
            codes(&t),
            [
                "kind",
                "name",
                "phase",
                "node_state",
                "node",
                "vcpus",
                "memory_mib"
            ]
        );
        assert_eq!(
            cells(&t, 0),
            [
                Some("node"),
                Some("node1"),
                None,
                Some("online"),
                None,
                Some("4"),
                Some("8192")
            ]
        );
        assert_eq!(
            cells(&t, 1),
            [
                Some("vm"),
                Some("web"),
                Some("running"),
                None,
                Some("node1"),
                Some("1"),
                Some("512")
            ]
        );
        assert_eq!(cells(&t, 2)[4], Some("01234567"));
        assert_eq!(t.rows[0].href.as_deref(), Some("/nodes/node1"));
        assert_eq!(t.rows[1].href.as_deref(), Some("/vms/web"));
        assert_eq!(t.rows[3].href.as_deref(), Some("/networks"));
        assert_eq!(t.columns[2].kind, AiCellKind::VmPhase);
        assert_eq!(t.more, 0);
    }

    #[test]
    fn empty_columns_and_lists_are_dropped() {
        let data = json!({ "items": [{ "kind": "vm", "name": "web", "summary": { "phase": "running" } }] });
        assert_eq!(
            codes(&search_table(&data, &BTreeMap::new()).unwrap()),
            ["kind", "name", "phase"]
        );
        assert_eq!(
            search_table(&json!({ "items": [] }), &BTreeMap::new()),
            None
        );
        assert_eq!(tasks_table(&json!({})), None);
    }

    #[test]
    fn rows_are_capped_and_counted() {
        let items: Vec<Value> = (0..60)
            .map(|i| json!({ "op": "vm-start", "id": format!("t{i}") }))
            .collect();
        let t = tasks_table(&json!({ "items": items, "more": 7 })).unwrap();
        assert_eq!(t.rows.len(), MAX_ROWS);
        assert_eq!(t.more, 10 + 7);
        assert_eq!(t.rows[0].href.as_deref(), Some("/tasks?task=t0"));
    }

    #[test]
    fn long_cells_are_cut() {
        let long = "가".repeat(MAX_CELL + 1);
        let t = tasks_table(&json!({ "items": [{ "op": "vm-start", "error": long }] })).unwrap();
        let error = t.rows[0].cells[1].as_deref().unwrap();
        assert_eq!(error.chars().count(), MAX_CELL);
        assert!(error.ends_with('…'));
        let exact = "a".repeat(MAX_CELL);
        let t = tasks_table(&json!({ "items": [{ "op": exact }] })).unwrap();
        assert_eq!(t.rows[0].cells[0].as_deref(), Some(exact.as_str()));
    }

    #[test]
    fn alerts_and_history_columns() {
        let t = alerts_table(&json!({ "items": [{
            "severity": "critical", "rule": "cpu", "state": "firing", "since": 1000,
            "subject": { "kind": "vm", "name": "web" }, "value": 97.5
        }]}))
        .unwrap();
        assert_eq!(
            codes(&t),
            ["severity", "rule", "subject", "state", "since", "value"]
        );
        assert_eq!(
            cells(&t, 0),
            [
                Some("critical"),
                Some("cpu"),
                Some("web"),
                Some("firing"),
                Some("1000"),
                Some("97.5")
            ]
        );
        assert_eq!(t.columns[4].kind, AiCellKind::Time);
        let t = alert_history_table(&json!({ "items": [{
            "at": 5, "rule": "cpu", "subject": "web", "state": "resolved", "ok": true
        }, {
            "at": 6, "rule": "node", "subject": { "node": "node2" }, "state": "firing"
        }]}))
        .unwrap();
        assert_eq!(codes(&t), ["at", "rule", "subject", "state"]);
        assert_eq!(cells(&t, 0)[2], Some("web"));
        assert_eq!(cells(&t, 1)[2], Some("node2"));
    }
}
