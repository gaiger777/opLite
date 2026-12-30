# volume-autogrow

> 기준 main `a4202cbb` (2026-12-30) · 도메인 storage · 계보 계획 91, 109, 190, 191 · 안내서 `docs/guide/storage.md#공유-lvmiscsi·nvmetcp-풀`

## Purpose

공유 LVM의 qcow2 디스크에서 빈 공간이 흩어져 있으면 게스트 디스크에 여유가 있어도 쓰기가 LV 끝을 넘을 수 있다.
QEMU가 공간 부족으로 멈추면 VM을 맡은 노드가 LV를 늘리고 실행을 재개한다. 늘릴 수 없는 경우 운영자는 VM의 상태에서 디스크와 원인을 확인한다.

## Requirements

### Requirement: 공간 부족으로 멈출 때 즉시 알린다

QEMU 드라이버는 게스트 에이전트 채널과 관계없이 `BLOCK_IO_ERROR`의 `nospace=true`와 `action=stop`이 함께 오면 즉시 `NoSpace`를 보내고 이후 `RESUME`보다 `STOP`이 먼저 오면 그때 한 번 더 보내야 한다(SHALL).

#### Scenario: 정지 전에 재개가 먼저 왔다

- **WHEN** 공간 부족 오류 직후 `RESUME`과 `STOP`이 차례로 온다
- **THEN** 재개 시 표시가 지워져 최초 한 번만 통지한다. 공간 부족은 일반 I/O 오류 누계에서 제외한다

#### Scenario: 오류를 먼저 받았다

- **WHEN** 게스트 이벤트를 끈 VM에서 해당 오류 뒤 `STOP`, `RESUME`, `STOP`을 받는다
- **THEN** 오류와 첫 `STOP`에서만 `NoSpace`를 한 번씩 총 두 번 보낸다

#### Scenario: 보고만 하는 오류

- **WHEN** `nospace=true`여도 `action=report`인 오류와 `STOP`을 받는다
- **THEN** `NoSpace`는 0건이다

### Requirement: 재조정 때 실제 정지 상태를 확인한다

재조정기는 원하는 전원이 `running`인 이 노드의 VM에서 실제 상태가 `io-error`이고 앞선 처리의 오류가 없을 때 공간 부족 디스크를 검사해야 한다(SHALL).

#### Scenario: 주기를 기다리지 않는다

- **WHEN** `io-error`인 VM에서 `NoSpace`를 받고 디스크 0에 공간을 더 줄 수 있다
- **THEN** 기본 30초의 전체 재조정 주기를 기다리지 않고 늘려 이어서 실행한다
- **AND** 종료나 크래시로 세지 않고 기존 PID를 유지한다

#### Scenario: 재개가 보류됐다

- **WHEN** 멈춘 VM에 HA 기동 제한이 있거나 상태 복구 보류 중이다
- **THEN** `phase=starting`에 그 이유를 남기고 공간 늘리기와 재개를 하지 않는다

### Requirement: QEMU 장치 번호를 디스크 순번으로 바꾼다

드라이버는 `query-block`에서 `io-status=nospace`인 장치의 번호를 현재 디스크 노드 목록의 순번으로 바꾸어 재조정기에 돌려줘야 한다(SHALL).

#### Scenario: 대상 디스크를 식별하지 못한다

- **WHEN** QMP 목록을 얻지 못하거나 실행 기록과 설정 어디에도 해당 순번이 없다
- **THEN** 이 경로로 재개하거나 전용 경고를 만들지 않고 짧은 재시도도 예약하지 않는다

#### Scenario: 둘째 디스크

- **WHEN** 목록의 두 번째 디스크만 `nospace`다
- **THEN** 순번 목록은 `[1]`이다

#### Scenario: 대상 없음

- **WHEN** `io-error`지만 `nospace`에 해당하는 디스크가 없다
- **THEN** 빈 목록으로는 `resume_nospace`를 부르지 않는다

### Requirement: 실행 중인 디스크를 먼저 찾는다

재조정기는 디스크 순번의 볼륨 이름을 `status.hardware.disks`에서 먼저 찾고 그 순번이 없으면 `spec.disks`를 써야 한다(SHALL).

#### Scenario: 볼륨 이름만 안다

- **WHEN** 볼륨 이름은 있지만 풀을 찾지 못한다
- **THEN** 위치는 `its storage`이고 `PoolFull`과 같은 안내를 한다. 기본 드라이버는 `PoolFull`, 공유 LVM raw는 `AtLimit`을 돌려준다

#### Scenario: 변경한 설정이 아직 적용되지 않았다

- **WHEN** 순번 0이 실행 기록에서는 `db`, 설정에서는 `logs`다
- **THEN** `db`의 풀과 형식을 조회하고 공유 LVM의 VG가 `sanvg`이면 오류의 위치는 `volume group sanvg`다

