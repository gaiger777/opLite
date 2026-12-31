# ceph-keys

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 storage · 계보 계획 131, 181, 194 · 안내서 `docs/guide/storage.md#ceph-자동-구성`

## Purpose

Ceph 클라이언트 키 교체는 노드가 관리 Ceph의 RBD 풀과 CephFS를 쓸 때 필요한 이름과 키를 같은 세대로 바꾸고, 바꾼 뒤 남은 옛
키를 지운다. 한 Ceph 이름에는 키가 하나뿐이라 세대마다 새 이름을 쓰므로 켜진 VM을 멈추지 않는다. 키를 주기적으로 바꾸거나 샌 키를
없애려는 클러스터 관리자가 API·CLI·웹의 Ceph 화면으로 쓴다.

## Requirements

### Requirement: 키 바꾸기는 다음 세대의 Task를 만든다

API는 `POST /ceph/keys/rotate`를 받으면 지금 세대에 1을 더한 세대로 바꾸는 Task `ceph-key-rotate`를 온라인 모니터 노드 가운데 id가 가장
작은 노드에 만들고 202로 답해야 한다(SHALL).

#### Scenario: 한 번도 바꾸지 않은 클러스터

- **GIVEN** Ceph가 준비됐고 지금 클라이언트는 0세대 `client.orbivisor`다
- **WHEN** 관리자가 `POST /ceph/keys/rotate`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `ceph-key-rotate`, `spec.op.generation`이 1, `spec.target`이 `Ceph` 리소스의 id인 Task다
- **AND** 감사 로그의 설명은 `ceph key rotate client.orbivisor-1`이다

### Requirement: 옛 키 지우기는 남은 옛 이름 모두를 대상으로 한다

API는 `POST /ceph/keys/revoke`를 받으면 아직 지우지 않은 옛 RBD와 마운트 이름 모두를 지우는 Task `ceph-key-revoke`를 온라인 모니터 노드
가운데 id가 가장 작은 노드에 만들고 202로 답해야 한다(SHALL).

#### Scenario: 옛 이름이 둘 남았다

- **GIVEN** 지금은 2세대이고 `client.orbivisor`와 `client.orbivisor-1`을 아직 지우지 않았다
- **WHEN** 관리자가 `{}`로 `POST /ceph/keys/revoke`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `ceph-key-revoke`인 Task다
- **AND** 감사 로그의 설명은 `ceph key revoke client.orbivisor, client.orbivisor-1`이다

#### Scenario: 세션 확인을 넘긴다

- **WHEN** 같은 상태에서 `{"force": true}`로 부른다
- **THEN** 202이고 `spec.op.force`는 `true`이며 감사 로그의 설명 끝에 ` force`가 붙는다

#### Scenario: 모르는 칸

- **WHEN** `{"generation": 0}`으로 부른다
- **THEN** 400 `invalid_request`다(지울 세대를 고를 수 없다)

### Requirement: 키 교체에는 클러스터 관리 권한이 있어야 한다

API는 루트의 `cluster.admin`이 없는 사용자의 `POST /ceph/keys/rotate`와 `POST /ceph/keys/revoke`를 403으로 거절해야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **GIVEN** 역할이 `viewer`인 사용자가 있다
- **WHEN** 그 사용자가 키 바꾸기나 옛 키 지우기를 부른다
- **THEN** 403 `forbidden`이고 Task를 만들지 않는다

### Requirement: 모든 노드가 기능을 알릴 때만 받는다

API는 기능 `ceph-key-rotation`을 알리지 않은 노드(위트니스 포함)가 하나라도 있으면 키 바꾸기와 옛 키 지우기를 409 `cluster_upgrading`으로
거절해야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중

- **GIVEN** `ceph-key-rotation`을 모르는 판의 노드가 남아 있다
- **WHEN** 새 노드에서 `POST /ceph/keys/rotate`나 `POST /ceph/keys/revoke`를 부른다
- **THEN** 409 `cluster_upgrading`이고 메시지에 그 노드의 이름이 있다

#### Scenario: Ceph가 없는 섞인 클러스터

- **GIVEN** 옛 판 노드가 남아 있고 Ceph를 세우지 않았다
- **WHEN** 키 바꾸기를 부른다
- **THEN** 404가 아니라 409 `cluster_upgrading`이다(기능 확인이 먼저다)

### Requirement: 준비된 Ceph와 온라인 모니터 노드가 있어야 한다

API는 키 바꾸기와 옛 키 지우기를 Ceph가 없으면 404 `not_found`로, 부트스트랩이 끝나지 않았으면 409 `ceph_not_ready`로, 그 뒤 옛 키(지우기만)와
키 Task의 확인을 지나고도 온라인인 모니터 노드가 없으면 409 `node_offline`으로 거절해야 한다(SHALL).

#### Scenario: Ceph가 없다

- **WHEN** Ceph를 세우지 않은 클러스터에서 키 바꾸기를 부른다
- **THEN** 404 `not_found`다

#### Scenario: 부트스트랩 중

- **GIVEN** `Ceph` 리소스의 `phase`가 `bootstrapping`이다
- **WHEN** 키 바꾸기를 부른다
- **THEN** 409 `ceph_not_ready`다

#### Scenario: 모니터 노드가 모두 꺼졌다

- **GIVEN** `phase`는 `ready`이고 끝나지 않은 키 Task가 없지만 모니터 노드가 모두 오프라인이다
- **WHEN** 키 바꾸기를 부른다
- **THEN** 409 `node_offline`이다

#### Scenario: 모니터 노드가 모두 꺼졌고 옛 키도 없다

- **GIVEN** `phase`는 `ready`이고 모니터 노드가 모두 오프라인이며 키를 한 번도 바꾸지 않았다
- **WHEN** 옛 키 지우기를 부른다
- **THEN** `node_offline`이 아니라 409 `ceph_no_old_key`다(옛 키 확인이 먼저다)

### Requirement: 키 Task는 한 번에 하나만 받는다

API는 끝나지 않은 `ceph-key-rotate`·`ceph-key-revoke`·`ceph-fs-create` Task가 있으면 새 키 바꾸기와, 지울 옛 키가 남아 있을 때의 옛 키 지우기를 409
`ceph_busy`로 거절해야 한다(SHALL).

#### Scenario: 바꾸는 중에 다시 바꾼다

- **GIVEN** `ceph-key-rotate` Task가 끝나지 않았다
- **WHEN** `POST /ceph/keys/rotate`를 다시 부른다
- **THEN** 409 `ceph_busy`이고 메시지에 그 Task의 id가 있다

#### Scenario: 옛 키가 남은 채 바꾸는 중에 지운다

- **GIVEN** 지금 1세대이고 0세대가 옛 키로 남았으며, 2세대로 바꾸는 `ceph-key-rotate` Task가 끝나지 않았다
- **WHEN** `{}`로 `POST /ceph/keys/revoke`를 부른다
- **THEN** 409 `ceph_busy`다

#### Scenario: 그 Task의 노드가 꺼졌다

- **GIVEN** 끝나지 않은 키 Task를 맡은 노드가 오프라인이다
- **WHEN** 키 바꾸기를 부른다
- **THEN** 409 `ceph_busy`이고 메시지는 그 노드를 되살리거나 `cluster remove-node`로 빼라고 알린다

#### Scenario: 파일 시스템을 만드는 중이다

- **GIVEN** `ceph-fs-create`가 끝나지 않았고 옛 RBD 키가 남아 있다
- **WHEN** 키 바꾸기나 옛 키 지우기를 부른다
- **THEN** 두 요청 모두 409 `ceph_busy`다

#### Scenario: 다른 Ceph Task가 돈다

- **GIVEN** 같은 모니터 노드에서 `ceph-pool-create` Task가 돌고 있다
- **WHEN** 키 바꾸기를 부른다
- **THEN** 202로 받고, 키 Task는 그 노드의 `Ceph` 줄에서 앞 Task가 끝난 뒤 시작한다

