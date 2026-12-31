//! 노드 OS의 보안 패치(계획 199): 하루 한 번과 요청 때 배포판의 보안 공지를 확인해 노드 `status.os_patches`에 쓰고, 클러스터
//! 업그레이드(`packages: os`)의 Task `node-os-patch`가 패치를 설치한다.
//!
//! 믿는 것은 배포판의 패키지 서명뿐이다. dnf는 어느 저장소든 `gpgcheck=1`로 돌린다(저장소 설정이 꺼 두었어도). 키는 노드의 저장소 설정이
//! 정한 것(패치 파일이면 노드에 이미 있는 배포판의 키)이다. Orbivisor 자신의 패키지는 업데이트 파일의 몫이라 뺀다.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::OsPackagesReply;
use orbivisor_types::node::{Node, NodeSpec, OS_PATCHING};
use orbivisor_types::os_patch::{
    MAX_NAMES, OsPatchProblem, OsPatchReport, OsPatchScope, PackageManager, parse_apt, plain_names,
};
use orbivisor_types::os_patch_cmd::{self as cmd, OsName};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::VmSpec;
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::auth::{Action, Principal};
use crate::backups::{check_online, now};
use crate::error::{ApiError, Json};
use crate::os_patch_files::{PatchFiles, Source, chosen};
use crate::resources::lookup;
use crate::state::AppState;
use crate::tasks::create_task;
use crate::updates::{Updates, change_status, other_upgrade, sh_quote, tail};

/// 확인 명령 하나의 한도. 저장소 목록을 새로 받을 때 가장 오래 걸린다.
const CHECK_TIMEOUT: Duration = Duration::from_secs(600);
const ERROR_LINES: usize = 5;
/// 상태와 Task에 남기는 오류의 길이
const MAX_ERROR: usize = 1_000;
/// 확인 명령 하나의 출력에서 담는 양
const MAX_OUTPUT: u64 = 32 << 20;
/// 스크립트에 싣는 게스트 패키지 이름의 수
const MAX_GUEST_NAMES: usize = 50_000;
/// 고른 패치 파일이 바뀌었는지 보는 간격
const SOURCE_POLL: Duration = Duration::from_secs(5);
/// 다른 노드가 메모리에 둔 공지를 받는 시간
const REPORT_TIMEOUT: Duration = Duration::from_secs(5);
/// 결과를 쓰지 못했을 때 쉬는 시간
const WRITE_RETRY: Duration = Duration::from_secs(60);

/// 이 노드의 패키지 도구
#[derive(Debug, Clone)]
pub struct OsPatchConfig {
    pub dnf: PathBuf,
    pub apt_get: PathBuf,
    pub rpm: PathBuf,
    pub dpkg_query: PathBuf,
    pub os_release: PathBuf,
    /// 지금 도는 커널(`/proc/sys/kernel/osrelease`)
    pub running_kernel: PathBuf,
    /// 재부팅이 필요하다는 표시(Debian·Ubuntu)
    pub reboot_flag: PathBuf,
    /// 다음에 켤 커널을 가리키는 링크(Debian·Ubuntu). 있는 첫 번째를 본다.
    pub kernel_links: Vec<PathBuf>,
    pub first_check: Duration,
    pub check_interval: Duration,
}

impl OsPatchConfig {
    /// 이 노드의 OS
    pub(crate) fn os(&self) -> Option<OsName> {
        let text = std::fs::read_to_string(&self.os_release).ok()?;
        OsName::parse(&text, std::env::consts::ARCH)
    }

    /// 이 노드의 패키지 관리자. 둘 다 없으면 None(macOS 등)
    pub fn manager(&self) -> Option<PackageManager> {
        if self.dnf.exists() {
            Some(PackageManager::Dnf)
        } else if self.apt_get.exists() {
            Some(PackageManager::Apt)
        } else {
            None
        }
    }

