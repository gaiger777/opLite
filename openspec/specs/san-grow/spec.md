# san-grow

> 기준 main `a4202cbb` (2026-12-30) · 도메인 storage · 계보 계획 189 · 안내서 `docs/guide/storage.md#공유-lvm-풀의-용량-늘리기계획-189-기능-fc-san`

## Purpose

관리자는 배열에서 키운 LUN의 남은 공간을 쓰거나 새 LUN을 더해 공유 LVM 풀의 용량을 늘린다. iSCSI·NVMe/TCP·FC 모두 대상이며, 실행 노드가 다른 노드와 크기를 대조한 뒤 볼륨 그룹(VG)을 변경한다.

## Requirements

### Requirement: 공유 VG 변경에는 루트 권한과 클러스터 기능이 필요하다

API는 `POST /san/volume-groups/{pool}/grow`와 `POST /san/volume-groups/{pool}/luns`에 루트 `cluster.admin`과 모든 노드의 `fc-san`을 요구해야 한다(SHALL).

#### Scenario: 풀 설정 권한만 있다

- **WHEN** 루트 관리자 권한 없이 풀 `san`을 늘린다
- **THEN** 403 `forbidden`이다

#### Scenario: 옛 노드가 남았다

- **WHEN** 관리자가 `fc-san`을 알리지 않은 노드가 있는 상태에서 VG 늘리기나 LUN 추가를 요청한다
- **THEN** 409 `cluster_upgrading`이고 Task를 만들지 않는다
- **AND** Task 생성 시점에도 기능을 다시 검사한다

### Requirement: 공유 LVM 풀과 유효한 WWID만 받는다

API는 공유 LVM 이외의 풀이나 추가할 LUN의 빈 WWID와 정리하면 달라지는 WWID를 400으로 거절해야 한다(SHALL).

#### Scenario: 잘못된 대상과 빈 이름

- **WHEN** 디렉터리 풀 `d`를 늘리거나 공유 LVM 풀 `p`에 `{"wwid":""}`를 보낸다
- **THEN** 각각 400이다

#### Scenario: 검색 결과와 다른 이름

- **WHEN** 앞뒤 공백이나 제어 문자가 있거나 128자를 넘는 WWID를 보낸다
- **THEN** 400이고 `give the wwid that the scan reported`라는 설명을 준다

### Requirement: 준비된 노드 하나에 풀을 대상으로 한 Task를 만든다

API는 풀 사용이 허용된 온라인 일반 노드 중 같은 풀 id에 `ready=true`와 `shared_vg`를 알린 노드 하나를 골라 202로 Task를 돌려줘야 한다(SHALL).

#### Scenario: 빈 LUN 추가

- **WHEN** 다른 노드 `b`에만 풀이 준비되었을 때 `{"wwid":"naa.1"}`로 추가를 요청한다
- **THEN** `spec.target`은 풀 id, `spec.node`는 `b`의 id, `spec.op.kind`는 `san-volume-group-extend`이며 `spec.op.wwid`는 `naa.1`이다
- **AND** 감사 설명은 `san add lun naa.1 to p`다

#### Scenario: 배열에서 늘린 용량 반영

- **WHEN** 여러 후보가 있는 풀 `p`에 늘리기를 요청한다
- **THEN** 요청을 처리한 노드가 후보면 그 노드를, 아니면 id가 가장 작은 후보를 고른다
- **AND** `spec.op.kind`는 `san-volume-group-grow`이고 감사 설명은 `san grow p`다

#### Scenario: 준비된 노드가 없다

- **WHEN** 위트니스와 오프라인 노드를 빼면 준비된 후보가 없다
- **THEN** 409 `pool_not_ready`다

### Requirement: 진행 중인 풀 변경과 LUN 중복을 검사한다

API는 요청 처리 노드에서 VG 변경 요청을 차례로 검사하고 같은 풀의 미완료 확장이나 추가할 WWID를 사용 중인 생성·추가 작업을 찾으면 409 `san_busy`로 거절해야 한다(SHALL).

