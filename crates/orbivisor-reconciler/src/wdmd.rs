//! wdmd(sanlock의 watchdog 데몬)를 거친 watchdog(계획 109). 공유 LVM 풀은 sanlock을 쓰고, sanlock의 `wdmd`가 노드의
//! watchdog 장치를 연다 — softdog는 장치가 하나뿐이고 장치는 한 프로세스만 열 수 있어 orbivisord가 장치를 직접 열면
//! `EBUSY`로 HA VM이 켜지지 않았다. wdmd는 여러 클라이언트의 다중화기다: 클라이언트가 "이 시각까지 살아 있다"
//! (`wdmd_test_live(renewal, expire)`)를 알리고, wdmd는 `test_interval`마다 모든 클라이언트의 기한을 보아 지나지 않았을 때만
//! 장치를 쓰다듬는다. 한 클라이언트라도 기한을 넘기면 쓰다듬기를 멈추고 장치는 `fire_timeout` 뒤 노드를 재시작한다.
//! oVirt(VDSM)도 같은 길이다.
//!
//! 클라이언트 프로토콜은 sanlock이 공개 헤더(`wdmd.h`)로만 내놓으므로 `libwdmd`를 실행 중에 연다(`dlopen` — 빌드에
//! sanlock이 필요 없고, sanlock이 없는 노드는 이 길을 쓰지 않는다). 시각은 wdmd와 같은 `CLOCK_MONOTONIC` 초다.
//!
//! 바깥 시간: orbivisord가 쓰다듬기(`test_live`)를 멈추면 기한(`expire_secs`)이 지나고, 그 뒤 늦어도 `fire_timeout`
//! 안에 노드가 재시작된다(마지막으로 쓰다듬은 때는 기한 앞이다). 리더가 기다리는 시간은 이 합으로 셈한다
//! (orbivisord `HaSection::node_ha`).
//!
//! 이어 쓰기(계획 159): 기한은 연결에 붙어 있고 연결이 끊겨도 남으므로, 다시 뜬 데몬이 새로 연결하면 옛 기한을 풀 수 없어 노드가
//! 재시작된다. 그래서 연 연결을 [`StoreFd`]로 systemd에 맡기고(`FDSTORE=1`), 다시 뜬 데몬은 받은 연결을 [`inherit`]로 넣어
//! 같은 클라이언트로 이어 쓴다. 받기만 해서는 기한이 늘지 않는다 — 리스가 살아난 뒤 여는 규칙(`HaGuard::arm`)은 그대로다.

/// wdmd의 시간(계획 117에서 노드 기록에 싣느라 `orbivisor-types`로 옮김)
pub use orbivisor_types::node::WdmdTimes;

/// wdmd 소켓(sanlock 기본 자리). 있으면 wdmd가 돈다.
pub const WDMD_SOCKET: &str = "/run/wdmd/wdmd.sock";

