//! 잠금 모드 맞추기(계획 104 §2.2, Linux + systemd): 클러스터 설정 `lockdown`에 맞춰 SSH·Cockpit·로컬 콘솔 로그인을 끄고,
//! 맞추기 전 상태를 `{data_dir}/lockdown.json`(0600)에 처음 한 번 적어 `off`·비상 해제 때 되돌린다.
//!
//! - 예외 사용자가 없으면 SSH 유닛(Debian `ssh.*`, Rocky `sshd.*`)을 `disable --now`한다. 있으면 켜 둔 채 드롭인
//!   `/etc/ssh/sshd_config.d/00-orbivisor-lockdown.conf`(`AllowUsers`·`PermitRootLogin no`)를 쓰고 `sshd -t`가 통과하면
//!   reload한다(실패하면 드롭인을 지우고 오류로 알린다). 적용은 `sshd -T`로 확인한다.
//! - Cockpit(`cockpit.socket`·`cockpit.service`)은 있으면 `disable --now`한다.
//! - `strict`는 getty 템플릿(`getty@`·`autovt@`·`serial-getty@`)을 mask하고 도는 인스턴스를 멈춘다.
//! - 비상 해제 표시 `{data_dir}/lockdown-release`가 있으면 따르지 않고 처음 상태로 둔다(`overridden`).
//!
//! 명령과 뿌리 경로는 [`LockdownEnv`]로 바꿀 수 있다(시험은 가짜 `systemctl`·`sshd`·`getent` 셸 스크립트).

use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_types::lockdown::{
    CockpitState, ConsoleState, LockdownMode, LockdownSettings, NodeLockdown, SshState,
};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use serde::{Deserialize, Serialize};

/// `{etc}` 아래 sshd 드롭인. `00-`이라 sshd가 먼저 읽는다(sshd는 처음 값이 이긴다).
const DROP_IN: &str = "ssh/sshd_config.d/00-orbivisor-lockdown.conf";
/// 로그인 경고문 sshd 드롭인(계획 127)
const BANNER_DROP_IN: &str = "ssh/sshd_config.d/00-orbivisor-banner.conf";
/// 경고문을 쓰기 전의 `/etc/issue`·`/etc/issue.net`을 두는 곳(`{data_dir}` 아래, 끄면 되돌린다)
const BANNER_ORIGINALS: &str = "banner-originals";
/// 처음 상태 기록(`{data_dir}` 아래)
pub const STATE_FILE: &str = "lockdown.json";
/// 비상 해제 표시(`{data_dir}` 아래)
const RELEASE_FILE: &str = "lockdown-release";
/// 명령 하나의 시간 한도
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// 로컬 콘솔 로그인 템플릿(`strict`가 mask한다)
const GETTY_TEMPLATES: [&str; 3] = ["getty@.service", "autovt@.service", "serial-getty@.service"];
/// 도는 getty 인스턴스 찾기·멈추기 꼴
const GETTY_PATTERNS: [&str; 3] = ["getty@*", "autovt@*", "serial-getty@*"];
const COCKPIT_UNITS: [&str; 2] = ["cockpit.socket", "cockpit.service"];

/// 맞추기에 쓰는 경로와 명령
#[derive(Debug, Clone)]
pub struct LockdownEnv {
    /// `/etc`(드롭인, mask 링크 `systemd/system/…`)
    pub etc: PathBuf,
    /// 처음 상태 기록과 비상 해제 표시가 있는 데이터 디렉터리
    pub data_dir: PathBuf,
    pub systemctl: PathBuf,
    pub sshd: PathBuf,
    pub getent: PathBuf,
    /// systemd로 부팅했는지 보는 디렉터리(`/run/systemd/system`, `sd_booted`와 같음)
    pub systemd_marker: PathBuf,
}

impl LockdownEnv {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            etc: "/etc".into(),
            data_dir: data_dir.to_path_buf(),
            systemctl: "systemctl".into(),
            sshd: "sshd".into(),
            getent: "getent".into(),
            systemd_marker: "/run/systemd/system".into(),
        }
    }

    fn drop_in(&self) -> PathBuf {
        self.etc.join(DROP_IN)
    }

    fn state_file(&self) -> PathBuf {
        self.data_dir.join(STATE_FILE)
    }

    fn release_file(&self) -> PathBuf {
        self.data_dir.join(RELEASE_FILE)
    }

    /// 비상 해제 중인지
    pub fn released(&self) -> bool {
        self.release_file().exists()
    }

    /// 템플릿이 mask되었는지(`{etc}/systemd/system/<템플릿>` → `/dev/null`)
    fn masked(&self, template: &str) -> bool {
        std::fs::read_link(self.etc.join("systemd/system").join(template))
            .is_ok_and(|t| t == Path::new("/dev/null"))
    }
}

