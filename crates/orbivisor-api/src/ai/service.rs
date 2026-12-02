//! `AppState.ai`(계획 84 §4): 도우미가 노드마다 하나 두는 것. 도구는 보통 API 라우터를 그 사용자의 주체로 부르는데, 라우터는
//! 상태를 만든 뒤에 생기므로 [`crate::router`]가 끝에 [`AiService::set_router`]로 넣는다. 대화 저장·사용량은 84-4가 더한다.

use std::sync::OnceLock;

use axum::Router;

#[derive(Default)]
pub struct AiService {
    router: OnceLock<Router>,
}

impl AiService {
    /// 이 노드의 API 라우터(처음 것만 — 같은 상태로 라우터를 다시 만들어도 같은 길이다).
    pub(crate) fn set_router(&self, router: Router) {
        let _ = self.router.set(router);
    }

    pub(crate) fn router(&self) -> Option<&Router> {
        self.router.get()
    }
}
