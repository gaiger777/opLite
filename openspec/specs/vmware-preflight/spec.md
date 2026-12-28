# vmware-preflight

> 기준 main `6f633c4b` (2026-12-24) · 도메인 protection · 계보 계획 72, 121 · 안내서 `docs/guide/backup.md#vcenter-일괄-이전과-따뜻한-이전`

## Purpose

이전 계획(종류 `vmware-migration`)에 든 원본 VM을 대상의 네트워크·풀·하드웨어·폴더에 잇는 매핑 규칙과, 아무것도 쓰지 않고 VM마다 옮길 수 있는지 판정하는 미리 확인이다.
운영자는 API와 `orbivisorctl vmware migration preflight`, 웹의 새 이전 화면(`/migrations/-new`)에서 시작하기 전에 VM마다 막힌 까닭과 경고를 본다.

## Requirements

### Requirement: 네트워크는 덮어쓰기, 규칙, 같은 이름 차례로 잇는다

API는 원본 NIC의 대상 네트워크를 VM의 덮어쓰기, `moref:<id>` 규칙, 이름 규칙, 요청한 사용자가 볼 수 있는 같은 이름의 네트워크 차례로 정하고, 정하지
못하면 그 NIC 자리에 `network_unmapped`로 막아야 한다(SHALL).

#### Scenario: 규칙과 같은 이름

- **GIVEN** NIC 둘의 원본 네트워크가 `VM Network`와 분산 포트 그룹이고 규칙은 뒤의 것의 `moref:` 하나뿐이다
- **WHEN** 볼 수 있는 네트워크 `VM Network`가 있다
- **THEN** 첫 NIC는 `VM Network`, 둘째 NIC는 규칙의 네트워크에 붙는다

#### Scenario: 이을 곳이 없다

- **WHEN** 규칙이 없고 같은 이름의 네트워크가 없거나 볼 수 없다
- **THEN** `at`이 `nics.<순번>`이고 `code`가 `network_unmapped`인 오류다

### Requirement: 디스크마다 볼륨 하나를 정한 풀에 둔다

API는 원본 디스크마다 크기가 같은 대상 볼륨 `<대상 이름>-disk<순번>`을 두고, 그 풀을 덮어쓰기의 순번, 데이터스토어 규칙, `default_pool` 차례로 정하며,
정하지 못하면 `pool_unmapped`로 막아야 한다(SHALL).

#### Scenario: 데이터스토어마다 다른 풀

- **GIVEN** 규칙이 `ds1`을 `fast`로 보내고 `default_pool`은 `bulk`다
- **WHEN** `ds1`과 `ds2`에 디스크가 하나씩 있는 `web01`을 미리 확인한다
- **THEN** `web01-disk0`은 `fast`에, `web01-disk1`은 `bulk`에 그 풀의 기본 형식으로 둔다
- **AND** 볼륨의 레이블 `orbivisor.io/vmware-vm`은 항목의 id다

#### Scenario: 풀이 없다

- **WHEN** `ds2`의 규칙도 `default_pool`도 없다
- **THEN** `at`이 `disks.1`이고 `code`가 `pool_unmapped`인 오류다

### Requirement: 하드웨어는 덮어쓰기, 규칙, 제안 차례로 정한다

API는 만들 VM의 디스크 버스와 NIC 모델을 VM의 덮어쓰기, 계획의 규칙, 게스트 OS에서 고른 제안 차례로 정하고, CPU 모델과 MAC 유지는 덮어쓰기, 규칙
차례로 정하되 둘 다 없으면 `host`와 원본 MAC으로 두어야 한다(SHALL).

#### Scenario: 덮어쓰기가 규칙을 이긴다

- **GIVEN** 규칙의 `devices`는 `sata`·`e1000e`이고 `keep_macs`는 거짓이다
- **WHEN** 덮어쓰기에 `nic_model` `virtio`와 `memory_mib` 2048만 있다
- **THEN** NIC는 `virtio`, 디스크는 `sata`, 메모리는 2048MiB이고 NIC에 원본 MAC이 없다

#### Scenario: 규칙이 없다

- **WHEN** Linux 원본에 장치 규칙과 덮어쓰기가 없다
- **THEN** 디스크는 `virtio-blk`, 소켓과 코어는 원본의 것이고 원본 MAC을 그대로 쓴다