/// 로그인 경고문을 노드의 SSH·콘솔 로그인 앞에 둔다(계획 127): `Some`이면 `/etc/issue`(콘솔 — agetty가 `\`를 풀어
/// 쓰므로 두 번 적는다)·`/etc/issue.net`(SSH)을 쓰고 sshd 드롭인 `Banner /etc/issue.net`을 둔 뒤 `sshd -t`가 통과하면 reload,
/// `None`이면 드롭인을 지우고 처음 파일로 되돌린다. 처음 파일은 처음 쓸 때 한 번 남긴다. 오류는 글로 돌려준다.
pub async fn reconcile_banner(env: &LockdownEnv, text: Option<&str>) -> Vec<String> {
    let mut node = Node::new(env);
    let drop_in = env.etc.join(BANNER_DROP_IN);
    let originals = env.data_dir.join(BANNER_ORIGINALS);
    let files = [("issue", true), ("issue.net", false)];
    match text {
        Some(text) => {
            let mut body = text.replace("\r\n", "\n");
            if !body.ends_with('\n') {
                body.push('\n');
            }
            if !originals.exists() {
                let kept = std::fs::create_dir_all(&originals).and_then(|()| {
                    for (name, _) in files {
                        let path = env.etc.join(name);
                        // 꾸러미 파일을 가리키는 링크면 링크를 남긴다(그 파일을 덮지 않고 링크를 되살린다).
                        if let Ok(target) = std::fs::read_link(&path) {
                            write_private(
                                &originals.join(format!("{name}.link")),
                                target.as_os_str().as_encoded_bytes(),
                            )?;
                            continue;
                        }
                        match std::fs::read(&path) {
                            Ok(bytes) => write_private(&originals.join(name), &bytes)?,
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(e) => return Err(e),
                        }
                    }
                    Ok(())
                });
                if let Err(e) = kept {
                    node.errors
                        .push(format!("cannot keep the original issue files: {e}"));
                    return node.errors;
                }
            }
            for (name, console) in files {
                let shown = if console {
                    body.replace('\\', "\\\\")
                } else {
                    body.clone()
                };
                let path = env.etc.join(name);
                if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
                    && std::fs::read_to_string(&path).is_ok_and(|t| t == shown)
                {
                    continue;
                }
                if let Err(e) = replace_file(&path, shown.as_bytes()) {
                    node.errors
                        .push(format!("cannot write {}: {e}", path.display()));
                }
            }
            let conf = format!(
                "# Managed by orbivisord (login notice). Do not edit: it is rewritten and removed by orbivisord.\n\
                 Banner {}\n",
                env.etc.join("issue.net").display()
            );
            if std::fs::read_to_string(&drop_in).is_ok_and(|t| t == conf) {
                return node.errors;
            }
            let written = drop_in
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&drop_in, &conf));
            if let Err(e) = written {
                node.errors
                    .push(format!("cannot write {}: {e}", drop_in.display()));
                return node.errors;
            }
            if let Err(e) = run(&env.sshd, &["-t"]).await {
                let _ = std::fs::remove_file(&drop_in);
                node.errors.push(format!(
                    "sshd rejects the banner drop-in, so it was removed: {e}"
                ));
                return node.errors;
            }
            node.reload_ssh().await;
        }
        None => {
            let had = match std::fs::remove_file(&drop_in) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => {
                    node.errors
                        .push(format!("cannot remove {}: {e}", drop_in.display()));
                    false
                }
            };
            if originals.exists() {
                for (name, _) in files {
                    let kept = originals.join(name);
                    let path = env.etc.join(name);
                    let link = std::fs::read(originals.join(format!("{name}.link")));
                    let restored = match (link, std::fs::read(&kept)) {
                        (Ok(target), _) => {
                            let target = std::ffi::OsString::from_vec(target);
                            let tmp = tmp_beside(&path);
                            let _ = std::fs::remove_file(&tmp);
                            std::os::unix::fs::symlink(&target, &tmp)
                                .and_then(|()| std::fs::rename(&tmp, &path))
                        }
                        (_, Ok(bytes)) => replace_file(&path, &bytes),
                        (_, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                            std::fs::remove_file(&path).or_else(|e| {
                                if e.kind() == std::io::ErrorKind::NotFound {
                                    Ok(())
                                } else {
                                    Err(e)
                                }
                            })
                        }
                        (_, Err(e)) => Err(e),
                    };
                    if let Err(e) = restored {
                        node.errors
                            .push(format!("cannot restore {}: {e}", path.display()));
                    }
                }
                if node.errors.is_empty() {
                    let _ = std::fs::remove_dir_all(&originals);
                }
            }
            if had {
                node.reload_ssh().await;
            }
        }
    }
    node.errors
}

/// 클러스터 설정의 로그인 경고문 가운데 노드에도 보일 글(계획 127). 읽지 못하면 Err.
pub fn banner_wanted(cluster: &Cluster) -> anyhow::Result<Option<String>> {
    Ok(cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
        .and_then(|s| s.spec.login_notice)
        .filter(|n| n.nodes)
        .map(|n| n.text))
}

/// 맞추기 전 상태(`lockdown.json`)
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct FirstState {
    /// SSH·Cockpit 유닛
    units: Vec<UnitRecord>,
    /// mask되지 않았던 getty 템플릿(되돌릴 때 이것만 unmask한다)
    #[serde(default)]
    getty_templates: Vec<String>,
    /// 돌던 getty 인스턴스(되돌릴 때 다시 띄운다)
    #[serde(default)]
    gettys: Vec<String>,
}

/// 앞 판 확인(계획 179): 기록을 이 판의 자료형으로 풀었다가 다시 적는다.
pub fn recheck(body: &serde_json::Value) -> serde_json::Result<serde_json::Value> {
    orbivisor_types::state_check::rewrite::<FirstState>(body)
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct UnitRecord {
    unit: String,
    enabled: bool,
    active: bool,
}

/// `systemctl show`로 읽은 유닛 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UnitInfo {
    loaded: bool,
    enabled: bool,
    active: bool,
}

/// sshd 드롭인 글
fn drop_in_text(users: &[String]) -> String {
    format!(
        "# Managed by orbivisord (lockdown mode). Do not edit: it is rewritten and removed by orbivisord.\n\
         AllowUsers {}\n\
         PermitRootLogin no\n",
        users.join(" ")
    )
}

/// `sshd -T` 출력이 드롭인을 따르는지: `permitrootlogin no`이고 `allowusers`가 예외 사용자와 같다.
fn sshd_applies(effective: &str, users: &[String]) -> bool {
    let mut root_off = false;
    let mut allowed: Vec<&str> = Vec::new();
    for line in effective.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("permitrootlogin") => root_off = words.next() == Some("no"),
            Some("allowusers") => allowed.extend(words),
            _ => {}
        }
    }
    allowed.sort_unstable();
    allowed.dedup();
    let mut want: Vec<&str> = users.iter().map(String::as_str).collect();
    want.sort_unstable();
    root_off && allowed == want
}

