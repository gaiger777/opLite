//! 같은 노드 디스크 옮기기(계획 121 설계 §4.1): 도는 QEMU 안에서 대상 볼륨을 디스크 형식 노드의 다른 이름(`disk{n}` ↔
//! `disk{n}-mv`, 파일 노드는 `{이름}-file`)으로 열고 `blockdev-mirror`(`opl-move-{n}`) → `ready` → `job-complete`(장치가 대상
//! 노드로) → 옛 노드를 닫는다. 옮기는 동안 VM 상태 디렉터리의 표시 파일 [`DISK_MOVE_FILE`]에 두 이름을 적어 opld가 중간에
//! 죽어도 [`QemuHypervisor::settle_move`]가 어느 쪽이 장치에 붙었는지 보고 남은 쪽을 닫는다.

use super::*;
use serde::{Deserialize, Serialize};

/// VM 상태 디렉터리 안 표시 파일
pub(crate) const DISK_MOVE_FILE: &str = "disk-move.json";
/// 옮기기 mirror 작업 id 접두사(`opl-move-{n}`, n은 QEMU 디스크 번호)
pub(super) const MOVE_JOB_PREFIX: &str = "opl-move-";
/// `job-complete` 뒤 mirror가 끝나기를 기다리는 한도
const PIVOT_WAIT: Duration = Duration::from_secs(60);

/// 옮기는 중인 디스크의 옛 이름과 새 이름
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Marker {
    from: String,
    to: String,
}

/// 앞 판 확인(계획 179): 표시를 이 판의 자료형으로 풀었다가 다시 적는다.
pub fn recheck_disk_move(body: &serde_json::Value) -> serde_json::Result<serde_json::Value> {
    orbivisor_types::state_check::rewrite::<Marker>(body)
}

/// 디스크 형식 노드 이름의 짝(`disk3` ↔ `disk3-mv`)
pub(super) fn other_name(node: &str) -> String {
    match node.strip_suffix(MOVED_SUFFIX) {
        Some(base) => base.to_string(),
        None => format!("{node}{MOVED_SUFFIX}"),
    }
}

fn read_marker(dir: &Path) -> Result<Option<Marker>, DriverError> {
    match std::fs::read(dir.join(DISK_MOVE_FILE)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn write_marker(dir: &Path, marker: &Marker) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{DISK_MOVE_FILE}.tmp"));
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec(marker).expect("marker serializes"))?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, dir.join(DISK_MOVE_FILE))?;
    std::fs::File::open(dir)?.sync_all()
}

