//! redb 판 고정 시험(계획 143-1). 지금 판으로 만든 작은 `cluster.redb`(`tests/fixtures/cluster-v1.redb` — 노드 1, 네트워크
//! `fx-net`)를 열어 알려진 객체를 읽는다. redb를 올려 파일 형식이 바뀌면 이 시험이 먼저 깨진다.
//!
//! 고정 파일 다시 만들기: `FIXTURE_REGEN=1 cargo test -p orbivisor-cluster --test fixture -- --ignored`

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{WAIT, addr, node, raft_config};
use orbivisor_cluster::memnet::MemRouter;
use orbivisor_cluster::{Cluster, ClusterConfig, DB_FILE};
use orbivisor_types::network::{Network, NetworkSpec};
use orbivisor_types::resource::Resource;

/// 고정 파일 크기 상한(저장소에 넣는 파일이라 작게)
const MAX_FIXTURE_BYTES: u64 = 64 * 1024;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cluster-v1.redb")
}

async fn open(dir: &Path, router: &MemRouter) -> Cluster {
    let mut config = ClusterConfig::new(node(1), dir.to_path_buf());
    config.raft = raft_config();
    let cluster = Cluster::open(config, router.network(node(1)))
        .await
        .unwrap();
    router.register(node(1), &cluster);
    cluster
}

#[test]
#[ignore = "writes tests/fixtures/cluster-v1.redb; run with FIXTURE_REGEN=1"]
fn regenerate_fixture() {
    if std::env::var_os("FIXTURE_REGEN").is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // 실행기를 닫아야 상태 머신 작업이 redb 파일을 놓는다.
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let router = MemRouter::default();
        let cluster = open(dir.path(), &router).await;
        cluster
            .initialize([(node(1), addr(1))].into_iter().collect())
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + WAIT;
        let net: Network = Resource::new(
            "fx-net",
            NetworkSpec {
                bridge: Some("br0".into()),
                vlan: None,
                vxlan: None,
                sdn: None,
                mtu: None,
                subnets: Vec::new(),
                folder: None,
            },
        );
        loop {
            match cluster.create(&net).await {
                Ok(_) => break,
                Err(_) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(e) => panic!("{e}"),
            }
        }
        router.unregister(node(1));
        cluster.shutdown().await.unwrap();
    });
    drop(rt);
    // 빈 페이지를 줄여 저장소에 넣을 파일을 작게 한다.
    let path = dir.path().join(DB_FILE);
    let mut db = redb::Database::open(&path).unwrap();
    while db.compact().unwrap() {}
    drop(db);
    std::fs::create_dir_all(fixture().parent().unwrap()).unwrap();
    std::fs::copy(&path, fixture()).unwrap();
    let size = std::fs::metadata(fixture()).unwrap().len();
    assert!(size < MAX_FIXTURE_BYTES, "fixture is {size} bytes");
}

#[tokio::test]
async fn opens_committed_fixture() {
    let size = std::fs::metadata(fixture()).unwrap().len();
    assert!(size < MAX_FIXTURE_BYTES, "fixture is {size} bytes");
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture(), dir.path().join(DB_FILE)).unwrap();
    let router = MemRouter::default();
    let cluster = open(dir.path(), &router).await;
    let net = cluster
        .get_by_name::<NetworkSpec>("fx-net")
        .unwrap()
        .expect("fx-net in the fixture");
    assert_eq!(net.spec.bridge.as_deref(), Some("br0"));
    cluster.shutdown().await.unwrap();
}
