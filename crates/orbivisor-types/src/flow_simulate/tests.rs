//! 돌려 보기 시험: 표(새 그룹으로 막힘·풀림, 원격 그룹, 기록만, 관측 안 됨·판정 못 함, 닿지 않는 NIC), 닿는 NIC(원격 그룹
//! 구성원 바뀜), 제안 → 바뀜(고르기·고치기·원격 그룹 짝), 제안이 자기 흐름을 막지 않음, 성능(100만 줄).

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::time::Instant;

use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::flow::{FlowKey, FlowRecord};
use crate::flow_suggest::{GroupBy, SuggestInput, SuggestRow, SuggestionEdits, Window, suggest};
use crate::folder::Folder;
use crate::network::Network;
use crate::security_group::Cidr;

fn net(name: &str, sdn: bool) -> Network {
    let spec = if sdn {
        json!({ "sdn": {} })
    } else {
        json!({ "bridge": "br0" })
    };
    Resource::new(name, serde_json::from_value(spec).unwrap())
}

fn vm(name: &str, nics: serde_json::Value) -> Vm {
    let req = json!({ "cpu": { "sockets": 1, "cores": 1, "model": "host" }, "memory_mib": 64,
                      "firmware": "uefi", "machine": "q35", "disks": [], "nics": nics, "power": "stopped" });
    Resource::new(name, serde_json::from_value(req).unwrap())
}

fn sdn(ip: &str, groups: &[&str]) -> serde_json::Value {
    json!([{ "network": "ovn", "model": "virtio", "ips": [ip], "security_groups": groups }])
}

fn group(name: &str, rules: serde_json::Value) -> SecurityGroup {
    Resource::new(
        name,
        serde_json::from_value(json!({ "rules": rules })).unwrap(),
    )
}

struct W {
    vms: Vec<Vm>,
    networks: Vec<Network>,
    folders: Vec<Folder>,
    groups: Vec<SecurityGroup>,
}

impl W {
    fn new(vms: Vec<Vm>, groups: Vec<SecurityGroup>) -> Self {
        Self {
            vms,
            networks: vec![net("ovn", true), net("lan", false)],
            folders: vec![],
            groups,
        }
    }

    fn world(&self) -> World<'_> {
        World {
            vms: &self.vms,
            folders: &self.folders,
            networks: &self.networks,
            groups: &self.groups,
        }
    }

    fn id(&self, name: &str) -> Uuid {
        self.vms.iter().find(|v| v.name == name).unwrap().id
    }

    fn all_observed(&self) -> BTreeMap<NicRef, ObservedSpan> {
        self.vms
            .iter()
            .flat_map(|v| {
                (0..v.spec.nics.len()).map(move |i| {
                    (
                        NicRef {
                            vm: v.id,
                            index: i as u32,
                        },
                        ObservedSpan { from: 0, to: 1 },
                    )
                })
            })
            .collect()
    }
}

fn rec(vm: Uuid, dir: FlowDir, peer: &str, proto: u8, port: u16, count: u64) -> FlowRecord {
    let ip: IpAddr = peer.parse().unwrap();
    FlowRecord {
        key: FlowKey {
            vm,
            nic: 0,
            dir,
            peer: Some(Cidr {
                addr: ip,
                prefix: if ip.is_ipv4() { 32 } else { 128 },
            }),
            proto,
            port,
            verdict: Verdict::Observe,
            rule: RuleRef::Observe,
        },
        count,
        first_ms: 1,
        last_ms: 2,
        peer_ref: None,
        sampled: false,
        folded: false,
    }
}

/// 바뀜을 얹고 돌려 본다(관측은 `observed`, 없으면 모든 NIC)
fn run(
    w: &W,
    change: &PolicyChange,
    rows: &[FlowRecord],
    observed: Option<BTreeMap<NicRef, ObservedSpan>>,
) -> Simulation {
    let before = w.world();
    let changed = apply_change(&before, change).unwrap();
    let after = changed.world(&before);
    let affected = affected_nics(&before, &after);
    let observed = observed.unwrap_or_else(|| w.all_observed());
    simulate(&SimulateInput {
        before,
        after,
        affected: &affected,
        observed: &observed,
        rows,
    })
}

fn gchange(name: &str, rules: serde_json::Value, mode: &str) -> GroupChange {
    GroupChange {
        name: name.into(),
        spec: serde_json::from_value(json!({ "rules": rules, "mode": mode })).unwrap(),
    }
}