#### Scenario: 같은 VG를 만들고 있다

- **WHEN** 다른 WWID라도 동일한 VG 이름으로 생성 작업이 진행 중이다
- **THEN** 새 LUN 추가 접수를 409 `san_busy`로 거부한다

#### Scenario: 이미 추가 중인 LUN

- **WHEN** 풀 `p`에 `naa.1`을 더하는 중 `p`를 늘리거나 `naa.1`로 새 VG를 만든다
- **THEN** 두 요청 모두 `san_busy`다

#### Scenario: Task가 만들어진 뒤의 충돌

- **WHEN** 실행 직전에 본인 이외의 미완료 VG 생성이 같은 WWID 또는 VG 이름을 쓰거나 다른 추가가 같은 WWID를 쓴다
- **THEN** LUN 추가 실행기는 `another task uses this LUN`을 알리며 중지한다

### Requirement: 실행할 때 풀과 VG를 다시 찾는다

실행기는 Task 대상 풀의 현재 이름과 id에 맞는 준비 상태에서 VG UUID를 다시 얻고 LUN 추가가 이미 반영됐으면 성공으로 끝내야 한다(SHALL).

#### Scenario: 재시작 뒤 소속 조회에 실패한다

- **WHEN** `in_vg`가 오류를 돌려준다
- **THEN** 이미 반영된 것으로 보지 않고 `Offer` 검사를 계속한다

#### Scenario: 대상이 달라졌다

- **WHEN** Task 실행 전에 풀이 삭제되거나 실행 노드에서 준비 상태나 `shared_vg`가 사라졌다
- **THEN** 각각 `the storage pool is gone` 또는 `the storage pool is not ready on this node`로 실패한다

#### Scenario: 같은 LUN 추가를 다시 처리한다

- **WHEN** 중복 작업 검사 뒤 `naa.1`의 내용이 이미 같은 UUID의 공유 VG다
- **THEN** 다른 노드에 새 LUN 검사를 보내거나 `vgextend`를 다시 부르지 않는다
- **AND** 두 확장 Task는 실행기 공통 시간 제한을 적용하지 않는다

### Requirement: 작업에 따라 크기를 물을 노드를 정한다

실행기는 자신과 함께 풀 사용이 허용된 온라인 일반 노드에 크기 확인을 병렬로 요청하되 LUN 추가는 풀이 준비된 상대 노드로 한정해야 한다(SHALL).

#### Scenario: 풀이 준비되지 않은 노드도 크기를 묻는다

- **WHEN** 허용된 노드 `a`·`b`가 온라인이고 `b`만 준비되지 않았다
- **THEN** `Resize`는 `b`에도 보내고 `Offer`는 `b`에 보내지 않는다
- **AND** 오프라인 노드와 위트니스는 두 요청에서 모두 뺀다

#### Scenario: 다른 노드에 닿지 않는다

- **WHEN** 대상 노드 `b`의 RPC가 실패한다
- **THEN** `node b:`로 시작하는 오류로 중단하고 VG 변경 명령을 실행하지 않는다
- **AND** RPC에 넘기는 한도는 300초다

### Requirement: 같은 WWID는 모든 응답에서 크기가 같아야 한다

실행기는 응답에 실행 노드가 모르는 WWID나 바이트 수가 다른 LUN이 있거나 준비된 상대 노드가 실행 노드의 LUN을 빠뜨리면 중단해야 한다(SHALL).

#### Scenario: 예전 크기가 남았다

- **WHEN** 실행 노드는 `naa.1`을 200바이트로 보고 `b`는 100바이트로 본다
- **THEN** `node b sees LUN naa.1 with 100`으로 시작하는 오류다

#### Scenario: 두 목록이 다르다

