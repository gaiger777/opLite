//! 노드 2대 자동 넘겨받기(계획 142)를 실제 orbivisord 둘로: 주 노드가 멈추면(SIGSTOP) 대기 노드가 명령 펜싱(`kill -9`)으로
//! 끄고 꺼진 것을 확인한 뒤 다시 시작하며 단독 투표 노드가 되어 쓰기를 받는다. 옛 주 노드를 다시 켜면 저장소를 옆으로 옮기고
//! 빈 저장소로 새 주 노드의 learner가 된다. QEMU는 쓰지 않는다.
//! `cargo test -p orbivisord --features chaos-it --test failover`
#![cfg(feature = "chaos-it")]

mod common;

use std::time::{Duration, Instant};

use common::{Daemon, eventually};
use serde_json::{Value, json};

const CONFIG: &str =
    "[ha]\nfencing = \"process\"\nfence_after_secs = 2\n[test]\ntakeover_after_secs = 5\n";

async fn members(d: &Daemon) -> Vec<Value> {
    d.ctl_json(&["cluster", "status"]).await["members"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

async fn voter_names(d: &Daemon) -> Vec<String> {
    members(d)
        .await
        .iter()
        .filter(|m| m["voter"] == true)
        .map(|m| m["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn the_standby_powers_off_a_hung_primary_and_the_old_primary_rejoins_as_a_learner() {
    let mut n1 = Daemon::new("node1", CONFIG);
    let mut n2 = Daemon::new("node2", CONFIG);
    n1.start().await;
    n2.start().await;
    n1.init("pair").await;
    let password = n1.admin_password.clone().unwrap();
    let fp = n1.ca_fingerprint.clone().unwrap();
    n1.login().await;
    n2.join(n1.join_url.as_deref().unwrap()).await.unwrap();
    n2.login_with(&password, &fp).await;
    eventually("node1 is the only voter", || async {
        voter_names(&n1).await == ["node1"] && members(&n1).await.len() == 2
    })
    .await;

    // node1의 "전원" = 그 프로세스: 끄기는 kill -9, 읽기는 프로세스가 있는지(좀비는 꺼짐).
    let pid = n1.pid().unwrap();
    let fence = json!({ "methods": [{
        "kind": "command",
        "off": format!("kill -9 {pid}"),
        "status": format!("if ps -o stat= -p {pid} | grep -qv Z; then echo on; else echo off; fi"),
    }]});
    let file = n1.path("fence.json");
    std::fs::write(&file, fence.to_string()).unwrap();
    n1.ctl(&[
        "node",
        "fence",
        "set",
        "node1",
        "-f",
        file.to_str().unwrap(),
    ])
    .await
    .unwrap();
    let pool = n1.path("pool-before");
    std::fs::create_dir_all(&pool).unwrap();
    n1.ctl(&["pool", "create", "before", "--path", pool.to_str().unwrap()])
        .await
        .unwrap();
    eventually("node2 has the fence and the pool", || async {
        n2.ctl(&["pool", "get", "before"]).await.is_ok()
            && n2.ctl(&["node", "fence", "get", "node1"]).await.is_ok()
    })
    .await;

    // 주 노드가 멈춘다: 대기 노드가 기다린 뒤 끄고, 다시 시작하며 올라간다.
    let hung = Instant::now();
    n1.pause(true);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if n2.exited() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "node2 did not take over:\n{}",
            n2.log()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        hung.elapsed() >= Duration::from_secs(5),
        "waited takeover_after"
    );
    assert!(n1.exited(), "node1 was powered off");
    assert!(
        n2.log()
            .contains("restarting orbivisord for the two-node takeover")
    );
    n2.respawn_if_exited();
    eventually("node2 is the only voter and leads", || async {
        let Ok(out) = n2.ctl(&["-o", "json", "cluster", "status"]).await else {
            return false;
        };
        let v: Value = serde_json::from_str(&out).unwrap_or_default();
        v["leader"].is_string()
            && v["members"]
                .as_array()
                .is_some_and(|m| m.iter().any(|m| m["name"] == "node2" && m["voter"] == true))
    })
    .await;
    assert!(n2.log().contains("this node took over as the only voter"));
    let pool = n2.path("pool-after");
    std::fs::create_dir_all(&pool).unwrap();
    n2.ctl(&["pool", "create", "after", "--path", pool.to_str().unwrap()])
        .await
        .unwrap();

    // 옛 주 노드를 다시 켠다: 상대가 주 노드라 저장소를 옆으로 옮기고 learner로 따라잡는다.
    n1.respawn_if_exited();
    eventually("node1 follows node2", || async {
        n1.ctl(&["pool", "get", "after"]).await.is_ok()
    })
    .await;
    assert!(
        n1.log()
            .contains("the other node took over; joining it with an empty store")
    );
    let aside = std::fs::read_dir(n1.data_dir().join("cluster"))
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("cluster.redb.before-rejoin-")
        });
    assert!(aside, "the old store is kept");
    assert_eq!(voter_names(&n2).await, ["node2"]);
    assert!(n1.ctl(&["pool", "get", "before"]).await.is_ok());
}