/// 명령을 부른다. 0으로 끝나면 표준 출력, 아니면 오류 글.
async fn run(bin: &Path, args: &[&str]) -> Result<String, String> {
    let shown = format!("{} {}", bin.display(), args.join(" "));
    let child = tokio::process::Command::new(bin)
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = match tokio::time::timeout(COMMAND_TIMEOUT, child).await {
        Err(_) => return Err(format!("{shown}: timed out")),
        Ok(Err(e)) => return Err(format!("{shown}: {e}")),
        Ok(Ok(out)) => out,
    };
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(format!("{shown}: {} {}", out.status, err.trim()))
}

struct Node<'a> {
    env: &'a LockdownEnv,
    errors: Vec<String>,
}

impl<'a> Node<'a> {
    fn new(env: &'a LockdownEnv) -> Self {
        Self {
            env,
            errors: Vec::new(),
        }
    }

    async fn systemctl(&mut self, args: &[&str]) -> bool {
        match run(&self.env.systemctl, args).await {
            Ok(_) => true,
            Err(e) => {
                self.errors.push(e);
                false
            }
        }
    }

    async fn show(&self, unit: &str) -> Result<UnitInfo, String> {
        let out = run(
            &self.env.systemctl,
            &[
                "show",
                "-p",
                "LoadState",
                "-p",
                "UnitFileState",
                "-p",
                "ActiveState",
                unit,
            ],
        )
        .await?;
        let value = |key: &str| {
            out.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .unwrap_or_default()
                .to_string()
        };
        Ok(UnitInfo {
            loaded: value("LoadState") != "not-found" && !value("LoadState").is_empty(),
            enabled: value("UnitFileState").starts_with("enabled"),
            active: matches!(
                value("ActiveState").as_str(),
                "active" | "activating" | "reloading"
            ),
        })
    }

    /// 있는 유닛만(이름, 상태)
    async fn present(&mut self, units: &[&str]) -> Vec<(String, UnitInfo)> {
        let mut out = Vec::new();
        for u in units {
            match self.show(u).await {
                Ok(info) if info.loaded => out.push((u.to_string(), info)),
                Ok(_) => {}
                Err(e) => self.errors.push(e),
            }
        }
        out
    }

    /// SSH 유닛: Debian은 `ssh.service`·`ssh.socket`, 아니면(Rocky) `sshd.*`. Debian의 `sshd.service`는 켜 있을 때만 있는
    /// 별칭이라 `ssh.service`를 먼저 본다.
    async fn ssh_units(&mut self) -> Vec<(String, UnitInfo)> {
        let debian = matches!(self.show("ssh.service").await, Ok(i) if i.loaded);
        if debian {
            self.present(&["ssh.service", "ssh.socket"]).await
        } else {
            self.present(&["sshd.service", "sshd.socket"]).await
        }
    }

    async fn active_gettys(&mut self) -> Vec<String> {
        let mut args = vec![
            "list-units",
            "--plain",
            "--no-legend",
            "--full",
            "--state=active",
        ];
        args.extend(GETTY_PATTERNS);
        match run(&self.env.systemctl, &args).await {
            Ok(out) => out
                .lines()
                .filter_map(|l| l.split_whitespace().next())
                .map(str::to_string)
                .collect(),
            Err(e) => {
                self.errors.push(e);
                Vec::new()
            }
        }
    }

    /// 처음 상태를 한 번 적는다(이미 있으면 그대로). 적지 못하면 거짓(아무것도 바꾸지 않는다).
    async fn record_first_state(&mut self) -> bool {
        let path = self.env.state_file();
        if path.exists() {
            return true;
        }
        let errors = self.errors.len();
        let mut units = self.ssh_units().await;
        units.extend(self.present(&COCKPIT_UNITS).await);
        let gettys = self.active_gettys().await;
        if self.errors.len() > errors {
            return false;
        }
        let state = FirstState {
            units: units
                .into_iter()
                .map(|(unit, i)| UnitRecord {
                    unit,
                    enabled: i.enabled,
                    active: i.active,
                })
                .collect(),
            getty_templates: GETTY_TEMPLATES
                .iter()
                .filter(|t| !self.env.masked(t))
                .map(|t| t.to_string())
                .collect(),
            gettys,
        };
        let text = serde_json::to_vec_pretty(&state).expect("serializable");
        match write_private(&path, &text) {
            Ok(()) => true,
            Err(e) => {
                self.errors
                    .push(format!("cannot record {}: {e}", path.display()));
                false
            }
        }
    }

