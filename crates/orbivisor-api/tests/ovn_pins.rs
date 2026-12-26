//! 서로 고정하는 OVN 인증서(계획 173)를 진짜 `ovsdb-server`가 어떻게 다루는지: 묶음에 든 인증서만 받고, 묶음과 자기 인증서를 다시 시작하지
//! 않고 바꾼다. `ovsdb-server`·`ovsdb-tool`이 없으면 건너뛴다.

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use orbivisor_driver::ovn::{Endpoint, NB_DB, OvsdbClient, OvsdbError, OvsdbTls, Transport};
use orbivisor_peer::pki::{ApiTls, ClusterCa, node_key_and_csr, ovn_cert, ovn_pin};
use rustls_pki_types::{CertificateDer, pem::PemObject};
use uuid::Uuid;

const SCHEMA: &str = r#"{"name":"OVN_Northbound","version":"1.0.0",
    "tables":{"T":{"columns":{"a":{"type":"string"}}}}}"#;

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn pin(node: Uuid) -> ApiTls {
    ovn_pin::generate(node, &["127.0.0.1".into()]).unwrap()
}

/// OVN TLS 파일을 쓰는 차례대로(묶음 → 인증서 → 키), 이름을 바꿔 놓는다.
fn write_tls(dir: &Path, own: &ApiTls, bundle: &[&str]) {
    // OVS는 수정 시각이 바뀐 파일만 다시 읽는다. 커널 시계의 눈금(10ms까지)보다 띄운다.
    std::thread::sleep(Duration::from_millis(50));
    let files = [
        ("ca.crt", bundle.concat()),
        ("node.crt", own.cert_pem.clone()),
        ("node.key", own.key_pem.clone()),
    ];
    for (name, text) in files {
        std::fs::write(dir.join("new"), text).unwrap();
        std::fs::rename(dir.join("new"), dir.join(name)).unwrap();
    }
}

fn start(dir: &Path) -> Server {
    std::fs::write(dir.join("schema"), SCHEMA).unwrap();
    let path = |f: &str| dir.join(f).display().to_string();
    let made = Command::new("ovsdb-tool")
        .args(["create", &path("db"), &path("schema")])
        .status();
    assert!(made.unwrap().success());
    let port = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = port.local_addr().unwrap().port();
    let child = Command::new("ovsdb-server")
        .arg(format!("--remote=pssl:{port}:127.0.0.1"))
        .arg(format!("--private-key={}", path("node.key")))
        .arg(format!("--certificate={}", path("node.crt")))
        .arg(format!("--ca-cert={}", path("ca.crt")))
        .arg(format!("--unixctl={}", path("ctl")))
        .arg("--no-chdir")
        .arg(path("db"))
        .spawn()
        .unwrap();
    Server { child, port }
}

/// `own`을 내미는 노드가 `server`를 내미는 중앙에 붙어 묻고 답을 받는지
async fn talks(port: u16, server: &ApiTls, own: &ApiTls) -> bool {
    match ask(port, server, own).await {
        Ok(_) => true,
        Err(e) => {
            eprintln!("refused: {e}");
            false
        }
    }
}

async fn ask(port: u16, server: &ApiTls, own: &ApiTls) -> Result<(), OvsdbError> {
    let tls = OvsdbTls::pinned(None, &own.cert_pem, &own.key_pem).unwrap();
    let endpoint = Endpoint {
        pins: vec![CertificateDer::from_pem_slice(server.cert_pem.as_bytes()).unwrap()],
        trusts_own: true,
        ..Endpoint::ip(([127, 0, 0, 1], port).into())
    };
    let wait = Duration::from_secs(5);
    let c = OvsdbClient::connect(&Transport::Tls(tls), &endpoint, wait).await?;
    c.server_db(NB_DB).await.map(|_| ())
}

/// 바꾼 파일을 서버가 읽을 때까지 기다린다.
async fn becomes(want: bool, port: u16, server: &ApiTls, own: &ApiTls) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while talks(port, server, own).await != want {
        assert!(Instant::now() < deadline, "still not {want}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test]
async fn a_real_ovsdb_server_follows_the_pinned_bundle() {
    let found = Command::new("ovsdb-tool")
        .arg("--version")
        .stdout(Stdio::null())
        .status();
    if !found.is_ok_and(|s| s.success()) {
        eprintln!("skipped: no ovsdb-tool");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (a, b, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let (central, one, two) = (pin(a), pin(b), pin(c));
    write_tls(dir, &central, &[&central.cert_pem, &one.cert_pem]);
    let server = start(dir);
    let port = server.port;
    // 고정한 것끼리 붙는다. 스스로에게도 붙는다.
    becomes(true, port, &central, &one).await;
    assert!(talks(port, &central, &central).await);
    // 고정하지 않은 것과, 고정한 노드가 자기 키로 다른 노드 이름을 댄 것은 거절한다.
    assert!(!talks(port, &central, &two).await);
    let thief = ClusterCa {
        cert_pem: one.cert_pem.clone(),
        key_pem: one.key_pem.clone(),
    };
    let (_, csr) = node_key_and_csr().unwrap();
    let names = ClusterCa::generate("t").unwrap();
    let names = names.sign_node(&csr, c, &["127.0.0.1".into()]).unwrap();
    let (cert_pem, key_pem) = ovn_cert(&thief, &names, c).unwrap();
    assert!(ovn_pin::issued_by(&cert_pem, &one.cert_pem).unwrap());
    let forged = ApiTls { cert_pem, key_pem };
    assert!(!talks(port, &central, &forged).await);
    // 다시 시작하지 않고 노드를 더하고 뺀다.
    let bundle = [&*central.cert_pem, &one.cert_pem, &two.cert_pem];
    write_tls(dir, &central, &bundle);
    becomes(true, port, &central, &two).await;
    write_tls(dir, &central, &[&central.cert_pem, &one.cert_pem]);
    becomes(false, port, &central, &two).await;
    assert!(talks(port, &central, &one).await);
    // 같은 노드의 옛것과 새것을 함께 믿는다. 중앙도 자기 것을 바꾼다.
    let (next_one, next_central) = (pin(b), pin(a));
    let bundle = [
        &*central.cert_pem,
        &next_central.cert_pem,
        &one.cert_pem,
        &next_one.cert_pem,
    ];
    write_tls(dir, &next_central, &bundle);
    becomes(true, port, &next_central, &next_one).await;
    assert!(talks(port, &next_central, &one).await);
    assert!(!talks(port, &central, &one).await);
    // 노드 200대의 묶음에서도 처음과 끝이 붙는다.
    let many: Vec<ApiTls> = (0..200).map(|_| pin(Uuid::now_v7())).collect();
    let mut bundle = vec![&*next_central.cert_pem];
    bundle.extend(many.iter().map(|t| &*t.cert_pem));
    write_tls(dir, &next_central, &bundle);
    becomes(true, port, &next_central, &many[199]).await;
    assert!(talks(port, &next_central, &many[0]).await);
    assert!(!talks(port, &next_central, &one).await);
}
