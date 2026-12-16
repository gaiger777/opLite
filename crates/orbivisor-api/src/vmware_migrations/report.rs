//! 이전 보고서(계획 113 §3.1): 계획 하나의 항목을 모아 상태별 수·옮긴 바이트·내린 시간을 셈하고 JSON이나 CSV로 낸다.
//! 서버가 셈하므로 웹·CLI·스크립트가 같은 숫자를 본다. 셈은 있는 칸을 더할 뿐 새로 세지 않는다.

use std::collections::BTreeMap;

use orbivisor_types::vmware::{VmwareMigration, VmwareVm};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::usage::export::csv_text;

/// 보고서
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MigrationReport {
    /// 계획 이름
    pub migration: String,
    /// `cold`·`warm`
    pub mode: String,
    /// 계획 단계
    pub phase: String,
    /// 만든 때(유닉스 초)
    pub generated_at: u64,
    pub summary: ReportSummary,
    /// 항목(대상 이름순)
    pub vms: Vec<ReportRow>,
}

/// 모은 수
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ReportSummary {
    /// 항목 수
    pub vms: usize,
    /// 상태별 항목 수(있는 상태만)
    pub by_state: BTreeMap<String, usize>,
    /// 디스크 용량 합(바이트)
    pub capacity_bytes: u64,
    /// 지금 회차에서 복사한 바이트의 합(디스크마다의 회차 체크포인트)
    pub copied_bytes: u64,
    /// 마지막 델타 바이트의 합
    pub last_delta_bytes: u64,
    /// 내린 시간(전환한 항목만)
    pub downtime_s: DowntimeSummary,
}

/// 내린 시간의 수·평균·최대(초). 전환한 항목이 없으면 수 0과 `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DowntimeSummary {
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub avg: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub max: Option<u64>,
}

/// 항목 한 줄
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ReportRow {
    /// 만들 VM 이름
    pub name: String,
    /// 원본 VM(계획에 넣은 참조 — moref·경로·instanceUuid)
    pub source: String,
    pub state: String,
    /// 끝낸 회차
    pub rounds: u32,
    pub capacity_bytes: u64,
    pub copied_bytes: u64,
    pub last_delta_bytes: u64,
    /// 첫 동기화 시작(유닉스 초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub started_at: Option<u64>,
    /// 마지막 전환의 내린 시간(초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub downtime_s: Option<u64>,
    /// 만든 VM id
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub target_vm: Option<Uuid>,
    /// 경고 수
    pub warnings: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub error: Option<String>,
}

/// CSV 머리줄(칸 차례 고정)
pub const CSV_HEADER: &str = "name,source,state,rounds,capacity_bytes,copied_bytes,last_delta_bytes,started_at,downtime_s,target_vm,warnings,error";

