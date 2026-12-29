//! 노드의 SAN 준비(계획 181): 공유 볼륨 그룹의 잠금(lvmlockd·sanlock)과 iSCSI 다중 경로(multipathd).
//!
//! 관리자가 이미 정해 둔 설정은 바꾸지 않는다. Orbivisor가 쓴 설정은 [`MARK`]로 알아본다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_types::node::{FcPath, FcPort, SanNodeState};

use crate::ceph::{Cmd, CmdOutput, CommandRunner, SystemRunner};

/// Orbivisor가 `lvmlocal.conf`에 덧붙인 절의 첫 줄
const MARK: &str = "# added by Orbivisor (san-prepare)";
const LVMLOCAL: &str = "etc/lvm/lvmlocal.conf";
const MULTIPATH_CONF: &str = "etc/multipath.conf";
/// 잠금 데몬(켜는 차례)
const LOCK_UNITS: [&str; 3] = ["wdmd.service", "sanlock.service", "lvmlockd.service"];
/// 경로가 둘 이상인 LUN만 묶는다: 노드의 로컬 디스크는 건드리지 않는다.
const MULTIPATH_TEXT: &str = "# written by Orbivisor for iSCSI pools with several portals\n\
defaults {\n\tfind_multipaths yes\n}\n";

pub struct SanHost {
    runner: Arc<dyn CommandRunner>,
    /// 파일 시스템의 뿌리(시험이 바꾼다)
    root: PathBuf,
}

impl Default for SanHost {
    fn default() -> Self {
        Self::new(Arc::new(SystemRunner), "/")
    }
}

/// `lvmconfig`의 출력에서 `name=값`의 수
fn setting(out: &str, name: &str) -> Option<u16> {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix(name))
        .filter_map(|rest| rest.trim_start().strip_prefix('='))
        .find_map(|v| v.trim().parse().ok())
}

/// 실패한 명령의 까닭: stderr의 첫 줄
pub(crate) fn failure(what: &str, out: &CmdOutput) -> String {
    let text = String::from_utf8_lossy(&out.stderr);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    match line {
        Some(line) => format!("{what}: {line}"),
        None => format!("{what} failed (exit {})", out.status),
    }
}

