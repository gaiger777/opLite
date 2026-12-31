//! Mock 하이퍼바이저로 조정 규칙(설계 5.3)을 확인한다.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use common::{Env, vm};
use orbivisor_cluster::watch::WatchEvent;
use orbivisor_driver::{
    Capacity, DriverError, EventKind, Hypervisor, MigrateOptions, MigrateTarget, Room,
    SourceFormat, StopMode, Storage, VolumeInfo, VolumeSource,
};
use orbivisor_reconciler::ReconcilerConfig;
use orbivisor_types::node::{Node, NodeSpec, PoolState};
use orbivisor_types::replication::{ReplicaRecovery, ReplicaStatus, ReplicationState};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{PoolBackend, StoragePool, StoragePoolSpec, Volume, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{
    DiskBus, DiskSpec, MigrationStatus, PowerState, RestartPolicy, RunningHardware, ScheduleError,
    VmHaStatus, VmPhase, VmSpec, VmStatus,
};
use uuid::Uuid;

fn running(v: &orbivisor_types::vm::Vm) -> bool {
    v.status.phase == VmPhase::Running
}

#[tokio::test]
async fn starts_assigned_vm_and_records_status() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;

    let got = env.wait(vm.id, "running", running).await;
    let pid = env.pid(vm.id).await.expect("VM was not started");
    assert!(got.status.started_at.is_some());
    assert_eq!(
        got.status,
        VmStatus {
            phase: VmPhase::Running,
            node: Some(env.node),
            pid: Some(pid),
            last_error: None,
            snapshot: None,
            schedule_error: None,
            migration: None,
            // UEFI VM은 켠 노드가 변수 파일을 가진다.
            firmware_node: Some(env.node),
            rule_violations: vec![],
            ha: None,
            // 노드 기록이 없으면(`hotplug` 기능 없음) 핫플러그 배치 없이 켠다.
            hardware: Some(RunningHardware::legacy(&vm.spec)),
            replication: Vec::new(),
            last_recovery: None,
            tpm_sha256: None,
            firmware_copies: Vec::new(),
            firmware_epoch: 0,
            tpm_node: None,
            live_restore: None,
            started_at: got.status.started_at,
            proxy: None,
            guest_os: None,
            fleet_move: None,
            incoming: None,
            gpus: vec![],
            usb: vec![],
            failed_shares: vec![],
            guest_tools: None,
            os_patches: None,
            confidential: None,
            ft: None,
        }
    );
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// 켠 시각(`status.started_at`): 이 노드가 QEMU를 켜고 `running`을 쓸 때 적고, QEMU가 없어지면 지우고, 다시 켜면 새로 적는다.
/// 게스트 재부팅(QEMU는 그대로)은 바꾸지 않는다.
#[tokio::test]
async fn the_start_time_is_set_on_start_and_cleared_on_stop() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    let before = now_ms();
    env.create(&vm).await;
    let first = env
        .wait(vm.id, "running", running)
        .await
        .status
        .started_at
        .expect("started_at");
    assert!((before..=now_ms()).contains(&first), "{first}");
    env.hv
        .guest_event(vm.id, orbivisor_driver::EventKind::Reset);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.get(vm.id).status.started_at, Some(first));

    env.set_power(vm.id, PowerState::Stopped).await;
    let stopped = env
        .wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    assert_eq!(stopped.status.started_at, None);

    tokio::time::sleep(Duration::from_millis(5)).await;
    env.set_power(vm.id, PowerState::Running).await;
    let again = env
        .wait(vm.id, "running again", |v| {
            running(v) && v.status.started_at.is_some()
        })
        .await;
    assert!(again.status.started_at.unwrap() > first);
}

/// 템플릿(계획 58)은 켜라고 해도 켜지 않고 이유를 남긴다. 보통 VM으로 되돌리면 켠다.
#[tokio::test]
async fn never_starts_a_template() {
    let env = Env::start().await;
    let mut vm = vm("tmpl", env.node);
    vm.spec.template = true;
    env.create(&vm).await;

    let got = env
        .wait(vm.id, "refused", |v| v.status.last_error.is_some())
        .await;
    assert_eq!(got.status.phase, VmPhase::Stopped);
    assert_eq!(
        got.status.last_error.as_deref(),
        Some(orbivisor_reconciler::TEMPLATE_NOT_STARTED)
    );
    assert_eq!(env.pid(vm.id).await, None);

    let mut current = env.get(vm.id);
    current.spec.template = false;
    env.cluster
        .update_spec(vm.id, None, current.labels.clone(), &current.spec)
        .await
        .unwrap();
    env.wait(vm.id, "running", running).await;
    assert!(env.pid(vm.id).await.is_some());
}

/// 라이브 복원(계획 68 §11.3) 중인 VM은 Task가 배선을 두고 단계를 넘길 때까지 켜지 않고, 그 뒤에는 배선으로 켠다.
/// 취소 요청이면 다시 켜지 않는다. 라이브 복원이 끝났는데 배선이 남았으면 치우고 보통으로 켠다. reconciler는 라이브 복원
/// 상태를 덮어쓰지 않는다.
#[tokio::test]
async fn live_restore_vms_start_only_with_their_wiring() {
    use orbivisor_types::backup_store::{LiveRestore, LiveRestorePhase};
    use orbivisor_types::runtime::{LiveRestoreDisk, LiveRestoreSource};
    let env = Env::start().await;
    let mut v = vm("lr", env.node);
    let lr = LiveRestore {
        backup: Uuid::now_v7(),
        task: Uuid::now_v7(),
        phase: LiveRestorePhase::Starting,
        done_bytes: 0,
        total_bytes: 0,
        started_at: 1,
        error: None,
        cancel: false,
    };
    v.status.live_restore = Some(lr.clone());
    env.create(&v).await;
    let got = env
        .wait(v.id, "held", |v| {
            v.status.last_error.as_deref() == Some(orbivisor_reconciler::LIVE_RESTORE_NOT_STARTED)
        })
        .await;
    assert_eq!(got.status.phase, VmPhase::Starting);
    assert_eq!(got.status.live_restore, Some(lr.clone()));
    assert_eq!(env.pid(v.id).await, None);

    // 단계를 넘겼어도 배선이 없으면 켜지 않는다.
    let set_lr = |lr: Option<LiveRestore>| {
        let cluster = env.cluster.clone();
        async move {
            let cur = cluster.get::<VmSpec>(v.id).unwrap().unwrap();
            let mut st = cur.status.clone();
            st.live_restore = lr;
            cluster
                .update_status_checked::<VmSpec>(v.id, cur.revision, &st)
                .await
                .unwrap();
        }
    };
    let copying = LiveRestore {
        phase: LiveRestorePhase::Copying,
        ..lr.clone()
    };
    set_lr(Some(copying.clone())).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.pid(v.id).await, None);
    let wiring = [LiveRestoreDisk {
        source: LiveRestoreSource::Nbd {
            socket: "/tmp/x.sock".into(),
            export: "disk0".into(),
        },
        overlay: "/tmp/o.qcow2".into(),
        pivoted: false,
    }];
    env.hv.set_live_restore(v.id, Some(&wiring)).await.unwrap();
    set_lr(Some(LiveRestore {
        error: Some("x".into()),
        ..copying.clone()
    }))
    .await;
    let got = env.wait(v.id, "running", running).await;
    assert_eq!(env.hv.live_launches(v.id), 1);
    assert_eq!(got.status.live_restore.unwrap().error.as_deref(), Some("x"));

    // QEMU가 죽으면 재시작 정책(`never`)과 관계없이 같은 배선으로 다시 켠다.
    let pid = env.pid(v.id).await;
    env.hv.crash(v.id);
    env.wait(v.id, "restarted", |v| running(v) && v.status.pid != pid)
        .await;
    assert_eq!(env.hv.live_launches(v.id), 2);
    assert_eq!(env.get(v.id).spec.power, PowerState::Running);

    // 갈아타는 중(`Pivoting`)에 죽으면 배선으로 다시 켜지 않는다(리뷰 1 I3 — Task가 끝내면 보통 VM으로 켠다).
    set_lr(Some(LiveRestore {
        phase: LiveRestorePhase::Pivoting,
        ..copying.clone()
    }))
    .await;
    env.hv.crash(v.id);
    env.wait(v.id, "held while pivoting", |v| {
        v.status.last_error.as_deref() == Some(orbivisor_reconciler::LIVE_RESTORE_NOT_STARTED)
    })
    .await;
    assert_eq!(env.pid(v.id).await, None);
    assert_eq!(env.hv.live_launches(v.id), 2);

    // 취소 요청이면 꺼진 뒤 다시 켜지 않는다.
    set_lr(Some(LiveRestore {
        cancel: true,
        ..copying.clone()
    }))
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    env.wait(v.id, "held after cancel", |v| {
        v.status.last_error.as_deref() == Some(orbivisor_reconciler::LIVE_RESTORE_NOT_STARTED)
    })
    .await;
    assert_eq!(env.pid(v.id).await, None);

    // 끝났는데(상태 없음) 배선이 남았으면 치우고 보통으로 켠다.
    set_lr(None).await;
    env.wait(v.id, "running normally", running).await;
    assert!(!env.hv.live_restore_wired(v.id));
    assert_eq!(env.hv.live_launches(v.id), 2);
}

