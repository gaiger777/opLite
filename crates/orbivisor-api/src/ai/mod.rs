//! AI 운영 도우미(계획 84): 설정·공개(84-1), 모델 클라이언트(84-2), 도구(84-3), 대화 루프·저장·흐름(84-4), 제안과
//! 승인(84-5 — `proposal.rs`).

pub(crate) mod api;
pub mod client;
pub mod evidence;
pub mod prompt;
pub mod proposal;
pub mod redact;
pub mod service;
pub mod store;
pub mod tools;
pub mod turn;
