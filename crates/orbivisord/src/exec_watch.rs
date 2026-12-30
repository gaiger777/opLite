//! 실행 파일 감시(계획 170, Linux RPM 노드): 커널 IMA가 적은 "실행된 파일의 해시"를, 관리자가 믿는 키로 서명된 RPM 헤더의 파일
//! 해시와 승인한 해시에 견줘 나머지를 `NodeStatus.exec_watch`에 알린다. **막지 않는다.** 검사 루프(`checks.rs`)가 1분마다 [`pass`]를
//! 따로 돌린다.
//!
//! - 정책: 커널에 정책이 없거나 우리 것일 때만 [`RULES`]를 쓴다. 쓴 규칙은 노드를 다시 켤 때까지 남는다 — 감시를 끄면 판정만 멈춘다.
//! - 정책을 쓰기 전에 뜬 프로그램은 기록에 없으므로 데몬이 뜰 때 한 번 실행 매핑(`/proc/*/map_files`)을 해시한다.
//! - 근거: 기록에는 업데이트 앞의 파일이 남지만 rpm DB에는 새 헤더만 있다. 그래서 기록에 나온 꾸러미의 헤더를 `evidence/`에
//!   모으고, 마지막으로 읽은 DB를 `rpmdb.export`로 두어 DB가 바뀌면 **옛것으로 먼저** 판정한다. 둘 다 읽을 때마다 서명을 다시 본다.
//! - 노드의 root는 이 판정을 속일 수 있다(리더의 확인은 계획 170-2).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use orbivisor_cluster::Cluster;
use orbivisor_types::attest::hex;
use orbivisor_types::host_trust::{
    ExecWatchState, MAX_UNKNOWN_FILES, MAX_UNKNOWN_FOLDERS, NodeExecWatch, NodeTrustSpec, RpmKey,
    UnknownFile, UnknownFolder,
};
use orbivisor_types::ima::{self, printable};
use orbivisor_types::rpm_header::{self, Package, PgpKey, sha256_hex};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// 쓰는 규칙(커널이 되돌려 보이는 꼴 — `FILE_MMAP`은 `MMAP_CHECK`로 나온다)
///
/// 컨테이너 안의 실행은 기록하지 않는다(계획 175 §7 — 새 파일을 만들어 돌리기를 되풀이하면 지울 수 없는 커널 메모리가 는다).
/// 먼저 맞는 규칙이 이기므로 맨 앞이다.
const RULES: [&str; 4] = [
    orbivisor_driver::container::LEAVE_OUT_CONTAINERS,
    "measure func=BPRM_CHECK",
    "measure func=MMAP_CHECK mask=MAY_EXEC",
    "measure func=MODULE_CHECK",
];
/// 명령 하나의 시간 한도
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const KEY_BEGIN: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----";

type Hash = [u8; 32];

/// 감시가 닿는 자리. 시험이 바꾼다.
#[derive(Debug, Clone)]
pub struct ExecEnv {
    /// `/sys/kernel/security/ima`
    pub ima: PathBuf,
    pub proc: PathBuf,
    /// `/sys/fs/selinux/enforce`(SELinux가 켜져 있으면 있다)
    pub selinux: PathBuf,
    pub rpm: PathBuf,
    pub rpmdb: PathBuf,
    /// 바뀌었는지 볼 rpm DB 파일
    pub db: PathBuf,
    /// 이 제품 꾸러미의 서명 키(계획 169 — rpm DB에는 없다)
    pub key_file: PathBuf,
    /// `{data_dir}/exec-watch`
    pub store: PathBuf,
}

impl ExecEnv {
    pub fn new(sys: &Path, proc: &Path, data_dir: &Path) -> Self {
        Self {
            ima: sys.join("kernel/security/ima"),
            proc: proc.into(),
            selinux: sys.join("fs/selinux/enforce"),
            rpm: "rpm".into(),
            rpmdb: "rpmdb".into(),
            db: "/var/lib/rpm/rpmdb.sqlite".into(),
            key_file: orbivisor_api::RPM_KEY.into(),
            store: data_dir.join("exec-watch"),
        }
    }

    fn export(&self) -> PathBuf {
        self.store.join("rpmdb.export")
    }

    pub fn evidence(&self) -> PathBuf {
        self.store.join("evidence")
    }
}

/// 관리자가 정한 것
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// 믿는 키의 지문. 비면 감시하지 않는다.
    pub keys: Vec<String>,
    /// 승인한 파일
    pub approved: HashSet<Hash>,
}

/// 설정과 이 노드의 승인. 읽지 못하면 Err(없는 것으로 보지 않게).
pub fn wanted(cluster: &Cluster, node: Uuid) -> anyhow::Result<Wanted> {
    let keys = cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
        .map(|s| s.spec.host_trust().exec_watch_keys)
        .unwrap_or_default();
    let approved = if keys.is_empty() {
        HashSet::new()
    } else {
        cluster
            .get::<NodeTrustSpec>(node)?
            .into_iter()
            .flat_map(|t| t.spec.approved_files)
            .filter_map(|f| sha256_hex(f.sha256.as_bytes()))
            .collect()
    };
    Ok(Wanted { keys, approved })
}