    fn first_state(&mut self) -> Option<FirstState> {
        let path = self.env.state_file();
        let text = match std::fs::read(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                self.errors
                    .push(format!("cannot read {}: {e}", path.display()));
                return None;
            }
        };
        match serde_json::from_slice(&text) {
            Ok(s) => Some(s),
            Err(e) => {
                self.errors
                    .push(format!("cannot read {}: {e}", path.display()));
                None
            }
        }
    }

    /// 드롭인을 지운다. 있었으면 참.
    fn remove_drop_in(&mut self) -> bool {
        match std::fs::remove_file(self.env.drop_in()) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                self.errors.push(format!(
                    "cannot remove {}: {e}",
                    self.env.drop_in().display()
                ));
                false
            }
        }
    }

    /// 도는 SSH 서비스에 설정을 다시 읽힌다.
    async fn reload_ssh(&mut self) {
        let units = self.ssh_units().await;
        for (unit, info) in units {
            if unit.ends_with(".service") && info.active {
                self.systemctl(&["reload", &unit]).await;
            }
        }
    }

    /// 처음 상태로 되돌린다(설계 §2.2 `off`): 드롭인을 지우고, 기록에 enabled·active였던 유닛만 enable·start, mask한 getty
    /// 템플릿을 unmask하고 돌던 getty를 띄운다. 다 되면 기록을 지운다. 기록이 없으면 드롭인만 지운다.
    async fn restore(&mut self) {
        let removed = self.remove_drop_in();
        let errors = self.errors.len();
        let Some(first) = self.first_state() else {
            if removed {
                self.reload_ssh().await;
            }
            return;
        };
        let templates: Vec<&str> = first
            .getty_templates
            .iter()
            .map(String::as_str)
            .filter(|t| self.env.masked(t))
            .collect();
        if !templates.is_empty() {
            let mut args = vec!["unmask"];
            args.extend(&templates);
            if self.systemctl(&args).await {
                for g in &first.gettys {
                    self.systemctl(&["start", g]).await;
                }
            }
        }
        for u in &first.units {
            let now = match self.show(&u.unit).await {
                Ok(i) => i,
                Err(e) => {
                    self.errors.push(e);
                    continue;
                }
            };
            if u.enabled && !now.enabled {
                self.systemctl(&["enable", &u.unit]).await;
            }
            if u.active && !now.active {
                self.systemctl(&["start", &u.unit]).await;
            }
        }
        if removed {
            self.reload_ssh().await;
        }
        if self.errors.len() == errors
            && let Err(e) = std::fs::remove_file(self.env.state_file())
        {
            self.errors.push(format!(
                "cannot remove {}: {e}",
                self.env.state_file().display()
            ));
        }
    }

    /// 설정에 맞춘다(`normal`·`strict`). 예외 사용자 가운데 노드에 없는 것을 돌려준다.
    async fn enforce(&mut self, mode: LockdownMode, users: &[String]) -> Vec<String> {
        if !self.record_first_state().await {
            return Vec::new();
        }
        let first = self.first_state().unwrap_or_default();
        // SSH
        let ssh = self.ssh_units().await;
        if users.is_empty() {
            self.remove_drop_in();
            for (unit, info) in &ssh {
                if info.enabled || info.active {
                    self.systemctl(&["disable", "--now", unit]).await;
                }
            }
        } else {
            // 예외 사용자가 있으면 SSH를 처음 상태로 켜 둔다(예외 없는 잠금에서 바꾼 경우).
            for (unit, info) in &ssh {
                let Some(was) = first.units.iter().find(|u| u.unit == *unit) else {
                    continue;
                };
                if was.enabled && !info.enabled {
                    self.systemctl(&["enable", unit]).await;
                }
                if was.active && !info.active {
                    self.systemctl(&["start", unit]).await;
                }
            }
            self.write_drop_in(users).await;
        }
        // Cockpit
        for (unit, info) in self.present(&COCKPIT_UNITS).await {
            if info.enabled || info.active {
                self.systemctl(&["disable", "--now", &unit]).await;
            }
        }
        // 로컬 콘솔
        if mode == LockdownMode::Strict {
            let unmasked: Vec<&str> = GETTY_TEMPLATES
                .into_iter()
                .filter(|t| !self.env.masked(t))
                .collect();
            if !unmasked.is_empty() {
                let mut args = vec!["mask"];
                args.extend(&unmasked);
                self.systemctl(&args).await;
            }
            if !self.active_gettys().await.is_empty() {
                let mut args = vec!["stop"];
                args.extend(GETTY_PATTERNS);
                self.systemctl(&args).await;
            }
        } else {
            // `strict`에서 `normal`로: 잠금이 mask한 템플릿만 되돌린다.
            let masked: Vec<&str> = first
                .getty_templates
                .iter()
                .map(String::as_str)
                .filter(|t| self.env.masked(t))
                .collect();
            if !masked.is_empty() {
                let mut args = vec!["unmask"];
                args.extend(&masked);
                if self.systemctl(&args).await {
                    for g in &first.gettys {
                        self.systemctl(&["start", g]).await;
                    }
                }
            }
        }
        let mut missing = Vec::new();
        for u in users {
            if run(&self.env.getent, &["passwd", u]).await.is_err() {
                missing.push(u.clone());
            }
        }
        missing
    }

    /// 드롭인을 쓰고(같으면 그대로) `sshd -t`가 통과하면 reload한다. 통과하지 못하면 지우고 오류로 알린다.
    async fn write_drop_in(&mut self, users: &[String]) {
        let path = self.env.drop_in();
        let text = drop_in_text(users);
        if std::fs::read_to_string(&path).is_ok_and(|t| t == text) {
            return;
        }
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, &text));
        if let Err(e) = written {
            self.errors
                .push(format!("cannot write {}: {e}", path.display()));
            return;
        }
        if let Err(e) = run(&self.env.sshd, &["-t"]).await {
            let _ = std::fs::remove_file(&path);
            self.errors.push(format!(
                "sshd rejects the lockdown drop-in, so it was removed: {e}"
            ));
            return;
        }
        self.reload_ssh().await;
    }

    /// 지금 상태를 읽는다.
    async fn observe(&mut self, users: &[String]) -> (SshState, CockpitState, ConsoleState) {
        let ssh_on = self.ssh_units().await.iter().any(|(_, i)| i.active);
        let ssh = if !ssh_on {
            SshState::Off
        } else if !users.is_empty() && self.env.drop_in().exists() {
            match run(&self.env.sshd, &["-T"]).await {
                Ok(out) if sshd_applies(&out, users) => SshState::Restricted,
                Ok(_) => {
                    self.errors.push(
                        "sshd does not apply the lockdown drop-in (does sshd_config include sshd_config.d?)"
                            .into(),
                    );
                    SshState::On
                }
                Err(e) => {
                    self.errors.push(e);
                    SshState::On
                }
            }
        } else {
            SshState::On
        };
        let cockpit = self.present(&COCKPIT_UNITS).await;
        let cockpit = if cockpit.is_empty() {
            CockpitState::Absent
        } else if cockpit.iter().any(|(_, i)| i.active) {
            CockpitState::On
        } else {
            CockpitState::Off
        };
        let console = if GETTY_TEMPLATES.iter().all(|t| self.env.masked(t)) {
            ConsoleState::Off
        } else {
            ConsoleState::On
        };
        (ssh, cockpit, console)
    }

    fn error(&self) -> Option<String> {
        (!self.errors.is_empty()).then(|| self.errors.join("; "))
    }
}

/// 같은 디렉터리의 임시 이름(rename이 한 파일 시스템 안에서 일어나게)
fn tmp_beside(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.orbivisor-tmp"))
}

