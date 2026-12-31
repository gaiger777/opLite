# tasks

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 5, 12, 45, 152, 157, 175, 177, 179, 181, 186, 192, 194, 199, 201 · 안내서 `docs/guide/web-ui.md#알림-센터`

## Purpose

작업(Task)은 오래 걸리는 일 하나를 나타내는 리소스다. API가 만들어 바로 돌려주면 맡은 노드의 실행기가 실행하고 결과를 남긴다.
운영자와 자동화는 API·CLI·웹으로 진행과 결과를 보고, 노드가 꺼지거나 빠져도 끝나지 않은 채 남지 않게 리더가 정리한다.
여기서는 모든 종류에 공통인 규칙만 다루고, 종류마다의 동작은 그 기능의 capability가 다룬다.

## Requirements

### Requirement: Task는 맡은 노드가 정해진 대기 상태로 만든다

API는 오래 걸리는 일을 받으면 종류(`spec.op`)·대상(`spec.target`)·맡은 노드(`spec.node`)를 가진 `task` 리소스를 상태 `pending`으로
저장하고, 이름을 그 id 문자열로 정해야 한다(SHALL).

#### Scenario: VM 켜기를 받는다

- **GIVEN** 맡을 노드의 실행기가 멈춰 있다
- **WHEN** `POST /vms/web/actions/start`를 부른다
- **THEN** 답은 Task이고 `status.state`는 `pending`이다
- **AND** `name`은 `id`와 같고 `spec.op.kind`는 `vm-start`다

### Requirement: Task에 요청자와 대상의 이름을 남긴다

API는 실행기가 실행할 Task를 저장하기 전에 요청한 사용자의 id와 이름을 레이블 `requested-by`·`requested-by-name`에, 대상의 이름과 종류를
레이블 `target-name`·`target-kind`에 적어야 한다(SHALL).

#### Scenario: 사용자가 VM을 복제한다

- **WHEN** 사용자 `alice`가 VM `a2`의 복제를 요청한다
- **THEN** Task의 `requested-by`는 alice의 id, `requested-by-name`은 `alice`다
- **AND** `target-name`은 `a2`, `target-kind`는 `vm`이고 Task가 끝난 뒤에도 그대로다

#### Scenario: 사람이 시키지 않은 Task

- **WHEN** 스케줄러나 리더가 API 요청 밖에서 Task를 만든다
- **THEN** `requested-by`와 `requested-by-name`이 없다

#### Scenario: 대상을 지운 뒤

- **WHEN** Task가 끝난 뒤 대상 VM `a2`를 지운다
- **THEN** 그 Task의 `target-name`은 `a2`, `target-kind`는 `vm`으로 남는다
- **AND** 만들 때 대상을 찾지 못한 Task에는 두 레이블이 없다

### Requirement: 이미 일어난 일은 끝난 채 만드는 기록 Task로 남긴다

서버는 실행할 일이 아니라 이미 일어난 일을 알리는 Task를 처음부터 `succeeded`나 `failed`로 만들고 `started_at`과 `finished_at`에 같은 시각을
적으며, 실행기는 그 Task를 실행하지 않아야 한다(SHALL).

#### Scenario: HA가 VM을 옮겼다

- **GIVEN** 노드 `node1`이 죽어 HA가 VM `web`을 `node2`로 옮겼다
- **WHEN** 리더가 `vm-ha-recover` Task를 만든다
- **THEN** 처음부터 `succeeded`이고 `started_at`과 `finished_at`이 같으며, `node2`의 실행기는 그 Task를 고치지 않는다

#### Scenario: 기록으로만 쓰는 종류

- **WHEN** 서버가 `vm-ha-recover`, `node-power-off`, `node-lease-lost`, `ha-check`, `ha-check-observe`, `bond-degraded`, `cpu-baseline`을 남긴다
- **THEN** 모두 끝난 채 만들어지고 `pending`이나 `running`을 거치지 않는다
- **AND** `node-wake`는 BMC·PDU·명령으로 깨울 때는 기록 Task이고, WoL을 보낼 노드가 있으면 그 노드가 실행하는 Task다

### Requirement: 모르는 노드가 있는 종류의 Task는 만들지 않는다

API는 앞 판이 풀지 못하는 종류나 칸을 쓴 Task를, 그 종류가 요구하는 기능을 알리지 않은 노드가 하나라도 있으면 만들지 않고 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 공유 폴더와 패치 작업의 저장 경계

- **WHEN** 공유 폴더 생성·수정·삭제 또는 스냅샷 생성·삭제 Task를 만든다
- **THEN** `shared-folders`가 공통이어야 한다
- **AND** 노드와 VM의 OS 패치 확인·실행 및 여러 VM의 패치 작업은 `os-patching`이 공통이어야 한다

#### Scenario: 파일 시스템과 MDS의 Task

- **WHEN** `ceph-mds-add`, `ceph-mds-remove`, `ceph-fs-create` 또는 재시작할 데몬에 MDS가 있는 `ceph-node-restart`를 만든다
- **THEN** 모든 노드가 `ceph-fs`를 알리기 전에는 Task 저장을 거절한다
- **AND** OSD만 재시작하면 이 기능을 요구하지 않는다

#### Scenario: VMware 이전을 모르는 노드가 있다

- **GIVEN** `vmware-migrate`와 `vm-export`를 알리지 않은 노드가 있다
- **WHEN** `vmware-sync`나 `vm-export` Task를 만들려 한다
- **THEN** 409 `cluster_upgrading`이고 Task가 생기지 않는다
- **AND** `vm-start` Task는 만들어진다

#### Scenario: 모든 노드가 안다

- **WHEN** 그 노드가 두 기능을 알린 뒤 같은 Task를 만든다
- **THEN** 만들어진다

#### Scenario: 새 작업에 필요한 기능이 클러스터 일부에 없다

- **WHEN** 작업 내용에 따라 `clone-snapshot`, `clone-many`, `update-bundles`, `guest-tools-inject` 또는 `containers`가 필요한데 해당 기능을 알리지 않은 노드가 있다
- **THEN** 해당 기능을 필요로 하는 작업은 저장하기 전에 409 `cluster_upgrading`으로 거절한다

### Requirement: 목록은 볼 수 있는 Task만 준다

API는 `GET /tasks`에 200으로 답하고, 요청한 주체가 읽을 수 있는 Task만 `items`에 담으며, `label` 질의가 있으면 그 조건에 모두 맞는
Task만 남겨야 한다(SHALL).

#### Scenario: 폴더 사용자의 목록

- **GIVEN** `alice`는 VM `a1`의 폴더만 볼 수 있고, VM `a1`·`b1`의 Task와 노드 업데이트 확인 Task가 있다
- **WHEN** alice가 `GET /tasks`를 부른다
- **THEN** `items`에는 `a1`의 Task만 있다
- **AND** 관리자의 목록에는 노드 Task도 있다

#### Scenario: 레이블로 거른다

- **WHEN** `GET /tasks?label=target-kind=vm`을 부른다
- **THEN** 레이블 `target-kind`가 `vm`인 Task만 온다
- **AND** 키가 빈 `label`은 400 `invalid_request`다

### Requirement: Task를 읽을 권한은 대상을 따른다

API는 주인을 따르는 종류(아래 시나리오)의 Task를 그 대상의 주인에 대한 `system.read`로, 노드·Ceph·SDN처럼 폴더에 속하지 않는 것이 대상인
Task를 루트의 `cluster.read`로 읽게 하고, 읽을 수 없는 Task는 `GET /tasks/{key}`에서 없는 Task와 같은 404로 답해야 한다(SHALL).

#### Scenario: 무중단 이중화 작업을 읽는다

- **GIVEN** 루트 범위의 `vm.power` 권한이 있고 대상은 이중화 VM이다
- **WHEN** `vm-ft-protect`, `vm-ft-disable`, `vm-ft-test-failover`의 `GET /tasks/{key}`를 부른다
- **THEN** 세 작업 모두 대상 VM을 기준으로 판단해 200이다

#### Scenario: 주인을 따르는 종류

- **WHEN** 다음 종류의 Task를 읽는다
- **THEN** VM: `vm-start`, `vm-stop`, `vm-force-stop`, `vm-reboot`, `snapshot-create`, `snapshot-revert`, `snapshot-delete`, `vm-clone`,
  `vm-migrate`, `vm-ha-recover`, `vm-backup`, `vm-hotplug`, `vm-replicate`, `vm-untemplate`, `vm-template-tools`, `vm-firmware-reset`, `vm-export`,
  `file-restore-to-guest`는 대상 VM을 따른다
- **AND** 볼륨: `volume-create`, `volume-import`, `volume-import-pool-file`, `volume-download`, `volume-delete`, `volume-flatten`, `volume-resize`,
  `volume-copy`는 그 볼륨을 쓰는 VM, 없으면 풀을, `volume-snapshot`, `volume-snapshot-delete`는 그 볼륨의 풀을 따른다
- **AND** 백업과 가져오기: `backup-delete`, `backup-replicate`, `file-restore-session`은 백업의 VM을, `vm-import-delete`는 가져오기를 따른다

#### Scenario: 새 VM이 아직 없다

- **GIVEN** 만들 VM이 아직 없는 `backup-restore`와 `vm-import` Task가 있다
- **WHEN** 두 Task를 읽는다
- **THEN** `backup-restore`는 되살리는 백업의 주인을, `vm-import`는 그 가져오기를 볼 수 있는 주체가 읽는다
- **AND** VM이 생긴 뒤에는 그 VM을 볼 수 있는 주체가 읽는다