struct Seen {
    path: String,
    first_seen: i64,
}

/// 회차 사이에 들고 있는 것
#[derive(Default)]
pub struct Memory {
    /// 마지막으로 읽은 rpm DB의 (고친 때, 크기)
    stamp: Option<Stamp>,
    /// 노드에 있는 키
    keys: Vec<PgpKey>,
    /// `known`·`evidence`를 만들 때 믿은 키의 지문
    trusted: Vec<String>,
    /// `rpmdb.export`의 서명된 꾸러미에 든 파일
    known: HashSet<Hash>,
    /// 근거 파일 이름 → 그 꾸러미의 파일
    evidence: HashMap<String, Vec<Hash>>,
    /// 떠 있던 프로그램을 해시했다.
    scanned: bool,
    /// 마지막으로 읽은 기록의 줄 수
    entries: u64,
    seen: HashMap<Hash, Seen>,
    /// 앞서 알린 "처음 본 때"(다시 시작해도 이어 가게)
    first_seen: BTreeMap<String, i64>,
}

type Stamp = Vec<Option<(SystemTime, u64)>>;

impl Memory {
    /// 다시 시작한 데몬: 저장된 상태의 "처음 본 때"를 잇는다.
    pub fn resume(saved: Option<&NodeExecWatch>) -> Self {
        let unknown = saved.into_iter().flat_map(|w| &w.unknown);
        Self {
            first_seen: unknown.map(|f| (f.sha256.clone(), f.first_seen)).collect(),
            ..Self::default()
        }
    }

    fn see(&mut self, hash: Hash, path: &str, now: i64) {
        let first_seen = &self.first_seen;
        self.seen.entry(hash).or_insert_with(|| Seen {
            path: printable(path),
            first_seen: first_seen.get(&hex(&hash)).copied().unwrap_or(now),
        });
    }
}

/// 한 회차. `mem`은 앞 회차의 것이다.
pub async fn pass(env: &ExecEnv, want: &Wanted, mem: &mut Memory, now: i64) -> NodeExecWatch {
    let mut out = NodeExecWatch::default();
    let result = pass_in(env, want, mem, now).await;
    out.keys = mem
        .keys
        .iter()
        .map(|k| RpmKey {
            fingerprint: k.fingerprint.clone(),
            name: printable(&k.name),
        })
        .collect();
    match result {
        Ok(false) => {}
        Ok(true) => {
            out.state = ExecWatchState::Active;
            out.entries = mem.entries / 1000 * 1000;
            let mut unknown: Vec<(&Hash, &Seen)> = mem
                .seen
                .iter()
                .filter(|(h, _)| !passes(mem, want, h))
                .collect();
            unknown.sort_by(|(_, a), (_, b)| (a.first_seen, &a.path).cmp(&(b.first_seen, &b.path)));
            out.unknown_total = unknown.len() as u64;
            let folders = by_folder(unknown, |(_, s)| &s.path);
            out.folders = folders
                .iter()
                .map(|(path, files)| UnknownFolder {
                    path: path.clone(),
                    count: files.len() as u64,
                })
                .collect();
            // 폴더마다 하나씩 돌아가며 싣는다: 임시 폴더의 수천 개가 다른 폴더의 몇 개를 밀어내지 않게.
            let longest = folders.iter().map(|(_, f)| f.len()).max().unwrap_or(0);
            out.unknown = (0..longest)
                .flat_map(|i| folders.iter().filter_map(move |(_, files)| files.get(i)))
                .copied()
                .take(MAX_UNKNOWN_FILES)
                .map(|(h, s)| UnknownFile {
                    path: s.path.clone(),
                    sha256: hex(h),
                    first_seen: s.first_seen,
                })
                .collect();
        }
        Err((state, reason)) => {
            out.state = state;
            out.reason = Some(reason);
        }
    }
    out
}

/// 폴더로 묶는다(많은 것부터, 파일의 차례는 그대로). 파일이 많은 폴더부터 하위 폴더로 나누되, 나누면 [`MAX_UNKNOWN_FOLDERS`]개를 넘는
/// 폴더(`/tmp`처럼 하위 폴더가 많은 것)는 그대로 둔다.
fn by_folder<T>(files: Vec<T>, path: impl Fn(&T) -> &str) -> Vec<(String, Vec<T>)> {
    let mut whole: Vec<(String, Vec<T>)> = Vec::new();
    let mut open = vec![("/".to_string(), files)];
    while let Some(i) = (0..open.len()).max_by_key(|i| open[*i].1.len()) {
        let (folder, files) = open.swap_remove(i);
        let base = format!("{}/", folder.trim_end_matches('/'));
        let child = |f: &T| {
            let (name, _) = path(f).strip_prefix(&base)?.split_once('/')?;
            Some(format!("{base}{name}"))
        };
        let children: HashSet<Option<String>> = files.iter().map(child).collect();
        let fits = whole.len() + open.len() + children.len() <= MAX_UNKNOWN_FOLDERS;
        if !fits || children.iter().all(Option::is_none) {
            whole.push((folder, files));
            continue;
        }
        let mut parts: BTreeMap<Option<String>, Vec<T>> = BTreeMap::new();
        for f in files {
            parts.entry(child(&f)).or_default().push(f);
        }
        for (name, files) in parts {
            match name {
                Some(name) => open.push((name, files)),
                None => whole.push((folder.clone(), files)),
            }
        }
    }
    whole.retain(|(_, files)| !files.is_empty());
    whole.sort_by(|(a, x), (b, y)| y.len().cmp(&x.len()).then_with(|| a.cmp(b)));
    whole
}

