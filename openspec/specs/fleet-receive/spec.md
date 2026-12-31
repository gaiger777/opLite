# fleet-receive

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 mobility · 계보 계획 90, 103, 143, 194 · 안내서 `docs/guide/fleet.md#라이브로-옮기기`, `docs/guide/fleet.md#콜드-마이그레이션`, `docs/guide/fleet.md#앞단-프록시`

## Purpose

다른 클러스터에서 옮겨 오는 VM을 받는 노드(대상 노드)가 하는 일과, 보내는 쪽이 그 노드에 닿는 통로다. 켜진 VM이면 받는 QEMU와
복사받을 디스크를 먼저 준비하고, 예약이 준 표로 연 통로로 메모리·디스크·펌웨어 파일을 받으며, 되돌린 예약이 남긴 QEMU와 디스크를 치운다.
예약·임대·확정·취소는 `fleet-incoming`이, 통로를 열어 보내는 쪽 Task는 `fleet-move`가 다룬다.

## Requirements

### Requirement: 켜진 VM을 받을 노드 준비

받는 쪽 API는 켜진 VM을 예약할 때 답하기 전에 대상 노드에 받는 QEMU와 복사받을 디스크를 준비시키고, 준비하지 못하면 까닭을 가리키는 코드로 거절해야 한다(SHALL).

#### Scenario: 같은 저장소인데 이미지가 보이지 않는다

- **GIVEN** 디스크가 `shared`인데 대상 노드의 풀에 그 이미지가 없다
- **WHEN** 예약한다
- **THEN** 409 `shared_volume_missing`이다

#### Scenario: 대상 노드에 닿지 않는다

- **WHEN** API 노드가 대상 노드를 부르지 못한다
- **THEN** 503 `target_unavailable`이다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM을 예약한다
- **THEN** 받는 QEMU를 띄우지 않고 201을 답한다

#### Scenario: 풀에 같은 볼륨이 이미 있다

- **GIVEN** 복사받을 디스크와 id와 형식이 같은 볼륨이 대상 풀에 이미 있다
- **WHEN** 켜진 VM을 예약한다
- **THEN** 409 `target_failed`이고 있던 볼륨은 지우지 않는다

#### Scenario: 준비하다 실패한 노드의 뒷정리

- **GIVEN** 대상 노드가 디스크를 만든 뒤 받는 QEMU를 띄우지 못했다
- **WHEN** 예약이 실패한다
- **THEN** API가 대상 노드에 취소를 보내고, 대상 노드는 이 예약으로 만든 디스크를 지운다

### Requirement: 통로 표

받는 쪽 API는 예약이 준 표가 그 VM과 Task, 채널 이름의 앞부분에 맞고 예약한 지 30분 안이며 예약이 확정되거나 되돌려지지 않았을 때만 통로를 열어야 한다(SHALL).

#### Scenario: 다른 VM의 표

- **WHEN** VM `a`의 예약이 준 표로 VM `b`의 통로를 연다
- **THEN** 403 `ticket_invalid`이다

#### Scenario: 다른 종류의 채널

- **GIVEN** 꺼진 VM의 예약이 준 표다
- **WHEN** 그 표로 `migration` 채널을 연다
- **THEN** 403 `ticket_invalid`이다

#### Scenario: 되돌린 예약의 표

- **WHEN** 예약을 취소한 뒤 그 표로 통로를 연다
- **THEN** 409 `incoming_aborted`이다

### Requirement: 통로 잇기

`GET /fleet/incoming/{vm}/tunnel/{channel}`은 `Upgrade: orbivisor-tunnel/1` 요청을 101로 받아 대상 노드의 그 채널 소켓과 바이트를 그대로 주고받게 이어야 한다(SHALL).

#### Scenario: 다른 API 노드로 들어왔다

- **GIVEN** VM을 받는 노드는 노드 2다
- **WHEN** 노드 1의 API로 통로를 연다
- **THEN** 노드 1이 노드 2로 넘겨 101이고 보낸 바이트가 노드 2의 소켓에 닿는다

#### Scenario: 앞단이 Upgrade를 떼었다

- **WHEN** `Upgrade` 헤더 없이 통로를 부른다
- **THEN** 426 `upgrade_not_passed`이다

#### Scenario: 이름이 틀린 채널

