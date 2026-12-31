//! 명령을 받아 답하는 에이전트(상태: 파일 핸들, `guest-exec` 자식, 얼림 여부, 지표 앞 표본, 마지막 훅 결과).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};

use crate::canary::Canary;
use crate::exec::{self, Job, ScriptResult};
use crate::policy::Policy;
use crate::proto::{self, CmdError, Line, LineReader, Request};
use crate::sys;

/// 이 에이전트가 아는 명령(차례대로 `guest-info`에 나감)
pub const COMMANDS: &[&str] = &[
    "guest-sync-delimited",
    "guest-sync",
    "guest-ping",
    "guest-info",
    "guest-get-osinfo",
    "guest-get-host-name",
    "guest-network-get-interfaces",
    "guest-get-fsinfo",
    "guest-fsfreeze-status",
    "guest-fsfreeze-freeze",
    "guest-fsfreeze-thaw",
    "guest-shutdown",
    "guest-set-user-password",
    "guest-file-open",
    "guest-file-read",
    "guest-file-write",
    "guest-file-flush",
    "guest-file-close",
    "guest-exec",
    "guest-exec-status",
    "orbivisor-hello",
    "orbivisor-metrics",
    "orbivisor-hooks",
    "orbivisor-health",
    "orbivisor-update",
    "orbivisor-net-apply",
    "orbivisor-patch-check",
    "orbivisor-patch-apply",
    "orbivisor-patch-status",
    "orbivisor-canary",
];

/// 얼어 있는 동안 받는 명령(qemu-ga의 얼림 허용 목록과 같은 생각 — 파일 시스템을 건드리지 않는 것)
const FROZEN_ALLOWED: &[&str] = &[
    "guest-sync-delimited",
    "guest-sync",
    "guest-ping",
    "guest-info",
    "guest-fsfreeze-status",
    "guest-fsfreeze-thaw",
    "orbivisor-hello",
    "orbivisor-hooks",
];

/// 훅·건강 검사 디렉터리(설정 디렉터리 아래, 설계 §5.3): 유닉스 `hooks.d/{pre-freeze,post-thaw}`·`health.d`, Windows
/// `hooks\{pre-freeze,post-thaw}`·`health`(`%ProgramData%\Orbivisor` 아래, `*.ps1`)
#[cfg(unix)]
const HOOKS_DIR: &str = "hooks.d";
#[cfg(unix)]
const HEALTH_DIR: &str = "health.d";
#[cfg(windows)]
const HOOKS_DIR: &str = "hooks";
#[cfg(windows)]
const HEALTH_DIR: &str = "health";

/// 한 단계(`pre-freeze`·`post-thaw`)의 훅 모두의 시간 제한(계획 160 — 호스트는 얼리기를 75초 기다린다). 남은 시간이 없으면 뒤의
/// 훅은 돌리지 않고 시간 초과로 알린다.
pub const HOOK_TIMEOUT: Duration = Duration::from_secs(60);
/// `post-thaw` 훅은 앞의 훅이 시간을 다 써도 저마다 이만큼은 돈다(DB 잠금을 푸는 훅이 건너뛰어지지 않게). 더하는 시간은 모두
/// [`THAW_HOOKS_EXTRA`]까지다(호스트는 80초 동안 다시 녹여 본다).
const THAW_HOOK_MIN: Duration = Duration::from_secs(5);
const THAW_HOOKS_EXTRA: Duration = Duration::from_secs(15);
/// 건강 검사 모두의 시간 제한(그동안 에이전트는 다른 명령에 답하지 못한다). 남은 시간이 없으면 뒤의 검사는
/// 돌리지 않고 시간 초과로 알린다.
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(30);
/// 한꺼번에 열어 둘 파일 핸들·`guest-exec` 자식 수 상한
const MAX_HANDLES: usize = 64;
/// `guest-file-read` 한 번의 상한(base64로 답 1 MiB 안)
const MAX_READ: u64 = 512 << 10;
/// 사용자 이름·비밀번호 길이 상한(호스트 orbivisor-types와 같음)
const MAX_USER: usize = 64;
const MAX_PASSWORD: usize = 256;

/// 에이전트 설정
#[derive(Debug, Clone)]
pub struct Config {
    pub policy: Policy,
    /// 정책 파일 내용의 SHA-256(`orbivisor-hello`)
    pub policy_sha256: String,
    /// 정책·훅·건강 검사가 든 디렉터리(`/etc/orbivisor-agent`, FreeBSD `/usr/local/etc/orbivisor-agent`, Windows
    /// `%ProgramData%\Orbivisor`)
    pub config_dir: PathBuf,
    /// 도구 CD 서명 확인 키(없으면 `orbivisor-update` 거절)
    pub update_key: Option<[u8; 32]>,
    /// 바꿀 바이너리 경로(`orbivisor-update`)
    pub exe: Option<PathBuf>,
    pub hook_timeout: Duration,
    pub health_timeout: Duration,
}

impl Config {
    pub fn new(policy: Policy, policy_sha256: String, config_dir: PathBuf) -> Self {
        Self {
            policy,
            policy_sha256,
            config_dir,
            update_key: crate::sign::release_key(),
            exe: std::env::current_exe().ok(),
            hook_timeout: HOOK_TIMEOUT,
            health_timeout: HEALTH_TIMEOUT,
        }
    }
}

/// 답을 쓴 뒤 할 일
#[derive(Debug, PartialEq, Eq)]
pub enum After {
    Nothing,
    /// 새 바이너리로 다시 시작(`exec`)
    Restart(PathBuf),
}