fn passes(mem: &Memory, want: &Wanted, hash: &Hash) -> bool {
    want.approved.contains(hash)
        || mem.known.contains(hash)
        || mem.evidence.values().any(|files| files.contains(hash))
}

type Failure = (ExecWatchState, String);

fn failed(e: impl std::fmt::Display) -> Failure {
    (ExecWatchState::Error, e.to_string())
}

/// 감시했으면 참, 꺼져 있으면 거짓
async fn pass_in(
    env: &ExecEnv,
    want: &Wanted,
    mem: &mut Memory,
    now: i64,
) -> Result<bool, Failure> {
    if !crate::security::installed(&env.rpm) || !env.db.exists() {
        return Err((
            ExecWatchState::Unsupported,
            "this node does not use RPM packages; only RPM keeps package signatures".into(),
        ));
    }
    // 읽기 전에 적는다: 읽는 사이에 바뀌면 다음 회차에 다시 읽는다.
    let stamp = stamp(&env.db);
    let db_changed = mem.stamp.as_ref() != Some(&stamp);
    if db_changed {
        mem.keys = read_keys(env).await;
    }
    if want.keys.is_empty() {
        // 다시 켜면 처음부터 본다. 커널의 규칙과 근거 파일은 그대로다.
        *mem = Memory {
            stamp: Some(stamp),
            keys: std::mem::take(&mut mem.keys),
            ..Memory::default()
        };
        return Ok(false);
    }
    let trusted: Vec<PgpKey> = mem
        .keys
        .iter()
        .filter(|k| want.keys.contains(&k.fingerprint))
        .cloned()
        .collect();
    if trusted.is_empty() {
        return Err(failed("none of the trusted signing keys is on this node"));
    }
    ensure_policy(&env.ima, env.selinux.exists())?;
    std::fs::create_dir_all(env.evidence())
        .map_err(|e| failed(format!("cannot create {}: {e}", env.evidence().display())))?;

    let names: Vec<String> = trusted.iter().map(|k| k.fingerprint.clone()).collect();
    let fresh = mem.trusted != names;
    if fresh {
        mem.trusted = names;
        mem.evidence = blocking(env, &trusted, |env, keys| load_evidence(&env, &keys)).await?;
        // 앞 데몬이 남긴 DB로 시작한다(그사이의 업데이트로 사라진 꾸러미를 위해).
        mem.known = blocking(env, &trusted, |env, keys| known(&env, &keys)).await?;
    }
    if !mem.scanned {
        for (hash, path) in blocking(env, &trusted, |env, _| running(&env.proc)).await? {
            mem.see(hash, &path, now);
        }
        mem.scanned = true;
    }
    read_log(env, mem, now).await?;
    keep_evidence(env, &trusted, mem).await?;
    if db_changed || fresh {
        let bytes = output(&env.rpmdb, &["--exportdb"]).await.map_err(failed)?;
        write(&env.export(), &bytes).map_err(failed)?;
        mem.known = blocking(env, &trusted, |env, keys| known(&env, &keys)).await?;
        mem.stamp = Some(stamp);
        keep_evidence(env, &trusted, mem).await?;
    }
    Ok(true)
}

/// 파일을 많이 읽는 일을 실행기 밖에서 한다.
async fn blocking<T: Send + 'static>(
    env: &ExecEnv,
    keys: &[PgpKey],
    f: impl FnOnce(ExecEnv, Vec<PgpKey>) -> T + Send + 'static,
) -> Result<T, Failure> {
    let (env, keys) = (env.clone(), keys.to_vec());
    tokio::task::spawn_blocking(move || f(env, keys))
        .await
        .map_err(failed)
}

/// rpm DB(sqlite)와 아직 합치지 않은 쓰기(`-wal`)의 모습
fn stamp(db: &Path) -> Stamp {
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    [db, &wal]
        .iter()
        .map(|p| {
            let m = std::fs::metadata(p).ok().filter(|m| m.len() > 0)?;
            Some((m.modified().ok()?, m.len()))
        })
        .collect()
}

async fn output(program: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let name = program.display();
    let out = tokio::time::timeout(COMMAND_TIMEOUT, command.output())
        .await
        .map_err(|_| format!("{name} did not finish in time"))?
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{name} failed: {}", printable(err.trim())));
    }
    Ok(out.stdout)
}

/// 노드에 있는 서명 키의 글: rpm DB의 것과 이 제품의 것
pub async fn key_blocks(env: &ExecEnv) -> Vec<String> {
    // 키가 하나도 없으면 rpm이 실패로 끝난다.
    let args = ["-q", "gpg-pubkey", "--qf", "%{DESCRIPTION}\\n"];
    let mut text = output(&env.rpm, &args)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    text.push_str(&std::fs::read_to_string(&env.key_file).unwrap_or_default());
    text.split(KEY_BEGIN)
        .skip(1)
        .map(|block| format!("{KEY_BEGIN}{block}"))
        .collect()
}

