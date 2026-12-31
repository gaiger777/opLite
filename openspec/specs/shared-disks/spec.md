# shared-disks

> 기준 main `419a61f6` (2026-12-30) · 도메인 storage · 계보 계획 121, 177, 194 · 안내서 `docs/guide/storage.md#공유-디스크여러-vm이-함께-쓰기`

## Purpose

공유 디스크는 공유 풀의 raw 볼륨 하나를 여러 VM이 동시에 쓰기로 붙이게 한다. 클러스터 파일 시스템이나 공유 디스크 장애 조치
클러스터를 게스트에서 돌리는 운영자가 API·CLI·웹으로 켜고 끈다. 게스트끼리의 잠금은 게스트 소프트웨어가 맡고, Orbivisor는 여러 VM이
함께 써도 안전한 볼륨만 받아 여러 QEMU가 함께 열게 하며 한 시점을 잡을 수 없는 작업을 막는다.

## Requirements

### Requirement: 공유를 바꾸면 볼륨과 붙은 VM의 디스크 줄이 함께 바뀐다

API는 `PUT /volumes/{key}/shared`의 검사를 모두 지나면 볼륨의 `spec.shared`와 그 볼륨을 쓰는 VM의 디스크 줄 `shared`를 요청 값으로 쓰고
200과 볼륨으로 답하되, 변경 없이 성공할 때도 암호화 정보에서 `wrapped`와 `nonce`를 빼야 한다(SHALL).

#### Scenario: 이미 공유 중인 암호화 볼륨의 공유를 유지하거나 끈다

- **GIVEN** 저장된 볼륨의 `shared`가 참이고 암호화 정보에 `kek_id`와 감싼 키, 논스가 있다
- **WHEN** 차례로 `true`와 `false`를 보낸다
- **THEN** 두 응답 모두 200이고 `kek_id`는 남지만 감싼 키와 논스 값은 없다

#### Scenario: 붙지 않은 볼륨을 공유로 바꾼다

- **GIVEN** 공유 풀 `nas`의 raw 볼륨 `quorum`이 어느 VM에도 붙지 않았다
- **WHEN** `{"shared": true}`로 `PUT /volumes/quorum/shared`를 부른다
- **THEN** 200이고 답의 `spec.shared`는 `true`다
- **AND** 감사 로그의 설명은 `volume quorum shared on`이다(끄면 `shared off`)

#### Scenario: 꺼진 VM에 붙은 볼륨을 공유로 바꾼다

- **GIVEN** 꺼진 VM `node-a` 하나가 `quorum`을 디스크로 쓴다
- **WHEN** `{"shared": true}`로 바꾼다
- **THEN** `node-a`의 스펙에서 `quorum` 디스크 줄의 `shared`도 `true`가 된다

### Requirement: 이미 그 값이면 쓰지 않는다

API는 기능과 권한 검사를 지난 요청의 `shared`가 볼륨의 지금 값과 같으면 나머지 검사와 쓰기를 하지 않고 200과 지금 볼륨으로 답해야
한다(SHALL).

#### Scenario: 켜진 VM이 쓰는 공유 볼륨에 다시 켜기를 부른다

- **GIVEN** 공유 볼륨 `quorum`을 켜진 VM 둘이 쓴다
- **WHEN** `{"shared": true}`로 `PUT /volumes/quorum/shared`를 부른다
- **THEN** 409가 아니라 200이고 볼륨의 `revision`은 그대로다

### Requirement: 공유 풀의 평문 raw 디스크만 공유한다

API는 공유를 켤 볼륨이나 `spec.shared`가 `true`인 만들기 요청의 `spec`이 공유 풀(NFS, CephFS, `shared`인 디렉터리, RBD, 공유 LVM)을 쓰지 않거나,
형식이 raw가 아니거나, ISO이거나, `encryption`이 있거나, 연결 복제이면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 노드 로컬 풀의 볼륨

- **GIVEN** 볼륨 `boot`가 `shared`가 아닌 디렉터리 풀 `local`에 있다
- **WHEN** `{"shared": true}`로 `PUT /volumes/boot/shared`를 부른다
- **THEN** 400이고 문구는 `storage pool "local" is node-local`로 시작한다

#### Scenario: 공유 풀의 qcow2 볼륨

- **GIVEN** NFS 풀 `nas`에 qcow2 볼륨 `data`가 있다
- **WHEN** 공유를 켠다
- **THEN** 400이고 문구는 `a shared volume must be raw`로 시작한다

#### Scenario: 공유 풀과 공유 볼륨의 구별

- **GIVEN** CephFS 풀에 VM이 쓰지 않는 일반 디스크가 있고 모든 노드가 공유 디스크 기능을 알린다
- **WHEN** 암호화하지 않은 독립 raw 볼륨과 qcow2 볼륨의 공유를 차례로 켠다
- **THEN** raw는 공유할 수 있고 qcow2는 400 `invalid_request`다

#### Scenario: 암호화 볼륨과 연결 복제

- **WHEN** 공유 풀의 암호화된 raw 볼륨과 RBD 풀의 연결 복제 볼륨에 차례로 공유를 켠다
- **THEN** 둘 다 400이고 문구는 `encrypted volumes cannot be shared`, `a linked clone cannot be shared; flatten it first`다

### Requirement: 볼륨은 처음부터 공유로 만들 수 있다

API는 `POST /volumes`의 `spec.shared`가 `true`이면 공유를 켤 때와 같은 기능·볼륨 조건을 본 뒤 공유 볼륨으로 만들어야 한다(SHALL).

#### Scenario: 공유 볼륨 만들기

- **WHEN** `{"name": "quorum", "spec": {"pool": "nas", "size_bytes": 10737418240, "format": "raw", "shared": true}}`로 `POST /volumes`를 부른다
- **THEN** 202이고 만들어진 볼륨의 `spec.shared`는 `true`다

#### Scenario: qcow2로 만들려고 한다

- **WHEN** 같은 요청의 `format`만 `qcow2`로 바꿔 부른다
- **THEN** 400 `invalid_request`이고 볼륨을 만들지 않는다

#### Scenario: 공유가 아닌 볼륨을 출처로 만든다

- **GIVEN** 풀 `nas`의 10 GiB raw 볼륨 `data`는 공유 볼륨이 아니고 쓰는 VM이 없다
- **WHEN** 첫 시나리오의 요청에 `"source": {"volume": "data"}`를 더해 부른다
- **THEN** 202이고 `data`를 복사한 새 볼륨의 `spec.shared`는 `true`다
- **AND** `data`는 공유가 아닌 채로 남는다

### Requirement: 스냅샷이 있거나 템플릿이 쓰는 볼륨은 공유로 바꾸지 않는다

API는 공유를 켤 때 실행 상태와 볼륨 조건을 통과해도 볼륨 스냅샷이 있으면 409 `volume_has_snapshots`로 거절하고, 이어서 볼륨을 쓰는 VM마다
이중화에 따른 디스크 변경 제한(409 `ft_active`), 템플릿 여부(409 `shared_disk`), VM 스냅샷 유무(409 `vm_has_snapshots`) 순으로 확인해 거절해야 한다(SHALL).

#### Scenario: 볼륨 스냅샷이 있다

