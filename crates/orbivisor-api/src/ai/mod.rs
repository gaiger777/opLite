//! AI 운영 도우미(계획 84): 설정·공개(84-1), 모델 클라이언트(84-2), 도구(84-3), 대화 루프·저장·흐름(84-4), 제안과
//! 승인(84-5 — `proposal.rs`). OpenAI 호환 공급자(계획 125-1 — `openai.rs`), MCP 서버
//! (125-2 — `mcp_server.rs`).

pub(crate) mod api;
pub mod client;
pub mod evidence;
pub mod mcp_client;
pub mod mcp_server;
pub mod openai;
pub mod prompt;
pub mod proposal;
pub mod redact;
pub mod service;
pub mod store;
pub mod tools;
pub mod turn;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// 도우미의 모든 뮤텍스는 이것으로 잠근다(리뷰 2 I1). 잠근 채 패닉한 스레드가 있었어도(오염) 그대로 잠근다 — 지키는 값은
/// 표·셈·목록이라 한 번의 덧붙이기가 덜 끝났어도 쓸 수 있고, 패닉 하나가 그 대화(나 노드의 도우미 전체)를 다시 띄울 때까지
/// 못 쓰게 만드는 것이 더 나쁘다. `lock().unwrap()`을 쓰지 않는다(`Drop` 안에서는 더더욱 — 풀리는 중의 패닉은 프로세스를 죽인다).
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// [`lock`]을 메서드로(`self.running.locked()`)
pub(crate) trait Locked<T: ?Sized> {
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Locked<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        lock(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poisoned_mutex_is_still_locked() {
        let m = std::sync::Arc::new(Mutex::new(1));
        let held = m.clone();
        let _ = std::thread::spawn(move || {
            let _guard = held.lock().unwrap();
            panic!("poison it");
        })
        .join();
        assert!(m.is_poisoned());
        *lock(&m) += 1;
        assert_eq!(*m.locked(), 2);
    }

    /// 도우미 코드에 `lock().unwrap()`이 없다(모두 [`lock`]·[`Locked::locked`]로 잠근다).
    #[test]
    fn no_ai_code_unwraps_a_lock() {
        fn scan(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let source: String = std::fs::read_to_string(&path)
                        .unwrap()
                        .split_whitespace()
                        .collect();
                    let needle = [".lock()", ".unwrap()"].concat();
                    // 이 파일의 오염 시험만 일부러 쓴다.
                    let allowed = usize::from(path.ends_with("ai/mod.rs"));
                    if source.matches(&needle).count() > allowed {
                        found.push(path.display().to_string());
                    }
                }
            }
        }
        let mut found = Vec::new();
        scan(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ai"),
            &mut found,
        );
        assert!(found.is_empty(), "{found:?}");
    }
}
