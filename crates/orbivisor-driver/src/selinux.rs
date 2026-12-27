//! VM끼리 가르기(계획 98-6): SELinux가 켜진 노드에서 VM QEMU를 `svirt_t`(TCG는 `svirt_tcg_t`)와 VM마다 다른 MCS 범주
//! 두 개(`s0:cA,cB`)로 띄운다. QEMU가 쓰는 것(넘기는 디스크 fd, 실행 디렉터리, UEFI 변수)에는 같은 범주의
//! `svirt_image_t`를, 여러 VM이 읽는 것(읽기 전용 디스크·backing 체인·CD 매체)에는 범주 없는 `svirt_image_t:s0`을 붙인다.
//! 범주가 다르면 같은 `svirt_t`라도 서로의 프로세스·파일에 닿지 못한다.
//!
//! 기본 정책의 virt 모듈에 더해 꾸러미의 정책 모듈(`orbivisor.cil` — opld가 넘긴 fd 쓰기 등)이 있어야 한다. 표시 타입
//! [`POLICY_MARKER`]로 모듈이 들었는지 본다.

use std::os::fd::BorrowedFd;
use std::path::Path;

use uuid::Uuid;

/// 꾸러미 정책 모듈(`packaging/selinux/orbivisor.cil`)이 선언하는 표시 타입
pub const POLICY_MARKER: &str = "orbivisor_policy_t";
/// 시스템 컨테이너의 도메인(계획 175). 꾸러미 모듈이 `container-selinux`가 있는 노드에만 둔다.
pub const CONTAINER_DOMAIN: &str = "orbivisor_container_t";
/// 범주 수(`c0`~`c1023`, targeted 정책)
const CATEGORIES: u16 = 1024;
/// QEMU 실행 파일의 타입: `svirt_t`가 이 타입의 파일로만 들어간다(entrypoint).
const QEMU_EXEC: &str = "system_u:object_r:qemu_exec_t:s0";
const XATTR: &str = "security.selinux";

/// 이 노드에서 VM QEMU를 가르는가
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Mcs {
    /// 가르지 않는다(설정으로 껐거나 SELinux가 꺼졌거나 Linux가 아님)
    #[default]
    Off,
    /// `runcon`으로 띄운다. `tcg`면 `svirt_tcg_t`(JIT에 execmem이 필요하다).
    On {
        runcon: std::path::PathBuf,
        tcg: bool,
    },
    /// SELinux는 켜졌지만 가를 수 없다(정책 모듈이 없음 등): 가르지 않고 띄우며 노드 상태에 까닭을 보인다.
    Unavailable(String),
}

/// VM 하나의 범주 쌍(`a < b`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Categories(pub u16, pub u16);

impl std::fmt::Display for Categories {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "s0:c{},c{}", self.0, self.1)
    }
}

impl Mcs {
    pub fn is_on(&self) -> bool {
        matches!(self, Self::On { .. })
    }

    /// 범주 `c`로 띄울 QEMU 프로세스의 문맥
    pub fn process(&self, c: Categories) -> Option<String> {
        match self {
            Self::On { tcg, .. } => {
                let t = if *tcg { "svirt_tcg_t" } else { "svirt_t" };
                Some(format!("system_u:system_r:{t}:{c}"))
            }
            _ => None,
        }
    }

    /// QEMU를 `runcon <문맥>`으로 감싸는 인자(실행 파일 앞)
    pub fn wrap(&self, c: Option<Categories>) -> Vec<String> {
        match (self, c.and_then(|c| self.process(c))) {
            (Self::On { runcon, .. }, Some(ctx)) => vec![runcon.display().to_string(), ctx],
            _ => Vec::new(),
        }
    }
}

/// 범주 `c`의 VM만 쓰는 파일의 문맥
pub fn private(c: Categories) -> String {
    format!("system_u:object_r:svirt_image_t:{c}")
}

/// 여러 VM이 읽는 파일의 문맥(범주 없음 — 어느 VM이든 닿는다)
pub const SHARED: &str = "system_u:object_r:svirt_image_t:s0";

/// `want`(`[hypervisor] selinux`)이고 SELinux가 켜진 Linux에서 opld가 root이면 가를 수 있는지 본다: `runcon`, 정책의
/// `svirt_t`·꾸러미 모듈, QEMU 실행 파일 `qemu`의 라벨(`qemu_exec_t`가 아니면 붙인다).
pub fn resolve(qemu: &Path, want: bool, tcg: bool) -> Mcs {
    if !want
        || !cfg!(target_os = "linux")
        || !rustix::process::geteuid().is_root()
        || !Path::new("/sys/fs/selinux/enforce").exists()
    {
        return Mcs::Off;
    }
    let Some(runcon) = ["/usr/bin/runcon", "/bin/runcon"]
        .iter()
        .map(Path::new)
        .find(|p| p.exists())
    else {
        return Mcs::Unavailable("runcon (coreutils) is not installed".into());
    };
    let domain = if tcg { "svirt_tcg_t" } else { "svirt_t" };
    if !context_valid(&format!("system_u:system_r:{domain}:s0:c0,c1")) {
        return Mcs::Unavailable(format!(
            "the SELinux policy has no {domain} (the virt policy module is missing)"
        ));
    }
    if !context_valid(&format!("system_u:object_r:{POLICY_MARKER}:s0")) {
        return Mcs::Unavailable(
            "the Orbivisor SELinux policy module is not loaded (semodule -i /usr/share/orbivisor/selinux/orbivisor.cil)"
                .into(),
        );
    }
    if let Err(e) = label_qemu(qemu) {
        return Mcs::Unavailable(format!(
            "cannot label {} as qemu_exec_t: {e}",
            qemu.display()
        ));
    }
    Mcs::On {
        runcon: runcon.into(),
        tcg,
    }
}