- **GIVEN** RBD 풀의 raw 볼륨 `data`에 볼륨 스냅샷이 하나 있다
- **WHEN** 공유를 켠다
- **THEN** 409 `volume_has_snapshots`다

#### Scenario: 쓰는 VM에 스냅샷이 있다

- **GIVEN** 꺼진 VM `web`이 `data`를 쓰고 VM 스냅샷이 하나 있다
- **WHEN** `data`의 공유를 켠다
- **THEN** 409 `vm_has_snapshots`다

#### Scenario: 템플릿의 디스크

- **GIVEN** 템플릿 `golden`이 `data`를 디스크로 쓴다
- **WHEN** `data`의 공유를 켠다
- **THEN** 409 `shared_disk`이고 문구는 `volume "data" belongs to template "golden"`이다

#### Scenario: 꺼진 VM에 이중화 설정이 남아 있다

- **GIVEN** 꺼진 VM `web`에 `spec.ft`가 있고, 그 VM의 디스크 `data`는 공유 조건에 맞으며 볼륨 스냅샷이 없다
- **WHEN** `PUT /volumes/data/shared`에 `{"shared": true}`를 보낸다
- **THEN** `web`의 템플릿 여부나 VM 스냅샷을 확인하기 전에 409 `ft_active`로 거절한다
- **AND** `data`의 `spec.shared`는 `false`로 남는다

### Requirement: 쓰는 VM이 켜져 있으면 공유를 바꾸지 않는다

API는 볼륨을 쓰는 VM 가운데 하나라도 켜져 있으면(켜지는·꺼지는·옮기는 중도 같다) 공유 켜기와 끄기를 볼륨 조건이나 쓰는 VM의 수보다 먼저
409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: 켜진 VM의 디스크

- **GIVEN** 켜진 VM `web`이 공유 풀의 raw 볼륨 `data`를 쓴다
- **WHEN** `data`의 공유를 켠다
- **THEN** 409 `vm_running`이고 문구에 VM 이름 `web`이 있다

#### Scenario: 떼는 중인 디스크

- **GIVEN** `data`는 켜진 VM `web`의 스펙에서 빠졌지만 게스트가 내려 주지 않아 `status.hardware`의 디스크에 남아 있다
- **WHEN** `data`의 공유를 바꾼다
- **THEN** `web`이 아직 쓰는 것으로 보아 409 `vm_running`이다

#### Scenario: 거절할 까닭이 더 있는 볼륨

- **GIVEN** 켜진 VM이 노드 로컬 풀의 볼륨 `boot`를 쓰고, 공유 볼륨 `quorum`은 켜진 `node-a`와 꺼진 `node-b`가 쓴다
- **WHEN** `boot`의 공유를 켜고 `quorum`의 공유를 끈다
- **THEN** 400이나 409 `volume_in_use`가 아니라 둘 다 409 `vm_running`이다

### Requirement: 둘 이상의 VM이 쓰는 동안은 공유를 끄지 않는다

API는 공유 볼륨을 쓰는 VM이 모두 꺼져 있어도 둘 이상이면 공유 끄기를 409 `volume_in_use`로 거절해야 한다(SHALL).

#### Scenario: 꺼진 VM 둘이 쓴다

- **GIVEN** 꺼진 VM `node-a`와 `node-b`가 공유 볼륨 `quorum`을 쓴다
- **WHEN** `{"shared": false}`로 `PUT /volumes/quorum/shared`를 부른다
- **THEN** 409 `volume_in_use`다

#### Scenario: 하나만 남았다

- **GIVEN** `node-b`에서 `quorum`을 떼어 꺼진 `node-a`만 쓴다
- **WHEN** 공유를 끈다
- **THEN** 200이고 볼륨과 `node-a`의 디스크 줄에서 `shared`가 `false`가 된다

### Requirement: 공유 볼륨의 주인은 풀이다

API는 볼륨 권한을 볼 때 공유 디스크로 붙은 볼륨의 주인을 VM이 아니라 볼륨이 든 스토리지 풀로 보아야 한다(SHALL).

#### Scenario: 공유가 아닌 볼륨

- **GIVEN** 공유가 아닌 볼륨 `data`가 VM `web`에 붙어 있다
- **WHEN** 사용자가 `data`의 공유를 켠다
- **THEN** `web`에 대한 `storage.allocate`를 본다

#### Scenario: 공유 볼륨

- **GIVEN** 공유 볼륨 `quorum`이 풀 `nas`에 있고 VM `node-a`에 붙어 있다
- **WHEN** 사용자가 `quorum`의 공유를 끈다
- **THEN** `nas`에 대한 `storage.allocate`를 본다

### Requirement: 다른 VM이 쓰는 공유 볼륨은 그 VM들의 디스크 권한도 있어야 다룬다

API는 공유 볼륨을 VM에 붙이거나, 공유를 끄거나, 크기를 늘리거나, 복원(쓰기) 세션으로 열 때 `storage.allocate`에 더해 그 볼륨을 쓰는 모든
VM의 `vm.disk` 또는 `vm.config`를 요구해야 한다(SHALL).

#### Scenario: 풀과 자기 VM의 권한만 가진 토큰

- **GIVEN** 공유 볼륨 `quorum`을 VM `victim`이 쓰고, 토큰은 풀 `nas`의 `storage.allocate`와 VM `mine`의 `vm.disk`만 가졌다
- **WHEN** 그 토큰으로 `quorum`을 `mine`에 붙이기, 공유 끄기, 늘리기를 차례로 부른다
- **THEN** 모두 403 `forbidden`이고 `mine`의 디스크는 늘지 않는다

#### Scenario: 쓰는 VM의 권한도 있다

- **GIVEN** 토큰이 `victim`의 `vm.disk`도 가졌다
- **WHEN** `{"volume": "quorum"}`으로 `POST /vms/mine/disks`를 부른다
- **THEN** 200이다

#### Scenario: 복원 세션

- **GIVEN** 풀과 `mine`의 권한만 가진 앞의 토큰이다
- **WHEN** `POST /volumes/quorum/restore-sessions`를 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 모든 노드가 기능을 알릴 때만 공유 볼륨을 쓴다

API는 기능 `shared-disks`를 알리지 않은 노드가 하나라도 있으면 공유 켜기와 끄기, 공유 볼륨 만들기, 공유 볼륨이 디스크에 든 VM의 만들기와
고치기(디스크 붙이기 포함)를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중

- **GIVEN** `shared-disks`를 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에서 `{"shared": true}`로 `PUT /volumes/root/shared`를 부른다
- **THEN** 볼륨 조건을 보기 전에 409 `cluster_upgrading`이다

#### Scenario: 만들기와 붙이기

- **GIVEN** 같은 상태다
- **WHEN** `spec.shared`가 `true`인 `POST /volumes`와, 공유 볼륨을 디스크로 적은 `POST /vms`를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이다

### Requirement: 공유 볼륨은 여러 VM에 붙고 나머지는 VM 하나에만 붙는다

API는 공유 볼륨이면 다른 VM이 쓰고 있어도 디스크로 붙이는 것을 받고, 공유가 아니면 409 `volume_in_use`로 거절해야 한다(SHALL).

#### Scenario: 두 VM이 공유 볼륨을 쓴다