#### Scenario: 자기 VM의 Task

- **GIVEN** `alice`가 VM `a1`을 볼 수 있다
- **WHEN** `a1`의 `vm-start` Task를 `GET /tasks/{key}`로 읽는다
- **THEN** 200이다

#### Scenario: 볼 수 없는 대상의 Task

- **WHEN** alice가 볼 수 없는 VM `b1`의 Task나 노드의 `node-update-check` Task를 읽는다
- **THEN** 404 `not_found`다

#### Scenario: id와 이름

- **WHEN** `{key}`에 Task의 id를 적는다
- **THEN** 그 Task가 오고, UUID 모양이 아니면 이름으로 찾는다

#### Scenario: 컨테이너 만들기 도중의 권한

- **WHEN** 아직 VM이 등록되지 않은 `container-create` 작업을 읽는다
- **THEN** 만들 VM의 id와 `draft.spec.folder`로 권한을 판단한다
- **AND** VM이 등록된 뒤에는 실제 VM을 대상으로 판단한다

### Requirement: Task의 답은 비밀을 가린다

API는 Task를 답할 때 받기 Task의 URL에서 사용자 정보와 질의 문자열을, 받기의 템플릿 초안과 복제의 덮어쓰기에서 cloud-init 비밀번호와
user-data를 가리고, `GET /tasks`와 `GET /tasks/{key}`에서는 그 Task의 주인에 대한 `vm.config`가 없는 주체에게 vendor-data도 가려야 한다(SHALL).

#### Scenario: 자격 증명이 든 받기 URL

- **WHEN** `http://user:secret@host/a.iso?sig=x`에서 받는 Task를 읽는다
- **THEN** `spec.op.url`은 `http://***@host/a.iso?***`다

#### Scenario: 덮어쓰기가 있는 복제

- **GIVEN** 비밀번호와 vendor-data를 적은 복제 Task가 있다
- **WHEN** 관리자와 보기만 하는 사용자가 차례로 읽는다
- **THEN** 두 답 모두 비밀번호가 `********`다
- **AND** vendor-data는 관리자에게만 원문이고 보기만 하는 사용자에게는 `********`다

#### Scenario: 컨테이너 초안의 다운로드 정보

- **WHEN** `container-create` 작업에 원본 URL, 체크섬 URL과 초기화 비밀이 있다
- **THEN** `draft.url`과 값이 있는 `draft.checksum_url`의 민감한 부분을 가리고 `draft.cloud_init`에도 초기화 정보의 공통 가림 규칙을 적용한다

### Requirement: 실행기는 자기 노드의 Task만 실행한다

노드의 실행기는 `spec.node`가 자기 노드인 `pending` Task만 실행하고, 실행기가 꺼진 동안 만들어진 Task는 다시 켜질 때 실행해야 한다(SHALL).

#### Scenario: 꺼진 동안 만든 Task

- **GIVEN** 실행기가 멈춘 동안 `vm-start` Task가 `pending`으로 만들어졌다
- **WHEN** 실행기가 다시 뜬다
- **THEN** Task가 `succeeded`로 끝난다

#### Scenario: 다른 노드의 Task

- **WHEN** 다른 노드에 배정된 Task가 만들어진다
- **THEN** 이 노드의 실행기는 시작하지 않는다

### Requirement: 시작 전에 끝났거나 지워진 Task는 실행하지 않는다

실행기는 읽은 리비전에서 아직 `pending`인 Task만 `running`으로 바꿔 시작하고, 그사이 다른 쪽이 끝냈거나 지웠으면 실행하지 않아야 한다(SHALL).

#### Scenario: 줄에서 기다리는 동안 리더가 끝냈다

- **GIVEN** 볼륨 늘리기 Task가 같은 줄의 앞 Task를 기다린다
- **WHEN** 그사이 다른 쪽이 그 Task를 `node <id> is offline`으로 실패시킨다
- **THEN** 앞 Task가 끝나도 실행하지 않고 볼륨 크기는 바뀌지 않는다
- **AND** Task의 상태는 다른 쪽이 쓴 그대로다

#### Scenario: 실행기가 먼저 시작했다

- **WHEN** 실행기가 `running`으로 바꾼 뒤, 리더가 앞서 읽은 리비전으로 실패를 쓰려 한다
- **THEN** 리더의 쓰기가 거절되고 Task는 계속 돈다

### Requirement: 상태는 네 가지이고 시작·끝 시각과 진행률을 남긴다

실행기는 Task의 상태를 `pending` → `running` → `succeeded` 또는 `failed`로 바꾸며, 시작할 때 `started_at`을, 끝낼 때 `finished_at`을 유닉스
밀리초로 적고, 진행률(`progress`)은 도는 동안에만 두어야 한다(SHALL).

#### Scenario: 끝난 Task

- **WHEN** Task가 끝난다
- **THEN** `started_at`은 시작할 때 값 그대로이고 `finished_at`은 그보다 이르지 않다
- **AND** `progress`는 없다

#### Scenario: 진행률

- **WHEN** URL에서 받는 Task가 돈다
- **THEN** `progress.stage`는 `downloading`이고 `done_bytes`·`total_bytes`가 받은 양과 전체 크기다

#### Scenario: 시작하지 않고 끝난 Task

- **WHEN** 리더가 `pending` Task를 실패로 끝낸다
- **THEN** `finished_at`만 있고 `started_at`은 없다

#### Scenario: 경고를 남긴 성공

- **WHEN** 일은 마쳤지만 알릴 것이 남았다(예: 연결하지 못해 전체 복사한 디스크)
- **THEN** 상태는 `succeeded`이고 `error`에 경고가 있다

### Requirement: 같은 대상의 Task는 맡은 노드에서 차례로 돈다

실행기는 한 노드 안에서 같은 줄에 선 Task를 앞 Task가 끝난 뒤에 시작하고, 줄은 볼륨을 만들거나 가져오거나 지우는 Task는 볼륨, 있는
볼륨을 늘리기·옮기기·평탄화·찍기·스냅샷 지우기·복사(출처 볼륨)하는 Task와 백업 API의 쓰기 세션은 그 볼륨을 쓰는 VM(없으면 그 볼륨을 담은 VM 스냅샷의 VM, 그것도 없으면 볼륨), VM의 디스크나
장치를 다루는 Task와 `vm-ft-protect`·`vm-ft-disable`·`vm-ft-test-failover`는 VM,
백업을 복원·복제·복사·옮기기·지우는 Task는 백업, VM 가져오기는 그 가져오기, VMware 이전은 이전 항목, 백업 저장소·네트워크 옮기기·인증서·적용·
묶음 만들기·흐름 제안·내보내기 지우기는 그 대상, `node-drain`은 노드, Ceph·SDN Task는 그 클러스터 리소스로 정해야 한다(SHALL).

#### Scenario: 스냅샷 지우기 뒤의 복제

- **GIVEN** VM `web`의 스냅샷 `s1` 지우기와 `s1`에서 복제하기가 차례로 요청됐다
- **WHEN** 실행기가 뜬다
- **THEN** 지우기가 `succeeded`로 끝난 뒤 복제가 돌아 `snapshot was deleted`로 실패한다

#### Scenario: VM이 쓰는 볼륨의 늘리기

- **GIVEN** VM `web`이 볼륨 `root`를 쓴다
- **WHEN** `root`의 `volume-resize`가 만들어진다(`volume-move`·`volume-flatten`·`volume-snapshot`·`volume-snapshot-delete`, `root`를 출처로 한
  `volume-copy`도 같다)
- **THEN** 볼륨이 아니라 `web`의 줄에 서서, 같은 노드에서 도는 `web`의 스냅샷·백업·마이그레이션과 겹치지 않는다
- **AND** 쓰는 VM이 없으면 그 볼륨을 담은 VM 스냅샷의 VM, 그것도 없으면 볼륨의 줄이다

#### Scenario: 전원 Task

- **GIVEN** VM `web`의 메모리 스냅샷 찍기가 도는 중이다
- **WHEN** `web`을 강제 정지한다
- **THEN** `vm-force-stop`은 줄을 서지 않고 바로 돌아 `succeeded`로 끝난다

#### Scenario: 줄이 없는 종류

- **WHEN** 전원 Task 넷이나 `node-update-check`, `node-upgrade`, `node-restart`, `node-cpu-probe`, `node-standby`, `node-wake`, `file-restore-session`,
  `state-backup`이 만들어진다
- **THEN** 다른 Task를 기다리지 않고 바로 시작한다
- **AND** 줄이 서로 다른 Task(예: VM `web`과 `db`의 백업)도 서로 기다리지 않는다

#### Scenario: 도는 Task의 리소스가 지워졌다

- **WHEN** 도는 Task의 리소스를 지운다
- **THEN** 실행기는 결과를 쓰지 않고 끝난 것으로 보아 같은 줄의 다음 Task를 실행한다

### Requirement: Task의 기본 제한 시간은 600초다

실행기는 제한이 없는 종류가 아닌 Task가 600초 안에 끝나지 않으면 `timed out after 600s`로 시작하는 오류와 원인 코드 `task_timeout`으로
실패시켜야 한다(SHALL).

#### Scenario: 기본 제한 시간이 지난 작업

- **GIVEN** 실행기의 전체 제한 시간이 적용되는 Task가 실행 중이다
- **WHEN** 실행을 시작한 뒤 600초가 지나도 작업이 끝나지 않는다
- **THEN** Task는 `failed`이고 `failure.code`는 `task_timeout`, `failure.retryable`은 `true`다