fn json_name<T: Serialize>(v: T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// 항목들로 보고서를 셈한다(항목은 이 계획의 것만 — 부르는 쪽이 거른다).
pub fn build(m: &VmwareMigration, items: &[VmwareVm], now: u64) -> MigrationReport {
    let mut vms: Vec<ReportRow> = items
        .iter()
        .map(|i| {
            let s = &i.status;
            ReportRow {
                name: i.spec.target_name.clone(),
                source: i.spec.source_ref.clone(),
                state: s.state.as_str().to_string(),
                rounds: s.rounds,
                capacity_bytes: s.disks.iter().map(|d| d.capacity_bytes).sum(),
                copied_bytes: s.disks.iter().map(|d| d.copied_bytes).sum(),
                last_delta_bytes: s.disks.iter().map(|d| d.last_delta_bytes).sum(),
                started_at: s.started_at,
                downtime_s: s.downtime_s,
                target_vm: s.target_vm,
                warnings: s.warnings.len(),
                error: s.error.clone(),
            }
        })
        .collect();
    vms.sort_by(|a, b| a.name.cmp(&b.name).then(a.source.cmp(&b.source)));
    let mut by_state = BTreeMap::new();
    for r in &vms {
        *by_state.entry(r.state.clone()).or_insert(0) += 1;
    }
    let downs: Vec<u64> = vms.iter().filter_map(|r| r.downtime_s).collect();
    let downtime_s = DowntimeSummary {
        count: downs.len(),
        avg: (!downs.is_empty()).then(|| downs.iter().sum::<u64>() / downs.len() as u64),
        max: downs.iter().copied().max(),
    };
    MigrationReport {
        migration: m.name.clone(),
        mode: json_name(m.spec.mode),
        phase: json_name(m.status.phase),
        generated_at: now,
        summary: ReportSummary {
            vms: vms.len(),
            by_state,
            capacity_bytes: vms.iter().map(|r| r.capacity_bytes).sum(),
            copied_bytes: vms.iter().map(|r| r.copied_bytes).sum(),
            last_delta_bytes: vms.iter().map(|r| r.last_delta_bytes).sum(),
            downtime_s,
        },
        vms,
    }
}

/// CSV(RFC 4180, UTF-8, LF): 머리줄 + 항목마다 한 줄. 빈 값은 빈 칸.
pub fn csv(report: &MigrationReport) -> String {
    let mut out = String::from(CSV_HEADER);
    out.push('\n');
    let opt = |v: Option<u64>| v.map(|v| v.to_string()).unwrap_or_default();
    for r in &report.vms {
        csv_text(&r.name, &mut out);
        out.push(',');
        csv_text(&r.source, &mut out);
        out.push(',');
        csv_text(&r.state, &mut out);
        out.push_str(&format!(
            ",{},{},{},{},{},{},",
            r.rounds,
            r.capacity_bytes,
            r.copied_bytes,
            r.last_delta_bytes,
            opt(r.started_at),
            opt(r.downtime_s),
        ));
        out.push_str(&r.target_vm.map(|v| v.to_string()).unwrap_or_default());
        out.push_str(&format!(",{},", r.warnings));
        csv_text(r.error.as_deref().unwrap_or(""), &mut out);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn migration() -> VmwareMigration {
        serde_json::from_value(json!({
            "id": Uuid::nil(), "name": "wave-3", "revision": 1, "labels": {},
            "spec": { "source": Uuid::nil(), "mode": "warm", "rules": {} },
            "status": { "phase": "running" }
        }))
        .unwrap()
    }

    fn item(name: &str, state: &str, extra: serde_json::Value) -> VmwareVm {
        let mut status = json!({ "state": state });
        status
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(json!({
            "id": Uuid::now_v7(), "name": format!("x-{name}"), "revision": 1, "labels": {},
            "spec": { "migration": Uuid::nil(), "source_ref": format!("DC1/vm/{name}"),
                      "instance_uuid": "u", "target_name": name },
            "status": status
        }))
        .unwrap()
    }

    #[test]
    fn counts_states_bytes_and_downtime() {
        let disk = |cap: u64, copied: u64, delta: u64| {
            json!({ "key": 2000, "file": "[ds] a-flat.vmdk", "capacity_bytes": cap,
                    "copied_bytes": copied, "last_delta_bytes": delta })
        };
        let items = vec![
            item(
                "web02",
                "done",
                json!({ "rounds": 4, "downtime_s": 60, "disks": [disk(100, 10, 5)] }),
            ),
            item(
                "web01",
                "done",
                json!({ "rounds": 3, "downtime_s": 91, "disks": [disk(200, 0, 7), disk(50, 3, 0)] }),
            ),
            item(
                "db01",
                "failed",
                json!({ "error": "boom", "warnings": ["w1", "w2"] }),
            ),
            item(
                "app01",
                "syncing",
                json!({ "rounds": 1, "disks": [disk(10, 10, 0)] }),
            ),
        ];
        let r = build(&migration(), &items, 77);
        assert_eq!(r.migration, "wave-3");
        assert_eq!((r.mode.as_str(), r.phase.as_str()), ("warm", "running"));
        assert_eq!(
            r.vms.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
            ["app01", "db01", "web01", "web02"]
        );
        let s = &r.summary;
        assert_eq!(s.vms, 4);
        assert_eq!(
            s.by_state,
            BTreeMap::from([
                ("done".into(), 2),
                ("failed".into(), 1),
                ("syncing".into(), 1)
            ])
        );
        assert_eq!(
            (s.capacity_bytes, s.copied_bytes, s.last_delta_bytes),
            (360, 23, 12)
        );
        assert_eq!(
            s.downtime_s,
            DowntimeSummary {
                count: 2,
                avg: Some(75),
                max: Some(91)
            }
        );
        assert_eq!(r.vms[1].warnings, 2);
        assert_eq!(r.vms[1].error.as_deref(), Some("boom"));
    }

    #[test]
    fn empty_plan_has_no_downtime_numbers() {
        let r = build(&migration(), &[], 1);
        assert_eq!(
            r.summary.downtime_s,
            DowntimeSummary {
                count: 0,
                avg: None,
                max: None
            }
        );
        let v = serde_json::to_value(&r.summary.downtime_s).unwrap();
        assert_eq!(v, json!({ "count": 0 }));
        assert_eq!(csv(&r), format!("{CSV_HEADER}\n"));
    }

    #[test]
    fn csv_quotes_and_guards_formulas() {
        let items = vec![item(
            "web01",
            "failed",
            json!({ "error": "=cmd|' /C calc'!A0, then \"quoted\"\nline" }),
        )];
        let out = csv(&build(&migration(), &items, 1));
        let mut lines = out.lines();
        assert_eq!(lines.next(), Some(CSV_HEADER));
        assert_eq!(
            &out[CSV_HEADER.len() + 1..],
            "web01,DC1/vm/web01,failed,0,0,0,0,,,,0,\"'=cmd|' /C calc'!A0, then \"\"quoted\"\"\nline\"\n"
        );
    }
}
