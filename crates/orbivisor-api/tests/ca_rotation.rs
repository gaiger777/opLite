//! 클러스터 CA 교체의 서버 쪽(계획 171 §6): 시작의 점검, 단계를 넘기는 조건, 끝내기와 되돌리기.

mod common;

use common::{Client, Env};
use orbivisor_peer::pki::lock::{RecoveryCode, lock, unlock};
use orbivisor_peer::pki::{ClusterCa, cluster_identity, cluster_tag, fingerprint, rotation};
use orbivisor_types::ca::{CaStep, NodeCa};
use orbivisor_types::cluster::{ClusterInfo, ClusterSpec, JoinTokenSpec};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

fn info(env: &Env) -> ClusterInfo {
    env.cluster.list::<ClusterSpec>().unwrap().1.remove(0)
}

fn fp(ca: &ClusterCa) -> String {
    fingerprint(&ca.cert_pem).unwrap()
}

/// 노드가 온라인이고 `ca`를 알린다.
async fn report(env: &Env, online: bool, ca: Option<NodeCa>) {
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.online = online;
    node.status.features = orbivisor_types::node::FEATURES
        .iter()
        .map(|f| f.to_string())
        .collect();
    node.status.ca = ca;
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
}

fn done(step: CaStep, old: &str, next: &str) -> Option<NodeCa> {
    Some(NodeCa {
        trusted: vec![old.into(), next.into()],
        key: "sha256:node-key".into(),
        done: Some(step),
        next: Some(next.into()),
        error: None,
    })
}

async fn call(admin: &Client, path: &str, step: &str, next: &str) -> (StatusCode, Value) {
    let body = json!({ "step": step, "new_ca": next });
    admin
        .post(&format!("/cluster/ca/rotation/{path}"), body)
        .await
}

