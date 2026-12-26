//! 클러스터 CA 교체(계획 171 §6): 일반 노드 둘과 위트니스가 도는 채로 `cluster ca rotate`를 끝까지 한다. 데몬은 단계마다 스스로
//! 끝나고, systemd가 하듯 시험이 다시 띄운다. QEMU는 쓰지 않는다.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::{Daemon, eventually};
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::Peers;
use orbivisor_peer::pki::{NodeTls, lock};
use serde_json::Value;
use tokio::sync::Mutex;

/// `ctl`과 같지만 데몬을 빌리지 않는다: 명령이 도는 동안 데몬들이 다시 뜬다.
async fn ctl(config: &Path, args: &[&str]) -> anyhow::Result<String> {
    let mut argv = vec!["oplctl", "--config", config.to_str().unwrap()];
    argv.extend_from_slice(args);
    let mut out = Vec::new();
    let done = orbivisorctl::run(argv, &mut out).await;
    let text = String::from_utf8(out).unwrap();
    done.map(|()| text.clone())
        .map_err(|e| anyhow::anyhow!("{e:#}\n{text}"))
}

/// 스스로 끝난 데몬을 다시 띄운다.
fn supervise(nodes: Arc<Mutex<Vec<Daemon>>>, stop: Arc<AtomicBool>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while !stop.load(Ordering::Relaxed) {
            for d in nodes.lock().await.iter_mut() {
                if d.is_running() {
                    d.respawn_if_exited();
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
}

/// 데이터 디렉터리의 어느 파일에든 `needle`이 있는지
fn holds(dir: &Path, needle: &[u8]) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            let path = e.path();
            if path.is_dir() {
                return holds(&path, needle);
            }
            std::fs::read(&path).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle))
        })
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cluster_replaces_its_ca_while_it_runs() {
    let mut nodes = vec![
        Daemon::new("node1", ""),
        Daemon::new("node2", ""),
        Daemon::witness("node3"),
    ];
    for d in &mut nodes {
        d.start().await;
    }
    nodes[0].init("prod").await;
    nodes[0].login().await;
    let old_fp = nodes[0].ca_fingerprint.clone().unwrap();
    for i in 1..3 {
        let url = nodes[0].ctl(&["cluster", "join-token"]).await.unwrap();
        nodes[i].join(url.trim()).await.unwrap();
    }
    let config = nodes[0].path("oplctl.json");
    let pinned = || -> Vec<String> {
        let c: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        orbivisor_peer::pki::rotation::fingerprints(c["ca_pem"].as_str().unwrap()).unwrap()
    };
    let status = async || -> Value {
        match ctl(&config, &["-o", "json", "cluster", "status"]).await {
            Ok(s) => serde_json::from_str(&s).unwrap(),
            Err(_) => Value::Null,
        }
    };
    let online = async || {
        let s = status().await;
        s["members"]
            .as_array()
            .is_some_and(|m| m.len() == 3 && m.iter().all(|m| m["online"] == true))
    };
    eventually("all nodes online", &online).await;

    let codes = tempfile::tempdir().unwrap();
    let first = codes.path().join("first");
    let second = codes.path().join("second");
    let (first, second) = (first.to_str().unwrap(), second.to_str().unwrap());
    let dirs: Vec<_> = nodes.iter().map(|d| d.data_dir()).collect();
    let nodes = Arc::new(Mutex::new(nodes));
    let stop = Arc::new(AtomicBool::new(false));
    let keeper = supervise(nodes.clone(), stop.clone());

    // 1. 잠그지 않은 클러스터: 서버가 새 CA에 서명한다.
    let rotate = ["cluster", "ca", "rotate", "--yes"];
    let with = |more: &[&'static str], file: &str| -> Vec<String> {
        let mut v: Vec<String> = rotate.iter().chain(more).map(|s| s.to_string()).collect();
        v.extend(["--new-recovery-code-file".into(), file.into()]);
        v
    };
    let run = async |args: Vec<String>| {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        ctl(&config, &args).await
    };
    let out = run(with(&[], first)).await.unwrap();
    assert!(out.contains("every node is ready"), "{out}");
    // 다시 불러도 할 일이 없고, 틀린 코드로는 잇지도 끝내지도 못한다.
    run(with(&[], first)).await.unwrap();
    std::fs::write(second, lock::RecoveryCode::generate().reveal().as_str()).unwrap();
    for more in [&[][..], &["--finish"][..]] {
        let err = run(with(more, second)).await.unwrap_err().to_string();
        assert!(err.contains("does not open the new CA"), "{err}");
    }
    std::fs::remove_file(second).unwrap();
    assert_eq!(pinned(), [old_fp.as_str()]);
    let out = run(with(&["--finish"], first)).await.unwrap();
    assert!(out.contains("its key is locked"), "{out}");
    let new_fp = pinned();
    assert!(new_fp.len() == 1 && new_fp[0] != old_fp, "{new_fp:?}");
    eventually("all nodes online with the new CA", &online).await;
    assert_eq!(status().await["ca_fingerprint"], new_fp[0]);

    // 2. 잠근 클러스터: 옛 코드로 서명해 시작한 뒤 되돌린다.
    let mut args = with(&[], second);
    args.extend(["--recovery-code-file".into(), first.into()]);
    run(args).await.unwrap();
    let out = run(vec![
        "cluster".into(),
        "ca".into(),
        "rotate".into(),
        "--yes".into(),
        "--abort".into(),
    ])
    .await
    .unwrap();
    assert!(out.contains("was undone"), "{out}");
    assert_eq!(pinned(), new_fp);
    eventually("all nodes online after going back", &online).await;
    assert_eq!(status().await["ca_fingerprint"], new_fp[0]);

    // 새 CA의 개인키도 복구 코드도 어느 노드에도 없다(잠근 키는 있다).
    let view = ctl(&config, &["-o", "json", "cluster", "ca", "status"]).await;
    let view: Value = serde_json::from_str(&view.unwrap()).unwrap();
    let locked = serde_json::from_value(view["locked"].clone()).unwrap();
    let code = lock::RecoveryCode::parse(&std::fs::read_to_string(first).unwrap()).unwrap();
    let cluster = serde_json::from_value(view["cluster"].clone()).unwrap();
    let ca = lock::unlock(&locked, &code, cluster, view["ca_pem"].as_str().unwrap()).unwrap();
    let key = ca.key_pem.lines().nth(1).unwrap();
    stop.store(true, Ordering::Relaxed);
    keeper.await.unwrap();
    for dir in &dirs {
        assert!(holds(dir, locked.sealed.as_bytes()));
        assert!(!holds(dir, key.as_bytes()));
    }
    for code in [first, second] {
        let code = std::fs::read_to_string(code).unwrap();
        for (d, dir) in nodes.lock().await.iter().zip(&dirs) {
            assert!(!holds(dir, code.trim().as_bytes()), "{}", d.name);
            assert!(!d.log().contains(code.trim()));
        }
    }
}