### Requirement: 보호 중이거나 라이브 복원 중인 VM은 늘리기를 보류한다

재조정기는 새로 늘리려는 볼륨에 대해 VM에 `live_restore`가 있거나 FT가 전원 결정을 맡으면 저장소에 늘리기를 요청하지 않아야 한다(SHALL).

#### Scenario: 무중단 이중화와 복원

- **WHEN** `ft.state=protected`이거나 `live_restore.phase=copying`인 VM의 첫 디스크가 가득 차 멈춘다
- **THEN** 늘리기와 재개가 모두 0회이고 `last_error`에 `the VM is paused until the volume has room`이 남는다

#### Scenario: 덧씌움이 남았다

- **WHEN** `ft.state`가 `protected`에서 바뀌었지만 `ft.overlay`가 남아 있다
- **THEN** `decides()`는 참이고 새 늘리기를 보류한다

### Requirement: 이 노드에서 활성화한 공유 LVM qcow2만 늘린다

공유 LVM 드라이버는 활성 qcow2 장치에서 읽은 이미지의 예약과 실제 LV 크기 및 VG의 남은 공간으로 목표를 구해 기존 예약 확장 경로로 늘려야 한다(SHALL).

#### Scenario: 이 노드의 활성 LV

- **WHEN** 스냅샷이 없는 256 MiB 디스크에서 앞뒤를 번갈아 채우고 뒤쪽 128 MiB를 버린 후 1 MiB씩 쓰다가 공간이 모자라 LV를 늘린다
- **THEN** `Grown`의 `from`은 기존 LV 크기이고 새 실제 크기는 `to` 이상이다
- **AND** 같은 1 MiB 쓰기 128개가 모두 들어가며 앞쪽의 기존 자료를 읽을 수 있다

#### Scenario: 대상이 아니거나 다른 노드가 쥐었다

- **WHEN** 장치가 이 노드에 없는 qcow2와 raw에 각각 `make_room`을 부른다
- **THEN** 각각 `VolumeNotActive`와 `AtLimit`이다
- **AND** 활성 qcow2에서 다른 호스트의 잠금으로 확장이 거절되면 일시 오류다

### Requirement: 예약의 두 배와 VG 여유로 목표를 제한한다

드라이버는 예약의 1/8과 256 MiB 중 큰 값을 1 MiB 단위로 올려 현재 크기에 더하고 적어도 예약만큼을 목표로 하되 예약의 두 배와 현재 크기 더하기 VG 여유 중 작은 값으로 제한해야 한다(SHALL).

#### Scenario: 기본 폭과 올림

- **WHEN** 여유가 충분하고 예약과 현재 크기가 각각 1,100 MiB와 1,100 MiB 또는 8,001 MiB와 8,004 MiB다
- **THEN** 목표는 각각 1,356 MiB와 9,005 MiB다

#### Scenario: 부족한 예약과 상한

- **GIVEN** 예약 8,000 MiB에 VG 여유가 9,999 MiB다
- **WHEN** LV가 4,000 MiB, 15,500 MiB, 16,000 MiB일 때 각각 계산한다
- **THEN** 순서대로 목표 8,000 MiB, 목표 16,000 MiB, `AtLimit`이다

#### Scenario: VG 여유가 적다

- **WHEN** 예약과 LV가 각 8,000 MiB이고 VG에 40 MiB 또는 0바이트가 남았다
- **THEN** 각각 목표 8,040 MiB와 `PoolFull`이다

### Requirement: 모든 디스크가 준비되어야 재개한다

재조정기는 공간이 부족한 디스크를 차례로 처리하고 하나라도 늘리지 못하면 재개를 보류하며 같은 정지의 재시도에서는 이미 늘린 볼륨을 건너뛰어야 한다(SHALL).

#### Scenario: 둘째 디스크만 잠겼다

- **GIVEN** 디스크 0은 `Grown`이고 1은 잠금 때문에 오류를 돌려준다
- **WHEN** 다시 시도하여 디스크 1도 `Grown`이 된다
- **THEN** 0은 한 번만 늘리고 1까지 성공한 뒤 재개한다
- **AND** 재개 성공 시 작업자가 기억하던 볼륨 이름을 비우고 다른 오류가 없으면 `last_error`도 지운다

### Requirement: 멈춘 까닭을 상태에 남긴다

재조정기는 늘리기가 막히면 VM을 멈춘 채로 두고 디스크 순번·볼륨·위치와 차단 사유를 `last_error`에 남겨야 한다(SHALL).

#### Scenario: 풀에 다시 여유가 생겼다

