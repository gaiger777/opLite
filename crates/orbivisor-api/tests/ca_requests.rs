//! CA 키를 잠근 클러스터의 인증서 서명 요청(계획 171 §5): 노드가 올리고, 관리자가 서명하고, 노드가 받아 간다.

mod common;

use common::Env;
use orbivisor_api::ca_requests::{CaRequests, RequestDesk};
use orbivisor_peer::CertDesk;
use orbivisor_peer::pki::lock::{RecoveryCode, lock};
use orbivisor_peer::pki::request::{issue, sign_request};
use orbivisor_peer::pki::{ClusterCa, NodeTls, node_key_and_csr};
use orbivisor_types::ca::{CaRequestSpec, CertPurpose, SignRequest};
use orbivisor_types::cluster::ClusterSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// CA 키를 잠그고(평문을 지우고) CA를 돌려준다.
async fn lock_ca(env: &Env) -> ClusterCa {
    let info = env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let ca = ClusterCa {
        cert_pem: info.spec.ca_cert_pem.clone(),
        key_pem: info.spec.ca_key_pem.clone(),
    };
    let spec = ClusterSpec {
        ca_key_pem: String::new(),
        ca_key_locked: Some(lock(&ca, &RecoveryCode::generate(), info.id).unwrap()),
        ..info.spec
    };
    env.cluster
        .update_spec(info.id, None, info.labels, &spec)
        .await
        .unwrap();
    ca
}

fn node_tls(ca: &ClusterCa, node: Uuid) -> NodeTls {
    let (key_pem, csr) = node_key_and_csr().unwrap();
    NodeTls {
        ca_pem: ca.cert_pem.clone(),
        cert_pem: ca.sign_node(&csr, node, &["10.0.0.1".into()]).unwrap(),
        key_pem,
    }
}

fn want(tls: &NodeTls, node: Uuid, purpose: CertPurpose, key: &str, name: &str) -> SignRequest {
    let reason = "the address changed".to_string();
    sign_request(tls, node, purpose, key, vec![name.into()], reason).unwrap()
}

fn stored(env: &Env) -> usize {
    env.cluster.list::<CaRequestSpec>().unwrap().1.len()
}

#[tokio::test]
async fn a_node_gets_the_certificate_an_admin_signed() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let desk = RequestDesk {
        cluster: env.cluster.clone(),
    };
    let node = env.node;
    let key = node_key_and_csr().unwrap().0;
    // 잠그지 않은 클러스터는 요청을 받지 않는다(노드가 스스로 서명한다).
    let plain = ClusterCa::generate("x").unwrap();
    let tls = node_tls(&plain, node);
    let early = want(&tls, node, CertPurpose::Node, &key, "10.0.0.9");
    assert!(desk.sync(node, vec![early]).await.is_err());

    let ca = lock_ca(&env).await;
    let tls = node_tls(&ca, node);
    let ask = |key: &str, name: &str| want(&tls, node, CertPurpose::Node, key, name);
    assert!(
        desk.sync(node, vec![ask(&key, "10.0.0.9")])
            .await
            .unwrap()
            .is_empty()
    );
    // 다시 물어도(데몬을 다시 켜면 서명이 달라진다) 같은 요청이다.
    assert!(
        desk.sync(node, vec![ask(&key, "10.0.0.9")])
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(stored(&env), 1);

    let (status, body) = admin.get("/cluster/ca/requests").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list: CaRequests = serde_json::from_value(body).unwrap();
    assert_eq!(list.ca_pem, ca.cert_pem);
    assert!(list.locked.is_some());
    let [r] = list.requests.as_slice() else {
        panic!("{list:?}")
    };
    assert_eq!((r.node_name.as_str(), r.signed), ("node1", false));
    assert!(
        list.nodes
            .iter()
            .any(|n| n.id == node && !n.hosts.is_empty())
    );

    let path = format!("/cluster/ca/requests/{}/certificate", r.id);
    let answer = |cert: String| json!({ "cert_pem": cert });
    // 다른 CA가 서명했거나 이름이 다른 인증서는 받지 않는다.
    let other = SignRequest {
        names: vec!["10.0.0.2".into()],
        ..r.request.clone()
    };
    for bad in [issue(&plain, &r.request), issue(&ca, &other)] {
        let (status, body) = admin.post(&path, answer(bad.unwrap())).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::CONFLICT, &json!("ca_request_changed"))
        );
    }
    let cert = issue(&ca, &r.request).unwrap();
    let operator = env.user("op", "operator").await;
    assert_eq!(
        operator.get("/cluster/ca/requests").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        operator.post(&path, answer(cert.clone())).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = admin.post(&path, answer(cert.clone())).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let got = desk.sync(node, vec![ask(&key, "10.0.0.9")]).await.unwrap();
    assert_eq!((got.len(), &got[0].cert_pem), (1, &cert));
    // 바라는 것이 바뀌면 옛 답을 주지 않고 새 요청이 된다.
    assert!(
        desk.sync(node, vec![ask(&key, "10.0.0.10")])
            .await
            .unwrap()
            .is_empty()
    );
    let (_, body) = admin.get("/cluster/ca/requests").await;
    assert_eq!(body["requests"][0]["signed"], Value::Bool(false));
    // 다 받은 노드는 빈 목록을 보내고, 요청은 사라진다.
    desk.sync(node, vec![]).await.unwrap();
    assert_eq!(stored(&env), 0);
}

/// 노드는 자기 것만 바랄 수 있다.
#[tokio::test]
async fn a_node_cannot_ask_for_another_node() {
    let env = Env::start().await;
    let ca = lock_ca(&env).await;
    let desk = RequestDesk {
        cluster: env.cluster.clone(),
    };
    let (me, victim) = (env.node, Uuid::now_v7());
    let (mine, theirs) = (node_tls(&ca, me), node_tls(&ca, victim));
    let key = node_key_and_csr().unwrap().0;
    let node = CertPurpose::Node;
    // 남의 요청을 대신 올리거나, 남의 이름으로 지어내거나, 같은 쓰임을 둘 바라거나
    let good = want(&mine, me, node, &key, "h");
    for wants in [
        vec![want(&theirs, victim, node, &key, "h")],
        vec![want(&mine, victim, node, &key, "h")],
        vec![good.clone(), good.clone()],
        vec![SignRequest {
            names: vec!["other".into()],
            ..good.clone()
        }],
    ] {
        assert!(desk.sync(me, wants).await.is_err());
    }
    assert_eq!(stored(&env), 0);
    // 다른 노드의 요청은 건드리지 않는다.
    desk.sync(victim, vec![want(&theirs, victim, node, &key, "h")])
        .await
        .unwrap();
    desk.sync(me, vec![]).await.unwrap();
    assert_eq!(stored(&env), 1);
}