### Requirement: 지울 옛 키가 없으면 지우기를 받지 않는다

API는 `keys.client_old`에 옛 RBD 키가 없으면 키 Task가 도는 중이어도 `POST /ceph/keys/revoke`를 409 `ceph_no_old_key`로 거절해야
한다(SHALL).

#### Scenario: 바꾼 적이 없다

- **GIVEN** 키를 한 번도 바꾸지 않은 준비된 Ceph가 있다
- **WHEN** `{}`로 `POST /ceph/keys/revoke`를 부른다
- **THEN** 409 `ceph_no_old_key`다

#### Scenario: 첫 교체가 도는 동안

- **GIVEN** 0세대에서 1세대로 바꾸는 `ceph-key-rotate` Task가 노드를 기다리고 있다
- **WHEN** `{}`로 `POST /ceph/keys/revoke`를 부른다
- **THEN** `ceph_busy`가 아니라 409 `ceph_no_old_key`다(지금 키를 바꾸기 전이라 옛 키가 아직 없다)

### Requirement: 세대마다 새 클라이언트 이름을 쓴다

노드는 0세대의 RBD 이름을 `client.orbivisor`, 마운트 이름을 `client.orbivisor-fs`로 정하고 1세대부터 각 이름 뒤에 `-N`을 붙여야 한다(SHALL).

#### Scenario: 이름

- **WHEN** 0세대와 3세대의 이름을 만든다
- **THEN** 풀에 적는 사용자 id는 각각 `orbivisor`와 `orbivisor-3`이다

#### Scenario: 마운트 이름

- **WHEN** 0세대와 2세대의 마운트 이름을 만든다
- **THEN** 풀의 사용자 id는 각각 `orbivisor-fs`와 `orbivisor-fs-2`다

### Requirement: 파일 시스템 이름을 기록한 뒤에는 RBD 권한을 풀마다 계산한다

대표 모니터의 에이전트와 키 교체 Task는 `status.fs`가 있으면 mon의 `profile rbd`를 유지하고 osd·mgr에는 대상 풀마다 `profile rbd pool=이름`을 주어야 한다(SHALL).

#### Scenario: 파일 시스템을 만들기 전의 교체

- **GIVEN** `status.fs`가 없다
- **WHEN** 2세대의 키를 Ceph에 넣는다
- **THEN** 넣는 키링의 항목은 `[client.orbivisor-2]`이고 `caps osd`는 `profile rbd`다

#### Scenario: 등록한 풀과 용도 표시가 없는 풀이 섞여 있다

- **GIVEN** `status.fs`는 `files`이고 등록한 관리 RBD 풀 `vms`, 용도 표시가 없는 미등록 풀 `byhand`, `files-meta`, `files-data`가 있다
- **WHEN** 대표 노드가 Ceph 풀 목록과 관리 conf를 쓰는 RBD 풀 목록을 대조한다
- **THEN** osd·mgr의 대상은 이름순으로 중복을 뺀 `byhand`와 `vms`다
- **AND** 유효한 이름의 등록 풀은 Ceph 목록에 아직 없어도 넣고, 미등록 풀 중 `rgw`나 `mgr` 용도가 있으면 뺀다
- **AND** 등록 여부와 관계없이 `cephfs` 용도의 풀과 `files-meta`·`files-data`는 뺀다

#### Scenario: 대상 풀이 없다

- **WHEN** 파일 시스템 이름이 기록된 클러스터에서 RBD 대상이 하나도 없다
- **THEN** mon의 `profile rbd`만 남는다

#### Scenario: 준비된 클러스터의 풀 목록이 바뀐다

- **GIVEN** `phase=ready`이고 `status.fs`가 있으며 지금 1세대이고 0세대를 지우지 않았다
- **WHEN** 온라인 모니터 중 id가 가장 작은 노드가 `StoragePool`이나 `Ceph` 변경 또는 20초 주기로 다시 맞춘다
- **THEN** 이름 목록과 권한 조합이 마지막으로 적용한 것과 다르면 `client.orbivisor-1`과 `client.orbivisor`에 `ceph auth caps`를 적용한다
- **AND** 실패하면 경고를 남기고 다음에 다시 시도한다

### Requirement: 새 키는 저장소에 먼저 적고 비공개 파일로 Ceph에 넣는다

키 바꾸기 Task는 현재 RBD 키와 같은 형식의 새 키를 `keys.client_next`에, 마운트 키가 있으면 별도 새 키를 `keys.fs.next`에도 적은 뒤,
권한 0600인 임시 파일로만 `ceph auth import`에 넘기고 명령이 끝나면 파일 삭제를 시도해야 한다(SHALL).

#### Scenario: 새 키를 넣는다

- **GIVEN** 마운트 키가 없다
- **WHEN** 0세대에서 Task `ceph-key-rotate`가 돈다
- **THEN** `ceph auth import -i <Ceph 데이터 디렉터리>/tmp/opl-client-key.keyring`을 한 번 부르고 명령 줄에는 키가 없다
- **AND** 파일을 지우면 그 임시 파일은 없다. 삭제에 실패하면 경고를 남기고 `auth import` 결과를 그대로 돌려준다

#### Scenario: 두 종류를 함께 넣는다

- **GIVEN** 현재 RBD 키 형식은 `aes256k`이고 파일 시스템 이름과 마운트 키가 있다
- **WHEN** 1세대 키를 처음 만든다
- **THEN** 같은 형식으로 만든 RBD 키와 마운트 키를 각각 `ceph auth import`로 넣은 뒤 `waiting-for-nodes` 단계로 간다

### Requirement: 노드 키링은 살아 있는 모든 세대의 키를 담는다

위트니스가 아닌 Linux 노드는 모니터가 하나라도 있으면 설정을 맞출 때 지금·다음·옛 세대의 RBD 키를 권한 0600인 키링 하나에,
마운트 키를 권한 0600인 세대별 파일에 쓰고, 쓴 가장 새 세대가 노드 상태 `ceph_key_gen`(없으면 0으로 본다)과 다르면 그 칸에 알려야 한다(SHALL).

#### Scenario: 다른 용도의 파일은 남긴다

- **WHEN** 세대 파일을 정리할 때 관리 접두사와 확장자가 같은 임의 이름도 있다
- **THEN** 가운데 식별자가 `fs_client_id`로 다시 만든 표준 이름과 일치하고 더는 쓰지 않는 세대만 지운다

#### Scenario: 바꾸는 중의 키링

- **GIVEN** 지금 1세대이고, 2세대가 `client_next`에 있고, 0세대가 옛 키로 남았다
- **WHEN** 노드가 클라이언트 설정을 맞춘다
- **THEN** `/etc/orbivisor/ceph/ceph.client.orbivisor.keyring`에 `[client.orbivisor-1]`, `[client.orbivisor-2]`, `[client.orbivisor]`가 있다
- **AND** 노드 상태의 `ceph_key_gen`은 2가 된다

#### Scenario: 마운트 키 파일은 RBD 키링과 구분한다

- **GIVEN** 마운트 키가 1세대와 다음 2세대에만 있다
- **WHEN** 노드가 설정을 맞춘다
- **THEN** 클라이언트 디렉터리에 `ceph.client.orbivisor-fs-1.secret`과 `ceph.client.orbivisor-fs-2.secret`을 쓰고 0세대 파일은 지운다
- **AND** RBD 키링에 마운트 키가 없고 마운트 키 하나라도 빈 문자열이면 쓰기 전에 실패한다

#### Scenario: 바뀐 것이 없다

- **WHEN** 같은 키로 다시 맞춘다
- **THEN** 파일을 다시 쓰지 않고, `ceph_key_gen`이 이미 같으면 노드 상태도 쓰지 않는다

