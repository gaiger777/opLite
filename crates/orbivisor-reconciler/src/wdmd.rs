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

/// wdmd의 시간(`wdmd_status`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WdmdTimes {
    /// wdmd가 클라이언트 기한을 보고 장치를 쓰다듬는 간격(초)
    pub test_interval_secs: u64,
    /// wdmd가 장치에 정한 제한 시간(초) — 쓰다듬기가 멈춘 뒤 이만큼 지나면 노드가 재시작된다.
    pub fire_timeout_secs: u64,
}

impl WdmdTimes {
    /// 클라이언트 기한(쓰다듬을 때마다 지금 + 이 값): 요청한 watchdog 시간과 wdmd 검사 간격 둘의 두 배 중 긴 것.
    /// wdmd는 검사할 때 기한이 이미 지났으면 실패로 보므로 검사 간격보다 넉넉해야 1초 쓰다듬기 사이에 잘못 끊기지 않는다.
    pub fn expire_secs(&self, requested: u64) -> u64 {
        requested.max(self.test_interval_secs.saturating_mul(2))
    }

    /// 쓰다듬기를 멈춘 뒤 노드가 재시작될 때까지의 상한(초): 기한 + `fire_timeout`
    pub fn reset_within_secs(&self, requested: u64) -> u64 {
        self.expire_secs(requested)
            .saturating_add(self.fire_timeout_secs)
    }
}

/// wdmd 소켓(sanlock 기본 자리). 있으면 wdmd가 돈다.
pub const WDMD_SOCKET: &str = "/run/wdmd/wdmd.sock";

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::io;
    use std::os::fd::{FromRawFd, OwnedFd, RawFd};
    use std::sync::OnceLock;

    use super::WdmdTimes;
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
        Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
    }

    /// 지금 wdmd의 시간(`wdmd_status`)
    pub fn status() -> io::Result<WdmdTimes> {
        let lib = lib()?;
        let con = connect(lib)?;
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
            let con = connect(lib)?;
            use std::os::fd::AsRawFd;
            let fd = con.as_raw_fd();
            let name = CString::new(self.name.as_str())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "wdmd client name"))?;
            // SAFETY: 연결 fd와 NUL로 끝나는 이름(libwdmd는 읽기만 하고 128바이트로 자른다)
            check("register", unsafe {
                (lib.register)(fd, name.as_ptr() as *mut c_char)
            })?;
            let expire_secs = self.times.expire_secs(self.requested_secs);
            let conn = Conn {
                lib,
                con,
                expire_secs,
                rejected,
            };
            // 기한을 먼저 걸고 refcount를 세운다(refcount가 선 클라이언트는 wdmd가 늘 본다).
            conn.live()?;
            // SAFETY: 연결 fd
            check("refcount_set", unsafe { (lib.refcount_set)(fd) })?;
            Ok(Box::new(conn))
        }
    }

    struct Conn {
        lib: &'static Lib,
        con: OwnedFd,
        expire_secs: u64,
        rejected: Option<String>,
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
