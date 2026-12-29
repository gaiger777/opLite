//! 실제 공유 LVM 풀의 저장소 통합 테스트. 관리자가 만든 공유 VG(`ORBIVISOR_TEST_LVM_SHARED=VG`, lvmlockd의
//! `vgcreate --shared`, 잠금을 시작한 것)에 볼륨 LV를 만들어 0으로 채우고, 배타 활성화하고 끄고,
//! 늘리고(늘린 부분을 0으로 채운다), 가져오고, 복사하고 지운다. 계획 91-2: LV 위 qcow2 볼륨(0 채우기 없이 0으로 읽힘·
//! 늘리기·복사)과 QEMU 탐침(도는 QEMU가 `lvextend` 뒤 늘어난 곳까지 씀·TRIM) — `qemu-storage-daemon`도 필요하다.
//! `sudo -E env "PATH=$PATH" ORBIVISOR_TEST_LVM_SHARED=oplshared cargo test -p orbivisor-driver --features lvm-shared-it --test lvm_shared_storage`
//! Linux에서 root, lvm2-lockd와 sanlock(또는 dlm), qemu-img, qemu-io가 필요하다.
#![cfg(all(feature = "lvm-shared-it", target_os = "linux"))]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use orbivisor_driver::{
    DirStorage, DiskLocation, DriverError, LvmSharedStorage, Room, SourceFormat, Storage, Storages,
    SystemLvm, Wipe,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{DiskKind, ImageFormat};
use orbivisor_types::storage::{PoolBackend, StoragePool, StoragePoolSpec, WipeMode};
use uuid::Uuid;

const MIB: u64 = 1 << 20;

/// `dir` 풀만 쓰므로 NFS 마운트 루트는 쓰이지 않는다.
const MNT: &str = "/nonexistent/opl-pools";

const RAW: ImageFormat = ImageFormat::Raw;

/// 이 파일의 시험은 한 VG를 함께 쓰므로 하나씩 돈다. 늘린 부분의 0 채우기 시험은 지운 LV의 익스텐트에
/// 늘린 부분이 놓이는지 보는데, 다른 시험이 함께 돌면 그 자리를 먼저 차지할 수 있다.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// `ORBIVISOR_TEST_LVM_SHARED`의 공유 VG
fn vg() -> String {
    std::env::var("ORBIVISOR_TEST_LVM_SHARED")
        .expect("ORBIVISOR_TEST_LVM_SHARED must name a shared VG")
}

fn shared_pool() -> StoragePool {
    Resource::new(
        "shared",
        StoragePoolSpec {
            backend: PoolBackend::LvmShared {
                vg: vg(),
                iscsi: None,
                nvme: None,
            },
            nodes: vec![],
            shared: true,
            backups: false,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
            folder: None,
        },
    )
}

fn dir_pool(dir: &Path) -> StoragePool {
    Resource::new(
        "local",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: dir.to_path_buf(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
            folder: None,
        },
    )
}

fn storage() -> LvmSharedStorage {
    LvmSharedStorage::new("qemu-img", Arc::new(SystemLvm))
}

fn lv(id: Uuid) -> String {
    format!("opl-{id}")
}

/// 볼륨 LV의 장치 노드
fn device(id: Uuid) -> PathBuf {
    Path::new("/dev").join(vg()).join(lv(id))
}

/// 명령을 실행해 결과를 돌려준다(실패해도).
fn output(program: &str, args: &[&str]) -> std::process::Output {
    Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .env("LVM_SUPPRESS_FD_WARNINGS", "1")
        .output()
        .unwrap_or_else(|e| panic!("run {program}: {e}"))
}