#### Scenario: 한 번도 바꾸지 않은 클러스터의 노드

- **GIVEN** 지금 0세대이고 다음 키도 옛 키도 없다
- **WHEN** 노드가 키링에 `[client.orbivisor]`를 쓴다
- **THEN** 노드 상태에 `ceph_key_gen` 칸은 생기지 않는다

#### Scenario: 다른 쓰기가 상태를 덮었다

- **GIVEN** 노드 상태의 `ceph_key_gen`이 키링의 세대와 달라졌다
- **WHEN** `Ceph` 리소스가 바뀌지 않은 채 20초가 지난다
- **THEN** 노드가 다시 맞추며 세대를 다시 알린다

#### Scenario: 저장된 키를 아직 열 수 없다

- **WHEN** 클라이언트 키 중 하나가 빈 문자열인 상태로 키링을 갱신한다
- **THEN** 갱신이 실패하고 기존 키링의 내용은 바뀌지 않는다

### Requirement: 온라인 노드가 모두 새 키를 쓴 뒤에만 바꾼다

키 바꾸기 Task는 온라인이고 위트니스가 아닌 모든 노드가 `ceph_key_gen`으로 새 세대를 알릴 때까지 10분 동안 기다리고, 그 안에 알리지 않은
노드가 있으면 지금 키를 바꾸지 않고 실패해야 한다(SHALL).

#### Scenario: 한 노드가 키링을 쓰지 못한다

- **GIVEN** 온라인 노드 `node3`이 클라이언트 키링을 쓰지 못한다
- **WHEN** 새 키를 Ceph에 넣고 10분이 지난다
- **THEN** Task는 `failed`이고 오류는 `nodes node3 did not write the new Ceph client key; the key was not switched`로 시작한다
- **AND** 지금 클라이언트 이름과 풀의 사용자는 그대로다

#### Scenario: 꺼진 노드

- **GIVEN** `node4`가 오프라인이다
- **WHEN** 키를 바꾼다
- **THEN** `node4`를 기다리지 않고 바꾸며, `node4`는 다시 켜진 뒤 키링을 맞출 때 새 키를 쓴다

### Requirement: 바꾸기 전에 멈춘 교체는 같은 키로 이어서 한다

키 바꾸기 Task는 지금 키를 바꾸기 전에 실패하거나 끊긴 교체의 `client_next`가 남아 있으면 새 키를 만들지 않고 그 키로 이어서 해야
한다(SHALL).

#### Scenario: 노드를 고친 뒤 다시 바꾼다

- **GIVEN** 1세대로 바꾸는 Task가 노드를 기다리다 실패했다
- **WHEN** `POST /ceph/keys/rotate`를 다시 부른다
- **THEN** 새 Task의 `generation`은 다시 1이고, 저장된 `client_next`의 키를 Ceph에 다시 넣고 이어서 바꾼다
- **AND** 그 사이 `GET /ceph`의 `client.rotating`은 `true`다

#### Scenario: 도는 중에 데몬이 다시 시작했다

- **GIVEN** 키 바꾸기 Task가 노드를 기다리는 중이다
- **WHEN** 그 노드의 orbivisord가 다시 시작한다
- **THEN** Task는 `interrupted: orbivisord restarted while the task was running`으로 실패하고 스스로 이어서 돌지 않는다
- **AND** `client_next`는 남아 다음 키 바꾸기가 그 키로 이어서 한다

#### Scenario: 이미 바꾼 세대의 Task

- **GIVEN** 지금 이미 1세대다
- **WHEN** `generation`이 1인 `ceph-key-rotate` Task가 한 번 더 돈다
- **THEN** Task는 성공하고 `ceph auth import`를 다시 부르지 않는다

### Requirement: 바꾸면 옛 키를 남기고 관리 풀의 사용자를 새 이름으로 바꾼다

키 바꾸기 Task는 온라인 노드가 모두 새 키를 쓴 뒤 새 키를 지금 키로 하고 앞 키를 바꾼 시각과 함께 옛 키로 남기며, `conf`가 지금 새 관리 풀에
적는 경로(기본 `/etc/orbivisor/ceph/ceph.conf`)와 같고 관리 이름을 쓰는 RBD·CephFS 풀의 사용자를 종류별 새 이름으로 바꿔야 한다(SHALL).

#### Scenario: 관리 풀 하나

- **GIVEN** Orbivisor가 만든 RBD 풀 `vmpool`의 `conf`가 `/etc/orbivisor/ceph/ceph.conf`이고 사용자가 `orbivisor`다
- **WHEN** 1세대로 바꾸는 Task가 성공한다
- **THEN** `Ceph` 리소스의 `keys.client_gen`은 1이고 `client_next`는 없고 `client_old`에는 0세대 하나가 `retired_at`(유닉스 초)과 함께 있다
- **AND** `vmpool`의 `spec.backend.user`는 `orbivisor-1`이다

#### Scenario: 마운트 키도 바꾼다

- **GIVEN** 관리 conf를 쓰는 CephFS 풀 `files`의 사용자가 `orbivisor-fs`다
- **WHEN** 1세대로 바꾸는 Task가 성공한다
- **THEN** 사용자는 `orbivisor-fs-1`이고 `keys.fs.next`는 비며 `keys.fs.old`의 0세대에 RBD와 같은 `retired_at`을 적는다

#### Scenario: 사람이 정한 사용자

- **GIVEN** 관리 conf를 쓰지만 사용자가 `admin`인 RBD 풀이 있다
- **WHEN** 키를 바꾼다
- **THEN** 그 풀의 사용자는 바뀌지 않는다

#### Scenario: 다른 conf를 쓰는 풀

- **GIVEN** 바깥 Ceph의 conf `/etc/ceph/other.conf`로 등록한 RBD 풀의 사용자가 `orbivisor`다
- **WHEN** 키를 바꾼다
- **THEN** 그 풀의 사용자는 바뀌지 않는다

### Requirement: 켜진 VM은 그대로 두고 그 뒤에 여는 디스크부터 새 이름을 쓴다

노드는 키를 바꾼 뒤 켜지는 VM, 마이그레이션을 받는 VM, 실행 중 새로 붙이는 디스크, 볼륨 명령, 풀 준비 확인에서 풀에 적힌 새 사용자로 RBD에
붙고, 도는 VM이 이미 연 디스크는 건드리지 않아야 한다(SHALL).

#### Scenario: 바꾼 뒤 켠다

- **GIVEN** 키를 1세대로 바꿔 풀 `vmpool`의 사용자가 `orbivisor-1`이다
- **WHEN** `vmpool`의 디스크를 쓰는 꺼진 VM을 켠다
- **THEN** QEMU는 그 디스크를 사용자 `orbivisor-1`로 연다

#### Scenario: 볼륨 명령과 풀 준비 확인

- **GIVEN** 풀 `vmpool`의 사용자가 `orbivisor-1`로 바뀌었다
- **WHEN** `vmpool`에 볼륨을 만들거나 지우고, 노드가 `vmpool`이 준비됐는지 확인한다
- **THEN** `rbd`와 `ceph` 명령은 `--id orbivisor-1`로 돈다

#### Scenario: 도는 VM에 디스크를 새로 붙인다

- **GIVEN** VM `web`이 `client.orbivisor`로 디스크를 연 채 돌고 있고, 그 뒤 키를 1세대로 바꿨다
- **WHEN** `web`에 `vmpool`의 볼륨을 실행 중에 붙인다
- **THEN** 새 디스크만 사용자 `orbivisor-1`로 열고, 먼저 연 디스크는 그대로 둔다

#### Scenario: 바꾸는 동안 켜져 있던 VM

