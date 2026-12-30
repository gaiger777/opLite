//! Orbivisor 노드 데몬. 클러스터 저장소, 노드 간 통신, reconciler, Task 실행기, REST API를 한 프로세스로
//! 묶는다.
//!
//! 노드 인증서(`{data_dir}/pki`)가 없으면 아직 클러스터에 속하지 않은 노드다. 이때는 제어 소켓만 열고
//! `oplctl cluster init`(새 클러스터)이나 `oplctl cluster join`(합류)을 기다린다. 멤버가 되면 모든
//! 것을 띄우고, `oplctl cluster leave`로 빠지면 다시 기다린다.
//!
//! 위트니스(설정 `witness = true`)는 VM을 돌리지 않는 Raft 투표 멤버다. 합류만 할 수 있고, 멤버가
//! 되면 클러스터 저장소와 노드 간 서버만 띄운다.
//!
//! QEMU는 opld와 다른 세션으로 떠 있으므로 opld가 멈추거나 죽어도 VM은 계속 돈다. 다시 시작하면
//! 하이퍼바이저 드라이버가 살아 있는 VM에 다시 붙고 reconciler가 이어서 맞춘다.

mod attest;
mod backup_serve;
mod bootstrap;
#[cfg(feature = "chaos-it")]
mod chaos;
mod check_state;
mod checks;
mod components;
mod config;
mod control;
mod cpu;
#[cfg(feature = "cpu-it")]
mod cpu_hook;
mod data_format;
// 노드 내장 DHCP(계획 107 §5)
mod dhcp;
mod exec_log;
mod exec_watch;
mod failover_boot;
#[cfg(feature = "ha-it")]
mod fault;
mod fence_watch;
mod file_restore;
mod firewall;
mod flows;
mod gpu;
mod guest;
mod guest_tools;
mod hardware;
mod host;
mod join;
mod layout;
mod lb_proxy;
mod local_state;
mod lockdown;
mod log_format;
mod member;
mod metering;
mod metrics;
mod notify;
mod overlay;
mod pools;
mod port_mirror;
mod reclaim;
mod restore_state;
mod rollback_local;
mod router_bgp;
mod runtime;
mod sdn;
mod security;
mod shutdown;
#[cfg(feature = "soak-it")]
mod soak;
#[cfg(feature = "starve-it")]
mod starve;
mod store_watch;
mod topology;
mod upgrade_copy;
mod usb;
mod volume_usage;
mod web;
mod wire;

use std::fs::File;
use std::io::IsTerminal;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use orbivisor_api::RuntimeProbe;
use orbivisor_api::cluster::JoinUrl;
use orbivisor_peer::pki::{ClusterCa, NodeTls, node_key_and_csr};
use serde_json::json;
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

use crate::config::Config;
use crate::control::{ControlError, Request, Status};
use crate::member::{Bootstrap, Member};
use crate::notify::{Liveness, Notifier};
use crate::runtime::{Handles, Runtimes};