- **GIVEN** `quorum`이 공유 볼륨이다
- **WHEN** `quorum`을 디스크로 적어 VM `node-a`와 `node-b`를 만들고 둘을 켠다
- **THEN** 만들기는 둘 다 201이고 켜는 Task도 둘 다 `succeeded`다

#### Scenario: 공유가 아닌 볼륨

- **GIVEN** 공유가 아닌 볼륨 `data`를 VM `solo`가 쓴다
- **WHEN** `data`를 디스크로 적어 VM `second`를 만든다
- **THEN** 409 `volume_in_use`다

### Requirement: 디스크 줄의 공유 표시는 볼륨을 따른다

API는 VM을 만들거나 고칠 때(디스크 붙이기 포함) 디스크 줄의 `shared`를 요청에 적힌 값과 상관없이 볼륨의 `spec.shared`로 채워야 한다(SHALL).

#### Scenario: 표시 없이 공유 볼륨을 붙인다

- **GIVEN** `quorum`이 공유 볼륨이다
- **WHEN** `{"volume": "quorum", "bus": "virtio-blk"}` 디스크로 VM을 만든다
- **THEN** 저장된 스펙의 그 디스크 줄은 `shared`가 `true`다

#### Scenario: 공유가 아닌 볼륨에 표시를 적는다

- **GIVEN** `data`는 공유 볼륨이 아니다
- **WHEN** `{"volume": "data", "bus": "virtio-blk", "shared": true}` 디스크로 VM을 만든다
- **THEN** 저장된 스펙의 그 디스크 줄은 `shared`가 `false`다

### Requirement: 상태 머신의 볼륨 배타 검사는 공유 디스크를 뺀다

Raft 상태 머신은 VM 디스크의 볼륨 이름을 클러스터에서 한 VM만 가질 수 있는 값으로 보되 `shared`가 `true`인 디스크 줄은 빼야 한다(SHALL).

#### Scenario: 섞인 디스크

- **GIVEN** VM 스펙의 디스크가 `root`, `shared: true`인 `quorum`, `shared: false`인 `x`다
- **WHEN** 상태 머신이 그 VM의 배타 값을 꺼낸다
- **THEN** 볼륨 값은 `root`와 `x` 둘이다

### Requirement: 템플릿은 공유 볼륨을 갖지 않는다

API는 공유 볼륨을 디스크로 가진 VM을 템플릿으로 바꾸는 요청을 409 `shared_disk`로 거절해야 한다(SHALL).

#### Scenario: 템플릿으로 바꾸기

- **GIVEN** 꺼진 VM `node-a`가 공유 볼륨 `quorum`을 쓴다
- **WHEN** `POST /vms/node-a/template`을 부른다
- **THEN** 409 `shared_disk`이고 문구는 `a template cannot have shared volume "quorum"`이다

### Requirement: 공유 디스크가 있는 VM은 한 시점을 잡는 작업을 하지 않는다

API는 공유 디스크가 하나라도 있는 VM의 스냅샷·백업·복제·내보내기·암호화·게스트 도구 설치에 대해 다른 선행 검사에서 거절하지 않은 경우 Task를 만들지 않고 409 `shared_disk`로 거절해야 한다(SHALL).

#### Scenario: VM 스냅샷

- **GIVEN** VM `node-a`가 공유 볼륨 `quorum`을 쓴다
- **WHEN** `{"name": "s1"}`로 `POST /vms/node-a/snapshots`를 부른다
- **THEN** 409 `shared_disk`다(`dry_run=true`여도 같다)

#### Scenario: 꺼진 VM의 백업·복제·내보내기·암호화

- **GIVEN** `node-a`가 꺼져 있고 각 요청의 다른 조건은 모두 맞는다
- **WHEN** 백업, `POST /vms/node-a/clone`, `POST /vms/node-a/export`, `POST /vms/node-a/encrypt`를 차례로 부른다
- **THEN** 모두 409 `shared_disk`다
- **AND** 백업과 내보내기가 먼저 만든 `pending` 기록은 지워진다

#### Scenario: 켜진 VM

- **GIVEN** `node-a`가 켜져 있고 `quorum`은 NFS 풀에 있다. 모든 노드가 `clone-snapshot`을 지원하고 원본의 임시 스냅샷을 시도할 권한이 있다
- **WHEN** VM 스냅샷, 백업 저장소로의 백업, 백업 풀로의 백업, 스냅샷을 주지 않은 복제, 내보내기, 암호화를 차례로 부른다
- **THEN** VM 스냅샷, 백업 저장소로의 백업과 스냅샷을 지정하지 않은 복제는 409 `shared_disk`이고, 나머지는 켜진 VM을 막는 검사가 먼저라 409 `vm_running`이다
- **AND** VM의 디스크가 모두 RBD 풀에 있으면 백업 풀로의 백업도 409 `shared_disk`다

#### Scenario: 공유 디스크에 게스트 도구를 설치한다

- **WHEN** 다른 조건을 갖춘 공유 디스크 VM에 게스트 도구를 설치해 템플릿으로 바꾸는 Task를 만들려 한다
- **THEN** 공유 디스크 검사에서 409 `shared_disk`로 막는다

### Requirement: 공유 볼륨은 볼륨 스냅샷과 볼륨 복사의 출처가 되지 않는다

API는 공유 볼륨의 볼륨 스냅샷과 공유 볼륨을 출처로 한 볼륨 만들기를 받지 않으며, 그 요청의 다른 검사를 모두 지났으면 409 `shared_disk`로
거절하고 먼저 만든 기록을 지워야 한다(SHALL).

#### Scenario: RBD 풀의 볼륨 스냅샷

- **GIVEN** RBD 풀의 `quorum`이 공유 볼륨이다
- **WHEN** `{"name": "q1", "volume": "quorum"}`으로 `POST /volume-snapshots`를 부른다
- **THEN** 409 `shared_disk`이고 볼륨 스냅샷 `q1`은 남지 않는다

#### Scenario: 그 밖의 공유 풀의 볼륨 스냅샷

- **GIVEN** 공유 볼륨 `quorum`이 NFS, CephFS, `shared`인 디렉터리, 공유 LVM 풀 가운데 하나에 있다
- **WHEN** 같은 요청을 부른다
- **THEN** 이 풀들은 raw 볼륨의 스냅샷을 담지 못하므로 400 `snapshot_unsupported`이고 볼륨 스냅샷 기록을 만들지 않는다

#### Scenario: 꺼진 VM이 쓰는 볼륨의 복사

- **GIVEN** 공유 볼륨 `quorum`을 쓰는 VM이 모두 꺼져 있다
- **WHEN** `source`를 `{"volume": "quorum"}`으로 적어 같은 풀에 `POST /volumes`를 부른다
- **THEN** 어느 공유 풀이든 409 `shared_disk`이고 새 볼륨 기록은 남지 않는다

#### Scenario: 켜진 VM이 쓰는 볼륨의 복사

- **GIVEN** 공유 볼륨 `quorum`을 쓰는 VM이 `node-a` 하나이고 켜져 있다
- **WHEN** 같은 요청을 부른다
- **THEN** NFS, CephFS, 디렉터리, 공유 LVM 풀이면 409 `vm_running`이다
- **AND** RBD 풀이면 409 `shared_disk`다

### Requirement: 백업 작업은 공유 디스크가 있는 VM을 건너뛴다