/// 새 클러스터는 처음부터 잠겨 있다: 평문 CA 키도 복구 코드도 어느 노드에 남지 않고, 노드는 관리자가 미리 서명한 토큰으로 합류한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_cluster_keeps_its_ca_key_locked() {
    let mut a = Daemon::new("node1", "");
    let mut b = Daemon::new("node2", "");
    a.start().await;
    b.start().await;
    let code = a.init_locked("prod").await;
    a.login().await;
    let status = a.ctl(&["cluster", "ca", "status"]).await.unwrap();
    assert!(status.contains("locked with a recovery code"), "{status}");
    let err = a.ctl(&["cluster", "join-token"]).await.unwrap_err();
    assert!(err.to_string().contains("ca_locked"), "{err:#}");

    let file = a.path("code");
    std::fs::write(&file, &code).unwrap();
    let api = b.server();
    let api = api.strip_prefix("https://").unwrap();
    let link = format!("127.0.0.1:{}", b.cluster_port);
    let file = file.to_str().unwrap().to_string();
    let url = a
        .ctl(&[
            "cluster",
            "join-token",
            "--name",
            "node2",
            "--address",
            api,
            "--cluster-address",
            &link,
            "--recovery-code-file",
            &file,
        ])
        .await
        .unwrap();
    b.join(url.trim()).await.unwrap();
    eventually("node2 is online", || async {
        let s = a.ctl_json(&["cluster", "status"]).await;
        let m = s["members"].as_array().unwrap();
        m.len() == 2 && m.iter().all(|m| m["online"] == true)
    })
    .await;
    for d in [&a, &b] {
        assert!(!holds(&d.data_dir(), code.as_bytes()), "{}", d.name);
        assert!(!d.log().contains(&code));
    }
}

