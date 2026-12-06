//! 클러스터 사이 옮기기 통로(계획 90-6): 원본 쪽 `Tunnel`(채널 유닉스 소켓 → HTTPS Upgrade)과 대상 쪽
//! `GET /fleet/incoming/{vm}/tunnel/{channel}`(토큰·표·예약 확인 → 대상 노드의 받는 소켓). 대상 클러스터는 노드 하나짜리
//! `Env`(받는 노드 = 대상 노드 — 바로 잇기), 원본은 그 원격 CA·토큰을 쓰는 `RemoteClient`다. 바이트 메아리·64 MiB 해시,
//! 주소 차례(닿지 않는 대상 노드 주소 → 원격 URL), 표·채널·토큰 거절, Upgrade를 넘기지 않는 앞단, 채널 상한, 끊김 전파,
//! 대역폭. 피어 RPC `FleetTunnel`로 넘기는 길은 `two_nodes.rs`.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::tunnel::{Echo, echo_server, pattern, round_trip, sha256};
use common::{Client, Env, FakeStorage, TlsServer, vm_request};
use orbivisor_api::fleet_tunnel::tunnel_endpoints;
use orbivisor_api::remote_client::{NO_UPGRADE, RemoteClient, RemoteError};
use orbivisor_api::{FleetTunnels, Tunnel, TunnelTarget};
use orbivisor_types::cpu::NodeCpu;
use orbivisor_types::fleet_move::{TICKET_HEADER, TUNNEL_PROTOCOL};
use orbivisor_types::node::NodeSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use uuid::Uuid;

/// 유닉스 소켓 경로 길이 한도(macOS 104바이트) 안의 짧은 디렉터리
fn short_dir() -> TempDir {
    tempfile::Builder::new()
        .prefix("oft")
        .tempdir_in("/tmp")
        .unwrap()
}

struct Target {
    env: Env,
    tls: TlsServer,
    admin: Client,
    /// 대상 노드의 받는 소켓 자리(`fleet-in`)
    _run: TempDir,
}

async fn target() -> Target {
    target_with(|app| app).await
}

