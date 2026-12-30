# volume-reclaim

> 기준 main `a4202cbb` (2026-12-30) · 도메인 storage · 계보 계획 91, 127, 190 · 안내서 `docs/guide/storage.md#스냅샷-공간-회수계획-190-기능-volume-reclaim`

## Purpose

공유 LVM 풀의 qcow2 디스크는 스냅샷 자리를 논리 볼륨(LV)에 미리 잡는다. 스냅샷을 지운 뒤 VM이 꺼져 있으면 노드가 남는 부분을 볼륨 그룹에 돌려준다.
켜진 채로 지웠거나 자동 회수가 되지 않았으면 운영자가 VM을 끈 뒤 직접 요청할 수 있다. 게스트의 디스크 크기는 그대로다.

## Requirements

### Requirement: 모든 노드가 회수 Task를 읽을 수 있어야 한다

API와 실행기는 기능 `volume-reclaim`을 모르는 노드가 있거나 진행 중인 롤백 대상 판에 이 기능이 없으면 회수 Task를 만들지 않아야 한다(SHALL).

#### Scenario: 옛 노드가 남았다

- **WHEN** 한 노드의 `status.features`에 `volume-reclaim`이 빠진 채 꺼진 VM의 스냅샷을 지우고 직접 회수도 요청한다
- **THEN** 삭제는 성공하지만 자동 회수는 없고 직접 요청은 409 `cluster_upgrading`이다

#### Scenario: 앞 판으로 되돌리는 중이다

- **WHEN** 모든 노드가 기능을 알려도 진행 중인 롤백의 `features`에 그 이름이 없다
- **THEN** 직접 요청은 409 `cluster_upgrading`이다

### Requirement: 직접 요청은 볼륨 권한으로 받는다

API는 `POST /volumes/{key}/reclaim`에 볼륨 주인의 `storage.allocate`를 요구하고 생성한 Task의 조회 대상도 볼륨에서 찾아야 한다(SHALL).

#### Scenario: 아직 붙이지 않은 볼륨

- **GIVEN** 사용자는 풀 `san`과 그 볼륨 `db`를 볼 수 있지만 풀의 `storage.allocate`가 없다
- **WHEN** `POST /volumes/db/reclaim`을 요청한다
- **THEN** 403 `forbidden`이다

#### Scenario: VM 디스크의 Task

- **WHEN** 공유하지 않는 `db`를 VM `web`에 디스크로 붙인 상태에서 그 볼륨의 회수 Task를 조회한다
- **THEN** Task 대상 볼륨의 주인 `web`을 기준으로 읽기 권한을 판단한다

### Requirement: 직접 회수는 준비된 공유 LVM qcow2에 한한다

API는 볼륨의 풀과 형식이 `lvm-shared`와 `qcow2` 조합이고 상태가 `ready`일 때만 직접 회수를 받아야 한다(SHALL).

#### Scenario: 형식이나 풀이 다르다

- **WHEN** 공유 LVM의 raw 볼륨과 디렉터리 풀의 qcow2 볼륨에 각각 회수를 요청한다
- **THEN** 둘 다 400 `invalid_request`다

#### Scenario: 아직 만드는 중이다

- **WHEN** 공유 LVM의 qcow2 볼륨 `s0`이 `pending`일 때 회수를 요청한다
- **THEN** 409 `volume_not_ready`다

### Requirement: 쓰는 VM이 꺼져 있어야 한다

API는 VM 쓰기 잠금 안에서 볼륨을 쓰는 VM의 정지 여부와 라이브 복원·이동·주입·전원 전환이 진행 중인지 확인한 뒤 직접 요청의 Task를 만들어야 한다(SHALL).

#### Scenario: 같은 볼륨에 두 번 직접 요청한다

- **WHEN** 앞 작업이 아직 끝나지 않았고 보고된 예약량에 여전히 회수할 공간이 있다
- **THEN** 자동 접수의 중복 필터는 적용되지 않는다. 뒤 작업이 접수돼도 실행할 때 남은 공간이 없으면 실패할 수 있다

#### Scenario: 켜진 VM

