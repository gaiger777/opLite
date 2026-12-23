//! 근거(계획 84 §5.5): 성공한 도구 결과마다 `e{n}`을 하나 만든다 — 무엇을 불렀는지(`api`)와 누르면 가는 웹 화면(`href`,
//! 같은 출처 상대 경로). 링크는 서버가 이 규칙으로만 만든다(모델 글에서 링크를 만들지 않는다, §5.6). 실패한 도구는 근거를
//! 만들지 않는다(볼 수 없는 객체의 이름이 근거 줄에 남지 않게).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};

use orbivisor_types::ai::{AiEvidence, AiTable};

/// 근거가 가리키는 화면
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceTarget {
    /// 클러스터 요약
    Overview,
    /// 찾기 결과
    Inventory,
    /// 객체 하나(종류는 API 이름: `vm`·`node`·`storage_pool`·`network`·`ha_group`)
    Object {
        kind: &'static str,
        name: String,
    },
    /// 지표 기록(`kind`: `vm`·`node`·`storage_pool`)
    Metrics {
        kind: &'static str,
        name: String,
    },
    /// VM별 지금 사용량
    TopVms,
    Alerts {
        history: bool,
    },
    Tasks,
    Task {
        id: String,
    },
    Audit {
        user: Option<String>,
        action: Option<String>,
    },
    /// 용량 계획 탭(`forecast`·`ha`·`simulate`)
    Capacity {
        tab: &'static str,
    },
    PlacementRecommendations,
    PhysicalTopology,
    NetworkTopology,
    /// 흐름 화면(계획 89 — 한 VM·한 그룹으로 거를 수 있음)
    Flows {
        vm: Option<String>,
        security_group: Option<String>,
    },
    NodeTopology {
        node: String,
    },
    Hardware {
        node: String,
    },
    History {
        kind: Option<String>,
        key: Option<String>,
    },
    Backups,
    BackupJobs,
    DrPlans,
    DrPlan {
        name: String,
    },
    /// 원인 찾기 화면(계획 138-4): 대상 종류·id(경보는 경보 키)·사건 시각
    Diagnose {
        kind: &'static str,
        id: String,
        at: Option<u64>,
    },
    /// 노드 로그 탭(출처)
    NodeLogs {
        node: String,
        source: &'static str,
    },
    /// VM 로그 탭
    VmLogs {
        vm: String,
    },
}

/// 도구가 만든 근거의 내용(id는 성공이 정해진 뒤 [`EvidenceIds::assign`]이 붙인다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceDraft {
    /// 이름의 종류([`AiEvidence::code`]) — 화면·CLI가 이것과 `params`로 제 언어의 이름을 짓는다.
    pub code: &'static str,
    pub params: BTreeMap<String, String>,
    pub label: String,
    pub target: EvidenceTarget,
    /// 범위(유닉스 밀리초)
    pub from: Option<u64>,
    pub until: Option<u64>,
    /// 관련 객체 id
    pub objects: Vec<String>,
    /// 목록의 표(계획 146 — [`super::tools::table`])
    pub table: Option<AiTable>,
}

impl EvidenceDraft {
    pub fn new(code: &'static str, label: impl Into<String>, target: EvidenceTarget) -> Self {
        Self {
            code,
            params: BTreeMap::new(),
            label: label.into(),
            target,
            from: None,
            until: None,
            objects: Vec::new(),
            table: None,
        }
    }

    /// 근거에 붙일 표(없으면 그대로)
    pub fn table(mut self, table: Option<AiTable>) -> Self {
        self.table = table;
        self
    }

    /// 이름에 넣을 값 하나
    pub fn param(mut self, key: &str, value: impl Into<String>) -> Self {
        self.params.insert(key.into(), value.into());
        self
    }

    pub fn range(mut self, from: Option<u64>, until: Option<u64>) -> Self {
        self.from = from;
        self.until = until;
        self
    }

    pub fn object(mut self, id: Option<&str>) -> Self {
        self.objects.extend(id.map(str::to_string));
        self
    }
}

/// 경로 조각·질의 값에 그대로 둘 글자(RFC 3986 unreserved)
fn unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~".contains(&b)
}