#### Scenario: Windows의 드라이버 ISO

- **GIVEN** 규칙 `driver_iso`가 `virtio-win.iso`다
- **WHEN** Windows 원본을 매핑한다
- **THEN** 디스크는 `sata`이고 그 ISO가 CD로 붙는다(Windows가 아닌 VM에는 붙이지 않는다)

#### Scenario: NIC의 주소를 준다

- **WHEN** 덮어쓰기 `ips`의 둘째 자리에만 주소가 있다
- **THEN** 만들 VM의 둘째 NIC가 그 주소를 청하고 첫 NIC에는 준 주소가 없다

### Requirement: 대상 폴더는 덮어쓰기가 폴더 규칙보다 앞선다

API는 만들 VM의 폴더를 VM의 덮어쓰기, `flat`의 `into`나 `mirror`의 `under` 차례로 정하고 모두 없으면 루트로 두며, `mirror`의 원본 경로는 데이터센터의 `vm` 폴더
아래 부분만 써야 한다(SHALL).

#### Scenario: 덮어쓰기

- **GIVEN** 규칙은 `mirror`이고 `under`는 한 폴더다
- **WHEN** 덮어쓰기에 다른 폴더를 준다
- **THEN** 대상은 덮어쓴 폴더다

#### Scenario: 원본 경로를 따라 만든다

- **GIVEN** 규칙이 `mirror`이고 덮어쓴 폴더가 없다
- **WHEN** 원본 폴더가 `DC1/vm/Prod/Web`인 VM을 미리 확인한다
- **THEN** `at`이 `folder`이고 `code`가 `folder_created`인 경고에 경로 `Prod/Web`이 있다

### Requirement: 여러 VM이 함께 쓰는 디스크는 조건이 맞을 때만 공유 볼륨이 된다

API는 multi-writer 디스크를 차가운 이전이고, 함께 쓰는 원본 VM이 모두 같은 계획에 있고, 대상이 공유 풀이고, 모든 노드가 `shared-disks`를 알릴 때만
받아 `raw` 공유 볼륨으로 두어야 한다(SHALL).

#### Scenario: 조건이 맞는다

- **GIVEN** 차가운 계획에 vmdk 하나를 함께 쓰는 VM 둘이 있고 그 데이터스토어가 공유 풀로 간다
- **WHEN** 매핑한다
- **THEN** 그 디스크의 볼륨은 `shared`가 참이고 형식은 `raw`다

#### Scenario: 조건이 어긋난다

- **WHEN** 따뜻한 계획이거나, 계획 밖 VM도 그 vmdk를 쓰거나, 대상 풀이 공유 풀이 아니다
- **THEN** 그 디스크 자리에 차례로 `vmware_multi_writer`, `vmware_multi_writer_outside`, `vmware_multi_writer_pool`로 막는다

#### Scenario: 공유 디스크를 모르는 노드

- **GIVEN** `shared-disks`를 알리지 않은 노드가 있다
- **WHEN** 차가운 계획의 그 VM을 미리 확인한다
- **THEN** `at`이 `disks`인 `vmware_multi_writer` 오류다

### Requirement: 미리 확인은 쓰지 않고 VM마다 판정한다

API는 `POST /vmware-migrations/{key}/preflight`를 받으면 계획·항목·볼륨을 바꾸지 않고, 문제가 있어도 200으로 VM마다 `level`과 `problems`를 답해야 한다(SHALL).

#### Scenario: 경고만 있다

- **GIVEN** 우리 쪽 검사를 모두 지나는 `web01`이 있다
- **WHEN** 본문 `{}`로 미리 확인한다
- **THEN** 200이고 `web01`의 `level`은 `warn`이며 고른 노드 `node`와 만들 VM `spec_preview`가 있다
- **AND** 볼륨은 하나도 생기지 않는다

#### Scenario: 판정의 차례

- **WHEN** 한 VM에 오류가 하나라도 있거나, 경고만 있거나, 아무 문제가 없다
- **THEN** `level`은 차례로 `blocked`, `warn`, `ok`다

#### Scenario: 일부 VM을 다시 읽어 본다

