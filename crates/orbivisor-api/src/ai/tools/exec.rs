//! 도구마다 부르는 길과 투영(계획 84 §5.1 표). 여기서 하는 일은 입력을 질의로 옮기고, [`Api`]로 읽고, 투영하는 것뿐이다 —
//! 권한·숨기기는 라우터가 한다. 여러 길을 읽는 도구는 길마다 결과를 따로 싣는다(한 길이 403이어도 나머지는 보인다).

use orbivisor_types::logs::NodeLogSource;
use serde_json::{Value, json};

use super::dispatch::{Api, Done, Failure, Reply};
use super::project::*;
use super::{
    AlertsInput, AuditSearchInput, CapacityInput, CapacityView, ConfigHistoryInput,
    DataProtectionInput, DiagnoseInput, FindKind, FindObjectsInput, FlowsInput, FlowsView,
    GetObjectInput, LogsKind, LogsRun, MetricsInput, MetricsKind, MetricsMode, ObjectKind,
    ProtectionView, Range, ReadLogsInput, TasksInput, ToolCall, TopSort, TopologyInput,
    TopologyView, Window,
};
use crate::ai::evidence::{EvidenceDraft, EvidenceTarget};

type Outcome = Result<Done, Failure>;

fn done(data: Value, evidence: EvidenceDraft) -> Outcome {
    Ok(Done { data, evidence })
}

/// 성공이면 몸, 아니면 실패 문구
fn body(reply: Reply) -> Result<Value, Failure> {
    if reply.ok() {
        Ok(reply.body)
    } else {
        Err(Failure::of(&reply))
    }
}

/// 여러 길을 읽는 도구의 한 조각: 실패는 그 자리에 `{"failed": …}`로 싣는다.
fn part(reply: Reply, project: impl FnOnce(&Value) -> Value) -> Result<Value, Failure> {
    body(reply).map(|v| project(&v))
}

/// 조각들을 한 객체로. 모두 실패했으면 첫 실패가 도구의 결과다.
fn parts<const N: usize>(parts: [(&str, Result<Value, Failure>); N]) -> Result<Value, Failure> {
    if parts.iter().all(|(_, p)| p.is_err())
        && let Some(first) = parts.iter().find_map(|(_, p)| p.clone().err())
    {
        return Err(first);
    }
    Ok(Value::Object(
        parts
            .into_iter()
            .map(|(name, p)| {
                let value = p.unwrap_or_else(|f| json!({ "failed": f.message }));
                (name.to_string(), value)
            })
            .collect(),
    ))
}

fn limit(asked: Option<u32>, default: usize, max: usize) -> usize {
    asked.map_or(default, |n| (n as usize).clamp(1, max))
}

/// 시간 범위를 (시작, 끝) 유닉스 밀리초로. `range`와 `since`/`until`은 함께 쓰지 못한다.
fn window(
    w: &Window,
    default: Option<Range>,
    now: u64,
) -> Result<(Option<u64>, Option<u64>), Failure> {
    let time = |field: &str, value: &str| {
        crate::audit::parse_time(field, value).map_err(|e| Failure::input(e.message))
    };
    match (w.range, &w.since, &w.until) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
            Err(Failure::input("use either range or since/until, not both"))
        }
        (None, None, Some(until)) => {
            // since를 빠뜨린 끝 시각: 거기서 끝나는 기본 길이의 창(작은 모델이 자주 이렇게 부른다)
            let until = time("until", until)?;
            let span = default.unwrap_or(Range::Hour).millis();
            Ok((Some(until.saturating_sub(span)), Some(until)))
        }
        (Some(range), None, None) => Ok((Some(now.saturating_sub(range.millis())), Some(now))),
        (None, Some(since), until) => {
            let from = time("since", since)?;
            let until = until
                .as_deref()
                .map(|u| time("until", u))
                .transpose()?
                .unwrap_or(now);
            if from >= until {
                return Err(Failure::input("since must be before until"));
            }
            Ok((Some(from), Some(until)))
        }
        (None, None, None) => Ok(match default {
            Some(range) => (Some(now.saturating_sub(range.millis())), Some(now)),
            None => (None, None),
        }),
    }
}

fn pair(key: &'static str, value: Option<impl ToString>) -> Option<(&'static str, String)> {
    value.map(|v| (key, v.to_string()))
}