pub struct Agent {
    cfg: Config,
    files: BTreeMap<i64, File>,
    next_handle: i64,
    jobs: BTreeMap<i64, Job>,
    frozen: bool,
    metrics: sys::MetricsState,
    last_hooks: Vec<(String, ScriptResult)>,
    #[cfg(unix)]
    patcher: crate::patch::Patcher,
}

impl Agent {
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg,
            files: BTreeMap::new(),
            next_handle: 1000,
            jobs: BTreeMap::new(),
            frozen: false,
            metrics: sys::MetricsState::new(),
            last_hooks: Vec::new(),
            #[cfg(unix)]
            patcher: Default::default(),
        }
    }

    /// 앞의 에이전트가 시작한 패치 설치가 아직 돌면 이어서 지켜본다.
    #[cfg(unix)]
    pub fn resume_patch(&self) {
        self.patcher.resume();
    }

    /// 연결 하나를 끝(EOF)까지 돈다. 한 번에 명령 하나. 쓰기 실패면 오류.
    pub fn serve<S: Read + Write>(&mut self, mut port: S) -> std::io::Result<()> {
        let mut reader = LineReader::default();
        let mut buf = vec![0u8; 64 << 10];
        loop {
            let n = match port.read(&mut buf) {
                Ok(0) => return Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            for line in reader.feed(&buf[..n]) {
                let (reply, after) = self.handle(line);
                if let Some(reply) = reply {
                    port.write_all(&reply)?;
                    port.flush()?;
                }
                if let After::Restart(exe) = after {
                    restart(&exe);
                }
            }
        }
    }

    /// 줄 하나 → (답, 답 뒤 할 일). 답이 없으면(`guest-shutdown` 성공) None.
    pub fn handle(&mut self, line: Line) -> (Option<Vec<u8>>, After) {
        let line = match line {
            Line::Request(l) => l,
            Line::TooLong => {
                let e = CmdError::generic(format!(
                    "the request is over {} bytes",
                    proto::MAX_REQUEST_BYTES
                ));
                return (Some(proto::encode(Err(e), None, false)), After::Nothing);
            }
        };
        let req = match proto::parse_request(&line) {
            Ok(r) => r,
            Err(e) => return (Some(proto::encode(Err(e), None, false)), After::Nothing),
        };
        let delimited = req.execute == "guest-sync-delimited";
        let mut after = After::Nothing;
        let result = self.dispatch(&req, &mut after);
        if req.execute == "guest-shutdown" && result.is_ok() {
            return (None, after);
        }
        (
            Some(proto::encode(result, req.id.as_ref(), delimited)),
            after,
        )
    }

    fn dispatch(&mut self, req: &Request, after: &mut After) -> Result<Value, CmdError> {
        let cmd = req.execute.as_str();
        let a = &req.arguments;
        if !COMMANDS.contains(&cmd) {
            return Err(CmdError::not_found(cmd));
        }
        if self.cfg.policy.denies(cmd) {
            return Err(CmdError::disabled(cmd, "denied by the agent policy"));
        }
        if self.frozen && !FROZEN_ALLOWED.contains(&cmd) {
            return Err(CmdError::disabled(cmd, "the agent is in frozen state"));
        }
        match cmd {
            "guest-sync-delimited" | "guest-sync" => match &a["id"] {
                id @ Value::Number(_) => Ok(id.clone()),
                _ => Err(CmdError::param("id")),
            },
            "guest-ping" => Ok(json!({})),
            "guest-info" => Ok(self.info()),
            "guest-get-osinfo" => Ok(osinfo()),
            "guest-get-host-name" => sys::hostname()
                .map(|h| json!({ "host-name": proto::cap(h) }))
                .ok_or_else(|| CmdError::generic("cannot read the host name")),
            "guest-network-get-interfaces" => {
                sys::interfaces().map_err(|e| CmdError::generic(format!("getifaddrs failed: {e}")))
            }
            "guest-get-fsinfo" => sys::fsinfo(),
            "guest-fsfreeze-status" => Ok(json!(if self.frozen { "frozen" } else { "thawed" })),
            "guest-fsfreeze-freeze" => self.freeze().map(|n| json!(n)),
            "guest-fsfreeze-thaw" => Ok(json!(self.thaw())),
            "guest-shutdown" => {
                let mode = a["mode"].as_str().unwrap_or("powerdown");
                if !matches!(mode, "powerdown" | "reboot" | "halt") {
                    return Err(CmdError::param("mode"));
                }
                sys::shutdown(mode).map(|()| json!({}))
            }
            "guest-set-user-password" => set_password(a).map(|()| json!({})),
            "guest-file-open" => self.file_open(a),
            "guest-file-read" => self.file_read(a),
            "guest-file-write" => self.file_write(a),
            "guest-file-flush" => {
                let f = self.file(a)?;
                f.flush()
                    .map(|()| json!({}))
                    .map_err(|e| CmdError::generic(format!("flush failed: {e}")))
            }
            "guest-file-close" => {
                let h = handle_arg(a, "handle")?;
                self.files
                    .remove(&h)
                    .map(|_| json!({}))
                    .ok_or_else(|| CmdError::param("handle"))
            }
            "guest-exec" => self.exec(a),
            "guest-exec-status" => self.exec_status(a),
            "orbivisor-hello" => Ok(self.hello()),
            "orbivisor-metrics" => sys::metrics(&mut self.metrics),
            "orbivisor-hooks" => Ok(json!({ "results": self.last_hooks.iter().map(|(phase, r)| {
                let mut v = script_json(r);
                v["phase"] = json!(phase);
                v
            }).collect::<Vec<_>>() })),
            "orbivisor-health" => Ok(self.health()),
            "orbivisor-update" => self.update(a, after),
            // 계획 128: 이 VM NIC에 Orbivisor IPAM 주소를 다시 올린다(MAC으로 찾고 정해진 argv만 — `netapply`)
            "orbivisor-net-apply" => crate::netapply::apply(a),
            // 계획 203: 랜섬웨어 미끼 파일
            "orbivisor-canary" => Canary::new(&self.cfg.config_dir).check(a),
            // 계획 199: OS 보안 패치
            #[cfg(unix)]
            "orbivisor-patch-check" => self.patcher.check(a),
            #[cfg(unix)]
            "orbivisor-patch-apply" => self.patcher.apply(a),
            #[cfg(unix)]
            "orbivisor-patch-status" => self.patcher.status(a),
            #[cfg(windows)]
            "orbivisor-patch-check" | "orbivisor-patch-apply" | "orbivisor-patch-status" => {
                Err(CmdError::unsupported(cmd))
            }
            _ => Err(CmdError::not_found(cmd)),
        }
    }

    fn info(&self) -> Value {
        let list: Vec<Value> = COMMANDS
            .iter()
            .map(|c| {
                json!({
                    "name": c,
                    "enabled": !self.cfg.policy.denies(c),
                    "success-response": *c != "guest-shutdown",
                })
            })
            .collect();
        json!({ "version": crate::VERSION, "supported_commands": list })
    }

    fn hello(&self) -> Value {
        let (id, version) = os_id_version();
        let commands: Vec<&str> = COMMANDS
            .iter()
            .copied()
            .filter(|c| !self.cfg.policy.denies(c))
            .collect();
        json!({
            "version": crate::VERSION,
            "os": { "id": id, "version": version },
            "commands": commands,
            "policy_sha256": self.cfg.policy_sha256,
            // 건강 검사 모두의 시간 제한. 이 칸이 없는 옛 에이전트는 검사마다 30초라 호스트가 부르지 않는다(계획 158).
            "health_secs": self.cfg.health_timeout.as_secs(),
        })
    }

    fn run_hooks(&mut self, phase: &str, arg: &str) -> Vec<ScriptResult> {
        let dir = self.cfg.config_dir.join(HOOKS_DIR).join(phase);
        let deadline = Instant::now() + self.cfg.hook_timeout;
        let undo = phase == "post-thaw";
        let results: Vec<ScriptResult> = exec::scripts_in(&dir)
            .iter()
            .map(|s| {
                let mut left = deadline.saturating_duration_since(Instant::now());
                if undo && left < THAW_HOOK_MIN {
                    let end = deadline + THAW_HOOKS_EXTRA;
                    left =
                        left.max(THAW_HOOK_MIN.min(end.saturating_duration_since(Instant::now())));
                }
                if left.is_zero() {
                    let name = s.file_name().unwrap_or_default().to_string_lossy();
                    return ScriptResult {
                        name: name.into_owned(),
                        ok: false,
                        output: String::new(),
                        timed_out: true,
                    };
                }
                exec::run_script(s, &[arg], left)
            })
            .collect();
        self.last_hooks
            .extend(results.iter().map(|r| (phase.to_string(), r.clone())));
        results
    }

    /// pre-freeze 훅 → 얼리기. 훅이 실패하거나 얼리지 못하면 post-thaw 훅으로 되돌리고 오류다.
    fn freeze(&mut self) -> Result<u64, CmdError> {
        self.last_hooks.clear();
        let failed: Vec<String> = self
            .run_hooks("pre-freeze", "freeze")
            .into_iter()
            .filter(|r| !r.ok)
            .map(|r| r.name)
            .collect();
        if !failed.is_empty() {
            self.run_hooks("post-thaw", "thaw");
            return Err(CmdError::generic(format!(
                "pre-freeze hook failed: {}",
                failed.join(", ")
            )));
        }
        match sys::freeze() {
            Ok(n) => {
                self.frozen = true;
                Ok(n)
            }
            Err(e) => {
                self.run_hooks("post-thaw", "thaw");
                Err(e)
            }
        }
    }

    /// 녹이고, 얼려 두었던 것이면 post-thaw 훅을 돈다.
    fn thaw(&mut self) -> u64 {
        let n = sys::thaw();
        if std::mem::take(&mut self.frozen) {
            self.run_hooks("post-thaw", "thaw");
        }
        n
    }

    fn health(&self) -> Value {
        let dir = self.cfg.config_dir.join(HEALTH_DIR);
        let deadline = Instant::now() + self.cfg.health_timeout;
        let results: Vec<Value> = exec::scripts_in(&dir)
            .iter()
            .map(|s| {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    let name = s.file_name().unwrap_or_default().to_string_lossy();
                    return json!({ "name": proto::cap(name.into_owned()), "ok": false,
                        "output": "", "timed_out": true });
                }
                script_json(&exec::run_script(s, &[], left))
            })
            .collect();
        json!({ "results": results })
    }

    fn file(&mut self, a: &Value) -> Result<&mut File, CmdError> {
        let h = handle_arg(a, "handle")?;
        self.files
            .get_mut(&h)
            .ok_or_else(|| CmdError::param("handle"))
    }

    fn file_open(&mut self, a: &Value) -> Result<Value, CmdError> {
        let path = a["path"].as_str().ok_or_else(|| CmdError::param("path"))?;
        if !self.cfg.policy.allows_file(path) {
            return Err(CmdError::generic(format!(
                "the agent policy does not allow opening '{}'",
                proto::cap(path)
            )));
        }
        if self.files.len() >= MAX_HANDLES {
            return Err(CmdError::generic("too many open files"));
        }
        let mode = a["mode"].as_str().unwrap_or("r");
        let opts = open_options(mode).ok_or_else(|| CmdError::param("mode"))?;
        let f = opts.open(path).map_err(|e| {
            CmdError::generic(format!("failed to open file '{}': {e}", proto::cap(path)))
        })?;
        let h = self.next_handle;
        self.next_handle += 1;
        self.files.insert(h, f);
        Ok(json!(h))
    }

    fn file_read(&mut self, a: &Value) -> Result<Value, CmdError> {
        let count = match &a["count"] {
            Value::Null => 4096,
            v => v.as_u64().ok_or_else(|| CmdError::param("count"))?,
        };
        if count > MAX_READ {
            return Err(CmdError::generic(format!(
                "value '{count}' is invalid for argument count (max {MAX_READ})"
            )));
        }
        let f = self.file(a)?;
        let mut buf = Vec::with_capacity(count as usize);
        f.take(count)
            .read_to_end(&mut buf)
            .map_err(|e| CmdError::generic(format!("read failed: {e}")))?;
        Ok(json!({
            "count": buf.len(),
            "buf-b64": B64.encode(&buf),
            "eof": (buf.len() as u64) < count,
        }))
    }

    fn file_write(&mut self, a: &Value) -> Result<Value, CmdError> {
        let data = a["buf-b64"]
            .as_str()
            .and_then(|s| B64.decode(s).ok())
            .ok_or_else(|| CmdError::param("buf-b64"))?;
        let count = match &a["count"] {
            Value::Null => data.len(),
            v => usize::try_from(v.as_u64().ok_or_else(|| CmdError::param("count"))?)
                .ok()
                .filter(|c| *c <= data.len())
                .ok_or_else(|| CmdError::generic("value of count is larger than the buffer"))?,
        };
        let f = self.file(a)?;
        f.write_all(&data[..count])
            .map_err(|e| CmdError::generic(format!("write failed: {e}")))?;
        Ok(json!({ "count": count, "eof": false }))
    }

    fn exec(&mut self, a: &Value) -> Result<Value, CmdError> {
        let path = a["path"].as_str().ok_or_else(|| CmdError::param("path"))?;
        if !self.cfg.policy.allows_exec(path) {
            return Err(CmdError::generic(format!(
                "the agent policy does not allow running '{}'",
                proto::cap(path)
            )));
        }
        if self.jobs.len() >= MAX_HANDLES {
            return Err(CmdError::generic("too many running processes"));
        }
        let strings = |key: &str| -> Result<Option<Vec<String>>, CmdError> {
            match &a[key] {
                Value::Null => Ok(None),
                Value::Array(list) => list
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| CmdError::param(key))
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(Some),
                _ => Err(CmdError::param(key)),
            }
        };
        let args = strings("arg")?.unwrap_or_default();
        let env = strings("env")?;
        let input = match &a["input-data"] {
            Value::Null => None,
            v => Some(
                v.as_str()
                    .and_then(|s| B64.decode(s).ok())
                    .ok_or_else(|| CmdError::param("input-data"))?,
            ),
        };
        // bool, 또는 9.x의 "none"·"stdout"·"stderr"·"separated"·"merged"(merged도 따로 모아 답한다)
        let capture = match &a["capture-output"] {
            Value::Bool(b) => *b,
            Value::String(s) => s != "none",
            _ => false,
        };
        let job = Job::spawn(path, &args, env.as_deref(), input, capture).map_err(|e| {
            CmdError::generic(format!("failed to execute '{}': {e}", proto::cap(path)))
        })?;
        let pid = i64::from(job.pid());
        self.jobs.insert(pid, job);
        Ok(json!({ "pid": pid }))
    }

    fn exec_status(&mut self, a: &Value) -> Result<Value, CmdError> {
        let pid = handle_arg(a, "pid")?;
        let job = self
            .jobs
            .get_mut(&pid)
            .ok_or_else(|| CmdError::param("pid"))?;
        let done = job
            .poll()
            .map_err(|e| CmdError::generic(format!("cannot wait for {pid}: {e}")))?;
        let Some(done) = done else {
            return Ok(json!({ "exited": false }));
        };
        self.jobs.remove(&pid);
        let mut ret = json!({ "exited": true });
        if let Some(code) = done.code {
            ret["exitcode"] = json!(code);
        }
        if let Some(sig) = done.signal {
            ret["signal"] = json!(sig);
        }
        if !done.out.is_empty() {
            ret["out-data"] = json!(B64.encode(&done.out));
        }
        if !done.err.is_empty() {
            ret["err-data"] = json!(B64.encode(&done.err));
        }
        if done.out_truncated {
            ret["out-truncated"] = json!(true);
        }
        if done.err_truncated {
            ret["err-truncated"] = json!(true);
        }
        Ok(ret)
    }

    /// 도구 CD의 새 판을 확인해 바이너리를 바꾸고, 답한 뒤 다시 시작한다.
    #[cfg(unix)]
    fn update(&mut self, a: &Value, after: &mut After) -> Result<Value, CmdError> {
        if !cfg!(target_os = "linux") {
            return Err(CmdError::unsupported("orbivisor-update"));
        }
        let dir = a["path"].as_str().ok_or_else(|| CmdError::param("path"))?;
        let key = self
            .cfg
            .update_key
            .ok_or_else(|| CmdError::generic("this agent has no release key built in"))?;
        let exe = self
            .cfg
            .exe
            .clone()
            .ok_or_else(|| CmdError::generic("cannot find the agent binary"))?;
        let update = crate::sign::check_update(Path::new(dir), std::env::consts::ARCH, &key)
            .map_err(CmdError::generic)?;
        replace_binary(&exe, &update.binary)
            .map_err(|e| CmdError::generic(format!("cannot replace {}: {e}", exe.display())))?;
        *after = After::Restart(exe);
        Ok(json!({ "version": update.version }))
    }

    /// Windows 에이전트는 MSI로 바꾼다(도구 CD의 `windows\install.ps1`).
    #[cfg(windows)]
    fn update(&mut self, _a: &Value, _after: &mut After) -> Result<Value, CmdError> {
        Err(CmdError::unsupported("orbivisor-update"))
    }
}

