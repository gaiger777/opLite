//! 랜섬웨어 대응의 노드 쪽(계획 203): 새로 쓴 조각의 표본을 읽어 눌리지 않는 몫을 재고, 막을 VM의 NIC 링크를 내리고 디스크 쓰기를 늦춘다.
//!
//! 표본은 백업과 같은 길(dirty bitmap + 읽기 전용 NBD)로 읽는다. QEMU의 NBD 서버는 프로세스에 하나이므로 [`VmHandle::nbd`]를 쥔
//! 쪽만 켠다. 백업은 그것을 기다리고(표본은 1초 안에 끝난다), 표본은 기다리지 않고 물러난다. 읽은 내용은 메모리에서만 본다.

use std::collections::BTreeSet;

use orbivisor_store::nbd::{STATE_DIRTY, client::NbdClient, dirty_bitmap_context};

use super::*;

/// 새로 쓴 곳을 모으는 비트맵(저장하지 않음)
const GUARD_BITMAP: &str = "ov-guard";
const EXPORT_PREFIX: &str = "ov-guard-";
const SOCKET: &str = "guard.sock";
/// 읽어 볼 조각의 크기와 수
const CHUNK: u64 = 64 << 10;
const SAMPLES: usize = 32;
/// 조각이 이만큼(%)보다 덜 줄면 눌리지 않는 것이다.
const COMPRESSED_BELOW: usize = 95;
/// VM 실행 디렉터리에서 지금 걸린 제한([`Restraint`])
const RESTRAINT_FILE: &str = "restraint";
/// 막은 VM의 디스크마다 1초에 쓸 수 있는 바이트
const LIMITED_WRITES: u64 = 1 << 20;

impl QemuHypervisor {
    pub(super) async fn sample_written(
        &self,
        id: Uuid,
        window: Duration,
    ) -> Result<Option<u8>, DriverError> {
        let handle = self.running_handle(id)?;
        let qmp = &handle.qmp;
        // 짝에 맞춰 도는 VM의 블록 장치는 건드리지 않는다.
        if handle.paths.dir.join(ft::SECONDARY_MARK).exists() {
            return Ok(None);
        }
        // 앞 표본이 끊겼거나 마이그레이션이 옮겨 온 것
        remove_bitmaps_where(qmp, |name| name == GUARD_BITMAP).await?;
        let nodes: Vec<String> = query_disks(qmp)
            .await?
            .into_iter()
            .map(|d| d.node_name)
            .collect();
        let mut result = async {
            for node in &nodes {
                let add = qmp.block_dirty_bitmap_add(node, GUARD_BITMAP, false);
                qmp_call(add, "QMP block-dirty-bitmap-add").await?;
            }
            tokio::time::sleep(window).await;
            for node in &nodes {
                let args = json!({ "node": node, "name": GUARD_BITMAP });
                let disable = qmp.execute("block-dirty-bitmap-disable", Some(args));
                qmp_call(disable, "QMP block-dirty-bitmap-disable").await?;
            }
            Ok(())
        }
        .await;
        let mut share = None;
        if result.is_ok()
            && let Ok(_nbd) = handle.nbd.try_lock()
        {
            let label = self.running_process_label(&handle);
            match read_samples(qmp, &nodes, &handle.paths.dir, label.as_deref()).await {
                Ok(s) => share = s,
                Err(e) => result = Err(e),
            }
        }
        let cleared = remove_bitmaps_where(qmp, |name| name == GUARD_BITMAP).await;
        result.and(cleared).map(|()| share)
    }

    pub(super) fn isolated(&self, id: Uuid) -> bool {
        let restraints = self.restraints.lock().unwrap();
        restraints.get(&id).is_some_and(|r| r.isolate)
    }

    pub(super) async fn set_restraint(
        &self,
        id: Uuid,
        want: Restraint,
    ) -> Result<bool, DriverError> {
        {
            let mut restraints = self.restraints.lock().unwrap();
            match want == Restraint::default() {
                true => restraints.remove(&id),
                false => restraints.insert(id, want),
            };
        }
        let Some(handle) = self.handle(id) else {
            return Ok(false);
        };
        apply(&handle, want).await.map(|()| true)
    }

    /// 켜거나 옮겨 받은 VM을 이어서 실행하기 전에 건다. `loaded`면 장치 상태를 다른 때나 다른 노드에서 가져와, 막혀 있던 때의 내린
    /// 링크가 따라왔을 수 있다.
    pub(super) async fn restrain_before_run(
        &self,
        id: Uuid,
        handle: &VmHandle,
        loaded: bool,
    ) -> Result<(), DriverError> {
        let want = self.restraints.lock().unwrap().get(&id).copied();
        if let Some(want) = want {
            apply(handle, want).await?;
        }
        if loaded && !want.is_some_and(|w| w.isolate) {
            set_links(&handle.qmp, true).await?;
        }
        Ok(())
    }
}

