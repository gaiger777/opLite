//! 게스트 OS의 보안 패치(계획 199 4단계): VM이 도는 노드가 게스트 에이전트로 설치하지 않은 보안 공지를 하루 한 번과 요청 때 확인하고
//! (Task `vm-os-patch-check`), 패치를 설치한다(Task `vm-os-patch`). 게스트의 네트워크는 쓰지 않는다: 폐쇄망이면 패치 파일(ISO)을 읽기 전용
//! 디스크로 잠깐 붙인다.
//!
//! 붙이는 디스크는 VM 스펙에 적지 않는다. VM이 그사이 꺼지거나 다른 노드에서 다시 켜져도 ISO 때문에 켜지 못하는 일이 없게 하기 위해서다.
//! 그래서 확인·설치 Task가 도는 동안에는 VM의 디스크·전원·위치를 바꾸는 요청을 409 `vm_busy`로 막는다.
//!
//! 수(심각도마다)와 상태는 VM의 `status.os_patches`에, 공지의 목록과 패키지 이름은 노드의 `{dir}/{vm}.json`에 둔다(Raft에 큰 목록을 두지
//! 않는다). 게스트가 준 글은 믿지 않고 자른다.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::{DriverError, Hypervisor};
use orbivisor_peer::OsPackagesReply;
use orbivisor_types::file_restore::{GuestFileAnswer, GuestFileOp};
use orbivisor_types::guest_patch::{
    GuestPatchInstall, GuestPatchOp, GuestPatchStatus, MAX_KEEP_DAYS, MAX_PARALLEL, MAX_SECTION,
    refusal,
};
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::node::OS_PATCHING;
use orbivisor_types::os_patch::{OsPatchProblem, OsPatchReport, PackageManager, plain_names};
use orbivisor_types::os_patch_cmd::PATCH_DISK_SERIAL;
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{DiskKind, ImageFormat, NO_PORT, RuntimeDisk};
use orbivisor_types::storage::{VolumeContent, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{DiskBus, PowerState, Vm, VmPhase, VmSpec};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backups::now;
use crate::cluster::{missing_feature, require_feature};
use crate::error::{ApiError, Json};
use crate::os_patch_files::PatchFiles;
use crate::resources::lookup;
use crate::state::AppState;
use crate::tasks::create_task;

/// 잠깐 붙이는 디스크의 QEMU 번호. 스펙의 디스크는 이 번호에 닿지 않는다.
const DISK_SLOT: usize = 200;

#[derive(Debug, Clone)]
pub struct GuestPatchConfig {
    /// 상태를 묻는 간격
    pub poll: Duration,
    /// 에이전트가 답하지 않는 것을 참는 시간(설치하는 동안 다시 시작할 수 있다)
    pub silence: Duration,
    /// 확인 하나의 한도(결과를 받는 것까지). 답을 끄는 게스트가 노드의 다른 확인을 막지 못하게 짧다.
    pub check: Duration,
    /// 설치 하나의 한도
    pub limit: Duration,
    /// 재부팅한 뒤 에이전트의 답을 기다리는 시간
    pub boot: Duration,
    /// 게스트가 디스크를 내려놓기를 기다리는 시간
    pub unplug: Duration,
    /// 저절로 확인하는 반복의 간격, 켠 뒤 첫 확인까지, 확인 간격, 확인하지 못했을 때 다시 해 보는 간격
    pub tick: Duration,
    pub first_check: Duration,
    pub check_interval: Duration,
    pub retry: Duration,
}

impl Default for GuestPatchConfig {
    fn default() -> Self {
        Self {
            poll: Duration::from_secs(3),
            silence: Duration::from_secs(300),
            check: Duration::from_secs(1200),
            limit: Duration::from_secs(4 * 3600),
            boot: Duration::from_secs(900),
            unplug: Duration::from_secs(30),
            tick: Duration::from_secs(60),
            first_check: Duration::from_secs(600),
            check_interval: Duration::from_secs(24 * 3600),
            retry: Duration::from_secs(3600),
        }
    }
}

/// 하지 못한 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub problem: OsPatchProblem,
    pub message: String,
}

impl Failure {
    fn new(problem: OsPatchProblem, message: impl Into<String>) -> Self {
        Self {
            problem,
            message: message.into(),
        }
    }

    fn failed(message: impl Into<String>) -> Self {
        Self::new(OsPatchProblem::Failed, message)
    }
}

/// 끝난 설치
#[derive(Debug, Default)]
pub(crate) struct Installed {
    pub reboot_required: bool,
    /// 설치한 뒤에 할 말
    pub notes: Vec<String>,
}

/// 노드에 두는 확인 결과
#[derive(Debug, Default, Serialize, Deserialize)]
struct Detail {
    report: OsPatchReport,
    names: Vec<String>,
}

/// 이 노드에서 도는 VM들의 게스트 패치
pub struct GuestPatches {
    hv: Arc<dyn Hypervisor>,
    /// 게스트에 붙일 패치 파일의 사본과 확인 결과를 두는 폴더(`dir`)
    files: PatchFiles,
    config: GuestPatchConfig,
    /// VM마다 한 번에 하나(저절로 하는 확인과 Task)
    locks: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
    /// 패치 파일을 한 번에 하나씩 받는다.
    copying: tokio::sync::Mutex<()>,
    /// 남은 패치 디스크가 없다고 본 VM. 여기 없는 VM은 저절로 도는 반복이 본다.
    clean: Mutex<HashSet<Uuid>>,
}

/// 조각으로 받는 글 하나의 조각 수. 에이전트는 512 KiB씩 준다.
const MAX_PIECES: usize = 64;

impl GuestPatches {
    pub fn new(hv: Arc<dyn Hypervisor>, files: PatchFiles, config: GuestPatchConfig) -> Self {
        Self {
            hv,
            files,
            config,
            locks: Mutex::default(),
            copying: tokio::sync::Mutex::new(()),
            clean: Mutex::default(),
        }
    }

    fn cluster(&self) -> &Cluster {
        &self.files.cluster
    }