/// `path`를 `text`로 바꾼다(같은 디렉터리의 새 파일을 옮겨 놓으므로 반쯤 쓴 파일이 남지 않는다).
fn replace(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("orbivisor-new");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

impl SanHost {
    pub fn new(runner: Arc<dyn CommandRunner>, root: impl Into<PathBuf>) -> Self {
        Self {
            runner,
            root: root.into(),
        }
    }

    pub(crate) fn runner(&self) -> &dyn CommandRunner {
        self.runner.as_ref()
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    async fn run(&self, program: &str, args: &[&str]) -> Result<CmdOutput, String> {
        self.runner
            .run(&Cmd::new(program, args).timeout(Duration::from_secs(30)))
            .await
            .map_err(|e| e.to_string())
    }

    async fn run_ok(&self, program: &str, args: &[&str]) -> Result<(), String> {
        let out = self.run(program, args).await?;
        if out.success() {
            Ok(())
        } else {
            Err(failure(&format!("{program} {}", args.join(" ")), &out))
        }
    }

    async fn active(&self, unit: &str) -> Result<bool, String> {
        Ok(self
            .run("systemctl", &["is-active", "--quiet", unit])
            .await?
            .success())
    }

    /// LVM이 lvmlockd를 쓰게 되어 있는지
    async fn uses_lvmlockd(&self) -> Result<bool, String> {
        let args = ["--typeconfig", "full", "global/use_lvmlockd"];
        let out = self.run("lvmconfig", &args).await?;
        if !out.success() {
            return Err(failure("lvmconfig", &out));
        }
        Ok(setting(&String::from_utf8_lossy(&out.stdout), "use_lvmlockd") == Some(1))
    }

    /// 정해 둔 `local/host_id`(1~2000). 적지 않았으면 `lvmconfig`가 실패하므로 없음이다.
    async fn host_id(&self) -> Result<Option<u16>, String> {
        let args = ["--typeconfig", "current", "local/host_id"];
        let out = self.run("lvmconfig", &args).await?;
        Ok(setting(&String::from_utf8_lossy(&out.stdout), "host_id")
            .filter(|id| (1..=2000).contains(id)))
    }

    /// 이 노드가 공유 볼륨 그룹을 쓸 준비가 되었는지. 데몬이 노드마다 늘 부르므로, FC 링크가 돌아올 때 `nvme-cli`의 규칙이 새로 붙인
    /// 연결의 키도 여기서 가린다.
    pub async fn state(&self) -> Result<SanNodeState, String> {
        let sys = self.root.join("sys");
        crate::fc::bounded(move || crate::nvme::hide_secrets(&sys)).await;
        Ok(SanNodeState {
            locking: self.uses_lvmlockd().await? && self.active("lvmlockd.service").await?,
            host_id: self.host_id().await?,
            ..Default::default()
        })
    }

    /// 이 노드의 FC HBA 포트. 드라이버가 제때 답하지 않으면 오류다.
    pub async fn fc_ports(&self) -> Result<Vec<FcPort>, String> {
        let root = self.root.clone();
        let ports = crate::fc::bounded(move || crate::fc::fc_ports(&root)).await;
        ports.ok_or_else(|| crate::fc::NO_ANSWER.into())
    }

    /// FC 포트의 상태와 누적 오류(지표). 제때 읽지 못하면 비었다.
    pub async fn fc_counters(&self) -> Vec<crate::fc::FcCounters> {
        let root = self.root.clone();
        let read = crate::fc::bounded(move || crate::fc::fc_counters(&root));
        let ports = tokio::time::timeout(Duration::from_secs(3), read).await;
        ports.ok().flatten().unwrap_or_default()
    }

    /// 볼륨 그룹의 장치 `devices`로 가는 FC 경로. 제때 읽지 못하면 앞에 본 `before` 그대로다.
    pub async fn fc_paths(&self, devices: Vec<String>, before: Vec<FcPath>) -> Vec<FcPath> {
        let (root, known) = (self.root.clone(), before.clone());
        let read = move || crate::fc::fc_paths(&root, &disks_of(&root, &devices), &known);
        crate::fc::bounded(read).await.unwrap_or(before)
    }

    /// 볼륨 그룹의 장치 `devices`에 FC 경로가 둘 이상인데 묶이지 않은 LUN이 있는지. 제때 읽지 못하면 아니라고 본다.
    async fn fc_unbundled(&self, devices: &[String]) -> bool {
        let (root, devices) = (self.root.clone(), devices.to_vec());
        let read = move || crate::fc::unbundled(&root, &disks_of(&root, &devices));
        crate::fc::bounded(read).await.unwrap_or(false)
    }

    /// 볼륨 그룹의 장치 `devices`를 이미 쓰고 있는지. 제때 읽지 못하면 그렇다고 본다.
    async fn held(&self, devices: &[String]) -> bool {
        let (root, devices) = (self.root.clone(), devices.to_vec());
        let read = move || crate::fc::held(&root, &disks_of(&root, &devices));
        crate::fc::bounded(read).await.unwrap_or(true)
    }

    /// 볼륨 그룹의 장치 `devices`가 묶이지 않은 FC LUN이면 multipathd를 켜고 묶일 때까지 `wait`만큼 기다린다: 그 전에 볼륨 그룹을
    /// 시작하면 경로 하나를 쥐어 묶지 못한다. 이미 쓰는 볼륨 그룹이면 기다리지 않는다. 묶이지 않았으면 까닭을 돌려준다.
    pub async fn bundle_fc(&self, devices: &[String], wait: Duration) -> Result<(), String> {
        if !self.fc_unbundled(devices).await {
            return Ok(());
        }
        self.ensure_multipath().await?;
        if !self.held(devices).await {
            for _ in 0..30 {
                tokio::time::sleep(wait / 30).await;
                if !self.fc_unbundled(devices).await {
                    return Ok(());
                }
            }
        }
        Err("its LUN has more than one FC path but multipathd did not combine them; see `multipath -v3` on the node".into())
    }

    /// 잠금 데몬을 쓰도록 설정하고 부팅 때 켜지게 한다. 켜지는 않는다: 감시 장치를 orbivisord가 쥐고 있으면 wdmd가 뜨지
    /// 못하므로 부르는 쪽이 orbivisord를 멈춘 사이에 켠다([`Self::start_script`]).
    ///
    /// 돌려주는 값은 켤 것이 남았는지다. 관리자가 lvmlockd를 이미 켜 두었으면 아무것도 바꾸지 않는다.
    pub async fn configure_locking(&self, host_id: u16) -> Result<bool, String> {
        if !(1..=2000).contains(&host_id) {
            return Err(format!("host_id {host_id} is not in 1-2000"));
        }
        let path = self.root.join(LVMLOCAL);
        let before = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let ours = before.lines().any(|l| l == MARK);
        let uses = self.uses_lvmlockd().await?;
        if uses && !ours {
            if self.active("lvmlockd.service").await? {
                // dlm은 host_id를 쓰지 않는다.
                if self.active("sanlock.service").await? && self.host_id().await?.is_none() {
                    return Err("lvmlockd already runs on this node but local/host_id is not set in /etc/lvm/lvmlocal.conf; set it yourself (1-2000, different on every host)".into());
                }
                return Ok(false);
            }
            return Err(
                "use_lvmlockd is already set on this node but lvmlockd is not running; start the lock daemons yourself (systemctl enable --now wdmd sanlock lvmlockd)"
                    .into(),
            );
        }
        for unit in LOCK_UNITS {
            if !self.run("systemctl", &["cat", unit]).await?.success() {
                return Err(format!(
                    "{unit} is not installed; install the packages lvm2-lockd and sanlock"
                ));
            }
        }
        if !uses {
            // 이미 정해 둔 번호는 바꾸지 않는다: 다른 호스트가 그 번호를 피해 정했을 수 있다.
            let local = match self.host_id().await? {
                Some(_) => String::new(),
                None => format!("local {{\n\thost_id = {host_id}\n}}\n"),
            };
            let gap = if before.is_empty() || before.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            replace(
                &path,
                &format!("{before}{gap}{MARK}\n{local}global {{\n\tuse_lvmlockd = 1\n}}\n"),
            )?;
            if let Err(e) = self.run_ok("lvmconfig", &["--validate"]).await {
                replace(&path, &before)?;
                return Err(format!("the new LVM settings are not valid: {e}"));
            }
        }
        let mut enable = vec!["enable"];
        enable.extend(LOCK_UNITS);
        self.run_ok("systemctl", &enable).await?;
        for unit in LOCK_UNITS {
            if !self.active(unit).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// orbivisord(`unit`)를 멈춘 사이에 잠금 데몬을 켜는 셸 명령. 데몬이 뜨지 못해도 orbivisord는 늘 다시 켠다.
    pub fn start_script(systemctl: &Path, unit: &str) -> String {
        let ctl = systemctl.display();
        let locks = LOCK_UNITS.join(" ");
        format!("{ctl} stop {unit}; timeout 60 {ctl} start {locks}; {ctl} start {unit}")
    }

    /// 잠금 데몬이 모두 도는지. 아니면 돌지 않는 것과 볼 곳을 알린다.
    pub async fn check_locking(&self) -> Result<(), String> {
        self.check_units(&LOCK_UNITS).await
    }

    /// 있는 볼륨 그룹을 바꿀 수 있는지. dlm이면 sanlock과 wdmd가 없다.
    pub(crate) async fn check_lvmlockd(&self) -> Result<(), String> {
        self.check_units(&LOCK_UNITS[2..]).await
    }

    async fn check_units(&self, units: &[&str]) -> Result<(), String> {
        for unit in units {
            if !self.active(unit).await? {
                return Err(format!(
                    "{unit} did not start; see `journalctl -u {unit}` on the node"
                ));
            }
        }
        if !self.uses_lvmlockd().await? {
            return Err("use_lvmlockd is not set in the LVM settings".into());
        }
        Ok(())
    }

    /// 경로가 둘 이상인 iSCSI·FC LUN을 위해 multipathd를 켠다. 돌고 있으면 아무것도 하지 않고, 설정 파일이 있는데 꺼져 있으면
    /// 관리자가 끈 것으로 본다. 방금 켰는지를 돌려준다.
    pub async fn ensure_multipath(&self) -> Result<bool, String> {
        const UNIT: &str = "multipathd.service";
        if self.active(UNIT).await? {
            return Ok(false);
        }
        if !self.run("systemctl", &["cat", UNIT]).await?.success() {
            return Err(
                "multipathd is not installed; install device-mapper-multipath (Debian and Ubuntu: multipath-tools)"
                    .into(),
            );
        }
        let conf = self.root.join(MULTIPATH_CONF);
        match std::fs::read_to_string(&conf) {
            Ok(text) if text != MULTIPATH_TEXT => {
                return Err(format!(
                    "/{MULTIPATH_CONF} exists but multipathd is not running; start it with `systemctl enable --now multipathd`"
                ));
            }
            // 앞에서 우리가 쓰고 켜지 못한 것
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => replace(&conf, MULTIPATH_TEXT)?,
            Err(e) => return Err(format!("cannot read {}: {e}", conf.display())),
        }
        self.run_ok("modprobe", &["dm-multipath"]).await?;
        self.run_ok("systemctl", &["enable", "--now", UNIT]).await?;
        Ok(true)
    }
}

/// 볼륨 그룹의 장치 `devices` 아래의 디스크
fn disks_of(root: &Path, devices: &[String]) -> Vec<String> {
    let net = crate::NetFs::under(root);
    devices
        .iter()
        .flat_map(|d| crate::hostcheck::pv_disks(&net, d))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ceph::FakeRunner;

    struct Host {
        dir: tempfile::TempDir,
        runner: Arc<FakeRunner>,
        san: SanHost,
    }

    impl Host {
        /// 잠금을 쓰지 않는 새 노드: 꾸러미는 있고 유닛은 꺼져 있다.
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("etc/lvm")).unwrap();
            let runner = Arc::new(FakeRunner::new());
            runner.reply(
                "lvmconfig --typeconfig full global/use_lvmlockd",
                CmdOutput::ok("use_lvmlockd=0\n"),
            );
            runner.reply(
                "lvmconfig --typeconfig current local/host_id",
                CmdOutput::fail(5, "Configuration node local/host_id not found"),
            );
            runner.reply("systemctl is-active", CmdOutput::fail(3, ""));
            let san = SanHost::new(runner.clone(), dir.path());
            Self { dir, runner, san }
        }

        fn lvmlocal(&self) -> String {
            std::fs::read_to_string(self.dir.path().join(LVMLOCAL)).unwrap_or_default()
        }

        fn called(&self, prefix: &str) -> bool {
            self.runner.calls().iter().any(|c| c.starts_with(prefix))
        }
    }

    #[tokio::test]
    async fn a_new_node_gets_its_lock_settings() {
        let h = Host::new();
        std::fs::write(h.dir.path().join(LVMLOCAL), "# mine").unwrap();
        assert_eq!(h.san.configure_locking(7).await, Ok(true));
        assert_eq!(
            h.lvmlocal(),
            format!(
                "# mine\n{MARK}\nlocal {{\n\thost_id = 7\n}}\nglobal {{\n\tuse_lvmlockd = 1\n}}\n"
            )
        );
        assert!(h.called("systemctl enable wdmd.service sanlock.service lvmlockd.service"));
        // orbivisord가 감시 장치를 쥐고 있을 수 있어 여기서는 켜지 않는다.
        assert!(!h.called("systemctl start") && !h.called("systemctl enable --now"));
    }

    #[tokio::test]
    async fn an_existing_host_id_is_kept() {
        let h = Host::new();
        h.runner.reply(
            "lvmconfig --typeconfig current local/host_id",
            CmdOutput::ok("host_id=3\n"),
        );
        assert_eq!(h.san.configure_locking(7).await, Ok(true));
        assert_eq!(
            h.lvmlocal(),
            format!("{MARK}\nglobal {{\n\tuse_lvmlockd = 1\n}}\n")
        );
    }

    #[tokio::test]
    async fn settings_made_by_the_administrator_are_left_alone() {
        let h = Host::new();
        h.runner.reply(
            "lvmconfig --typeconfig full global/use_lvmlockd",
            CmdOutput::ok("use_lvmlockd=1\n"),
        );
        let error = h.san.configure_locking(7).await.unwrap_err();
        assert!(error.contains("lvmlockd is not running"), "{error}");
        h.runner.reply("systemctl is-active", CmdOutput::ok(""));
        let error = h.san.configure_locking(7).await.unwrap_err();
        assert!(error.contains("host_id is not set"), "{error}");
        h.runner.reply(
            "lvmconfig --typeconfig current local/host_id",
            CmdOutput::ok("host_id=3\n"),
        );
        assert_eq!(h.san.configure_locking(7).await, Ok(false));
        assert_eq!(h.lvmlocal(), "");
        assert!(!h.called("systemctl enable"));
    }

    /// 앞 시도가 설정만 쓰고 끝났으면 다시 덧붙이지 않고 이어서 한다.
    #[tokio::test]
    async fn a_second_try_continues() {
        let h = Host::new();
        h.san.configure_locking(7).await.unwrap();
        let written = h.lvmlocal();
        h.runner.reply(
            "lvmconfig --typeconfig full global/use_lvmlockd",
            CmdOutput::ok("use_lvmlockd=1\n"),
        );
        assert_eq!(h.san.configure_locking(7).await, Ok(true));
        assert_eq!(h.lvmlocal(), written);
    }

    #[tokio::test]
    async fn invalid_settings_are_taken_back() {
        let h = Host::new();
        std::fs::write(h.dir.path().join(LVMLOCAL), "broken {\n").unwrap();
        h.runner
            .reply("lvmconfig --validate", CmdOutput::fail(5, "Parse error"));
        let error = h.san.configure_locking(7).await.unwrap_err();
        assert!(error.contains("Parse error"), "{error}");
        assert_eq!(h.lvmlocal(), "broken {\n");
        assert!(!h.called("systemctl enable"));
    }

    #[tokio::test]
    async fn missing_packages_are_named_before_anything_changes() {
        let h = Host::new();
        h.runner
            .reply("systemctl cat sanlock.service", CmdOutput::fail(1, ""));
        let error = h.san.configure_locking(7).await.unwrap_err();
        assert!(error.contains("lvm2-lockd and sanlock"), "{error}");
        assert_eq!(h.lvmlocal(), "");
        assert!(h.san.configure_locking(0).await.is_err());
        assert!(h.san.configure_locking(2001).await.is_err());
    }

    #[test]
    fn orbivisord_starts_again_even_when_a_lock_daemon_does_not() {
        assert_eq!(
            SanHost::start_script(Path::new("/usr/bin/systemctl"), "orbivisord.service"),
            "/usr/bin/systemctl stop orbivisord.service; timeout 60 /usr/bin/systemctl start wdmd.service sanlock.service lvmlockd.service; /usr/bin/systemctl start orbivisord.service"
        );
    }

    #[tokio::test]
    async fn the_state_needs_the_setting_and_the_daemon() {
        let h = Host::new();
        assert_eq!(h.san.state().await, Ok(SanNodeState::default()));
        assert!(h.san.check_locking().await.is_err());
        h.runner.reply("systemctl is-active", CmdOutput::ok(""));
        // 기능과 상관없이 늘 읽으므로 NVMe 연결의 키도 가린다.
        let key = h.dir.path().join("sys/class/nvme/nvme0/dhchap_secret");
        std::fs::create_dir_all(key.parent().unwrap()).unwrap();
        std::fs::write(&key, "DHHC-1").unwrap();
        assert!(!h.san.state().await.unwrap().locking);
        let mode = std::os::unix::fs::PermissionsExt::mode(&key.metadata().unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600);
        h.runner.reply(
            "lvmconfig --typeconfig full global/use_lvmlockd",
            CmdOutput::ok("use_lvmlockd=1\n"),
        );
        h.runner.reply(
            "lvmconfig --typeconfig current local/host_id",
            CmdOutput::ok("host_id=3\n"),
        );
        assert_eq!(
            h.san.state().await,
            Ok(SanNodeState {
                locking: true,
                host_id: Some(3),
                ..Default::default()
            })
        );
        assert_eq!(h.san.check_locking().await, Ok(()));
    }

    #[tokio::test]
    async fn multipath_is_set_up_once() {
        let h = Host::new();
        let conf = h.dir.path().join(MULTIPATH_CONF);
        // 켜지 못했으면 다음에 이어서 한다.
        h.runner.reply(
            "systemctl enable --now multipathd",
            CmdOutput::fail(1, "Failed to start"),
        );
        let error = h.san.ensure_multipath().await.unwrap_err();
        assert!(error.contains("Failed to start"), "{error}");
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), MULTIPATH_TEXT);
        h.runner
            .reply("systemctl enable --now multipathd", CmdOutput::ok(""));
        assert_eq!(h.san.ensure_multipath().await, Ok(true));
    }

    /// 파티션 `sdb1`에 볼륨 그룹이 있고 LUN의 두 경로가 묶이지 않았다.
    #[tokio::test]
    async fn loose_fc_paths_of_the_vg_turn_multipathd_on() {
        let h = Host::new();
        let root = h.dir.path();
        let write = |path: String, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let block = root.join("sys/class/block");
        std::fs::create_dir_all(&block).unwrap();
        for (n, disk) in [(1, "sdb"), (2, "sdc")] {
            let at = format!("sys/devices/host{n}/rport-{n}:0-0/{n}:0:0:0");
            write(format!("{at}/wwid"), "naa.aa\n");
            write(format!("{at}/state"), "running\n");
            write(format!("{at}/block/{disk}/{disk}1/partition"), "1\n");
            write(
                format!("sys/class/fc_host/host{n}/port_name"),
                "0x500143800000000a",
            );
            write(
                format!("sys/class/fc_host/host{n}/node_name"),
                "0x500143800000000b",
            );
            write(format!("sys/class/fc_host/host{n}/port_state"), "Online");
            let remote = format!("sys/class/fc_remote_ports/rport-{n}:0-0/port_name");
            write(remote, &format!("0x500600000000000{n}"));
            let link = std::os::unix::fs::symlink::<PathBuf, PathBuf>;
            let real = root.join(&at).join("block").join(disk);
            link(root.join(&at), real.join("device")).unwrap();
            link(
                real.join(format!("{disk}1")),
                block.join(format!("{disk}1")),
            )
            .unwrap();
            link(real, block.join(disk)).unwrap();
        }
        let vg = ["/dev/sdb1".to_string()];
        let wait = Duration::from_millis(30);
        let paths = h.san.fc_paths(vg.to_vec(), Vec::new()).await;
        assert_eq!(paths.len(), 2, "{paths:?}");
        // 다른 LUN을 쓰는 볼륨 그룹 때문에 켜지 않는다.
        assert_eq!(h.san.bundle_fc(&["/dev/sdx".into()], wait).await, Ok(()));
        assert!(!h.called("systemctl enable"));
        let error = h.san.bundle_fc(&vg, wait).await.unwrap_err();
        assert!(error.contains("did not combine"), "{error}");
        assert!(h.called("systemctl enable --now multipathd"));
        // 이미 도는 multipathd가 막 묶는 중이다.
        h.runner.reply("systemctl is-active", CmdOutput::ok(""));
        let long = Duration::from_secs(3);
        let combine = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            write("sys/class/block/dm-0/dm/uuid".into(), "mpath-3600\n");
            write("sys/class/block/sdb/holders/dm-0".into(), "");
        };
        let (done, ()) = tokio::join!(h.san.bundle_fc(&vg, long), combine);
        assert_eq!(done, Ok(()));
        assert!(!h.san.held(&vg).await);
        // 볼륨 그룹이 경로 하나를 쥐었으면 기다려도 묶이지 않는다.
        write("sys/class/block/dm-0/dm/uuid".into(), "LVM-x\n");
        let hour = Duration::from_secs(3600);
        assert!(h.san.bundle_fc(&vg, hour).await.is_err());
    }

    #[tokio::test]
    async fn a_multipath_choice_of_the_administrator_is_kept() {
        let h = Host::new();
        let conf = h.dir.path().join(MULTIPATH_CONF);
        // 돌고 있으면 보지도 쓰지도 않는다.
        h.runner.reply("systemctl is-active", CmdOutput::ok(""));
        assert_eq!(h.san.ensure_multipath().await, Ok(false));
        assert!(!conf.exists());
        // 설정은 있는데 꺼 두었다.
        h.runner
            .reply("systemctl is-active", CmdOutput::fail(3, ""));
        std::fs::write(&conf, "defaults {}\n").unwrap();
        let error = h.san.ensure_multipath().await.unwrap_err();
        assert!(
            error.contains("systemctl enable --now multipathd"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), "defaults {}\n");
        // 꾸러미가 없다.
        std::fs::remove_file(&conf).unwrap();
        h.runner
            .reply("systemctl cat multipathd", CmdOutput::fail(1, ""));
        let error = h.san.ensure_multipath().await.unwrap_err();
        assert!(error.contains("device-mapper-multipath"), "{error}");
        assert!(!conf.exists() && !h.called("systemctl enable"));
    }
}
