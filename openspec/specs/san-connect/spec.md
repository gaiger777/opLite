# san-connect

> 기준 main `439f0bb0` (2026-12-31) · 도메인 storage · 계보 계획 181, 189, 199 · 안내서 `docs/guide/storage.md#공유-lvmiscsinvmetcp-풀`

## Purpose

관리자는 노드의 잠금을 준비하고 여러 노드에서 보이는 SAN LUN을 찾아 공유 볼륨 그룹(VG)을 만들거나 기존 VG를 고른다.
공유 LVM 풀에 NVMe/TCP 또는 iSCSI 접속을 적으면 노드가 경로를 관리하고 리더가 일부 경로의 단절을 알린다.

## Requirements

### Requirement: 모든 노드가 SAN 연결 기능을 알아야 한다

API는 `san-connect`를 알리지 않은 노드가 있으면 SAN 준비·훑어보기·VG 만들기와 NVMe/TCP 풀 생성·접속 변경을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 노드 하나가 옛 판이다

- **WHEN** `backend.nvme`를 적어 `POST /storage-pools`를 부르거나 기존 NVMe/TCP 풀의 `nvme_portals`를 바꾼다
- **THEN** 두 요청 모두 409다
- **AND** `POST /san/prepare`, `POST /san/scan`, `POST /san/volume-groups`는 관리자가 불러도 409다

### Requirement: SAN 작업은 루트 관리자에게만 허용한다

API는 루트의 `cluster.admin`이 없으면 노드 잠금 준비, LUN 훑어보기, 공유 VG 만들기와 NVMe 접속 변경을 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 풀 설정 권한만 있다

- **WHEN** 모든 노드가 기능을 아는 클러스터에서 풀의 `storage.config`만 가진 사용자가 `POST /san/scan`에 `{}`를 보내거나 그 풀의 `nvme_auth`를 끈다
- **THEN** 접속 정보 없이 훑어볼 때도, 인증을 끌 때도 403이다

### Requirement: 노드 잠금 준비는 한 번에 한 노드만 받는다

API는 온라인이고 위트니스가 아닌 노드에 미완료 Task가 없고 클러스터 전체에 진행 중인 업그레이드나 노드 중단 작업이 없을 때만 잠금 준비를 받아야 한다(SHALL).

#### Scenario: 시작을 기다리는 예약 업그레이드

- **WHEN** 클러스터 업그레이드가 `scheduled` 상태로만 남아 있다
- **THEN** 예약만으로는 `upgrade_running`을 돌려주지 않는다. 대상 노드의 미완료 작업과 투표 구성원 조건은 계속 확인한다. 다른 노드에서 `node-os-patch`만 진행 중인 경우는 `san_busy`의 별도 작업 목록에 포함되지 않는다

#### Scenario: 준비할 수 없는 노드

- **WHEN** `POST /san/prepare`의 `node`로 위트니스 또는 오프라인 작업 노드를 지정한다
- **THEN** 위트니스는 400 `invalid_request`, 오프라인 작업 노드는 409 `node_offline`이다

#### Scenario: 다른 작업이 끝나지 않았다

- **WHEN** 대상의 노드 비우기 또는 어느 노드에서든 잠금 준비·다시 시작·업그레이드·패키지 설치 Task가 남은 상태에서 잠금 준비를 청한다
- **THEN** 409 `san_busy`다
- **AND** 클러스터 업그레이드가 `scheduled`가 아닌 미완료 상태이면 409 `upgrade_running`이 먼저다

### Requirement: 잠금 준비로 HA와 이중화 VM의 리스를 위태롭게 하지 않는다

API는 대상 노드에 HA가 적용되는 VM이나 이중화의 주·보조 VM이 있거나, 그 노드를 빼면 온라인 투표 노드가 과반수에 못 미치고 다른 노드에 그런 VM이 있으면 잠금 준비를 거절해야 한다(SHALL).

#### Scenario: 같은 노드의 VM과 다른 노드의 VM

- **GIVEN** 투표 노드는 `a` 하나이고 다른 노드 `b`에 HA VM `db`가 있다
- **WHEN** `a`와 `b`의 잠금 준비를 따로 청한다
- **THEN** `a`는 409 `quorum_margin`, `b`는 409 `ha_vms_running`이다
- **AND** HA 위치는 `status.node`가 없으면 `spec.node`로 보고, 이중화는 `status.ft.primary`와 `status.ft.secondary`를 본다

### Requirement: 노드마다 겹치지 않는 잠금 번호를 정한다

API는 노드가 알린 `host_id`, 요청한 값, 1~2000 중 가장 작은 빈 번호 순서로 하나를 고르고 다른 노드의 번호와 겹치지 않을 때만 `san-prepare` Task에 기록해야 한다(SHALL).

#### Scenario: 다른 노드의 실패한 Task에도 번호가 있다

- **GIVEN** 다른 노드가 1을 알렸고 그 노드에서 실패한 준비 Task에 2가 남아 있다
- **WHEN** 아직 번호가 없는 노드의 이름만 보낸다
- **THEN** 202이고 `spec.op`는 `{"kind":"san-prepare","host_id":3}`이다
- **AND** 이 요청 전에 1이나 2를 지정하면 409 `host_id_taken`이고 0이나 2001은 400이다

#### Scenario: 기존 번호가 있다

- **WHEN** `status.san.host_id`가 7인 노드에 9를 요청한다
- **THEN** 409 `host_id_set`이고 요청에서 번호를 생략하면 다른 노드가 쓰지 않는 한 7을 쓴다
- **AND** `status.san.host_id`가 없으면 그 노드의 공유 VG에서 처음 찾은 `host_id`도 기존 번호로 본다

#### Scenario: 기존 번호가 다른 노드와 겹친다

- **GIVEN** 두 노드가 모두 7을 알렸다
- **WHEN** 그중 한 노드에 번호를 생략하거나 7을 지정해 준비를 요청한다
- **THEN** 409 `host_id_taken`이고 다른 번호로 자동 배정하지 않는다
- **AND** 기존 번호도 요청 번호도 없고 빈 번호가 하나도 없을 때도 409 `host_id_taken`이다

### Requirement: 관리자가 지정한 잠금 설정을 보존한다

노드는 잠금 준비 때 기존 `host_id`와 관리자가 이미 켜 둔 `use_lvmlockd` 설정을 보존하고 새로 쓴 설정이 검사에 실패하면 원래 내용으로 돌려야 한다(SHALL).

#### Scenario: 새 설정과 되돌리기

- **WHEN** 잠금 설정이 없는 노드에서 번호 7로 준비한다
- **THEN** 필요한 서비스가 설치됐으면 `lvmlocal.conf`에 `host_id = 7`과 `use_lvmlockd = 1`을 덧붙이고 `lvmconfig --validate`가 실패하면 앞 내용을 복원한다
- **AND** 번호 3이 이미 설정돼 있으면 7을 덧붙이지 않는다

#### Scenario: 관리자가 잠금을 켜 두었다

- **WHEN** 관리자가 `use_lvmlockd = 1`로 설정했고 `lvmlocal.conf`에 Orbivisor가 덧붙인 표시가 없지만 `lvmlockd.service`가 꺼져 있다
- **THEN** 파일을 고치거나 서비스를 켜지 않고 `lvmlockd is not running`을 담은 오류를 돌려준다

#### Scenario: 관리자가 켠 잠금 데몬이 이미 돈다

- **GIVEN** `lvmlocal.conf`에 Orbivisor가 덧붙인 표시가 없고 `use_lvmlockd = 1`이며 `lvmlockd.service`가 돈다
- **WHEN** 실행기가 중단 조건을 통과해 잠금 설정을 확인한다
- **THEN** `sanlock.service`가 꺼져 있거나 `local/host_id`가 1~2000이면 파일·서비스 설정을 바꾸거나 `orbivisord`를 다시 시작하지 않고 성공한다
- **AND** `sanlock.service`가 도는데 유효한 번호가 없으면 `host_id is not set`을 담은 오류로 실패한다

#### Scenario: 필요한 패키지가 없다

- **WHEN** 새 설정을 쓰기 전에 `systemctl cat`으로 `wdmd`·`sanlock`·`lvmlockd` 중 한 서비스의 유닛을 찾지 못한다
- **THEN** 파일을 고치기 전에 실패하고 `lvm2-lockd`와 `sanlock` 설치를 안내한다

#### Scenario: 앞 시도가 설정만 남겼다