fn nic(vm: Uuid, groups: &[&str]) -> NicChange {
    NicChange {
        vm,
        nic: 0,
        security_groups: groups.iter().map(|g| g.to_string()).collect(),
    }
}

/// 새 그룹: 443만 여는 그룹을 걸면 22는 막히고, 나가기는 그대로, 닿지 않는 VM의 줄은 보지 않는다.
#[test]
fn a_new_group_blocks_what_it_does_not_admit() {
    let w = W::new(
        vec![
            vm("web", sdn("10.0.0.1", &[])),
            vm("other", sdn("10.0.0.2", &[])),
        ],
        vec![],
    );
    let web = w.id("web");
    let rows = vec![
        rec(web, FlowDir::In, "203.0.113.5", 6, 443, 900),
        rec(web, FlowDir::In, "203.0.113.6", 6, 22, 7),
        rec(web, FlowDir::In, "203.0.113.7", 6, 22, 30),
        rec(web, FlowDir::Out, "198.51.100.1", 17, 53, 50),
        rec(w.id("other"), FlowDir::In, "203.0.113.5", 6, 22, 1),
    ];
    let change = PolicyChange {
        groups: vec![gchange(
            "sg-web",
            json!([{ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "443" }]),
            "enforce",
        )],
        nics: vec![nic(web, &["sg-web"])],
    };
    let s = run(&w, &change, &rows, None);
    assert_eq!(
        (s.nics, s.unobserved_nics, s.flows, s.unknown),
        (1, 0, 4, 0)
    );
    assert_eq!(s.connections, 987);
    assert_eq!((s.would_block, s.newly_allowed), (2, 0));
    assert_eq!(s.groups.len(), 1);
    let g = &s.groups[0];
    assert_eq!(g.group, "sg-web");
    assert_eq!((g.would_block_flows, g.would_block_connections), (2, 37));
    // 수 큰 것부터
    let ports: Vec<(u64, Verdict, Verdict)> = g
        .would_block
        .iter()
        .map(|f| (f.record.count, f.now, f.then))
        .collect();
    assert_eq!(
        ports,
        [
            (30, Verdict::Observe, Verdict::Deny),
            (7, Verdict::Observe, Verdict::Deny)
        ]
    );
    assert_eq!(g.would_block[0].then_rule, RuleRef::DefaultIn);
    // 직렬화 꼴: 기록 칸은 같은 높이
    let v = serde_json::to_value(&g.would_block[0]).unwrap();
    assert_eq!(
        (v["port"].as_u64(), v["then"].as_str()),
        (Some(22), Some("deny"))
    );
    assert_eq!(v["then_rule"], "default-in");
}