#### Scenario: 줄에서 기다린 시간

- **GIVEN** 같은 줄의 앞 Task가 500초 동안 돌고 있다
- **WHEN** 뒤 Task가 앞 Task가 끝난 뒤에 시작한다
- **THEN** 기다리는 동안은 `pending`이고, `started_at`과 600초는 시작한 때부터 잰다

### Requirement: 크기나 단계마다 한도가 따로 있는 종류에는 제한 시간을 두지 않는다

실행기는 데이터 크기에 비례해 걸리거나 단계마다 한도를 가진 것으로 정한 종류의 Task에는 전체 제한 시간을 두지 않아야 한다(SHALL).

#### Scenario: 공유 볼륨 그룹을 만든다

- **WHEN** 실행기가 `san-volume-group-create`를 실행한다
- **THEN** 실행기의 전체 600초 제한은 적용하지 않고 드라이버에서 `vgcreate` 시간을 제한한다
- **AND** `san-prepare`에는 실행기의 기본 제한이 적용된다

#### Scenario: 이중화 시작·해제 또는 롤백 확인

- **WHEN** 실행기가 `vm-ft-protect`, `vm-ft-disable` 또는 `node-rollback-check`를 실행한다
- **THEN** 세 작업 모두 기본 600초의 전체 제한을 적용하지 않는다

#### Scenario: 새 작업의 제한 시간

- **WHEN** `node-package-install`, `node-update-prepare`, `container-create`, `vm-template-tools` 또는 `vm-clone`이 600초를 넘긴다
- **THEN** 전체 시간 제한으로 끊지 않는다
- **AND** 기존 스냅샷에서 한 대만 복제할 때도 같은 예외를 적용한다

#### Scenario: 제한이 없는 종류

- **WHEN** 다음 종류의 Task가 600초 넘게 돈다
- **THEN** 실행기가 끊지 않는다
- **AND** VM: `vm-migrate`, `vm-move-cold`, `vm-fleet-migrate`, `vm-fleet-move`, `vm-replicate`, `vm-backup`, `vm-import`, `vm-export`, `vm-batch-create`
- **AND** 백업: `backup-restore`, `backup-live-restore`, `backup-replicate`, `backup-convert`, `backup-copy`, `backup-api-session`,
  `backup-store-init`, `backup-store-gc`, `backup-store-verify`, `backup-store-scan`, `backup-store-recover`, `file-restore-session`, `file-restore-to-guest`
- **AND** 볼륨: `volume-download`, `volume-copy`, `volume-flatten`, `volume-move`
- **AND** 그 밖: `vmware-sync`, `vmware-cutover`, `vmware-revert`, `vmware-cleanup`, `network-migrate`, `node-drain`, `node-upgrade`,
  `acme-order`, `apply`, 그리고 모든 `ceph-…`·`sdn-…` 종류

#### Scenario: 제한을 넘긴 복원

- **GIVEN** 실행기의 제한 시간을 0초로 줄였다
- **WHEN** 백업에서 새 VM을 복원한다
- **THEN** `backup-restore` Task는 `succeeded`로 끝난다

### Requirement: 재시작으로 끊긴 Task는 이어 하는 종류만 잇는다

실행기는 다시 뜰 때 자기 노드의 `running` Task를, `node-upgrade`·`node-package-install`·`node-update-prepare`·`node-rollback-check`·`network-migrate`·`backup-live-restore`·`vmware-sync`·`vmware-cutover`·
`vmware-revert`·`vmware-cleanup`·`san-prepare`이면 이어서 실행하고 그 밖의 종류면 실패로 끝내야 한다(SHALL).

#### Scenario: SAN 작업 중 데몬이 다시 뜬다

- **GIVEN** 이 노드에서 SAN 작업이 `running`이었다
- **WHEN** 데몬이 다시 뜬다
- **THEN** `san-prepare`는 준비 결과를 확인하고 `san-volume-group-create`는 이어서 실행하지 않는다

#### Scenario: 끊긴 VM 정지

- **GIVEN** `vm-stop` Task가 `running`인 채 orbivisord가 내려갔다
- **WHEN** orbivisord가 다시 뜬다
- **THEN** Task는 `failed`이고 오류는 `interrupted: orbivisord restarted while the task was running`이다
- **AND** `failure`는 `{"code": "task_interrupted", "retryable": true}`다

#### Scenario: 도는 업그레이드

- **GIVEN** `node-upgrade` Task가 `running`이고 업그레이드 유닛이 아직 돈다
- **WHEN** orbivisord가 다시 뜬다
- **THEN** Task는 `running`으로 남고 유닛을 다시 띄우지 않으며, 유닛이 성공하면 `succeeded`다

#### Scenario: 묶음 준비 또는 패키지 설치 도중 재시작

- **WHEN** 이 노드의 `node-update-prepare` 또는 `node-package-install` 작업이 `running`인 채 데몬이 다시 시작한다
- **THEN** `task_interrupted`로 끝내지 않고 이어서 실행한다

### Requirement: 실패는 원문과 원인 코드를 남긴다

실행기는 실패한 Task의 `status.error`에 오류 원문을 두고, 원인을 아는 실패면 `status.failure`에 원인 코드·값·다시 하면 되는지를 적으며,
코드가 여럿이면 마지막 오류에 남은 가장 안쪽의 것을 고르되 선언형 적용(`apply`)의 단계 실패는 단계의 코드만 남겨야 한다(SHALL).

#### Scenario: 여러 겹의 원인

- **GIVEN** 안쪽에서 `pool_full`, 그 바깥에서 `migration_target_refused`를 적은 실패다
- **WHEN** Task가 실패로 끝난다
- **THEN** `failure.code`는 `pool_full`이고 `failure.params.pool`은 그 풀의 이름이다

#### Scenario: 적용 단계의 실패

- **GIVEN** 적용의 한 단계가 안쪽에서 `backup_store_unavailable`을 적은 오류로 실패한다
- **WHEN** `apply` Task가 실패로 끝난다
- **THEN** `failure.code`는 `apply_step_failed`다

#### Scenario: 원인을 모르는 실패

- **WHEN** 원인 코드를 적은 곳이 없는 오류로 실패한다
- **THEN** `failure`는 없고 `error` 원문만 있다

### Requirement: 오프라인 노드의 시작하지 않은 Task는 유예 뒤 실패한다

리더는 노드가 오프라인으로 처음 보인 뒤 60초(`[janitor] offline_grace_secs`)가 지나도 오프라인이면 그 노드의 `pending` Task를
`node <id> is offline`과 원인 코드 `node_offline`으로 실패시키고, HA가 다른 노드로 옮긴 VM의 Task가 아니면 `running` Task는 그대로 두어야
한다(SHALL).

#### Scenario: 꺼진 노드에 걸린 Task

- **GIVEN** 노드 `node2`가 오프라인이고 VM `web`의 스냅샷 Task가 `node2`에 `pending`으로 있어 `web`의 조작이 409 `vm_busy`다
- **WHEN** 유예가 지난다
- **THEN** Task는 `failed`이고 `failure.code`는 `node_offline`, `failure.params.node`는 `node2`다
- **AND** `web`을 켤 수 있고, `node2`의 `running` Task는 `running`으로 남는다

#### Scenario: 다시 온라인이 되었다가 꺼진다

- **WHEN** 유예가 지나기 전에 노드가 온라인이 되었다가 다시 오프라인이 된다
- **THEN** 유예는 다시 오프라인이 된 때부터 잰다

#### Scenario: 유예 중에 리더가 바뀐다

- **WHEN** 노드가 오프라인으로 보인 지 40초 뒤에 다른 노드가 리더가 된다
- **THEN** 새 리더는 자기가 처음 본 때부터 60초를 다시 잰다

### Requirement: 제거된 노드의 끝나지 않은 Task는 바로 실패한다

리더는 `spec.node`가 노드 목록에도 클러스터 멤버십에도 없으면 유예 없이 그 노드의 `pending`·`running` Task를 `node <id> was removed`와 원인
코드 `node_removed`로 실패시켜야 한다(SHALL).

#### Scenario: 노드를 뺀 뒤

- **GIVEN** 빠진 노드에 `pending` Task와 `running` Task가 하나씩 있다
- **WHEN** 리더가 다음 확인을 돈다(기본 10초마다)
- **THEN** 두 Task 모두 `failed`이고 `failure.code`는 `node_removed`다

#### Scenario: 막 들어온 노드

- **WHEN** 멤버십에는 있지만 아직 노드로 등록하지 않은 노드의 Task가 있다
- **THEN** 끝내지 않는다

### Requirement: 끝난 Task는 7일과 1000개까지 남긴다

리더는 끝난 것을 처음 본 뒤 10분이 지난 Task 가운데 만든 지 7일(`[janitor] task_max_age_days`)이 넘었거나 끝난 Task가 1000개
(`[janitor] task_max_finished`)를 넘으면 오래된 순서로 초과분 중 보호 대상이 아닌 것을 지우고, 끝나지 않은 Task는 지우지 않아야 한다(SHALL).

#### Scenario: 최근에 디스크를 이동한 볼륨

- **WHEN** 개수 초과로 정리할 구간에 생성 후 24시간 이내에 있는 볼륨별 마지막 종료 `volume-move`가 있다
- **THEN** 그 작업은 건너뛴다. 초과분 밖에서 대신 지울 대상을 더 찾지 않는다
- **AND** 기간 초과에 따른 삭제와 종료 유예는 따로 적용한다. 보호 기간은 완료 시각이 아닌 생성 시각부터 센다