fn code(got: &(StatusCode, Value)) -> &str {
    got.1["code"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn a_rotation_goes_on_only_when_every_node_is_done() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let before = info(&env);
    let old_fp = fingerprint(&before.spec.ca_cert_pem).unwrap();
    let new = ClusterCa::generate("c").unwrap();
    let next = fp(&new);
    let recovery = RecoveryCode::generate();
    let locked = lock(&new, &recovery, before.id).unwrap();
    let start = json!({ "new_ca_pem": new.cert_pem, "new_key": locked });
    let post = async |body: &Value| admin.post("/cluster/ca/rotation", body.clone()).await;

    // 꺼진 노드가 있으면 시작하지 않는다.
    report(&env, false, None).await;
    let got = post(&start).await;
    assert_eq!(
        (got.0, code(&got)),
        (StatusCode::CONFLICT, "ca_rotation_blocked")
    );
    report(&env, true, None).await;
    // 도는 이동이 있어도 시작하지 않는다.
    let op = TaskOp::VmMoveCold {
        node: uuid::Uuid::now_v7(),
    };
    let spec = TaskSpec {
        op,
        target: uuid::Uuid::now_v7(),
        node: env.node,
    };
    let moving: Task = Resource::new("moving", spec);
    env.cluster.create(&moving).await.unwrap();
    let got = post(&start).await;
    assert_eq!(
        (got.0, code(&got)),
        (StatusCode::CONFLICT, "ca_rotation_blocked")
    );
    env.cluster
        .delete::<TaskSpec>(moving.id, None)
        .await
        .unwrap();
    // 지금 CA를 다시 쓰거나 다른 CA가 한 서명이면 거절한다.
    let mut same = start.clone();
    same["new_ca_pem"] = json!(before.spec.ca_cert_pem);
    assert_eq!(post(&same).await.0, StatusCode::BAD_REQUEST);
    let mut forged = start.clone();
    forged["signature"] = json!(rotation::cross_sign(&new, &new.cert_pem).unwrap());
    assert_eq!(post(&forged).await.0, StatusCode::BAD_REQUEST);
    let operator = env.user("op", "operator").await;
    let refused = operator.post("/cluster/ca/rotation", start.clone()).await;
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(
        operator.get("/cluster/ca/rotation").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(admin.get("/cluster/ca/next").await.0, StatusCode::NOT_FOUND);

    let (status, body) = admin.post("/cluster/join-tokens", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = post(&start).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rotation"]["step"], "trust");
    // 잠그지 않은 클러스터는 서버가 옛 키로 서명하고, id·태그·공용 비밀을 굳히고, 남은 토큰을 지운다.
    let spec = info(&env).spec;
    let r = spec.ca_rotation.clone().unwrap();
    assert!(rotation::cross_signed(
        &spec.ca_cert_pem,
        &r.new_ca_pem,
        &r.signature.unwrap()
    ));
    assert_eq!(
        spec.identity.as_deref(),
        Some(cluster_identity(&before.spec).unwrap().as_str())
    );
    assert_eq!(
        spec.tag.as_deref(),
        Some(cluster_tag(&before.spec).unwrap().as_str())
    );
    assert_ne!(spec.shared_secret(), before.spec.shared_secret());
    assert!(env.cluster.list::<JoinTokenSpec>().unwrap().1.is_empty());
    for got in [
        post(&start).await,
        admin.post("/cluster/join-tokens", json!({})).await,
        admin.post("/cluster-upgrades", json!({})).await,
    ] {
        assert_eq!(
            (got.0, code(&got)),
            (StatusCode::CONFLICT, "ca_rotation_running")
        );
    }

    // 알리지 않았거나, 다른 교체를 알렸거나, 꺼졌으면 넘어가지 않는다.
    let trust = done(CaStep::Trust, &old_fp, &next);
    let other = done(CaStep::Trust, &old_fp, "sha256:other");
    for (online, ca) in [(true, None), (true, other), (false, trust.clone())] {
        report(&env, online, ca).await;
        let got = call(&admin, "advance", "trust", &next).await;
        assert_eq!(
            (got.0, code(&got)),
            (StatusCode::CONFLICT, "ca_rotation_waiting")
        );
    }
    report(&env, true, trust).await;
    let got = call(&admin, "advance", "trust", &next).await;
    assert_eq!(
        (got.0, &got.1["rotation"]["step"]),
        (StatusCode::OK, &json!("reissue"))
    );
    // 이미 넘어간 단계를 다시 부르거나 다른 CA를 말하면 거절한다.
    for (step, ca) in [("trust", next.as_str()), ("reissue", "sha256:other")] {
        let got = call(&admin, "advance", step, ca).await;
        assert_eq!(
            (got.0, code(&got)),
            (StatusCode::CONFLICT, "ca_rotation_changed")
        );
    }
    // `/cluster/ca`는 끝날 때까지 옛 CA 하나다.
    assert_eq!(info(&env).spec.ca_cert_pem, before.spec.ca_cert_pem);

    report(&env, true, done(CaStep::Reissue, &old_fp, &next)).await;
    let (status, body) = call(&admin, "advance", "reissue", &next).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = info(&env).spec;
    assert_eq!(after.ca_cert_pem, new.cert_pem);
    assert!(after.ca_key_pem.is_empty() && after.ca_rotation.is_none());
    let back = unlock(
        &after.ca_key_locked.clone().unwrap(),
        &recovery,
        before.id,
        &new.cert_pem,
    );
    assert_eq!(back.unwrap().key_pem, new.key_pem);
    assert_eq!(after.ca_history[0].cert_pem, before.spec.ca_cert_pem);
    assert_eq!(after.ca_history[0].node_certs, ["sha256:node-key"]);
    assert_eq!(
        cluster_identity(&after).unwrap(),
        cluster_identity(&before.spec).unwrap()
    );
    assert_eq!(
        cluster_tag(&after).unwrap(),
        cluster_tag(&before.spec).unwrap()
    );
}

#[tokio::test]
async fn a_rotation_can_be_undone_before_it_ends() {
    let env = Env::start().await;
    let admin = env.admin().await;
    report(&env, true, None).await;
    let before = info(&env);
    let old_fp = fingerprint(&before.spec.ca_cert_pem).unwrap();
    let new = ClusterCa::generate("c").unwrap();
    let next = fp(&new);
    let key = lock(&new, &RecoveryCode::generate(), before.id).unwrap();
    let start = json!({ "new_ca_pem": new.cert_pem, "new_key": key, "confirm_on_nodes": true });
    let (status, body) = admin.post("/cluster/ca/rotation", start).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rotation"]["confirm_on_nodes"], true);
    assert_eq!(info(&env).spec.ca_rotation.unwrap().signature, None);
    let (status, body) = call(&admin, "abort", "trust", &next).await;
    assert_eq!(
        (status, &body["rotation"]["step"]),
        (StatusCode::OK, &json!("abort"))
    );
    // 노드가 되돌아왔다고 알려야 끝난다.
    report(&env, true, done(CaStep::Trust, &old_fp, &next)).await;
    let got = call(&admin, "advance", "abort", &next).await;
    assert_eq!(
        (got.0, code(&got)),
        (StatusCode::CONFLICT, "ca_rotation_waiting")
    );
    report(&env, true, done(CaStep::Abort, &old_fp, &next)).await;
    assert_eq!(
        call(&admin, "advance", "abort", &next).await.0,
        StatusCode::OK
    );
    let after = info(&env).spec;
    assert_eq!(after.ca_cert_pem, before.spec.ca_cert_pem);
    assert_eq!(after.ca_key_pem, before.spec.ca_key_pem);
    assert!(after.ca_rotation.is_none() && after.ca_key_locked.is_none());
}

/// 노드가 올린 OVN 인증서(계획 173)를 남을 CA의 노드 인증서로 다시 보증하기 전에는 교체도 되돌리기도 끝나지 않는다. OVN이 클러스터
/// CA를 쓰면 시작하지 않지만, 고정한 인증서를 내미는 노드는 그렇지 않다.
#[tokio::test]
async fn a_rotation_waits_for_the_ovn_certificates() {
    use orbivisor_peer::pki::{NodeTls, node_key_and_csr, ovn_pin};
    use orbivisor_types::sdn::{NodeSdn, OvnTlsState, pin::OvnPin};
    let env = Env::start().await;
    let admin = env.admin().await;
    let before = info(&env);
    let old = ClusterCa {
        cert_pem: before.spec.ca_cert_pem.clone(),
        key_pem: before.spec.ca_key_pem.clone(),
    };
    let new = ClusterCa::generate("c").unwrap();
    let (old_fp, next) = (fp(&old), fp(&new));
    let own = ovn_pin::generate(env.node, &["10.0.0.1".into()]).unwrap();
    let pin_by = |ca: &ClusterCa| -> OvnPin {
        let (key_pem, csr) = node_key_and_csr().unwrap();
        let tls = NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, env.node, &["10.0.0.1".into()]).unwrap(),
            key_pem,
        };
        ovn_pin::endorse(&tls, before.id, env.node, &own.cert_pem).unwrap()
    };
    let publish = async |pin: OvnPin, cert: Option<&str>| {
        let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
        node.status.ovn_pins = vec![pin];
        node.status.sdn = Some(NodeSdn {
            ovn_tls: Some(OvnTlsState {
                cert: cert.map(String::from),
                ..Default::default()
            }),
            ..Default::default()
        });
        env.cluster
            .update_status::<NodeSpec>(env.node, &node.status)
            .await
            .unwrap();
    };
    let recovery = RecoveryCode::generate();
    let locked = lock(&new, &recovery, before.id).unwrap();
    let start = json!({ "new_ca_pem": new.cert_pem, "new_key": locked });
    report(&env, true, None).await;
    publish(pin_by(&old), None).await;
    let got = admin.post("/cluster/ca/rotation", start.clone()).await;
    assert_eq!(code(&got), "ca_rotation_blocked", "{got:?}");
    publish(pin_by(&old), Some("a1")).await;
    let why = "has not re-signed its OVN certificate yet";
    for (path, step, ca, wrong) in [
        ("advance", CaStep::Reissue, &new, &old),
        ("abort", CaStep::Abort, &old, &new),
    ] {
        publish(pin_by(&old), Some("a1")).await;
        let got = admin.post("/cluster/ca/rotation", start.clone()).await;
        assert_eq!(got.0, StatusCode::OK, "{got:?}");
        // 둘 다 믿기는 OVN 인증서를 기다리지 않는다.
        report(&env, true, done(CaStep::Trust, &old_fp, &next)).await;
        let got = call(&admin, path, "trust", &next).await;
        assert_eq!(got.0, StatusCode::OK, "{got:?}");
        let name = got.1["rotation"]["step"].as_str().unwrap().to_string();
        report(&env, true, done(step, &old_fp, &next)).await;
        publish(pin_by(wrong), Some("a1")).await;
        let got = call(&admin, "advance", &name, &next).await;
        assert_eq!(code(&got), "ca_rotation_waiting");
        assert!(got.1.to_string().contains(why), "{got:?}");
        publish(pin_by(ca), Some("a1")).await;
        // 앞 차례(되돌리기)를 나중에 볼 수 있게 끝내기는 되돌린다.
        let kept = info(&env);
        let got = call(&admin, "advance", &name, &next).await;
        assert_eq!(got.0, StatusCode::OK, "{got:?}");
        assert!(info(&env).spec.ca_rotation.is_none());
        let mut spec = kept.spec;
        spec.ca_rotation = None;
        env.cluster
            .update_spec(kept.id, None, kept.labels.clone(), &spec)
            .await
            .unwrap();
        report(&env, true, None).await;
    }
}