- **WHEN** 다시 준비할 때 세 유닛이 있고 앞 시도가 남긴 표시와 `use_lvmlockd = 1`이 있다
- **THEN** 설정을 또 덧붙이지 않고 세 서비스가 부팅 때 켜지도록 `systemctl enable`을 실행한 뒤 각 서비스가 실행 중인지 확인한다

### Requirement: 잠금 데몬을 켜는 동안 노드 데몬을 멈춘다

Task 실행기는 준비에 잠금 데몬 시작이 필요하면 노드 중단 조건을 다시 확인하고 일시 systemd 유닛으로 `orbivisord`를 멈췄다 켜며, 다시 시작한 뒤에는 잠금 설정과 서비스 상태를 검사해야 한다(SHALL).

#### Scenario: 데몬 시작이 늦거나 실패한다

- **WHEN** `san-prepare` 실행 중 중단 조건을 통과해 일시 유닛이 실행된다
- **THEN** `orbivisord` 중지 명령 뒤 `wdmd`·`sanlock`·`lvmlockd` 시작에 60초 한도를 두며 실패해도 `orbivisord` 시작을 시도한다
- **AND** 이어받은 실행기는 세 서비스 중 하나라도 꺼져 있거나 `use_lvmlockd`가 1이 아니면 실패한다

#### Scenario: 요청 뒤 상태가 달라진다

- **WHEN** 실행 전에 다른 노드에 같은 번호가 배정됐거나 설정 도중 HA VM이 이 노드로 왔다
- **THEN** Task가 실패하고 일시 유닛을 시작하지 않는다

### Requirement: 노드는 잠금 준비 상태를 알린다

노드는 LVM 상태를 읽을 수 있으면 `use_lvmlockd`가 1이고 `lvmlockd.service`가 돌 때만 `status.san.locking`을 `true`로 알려야 한다(SHALL).

#### Scenario: 잠금 준비가 빠졌다

- **WHEN** 잠금 설정이 없는 노드가 공유 VG 준비에 실패한다
- **THEN** `locking`은 `false`이고 풀 오류에는 `orbivisorctl san prepare`가 붙는다
- **AND** 노드 상태에 쓸 잠금 정보는 60초 동안 재사용하며, 새로 읽을 때 유효한 번호가 3이면 `host_id`가 3이다

### Requirement: 기존 풀이 쓰는 타깃으로는 새 접속을 시도하지 않는다

API는 훑어보기 접속을 공유 LVM 풀과 같은 규칙으로 검사하고 기존 풀과 iSCSI 타깃 이름 또는 NVMe NQN이 같으면 409 `target_in_use`로 거절해야 한다(SHALL).

#### Scenario: 같은 타깃과 접속 없는 훑어보기

- **WHEN** 이미 등록된 풀에서 쓰는 `nqn.x:y`를 적어 `POST /san/scan`을 부른다
- **THEN** 409이고 노드로 접속 요청을 보내지 않는다
- **AND** `{}`로 보내면 새 접속 없이 이미 보이는 LUN을 찾고, `iscsi`와 `nvme`를 함께 주면 400이다

### Requirement: 감사 설명에 작업 대상과 접속 주소를 적는다

API는 준비와 VG 생성의 Task를 만들기 전에 노드와 작업 대상을, 훑어보기 전에 접속 종류와 대상을 감사 설명에 적고 접속 비밀은 빼야 한다(SHALL).

#### Scenario: 노드 준비와 VG 만들기

- **WHEN** 노드 `a`의 준비 번호로 7을 골랐고 이후 같은 노드에서 `uuid.1`에 `san`을 만드는 요청도 검사를 통과한다
- **THEN** 두 요청의 감사 설명은 각각 `san prepare a host_id=7`과 `san volume group san on uuid.1 from a`다

#### Scenario: 감사에 남는 접속 대상

- **WHEN** 관리자가 아직 풀이 쓰지 않는 `nqn.x:y`와 포털 `san-a`, 인증 정보를 넣어 훑어본다
- **THEN** 감사 설명은 `san scan nvme nqn.x:y san-a`이고 키는 없다
- **AND** iSCSI는 `san scan iscsi` 뒤에 타깃 이름과 주 포털부터 쉼표로 이은 포털 목록을 적고 접속을 생략하면 `san scan`만 적는다

### Requirement: 훑어보기로 붙은 연결은 다음 풀에서 이어 쓴다

API는 훑어보기 접속 비밀을 클러스터에 저장하지 않아야 하며, 노드는 훑어보기 뒤 연결을 끊지 않아야 한다(SHALL).

#### Scenario: 훑어본 타깃으로 풀을 만든다

- **WHEN** 훑어보기로 iSCSI 세션이나 NVMe/TCP 컨트롤러가 생기고 나중에 같은 타깃과 포털로 풀을 만든다
- **THEN** 노드는 남아 있는 세션이나 컨트롤러를 풀 준비에 쓸 수 있다
- **AND** CHAP으로 접속할 때 쓴 자격은 그 노드의 `iscsiadm` 기록에 남는다

#### Scenario: 같은 iSCSI 타깃을 다시 훑어본다

- **GIVEN** 아직 풀이 쓰지 않는 타깃에 CHAP이나 추가 포털을 지정한다
- **WHEN** 노드가 훑어보기의 접속을 시작한다
- **THEN** 접속 전후로 `{data_dir}/iscsi/scan-<타깃 이름의 SHA-256>.applied` 삭제를 시도하며 삭제 실패는 무시한다
- **AND** 적용 지문이 없으면 기존 세션이 있어도 포털마다 정적 기록에 인증 설정을 다시 쓰고 세션 수를 확인한다

### Requirement: 한 노드가 실패해도 다른 노드의 결과를 보인다

API는 `nodes`로 고른 노드(목록이 없거나 비어 있으면 전체)에서 위트니스와 중복을 빼고 병렬로 훑어보며 개별 노드의 실패는 200 응답의 `nodes[].error`에 적어야 한다(SHALL).

#### Scenario: 없는 노드를 고른다

- **WHEN** 접속 검사를 통과했지만 `nodes`에 등록되지 않은 이름이 하나라도 있다
- **THEN** 훑어보기를 시작하기 전에 요청 전체를 404 `not_found`로 거절한다

#### Scenario: 처리기가 없는 노드를 고른다

- **GIVEN** 노드 데몬은 Linux에서만 훑어보기 처리기를 둔다
- **WHEN** 온라인 작업 노드에 로컬 처리기가 없거나 원격 호출이 `Unimplemented`로 끝난다
- **THEN** 그 노드의 오류는 `this node does not scan SAN storage`다

#### Scenario: 일부 노드만 응답한다

- **GIVEN** 노드 `a`만 `uuid.1`을 보고 `b`에는 닿지 않는다
- **WHEN** 두 노드에 NVMe 접속을 지정해 훑어본다
- **THEN** `luns[0].nodes`에는 `a`의 id만 있고 `nodes`에는 이름순으로 `a`의 `initiator`, `b`의 오류와 양쪽의 `locking`이 보인다
- **AND** 오프라인 노드도 `the node is offline`으로 남는다

#### Scenario: 이니시에이터 이름이 같다

- **WHEN** `a`와 `b`가 모두 `nqn.x`를 알리고 `b`는 `refused` 오류도 알린다
- **THEN** 두 노드에 상대와 이름이 같다는 오류가 붙고 `b`의 오류는 `refused`로 시작한다

### Requirement: 노드에서 접속과 LUN 목록을 기다리는 시간을 제한한다

노드는 접속을 최대 60초 기다린 뒤 iSCSI 세션과 FC 호스트·SAN 장치를 다시 읽고 LUN을 찾아야 하며, API는 로컬 훑어보기 전체와 원격 호출 한 번에 각각 300초 한도를 두어야 한다(SHALL).

#### Scenario: 포털이 응답하지 않는다

- **WHEN** 접속이 60초 안에 끝나지 않는다
- **THEN** 접속 작업은 계속 돌고 `some portals do not answer; still connecting`과 함께 이미 보이는 LUN을 돌려줄 수 있다
- **AND** 앞 접속이 끝나기 전 같은 노드에 다시 접속을 지정하면 새 접속을 시작하지 않고 `still connecting from an earlier scan; try again soon`을 붙여 목록 읽기로 넘어간다

#### Scenario: iSCSI 세션이나 LUN을 읽는 데 오래 걸린다