fn handle_arg(a: &Value, key: &str) -> Result<i64, CmdError> {
    a[key].as_i64().ok_or_else(|| CmdError::param(key))
}

/// fopen 꼴 모드(`r`·`w`·`a`, `+`, `b`)
fn open_options(mode: &str) -> Option<OpenOptions> {
    let plus = mode.contains('+');
    let rest: String = mode.chars().filter(|c| !matches!(c, '+' | 'b')).collect();
    if mode.len() > 3 || mode.chars().filter(|c| *c == '+').count() > 1 {
        return None;
    }
    let mut o = OpenOptions::new();
    match rest.as_str() {
        "r" => o.read(true).write(plus),
        "w" => o.write(true).create(true).truncate(true).read(plus),
        "a" => o.append(true).create(true).read(plus),
        _ => return None,
    };
    Some(o)
}

fn script_json(r: &ScriptResult) -> Value {
    json!({ "name": r.name, "ok": r.ok, "output": r.output, "timed_out": r.timed_out })
}

fn os_id_version() -> (String, String) {
    let os = sys::os_release_text().map(|t| crate::parse::os_release(&t));
    match os {
        Some(m) if m.contains_key("ID") => (
            proto::cap(m["ID"].clone()),
            proto::cap(m.get("VERSION_ID").cloned().unwrap_or_default()),
        ),
        _ => {
            let u = sys::uname();
            (proto::cap(u.sysname.to_lowercase()), proto::cap(u.release))
        }
    }
}