#### Scenario: 오래된 Task

- **GIVEN** 만든 지 8일 된 `succeeded`, 6일 된 `succeeded`, 30일 된 `pending`·`running` Task가 있다
- **WHEN** 끝난 것을 처음 본 뒤 10분이 지난다
- **THEN** 8일 된 Task만 지워진다

#### Scenario: 개수를 넘었다

- **GIVEN** 상한이 3개이고 끝난 Task 5개와 `pending` Task 하나가 있다
- **WHEN** 유예가 지난다
- **THEN** 오래된 2개가 지워지고 가장 최근 3개와 `pending` Task가 남는다

#### Scenario: 한꺼번에 많다

- **WHEN** 지울 Task가 200개를 넘는다
- **THEN** 한 번 확인할 때 200개까지만 지우고 나머지는 다음에 지운다

#### Scenario: 잘못된 설정

- **WHEN** `[janitor]`의 `task_max_age_days`나 `task_max_finished`에 0을, 또는 `task_max_age_days`에 36501을 적는다
- **THEN** orbivisord가 설정을 거절한다(`task_max_age_days`는 1~36500, `task_max_finished`는 1 이상)
- **AND** `tick_secs`나 `offline_grace_secs`가 0이어도 거절한다

### Requirement: 실패한 Task는 경보 이벤트가 된다

Task를 맡은 노드(위트니스 제외)는 Task가 `failed`로 끝나면, 조건이 `task_failed`이고 `ops`가 비었거나 그 종류를 담고 `nodes`가 비었거나 이
노드의 이름을 담은 켜진 규칙마다 이벤트 알림을 한 번만 보내야 한다(SHALL).

#### Scenario: 종류를 고르지 않은 규칙

- **GIVEN** 조건이 `{"kind": "task_failed"}`인 규칙이 있다
- **WHEN** `vm-start` Task가 `disk on fire`로 실패한다
- **THEN** 알림의 `state`는 `event`, `subject.kind`는 `task`, `subject.id`는 Task의 id이고 `detail`에 `disk on fire`가 있다
- **AND** orbivisord를 다시 시작해 그 Task를 다시 보아도 또 보내지 않는다

#### Scenario: 종류를 고른 규칙

- **GIVEN** `ops`가 `["vm-start"]`인 규칙이 있다
- **WHEN** `vm-stop` Task가 실패한다
- **THEN** 알리지 않는다

#### Scenario: 노드를 고른 규칙

- **GIVEN** `nodes`가 `["node1"]`인 `task_failed` 규칙이 있다
- **WHEN** `node2`가 맡은 Task가 실패한다
- **THEN** 알리지 않는다

### Requirement: CLI는 Task를 표와 JSON으로 보인다

CLI의 `task` 명령은 `task list`에서 Task마다 id·종류·대상 id·상태·오류를 `ID`·`OP`·`TARGET`·`STATE`·`ERROR` 열로, `task get`에서 Task 하나를
JSON으로 보여야 한다(SHALL).

#### Scenario: HA가 다시 켠 VM

- **WHEN** `task list`에 `vm-ha-recover` Task가 있다
- **THEN** `OP`는 `vm-ha-recover (from <멈춘 노드의 id>)`다
- **AND** 다른 종류는 종류 이름만 보인다

### Requirement: CLI는 만든 Task가 끝날 때까지 정한 시간만 기다린다

Task를 만들고 기다리는 CLI 명령은 0.2초마다 Task를 다시 읽어 성공하면 이어 가고 실패하면 `task <id> failed: <오류>`로 끝나며, 기본 15분
(오래 걸리는 종류는 명령마다 더 긴 시간)이 지나면 Task를 그대로 둔 채 기다리기만 그만두어야 한다(SHALL).

#### Scenario: 기다리는 시간이 지났다

- **GIVEN** 기본 시간을 쓰는 명령이 기다리는 Task가 15분 동안 `running`이다
- **WHEN** 15분이 지난다
- **THEN** 명령은 `task <id> did not finish in 15 minutes (state: running); is orbivisord running on node <node id>?`로 끝난다

#### Scenario: 더 긴 시간을 정한 명령

- **GIVEN** 24시간을 기다리는 마이그레이션 명령의 Task가 그동안 `running`이다
- **WHEN** 24시간이 지난다
- **THEN** 명령은 `stopped waiting for task <id> after 1440 minutes (state: running); it may still be running`으로 시작하는 오류로 끝나고
  `orbivisorctl task get <id>`로 보라고 알린다

#### Scenario: Task가 실패한다

- **WHEN** 기다리는 Task가 `failed`가 된다
- **THEN** 명령은 Task의 오류 원문을 담아 실패한다

### Requirement: 작업 화면은 거름을 주소에 남긴다

웹의 작업 화면(`/tasks`)은 새 Task부터 보이고, 상태(모두·진행 중·실패·내 것)와 종류·노드·요청자·기간(1시간·24시간·7일)·찾기로 거르며,
고른 거름을 주소 질의에 남겨야 한다(SHALL).

#### Scenario: 실패만 보기

- **WHEN** `/tasks?status=failed`를 연다
- **THEN** 실패한 Task만 보인다
- **AND** 예전 주소 `/tasks?failed=1`은 `status=failed`로 바뀐다

#### Scenario: 이어진 성공

- **GIVEN** 같은 종류·같은 요청자의 경고 없는 성공이 앞 Task와 60초 안에 이어진다
- **WHEN** "같은 작업 묶기"를 켠 채 본다
- **THEN** 한 줄로 묶이고, 펼치면 낱 Task가 보인다
- **AND** 실패, 도는 Task, 경고가 남은 성공은 묶지 않는다

### Requirement: 작업 서랍은 주소의 Task 하나를 보인다

웹은 어느 화면이든 주소에 `?task=<id>`가 있으면 그 Task의 종류·대상·노드·요청자·만든 때·시작·끝·진행률·오류 원문을 서랍에 보여야 한다(SHALL).

#### Scenario: 목록에서 연다

- **WHEN** 작업 화면에서 Task를 누른다
- **THEN** 주소가 `?task=<id>`가 되고 서랍에 오류 전문과 복사 단추, 대상 링크가 보인다

#### Scenario: 기다리다 끝난 Task

- **GIVEN** `finished_at`만 있고 `started_at`이 없는 Task다
- **WHEN** 서랍을 연다
- **THEN** 시작은 "시작하지 않음(기다리다 끝남)"의 뜻으로 보이고 걸린 시간은 보이지 않는다

#### Scenario: 원인 코드가 있는 실패

- **WHEN** `failure`가 있는 실패를 연다
- **THEN** 원인·까닭·할 일을 먼저 보이고 오류 원문은 접어 둔다

#### Scenario: 없는 Task

- **WHEN** 이미 지워진 Task의 id로 연다
- **THEN** 그 Task가 없다고 알린다

### Requirement: 서랍은 취소할 수 있는 종류에만 취소 단추를 둔다

웹의 작업 서랍은 종류가 `volume-move`, `vm-migrate`, `vm-ft-protect` 중 하나이고 상태가 `pending`이나 `running`인 Task에만 취소 단추를 두고, 요청을 보내는 중이거나
이미 취소를 요청한 Task면 단추를 흐리게 해야 한다(SHALL).

#### Scenario: 이중화를 시작하는 중이다

- **WHEN** 웹에서 `running` 상태의 `vm-ft-protect` Task를 연다
- **THEN** 취소 단추가 보이고 `vm-ft-disable`이나 `vm-ft-test-failover`에는 보이지 않는다

#### Scenario: 디스크 옮기기를 취소한다

- **GIVEN** 도는 `volume-move` Task의 서랍이 열려 있다
- **WHEN** 취소 단추를 누른다
- **THEN** 웹은 `POST /tasks/{key}/cancel`을 보내고, 받아들여지면 취소를 요청했다고 알린다
- **AND** Task에 레이블 `orbivisor.io/cancel`=`requested`가 있으면 단추는 눌리지 않는다

#### Scenario: 서버가 거절한다

- **WHEN** 복사 단계를 지난 Task라 서버가 409 `not_cancellable`로 답한다
- **THEN** 웹은 그 까닭을 알리고 단추를 다시 누를 수 있게 한다

#### Scenario: 다른 종류

- **WHEN** 도는 `vm-backup` Task의 서랍을 연다
- **THEN** 취소 단추가 없다

### Requirement: 웹은 그대로 다시 보낼 수 있는 실패에만 다시 하기를 둔다

웹은 실패한 `vm-start`·`vm-stop`·`vm-force-stop`·`vm-reboot`와 백업 작업이 만든 `vm-backup`에만, 그 VM이나 백업 작업이 남아 있고 요청할
권한(`vm.power`·`backup.job`)이 있으며 뒤에 같은 VM의 같은 묶음(전원 넷끼리, 백업끼리) Task가 없을 때, 알림 센터의 줄과 작업 서랍의 원인
설명에 다시 하기 단추를 보여야 한다(SHALL).

#### Scenario: 파라미터가 필요한 실패

- **WHEN** 실패한 `vm-migrate`나 `snapshot-create`를 본다
- **THEN** 다시 하기가 없다

#### Scenario: 뒤에 새 시도가 있다

- **GIVEN** VM `web`의 켜기가 실패한 뒤 새 전원 Task가 있다
- **WHEN** 옛 실패를 본다
- **THEN** 다시 하기가 없다
- **AND** `web`의 백업이 실패한 뒤 새 전원 Task만 있으면 백업의 다시 하기는 남는다