- **WHEN** 노드가 LUN 목록을 읽으려 한다
- **THEN** 접속을 생략하거나 NVMe를 지정해도 먼저 `iscsiadm -m session --rescan`을 최대 20초 기다리며 실패해도 계속한다
- **AND** 목록 읽기는 120초 한도다. 이 한도가 먼저 끝나면 `reading the LUNs takes too long; some do not answer`가 노드 오류가 된다

#### Scenario: API의 대기 시간이 먼저 끝난다

- **WHEN** 로컬 노드의 훑어보기가 300초 안에 끝나지 않는다
- **THEN** 응답은 200이고 그 노드에는 `timed out`을 적으며 그 노드의 LUN과 이니시에이터 이름은 결과에 넣지 않는다
- **AND** 원격 요청은 RPC마다 300초 한도를 둔다. 채널 생성·연결 실패나 대상 id 불일치로 처리되지 않았다고 판정하고 다른 링크를 고르면 한 번 더 보낸다. 시간 초과는 재시도하지 않는다

### Requirement: 같은 LUN은 WWID로 합친다

노드는 로컬 디스크를 제외하고 SAN 장치를 WWID로 묶으며 API는 여러 노드가 같은 WWID를 보고하면 경로 수의 최솟값과 처음 본 비어 있지 않은 내용을 사용해야 한다(SHALL).

#### Scenario: 한 노드에서 경로가 둘이다

- **WHEN** 로컬 SATA·PCIe NVMe 디스크 외에 같은 WWID의 iSCSI 경로 둘과 TCP 컨트롤러 둘이 연결된 NVMe LUN 하나가 있다
- **THEN** iSCSI와 NVMe LUN이 각각 한 줄이고 `paths`는 둘 다 2다
- **AND** 배열에서 읽은 WWID와 제품 이름은 앞뒤 공백과 제어 문자를 빼고 최대 128자로 자른다

#### Scenario: 노드마다 경로 수와 내용이 다르다

- **WHEN** `a`는 `naa.2`를 경로 2개와 `empty`로, `b`는 경로 1개와 `shared_vg`로 보고한다
- **THEN** `paths`는 1, `content.kind`는 `shared_vg`이고 두 노드의 id가 남는다
- **AND** `naa.1`도 있으면 `naa.2`보다 먼저 나온다

#### Scenario: FC 경로와 늘릴 수 있는 공간

- **WHEN** 두 노드가 같은 WWID에 각각 0과 96 MiB의 증가 가능량을 알리고 한 노드만 FC 경로를 알린다
- **THEN** 합친 결과의 `fc`는 참이고 `growable_bytes`는 큰 값인 100663296이다
- **AND** 장치가 여러 개인데 묶이지 않았으면 처음으로 내용 읽기에 성공한 장치를 쓰고 모두 실패하면 `other`로 표시한다

### Requirement: 잠금이 준비된 노드에 겹치지 않는 VG 만들기를 맡긴다

API는 온라인이고 `status.san.locking`이 참인 노드에 사용 중인 VG 이름과 겹치지 않고 같은 WWID의 추가·생성이나 같은 이름의 생성이 진행 중이지 않을 때만 `san-volume-group-create` Task를 만들어야 한다(SHALL).

#### Scenario: 대상과 이름을 검사한다

- **WHEN** `POST /san/volume-groups`에 `node`, `wwid`, `vg`를 보낸다
- **THEN** `vg`가 `a/b`이거나 WWID가 비었거나 앞뒤 공백·제어 문자 제거와 128자 제한을 적용해 WWID가 달라지면 400이다
- **AND** 노드가 오프라인이면 409 `node_offline`, 잠금 미준비면 409 `san_not_prepared`, 공유 LVM이나 LVM-thin 풀이 이미 쓰는 이름이면 409 `vg_in_use`다

#### Scenario: 같은 LUN에 다시 요청한다

- **WHEN** 준비된 노드에서 `uuid.1`에 `san`을 만들고 끝나기 전에 같은 LUN에 `san2`를 요청한다
- **THEN** 처음에는 202이고 `spec.op`는 `{"kind":"san-volume-group-create","wwid":"uuid.1","vg":"san"}`이며 두 번째는 409 `san_busy`다
- **AND** 실행기도 시작 전에 자신을 뺀 미완료 Task에서 같은 WWID나 이름을 다시 검사한다

#### Scenario: 기존 VG에 더하는 중이다

- **WHEN** `naa.1`을 더하는 Task가 끝나기 전에 같은 WWID로 새 VG를 요청한다
- **THEN** 409 `san_busy`다

### Requirement: VG를 만들기 직전에 고른 LUN을 다시 읽는다

노드는 잠금 데몬과 설정을 확인한 뒤 WWID로 장치를 다시 찾아 내용 판정이 `empty`이고 장치가 하나이거나 여러 장치가 다중 경로로 묶였을 때만 공유 VG 생성을 시도해야 한다(SHALL).

#### Scenario: 같은 노드에 다른 LUN도 있다

- **WHEN** `lsblk` 결과와 sysfs에서 SAN 장치의 WWID를 확인한다
- **THEN** 지정한 WWID의 장치만 내용 검사에 넘기고 다른 LUN에는 `blockdev --flushbufs`나 `wipefs`를 실행하지 않는다

#### Scenario: LUN의 내용이 달라졌다

- **WHEN** 고른 장치에서 캐시를 비우고 `wipefs --no-act`로 `xfs` 서명을 읽거나 `LVM2_member` 서명을 읽은 뒤 `pvs`에서 이미 있는 같은 이름의 공유 VG를 찾는다
- **THEN** `vgcreate`를 부르지 않는다
- **AND** 읽기 실패, 장치가 보이지 않음, 서명 없이 앞 1 MiB 안에 있는 자료, 다중 경로 설정을 시도해도 끝내 묶이지 않은 두 디스크도 거절한다

#### Scenario: 서명 없이 뒤쪽에만 자료가 있다

- **WHEN** 2 MiB LUN의 1 MiB 위치에만 0이 아닌 바이트가 있다
- **THEN** 앞 1 MiB와 맨 끝을 포함해 고르게 나눈 256곳을 각 64 KiB씩 검사해 `data without a known signature`로 거절한다
- **AND** 1 TiB LUN의 512 MiB 위치처럼 표본 사이에만 자료가 있어 검색 결과가 `empty`여도 생성 직전에는 앞 1 GiB와 1 MiB를 합친 범위를 모두 확인해 거절한다

#### Scenario: 경로가 아직 묶이지 않았다

- **WHEN** 여러 디스크로 보이는 LUN이 비어 있거나 내용을 읽지 못했다
- **THEN** `multipathd` 준비 뒤 1초 간격으로 최대 30회 장치를 다시 찾고 묶인 장치를 읽을 수 있으면 대기를 끝낸다
- **AND** 관리자의 다른 설정이 있고 서비스가 꺼져 있으면 켜지 않는다

#### Scenario: 다중 경로 장치에 새 VG를 만든다

- **WHEN** 고른 WWID가 `/dev/mapper/mpatha`에 대응하고 검사 결과가 `empty`다
- **THEN** `vgcreate --shared --lock-type sanlock san /dev/mapper/mpatha`처럼 `--yes` 없이 실행하며 명령의 한도는 600초다

#### Scenario: 생성 실패 뒤 LVM 표지만 남았다

- **WHEN** `vgcreate` 실패 뒤 `pvremove`가 성공한다
- **THEN** `blkdiscard --zeroout --length 1074790400`으로 앞서 검사한 범위를 되돌리려 시도하고 원래의 실패를 돌려준다

### Requirement: 다른 노드가 만든 공유 VG는 UUID를 대조해 등록한다

노드는 잠금 시작 때 VG를 찾지 못하면 기존 LVM 장치 파일이 있고 같은 이름의 공유 VG UUID가 하나뿐이며 다른 노드에서 얻은 비교용 UUID와 충돌하지 않을 때만 장치를 등록하고 잠금 시작을 다시 시도해야 한다(SHALL).

#### Scenario: 등록 후보 장치가 이미 사용 중이다

- **WHEN** 다중 경로로 묶이지 않은 사용 중 장치만 있다
- **THEN** 그 장치를 건너뛴다. 다른 오류가 없으면 잠금 시작을 재시도한다. 사용 중이 아닌 장치의 묶기에 실패하면 단일 장치로도 등록을 시도할 수 있다