#[derive(Parser)]
#[command(
    name = "orbivisord",
    version = orbivisor_types::version::BUILD,
    about = "Orbivisor node daemon"
)]
struct Args {
    /// 설정 파일. 없으면 `/etc/orbivisor/orbivisord.toml`, 그것이 없고 옛 `/etc/opl/opld.toml`이 있으면 그것이다.
    #[arg(long)]
    config: Option<PathBuf>,
    /// 지난 프로세스가 붙인 채 남긴 내장 VIP(`{data_dir}/vips`의 기록)를 떼고 끝낸다(systemd
    /// `ExecStopPost`). 오류가 있어도 0으로 끝난다(재시작을 막지 않게).
    #[arg(long)]
    release_vips: bool,
    /// 판이 바뀐 뒤 처음 켤 때 `cluster.redb`를 사본(`cluster.redb.before-upgrade-<옛판>-<unix초>`) 없이 연다(계획 143-1 —
    /// 디스크가 모자라 사본을 만들지 못할 때).
    #[arg(long)]
    skip_upgrade_copy: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// 저장소 백업의 디스크를 읽기 전용 NBD로 내보내는 헬퍼(opld가 띄운다). 설정은 표준 입력의 JSON이다.
    BackupServe,
    /// 컨테이너 하나를 켜고 지키는 프로세스(계획 175 — opld가 systemd 서비스로 띄운다). 상태 디렉터리를 준다.
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    ContainerMonitor { dir: PathBuf },
    /// 컨테이너의 루트 볼륨 하나를 만드는 프로세스(계획 175). 할 일이 든 디렉터리를 준다.
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    ContainerUnpack { dir: PathBuf },
    /// USB 장치 하나의 중계(계획 187 — 데몬이 systemd 서비스로 띄운다). 장치(`버스-번호`)와 제어 소켓을 준다.
    #[command(hide = true)]
    UsbRelay { device: String, control: PathBuf },
    /// 잠금 모드 비상 해제(계획 104 §2.4, 이 노드에서 root로 — API·Raft 없이)
    #[command(subcommand)]
    Lockdown(LockdownCommand),
    /// 정족수를 잃은 클러스터 되살리기(계획 111-4, 멈춘 노드에서 root로). `--yes` 없이는 이 노드의 Raft 상태(마지막 로그·
    /// 투표·멤버십)만 보인다 — 노드마다 견주어 로그가 가장 긴 노드에서 `--yes`로 이 노드 하나만 투표 멤버로 만든다.
    RecoverQuorum {
        /// 정말 바꾼다(먼저 `cluster.redb`를 옆에 베낀다)
        #[arg(long)]
        yes: bool,
    },
    /// 데몬이 뜨지 않는 노드를 이 노드에 남은 앞 판 업데이트 묶음으로 되돌린다(계획 179, 멈춘 노드에서 root로). 그 판이 지금 상태를
    /// 읽을 수 있는지 먼저 본다. `--yes`가 없으면 할 일만 보인다.
    RollbackLocal {
        /// 정말 깔고 데몬을 켠다.
        #[arg(long)]
        yes: bool,
        /// 앞 판이 다시 쓸 때 잃는 칸이 있어도 내려간다.
        #[arg(long)]
        accept_loss: bool,
    },
    /// 이 판이 표준 입력의 상태를 읽을 수 있는지 본다(계획 179 — 앞 판으로 내려가기 전에 데몬이 그 판의 바이너리로 돌린다).
    #[command(hide = true)]
    CheckState,
    /// 클러스터 상태 백업(`.osb`)에서 클러스터를 이 노드 하나로 되살린다(계획 143-3, 멈춘 노드에서 root로). 복구 키는
    /// `--recovery-key-file` 또는 표준 입력으로 준다. 되살린 클러스터는 복구 보류로 시작한다 — 확인 뒤
    /// `orbivisorctl cluster restore-confirm`.
    RestoreState(Box<restore_state::Args>),
    /// 클러스터 CA를 교체할 때(계획 171) 이 노드가 새 CA를 믿게 한다. 옛 CA의 서명이 없는 교체에서 노드마다 root가 돌린다. 지문은
    /// 교체를 시작한 관리자에게 클러스터 밖의 길로 받은 것이어야 한다.
    TrustCa {
        /// 새 CA의 지문(`sha256:<16진수>`)
        fingerprint: String,
    },
}

#[derive(clap::Subcommand)]
enum LockdownCommand {
    /// 이 노드의 잠금을 풀고 처음 상태(SSH·Cockpit·콘솔)로 되돌린다. `resume`까지 설정을 따르지 않는다.
    Release,
    /// 비상 해제를 끝낸다. 데몬이 곧 다시 설정에 맞춘다.
    Resume,
}

/// 연속 로그인 실패로 잠긴 로컬 사용자를 푼다(제어 소켓 — 노드 root만 연다, 계획 127). 관리자가 모두 잠겨 API로 풀 수
/// 없을 때의 길이다. 노드 메모리의 시도 제한(최대 15분)은 그대로 둔다.
async fn unlock_user(
    cluster: &orbivisor_cluster::Cluster,
    name: &str,
) -> Result<serde_json::Value, ControlError> {
    use orbivisor_types::auth::{UserSpec, UserStatus};
    let user = cluster
        .get_by_name::<UserSpec>(name)
        .map_err(|e| ControlError::failed(e.into()))?
        .ok_or_else(|| ControlError::conflict(format!("no user named {name:?}")))?;
    cluster
        .update_status::<UserSpec>(
            user.id,
            &UserStatus {
                lockout: None,
                ..user.status.clone()
            },
        )
        .await
        .map_err(|e| ControlError::failed(e.into()))?;
    tracing::warn!(user = %name, "account unlocked from the node control socket");
    Ok(json!({ "name": name }))
}

/// glibc malloc arena 상한(`MALLOC_ARENA_MAX`를 주면 그것을 따른다). glibc는 스레드마다 arena를 늘려(코어 수 × 8까지) 풀린
/// 메모리를 arena마다 쥐고 있다. tokio 작업자·blocking 스레드가 많은 이 데몬은 그만큼 RSS가 계단처럼 올랐다: 20~40분 soak에서
/// 기본은 시간당 +160~+390 MiB, arena 2개는 +50~+95 MiB(jemalloc +70 MiB — 남은 것은 redb 캐시가 차는 것, 2026-12-12 svc01).
/// 제어부는 할당 경쟁보다 RSS가 중요하다. 스레드를 만들기 전에 불러야 한다.
fn limit_malloc_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
        // SAFETY: 스레드를 만들기 전(main 첫 줄)에 할당자 설정 하나를 바꾼다.
        unsafe {
            libc::mallopt(libc::M_ARENA_MAX, 2);
        }
    }
}