- **WHEN** `web`이 쓰는 `s0`의 스냅샷을 VM이 켜진 채 지우고 직접 회수를 요청한다
- **THEN** 409 `vm_running`이다
- **AND** VM을 끈 뒤 남는 몫이 있으면 202로 받는다

#### Scenario: 디스크를 떼는 중이다

- **WHEN** `spec.disks`에서 뺐지만 켜진 VM의 `status.hardware.disks`에 남은 볼륨에 요청한다
- **THEN** 409 `vm_running`이다

#### Scenario: 전원과 상태를 함께 본다

- **WHEN** `spec.power=stopped`이고 `status.phase`가 `stopped` 또는 `failed`다
- **THEN** 꺼진 것으로 보고 뒤의 검사로 넘어가며 `status.live_restore`가 남아 있으면 409 `vm_restoring`이다

### Requirement: 남은 예약에서 회수 예상량을 구한다

API와 실행기는 볼륨에 남은 VM·볼륨 스냅샷과 임시 스냅샷의 예약을 빼고 `status.allocated_bytes`에서 64 MiB 이상 남을 때만 회수 후보로 삼아야 한다(SHALL).

#### Scenario: 두 개 중 하나를 지웠다

- **WHEN** 1 GiB 디스크의 VM 스냅샷 두 개 중 하나를 지운다
- **THEN** 스냅샷 1개를 담는 LV 예약을 남겨 두고 그보다 큰 몫만 후보가 된다
- **AND** 마지막 것도 지워 회수를 마친 뒤 다시 요청하면 409 `nothing_to_reclaim`이다

#### Scenario: 상태와 상관없이 남은 스냅샷을 센다

- **GIVEN** 첫 디스크 `db`를 담은 메모리 스냅샷 1개와 `db`의 볼륨 스냅샷 1개가 있다
- **WHEN** `db`를 담은 `pending` 풀 백업 1개와 `db`가 출처인 미완료 `volume-copy` 1개가 있고 복사의 `snapshot` 지정이 없다
- **THEN** `snapshots_after=4`로 세고 메모리 몫은 `vmstate_bytes`가 없으면 저장된 VM의 `memory_mib`를 바이트로 바꾸어 더한다

#### Scenario: 경계와 빠진 값

- **WHEN** 할당 크기가 없거나 남는 몫이 64 MiB보다 1바이트 작다
- **THEN** 직접 요청은 409 `nothing_to_reclaim`이다
- **AND** 정확히 64 MiB 남고 다른 조건이 맞으면 202다

### Requirement: 직접 청한 회수는 예상량과 실행 노드를 정한다

API는 직접 회수를 받으면 쓰는 VM의 배치를 우선해 실행 노드를 정하고 대상 볼륨 id에 `auto=false`인 `volume-reclaim` Task를 202로 돌려줘야 한다(SHALL).

#### Scenario: VM에 붙어 있다

- **WHEN** `spec.node=n1`인 꺼진 VM의 디스크 `db`에 67,108,864바이트가 남아 회수를 요청한다
- **THEN** `spec.node`는 `n1`이고 감사 설명은 `volume reclaim db (up to 67108864 bytes)`다

#### Scenario: VM 배치가 없다

- **WHEN** 쓰는 VM이 없거나 VM의 `spec.node`·`status.node`와 첫 디스크에서 노드를 정하지 못한다
- **THEN** 대상 볼륨의 풀에서 실행할 노드를 찾고 성공하면 `spec.target`은 볼륨 id다

### Requirement: 삭제와 자동 회수는 따로 끝난다

실행기는 회수 대상인 스냅샷을 지운 뒤 디스크별로 삭제를 수행한 노드에 `auto=true`인 별도 회수 Task를 요청하고 회수 실패로 삭제 성공을 바꾸지 않아야 한다(SHALL).

#### Scenario: 이전 삭제에서 회수하지 못한 공간이 있다

- **WHEN** 켜진 동안 한 개를 지우고 VM을 끈 뒤 하나 더 지운다
- **THEN** 남은 전체 예약을 기준으로 다시 계산한다. 마지막으로 지운 한 개의 몫으로 제한하지 않는다

#### Scenario: 대상 VM이 사라졌다