- **WHEN** `PoolFull` 뒤 용량을 확보하고 다음 조정이 시작된다
- **THEN** 공간 확보를 다시 시도하고 모든 디스크가 준비되면 재개한다. `PoolFull`과 `AtLimit` 자체는 2초 전용 타이머를 걸지 않는다

#### Scenario: 볼륨 그룹에 자리가 없다

- **WHEN** 첫 디스크 `db`에 대해 `PoolFull`을 받는다
- **THEN** `disk 0 (volume db) ran out of space in volume group sanvg`와 `the VM is paused until the volume has room`이 남는다
- **AND** `phase=running`이고 PID는 그대로다

#### Scenario: 더 늘릴 수 없다

- **WHEN** `AtLimit`을 받는다
- **THEN** `may not grow any further`와 VM을 끄고 다른 풀로 옮기라는 안내가 남는다

#### Scenario: 저장소 오류

- **WHEN** 확장 중 잠금 시간 초과가 발생한다
- **THEN** 원인과 `will retry`를 남기고 `retry_interval` 뒤 다시 깨도록 예약한다

### Requirement: 재개 직전에 상태와 잠금을 다시 본다

QEMU 드라이버는 필터 설치 잠금을 얻고 실제 상태가 여전히 `io-error`이며 다른 작업의 일시 정지나 FT 짝 보호에 걸리지 않을 때만 `cont`를 보내야 한다(SHALL).

#### Scenario: 백업 필터를 설치한다

- **WHEN** `halting` 잠금이 잡혔거나 `pausing`에 VM id가 있거나 이미 `running`이다
- **THEN** `cont` 없이 거짓을 돌려주고 재조정기는 기본 2초 뒤 다시 깨도록 예약한다

#### Scenario: 보류가 풀렸다

- **WHEN** 잠금과 일시 정지 표시가 없고 `query-status`가 `io-error`이며 FT 제약도 없다
- **THEN** `cont`를 한 번 보내고 성공하면 참을 돌려준다

#### Scenario: 재개 명령 오류

- **WHEN** `resume_nospace`가 오류를 돌려준다
- **THEN** `VM is unresponsive:`로 시작하는 상태 글을 남기고 재시도를 예약한다

### Requirement: 마이그레이션으로 넘겨받은 정지는 확정 뒤 잇는다

재조정기는 마이그레이션이 VM을 맡은 동안 개입하지 않고 확정 뒤 수신 표시가 있는 `io-error` VM을 받는 노드에서 이어서 실행해야 한다(SHALL).

#### Scenario: 멈춘 채 넘어왔다