#### Scenario: 같은 VG를 찾았다

- **WHEN** `vgchange --lockstart san`이 `Volume group "san" not found`로 실패했고 다른 노드와 이 노드에서 읽은 UUID가 모두 `u1`이다
- **THEN** `lvmdevices --adddev`로 각 장치를 등록하는 데 성공하면 잠금을 다시 시작하고 `vgs`로 확인한다
- **AND** 다른 노드가 이 풀에 알린 UUID가 없으면 이 노드에서 같은 이름의 UUID가 하나뿐인지만 확인한다

#### Scenario: 이름만 같다

- **WHEN** 다른 노드가 알린 UUID는 `u2`이고 이 노드에서는 `u1`만 보이거나, 이 노드에 같은 이름의 UUID가 둘 보인다
- **THEN** `lvmdevices --adddev`를 실행하지 않는다

#### Scenario: 복제본과 일부 등록 실패

- **WHEN** 같은 PV UUID의 두 LUN 중 하나만 기존 장치 식별자와 일치한다
- **THEN** 복제본은 등록하지 않고 원본 등록을 시도한 뒤 복제본 오류를 알린다
- **AND** 한 장치의 등록이 실패해도 다른 장치 등록은 시도하며, 사용 중이 아닌 미결합 LUN은 등록 전에 다중 경로 묶기를 시도한다

### Requirement: NVMe/TCP 포털과 서브시스템 이름을 검사한다

API는 `nvme`에 중복 없는 포털 1~8개와 `nqn.`으로 시작하고 쉼표가 없는 5~223바이트의 보이는 ASCII 이름을 요구하고 `iscsi`와 함께 받지 않아야 한다(SHALL).

#### Scenario: 포털 중복과 NQN 길이

- **WHEN** `san-a`와 `SAN-A:4420`을 함께 주거나 포털을 9개 주거나 NQN을 224바이트로 보낸다
- **THEN** 400 `invalid_request`다
- **AND** 포트의 기본은 4420이고 `[fd00::5]:4421`은 받지만 대괄호가 없는 IPv6와 포트 0은 받지 않는다

### Requirement: NVMe 인증과 포털 목록은 각각 통째로 바꾼다

API는 NVMe/TCP 공유 LVM 풀의 `PATCH /storage-pools/{key}`에서 `nvme_auth`와 `nvme_portals` 중 지정한 항목을 통째로 교체하고 인증을 `null`로 받으면 꺼야 한다(SHALL).

#### Scenario: 양방향 인증에서 단방향 인증으로

- **WHEN** 기존 양방향 인증을 `nvme_auth.key`만 든 값으로 바꾸면서 `nvme_portals`에 `["san-a"]`를 보낸다
- **THEN** 200이고 이전 `mutual`과 다른 포털은 사라지며 NQN은 그대로다
- **AND** `{"nvme_auth":null}`을 보내면 `auth`가 빠지고 빈 포털 목록은 400이다

#### Scenario: 인증 키가 규칙에 맞지 않는다

- **WHEN** DH-HMAC-CHAP 키의 형식, 길이 또는 CRC-32가 틀리거나 `auth.key`와 `auth.mutual.key`가 같다
- **THEN** 400이며 오류 글에 키 본문은 없다
- **AND** `DHHC-1`의 해시 번호 `01`·`02`·`03`에는 각각 32·48·64바이트의 키를 받고 `00`에는 세 길이를 모두 받는다

### Requirement: NVMe 키는 쓰기만 한다

API는 노드와 배열의 키를 풀 응답과 watch 이벤트에서 빼고 이력과 선언형 내보내기에서도 실제 값을 가려야 한다(SHALL).

#### Scenario: 양방향 인증을 쓰는 풀

- **WHEN** `POST /storage-pools`로 양방향 인증을 지정해 만든 뒤 풀을 읽는다
- **THEN** 응답의 `nvme.auth`는 `{"mutual":{}}`이고 목록과 watch에도 두 `key`가 없다
- **AND** 설정 이력에는 비밀 표시가, 매니페스트에는 `secretRef`가 남는다

### Requirement: 선언형 적용은 접속 대상이 달라지면 저장한 키를 채우지 않는다

API는 `StoragePool` 매니페스트의 `secretRef`를 풀 때 NVMe 포털과 NQN을 대조하고 목적지가 바뀐 참조를 차단해야 한다(SHALL).

#### Scenario: 내보낸 매니페스트를 바꾼다

- **WHEN** 내보낸 풀을 `POST /apply?dry_run=true`로 보낸다
- **THEN** 그대로면 `unchanged`가 1이고 포털이나 NQN만 바꾸면 두 키에 각각 `secret_target_changed`가 나오며 NQN 변경에는 `immutable`도 나온다
- **AND** 목적지를 유지하고 새 키와 `mutual: null`을 명시해 적용하면 상호 인증이 빠진다

### Requirement: NVMe 컨트롤러가 없는 포털만 연결한다

노드는 호스트 NQN과 id를 유지하고 대상 NQN의 TCP 컨트롤러가 없는 포털만 `/dev/nvme-fabrics`로 연결하며 포털별 상태를 `nvme.paths`에 알려야 한다(SHALL).

#### Scenario: 연결 중인 경로가 있다

- **WHEN** 같은 서브시스템의 포털 하나는 `live`, 하나는 `connecting`이고 나머지는 컨트롤러가 없다
- **THEN** 앞 두 포털은 커널에 맡기고 마지막 포털만 연결하며, 대응하는 컨트롤러가 없으면 `down`으로 알린다
- **AND** 같은 포털에 컨트롤러가 여럿이면 `live`, `connecting`, `down` 순으로 고른다

#### Scenario: 호스트 식별과 키 처리

- **WHEN** 첫 접속 때 `/etc/nvme/hostid`와 `hostnqn`이 없다
- **THEN** UUID와 이를 넣은 호스트 NQN을 만들어 보존하고 읽을 수 없는 파일은 덮어쓰지 않는다
- **AND** 인증 키를 열 수 없으면 인증 없이 시도하지 않는다

#### Scenario: 새로 붙일 포털이 없어도 키 파일 권한을 고친다

- **WHEN** 공유 LVM 풀을 확인하거나 훑어보면서 대상과 호스트 식별 검사를 통과해 NVMe 연결을 확인한다
- **THEN** 새로 연결할 포털이 없어도 `/sys/class/nvme` 아래 다른 대상의 컨트롤러까지 모두 돌며 `dhchap_secret`과 `dhchap_ctrl_secret`의 권한을 `0600`으로 바꾸려 한다
- **AND** 새 연결 요청을 쓰고 커널의 응답을 읽어 본 뒤에도 같은 처리를 한다. 파일이 없으면 건너뛰고 그 밖의 권한 변경 실패는 경고만 남긴다

#### Scenario: 인증이나 포털을 바꾼 뒤에도 연결이 남는다

- **WHEN** 풀에서 `nvme_auth`로 키를 바꾸거나 인증을 끄고 `nvme_portals`에서 연결된 포털 하나를 뺀다
- **THEN** 노드는 기존 연결을 끊지 않고 뺀 포털의 컨트롤러도 남겨 둔다
- **AND** 바뀐 인증 설정은 다음에 새 연결을 만들 때 쓴다. 커널이 다시 연결하는 중인 컨트롤러에도 접속 요청을 따로 쓰지 않는다

### Requirement: NVMe 경로가 하나라도 살아 있으면 연결에 성공한다

드라이버는 연결 결과를 모아 대상 NQN의 TCP 컨트롤러 중 하나라도 `live`면 다른 포털에 오류가 있어도 연결 확인에 성공해야 한다(SHALL).

#### Scenario: 빠진 포털에 연결하지 못한다

- **WHEN** 두 포털 중 하나는 `live`이고 나머지 하나에 연결하지 못한다
- **THEN** 드라이버는 연결 확인에 성공한다. 풀 준비 여부는 이어지는 VG 검사와 다중 경로 설정에도 달려 있다

#### Scenario: 한 포털의 주소가 여럿이고 다른 포털이 실패한다

- **WHEN** 노드가 포털마다 최대 2초씩 나란히 이름을 풀고 빠진 포털에 병렬로 연결한다
- **THEN** 각 포털 안에서는 주소를 순서대로 시도해 첫 성공에서 멈추고 모두 실패하면 마지막 오류를 쓴다. 주소가 없으면 이름을 풀 수 없다고 알린다
- **AND** 대상 NQN에 `live`가 없고 실패가 있으면 포털 목록 순서상 첫 오류를 돌려준다. `connecting`인 기존 컨트롤러만 있고 새 시도의 오류가 없으면 성공한다

