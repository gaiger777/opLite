//! 노드 OS의 보안 패치(계획 199): 하루 한 번과 요청 때 배포판의 보안 공지를 확인해 노드 `status.os_patches`에 쓰고, 클러스터
//! 업그레이드(`packages: os`)의 Task `node-os-patch`가 패치를 설치한다.
//!
//! 믿는 것은 배포판의 패키지 서명뿐이다. dnf는 어느 저장소든 `gpgcheck=1`로 돌리고(저장소 설정이 꺼 두었어도), 키는 노드에 이미
//! 설치된 것만 쓴다. Orbivisor 자신의 패키지는 업데이트 파일의 몫이라 뺀다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use orbivisor_cluster::Cluster;
use orbivisor_types::node::{Node, NodeSpec, OS_PATCHING};
use orbivisor_types::os_patch::{
    OsAdvisory, OsPatchProblem, OsPatchReport, OsPatchScope, PackageManager, needs_reboot,
    parse_apt, parse_dnf,
};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::auth::{Action, Principal};
use crate::backups::{check_online, now};
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;
use crate::tasks::create_task;
use crate::updates::{LOCK_TIMEOUT, Updates, change_status, other_upgrade, sh_quote, tail};

/// 확인 명령 하나의 한도. 저장소 목록을 새로 받을 때 가장 오래 걸린다.
const CHECK_TIMEOUT: Duration = Duration::from_secs(600);
const ERROR_LINES: usize = 5;

/// 이 노드의 패키지 도구
#[derive(Debug, Clone)]
pub struct OsPatchConfig {
    pub dnf: PathBuf,
    pub apt_get: PathBuf,
    pub rpm: PathBuf,
    /// 지금 도는 커널(`/proc/sys/kernel/osrelease`)
    pub running_kernel: PathBuf,
    /// 재부팅이 필요하다는 표시(Debian·Ubuntu)
    pub reboot_flag: PathBuf,
    /// 다음에 켤 커널을 가리키는 링크(Debian·Ubuntu). 있는 첫 번째를 본다.
    pub kernel_links: Vec<PathBuf>,
    pub first_check: Duration,
    pub check_interval: Duration,
}

/// 이 노드의 OS 패치. 확인은 한 번에 하나만 돈다.
pub struct OsPatches {
    pub config: OsPatchConfig,
    /// 설치를 orbivisord 밖의 일시 유닛에서 돌리고 이어 보는 것
    units: Arc<Updates>,
    lock: tokio::sync::Mutex<()>,
}

impl OsPatches {
    pub fn new(config: OsPatchConfig, units: Arc<Updates>) -> Self {
        Self {
            config,
            units,
            lock: tokio::sync::Mutex::new(()),
        }
    }

    /// 이 노드의 패키지 관리자. 둘 다 없으면 None(macOS 등)
    pub fn manager(&self) -> Option<PackageManager> {
        if self.config.dnf.exists() {
            Some(PackageManager::Dnf)
        } else if self.config.apt_get.exists() {
            Some(PackageManager::Apt)
        } else {
            None
        }
    }

