//! 앞 판으로 내려갈 수 있는지(계획 179): 노드가 준비한 묶음에서 앞 판의 `orbivisord`를 꺼내, 지금 상태(Raft 상태·남은 로그·이 노드의
//! 설정과 로컬 기록)를 `check-state`로 읽어 보게 한다. 같은 입력을 지금 판으로도 돌려, 지금 판도 똑같이 잃는 것은 뺀다.
//!
//! 상태에는 비밀이 있으므로 디스크에 쓰지 않고 파이프로만 준다. 꺼내는 패키지는 설치 때와 같은 확인(묶음 서명·해시·RPM 서명)을
//! 지난 것뿐이고, 그 바이너리는 읽기 전에 스스로 권한과 네트워크를 버린다. 표준 오류는 보지 않는다(값이 섞일 수 있다).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::state_check::{
    CHECK_FORMAT, CheckItem, MAX_PROBLEMS, StateProblemLevel, StateReport,
};
use orbivisor_types::update_bundle::{PackageKind, RollbackSeen, UpdateBundle, UpdateBundleSpec};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::update_bundles::{BundleInstaller, BundleTools, Plan, intact, private_dir};
use crate::updates::tail;

/// 패키지 안의 데몬(rpm·deb 둘 다 `./`로 시작하는 이름으로 싣는다)
const DAEMON: &str = "./usr/bin/orbivisord";
/// 꺼낸 바이너리 크기 상한
const MAX_BINARY: u64 = 512 << 20;
/// `check-state`의 답 크기 상한
const MAX_ANSWER: u64 = 4 << 20;
/// 꺼내기와 확인마다의 한도
const TIMEOUT: Duration = Duration::from_secs(300);

/// 이 노드의 설정 파일과 로컬 기록([`CheckItem::Config`]·[`CheckItem::File`]). 막히는 스레드에서 부른다.
pub trait LocalState: Send + Sync {
    fn items(&self) -> Result<Vec<CheckItem>, String>;
}

/// 클러스터 상태(`Cluster::export_state`의 본문)와 남은 Raft 로그
pub type Snapshot = orbivisor_cluster::recover::RawState;

impl BundleInstaller {
    /// Task `node-rollback-check`: 확인하고 결과를 묶음 상태에 쓴다.
    pub(crate) async fn rollback_check(&self, node: Uuid, id: Uuid) -> Result<(), String> {
        let bundle = self.bundle(id)?;
        if !bundle.status.nodes.contains_key(&node) {
            return Err("prepare the update bundle on this node first".into());
        }
        let result = self.check_rollback(&bundle).await;
        let seen = self.tools.rollback_seen(&result);
        self.record(node, id, |n| n.rollback = Some(seen.clone()))
            .await
            .map_err(|e| format!("cannot record the rollback check: {e}"))?;
        result.map(drop)
    }

    /// 묶음의 판이 지금 상태를 읽을 수 있는지([`BundleTools::check_state`])
    pub(crate) async fn check_rollback(
        &self,
        bundle: &UpdateBundle,
    ) -> Result<StateReport, String> {
        let cluster = self.files.cluster.clone();
        // 다른 노드가 막 만든 기록도 보게 한다.
        cluster.read_barrier().await.map_err(|e| e.to_string())?;
        let read = move || {
            let (_, state) = cluster.export_state().map_err(|e| e.to_string())?;
            let log = cluster.raw_log().map_err(|e| e.to_string())?;
            Ok((state, log))
        };
        self.tools.check_state(bundle, read).await
    }
}

impl BundleTools {
    pub(crate) fn rollback_seen(&self, result: &Result<StateReport, String>) -> RollbackSeen {
        RollbackSeen {
            at: crate::auth::unix_now(),
            from: self.build.clone(),
            error: result.as_ref().err().cloned(),
            report: result.as_ref().ok().cloned(),
        }
    }

