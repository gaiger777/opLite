//! fleet 찾기(계획 90-2 — 설계 §6): 질의 파서와 맞춤·순서·합치기. 리더는 캐시의 원격 인벤토리에서, API 노드는 허브 자신의
//! 인벤토리에서 같은 [`Query`]로 맞는 줄을 고르고, API 노드가 둘을 [`finish`]로 합친다(같은 VM id가 두 클러스터에 보이면
//! 한 줄 — 옮기는 중).
//!
//! 질의 `q`: 빈칸으로 나눈 낱말을 모두 만족(AND)하는 줄. 그냥 낱말은 이름 부분(대소문자 무시), `ip:<앞부분>`, `mac:<앞부분>`
//! (`-`도 `:`로), `label:<열쇠>`(있음)·`label:<열쇠>=<값>`, `id:<앞부분>`. 맞음 정도는 이름 낱말이 이름과 같으면 0, 앞부분이면 1,
//! 가운데면 2(이름 낱말이 없으면 0)이고 순서는 (맞음 정도, 클러스터 이름, 줄 이름)이다.

use std::collections::HashMap;

use orbivisor_types::fleet::{
    FleetHitCluster, FleetMoveBetween, FleetSearchHit, FleetSearchParams, InventoryKind,
    InventoryRow, MoveDir,
};
use uuid::Uuid;

/// `limit`의 기본값
pub(crate) const DEFAULT_LIMIT: usize = 200;
/// `limit`의 상한(답이 피어 RPC 상한 16 MiB보다 훨씬 작게)
pub(crate) const MAX_LIMIT: usize = 1000;

/// 질의 낱말 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Term {
    /// 이름 부분(소문자)
    Name(String),
    Ip(String),
    /// MAC 앞부분(소문자, `:` 구분)
    Mac(String),
    Label(String, Option<String>),
    /// id 앞부분(소문자)
    Id(String),
}

/// 풀어 둔 찾기 질의
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Query {
    pub terms: Vec<Term>,
    pub kind: Option<InventoryKind>,
    /// 원격 이름(허브 자신은 클러스터 이름)
    pub cluster: Option<String>,
    /// 줄 `state`(소문자)
    pub state: Option<String>,
    pub limit: usize,
}

/// 종류 이름(`vm`·`node`·`network`·`pool`)
pub(crate) fn parse_kind(kind: &str) -> Result<InventoryKind, String> {
    match kind {
        "vm" => Ok(InventoryKind::Vm),
        "node" => Ok(InventoryKind::Node),
        "network" => Ok(InventoryKind::Network),
        "pool" => Ok(InventoryKind::Pool),
        other => Err(format!(
            "unknown kind {other:?} (expected vm, node, network or pool)"
        )),
    }
}

/// 쿼리를 푼다. 모르는 종류·빈 접두 값은 오류(400), `limit`은 1~1,000으로 묶는다.
pub(crate) fn parse(p: &FleetSearchParams) -> Result<Query, String> {
    let mut terms = Vec::new();
    for word in p.q.split_whitespace() {
        let term = match word.split_once(':') {
            Some(("ip", v)) => Term::Ip(non_empty("ip", v)?.to_ascii_lowercase()),
            Some(("mac", v)) => {
                Term::Mac(non_empty("mac", v)?.to_ascii_lowercase().replace('-', ":"))
            }
            Some(("id", v)) => Term::Id(non_empty("id", v)?.to_ascii_lowercase()),
            Some(("label", v)) => {
                let v = non_empty("label", v)?;
                match v.split_once('=') {
                    Some((k, val)) => Term::Label(k.to_string(), Some(val.to_string())),
                    None => Term::Label(v.to_string(), None),
                }
            }
            // `a:b`처럼 모르는 접두는 이름 낱말로 둔다(이름에 `:`이 있을 수 있음).
            _ => Term::Name(word.to_lowercase()),
        };
        terms.push(term);
    }
    let kind = p
        .kind
        .as_deref()
        .filter(|k| !k.is_empty())
        .map(parse_kind)
        .transpose()?;
    Ok(Query {
        terms,
        kind,
        cluster: p.cluster.clone().filter(|c| !c.is_empty()),
        state: p
            .state
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase),
        limit: p.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
    })
}

fn non_empty<'a>(prefix: &str, v: &'a str) -> Result<&'a str, String> {
    if v.is_empty() {
        Err(format!("{prefix}: needs a value"))
    } else {
        Ok(v)
    }
}

fn starts_with_ignore_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

impl Query {
    /// 이 클러스터(`key` — 원격 이름 또는 허브 자신의 이름)를 볼지
    pub(crate) fn wants_cluster(&self, key: &str) -> bool {
        self.cluster.as_deref().is_none_or(|c| c == key)
    }

