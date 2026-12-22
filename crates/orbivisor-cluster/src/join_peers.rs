//! 멤버십이 아직 없는 노드(막 합류했거나 저장소를 옆으로 옮기고 돌아오는 중)가 노드 간 호출을 받을 노드. 멤버십이 없으면
//! 누가 구성원인지 모르므로, 클러스터 CA가 서명한 인증서면 무엇이든(빠진 노드의 것까지) 받아 그 노드가 가짜 로그·스냅숏으로
//! 이 노드를 채울 수 있었다. 그래서 합류할 때 받은 멤버(돌아오는 중이면 상대 노드)를 적어 두고 그 노드만 받는다. 멤버십을
//! 가진 저장소로 켜지면 지운다(그 뒤 저장소만 비우고 다시 켜면 그동안 바뀐 리더를 거절하지 않게).

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

use crate::types::NodeId;

/// 저장소 디렉터리의 파일 이름(한 줄에 node id 하나)
pub const JOIN_PEERS_FILE: &str = "join-peers";

/// 받을 노드를 쓴다(임시 파일에 쓰고 옮김, 0600). 디렉터리가 없으면 만든다.
pub fn write(dir: &Path, peers: &[NodeId]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{JOIN_PEERS_FILE}.tmp"));
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&tmp)?;
        for peer in peers {
            writeln!(file, "{}", peer.0)?;
        }
        file.sync_all()?;
    }
    std::fs::rename(&tmp, dir.join(JOIN_PEERS_FILE))?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// 적어 둔 것을 지운다(없으면 그대로).
pub fn remove(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(dir.join(JOIN_PEERS_FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// 적어 둔 노드. 파일이 없으면(옛 버전 노드를 거쳐 합류) `None` — 그때는 예전처럼 누구든 받는다. 읽지 못하거나 알아볼
/// 수 없는 줄이 있으면 빈 집합(아무도 받지 않음).
pub fn read(dir: &Path) -> Option<BTreeSet<NodeId>> {
    let text = match std::fs::read_to_string(dir.join(JOIN_PEERS_FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(BTreeSet::new()),
    };
    let mut peers = BTreeSet::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match uuid::Uuid::try_parse(line) {
            Ok(id) => {
                peers.insert(NodeId(id));
            }
            Err(_) => return Some(BTreeSet::new()),
        }
    }
    Some(peers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_peers_read_back_and_a_bad_file_admits_nobody() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()), None);
        let a = NodeId(uuid::Uuid::new_v4());
        let b = NodeId(uuid::Uuid::new_v4());
        write(dir.path(), &[a, b]).unwrap();
        assert_eq!(read(dir.path()), Some(BTreeSet::from([a, b])));
        std::fs::write(dir.path().join(JOIN_PEERS_FILE), "not-an-id\n").unwrap();
        assert_eq!(read(dir.path()), Some(BTreeSet::new()));
        remove(dir.path()).unwrap();
        remove(dir.path()).unwrap();
        assert_eq!(read(dir.path()), None);
    }
}