    /// 묶음의 판이 `read`가 준 상태([`Snapshot`])와 이 노드의 로컬 기록을 읽을 수 있는지. 읽지 못하는 기록이 있는 것은 오류가 아니라
    /// 답이다.
    pub(crate) async fn check_state(
        &self,
        bundle: &UpdateBundle,
        read: impl FnOnce() -> Result<Snapshot, String> + Send + 'static,
    ) -> Result<StateReport, String> {
        let plan = self.plan(bundle)?;
        let version = plan.manifest.version.clone();
        if !self.is_older(&version) {
            return Err(format!(
                "this node runs {}, which is not newer than {version}",
                self.build
            ));
        }
        for p in &plan.packages {
            if !intact(&self.path(bundle.id, p), p).await {
                return Err(format!(
                    "{} is missing or does not match the signed manifest; prepare the update bundle again",
                    p.file
                ));
            }
        }
        self.check_signatures(bundle.id, &plan).await?;
        let input = self.state_input(read).await?;
        let dir = self
            .root
            .join(bundle.id.to_string())
            .join(format!(".check-{}", Uuid::new_v4()));
        let _dir = CheckDir(dir.clone());
        private_dir(&dir)
            .await
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let daemon = self.extract(bundle.id, &plan, &dir).await?;
        let old = ask(&daemon, &input, &version).await?;
        if old.version != version {
            return Err(format!(
                "the packages of {version} hold Orbivisor {}",
                old.version
            ));
        }
        let mut report = old.without(&ask(&self.exe, &input, &self.build).await?);
        report.cap(MAX_PROBLEMS);
        Ok(report)
    }

