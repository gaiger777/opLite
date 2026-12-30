//! 게스트 정보 캐시(계획 59 §8). 이 노드에서 도는 VM의 게스트 에이전트가 답한 정보를 노드 메모리에 둔다(Raft에 쓰지
//! 않는다, 계획 44 지표와 같다). reconciler 작업자가 60초마다 모아 넣고([`GuestInfoSink`]), API와 다른 노드(노드 간 RPC
//! `GuestAgent`)가 읽는다([`GuestAgentSource`]). VM이 꺼지거나 노드를 떠나면 작업자가 지운다.
//!
//! 에이전트 업데이트(계획 140)도 여기서 한다: 이 노드의 도구 ISO에서 서명·체크섬·바이너리를 읽어 게스트의 고정 디렉터리에 쓰고
//! `orbivisor-update`를 부른다. 진위는 게스트 안 에이전트가 박힌 릴리스 키로 확인한다.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use orbivisor_cluster::Cluster;
use orbivisor_driver::{DriverError, Hypervisor};
use orbivisor_peer::{GuestAgentError, GuestAgentSource};
use orbivisor_reconciler::GuestInfoSink;
use orbivisor_types::file_restore::{
    GUEST_WRITE_CHUNK, GuestFileAnswer, GuestFileOp, GuestOsKind, guest_mkdir_command,
    guest_remove_command,
};
use orbivisor_types::guest::{GuestInfo, GuestInfoResponse, GuestInfoState};
use orbivisor_types::guest_tools::{
    AGENT_UPDATE_DIR, AgentUpdate, AgentUpdateRefusal, InstalledAgent, MAX_AGENT_BINARY_BYTES,
    MAX_VERSION_BYTES, clip,
};
use orbivisor_types::metrics::VmGpuSample;
use orbivisor_types::vm::{Arch, VmSpec};
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use uuid::Uuid;

/// `refresh`로 지금 묻는 것은 VM마다 이만큼에 한 번이다. 그 사이에는 캐시를 돌려준다.
pub const REFRESH_EVERY: Duration = Duration::from_secs(5);

/// 이 노드에서 도는 VM의 게스트 정보
pub struct GuestInfoStore {
    cluster: Arc<Cluster>,
    hv: Arc<dyn Hypervisor>,
    infos: Mutex<HashMap<Uuid, GuestInfo>>,
    /// VM마다 마지막으로 `refresh`로 물은 때
    refreshed: Mutex<HashMap<Uuid, Instant>>,
    /// 게스트 GPU 지표(계획 94-6)와 받은 때
    gpus: Mutex<HashMap<Uuid, (Instant, Vec<VmGpuSample>)>>,
    /// 이 노드의 도구 ISO(계획 140 — 에이전트 업데이트가 읽음). 없으면 업데이트는 `NoTools`다.
    tools: Option<PathBuf>,
    /// 게스트 OS의 보안 패치(계획 199 — 다른 노드가 공지의 목록을 묻는다)
    patches: Option<Arc<orbivisor_api::GuestPatches>>,
    /// 바꾼 에이전트가 다시 답하기를 기다리는 시간과 묻는 간격(시험은 짧게)
    agent_back: (Duration, Duration),
}

/// 도구 ISO에서 읽는 `SHA256SUMS`·`SHA256SUMS.sig`·`VERSION`의 크기 상한(에이전트의 `MAX_SUMS_BYTES`와 같다)
const MAX_SUMS_BYTES: u64 = 1 << 20;
/// 에이전트가 스스로 바꿀 수 있는지 물을 때 주는 없는 경로: 키·정책·OS를 통과한 에이전트는 이 경로의 `SHA256SUMS`를 읽다가
/// "cannot read …"로 거절한다(바꾸지 않음). 다른 거절은 그 까닭이다.
const PROBE_PATH: &str = "/nonexistent/orbivisor-update-probe";
/// 바꾼 에이전트가 다시 답하기를 기다리는 기본 시간·간격
const AGENT_BACK_TIMEOUT: Duration = Duration::from_secs(120);
const AGENT_BACK_POLL: Duration = Duration::from_secs(2);