리더의 백업 작업 실행기는 차례가 된 VM에 공유 디스크가 있으면 백업을 만들지도 오류를 적지도 않고 다음 VM으로 넘어가야 한다(SHALL).

#### Scenario: 섞인 대상

- **GIVEN** 백업 작업의 대상이 공유 디스크가 있는 `node-a`와 없는 `web`이다
- **WHEN** 작업이 실행된다
- **THEN** 백업은 `web`의 것만 생긴다
- **AND** 작업 상태의 `errors`에 `node-a`의 줄이 없다

### Requirement: 공유 볼륨은 쓰는 VM이 모두 꺼졌을 때만 늘린다

API는 늘리기의 공통 검사(`volumes`)를 지난 요청이라도 공유 볼륨을 쓰는 VM 가운데 하나라도 켜져 있으면 `POST /volumes/{key}/resize`를 409
`shared_disk`로 거절해야 한다(SHALL).

#### Scenario: 한 VM만 켜져 있다

- **GIVEN** 공유 볼륨 `quorum`을 꺼진 `node-a`와 켜진 `node-b`가 쓴다
- **WHEN** 지금보다 크고 512의 배수인 `size_bytes`로 늘리기를 부른다
- **THEN** 409 `shared_disk`이고 문구에 `node-b`가 있다

#### Scenario: 공통 검사가 먼저 막는다

- **GIVEN** 공유 볼륨 `quorum`을 쓰는 VM이 `node-b` 하나이고 켜지는 중이다
- **WHEN** 같은 요청을 부른다
- **THEN** 409 `shared_disk`가 아니라 409 `vm_busy`다

### Requirement: QEMU는 공유 디스크를 호스트 캐시 없이 함께 쓰기로 연다

노드는 공유 디스크의 QEMU 장치에 `share-rw=on`을 달고, RBD가 아니면 파일 노드를 `cache.direct=on`으로 열어야 한다(SHALL).

#### Scenario: 켤 때

- **GIVEN** VM의 둘째 디스크가 NFS 풀의 공유 raw 볼륨이고 첫 디스크는 공유가 아니다
- **WHEN** QEMU 명령줄을 만든다
- **THEN** `disk1-file` 노드는 `cache.direct=on`으로 끝나고 `disk1-dev` 장치는 `share-rw=on`으로 끝난다
- **AND** `disk0-dev` 장치에는 `share-rw`가 없다

#### Scenario: 켜진 VM에 붙일 때

- **WHEN** 켜진 VM에 공유 raw 파일 디스크를 붙인다
- **THEN** `blockdev-add`의 파일 노드에 `cache.direct`가 `true`이고 `device_add`에 `share-rw`가 `true`다

#### Scenario: RBD 공유 볼륨

- **WHEN** 공유 디스크가 RBD 풀에 있다
- **THEN** 장치의 `share-rw=on`만 달고 `cache.direct`는 달지 않는다

### Requirement: 공유 디스크의 SELinux 레이블에는 VM의 범주가 없다

VM마다 SELinux 범주를 나누는 노드는 공유 디스크 파일에 한 VM의 범주가 든 레이블 대신 범주 없는
`system_u:object_r:svirt_image_t:s0`을 붙여야 한다(SHALL).

#### Scenario: 읽고 쓰는 디스크 둘

- **GIVEN** VM의 디스크가 공유가 아닌 `root`와 공유인 `quorum`이고 둘 다 읽고 쓴다
- **WHEN** 노드가 디스크를 열어 QEMU에 넘긴다
- **THEN** `root`는 그 VM의 범주가 든 레이블이고 `quorum`은 범주 없는 레이블이다

### Requirement: 노드는 공유 볼륨을 늘 공유로 활성화한다

reconciler는 공유 볼륨을 VM의 디스크로 켤 때 배타가 아닌 공유 활성화를 쓰고 라이브 마이그레이션 뒤에도 배타로 바꾸지 않아야 한다(SHALL).

#### Scenario: 공유 LVM 풀의 두 노드

- **GIVEN** 공유 LVM 풀의 공유 볼륨을 노드 1의 VM `node-a`가 쓰고 있다
- **WHEN** 노드 2에서 `node-b`를 켠다
- **THEN** 노드 2는 LV를 `lvchange -asy`로 켠다(공유가 아닌 볼륨이면 배타 `-aey`다)

#### Scenario: 마이그레이션이 끝났다

- **GIVEN** VM의 디스크가 공유가 아닌 `root`와 공유인 `quorum`이다
- **WHEN** 라이브 마이그레이션이 끝나 대상 노드가 디스크를 다시 혼자 쓰게 바꾼다
- **THEN** `root`만 배타로 바꾸고 `quorum`은 건너뛴다

### Requirement: 한 VM의 정리가 다른 VM이 쓸 수 있는 공유 볼륨을 끄지 않는다

reconciler는 VM이 멈춘 뒤 디스크 볼륨을 비활성화할 때 같은 노드의 꺼지지 않은 다른 VM이 스펙의 디스크로 가진 공유 볼륨을 그대로 두고, 디스크를
켜다가 실패해 앞서 켠 볼륨을 되돌릴 때는 공유 볼륨을 모두 그대로 두어야 한다(SHALL).

#### Scenario: 한 노드의 두 VM 가운데 하나를 끈다

- **GIVEN** 같은 노드에서 `node-a`와 `node-b`가 `quorum`을 함께 쓴다
- **WHEN** `node-a`를 끈다
- **THEN** `quorum`은 이 노드에서 켜진 채 남는다

#### Scenario: 마지막 VM을 끈다

- **GIVEN** `node-b`도 이미 꺼졌다
- **WHEN** `node-a`를 끈다
- **THEN** `quorum`을 이 노드에서 비활성화한다

#### Scenario: 뒤 디스크를 켜지 못했다

- **GIVEN** 꺼진 `node-a`의 디스크가 차례로 공유가 아닌 `root`, 공유 볼륨 `quorum`, 지금 이 노드에서 쓸 수 없는 풀의 `data`다
- **WHEN** `node-a`를 켜다가 `data`에서 실패한다
- **THEN** 앞서 켠 `root`는 비활성화하고 `quorum`은 켜진 채 둔다

### Requirement: CLI는 공유 켜기와 끄기를 한 명령으로 한다

CLI의 `volume share`는 볼륨의 공유를 켜고 `--off`를 주면 꺼야 한다(SHALL).

#### Scenario: 켜기

- **WHEN** `orbivisorctl volume share data-1`을 실행한다
- **THEN** `{"shared": true}`로 `PUT /volumes/data-1/shared`를 부르고 `volume data-1 is shared`를 출력한다

#### Scenario: 끄기

- **WHEN** `orbivisorctl volume share data-1 --off`를 실행한다
- **THEN** `{"shared": false}`를 보내고 `volume data-1 is no longer shared`를 출력한다

### Requirement: CLI는 빈 볼륨만 공유로 만들고 기본 형식은 raw다

CLI의 `volume create --shared`는 `--format`이 없으면 풀의 기본 형식 대신 raw로 요청하고, `--from-snapshot`이나 `--from-volume`과 함께 주면
요청을 보내지 않고 인자 오류로 끝나야 한다(SHALL).

#### Scenario: NFS 풀