#### Scenario: 지금 상태로 막힌다

- **WHEN** 이미 켜진 VM의 실패한 `vm-start`나, 도는 중이거나 꺼 둔 백업 작업의 실패한 `vm-backup`을 본다
- **THEN** 단추는 보이되 눌리지 않고 까닭이 옆에 보인다

#### Scenario: 원인 코드가 없는 실패의 서랍

- **WHEN** `failure`가 없는 전원 실패의 서랍을 연다
- **THEN** 서랍에는 다시 하기가 없고 알림 센터의 줄에만 있다

#### Scenario: 먼저 고쳐야 하는 실패

- **WHEN** `failure.retryable`이 거짓인 전원 실패를 본다
- **THEN** 단추 이름이 "고친 뒤 다시 하기"의 뜻이다

### Requirement: 종의 숫자는 읽지 않은 눈여겨볼 일의 수다

웹의 머리줄 종은 사용자가 읽지 않은 실패한 Task, 울리는 `critical`·`warning` 경보, 자기가 요청해 30초 이상 걸려 성공한 Task의 수를 보이고
99를 넘으면 `99+`로 보여야 한다(SHALL).

#### Scenario: 일상 성공

- **WHEN** 1초 만에 끝난 VM 켜기가 성공한다
- **THEN** 숫자가 늘지 않는다

#### Scenario: 모두 읽음

- **WHEN** 알림 센터에서 "모두 읽음"을 누르고 화면을 다시 연다
- **THEN** 숫자는 0으로 남고, 같은 브라우저의 다른 탭도 따른다

#### Scenario: 도는 Task

- **WHEN** Task가 3초 이상 끝나지 않는다(`pending`으로 기다리는 것도 센다)
- **THEN** 숫자가 아니라 종 아래의 표시로 보인다

#### Scenario: 처음 보는 사용자

- **GIVEN** 이 브라우저에 읽음 기록이 없는 사용자이고, 지난 실패 Task 5개와 울리는 `warning` 경보 하나가 있다
- **WHEN** 웹을 연다
- **THEN** 숫자는 1이다(지난 Task는 읽은 것으로, 울리는 경보는 읽지 않은 것으로 본다)

#### Scenario: 모두 읽은 뒤에 울린 경보

- **GIVEN** 조건이 참이 되어 기다리는 중인 경보가 있을 때 "모두 읽음"을 눌렀다
- **WHEN** 그 경보가 울리기 시작한다
- **THEN** 시작 시각이 앞서도 읽지 않은 것으로 센다

#### Scenario: 하나만 읽는다

- **GIVEN** 읽지 않은 알림이 4개이고 알림 센터를 열었다(여는 것만으로는 줄지 않는다)
- **WHEN** 알림 하나를 누르거나 그 줄의 ✓를 누른다
- **THEN** 숫자가 3이 된다

### Requirement: 알림 센터는 진행 중·실패·최근을 나눠 보인다

웹의 알림 센터는 알림, 진행 중인 Task, 지난 24시간의 실패(5줄까지), 최근에 끝난 Task(같은 작업을 묶어 5줄까지), 경보를 이 차례로 보이고,
지난 24시간의 실패를 최근 칸에 다시 보이지 않아야 한다(SHALL).

#### Scenario: 경보의 표시 이름

- **WHEN** 알림 목록에서 울리는 경보를 본다
- **THEN** 기본 규칙은 조건의 번역 이름과 대상을 함께 표시한다. SDN 기본 항목과 이름만 같고 조건이 다른 사용자 규칙은 그 이름을 유지한다

#### Scenario: 알림 센터와 작업 상세의 폭을 따로 기억한다

- **WHEN** 알림 센터와 작업 상세의 왼쪽 가장자리를 끌어 폭을 바꾼다
- **THEN** 각각 `sheet.center`와 `sheet.task`에 마지막 폭을 저장한다. 움직인 뒤 포인터를 놓거나 끌기가 취소되어도 저장하며 움직이지 않으면 쓰지 않는다
- **AND** 두 번 누르면 해당 서랍의 폭만 지운다. 손잡이가 보일 때는 창 폭의 96% 이내로 제한한다. 작은 화면에서는 손잡이 없이 전체 폭으로 연다

#### Scenario: 실패와 반복된 성공

- **GIVEN** 도는 Task 하나, 방금 실패한 `vm-start` 하나, 1초 간격으로 이어진 켜기와 강제 정지의 성공이 15개씩, 그 앞에 한 시간
  간격의 재시작 성공 6개가 있다
- **WHEN** 알림 센터를 연다
- **THEN** 진행 중, 실패, 최근의 차례이고 실패한 `vm-start`는 실패 칸에만 있다
- **AND** 최근은 묶인 켜기 한 줄, 묶인 강제 정지 한 줄, 재시작 세 줄로 모두 5줄이다

#### Scenario: 더 많은 실패

- **WHEN** 지난 24시간의 실패가 5개를 넘는다
- **THEN** 새것 5개만 보이고, 칸의 링크는 `/tasks?status=failed&period=24h`로 간다

#### Scenario: 읽은 알림

- **GIVEN** 읽지 않은 알림 3개와 읽은 알림 20개가 있다
- **WHEN** 알림 칸을 본다
- **THEN** 읽지 않은 3개와 읽은 것 가운데 새것 9개로 12줄이 보인다
- **AND** 읽지 않은 것이 12개를 넘으면 읽지 않은 것만 모두 보인다

### Requirement: 화면 알림은 요청한 Task의 결과를 알린다

웹은 화면에서 요청해 받은 Task를 진행 중 알림으로 보이다가 끝나면 결과로 바꾸고, 실패와 경고가 남은 성공의 알림은 사용자가 닫을 때까지
남겨야 한다(SHALL).

#### Scenario: 실패

- **WHEN** 요청한 `vm-start`가 `no firmware`로 실패한다
- **THEN** 진행 중 알림이 오류를 담은 실패 알림으로 바뀌고 저절로 닫히지 않는다
- **AND** "보기"를 누르면 그 Task의 서랍이 열린다

#### Scenario: 알림 센터가 열려 있다

- **WHEN** 알림 센터가 열린 채 요청한 Task가 성공한다
- **THEN** 진행 중 알림도 성공 알림도 띄우지 않는다(실패는 띄운다)

#### Scenario: 정지한 VM을 다시 켠다

- **WHEN** 요청한 `vm-stop`이나 `vm-force-stop`이 성공한다
- **THEN** 성공 알림에 10초 동안 "다시 켜기"가 있고, 누르면 `POST /vms/{key}/actions/start`를 보낸다
- **AND** 그사이 VM이 켜졌으면 보내지 않고 까닭을 알린다

#### Scenario: 결과를 보기 전에 지워진 Task

- **WHEN** Task를 만든 뒤에 읽은 목록에 그 Task가 없다
- **THEN** 결과를 알 수 없다고 알린다

### Requirement: 단일 중앙 재구성은 SDN 작업으로 실행한다

Task는 `sdn-central-rebuild`를 SDN 구성 작업으로 분류하고 대상 노드에서 중앙 재구성 절차로 넘겨야 한다(SHALL).

#### Scenario: 하나뿐인 중앙이 사라진다