- **WHEN** 사라진 VM의 스냅샷 태그와 객체를 정리한다
- **THEN** 자동 회수를 요청하지 않는다. 복제용 임시 스냅샷의 완성본은 정상 삭제와 복제 실패 뒤 정리 때 모두 회수를 요청할 수 있다

#### Scenario: 둘째 디스크에서 회수 작업 생성이 실패한다

- **WHEN** 세 디스크를 순서대로 처리하다 둘째 Task를 만들지 못한다
- **THEN** 첫 작업은 유지하고 셋째는 시도하지 않는다

#### Scenario: VM 스냅샷 뒤의 회수 실패

- **WHEN** 꺼진 VM의 스냅샷을 지우고 뒤따른 회수에서 저장소가 실패한다
- **THEN** 삭제는 `succeeded`이고 회수 Task의 오류에 `cannot reclaim the space`가 남는다
- **AND** 할당 크기 기록은 그대로이고 원인을 없앤 뒤 다시 직접 청할 수 있다

#### Scenario: 볼륨 스냅샷

- **WHEN** 꺼진 VM의 `s0`에 남은 유일한 볼륨 스냅샷 `v1`을 지운다
- **THEN** 자동 회수가 `s0`의 스냅샷 0개에 해당하는 예약을 저장소에 넘긴다

#### Scenario: 삭제 결과는 남는다

- **WHEN** 삭제 후 자동 Task를 만들다가 오류가 난다
- **THEN** 경고를 남기고 이미 지운 스냅샷을 복원하지 않는다

### Requirement: 자동 회수를 건너뛰는 조건

실행기는 VM이 켜져 있거나 풀의 `wipe_on_delete`가 `zero`이거나 같은 볼륨의 회수 Task가 끝나지 않았으면 자동 회수를 건너뛰어야 한다(SHALL).

#### Scenario: 오래 걸리는 덮어쓰기

- **WHEN** `zero` 풀에서 꺼진 VM의 스냅샷을 지운다
- **THEN** 자동 Task는 0개이고 직접 청하면 `zero`를 저장소에 넘긴다

#### Scenario: VM이 실행 중이다

- **WHEN** 켜진 VM의 스냅샷을 지운다
- **THEN** 자동 Task는 0개다

#### Scenario: 앞 회수가 대기 중이다

- **WHEN** 삭제 뒤 읽은 Task 목록에 이 볼륨의 `pending` 직접 회수가 있다
- **THEN** 자동 회수를 더 만들지 않는다

### Requirement: 같은 노드의 볼륨 작업은 같은 줄에 선다

실행기는 회수 Task를 쓰는 VM의 줄에 놓고 그런 VM이 없으면 볼륨을 담은 VM 스냅샷의 VM, 그마저 없으면 볼륨의 줄에 놓아야 한다(SHALL).

#### Scenario: 떼었지만 스냅샷에 있다

- **WHEN** 볼륨 `db`를 쓰는 VM이 없고 VM `web`의 스냅샷에만 `db`가 있다
- **THEN** 같은 노드에서 줄의 키는 `web`의 id이고 앞 Task가 끝난 뒤 시작한다

### Requirement: 실행 직전에 조건과 회수량을 다시 본다

실행기는 회수 직전 볼륨과 사용 VM 및 남은 예약을 다시 확인하고 그사이 대상이 사라졌거나 VM이 켜졌거나 저장소에 돌려줄 몫이 없으면 자동 요청만 할 일 없이 성공시켜야 한다(SHALL).

#### Scenario: VM이 켜졌다

- **WHEN** Task가 줄에서 기다리는 사이 `web`이 켜진다
- **THEN** 자동은 성공하고 직접 청한 것은 `is running`이 든 오류로 실패하며 둘 다 저장소를 줄이지 않는다

#### Scenario: 기록과 실제가 다르다

- **WHEN** 기록상 3개분의 예약이 남아 직접 요청은 202였지만 저장소가 `None`을 돌려준다
- **THEN** Task는 `nothing to reclaim`이 든 오류로 실패한다

#### Scenario: 삭제되거나 준비되지 않았다

- **WHEN** 자동 회수가 시작할 때 볼륨이 이미 없어졌다
- **THEN** 성공으로 끝난다
- **AND** 볼륨이 있지만 `ready`가 아니면 `volume is not ready`로 실패한다