    fn lock(&self, vm: Uuid) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock().unwrap();
        locks.retain(|id, l| *id == vm || Arc::strong_count(l) > 1);
        locks.entry(vm).or_default().clone()
    }

    fn detail_path(&self, vm: Uuid) -> PathBuf {
        self.files.dir.join(format!("{vm}.json"))
    }

    fn detail(&self, vm: Uuid) -> Option<Detail> {
        let text = std::fs::read(self.detail_path(vm)).ok()?;
        serde_json::from_slice(&text).ok()
    }

    /// 지난 확인의 보고(공지 목록 포함). 이 노드에서 확인한 적이 없으면 None
    pub fn report(&self, vm: Uuid) -> Option<OsPatchReport> {
        Some(self.detail(vm)?.report)
    }

    /// 이 노드에서 도는 `os` 게스트들에 설치된 패키지의 이름과 그 게스트의 수
    pub fn names(&self, os: &str) -> (BTreeSet<String>, u32) {
        let mut names = BTreeSet::new();
        let mut guests = 0;
        for vm in self.running() {
            let same = |r: &OsPatchReport| r.os.as_deref() == Some(os);
            if let Some(d) = self.detail(vm.id).filter(|d| same(&d.report)) {
                names.extend(plain_names(d.names.iter().map(String::as_str)));
                guests += 1;
            }
        }
        (names, guests)
    }

    /// 이 노드에서 도는 VM(컨테이너는 이미지로 바꾸므로 뺀다)
    fn running(&self) -> Vec<Vm> {
        let vms = self.cluster().list::<VmSpec>().map(|l| l.1);
        let mut vms = vms.unwrap_or_default();
        vms.retain(|v| {
            v.status.node == Some(self.files.node)
                && v.status.phase == VmPhase::Running
                && v.spec.container.is_none()
        });
        vms
    }

    /// 에이전트에 하나 묻는다.
    async fn ask(&self, vm: Uuid, patch: GuestPatchOp) -> Result<GuestFileAnswer, Failure> {
        let op = GuestFileOp::Patch { patch };
        match self.hv.guest_file(vm, &op).await {
            Ok(GuestFileAnswer::Refused { message }) => Err(refused(message)),
            Ok(answer) => Ok(answer),
            Err(DriverError::NotRunning(_)) => Err(Failure::failed(
                "the VM was stopped while its guest OS was being patched",
            )),
            Err(e) => Err(Failure::new(OsPatchProblem::AgentMissing, e.to_string())),
        }
    }

    async fn status(&self, vm: Uuid) -> Result<GuestPatchStatus, Failure> {
        match self.ask(vm, GuestPatchOp::Status).await? {
            GuestFileAnswer::PatchStatus { status } => Ok(*status),
            other => Err(Failure::failed(format!("unexpected answer {other:?}"))),
        }
    }

    /// 시작한 일 `op`이 끝날 때까지 기다린다. 에이전트가 잠깐 답하지 않는 것은 참는다.
    async fn finish(
        &self,
        vm: Uuid,
        op: &str,
        deadline: Instant,
    ) -> Result<GuestPatchStatus, Failure> {
        let mut heard = Instant::now();
        loop {
            tokio::time::sleep(self.config.poll).await;
            match self.status(vm).await {
                Ok(s) if s.running => heard = Instant::now(),
                Ok(s) if s.op.as_deref() != Some(op) => {
                    return Err(Failure::failed(
                        "the guest agent restarted before it could tell the result; check the guest again",
                    ));
                }
                Ok(s) => {
                    return match &s.error {
                        Some(e) => Err(Failure::new(problem_in_guest(e), e.clone())),
                        None => Ok(s),
                    };
                }
                Err(e) if e.problem != OsPatchProblem::AgentMissing => return Err(e),
                Err(e) if heard.elapsed() > self.config.silence => return Err(e),
                Err(_) => {}
            }
            if Instant::now() > deadline {
                return Err(too_slow());
            }
        }
    }

    /// 확인한 글 하나를 조각마다 받는다.
    async fn text(&self, vm: Uuid, section: &str, deadline: Instant) -> Result<String, Failure> {
        let mut out = Vec::new();
        for _ in 0..MAX_PIECES {
            if Instant::now() > deadline {
                return Err(too_slow());
            }
            let read = GuestPatchOp::Read {
                section: section.into(),
                offset: out.len(),
            };
            let GuestFileAnswer::PatchText { data, size } = self.ask(vm, read).await? else {
                return Err(Failure::failed("unexpected answer from the guest agent"));
            };
            let piece = B64
                .decode(data)
                .map_err(|_| Failure::failed("the guest agent sent broken data"))?;
            out.extend_from_slice(&piece);
            if out.len() >= size.min(MAX_SECTION) || piece.is_empty() {
                return Ok(String::from_utf8_lossy(&out).into_owned());
            }
        }
        Err(Failure::failed(
            "the guest agent sent the result in too small pieces",
        ))
    }

    /// 확인하고 결과를 적는다. `disk`면 붙어 있는 패치 디스크로 한다. 실패도 VM의 상태에 까닭으로 적는다.
    async fn look(
        &self,
        vm: Uuid,
        source: Option<Uuid>,
        disk: bool,
    ) -> Result<OsPatchReport, Failure> {
        let deadline = Instant::now() + self.config.check;
        let found = async {
            self.ask(vm, GuestPatchOp::Check { disk }).await?;
            let status = self.finish(vm, "check", deadline).await?;
            let mut texts = BTreeMap::new();
            for name in status.sections() {
                texts.insert(*name, self.text(vm, name, deadline).await?);
            }
            (status.report(&texts, source, now())).map_err(Failure::failed)
        }
        .await;
        match found {
            Ok((report, names)) => {
                self.keep(
                    vm,
                    &Detail {
                        report: report.clone(),
                        names,
                    },
                )
                .await;
                self.record(vm, report.summary()).await;
                Ok(report)
            }
            Err(f) => {
                let known = self.keep_names(vm, deadline).await;
                self.record_failure(vm, source, &f, known).await;
                Err(f)
            }
        }
    }

    /// 확인하지 못한 게스트가 그래도 알리는 것(OS, 설치된 패키지)을 적는다. 폐쇄망의 첫 확인은 늘 실패하는데, 패치 파일을 만드는
    /// 스크립트에는 이 게스트의 패키지가 들어야 한다.
    async fn keep_names(&self, vm: Uuid, deadline: Instant) -> OsPatchReport {
        let known = async {
            let status = self.status(vm).await.ok()?;
            let os = status.os.filter(|_| status.error.is_some())?;
            let names = self.text(vm, "names", deadline).await.ok()?;
            let known = OsPatchReport {
                os: Some(os),
                manager: match status.manager.as_deref() {
                    Some("dnf") => Some(PackageManager::Dnf),
                    Some("apt") => Some(PackageManager::Apt),
                    _ => None,
                },
                ..OsPatchReport::default()
            };
            let detail = Detail {
                report: OsPatchReport {
                    os: known.os.clone(),
                    manager: known.manager,
                    ..self.detail(vm).unwrap_or_default().report
                },
                names: plain_names(names.lines()),
            };
            self.keep(vm, &detail).await;
            Some(known)
        };
        known.await.unwrap_or_default()
    }

    async fn keep(&self, vm: Uuid, detail: &Detail) {
        let write = async {
            crate::update_bundles::private_dir(&self.files.dir).await?;
            let text = serde_json::to_vec(detail).map_err(std::io::Error::other)?;
            let part = self.files.dir.join(format!("{vm}.json.part"));
            tokio::fs::write(&part, text).await?;
            tokio::fs::rename(&part, self.detail_path(vm)).await
        };
        if let Err(e) = write.await {
            tracing::warn!(%vm, error = %e, "cannot keep the list of security updates of a guest");
        }
    }

    /// `known`은 확인하지 못했어도 아는 것(OS)
    async fn record_failure(
        &self,
        vm: Uuid,
        source: Option<Uuid>,
        f: &Failure,
        known: OsPatchReport,
    ) {
        let report = OsPatchReport {
            checked_at: Some(now()),
            problem: Some(f.problem),
            error: Some(f.message.clone()),
            source,
            ..known
        };
        self.record(vm, report).await;
    }

    /// VM의 상태에 적는다. 확인하지 못했으면 지난 수를 남긴다. 같은 것은 다시 쓰지 않는다.
    async fn record(&self, vm: Uuid, report: OsPatchReport) {
        for _ in 0..10 {
            let Ok(Some(current)) = self.cluster().get::<VmSpec>(vm) else {
                return;
            };
            let mut status = current.status.clone();
            let old = status.os_patches.take().unwrap_or_default();
            let mut new = old.clone().followed_by(report.clone());
            if new.error.is_some() {
                // 재부팅이 필요한지는 물어보지 못했다.
                new.reboot_required = old.reboot_required;
            }
            status.os_patches = Some(new);
            if status == current.status {
                return;
            }
            let wrote = (self.cluster())
                .update_status_checked::<VmSpec>(vm, current.revision, &status)
                .await;
            match wrote {
                Ok(_) => return,
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
                Err(e) => {
                    tracing::warn!(%vm, error = %e, "cannot record the security updates of a guest");
                    return;
                }
            }
        }
    }

    /// 패치 파일 `id`를 VM에 읽기 전용 디스크로 붙인다.
    async fn attach(&self, vm: &Vm, id: Uuid) -> Result<(), Failure> {
        let cannot = |why: String| Failure::new(OsPatchProblem::Source, why);
        let layout = (vm.status.hardware.as_ref())
            .and_then(|h| h.layout.as_ref())
            .ok_or_else(|| {
                cannot(
                    "this VM was started without hot-plug slots; restart it once and try again"
                        .into(),
                )
            })?;
        let (bus, port) = if layout.scsi_controller {
            (DiskBus::Scsi, NO_PORT)
        } else {
            let port = layout.spare_port().ok_or_else(|| {
                cannot("the VM has no free slot for the patch disk; detach a disk or a NIC".into())
            })?;
            (DiskBus::VirtioBlk, port)
        };
        let path = {
            let _one = self.copying.lock().await;
            self.files.path(id).await.map_err(cannot)?
        };
        let disk = RuntimeDisk {
            path,
            kind: DiskKind::File,
            rbd: None,
            format: ImageFormat::Raw,
            bus,
            boot_order: None,
            serial: Some(PATCH_DISK_SERIAL.into()),
            wwn: None,
            read_only: true,
            shared: false,
            discard: false,
            secrets: Default::default(),
        };
        // 앞서 끊긴 일이 남긴 것은 다른 파일일 수 있다.
        self.release(vm.id).await.map_err(cannot)?;
        self.clean.lock().unwrap().remove(&vm.id);
        self.hv
            .add_disk(vm.id, DISK_SLOT, &disk, port)
            .await
            .map(drop)
            .map_err(|e| cannot(format!("cannot attach the patch disk: {e}")))
    }

    /// 패치 디스크를 뗀다. 붙어 있지 않으면 아무 일도 없다. 게스트가 아직 설치하는 중이면 떼지 않는다: 패키지를 읽던 디스크가 사라지면 반만
    /// 설치된 채로 남는다. 그것은 설치가 끝난 뒤 저절로 도는 반복이 뗀다.
    async fn release(&self, vm: Uuid) -> Result<(), String> {
        if self.status(vm).await.is_ok_and(|s| s.running) {
            return Err(
                "the guest is still working on its packages; the patch disk stays attached until that ends"
                    .into(),
            );
        }
        for _ in 0..3 {
            match self.hv.remove_disk(vm, DISK_SLOT, self.config.unplug).await {
                Ok(true) | Err(DriverError::NotRunning(_)) => {
                    self.clean.lock().unwrap().insert(vm);
                    return Ok(());
                }
                Ok(false) => {}
                Err(e) => return Err(format!("cannot detach the patch disk: {e}")),
            }
        }
        Err(
            "the guest did not release the patch disk; it stays attached until the VM restarts"
                .into(),
        )
    }

    /// 끊긴 Task의 뒤처리: 게스트가 하던 일이 끝나기를 기다린 뒤(그동안 Task가 끝나지 않아 VM을 끄거나 옮길 수 없다) 패치 디스크를 뗀다.
    pub(crate) async fn settle(&self, vm: Uuid) -> Result<(), String> {
        let lock = self.lock(vm);
        let _one = lock.lock().await;
        let deadline = Instant::now() + self.config.limit;
        let mut heard = Instant::now();
        while Instant::now() < deadline {
            match self.status(vm).await {
                Ok(s) if s.running => heard = Instant::now(),
                Err(e)
                    if e.problem == OsPatchProblem::AgentMissing
                        && heard.elapsed() < self.config.silence => {}
                _ => break,
            }
            tokio::time::sleep(self.config.poll).await;
        }
        self.release(vm).await
    }

    /// 확인 하나: 고른 패치 파일이 있으면 붙이고, 끝나면 뗀다.
    pub(crate) async fn check(
        &self,
        vm: &Vm,
        source: Option<Uuid>,
    ) -> Result<OsPatchReport, Failure> {
        let lock = self.lock(vm.id);
        let _one = lock.lock().await;
        if let Some(id) = source
            && let Err(f) = self.attach(vm, id).await
        {
            self.record_failure(vm.id, source, &f, OsPatchReport::default())
                .await;
            return Err(f);
        }
        let found = self.look(vm.id, source, source.is_some()).await;
        self.done_with_disk(vm.id, source).await;
        found
    }

    /// 떼지 못했으면 까닭을 돌려준다.
    async fn done_with_disk(&self, vm: Uuid, source: Option<Uuid>) -> Option<String> {
        source?;
        let e = self.release(vm).await.err()?;
        tracing::warn!(%vm, error = %e, "a patch disk stays attached");
        Some(e)
    }

    /// 에이전트가 패치 명령을 아는지. 스냅샷을 만들기 전에 본다.
    pub(crate) async fn ready(&self, vm: Uuid) -> Result<GuestPatchStatus, Failure> {
        self.status(vm).await
    }

    /// 패치를 설치하고 다시 확인한다.
    pub(crate) async fn install(
        &self,
        vm: &Vm,
        install: &GuestPatchInstall,
    ) -> Result<Installed, Failure> {
        let lock = self.lock(vm.id);
        let _one = lock.lock().await;
        if let Some(id) = install.source {
            self.attach(vm, id).await?;
        }
        let disk = install.source.is_some();
        let apply = GuestPatchOp::Apply {
            scope: install.scope,
            disk,
        };
        let mut done = async {
            self.ask(vm.id, apply).await?;
            let deadline = Instant::now() + self.config.limit;
            let ended = self.finish(vm.id, "apply", deadline).await?;
            let mut done = Installed {
                reboot_required: ended.reboot_required,
                notes: Vec::new(),
            };
            // 이미 설치했다: 다시 확인하지 못했다고 실패로 끝내지 않는다.
            match self.look(vm.id, install.source, disk).await {
                Ok(r) => {
                    done.reboot_required = r.reboot_required;
                    let left = r.counts.urgent();
                    if left > 0 {
                        done.notes.push(format!(
                            "{left} critical or important security advisories are still not installed"
                        ));
                    }
                }
                Err(f) => done.notes.push(format!(
                    "the patches were installed, but the guest could not be checked again: {}",
                    f.message
                )),
            }
            Ok(done)
        }
        .await;
        if let Some(e) = self.done_with_disk(vm.id, install.source).await
            && let Ok(done) = &mut done
        {
            done.notes.push(e);
        }
        done
    }

    /// 재부팅한 게스트의 에이전트가 답하기를 기다린다. `before`는 재부팅 전의 부팅 표시다. 새 커널로 켜졌는지 돌려준다.
    pub(crate) async fn booted(&self, vm: Uuid, before: &str) -> Result<bool, Failure> {
        let deadline = Instant::now() + self.config.boot;
        loop {
            tokio::time::sleep(self.config.poll).await;
            let last = match self.status(vm).await {
                Ok(s) if s.boot_id != before => {
                    let report = self.cluster().get::<VmSpec>(vm).ok().flatten();
                    if let Some(mut r) = report.and_then(|v| v.status.os_patches) {
                        r.reboot_required = s.kernel_waits;
                        self.record(vm, r).await;
                    }
                    return Ok(!s.kernel_waits);
                }
                Ok(_) => "the guest has not restarted yet".to_string(),
                Err(e) => e.message,
            };
            if Instant::now() > deadline {
                return Err(Failure::new(
                    OsPatchProblem::AgentMissing,
                    format!("the guest agent did not come back after the restart: {last}"),
                ));
            }
        }
    }
}