- **WHEN** 자동 관리자가 조건을 확인하고 SDN 리소스에 `SdnCentralRebuild`를 배정한다
- **THEN** 실행기는 `rebuild_central`에서 새 NB·SB 클러스터를 세운다. 대상과 교체 조건은 `sdn-two-node`에서 다룬다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| Task는 맡은 노드가 정해진 대기 상태로 만든다 | `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::TaskSpec` | `crates/orbivisor-api/tests/tasks.rs::tasks_created_while_runner_is_down_run_when_it_starts` `crates/orbivisor-types/src/task.rs::new_task_is_pending` | 시험 |
| Task에 요청자와 대상의 이름을 남긴다 | `crates/orbivisor-api/src/tasks.rs::label_task` `crates/orbivisor-api/src/audit.rs::requester` | `crates/orbivisor-api/tests/permissions.rs::token_cap_task_requester_and_console_revocation` | 시험 |
| 이미 일어난 일은 끝난 채 만드는 기록 Task로 남긴다 | `crates/orbivisor-types/src/task.rs::TaskStatus::record` `crates/orbivisor-api/src/ha.rs::finish` `crates/orbivisor-api/src/ha.rs::record_power_off` `crates/orbivisor-api/src/ha_health.rs::record_check` `crates/orbivisor-api/src/ha_health.rs::record_observe` `crates/orbivisor-api/src/flap.rs::record` `crates/orbivisor-api/src/cpu_baseline.rs::record` `crates/orbivisor-api/src/node_power.rs::record` `crates/orbivisord/src/checks.rs::record_bond` | `crates/orbivisor-api/tests/ha.rs::the_task_runner_does_not_run_a_record_task` `crates/orbivisor-types/src/task.rs::status_times_are_optional_and_carried_over` | 시험 |
| 모르는 노드가 있는 종류의 Task는 만들지 않는다 | `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/task.rs::needs_ceph_fs` `crates/orbivisor-api/src/ceph_fs.rs::create_fs` `crates/orbivisor-api/src/ceph_fs.rs::add_mds` `crates/orbivisor-api/src/ceph_fs.rs::remove_mds` `crates/orbivisor-api/src/ceph.rs::create_exclusive` `crates/orbivisor-types/src/task.rs::is_share` `crates/orbivisor-types/src/task.rs::needs_os_patching` | `crates/orbivisor-api/src/tasks.rs::vmware_and_export_tasks_need_every_node` `crates/orbivisor-types/src/task.rs::ceph_ops_are_tagged_by_kind` `crates/orbivisor-api/tests/ceph.rs::file_system_routes` `crates/orbivisor-api/tests/guest_patches.rs::an_install_takes_a_snapshot_patches_and_restarts` `crates/orbivisor-api/tests/ceph_tasks.rs::a_managed_shared_folder_is_a_subvolume` | 시험 |
| 목록은 볼 수 있는 Task만 준다 | `crates/orbivisor-api/src/resources.rs::list` `crates/orbivisor-api/src/resources.rs::LabelFilter` `crates/orbivisor-api/src/authz/mod.rs::filter_by` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` | 시험 |
| Task를 읽을 권한은 대상을 따른다 | `crates/orbivisor-api/src/authz/owners.rs::task` `crates/orbivisor-api/src/authz/owners.rs::around_task` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/resources.rs::lookup` | `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` `crates/orbivisor-api/tests/ft_api.rs::the_tasks_belong_to_the_vm` | 시험 |
| Task의 답은 비밀을 가린다 | `crates/orbivisor-api/src/volumes.rs::public_task` `crates/orbivisor-api/src/vms.rs::writes_vm` | `crates/orbivisor-api/tests/downloads.rs::downloads_an_iso_and_checks_its_sha256` `crates/orbivisor-api/tests/templates_api.rs::deploy_from_a_template_with_overrides` | 시험 |
| 실행기는 자기 노드의 Task만 실행한다 | `crates/orbivisor-api/src/tasks.rs::run` | — | 코드 |
| 시작 전에 끝났거나 지워진 Task는 실행하지 않는다 | `crates/orbivisor-api/src/tasks.rs::begin` `crates/orbivisor-api/src/janitor.rs::apply` | `crates/orbivisor-api/tests/snapshot_tasks.rs::task_failed_by_someone_else_before_it_starts_is_not_run` `crates/orbivisor-api/src/janitor.rs::failing_a_task_the_executor_started_meanwhile_is_rejected` | 시험 |
| 상태는 네 가지이고 시작·끝 시각과 진행률을 남긴다 | `crates/orbivisor-types/src/task.rs::TaskStatus` `crates/orbivisor-types/src/task.rs::TaskState` `crates/orbivisor-api/src/tasks.rs::set_status` | `crates/orbivisor-types/src/task.rs::status_times_are_optional_and_carried_over` `crates/orbivisor-api/tests/downloads.rs::shows_download_progress_and_takes_bodies_without_a_length` | 시험 |
| 같은 대상의 Task는 맡은 노드에서 차례로 돈다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::set_status` | `crates/orbivisor-api/tests/clones.rs::clone_fails_cleanly_when_the_source_is_gone` `crates/orbivisor-api/tests/snapshot_tasks.rs::force_stop_during_a_memory_snapshot_fails_it_and_removes_the_tag` `crates/orbivisor-api/tests/tasks.rs::a_task_deleted_while_running_does_not_block_its_queue` | 시험 |
| Task의 기본 제한 시간은 600초다 | `crates/orbivisor-api/src/tasks.rs::TaskRunnerConfig` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks/failure.rs::resolve` | `crates/orbivisor-api/src/tasks/failure.rs::executor_errors` | 시험 |
| 크기나 단계마다 한도가 따로 있는 종류에는 제한 시간을 두지 않는다 | `crates/orbivisor-api/src/tasks.rs` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-types/src/task.rs::is_ceph` `crates/orbivisor-types/src/task.rs::is_sdn` | `crates/orbivisor-api/tests/backup_tasks.rs::restore_makes_a_stopped_vm_from_the_backup` `crates/orbivisor-api/tests/vm_import_tasks.rs::imports_an_ova_into_a_stopped_vm` `crates/orbivisor-api/tests/clones.rs::a_clone_may_take_longer_than_the_task_timeout` | 시험 |
| 재시작으로 끊긴 Task는 이어 하는 종류만 잇는다 | `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks/failure.rs::INTERRUPTED` `crates/orbivisor-api/src/tasks/san.rs::prepare` | `crates/orbivisor-api/tests/tasks.rs::tasks_left_running_by_a_previous_opld_are_failed` `crates/orbivisor-api/tests/updates.rs::a_restarted_opld_keeps_watching_the_upgrade_unit` `crates/orbivisor-api/tests/network_migrate.rs::an_interrupted_migration_task_resumes` `crates/orbivisor-api/tests/vmware_sync.rs::a_restart_resumes_from_the_checkpoint_and_keeps_the_volumes` `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` | 시험 |
| 실패는 원문과 원인 코드를 남긴다 | `crates/orbivisor-api/src/tasks.rs::fail` `crates/orbivisor-api/src/tasks/failure.rs::resolve` `crates/orbivisor-api/src/tasks/failure.rs::coded_over` `crates/orbivisor-types/src/task_failure.rs::TaskFailure` | `crates/orbivisor-api/src/tasks/failure.rs::picks_the_innermost_code_still_in_the_error` `crates/orbivisor-api/src/tasks/failure.rs::coded_over_replaces_the_inner_codes` `crates/orbivisor-api/src/tasks/failure.rs::outside_a_task_nothing_is_recorded` | 시험 |
| 오프라인 노드의 시작하지 않은 Task는 유예 뒤 실패한다 | `crates/orbivisor-api/src/janitor.rs::decide` `crates/orbivisor-api/src/janitor.rs::offline_failure` `crates/orbivisord/src/config.rs::JanitorSection` | `crates/orbivisor-api/tests/janitor.rs::offline_node_tasks_fail_after_the_grace_and_free_the_vm` `crates/orbivisor-api/src/janitor.rs::coming_back_online_restarts_the_grace` | 시험 |
| 제거된 노드의 끝나지 않은 Task는 바로 실패한다 | `crates/orbivisor-api/src/janitor.rs::decide` `crates/orbivisor-api/src/janitor.rs::offline_failure` | `crates/orbivisor-api/tests/janitor.rs::removed_node_tasks_fail_at_once` `crates/orbivisor-api/src/janitor.rs::unfinished_tasks_of_a_removed_node_fail_at_once` | 시험 |
| 끝난 Task는 7일과 1000개까지 남긴다 | `crates/orbivisor-api/src/janitor.rs::expired_tasks` `crates/orbivisor-api/src/janitor.rs::TASK_DELETES_PER_TICK` `crates/orbivisord/src/config.rs::JanitorSection` `crates/orbivisord/src/config.rs::MAX_TASK_AGE_DAYS` | `crates/orbivisor-api/tests/janitor.rs::old_finished_tasks_go_and_unfinished_ones_stay` `crates/orbivisor-api/tests/janitor.rs::finished_tasks_over_the_limit_go_oldest_first` `crates/orbivisor-api/src/janitor.rs::just_finished_tasks_over_the_max_count_stay_for_the_grace` `crates/orbivisord/src/config.rs::janitor_section_sets_task_retention_but_not_to_zero` `crates/orbivisor-api/src/janitor.rs::the_last_disk_move_of_a_volume_stays_for_a_day` | 시험 |
| 실패한 Task는 경보 이벤트가 된다 | `crates/orbivisor-api/src/alerts/engine.rs::on_task` `crates/orbivisor-types/src/alert.rs::applies_to_op` `crates/orbivisor-types/src/alert.rs::applies_to_node` | `crates/orbivisor-api/tests/alerts.rs::a_restart_does_not_resend` `crates/orbivisor-api/tests/alerts.rs::sends_are_retried_and_rate_limited` | 시험 |
| CLI는 Task를 표와 JSON으로 보인다 | `crates/orbivisorctl/src/cli.rs::task_row` `crates/orbivisorctl/src/cli.rs::TaskCmd` | `crates/orbivisorctl/src/cli.rs::task_row_shows_where_ha_moved_the_vm_from` | 시험 |
| CLI는 만든 Task가 끝날 때까지 정한 시간만 기다린다 | `crates/orbivisorctl/src/client.rs::poll_task` `crates/orbivisorctl/src/client.rs::wait_task` `crates/orbivisorctl/src/client.rs::wait_task_watch` `crates/orbivisorctl/src/client.rs::TASK_WAIT` | `crates/orbivisorctl/src/client.rs::wait_task_for_gives_up_after_the_given_time` | 시험 |
| 작업 화면은 거름을 주소에 남긴다 | `web/src/tasks/TasksPage.tsx::TasksPage` `web/src/tasks/group.ts::groupTasks` `web/src/tasks/group.ts::matchesFilter` | `web/src/tasks/TasksPage.test.tsx` `web/src/tasks/group.test.ts` | 시험 |
| 작업 서랍은 주소의 Task 하나를 보인다 | `web/src/tasks/TaskDrawer.tsx::TaskDrawer` `web/src/tasks/TaskDrawer.tsx::TaskDetail` `web/src/tasks/center.ts::TASK_PARAM` | `web/src/tasks/TaskDrawer.test.tsx` | 시험 |
| 서랍은 취소할 수 있는 종류에만 취소 단추를 둔다 | `web/src/tasks/TaskDrawer.tsx::CancelButton` `web/src/tasks/TaskDrawer.tsx::CANCELLABLE` `crates/orbivisor-api/src/disk_move.rs::cancel_task` | — | 코드 |
| 웹은 그대로 다시 보낼 수 있는 실패에만 다시 하기를 둔다 | `web/src/tasks/retry.ts::retryOf` `web/src/tasks/retry.ts::retryGroup` `web/src/tasks/retry.ts::latestTasks` `web/src/tasks/useRetry.ts::useRetry` `web/src/tasks/failures/FailureExplain.tsx::FailureExplain` | `web/src/tasks/retry.test.ts` | 시험 |
| 종의 숫자는 읽지 않은 눈여겨볼 일의 수다 | `web/src/tasks/unread.ts::noticesOf` `web/src/tasks/unread.ts::firstRead` `web/src/tasks/unread.ts::isUnread` `web/src/tasks/unread.ts::markAllRead` `web/src/tasks/unread.ts::markRead` `web/src/tasks/unread.ts::useLongRunning` `web/src/layout/NotificationBell.tsx::NotificationBell` | `web/src/tasks/NotificationCenter.test.tsx` | 시험 |
| 알림 센터는 진행 중·실패·최근을 나눠 보인다 | `web/src/tasks/NotificationCenter.tsx::NotificationCenter` `web/src/tasks/NotificationCenter.tsx::RECENT_LIMIT` `web/src/tasks/NotificationCenter.tsx::FAILED_LIMIT` `web/src/tasks/NotificationCenter.tsx::FAILED_WINDOW_MS` `web/src/tasks/NotificationCenter.tsx::NOTICE_LIMIT` `web/src/components/ui/sheet.tsx::ResizableContent` `web/src/components/resize.tsx::Edge` `web/src/layout/NotificationBell.tsx` `web/src/tasks/TaskDrawer.tsx` `web/src/tasks/NotificationCenter.tsx` `web/src/dashboard/attentionItems.ts::alertRuleTitle` `web/src/components/resize.tsx::useSheetWidth` | `web/src/tasks/NotificationCenter.test.tsx` `web/src/components/resize.test.tsx` | 시험 |
| 화면 알림은 요청한 Task의 결과를 알린다 | `web/src/tasks/tasks.ts::trackTask` `web/src/tasks/tasks.ts::settleTasks` `web/src/tasks/TaskToasts.tsx::TaskToasts` | `web/src/tasks/tasks.test.tsx` | 시험 |
| 단일 중앙 재구성은 SDN 작업으로 실행한다 | `crates/orbivisor-types/src/task.rs::is_sdn` `crates/orbivisor-api/src/tasks/sdn.rs::perform` `crates/orbivisor-api/src/tasks/sdn.rs::rebuild_central` | `crates/orbivisor-api/tests/sdn_tasks.rs::central_rebuild_replaces_the_dead_one` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 게이트웨이 5종과 버킷 3종은 기능별로 생성 여부를 확인하고 `crates/orbivisor-api/src/tasks.rs::queue`는 대상별로 직렬화한다. 공통 서랍의 `center`·`task` 폭 조절과 이름별 저장을 새 구현에서 확인했다. 작은 화면과 실제 포인터 조작은 실기 미확인이다.

- **1100a375 대조** — 알림 센터와 작업 상세의 독립적인 폭 저장, 기본 경보의 표시 이름을 확인했다. 취소 경로는 코드로 대조했다.

- **439f0bb0 대조** — 공유 폴더 작업 5가지와 패치 작업 5가지의 공통 기능 검사를 분리했다. 작업 실행 시험과 생성 전 기능 분기를 대조했다. 모든 종류에서 구버전 거절을 각각 실행한 범위는 아니다.

- **419a61f6 대조** — 세 공개 경로는 직접 기능을 확인한 뒤 `create_exclusive`로 저장한다. 원격 MDS 추가와 재시작 하위 작업은 `create_task_with_id`에서 검사한다. 세 새 종류는 `perform`에서 Ceph 실행기에 넘긴다. MDS를 포함하는 기존 재시작 Task도 같은 기능을 요구한다.

- **이번 증분** — 계획 177·179의 실행 조건은 `vm-ft`와 `upgrade-rollback`에서 다룬다. 새 작업의 전체 기한 예외와 이중화 시작 취소 단추는 코드로 확인했다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-10-20-opl-node-core-design.md`와 계획 5가 Task 리소스와 노드의 실행기를 만들었다.
  - 설계 `docs/superpowers/specs/2026-10-27-robustness-design.md`와 계획 12가 리더의 정리(오프라인·제거된 노드의 Task)와 리비전을 건 상태
    쓰기를 더했다.
  - 코드 주석은 요청자·대상 이름과 시작·끝 시각, 원인 코드, 작업 서랍을 계획 77, 묶기와 거르기를 계획 85, 취소를 계획 121의 것으로 적는다.
    두 설계는 Task가 나오는 곳만 찾아 읽었고, 여기 적은 계획 문서의 본문(지도의 계획 45 포함)은 읽지 않았다.