/// `guest-get-osinfo`(qemu-ga 칸 이름): uname + os-release
fn osinfo() -> Value {
    let u = sys::uname();
    let mut v = json!({
        "kernel-release": proto::cap(u.release),
        "kernel-version": proto::cap(u.version),
        "machine": proto::cap(u.machine),
    });
    if let Some(text) = sys::os_release_text() {
        let m = crate::parse::os_release(&text);
        for (key, field) in [
            ("ID", "id"),
            ("NAME", "name"),
            ("PRETTY_NAME", "pretty-name"),
            ("VERSION", "version"),
            ("VERSION_ID", "version-id"),
            ("VARIANT", "variant"),
            ("VARIANT_ID", "variant-id"),
        ] {
            if let Some(val) = m.get(key) {
                v[field] = json!(proto::cap(val.clone()));
            }
        }
    }
    v
}

/// `guest-set-user-password {username, password(base64), crypted}`
fn set_password(a: &Value) -> Result<(), CmdError> {
    let user = a["username"]
        .as_str()
        .ok_or_else(|| CmdError::param("username"))?;
    let crypted = a["crypted"]
        .as_bool()
        .ok_or_else(|| CmdError::param("crypted"))?;
    let password = a["password"]
        .as_str()
        .and_then(|p| B64.decode(p).ok())
        .and_then(|p| String::from_utf8(p).ok())
        .ok_or_else(|| CmdError::param("password"))?;
    if user.is_empty() || user.len() > MAX_USER || user.contains([':', '\n']) {
        return Err(CmdError::param("username"));
    }
    if password.len() > MAX_PASSWORD || password.contains('\n') {
        return Err(CmdError::param("password"));
    }
    sys::set_password(user, &password, crypted)
}