    /// `check-state`의 표준 입력
    async fn state_input(
        &self,
        read: impl FnOnce() -> Result<Snapshot, String> + Send + 'static,
    ) -> Result<Vec<u8>, String> {
        let local = self.local.clone();
        let data_format = self.data_format;
        tokio::task::spawn_blocking(move || {
            let (state, log) = read()?;
            // 풀지 않은 그대로 넘긴다: 지금 판의 자료형을 거치면 이 판이 버리는 칸을 앞 판에 묻지 못한다.
            let state: Value = serde_json::from_slice(&state).map_err(|e| e.to_string())?;
            let schema = state["schema_version"].as_u64().unwrap_or_default();
            let mut items = vec![CheckItem::Head {
                format: CHECK_FORMAT,
                data_format,
                schema_version: schema as u32,
            }];
            let rows = |k: &str| state[k].as_array().cloned().unwrap_or_default();
            for row in rows("objects") {
                let kind = row[0].as_str().unwrap_or_default().to_string();
                items.push(CheckItem::Object {
                    kind,
                    resource: row[1].clone(),
                });
            }
            items.extend(
                rows("history")
                    .into_iter()
                    .map(|row| CheckItem::History { row }),
            );
            items.extend(
                log.into_iter()
                    .map(|(index, entry)| CheckItem::Log { index, entry }),
            );
            if let Some(local) = local {
                items.extend(local.items()?);
            }
            let mut out = Vec::new();
            for item in &items {
                serde_json::to_writer(&mut out, item).map_err(|e| e.to_string())?;
                out.push(b'\n');
            }
            Ok(out)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// 데몬 바이너리를 `dir`에 꺼낸다(깔지 않는다).
    async fn extract(&self, bundle: Uuid, plan: &Plan, dir: &Path) -> Result<PathBuf, String> {
        let (script, first, second) = match plan.kind {
            PackageKind::Rpm => (
                r#""$1" "$2" | "$3" -i --quiet --to-stdout "$4" | head -c "$5" > "$6""#,
                self.rpm.with_file_name("rpm2cpio"),
                self.rpm.with_file_name("cpio"),
            ),
            PackageKind::Deb => (
                r#""$1" --fsys-tarfile "$2" | "$3" -xO "$4" | head -c "$5" > "$6""#,
                self.units.config.dpkg.with_file_name("dpkg-deb"),
                self.units.config.dpkg.with_file_name("tar"),
            ),
        };
        let out = dir.join("orbivisord");
        let mut why = String::new();
        for p in &plan.packages {
            let run = tokio::process::Command::new("sh")
                .args(["-c", &format!("umask 077; {script}"), "sh"])
                .arg(&first)
                .arg(self.path(bundle, p))
                .arg(&second)
                .arg(DAEMON)
                .arg((MAX_BINARY + 1).to_string())
                .arg(&out)
                .env("LANG", "C")
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output();
            let ran = tokio::time::timeout(TIMEOUT, run)
                .await
                .map_err(|_| format!("{} could not be read in time", p.file))?
                .map_err(|e| format!("cannot run sh: {e}"))?;
            match tokio::fs::metadata(&out).await.map(|m| m.len()) {
                Ok(1..=MAX_BINARY) => {
                    use std::os::unix::fs::PermissionsExt;
                    tokio::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o700))
                        .await
                        .map_err(|e| e.to_string())?;
                    return Ok(out);
                }
                Ok(0) | Err(_) => why = tail(&String::from_utf8_lossy(&ran.stderr), 3),
                Ok(_) => return Err(format!("the orbivisord in {} is too large", p.file)),
            }
        }
        Err(
            format!("the packages hold no orbivisord to check with {why}")
                .trim_end()
                .into(),
        )
    }
}

impl BundleTools {
    /// 데몬이 멈춘 노드에서 앞 판으로 내려가기(`orbivisord rollback-local`): 이 노드에 온전히 있는 앞 판 묶음 가운데 가장 높은
    /// 것으로, 화면과 같은 확인을 지나야 깐다. `yes`가 아니면 할 일만 `out`에 쓴다. 깔았으면 그 판을 돌려준다.
    pub async fn go_back(
        &self,
        (state, log): Snapshot,
        yes: bool,
        accept_loss: bool,
        out: &mut (dyn std::io::Write + Send),
    ) -> Result<Option<String>, String> {
        let bundle = self.rollback_target(&state).await?;
        let plan = self.plan(&bundle)?;
        let version = plan.manifest.version.clone();
        let mut say = |line: String| writeln!(out, "{line}").map_err(|e| e.to_string());
        say(format!(
            "this node runs {}; going back to {version}",
            self.build
        ))?;
        let report = self.check_state(&bundle, move || Ok((state, log))).await?;
        say(format!("checked {} records", report.checked))?;
        for p in &report.problems {
            let level = match p.level {
                StateProblemLevel::Unreadable => "unreadable",
                StateProblemLevel::Lossy => "lossy",
            };
            let detail = if p.paths.is_empty() {
                p.reason.clone()
            } else {
                p.paths.join(", ")
            };
            say(format!("  {level}: {} {:?}: {detail}", p.what, p.name))?;
        }
        may_go_back(&report, accept_loss)?;
        self.test_install(bundle.id, &plan).await?;
        let command = self.command(bundle.id, &plan);
        if !yes {
            say(format!(
                "\nnothing changed. Run again with --yes to install it:\n  {command}"
            ))?;
            return Ok(None);
        }
        let status = tokio::process::Command::new("sh")
            .args(["-c", &command])
            .stdin(Stdio::null())
            .status()
            .await
            .map_err(|e| format!("cannot run sh: {e}"))?;
        if !status.success() {
            return Err(format!("installing {version} failed ({status})"));
        }
        Ok(Some(version))
    }