- **WHEN** 준비된 `b`만 `naa.2`를 빠뜨리거나 `b`에만 `naa.3`이 있다
- **THEN** 각각 `cannot read LUN naa.2` 또는 `visible on node b but not here`를 알린다
- **AND** 준비되지 않은 `b`가 빈 목록을 반환하면 비교를 통과한다

### Requirement: 원본으로 확인한 공유 VG의 장치 크기를 잰다

노드는 다시 검색한 VG의 물리 볼륨(PV)에서 식별 가능한 복제본을 제외하고 사용하는 장치의 바이트 수를 다시 재야 한다(SHALL).

#### Scenario: 같은 PV UUID로 두 LUN이 보인다

- **WHEN** `naa.aa`와 `naa.bb`의 PV UUID가 같고 LVM 장치 파일의 해당 식별자가 `mpath-3aa`다
- **THEN** `naa.aa`만 잰다
- **AND** 장치 파일에서 유효한 식별자를 찾지 못하고 두 WWID가 보이면 복제본 오류로 중단한다

#### Scenario: 다중 경로 장치를 늘린다

- **WHEN** 이 VG의 장치가 `/dev/mapper/mpatha`다
- **THEN** `multipathd resize map mpatha`를 시도한 뒤 `blockdev --getsize64`로 장치 크기를 얻는다
- **AND** 한 LUN의 크기 조회가 실패해도 나머지를 조회한 뒤 오류를 돌려준다

### Requirement: 할당 단위만큼 늘어나는 PV만 변경한다

실행 노드는 `lvmlockd`를 확인하고 모든 대상의 다중 경로 묶음·VG UUID·크기를 재검사한 뒤 장치 크기에서 `pe_start + pv_size`를 뺀 양이 VG 할당 단위 이상인 PV에만 `pvresize`를 실행해야 한다(SHALL).

#### Scenario: 크기 조회와 실제 쓰기의 요구 조건이 다르다

- **WHEN** `wdmd`와 `sanlock`은 없고 `lvmlockd`만 작동한다
- **THEN** 확장은 가능하다. `lvmlockd`까지 빠진 경우 조회가 성공해도 실제 쓰기는 실패한다

#### Scenario: 할당 단위 미만의 나머지

- **WHEN** 장치가 200 MiB이고 시작 위치와 PV 크기의 합이 101 MiB, 할당 단위가 4 MiB다
- **THEN** 늘어날 양은 96 MiB이고 `pvresize /dev/mapper/mpatha`를 한 번 부른다

#### Scenario: 늘어난 공간이 없다

- **WHEN** 같은 PV의 장치 크기가 101 MiB 또는 50 MiB이고 다른 후보가 없다
- **THEN** `pvresize`를 부르지 않는다
- **AND** 증가량이 0이면 Task는 `no LUN of this volume group has grown`을 알리며 실패한다

#### Scenario: 검사 뒤 대상이 바뀌었다

- **WHEN** VG UUID나 크기가 달라졌거나 한 LUN의 여러 장치가 다중 경로로 묶이지 않았다
- **THEN** `changed in the meantime` 또는 `did not combine` 오류가 나며 다른 PV에도 `pvresize`를 실행하지 않는다

### Requirement: 접속 정보를 둔 풀에는 그 타깃의 LUN만 더한다

노드는 풀에 iSCSI 타깃 또는 NVMe NQN이 있으면 그 타깃에서 보이는 장치를 요구하고 iSCSI 세션이 여러 개면 일치하는 장치가 두 개 이상이어야 추가를 허용해야 한다(SHALL).

#### Scenario: 다른 타깃

- **WHEN** `iqn.a`에서만 보이는 LUN을 `iqn.b` 풀에 더하려 한다
- **THEN** `is not on iqn.b`로 거절한다
- **AND** `uuid.cc`가 지정한 `nqn.x:y`에서 보이면 타깃 검사를 통과한다

#### Scenario: 포털 일부에만 보인다

- **WHEN** 세션이 2개인 `iqn.a`에서 LUN의 해당 장치가 하나다
- **THEN** `has one path`로 거절한다