/// 도구 ISO에서 읽은 업데이트 배치(게스트 `AGENT_UPDATE_DIR` 아래 같은 이름으로 쓴다)
struct ToolsUpdate {
    /// `VERSION` 첫 줄
    version: Option<String>,
    /// (ISO 안 경로, 내용): `VERSION`·`SHA256SUMS`·`SHA256SUMS.sig`·`linux/orbivisor-agent.<arch>`(미리 보기면 바이너리 없음)
    files: Vec<(String, Vec<u8>)>,
}

/// 도구 ISO `iso`에서 `arch` 에이전트의 업데이트 배치를 읽는다. 서명이 없으면 `Unsigned`, 바이너리 체크섬이 `SHA256SUMS`와
/// 다르면 오류다(진위는 게스트의 에이전트가 서명으로 다시 확인한다).
fn read_tools_update(iso: &Path, arch: Arch, binary: bool) -> Result<ToolsUpdate, GuestAgentError> {
    use orbivisor_qemu::iso9660::{IsoReadError, read_file};
    let name = iso
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let bad = |e: IsoReadError| GuestAgentError::Unavailable(format!("cannot read {name}: {e}"));
    let mut f = std::fs::File::open(iso).map_err(|e| bad(e.into()))?;
    let sums = read_file(&mut f, "SHA256SUMS", MAX_SUMS_BYTES).map_err(bad)?;
    let sig = match read_file(&mut f, "SHA256SUMS.sig", MAX_SUMS_BYTES) {
        Ok(sig) => sig,
        Err(IsoReadError::NotFound(_)) => {
            return Err(GuestAgentError::UpdateRefused(
                AgentUpdateRefusal::Unsigned(name),
            ));
        }
        Err(e) => return Err(bad(e)),
    };
    let version_file = read_file(&mut f, "VERSION", MAX_SUMS_BYTES).map_err(bad)?;
    let version = String::from_utf8_lossy(&version_file)
        .lines()
        .next()
        .map(|l| clip(l.trim(), MAX_VERSION_BYTES))
        .filter(|v| !v.is_empty());
    let mut files = vec![
        ("VERSION".to_string(), version_file),
        ("SHA256SUMS".to_string(), sums.clone()),
        ("SHA256SUMS.sig".to_string(), sig),
    ];
    let agent = format!(
        "linux/orbivisor-agent.{}",
        match arch {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
        }
    );
    let want = orbivisor_driver::guest_tools::sum_of(&String::from_utf8_lossy(&sums), &agent)
        .ok_or_else(|| GuestAgentError::Unavailable(format!("{name} has no {agent}")))?;
    if binary {
        let data = read_file(&mut f, &agent, MAX_AGENT_BINARY_BYTES).map_err(bad)?;
        let got: String = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if got != want {
            return Err(GuestAgentError::Unavailable(format!(
                "checksum mismatch for {agent} in {name}"
            )));
        }
        files.push((agent, data));
    }
    Ok(ToolsUpdate { version, files })
}

/// 게스트 GPU 지표를 VM 표본에 싣는 나이 한도(30초 주기를 두 번 놓쳐도 싣고, 그보다 오래되면 버린다)
pub const GUEST_GPU_MAX_AGE: Duration = Duration::from_secs(90);

impl GuestInfoStore {
    pub fn new(cluster: Arc<Cluster>, hv: Arc<dyn Hypervisor>) -> Self {
        Self {
            cluster,
            hv,
            infos: Mutex::default(),
            refreshed: Mutex::default(),
            gpus: Mutex::default(),
            tools: None,
            patches: None,
            agent_back: (AGENT_BACK_TIMEOUT, AGENT_BACK_POLL),
        }
    }

    /// 에이전트 업데이트가 읽는 이 노드의 도구 ISO(계획 140)
    pub fn with_tools(mut self, iso: Option<PathBuf>) -> Self {
        self.tools = iso;
        self
    }

    pub fn with_patches(mut self, patches: Arc<orbivisor_api::GuestPatches>) -> Self {
        self.patches = Some(patches);
        self
    }

    /// VM의 게스트 GPU 지표([`GUEST_GPU_MAX_AGE`] 안에 받은 것만)
    pub fn guest_gpus(&self, vm: Uuid) -> Option<Vec<VmGpuSample>> {
        let gpus = self.gpus.lock().unwrap();
        let (at, list) = gpus.get(&vm)?;
        (at.elapsed() < GUEST_GPU_MAX_AGE).then(|| list.clone())
    }

