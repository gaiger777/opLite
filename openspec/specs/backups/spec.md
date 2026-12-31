# backups

> 기준 main `419a61f6` (2026-12-30) · 도메인 protection · 계보 계획 27, 59, 68, 91, 103, 160, 175, 176, 177, 194 · 안내서 `docs/guide/backup.md#백업과-복원`, `docs/guide/backup.md#저장소로-백업과-복원`

## Purpose

VM 백업은 VM 하나의 디스크와 설정을 한 시점으로 떠서 백업 풀(디렉터리·NFS·CephFS)이나 백업 저장소에 담는다. VM을 지운 뒤에도 남으므로,
운영자가 바꾸기 전의 상태를 남기거나 잃은 VM을 되살릴 바탕으로 쓴다. 이 스펙은 백업을 만들고, 보고, 지우는 규칙을 다룬다.

## Requirements

### Requirement: 백업은 VM과 따로 남는다

API는 `backup` 리소스에 만든 때의 VM id(`spec.vm`)·이름(`spec.vm_name`)·스펙(`spec.vm_spec`)을 함께 적고, 그 VM을 지워도 백업을 남겨야 한다(SHALL).

#### Scenario: VM을 지운 뒤의 백업

- **GIVEN** VM `db`의 백업 `db-1`이 있고 그 백업의 Task가 끝났다
- **WHEN** VM `db`를 지우고 `GET /backups?vm=db`를 부른다
- **THEN** 백업 `db-1` 하나가 온다

### Requirement: 백업할 곳은 풀 하나나 저장소 하나다

API는 `POST /vms/{key}/backups`의 본문에서 `pool`과 `store` 가운데 정확히 하나만 받고, 그곳이 백업을 받을 수 없으면 백업을 만들지 않고
거절해야 한다(SHALL).

#### Scenario: 둘 다 주거나 둘 다 뺀다

- **WHEN** 본문이 `{"pool": "x", "store": "plain"}`이거나 `{}`인 요청을 보낸다
- **THEN** 둘 다 400 `invalid_request`다

#### Scenario: CephFS를 백업 대상으로 쓴다

- **GIVEN** 꺼진 VM의 디스크를 읽을 수 있는 노드에서 CephFS 풀 `files`가 준비됐고 `backups`가 켜져 있다
- **WHEN** 관리자가 `{"pool":"files"}`로 백업을 요청한다
- **THEN** 202로 Task를 받으며 실행기는 이 노드에서 마운트를 확인한 풀 루트를 쓴다

#### Scenario: 백업 풀이 아니다

- **WHEN** `backups`를 켜지 않은 풀 `plain`이나 없는 풀 `missing`을 `pool`로 준다
- **THEN** 400 `invalid_request`다

#### Scenario: 준비되지 않은 저장소

- **GIVEN** 저장소 `plain`의 단계가 `ready`가 아니다
- **WHEN** `{"store": "plain"}`으로 부른다
- **THEN** 409 `store_not_ready`다

#### Scenario: 저장소를 모르는 노드가 있다

- **GIVEN** 기능 `backup-store`를 알리지 않은 노드가 있다
- **WHEN** `store`를 준 요청을 보낸다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 자리 잡은 VM만 백업한다

API는 VM이 켜지거나 꺼지는 중이거나 마이그레이션·전원 Task가 끝나지 않았으면 409 `vm_busy`로, 라이브 복원 중이면 409 `vm_restoring`으로, 디스크의
볼륨이 아직 준비되지 않았으면 409 `volume_not_ready`로 백업을 거절해야 한다(SHALL).

#### Scenario: 켜지는 중인 VM

- **GIVEN** VM `web`의 단계가 `starting`이다
- **WHEN** 백업을 청한다
- **THEN** 409 `vm_busy`다

#### Scenario: 라이브 복원 중인 VM

- **GIVEN** VM의 라이브 복원이 끝나지 않았다
- **WHEN** 백업을 청한다
- **THEN** 409 `vm_restoring`이다

#### Scenario: 켜지 못한 VM

- **GIVEN** VM `web`의 `spec.power`는 `running`인데 켜기에 실패해 단계가 `failed`다
- **WHEN** 백업을 청한다
- **THEN** 409 `vm_busy`이고 문구는 `VM "web" is starting; try again when it has settled`다
- **AND** `web`을 꺼 `spec.power`가 `stopped`가 되면 단계가 `failed`여도 꺼진 VM으로 백업된다

#### Scenario: 템플릿용 에이전트 설치 중

- **WHEN** 같은 VM의 `vm-template-tools` 작업이 끝나기 전에 저장소 또는 풀을 지정해 백업을 요청한다
- **THEN** 409 `vm_busy`로 거절한다

### Requirement: 켜진 VM을 풀에 백업하려면 모든 디스크를 같은 방식으로 스냅샷할 수 있어야 한다

API는 꺼지지 않은 VM을 풀에 백업하는 요청에서 스냅샷할 수 없는 디스크가 있으면 일반 격리 컨테이너에는 409 `snapshot_unsupported`, 그 밖에는 409 `vm_running`으로, 디스크들의 스냅샷 방식이 섞였으면 409
`snapshot_unsupported`로 거절해야 한다(SHALL).

#### Scenario: 스냅샷할 수 없는 디스크

- **GIVEN** 켜진 VM `mixed`가 디렉터리 풀의 qcow2 볼륨 `root`와 raw 볼륨 `raw`를 쓴다
- **WHEN** 백업 풀 `backups`로 백업한다
- **THEN** 409 `vm_running`이고 문구에 디스크 `raw`와, VM을 끄거나 저장소로 백업하라는 안내가 있다

#### Scenario: 원본이 CephFS의 raw 디스크다

- **GIVEN** 켜진 VM의 일반 디스크 하나가 CephFS 풀의 raw 볼륨이다
- **WHEN** 백업 풀을 지정한다
- **THEN** 임시 스냅샷을 찍을 수 없어 409 `vm_running`이다
- **AND** 준비된 백업 저장소를 지정하면 이 디스크의 스냅샷 지원 여부는 검사하지 않는다

#### Scenario: 방식이 섞인 디스크

- **GIVEN** 켜진 VM이 디렉터리 풀의 qcow2 디스크와 LVM-thin 풀의 raw 디스크를 함께 쓴다
- **WHEN** 풀로 백업한다
- **THEN** 409 `snapshot_unsupported`이고 백업이 생기지 않는다

#### Scenario: 꺼진 VM

- **GIVEN** 앞의 두 VM을 껐다
- **WHEN** 같은 풀로 백업한다
- **THEN** 202다

#### Scenario: 저장소로 백업한다

- **GIVEN** 켜진 VM이 공유 LVM의 raw 디스크를 쓴다
- **WHEN** 준비된 저장소로 백업한다
- **THEN** 스냅샷을 쓰지 않으므로 이 까닭으로 거절되지 않는다

#### Scenario: 실행 중인 컨테이너의 루트가 디렉터리 풀에 있다

- **WHEN** 스냅샷을 제공하지 않는 `raw` 루트로 풀 백업과 저장소 백업을 요청한다
- **THEN** 일반 격리는 양쪽 모두 409 `snapshot_unsupported`이고 LVM-thin 또는 ZFS 풀을 안내한다
- **AND** 강한 격리는 풀 백업이 409 `vm_running`이고 저장소 백업은 이 검사를 받지 않는다

### Requirement: 백업 Task는 디스크와 백업할 곳을 함께 쓰는 노드에서 돈다

API는 백업 Task를 VM이 놓인 노드에 맡기고, VM이 꺼져 있고 놓인 노드가 없으면 모든 디스크를 읽고 백업할 곳을 쓸 수 있는 온라인 노드 가운데 이름이 가장
앞선 노드에 맡겨야 한다(SHALL).

#### Scenario: 놓인 노드가 없는 꺼진 VM

- **GIVEN** 노드 `a-node`와 `node1`이 공유 풀과 공유 백업 풀을 함께 쓴다
- **WHEN** 디스크가 공유 풀에 있고 놓인 노드가 없는 VM을 백업한다
- **THEN** Task의 `spec.node`는 `a-node`다

#### Scenario: 로컬 풀의 디스크

- **GIVEN** 디스크의 파일이 `node1`의 로컬 풀에 있다
- **WHEN** 놓인 노드가 없는 그 VM을 백업한다
- **THEN** Task의 `spec.node`는 `node1`이다

#### Scenario: 유지보수 중인 노드

- **GIVEN** 앞의 두 노드 가운데 `a-node`가 유지보수 중이지만 온라인이고 두 풀을 쓸 수 있다
- **WHEN** 디스크가 공유 풀에 있고 놓인 노드가 없는 VM을 백업한다
- **THEN** 노드 고르기는 유지보수를 보지 않으므로 Task의 `spec.node`는 `a-node`다

#### Scenario: 맡길 노드가 없다

- **GIVEN** 백업 풀 `only-a`는 `a-node`에서만 쓸 수 있고 디스크는 `node1`의 로컬 풀에 있다
- **WHEN** 그 풀로 백업한다
- **THEN** 409 `no_node`다

#### Scenario: VM의 노드에서 백업할 곳을 쓸 수 없다

- **GIVEN** VM이 `node1`에서 돌고 백업 풀 `far`의 노드 목록에는 `n2`만 있다
- **WHEN** 풀 `far`로 백업한다
- **THEN** 409 `pool_not_on_node`다(목록에는 있지만 준비되지 않았으면 409 `pool_unavailable`, 저장소면 409 `store_not_on_node`)

