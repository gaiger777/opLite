//! S3 버킷과 접근 키(계획 195 2부)의 API와 Task. 게이트웨이는 가짜 HTTPS 서버이고 `radosgw-admin`은 사용자를 기억하는 가짜 실행기다.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use common::{Client, Env, MOUNT_ROOT};
use orbivisor_api::audit::{AuditConfig, AuditLog};
use orbivisor_api::{BucketKeeper, S3Gateway, S3Probe};
use orbivisor_driver::ceph::{CephHost, CephOptions, CephPaths, Cmd, CmdOutput, CommandRunner};
use orbivisor_driver::{DirStorage, DriverError};
use orbivisor_peer::pki::{ClusterCa, s3_cert};
use orbivisor_store::fake_gateway::FakeGateway;
use orbivisor_types::bucket::{BucketKey, BucketSpec, S3Bucket};
use orbivisor_types::ceph::{
    CEPH_NAME, CephKeys, CephMon, CephPhase, CephSpec, CephStatus, S3Keys,
};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tempfile::TempDir;

/// 만든 모든 비밀 키에 든 글자
const SECRET: &str = "s3cretS3CRET";

/// 게이트웨이의 사용자(이름 → 켜졌는지)
#[derive(Default)]
struct Admin {
    users: Mutex<BTreeMap<String, bool>>,
    lines: Mutex<Vec<String>>,
    /// 참이면 모든 명령이 실패한다.
    down: AtomicBool,
    no_quota: AtomicBool,
    /// `user create`가 이만큼 걸린다.
    slow: Mutex<Duration>,
    /// `bucket stats`의 답
    stats: Mutex<Value>,
}

fn secret(uid: &str) -> String {
    format!("{SECRET}-{uid}")
}

#[async_trait]
impl CommandRunner for Admin {
    async fn run(&self, cmd: &Cmd) -> Result<CmdOutput, DriverError> {
        let line = cmd.line();
        self.lines.lock().unwrap().push(line.clone());
        let words: Vec<&str> = line.split_whitespace().collect();
        if words[0] != "radosgw-admin" {
            return Ok(CmdOutput::default());
        }
        let failed = |e: &str| Ok(CmdOutput::fail(22, e));
        if self.down.load(Ordering::SeqCst) {
            return failed("unable to get monitor info");
        }
        if words[1] == "quota" && self.no_quota.load(Ordering::SeqCst) {
            return failed("cannot set the quota");
        }
        if words[1..3] == ["bucket", "stats"] {
            return Ok(CmdOutput::ok(self.stats.lock().unwrap().to_string()));
        }
        let uid = words.iter().find_map(|w| w.strip_prefix("--uid="));
        let (Some(uid), "user") = (uid, words[1]) else {
            return Ok(CmdOutput::ok("[]"));
        };
        if words[2] == "create" {
            let slow = *self.slow.lock().unwrap();
            tokio::time::sleep(slow).await;
        }
        let mut users = self.users.lock().unwrap();
        match words[2] {
            "create" if users.contains_key(uid) => return failed("user exists"),
            "create" => drop(users.insert(uid.into(), true)),
            _ if !users.contains_key(uid) => return failed("no user info saved"),
            "enable" => drop(users.insert(uid.into(), true)),
            "suspend" => drop(users.insert(uid.into(), false)),
            "rm" => drop(users.remove(uid)),
            _ => {}
        }
        let keys =
            json!([{ "user": uid, "access_key": format!("AK-{uid}"), "secret_key": secret(uid) }]);
        Ok(CmdOutput::ok(json!({ "keys": keys }).to_string()))
    }
}

struct Answers;

#[async_trait]
impl S3Probe for Answers {
    async fn answers(&self, _port: u16) -> bool {
        true
    }
}

struct Buckets {
    env: Env,
    dir: TempDir,
    rgw: Arc<Admin>,
    gateway: FakeGateway,
    s3: Arc<S3Gateway>,
    admin: Client,
}

