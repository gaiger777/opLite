//! 투영(계획 84 §5.3): API 응답 JSON에서 필요한 칸만 남기는 순수 함수들. 투영은 **빼기만** 한다 — 응답에 없는 것을
//! 더하지 않으므로 도구 결과는 같은 사용자가 REST로 받는 것의 부분이다. 목록은 최대 N개 + `more`, 시계열은 통계·변화점 +
//! 120점 이하, 결과 전체는 [`envelope`]가 바이트 상한에 맞춘다(자르면 `truncated`·`hint`).

use serde_json::{Map, Value, json};

/// 목록 하나의 기본 상한
const LIST_CAP: usize = 20;
/// 일반 줄이기([`compact`])의 깊이 상한
const MAX_DEPTH: usize = 7;
/// 시계열 하나의 점 수 상한
pub const MAX_POINTS: usize = 120;
/// 한 결과의 시계열 점 수 합(시리즈가 많으면 시리즈마다 덜 준다)
const POINT_BUDGET: usize = 480;
/// 변화점 수의 상한
const MAX_CHANGE_POINTS: usize = 5;

/// 모델에게 쓸모없거나(리비전·지문) 크거나(백업에 든 VM 설정) 내보내지 않을(cloud-init 사용자 자료) 칸
const DROP_KEYS: &[&str] = &[
    "ca_fingerprint",
    "cloud_init",
    "features",
    "firmware_copies",
    "firmware_epoch",
    "known_ports",
    "labels",
    "ovn_ca_fingerprint",
    "pid",
    "revision",
    "tpm_sha256",
    "vm_spec",
];

/// 점 찍은 경로의 값(없으면 `null`)
fn at<'a>(v: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(v, |v, key| &v[key])
}

fn empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

/// 빈 값(`null`·빈 글·빈 목록)을 뺀 객체
fn obj<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .filter(|(_, v)| !empty(v))
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// `v`에서 `paths`의 칸만(끝 이름으로) 남긴 객체
fn pick(v: &Value, paths: &[&str]) -> Value {
    Value::Object(
        paths
            .iter()
            .map(|p| (p.rsplit('.').next().unwrap_or(p), at(v, p)))
            .filter(|(_, v)| !empty(v))
            .map(|(k, v)| (k.to_string(), compact(v)))
            .collect(),
    )
}

/// 일반 줄이기: 빈 값과 [`DROP_KEYS`]를 빼고, 목록은 [`LIST_CAP`]개 + `{"more": n}`, 깊이는 [`MAX_DEPTH`]까지.
pub fn compact(v: &Value) -> Value {
    compact_at(v, 0)
}

fn compact_at(v: &Value, depth: usize) -> Value {
    if depth >= MAX_DEPTH {
        return match v {
            Value::Array(_) | Value::Object(_) => Value::Null,
            other => other.clone(),
        };
    }
    match v {
        Value::Array(items) => {
            let mut out: Vec<Value> = items
                .iter()
                .take(LIST_CAP)
                .map(|i| compact_at(i, depth + 1))
                .filter(|i| !empty(i))
                .collect();
            if items.len() > LIST_CAP {
                out.push(json!({ "more": items.len() - LIST_CAP }));
            }
            Value::Array(out)
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| !DROP_KEYS.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), compact_at(v, depth + 1)))
                .filter(|(_, v)| !empty(v))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 앞 `cap`개와 나머지 수: `{"items": […], "more": n}`
