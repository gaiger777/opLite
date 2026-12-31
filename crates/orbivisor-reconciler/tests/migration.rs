//! 라이브 마이그레이션과 reconciler: 원본 Task가 다루는 동안의 보류, 확정 전에 남은 마이그레이션의
//! 되돌리기, 받은 VM 넘겨받기(설계 §2).

mod common;

use std::time::Duration;

use common::{Env, vm};
use orbivisor_driver::{
    DriverError, Hypervisor, MigrateOptions, MigrateTarget, MirrorOptions, MirrorTarget,
    RuntimeStatus,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{ImageFormat, VmRuntimeSpec};
use orbivisor_types::storage::{Volume, VolumeSpec};
use orbivisor_types::vm::{DiskMove, MigrationStatus, PowerState, Vm, VmPhase, VmSpec};
use uuid::Uuid;

fn running(v: &Vm) -> bool {
    v.status.phase == VmPhase::Running
}

/// 원본 Task처럼 `Migrating`과 대상 노드를 기록한다.
async fn mark_migrating(env: &Env, id: Uuid, node: Uuid) {
    let mut status = env.get(id).status;
    status.phase = VmPhase::Migrating;
    status.migration = Some(MigrationStatus {
        node,
        task: Uuid::now_v7(),
        disks: vec![],
    });
    env.cluster
        .update_status::<VmSpec>(id, &status)
        .await
        .unwrap();
}

fn target() -> MigrateTarget {
    MigrateTarget {
        host: "127.0.0.2".into(),
        port: 60000,
        tls_hostname: "127.0.0.2".into(),
    }
}

fn opts() -> MigrateOptions {
    MigrateOptions {
        bandwidth: None,
        timeout: Duration::from_secs(60),
        switchover_mirrors: false,
        switchover_catch_up: None,
        devices: None,
        before_switchover: None,
    }
}

async fn status_of(env: &Env, id: Uuid) -> Option<RuntimeStatus> {
    env.hv.inspect(id).await.unwrap().map(|s| s.status)
}

#[tokio::test]
async fn held_vm_is_left_alone_until_the_migration_ends() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    let handle = env.handle();
    handle.begin_migration(vm.id).await;
    mark_migrating(&env, vm.id, Uuid::now_v7()).await;
    // 원본이 보낸 뒤 멈췄다. 보류 중이면 작업자가 status를 덮거나 원본을 이어서 실행하지 않는다.
    env.hv.migrate(vm.id, &target(), &opts()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let got = env.get(vm.id);
    assert_eq!(got.status.phase, VmPhase::Migrating);
    assert!(got.status.migration.is_some());
    assert_eq!(
        status_of(&env, vm.id).await,
        Some(RuntimeStatus::Other("postmigrate".into()))
    );

    // Task 없이 끝나면(Task가 되돌리지 못함) 작업자가 표시를 지우고 원본을 이어서 실행한다.
    handle.end_migration(vm.id);
    let got = env
        .wait(vm.id, "migration cleared", |v| {
            running(v) && v.status.migration.is_none()
        })
        .await;
    assert_eq!(got.spec.node, Some(env.node));
    // 작업자는 표시를 지운 뒤에 이어서 실행한다.
    let deadline = std::time::Instant::now() + common::WAIT;
    while status_of(&env, vm.id).await != Some(RuntimeStatus::Running) {
        assert!(std::time::Instant::now() < deadline, "source not resumed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// opld가 마이그레이션을 보내다 확정 전에 죽고 다시 떴다: `begin_migration`이 없으므로 작업자가
/// `Migrating`을 되돌리고 `postmigrate`로 멈춘 원본을 이어서 실행한다.
#[tokio::test]
async fn migration_left_by_a_restart_is_rolled_back() {
    let mut env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;

    env.stop_reconciler().await;
    mark_migrating(&env, vm.id, Uuid::now_v7()).await;
    env.hv.migrate(vm.id, &target(), &opts()).await.unwrap();
    env.start_reconciler();

    let got = env
        .wait(vm.id, "migration rolled back", |v| {
            running(v) && v.status.migration.is_none()
        })
        .await;
    assert_eq!(got.status.pid, pid);
    // 작업자는 표시를 지운 뒤에 이어서 실행한다.
    let deadline = std::time::Instant::now() + common::WAIT;
    while status_of(&env, vm.id).await != Some(RuntimeStatus::Running) {
        assert!(std::time::Instant::now() < deadline, "source not resumed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 마이그레이션이 이 노드로 확정됐다: 받는 중 표시가 있는 멈춘 QEMU를 이어서 실행하고 표시를 지운다.
/// 새로 띄우지 않는다.
#[tokio::test]
async fn received_vm_is_continued_after_the_commit() {
    received_vm_goes_on(RuntimeStatus::Paused).await;
}

/// 계획 191: 보내는 동안 쓸 자리가 없어 멈춘 VM은 `io-error`로 넘어온다. 그것도 이어서 실행한다.
#[tokio::test]
async fn a_vm_that_ran_out_of_space_while_moving_is_continued() {
    received_vm_goes_on(RuntimeStatus::Other("io-error".into())).await;
}

async fn received_vm_goes_on(received: RuntimeStatus) {
    let env = Env::start().await;
    let source = Uuid::now_v7();
    let mut vm = vm("web", source);
    env.create(&vm).await;
    // 원본 노드가 켠 시각: 라이브 마이그레이션은 QEMU를 이어 돌리므로 넘겨받아도 그대로다.
    let mut status = env.get(vm.id).status;
    status.started_at = Some(1_796_000_000_000);
    env.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();
    mark_migrating(&env, vm.id, env.node).await;

    let spec = VmRuntimeSpec {
        tpm_key: None,
        gpus: Vec::new(),
        shares: vec![],
        guest_os: None,
        scsi_controller: false,
        id: vm.id,
        name: vm.name.clone(),
        cpu: vm.spec.cpu.clone(),
        memory_mib: vm.spec.memory_mib,
        firmware: vm.spec.firmware,
        machine: vm.spec.machine,
        disks: vec![],
        nics: vec![],
        guest_agent: false,
        agent_port: false,
        tools_cd: false,
        tools_iso: None,
        hotplug: None,
        cdroms: vec![],
        cloud_init: None,
        tpm: None,
        secure_boot: false,
        freeze_fs: false,
        firmware_epoch: 0,
        keep_tpm: false,
        cpu_resolved: None,
        numa: None,
        host_placement: None,
        pinning: None,
        free_page_reporting: false,
        balloon: false,
        hardened: false,
        confidential: None,
        container: None,
        ft: None,
        appliance: None,
    };
    env.hv
        .start_incoming(&spec, Uuid::now_v7(), "127.0.0.1", 60000..=60099, &[], None)
        .await
        .unwrap();
    env.hv.incoming_wait(vm.id).await.unwrap();
    env.hv.set_status(vm.id, Some(received.clone()));
    // 확정 전에는 원본 노드의 VM이므로 손대지 않는다.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(status_of(&env, vm.id).await, Some(received));
    assert!(env.hv.is_incoming(vm.id));

    // 원본이 확정한다(spec.node만 먼저 바뀌고 status는 아직 원본의 것이다).
    let current = env.get(vm.id);
    vm.spec.node = Some(env.node);
    env.cluster
        .update_spec(vm.id, Some(current.revision), current.labels, &vm.spec)
        .await
        .unwrap();
    let got = env
        .wait(vm.id, "taken over", |v| {
            running(v) && v.status.migration.is_none() && v.status.node == Some(env.node)
        })
        .await;
    assert!(got.status.pid.is_some());
    assert_eq!(got.status.started_at, Some(1_796_000_000_000));
    let deadline = std::time::Instant::now() + common::WAIT;
    while env.hv.is_incoming(vm.id) {
        assert!(std::time::Instant::now() < deadline, "still incoming");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(status_of(&env, vm.id).await, Some(RuntimeStatus::Running));
    assert!(env.hv.launches().is_empty(), "{:?}", env.hv.launches());
}

/// 디스크를 복사한 마이그레이션이 이 노드로 확정됐다(원본이 마무리 전에 멈춤): 넘겨받으며 표시를
/// 지우기 전에 볼륨 기록을 이 노드로 고친다.
#[tokio::test]
async fn taking_over_a_copied_disk_moves_the_volume_record_first() {
    let env = Env::start().await;
    let source = Uuid::now_v7();
    let mut volume: Volume = Resource::new(
        "data",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "local".into(),
            size_bytes: 1 << 20,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    volume.status.node = Some(source);
    env.cluster.create(&volume).await.unwrap();
    let mut vm = vm("web", source);
    env.create(&vm).await;
    let mut status = env.get(vm.id).status;
    status.phase = VmPhase::Migrating;
    status.migration = Some(MigrationStatus {
        node: env.node,
        task: Uuid::now_v7(),
        disks: vec![DiskMove {
            volume: volume.id,
            pool: "fast".into(),
            format: ImageFormat::Raw,
            existing: false,
        }],
    });
    env.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();

    let current = env.get(vm.id);
    vm.spec.node = Some(env.node);
    env.cluster
        .update_spec(vm.id, Some(current.revision), current.labels, &vm.spec)
        .await
        .unwrap();
    env.wait(vm.id, "taken over", |v| v.status.migration.is_none())
        .await;
    let got = env.cluster.get::<VolumeSpec>(volume.id).unwrap().unwrap();
    assert_eq!(got.spec.pool, "fast");
    assert_eq!(got.spec.format, ImageFormat::Raw);
    assert_eq!(got.status.node, Some(env.node));
}

/// opld가 마이그레이션을 보내다 확정 전에 죽었는데 QEMU는 아직 보내는 중이다: 작업자가 `Migrating`을
/// 되돌린 뒤 그 마이그레이션을 취소한다. 나중에 끝나 원본을 멈추지 않는다.
#[tokio::test]
async fn active_migration_left_by_a_restart_is_cancelled() {
    let mut env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    env.stop_reconciler().await;
    mark_migrating(&env, vm.id, Uuid::now_v7()).await;
    env.hv.start_outgoing(vm.id);
    env.start_reconciler();

    env.wait(vm.id, "migration rolled back", |v| {
        running(v) && v.status.migration.is_none()
    })
    .await;
    assert!(!env.hv.is_outgoing(vm.id));
    env.hv.complete_outgoing(vm.id);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(status_of(&env, vm.id).await, Some(RuntimeStatus::Running));
}

/// opld가 디스크를 복사하다 확정 전에 죽어 미러가 남았는데 처음에는 치우지 못했다: 표시를 남긴 채 다음에
/// 다시 해서 미러를 치운 뒤에만 표시를 지운다(지운 뒤에는 다시 보지 않는다).
#[tokio::test]
async fn leftover_disk_mirrors_are_cleared_before_the_mark() {
    let mut env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    env.stop_reconciler().await;
    mark_migrating(&env, vm.id, Uuid::now_v7()).await;
    let target = MirrorTarget {
        disk: 0,
        host: "127.0.0.2".into(),
        port: 60001,
        export: "disk0".into(),
        tls_hostname: "127.0.0.2".into(),
        format: ImageFormat::Qcow2,
    };
    let mirror = MirrorOptions {
        cancel: None,
        speed: None,
        timeout: Duration::from_secs(60),
        stall: Duration::from_secs(60),
        progress: None,
    };
    env.hv
        .mirror_disks(vm.id, &[target], &mirror)
        .await
        .unwrap();
    env.hv
        .fail_next_cancel(DriverError::Timeout("QMP block-job-cancel"));
    env.start_reconciler();

    env.wait(vm.id, "migration rolled back", |v| {
        running(v) && v.status.migration.is_none()
    })
    .await;
    assert!(env.hv.mirroring(vm.id).is_empty());
    assert_eq!(status_of(&env, vm.id).await, Some(RuntimeStatus::Running));
}

/// 남은 미러를 끝내 치우지 못해도 표시를 영원히 남기지 않는다: QEMU에 붙지 못하면 곧바로, 같은 VM에서
/// 잇달아 실패하면 세 번째에 경고 뒤 표시를 지운다(남은 미러는 대상의 정리가 받는 QEMU를 끄면 실패하고
/// 다음 미러·백업 정리가 치운다).
#[tokio::test]
async fn the_mark_is_cleared_when_mirrors_cannot_be_cleared() {
    for unattached in [true, false] {
        let mut env = Env::start().await;
        let vm = vm("web", env.node);
        env.create(&vm).await;
        env.wait(vm.id, "running", running).await;

        env.stop_reconciler().await;
        mark_migrating(&env, vm.id, Uuid::now_v7()).await;
        let target = MirrorTarget {
            disk: 0,
            host: "127.0.0.2".into(),
            port: 60001,
            export: "disk0".into(),
            tls_hostname: "127.0.0.2".into(),
            format: ImageFormat::Qcow2,
        };
        let mirror = MirrorOptions {
            cancel: None,
            speed: None,
            timeout: Duration::from_secs(60),
            stall: Duration::from_secs(60),
            progress: None,
        };
        env.hv
            .mirror_disks(vm.id, &[target], &mirror)
            .await
            .unwrap();
        if unattached {
            env.hv.fail_next_cancel(DriverError::NotAttached(vm.id));
        } else {
            for _ in 0..20 {
                env.hv
                    .fail_next_cancel(DriverError::Timeout("QMP block-job-cancel"));
            }
        }
        env.start_reconciler();

        env.wait(vm.id, "migration rolled back", |v| {
            running(v) && v.status.migration.is_none()
        })
        .await;
        assert_eq!(env.hv.mirroring(vm.id).len(), 1, "unattached: {unattached}");
        assert_eq!(status_of(&env, vm.id).await, Some(RuntimeStatus::Running));
    }
}

/// 취소하는 사이에 마이그레이션이 끝났다(원본은 `postmigrate`): 확정될 수 없으므로 이어서 실행한다.
#[tokio::test]
async fn migration_completing_while_cancelled_resumes_the_source() {
    let mut env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    env.stop_reconciler().await;
    mark_migrating(&env, vm.id, Uuid::now_v7()).await;
    env.hv.start_outgoing(vm.id);
    env.hv.complete_on_cancel();
    env.start_reconciler();

    env.wait(vm.id, "migration rolled back", |v| {
        running(v) && v.status.migration.is_none()
    })
    .await;
    // 취소하지 않았으면 여기서 끝난다.
    env.hv.complete_outgoing(vm.id);
    let deadline = std::time::Instant::now() + common::WAIT;
    while status_of(&env, vm.id).await != Some(RuntimeStatus::Running) {
        assert!(std::time::Instant::now() < deadline, "source not resumed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 마이그레이션 Task가 표시를 지웠지만 멈춘 원본을 이어서 실행하지 못하고 끝났다: 표시가 없고 이 노드의
/// VM이므로 확정될 수 없다. 보류가 풀리면 작업자가 이어서 실행한다.
#[tokio::test]
async fn source_left_paused_after_a_rollback_is_resumed() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;

    let handle = env.handle();
    handle.begin_migration(vm.id).await;
    mark_migrating(&env, vm.id, Uuid::now_v7()).await;
    env.hv.migrate(vm.id, &target(), &opts()).await.unwrap();
    // 되돌리기: 표시만 지우고 원본은 멈춘 채 둔다(`cont` 실패).
    let mut status = env.get(vm.id).status;
    status.phase = VmPhase::Running;
    status.migration = None;
    env.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();
    handle.end_migration(vm.id);

    let deadline = std::time::Instant::now() + common::WAIT;
    while status_of(&env, vm.id).await != Some(RuntimeStatus::Running) {
        assert!(std::time::Instant::now() < deadline, "source not resumed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let got = env.get(vm.id);
    assert!(running(&got));
    assert_eq!(got.status.pid, pid);
}

/// 보류 중에 원본 QEMU가 크래시했다: 보류가 풀린 뒤 그 이벤트대로 다룬다(`restart = never`면 다시
/// 켜지 않고 실패로 남긴다).
#[tokio::test]
async fn crash_while_held_follows_the_restart_policy() {
    let env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    env.wait(vm.id, "running", running).await;

    let handle = env.handle();
    handle.begin_migration(vm.id).await;
    env.hv.crash(vm.id);
    tokio::time::sleep(Duration::from_millis(100)).await;
    handle.end_migration(vm.id);

    let got = env
        .wait(vm.id, "failed", |v| v.status.phase == VmPhase::Failed)
        .await;
    assert_eq!(got.spec.power, PowerState::Stopped);
    assert_eq!(got.status.last_error.as_deref(), Some("VM crashed"));
    assert_eq!(env.hv.launches().len(), 1, "{:?}", env.hv.launches());
}

/// 다른 노드로 확정된 마이그레이션의 원본이 정리되지 않고 `postmigrate`로 남았는데, 그 뒤 VM이 그 노드에서
/// 꺼지고 이 노드로 다시 옮겨져 켜졌다: 멈춘 원본의 메모리는 낡았으므로 이어서 실행하지 않고 끈 뒤
/// 새로 시작한다.
#[tokio::test]
async fn stale_source_of_a_committed_migration_is_restarted_fresh() {
    let mut env = Env::start().await;
    let vm = vm("web", env.node);
    env.create(&vm).await;
    let pid = env.wait(vm.id, "running", running).await.status.pid;

    env.stop_reconciler().await;
    env.hv.migrate(vm.id, &target(), &opts()).await.unwrap();
    // 다른 노드로 확정되어 거기서 꺼진 뒤 이 노드로 다시 옮겨졌다(spec.node는 이 노드, power는 running).
    let mut status = env.get(vm.id).status;
    status.node = Some(Uuid::now_v7());
    status.phase = VmPhase::Stopped;
    status.pid = None;
    env.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();
    env.start_reconciler();

    let got = env
        .wait(vm.id, "started fresh", |v| {
            running(v) && v.status.node == Some(env.node)
        })
        .await;
    assert_ne!(got.status.pid, pid);
    assert_eq!(env.hv.launches().len(), 2, "{:?}", env.hv.launches());
    assert_eq!(status_of(&env, vm.id).await, Some(RuntimeStatus::Running));
}