#[tokio::test]
async fn ignores_vms_not_assigned_to_this_node() {
    let env = Env::start().await;
    let other = vm("other", Uuid::now_v7());
    let mut unplaced = vm("unplaced", env.node);
    unplaced.spec.node = None;
    let mine = vm("mine", env.node);
    for v in [&other, &unplaced, &mine] {
        env.create(v).await;
    }

    // 마지막에 만든 VM까지 처리했으니 앞의 둘은 이미 건너뛰었다.
    env.wait(mine.id, "running", running).await;
    for v in [&other, &unplaced] {
        assert_eq!(env.pid(v.id).await, None, "{} was started", v.name);
        assert_eq!(env.get(v.id).status, VmStatus::default());
    }
}

#[tokio::test]
async fn stop_escalates_to_force_when_guest_ignores_acpi() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    // Mock 게스트는 ACPI 요청을 무시하므로 acpi_timeout(300ms) 뒤 강제 종료로만 꺼진다.
    env.set_power(vm.id, PowerState::Stopped).await;
    let got = env
        .wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    assert_eq!(got.status.pid, None);
    assert_eq!(env.pid(vm.id).await, None);

    // 다시 켤 수 있다.
    env.set_power(vm.id, PowerState::Running).await;
    env.wait(vm.id, "running again", running).await;
    assert!(env.pid(vm.id).await.is_some());
}