/// 실패한 확인을 이해하도록 VG와 그 LV, lvmlockd의 상태를 보인다.
fn state() -> String {
    let vg = vg();
    let mut text = String::new();
    for (program, args) in [
        (
            "vgs",
            vec!["-o", "vg_name,vg_lock_type,vg_size,vg_free", &vg],
        ),
        (
            "lvs",
            vec![
                "-a",
                "-o",
                "lv_name,lv_attr,lv_size,lv_tags,seg_pe_ranges",
                &vg,
            ],
        ),
        ("lvmlockctl", vec!["--info"]),
    ] {
        let out = output(program, &args);
        text.push_str(&format!(
            "\n$ {program} {}\n{}{}",
            args.join(" "),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    text
}

/// VG에 있는 LV 이름 중 `prefix`로 시작하는 것
fn lvs(prefix: &str) -> Vec<String> {
    let out = output("lvs", &["--noheadings", "-o", "lv_name", &vg()]);
    assert!(out.status.success(), "{out:?}{}", state());
    let mut names: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| l.starts_with(prefix))
        .collect();
    names.sort();
    names
}

/// 볼륨 LV의 `lvs` 필드 하나
fn lv_field(id: Uuid, field: &str) -> String {
    let target = format!("{}/{}", vg(), lv(id));
    let out = output("lvs", &["--noheadings", "-o", field, &target]);
    assert!(out.status.success(), "{out:?}{}", state());
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// 볼륨 LV의 물리 익스텐트 구간(PV, 처음, 끝)을 세그먼트 순서대로
fn pe_ranges(id: Uuid) -> Vec<(String, u64, u64)> {
    let target = format!("{}/{}", vg(), lv(id));
    let out = output("lvs", &["--noheadings", "-o", "seg_pe_ranges", &target]);
    assert!(out.status.success(), "{out:?}{}", state());
    String::from_utf8(out.stdout)
        .unwrap()
        .split_whitespace()
        .map(|range| {
            let (pv, pes) = range.rsplit_once(':').expect("PV:FIRST-LAST");
            let (first, last) = pes.split_once('-').expect("FIRST-LAST");
            (
                pv.to_string(),
                first.parse().unwrap(),
                last.parse().unwrap(),
            )
        })
        .collect()
}

/// 볼륨 LV가 이 노드에서 켜져 있는지(`lv_attr` 다섯째 글자 `a`)
fn is_active(id: Uuid) -> bool {
    lv_field(id, "lv_attr").chars().nth(4) == Some('a')
}

/// 볼륨 LV가 이 노드에서 배타로 켜져 있는지
fn is_exclusive(id: Uuid) -> bool {
    lv_field(id, "lv_active_exclusively") == "active exclusively"
}

fn qemu_img(args: &[&str]) {
    let status = Command::new("qemu-img").args(args).status().unwrap();
    assert!(status.success(), "qemu-img {args:?} failed");
}

/// `qemu-io` 명령 하나를 실행하고 성공했는지 돌려준다. `read -P`는 패턴이 다르면 실패한다.
fn qemu_io(path: &Path, format: &str, cmd: &str) -> bool {
    Command::new("qemu-io")
        .args(["-f", format, "-c", cmd])
        .arg(path)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run qemu-io")
        .success()
}

/// `qemu-io` 하나에 명령 여럿. 성공한 쓰기의 수
fn qemu_io_writes(path: &Path, cmds: &[String]) -> usize {
    use std::io::Write;
    let mut io = Command::new("qemu-io")
        .args(["-f", "qcow2", "-d", "unmap"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = io.stdin.take().unwrap();
    let text = cmds.join("\n") + "\nquit\n";
    let feed = std::thread::spawn(move || stdin.write_all(text.as_bytes()));
    let out = io.wait_with_output().unwrap();
    feed.join().unwrap().unwrap();
    let out = String::from_utf8_lossy(&out.stdout);
    out.matches("wrote ").count()
}

#[tokio::test]
async fn create_zeroes_activates_exclusively_resizes_and_deletes() {
    let _serial = SERIAL.lock().await;
    let pool = shared_pool();
    let storage = storage();

    // 앞 볼륨이 쓴 자리에 새 볼륨이 놓여도 0으로 읽힌다: 만들 때 켜지 않으므로(`-Zn`) LVM은 채우지
    // 않고 드라이버가 모두 0으로 채운다. 이 노드가 켠 LV는 켜진 채로도 지운다.
    let old = Uuid::now_v7();
    storage
        .create_volume(&pool, old, 64 * MIB, RAW)
        .await
        .unwrap();
    storage.activate_volume(&pool, old, RAW).await.unwrap();
    assert!(qemu_io(&device(old), "raw", "write -P 0xab 0 64M"));
    storage.delete_volume(&pool, old, RAW).await.unwrap();
    assert!(lvs(&lv(old)).is_empty(), "{}", state());

    // 만든 뒤에는 꺼져 있다. 크기는 1 MiB 배수로 올린다.
    let id = Uuid::now_v7();
    let path = storage
        .create_volume(&pool, id, 64 * MIB - 1, RAW)
        .await
        .unwrap();
    assert_eq!(path, device(id));
    assert!(!path.exists(), "{}", state());
    assert!(!is_active(id), "{}", state());
    let info = storage.volume_info(&pool, id, RAW).await.unwrap();
    assert_eq!(info.virtual_bytes, 64 * MIB);
    assert_eq!(info.allocated_bytes, 64 * MIB);
    let err = orbivisor_driver::disk_location(&pool, Path::new(MNT), id, RAW).unwrap_err();
    assert!(matches!(err, DriverError::VolumeNotActive(_)), "{err:?}");
    assert!(storage.target_reads_zero(&pool).await.unwrap());

    // 켜면 이 노드에서만(배타로) 켜지고 장치가 생긴다. 내용은 모두 0이다.
    storage.activate_volume(&pool, id, RAW).await.unwrap();
    assert!(path.exists(), "{}", state());
    assert!(is_exclusive(id), "{}", state());
    assert!(qemu_io(&path, "raw", "read -P 0 0 64M"), "{}", state());
    let location = orbivisor_driver::disk_location(&pool, Path::new(MNT), id, RAW).unwrap();
    assert_eq!(location, DiskLocation::Path(path.clone(), DiskKind::Block));
    assert!(storage.active_volumes(&pool).await.unwrap().contains(&id));
    // 이미 켜져 있어도 된다.
    storage.activate_volume(&pool, id, RAW).await.unwrap();

    let capacity = storage.capacity(&pool).await.unwrap();
    assert!(capacity.total_bytes > 0, "{capacity:?}");
    assert!(
        capacity.available_bytes < capacity.total_bytes,
        "{capacity:?}"
    );

    let again = storage.create_volume(&pool, id, 64 * MIB, RAW).await;
    assert!(
        matches!(again, Err(DriverError::VolumeExists(_))),
        "{again:?}"
    );
    assert!(!storage.supports_snapshots(&pool, RAW));
    let snap = storage.snapshot_create(&pool, id, RAW, "s1").await;
    assert!(matches!(snap, Err(DriverError::InvalidSpec(_))), "{snap:?}");

    // 켜진 볼륨을 늘리면 내용은 그대로다.
    assert!(qemu_io(&path, "raw", "write -P 0xcd 0 1M"));
    storage
        .resize_volume(&pool, id, RAW, 128 * MIB)
        .await
        .unwrap();
    let info = storage.volume_info(&pool, id, RAW).await.unwrap();
    assert_eq!(info.virtual_bytes, 128 * MIB);
    assert!(qemu_io(&path, "raw", "read -P 0xcd 0 1M"));

    // 끄면 장치가 없어진다. 이미 꺼져 있어도 된다.
    storage.deactivate_volume(&pool, id, RAW).await.unwrap();
    assert!(!path.exists(), "{}", state());
    assert!(!is_active(id), "{}", state());
    assert!(!storage.active_volumes(&pool).await.unwrap().contains(&id));
    storage.deactivate_volume(&pool, id, RAW).await.unwrap();

    // 꺼진 볼륨은 늘린 부분을 채우는 동안만 켠다. 이미 그 크기 이상이면 아무것도 하지 않는다(줄이지
    // 않는다).
    storage
        .resize_volume(&pool, id, RAW, 192 * MIB)
        .await
        .unwrap();
    assert!(!is_active(id), "{}", state());
    storage
        .resize_volume(&pool, id, RAW, 32 * MIB)
        .await
        .unwrap();
    let info = storage.volume_info(&pool, id, RAW).await.unwrap();
    assert_eq!(info.virtual_bytes, 192 * MIB);

    storage.delete_volume(&pool, id, RAW).await.unwrap();
    assert!(lvs(&lv(id)).is_empty(), "{}", state());
    let gone = storage.volume_info(&pool, id, RAW).await;
    assert!(
        matches!(gone, Err(DriverError::VolumeNotFound(_))),
        "{gone:?}"
    );
    let gone = storage.activate_volume(&pool, id, RAW).await;
    assert!(
        matches!(gone, Err(DriverError::VolumeNotFound(_))),
        "{gone:?}"
    );
    storage.deactivate_volume(&pool, id, RAW).await.unwrap();
    let gone = storage.delete_volume(&pool, id, RAW).await;
    assert!(
        matches!(gone, Err(DriverError::VolumeNotFound(_))),
        "{gone:?}"
    );
}

/// 늘린 부분은 0으로 읽힌다: 바로 뒤에 놓였다가 지운 볼륨의 데이터가 보이지 않는다. 꺼진 볼륨은 늘린
/// 뒤에도 꺼져 있고, 켜진 볼륨(실행 중인 VM)은 켠 채로 채운다. 다 채우면 표시 태그를 뗀다. 크기
/// 늘리기가 남긴 태그는 켜기(VM 시작)가 마저 채운다.
#[tokio::test]
async fn resize_zeroes_the_new_part() {
    let _serial = SERIAL.lock().await;
    let pool = shared_pool();
    let storage = storage();

    // 작은 볼륨 바로 뒤에 놓인 볼륨을 패턴으로 채우고 지운다. 작은 볼륨을 늘리면 그 자리를 다시 쓴다.
    let id = Uuid::now_v7();
    storage
        .create_volume(&pool, id, 4 * MIB, RAW)
        .await
        .unwrap();
    let old = Uuid::now_v7();
    storage
        .create_volume(&pool, old, 64 * MIB, RAW)
        .await
        .unwrap();
    // 패턴 볼륨이 바로 뒤 익스텐트에 놓여야 늘린 부분이 그 자리를 다시 쓴다.
    let (small, pattern) = (pe_ranges(id), pe_ranges(old));
    let (pv, _, last) = small.last().unwrap().clone();
    let (pattern_pv, pattern_first, _) = pattern[0].clone();
    assert!(
        pv == pattern_pv && pattern_first == last + 1,
        "the pattern LV is not right after the volume: {small:?} {pattern:?}{}",
        state()
    );
    storage.activate_volume(&pool, old, RAW).await.unwrap();
    assert!(qemu_io(&device(old), "raw", "write -P 0xab 0 64M"));
    storage.deactivate_volume(&pool, old, RAW).await.unwrap();
    storage.delete_volume(&pool, old, RAW).await.unwrap();

    storage.activate_volume(&pool, id, RAW).await.unwrap();
    assert!(qemu_io(&device(id), "raw", "write -P 0xcd 0 4M"));
    storage.deactivate_volume(&pool, id, RAW).await.unwrap();
    storage
        .resize_volume(&pool, id, RAW, 68 * MIB)
        .await
        .unwrap();
    assert!(!is_active(id), "{}", state());
    assert_eq!(lv_field(id, "lv_tags"), "", "{}", state());
    let grown = pe_ranges(id);
    assert!(
        grown
            .iter()
            .any(|(p, first, last)| *p == pattern_pv && (*first..=*last).contains(&pattern_first)),
        "the new part is not on the pattern LV's extents: {grown:?} {pattern:?}{}",
        state()
    );
    storage.activate_volume(&pool, id, RAW).await.unwrap();
    assert!(qemu_io(&device(id), "raw", "read -P 0xcd 0 4M"));
    assert!(
        qemu_io(&device(id), "raw", "read -P 0 4M 64M"),
        "{}",
        state()
    );

    // 켜진 볼륨은 켠 채로 늘리고 채운다.
    storage
        .resize_volume(&pool, id, RAW, 72 * MIB)
        .await
        .unwrap();
    assert!(is_exclusive(id), "{}", state());
    assert_eq!(lv_field(id, "lv_tags"), "", "{}", state());
    assert!(
        qemu_io(&device(id), "raw", "read -P 0 4M 68M"),
        "{}",
        state()
    );

    // 늘린 부분을 다 채우지 못해 태그가 남았으면 켜기가 장치를 내주기 전에 마저 채우고 뗀다.
    assert!(qemu_io(&device(id), "raw", "write -P 0xef 68M 4M"));
    storage.deactivate_volume(&pool, id, RAW).await.unwrap();
    let tag = format!("opl-zero-from-{}", 68 * MIB);
    let target = format!("{}/{}", vg(), lv(id));
    let out = output("lvchange", &["-q", "--addtag", &tag, &target]);
    assert!(out.status.success(), "{out:?}{}", state());
    storage.activate_volume(&pool, id, RAW).await.unwrap();
    assert_eq!(lv_field(id, "lv_tags"), "", "{}", state());
    assert!(qemu_io(&device(id), "raw", "read -P 0xcd 0 4M"));
    assert!(
        qemu_io(&device(id), "raw", "read -P 0 68M 4M"),
        "{}",
        state()
    );
    storage.deactivate_volume(&pool, id, RAW).await.unwrap();
    storage.delete_volume(&pool, id, RAW).await.unwrap();
}

/// 장치를 연 채로는 끌 수 없다(실행 중인 VM의 디스크). 끄기는 실패하고 LV는 켜진 채 남는다.
#[tokio::test]
async fn an_open_volume_stays_active() {
    let _serial = SERIAL.lock().await;
    let pool = shared_pool();
    let storage = storage();
    let id = Uuid::now_v7();
    storage
        .create_volume(&pool, id, 64 * MIB, RAW)
        .await
        .unwrap();
    storage.activate_volume(&pool, id, RAW).await.unwrap();
    let open = std::fs::File::open(device(id)).unwrap();
    let err = storage.deactivate_volume(&pool, id, RAW).await;
    assert!(err.is_err(), "{err:?}{}", state());
    assert!(is_active(id), "{}", state());
    drop(open);
    storage.deactivate_volume(&pool, id, RAW).await.unwrap();
    assert!(!is_active(id), "{}", state());
    storage.delete_volume(&pool, id, RAW).await.unwrap();
}

#[tokio::test]
async fn imports_vmdk_and_cleans_up_failed_import() {
    let _serial = SERIAL.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let pool = shared_pool();
    let storage = storage();

    // 알려진 패턴의 raw → vmdk. 가상 크기는 LV의 extent 크기로 올라간다.
    let pattern: Vec<u8> = (0..MIB as usize).map(|i| (i % 251) as u8).collect();
    let raw = tmp.path().join("src.raw");
    std::fs::write(&raw, &pattern).unwrap();
    let vmdk = tmp.path().join("src.vmdk");
    qemu_img(&[
        "convert",
        "-q",
        "-f",
        "raw",
        "-O",
        "vmdk",
        raw.to_str().unwrap(),
        vmdk.to_str().unwrap(),
    ]);
    storage
        .check_import_source(&vmdk, SourceFormat::Vmdk)
        .await
        .unwrap();
    let id = Uuid::now_v7();
    let path = storage
        .import_volume(&pool, id, &vmdk, SourceFormat::Vmdk, RAW)
        .await
        .unwrap();
    assert_eq!(path, device(id));
    // 써 넣은 뒤 끈다.
    assert!(!is_active(id), "{}", state());
    let info = storage.volume_info(&pool, id, RAW).await.unwrap();
    assert!(info.virtual_bytes >= MIB, "{info:?}");
    storage.activate_volume(&pool, id, RAW).await.unwrap();
    let mut head = vec![0u8; MIB as usize];
    std::fs::File::open(&path)
        .unwrap()
        .read_exact(&mut head)
        .unwrap();
    assert!(head == pattern, "imported contents differ");
    // 원본 뒤는 0이다.
    let rest = format!("read -P 0 1M {}", info.virtual_bytes - MIB);
    assert!(qemu_io(&path, "raw", &rest));
    storage.deactivate_volume(&pool, id, RAW).await.unwrap();
    storage.delete_volume(&pool, id, RAW).await.unwrap();

    // 원본을 읽지 못하면 LV를 남기지 않는다.
    let missing = Uuid::now_v7();
    let err = storage
        .import_volume(
            &pool,
            missing,
            &tmp.path().join("missing.vmdk"),
            SourceFormat::Vmdk,
            RAW,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
    assert!(lvs(&lv(missing)).is_empty(), "{}", state());
}

#[tokio::test]
async fn copies_within_and_across_backends() {
    let _serial = SERIAL.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let pool = shared_pool();
    let local = dir_pool(tmp.path());
    let storages = Storages::new("qemu-img", Arc::new(DirStorage::new("qemu-img", MNT)))
        .with_lvm_shared(Arc::new(storage()));
    let qcow2 = ImageFormat::Qcow2;

    let src = Uuid::now_v7();
    storages
        .create_volume(&pool, src, 64 * MIB, RAW)
        .await
        .unwrap();
    storages.activate_volume(&pool, src, RAW).await.unwrap();
    assert!(qemu_io(&device(src), "raw", "write -P 0xab 0 64k"));
    storages.deactivate_volume(&pool, src, RAW).await.unwrap();

    // 원본은 볼륨 LV를 켜서 읽게 하고, 놓으면 끈다. 스냅샷은 없다.
    let source = storages.volume_source(&pool, src, RAW, None).await.unwrap();
    assert_eq!(source.path, device(src));
    assert_eq!(source.size_bytes, 64 * MIB);
    assert!(is_exclusive(src), "{}", state());
    storages
        .release_source(&pool, src, RAW, None)
        .await
        .unwrap();
    assert!(!is_active(src), "{}", state());
    let snap = storages.volume_source(&pool, src, RAW, Some("s1")).await;
    assert!(matches!(snap, Err(DriverError::InvalidSpec(_))), "{snap:?}");
    assert!(!is_active(src), "{}", state());

    // 같은 풀 안: 새 LV로. 끝나면 둘 다 꺼져 있다.
    let copy = Uuid::now_v7();
    storages
        .copy_volume(&pool, src, RAW, None, false, &pool, copy, RAW)
        .await
        .unwrap();
    assert!(!is_active(src) && !is_active(copy), "{}", state());
    let info = storages.volume_info(&pool, copy, RAW).await.unwrap();
    assert_eq!(info.virtual_bytes, 64 * MIB);
    storages.activate_volume(&pool, copy, RAW).await.unwrap();
    assert!(qemu_io(&device(copy), "raw", "read -P 0xab 0 64k"));
    assert!(qemu_io(&device(copy), "raw", "read -P 0 64k 1M"));
    storages.deactivate_volume(&pool, copy, RAW).await.unwrap();

    // 디렉터리 풀로: qcow2로
    let out = Uuid::now_v7();
    storages
        .copy_volume(&pool, src, RAW, None, false, &local, out, qcow2)
        .await
        .unwrap();
    assert!(!is_active(src), "{}", state());
    let out_path = DirStorage::volume_path(&local, Path::new(MNT), out, qcow2);
    assert!(qemu_io(&out_path, "qcow2", "read -P 0xab 0 64k"));

    // 디렉터리 풀에서 돌아오기: qcow2 → raw LV
    assert!(qemu_io(&out_path, "qcow2", "write -P 0x5a 0 64k"));
    let back = Uuid::now_v7();
    storages
        .copy_volume(&local, out, qcow2, None, false, &pool, back, RAW)
        .await
        .unwrap();
    assert!(!is_active(back), "{}", state());
    storages.activate_volume(&pool, back, RAW).await.unwrap();
    assert!(qemu_io(&device(back), "raw", "read -P 0x5a 0 64k"));
    storages.deactivate_volume(&pool, back, RAW).await.unwrap();

    // 스냅샷에서는 복사할 수 없고 대상 LV를 남기지 않는다.
    let missing = Uuid::now_v7();
    let err = storages
        .copy_volume(&pool, src, RAW, Some("s1"), false, &pool, missing, RAW)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
    assert!(lvs(&lv(missing)).is_empty(), "{}", state());

    for id in [src, copy, back] {
        storages.delete_volume(&pool, id, RAW).await.unwrap();
        assert!(lvs(&lv(id)).is_empty(), "{}", state());
    }
    storages.delete_volume(&local, out, qcow2).await.unwrap();
}

/// 두꺼운 LV는 데이터를 함께 쓸 수 없으므로 연결 복제를 만들지 못하고(아무것도 만들지 않는다) 평탄화할 것도 없다.
/// 기반 스냅샷도 없으므로 풀기는 할 일이 없다.
#[tokio::test]
async fn shared_lvm_pools_make_no_linked_clones() {
    let pool = shared_pool();
    let storage = storage();
    let (base, clone) = (Uuid::now_v7(), Uuid::now_v7());
    storage
        .create_volume(&pool, base, 16 * MIB, RAW)
        .await
        .unwrap();
    let err = storage
        .link_clone(&pool, base, RAW, clone)
        .await
        .unwrap_err();
    assert!(
        matches!(err, DriverError::InvalidSpec(ref m) if m.contains("cannot make linked clones")),
        "{err:?}"
    );
    assert!(lvs(&lv(clone)).is_empty(), "{}", state());
    let err = storage.flatten_volume(&pool, base, RAW).await.unwrap_err();
    assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
    storage.release_base(&pool, base, RAW).await.unwrap();
    storage.delete_volume(&pool, base, RAW).await.unwrap();
    assert!(lvs(&lv(base)).is_empty(), "{}", state());
}

const QCOW2: ImageFormat = ImageFormat::Qcow2;

/// 계획 91-2 탐침 ①(설계 §6.1·§14): 옛 무늬를 쓰고 지운 자리에 만든 qcow2 볼륨은 LV를 0으로 채우지 않았는데도 0만
/// 읽힌다(`preallocation=off` — 쓰지 않은 클러스터는 0). 가상 크기는 태그, 사용량은 LV 크기다. 꺼진 볼륨 늘리기(LV +
/// `qemu-img resize`)·같은 VG 복사(qcow2 → qcow2)·디렉터리 풀로 복사도 본다.
#[tokio::test]
async fn qcow2_volumes_read_zeroes_without_zeroing() {
    let _serial = SERIAL.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let pool = shared_pool();
    let storage = storage();

    let old = Uuid::now_v7();
    storage
        .create_volume(&pool, old, 256 * MIB, RAW)
        .await
        .unwrap();
    storage.activate_volume(&pool, old, RAW).await.unwrap();
    assert!(qemu_io(&device(old), "raw", "write -P 0xab 0 256M"));
    let old_ranges = pe_ranges(old);
    storage.delete_volume(&pool, old, RAW).await.unwrap();

    let id = Uuid::now_v7();
    let path = storage
        .create_volume(&pool, id, 128 * MIB, QCOW2)
        .await
        .unwrap();
    assert!(!is_active(id), "{}", state());
    let info = storage.volume_info(&pool, id, QCOW2).await.unwrap();
    assert_eq!(info.virtual_bytes, 128 * MIB);
    // measure(128 MiB) + 여유 64 MiB를 1 MiB로 올린 LV
    assert!(info.allocated_bytes >= 192 * MIB, "{info:?}");
    assert!(lv_field(id, "lv_tags").contains(&format!("opl-vsize-{}", 128 * MIB)));
    storage.activate_volume(&pool, id, QCOW2).await.unwrap();
    assert!(qemu_io(&path, "qcow2", "read -P 0 0 128M"), "{}", state());
    // 0으로 채우지 않았다: 같은 자리에 놓였으면 LV 끝(qcow2가 쓰지 않은 곳)에 옛 무늬가 그대로다.
    let new_ranges = pe_ranges(id);
    if new_ranges.first().map(|r| (&r.0, r.1)) == old_ranges.first().map(|r| (&r.0, r.1)) {
        let tail = format!("read -P 0xab {} 1M", info.allocated_bytes - 2 * MIB);
        assert!(qemu_io(&path, "raw", &tail), "{}", state());
        println!("PROBE qcow2-on-lv: old pattern still on the device, guest reads zeroes");
    }
    assert!(qemu_io(&path, "qcow2", "write -P 0x5a 0 1M"));
    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();

    // 꺼진 볼륨 늘리기: LV를 새 몫까지 늘리고 이미지를 늘린 뒤 끈다. 내용은 그대로, 늘린 곳은 0.
    storage
        .resize_volume(&pool, id, QCOW2, 512 * MIB)
        .await
        .unwrap();
    assert!(!is_active(id), "{}", state());
    let grown = storage.volume_info(&pool, id, QCOW2).await.unwrap();
    assert_eq!(grown.virtual_bytes, 512 * MIB);
    assert!(grown.allocated_bytes >= 576 * MIB, "{grown:?}");
    storage.activate_volume(&pool, id, QCOW2).await.unwrap();
    assert!(qemu_io(&path, "qcow2", "read -P 0x5a 0 1M"));
    assert!(qemu_io(&path, "qcow2", "read -P 0 1M 511M"));
    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();

    // 같은 VG 안 복사(qcow2 → qcow2)와 디렉터리 풀로(qcow2)
    let storages = Storages::new("qemu-img", Arc::new(DirStorage::new("qemu-img", MNT)))
        .with_lvm_shared(Arc::new(storage));
    let copy = Uuid::now_v7();
    storages
        .copy_volume(&pool, id, QCOW2, None, false, &pool, copy, QCOW2)
        .await
        .unwrap();
    assert!(!is_active(id) && !is_active(copy), "{}", state());
    let info = storages.volume_info(&pool, copy, QCOW2).await.unwrap();
    assert_eq!(info.virtual_bytes, 512 * MIB);
    storages.activate_volume(&pool, copy, QCOW2).await.unwrap();
    assert!(qemu_io(&device(copy), "qcow2", "read -P 0x5a 0 1M"));
    assert!(qemu_io(&device(copy), "qcow2", "read -P 0 1M 511M"));
    storages
        .deactivate_volume(&pool, copy, QCOW2)
        .await
        .unwrap();
    let local = dir_pool(tmp.path());
    let out = Uuid::now_v7();
    storages
        .copy_volume(&pool, id, QCOW2, None, false, &local, out, QCOW2)
        .await
        .unwrap();
    let out_path = DirStorage::volume_path(&local, Path::new(MNT), out, QCOW2);
    assert!(qemu_io(&out_path, "qcow2", "read -P 0x5a 0 1M"));

    for v in [id, copy] {
        storages.delete_volume(&pool, v, QCOW2).await.unwrap();
        assert!(lvs(&lv(v)).is_empty(), "{}", state());
    }
    storages.delete_volume(&local, out, QCOW2).await.unwrap();
}

/// 계획 91-3 §7.2·§7.3: 꺼진 공유 LVM qcow2 볼륨의 내부 스냅샷. 예약(`reserve_snapshot`)이 LV를 M×(1+n)+V+여유까지 늘리고
/// (이미 크면 그대로), 가상 크기만큼 쓴 뒤 찍고 전체를 다시 써도 이미지 끝이 LV 안이다(최악 몫). 태그 보기·되돌리기(옛 무늬)·
/// 지우기가 LV를 켜고 끈다.
#[tokio::test]
async fn qcow2_snapshots_fit_in_the_reserved_lv() {
    use orbivisor_types::storage::{SnapshotReserve, qcow2_fully_allocated, snapshot_reserve};
    let _serial = SERIAL.lock().await;
    let pool = shared_pool();
    let storage = storage();
    let id = Uuid::now_v7();
    let path = storage
        .create_volume(&pool, id, 64 * MIB, QCOW2)
        .await
        .unwrap();
    let before = storage.volume_info(&pool, id, QCOW2).await.unwrap();
    let lv_bytes = snapshot_reserve(SnapshotReserve {
        fully_allocated: qcow2_fully_allocated(64 * MIB),
        snapshots_after: 1,
        vmstate_bytes: 0,
    });
    assert!(
        storage
            .reserve_snapshot(&pool, id, QCOW2, lv_bytes)
            .await
            .unwrap()
    );
    let reserved = storage.volume_info(&pool, id, QCOW2).await.unwrap();
    assert!(reserved.allocated_bytes >= lv_bytes, "{reserved:?}");
    assert!(reserved.allocated_bytes > before.allocated_bytes);
    assert_eq!(reserved.virtual_bytes, 64 * MIB);
    // 이미 잡혀 있으면 늘리지 않는다.
    assert!(
        !storage
            .reserve_snapshot(&pool, id, QCOW2, lv_bytes)
            .await
            .unwrap()
    );

    storage.activate_volume(&pool, id, QCOW2).await.unwrap();
    assert!(qemu_io(&path, "qcow2", "write -P 0x11 0 64M"));
    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
    storage
        .snapshot_create(&pool, id, QCOW2, "s1")
        .await
        .unwrap();
    assert!(!is_active(id), "{}", state());
    assert_eq!(
        storage.snapshot_tags(&pool, id, QCOW2).await.unwrap(),
        ["s1"]
    );
    storage.activate_volume(&pool, id, QCOW2).await.unwrap();
    assert!(qemu_io(&path, "qcow2", "write -P 0x22 0 64M"));
    let end = image_end(&path);
    assert!(end <= reserved.allocated_bytes, "{end} > {reserved:?}");
    println!(
        "PROBE snapshot-reserve: image end {end} of LV {} (reserve {lv_bytes})",
        reserved.allocated_bytes
    );
    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();

    storage
        .snapshot_revert(&pool, id, QCOW2, "s1")
        .await
        .unwrap();
    storage.activate_volume(&pool, id, QCOW2).await.unwrap();
    assert!(qemu_io(&path, "qcow2", "read -P 0x11 0 64M"));
    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
    storage
        .snapshot_delete(&pool, id, QCOW2, "s1")
        .await
        .unwrap();
    assert!(
        storage
            .snapshot_tags(&pool, id, QCOW2)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!is_active(id), "{}", state());
    storage.delete_volume(&pool, id, QCOW2).await.unwrap();
}

/// 계획 190: 스냅샷을 지운 뒤 회수하면 LV가 남은 스냅샷까지 센 예약으로 줄고 자료는 그대로다. 줄인 뒤에도 디스크 전체를 다시 쓸
/// 수 있고 다음 스냅샷이 다시 늘린다. 풀이 지우기를 켰으면(`zero`) 돌려줄 부분을 먼저 덮는다.
#[tokio::test]
async fn reclaim_gives_back_the_share_of_deleted_snapshots() {
    use orbivisor_types::storage::{SnapshotReserve, qcow2_fully_allocated, snapshot_reserve};
    const SIZE: u64 = 256 * MIB;
    let reserve = |n| {
        snapshot_reserve(SnapshotReserve {
            fully_allocated: qcow2_fully_allocated(SIZE),
            snapshots_after: n,
            vmstate_bytes: 0,
        })
    };
    let wipe = |mode| Wipe {
        mode,
        encrypted: false,
        progress: Arc::new(|_, _| {}),
    };
    let _serial = SERIAL.lock().await;
    let pool = shared_pool();
    let storage = storage();
    for mode in [WipeMode::None, WipeMode::Zero] {
        let id = Uuid::now_v7();
        let path = storage.create_volume(&pool, id, SIZE, QCOW2).await.unwrap();
        storage
            .reserve_snapshot(&pool, id, QCOW2, reserve(1))
            .await
            .unwrap();
        storage.activate_volume(&pool, id, QCOW2).await.unwrap();
        assert!(qemu_io(&path, "qcow2", "write -P 0x11 0 256M"));
        storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
        storage
            .snapshot_create(&pool, id, QCOW2, "s1")
            .await
            .unwrap();
        // 스냅샷이 있는 채로 일부를 고쳐 쓴다: 고친 자료는 이미지 뒤쪽에 놓인다.
        storage.activate_volume(&pool, id, QCOW2).await.unwrap();
        assert!(qemu_io(&path, "qcow2", "write -P 0x22 0 8M"));
        storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
        // 스냅샷이 남은 동안은 돌려줄 것이 없다.
        let kept = storage
            .reclaim_snapshot(&pool, id, QCOW2, reserve(1), &wipe(mode))
            .await
            .unwrap();
        assert_eq!(kept, None);

        storage
            .snapshot_delete(&pool, id, QCOW2, "s1")
            .await
            .unwrap();
        let before = storage.volume_info(&pool, id, QCOW2).await.unwrap();
        let got = storage
            .reclaim_snapshot(&pool, id, QCOW2, reserve(0), &wipe(mode))
            .await
            .unwrap()
            .expect("there is space to reclaim");
        println!("PROBE reclaim {mode:?}: {got:?} (reserve {})", reserve(0));
        assert!(!is_active(id), "{}", state());
        let after = storage.volume_info(&pool, id, QCOW2).await.unwrap();
        assert_eq!(got.before_bytes, before.allocated_bytes);
        assert_eq!(got.after_bytes, after.allocated_bytes);
        assert!(after.allocated_bytes >= reserve(0), "{after:?}");
        assert!(after.allocated_bytes + 64 * MIB <= before.allocated_bytes);
        assert_eq!(after.virtual_bytes, SIZE);

        storage.activate_volume(&pool, id, QCOW2).await.unwrap();
        assert!(qemu_io(&path, "qcow2", "read -P 0x22 0 8M"));
        assert!(qemu_io(&path, "qcow2", "read -P 0x11 8M 248M"));
        assert!(qemu_io(&path, "qcow2", "write -P 0x33 0 256M"));
        assert!(image_end(&path) <= after.allocated_bytes);
        storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
        assert!(
            storage
                .reserve_snapshot(&pool, id, QCOW2, reserve(1))
                .await
                .unwrap()
        );
        storage.delete_volume(&pool, id, QCOW2).await.unwrap();
    }
}

/// 계획 191: 스냅샷 없이도, 번갈아 쓴 자료의 반을 지운 디스크에는 작은 빈틈만 흩어져 큰 쓰기가 LV 끝에서 자리를 찾지 못한다. LV를
/// 늘리면 같은 쓰기가 끝까지 들어가고, 앞의 자료는 그대로다.
#[tokio::test]
async fn make_room_lets_a_fragmented_image_take_large_writes() {
    let _serial = SERIAL.lock().await;
    let pool = shared_pool();
    let storage = storage();
    let id = Uuid::now_v7();
    let path = storage
        .create_volume(&pool, id, 256 * MIB, QCOW2)
        .await
        .unwrap();
    storage.activate_volume(&pool, id, QCOW2).await.unwrap();
    let cluster = |n: u64| format!("write -P 0x11 {}k 4k", n * 128);
    let fill: Vec<String> = (0..1024)
        .flat_map(|n| [cluster(n), cluster(1024 + n)])
        .collect();
    assert_eq!(qemu_io_writes(&path, &fill), fill.len());
    assert_eq!(qemu_io_writes(&path, &["discard 128M 128M".into()]), 0);
    let large: Vec<String> = (128..256)
        .map(|n| format!("write -P 0x22 {n}M 1M"))
        .collect();
    let before = qemu_io_writes(&path, &large);
    println!(
        "PROBE make_room: {before} of {} writes fit before",
        large.len()
    );
    assert!(before < large.len());

    let size = storage.volume_info(&pool, id, QCOW2).await.unwrap();
    let room = storage.make_room(&pool, id, QCOW2).await.unwrap();
    println!("PROBE make_room: {room:?}");
    let Room::Grown { from, to } = room else {
        panic!("{room:?}{}", state());
    };
    assert_eq!(from, size.allocated_bytes);
    let size = storage.volume_info(&pool, id, QCOW2).await.unwrap();
    assert!(size.allocated_bytes >= to, "{size:?}");
    assert_eq!(qemu_io_writes(&path, &large), large.len());
    assert!(qemu_io(&path, "qcow2", "read -P 0x22 128M 128M"));
    assert!(qemu_io(&path, "qcow2", "read -P 0x11 0 4k"));
    assert!(image_end(&path) > from);
    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
    storage.delete_volume(&pool, id, QCOW2).await.unwrap();
}

/// 계획 190 §2: 스냅샷을 지운 자리에 작은 빈틈이 흩어져 있어도, 회수한 LV에 게스트가 디스크의 남은 곳을 큰 블록으로 끝까지 쓸 수 있다.
/// 크기를 늘리기 전으로 되돌린 볼륨은 늘린 뒤의 스냅샷이 남아 있는 동안 그 몫을 돌려주지 않는다.
#[tokio::test]
async fn reclaim_leaves_room_for_the_rest_of_the_disk_and_larger_snapshots() {
    use orbivisor_types::storage::{SnapshotReserve, qcow2_fully_allocated, snapshot_reserve};
    const SIZE: u64 = 512 * MIB;
    const FILLED: u64 = 400;
    let reserve = |size, n| {
        snapshot_reserve(SnapshotReserve {
            fully_allocated: qcow2_fully_allocated(size),
            snapshots_after: n,
            vmstate_bytes: 0,
        })
    };
    let write_all = |path: &Path, cmds: Vec<String>| {
        assert_eq!(qemu_io_writes(path, &cmds), cmds.len());
    };
    let none = Wipe {
        mode: WipeMode::None,
        encrypted: false,
        progress: Arc::new(|_, _| {}),
    };
    let _serial = SERIAL.lock().await;
    let pool = shared_pool();
    let storage = storage();
    let id = Uuid::now_v7();
    let path = storage.create_volume(&pool, id, SIZE, QCOW2).await.unwrap();
    storage
        .reserve_snapshot(&pool, id, QCOW2, reserve(SIZE, 1))
        .await
        .unwrap();
    storage.activate_volume(&pool, id, QCOW2).await.unwrap();
    write_all(&path, vec![format!("write -P 0x11 0 {FILLED}M")]);
    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
    storage
        .snapshot_create(&pool, id, QCOW2, "s1")
        .await
        .unwrap();
    storage.activate_volume(&pool, id, QCOW2).await.unwrap();
    let scattered = (0..FILLED * 4).map(|i| format!("write -P 0x22 {}k 128k", i * 256));
    write_all(&path, scattered.collect());
    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
    storage
        .snapshot_delete(&pool, id, QCOW2, "s1")
        .await
        .unwrap();
    let got = storage
        .reclaim_snapshot(&pool, id, QCOW2, reserve(SIZE, 0), &none)
        .await
        .unwrap()
        .expect("there is space to reclaim");
    storage.activate_volume(&pool, id, QCOW2).await.unwrap();
    println!(
        "PROBE reclaim scattered: {got:?}, image end {}",
        image_end(&path)
    );
    let rest = (FILLED..SIZE / MIB).map(|i| format!("write -P 0x33 {i}M 1M"));
    write_all(&path, rest.collect());
    assert!(qemu_io(&path, "qcow2", "read -P 0x11 128k 128k"));
    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
    storage.delete_volume(&pool, id, QCOW2).await.unwrap();

    let id = Uuid::now_v7();
    storage
        .create_volume(&pool, id, 128 * MIB, QCOW2)
        .await
        .unwrap();
    storage
        .snapshot_create(&pool, id, QCOW2, "small")
        .await
        .unwrap();
    storage.resize_volume(&pool, id, QCOW2, SIZE).await.unwrap();
    storage
        .snapshot_create(&pool, id, QCOW2, "large")
        .await
        .unwrap();
    storage
        .snapshot_revert(&pool, id, QCOW2, "small")
        .await
        .unwrap();
    let info = storage.volume_info(&pool, id, QCOW2).await.unwrap();
    assert_eq!(info.virtual_bytes, 128 * MIB);
    // 스냅샷을 찍을 때 LV가 모자라면 스스로 늘렸다.
    assert!(info.allocated_bytes >= reserve(SIZE, 2), "{info:?}");
    let got = storage
        .reclaim_snapshot(&pool, id, QCOW2, reserve(128 * MIB, 2), &none)
        .await
        .unwrap();
    assert_eq!(got, None);
    storage.delete_volume(&pool, id, QCOW2).await.unwrap();
}

/// `qemu-storage-daemon`. 버려지면 끝낸다.
struct Daemon(std::process::Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// QMP 소켓에 명령 하나를 보내고 답(`return`)을 돌려준다. 오류 답이면 실패한다.
fn qmp(socket: &Path, command: &str, arguments: serde_json::Value) -> serde_json::Value {
    use std::io::{BufRead, Write};
    let stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
    let mut writer = stream;
    let mut answer = |line: &str| -> serde_json::Value {
        if !line.is_empty() {
            writeln!(writer, "{line}").unwrap();
        }
        loop {
            let mut text = String::new();
            assert!(reader.read_line(&mut text).unwrap() > 0, "QMP closed");
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            if v.get("QMP").is_some() || v.get("return").is_some() || v.get("error").is_some() {
                return v;
            }
        }
    };
    answer("");
    answer(r#"{"execute":"qmp_capabilities"}"#);
    let reply =
        answer(&serde_json::json!({ "execute": command, "arguments": arguments }).to_string());
    assert!(reply.get("error").is_none(), "{command}: {reply}");
    reply["return"].clone()
}

/// `qemu-io` 명령 하나를 NBD 내보내기 `uri`에 실행하고 성공했는지 돌려준다. `discard`가 내보내기까지 가도록
/// `--discard=unmap`으로 연다(아니면 qemu-io 쪽에서 버린다).
fn qemu_io_nbd(uri: &str, cmd: &str) -> bool {
    Command::new("qemu-io")
        .args(["-f", "raw", "--discard=unmap", "-c", cmd, uri])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run qemu-io")
        .success()
}

/// `qemu-img check --output=json`의 이미지 끝(바이트). 깨진 곳이 없어야 한다.
fn image_end(path: &Path) -> u64 {
    let out = Command::new("qemu-img")
        .args(["check", "--output=json", "-f", "qcow2"])
        .arg(path)
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("qemu-img check: {e}: {out:?}"));
    assert_eq!(report["corruptions"].as_u64().unwrap_or(0), 0, "{report}");
    report["image-end-offset"]
        .as_u64()
        .expect("image-end-offset")
}

/// 계획 91-2 첫 일 — QEMU 탐침(설계 §7.3·§8.2): 도는 QEMU(`qemu-storage-daemon` — VM과 같은 블록 층, 우리 명령줄처럼
/// `host_device` 위 `qcow2`, 두 노드 `discard=unmap`)가 연 LV 위 qcow2에 가상 크기만큼 쓰고 내부 스냅샷을 찍은 뒤, LV를
/// `lvextend`하고 **다시 열지 않고** 전체를 다시 쓴다. 다시 쓰기는 처음 LV 크기를 넘는 곳에 클러스터를 잡아야 하므로
/// QEMU가 늘린 장치 끝까지 쓰는지를 본다(이미지 끝 > 처음 LV 크기, 깨진 곳 없음, 새 무늬). 이어 게스트 TRIM(`discard`)이
/// qcow2 지도에서 데이터가 아닌 곳이 되는지 본다. 결과는 `PROBE` 줄로 남긴다.
#[tokio::test]
async fn running_qemu_writes_past_the_old_end_after_lvextend() {
    let _serial = SERIAL.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let pool = shared_pool();
    let storage = storage();
    let id = Uuid::now_v7();
    let path = storage
        .create_volume(&pool, id, 256 * MIB, QCOW2)
        .await
        .unwrap();
    let before = storage
        .volume_info(&pool, id, QCOW2)
        .await
        .unwrap()
        .allocated_bytes;
    // 스냅샷 뒤 전체 다시 쓰기(256 MiB 더)는 처음 LV(256 MiB + 메타데이터 + 여유 64 MiB)에 들어가지 않는다.
    assert!(before < 512 * MIB, "{before}");
    storage.activate_volume(&pool, id, QCOW2).await.unwrap();

    let (nbd, monitor) = (tmp.path().join("nbd.sock"), tmp.path().join("qmp.sock"));
    let daemon = Daemon(
        Command::new("qemu-storage-daemon")
            .arg("--blockdev")
            .arg(format!(
                "driver=host_device,filename={},node-name=f,discard=unmap",
                path.display()
            ))
            .args([
                "--blockdev",
                "driver=qcow2,file=f,node-name=d,discard=unmap",
            ])
            .arg("--nbd-server")
            .arg(format!("addr.type=unix,addr.path={}", nbd.display()))
            .args(["--export", "type=nbd,id=e,node-name=d,writable=on"])
            .arg("--chardev")
            .arg(format!(
                "socket,id=m,path={},server=on,wait=off",
                monitor.display()
            ))
            .args(["--monitor", "chardev=m"])
            .spawn()
            .expect("run qemu-storage-daemon"),
    );
    for _ in 0..100 {
        if nbd.exists() && monitor.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let uri = format!("nbd+unix:///d?socket={}", nbd.display());
    assert!(qemu_io_nbd(&uri, "write -P 0x11 0 256M"), "{}", state());
    qmp(
        &monitor,
        "blockdev-snapshot-internal-sync",
        serde_json::json!({ "device": "d", "name": "s1" }),
    );
    let target = format!("{}/{}", vg(), lv(id));
    let out = output("lvextend", &["-q", "-L", "+384m", &target]);
    assert!(out.status.success(), "{out:?}{}", state());
    let rewrote = qemu_io_nbd(&uri, "write -P 0x22 0 256M");
    // 게스트 TRIM: 앞 64 MiB를 비운다(형식 노드가 클러스터를 놓고 파일 노드가 장치에 BLKDISCARD).
    let trimmed = rewrote && qemu_io_nbd(&uri, "discard 0 64M");
    qmp(&monitor, "quit", serde_json::json!({}));
    drop(daemon);

    let end = image_end(&path);
    println!(
        "PROBE lvextend-under-running-qemu: rewrite after snapshot {} (lv before {before} bytes, image end {end} bytes)",
        if rewrote { "ok" } else { "FAILED" }
    );
    assert!(
        rewrote,
        "running QEMU did not write past the old end of the lv{}",
        state()
    );
    assert!(end > before, "image end {end} <= lv size before {before}");
    assert!(qemu_io(&path, "qcow2", "read -P 0x22 64M 192M"));
    let snapshots = Command::new("qemu-img")
        .args(["snapshot", "-l"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&snapshots.stdout).contains("s1"),
        "{snapshots:?}"
    );
    let map = Command::new("qemu-img")
        .args(["map", "--output=json", "-f", "qcow2"])
        .arg(&path)
        .output()
        .unwrap();
    let map: serde_json::Value = serde_json::from_slice(&map.stdout).unwrap();
    let first = &map[0];
    println!(
        "PROBE guest-trim: discard {} — first map entry {first}",
        if trimmed { "ok" } else { "FAILED" }
    );
    assert!(trimmed);
    assert_eq!(first["start"], 0, "{map}");
    assert_eq!(first["data"], false, "{map}");
    assert!(first["length"].as_u64().unwrap() >= 64 * MIB, "{map}");

    storage.deactivate_volume(&pool, id, QCOW2).await.unwrap();
    storage.delete_volume(&pool, id, QCOW2).await.unwrap();
    assert!(lvs(&lv(id)).is_empty(), "{}", state());
}