- **WHEN** 받는 노드가 `io-error`인 VM을 받고 그 뒤 배정이 그 노드로 확정된다
- **THEN** 확정 전에는 정지 상태를 유지하고 확정 후에는 `finish_incoming`이 `cont`를 보내 수신 표시를 지운다
- **AND** 이 수신 완료 경로는 `query-block`의 `nospace` 표시를 요구하지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 공간 부족으로 멈출 때 즉시 알린다 | `crates/orbivisor-driver/src/qemu.rs::monitor` `crates/orbivisor-driver/src/hypervisor.rs::EventKind` `crates/orbivisor-driver/src/qemu.rs::record_io_error` | `crates/orbivisor-driver/src/qemu.rs::no_space_is_reported_with_the_error_and_the_stop` | 시험 |
| 재조정 때 실제 정지 상태를 확인한다 | `crates/orbivisor-reconciler/src/worker.rs::step` `crates/orbivisor-reconciler/src/worker.rs::guest_event` `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-reconciler/src/config.rs::new` | `crates/orbivisor-reconciler/tests/reconcile.rs::a_vm_paused_without_space_goes_on_once_its_volume_has_grown` | 시험 |
| QEMU 장치 번호를 디스크 순번으로 바꾼다 | `crates/orbivisor-driver/src/qemu.rs::nospace_disks` `crates/orbivisor-reconciler/src/worker.rs::make_room` | `crates/orbivisor-driver/src/qemu.rs::nospace_disks_reads_the_io_status` | 시험 |
| 실행 중인 디스크를 먼저 찾는다 | `crates/orbivisor-reconciler/src/worker.rs::disk_place` `crates/orbivisor-reconciler/src/worker.rs::disk_volume` | — | 코드 |
| 보호 중이거나 라이브 복원 중인 VM은 늘리기를 보류한다 | `crates/orbivisor-reconciler/src/worker.rs::make_room` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-reconciler/tests/reconcile.rs::a_vm_paused_without_space_waits_for_whoever_holds_it` | 시험 |
| 이 노드에서 활성화한 공유 LVM qcow2만 늘린다 | `crates/orbivisor-driver/src/storage/storages.rs::make_room` `crates/orbivisor-driver/src/storage/lvm.rs::make_room` `crates/orbivisor-driver/src/storage/lvm.rs::image_reserve` `crates/orbivisor-driver/src/storage/lvm.rs::reserve_snapshot` | `crates/orbivisor-driver/src/storage/lvm.rs::shared_make_room_extends_the_active_lv` `crates/orbivisor-driver/tests/lvm_shared_storage.rs::make_room_lets_a_fragmented_image_take_large_writes` | 시험 |
| 예약의 두 배와 VG 여유로 목표를 제한한다 | `crates/orbivisor-driver/src/storage/lvm.rs::room` | `crates/orbivisor-driver/src/storage/lvm.rs::room_grows_in_steps_up_to_twice_the_reserve` | 시험 |
| 모든 디스크가 준비되어야 재개한다 | `crates/orbivisor-reconciler/src/worker.rs::make_room` | `crates/orbivisor-reconciler/tests/reconcile.rs::a_vm_paused_without_space_goes_on_once_its_volume_has_grown` | 시험 |
| 멈춘 까닭을 상태에 남긴다 | `crates/orbivisor-reconciler/src/worker.rs::make_room` `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-reconciler/src/config.rs::new` | `crates/orbivisor-reconciler/tests/reconcile.rs::vm_paused_without_space_names_the_disk_and_volume_group` `crates/orbivisor-reconciler/tests/reconcile.rs::a_vm_paused_without_space_goes_on_once_its_volume_has_grown` | 시험 |
| 재개 직전에 상태와 잠금을 다시 본다 | `crates/orbivisor-driver/src/qemu.rs::resume_nospace` `crates/orbivisor-driver/src/qemu.rs::start_fleecing` `crates/orbivisor-reconciler/src/worker.rs::make_room` `crates/orbivisor-reconciler/src/config.rs::new` | `crates/orbivisor-driver/src/qemu.rs::resume_nospace_leaves_a_vm_others_hold_alone` | 시험 |
| 마이그레이션으로 넘겨받은 정지는 확정 뒤 잇는다 | `crates/orbivisor-reconciler/src/worker.rs::step` `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-driver/src/qemu.rs::finish_incoming` | `crates/orbivisor-reconciler/tests/migration.rs::a_vm_that_ran_out_of_space_while_moving_is_continued` `crates/orbivisor-driver/src/qemu.rs::finish_incoming_continues_a_vm_that_ran_out_of_space` | 시험 |

## 확인 메모

- **계보** — `docs/superpowers/specs/2026-12-30-plan191-nospace-grow-design.md` §2·3은 계획 91의 예약과 계획 190의 이미지 크기 계산을 실행 중 복구에 적용한다. §5의 0.1.50 iSCSI 평문·암호화와 QEMU 간 전달은 기존 실험 기록이다. 이번 작업은 코드와 시험 본문을 대조했다.
- **문서와 코드의 차이** — 새로 찾지 못함. 안내서의 30초는 기본 전체 재조정 주기다. 저장소 오류와 재개 보류는 별도 재시도를 예약한다.
- **시험이 없는 시나리오** — HA·상태 복구 보류와 공간 부족의 조합, 빈 목록에서 재개 생략, FT 덧씌움만 남은 상태, 기본 주기와 재시도 간격 수치, 재개 직전 FT 짝 검사와 재개 명령 오류는 코드로 확인했다. VG 상태 글 시험은 모의 저장소다.
- **다루지 않는 것** — 일반 I/O 오류와 전원 상태는 `vm-power`, 마이그레이션 확정은 `live-migration`, FT 전환은 `vm-ft`, 라이브 복원은 `live-restore`, LV 축소는 `volume-reclaim`이다.
- **남은 의문** — `Q-2010` `crates/orbivisor-reconciler/src/worker.rs::make_room`은 성공한 볼륨 이름을 `roomy`에 기억하고 재개 성공 때 비운다. 재시도 때 이름이 있으면 라이브 복원·FT 여부를 다시 보기 전에 건너뛴다. 보류 사이 보호 상태가 바뀌고 모든 이름이 이미 목록에 있으면 재개 호출까지 갈 수 있다. `crates/orbivisor-driver/src/qemu.rs::resume_nospace`가 FT 짝 등은 다시 확인한다. 모의 상태를 주입했을 때 재시도에서는 재개를 호출하고 새 공간 부족 이벤트에서는 보류했다. 실제 보호 전환과 QEMU에서의 재개는 미확인이다.

- **추가 대조** — 정지·재개 순서 역전, 목록 조회 실패, 위치를 모르는 경우와 전용 타이머 조건은 코드로만 대조했다.
- **후속 시험** — [`Q-2010` 검증 결과](../../reviews/73ce2e6f/README.md#q-2010) · `73ce2e6f`.