/// 복구 코드를 잃었거나 옛 키가 샌 교체: 노드마다 root가 새 지문을 넣어야 나아간다. 도는 동안 데몬이 되풀이해 죽어도(리더도) 같은 명령으로
/// 이어 가고, 꺼진 노드가 있으면 끝내지 않는다. 끝난 뒤 옛 CA의 인증서로는 노드에 말을 걸지 못한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rotation_confirmed_on_the_nodes_survives_crashes() {
    let mut nodes: Vec<Daemon> = (1..4)
        .map(|i| Daemon::new(&format!("node{i}"), ""))
        .collect();
    for d in &mut nodes {
        d.start().await;
    }
    nodes[0].init("prod").await;
    nodes[0].login().await;
    for i in 1..3 {
        let url = nodes[0].ctl(&["cluster", "join-token"]).await.unwrap();
        nodes[i].join(url.trim()).await.unwrap();
    }
    let config = nodes[0].path("oplctl.json");
    let members = async || -> Vec<Value> {
        let s = ctl(&config, &["-o", "json", "cluster", "status"]).await;
        let s: Value = s.map_or(Value::Null, |s| serde_json::from_str(&s).unwrap());
        s["members"].as_array().cloned().unwrap_or_default()
    };
    let online = async || {
        let m = members().await;
        m.len() == 3 && m.iter().all(|m| m["online"] == true)
    };
    eventually("all nodes online", &online).await;
    let target = members()
        .await
        .into_iter()
        .find(|m| m["name"] == "node1")
        .unwrap();
    let id: NodeId = serde_json::from_value(target["id"].clone()).unwrap();
    let addr = target["cluster_address"].as_str().unwrap().to_string();
    let mut stolen = NodeTls::load(&nodes[1].data_dir().join(orbivisor_peer::pki::PKI_DIR))
        .unwrap()
        .unwrap();
    let wait = Duration::from_secs(5);
    Peers::new(&stolen).ping(id, &addr, wait).await.unwrap();

    let dir = tempfile::tempdir().unwrap();
    let code = dir.path().join("code").to_str().unwrap().to_string();
    let rotate = async |more: &[&str]| {
        let mut args = vec!["cluster", "ca", "rotate", "--yes"];
        args.extend_from_slice(more);
        args.extend(["--new-recovery-code-file", &code]);
        ctl(&config, &args).await
    };
    let configs: Vec<_> = nodes.iter().map(|d| d.path("opld.toml")).collect();
    // `trust-ca`가 노드마다 찍은 `--node-key`
    let printed = std::sync::Mutex::new(vec!["--confirm-on-nodes".to_string()]);
    let next_url = format!("{}/api/v1/cluster/ca/next", nodes[0].server());
    let nodes = Arc::new(Mutex::new(nodes));
    let stop = Arc::new(AtomicBool::new(false));
    let keeper = supervise(nodes.clone(), stop.clone());

    // 새 지문을 노드에 넣기 전에는 어느 노드도 새 CA를 믿지 않는다.
    let confirm = async {
        let http = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .build()
            .unwrap();
        let mut next = None;
        while next.is_none() {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if let Ok(r) = http.get(&next_url).send().await
                && r.status().is_success()
            {
                next = Some(r.text().await.unwrap());
            }
        }
        let next = orbivisor_peer::pki::fingerprint(&next.unwrap()).unwrap();
        tokio::time::sleep(Duration::from_secs(8)).await;
        let view = ctl(&config, &["-o", "json", "cluster", "ca", "status"]).await;
        let view: Value = serde_json::from_str(&view.unwrap()).unwrap();
        // 인증서를 바꾸는 단계에 들지 못했다.
        assert_eq!(view["old_ca_pem"], Value::Null);
        for config in &configs {
            let done = std::process::Command::new(env!("CARGO_BIN_EXE_orbivisord"))
                .arg("--config")
                .arg(config)
                .args(["trust-ca", &next])
                .output()
                .unwrap();
            assert!(done.status.success(), "{done:?}");
            let text = String::from_utf8(done.stdout).unwrap();
            let line = text.lines().find(|l| l.trim().starts_with("--node-key"));
            let words = line.unwrap().split_whitespace().map(str::to_string);
            printed.lock().unwrap().extend(words);
        }
        next
    };
    let crash = {
        let (nodes, stop) = (nodes.clone(), stop.clone());
        tokio::spawn(async move {
            for i in 0.. {
                tokio::time::sleep(Duration::from_millis(5300)).await;
                if stop.load(Ordering::Relaxed) || i >= 9 {
                    return;
                }
                let mut nodes = nodes.lock().await;
                let d: &mut Daemon = &mut nodes[i % 3];
                d.kill();
                d.respawn_if_exited();
            }
        })
    };
    // 노드가 죽어 멈추면 같은 명령을 다시 부른다. 새 지문을 넣은 노드의 키는 그때까지 찍힌 것을 준다.
    let resume = async |more: &dyn Fn() -> Vec<String>, done: &str| {
        let mut last = String::new();
        for _ in 0..40 {
            let more = more();
            let more: Vec<&str> = more.iter().map(String::as_str).collect();
            match rotate(&more).await {
                Ok(out) if out.contains(done) => return last,
                Ok(out) => last = out,
                Err(e) => last = e.to_string(),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        panic!("the rotation did not get through: {last}");
    };
    // 노드 셋의 것이 다 모이기 전에는 키 없이 부른다(다 믿은 뒤 멈춘다).
    let given = || {
        let all = printed.lock().unwrap();
        let n = if all.len() == 7 { 7 } else { 1 };
        all[..n].to_vec()
    };
    let (next, _) = tokio::join!(confirm, resume(&given, "every node is ready"));
    crash.await.unwrap();
    eventually("all nodes online after the crashes", &online).await;

    // 꺼진 노드가 있으면 끝내지 않는다.
    nodes.lock().await[2].kill();
    eventually("node3 is offline", async || {
        members().await.iter().any(|m| m["online"] == false)
    })
    .await;
    let err = rotate(&["--finish"]).await.unwrap_err().to_string();
    assert!(err.contains("not ready to finish"), "{err}");
    nodes.lock().await[2].start().await;
    eventually("node3 is back", &online).await;
    resume(&|| vec!["--finish".into()], "its key is locked").await;
    eventually("all nodes online with the new CA", &online).await;

    let new = {
        let nodes = nodes.lock().await;
        let pki = nodes[1].data_dir().join(orbivisor_peer::pki::PKI_DIR);
        NodeTls::load(&pki).unwrap().unwrap()
    };
    assert_eq!(orbivisor_peer::pki::fingerprint(&new.ca_pem).unwrap(), next);
    Peers::new(&new).ping(id, &addr, wait).await.unwrap();
    // 훔친 쪽은 새 서버를 믿어도 옛 인증서로는 들어오지 못한다.
    stolen.ca_pem = new.ca_pem.clone();
    Peers::new(&stolen).ping(id, &addr, wait).await.unwrap_err();
    stop.store(true, Ordering::Relaxed);
    keeper.await.unwrap();
}