### Requirement: 회수와 디스크 열기를 겹치지 않는다

재조정기는 디스크의 회수 Task가 `running`이면 디스크 해석을 보류해야 한다(SHALL).

#### Scenario: VM을 켠다

- **WHEN** 디스크 `data`의 회수 Task가 `running`일 때 켜려고 한다
- **THEN** `VolumeResizing`으로 기다리고 이 검사는 `pending`만으로 막지 않는다

#### Scenario: 디스크 목록 수정과 마이그레이션

- **WHEN** 기존 VM 디스크에 미완료 회수 Task가 있고 디스크 변경이나 마이그레이션의 `check_no_resize_task` 검사에 이른다
- **THEN** `pending`도 409 `vm_busy`다

### Requirement: LV를 배타로 켜고 줄인다

공유 LVM 드라이버는 로컬 작업 표시 `Zeroing`을 쥐고 LV가 비활성이며 앞 명령이 끝난 것을 확인한 뒤 배타로 활성화한 동안만 회수해야 한다(SHALL).

#### Scenario: 사용 중이다

- **WHEN** 이 노드에서 계속 활성 상태이거나 다른 노드가 LV를 쥐고 있다
- **THEN** 일시 오류로 끝내고 `lvreduce`를 실행하지 않는다
- **AND** 이 노드의 작업·활성 상태를 다시 보는 간격은 200 ms이고 일반 빌드의 대기 기한은 30초다

#### Scenario: 이미 줄였다

- **WHEN** 실제 LV가 요청한 예약보다 64 MiB 이상 크지 않아 다시 회수할 몫이 없다
- **THEN** 활성화나 이미지 검사 없이 `None`을 돌려준다

### Requirement: 이미지 안에서 더 큰 예약을 찾으면 지킨다

드라이버는 기록으로 센 예약과 이미지의 현재·스냅샷 중 가장 큰 가상 크기 및 실제 태그·메모리로 센 예약 중 큰 쪽을 남겨야 한다(SHALL).

#### Scenario: 늘리기 전으로 되돌렸다

- **WHEN** 가상 크기는 100 MiB지만 500 MiB일 때의 내부 스냅샷 1개가 있다
- **THEN** 500 MiB 디스크와 스냅샷 1개에 해당하는 예약 이상 남긴다
- **AND** 스냅샷 표를 읽지 못하면 회수가 실패한다

#### Scenario: 기록 밖 태그도 있다

- **WHEN** 이미지에 태그가 2개 있고 `vm-state-size`가 각각 700 MiB와 0이다
- **THEN** 이미지의 예약은 스냅샷 2개와 700 MiB를 포함한다

### Requirement: 마지막 자료 뒤에 앞으로 쓸 몫을 남긴다

드라이버는 예약과 `image-end-offset` 뒤에 예약 중 미사용분을 더한 값 중 큰 값을 1 MiB 단위로 올리고 현재 LV와의 차이가 64 MiB 이상일 때만 줄여야 한다(SHALL).

#### Scenario: 앞쪽의 빈틈

- **GIVEN** 예약 1,088 MiB, 자료 끝 769 MiB, 현재 할당 클러스터의 합 512 MiB다
- **WHEN** 회수 목표를 계산한다
- **THEN** 769 + (1,088 − 512) = 1,345 MiB를 남긴다

#### Scenario: 할당 크기를 모른다

- **WHEN** `allocated-clusters`나 `cluster-size`가 없다
- **THEN** 쓴 몫을 0으로 보아 자료 끝 뒤에 예약 전부를 남기고, 부족하면 줄이지 않는다

### Requirement: 줄이기 전후에 이미지를 검사한다

드라이버는 `qemu-img check`가 종료 코드 0 또는 3이고 손상·검사 오류가 없고 자료 끝이 있을 때만 축소를 진행하며 축소 후 재검사 실패를 오류로 알려야 한다(SHALL).

#### Scenario: 검사 실패

- **WHEN** 검사 결과에 `image-end-offset`이 없거나 `check-errors` 또는 `corruptions`가 양수다
- **THEN** LV를 줄이지 않고 오류를 돌려주며 비활성화를 시도한다

#### Scenario: 축소 뒤 손상 보고