/// 노드에 있는 서명 키. 지원하지 않는 꼴(v4 RSA가 아님)은 뺀다.
async fn read_keys(env: &ExecEnv) -> Vec<PgpKey> {
    let mut keys: Vec<PgpKey> = Vec::new();
    for block in key_blocks(env).await {
        match PgpKey::parse(&block) {
            Ok(k) if keys.iter().all(|o| o.fingerprint != k.fingerprint) => keys.push(k),
            Ok(_) => {}
            Err(e) => tracing::debug!(error = %e, "skipping an RPM signing key"),
        }
    }
    keys.sort_by(|a, b| a.fingerprint.cmp(&b.fingerprint));
    keys
}

/// 커널에 우리 규칙이 있게 한다. 다른 정책이 있으면 건드리지 않는다. 컨테이너를 빼는 줄이 없는 앞 판의 규칙도 우리 것이다: 뒤에
/// 붙이면 듣지 않으므로 그대로 둔다(그 노드는 다시 켤 때까지 컨테이너를 받지 않는다). `selinux`가 거짓이면 커널이 그 줄을 받지
/// 않으므로 쓰지 않는다.
fn ensure_policy(ima: &Path, selinux: bool) -> Result<(), Failure> {
    if !ima.join("binary_runtime_measurements").exists() {
        return Err((
            ExecWatchState::Unsupported,
            "this kernel has no integrity measurement (IMA)".into(),
        ));
    }
    let path = ima.join("policy");
    let rules = || -> Result<Vec<String>, Failure> {
        let text = std::fs::read_to_string(&path).map_err(|e| {
            let why = format!("the kernel's IMA policy cannot be read: {e}");
            (ExecWatchState::Blocked, why)
        })?;
        let lines = text.lines().map(|l| l.trim().to_string());
        Ok(lines.filter(|l| !l.is_empty()).collect())
    };
    let ours = |have: &[String]| RULES[1..].iter().all(|r| have.iter().any(|h| h == r));
    let have = rules()?;
    if ours(&have) {
        return Ok(());
    }
    // Secure Boot 노드의 커널이 스스로 넣는 규칙은 더해도 남는다(`arch_get_ima_policy`).
    let builtin =
        |l: &String| l.contains("func=KEXEC_KERNEL_CHECK") || l.contains("func=MODULE_CHECK");
    if let Some(other) = have.iter().find(|l| !builtin(l)) {
        return Err((
            ExecWatchState::Blocked,
            format!("another IMA policy is loaded ({})", printable(other)),
        ));
    }
    let wanted = if selinux { &RULES[..] } else { &RULES[1..] };
    let rules_text: String = wanted.iter().map(|r| format!("{r}\n")).collect();
    std::fs::write(&path, rules_text).map_err(|e| {
        let why = format!("the kernel did not take the IMA policy: {e}");
        (ExecWatchState::Blocked, why)
    })?;
    if !ours(&rules()?) {
        return Err(failed("the kernel did not keep the IMA policy"));
    }
    tracing::info!("the kernel now measures executables (until the next reboot)");
    Ok(())
}

/// 기록이 늘었으면 다시 읽는다.
async fn read_log(env: &ExecEnv, mem: &mut Memory, now: i64) -> Result<(), Failure> {
    let count = std::fs::read_to_string(env.ima.join("runtime_measurements_count"))
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok())
        .ok_or_else(|| failed("cannot read the number of IMA measurements"))?;
    if count == mem.entries {
        return Ok(());
    }
    let path = env.ima.join("binary_runtime_measurements");
    let log = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&path).map_err(|e| format!("cannot read the IMA log: {e}"))?;
        ima::parse(&bytes)
    })
    .await
    .map_err(failed)?
    .map_err(failed)?;
    for (i, e) in log.iter().enumerate() {
        if !e.is_boot(i as u64) {
            mem.see(e.hash, &e.label(), now);
        }
    }
    mem.entries = count;
    Ok(())
}

/// 헤더들의 서명을 확인해 믿는 키의 꾸러미만 돌려준다.
fn trusted_packages<'a>(
    bytes: &'a [u8],
    keys: &[PgpKey],
) -> Result<Vec<(&'a [u8], Package)>, String> {
    Ok(rpm_header::split_export(bytes)?
        .into_iter()
        .filter_map(|h| Some((h, rpm_header::verify(h, keys).ok()?)))
        .collect())
}

/// `rpmdb.export`의 믿는 파일. 없거나 깨졌으면 빈 것이다(곧 새로 쓴다).
fn known(env: &ExecEnv, keys: &[PgpKey]) -> HashSet<Hash> {
    let bytes = std::fs::read(env.export()).unwrap_or_default();
    trusted_packages(&bytes, keys)
        .unwrap_or_default()
        .into_iter()
        .flat_map(|(_, p)| p.digests)
        .collect()
}

