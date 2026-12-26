//! opld 프로세스를 띄우고 oplctl(라이브러리)로 조작하는 하네스.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use tempfile::TempDir;

pub const WAIT: Duration = Duration::from_secs(30);

/// 파일 풀 디렉터리에 남은 것들의 이름. 노드가 풀 확인 때 만드는 가져오기 폴더(`import/`, 계획 97)는 뺀다.
pub fn pool_left(dir: &std::path::Path) -> Vec<std::ffi::OsString> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n != orbivisor_types::node::IMPORT_DIR)
        .collect()
}

pub struct Daemon {
    pub name: String,
    pub dir: TempDir,
    pub port: u16,
    pub cluster_port: u16,
    /// 위트니스(설정 `witness = true`)는 HTTPS API를 열지 않는다.
    pub witness: bool,
    child: Option<Child>,
    /// `cluster init`이 출력한 것
    pub admin_password: Option<String>,
    pub ca_fingerprint: Option<String>,
    pub join_url: Option<String>,
    /// 있으면 opld에 `NOTIFY_SOCKET`으로 준다(systemd 알림 시험).
    pub notify_socket: Option<PathBuf>,
    /// 있으면 이 시험 빌드의 orbivisord 대신 이 실행 파일을 띄운다(업그레이드 시험의 앞 판).
    pub binary: Option<PathBuf>,
    /// `[hypervisor] qemu_user`(계획 98-5)
    qemu_user: String,
    /// opld에 더 줄 환경 변수(다음 `start`부터 — 시험 전용 변수, 계획 92-5)
    pub env: Vec<(String, String)>,
}