- **WHEN** `{"vms": ["web01"], "refresh": true}`로 부른다
- **THEN** 인벤토리를 새로 읽고 `web01`만 답한다. 계획에 없는 이름이면 400 `vmware_vm_not_found`다

#### Scenario: 원본에서 사라진 VM

- **WHEN** 항목의 원본 VM이 인벤토리에 없다
- **THEN** `at`이 `source`인 `vmware_vm_gone` 하나로 `blocked`다

#### Scenario: 시작한 계획의 기다리는 VM

- **GIVEN** `running` 계획의 `db01`이 아직 복사하지 않은 `pending`이다
- **WHEN** `{"vms": ["db01"]}`로 미리 확인한다
- **THEN** 계획의 단계를 보지 않고 200으로 답하며 항목은 그대로 `pending`이다

#### Scenario: 노드를 정했다

- **WHEN** 항목에 노드가 적혀 있거나 규칙 `node`가 있다
- **THEN** 항목의 노드, 규칙의 노드 차례로 그 노드에 둘 수 있는지 보고, 둘 다 없으면 스케줄러가 고른 노드를 답한다

#### Scenario: 감사

- **WHEN** 미리 확인을 부른다
- **THEN** 설명이 없는 감사 줄이 하나 남는다(`POST /vm-checks`는 남기지 않는다)

### Requirement: 미리 확인은 볼 수 없는 객체를 드러내지 않는다

API는 미리 확인에서 대상 폴더의 권한이 거절되면 그 거절만, 풀·네트워크·ISO의 권한이 거절되면 거절과 거기까지 함께 찾은 문제만 우리 쪽 문제로 알리고,
거절된 풀의 용량과 노드·만들 VM·할당량·배치의 결과를 답에 넣지 않아야 한다(SHALL).

#### Scenario: 풀을 쓸 수 없는 사용자

- **GIVEN** 사용자는 루트의 `vm.create`만 있고 계획의 풀 `local`을 쓸 수 없다
- **WHEN** 디스크가 둘인 `web01`을 미리 확인한다
- **THEN** 우리 쪽 문제는 `disks.0`과 `disks.1`의 `forbidden`뿐이고 `node`와 `spec_preview`가 없다

#### Scenario: 볼 수 없는 네트워크

- **GIVEN** 네트워크 규칙이 없고 이름이 같은 네트워크를 사용자가 볼 수 없다
- **WHEN** 미리 확인한다
- **THEN** 그 NIC는 `network_unmapped`다

#### Scenario: 대상 폴더에 만들 수 없다

- **WHEN** 대상 폴더에 `vm.create`가 없다
- **THEN** 우리 쪽 문제는 `at`이 `folder`인 거절 하나다

#### Scenario: 대상 이름도 겹친다

- **GIVEN** 계획의 풀을 쓸 수 없는 사용자이고 대상 이름의 VM이 이미 있다
- **WHEN** 디스크가 하나인 VM을 미리 확인한다
- **THEN** `name`의 `name_taken`과 `disks.0`의 `forbidden`이 함께 있고 `node`와 `spec_preview`는 없다

### Requirement: 원본 쪽 막음은 이전 방식을 따른다

API는 미리 확인에서 인벤토리의 값으로 원본 VM을 보고, 스냅샷이나 읽는 길에 걸리는 사정을 이전 방식에 맞는 코드로 막아야 한다(SHALL).

#### Scenario: 두 방식 모두 막는다

- **GIVEN** 원본 연결이 디스크를 읽는 길이 `folder`다
- **WHEN** 우리 것이 아닌 스냅샷이 있거나, `instanceUuid`가 달라졌거나, 디스크가 없거나 32개를 넘거나, RDM이거나 읽을 수 없는 디스크이거나, `/folder`로 읽을 수 없는
  데이터스토어에 있다
- **THEN** 차례로 `vmware_snapshots`, `vmware_vm_replaced`, `vmware_no_disks`, `vmware_too_many_disks`, `vmware_rdm`, `vmware_disk_backing`,
  `vmware_needs_vddk`로 막는다
- **AND** 읽는 길이 VDDK이면 그 데이터스토어의 디스크를 `vmware_needs_vddk`로 막지 않는다

#### Scenario: 따뜻한 이전만 막는다