fn load_evidence(env: &ExecEnv, keys: &[PgpKey]) -> HashMap<String, Vec<Hash>> {
    let mut out = HashMap::new();
    for entry in std::fs::read_dir(env.evidence())
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        // 서명이 맞지 않으면(손댐·거둔 키) 쓰지 않는다. 지우지는 않는다 — 키를 다시 믿을 수 있다.
        let verified = std::fs::read(entry.path())
            .ok()
            .and_then(|h| rpm_header::verify(&h, keys).ok());
        if let Some(p) = verified {
            out.insert(name, p.digests);
        }
    }
    out
}

/// 실행된 파일의 꾸러미 헤더를 `rpmdb.export`에서 근거로 옮긴다.
async fn keep_evidence(env: &ExecEnv, keys: &[PgpKey], mem: &mut Memory) -> Result<(), Failure> {
    let kept: HashSet<&Hash> = mem.evidence.values().flatten().collect();
    let needed: HashSet<Hash> = mem
        .seen
        .keys()
        .filter(|h| mem.known.contains(*h) && !kept.contains(h))
        .copied()
        .collect();
    if needed.is_empty() {
        return Ok(());
    }
    let added = blocking(env, keys, move |env, keys| -> Result<_, String> {
        let bytes = std::fs::read(env.export())
            .map_err(|e| format!("cannot read {}: {e}", env.export().display()))?;
        let mut added = Vec::new();
        for (header, p) in trusted_packages(&bytes, &keys)? {
            if p.digests.iter().any(|d| needed.contains(d)) {
                let name = hex(&Sha256::digest(header));
                write(&env.evidence().join(&name), header)?;
                added.push((name, p.digests));
            }
        }
        Ok(added)
    })
    .await?
    .map_err(failed)?;
    mem.evidence.extend(added);
    // 다시 켠 뒤의 기록에 없는 꾸러미는 더 필요 없다.
    let seen = &mem.seen;
    mem.evidence.retain(|name, files| {
        let used = files.iter().any(|f| seen.contains_key(f));
        if !used {
            let _ = std::fs::remove_file(env.evidence().join(name));
        }
        used
    });
    Ok(())
}

/// 파일을 통째로 바꾼다(쓰다 멈추면 옛것이 남는다).
fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// 지금 떠 있는 프로그램이 실행으로 매핑한 파일의 해시와 경로. 지운 파일도 읽히도록 경로가 아니라 `map_files`로 연다. 그사이 끝난
/// 프로세스는 건너뛴다.
fn running(proc: &Path) -> Vec<(Hash, String)> {
    let mut done = HashSet::new();
    let mut out = Vec::new();
    for entry in std::fs::read_dir(proc).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if !name.as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        let Ok(maps) = std::fs::read(entry.path().join("maps")) else {
            continue;
        };
        for line in String::from_utf8_lossy(&maps).lines() {
            let Some((range, id, path)) = exec_mapping(line) else {
                continue;
            };
            if done.contains(&id) {
                continue;
            }
            if let Some(hash) = hash_file(&entry.path().join("map_files").join(range)) {
                out.push((hash, path));
                done.insert(id);
            }
        }
    }
    out
}

/// `시작-끝 권한 자리 장치 inode 경로` 줄이 파일의 실행 매핑이면 (`map_files` 이름, 장치와 inode, 경로)
fn exec_mapping(line: &str) -> Option<(String, String, String)> {
    let mut rest = line;
    let mut field = || {
        let (f, tail) = rest.split_once(' ')?;
        rest = tail;
        Some(f)
    };
    let (range, perms, _, dev, inode) = (field()?, field()?, field()?, field()?, field()?);
    if !perms.contains('x') || inode == "0" {
        return None;
    }
    // `map_files`의 이름에는 앞의 0이 없다.
    let (from, to) = range.split_once('-')?;
    let short = |s: &str| match s.trim_start_matches('0') {
        "" => "0".to_string(),
        s => s.to_string(),
    };
    let range = format!("{}-{}", short(from), short(to));
    Some((range, format!("{dev} {inode}"), rest.trim().to_string()))
}

