//! NVMe/TCP 연결(계획 181 §4.1). nvme-cli 없이 커널의 `/dev/nvme-fabrics`에 옵션 문자열을 쓰고 상태는 sysfs로 읽는다 —
//! 인증 키가 명령 인자에 남지 않는다.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_types::node::{NvmeState, SanPath, SanPathState};
use orbivisor_types::storage::{NvmeTarget, nvme_address};
use uuid::Uuid;

/// 커널·설정 파일의 자리. 시험은 임시 디렉터리를 쓴다.
#[derive(Debug, Clone)]
pub struct NvmeFs {
    pub sys: PathBuf,
    /// `/etc/nvme`(호스트 NQN·id — nvme-cli와 같은 파일)
    pub etc: PathBuf,
    /// `/dev/nvme-fabrics`
    pub fabrics: PathBuf,
}

impl Default for NvmeFs {
    fn default() -> Self {
        Self {
            sys: "/sys".into(),
            etc: "/etc/nvme".into(),
            fabrics: "/dev/nvme-fabrics".into(),
        }
    }
}

/// 풀의 포털 하나와 그것을 푼 주소들
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Portal {
    pub text: String,
    pub addresses: Vec<SocketAddr>,
}

/// 이름 하나를 푸는 데 주는 시간. 풀 확인은 10초 안에 끝나야 한다.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(2);

/// 포털의 호스트 이름을 푼다(커널은 IP만 받는다). 풀리지 않는 포털은 주소가 비어 `down`으로 보인다.
pub async fn resolve(target: &NvmeTarget) -> Vec<Portal> {
    let mut lookups = Vec::new();
    for text in &target.portals {
        let (host, port) = nvme_address(text);
        let find = async move {
            tokio::net::lookup_host((host.as_str(), port))
                .await
                .map(|found| found.collect::<Vec<_>>())
        };
        let task = tokio::spawn(tokio::time::timeout(RESOLVE_TIMEOUT, find));
        lookups.push((text.clone(), task));
    }
    let mut portals = Vec::new();
    for (text, task) in lookups {
        let addresses = match task.await {
            Ok(Ok(Ok(found))) => found,
            other => {
                tracing::debug!(portal = %text, result = ?other, "cannot resolve the nvme portal");
                Vec::new()
            }
        };
        portals.push(Portal { text, addresses });
    }
    portals
}

fn read_trim(path: &Path) -> Option<String> {
    Some(std::fs::read_to_string(path).ok()?.trim().to_string())
}

