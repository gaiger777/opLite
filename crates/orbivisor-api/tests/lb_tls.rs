//! 부하 분산기의 TLS(계획 178-3 설계 §8): 올린 인증서의 저장·가림·지우기, 붙일 때의 권한, ACME 인증서의 조건, 선언.

mod common;

use common::acme::{TestCa, seed_account};
use common::{Client, Env, sdn};
use orbivisor_types::acme::{CertificateSpec, IssuedCert, Secret};
use orbivisor_types::ceph::{CEPH_NAME, CephKeys, CephSpec};
use orbivisor_types::container::{NodeContainers, NodeIsolation};
use orbivisor_types::lb_proxy::LbCertRef;
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::node::{LB_TLS, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::s3::CephS3;
use orbivisor_types::tls_certificate::TlsCertificateSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

/// SDN 네트워크 `t1`과 라우터, 프록시를 켤 수 있는 노드
async fn start() -> (Env, Client) {
    let env = Env::start().await;
    let admin = env.admin().await;
    sdn(&env).await;
    let mut status = (env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap()).status;
    status.containers = Some(NodeContainers {
        ready: true,
        reason: None,
        lxcfs: false,
        no_selinux: false,
        isolation: Some(NodeIsolation {
            ready: true,
            reason: None,
            image: Some("v1".into()),
            emulated: false,
        }),
    });
    let write = env.cluster.update_status::<NodeSpec>(env.node, &status);
    write.await.unwrap();
    let net =
        json!({ "name": "t1", "spec": { "sdn": {}, "subnets": [{ "cidr": "10.10.0.0/24" }] } });
    ok(admin.post("/networks", net).await);
    let router = json!({ "name": "r1", "spec": { "interfaces": [{ "network": "t1" }] } });
    ok(admin.post("/routers", router).await);
    (env, admin)
}

fn ok((status, body): (StatusCode, Value)) -> Value {
    assert!(status.is_success(), "{status} {body}");
    body
}

fn refused((status, body): (StatusCode, Value), want: StatusCode, code: &str) -> String {
    assert_eq!(
        (status, body["code"].as_str()),
        (want, Some(code)),
        "{body}"
    );
    body["message"].as_str().unwrap().into()
}

/// 포트 `http`의 HTTP 리스너와 443의 TLS 리스너
fn listeners(http: u16, certificates: Value) -> Value {
    json!([
        { "protocol": "tcp", "port": http, "http": {}, "members": [{ "ip": "10.10.0.200", "port": 80 }] },
        { "protocol": "tcp", "port": 443, "tls": { "certificates": certificates },
          "members": [{ "ip": "10.10.0.200", "port": 80 }] },
    ])
}

fn front(certificates: Value) -> Value {
    json!({ "name": "front", "spec": { "network": "t1", "proxy": {}, "listeners": listeners(80, certificates) } })
}

async fn token(env: &Env, admin: &Client, privileges: &[&str], targets: Value) -> Client {
    let scope = json!({ "privileges": privileges, "targets": targets });
    scoped(env, admin, "t", scope).await
}

async fn scoped(env: &Env, admin: &Client, name: &str, scope: Value) -> Client {
    let made = admin.post("/tokens", json!({ "name": name, "scope": scope }));
    Client {
        base: env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(ok(made.await)["secret"].as_str().unwrap().into()),
    }
}

#[tokio::test]
async fn uploaded_certificates_are_redacted_renewed_and_kept_while_used() {
    let (env, admin) = start().await;
    let ca = TestCa::new("corp");
    let (chain, key) = ca.issue(&["a.example.com"]);
    let body = json!({ "name": "web", "spec": { "chain_pem": chain, "key_pem": key } });
    let post = || admin.post("/tls-certificates", body.clone());
    env.without_feature(LB_TLS).await;
    refused(post().await, StatusCode::CONFLICT, "cluster_upgrading");
    env.with_feature(LB_TLS).await;
    let made = ok(post().await);
    assert_eq!(made["names"], json!(["a.example.com"]));
    let id = made["id"].clone();
    for path in [
        "/tls-certificates",
        "/tls-certificates/web",
        "/history/tls-certificate/web",
        "/audit",
    ] {
        let seen = admin.get(path).await.1.to_string();
        assert!(!seen.contains("PRIVATE KEY"), "{path}: {seen}");
    }
    assert!(!made.to_string().contains("PRIVATE KEY"));

    let lb = ok(admin
        .post("/load-balancers", front(json!([{ "uploaded": id }])))
        .await);
    let view = ok(admin.get("/load-balancers/front?live=false").await);
    let cert = &view["certificates"][0];
    assert_eq!(
        (&cert["name"], &cert["state"]),
        (&json!("web"), &json!("ready"))
    );
    assert_eq!(
        (&cert["listener"], &cert["not_after"]),
        (&json!("tcp/443"), &made["not_after"])
    );

    // 갱신: 다른 짝은 거절하고, 맞는 짝은 같은 id로 바뀐다.
    let (chain, key) = ca.issue(&["a.example.com", "b.example.com"]);
    let (_, other) = ca.issue(&["a.example.com"]);
    let patch = |key: String| {
        let body = json!({ "chain_pem": chain, "key_pem": key });
        admin.patch("/tls-certificates/web", body, None)
    };
    let bad = "invalid_tls_certificate";
    refused(patch(other).await, StatusCode::BAD_REQUEST, bad);
    // 읽을 수 없는 중간 인증서와, 호스트 이름이 아닌 이름은 받지 않는다.
    let broken = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
    let (odd, odd_key) = ca.issue(&["a.example.com\nhttps://evil.test/"]);
    for (chain, key, why) in [
        (format!("{chain}{broken}"), key.clone(), "cannot parse"),
        (odd, odd_key, "not a host name"),
    ] {
        let body = json!({ "chain_pem": chain, "key_pem": key });
        let got = admin.patch("/tls-certificates/web", body, None).await;
        let said = refused(got, StatusCode::BAD_REQUEST, bad);
        assert!(said.contains(why), "{said}");
    }
    let renewed = ok(patch(key.clone()).await);
    assert_eq!(
        (&renewed["id"], renewed["names"][1].as_str()),
        (&id, Some("b.example.com"))
    );
    let stored = env.cluster.get_by_name::<TlsCertificateSpec>("web");
    assert_eq!(stored.unwrap().unwrap().spec.key_pem.expose(), key);

    let why = refused(
        admin.delete("/tls-certificates/web").await,
        StatusCode::CONFLICT,
        "certificate_in_use",
    );
    assert!(why.contains("front"), "{why}");
    let path = format!("/load-balancers/{}", lb["id"].as_str().unwrap());
    ok(admin.delete(&path).await);
    ok(admin.delete("/tls-certificates/web").await);
}

#[tokio::test]
async fn attaching_needs_the_right_on_each_new_certificate() {
    let (env, admin) = start().await;
    seed_account(&env.cluster, "le", "https://127.0.0.1:1/dir").await;
    let ca = TestCa::new("corp");
    let mut ids = Vec::new();
    for name in ["mine", "theirs"] {
        let (chain, key) = ca.issue(&["a.example.com"]);
        let body = json!({ "name": name, "spec": { "chain_pem": chain, "key_pem": key } });
        ids.push(ok(admin.post("/tls-certificates", body).await)["id"].clone());
    }
    let acme = |name: &str, extra: Value| {
        let mut c = json!({ "name": name, "account": "le", "names": ["a.example.com"],
            "scope": { "kind": "shared" }, "challenge": { "kind": "http01" }, "install": "load_balancer" });
        let c2 = c.as_object_mut().unwrap();
        c2.extend(extra.as_object().unwrap().clone());
        c
    };
    // 노드의 포트 80을 듣지 않아도 만들 수 있다(프록시가 답한다). 관리 화면의 인증서는 붙일 수 없다.
    let public = ok(admin.post("/certificates", acme("public", json!({}))).await)["id"].clone();
    let console = acme("console", json!({ "install": "none" }));
    refused(
        admin.post("/certificates", console).await,
        StatusCode::BAD_REQUEST,
        "http01_unavailable",
    );
    let mut spec: CertificateSpec = env.cluster.get_by_name("public").unwrap().unwrap().spec;
    spec.install = Default::default();
    let console = orbivisor_types::resource::Resource::new("console", spec);
    env.cluster.create(&console).await.unwrap();
    let bad = "invalid_load_balancer";
    let why = refused(
        admin
            .post("/load-balancers", front(json!([{ "acme": console.id }])))
            .await,
        StatusCode::BAD_REQUEST,
        bad,
    );
    assert!(why.contains("not for load balancers"), "{why}");

    let lb = ok(admin
        .post("/load-balancers", front(json!([{ "uploaded": ids[0] }])))
        .await);
    // 부하 분산기와 `mine`에만 `network.config`가 있는 사용자
    let targets = json!([
        { "type": "object", "kind": "load-balancer", "id": lb["id"] },
        { "type": "object", "kind": "tls-certificate", "id": ids[0] },
        { "type": "object", "kind": "network", "id": ok(admin.get("/networks/t1").await)["id"] },
    ]);
    let rights = ["system.read", "network.config", "network.assign"];
    let user = token(&env, &admin, &rights, targets).await;
    let patch = |who: &Client, port: u16, certs: Value| {
        let (who, body) = (who.clone(), json!({ "listeners": listeners(port, certs) }));
        async move { who.patch("/load-balancers/front", body, None).await }
    };
    let why = refused(
        patch(&user, 80, json!([{ "uploaded": ids[1] }])).await,
        StatusCode::BAD_REQUEST,
        bad,
    );
    assert!(
        why.contains("not found") && !why.contains("theirs"),
        "{why}"
    );
    // 울타리 토큰은 울타리 안의 부하 분산기라도 울타리 밖의 인증서를 새로 붙이지 못한다.
    let labels = std::collections::BTreeMap::from([("team".to_string(), "x".to_string())]);
    let found = env.cluster.get_by_name::<LoadBalancerSpec>("front");
    let found = found.unwrap().unwrap();
    let write = (env.cluster).update_spec(found.id, None, labels, &found.spec);
    write.await.unwrap();
    let scope =
        json!({ "privileges": rights, "targets": [{ "type": "root" }], "fence": { "team": "x" } });
    let fenced = scoped(&env, &admin, "fenced", scope).await;
    refused(
        patch(&fenced, 80, json!([{ "uploaded": ids[1] }])).await,
        StatusCode::FORBIDDEN,
        "fence_violation",
    );
    ok(patch(&fenced, 80, json!([{ "uploaded": ids[0] }])).await);

    let both = json!([{ "uploaded": ids[0] }, { "acme": public }]);
    let (status, _) = patch(&user, 80, both.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 관리자가 붙인 ACME 인증서는 그대로 둘 수 있고 이름은 보이지 않는다. HTTP-01이면 포트 80을 없앨 수 없다.
    ok(patch(&admin, 80, both.clone()).await);
    let mut more = both.clone();
    more.as_array_mut().unwrap().swap(0, 1);
    ok(patch(&user, 80, more).await);
    let why = refused(
        patch(&user, 8080, both.clone()).await,
        StatusCode::BAD_REQUEST,
        bad,
    );
    assert!(why.contains("port 80"), "{why}");
    let view = ok(user.get("/load-balancers/front?live=false").await);
    let of = |i: usize| view["certificates"][i].clone();
    assert_eq!(
        (of(0)["state"].as_str(), of(0).get("name")),
        (Some("waiting"), None)
    );
    assert_eq!(of(1)["name"], "mine");
    let docs = ok(user.get("/manifests?kinds=LoadBalancer").await)["documents"].clone();
    assert_eq!(
        docs[0]["spec"]["listeners"][1]["tls"]["certificates"],
        json!([{ "acme": public }, { "uploaded": "mine" }])
    );
    // 볼 수 없어 id로 나온 인증서도 그대로 다시 적용할 수 있다.
    let body = json!({ "documents": docs });
    let same = ok(user.post("/apply?dry_run=true", body).await);
    assert_eq!(same["summary"]["unchanged"], 1, "{same}");

    // 쓰는 동안 ACME 인증서를 지우거나 다른 용도로 돌리지 못한다.
    let used = "certificate_in_use";
    refused(
        admin.delete("/certificates/public").await,
        StatusCode::CONFLICT,
        used,
    );
    let api = json!({ "install": "none" });
    let turned = admin.patch("/certificates/public", api, None).await;
    let codes = [Some(used), Some("http01_unavailable")];
    assert!(codes.contains(&turned.1["code"].as_str()), "{}", turned.1);

    let cert = env.cluster.get_by_name::<CertificateSpec>("public");
    let cert = cert.unwrap().unwrap();
    let mut status = cert.status.clone();
    let issued = json!({ "serial": "1", "not_before": 0, "not_after": 99, "names": ["a.example.com"],
        "chain_pem": "C", "renew_at": 0, "key": "ecdsa-p256" });
    status.shared = Some(serde_json::from_value::<IssuedCert>(issued).unwrap());
    status.shared_key = Secret::new("K");
    let write = env
        .cluster
        .update_status::<CertificateSpec>(cert.id, &status);
    write.await.unwrap();
    let view = ok(admin.get("/load-balancers/front?live=false").await);
    let seen = &view["certificates"][0];
    assert_eq!(
        (&seen["state"], &seen["not_after"]),
        (&json!("ready"), &json!(99))
    );
}

#[tokio::test]
async fn manifests_name_the_certificates_and_keep_the_key() {
    let (env, admin) = start().await;
    let (chain, key) = TestCa::new("corp").issue(&["a.example.com"]);
    let doc = |kind: &str, name: &str, spec: Value| {
        json!({ "apiVersion": orbivisor_types::manifest::API_VERSION, "kind": kind,
            "metadata": { "name": name }, "spec": spec })
    };
    let docs = json!([
        doc(
            "LoadBalancer",
            "front",
            json!({ "network": "t1", "proxy": {},
            "listeners": listeners(80, json!([{ "uploaded": "web" }])) })
        ),
        // 사슬 앞의 설명 글과 개인 키는 저장하지 않고, 다시 적용해도 바뀜이 아니다.
        doc(
            "TlsCertificate",
            "web",
            json!({ "chain_pem": format!("{key}\nsubject=a\n{chain}"), "key_pem": key })
        ),
    ]);
    let plan = |docs: Value| {
        let (admin, body) = (
            admin.clone(),
            json!({ "documents": docs, "apply_set": "s" }),
        );
        async move { ok(admin.post("/apply?dry_run=true", body).await) }
    };
    let body = json!({ "documents": docs, "apply_set": "s" });
    let task = ok(admin.post("/apply", body).await)["task"].clone();
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let set = ok(admin.get("/apply-sets/s").await);
    assert!(set.to_string().contains("BEGIN CERTIFICATE"), "{set}");
    assert!(
        !format!("{task}{set}").contains("PRIVATE KEY"),
        "{task}{set}"
    );
    let stored = env.cluster.get_by_name::<TlsCertificateSpec>("web");
    let stored = stored.unwrap().unwrap();
    let lb = ok(admin.get("/load-balancers/front?live=false").await);
    let used = &lb["spec"]["listeners"][1]["tls"]["certificates"][0]["uploaded"];
    assert_eq!(used, &json!(stored.id));
    let same = plan(docs).await;
    assert_eq!(same["summary"]["unchanged"], 2, "{same}");

    let kinds = "/manifests?apply_set=s&kinds=LoadBalancer,TlsCertificate";
    let exported = ok(admin.get(kinds).await);
    assert!(!exported.to_string().contains("PRIVATE KEY"), "{exported}");
    let docs = exported["documents"].clone();
    let lb = docs
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == "LoadBalancer");
    let named = &lb.unwrap()["spec"]["listeners"][1]["tls"]["certificates"][0];
    assert_eq!(named, &json!({ "uploaded": "web" }));
    let same = plan(docs).await;
    assert_eq!(same["summary"]["unchanged"], 2, "{same}");
}

/// S3 게이트웨이(계획 195)가 쓰는 인증서는 지우거나 다른 용도로 돌리지 못한다. 쓰지 않게 되면 지울 수 있다.
#[tokio::test]
async fn a_certificate_in_use_by_s3_cannot_be_deleted() {
    let env = Env::start().await;
    let admin = env.admin().await;
    seed_account(&env.cluster, "le", "https://127.0.0.1:1/dir").await;
    let (chain, key) = TestCa::new("corp").issue(&["s3.example.com"]);
    let body = json!({ "name": "web", "spec": { "chain_pem": chain, "key_pem": key } });
    let uploaded = ok(admin.post("/tls-certificates", body).await)["id"].clone();
    let dns = json!({ "name": "cf", "provider": { "kind": "cloudflare", "api_token": "t" }, "zones": ["example.com"] });
    ok(admin.post("/acme-dns", dns).await);
    let body = json!({ "name": "s3", "account": "le", "names": ["s3.example.com"], "install": "s3",
        "scope": { "kind": "shared" }, "challenge": { "kind": "dns01", "dns": "cf" } });
    let acme = ok(admin.post("/certificates", body).await)["id"].clone();
    let id = |v: &Value| v.as_str().unwrap().parse().unwrap();

    let s3 = |certificate| CephSpec {
        fsid: uuid::Uuid::now_v7(),
        public_network: "10.0.0.0/24".parse().unwrap(),
        cluster_network: None,
        keys: CephKeys::default(),
        s3: Some(CephS3 {
            host: "s3.example.com".into(),
            addresses: vec!["10.0.0.50/24".into()],
            port: 443,
            certificate: Some(certificate),
        }),
    };
    let ceph = Resource::new(CEPH_NAME, s3(LbCertRef::Uploaded(id(&uploaded))));
    env.cluster.create(&ceph).await.unwrap();
    let used = "certificate_in_use";
    let gone = admin.delete("/tls-certificates/web").await;
    let why = refused(gone, StatusCode::CONFLICT, used);
    assert!(why.contains("the S3 gateway"), "{why}");

    let next = s3(LbCertRef::Acme(id(&acme)));
    let write = (env.cluster).update_spec(ceph.id, None, Default::default(), &next);
    write.await.unwrap();
    ok(admin.delete("/tls-certificates/web").await);
    refused(
        admin.delete("/certificates/s3").await,
        StatusCode::CONFLICT,
        used,
    );
    let patch = |body: Value| admin.patch("/certificates/s3", body, None);
    for install in ["none", "load_balancer"] {
        let turned = patch(json!({ "install": install })).await;
        refused(turned, StatusCode::CONFLICT, used);
    }
    ok(patch(json!({ "profile": "shortlived" })).await);

    env.cluster.delete::<CephSpec>(ceph.id, None).await.unwrap();
    ok(patch(json!({ "install": "none" })).await);
    ok(admin.delete("/certificates/s3").await);
}