- **WHEN** 채널 이름에 대문자가 있다
- **THEN** 400 `invalid_channel`이다

#### Scenario: 받는 소켓이 없다

- **WHEN** 대상 노드가 그 채널의 소켓에 잇지 못한다
- **THEN** 502 `tunnel_unavailable`이다

#### Scenario: 한쪽이 닫힌다

- **GIVEN** 통로가 열려 있다
- **WHEN** 보내는 쪽이 쓰기를 닫는다
- **THEN** 대상 노드의 소켓은 끝을 읽고, 반대 방향의 바이트는 계속 흐른다
- **AND** 대상 노드의 소켓이 끊기면 보내는 쪽 연결도 닫힌다

### Requirement: 통로 연결 상한

대상 노드는 예약 하나에 동시에 열린 통로를 16개까지만 받아야 한다(SHALL).

#### Scenario: 열일곱째 연결

- **GIVEN** 한 예약의 통로가 16개 열려 있다
- **WHEN** 하나를 더 연다
- **THEN** 429 `too_many_channels`이다
- **AND** 열린 통로 하나가 닫히면 다시 열 수 있다

### Requirement: 메모리를 다 받을 때까지 기다리기

`POST /fleet/incoming/{vm}/wait`는 켜진 VM이면 대상 노드의 받는 QEMU가 메모리를 다 받은 뒤에 200을 답해야 한다(SHALL).

#### Scenario: 다 받았다

- **GIVEN** 예약이 준비됐고 보내는 쪽이 메모리를 보냈다
- **WHEN** 그 Task로 부른다
- **THEN** 받기가 끝난 뒤 200이다

#### Scenario: 받기에 실패했다

- **WHEN** 받는 QEMU가 다 받기 전에 끝났다
- **THEN** 409 `incoming_failed`이다

#### Scenario: 아직 준비 중이다

- **WHEN** 준비 중인 예약에 부른다
- **THEN** 409 `incoming_not_ready`이다

#### Scenario: 꺼진 VM이거나 노드에 닿지 않는다

- **WHEN** 준비된 꺼진 VM의 예약에 부른다
- **THEN** 바로 200이다
- **AND** 켜진 VM인데 대상 노드에 닿지 않으면 503 `target_unavailable`이다

### Requirement: 꺼진 채 받는 디스크

대상 노드는 채널 `nbd:<디스크 차례>`가 열리면 복사하기로 한 디스크만 새 볼륨으로 만들어 쓰게 하고, 되돌린 예약의 볼륨은 지워야 한다(SHALL).

#### Scenario: 기존 이미지를 발견하거나 풀을 바꿔 다시 예약한다

- **WHEN** 새 예약이 복사를 요구하지만 같은 위치에 이 노드가 만들었다는 기록이 없는 이미지가 있다
- **THEN** 기존 이미지를 남기고 거절한다. 다른 풀의 같은 볼륨 ID로 만든 기록을 근거로 삭제하지 않는다

#### Scenario: 디스크를 받아 확정한다

- **GIVEN** 디스크 하나를 복사할 꺼진 VM의 예약이 있다
- **WHEN** 보내는 쪽이 `nbd:0`으로 디스크를 쓰고 확정한다
- **THEN** 대상 풀의 볼륨 내용이 원본과 같다

#### Scenario: 별도 CephFS 폴더에 꺼진 VM을 받는다

- **GIVEN** 원본과 다른 CephFS 경로에 준비된 풀이 있고 `copy`로 예약한 raw 디스크의 파일은 아직 없다
- **WHEN** 대상 노드에서 `nbd:0` 채널을 연다
- **THEN** 대상의 풀 마운트 아래 `<볼륨 id>.raw`를 만들고 쓰기 대상으로 연다

#### Scenario: 받다 만 볼륨

- **GIVEN** `nbd:0`으로 받다가 실패해 예약을 되돌렸다
- **WHEN** 대상 노드의 청소가 돈다
- **THEN** 받다 만 볼륨이 풀에 남지 않고 같은 VM을 다시 예약할 수 있다

#### Scenario: 끊긴 채널을 다시 연다

- **GIVEN** 같은 예약이 `nbd:0`으로 디스크를 받다가 연결이 끊겼다
- **WHEN** `nbd:0`을 다시 연다
- **THEN** 앞 연결이 만든 볼륨을 지우고 새 볼륨으로 처음부터 받는다