/// `trust-ca`: 도는 데몬이 다음 확인 때 읽는다. 이 노드가 새 인증서를 받을 키도 미리 만들어 지문을 돌려준다: 옛 CA의 인증서는
/// 훔친 키로도 만들 수 있으므로, 관리자는 노드에서 본 이 지문의 키에만 서명한다.
fn trust_ca(config: &Config, fingerprint: &str) -> anyhow::Result<String> {
    use orbivisor_peer::pki;
    use orbivisor_types::ca::CertPurpose;
    let hex = fingerprint.strip_prefix("sha256:").unwrap_or_default();
    if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        anyhow::bail!("expected a CA fingerprint: sha256: and 64 lowercase hexadecimal digits");
    }
    let dir = config.data_dir.join(pki::PKI_DIR);
    let id = pki::NodeTls::load(&dir)?
        .map(|tls| pki::first_cert(&tls.cert_pem))
        .transpose()?
        .and_then(|cert| pki::node_id_of(&cert));
    let Some(id) = id else {
        anyhow::bail!(
            "this node is not in a cluster (no node certificate in {})",
            dir.display()
        );
    };
    let mut purposes = vec![CertPurpose::Node];
    if !config.witness {
        purposes.push(CertPurpose::Api);
    }
    let keys = purposes
        .into_iter()
        .map(|p| pki::request::csr_key(&pki::csr_for_key(&pki::pending_key(&dir, p)?)?))
        .collect::<Result<Vec<_>, _>>()?;
    pki::rotation::confirm_ca(&dir, fingerprint)?;
    Ok(format!("{id}={}", keys.join(",")))
}

fn main() -> anyhow::Result<()> {
    limit_malloc_arenas();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,openraft=warn")),
        )
        // journald나 파일로 갈 때는 색 코드를 넣지 않는다(감사 줄을 그대로 전달할 수 있게).
        .with_ansi(std::io::stdout().is_terminal())
        .event_format(log_format::LogFormat::for_stdout())
        .init();
    let args = Args::parse();
    if let Some(Command::BackupServe) = args.command {
        return backup_serve::run();
    }
    if let Some(Command::CheckState) = args.command {
        return check_state::run();
    }
    if let Some(Command::UsbRelay { device, control }) = args.command {
        let relay = orbivisor_driver::usb_unit::relay(&device, control);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        return Ok(rt.block_on(relay.run())?);
    }
    #[cfg(target_os = "linux")]
    if let Some(Command::ContainerMonitor { dir }) = &args.command {
        return Ok(orbivisor_driver::container::monitor::run(dir)?);
    }
    #[cfg(target_os = "linux")]
    if let Some(Command::ContainerUnpack { dir }) = &args.command {
        return orbivisor_driver::container::unpack_helper(dir).map_err(anyhow::Error::msg);
    }
    let root = Path::new("/");
    if let Some(Command::Lockdown(action)) = args.command {
        let (path, _) = layout::config_path(args.config.as_deref(), root);
        return lockdown_command(&path, action);
    }
    if let Some(Command::RecoverQuorum { yes }) = args.command {
        let (path, _) = layout::config_path(args.config.as_deref(), root);
        return recover_quorum(&Config::load(&path)?.data_dir, yes);
    }
    if let Some(Command::RollbackLocal { yes, accept_loss }) = args.command {
        let (path, _) = layout::config_path(args.config.as_deref(), root);
        let mut config = Config::load(&path)?;
        config.path = path;
        return rollback_local::run(&config, yes, accept_loss);
    }
    if let Some(Command::RestoreState(restore)) = args.command {
        let (path, _) = layout::config_path(args.config.as_deref(), root);
        return restore_state::run(&Config::load(&path)?, *restore);
    }
    if let Some(Command::TrustCa { fingerprint }) = args.command {
        let (path, _) = layout::config_path(args.config.as_deref(), root);
        let key = trust_ca(&Config::load(&path)?, &fingerprint)?;
        println!(
            "this node will trust the new cluster CA {fingerprint}\n\
             give this to the administrator who replaces the CA; only these keys are signed for this node:\n  \
             --node-key {key}"
        );
        return Ok(());
    }
    if args.release_vips {
        let (path, _) = layout::config_path(args.config.as_deref(), root);
        release_vips_and_exit(&path);
        return Ok(());
    }
    // 앞 데몬이 systemd에 맡긴 wdmd 연결(계획 159). 자식 프로세스를 띄우기 전에 받는다.
    if let Some(con) = notify::take_wdmd() {
        orbivisor_reconciler::wdmd::inherit(con);
    }
    // 배치 맞추기(계획 74 설계 §3.4)는 설정을 읽기 전에 한다 — 옛 설정 파일도 새 자리로 옮긴다.
    let is_root = rustix::process::geteuid().is_root();
    let migrate = layout::should_migrate(is_root, args.config.as_deref());
    if let Some(warning) = layout::not_migrated_warning(is_root, args.config.as_deref(), root) {
        tracing::warn!("{warning}");
    }
    if migrate {
        let notes = layout::migrate(root);
        if let Some(stop) = layout::fatal(&notes).cloned() {
            log_layout(notes);
            anyhow::bail!(
                "{stop}; not starting, so that this node does not come up with an empty data directory \
                 (fix the cause and restart orbivisord)"
            );
        }
        log_layout(notes);
    }
    let (config_path, warning) = layout::config_path(args.config.as_deref(), root);
    if let Some(warning) = warning {
        tracing::warn!("{warning}");
    }
    let mut config = Config::load(&config_path)?;
    config.skip_upgrade_copy = args.skip_upgrade_copy;
    config.path = config_path.clone();
    config.ha.resolve_wdmd()?;
    if let Ok(text) = std::fs::read_to_string(&config_path) {
        let old = layout::legacy_paths_in(&text);
        if !old.is_empty() {
            tracing::info!(
                config = %config_path.display(),
                paths = old.join(", "),
                "the configuration names directories by their old names; they still work as links to the orbivisor directories"
            );
        }
    }
    // 실행기 셋(설계 §3.1). 주 루프는 주 스레드에서 `core`의 문맥으로 돌고(제어 소켓도 `core`),
    // 서비스는 `Member::start`가 맞는 실행기에 띄운다.
    let runtimes = Runtimes::new(config.runtime.api_threads(), config.runtime.work_threads())
        .context("cannot start the runtimes")?;
    let rt = runtimes.handles();
    #[cfg(feature = "starve-it")]
    starve::install(rt.api.clone(), config.test.block_api());
    #[cfg(feature = "soak-it")]
    soak::install(rt.clone());
    // systemd 알림(설계 §3.3). 실행기 확인 스레드는 실행기보다 먼저 멈춘다(선언의 역순으로 놓임).
    let notifier = Notifier::from_env();
    let liveness = Liveness::spawn(rt.clone(), notifier.clone());
    let probe: Arc<dyn RuntimeProbe> = Arc::new(liveness.last_check());
    runtimes
        .core
        .block_on(run(config, rt, notifier, probe, migrate.then_some(root)))
}

