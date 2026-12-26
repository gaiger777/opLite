//! 저장된 비밀 잠그기(계획 172): 로그·상태에 평문이 없고, 키가 없는 노드가 비밀을 지우지 못한다.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::node;
use orbivisor_cluster::memnet::MemRouter;
use orbivisor_cluster::{Cluster, ClusterConfig, ClusterError, DB_FILE, OrbNode};
use orbivisor_types::acme::{CertificateSpec, CertificateStatus};
use orbivisor_types::ca::SharedKey;
use orbivisor_types::cluster::{ClusterInfo, ClusterSpec, SecretKeys};
use orbivisor_types::disk_key::{Kek, KekLookup};
use orbivisor_types::history::HistoryOp;
use orbivisor_types::node::{FEATURES, Node, NodeSpec};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::{Kind, Resource};
use serde_json::json;

const MARK: &str = "MARK-stored-secret";

#[derive(Default)]
struct Keys(Mutex<Vec<Kek>>);

impl KekLookup for Keys {
    fn kek(&self, id: &str) -> Option<Kek> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find(|k| k.id() == id)
            .cloned()
    }
}

struct One {
    cluster: Cluster,
    keys: Arc<Keys>,
    dir: tempfile::TempDir,
}

/// 모든 기능을 알리는 노드 하나의 클러스터
async fn one() -> One {
    let dir = tempfile::TempDir::new().unwrap();
    let router = MemRouter::default();
    let keys = Arc::new(Keys::default());
    let cluster = Cluster::open(
        ClusterConfig::new(node(1), dir.path()),
        router.network(node(1)),
    )
    .await
    .unwrap()
    .with_secret_keys(keys.clone());
    router.register(node(1), &cluster);
    cluster
        .initialize(BTreeMap::from([(node(1), OrbNode::single("node-1"))]))
        .await
        .unwrap();
    let mut n: Node = Resource::new(
        "n1",
        serde_json::from_value::<NodeSpec>(json!({ "address": "10.0.0.1:8007" })).unwrap(),
    );
    n.id = node(1).0;
    n.status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    cluster.create(&n).await.unwrap();
    One { cluster, keys, dir }
}