fn hash_file(path: &Path) -> Option<Hash> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match file.read(&mut buf).ok()? {
            0 => break,
            n => hasher.update(&buf[..n]),
        }
    }
    Some(hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const HEADER: &[u8] =
        include_bytes!("../../orbivisor-types/tests/fixtures/exec-watch/rocky.hdr");
    const KEY: &str = include_str!("../../orbivisor-types/tests/fixtures/exec-watch/rocky.asc");
    const FINGERPRINT: &str = "fc226859c0860bf0ddb95b085b106c736fedfc85";

    struct Node {
        dir: tempfile::TempDir,
        env: ExecEnv,
        mem: Memory,
        want: Wanted,
        log: Vec<u8>,
        entries: u64,
    }

    impl Node {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let d = dir.path();
            let env = ExecEnv {
                rpm: d.join("rpm"),
                rpmdb: d.join("rpmdb"),
                db: d.join("rpmdb.sqlite"),
                key_file: d.join("product.asc"),
                ..ExecEnv::new(&d.join("sys"), &d.join("proc"), &d.join("data"))
            };
            std::fs::create_dir_all(&env.ima).unwrap();
            std::fs::create_dir_all(&env.proc).unwrap();
            std::fs::write(env.ima.join("policy"), "").unwrap();
            std::fs::create_dir_all(env.selinux.parent().unwrap()).unwrap();
            std::fs::write(&env.selinux, "1").unwrap();
            std::fs::write(d.join("keys"), KEY).unwrap();
            for (path, body) in [
                (&env.rpm, format!("cat {}/keys", d.display())),
                (
                    &env.rpmdb,
                    format!("echo x >> {0}/exports; cat {0}/headers", d.display()),
                ),
            ] {
                std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
                std::fs::set_permissions(path, PermissionsExt::from_mode(0o755)).unwrap();
            }
            let mut node = Self {
                env,
                dir,
                mem: Memory::default(),
                want: Wanted {
                    keys: vec![FINGERPRINT.into()],
                    approved: HashSet::new(),
                },
                log: Vec::new(),
                entries: 0,
            };
            node.packages(HEADER);
            node.ran([1; 32], ima::BOOT_AGGREGATE);
            node
        }

        /// rpm DB에 있는 헤더를 바꾼다.
        fn packages(&self, headers: &[u8]) {
            std::fs::write(self.dir.path().join("headers"), headers).unwrap();
            let mut db = std::fs::read(&self.env.db).unwrap_or_default();
            db.push(0);
            std::fs::write(&self.env.db, db).unwrap();
        }

        /// 커널 기록에 한 줄을 더한다.
        fn ran(&mut self, hash: Hash, path: &str) {
            let hash = [b"sha256:\0", &hash[..]].concat();
            let path = [path.as_bytes(), &[0]].concat();
            let mut data = Vec::new();
            for field in [&hash[..], &path, &[]] {
                data.extend((field.len() as u32).to_le_bytes());
                data.extend(field);
            }
            self.log.extend(10u32.to_le_bytes());
            self.log.extend([7; 20]);
            for field in [&b"ima-sig"[..], &data] {
                self.log.extend((field.len() as u32).to_le_bytes());
                self.log.extend(field);
            }
            self.entries += 1;
            let ima = &self.env.ima;
            std::fs::write(ima.join("binary_runtime_measurements"), &self.log).unwrap();
            std::fs::write(
                ima.join("runtime_measurements_count"),
                format!("{}\n", self.entries),
            )
            .unwrap();
        }

        async fn pass(&mut self) -> NodeExecWatch {
            pass(&self.env, &self.want, &mut self.mem, 1000).await
        }

        async fn unknown(&mut self) -> Vec<String> {
            let out = self.pass().await;
            assert_eq!(out.state, ExecWatchState::Active, "{:?}", out.reason);
            assert_eq!(out.unknown_total, out.unknown.len() as u64);
            out.unknown.into_iter().map(|f| f.path).collect()
        }

        fn policy(&self) -> String {
            std::fs::read_to_string(self.env.ima.join("policy")).unwrap()
        }

        fn exports(&self) -> usize {
            std::fs::read_to_string(self.dir.path().join("exports"))
                .map_or(0, |t| t.lines().count())
        }

        fn restart(&mut self) {
            self.mem = Memory::default();
        }
    }

    /// 실제 꾸러미에 든 파일의 해시
    fn packaged() -> Hash {
        let keys = [PgpKey::parse(KEY).unwrap()];
        rpm_header::verify(HEADER, &keys).unwrap().digests[0]
    }

    /// 꺼져 있으면 키만 알리고 커널 정책을 건드리지 않는다.
    #[tokio::test]
    async fn off_only_reports_the_keys() {
        let mut n = Node::new();
        n.want.keys.clear();
        let out = n.pass().await;
        assert_eq!(out.state, ExecWatchState::Off);
        assert_eq!(out.keys.len(), 1);
        assert_eq!(out.keys[0].fingerprint, FINGERPRINT);
        assert_eq!(n.policy(), "");
        assert_eq!(n.exports(), 0);
    }

    #[tokio::test]
    async fn files_outside_trusted_packages_are_reported() {
        let mut n = Node::new();
        n.ran(packaged(), "/usr/bin/good");
        n.ran([9; 32], "/tmp/a\nb");
        let out = n.pass().await;
        assert_eq!(out.state, ExecWatchState::Active, "{:?}", out.reason);
        assert_eq!(out.unknown_total, 1);
        assert_eq!(
            out.unknown,
            [UnknownFile {
                path: "/tmp/a\\u{a}b".into(),
                sha256: "09".repeat(32),
                first_seen: 1000
            }]
        );
        assert_eq!(n.policy().lines().collect::<Vec<_>>(), RULES);
        // 바뀐 것이 없으면 DB를 다시 읽지 않는다.
        assert_eq!(n.unknown().await.len(), 1);
        assert_eq!(n.exports(), 1);
        // 승인하면 사라진다. 다른 경로의 같은 해시도.
        n.want.approved.insert([9; 32]);
        n.ran([9; 32], "/opt/copy");
        assert!(n.unknown().await.is_empty());
        n.want.approved.clear();
        assert_eq!(n.unknown().await, ["/tmp/a\\u{a}b"]);
        // 첫 줄이 아닌 `boot_aggregate`는 파일이다.
        n.ran([8; 32], ima::BOOT_AGGREGATE);
        assert_eq!(n.unknown().await.len(), 2);
    }

    /// 업데이트로 옛 꾸러미가 DB에서 사라져도 이미 실행된 옛 파일은 통과한다 — 업데이트 직전에 실행돼 아직 판정하지 않은 것도,
    /// 데몬이 다시 시작한 뒤에도.
    #[tokio::test]
    async fn an_update_does_not_make_old_files_unknown() {
        let mut n = Node::new();
        assert!(n.unknown().await.is_empty());
        n.ran(packaged(), "/usr/bin/old");
        n.packages(b"");
        assert!(n.unknown().await.is_empty());
        n.restart();
        assert!(n.unknown().await.is_empty());
        // 데몬이 멈춘 사이의 업데이트
        let mut n = Node::new();
        assert!(n.unknown().await.is_empty());
        n.ran(packaged(), "/usr/bin/old");
        n.packages(b"");
        n.restart();
        assert!(n.unknown().await.is_empty());
    }

    /// 근거도 읽을 때 서명을 본다. 손댄 근거와 거둔 키의 근거는 쓰지 않는다.
    #[tokio::test]
    async fn evidence_is_verified_again() {
        let mut n = Node::new();
        n.ran(packaged(), "/usr/bin/good");
        assert!(n.unknown().await.is_empty());
        n.packages(b"");
        assert!(n.unknown().await.is_empty());
        let files: Vec<_> = std::fs::read_dir(n.env.evidence())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1);
        let mut bytes = std::fs::read(&files[0]).unwrap();
        assert_eq!(bytes, HEADER);
        bytes[200] ^= 1;
        std::fs::write(&files[0], &bytes).unwrap();
        n.restart();
        assert_eq!(n.unknown().await, ["/usr/bin/good"]);
        std::fs::write(&files[0], HEADER).unwrap();
        n.restart();
        assert!(n.unknown().await.is_empty());
        n.want.keys = vec!["0".repeat(40)];
        let out = n.pass().await;
        assert_eq!(out.state, ExecWatchState::Error);
        assert!(out.reason.unwrap().contains("signing keys"));
    }

    /// 이 제품의 키는 파일에서 읽는다. 풀지 못하는 키는 건너뛴다.
    #[tokio::test]
    async fn keys_come_from_rpm_and_the_product() {
        let mut n = Node::new();
        std::fs::write(n.dir.path().join("keys"), "").unwrap();
        let broken = "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nxsmjBmp7CTIf\n-----END PGP PUBLIC KEY BLOCK-----\n";
        std::fs::write(&n.env.key_file, format!("{broken}{KEY}{KEY}")).unwrap();
        assert!(n.unknown().await.is_empty());
        assert_eq!(n.mem.keys.len(), 1);
    }

    /// 다른 정책은 그대로 둔다. 커널이 Secure Boot에서 스스로 넣는 규칙에는 더한다.
    #[tokio::test]
    async fn another_policy_is_left_alone() {
        let mut n = Node::new();
        let policy = n.env.ima.join("policy");
        std::fs::write(&policy, "measure func=FILE_CHECK mask=MAY_READ uid=0 \n").unwrap();
        let out = n.pass().await;
        assert_eq!(out.state, ExecWatchState::Blocked);
        assert!(out.reason.unwrap().contains("FILE_CHECK"));
        assert!(n.policy().contains("FILE_CHECK"));
        std::fs::write(
            &policy,
            "appraise func=KEXEC_KERNEL_CHECK appraise_type=imasig \n",
        )
        .unwrap();
        assert!(n.unknown().await.is_empty());
        assert_eq!(n.policy().lines().collect::<Vec<_>>(), RULES);
        std::fs::remove_file(n.env.ima.join("binary_runtime_measurements")).unwrap();
        assert_eq!(n.pass().await.state, ExecWatchState::Unsupported);
        std::fs::remove_file(&n.env.db).unwrap();
        assert_eq!(n.pass().await.state, ExecWatchState::Unsupported);
    }

    /// 컨테이너 안의 실행은 기록하지 않는다(계획 175 §7). 그 줄은 맨 앞이어야 들으므로 옛 규칙이 든 커널에는 붙이지 않고 감시를
    /// 이어 간다. SELinux가 없으면 커널이 그 줄을 받지 않는다.
    #[tokio::test]
    async fn containers_are_left_out_first_or_not_at_all() {
        const CONTAINERS: &str = "dont_measure obj_type=container_file_t";
        let mut n = Node::new();
        assert!(n.unknown().await.is_empty());
        assert_eq!(n.policy().lines().next(), Some(CONTAINERS));

        let mut n = Node::new();
        let old: String = RULES[1..].iter().map(|r| format!("{r} \n")).collect();
        std::fs::write(n.env.ima.join("policy"), &old).unwrap();
        n.ran([9; 32], "/tmp/x");
        assert_eq!(n.unknown().await, ["/tmp/x"]);
        assert_eq!(n.policy(), old);

        let mut n = Node::new();
        std::fs::remove_file(&n.env.selinux).unwrap();
        assert!(n.unknown().await.is_empty());
        assert_eq!(n.policy().lines().collect::<Vec<_>>(), RULES[1..]);
    }

    /// 끄면 판정만 멈추고 규칙은 남는다. 다시 켜면 처음부터 본다.
    #[tokio::test]
    async fn turning_off_keeps_the_kernel_rules() {
        let mut n = Node::new();
        n.ran([9; 32], "/tmp/x");
        assert_eq!(n.unknown().await.len(), 1);
        let keys = std::mem::take(&mut n.want.keys);
        let out = n.pass().await;
        assert_eq!((out.state, out.unknown_total), (ExecWatchState::Off, 0));
        assert_eq!(n.policy().lines().collect::<Vec<_>>(), RULES);
        n.want.keys = keys;
        assert_eq!(n.unknown().await.len(), 1);
    }

    /// 정책을 쓰기 전에 뜬 프로그램은 매핑된 파일로 본다(지운 파일도).
    #[tokio::test]
    async fn running_programs_are_hashed_once() {
        let mut n = Node::new();
        let p = n.env.proc.join("42");
        std::fs::create_dir_all(p.join("map_files")).unwrap();
        std::fs::create_dir_all(n.env.proc.join("self")).unwrap();
        std::fs::write(
            p.join("maps"),
            "00400000-00401000 r-xp 00000000 fd:00 11 /opt/my tool\n\
             00401000-00402000 rw-p 00000000 fd:00 11 /opt/my tool\n\
             7f0000000000-7f0000001000 r-xp 00001000 fd:00 11 /opt/my tool\n\
             7f1000000000-7f1000001000 r-xp 00000000 fd:00 12 /usr/lib64/old.so (deleted)\n\
             7f2000000000-7f2000001000 r-xp 00000000 00:00 0 [vdso]\n",
        )
        .unwrap();
        std::fs::write(p.join("map_files/400000-401000"), "tool").unwrap();
        std::fs::write(p.join("map_files/7f1000000000-7f1000001000"), "old").unwrap();
        assert_eq!(
            n.unknown().await,
            ["/opt/my tool", "/usr/lib64/old.so (deleted)"]
        );
        let tool: Hash = Sha256::digest(b"tool").into();
        n.want.approved.insert(tool);
        assert_eq!(n.unknown().await, ["/usr/lib64/old.so (deleted)"]);
    }

    /// 임시 폴더의 수천 개가 다른 폴더의 몇 개를 가리지 않는다: 폴더마다 수를 알리고, 목록에는 폴더마다 고르게 싣는다.
    #[tokio::test]
    async fn unknown_files_are_grouped_by_folder() {
        let mut n = Node::new();
        let mut ran = 0u32;
        let mut run = |n: &mut Node, path: String| {
            let mut hash = [4; 32];
            hash[..4].copy_from_slice(&ran.to_be_bytes());
            ran += 1;
            n.ran(hash, &path);
        };
        // 하위 폴더가 많은 폴더는 나누지 않는다.
        for i in 0..300 {
            run(&mut n, format!("/tmp/.tmp{i:03}/tool"));
        }
        for i in 0..150 {
            run(&mut n, format!("/home/admin/app/bin/{i:03}"));
        }
        for path in ["/home/admin/one", "/opt/qemu/bin/qemu", "relative"] {
            run(&mut n, path.into());
        }
        let out = n.pass().await;
        let folders: Vec<(&str, u64)> = (out.folders.iter())
            .map(|f| (f.path.as_str(), f.count))
            .collect();
        assert_eq!(
            folders,
            [
                ("/tmp", 300),
                ("/home/admin/app/bin", 150),
                ("/", 1),
                ("/home/admin", 1),
                ("/opt/qemu/bin", 1),
            ]
        );
        assert_eq!((out.unknown_total, out.unknown.len()), (453, 100));
        for path in ["/opt/qemu/bin/qemu", "relative", "/home/admin/one"] {
            assert!(out.unknown.iter().any(|f| f.path == path), "{path}");
        }
        let of = |folder: &str| {
            out.unknown
                .iter()
                .filter(|f| f.path.starts_with(folder))
                .count()
        };
        assert_eq!((of("/tmp/"), of("/home/admin/app/")), (49, 48));
    }

    /// 많으면 먼저 본 100개와 수만 알리고, 처음 본 때는 다시 시작해도 잇는다.
    #[tokio::test]
    async fn many_unknown_files_are_counted() {
        let mut n = Node::new();
        for i in 0..1500u32 {
            let mut hash = [3; 32];
            hash[..4].copy_from_slice(&i.to_be_bytes());
            n.ran(hash, &format!("/build/{i:04}"));
        }
        let out = n.pass().await;
        assert_eq!((out.unknown_total, out.unknown.len()), (1500, 100));
        assert_eq!(out.entries, 1000);
        assert_eq!(out.unknown[99].path, "/build/0099");
        n.mem = Memory::resume(Some(&out));
        let again = pass(&n.env, &n.want, &mut n.mem, 9000).await;
        assert_eq!(again.unknown, out.unknown);
    }

    /// 읽을 수 없는 기록은 정상으로 보이지 않는다.
    #[tokio::test]
    async fn a_broken_log_is_an_error() {
        let mut n = Node::new();
        n.log.truncate(n.log.len() - 3);
        std::fs::write(n.env.ima.join("binary_runtime_measurements"), &n.log).unwrap();
        let out = n.pass().await;
        assert_eq!(out.state, ExecWatchState::Error);
        assert!(out.reason.unwrap().contains("truncated"));
    }
}