### Requirement: 백업 이름은 클러스터에서 하나다

API는 `name`을 주지 않은 백업에 VM 이름(47자까지)과 UTC 시각으로 `{VM 이름}-{yyyymmdd-HHMMSS}`를 붙이고, 같은 이름의 백업이 있으면 VM이 달라도 409
`name_taken`으로 거절해야 한다(SHALL).

#### Scenario: 이름을 주지 않는다

- **WHEN** 2026-10-27 05:07:09 UTC에 VM `web`을 이름 없이 백업한다
- **THEN** 이름은 `web-20261027-050709`다

#### Scenario: 다른 VM의 백업과 같은 이름

- **GIVEN** VM `web`의 백업 `before`가 있다
- **WHEN** VM `db`를 `"name": "before"`로 백업한다
- **THEN** 409 `name_taken`이다

#### Scenario: 이름 규칙에 어긋난다

- **WHEN** `name`이 `Bad Name`이거나 UUID 꼴이다
- **THEN** 400이다

### Requirement: 백업 요청은 대기 백업과 Task를 함께 만든다

API는 요청의 VM과 백업할 곳을 감사 설명에 적고, `pending` 백업과 그것을 채울 Task `vm-backup`을 만들어 202로 답하며, 그사이 백업할 곳이 없어졌거나 Task를
만들지 못하면 만든 백업을 거두어야 한다(SHALL).

#### Scenario: 풀로 백업한다

- **WHEN** `{"pool": "backups"}`로 `POST /vms/web/backups`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `vm-backup`, `spec.target`이 VM `web`의 id인 Task다
- **AND** `spec.op.backup`이 가리키는 백업은 `status.phase`가 `pending`이다

#### Scenario: 그사이 백업 표시를 껐다

- **GIVEN** 요청의 검사를 지난 뒤 백업을 만들기 전에 풀의 `backups`가 꺼졌다
- **WHEN** API가 백업을 만든 뒤 풀을 다시 본다
- **THEN** 만든 백업을 지우고 409 `pool_unavailable`로 답한다

#### Scenario: 감사 설명

- **WHEN** VM `web`을 `{"pool": "backups"}`로, 이어 `{"store": "offsite", "incremental": true}`로 백업한다
- **THEN** 감사 설명은 차례로 `backup create web → pool backups`와 `backup create web → store offsite (incremental)`이다
- **AND** VM과 백업할 곳을 찾은 뒤의 검사(409 `vm_busy` 등)에서 거절된 요청에도 같은 설명이 붙는다

### Requirement: 만들기는 VM의, 지우기는 백업의 권한이 든다

API는 백업 만들기에 그 VM의 `backup.create`를, `DELETE /backups/{key}`에 그 백업의 `backup.delete`를 요구해야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **GIVEN** 사용자의 역할이 `viewer`다
- **WHEN** VM `web`의 백업을 만들거나 백업 `b1`을 지운다
- **THEN** 둘 다 403 `forbidden`이고, `GET /backups`와 `GET /backups/b1`은 200이다

#### Scenario: 운영자

- **GIVEN** 사용자의 역할이 `operator`다
- **WHEN** 같은 백업을 만들고 지운다
- **THEN** 둘 다 202다

### Requirement: Task는 실행할 때의 VM을 담는다

노드는 백업 Task를 시작할 때 VM의 상태, 백업할 곳, 디스크를 다시 확인하고, 요청한 뒤에 VM의 이름이나 스펙이 바뀌었으면 지금 것을 백업에 적고
담아야 한다(SHALL).

#### Scenario: 이중화를 보호 중인 VM을 백업한다

- **GIVEN** `web`의 이중화 상태가 `protected`다
- **WHEN** `POST /vms/web/backups`로 풀 `bk`에 백업을 요청한다
- **THEN** 202로 받은 백업 Task가 이중화를 잠시 풀고 `paused`에 자기 Task ID를 남긴다
- **AND** 해당 작업이 끝나거나 사라지면 다시 보호를 시도한다. 사용자가 직접 푼 이중화는 자동으로 재개하지 않는다

#### Scenario: 기다리는 사이 VM의 폴더가 바뀌었다

- **GIVEN** VM `web`의 백업 Task가 줄에서 기다리는 동안 `web`을 폴더 A에서 폴더 B로 옮겼다(VM 고치기는 409 `vm_busy`지만 폴더 옮기기는 백업 Task를 보지 않는다)
- **WHEN** Task가 돈다
- **THEN** 백업의 `spec.vm_spec.folder`와 백업에 담긴 VM 스펙의 `folder`는 B다

#### Scenario: 기다리는 사이 백업 표시가 꺼졌다

- **GIVEN** 풀에 백업이 없을 때 검사를 지난 `backups` 끄기가 백업 만들기와 엇갈려, Task가 줄에서 기다리는 사이에 적용됐다(백업이 이미 있을 때 청한 끄기는 409 `pool_in_use`다)
- **WHEN** Task가 돈다
- **THEN** Task는 `does not store backups`로 실패한다

### Requirement: 켜진 VM의 풀 백업은 임시 스냅샷에서 읽는다

노드는 켜진 VM을 풀에 전체로 백업할 때 디스크마다 메모리 없는 임시 스냅샷을 찍어 그때의 내용을 읽고, 결과와 상관없이 그 스냅샷을 지우며, VM은 계속 돌게 두어야
한다(SHALL).

#### Scenario: 백업하는 동안 게스트가 쓴다

- **GIVEN** 임시 스냅샷을 찍은 뒤 게스트가 디스크 앞 64 KiB를 바꿨다
- **WHEN** 백업이 끝난다
- **THEN** 백업의 디스크에는 바꾸기 전 내용이 있고, VM은 `running`이며, 원본 디스크에 임시 스냅샷이 없다

#### Scenario: 멈춘 VM을 이어 실행하지 못한다

- **GIVEN** 블록 스냅샷을 찍느라 잠깐 멈춘 VM을 이어 실행하지 못했다
- **WHEN** 한 번 더 해 봐도 이어 실행되지 않는다
- **THEN** 디스크를 읽지 않고 임시 스냅샷을 지운 뒤 Task가 `cannot resume the VM after its temporary snapshot`으로 시작하는 오류로 실패하고 백업은 `failed`다

#### Scenario: 스냅샷이 쓸 자리가 없다

- **GIVEN** 켜진 VM의 디스크가 공유 LVM의 qcow2이고 볼륨 그룹에 스냅샷이 쓸 자리가 없다
- **WHEN** 풀로 백업한다
- **THEN** 요청이 507로 거절된다

### Requirement: 저장소 백업은 시점을 고정한 내보내기로 읽는다

노드는 디스크가 있는 켜진 VM을 저장소에 백업할 때 일반 격리 컨테이너는 임시 스냅샷 뒤 재개에 성공해야 그 스냅샷에서 읽고 나머지는 시점을 고정한 내보내기를 열어 읽고 커밋한 뒤 닫으며, 꺼진 VM은 비트맵으로 거르지 않고 0으로 알려진 청크를 뺀 모든
청크를 읽어야 한다(SHALL).

#### Scenario: 임시 스냅샷 뒤 컨테이너 재개에 실패한다

- **GIVEN** 디스크가 있는 일반 격리 컨테이너의 임시 스냅샷을 찍었다
- **WHEN** 재개와 추가 재시도가 모두 실패한다
- **THEN** 볼륨을 읽거나 백업을 쓰지 않고 임시 스냅샷을 정리한 뒤 재개 오류로 실패한다
- **AND** 임시 스냅샷 삭제에 실패하면 경고를 남긴다

#### Scenario: 켜진 VM

- **GIVEN** VM이 돌고 저장소 `st`가 준비됐다
- **WHEN** 그 VM을 `st`에 백업한다
- **THEN** 백업은 `ready`가 되고, 끝난 뒤 열려 있는 내보내기가 없다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM을 `st`에 백업하고 새 VM으로 되살린다
- **THEN** 새 디스크의 내용은 원본과 같다

#### Scenario: 일반 격리의 루트는 비트맵으로 추적하지 않는다

- **WHEN** LVM-thin 풀에서 실행 중인 일반 컨테이너에 `store: st`, `incremental: true`를 준다
- **THEN** 변경 블록 추적 없이 전체를 읽도록 `full_reason`에 `changed blocks of a container are not tracked`를 기록한다
- **AND** `freeze`, `pause`, `resume`, `thaw` 순으로 시점을 잡고 볼륨 읽기가 실패해도 임시 스냅샷을 지운다

### Requirement: 저장소 백업은 옛 블록 사본의 공간이 모자라면 시작하지 않거나 멈춘다

노드는 켜진 VM의 저장소 백업에서 시점을 고정한 내보내기를 쓸 때 옛 블록 사본을 둘 디렉터리에 `[backup] fleece_reserve_min_mib`(기본 2048)와 디스크 가상 크기 합의 10% 가운데 큰 쪽이 비어 있지 않으면
읽기를 시작하지 않고, 읽는 동안 1초마다 남은 공간을 봐 `fleece_min_free_mib`(기본 1024)보다 적으면 내보내기를 떼어, 게스트의 쓰기는 막지 않고 백업만 실패시켜야 한다(SHALL).

#### Scenario: 디스크 크기 합의 10%가 더 크다