impl One {
    async fn turn_on(&self) -> ClusterInfo {
        let key = Kek::generate();
        self.keys.0.lock().unwrap().push(key.clone());
        let info: ClusterInfo = Resource::new(
            "c",
            ClusterSpec {
                ca_cert_pem: "CERT".into(),
                shared_key: Some(SharedKey::new(MARK)),
                secrets: Some(SecretKeys {
                    current: Some(key.id()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        self.cluster.create(&info).await.unwrap();
        info
    }

    fn token(&self, id: uuid::Uuid) -> String {
        self.cluster
            .get::<RemoteSpec>(id)
            .unwrap()
            .unwrap()
            .spec
            .token
    }
}

fn remote(token: &str) -> Resource<RemoteSpec, orbivisor_types::remote::RemoteStatus> {
    Resource::new(
        "r",
        RemoteSpec {
            url: "https://r".into(),
            ca_fingerprint: "sha256:00".into(),
            next_ca_fingerprint: None,
            token: token.into(),
            ca_pem: "PEM".into(),
            cluster_identity: None,
        },
    )
}

/// 로그와 상태가 함께 든 저장소 파일에 평문이 없다. 켜지 않은 클러스터에는 있다(이 시험이 볼 줄 아는지).
#[tokio::test]
async fn the_store_file_has_no_plain_secret() {
    for on in [false, true] {
        let one = one().await;
        if on {
            let info = one.turn_on().await;
            let read = one.cluster.get::<ClusterSpec>(info.id).unwrap().unwrap();
            assert_eq!(read.spec.shared_secret(), Some(MARK.as_bytes()));
        }
        let r = remote(MARK);
        one.cluster.create(&r).await.unwrap();
        let cert = Resource::new(
            "web",
            serde_json::from_value::<CertificateSpec>(
                json!({ "account": "a", "names": ["a.example"], "challenge": { "kind": "http01" } }),
            )
            .unwrap(),
        );
        one.cluster.create(&cert).await.unwrap();
        let status = CertificateStatus {
            shared_key: MARK.to_string().into(),
            ..Default::default()
        };
        one.cluster
            .update_status::<CertificateSpec>(cert.id, &status)
            .await
            .unwrap();
        assert_eq!(one.token(r.id), MARK);
        let read = one
            .cluster
            .get::<CertificateSpec>(cert.id)
            .unwrap()
            .unwrap();
        assert_eq!(read.status.shared_key.expose(), MARK);
        one.cluster.shutdown().await.unwrap();
        let bytes = std::fs::read(one.dir.path().join(DB_FILE)).unwrap();
        let found = bytes.windows(MARK.len()).any(|w| w == MARK.as_bytes());
        assert_eq!(found, !on);
    }
}

#[tokio::test]
async fn history_tells_a_changed_secret_from_an_unchanged_one() {
    let one = one().await;
    one.turn_on().await;
    let mut r = remote(MARK);
    one.cluster.create(&r).await.unwrap();
    for (url, token) in [("https://r2", MARK), ("https://r2", "other")] {
        r.spec.url = url.into();
        r.spec.token = token.into();
        one.cluster
            .update_spec(r.id, None, Default::default(), &r.spec)
            .await
            .unwrap();
    }
    let rows = one.cluster.history_of(Kind::Remote, r.id).unwrap();
    let seen: Vec<_> = rows
        .iter()
        .map(|h| (h.op, h.spec["token"]["$secret"].as_str().unwrap()))
        .collect();
    assert_eq!(
        seen,
        [
            (HistoryOp::Create, "set"),
            (HistoryOp::Update, "same"),
            (HistoryOp::Update, "changed")
        ]
    );
}

/// 키를 받지 못한 노드는 빈 비밀을 읽고, 그것을 되쓰지 못한다.
#[tokio::test]
async fn a_node_without_the_key_cannot_wipe_a_secret() {
    let one = one().await;
    let info = one.turn_on().await;
    let mut r = remote(MARK);
    one.cluster.create(&r).await.unwrap();
    let old = std::mem::take(&mut *one.keys.0.lock().unwrap());

    let locked =
        |e: Result<u64, ClusterError>| assert!(matches!(e, Err(ClusterError::SecretsLocked)));
    assert_eq!(one.token(r.id), "");
    let c = one.cluster.get::<ClusterSpec>(info.id).unwrap().unwrap();
    assert_eq!(c.spec.shared_secret(), None);
    r.spec.token = String::new();
    locked(
        one.cluster
            .update_spec(r.id, None, Default::default(), &r.spec)
            .await,
    );
    locked(
        one.cluster
            .update_spec(c.id, None, Default::default(), &c.spec)
            .await,
    );
    locked(one.cluster.create(&remote("new")).await);
    // 비밀이 없는 쓰기와 지우기는 된다.
    one.cluster
        .update_status::<RemoteSpec>(r.id, &Default::default())
        .await
        .unwrap();

    // 지금 키만 있고 저장된 값을 잠근 옛 키가 없는 노드도 같다.
    let next = Kek::generate();
    *one.keys.0.lock().unwrap() = [old.clone(), vec![next.clone()]].concat();
    let mut c = one.cluster.get::<ClusterSpec>(info.id).unwrap().unwrap();
    c.spec.secrets.as_mut().unwrap().current = Some(next.id());
    one.cluster
        .update_spec(c.id, None, Default::default(), &c.spec)
        .await
        .unwrap();
    *one.keys.0.lock().unwrap() = vec![next.clone()];
    locked(
        one.cluster
            .update_spec(r.id, None, Default::default(), &r.spec)
            .await,
    );

    // 둘 다 있으면 읽히고, 다시 쓰면 새 키로 잠긴다.
    *one.keys.0.lock().unwrap() = [old, vec![next.clone()]].concat();
    assert_eq!(one.token(r.id), MARK);
    r.spec.token = MARK.into();
    one.cluster
        .update_spec(r.id, None, Default::default(), &r.spec)
        .await
        .unwrap();
    *one.keys.0.lock().unwrap() = vec![next];
    assert_eq!(one.token(r.id), MARK);
    one.cluster.delete::<RemoteSpec>(r.id, None).await.unwrap();
}

/// 키 없이 읽은 빈 비밀을, 그새 키가 온 뒤에 되쓴다: 저장된 비밀을 지우지 않게 거절한다.
#[tokio::test]
async fn a_blank_read_before_the_key_came_is_not_written_back() {
    let one = one().await;
    one.turn_on().await;
    let r = remote(MARK);
    one.cluster.create(&r).await.unwrap();
    let keys = std::mem::take(&mut *one.keys.0.lock().unwrap());
    let blank = one.cluster.get::<RemoteSpec>(r.id).unwrap().unwrap();
    *one.keys.0.lock().unwrap() = keys;
    let done = one
        .cluster
        .update_spec(r.id, None, Default::default(), &blank.spec)
        .await;
    assert!(matches!(done, Err(ClusterError::SecretsLocked)), "{done:?}");
    assert_eq!(one.token(r.id), MARK);
}

/// 비밀이 없는 기록은 키가 없는 노드도 쓴다.
#[tokio::test]
async fn a_record_without_secrets_needs_no_key() {
    let one = one().await;
    one.turn_on().await;
    one.keys.0.lock().unwrap().clear();
    let r = remote("");
    one.cluster.create(&r).await.unwrap();
    one.cluster
        .update_spec(r.id, None, Default::default(), &r.spec)
        .await
        .unwrap();
}

/// 켜기 전에 평문이던 기록과 옛 키로 잠긴 기록을 다시 잠근다. 이력에는 비밀이 바뀐 것으로 남지 않는다.
#[tokio::test]
async fn resealing_covers_every_record_and_leaves_no_history() {
    let one = one().await;
    let r = remote(MARK);
    one.cluster.create(&r).await.unwrap();
    assert_eq!(one.cluster.reseal().await.unwrap(), 0);
    let first = one.turn_on().await;
    let first_key = first.spec.secrets.clone().unwrap().current.unwrap();
    let used = || one.cluster.secret_key_use().unwrap();
    assert_eq!(
        used(),
        BTreeMap::from([(String::new(), 1), (first_key.clone(), 1)])
    );
    assert_eq!(one.cluster.reseal().await.unwrap(), 1);
    assert_eq!(used(), BTreeMap::from([(first_key.clone(), 2)]));
    assert_eq!(one.cluster.reseal().await.unwrap(), 0);
    assert_eq!(one.token(r.id), MARK);

    // 교체: 클러스터 정보는 켜는 쓰기가, 나머지는 다시 잠그기가 새 키로 옮긴다.
    let next = Kek::generate();
    one.keys.0.lock().unwrap().push(next.clone());
    let mut c = one.cluster.get::<ClusterSpec>(first.id).unwrap().unwrap();
    c.spec.secrets.as_mut().unwrap().current = Some(next.id());
    one.cluster
        .update_spec(c.id, None, Default::default(), &c.spec)
        .await
        .unwrap();
    assert_eq!(one.cluster.reseal().await.unwrap(), 1);
    assert_eq!(used(), BTreeMap::from([(next.id(), 2)]));
    assert_eq!(one.token(r.id), MARK);
    let mut spec = r.spec.clone();
    spec.url = "https://r2".into();
    one.cluster
        .update_spec(r.id, None, Default::default(), &spec)
        .await
        .unwrap();
    let rows = one.cluster.history_of(Kind::Remote, r.id).unwrap();
    let seen: Vec<_> = rows
        .iter()
        .map(|h| (h.op, h.spec["token"]["$secret"].as_str().unwrap()))
        .collect();
    assert_eq!(
        seen,
        [(HistoryOp::Create, "set"), (HistoryOp::Update, "same")]
    );

    // 지금 키가 없는 노드는 다시 잠그지 않는다.
    one.keys.0.lock().unwrap().clear();
    assert!(matches!(
        one.cluster.reseal().await,
        Err(ClusterError::SecretsLocked)
    ));
}
