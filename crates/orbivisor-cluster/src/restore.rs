//! 상태 백업에서 되살리기(계획 143-3). 투표 멤버를 모두 잃은 클러스터를 빈 노드 하나에서 다시 세운다: 상태 백업의 스냅샷
//! 본문을 **새** `cluster.redb`에 설치하고, 멤버십을 이 노드 하나(투표 멤버)로 바꾸고, `ClusterSpec.restore_hold`를 켠다.
//! [`crate::recover::force_single_voter`]와 달리 다른 노드를 learner로 남기지 않는다 — 그 노드들은 백업보다 새 로그를 가져
//! 충돌하므로 저장소를 비우고 다시 합류한다. 로그는 비우고 마지막 지운 로그를 스냅샷의 마지막 로그로 둔다.
//!
//! 새 저장소는 옆 임시 파일(`<path>.tmp`)에 다 만든 뒤 이름을 바꾼다 — 도중에 죽으면 `path`는 생기지 않는다. 임시 파일은
//! redb가 열기 전에 0600으로 만든다(CA 개인 키·비밀번호 해시가 든다 — 잠시라도 남이 읽을 수 있게 두지 않는다).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use openraft::{Membership, SnapshotMeta, StoredMembership, Vote};
use orbivisor_types::cluster::RestoreHold;
use orbivisor_types::node::NodeStatus;
use orbivisor_types::resource::Kind;
use redb::Database;

use crate::state_machine::{SnapshotData, install_data};
use crate::store::{
    HISTORY, HISTORY_SEQ, KEY_COMMITTED, KEY_LAST_PURGED, KEY_SCHEMA_VERSION, KEY_VOTE, LOG, META,
    NAMES, OBJECTS, SCHEMA_VERSION, SNAPSHOT, StoreError, put_json,
};
use crate::types::{NodeId, OrbNode, RawResource};

/// 백업 머리의 스키마 판이 이 빌드와 같아야 한다. 다르면 백업을 만든 orbivisord 판을 깔고 복구한 뒤 올리라고 한다.
pub fn check_schema(found: u32, orbivisord_version: &str) -> Result<(), StoreError> {
    if found == SCHEMA_VERSION {
        return Ok(());
    }
    Err(StoreError::Recover(format!(
        "this backup uses store schema {found} but this orbivisord uses schema {SCHEMA_VERSION}; \
         install orbivisord {orbivisord_version} (the version that wrote the backup), restore, then upgrade"
    )))
}

/// 스냅샷 본문의 리소스 전체(복구 전 확인 — 노드 목록, 클러스터 CA, 암호화 디스크)
pub fn objects(data: &[u8]) -> Result<Vec<(Kind, RawResource)>, StoreError> {
    let snapshot: SnapshotData = serde_json::from_slice(data)?;
    if snapshot.schema_version != SCHEMA_VERSION {
        return Err(StoreError::UnsupportedSchema {
            found: snapshot.schema_version,
        });
    }
    Ok(snapshot.objects)
}

/// `path`에 새 저장소를 만든다(있으면 거절). `meta`의 마지막 로그 위치를 쓰고 멤버십은 `me` 하나로 바꾼다. 투표는 그 다음
/// 임기의 `me`다. 클러스터 객체에 `hold`를 써 넣고, `hold.as_node`가 있으면(새 하드웨어가 `me`를 맡음) `me`의 노드 상태와
/// 호스트 신뢰 기록을 비운다.
pub fn restore_fresh(
    path: &Path,
    meta: &SnapshotMeta<NodeId, OrbNode>,
    data: &[u8],
    me: NodeId,
    me_node: OrbNode,
    hold: RestoreHold,
) -> Result<(), StoreError> {
    if path.exists() {
        return Err(StoreError::Recover(format!(
            "{} already exists; move it aside first",
            path.display()
        )));
    }
    let mut snapshot: SnapshotData = serde_json::from_slice(data)?;
    if snapshot.schema_version != SCHEMA_VERSION {
        return Err(StoreError::UnsupportedSchema {
            found: snapshot.schema_version,
        });
    }
    rewrite_objects(&mut snapshot.objects, me, &hold)?;
    let data = serde_json::to_vec(&snapshot)?;
    drop(snapshot);

    let membership = Membership::new(vec![BTreeSet::from([me])], BTreeMap::from([(me, me_node)]));
    let meta = SnapshotMeta {
        snapshot_id: meta.snapshot_id.clone(),
        last_log_id: meta.last_log_id,
        last_membership: StoredMembership::new(meta.last_log_id, membership),
    };
    let term = meta.last_log_id.map_or(0, |l| l.leader_id.term);

    let tmp = tmp_path(path);
    if tmp.exists() {
        std::fs::remove_file(&tmp).map_err(io)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&tmp).map_err(io)?;
    {
        let db = Database::create(&tmp)?;
        let txn = db.begin_write()?;
        {
            txn.open_table(LOG)?;
            txn.open_table(OBJECTS)?;
            txn.open_table(NAMES)?;
            txn.open_table(HISTORY)?;
            txn.open_table(HISTORY_SEQ)?;
            txn.open_table(SNAPSHOT)?;
            put_json(
                &mut txn.open_table(META)?,
                KEY_SCHEMA_VERSION,
                &SCHEMA_VERSION,
            )?;
        }
        txn.commit()?;
        install_data(&db, &meta, data)?;
        let txn = db.begin_write()?;
        {
            let mut table = txn.open_table(META)?;
            put_json(&mut table, KEY_LAST_PURGED, &meta.last_log_id)?;
            put_json(&mut table, KEY_COMMITTED, &meta.last_log_id)?;
            put_json(&mut table, KEY_VOTE, &Vote::new(term + 1, me))?;
        }
        txn.commit()?;
    }
    std::fs::rename(&tmp, path).map_err(io)?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    std::fs::File::open(parent)
        .and_then(|d| d.sync_all())
        .map_err(io)?;
    Ok(())
}

/// 복구 보류를 클러스터 객체에 쓰고, 도중이던 CA 교체를 지우고, 새 하드웨어면 `me`의 노드 상태·호스트 신뢰 기록을 비운다.
fn rewrite_objects(
    objects: &mut Vec<(Kind, RawResource)>,
    me: NodeId,
    hold: &RestoreHold,
) -> Result<(), StoreError> {
    let hold_value = serde_json::to_value(hold)?;
    let mut found = false;
    for (kind, r) in objects.iter_mut() {
        match kind {
            Kind::Cluster => {
                if let Some(spec) = r.spec.as_object_mut() {
                    spec.insert("restore_hold".into(), hold_value.clone());
                    // 되살린 노드는 지금 CA의 새 인증서로 뜬다. 도중이던 CA 교체는 이어 갈 노드가 없다(계획 171).
                    spec.remove("ca_rotation");
                    found = true;
                }
            }
            Kind::Node if hold.as_node.is_some() && r.id == me.0 => {
                r.status = serde_json::to_value(NodeStatus::default())?;
            }
            _ => {}
        }
    }
    // 옛 노드들이 올린 서명 요청: 다시 합류한 노드가 새로 올린다.
    objects.retain(|(kind, _)| *kind != Kind::CaRequest);
    if hold.as_node.is_some() {
        objects.retain(|(kind, r)| !(*kind == Kind::NodeTrust && r.id == me.0));
    }
    if !found {
        return Err(StoreError::Recover(
            "the backup has no cluster record; it is not a cluster state backup".into(),
        ));
    }
    Ok(())
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".tmp");
    PathBuf::from(s)
}

fn io(e: std::io::Error) -> StoreError {
    StoreError::Db(e.into())
}
