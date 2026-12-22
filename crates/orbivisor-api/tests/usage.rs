//! 사용량 질의·내보내기(계획 87-4 — 설계 §7): 곁 장부에 사건·시간 칸을 넣고(`metering_import` — 이웃에서 받은 것처럼)
//! `/usage/*`가 구간·합·권한·내보내기를 그대로 내는지 본다. 저장소는 FakeStorage(볼륨 파일을 만들지 않는다).

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Client, Env, FakeStorage};
use orbivisor_cluster::metering::{ActiveRange, MeteringPage, StoredSlot};
use orbivisor_types::history::ChangeSource;
use orbivisor_types::metering::{
    BillingShape, ChangedBy, EventKind, MS_PER_DAY, MS_PER_HOUR, MeterEvent, PoolRef, Power,
    Quality, Shape, UsageSlot, VolumeShape, add_gpu,
};
use orbivisor_types::node::{NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 2026-11-01 00:00 UTC
const T0: u64 = 1_793_491_200_000;
const H: u64 = MS_PER_HOUR;
const D: u64 = MS_PER_DAY;
const GIB: u64 = 1 << 30;

async fn env() -> Env {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    env
}

/// 장부: 계량이 T0 하루 전부터 켜져 있다.
fn page() -> MeteringPage {
    MeteringPage {
        active: vec![ActiveRange {
            from_index: 1,
            from_ms: T0 - D,
            until_index: None,
            until_ms: None,
        }],
        ..MeteringPage::default()
    }
}

#[derive(Clone)]
struct Vm {
    id: Uuid,
    shape: BillingShape,
    path: Option<String>,
}

fn vm(n: u128, name: &str) -> Vm {
    Vm {
        id: Uuid::from_u128(n),
        shape: BillingShape {
            power: Power::Running,
            vcpus: 1,
            memory_mib: 1024,
            configured_vcpus: None,
            configured_memory_mib: None,
            cpu_policy: Default::default(),
            hugepages: None,
            disks: vec![],
            nics: 1,
            nics_tap: 1,
            folder: None,
            name: name.into(),
            template: false,
            node: None,
        },
        path: None,
    }
}

fn ev(v: &Vm, index: u64, at: u64, kind: EventKind) -> MeterEvent {
    MeterEvent {
        subject: v.id,
        at_ms: at,
        raft_index: index,
        kind,
        shape: Shape::Vm(v.shape.clone()),
        folder_path: v.path.clone(),
        changed_by: Some(ChangedBy {
            actor: Some("admin".into()),
            user_id: None,
            source: ChangeSource::Web,
            task: None,
            request: None,
        }),
        approx_time: false,
    }
}

fn vol(n: u128, name: &str, size: u64, index: u64, at: u64, kind: EventKind) -> MeterEvent {
    MeterEvent {
        subject: Uuid::from_u128(n),
        at_ms: at,
        raft_index: index,
        kind,
        shape: Shape::Volume(VolumeShape {
            size_bytes: size,
            pool: PoolRef {
                id: Some(Uuid::from_u128(900)),
                name: "local".into(),
                backend: Some("dir".into()),
            },
            format: ImageFormat::Qcow2,
            linked: false,
            content: Default::default(),
            folder: None,
            name: name.into(),
        }),
        folder_path: None,
        changed_by: None,
        approx_time: false,
    }
}

/// 한 시간 동안 고르게 쓴 칸
fn slot(vm: Uuid, hour_ms: u64, packets: u64) -> UsageSlot {
    UsageSlot {
        vm,
        hour: hour_ms / H,
        node: Uuid::from_u128(77),
        instance: 1,
        rev: 0,
        cpu_ns: 1_800_000_000_000,
        disk_read_bytes: 1000,
        disk_write_bytes: 2000,
        disk_read_ops: 10,
        disk_write_ops: 20,
        net_rx_bytes: packets * 1000,
        net_tx_bytes: packets * 500,
        net_rx_packets: packets,
        net_tx_packets: packets / 2,
        measured_ms: H,
        quality: Quality::default(),
        ..UsageSlot::default()
    }
}

/// 칸들을 (VM, 날)로 묶어 장부 쪽에
fn with_slots(mut p: MeteringPage, slots: Vec<UsageSlot>) -> MeteringPage {
    let mut days: std::collections::BTreeMap<(Uuid, u32), Vec<StoredSlot>> = Default::default();
    for s in slots {
        days.entry((s.vm, (s.hour / 24) as u32))
            .or_default()
            .push(StoredSlot {
                slot: s,
                raft_index: 2,
            });
    }
    p.usage
        .extend(days.into_iter().map(|((vm, day), s)| (vm, day, s)));
    p
}

fn range(from: u64, until: u64) -> String {
    format!("from={from}&until={until}")
}

async fn get_ok(c: &Client, path: &str) -> Value {
    let (status, body) = c.get(path).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

fn row(list: &Value, vm: Uuid) -> &Value {
    list["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["vm"] == vm.to_string())
        .unwrap_or_else(|| panic!("no row for {vm} in {list}"))
}

async fn raw(c: &Client, path: &str) -> (StatusCode, reqwest::header::HeaderMap, String) {
    let resp = c
        .http
        .get(format!("{}/api/v1{path}", c.base))
        .bearer_auth(c.token.as_deref().unwrap())
        .send()
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    (status, headers, resp.text().await.unwrap())
}

/// 1 vCPU로 켜고 이틀 뒤 2 vCPU(핫플러그): 구간 둘, vCPU·시간 = 1×48 + 2×72. 메모리 늘림·줄임도 구간마다. 시간 칸의 패킷·
/// CPU 초·덮음과 단계 막대(날)도.
#[tokio::test]
async fn vcpu_and_memory_changes_split_segments_and_sum() {
    let env = env().await;
    let admin = env.admin().await;
    let mut a = vm(1, "web");
    let mut events = vec![ev(&a, 10, T0, EventKind::Created)];
    a.shape.vcpus = 2;
    events.push(ev(&a, 11, T0 + 2 * D, EventKind::Changed));
    a.shape.memory_mib = 4096;
    events.push(ev(&a, 12, T0 + 3 * D, EventKind::Changed));
    a.shape.memory_mib = 512;
    events.push(ev(&a, 13, T0 + 4 * D, EventKind::Changed));
    let slots = (0..5 * 24).map(|h| slot(a.id, T0 + h * H, 10)).collect();
    let mut p = with_slots(page(), slots);
    p.events = events;
    env.cluster.metering_import(p).await.unwrap();

    let list = get_ok(&admin, &format!("/usage/vms?{}", range(T0, T0 + 5 * D))).await;
    let r = row(&list, a.id);
    assert_eq!(r["name"], "web");
    assert_eq!(r["vcpu_hours_allocated"], json!((48 + 2 * 72) as f64));
    assert_eq!(r["vcpu_hours_running"], json!(192.0));
    // 메모리: 1 GiB × 72 h + 4 GiB × 24 h + 0.5 GiB × 24 h
    assert_eq!(
        r["memory_gib_hours_allocated"],
        json!((72 + 96 + 12) as f64)
    );
    assert_eq!(r["running_hours"], json!(120.0));
    assert_eq!(r["net_rx_packets"], json!(1200));
    assert_eq!(r["cpu_seconds"], json!((120 * 1800) as f64));
    assert_eq!(r["coverage"], json!(1.0));
    assert_eq!(r["quality"], json!([]));
    assert_eq!(r["vcpu_ms_allocated"], json!((192 * H).to_string()));
    assert_eq!(list["final"], json!(true));
    assert_eq!(list["open"], json!(false));
    assert_eq!(list["hour_aligned"], json!(true));
    assert_eq!(list["total_rows"], json!(1));
    assert_eq!(list["totals"]["vcpu_hours_allocated"], json!(192.0));

    let one = get_ok(
        &admin,
        &format!("/usage/vms/{}?{}&step=day", a.id, range(T0, T0 + 5 * D)),
    )
    .await;
    let segs = one["segments"].as_array().unwrap();
    assert_eq!(segs.len(), 4, "{one}");
    assert_eq!(segs[0]["vcpus"], 1);
    assert_eq!(segs[1]["vcpus"], 2);
    assert_eq!(segs[1]["from_ms"], json!(T0 + 2 * D));
    assert_eq!(segs[1]["changed_by"]["source"], "web");
    assert_eq!(segs[1]["changed_by"]["actor"], "admin");
    let bars = one["bars"].as_array().unwrap();
    assert_eq!(bars.len(), 5);
    assert_eq!(bars[0]["label"], "2026-11-01");
    assert_eq!(bars[2]["vcpu_hours_allocated"], json!(48.0));
    assert_eq!(bars[4]["net_rx_packets"], json!(240));
    assert_eq!(one["totals"]["vcpu_hours_allocated"], json!(192.0));
    // 이름으로도
    let by_name = get_ok(&admin, &format!("/usage/vms/web?{}", range(T0, T0 + D))).await;
    assert_eq!(by_name["vm"], json!(a.id));
    assert_eq!(by_name["step"], "hour");
}

/// 볼륨 늘림·바꿈·뗌의 디스크 GiB·시간: 10 GiB 하루 → 늘려 20 GiB 하루 → 새 5 GiB 볼륨으로 바꿔 하루 → 뗌. 뗀 옛 볼륨은 붙지
/// 않은 볼륨으로 따로.
#[tokio::test]
async fn volume_grow_replace_and_detach_count_disk_hours() {
    let env = env().await;
    let admin = env.admin().await;
    let (v1, v2) = (Uuid::from_u128(101), Uuid::from_u128(102));
    let mut a = vm(1, "db");
    a.shape.disks = vec![v1];
    let mut events = vec![
        vol(101, "db-disk", 10 * GIB, 5, T0, EventKind::Created),
        vol(101, "db-disk", 20 * GIB, 7, T0 + D, EventKind::Changed),
        vol(
            102,
            "db-new",
            5 * GIB,
            8,
            T0 + 2 * D - H,
            EventKind::Created,
        ),
        ev(&a, 6, T0, EventKind::Created),
    ];
    a.shape.disks = vec![v2];
    events.push(ev(&a, 9, T0 + 2 * D, EventKind::Changed));
    a.shape.disks = vec![];
    events.push(ev(&a, 10, T0 + 3 * D, EventKind::Changed));
    let mut p = page();
    p.events = events;
    env.cluster.metering_import(p).await.unwrap();
    let w = range(T0, T0 + 4 * D);
    let list = get_ok(&admin, &format!("/usage/vms?{w}")).await;
    assert_eq!(
        row(&list, a.id)["disk_gib_hours"],
        json!((10 * 24 + 20 * 24 + 5 * 24) as f64)
    );
    let vols = get_ok(&admin, &format!("/usage/volumes?{w}&attached=false")).await;
    let rows = vols["rows"].as_array().unwrap();
    // db-disk: 2일째 끝부터 4일 끝까지 2일 × 20 GiB, db-new: 만든 1시간 + 뗀 뒤 하루 × 5 GiB
    let disk = rows.iter().find(|r| r["volume"] == v1.to_string()).unwrap();
    assert_eq!(disk["gib_hours"], json!((20 * 48) as f64));
    assert_eq!(disk["ms"], json!(2 * D));
    let new = rows.iter().find(|r| r["volume"] == v2.to_string()).unwrap();
    assert_eq!(new["gib_hours"], json!((5 * 25) as f64));
    assert_eq!(new["pool"]["name"], "local");
    let all = get_ok(&admin, &format!("/usage/volumes?{w}")).await;
    let disk = all["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["volume"] == v1.to_string())
        .unwrap();
    assert_eq!(disk["gib_hours"], json!((10 * 24 + 20 * 72) as f64));
    // VM 하나의 디스크 구간
    let one = get_ok(&admin, &format!("/usage/vms/{}?{w}", a.id)).await;
    let disks = one["disks"].as_array().unwrap();
    assert_eq!(disks.len(), 3, "{one}");
    assert_eq!(disks[1]["size_bytes"], json!(20 * GIB));
    assert_eq!(disks[2]["name"], "db-new");
}

/// 지운 VM: 기본 목록에서는 빠지고(`include=deleted`면 나옴) id로 VM 하나를 본다. 지우기가 구간을 닫는다.
#[tokio::test]
async fn deleted_vms_stay_in_the_ledger() {
    let env = env().await;
    let admin = env.admin().await;
    let a = vm(1, "gone");
    let mut p = page();
    p.events = vec![
        ev(&a, 3, T0, EventKind::Created),
        ev(&a, 4, T0 + D, EventKind::Deleted),
    ];
    env.cluster.metering_import(p).await.unwrap();
    let w = range(T0, T0 + 3 * D);
    let list = get_ok(&admin, &format!("/usage/vms?{w}")).await;
    assert_eq!(list["rows"], json!([]));
    let list = get_ok(&admin, &format!("/usage/vms?{w}&include=deleted")).await;
    let r = row(&list, a.id);
    assert_eq!(r["deleted"], json!(true));
    assert_eq!(r["running_hours"], json!(24.0));
    let one = get_ok(&admin, &format!("/usage/vms/{}?{w}", a.id)).await;
    assert_eq!(one["deleted"], json!(true));
    assert_eq!(one["segments"].as_array().unwrap().len(), 1);
    let (status, _) = admin
        .get(&format!("/usage/vms/{}?{w}", Uuid::from_u128(999)))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// 장부 요약(계획 87 발견 2): 구성원마다 적용 위치·요약을 내고, 장부가 바뀌면 요약도 바뀐다. 클러스터 읽기 권한이 없으면 403.
#[tokio::test]
async fn the_ledger_digest_shows_each_member() {
    let env = env().await;
    let admin = env.admin().await;
    let before = get_ok(&admin, "/usage/ledger").await;
    assert_eq!(before["agree"], json!(true), "{before}");
    let members = before["members"].as_array().unwrap();
    assert_eq!(members.len(), 1, "{before}");
    let digest = members[0]["digest"].as_str().unwrap().to_string();
    assert_eq!(digest.len(), 16);
    assert!(members[0]["index"].as_u64().unwrap() > 0);
    assert!(members[0]["name"].is_string());
    let mut p = page();
    p.events = vec![ev(&vm(1, "a"), 3, T0, EventKind::Created)];
    env.cluster.metering_import(p).await.unwrap();
    let after = get_ok(&admin, "/usage/ledger").await;
    assert_ne!(after["members"][0]["digest"].as_str().unwrap(), digest);
    assert_eq!(
        after["members"][0]["digest"].as_str().unwrap(),
        format!("{:016x}", env.cluster.metering_digest().unwrap())
    );
    let f = folder(&admin, "a").await;
    let alice = alice_on(&env, &admin, f).await;
    let (status, _) = alice.get("/usage/ledger").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

async fn folder(admin: &Client, name: &str) -> Uuid {
    let (status, body) = admin
        .post("/folders", json!({ "name": name, "kind": "vm" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().parse().unwrap()
}

/// 폴더 사용자 `alice`(폴더 `a`에만 viewer)
async fn alice_on(env: &Env, admin: &Client, folder: Uuid) -> Client {
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["id"].as_str().unwrap().to_string();
    let (status, body) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": id },
                "role": { "type": "builtin", "role": "viewer" },
                "target": { "type": "folder", "id": folder },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    env.login("alice", "password-1").await
}

/// 달 중간에 옮긴 VM은 폴더별로 나뉘고(그때 폴더), 폴더 사용자는 자기 폴더에 있던 구간만 보며 가려진 수를 안다. 지운 폴더에
/// 있던 구간은 루트 권한만.
#[tokio::test]
async fn folders_split_by_the_folder_at_the_time_and_users_see_their_part() {
    let env = env().await;
    let admin = env.admin().await;
    let fa = folder(&admin, "a").await;
    let fb = folder(&admin, "b").await;
    let gone = Uuid::from_u128(4242);
    let mut m = vm(1, "mover");
    m.shape.folder = Some(fa);
    m.path = Some("/a".into());
    let mut events = vec![ev(&m, 3, T0, EventKind::Created)];
    m.shape.folder = Some(fb);
    m.path = Some("/b".into());
    events.push(ev(&m, 4, T0 + D, EventKind::Changed));
    m.shape.folder = Some(gone);
    m.path = Some("/old".into());
    events.push(ev(&m, 5, T0 + 2 * D, EventKind::Changed));
    let mut p = page();
    p.events = events;
    env.cluster.metering_import(p).await.unwrap();
    let w = range(T0, T0 + 3 * D);

    let folders = get_ok(&admin, &format!("/usage/folders?{w}")).await;
    let rows = folders["rows"].as_array().unwrap();
    let by_path = |p: &str| {
        rows.iter()
            .find(|r| r["path"] == p)
            .unwrap_or_else(|| panic!("{p}: {folders}"))
    };
    assert_eq!(by_path("/")["running_hours"], json!(72.0));
    assert_eq!(by_path("/a")["running_hours"], json!(24.0));
    assert_eq!(by_path("/b")["running_hours"], json!(24.0));
    assert_eq!(by_path("/old")["deleted"], json!(true));
    assert_eq!(by_path("/a")["vms"], json!(1));
    let only_a = get_ok(&admin, &format!("/usage/folders?{w}&folder={fa}")).await;
    assert_eq!(only_a["rows"].as_array().unwrap().len(), 1);
    let list = get_ok(&admin, &format!("/usage/vms?{w}&folder={fb}")).await;
    assert_eq!(row(&list, m.id)["running_hours"], json!(24.0));
    assert_eq!(row(&list, m.id)["folder_path"], "/b");

    let alice = alice_on(&env, &admin, fa).await;
    let list = get_ok(&alice, &format!("/usage/vms?{w}")).await;
    let r = row(&list, m.id);
    assert_eq!(r["running_hours"], json!(24.0));
    assert_eq!(r["folder_path"], "/a");
    assert_eq!(list["hidden_segments"], json!(2));
    let one = get_ok(&alice, &format!("/usage/vms/{}?{w}", m.id)).await;
    assert_eq!(one["segments"].as_array().unwrap().len(), 1);
    assert_eq!(one["hidden_segments"], json!(2));
    let folders = get_ok(&alice, &format!("/usage/folders?{w}")).await;
    let paths: Vec<&str> = folders["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["/", "/a"]);
    // 폴더 b에만 있던 VM은 alice에게 없는 것과 같다.
    let mut other = vm(2, "other");
    other.shape.folder = Some(fb);
    let mut p = page();
    p.events = vec![ev(&other, 20, T0, EventKind::Created)];
    env.cluster.metering_import(p).await.unwrap();
    let (status, _) = alice.get(&format!("/usage/vms/{}?{w}", other.id)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// 지금 시간: 창이 아직 닫지 않은 시간에 닿으면 이 노드 계량기의 열린 칸을 더하고 `open`, 확정 아님. 끝 + 7일이 지난 기간만
/// `final`.
#[tokio::test]
async fn the_open_hour_comes_from_the_node_meters() {
    struct Fake(Vec<UsageSlot>);
    impl orbivisor_peer::OpenUsageSource for Fake {
        fn open_usage(&self, vms: &[Uuid]) -> Vec<UsageSlot> {
            self.0
                .iter()
                .filter(|s| vms.is_empty() || vms.contains(&s.vm))
                .cloned()
                .collect()
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let a = vm(1, "live");
    let this_hour = now / H * H;
    let open = Fake(vec![slot(a.id, this_hour, 7)]);
    let mut env = Env::start_with_state(move |s| s.open_usage = Some(Arc::new(open))).await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    let admin = env.admin().await;
    let mut p = with_slots(page(), vec![slot(a.id, this_hour - 2 * H, 100)]);
    p.events = vec![ev(&a, 3, this_hour - 3 * H, EventKind::Created)];
    env.cluster.metering_import(p).await.unwrap();
    let list = get_ok(&admin, "/usage/vms?period=1d").await;
    let r = row(&list, a.id);
    assert_eq!(r["net_rx_packets"], json!(107));
    assert_eq!(list["open"], json!(true));
    assert_eq!(list["final"], json!(false));
    assert_eq!(list["window"]["until_ms"], list["until_ms"]);
    // 지난주(닫힘, 7일 안 지남)
    let past = get_ok(
        &admin,
        &format!("/usage/vms?{}", range(this_hour - 3 * D, this_hour - 2 * D)),
    )
    .await;
    assert_eq!(past["open"], json!(false));
    assert_eq!(past["final"], json!(false));
    let old = get_ok(&admin, &format!("/usage/vms?{}", range(T0, T0 + D))).await;
    assert_eq!(old["final"], json!(true));
}

/// 내보내기: 같은 질의 두 번 → 바이트 같음, CSV 열 차례·고정 소수·시간대 열, 머리(만든 시각·장부 위치), JSON, 감사 줄.
#[tokio::test]
async fn export_is_deterministic_and_audited() {
    let env = env().await;
    let admin = env.admin().await;
    let mut a = vm(1, "alpha");
    a.shape.memory_mib = 1000;
    let b = vm(2, "beta, \"quoted\"");
    let mut p = with_slots(page(), vec![slot(a.id, T0, 3)]);
    p.events = vec![
        ev(&a, 3, T0, EventKind::Created),
        ev(&b, 4, T0 + 20 * 60_000, EventKind::Created),
    ];
    env.cluster.metering_import(p).await.unwrap();
    let q = format!(
        "/usage/export?kind=vms&format=csv&{}&tz=Asia/Seoul",
        range(T0, T0 + D)
    );
    let (status, h1, csv1) = raw(&admin, &q).await;
    assert_eq!(status, StatusCode::OK, "{csv1}");
    let (_, h2, csv2) = raw(&admin, &q).await;
    assert_eq!(csv1, csv2);
    assert!(h1.get("orbivisor-generated-at").is_some());
    assert!(
        h2["orbivisor-metering-index"]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .is_ok()
    );
    assert_eq!(h1["content-type"], "text/csv; charset=utf-8");
    let mut lines = csv1.lines();
    assert_eq!(
        lines.next().unwrap(),
        "period_from,period_until,tz,vm,name,folder,folder_path,deleted,template,running_hours,vcpu_hours_allocated,\
         vcpu_hours_running,memory_gib_hours_allocated,memory_gib_hours_running,disk_gib_hours,cpu_seconds,disk_read_bytes,\
         disk_write_bytes,disk_read_ops,disk_write_ops,net_rx_bytes,net_tx_bytes,net_rx_packets,net_tx_packets,coverage,\
         quality,present_ms,running_ms,vcpu_ms_allocated,vcpu_ms_running,memory_mib_ms_allocated,memory_mib_ms_running,\
         disk_byte_ms,cpu_ns,measured_ms"
    );
    let first = lines.next().unwrap();
    // 1000 MiB × 24 h = 23.4375 GiB·h → 23.438(반 올림), 덮음 1/24 = 0.042
    assert!(
        first.starts_with(&format!(
            "2026-11-01T00:00:00Z,2026-11-02T00:00:00Z,Asia/Seoul,{},alpha,,/,false,false,24.000,24.000,24.000,23.438,23.438,0.000,1800.000,",
            a.id
        )),
        "{first}"
    );
    assert!(first.contains(",0.042,partial,"), "{first}");
    let second = lines.next().unwrap();
    assert!(second.contains(",\"beta, \"\"quoted\"\"\",,/,"), "{second}");
    assert!(second.contains(",23.667,"), "{second}");
    assert_eq!(lines.next(), None);
    assert!(csv1.ends_with('\n') && !csv1.contains('\r'));

    let (status, h, json1) = raw(&admin, &q.replace("format=csv", "format=json")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["content-type"], "application/json");
    let (_, _, json2) = raw(&admin, &q.replace("format=csv", "format=json")).await;
    assert_eq!(json1, json2);
    let v: Value = serde_json::from_str(&json1).unwrap();
    assert_eq!(v["kind"], "vms");
    assert_eq!(v["rows"][0]["name"], "alpha");
    assert_eq!(v["rows"][0]["memory_gib_hours_allocated"], json!(23.438));
    assert_eq!(
        v["rows"][1]["vcpu_ms_allocated"],
        json!((23 * H + 40 * 60_000).to_string())
    );

    for kind in ["folders", "volumes"] {
        let (status, _, body) = raw(
            &admin,
            &format!("/usage/export?kind={kind}&{}", range(T0, T0 + D)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{kind}: {body}");
    }
    let (status, _, bars) = raw(
        &admin,
        &format!(
            "/usage/export?kind=vm&vm=alpha&step=hour&{}",
            range(T0, T0 + D)
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{bars}");
    assert_eq!(bars.lines().count(), 25);
    assert!(bars.lines().nth(1).unwrap().contains(",2026-11-01 00:00,"));
    let (status, _) = admin.get("/usage/export?kind=nope").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (_, audit) = admin.get("/audit").await;
        let found = audit["entries"].as_array().into_iter().flatten().any(|e| {
            e["action"] == "GET /usage/export"
                && e["detail"]
                    .as_str()
                    .is_some_and(|d| d.starts_with("usage.export kind=vms format=csv"))
        });
        if found {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no usage.export audit entry: {audit}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// 계획 93-3: 장부 칸의 전력은 합에 `energy_kwh`·`co2_kg`(셋째 자리)로 실리고, 내보내기는 `include=energy`일 때만 끝에 두 열 —
/// 없으면 같은 장부의 전력 없는 칸과 바이트까지 같다(계획 87 고정 열·품질). 전력이 없는 VM의 합에는 칸이 빠진다.
#[tokio::test]
async fn energy_totals_and_export_columns_only_with_include() {
    let env = env().await;
    let admin = env.admin().await;
    let a = vm(1, "alpha");
    let b = vm(2, "beta");
    let plain: Vec<UsageSlot> = (0..24).map(|h| slot(a.id, T0 + h * H, 3)).collect();
    let mut p = with_slots(page(), plain.clone());
    p.events = vec![
        ev(&a, 3, T0, EventKind::Created),
        ev(&b, 4, T0, EventKind::Created),
    ];
    env.cluster.metering_import(p).await.unwrap();
    let w = range(T0, T0 + D);
    let exports = || async {
        let mut out = Vec::new();
        for q in [
            format!("kind=vms&format=csv&{w}"),
            format!("kind=vms&format=json&{w}"),
            format!("kind=folders&{w}"),
            format!("kind=vm&vm=alpha&step=hour&{w}"),
        ] {
            let (status, _, body) = raw(&admin, &format!("/usage/export?{q}")).await;
            assert_eq!(status, StatusCode::OK, "{q}: {body}");
            out.push(body);
        }
        out
    };
    let before = exports().await;
    let list = get_ok(&admin, &format!("/usage/vms?{w}")).await;
    assert!(row(&list, a.id).get("energy_kwh").is_none(), "{list}");

    // 같은 칸을 rev 1로 — 시간마다 50 Wh·21.2 g, 추정 원천
    let energy: Vec<UsageSlot> = plain
        .into_iter()
        .map(|s| UsageSlot {
            rev: 1,
            energy_mwh: 50_000,
            co2_mg: 21_200,
            quality: Quality(Quality::POWER_ESTIMATED),
            ..s
        })
        .collect();
    env.cluster
        .metering_import(with_slots(page(), energy))
        .await
        .unwrap();
    assert_eq!(
        exports().await,
        before,
        "export without include=energy changed"
    );

    let list = get_ok(&admin, &format!("/usage/vms?{w}&sort=energy_kwh")).await;
    let r = row(&list, a.id);
    // 24 × 50 Wh = 1.2 kWh, 24 × 21.2 g = 508.8 g → 0.509 kg
    assert_eq!(
        (r["energy_kwh"].clone(), r["co2_kg"].clone()),
        (json!(1.2), json!(0.509))
    );
    assert!(
        r["quality"]
            .as_array()
            .unwrap()
            .contains(&json!("power_estimated"))
    );
    assert!(row(&list, b.id).get("energy_kwh").is_none());
    assert_eq!(list["rows"][0]["vm"], json!(a.id));
    assert_eq!(list["totals"]["energy_kwh"], json!(1.2));
    let one = get_ok(&admin, &format!("/usage/vms/alpha?{w}&step=hour")).await;
    assert_eq!(one["totals"]["co2_kg"], json!(0.509));
    assert_eq!(one["bars"][0]["energy_kwh"], json!(0.05));
    let folders = get_ok(&admin, &format!("/usage/folders?{w}")).await;
    assert_eq!(folders["rows"][0]["energy_kwh"], json!(1.2));

    // include=energy: 합 열 끝에 둘(차례 고정), 품질에 power_estimated
    let (status, _, csv) = raw(
        &admin,
        &format!("/usage/export?kind=vms&format=csv&include=energy&{w}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{csv}");
    let mut lines = csv.lines();
    assert!(
        lines
            .next()
            .unwrap()
            .ends_with(",cpu_ns,measured_ms,energy_kwh,co2_kg"),
        "{csv}"
    );
    let first = lines.next().unwrap();
    assert!(first.ends_with(",1.200,0.509"), "{first}");
    assert!(first.contains(",power_estimated,"), "{first}");
    assert!(lines.next().unwrap().ends_with(",0.000,0.000"));
    let (_, _, json_body) = raw(
        &admin,
        &format!("/usage/export?kind=vms&format=json&include=energy,deleted&{w}"),
    )
    .await;
    let v: Value = serde_json::from_str(&json_body).unwrap();
    assert_eq!(v["rows"][0]["energy_kwh"], json!(1.2));
    let first = json_body.lines().nth(1).unwrap();
    assert!(
        first.ends_with(",\"measured_ms\":86400000,\"energy_kwh\":1.200,\"co2_kg\":0.509},"),
        "{first}"
    );
    for q in [
        format!("kind=folders&include=energy&{w}"),
        format!("kind=vm&vm=alpha&step=hour&include=energy&{w}"),
    ] {
        let (_, _, body) = raw(&admin, &format!("/usage/export?{q}")).await;
        assert!(
            body.lines().next().unwrap().ends_with(",energy_kwh,co2_kg"),
            "{q}: {body}"
        );
    }
    let (_, _, vols) = raw(
        &admin,
        &format!("/usage/export?kind=volumes&include=energy&{w}"),
    )
    .await;
    assert!(!vols.contains("energy"), "{vols}");
    let (status, _) = admin.get(&format!("/usage/export?include=power&{w}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// 시간대: Asia/Seoul의 이번 달은 UTC 전날 15:00에 시작한다(정시 — 칸 단위로 맞음). 정시가 아닌 오프셋(+05:30)의 날 막대는
/// `hour_aligned: false`.
#[tokio::test]
async fn calendar_periods_follow_the_time_zone() {
    let env = env().await;
    let admin = env.admin().await;
    let list = get_ok(&admin, "/usage/vms?period=this_month&tz=Asia/Seoul").await;
    let from = list["from_ms"].as_u64().unwrap();
    assert_eq!(from % D, 15 * H, "{list}");
    assert_eq!(list["tz"], "Asia/Seoul");
    let a = vm(1, "k");
    let mut p = page();
    p.events = vec![ev(&a, 3, T0, EventKind::Created)];
    env.cluster.metering_import(p).await.unwrap();
    let one = get_ok(
        &admin,
        &format!(
            "/usage/vms/{}?{}&tz=Asia/Kolkata&step=day",
            a.id,
            range(T0, T0 + 2 * D)
        ),
    )
    .await;
    assert_eq!(one["hour_aligned"], json!(false));
    assert_eq!(one["bars"][1]["from_ms"], json!(T0 + 18 * H + 30 * 60_000));
    let (status, body) = admin.get("/usage/vms?period=today&tz=Nowhere/City").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .get(&format!(
            "/usage/vms/{}?{}&step=hour",
            a.id,
            range(T0 - 60 * D, T0)
        ))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// 기능을 모르는 노드가 있으면(섞인 판) 404 `metering_unavailable`.
#[tokio::test]
async fn usage_needs_every_node_to_meter() {
    let env = env().await;
    let admin = env.admin().await;
    get_ok(&admin, "/usage/vms").await;
    let mut old: Resource<NodeSpec, NodeStatus> = Resource::new(
        "old",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    old.status.online = true;
    env.cluster.create(&old).await.unwrap();
    for path in [
        "/usage/vms",
        "/usage/folders",
        "/usage/volumes",
        "/usage/export",
    ] {
        let (status, body) = admin.get(path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(body["code"], "metering_unavailable");
    }
}

/// 설계 §8.4 질의 예산: VM 1,000개 한 달 표 ≤ 1 s, VM 하나 1년(날 단계) ≤ 200 ms. 디버그 빌드는 5배까지 본다 — 릴리스로 잴 때:
/// `cargo test --release -p orbivisor-api --test usage query_budget -- --nocapture`
#[tokio::test]
async fn query_budget() {
    let env = env().await;
    let admin = env.admin().await;
    let slack = if cfg!(debug_assertions) { 5 } else { 1 };
    // 1,000 VM × 30일 × 24칸, VM마다 사건 셋
    let start = T0;
    let mut index = 10u64;
    for chunk in 0..10u128 {
        let mut p = page();
        let mut slots = Vec::new();
        for n in chunk * 100..(chunk + 1) * 100 {
            let mut v = vm(n + 1, &format!("vm-{n:04}"));
            p.events.push(ev(&v, index, start, EventKind::Created));
            v.shape.vcpus = 2;
            p.events
                .push(ev(&v, index + 1, start + 10 * D, EventKind::Changed));
            v.shape.memory_mib = 2048;
            p.events
                .push(ev(&v, index + 2, start + 20 * D, EventKind::Changed));
            index += 3;
            for h in 0..30 * 24 {
                slots.push(slot(v.id, start + h * H, 5));
            }
        }
        env.cluster
            .metering_import(with_slots(p, slots))
            .await
            .unwrap();
    }
    let w = range(start, start + 30 * D);
    let took = Instant::now();
    let list = get_ok(&admin, &format!("/usage/vms?{w}&per_page=1000")).await;
    let table = took.elapsed();
    assert_eq!(list["total_rows"], json!(1000));
    assert_eq!(list["rows"][0]["net_rx_packets"], json!(5 * 720));
    println!("1,000 VMs × 30 days: {table:?}");
    assert!(
        table < Duration::from_secs(slack),
        "the month table took {table:?}"
    );
    // VM 하나 1년(날 단계): VM 1에는 앞 335일의 칸도 넣어 1년 내내 칸이 있다(사건은 그 앞에 만듦 하나 더).
    let year_from = start + 30 * D - 365 * D;
    let mut p = page();
    p.active[0].from_ms = year_from;
    p.events
        .push(ev(&vm(1, "vm-0000"), 1, year_from, EventKind::Created));
    let slots = (0..335 * 24)
        .map(|h| slot(Uuid::from_u128(1), year_from + h * H, 5))
        .collect();
    env.cluster
        .metering_import(with_slots(p, slots))
        .await
        .unwrap();
    let one_year = range(year_from, start + 30 * D);
    let took = Instant::now();
    let one = get_ok(
        &admin,
        &format!("/usage/vms/{}?{one_year}&step=day", Uuid::from_u128(1)),
    )
    .await;
    let year = took.elapsed();
    assert_eq!(one["bars"].as_array().unwrap().len(), 365);
    assert_eq!(one["totals"]["net_rx_packets"], json!(5 * 365 * 24));
    assert_eq!(one["totals"]["running_hours"], json!((365 * 24) as f64));
    println!("one VM × 1 year by day: {year:?}");
    assert!(
        year < Duration::from_millis(200 * slack),
        "one VM year took {year:?}"
    );
}

/// 계획 94-7: 장부 칸의 GPU 시간(풀·프로필마다 초)은 내보내기 `include=gpu`일 때만 끝에 `gpu_hours_<풀>[_<프로필>]` 열로
/// (풀·프로필 차례, 셋째 자리) — 없으면 같은 장부의 GPU 없는 칸과 바이트까지 같다. 칸을 다시 읽어도(장부 판 3) 그대로다.
#[tokio::test]
async fn gpu_hours_export_columns_only_with_include() {
    let env = env().await;
    let admin = env.admin().await;
    let a = vm(1, "alpha");
    let b = vm(2, "beta");
    let plain: Vec<UsageSlot> = (0..24).map(|h| slot(a.id, T0 + h * H, 3)).collect();
    let mut p = with_slots(page(), plain.clone());
    p.events = vec![
        ev(&a, 3, T0, EventKind::Created),
        ev(&b, 4, T0, EventKind::Created),
    ];
    env.cluster.metering_import(p).await.unwrap();
    let w = range(T0, T0 + D);
    let exports = || async {
        let mut out = Vec::new();
        for q in [
            format!("kind=vms&format=csv&{w}"),
            format!("kind=vms&format=json&{w}"),
            format!("kind=folders&{w}"),
            format!("kind=vm&vm=alpha&step=hour&{w}"),
        ] {
            let (status, _, body) = raw(&admin, &format!("/usage/export?{q}")).await;
            assert_eq!(status, StatusCode::OK, "{q}: {body}");
            out.push(body);
        }
        out
    };
    let before = exports().await;

    // 같은 칸을 rev 1로 — 시간마다 a100 한 장치 3600초, MIG 1g.10gb 둘 1800초씩
    let gpu: Vec<UsageSlot> = plain
        .into_iter()
        .map(|s| {
            let mut s = UsageSlot { rev: 1, ..s };
            add_gpu(&mut s.gpu, "a100", None, 3600);
            add_gpu(&mut s.gpu, "mig", Some("1g.10gb"), 1800);
            add_gpu(&mut s.gpu, "mig", Some("1g.10gb"), 1800);
            s
        })
        .collect();
    env.cluster
        .metering_import(with_slots(page(), gpu))
        .await
        .unwrap();
    assert_eq!(
        exports().await,
        before,
        "export without include=gpu changed"
    );

    let (status, _, csv) = raw(
        &admin,
        &format!("/usage/export?kind=vms&format=csv&include=gpu&{w}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{csv}");
    let mut lines = csv.lines();
    assert!(
        lines
            .next()
            .unwrap()
            .ends_with(",cpu_ns,measured_ms,gpu_hours_a100,gpu_hours_mig_1g.10gb"),
        "{csv}"
    );
    assert!(lines.next().unwrap().ends_with(",24.000,24.000"), "{csv}");
    assert!(lines.next().unwrap().ends_with(",0.000,0.000"), "{csv}");
    // 전력과 함께면 전력 열 뒤
    let (_, _, csv) = raw(
        &admin,
        &format!("/usage/export?kind=folders&include=gpu,energy&{w}"),
    )
    .await;
    assert!(
        csv.lines()
            .next()
            .unwrap()
            .ends_with(",energy_kwh,co2_kg,gpu_hours_a100,gpu_hours_mig_1g.10gb"),
        "{csv}"
    );
    let (_, _, body) = raw(
        &admin,
        &format!("/usage/export?kind=vm&vm=alpha&step=hour&format=json&include=gpu&{w}"),
    )
    .await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["rows"][0]["gpu_hours_a100"], json!(1.0), "{body}");
    // 질의 답(`/usage/vms`)의 합에도 풀·프로필마다 GPU 시간(쓰지 않은 VM은 칸이 없다)
    let (status, list) = admin.get(&format!("/usage/vms?{w}")).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let gpu = json!([
        { "pool": "a100", "hours": 24.0 },
        { "pool": "mig", "profile": "1g.10gb", "hours": 24.0 },
    ]);
    let row = |name: &str| {
        list["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .cloned()
            .unwrap()
    };
    assert_eq!(row("alpha")["gpu"], gpu, "{list}");
    assert!(row("beta").get("gpu").is_none(), "{list}");
    assert_eq!(list["totals"]["gpu"], gpu, "{list}");
}