impl NvmeFs {
    /// 서브시스템 `nqn`에 TCP로 붙은 컨트롤러의 주소와 상태(`/sys/class/nvme/*`)
    fn controllers(&self, nqn: &str) -> Vec<(SocketAddr, SanPathState)> {
        let Ok(entries) = std::fs::read_dir(self.sys.join("class/nvme")) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|e| {
                let read = |name: &str| read_trim(&e.path().join(name));
                if read("transport")? != "tcp" || read("subsysnqn")? != nqn {
                    return None;
                }
                let address = read("address")?;
                let field = |name: &str| {
                    address
                        .split(',')
                        .find_map(|kv| kv.trim().strip_prefix(name)?.strip_prefix('='))
                };
                let ip: IpAddr = field("traddr")?.parse().ok()?;
                let port = field("trsvcid")?.parse().ok()?;
                let state = match read("state")?.as_str() {
                    "live" => SanPathState::Live,
                    "new" | "connecting" | "resetting" => SanPathState::Connecting,
                    _ => SanPathState::Down,
                };
                Some((SocketAddr::new(ip, port), state))
            })
            .collect()
    }

    /// 포털마다의 경로 상태. 같은 포털의 컨트롤러가 여럿이면 가장 좋은 것.
    pub fn state(&self, nqn: &str, portals: &[Portal]) -> NvmeState {
        let controllers = self.controllers(nqn);
        let best = |portal: &Portal| {
            let states: Vec<SanPathState> = controllers
                .iter()
                .filter(|(a, _)| portal.addresses.contains(a))
                .map(|(_, s)| *s)
                .collect();
            [SanPathState::Live, SanPathState::Connecting]
                .into_iter()
                .find(|s| states.contains(s))
                .unwrap_or(SanPathState::Down)
        };
        NvmeState {
            host_nqn: self.host_nqn(),
            paths: portals
                .iter()
                .map(|p| SanPath {
                    portal: p.text.clone(),
                    state: best(p),
                })
                .collect(),
        }
    }

    /// 커널의 NVMe 다중 경로가 켜져 있는지(`nvme_core.multipath`). Rocky 10의 커널은 이 값을 없애고 늘 켠다: 값이 없으면 다중 경로를
    /// 넣은 커널에만 있는 `iopolicy`로 안다. 모듈이 없으면 꺼진 것으로 본다.
    pub fn multipath(&self) -> bool {
        let parameters = self.sys.join("module/nvme_core/parameters");
        match read_trim(&parameters.join("multipath")) {
            Some(v) => v == "Y" || v == "1",
            None => parameters.join("iopolicy").exists(),
        }
    }

    /// 이 노드의 호스트 NQN(배열의 허용 목록에 넣는다). 아직 없으면 없다.
    pub fn host_nqn(&self) -> Option<String> {
        read_trim(&self.etc.join("hostnqn")).filter(|n| !n.is_empty())
    }

    /// 이 노드의 호스트 NQN과 호스트 id. 없으면 만든다 — 커널은 둘이 늘 같은 짝이기를 바라므로 하나만 있어도 있는 것은 그대로 둔다.
    pub fn host_identity(&self) -> Result<(String, String), String> {
        let id = self.read_or_create("hostid", || Uuid::new_v4().to_string())?;
        let nqn = self.read_or_create("hostnqn", || {
            format!("nqn.2014-08.org.nvmexpress:uuid:{id}")
        })?;
        // 커널 옵션 문자열에 들어간다.
        for value in [&id, &nqn] {
            if !value.bytes().all(|c| c.is_ascii_graphic() && c != b',') {
                return Err(format!(
                    "{} has a host name with characters the kernel does not take",
                    self.etc.display()
                ));
            }
        }
        Ok((nqn, id))
    }

    fn read_or_create(&self, name: &str, new: impl Fn() -> String) -> Result<String, String> {
        let path = self.etc.join(name);
        let fail = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
        match std::fs::read_to_string(&path) {
            Ok(text) if !text.trim().is_empty() => return Ok(text.trim().to_string()),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            // 읽지 못한 것을 새 이름으로 덮으면 배열의 허용 목록에서 빠진다.
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        }
        // 풀 확인과 훑어보기가 처음에 함께 와도 먼저 쓴 것 하나만 남는다: 다 쓴 파일을 이름만 붙인다.
        let value = new();
        std::fs::create_dir_all(&self.etc).map_err(fail)?;
        let tmp = self.etc.join(format!(".{name}.{}", Uuid::new_v4()));
        std::fs::write(&tmp, format!("{value}\n")).map_err(fail)?;
        let empty = path.exists();
        let placed = if empty {
            std::fs::rename(&tmp, &path)
        } else {
            std::fs::hard_link(&tmp, &path)
        };
        let _ = std::fs::remove_file(&tmp);
        match placed {
            Ok(()) => Ok(value),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Ok(std::fs::read_to_string(&path)
                    .map_err(fail)?
                    .trim()
                    .to_string())
            }
            Err(e) => Err(fail(e)),
        }
    }

    /// 컨트롤러가 없는 포털마다 붙는다(블로킹 — 닿지 않는 주소는 커널이 몇 분 붙든다). 이미 있는 연결(끊겨서 다시 붙는 중 포함)은
    /// 커널에 맡긴다. 이 서브시스템의 연결이 하나라도
    /// 살아 있으면 성공이고(이름을 풀지 못해 어느 포털인지 몰라도 디스크는 쓸 수 있다), 아니면 첫 오류다. 오류 글에 키를 넣지 않는다.
    pub fn connect(&self, target: &NvmeTarget, portals: &[Portal]) -> Result<(), String> {
        target.validate().map_err(|e| match target.auth {
            // 저장된 비밀을 풀지 못한 노드(계획 172)
            Some(ref a) if a.key.is_empty() => {
                "this node does not have the key that opens the stored nvme key yet".to_string()
            }
            _ => e.to_string(),
        })?;
        let host = self.host_identity()?;
        let have = self.controllers(&target.nqn);
        hide_secrets(&self.sys);
        // 나란히 붙는다: 닿지 않는 포털 하나가 나머지를 늦추지 않는다.
        let errors: Vec<String> = std::thread::scope(|s| {
            let tasks: Vec<_> = portals
                .iter()
                .filter(|p| !have.iter().any(|(a, _)| p.addresses.contains(a)))
                .map(|p| s.spawn(|| self.connect_portal(target, p, &host)))
                .collect();
            tasks
                .into_iter()
                .filter_map(|t| match t.join() {
                    Ok(result) => result.err(),
                    Err(_) => Some("nvme connect panicked".into()),
                })
                .collect()
        });
        self.spread_io(&target.nqn);
        let live = self
            .controllers(&target.nqn)
            .iter()
            .any(|(_, state)| *state == SanPathState::Live);
        match errors.into_iter().next() {
            Some(e) if !live => Err(e),
            _ => Ok(()),
        }
    }

    /// 포털의 주소를 차례로 해 보고 처음 붙은 것에서 멈춘다.
    fn connect_portal(
        &self,
        target: &NvmeTarget,
        portal: &Portal,
        host: &(String, String),
    ) -> Result<(), String> {
        let mut error = format!("cannot resolve the nvme portal {}", portal.text);
        for address in &portal.addresses {
            match self.connect_one(target, *address, host) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    error = format!(
                        "nvme connect to {} failed: {}",
                        portal.text,
                        connect_error(&e)
                    );
                }
            }
        }
        tracing::debug!(%error, "nvme connect failed");
        Err(error)
    }

    fn connect_one(
        &self,
        target: &NvmeTarget,
        address: SocketAddr,
        host: &(String, String),
    ) -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.fabrics)?;
        // 한 번의 write가 요청 하나다.
        file.write_all(connect_options(target, address, host).as_bytes())?;
        // 커널은 만든 컨트롤러(`instance=…`)를 돌려준다. 읽지 않아도 연결은 남지만 오류를 여기서 드러낸다.
        let made = file.read_to_string(&mut String::new());
        hide_secrets(&self.sys);
        made.map(drop)
    }

    /// 경로를 고르게 쓴다: 커널 기본 `numa`는 한 경로만 쓴다. `queue-depth`를 모르는 커널이면 `round-robin`. 실패해도 연결은 된다.
    fn spread_io(&self, nqn: &str) {
        let Ok(entries) = std::fs::read_dir(self.sys.join("class/nvme-subsystem")) else {
            return;
        };
        for dir in entries.flatten().map(|e| e.path()) {
            if read_trim(&dir.join("subsysnqn")).as_deref() != Some(nqn) {
                continue;
            }
            let policy = dir.join("iopolicy");
            // 관리자가 바꾼 값은 그대로 둔다.
            if read_trim(&policy).as_deref() == Some("numa")
                && std::fs::write(&policy, "queue-depth").is_err()
                && let Err(error) = std::fs::write(&policy, "round-robin")
            {
                tracing::warn!(%error, "cannot spread nvme io over the paths");
            }
        }
    }
}