- **WHEN** Fault Tolerance가 켜졌거나, 템플릿이거나, 하드웨어 버전이 7보다 낮거나, 독립 디스크가 있거나, 원본이 읽기 전용 라이선스로 표시됐다
- **THEN** 차례로 `vmware_ft`, `vmware_template`, `vmware_hw_version`, `vmware_independent_disk`, `vmware_restricted`로 막고, 차가운 이전은 이
  까닭으로 막지 않는다

#### Scenario: 켜진 VM의 차가운 이전

- **WHEN** 차가운 계획의 원본이 꺼져 있지 않다
- **THEN** `vmware_powered_on`으로 막는다

#### Scenario: Tools가 돌지 않는다

- **GIVEN** 따뜻한 계획의 `cutover.shutdown`이 `guest`다
- **WHEN** 원본의 VMware Tools가 돌지 않는다
- **THEN** `vmware_no_tools` 경고이고 막지 않는다

### Requirement: 게스트가 켜지지 않을 수 있는 사정은 경고로만 알린다

API는 옮긴 게스트가 켜지지 않거나 네트워크가 끊길 수 있는 사정을 `at`이 `guest`인 경고로만 알리고 막지 않아야 한다(SHALL).

#### Scenario: RHEL 계열

- **GIVEN** 게스트가 RHEL·CentOS·Oracle Linux·Rocky·Alma이고 디스크가 `virtio-blk`가 된다
- **WHEN** 미리 확인한다
- **THEN** `guest_initramfs` 경고다

#### Scenario: NIC 모델이 바뀐다

- **GIVEN** Tools가 알린 IP가 있다
- **WHEN** NIC가 `vmxnet3`에서 `virtio`로 바뀐다
- **THEN** `guest_nic_renamed` 경고다

#### Scenario: 드라이버 ISO가 없는 Windows

- **WHEN** Windows 원본이고 `driver_iso`가 없다
- **THEN** `guest_drivers` 경고다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 네트워크는 덮어쓰기, 규칙, 같은 이름 차례로 잇는다 | `crates/orbivisor-api/src/vmware_migrations/plan.rs::map_vm` `crates/orbivisor-api/src/vmware_migrations.rs::visible_networks` | `crates/orbivisor-api/src/vmware_migrations/plan.rs::maps_disks_to_pools_per_datastore_and_networks_by_rule_then_name` `crates/orbivisor-api/src/vmware_migrations/plan.rs::unmapped_networks_and_datastores_are_blocked_per_slot` | 시험 |
| 디스크마다 볼륨 하나를 정한 풀에 둔다 | `crates/orbivisor-api/src/vmware_migrations/plan.rs::disk_volumes` `crates/orbivisor-api/src/vmware_migrations/plan.rs::volume_name` | `crates/orbivisor-api/src/vmware_migrations/plan.rs::maps_disks_to_pools_per_datastore_and_networks_by_rule_then_name` `crates/orbivisor-api/src/vmware_migrations/plan.rs::unmapped_networks_and_datastores_are_blocked_per_slot` | 시험 |
| 하드웨어는 덮어쓰기, 규칙, 제안 차례로 정한다 | `crates/orbivisor-api/src/vmware_migrations/plan.rs::map_vm` | `crates/orbivisor-api/src/vmware_migrations/plan.rs::overrides_win_over_rules_and_rules_over_the_proposal` `crates/orbivisor-api/src/vmware_migrations/plan.rs::windows_gets_the_driver_iso_and_sata` | 시험 |
| 대상 폴더는 덮어쓰기가 폴더 규칙보다 앞선다 | `crates/orbivisor-api/src/vmware_migrations/plan.rs::target_folder` `crates/orbivisor-api/src/vmware_migrations/plan.rs::mirror_path` `crates/orbivisor-api/src/vmware_migrations.rs::check_item` | `crates/orbivisor-api/src/vmware_migrations/plan.rs::folders_follow_overrides_then_rules_and_mirror_strips_the_datacenter` | 시험 |
| 여러 VM이 함께 쓰는 디스크는 조건이 맞을 때만 공유 볼륨이 된다 | `crates/orbivisor-api/src/vmware_migrations/plan.rs::disk_volumes` `crates/orbivisor-api/src/vmware_migrations/plan.rs::source_problems` `crates/orbivisor-api/src/vmware_migrations.rs::check_item` | `crates/orbivisor-api/src/vmware_migrations/plan.rs::multi_writer_disks_map_to_a_shared_raw_volume_in_a_shared_pool` `crates/orbivisor-api/src/vmware_migrations/plan.rs::multi_writer_disks_are_cold_only_and_within_the_plan` | 시험 (실기 미확인) |
| 미리 확인은 쓰지 않고 VM마다 판정한다 | `crates/orbivisor-api/src/vmware_migrations.rs::preflight_migration` `crates/orbivisor-api/src/vmware_migrations.rs::check_item` `crates/orbivisor-api/src/vmware_migrations.rs::level_of` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` `crates/orbivisor-api/src/vmware_migrations.rs::levels_follow_the_worst_problem` | 시험 |
| 미리 확인은 볼 수 없는 객체를 드러내지 않는다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/vmware_migrations.rs::check_item` | `crates/orbivisor-api/tests/vmware_api.rs::permissions_and_hidden_objects` | 시험 |
| 원본 쪽 막음은 이전 방식을 따른다 | `crates/orbivisor-api/src/vmware_migrations/plan.rs::source_problems` | `crates/orbivisor-api/src/vmware_migrations/plan.rs::source_checks_follow_the_mode` | 시험 (실기 미확인) |
| 게스트가 켜지지 않을 수 있는 사정은 경고로만 알린다 | `crates/orbivisor-api/src/vmware_migrations/plan.rs::guest_hints` | `crates/orbivisor-api/src/vmware_migrations/plan.rs::guest_hints_warn_about_initramfs_and_renamed_nics` `crates/orbivisor-api/src/vmware_migrations/plan.rs::windows_gets_the_driver_iso_and_sata` | 시험 (실기 미확인) |