#### Scenario: 커널이 연결 요청을 거절한다

- **WHEN** `/dev/nvme-fabrics`를 열거나 연결을 요청하고 결과를 읽을 때 오류가 난다
- **THEN** `ENOENT`는 커널 모듈 미적재, `ECONNREFUSED`는 주소와 포트 확인, `ENOKEY`는 키 필요, `EKEYREJECTED`·`EACCES`·`EPERM`은 인증 실패로 알린다
- **AND** `EIO`는 배열이 거절했으니 대상 NQN과 호스트 NQN의 허용 여부를 확인하라고 알리고 나머지는 운영체제 오류 글을 쓴다. 연결 옵션과 키는 붙이지 않는다

### Requirement: NVMe 포털이 여럿이면 커널 다중 경로가 필요하다

노드는 NVMe 포털을 둘 이상 지정한 풀에서 커널 다중 경로가 꺼져 있으면 준비되지 않았다고 알리고 켜져 있으면 일부 경로만 살아 있어도 빠진 연결을 뒤에서 복구해야 한다(SHALL).

#### Scenario: 두 포털 중 하나만 살아 있다

- **GIVEN** VG는 정상이고 포털 둘 중 하나가 `live`다
- **WHEN** 커널의 `multipath` 값이 `N`인 상태와 `Y`인 상태에서 차례로 확인한다
- **THEN** 처음에는 `ready`가 `false`이고 두 번째는 `true`이며 풀마다 한 번에 하나의 복구 작업만 돌린다
- **AND** 해당 매개변수가 없으면 `iopolicy` 매개변수의 유무로 다중 경로를 판단한다

#### Scenario: 서브시스템의 입출력 정책

- **WHEN** 대상의 정책이 `numa`다
- **THEN** `queue-depth`로 바꾸고 실패하면 `round-robin`을 시도하며 기존 값이 `round-robin`이면 그대로 둔다

### Requirement: iSCSI 다중 경로를 준비할 때 관리자의 설정을 보존한다

노드는 포털이 둘 이상인 iSCSI 접속 전에 `multipathd`를 확인해 이미 돌거나 관리자가 별도 설정한 경우를 제외하고 다중 경로를 자동 설정해야 한다(SHALL).

#### Scenario: 설정이 없는 노드와 관리자가 끈 노드

- **WHEN** 서비스는 설치돼 있고 `/etc/multipath.conf`가 없는 노드에서 다중 경로 접속을 준비한다
- **THEN** `find_multipaths yes`를 넣고 `dm-multipath`를 올린 뒤 서비스를 켜며, 앞 시도가 남긴 같은 설정이면 다시 켜기를 시도한다
- **AND** 파일 내용이 자체 설정과 다르고 서비스가 꺼져 있으면 자동으로 켜지 않고, 패키지가 없으면 `device-mapper-multipath` 설치를 안내한다

### Requirement: 준비된 풀의 경로가 줄어들면 풀 단위로 경보를 낸다

리더는 `pool_path_down`을 평가할 때 같은 풀 id의 준비 상태를 알린 온라인 노드에서 접속별 경로 부족 또는 준비된 공유 풀의 `error`가 있으면 그 풀을 경보 대상으로 삼아야 한다(SHALL).

#### Scenario: 한 경로가 연결 중이다

- **WHEN** 노드 `b`가 NVMe 두 포털에 `live`와 `connecting`을 하나씩 알린다
- **THEN** 설명에는 `- b: 1 of 2 paths`가 포함되고 오프라인이거나 풀이 준비되지 않은 노드는 세지 않는다
- **AND** NVMe는 `live` 수와 포털 수를, iSCSI는 세션 수와 주·추가 포털 수의 합을 비교한다

#### Scenario: FC 경로 수락과 남은 오류

- **WHEN** 접속 정보를 두지 않은 공유 풀에서 준비된 노드 `b`에 `live`와 `down`이 하나씩 있다
- **THEN** 경로 수는 1/2이고 `down`을 수락하면 1/1이 되어 경로 수 부족이 사라진다
- **AND** 준비 상태에 `1 LUN(s) of volume group san are not visible` 오류가 남으면 경로 부족과 별개로 해당 노드와 오류가 경보에 남는다

#### Scenario: 경보 규칙 설치

- **WHEN** 기본 안전 규칙 설치 대상에서 모든 노드가 `san-connect`를 알린다
- **THEN** `default-pool-path-down`은 `warning`이고 지속 시간은 60초다
- **AND** 기능을 알리지 않은 노드가 있으면 이 조건을 잎으로 넣은 규칙 생성도 409 `cluster_upgrading`이다

### Requirement: CLI는 준비와 VG 생성을 기본으로 기다린다

CLI의 `san` 명령은 `san prepare`와 `san create-vg`에서 `--no-wait`가 없으면 Task가 끝날 때까지 기다리고 여러 노드의 잠금 준비는 순서대로 해야 한다(SHALL).

#### Scenario: 노드 둘을 준비한다

- **WHEN** `orbivisorctl san prepare a b`를 실행한다
- **THEN** `a`가 성공한 뒤 `b`를 요청하고 `--host-id`나 `--no-wait`를 함께 주면 요청 전에 거절한다
- **AND** 준비를 기다릴 때 통신 오류가 나면 180초 내에서 2초 간격으로 다시 기다린다

#### Scenario: VG 생성을 요청만 한다

- **WHEN** `orbivisorctl san create-vg san --lun uuid.1 --node a --no-wait`를 실행한다
- **THEN** `{"node":"a","wwid":"uuid.1","vg":"san"}`을 보내고 완료를 기다리지 않는다

### Requirement: CLI는 훑어볼 접속 한 종류만 보낸다

CLI는 `san scan`에서 접속을 생략하거나 iSCSI와 NVMe/TCP 중 하나만 지정하게 하고 결과를 LUN과 노드로 나눠 보여야 한다(SHALL).

#### Scenario: 검색한 공유 VG에 늘릴 공간이 있다

- **WHEN** `growable_bytes`가 양수다
- **THEN** 검색 표는 `can grow by`와 늘릴 수 있는 크기를 덧붙인다. 웹의 LUN 검색 결과에도 확장 가능량을 표시한다

#### Scenario: 접속과 대상 노드

- **WHEN** `san scan --node a --nvme-portal san-a --nvme-nqn nqn.x --nvme-key-file host.key`를 실행한다
- **THEN** `nodes`는 `["a"]`이고 파일에서 읽은 값은 `nvme.auth.key`에 담기며 NQN을 빼거나 iSCSI 옵션을 함께 쓰면 거절한다
- **AND** 옵션 없이 실행하면 `{"nodes":[]}`를 보내고 표에는 `2/2`처럼 해당 LUN이 보이는 노드 수와 각 노드의 `PREPARED`·`INITIATOR`·`WWPN`·`ERROR`가 나온다

### Requirement: 웹은 LUN의 내용과 노드의 준비 상태로 가능한 동작을 정한다

웹의 `/storage-pools` 공유 LVM 작성기는 모든 노드가 기능을 알릴 때 LUN 찾기를 제공하고 기존 공유 VG는 선택하게 하며 새 VG는 빈 LUN이 보이는 잠금 준비 노드에만 만들게 해야 한다(SHALL).

#### Scenario: 기존 VG와 새 VG

- **WHEN** `shared_vg`, `empty`, `other`인 LUN이 하나씩 보인다
- **THEN** 첫째는 이름을 고를 수 있고 둘째에만 만들기 단추가 있으며 셋째에는 둘 다 없다
- **AND** 잠금이 없는 노드는 준비를 요청할 수 있고 새 VG 이름은 생성 Task가 성공해야 채워지며 실패하면 창에 오류를 보인다

#### Scenario: NVMe/TCP 풀의 접속을 확인한다