    async fn run(&self, program: &Path, args: &[&str]) -> Result<std::process::Output, String> {
        let cannot = |e: std::io::Error| format!("cannot run {}: {e}", program.display());
        let mut child = tokio::process::Command::new(program)
            .args(args)
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(cannot)?;
        // orbivisord는 OOM killer가 고르지 않게 되어 있고 자식은 그것을 물려받는다. 메모리가 모자라면 VM보다 먼저 끝나게 한다.
        if let Some(pid) = child.id() {
            let _ = std::fs::write(format!("/proc/{pid}/oom_score_adj"), "500");
        }
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let ended = async { tokio::join!(child.wait(), gather(stdout), gather(stderr)) };
        let (status, stdout, stderr) = tokio::time::timeout(CHECK_TIMEOUT, ended)
            .await
            .map_err(|_| format!("{} did not finish in time", program.display()))?;
        if stdout.len() as u64 >= MAX_OUTPUT {
            return Err(format!("{} printed too much", program.display()));
        }
        Ok(std::process::Output {
            status: status.map_err(cannot)?,
            stdout,
            stderr,
        })
    }

    /// 성공한 명령의 표준 출력
    async fn text(&self, program: &Path, args: &[&str]) -> Result<String, String> {
        let out = self.run(program, args).await?;
        if !out.status.success() {
            return Err(format!(
                "{} {} failed ({}): {}",
                program.file_name().unwrap_or_default().to_string_lossy(),
                args.join(" "),
                out.status,
                tail(&String::from_utf8_lossy(&out.stderr), ERROR_LINES)
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// 설치된 패키지의 이름(폐쇄망의 패치 파일에 담을 것을 정한다). Orbivisor 자신은 뺀다.
    pub async fn package_names(&self) -> Result<Vec<String>, String> {
        let text = match self.manager() {
            Some(PackageManager::Dnf) => self.text(&self.rpm, cmd::RPM_NAMES).await?,
            Some(PackageManager::Apt) => self.text(&self.dpkg_query, cmd::DPKG_NAMES).await?,
            None => return Err("this node has neither dnf nor apt".into()),
        };
        Ok(plain_names(text.lines()))
    }
}

/// 끝까지 읽되 [`MAX_OUTPUT`]까지만 담는다.
async fn gather(from: Option<impl tokio::io::AsyncRead + Unpin>) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(mut from) = from {
        let _ = (&mut from).take(MAX_OUTPUT).read_to_end(&mut out).await;
        let _ = tokio::io::copy(&mut from, &mut tokio::io::sink()).await;
    }
    out
}

/// 상태와 Task에 적을 오류. 저장소 주소의 계정은 가린다: 노드를 볼 수 있는 누구나 읽는다.
fn shown(e: &str) -> String {
    cmd::shown_error(e, MAX_ERROR)
}

/// 이 노드의 지난 확인(CVE의 설명까지). 크기 때문에 상태에는 설명 없이 쓴다.
pub type LastOsPatches = Arc<Mutex<Option<OsPatchReport>>>;

/// 이 노드의 OS 패치. 확인은 한 번에 하나만 돈다.
pub struct OsPatches {
    pub config: OsPatchConfig,
    /// 설치를 orbivisord 밖의 일시 유닛에서 돌리고 이어 보는 것
    units: Arc<Updates>,
    /// 폐쇄망의 패치 파일. 없으면(시험) 늘 노드의 저장소를 쓴다.
    files: Option<PatchFiles>,
    /// 확인·설치·패치 파일의 마운트를 한 번에 하나로 한다.
    lock: tokio::sync::Mutex<()>,
    last: LastOsPatches,
}

impl OsPatches {
    pub fn new(config: OsPatchConfig, units: Arc<Updates>) -> Self {
        Self {
            config,
            units,
            files: None,
            lock: tokio::sync::Mutex::new(()),
            last: LastOsPatches::default(),
        }
    }

    pub fn with_last(mut self, last: LastOsPatches) -> Self {
        self.last = last;
        self
    }

    pub fn with_files(mut self, files: PatchFiles) -> Self {
        self.files = Some(files);
        self
    }

    pub fn manager(&self) -> Option<PackageManager> {
        self.config.manager()
    }

    /// 이 노드의 OS 이름표
    fn os(&self) -> Option<OsName> {
        self.config.os()
    }

    /// 클러스터가 고른 패치 파일
    fn chosen(&self) -> Option<Uuid> {
        chosen(&self.files.as_ref()?.cluster)
    }

    /// 고른 패치 파일을 연다. 고르지 않았으면 None(노드의 저장소). 다 쓰면 [`Self::close`]
    async fn open(&self) -> Result<Option<Source>, String> {
        let Some(files) = &self.files else {
            return Ok(None);
        };
        let Some(id) = chosen(&files.cluster) else {
            files.forget().await;
            return Ok(None);
        };
        let os = self.os().ok_or("cannot tell which OS this node runs")?;
        files.open(id, &os).await.map(Some)
    }

    async fn close(&self) {
        if let Some(files) = &self.files {
            files.close().await;
        }
    }

    /// `source`(패치 파일을 가리키는 인자)를 앞에 붙인 [`Self::text`]
    async fn from(
        &self,
        program: &Path,
        source: &[String],
        args: &[&str],
    ) -> Result<String, String> {
        let all: Vec<&str> = (source.iter().map(String::as_str))
            .chain(args.iter().copied())
            .collect();
        self.config.text(program, &all).await
    }

    /// 보안 공지를 새로 확인한다. 실패하면 `error`와 `problem`만 있다.
    pub async fn check(&self) -> OsPatchReport {
        let _guard = self.lock.lock().await;
        let Some(manager) = self.manager() else {
            return OsPatchReport::default();
        };
        let chosen = self.chosen();
        let found = match self.open().await {
            Err(e) => Err((OsPatchProblem::Source, e)),
            Ok(source) => {
                let args = source.as_ref().map_or(&[][..], |s| &s.args);
                let found = match manager {
                    PackageManager::Dnf => self.check_dnf(args).await,
                    PackageManager::Apt => self.check_apt(args).await,
                };
                (found.map(|mut r| {
                    if let Some(s) = source {
                        r.advisories_missing |= !s.advisories;
                        r.source_made = s.made;
                    }
                    r
                }))
                .map_err(|e| (OsPatchProblem::of(&e), e))
            }
        };
        self.close().await;
        let mut report = found.unwrap_or_else(|(problem, e)| OsPatchReport {
            checked_at: Some(now()),
            manager: Some(manager),
            problem: Some(problem),
            error: Some(shown(&e)),
            ..OsPatchReport::default()
        });
        report.source = chosen;
        report.os = self.os().map(|o| o.slug());
        report.reboot_required = self.reboot_required().await;
        report
    }

    async fn check_dnf(&self, source: &[String]) -> Result<OsPatchReport, String> {
        let dnf = &self.config.dnf;
        let list = self.from(dnf, source, cmd::DNF_LIST).await?;
        let info = self.from(dnf, source, cmd::DNF_INFO).await?;
        let all = self.from(dnf, source, cmd::DNF_UPGRADES).await?;
        let reboot = self.reboot_required().await;
        let mut report = OsPatchReport::from_dnf(&info, &list, &all, reboot, now())?;
        // 공지 정보가 없는 저장소(사내 미러)를 "공지 없음"으로 보이지 않는다.
        if cmd::dnf_without_advisories(&list, &all) {
            let any = self.from(dnf, source, cmd::DNF_ANY).await?;
            report.advisories_missing = any.trim().is_empty();
        }
        Ok(report)
    }

    async fn check_apt(&self, source: &[String]) -> Result<OsPatchReport, String> {
        let simulated = self.apt_simulate(source).await?;
        Ok(OsPatchReport::from_apt(&simulated, now()))
    }

    /// 목록을 새로 받고 올릴 것을 본다.
    async fn apt_simulate(&self, source: &[String]) -> Result<String, String> {
        let apt = &self.config.apt_get;
        self.from(apt, source, cmd::APT_UPDATE).await?;
        self.from(apt, source, cmd::APT_SIMULATE).await
    }

    /// 설치한 패치가 재부팅해야 적용되는지. 저장소에 닿지 않고 노드 안에서만 본다.
    pub async fn reboot_required(&self) -> bool {
        let c = &self.config;
        let running = std::fs::read_to_string(&c.running_kernel).unwrap_or_default();
        match self.manager() {
            Some(PackageManager::Dnf) => {
                let says = c.run(&c.dnf, cmd::DNF_NEEDS_RESTARTING).await;
                let last = c.text(&c.rpm, cmd::RPM_KERNELS).await.unwrap_or_default();
                says.is_ok_and(|o| cmd::says_reboot(&String::from_utf8_lossy(&o.stdout)))
                    || cmd::rpm_kernel_waits(&running, &last)
            }
            Some(PackageManager::Apt) => {
                c.reboot_flag.exists() || cmd::linked_kernel_waits(&running, &c.kernel_links)
            }
            None => false,
        }
    }

    /// 확인해 노드 `node`의 상태에 쓴다. 확인에 실패하면 지난 공지를 남기고 까닭만 더한 뒤 그 까닭을 돌려준다. `Err`는 쓰지 못한 것이다.
    pub(crate) async fn refresh(
        &self,
        cluster: &Cluster,
        node: Uuid,
    ) -> Result<Option<String>, String> {
        let full = self.check().await;
        let error = full.error.clone();
        let report = full.without_flaws();
        if error.is_none() {
            *self.last.lock().unwrap() = Some(full);
        }
        change_status(cluster, node, |status| {
            let old = status.os_patches.take().unwrap_or_default();
            status.os_patches = Some(old.followed_by(report.clone()));
            true
        })
        .await
        .map_err(|e| format!("cannot record the security update check: {e}"))?;
        Ok(error)
    }

    /// 지난 확인이 지금 고른 것과 다른 원본으로 한 것인지. 결과가 없어진 것(섞인 버전에서 옛 노드가 상태를 다시 썼다)도 새로 확인한다.
    fn source_changed(&self, cluster: &Cluster, node: Uuid) -> bool {
        let node = cluster.get::<NodeSpec>(node).ok().flatten();
        node.is_some_and(|n| (n.status.os_patches).is_none_or(|r| r.source != self.chosen()))
    }

    /// 켠 직후: 재부팅이 필요한지만 다시 보고 쓴다(업그레이드의 건강 확인이 새 커널로 켜졌는지 본다).
    async fn refresh_reboot(&self, cluster: &Cluster, node: Uuid) {
        let required = self.reboot_required().await;
        let written = change_status(cluster, node, |status| {
            let r = status.os_patches.get_or_insert_with(OsPatchReport::default);
            let changed = r.reboot_required != required || r.manager.is_none();
            r.reboot_required = required;
            r.manager = self.manager();
            changed
        })
        .await;
        if let Err(e) = written {
            tracing::warn!(error = %e, "cannot record whether a reboot is needed");
        }
    }

    /// Task `node-os-patch`: 일시 유닛에서 패치를 설치하고 다시 확인한다. 남은 심각·중요 공지는 경고로 돌려준다.
    pub(crate) async fn install(
        &self,
        cluster: &Cluster,
        node: Uuid,
        task: Uuid,
        scope: OsPatchScope,
        resume: bool,
    ) -> Result<Option<String>, String> {
        if !resume && let Some(other) = other_upgrade(cluster, task) {
            return Err(format!(
                "upgrade_in_progress: node {other:?} is being upgraded"
            ));
        }
        {
            // 설치하는 동안 확인 명령이 패키지 잠금을 두고 겨루지 않게 한다.
            let _guard = self.lock.lock().await;
            let ran = (self.units)
                .run_bundle(task, resume, self.install_script(scope))
                .await;
            self.close().await;
            ran.map_err(|e| shown(&e))?;
        }
        // 재부팅이 필요한지를 쓰지 못하면 업그레이드가 재부팅하지 않고 지나간다: 실패로 알린다.
        if let Some(e) = self.refresh(cluster, node).await? {
            tracing::warn!(error = %e, "security update check after patching failed");
        }
        let left = cluster
            .get::<NodeSpec>(node)
            .ok()
            .flatten()
            .and_then(|n| n.status.os_patches)
            .filter(|r| r.error.is_none())
            .map_or(0, |r| r.counts.urgent());
        Ok((left > 0).then(|| {
            format!("{left} critical or important security advisories are still not installed")
        }))
    }

    /// 설치 명령. 사용자 글이 들어가지 않는다: 범위는 enum이고 apt의 패키지 이름은 apt가 준 것 가운데 이름 꼴인 것만 쓴다.
    /// 패치 파일을 고른 클러스터면 마운트해 두고(설치가 끝나면 [`Self::install`]이 푼다) 그것만 쓰게 한다.
    async fn install_script(&self, scope: OsPatchScope) -> Result<String, String> {
        let source = self.open().await?.map(|s| s.args).unwrap_or_default();
        match self.manager() {
            Some(PackageManager::Dnf) => Ok(dnf_script(&self.config.dnf, &source, scope)),
            Some(PackageManager::Apt) => {
                let simulated = self.apt_simulate(&source).await?;
                let names: Vec<String> = match scope {
                    OsPatchScope::Security => {
                        parse_apt(&simulated).0.into_iter().map(|a| a.id).collect()
                    }
                    OsPatchScope::All => crate::updates::parse_simulate(&simulated)
                        .into_iter()
                        .map(|p| p.name)
                        .collect(),
                };
                Ok(apt_script(&self.config.apt_get, &source, &names))
            }
            None => Err("this node has neither dnf nor apt".into()),
        }
    }
}

/// 셸에 넘길 인자들(하나마다 따옴표로 감싸고 앞에 빈칸)
fn quoted(args: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let quoted = args
        .into_iter()
        .map(|a| format!(" {}", sh_quote(a.as_ref())));
    quoted.collect()
}

fn dnf_script(dnf: &Path, source: &[String], scope: OsPatchScope) -> String {
    format!(
        "{}{}{}",
        sh_quote(&dnf.display().to_string()),
        quoted(source),
        quoted(cmd::dnf_upgrade_args(scope == OsPatchScope::Security)),
    )
}

/// 올릴 것이 없으면 아무것도 하지 않는다.
fn apt_script(apt_get: &Path, source: &[String], names: &[String]) -> String {
    let Some(args) = cmd::apt_upgrade_args(names.iter().map(String::as_str)) else {
        return "true".into();
    };
    format!(
        "{}{}{}",
        sh_quote(&apt_get.display().to_string()),
        quoted(source),
        quoted(args)
    )
}

/// 켠 직후 재부팅 필요를 보고, `first_check` 뒤와 `check_interval`마다 공지를 확인한다. 패키지 관리자가 있는 노드에서 돈다.
pub struct OsPatchAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl OsPatchAgent {
    pub fn spawn(cluster: Arc<Cluster>, node: Uuid, patches: Arc<OsPatches>) -> Self {
        let (shutdown, mut rx) = oneshot::channel();
        let run = async move {
            patches.refresh_reboot(&cluster, node).await;
            let mut next = Instant::now() + patches.config.first_check;
            loop {
                // 패치 파일을 바꾸면 기다리지 않고 그것으로 다시 확인한다.
                loop {
                    tokio::time::sleep(SOURCE_POLL).await;
                    if Instant::now() >= next || patches.source_changed(&cluster, node) {
                        break;
                    }
                }
                match patches.refresh(&cluster, node).await {
                    Ok(None) => {}
                    Ok(Some(e)) => tracing::warn!(error = %e, "security update check failed"),
                    Err(e) => {
                        // 쓰지 못했으면 원본이 아직 다르게 보인다: 확인을 쉬지 않고 되풀이하지 않는다.
                        tracing::warn!(error = %e, "security update check failed");
                        tokio::time::sleep(WRITE_RETRY).await;
                    }
                }
                next = Instant::now() + patches.config.check_interval;
            }
        };
        Self {
            shutdown,
            task: tokio::spawn(async move {
                tokio::select! {
                    _ = &mut rx => {}
                    () = run => {}
                }
            }),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// OS 패치를 확인하지 않는 노드(위트니스, dnf도 apt도 없는 노드)면 400 `os_patches_unsupported`
pub(crate) fn check_supported(node: &Node) -> Result<(), ApiError> {
    if node.spec.witness || node.status.os_patches.is_none() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "os_patches_unsupported",
            format!(
                "node {:?} does not report OS security updates (it has neither dnf nor apt)",
                node.name
            ),
        ));
    }
    Ok(())
}

/// 노드의 OS에 설치하지 않은 보안 공지의 목록. 노드의 `status.os_patches`와 같고 CVE마다의 설명(`flaws`)이 더 있다: 설명은 그 노드가 지난 확인에서
/// 읽어 메모리에만 둔다. 그 노드에 닿지 못하거나 켜고 아직 확인하지 않았거나 옛 버전이면 `flaws` 없이 준다. 확인한 적이 없으면 `checked_at`이 없다.
#[utoipa::path(get, path = "/nodes/{key}/os-patches", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = OsPatchReport), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_node_os_patches(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    UrlPath(key): UrlPath<String>,
) -> Result<Json<OsPatchReport>, ApiError> {
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let brief = node.status.os_patches.clone().unwrap_or_default();
    if brief.advisories.is_empty() {
        return Ok(Json(brief));
    }
    let full = match last_report(&state, &node).await {
        Ok(r) => r.filter(|r| r.checked_at == brief.checked_at),
        Err(e) => {
            tracing::debug!(node = %node.name, error = %e, "cannot read the CVE descriptions");
            None
        }
    };
    let advisories = full.map_or(brief.advisories, |r| r.advisories);
    Ok(Json(OsPatchReport {
        advisories,
        ..brief
    }))
}

/// 노드가 지난 확인에서 본 것(CVE의 설명까지)
async fn last_report(state: &AppState, node: &Node) -> Result<Option<OsPatchReport>, String> {
    if node.id == state.node {
        let own = state.os_packages.as_ref();
        return Ok(own
            .ok_or("this node does not patch its OS")?
            .patches()
            .await);
    }
    if !node.status.online {
        return Err("offline".into());
    }
    let (peers, addr) = crate::node_logs::peer_of(state, node).map_err(|e| e.message)?;
    let report = peers
        .os_patches(NodeId(node.id), &addr, REPORT_TIMEOUT)
        .await;
    report.map_err(|s| s.message().to_string())
}

/// 노드의 보안 공지를 지금 확인할 Task(`node-os-patch-check`, 그 노드에서 돈다)를 돌려준다(202). 결과는 Node
/// `status.os_patches`에 쓴다. 끝나지 않은 확인이 있으면 그것을 돌려준다. dnf도 apt도 없는 노드면 400
/// `os_patches_unsupported`, 오프라인이면 409 `node_offline`, 옛 노드가 남았으면 409 `cluster_upgrading`.
#[utoipa::path(post, path = "/nodes/{key}/os-patches/check", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn check_os_patches(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    UrlPath(key): UrlPath<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, NodeSpec::KIND)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    crate::cluster::require_feature(&state.cluster, OS_PATCHING)?;
    check_supported(&node)?;
    check_online(&state, node.id)?;
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let mut open =
        (tasks.into_iter()).filter(|t| t.spec.node == node.id && !t.status.state.is_finished());
    if let Some(task) =
        open.find(|t| t.spec.op == TaskOp::NodeOsPatchCheck || t.spec.op.is_node_upgrade())
    {
        if task.spec.op != TaskOp::NodeOsPatchCheck {
            return Err(ApiError::conflict(
                "upgrade_in_progress",
                format!(
                    "node {:?} is being patched or upgraded; it checks again when that ends",
                    node.name
                ),
            ));
        }
        return Ok((StatusCode::ACCEPTED, Json(task)));
    }
    let task = create_task(&state.cluster, TaskOp::NodeOsPatchCheck, node.id, node.id).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// `GET /os-patches/script`의 값
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PatchScriptQuery {
    /// OS 이름표(노드 `status.os_patches.os`, `rocky-10-x86_64`)
    pub os: String,
}

const NAMES_TIMEOUT: Duration = Duration::from_secs(30);
/// 인터넷이 되는 PC에서 도는 본문. 앞의 값과 패키지 이름은 [`script`]가 붙인다.
const SCRIPT: &str = include_str!("../assets/patch-iso.sh");

/// 폐쇄망에 가져갈 패치 파일(ISO)을 만드는 셸 스크립트. 인터넷이 되는, 같은 OS의 PC에서 실행하면 그 OS를 쓰는 노드들에 설치된
/// 패키지의 최신 버전과 보안 공지를 배포판의 저장소에서 받아 ISO 하나로 묶는다. 그 ISO를 ISO 저장소에 올리고 설정 `os_patches.source`로
/// 고른다. 이 OS의 게스트에 설치된 패키지도 담는다(지난 확인 때의 이름). 답하지 못한 노드의 수는 스크립트의 `SKIPPED`에 적는다(이름은 적지 않는다 — 밖으로 가져가는 파일이다). 이 OS를 쓰는 노드도 게스트도 없으면 404, 아무 노드도 답하지 않으면 503.
#[utoipa::path(get, path = "/os-patches/script", tag = "nodes", params(PatchScriptQuery),
    responses((status = 200, content_type = "text/x-shellscript", description = "a POSIX shell script", body = String),
        (status = "4XX", body = crate::error::ErrorBody), (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_patch_script(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(query): Query<PatchScriptQuery>,
) -> Result<Response, ApiError> {
    state.authorize(&principal, Action::Write, NodeSpec::KIND)?;
    crate::cluster::require_feature(&state.cluster, OS_PATCHING)?;
    let os = OsName::from_slug(&query.os)
        .ok_or_else(|| ApiError::bad_request("os must look like rocky-10-x86_64"))?;
    let mut nodes = state.cluster.list::<NodeSpec>()?.1;
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    let manager_of = |r: &Option<OsPatchReport>| {
        let r = r.as_ref().filter(|r| r.os.as_deref() == Some(&query.os));
        r.and_then(|r| r.manager)
    };
    // 이 OS를 쓰는 노드와, 이 OS의 게스트가 도는 노드
    let hosts: Vec<(Uuid, PackageManager)> = (nodes.iter())
        .filter_map(|n| Some((n.id, manager_of(&n.status.os_patches)?)))
        .collect();
    let vms = state.cluster.list::<VmSpec>()?.1;
    let guests: Vec<(Uuid, PackageManager)> = (vms.iter())
        .filter_map(|vm| Some((vm.status.node?, manager_of(&vm.status.os_patches)?)))
        .collect();
    let both = || hosts.iter().chain(&guests);
    nodes.retain(|n| both().any(|(id, _)| *id == n.id));
    // 노드가 아는 것이 먼저다. 게스트는 거짓을 말할 수 있으므로 가장 많은 것을 쓴다.
    let votes = |m: PackageManager| guests.iter().filter(|(_, g)| *g == m).count();
    let most = if votes(PackageManager::Apt) > votes(PackageManager::Dnf) {
        PackageManager::Apt
    } else {
        PackageManager::Dnf
    };
    let Some(manager) = both().next().map(|_| hosts.first().map_or(most, |h| h.1)) else {
        return Err(ApiError::not_found(format!(
            "no node and no guest is known to run {}",
            query.os
        )));
    };
    let mut got = Collected::default();
    let asks = nodes.into_iter().map(|node| {
        let (state, os) = (state.clone(), query.os.clone());
        async move { (node.name.clone(), node_names(&state, &node, &os).await) }
    });
    for (node, reply) in futures_util::future::join_all(asks).await {
        match reply {
            Ok(r) => got.add(&r),
            Err(e) => {
                tracing::warn!(node, error = %e, "cannot list the packages of a node");
                got.skipped += 1;
            }
        }
    }
    if got.names.is_empty() && got.guest_names.is_empty() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "node_unreachable",
            format!("no node that runs {} answered", query.os),
        ));
    }
    let text = script(&os, manager, &got);
    let name = format!("attachment; filename=\"orbivisor-patch-{}.sh\"", os.slug());
    let headers = [
        (
            header::CONTENT_TYPE,
            "text/x-shellscript; charset=utf-8".to_string(),
        ),
        (header::CONTENT_DISPOSITION, name),
    ];
    Ok((headers, text).into_response())
}

/// 노드 하나와 그 게스트들 가운데 OS가 `os`인 것에 설치된 패키지의 이름
async fn node_names(state: &AppState, node: &Node, os: &str) -> Result<OsPackagesReply, String> {
    if node.id == state.node {
        let own = state
            .os_packages
            .as_ref()
            .ok_or("this node does not patch its OS")?;
        return own.names(os).await;
    }
    if !node.status.online {
        return Err("offline".into());
    }
    let (peers, addr) = crate::node_logs::peer_of(state, node).map_err(|e| e.message)?;
    let names = peers
        .os_packages(NodeId(node.id), &addr, os, NAMES_TIMEOUT)
        .await;
    names.map_err(|s| s.message().to_string())
}

/// 노드들이 답한 패키지 이름
#[derive(Debug, Default)]
struct Collected {
    names: BTreeSet<String>,
    guest_names: BTreeSet<String>,
    /// 이름이 든 노드와 게스트의 수, 답하지 못한 노드의 수
    servers: u32,
    guests: u32,
    skipped: u32,
}

impl Collected {
    /// 이름은 여기서 다시 거른다(다른 노드가 준 것이다).
    fn add(&mut self, r: &OsPackagesReply) {
        self.names
            .extend(plain_names(r.names.iter().map(String::as_str)));
        for part in r.guest_names.chunks(MAX_NAMES) {
            self.guest_names
                .extend(plain_names(part.iter().map(String::as_str)));
        }
        self.servers += u32::from(!r.names.is_empty());
        self.guests += r.guests;
    }
}

/// 값과 이름을 앞에 붙인 스크립트. 노드의 것은 다 담고, 게스트의 것은 [`MAX_GUEST_NAMES`]개까지 담는다. 넘치면 스크립트가 알린다.
fn script(os: &OsName, manager: PackageManager, got: &Collected) -> String {
    let manager = match manager {
        PackageManager::Dnf => "dnf",
        PackageManager::Apt => "apt",
    };
    let more: Vec<&String> = got.guest_names.difference(&got.names).collect();
    let cut = u8::from(more.len() > MAX_GUEST_NAMES);
    let mut out = format!(
        "#!/bin/sh\n# Orbivisor: makes the OS patch file for {id} {major} ({arch}).\n\
         # Run it as root on a PC that has internet access and runs the same OS.\n\
         OS_ID='{id}'\nOS_MAJOR='{major}'\nARCH='{arch}'\nMANAGER='{manager}'\nSERVERS='{}'\nGUESTS='{}'\nSKIPPED='{}'\nCUT='{cut}'\n\
         names() {{ cat <<'NAMES'\n",
        got.servers,
        got.guests,
        got.skipped,
        id = os.id,
        major = os.major,
        arch = os.arch,
    );
    for name in got
        .names
        .iter()
        .chain(more.into_iter().take(MAX_GUEST_NAMES))
    {
        out.push_str("- ");
        out.push_str(name);
        out.push('\n');
    }
    out.push_str("NAMES\n}\n\n");
    out.push_str(SCRIPT);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dnf_command_always_checks_signatures_and_leaves_orbivisor_alone() {
        let s = dnf_script(Path::new("/usr/bin/dnf"), &[], OsPatchScope::Security);
        assert!(s.starts_with("'/usr/bin/dnf' '-y' "), "{s}");
        assert!(s.contains("'--setopt=*.gpgcheck=1'") && s.contains("'--exclude=orbivisor*'"));
        assert!(s.ends_with("'upgrade' '--security'"), "{s}");
        assert!(dnf_script(Path::new("dnf"), &[], OsPatchScope::All).ends_with("'upgrade'"));
    }

    #[test]
    fn apt_names_cannot_become_options_or_shell() {
        let names = [
            "openssl",
            "libssl3t64:amd64",
            "-o",
            "a;reboot",
            "$(x)",
            "orbivisor",
            "g++",
        ];
        let s = apt_script(Path::new("/usr/bin/apt-get"), &[], &names.map(String::from));
        assert!(
            s.ends_with("'install' '--only-upgrade' 'openssl' 'libssl3t64:amd64' 'g++'"),
            "{s}"
        );
        assert_eq!(apt_script(Path::new("apt-get"), &[], &[]), "true");
    }

    #[test]
    fn a_closed_network_is_told_apart_from_other_failures() {
        let e = "dnf … failed: Error: Failed to download metadata for repo 'baseos'";
        assert_eq!(OsPatchProblem::of(e), OsPatchProblem::Unreachable);
        assert_eq!(
            OsPatchProblem::of("rpmdb open failed"),
            OsPatchProblem::Failed
        );
    }

    #[test]
    fn the_script_carries_only_plain_names() {
        let os = OsName::from_slug("rocky-10-x86_64").unwrap();
        let reply = |names: &[&str], guest_names: &[&str]| OsPackagesReply {
            names: names.iter().map(|n| n.to_string()).collect(),
            guest_names: guest_names.iter().map(|n| n.to_string()).collect(),
            guests: 3,
        };
        let mut got = Collected::default();
        got.add(&reply(
            &["openssl", "NAMES", "$(reboot)", "bash"],
            &["bash", "a b", "vim"],
        ));
        let s = script(&os, PackageManager::Dnf, &got);
        assert!(s.starts_with("#!/bin/sh\n"));
        assert!(
            s.contains("<<'NAMES'\n- NAMES\n- bash\n- openssl\n- vim\nNAMES\n}\n"),
            "{s}"
        );
        assert!(
            s.contains("SERVERS='1'\nGUESTS='3'\nSKIPPED='0'\nCUT='0'\n") && !s.contains("reboot)")
        );
        // 게스트가 쓰레기 이름을 아무리 보내도 노드의 패키지는 빠지지 않는다.
        let junk: Vec<String> = (0..MAX_GUEST_NAMES + 9).map(|i| format!("0{i}")).collect();
        got.guest_names.extend(junk);
        let cut = script(&os, PackageManager::Dnf, &got);
        assert!(cut.contains("CUT='1'") && cut.contains("\n- openssl\n"));
        let mut sh = std::process::Command::new("sh");
        assert!(sh.args(["-n", "-c", &s]).status().unwrap().success());
    }
}