- **GIVEN** 설정은 기본값이고 디스크 가상 크기의 합이 30 GiB인 켜진 VM의 상태 디렉터리에 2.5 GiB가 비어 있다
- **WHEN** 저장소로 백업한다
- **THEN** 3 GiB가 필요하므로 디스크를 읽지 않고 Task와 백업이 `failed`가 되며, 오류에 `cannot freeze the disks for the backup`이 있다

#### Scenario: 디스크가 작은 VM

- **GIVEN** 설정은 기본값이고 디스크 가상 크기의 합이 10 GiB인 켜진 VM의 상태 디렉터리에 1.5 GiB가 비어 있다
- **WHEN** 저장소로 백업한다
- **THEN** 10%는 1 GiB지만 2 GiB가 필요하므로 백업이 `failed`가 되고, 오류에 `not enough scratch space for fleecing`이 있다

#### Scenario: 읽는 동안 공간이 줄었다

- **GIVEN** 기본값으로 저장소 백업이 디스크를 읽고 있고, 게스트가 덮어쓴 옛 블록이 쌓여 남은 공간이 900 MiB가 됐다
- **WHEN** 노드가 다음 1초의 확인을 한다
- **THEN** 내보내기를 떼어 읽기가 실패하고 백업은 `failed`가 되며, 게스트의 쓰기는 계속 성공한다

### Requirement: 매니페스트는 맨 나중에 쓴다

노드는 풀 백업을 `{풀 루트}/backups/{백업 id}/`의 디스크마다 qcow2 파일 `disk{i}.qcow2`(암호화하지 않은 디스크의 전체 백업만 압축)로, 저장소 백업을 청크, 설정·펌웨어,
디스크의 인덱스의 차례로 쓰고, 어느 쪽이든 매니페스트를 맨 나중에 쓴 뒤에만 백업을 `ready`로 바꿔야 한다(SHALL).

#### Scenario: 디스크 둘인 꺼진 VM

- **GIVEN** 디스크가 4 MiB qcow2와 2 MiB raw이고 UEFI 변수가 있는 꺼진 VM을 공유가 아닌 풀에 백업했다
- **WHEN** 디렉터리와 백업을 본다
- **THEN** 파일은 `disk0.qcow2`, `disk1.qcow2`, `manifest.json`, `vars.fd`뿐이고 매니페스트의 `version`은 1이다
- **AND** `status.disks`의 `virtual_bytes`는 4 MiB와 2 MiB이고 `stored_bytes`는 파일의 크기이며, `status.node`는 파일을 쓴 노드다

#### Scenario: 디스크를 읽다가 실패한다

- **WHEN** 저장소 백업이 둘째 디스크를 읽다가 오류가 난다
- **THEN** 저장소에 그 백업의 매니페스트가 없고 백업은 `failed`다

#### Scenario: 디스크가 없는 VM

- **GIVEN** 켜진 VM `cdonly`에 디스크가 없다
- **WHEN** 풀이나 저장소로 백업한다
- **THEN** 스냅샷이나 내보내기 없이 설정과 펌웨어, 매니페스트만 쓰고 백업은 `ready`, `status.disks`는 빈 배열이다

#### Scenario: 오래 걸린 백업의 시각

- **GIVEN** 03:00에 임시 스냅샷을 찍은 풀 백업이 디스크를 내보내는 데 70분이 걸렸다
- **WHEN** 백업이 `ready`가 된다
- **THEN** `status.created_at`은 끝난 04:10이 아니라 디스크를 내보내기 전인 03:00 무렵이다(저장소 백업도 디스크를 읽기 전의 시각이다)

### Requirement: 저장소 백업은 읽고 쓴 양을 남긴다

노드는 저장소 백업의 `status.store_stats`에 디스크의 가상 크기 합(`logical_bytes`), 읽은 바이트(`read_bytes`), 새로 쓴 청크 수와 저장한 바이트(`new_chunks`·`new_bytes`),
다시 쓰지 않은 청크 수(`reused_chunks`), 모두 0인 청크 수(`zero_chunks`)를 적어야 한다(SHALL).

#### Scenario: 첫 백업

- **GIVEN** 12 MiB 디스크의 4 MiB 청크 셋 가운데 둘에 서로 다른 내용이 있고 하나는 모두 0이다
- **WHEN** 빈 저장소에 백업한다
- **THEN** `logical_bytes`는 12 MiB, `new_chunks`는 2, `zero_chunks`는 1이다

#### Scenario: 내용이 같은 두 번째 백업

- **WHEN** 같은 디스크를 한 번 더 백업한다
- **THEN** `new_chunks`는 0이다

### Requirement: 펌웨어 상태를 함께 담는다

노드는 VM의 UEFI 변수와 TPM 상태를 백업에 함께 담고, 꺼진 VM의 기록된 TPM 상태를 얻지 못하면 TPM 없이 담지 않고 Task를 실패시켜야 한다(SHALL).

#### Scenario: TPM이 있는 VM

- **WHEN** TPM 상태가 있는 VM을 풀에 백업한다
- **THEN** 디렉터리에 권한 0600인 `tpm2-00.permall`이 있고 `status.tpm_state`가 참이다

#### Scenario: TPM 상태를 가진 노드에 닿지 못한다

- **GIVEN** 꺼진 VM의 TPM 상태를 가진 노드가 클러스터에서 닿지 않는다
- **WHEN** 백업한다
- **THEN** Task가 실패하고, 오류에 TPM을 비우는 명령 `vm firmware reset <VM> --tpm`이 있다

### Requirement: 게스트 파일 시스템을 얼리지 못해도 백업은 성공한다

노드는 켜진 VM의 `guest_agent.freeze_fs`가 켜져 있으면 시점을 잡는 앞뒤로 게스트 파일 시스템을 얼렸다 녹이고, 얼리지 못했으면 백업을 끝낸 뒤 Task에 경고를 남겨야
한다(SHALL).

#### Scenario: 게스트가 얼리지 못한다

- **GIVEN** `freeze_fs`가 켜져 있고 게스트 에이전트가 얼리기를 실패로 답한다
- **WHEN** 켜진 VM을 백업한다
- **THEN** 백업은 `ready`, Task는 `succeeded`이고 Task의 `status.error`에 `guest agent did not freeze file systems (…); the snapshot is crash-consistent`가 있다

#### Scenario: 블록 스냅샷으로 뜨는 디스크

- **GIVEN** 디스크가 LVM-thin 풀에 있다
- **WHEN** `freeze_fs`가 켜진 VM을 풀에 백업한다
- **THEN** VM이 응답하면 멈추기 전에 얼리고 스냅샷을 찍고 재개한 뒤 녹인다
- **AND** 실행 중인 VM의 디스크 백업은 동결 전 훅 성공까지 확인하면 `status.consistency=app`, 일반 동결은 `file-system`, 동결 없이 찍으면 `crash`다

### Requirement: 암호화 디스크의 풀 백업은 같은 키로 암호화한 파일이다

노드는 암호화 볼륨을 풀에 백업할 때 그 볼륨의 키로 암호화한 qcow2 파일을 쓰고, 감싼 키의 사본을 백업의 디스크 기록에 남겨야 한다(SHALL).

#### Scenario: 암호화 볼륨

- **GIVEN** 암호화 볼륨 `sec`에 알아볼 수 있는 내용을 썼다
- **WHEN** 그 VM을 풀에 백업한다
- **THEN** `disk0.qcow2`는 암호화된 이미지이고 그 내용의 평문이 파일에 없으며, `sec`의 키로 읽으면 원래 내용이다
- **AND** `status.disks[0].encryption.shared_from`은 `sec`의 id다

### Requirement: 암호화 VM을 평문 저장소에 담으면 알린다

노드는 `spec.encryption`이 있는 VM을 암호화하지 않은 저장소에 백업하면 막지 않고, 청크가 평문이라는 경고를 Task에 남겨야 한다(SHALL).

#### Scenario: 평문 저장소

- **GIVEN** VM `vault`는 암호화 VM이고 저장소 `plain`은 암호화하지 않았다
- **WHEN** `vault`를 `plain`에 백업한다
- **THEN** 백업은 `ready`이고 Task의 `status.error`에 `encrypted VM backed up to unencrypted backup store "plain": its chunks are plaintext`가 있다

### Requirement: 실패한 백업은 흔적을 지우고 까닭과 함께 남는다

노드는 백업 Task가 실패하거나 orbivisord의 재시작으로 끊기면 쓰던 파일과 저장소의 스냅샷 객체를 지우고, 백업을 `failed`로 바꿔 `status.error`에 까닭을 남겨야
한다(SHALL).

#### Scenario: 디스크를 읽지 못한다

- **WHEN** 풀 백업의 Task가 볼륨 `root`를 읽지 못한다
- **THEN** Task와 백업의 오류가 같고 `cannot back up volume "root"`가 들어 있으며, 백업 디렉터리가 없다
- **AND** 그 백업은 `DELETE /backups/{key}`로 지울 수 있다

#### Scenario: orbivisord가 다시 떴다

- **GIVEN** 백업 디렉터리에 쓰다 만 파일이 있고 Task는 `running`이다
- **WHEN** 노드의 orbivisord가 다시 뜬다
- **THEN** Task는 `failed`, 백업은 `interrupted`로 시작하는 오류와 함께 `failed`이고 디렉터리는 없다

#### Scenario: 저장소 백업 중에 orbivisord가 다시 떴다