- **WHEN** 인증을 설정해 요청 보기를 열거나 같은 풀로 비슷하게 만들기를 연다
- **THEN** 요청 보기의 두 키는 `***`이고 비슷하게 만들기에는 NQN과 포털, 인증 사용 여부가 복사되며 키는 비어 있다
- **AND** 풀 서랍에서는 포털마다 상태를 보이고 호스트 NQN을 복사할 수 있으며 모든 노드가 `san-connect`를 알릴 때 `cluster.admin`이 있는 사용자에게 키와 포털 변경 단추가 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 SAN 연결 기능을 알아야 한다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/resources.rs::create_pool` `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/san.rs::prepare` `crates/orbivisor-api/src/san.rs::scan` `crates/orbivisor-api/src/san.rs::create_volume_group` `crates/orbivisor-types/src/task.rs::needs_san_connect` `crates/orbivisor-types/src/node.rs::SAN_CONNECT` | `crates/orbivisor-api/tests/pools_nvme.rs::nvme_pools_wait_for_every_node` `crates/orbivisor-types/src/task.rs::san_prepare_round_trips_and_needs_its_feature` | 시험 |
| SAN 작업은 루트 관리자에게만 허용한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/resources.rs::require_host_admin` `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-api/src/san.rs::scan` `crates/orbivisor-api/src/san.rs::prepare` `crates/orbivisor-api/src/san.rs::create_volume_group` | — | 코드 |
| 노드 잠금 준비는 한 번에 한 노드만 받는다 | `crates/orbivisor-api/src/san.rs::prepare` `crates/orbivisor-api/src/san.rs::restart_blocker` `crates/orbivisor-api/src/backups.rs::check_online` `crates/orbivisor-types/src/upgrade.rs::is_active` | `crates/orbivisor-api/tests/san.rs::busy_nodes_are_refused` `crates/orbivisor-api/tests/san.rs::nodes_are_prepared_one_at_a_time` | 시험 |
| 잠금 준비로 HA와 이중화 VM의 리스를 위태롭게 하지 않는다 | `crates/orbivisor-api/src/san.rs::guarded_vms` `crates/orbivisor-api/src/san.rs::restart_blocker` `crates/orbivisor-api/src/san.rs::prepare` `crates/orbivisor-types/src/vm.rs::ha_active` | `crates/orbivisor-api/tests/san.rs::a_node_the_quorum_needs_is_refused_while_ha_vms_run_elsewhere` | 시험 |
| 노드마다 겹치지 않는 잠금 번호를 정한다 | `crates/orbivisor-api/src/san.rs::prepare` `crates/orbivisor-api/src/san.rs::pick_host_id` `crates/orbivisor-api/src/san.rs::taken_host_ids` `crates/orbivisor-api/src/san.rs::reported` | `crates/orbivisor-api/tests/san.rs::a_node_gets_the_smallest_free_host_id` `crates/orbivisor-api/tests/san.rs::a_node_keeps_its_host_id` | 시험 |
| 관리자가 지정한 잠금 설정을 보존한다 | `crates/orbivisor-driver/src/san.rs::configure_locking` `crates/orbivisor-driver/src/san.rs::host_id` `crates/orbivisor-api/src/tasks/san.rs::prepare` | `crates/orbivisor-driver/src/san.rs::a_new_node_gets_its_lock_settings` `crates/orbivisor-driver/src/san.rs::an_existing_host_id_is_kept` `crates/orbivisor-driver/src/san.rs::settings_made_by_the_administrator_are_left_alone` `crates/orbivisor-driver/src/san.rs::invalid_settings_are_taken_back` `crates/orbivisor-driver/src/san.rs::missing_packages_are_named_before_anything_changes` `crates/orbivisor-driver/src/san.rs::a_second_try_continues` | 시험 |
| 잠금 데몬을 켜는 동안 노드 데몬을 멈춘다 | `crates/orbivisor-api/src/tasks/san.rs::prepare` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::perform` `crates/orbivisor-driver/src/san.rs::start_script` `crates/orbivisor-driver/src/san.rs::check_locking` | `crates/orbivisor-driver/src/san.rs::orbivisord_starts_again_even_when_a_lock_daemon_does_not` `crates/orbivisor-driver/src/san.rs::the_state_needs_the_setting_and_the_daemon` | 시험 |
| 노드는 잠금 준비 상태를 알린다 | `crates/orbivisor-driver/src/san.rs::state` `crates/orbivisord/src/pools.rs::san_state` `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisord/src/pools.rs::SAN_EVERY` | `crates/orbivisor-driver/src/san.rs::the_state_needs_the_setting_and_the_daemon` `crates/orbivisord/src/pools.rs::an_unprepared_node_says_so` | 시험 |
| 기존 풀이 쓰는 타깃으로는 새 접속을 시도하지 않는다 | `crates/orbivisor-api/src/san.rs::scan` `crates/orbivisor-api/src/san.rs::check_like_a_pool` `crates/orbivisord/src/pools.rs::SanScanner` | `crates/orbivisor-api/tests/san.rs::a_scan_shows_which_nodes_see_each_lun` | 시험 |
| 감사 설명에 작업 대상과 접속 주소를 적는다 | `crates/orbivisor-api/src/san.rs::prepare` `crates/orbivisor-api/src/san.rs::create_volume_group` `crates/orbivisor-api/src/san.rs::scan` | — | 코드 |
| 훑어보기로 붙은 연결은 다음 풀에서 이어 쓴다 | `crates/orbivisor-api/src/san.rs::scan` `crates/orbivisord/src/pools.rs::SanScanner` `crates/orbivisord/src/pools.rs::connect` `crates/orbivisord/src/pools.rs::iscsi_login` `crates/orbivisord/src/pools.rs::extended` `crates/orbivisord/src/pools.rs::iscsi_login_static` `crates/orbivisord/src/pools.rs::iscsi_auth_args` `crates/orbivisord/src/pools.rs::write_applied` `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisor-driver/src/nvme.rs::connect` | — | 코드 (실기 미확인) |
| 한 노드가 실패해도 다른 노드의 결과를 보인다 | `crates/orbivisor-api/src/resources.rs::lookup` `crates/orbivisor-api/src/error.rs::not_found` `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisor-api/src/san.rs::scan` `crates/orbivisor-api/src/san.rs::scan_node` `crates/orbivisor-api/src/san.rs::mark_shared_initiators` `crates/orbivisor-peer/src/client.rs::san_scan` `crates/orbivisor-peer/src/server.rs::san_scan` | `crates/orbivisor-api/tests/san.rs::a_scan_shows_which_nodes_see_each_lun` `crates/orbivisor-api/src/san.rs::nodes_that_share_an_initiator_name_are_marked` | 시험 (실기 미확인) |
| 노드에서 접속과 LUN 목록을 기다리는 시간을 제한한다 | `crates/orbivisor-api/src/san.rs::SCAN_TIMEOUT` `crates/orbivisor-api/src/san.rs::scan_node` `crates/orbivisor-api/src/san.rs::scan` `crates/orbivisor-peer/src/client.rs::san_scan` `crates/orbivisor-peer/src/client.rs::send_bulk` `crates/orbivisor-peer/src/client.rs::send` `crates/orbivisor-peer/src/client.rs::not_sent` `crates/orbivisor-peer/src/client.rs::within` `crates/orbivisord/src/pools.rs::SanScanner` `crates/orbivisord/src/pools.rs::connect` `crates/orbivisord/src/pools.rs::scan` `crates/orbivisord/src/pools.rs::SCAN_CONNECT_TIMEOUT` `crates/orbivisor-driver/src/luns.rs::rescan` `crates/orbivisor-driver/src/luns.rs::luns` `crates/orbivisor-driver/src/luns.rs::LIST_TIMEOUT` | — | 코드 (실기 미확인) |
| 같은 LUN은 WWID로 합친다 | `crates/orbivisor-driver/src/luns.rs::san_wwid` `crates/orbivisor-driver/src/luns.rs::find_luns` `crates/orbivisor-driver/src/luns.rs::read_lun` `crates/orbivisor-types/src/san.rs::merge_luns` `crates/orbivisor-types/src/san.rs::clean_text` | `crates/orbivisor-driver/src/luns.rs::only_san_luns_are_listed_once_each` `crates/orbivisor-driver/src/luns.rs::a_lun_is_read_through_the_path_that_answers` `crates/orbivisor-types/src/san.rs::luns_seen_by_several_nodes_become_one` `crates/orbivisor-types/src/san.rs::text_from_the_array_is_cleaned` | 시험 (실기 미확인) |
| 잠금이 준비된 노드에 겹치지 않는 VG 만들기를 맡긴다 | `crates/orbivisor-api/src/san.rs::create_volume_group` `crates/orbivisor-api/src/san.rs::creating_vg` `crates/orbivisor-api/src/tasks/san.rs::create_vg` `crates/orbivisor-types/src/san.rs::clean_text` | `crates/orbivisor-api/tests/san.rs::a_volume_group_needs_a_prepared_node_and_a_free_name` `crates/orbivisor-api/tests/san.rs::a_pool_grows_where_it_is_ready_and_once_at_a_time` | 시험 |
| VG를 만들기 직전에 고른 LUN을 다시 읽는다 | `crates/orbivisor-driver/src/luns.rs::create_vg` `crates/orbivisor-driver/src/luns.rs::find_luns` `crates/orbivisor-driver/src/luns.rs::read_lun` `crates/orbivisor-driver/src/luns.rs::read_content` `crates/orbivisor-driver/src/luns.rs::looks_empty` `crates/orbivisor-driver/src/luns.rs::empty_lun` `crates/orbivisor-driver/src/luns.rs::bundled` `crates/orbivisor-driver/src/luns.rs::claim` `crates/orbivisor-driver/src/luns.rs::create_vg_within` `crates/orbivisor-driver/src/luns.rs::VGCREATE_TIMEOUT` `crates/orbivisor-driver/src/san.rs::check_locking` | `crates/orbivisor-driver/src/luns.rs::a_vg_is_made_only_on_an_empty_lun` `crates/orbivisor-driver/src/luns.rs::a_failed_extension_leaves_the_lun_empty` `crates/orbivisor-driver/src/luns.rs::an_existing_vg_is_never_taken_as_made` `crates/orbivisor-driver/src/luns.rs::paths_that_are_not_bundled_are_refused` `crates/orbivisor-driver/src/luns.rs::an_unprepared_node_makes_nothing` | 시험 (실기 미확인) |
| 다른 노드가 만든 공유 VG는 UUID를 대조해 등록한다 | `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisord/src/pools.rs::shared_vg_uuid` `crates/orbivisor-driver/src/luns.rs::import_vg` `crates/orbivisor-driver/src/luns.rs::check_original` | `crates/orbivisord/src/pools.rs::a_vg_made_on_another_node_is_imported` `crates/orbivisor-driver/src/luns.rs::a_vg_is_imported_only_when_it_is_the_same_one` `crates/orbivisor-driver/src/luns.rs::the_known_vg_is_imported` `crates/orbivisor-driver/src/luns.rs::a_copy_of_a_lun_is_not_taken_for_it` `crates/orbivisor-driver/src/luns.rs::loose_paths_are_combined_before_the_vg_is_imported` | 시험 (실기 미확인) |
| NVMe/TCP 포털과 서브시스템 이름을 검사한다 | `crates/orbivisor-types/src/storage.rs::NvmeTarget` `crates/orbivisor-types/src/storage.rs::nvme_address` `crates/orbivisor-types/src/storage.rs::valid_portal` `crates/orbivisor-types/src/storage.rs::valid_nqn` `crates/orbivisor-api/src/resources.rs::create_pool` | `crates/orbivisor-types/src/storage.rs::validates_nvme_targets` `crates/orbivisor-api/tests/san.rs::a_scan_shows_which_nodes_see_each_lun` | 시험 |
| NVMe 인증과 포털 목록은 각각 통째로 바꾼다 | `crates/orbivisor-api/src/resources.rs::PoolPatch` `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-types/src/storage.rs::NvmeTarget` `crates/orbivisor-types/src/storage.rs::valid_dhchap_key` | `crates/orbivisor-api/tests/pools_nvme.rs::nvme_keys_are_write_only_and_can_be_replaced` `crates/orbivisor-types/src/storage.rs::validates_nvme_targets` | 시험 |
| NVMe 키는 쓰기만 한다 | `crates/orbivisor-api/src/pools.rs::redact` `crates/orbivisor-api/src/pools.rs::redact_json` `crates/orbivisor-types/src/history.rs::secret_paths` `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::SECRETS` | `crates/orbivisor-api/tests/pools_nvme.rs::nvme_keys_are_write_only_and_can_be_replaced` `crates/orbivisor-api/src/pools.rs::nvme_views_drop_only_the_keys` `crates/orbivisor-api/src/pools.rs::history_masks_every_field_the_view_drops` | 시험 |
| 선언형 적용은 접속 대상이 달라지면 저장한 키를 채우지 않는다 | `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::SECRET_TARGETS` `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::keep_server_fields` `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::precheck` `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::fixed_backend` | `crates/orbivisor-api/tests/pools_nvme.rs::declarative_keeps_nvme_keys_by_reference` | 시험 |
| NVMe 컨트롤러가 없는 포털만 연결한다 | `crates/orbivisor-driver/src/nvme.rs::host_identity` `crates/orbivisor-driver/src/nvme.rs::connect` `crates/orbivisor-driver/src/nvme.rs::connect_one` `crates/orbivisor-driver/src/nvme.rs::controllers` `crates/orbivisor-driver/src/nvme.rs::state` `crates/orbivisor-driver/src/nvme.rs::hide_secrets` `crates/orbivisor-driver/src/nvme.rs::connect_options` `crates/orbivisord/src/pools.rs::nvme_connect` `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisord/src/pools.rs::repair_san` `crates/orbivisor-api/src/resources.rs::patch_pool` | `crates/orbivisor-driver/src/nvme.rs::connects_only_the_missing_portal_and_keeps_the_key_out_of_errors` `crates/orbivisor-driver/src/nvme.rs::leaves_a_reconnecting_controller_to_the_kernel` `crates/orbivisor-driver/src/nvme.rs::keeps_the_host_identity_and_rejects_an_unreadable_one` `crates/orbivisor-driver/src/nvme.rs::refuses_a_missing_key_and_bad_values` `crates/orbivisor-driver/src/nvme.rs::the_keys_of_a_connection_are_readable_by_root_only` | 시험 (실기 미확인) |
| NVMe 경로가 하나라도 살아 있으면 연결에 성공한다 | `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisor-driver/src/nvme.rs::resolve` `crates/orbivisor-driver/src/nvme.rs::RESOLVE_TIMEOUT` `crates/orbivisor-driver/src/nvme.rs::connect` `crates/orbivisor-driver/src/nvme.rs::connect_portal` `crates/orbivisor-driver/src/nvme.rs::connect_one` `crates/orbivisor-driver/src/nvme.rs::connect_error` | `crates/orbivisor-driver/src/nvme.rs::connects_only_the_missing_portal_and_keeps_the_key_out_of_errors` `crates/orbivisor-driver/src/nvme.rs::leaves_a_reconnecting_controller_to_the_kernel` | 시험 (실기 미확인) |
| NVMe 포털이 여럿이면 커널 다중 경로가 필요하다 | `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisord/src/pools.rs::repair_san` `crates/orbivisor-driver/src/nvme.rs::multipath` `crates/orbivisor-driver/src/nvme.rs::spread_io` | `crates/orbivisord/src/pools.rs::lvm_shared_pools_connect_over_nvme` `crates/orbivisor-driver/src/nvme.rs::spreads_io_but_keeps_an_admin_choice` | 시험 (실기 미확인) |
| iSCSI 다중 경로를 준비할 때 관리자의 설정을 보존한다 | `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisord/src/pools.rs::SanScanner` `crates/orbivisor-driver/src/san.rs::ensure_multipath` | `crates/orbivisord/src/pools.rs::iscsi_pools_with_many_portals_turn_multipathd_on` `crates/orbivisor-driver/src/san.rs::multipath_is_set_up_once` `crates/orbivisor-driver/src/san.rs::a_multipath_choice_of_the_administrator_is_kept` | 시험 (실기 미확인) |
| 준비된 풀의 경로가 줄어들면 풀 단위로 경보를 낸다 | `crates/orbivisor-types/src/storage.rs::pool_missing_paths` `crates/orbivisor-types/src/node.rs::IscsiState` `crates/orbivisor-types/src/node.rs::NvmeState` `crates/orbivisor-api/src/alerts/engine.rs::path_down_findings` `crates/orbivisor-api/src/alerts/engine.rs::leader_rules` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-types/src/alert.rs::is_san_connect` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-types/src/storage.rs::missing_paths_are_counted_per_ready_node` `crates/orbivisor-types/src/alert.rs::pool_path_down_condition` `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety` `crates/orbivisor-api/tests/alerts.rs::a_pool_without_one_of_its_luns_raises_pool_path_down` | 시험 |
| CLI는 준비와 VG 생성을 기본으로 기다린다 | `crates/orbivisorctl/src/san.rs::SanCmd` `crates/orbivisorctl/src/san.rs::san` `crates/orbivisorctl/src/san.rs::wait_restart` | — | 코드 |
| CLI는 훑어볼 접속 한 종류만 보낸다 | `crates/orbivisorctl/src/san.rs::scan_body` `crates/orbivisorctl/src/san.rs::write_scan` `crates/orbivisorctl/src/san.rs::NvmeArgs` `crates/orbivisorctl/src/san.rs::content` `web/src/storage/create/SanLunFinder.tsx::LunRow` | `crates/orbivisorctl/src/san.rs::scan_args_build_the_body` `crates/orbivisorctl/src/san.rs::the_scan_names_what_is_on_each_lun_and_why_a_node_failed` | 시험 |
| 웹은 LUN의 내용과 노드의 준비 상태로 가능한 동작을 정한다 | `web/src/storage/create/SanLunFinder.tsx::SanLunFinder` `web/src/storage/create/SanLunFinder.tsx::LunRow` `web/src/storage/create/SanLunFinder.tsx::CreateVgDialog` `web/src/storage/create/PoolCreate.tsx::Connection` `web/src/storage/create/pool.ts::maskChap` `web/src/storage/create/pool.ts::poolFormFrom` `web/src/storage/SanParts.tsx::SanNodeFacts` `web/src/storage/SanParts.tsx::NvmeSettings` | `web/src/storage/create/SanLunFinder.test.tsx` `web/src/storage/create/pool.test.ts` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 시작 예약과 실행 중인 업그레이드를 구분했다. 예약만 있을 때의 동시 동작은 코드 대조다.

- **NVMe 참조 검사** 기존 시험은 변경마다 기대한 오류 문자열이 있는지 확인한다. [추가 모의 시험](../../reviews/0f8586d5/reproduction.md#nvme)에서 포털만 변경하면 오류 2개, NQN만 변경하면 3개를 확인했다.

- **계보** — `docs/superpowers/specs/2026-12-28-plan181-san-connect-design.md` §3~§7·§10. 계획 91의 공유 LVM에 NVMe/TCP 접속, 잠금 준비, LUN 훑어보기, VG 만들기와 경로 경보를 더했다.
  - `docs/superpowers/specs/2026-12-29-plan189-fc-san-design.md` §4–§6에서 재검색, 다중 경로, 장치 등록과 경로 경보를 확장했다.
- **설치와 노드 간 호출** RPM은 `device-mapper-multipath`와 `nvme-cli`를 권장한다(`packaging/rpm/orbivisor.spec`). 노드 사이의 훑어보기는 `crates/orbivisor-peer/src/san.rs::SanSource`가 맡으며 위트니스는 이 처리기를 제공하지 않는다.
- **코드로만 확인한 동작** 감사 화면의 세 작업명은 `web/src/audit/i18n/ko.json`과 `web/src/audit/i18n/en.json`에서 확인했다. 감사 설명, 훑어본 연결과 CHAP 기록의 유지, 적용 지문 삭제, 세션 재조회와 60·20·120·300초 한도는 해당 동작을 직접 단언하는 시험을 찾지 못했다.
- **실기 확인** — 설계 §10과 `docs/guide/storage.md`의 공유 LVM 절은 Linux `nvmet-tcp` 타깃으로 두 노드의 접속과 경로 단절·복구를 확인했다고 적었다. 실제 배열, 장시간 단절, 새 iSCSI 로그인과 multipathd 자동 설정은 확인하지 않았다(`U-166`).
- **문서와 코드의 차이**
  - 설계 §3·§5의 `host_key`·`controller_key`와 `--nvme-host-key-file`은 구현에서 `auth.key`·`auth.mutual.key`와 `--nvme-key-file`·`--nvme-mutual-key-file`이다(`D-1407`).
  - 설계 §4.3은 미완료 Task의 번호를 피한다고 적었다. 다른 현존 노드의 준비 Task라면 실패 등으로 끝나도 기록이 남아 있는 동안 번호를 피한다(`D-1408`).
  - 설계 §4.4와 안내서는 비어 있지 않은 LUN을 언제나 거절한다고 적었다. 계획 189에서 표본 검사를 추가했고 안내서도 표본 사이의 자료는 놓칠 수 있다고 밝힌다(`D-1409`, 아래 의문).
  - 안내서 공유 LVM 절은 `vgimportdevices`를 쓴다고 설명하지만 장치마다 `lvmdevices --adddev`를 실행한다(`D-1451`).
  - 설계 §3은 iSCSI에도 `paths[]`를 적는다. 현재 `IscsiState`는 `initiator`와 `sessions`를 쓰고 `paths`는 `NvmeState`에만 있다(`D-1410`).
- **시험이 없는 시나리오** — 근거가 `시험`인 규칙 안에서 다음은 코드로 확인했다.
  - 기능 미지원 때 SAN 세 API의 409, 위트니스·오프라인 거절, 다른 노드의 다시 시작·패키지 설치와 클러스터 업그레이드, 이중화 VM의 위치 검사.
  - 기존 번호를 공유 VG에서 가져오는 경우, 이미 알린 번호의 충돌과 빈 번호 소진, `sanlock`이 꺼져 있고 `lvmlockd`가 돌 때의 성공.
  - 설정 전후의 중단 조건 재검사, 실제 systemd 유닛 실행과 재시작 뒤 Task 이어받기, 잠금 정보 재사용 시간 60초.
  - 접속 없는 훑어보기, 위트니스·중복 제외, 오프라인 오류, 없는 노드와 처리기 없는 노드의 구분, Linux에서의 처리기 설치, 원격 호출.
  - 여러 노드의 FC 여부와 증가량 병합, 묶인 장치 재조회 간격과 횟수, 수락 후 다른 오류가 남은 경보는 코드로 확인했다.
  - 생성할 WWID 정리 검사, LVM-thin 이름 충돌, 실행기에서의 중복 재검사, 600초 한도, 비교할 UUID가 없을 때의 자동 등록과 UUID가 둘인 VG의 등록 거절.
  - 키를 가린 watch 이벤트의 전달, 키 길이의 모든 허용 조합, 포털별 상태 우선순위, `queue-depth` 실패 뒤 대체 정책.
  - 변경한 키의 적용 시점과 뺀 포털의 연결 유지, 다른 대상의 키 파일 권한 변경과 실패 처리, 이름 풀이 한도, 포털 병렬 처리와 주소 순서, 여러 오류 중 첫 오류 선택, 커널 모듈 미적재 이외의 오류 번호별 설명.
  - 풀 경보의 상세 문구, 지속 시간·등급과 트리 규칙의 기능 검사, 웹의 관리자 권한 검사.
- **다루지 않는 것** — FC 포트와 경로 수락은 `san-fc`, 공유 VG 확장은 `san-grow`, 풀 공통 API와 `pool create`·`pool set`·`pool get`은 `storage-pools`, 공유 VG의 준비 판정과 iSCSI 세션은 `shared-lvm`, PV 경로의 HA 검사는 `ha-checks`가 다룬다. Task 공통 규칙은 `tasks`, 기본 규칙 설치·평가·알림은 `alert-defaults`·`alert-rules`·`alerts`, 저장 비밀 잠금은 `stored-secrets`, 매니페스트 적용은 `declarative-apply`가 다룬다.
- **남은 의문**
  - `Q-1973` — API와 RPC의 한도는 종전 210초에서 300초로 늘었다. FC·NVMe 재검색과 장치 대기 단계가 추가되었으며 느린 외부 배열의 실제 총 대기 시간은 확인하지 않았다.
  - `Q-1962` — [이전 모의 사례](../../reviews/0f8586d5/reproduction.md#q-1962)의 2 MiB 파일에서 1 MiB 위치의 자료는 이제 거절한다. 큰 LUN은 표본과 생성 전 추가 검사 구간 밖에만 있는 작은 자료를 놓칠 수 있다. 기존 VG에 추가할 때는 앞 1 MiB와 표본만 확인한다. 실제 쓰기나 손실은 확인하지 않았다. `crates/orbivisor-driver/src/luns.rs::looks_empty`, `crates/orbivisor-driver/src/luns.rs::create_vg_within`, `crates/orbivisor-driver/src/luns.rs::extend_vg`.

- **추가 대조** — 사용 중인 장치와 웹 검색 표시는 코드로 대조했다.