    async fn run(&self, program: &Path, args: &[&str]) -> Result<std::process::Output, String> {
        let run = tokio::process::Command::new(program)
            .args(args)
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        tokio::time::timeout(CHECK_TIMEOUT, run)
            .await
            .map_err(|_| format!("{} did not finish in time", program.display()))?
            .map_err(|e| format!("cannot run {}: {e}", program.display()))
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

    /// 보안 공지를 새로 확인한다. 실패하면 `error`와 `problem`만 있다.
    pub async fn check(&self) -> OsPatchReport {
        let _guard = self.lock.lock().await;
        let Some(manager) = self.manager() else {
            return OsPatchReport::default();
        };
        let found = match manager {
            PackageManager::Dnf => self.check_dnf().await,
            PackageManager::Apt => self.check_apt().await,
        };
        let mut report = found.unwrap_or_else(|e| OsPatchReport {
            checked_at: Some(now()),
            manager: Some(manager),
            problem: Some(problem_of(&e)),
            error: Some(e),
            ..OsPatchReport::default()
        });
        report.reboot_required = self.reboot_required().await;
        report
    }

    async fn check_dnf(&self) -> Result<OsPatchReport, String> {
        let dnf = &self.config.dnf;
        let list = self
            .text(
                dnf,
                &["-q", "--refresh", "updateinfo", "list", "--security"],
            )
            .await?;
        // 방금 받은 목록을 다시 쓴다.
        let info = self
            .text(dnf, &["-q", "-C", "updateinfo", "info", "--security"])
            .await?;
        let all = self
            .text(
                dnf,
                &[
                    "-q",
                    "-C",
                    "repoquery",
                    "--upgrades",
                    "--latest-limit=1",
                    "--qf",
                    "%{name}\n",
                ],
            )
            .await?;
        let (list, packages) = parse_dnf(&info, &list);
        let all = all.lines().map(str::trim).filter(|l| !l.is_empty());
        Ok(self.report(PackageManager::Dnf, list, packages, all))
    }

    async fn check_apt(&self) -> Result<OsPatchReport, String> {
        let simulated = self.apt_simulate(true).await?;
        let list = parse_apt(&simulated).0;
        let packages = list.len() as u32;
        let all = crate::updates::parse_simulate(&simulated);
        let all = all.iter().map(|p| p.name.as_str());
        Ok(self.report(PackageManager::Apt, list, packages, all))
    }

    /// 찾은 공지와 올릴 수 있는 모든 패키지의 이름으로 만든 보고
    fn report<'a>(
        &self,
        manager: PackageManager,
        list: Vec<OsAdvisory>,
        security_packages: u32,
        all: impl Iterator<Item = &'a str>,
    ) -> OsPatchReport {
        let mut report = OsPatchReport::found(manager, list, now());
        report.security_packages = security_packages;
        // Orbivisor 자신은 업데이트 파일의 몫이다.
        for name in all.filter(|n| !n.starts_with("orbivisor")) {
            report.updates += 1;
            if needs_reboot(name) && report.expect_reboot.is_none() {
                report.expect_reboot = Some(OsPatchScope::All);
            }
        }
        report
    }

    async fn apt_simulate(&self, refresh: bool) -> Result<String, String> {
        let apt = &self.config.apt_get;
        let lock = format!("DPkg::Lock::Timeout={LOCK_TIMEOUT}");
        if refresh {
            self.text(apt, &["update", "-q", "-o", &lock]).await?;
        }
        self.text(apt, &["-s", "-q", "-o", &lock, "dist-upgrade"])
            .await
    }