- **GIVEN** VM `web`이 `client.orbivisor`로 디스크를 열고 돌고 있다
- **WHEN** 키를 1세대로 바꾼다
- **THEN** Task는 `web`을 멈추거나 다시 켜지 않고, `client.orbivisor`의 키는 지울 때까지 Ceph와 노드 키링에 남는다

#### Scenario: 바꾼 뒤 OSD를 더하는 노드

- **GIVEN** 키를 1세대로 바꾼 뒤 노드가 클라이언트 설정을 맞췄다
- **WHEN** 그 노드가 새 OSD가 up인지 클라이언트 설정으로 `ceph osd tree`를 읽는다
- **THEN** 명령은 `--id orbivisor-1`로 돈다

### Requirement: 옛 이름으로 붙은 세션이 있으면 지우지 않는다

옛 키 지우기 Task는 `force`가 아니면 모든 모니터의 세션 목록에서 옛 이름을 찾고, 하나라도 붙어 있으면 아무 키도 지우지 않고 그 이름과 주소를
담아 실패해야 한다(SHALL).

#### Scenario: VM이 옛 이름으로 돌고 있다

- **GIVEN** 1세대로 바꿨고 주소 `10.0.0.5:0`의 클라이언트가 `client.orbivisor`로 붙어 있다
- **WHEN** `{}`로 옛 키 지우기를 부른다
- **THEN** Task는 `failed`이고 오류에 `client.orbivisor (10.0.0.5:0)`이 있다
- **AND** `ceph auth del`을 부르지 않는다

#### Scenario: 옛 마운트 세션만 남았다

- **GIVEN** 1세대로 바꿨고 모니터에 `client.orbivisor-fs` 세션이 남아 있다
- **WHEN** `force` 없이 옛 키 지우기를 부른다
- **THEN** Task는 마운트 이름·주소와 유지보수 안내를 담아 실패하고 RBD 키도 마운트 키도 지우지 않는다

#### Scenario: 세션을 읽지 못한 모니터가 있다

- **GIVEN** 모니터 `node2`가 답하지 않는다
- **WHEN** `{}`로 옛 키 지우기를 부른다
- **THEN** Task는 `cannot list the sessions of mon node2`로 시작하는 오류로 실패하고 아무 키도 지우지 않는다

#### Scenario: force로 넘긴다

- **GIVEN** 옛 이름으로 붙은 클라이언트가 있다
- **WHEN** `{"force": true}`로 옛 키 지우기를 부른다
- **THEN** 세션을 읽지 않고 옛 이름을 지운다

### Requirement: 지운 옛 키는 Ceph와 저장소와 노드 키링에서 뺀다

옛 키 지우기 Task는 옛 이름마다 `ceph auth del`을 부른 뒤 `Ceph` 리소스에서 그 키를 빼고, 노드는 키링과 세대별 마운트 파일에서 해당 세대를 빼야 한다(SHALL).

#### Scenario: 붙은 세션이 없다

- **GIVEN** 1세대로 바꿨고 `client.orbivisor`로 붙은 세션이 없다
- **WHEN** 옛 키 지우기가 성공한다
- **THEN** `ceph auth del client.orbivisor`를 한 번 불렀고 `keys.client_old`는 비었다
- **AND** 노드 키링에 `[client.orbivisor]`의 옛 키가 없다

#### Scenario: 두 종류 모두 세션이 없다

- **WHEN** 0세대 RBD 키와 마운트 키를 지운다
- **THEN** 두 이름을 차례로 지운 뒤 `keys.client_old`와 `keys.fs.old`가 비고 에이전트가 0세대 마운트 파일을 지운다

#### Scenario: Ceph에서 지우다 실패했다

- **GIVEN** 옛 이름 둘 가운데 둘째의 `ceph auth del`이 실패한다
- **WHEN** Task가 실패로 끝난다
- **THEN** `keys.client_old`에는 둘 다 남아 옛 키 지우기를 다시 부를 수 있다

### Requirement: 키 값은 밖으로 나가지 않는다

API는 클라이언트 키의 값을 응답·`/watch`·감사 로그·데몬 로그의 구조 출력에 싣지 않아야 한다(SHALL).

#### Scenario: Ceph 조회

- **WHEN** `GET /ceph`를 부른다
- **THEN** 답에 `keys` 칸도 어떤 세대의 키 값도 없다

#### Scenario: 변경 구독

- **WHEN** `GET /watch?kinds=ceph&since=0`을 부른다
- **THEN** 400이다(`Ceph` 리소스는 구독할 수 없다)

#### Scenario: 디버그 출력

- **WHEN** 다음 키와 옛 키가 든 `CephKeys`를 디버그 형식으로 찍는다
- **THEN** 키 자리에는 `***`만 나온다

### Requirement: Ceph 조회는 클라이언트 이름과 옛 이름을 보인다

API는 `GET /ceph`의 `client`에 RBD의 지금 id와 세대, 바꾸는 중인지, 아직 지우지 않은 옛 id와 바꾼 시각을 담아야 한다(SHALL).

#### Scenario: 바꾼 적이 없다

- **WHEN** 키를 한 번도 바꾸지 않은 클러스터에서 `GET /ceph`를 부른다
- **THEN** `client`는 `{"id": "orbivisor", "generation": 0, "rotating": false, "old": []}`이다

#### Scenario: 바꾸는 중이고 옛 키가 남았다

- **GIVEN** 1세대이고 `client_next`가 있으며 0세대가 옛 키로 남았다
- **WHEN** `GET /ceph`를 부른다
- **THEN** `client.id`는 `orbivisor-1`, `client.rotating`은 `true`, `client.old`는 `id`가 `orbivisor`이고 `retired_at`이 있는 한 항목이다

### Requirement: 키 Task는 단계를 알린다

키 Task는 Task 실행기의 시간 제한 없이 돌며 지금 단계의 이름을 진행률 `stage`에, 바이트를 0/0으로 적어야 한다(SHALL).

#### Scenario: 바꾸기의 단계

- **WHEN** 0세대에서 1세대로 바꾸는 `ceph-key-rotate` Task가 끝까지 돈다
- **THEN** 단계는 `checking`, `adding-key`, `waiting-for-nodes`, `switching-key`, `updating-pools` 차례다
- **AND** 지금 세대가 이미 그 세대인 Task는 `checking`, `adding-key`, `updating-pools`만 지난다

#### Scenario: 지우기의 단계

- **WHEN** `ceph-key-revoke` Task가 끝까지 돈다
- **THEN** 단계는 `checking`, `checking-sessions`, `deleting-keys` 차례다(`force`면 `checking-sessions`가 없다)

#### Scenario: 실행기의 시간 제한보다 오래 걸린다

- **GIVEN** 다른 Task의 시간 제한은 기본 600초다
- **WHEN** 키 바꾸기 Task가 노드를 기다린 시간까지 합쳐 600초를 넘긴다
- **THEN** `timed out after`로 실패하지 않고, 노드를 기다리는 한도(10분)처럼 단계가 스스로 두는 한도만 따른다

### Requirement: CLI는 클라이언트 이름을 보인다

CLI는 `ceph key`와 `ceph key show`에서 지금 클라이언트 이름과 지우지 않은 옛 이름을 한 줄씩 보여야 한다(SHALL).

#### Scenario: 바꾸는 중

- **GIVEN** 2세대로 바꾼 뒤 3세대로 바꾸는 중이고 1세대를 아직 지우지 않았다
- **WHEN** `orbivisorctl ceph key`를 부른다
- **THEN** `client: client.orbivisor-2`, `rotating: a new key is being added`, `old: client.orbivisor-1 (not revoked)`를 차례로 낸다

#### Scenario: JSON 출력

- **WHEN** `orbivisorctl ceph key show --output json`을 부른다
- **THEN** `GET /ceph`의 `client` 객체를 그대로 낸다

### Requirement: CLI의 바꾸기와 지우기는 확인을 받는다