fn too_slow() -> Failure {
    Failure::failed("the guest did not finish in time")
}

/// 에이전트가 거절한 말. 까닭을 알면 할 일을 말한다.
fn refused(message: String) -> Failure {
    let problem = refusal(&message);
    let message = match problem {
        OsPatchProblem::AgentOld => {
            "the guest agent does not know the patch commands; update the guest agent of this VM".into()
        }
        OsPatchProblem::AgentDenied => {
            "the agent policy inside the guest denies the patch commands (/etc/orbivisor-agent/policy.toml)".into()
        }
        OsPatchProblem::Unsupported => {
            "this guest OS has neither dnf nor apt; patch it with its own tools".into()
        }
        _ => message,
    };
    Failure::new(problem, message)
}

/// 게스트 안의 패키지 관리자가 낸 오류의 까닭
fn problem_in_guest(error: &str) -> OsPatchProblem {
    match refusal(error) {
        OsPatchProblem::Failed if error.contains("this patch file is for") => {
            OsPatchProblem::Source
        }
        OsPatchProblem::Failed if error.contains("patch disk") => OsPatchProblem::Source,
        OsPatchProblem::Failed => OsPatchProblem::of(error),
        p => p,
    }
}

/// 끝나지 않은 게스트 패치 Task들이 쓰는 패치 파일
pub(crate) fn in_use(cluster: &Cluster) -> BTreeSet<Uuid> {
    let tasks = cluster.list::<TaskSpec>().map(|l| l.1).unwrap_or_default();
    let open = tasks.iter().filter(|t| !t.status.state.is_finished());
    open.filter_map(|t| source_of(&t.spec.op)).collect()
}

