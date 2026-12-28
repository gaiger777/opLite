//! 실제 `proxy.img`로 부하 분산 프록시 VM을 켜는 시험(계획 178-2).
//! `ORBIVISOR_RESTORE_IMAGE_DIR=<이미지 디렉터리> cargo test -p orbivisor-driver --features restore-it --test lb_proxy`. 이미지는
//! `packaging/restore-image/build.sh`로 만들고, 다른 환경 변수는 `restore_helper.rs`와 같다.
#![cfg(feature = "restore-it")]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use orbivisor_driver::lb_proxy::{ProxyError, ask};
use orbivisor_driver::{Hypervisor, QemuConfig, QemuHypervisor, StopMode};
use orbivisor_qemu::{Accel, HostProfile};
use orbivisor_restore::proxy::{ProxyNic, ProxyRequest, ProxyRow};
use orbivisor_types::lb_proxy::{LbCertRef, LbTls, ProxyTls, VmAppliance, haproxy_config};
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::runtime::VmRuntimeSpec;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(40);

#[tokio::test]
async fn a_proxy_boots_and_follows_its_config() {
    let Some(images) = std::env::var_os("ORBIVISOR_RESTORE_IMAGE_DIR").map(PathBuf::from) else {
        eprintln!("skipping: set ORBIVISOR_RESTORE_IMAGE_DIR");
        return;
    };
    let share = orbivisor_types::legacy::env("QEMU_SHARE")
        .unwrap_or_else(|| "/opt/homebrew/share/qemu".into());
    let mut host = HostProfile::native(Path::new(&share));
    if let Some(q) = std::env::var_os("ORBIVISOR_RESTORE_QEMU") {
        host.qemu_binary = q.into();
    }
    if std::env::var("ORBIVISOR_RESTORE_ACCEL").as_deref() == Ok("tcg") {
        host.accel = Accel::Tcg;
    }
    let machine = host.arch.machine();
    let dir = tempfile::Builder::new()
        .prefix("lbp")
        .tempdir_in("/tmp")
        .unwrap();
    let config = QemuConfig {
        host,
        run_dir: dir.path().join("run"),
        state_dir: dir.path().join("state"),
        net: None,
        systemd_scope: false,
        sandbox: false,
        user: Default::default(),
        mcs: Default::default(),
        core_sched: false,
        swtpm: Default::default(),
        confidential: Default::default(),
    };
    let hv = QemuHypervisor::new(config)
        .await
        .unwrap()
        .with_images(images, true);
    let vm: VmRuntimeSpec = serde_json::from_value(json!({
        "id": Uuid::now_v7(), "name": "lb-proxy", "cpu": { "sockets": 1, "cores": 1 },
        "memory_mib": 256, "firmware": "uefi", "machine": machine, "disks": [],
        "nics": [{ "mac": "52:54:00:00:00:01", "model": "virtio", "backend": { "kind": "user" } }],
        "appliance": VmAppliance { load_balancer: Uuid::nil() },
    }))
    .unwrap();

    // QEMU의 사용자 네트워크에서 10.0.2.2가 이 컴퓨터다.
    let member = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = member.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = member.accept().await.unwrap();
            tokio::spawn(async move {
                let _ = s.read(&mut [0; 1024]).await;
                let _ = s
                    .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .await;
            });
        }
    });
    let spec: LoadBalancerSpec = serde_json::from_value(json!({
        "network": "t", "proxy": {}, "listeners": [{
            "protocol": "tcp", "port": 80, "health": { "interval_secs": 1, "timeout_secs": 1, "http_path": "/up" },
            "members": [{ "ip": "10.0.2.2", "port": port }],
            "http": { "rules": [{ "hosts": ["*.example.com"], "path_prefix": "/api", "members": [] }] },
        }]
    }))
    .unwrap();
    spec.validate().unwrap();
    let apply = |revision: &str, config: String| ProxyRequest::Apply {
        nic: ProxyNic {
            address: "10.0.2.15".parse().unwrap(),
            prefix: 24,
            gateway: Some("10.0.2.2".parse().unwrap()),
            mtu: 1500,
        },
        revision: revision.into(),
        config,
    };

    let started = Instant::now();
    hv.start(&vm, None).await.unwrap();
    let socket = hv.proxy_socket(vm.id).unwrap();
    let (status, rows) = ask(&socket, &ProxyRequest::Status, TIMEOUT).await.unwrap();
    println!("PROBE first answer after {:?}", started.elapsed());
    assert_eq!(
        (status.revision, status.running, rows.len()),
        (None, false, 0)
    );

    // 이 네트워크에는 손님이 없다. VIP의 frontend를 프록시 안의 소켓으로도 열고, HAProxy의 HTTP 검사가 그것을 불러 손님을 대신한다.
    let with_client = |config: String| {
        let line = config.lines().find(|l| l.contains("bind 0.0.0.0:80"));
        let line = line.unwrap();
        let inside = line.replace("0.0.0.0:80", "abns@vip");
        let client = "\nbackend client\n  mode http\n  option httpchk GET /\n  server vip abns@vip check inter 200\n";
        config.replace(line, &format!("{line}\n{inside}")) + client
    };
    let config = with_client(haproxy_config(&spec, &Default::default(), |_, _| None));
    let (status, _) = ask(&socket, &apply("1", config), TIMEOUT).await.unwrap();
    assert_eq!(
        (status.revision.as_deref(), status.running),
        (Some("1"), true)
    );
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let (_, rows) = ask(&socket, &ProxyRequest::Status, TIMEOUT).await.unwrap();
        let name = format!("10.0.2.2:{port}");
        let row = rows.iter().find(|r| r.name == name).unwrap();
        // HAProxy는 검사하기 전에도 UP으로 센다. 답을 센 줄은 검사가 아니라 손님의 요청만 세므로 상태만 본다.
        if row.status == "UP" {
            break;
        }
        assert!(Instant::now() < deadline, "{row:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    // 모니터링(계획 178-4)이 세는 칸
    let counted = async |seen: &dyn Fn(&ProxyRow) -> bool| {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let (_, rows) = ask(&socket, &ProxyRequest::Status, TIMEOUT).await.unwrap();
            if rows.iter().any(seen) {
                break;
            }
            assert!(Instant::now() < deadline, "{rows:?}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let front = |r: &ProxyRow| r.name == "FRONTEND" && r.proxy != "client";
    counted(&|r| front(r) && r.requests > 0 && r.responses[1] > 0).await;
    let server = format!("10.0.2.2:{port}");
    counted(&|r| r.name == server && r.total > 0 && r.responses[1] > 0).await;

    let e = ask(&socket, &apply("2", "nonsense\n".into()), TIMEOUT)
        .await
        .unwrap_err();
    assert!(
        matches!(&e, ProxyError::Refused(m) if m.contains("nonsense")),
        "{e}"
    );
    let (status, _) = ask(&socket, &ProxyRequest::Status, TIMEOUT).await.unwrap();
    assert_eq!(
        (status.revision.as_deref(), status.running),
        (Some("1"), true)
    );

    // TLS: 인증서를 먼저 건네고 설정이 이름으로 가리킨다(계획 178-3).
    let certificate = |name: &str, pem: String| ProxyRequest::Certificate {
        name: name.into(),
        pem,
    };
    let cert = rcgen::generate_simple_self_signed(["a.example.com".into()]).unwrap();
    let pem = format!("{}{}", cert.cert.pem(), cert.signing_key.serialize_pem());
    let (good, bad) = ("a".repeat(64), "b".repeat(64));
    let r = LbCertRef::Acme(Uuid::nil());
    let mut tls_spec = spec.clone();
    tls_spec.listeners[0].tls = Some(LbTls {
        certificates: vec![r],
        min_version: Default::default(),
    });
    tls_spec.validate().unwrap();
    let with = |name: &str| {
        let tls = ProxyTls {
            files: [(r, name.to_string())].into(),
            acme_thumbprint: Some("t".into()),
        };
        haproxy_config(&tls_spec, &tls, |_, _| None)
    };
    let refused = async |request: ProxyRequest| {
        let e = ask(&socket, &request, TIMEOUT).await.unwrap_err();
        assert!(matches!(e, ProxyError::Refused(_)), "{e}");
        e.to_string()
    };
    refused(certificate("../x", pem.clone())).await;
    ask(&socket, &certificate(&bad, "SECRET".into()), TIMEOUT)
        .await
        .unwrap();
    let why = refused(apply("3", with(&bad))).await;
    assert!(!why.contains("SECRET"), "{why}");
    ask(&socket, &certificate(&good, pem), TIMEOUT)
        .await
        .unwrap();
    let (status, _) = ask(&socket, &apply("4", with_client(with(&good))), TIMEOUT)
        .await
        .unwrap();
    assert_eq!(
        (status.revision.as_deref(), status.running, status.restarts),
        (Some("4"), true, 0)
    );
    // 이제 80번은 TLS라 평문 요청은 실패한 TLS 연결이다.
    counted(&|r| front(r) && r.tls_failed > 0).await;
    // 쓰지 않는 인증서는 적용한 뒤 지워졌다. 도는 것은 남아 있다.
    let why = refused(apply("5", with(&bad))).await;
    assert!(why.contains(&bad), "{why}");
    ask(&socket, &apply("6", with(&good)), TIMEOUT)
        .await
        .unwrap();

    // 전원 단추로 꺼진다.
    hv.stop(vm.id, StopMode::Acpi).await.unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while hv.proxy_socket(vm.id).is_ok() {
        assert!(Instant::now() < deadline, "the proxy did not power off");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