/// 대상 클러스터(받는 소켓은 짧은 디렉터리에). `tweak`은 HTTPS 서버 앞에 끼울 것(앞단 프록시 흉내).
async fn target_with(tweak: impl FnOnce(axum::Router) -> axum::Router) -> Target {
    let run = short_dir();
    let dir = run.path().to_path_buf();
    let storage = Arc::new(FakeStorage::default());
    let receiver_storage = storage.clone();
    let mut env = Env::start_with_state(move |s| {
        s.fleet_tunnels = Arc::new(FleetTunnels::new(s.cluster.clone(), s.node, dir.clone()));
        // 라이브 예약은 대상 노드의 받기를 부른다(계획 90-7).
        common::install_fleet_receiver(s, receiver_storage, dir.join("fleet-in"));
    })
    .await;
    env.start_runner_with(storage).await;
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status.cpu = Some(NodeCpu {
        catalog: String::new(),
        qemu: orbivisor_driver::mock::MOCK_QEMU_VERSION.into(),
        accel: "tcg".into(),
        vendor: None,
        model_id: None,
        probed_at: 1,
        error: None,
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &n.status)
        .await
        .unwrap();
    let tls = env.serve_tls_with(tweak).await;
    let admin = env.admin().await;
    Target {
        env,
        tls,
        admin,
        _run: run,
    }
}

/// 라이브 예약 하나(디스크 없음) — (VM, Task, 예약 응답)
async fn reserve(t: &Target, name: &str) -> (Uuid, Uuid, Value) {
    let (vm, task) = (Uuid::now_v7(), Uuid::now_v7());
    let mut spec = vm_request(name)["spec"].clone();
    spec["power"] = json!("running");
    let body = json!({
        "protocol": 1,
        "from": {
            "cluster": "src", "cluster_id": Uuid::now_v7(), "ca_fingerprint": "sha256:00",
            "vm": vm, "task": task, "user": "admin"
        },
        "vm": { "id": vm, "name": name, "spec": spec, "labels": {} },
        "cpu_resolved": { "model": "host" },
        "source_cpu": { "qemu": orbivisor_driver::mock::MOCK_QEMU_VERSION, "accel": "tcg", "catalog": "" },
    });
    let mut body = body;
    common::add_running_hardware(&mut body);
    let (status, reserved) = t.admin.post("/fleet/incoming", body).await;
    assert_eq!(status, StatusCode::CREATED, "{reserved}");
    (vm, task, reserved)
}

fn client(t: &Target, token: &str) -> RemoteClient {
    RemoteClient::new(&t.tls.url, &t.env.ca_pem(), token).unwrap()
}

fn token(c: &Client) -> String {
    c.token.clone().unwrap()
}

/// 원본 쪽 통로(소켓은 짧은 디렉터리에)
fn tunnel(t: &Target, src: &TempDir, vm: Uuid, reserved: &Value, bandwidth: u64) -> Tunnel {
    let endpoints: Vec<String> = serde_json::from_value(reserved["endpoints"].clone()).unwrap();
    Tunnel::open(
        src.path(),
        Uuid::now_v7(),
        TunnelTarget {
            client: client(t, &token(&t.admin)),
            endpoints: tunnel_endpoints(&endpoints, &t.tls.url),
            vm,
            ticket: reserved["ticket"].as_str().unwrap().into(),
            bandwidth,
        },
    )
    .unwrap()
}

fn sock(t: &Target, vm: Uuid, channel: &str) -> std::path::PathBuf {
    t.env.state.fleet_tunnels.socket_path(vm, channel)
}

/// 통로 Upgrade를 바로 보내 거절 상태를 본다
async fn upgrade_status(c: &RemoteClient, vm: Uuid, channel: &str, ticket: Option<&str>) -> u16 {
    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(ticket) = ticket {
        headers.insert(TICKET_HEADER, ticket.parse().unwrap());
    }
    match c
        .upgrade(
            &format!("/fleet/incoming/{vm}/tunnel/{channel}"),
            headers,
            TUNNEL_PROTOCOL,
        )
        .await
    {
        Ok(_) => 101,
        Err(RemoteError::Status(s, _)) => s,
        Err(e) => panic!("{e}"),
    }
}

/// 예약 응답의 주소는 대상 노드의 API(이 시험에서는 닿지 않는 `127.0.0.1:0`)이고 원본은 원격 URL로 넘어간다. 작은 메아리와
/// 64 MiB를 왕복해 해시가 같고, 채널 바이트를 센다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bytes_echo_through_the_tunnel_to_the_target_node() {
    let t = target().await;
    let (vm, _, reserved) = reserve(&t, "mv-1").await;
    assert_eq!(reserved["endpoints"], json!(["https://127.0.0.1:0"]));
    let (_echo, _) = echo_server(&sock(&t, vm, "migration"));
    let src = short_dir();
    let tn = tunnel(&t, &src, vm, &reserved, 0);
    let path = tn.channel("migration").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let (n, hash) = round_trip(UnixStream::connect(&path).await.unwrap(), b"hello").await;
    assert_eq!((n, hash), (5, sha256(b"hello")));

    let data = pattern(64 << 20, 7);
    let start = Instant::now();
    let (n, hash) = tokio::time::timeout(
        Duration::from_secs(120),
        round_trip(UnixStream::connect(&path).await.unwrap(), &data),
    )
    .await
    .unwrap();
    assert_eq!(n, data.len());
    assert_eq!(hash, sha256(&data));
    eprintln!(
        "PROBE fleet tunnel echo 64 MiB each way (debug, this machine): {:?}",
        start.elapsed()
    );
    let bytes = tn.bytes()["migration"];
    assert_eq!(bytes, (5 + (64 << 20), 5 + (64 << 20)));
    assert_eq!(tn.sent(), 5 + (64 << 20));
    assert!(tn.last_error().is_none(), "{:?}", tn.last_error());
}