fn capped(items: Vec<Value>, cap: usize) -> Value {
    let more = items.len().saturating_sub(cap);
    let items: Vec<Value> = items.into_iter().take(cap).collect();
    obj([
        ("items", Value::Array(items)),
        ("more", if more > 0 { json!(more) } else { Value::Null }),
    ])
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// 글의 첫 줄
fn first_line(v: &Value) -> Value {
    match v.as_str() {
        Some(s) => json!(s.lines().next().unwrap_or_default()),
        None => Value::Null,
    }
}

// ---- 인벤토리 ----

pub fn project_cluster(v: &Value) -> Value {
    let members: Vec<Value> = list(&v["members"])
        .iter()
        .map(|m| {
            pick(
                m,
                &[
                    "name", "id", "online", "role", "voter", "witness", "version",
                ],
            )
        })
        .collect();
    obj([
        ("name", v["name"].clone()),
        ("leader", v["leader"].clone()),
        ("members", Value::Array(members)),
    ])
}

/// 노드 한 줄(목록·요약용)
fn node_brief(n: &Value) -> Value {
    obj([
        ("kind", json!("node")),
        ("name", n["name"].clone()),
        ("id", n["id"].clone()),
        ("online", at(n, "status.online").clone()),
        ("maintenance", at(n, "spec.maintenance").clone()),
        ("witness", at(n, "spec.witness").clone()),
        ("roles", at(n, "spec.roles").clone()),
        ("cpus", at(n, "status.cpus").clone()),
        ("memory_mib", at(n, "status.memory_mib").clone()),
        ("version", at(n, "status.version").clone()),
        ("ha", compact(at(n, "status.ha"))),
    ])
}

pub fn project_nodes(v: &Value) -> Value {
    capped(list(&v["items"]).iter().map(node_brief).collect(), 64)
}

pub fn project_capacity(v: &Value) -> Value {
    let nodes: Vec<Value> = list(&v["nodes"])
        .iter()
        .map(|n| pick(n, &["node", "online", "cpu", "memory", "storage"]))
        .collect();
    obj([
        ("totals", compact(&v["totals"])),
        ("nodes", capped(nodes, 64)),
        ("shared_pools", compact(&v["shared_pools"])),
    ])
}

fn alert(a: &Value) -> Value {
    let matched: Vec<Value> = list(&a["matched"]).iter().take(5).map(compact).collect();
    obj([
        ("rule", a["rule_name"].clone()),
        ("condition", a["condition"].clone()),
        ("severity", a["severity"].clone()),
        ("state", a["state"].clone()),
        ("since", a["since"].clone()),
        (
            "subject",
            pick(
                &a["subject"],
                &["kind", "name", "node", "component", "port"],
            ),
        ),
        ("value", a["value"].clone()),
        ("threshold", a["threshold"].clone()),
        ("matched", Value::Array(matched)),
    ])
}

/// 활성 경보의 수(단계별)와 앞 몇 개(요약용)
pub fn project_alert_summary(v: &Value) -> Value {
    let alerts = list(&v["alerts"]);
    let mut by_severity: Map<String, Value> = Map::new();
    for a in alerts {
        let severity = a["severity"].as_str().unwrap_or("unknown").to_string();
        let n = by_severity
            .get(&severity)
            .and_then(Value::as_u64)
            .unwrap_or(0);
        by_severity.insert(severity, json!(n + 1));
    }
    let first: Vec<Value> = alerts
        .iter()
        .take(5)
        .map(|a| {
            obj([
                ("rule", a["rule_name"].clone()),
                ("severity", a["severity"].clone()),
                ("subject", pick(&a["subject"], &["kind", "name"])),
            ])
        })
        .collect();
    json!({
        "active": alerts.len(),
        "by_severity": by_severity,
        "first": first,
        "unreachable_nodes": v["unreachable"],
    })
}

/// 찾기 결과(`/inventory/search`의 줄)
pub fn project_search(v: &Value) -> Vec<Value> {
    list(&v["items"])
        .iter()
        .map(|i| {
            obj([
                ("kind", i["kind"].clone()),
                ("name", i["name"].clone()),
                ("id", i["id"].clone()),
                ("folder_path", i["folder_path"].clone()),
                ("summary", compact(&i["summary"])),
            ])
        })
        .collect()
}

/// 이름에 `query`가 든 노드(대소문자 무시)
pub fn project_node_hits(v: &Value, query: Option<&str>) -> Vec<Value> {
    let query = query.map(str::to_lowercase);
    list(&v["items"])
        .iter()
        .filter(|n| {
            query.as_deref().is_none_or(|q| {
                n["name"]
                    .as_str()
                    .is_some_and(|name| name.to_lowercase().contains(q))
            })
        })
        .map(node_brief)
        .collect()
}

pub fn project_vm(v: &Value) -> Value {
    obj([
        ("kind", json!("vm")),
        ("name", v["name"].clone()),
        ("id", v["id"].clone()),
        ("template", at(v, "spec.template").clone()),
        ("phase", at(v, "status.phase").clone()),
        ("power", at(v, "spec.power").clone()),
        ("node_id", at(v, "status.node").clone()),
        ("pinned_node", at(v, "spec.node").clone()),
        ("folder_id", at(v, "spec.folder").clone()),
        ("cpu", compact(at(v, "spec.cpu"))),
        ("memory_mib", at(v, "spec.memory_mib").clone()),
        ("max_memory_mib", at(v, "spec.max_memory_mib").clone()),
        ("disks", compact(at(v, "spec.disks"))),
        ("nics", compact(at(v, "spec.nics"))),
        ("placement", compact(at(v, "spec.placement"))),
        ("numa", compact(at(v, "spec.numa"))),
        ("ha", compact(at(v, "spec.ha"))),
        ("ha_status", compact(at(v, "status.ha"))),
        ("restart", compact(at(v, "spec.restart"))),
        ("replication", compact(at(v, "status.replication"))),
        ("migration", compact(at(v, "status.migration"))),
        ("rule_violations", compact(at(v, "status.rule_violations"))),
        ("last_error", at(v, "status.last_error").clone()),
        ("schedule_error", compact(at(v, "status.schedule_error"))),
    ])
}

pub fn project_guest(v: &Value) -> Value {
    let info = &v["info"];
    obj([
        ("state", v["state"].clone()),
        ("hostname", info["hostname"].clone()),
        ("guest_os", compact(&info["os"])),
        ("agent_version", info["agent_version"].clone()),
        ("collected_at", info["collected_at"].clone()),
        ("interfaces", compact(&info["interfaces"])),
        ("filesystems", compact(&info["filesystems"])),
    ])
}

pub fn project_node(v: &Value) -> Value {
    let mut out = node_brief(v);
    let more = pick(
        v,
        &[
            "spec.address",
            "spec.host_resources",
            "status.hypervisor",
            "status.arch",
            "status.memory_installed_mib",
            "status.pools",
            "status.checks",
            "status.hardware",
            "status.updates",
            "status.shutdown",
            "status.fence_check",
            "status.bridges",
        ],
    );
    if let (Value::Object(out), Value::Object(more)) = (&mut out, more) {
        out.extend(more);
    }
    out
}

/// 풀·네트워크·HA 그룹: 설정과 상태를 일반 줄이기로
pub fn project_resource(kind: &str, v: &Value) -> Value {
    obj([
        ("kind", json!(kind)),
        ("name", v["name"].clone()),
        ("id", v["id"].clone()),
        ("spec", compact(&v["spec"])),
        ("status", compact(&v["status"])),
    ])
}

// ---- 지표 ----

fn round(x: f64) -> Value {
    let scaled = (x * 1000.0).round() / 1000.0;
    serde_json::Number::from_f64(scaled).map_or(Value::Null, Value::Number)
}

fn numbers(v: &Value) -> Vec<Option<f64>> {
    list(v).iter().map(Value::as_f64).collect()
}

fn mean(values: &[Option<f64>]) -> Option<f64> {
    let present: Vec<f64> = values.iter().flatten().copied().collect();
    (!present.is_empty()).then(|| present.iter().sum::<f64>() / present.len() as f64)
}

/// 변화점: 앞 창과 뒤 창의 평균이 2배 넘게(또는 절반 아래로) 바뀐 시점, 크게 바뀐 것부터 다섯까지(시각 순으로 돌려준다).
/// 창은 전체의 1/20(적어도 3점). 전체 최댓값의 5%에 못 미치는 흔들림은 보지 않는다.
pub fn change_points(values: &[Option<f64>], start: u64, step_ms: u64) -> Vec<Value> {
    let n = values.len();
    let w = (n / 20).max(3);
    if n < 2 * w {
        return Vec::new();
    }
    let peak = values.iter().flatten().fold(0.0_f64, |m, v| m.max(v.abs()));
    let floor = peak * 0.05;
    let mut found: Vec<(f64, usize, f64, f64)> = Vec::new();
    for i in w..=n - w {
        let (Some(before), Some(after)) = (mean(&values[i - w..i]), mean(&values[i..i + w])) else {
            continue;
        };
        if before.abs().max(after.abs()) <= floor {
            continue;
        }
        let ratio = (after.abs() + floor * 0.01 + f64::MIN_POSITIVE)
            / (before.abs() + floor * 0.01 + f64::MIN_POSITIVE);
        if !(0.5..=2.0).contains(&ratio) {
            found.push((ratio.ln().abs(), i, before, after));
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut picked: Vec<(usize, f64, f64)> = Vec::new();
    for (_, i, before, after) in found {
        if picked.len() < MAX_CHANGE_POINTS && picked.iter().all(|(p, _, _)| p.abs_diff(i) >= w) {
            picked.push((i, before, after));
        }
    }
    picked.sort_by_key(|(i, _, _)| *i);
    picked
        .into_iter()
        .map(|(i, before, after)| {
            json!({ "at": start + i as u64 * step_ms, "before": round(before), "after": round(after) })
        })
        .collect()
}

/// 시리즈를 `max_points`개 이하로 줄인다(묶음 평균). 돌려주는 것은 (점들, 묶음 크기).
pub fn downsample(values: &[Option<f64>], max_points: usize) -> (Vec<Value>, usize) {
    let bucket = values.len().div_ceil(max_points.max(1)).max(1);
    let points = values
        .chunks(bucket)
        .map(|chunk| mean(chunk).map_or(Value::Null, round))
        .collect();
    (points, bucket)
}

/// 칸 하나의 요약: 최소·평균·최대·p95·마지막·변화점 + 줄인 점들. 값이 하나도 없으면 None.
fn summarize(cf: &Value, start: u64, step_ms: u64, max_points: usize) -> Option<Value> {
    let avg = numbers(&cf["avg"]);
    let mut present: Vec<f64> = avg.iter().flatten().copied().collect();
    if present.is_empty() {
        return None;
    }
    let extreme = |column: &str, pick: fn(f64, f64) -> f64| {
        numbers(&cf[column])
            .iter()
            .chain(avg.iter())
            .flatten()
            .copied()
            .reduce(pick)
            .unwrap_or_default()
    };
    let last = *present.last().unwrap();
    let mean = present.iter().sum::<f64>() / present.len() as f64;
    present.sort_by(f64::total_cmp);
    let p95 = present[(present.len() * 95).div_ceil(100).max(1) - 1];
    let (points, _) = downsample(&avg, max_points);
    Some(json!({
        "min": round(extreme("min", f64::min)),
        "mean": round(mean),
        "max": round(extreme("max", f64::max)),
        "p95": round(p95),
        "last": round(last),
        "samples": present.len(),
        "change_points": change_points(&avg, start, step_ms),
        "points": points,
    }))
}

/// 지표 기록(`HistoryReply`): 칸마다 요약과 줄인 시리즈. `fields`가 있으면 그 칸만.
pub fn project_history(v: &Value, fields: &[String]) -> Value {
    let start = v["start"].as_u64().unwrap_or(0);
    let step_ms = v["step_ms"].as_u64().unwrap_or(0);
    let columns: Vec<(&String, &Value)> = v["columns"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| fields.is_empty() || fields.contains(name))
        .collect();
    let per_series = (POINT_BUDGET / columns.len().max(1)).clamp(12, MAX_POINTS);
    let length = columns
        .iter()
        .map(|(_, cf)| list(&cf["avg"]).len())
        .max()
        .unwrap_or(0);
    let bucket = length.div_ceil(per_series).max(1);
    let series: Map<String, Value> = columns
        .iter()
        .filter_map(|(name, cf)| {
            Some(((*name).clone(), summarize(cf, start, step_ms, per_series)?))
        })
        .collect();
    let available: Vec<&String> = v["columns"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
        .collect();
    obj([
        ("from", json!(start)),
        ("until", json!(start + length as u64 * step_ms)),
        ("step_ms", json!(step_ms)),
        ("points_step_ms", json!(step_ms * bucket as u64)),
        ("tier", v["tier"].clone()),
        ("covered_from", v["covered_from"].clone()),
        ("host_mem_mib", v["host_mem_mib"].clone()),
        ("metrics", json!(available)),
        ("series", Value::Object(series)),
        ("top_vms", compact(&v["top"])),
    ])
}

/// VM별 지금 사용량(`VmUsageResponse`): VM마다 마지막 점. `node`가 있으면 그 노드(id)에서 도는 VM만.
pub fn project_top(v: &Value, node: Option<&str>, limit: usize) -> Value {
    let vms: Vec<Value> = list(&v["vms"])
        .iter()
        .filter(|vm| node.is_none_or(|n| vm["node"].as_str() == Some(n)))
        .map(|vm| {
            let last = list(&vm["samples"]).last().cloned().unwrap_or(Value::Null);
            obj([
                ("kind", json!("vm")),
                ("name", vm["name"].clone()),
                ("id", vm["vm"].clone()),
                ("node_id", vm["node"].clone()),
                ("phase", vm["phase"].clone()),
                ("usage", vm["usage"].clone()),
                ("alloc", compact(&vm["alloc"])),
                ("now", compact(&last)),
            ])
        })
        .collect();
    let mut out = capped(vms, limit);
    out["unreachable_nodes"] = v["unreachable"].clone();
    out
}

// ---- 경보·Task·감사 ----

pub fn project_alerts(v: &Value, limit: usize) -> Value {
    let mut out = capped(list(&v["alerts"]).iter().map(alert).collect(), limit);
    out["unreachable_nodes"] = v["unreachable"].clone();
    out
}

pub fn project_alert_history(v: &Value, limit: usize) -> Value {
    let records = list(&v["records"])
        .iter()
        .map(|r| {
            pick(
                r,
                &[
                    "at", "rule", "subject", "state", "ok", "error", "node", "target",
                ],
            )
        })
        .collect();
    let mut out = capped(records, limit);
    out["server_truncated"] = v["truncated"].clone();
    out["unreachable_nodes"] = v["unreachable"].clone();
    out
}

pub fn project_task(t: &Value) -> Value {
    let mut op = compact(at(t, "spec.op"));
    let kind = op
        .as_object_mut()
        .and_then(|o| o.remove("kind"))
        .unwrap_or(Value::Null);
    obj([
        ("id", t["id"].clone()),
        ("op", kind),
        ("op_args", op),
        ("target", at(t, "spec.target").clone()),
        ("node_id", at(t, "spec.node").clone()),
        ("requested_by", at(t, "labels.requested-by-name").clone()),
        ("state", at(t, "status.state").clone()),
        ("started_at", at(t, "status.started_at").clone()),
        ("finished_at", at(t, "status.finished_at").clone()),
        ("progress", compact(at(t, "status.progress"))),
        ("error", first_line(at(t, "status.error"))),
        ("failure", compact(at(t, "status.failure"))),
    ])
}

/// Task 목록: 거르고(상태·종류·대상) 새 것부터 `limit`개
pub fn project_tasks(
    v: &Value,
    state: Option<&str>,
    op: Option<&str>,
    target: Option<&str>,
    limit: usize,
) -> Value {
    let mut tasks: Vec<&Value> = list(&v["items"])
        .iter()
        .filter(|t| state.is_none_or(|s| at(t, "status.state").as_str() == Some(s)))
        .filter(|t| op.is_none_or(|o| at(t, "spec.op.kind").as_str() == Some(o)))
        .filter(|t| {
            target.is_none_or(|x| {
                at(t, "spec.target").as_str().is_some_and(|s| s.contains(x))
                    || t["name"].as_str().is_some_and(|s| s.contains(x))
            })
        })
        .collect();
    // id는 UUID v7이라 새 Task가 뒤다.
    tasks.sort_by(|a, b| b["id"].as_str().cmp(&a["id"].as_str()));
    capped(tasks.into_iter().map(project_task).collect(), limit)
}

pub fn project_audit(v: &Value, limit: usize) -> Value {
    let entries = list(&v["entries"])
        .iter()
        .map(|e| {
            pick(
                e,
                &[
                    "time", "user", "auth", "action", "path", "target", "status", "outcome",
                    "node", "task", "detail",
                ],
            )
        })
        .collect();
    let mut out = capped(entries, limit);
    for key in ["unreachable", "disabled", "truncated"] {
        if !empty(&v[key]) && v[key] != false {
            out[key] = v[key].clone();
        }
    }
    out
}

// ---- 용량·토폴로지·하드웨어 ----

/// 용량 예측: 자원마다 상태의 뜻(`outlook`)과 날짜(UTC `YYYY-MM-DD`)·남은 일 수만 — 일별 값·직선 계수는 뺀다. 모델이 일별
/// 값의 시각을 가득 차는 날로 읽거나 ms를 날짜로 잘못 바꿔, 지평선 밖인 자원에도 날짜를 지어냈다(랩 qwen3).
pub fn project_forecast(v: &Value) -> Value {
    let today = v["generated_at"].as_i64().map(|t| t - t.rem_euclid(DAY_MS));
    let mut out = pick(v, &["window_days", "vcpu_ratio", "partial"]);
    if let Some(t) = v["generated_at"].as_i64() {
        out["today"] = json!(utc_date(t));
    }
    out["cluster"] = trends(&v["cluster"], today);
    for key in ["nodes", "pools"] {
        if let Some(items) = v[key].as_array() {
            out[key] = Value::Array(items.iter().map(|i| trends(i, today)).collect());
        }
    }
    out["soonest"] = soonest(&out);
    out
}

/// 가까운 날짜 순 목록 — 작은 모델이 묶음(클러스터·노드·풀)을 다 훑다가 날짜를 섞지 않게, 주의·가득 날짜가 있는 추세만
/// 가장 이른 날짜 순으로 [`SOONEST_CAP`]개. 이름은 `node`·`pool` 키 그대로라 가명 처리도 같다.
fn soonest(out: &Value) -> Value {
    let mut rows: Vec<(String, Value)> = Vec::new();
    let mut add = |scope: &str, owner: &Value| {
        let Some(map) = owner.as_object() else { return };
        for (resource, t) in map {
            let date = [&t["warn_at"], &t["full_at"]]
                .into_iter()
                .filter_map(Value::as_str)
                .min();
            let Some(date) = date else { continue };
            let mut row = json!({ "scope": scope, "resource": resource });
            for k in ["node", "pool"] {
                if let Some(v) = owner.get(k) {
                    row[k] = v.clone();
                }
            }
            for k in ["warn_at", "days_until_warn", "full_at", "days_until_full"] {
                if let Some(v) = t.get(k) {
                    row[k] = v.clone();
                }
            }
            rows.push((date.to_string(), row));
        }
    };
    add("cluster", &out["cluster"]);
    for (key, scope) in [("nodes", "node"), ("pools", "pool")] {
        for item in out[key].as_array().into_iter().flatten() {
            add(scope, item);
        }
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Array(rows.into_iter().take(SOONEST_CAP).map(|(_, r)| r).collect())
}

const SOONEST_CAP: usize = 8;

const DAY_MS: i64 = 86_400_000;

/// 예측 묶음(클러스터·노드·풀) — 추세(`status`가 있는 값)는 [`trend_brief`]로, 나머지(이름·id)는 그대로
fn trends(v: &Value, today: Option<i64>) -> Value {
    match v.as_object() {
        Some(map) => Value::Object(
            map.iter()
                .map(|(k, t)| {
                    let t = if t.get("status").is_some() && t.get("unit").is_some() {
                        trend_brief(t, today)
                    } else {
                        t.clone()
                    };
                    (k.clone(), t)
                })
                .collect(),
        ),
        None => Value::Null,
    }
}

fn trend_brief(t: &Value, today: Option<i64>) -> Value {
    let horizon = t["horizon_days"].as_u64().unwrap_or(0);
    let outlook = match t["status"].as_str().unwrap_or_default() {
        "ok" => "fills up on full_at at the current growth".to_string(),
        "low_confidence" => {
            "fills up on full_at, but from under 14 days of data (uncertain)".to_string()
        }
        "insufficient_data" => format!(
            "no forecast yet: needs {} more days of data",
            t["days_needed"].as_u64().unwrap_or(0)
        ),
        "no_growth" => "not growing: does not fill up".to_string(),
        "already_full" => "already at or above capacity now".to_string(),
        "beyond_horizon" => format!("does not fill up within the next {horizon} days"),
        "no_baseline" => "no capacity to compare against: no forecast".to_string(),
        other => other.to_string(),
    };
    let mut out = pick(t, &["status", "unit", "current", "capacity", "unsteady"]);
    out["outlook"] = json!(outlook);
    out["horizon_days"] = json!(horizon);
    let day = |ms: &Value| ms.as_i64().map(utc_date);
    let left = |ms: &Value| Some((ms.as_i64()? - today?).div_euclid(DAY_MS));
    for (key, at) in [("warn_at", &t["warn_at"]), ("full_at", &t["full_at"])] {
        if let Some(d) = day(at) {
            out[key] = json!(d);
            if let Some(n) = left(at) {
                out[format!("days_until_{}", &key[..4])] = json!(n);
            }
        }
    }
    if let (Some(early), late) = (
        day(&t["full_range"]["early"]),
        day(&t["full_range"]["late"]),
    ) {
        out["full_range"] = json!({ "earliest": early, "latest": late });
    }
    out
}

/// 유닉스 ms → UTC 날짜 `YYYY-MM-DD`
fn utc_date(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000))
        .map(|t| t.date().to_string())
        .unwrap_or_default()
}

pub fn project_readiness(v: &Value) -> Value {
    pick(v, &["stale", "computed_at", "readiness"])
}

pub fn project_simulation(v: &Value) -> Value {
    obj([
        ("scored", v["scored"].clone()),
        ("steps", compact(&v["steps"])),
        ("warnings", compact(&v["warnings"])),
        ("readiness", compact(&v["readiness"])),
        ("totals_after", compact(at(v, "capacity_after.totals"))),
    ])
}

pub fn project_recommendations(v: &Value) -> Value {
    let moves = list(v)
        .iter()
        .map(|m| {
            pick(
                m,
                &[
                    "vm_name",
                    "from_name",
                    "to_name",
                    "reason",
                    "gain_pct",
                    "cost_mib",
                    "rules",
                    "task",
                ],
            )
        })
        .collect();
    capped(moves, LIST_CAP)
}

/// 물리·네트워크·노드 토폴로지와 하드웨어: 모양이 깊어 일반 줄이기로
/// 흐름 표: 줄은 그대로(이미 짧은 칸), 앞 `limit`줄과 범위·빠진 노드
pub fn project_flows(v: &Value, limit: usize) -> Value {
    let rows = list(&v["rows"]).iter().map(compact).collect();
    let mut out = capped(rows, limit);
    for key in [
        "from_ms",
        "to_ms",
        "group_by",
        "vms",
        "truncated",
        "incomplete_nodes",
        "truncated_before_ms",
    ] {
        if !empty(&v[key]) && v[key] != false {
            out[key] = v[key].clone();
        }
    }
    out
}

pub fn project_tree(v: &Value) -> Value {
    compact(v)
}

// ---- 설정 이력 ----

fn history_meta(e: &Value) -> Value {
    obj([
        ("at_ms", e["at_ms"].clone()),
        ("kind", e["kind"].clone()),
        ("name", e["name"].clone()),
        ("id", e["id"].clone()),
        ("revision", e["revision"].clone()),
        ("op", e["op"].clone()),
        ("source", e["source"].clone()),
        ("user", at(e, "actor.user").clone()),
        ("auth", compact(at(e, "actor.auth"))),
        ("task", at(e, "actor.task").clone()),
        ("reason", e["reason"].clone()),
        ("apply_set", e["apply_set"].clone()),
        ("restored_from", e["restored_from"].clone()),
        ("changed", compact(&e["changed"])),
    ])
}

pub fn project_history_list(v: &Value, limit: usize) -> Value {
    let mut out = capped(list(&v["items"]).iter().map(history_meta).collect(), limit);
    out["next_before"] = v["next_before"].clone();
    out
}

/// 값 하나를 짧은 글로(큰 객체는 앞 200자)
fn short(v: &Value) -> Value {
    match v {
        Value::Null => Value::Null,
        Value::Object(_) | Value::Array(_) => {
            json!(crate::ai::redact::truncate_chars(&v.to_string(), 200))
        }
        Value::String(s) => json!(crate::ai::redact::truncate_chars(s, 200)),
        other => other.clone(),
    }
}

/// 값을 내보내지 않을 칸 경로(점으로 이은 것 — 리뷰 1 I7): 조각 하나가 [`DROP_KEYS`]에 있거나(`cloud_init.user_data`),
/// 어느 종류든 선언형 어댑터의 비밀 칸(`secret_paths()` — `backend.s3.secret_access_key`)이거나 그 아래이거나, 조각
/// 이름이 비밀 꼴(비밀번호·토큰·키)이다. 종류를 가리지 않고 본다(덜 보내는 쪽으로 틀린다).
fn hidden_path(path: &str) -> bool {
    use orbivisor_types::manifest::ManifestKind;
    let segments: Vec<&str> = path.split('.').collect();
    if segments.iter().any(|s| DROP_KEYS.contains(s)) {
        return true;
    }
    let under = |secret: &str| {
        let secret: Vec<&str> = secret.split('.').collect();
        segments
            .windows(secret.len())
            .any(|w| w == secret.as_slice())
    };
    if ManifestKind::ALL
        .into_iter()
        .filter_map(crate::declarative::kinds::adapter)
        .any(|a| a.secret_paths().iter().any(|p| under(p)))
    {
        return true;
    }
    // 비밀 꼴 이름의 조각(가린 사본의 규칙과 같다)
    let probe = Value::Object(segments.iter().map(|s| (s.to_string(), json!(1))).collect());
    crate::ai::redact::mask_secrets(&probe) != probe
}

pub fn project_history_detail(v: &Value) -> Value {
    let diff: Vec<Value> = list(&v["diff"])
        .iter()
        .map(|c| {
            let path = c["path"].as_str().unwrap_or_default();
            if hidden_path(path) {
                // 값은 내보내지 않는다(cloud-init 사용자 자료·비밀 칸) — 바뀌었다는 것만.
                return obj([
                    ("op", c["op"].clone()),
                    ("path", c["path"].clone()),
                    ("values_hidden", json!(true)),
                ]);
            }
            // 통째로 바뀐 객체 안의 비밀 꼴 칸도 가린다.
            let value = |v: &Value| short(&crate::ai::redact::mask_secrets(v));
            obj([
                ("op", c["op"].clone()),
                ("path", c["path"].clone()),
                ("old", value(&c["old"])),
                ("new", value(&c["new"])),
            ])
        })
        .collect();
    obj([
        ("record", history_meta(&v["record"])),
        ("compare", v["compare"].clone()),
        ("against", v["against"].clone()),
        ("diff", capped(diff, 40)),
    ])
}

// ---- 백업·DR ----

pub fn project_backups(v: &Value) -> Value {
    let mut backups: Vec<&Value> = list(&v["items"]).iter().collect();
    backups.sort_by(|a, b| b["id"].as_str().cmp(&a["id"].as_str()));
    let items = backups
        .into_iter()
        .map(|b| {
            obj([
                ("name", b["name"].clone()),
                ("id", b["id"].clone()),
                ("vm_name", at(b, "spec.vm_name").clone()),
                ("vm_id", at(b, "spec.vm").clone()),
                ("pool", at(b, "spec.pool").clone()),
                ("store", at(b, "spec.store").clone()),
                ("job_id", at(b, "spec.job").clone()),
                ("incremental", at(b, "spec.incremental").clone()),
                ("status", compact(&b["status"])),
            ])
        })
        .collect();
    capped(items, 30)
}

/// 리소스 목록(백업 작업·DR 계획). `kind`는 가리기가 이름을 배우는 표시다(`names`).
pub fn project_resources(kind: &str, v: &Value, cap: usize) -> Value {
    let items = list(&v["items"])
        .iter()
        .map(|r| {
            obj([
                ("kind", json!(kind)),
                ("name", r["name"].clone()),
                ("id", r["id"].clone()),
                ("spec", compact(&r["spec"])),
                ("status", compact(&r["status"])),
            ])
        })
        .collect();
    capped(items, cap)
}

pub fn project_dr_report(v: &Value) -> Value {
    compact(v)
}

// ---- 원인 찾기·로그(계획 138-4) ----

/// 원인 찾기 시간표에서 모델에게 주는 최대 줄 수(이른 것부터 — 나머지는 `more`)
pub const MAX_DIAGNOSE_TIMELINE: usize = 80;
/// `read_logs`의 최대 줄 수
pub const MAX_LOG_LINES: usize = 200;

/// `GET /diagnose`: 링크(`href`)는 빼고(근거가 화면 링크다), 코드는 `data`에 남는 칸 이름(`id`·`code`·`kind`)으로, 점검 글과
/// 로그 줄은 `text` 칸(늘 `untrusted_text`)으로.
pub fn project_diagnosis(v: &Value) -> Value {
    let checks = list(&v["checks"])
        .iter()
        .map(|c| {
            obj([
                ("id", c["id"].clone()),
                ("state", c["state"].clone()),
                ("code", c["detail_code"].clone()),
                ("params", c["params"].clone()),
                ("text", c["text"].clone()),
            ])
        })
        .collect();
    let timeline = list(&v["timeline"])
        .iter()
        .map(|e| {
            obj([
                ("at", e["at"].clone()),
                ("source", e["source"].clone()),
                ("level", e["level"].clone()),
                ("kind", e["title_code"].clone()),
                ("params", e["params"].clone()),
                ("text", e["text"].clone()),
            ])
        })
        .collect();
    obj([
        ("target", v["target"].clone()),
        // 열거값이 `data`에 남게 `code` 칸에
        ("symptom", obj([("code", v["symptom"].clone())])),
        ("at", v["at"].clone()),
        ("window", v["window"].clone()),
        ("checks", Value::Array(checks)),
        ("timeline", capped(timeline, MAX_DIAGNOSE_TIMELINE)),
        ("notes", v["notes"].clone()),
    ])
}

/// `GET /nodes/{key}/logs`: 줄마다 시각·수준·유닛·글(`message` — 늘 `untrusted_text`), 새 것부터 `limit`줄
pub fn project_node_logs(v: &Value, node: &str, source: &str, limit: usize) -> Value {
    let lines: Vec<Value> = list(&v["lines"])
        .iter()
        .take(limit)
        .map(|l| {
            obj([
                ("at", l["at"].clone()),
                ("level", l["level"].clone()),
                ("unit", l["unit"].clone()),
                ("message", l["message"].clone()),
            ])
        })
        .collect();
    let more = v["more"].as_bool() == Some(true) || list(&v["lines"]).len() > limit;
    obj([
        ("node", json!(node)),
        ("source", json!(source)),
        ("lines", Value::Array(lines)),
        ("more", if more { json!(true) } else { Value::Null }),
    ])
}

/// `GET /vms/{key}/logs`(QEMU): 끝 `limit`줄(`text` — 늘 `untrusted_text`)
pub fn project_vm_log(v: &Value, vm: &str, limit: usize) -> Value {
    let text = v["text"].as_str().unwrap_or_default();
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = all.len().saturating_sub(limit);
    let truncated = start > 0 || v["truncated"].as_bool() == Some(true);
    obj([
        ("vm", json!(vm)),
        ("kind", v["kind"].clone()),
        ("exists", v["exists"].clone()),
        (
            "text",
            Value::Array(all[start..].iter().map(|l| json!(l)).collect()),
        ),
        (
            "truncated",
            if truncated { json!(true) } else { Value::Null },
        ),
    ])
}

// ---- 크기 상한 ----

const HINT: &str = "narrow the time range, filter, or ask for fewer rows";

fn render(evidence: &str, data: &Value, texts: &Value, truncated: bool) -> String {
    let mut out = format!(
        "{{\"evidence\":{},\"data\":{data},\"untrusted_text\":{texts}",
        Value::String(evidence.to_string())
    );
    if truncated {
        out.push_str(&format!(
            ",\"truncated\":true,\"hint\":{}",
            Value::String(HINT.into())
        ));
    }
    out.push('}');
    out
}

/// 직렬화한 길이의 어림
fn weight(v: &Value) -> usize {
    match v {
        Value::String(s) => s.len() + 2,
        Value::Array(a) => a.iter().map(weight).sum::<usize>() + a.len() + 2,
        Value::Object(o) => {
            o.iter()
                .map(|(k, v)| k.len() + 4 + weight(v))
                .sum::<usize>()
                + 2
        }
        _ => 8,
    }
}

/// 줄일 만한 것(비지 않은 목록, 64바이트 넘는 글) 가운데 가장 큰 것의 (무게, 앞에서부터 번호)
fn heaviest(v: &Value, n: &mut usize, best: &mut (usize, usize)) {
    let me = *n;
    *n += 1;
    let candidate = match v {
        Value::Array(a) => !a.is_empty(),
        Value::String(s) => s.len() > 64,
        _ => false,
    };
    if candidate && weight(v) > best.0 {
        *best = (weight(v), me);
    }
    match v {
        Value::Array(a) => a.iter().for_each(|i| heaviest(i, n, best)),
        Value::Object(o) => o.values().for_each(|i| heaviest(i, n, best)),
        _ => {}
    }
}

/// `target`번 값을 절반으로 줄인다.
fn halve(v: &mut Value, n: &mut usize, target: usize) {
    let me = *n;
    *n += 1;
    if me == target {
        match v {
            Value::Array(a) => a.truncate(a.len() / 2),
            Value::String(s) => {
                *s = crate::ai::redact::truncate_chars(s, s.chars().count() / 2);
            }
            _ => {}
        }
        return;
    }
    match v {
        Value::Array(a) => a.iter_mut().for_each(|i| halve(i, n, target)),
        Value::Object(o) => o.values_mut().for_each(|i| halve(i, n, target)),
        _ => {}
    }
}

/// 도구 결과의 글(§5.5·§5.6): `{"evidence": "e7", "data": …, "untrusted_text": […]}` — 근거가 첫 칸이다. `max` 바이트를
/// 넘으면 가장 큰 목록·글부터 절반씩 줄이고 `"truncated": true, "hint": …`를 붙인다(늘 온전한 JSON이다).
pub fn envelope(evidence: &str, data: Value, texts: Vec<Value>, max: usize) -> String {
    let mut root = json!({ "d": data, "t": texts });
    let whole = render(evidence, &root["d"], &root["t"], false);
    if whole.len() <= max {
        return whole;
    }
    for _ in 0..256 {
        let mut best = (0, 0);
        heaviest(&root, &mut 0, &mut best);
        if best.0 == 0 {
            break;
        }
        halve(&mut root, &mut 0, best.1);
        let cut = render(evidence, &root["d"], &root["t"], true);
        if cut.len() <= max {
            return cut;
        }
    }
    render(evidence, &Value::Null, &json!([]), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnosis_keeps_codes_and_drops_links() {
        let v = json!({
            "target": { "kind": "vm", "id": "1", "name": "web" }, "symptom": "vm_wont_start", "at": 5,
            "window": { "from": 1, "to": 9 },
            "checks": [{ "id": "qemu_log", "title_code": "qemu_log", "state": "problem", "detail_code": "qemu_errors",
                "params": { "count": "1" }, "text": "qemu: could not open disk", "href": "/vms/web?tab=logs" }],
            "timeline": (0..90).map(|i| json!({ "at": i, "source": "log", "level": "error", "title_code": "log_error",
                "params": { "unit": "orbivisord.service" }, "text": "boom", "href": "/nodes/n1" })).collect::<Vec<_>>(),
            "notes": ["node_logs_rate_limited"],
        });
        let out = project_diagnosis(&v);
        assert!(!out.to_string().contains("href"), "{out}");
        assert_eq!(out["checks"][0]["code"], "qemu_errors");
        assert_eq!(out["symptom"]["code"], "vm_wont_start");
        assert_eq!(out["checks"][0]["text"], "qemu: could not open disk");
        assert_eq!(out["timeline"]["items"][0]["kind"], "log_error");
        assert_eq!(
            out["timeline"]["items"].as_array().unwrap().len(),
            MAX_DIAGNOSE_TIMELINE
        );
        assert_eq!(out["timeline"]["more"], 10);
        assert_eq!(out["notes"][0], "node_logs_rate_limited");
        // 글은 모두 자유 글로 꺼낸다.
        let mut data = out;
        let texts =
            crate::ai::redact::split_free_text(orbivisor_types::ai::AiFreeText::Keep, &mut data);
        assert!(texts.contains(&"qemu: could not open disk".to_string()));
        assert!(!data.to_string().contains("could not"), "{data}");
        assert_eq!(data["symptom"]["code"], "vm_wont_start");
        assert_eq!(data["checks"][0]["state"], "problem");
    }

    #[test]
    fn logs_are_capped_and_kept_as_free_text() {
        let v = json!({ "lines": (0..5).map(|i| json!({ "at": i, "level": "error", "unit": "u", "pid": 1,
            "message": format!("line {i}"), "cursor": "c" })).collect::<Vec<_>>(), "more": false });
        let out = project_node_logs(&v, "n1", "orbivisord", 3);
        assert_eq!(out["lines"].as_array().unwrap().len(), 3);
        assert_eq!(out["more"], true);
        assert!(out["lines"][0].get("cursor").is_none());
        let v =
            json!({ "kind": "qemu", "exists": true, "text": "a\n\nb\nc\n", "truncated": false });
        let out = project_vm_log(&v, "web", 2);
        assert_eq!(out["text"], json!(["b", "c"]));
        assert_eq!(out["truncated"], true);
        let mut data = out;
        let texts =
            crate::ai::redact::split_free_text(orbivisor_types::ai::AiFreeText::Keep, &mut data);
        assert_eq!(texts, ["b", "c"]);
    }

    #[test]
    fn forecast_gives_dates_and_outlooks_not_daily_series() {
        let day = 86_400_000_i64;
        let today = 1_797_984_000_000_i64; // 2026-12-23 00:00 UTC
        let v = json!({
            "generated_at": today + 3_600_000,
            "window_days": 28,
            "cluster": {
                "vcpus_alloc": { "status": "beyond_horizon", "unit": "vcpus", "current": 2.0, "capacity": 32.0,
                    "slope_per_day": 0.05, "intercept": 2.3, "horizon_days": 66,
                    "daily": [{ "t": today - day, "value": 2.0 }] },
            },
            "nodes": [{ "id": "n1", "node": "svc01",
                "memory_alloc": { "status": "ok", "unit": "mib", "current": 3072.0, "capacity": 6193.0,
                    "horizon_days": 66, "warn_at": today + 6 * day, "full_at": today + 20 * day,
                    "full_range": { "early": today + 10 * day, "late": today + 40 * day } } }],
        });
        let p = project_forecast(&v);
        assert_eq!(p["today"], "2026-12-23");
        let c = &p["cluster"]["vcpus_alloc"];
        assert_eq!(c["outlook"], "does not fill up within the next 66 days");
        for gone in ["daily", "slope_per_day", "intercept", "full_at"] {
            assert!(c.get(gone).is_none(), "{gone}: {c}");
        }
        let n = &p["nodes"][0];
        assert_eq!(n["node"], "svc01");
        let m = &n["memory_alloc"];
        assert_eq!(m["full_at"], "2027-01-12");
        assert_eq!(m["days_until_full"], 20);
        assert_eq!(m["warn_at"], "2026-12-29");
        assert_eq!(m["days_until_warn"], 6);
        assert_eq!(
            m["full_range"],
            json!({ "earliest": "2027-01-02", "latest": "2027-02-01" })
        );
        assert!(!p.to_string().contains(&(today - day).to_string()), "{p}");
        // 가까운 순 목록: 날짜 있는 추세만, 이름 키 그대로
        assert_eq!(
            p["soonest"],
            json!([{ "scope": "node", "resource": "memory_alloc", "node": "svc01",
                "warn_at": "2026-12-29", "days_until_warn": 6, "full_at": "2027-01-12", "days_until_full": 20 }])
        );
    }

    #[test]
    fn soonest_sorts_by_the_earliest_date_across_nodes_and_pools() {
        let day = 86_400_000_i64;
        let today = 1_797_984_000_000_i64;
        let ok = |warn: Option<i64>, full: i64| {
            let mut t = json!({ "status": "ok", "unit": "bytes", "horizon_days": 84, "full_at": today + full * day });
            if let Some(w) = warn {
                t["warn_at"] = json!(today + w * day);
            }
            t
        };
        let v = json!({
            "generated_at": today,
            "cluster": { "cpu": { "status": "beyond_horizon", "unit": "cores", "horizon_days": 84 } },
            "nodes": [{ "id": "n1", "node": "svc01", "data_fs": ok(None, 9), "memory_alloc": ok(Some(14), 24) }],
            "pools": [{ "id": "p1", "pool": "labsan", "node": "svc02", "used": ok(Some(27), 39) }],
        });
        let s = project_forecast(&v)["soonest"].clone();
        let order: Vec<_> = s
            .as_array()
            .unwrap()
            .iter()
            .map(|r| format!("{} {}", r["scope"], r["resource"]))
            .collect();
        assert_eq!(
            order,
            [
                r#""node" "data_fs""#,
                r#""node" "memory_alloc""#,
                r#""pool" "used""#
            ]
        );
        assert_eq!(s[2]["pool"], "labsan");
        assert_eq!(s[2]["full_at"], "2027-01-31");
    }

    #[test]
    fn compact_drops_noise_and_caps_lists() {
        let v = json!({
            "name": "web", "revision": 9, "labels": { "a": "b" }, "empty": [], "none": null,
            "cloud_init": { "user_data": "password: hunter2" },
            "many": (0..25).collect::<Vec<u32>>(),
            "deep": { "a": { "b": { "c": { "d": { "e": { "f": { "g": 1 } } } } } } },
        });
        let c = compact(&v);
        assert_eq!(c["name"], "web");
        for gone in ["revision", "labels", "empty", "none", "cloud_init"] {
            assert!(c.get(gone).is_none(), "{gone}");
        }
        let many = c["many"].as_array().unwrap();
        assert_eq!(many.len(), LIST_CAP + 1);
        assert_eq!(many[LIST_CAP], json!({ "more": 5 }));
        assert!(!c.to_string().contains("\"g\""), "{c}");
        assert!(!c.to_string().contains("hunter2"));
    }

    #[test]
    fn lists_say_how_many_more() {
        let v = json!({ "alerts": (0..7).map(|i| json!({ "rule_name": format!("r{i}"), "severity": "warning",
            "state": "firing", "since": i, "subject": { "kind": "vm", "name": "web", "id": "x" } })).collect::<Vec<_>>(),
            "unreachable": [] });
        let out = project_alerts(&v, 3);
        assert_eq!(out["items"].as_array().unwrap().len(), 3);
        assert_eq!(out["more"], 4);
        assert_eq!(
            out["items"][0]["subject"],
            json!({ "kind": "vm", "name": "web" })
        );
        let summary = project_alert_summary(&v);
        assert_eq!(summary["active"], 7);
        assert_eq!(summary["by_severity"]["warning"], 7);
        assert_eq!(summary["first"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn series_are_summarised_with_change_points() {
        // 100점은 1, 그다음 100점은 5(5배로 뜀), 5초 간격.
        let avg: Vec<f64> = (0..200).map(|i| if i < 100 { 1.0 } else { 5.0 }).collect();
        let reply = json!({
            "start": 1_000_000u64, "step_ms": 5_000, "tier": "raw5s",
            "columns": {
                "cpu": { "avg": avg, "max": avg.iter().map(|v| v * 2.0).collect::<Vec<_>>() },
                "flat": { "avg": vec![3.0; 200] },
                "empty": { "avg": vec![Value::Null; 200] },
            },
        });
        let out = project_history(&reply, &[]);
        assert_eq!(out["from"], 1_000_000u64);
        assert_eq!(out["until"], 2_000_000u64);
        assert_eq!(out["metrics"], json!(["cpu", "empty", "flat"]));
        let cpu = &out["series"]["cpu"];
        assert_eq!(cpu["min"], 1.0);
        assert_eq!(cpu["max"], 10.0);
        assert_eq!(cpu["mean"], 3.0);
        assert_eq!(cpu["p95"], 5.0);
        assert_eq!(cpu["last"], 5.0);
        assert_eq!(cpu["samples"], 200);
        let changes = cpu["change_points"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(
            changes[0],
            json!({ "at": 1_000_000u64 + 100 * 5_000, "before": 1.0, "after": 5.0 })
        );
        let points = cpu["points"].as_array().unwrap();
        assert!(points.len() <= MAX_POINTS, "{}", points.len());
        assert_eq!(points.len(), 100);
        assert_eq!(out["points_step_ms"], 10_000);
        assert_eq!(out["series"]["flat"]["change_points"], json!([]));
        // 값이 없는 칸은 시리즈가 없다.
        assert!(out["series"].get("empty").is_none());
        // 칸을 고르면 그 칸만.
        let only = project_history(&reply, &["flat".to_string()]);
        assert_eq!(only["series"].as_object().unwrap().len(), 1);
    }

    #[test]
    fn long_series_never_exceed_120_points() {
        let avg: Vec<f64> = (0..1000).map(|i| (i % 17) as f64).collect();
        let (points, bucket) = downsample(
            &avg.iter().copied().map(Some).collect::<Vec<_>>(),
            MAX_POINTS,
        );
        assert_eq!(bucket, 9);
        assert_eq!(points.len(), 112);
        let reply = json!({ "start": 0, "step_ms": 1000, "columns": { "one": { "avg": avg } } });
        let out = project_history(&reply, &[]);
        assert!(out["series"]["one"]["points"].as_array().unwrap().len() <= MAX_POINTS);
        // 칸이 많으면 칸마다 덜 준다(합 480점 안팎).
        let columns: Map<String, Value> = (0..24)
            .map(|i| (format!("m{i}"), json!({ "avg": avg })))
            .collect();
        let out = project_history(
            &json!({ "start": 0, "step_ms": 1000, "columns": columns }),
            &[],
        );
        let total: usize = out["series"]
            .as_object()
            .unwrap()
            .values()
            .map(|s| s["points"].as_array().unwrap().len())
            .sum();
        assert!(total <= 24 * 20, "{total}");
        // 드문드문 빈 점은 건너뛰고 센다.
        let gaps = [Some(1.0), None, Some(3.0), None];
        assert_eq!(downsample(&gaps, 2).0, vec![json!(1.0), json!(3.0)]);
        assert!(change_points(&gaps, 0, 1).is_empty());
    }

    #[test]
    fn tasks_filter_and_keep_the_first_error_line() {
        let task = |id: &str, op: &str, state: &str, error: Value| {
            json!({ "id": id, "name": id, "labels": { "requested-by-name": "alice" },
                "spec": { "node": "n1", "op": { "kind": op, "node": "n2" }, "target": "vm-1" },
                "status": { "state": state, "error": error, "started_at": 5 } })
        };
        let v = json!({ "items": [
            task("01", "vm-migrate", "failed", json!("qemu: boom\nstack line 2\nline 3")),
            task("02", "vm-start", "succeeded", Value::Null),
            task("03", "vm-migrate", "succeeded", Value::Null),
        ] });
        let all = project_tasks(&v, None, None, None, 2);
        assert_eq!(all["items"][0]["id"], "03");
        assert_eq!(all["more"], 1);
        let failed = project_tasks(&v, Some("failed"), Some("vm-migrate"), Some("vm-"), 10);
        assert_eq!(
            failed["items"],
            json!([{ "id": "01", "op": "vm-migrate", "op_args": { "node": "n2" }, "target": "vm-1",
                "node_id": "n1", "requested_by": "alice", "state": "failed", "started_at": 5,
                "error": "qemu: boom" }])
        );
        assert!(
            project_tasks(&v, Some("running"), None, None, 10)
                .get("items")
                .is_none()
        );
    }

    #[test]
    fn history_detail_shortens_values() {
        let v = json!({ "compare": "previous", "against": 3,
            "record": { "at_ms": 1, "kind": "vm", "name": "web", "id": "i", "revision": 4, "op": "update",
                "source": "web", "actor": { "user": "alice", "auth": "session" }, "spec": { "big": "x".repeat(5000) } },
            "diff": [{ "op": "replace", "path": "/memory_mib", "old": 1024, "new": 2048 },
                { "op": "replace", "path": "/disks", "old": { "a": "y".repeat(900) }, "new": null }] });
        let out = project_history_detail(&v);
        assert_eq!(out["record"]["user"], "alice");
        assert!(out["record"].get("spec").is_none());
        assert_eq!(
            out["diff"]["items"][0],
            json!({ "op": "replace", "path": "/memory_mib", "old": 1024, "new": 2048 })
        );
        assert_eq!(
            out["diff"]["items"][1]["old"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            201
        );
        assert!(out.to_string().len() < 1200);
    }

    /// 이력 비교의 줄(`declarative::diff` 그대로)에서 cloud-init 자료와 비밀 칸의 값은 나가지 않는다(리뷰 1 I7).
    #[test]
    fn history_detail_hides_cloud_init_and_secret_values() {
        use crate::declarative::diff::diff;
        let old = json!({ "memory_mib": 1024, "cloud_init": { "user_data": "runcmd: [old-secret]" },
            "backend": { "s3": { "bucket": "b", "secret_access_key": "AKIA-old" } } });
        let new = json!({ "memory_mib": 2048,
            "cloud_init": { "user_data": "runcmd: [new-secret]", "vendor_data": "vendor-secret",
                "ssh_keys": ["ssh-ed25519 AAAA-key"] },
            "backend": { "s3": { "bucket": "b", "secret_access_key": "AKIA-new" } },
            "target": { "kind": "webhook", "token": "tok-secret" } });
        let rows = serde_json::to_value(diff(&old, &new)).unwrap();
        assert!(
            rows.to_string().contains("new-secret"),
            "the raw diff carries the value"
        );
        let out = project_history_detail(
            &json!({ "record": { "kind": "vm", "name": "web" }, "diff": rows }),
        );
        let text = out.to_string();
        for secret in [
            "old-secret",
            "new-secret",
            "vendor-secret",
            "AAAA-key",
            "AKIA",
            "tok-secret",
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        let rows = out["diff"]["items"].as_array().unwrap();
        let row = |path: &str| rows.iter().find(|r| r["path"] == path).unwrap();
        assert_eq!(
            row("cloud_init.user_data"),
            &json!({ "op": "replace", "path": "cloud_init.user_data", "values_hidden": true })
        );
        assert_eq!(row("cloud_init.vendor_data")["values_hidden"], true);
        assert_eq!(row("backend.s3.secret_access_key")["values_hidden"], true);
        assert_eq!(row("memory_mib")["new"], 2048);
        // 통째로 더해진 객체 안의 비밀 꼴 칸은 `***`다.
        assert!(row("target")["new"].as_str().unwrap().contains("***"));
        for path in [
            "cloud_init",
            "cloud_init.password",
            "bmc.password",
            "eab.hmac_key",
            "labels.x",
        ] {
            assert!(hidden_path(path), "{path}");
        }
        for path in ["memory_mib", "cpu.cores", "disks", "keep.daily"] {
            assert!(!hidden_path(path), "{path}");
        }
    }

    #[test]
    fn the_envelope_puts_evidence_first_and_fits_the_cap() {
        let small = envelope("e7", json!({ "a": 1 }), vec![json!("note")], 16 << 10);
        assert_eq!(
            small,
            r#"{"evidence":"e7","data":{"a":1},"untrusted_text":["note"]}"#
        );

        let rows: Vec<Value> = (0..2000)
            .map(|i| json!({ "name": format!("vm-{i}"), "state": "running", "text": "untrusted_text[0]" }))
            .collect();
        let texts: Vec<Value> = (0..300)
            .map(|i| json!(format!("long text {i} {}", "z".repeat(200))))
            .collect();
        for max in [16 << 10, 4 << 10, 600, 200, 10] {
            let cut = envelope(
                "e1",
                json!({ "items": rows, "note": "q".repeat(9000) }),
                texts.clone(),
                max,
            );
            assert!(cut.starts_with(r#"{"evidence":"e1","data":"#), "{cut}");
            let parsed: Value = serde_json::from_str(&cut).expect("valid JSON after cutting");
            assert_eq!(parsed["truncated"], true);
            assert_eq!(parsed["hint"], HINT);
            if max >= 200 {
                assert!(cut.len() <= max, "{} > {max}", cut.len());
            }
        }
        // 넉넉하면 자르지 않는다.
        let whole = envelope("e1", json!({ "items": rows }), vec![], 1 << 20);
        assert!(!whole.contains("truncated"));
    }
}