- **GIVEN** 풀 `nas`는 형식을 생략하면 qcow2로 만드는 NFS 풀이다
- **WHEN** `orbivisorctl volume create quorum --pool nas --size 10G --shared`를 실행한다
- **THEN** 요청의 `spec`은 `format`이 `raw`, `shared`가 `true`다

#### Scenario: 출처를 함께 준다

- **WHEN** `orbivisorctl volume create copy --from-volume data --shared`를 실행한다
- **THEN** 인자 오류로 끝나고 `POST /volumes`를 부르지 않는다

### Requirement: 웹은 공유할 수 없는 볼륨의 메뉴를 까닭과 함께 막는다

웹의 볼륨 목록은 모든 노드가 `shared-disks`를 알고 사용자가 어딘가에 `storage.allocate`를 가졌을 때만 ISO가 아닌 볼륨에 공유 켜기·끄기
메뉴를 보이고, 켤 볼륨이 공유 풀의 raw가 아니거나 켜고 끌 볼륨을 스펙의 디스크로 가진 VM이 켜져 있으면 까닭을 붙여 막아야 한다(SHALL).

#### Scenario: 켜진 VM이 쓰는 공유 볼륨

- **GIVEN** 공유 볼륨 `quorum`을 켜진 VM 둘이 쓴다
- **WHEN** 볼륨 목록을 연다
- **THEN** `quorum` 줄에 공유 배지와 `+1`이 보인다
- **AND** 공유 끄기 메뉴는 쓰는 VM을 모두 먼저 끄라는 까닭과 함께 막혀 있다

#### Scenario: 노드 로컬 풀의 볼륨

- **WHEN** 노드 로컬 풀에 있는 볼륨의 줄 메뉴를 연다
- **THEN** 공유 켜기 메뉴는 공유 풀의 raw 볼륨만 된다는 까닭과 함께 막혀 있다

#### Scenario: 공유로 바꾼다

- **WHEN** 공유 풀의 raw 볼륨 `data`에서 공유 켜기를 고르고 확인한다
- **THEN** `{"shared": true}`로 `PUT /volumes/{key}/shared`를 부른다

### Requirement: 웹은 다른 VM이 쓰는 공유 볼륨도 붙일 수 있게 보인다

웹의 VM 편집 화면과 VM 빌더는 붙일 볼륨 목록에 준비된 공유 볼륨을 다른 VM이 쓰고 있어도 넣어야 한다(SHALL).

#### Scenario: VM 편집

- **GIVEN** 공유 볼륨 `quorum`의 `status.attached_to`가 다른 VM이다
- **WHEN** VM `node-b`의 편집 화면에서 붙일 볼륨을 고른다
- **THEN** 목록에 `quorum`이 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 공유를 바꾸면 볼륨과 붙은 VM의 디스크 줄이 함께 바뀐다 | `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared` `crates/orbivisor-api/src/shared_disks.rs::redacted` | — | 코드 |
| 이미 그 값이면 쓰지 않는다 | `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared` | — | 코드 |
| 공유 풀의 평문 raw 디스크만 공유한다 | `crates/orbivisor-types/src/storage.rs::shared_volume_problem` `crates/orbivisor-types/src/storage.rs::is_shared` `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared` `crates/orbivisor-api/src/volumes.rs::check_new_volume` | — | 코드 |
| 볼륨은 처음부터 공유로 만들 수 있다 | `crates/orbivisor-api/src/volumes.rs::check_new_volume` `crates/orbivisor-api/src/volumes.rs::check_source` `crates/orbivisor-api/src/volumes.rs::create_volume` | — | 코드 |
| 스냅샷이 있거나 템플릿이 쓰는 볼륨은 공유로 바꾸지 않는다 | `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared` `crates/orbivisor-api/src/snapshots.rs::count_snapshots` `crates/orbivisor-api/src/shared_disks.rs::running` `crates/orbivisor-api/src/ft_api.rs::check_free` `crates/orbivisor-api/src/ft_api.rs::holds` | — | 코드 |
| 쓰는 VM이 켜져 있으면 공유를 바꾸지 않는다 | `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared` `crates/orbivisor-api/src/shared_disks.rs::running` `crates/orbivisor-api/src/vms.rs::vm_uses_volume` | — | 코드 |
| 둘 이상의 VM이 쓰는 동안은 공유를 끄지 않는다 | `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared` | `crates/orbivisor-api/tests/disk_move.rs::shared_volumes_attach_to_several_vms` | 시험 |
| 공유 볼륨의 주인은 풀이다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz/owners.rs::put_vm` `crates/orbivisor-api/src/authz/owners.rs::around_volume` | — | 코드 |
| 다른 VM이 쓰는 공유 볼륨은 그 VM들의 디스크 권한도 있어야 다룬다 | `crates/orbivisor-api/src/authz/mod.rs::require_shared_users` `crates/orbivisor-api/src/authz/mod.rs::require_volumes` `crates/orbivisor-api/src/vm_disks.rs::attach_disk` `crates/orbivisor-api/src/volumes.rs::resize_volume` `crates/orbivisor-api/src/backup_api.rs::open_restore_session` | `crates/orbivisor-api/tests/disk_move.rs::a_shared_volume_needs_rights_on_the_vms_using_it` | 시험 |
| 모든 노드가 기능을 알릴 때만 공유 볼륨을 쓴다 | `crates/orbivisor-types/src/node.rs::SHARED_DISKS` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared` `crates/orbivisor-api/src/volumes.rs::check_new_volume` `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 공유 볼륨은 여러 VM에 붙고 나머지는 VM 하나에만 붙는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vm_disks.rs::attach_disk` | `crates/orbivisor-api/tests/disk_move.rs::shared_volumes_attach_to_several_vms` | 시험 |
| 디스크 줄의 공유 표시는 볼륨을 따른다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vm_disks.rs::attach_disk` | `crates/orbivisor-api/tests/disk_move.rs::shared_volumes_attach_to_several_vms` | 시험 |
| 상태 머신의 볼륨 배타 검사는 공유 디스크를 뺀다 | `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` | `crates/orbivisor-cluster/src/exclusive.rs::shared_disks_are_not_exclusive` | 시험 |
| 템플릿은 공유 볼륨을 갖지 않는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::convert_template` | — | 코드 |
| 공유 디스크가 있는 VM은 한 시점을 잡는 작업을 하지 않는다 | `crates/orbivisor-api/src/tasks.rs::check_shared_disks` `crates/orbivisor-api/src/shared_disks.rs::refuse_shared` `crates/orbivisor-api/src/snapshots.rs::create_snapshot` `crates/orbivisor-api/src/snapshots.rs::clone_vm` `crates/orbivisor-api/src/backups.rs::check_backup` `crates/orbivisor-api/src/backups.rs::start_backup` `crates/orbivisor-api/src/vm_exports.rs::export_vm` `crates/orbivisor-api/src/vm_encrypt.rs::encrypt_vm` `crates/orbivisor-api/src/snapshots.rs::plan_clone` `crates/orbivisor-api/src/snapshots.rs::check_auto_snapshot` | `crates/orbivisor-api/tests/disk_move.rs::shared_volumes_attach_to_several_vms` | 시험 |
| 공유 볼륨은 볼륨 스냅샷과 볼륨 복사의 출처가 되지 않는다 | `crates/orbivisor-api/src/tasks.rs::check_shared_disks` `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot` `crates/orbivisor-api/src/volume_snapshots.rs::check_snapshot_support` `crates/orbivisor-types/src/storage.rs::pool_kind_supports_snapshots` `crates/orbivisor-api/src/volumes.rs::check_source` `crates/orbivisor-api/src/volumes.rs::create_volume` | — | 코드 |
| 백업 작업은 공유 디스크가 있는 VM을 건너뛴다 | `crates/orbivisor-api/src/backup_jobs.rs::dispatch` `crates/orbivisor-api/src/backup_jobs.rs::take` | — | 코드 |
| 공유 볼륨은 쓰는 VM이 모두 꺼졌을 때만 늘린다 | `crates/orbivisor-api/src/volumes.rs::resize_volume` | — | 코드 |
| QEMU는 공유 디스크를 호스트 캐시 없이 함께 쓰기로 연다 | `crates/orbivisor-qemu/src/cmdline.rs::build_cmdline` `crates/orbivisor-driver/src/qemu.rs::open_disk_nodes` `crates/orbivisor-driver/src/qemu.rs::add_disk` `crates/orbivisor-driver/src/disk_fds.rs::open_disk` | `crates/orbivisor-qemu/src/cmdline.rs::shared_disks_open_without_host_cache_and_share_writes` | 시험 |
| 공유 디스크의 SELinux 레이블에는 VM의 범주가 없다 | `crates/orbivisor-driver/src/disk_fds.rs::open_disks` `crates/orbivisor-driver/src/qemu.rs::running_label` `crates/orbivisor-driver/src/selinux.rs::SHARED` | — | 코드 |
| 노드는 공유 볼륨을 늘 공유로 활성화한다 | `crates/orbivisor-reconciler/src/resolve.rs::disk` `crates/orbivisor-reconciler/src/resolve.rs::set_disks_shared` `crates/orbivisor-driver/src/storage/lvm.rs::share_volume` `crates/orbivisor-driver/src/storage/lvm.rs::activate_shared` | — | 코드 |
| 한 VM의 정리가 다른 VM이 쓸 수 있는 공유 볼륨을 끄지 않는다 | `crates/orbivisor-reconciler/src/worker.rs::deactivate_disks` `crates/orbivisor-reconciler/src/worker.rs::shared_elsewhere` `crates/orbivisor-reconciler/src/resolve.rs::disk` `crates/orbivisor-reconciler/src/resolve.rs::resolve_activated` | — | 코드 |
| CLI는 공유 켜기와 끄기를 한 명령으로 한다 | `crates/orbivisorctl/src/disk_move.rs::volume_share` | — | 코드 |
| CLI는 빈 볼륨만 공유로 만들고 기본 형식은 raw다 | `crates/orbivisorctl/src/cli.rs::VolumeCmd` `crates/orbivisorctl/src/cli.rs::run_cli` | — | 코드 |
| 웹은 공유할 수 없는 볼륨의 메뉴를 까닭과 함께 막는다 | `web/src/storage/VolumesPage.tsx::shareReason` `web/src/storage/pools.ts::isShared` | `web/src/storage/VolumesPage.test.tsx` | 시험 |
| 웹은 다른 VM이 쓰는 공유 볼륨도 붙일 수 있게 보인다 | `web/src/vms/form/useVmEdit.tsx::freeVolumes` `web/src/vmBuilder/model/parts.ts::freeVolumes` | — | 코드 |