- **GIVEN** 켜진 VM의 저장소 백업 Task가 `running`이다
- **WHEN** 노드의 orbivisord가 다시 뜬다
- **THEN** VM에 남은 내보내기를 닫고, 저장소의 `committing`에서 그 백업을 빼고, 저장소에 쓴 그 백업의 객체를 지운 뒤 백업을 `failed`로 바꾼다

#### Scenario: 백업 풀이 가득 찼다

- **WHEN** 디스크를 백업 풀에 쓰다가 공간이 모자라 실패한다
- **THEN** Task의 원인 코드는 `backup_pool_full`이고 인자에 풀과 노드의 이름이 있다

### Requirement: VM으로 거른 목록은 이름으로 남은 백업도 준다

API는 `GET /backups`에 `vm`을 주면 id일 때 그 VM의 백업만, 이름일 때 지금 그 이름인 VM의 백업과 그 이름으로 만들었던 백업을 함께 주어야 한다(SHALL).

#### Scenario: 같은 이름으로 VM을 다시 만들었다

- **GIVEN** VM `web`의 백업 `old`를 남기고 VM을 지운 뒤 새 VM `web`을 만들어 백업 `new`를 떴다
- **WHEN** `GET /backups?vm=web`을 부른다
- **THEN** `new`와 `old`가 온다
- **AND** 새 VM의 id로 거르면 `new`만 온다

#### Scenario: 모르는 이름

- **WHEN** `GET /backups?vm=nobody`를 부른다
- **THEN** 200이고 `items`는 빈 배열이다

### Requirement: 백업이 보이는 범위는 VM을 따른다

API는 백업을 그 VM을 볼 수 있는 사용자에게만 보이고, VM이 지워졌으면 만든 때의 폴더로 판단해야 한다(SHALL).

#### Scenario: 폴더 하나만 받은 사용자

- **GIVEN** 사용자가 폴더 A의 권한만 있고, A에 있는 VM의 백업 `bk-a1`, A에 있다가 지워진 VM의 백업 `bk-gone-a`, 폴더 B에 있는 VM의 백업 `bk-b1`이 있다
- **WHEN** `GET /backups`를 부른다
- **THEN** `bk-a1`과 `bk-gone-a`만 온다

#### Scenario: 볼 수 없는 백업을 읽는다

- **WHEN** 같은 사용자가 `GET /backups/bk-b1`을 부른다
- **THEN** 404 `not_found`다

### Requirement: 응답은 백업에 담긴 비밀을 가린다

API는 `GET /backups`와 `GET /backups/{key}`의 답에서 백업에 담긴 VM 스펙의 cloud-init 비밀번호와 `user_data`를 가리고, 디스크와 VM의 감싼 키를 빼며, 그 VM의 `vm.config`가 없는 사용자에게는
`vendor_data`도 가려야 한다(SHALL).

#### Scenario: cloud-init 비밀번호

- **GIVEN** 비밀번호를 정한 VM `web`의 백업 `b1`이 있다
- **WHEN** 관리자가 `GET /backups`, `GET /backups?vm=web`, `GET /backups/b1`을 부른다
- **THEN** 셋 다 비밀번호의 해시가 없고 가림 글자가 있다

#### Scenario: 암호화 디스크의 키

- **WHEN** 암호화 디스크가 든 백업을 읽는다
- **THEN** `status.disks[0].encryption`에는 `provider`, `kek_id`, `shared_from`만 있다

### Requirement: 다른 Task가 쓰는 백업은 지우지 않는다

API는 백업을 만들거나, 되살리거나, 지우거나, 원격으로 보내거나, 저장소로 옮기거나 복사하거나, 그 백업을 골라 검증하는 Task가 끝나지 않았으면 지우기를 409
`backup_busy`로 거절해야 한다(SHALL).

#### Scenario: 만드는 중인 백업

- **GIVEN** 백업 `b1`의 `vm-backup` Task가 끝나지 않았다
- **WHEN** `DELETE /backups/b1`을 부른다
- **THEN** 409 `backup_busy`다

#### Scenario: 이미 지우는 중이다

- **GIVEN** 백업 `b1`의 `backup-delete` Task가 끝나지 않았다
- **WHEN** 다시 `DELETE /backups/b1`을 부른다
- **THEN** 409 `backup_busy`다

### Requirement: 다른 것이 딛고 선 백업은 지우지 않는다

API는 실패하지 않은 증분 백업의 부모이거나, 만드는 중인 저장소 백업의 `status.base`이거나, 파일 복원 세션이 열린 백업의 지우기를 409 `backup_in_use`로 거절하고,
`force`를 주면 파일 복원 세션만 닫고 이어 가야 한다(SHALL).

#### Scenario: 증분 백업의 부모

- **GIVEN** 백업 `b1`을 부모로 둔 백업이 만드는 중인 것, `ready`인 것, `failed`인 것 하나씩 있다
- **WHEN** `DELETE /backups/b1`이나 `DELETE /backups/b1?force=true`를 부른다
- **THEN** 409 `backup_in_use`이고 문구는 `backup "b1" is the parent of 2 incremental backup(s); delete them first`다

#### Scenario: 만드는 중인 저장소 백업의 base

- **GIVEN** `pending`인 저장소 백업 `c1`의 `status.base`가 `f1`이다
- **WHEN** `DELETE /backups/f1`을 부른다
- **THEN** 409 `backup_in_use`다

#### Scenario: 파일 복원 세션을 닫고 지운다

- **GIVEN** 백업 `web-1`에 파일 복원 세션이 열려 있고 딛고 선 다른 백업은 없다
- **WHEN** `DELETE /backups/web-1?force=true`를 부른다
- **THEN** 202이고 세션이 닫히며 백업이 지워진다

#### Scenario: 거절할 지우기는 세션을 닫지 않는다

- **GIVEN** 세션이 열린 백업 `web-1`이 증분 백업 `web-2`의 부모다
- **WHEN** `force`로 지운다
- **THEN** 409 `backup_in_use`이고 세션은 `ready` 그대로다

### Requirement: 지우기 Task는 파일이 있는 노드에서 돈다

API는 `DELETE /backups/{key}`에 Task `backup-delete`를 만들어 202로 답하되, 공유가 아닌 풀의 백업은 파일을 쓴 노드(`status.node`)에, 그 밖의 백업은 그 풀이나 저장소를 쓸 수
있는 노드에 맡기고, 맡길 수 없으면 409로 거절해야 한다(SHALL).

#### Scenario: 로컬 풀의 백업

- **GIVEN** 백업 `b1`의 `status.node`가 `n2`이고 요청을 받은 노드도 그 풀을 쓸 수 있다
- **WHEN** `DELETE /backups/b1`을 부른다
- **THEN** 202이고 Task의 `spec.node`는 `n2`다

#### Scenario: 파일을 쓴 노드가 오프라인이다

- **GIVEN** `n2`가 오프라인이다
- **WHEN** 같은 백업을 지운다
- **THEN** 409 `node_offline`이다

#### Scenario: 풀이나 저장소가 이미 없다

- **GIVEN** 백업의 풀 리소스가 없다(백업이 남은 풀과 저장소의 지우기는 409라 보통은 생기지 않는다)
- **WHEN** 백업을 지운다
- **THEN** 202이고 요청을 받은 노드의 Task가 기록만 지운다

### Requirement: `force`는 지우기를 맡길 수 없을 때만 기록을 지운다

API는 `DELETE /backups/{key}?force=true`에서 지우기를 맡길 수 없을 때만 Task 없이 기록을 지워 200과 파일이 남는다는 문구로 답하고, 맡길 수 있으면 보통 지우기처럼 202로
답해야 한다(SHALL).

#### Scenario: 풀이 준비되지 않은 노드

- **GIVEN** 파일을 쓴 노드 `n2`에서 풀 `backups`가 준비되지 않았다
- **WHEN** `DELETE /backups/b1`을 부르고, 이어 `?force=true`로 부른다
- **THEN** 첫 요청은 409 `pool_unavailable`이고 백업은 그대로다
- **AND** 둘째 요청은 200이고 `message`에 `files are left in storage pool "backups"`가 있으며 백업과 지우기 Task가 없다

### Requirement: 지우기 Task는 파일을 지운 뒤에 기록을 지운다

노드는 지우기 Task를 시작할 때 끝나지 않은 `backup-restore` Task, 이 백업을 라이브 복원하는 VM, 잠금, 이 백업을 딛고 선 증분(풀)이나 만드는 중인 백업(저장소)이 있으면
실패시키고, 파일이나 저장소의 스냅샷을 지운 뒤에만 기록을 지우며, 다른 노드의 파일이 여기에 없는 것을 이미 지운 것으로 보지 않아야 한다(SHALL).

#### Scenario: 그사이 복원이 시작됐다

- **GIVEN** 다른 노드에서 같은 백업의 `backup-restore` Task가 돈다
- **WHEN** 지우기 Task가 돈다
- **THEN** Task는 `backup is being restored`로 실패하고 파일과 기록이 남는다

#### Scenario: 파일이 다른 노드에 있다

- **GIVEN** 백업의 `status.node`는 `n2`인데 지우기 Task가 `node1`에서 돌고 `node1`에는 그 디렉터리가 없다
- **WHEN** Task가 돈다
- **THEN** Task가 실패하고 기록이 남는다

#### Scenario: 지우다가 끊겼다