/// 원격 그룹: db의 5432는 sg-app 구성원에게만. app을 sg-app에 넣으면(구성원 바뀜) 그 원격 그룹을 가리키는 db NIC도 닿는다.
#[test]
fn remote_groups_follow_members() {
    let db_group = group(
        "sg-db",
        json!([{ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432", "remote_group": "sg-app" }]),
    );
    let app_group = group("sg-app", json!([]));
    let w = W::new(
        vec![
            vm("db", sdn("10.0.0.10", &["sg-db"])),
            vm("app", sdn("10.0.0.20", &[])),
            vm("stray", sdn("10.0.0.30", &[])),
        ],
        vec![db_group, app_group],
    );
    let db = w.id("db");
    let rows = vec![
        rec(db, FlowDir::In, "10.0.0.20", 6, 5432, 100),
        rec(db, FlowDir::In, "10.0.0.30", 6, 5432, 3),
    ];
    // app이 sg-app에 들면: db의 그룹은 그대로지만 원격 그룹 구성원이 바뀌어 db NIC가 닿음 → app에서 오는 것이 풀림
    let change = PolicyChange {
        groups: vec![],
        nics: vec![nic(w.id("app"), &["sg-app"])],
    };
    let before = w.world();
    let changed = apply_change(&before, &change).unwrap();
    let affected = affected_nics(&before, &changed.world(&before));
    assert!(
        affected.contains(&NicRef { vm: db, index: 0 }),
        "{affected:?}"
    );
    assert!(affected.contains(&NicRef {
        vm: w.id("app"),
        index: 0
    }));
    assert!(!affected.contains(&NicRef {
        vm: w.id("stray"),
        index: 0
    }));
    let s = run(&w, &change, &rows, None);
    assert_eq!((s.would_block, s.newly_allowed), (0, 1));
    assert_eq!(s.groups[0].group, "sg-db");
    assert_eq!(s.groups[0].newly_allowed_connections, 100);
    // stray만 넣으면 그 반대는 없다(이미 막힘 → 풀림)
    let s = run(
        &w,
        &PolicyChange {
            groups: vec![],
            nics: vec![nic(w.id("stray"), &["sg-app"])],
        },
        &rows,
        None,
    );
    assert_eq!((s.would_block, s.newly_allowed), (0, 1));
}

/// 기록만: 바뀐 뒤 `would_deny`도 막힐 것으로 센다. 기존 그룹에 규칙을 더하면 막혔던 것이 풀린다.
#[test]
fn audit_groups_and_newly_allowed() {
    let w = W::new(
        vec![vm("a", sdn("10.0.0.1", &["base"]))],
        vec![group(
            "base",
            json!([{ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80" }]),
        )],
    );
    let a = w.id("a");
    let rows = vec![
        rec(a, FlowDir::In, "192.0.2.1", 6, 80, 10),
        rec(a, FlowDir::In, "192.0.2.1", 6, 8080, 4),
    ];
    // 기록만으로 80을 막는 규칙을 앞에: 80은 막힐 뻔함, 8080은 지금도 막힘
    let s = run(
        &w,
        &PolicyChange {
            groups: vec![gchange(
                "base",
                json!([
                    { "direction": "in", "action": "drop", "protocol": "tcp", "ports": "80" },
                    { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "443" }
                ]),
                "audit",
            )],
            nics: vec![],
        },
        &rows,
        None,
    );
    assert_eq!((s.would_block, s.newly_allowed), (1, 0), "{s:?}");
    let g = &s.groups[0];
    assert_eq!(g.would_block[0].then, Verdict::WouldDeny);
    // 기록만 그룹뿐인 NIC는 기본 들어오기도 기록만이지만 막힐 뻔함은 막힘으로 센다(집행하면 막힘) — 8080은 바뀜 없음
    // 8080을 여는 규칙을 더함
    let s = run(
        &w,
        &PolicyChange {
            groups: vec![gchange(
                "base",
                json!([
                    { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80" },
                    { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "8080" }
                ]),
                "enforce",
            )],
            nics: vec![],
        },
        &rows,
        None,
    );
    assert_eq!((s.would_block, s.newly_allowed), (0, 1));
}

/// 관측 안 된 NIC는 모름, 규칙으로 못 나타내는 프로토콜·다 접힌 상대는 판정하지 못함, 바뀌지 않는 뜻이면 닿지 않음.
#[test]
fn unknowns_and_unaffected() {
    let w = W::new(
        vec![vm("a", sdn("10.0.0.1", &[])), vm("b", sdn("10.0.0.2", &[]))],
        vec![group("same", json!([]))],
    );
    let (a, b) = (w.id("a"), w.id("b"));
    let mut folded = rec(a, FlowDir::In, "192.0.2.1", 6, 22, 1);
    folded.key.peer = None;
    let rows = vec![
        rec(a, FlowDir::In, "192.0.2.1", 47, 0, 5),
        folded,
        rec(a, FlowDir::In, "192.0.2.1", 6, 22, 2),
        // 관측되지 않은 NIC의 줄은 셈하지 않는다
        rec(b, FlowDir::In, "192.0.2.1", 6, 22, 9),
    ];
    let observed: BTreeMap<_, _> = [(NicRef { vm: a, index: 0 }, ObservedSpan { from: 0, to: 1 })]
        .into_iter()
        .collect();
    let change = PolicyChange {
        groups: vec![],
        nics: vec![nic(a, &["same"]), nic(b, &["same"])],
    };
    let s = run(&w, &change, &rows, Some(observed));
    assert_eq!(
        (s.nics, s.unobserved_nics, s.unknown, s.flows),
        (2, 1, 2, 1)
    );
    assert_eq!(s.unobserved, vec![FlowNic { vm: b, nic: 0 }]);
    assert_eq!(s.would_block, 1);
    // 같은 뜻으로 바꾸기(빈 그룹 → 같은 빈 그룹 이름 바꾸기 없음)는 닿지 않음
    let w2 = W::new(
        vec![vm("a", sdn("10.0.0.1", &["same"]))],
        vec![group("same", json!([]))],
    );
    let before = w2.world();
    let changed = apply_change(
        &before,
        &PolicyChange {
            groups: vec![gchange("same", json!([]), "enforce")],
            nics: vec![],
        },
    )
    .unwrap();
    assert!(affected_nics(&before, &changed.world(&before)).is_empty());
}

/// 바뀜 검사
#[test]
fn change_errors() {
    let w = W::new(vec![vm("a", sdn("10.0.0.1", &[]))], vec![]);
    let a = w.id("a");
    let bad = |c: PolicyChange| apply_change(&w.world(), &c).unwrap_err();
    assert_eq!(
        bad(PolicyChange {
            groups: vec![],
            nics: vec![nic(a, &["nope"])]
        }),
        ChangeError::MissingGroup(a, 0, "nope".into())
    );
    assert_eq!(
        bad(PolicyChange {
            groups: vec![],
            nics: vec![NicChange {
                vm: a,
                nic: 3,
                security_groups: vec![]
            }]
        }),
        ChangeError::UnknownNic(a, 3)
    );
    let x = Uuid::now_v7();
    assert_eq!(
        bad(PolicyChange {
            groups: vec![],
            nics: vec![nic(x, &[])]
        }),
        ChangeError::UnknownVm(x)
    );
    assert!(matches!(
        bad(PolicyChange {
            groups: vec![gchange(
                "g",
                json!([{ "direction": "in", "action": "accept", "remote_group": "ghost" }]),
                "enforce"
            )],
            nics: vec![]
        }),
        ChangeError::Group(..)
    ));
    assert_eq!(
        bad(PolicyChange {
            groups: vec![
                gchange("g", json!([]), "enforce"),
                gchange("g", json!([]), "audit")
            ],
            nics: vec![]
        }),
        ChangeError::Twice("g".into())
    );
    assert!(matches!(
        bad(PolicyChange {
            groups: vec![gchange("Bad_Name", json!([]), "enforce")],
            nics: vec![]
        }),
        ChangeError::Group(..)
    ));
    // 서로 가리키는 새 그룹 둘은 된다
    apply_change(
        &w.world(),
        &PolicyChange {
            groups: vec![
                gchange(
                    "x",
                    json!([{ "direction": "in", "action": "accept", "remote_group": "y" }]),
                    "enforce",
                ),
                gchange(
                    "y",
                    json!([{ "direction": "in", "action": "accept", "remote_group": "x" }]),
                    "enforce",
                ),
            ],
            nics: vec![nic(a, &["x", "y"])],
        },
    )
    .unwrap();
}

/// 3계층(web·app·db, SDN): 제안 엔진의 답을 바뀜으로 옮겨 그 흐름에 돌려 보면 막힐 것이 없고, 엔진이 보지 못한 흐름(22)은 막힌다.
/// 고르기: 원격 그룹 짝을 고르지 않으면 거절, 없는 이름·열쇠 거절, 아무것도 고르지 않으면 거절.
#[test]
fn a_suggestion_does_not_block_its_own_flows() {
    let w = W::new(
        vec![
            vm("web-01", sdn("10.1.0.11", &[])),
            vm("web-02", sdn("10.1.0.12", &[])),
            vm("app-01", sdn("10.1.0.21", &[])),
            vm("db-01", sdn("10.1.0.31", &[])),
        ],
        vec![],
    );
    let ip = |n: &str| -> &str {
        match n {
            "web-01" => "10.1.0.11",
            "web-02" => "10.1.0.12",
            "app-01" => "10.1.0.21",
            _ => "10.1.0.31",
        }
    };
    // VM 사이 흐름: 받는 쪽 in 줄과 보낸 쪽 out 줄(상대는 풀린 VM)
    let vm_flow = |src: &str, dst: &str, port: u16, count: u64| {
        let peer = |id: Uuid| {
            Some(crate::flow::PeerRef {
                kind: crate::flow::PeerKind::Vm,
                id: Some(id),
                nic: Some(0),
            })
        };
        let mut i = rec(w.id(dst), FlowDir::In, ip(src), 6, port, count);
        i.peer_ref = peer(w.id(src));
        let mut o = rec(w.id(src), FlowDir::Out, ip(dst), 6, port, count);
        o.peer_ref = peer(w.id(dst));
        [i, o]
    };
    let mut rows = vec![];
    for web in ["web-01", "web-02"] {
        rows.push(rec(w.id(web), FlowDir::In, "203.0.113.10", 6, 443, 500));
        rows.extend(vm_flow(web, "app-01", 8080, 900));
    }
    rows.extend(vm_flow("app-01", "db-01", 5432, 2000));
    let scope: BTreeSet<NicRef> = w.all_observed().into_keys().collect();
    let observed: BTreeMap<NicRef, ObservedSpan> = scope
        .iter()
        .map(|n| {
            (
                *n,
                ObservedSpan {
                    from: 0,
                    to: 7 * 86_400,
                },
            )
        })
        .collect();
    let suggest_rows: Vec<SuggestRow> = rows
        .iter()
        .map(|r| SuggestRow {
            record: r.clone(),
            days: 7,
        })
        .collect();
    let out = suggest(&SuggestInput {
        world: w.world(),
        scope: &scope,
        observed: &observed,
        flows: &suggest_rows,
        window: Window {
            from: 0,
            to: 7 * 86_400,
        },
        group_by: &GroupBy::Behavior,
        egress: false,
        include_denied: false,
        edits: &SuggestionEdits::default(),
    })
    .unwrap();
    assert_eq!(out.groups.len(), 3, "{:?}", out.groups);
    let all = suggestion_change(&out, &w.world(), &Selection::default()).unwrap();
    assert_eq!(all.groups.len(), 3);
    assert_eq!(all.nics.len(), 4);
    assert!(
        all.groups
            .iter()
            .all(|(_, s)| s.mode == SecurityGroupMode::Enforce)
    );
    let mut probe = rows.clone();
    probe.push(rec(w.id("db-01"), FlowDir::In, ip("web-01"), 6, 22, 1));
    let s = run(&w, &all.change(&w.world()), &probe, Some(observed.clone()));
    assert_eq!(s.would_block, 1, "{s:?}");
    assert_eq!(s.groups.len(), 1);
    assert_eq!(s.groups[0].would_block[0].record.key.port, 22);
    // 모드는 고른 대로
    let audit = suggestion_change(
        &out,
        &w.world(),
        &Selection {
            mode: SecurityGroupMode::Audit,
            ..Selection::default()
        },
    )
    .unwrap();
    assert!(
        audit
            .groups
            .iter()
            .all(|(_, s)| s.mode == SecurityGroupMode::Audit)
    );
    // 다른 새 그룹을 원격 그룹으로 가리키는 묶음(app — web 둘에게서 8080)만 고르면 가리키는 그룹이 없어 거절
    let pointing = out
        .rules
        .iter()
        .find(|r| r.rule.remote_group.as_ref().is_some_and(|g| g != &r.group))
        .unwrap_or_else(|| panic!("{:?}", out.rules));
    let only_db = [out
        .groups
        .iter()
        .find(|g| g.security_group == pointing.group)
        .unwrap()
        .name
        .clone()];
    let err = suggestion_change(
        &out,
        &w.world(),
        &Selection {
            groups: Some(&only_db),
            ..Selection::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), "remote_group_unselected", "{err}");
    let ghost = ["ghost".to_string()];
    for sel in [
        Selection {
            groups: Some(&ghost),
            ..Selection::default()
        },
        Selection {
            fixes: Some(&ghost),
            ..Selection::default()
        },
    ] {
        assert_eq!(
            suggestion_change(&out, &w.world(), &sel)
                .unwrap_err()
                .code(),
            "bad_request"
        );
    }
    let none: [String; 0] = [];
    assert_eq!(
        suggestion_change(
            &out,
            &w.world(),
            &Selection {
                groups: Some(&none),
                fixes: Some(&none),
                ..Selection::default()
            }
        )
        .unwrap_err(),
        SelectError::Nothing
    );
}

/// 고치기: 좁히기·빼기를 뒤 순번부터 얹고, 규칙이 바뀌었으면 거절
#[test]
fn fixes_rewrite_existing_rules() {
    let legacy = group(
        "legacy",
        json!([
            { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" },
            { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80" },
            { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "443" },
        ]),
    );
    let gid = legacy.id;
    let mut w = W::new(vec![vm("a", sdn("10.0.0.1", &["legacy"]))], vec![legacy]);
    let rule = |i: usize| w.groups[0].spec.rules[i].clone();
    let narrowed: Rule = serde_json::from_value(
        json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22", "remote": "10.0.5.0/24" }),
    )
    .unwrap();
    let fix =
        |key: &str, kind: FixKind, index: u32, rule: Rule, replacement: Vec<Rule>| SuggestedFix {
            key: key.into(),
            kind,
            group: "legacy".into(),
            group_id: gid,
            index,
            rule,
            replacement,
            confidence: crate::flow_suggest::Confidence::High,
            score: 90,
            connections: 1,
            evidence: vec![],
        };
    let out = SuggestOutput {
        fixes: vec![
            fix(
                "fix/legacy/0/narrow",
                FixKind::Narrow,
                0,
                rule(0),
                vec![narrowed.clone()],
            ),
            fix("fix/legacy/1/remove", FixKind::Remove, 1, rule(1), vec![]),
        ],
        ..SuggestOutput::default()
    };
    let sel = suggestion_change(&out, &w.world(), &Selection::default()).unwrap();
    assert!(sel.groups.is_empty() && sel.nics.is_empty());
    assert_eq!(sel.fixes.len(), 1);
    let f = &sel.fixes[0];
    assert_eq!(f.rules, vec![narrowed, rule(2)]);
    assert_eq!(f.before.len(), 3);
    assert_eq!(f.keys.len(), 2);
    // 하나만 고르기
    let one = ["fix/legacy/1/remove".to_string()];
    let sel = suggestion_change(
        &out,
        &w.world(),
        &Selection {
            fixes: Some(&one),
            ..Selection::default()
        },
    )
    .unwrap();
    assert_eq!(sel.fixes[0].rules, vec![rule(0), rule(2)]);
    // 돌려 보기 바뀜은 그 그룹의 스펙을 바꾼다
    let change = sel.change(&w.world());
    assert_eq!(change.groups[0].name, "legacy");
    assert_eq!(change.groups[0].spec.rules.len(), 2);
    // 셈한 뒤 규칙이 바뀌면 거절
    w.groups[0].spec.rules.remove(0);
    assert_eq!(
        suggestion_change(&out, &w.world(), &Selection::default())
            .unwrap_err()
            .code(),
        "suggestion_stale"
    );
}

/// 성능(설계 §9.1): 닿는 NIC 1,000개의 100만 줄을 5초 안(배포 빌드 — 시험 빌드는 줄 수를 줄여 같은 몫으로 견줌).
#[test]
fn a_million_rows_in_five_seconds() {
    let release = !cfg!(debug_assertions);
    let n_rows: usize = if release { 1_000_000 } else { 100_000 };
    let rules: Vec<serde_json::Value> = (0..20)
        .map(|i| json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": format!("{}", 8000 + i) }))
        .collect();
    let vms: Vec<Vm> = (0..1_000)
        .map(|i| {
            vm(
                &format!("vm-{i}"),
                sdn(&format!("10.2.{}.{}", i / 250, i % 250 + 1), &[]),
            )
        })
        .collect();
    let w = W::new(vms, vec![]);
    let change = PolicyChange {
        groups: vec![gchange("sg-big", json!(rules), "enforce")],
        nics: w.vms.iter().map(|v| nic(v.id, &["sg-big"])).collect(),
    };
    let rows: Vec<FlowRecord> = (0..n_rows)
        .map(|i| {
            let v = &w.vms[i % w.vms.len()];
            rec(
                v.id,
                if i % 3 == 0 {
                    FlowDir::Out
                } else {
                    FlowDir::In
                },
                &format!("192.0.{}.{}", (i / 256) % 256, i % 256),
                6,
                7990 + (i % 40) as u16,
                1,
            )
        })
        .collect();
    let started = Instant::now();
    let s = run(&w, &change, &rows, None);
    let took = started.elapsed();
    assert_eq!(s.flows, n_rows as u64);
    assert!(s.would_block > 0);
    let budget = std::time::Duration::from_secs(5) * (n_rows as u32) / 1_000_000;
    // 시험 빌드는 최적화가 없어 열 배 넉넉히
    let budget = if release { budget } else { budget * 10 };
    assert!(
        took < budget,
        "{n_rows} rows took {took:?} (budget {budget:?})"
    );
}