/// 표·채널·토큰 거절: 틀린 표·다른 예약의 표·라이브 표로 파일 채널·표 없음 403, 바르지 않은 채널 400, 토큰 주인이 그 VM의
/// `vm.fleet_move`가 없으면 403, 토큰이 틀리면 401, 듣지 않는 채널 502, 없는(되돌린) 예약 409. Upgrade 없는 GET은 426.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_tickets_channels_and_tokens_are_refused() {
    let t = target().await;
    let (vm, task, reserved) = reserve(&t, "mv-1").await;
    let (_other_vm, _, other) = reserve(&t, "mv-2").await;
    let ticket = reserved["ticket"].as_str().unwrap();
    let (_echo, _) = echo_server(&sock(&t, vm, "migration"));
    let admin = client(&t, &token(&t.admin));

    assert_eq!(
        upgrade_status(&admin, vm, "migration", Some(ticket)).await,
        101
    );
    let mut forged = ticket.to_string();
    forged.pop();
    forged.push(if ticket.ends_with('A') { 'B' } else { 'A' });
    assert_eq!(
        upgrade_status(&admin, vm, "migration", Some(&forged)).await,
        403
    );
    let other_ticket = other["ticket"].as_str().unwrap();
    assert_eq!(
        upgrade_status(&admin, vm, "migration", Some(other_ticket)).await,
        403
    );
    assert_eq!(
        upgrade_status(&admin, vm, "file:tpm", Some(ticket)).await,
        403
    );
    assert_eq!(upgrade_status(&admin, vm, "migration", None).await, 403);
    assert_eq!(
        upgrade_status(&admin, vm, "Migration", Some(ticket)).await,
        400
    );
    // 그 채널을 듣는 받는 소켓이 없다
    assert_eq!(upgrade_status(&admin, vm, "nbd", Some(ticket)).await, 502);

    let viewer = t.env.user("viewer1", "viewer").await;
    assert_eq!(
        upgrade_status(&client(&t, &token(&viewer)), vm, "migration", Some(ticket)).await,
        403
    );
    assert_eq!(
        upgrade_status(&client(&t, "not-a-token"), vm, "migration", Some(ticket)).await,
        401
    );

    // Upgrade 머리 없는 GET(앞단이 넘기지 않음)은 426
    let (status, body) = t
        .admin
        .send(
            t.admin
                .http
                .get(format!(
                    "{}/api/v1/fleet/incoming/{vm}/tunnel/migration",
                    t.admin.base
                ))
                .bearer_auth(token(&t.admin))
                .header(TICKET_HEADER, ticket),
        )
        .await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{body}");
    assert_eq!(body["code"], "upgrade_not_passed");

    // 되돌린 예약
    let (status, body) = t
        .admin
        .post(
            &format!("/fleet/incoming/{vm}/abort"),
            json!({ "task": task }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        upgrade_status(&admin, vm, "migration", Some(ticket)).await,
        409
    );
}

/// Upgrade 머리를 버리는 앞단 뒤의 대상: 통로가 열리지 않고 까닭이 "does not pass HTTP upgrade"다(원본 연결은 닫힘).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_front_proxy_that_drops_upgrade_is_named() {
    let t = target_with(|app| {
        app.layer(axum::middleware::map_request(
            |mut req: axum::extract::Request| async move {
                req.headers_mut().remove("upgrade");
                req.headers_mut().remove("connection");
                req
            },
        ))
    })
    .await;
    let (vm, _, reserved) = reserve(&t, "mv-1").await;
    let (_echo, _) = echo_server(&sock(&t, vm, "migration"));
    let src = short_dir();
    let tn = tunnel(&t, &src, vm, &reserved, 0);
    let path = tn.channel("migration").unwrap();
    let mut conn = UnixStream::connect(&path).await.unwrap();
    let mut got = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), conn.read_to_end(&mut got))
        .await
        .unwrap()
        .unwrap();
    assert!(got.is_empty());
    let error = tn.last_error().unwrap();
    assert!(error.contains(NO_UPGRADE), "{error}");
}