## 확인 메모

- **계보**:
  - 계획 194 1부에서 CephFS를 공유 디스크를 둘 수 있는 공유 파일 풀에 포함했다.
  - 설계 `docs/superpowers/specs/2026-12-17-disk-move-shared-disk-design.md` §4.3~5.5와 계획 121이 공유 볼륨, 배타 검사의 예외, 막는 작업,
    기능 `shared-disks`를 만들었다. 이 규칙을 고친 뒤 계획은 찾지 못했다.
  - 계획 121의 보안 검토가 쓰는 VM마다의 디스크 권한(`require_shared_users`)을 더했다.
  - 계획 121의 실험실 확인에서 디스크 fd를 `O_DIRECT`로 열도록 고쳤다(리눅스에서 `cache.direct=on`인 fdset을 QEMU가 거절했다).
- **실기 확인**: 계획 121은 공유 LVM의 raw 볼륨을 VM 둘에 붙여 함께 쓰기, 스냅샷·복제의 409, 노드 로컬 풀의 400을 실험실에서 확인했다고
  적었다. NFS·RBD 풀에서 함께 쓰기를 확인했다는 기록은 찾지 못했지만, 확인하지 않았다고 밝힌 문장도 없어 "실기 미확인"을 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/storage.md`의 공유 디스크 절과 `shared_volume_problem`의 노드 로컬 풀 거절 문구는 가능한 풀에서 CephFS를 빼지만, 같은 함수가 부르는 `is_shared`는 CephFS를 허용한다.
  - 설계 §5.5·§4.4 — 백업 작업은 그 VM을 건너뛰고 실행 기록에 까닭을 남긴다 — 코드는 지워진 VM과 똑같이 넘기며 까닭을 남기지 않는다.
    안내서는 "작업이 건너뜀"이라고만 쓴다.
  - 설계 §5.5 — 볼륨 스냅샷은 409 `shared_disk`로 거절한다 — RBD 풀에서만 그렇다. NFS·CephFS·디렉터리·공유 LVM 풀은 raw 스냅샷을 담지 못해 그 전에
    400 `snapshot_unsupported`다.
  - 설계 §5.5 — 붙이기는 VM의 `vm.disk`와 풀의 `storage.allocate`면 된다 — 코드는 그 볼륨을 쓰는 모든 VM의 `vm.disk`(또는 `vm.config`)도
    요구한다. 안내서는 코드와 같다.
  - 설계 §5.5 — 웹의 볼륨 만들기에 "여러 VM이 함께 쓰기"가 있다 — 웹의 만들기 화면(`web/src/storage/create/VolumeCard.tsx`)에는 없다. 웹에서는
    만든 뒤 줄 메뉴로 켠다. 안내서는 만들기 선택을 적지 않았다.
  - 설계 §5.5 — 공유 바꾸기는 아무 VM·템플릿·스냅샷도 쓰지 않을 때만 되고 아니면 409 `volume_in_use`다 — 코드는 꺼진 VM이 쓰면 받고(끄기는
    하나까지), 까닭마다 `vm_running`·`vm_has_snapshots`·`volume_has_snapshots`·`shared_disk`로 나눈다.
  - 설계 §4.4·§5.5 — 공유 데이터는 VM을 모두 끈 뒤 볼륨 복사로 지킬 수 있고, 볼륨 복사는 켜진 VM이 쓸 때만 막는다 — 코드는 VM이 모두
    꺼져 있어도 공유 볼륨을 출처로 한 복사를 409 `shared_disk`로 막는다. 안내서("볼륨 스냅샷·볼륨 복사도 없다")는 코드와 같다.
  - `PUT /volumes/{key}/shared`의 API 설명(`crates/orbivisor-api/src/shared_disks.rs::set_volume_shared`) — 볼륨 풀의 `storage.allocate`가 든다 —
    아직 공유가 아닌 볼륨이 VM에 붙어 있으면 주인이 VM이라 그 VM의 `storage.allocate`를 본다.
  - `web/src/storage/VolumesPage.tsx::shareReason`의 주석 — 서버도 같은 규칙으로 409다 — 풀·형식 조건은 서버가 400으로 거절하고, 켜기에
    실패해 `failed`로 남은 VM은 웹이 꺼진 것으로, 서버가 켜진 것으로 본다(남은 의문). 떼는 중인 디스크만 쥔 켜진 VM은 웹이 세지 않아 메뉴는
    열려 있고 서버가 409 `vm_running`으로 거절한다.
- **시험 범위** `crates/orbivisor-api/tests/disk_move.rs::changing_sharing_does_not_show_the_wrapped_key`는 응답의 키 가림을 확인한다. VM과 볼륨의 동시 변경은 코드로 판정했다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS의 풀 공유 여부는 형식 시험이 단언한다. 개별 볼륨의 공유 변경, 공유 raw 스냅샷 거절과 켜진 VM 디스크 복사 거절은 코드로 확인했다.
  - 둘 이상의 VM이 쓰는 동안은 공유를 끄지 않는다: "하나만 남았다".
  - 다른 VM이 쓰는 공유 볼륨은 그 VM들의 디스크 권한도 있어야 다룬다: "복원 세션". 나머지 거절도 시험은 403과 404를 모두 통과시키며,
    403으로 정해지는 것은 코드로 확인했다.
  - 모든 노드가 기능을 알릴 때만 공유 볼륨을 쓴다: "만들기와 붙이기"와 공유 끄기. "롤링 업그레이드 중"의 단언은 `ORBIVISOR_UPGRADE_FROM`으로 준
    앞 판이 `shared-disks`를 모를 때만 돌고 공유 켜기만 본다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않고, 이 요구사항의
    시험 근거는 이 단언뿐이다(대장 `Q-1791`).
  - 디스크 줄의 공유 표시는 볼륨을 따른다: "공유가 아닌 볼륨에 표시를 적는다".
  - 공유 디스크가 있는 VM은 한 시점을 잡는 작업을 하지 않는다: VM 스냅샷의 `dry_run`, "꺼진 VM의 백업·복제·내보내기·암호화", "켜진 VM".
    시험은 VM 스냅샷만 부르므로 나머지 넷을 막는 `check_shared_disks`는 지나지 않는다.
  - QEMU는 공유 디스크를 호스트 캐시 없이 함께 쓰기로 연다: "켜진 VM에 붙일 때", "RBD 공유 볼륨".
  - 웹은 공유할 수 없는 볼륨의 메뉴를 까닭과 함께 막는다: 기능을 모르는 노드가 있거나, ISO이거나, 사용자에게 `storage.allocate`가
    없으면 메뉴를 보이지 않는 것(시나리오로 쓰지 않은 본문의 조건).
  - 근거를 `코드`로 둔 앞의 두 요구사항도 시험이 일부를 지난다: `shared_volumes_attach_to_several_vms`가 붙지 않은 볼륨의 공유 켜기(200)와
    노드 로컬 풀의 qcow2 볼륨에 대한 400을 단언하지만, 붙은 VM의 디스크 줄이나 어느 조건으로 거절됐는지는 보지 않는다.
- **다루지 않는 것**:
  - 공유 볼륨 옮기기(모두 꺼진 뒤 공유 풀로만)와 그 권한 — `volume-move`
  - 디스크 붙이기·떼기의 버스·serial·멱등 규칙 — `vm-disks`, 볼륨 만들기·늘리기·지우기의 공통 규칙 — `volumes`
  - 풀이 공유인지와 그 설정 바꾸기 — `storage-pools`, 공유 LVM의 잠금 — `shared-lvm`
  - 볼륨 스냅샷과 볼륨에서 만들기의 나머지 — `volume-snapshots`, VM 스냅샷과 예약 스냅샷 — `vm-snapshots`
  - 겹치는 규칙: "공유 볼륨은 볼륨 스냅샷과 볼륨 복사의 출처가 되지 않는다"는 `volume-snapshots`의 "공유 볼륨은 찍거나 복사하지 않는다"와 같은
    규칙이다. 한쪽을 고치면 다른 쪽도 고친다.
  - 울타리 토큰은 `PUT /volumes/{key}/shared`를 부르지 못한다(403 `fence_violation`, 정해진 쓰기 경로에 없다) — `api-tokens`
  - 선언형 적용은 있는 볼륨의 `shared`를 바꾸지 않는다(계획의 문제 `immutable`, `spec`에서 바꿀 수 있는 칸은 `size_bytes`뿐이다) —
    `volumes`, `declarative-apply`
  - 폴더 할당량은 공유 볼륨의 크기를 쓰는 VM마다 센다 — `folder-quotas`
  - 백업·백업 작업의 나머지 — `backups`, `backup-jobs`, 복원(쓰기) 세션 — `backup-api`
  - 템플릿과 VM 복제 — `templates-clones`, 내보내기 — `vm-export`, 암호화 — `disk-encryption`
  - 라이브 마이그레이션의 디스크별 풀(공유 풀의 디스크는 400) — `local-disk-migration`
  - VMware multi-writer 디스크를 공유 볼륨 하나로 옮기기 — 조건은 `vmware-preflight`, 복사는 `vmware-sync`, 붙이기는 `vmware-cutover`
  - SCSI 영구 예약, 쿠버네티스 RWX 볼륨, 암호화 공유 볼륨은 없는 기능이다(안내서가 하지 않는다고 적었다).
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 공유 LVM의 공유 볼륨은 늘리다 남은 0 채우기를 마치지 않고 켜진다. 지금 동작 — 늘린 부분의 0 채우기가 실패하면 LV에 태그
    `opl-zero-from-…`이 남고, 보통 볼륨은 다음에 켤 때 남은 부분을 채운다. 공유 볼륨은 늘 `share_volume`으로 켜는데 이 함수는 태그를 보지
    않는다. 의심하는 까닭 — `activate_ready`의 주석은 남은 부분에 지운 볼륨의 옛 데이터가 있을 수 있고 쓰기 시작한 뒤에 채우면 쓴 데이터를
    지운다고 적었다. 그대로 켜면 게스트가 옛 데이터를 읽을 수 있고, 게스트가 쓴 뒤 다시 늘리거나 공유를 끄고 켜면 태그의 위치부터 0으로 채워
    그 데이터를 지운다. `share_volume`의 주석은 마이그레이션 원본이 이미 채웠다고 전제하지만 공유 볼륨은 VM 시작도 이 길이고, `shared-lvm`의
    "늘린 raw 볼륨은 새 부분을 0으로 채운 뒤에만 내준다"와도 어긋난다. 앵커 — `crates/orbivisor-driver/src/storage/lvm.rs::share_volume`,
    `crates/orbivisor-driver/src/storage/lvm.rs::activate_ready`, `crates/orbivisor-driver/src/storage/lvm.rs::zero_pending`,
    `crates/orbivisor-reconciler/src/resolve.rs::disk`.
  - 결함 의심: 늘리기 Task는 공유 볼륨을 쓰는 첫 VM만 다시 본다. 지금 동작 — API는 쓰는 VM이 모두 꺼졌는지 보지만, Task는 목록의 첫 VM의
    전원만 본다. Task가 `pending`인 동안 둘째 VM이 켜지면 막는 곳이 없다(켜기는 `running`인 늘리기 Task만 기다린다). 의심하는 까닭 — 다른
    VM의 QEMU가 연 채로 저장소를 늘려 "모두 꺼졌을 때만"이 깨진다. `volume-move`의 옮기기 실행기에도 같은 의심이 있다. 앵커 —
    `crates/orbivisor-api/src/tasks.rs::resize_volume`, `crates/orbivisor-api/src/tasks.rs::grow_storage`,
    `crates/orbivisor-reconciler/src/resolve.rs::disk`.
  - 결함 의심: 다른 VM이 쓰는 공유 볼륨이 클러스터 사이 옮기기로 원본에서 사라진다. 지금 동작 — 옮길 수 있는지 보는 검사가 공유 디스크를
    보지 않고, 확정 뒤 정리가 옮긴 VM의 디스크마다 볼륨 기록을 지운다. 남은 VM의 디스크 줄은 없는 볼륨을 가리키고, 대상의 볼륨은 공유가
    아니다. 의심하는 까닭 — 볼륨 지우기 API는 쓰는 VM이 있으면 409 `volume_in_use`이고, VMware 정리는 다른 VM이 쓰는 공유 볼륨을 남긴다.
    앵커 — `crates/orbivisor-api/src/fleet_move.rs::check_movable`, `crates/orbivisor-api/src/fleet_commit.rs::remove_records`,
    `crates/orbivisor-api/src/fleet_incoming.rs`(대상 볼륨의 `shared: false`).
  - 결함 의심: 암호화 볼륨을 출처로 공유 볼륨을 만들면 암호화된 공유 볼륨이 생긴다. 지금 동작 — 공유 조건은 요청 본문의 `encryption`만 보고,
    그 뒤 출처의 공급자로 암호화를 채운다. 의심하는 까닭 — 암호화 볼륨은 공유할 수 없다는 규칙을 비켜 간다(그래서 요구사항은 만들기 요청의
    `spec`만 말한다). 앵커 — `crates/orbivisor-api/src/volumes.rs::create_volume`,
    `crates/orbivisor-api/src/volumes.rs::check_new_volume`.
  - 결함 의심: 디렉터리 풀의 `shared`를 끄면 공유 볼륨이 노드 로컬 풀에 남는다. 지금 동작 — 풀을 로컬로 바꾸는 검사는 VM의 노드와
    마이그레이션만 본다. 의심하는 까닭 — 공유 볼륨은 공유 풀에만 둔다는 조건이 깨지고, 다른 노드의 VM에 붙이면 서로 다른 파일을 쓸 수 있다.
    앵커 — `crates/orbivisor-api/src/resources.rs::check_pool_local`.
  - 결함 의심: 볼륨에 끝나지 않은 Task가 있어도 공유를 바꾼다. 지금 동작 — 준비됨(`phase`)도 볼륨 Task도 보지 않는다. 노드 로컬 풀로 옮기기가
    받아들여진 뒤 공유를 켜면 공유 볼륨이 노드 로컬 풀로 옮겨진다. 의심하는 까닭 — 옮기기·늘리기는 준비되지 않은 볼륨을 거절하고, 옮기기는
    공유 볼륨의 로컬 풀 이동을 400으로 막는다. 앵커 — `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared`,
    `crates/orbivisor-api/src/tasks/volume_move.rs::run`.
  - 결함 의심: 볼륨을 쓴 뒤 VM 스펙 쓰기가 실패하면 표시가 어긋난 채 남는다. 지금 동작 — 볼륨과 VM을 따로 쓰고, 다시 불러도 볼륨 값이 이미
    같아 VM을 고치지 않고 200이다. 의심하는 까닭 — 막는 작업의 검사와 배타 검사는 VM 디스크 줄의 `shared`를 보므로, 켜기가 반쯤 되면 그 VM은
    스냅샷·백업을 할 수 있다. 앵커 — `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared`,
    `crates/orbivisor-api/src/tasks.rs::check_shared_disks`.
  - 결함 의심: VM 스냅샷에 담긴 뗀 볼륨도 공유로 바뀌고, 되돌리면 표시가 어긋난다. 지금 동작 — 공유 켜기는 지금 쓰는 VM의 스냅샷만 세고,
    되돌리기 Task는 스냅샷의 디스크 줄(`shared` 없음)을 그대로 쓴다. 그 사이 다른 VM이 붙였으면 되돌리기가 실패하지만, 붙이지 않았으면 공유
    볼륨이 공유 아닌 줄로 붙는다. 의심하는 까닭 — 볼륨 지우기는 같은 볼륨을 409 `volume_in_snapshot`으로 막고, 디스크 줄은 볼륨과 같다고
    `DiskSpec.shared`의 주석이 적었다. 앵커 — `crates/orbivisor-api/src/shared_disks.rs::set_volume_shared`,
    `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec`.
  - 결함 의심: 공개 백업 API의 읽기 세션은 공유 디스크가 있는 VM도 받는다. 지금 동작 — 세션 열기도 Task 만들기의 공유 검사도
    `BackupApiSession`을 막지 않는다. 의심하는 까닭 — 같은 VM의 백업은 409 `shared_disk`이고(안내서도 백업할 수 없다고 적었다), 다른 VM이
    쓰는 디스크의 한 시점을 잡을 수 없는 것은 같다. 앵커 — `crates/orbivisor-api/src/backup_api.rs::open_backup_session`,
    `crates/orbivisor-api/src/tasks.rs::check_shared_disks`.
  - 결함 의심: 켜기에 실패해 phase가 `failed`로 남은 꺼진 VM을 켜진 것으로 본다. 지금 동작 — 공유 켜기·끄기는 409 `vm_running`, 늘리기는 409
    `shared_disk`다. 의심하는 까닭 — `is_stopped`와 웹은 `failed`를 꺼짐으로 본다. 앵커 — `crates/orbivisor-api/src/shared_disks.rs::running`,
    `crates/orbivisor-api/src/volumes.rs::resize_volume`, `crates/orbivisor-api/src/vms.rs::is_stopped`.
  - 핫플러그로 뗀 뒤와 마이그레이션을 보낸 뒤의 정리는 같은 노드의 다른 VM이 공유 볼륨을 쓰는지 보지 않고 비활성화를 부른다
    (`crates/orbivisor-api/src/tasks/hotplug.rs::deactivate`, `crates/orbivisor-api/src/incoming.rs::deactivate_disks`). reconciler는 본다. 다른
    QEMU가 LV를 열고 있으면 비활성화가 실패하고 경고만 남을 것으로 보이지만 확인하지 못했다. reconciler도 다른 VM의 스펙만 보므로, 스펙에서
    빠졌지만 그 QEMU가 아직 쥔(떼는 중인) 공유 볼륨에는 비활성화를 부른다(`crates/orbivisor-reconciler/src/worker.rs::shared_elsewhere`).
  - VM 스냅샷이 있는 VM에 공유 볼륨을 붙이는 것은 막지 않는다(공유 켜기는 막는다). 의도인지 정하지 못했다.
  - 공유 바꾸기와 다른 노드가 받은 VM 붙이기가 엇갈리는 경쟁은 설계 §8이 남긴 것으로 적었다(`vm_lock`은 노드 안에서만 막는다).