/// 같은 디렉터리의 `.new`에 쓰고 fsync한 뒤 이름을 바꾼다(도는 바이너리를 덮지 않는다).
#[cfg(unix)]
fn replace_binary(exe: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let tmp = exe.with_extension("new");
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o755)
        .open(&tmp)?;
    f.write_all(data)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o755))?;
    f.sync_all()?;
    std::fs::rename(&tmp, exe)
}

/// 같은 인자로 새 바이너리를 띄운다(돌아오면 실패).
#[cfg(unix)]
fn restart(exe: &Path) {
    use std::os::unix::process::CommandExt;
    let err = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .exec();
    eprintln!("orbivisor-agent: cannot restart {}: {err}", exe.display());
}

/// Windows에는 `orbivisor-update`가 없어 이 길로 오지 않는다.
#[cfg(windows)]
fn restart(_exe: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(policy: &str, dir: &Path) -> Agent {
        let policy = Policy::parse(policy).unwrap();
        let mut cfg = Config::new(policy, "x".into(), dir.to_path_buf());
        cfg.update_key = None;
        Agent::new(cfg)
    }

    fn call(a: &mut Agent, line: &str) -> Value {
        let (reply, after) = a.handle(Line::Request(line.as_bytes().to_vec()));
        assert_eq!(after, After::Nothing);
        let reply = reply.expect("a reply");
        let start = usize::from(reply[0] == proto::DELIMITER);
        serde_json::from_slice(&reply[start..]).unwrap()
    }

    #[test]
    fn sync_ping_and_unknown_commands() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = agent("", dir.path());
        let (reply, _) = a.handle(Line::Request(
            br#"{"execute":"guest-sync-delimited","arguments":{"id":123}}"#.to_vec(),
        ));
        let reply = reply.unwrap();
        assert_eq!(reply[0], proto::DELIMITER);
        assert_eq!(
            call(&mut a, r#"{"execute":"guest-sync","arguments":{"id":9}}"#),
            json!({ "return": 9 })
        );
        assert_eq!(
            call(&mut a, r#"{"execute":"guest-ping","id":"a"}"#),
            json!({ "return": {}, "id": "a" })
        );
        let e = call(&mut a, r#"{"execute":"guest-suspend-disk"}"#);
        assert_eq!(e["error"]["class"], "CommandNotFound");
        let e = call(&mut a, r#"{"execute":"guest-sync"}"#);
        assert_eq!(e["error"]["desc"], "Invalid parameter 'id'");
        let e = call(&mut a, "{bad json");
        assert_eq!(e["error"]["class"], "GenericError");
        let (reply, _) = a.handle(Line::TooLong);
        assert!(String::from_utf8(reply.unwrap()).unwrap().contains("over"));
    }

    #[test]
    fn policy_denies_and_guest_info_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = agent(
            r#"deny = ["guest-get-host-name", "guest-info"]"#,
            dir.path(),
        );
        let e = call(&mut a, r#"{"execute":"guest-get-host-name"}"#);
        assert!(
            e["error"]["desc"]
                .as_str()
                .unwrap()
                .contains("denied by the agent policy")
        );
        let info = call(&mut a, r#"{"execute":"guest-info"}"#)["return"].clone();
        let list = info["supported_commands"].as_array().unwrap();
        assert_eq!(list.len(), COMMANDS.len());
        let enabled = |n: &str| list.iter().find(|c| c["name"] == n).unwrap()["enabled"].clone();
        assert_eq!(enabled("guest-get-host-name"), false);
        assert_eq!(enabled("guest-info"), true);
        let shutdown = list.iter().find(|c| c["name"] == "guest-shutdown").unwrap();
        assert_eq!(shutdown["success-response"], false);
        let hello = call(&mut a, r#"{"execute":"orbivisor-hello"}"#)["return"].clone();
        assert!(
            !hello["commands"]
                .as_array()
                .unwrap()
                .contains(&json!("guest-get-host-name"))
        );
        assert_eq!(hello["policy_sha256"], "x");
    }

    /// 계획 158: 건강 검사는 모두 합쳐 시간 제한 안에 끝나고, 돌리지 못한 검사는 시간 초과로 알린다.
    #[cfg(unix)]
    #[test]
    fn health_checks_share_one_deadline() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut a = agent("", dir.path());
        let hello = call(&mut a, r#"{"execute":"orbivisor-hello"}"#)["return"].clone();
        assert_eq!(hello["health_secs"], a.cfg.health_timeout.as_secs());
        a.cfg.health_timeout = Duration::from_millis(500);
        let checks = a.cfg.config_dir.join(HEALTH_DIR);
        std::fs::create_dir_all(&checks).unwrap();
        for name in ["10-a", "20-b", "30-c"] {
            let p = checks.join(name);
            std::fs::write(&p, "#!/bin/sh\nsleep 5\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let t = Instant::now();
        let got = call(&mut a, r#"{"execute":"orbivisor-health"}"#)["return"]["results"].clone();
        assert!(t.elapsed() < Duration::from_secs(4));
        let got = got.as_array().unwrap();
        assert_eq!(got.len(), 3);
        assert!(
            got.iter()
                .all(|r| r["ok"] == false && r["timed_out"] == true),
            "{got:?}"
        );
        assert_eq!(got[2]["name"], "30-c");
    }

    /// 계획 128: `orbivisor-net-apply`는 기본으로 열려 있고(guest-info에 알림) 정책으로 막는다. 인자가 틀리면 아무것도 돌리지 않는다.
    #[test]
    fn net_apply_is_announced_checked_and_deniable() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = agent("", dir.path());
        let info = call(&mut a, r#"{"execute":"guest-info"}"#)["return"].clone();
        let list = info["supported_commands"].as_array().unwrap();
        let on = list
            .iter()
            .find(|c| c["name"] == "orbivisor-net-apply")
            .unwrap();
        assert_eq!(on["enabled"], true);
        let e = call(
            &mut a,
            r#"{"execute":"orbivisor-net-apply","arguments":{"mac":"52:54:00:00:00:01; reboot","dhcp":true}}"#,
        );
        assert_eq!(e["error"]["desc"], "Invalid parameter 'mac'");
        let mut a = agent(r#"deny = ["orbivisor-net-apply"]"#, dir.path());
        let e = call(
            &mut a,
            r#"{"execute":"orbivisor-net-apply","arguments":{"mac":"52:54:00:00:00:01","dhcp":true}}"#,
        );
        assert!(
            e["error"]["desc"]
                .as_str()
                .unwrap()
                .contains("denied by the agent policy")
        );
    }

    #[test]
    fn a_frozen_agent_refuses_file_commands() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = agent("", dir.path());
        a.frozen = true;
        let e = call(
            &mut a,
            r#"{"execute":"guest-file-open","arguments":{"path":"/tmp/x"}}"#,
        );
        assert!(
            e["error"]["desc"]
                .as_str()
                .unwrap()
                .contains("frozen state")
        );
        assert_eq!(
            call(&mut a, r#"{"execute":"guest-fsfreeze-status"}"#)["return"],
            "frozen"
        );
        assert!(call(&mut a, r#"{"execute":"guest-fsfreeze-thaw"}"#)["return"].is_u64());
        assert_eq!(
            call(&mut a, r#"{"execute":"guest-fsfreeze-status"}"#)["return"],
            "thawed"
        );
    }

    #[test]
    fn file_modes_and_reads() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = agent("", dir.path());
        let path = dir.path().join("f.txt");
        std::fs::write(&path, b"hello world").unwrap();
        // Windows 경로의 `\`도 JSON으로 바르게 감싼다
        let open =
            json!({ "execute": "guest-file-open", "arguments": { "path": path, "mode": "rb" } })
                .to_string();
        let h = call(&mut a, &open)["return"].as_i64().unwrap();
        let r = call(
            &mut a,
            &format!(r#"{{"execute":"guest-file-read","arguments":{{"handle":{h},"count":5}}}}"#),
        );
        assert_eq!(
            r["return"],
            json!({ "count": 5, "buf-b64": B64.encode("hello"), "eof": false })
        );
        let r = call(
            &mut a,
            &format!(r#"{{"execute":"guest-file-read","arguments":{{"handle":{h}}}}}"#),
        );
        assert_eq!(r["return"]["count"], 6);
        assert_eq!(r["return"]["eof"], true);
        let r = call(
            &mut a,
            &format!(
                r#"{{"execute":"guest-file-read","arguments":{{"handle":{h},"count":99999999}}}}"#
            ),
        );
        assert_eq!(r["error"]["class"], "GenericError");
        // 읽기 전용 핸들에 쓰기는 실패
        let w = call(
            &mut a,
            &format!(
                r#"{{"execute":"guest-file-write","arguments":{{"handle":{h},"buf-b64":"eA=="}}}}"#
            ),
        );
        assert!(
            w["error"]["desc"]
                .as_str()
                .unwrap()
                .starts_with("write failed")
        );
        assert_eq!(
            call(
                &mut a,
                &format!(r#"{{"execute":"guest-file-close","arguments":{{"handle":{h}}}}}"#)
            )["return"],
            json!({})
        );
        let e = call(
            &mut a,
            &format!(r#"{{"execute":"guest-file-close","arguments":{{"handle":{h}}}}}"#),
        );
        assert_eq!(e["error"]["desc"], "Invalid parameter 'handle'");
        assert!(open_options("x").is_none() && open_options("r++").is_none());
        assert!(open_options("a+b").is_some() && open_options("wb").is_some());
    }

    #[test]
    fn password_arguments_are_checked_before_running_chpasswd() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = agent("", dir.path());
        for (args, bad) in [
            (
                json!({ "username": "a:b", "password": B64.encode("x"), "crypted": false }),
                "username",
            ),
            (
                json!({ "username": "u", "password": B64.encode("x\ny"), "crypted": false }),
                "password",
            ),
            (
                json!({ "username": "u", "password": "!!", "crypted": false }),
                "password",
            ),
            (
                json!({ "username": "u", "password": B64.encode("x") }),
                "crypted",
            ),
        ] {
            let line =
                json!({ "execute": "guest-set-user-password", "arguments": args }).to_string();
            let e = call(&mut a, &line);
            assert_eq!(e["error"]["desc"], format!("Invalid parameter '{bad}'"));
        }
        let e = call(
            &mut a,
            r#"{"execute":"guest-shutdown","arguments":{"mode":"explode"}}"#,
        );
        assert_eq!(e["error"]["desc"], "Invalid parameter 'mode'");
    }

    #[cfg(unix)]
    #[test]
    fn hooks_run_around_a_freeze_and_a_failing_pre_freeze_hook_aborts_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let hooks = dir.path().join("hooks.d");
        for (phase, name, body) in [
            ("pre-freeze", "10-ok", "echo pre $1"),
            ("pre-freeze", "20-fail", "echo nope; exit 1"),
            ("post-thaw", "10-undo", "echo post $1"),
        ] {
            std::fs::create_dir_all(hooks.join(phase)).unwrap();
            let p = hooks.join(phase).join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut a = agent("", dir.path());
        let e = call(&mut a, r#"{"execute":"guest-fsfreeze-freeze"}"#);
        assert_eq!(e["error"]["desc"], "pre-freeze hook failed: 20-fail");
        assert!(!a.frozen);
        let r = call(&mut a, r#"{"execute":"orbivisor-hooks"}"#)["return"]["results"].clone();
        let summary: Vec<(String, String, bool)> = r
            .as_array()
            .unwrap()
            .iter()
            .map(|x| {
                (
                    x["phase"].as_str().unwrap().into(),
                    x["name"].as_str().unwrap().into(),
                    x["ok"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("pre-freeze".into(), "10-ok".into(), true),
                ("pre-freeze".into(), "20-fail".into(), false),
                ("post-thaw".into(), "10-undo".into(), true),
            ]
        );
        assert_eq!(r[2]["output"], "post thaw\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_over_its_time_limit_fails() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let pre = dir.path().join("hooks.d/pre-freeze");
        std::fs::create_dir_all(&pre).unwrap();
        let p = pre.join("slow");
        std::fs::write(&p, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut a = agent("", dir.path());
        a.cfg.hook_timeout = Duration::from_millis(200);
        let e = call(&mut a, r#"{"execute":"guest-fsfreeze-freeze"}"#);
        assert_eq!(e["error"]["desc"], "pre-freeze hook failed: slow");
        assert!(a.last_hooks[0].1.timed_out);

        // 시간은 훅 모두의 것이다: 앞의 훅이 다 쓰면 뒤의 훅은 돌지 않는다.
        std::fs::copy(&p, pre.join("tail")).unwrap();
        let e = call(&mut a, r#"{"execute":"guest-fsfreeze-freeze"}"#);
        assert_eq!(e["error"]["desc"], "pre-freeze hook failed: slow, tail");
        assert!(a.last_hooks[1].1.timed_out);
        assert_eq!(a.last_hooks[1].1.output, "");

        // 되돌리는 훅은 앞의 훅이 시간을 다 써도 돈다.
        let post = dir.path().join("hooks.d/post-thaw");
        std::fs::create_dir_all(&post).unwrap();
        for (name, body) in [("10-slow", "sleep 30"), ("50-unlock", "echo unlocked")] {
            let p = post.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let r = a.run_hooks("post-thaw", "thaw");
        assert!(r[0].timed_out);
        assert!(r[1].ok);
        assert_eq!(r[1].output, "unlocked\n");
    }

    #[test]
    fn update_without_a_key_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = agent("", dir.path());
        let e = call(
            &mut a,
            r#"{"execute":"orbivisor-update","arguments":{"path":"/mnt"}}"#,
        );
        let desc = e["error"]["desc"].as_str().unwrap();
        assert!(
            desc.contains("no release key") || desc.contains("unsupported"),
            "{desc}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn replace_binary_swaps_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("orbivisor-agent");
        std::fs::write(&exe, b"old").unwrap();
        replace_binary(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(
            std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(!dir.path().join("orbivisor-agent.new").exists());
    }

    /// Windows: `hooks\pre-freeze\*.ps1`이 실패하면 얼리지 않고, 훅이 지나도 얼리기는 crash-consistent 오류다(VSS 창 없음).
    #[cfg(windows)]
    #[test]
    fn windows_hooks_run_and_freeze_reports_that_it_cannot_hold_vss() {
        let dir = tempfile::tempdir().unwrap();
        let pre = dir.path().join("hooks").join("pre-freeze");
        let post = dir.path().join("hooks").join("post-thaw");
        std::fs::create_dir_all(&pre).unwrap();
        std::fs::create_dir_all(&post).unwrap();
        std::fs::write(
            post.join("10-undo.ps1"),
            "Write-Output \"post $($args[0])\"",
        )
        .unwrap();
        std::fs::write(pre.join("20-fail.ps1"), "exit 1").unwrap();
        let mut a = agent("", dir.path());
        let e = call(&mut a, r#"{"execute":"guest-fsfreeze-freeze"}"#);
        assert_eq!(e["error"]["desc"], "pre-freeze hook failed: 20-fail.ps1");
        std::fs::remove_file(pre.join("20-fail.ps1")).unwrap();
        let e = call(&mut a, r#"{"execute":"guest-fsfreeze-freeze"}"#);
        assert!(
            e["error"]["desc"]
                .as_str()
                .unwrap()
                .contains("cannot hold a VSS freeze"),
            "{e}"
        );
        assert!(!a.frozen);
        assert_eq!(
            a.last_hooks.last().unwrap().1.output.trim_end(),
            "post thaw"
        );
        assert_eq!(
            call(&mut a, r#"{"execute":"guest-fsfreeze-status"}"#)["return"],
            "thawed"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_osinfo_and_crypted_passwords() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = agent("", dir.path());
        let os = call(&mut a, r#"{"execute":"guest-get-osinfo"}"#)["return"].clone();
        assert_eq!(os["id"], "mswindows");
        assert!(
            os["kernel-release"]
                .as_str()
                .unwrap()
                .parse::<u32>()
                .unwrap()
                > 0
        );
        let hello = call(&mut a, r#"{"execute":"orbivisor-hello"}"#)["return"].clone();
        assert_eq!(hello["os"]["id"], "mswindows");
        let line = json!({ "execute": "guest-set-user-password", "arguments": {
            "username": "nobody", "password": B64.encode("$6$x"), "crypted": true } })
        .to_string();
        let e = call(&mut a, &line);
        assert!(
            e["error"]["desc"]
                .as_str()
                .unwrap()
                .contains("not supported on Windows")
        );
        assert!(call(&mut a, r#"{"execute":"guest-get-fsinfo"}"#)["return"].is_array());
        let m = call(&mut a, r#"{"execute":"orbivisor-metrics"}"#)["return"].clone();
        assert!(m["mem"]["total"].as_u64().unwrap() > 0);
        assert!(m["top"].as_array().unwrap().len() <= proto::MAX_PROCESSES);
        let nics = call(&mut a, r#"{"execute":"guest-network-get-interfaces"}"#)["return"].clone();
        assert!(nics.is_array());
    }
}