    pub fn cached(&self, vm: Uuid) -> Option<GuestInfo> {
        self.infos.lock().unwrap().get(&vm).cloned()
    }

    /// 지금 물어도 되면(마지막으로 물은 지 [`REFRESH_EVERY`]가 지났으면) 그 시각을 적고 true다.
    fn may_refresh(&self, vm: Uuid) -> bool {
        let now = Instant::now();
        let mut refreshed = self.refreshed.lock().unwrap();
        if refreshed
            .get(&vm)
            .is_some_and(|at| now.duration_since(*at) < REFRESH_EVERY)
        {
            return false;
        }
        refreshed.insert(vm, now);
        true
    }

    /// VM이 이 노드에서 도는지
    async fn running(&self, vm: Uuid) -> bool {
        matches!(self.hv.inspect(vm).await, Ok(Some(_)))
    }

    /// 게스트 파일 일 하나. 에이전트가 거절하면 `what`과 그 까닭의 `Unavailable`이다.
    async fn guest_op(
        &self,
        vm: Uuid,
        op: GuestFileOp,
        what: &str,
    ) -> Result<GuestFileAnswer, GuestAgentError> {
        match self.hv.guest_file(vm, &op).await.map_err(agent_error)? {
            GuestFileAnswer::Refused { message } => Err(GuestAgentError::Unavailable(format!(
                "the guest refused to {what}: {message}"
            ))),
            answer => Ok(answer),
        }
    }

    /// 게스트 파일 `path`를 `data`로 쓴다(열기 → 1 MiB씩 쓰기 → 닫기, 실패해도 닫는다).
    async fn put_file(&self, vm: Uuid, path: &str, data: &[u8]) -> Result<(), GuestAgentError> {
        let what = format!("write {path}");
        let handle = match self
            .guest_op(vm, GuestFileOp::Open { path: path.into() }, &what)
            .await?
        {
            GuestFileAnswer::Opened { handle } => handle,
            other => return Err(unexpected(&other)),
        };
        let mut written = Ok(());
        for chunk in data.chunks(GUEST_WRITE_CHUNK) {
            let op = GuestFileOp::Write {
                handle,
                data: base64::engine::general_purpose::STANDARD.encode(chunk),
            };
            match self.guest_op(vm, op, &what).await {
                Ok(GuestFileAnswer::Written { count }) if count == chunk.len() as u64 => {}
                Ok(other) => written = Err(unexpected(&other)),
                Err(e) => written = Err(e),
            }
            if written.is_err() {
                break;
            }
        }
        let closed = self
            .guest_op(vm, GuestFileOp::Close { handle }, &what)
            .await;
        written?;
        closed.map(|_| ())
    }

    /// 쓴 업데이트 배치를 지운다(실패는 기록만 — 디렉터리는 남는다).
    async fn remove_files(&self, vm: Uuid, files: &[(String, Vec<u8>)]) {
        for (name, _) in files {
            let (path, args) =
                guest_remove_command(GuestOsKind::Linux, &format!("{AGENT_UPDATE_DIR}/{name}"));
            if let Err(e) = self
                .hv
                .guest_file(vm, &GuestFileOp::Exec { path, args })
                .await
            {
                tracing::debug!(%vm, error = %e, "cannot remove the agent update files");
            }
        }
    }

    /// 에이전트가 스스로 바꿀 수 있는지 없는 경로로 물어 본다([`PROBE_PATH`]).
    async fn probe_update(&self, vm: Uuid) -> Result<(), GuestAgentError> {
        let op = GuestFileOp::AgentUpdate {
            path: PROBE_PATH.into(),
        };
        match self.hv.guest_file(vm, &op).await.map_err(agent_error)? {
            GuestFileAnswer::Refused { message } if message.contains("cannot read ") => Ok(()),
            // qemu-ga 등은 명령을 모른다.
            GuestFileAnswer::Refused { message } if message.contains("(CommandNotFound)") => Err(
                GuestAgentError::UpdateRefused(AgentUpdateRefusal::NotOrbivisor),
            ),
            GuestFileAnswer::Refused { message } => Err(GuestAgentError::UpdateRefused(
                AgentUpdateRefusal::Unsupported(clip(&message, 256)),
            )),
            other => Err(unexpected(&other)),
        }
    }