/// 예약마다 열린 통로 연결은 16개까지: 17번째는 429로 열리지 않고(원본 연결이 닫힘) 하나를 닫으면 다시 열린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_connections_are_capped_per_reservation() {
    let t = target().await;
    let (vm, _, reserved) = reserve(&t, "mv-1").await;
    let (_echo, _) = echo_server(&sock(&t, vm, "nbd"));
    let src = short_dir();
    let tn = tunnel(&t, &src, vm, &reserved, 0);
    let path = tn.channel("nbd").unwrap();
    let mut open = Vec::new();
    for i in 0..16u8 {
        let mut c = UnixStream::connect(&path).await.unwrap();
        c.write_all(&[b'a' + i]).await.unwrap();
        let mut b = [0u8; 1];
        c.read_exact(&mut b).await.unwrap();
        assert_eq!(b[0], b'a' + i);
        open.push(c);
    }
    assert_eq!(tn.open_connections(), 16);
    let mut extra = UnixStream::connect(&path).await.unwrap();
    let mut got = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), extra.read_to_end(&mut got))
        .await
        .unwrap()
        .unwrap();
    assert!(got.is_empty());
    let error = tn.last_error().unwrap();
    assert!(error.contains("429"), "{error}");

    // 하나를 닫으면 대상 쪽 자리가 풀린다.
    drop(open.pop());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut c = UnixStream::connect(&path).await.unwrap();
        let _ = c.write_all(b"z").await;
        let mut b = [0u8; 1];
        if tokio::time::timeout(Duration::from_secs(5), c.read_exact(&mut b))
            .await
            .is_ok_and(|r| r.is_ok())
        {
            assert_eq!(&b, b"z");
            break;
        }
        assert!(Instant::now() < deadline, "the slot was not released");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// 끊김 전파: 원본 쪽이 연결을 닫으면 대상 소켓이 EOF를 보고, 대상이 연결을 버리면 원본 연결이 닫힌다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_one_side_closes_the_other() {
    let t = target().await;
    let (vm, _, reserved) = reserve(&t, "mv-1").await;
    let (_echo, mut events) = echo_server(&sock(&t, vm, "migration"));
    let src = short_dir();
    let tn = tunnel(&t, &src, vm, &reserved, 0);
    let path = tn.channel("migration").unwrap();

    let mut c = UnixStream::connect(&path).await.unwrap();
    c.write_all(b"abc").await.unwrap();
    let mut b = [0u8; 3];
    c.read_exact(&mut b).await.unwrap();
    assert_eq!(events.recv().await, Some(Echo::Accepted));
    drop(c);
    let ev = tokio::time::timeout(Duration::from_secs(10), events.recv())
        .await
        .unwrap();
    assert_eq!(ev, Some(Echo::Eof(3)));

    // 대상이 끊는다(첫 바이트 `!`)
    let mut c = UnixStream::connect(&path).await.unwrap();
    c.write_all(b"!bye").await.unwrap();
    let mut got = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(10), c.read_to_end(&mut got))
        .await
        .unwrap();
    assert!(read.is_err() || got.is_empty(), "{got:?}");
}

/// 대역폭: 방향마다 초당 2 MiB면 6 MiB 메아리는 2.5초보다 오래 걸린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bandwidth_is_limited_by_the_token_bucket() {
    let t = target().await;
    let (vm, _, reserved) = reserve(&t, "mv-1").await;
    let (_echo, _) = echo_server(&sock(&t, vm, "migration"));
    let src = short_dir();
    let tn = tunnel(&t, &src, vm, &reserved, 2 << 20);
    let path = tn.channel("migration").unwrap();
    let data = pattern(6 << 20, 3);
    let start = Instant::now();
    let (n, hash) = tokio::time::timeout(
        Duration::from_secs(60),
        round_trip(UnixStream::connect(&path).await.unwrap(), &data),
    )
    .await
    .unwrap();
    let took = start.elapsed();
    assert_eq!((n, hash), (data.len(), sha256(&data)));
    assert!(took >= Duration::from_millis(2500), "{took:?}");
    eprintln!("PROBE fleet tunnel 6 MiB at 2 MiB/s: {took:?}");
}