### Requirement: 접속 정보가 없으면 FC 또는 기존 VG가 쓰는 타깃인지 본다

노드는 접속 정보를 두지 않은 풀에는 FC 경로가 하나라도 있거나 같은 VG의 기존 비FC 원본 LUN과 타깃을 공유하는 LUN만 허용해야 한다(SHALL).

#### Scenario: 검색으로 남은 연결

- **WHEN** 기존 FC LUN에는 `iqn.a` 경로도 있고 추가할 LUN은 `iqn.a`에만 있다
- **THEN** `which this pool does not connect to`로 거절한다
- **AND** 새 LUN에도 FC 경로가 있으면 통과한다

#### Scenario: 관리자가 별도로 붙인 타깃

- **WHEN** 같은 VG의 기존 비FC 원본과 새 LUN이 `iqn.a`에서 보인다
- **THEN** 접속 검사를 통과하며 원본 대신 확인된 복제본만 그 타깃에 있으면 통과하지 못한다

### Requirement: 빈 LUN은 장치 등록 후 실행 노드에서 다시 확인한다

노드는 새 LUN이 비었고 접근할 수 있으면 기존 LVM 장치 파일에 등록하고 실행 노드는 VG UUID·빈 상태·크기를 다시 확인한 뒤 `vgextend`를 실행해야 한다(SHALL).

#### Scenario: 장치 파일 유무

- **WHEN** 검사 대상이 `/dev/sdd`이고 `system.devices`가 있다
- **THEN** `lvmdevices --adddev /dev/sdd`를 실행한 뒤 크기를 잰다
- **AND** 장치 파일이 없으면 등록을 생략한다

#### Scenario: 쓰기 직전 검사

- **WHEN** `vgs`로 확인한 UUID가 `u1`로 일치하고 새 LUN이 여전히 비었으며 크기가 같다
- **THEN** `vgextend san /dev/sdd`를 `--yes` 없이 실행한다
- **AND** 다른 UUID나 `xfs` 서명, 달라진 크기면 실행하지 않는다

### Requirement: 실패한 추가 작업의 표지를 조건부로 정리한다

실행 노드는 `vgextend`가 실패하면 `pvremove`를 시도하고 성공했을 때만 앞 1 MiB를 0으로 되돌리려 시도하며 원래의 실패를 보고해야 한다(SHALL).

#### Scenario: 표지를 제거했다

- **WHEN** VG 잠금 오류 뒤 `pvremove /dev/sdd`가 성공한다
- **THEN** `blkdiscard --zeroout --length 1048576 /dev/sdd`를 시도하고 VG 잠금 오류를 돌려준다

#### Scenario: 이미 VG에 속했다

- **WHEN** `pvremove`가 `used by VG`로 실패한다
- **THEN** `blkdiscard`를 실행하지 않는다

### Requirement: CLI는 확장 Task가 끝날 때까지 기다린다

CLI는 `san grow`와 `san add-lun`에서 `--no-wait`가 없으면 반환된 Task를 기다려야 한다(SHALL).

#### Scenario: 배열에서 키운 LUN

- **WHEN** `san grow p`를 실행한다
- **THEN** `POST /san/volume-groups/p/grow`로 `{}`를 보내고 성공하면 `pool p now uses the full size of its LUNs`를 표시한다

#### Scenario: 추가만 요청한다

- **WHEN** `san add-lun p --lun naa.1 --no-wait`를 실행한다
- **THEN** `/san/volume-groups/p/luns`에 `{"wwid":"naa.1"}`를 보내고 Task 시작을 알린다

### Requirement: 웹은 새로 검색한 결과에서 늘릴 공간을 고르게 한다

웹은 `cluster.admin`이 있고 클러스터가 `fc-san`을 지원하면 공유 LVM 설정에서 용량 창을 열 때마다 검색하여 같은 VG의 증가량과 준비된 온라인 사용자 노드 모두에 보이는 빈 LUN을 선택할 수 있게 해야 한다(SHALL).

