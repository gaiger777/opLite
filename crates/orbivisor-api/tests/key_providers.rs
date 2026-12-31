//! 키 공급자 API(계획 103-1): builtin 만들기·복구 키 한 번·기능 게이트·권한·기본 하나·KEK 회전(감싼 DEK 다시 감싸기)·복원·
//! 쓰는 볼륨이 있으면 지우기 거절·보기/watch/이력에서 비밀 빼기. kmip(103-4): 시험 안의 가짜 KMIP 서버(TLS + 클라이언트
//! 인증서, TTLV Create/Activate/Get)로 만들기·메모리에만 둔 KEK·회전·닿지 않는 KMS.

mod common;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use common::{Env, FakeStorage};
use orbivisor_store::crypto::MasterKey;
use orbivisor_types::disk_key::{Dek, Kek, Purpose};
use orbivisor_types::node::DISK_ENCRYPTION;
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::VolumeSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn start() -> Env {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    env
}

fn builtin(name: &str) -> Value {
    json!({ "name": name, "kind": { "builtin": {} } })
}

#[tokio::test]
async fn create_returns_the_recovery_key_once_and_writes_the_kek_locally() {
    let env = start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/key-providers", builtin("main")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let recovery = body["recovery_key"].as_str().unwrap().to_string();
    assert!(recovery.starts_with("OPK1-"), "{body}");
    let kek_id = body["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    // 첫 공급자는 기본이다.
    assert_eq!(body["provider"]["spec"]["default"], true, "{body}");
    // 복구 키는 KEK 그 자체다 — 이 노드 키 디렉터리에 그 KEK가 있다(Raft에는 없음).
    let kek = Kek::from_bytes(*MasterKey::from_recovery_key(&recovery).unwrap().as_bytes());
    assert_eq!(kek.id(), kek_id);
    assert_eq!(env.state.keys.get(&kek_id), Some(kek.clone()));
    assert!(env.dir.path().join(format!("keys/{kek_id}.key")).is_file());

    // 보기·목록·이력에는 복구 키도 KEK도 없다.
    let hex: String = kek.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    for path in [
        "/key-providers",
        "/key-providers/main",
        "/history/key-provider/main",
    ] {
        let (status, v) = admin.get(path).await;
        assert_eq!(status, StatusCode::OK, "{path}: {v}");
        let text = v.to_string();
        assert!(
            path.starts_with("/history") || text.contains(&kek_id),
            "{path}: {text}"
        );
        assert!(
            !text.contains(&recovery) && !text.contains(&hex),
            "{path}: {text}"
        );
    }
    let (_, list) = admin.get("/key-providers").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");

    // 노드 키 맞추기가 상태 `crypto.ready_keks`를 쓴다.
    orbivisor_api::key_ring::sync_once(&env.state).await;
    let (_, node) = admin.get(&format!("/nodes/{}", env.node)).await;
    assert_eq!(
        node["status"]["crypto"]["ready_keks"],
        json!([kek_id]),
        "{node}"
    );
}

#[tokio::test]
async fn names_are_checked() {
    let env = start().await;
    let admin = env.admin().await;
    let (status, _) = admin.post("/key-providers", builtin("Bad_Name")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn mixed_versions_and_non_admins_are_refused() {
    let env = start().await;
    let viewer = env.user("v", "viewer").await;
    let (status, body) = viewer.post("/key-providers", builtin("main")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // 읽기는 cluster.read면 된다.
    let (status, body) = viewer.get("/key-providers").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    env.without_feature(DISK_ENCRYPTION).await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/key-providers", builtin("main")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
}

#[tokio::test]
async fn exactly_one_default() {
    let env = start().await;
    let admin = env.admin().await;
    admin.post("/key-providers", builtin("a")).await;
    let (status, b) = admin.post("/key-providers", builtin("b")).await;
    assert_eq!(status, StatusCode::CREATED, "{b}");
    assert_eq!(b["provider"]["spec"]["default"], Value::Null, "{b}");
    let default = |list: &Value| -> Vec<String> {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["spec"]["default"] == true)
            .map(|p| p["name"].as_str().unwrap().to_string())
            .collect()
    };
    let (status, body) = admin
        .put("/key-providers/b", json!({ "default": true }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, list) = admin.get("/key-providers").await;
    assert_eq!(default(&list), vec!["b"], "{list}");
    // 기본을 거짓으로 할 수는 없다 — 다른 것을 기본으로.
    let (status, body) = admin
        .put("/key-providers/b", json!({ "default": false }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // 기본은 다른 공급자가 있는 동안 지우지 못한다.
    let (status, body) = admin.delete("/key-providers/b").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "key_provider_default", "{body}");
    let (status, body) = admin.delete("/key-providers/a").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = admin.delete("/key-providers/b").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// 암호화 볼륨 기록을 Raft에 바로 둔다(볼륨 만들기 길은 103-3).
async fn encrypted_volume(
    env: &Env,
    provider: &str,
    kek_id: &str,
    dek: &Dek,
) -> Resource<VolumeSpec, orbivisor_types::storage::VolumeStatus> {
    let kek = env.state.keys.get(kek_id).unwrap();
    let mut v: Resource<VolumeSpec, _> = Resource::new(
        "secret-disk",
        VolumeSpec {
            shared: false,
            pool: "local".into(),
            size_bytes: 1 << 20,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            encryption: None,
            replica_of: None,
        },
    );
    v.spec.encryption = Some(kek.wrap(provider, dek, v.id, Purpose::Disk));
    v.revision = env.cluster.create(&v).await.unwrap();
    v
}

#[tokio::test]
async fn rotate_rewraps_volume_keys_and_delete_waits_for_users() {
    let env = start().await;
    let admin = env.admin().await;
    let (_, created) = admin.post("/key-providers", builtin("main")).await;
    let old_id = created["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    let dek = Dek::generate();
    let vol = encrypted_volume(&env, "main", &old_id, &dek).await;
    let wrapped = vol.spec.encryption.as_ref().unwrap().wrapped.clone();

    // 볼륨 보기·이력에는 감싼 DEK가 없다(공급자·KEK id만).
    let (_, view) = admin.get("/volumes/secret-disk").await;
    assert_eq!(
        view["spec"]["encryption"],
        json!({ "provider": "main", "kek_id": old_id }),
        "{view}"
    );
    let (_, list) = admin.get("/volumes").await;
    assert!(!list.to_string().contains(&wrapped), "{list}");

    // 쓰는 볼륨이 있으면 지우지 못한다.
    let (status, body) = admin.delete("/key-providers/main").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "key_provider_in_use", "{body}");
    assert_eq!(
        body["details"]["users"],
        json!(["volume/secret-disk"]),
        "{body}"
    );

    let (status, rotated) = admin.post("/key-providers/main/rotate", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert_eq!(rotated["rewrapped"], 1, "{rotated}");
    let new_id = rotated["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new_id, old_id);
    let new_recovery = rotated["recovery_key"].as_str().unwrap();
    assert_ne!(new_recovery, created["recovery_key"].as_str().unwrap());
    // 볼륨의 DEK는 새 KEK로 감싸였고 같은 DEK로 풀린다. 옛 키 파일은 남는다.
    let stored = env
        .cluster
        .get::<VolumeSpec>(vol.id)
        .unwrap()
        .unwrap()
        .spec
        .encryption
        .unwrap();
    assert_eq!(stored.kek_id, new_id);
    let new_kek = env.state.keys.get(&new_id).unwrap();
    assert_eq!(new_kek.unwrap(&stored, vol.id, Purpose::Disk).unwrap(), dek);
    assert!(env.state.keys.get(&old_id).is_some());
    let (_, history) = admin.get(&format!("/history/volume/{}", vol.id)).await;
    assert!(!history.to_string().contains(&stored.wrapped), "{history}");

    // 복원: 지금 KEK의 복구 키만 받는다.
    let (status, body) = admin
        .post(
            "/key-providers/restore",
            json!({ "name": "main", "recovery_key": created["recovery_key"] }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "recovery_key_mismatch", "{body}");
    let (status, body) = admin
        .post(
            "/key-providers/restore",
            json!({ "name": "main", "recovery_key": "OPK1-AAAA" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn restore_rewrites_a_lost_key_file() {
    let env = start().await;
    let admin = env.admin().await;
    let (_, created) = admin.post("/key-providers", builtin("main")).await;
    let kek_id = created["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    // 노드를 다시 설치한 것처럼: 키 디렉터리를 비우고 새 고리로 다시 읽는다.
    let dir = env.dir.path().join("keys");
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(orbivisor_api::KeyRing::open(&dir).get(&kek_id).is_none());
    let (status, body) = admin
        .post(
            "/key-providers/restore",
            json!({ "name": "main", "recovery_key": created["recovery_key"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["kek_id"], kek_id.as_str(), "{body}");
    assert_eq!(
        orbivisor_api::KeyRing::open(&dir)
            .get(&kek_id)
            .map(|k| k.id()),
        Some(kek_id)
    );
}

// ---- kmip(계획 103-4) ----

/// 시험 안의 가짜 KMIP 서버: 클라이언트 인증서를 요구하는 TLS 위에서 Create(AES-256만)·Activate·Get(활성 키만)에 답한다.
mod fake_kms {
    use super::*;
    use orbivisor_api::kmip::ttlv::{Item, tag};
    use orbivisor_api::kmip::{operation, read_message};
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer};
    use tokio::io::AsyncWriteExt;

    pub struct Key {
        pub bytes: [u8; 32],
        pub name: String,
        pub active: bool,
    }

    #[derive(Default)]
    pub struct Kms {
        pub keys: BTreeMap<String, Key>,
        /// (동작, 사용자 이름)
        pub requests: Vec<(u32, Option<String>)>,
    }

    pub struct FakeKms {
        pub addr: SocketAddr,
        pub ca_pem: String,
        pub client_cert_pem: String,
        pub client_key_pem: String,
        pub kms: Arc<Mutex<Kms>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for FakeKms {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    fn issue(issuer: &rcgen::Issuer<'static, rcgen::KeyPair>, sans: &[&str]) -> (String, String) {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params =
            rcgen::CertificateParams::new(sans.iter().map(|s| s.to_string()).collect::<Vec<_>>())
                .unwrap();
        params.extended_key_usages = vec![
            rcgen::ExtendedKeyUsagePurpose::ServerAuth,
            rcgen::ExtendedKeyUsagePurpose::ClientAuth,
        ];
        let cert = params.signed_by(&key, issuer).unwrap();
        (cert.pem(), key.serialize_pem())
    }

    impl FakeKms {
        pub async fn start() -> FakeKms {
            let ca_key = rcgen::KeyPair::generate().unwrap();
            let mut params = rcgen::CertificateParams::default();
            params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            params
                .distinguished_name
                .push(rcgen::DnType::CommonName, "test KMS CA");
            let ca_pem = params.self_signed(&ca_key).unwrap().pem();
            let issuer = rcgen::Issuer::new(params, ca_key);
            let (server_cert, server_key) = issue(&issuer, &["127.0.0.1"]);
            let (client_cert_pem, client_key_pem) = issue(&issuer, &["orbivisor"]);

            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let mut roots = rustls::RootCertStore::empty();
            roots
                .add(CertificateDer::from_pem_slice(ca_pem.as_bytes()).unwrap())
                .unwrap();
            let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots),
                provider.clone(),
            )
            .build()
            .unwrap();
            let config = rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_client_cert_verifier(verifier)
                .with_single_cert(
                    vec![CertificateDer::from_pem_slice(server_cert.as_bytes()).unwrap()],
                    PrivateKeyDer::from_pem_slice(server_key.as_bytes()).unwrap(),
                )
                .unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let kms = Arc::new(Mutex::new(Kms::default()));
            let shared = kms.clone();
            let task = tokio::spawn(async move {
                loop {
                    let Ok((tcp, _)) = listener.accept().await else {
                        return;
                    };
                    let acceptor = acceptor.clone();
                    let kms = shared.clone();
                    tokio::spawn(async move {
                        let Ok(mut tls) = acceptor.accept(tcp).await else {
                            return;
                        };
                        while let Ok(msg) = read_message(&mut tls).await {
                            let reply = answer(&kms, &Item::decode(&msg).unwrap());
                            if tls.write_all(&reply.encode()).await.is_err() {
                                return;
                            }
                        }
                    });
                }
            });
            FakeKms {
                addr,
                ca_pem,
                client_cert_pem,
                client_key_pem,
                kms,
                task,
            }
        }

        /// 공급자 `kind`(주소 `addresses`)
        pub fn kind(&self, addresses: &[String]) -> Value {
            serde_json::json!({ "kmip": {
                "addresses": addresses, "ca_pem": self.ca_pem,
                "client_cert_pem": self.client_cert_pem, "client_key": self.client_key_pem,
                "username": "orbivisor" } })
        }

        /// 활성 키를 하나 넣어 둔다.
        pub fn preload(&self, uid: &str, bytes: [u8; 32]) {
            self.kms.lock().unwrap().keys.insert(
                uid.into(),
                Key {
                    bytes,
                    name: "preloaded".into(),
                    active: true,
                },
            );
        }
    }

    fn attribute<'a>(template: &'a Item, name: &str) -> Option<&'a Item> {
        template.children().iter().find_map(|a| {
            (a.child(tag::ATTRIBUTE_NAME)?.as_text()? == name)
                .then(|| a.child(tag::ATTRIBUTE_VALUE))
                .flatten()
        })
    }

    fn answer(kms: &Mutex<Kms>, msg: &Item) -> Item {
        let batch = msg.child(tag::BATCH_ITEM).unwrap();
        let op = batch.child(tag::OPERATION).unwrap().as_enum().unwrap();
        let payload = batch.child(tag::REQUEST_PAYLOAD).unwrap();
        let user = msg
            .child(tag::REQUEST_HEADER)
            .and_then(|h| h.child(tag::AUTHENTICATION))
            .and_then(|a| a.child(tag::CREDENTIAL))
            .and_then(|c| c.child(tag::CREDENTIAL_VALUE))
            .and_then(|v| v.child(tag::USERNAME))
            .and_then(Item::as_text)
            .map(str::to_string);
        let mut kms = kms.lock().unwrap();
        kms.requests.push((op, user));
        let uid = payload
            .child(tag::UNIQUE_IDENTIFIER)
            .and_then(Item::as_text)
            .map(str::to_string);
        let result = match op {
            operation::CREATE => {
                let t = payload.child(tag::TEMPLATE_ATTRIBUTE).unwrap();
                let aes = attribute(t, "Cryptographic Algorithm")
                    .is_some_and(|v| v.value == orbivisor_api::kmip::ttlv::Value::Enumeration(3));
                let bits = attribute(t, "Cryptographic Length")
                    .is_some_and(|v| v.value == orbivisor_api::kmip::ttlv::Value::Integer(256));
                let name = attribute(t, "Name")
                    .and_then(|n| n.child(tag::NAME_VALUE))
                    .and_then(Item::as_text)
                    .unwrap_or_default()
                    .to_string();
                if aes && bits {
                    let uid = format!("uid-{}", kms.keys.len() + 1);
                    let bytes = *orbivisor_types::disk_key::Kek::generate().as_bytes();
                    kms.keys.insert(
                        uid.clone(),
                        Key {
                            bytes,
                            name,
                            active: false,
                        },
                    );
                    Ok(vec![
                        Item::enumeration(tag::OBJECT_TYPE, 2),
                        Item::text(tag::UNIQUE_IDENTIFIER, uid),
                    ])
                } else {
                    Err((0x07, "only AES-256"))
                }
            }
            operation::ACTIVATE => match uid.as_ref().and_then(|u| kms.keys.get_mut(u)) {
                Some(k) => {
                    k.active = true;
                    Ok(vec![Item::text(tag::UNIQUE_IDENTIFIER, uid.unwrap())])
                }
                None => Err((0x01, "no such object")),
            },
            operation::GET => match uid.as_ref().and_then(|u| kms.keys.get(u)) {
                Some(k) if k.active => Ok(vec![
                    Item::enumeration(tag::OBJECT_TYPE, 2),
                    Item::text(tag::UNIQUE_IDENTIFIER, uid.unwrap()),
                    Item::structure(
                        tag::SYMMETRIC_KEY,
                        vec![Item::structure(
                            tag::KEY_BLOCK,
                            vec![
                                Item::enumeration(tag::KEY_FORMAT_TYPE, 1),
                                Item::structure(
                                    tag::KEY_VALUE,
                                    vec![Item::bytes(tag::KEY_MATERIAL, k.bytes)],
                                ),
                                Item::enumeration(tag::CRYPTOGRAPHIC_ALGORITHM, 3),
                                Item::integer(tag::CRYPTOGRAPHIC_LENGTH, 256),
                            ],
                        )],
                    ),
                ]),
                Some(_) => Err((0x0B, "the key is not active")),
                None => Err((0x01, "no such object")),
            },
            _ => Err((0x05, "unsupported")),
        };
        let mut item = vec![Item::enumeration(tag::OPERATION, op)];
        match result {
            Ok(payload) => {
                item.push(Item::enumeration(tag::RESULT_STATUS, 0));
                item.push(Item::structure(tag::RESPONSE_PAYLOAD, payload));
            }
            Err((reason, message)) => {
                item.push(Item::enumeration(tag::RESULT_STATUS, 1));
                item.push(Item::enumeration(tag::RESULT_REASON, reason));
                item.push(Item::text(tag::RESULT_MESSAGE, message));
            }
        }
        Item::structure(
            tag::RESPONSE_MESSAGE,
            vec![
                Item::structure(
                    tag::RESPONSE_HEADER,
                    vec![
                        Item::structure(
                            tag::PROTOCOL_VERSION,
                            vec![
                                Item::integer(tag::PROTOCOL_VERSION_MAJOR, 1),
                                Item::integer(tag::PROTOCOL_VERSION_MINOR, 4),
                            ],
                        ),
                        Item::new(
                            tag::TIME_STAMP,
                            orbivisor_api::kmip::ttlv::Value::DateTime(1_765_000_000),
                        ),
                        Item::integer(tag::BATCH_COUNT, 1),
                    ],
                ),
                Item::structure(tag::BATCH_ITEM, item),
            ],
        )
    }
}

use fake_kms::FakeKms;

/// 닫힌 포트(연결 거절)
async fn closed_address() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    drop(l);
    addr.to_string()
}

fn node_crypto(node: &Value) -> Value {
    node["status"]["crypto"].clone()
}

/// kmip 공급자: 앞 주소가 닫혀 있으면 다음 주소로, KMS에 AES-256 키를 만들어 활성화하고 받아 `kek_id`(지문)·KMIP 고유
/// 식별자를 공급자에 둔다. KEK는 노드 메모리에만 있다(키 디렉터리에 파일 없음). 복구 키는 없고 복원은 400이다. 회전은 KMS에
/// 새 키를 만들고 감싼 DEK를 다시 감싸며 옛 KMIP 키를 목록에 남긴다.
#[tokio::test]
async fn kmip_provider_keeps_the_kek_in_memory_and_rotates() {
    let env = start().await;
    let admin = env.admin().await;
    let kms = FakeKms::start().await;
    let addresses = [closed_address().await, kms.addr.to_string()];
    let (status, body) = admin
        .post(
            "/key-providers",
            json!({ "name": "kms", "kind": kms.kind(&addresses) }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body.get("recovery_key").is_none(), "{body}");
    let kek_id = body["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (bytes, name) = {
        let k = kms.kms.lock().unwrap();
        let key = &k.keys["uid-1"];
        assert!(key.active);
        let ops: Vec<u32> = k.requests.iter().map(|(op, _)| *op).collect();
        assert_eq!(ops, [0x01, 0x12, 0x0A]);
        assert!(
            k.requests
                .iter()
                .all(|(_, u)| u.as_deref() == Some("orbivisor"))
        );
        (key.bytes, key.name.clone())
    };
    assert_eq!(Kek::from_bytes(bytes).id(), kek_id);
    assert!(
        name.starts_with("orbivisor-") && name.ends_with("-kms-1"),
        "{name}"
    );
    let kmip = &body["provider"]["spec"]["kind"]["kmip"];
    assert_eq!(
        kmip["keys"],
        json!([{ "kek_id": kek_id, "key_id": "uid-1" }]),
        "{body}"
    );
    // 보기에는 클라이언트 키가 없다.
    assert!(kmip.get("client_key").is_none(), "{body}");
    let (_, view) = admin.get("/key-providers/kms").await;
    assert!(!view.to_string().contains("PRIVATE KEY"), "{view}");
    // KEK는 메모리에만 있다.
    assert_eq!(env.state.keys.get(&kek_id), Some(Kek::from_bytes(bytes)));
    assert!(!env.dir.path().join(format!("keys/{kek_id}.key")).exists());
    orbivisor_api::key_ring::sync_once(&env.state).await;
    let (_, node) = admin.get(&format!("/nodes/{}", env.node)).await;
    assert_eq!(
        node_crypto(&node),
        json!({ "ready_keks": [kek_id] }),
        "{node}"
    );

    // 복원은 builtin만
    let (status, body) = admin
        .post(
            "/key-providers/restore",
            json!({ "name": "kms", "recovery_key": "OPK1-AAAA" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 회전: 감싼 DEK가 새 KMIP 키로
    let dek = Dek::generate();
    let vol = encrypted_volume(&env, "kms", &kek_id, &dek).await;
    let (status, rotated) = admin.post("/key-providers/kms/rotate", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert_eq!(rotated["rewrapped"], 1, "{rotated}");
    assert!(rotated.get("recovery_key").is_none(), "{rotated}");
    let new_id = rotated["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new_id, kek_id);
    assert_eq!(
        rotated["provider"]["spec"]["kind"]["kmip"]["keys"],
        json!([{ "kek_id": kek_id, "key_id": "uid-1" }, { "kek_id": new_id, "key_id": "uid-2" }]),
        "{rotated}"
    );
    let stored = env
        .cluster
        .get::<VolumeSpec>(vol.id)
        .unwrap()
        .unwrap()
        .spec
        .encryption
        .unwrap();
    assert_eq!(stored.kek_id, new_id);
    let new_kek = env.state.keys.get(&new_id).unwrap();
    assert_eq!(new_kek.unwrap(&stored, vol.id, Purpose::Disk).unwrap(), dek);
    assert_eq!(
        new_kek.as_bytes(),
        &kms.kms.lock().unwrap().keys["uid-2"].bytes
    );
    assert!(std::fs::read_dir(env.dir.path().join("keys")).map_or(true, |d| d.count() == 0));

    // 같은 이름은 KMS에 묻기 전에 거절
    let before = kms.kms.lock().unwrap().requests.len();
    let (status, body) = admin
        .post(
            "/key-providers",
            json!({ "name": "kms", "kind": kms.kind(&addresses) }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(kms.kms.lock().unwrap().requests.len(), before);
}

/// 노드 키 맞추기: 메모리에 없는 kmip KEK를 KMS에서 `Get`해 메모리에만 둔다(노드를 다시 켠 것과 같음). KMS가 거절하거나
/// 닿지 않으면 `crypto.provider_errors`에 공급자와 까닭을 적고, 다시 묻기를 미룬 동안에도 오류는 남는다.
#[tokio::test]
async fn keeper_gets_kmip_keys_and_reports_provider_errors() {
    let env = start().await;
    let admin = env.admin().await;
    let kms = FakeKms::start().await;
    let kek = Kek::generate();
    kms.preload("pre-1", *kek.as_bytes());
    let provider = |name: &str, addresses: Vec<String>, key_id: &str, kek_id: &str| {
        let mut kind = kms.kind(&addresses);
        kind["kmip"]["keys"] = json!([{ "kek_id": kek_id, "key_id": key_id }]);
        let spec: orbivisor_types::key_provider::KeyProviderSpec =
            serde_json::from_value(json!({ "kind": kind, "kek_id": kek_id })).unwrap();
        Resource::new(name, spec)
    };
    env.cluster
        .create(&provider(
            "good",
            vec![kms.addr.to_string()],
            "pre-1",
            &kek.id(),
        ))
        .await
        .unwrap();
    env.cluster
        .create(&provider(
            "gone",
            vec![kms.addr.to_string()],
            "missing",
            "kek-0",
        ))
        .await
        .unwrap();
    let closed = closed_address().await;
    env.cluster
        .create(&provider("down", vec![closed.clone()], "pre-1", "kek-1"))
        .await
        .unwrap();
    orbivisor_api::key_ring::sync_once(&env.state).await;
    assert_eq!(env.state.keys.get(&kek.id()), Some(kek.clone()));
    assert!(
        !env.dir
            .path()
            .join(format!("keys/{}.key", kek.id()))
            .exists()
    );
    let (_, node) = admin.get(&format!("/nodes/{}", env.node)).await;
    let crypto = node_crypto(&node);
    assert_eq!(crypto["ready_keks"], json!([kek.id()]), "{node}");
    let errors = crypto["provider_errors"].as_array().unwrap();
    let error = |p: &str| {
        errors
            .iter()
            .find(|e| e["provider"] == p)
            .map(|e| e["error"].as_str().unwrap().to_string())
            .unwrap_or_default()
    };
    assert_eq!(errors.len(), 2, "{crypto}");
    assert!(error("gone").contains("Item Not Found"), "{crypto}");
    assert!(
        error("down").contains("cannot reach the KMS") && error("down").contains(&closed),
        "{crypto}"
    );
    // 바로 다시 맞춰도(KMS에 묻지 않음) 오류는 남는다.
    let asked = kms.kms.lock().unwrap().requests.len();
    orbivisor_api::key_ring::sync_once(&env.state).await;
    assert_eq!(kms.kms.lock().unwrap().requests.len(), asked);
    let (_, node) = admin.get(&format!("/nodes/{}", env.node)).await;
    assert_eq!(node_crypto(&node), crypto, "{node}");
}

/// 만들기에서 KMS에 닿지 않으면 502 `kms_unreachable`(주소마다 까닭), 틀린 PEM·서버가 채우는 칸은 400이다.
#[tokio::test]
async fn kmip_create_reports_unreachable_and_bad_settings() {
    let env = start().await;
    let admin = env.admin().await;
    let kms = FakeKms::start().await;
    let closed = closed_address().await;
    let (status, body) = admin
        .post(
            "/key-providers",
            json!({ "name": "kms", "kind": kms.kind(std::slice::from_ref(&closed)) }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["code"], "kms_unreachable", "{body}");
    let message = body["message"].as_str().unwrap();
    assert!(
        message.contains("cannot reach the KMS") && message.contains(&closed),
        "{body}"
    );
    let (_, list) = admin.get("/key-providers").await;
    assert_eq!(list["items"], json!([]), "{list}");

    let mut bad = kms.kind(&[kms.addr.to_string()]);
    bad["kmip"]["ca_pem"] = json!("not a pem");
    let (status, body) = admin
        .post("/key-providers", json!({ "name": "kms", "kind": bad }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("ca_pem"),
        "{body}"
    );

    let mut preset = kms.kind(&[kms.addr.to_string()]);
    preset["kmip"]["keys"] = json!([{ "kek_id": "kek-1", "key_id": "x" }]);
    let (status, body) = admin
        .post("/key-providers", json!({ "name": "kms", "kind": preset }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 다른 CA가 서명한 서버는 믿지 않는다.
    let other = FakeKms::start().await;
    let wrong_ca = kms.kind(&[other.addr.to_string()]);
    let (status, body) = admin
        .post("/key-providers", json!({ "name": "kms", "kind": wrong_ca }))
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert!(other.kms.lock().unwrap().requests.is_empty());
}