/// 0644 파일로 바꾼다: 옆에 쓰고 rename(반쯤 쓴 파일이 남지 않게, 링크면 링크 자리를 바꾸고 가리키던 파일은 그대로).
fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = tmp_beside(path);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// 0600 파일로 쓴다(이미 있으면 덮어쓴다).
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// 한 번 맞추고 알릴 상태를 돌려준다. 설정이 `off`이고 비상 해제·오류가 없으면 None이다.
pub async fn reconcile(env: &LockdownEnv, want: Option<&LockdownSettings>) -> Option<NodeLockdown> {
    let mode = want.map_or(LockdownMode::Off, |w| w.mode);
    let users: &[String] = want.map_or(&[], |w| &w.exception_users);
    let released = env.released();
    if !env.systemd_marker.is_dir() {
        return (mode != LockdownMode::Off).then(|| NodeLockdown {
            mode,
            ssh: SshState::On,
            cockpit: CockpitState::Absent,
            console: ConsoleState::On,
            missing_users: Vec::new(),
            overridden: released,
            error: Some("this node does not run systemd; lockdown is not enforced".into()),
        });
    }
    let mut node = Node::new(env);
    let mut missing_users = Vec::new();
    let follows = !released && mode != LockdownMode::Off;
    if follows {
        missing_users = node.enforce(mode, users).await;
    } else {
        node.restore().await;
        if !released && node.errors.is_empty() {
            return None;
        }
    }
    let shown: &[String] = if follows { users } else { &[] };
    let (ssh, cockpit, console) = node.observe(shown).await;
    Some(NodeLockdown {
        mode,
        ssh,
        cockpit,
        console,
        missing_users,
        overridden: released,
        error: node.error(),
    })
}

/// 클러스터 설정의 잠금 모드. 읽지 못하면 Err.
pub fn wanted(cluster: &Cluster) -> anyhow::Result<Option<LockdownSettings>> {
    Ok(cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
        .and_then(|s| s.spec.lockdown))
}

/// 위트니스의 한 번(등록 루프가 60초마다 부른다): 맞추고 바뀌었으면 노드 상태에 쓴다.
pub async fn witness_pass(cluster: &Cluster, env: &LockdownEnv) {
    let want = match wanted(cluster) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!(error = %e, "cannot read the lockdown settings");
            return;
        }
    };
    match banner_wanted(cluster) {
        Ok(banner) => {
            for e in reconcile_banner(env, banner.as_deref()).await {
                tracing::warn!(error = %e, "the login notice is not shown on this node");
            }
        }
        Err(e) => tracing::warn!(error = %e, "cannot read the login notice"),
    }
    let report = reconcile(env, want.as_ref()).await;
    let written = crate::bootstrap::update_node_status(cluster, |status| {
        if status.lockdown == report {
            return false;
        }
        status.lockdown = report.clone();
        true
    })
    .await;
    if let Err(e) = written {
        tracing::warn!(error = format!("{e:#}"), "cannot record the lockdown state");
    }
}

/// `orbivisord lockdown release`: 비상 해제 표시를 만들고 곧바로 처음 상태로 되돌린다(API·Raft 없이 노드 혼자).
pub async fn release(env: &LockdownEnv) -> anyhow::Result<()> {
    write_private(&env.release_file(), b"")
        .map_err(|e| anyhow::anyhow!("cannot create {}: {e}", env.release_file().display()))?;
    let mut node = Node::new(env);
    node.restore().await;
    match node.error() {
        None => Ok(()),
        Some(e) => anyhow::bail!("{e}"),
    }
}