/// 제한을 실행 중인 VM에 맞춘다. 건 것은 실행 디렉터리에 적어 두어, 데몬이 다시 떠도 풀 것을 안다.
async fn apply(handle: &VmHandle, want: Restraint) -> Result<(), DriverError> {
    let mark = handle.paths.dir.join(RESTRAINT_FILE);
    let had: Restraint = match std::fs::read(&mark) {
        // 읽을 수 없는 기록은 모두 걸린 것으로 본다.
        Ok(raw) => serde_json::from_slice(&raw).unwrap_or(Restraint {
            isolate: true,
            limit_writes: true,
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Restraint::default(),
        Err(e) => return Err(e.into()),
    };
    let touched = Restraint {
        isolate: had.isolate || want.isolate,
        limit_writes: had.limit_writes || want.limit_writes,
    };
    if touched == Restraint::default() {
        return Ok(());
    }
    let write = |r: Restraint| {
        let json = serde_json::to_vec(&r).map_err(|e| DriverError::InvalidSpec(e.to_string()))?;
        std::fs::write(&mark, json).map_err(DriverError::from)
    };
    if touched != had {
        write(touched)?;
    }
    // 하나가 안 되어도 나머지는 건다.
    let mut result = Ok(());
    if touched.isolate {
        result = set_links(&handle.qmp, !want.isolate).await;
    }
    if touched.limit_writes {
        let limit = if want.limit_writes { LIMITED_WRITES } else { 0 };
        result = result.and(limit_disks(&handle.qmp, limit).await);
    }
    result?;
    match want == Restraint::default() {
        true => remove_if_exists(&mark)?,
        false if want != touched => write(want)?,
        false => {}
    }
    Ok(())
}

/// 앞 표본이 도중에 끊겨 남긴 NBD 서버를 멈춘다. 서버를 켜기 전에 [`VmHandle::nbd`]를 쥐고 부른다.
pub(super) async fn clear_leftover(qmp: &QmpClient, dir: &Path) -> Result<(), DriverError> {
    let socket = dir.join(SOCKET);
    if !socket.exists() {
        return Ok(());
    }
    let exports = store_backup::export_ids(qmp).await?;
    if exports.iter().all(|id| id.starts_with(EXPORT_PREFIX)) {
        match qmp_call(qmp.nbd_server_stop(), "QMP nbd-server-stop").await {
            Ok(()) | Err(DriverError::Qmp(QmpError::Command { .. })) => {}
            Err(e) => return Err(e),
        }
    }
    remove_if_exists(&socket)?;
    Ok(())
}

/// 모든 NIC의 링크를 올리거나 내린다.
async fn set_links(qmp: &QmpClient, up: bool) -> Result<(), DriverError> {
    let mut result = Ok(());
    for dev in nic_devices(qmp).await? {
        let set = qmp_call(qmp.set_link(&dev, up), "QMP set_link").await;
        result = result.and(set);
    }
    result
}

/// 꽂힌 NIC 장치(`nic{i}`)
async fn nic_devices(qmp: &QmpClient) -> Result<Vec<String>, DriverError> {
    let list = qmp.execute("qom-list", Some(json!({ "path": "/machine/peripheral" })));
    let devices = qmp_call(list, "QMP qom-list").await?;
    let is_nic = |name: &str| {
        name.strip_prefix("nic")
            .is_some_and(|n| n.parse::<u32>().is_ok())
    };
    Ok((devices.as_array().into_iter().flatten())
        .filter_map(|d| d["name"].as_str())
        .filter(|name| is_nic(name))
        .map(str::to_string)
        .collect())
}

/// 디스크마다 1초에 쓸 수 있는 바이트를 정한다(0은 한도 없음). CD-ROM과 펌웨어는 두고, 읽기는 늦추지 않는다.
async fn limit_disks(qmp: &QmpClient, write_bytes: u64) -> Result<(), DriverError> {
    let mut result = Ok(());
    for (_, qdev, _) in block_devices(qmp).await? {
        if disk_device_index(&qdev).is_none() {
            continue;
        }
        let args = json!({
            "id": qdev, "bps": 0, "bps_rd": 0, "bps_wr": write_bytes,
            "iops": 0, "iops_rd": 0, "iops_wr": 0,
        });
        let set = qmp.execute("block_set_io_throttle", Some(args));
        result = result.and(qmp_call(set, "QMP block_set_io_throttle").await.map(drop));
    }
    result
}

/// 디스크들을 잠깐 내보내 표본을 읽는다. 다른 일이 NBD 서버를 쓰고 있거나 마이그레이션 중이거나 새로 쓴 곳이 없으면 None이다.
async fn read_samples(
    qmp: &QmpClient,
    nodes: &[String],
    dir: &Path,
    label: Option<&str>,
) -> Result<Option<u8>, DriverError> {
    clear_leftover(qmp, dir).await?;
    // 보내는 VM의 디스크를 내보내고 있으면 넘기지 못한다.
    let migration = qmp_call(qmp.query_migrate(), "QMP query-migrate").await?;
    if migration.state != MigrationState::None && !migration.state.is_finished() {
        return Ok(None);
    }
    // 도는 백업은 서버를 켜 둔 채 문을 놓는다.
    if !store_backup::export_ids(qmp).await?.is_empty() {
        return Ok(None);
    }
    let socket = &dir.join(SOCKET);
    let listener = crate::selinux::bind_listener(socket, label)?;
    match qmp_call(qmp.nbd_server_start_unix(listener), "QMP nbd-server-start").await {
        Ok(()) => {}
        Err(DriverError::Qmp(QmpError::Command { .. })) => {
            remove_if_exists(socket)?;
            return Ok(None);
        }
        Err(e) => return Err(e),
    }
    let read = async {
        for (i, node) in nodes.iter().enumerate() {
            let bitmap = [(node.clone(), GUARD_BITMAP.to_string())];
            let id = format!("{EXPORT_PREFIX}{i}");
            let add = qmp.block_export_add_nbd_ro(&id, node, node, &bitmap);
            qmp_call(add, "QMP block-export-add").await?;
        }
        tokio::time::timeout(QMP_TIMEOUT, incompressible_share(socket, nodes))
            .await
            .map_err(|_| DriverError::Backup("reading the written blocks timed out".into()))?
            .map_err(|e| DriverError::Backup(format!("cannot read the written blocks: {e}")))
    }
    .await;
    // 서버를 멈추면 내보내기도 닫힌다.
    let stopped = qmp_call(qmp.nbd_server_stop(), "QMP nbd-server-stop").await;
    remove_if_exists(socket)?;
    let share = read?;
    stopped.map(|()| share)
}

/// 새로 쓴 조각 가운데 [`SAMPLES`]개를 골라 읽어 눌리지 않는 몫(%)을 잰다.
async fn incompressible_share(
    socket: &Path,
    nodes: &[String],
) -> Result<Option<u8>, orbivisor_store::nbd::NbdError> {
    let context = dirty_bitmap_context(GUARD_BITMAP);
    let mut disks = Vec::new();
    // (디스크, 새로 쓴 첫 조각, 조각 수)
    let mut written: Vec<(usize, u64, u64)> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        let mut disk = NbdClient::connect(socket, node, &[&context]).await?;
        let size = disk.size();
        let mut at = 0;
        for e in disk.extents(&context, 0, size).await? {
            if e.flags & STATE_DIRTY != 0 {
                written.push((i, at / CHUNK, e.length.div_ceil(CHUNK)));
            }
            at += e.length;
        }
        disks.push(disk);
    }
    let total: u64 = written.iter().map(|(_, _, n)| n).sum();
    if total == 0 {
        return Ok(None);
    }
    let (mut read, mut packed) = (0u64, 0u64);
    for pick in picks(total) {
        let Some((disk, chunk)) = nth_chunk(&written, pick) else {
            continue;
        };
        let disk = &mut disks[disk];
        let at = chunk * CHUNK;
        let len = CHUNK.min(disk.size() - at) as u32;
        let data = disk.read(at, len).await?;
        read += 1;
        packed += u64::from(!compresses(&data));
    }
    Ok((read > 0).then(|| (packed * 100 / read) as u8))
}

/// `total`개 가운데 고른 번호들. 게스트가 짐작하지 못하게 무작위다.
fn picks(total: u64) -> BTreeSet<u64> {
    if total <= SAMPLES as u64 {
        return (0..total).collect();
    }
    let mut out = BTreeSet::new();
    while out.len() < SAMPLES {
        let random = Uuid::new_v4().as_u64_pair().1;
        out.insert(random % total);
    }
    out
}

/// 새로 쓴 조각들 가운데 `n`번째의 (디스크, 조각 번호)
fn nth_chunk(written: &[(usize, u64, u64)], mut n: u64) -> Option<(usize, u64)> {
    for (disk, first, count) in written {
        if n < *count {
            return Some((*disk, first + n));
        }
        n -= count;
    }
    None
}

fn compresses(data: &[u8]) -> bool {
    lz4_flex::block::compress(data).len() * 100 < data.len() * COMPRESSED_BELOW
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_spread_over_what_was_written() {
        assert_eq!(picks(3), BTreeSet::from([0, 1, 2]));
        let many = picks(1000);
        assert_eq!(many.len(), SAMPLES);
        assert!(many.iter().all(|n| *n < 1000));
        let written = [(0, 10, 2), (1, 0, 3)];
        let chunks: Vec<_> = (0..6).map(|n| nth_chunk(&written, n)).collect();
        assert_eq!(
            chunks,
            [
                Some((0, 10)),
                Some((0, 11)),
                Some((1, 0)),
                Some((1, 1)),
                Some((1, 2)),
                None
            ]
        );
    }

    #[test]
    fn encrypted_data_does_not_compress() {
        let text: Vec<u8> = b"2027-01-01 12:00:00 INFO request served\n"
            .iter()
            .copied()
            .cycle()
            .take(CHUNK as usize)
            .collect();
        assert!(compresses(&text));
        let random: Vec<u8> = std::iter::repeat_with(Uuid::new_v4)
            .flat_map(|u| u.into_bytes())
            .take(CHUNK as usize)
            .collect();
        assert!(!compresses(&random));
    }
}