#### Scenario: 새 볼륨을 0으로 채우지 않는 풀

- **GIVEN** 대상 풀이 새 볼륨을 0으로 채우지 않는 LVM-thin 풀이다
- **WHEN** `nbd:0`을 연다
- **THEN** 502 `tunnel_unavailable`이다

### Requirement: 꺼진 채 받는 펌웨어 파일

대상 노드는 채널 `file:uefi-vars`와 `file:tpm`으로 온 파일을 256 MiB까지 받아 VM의 상태 디렉터리에 두고 결과를 한 줄 JSON으로 답해야 한다(SHALL).

#### Scenario: 예약 종료 후 도착한 파일

- **WHEN** 열린 파일 채널의 전송이 끝나기 전에 해당 표의 예약이 사라졌다
- **THEN** 저장 전에 예약을 다시 확인하여 파일을 쓰지 않는다

#### Scenario: UEFI 변수를 이어받는다

- **GIVEN** 변수 파일의 크기가 대상 노드의 템플릿과 같다
- **WHEN** `file:uefi-vars`로 보낸다
- **THEN** 답은 `kept: true`이고 확정한 VM이 그 변수로 켜진다

#### Scenario: 템플릿과 크기가 다르다

- **WHEN** 크기가 다른 변수 파일을 보낸다
- **THEN** 파일을 버리고 `kept: false`와 경고를 답하며 옮기기는 이어진다

#### Scenario: TPM 상태

- **GIVEN** VM이 TPM을 쓴다
- **WHEN** `file:tpm`으로 상태 파일을 보낸다
- **THEN** 답은 `kept: true`이고 파일의 해시와 이 노드가 VM 기록에 남아 확정한 VM이 그 상태로 켜진다

#### Scenario: 받지 않는 파일

- **WHEN** TPM이 없는 VM의 `file:tpm`을 연다
- **THEN** 403 `ticket_invalid`이다
- **AND** 256 MiB를 넘는 파일을 보내면 두지 않고 답에 `error`가 있다

### Requirement: 받는 노드의 남은 것 정리

대상 노드는 시작할 때와 기본 30분마다 VM 기록이 사라진 예약의 받는 QEMU를 끄고, 리더가 확인한 인덱스까지 반영한 뒤에만 이 노드가 만든 복사 디스크 중 현재 볼륨이 쓰지 않는 사본을 지워야 한다(SHALL).

#### Scenario: 취소 후 정리와 확정 도중의 정리가 겹친다

- **WHEN** 만든 이미지를 사용 중이거나 최신 상태를 읽지 못하거나 같은 VM을 다시 받는 중이다
- **THEN** 바로 지우지 않고 정리를 다시 시도한다
- **AND** VM이 확정된 뒤 같은 풀의 볼륨 기록에 `incoming`만 남은 상태라면 디스크를 보존한다

#### Scenario: 기록이 사라진 예약

- **GIVEN** 켜진 VM의 예약이 되돌려져 VM과 볼륨 기록이 없고, 대상 노드에 받는 QEMU와 이 노드가 만든 복사 디스크가 남았다
- **WHEN** 그 노드의 정리가 돈다
- **THEN** QEMU를 끄고 복사 디스크를 지운다
- **AND** 만들었다고 적히지 않은 볼륨은 지우지 않는다

#### Scenario: 켜진 채 공유 풀로 복사한 VM이 확정됐다

- **GIVEN** 확정 뒤 `target` 기록의 디스크 하나가 `created: true`이고 볼륨의 `status.node`는 비어 있다
- **WHEN** 지금 볼륨의 공유 풀 이름이 기록과 같고 그 볼륨을 옮기는 Task가 없을 때 정리한다
- **THEN** 디스크를 보존하고 기록만 지운다. `status.node`가 다른 노드여도 같다

#### Scenario: 살아 있는 예약

- **GIVEN** 예약이 아직 있다
- **WHEN** 그 노드의 정리가 돈다
- **THEN** 받는 QEMU와 복사 디스크를 그대로 둔다

#### Scenario: 복구 보류 중