fn source_of(op: &TaskOp) -> Option<Uuid> {
    match op {
        TaskOp::VmOsPatchCheck { source } => *source,
        TaskOp::VmOsPatch { install } | TaskOp::VmOsPatchMany { install, .. } => install.source,
        _ => None,
    }
}

/// 노드의 게스트를 하루 한 번 저절로 확인하는 반복
pub struct GuestPatchAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl GuestPatchAgent {
    pub fn spawn(patches: Arc<GuestPatches>) -> Self {
        let (shutdown, mut rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut next = HashMap::new();
            loop {
                tokio::select! {
                    _ = &mut rx => return,
                    () = tokio::time::sleep(patches.config.tick) => {}
                }
                tokio::select! {
                    _ = &mut rx => return,
                    () = patches.tick(&mut next) => {}
                }
            }
        });
        Self { shutdown, task }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

impl GuestPatches {
    /// 확인할 때가 된 VM을 하나씩 본다. `next`는 VM마다 켠 시각과 다음에 볼 때다.
    async fn tick(&self, next: &mut HashMap<Uuid, (Option<u64>, Instant)>) {
        if !missing_feature(self.cluster(), OS_PATCHING).is_ok_and(|old| old.is_empty()) {
            return;
        }
        let vms = self.running();
        next.retain(|id, _| vms.iter().any(|v| v.id == *id));
        (self.clean.lock().unwrap()).retain(|id| vms.iter().any(|v| v.id == *id));
        self.forget_others(&vms).await;
        let busy = busy_vms(self.cluster());
        for vm in vms.iter().filter(|v| !busy.contains(&v.id)) {
            // orbivisord가 멈춘 사이 끊긴 Task나 제때 끝나지 않은 설치가 남긴 디스크
            if !self.clean.lock().unwrap().contains(&vm.id)
                && let Err(e) = self.release(vm.id).await
            {
                tracing::debug!(vm = %vm.id, error = %e, "cannot check for a patch disk left attached");
            }
            if !vm.spec.agent_channel() {
                continue;
            }
            // 처음 보았거나 다시 켠 VM은 켜지기를 잠깐 기다린다.
            let started = vm.status.started_at;
            let soon = (started, Instant::now() + self.config.first_check);
            let due = next.entry(vm.id).or_insert(soon);
            if due.0 != started {
                *due = soon;
            }
            if Instant::now() < due.1 {
                continue;
            }
            let wait = self.look_by_itself(vm).await;
            next.insert(vm.id, (started, Instant::now() + wait));
        }
    }