- **문서와 코드의 차이**:
  - `web/src/tasks/tasks.ts::migrationPercent`의 주석 — 메모리 단계는 끝난 디스크 복사의 바이트를 그대로 둔다 — 서버는 5초마다 메모리로 보낸 바이트와 전체를 덮어쓴다
    (`crates/orbivisor-api/src/tasks/migrate.rs::report_memory`, 대장 `D-449`). 화면은 메모리 단계에 퍼센트를 보이지 않아 결과는 같다.
  - `docs/guide/web-ui.md` 알림 센터 — "최근 작업: 끝난 작업 10개와 실패 이유" — 코드는 최근 작업을 묶어 5줄, 지난 24시간의 실패를 따로 된
    칸에 5줄 보인다(`web/src/tasks/NotificationCenter.tsx`의 `RECENT_LIMIT`·`FAILED_LIMIT`).
  - 같은 절 — 알림은 "12줄까지" — 읽지 않은 것은 12개를 넘어도 모두 보이고, 12는 읽은 것을 채우는 한도다.
  - 같은 절 — 파라미터가 필요한 작업은 "설명 자체가 대상 화면 링크" — 설명을 누르면 그 Task의 서랍이 열리고 대상 링크는 서랍 안에 있다.
  - `docs/guide/web-ui.md` 목록 — 작업 목록은 "검색·정렬이 없다" — 작업 화면에는 찾기(`q`)가 있고 주소에 남는다(정렬은 없다).
  - `docs/guide/access.md` "작업 보존" — 작업 화면은 "50개씩 페이지로 나눠" 보인다 — 한 쪽은 창 높이에 맞는 줄 수이고 적어도 5줄이다
    (`web/src/tasks/TasksPage.tsx`의 `pageSize="fit"`). 같은 문장의 VM 상세 "기록" 탭은 확인하지 않았다.
  - 설계 `2026-10-20-opl-node-core-design.md` — 진행률과 로그를 WebSocket으로 보낸다 — Task에는 로그 칸이 없고 진행률(`status.progress`)만 있다.
  - `crates/orbivisor-types/src/task.rs`의 `TaskStatus::progress` 주석 — 진행률은 로컬 디스크를 복사하는 마이그레이션만 — 받기·가져오기·
    지우기 등 다른 종류도 적는다.
  - `crates/orbivisor-api/src/tasks.rs`의 `execute` 주석 — 이어 하는 것은 업그레이드만 — `start`는 열한 종류를 잇는다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 두 SAN 작업의 데몬 재시작과 전체 시간 제한 차이는 코드로 확인했다.
  - 묶음 준비·설치 재개와 컨테이너 생성 작업의 VM 등록 전후 권한 및 초안 가림은 코드에서 확인했다.
  - Task에 요청자와 대상의 이름을 남긴다: "사람이 시키지 않은 Task"(SDN 자동 관리 Task만 `sdn_auto.rs`가 본다), "대상을 지운 뒤".
  - 이미 일어난 일은 끝난 채 만드는 기록 Task로 남긴다: "기록으로만 쓰는 종류"는 HA 검사 기록만 `ha.rs`의 시험이 시각까지 본다.
  - 목록은 볼 수 있는 Task만 준다: "레이블로 거른다"(VM·볼륨 목록의 시험만 있다).
  - Task를 읽을 권한은 대상을 따른다: "주인을 따르는 종류"의 전체 목록, "새 VM이 아직 없다", "id와 이름"의 이름 찾기 규칙.
  - Task의 답은 비밀을 가린다: user-data(덮어쓰기 시험은 비밀번호와 vendor-data만 본다).
  - 상태는 네 가지이고 시작·끝 시각과 진행률을 남긴다: "시작하지 않고 끝난 Task", "경고를 남긴 성공"(웹이 경고로 보이는 것만 시험이 있다).
  - 같은 대상의 Task는 맡은 노드에서 차례로 돈다: "VM이 쓰는 볼륨의 늘리기", "줄이 없는 종류", 볼륨·VM 밖의 줄.
  - Task의 기본 제한 시간은 600초다: "줄에서 기다린 시간"과 기본값 600초는 코드로 확인했다. `executor_errors`는 시간 초과 문구에서 원인 코드로의 변환을 확인한다.
  - 크기나 단계마다 한도가 따로 있는 종류에는 제한 시간을 두지 않는다: "제한이 없는 종류"에서 복원과 VM 가져오기 밖의 종류.
  - 재시작으로 끊긴 Task는 이어 하는 종류만 잇는다: `node-rollback-check`, `vmware-revert`, `vmware-cleanup`. `vmware-cutover`는 끊긴 항목을 새 Task로 잇는 시험만 있고
    도는 Task를 실행기가 잇는 시험은 없다.
  - 오프라인 노드의 시작하지 않은 Task는 유예 뒤 실패한다: "유예 중에 리더가 바뀐다".
  - 끝난 Task는 7일과 1000개까지 남긴다: 상한 200개(시험은 더 작은 상한으로 본다).
  - 실패한 Task는 경보 이벤트가 된다: "노드를 고른 규칙".
  - CLI는 Task를 표와 JSON으로 보인다: `task get`. CLI는 만든 Task가 끝날 때까지 정한 시간만 기다린다: "기다리는 시간이 지났다"(기본 15분과 그
    문구), "Task가 실패한다".
  - 웹은 그대로 다시 보낼 수 있는 실패에만 다시 하기를 둔다: "원인 코드가 없는 실패의 서랍".
  - 종의 숫자는 읽지 않은 눈여겨볼 일의 수다: `99+`, 3초 경계. 알림 센터는 진행 중·실패·최근을 나눠 보인다: "더 많은 실패"의 5줄 한도,
    "읽은 알림". 화면 알림은 요청한 Task의 결과를 알린다: 10초.
  - 근거가 `코드`인 "실행기는 자기 노드의 Task만 실행한다"에서 "꺼진 동안 만든 Task"는 `crates/orbivisor-api/tests/tasks.rs`의 시험이 본다.