/// `orbivisord lockdown release|resume`(계획 104 §2.4)
fn lockdown_command(config: &Path, action: LockdownCommand) -> anyhow::Result<()> {
    let config = Config::load(config)?;
    let env = lockdown::LockdownEnv::new(&config.data_dir);
    match action {
        LockdownCommand::Release => {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(lockdown::release(&env))?;
            println!(
                "lockdown released on this node: SSH, Cockpit and the console are back as they were; \
                 run `orbivisord lockdown resume` to follow the cluster setting again"
            );
        }
        LockdownCommand::Resume => {
            lockdown::resume(&env)?;
            println!(
                "lockdown resumed: orbivisord applies the cluster setting again within seconds"
            );
        }
    }
    Ok(())
}

/// `orbivisord recover-quorum`(계획 111-4). 데몬이 돌고 있으면 redb가 파일을 잠가 열지 못한다(그 오류를 알린다).
fn recover_quorum(data_dir: &Path, yes: bool) -> anyhow::Result<()> {
    let db = member::cluster_dir_of(data_dir).join(orbivisor_cluster::DB_FILE);
    let id_file = data_dir.join(bootstrap::NODE_ID_FILE);
    let node = std::fs::read_to_string(&id_file).with_context(|| {
        format!(
            "cannot read {} (is this an Orbivisor node?)",
            id_file.display()
        )
    })?;
    let me = orbivisor_cluster::types::NodeId(
        uuid::Uuid::try_parse(node.trim()).with_context(|| format!("bad {}", id_file.display()))?,
    );
    let state = orbivisor_cluster::recover::inspect(&db).with_context(|| {
        format!(
            "cannot open {} — stop orbivisord on this node first (systemctl stop orbivisord)",
            db.display()
        )
    })?;
    println!("node {me}\n{}", state.describe());
    if !yes {
        println!(
            "\nnothing changed. Compare the last log on every node that still has its data, then run \
             `orbivisord recover-quorum --yes` on the node with the longest log. Nodes with a longer \
             committed log must move their data directory aside and join again."
        );
        return Ok(());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = db.with_extension(format!("redb.before-recover-{stamp}"));
    std::fs::copy(&db, &backup).with_context(|| format!("cannot copy to {}", backup.display()))?;
    let entry = orbivisor_cluster::recover::force_single_voter(&db, me)?;
    println!(
        "\nthis node is now the only voter (membership entry term {} index {}); the old file is {}.\n\
         Start orbivisord: it elects itself and commits. Other nodes stay learners; when they come back \
         the cluster promotes them again. A node that refuses to follow (its log conflicts) must move \
         its data directory aside and join again with a new join token.",
        entry.leader_id.term,
        entry.index,
        backup.display()
    );
    Ok(())
}

/// 배치 맞추기가 한 일을 시작 로그로 낸다.
fn log_layout(notes: Vec<layout::Note>) {
    for note in notes {
        if note.is_warning() {
            tracing::warn!("{note}");
        } else {
            tracing::info!("{note}");
        }
    }
}

/// `layout_root`: 배치를 맞추는 뿌리(맞출 때만). 디렉터리를 만든 뒤 한 번 더 맞춰 새로 만든 디렉터리의 옛 이름
/// 링크를 둔다(새로 설치한 노드, 부팅마다 비는 `/run`).
async fn run(
    config: Config,
    rt: Handles,
    notifier: Notifier,
    probe: Arc<dyn RuntimeProbe>,
    layout_root: Option<&Path>,
) -> anyhow::Result<()> {
    if let Some(warning) = config.links_warning() {
        tracing::warn!("{warning}");
    }
    for warning in config::ha_warnings(&config, notifier.enabled()) {
        tracing::warn!("{warning}");
    }
    prepare_data_dir(&config.data_dir)?;
    // 끝날 때까지 쥐고 있는다.
    let _lock = lock_data_dir(&config.data_dir)?;
    // 더 새 판이 쓴 데이터 디렉터리면 여기서 멈춘다(되돌리기는 지원하지 않는다).
    data_format::check_and_record(&config.data_dir)?;
    // 지난 프로세스가 붙인 채 죽은 VIP는 리스를 받기 전에 쥐면 안 되므로 지금 설정과 관계없이 뗀다.
    release_vips(&config.data_dir).await;
    let mut node = bootstrap::node_id(&config.data_dir)?;
    let status = Arc::new(Mutex::new(Status {
        node,
        name: config.name.clone(),
        state: "uninitialized",
        cluster: None,
    }));
    let (requests, mut control) = mpsc::channel(4);
    let control_task = control::serve(&config.control_socket(), requests, status.clone()).await?;
    // 기본 자리의 소켓이면 옛 이름 링크(`opld.sock`)를 둔다(옛 CLI·스크립트). 손으로 준 경로는 그대로.
    let legacy_socket = match config.control_socket {
        Some(_) => None,
        None => match layout::link_legacy_socket(&config.control_socket()) {
            Ok(link) => Some(link),
            Err(e) => {
                tracing::warn!(error = %e, "cannot link the old control socket name");
                None
            }
        },
    };
    if let Some(root) = layout_root {
        log_layout(layout::migrate(root));
    }
    let mut shutdown = pin!(shutdown_signal());

    let result = async {
        'node: loop {
            // 멤버가 아니면 init이나 join을 기다린다.
            let mut member = match NodeTls::load(&member::pki_dir(&config))? {
                Some(tls) => {
                    Member::start(&config, node, tls, Bootstrap::Restart, &rt, Some(probe.clone()))
                        .await?
                        .0
                }
                None => {
                    // 미초기화 노드는 제어 소켓을 열었으면 시작이 끝난 것이다.
                    notifier.notify("READY=1");
                    tracing::info!(
                        socket = %config.control_socket().display(),
                        "this node is not in a cluster; waiting for `orbivisorctl cluster init` or `orbivisorctl cluster join`"
                    );
                    loop {
                        let req = tokio::select! {
                            () = &mut shutdown => return anyhow::Ok(()),
                            req = control.recv() => req,
                        };
                        let Some(req) = req else { return Ok(()) };
                        let member = become_member(&config, node, req, &rt, &probe).await;
                        // 미리 서명한 합류 토큰은 노드 id도 정한다(계획 171).
                        node = bootstrap::node_id(&config.data_dir)?;
                        status.lock().unwrap().node = node;
                        if let Some(member) = member {
                            break member;
                        }
                        // 인증서를 저장한 뒤 실패했으면 이미 멤버(learner)다. 멤버로 다시 띄워 승격을 이어 간다.
                        if member::pki_dir(&config).exists() {
                            continue 'node;
                        }
                    }
                }
            };
            // API가 듣기 시작했다(위트니스는 노드 간 서버).
            notifier.notify("READY=1");
            #[cfg(feature = "starve-it")]
            starve::set_cluster(member.cluster_weak());
            let mut cluster_name = read_cluster_name(&member);
            {
                let mut s = status.lock().unwrap();
                s.state = "member";
                s.cluster = cluster_name.clone();
            }
            // 멤버로 돈다.
            let left = loop {
                tokio::select! {
                    () = &mut shutdown => {
                        // 호스트가 꺼지는 중이면 종료 정책대로 준비한다(아니면 VM은 그대로 돈다).
                        member.prepare_shutdown().await;
                        member.close(false).await?;
                        return Ok(());
                    }
                    e = member.failed() => {
                        let _ = member.close(false).await;
                        return Err(e);
                    }
                    // learner로 다시 시작하면 저장소가 비어 있어 리더에게서 받을 때까지 이름을 모른다.
                    () = tokio::time::sleep(Duration::from_secs(1)), if cluster_name.is_none() => {
                        cluster_name = read_cluster_name(&member);
                        status.lock().unwrap().cluster = cluster_name.clone();
                    }
                    req = control.recv() => match req {
                        Some(Request::Leave { reply }) => match member.leave().await {
                            Ok(()) => break reply,
                            Err(e) => {
                                let _ = reply.send(Err(ControlError::failed(e)));
                            }
                        },
                        Some(Request::UnlockUser { name, reply }) => {
                            let _ = reply.send(unlock_user(member.cluster(), &name).await);
                        }
                        Some(Request::Init { reply, .. } | Request::Join { reply, .. }) => {
                            let message = format!(
                                "this node is already a member of cluster {:?}",
                                cluster_name.as_deref().unwrap_or("?")
                            );
                            let _ = reply.send(Err(ControlError::conflict(message)));
                        }
                        None => {
                            member.close(false).await?;
                            return Ok(());
                        }
                    },
                }
            };
            let closed = member.close(true).await;
            {
                let mut s = status.lock().unwrap();
                s.state = "uninitialized";
                s.cluster = None;
            }
            match closed {
                Ok(()) => {
                    tracing::info!("left the cluster");
                    let _ = left.send(Ok(json!({})));
                }
                Err(e) => {
                    let _ = left.send(Err(ControlError::failed(e)));
                }
            }
        }
    }
    .await;
    control_task.abort();
    let _ = std::fs::remove_file(config.control_socket());
    if let Some(link) = legacy_socket {
        let _ = std::fs::remove_file(link);
    }
    result
}