- **WHEN** 첫 검사는 누수만 있어 3으로 끝나고 두 번째 검사에 `corruptions=1`이 나온다
- **THEN** `after shrinking` 오류로 실패하고 LV는 줄어든 채다

### Requirement: 반환할 뒷부분부터 지운다

드라이버는 풀의 지우기 방식에 따라 목표 크기부터 기존 LV 끝까지 지우기를 마친 뒤에만 `lvreduce`를 실행해야 한다(SHALL).

#### Scenario: 0으로 덮기

- **WHEN** `zero`로 200 MiB에서 줄인다
- **THEN** 원래 크기를 유지한 채 뒷부분을 0으로 덮고 동기화한 뒤 줄인다

#### Scenario: 장치가 버리기를 거절한다

- **WHEN** `discard`의 `blkdiscard`가 실패한다
- **THEN** 줄이기 없이 실패하고 비활성화를 시도한다

#### Scenario: 지우지 않는 풀과 옛 LVM

- **WHEN** `none`이고 `lvreduce -q -f --fs ignore`가 `unrecognized option '--fs'`를 돌려준다
- **THEN** 뒷부분 덮어쓰기 없이 `--fs ignore`를 빼고 다시 시도한다

### Requirement: 줄인 실제 크기와 지우기 결과를 기록한다

실행기는 회수에 성공하면 실제 LV 크기와 측정 시각을 볼륨 상태에 기록하려 하고 지우기 방식이 `none`이 아니면 반환량을 `volume.wiped` 감사에 남겨야 한다(SHALL).

#### Scenario: 두 번 나누어 회수한다

- **WHEN** 1 GiB 디스크의 스냅샷을 두 번에 걸쳐 모두 지우고 회수가 성공한다
- **THEN** `spec.size_bytes`는 1 GiB 그대로이고 `status.allocated_bytes`는 마지막 회수 뒤의 실제 크기다
- **AND** 최신 상태에 `allocated_at`도 갱신하며 상태 쓰기 실패만으로 회수 Task를 실패시키지 않는다

#### Scenario: 버리기 후 재시도

- **WHEN** `discard` 회수가 한 번 실패하고 다시 청해 성공한다
- **THEN** 실패분은 `volume.wipe-failed`로 남기지 않고 성공분은 `part=reclaimed bytes=` 뒤에 실제 전후 차를 남긴다

### Requirement: 오래 걸리는 회수의 진행과 중단

실행기는 회수에 공통 Task 시간 제한을 두지 않고 지운 양이 바뀌었을 때 진행을 기록하되 데몬 재시작으로 끊긴 회수는 실패로 끝내야 한다(SHALL).

#### Scenario: 긴 덮어쓰기

- **WHEN** 2초마다 확인한 지운 바이트 수가 달라진다
- **THEN** `wiping` 단계로 지운 양과 전체를 기록하며 Task 취소 요청은 409 `not_cancellable`이다

#### Scenario: 데몬 재시작

- **WHEN** 실행 중이던 회수가 orbivisord 재시작 뒤 중단된 Task로 발견된다
- **THEN** 자동으로 이어서 실행하지 않고 `task_interrupted`로 실패한다

### Requirement: CLI는 기본으로 회수 완료를 기다린다

CLI는 `volume reclaim`에 볼륨 이름이나 id를 받아 회수를 청하고 `--no-wait`일 때만 Task id를 출력하고 바로 돌아와야 한다(SHALL).

#### Scenario: 기본 대기

- **WHEN** `volume reclaim root`를 실행한다
- **THEN** `no_wait=false`이고 최대 24시간 기다려 성공하면 `snapshot space of volume root reclaimed`를 출력한다

#### Scenario: 기다리지 않는다

- **WHEN** `volume reclaim root --no-wait`에 Task id `t1`을 받는다
- **THEN** `volume root: reclaim task t1 started`를 출력한다

### Requirement: 웹은 회수 가능한 종류에만 메뉴를 보인다

볼륨 화면은 노드 목록이 `volume-reclaim`을 지원할 때 공유 LVM qcow2에만 회수 메뉴를 보이고 준비되지 않았거나 웹이 사용 중으로 식별한 VM이 켜져 있으면 실행을 막아야 한다(SHALL).