- **다루지 않는 것**:
  - `POST /tasks/{key}/cancel`과 `task cancel`의 판단과 권한 — `volume-move`, 마이그레이션의 취소 처리 — 줄에서 기다릴 때 `migration-admission`,
    디스크를 복사할 때 `local-disk-migration`
  - 종류마다의 실행·진행 단계·실패 뒤 정리 — 그 기능의 capability(`volumes`, `volume-import`, `vm-snapshots`, `backups`, `ceph-setup` 등)
  - 켜진 채 남은 LV를 시작할 때와 30분마다 끄기(`deactivate_idle_volumes`) — `shared-lvm`
  - Task가 바꾼 설정의 이력(출처 `task`, 만든 사용자, Task id) — `config-history`
  - HA가 옮긴 VM의 끝나지 않은 Task를 죽은 노드에서 끝내기(`running`도, 원인 코드 `ha_node_failed`) — `ha-recovery`
  - 리더의 정리가 함께 하는 만료된 세션·API 토큰 지우기 — `login-sessions`·`api-tokens`, 끝난 경보 무음 지우기 — `alerts`
  - Task 없이 남은 `pending` 볼륨 — `volumes`, `pending` 스냅샷과 예약 스냅샷의 오류 — `vm-snapshots`
  - 공유 디스크가 있는 VM·볼륨에 Task를 만들지 않기(409 `shared_disk`) — `shared-disks`
  - 상태 백업에서 되살린 Task를 돌리지 않고 끝내기, 복구 보류 중 리더의 정리 멈춤 — `cluster-restore`
  - Task의 실시간 변경 알림 — `watch-stream`, 노드가 오프라인인지의 판정 — `node-liveness`, 노드 빼기 — `cluster-membership`
  - 경보 규칙의 검증·조건 트리, 무음(맞는 무음이 있으면 실패 이벤트를 보내지 않는다)과 알림 보내기 — `alert-rules`, `alerts`, `notification-targets`
  - 요청의 감사 기록 — `audit-recording`, 실패의 원인 찾기 — `diagnose`, 홈의 최근 작업 카드 — `home-dashboard`, 실패 작업 묶음·지난 24시간·활동 화면 — `home-attention`, 메뉴의 실패 표시와 머리줄 배치 — `web-shell`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음. 번호는 `openspec/README.md` 6절의 차이 대장):
  - 결함 의심(Q-43·Q-70·Q-80·Q-158): 크기에 비례해 오래 걸리는 종류가 600초에 끊긴다. 지금 동작 — `volume-import`, `volume-import-pool-file`,
    `volume-delete`의 데이터 지우기, `volume-resize`, `vm-encrypt`·`vm-decrypt`는 제한이 없는 목록에 없다. 의심하는 까닭 — `execute`의 주석은 디스크 크기만큼 걸리는 일에 제한을 두지 않는다고 하고, 같은 일을 하는
    `volume-download`·`volume-copy`는 목록에 있다. Q-73은 일부만 겹친다: 크기를 먼저 적고 끊기면 되돌리지 않는 문제라, 제한을 없애도
    재시작으로 끊기면 남는다. 앵커 — `crates/orbivisor-api/src/tasks.rs::execute`.
  - 결함 의심(Q-38·Q-74·Q-179): 줄은 노드마다 따로라, 공유 풀의 볼륨 하나를 두 노드의 Task가 함께 다룰 수 있다. 의심하는 까닭 — `queue`의
    주석은 같은 디스크를 다루는 Task가 섞이면 안 된다고 한다. 앵커 — `crates/orbivisor-api/src/tasks.rs::queue`,
    `crates/orbivisor-api/src/tasks.rs::run`.
  - 결함 의심(Q-32·Q-90): 리더는 오프라인·제거된 노드의 Task를 끝내기만 하고, 그 Task가 만들던 볼륨·볼륨 스냅샷·옮긴 파일을 되돌리지 않는다.
    의심하는 까닭 — 같은 처지의 VM 스냅샷은 리더가 지운다. 앵커 — `crates/orbivisor-api/src/janitor.rs::decide`.
  - 결함 의심(Q-17·Q-170): VM·볼륨·백업이 대상인데 Task 주인 표에 없는 종류는 루트 `cluster.read`로 본다. `vm-encrypt`, `vm-decrypt`,
    `vm-move-cold`, `vm-fleet-migrate`, `vm-fleet-move`, `vm-guest-agent-update`, `volume-move`, `backup-convert`, `backup-copy`,
    `backup-live-restore`, `backup-api-session`이다. 폴더 사용자는 이 Task를 목록에서 못 보고 조회는 404다. 의심하는 까닭 — 표의 주석은 객체가
    없는 Task만 루트로 본다고 한다. 요구사항 "Task를 읽을 권한은 대상을 따른다"는 이 종류를 정하지 않는다. 앵커 —
    `crates/orbivisor-api/src/authz/owners.rs::task`. 노드가 대상인 `node-drain`·`node-standby`·`node-wake`도 표에 없어, 폴더의 `node.power`만 받은 사용자는 자기가 시작한 Task를
    읽지 못한다(대장 `Q-477`, 주인은 `node-standby`).
  - 결함 의심(Q-44·Q-72): 실패한 Task가 만들던 볼륨 지우기를 한 번만 해 본다. 의심하는 까닭 — 실행기가 시작할 때의 정리는 풀이 마운트되지
    않았거나 응답하지 않으면 60초마다 다시 해 본다. 같은 정리에서 나왔지만 뿌리가 다른 것이 Q-78이다(폴더로 돌려놓지 못한 원본 파일을
    지운다). 앵커 — `crates/orbivisor-api/src/tasks.rs::cleanup`, `crates/orbivisor-api/src/tasks.rs::retry_orphans`.
  - 결함 의심(새 항목): 노드 깨우기를 BMC·PDU·명령으로 하면 Task에 요청자와 대상 이름이 없다. 지금 동작 — 사용자가 요청해도 레이블 넷이 없어
    웹이 요청자를 알 수 없다. 의심하는 까닭 — 같은 요청이 WoL로 가면 레이블이 있고, `label_task`의 주석은 Task를 저장하기 바로 전에 부른다고
    한다. 코드로만 확인, 재현하지 않음. 앵커 — `crates/orbivisor-api/src/node_power.rs::record`,
    `crates/orbivisor-api/src/node_power.rs::attempt`.
  - 의문(새 항목): 폴더 권한만 있는 사용자는 VM을 지운 뒤 그 VM의 Task(실패한 것도)를 볼 수 없다. 지금 동작 — 대상 VM이 없으면 루트에 있는
    VM으로 본다. 주석이 그렇게 밝히지만, 지운 VM의 백업은 만든 때의 폴더를 따르고 이름 레이블은 지운 뒤에도 보이려고 둔 것이라 Task까지
    의도한 것인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/authz/owners.rs::vm`, `crates/orbivisor-api/src/authz/owners.rs::task`.
  - 의문(새 항목): 리더가 `node_offline`·`node_removed`로 실패시킨 Task는 `task_failed` 경보로 알려지지 않을 수 있다. 지금 동작 — 경보는 Task를
    맡은 노드만 평가한다. 제거된 노드는 평가하지 않고, 오프라인 노드는 돌아와 변경 기록을 이어 볼 수 있을 때만 알린다. 조건 트리 규칙은
    지난 한 시간에 끝난 Task를 다시 읽으므로 그 안에 돌아오면 본다. 노드가 평가한다는 것은 경보 엔진의 설계라 의도인지는 정하지 못했다.
    앵커 — `crates/orbivisor-api/src/alerts/engine.rs::on_task`, `crates/orbivisor-api/src/alerts/trees.rs::recent_tasks`.
  - 의문(새 항목): 웹에서 Task가 끝나기를 기다리는 화면은 기다리기 시작한 때부터 10분만 기다리고 `task <id> did not finish in time`으로
    그만둔다. 서버의 600초는 Task가 시작한 뒤부터 재므로, 줄에서 기다린 Task는 아직 도는데 화면이 먼저 그만둘 수 있다. 의도인지는 확인하지
    못했다. 앵커 — `web/src/tasks/tasks.ts::waitForTask`, `crates/orbivisor-api/src/tasks.rs::execute`.
- **증분 근거** — 직접 만든 Task 실행과 NB·SB ID 교체가 시험 범위다. 자동 배정은 `sdn-two-node`를 참조한다.