/// `/dev/nvme-fabrics`에 쓰는 옵션 문자열. 값은 모두 검사를 지나 쉼표가 없다.
fn connect_options(target: &NvmeTarget, address: SocketAddr, host: &(String, String)) -> String {
    let mut out = format!(
        "nqn={},transport=tcp,traddr={},trsvcid={},hostnqn={},hostid={}",
        target.nqn,
        address.ip(),
        address.port(),
        host.0,
        host.1
    );
    if let Some(auth) = &target.auth {
        out += &format!(",dhchap_secret={}", auth.key.expose());
        if let Some(mutual) = &auth.mutual {
            out += &format!(",dhchap_ctrl_secret={}", mutual.key.expose());
        }
    }
    out
}

/// 리눅스 `EKEYREJECTED`(맥의 libc에는 없다)
const EKEYREJECTED: i32 = 129;

/// 리눅스 `ENOKEY`(배열은 인증을 바라는데 노드에 키가 없다)
const ENOKEY: i32 = 126;

/// 연결 실패를 운영자의 말로. 오류 번호는 리눅스 6.12의 nvmet-tcp 타깃으로 확인했다.
fn connect_error(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(libc::ENOENT) => "the nvme-tcp kernel module is not loaded".into(),
        Some(libc::ECONNREFUSED) => "connection refused (check the address and the port)".into(),
        Some(ENOKEY) => "the array asks for authentication (give the nvme keys)".into(),
        Some(EKEYREJECTED | libc::EACCES | libc::EPERM) => {
            "authentication failed (check the nvme keys)".into()
        }
        Some(libc::EIO) => {
            "rejected by the array (check the nvme target NQN and that the array allows this node's host NQN)".into()
        }
        _ => e.to_string(),
    }
}