CLI는 `ceph key rotate`와 `ceph key revoke`를 `--yes`가 없으면 터미널에서 친 글이 앞뒤 빈칸을 빼고 `key`와 같을 때만 보내야 한다(SHALL).

#### Scenario: 터미널이 아니다

- **WHEN** 표준 입력이 터미널이 아닌 곳에서 `--yes` 없이 `orbivisorctl ceph key rotate`를 부른다
- **THEN** 요청을 보내지 않고 `pass --yes to confirm it`으로 끝나는 오류로 끝난다

#### Scenario: 다른 글자를 쳤다

- **WHEN** `orbivisorctl ceph key revoke`의 물음에 `yes`를 친다
- **THEN** 요청을 보내지 않고 `cancelled`로 끝난다

### Requirement: CLI는 키 Task가 끝날 때까지 기다린다

CLI는 `ceph key rotate`와 `ceph key revoke`가 만든 Task를 `--no-wait`가 없으면 2시간까지 기다린 뒤 결과를 알려야 한다(SHALL).

#### Scenario: 바꾸기

- **WHEN** 0세대에서 `orbivisorctl ceph key rotate --yes`를 부르고 Task가 성공한다
- **THEN** `ceph: client key rotated (now client.orbivisor-1)`을 내고, 기다리는 동안 단계가 바뀔 때마다 표준 오류에 한 줄을 쓴다

#### Scenario: 지우기

- **WHEN** `orbivisorctl ceph key revoke --yes`를 부르고 Task가 성공한다
- **THEN** `ceph: old client keys revoked`를 낸다(`--force`면 본문의 `force`가 `true`다)

#### Scenario: 기다리지 않는다

- **WHEN** `orbivisorctl ceph key rotate --yes --no-wait`를 부른다
- **THEN** Task의 id와 그것을 볼 명령 `orbivisorctl task get <id>`를 내고 바로 끝난다

### Requirement: 웹은 Ceph 화면에서 확인을 받고 키를 바꾸고 지운다

웹 화면은 Ceph 화면의 클라이언트 키 칸에 지금 이름, 바꾸는 중인지, 지우지 않은 옛 이름을 보이고, 키 바꾸기와 옛 키 지우기를 확인 대화상자를
거쳐서만 보내야 한다(SHALL).

#### Scenario: 옛 키가 남은 클러스터의 관리자

- **GIVEN** 지금 이름은 `client.orbivisor-1`이고 `client.orbivisor`를 아직 지우지 않았다
- **WHEN** 관리자가 화면에서 키 바꾸기를 확인하고, 이어서 옛 키 지우기를 세션 확인을 넘기는 칸을 켜고 확인한다
- **THEN** `POST /ceph/keys/rotate`를 보내고, 이어서 `POST /ceph/keys/revoke`를 `{"force": true}`로 보낸다

#### Scenario: 단추가 보이는 조건

- **WHEN** Ceph 쓰기 권한이 없거나 `phase`가 `ready`가 아니다
- **THEN** 이름만 보이고 단추는 없다
- **AND** 옛 이름이 없으면 옛 키 지우기 단추가 없고, 끝나지 않은 Ceph Task가 하나라도 있으면 두 단추 모두 누를 수 없다

#### Scenario: 바꾸기가 실패해 다음 키가 남았다