#### Scenario: 분리 중인 디스크가 실행 상태에만 남아 있다

- **WHEN** `spec.disks`와 CD 목록에는 없고 켜진 VM의 `status.hardware.disks`에만 해당 디스크가 있다
- **THEN** 화면에서 사용 VM을 찾지 못해 메뉴가 활성화될 수 있다. 직접 회수 API는 사용 VM이 켜져 있으면 409로 막는다

#### Scenario: 메뉴와 확인

- **WHEN** 켜진 VM의 `busy`와 꺼진 VM의 `db`, 같은 풀의 raw와 디렉터리 풀의 qcow2를 본다
- **THEN** `busy`는 VM을 끄라고 안내하고 raw와 디렉터리 볼륨에는 메뉴가 없다
- **AND** `db`를 선택하고 확인하면 볼륨 id로 요청해 받은 Task를 추적한다

#### Scenario: 옛 노드가 있다

- **WHEN** 한 노드에 `volume-reclaim`이 없다
- **THEN** `db`에도 메뉴가 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 회수 Task를 읽을 수 있어야 한다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::needs_volume_reclaim` `crates/orbivisor-types/src/node.rs::VOLUME_RECLAIM` `crates/orbivisor-api/src/tasks/volume_reclaim.rs::offer` | `crates/orbivisor-api/tests/volume_reclaim.rs::reclaim_refuses_other_volumes_and_mixed_versions` | 시험 |
| 직접 요청은 볼륨 권한으로 받는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz/owners.rs::volume` `crates/orbivisor-api/src/authz/owners.rs::task` `crates/orbivisor-api/src/volumes.rs::reclaim_volume` | — | 코드 |
| 직접 회수는 준비된 공유 LVM qcow2에 한한다 | `crates/orbivisor-api/src/volumes.rs::reclaim_volume` `crates/orbivisor-api/src/snapshot_reserve.rs::needs_reserve` | `crates/orbivisor-api/tests/volume_reclaim.rs::reclaim_refuses_other_volumes_and_mixed_versions` | 시험 |
| 쓰는 VM이 꺼져 있어야 한다 | `crates/orbivisor-api/src/volumes.rs::reclaim_volume` `crates/orbivisor-api/src/vms.rs::is_stopped` `crates/orbivisor-api/src/vms.rs::vm_uses_volume` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_settled` | `crates/orbivisor-api/tests/volume_reclaim.rs::a_running_vm_keeps_its_share_until_it_is_stopped` | 시험 |
| 남은 예약에서 회수 예상량을 구한다 | `crates/orbivisor-api/src/snapshot_reserve.rs::reserves` `crates/orbivisor-api/src/snapshot_reserve.rs::reclaimable` `crates/orbivisor-types/src/storage.rs::snapshot_reserve` `crates/orbivisor-types/src/storage.rs::RECLAIM_MIN_BYTES` | `crates/orbivisor-api/tests/volume_reclaim.rs::deleting_a_snapshot_of_a_stopped_vm_gives_its_share_back` | 시험 |
| 직접 청한 회수는 예상량과 실행 노드를 정한다 | `crates/orbivisor-api/src/volumes.rs::reclaim_volume` `crates/orbivisor-api/src/volumes.rs::volume_node` `crates/orbivisor-api/src/snapshots.rs::vm_placement` | — | 코드 |
| 삭제와 자동 회수는 따로 끝난다 | `crates/orbivisor-api/src/tasks/volume_reclaim.rs::after_delete` `crates/orbivisor-api/src/tasks/volume_reclaim.rs::offer` `crates/orbivisor-api/src/tasks/volume_snapshot.rs::delete` `crates/orbivisor-api/src/tasks/snapshot.rs::delete` `crates/orbivisor-api/src/snapshot_reserve.rs::reserves` | `crates/orbivisor-api/tests/volume_reclaim.rs::a_failed_reclaim_leaves_the_delete_done_and_can_be_retried` `crates/orbivisor-api/tests/volume_reclaim.rs::deleting_a_volume_snapshot_gives_its_share_back` | 시험 |
| 자동 회수를 건너뛰는 조건 | `crates/orbivisor-api/src/tasks/volume_reclaim.rs::offer` `crates/orbivisor-api/src/tasks/volume_reclaim.rs::awake` | `crates/orbivisor-api/tests/volume_reclaim.rs::zeroing_pools_reclaim_only_when_asked_and_deletes_wait` `crates/orbivisor-api/tests/volume_reclaim.rs::a_running_vm_keeps_its_share_until_it_is_stopped` | 시험 |
| 같은 노드의 볼륨 작업은 같은 줄에 선다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` | — | 코드 |
| 실행 직전에 조건과 회수량을 다시 본다 | `crates/orbivisor-api/src/tasks/volume_reclaim.rs::run` `crates/orbivisor-api/src/tasks/volume_reclaim.rs::awake` `crates/orbivisor-api/src/tasks.rs::perform` | `crates/orbivisor-api/tests/volume_reclaim.rs::a_running_vm_keeps_its_share_until_it_is_stopped` `crates/orbivisor-api/tests/volume_reclaim.rs::reclaim_refuses_other_volumes_and_mixed_versions` | 시험 |
| 회수와 디스크 열기를 겹치지 않는다 | `crates/orbivisor-reconciler/src/resolve.rs::disk` `crates/orbivisor-api/src/vms.rs::check_no_resize_task` | `crates/orbivisor-reconciler/tests/resolve.rs::waits_for_resizes_of_its_disks` | 시험 |
| LV를 배타로 켜고 줄인다 | `crates/orbivisor-driver/src/storage/lvm.rs::reclaim_snapshot` `crates/orbivisor-driver/src/storage/lvm.rs::held_elsewhere` | `crates/orbivisor-driver/src/storage/lvm.rs::shared_reclaim_refuses_a_broken_or_busy_volume` `crates/orbivisor-driver/src/storage/lvm.rs::shared_reclaim_shrinks_the_lv_to_the_reserve` | 시험 |
| 이미지 안에서 더 큰 예약을 찾으면 지킨다 | `crates/orbivisor-driver/src/storage/lvm.rs::reclaim_active` `crates/orbivisor-driver/src/storage/lvm.rs::image_reserve` `crates/orbivisor-driver/src/storage/lvm.rs::largest_snapshot` | `crates/orbivisor-driver/src/storage/lvm.rs::shared_snapshots_keep_and_take_the_room_they_need` `crates/orbivisor-driver/src/storage/lvm.rs::image_reserve_counts_unknown_tags_and_larger_snapshots` | 시험 |
| 마지막 자료 뒤에 앞으로 쓸 몫을 남긴다 | `crates/orbivisor-driver/src/storage/lvm.rs::reclaim_target` `crates/orbivisor-driver/src/storage/lvm.rs::reclaim_active` `crates/orbivisor-driver/src/storage.rs::check` | `crates/orbivisor-driver/src/storage/lvm.rs::reclaim_target_leaves_room_for_every_later_write_after_the_data` `crates/orbivisor-driver/src/storage/lvm.rs::shared_reclaim_shrinks_the_lv_to_the_reserve` `crates/orbivisor-driver/tests/lvm_shared_storage.rs::reclaim_gives_back_the_share_of_deleted_snapshots` | 시험 |
| 줄이기 전후에 이미지를 검사한다 | `crates/orbivisor-driver/src/storage.rs::check` `crates/orbivisor-driver/src/storage/lvm.rs::reclaim_active` | `crates/orbivisor-driver/src/storage/lvm.rs::shared_reclaim_refuses_a_broken_or_busy_volume` | 시험 |
| 반환할 뒷부분부터 지운다 | `crates/orbivisor-driver/src/storage/wipe.rs::wipe_tail` `crates/orbivisor-driver/src/storage/lvm.rs::reclaim_active` `crates/orbivisor-driver/src/storage/lvm.rs::reduce` | `crates/orbivisor-driver/src/storage/lvm.rs::shared_reclaim_wipes_the_tail_before_shrinking` | 시험 |
| 줄인 실제 크기와 지우기 결과를 기록한다 | `crates/orbivisor-api/src/tasks/volume_reclaim.rs::run` `crates/orbivisor-api/src/tasks.rs::audit_wipe` | `crates/orbivisor-api/tests/volume_reclaim.rs::deleting_a_snapshot_of_a_stopped_vm_gives_its_share_back` `crates/orbivisor-api/tests/volume_reclaim.rs::a_failed_reclaim_leaves_the_delete_done_and_can_be_retried` | 시험 |
| 오래 걸리는 회수의 진행과 중단 | `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks.rs::report_wipe` `crates/orbivisor-api/src/tasks.rs::wipe_stage` `crates/orbivisor-api/src/tasks/failure.rs::resolve` `crates/orbivisor-api/src/disk_move.rs::cancel_task` | — | 코드 |
| CLI는 기본으로 회수 완료를 기다린다 | `crates/orbivisorctl/src/cli.rs::VolumeCmd` `crates/orbivisorctl/src/cli.rs::run_cli` `crates/orbivisorctl/src/template.rs::volume_reclaim` `crates/orbivisorctl/src/client.rs::IMPORT_WAIT` | — | 코드 |
| 웹은 회수 가능한 종류에만 메뉴를 보인다 | `web/src/storage/VolumesPage.tsx::VolumesPage` `web/src/storage/san.ts::clusterHas` `web/src/storage/san.ts::onSharedLvm` | `web/src/storage/SanParts.test.tsx` | 시험 |