/// S3를 켰고 이 노드가 mon이자 게이트웨이인 클러스터
async fn start() -> Buckets {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let paths = CephPaths {
        etc_ceph: root.join("etc/ceph"),
        var_lib_ceph: root.join("var/lib/ceph"),
        client_dir: root.join("etc/orbivisor/ceph"),
        by_id: root.join("dev/disk/by-id"),
        yum_repos: root.join("etc/yum.repos.d"),
    };
    let rgw = Arc::new(Admin::default());
    let options = CephOptions {
        any_os: true,
        ..CephOptions::default()
    };
    let host = Arc::new(CephHost::new(rgw.clone(), paths, options));
    let audit = AuditLog::open(AuditConfig {
        dir: root.join("audit"),
        node: "node1".into(),
        max_file_size: 1 << 20,
        max_files: 2,
    });
    let audit = Arc::new(audit.unwrap());
    let in_state = host.clone();
    let mut env = Env::start_with_state(move |s| {
        s.ceph = Some(in_state);
        s.audit = audit;
    })
    .await;
    env.stop_runner().await;

    let (_, info) = env.cluster.list::<ClusterSpec>().unwrap();
    let info = info.into_iter().next().unwrap().spec;
    let ca = ClusterCa {
        cert_pem: info.ca_cert_pem,
        key_pem: info.ca_key_pem,
    };
    let tls = s3_cert(&ca, &["s3.example.com".into()]).unwrap();
    let served = root.join("var/lib/ceph/radosgw/ceph-rgw.node1");
    std::fs::create_dir_all(&served).unwrap();
    std::fs::write(
        served.join("tls.pem"),
        format!("{}{}", tls.cert_pem, tls.key_pem),
    )
    .unwrap();
    let owner = S3Keys {
        access_key: "AK-orbivisor".into(),
        secret_key: secret("orbivisor").into(),
    };
    let gateway = FakeGateway::start(&tls.cert_pem, &tls.key_pem, &owner).await;

    let s3 = json!({ "host": "s3.example.com", "port": gateway.port(), "addresses": [] });
    let spec = CephSpec {
        fsid: uuid::Uuid::new_v4(),
        public_network: "127.0.0.0/8".parse().unwrap(),
        cluster_network: None,
        keys: CephKeys::default(),
        s3: Some(serde_json::from_value(s3).unwrap()),
    };
    let mut ceph = Resource::new(CEPH_NAME, spec);
    ceph.status = CephStatus {
        phase: CephPhase::Ready,
        mons: vec![CephMon {
            node: env.node,
            name: "node1".into(),
            addr: "127.0.0.1".parse().unwrap(),
        }],
        mgrs: vec![env.node],
        rgw: vec![env.node],
        ..CephStatus::default()
    };
    env.cluster.create(&ceph).await.unwrap();

    let pki = root.join("pki");
    std::fs::create_dir(&pki).unwrap();
    let probe = Arc::new(Answers);
    let s3 = S3Gateway::new(env.cluster.clone(), env.node, host.clone(), pki, probe);
    let s3 = Arc::new(s3);
    let in_runner = s3.clone();
    let storage = Arc::new(DirStorage::new("qemu-img", MOUNT_ROOT));
    env.start_runner_config(storage, |c| {
        c.ceph = Some(host);
        c.s3 = Some(in_runner);
    })
    .await;
    let admin = env.admin().await;
    Buckets {
        env,
        dir,
        rgw,
        gateway,
        s3,
        admin,
    }
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

fn state(task: &Value) -> &str {
    task["status"]["state"].as_str().unwrap_or_default()
}

const OK: &str = "succeeded";

impl Buckets {
    async fn done(&self, reply: (StatusCode, Value)) -> Value {
        assert_eq!(reply.0, StatusCode::ACCEPTED, "{}", reply.1);
        self.admin.wait_task(&reply.1).await
    }

    async fn make(&self, name: &str, spec: Value) -> Value {
        let body = json!({ "name": name, "spec": spec });
        self.done(self.admin.post("/buckets", body).await).await
    }

    async fn patch(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.admin.patch(path, body, None).await
    }

    async fn key(&self, bucket: &str, body: Value) -> Value {
        let path = format!("/buckets/{bucket}/keys");
        let (status, made) = self.admin.post(&path, body).await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        assert_eq!(made["applied"], true, "{made}");
        made
    }

    fn bucket(&self, name: &str) -> S3Bucket {
        let found = self.env.cluster.get_by_name::<BucketSpec>(name);
        found.unwrap().unwrap()
    }

    fn find(&self, bucket: &str, key: &str) -> BucketKey {
        let keys = self.bucket(bucket).spec.keys;
        keys.into_iter().find(|k| k.name == key).unwrap()
    }

    fn policy(&self, bucket: &str) -> String {
        self.gateway.with(bucket, |b| b.documents["policy"].clone())
    }

    fn users(&self) -> BTreeMap<String, bool> {
        self.rgw.users.lock().unwrap().clone()
    }

    fn count(&self, prefix: &str) -> usize {
        let lines = self.rgw.lines.lock().unwrap();
        lines.iter().filter(|l| l.starts_with(prefix)).count()
    }

    fn put(&self, bucket: &str, key: &str, locked: bool) {
        self.gateway.with(bucket, |b| {
            b.objects.insert((key.into(), "v1".into()), locked);
        });
    }

    /// 관리자를 돌린다. `done`이 참이 될 때까지 기다린 뒤 멈춘다.
    async fn keep(&self, mut done: impl AsyncFnMut() -> bool) {
        let every = Duration::from_millis(30);
        let keeper = BucketKeeper::spawn(self.env.state.clone(), self.s3.clone(), every);
        let wait = async {
            while !done().await {
                tokio::time::sleep(every).await;
            }
        };
        let waited = tokio::time::timeout(Duration::from_secs(20), wait).await;
        keeper.shutdown().await;
        waited.expect("the keeper did not get there");
    }

    /// 감사에서 관리자가 남긴 것(동작과 설명)
    async fn kept(&self) -> Vec<(String, String)> {
        let (status, log) = self.admin.get("/audit").await;
        assert_eq!(status, StatusCode::OK, "{log}");
        let entries = log["entries"].as_array().unwrap().iter();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        entries
            .map(|e| (text(&e["action"]), text(&e["detail"])))
            .filter(|(action, _)| action.starts_with("bucket."))
            .collect()
    }

    fn stats(&self, bytes: u64, quota: u64) {
        *self.rgw.stats.lock().unwrap() = json!([{
            "bucket": "logs", "owner": "orbivisor",
            "usage": { "rgw.main": { "size": bytes, "size_actual": bytes, "num_objects": 3 } },
            "bucket_quota": { "enabled": quota > 0, "max_size": quota, "max_objects": -1 },
        }]);
    }

    async fn folder(&self, name: &str, quota: Value) -> Value {
        let body = json!({ "name": name, "kind": "storage", "parent": null, "quota": quota });
        let (status, folder) = self.admin.post("/folders", body).await;
        assert_eq!(status, StatusCode::CREATED, "{folder}");
        folder["id"].clone()
    }
}

/// 만들기: 주인은 한 번만 만들고, 게이트웨이에 정책·수명 주기·공개 차단을 적고, 제한은 `radosgw-admin`으로 건다. 다시 맞추면 손으로 바꾼
/// 것이 돌아온다.
#[tokio::test]
async fn a_bucket_is_made_and_kept_as_declared() {
    let b = start().await;
    let task = b.make("logs", json!({ "quota_bytes": 1u64 << 30 })).await;
    assert_eq!(state(&task), OK, "{task}");
    assert_eq!(state(&b.make("media", json!({})).await), OK);
    assert_eq!(b.count("radosgw-admin user create --uid=orbivisor"), 1);
    assert_eq!(b.gateway.buckets(), ["logs", "media"]);
    let (_, logs) = b.admin.get("/buckets/logs").await;
    assert_eq!(logs["status"]["ready"], true, "{logs}");
    assert!(logs["status"]["applied_at"].is_u64(), "{logs}");
    let quota = "radosgw-admin quota set --quota-scope=bucket --bucket=logs --max-size=1073741824";
    assert_eq!(b.count(quota), 1);
    let documents = b.gateway.with("logs", |b| b.documents.clone());
    let names: Vec<_> = documents.keys().collect();
    assert_eq!(names, ["lifecycle", "policy", "publicAccessBlock"]);

    let policy = b.policy("logs");
    b.gateway.with("logs", |b| {
        b.documents.insert("policy".into(), "{}".into());
        b.documents.remove("publicAccessBlock");
    });
    let task = b
        .patch("/buckets/logs", json!({ "versioning": true }))
        .await;
    assert_eq!(state(&b.done(task).await), OK);
    assert_eq!(b.policy("logs"), policy);
    let documents = b.gateway.with("logs", |b| b.documents.clone());
    assert!(documents.contains_key("publicAccessBlock"));
    assert!(documents["versioning"].contains("Enabled"));
}

/// 도중에 실패한 만들기는 다시 하면 이어진다. 그사이 객체가 든 버킷은 우리 것으로 삼지 않는다.
#[tokio::test]
async fn creating_again_goes_on() {
    let b = start().await;
    b.rgw.no_quota.store(true, Ordering::SeqCst);
    let task = b.make("logs", json!({})).await;
    assert_eq!(state(&task), "failed", "{task}");
    let logs = b.bucket("logs");
    assert!(!logs.status.ready && logs.status.error.is_some());
    let (status, body) = b
        .admin
        .post("/buckets/logs/keys", json!({ "name": "app" }))
        .await;
    assert_eq!((status.as_u16(), code(&body)), (409, "bucket_not_ready"));
    // 만들지 못한 버킷이 남은 채로 S3를 끄면 지울 길이 없어진다.
    let (status, body) = b.admin.delete("/ceph/s3").await;
    assert_eq!((status.as_u16(), code(&body)), (409, "ceph_s3_buckets"));

    b.rgw.no_quota.store(false, Ordering::SeqCst);
    b.put("logs", "someone-elses", false);
    let task = b.done(b.patch("/buckets/logs", json!({})).await).await;
    assert_eq!(state(&task), "failed", "{task}");
    let error = b.bucket("logs").status.error.unwrap();
    assert!(error.contains("left as it is"), "{error}");
    b.gateway.with("logs", |b| b.objects.clear());
    let task = b.done(b.patch("/buckets/logs", json!({})).await).await;
    assert_eq!(state(&task), OK, "{task}");
    let status = b.bucket("logs").status;
    assert_eq!((status.ready, status.error), (true, None));
}

/// 객체 잠금: 만들 때만 켜고, 버전 관리와 함께 켜지며, 비어 있을 때만 지운다. 지우지 못하면 키가 다시 듣는다.
#[tokio::test]
async fn a_locked_bucket_that_is_not_empty_is_kept() {
    let b = start().await;
    assert_eq!(state(&b.make("plain", json!({})).await), OK);
    assert_eq!(
        state(&b.make("vault", json!({ "lock_days": 30 })).await),
        OK
    );
    assert!(b.gateway.with("vault", |b| b.lock));
    assert!(b.bucket("vault").spec.versioning);
    for (bucket, body) in [
        ("plain", json!({ "lock_days": 1 })),
        ("vault", json!({ "lock_days": null })),
    ] {
        let (status, body) = b.patch(&format!("/buckets/{bucket}"), body).await;
        let want = (409, "bucket_lock_at_creation");
        assert_eq!((status.as_u16(), code(&body)), want, "{body}");
    }
    let (status, body) = b
        .patch("/buckets/vault", json!({ "versioning": false }))
        .await;
    assert_eq!((status.as_u16(), code(&body)), (400, "invalid_bucket"));

    b.key("vault", json!({ "name": "app" })).await;
    let policy = b.policy("vault");
    b.put("vault", "kept", true);
    let (status, body) = b.admin.delete("/buckets/vault?purge=true").await;
    assert_eq!((status.as_u16(), code(&body)), (409, "bucket_locked"));
    let task = b.done(b.admin.delete("/buckets/vault").await).await;
    assert_eq!(state(&task), "failed", "{task}");
    let vault = b.bucket("vault");
    // 물린 지우기는 Task에만 남는다. 버킷은 그대로 쓸 수 있다.
    assert!(task.to_string().contains("the bucket is not empty"));
    assert_eq!((vault.status.deleting, vault.status.error), (false, None));
    assert_eq!(b.policy("vault"), policy);
    assert_eq!(b.users().len(), 2);

    b.gateway.with("vault", |b| b.objects.clear());
    let task = b.done(b.admin.delete("/buckets/vault").await).await;
    assert_eq!(state(&task), OK, "{task}");
    assert_eq!(b.gateway.buckets(), ["plain"]);
    assert_eq!(b.users().into_keys().collect::<Vec<_>>(), ["orbivisor"]);
}

/// `purge`: 객체와 끝나지 않은 나눠 올리기까지 지우고 버킷, 사용자, 기록의 차례로 지운다. 잠긴 버전이 있으면 남는다.
#[tokio::test]
async fn deleting_with_objects_empties_the_bucket_first() {
    let b = start().await;
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
    b.key("logs", json!({ "name": "app" })).await;
    for i in 0..1200 {
        b.put("logs", &format!("o{i:04}"), false);
    }
    b.gateway.with("logs", |b| {
        b.uploads.insert(("part".into(), "u1".into()));
    });
    let task = b.done(b.admin.delete("/buckets/logs").await).await;
    assert_eq!(state(&task), "failed", "{task}");
    let (status, task) = b.admin.delete("/buckets/logs?purge=true").await;
    let task = b.done((status, task)).await;
    assert_eq!(state(&task), OK, "{task}");
    assert!(b.gateway.buckets().is_empty());
    let (status, _) = b.admin.get("/buckets/logs").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let lines = b.rgw.lines.lock().unwrap().clone();
    assert!(lines.last().unwrap().contains("user rm --uid=ork-"));
    // 같은 이름을 다시 쓸 수 있다.
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
}

/// 만들지 못한 버킷의 기록을 지워도 게이트웨이에 있던 객체는 그대로다. 비어 있으면 함께 지운다.
#[tokio::test]
async fn an_unmade_bucket_leaves_the_objects_alone() {
    let b = start().await;
    b.rgw.no_quota.store(true, Ordering::SeqCst);
    assert_eq!(state(&b.make("logs", json!({})).await), "failed");
    b.put("logs", "someone-elses", false);
    let task = b
        .done(b.admin.delete("/buckets/logs?purge=true").await)
        .await;
    assert_eq!(state(&task), OK, "{task}");
    let (status, _) = b.admin.get("/buckets/logs").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(b.gateway.with("logs", |b| b.objects.len()), 1);

    // 객체 잠금은 만들 때만 켤 수 있으므로, 남아 있던 빈 버킷의 잠금이 다르면 다시 만든다.
    b.gateway.with("logs", |b| b.objects.clear());
    b.rgw.no_quota.store(false, Ordering::SeqCst);
    let task = b.make("logs", json!({ "lock_days": 30 })).await;
    assert_eq!(state(&task), OK, "{task}");
    assert!(b.gateway.with("logs", |b| b.lock));

    b.rgw.no_quota.store(true, Ordering::SeqCst);
    assert_eq!(state(&b.make("media", json!({})).await), "failed");
    let task = b.done(b.admin.delete("/buckets/media").await).await;
    assert_eq!(state(&task), OK, "{task}");
    assert_eq!(b.gateway.buckets(), ["logs"]);
}

/// 지워도 목록에 계속 나오는 객체가 있으면 끝없이 돌지 않고 멈춘다. 다시 지울 수 있게 까닭이 남고, 원인을 풀면 지워진다.
#[tokio::test]
async fn clearing_stops_when_objects_do_not_go_away() {
    let b = start().await;
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
    b.gateway.with("logs", |b| b.stuck = Some("ghost".into()));
    b.put("logs", "ghost", false);
    let task = b
        .done(b.admin.delete("/buckets/logs?purge=true").await)
        .await;
    assert_eq!(state(&task), "failed", "{task}");
    let status = b.bucket("logs").status;
    assert!(status.deleting);
    assert!(status.error.unwrap().contains("keeps listing"));
    b.gateway.with("logs", |b| b.stuck = None);
    let task = b
        .done(b.admin.delete("/buckets/logs?purge=true").await)
        .await;
    assert_eq!(state(&task), OK, "{task}");
    assert!(b.gateway.buckets().is_empty());
}

/// 데몬이 꺼져 끊긴 만들기와 지우기는 끝나지 않는 "생성 중"으로 남지 않는다.
#[tokio::test]
async fn an_interrupted_task_is_told() {
    let b = start().await;
    let half: S3Bucket = Resource::new("half", BucketSpec::default());
    b.env.cluster.create(&half).await.unwrap();
    b.stats(0, 0);
    b.keep(async || b.bucket("half").status.error.is_some())
        .await;
    let error = b.bucket("half").status.error.unwrap();
    assert!(error.contains("stopped before it finished"), "{error}");
    let task = b.done(b.patch("/buckets/half", json!({})).await).await;
    assert_eq!(state(&task), OK, "{task}");
    assert_eq!(b.bucket("half").status.error, None);
}

/// 비밀 키는 만든 응답에 한 번만 있다: 버킷·Task·이력·감사·매니페스트·Raft와 명령 줄 어디에도 없다.
#[tokio::test]
async fn the_secret_is_returned_once() {
    let b = start().await;
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
    let url = format!("{}/api/v1/buckets/logs/keys", b.env.base);
    let request = b.admin.http.post(url).json(&json!({ "name": "app" }));
    let reply = request.bearer_auth(b.admin.token.as_deref().unwrap());
    let reply = reply.send().await.unwrap();
    assert_eq!(reply.status(), StatusCode::CREATED);
    assert_eq!(reply.headers()["cache-control"], "no-store");
    let made: Value = reply.json().await.unwrap();
    let key = b.find("logs", "app");
    assert_eq!(made["secret_key"], secret(&key.uid));
    assert_eq!(made["access_key"].as_str(), key.access_key.as_deref());
    assert_eq!(key.created_by, "admin");
    assert!(b.policy("logs").contains(&key.uid));
    b.admin
        .post("/buckets/logs/keys/app/rotate", json!({}))
        .await;

    let id = b.bucket("logs").id;
    for path in [
        "/buckets".to_string(),
        "/buckets/logs".into(),
        "/tasks".into(),
        "/audit".into(),
        format!("/history?resource={id}"),
        "/manifests?kinds=S3Bucket".into(),
    ] {
        let (_, body) = b.admin.get(&path).await;
        assert!(!body.to_string().contains(SECRET), "{path}: {body}");
    }
    let lines = b.rgw.lines.lock().unwrap().join("\n");
    assert!(!lines.contains(SECRET), "{lines}");
    fn files(dir: PathBuf, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => files(path, out),
                false => out.push(path),
            }
        }
    }
    let mut found = Vec::new();
    files(b.dir.path().join("audit"), &mut found);
    assert!(!found.is_empty());
    for file in found {
        let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
        assert!(text.contains("key-create logs app"), "{text}");
        assert!(!text.contains(SECRET), "{}", file.display());
    }
}