- **GIVEN** `node1`이 쓴 풀 백업의 디렉터리를 지운 뒤 기록을 지우기 전에 Task가 끊겨 기록만 남았다
- **WHEN** 같은 백업을 다시 지운다
- **THEN** 202이고, `node1`의 Task는 디렉터리가 이미 없어도 성공하며 기록이 지워진다

#### Scenario: 저장소 백업

- **WHEN** 저장소 백업 `b1`을 지운다
- **THEN** 저장소에서 `b1`의 매니페스트가 없어지고 기록이 지워지며, 같은 청크를 쓰는 뒤 백업은 그대로 되살릴 수 있다

### Requirement: CLI의 만들기와 지우기는 끝을 기다린다

CLI는 `orbivisorctl backup create`와 `orbivisorctl backup delete`에서 Task가 끝나기를 기다린 뒤 결과를 한 줄로 알리고, 기록만 지웠으면 서버의 문구를, 지우기 Task에 경고가
남았으면 그 경고를 보여야 한다(SHALL).

#### Scenario: 이름을 준 풀 백업

- **WHEN** `orbivisorctl backup create web --pool bk --name nightly`를 돌린다
- **THEN** Task가 끝난 뒤 `backup nightly of vm web created`를 찍는다

#### Scenario: 저장소 백업

- **WHEN** `--store st`로 백업한다
- **THEN** 그 줄 끝에 `: new <새로 쓴 크기> of <가상 크기>`가 붙는다

#### Scenario: 원격 사본을 지우지 못했다

- **WHEN** `backup delete b1`의 Task가 경고와 함께 성공한다
- **THEN** `backup b1 deleted` 다음 줄에 `warning: `과 그 경고를 찍는다

#### Scenario: 기록만 지웠다

- **WHEN** `backup delete b1 --force`에 서버가 `message`로 답한다
- **THEN** Task를 기다리지 않고 그 문구를 찍는다

#### Scenario: Task가 오래 걸린다

- **WHEN** `backup create`의 Task가 24시간이 지나도 끝나지 않는다
- **THEN** `stopped waiting for task <id> after 1440 minutes`로 시작하는 오류로 끝나고 Task는 계속 돈다
- **AND** `backup delete`는 15분까지만 기다린다

### Requirement: CLI와 웹은 백업의 크기와 종류, 원격 사본을 보인다

CLI는 `orbivisorctl backup list`에 만든 때의 VM 이름, 백업할 곳, 단계, 만든 시각, 저장 크기, 전체·증분 종류, 받은 사본의 출처, 원격 사본의 상태를 열로 보이고, `orbivisorctl backup get`에는
부모(`status.parent`)가 있는 풀 증분 백업일 때만 체인의 이름과, 체인이 모두 `ready`이면 크기 합, 체인을 끝까지 따라갔으면 원격·풀마다 보낸 수를 `chain`으로 더하며, 웹의 백업 목록은 받은 사본의 출처와 원격 사본의 상태를 보여야 한다(SHALL).

#### Scenario: 준비된 백업의 행

- **GIVEN** 디스크 파일이 3 GiB와 512 MiB인 `ready` 전체 백업이 있다
- **WHEN** `backup list`를 돌린다
- **THEN** SIZE는 `3.5GiB`, TYPE은 `full`이다

#### Scenario: 끝나지 않은 백업의 행

- **WHEN** `pending`이나 `failed` 백업을 본다
- **THEN** SIZE는 `-`다

#### Scenario: 증분 백업의 체인

- **GIVEN** 1000바이트인 전체 백업 `full` 뒤에 10바이트인 증분 백업 `incr`이 있다
- **WHEN** `backup get incr`을 돌린다
- **THEN** `chain`은 `{"backups": ["full", "incr"], "stored_bytes": 1010}`이다
- **AND** `backup get full`에는 `chain`이 없다

#### Scenario: 저장소의 증분 백업

- **GIVEN** `status.base`가 있는 저장소 백업 `s2`가 있다
- **WHEN** `backup list`와 `backup get s2`를 돌린다
- **THEN** TYPE은 `incr`이지만 `backup get`에는 `chain`이 없다

#### Scenario: 출처와 원격 사본

- **GIVEN** 클러스터 `prod`에서 받은 사본과, 원격 `dr`로 보냈고 `far`로는 실패한 백업이 있다
- **WHEN** `backup list`를 돌린다
- **THEN** 받은 사본의 ORIGIN은 `prod/<원본 id 앞 8자>`이고 REPLICAS는 `-`다
- **AND** 보낸 백업의 ORIGIN은 `-`이고 REPLICAS는 `dr:ready,far:failed`다

#### Scenario: 증분 체인의 원격 사본

- **GIVEN** 셋으로 된 풀 증분 체인 가운데 둘만 원격 `dr`의 풀 `bk`에 `ready`이고 사본 id가 있다
- **WHEN** 맨 뒤의 백업을 `backup get`으로 본다
- **THEN** `chain.replicas`에 `{"remote": "dr", "pool": "bk", "progress": "2 of 3 copied"}`가 있다
- **AND** 체인의 백업 하나가 목록에 없으면 `replicas`를 붙이지 않는다

#### Scenario: 웹의 원격 사본

- **GIVEN** 받은 사본, 원격 셋에 상태가 다른 사본이 있는 백업, 체인의 일부만 원격에 있는 증분 백업이 있다
- **WHEN** `/backups`의 목록을 연다
- **THEN** 받은 사본의 이름 옆에 보낸 클러스터가, 원격 사본 칸에 원격마다의 상태와 실패한 까닭이 보인다
- **AND** 증분 백업에는 원격·풀마다 보낸 수와 체인의 수가 보이고, 체인이 모두 원격에 있으면 그 줄은 없다

### Requirement: 웹은 할 수 있는 동작만 연다

웹의 `/backups` 화면은 모든 백업을 새것부터 보이고, 권한이 없는 동작을 숨기며, `ready`가 아닌 백업의 복원과 자리 잡지 못한 VM의 "지금 백업"을 끄고, 백업할 곳이 없거나 이름이
잘못된 요청을 보내기 전에 막되, 실패한 백업의 지우기는 열어 두어야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **WHEN** 역할이 `viewer`인 사용자가 VM의 백업 목록을 연다
- **THEN** "지금 백업"·복원·지우기 단추가 없다

#### Scenario: 실패한 백업

- **GIVEN** `failed` 백업이 있다
- **WHEN** 목록을 연다
- **THEN** 실패한 까닭이 보이고 복원은 꺼져 있으며 지우기는 고를 수 있다

#### Scenario: 켜지는 중인 VM

- **WHEN** `/backups`의 "지금 백업"에서 VM을 고른다
- **THEN** 켜지는 중인 VM은 고를 수 없게 꺼져 있다

#### Scenario: VM을 지운 백업

- **WHEN** VM이 없어진 백업을 본다
- **THEN** 만든 때의 VM 이름이 링크 없이 보인다

#### Scenario: 백업할 곳을 고르지 않는다

- **WHEN** "지금 백업"을 열고 백업할 곳을 바꾸지 않는다
- **THEN** 여유가 가장 큰 백업 풀이, 백업 풀이 없으면 첫 저장소가 골라져 있다
- **AND** 둘 다 없으면 그렇다고 알리고 보낼 수 없으며, 루트 `cluster.admin`에게는 그 자리에서 백업 풀을 만드는 카드를 보인다

#### Scenario: 백업 이름

- **WHEN** VM `web`의 "지금 백업"에서 이름을 비우거나, 규칙에 어긋난 이름이나 이미 있는 백업의 이름을 넣는다
- **THEN** 비운 칸에는 `web-20261104-030000` 꼴의 보기 글이 보이고 그대로 보낼 수 있으며, 뒤의 둘은 까닭을 보이고 보내지 않는다

#### Scenario: 지우기의 확인