## 확인 메모

- **계보** — 계획 91의 예약과 127의 지우기를 `docs/superpowers/specs/2026-12-29-plan190-snapshot-space-reclaim-design.md`가 회수에 적용했다. 계획 190의 0.1.49 실험실 기록은 평문 자동·암호화 수동 회수 사례다. 이번에는 시험 본문을 대조했다.
- **문서와 코드의 차이** — `D-1452` 설계 §2는 64 MiB 초과라고 적었으나 `reclaimable`과 `reclaim_active` 모두 정확히 64 MiB도 허용한다. `D-1453` 설계 §5·6은 늘리기와 권한이 같다고 적었으나 직접 회수에는 별도 풀 검사 단계가 없다.
- **시험이 없는 시나리오** — 롤백 제한, 준비 전 거절, 떼는 중과 `failed`·라이브 복원, 임시 스냅샷 합산과 정확히 64 MiB 경계, 자동 Task 생성 오류·중복·대상 소멸, `pending` 시점의 VM 수정·이동, 일반 빌드 대기 시간, 클러스터 크기 누락, 옛 LVM 재시도, `allocated_at`·상태 쓰기 실패, CLI 대기 시간과 출력·`--no-wait`, 웹의 준비 전 차단은 코드로 확인했다.
- **다루지 않는 것** — 스냅샷 삭제와 예약 자동 정리 예외는 `vm-snapshots`·`volume-snapshots`, 볼륨 삭제 대기는 `volumes`, 기본 LV 예약은 `shared-lvm`, 실행 중 공간 부족 복구는 `volume-autogrow`, Task 공통 상태는 `tasks`다.
- **남은 의문** — `Q-2009` 붙은 디스크에 대해 `crates/orbivisor-api/src/volumes.rs::resize_volume`은 풀의 `storage.allocate`도 검사하고 `crates/orbivisor-api/src/volumes.rs::reclaim_volume`은 경로표의 볼륨 권한을 통과한 뒤 따로 검사하지 않는다. 설계 §6은 같은 권한을 요구하지만 안내서는 볼륨 권한만 명시한다. 풀의 자리를 돌려주는 동작이라 구별했는지 불분명하다. 모의 API에서 VM에만 할당 권한을 주면 회수는 완료되고 확장은 403이었다.

- **추가 대조** — `parses_snapshot_and_resize_commands`는 CLI 인자와 기본 옵션만 검사한다. 대기·출력은 구현을 확인했다. 누적 회수(`D-1454`)와 자동 작업 생성 중단은 코드로 확인했다. 분리 중인 상태에서 웹의 회수 메뉴와 서버의 409 응답(`Q-2011`), 직접 요청 두 건의 접수 뒤 한 건만 성공하는 동작(`Q-2012`)은 모의 시험으로 확인했다.
- **후속 시험** — [`Q-2009~Q-2012` 검증 결과](../../reviews/73ce2e6f/README.md#q-2009) · `73ce2e6f`.