- **GIVEN** 클러스터가 상태 복원 뒤 복구 보류 중이다
- **WHEN** 30분이 지난다
- **THEN** 정리가 돌지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 켜진 VM을 받을 노드 준비 | `crates/orbivisor-api/src/fleet_incoming.rs::prepare_target` `crates/orbivisor-api/src/incoming.rs::incoming_fleet` `crates/orbivisor-api/src/incoming.rs::create_recorded` `crates/orbivisor-api/src/incoming.rs::abort_fleet` | — | 코드 |
| 통로 표 | `crates/orbivisor-api/src/fleet_incoming.rs::check_ticket` `crates/orbivisor-api/src/fleet_incoming.rs::channels_for` `crates/orbivisor-api/src/fleet_tunnel.rs::verify` | `crates/orbivisor-api/src/fleet_incoming.rs::tickets_round_trip_and_reject_other_vms_channels_and_expiry` `crates/orbivisor-api/tests/fleet_tunnel.rs::bad_tickets_channels_and_tokens_are_refused` | 시험 |
| 통로 잇기 | `crates/orbivisor-api/src/fleet_tunnel.rs::tunnel` `crates/orbivisor-api/src/fleet_tunnel.rs::splice` | `crates/orbivisor-api/tests/fleet_tunnel.rs::bytes_echo_through_the_tunnel_to_the_target_node` `crates/orbivisor-api/tests/fleet_tunnel.rs::a_front_proxy_that_drops_upgrade_is_named` `crates/orbivisor-api/tests/fleet_tunnel.rs::closing_one_side_closes_the_other` `crates/orbivisor-api/tests/two_nodes.rs::a_tunnel_reaching_another_api_node_is_forwarded_to_the_target_node` | 시험 |
| 통로 연결 상한 | `crates/orbivisor-types/src/fleet_move.rs::MAX_TUNNEL_CHANNELS` | `crates/orbivisor-api/tests/fleet_tunnel.rs::tunnel_connections_are_capped_per_reservation` | 시험 |
| 메모리를 다 받을 때까지 기다리기 | `crates/orbivisor-api/src/fleet_incoming.rs::wait_incoming` `crates/orbivisor-api/src/incoming.rs::wait` | — | 코드 |
| 꺼진 채 받는 디스크 | `crates/orbivisor-api/src/tasks/fleet_receive.rs::open_disk` `crates/orbivisor-api/src/tasks/fleet_receive.rs::reap` `crates/orbivisor-driver/src/storage/storages.rs::Kind::of` `crates/orbivisor-driver/src/storage.rs::create_volume` `crates/orbivisor-driver/src/storage.rs::volume_path` `crates/orbivisor-driver/src/storage.rs::pool_root` `crates/orbivisor-api/src/fleet_incoming.rs::target_format` `crates/orbivisor-api/src/tasks/fleet_receive.rs::create_or_replace` | `crates/orbivisor-api/tests/fleet_move.rs::a_stopped_move_copies_the_disk_and_commits_on_another_qemu` `crates/orbivisor-api/tests/fleet_move.rs::a_failed_copy_rolls_back_and_can_be_retried` `crates/orbivisor-api/tests/fleet_move.rs::an_image_the_move_did_not_make_is_never_deleted` `crates/orbivisor-api/tests/fleet_move.rs::a_retry_into_another_pool_leaves_its_image_alone` | 시험 |
| 꺼진 채 받는 펌웨어 파일 | `crates/orbivisor-api/src/tasks/fleet_receive.rs::open_file` `crates/orbivisor-api/src/tasks/fleet_receive.rs::record_tpm` `crates/orbivisor-types/src/fleet_move.rs::vars_fit` `crates/orbivisor-api/src/tasks/fleet_receive.rs::reserved` | `crates/orbivisor-api/tests/fleet_move.rs::uefi_variables_follow_or_are_dropped_with_a_warning` `crates/orbivisor-api/tests/fleet_move.rs::a_file_channel_that_outlives_the_reservation_writes_nothing` | 시험 |
| 받는 노드의 남은 것 정리 | `crates/orbivisor-api/src/tasks/migrate.rs::sweep_every` `crates/orbivisor-api/src/tasks/migrate.rs::sweep_incoming` `crates/orbivisor-api/src/migration_disks.rs::decide` `crates/orbivisor-api/src/migration_disks.rs::clean_up` `crates/orbivisor-types/src/storage.rs::is_shared` `crates/orbivisor-cluster/src/cluster.rs::read_index` `crates/orbivisor-api/src/fleet_incoming.rs::plan` `crates/orbivisor-api/src/tasks/fleet_receive.rs::is_leftover` `crates/orbivisor-api/src/tasks/fleet_receive.rs::remove` | `crates/orbivisor-api/src/migration_disks.rs::fleet_moves_keep_their_records_until_they_end` `crates/orbivisor-api/tests/incoming.rs::sweep_keeps_the_disks_of_shared_pools` `crates/orbivisor-api/tests/fleet_move.rs::an_image_in_use_is_removed_later` `crates/orbivisor-api/tests/fleet_move.rs::the_disk_survives_a_cleanup_in_the_middle_of_the_commit` | 시험 (실기 미확인) |

