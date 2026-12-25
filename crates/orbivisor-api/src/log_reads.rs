//! 로그 읽기의 사용자별 속도 제한(계획 138 §보안): 노드 로그(138-1)·VM 로그(138-2)가 함께 쓴다. 사용자마다 1초 창에 5번까지
//! (따라 보기 2초 주기 여럿을 견딘다). 노드 메모리에만 두고 노드마다 따로 센다. 넘으면 429 `rate_limited`.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use axum::http::StatusCode;
use tokio::time::Instant;
use uuid::Uuid;

use crate::error::ApiError;

/// 창 하나에 받는 읽기 수
pub const READS_PER_WINDOW: usize = 5;
pub const WINDOW: Duration = Duration::from_secs(1);
/// 이만큼 넘는 사용자 기록이 쌓이면 지난 창의 것을 지운다.
const MAX_USERS: usize = 10_000;

#[derive(Default)]
pub struct LogReadLimiter {
    reads: Mutex<HashMap<Uuid, VecDeque<Instant>>>,
}

impl LogReadLimiter {
    /// 사용자 `user`의 읽기 하나를 센다. 창이 찼으면 429.
    pub fn check(&self, user: Uuid) -> Result<(), ApiError> {
        self.check_in(user, READS_PER_WINDOW, WINDOW, || {
            format!("at most {READS_PER_WINDOW} log reads a second; try again in a moment")
        })
    }

    /// 사용자 `user`의 요청 하나를 센다: `window` 안에 `max`번까지. 넘으면 429(`message`).
    pub(crate) fn check_in(
        &self,
        user: Uuid,
        max: usize,
        window: Duration,
        message: impl FnOnce() -> String,
    ) -> Result<(), ApiError> {
        let now = Instant::now();
        let mut reads = self.reads.lock().unwrap();
        if reads.len() > MAX_USERS {
            reads.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < window));
        }
        let q = reads.entry(user).or_default();
        while q.front().is_some_and(|t| now.duration_since(*t) >= window) {
            q.pop_front();
        }
        if q.len() >= max {
            let mut e = ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", message());
            e.retry_after = Some(window.as_secs());
            return Err(e);
        }
        q.push_back(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn five_reads_a_second_per_user() {
        let limiter = LogReadLimiter::default();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        for _ in 0..READS_PER_WINDOW {
            limiter.check(a).unwrap();
        }
        let e = limiter.check(a).unwrap_err();
        assert_eq!(e.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(e.code, "rate_limited");
        // 다른 사용자는 따로 센다.
        limiter.check(b).unwrap();
        tokio::time::advance(WINDOW).await;
        limiter.check(a).unwrap();
    }
}
