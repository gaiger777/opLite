//! Orbivisor 게스트 에이전트(계획 96 설계 §5). qemu-guest-agent와 같은 줄 규약·답 모양으로 호스트 드라이버가 쓰는 명령을
//! 모두 내고(호스트 `orbivisor_qemu::qga`가 그대로 몬다), `orbivisor-` 확장 명령(hello·metrics·hooks·health·update)을 더한다.
//! Linux에서는 핫플러그로 들어온 vCPU·메모리를 켠다([`online`], 계획 129). 게스트 주인이 정책 파일로 명령·실행 프로그램·파일 경로를 막는다.

#[cfg(not(any(unix, windows)))]
compile_error!("orbivisor-agent supports Unix and Windows guests only");

pub mod agent;
pub mod exec;
pub mod netapply;
#[cfg(any(target_os = "linux", test))]
pub mod online;
pub mod parse;
pub mod policy;
pub mod proto;
pub mod sign;
pub mod sys;

pub use agent::{Agent, Config};
pub use policy::Policy;
