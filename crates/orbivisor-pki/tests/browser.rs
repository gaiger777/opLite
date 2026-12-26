//! 웹의 `web/src/lib/clusterCa.ts`가 여기와 같은 셈을 하는지(계획 171 §4). 두 쪽이 서로의 본보기를 읽는다. 본보기의 열쇠는 이
//! 시험만의 것이다. 다시 만들기: `UPDATE_FIXTURES=1`로 이 시험, 웹의 `clusterCa.test.ts`, 이 시험의 차례로 돌린다.

use std::path::{Path, PathBuf};

use orbivisor_pki::bundle::{NodeBundle, TokenSecret};
use orbivisor_pki::lock::{RecoveryCode, lock, unlock};
use orbivisor_pki::{ClusterCa, cert_names, fingerprint, node_names};
use orbivisor_types::ca::WrappedBundle;
use serde_json::{Value, json};
use uuid::Uuid;

const HOSTS: [&str; 3] = ["10.0.0.7", "node2.example.com", "fd00::7"];

fn web(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../web/src/lib")
        .join(file)
}

fn read(file: &str) -> Value {
    serde_json::from_slice(&std::fs::read(web(file)).unwrap()).unwrap()
}

#[test]
fn the_browser_and_this_crate_make_the_same_bundle() {
    let api = ["vm.example.com".to_string()];
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        let ca = ClusterCa::generate("prod").unwrap();
        let (code, cluster, node) = (RecoveryCode::generate(), Uuid::now_v7(), Uuid::now_v7());
        let made = NodeBundle::issue(
            &ca,
            node,
            "node2",
            &node_names(&HOSTS),
            &api,
            "0123456789ab",
        )
        .unwrap();
        let fixture = json!({
            "code": *code.reveal(),
            "lock": {
                "cluster": cluster,
                "ca_pem": ca.cert_pem,
                "locked": lock(&ca, &code, cluster).unwrap(),
                "tag": made.tag,
                "api_names": api,
            },
            "node": { "id": node, "name": "node2", "hosts": HOSTS },
            "cert_pem": made.cert_pem,
            "api_cert_pem": made.api_cert_pem,
        });
        let text = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
        std::fs::write(web("clusterCa.fixture.json"), text).unwrap();
        return;
    }
    let ours = read("clusterCa.fixture.json");
    let cluster = serde_json::from_value(ours["lock"]["cluster"].clone()).unwrap();
    let ca_pem = ours["lock"]["ca_pem"].as_str().unwrap();
    let locked = serde_json::from_value(ours["lock"]["locked"].clone()).unwrap();
    let code = RecoveryCode::parse(ours["code"].as_str().unwrap()).unwrap();
    unlock(&locked, &code, cluster, ca_pem).unwrap();

    // 브라우저가 만든 묶음을 새 노드가 하듯 푼다.
    let theirs = read("clusterCa.browser.json");
    let (id, secret) = TokenSecret::parse(theirs["secret"].as_str().unwrap()).unwrap();
    let wrapped: WrappedBundle = serde_json::from_value(theirs["bundle"].clone()).unwrap();
    let got = secret
        .unwrap(&wrapped, id, &fingerprint(ca_pem).unwrap())
        .unwrap();
    assert_eq!(json!(got.node), ours["node"]["id"]);
    assert_eq!(
        (got.name.as_str(), got.tag.as_str()),
        ("node2", "0123456789ab")
    );
    assert_eq!(cert_names(&got.cert_pem).unwrap(), node_names(&HOSTS));
    assert!(cert_names(&got.api_cert_pem).unwrap().contains(&api[0]));
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(secret.check_value()));
    assert_eq!(theirs["checkHash"], hash);
}