/// 정책이 문맥 `ctx`를 아는지(`/sys/fs/selinux/context`에 써 본다)
pub(crate) fn context_valid(ctx: &str) -> bool {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/sys/fs/selinux/context")
        .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{ctx}\0").as_bytes()))
        .is_ok()
}

/// QEMU 실행 파일(링크를 푼 것)이 `qemu_exec_t`가 아니면 붙인다: `svirt_t`는 그 타입의 파일로만 들어간다. 배포판 QEMU
/// (`/usr/bin/qemu-system-*`·`/usr/libexec/qemu-kvm`)는 이미 그렇고, `/opt/qemu`는 꾸러미 모듈의 파일 문맥이 있다.
fn label_qemu(qemu: &Path) -> std::io::Result<()> {
    let real = std::fs::canonicalize(qemu)?;
    let mut buf = [0u8; 256];
    let n = rustix::fs::lgetxattr(&real, XATTR, &mut buf)?;
    let current = String::from_utf8_lossy(&buf[..n]);
    if current.split(':').nth(2) == Some("qemu_exec_t") {
        return Ok(());
    }
    tracing::info!(qemu = %real.display(), from = %current.trim_end_matches('\0'), "labelling the QEMU binary qemu_exec_t for SELinux VM separation");
    set_path(&real, QEMU_EXEC)
}

/// VM `id`의 범주: id에서 셈하고 `taken`(이 노드에서 도는 다른 VM의 것)과 겹치면 다음 쌍
pub fn categories(id: Uuid, taken: &std::collections::HashSet<Categories>) -> Categories {
    let n = u64::from(CATEGORIES);
    let pairs = n * (n - 1) / 2;
    let mut k = (id.as_u128() % u128::from(pairs)) as u64;
    loop {
        let c = pair(k, CATEGORIES);
        if !taken.contains(&c) {
            return c;
        }
        k = (k + 1) % pairs;
    }
}

/// `k`번째 쌍(a < b, 사전 순)
fn pair(k: u64, n: u16) -> Categories {
    let n = u64::from(n);
    let mut k = k;
    let mut a = 0;
    while k >= n - 1 - a {
        k -= n - 1 - a;
        a += 1;
    }
    Categories(a as u16, (a + 1 + k) as u16)
}

/// 도는 QEMU `pid`의 범주(`/proc/<pid>/attr/current`, 가르지 않고 띄웠으면 None)
pub fn categories_of(pid: u32) -> Option<Categories> {
    let ctx = std::fs::read_to_string(format!("/proc/{pid}/attr/current")).ok()?;
    parse_categories(ctx.trim_end_matches(['\0', '\n']))
}

fn parse_categories(ctx: &str) -> Option<Categories> {
    // user:role:type:s0:cA,cB
    let level = ctx.splitn(4, ':').nth(3)?;
    let cats = level.strip_prefix("s0:")?;
    let (a, b) = cats.split_once(',')?;
    Some(Categories(
        a.strip_prefix('c')?.parse().ok()?,
        b.strip_prefix('c')?.parse().ok()?,
    ))
}

/// 연 파일 `fd`에 문맥 `ctx`를 붙인다. 라벨을 두지 못하는 파일 시스템(NFS 등)은 건너뛴다(그 접근은 정책 모듈·불리언이 정한다).
pub fn set_fd(fd: BorrowedFd<'_>, ctx: &str) -> std::io::Result<()> {
    ignore_unsupported(rustix::fs::fsetxattr(
        fd,
        XATTR,
        format!("{ctx}\0").as_bytes(),
        rustix::fs::XattrFlags::empty(),
    ))
}

/// 경로 `path`(링크는 따라가지 않는다)에 문맥 `ctx`를 붙인다.
pub fn set_path(path: &Path, ctx: &str) -> std::io::Result<()> {
    ignore_unsupported(rustix::fs::lsetxattr(
        path,
        XATTR,
        format!("{ctx}\0").as_bytes(),
        rustix::fs::XattrFlags::empty(),
    ))
}

/// 유닉스 소켓을 `path`에 만들어 듣는다. `ctx`(QEMU 프로세스 문맥)가 있으면 그 문맥의 소켓으로 만든다(이 스레드의
/// `sockcreate` — libvirt처럼): 가른 QEMU는 opld 문맥(`unconfined_service_t`)의 소켓을 SCM_RIGHTS로 넘겨받지 못한다
/// (커널이 감사 기록 없이 fd를 버리고 QEMU는 "No file descriptor supplied via SCM_RIGHTS"라 한다).
pub fn bind_listener(
    path: &Path,
    ctx: Option<&str>,
) -> std::io::Result<std::os::unix::net::UnixListener> {
    with_socket_label(ctx, || std::os::unix::net::UnixListener::bind(path))
}