/// 커널은 연결의 인증 키를 sysfs(`sys`)에 누구나 읽게 둔다. `/sys`를 읽는 컨테이너와 다른 프로세스가 보지 못하게 root만 읽게 한다.
pub(crate) fn hide_secrets(sys: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(entries) = std::fs::read_dir(sys.join("class/nvme")) else {
        return;
    };
    for dir in entries.flatten().map(|e| e.path()) {
        for name in ["dhchap_secret", "dhchap_ctrl_secret"] {
            let mode = std::fs::Permissions::from_mode(0o600);
            match std::fs::set_permissions(dir.join(name), mode) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!(error = %e, "cannot hide an nvme key in sysfs");
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::secret::Secret;
    use orbivisor_types::storage::{NvmeAuth, NvmeMutual};

    use super::*;

    const NQN: &str = "nqn.2014-08.org.example:array";
    // 32바이트 0x07과 그 CRC-32
    const KEY: &str = "DHHC-1:01:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwfLJNij:";

    struct Host {
        dir: tempfile::TempDir,
        fs: NvmeFs,
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn host() -> Host {
        let dir = tempfile::tempdir().unwrap();
        let fs = NvmeFs {
            sys: dir.path().join("sys"),
            etc: dir.path().join("etc/nvme"),
            fabrics: dir.path().join("nvme-fabrics"),
        };
        write(&fs.fabrics, "");
        Host { dir, fs }
    }

    impl Host {
        fn controller(&self, name: &str, nqn: &str, address: &str, state: &str) {
            let dir = self.fs.sys.join("class/nvme").join(name);
            for (file, text) in [
                ("transport", "tcp"),
                ("subsysnqn", nqn),
                ("address", address),
                ("state", state),
            ] {
                write(&dir.join(file), &format!("{text}\n"));
            }
        }

        fn sent(&self) -> String {
            std::fs::read_to_string(&self.fs.fabrics).unwrap()
        }
    }

    fn target(portals: &[&str], auth: Option<NvmeAuth>) -> (NvmeTarget, Vec<Portal>) {
        let target = NvmeTarget {
            portals: portals.iter().map(|p| (*p).into()).collect(),
            nqn: NQN.into(),
            auth,
        };
        let portals = target
            .portals
            .iter()
            .map(|p| {
                let (host, port) = nvme_address(p);
                Portal {
                    text: p.clone(),
                    addresses: vec![SocketAddr::new(host.parse().unwrap(), port)],
                }
            })
            .collect();
        (target, portals)
    }

    #[test]
    fn the_keys_of_a_connection_are_readable_by_root_only() {
        use std::os::unix::fs::PermissionsExt;
        let h = host();
        h.controller("nvme1", NQN, "traddr=10.0.0.5,trsvcid=4420", "live");
        let dir = h.fs.sys.join("class/nvme/nvme1");
        for name in ["dhchap_secret", "dhchap_ctrl_secret"] {
            write(&dir.join(name), KEY);
        }
        let (t, p) = target(&["10.0.0.5"], None);
        h.fs.connect(&t, &p).unwrap();
        let mode = |name: &str| {
            let meta = std::fs::metadata(dir.join(name)).unwrap();
            meta.permissions().mode() & 0o777
        };
        assert_eq!(mode("dhchap_secret"), 0o600);
        assert_eq!(mode("dhchap_ctrl_secret"), 0o600);
    }

    #[test]
    fn connects_only_the_missing_portal_and_keeps_the_key_out_of_errors() {
        let h = host();
        h.controller(
            "nvme1",
            NQN,
            "traddr=10.0.0.5,trsvcid=4420,src_addr=10.0.0.9",
            "live",
        );
        // 다른 서브시스템의 같은 주소는 이 풀의 경로가 아니다.
        h.controller("nvme2", "nqn.other", "traddr=10.0.1.5,trsvcid=4420", "live");
        let auth = NvmeAuth {
            key: Secret::new(KEY),
            mutual: None,
        };
        let (t, p) = target(&["10.0.0.5", "10.0.1.5"], Some(auth));
        assert_eq!(h.fs.connect(&t, &p), Ok(()));
        let id = std::fs::read_to_string(h.fs.etc.join("hostid")).unwrap();
        let id = id.trim();
        assert_eq!(
            h.sent(),
            format!(
                "nqn={NQN},transport=tcp,traddr=10.0.1.5,trsvcid=4420,\
                 hostnqn=nqn.2014-08.org.nvmexpress:uuid:{id},hostid={id},dhchap_secret={KEY}"
            )
        );
        let state = h.fs.state(NQN, &p);
        assert!(state.host_nqn.unwrap().ends_with(id));
        assert_eq!(
            state.paths.iter().map(|p| p.state).collect::<Vec<_>>(),
            [SanPathState::Live, SanPathState::Down]
        );

        std::fs::remove_file(&h.fs.fabrics).unwrap();
        // 한 경로라도 살아 있으면 성공이고, 없으면 까닭을 알린다(키는 없이).
        assert_eq!(h.fs.connect(&t, &p), Ok(()));
        h.controller("nvme1", NQN, "traddr=10.0.0.5,trsvcid=4420", "deleting");
        let e = h.fs.connect(&t, &p).unwrap_err();
        assert!(e.contains("10.0.1.5") && e.contains("nvme-tcp"), "{e}");
        assert!(!e.contains("DHHC"), "{e}");
    }

    /// 끊겨서 커널이 다시 붙는 중인 포털에는 또 붙지 않는다.
    #[test]
    fn leaves_a_reconnecting_controller_to_the_kernel() {
        let h = host();
        h.controller("nvme0", NQN, "traddr=fd00::5,trsvcid=4421", "connecting");
        let (t, p) = target(&["[fd00::5]:4421"], None);
        assert_eq!(h.fs.connect(&t, &p), Ok(()));
        assert_eq!(h.sent(), "");
        assert_eq!(h.fs.state(NQN, &p).paths[0].state, SanPathState::Connecting);
    }

    #[test]
    fn sends_both_keys_for_mutual_authentication() {
        let auth = NvmeAuth {
            key: Secret::new(KEY),
            mutual: Some(NvmeMutual {
                key: Secret::new("other"),
            }),
        };
        let (t, _) = target(&["10.0.0.5"], Some(auth));
        let text = connect_options(
            &t,
            "[fd00::5]:4420".parse().unwrap(),
            &("nqn.h".into(), "i".into()),
        );
        assert_eq!(
            text,
            format!(
                "nqn={NQN},transport=tcp,traddr=fd00::5,trsvcid=4420,hostnqn=nqn.h,hostid=i,\
                 dhchap_secret={KEY},dhchap_ctrl_secret=other"
            )
        );
    }

    /// 저장된 키를 풀지 못한 노드는 인증 없이 붙으려 하지 않는다. 검사를 지나지 못한 값은 커널에 쓰지 않는다.
    #[test]
    fn refuses_a_missing_key_and_bad_values() {
        let h = host();
        let auth = NvmeAuth {
            key: Secret::default(),
            mutual: None,
        };
        let (t, p) = target(&["10.0.0.5"], Some(auth));
        assert!(
            h.fs.connect(&t, &p)
                .unwrap_err()
                .contains("stored nvme key")
        );
        let (mut t, p) = target(&["10.0.0.5"], None);
        t.nqn = "nqn.a,hostnqn=nqn.b".into();
        assert!(h.fs.connect(&t, &p).is_err());
        assert_eq!(h.sent(), "");
    }

    #[test]
    fn keeps_the_host_identity_and_rejects_an_unreadable_one() {
        let h = host();
        write(
            &h.fs.etc.join("hostid"),
            "11111111-2222-3333-4444-555555555555\n",
        );
        write(&h.fs.etc.join("hostnqn"), "nqn.mine\n");
        let have = (
            "nqn.mine".to_string(),
            "11111111-2222-3333-4444-555555555555".to_string(),
        );
        assert_eq!(h.fs.host_identity(), Ok(have));
        write(&h.fs.etc.join("hostnqn"), "nqn.a,dhchap_secret=x\n");
        assert!(h.fs.host_identity().is_err());
        // 디렉터리라 읽지 못한다 — 새 이름으로 덮지 않는다.
        std::fs::remove_file(h.fs.etc.join("hostnqn")).unwrap();
        std::fs::create_dir(h.fs.etc.join("hostnqn")).unwrap();
        assert!(h.fs.host_identity().unwrap_err().contains("cannot read"));
        drop(h.dir);
    }

    #[test]
    fn spreads_io_but_keeps_an_admin_choice() {
        let h = host();
        let dir = h.fs.sys.join("class/nvme-subsystem");
        for (name, nqn, policy) in [
            ("nvme-subsys0", NQN, "numa"),
            ("nvme-subsys1", "nqn.other", "numa"),
        ] {
            write(&dir.join(name).join("subsysnqn"), nqn);
            write(&dir.join(name).join("iopolicy"), policy);
        }
        let policy = |name: &str| std::fs::read_to_string(dir.join(name).join("iopolicy")).unwrap();
        h.fs.spread_io(NQN);
        assert_eq!(policy("nvme-subsys0"), "queue-depth");
        assert_eq!(policy("nvme-subsys1"), "numa");
        write(&dir.join("nvme-subsys0/iopolicy"), "round-robin");
        h.fs.spread_io(NQN);
        assert_eq!(policy("nvme-subsys0"), "round-robin");
        let parameters = h.fs.sys.join("module/nvme_core/parameters");
        assert!(!h.fs.multipath());
        write(&parameters.join("iopolicy"), "numa\n");
        assert!(h.fs.multipath());
        write(&parameters.join("multipath"), "N\n");
        assert!(!h.fs.multipath());
        write(&parameters.join("multipath"), "Y\n");
        assert!(h.fs.multipath());
    }
}