/// 비어 있는 포트를 하나 고른다. 운영체제의 임시 포트 범위(Linux 32768~60999, macOS 49152~65535)
/// 밖인 20000~31999에서 시험 프로세스마다 다른 구간을 차례로 나눠 준다 — 임시 포트로 받은 번호는
/// 돌려준 뒤 다른 시험의 나가는 연결이 다시 가져갈 수 있어, opld가 그 포트를 열 때 가끔
/// "Address already in use"가 났다.
pub fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let base = 20000 + (std::process::id() % 24) as u16 * 500;
    loop {
        let port = base + NEXT.fetch_add(1, Ordering::Relaxed) % 500;
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

impl Daemon {
    /// 유닉스 소켓 경로 길이 제한 때문에 /tmp 아래 짧은 경로를 쓴다.
    pub fn new(name: &str, extra_config: &str) -> Self {
        // systemd가 있는 Linux(CI)에서만 `ORBIVISOR_TEST_SYSTEMD=1`로 QEMU를 스코프로 감싼다.
        let systemd_scope = std::env::var_os("ORBIVISOR_TEST_SYSTEMD").is_some();
        Self::with_hypervisor(
            name,
            extra_config,
            &format!("systemd_scope = {systemd_scope}"),
        )
    }

    /// `[hypervisor]` 절의 내용을 정해 만든다.
    pub fn with_hypervisor(name: &str, extra_config: &str, hypervisor: &str) -> Self {
        // 데이터 디렉터리를 둘 곳(기본 /tmp). 규모 시험(계획 112)은 데몬 수십 개의 fsync가 한 디스크에 몰리지 않게 RAM 디스크를 준다.
        let base = std::env::var_os("ORBIVISOR_TEST_TMPDIR").unwrap_or_else(|| "/tmp".into());
        let dir = tempfile::Builder::new()
            .prefix("opl")
            .tempdir_in(base)
            .unwrap();
        let port = free_port();
        let cluster_port = free_port();
        let share = orbivisor_types::legacy::env("QEMU_SHARE")
            .unwrap_or_else(|| "/opt/homebrew/share/qemu".into());
        // VM QEMU가 내릴 사용자(계획 98-5): 그 사용자를 만든 CI(`linux-kvm`, root)만 `ORBIVISOR_TEST_QEMU_USER`로 준다.
        // 줄은 띄울 때 `write_qemu_user`가 넣는다.
        let qemu_user = std::env::var("ORBIVISOR_TEST_QEMU_USER").unwrap_or_default();
        let config = format!(
            "name = \"{name}\"\naddress = \"127.0.0.1\"\nlisten = \"127.0.0.1:{port}\"\n\
             cluster_listen = \"127.0.0.1:{cluster_port}\"\ncontrol_socket = \"{sock}\"\n\
             data_dir = \"{data}\"\nrun_dir = \"{run}\"\nqemu_share_dir = \"{share}\"\n{extra_config}\n\
             [hypervisor]\n{hypervisor}\n[updates]\nenabled = false\n",
            sock = dir.path().join("opld.sock").display(),
            data = dir.path().join("data").display(),
            run = dir.path().join("run").display(),
        );
        std::fs::write(dir.path().join("opld.toml"), config).unwrap();
        Self {
            name: name.into(),
            dir,
            port,
            cluster_port,
            witness: false,
            child: None,
            admin_password: None,
            ca_fingerprint: None,
            join_url: None,
            notify_socket: None,
            binary: None,
            qemu_user,
            env: Vec::new(),
        }
    }

    /// 위트니스. QEMU가 없어도 돌아야 하므로 `qemu_binary`는 없는 파일을 가리킨다.
    pub fn witness(name: &str) -> Self {
        let mut d = Self::with_hypervisor(
            name,
            "witness = true",
            "qemu_binary = \"/nonexistent/qemu-system\"",
        );
        d.witness = true;
        d
    }

    pub fn server(&self) -> String {
        format!("https://127.0.0.1:{}", self.port)
    }

    pub fn data_dir(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn socket(&self) -> String {
        self.path("opld.sock").display().to_string()
    }

    /// 설정의 `[hypervisor] qemu_user` 줄을 띄울 판에 맞춘다. 앞 판(`old`, 업그레이드 시험)은 그 칸(계획 98-5)을 모르는
    /// 칸으로 거절하므로 뺀다.
    pub fn write_qemu_user(&self, old: bool) {
        let path = self.path("opld.toml");
        let config = std::fs::read_to_string(&path).unwrap();
        let line = format!("qemu_user = \"{}\"\n", self.qemu_user);
        let config = match (old, config.contains(&line)) {
            (true, true) => config.replacen(&line, "", 1),
            (false, false) => {
                config.replacen("[hypervisor]\n", &format!("[hypervisor]\n{line}"), 1)
            }
            _ => config,
        };
        std::fs::write(&path, config).unwrap();
    }

    /// opld 프로세스를 띄운다(`binary`가 있으면 그것, 로그는 `opld.log`에 덧붙인다).
    fn spawn(&mut self) {
        assert!(self.child.is_none());
        self.write_qemu_user(self.binary.is_some());
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path("opld.log"))
            .unwrap();
        let mut command = match &self.binary {
            Some(binary) => Command::new(binary),
            None => Command::new(env!("CARGO_BIN_EXE_orbivisord")),
        };
        command
            .arg("--config")
            .arg(self.path("opld.toml"))
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        match &self.notify_socket {
            Some(path) => command.env("NOTIFY_SOCKET", path),
            None => command.env_remove("NOTIFY_SOCKET"),
        };
        command.envs(self.env.iter().map(|(k, v)| (k, v)));
        self.child = Some(command.spawn().unwrap());
    }

    /// opld를 띄우고 제어 소켓이 응답할 때까지 기다린다. 멤버였던 노드면 API까지 기다린다(위트니스는
    /// 멤버가 될 때까지만).
    pub async fn start(&mut self) {
        self.spawn();
        let member = self.data_dir().join("pki").exists();
        self.wait_until(|status| status.is_some_and(|s| !member || s["state"] == "member"))
            .await;
        if member && !self.witness {
            self.wait_api().await;
        }
    }

    /// 멤버였던 노드를 띄운다. API가 응답하면 `None`, 그 전에 opld가 끝나면(시작을 거절함) 그 종료 상태다.
    /// 장애 주입 시험(계획 79)이 망가진 데이터 디렉터리로 다시 켤 때 쓴다.
    pub async fn start_or_exit(&mut self) -> Option<std::process::ExitStatus> {
        self.spawn();
        let http = reqwest::Client::builder()
            .tls_danger_accept_invalid_certs(true)
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let url = format!("{}/api/v1/auth/whoami", self.server());
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.as_mut().unwrap().try_wait().unwrap() {
                self.child = None;
                return Some(status);
            }
            if let Ok(resp) = http.get(&url).send().await
                && resp.status() == reqwest::StatusCode::UNAUTHORIZED
            {
                return None;
            }
            assert!(
                Instant::now() < deadline,
                "opld neither started nor exited:\n{}",
                self.log()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// SIGSTOP(`true`)·SIGCONT(`false`). 멈춘 동안 이 프로세스의 시간만 흐르지 않는다(시계가 앞으로 건너뛴 것처럼 보인다).
    pub fn pause(&self, stop: bool) {
        let child = self.child.as_ref().unwrap();
        let signal = if stop {
            rustix::process::Signal::STOP
        } else {
            rustix::process::Signal::CONT
        };
        rustix::process::kill_process(rustix::process::Pid::from_child(child), signal).unwrap();
    }

    /// 제어 소켓의 상태(`GET /v1/status`)가 `ready`를 만족할 때까지 기다린다.
    async fn wait_until(&mut self, ready: impl Fn(Option<&serde_json::Value>) -> bool) {
        let http = reqwest::Client::builder()
            .unix_socket(self.path("opld.sock"))
            .build()
            .unwrap();
        let deadline = Instant::now() + WAIT;
        loop {
            let status = match http.get("http://opld/v1/status").send().await {
                Ok(resp) => resp.json::<serde_json::Value>().await.ok(),
                Err(_) => None,
            };
            if ready(status.as_ref()) {
                return;
            }
            if let Some(status) = self.child.as_mut().unwrap().try_wait().unwrap() {
                panic!("opld exited with {status}:\n{}", self.log());
            }
            assert!(
                Instant::now() < deadline,
                "opld did not get ready:\n{}",
                self.log()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// API가 HTTPS로 응답할 때까지 기다린다.
    async fn wait_api(&mut self) {
        let http = reqwest::Client::builder()
            .tls_danger_accept_invalid_certs(true)
            .build()
            .unwrap();
        let url = format!("{}/api/v1/auth/whoami", self.server());
        let deadline = Instant::now() + WAIT;
        loop {
            if let Ok(resp) = http.get(&url).send().await
                && resp.status() == reqwest::StatusCode::UNAUTHORIZED
            {
                return;
            }
            if let Some(status) = self.child.as_mut().unwrap().try_wait().unwrap() {
                panic!("opld exited with {status}:\n{}", self.log());
            }
            assert!(
                Instant::now() < deadline,
                "API did not start:\n{}",
                self.log()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// `oplctl cluster init --no-sdn`으로 새 클러스터를 만들고 출력(비밀번호, CA 지문, 조인 URL)을 기억한다.
    pub async fn init(&mut self, cluster: &str) -> String {
        self.init_with(cluster, &["--no-sdn", "--unlocked-ca"])
            .await
    }

    /// `oplctl cluster init`(SDN 기본 켬, 계획 92) — 출력은 [`Self::init`]과 같이 기억한다.
    pub async fn init_sdn(&mut self, cluster: &str) -> String {
        self.init_with(cluster, &["--unlocked-ca"]).await
    }

    /// 사용자가 하듯 CA 키를 잠그고 만든다. 복구 코드를 돌려준다. 첫 합류 URL은 없다.
    pub async fn init_locked(&mut self, cluster: &str) -> String {
        let out = self.init_with(cluster, &["--no-sdn"]).await;
        out.lines()
            .find_map(|l| Some(l.trim()).filter(|l| l.starts_with("OCA1-")))
            .unwrap_or_else(|| panic!("no recovery code in {out}"))
            .to_string()
    }

    async fn init_with(&mut self, cluster: &str, extra: &[&str]) -> String {
        let socket = self.socket();
        let mut args = vec!["cluster", "init", "--name", cluster];
        args.extend_from_slice(extra);
        args.extend_from_slice(&["--socket", &socket]);
        let out = self.ctl(&args).await.unwrap();
        let field = |prefix: &str| {
            out.lines()
                .find_map(|l| l.trim().strip_prefix(prefix).map(str::to_string))
                .unwrap_or_else(|| panic!("no {prefix:?} in {out}"))
        };
        self.admin_password = Some(field("admin password (shown only once): "));
        self.ca_fingerprint = Some(field("CA fingerprint: "));
        self.join_url = out.lines().find_map(|l| {
            let l = l.trim();
            l.starts_with("opl-join://").then(|| l.to_string())
        });
        self.wait_api().await;
        out
    }

    /// `oplctl cluster join`. 위트니스는 API가 없으니 제어 소켓이 멤버라고 알릴 때까지 기다린다.
    pub async fn join(&mut self, url: &str) -> anyhow::Result<String> {
        let socket = self.socket();
        let out = self
            .ctl(&["cluster", "join", url, "--socket", &socket])
            .await?;
        if self.witness {
            self.wait_until(|status| status.is_some_and(|s| s["state"] == "member"))
                .await;
        } else {
            self.wait_api().await;
        }
        Ok(out)
    }

    /// SIGTERM을 보내고 끝나기를 기다린다.
    pub fn stop(&mut self) {
        let mut child = self.child.take().unwrap();
        rustix::process::kill_process(
            rustix::process::Pid::from_child(&child),
            rustix::process::Signal::TERM,
        )
        .unwrap();
        let status = child.wait().unwrap();
        assert!(
            status.success(),
            "opld exited with {status}:\n{}",
            self.log()
        );
    }

    /// opld가 스스로 끝났으면(시험 빌드의 `[test] host_poweroff = "exit"`) 거두고 다시 띄운다(기다리지 않음 — 가짜 BMC·WoL이
    /// 부른다, 계획 93-8). 아직 돌고 있으면 아무것도 하지 않고 false다.
    pub fn respawn_if_exited(&mut self) -> bool {
        if let Some(child) = self.child.as_mut() {
            if child.try_wait().unwrap().is_none() {
                return false;
            }
            self.child = None;
        }
        self.spawn();
        true
    }

    /// opld가 스스로 끝났는지(돌고 있거나 띄우지 않았으면 false)
    pub fn exited(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|c| c.try_wait().unwrap().is_some())
    }

    /// `start`한 뒤 아직 멈추지 않았는지
    pub fn is_running(&self) -> bool {
        self.child.is_some()
    }

    /// 돌고 있는 opld의 pid
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// kill -9
    pub fn kill(&mut self) {
        let mut child = self.child.take().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.path("opld.log")).unwrap_or_default()
    }

    /// oplctl 명령을 실행한다. 로그인 정보는 이 데몬의 임시 디렉터리에 둔다.
    pub async fn ctl(&self, args: &[&str]) -> anyhow::Result<String> {
        let config = self.path("oplctl.json");
        let mut argv = vec!["oplctl", "--config", config.to_str().unwrap()];
        argv.extend_from_slice(args);
        let mut out = Vec::new();
        orbivisorctl::run(argv, &mut out).await?;
        Ok(String::from_utf8(out).unwrap())
    }

    /// 이 데몬의 API에 admin으로 로그인한다. 비밀번호와 CA 지문은 `init`한 데몬의 것을 쓴다.
    pub async fn login_with(&self, password: &str, ca_fingerprint: &str) {
        let file = self.path("admin-password");
        std::fs::write(&file, password).unwrap();
        let server = self.server();
        self.ctl(&[
            "login",
            "--server",
            &server,
            "--user",
            "admin",
            "--password-file",
            file.to_str().unwrap(),
            "--ca-fingerprint",
            ca_fingerprint,
        ])
        .await
        .unwrap();
    }

    pub async fn login(&self) {
        self.login_with(
            self.admin_password.as_deref().unwrap(),
            self.ca_fingerprint.as_deref().unwrap(),
        )
        .await;
    }

    /// `oplctl -o json`의 결과
    pub async fn ctl_json(&self, args: &[&str]) -> serde_json::Value {
        let mut argv = vec!["-o", "json"];
        argv.extend_from_slice(args);
        serde_json::from_str(&self.ctl(&argv).await.unwrap()).unwrap()
    }

    /// 이 노드가 풀 `pool`을 준비됐다고 알릴 때까지 기다린다. 볼륨 만들기와 배치는 준비된 노드만 고른다.
    pub async fn wait_pool_ready(&self, pool: &str) {
        eventually(&format!("pool {pool} ready on {}", self.name), || async {
            let nodes = self.ctl_json(&["node", "list"]).await;
            nodes.as_array().unwrap().iter().any(|n| {
                n["name"] == self.name.as_str() && n["status"]["pools"][pool]["ready"] == true
            })
        })
        .await;
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // 시험이 실패하면(패닉 중) 임시 디렉터리와 함께 지워질 로그를 남긴다: 끝 40줄은 표준 오류로, 전체는
        // `ORBIVISOR_TEST_LOGS` 디렉터리가 있으면 거기로(CI가 아티팩트로 올린다).
        if std::thread::panicking() {
            let log = self.log();
            let lines: Vec<&str> = log.lines().collect();
            eprintln!(
                "--- {} opld.log (last 40 lines) ---\n{}",
                self.name,
                lines[lines.len().saturating_sub(40)..].join("\n")
            );
            if let Some(dir) = std::env::var_os("ORBIVISOR_TEST_LOGS") {
                let dir = PathBuf::from(dir);
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(
                    dir.join(format!("{}-{}.log", std::process::id(), self.name)),
                    &log,
                );
            }
        }
        // 테스트가 중간에 실패해도 이 데몬이 띄운 QEMU(데몬과 따로 돈다)를 남기지 않는다.
        // 명령줄에 이 임시 디렉터리의 경로가 든 프로세스만 맞는다.
        let _ = Command::new("pkill")
            .arg("-KILL")
            .arg("-f")
            .arg(self.path("run").join("vm").display().to_string())
            .status();
    }
}

/// 조건이 맞을 때까지 다시 확인한다.
pub async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + WAIT;
    while !check().await {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// 템플릿과 연결 복제의 한 흐름(계획 58, 풀마다 같은 단계): 풀 `pool`에 디스크 하나인 VM을 만들어 템플릿으로 바꾸고,
/// 켜기가 거절되는지 본 뒤, 디스크를 늘려 배포하고 켠다. `linked`(풀이 연결 복제를 만듦)면 새 디스크의 `base`가
/// 템플릿 디스크이고, 템플릿 디스크 지우기·되돌리기·실행 중 평탄화가 거절되며, 끈 뒤 평탄화하면 `base`가 없어진다.
/// 아니면(공유 LVM) 전체 복사이고 평탄화는 400이다. 평탄화한 디스크로 다시 켠 뒤 모두 지운다(템플릿 디스크 볼륨까지).
/// 볼륨·VM 이름은 `pool`로 시작한다.
pub async fn linked_clone_flow(d: &Daemon, pool: &str, linked: bool) {
    let (base, tmpl, web) = (
        format!("{pool}-tmpl-root"),
        format!("{pool}-tmpl"),
        format!("{pool}-web"),
    );
    d.ctl(&["volume", "create", &base, "--pool", pool, "--size", "64M"])
        .await
        .unwrap();
    d.ctl(&["vm", "create", &tmpl, "--memory", "256", "--disk", &base])
        .await
        .unwrap();
    let out = d.ctl(&["template", "convert", &tmpl]).await.unwrap();
    assert_eq!(out, format!("vm {tmpl} is now a template\n"));
    let err = d.ctl(&["vm", "start", &tmpl]).await.unwrap_err();
    assert!(err.to_string().ends_with("(vm_is_template)"), "{err}");

    let out = d
        .ctl(&[
            "template",
            "deploy",
            &tmpl,
            "--name",
            &web,
            "--disk-size",
            "disk0=128M",
            "--start",
        ])
        .await
        .unwrap();
    assert_eq!(
        out,
        format!(
            "vm {web} deployed from {tmpl}\nvm {web}: running on {}\n",
            d.name
        )
    );
    let vm = d.ctl_json(&["vm", "get", &web]).await;
    assert_eq!(vm["spec"]["template"], serde_json::Value::Null, "{vm}");
    assert_eq!(vm["status"]["phase"], "running", "{vm}");
    let disk = vm["spec"]["disks"][0]["volume"]
        .as_str()
        .unwrap()
        .to_string();
    let volume = d.ctl_json(&["volume", "get", &disk]).await;
    let base_volume = d.ctl_json(&["volume", "get", &base]).await;
    assert_eq!(volume["spec"]["pool"], pool, "{volume}");
    assert_eq!(volume["spec"]["size_bytes"], 128 << 20, "{volume}");
    if linked {
        assert_eq!(volume["spec"]["base"], base_volume["id"], "{volume}");
        let table = d.ctl(&["template", "list"]).await.unwrap();
        assert!(
            table
                .lines()
                .any(|l| l.split_whitespace().eq([tmpl.as_str(), &base, pool, "1"])),
            "{table}"
        );
        let err = d.ctl(&["volume", "delete", &base]).await.unwrap_err();
        assert!(err.to_string().ends_with("(volume_is_template)"), "{err}");
        let err = d.ctl(&["template", "unconvert", &tmpl]).await.unwrap_err();
        assert!(err.to_string().ends_with("(template_in_use)"), "{err}");
        let err = d.ctl(&["volume", "flatten", &disk]).await.unwrap_err();
        assert!(err.to_string().ends_with("(vm_running)"), "{err}");
    } else {
        assert_eq!(volume["spec"]["base"], serde_json::Value::Null, "{volume}");
    }

    d.ctl(&["vm", "stop", &web, "--force"]).await.unwrap();
    if linked {
        let out = d.ctl(&["volume", "flatten", &disk]).await.unwrap();
        assert_eq!(out, format!("volume {disk} flattened\n"));
        let volume = d.ctl_json(&["volume", "get", &disk]).await;
        assert_eq!(volume["spec"]["base"], serde_json::Value::Null, "{volume}");
    } else {
        let err = d.ctl(&["volume", "flatten", &disk]).await.unwrap_err();
        assert!(err.to_string().contains("is not a linked clone"), "{err}");
    }
    let out = d.ctl(&["vm", "start", &web]).await.unwrap();
    assert!(out.contains(&format!("vm {web}: start done")), "{out}");
    d.ctl(&["vm", "stop", &web, "--force"]).await.unwrap();
    d.ctl(&["vm", "delete", &web]).await.unwrap();
    d.ctl(&["volume", "delete", &disk]).await.unwrap();
    let out = d.ctl(&["template", "delete", &tmpl]).await.unwrap();
    assert_eq!(
        out,
        format!("template {tmpl} deleted (its disk volumes are kept)\n")
    );
    d.ctl(&["volume", "delete", &base]).await.unwrap();
}