/// `make`가 만드는 소켓에 `ctx`를 붙인다([`bind_listener`]와 같은 까닭).
pub fn with_socket_label<T>(
    ctx: Option<&str>,
    make: impl FnOnce() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let Some(ctx) = ctx else {
        return make();
    };
    // 쓸 때마다 새로 연다(이 파일은 처음 자리에서만 쓰기를 받는다).
    let sockcreate = |value: &str| std::fs::write("/proc/thread-self/attr/sockcreate", value);
    sockcreate(&format!("{ctx}\0"))?;
    // 만들기와 되돌리기 사이에 await가 없어 같은 스레드다.
    let made = make();
    // 빈 문맥이 기본(만드는 프로세스의 문맥)으로 되돌린다.
    let reset = sockcreate("\0");
    let made = made?;
    reset?;
    Ok(made)
}

/// `from`의 문맥을 `to`에 붙인다(바꿔 쓴 vTPM 상태 — 계획 103-5). `from`에 문맥이 없거나 읽지 못하면 아무것도 하지 않는다.
pub fn copy_label(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut buf = [0u8; 256];
    match rustix::fs::lgetxattr(from, XATTR, &mut buf) {
        Ok(n) => ignore_unsupported(rustix::fs::lsetxattr(
            to,
            XATTR,
            &buf[..n],
            rustix::fs::XattrFlags::empty(),
        )),
        Err(_) => Ok(()),
    }
}

/// 디렉터리 `dir`과 그 안(한 단계 — VM 실행·상태 디렉터리는 평평하다)에 문맥 `ctx`를 붙인다.
pub fn set_dir(dir: &Path, ctx: &str) -> std::io::Result<()> {
    set_path(dir, ctx)?;
    for entry in std::fs::read_dir(dir)? {
        set_path(&entry?.path(), ctx)?;
    }
    Ok(())
}

fn ignore_unsupported(r: rustix::io::Result<()>) -> std::io::Result<()> {
    match r {
        // Linux에서는 둘이 같은 값이다.
        Err(e) if e == rustix::io::Errno::OPNOTSUPP || e == rustix::io::Errno::NOTSUP => Ok(()),
        r => r.map_err(Into::into),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn pairs_cover_every_ordered_pair_once() {
        let n = 6u16;
        let total = u64::from(n) * u64::from(n - 1) / 2;
        let all: HashSet<Categories> = (0..total).map(|k| pair(k, n)).collect();
        assert_eq!(all.len() as u64, total);
        assert!(all.iter().all(|c| c.0 < c.1 && c.1 < n));
        assert_eq!(pair(0, n), Categories(0, 1));
        assert_eq!(pair(total - 1, n), Categories(4, 5));
    }

    #[test]
    fn categories_follow_the_vm_and_skip_taken_pairs() {
        let id = Uuid::from_u128(0x0123_4567_89ab_cdef_0011_2233_4455_6677);
        let first = categories(id, &HashSet::new());
        assert_eq!(categories(id, &HashSet::new()), first, "stable for a VM");
        assert!(first.0 < first.1 && first.1 < CATEGORIES);
        let second = categories(id, &HashSet::from([first]));
        assert_ne!(second, first);
        let other = categories(Uuid::from_u128(7), &HashSet::new());
        assert_ne!(other, first);
    }

    #[test]
    fn contexts_and_wrapping() {
        let c = Categories(3, 700);
        assert_eq!(c.to_string(), "s0:c3,c700");
        assert_eq!(private(c), "system_u:object_r:svirt_image_t:s0:c3,c700");
        let on = Mcs::On {
            runcon: "/usr/bin/runcon".into(),
            tcg: false,
        };
        assert_eq!(
            on.wrap(Some(c)),
            ["/usr/bin/runcon", "system_u:system_r:svirt_t:s0:c3,c700"]
        );
        let tcg = Mcs::On {
            runcon: "/usr/bin/runcon".into(),
            tcg: true,
        };
        assert_eq!(
            tcg.process(c).unwrap(),
            "system_u:system_r:svirt_tcg_t:s0:c3,c700"
        );
        assert!(Mcs::Off.wrap(Some(c)).is_empty());
        assert!(Mcs::Unavailable("x".into()).wrap(Some(c)).is_empty());
    }

    #[test]
    fn binds_a_listener_without_a_context() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("l.sock");
        let listener = bind_listener(&path, None).unwrap();
        std::os::unix::net::UnixStream::connect(&path).unwrap();
        assert!(listener.accept().is_ok());
    }

    #[test]
    fn parses_the_categories_of_a_process() {
        assert_eq!(
            parse_categories("system_u:system_r:svirt_t:s0:c3,c700"),
            Some(Categories(3, 700))
        );
        assert_eq!(
            parse_categories("system_u:system_r:unconfined_service_t:s0"),
            None
        );
    }
}
