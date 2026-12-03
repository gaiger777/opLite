//! 12시간 soak의 RSS(docs/reliability.md): 스냅샷을 되풀이해 만들어도 프로세스 메모리가 스냅샷 크기만큼씩 쌓이지 않는다.
//! 프로세스 전체의 RSS를 재므로 다른 시험과 섞이지 않게 이 파일(시험 하나 = 프로세스 하나)에 따로 둔다. glibc에서만 잰다
//! (`malloc_trim` — 그 밖의 할당자는 고친 것이 없다).
#![cfg(all(target_os = "linux", target_env = "gnu"))]

mod common;

use std::time::Duration;

use common::{TestCluster, node, volume};

fn rss() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    let kib: u64 = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    kib * 1024
}

/// 데몬처럼 blocking 스레드가 계속 바뀌는(스레드마다 glibc arena가 다르다) 가운데 30 MiB쯤의 스냅샷을 아홉 번 만든다. 돌려주지
/// 않으면 첫 번 뒤로 스냅샷의 몇 배가 남는다(고치기 전: 28 MiB 스냅샷 여덟 번에 +95 MiB, 실험실 파일로는 95 MiB 스냅샷 여덟
/// 번에 8.7배).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn building_snapshots_does_not_pile_up_memory() {
    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));
    let big = "x".repeat(10_000);
    for i in 0..3000 {
        let mut v = volume(&format!("v{i}"));
        v.labels.insert("d".into(), big.clone());
        c.create(&v).await.unwrap();
    }
    let churn = tokio::spawn(async {
        loop {
            let busy: Vec<_> = (0..6)
                .map(|_| {
                    tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(20)))
                })
                .collect();
            for b in busy {
                let _ = b.await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let raft = c.raft().unwrap();
    let mut n = 0;
    let mut build = async || {
        // 새 기록이 있어야 스냅샷을 다시 만든다.
        n += 1;
        let at = c.create(&volume(&format!("n{n}"))).await.unwrap();
        raft.trigger().snapshot().await.unwrap();
        let deadline = tokio::time::Instant::now() + common::WAIT;
        while raft
            .metrics()
            .borrow()
            .snapshot
            .is_none_or(|s| s.index < at)
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "no snapshot at {at}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    build().await;
    let snapshot = 3000 * big.len() as u64;
    let before = rss();
    for _ in 0..8 {
        build().await;
    }
    churn.abort();
    let grown = rss().saturating_sub(before);
    assert!(
        grown < 2 * snapshot,
        "RSS grew {} MiB over eight snapshots of {} MiB",
        grown >> 20,
        snapshot >> 20
    );
}