/// 클러스터 저장소에 기록된 클러스터 이름
fn read_cluster_name(member: &Member) -> Option<String> {
    member
        .cluster()
        .list::<orbivisor_types::cluster::ClusterSpec>()
        .ok()
        .and_then(|(_, l)| l.into_iter().next())
        .map(|c| c.shown_name().to_string())
}

/// 미초기화 노드가 받은 요청을 처리한다. 멤버가 되면 그 멤버를 돌려준다.
async fn become_member(
    config: &Config,
    node: Uuid,
    req: Request,
    rt: &Handles,
    probe: &Arc<dyn RuntimeProbe>,
) -> Option<Member> {
    let mut node = node;
    let (bootstrap, tls, reply, cluster) = match req {
        Request::Leave { reply } | Request::UnlockUser { reply, .. } => {
            let _ = reply.send(Err(ControlError::conflict(
                "this node is not a member of a cluster",
            )));
            return None;
        }
        Request::Init { reply, .. } if config.witness => {
            let _ = reply.send(Err(ControlError::conflict(member::WITNESS_CANNOT_INIT)));
            return None;
        }
        Request::Init {
            cluster_name,
            sdn,
            lock_ca,
            reply,
        } => {
            match check_ports(config).and_then(|()| new_cluster_tls(config, node, &cluster_name)) {
                Ok((ca, tls)) => (
                    Bootstrap::Init {
                        name: cluster_name.clone(),
                        ca,
                        sdn,
                        lock_ca,
                    },
                    tls,
                    reply,
                    cluster_name,
                ),
                Err(e) => {
                    let _ = reply.send(Err(ControlError::failed(e)));
                    return None;
                }
            }
        }
        Request::Join { url, reply } => {
            let joined = async {
                let url: JoinUrl = url.parse().map_err(anyhow::Error::msg)?;
                // 포트가 쓰이고 있으면 조인 토큰을 쓰기 전에 실패한다.
                check_ports(config)?;
                let joined = join::request(config, node, &url).await?;
                if joined.node != node {
                    bootstrap::set_node_id(&config.data_dir, joined.node)?;
                }
                anyhow::Ok(joined)
            };
            match joined.await {
                Ok(joined) => {
                    node = joined.node;
                    (
                        Bootstrap::Join {
                            via: joined.via,
                            members: joined.members,
                            issued: joined.issued,
                        },
                        joined.tls,
                        reply,
                        joined.cluster,
                    )
                }
                Err(e) => {
                    let _ = reply.send(Err(ControlError::failed(e)));
                    return None;
                }
            }
        }
    };
    // 인증서가 없는데 클러스터 저장소가 있으면 끝나지 않은 init/join이 남긴 것이다.
    if member::cluster_dir(config).exists() {
        tracing::warn!("removing cluster data left by an unfinished init or join");
        if let Err(e) = member::remove_cluster_data(config) {
            let _ = reply.send(Err(ControlError::failed(e.into())));
            return None;
        }
    }
    match Member::start(config, node, tls, bootstrap, rt, Some(probe.clone())).await {
        Ok((member, created)) => {
            let mut answer = json!({ "cluster": cluster, "node": config.name });
            if let Some(c) = created {
                answer["admin_password"] = json!(c.admin_password);
                answer["ca_fingerprint"] = json!(c.ca_fingerprint);
                if let Some(url) = c.join_url {
                    answer["join_url"] = json!(url);
                }
                if let Some(code) = c.recovery_code {
                    answer["recovery_code"] = json!(*code.reveal());
                }
                answer["api_address"] = json!(config.api_address());
                if let Some(sdn) = c.sdn {
                    answer["sdn"] = json!(sdn);
                }
            } else if sdn_auto(&member) {
                // 계획 92 §6.2: 자동 관리가 이 노드를 저절로 chassis로 만든다(`cluster join`의 끝 줄).
                answer["sdn_auto"] = json!(true);
            }
            let _ = reply.send(Ok(answer));
            Some(member)
        }
        Err(e) => {
            tracing::error!(error = format!("{e:#}"), "cannot become a cluster member");
            // 인증서를 저장한 뒤의 실패면(합류해 learner가 된 뒤 승격 실패) 이미 멤버이므로 저장소를
            // 지우지 않는다. main 루프가 멤버로 다시 띄워 승격을 다시 요청한다.
            let e = if member::pki_dir(config).exists() {
                e.context("this node joined as a non-voting member and keeps asking to become a voting member")
            } else {
                let _ = member::remove_cluster_data(config);
                e
            };
            let _ = reply.send(Err(ControlError::failed(e)));
            None
        }
    }
}