    /// 게스트의 저장소로 확인하고, 다음에 볼 때까지 기다릴 시간을 돌려준다.
    async fn look_by_itself(&self, vm: &Vm) -> Duration {
        let lock = self.lock(vm.id);
        let Ok(_one) = lock.try_lock() else {
            return self.config.tick;
        };
        let status = match self.status(vm.id).await {
            Ok(s) => s,
            // 명령을 모르는 에이전트에는 확인을 시작하지 않고 까닭만 적는다.
            // 고른 패치 파일은 남긴다: 지우면 다음 확인이 폐쇄망의 게스트에서 저장소를 찾는다.
            Err(f) => {
                let source = vm.status.os_patches.as_ref().and_then(|r| r.source);
                self.record_failure(vm.id, source, &f, OsPatchReport::default())
                    .await;
                return self.config.retry;
            }
        };
        let mut old = vm.status.os_patches.clone().unwrap_or_default();
        // 게스트를 다시 켜면 에이전트가 앞의 일을 잊는다: 새 커널로 켜졌으면 기다리는 재부팅이 없다.
        if old.reboot_required && status.op.is_none() && !status.kernel_waits {
            old.reboot_required = false;
            self.record(vm.id, old.clone()).await;
        }
        // 재부팅을 기다리는 게스트는 사용자가 다시 켰는지 자주 본다.
        let until = |reboot_required: bool| match reboot_required {
            true => self.config.retry,
            false => self.config.check_interval,
        };
        // 지난 확인이 패치 파일로 한 것이면 폐쇄망이다: 저장소에 닿지 못한다고 그 결과를 덮지 않는다.
        if old.source.is_some() {
            return until(old.reboot_required);
        }
        // 다시 켠 VM은 스냅샷으로 되돌린 것일 수 있으므로 새로 본다.
        let started = vm.status.started_at.unwrap_or_default() / 1000;
        let checked = self.report(vm.id).and_then(|r| r.checked_at);
        if let Some(at) = checked.filter(|at| *at > started) {
            let passed = Duration::from_secs(now().saturating_sub(at));
            let left = self.config.check_interval.saturating_sub(passed);
            if !left.is_zero() {
                return left.min(until(old.reboot_required));
            }
        }
        match self.look(vm.id, None, false).await {
            Ok(r) => until(r.reboot_required),
            Err(f) => {
                tracing::debug!(vm = %vm.id, error = %f.message, "cannot check a guest for security updates");
                match f.problem {
                    // 폐쇄망의 게스트가 밖으로 나가는 접속을 한 시간마다 시도하지 않게 한다.
                    OsPatchProblem::Unreachable => self.config.check_interval,
                    _ => self.config.retry,
                }
            }
        }
    }