    /// 바꾼 에이전트가 다시 Orbivisor 에이전트로 답하기를 기다린다(첫 답의 정보를 캐시에 넣음).
    async fn wait_agent_back(&self, vm: Uuid) -> Result<GuestInfo, GuestAgentError> {
        let (limit, poll) = self.agent_back;
        let deadline = Instant::now() + limit;
        loop {
            tokio::time::sleep(poll).await;
            match self.hv.guest_info(vm).await {
                Ok(info) if info.agent_kind == Some(InstalledAgent::Orbivisor) => {
                    self.put(vm, info.clone());
                    return Ok(info);
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::debug!(%vm, error = %e, "the updated agent has not answered yet")
                }
            }
            if Instant::now() >= deadline {
                return Err(GuestAgentError::Unavailable(format!(
                    "the updated agent did not answer within {} s",
                    limit.as_secs()
                )));
            }
        }
    }
}

fn unexpected(a: &GuestFileAnswer) -> GuestAgentError {
    GuestAgentError::Unavailable(format!("unexpected guest agent answer {a:?}"))
}

/// 드라이버 오류를 게스트 에이전트 오류로 바꾼다. 채널이 없으면 `NoAgent`, 에이전트가 답하지 않으면 `Unavailable`
/// (API는 409 `guest_agent_unavailable`)이다.
pub fn agent_error(e: DriverError) -> GuestAgentError {
    match e {
        DriverError::NotRunning(_) => GuestAgentError::NotRunning,
        DriverError::InvalidSpec(_) => GuestAgentError::NoAgent,
        DriverError::GuestAgent(m) => GuestAgentError::Unavailable(m),
        e => GuestAgentError::Unavailable(e.to_string()),
    }
}

impl GuestInfoSink for GuestInfoStore {
    fn put(&self, vm: Uuid, info: GuestInfo) {
        self.infos.lock().unwrap().insert(vm, info);
    }

    fn remove(&self, vm: Uuid) {
        self.infos.lock().unwrap().remove(&vm);
        self.refreshed.lock().unwrap().remove(&vm);
        self.gpus.lock().unwrap().remove(&vm);
    }

    fn put_gpus(&self, vm: Uuid, gpus: Vec<VmGpuSample>) {
        self.gpus.lock().unwrap().insert(vm, (Instant::now(), gpus));
    }
}

#[async_trait]
impl GuestAgentSource for GuestInfoStore {
    /// 이 노드에서 돌지 않으면 `not_running`, 에이전트 채널이 없으면 `no_agent`다. `refresh`면(VM마다 5초에 한 번) 지금
    /// 묻고, 답하지 않으면 앞 정보를 돌려준다. 정보가 한 번도 없으면 `no_agent`다(에이전트가 아직 답한 적이 없음).
    async fn info(&self, vm: Uuid, refresh: bool) -> GuestInfoResponse {
        let response = |state, info| GuestInfoResponse { state, info };
        if !self.running(vm).await {
            return response(GuestInfoState::NotRunning, None);
        }
        let channel =
            matches!(self.cluster.get::<VmSpec>(vm), Ok(Some(v)) if v.spec.agent_channel());
        if !channel {
            return response(GuestInfoState::NoAgent, None);
        }
        if refresh && self.may_refresh(vm) {
            match self.hv.guest_info(vm).await {
                Ok(info) => self.put(vm, info),
                Err(e) => tracing::debug!(%vm, error = %e, "cannot refresh guest information"),
            }
        }
        match self.cached(vm) {
            Some(info) => response(GuestInfoState::Answered, Some(info)),
            None => response(GuestInfoState::NoAgent, None),
        }
    }

    async fn set_password(
        &self,
        vm: Uuid,
        user: &str,
        password: &str,
    ) -> Result<(), GuestAgentError> {
        if !self.running(vm).await {
            return Err(GuestAgentError::NotRunning);
        }
        self.hv
            .set_user_password(vm, user, password)
            .await
            .map_err(agent_error)
    }

    async fn os_patches(&self, vm: Uuid) -> Option<orbivisor_types::os_patch::OsPatchReport> {
        self.patches.as_ref()?.report(vm)
    }