/// `orbivisord lockdown resume`: 비상 해제 표시를 지운다(데몬이 다음 회차에 다시 맞춘다).
pub fn resume(env: &LockdownEnv) -> anyhow::Result<()> {
    match std::fs::remove_file(env.release_file()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!(
            "cannot remove {}: {e}",
            env.release_file().display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// 가짜 `systemctl`: 유닛 상태는 `{dir}/units/<유닛>`(`systemctl show` 꼴), mask는 `{etc}/systemd/system`의
    /// `/dev/null` 링크, 부른 인자는 `{dir}/log`에 줄마다 적는다.
    const FAKE_SYSTEMCTL: &str = r#"#!/bin/sh
D="__DIR__"
E="__ETC__"
echo "$*" >> "$D/log"
get() { sed -n "s/^$2=//p" "$D/units/$1"; }
put() { printf 'LoadState=loaded\nUnitFileState=%s\nActiveState=%s\n' "$2" "$3" > "$D/units/$1"; }
cmd=$1; shift
case $cmd in
show)
  for a; do u=$a; done
  if [ -f "$D/units/$u" ]; then cat "$D/units/$u"; else printf 'LoadState=not-found\nUnitFileState=\nActiveState=inactive\n'; fi ;;
list-units)
  for f in "$D"/units/*getty@* "$D"/units/autovt@*; do
    [ -f "$f" ] || continue
    u=$(basename "$f")
    [ "$(get "$u" ActiveState)" = active ] && echo "$u loaded active running Getty"
  done ;;
enable|disable)
  now=0; [ "$1" = --now ] && { now=1; shift; }
  for u; do
    [ -f "$D/units/$u" ] || { echo "no unit $u" >&2; exit 1; }
    a=$(get "$u" ActiveState)
    if [ $cmd = enable ]; then f=enabled; [ $now = 1 ] && a=active; else f=disabled; [ $now = 1 ] && a=inactive; fi
    put "$u" $f $a
  done ;;
start|stop)
  for p; do
    for f in "$D"/units/$p; do
      [ -f "$f" ] || continue
      u=$(basename "$f")
      if [ $cmd = start ]; then a=active; else a=inactive; fi
      put "$u" "$(get "$u" UnitFileState)" $a
    done
  done ;;
mask) mkdir -p "$E/systemd/system"; for u; do ln -sf /dev/null "$E/systemd/system/$u"; done ;;
unmask) for u; do rm -f "$E/systemd/system/$u"; done ;;
reload) ;;
*) echo "unknown $cmd" >&2; exit 1 ;;
esac
"#;

    /// 가짜 `sshd`: `-t`는 `{dir}/sshd-t-fail`이 있으면 실패, `-T`는 드롭인을 소문자로(드롭인이 없거나 `{dir}/sshd-ignores`가
    /// 있으면 — 드롭인을 읽지 않는 sshd — root 로그인 허용).
    const FAKE_SSHD: &str = r#"#!/bin/sh
D="__DIR__"
F="__ETC__/ssh/sshd_config.d/00-orbivisor-lockdown.conf"
echo "sshd $*" >> "$D/log"
case "$1" in
-t) [ -f "$D/sshd-t-fail" ] && { echo "Bad configuration option" >&2; exit 255; }; exit 0 ;;
-T) if [ -f "$F" ] && [ ! -f "$D/sshd-ignores" ]; then grep -v '^#' "$F" | tr 'A-Z' 'a-z'; else echo "permitrootlogin yes"; fi ;;
esac
"#;

    const FAKE_GETENT: &str = r#"#!/bin/sh
case "$2" in admin|ops) echo "$2:x:1000:1000::/home/$2:/bin/sh" ;; *) exit 2 ;; esac
"#;

    struct Fake {
        _tmp: tempfile::TempDir,
        dir: PathBuf,
        env: LockdownEnv,
    }

    impl Fake {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().to_path_buf();
            let etc = dir.join("etc");
            let data = dir.join("data");
            for d in [
                dir.join("units"),
                dir.join("systemd"),
                etc.join("ssh/sshd_config.d"),
                data.clone(),
            ] {
                std::fs::create_dir_all(d).unwrap();
            }
            let script = |name: &str, text: &str| {
                let path = dir.join(name);
                let text = text
                    .replace("__DIR__", dir.to_str().unwrap())
                    .replace("__ETC__", etc.to_str().unwrap());
                std::fs::write(&path, text).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
                path
            };
            let env = LockdownEnv {
                etc: etc.clone(),
                data_dir: data,
                systemctl: script("systemctl", FAKE_SYSTEMCTL),
                sshd: script("sshd", FAKE_SSHD),
                getent: script("getent", FAKE_GETENT),
                systemd_marker: dir.join("systemd"),
            };
            Self {
                _tmp: tmp,
                dir,
                env,
            }
        }

        /// 유닛을 둔다(enabled·active).
        fn unit(&self, name: &str, enabled: bool, active: bool) {
            std::fs::write(
                self.dir.join("units").join(name),
                format!(
                    "LoadState=loaded\nUnitFileState={}\nActiveState={}\n",
                    if enabled { "enabled" } else { "disabled" },
                    if active { "active" } else { "inactive" }
                ),
            )
            .unwrap();
        }

        fn state(&self, name: &str) -> (bool, bool) {
            let text = std::fs::read_to_string(self.dir.join("units").join(name)).unwrap();
            (
                text.contains("UnitFileState=enabled"),
                text.contains("ActiveState=active"),
            )
        }

        /// Rocky: sshd.service(켜짐)·sshd.socket(꺼짐)·cockpit.socket(켜짐)·getty@tty1(돎)
        fn rocky(&self) {
            self.unit("sshd.service", true, true);
            self.unit("sshd.socket", false, false);
            self.unit("cockpit.socket", true, true);
            self.unit("getty@tty1.service", true, true);
        }

        /// Debian: ssh.service(켜짐)·ssh.socket(꺼짐), Cockpit 없음, getty@tty1(돎)
        fn debian(&self) {
            self.unit("ssh.service", true, true);
            self.unit("ssh.socket", false, false);
            self.unit("getty@tty1.service", true, true);
        }

        fn log(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("log"))
                .unwrap_or_default()
                .lines()
                .filter(|l| !l.starts_with("show ") && !l.starts_with("list-units "))
                .map(str::to_string)
                .collect()
        }

        fn clear_log(&self) {
            let _ = std::fs::remove_file(self.dir.join("log"));
        }

        fn drop_in(&self) -> Option<String> {
            std::fs::read_to_string(self.env.drop_in()).ok()
        }

        async fn apply(&self, mode: LockdownMode, users: &[&str]) -> Option<NodeLockdown> {
            let want = LockdownSettings {
                mode,
                exception_users: users.iter().map(|u| u.to_string()).collect(),
            };
            let want = (mode != LockdownMode::Off).then_some(want);
            reconcile(&self.env, want.as_ref()).await
        }
    }

    fn report(
        mode: LockdownMode,
        ssh: SshState,
        cockpit: CockpitState,
        console: ConsoleState,
    ) -> NodeLockdown {
        NodeLockdown {
            mode,
            ssh,
            cockpit,
            console,
            missing_users: vec![],
            overridden: false,
            error: None,
        }
    }

    #[test]
    fn drop_in_names_the_users_and_refuses_root() {
        assert_eq!(
            drop_in_text(&["admin".into(), "ops".into()]),
            "# Managed by orbivisord (lockdown mode). Do not edit: it is rewritten and removed by orbivisord.\n\
             AllowUsers admin ops\n\
             PermitRootLogin no\n"
        );
        let users = ["admin".to_string(), "ops".to_string()];
        assert!(sshd_applies(
            "port 22\npermitrootlogin no\nallowusers admin\nallowusers ops\n",
            &users
        ));
        assert!(sshd_applies(
            "permitrootlogin no\nallowusers ops admin\n",
            &users
        ));
        assert!(!sshd_applies(
            "permitrootlogin yes\nallowusers admin ops\n",
            &users
        ));
        assert!(!sshd_applies(
            "permitrootlogin no\nallowusers admin\n",
            &users
        ));
    }

    /// Rocky·normal·예외 없음: sshd·cockpit을 disable --now하고 콘솔은 그대로, `off`로 처음 상태(sshd·cockpit 켜짐)로
    /// 되돌리고 기록을 지운다.
    #[tokio::test]
    async fn normal_without_exceptions_disables_ssh_and_cockpit_then_off_restores() {
        let f = Fake::new();
        f.rocky();
        let r = f.apply(LockdownMode::Normal, &[]).await;
        assert_eq!(
            r,
            Some(report(
                LockdownMode::Normal,
                SshState::Off,
                CockpitState::Off,
                ConsoleState::On
            ))
        );
        assert_eq!(
            f.log(),
            ["disable --now sshd.service", "disable --now cockpit.socket"]
        );
        let mode = std::fs::metadata(f.env.state_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(f.state("sshd.service"), (false, false));
        // 다시 맞춰도 할 일이 없다. 바깥에서 되살린 sshd는 다시 끈다.
        f.clear_log();
        f.apply(LockdownMode::Normal, &[]).await;
        assert!(f.log().is_empty(), "{:?}", f.log());
        f.unit("sshd.service", true, true);
        f.apply(LockdownMode::Normal, &[]).await;
        assert_eq!(f.log(), ["disable --now sshd.service"]);
        // off: 처음 상태로
        f.clear_log();
        assert_eq!(f.apply(LockdownMode::Off, &[]).await, None);
        assert_eq!(
            f.log(),
            [
                "enable sshd.service",
                "start sshd.service",
                "enable cockpit.socket",
                "start cockpit.socket"
            ]
        );
        assert_eq!(f.state("sshd.service"), (true, true));
        assert_eq!(f.state("sshd.socket"), (false, false));
        assert_eq!(f.state("cockpit.socket"), (true, true));
        assert!(!f.env.state_file().exists());
        // 기록이 없는 off는 아무것도 부르지 않는다.
        f.clear_log();
        assert_eq!(f.apply(LockdownMode::Off, &[]).await, None);
        assert!(f.log().is_empty());
    }

    /// Debian·예외 사용자: ssh.service는 켜 둔 채 드롭인을 쓰고 `sshd -t` 뒤 reload, `sshd -T`로 확인한다. 없는 사용자는
    /// `missing_users`. Cockpit이 없으면 `absent`.
    #[tokio::test]
    async fn exceptions_keep_ssh_with_a_drop_in_on_debian() {
        let f = Fake::new();
        f.debian();
        let r = f
            .apply(LockdownMode::Normal, &["admin", "ghost"])
            .await
            .unwrap();
        assert_eq!(
            r,
            NodeLockdown {
                missing_users: vec!["ghost".into()],
                ..report(
                    LockdownMode::Normal,
                    SshState::Restricted,
                    CockpitState::Absent,
                    ConsoleState::On
                )
            }
        );
        assert_eq!(
            f.drop_in().unwrap(),
            drop_in_text(&["admin".into(), "ghost".into()])
        );
        assert_eq!(f.log(), ["sshd -t", "reload ssh.service", "sshd -T"]);
        assert_eq!(f.state("ssh.service"), (true, true));
        // 같은 드롭인이면 다시 쓰거나 reload하지 않는다.
        f.clear_log();
        f.apply(LockdownMode::Normal, &["admin", "ghost"]).await;
        assert_eq!(f.log(), ["sshd -T"]);
        // 예외를 비우면 ssh를 끄고 드롭인을 지운다. 다시 예외를 주면 처음 상태로 켠다.
        f.clear_log();
        let r = f.apply(LockdownMode::Normal, &[]).await.unwrap();
        assert_eq!(r.ssh, SshState::Off);
        assert!(f.drop_in().is_none());
        assert_eq!(f.log(), ["disable --now ssh.service"]);
        f.clear_log();
        let r = f.apply(LockdownMode::Normal, &["admin"]).await.unwrap();
        assert_eq!(r.ssh, SshState::Restricted);
        assert_eq!(
            f.log(),
            [
                "enable ssh.service",
                "start ssh.service",
                "sshd -t",
                "reload ssh.service",
                "sshd -T"
            ]
        );
        // off: 드롭인을 지우고 reload
        f.clear_log();
        assert_eq!(f.apply(LockdownMode::Off, &[]).await, None);
        assert!(f.drop_in().is_none());
        assert_eq!(f.log(), ["reload ssh.service"]);
    }

    /// `sshd -t`가 거절하면 드롭인을 지우고 오류로 알린다(sshd는 처음 그대로). 드롭인을 읽지 않는 sshd도 오류다.
    #[tokio::test]
    async fn a_rejected_drop_in_is_removed_and_reported() {
        let f = Fake::new();
        f.rocky();
        std::fs::write(f.dir.join("sshd-t-fail"), "").unwrap();
        let r = f.apply(LockdownMode::Normal, &["admin"]).await.unwrap();
        assert!(f.drop_in().is_none());
        assert_eq!(r.ssh, SshState::On);
        let e = r.error.unwrap();
        assert!(e.contains("sshd rejects the lockdown drop-in"), "{e}");
        assert!(e.contains("Bad configuration option"), "{e}");
        assert!(!f.log().iter().any(|l| l.starts_with("reload")));
        assert_eq!(f.state("sshd.service"), (true, true));

        std::fs::remove_file(f.dir.join("sshd-t-fail")).unwrap();
        std::fs::write(f.dir.join("sshd-ignores"), "").unwrap();
        let r = f.apply(LockdownMode::Normal, &["admin"]).await.unwrap();
        assert!(f.drop_in().is_some());
        assert_eq!(r.ssh, SshState::On);
        assert!(r.error.unwrap().contains("does not apply"));
    }

    /// strict: getty 템플릿을 mask하고 도는 getty를 멈춘다. normal로 돌아가면 unmask하고 돌던 getty를 띄운다. 처음부터
    /// mask된 템플릿은 되돌리지 않는다.
    #[tokio::test]
    async fn strict_masks_the_console_and_normal_brings_it_back() {
        let f = Fake::new();
        f.rocky();
        std::fs::create_dir_all(f.env.etc.join("systemd/system")).unwrap();
        std::os::unix::fs::symlink(
            "/dev/null",
            f.env.etc.join("systemd/system/serial-getty@.service"),
        )
        .unwrap();
        let r = f.apply(LockdownMode::Strict, &[]).await.unwrap();
        assert_eq!(r.console, ConsoleState::Off);
        assert_eq!(
            f.log(),
            [
                "disable --now sshd.service",
                "disable --now cockpit.socket",
                "mask getty@.service autovt@.service",
                "stop getty@* autovt@* serial-getty@*"
            ]
        );
        assert_eq!(f.state("getty@tty1.service"), (true, false));
        f.clear_log();
        let r = f.apply(LockdownMode::Normal, &[]).await.unwrap();
        assert_eq!(r.console, ConsoleState::On);
        assert_eq!(
            f.log(),
            [
                "unmask getty@.service autovt@.service",
                "start getty@tty1.service"
            ]
        );
        assert!(f.env.masked("serial-getty@.service"));
        // strict에서 곧바로 off도 콘솔을 되돌린다.
        f.apply(LockdownMode::Strict, &[]).await;
        f.clear_log();
        assert_eq!(f.apply(LockdownMode::Off, &[]).await, None);
        assert_eq!(
            f.log(),
            [
                "unmask getty@.service autovt@.service",
                "start getty@tty1.service",
                "enable sshd.service",
                "start sshd.service",
                "enable cockpit.socket",
                "start cockpit.socket"
            ]
        );
        assert!(f.env.masked("serial-getty@.service"));
        assert!(!f.env.masked("getty@.service"));
    }

    /// 비상 해제: 표시를 만들고 곧바로 처음 상태로. 표시가 있으면 설정을 따르지 않고 `overridden`. resume이 표시를 지우면
    /// 다시 맞춘다.
    #[tokio::test]
    async fn release_restores_and_overrides_until_resume() {
        let f = Fake::new();
        f.rocky();
        f.apply(LockdownMode::Normal, &[]).await;
        assert_eq!(f.state("sshd.service"), (false, false));
        release(&f.env).await.unwrap();
        assert!(f.env.released());
        assert_eq!(f.state("sshd.service"), (true, true));
        assert_eq!(f.state("cockpit.socket"), (true, true));
        assert!(!f.env.state_file().exists());
        f.clear_log();
        let r = f.apply(LockdownMode::Normal, &[]).await.unwrap();
        assert_eq!(
            r,
            NodeLockdown {
                overridden: true,
                ..report(
                    LockdownMode::Normal,
                    SshState::On,
                    CockpitState::On,
                    ConsoleState::On
                )
            }
        );
        assert!(f.log().is_empty(), "{:?}", f.log());
        resume(&f.env).unwrap();
        resume(&f.env).unwrap();
        let r = f.apply(LockdownMode::Normal, &[]).await.unwrap();
        assert!(!r.overridden);
        assert_eq!(r.ssh, SshState::Off);
    }

    /// systemd가 없는 노드: `off`면 알리지 않고, 아니면 오류로 알린다(아무것도 부르지 않는다).
    #[tokio::test]
    async fn without_systemd_lockdown_is_an_error() {
        let mut f = Fake::new();
        f.rocky();
        f.env.systemd_marker = f.dir.join("nope");
        assert_eq!(f.apply(LockdownMode::Off, &[]).await, None);
        let r = f.apply(LockdownMode::Normal, &[]).await.unwrap();
        assert!(r.error.unwrap().contains("systemd"));
        assert!(f.log().is_empty());
        assert!(!f.env.state_file().exists());
    }

    /// 계획 127: 경고문을 `/etc/issue`(콘솔 — `\`를 두 번)·`issue.net`·sshd 드롭인으로 두고, 끄면 처음 파일로 되돌린다.
    #[tokio::test]
    async fn banner_is_written_and_restored() {
        let fake = Fake::new();
        fake.debian();
        let etc = &fake.env.etc;
        std::fs::write(etc.join("issue"), "Debian \\n \\l\n").unwrap();
        let errors = reconcile_banner(&fake.env, Some("Authorized use only. C:\\x")).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            std::fs::read_to_string(etc.join("issue.net")).unwrap(),
            "Authorized use only. C:\\x\n"
        );
        assert_eq!(
            std::fs::read_to_string(etc.join("issue")).unwrap(),
            "Authorized use only. C:\\\\x\n"
        );
        let conf = std::fs::read_to_string(etc.join(BANNER_DROP_IN)).unwrap();
        assert!(conf.contains(&format!("Banner {}", etc.join("issue.net").display())));
        assert!(fake.log().iter().any(|l| l == "reload ssh.service"));
        // sshd가 드롭인을 받지 않으면 지운다.
        std::fs::write(fake.dir.join("sshd-t-fail"), "").unwrap();
        std::fs::remove_file(etc.join(BANNER_DROP_IN)).unwrap();
        let errors = reconcile_banner(&fake.env, Some("x")).await;
        assert!(errors[0].contains("sshd rejects the banner drop-in"));
        assert!(!etc.join(BANNER_DROP_IN).exists());
        // 끄면 처음 파일로(없던 issue.net은 지운다)
        let errors = reconcile_banner(&fake.env, None).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            std::fs::read_to_string(etc.join("issue")).unwrap(),
            "Debian \\n \\l\n"
        );
        assert!(!etc.join("issue.net").exists());
        assert!(!fake.env.data_dir.join(BANNER_ORIGINALS).exists());
        // 꾸러미 파일을 가리키는 링크는 따라가 덮지 않고, 끄면 링크로 되돌린다.
        std::fs::remove_file(fake.dir.join("sshd-t-fail")).unwrap();
        let packaged = fake.dir.join("packaged-issue.net");
        std::fs::write(&packaged, "from the package\n").unwrap();
        std::os::unix::fs::symlink(&packaged, etc.join("issue.net")).unwrap();
        let errors = reconcile_banner(&fake.env, Some("y")).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            std::fs::read_to_string(etc.join("issue.net")).unwrap(),
            "y\n"
        );
        assert_eq!(
            std::fs::read_to_string(&packaged).unwrap(),
            "from the package\n"
        );
        let errors = reconcile_banner(&fake.env, None).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(std::fs::read_link(etc.join("issue.net")).unwrap(), packaged);
    }
}
