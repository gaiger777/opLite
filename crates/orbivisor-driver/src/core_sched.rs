//! core scheduling(계획 99 §2): VM QEMU마다 새 쿠키를 만들어 SMT 형제 코어에서 다른 VM·노드 프로세스와 함께 돌지 않게
//! 한다(L1TF·MDS 류 부채널). QEMU를 띄우는 자식이 exec 전에 [`create_cookie`]를 부르면 QEMU의 모든 스레드(나중 vCPU·
//! 일꾼·vhost 일꾼 포함)가 물려받는다. Linux 5.14+ `CONFIG_SCHED_CORE`만 된다.

use orbivisor_types::node::CoreScheduling;

/// 설정(`[hypervisor] core_scheduling`)과 이 커널로 노드의 상태를 정한다. 커널에 묻는 것은 한 번뿐이다.
pub fn resolve(enabled: bool) -> CoreScheduling {
    if !enabled {
        return CoreScheduling::Off;
    }
    classify(probe())
}

/// `PR_SCHED_CORE_GET`의 결과(오류 번호)를 상태로: 되면 켬, `ENODEV`는 SMT 없음(커널이 SMT가 없으면 거절한다), 그 밖
/// (`EINVAL` — 옛 커널·`CONFIG_SCHED_CORE` 없음, Linux가 아님)은 못 함.
pub fn classify(get: Result<(), i32>) -> CoreScheduling {
    match get {
        Ok(()) => CoreScheduling::On,
        Err(e) if e == libc::ENODEV => CoreScheduling::NoSmt,
        Err(_) => CoreScheduling::Unsupported,
    }
}

/// 이 프로세스의 쿠키를 읽어 본다(`PR_SCHED_CORE_GET`).
#[cfg(target_os = "linux")]
fn probe() -> Result<(), i32> {
    cookie(0)
        .map(|_| ())
        .map_err(|e| e.raw_os_error().unwrap_or(0))
}

#[cfg(not(target_os = "linux"))]
pub fn cookie(_pid: i32) -> std::io::Result<u64> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

#[cfg(not(target_os = "linux"))]
fn probe() -> Result<(), i32> {
    Err(0)
}

/// 프로세스 `pid`(0이면 이 프로세스)의 쿠키(0 = 없음). 같은 사용자나 root만 읽는다.
#[cfg(target_os = "linux")]
pub fn cookie(pid: i32) -> std::io::Result<u64> {
    let mut cookie: u64 = 0;
    // SAFETY: 다섯째 인자는 쓰기 가능한 u64를 가리킨다.
    let r = unsafe {
        libc::prctl(
            libc::PR_SCHED_CORE,
            libc::PR_SCHED_CORE_GET,
            pid,
            libc::PR_SCHED_CORE_SCOPE_THREAD_GROUP,
            &mut cookie as *mut u64,
        )
    };
    if r == 0 {
        Ok(cookie)
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// 이 프로세스(스레드 그룹)에 새 쿠키를 만든다. fork 뒤 exec 전(`pre_exec`)에서 부른다 — 시스템 호출 하나뿐이다.
#[cfg(target_os = "linux")]
pub fn create_cookie() -> std::io::Result<()> {
    // SAFETY: 포인터 인자가 없다.
    let r = unsafe {
        libc::prctl(
            libc::PR_SCHED_CORE,
            libc::PR_SCHED_CORE_CREATE,
            0,
            libc::PR_SCHED_CORE_SCOPE_THREAD_GROUP,
            0,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "linux"))]
pub fn create_cookie() -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernel_answer_decides_the_state() {
        assert_eq!(classify(Ok(())), CoreScheduling::On);
        assert_eq!(classify(Err(libc::ENODEV)), CoreScheduling::NoSmt);
        assert_eq!(classify(Err(22)), CoreScheduling::Unsupported);
        assert_eq!(resolve(false), CoreScheduling::Off);
    }
}