    /// 파일 일 하나(계획 69 §12). 이 노드에서 돌지 않으면 `NotRunning`이다.
    async fn file(&self, vm: Uuid, op: GuestFileOp) -> Result<GuestFileAnswer, GuestAgentError> {
        if !self.running(vm).await {
            return Err(GuestAgentError::NotRunning);
        }
        self.hv.guest_file(vm, &op).await.map_err(agent_error)
    }

    /// 에이전트를 이 노드의 도구 ISO 판으로 바꾼다(계획 140): ISO의 서명 배치를 게스트 [`AGENT_UPDATE_DIR`]에 쓰고
    /// `orbivisor-update`를 부른 뒤 새 에이전트의 첫 답을 기다리고 쓴 파일을 지운다. `dry_run`이면 할 수 있는지(도구 ISO·서명·
    /// 에이전트가 스스로 바꿀 수 있는지)와 판만 본다.
    async fn update_agent(&self, vm: Uuid, dry_run: bool) -> Result<AgentUpdate, GuestAgentError> {
        if !self.running(vm).await {
            return Err(GuestAgentError::NotRunning);
        }
        let spec = match self.cluster.get::<VmSpec>(vm) {
            Ok(Some(v)) if v.spec.agent_channel() => v.spec,
            _ => return Err(GuestAgentError::NoAgent),
        };
        let iso = self
            .tools
            .clone()
            .ok_or(GuestAgentError::UpdateRefused(AgentUpdateRefusal::NoTools))?;
        let cached = self.cached(vm);
        if cached.as_ref().and_then(|i| i.agent_kind) == Some(InstalledAgent::QemuGa) {
            return Err(GuestAgentError::UpdateRefused(
                AgentUpdateRefusal::NotOrbivisor,
            ));
        }
        let arch = spec.machine.arch();
        let update = tokio::task::spawn_blocking(move || read_tools_update(&iso, arch, !dry_run))
            .await
            .map_err(|e| GuestAgentError::Unavailable(e.to_string()))??;
        self.probe_update(vm).await?;
        let from = cached.and_then(|i| i.agent_version);
        if dry_run {
            return Ok(AgentUpdate {
                from,
                to: update.version,
            });
        }
        let (path, args) =
            guest_mkdir_command(GuestOsKind::Linux, &format!("{AGENT_UPDATE_DIR}/linux"));
        match self
            .guest_op(
                vm,
                GuestFileOp::Exec { path, args },
                "make the update directory",
            )
            .await?
        {
            GuestFileAnswer::Exited { code: 0, .. } => {}
            GuestFileAnswer::Exited { code, stderr } => {
                return Err(GuestAgentError::Unavailable(format!(
                    "cannot make {AGENT_UPDATE_DIR} in the guest (exit {code}): {stderr}"
                )));
            }
            other => return Err(unexpected(&other)),
        }
        let mut result = Ok(());
        for (name, data) in &update.files {
            result = self
                .put_file(vm, &format!("{AGENT_UPDATE_DIR}/{name}"), data)
                .await;
            if result.is_err() {
                break;
            }
        }
        if result.is_ok() {
            let op = GuestFileOp::AgentUpdate {
                path: AGENT_UPDATE_DIR.into(),
            };
            result = match self.guest_op(vm, op, "update the agent").await {
                Ok(GuestFileAnswer::AgentUpdated { .. }) => Ok(()),
                Ok(other) => Err(unexpected(&other)),
                Err(e) => Err(e),
            };
        }
        // 바꿨으면 새 에이전트가 답한 뒤에 지운다(옛 에이전트는 다시 떠 있는 중).
        let back = match result {
            Ok(()) => self.wait_agent_back(vm).await.map(Some),
            Err(e) => Err(e),
        };
        self.remove_files(vm, &update.files).await;
        let info = back?;
        Ok(AgentUpdate {
            from,
            to: info.and_then(|i| i.agent_version),
        })
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_driver::{GuestAnswer, MockHypervisor};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::runtime::VmRuntimeSpec;

    use super::*;
    use crate::bootstrap::tests::single_node;

    async fn store() -> (tempfile::TempDir, Arc<MockHypervisor>, GuestInfoStore) {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, _) = single_node(&dir.path().join("cluster")).await;
        let hv = Arc::new(MockHypervisor::default());
        let store = GuestInfoStore::new(Arc::new(cluster), hv.clone());
        (dir, hv, store)
    }