- **WHEN** 웹에서 백업의 지우기를 고른다
- **THEN** 확인을 받은 뒤 `force` 없이 `DELETE /backups/{key}`를 보낸다(`force`는 CLI와 API로만 준다)

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 백업은 VM과 따로 남는다 | `crates/orbivisor-api/src/backups.rs::start_backup`, `crates/orbivisor-types/src/backup.rs::BackupSpec` | `crates/orbivisor-api/tests/backups.rs::backup_records_a_pending_backup_and_a_task_on_the_vm`, `crates/orbivisord/tests/backup.rs::running_vm_backup_restores_to_a_new_vm` | 시험 |
| 백업할 곳은 풀 하나나 저장소 하나다 | `crates/orbivisor-api/src/backups.rs::create_backup`, `crates/orbivisor-api/src/backups.rs::check_store` `crates/orbivisor-types/src/storage.rs::StoragePoolSpec` `crates/orbivisor-api/src/tasks/backup.rs::backup_root` `crates/orbivisor-driver/src/storage.rs::check_pool_root_with` | `crates/orbivisor-api/tests/backup_stores.rs::store_backup_requests_copy_and_cancel`, `crates/orbivisor-api/tests/backups.rs::backup_validates_the_request` | 시험 |
| 자리 잡은 VM만 백업한다 | `crates/orbivisor-api/src/snapshots.rs::check_not_busy`, `crates/orbivisor-api/src/snapshots.rs::check_settled`, `crates/orbivisor-api/src/backups.rs::vm_disks` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | `crates/orbivisor-api/tests/backups.rs::backup_validates_the_request` | 시험 |
| 켜진 VM을 풀에 백업하려면 모든 디스크를 같은 방식으로 스냅샷할 수 있어야 한다 | `crates/orbivisor-api/src/backups.rs::check_backup`, `crates/orbivisor-api/src/snapshots.rs::check_disks` `crates/orbivisor-types/src/storage.rs::pool_kind_supports_snapshots` | `crates/orbivisor-api/tests/backups.rs::running_vms_need_disks_that_can_be_snapshotted`, `crates/orbivisor-api/tests/backups.rs::running_vms_with_mixed_snapshot_methods_are_refused` | 시험 |
| 백업 Task는 디스크와 백업할 곳을 함께 쓰는 노드에서 돈다 | `crates/orbivisor-api/src/backups.rs::backup_node`, `crates/orbivisor-api/src/backups.rs::first_node`, `crates/orbivisor-api/src/volumes.rs::check_pool_on` | `crates/orbivisor-api/tests/backups.rs::stopped_vms_without_a_node_run_where_the_disks_and_the_backup_pool_are`, `crates/orbivisor-api/tests/backups.rs::backup_validates_the_request` | 시험 |
| 백업 이름은 클러스터에서 하나다 | `crates/orbivisor-types/src/backup.rs::default_backup_name`, `crates/orbivisor-api/src/backups.rs::start_backup` | `crates/orbivisor-api/tests/backups.rs::backup_records_a_pending_backup_and_a_task_on_the_vm`, `crates/orbivisor-types/src/backup.rs::default_names_are_utc_seconds` | 시험 |
| 백업 요청은 대기 백업과 Task를 함께 만든다 | `crates/orbivisor-api/src/backups.rs::start_backup`, `crates/orbivisor-api/src/backups.rs::create_backup` | `crates/orbivisor-api/tests/backups.rs::backup_records_a_pending_backup_and_a_task_on_the_vm` | 시험 |
| 만들기는 VM의, 지우기는 백업의 권한이 든다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/backups.rs::viewers_read_backups_and_operators_manage_them` | 시험 |
| Task는 실행할 때의 VM을 담는다 | `crates/orbivisor-api/src/tasks/backup.rs::backup`, `crates/orbivisor-api/src/tasks/backup_store.rs::backup`, `crates/orbivisor-api/src/folders.rs::move_one` `crates/orbivisor-api/src/tasks.rs::perform` `crates/orbivisor-api/src/tasks/ft_protect.rs::pause_for` `crates/orbivisor-api/src/ft/keep.rs::keep_vm` | `crates/orbivisor-api/tests/ft_api.rs::a_backup_pauses_the_pair_itself` `crates/orbivisor-api/tests/ft.rs::a_backup_pauses_and_resumes` `crates/orbivisor-api/tests/ft.rs::a_dead_backup_task_does_not_leave_it_paused` `crates/orbivisor-api/tests/ft.rs::a_user_pause_stays` | 시험 |
| 켜진 VM의 풀 백업은 임시 스냅샷에서 읽는다 | `crates/orbivisor-api/src/tasks/backup.rs::full_disks`, `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags`, `crates/orbivisor-api/src/snapshot_reserve.rs::check_room` | `crates/orbivisor-api/tests/backup_tasks.rs::running_vm_backup_reads_the_temporary_snapshot`, `crates/orbivisor-api/tests/snapshot_tasks.rs::backup_fails_before_exporting_when_the_paused_vm_cannot_resume` | 시험 (실기 미확인) |
| 저장소 백업은 시점을 고정한 내보내기로 읽는다 | `crates/orbivisor-api/src/tasks/backup_store.rs::backup`, `crates/orbivisor-api/src/tasks/backup_store.rs::write_disk` `crates/orbivisor-api/src/tasks/backup.rs::NO_BITMAPS` `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags` | `crates/orbivisor-api/tests/backup_store_tasks.rs::running_vm_backups_are_incremental_from_the_dirty_bitmap`, `crates/orbivisor-api/tests/backup_store_tasks.rs::stopped_vm_backup_restores_and_deletes` `crates/orbivisor-api/tests/containers.rs::a_running_container_is_backed_up_from_a_snapshot` `crates/orbivisor-api/tests/containers.rs::a_store_backup_does_not_read_a_container_that_cannot_resume` | 시험 |
| 저장소 백업은 옛 블록 사본의 공간이 모자라면 시작하지 않거나 멈춘다 | `crates/orbivisor-driver/src/qemu/store_backup.rs::check_reserve`, `crates/orbivisor-driver/src/qemu/store_backup.rs::spawn_guard`, `crates/orbivisor-driver/src/qemu.rs::check_fleece_space`, `crates/orbivisord/src/config.rs::BackupSection` | `crates/orbivisor-driver/tests/qemu_fleece.rs::the_fleece_guard_stops_the_read_and_the_guest_keeps_writing`, `crates/orbivisor-driver/src/qemu.rs::fleecing_needs_a_tenth_of_the_disks_free`, `crates/orbivisord/src/config.rs::backup_section_sets_the_store_backup_limits` | 시험 |
| 매니페스트는 맨 나중에 쓴다 | `crates/orbivisor-api/src/tasks/backup.rs::export_disks`, `crates/orbivisor-api/src/tasks/backup.rs::write_manifest`, `crates/orbivisor-types/src/backup.rs::backup_dir`, `crates/orbivisor-driver/src/storage.rs::export_to`, `crates/orbivisor-api/src/tasks/backup_store.rs::write_backup` | `crates/orbivisor-api/tests/backup_tasks.rs::stopped_vm_backup_writes_compressed_disks_vars_and_manifest`, `crates/orbivisor-driver/src/storage.rs::export_volume_writes_compressed_qcow2_through_a_part_file` | 시험 |
| 저장소 백업은 읽고 쓴 양을 남긴다 | `crates/orbivisor-api/src/tasks/backup_store.rs::write_disk`, `crates/orbivisor-types/src/backup.rs::StoreBackupStats` | `crates/orbivisor-api/tests/backup_store_tasks.rs::stopped_vm_backup_restores_and_deletes`, `crates/orbivisor-api/tests/backup_store_tasks.rs::running_vm_backups_are_incremental_from_the_dirty_bitmap` | 시험 |
| 펌웨어 상태를 함께 담는다 | `crates/orbivisor-api/src/tasks/backup.rs::copy_firmware`, `crates/orbivisor-api/src/tasks/firmware.rs::current_tpm`, `crates/orbivisor-api/src/tasks/backup_store.rs::read_firmware` | `crates/orbivisor-api/tests/vtpm_tasks.rs::backups_carry_the_tpm_state_to_the_restored_vm`, `crates/orbivisor-api/tests/vtpm_tasks.rs::backup_fails_when_no_node_holds_the_tpm_state` | 시험 |
| 게스트 파일 시스템을 얼리지 못해도 백업은 성공한다 | `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags`, `crates/orbivisor-api/src/tasks/backup_store.rs::fleece_request`, `crates/orbivisor-driver/src/hypervisor.rs::Quiesced` `crates/orbivisor-api/src/tasks/backup.rs::full_disks` `crates/orbivisor-api/src/tasks/backup.rs::backup` `crates/orbivisor-api/src/tasks/backup_store.rs::backup` `crates/orbivisor-api/src/tasks/snapshot.rs::consistency` | — | 코드 |
| 암호화 디스크의 풀 백업은 같은 키로 암호화한 파일이다 | `crates/orbivisor-api/src/tasks/backup.rs::export_disks` | `crates/orbivisor-api/tests/backup_tasks.rs::encrypted_pool_backup_keeps_the_key_and_restores_with_a_new_one` | 시험 |
| 암호화 VM을 평문 저장소에 담으면 알린다 | `crates/orbivisor-api/src/tasks/backup_store.rs::backup` | — | 코드 |
| 실패한 백업은 흔적을 지우고 까닭과 함께 남는다 | `crates/orbivisor-api/src/tasks/backup.rs::discard`, `crates/orbivisor-api/src/tasks/backup_store.rs::discard`, `crates/orbivisor-api/src/tasks/backup.rs::backup_pool_full` | `crates/orbivisor-api/tests/backup_tasks.rs::failed_backup_removes_its_directory_and_records_the_error`, `crates/orbivisor-api/tests/backup_tasks.rs::backup_interrupted_by_a_restart_is_failed_and_cleaned_up` | 시험 |
| VM으로 거른 목록은 이름으로 남은 백업도 준다 | `crates/orbivisor-api/src/backups.rs::list_backups` | `crates/orbivisor-api/tests/backups.rs::listing_by_vm_name_includes_deleted_vms_of_that_name` | 시험 |
| 백업이 보이는 범위는 VM을 따른다 | `crates/orbivisor-api/src/authz/owners.rs::backup`, `crates/orbivisor-api/src/backups.rs::list_backups` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user`, `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` | 시험 |
| 응답은 백업에 담긴 비밀을 가린다 | `crates/orbivisor-api/src/backups.rs::mask_backup`, `crates/orbivisor-api/src/vms.rs::mask_spec` | `crates/orbivisor-api/tests/cloud_init.rs::passwords_are_stored_as_sha512_crypt_and_never_returned`, `crates/orbivisor-api/tests/backup_tasks.rs::encrypted_pool_backup_keeps_the_key_and_restores_with_a_new_one` | 시험 |
| 다른 Task가 쓰는 백업은 지우지 않는다 | `crates/orbivisor-api/src/backups.rs::backup_tasks`, `crates/orbivisor-api/src/backups.rs::check_backup_idle` | `crates/orbivisor-api/tests/backups.rs::delete_records_a_task_where_the_backup_pool_is` | 시험 |
| 다른 것이 딛고 선 백업은 지우지 않는다 | `crates/orbivisor-api/src/backups.rs::parent_in_use`, `crates/orbivisor-api/src/tasks/backup_store.rs::base_in_use`, `crates/orbivisor-api/src/backups.rs::close_file_restore` | `crates/orbivisor-api/tests/backups.rs::parents_of_incremental_backups_cannot_be_deleted`, `crates/orbivisor-api/tests/backup_store_tasks.rs::base_of_a_pending_backup_cannot_be_deleted`, `crates/orbivisor-api/tests/file_restore.rs::a_helper_that_fails_or_idles_ends_the_session`, `crates/orbivisor-api/tests/file_restore.rs::force_deleting_a_backup_closes_its_sessions` | 시험 |
| 지우기 Task는 파일이 있는 노드에서 돈다 | `crates/orbivisor-api/src/backups.rs::delete_node`, `crates/orbivisor-api/src/backups.rs::files_node` | `crates/orbivisor-api/tests/backups.rs::backups_in_local_pools_are_handled_on_their_node`, `crates/orbivisor-api/tests/backups.rs::offline_nodes_do_not_take_backup_tasks`, `crates/orbivisor-api/tests/backups.rs::backups_without_a_usable_pool_can_be_forgotten` | 시험 |
| `force`는 지우기를 맡길 수 없을 때만 기록을 지운다 | `crates/orbivisor-api/src/backups.rs::delete_backup` | `crates/orbivisor-api/tests/backups.rs::backups_without_a_usable_pool_can_be_forgotten`, `crates/orbivisor-api/tests/file_restore.rs::force_deleting_a_backup_closes_its_sessions` | 시험 |
| 지우기 Task는 파일을 지운 뒤에 기록을 지운다 | `crates/orbivisor-api/src/tasks/backup.rs::delete`, `crates/orbivisor-api/src/tasks/backup_store.rs::delete` | `crates/orbivisor-api/tests/backup_tasks.rs::delete_waits_for_restores_of_the_backup`, `crates/orbivisor-api/tests/backup_tasks.rs::delete_does_not_forget_files_on_another_node`, `crates/orbivisor-api/tests/backup_store_tasks.rs::stopped_vm_backup_restores_and_deletes` | 시험 |
| CLI의 만들기와 지우기는 끝을 기다린다 | `crates/orbivisorctl/src/cli.rs::backup_create`, `crates/orbivisorctl/src/cli.rs::backup_delete`, `crates/orbivisorctl/src/client.rs::BACKUP_WAIT` | `crates/orbivisorctl/src/cli.rs::backup_create_reports_incremental_or_why_full`, `crates/orbivisorctl/src/cli.rs::backup_delete_force_shows_the_server_message` | 시험 |
| CLI와 웹은 백업의 크기와 종류, 원격 사본을 보인다 | `crates/orbivisorctl/src/cli.rs::backup_row_at`, `crates/orbivisorctl/src/cli.rs::backup_chain`, `web/src/backups/BackupTable.tsx::BackupTable`, `web/src/backups/backups.ts::chainReplicas` | `crates/orbivisorctl/src/cli.rs::backup_list_shows_the_vm_name_and_stored_size`, `crates/orbivisorctl/src/cli.rs::backup_get_adds_the_chain_of_incremental_backups`, `crates/orbivisorctl/src/cli.rs::backup_list_shows_the_origin_and_replicas`, `crates/orbivisorctl/src/cli.rs::backup_chain_names_the_backups_from_the_full_one`, `web/src/backups/BackupsPage.test.tsx`, `web/src/backups/backups.test.ts` | 시험 |
| 웹은 할 수 있는 동작만 연다 | `web/src/backups/BackupsPage.tsx::BackupsPage`, `web/src/backups/BackupTable.tsx::BackupTable`, `web/src/backups/VmBackups.tsx::VmBackups`, `web/src/backups/create/BackupNow.tsx::BackupNowCard`, `web/src/backups/create/job.ts::bestTarget` | `web/src/backups/BackupsPage.test.tsx`, `web/src/backups/VmBackups.test.tsx` | 시험 |

