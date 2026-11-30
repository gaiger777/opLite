//! 시험 고리(`fault-it` 기능, 시험 빌드에만): 이 프로세스의 노드 간 통신을 모두 끊어 망에서 떼어 낸 노드처럼
//! 만든다. 끊긴 동안 [`Peers`](crate::Peers)의 모든 보내기와 [`PeerService`](crate::PeerService)의 모든 받기가
//! `unavailable`이다. 프로세스 전역 값이라 한 프로세스에 노드 하나인 시험(opld `ha-it`)에서 쓴다.
//!
//! 노드 하나와의 통신만 끊을 수도 있다([`drop_peer`], 계획 79 장애 주입 `chaos-it`): 그 노드의 링크로 보내기와 그 노드
//! (인증서의 노드 id)에게서 받기가 `unavailable`이다. 여러 노드를 끊으면 클러스터를 나눌 수 있다.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use tonic::Status;
use uuid::Uuid;

static ISOLATED: AtomicBool = AtomicBool::new(false);

/// 끊은 노드와 그 링크(`host:port`)
static DROPPED: Mutex<BTreeMap<Uuid, Vec<String>>> = Mutex::new(BTreeMap::new());

/// 노드 간 통신을 끊는다.
pub fn isolate() {
    ISOLATED.store(true, Ordering::SeqCst);
}

/// 끊은 통신을 다시 잇는다.
pub fn heal() {
    ISOLATED.store(false, Ordering::SeqCst);
}

/// 지금 끊겨 있는지
pub fn isolated() -> bool {
    ISOLATED.load(Ordering::SeqCst)
}

/// 노드 `node`(링크 `links`)와의 보내기·받기를 끊는다. 이미 끊었으면 링크를 바꾼다.
pub fn drop_peer(node: Uuid, links: Vec<String>) {
    DROPPED.lock().unwrap().insert(node, links);
}

/// 노드 `node`와의 통신을 다시 잇는다. `None`이면 끊은 노드 모두.
pub fn restore_peer(node: Option<Uuid>) {
    let mut dropped = DROPPED.lock().unwrap();
    match node {
        Some(node) => {
            dropped.remove(&node);
        }
        None => dropped.clear(),
    }
}

/// 지금 끊은 노드들
pub fn dropped_peers() -> Vec<Uuid> {
    DROPPED.lock().unwrap().keys().copied().collect()
}

/// 링크 `link`로 보내기 앞의 확인
pub(crate) fn check_send(link: &str) -> Result<(), Status> {
    if isolated() {
        return Err(Status::unavailable(
            "this node is isolated (test); not sending",
        ));
    }
    if let Some((node, _)) = DROPPED
        .lock()
        .unwrap()
        .iter()
        .find(|(_, links)| links.iter().any(|l| l == link))
    {
        return Err(Status::unavailable(format!(
            "the link to node {node} is dropped (test); not sending"
        )));
    }
    Ok(())
}

/// 노드 `from`에게서 받기 앞의 확인
pub(crate) fn check_receive_from(from: Uuid) -> Result<(), Status> {
    if DROPPED.lock().unwrap().contains_key(&from) {
        return Err(Status::unavailable(format!(
            "the link to node {from} is dropped (test); not receiving"
        )));
    }
    Ok(())
}

/// 받기 앞의 확인
pub(crate) fn check_receive() -> Result<(), Status> {
    if isolated() {
        return Err(Status::unavailable(
            "this node is isolated (test); not receiving",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 끊은 노드의 링크로만 보내지 않고 그 노드에게서만 받지 않으며, 다시 이으면 둘 다 된다.
    #[test]
    fn a_dropped_peer_is_refused_both_ways_until_restored() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        drop_peer(a, vec!["10.0.0.1:9000".into(), "10.1.0.1:9000".into()]);
        drop_peer(b, vec!["10.0.0.2:9000".into()]);
        assert!(check_send("10.1.0.1:9000").is_err());
        assert!(check_send("10.0.0.2:9000").is_err());
        assert!(check_send("10.0.0.3:9000").is_ok());
        assert!(check_receive_from(a).is_err());
        assert!(check_receive_from(Uuid::new_v4()).is_ok());
        restore_peer(Some(a));
        assert!(check_send("10.0.0.1:9000").is_ok());
        assert!(check_receive_from(a).is_ok());
        assert_eq!(dropped_peers(), vec![b]);
        restore_peer(None);
        assert!(check_send("10.0.0.2:9000").is_ok());
        assert!(dropped_peers().is_empty());
    }
}