    /// 게스트 에이전트를 켠 VM을 클러스터에 만든다.
    async fn create_vm(store: &GuestInfoStore) -> Uuid {
        let spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": {"sockets": 1, "cores": 1}, "memory_mib": 256, "firmware": "uefi",
            "machine": "virt", "disks": [], "nics": [], "power": "stopped", "guest_agent": {}
        }))
        .unwrap();
        let vm = Resource::new("win", spec);
        store.cluster.create(&vm).await.unwrap();
        vm.id
    }

    async fn start(hv: &MockHypervisor, vm: Uuid) {
        let spec: VmRuntimeSpec = serde_json::from_value(serde_json::json!({
            "id": vm, "name": "win", "cpu": {"sockets": 1, "cores": 1}, "memory_mib": 256,
            "firmware": "uefi", "machine": "virt", "disks": [], "nics": [], "guest_agent": true
        }))
        .unwrap();
        hv.start(&spec, None).await.unwrap();
    }

    #[tokio::test]
    async fn info_reports_not_running_no_agent_and_answers() {
        let (_dir, hv, store) = store().await;
        // 클러스터에 없는(채널을 모르는) VM은 no_agent다.
        let other = Uuid::now_v7();
        start(&hv, other).await;
        assert_eq!(
            store.info(other, false).await.state,
            GuestInfoState::NoAgent
        );

        let vm = create_vm(&store).await;
        assert_eq!(store.info(vm, true).await.state, GuestInfoState::NotRunning);
        start(&hv, vm).await;
        // 아직 답한 적이 없다.
        hv.set_guest_agent(vm, GuestAnswer::Hang);
        assert_eq!(store.info(vm, true).await.state, GuestInfoState::NoAgent);
        // 작업자가 모은 정보를 돌려준다.
        let info = GuestInfo {
            hostname: Some("win".into()),
            ..Default::default()
        };
        store.put(vm, info.clone());
        let got = store.info(vm, false).await;
        assert_eq!(got.state, GuestInfoState::Answered);
        assert_eq!(got.info, Some(info));
        // 새로 고치기는 5초에 한 번이다(방금 물었으므로 묻지 않는다).
        hv.set_guest_agent(vm, GuestAnswer::Ok);
        let fresh = GuestInfo {
            hostname: Some("win-2".into()),
            ..Default::default()
        };
        hv.set_guest_info(vm, fresh.clone());
        let calls = hv.guest_info_calls(vm);
        store.info(vm, true).await;
        assert_eq!(hv.guest_info_calls(vm), calls);
        store.refreshed.lock().unwrap().clear();
        assert_eq!(store.info(vm, true).await.info, Some(fresh));
        store.remove(vm);
        assert!(store.cached(vm).is_none());
    }

    #[tokio::test]
    async fn refresh_is_limited_per_vm() {
        let (_dir, _hv, store) = store().await;
        let vm = Uuid::now_v7();
        assert!(store.may_refresh(vm));
        assert!(!store.may_refresh(vm));
        assert!(store.may_refresh(Uuid::now_v7()));
        store.remove(vm);
        assert!(store.may_refresh(vm));
    }

    #[tokio::test]
    async fn passwords_map_agent_errors() {
        let (_dir, hv, store) = store().await;
        let vm = Uuid::now_v7();
        assert_eq!(
            store.set_password(vm, "root", "pw").await,
            Err(GuestAgentError::NotRunning)
        );
        start(&hv, vm).await;
        hv.set_guest_agent(vm, GuestAnswer::Hang);
        assert!(matches!(
            store.set_password(vm, "root", "pw").await,
            Err(GuestAgentError::Unavailable(_))
        ));
        hv.set_guest_agent(vm, GuestAnswer::Ok);
        store.set_password(vm, "root", "pw").await.unwrap();
        assert_eq!(hv.password_sets(vm), ["root"]);
    }

    /// 시험용 도구 ISO(build.sh로 만든 0.1.1, 가짜 에이전트 `fake agent 0.1.1`): 서명 있음·없음
    fn tools_iso(dir: &Path, signed: bool) -> PathBuf {
        use std::io::Read;
        let gz: &[u8] = if signed {
            include_bytes!("../tests/fixtures/guest-tools/signed.iso.gz")
        } else {
            include_bytes!("../tests/fixtures/guest-tools/unsigned.iso.gz")
        };
        let mut iso = Vec::new();
        flate2::read::GzDecoder::new(gz)
            .read_to_end(&mut iso)
            .unwrap();
        let path = dir.join(if signed { "signed.iso" } else { "unsigned.iso" });
        std::fs::write(&path, iso).unwrap();
        path
    }

    /// 에이전트가 답한 켜진 VM(옛 판 0.1.0의 Orbivisor 에이전트, 빈 Linux 게스트)
    async fn running_agent(hv: &MockHypervisor, store: &GuestInfoStore) -> Uuid {
        let vm = create_vm(store).await;
        start(hv, vm).await;
        hv.set_guest_agent(vm, GuestAnswer::Ok);
        hv.set_guest_fs(vm, orbivisor_driver::MockGuestFs::linux(&[]));
        let info = GuestInfo {
            agent_version: Some("0.1.0".into()),
            agent_kind: Some(InstalledAgent::Orbivisor),
            ..Default::default()
        };
        hv.set_guest_info(vm, info.clone());
        store.put(vm, info);
        vm
    }

    fn refused(r: &Result<AgentUpdate, GuestAgentError>) -> Option<&AgentUpdateRefusal> {
        match r {
            Err(GuestAgentError::UpdateRefused(why)) => Some(why),
            _ => None,
        }
    }

    #[tokio::test]
    async fn agent_update_writes_the_signed_set_and_waits_for_the_new_agent() {
        let (dir, hv, store) = store().await;
        let mut store = store.with_tools(Some(tools_iso(dir.path(), true)));
        store.agent_back = (Duration::from_secs(5), Duration::from_millis(10));
        let vm = running_agent(&hv, &store).await;
        // 미리 보기: 판만 보고 게스트에 쓰지 않는다(없는 경로로 묻기만).
        let plan = store.update_agent(vm, true).await.unwrap();
        assert_eq!(plan.from.as_deref(), Some("0.1.0"));
        assert_eq!(plan.to.as_deref(), Some("0.1.1"));
        assert_eq!(
            hv.guest_fs(vm).unwrap().ops,
            [format!("agent-update {PROBE_PATH}")]
        );
        // 바꾸기: 고정 디렉터리에 서명 배치를 쓰고 부른 뒤 새 판을 기다리고 지운다.
        let done = store.update_agent(vm, false).await.unwrap();
        assert_eq!(done.from.as_deref(), Some("0.1.0"));
        assert_eq!(done.to.as_deref(), Some("0.1.1"));
        let fs = hv.guest_fs(vm).unwrap();
        assert!(
            fs.ops.contains(&format!("agent-update {AGENT_UPDATE_DIR}")),
            "{:?}",
            fs.ops
        );
        assert!(fs.ops.contains(&format!(
            "open {AGENT_UPDATE_DIR}/linux/orbivisor-agent.aarch64"
        )));
        assert!(fs.files.is_empty(), "{:?}", fs.files.keys());
        assert_eq!(fs.open_handles(), 0);
        assert_eq!(
            store.cached(vm).unwrap().agent_version.as_deref(),
            Some("0.1.1")
        );
    }

    #[tokio::test]
    async fn agent_update_refuses_without_a_signed_iso_or_a_capable_agent() {
        let (dir, hv, store) = store().await;
        let vm = running_agent(&hv, &store).await;
        assert_eq!(
            refused(&store.update_agent(vm, true).await),
            Some(&AgentUpdateRefusal::NoTools)
        );
        let store = store.with_tools(Some(tools_iso(dir.path(), false)));
        assert!(matches!(
            refused(&store.update_agent(vm, false).await),
            Some(AgentUpdateRefusal::Unsigned(_))
        ));
        let store = store.with_tools(Some(tools_iso(dir.path(), true)));
        // 키 없는 빌드·정책이 막은 에이전트는 그 까닭으로 거절하고 아무것도 쓰지 않는다.
        let mut fs = orbivisor_driver::MockGuestFs::linux(&[]);
        fs.agent_update_refusal = Some("this agent has no release key built in".into());
        hv.set_guest_fs(vm, fs);
        assert!(matches!(
            refused(&store.update_agent(vm, false).await),
            Some(AgentUpdateRefusal::Unsupported(m)) if m.contains("no release key")
        ));
        assert!(hv.guest_fs(vm).unwrap().files.is_empty());
        // qemu-ga는 다른 까닭이다.
        store.put(
            vm,
            GuestInfo {
                agent_kind: Some(InstalledAgent::QemuGa),
                ..Default::default()
            },
        );
        assert_eq!(
            refused(&store.update_agent(vm, true).await),
            Some(&AgentUpdateRefusal::NotOrbivisor)
        );
        // 돌지 않는 VM
        assert_eq!(
            store.update_agent(Uuid::now_v7(), true).await,
            Err(GuestAgentError::NotRunning)
        );
    }

    #[tokio::test]
    async fn agent_update_cleans_up_when_the_guest_refuses_a_write() {
        let (dir, hv, store) = store().await;
        let store = store.with_tools(Some(tools_iso(dir.path(), true)));
        let vm = running_agent(&hv, &store).await;
        let mut fs = orbivisor_driver::MockGuestFs::linux(&[]);
        fs.fail_writes_after = Some(1);
        hv.set_guest_fs(vm, fs);
        let err = store.update_agent(vm, false).await.unwrap_err();
        assert!(
            matches!(err, GuestAgentError::Unavailable(ref m) if m.contains("No space")),
            "{err:?}"
        );
        let fs = hv.guest_fs(vm).unwrap();
        assert!(fs.files.is_empty(), "{:?}", fs.files.keys());
        assert_eq!(fs.open_handles(), 0);
        assert!(!fs.ops.contains(&format!("agent-update {AGENT_UPDATE_DIR}")));
    }

    #[test]
    fn reading_the_tools_iso_checks_the_binary_against_sha256sums() {
        let dir = tempfile::tempdir().unwrap();
        let iso = tools_iso(dir.path(), true);
        let u = read_tools_update(&iso, Arch::X86_64, true).unwrap();
        assert_eq!(u.version.as_deref(), Some("0.1.1"));
        let names: Vec<&str> = u.files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "VERSION",
                "SHA256SUMS",
                "SHA256SUMS.sig",
                "linux/orbivisor-agent.x86_64"
            ]
        );
        assert_eq!(u.files[3].1, b"fake x86 agent 0.1.1\n");
        assert_eq!(
            read_tools_update(&iso, Arch::Aarch64, false)
                .unwrap()
                .files
                .len(),
            3
        );
        // 바이너리 바이트를 바꾸면 체크섬이 맞지 않는다.
        let mut bytes = std::fs::read(&iso).unwrap();
        let at = bytes
            .windows(14)
            .position(|w| w == b"fake x86 agent")
            .unwrap();
        bytes[at] = b'F';
        std::fs::write(&iso, &bytes).unwrap();
        assert!(matches!(
            read_tools_update(&iso, Arch::X86_64, true),
            Err(GuestAgentError::Unavailable(m)) if m.contains("checksum mismatch")
        ));
        // ISO가 아니면 오류(패닉 없음)
        std::fs::write(&iso, b"not an iso").unwrap();
        assert!(read_tools_update(&iso, Arch::X86_64, true).is_err());
    }

    #[tokio::test]
    async fn file_ops_reach_the_hypervisor() {
        let (_dir, hv, store) = store().await;
        let vm = Uuid::now_v7();
        assert_eq!(
            store.file(vm, GuestFileOp::Caps).await,
            Err(GuestAgentError::NotRunning)
        );
        start(&hv, vm).await;
        hv.set_guest_agent(vm, GuestAnswer::Ok);
        hv.set_guest_fs(vm, orbivisor_driver::MockGuestFs::linux(&["/srv"]));
        let open = GuestFileOp::Open {
            path: "/srv/a".into(),
        };
        assert!(matches!(
            store.file(vm, open).await,
            Ok(GuestFileAnswer::Opened { .. })
        ));
        assert_eq!(
            hv.guest_fs(vm).unwrap().files.keys().collect::<Vec<_>>(),
            ["/srv/a"]
        );
    }
}