#### Scenario: 노드마다 보이는 LUN이 다르다

- **WHEN** `POST /san/scan`에 `{}`를 보내 받은 빈 LUN 중 `naa.one`이 준비된 `node-b`에서 보이지 않는다
- **THEN** 그 항목은 선택할 수 없고 `node-b`를 표시한다
- **AND** 검색 중이거나 선택 전이면 제출할 수 없다

#### Scenario: 두 가지 확장 방식

- **WHEN** 같은 VG UUID에 속한 `growable_bytes` 합계가 양수인 항목 또는 모두에 보이는 `naa.both`를 선택한다
- **THEN** 전자는 `grow`, 후자는 `luns`로 `{"wwid":"naa.both"}`를 보내며 각각 Task를 추적한다

#### Scenario: 옛 노드나 빈 결과

- **WHEN** 노드가 `san-connect`만 지원한다
- **THEN** 확장 단추가 없다
- **AND** 모두 지원하지만 검색 결과에 후보가 없으면 후보 없음과 노드별 오류를 표시한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 공유 VG 변경에는 루트 권한과 클러스터 기능이 필요하다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/san.rs::grow_volume_group` `crates/orbivisor-api/src/san.rs::add_lun` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::needs_fc_san` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade` | 시험 |
| 공유 LVM 풀과 유효한 WWID만 받는다 | `crates/orbivisor-api/src/san.rs::start_vg_change` `crates/orbivisor-api/src/san.rs::shared_vg` `crates/orbivisor-api/src/san.rs::check_wwid` `crates/orbivisor-api/src/san.rs::add_lun` `crates/orbivisor-types/src/san.rs::clean_text` | `crates/orbivisor-api/tests/san.rs::a_pool_grows_where_it_is_ready_and_once_at_a_time` | 시험 |
| 준비된 노드 하나에 풀을 대상으로 한 Task를 만든다 | `crates/orbivisor-api/src/san.rs::start_vg_change` `crates/orbivisor-types/src/storage.rs::pool_usable_on` `crates/orbivisor-types/src/storage.rs::pool_state_on` `crates/orbivisor-api/src/san.rs::grow_volume_group` `crates/orbivisor-api/src/san.rs::add_lun` | `crates/orbivisor-api/tests/san.rs::a_pool_grows_where_it_is_ready_and_once_at_a_time` | 시험 |
| 진행 중인 풀 변경과 LUN 중복을 검사한다 | `crates/orbivisor-api/src/san.rs::start_vg_change` `crates/orbivisor-api/src/san.rs::creating_vg` `crates/orbivisor-api/src/san.rs::create_volume_group` `crates/orbivisor-api/src/tasks/san.rs::extend_vg` `crates/orbivisor-api/src/tasks/san.rs::create_vg` | `crates/orbivisor-api/tests/san.rs::a_pool_grows_where_it_is_ready_and_once_at_a_time` | 시험 |
| 실행할 때 풀과 VG를 다시 찾는다 | `crates/orbivisor-api/src/tasks/san.rs::target_vg` `crates/orbivisor-api/src/tasks/san.rs::grow_vg` `crates/orbivisor-api/src/tasks/san.rs::extend_vg` `crates/orbivisor-driver/src/luns.rs::in_vg` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks.rs::perform` | — | 코드 |
| 작업에 따라 크기를 물을 노드를 정한다 | `crates/orbivisor-api/src/tasks/san.rs::ask_nodes` `crates/orbivisor-api/src/tasks/san.rs::grow_vg` `crates/orbivisor-api/src/tasks/san.rs::extend_vg` `crates/orbivisor-api/src/san.rs::SCAN_TIMEOUT` `crates/orbivisor-peer/src/client.rs::san_vg_step` `crates/orbivisor-types/src/storage.rs::pool_listed_on` | — | 코드 |
| 같은 WWID는 모든 응답에서 크기가 같아야 한다 | `crates/orbivisor-api/src/tasks/san.rs::same_sizes` `crates/orbivisor-api/src/tasks/san.rs::grow_vg` `crates/orbivisor-api/src/tasks/san.rs::extend_vg` | `crates/orbivisor-api/src/tasks/san.rs::a_node_with_the_old_size_stops_the_growth` | 시험 |
| 원본으로 확인한 공유 VG의 장치 크기를 잰다 | `crates/orbivisor-driver/src/luns.rs::vg_step` `crates/orbivisor-driver/src/luns.rs::vg_luns` `crates/orbivisor-driver/src/luns.rs::check_original` `crates/orbivisor-driver/src/luns.rs::known_ids` `crates/orbivisor-driver/src/luns.rs::measure` | `crates/orbivisor-driver/src/luns.rs::a_copy_of_a_lun_is_not_taken_for_it` `crates/orbivisor-driver/src/luns.rs::a_pv_only_ever_grows` `crates/orbivisor-driver/src/luns.rs::the_known_vg_is_imported` | 시험 (실기 미확인) |
| 할당 단위만큼 늘어나는 PV만 변경한다 | `crates/orbivisor-driver/src/luns.rs::growable` `crates/orbivisor-driver/src/luns.rs::read_content` `crates/orbivisor-driver/src/luns.rs::grow_vg` `crates/orbivisor-api/src/tasks/san.rs::grow_vg` | `crates/orbivisor-driver/src/luns.rs::a_pv_only_ever_grows` `crates/orbivisor-driver/src/luns.rs::nothing_grows_while_a_lun_has_loose_paths` `crates/orbivisor-driver/src/luns.rs::only_the_daemons_in_use_are_needed` | 시험 (실기 미확인) |
| 접속 정보를 둔 풀에는 그 타깃의 LUN만 더한다 | `crates/orbivisor-api/src/tasks/san.rs::extend_vg` `crates/orbivisor-driver/src/luns.rs::vg_step` `crates/orbivisor-driver/src/luns.rs::check_target` `crates/orbivisor-driver/src/luns.rs::san_target` | `crates/orbivisor-driver/src/luns.rs::a_lun_must_be_on_the_target_of_the_pool` | 시험 (실기 미확인) |
| 접속 정보가 없으면 FC 또는 기존 VG가 쓰는 타깃인지 본다 | `crates/orbivisor-driver/src/luns.rs::check_reachable` `crates/orbivisor-driver/src/luns.rs::on_fc` `crates/orbivisor-driver/src/luns.rs::vg_luns` | `crates/orbivisor-driver/src/luns.rs::a_pool_without_a_connection_takes_no_lun_that_would_disappear` `crates/orbivisor-driver/src/luns.rs::an_fc_pool_takes_every_fc_lun_and_no_other` | 시험 (실기 미확인) |
| 빈 LUN은 장치 등록 후 실행 노드에서 다시 확인한다 | `crates/orbivisor-driver/src/luns.rs::vg_step` `crates/orbivisor-driver/src/luns.rs::empty_lun` `crates/orbivisor-driver/src/luns.rs::register` `crates/orbivisor-driver/src/luns.rs::measure` `crates/orbivisor-driver/src/luns.rs::extend_vg` | `crates/orbivisor-driver/src/luns.rs::only_an_empty_lun_joins_a_vg` | 시험 (실기 미확인) |
| 실패한 추가 작업의 표지를 조건부로 정리한다 | `crates/orbivisor-driver/src/luns.rs::claim` `crates/orbivisor-driver/src/luns.rs::extend_vg` `crates/orbivisor-driver/src/luns.rs::change` | `crates/orbivisor-driver/src/luns.rs::a_failed_extension_leaves_the_lun_empty` | 시험 (실기 미확인) |
| CLI는 확장 Task가 끝날 때까지 기다린다 | `crates/orbivisorctl/src/san.rs::san` | — | 코드 |
| 웹은 새로 검색한 결과에서 늘릴 공간을 고르게 한다 | `web/src/storage/SanParts.tsx::CapacityRow` `web/src/storage/SanGrowDialog.tsx::SanGrowDialog` | `web/src/storage/fc.test.tsx` | 시험 |