/// 클러스터의 SDN이 자동 관리 중인지(합류한 노드의 로컬 저장소에서)
fn sdn_auto(member: &Member) -> bool {
    member
        .cluster()
        .get_by_name::<orbivisor_types::sdn::SdnSpec>(orbivisor_types::sdn::SDN_NAME)
        .ok()
        .flatten()
        .is_some_and(|s| s.spec.auto.is_some())
}

/// `data_dir`에 기록된 VIP를 뗀다. 떼지 못하면 경고한다(기록은 남아 다음에 다시 뗀다).
async fn release_vips(data_dir: &Path) {
    let record = orbivisor_driver::VipRecord::in_dir(data_dir);
    match orbivisor_driver::release_recorded(&record, &orbivisor_driver::IpVip::default()).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(count = n, "removed VIPs left by the previous process"),
        Err(e) => tracing::warn!(error = %e, "cannot remove VIPs left by the previous process"),
    }
}

/// `--release-vips`: 설정의 `data_dir`만 읽어 기록된 VIP를 뗀다. 설정·네트워크 오류는 경고만 한다.
/// 데이터 디렉터리 잠금을 쥔 프로세스(돌고 있는 orbivisord)가 있으면 그 VIP이므로 아무것도 떼지 않는다.
fn release_vips_and_exit(config: &Path) {
    let data_dir = match Config::data_dir_of(config) {
        Ok(dir) => dir,
        Err(e) => {
            tracing::warn!(error = %e, "cannot read data_dir; no VIPs removed");
            return;
        }
    };
    let _lock = match lock_data_dir(&data_dir) {
        Ok(lock) => lock,
        Err(e) => {
            tracing::warn!(error = %e, "no VIPs removed");
            return;
        }
    };
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(release_vips(&data_dir)),
        Err(e) => tracing::warn!(error = %e, "cannot start a runtime; no VIPs removed"),
    }
}