## 확인 메모

- **8c7a58b3 대조** — Q-535·544·545의 생성 기록과 재시도, 확정 중 보존을 대조했다. 프로세스 재시작 시 기록 보존(Q-543)은 별도다.

- **계보**: 계획 194 1부에서 CephFS도 마운트한 폴더의 파일로 디스크를 받는다.
  계획 90(통로와 표, 켜진 채 받기와 꺼진 채 받기), 103(받는 암호화 볼륨을 예약이 정한 새 키로 만들기), 143(복구 보류 중에는 정리를 쉼). 까닭은 `docs/superpowers/specs/2026-12-06-fleet-design.md` 8절과 9절에 있다.
- **실기 확인**: `docs/guide/fleet.md#한계`는 실험실(aarch64 TCG)에서 같은 저장소·복사 라이브와 꺼진 채 옮기기를 확인했고, 복사 중 대상 죽이기는 확인하지 않았다고 적었다. 그때 대상 노드에 남은 것을 치우는 "받는 노드의 남은 것 정리"에만 표시했다.
- **표의 범위**: 표는 한 번 쓰고 버리는 값이 아니다. 예약이 있고 30분 안이면 여러 연결에 쓴다. 표만으로는 통로가 열리지 않고 토큰도 있어야 한다. 채널 이름이 표의 앞부분으로 시작하면 맞는 것으로 본다: 켜진 VM의 표는 `migration`과 `nbd`, 꺼진 VM의 표는 `nbd`와 `file:`이다. 통로는 임대를 보지 않으므로 임대가 끝난 뒤에도 리더의 정리가 예약을 되돌릴 때까지 열린다. 확인은 연결을 열 때만 하고 열린 연결은 표가 끝나도 끊기지 않는다.
- **파일 채널의 끝**: 보내는 쪽이 쓰기를 닫은 것과 연결이 끊긴 것을 가리지 않는다. 잘린 TPM 상태도 파일로 두고 해시를 적지만, 보내는 쪽이 답을 받지 못해 옮기기를 실패로 하고 되돌리므로 확정까지 가지 않는다(코드로만 확인).
- **문서와 코드의 차이**
  - `POST /fleet/incoming/{vm}/wait`의 OpenAPI 응답은 200과 4XX뿐이다. 코드는 대상 노드에 닿지 않으면 503 `target_unavailable`을 낸다(`crates/orbivisor-api/src/fleet_incoming.rs::wait_incoming`, 대장 `D-438`).
  - 안내서 `docs/guide/fleet.md` 라이브로 옮기기는 표를 "일회용"이라고 한다. 코드는 예약이 끝날 때까지 같은 표를 여러 번 받는다(`crates/orbivisor-api/src/fleet_tunnel.rs::verify`, 대장 `D-418`).
- **시험이 없는 시나리오**(근거가 "시험"인 요구사항 안에서 코드로만 확인한 것)
  - 꺼진 VM의 사본 생성과 기존 이미지 거절을 대조했다. 운영 중인 동일 CephFS에서의 이관은 미확인이다.
  - 받는 노드의 남은 것 정리: 받는 QEMU 끄기, 복구 보류, 실제 클러스터 사이의 예약부터 확정 뒤 정리까지. 공유 풀 보존 시험은 공유 디렉터리와 대상 기록으로 정리만 확인한다. 꺼진 채 받는 디스크: 0으로 채우지 않는 풀. 꺼진 채 받는 펌웨어 파일: TPM 상태, 받지 않는 파일.
