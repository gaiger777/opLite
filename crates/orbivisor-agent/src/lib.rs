//! Orbivisor 게스트 에이전트(계획 96 설계 §5). qemu-guest-agent와 같은 줄 규약·답 모양으로 호스트 드라이버가 쓰는 명령을
//! 모두 내고(호스트 `orbivisor_qemu::qga`가 그대로 몬다), `orbivisor-` 확장 명령(hello·metrics·hooks·health·update)을 더한다.
//! Linux에서는 핫플러그로 들어온 vCPU·메모리를 켠다([`online`], 계획 129). 게스트 주인이 정책 파일로 명령·실행 프로그램·파일 경로를 막는다.

#[cfg(not(any(unix, windows)))]
compile_error!("orbivisor-agent supports Unix and Windows guests only");

pub mod agent;
pub mod canary;
pub mod exec;
pub mod netapply;
#[cfg(any(target_os = "linux", test))]
pub mod online;
pub mod parse;
#[cfg(unix)]
pub mod patch;
pub mod policy;
pub mod proto;
pub mod sign;
pub mod sys;

pub use agent::{Agent, Config};
pub use policy::Policy;

/// 이 빌드의 버전. `orbivisor_types::version::BUILD`와 같은 규칙이다(그 크레이트는 C를 쓰는 의존성이 있어 들이지 않는다).
pub const VERSION: &str = match option_env!("ORBIVISOR_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => match option_env!("OPL_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => env!("CARGO_PKG_VERSION"),
    },
};