/// 연 연결을 맡기거나(`Some`) 맡긴 것을 지운다(`None`, 기한을 푼 뒤).
pub type StoreFd = fn(Option<std::os::fd::BorrowedFd<'_>>);

/// 앞 데몬이 맡긴 연결. 처음 여는 watchdog가 가져간다.
static INHERITED: std::sync::Mutex<Option<std::os::fd::OwnedFd>> = std::sync::Mutex::new(None);

/// systemd에서 받은 앞 데몬의 연결을 넣어 둔다.
pub fn inherit(con: std::os::fd::OwnedFd) {
    *INHERITED.lock().unwrap() = Some(con);
}

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::io;
    use std::os::fd::{FromRawFd, OwnedFd, RawFd};
    use std::sync::OnceLock;

    use super::{INHERITED, StoreFd, WdmdTimes};
    use crate::ha::{Watchdog, WatchdogOpener};

    type Connect = unsafe extern "C" fn() -> c_int;
    type Register = unsafe extern "C" fn(c_int, *mut c_char) -> c_int;
    type Refcount = unsafe extern "C" fn(c_int) -> c_int;
    type TestLive = unsafe extern "C" fn(c_int, u64, u64) -> c_int;
    type Status = unsafe extern "C" fn(c_int, *mut c_int, *mut c_int, *mut u64) -> c_int;

    /// 연 `libwdmd`의 함수들. 라이브러리는 닫지 않는다(프로세스 끝까지 쓴다).
    struct Lib {
        connect: Connect,
        register: Register,
        refcount_set: Refcount,
        refcount_clear: Refcount,
        test_live: TestLive,
        status: Status,
    }

    static LIB: OnceLock<Result<Lib, String>> = OnceLock::new();

    fn lib() -> io::Result<&'static Lib> {
        LIB.get_or_init(load)
            .as_ref()
            .map_err(|e| io::Error::new(io::ErrorKind::NotFound, e.clone()))
    }

    fn load() -> Result<Lib, String> {
        // sanlock 3.x는 soname 1, 옛 판은 0이다.
        let handle = ["libwdmd.so.1", "libwdmd.so.0", "libwdmd.so"]
            .iter()
            .find_map(|name| {
                let name = CString::new(*name).ok()?;
                // SAFETY: 이름은 NUL로 끝나는 C 문자열이다. 핸들은 닫지 않는다.
                let h = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
                (!h.is_null()).then_some(h)
            })
            .ok_or_else(|| "cannot load libwdmd (install sanlock-lib / libwdmd)".to_string())?;
        let sym = |name: &str| -> Result<*mut c_void, String> {
            let c = CString::new(name).map_err(|e| e.to_string())?;
            // SAFETY: 열린 핸들과 NUL로 끝나는 이름
            let p = unsafe { libc::dlsym(handle, c.as_ptr()) };
            if p.is_null() {
                Err(format!("libwdmd has no {name}"))
            } else {
                Ok(p)
            }
        };
        // SAFETY: 각 기호는 wdmd.h의 선언과 같은 꼴의 함수다.
        unsafe {
            Ok(Lib {
                connect: std::mem::transmute::<*mut c_void, Connect>(sym("wdmd_connect")?),
                register: std::mem::transmute::<*mut c_void, Register>(sym("wdmd_register")?),
                refcount_set: std::mem::transmute::<*mut c_void, Refcount>(sym(
                    "wdmd_refcount_set",
                )?),
                refcount_clear: std::mem::transmute::<*mut c_void, Refcount>(sym(
                    "wdmd_refcount_clear",
                )?),
                test_live: std::mem::transmute::<*mut c_void, TestLive>(sym("wdmd_test_live")?),
                status: std::mem::transmute::<*mut c_void, Status>(sym("wdmd_status")?),
            })
        }
    }

    /// libwdmd의 반환값: 음수면 `-errno`
    fn check(what: &str, rv: c_int) -> io::Result<c_int> {
        if rv < 0 {
            let e = io::Error::from_raw_os_error(-rv);
            Err(io::Error::new(e.kind(), format!("wdmd {what}: {e}")))
        } else {
            Ok(rv)
        }
    }

    /// wdmd와 같은 시계(`CLOCK_MONOTONIC`)의 초
    fn monotime() -> u64 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: ts는 쓸 수 있는 timespec이다.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
        u64::try_from(ts.tv_sec).unwrap_or(0)
    }

    fn connect(lib: &Lib) -> io::Result<OwnedFd> {
        // SAFETY: 인자 없는 함수. 돌려준 fd는 이 프로세스의 것이고 여기서 한 번만 감싼다.
        let fd = check("connect", unsafe { (lib.connect)() })?;
        let con = unsafe { OwnedFd::from_raw_fd(fd as RawFd) };
        // libwdmd는 CLOEXEC를 달지 않는다: 그대로 두면 뒤에 띄우는 QEMU가 연결을 물려받아 노드 watchdog의 기한을 바꿀 수 있다.
        // SAFETY: 방금 연 fd
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(con)
    }

    /// 지금 wdmd의 시간(`wdmd_status`)
    pub fn status() -> io::Result<WdmdTimes> {
        let lib = lib()?;
        status_on(lib, &connect(lib)?)
    }

    fn status_on(lib: &Lib, con: &OwnedFd) -> io::Result<WdmdTimes> {
        let (mut interval, mut fire, mut last): (c_int, c_int, u64) = (0, 0, 0);
        use std::os::fd::AsRawFd;
        // SAFETY: 연결 fd와 쓸 수 있는 세 칸
        check("status", unsafe {
            (lib.status)(con.as_raw_fd(), &mut interval, &mut fire, &mut last)
        })?;
        let secs = |v: c_int| u64::try_from(v).ok().filter(|v| *v > 0);
        match (secs(interval), secs(fire)) {
            (Some(test_interval_secs), Some(fire_timeout_secs)) => Ok(WdmdTimes {
                test_interval_secs,
                fire_timeout_secs,
            }),
            _ => Err(io::Error::other(format!(
                "wdmd status: unexpected times (test interval {interval}, fire timeout {fire})"
            ))),
        }
    }

    /// wdmd를 거친 watchdog. `open`은 클라이언트로 등록하고 기한을 건다.
    #[derive(Debug, Clone)]
    pub struct WdmdWatchdog {
        /// 등록할 때 쓰는 이름
        pub name: String,
        /// 요청한 watchdog 시간(초, `[ha] watchdog_timeout_secs`)
        pub requested_secs: u64,
        /// 노드 기록(`recover_after_secs`)을 셈한 wdmd 시간. 열 때 wdmd가 이보다 긴 시간을 쓰면 받아들이지 않는다.
        pub times: WdmdTimes,
        /// 연 연결을 맡길 곳
        pub store: StoreFd,
    }

    impl WatchdogOpener for WdmdWatchdog {
        fn open(&self) -> io::Result<Box<dyn Watchdog>> {
            let lib = lib()?;
            let now = status()?;
            let rejected = (now.reset_within_secs(self.requested_secs)
                > self.times.reset_within_secs(self.requested_secs))
            .then(|| {
                format!(
                    "wdmd now uses test interval {}s and fire timeout {}s, longer than the {}s and {}s this node \
                     announced; restart orbivisord",
                    now.test_interval_secs,
                    now.fire_timeout_secs,
                    self.times.test_interval_secs,
                    self.times.fire_timeout_secs
                )
            });
            use std::os::fd::{AsFd, AsRawFd};
            // 앞 데몬의 연결이 살아 있으면(그 사이 wdmd가 다시 뜨지 않았으면) 이미 등록된 그 클라이언트로 이어 쓴다.
            let inherited = INHERITED.lock().unwrap().take();
            let con = match inherited.filter(|con| status_on(lib, con).is_ok()) {
                Some(con) => {
                    tracing::info!("took over the wdmd connection of the previous orbivisord");
                    con
                }
                None => {
                    // 끊긴 옛 연결이 맡겨져 있으면 지운다: 다음 데몬이 받는 것은 지금 쓰는 연결 하나여야 한다.
                    (self.store)(None);
                    let con = connect(lib)?;
                    let name = CString::new(self.name.as_str()).map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidInput, "wdmd client name")
                    })?;
                    // SAFETY: 연결 fd와 NUL로 끝나는 이름(libwdmd는 읽기만 하고 128바이트로 자른다)
                    check("register", unsafe {
                        (lib.register)(con.as_raw_fd(), name.as_ptr() as *mut c_char)
                    })?;
                    // 기한을 걸기 전에 맡긴다: 그 사이 죽어도 풀 수 없는 기한이 남지 않는다.
                    (self.store)(Some(con.as_fd()));
                    con
                }
            };
            let fd = con.as_raw_fd();
            let expire_secs = self.times.expire_secs(self.requested_secs);
            let conn = Conn {
                lib,
                con,
                expire_secs,
                rejected,
                store: self.store,
            };
            // 기한을 먼저 걸고 refcount를 세운다(refcount가 선 클라이언트는 wdmd가 늘 본다).
            conn.live()?;
            // SAFETY: 연결 fd
            check("refcount_set", unsafe { (lib.refcount_set)(fd) })?;
            Ok(Box::new(conn))
        }

        fn inherited(&self) -> bool {
            INHERITED.lock().unwrap().is_some()
        }
    }

    struct Conn {
        lib: &'static Lib,
        con: OwnedFd,
        expire_secs: u64,
        rejected: Option<String>,
        store: StoreFd,
    }

    impl Conn {
        fn live(&self) -> io::Result<()> {
            use std::os::fd::AsRawFd;
            let now = monotime();
            // SAFETY: 연결 fd
            check("test_live", unsafe {
                (self.lib.test_live)(self.con.as_raw_fd(), now, now + self.expire_secs)
            })
            .map(drop)
        }
    }

    impl Watchdog for Conn {
        fn ping(&mut self) -> io::Result<()> {
            self.live()
        }

        /// 기한을 지우고(`test_live(0, 0)`) refcount를 내린 뒤 닫는다 — wdmd가 이 클라이언트를 더는 보지 않는다.
        fn magic_close(self: Box<Self>) -> io::Result<()> {
            use std::os::fd::AsRawFd;
            let fd = self.con.as_raw_fd();
            // SAFETY: 연결 fd
            check("test_live", unsafe { (self.lib.test_live)(fd, 0, 0) })?;
            check("refcount_clear", unsafe { (self.lib.refcount_clear)(fd) })?;
            (self.store)(None);
            Ok(())
        }

        fn rejected(&self) -> Option<&str> {
            self.rejected.as_deref()
        }
    }
}

#[cfg(target_os = "linux")]
pub use imp::{WdmdWatchdog, status};

/// 지금 wdmd의 시간. Linux가 아니면 늘 실패한다.
#[cfg(not(target_os = "linux"))]
pub fn status() -> std::io::Result<WdmdTimes> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "wdmd needs Linux",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_expiry_is_at_least_two_test_intervals() {
        let t = WdmdTimes {
            test_interval_secs: 10,
            fire_timeout_secs: 60,
        };
        assert_eq!(t.expire_secs(10), 20);
        assert_eq!(t.expire_secs(30), 30);
        assert_eq!(t.reset_within_secs(10), 80);
        assert_eq!(t.reset_within_secs(30), 90);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn status_needs_linux() {
        assert_eq!(
            status().unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
    }
}