## 확인 메모

- **이번 증분** — 계획 177의 `vm-ft`가 관리하는 이중화 일시 해제와 VM 실행 일시정지는 다른 동작이다. 사용자에 의한 해제는 `vm-ft`, 전환 후 첫 증분의 전체 읽기는 `incremental-backups`에서 다룬다.

- 템플릿용 에이전트 설치와 겹치는 경우의 `vm_busy`는 공통 검사 코드로 확인했다.
- **계보**: 계획 194 1부에서 CephFS를 백업 대상 풀로 등록하고 그 풀의 VM 디스크도 파일 형식별로 검사한다.
  설계 `docs/superpowers/specs/2026-11-04-backup-design.md`(계획 27: 백업 풀, `Backup` 리소스, 백업·지우기 Task, CLI)의 규칙 부분만 찾아 읽었다. 그 뒤의 번호는 계획 문서의 제목과
  코드 주석에서 확인했다 — 계획 59(TPM 상태와 게스트 얼리기), 68(저장소 백업), 91(공유 LVM qcow2의 실행 중 풀 백업과 임시 스냅샷 자리), 103(암호화 디스크). 이 계획들의 본문은 읽지
  않았다. 계획 40(증분, 매니페스트 버전 2)은 `incremental-backups`의 것이고 여기에는 부모의 지우기 거절만 닿는다.
  - 계획 160은 일관성 기록과 블록 스냅샷 동결을 더했다. 설계 176 §7과 `docs/guide/containers.md` 스냅샷과 백업 절에서 강한 격리의 저장소 백업을 구분한다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md`의 백업 풀 절은 dir·NFS만 된다고 한다. `StoragePoolSpec::validate`는 CephFS에도 `backups`를 허용하고 `check_backup`은 이 표시를 본다.
  - `D-1338` `docs/guide/backup.md`의 저장소 백업 절은 `snapshot_unsupported`가 없다고 설명한다. `crates/orbivisor-api/src/backups.rs::check_backup`은 켜진 일반 격리 컨테이너의 루트 스냅샷이 불가능할 때 이 오류를 돌려준다. `docs/guide/containers.md`의 전용 안내에는 풀 제한이 있다.
    `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags`
  - 같은 절, 권한 — 읽기는 모든 사용자, 만들기·지우기는 operator 이상 — 역할 이름이 아니라 VM의 `backup.create`와 백업의 `backup.delete`를 보고, 목록도 볼 수 있는 VM의 것만 준다.
    `crates/orbivisor-api/src/authz_routes.rs::ROUTES`
  - 같은 절의 `backup list` 예 — 열이 `VERIFIED`까지다 — `LOCKED`·`SUSPECT`·`BOOT` 열도 있다. `crates/orbivisorctl/src/cli.rs::BACKUP_HEADERS`
  - 설계 §2.2 권한 — VM이 없는 백업은 admin만 지운다 — 만든 때의 폴더에 `backup.delete`가 있으면 지운다. `crates/orbivisor-api/src/authz/owners.rs::backup`
  - `docs/guide/backup.md` 백업과 복원, "실행 중·꺼진 VM" — 공유 LVM 풀 디스크가 있으면 409 `vm_running`이다 — raw만 그렇다. 공유 LVM의 qcow2 디스크는 켜진 채 풀로 백업되고 임시 스냅샷의
    자리가 모자랄 때만 507이다. `crates/orbivisor-types/src/storage.rs::pool_kind_supports_snapshots`
  - 같은 문서 저장소로 백업과 복원, "fleece 공간" — 옛 블록 사본과 공간 확인은 VM 상태 디렉터리에 있다 — 암호화 디스크로 켠 VM은 실행 디렉터리(tmpfs)에 두고 공간도 거기서 본다(두는 자리의
    규칙은 `disk-encryption`, 가까운 줄은 대장 `D-142`). `crates/orbivisor-driver/src/qemu.rs::fleece_dir`
- **시험 범위** 컨테이너 재개 실패 시험은 실패 원인을 확인한다. 볼륨을 열기 전 중단과 임시 태그 삭제 시도는 코드로 확인했다.
- **시험이 없는 시나리오**(코드로만 확인): CephFS에 풀 백업을 요청하고 마운트를 확인하는 동작, 켜진 VM의 CephFS raw 디스크를 풀·저장소에 각각 백업하는 경우, 저장소를 모르는 노드가 있는 요청, 라이브 복원 중인 VM의 409 `vm_restoring`, 켜지 못한 VM, 켜진 VM의 공유 LVM raw 디스크를 저장소로 백업하기,
  유지보수 중인 노드, 409 `store_not_on_node`, 그사이 백업 표시를 끈 요청의 되돌림(`backups_need_a_pool_that_still_exists`는 이미 없는 풀만 본다), 감사 설명, 스냅샷 자리가 없는 507, 일반 격리 컨테이너를 제외한 저장소 백업이
  스냅샷을 찍지 않는 것, 저장소 백업의 쓰는 차례와 디스크를 읽다가 실패한 저장소 백업, 디스크가 없는 VM, 오래 걸린 백업의 시각, 저장소 백업 중의 재시작, 가득 찬 백업 풀의 `backup_pool_full`,
  `user_data`와 `vendor_data` 가리기, 저장소가 없어진 백업의 지우기, 지우다가 끊긴 뒤 다시 지우기, CLI의 저장소 백업 문구와 기다림 한도, 저장소 증분에 `chain`이 없는 것, 웹이 고르는 백업할 곳과
  이름 검사. 되살리기·복제·옮기기·복사·검증 중인 백업의 409 `backup_busy`와, 마이그레이션·전원 Task와 준비되지 않은 볼륨의 백업 거절도 코드로만 확인했다.
  - 일반·강한 격리별 대상 풀 오류 차이와 `full_reason`, 강한 격리의 시점 고정 내보내기는 코드로 확인했다.
- **실기 미확인**: 계획 91(`docs/superpowers/plans/2026-12-07-plan91-san.md`)의 실험실 기록은 공유 LVM에서 풀 백업(저장소 아닌)을 하지 않았다고 적었다. "켜진 VM의 풀 백업은 임시 스냅샷에서 읽는다"
  가운데 디스크가 공유 LVM의 qcow2인 경우에만 해당한다. 디렉터리 풀은 실제 QEMU를 띄우는 시험(`crates/orbivisord/tests/backup.rs`)이 있다.
- **옛 블록 사본의 공간**: `qemu_fleece.rs`의 시험은 실제 QEMU가 있어야 돈다. 기본값의 숫자를 넣은 시나리오는 두 문턱의 셈을 코드로 확인한 것이다.
- **다루지 않는 것**:
  - 증분을 청하는 것, 부모·base·비트맵 고르기, 기능 `incremental-backup`, 전체로 한 까닭 — `incremental-backups`
  - 백업에서 새 VM 만들기와 복원 맵, 복원의 할당량·기능 검사(대장 `Q-882`) — `backup-restore`. 라이브 복원과 그 바탕 백업의 지우기 막기 — `live-restore`
  - 백업 작업의 일정·보존·`max_chain`의 값 — `backup-jobs`
  - 저장소 만들기, 청크의 이름·암호화 — `backup-stores`. 커밋과 쓸기의 엇갈림, 가비지 수집, 검증 — `backup-store-upkeep`. 읽기 전용 저장소의 거절과 `force` — `backup-store-dr`
  - 원격 복제·받기·복사·옮기기와 원본을 지울 때 원격 사본 지우기 — `backup-copies`
  - 잠긴 백업의 지우기 거절, 만드는 동안 걸린 잠금 잇기, LOCKED 열 — `backup-locks`. 의심 판정과 SUSPECT 열 — `backup-suspicion`. `/backups?tab=checks`와 BOOT 열의 값 — `recovery-checks`
  - 파일 복원 세션을 여닫는 규칙 — `file-restore`. 공개 백업 API — `backup-api`
  - 공유 디스크가 있는 VM의 백업 거절(409 `shared_disk`) — `shared-disks`. 백업 몫 `backup_bytes`를 다 쓴 폴더의 거절 — `folder-quotas`
  - 옛 블록 사본을 두는 자리(암호화 VM은 실행 디렉터리) — `disk-encryption`. 복제 회차의 공간 확인 — `local-replication`. 백업 API의 읽기 세션도 같은 두 설정을 쓴다 — `backup-api`
  - 백업이 끝나기 전의 전원 동작·설정 바꾸기 거절 — `vm-power`·`vm-config`. VM의 폴더 옮기기 — `folders`. 백업이 남은 풀의 409 `pool_in_use` — `storage-pools`
  - 임시 스냅샷의 태그 청소와 얼린 파일 시스템 녹이기 — `vm-snapshots`·`guest-agent`. Task의 줄·시간 제한과 조회 권한, 오프라인·제거된 노드의 Task를 끝내기 — `tasks`. 권한 셈 — `permissions`·`effective-permissions`
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**:
  - 의문: 풀 백업의 `manifest.json`은 VM 스펙을 그대로 담아 cloud-init 비밀번호의 해시와 `user_data`가 평문으로 남는다. 암호화 VM도 같다(대장 `Q-1217`). 앵커 — `crates/orbivisor-api/src/tasks/backup.rs::write_manifest`. 코드로만 확인.
  - 결함 의심: 저장소 백업을 `force`로 기록만 지우면 답의 풀 이름이 비어 있다. 지금 동작 — 저장소 백업의 `spec.pool`은 빈 글자인데 문구는 늘 `its files are left in storage pool`과 그 값을 쓴다.
    의심하는 까닭 — 파일이 남은 곳은 저장소이고, 같은 파일의 다른 문구는 풀과 저장소를 가른다. 앵커 — `crates/orbivisor-api/src/backups.rs::delete_backup`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: CLI의 백업 만들기가 성공한 Task의 경고를 보이지 않는다. 지금 동작 — 얼리기 실패, 평문 저장소, 의심 판정의 경고가 Task에는 남지만 `backup create`는 만들었다는 줄만 찍는다.
    의심하는 까닭 — 같은 파일의 `backup delete`와 저장소 명령은 성공한 Task의 경고를 찍는다. 앵커 — `crates/orbivisorctl/src/cli.rs::backup_create`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 공간이 모자라 멈춘 저장소 백업의 오류에 까닭이 없다. 지금 동작 — 읽는 동안 남은 공간이 `fleece_min_free_mib` 아래로 내려가면 지킴이의 문구(`the backup was stopped: only … bytes left …`)는
    내보내기를 닫는 호출의 오류로 오는데, 읽기가 이미 실패했으므로 그 오류를 버린다. Task와 백업에는 `cannot read the disk over NBD: …`만 남고 까닭은 노드 로그에만 있다. 의심하는 까닭 — 드라이버는
    그 까닭을 돌려주려고 만들었고, 풀 백업은 공간 부족에 원인 코드 `backup_pool_full`을 단다. 앵커 — `crates/orbivisor-api/src/tasks/backup_store.rs::backup`,
    `crates/orbivisor-driver/src/qemu/store_backup.rs::end_store_read`. 코드로만 확인, 재현하지 않음.
  - 의문: 리더가 끝낸 백업 Task의 백업이 `pending`으로 남는다. 맡은 노드가 60초 유예 넘게 오프라인이라 시작 전에 끝났거나 노드가 제거되면 Task만 `failed`(`node_offline`·`node_removed`)가 된다. 백업은
    까닭 없이 이름을 붙잡고, 풀 지우기(`pool_in_use`)와 저장소 되돌리기(`store_busy`)를 막으며, 공유 LVM의 스냅샷 자리를 하나 더 센다. 손으로 지우면 풀린다. 설계 §2.2와 §3의 "알려진 틈"이 `pending`으로 남아
    손으로 지운다고 적어 결함 의심으로 두지 않았지만, 같은 리더가 `pending` 스냅샷은 치운다(대장 `Q-32`와 뿌리가 같다). 앵커 — `crates/orbivisor-api/src/janitor.rs::apply`,
    `crates/orbivisor-api/src/tasks/backup.rs::discard`. 코드로만 확인.
  - 의문: UEFI 변수를 받지 못한 백업이 경고 없이 성공한다. 변수가 다른 노드에 있고 받아 오지 못하면 이 노드의 낡은 사본으로, 그것도 없으면 변수 없이 담고 노드 로그에만 남긴다. TPM 상태는 같은 때
    실패한다. 켜기의 너그러움(`vm-firmware`)을 백업에도 두려는 것인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/tasks/snapshot.rs::fetch_vars`. 코드로만 확인.
  - 의문: 이 노드에서 도는 VM의 TPM 상태 파일이 없으면 기록된 해시가 있어도 오류 없이 TPM 없이 담는다. 꺼진 VM은 실패한다. 실제로 생기는 상태인지 확인하지 못했다. 앵커 —
    `crates/orbivisor-api/src/tasks/firmware.rs::current_tpm`. 코드로만 확인.
  - 예약 검증(`backups`가 빈 `backup-store-verify`)이 도는 백업의 지우기는 막지 않는다. 그 검증이 지운 백업을 실패로 세는 것은 대장 `Q-985`다(`backup-store-upkeep`).
  - 의문: 지우기 Task의 다시 확인이 끝나지 않은 라이브 복원 Task, 검증 Task, 파일 복원 세션을 보지 않는다. API는 모두 막으므로 두 요청이 엇갈린 때만 남는다.
    앵커 — `crates/orbivisor-api/src/tasks/backup.rs::delete`. 코드로만 확인.
  - 의문: VM이 놓인 노드가 오프라인이어도 백업 요청을 받는다. 놓인 노드는 온라인인지 보지 않고, 풀을 쓸 수 있는지도 마지막 보고로만 본다. 같은 노드의 지우기는 409 `node_offline`이다. 받은 Task가 시작
    전이면 리더가 60초 유예 뒤 `node_offline`으로 실패시키고(`tasks`), 이미 `running`이면 노드가 돌아오거나 제거될 때까지 남는다. 받는 것이 의도인지 정하지 못했다. 앵커 —
    `crates/orbivisor-api/src/backups.rs::backup_node`, `crates/orbivisor-types/src/storage.rs::pool_usable_on`. 코드로만 확인.
  - 의문: 감사 설명이 고르지 않다. 풀 백업에는 증분을 청했다는 표시가 없고(저장소 백업만 `(incremental)`을 붙인다), 지우기는 설명을 남기지 않는다(가까운 것 대장 `Q-569`·`Q-905`). 앵커 —
    `crates/orbivisor-api/src/backups.rs::create_backup`, `crates/orbivisor-api/src/backups.rs::delete_backup`. 코드로만 확인.