    /// 줄이 맞으면 맞음 정도(작을수록 잘 맞음). `name_lc`는 줄 이름의 소문자.
    pub(crate) fn score(&self, row: &InventoryRow, name_lc: &str) -> Option<u8> {
        if self.kind.is_some_and(|k| k != row.k) {
            return None;
        }
        if let Some(s) = &self.state
            && !row.state.eq_ignore_ascii_case(s)
        {
            return None;
        }
        let mut score: Option<u8> = None;
        for term in &self.terms {
            match term {
                Term::Name(w) => {
                    let s = if name_lc == w {
                        0
                    } else if name_lc.starts_with(w.as_str()) {
                        1
                    } else if name_lc.contains(w.as_str()) {
                        2
                    } else {
                        return None;
                    };
                    score = Some(score.map_or(s, |old| old.max(s)));
                }
                Term::Ip(p) => {
                    if !row.ips.iter().any(|ip| starts_with_ignore_case(ip, p)) {
                        return None;
                    }
                }
                Term::Mac(p) => {
                    if !row.macs.iter().any(|m| starts_with_ignore_case(m, p)) {
                        return None;
                    }
                }
                Term::Label(k, v) => match (row.labels.get(k), v) {
                    (Some(_), None) => {}
                    (Some(got), Some(want)) if got == want => {}
                    _ => return None,
                },
                Term::Id(p) => {
                    if !row.id.to_string().starts_with(p.as_str()) {
                        return None;
                    }
                }
            }
        }
        Some(score.unwrap_or(0))
    }
}

/// 찾기에 쓰는 인벤토리: 줄과 미리 만든 소문자 이름, 메모리 셈(캐시 상한)
#[derive(Debug, Default)]
pub(crate) struct Indexed {
    pub rows: Vec<InventoryRow>,
    names: Vec<String>,
    /// 메모리 꼴 크기 어림(바이트)
    pub bytes: usize,
}

/// 줄 하나의 메모리 꼴 어림: 고정 부분 + 글자 칸
fn row_bytes(r: &InventoryRow) -> usize {
    200 + r.name.len() * 2
        + r.state.len()
        + r.folder_path.as_ref().map_or(0, String::len)
        + r.node.as_ref().map_or(0, String::len)
        + r.gpu.as_ref().map_or(0, String::len)
        + r.labels
            .iter()
            .map(|(k, v)| k.len() + v.len() + 48)
            .sum::<usize>()
        + r.ips
            .iter()
            .chain(&r.macs)
            .map(|s| s.len() + 24)
            .sum::<usize>()
}

impl Indexed {
    pub(crate) fn new(rows: Vec<InventoryRow>) -> Self {
        let names = rows.iter().map(|r| r.name.to_lowercase()).collect();
        let bytes = rows.iter().map(row_bytes).sum();
        Self { rows, names, bytes }
    }

    /// 맞는 줄(맞음 정도와 함께)
    pub(crate) fn matches<'a>(
        &'a self,
        q: &'a Query,
    ) -> impl Iterator<Item = (u8, &'a InventoryRow)> + 'a {
        self.rows
            .iter()
            .zip(&self.names)
            .filter_map(|(row, name)| q.score(row, name).map(|s| (s, row)))
    }
}

/// 맞는 줄을 `hits`에 더한다(맞음 정도와 함께). 같은 종류·정도가 많아도 나중에 [`finish`]가 자른다.
pub(crate) fn collect(
    q: &Query,
    cluster: &FleetHitCluster,
    inv: &Indexed,
    hits: &mut Vec<(u8, FleetSearchHit)>,
) {
    hits.extend(inv.matches(q).map(|(s, row)| {
        (
            s,
            FleetSearchHit {
                cluster: cluster.clone(),
                row: row.clone(),
                moving_between: None,
            },
        )
    }));
}

/// 맞는 줄을 순서대로 놓고 `limit`까지 자른다(맞음 정도와 함께 — 리더가 먼저 자를 때). 둘째 값은 잘랐는지.
pub(crate) fn rank(
    mut hits: Vec<(u8, FleetSearchHit)>,
    limit: usize,
) -> (Vec<(u8, FleetSearchHit)>, bool) {
    hits.sort_by(|(sa, a), (sb, b)| {
        sa.cmp(sb)
            .then_with(|| a.cluster.name.cmp(&b.cluster.name))
            .then_with(|| a.row.name.cmp(&b.row.name))
            .then_with(|| a.row.id.cmp(&b.row.id))
    });
    let truncated = hits.len() > limit;
    hits.truncate(limit);
    (hits, truncated)
}