/// 끈 키는 정책에서 빠지고 사용자가 정지된다. 다시 켜면 둘 다 돌아온다. 지운 키는 사용자부터 없어진다.
#[tokio::test]
async fn a_disabled_key_is_stopped_twice() {
    let b = start().await;
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
    b.key("logs", json!({ "name": "app", "sources": ["10.0.0.0/8"] }))
        .await;
    let uid = b.find("logs", "app").uid;
    for (body, on) in [
        (json!({ "disabled": true }), false),
        (json!({ "access": "read_only", "disabled": false }), true),
    ] {
        let task = b.patch("/buckets/logs/keys/app", body).await;
        assert_eq!(state(&b.done(task).await), OK);
        assert_eq!(b.users()[&uid], on);
        assert_eq!(b.policy("logs").contains(&uid), on);
    }
    let (status, body) = b
        .patch("/buckets/logs/keys/app", json!({ "expires_at": 1 }))
        .await;
    assert_eq!((status.as_u16(), code(&body)), (400, "invalid_bucket"));
    let (status, _) = b.patch("/buckets/logs/keys/none", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let task = b.admin.delete("/buckets/logs/keys/app").await;
    assert_eq!(state(&b.done(task).await), OK);
    assert!(!b.users().contains_key(&uid));
    assert!(!b.policy("logs").contains(&uid));
    assert!(b.bucket("logs").spec.keys.is_empty());
}

/// 교체: 새 키가 이름을 갖고 옛 키는 겹침 동안만 산다. 옛 키의 기한이 더 이르면 그대로다.
#[tokio::test]
async fn rotating_keeps_the_old_key_for_the_overlap() {
    const HOUR: u64 = 3600 * 1000;
    let b = start().await;
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
    let now = orbivisor_types::task::now_ms();
    let soon = now + HOUR;
    b.key("logs", json!({ "name": "app", "access": "write_only" }))
        .await;
    b.key("logs", json!({ "name": "short", "expires_at": soon }))
        .await;
    let before = b.find("logs", "app");
    let rotate = async |name: &str, body: Value| {
        let path = format!("/buckets/logs/keys/{name}/rotate");
        b.admin.post(&path, body).await
    };
    let (status, body) = rotate("app", json!({ "overlap_hours": 169 })).await;
    assert_eq!((status.as_u16(), code(&body)), (400, "invalid_bucket"));
    let (status, made) = rotate("app", json!({ "overlap_hours": 2 })).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let (new, old) = (b.find("logs", "app"), b.find("logs", "app-old"));
    assert_eq!(made["secret_key"], secret(&new.uid));
    assert_eq!((new.access, new.expires_at), (before.access, None));
    assert!(!new.replaced && old.replaced);
    assert_eq!(old.uid, before.uid);
    let left = old.expires_at.unwrap() - now;
    assert!((2 * HOUR..2 * HOUR + 60_000).contains(&left), "{left}");
    assert_eq!(made["old_expires_at"], json!(old.expires_at));
    let policy = b.policy("logs");
    assert!(policy.contains(&new.uid) && policy.contains(&old.uid));
    // 물러난 키를 끝없이 되살리지 못한다. 앞당기는 것은 된다.
    for expires in [Value::Null, json!(now + 169 * HOUR)] {
        let body = json!({ "expires_at": expires });
        let (status, body) = b.patch("/buckets/logs/keys/app-old", body).await;
        let want = (409, "bucket_key_replaced");
        assert_eq!((status.as_u16(), code(&body)), want, "{body}");
    }
    let body = json!({ "expires_at": now + HOUR });
    let task = b.done(b.patch("/buckets/logs/keys/app-old", body).await);
    assert_eq!(state(&task.await), OK);
    let (status, body) = rotate("app", json!({})).await;
    let want = (409, "bucket_key_replacing");
    assert_eq!((status.as_u16(), code(&body)), want);

    let (status, made) = rotate("short", json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    // 겹치는 시간보다 먼저 만료된다.
    assert_eq!(made["old_expires_at"], json!(soon));
    assert_eq!(b.find("logs", "short-old").expires_at, Some(soon));
    let fresh = b.find("logs", "short").expires_at.unwrap();
    assert!((soon..soon + 60_000).contains(&fresh));

    // 겹침이 없으면 옛 키는 곧바로 멈춘다.
    b.key("logs", json!({ "name": "now" })).await;
    let (status, _) = rotate("now", json!({ "overlap_hours": 0 })).await;
    assert_eq!(status, StatusCode::CREATED);
    let old = b.find("logs", "now-old").uid;
    assert!(!b.policy("logs").contains(&old));
    assert!(!b.users()[&old]);
}

/// 교체하는 동안 막은 키는 새 키로 되살아나지 않는다. 그사이 지웠으면 교체도 없던 일이 된다.
#[tokio::test]
async fn rotating_follows_what_happened_meanwhile() {
    let b = start().await;
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
    b.key("logs", json!({ "name": "app" })).await;
    b.key("logs", json!({ "name": "gone" })).await;
    *b.rgw.slow.lock().unwrap() = Duration::from_millis(1500);
    let meanwhile = async |name: &str, change: Value| {
        let path = format!("/buckets/logs/keys/{name}");
        let rotate = format!("{path}/rotate");
        let change = async {
            while !b
                .bucket("logs")
                .spec
                .keys
                .iter()
                .any(|k| k.name == format!("{name}-new"))
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            match change {
                Value::Null => b.admin.delete(&path).await,
                body => b.patch(&path, body).await,
            }
        };
        let (rotated, changed) = tokio::join!(b.admin.post(&rotate, json!({})), change);
        assert_eq!(changed.0, StatusCode::ACCEPTED, "{}", changed.1);
        rotated
    };
    let (status, made) = meanwhile("app", json!({ "disabled": true })).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert!(b.find("logs", "app").disabled && b.find("logs", "app-old").disabled);
    assert!(!b.policy("logs").contains(&b.find("logs", "app").uid));
    let (status, body) = meanwhile("gone", Value::Null).await;
    assert_eq!((status.as_u16(), code(&body)), (409, "conflict"), "{body}");
}

/// Ceph에 닿지 못하면 키를 만들지 않는다. 사용자의 이름은 남아 되돌리는 에이전트가 지운다. 50개를 넘지 못하고 이름은 하나뿐이다.
#[tokio::test]
async fn a_key_that_cannot_be_made_has_no_power() {
    let b = start().await;
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
    b.rgw.down.store(true, Ordering::SeqCst);
    let new = |name: &str| json!({ "name": name });
    let (status, body) = b.admin.post("/buckets/logs/keys", new("app")).await;
    assert_eq!((status.as_u16(), code(&body)), (503, "ceph_unreachable"));
    assert_eq!(b.find("logs", "app").access_key, None);
    b.rgw.down.store(false, Ordering::SeqCst);
    let (status, body) = b.admin.post("/buckets/logs/keys", new("app")).await;
    assert_eq!((status.as_u16(), code(&body)), (409, "bucket_key_exists"));

    let mut spec = b.bucket("logs").spec;
    let one = spec.keys.pop().unwrap();
    spec.keys = (0..50)
        .map(|i| BucketKey {
            name: format!("k{i}"),
            ..one.clone()
        })
        .collect();
    let id = b.bucket("logs").id;
    let write = b
        .env
        .cluster
        .update_spec(id, None, Default::default(), &spec);
    write.await.unwrap();
    let (status, body) = b.admin.post("/buckets/logs/keys", new("k50")).await;
    assert_eq!((status.as_u16(), code(&body)), (400, "invalid_bucket"));
    assert!(body["message"].as_str().unwrap().contains("50"), "{body}");
}

/// 권한: 버킷은 그 폴더의 `storage.allocate`, 키는 `bucket.keys`다. 볼 수 없는 버킷은 없는 것과 같고, 이미 있는 이름은 이름만 말한다.
#[tokio::test]
async fn buckets_follow_their_folder() {
    let b = start().await;
    let (mine, theirs) = (
        b.folder("mine", Value::Null).await,
        b.folder("theirs", Value::Null).await,
    );
    let role = json!({
        "name": "bucket-maker", "privileges": ["system.read", "storage.allocate"],
    });
    let (status, role) = b.admin.post("/access-roles", role).await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let alice = b.env.user("alice", "none").await;
    let (_, users) = b.admin.get("/users").await;
    let users = users["items"].as_array().unwrap();
    let id = &users.iter().find(|u| u["name"] == "alice").unwrap()["id"];
    let grant = json!({
        "principal": { "type": "user", "id": id },
        "role": { "type": "custom", "id": role["id"] },
        "target": { "type": "folder", "id": mine },
    });
    let (status, grant) = b.admin.post("/grants", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    assert_eq!(
        state(&b.make("hidden", json!({ "folder": theirs })).await),
        OK
    );

    let body = |name: &str, folder: &Value| json!({ "name": name, "spec": { "folder": folder } });
    let (status, _) = alice.post("/buckets", body("x-1", &theirs)).await;
    assert!(matches!(status.as_u16(), 403 | 404), "{status}");
    let (status, task) = alice.post("/buckets", body("logs", &mine)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    // 폴더 권한만으로도 제 작업이 끝나기를 기다린다.
    assert_eq!(state(&alice.wait_task(&task).await), OK);
    let (_, list) = alice.get("/buckets").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    let (status, _) = alice.get("/buckets/hidden").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = alice.post("/buckets", body("hidden", &mine)).await;
    assert_eq!((status.as_u16(), code(&body)), (409, "name_taken"));
    assert!(!body.to_string().contains(theirs.as_str().unwrap()));
    let (status, body) = alice
        .post("/buckets/logs/keys", json!({ "name": "app" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, connection) = alice.get("/buckets/logs/connection").await;
    assert_eq!(status, StatusCode::OK);
    let endpoint = format!("https://s3.example.com:{}", b.gateway.port());
    assert_eq!(connection["endpoint"], endpoint);
    assert!(connection["ca_pem"].as_str().unwrap().contains("BEGIN"));
    let (status, _) = b.admin.get("/buckets/nothing/connection").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// 디스크 할당량이 있는 폴더에서는 크기 제한이 있어야 하고, 그 제한이 폴더의 몫이다.
#[tokio::test]
async fn a_quota_folder_needs_a_size() {
    let b = start().await;
    let folder = b.folder("team", json!({ "disk_bytes": 4u64 << 30 })).await;
    let new = |name: &str, size: Value| json!({ "name": name, "spec": { "folder": folder, "quota_bytes": size } });
    let body = json!({ "name": "aaa", "spec": { "folder": folder } });
    let (status, body) = b.admin.post("/buckets", body).await;
    assert_eq!(
        (status.as_u16(), code(&body)),
        (409, "bucket_limit_required")
    );
    let task = b
        .admin
        .post("/buckets", new("aaa", json!(3u64 << 30)))
        .await;
    assert_eq!(state(&b.done(task).await), OK);
    let (status, body) = b
        .admin
        .post("/buckets", new("bbb", json!(2u64 << 30)))
        .await;
    assert_eq!((status.as_u16(), code(&body)), (409, "quota_exceeded"));
    let (status, body) = b
        .patch("/buckets/aaa", json!({ "quota_bytes": null }))
        .await;
    assert_eq!(
        (status.as_u16(), code(&body)),
        (409, "bucket_limit_required")
    );

    assert_eq!(state(&b.make("free", json!({})).await), OK);
    let quota = json!({ "disk_bytes": 1u64 << 40 });
    let other = b.folder("other", Value::Null).await;
    let free = b.bucket("free").id;
    let path = format!("/folders/{}/members", other.as_str().unwrap());
    let body = json!({ "items": [{ "kind": "s3-bucket", "key": free }] });
    let (status, moved) = b.admin.post(&path, body).await;
    assert!(status.is_success(), "{moved}");
    assert_eq!(json!(b.bucket("free").spec.folder), other);
    let path = format!("/folders/{}", other.as_str().unwrap());
    let (status, body) = b.patch(&path, json!({ "quota": quota })).await;
    assert_eq!(
        (status.as_u16(), code(&body)),
        (409, "bucket_limit_required"),
        "{body}"
    );
}

/// 잘못된 이름과 키를 적은 만들기는 거절하고, 옛 노드가 있거나 게이트웨이가 답하지 않으면 받지 않는다.
#[tokio::test]
async fn bad_requests_are_refused() {
    let b = start().await;
    let new = |name: &str, spec: Value| json!({ "name": name, "spec": spec });
    let key = json!([{ "name": "a", "uid": "ork-1", "created_by": "x", "created_at": 1 }]);
    for body in [
        new("ab", json!({})),
        new("a.b.c", json!({})),
        // id로 읽히는 이름
        new("0198d3a2-5b7e-7c10-8f00-000000000001", json!({})),
        new("logs", json!({ "keys": key })),
        new("logs", json!({ "lifecycle": { "expire_days": 0 } })),
    ] {
        let (status, answer) = b.admin.post("/buckets", body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {answer}");
    }
    let ceph = b.env.cluster.get_by_name::<CephSpec>(CEPH_NAME);
    let ceph = ceph.unwrap().unwrap();
    let mut status = ceph.status.clone();
    status.rgw_down = status.rgw.clone();
    let write = b.env.cluster.update_status::<CephSpec>(ceph.id, &status);
    write.await.unwrap();
    let (status, body) = b.admin.post("/buckets", new("logs", json!({}))).await;
    assert_eq!((status.as_u16(), code(&body)), (409, "s3_gateway_offline"));
    b.env.without_feature("s3-buckets").await;
    let (status, body) = b.admin.post("/buckets", new("logs", json!({}))).await;
    assert_eq!((status.as_u16(), code(&body)), (409, "cluster_upgrading"));
}

/// 선언형(`S3Bucket`): 폴더는 이름으로, 접근 키는 없이 오간다. 키가 있는 버킷에 다시 적용해도 키가 남는다.
#[tokio::test]
async fn buckets_are_declared_without_their_keys() {
    let b = start().await;
    b.folder("team", Value::Null).await;
    let doc = |spec: Value| {
        json!({ "documents": [{
            "apiVersion": "orbivisor.io/v1", "kind": "S3Bucket",
            "metadata": { "name": "logs", "folder": "/team" }, "spec": spec,
        }]})
    };
    let apply = async |spec: Value| {
        let (status, started) = b.admin.post("/apply", doc(spec)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{started}");
        let task = b.admin.wait_task(&started["task"]).await;
        assert_eq!(state(&task), OK, "{task}");
    };
    let plan = async |spec: Value| b.admin.post("/apply?dry_run=true", doc(spec)).await.1;
    apply(json!({ "lock_days": 7 })).await;
    assert!(b.bucket("logs").spec.folder.is_some());
    b.key("logs", json!({ "name": "app" })).await;
    let same = plan(json!({ "lock_days": 7 })).await;
    assert_eq!(same["summary"]["unchanged"], 1, "{same}");
    apply(json!({ "lock_days": 9, "quota_objects": 5 })).await;
    let spec = b.bucket("logs").spec;
    assert_eq!((spec.lock_days, spec.keys.len()), (Some(9), 1));
    for spec in [json!({}), json!({ "lock_days": null })] {
        let plan = plan(spec).await;
        // 적지 않은 칸은 지금 값이 남고, 잠금을 끄는 것은 막힌다.
        let blocked = plan["summary"]["blocked"].as_u64().unwrap();
        assert!(blocked <= 1, "{plan}");
    }
    let (_, body) = b
        .admin
        .post(
            "/apply?dry_run=true",
            doc(json!({ "keys": [{ "name": "x" }] })),
        )
        .await;
    assert!(body.to_string().contains("access keys"), "{body}");
    let (_, list) = b.admin.get("/manifests?kinds=S3Bucket").await;
    let text = list.to_string();
    assert!(text.contains("\"folder\":\"/team\""), "{text}");
    assert!(
        !text.contains("\"keys\"") && !text.contains("ork-"),
        "{text}"
    );

    // 지운 버킷을 이력에서 되살리면 객체와 접근 키 없이 돌아온다고 알린다.
    let id = b.bucket("logs").id;
    let (_, rows) = b.admin.get("/history/s3-bucket/logs").await;
    let revision = &rows["items"][0]["revision"];
    let task = b.done(b.admin.delete("/buckets/logs").await).await;
    assert_eq!(state(&task), OK, "{task}");
    let body = json!({ "revision": revision, "dry_run": true });
    let path = format!("/history/s3-bucket/{id}/restore");
    let (status, plan) = b.admin.post(&path, body).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert!(plan.to_string().contains("objects_not_restored"), "{plan}");
}

/// 관리자는 쓰는 크기를 적고, 손으로 바꾼 정책과 제한을 되돌려 감사에 한 번 남긴다. 스펙대로면 아무것도 다시 쓰지 않는다.
#[tokio::test]
async fn drift_is_put_back_and_recorded() {
    let b = start().await;
    assert_eq!(
        state(&b.make("logs", json!({ "quota_bytes": 1u64 << 30 })).await),
        OK
    );
    b.key("logs", json!({ "name": "app" })).await;
    b.stats(4096, 1 << 30);
    let applied = |b: &Buckets| b.bucket("logs").status.applied_at;
    let first = applied(&b);
    b.keep(async || applied(&b) != first).await;
    let status = b.bucket("logs").status;
    assert_eq!((status.used_bytes, status.objects), (Some(4096), Some(3)));
    assert_eq!(b.kept().await, []);
    let quota = "radosgw-admin quota set --quota-scope=bucket --bucket=logs";
    let quotas = b.count(quota);

    let policy = b.policy("logs");
    b.gateway.with("logs", |b| {
        b.documents.insert("policy".into(), "{}".into());
    });
    b.stats(4096, 5 << 30);
    // 되돌린 뒤에 적으므로 기록을 기다린다.
    b.keep(async || !b.kept().await.is_empty()).await;
    assert!(b.count(quota) > quotas);
    assert_eq!(b.policy("logs"), policy);
    b.stats(4096, 1 << 30);
    let kept = b.kept().await;
    assert_eq!(kept[0].0, "bucket.put-back", "{kept:?}");
    assert!(kept[0].1.ends_with("policy, quota"), "{kept:?}");
}

/// 만들다 만 키와 겹침이 끝난 옛 키는 사용자와 함께 지운다. 기한이 지난 키는 남기되 그 때문에 바뀐 정책을 손으로 바꾼 것으로 적지 않는다.
#[tokio::test]
async fn finished_keys_are_removed() {
    let b = start().await;
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
    for name in ["app", "ended", "half", "young"] {
        b.key("logs", json!({ "name": name })).await;
    }
    let path = "/buckets/logs/keys/app/rotate";
    let (status, _) = b.admin.post(path, json!({ "overlap_hours": 1 })).await;
    assert_eq!(status, StatusCode::CREATED);
    b.stats(0, 0);
    let mut spec = b.bucket("logs").spec;
    let gone: Vec<String> = ["app-old", "half"].map(|n| b.find("logs", n).uid).into();
    let now = orbivisor_types::task::now_ms();
    for key in &mut spec.keys {
        match key.name.as_str() {
            "app-old" | "ended" => key.expires_at = Some(now),
            "half" => (key.access_key, key.created_at) = (None, now - 600_000),
            "young" => key.access_key = None,
            _ => {}
        }
    }
    let id = b.bucket("logs").id;
    let write = b
        .env
        .cluster
        .update_spec(id, None, Default::default(), &spec);
    write.await.unwrap();
    let ended = b.find("logs", "ended").uid;
    b.keep(async || b.bucket("logs").spec.keys.len() == 3 && !b.policy("logs").contains(&ended))
        .await;
    let left: Vec<String> = b
        .bucket("logs")
        .spec
        .keys
        .into_iter()
        .map(|k| k.name)
        .collect();
    assert_eq!(left, ["ended", "young", "app"]);
    assert!(gone.iter().all(|uid| !b.users().contains_key(uid)));
    let mut kept = b.kept().await;
    kept.sort();
    let action = "bucket.key-removed".to_string();
    let want = [
        (
            action.clone(),
            "removed the rotated access key app-old".into(),
        ),
        (action, "removed the unfinished access key half".into()),
    ];
    assert_eq!(kept, want);
}

/// 다른 게이트웨이가 먼저면 이 노드는 아무것도 하지 않는다. 게이트웨이에서 사라진 버킷은 까닭을 상태에 적는다.
#[tokio::test]
async fn only_the_first_answering_gateway_reconciles() {
    let b = start().await;
    assert_eq!(state(&b.make("logs", json!({})).await), OK);
    b.stats(1, 0);
    let ceph = b.env.cluster.get_by_name::<CephSpec>(CEPH_NAME);
    let ceph = ceph.unwrap().unwrap();
    let mut down = ceph.status.clone();
    down.rgw_down = down.rgw.clone();
    let write = b.env.cluster.update_status::<CephSpec>(ceph.id, &down);
    write.await.unwrap();
    let mut rounds = 0;
    b.keep(async || {
        rounds += 1;
        rounds > 10
    })
    .await;
    assert_eq!(b.count("radosgw-admin bucket stats"), 0);
    assert_eq!(b.bucket("logs").status.used_bytes, None);

    let write = b
        .env
        .cluster
        .update_status::<CephSpec>(ceph.id, &ceph.status);
    write.await.unwrap();
    b.gateway.remove("logs");
    b.keep(async || b.bucket("logs").status.error.is_some())
        .await;
}