    /// 설치한 패치가 재부팅해야 적용되는지. 저장소에 닿지 않고 노드 안에서만 본다.
    pub async fn reboot_required(&self) -> bool {
        let c = &self.config;
        let running = std::fs::read_to_string(&c.running_kernel).unwrap_or_default();
        let running = running.trim();
        let other_kernel = |next: &str| !next.is_empty() && !running.is_empty() && next != running;
        match self.manager() {
            Some(PackageManager::Dnf) => {
                // 종료 코드 1은 "필요함"과 "명령이 없음"이 같다: 글로 본다.
                let says = self
                    .run(&c.dnf, &["-q", "-C", "needs-restarting", "-r"])
                    .await
                    .is_ok_and(|o| {
                        String::from_utf8_lossy(&o.stdout).contains("Reboot is required")
                    });
                // 새 커널로 켜지 못하고 옛 커널로 돌아온 것도 안다: 가장 나중에 설치한 커널과 견준다.
                let newest = self
                    .text(&c.rpm, &["-q", "--last", "kernel-core"])
                    .await
                    .ok()
                    .and_then(|t| {
                        let first = t.split_whitespace().next()?;
                        first.strip_prefix("kernel-core-").map(str::to_string)
                    })
                    .unwrap_or_default();
                says || other_kernel(&newest)
            }
            Some(PackageManager::Apt) => {
                let next = c.kernel_links.iter().find_map(|l| {
                    let to = std::fs::read_link(l).ok()?;
                    let name = to.file_name()?.to_str()?;
                    name.strip_prefix("vmlinuz-").map(str::to_string)
                });
                c.reboot_flag.exists() || next.is_some_and(|n| other_kernel(&n))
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
        let report = self.check().await;
        let error = report.error.clone();
        change_status(cluster, node, |status| {
            status.os_patches = Some(match (&report.error, status.os_patches.take()) {
                (Some(_), Some(old)) => OsPatchReport {
                    problem: report.problem,
                    error: report.error.clone(),
                    reboot_required: report.reboot_required,
                    manager: report.manager,
                    ..old
                },
                _ => report.clone(),
            });
            true
        })
        .await
        .map_err(|e| format!("cannot record the security update check: {e}"))?;
        Ok(error)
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
            self.units
                .run_bundle(task, resume, self.install_script(scope))
                .await?;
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
    async fn install_script(&self, scope: OsPatchScope) -> Result<String, String> {
        match self.manager() {
            Some(PackageManager::Dnf) => Ok(dnf_script(&self.config.dnf, scope)),
            Some(PackageManager::Apt) => {
                let simulated = self.apt_simulate(true).await?;
                let names: Vec<String> = match scope {
                    OsPatchScope::Security => {
                        parse_apt(&simulated).0.into_iter().map(|a| a.id).collect()
                    }
                    OsPatchScope::All => crate::updates::parse_simulate(&simulated)
                        .into_iter()
                        .map(|p| p.name)
                        .collect(),
                };
                Ok(apt_script(&self.config.apt_get, &names))
            }
            None => Err("this node has neither dnf nor apt".into()),
        }
    }
}

/// 어느 저장소든 서명을 확인하고(`*.gpgcheck=1`), Orbivisor 패키지는 뺀다.
fn dnf_script(dnf: &Path, scope: OsPatchScope) -> String {
    let security = match scope {
        OsPatchScope::Security => " --security",
        OsPatchScope::All => "",
    };
    format!(
        "{} -y --setopt=gpgcheck=1 --setopt='*.gpgcheck=1' --setopt=localpkg_gpgcheck=1 \
         --exclude='orbivisor*' upgrade{security}",
        sh_quote(&dnf.display().to_string())
    )
}

/// 이름 난 패키지만 올린다(새 패키지는 의존성으로만 들어온다). 올릴 것이 없으면 아무것도 하지 않는다.
fn apt_script(apt_get: &Path, names: &[String]) -> String {
    let ok = |n: &&String| {
        n.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && n.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+-.:".contains(c))
            && !n.starts_with("orbivisor")
    };
    let names: Vec<&str> = names.iter().filter(ok).map(String::as_str).collect();
    if names.is_empty() {
        return "true".into();
    }
    format!(
        "{} -y -q -o DPkg::Lock::Timeout={LOCK_TIMEOUT} -o Dpkg::Options::=--force-confdef \
         -o Dpkg::Options::=--force-confold install --only-upgrade {}",
        sh_quote(&apt_get.display().to_string()),
        names.join(" ")
    )
}

/// 저장소에 닿지 못한 것인지(폐쇄망 안내를 보인다)
fn problem_of(error: &str) -> OsPatchProblem {
    const UNREACHABLE: &[&str] = &[
        "Failed to download metadata",
        "Cannot download",
        "Curl error",
        "Could not resolve",
        "Could not connect",
        "Failed to fetch",
        "no enabled repositories",
        "Cannot prepare internal mirrorlist",
    ];
    if UNREACHABLE.iter().any(|m| error.contains(m)) {
        OsPatchProblem::Unreachable
    } else {
        OsPatchProblem::Failed
    }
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
                tokio::time::sleep_until(next).await;
                if let Ok(Some(e)) | Err(e) = patches.refresh(&cluster, node).await {
                    tracing::warn!(error = %e, "security update check failed");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dnf_command_always_checks_signatures_and_leaves_orbivisor_alone() {
        let s = dnf_script(Path::new("/usr/bin/dnf"), OsPatchScope::Security);
        assert!(s.starts_with("'/usr/bin/dnf' -y "), "{s}");
        assert!(s.contains("--setopt='*.gpgcheck=1'") && s.contains("--exclude='orbivisor*'"));
        assert!(s.ends_with("upgrade --security"), "{s}");
        assert!(dnf_script(Path::new("dnf"), OsPatchScope::All).ends_with("upgrade"));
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
        let s = apt_script(Path::new("/usr/bin/apt-get"), &names.map(String::from));
        assert!(
            s.ends_with("install --only-upgrade openssl libssl3t64:amd64 g++"),
            "{s}"
        );
        assert_eq!(apt_script(Path::new("apt-get"), &[]), "true");
    }

    #[test]
    fn a_closed_network_is_told_apart_from_other_failures() {
        let e = "dnf … failed: Error: Failed to download metadata for repo 'baseos'";
        assert_eq!(problem_of(e), OsPatchProblem::Unreachable);
        assert_eq!(problem_of("rpmdb open failed"), OsPatchProblem::Failed);
    }
}