    /// 이 노드에서 돌지 않는 VM의 결과와 쓰지 않는 사본을 지운다.
    async fn forget_others(&self, vms: &[Vm]) {
        let used = in_use(self.cluster());
        let Ok(mut entries) = tokio::fs::read_dir(&self.files.dir).await else {
            return;
        };
        while let Ok(Some(e)) = entries.next_entry().await {
            let name = e.file_name().to_string_lossy().into_owned();
            let keep = match name.split_once('.') {
                Some((id, "json")) => vms.iter().any(|v| v.id.to_string() == id),
                Some((id, "iso" | "part")) => used.iter().any(|u| u.to_string() == id),
                _ => true,
            };
            if !keep {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
}

/// 끝나지 않은 확인·설치 Task가 있는 VM
fn busy_vms(cluster: &Cluster) -> BTreeSet<Uuid> {
    let tasks = cluster.list::<TaskSpec>().map(|l| l.1).unwrap_or_default();
    let open = tasks.iter().filter(|t| !t.status.state.is_finished());
    open.filter(|t| t.spec.op.is_guest_patch())
        .map(|t| t.spec.target)
        .collect()
}

/// `POST /vms/{key}/os-patches/check` 본문
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GuestPatchCheckRequest {
    /// 패치 파일로 쓸 ISO 볼륨의 이름이나 id. 없으면 게스트의 저장소로 확인한다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub source: Option<String>,
}

/// `POST /os-patches/vms` 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GuestPatchRequest {
    /// VM의 이름이나 id. 적은 차례로 한다.
    #[schema(min_items = 1, max_items = 500)]
    pub vms: Vec<String>,
    #[serde(default)]
    #[schema(default)]
    pub scope: orbivisor_types::os_patch::OsPatchScope,
    /// 패치 파일로 쓸 ISO 볼륨의 이름이나 id. 없으면 게스트의 저장소를 쓴다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub source: Option<String>,
    /// 패치가 재부팅해야 적용되면 VM을 다시 시작한다.
    #[serde(default)]
    pub reboot: bool,
    /// 먼저 스냅샷을 만들고, 성공하면 이만큼의 날 뒤에 지운다. 0이면 만들지 않는다.
    #[serde(default = "keep_a_week")]
    #[schema(default = 7, maximum = 30)]
    pub snapshot_days: u8,
    /// 한 번에 패치하는 VM 수
    #[serde(default = "one")]
    #[schema(default = 1, minimum = 1, maximum = 10)]
    pub parallel: u8,
}

fn keep_a_week() -> u8 {
    7
}

fn one() -> u8 {
    1
}

const MAX_VMS: usize = 500;
/// 노드 하나의 게스트들에서 모으는 패키지 이름의 수
const MAX_NODE_NAMES: usize = 50_000;
/// 패치한 VM이 로드 밸런서의 건강 검사에 다시 붙기를 기다리는 한도
const HEALTH_WAIT: Duration = Duration::from_secs(600);
/// 여러 VM을 패치하다가 백업·이동 중인 VM을 기다리는 한도
const BUSY_WAIT: Duration = Duration::from_secs(3600);

/// 고른 패치 파일의 볼륨 id. 볼 수 있는 ISO여야 한다.
fn iso(
    state: &AppState,
    principal: &Principal,
    key: Option<&str>,
) -> Result<Option<Uuid>, ApiError> {
    let Some(key) = key else { return Ok(None) };
    let volume = lookup::<VolumeSpec>(&state.cluster, key)?;
    // id로 물은 사람에게 볼 수 없는 볼륨의 이름을 알려 주지 않는다.
    (state.authz)
        .require_isos(principal, [volume.name.as_str()])
        .map_err(|e| match e.status {
            StatusCode::NOT_FOUND => ApiError::not_found(format!("volume {key:?} not found")),
            _ => e,
        })?;
    if volume.spec.content != VolumeContent::Iso {
        return Err(ApiError::bad_request(format!(
            "volume {:?} is not an ISO image",
            volume.name
        )));
    }
    Ok(Some(volume.id))
}

/// 게스트를 패치할 수 있는 VM인지: 켜져 있고 다른 일이 없어야 한다.
fn check_vm(state: &AppState, vm: &Vm) -> Result<Uuid, ApiError> {
    if vm.spec.container.is_some() {
        return Err(ApiError::conflict(
            "container_vm",
            format!(
                "{:?} is a container; update it by replacing its image",
                vm.name
            ),
        ));
    }
    let running = vm.spec.power == PowerState::Running && vm.status.phase == VmPhase::Running;
    let node = vm.status.node.filter(|_| running);
    let node = node.ok_or_else(|| crate::guest::not_running(vm))?;
    if !vm.spec.agent_channel() {
        return Err(crate::guest::no_channel(vm));
    }
    crate::snapshots::check_not_busy(state, vm)?;
    crate::snapshots::check_no_snapshot_task(state, vm)?;
    crate::snapshots::check_no_hotplug_task(state, vm)?;
    // 에이전트를 바꾸는 동안에는 설치의 결과를 받을 수 없다.
    crate::snapshots::check_no_task(state, vm, "having its guest agent updated", |op| {
        *op == TaskOp::VmGuestAgentUpdate
    })?;
    Ok(node)
}

/// 설치를 시작할 수 있는지. 노드를 돌려준다.
fn check_install(state: &AppState, vm: &Vm, install: &GuestPatchInstall) -> Result<Uuid, ApiError> {
    let node = check_vm(state, vm)?;
    let op = TaskOp::VmOsPatch {
        install: install.clone(),
    };
    crate::ft_api::check_op(&state.cluster, &op, vm.id)?;
    if install.snapshot_days.is_some() {
        crate::shared_disks::refuse_shared(vm, "taking a snapshot before patching")?;
        crate::snapshots::check_can_snapshot(state, vm)?;
    }
    Ok(node)
}

/// 같은 로드 밸런서의 다른 VM을 패치하는 중이면 409 `vm_busy`: 둘이 함께 재부팅하면 서비스가 끊긴다.
fn check_balancer(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    let groups = balancers(&state.cluster);
    let Some(mine) = groups.get(&vm.id) else {
        return Ok(());
    };
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let other = tasks.iter().find(|t| {
        matches!(t.spec.op, TaskOp::VmOsPatch { .. })
            && !t.status.state.is_finished()
            && t.spec.target != vm.id
            && (groups.get(&t.spec.target)).is_some_and(|g| !g.is_disjoint(mine))
    });
    if other.is_some() {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "another VM behind the same load balancer as {:?} is being patched; try again when that finishes",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// 설치 Task를 만든다. 여러 VM의 Task도 VM마다 이것을 부른다.
pub(crate) async fn start_install(
    state: &AppState,
    vm: &Vm,
    install: GuestPatchInstall,
) -> Result<Task, ApiError> {
    let node = check_install(state, vm, &install)?;
    check_balancer(state, vm)?;
    create_task(&state.cluster, TaskOp::VmOsPatch { install }, vm.id, node).await
}

/// VM의 게스트 OS에 설치하지 않은 보안 공지의 목록(계획 199). VM이 도는 노드가 지난 확인에서 본 것이다. 수는 VM의 `status.os_patches`에도
/// 있다. 그 노드에 목록이 없으면(VM이 막 옮겨 왔음) 공지 없이 수만 주고 `truncated`가 true다. 확인한 적이 없으면 `checked_at`이 없다.
#[utoipa::path(get, path = "/vms/{key}/os-patches", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = OsPatchReport), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_vm_os_patches(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    UrlPath(key): UrlPath<String>,
) -> Result<Json<OsPatchReport>, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let Some(brief) = vm.status.os_patches.clone() else {
        return Ok(Json(OsPatchReport::default()));
    };
    let Some(node) = vm.status.node.filter(|_| brief.truncated) else {
        return Ok(Json(brief));
    };
    let full = match crate::guest::guest_patch_report(&state, vm.id, node).await {
        Ok(r) => r.filter(|r| r.checked_at == brief.checked_at),
        Err(e) => {
            tracing::debug!(vm = %vm.id, error = %e, "cannot read the list of security updates");
            None
        }
    };
    let (advisories, truncated) = full.map_or((Vec::new(), true), |r| (r.advisories, r.truncated));
    Ok(Json(OsPatchReport {
        advisories,
        truncated,
        ..brief
    }))
}

/// 켜진 VM의 게스트 OS에 설치하지 않은 보안 패치가 있는지 지금 확인한다(계획 199, Task `vm-os-patch-check`). `source`를 주면 그 패치 파일을
/// 읽기 전용 디스크로 잠깐 붙여 확인한다(네트워크가 없는 게스트). 확인하지 못하면 Task가 실패하고 까닭이 VM의 `status.os_patches`에도
/// 남는다. 관리자만(루트 `cluster.admin`) 한다. 꺼진 VM은 409 `vm_not_running`, 에이전트 채널이 없으면 409 `guest_agent_unavailable`, 다른 일이 도는 VM은 409 `vm_busy`.
#[utoipa::path(post, path = "/vms/{key}/os-patches/check", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = GuestPatchCheckRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn check_vm_os_patches(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    UrlPath(key): UrlPath<String>,
    Json(req): Json<GuestPatchCheckRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, OS_PATCHING)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let source = iso(&state, &principal, req.source.as_deref())?;
    let _lock = state.vm_lock.lock().await;
    let node = check_vm(&state, &vm)?;
    let op = TaskOp::VmOsPatchCheck { source };
    let task = create_task(&state.cluster, op, vm.id, node).await?;
    audit.detail(format!("vm os-patches check {}", vm.name));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 켜진 VM들의 게스트 OS에 패치를 설치한다(계획 199). 하나면 Task `vm-os-patch`, 여럿이면 차례로 하는 Task `vm-os-patch-many`다. VM마다
/// 스냅샷 → 패치 → 다시 확인 → 재부팅(고르고 필요할 때)을 한다. 하나가 실패하면 남은 VM은 시작하지 않고, 같은 로드 밸런서의 VM은 동시에
/// 하지 않는다. 실패한 VM의 스냅샷은 남긴다(되돌리기는 사람이 고른다). 패키지는 게스트에 이미 있는 배포판의 키로 확인한다. 관리자만
/// (루트 `cluster.admin`) 한다. VM 하나가 패치할 수 없는 상태면 아무것도 시작하지 않는다
/// (409 `vm_not_running`·`guest_agent_unavailable`·`vm_busy`·`snapshot_unsupported`).
#[utoipa::path(post, path = "/os-patches/vms", tag = "vms",
    request_body = GuestPatchRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_vms(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<GuestPatchRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, OS_PATCHING)?;
    if req.vms.is_empty() || req.vms.len() > MAX_VMS {
        return Err(ApiError::bad_request(format!(
            "choose between 1 and {MAX_VMS} VMs"
        )));
    }
    if !(1..=MAX_PARALLEL).contains(&req.parallel) || req.snapshot_days > MAX_KEEP_DAYS {
        return Err(ApiError::bad_request(format!(
            "parallel must be 1 to {MAX_PARALLEL} and snapshot_days at most {MAX_KEEP_DAYS}"
        )));
    }
    let mut vms: Vec<Vm> = Vec::new();
    for key in &req.vms {
        let vm = lookup::<VmSpec>(&state.cluster, key)?;
        if !vms.iter().any(|v| v.id == vm.id) {
            vms.push(vm);
        }
    }
    let install = GuestPatchInstall {
        scope: req.scope,
        source: iso(&state, &principal, req.source.as_deref())?,
        reboot: req.reboot,
        snapshot_days: (req.snapshot_days > 0).then_some(req.snapshot_days),
    };
    let names: Vec<&str> = vms.iter().map(|v| v.name.as_str()).collect();
    audit.detail(format!("vm os-patches install {}", names.join(", ")));
    let _lock = state.vm_lock.lock().await;
    let task = if let [vm] = &vms[..] {
        start_install(&state, vm, install).await?
    } else {
        for vm in &vms {
            check_install(&state, vm, &install)?;
        }
        let op = TaskOp::VmOsPatchMany {
            vms: vms.iter().map(|v| v.id).collect(),
            parallel: req.parallel,
            install,
        };
        create_task(&state.cluster, op, state.node, state.node).await?
    };
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 여러 VM의 차례: 다음에 시작할 VM. 도는 것과 로드 밸런서를 함께 쓰는 VM은 건너뛴다.
fn next_vm(
    waiting: &VecDeque<Uuid>,
    running: &[Uuid],
    groups: &HashMap<Uuid, BTreeSet<Uuid>>,
) -> Option<usize> {
    let none = BTreeSet::new();
    let of = |vm: &Uuid| groups.get(vm).unwrap_or(&none);
    let apart = |vm: &Uuid| running.iter().all(|r| of(r).is_disjoint(of(vm)));
    waiting.iter().position(apart)
}

/// VM마다 그것을 대상으로 둔 로드 밸런서
fn balancers(cluster: &Cluster) -> HashMap<Uuid, BTreeSet<Uuid>> {
    let mut out: HashMap<Uuid, BTreeSet<Uuid>> = HashMap::new();
    let lbs = cluster.list::<LoadBalancerSpec>().map(|l| l.1);
    for lb in lbs.unwrap_or_default() {
        for vm in lb.effective_spec().vms() {
            out.entry(vm).or_default().insert(lb.id);
        }
    }
    out
}

/// Task `vm-os-patch-many`
pub(crate) async fn run_many(
    state: &AppState,
    task: Uuid,
    vms: &[Uuid],
    parallel: u8,
    install: &GuestPatchInstall,
    poll: Duration,
) -> Result<Option<String>, String> {
    let cluster = &state.cluster;
    let total = vms.len();
    let groups = balancers(cluster);
    let name = |id: Uuid| {
        let vm = cluster.get::<VmSpec>(id).ok().flatten();
        vm.map_or_else(|| id.to_string(), |v| v.name)
    };
    let mut waiting: VecDeque<Uuid> = vms.iter().copied().collect();
    let mut busy: HashMap<Uuid, Instant> = HashMap::new();
    let mut running: Vec<(Uuid, Uuid)> = Vec::new();
    let (mut failed, mut notes) = (Vec::new(), Vec::new());
    let mut told = None;
    // 다시 켜져 로드 밸런서에 돌아오기를 기다리는 VM과 기다리기 시작한 때
    let mut returning: Vec<(Uuid, Instant)> = Vec::new();
    loop {
        let mut still = Vec::new();
        for (vm, id) in std::mem::take(&mut running) {
            let status = cluster.get::<TaskSpec>(id).map(|t| t.map(|t| t.status));
            match status {
                Ok(Some(s)) if s.state == TaskState::Succeeded => {
                    notes.extend(s.error.map(|w| format!("{}: {w}", name(vm))));
                    if groups.contains_key(&vm) {
                        returning.push((vm, Instant::now()));
                    }
                }
                Ok(Some(s)) if s.state.is_finished() => {
                    let why = s.error.unwrap_or_default();
                    failed.push(format!("{}: {why}", name(vm)));
                }
                Ok(None) => failed.push(format!("{}: the task was deleted", name(vm))),
                _ => still.push((vm, id)),
            }
        }
        running = still;
        // 남은 VM이 없으면 돌아오기를 기다릴 까닭이 없다.
        for (vm, since) in std::mem::take(&mut returning) {
            let shares = |w: &Uuid| groups.get(w).is_some_and(|g| !g.is_disjoint(&groups[&vm]));
            if !waiting.iter().any(shares) {
                continue;
            }
            let down = crate::load_balancers::down_in(state, vm).await;
            let down = down.unwrap_or_default().join(", ");
            if down.is_empty() {
                continue;
            }
            if since.elapsed() > HEALTH_WAIT {
                failed.push(format!(
                    "{}: patched, but the health check of load balancer {down} still fails",
                    name(vm)
                ));
            } else {
                returning.push((vm, since));
            }
        }
        while failed.is_empty() && running.len() < usize::from(parallel) {
            let now: Vec<Uuid> = (running.iter().map(|r| r.0))
                .chain(returning.iter().map(|r| r.0))
                .collect();
            let Some(vm) = next_vm(&waiting, &now, &groups).and_then(|i| waiting.remove(i)) else {
                break;
            };
            let started = async {
                let current = lookup::<VmSpec>(cluster, &vm.to_string())?;
                let _lock = state.vm_lock.lock().await;
                start_install(state, &current, install.clone()).await
            };
            match started.await {
                Ok(t) => running.push((vm, t.id)),
                // 백업이나 이동이 끝나기를 기다린다.
                Err(e)
                    if e.code == "vm_busy"
                        && busy.entry(vm).or_insert_with(Instant::now).elapsed() < BUSY_WAIT =>
                {
                    waiting.push_front(vm);
                    break;
                }
                Err(e) => failed.push(format!("{}: {}", name(vm), e.message)),
            }
        }
        let done = (total - waiting.len() - running.len()) as u64;
        if told.replace(done) != Some(done) {
            crate::declarative::task_progress(cluster, task, "patching VMs", done, total as u64)
                .await;
        }
        if running.is_empty() && (waiting.is_empty() || !failed.is_empty()) {
            break;
        }
        tokio::time::sleep(poll).await;
    }
    if failed.is_empty() {
        return Ok((!notes.is_empty()).then(|| notes.join("; ")));
    }
    let left: Vec<String> = waiting.iter().map(|vm| name(*vm)).collect();
    let mut message = failed.join("; ");
    if !left.is_empty() {
        message.push_str(&format!("; not started: {}", left.join(", ")));
    }
    Err(message)
}

/// 이 노드에 설치된 패키지 이름: 노드 자신(OS가 같을 때)과 그 OS의 게스트들
pub struct OsPackageNames {
    pub host: Option<crate::os_patches::OsPatchConfig>,
    pub guests: Option<Arc<GuestPatches>>,
    /// 노드 자신의 지난 확인
    pub last: crate::os_patches::LastOsPatches,
}

#[async_trait::async_trait]
impl orbivisor_peer::OsPackagesSource for OsPackageNames {
    async fn patches(&self) -> Option<OsPatchReport> {
        self.last.lock().unwrap().clone()
    }