- **GIVEN** `client.rotating`이 `true`이고 끝나지 않은 Ceph Task는 없다
- **WHEN** 관리자가 Ceph 화면을 연다
- **THEN** 클라이언트 키 칸에 "새 키로 바꾸는 중"이 보이고, 키 바꾸기 단추를 눌러 이어서 할 수 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 키 바꾸기는 다음 세대의 Task를 만든다 | `crates/orbivisor-api/src/ceph_keys.rs::rotate_key` `crates/orbivisor-api/src/ceph.rs::pool_node` | `crates/orbivisor-api/tests/ceph.rs::client_key_rotation_routes` | 시험 |
| 옛 키 지우기는 남은 옛 이름 모두를 대상으로 한다 | `crates/orbivisor-api/src/ceph_keys.rs::revoke_key` `crates/orbivisor-types/src/ceph.rs::CephKeyRevokeRequest` `crates/orbivisor-api/src/tasks/ceph/keys.rs::revoke_key` | — | 코드 |
| 키 교체에는 클러스터 관리 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ceph_keys.rs::rotate_key` `crates/orbivisor-api/src/ceph_keys.rs::revoke_key` | `crates/orbivisor-api/tests/ceph.rs::client_key_rotation_routes` | 시험 |
| 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-types/src/node.rs::CEPH_KEY_ROTATION` `crates/orbivisor-types/src/task.rs::needs_ceph_key_rotation` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 준비된 Ceph와 온라인 모니터 노드가 있어야 한다 | `crates/orbivisor-api/src/ceph_keys.rs::rotate_key` `crates/orbivisor-api/src/ceph_keys.rs::revoke_key` `crates/orbivisor-api/src/ceph.rs::require_ceph` `crates/orbivisor-api/src/ceph.rs::require_ready` `crates/orbivisor-api/src/ceph.rs::pool_node` | — | 코드 |
| 키 Task는 한 번에 하나만 받는다 | `crates/orbivisor-api/src/ceph_keys.rs::key_task_running` `crates/orbivisor-api/src/ceph_keys.rs::revoke_key` `crates/orbivisor-api/src/ceph.rs::busy` `crates/orbivisor-api/src/tasks.rs::queue` | `crates/orbivisor-api/tests/ceph.rs::client_key_rotation_routes` `crates/orbivisor-api/tests/ceph.rs::file_system_routes` | 시험 |
| 지울 옛 키가 없으면 지우기를 받지 않는다 | `crates/orbivisor-api/src/ceph_keys.rs::revoke_key` | `crates/orbivisor-api/tests/ceph.rs::client_key_rotation_routes` | 시험 |
| 세대마다 새 클라이언트 이름을 쓴다 | `crates/orbivisor-types/src/ceph.rs::client_id` `crates/orbivisor-driver/src/ceph/host.rs::CLIENT_CAPS` `crates/orbivisor-driver/src/ceph/keys.rs::import_client_key` `crates/orbivisor-types/src/ceph.rs::fs_client_id` | `crates/orbivisor-types/src/ceph.rs::client_generations_and_rotation_fields` `crates/orbivisor-driver/src/ceph/keys.rs::imports_a_key_from_a_private_file` `crates/orbivisor-types/src/ceph.rs::file_system_keys_follow_the_client_generation` | 시험 |
| 파일 시스템 이름을 기록한 뒤에는 RBD 권한을 풀마다 계산한다 | `crates/orbivisor-driver/src/ceph/fs.rs::rbd_caps` `crates/orbivisor-api/src/ceph_agent.rs::sync_fs` `crates/orbivisor-api/src/ceph_fs.rs::rbd_entities` `crates/orbivisor-api/src/tasks/ceph/keys.rs::rotate_key` | `crates/orbivisor-driver/src/ceph/fs.rs::rbd_caps_name_every_pool_but_the_file_system_ones` `crates/orbivisor-api/tests/ceph_tasks.rs::the_agent_keeps_caps_and_the_file_system_state` `crates/orbivisor-driver/src/ceph/fs.rs::narrowing_changes_every_client_and_reports_a_failure` `crates/orbivisor-driver/src/ceph/keys.rs::imports_a_key_from_a_private_file` | 시험 |
| 새 키는 저장소에 먼저 적고 비공개 파일로 Ceph에 넣는다 | `crates/orbivisor-api/src/tasks/ceph/keys.rs::rotate_key` `crates/orbivisor-api/src/tasks/ceph/keys.rs::update_keys` `crates/orbivisor-driver/src/ceph/keys.rs::import_client_key` `crates/orbivisor-api/src/ceph.rs::new_key_like` `crates/orbivisor-driver/src/ceph/keys.rs::import_key` `crates/orbivisor-driver/src/ceph/fs.rs::import_fs_key` | `crates/orbivisor-driver/src/ceph/keys.rs::imports_a_key_from_a_private_file` `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_switches_pools_and_revoke_waits_for_sessions` `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_also_rotates_the_mount_key` | 시험 |
| 노드 키링은 살아 있는 모든 세대의 키를 담는다 | `crates/orbivisor-api/src/ceph_agent.rs::sync` `crates/orbivisor-api/src/ceph_agent.rs::report_key_gen` `crates/orbivisor-driver/src/ceph/host.rs::check_platform` `crates/orbivisor-driver/src/ceph/host.rs::write_client` `crates/orbivisor-types/src/ceph.rs::client_keys` `crates/orbivisor-types/src/ceph.rs::newest_gen` `crates/orbivisor-driver/src/ceph/host.rs::opened` `crates/orbivisor-driver/src/ceph/host.rs::write_mount_secrets` `crates/orbivisor-types/src/ceph.rs::fs_keys` `crates/orbivisor-types/src/ceph.rs::is_fs_client_id` | `crates/orbivisor-driver/src/ceph/host.rs::writes_config_files_and_keyrings` `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_switches_pools_and_revoke_waits_for_sessions` `crates/orbivisor-api/tests/ceph_tasks.rs::the_agent_writes_client_configs` `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_also_rotates_the_mount_key` | 시험 |
| 온라인 노드가 모두 새 키를 쓴 뒤에만 바꾼다 | `crates/orbivisor-api/src/tasks/ceph/keys.rs::wait_key_gen` `crates/orbivisor-driver/src/ceph/host.rs::CephOptions` | — | 코드 |
| 바꾸기 전에 멈춘 교체는 같은 키로 이어서 한다 | `crates/orbivisor-api/src/tasks/ceph/keys.rs::rotate_key` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks/failure.rs::INTERRUPTED` | — | 코드 |
| 바꾸면 옛 키를 남기고 관리 풀의 사용자를 새 이름으로 바꾼다 | `crates/orbivisor-api/src/tasks/ceph/keys.rs::rotate_key` `crates/orbivisor-api/src/tasks/ceph/keys.rs::ours` `crates/orbivisor-api/src/ceph.rs::stored_conf` `crates/orbivisor-types/src/layout.rs::stored` `crates/orbivisor-types/src/ceph.rs::is_fs_client_id` | `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_switches_pools_and_revoke_waits_for_sessions` `crates/orbivisor-api/src/tasks/ceph/keys.rs::only_our_client_names` `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_also_rotates_the_mount_key` | 시험 |
| 켜진 VM은 그대로 두고 그 뒤에 여는 디스크부터 새 이름을 쓴다 | `crates/orbivisor-driver/src/storage.rs::disk_location` `crates/orbivisor-reconciler/src/resolve.rs::runtime_spec` `crates/orbivisor-reconciler/src/resolve.rs::incoming_spec` `crates/orbivisor-api/src/incoming.rs::receive` `crates/orbivisor-reconciler/src/resolve.rs::runtime_disk` `crates/orbivisor-driver/src/qemu_user.rs::rbd_key` `crates/orbivisor-driver/src/storage/rbd.rs::pool_target` `crates/orbivisord/src/pools.rs::spawn_rbd_check` `crates/orbivisor-reconciler/src/worker.rs::reattach` `crates/orbivisor-driver/src/qemu.rs::start` `crates/orbivisor-driver/src/ceph/host.rs::ceph_as` | — | 코드 |
| 옛 이름으로 붙은 세션이 있으면 지우지 않는다 | `crates/orbivisor-api/src/tasks/ceph/keys.rs::revoke_key` `crates/orbivisor-driver/src/ceph/keys.rs::client_sessions` `crates/orbivisor-driver/src/ceph/keys.rs::parse_sessions` | `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_switches_pools_and_revoke_waits_for_sessions` `crates/orbivisor-driver/src/ceph/keys.rs::finds_sessions_of_one_entity` `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_also_rotates_the_mount_key` | 시험 |
| 지운 옛 키는 Ceph와 저장소와 노드 키링에서 뺀다 | `crates/orbivisor-api/src/tasks/ceph/keys.rs::revoke_key` `crates/orbivisor-driver/src/ceph/keys.rs::delete_client` `crates/orbivisor-api/src/ceph_agent.rs::sync` `crates/orbivisor-driver/src/ceph/host.rs::write_mount_secrets` | `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_switches_pools_and_revoke_waits_for_sessions` `crates/orbivisord/tests/ceph.rs::orbivisord_sets_up_ceph_and_runs_a_vm_on_its_pool` `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_also_rotates_the_mount_key` | 시험 |
| 키 값은 밖으로 나가지 않는다 | `crates/orbivisor-types/src/ceph.rs::CephView` `crates/orbivisor-types/src/ceph.rs::CephKeys` `crates/orbivisor-types/src/ceph.rs::CephOldKey` `crates/orbivisor-api/src/watch.rs::parse_kinds` `crates/orbivisor-types/src/ceph.rs::CephFsKeys` | `crates/orbivisor-api/tests/ceph.rs::client_key_rotation_routes` `crates/orbivisor-api/tests/ceph.rs::init_creates_the_cluster_and_keeps_the_keys_out_of_responses` `crates/orbivisor-types/src/ceph.rs::client_generations_and_rotation_fields` `crates/orbivisor-types/src/ceph.rs::file_system_keys_follow_the_client_generation` | 시험 |
| Ceph 조회는 클라이언트 이름과 옛 이름을 보인다 | `crates/orbivisor-api/src/ceph.rs::get_ceph` `crates/orbivisor-types/src/ceph.rs::CephClientView` | `crates/orbivisor-api/tests/ceph.rs::client_key_rotation_routes` `crates/orbivisor-types/src/ceph.rs::client_generations_and_rotation_fields` | 시험 |
| 키 Task는 단계를 알린다 | `crates/orbivisor-api/src/tasks/ceph/keys.rs::rotate_key` `crates/orbivisor-api/src/tasks/ceph/keys.rs::revoke_key` `crates/orbivisor-api/src/tasks/ceph.rs::stage` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-types/src/task.rs::is_ceph` | — | 코드 |
| CLI는 클라이언트 이름을 보인다 | `crates/orbivisorctl/src/ceph.rs::key_lines` `crates/orbivisorctl/src/ceph.rs::CephKeyCmd` | `crates/orbivisorctl/src/ceph.rs::key_view_lines` `crates/orbivisord/tests/ceph.rs::orbivisord_sets_up_ceph_and_runs_a_vm_on_its_pool` | 시험 |
| CLI의 바꾸기와 지우기는 확인을 받는다 | `crates/orbivisorctl/src/ceph.rs::confirm` `crates/orbivisorctl/src/ceph.rs::confirmed` | `crates/orbivisorctl/src/ceph.rs::removal_needs_the_exact_name` | 시험 |
| CLI는 키 Task가 끝날 때까지 기다린다 | `crates/orbivisorctl/src/ceph.rs::wait` `crates/orbivisorctl/src/ceph.rs::started` `crates/orbivisorctl/src/client.rs::CEPH_WAIT` | `crates/orbivisord/tests/ceph.rs::orbivisord_sets_up_ceph_and_runs_a_vm_on_its_pool` | 시험 |
| 웹은 Ceph 화면에서 확인을 받고 키를 바꾸고 지운다 | `web/src/ceph/clientKey.tsx::ClientKey` `web/src/ceph/CephStatusView.tsx::CephStatusView` | `web/src/ceph/CephPage.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — Q-2030의 정리 대상과 보존 조건을 확인했다. 실제 노드의 키 교체는 제외했다.

- [Q-2030 이전 재현](../../reviews/419a61f6/reproduction.md#q-2030)의 접두사·확장자 검사에 세대명 일치 검사가 추가됐다.

- **계보**: 계획 131의 3단계(131-3)가 세대마다 새 이름, 새 키 칸(`client_gen`·`client_next`·`client_old`), 두 끝점과 Task, 기능
  `ceph-key-rotation`, CLI와 웹의 클라이언트 키 칸을 한꺼번에 만들었다. 따로 된 설계 문서는 찾지 못했다. 클라이언트 키 `client.orbivisor`
  자체는 계획 56(Ceph 자동 구성)이 만들었다.
  계획 194의 CephFS 1단계는 RBD 권한을 풀마다 적용하고 별도 마운트 키의 세대를 RBD와 함께 바꾼다.
- **실기 확인**: 계획 131의 결과 절은 진짜 Ceph에서 도는 것이 CI의 `ceph` 작업(`crates/orbivisord/tests/ceph.rs`)뿐이고 섞인 판의 409는
  upgrade 시험에서만 본다고 적었다. CI 시험은 노드 하나에서 바꾸기, 새 이름으로 볼륨 만들기·지우기, 세션이 없을 때의 옛 키 지우기를 본다.
- **문서와 코드의 차이**:
  - 안내서 CephFS 절의 “RBD 풀마다”에는 등록하지 않았고 용도 표시도 없는 풀이 포함된다. `crates/orbivisor-driver/src/ceph/fs.rs::rbd_caps`와 `crates/orbivisor-api/tests/ceph_tasks.rs::the_agent_keeps_caps_and_the_file_system_state`에서 확인했다.
  - 계획 131 3단계 — conf에 이름마다 `[client.ID]` 칸을 쓴다 — 코드는 모든 이름이 같은 키링을 보는 `[client]` 칸 하나만 쓴다(안내서는 코드와
    같다). `crates/orbivisor-driver/src/ceph/conf.rs::render_client_conf`.
  - 계획 131 3단계 — 세션이 있으면 "그 주소와 노드를 담아" 실패한다 — 코드는 주소만 담는다. `crates/orbivisor-api/src/tasks/ceph/keys.rs::revoke_key`.
  - 계획 131 3단계 — 웹의 "키 바꾸기"는 머리 메뉴에 있다 — 코드는 클라이언트 키 칸의 단추다. `web/src/ceph/clientKey.tsx::ClientKey`.
  - 계획 131 시험 절 — 진짜 Ceph에서 키 교체 뒤 VM 켜기와, 옛 이름으로 켠 VM이 있을 때의 지우기 실패를 본다 — CI 시험에는 둘 다 없다(결과
    절은 본 것만 바르게 적었다).
  - `crates/orbivisor-types/src/ceph.rs::CephSpec`의 주석 — "만든 뒤 바뀌지 않는다" — 키 교체가 `spec.keys`를 바꾼다.
  - 안내서 `docs/guide/storage.md` Ceph 자동 구성의 "비밀"·"파일 위치"·"HA 검사와의 관계" — 노드의 클라이언트는 `client.orbivisor`, 등록하는 RBD
    풀의 사용자는 `orbivisor`다 — 코드는 어디서나 지금 세대의 이름(`orbivisor-N`)을 쓴다. `crates/orbivisor-api/src/ceph.rs::create_ceph_pool`의
    설명 주석(OpenAPI 설명이 된다)도 사용자를 `orbivisor`로 적었다. 앵커는 그 함수의 본문과 `crates/orbivisor-driver/src/ceph/host.rs::ceph_as`.
  - 계획 131 보안 절 — 새 키는 `ring` 난수로 만든다 — 코드는 `getrandom::fill`이다. `crates/orbivisor-api/src/ceph.rs::new_key`.
  - 웹의 확인 문구 `ceph.key.rotateText`(`web/src/i18n/ko.json`) — "모든 노드에 쓴 뒤" 풀을 바꾼다 — 코드는 온라인이고 위트니스가 아닌 노드만
    기다린다. `crates/orbivisor-api/src/tasks/ceph/keys.rs::wait_key_gen`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 키 바꾸기는 다음 세대의 Task를 만든다: id가 가장 작은 온라인 모니터 노드를 고르는 것. 시험의 Ceph에는 모니터가 하나뿐이다.
  - 모든 노드가 기능을 알릴 때만 받는다: 시험의 단언은 앞 판이 `ceph-key-rotation`을 모를 때만 돈다(기능 `upgrade-it`의 시험).
    CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않고, 이 요구사항의 시험 근거는 이 단언뿐이다(대장 `Q-1791`). 메시지의 노드
    이름도 보지 않는다. "Ceph가 없는 섞인 클러스터"는 그 시험의 클러스터에 Ceph가 없으므로 같은 단언이 본다.
  - 키 교체에는 클러스터 관리 권한이 있어야 한다: 시험은 `viewer`의 상태 403만 보고 오류 코드와 다른 역할은 보지 않는다.
  - 파일 시스템 생성 중 옛 키 지우기 거절, RBD 권한 재계산의 대표 변경·주기·같은 결과 건너뛰기, 키 교체 시 풀별 권한과 두 키 형식·적용 순서, 두 옛 키의 같은 시각과 삭제 순서는 코드로 확인했다.
  - 키 Task는 한 번에 하나만 받는다: "옛 키가 남은 채 바꾸는 중에 지운다", "그 Task의 노드가 꺼졌다", "다른 Ceph Task가 돈다", 메시지의 Task id.
  - 지울 옛 키가 없으면 지우기를 받지 않는다: "첫 교체가 도는 동안".
  - 새 키는 저장소에 먼저 적고 비공개 파일로 Ceph에 넣는다: 저장소에 적는 것이 먼저라는 차례. 시험은 파일의 권한·지우기·명령 줄과 끝난 뒤의
    상태만 본다.
  - 노드 키링은 살아 있는 모든 세대의 키를 담는다: "바꾸는 중의 키링"의 `ceph_key_gen`이 2가 되는 것(시험은 1로 바꾼 뒤의 1만 본다), "바뀐 것이
    없다"의 노드 상태, "다른 쓰기가 상태를 덮었다", "한 번도 바꾸지 않은 클러스터의 노드", Linux가 아닌 노드의 에이전트가
    쓰지 않는 것.
  - 바꾸면 옛 키를 남기고 관리 풀의 사용자를 새 이름으로 바꾼다: `retired_at`의 값, "다른 conf를 쓰는 풀". "사람이 정한 사용자"는 이름을 가리는
    함수만 시험이 본다.
  - 옛 이름으로 붙은 세션이 있으면 지우지 않는다: "세션을 읽지 못한 모니터가 있다", "force로 넘긴다".
  - 지운 옛 키는 Ceph와 저장소와 노드 키링에서 뺀다: "Ceph에서 지우다 실패했다".
  - 키 값은 밖으로 나가지 않는다: 시험이 `GET /ceph`에서 보는 값은 바꾸기 전의 0세대 키다. 감사 로그의 설명에는 이름만 넣는다는 것은 코드로
    확인했다.
  - CLI는 클라이언트 이름을 보인다: "JSON 출력".
  - CLI의 바꾸기와 지우기는 확인을 받는다: "터미널이 아니다". 시험은 글을 견주는 함수를 다른 이름(`osd.3`, `node2`)으로만 본다.
  - CLI는 키 Task가 끝날 때까지 기다린다: "기다리지 않는다", 단계 줄, 2시간 한도, `--force`의 본문.
  - 웹은 Ceph 화면에서 확인을 받고 키를 바꾸고 지운다: "단추가 보이는 조건", "바꾸기가 실패해 다음 키가 남았다".
- **다루지 않는 것**:
  - Ceph 세우기와 0세대 키 만들기, `GET /ceph`의 나머지 칸, 노드의 `ceph.conf`와 admin 키링 — `ceph-setup`
  - 모니터·매니저 빼기와 차례 재시작 — `ceph-lifecycle`, OSD 더하기·빼기·디스크 바꾸기 — `ceph-osds`
  - Ceph 풀 만들기와 정책(새 풀을 등록할 때의 지금 세대 이름으로 적는 것 포함) — `ceph-pools`
  - 파일 시스템과 첫 마운트 키 생성은 `ceph-fs`, 바깥 Ceph 풀 등록과 사용자·conf는 `storage-pools`
  - Task의 조회·줄·권한의 공통 규칙 — `tasks`, 감사 기록의 공통 규칙 — `audit-recording`, 구독할 수 있는 종류 — `watch-stream`
  - admin·mon·bootstrap-osd 키의 교체: 코드에 없다(안내서와 계획 131도 넣지 않은 것으로 적었다).
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 옛 배치 이름으로 등록한 관리 풀은 사용자가 바뀌지 않는다. 지금 동작 — 바꾸기 Task는 풀의 conf를 지금 저장할 경로와 글자
    그대로 견준다. 모든 노드가 `orbivisor-layout`을 알리기 전에 등록한 풀의 conf는 `/etc/opl/ceph/ceph.conf`이고 지금 경로는
    `/etc/orbivisor/ceph/ceph.conf`라, 그 풀을 말없이 건너뛰고 Task는 성공한다. 의심하는 까닭 — 배치 모듈의 주석은 저장된 경로를 `same_path`로
    견주라고 하고, Ceph 상태 보고서는 같은 풀을 `same_path`로 찾는다. 저장된 옛 경로를 고쳐 쓰는 코드는 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/tasks/ceph/keys.rs::rotate_key`, `crates/orbivisor-api/src/ceph.rs::managed_rbd_pools`,
    `crates/orbivisor-types/src/layout.rs::same_path`.
  - 결함 의심: 옛 키 지우기가 아직 옛 이름을 쓰는 풀이 있는지 보지 않는다. 지금 동작 — 붙은 세션만 보므로, 사용자가 옛 이름인 채 남은 풀(위의
    풀이나 풀 바꾸기에서 실패한 풀)의 VM이 모두 꺼져 있으면 키를 지운다. 그 뒤 그 풀의 볼륨 명령과 VM 켜기는 없는 사용자로 붙게 되고, 노드의
    풀 준비 확인(`crates/orbivisord/src/pools.rs::spawn_rbd_check`)도 같은 사용자로 하므로 풀이 준비되지 않음이 될 것으로 보인다. 의심하는
    까닭 — 계획 131은 쓰는 것이 없을 때만 지우는 것을 안전 조건으로 두었는데, 풀 스펙이 가리키는 이름은 확인하지 않는다. 앵커 —
    `crates/orbivisor-api/src/tasks/ceph/keys.rs::revoke_key`.
  - 결함 의심: 키를 바꾼 뒤 풀 바꾸기에서 실패하면 다시 부르기가 이어서 하지 않는다. 지금 동작 — 풀 하나라도 쓰지 못하면(그사이 풀이 바뀐
    revision 충돌 포함) Task가 `cannot switch storage pool <이름>`으로 시작하는 오류로 실패한다. 이때 지금 키는 이미 새 세대이고 앞 키는
    `client_old`에 있으며, 아직 처리하지 않은 풀은 옛 이름으로 남는다. 다시 부르면 세대를 하나 더 올려 새 키를 또 만든다. 남은 풀은 그때 가장
    새 이름으로 바뀌고 옛 키가 하나 더 남는다. 의심하는 까닭 — Task의 주석은 다시 하면 이어서 하고 그사이 바뀐 풀은 다음에 바꾼다고 한다. 앵커 —
    `crates/orbivisor-api/src/tasks/ceph/keys.rs::rotate_key`, `crates/orbivisor-api/src/ceph_keys.rs::rotate_key`.
  - 결함 의심: OSD 더하기·바꾸기 Task가 새 키링을 옛 내용으로 덮을 수 있다. 지금 동작 — 두 Task는 시작할 때 읽은 `Ceph` 리소스의 키로
    클라이언트 키링을 쓴다. 그 앞에 꾸러미 설치가 있고 바꾸기는 데이터 옮기기(24시간까지)도 기다리는데, 키 바꾸기는 다른 노드에서 도는 이 Task를
    기다리지 않는다. 그사이 키가 바뀌었으면 그 노드의 키링에서 새 키가 빠지고 OSD를 보는 이름도 옛 이름으로 돌아가지만 `ceph_key_gen`은 새
    세대인 채다. 에이전트가 다음 주기(기본 20초 대기)에 다시 맞추나, 그동안 그 노드에서 새 이름으로 여는 디스크는 실패할 수 있다. 의심하는 까닭 —
    키 바꾸기는 `ceph_key_gen`을 보고 그 노드의 키링에 새 키가 있다고 믿으며, 풀 만들기 Task는 같은 까닭으로 등록 직전에 지금 세대를 다시 읽는다.
    앵커 — `crates/orbivisor-api/src/tasks/ceph.rs::write_client_conf`, `crates/orbivisor-api/src/tasks/ceph.rs::add_osd`,
    `crates/orbivisor-api/src/tasks/ceph.rs::replace_osd`.
  - 의문: Linux가 아닌 온라인 노드가 있으면 바꾸기가 늘 실패하는지. 그런 노드의 에이전트는 키링을 쓰지 않아 `ceph_key_gen`을 알리지 않지만,
    기다리는 쪽은 위트니스와 오프라인 노드만 뺀다. macOS 노드를 섞은 클러스터를 지원 범위로 보는지는 확인하지 않았다. 앵커 —
    `crates/orbivisor-api/src/ceph_agent.rs::sync`, `crates/orbivisor-api/src/tasks/ceph/keys.rs::wait_key_gen`.
  - 의문: 키 Task가 하나인지의 확인과 Task 만들기는 한 번의 쓰기가 아니다. 거의 함께 온 두 요청은 둘 다 202가 될 수 있다. 같은 세대의 둘째
    Task는 이미 바꾼 세대로 보고 끝나므로 해는 찾지 못했다. 모니터·매니저 Task는 자리(`pending`)를 잡아 이것을 막는다. 앵커 —
    `crates/orbivisor-api/src/ceph_keys.rs::key_task_running`, `crates/orbivisor-api/src/ceph.rs::create_exclusive`.
  - 의문: 끊긴 노드의 VM이 옛 이름을 쓰는지 지우기가 알 수 있는지. 지우기는 오프라인 노드가 있는지 보지 않고 모니터의 세션 목록만 본다. Ceph에서도
    끊긴 노드라면 그 VM의 세션이 목록에 없을 수 있고, 그때 옛 키를 지우면 노드가 돌아와도 그 VM이 다시 붙지 못할 수 있다. 모니터가 끊긴 세션을
    언제 빼는지는 확인하지 않았다. 앵커 — `crates/orbivisor-api/src/tasks/ceph/keys.rs::revoke_key`.
  - 의문: 매니페스트로 선언한 관리 풀을 키 교체 뒤에 다시 적용할 수 있는지. `StoragePool` 매니페스트의 `backend.user`가 옛 이름이면 미리 확인이
    `backend` 전체(iSCSI의 CHAP·추가 포털과 NVMe의 인증·포털을 뺀다)를 견주어 `immutable` 문제를 낸다. 키 교체를 염두에 둔 처리는 찾지 못했고, 적용 묶음의 드리프트로도
    잡히는지는 따라가지 않았다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::fixed_backend`.
  - 켜진 VM이 옛 이름으로 계속 도는 것은 Task가 VM을 건드리지 않고 옛 키를 Ceph에 남긴다는 것까지만 코드로 확인했다. 도는 QEMU가 다시 붙을 때의
    동작은 Ceph 쪽 일이라 보지 않았다.