fn query<const N: usize>(
    pairs: [Option<(&'static str, String)>; N],
) -> Vec<(&'static str, String)> {
    pairs.into_iter().flatten().collect()
}

pub(super) async fn run(api: &Api<'_>, call: ToolCall, now: u64) -> Outcome {
    match call {
        ToolCall::ClusterOverview(_) => cluster_overview(api).await,
        ToolCall::FindObjects(input) => find_objects(api, input).await,
        ToolCall::GetObject(input) => get_object(api, input).await,
        ToolCall::Metrics(input) => metrics(api, input, now).await,
        ToolCall::Alerts(input) => alerts(api, input, now).await,
        ToolCall::Tasks(input) => tasks(api, input).await,
        ToolCall::AuditSearch(input) => audit_search(api, input, now).await,
        ToolCall::Capacity(input) => capacity(api, input).await,
        ToolCall::Topology(input) => topology(api, input).await,
        ToolCall::Flows(input) => flows(api, input, now).await,
        ToolCall::Hardware(input) => {
            let v = body(
                api.get("/nodes/{key}/hardware", &[input.node.as_str()], &[])
                    .await,
            )?;
            done(
                project_tree(&v),
                EvidenceDraft::new(
                    "hardware",
                    format!("Hardware health of node {}", input.node),
                    EvidenceTarget::Hardware {
                        node: input.node.clone(),
                    },
                )
                .param("node", input.node),
            )
        }
        ToolCall::ConfigHistory(input) => config_history(api, input, now).await,
        ToolCall::DataProtection(input) => data_protection(api, input).await,
        ToolCall::Diagnose(input) => diagnose(api, input).await,
        ToolCall::ReadLogs(input) => read_logs(api, input, now).await,
        // 제안은 `dispatch::run_tool`이 `proposal.rs`로 보낸다(대화에 저장해야 한다) — 여기로 오지 않는다.
        ToolCall::ProposeChange(_) => Err(Failure::input("proposals are not available here")),
    }
}

async fn cluster_overview(api: &Api<'_>) -> Outcome {
    let (cluster, nodes, capacity, alerts) = tokio::join!(
        api.get("/cluster", &[], &[]),
        api.get("/nodes", &[], &[]),
        api.get("/capacity", &[], &[]),
        api.get("/alerts", &[], &[]),
    );
    let data = parts([
        ("cluster", part(cluster, project_cluster)),
        ("nodes", part(nodes, project_nodes)),
        ("capacity", part(capacity, project_capacity)),
        ("alerts", part(alerts, project_alert_summary)),
    ])?;
    done(
        data,
        EvidenceDraft::new("overview", "Cluster overview", EvidenceTarget::Overview),
    )
}

async fn find_objects(api: &Api<'_>, input: FindObjectsInput) -> Outcome {
    let max = limit(input.limit, 20, 50);
    let query_text = input
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty());
    let kinds: Vec<&str> = input
        .kinds
        .iter()
        .filter_map(|k| match k {
            FindKind::Node => None,
            FindKind::Vm => Some("vm"),
            FindKind::Template => Some("template"),
            FindKind::Network => Some("network"),
            FindKind::Router => Some("router"),
            FindKind::FloatingIp => Some("floating-ip"),
            FindKind::LoadBalancer => Some("load-balancer"),
            FindKind::StoragePool => Some("storage-pool"),
        })
        .collect();
    let want_nodes = input.kinds.is_empty() || input.kinds.contains(&FindKind::Node);
    let want_inventory = input.kinds.is_empty() || !kinds.is_empty();
    let inventory = if want_inventory {
        let q = query([
            pair("q", query_text),
            pair("kinds", (!kinds.is_empty()).then(|| kinds.join(","))),
            pair("limit", Some(max)),
        ]);
        Some(body(api.get("/inventory/search", &[], &q).await).map(|v| project_search(&v)))
    } else {
        None
    };
    let mut node_list = if want_nodes {
        Some(body(api.get("/nodes", &[], &[]).await))
    } else {
        None
    };
    let nodes = node_list.as_ref().map(|read| {
        read.as_ref()
            .map(|v| project_node_hits(v, query_text))
            .map_err(Clone::clone)
    });
    let mut items = Vec::new();
    let mut failures = Vec::new();
    for found in [nodes, inventory].into_iter().flatten() {
        match found {
            Ok(found) => items.extend(found),
            Err(f) => failures.push(f),
        }
    }
    // 읽은 길이 모두 실패했으면 그것이 결과다(권한 없음 등).
    if items.is_empty()
        && let Some(first) = failures.first()
        && failures.len() == usize::from(want_nodes) + usize::from(want_inventory)
    {
        return Err(first.clone());
    }
    let more = items.len().saturating_sub(max);
    items.truncate(max);
    let mut data = json!({ "items": items });
    if more > 0 {
        data["more"] = json!(more);
    }
    if !failures.is_empty() {
        data["partly_failed"] = json!(
            failures
                .iter()
                .map(|f| f.message.as_str())
                .collect::<Vec<_>>()
        );
    }
    // 노드는 이름으로(계획 146): VM 줄이 있으면 노드 목록을 읽는다(찾기가 이미 읽었으면 그것). 표는 읽지 못하면 id 앞
    // 8자, 모델 자료는 볼 수 있는 노드만 `node_name`을 더한다 — 답글이 노드 id를 늘어놓지 않게.
    let wants_names = data["items"]
        .as_array()
        .is_some_and(|items| items.iter().any(|i| i["summary"]["node"].is_string()));
    if wants_names && node_list.is_none() {
        node_list = Some(body(api.get("/nodes", &[], &[]).await));
    }
    let names = node_names(node_list.and_then(Result::ok).as_ref());
    for item in data["items"].as_array_mut().into_iter().flatten() {
        let name = item["summary"]["node"]
            .as_str()
            .and_then(|id| names.get(id));
        if let Some(name) = name.cloned() {
            item["summary"]["node_name"] = json!(name);
        }
    }
    let table = super::table::search_table(&data, &names);
    done(
        data,
        EvidenceDraft::new(
            "inventory_search",
            "Inventory search",
            EvidenceTarget::Inventory,
        )
        .table(table),
    )
}

/// `/nodes` 응답의 노드 id → 이름
fn node_names(nodes: Option<&Value>) -> std::collections::BTreeMap<String, String> {
    nodes
        .and_then(|v| v["items"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|n| {
            Some((
                n["id"].as_str()?.to_string(),
                n["name"].as_str()?.to_string(),
            ))
        })
        .collect()
}

async fn get_object(api: &Api<'_>, input: GetObjectInput) -> Outcome {
    let (kind, template, label) = match input.kind {
        ObjectKind::Vm => ("vm", "/vms/{key}", "VM"),
        ObjectKind::Node => ("node", "/nodes/{key}", "Node"),
        ObjectKind::StoragePool => ("storage_pool", "/storage-pools/{key}", "Storage pool"),
        ObjectKind::Network => ("network", "/networks/{key}", "Network"),
        ObjectKind::HaGroup => ("ha_group", "/ha-groups/{key}", "HA group"),
    };
    let v = body(api.get(template, &[input.name.as_str()], &[]).await)?;
    let mut data = match input.kind {
        ObjectKind::Vm => project_vm(&v),
        ObjectKind::Node => project_node(&v),
        _ => project_resource(kind, &v),
    };
    if input.kind == ObjectKind::Vm
        && let Some(id) = data["node_id"].as_str().map(str::to_string)
        && let Ok(nodes) = body(api.get("/nodes", &[], &[]).await)
        && let Some(name) = node_names(Some(&nodes)).remove(&id)
    {
        data["node_name"] = json!(name);
    }
    if input.kind == ObjectKind::Vm && input.guest {
        let guest = api
            .get("/vms/{key}/guest", &[input.name.as_str()], &[])
            .await;
        data["guest"] =
            part(guest, project_guest).unwrap_or_else(|f| json!({ "failed": f.message }));
    }
    let name = v["name"].as_str().unwrap_or(&input.name).to_string();
    done(
        data,
        EvidenceDraft::new(
            "object",
            format!("{label} {name}"),
            EvidenceTarget::Object {
                kind,
                name: name.clone(),
            },
        )
        .param("kind", kind)
        .param("name", name)
        .object(v["id"].as_str()),
    )
}

async fn metrics(api: &Api<'_>, input: MetricsInput, now: u64) -> Outcome {
    if input.mode == MetricsMode::Top {
        return top_vms(api, input).await;
    }
    let (Some(kind), Some(name)) = (input.kind, input.name.as_deref()) else {
        return Err(Failure::input("history needs kind and name"));
    };
    let w = Window {
        range: input.range,
        since: input.since.clone(),
        until: input.until.clone(),
    };
    let (from, until) = window(&w, Some(Range::Day), now)?;
    let (kind, template, label) = match kind {
        MetricsKind::Vm => ("vm", "/vms/{key}/metrics/history", "VM"),
        MetricsKind::Node => ("node", "/nodes/{key}/metrics/history", "Node"),
        MetricsKind::StoragePool => (
            "storage_pool",
            "/storage-pools/{key}/metrics/history",
            "Storage pool",
        ),
    };
    let q = query([
        pair("from", from),
        pair("until", until),
        pair("points", Some(360)),
    ]);
    let v = body(api.get(template, &[name], &q).await)?;
    done(
        project_history(&v, &input.fields),
        EvidenceDraft::new(
            "metrics",
            format!("{label} {name} metrics"),
            EvidenceTarget::Metrics {
                kind,
                name: name.to_string(),
            },
        )
        .param("kind", kind)
        .param("name", name)
        .range(from, until),
    )
}

async fn top_vms(api: &Api<'_>, input: MetricsInput) -> Outcome {
    let max = limit(input.limit, 10, 25);
    // 사용량의 `node`는 id다 — 이름으로 물었으면 노드를 읽어 id를 찾는다(노드를 볼 수 없으면 그 실패가 결과다).
    let node = match &input.node {
        Some(node) => {
            let v = body(api.get("/nodes/{key}", &[node.as_str()], &[]).await)?;
            v["id"].as_str().map(str::to_string)
        }
        None => None,
    };
    let sort = match input.sort {
        TopSort::Cpu => "cpu",
        TopSort::Memory => "memory",
        TopSort::DiskIo => "disk_io",
        TopSort::Network => "network",
    };
    let fetch = if node.is_some() { 100 } else { max };
    let q = query([pair("sort", Some(sort)), pair("limit", Some(fetch))]);
    let v = body(api.get("/metrics/vms", &[], &q).await)?;
    done(
        project_top(&v, node.as_deref(), max),
        EvidenceDraft::new(
            "top_vms",
            format!("VMs by {sort} now"),
            EvidenceTarget::TopVms,
        )
        .param("sort", sort),
    )
}

async fn alerts(api: &Api<'_>, input: AlertsInput, now: u64) -> Outcome {
    let max = limit(input.limit, 50, 100);
    let w = Window {
        range: input.range,
        since: input.since,
        until: input.until,
    };
    if !input.history {
        if w != Window::default() {
            return Err(Failure::input("a time window needs history=true"));
        }
        let v = body(api.get("/alerts", &[], &[]).await)?;
        let data = project_alerts(&v, max);
        let table = super::table::alerts_table(&data);
        return done(
            data,
            EvidenceDraft::new(
                "alerts",
                "Active alerts",
                EvidenceTarget::Alerts { history: false },
            )
            .table(table),
        );
    }
    let (from, until) = window(&w, Some(Range::Day), now)?;
    let q = query([
        pair("since", from),
        pair("until", until),
        pair("limit", Some(max + 1)),
    ]);
    let v = body(api.get("/alerts/history", &[], &q).await)?;
    let data = project_alert_history(&v, max);
    let table = super::table::alert_history_table(&data);
    done(
        data,
        EvidenceDraft::new(
            "alert_history",
            "Alert history",
            EvidenceTarget::Alerts { history: true },
        )
        .range(from, until)
        .table(table),
    )
}

async fn tasks(api: &Api<'_>, input: TasksInput) -> Outcome {
    if let Some(id) = &input.id {
        let v = body(api.get("/tasks/{key}", &[id.as_str()], &[]).await)?;
        let id = v["id"].as_str().unwrap_or(id).to_string();
        return done(
            project_task(&v),
            EvidenceDraft::new(
                "task",
                format!("Task {id}"),
                EvidenceTarget::Task { id: id.clone() },
            )
            .param("id", &id)
            .object(Some(&id)),
        );
    }
    let v = body(api.get("/tasks", &[], &[]).await)?;
    let data = project_tasks(
        &v,
        input.state.as_deref(),
        input.op.as_deref(),
        input.target.as_deref(),
        limit(input.limit, 20, 50),
    );
    let table = super::table::tasks_table(&data);
    done(
        data,
        EvidenceDraft::new("tasks", "Tasks", EvidenceTarget::Tasks).table(table),
    )
}

async fn audit_search(api: &Api<'_>, input: AuditSearchInput, now: u64) -> Outcome {
    let max = limit(input.limit, 50, 100);
    let w = Window {
        range: input.range,
        since: input.since,
        until: input.until,
    };
    let (from, until) = window(&w, Some(Range::Day), now)?;
    let q = query([
        pair("since", from),
        pair("until", until),
        pair("user", input.user.as_deref()),
        pair("action", input.action.as_deref()),
        pair("node", input.node.as_deref()),
        pair("limit", Some(max)),
    ]);
    let v = body(api.get("/audit", &[], &q).await)?;
    done(
        project_audit(&v, max),
        EvidenceDraft::new(
            "audit",
            "Audit log",
            EvidenceTarget::Audit {
                user: input.user,
                action: input.action,
            },
        )
        .range(from, until),
    )
}

async fn capacity(api: &Api<'_>, input: CapacityInput) -> Outcome {
    match input.view {
        CapacityView::Forecast => {
            let q = query([pair("window", input.window_days)]);
            let v = body(api.get("/forecast", &[], &q).await)?;
            done(
                project_forecast(&v),
                EvidenceDraft::new(
                    "forecast",
                    "Capacity forecast",
                    EvidenceTarget::Capacity { tab: "forecast" },
                ),
            )
        }
        CapacityView::HaReadiness => {
            let v = body(api.get("/ha/readiness", &[], &[]).await)?;
            done(
                project_readiness(&v),
                EvidenceDraft::new(
                    "ha_readiness",
                    "HA readiness (N+1)",
                    EvidenceTarget::Capacity { tab: "ha" },
                ),
            )
        }
        CapacityView::Simulate => {
            let mut steps = Vec::new();
            if let Some(node) = &input.drain_node {
                steps.push(json!({ "drain": { "node": node } }));
            }
            if !input.fail_nodes.is_empty() {
                steps.push(json!({ "fail": { "nodes": input.fail_nodes } }));
            }
            if steps.is_empty() {
                return Err(Failure::input("simulate needs drain_node or fail_nodes"));
            }
            let request = json!({ "steps": steps, "readiness": true, "use_load": true });
            let v = body(api.post("/simulate", &[], request).await)?;
            done(
                project_simulation(&v),
                EvidenceDraft::new(
                    "simulation",
                    "Simulation",
                    EvidenceTarget::Capacity { tab: "simulate" },
                ),
            )
        }
        CapacityView::Recommendations => {
            let v = body(api.get("/placement/recommendations", &[], &[]).await)?;
            done(
                project_recommendations(&v),
                EvidenceDraft::new(
                    "placement",
                    "Placement recommendations",
                    EvidenceTarget::PlacementRecommendations,
                ),
            )
        }
    }
}

async fn topology(api: &Api<'_>, input: TopologyInput) -> Outcome {
    match input.view {
        TopologyView::Physical => {
            let v = body(api.get("/topology/physical", &[], &[]).await)?;
            done(
                project_tree(&v),
                EvidenceDraft::new(
                    "physical_topology",
                    "Physical topology",
                    EvidenceTarget::PhysicalTopology,
                ),
            )
        }
        TopologyView::Network => {
            let v = body(api.get("/network-topology", &[], &[]).await)?;
            done(
                project_tree(&v),
                EvidenceDraft::new(
                    "network_topology",
                    "Network topology",
                    EvidenceTarget::NetworkTopology,
                ),
            )
        }
        TopologyView::Node => {
            let Some(node) = input.node else {
                return Err(Failure::input("view=node needs node"));
            };
            let v = body(
                api.get("/nodes/{key}/topology", &[node.as_str()], &[])
                    .await,
            )?;
            done(
                project_tree(&v),
                EvidenceDraft::new(
                    "numa",
                    format!("NUMA topology of node {node}"),
                    EvidenceTarget::NodeTopology { node: node.clone() },
                )
                .param("node", node),
            )
        }
    }
}

/// enum 값의 API 글(`in`·`vm_pair`)
fn wire(v: impl serde::Serialize) -> Option<String> {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
}

async fn flows(api: &Api<'_>, input: FlowsInput, now: u64) -> Outcome {
    let w = Window {
        range: input.range,
        since: input.since,
        until: input.until,
    };
    let (from, until) = window(&w, Some(Range::Day), now)?;
    match input.view {
        FlowsView::Flows => {
            let max = limit(input.limit, 25, 100);
            let q = query([
                pair("vm", input.vm.as_deref()),
                pair("folder", input.folder.as_deref()),
                pair("network", input.network.as_deref()),
                pair("security_group", input.security_group.as_deref()),
                pair("from", from),
                pair("to", until),
                pair("dir", input.dir.and_then(wire)),
                pair("verdict", input.verdict.as_deref()),
                pair("proto", input.proto.as_deref()),
                pair("port", input.port),
                pair("group_by", input.group_by.and_then(wire)),
                pair("limit", Some(max)),
            ]);
            let v = body(api.get("/flows", &[], &q).await)?;
            let mut evidence = EvidenceDraft::new(
                "flows",
                "Recorded flows",
                EvidenceTarget::Flows {
                    vm: input.vm.clone(),
                    security_group: input.security_group.clone(),
                },
            )
            .range(from, until);
            if let Some(vm) = input.vm {
                evidence = evidence.param("vm", vm);
            }
            done(project_flows(&v, max), evidence)
        }
        FlowsView::Hits => {
            let Some(group) = input.security_group else {
                return Err(Failure::input("view=hits needs security_group"));
            };
            let q = query([pair("from", from), pair("to", until)]);
            let v = body(
                api.get("/security-groups/{key}/hits", &[group.as_str()], &q)
                    .await,
            )?;
            done(
                project_tree(&v),
                EvidenceDraft::new(
                    "rule_hits",
                    format!("Rule hits of security group {group}"),
                    EvidenceTarget::Object {
                        kind: "security_group",
                        name: group.clone(),
                    },
                )
                .range(from, until)
                .param("group", group),
            )
        }
    }
}

async fn config_history(api: &Api<'_>, input: ConfigHistoryInput, now: u64) -> Outcome {
    let max = limit(input.limit, 20, 50);
    let target = EvidenceTarget::History {
        kind: input.kind.clone(),
        key: input.name.clone(),
    };
    match (&input.kind, &input.name, input.revision) {
        (Some(kind), Some(name), Some(revision)) => {
            let revision = revision.to_string();
            let v = body(
                api.get(
                    "/history/{kind}/{key}/{revision}",
                    &[kind.as_str(), name.as_str(), revision.as_str()],
                    &[],
                )
                .await,
            )?;
            done(
                project_history_detail(&v),
                EvidenceDraft::new(
                    "change",
                    format!("Change {revision} of {kind} {name}"),
                    target,
                )
                .param("revision", &revision)
                .param("kind", kind)
                .param("name", name),
            )
        }
        (_, _, Some(_)) => Err(Failure::input("revision needs kind and name")),
        (None, Some(_), None) => Err(Failure::input("name needs kind")),
        (Some(kind), Some(name), None) => {
            let v = body(
                api.get(
                    "/history/{kind}/{key}",
                    &[kind.as_str(), name.as_str()],
                    &[],
                )
                .await,
            )?;
            done(
                project_history_list(&v, max),
                EvidenceDraft::new("history", format!("History of {kind} {name}"), target)
                    .param("kind", kind)
                    .param("name", name),
            )
        }
        (kind, None, None) => {
            let w = Window {
                range: input.range,
                since: input.since.clone(),
                until: input.until.clone(),
            };
            let (from, until) = window(&w, None, now)?;
            let q = query([
                pair("kind", kind.as_deref()),
                pair("user", input.user.as_deref()),
                pair("since", from),
                pair("until", until),
                pair("limit", Some(max)),
            ]);
            let v = body(api.get("/history", &[], &q).await)?;
            done(
                project_history_list(&v, max),
                EvidenceDraft::new("config_history", "Configuration history", target)
                    .range(from, until),
            )
        }
    }
}

async fn data_protection(api: &Api<'_>, input: DataProtectionInput) -> Outcome {
    match input.view {
        ProtectionView::Backups => {
            let q = query([pair("vm", input.vm.as_deref())]);
            let v = body(api.get("/backups", &[], &q).await)?;
            done(
                project_backups(&v),
                EvidenceDraft::new("backups", "Backups", EvidenceTarget::Backups),
            )
        }
        ProtectionView::BackupJobs => {
            let v = body(api.get("/backup-jobs", &[], &[]).await)?;
            done(
                project_resources("backup-job", &v, 30),
                EvidenceDraft::new("backup_jobs", "Backup jobs", EvidenceTarget::BackupJobs),
            )
        }
        ProtectionView::DrPlans => {
            let v = body(api.get("/dr-plans", &[], &[]).await)?;
            done(
                project_resources("dr-plan", &v, 30),
                EvidenceDraft::new("dr_plans", "DR plans", EvidenceTarget::DrPlans),
            )
        }
        ProtectionView::DrReport => {
            let Some(plan) = input.plan else {
                return Err(Failure::input("view=dr_report needs plan"));
            };
            let v = body(
                api.get("/dr-plans/{key}/report", &[plan.as_str()], &[])
                    .await,
            )?;
            done(
                project_dr_report(&v),
                EvidenceDraft::new(
                    "dr_report",
                    format!("DR report of plan {plan}"),
                    EvidenceTarget::DrPlan { name: plan.clone() },
                )
                .param("plan", plan),
            )
        }
    }
}

/// 원인 찾기(계획 138-4): `GET /diagnose`를 그 사용자로 — 권한·거르기·로그 가림·속도 제한·감사는 처리기가 한다.
async fn diagnose(api: &Api<'_>, input: DiagnoseInput) -> Outcome {
    let kind = input.kind.as_str();
    let q = query([
        pair("kind", Some(kind)),
        pair("id", Some(input.id.as_str())),
        pair("at", input.at.as_deref()),
    ]);
    let v = body(api.get("/diagnose", &[], &q).await)?;
    let name = v["target"]["name"]
        .as_str()
        .unwrap_or(&input.id)
        .to_string();
    let target_id = v["target"]["id"].as_str().map(str::to_string);
    let at = v["at"].as_u64();
    done(
        project_diagnosis(&v),
        EvidenceDraft::new(
            "diagnose",
            format!("Diagnosis of {kind} {name}"),
            EvidenceTarget::Diagnose {
                kind,
                id: input.id,
                at,
            },
        )
        .param("kind", kind)
        .param("name", name)
        .range(v["window"]["from"].as_u64(), v["window"]["to"].as_u64())
        .object(target_id.as_deref()),
    )
}

/// 로그 줄(계획 138-4): 노드는 `GET /nodes/{key}/logs`(루트 `cluster.admin` — 경로표), VM은 `GET /vms/{key}/logs`의 QEMU
/// 로그만(`vm.console` — 직렬 콘솔은 고를 수 없다). 가림·속도 제한·감사는 처리기가 한다. 많아야 200줄.
async fn read_logs(api: &Api<'_>, input: ReadLogsInput, now: u64) -> Outcome {
    let max = limit(input.limit, 100, MAX_LOG_LINES);
    match input.kind {
        LogsKind::Node => {
            if input.run.is_some() {
                return Err(Failure::input("run is only for kind=vm"));
            }
            let w = Window {
                range: input.range,
                since: input.since,
                until: input.until,
            };
            let (from, until) = window(&w, None, now)?;
            let source = input.source.unwrap_or(NodeLogSource::Orbivisord).as_str();
            let level = input.level.unwrap_or_default().as_str();
            let q = query([
                pair("source", Some(source)),
                pair("level", Some(level)),
                pair("since", from),
                pair("until", until),
                pair("limit", Some(max)),
                pair("search", input.search.as_deref().filter(|s| !s.is_empty())),
            ]);
            let v = body(
                api.get("/nodes/{key}/logs", &[input.name.as_str()], &q)
                    .await,
            )?;
            let node = v["node"].as_str().unwrap_or(&input.name).to_string();
            done(
                project_node_logs(&v, &node, source, max),
                EvidenceDraft::new(
                    "node_logs",
                    format!("Logs of node {node} ({source})"),
                    EvidenceTarget::NodeLogs {
                        node: node.clone(),
                        source,
                    },
                )
                .param("node", node)
                .param("source", source)
                .range(from, until),
            )
        }
        LogsKind::Vm => {
            if input.source.is_some()
                || input.level.is_some()
                || input.search.is_some()
                || input.range.is_some()
                || input.since.is_some()
                || input.until.is_some()
            {
                return Err(Failure::input(
                    "kind=vm takes only name, run and limit (source, level, search and time are for nodes)",
                ));
            }
            let kind = match input.run.unwrap_or_default() {
                LogsRun::Current => "qemu",
                LogsRun::Previous => "qemu_previous",
            };
            let q = query([
                pair("kind", Some(kind)),
                pair("tail_bytes", Some(VM_LOG_TAIL_BYTES)),
            ]);
            let v = body(api.get("/vms/{key}/logs", &[input.name.as_str()], &q).await)?;
            done(
                project_vm_log(&v, &input.name, max),
                EvidenceDraft::new(
                    "vm_logs",
                    format!("QEMU log of VM {}", input.name),
                    EvidenceTarget::VmLogs {
                        vm: input.name.clone(),
                    },
                )
                .param("vm", input.name),
            )
        }
    }
}

/// VM QEMU 로그에서 읽는 끝 바이트(200줄에 넉넉하다 — 결과 크기는 `max_tool_result_bytes`가 다시 줄인다)
const VM_LOG_TAIL_BYTES: u64 = 64 << 10;

#[cfg(test)]
mod tests {
    use orbivisor_types::ai::AiToolStatus;

    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    fn w(range: Option<Range>, since: Option<&str>, until: Option<&str>) -> Window {
        Window {
            range,
            since: since.map(str::to_string),
            until: until.map(str::to_string),
        }
    }

    #[test]
    fn windows() {
        assert_eq!(
            window(&w(None, None, None), None, NOW).unwrap(),
            (None, None)
        );
        assert_eq!(
            window(&w(None, None, None), Some(Range::Day), NOW).unwrap(),
            (Some(NOW - 86_400_000), Some(NOW))
        );
        assert_eq!(
            window(&w(Some(Range::Hour), None, None), Some(Range::Day), NOW).unwrap(),
            (Some(NOW - 3_600_000), Some(NOW))
        );
        assert_eq!(
            window(&w(None, Some("2026-12-01T00:00:00Z"), None), None, NOW).unwrap(),
            (Some(1_796_083_200_000), Some(NOW))
        );
        assert_eq!(
            window(
                &w(
                    None,
                    Some("2026-12-01T00:00:00Z"),
                    Some("2026-12-01T01:00:00+09:00")
                ),
                None,
                NOW
            )
            .unwrap_err()
            .message,
            "since must be before until"
        );
        // until만 주면 거기서 끝나는 창: 도구의 기본 길이, 없으면 한 시간(작은 모델이 since를 자주 빠뜨림)
        assert_eq!(
            window(&w(None, None, Some("2026-12-01T00:00:00Z")), None, NOW).unwrap(),
            (Some(1_796_083_200_000 - 3_600_000), Some(1_796_083_200_000))
        );
        assert_eq!(
            window(
                &w(None, None, Some("2026-12-01T00:00:00Z")),
                Some(Range::Day),
                NOW
            )
            .unwrap(),
            (
                Some(1_796_083_200_000 - 86_400_000),
                Some(1_796_083_200_000)
            )
        );
        for bad in [
            w(None, None, Some("tomorrow")),
            w(Some(Range::Hour), Some("2026-12-01T00:00:00Z"), None),
            w(Some(Range::Hour), None, Some("2026-12-01T00:00:00Z")),
            w(None, Some("yesterday"), None),
        ] {
            let f = window(&bad, None, NOW).unwrap_err();
            assert_eq!(f.status, AiToolStatus::Error, "{bad:?}");
        }
    }

    #[test]
    fn parts_keep_what_was_readable() {
        let denied = || {
            Err(Failure {
                status: AiToolStatus::Forbidden,
                message: "permission denied".into(),
                rest: None,
                end_turn: false,
            })
        };
        let some = parts([("a", Ok(json!(1))), ("b", denied())]).unwrap();
        assert_eq!(
            some,
            json!({ "a": 1, "b": { "failed": "permission denied" } })
        );
        let none = parts([("a", denied()), ("b", denied())]).unwrap_err();
        assert_eq!(none.status, AiToolStatus::Forbidden);
    }
}