#[tokio::test]
async fn acpi_stop_completes_when_guest_shuts_down() {
    let env = Env::start_with(|c| c.acpi_timeout = Duration::from_secs(60)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopping", |v| v.status.phase == VmPhase::Stopping)
        .await;
    env.hv.guest_shutdown(vm.id);

    // 강제 종료(60초 뒤)를 기다리지 않고 끝난다. 우리가 요청한 종료이므로 오류가 아니다.
    let got = env
        .wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    assert_eq!(got.spec.power, PowerState::Stopped);
    assert_eq!(got.status.last_error, None);
}

#[tokio::test]
async fn cancelled_stop_restarts_vm_when_guest_finishes_shutdown() {
    let env = Env::start_with(|c| c.acpi_timeout = Duration::from_secs(60)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let before = env.wait(vm.id, "running", running).await.status.pid;

    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopping", |v| v.status.phase == VmPhase::Stopping)
        .await;
    // 게스트가 꺼지기 전에 사용자가 마음을 바꿨다.
    env.set_power(vm.id, PowerState::Running).await;
    env.wait(vm.id, "running", running).await;
    // 게스트는 앞서 받은 ACPI 요청대로 꺼진다. 게스트가 스스로 끈 것으로 보면 안 된다.
    env.hv.guest_shutdown(vm.id);

    let got = env
        .wait(vm.id, "restarted", |v| running(v) && v.status.pid != before)
        .await;
    assert_eq!(got.spec.power, PowerState::Running);
}

#[tokio::test]
async fn new_stop_after_cancelled_stop_sends_acpi_again() {
    let env = Env::start_with(|c| c.acpi_timeout = Duration::from_secs(2)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    // 종료를 요청했다가 취소했다. 게스트는 ACPI 요청을 무시한다.
    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopping", |v| v.status.phase == VmPhase::Stopping)
        .await;
    env.set_power(vm.id, PowerState::Running).await;
    env.wait(vm.id, "running", running).await;
    tokio::time::sleep(Duration::from_millis(2300)).await;

    // acpi_timeout이 지난 뒤의 새 종료 요청은 앞선 요청을 이어받지 않고 다시 ACPI부터 보낸다.
    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopping", |v| v.status.phase == VmPhase::Stopping)
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(env.pid(vm.id).await.is_some(), "VM was force-stopped");

    env.hv.guest_shutdown(vm.id);
    let got = env
        .wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    assert_eq!(got.status.last_error, None);
}

#[tokio::test]
async fn unresponsive_vm_is_forced_off_after_acpi_timeout() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    // QMP로 다룰 수 없으니 ACPI 요청은 실패한다. 그래도 acpi_timeout 뒤 강제 종료한다.
    env.hv.set_unresponsive(vm.id, true);
    env.set_power(vm.id, PowerState::Stopped).await;
    let got = env
        .wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    assert_eq!(got.status.pid, None);
    assert_eq!(env.pid(vm.id).await, None);
}

#[tokio::test]
async fn unresponsive_vm_is_reattached_and_reported() {
    // 응답하지 않게 되어도 이벤트는 없으므로 재동기화로 알아챈다.
    let env = Env::start_with(|c| c.resync_interval = Duration::from_millis(200)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;

    env.hv.set_unresponsive(vm.id, true);
    let got = env
        .wait(vm.id, "reported unresponsive", |v| {
            v.status
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("unresponsive"))
        })
        .await;
    // 끄거나 다시 띄우지 않는다.
    assert_eq!(got.status.phase, VmPhase::Running);
    assert_eq!(got.status.pid, pid);
    assert_eq!(got.spec.power, PowerState::Running);
    assert_eq!(env.pid(vm.id).await, pid);

    // 다시 붙으면 오류를 지운다.
    env.hv.set_unresponsive(vm.id, false);
    let got = env
        .wait(vm.id, "recovered", |v| v.status.last_error.is_none())
        .await;
    assert_eq!(got.status.phase, VmPhase::Running);
    assert_eq!(got.status.pid, pid);
    assert_eq!(env.pid(vm.id).await, pid);
}

/// 메모리 스냅샷처럼 QMP를 붙잡는 작업 중인 VM은 응답 없는 VM이 아니다(CI에서 느린 디스크의 메모리 저장).
/// 재동기화가 여러 번 지나도 응답 없음으로 알리지 않고, 끄라고 해도 acpi_timeout을 몇 번 넘기도록 ACPI도
/// 강제 종료도 하지 않는다(응답 없는 VM은 acpi_timeout 뒤 강제 종료 — 위 시험). 작업이 끝나면 ACPI부터 끈다.
#[tokio::test]
async fn busy_vm_is_neither_unresponsive_nor_forced_off() {
    let env = Env::start_with(|c| c.resync_interval = Duration::from_millis(100)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;

    env.hv.hang_next_snapshot_save();
    let hv = env.hv.clone();
    let id = vm.id;
    let save = tokio::spawn(async move { hv.snapshot_save(id, "s", true, false).await });
    env.hv.snapshot_save_reached().await;
    assert_eq!(
        env.hv.inspect(vm.id).await.unwrap().map(|s| s.status),
        Some(orbivisor_driver::RuntimeStatus::Busy("snapshot-save"))
    );

    // 재동기화(0.1초)가 여러 번 지나도 실행 중 그대로이고 오류가 없다.
    tokio::time::sleep(Duration::from_millis(700)).await;
    let got = env.wait(vm.id, "running", running).await;
    assert_eq!(got.status.last_error, None);
    assert_eq!(got.status.pid, pid);

    // 끄라고 해도 작업 중에는 ACPI를 보내지 않고 acpi_timeout(0.3초)을 넘겨도 강제로 끄지 않는다.
    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopping", |v| v.status.phase == VmPhase::Stopping)
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(env.pid(vm.id).await, pid, "VM was stopped while busy");
    assert!(env.hv.stop_requests(vm.id).is_empty());
    let got = env
        .wait(vm.id, "stopping", |v| v.status.phase == VmPhase::Stopping)
        .await;
    assert_eq!(got.status.last_error, None);

    // 작업이 끝나면 스냅샷은 만들어지고 보통 종료(ACPI, 게스트가 무시하면 acpi_timeout 뒤 강제)로 끈다.
    env.hv.release_snapshot_save();
    save.await.unwrap().unwrap();
    assert_eq!(env.hv.snapshots(vm.id), vec![("s".to_string(), true)]);
    env.wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    assert_eq!(env.hv.stop_requests(vm.id), vec![StopMode::Acpi]);
    assert_eq!(env.pid(vm.id).await, None);
}

/// 멈춘 채 남은 VM(표시가 있는 `pause`)은 디스크를 다시 해석하지 않고 이어서 실행한다(LVM이
/// 응답하지 않아도 된다). 지금 `pause`해 둔 VM은 그대로 두고 응답하지 않는다고 알리지 않는다.
#[tokio::test]
async fn vm_left_paused_continues_without_resolving_disks() {
    let env = Env::start_with(|c| c.resync_interval = Duration::from_millis(100)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;
    // 디스크를 해석할 수 없게 한다(볼륨이 없다).
    let current = env.get(vm.id);
    let mut spec = current.spec.clone();
    spec.disks.push(DiskSpec {
        shared: false,
        read_only: false,
        serial: None,
        wwn: None,
        volume: "missing".into(),
        bus: DiskBus::VirtioBlk,
        boot_order: Some(1),
    });
    env.cluster
        .update_spec(vm.id, Some(current.revision), current.labels, &spec)
        .await
        .unwrap();

    env.hv.pause(vm.id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let got = env.get(vm.id);
    assert_eq!(got.status.last_error, None);
    assert_eq!(got.status.phase, VmPhase::Running);
    assert!(env.hv.is_paused(vm.id));

    env.hv.leave_paused(vm.id);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while env.hv.is_paused(vm.id) {
        assert!(std::time::Instant::now() < deadline, "VM stayed paused");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let got = env.get(vm.id);
    assert_eq!(got.status.last_error, None);
    assert_eq!(got.status.pid, pid);
}

/// 계획 91-3 §7.3 안전망: 쓸 자리가 없어(`ENOSPC`) 스스로 멈춘 VM은 끄거나 이어서 실행하지 않고 상태 글로 디스크·VG를
/// 알린다. 다시 돌면 글을 지운다.
#[tokio::test]
async fn vm_paused_without_space_names_the_disk_and_volume_group() {
    let env = Env::start_with(|c| c.resync_interval = Duration::from_millis(100)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;
    let pool: StoragePool = Resource::new(
        "san",
        StoragePoolSpec {
            backend: PoolBackend::LvmShared {
                vg: "sanvg".into(),
                iscsi: None,
                nvme: None,
            },
            nodes: vec![],
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    let volume: Volume = Resource::new(
        "db",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "san".into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    env.cluster.create(&volume).await.unwrap();
    let current = env.get(vm.id);
    let mut spec = current.spec.clone();
    spec.disks.push(DiskSpec {
        shared: false,
        read_only: false,
        serial: None,
        wwn: None,
        volume: "db".into(),
        bus: DiskBus::VirtioBlk,
        boot_order: Some(1),
    });
    env.cluster
        .update_spec(vm.id, Some(current.revision), current.labels, &spec)
        .await
        .unwrap();

    env.hv.set_nospace(vm.id, vec![0]);
    env.hv.set_status(
        vm.id,
        Some(orbivisor_driver::RuntimeStatus::Other("io-error".into())),
    );
    let got = env
        .wait(vm.id, "no space", |v| v.status.last_error.is_some())
        .await;
    assert_eq!(
        got.status.last_error.as_deref(),
        Some(
            "disk 0 (volume db) ran out of space in volume group sanvg; the VM is paused until \
             the volume has room"
        )
    );
    assert_eq!(got.status.phase, VmPhase::Running);
    assert_eq!(got.status.pid, pid);

    env.hv.set_nospace(vm.id, vec![]);
    env.hv.set_status(vm.id, None);
    env.wait(vm.id, "cleared", |v| v.status.last_error.is_none())
        .await;
}

/// 계획 109: `ENOSPC`가 아닌 디스크 I/O 오류(QMP `BLOCK_IO_ERROR`)는 QEMU가 게스트에 돌려줄 뿐 VM이 계속 돈다. 재조정기는
/// 최근 오류를 상태 글로 디스크·볼륨·풀과 함께 알리고, 오류가 오래되면(창 60초) 지운다.
#[tokio::test]
async fn disk_io_errors_name_the_disk_and_pool_while_the_vm_runs() {
    let env = Env::start_with(|c| c.resync_interval = Duration::from_millis(100)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;
    let pool: StoragePool = Resource::new(
        "flaky",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: "/srv/flaky".into(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    let volume: Volume = Resource::new(
        "data",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "flaky".into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    env.cluster.create(&volume).await.unwrap();
    let current = env.get(vm.id);
    let mut spec = current.spec.clone();
    spec.disks.push(DiskSpec {
        shared: false,
        read_only: false,
        serial: None,
        wwn: None,
        volume: "data".into(),
        bus: DiskBus::VirtioBlk,
        boot_order: Some(1),
    });
    env.cluster
        .update_spec(vm.id, Some(current.revision), current.labels, &spec)
        .await
        .unwrap();

    let error = |age| orbivisor_driver::DiskIoError {
        position: 0,
        operation: "write".into(),
        reason: "Input/output error".into(),
        count: 7,
        age,
    };
    env.hv
        .set_io_errors(vm.id, vec![error(Duration::from_secs(1))]);
    let got = env
        .wait(vm.id, "io error", |v| v.status.last_error.is_some())
        .await;
    assert_eq!(
        got.status.last_error.as_deref(),
        Some(
            "disk 0 (volume data) in storage pool flaky failed to write: Input/output error (7 errors); \
             the guest sees the errors and the VM keeps running"
        )
    );
    assert_eq!(got.status.phase, VmPhase::Running);
    assert_eq!(got.status.pid, pid);

    // 마지막 오류가 창보다 오래되면 지운다.
    env.hv
        .set_io_errors(vm.id, vec![error(Duration::from_secs(61))]);
    env.wait(vm.id, "cleared", |v| v.status.last_error.is_none())
        .await;
}

#[tokio::test]
async fn host_kill_does_not_turn_power_off() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let before = env.wait(vm.id, "running", running).await.status.pid;

    // 호스트의 SIGTERM처럼 우리가 요청하지 않은, 게스트 밖에서 일어난 종료
    env.hv.stop(vm.id, StopMode::Force).await.unwrap();

    let got = env
        .wait(vm.id, "restarted", |v| running(v) && v.status.pid != before)
        .await;
    assert_eq!(got.spec.power, PowerState::Running);
    assert_eq!(got.status.last_error, None);
    assert_eq!(env.pid(vm.id).await, got.status.pid);
}

#[tokio::test]
async fn force_stop_does_not_wait_for_acpi() {
    let env = Env::start_with(|c| c.acpi_timeout = Duration::from_secs(60)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopping", |v| v.status.phase == VmPhase::Stopping)
        .await;
    // Mock 게스트는 ACPI를 무시한다. 강제 종료가 없으면 60초 뒤에야 꺼진다.
    env.force_stop(vm.id);

    let got = env
        .wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    assert_eq!(got.status.last_error, None);
    assert_eq!(env.pid(vm.id).await, None);
}

/// 마지막 읽기를 부른 VM과 그때 QEMU가 아직 있었는지(계획 87-3)
#[derive(Default)]
struct Reads {
    hv: std::sync::OnceLock<Arc<orbivisor_driver::MockHypervisor>>,
    seen: Mutex<Vec<(Uuid, bool)>>,
}

#[async_trait]
impl orbivisor_driver::FinalRead for Reads {
    async fn final_read(&self, id: Uuid) {
        let alive = self.hv.get().unwrap().inspect(id).await.unwrap().is_some();
        self.seen.lock().unwrap().push((id, alive));
    }
}

/// 계획 87-3: reconciler는 QEMU를 끄기 직전(ACPI 요청·강제 종료 모두)에 계량기의 마지막 읽기를 부른다 — 그때 QEMU는 아직 있다.
#[tokio::test]
async fn stopping_reads_the_meter_one_last_time_before_the_qemu_goes() {
    let reads = Arc::new(Reads::default());
    let meter = reads.clone();
    let env = Env::start_with(|c| {
        c.acpi_timeout = Duration::from_secs(60);
        c.final_read = Some(meter);
    })
    .await;
    reads.hv.set(env.hv.clone()).ok().unwrap();
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;
    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopping", |v| v.status.phase == VmPhase::Stopping)
        .await;
    env.force_stop(vm.id);
    env.wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    let seen = reads.seen.lock().unwrap().clone();
    // ACPI 요청 앞에 한 번, 강제 종료 앞에 한 번
    assert_eq!(seen, [(vm.id, true), (vm.id, true)]);
}

#[tokio::test]
async fn force_stop_is_ignored_while_power_is_running() {
    let env = Env::start_with(|c| c.acpi_timeout = Duration::from_secs(60)).await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let before = env.wait(vm.id, "running", running).await.status.pid;

    env.force_stop(vm.id);
    // 명령이 처리될 시간을 준다.
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_eq!(env.pid(vm.id).await, before);
    assert_eq!(env.get(vm.id).status.phase, VmPhase::Running);

    // 무시한 명령이 남아 있다가 뒤이은 종료를 강제 종료로 바꾸지 않는다.
    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopping", |v| v.status.phase == VmPhase::Stopping)
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.get(vm.id).status.phase, VmPhase::Stopping);
    assert_eq!(env.pid(vm.id).await, before, "VM was force-stopped");
}

#[tokio::test]
async fn guest_shutdown_turns_power_off() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    env.hv.guest_shutdown(vm.id);

    // 다시 켜지 않고 원하는 상태를 꺼짐으로 바꾼다.
    let got = env
        .wait(vm.id, "powered off", |v| {
            v.spec.power == PowerState::Stopped && v.status.phase == VmPhase::Stopped
        })
        .await;
    assert_eq!(got.status.last_error, None);
    assert_eq!(env.pid(vm.id).await, None);
}

/// 예약 작업이 남긴 오류
fn busy() -> ScheduleError {
    ScheduleError {
        code: "vm_busy".into(),
        message: "vm busy".into(),
    }
}

#[tokio::test]
async fn power_off_keeps_current_snapshot() {
    let env = Env::start().await;
    let mut vm = vm("web", env.node);
    let snapshot = Uuid::now_v7();
    vm.status.snapshot = Some(snapshot);
    vm.status.schedule_error = Some(busy());
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    env.hv.guest_shutdown(vm.id);

    // 상태를 새로 써도 스냅샷 위치와 예약 오류는 reconciler가 지우지 않는다.
    let got = env
        .wait(vm.id, "powered off", |v| {
            v.spec.power == PowerState::Stopped && v.status.phase == VmPhase::Stopped
        })
        .await;
    assert_eq!(got.status.snapshot, Some(snapshot));
    assert_eq!(got.status.schedule_error, Some(busy()));
}

/// 리더가 쓰는 위반과 HA 기록은 작업자가 VM을 읽고 status를 쓰는 사이에 바뀌어도 덮지 않는다.
#[tokio::test]
async fn status_writes_keep_rule_violations_and_ha_record() {
    let env = Env::start().await;
    let mut vm = vm("web", env.node);
    vm.spec.power = PowerState::Stopped;
    env.create(&vm).await;
    env.wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;

    // 작업자가 VM을 읽고 시작하는 사이에 쓴다.
    env.hv.delay_starts(Duration::from_millis(300));
    env.set_power(vm.id, PowerState::Running).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let current = env.get(vm.id);
    assert_ne!(current.status.phase, VmPhase::Running);
    let record = VmHaStatus {
        relocations: vec![100],
        error: Some("gave up".into()),
        ..Default::default()
    };
    let mut status = current.status.clone();
    status.rule_violations = vec!["keep-apart".into()];
    status.ha = Some(record.clone());
    env.cluster
        .update_status_checked::<VmSpec>(vm.id, current.revision, &status)
        .await
        .unwrap();

    let got = env.wait(vm.id, "running", running).await;
    assert_eq!(got.status.rule_violations, ["keep-apart"]);
    assert_eq!(got.status.ha, Some(record.clone()));

    // 끄면서 쓰는 status도 지킨다.
    env.hv.guest_shutdown(vm.id);
    let got = env
        .wait(vm.id, "powered off", |v| {
            v.spec.power == PowerState::Stopped && v.status.phase == VmPhase::Stopped
        })
        .await;
    assert_eq!(got.status.rule_violations, ["keep-apart"]);
    assert_eq!(got.status.ha, Some(record));
}

/// 복제 상태(복제 Task·리더가 씀)와 복제본으로 한 HA 복구 기록(리더가 씀)은 작업자가 VM을 읽고 status를 쓰는 사이에
/// 바뀌어도 덮지 않는다.
#[tokio::test]
async fn status_writes_keep_replication_written_meanwhile() {
    let env = Env::start().await;
    let mut vm = vm("web", env.node);
    vm.spec.power = PowerState::Stopped;
    env.create(&vm).await;
    env.wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;

    // 작업자가 VM을 읽고 시작하는 사이에 쓴다.
    env.hv.delay_starts(Duration::from_millis(300));
    env.set_power(vm.id, PowerState::Running).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let current = env.get(vm.id);
    assert_ne!(current.status.phase, VmPhase::Running);
    let replica = ReplicaStatus {
        state: ReplicationState::Ready,
        generation: Some(Uuid::now_v7()),
        synced_at: Some(100),
        ..ReplicaStatus::pending(Uuid::now_v7())
    };
    let recovery = ReplicaRecovery {
        from: Uuid::now_v7(),
        node: env.node,
        synced_at: 100,
        at: 200,
    };
    let mut status = current.status.clone();
    status.replication = vec![replica.clone()];
    status.last_recovery = Some(recovery);
    env.cluster
        .update_status_checked::<VmSpec>(vm.id, current.revision, &status)
        .await
        .unwrap();

    let got = env.wait(vm.id, "running", running).await;
    assert_eq!(got.status.replication, std::slice::from_ref(&replica));
    assert_eq!(got.status.last_recovery, Some(recovery));

    // 끄면서 쓰는 status도 지킨다.
    env.hv.guest_shutdown(vm.id);
    let got = env
        .wait(vm.id, "powered off", |v| {
            v.spec.power == PowerState::Stopped && v.status.phase == VmPhase::Stopped
        })
        .await;
    assert_eq!(got.status.replication, [replica]);
    assert_eq!(got.status.last_recovery, Some(recovery));
}

#[tokio::test]
async fn crash_restarts_vm_with_on_failure_policy() {
    let env = Env::start().await;
    let mut vm = vm("web", env.node);
    vm.spec.restart = RestartPolicy::OnFailure;
    env.create(&vm).await;
    let before = env.wait(vm.id, "running", running).await.status.pid;

    env.hv.crash(vm.id);

    let got = env
        .wait(vm.id, "restarted", |v| running(v) && v.status.pid != before)
        .await;
    assert_eq!(got.spec.power, PowerState::Running);
    assert_eq!(got.status.last_error, None);
    assert_eq!(env.pid(vm.id).await, got.status.pid);
}

#[tokio::test]
async fn crash_without_restart_policy_marks_failed() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    env.hv.crash(vm.id);

    let got = env
        .wait(vm.id, "failed", |v| v.status.phase == VmPhase::Failed)
        .await;
    assert_eq!(got.spec.power, PowerState::Stopped);
    assert_eq!(got.status.last_error.as_deref(), Some("VM crashed"));
    assert_eq!(env.pid(vm.id).await, None);
}

#[tokio::test]
async fn repeated_crashes_give_up() {
    let env = Env::start().await;
    let mut vm = vm("web", env.node);
    vm.spec.restart = RestartPolicy::OnFailure;
    env.create(&vm).await;

    // 하네스 설정은 1분 안에 3번 실패하면 포기한다.
    let mut last = None;
    for _ in 0..3 {
        let got = env
            .wait(vm.id, "running", |v| running(v) && v.status.pid != last)
            .await;
        last = got.status.pid;
        env.hv.crash(vm.id);
    }

    let got = env
        .wait(vm.id, "failed", |v| v.status.phase == VmPhase::Failed)
        .await;
    assert_eq!(got.spec.power, PowerState::Stopped);
    assert_eq!(
        got.status.last_error.as_deref(),
        Some("VM crashed; gave up after 3 failures")
    );
    assert_eq!(env.pid(vm.id).await, None);
}

#[tokio::test]
async fn permanent_start_failure_marks_failed() {
    let env = Env::start().await;
    env.hv
        .fail_next_start(DriverError::StartFailed("no firmware".into()));
    let vm = vm("web", env.node);
    env.create(&vm).await;

    let got = env
        .wait(vm.id, "failed", |v| v.status.phase == VmPhase::Failed)
        .await;
    assert_eq!(got.spec.power, PowerState::Stopped);
    assert_eq!(
        got.status.last_error.as_deref(),
        Some("failed to start: QEMU failed to start: no firmware")
    );
}

#[tokio::test]
async fn transient_start_failure_is_retried() {
    let env = Env::start().await;
    env.hv.fail_next_start(DriverError::Timeout("qmp"));
    let vm = vm("web", env.node);
    env.create(&vm).await;

    let got = env.wait(vm.id, "running", running).await;
    assert_eq!(got.status.last_error, None);
    assert_eq!(got.spec.power, PowerState::Running);
}

/// 다른 프로세스가 디스크 이미지를 잠가 둔 동안(죽은 노드의 NFS 임대 등)은 실패로 세지 않고
/// 다시 시도한다. 하네스는 3번 실패하면 포기하지만 그보다 많이 잠겨 있어도 결국 켠다.
#[tokio::test]
async fn locked_image_is_retried_without_counting_failures() {
    let env = Env::start().await;
    env.hv.fail_next_starts(
        (0..4).map(|_| DriverError::ImageLocked("Failed to get \"write\" lock".into())),
    );
    let (since, _) = env.cluster.list::<VmSpec>().unwrap();
    let mut watch = env.cluster.watch(since).unwrap();
    let vm = vm("web", env.node);
    env.create(&vm).await;

    let got = env.wait(vm.id, "running", running).await;
    assert_eq!(got.status.last_error, None);
    assert_eq!(got.spec.power, PowerState::Running);
    assert_eq!(env.hv.launches().len(), 5);
    // 잠긴 동안의 status는 Starting과 잠금 문구이고 Failed가 되지 않는다.
    let mut locked = 0;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), watch.next())
            .await
            .unwrap()
            .unwrap();
        let WatchEvent::Put {
            kind: Kind::Vm,
            resource,
        } = event
        else {
            continue;
        };
        if resource.id != vm.id {
            continue;
        }
        let status = &resource.status;
        assert_ne!(status["phase"], "failed");
        if status["last_error"] == "disk image is locked by another process; retrying" {
            assert_eq!(status["phase"], "starting");
            locked += 1;
        }
        if status["phase"] == "running" {
            break;
        }
    }
    assert!(locked >= 1);
}

#[tokio::test]
async fn unresolvable_volume_marks_failed() {
    let env = Env::start().await;
    let mut vm = vm("web", env.node);
    vm.spec.disks.push(DiskSpec {
        shared: false,
        read_only: false,
        serial: None,
        wwn: None,
        volume: "missing".into(),
        bus: DiskBus::VirtioBlk,
        boot_order: Some(1),
    });
    env.create(&vm).await;

    let got = env
        .wait(vm.id, "failed", |v| v.status.phase == VmPhase::Failed)
        .await;
    assert_eq!(
        got.status.last_error.as_deref(),
        Some("volume \"missing\" not found")
    );
    assert_eq!(env.pid(vm.id).await, None);
}

/// NFS를 지원하지 않는 노드(macOS)에 놓인 NFS 풀 디스크의 VM은 기다려도 시작할 수 없으므로
/// 다시 시도하지 않고 끄고 이유를 남긴다(노드는 풀을 준비되지 않았다고 알린다).
#[cfg(not(target_os = "linux"))]
#[tokio::test]
async fn nfs_disk_on_a_node_without_nfs_powers_off() {
    let env = Env::start().await;
    let pool: StoragePool = Resource::new(
        "nas",
        StoragePoolSpec {
            backend: PoolBackend::Nfs {
                server: "nas".into(),
                export: "/srv/vm".into(),
                options: None,
            },
            nodes: vec![],
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    let volume: Volume = Resource::new(
        "root",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "nas".into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    env.cluster.create(&volume).await.unwrap();
    let mut me: Node = Resource::new(
        "n1",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "a".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    me.id = env.node;
    let unsupported = PoolState {
        pool_id: pool.id,
        ready: false,
        error: Some("nfs pools are not supported on macOS".into()),
        ..Default::default()
    };
    me.status.pools.insert("nas".into(), unsupported);
    env.cluster.create(&me).await.unwrap();
    let mut vm = vm("web", env.node);
    vm.spec.disks.push(DiskSpec {
        shared: false,
        read_only: false,
        serial: None,
        wwn: None,
        volume: "root".into(),
        bus: DiskBus::VirtioBlk,
        boot_order: Some(1),
    });
    env.create(&vm).await;

    let got = env
        .wait(vm.id, "failed", |v| v.status.phase == VmPhase::Failed)
        .await;
    assert_eq!(got.spec.power, PowerState::Stopped);
    assert!(
        got.status
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("not supported")),
        "{:?}",
        got.status.last_error
    );
    assert_eq!(env.pid(vm.id).await, None);
}

/// 풀이 이 노드에서 준비되지 않았으면(NFS 서버가 멈춤 등) 시작을 미루고 다시 시도한다. 실패로 세지
/// 않으므로 오래 걸려도 포기하고 끄지 않는다.
#[tokio::test]
async fn unavailable_pool_is_retried_without_powering_off() {
    let env = Env::start().await;
    let pool: StoragePool = Resource::new(
        "local",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: "/pools/local".into(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    let volume: Volume = Resource::new(
        "root",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "local".into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    env.cluster.create(&volume).await.unwrap();
    let mut me: Node = Resource::new(
        "n1",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "a".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    me.id = env.node;
    let down = PoolState {
        pool_id: pool.id,
        ready: false,
        error: Some("pool directory not responding".into()),
        ..Default::default()
    };
    me.status.pools.insert("local".into(), down);
    env.cluster.create(&me).await.unwrap();
    let mut vm = vm("web", env.node);
    vm.spec.disks.push(DiskSpec {
        shared: false,
        read_only: false,
        serial: None,
        wwn: None,
        volume: "root".into(),
        bus: DiskBus::VirtioBlk,
        boot_order: Some(1),
    });
    env.create(&vm).await;

    let got = env
        .wait(vm.id, "waiting for the pool", |v| {
            v.status.phase == VmPhase::Starting
                && v.status
                    .last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("pool directory not responding"))
        })
        .await;
    assert_eq!(got.spec.power, PowerState::Running);
    // 재시작 포기 횟수(3번)보다 훨씬 많이 다시 시도해도 끄지 않는다.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let got = env.get(vm.id);
    assert_eq!(got.spec.power, PowerState::Running);
    assert_eq!(got.status.phase, VmPhase::Starting);
    assert_eq!(env.pid(vm.id).await, None);

    // 풀이 준비되면 시작한다.
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.pools.get_mut("local").unwrap().ready = true;
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    let got = env.wait(vm.id, "running", running).await;
    assert_eq!(got.status.last_error, None);
}

#[tokio::test]
async fn restarted_reconciler_keeps_running_vms() {
    let mut env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let before = env.wait(vm.id, "running", running).await;

    env.stop_reconciler().await;
    env.start_reconciler();

    // 새 reconciler가 첫 동기화를 마쳤는지는 새 VM이 뜨는 것으로 확인한다.
    let probe = common::vm("probe", env.node);
    env.create(&probe).await;
    env.wait(probe.id, "probe running", running).await;

    assert_eq!(env.pid(vm.id).await, before.status.pid);
    assert_eq!(env.get(vm.id).status, before.status);
}

/// 정지한 VM을 만들고 reconciler가 처리할 때까지 기다린다.
async fn stopped_vm(env: &Env) -> orbivisor_types::vm::Vm {
    let mut vm = vm("web", env.node);
    vm.spec.power = PowerState::Stopped;
    env.create(&vm).await;
    env.wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    vm
}

#[tokio::test]
async fn restore_tag_is_used_by_next_start_only() {
    let env = Env::start().await;
    let vm = stopped_vm(&env).await;

    env.restore_on_start(vm.id, "snap-1");
    env.set_power(vm.id, PowerState::Running).await;
    env.wait(vm.id, "running", running).await;
    assert_eq!(env.hv.launches(), vec![(vm.id, Some("snap-1".into()))]);

    // 한 번 쓰면 사라진다. 다음 시작은 처음부터 부팅한다.
    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    env.set_power(vm.id, PowerState::Running).await;
    env.wait(vm.id, "running again", running).await;
    assert_eq!(
        env.hv.launches(),
        vec![(vm.id, Some("snap-1".into())), (vm.id, None)]
    );
}

#[tokio::test]
async fn cleared_restore_tag_is_not_used() {
    let env = Env::start().await;
    let vm = stopped_vm(&env).await;

    env.restore_on_start(vm.id, "snap-1");
    env.clear_restore(vm.id);
    env.set_power(vm.id, PowerState::Running).await;
    env.wait(vm.id, "running", running).await;
    assert_eq!(env.hv.launches(), vec![(vm.id, None)]);
}

#[tokio::test]
async fn failed_restore_marks_failed_and_consumes_tag() {
    let env = Env::start().await;
    let vm = stopped_vm(&env).await;

    // 일시 오류라도 다시 시도하지 않는다. 태그 없이 다시 시작하면 처음부터 부팅하게 된다.
    env.hv.fail_next_start(DriverError::Timeout("qmp"));
    env.restore_on_start(vm.id, "snap-1");
    env.set_power(vm.id, PowerState::Running).await;
    let got = env
        .wait(vm.id, "failed", |v| v.status.phase == VmPhase::Failed)
        .await;
    assert_eq!(got.spec.power, PowerState::Stopped);
    assert_eq!(
        got.status.last_error.as_deref(),
        Some("failed to restore snapshot snap-1: timed out waiting for qmp")
    );
    assert_eq!(env.pid(vm.id).await, None);

    env.set_power(vm.id, PowerState::Running).await;
    env.wait(vm.id, "running", running).await;
    assert_eq!(
        env.hv.launches(),
        vec![(vm.id, Some("snap-1".into())), (vm.id, None)]
    );
}

#[tokio::test]
async fn status_writes_keep_snapshot_position_written_meanwhile() {
    let env = Env::start().await;
    let vm = stopped_vm(&env).await;

    // 작업자가 VM을 읽고 시작하는 사이에 Task 실행기가 현재 스냅샷 위치를, 예약 작업이 예약 오류를 쓴다.
    env.hv.delay_starts(Duration::from_millis(300));
    env.set_power(vm.id, PowerState::Running).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let current = env.get(vm.id);
    assert_ne!(current.status.phase, VmPhase::Running);
    let snapshot = Uuid::now_v7();
    let status = VmStatus {
        snapshot: Some(snapshot),
        schedule_error: Some(busy()),
        ..current.status.clone()
    };
    env.cluster
        .update_status_checked::<VmSpec>(vm.id, current.revision, &status)
        .await
        .unwrap();

    // 작업자가 쓴 Running status가 그 값을 덮지 않는다.
    env.wait(vm.id, "running", running).await;
    assert_eq!(env.get(vm.id).status.snapshot, Some(snapshot));
    assert_eq!(env.get(vm.id).status.schedule_error, Some(busy()));
}

/// status를 쓰다 revision 불일치로 다시 읽었을 때 그 사이 다른 노드로 옮겨졌으면 쓰지 않는다(낡은
/// 로컬 저장소로 다시 시작한 노드가 HA로 옮겨 간 VM의 status를 덮지 않게).
#[tokio::test]
async fn status_is_not_written_after_the_vm_moved_away_meanwhile() {
    let env = Env::start().await;
    let vm = stopped_vm(&env).await;

    // 작업자가 VM을 읽고 시작하는 사이에 VM을 다른 노드로 옮긴다.
    env.hv.hold_next_start();
    env.set_power(vm.id, PowerState::Running).await;
    env.hv.start_held().await;
    let current = env.get(vm.id);
    assert_ne!(current.status.phase, VmPhase::Running);
    let mut spec = current.spec.clone();
    spec.node = Some(Uuid::now_v7());
    let revision = env
        .cluster
        .update_spec(vm.id, Some(current.revision), current.labels.clone(), &spec)
        .await
        .unwrap();
    env.hv.release_start();

    // 시작이 끝난 뒤 Running status를 쓰려다 revision 불일치로 다시 읽고 멈춘다.
    let deadline = std::time::Instant::now() + common::WAIT;
    while env.pid(vm.id).await.is_none() {
        assert!(std::time::Instant::now() < deadline, "not started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let now = env.get(vm.id);
    assert_eq!(now.revision, revision);
    assert_eq!(now.status, current.status);
}

/// 볼륨 켜기·끄기를 적는 저장소. 켜기는 늘 성공한다. reconciler는 켜기·끄기만 부른다.
#[derive(Default)]
struct Activations {
    calls: Mutex<Vec<(&'static str, Uuid)>>,
    /// 켜기 때마다 이 VM의 저장된 phase를 `phases`에 적는다.
    watch: std::sync::OnceLock<(Arc<orbivisor_cluster::Cluster>, Uuid)>,
    phases: Mutex<Vec<VmPhase>>,
    /// `make_room`의 답(차례로). 없으면 풀이 가득 찼다.
    rooms: Mutex<std::collections::VecDeque<Result<Room, DriverError>>>,
}

impl Activations {
    fn deactivated(&self) -> Vec<Uuid> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|(call, _)| *call == "deactivate")
            .map(|&(_, id)| id)
            .collect()
    }
}

#[async_trait]
impl Storage for Activations {
    async fn activate_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.calls.lock().unwrap().push(("activate", id));
        if let Some((cluster, vm)) = self.watch.get() {
            let vm = cluster.get::<VmSpec>(*vm).unwrap().unwrap();
            self.phases.lock().unwrap().push(vm.status.phase);
        }
        Ok(())
    }
    async fn deactivate_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.calls.lock().unwrap().push(("deactivate", id));
        Ok(())
    }
    async fn share_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.calls.lock().unwrap().push(("share", id));
        Ok(())
    }
    async fn exclusive_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.calls.lock().unwrap().push(("exclusive", id));
        Ok(())
    }
    async fn make_room(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<Room, DriverError> {
        self.calls.lock().unwrap().push(("room", id));
        let next = self.rooms.lock().unwrap().pop_front();
        next.unwrap_or(Ok(Room::PoolFull))
    }
    async fn create_volume(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: u64,
        _: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        unreachable!()
    }
    async fn import_volume(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: &Path,
        _: SourceFormat,
        _: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        unreachable!()
    }
    async fn check_import_source(&self, _: &Path, _: SourceFormat) -> Result<(), DriverError> {
        unreachable!()
    }
    async fn delete_volume(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        unreachable!()
    }
    async fn volume_info(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
    ) -> Result<VolumeInfo, DriverError> {
        unreachable!()
    }
    async fn capacity(&self, _: &StoragePool) -> Result<Capacity, DriverError> {
        unreachable!()
    }
    fn supports_snapshots(&self, _: &StoragePool, _: ImageFormat) -> bool {
        unreachable!()
    }
    async fn snapshot_create(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
        _: &str,
    ) -> Result<(), DriverError> {
        unreachable!()
    }
    async fn snapshot_revert(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
        _: &str,
    ) -> Result<(), DriverError> {
        unreachable!()
    }
    async fn snapshot_delete(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
        _: &str,
    ) -> Result<(), DriverError> {
        unreachable!()
    }
    async fn snapshot_tags(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
    ) -> Result<Vec<String>, DriverError> {
        unreachable!()
    }
    async fn resize_volume(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
        _: u64,
    ) -> Result<(), DriverError> {
        unreachable!()
    }
    async fn volume_source(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
        _: Option<&str>,
    ) -> Result<VolumeSource, DriverError> {
        unreachable!()
    }
    async fn release_source(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
        _: Option<&str>,
    ) -> Result<(), DriverError> {
        unreachable!()
    }
    async fn copy_volume(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
        _: Option<&str>,
        _: bool,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        unreachable!()
    }
}

/// `storage`로 볼륨을 켜고 끄는 reconciler와, dir 풀 볼륨 `root`를 디스크로 쓰는 VM `web`(아직
/// 만들지 않았다)
async fn disk_vm(storage: Arc<Activations>) -> (Env, Volume, orbivisor_types::vm::Vm) {
    disk_vm_with(storage, |_| {}).await
}

/// [`disk_vm`]. 설정을 `tweak`으로 바꾼다.
async fn disk_vm_with(
    storage: Arc<Activations>,
    tweak: impl FnOnce(&mut ReconcilerConfig),
) -> (Env, Volume, orbivisor_types::vm::Vm) {
    let env = Env::start_with(|c| {
        c.storage = storage;
        tweak(c);
    })
    .await;
    let pool: StoragePool = Resource::new(
        "local",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: "/pools/local".into(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    let root: Volume = Resource::new(
        "root",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "local".into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    env.cluster.create(&root).await.unwrap();
    let mut vm = vm("web", env.node);
    vm.spec.disks.push(DiskSpec {
        shared: false,
        read_only: false,
        serial: None,
        wwn: None,
        volume: "root".into(),
        bus: DiskBus::VirtioBlk,
        boot_order: Some(1),
    });
    (env, root, vm)
}

async fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + common::WAIT;
    while !done() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// 계획 191: 쓸 자리가 없어 멈춘 VM은 이벤트를 받자마자 볼륨을 늘려 이어서 실행한다. 늘리지 못하면 멈춘 채 까닭을 알리고 다시 해
/// 본다.
#[tokio::test]
async fn a_vm_paused_without_space_goes_on_once_its_volume_has_grown() {
    let storage = Arc::new(Activations::default());
    let (env, root, mut vm) = disk_vm(storage.clone()).await;
    let mut data: Volume = Resource::new("data", root.spec.clone());
    data.id = Uuid::now_v7();
    env.cluster.create(&data).await.unwrap();
    let mut disk = vm.spec.disks[0].clone();
    (disk.volume, disk.boot_order) = ("data".into(), None);
    vm.spec.disks.push(disk);
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;
    let rooms = || {
        let calls = storage.calls.lock().unwrap();
        let ids = calls.iter().filter(|c| c.0 == "room").map(|c| c.1);
        ids.collect::<Vec<_>>()
    };
    let pause = |disks| {
        env.hv.set_nospace(vm.id, disks);
        let stopped = orbivisor_driver::RuntimeStatus::Other("io-error".into());
        env.hv.set_status(vm.id, Some(stopped));
        env.hv.guest_event(vm.id, EventKind::NoSpace);
    };
    let resumes = || {
        let all = env.hv.pause_calls(vm.id);
        all.iter().filter(|c| **c == "resume").count()
    };
    let grown = Room::Grown { from: 1, to: 2 };
    storage.rooms.lock().unwrap().push_back(Ok(grown));
    pause(vec![0]);
    // 다시 맞추는 주기(30초)를 기다리지 않는다.
    wait_until("이어서 실행하지 않음", || resumes() == 1).await;
    assert_eq!(rooms(), [root.id]);
    let got = env.get(vm.id);
    assert_eq!((got.status.last_error, got.status.pid), (None, pid));

    // 하나라도 늘리지 못하면 알리고, 잠시 뒤 늘어나면 이어서 실행하고 글을 지운다. 이미 늘린 볼륨은 또 늘리지 않는다.
    // 상태를 쓰면 곧바로 다시 맞추므로 글을 볼 때까지 늘리지 못하게 둔다.
    let held = || Err(DriverError::Timeout("another node to stop using the lv"));
    let answers = std::iter::once(Ok(grown)).chain(std::iter::repeat_with(held).take(50));
    storage.rooms.lock().unwrap().extend(answers);
    pause(vec![0, 1]);
    let got = env
        .wait(vm.id, "error", |v| v.status.last_error.is_some())
        .await;
    assert_eq!(
        got.status.last_error.as_deref(),
        Some(
            "disk 1 (volume data) ran out of space in storage pool local and could not be given more: timed out \
             waiting for another node to stop using the lv; the VM is paused; will retry"
        )
    );
    *storage.rooms.lock().unwrap() = [Ok(grown)].into();
    wait_until("다시 하지 않음", || resumes() == 2).await;
    env.wait(vm.id, "cleared", |v| v.status.last_error.is_none())
        .await;

    let asked = rooms();
    assert_eq!(asked[..2], [root.id, root.id]);
    assert!(asked.len() > 3 && asked[2..].iter().all(|id| *id == data.id));

    // 멈춘 동안에는 다시 맞출 때마다 묻는다.
    let limits = std::iter::repeat_with(|| Ok(Room::AtLimit)).take(50);
    storage.rooms.lock().unwrap().extend(limits);
    pause(vec![0]);
    let got = env
        .wait(vm.id, "error", |v| v.status.last_error.is_some())
        .await;
    assert_eq!(
        got.status.last_error.as_deref(),
        Some(
            "disk 0 (volume root) ran out of space in storage pool local and may not grow any further; the VM is \
             paused; stop it and move the disk to another storage pool"
        )
    );
    assert_eq!((got.status.phase, got.status.pid), (VmPhase::Running, pid));
    assert_eq!(resumes(), 2);
}

/// 계획 191: 두 노드가 함께 돌리는 VM과 라이브 복원 중인 VM은 자리를 늘리지도 이어서 실행하지도 않는다. 백업이 멈춰 둔 VM은 백업이
/// 끝난 뒤 이어서 실행한다.
#[tokio::test]
async fn a_vm_paused_without_space_waits_for_whoever_holds_it() {
    use orbivisor_types::backup_store::{LiveRestore, LiveRestorePhase};
    use orbivisor_types::ft::{FtState, FtStatus};
    let storage = Arc::new(Activations::default());
    let (env, _root, vm) = disk_vm(storage.clone()).await;
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;
    let grown = Room::Grown { from: 1, to: 2 };
    storage.rooms.lock().unwrap().push_back(Ok(grown));
    let rooms = || {
        let calls = storage.calls.lock().unwrap();
        calls.iter().filter(|c| c.0 == "room").count()
    };
    let resumes = || {
        let all = env.hv.pause_calls(vm.id);
        all.iter().filter(|c| **c == "resume").count()
    };
    let pause = || {
        let stopped = orbivisor_driver::RuntimeStatus::Other("io-error".into());
        env.hv.set_status(vm.id, Some(stopped));
        env.hv.guest_event(vm.id, EventKind::NoSpace);
    };
    let hold = async |ft: Option<FtStatus>, lr: Option<LiveRestore>| {
        loop {
            let current = env.get(vm.id);
            let mut status = current.status;
            (status.ft, status.live_restore) = (ft.clone(), lr.clone());
            let write =
                env.cluster
                    .update_status_checked::<VmSpec>(vm.id, current.revision, &status);
            if write.await.is_ok() {
                return;
            }
        }
    };
    let protected = FtStatus {
        state: FtState::Protected,
        secondary: Some(Uuid::now_v7()),
        ..FtStatus::new(env.node)
    };
    hold(Some(protected), None).await;
    env.hv.set_nospace(vm.id, vec![0]);
    pause();
    let full = "disk 0 (volume root) ran out of space in storage pool local; the VM is paused \
                until the volume has room";
    let told = |v: &orbivisor_types::vm::Vm| v.status.last_error.as_deref() == Some(full);
    env.wait(vm.id, "protected", told).await;
    let restoring = LiveRestore {
        backup: Uuid::now_v7(),
        task: Uuid::now_v7(),
        phase: LiveRestorePhase::Copying,
        done_bytes: 0,
        total_bytes: 0,
        started_at: 1,
        error: None,
        cancel: false,
    };
    hold(None, Some(restoring)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(told(&env.get(vm.id)));
    assert_eq!((rooms(), resumes()), (0, 0));

    // 백업이 멈춰 두었으면 늘리기만 한다.
    env.hv.pause(vm.id).await.unwrap();
    hold(None, None).await;
    wait_until("늘리지 않음", || rooms() == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(resumes(), 0);
    env.hv.resume(vm.id).await.unwrap();
    pause();
    wait_until("이어서 실행하지 않음", || resumes() == 2).await;
    assert_eq!(rooms(), 1);
}

/// 기다리는 동안 `storage`가 볼륨을 `want`대로 끄기를 기다린다.
async fn wait_deactivated(storage: &Activations, want: &[Uuid]) {
    let deadline = std::time::Instant::now() + common::WAIT;
    while storage.deactivated() != want {
        assert!(
            std::time::Instant::now() < deadline,
            "deactivated {:?}, want {want:?}",
            storage.deactivated()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// VM이 멈추면(사용자가 끔, 크래시) QEMU가 끝난 뒤 디스크 볼륨을 한 번 끈다(공유 LVM의 배타
/// 활성화를 풀어 다른 노드가 쓸 수 있게). 실행 중에는 끄지 않는다.
#[tokio::test]
async fn stopped_vm_deactivates_its_disks() {
    let storage = Arc::new(Activations::default());
    let (env, root, vm) = disk_vm(storage.clone()).await;
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(*storage.calls.lock().unwrap(), [("activate", root.id)]);

    env.set_power(vm.id, PowerState::Stopped).await;
    env.wait(vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    wait_deactivated(&storage, &[root.id]).await;

    env.set_power(vm.id, PowerState::Running).await;
    env.wait(vm.id, "running again", running).await;
    env.hv.crash(vm.id);
    env.wait(vm.id, "failed", |v| v.status.phase == VmPhase::Failed)
        .await;
    wait_deactivated(&storage, &[root.id, root.id]).await;
    // 멈춘 VM을 다시 맞춰도 또 끄지 않는다.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(storage.deactivated(), [root.id, root.id]);
}

/// 디스크 볼륨의 크기 늘리기 Task가 실행 중이면 디스크를 켜지 않고 시작을 미룬다(실패로 세지
/// 않는다). Task가 끝나면 시작한다.
#[tokio::test]
async fn start_waits_for_a_resize_of_its_disk() {
    let storage = Arc::new(Activations::default());
    let (env, root, vm) = disk_vm(storage.clone()).await;
    let mut task: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VolumeResize {
                size_bytes: 2 << 30,
            },
            target: root.id,
            node: env.node,
        },
    );
    task.name = task.id.to_string();
    task.status.state = TaskState::Running;
    env.cluster.create(&task).await.unwrap();
    env.create(&vm).await;
    let waiting = env
        .wait(vm.id, "waiting for the resize", |v| {
            v.status
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("being resized"))
        })
        .await;
    assert_eq!(waiting.status.phase, VmPhase::Starting);
    assert_eq!(waiting.spec.power, PowerState::Running);
    // 여러 번 다시 해 본 뒤에도 포기하지 않는다.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let still = env.get(vm.id);
    assert_eq!(still.spec.power, PowerState::Running);
    assert_eq!(still.status.phase, VmPhase::Starting);
    assert!(storage.calls.lock().unwrap().is_empty());
    assert!(env.hv.inspect(vm.id).await.unwrap().is_none());

    let status = TaskStatus {
        state: TaskState::Succeeded,
        error: None,
        progress: None,
        ..Default::default()
    };
    env.cluster
        .update_status::<TaskSpec>(task.id, &status)
        .await
        .unwrap();
    env.wait(vm.id, "running", running).await;
    assert_eq!(*storage.calls.lock().unwrap(), [("activate", root.id)]);
}

/// 아직 기다리는(Pending) 크기 늘리기 Task는 시작을 막지 않는다. 그 Task는 VM의 줄에서 VM을 다시
/// 켜야 끝나는 되돌리기 뒤에 서 있을 수 있어, 막으면 서로 기다린다.
#[tokio::test]
async fn start_does_not_wait_for_a_pending_resize() {
    let storage = Arc::new(Activations::default());
    let (env, root, vm) = disk_vm(storage.clone()).await;
    let mut task: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VolumeResize {
                size_bytes: 2 << 30,
            },
            target: root.id,
            node: env.node,
        },
    );
    task.name = task.id.to_string();
    assert_eq!(task.status.state, TaskState::Pending);
    env.cluster.create(&task).await.unwrap();
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;
    assert_eq!(*storage.calls.lock().unwrap(), [("activate", root.id)]);
}

/// 이미 도는 VM에 다시 붙을 때는 크기 늘리기 Task를 기다리지 않고 디스크를 해석한다(QEMU가 이미
/// 장치를 열었다). 기다리면 실행 중 VM의 크기 늘리기 동안 다시 붙지 못한다.
#[tokio::test]
async fn reattach_does_not_wait_for_a_resize() {
    let storage = Arc::new(Activations::default());
    // 응답하지 않는 VM은 재동기화로 알아채고 다시 붙는다.
    let (env, root, vm) = disk_vm_with(storage.clone(), |c| {
        c.resync_interval = Duration::from_millis(100)
    })
    .await;
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;

    let mut task: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VolumeResize {
                size_bytes: 2 << 30,
            },
            target: root.id,
            node: env.node,
        },
    );
    task.name = task.id.to_string();
    env.cluster.create(&task).await.unwrap();
    // 가짜 하이퍼바이저는 응답하지 않는 VM에 다시 붙지 못한다(디스크를 해석한 뒤 실패한다).
    env.hv.set_unresponsive(vm.id, true);
    let deadline = std::time::Instant::now() + common::WAIT;
    while storage.calls.lock().unwrap().len() < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "disks not resolved: {:?}",
            env.get(vm.id).status
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let got = env
        .wait(vm.id, "reported unresponsive", |v| {
            v.status.last_error.is_some()
        })
        .await;
    let error = got.status.last_error.unwrap();
    assert!(!error.contains("being resized"), "{error}");
    assert_eq!(got.status.phase, VmPhase::Running);
    assert_eq!(got.status.pid, pid);
    assert!(
        storage
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|&call| call == ("activate", root.id))
    );
}

/// 돌던 QEMU가 끝나 곧바로(백오프 없이) 다시 켤 때 디스크를 해석하기 전에 phase를 Starting으로
/// 먼저 기록한다. 저장된 phase가 Running인 채면 그사이 API·Task 실행기가 실행 중 VM으로 보고 디스크를
/// 늘린다(공유 LVM은 늘린 부분을 0으로 채우기 전에 QEMU가 연다).
#[tokio::test]
async fn restart_records_starting_before_resolving_disks() {
    let storage = Arc::new(Activations::default());
    let (env, root, vm) = disk_vm(storage.clone()).await;
    env.create(&vm).await;
    let before = env.wait(vm.id, "running", running).await.status.pid;
    storage
        .watch
        .set((env.cluster.clone(), vm.id))
        .unwrap_or_else(|_| unreachable!());

    // 호스트의 SIGTERM처럼 우리가 요청하지 않은 종료
    env.hv.stop(vm.id, StopMode::Force).await.unwrap();
    let got = env
        .wait(vm.id, "restarted", |v| running(v) && v.status.pid != before)
        .await;
    assert_eq!(got.status.last_error, None);
    assert_eq!(*storage.phases.lock().unwrap(), [VmPhase::Starting]);
    assert_eq!(
        *storage.calls.lock().unwrap(),
        [
            ("activate", root.id),
            ("deactivate", root.id),
            ("activate", root.id)
        ]
    );
}

/// 디스크를 켠 뒤 QEMU가 시작하지 못하면 켠 볼륨을 끈다.
#[tokio::test]
async fn failed_start_deactivates_its_disks() {
    let storage = Arc::new(Activations::default());
    let (env, root, vm) = disk_vm(storage.clone()).await;
    env.hv
        .fail_next_start(DriverError::StartFailed("no firmware".into()));
    env.create(&vm).await;
    env.wait(vm.id, "failed", |v| v.status.phase == VmPhase::Failed)
        .await;
    wait_deactivated(&storage, &[root.id]).await;
    assert_eq!(
        *storage.calls.lock().unwrap(),
        [("activate", root.id), ("deactivate", root.id)]
    );
}

/// opld가 마이그레이션을 보내다 확정 전에 죽고 다시 떴다: 작업자가 원본을 이어서 실행한 뒤 공유로
/// 바꿔 둔 디스크를 다시 배타로 바꾼다(한 번).
#[tokio::test]
async fn rolled_back_migration_makes_disks_exclusive_again() {
    let storage = Arc::new(Activations::default());
    let (mut env, root, vm) = disk_vm(storage.clone()).await;
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    env.stop_reconciler().await;
    let mut status = env.get(vm.id).status;
    status.phase = VmPhase::Migrating;
    status.migration = Some(MigrationStatus {
        node: Uuid::now_v7(),
        task: Uuid::now_v7(),
        disks: vec![],
    });
    env.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();
    let target = MigrateTarget {
        host: "127.0.0.2".into(),
        port: 60000,
        tls_hostname: "127.0.0.2".into(),
    };
    let opts = MigrateOptions {
        bandwidth: None,
        timeout: Duration::from_secs(60),
        switchover_mirrors: false,
        switchover_catch_up: None,
        devices: None,
        before_switchover: None,
    };
    env.hv.migrate(vm.id, &target, &opts).await.unwrap();
    env.start_reconciler();

    env.wait(vm.id, "migration rolled back", |v| {
        running(v) && v.status.migration.is_none()
    })
    .await;
    let deadline = std::time::Instant::now() + common::WAIT;
    while !storage
        .calls
        .lock()
        .unwrap()
        .contains(&("exclusive", root.id))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "disk not made exclusive"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        *storage.calls.lock().unwrap(),
        [("activate", root.id), ("exclusive", root.id)]
    );
}

/// 디스크가 이 노드만 쓰는 상태인지는 메모리에 없다: opld가 다시 뜨면 작업자가 이미 도는 VM의
/// 디스크를 다시 배타로 바꾼다(공유 LVM에서 마이그레이션 중 죽었을 수 있다, 한 번).
#[tokio::test]
async fn restarted_reconciler_makes_running_disks_exclusive() {
    let storage = Arc::new(Activations::default());
    let (mut env, root, vm) = disk_vm(storage.clone()).await;
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(*storage.calls.lock().unwrap(), [("activate", root.id)]);

    env.stop_reconciler().await;
    env.start_reconciler();
    wait_exclusive(&storage, root.id).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        *storage.calls.lock().unwrap(),
        [("activate", root.id), ("exclusive", root.id)]
    );
}

/// 마이그레이션 Task가 VM을 보류했다 풀었다(실패한 마이그레이션): 작업자가 디스크를 다시 배타로
/// 바꾼다.
#[tokio::test]
async fn disks_are_made_exclusive_after_a_migration_ends() {
    let storage = Arc::new(Activations::default());
    let (env, root, vm) = disk_vm(storage.clone()).await;
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    let handle = env.handle();
    handle.begin_migration(vm.id).await;
    handle.end_migration(vm.id);
    wait_exclusive(&storage, root.id).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        *storage.calls.lock().unwrap(),
        [("activate", root.id), ("exclusive", root.id)]
    );
}

async fn wait_exclusive(storage: &Activations, id: Uuid) {
    let deadline = std::time::Instant::now() + common::WAIT;
    while !storage.calls.lock().unwrap().contains(&("exclusive", id)) {
        assert!(
            std::time::Instant::now() < deadline,
            "disk not made exclusive"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