## 확인 메모

- **계보**:
  - 계획 72(설계 `docs/superpowers/specs/2026-11-25-vmware2-design.md` §8.4·§8.5)가 매핑과 미리 확인을 만들었다. 계획 121이 multi-writer 디스크의 막음을 조건부로 바꾸었다.
  - 이 스펙은 `vmware-migration`에서 나눴다.
- **실기 미확인의 까닭**: `docs/guide/backup.md`의 "vCenter 일괄 이전과 따뜻한 이전" 절("실제 vCenter에서 손으로 확인하기"와 "한계")이 실제 vCenter·ESXi·VDDK에서 시험하지 않았고
  실제 게스트 부팅도 확인하지 못했다고 적었다. 원본의 사정을 읽어 판정하는 세 요구사항(공유 디스크, 원본 쪽 막음, 게스트의 켜짐)에만 붙였다. 우리 쪽 검사와 매핑에는 붙이지 않았다.
- **문서와 코드의 차이**:
  - 설계 §8.5 — multi-writer 디스크는 막는다 — 계획 121 뒤로 차가운 이전은 조건이 맞으면 받는다. `crates/orbivisor-api/src/vmware_migrations/plan.rs::source_problems`
  - 설계 §8.5 — NIC 16개 초과와 다른 계획에 든 VM을 미리 확인의 원본 쪽 막음으로 든다 — 원본 쪽 막음에 둘 다 없다. NIC 수는 만들 VM의 값 검사가 보고, 다른 계획의 VM은 만들거나 더할 때
    409로 거절한다. `crates/orbivisor-api/src/vmware_migrations/plan.rs::source_problems`, `crates/orbivisor-api/src/vmware_migrations.rs::in_migration`
  - 설계 §8.4 — `mirror`의 폴더는 시작할 때 만든다 — 전환이 VM을 만들 때 만든다. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target`
  - 안내서 "한계" — 따뜻한 이전이 받지 않는 것으로 사용자 스냅샷과 RDM을 들고 차가운 이전은 꺼진 VM의 일부만 받는다고만 한다 — 이 둘은 차가운 이전도 막는데 어느 것인지 적혀 있지 않다.
    `crates/orbivisor-api/src/vmware_migrations/plan.rs::source_problems`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 하드웨어는 덮어쓰기, 규칙, 제안 차례로 정한다: "NIC의 주소를 준다"의 둘째 NIC.
  - 대상 폴더는 덮어쓰기가 폴더 규칙보다 앞선다: `folder_created` 경고.
  - 여러 VM이 함께 쓰는 디스크는 조건이 맞을 때만 공유 볼륨이 된다: "공유 디스크를 모르는 노드".
  - 미리 확인은 쓰지 않고 VM마다 판정한다: 계획에 없는 이름의 400, "원본에서 사라진 VM", "시작한 계획의 기다리는 VM", "노드를 정했다", "감사".
  - 미리 확인은 볼 수 없는 객체를 드러내지 않는다: "대상 폴더에 만들 수 없다", "대상 이름도 겹친다".
  - 원본 쪽 막음은 이전 방식을 따른다: `vmware_no_disks`, `vmware_too_many_disks`, `vmware_disk_backing`.
- **다루지 않는 것**:
  - 두 쪽의 규칙이 섞여 `vmware-migration`에 둔 요구사항 — "모든 노드가 기능을 알릴 때만 계획을 앞으로 움직인다"(기능 `vmware-migrate`를 모르는 노드가 있을 때의 미리 확인), "CLI의 계획 명령은 같은 API를
    쓰고 막힌 확인을 실패로 끝낸다"(`vmware migration preflight`의 표와 끝 코드), "웹 작성기는 초안 하나를 고치며 막힌 VM을 빼고 시작한다"(매핑 칸과 초안의 미리 확인), "시작과 이어 가기는 초안 항목을 다시 확인해
    받아들인다"(확인한 결과를 항목에 적는 것)
  - 미리 확인을 부르는 루트의 권한과 규칙이 가리키는 폴더의 권한, 매핑 값의 기본값과 범위, 대상 이름 짓기, 계획의 만들기·바꾸기·시작·취소, 멈춘 사이 바꾼 규칙이 쓰이는 때 — `vmware-migration`
  - 동기화 회차와 원본 스냅샷·CBT — `vmware-sync`. 전환 때 VM 만들기와 IP 예약(`reserve_ips`)·폴더 만들기 — `vmware-cutover`
  - 원본 연결·지문·인벤토리 캐시와 원본 오류의 코드 — `vmware-sources`. 게스트 OS에서 고르는 제안의 규칙 — `vm-import`
  - 만들기 검사의 내용 — `vm-create-check`. 공유 볼륨 — `shared-disks`
  - 대장에 있어 적지 않은 것 — `D-641`·`Q-771`(폴더 따라 만들기의 폴더), `Q-1115`(지우기와 겹쳐 원본 연결이 없는 계획 — 시작·미리 확인·VM 더하기가 409 `source_missing`이 되는 까닭).
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 멈춘 사이 규칙의 노드를 바꾸면 볼륨이 없는 노드에 VM을 만들 수 있다. 조건 — 볼륨이 노드의 로컬 풀에 있고 규칙 `node`를 다른 노드로 바꿨다. 결과 — 전환이 항목의 노드보다 규칙의 노드를
    앞세우고 그 노드가 볼륨에 닿는지 보지 않는다. 까닭 — 미리 확인은 거꾸로 항목의 노드를 앞세운다. 그 뒤의 실패 모양은 확인하지 못했다. 확신 중간. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target`
  - 의문: 만들기와 바꾸기는 규칙의 풀·네트워크·노드·ISO가 있는지 보지 않는다. 결과 — 새 VM은 미리 확인에서, 이미 받아들인 VM은 다음 회차나 전환에서 드러난다. 미리 확인은 VM마다 따로 보아 한 계획의 VM이
    함께 쓸 풀의 여유와 할당량은 더하지 않는다. 확신 높음. `crates/orbivisor-api/src/vmware_migrations.rs::preflight_items`
  - 의문: 복사를 시작한 VM을 미리 확인하면 자기 볼륨과 이름이 겹친다. 결과 — `disks.N`의 `name_taken`으로 `blocked`가 되어 도는 계획의 `vmware migration preflight`는 문제가 없어도 실패로 끝난다.
    확신 높음. `crates/orbivisor-api/src/vm_checks.rs::check_planned_in`
  - 의문: 이름이 같고 managed object id가 다른 원본 네트워크 둘은 매핑에서 하나로 합쳐진다. 결과 — 규칙을 id로 따로 주어도 두 NIC가 뒤의 것이 정한 네트워크에 붙을 수 있다. 확신 낮음. `crates/orbivisor-api/src/vmware_migrations/plan.rs::map_vm`