/// 데이터 디렉터리를 만들고 주인만 들어갈 수 있게(0700) 한다. 클러스터 저장소에 CA 개인 키와
/// 비밀번호 해시가 있다. 다른 사용자가 가진 디렉터리는 그대로 둔다.
fn prepare_data_dir(dir: &Path) -> anyhow::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("cannot create {}", dir.display()))?;
    let meta = std::fs::metadata(dir)?;
    if meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o777 != 0o700 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// `{data_dir}/orbivisord.lock`과 옛 이름 `opld.lock`을 배타적으로 잠근다. 같은 데이터 디렉터리로 데몬을 둘
/// 띄우지 못하게 한다. 옛 이름도 잠가 옛 판의 데몬(`opld.lock`만 잠금)과도 서로 막는다(업그레이드 중).
fn lock_data_dir(dir: &Path) -> anyhow::Result<[File; 2]> {
    Ok([
        lock_file(&dir.join("orbivisord.lock"))?,
        lock_file(&dir.join(LEGACY_LOCK))?,
    ])
}

/// 이름 바꾸기(계획 74) 앞의 잠금 파일 이름
const LEGACY_LOCK: &str = "opld.lock";

fn lock_file(path: &Path) -> anyhow::Result<File> {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(file),
        Err(rustix::io::Errno::WOULDBLOCK) => anyhow::bail!(
            "{} is locked; is another orbivisord running with this data directory?",
            path.display()
        ),
        Err(e) => Err(e).with_context(|| format!("cannot lock {}", path.display())),
    }
}