    /// 지금 판보다 낮고 이 노드에 패키지가 온전한 묶음 가운데 가장 높은 것
    async fn rollback_target(&self, state: &[u8]) -> Result<UpdateBundle, String> {
        let state: Value = serde_json::from_slice(state).map_err(|e| e.to_string())?;
        let rows = state["objects"].as_array().into_iter().flatten();
        let mut bundles: Vec<UpdateBundle> = rows
            .filter(|row| row[0] == UpdateBundleSpec::KIND.as_str())
            .filter_map(|row| serde_json::from_value(row[1].clone()).ok())
            .filter(|b: &UpdateBundle| self.is_older(&b.name))
            .collect();
        bundles.sort_by(|a, b| orbivisor_types::version::compare(&b.name, &a.name));
        let mut why = Vec::new();
        for b in bundles {
            let found = async {
                for p in &self.plan(&b)?.packages {
                    if !intact(&self.path(b.id, p), p).await {
                        return Err(format!("{} is missing or damaged", p.file));
                    }
                }
                Ok(())
            };
            match found.await {
                Ok(()) => return Ok(b),
                Err(e) => why.push(format!("; {}: {e}", b.name)),
            }
        }
        Err(format!(
            "this node holds no update bundle older than {} to go back to{}",
            self.build,
            why.concat()
        ))
    }
}

/// 이 답으로 내려가도 되는지. 안 되면 무엇 때문인지(종류와 이름)
pub(crate) fn may_go_back(report: &StateReport, accept_loss: bool) -> Result<(), String> {
    let version = &report.version;
    if let Some(names) = named(report, StateProblemLevel::Unreadable) {
        return Err(format!(
            "Orbivisor {version} cannot read the current state: {names}"
        ));
    }
    match named(report, StateProblemLevel::Lossy) {
        Some(names) if !accept_loss => Err(format!(
            "Orbivisor {version} would lose settings of {names}; accept the loss to go back"
        )),
        _ => Ok(()),
    }
}

/// `level`인 문제의 종류와 이름(다섯까지, 나머지는 수). 없으면 `None`
pub(crate) fn named(report: &StateReport, level: StateProblemLevel) -> Option<String> {
    let found: Vec<_> = report
        .problems
        .iter()
        .filter(|p| p.level == level)
        .collect();
    if found.is_empty() {
        return None;
    }
    let mut out: Vec<String> = found
        .iter()
        .take(5)
        .map(|p| format!("{} {:?}", p.what, p.name))
        .collect();
    let rest = (found.len() - out.len()) as u64 + report.more;
    if rest > 0 {
        out.push(format!("and {rest} more"));
    }
    Some(out.join(", "))
}

/// 꺼낸 바이너리의 폴더. Task가 버려져도 지운다.
struct CheckDir(PathBuf);

impl Drop for CheckDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %self.0.display(), error = %e, "cannot remove the extracted version");
        }
    }
}

/// `exe check-state`에 `input`을 주고 답을 읽는다.
async fn ask(exe: &Path, input: &[u8], version: &str) -> Result<StateReport, String> {
    let mut child = tokio::process::Command::new(exe)
        .arg("check-state")
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot run Orbivisor {version}: {e}"))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("the check has no pipes".into());
    };
    let mut answer = Vec::new();
    let talk = async {
        // 명령을 모르는 판은 읽지 않고 끝난다: 쓰기가 끊긴 까닭은 종료 상태가 말한다.
        let write = async move {
            let _ = stdin.write_all(input).await;
        };
        let mut limited = stdout.take(MAX_ANSWER + 1);
        let (_, read) = tokio::join!(write, limited.read_to_end(&mut answer));
        read?;
        // 한도에서 읽기를 그쳤으면 끝나기를 기다리지 않는다.
        drop(limited);
        child.wait().await
    };
    let status = tokio::time::timeout(TIMEOUT, talk)
        .await
        .map_err(|_| format!("Orbivisor {version} did not finish checking the state in time"))?
        .map_err(|e| format!("cannot run Orbivisor {version}: {e}"))?;
    if answer.len() as u64 > MAX_ANSWER {
        return Err(format!("the answer of Orbivisor {version} is too large"));
    }
    if status.code() == Some(2) {
        // clap이 모르는 명령을 거절했다.
        return Err(format!(
            "Orbivisor {version} cannot check the current state, so it cannot be a rollback target"
        ));
    }
    if !status.success() {
        return Err(format!(
            "Orbivisor {version} could not check the state ({status})"
        ));
    }
    serde_json::from_slice(&answer)
        .map_err(|_| format!("Orbivisor {version} gave an unreadable answer"))
}