/// 경로 조각·질의 값 하나를 퍼센트 인코딩한다(`/`·`?`·`#`·`&`가 경로를 바꾸지 못한다).
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if unreserved(b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `path?k=v&…`(없는 값은 뺀다)
fn with_query(path: String, query: &[(&str, Option<String>)]) -> String {
    let pairs: Vec<String> = query
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={}", encode(v))))
        .collect();
    if pairs.is_empty() {
        path
    } else {
        format!("{path}?{}", pairs.join("&"))
    }
}

/// 근거 화면의 웹 경로. 웹 라우트(`web/src/App.tsx`)의 이름·탭·질의 그대로다.
pub fn href(target: &EvidenceTarget, from: Option<u64>, until: Option<u64>) -> String {
    use EvidenceTarget::*;
    let range = || {
        [
            ("from", from.map(|t| t.to_string())),
            ("until", until.map(|t| t.to_string())),
        ]
    };
    let tab = |path: String, tab: &str| {
        let [from, until] = range();
        with_query(path, &[("tab", Some(tab.to_string())), from, until])
    };
    match target {
        Overview => "/".into(),
        Inventory => "/inventory".into(),
        Object { kind, name } => match *kind {
            "vm" => format!("/vms/{}", encode(name)),
            "node" => format!("/nodes/{}", encode(name)),
            "storage_pool" => "/storage-pools".into(),
            "network" => "/networks".into(),
            "security_group" => format!("/security-groups/{}", encode(name)),
            _ => "/ha-groups".into(),
        },
        Metrics { kind, name } => match *kind {
            "vm" => tab(format!("/vms/{}", encode(name)), "metrics"),
            "node" => tab(format!("/nodes/{}", encode(name)), "metrics"),
            _ => with_query("/storage-pools".into(), &range()),
        },
        TopVms => "/vms".into(),
        Alerts { history: false } => "/alerts".into(),
        Alerts { history: true } => tab("/alerts".into(), "history"),
        Tasks => "/tasks".into(),
        Task { id } => with_query("/tasks".into(), &[("task", Some(id.clone()))]),
        Audit { user, action } => {
            let [from, until] = range();
            with_query(
                "/audit".into(),
                &[
                    from,
                    until,
                    ("user", user.clone()),
                    ("action", action.clone()),
                ],
            )
        }
        Capacity { tab } => with_query(
            "/capacity-planning".into(),
            &[("tab", Some(tab.to_string()))],
        ),
        PlacementRecommendations => "/placement".into(),
        // 물리 관계(`/topology/physical`)는 홈의 인프라 지도 서랍이 그린다(옛 `/cluster`는 노드 목록으로 넘어간다 — 웹 계획 85-4)
        PhysicalTopology => "/?map=1".into(),
        NetworkTopology => "/networks/topology".into(),
        NodeTopology { node } => with_query(
            format!("/nodes/{}", encode(node)),
            &[("tab", Some("numa".into()))],
        ),
        Hardware { node } => with_query(
            format!("/nodes/{}", encode(node)),
            &[("tab", Some("hardware".into()))],
        ),
        Flows { vm, security_group } => with_query(
            "/flows".into(),
            &[
                ("vm", vm.clone()),
                ("security_group", security_group.clone()),
            ],
        ),
        History { kind, key } => with_query(
            "/history".into(),
            &[("kind", kind.clone()), ("key", key.clone())],
        ),
        Backups => "/backups".into(),
        BackupJobs => "/backup-jobs".into(),
        DrPlans => "/dr-plans".into(),
        DrPlan { name } => format!("/dr-plans/{}", encode(name)),
        Diagnose { kind, id, at } => with_query(
            "/diagnose".into(),
            &[
                ("kind", Some(kind.to_string())),
                ("id", Some(id.clone())),
                ("at", at.map(|t| t.to_string())),
            ],
        ),
        NodeLogs { node, source } => with_query(
            format!("/nodes/{}", encode(node)),
            &[
                ("tab", Some("logs".into())),
                ("source", Some(source.to_string())),
            ],
        ),
        VmLogs { vm } => with_query(
            format!("/vms/{}", encode(vm)),
            &[("tab", Some("logs".into()))],
        ),
    }
}

/// 대화 하나의 근거 번호(`e1`, `e2`, …). 84-4가 대화마다 하나 두고 이어 간다.
#[derive(Debug, Default)]
pub struct EvidenceIds(AtomicU32);

impl EvidenceIds {
    /// 이미 `last`번까지 쓴 대화를 잇는다.
    pub fn resume(last: u32) -> Self {
        Self(AtomicU32::new(last))
    }

    /// 다음 번호를 붙여 근거를 만든다. `api`는 부른 API(메서드·경로·질의)다.
    pub fn assign(&self, tool: &str, api: String, draft: EvidenceDraft) -> AiEvidence {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        AiEvidence {
            id: format!("e{n}"),
            tool: tool.to_string(),
            label: draft.label,
            code: Some(draft.code.into()),
            params: draft.params,
            api,
            href: href(&draft.target, draft.from, draft.until),
            from: draft.from,
            until: draft.until,
            objects: draft.objects,
            table: draft.table,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::EvidenceTarget::*;
    use super::*;

    #[test]
    fn href_table() {
        let s = |v: &str| v.to_string();
        let (from, until) = (Some(1_000), Some(2_000));
        let table: Vec<(EvidenceTarget, Option<u64>, Option<u64>, &str)> = vec![
            (Overview, None, None, "/"),
            (Inventory, None, None, "/inventory"),
            (
                Object {
                    kind: "vm",
                    name: s("vm-3"),
                },
                None,
                None,
                "/vms/vm-3",
            ),
            (
                Object {
                    kind: "node",
                    name: s("svc02"),
                },
                None,
                None,
                "/nodes/svc02",
            ),
            (
                Object {
                    kind: "storage_pool",
                    name: s("fast"),
                },
                None,
                None,
                "/storage-pools",
            ),
            (
                Object {
                    kind: "network",
                    name: s("lan"),
                },
                None,
                None,
                "/networks",
            ),
            (
                Object {
                    kind: "ha_group",
                    name: s("g1"),
                },
                None,
                None,
                "/ha-groups",
            ),
            (
                Metrics {
                    kind: "vm",
                    name: s("vm-3"),
                },
                from,
                until,
                "/vms/vm-3?tab=metrics&from=1000&until=2000",
            ),
            (
                Metrics {
                    kind: "node",
                    name: s("svc02"),
                },
                from,
                None,
                "/nodes/svc02?tab=metrics&from=1000",
            ),
            (
                Metrics {
                    kind: "storage_pool",
                    name: s("fast"),
                },
                from,
                until,
                "/storage-pools?from=1000&until=2000",
            ),
            (TopVms, None, None, "/vms"),
            (Alerts { history: false }, None, None, "/alerts"),
            (
                Alerts { history: true },
                from,
                until,
                "/alerts?tab=history&from=1000&until=2000",
            ),
            (Tasks, None, None, "/tasks"),
            (
                Task { id: s("0199c0de") },
                None,
                None,
                "/tasks?task=0199c0de",
            ),
            (
                Audit {
                    user: Some(s("alice")),
                    action: Some(s("POST /vms")),
                },
                from,
                until,
                "/audit?from=1000&until=2000&user=alice&action=POST%20%2Fvms",
            ),
            (
                Audit {
                    user: None,
                    action: None,
                },
                None,
                None,
                "/audit",
            ),
            (
                Capacity { tab: "forecast" },
                None,
                None,
                "/capacity-planning?tab=forecast",
            ),
            (
                Capacity { tab: "ha" },
                None,
                None,
                "/capacity-planning?tab=ha",
            ),
            (
                Capacity { tab: "simulate" },
                None,
                None,
                "/capacity-planning?tab=simulate",
            ),
            (PlacementRecommendations, None, None, "/placement"),
            (PhysicalTopology, None, None, "/?map=1"),
            (NetworkTopology, None, None, "/networks/topology"),
            (
                NodeTopology { node: s("svc01") },
                None,
                None,
                "/nodes/svc01?tab=numa",
            ),
            (
                Hardware { node: s("svc01") },
                None,
                None,
                "/nodes/svc01?tab=hardware",
            ),
            (
                History {
                    kind: Some(s("vm")),
                    key: Some(s("vm-3")),
                },
                None,
                None,
                "/history?kind=vm&key=vm-3",
            ),
            (
                History {
                    kind: None,
                    key: None,
                },
                None,
                None,
                "/history",
            ),
            (
                Flows {
                    vm: Some(s("web-1")),
                    security_group: None,
                },
                None,
                None,
                "/flows?vm=web-1",
            ),
            (
                Object {
                    kind: "security_group",
                    name: s("sg-web"),
                },
                None,
                None,
                "/security-groups/sg-web",
            ),
            (Backups, None, None, "/backups"),
            (BackupJobs, None, None, "/backup-jobs"),
            (DrPlans, None, None, "/dr-plans"),
            (
                DrPlan {
                    name: s("web-tier"),
                },
                None,
                None,
                "/dr-plans/web-tier",
            ),
            (
                Diagnose {
                    kind: "alert",
                    id: s("r1/vm/x"),
                    at: Some(5),
                },
                from,
                until,
                "/diagnose?kind=alert&id=r1%2Fvm%2Fx&at=5",
            ),
            (
                Diagnose {
                    kind: "vm",
                    id: s("web"),
                    at: None,
                },
                None,
                None,
                "/diagnose?kind=vm&id=web",
            ),
            (
                NodeLogs {
                    node: s("svc01"),
                    source: "kernel",
                },
                None,
                None,
                "/nodes/svc01?tab=logs&source=kernel",
            ),
            (VmLogs { vm: s("web-1") }, None, None, "/vms/web-1?tab=logs"),
        ];
        for (target, from, until, want) in table {
            assert_eq!(href(&target, from, until), want, "{target:?}");
        }
    }

    /// 이름이 경로를 바꾸지 못한다: 모든 링크는 같은 출처의 상대 경로이고 이름은 조각 하나에 갇힌다.
    #[test]
    fn names_cannot_escape_their_segment() {
        let evil = "../../x?y=1#z&tab=console //evil.example";
        for target in [
            Object {
                kind: "vm",
                name: evil.into(),
            },
            Metrics {
                kind: "node",
                name: evil.into(),
            },
            Hardware { node: evil.into() },
            DrPlan { name: evil.into() },
            Diagnose {
                kind: "vm",
                id: evil.into(),
                at: None,
            },
            NodeLogs {
                node: evil.into(),
                source: "kernel",
            },
            VmLogs { vm: evil.into() },
            Task { id: evil.into() },
            History {
                kind: Some(evil.into()),
                key: Some(evil.into()),
            },
        ] {
            let link = href(&target, None, None);
            assert!(link.starts_with('/') && !link.starts_with("//"), "{link}");
            for bad in ["//", "#", " ", "../"] {
                assert!(!link.contains(bad), "{bad:?} in {link}");
            }
            assert!(link.matches('?').count() <= 1, "{link}");
            assert!(!link.contains("tab=console"), "{link}");
        }
    }

    #[test]
    fn ids_count_up_per_conversation() {
        let ids = EvidenceIds::default();
        let draft = EvidenceDraft::new(
            "metrics",
            "VM vm-3 metrics",
            Metrics {
                kind: "vm",
                name: "vm-3".into(),
            },
        )
        .param("kind", "vm")
        .param("name", "vm-3")
        .range(Some(10), Some(20))
        .object(Some("id-1"));
        let e1 = ids.assign(
            "metrics",
            "GET /vms/vm-3/metrics/history?range=day".into(),
            draft.clone(),
        );
        assert_eq!(e1.id, "e1");
        assert_eq!(e1.tool, "metrics");
        assert_eq!(e1.href, "/vms/vm-3?tab=metrics&from=10&until=20");
        assert_eq!((e1.from, e1.until), (Some(10), Some(20)));
        assert_eq!(e1.objects, ["id-1"]);
        assert_eq!(e1.code.as_deref(), Some("metrics"));
        assert_eq!(
            e1.params,
            BTreeMap::from([("kind".into(), "vm".into()), ("name".into(), "vm-3".into())])
        );
        assert_eq!(ids.assign("metrics", String::new(), draft.clone()).id, "e2");
        assert_eq!(
            EvidenceIds::resume(7)
                .assign("metrics", String::new(), draft)
                .id,
            "e8"
        );
    }
}