/// API와 노드 간 포트를 잠깐 묶어 본다. 쓰이고 있으면 init/join을 시작하기 전에 실패한다.
/// 위트니스는 API를 열지 않는다.
fn check_ports(config: &Config) -> anyhow::Result<()> {
    let api = (!config.witness).then_some(config.listen);
    for addr in api.into_iter().chain([config.cluster_listen]) {
        std::net::TcpListener::bind(addr).with_context(|| format!("cannot listen on {addr}"))?;
    }
    Ok(())
}

/// 새 클러스터의 CA와 이 노드의 인증서
fn new_cluster_tls(
    config: &Config,
    node: Uuid,
    name: &str,
) -> anyhow::Result<(ClusterCa, NodeTls)> {
    orbivisor_types::resource::validate_name(name)?;
    let ca = ClusterCa::generate(name)?;
    let (key_pem, csr) = node_key_and_csr()?;
    let cert_pem = ca.sign_node(&csr, node, &config.cert_names())?;
    let tls = NodeTls {
        ca_pem: ca.cert_pem.clone(),
        cert_pem,
        key_pem,
    };
    Ok((ca, tls))
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use tokio::sync::oneshot;

    use super::*;

    #[tokio::test]
    async fn a_witness_refuses_to_start_a_cluster() {
        let dir = tempfile::tempdir().unwrap();
        let mut config: Config =
            toml::from_str("name = \"w\"\naddress = \"127.0.0.1\"\nwitness = true").unwrap();
        config.data_dir = dir.path().to_path_buf();
        let (reply, rx) = oneshot::channel();
        let req = Request::Init {
            cluster_name: "c".into(),
            sdn: None,
            lock_ca: false,
            reply,
        };
        let current = tokio::runtime::Handle::current();
        let rt = Handles {
            core: current.clone(),
            api: current.clone(),
            work: current,
        };
        let probe: Arc<dyn RuntimeProbe> = Arc::new(notify::LastCheck::default());
        assert!(
            become_member(&config, Uuid::now_v7(), req, &rt, &probe)
                .await
                .is_none()
        );
        let e = rx.await.unwrap().unwrap_err();
        assert_eq!(e.status, StatusCode::CONFLICT);
        assert_eq!(
            e.message,
            "a witness cannot start a cluster; join an existing cluster instead"
        );
        assert!(!member::pki_dir(&config).exists());
    }

    /// 찍는 것은 이 노드의 id와 데몬이 새 인증서를 받을 바로 그 키다. 위트니스는 API 인증서가 없다.
    #[test]
    fn trust_ca_prints_the_keys_this_node_will_ask_with() {
        use orbivisor_peer::pki;
        use orbivisor_types::ca::CertPurpose;
        let fingerprint = format!("sha256:{}", "ab".repeat(32));
        for witness in [false, true] {
            let data = tempfile::tempdir().unwrap();
            let mut config: Config = toml::from_str(&format!(
                "name = \"n\"\naddress = \"127.0.0.1\"\nwitness = {witness}"
            ))
            .unwrap();
            config.data_dir = data.path().to_path_buf();
            // 클러스터에 없는 노드에는 아무것도 만들지 않는다.
            assert!(trust_ca(&config, &fingerprint).is_err());
            let dir = member::pki_dir(&config);
            assert!(!dir.exists());

            let (ca, id) = (pki::ClusterCa::generate("c").unwrap(), Uuid::now_v7());
            let (key_pem, csr) = pki::node_key_and_csr().unwrap();
            pki::NodeTls {
                ca_pem: ca.cert_pem.clone(),
                cert_pem: ca.sign_node(&csr, id, &["127.0.0.1".into()]).unwrap(),
                key_pem,
            }
            .save(&dir)
            .unwrap();
            assert!(trust_ca(&config, "sha256:ab").is_err());
            let printed = trust_ca(&config, &fingerprint).unwrap();
            assert_eq!(trust_ca(&config, &fingerprint).unwrap(), printed);
            let key = |purpose| {
                let key = pki::pending_key(&dir, purpose).unwrap();
                pki::request::csr_key(&pki::csr_for_key(&key).unwrap()).unwrap()
            };
            let mut keys = vec![key(CertPurpose::Node)];
            if !witness {
                keys.push(key(CertPurpose::Api));
            }
            assert_eq!(printed, format!("{id}={}", keys.join(",")));
        }
    }
}