## 확인 메모

- **계보** — `docs/superpowers/specs/2026-12-29-plan189-fc-san-design.md` §5–§7이 공유 VG의 PV 확장과 빈 LUN 추가를 도입했다. 안내서는 `docs/guide/storage.md`의 공유 LVM 풀의 용량 늘리기 절이다.
- **문서와 코드의 차이** — 설계 §5는 모든 노드에 보이는 LUN을 추가하고 다른 노드가 풀 준비 때 등록한다고 적었다. 현재 구현은 허용된 온라인 준비 노드에 추가 전에 등록을 요청하며 남은 노드는 풀 확인 때 따라잡는다(`D-1458`).
- **시험이 없는 시나리오** — 루트 권한, LUN 추가와 Task 생성 시점의 기능 검사는 코드로 확인했다. 롤링 업그레이드 시험은 `fc_san_is_new`이고 옛 노드가 남아 있을 때 늘리기 요청의 409만 단언한다. 128자와 정리 검사, 실행 노드 우선순위, 늘리기의 202·감사 글, 추가 실행 직전 충돌, 증가량 0일 때 Task 실패 문구, `vgextend` 직전 크기 변화, 웹의 권한·검색 중 제출 제한과 Task 추적은 코드로 확인했다.
- **실기 확인** — 실제 FC HBA·스위치·배열은 미확인(`U-170`). 장치 시험은 모의 명령과 임시 파일을 쓴다.
- **다루지 않는 것** — 검색과 빈 LUN 판정은 `san-connect`, FC 검색과 경로는 `san-fc`, 빠진 PV와 이전 크기의 복구는 `shared-lvm`, Task 공통 처리와 재시작은 `tasks`다.
- **남은 의문**
  - `Q-2002` 결함 의심 — 같은 풀의 변경 여부를 조회하고 Task를 만드는 동안 `VG_REQUESTS`는 요청 처리 노드 안에서만 배타적이다. 다른 노드에서 서로 다른 WWID 추가나 늘리기가 동시에 접수되면 실행 시 같은 풀의 다른 변경을 재검사하지 않는다. 안내서의 `san_busy` 보장이 노드를 넘어서는지 의문이다. `crates/orbivisor-api/src/san.rs::start_vg_change`, `crates/orbivisor-api/src/tasks/san.rs::grow_vg`, `crates/orbivisor-api/src/tasks/san.rs::extend_vg`. 같은 프로세스에서는 202와 409가 한 건씩 나왔다. 프로세스 간 동시 접수는 미확인이다.
  - `Q-2003` 의문 — 여러 장치에 `pvresize`를 순서대로 실행하다 나중 명령이 실패하면 앞의 증가분을 되돌리지 않는다. 이 경우 Task 실패 뒤 각 노드의 용량이 언제 일치하는지 확인하지 못했다. `crates/orbivisor-driver/src/luns.rs::grow_vg`. 모의 명령 실행기에서 두 번째부터 오류를 반환하자 후속 명령은 없었다.
  - `Q-1962` — 서명이 없는 큰 LUN에서 검사 구간 밖의 데이터는 놓칠 수 있다. VG 생성의 추가 검사는 `vgextend`에 적용되지 않는다. `crates/orbivisor-driver/src/luns.rs::empty_lun`, `crates/orbivisor-driver/src/luns.rs::extend_vg`.

- **추가 대조** — VG 이름이 같은 동시 생성과 재시작 뒤 조회 오류는 코드의 분기를 확인했다.
- **후속 시험** — [`Q-2002~Q-2003` 검증 결과](../../reviews/73ce2e6f/README.md#q-2002) · `73ce2e6f`.