/// 형식 노드 `node`와 그 아래 이름 있는 노드(파일 `{node}-file`, backing `{node}-b{k}`·그 파일)를 닫는다. 없는 것은 건너뛴다.
pub(super) async fn close_disk_nodes(qmp: &QmpClient, node: &str) -> Result<(), DriverError> {
    let names = qmp_call(qmp.query_block_nodes(), "QMP query-named-block-nodes").await?;
    let mut ours: Vec<String> = names
        .into_iter()
        .map(|n| n.node_name)
        .filter(|n| {
            n == node
                || n.strip_prefix(node)
                    .is_some_and(|rest| rest == "-file" || rest == "-cap" || rest.starts_with("-b"))
        })
        .collect();
    // 위에서부터(형식 노드가 파일·backing을 쥔다): 형식 노드, backing 형식 노드·크기 자름 노드, 그다음 파일 노드.
    ours.sort_by_key(|n| (n != node, n.ends_with("-file")));
    for n in &ours {
        qmp_call(qmp.blockdev_del(n), "QMP blockdev-del").await?;
    }
    // 암호화·RBD secret 객체(있으면) — backing 층의 문구 `{node}-b{k}-sec`도
    // (backing 형식 노드는 이름이 없어 QOM `/objects`에서 찾는다. 못 읽으면 건너뛴다 — QEMU가 끝나면 사라진다.)
    let listed = tokio::time::timeout(
        QMP_TIMEOUT,
        qmp.execute("qom-list", Some(json!({ "path": "/objects" }))),
    )
    .await;
    let prefix = format!("{node}-b");
    let backing: Vec<String> = match listed {
        Ok(Ok(serde_json::Value::Array(items))) => items
            .iter()
            .filter_map(|i| i["name"].as_str())
            .filter(|n| n.starts_with(&prefix) && n.ends_with("-sec"))
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    let objects: Vec<String> = [format!("{node}-sec"), format!("{node}-rbd-key")]
        .into_iter()
        .chain(backing)
        .collect();
    for object in objects {
        let _ = tokio::time::timeout(QMP_TIMEOUT, qmp.object_del(&object)).await;
    }
    Ok(())
}

/// 작업 `job`이 있으면 끝내고(돌면 `force` 취소) 치운다.
async fn drop_job(qmp: &QmpClient, job: &str) -> Result<(), DriverError> {
    let jobs = query_jobs(qmp).await?;
    let Some(info) = jobs.iter().find(|j| j.id == job) else {
        return Ok(());
    };
    if !info.is_concluded() {
        let cancel = tokio::time::timeout(QMP_TIMEOUT, qmp.block_job_cancel(job, true)).await;
        flatten(cancel, "QMP block-job-cancel")?;
        let ids = [job.to_string()];
        match tokio::time::timeout(CANCEL_WAIT, wait_jobs(qmp, &ids)).await {
            Ok(r) => {
                r?;
            }
            Err(_) => return Err(DriverError::Timeout("cancelled disk move to stop")),
        }
    }
    let dismiss = tokio::time::timeout(QMP_TIMEOUT, qmp.job_dismiss(job)).await;
    flatten(dismiss, "QMP job-dismiss")
}

impl QemuHypervisor {
    /// [`Hypervisor::move_disk`]
    pub(super) async fn move_disk_in_place(
        &self,
        id: Uuid,
        position: usize,
        target: &RuntimeDisk,
        opts: &MirrorOptions,
    ) -> Result<(), DriverError> {
        // 앞선 옮기기가 남긴 것부터 맞춘다(그 디스크의 이름이 바뀌었을 수 있다).
        self.settle_move(id).await?;
        let handle = self.running_handle(id)?;
        let qmp = &handle.qmp;
        let dir = self.state_dir(id);
        let from = disk_node_at(qmp, position).await?;
        let to = other_name(&from);
        let n = disk_index(&from).ok_or_else(|| {
            DriverError::InvalidSpec(format!("disk node {from:?} has no disk number"))
        })?;
        let job = format!("{MOVE_JOB_PREFIX}{n}");
        // 이름이 남아 있으면(앞서 닫지 못한 대상) 먼저 닫는다.
        close_disk_nodes(qmp, &to).await?;
        write_marker(
            &dir,
            &Marker {
                from: from.clone(),
                to: to.clone(),
            },
        )?;
        let result = async {
            self.open_disk_nodes(id, &handle, target, &to, None).await?;
            self.fit_target(id, &handle, target, &from, &to).await?;
            let mirror = qmp.blockdev_mirror(&job, &from, &to, opts.speed);
            flatten(
                tokio::time::timeout(QMP_TIMEOUT, mirror).await,
                "QMP blockdev-mirror",
            )?;
            wait_mirrors_ready(qmp, std::slice::from_ref(&job), opts).await?;
            qmp_call(qmp.job_complete(&job), "QMP job-complete").await?;
            let deadline = tokio::time::Instant::now() + PIVOT_WAIT;
            loop {
                let jobs = query_jobs(qmp).await?;
                match jobs.iter().find(|j| j.id == job) {
                    Some(j) if j.is_concluded() => match &j.error {
                        Some(e) => {
                            return Err(DriverError::Migration(format!(
                                "the disk copy failed while switching: {e}"
                            )));
                        }
                        None => break,
                    },
                    Some(_) => {}
                    None => {
                        return Err(DriverError::Migration(
                            "the disk move job disappeared".into(),
                        ));
                    }
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(DriverError::Timeout("the disk move to switch"));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => {
                let roots = qmp_call(qmp.query_block_roots(), "QMP query-block").await?;
                if !roots.contains(&to) {
                    // 끝났는데 장치가 대상에 붙지 않았다 — 원본에 그대로 둔다.
                    self.settle_move(id).await?;
                    return Err(DriverError::Migration(
                        "the disk move ended without switching the disk".into(),
                    ));
                }
                self.settle_move(id).await.map(drop)
            }
            Err(e) => {
                tracing::warn!(%id, error = %e, "disk move failed; going back to the source disk");
                if let Err(settle) = self.settle_move(id).await {
                    tracing::warn!(%id, error = %settle, "cannot clear the failed disk move");
                }
                Err(e)
            }
        }
    }

    /// mirror는 원본과 대상의 크기가 같아야 한다(QEMU 5.1부터 — 다르면 작업이 "different sizes"로 끝난다). 대상 `to`가
    /// 작으면 원본 크기로 키운다. 크면(블록 장치는 익스텐트·블록 단위로 커지고 raw LUKS는 머리만큼 빠진다, 계획 145) raw
    /// 대상을 원본 크기만 보이게 다시 연다. qcow2 대상이 크면 그대로 둔다(mirror가 거절한다). 크기를 모르면 mirror에 맡긴다.
    async fn fit_target(
        &self,
        id: Uuid,
        handle: &VmHandle,
        target: &RuntimeDisk,
        from: &str,
        to: &str,
    ) -> Result<(), DriverError> {
        let qmp = &handle.qmp;
        let nodes = qmp_call(qmp.query_block_nodes(), "QMP query-named-block-nodes").await?;
        let size = |name: &str| nodes.iter().find(|n| n.node_name == name)?.size;
        let (Some(want), Some(have)) = (size(from), size(to)) else {
            return Ok(());
        };
        if have < want {
            return qmp_call(qmp.block_resize(to, want), "QMP block_resize").await;
        }
        let file = size(&format!("{to}-file"));
        if let (true, ImageFormat::Raw, Some(file)) = (have > want, target.format, file) {
            tracing::info!(%id, node = %to, have, want, "opening the disk copy at the source size");
            close_disk_nodes(qmp, to).await?;
            self.open_disk_nodes(id, handle, target, to, Some(file - (have - want)))
                .await?;
        }
        Ok(())
    }

    /// [`Hypervisor::settle_disk_move`]: 표시 파일이 없으면 `None`. 있으면 옮기기 작업을 끝내고(돌면 취소), 장치가 새 이름에
    /// 붙었으면 옛 노드를 닫고 `Some(true)`, 아니면 새 노드를 닫고 `Some(false)`. VM이 이 노드에서 돌지 않으면 표시만
    /// 지우고 `Some(false)`(QEMU가 사라져 새 사본에 쓴 것은 남지 않는다 — 다음 켜기는 볼륨 기록의 사본을 연다).
    pub(super) async fn settle_move(&self, id: Uuid) -> Result<Option<bool>, DriverError> {
        let dir = self.state_dir(id);
        let Some(marker) = read_marker(&dir)? else {
            return Ok(None);
        };
        let moved = match self.running_handle(id) {
            Ok(handle) => {
                let qmp = &handle.qmp;
                if let Some(n) = disk_index(&marker.from) {
                    drop_job(qmp, &format!("{MOVE_JOB_PREFIX}{n}")).await?;
                }
                let roots = qmp_call(qmp.query_block_roots(), "QMP query-block").await?;
                let moved = roots.contains(&marker.to);
                let left = if moved { &marker.from } else { &marker.to };
                close_disk_nodes(qmp, left).await?;
                moved
            }
            Err(_) => false,
        };
        remove_if_exists(&dir.join(DISK_MOVE_FILE))?;
        Ok(Some(moved))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_alternate() {
        assert_eq!(other_name("disk3"), "disk3-mv");
        assert_eq!(other_name("disk3-mv"), "disk3");
        assert_eq!(disk_index("disk3-mv"), Some(3));
        assert_eq!(disk_index("disk3-mv-file"), None);
        assert_eq!(disk_index("disk3-file"), None);
        assert_eq!(disk_index("disk3-lr"), None);
    }

    #[test]
    fn disk_nodes_prefer_the_plain_name_while_moving() {
        let nodes = serde_json::json!([
            { "node-name": "disk1-mv" }, { "node-name": "disk0" }, { "node-name": "disk1" },
            { "node-name": "disk2-mv" }, { "node-name": "disk2-mv-file" }
        ]);
        assert_eq!(disk_nodes(&nodes), ["disk0", "disk1", "disk2-mv"]);
    }
}