- **다루지 않는 것**
  - 예약과 미리 보기의 검사, 대상 노드 고르기, 디스크를 `copy`나 `shared`로 정하는 것, 예약의 답(표·끝점), 예약이 실패할 때의 코드 전체와 기록 지우기 — `fleet-incoming`
  - 임대, 확정, 취소(받는 QEMU를 끄고 복사받은 디스크를 지우는 것 포함), 끝난 임대의 청소, 감사 — `fleet-incoming`
  - 기다리기와 통로 요청에 드는 그 VM의 `vm.fleet_move`, VM 기록이 없는 id의 답, 기능 `fleet-migrate`의 확인 — `fleet-incoming`
  - 보내는 쪽 Task와 통로의 보내는 끝(주소의 차례, 대역폭 제한) — `fleet-move`
  - 클러스터 안 마이그레이션의 받기 — `live-migration`, 그때 복사한 로컬 디스크의 기록과 정리 — `local-disk-migration`
  - 통로 소켓의 소유자와 권한 — `qemu-isolation`. 켤 때 UEFI 변수와 TPM 상태를 쓰는 규칙 — `vm-firmware`. 복구 보류를 걸고 푸는 것 — `cluster-restore`
- **`fleet-incoming`과 걸치는 것**(자세한 내용은 그 스펙의 확인 메모): 임대가 끝난 켜진 VM의 예약을 되돌릴 때 대상 노드에 취소를 보내지 않아 받는 QEMU와 디스크가 노드의 정리까지 남는 것 `D-437`·`Q-539`, 임대 120초가 대상 노드 준비 전부터 흐르는 것 `Q-540`, 꺼진 VM의 `shared` 디스크는 이미지가 보이는지 확인하지 않는 것 `Q-549`, 확정이 다 받았는지 보지 않는 것 `Q-551`, 안내서가 UEFI 변수의 크기가 다르면 409라고 한 것 `D-435`, 등록하지 않은 클러스터의 같은 NFS·RBD·CephFS에서 이미 대상 이미지가 있는 켜진 VM이 복사되지 않고 409 `target_failed`인 것 `D-440`.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음)
  1. Q-535의 기존 이미지 삭제 경로는 생성 기록 대조와 충돌 거절로 변경됐다.
  2. 결함 의심: 표가 예약한 지 30분 만에 끝나고 늘리는 길이 없다. 지금 동작 — 만료는 연결을 열 때만 본다. 보내는 쪽은 디스크를 다 복사한 뒤에 `migration` 채널을 열고 꺼진 VM은 디스크와 펌웨어 파일마다 차례로 채널을 열므로, 복사가 30분을 넘으면 다음 채널이 403 `ticket_invalid`다. 확정 전이라 되돌려지고 원본은 남는다. 디스크가 모두 `shared`이거나, 꺼진 VM의 디스크가 하나이고 보낼 펌웨어 파일이 없으면 걸리지 않는다. 의심하는 까닭 — 설계와 설정의 디스크 복사 한도는 12시간이고, 둘이 부딪친다는 말이나 한계로 받아들인다는 말이 설계와 계획 90에 없다(`crates/orbivisor-types/src/fleet_move.rs::TICKET_SECS`, `crates/orbivisor-api/src/fleet_incoming.rs::check_ticket`).
  3. Q-543은 남는다. 꺼진 채 받은 이미지의 목록은 메모리에 있어 재시작 뒤 폐기된 시도의 이미지를 정리하지 못할 수 있다. 다음 시도는 출처를 모르는 기존 이미지를 거절한다.
  4. Q-544·545의 일회성 정리와 풀 구분 누락은 재시도와 풀별 생성 기록으로 바뀌었다.
  6. 의문: 켜진 VM의 표로도 꺼진 채 받는 디스크 채널 `nbd:<디스크 차례>`를 열 수 있다. 앞부분 `nbd`가 같고, 채널을 여는 쪽은 예약이 꺼진 채 받기인지 보지 않는다. 의도인지 적은 곳을 찾지 못했다(`crates/orbivisor-api/src/fleet_incoming.rs::channels_for`, `crates/orbivisor-api/src/tasks/fleet_receive.rs::open_disk`).