    async fn names(&self, os: &str) -> Result<OsPackagesReply, String> {
        let names = match &self.host {
            Some(c) if c.os().is_some_and(|o| o.slug() == os) => c.package_names().await?,
            _ => Vec::new(),
        };
        let (more, guests) = (self.guests.as_ref()).map_or_else(Default::default, |g| g.names(os));
        Ok(OsPackagesReply {
            names,
            guest_names: more.into_iter().take(MAX_NODE_NAMES).collect(),
            guests,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vms_behind_the_same_balancer_are_not_patched_together() {
        let ids: Vec<Uuid> = (1..=4).map(Uuid::from_u128).collect();
        let lb = Uuid::from_u128(9);
        let groups = HashMap::from([
            (ids[0], BTreeSet::from([lb])),
            (ids[1], BTreeSet::from([lb])),
        ]);
        let waiting: VecDeque<Uuid> = ids[1..].iter().copied().collect();
        assert_eq!(next_vm(&waiting, &[ids[0]], &groups), Some(1));
        assert_eq!(next_vm(&waiting, &[], &groups), Some(0));
        assert_eq!(next_vm(&waiting, &[ids[2]], &groups), Some(0));
        let only = VecDeque::from([ids[1]]);
        assert_eq!(next_vm(&only, &[ids[0]], &groups), None);
    }

    #[test]
    fn errors_inside_the_guest_say_what_to_do() {
        for (e, p) in [
            (
                "dnf failed (exit status: 1): Error: Failed to download metadata for repo 'baseos'",
                OsPatchProblem::Unreachable,
            ),
            (
                "this patch file is for rocky 9 x86_64, not rocky 10 x86_64",
                OsPatchProblem::Source,
            ),
            (
                "the guest did not find the attached patch disk",
                OsPatchProblem::Source,
            ),
            ("Error: GPG check FAILED", OsPatchProblem::Failed),
        ] {
            assert_eq!(problem_in_guest(e), p, "{e}");
        }
    }
}