/// 옮기는 쪽이 이 줄인지: 나가는 표시(`moving.dir = out`) 또는 클러스터 안 단계 `migrating`
fn is_source(row: &InventoryRow) -> bool {
    row.moving.as_ref().is_some_and(|m| m.dir == MoveDir::Out) || row.state == "migrating"
}

/// 허브 자신과 원격들의 맞는 줄을 합친다: 같은 VM id가 두 클러스터에 보이면 한 줄(나가는 쪽 줄에 `moving_between`), 그다음
/// 순서대로 `limit`까지. 맞음 정도는 질의로 다시 셈한다(리더가 보낸 줄에는 정도가 없다). 둘째 값은 잘랐는지.
pub(crate) fn finish(q: &Query, hits: Vec<FleetSearchHit>) -> (Vec<FleetSearchHit>, bool) {
    let mut by_vm: HashMap<Uuid, Vec<usize>> = HashMap::new();
    for (i, h) in hits.iter().enumerate() {
        if h.row.k == InventoryKind::Vm {
            by_vm.entry(h.row.id).or_default().push(i);
        }
    }
    let mut drop = vec![false; hits.len()];
    let mut between: HashMap<usize, FleetMoveBetween> = HashMap::new();
    for idx in by_vm.values().filter(|v| v.len() > 1) {
        let src = idx
            .iter()
            .copied()
            .find(|&i| is_source(&hits[i].row))
            .unwrap_or(idx[0]);
        let Some(dst) = idx
            .iter()
            .copied()
            .find(|&i| i != src && hits[i].cluster.name != hits[src].cluster.name)
        else {
            continue;
        };
        for &i in idx {
            drop[i] = i != src;
        }
        between.insert(
            src,
            FleetMoveBetween {
                from: hits[src].cluster.name.clone(),
                to: hits[dst].cluster.name.clone(),
            },
        );
    }
    let scored: Vec<(u8, FleetSearchHit)> = hits
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !drop[*i])
        .map(|(i, mut h)| {
            h.moving_between = between.remove(&i);
            let s = q
                .score(&h.row, &h.row.name.to_lowercase())
                .unwrap_or(u8::MAX);
            (s, h)
        })
        .collect();
    let (ranked, truncated) = rank(scored, q.limit);
    (ranked.into_iter().map(|(_, h)| h).collect(), truncated)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orbivisor_types::fleet::{FleetFreshness, FleetMoving};

    use super::*;

    fn row(k: InventoryKind, name: &str) -> InventoryRow {
        InventoryRow {
            k,
            id: Uuid::now_v7(),
            name: name.into(),
            folder_path: None,
            labels: BTreeMap::new(),
            state: "running".into(),
            node: None,
            ips: vec![],
            macs: vec![],
            vcpus: None,
            mem_mib: None,
            pool_kind: None,
            network_kind: None,
            template: false,
            gpu: None,
            moving: None,
        }
    }

    fn q(s: &str) -> Query {
        parse(&FleetSearchParams {
            q: s.into(),
            ..FleetSearchParams::default()
        })
        .unwrap()
    }

    fn cluster(name: &str) -> FleetHitCluster {
        FleetHitCluster {
            name: name.into(),
            remote: Some(name.into()),
            state: FleetFreshness::Fresh,
        }
    }

    #[test]
    fn queries_parse_prefixes_and_bounds() {
        assert_eq!(
            q("Web ip:10.0.5. MAC:52-54 mac:52-54:00 label:tier=web label:pci id:0193AB foo:bar")
                .terms,
            vec![
                Term::Name("web".into()),
                Term::Ip("10.0.5.".into()),
                Term::Name("mac:52-54".into()),
                Term::Mac("52:54:00".into()),
                Term::Label("tier".into(), Some("web".into())),
                Term::Label("pci".into(), None),
                Term::Id("0193ab".into()),
                Term::Name("foo:bar".into()),
            ]
        );
        let p = |limit, kind: &str| FleetSearchParams {
            kind: Some(kind.into()),
            limit,
            ..FleetSearchParams::default()
        };
        assert_eq!(parse(&p(None, "vm")).unwrap().limit, DEFAULT_LIMIT);
        assert_eq!(parse(&p(Some(0), "")).unwrap().limit, 1);
        assert_eq!(parse(&p(Some(99_999), "pool")).unwrap().limit, MAX_LIMIT);
        assert_eq!(
            parse(&p(None, "pool")).unwrap().kind,
            Some(InventoryKind::Pool)
        );
        assert!(parse(&p(None, "router")).is_err());
        for bad in ["ip:", "mac:", "id:", "label:"] {
            assert!(
                parse(&FleetSearchParams {
                    q: bad.into(),
                    ..FleetSearchParams::default()
                })
                .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn rows_match_every_term_and_score_by_name() {
        let mut web = row(InventoryKind::Vm, "Web-1");
        web.ips = vec!["10.0.5.7".into()];
        web.macs = vec!["52:54:00:AA:00:01".into()];
        web.labels.insert("tier".into(), "web".into());
        let lc = web.name.to_lowercase();
        assert_eq!(q("web-1").score(&web, &lc), Some(0));
        assert_eq!(q("WEB").score(&web, &lc), Some(1));
        assert_eq!(q("b-1").score(&web, &lc), Some(2));
        assert_eq!(q("").score(&web, &lc), Some(0));
        assert_eq!(q("ip:10.0.5.").score(&web, &lc), Some(0));
        assert_eq!(q("ip:10.0.6.").score(&web, &lc), None);
        assert_eq!(q("mac:52:54:00:aa").score(&web, &lc), Some(0));
        assert_eq!(q("label:tier=web web").score(&web, &lc), Some(1));
        assert_eq!(q("label:tier=db").score(&web, &lc), None);
        assert_eq!(q("label:tier").score(&web, &lc), Some(0));
        let id = web.id.to_string();
        assert_eq!(q(&format!("id:{}", &id[..8])).score(&web, &lc), Some(0));
        assert_eq!(q("id:ffffffff-").score(&web, &lc), None);
        // AND: 하나라도 틀리면 빠짐
        assert_eq!(q("web ip:192.").score(&web, &lc), None);
        let mut kinded = q("web");
        kinded.kind = Some(InventoryKind::Node);
        assert_eq!(kinded.score(&web, &lc), None);
        let mut stated = q("web");
        stated.state = Some("stopped".into());
        assert_eq!(stated.score(&web, &lc), None);
        stated.state = Some("running".into());
        assert_eq!(stated.score(&web, &lc), Some(1));
    }

    /// 같은 VM이 두 클러스터에 보이면 나가는 쪽 줄 하나에 "A → B"로 합치고, 순서는 (정도, 클러스터, 이름)이다.
    #[test]
    fn moving_vms_merge_into_one_line_and_rank() {
        let mut out = row(InventoryKind::Vm, "web");
        out.moving = Some(FleetMoving {
            dir: MoveDir::Out,
            peer_cluster: "b".into(),
        });
        let mut incoming = out.clone();
        incoming.state = "incoming".into();
        incoming.moving = Some(FleetMoving {
            dir: MoveDir::In,
            peer_cluster: "a".into(),
        });
        let other = row(InventoryKind::Vm, "web-2");
        let node = row(InventoryKind::Node, "webnode");
        let hit = |c: &str, r: &InventoryRow| FleetSearchHit {
            cluster: cluster(c),
            row: r.clone(),
            moving_between: None,
        };
        // 받는 쪽 줄이 먼저 와도 나가는 쪽 줄이 남는다.
        let hits = vec![
            hit("b", &incoming),
            hit("c", &node),
            hit("a", &other),
            hit("a", &out),
        ];
        let (items, truncated) = finish(&q("web"), hits.clone());
        assert!(!truncated);
        let got: Vec<(&str, &str)> = items
            .iter()
            .map(|h| (h.cluster.name.as_str(), h.row.name.as_str()))
            .collect();
        assert_eq!(got, [("a", "web"), ("a", "web-2"), ("c", "webnode")]);
        assert_eq!(
            items[0].moving_between,
            Some(FleetMoveBetween {
                from: "a".into(),
                to: "b".into()
            })
        );
        let mut limited = q("web");
        limited.limit = 2;
        let (items, truncated) = finish(&limited, hits);
        assert_eq!(items.len(), 2);
        assert!(truncated);
    }

    #[test]
    fn indexes_match_and_count_bytes() {
        let inv = Indexed::new(vec![
            row(InventoryKind::Vm, "Alpha"),
            row(InventoryKind::Vm, "beta"),
        ]);
        let query = q("alp");
        let names: Vec<&str> = inv.matches(&query).map(|(_, r)| r.name.as_str()).collect();
        assert_eq!(names, ["Alpha"]);
        assert!(inv.bytes > 400);
        let mut hits = Vec::new();
        collect(&q(""), &cluster("x"), &inv, &mut hits);
        assert_eq!(hits.len(), 2);
        assert!(q("").wants_cluster("x"));
        let mut only = q("");
        only.cluster = Some("y".into());
        assert!(!only.wants_cluster("x"));
    }
}
