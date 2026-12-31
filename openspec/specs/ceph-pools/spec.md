# ceph-pools

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 storage · 계보 계획 56, 130, 131, 194, 195 · 안내서 `docs/guide/storage.md#ceph-자동-구성`

## Purpose

Orbivisor가 관리하는 Ceph 클러스터에 풀을 만들어 RBD 스토리지 풀로 등록하고, 이미 있는 풀의 복제 수·min_size·장치 종류·장애 영역을
바꾸고, 노드 레이블 `room`·`row`·`rack`대로 CRUSH 호스트를 옮긴다. 클러스터 관리자가 API·CLI·웹으로 쓰며, 바꾸기 전에 데이터가
옮겨지는지와 장애 영역 하나를 잃을 때 무엇이 일어나는지를 먼저 볼 수 있다.

## Requirements

### Requirement: 보기는 cluster.read, 바꾸기는 cluster.admin이다

API는 `GET /ceph/crush`와 `POST /ceph/pools/{pool}/preview`에 루트의 `cluster.read`를, `POST /ceph/pools`·`POST /ceph/pools/{pool}/policy`·
`POST /ceph/crush`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 보기 역할의 사용자

- **GIVEN** 루트에 `viewer` 역할만 가진 사용자가 있다
- **WHEN** 그 사용자가 `GET /ceph/crush`와 `POST /ceph/crush`를 차례로 부른다
- **THEN** 보기는 200이고 맞추기는 403이다

#### Scenario: 보기 역할로 풀 정책을 본다

- **WHEN** 같은 사용자가 `POST /ceph/pools/vmpool/preview`와 `POST /ceph/pools/vmpool/policy`를 부른다
- **THEN** 미리보기는 권한에서 막히지 않고 바꾸기는 403이다

### Requirement: 준비된 Ceph의 지금 상태로만 판단한다

API는 풀 만들기·정책 미리보기·정책 바꾸기·CRUSH 보기·CRUSH 맞추기에서 관리 Ceph가 없으면 404, 부트스트랩이 끝나지 않았으면 409
`ceph_not_ready`, Ceph 상태를 읽지 못했으면 503 `ceph_unreachable`(물은 온라인 mon 노드가 모두 상태를 묻는 RPC를 모르고 전에 읽은 보고서도 없으면
409 `cluster_upgrading`)로 거절해야 한다(SHALL).

#### Scenario: Ceph가 없다

- **GIVEN** `Ceph` 리소스가 없고 모든 노드가 필요한 기능을 알린다
- **WHEN** `GET /ceph/crush`를 부른다
- **THEN** 404 `not_found`이고 글은 `no Ceph cluster is set up`이다

#### Scenario: 부트스트랩 중이다

- **GIVEN** `Ceph` 리소스의 phase가 `ready`가 아니다
- **WHEN** `POST /ceph/pools`를 부른다
- **THEN** 409 `ceph_not_ready`이고 글은 `the Ceph cluster is not ready yet`이다

#### Scenario: 옛 보고서만 남았다

- **GIVEN** 앞서 읽은 보고서가 있지만 마지막 읽기는 실패했다(API 노드가 mon이면 그 노드에서만 읽고, 아니면 온라인 mon 노드 모두에 묻는다)
- **WHEN** 이름과 정책이 맞는 `POST /ceph/pools`나 `POST /ceph/pools/vmpool/policy`를 부른다
- **THEN** 옛 보고서로 판단하지 않고 503 `ceph_unreachable`이다

#### Scenario: 잠깐 둔 보고서

- **GIVEN** API가 상태를 읽은 지 `[ceph] status_cache_secs`(기본 5초)가 지나지 않았다
- **WHEN** 풀 만들기를 여러 번 부른다
- **THEN** Ceph에 다시 묻지 않고 그 보고서로 판단한다

### Requirement: 풀과 CRUSH 요청은 모든 노드가 기능을 알릴 때만 받는다

API는 모든 풀 만들기에 `ceph-setup`을, 기본이 아닌 `policy`의 풀 만들기에 `ceph-pool-policy`를, 정책 미리보기·바꾸기에 `ceph-pool-change`를, CRUSH
맞추기와 장애 영역 `rack`·`row`·`room`에 `ceph-crush-topology`를 모든 노드가 알리지 않으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 이레이저 코딩 풀

- **GIVEN** 롤링 업그레이드 중이라 `ceph-pool-policy`를 알리지 않은 노드가 남았고 Ceph는 세우지 않았다
- **WHEN** 새 노드에 `{"name": "ec", "policy": {"ec": {"k": 2, "m": 1}}}`로 `POST /ceph/pools`를 부른다
- **THEN** Ceph가 없다는 404보다 먼저 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 정책 미리보기

- **GIVEN** `ceph-pool-change`를 알리지 않은 노드가 있다
- **WHEN** `{"size": 3}`으로 `POST /ceph/pools/vmpool/preview`와 `/policy`를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 랙

- **GIVEN** `ceph-crush-topology`를 알리지 않은 노드가 있다
- **WHEN** `POST /ceph/crush`나 `{"name": "racked", "policy": {"failure_domain": "rack"}}`로 `POST /ceph/pools`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 정책 없는 풀

- **GIVEN** 준비된 Ceph가 있고 `ceph-setup`을 알리지 않은 노드가 있다
- **WHEN** `{"name": "vmpool", "size": 1}`로 `POST /ceph/pools`를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** Ceph가 없으면 404가 먼저다(404보다 먼저 확인하는 것은 `ceph-pool-policy`와 `ceph-crush-topology`다)

#### Scenario: CRUSH 보기는 막지 않는다

- **GIVEN** `ceph-crush-topology`를 알리지 않은 노드가 있다
- **WHEN** `GET /ceph/crush`를 부른다
- **THEN** 기능을 확인하지 않고 답한다

### Requirement: 새 풀의 이름은 비어 있어야 한다

API는 `POST /ceph/pools`의 `name`이나 Ceph 풀 이름(`pool`, 없으면 `name`)이 이름 규칙에 맞지 않으면 400으로, 같은 이름의 스토리지 풀이
있거나 어느 RBD 스토리지 풀이든 이미 그 Ceph 풀을 쓰면 409 `pool_exists`로 거절해야 한다(SHALL).

#### Scenario: Ceph 풀 이름이 틀렸다

- **WHEN** `{"name": "vmpool", "pool": "bad/name", "size": 1}`로 부른다
- **THEN** 400이다(Ceph 이름은 `A-Za-z0-9_.-`의 1~63자이고 `-`로 시작하지 않는다)

#### Scenario: 바깥 conf의 풀이 쓰는 이름

- **GIVEN** conf가 `/etc/ceph/ceph.conf`인 RBD 스토리지 풀 `ext`가 Ceph 풀 `used`를 쓴다
- **WHEN** `{"name": "vms2", "pool": "used", "size": 1}`로 부른다
- **THEN** 409 `pool_exists`이고 글은 `storage pool "ext" already uses the Ceph pool used; choose another Ceph pool name`이다

#### Scenario: 스토리지 풀 이름이 있다

- **GIVEN** 디렉터리 풀 `taken`이 있다
- **WHEN** `{"name": "taken", "size": 1}`로 부른다
- **THEN** 409 `pool_exists`다

#### Scenario: 이레이저 코딩 데이터 풀의 이름

- **GIVEN** RBD 스토리지 풀 하나가 Ceph 풀 `big-data`를 쓴다
- **WHEN** 이레이저 코딩으로 이름 `big`의 풀을 만든다
- **THEN** 데이터 풀 이름이 `{pool}-data`이므로 409 `pool_exists`다
- **AND** `{pool}-data`가 63자를 넘으면 400이다

### Requirement: 자리는 정책에 맞는 up·in OSD의 장애 영역 수다

API는 사본이나 조각을 둘 수 있는 자리를, 장치 종류가 맞고 up이면서 in인 OSD가 놓인 장애 영역(`host`·`osd`·`rack`·`row`·`room`)의 서로 다른
이름 수로 세고, 사본이 놓일 곳을 정하는 요청(풀 만들기, `size`나 `placement`가 있는 정책 미리보기·바꾸기)에서 자리가 0이면 409 `ceph_not_ready`로
거절해야 한다(SHALL).

#### Scenario: 꺼졌거나 빠진 OSD

- **GIVEN** node1에 up인 hdd와 down인 hdd, node2에 up·in인 ssd와 up이지만 out인 ssd가 있다
- **WHEN** 장애 영역 `osd`로 이레이저 코딩 2+1 풀을 만든다
- **THEN** 자리는 2이고 400 `erasure coding 2+1 needs OSDs on at least 3 OSDs (now 2)`다

#### Scenario: 그 장치 종류의 OSD가 없다

- **WHEN** `{"name": "nv", "policy": {"device_class": "nvme"}}`로 풀을 만든다
- **THEN** 409 `ceph_not_ready`이고 글은 `no OSD of device class nvme is up; add one first`다

#### Scenario: 랙 아래에 없는 호스트

- **GIVEN** OSD 다섯 가운데 셋만 랙 `r1`(둘)·`r2`(하나) 아래에 있고 나머지는 `root=default` 바로 아래다
- **WHEN** 장애 영역 `rack`의 자리를 센다
- **THEN** 2다(랙에 놓이지 않은 OSD는 세지 않는다)
- **AND** 랙을 하나도 짓지 않은 클러스터에서 장애 영역 `rack`으로 풀을 만들면 409 `ceph_not_ready`다

### Requirement: 복제 수와 조각 수는 자리 수를 넘지 않는다

API는 풀을 만들 때 `size`가 1~3 밖이거나 자리 수보다 크거나, k+m이 자리 수보다 크거나, 자리가 하나인데 `size`를 적지 않았으면 400으로
거절하고, `size`가 없으면 min(3, 자리 수)로 정해야 한다(SHALL).

#### Scenario: 호스트 하나에 size가 없다

- **GIVEN** up·in OSD가 호스트 하나에만 있다
- **WHEN** `{"name": "vmpool"}`로 부른다
- **THEN** 400 `only one host has OSDs; pass size 1 to keep a single copy (no redundancy)`다

#### Scenario: 자리보다 큰 size

- **GIVEN** 같은 클러스터다
- **WHEN** `size`를 2로, 다음에 4로 적는다
- **THEN** 각각 400 `size 2 needs OSDs on at least 2 hosts (now 1)`, 400 `size must be 1, 2 or 3`이다

#### Scenario: 자리에 맞는 size

- **GIVEN** up·in OSD가 node1과 node2에 하나씩 있다
- **WHEN** `{"name": "lab", "size": 2, "policy": {"failure_domain": "osd"}}`로 부른다
- **THEN** 202이고 Task의 op은 `size` 2, `pool` `lab`, `policy.failure_domain` `osd`다
- **AND** 감사 로그의 설명은 `ceph pool create lab size 2 domain osd`다

#### Scenario: 이레이저 코딩의 메타 풀

- **GIVEN** 자리가 6이다
- **WHEN** `{"name": "big", "policy": {"ec": {"k": 4, "m": 2}}}`로 부른다
- **THEN** Task의 `size`(메타 풀의 복제 수)는 3이다

### Requirement: 저장 정책의 값은 정해진 범위다

API는 풀 만들기의 `policy`에서 `ec.k`가 2~10, `ec.m`이 1~4 밖이거나 `ec`와 `size`를 함께 적었거나, 풀 만들기의 `policy`나 정책 바꾸기의 `placement`에서
`device_class`가 소문자·숫자 1~32자가 아니면 400으로 거절하고, 모든 값이 기본인 `policy`는 정책이 없는 것으로 다뤄야 한다(SHALL).

#### Scenario: k가 작다

- **WHEN** `{"name": "ec", "policy": {"ec": {"k": 1, "m": 1}}}`로 부른다
- **THEN** 400 `ec k must be 2 to 10 (got 1)`이다

#### Scenario: size와 이레이저 코딩

- **WHEN** `size` 2와 `ec` 2+1을 함께 적는다
- **THEN** 400 `size is for replicated pools; an erasure-coded pool keeps k+m pieces`다

#### Scenario: 정책 바꾸기의 장치 종류 글자

- **WHEN** 이미 있는 풀에 `{"placement": {"device_class": "SSD"}}`로 미리보기나 바꾸기를 부른다
- **THEN** 400 `device class "SSD" must be 1 to 32 lowercase letters or digits (hdd, ssd, nvme)`다

#### Scenario: 빈 정책

- **WHEN** `{"name": "plain", "size": 2, "policy": {}}`로 부른다
- **THEN** 202이고 Task의 op에 `policy`가 없다(`ceph-pool-policy`를 모르는 노드가 있어도 받는다)

### Requirement: 풀과 CRUSH Task는 mon 노드에서 돈다

API는 Task `ceph-pool-create`·`ceph-pool-change`·`ceph-crush-sync`를 온라인 mon 노드 가운데 id가 가장 작은 노드에 맡기고, Ceph 상태로 하는 확인을
모두 지났는데 온라인 mon 노드가 없으면 409 `node_offline`으로 거절해야 한다(SHALL).

#### Scenario: mon 셋 가운데 하나가 꺼졌다

- **GIVEN** mon 노드 셋 가운데 id가 가장 작은 노드가 오프라인이다
- **WHEN** `POST /ceph/pools`를 부른다
- **THEN** 202이고 Task의 `node`는 남은 둘 가운데 id가 작은 노드, `target`은 `Ceph` 리소스다

#### Scenario: 온라인 mon 노드가 없다

- **GIVEN** mon 노드가 모두 오프라인이고 요청을 받은 노드는 mon이 아니다
- **WHEN** 상태를 새로 읽어야 할 때 `POST /ceph/pools`를 부른다
- **THEN** 노드를 고르기 전에 상태를 읽지 못해 503 `ceph_unreachable`이고 글에 `no monitor node is online`이 있다
- **AND** 상태를 성공해서 읽은 지 `[ceph] status_cache_secs`(기본 5초)가 지나지 않았으면 그 보고서로 확인한 뒤 409 `node_offline`이다

#### Scenario: 실행하는 동안의 단계

- **WHEN** 세 Task가 돈다
- **THEN** 진행 단계는 `checking` 다음에 풀 만들기는 `creating-pool`·`registering-pool`(파일 시스템 이름이 있으면 두 단계 사이에 `narrowing-keys`), 정책 바꾸기는 `changing-pool`, CRUSH 맞추기는
  `moving-hosts`다
- **AND** Task 전체의 시간 제한은 없고, 같은 노드의 Ceph Task는 `Ceph` 리소스의 줄에서 차례로 돈다

#### Scenario: 도는 중에 orbivisord가 재시작했다

- **WHEN** Task를 돌리던 노드의 orbivisord가 다시 뜬다
- **THEN** Task를 이어서 하지 않고 `interrupted: orbivisord restarted while the task was running`으로 실패시킨다

### Requirement: 만든 풀은 관리 RBD 스토리지 풀로 등록된다

노드는 `ceph-pool-create`에서 Ceph 풀을 만들어 rbd application 표시 `orbivisor-pool`에 스토리지 풀 이름을 달고, 풀의 PG가 모두 active가 된 뒤
`rbd pool init`을 하고 나서, 관리 conf와 지금 클라이언트 이름을 쓰는 공유 RBD 스토리지 풀로 등록해야 한다(SHALL).

#### Scenario: 풀 하나를 만든다

- **GIVEN** 준비된 Ceph에 Ceph 풀 `vmpool`이 없고, 클라이언트 키를 바꾼 적이 없고(0세대), 모든 노드가 기능 `orbivisor-layout`을 알린다
- **WHEN** 이름 `vmpool`, `size` 2의 Task가 돈다
- **THEN** Task는 `succeeded`이고 스토리지 풀 `vmpool`의 backend는 종류 `rbd`, `pool` `vmpool`, `user` `orbivisor`, `conf`는 노드의 관리 클라이언트
  conf(기본 `/etc/orbivisor/ceph/ceph.conf`)다
- **AND** `shared`는 true이고 `nodes`는 비어 있다(모든 노드)

#### Scenario: 파일 시스템이 있는 클러스터에 RBD 풀을 만든다

- **GIVEN** `status.fs`가 `files`이고 기존 RBD 풀 `vms`가 있다
- **WHEN** Task가 Ceph 풀 `vmpool`을 만든다
- **THEN** 등록 전 `narrowing-keys`에서 지금과 옛 RBD 사용자의 osd·mgr 권한 대상에 `vmpool`과 `vms`를 함께 넣는다
- **AND** 권한 적용이 실패하면 `cannot narrow the RBD client key to its pools`로 시작하는 오류를 내고 스토리지 풀 등록까지 가지 않는다

#### Scenario: S3만 켜진 클러스터에 RBD 풀을 만든다

- **GIVEN** `status.fs`가 없고 `spec.s3`가 설정돼 있다
- **WHEN** 새 Ceph 풀 `vms`를 만들어 스토리지 풀 `db`로 등록한다
- **THEN** `narrowing-keys`에서 RBD 사용자에게 새 풀 `vms`의 권한을 준다. 게이트웨이 전용 풀은 이 권한에 포함하지 않는다

#### Scenario: 풀을 만드는 동안 클라이언트 키를 바꿨다

- **GIVEN** 0세대일 때 시작한 풀 만들기가 Ceph 풀을 만드는 동안 다른 mon 노드의 `ceph-key-rotate`가 1세대로 바꿨다
- **WHEN** Task가 스토리지 풀을 등록한다
- **THEN** 등록하기 바로 전에 지금 키 세대를 다시 읽어 `user`를 `orbivisor-1`로 적는다
- **AND** 세대를 다시 읽지 못하면 Task를 시작할 때의 세대를 쓴다

#### Scenario: 섞인 판의 conf 경로

- **GIVEN** 기능 `orbivisor-layout`을 알리지 않은 노드가 있다
- **WHEN** 관리 conf가 `/etc/orbivisor/ceph/ceph.conf`인 노드에서 풀 만들기 Task가 돈다
- **THEN** 옛 판 노드도 열 수 있게 등록하는 `conf`를 `/etc/opl/ceph/ceph.conf`로 적는다

#### Scenario: PG가 active가 되지 않는다

- **WHEN** 풀의 PG가 5분 안에 모두 active가 되지 않는다
- **THEN** Task는 `timed out waiting for the placement groups to become active`로 실패하고 스토리지 풀을 등록하지 않는다
- **AND** 만든 Ceph 풀과 표시는 지우지 않으므로, 같은 요청을 다시 보내면 그 풀에 이어서 한다

#### Scenario: Task가 도는 동안 이름을 빼앗겼다

- **GIVEN** 스토리지 풀 이름이 Task 시작 때 이미 있다
- **WHEN** Task가 돈다
- **THEN** Ceph 명령을 부르기 전에 `storage pool "vmpool" already exists`로 실패한다
- **AND** Ceph 풀을 만든 뒤에 이름을 빼앗겼으면 Ceph 풀을 남기고, 다른 이름으로 등록하는 `pool create NAME --rbd …` 명령을 오류에 적는다

### Requirement: 남이 쓰는 Ceph 풀은 넘겨받지 않는다

노드는 만들 이름의 Ceph 풀(`{pool}`, 이레이저 코딩이면 `{pool}-data`도)이 이미 있으면 application이 없거나 표시가 같은 스토리지 풀 이름일 때만(`{pool}-data`는
이레이저 코딩 프로필도 같을 때만) 앞 Task가 만들다 멈춘 풀로 보아 이어서 하고, 아니면 그 풀을 바꾸지 않고 실패해야 한다(SHALL).

#### Scenario: 만들다 멈춘 풀

- **GIVEN** Ceph 풀 `vmpool`에 application이 없거나 `orbivisor-pool`이 `vms`다
- **WHEN** 스토리지 풀 `vms`로 `vmpool`을 `size` 1로 만든다
- **THEN** 풀을 새로 만들지 않고, 표시가 없으면 달고, 복제 수를 1로 다시 맞추고, `rbd pool init`까지 한다

#### Scenario: 다른 application이 쓰는 풀

- **GIVEN** Ceph 풀 `vmpool`을 cephfs가 쓴다
- **WHEN** 같은 이름으로 풀을 만든다
- **THEN** Task는 `Ceph pool vmpool already exists for cephfs; Orbivisor does not change it — choose another Ceph pool name`으로 실패한다
- **AND** 풀 목록을 읽기만 하고 Ceph의 아무것도 바꾸지 않는다
- **AND** 표시 없는 rbd 풀과 다른 스토리지 풀의 표시가 있는 풀도 같게 실패한다

#### Scenario: 이레이저 코딩 데이터 풀 이름이 이미 있다

- **GIVEN** `vmpool-data`가 있고 cephfs가 쓰거나 프로필이 요청과 다르다
- **WHEN** 이레이저 코딩 2+1로 `vmpool`을 만든다
- **THEN** Task는 실패하고 `vmpool-data`의 설정을 바꾸지 않는다

### Requirement: 사본 하나는 요청이 적었을 때만 허락한다

노드는 풀 만들기나 정책 바꾸기가 거는 `size`가 1일 때만 Ceph 전체 설정 `mon_allow_pool_size_one`을 켜고, 풀을 만들 때 `.mgr` 풀의 복제 수가 OSD가 up인
호스트 수(1~3)보다 크면 그 수로 낮추되 1로는 만드는 풀의 `size`가 1일 때만 낮춰야 한다(SHALL).

#### Scenario: 호스트 하나, size 1

- **GIVEN** OSD가 up인 호스트가 하나이고 `.mgr`의 size가 3이다
- **WHEN** `size` 1로 풀을 만든다
- **THEN** `mon_allow_pool_size_one`을 켜고, 새 풀과 `.mgr`의 size를 확인 인자 `--yes-i-really-mean-it`과 함께 1로 건다

#### Scenario: 호스트 둘, size 2

- **WHEN** 같은 `.mgr`(3)에서 `size` 2로 풀을 만든다
- **THEN** `.mgr`의 size를 2로 낮추고 `mon_allow_pool_size_one`은 건드리지 않는다

#### Scenario: 호스트 넷

- **WHEN** 호스트 넷에서 `size` 3으로 풀을 만든다
- **THEN** `.mgr`의 size를 바꾸지 않는다

### Requirement: 자리는 설정을 이름에 담은 CRUSH 규칙으로 건다

노드는 기본이 아닌 자리의 복제 풀에 `opl-rep-{장치 종류 또는 any}-{장애 영역}` 규칙을 만들거나 찾아 쓰되, 그 규칙이 기본 루트(장치 종류가 있으면
`default~종류`)에서 그 장애 영역마다 고르지 않으면 풀에 걸지 않고 실패해야 한다(SHALL).

#### Scenario: ssd만 쓰는 풀

- **WHEN** 장치 종류 `ssd`, 장애 영역 `host`의 자리를 건다
- **THEN** 규칙 `opl-rep-ssd-host`를 `default` 루트에 만들고 확인한 뒤 풀의 `crush_rule`로 건다

#### Scenario: 사람이 다르게 만든 같은 이름의 규칙

- **GIVEN** `opl-rep-ssd-host`가 이미 있는데 OSD 단위로 고른다
- **WHEN** 같은 자리를 건다
- **THEN** 규칙이 있지만 맞지 않는다는 오류로 실패하고 풀의 규칙을 바꾸지 않는다

#### Scenario: 정책 바꾸기로 기본 자리로 돌린다

- **WHEN** 이미 있는 풀의 자리를 모든 장치·`host`로 바꾼다
- **THEN** `replicated_rule`이 기본 루트에서 호스트마다 고르는지 확인한 뒤 건다
- **AND** 사람이 그 규칙을 바꿔 두었으면 실패한다

### Requirement: 이레이저 코딩 풀은 데이터만 이레이저 코딩 풀에 둔다

노드는 `ec` 정책의 풀을 만들 때 복제 메타 풀 `{pool}`과 이레이저 코딩 데이터 풀 `{pool}-data`를 만들고, 메타 풀의 RBD 이미지가 데이터를 데이터
풀에 두게 해야 한다(SHALL).

#### Scenario: 2+1, ssd, 장애 영역 osd

- **WHEN** Ceph 풀 `vmpool`을 그 정책으로 만든다
- **THEN** 메타 풀에 `opl-rep-ssd-osd` 규칙을 걸고 `rbd pool init`을 한 뒤, 프로필 `opl-ec-2-1-osd-ssd`로 `vmpool-data`를 만들고 스토리지 풀
  이름의 표시를 단다
- **AND** `vmpool-data`의 `allow_ec_overwrites`를 켜고 `vmpool`의 `rbd_default_data_pool`을 `vmpool-data`로 한다

#### Scenario: 이미지의 데이터 풀

- **GIVEN** 스토리지 풀 `ecpool`을 이레이저 코딩으로 만들었다
- **WHEN** 그 풀에 볼륨을 만든다
- **THEN** RBD 이미지의 `data_pool`은 `ecpool-data`다

### Requirement: 정책 미리보기와 바꾸기는 같은 판단을 쓴다

API는 `POST /ceph/pools/{pool}/preview`와 `POST /ceph/pools/{pool}/policy`의 같은 본문에 같은 정책 검사를 하고, 미리보기는 아무것도 바꾸지 않고 200으로
바뀔 모습을, 바꾸기는 도는 Task(`ceph_busy`)와 맡길 mon 노드(`node_offline`)까지 확인한 뒤 202로 Task `ceph-pool-change`를 답해야 한다(SHALL).

#### Scenario: 미리보기

- **GIVEN** 스토리지 풀 `vms`가 쓰는 Ceph 풀 `vmpool`은 size 3·min_size 2이고 up·in OSD는 호스트 둘에 있다
- **WHEN** `{"size": 2, "min_size": 2}`로 미리보기를 부른다
- **THEN** 200이고 `storage_pool`은 `vms`, `before.rule`은 `replicated_rule`, `after.size`는 2다
- **AND** Task를 만들지 않는다

#### Scenario: 바꾸기

- **WHEN** 같은 풀에 `{"size": 2, "allow_min_size_one": true}`로 바꾸기를 부른다
- **THEN** 202이고 Task의 `change`는 `size` 2, `min_size` 1이다
- **AND** 감사 로그의 설명은 `ceph pool policy vmpool size 2 min_size 1`이다(자리를 바꾸면 `class any domain osd`처럼 덧붙는다)

#### Scenario: 거절도 같다

- **WHEN** size 2로 확인 없이 미리보기와 바꾸기를 부른다
- **THEN** 둘 다 409 `ceph_min_size_one`이다

### Requirement: 관리 스토리지 풀이 쓰는 복제 풀만 바꾼다

API는 정책을 바꿀 Ceph 풀이 없으면 404로, 이레이저 코딩 풀이거나 이레이저 코딩 풀 `{pool}-data`가 있는 풀의 자리를 바꾸려 하면
409 `ceph_pool_erasure`로, 관리 conf를 쓰는 스토리지 풀이 없는 Ceph 풀이면 409 `ceph_pool_foreign`으로 거절해야 한다(SHALL).

#### Scenario: 남의 풀과 없는 풀

- **WHEN** `.mgr`와 `nope`의 미리보기를 `{"size": 2}`로 부른다
- **THEN** 각각 409 `ceph_pool_foreign`, 404 `not_found`다

#### Scenario: 이레이저 코딩 풀

- **GIVEN** 스토리지 풀 `big`의 메타 풀 `big`과 이레이저 코딩 데이터 풀 `big-data`가 있다
- **WHEN** `big-data`의 size를, 그리고 `big`의 자리를 `osd`로 바꾸려 한다
- **THEN** 둘 다 409 `ceph_pool_erasure`다
- **AND** `big`의 `size`·`min_size`만 바꾸는 요청은 이 까닭으로 막지 않는다

### Requirement: 새 복제 수와 min_size는 자리와 서로에 맞아야 한다

API는 정책 바꾸기의 `size`가 1~3 밖이거나 `min_size`가 1~`size` 밖이거나, 사본이 놓일 곳을 바꾸는 요청(`size`나 `placement`)의 `size`가 자리 수보다
크면 400으로 거절하고, `size`만 적었으면 `min_size`를 `size - size/2`(내림)로 함께 맞춰야 한다(SHALL).

#### Scenario: 범위 밖

- **GIVEN** 풀이 size 3이다
- **WHEN** `min_size`를 0이나 4로 적는다
- **THEN** 400 `min_size must be 1 to 3 (the size)`다

#### Scenario: 장치 종류를 바꾸면 자리가 모자란다

- **GIVEN** 풀이 size 3이고 ssd OSD는 호스트 하나에만 있다
- **WHEN** `{"placement": {"device_class": "ssd"}}`로 미리보기를 부른다
- **THEN** 400 `size 3 needs OSDs on at least 3 hosts (now 1)`이다

#### Scenario: min_size만 바꾼다

- **GIVEN** size 3 풀인데 up·in OSD는 호스트 둘에만 있다
- **WHEN** `{"min_size": 3}`으로 미리보기를 부른다
- **THEN** 사본이 옮겨지지 않으므로 자리 수를 따지지 않고 200이다

#### Scenario: 장애 영역을 알 수 없는 규칙

- **GIVEN** 풀의 규칙이 `host`·`osd`·`rack`·`row`·`room` 하나로 고르지 않는다
- **WHEN** `size`만 바꾼다
- **THEN** 자리는 호스트 수로 센다

### Requirement: 실제로 바뀌는 값만 Task에 담는다

API는 정책 바꾸기의 Task에 `size`를 적은 요청이면 `size`·`min_size` 가운데 하나라도 지금과 다를 때 그 둘을, `size`를 적지 않은 요청이면 지금과 다른
`min_size`만, 그리고 걸 CRUSH 규칙이 지금과 다를 때만 `placement`를 담고, 담을 것이 없으면 400 `Ceph pool {pool} already has this policy`로 거절해야
한다(SHALL).

#### Scenario: 같은 값

- **GIVEN** 풀이 size 3·min_size 2·기본 자리다
- **WHEN** `{}`, `{"size": 3}`, `{"placement": {}}`를 차례로 보낸다
- **THEN** 모두 400이다

#### Scenario: size를 바꾸면 min_size도 담는다

- **WHEN** 같은 풀에 `{"size": 2, "min_size": 2}`를 보낸다
- **THEN** Task의 `change`는 `size` 2와 지금 값과 같은 `min_size` 2이고, 감사 로그의 설명은 `ceph pool policy vmpool size 2 min_size 2`다

#### Scenario: 자리만 바꾼다

- **WHEN** 같은 풀에 `{"placement": {"failure_domain": "osd"}}`를 보낸다
- **THEN** Task의 `change`에 `placement`만 있고 `size`·`min_size`는 없다

### Requirement: min_size가 새로 1이 되면 따로 확인해야 한다

API는 정책 바꾸기로 `min_size`가 새로 1이 되거나 `min_size` 1인 풀의 `size`가 새로 1이 되면, `allow_min_size_one`이 true가 아닌 요청을 409
`ceph_min_size_one`으로 거절해야 한다(SHALL).

#### Scenario: size 2의 기본 셈

- **GIVEN** 풀이 size 3·min_size 2다
- **WHEN** `{"size": 2}`를 보낸다
- **THEN** 함께 맞춘 `min_size`가 1이므로 409 `ceph_min_size_one`이다

#### Scenario: 이미 1인 풀

- **GIVEN** 풀이 size 1·min_size 1이다
- **WHEN** 자리가 충분할 때 `{"size": 2}`를 보낸다
- **THEN** 새로 1이 되는 것이 아니므로 확인 없이 받는다

### Requirement: 미리보기는 데이터 옮김과 장애 영역 하나를 잃을 때를 셈한다

API는 정책 미리보기에 바뀐 뒤의 값과 `places`, `moves_data`(규칙이 바뀜), `written_bytes`, `freed_bytes`, `loss_blocks_io`(`size - 1 < min_size`),
`refill`(`places > size`), 그리고 경고 코드를 담아야 한다(SHALL).

#### Scenario: size를 줄인다

- **GIVEN** 저장한 양이 100바이트인 size 3·min_size 2 풀이고 호스트가 셋이다
- **WHEN** `{"size": 2, "allow_min_size_one": true}`로 미리보기를 부른다
- **THEN** `written_bytes` 0, `freed_bytes` 100, `loss_blocks_io` false, `refill` true이고 `warnings`는 `["min-size-one"]`이다

#### Scenario: size를 늘린다

- **GIVEN** 저장한 양이 100바이트인 size 2·min_size 1 풀이고 호스트가 셋이다
- **WHEN** `{"size": 3}`으로 미리보기를 부른다
- **THEN** `after.min_size` 2, `written_bytes` 100(저장한 양 × 늘어난 사본 하나), `freed_bytes` 0, `moves_data` false이고 `warnings`는 `["no-refill"]`이다

#### Scenario: min_size를 size와 같게 한다

- **WHEN** "size를 줄인다"의 풀에 `{"min_size": 3}`을 보낸다
- **THEN** `warnings`는 `["loss-blocks-io", "no-refill"]`이다

#### Scenario: 장애 영역을 osd로 바꾼다

- **GIVEN** "size를 줄인다"의 풀이고 up·in OSD는 다섯이다
- **WHEN** `{"placement": {"failure_domain": "osd"}}`를 보낸다
- **THEN** `after.rule`은 `opl-rep-any-osd`, `places`는 5, `moves_data`는 true, `written_bytes`는 300(저장한 양 × size)이다
- **AND** `warnings`는 `["osd-domain", "moves-data"]`다

### Requirement: 같은 일을 하는 Task가 끝나기 전에는 새로 받지 않는다

API는 `ceph-fs-create`·`ceph-s3-enable`·`ceph-s3-disable` 중 하나가 끝나지 않았으면 RBD 풀 만들기를, 같은 Ceph 풀의 `ceph-pool-change`가 끝나지 않았으면 그 풀의 정책 바꾸기를, `ceph-crush-sync`가 끝나지 않았으면 CRUSH 맞추기를 409
`ceph_busy`로 거절해야 한다(SHALL).

#### Scenario: S3를 켜거나 끄는 동안 새 풀을 신청한다

- **WHEN** RBD 키의 권한을 바꾸는 `ceph-s3-enable` 또는 `ceph-s3-disable` Task가 끝나기 전에 유효한 `POST /ceph/pools`를 보낸다
- **THEN** 409 `ceph_busy`다. `ceph-s3-set`은 이 검사에 포함하지 않는다

#### Scenario: 같은 풀을 다시 바꾼다

- **GIVEN** `vmpool`의 `ceph-pool-change`가 끝나지 않았다
- **WHEN** `vmpool`에 다른 정책 바꾸기를 보낸다
- **THEN** 409 `ceph_busy`이고 글에 그 Task의 id가 있다
- **AND** Task의 노드가 꺼져 있거나 없으면 노드를 되살리거나 `cluster remove-node`로 빼라는 말이 덧붙는다
- **AND** 같은 본문의 미리보기는 도는 Task를 보지 않는다

#### Scenario: CRUSH 맞추기가 돈다

- **GIVEN** `ceph-crush-sync`가 끝나지 않았다
- **WHEN** 옮길 호스트가 남은 채로 `POST /ceph/crush`를 다시 부른다
- **THEN** 409 `ceph_busy`다

#### Scenario: 파일 시스템을 만드는 동안 RBD 풀을 요청한다

- **GIVEN** `ceph-fs-create` Task가 끝나지 않았다
- **WHEN** `{"name":"vmpool"}`로 `POST /ceph/pools`를 부른다
- **THEN** 409 `ceph_busy`다

#### Scenario: 풀 만들기는 겹쳐도 받는다

- **GIVEN** 스토리지 풀 `vms`의 `ceph-pool-create`가 끝나지 않았다
- **WHEN** 같은 본문으로 `POST /ceph/pools`를 다시 부른다
- **THEN** `ceph_busy`로 막지 않고 202다
- **AND** 앞 Task가 `vms`를 등록한 뒤에 도는 뒤 Task는 `storage pool "vms" already exists`로 실패한다

### Requirement: 정책은 자리, size, min_size 차례로 건다

노드는 `ceph-pool-change`에서 자리, `size`, `min_size`를 이 차례로 걸고, 데이터가 다 옮겨지기를 기다리지 않고 Task를 끝내야 한다(SHALL).

#### Scenario: 셋을 모두 바꾼다

- **WHEN** 기본 자리, size 1, min_size 1로 바꾸는 Task가 돈다
- **THEN** 규칙을 확인해 `crush_rule`을 걸고, `mon_allow_pool_size_one`을 켜고, size를 `--yes-i-really-mean-it`과 함께 1로, 마지막에 min_size를 1로
  건다

#### Scenario: size만 바꾼다

- **WHEN** size 3·min_size 2로만 바꾸는 Task가 돈다
- **THEN** CRUSH 규칙은 읽지도 바꾸지도 않는다

#### Scenario: 도중에 실패한다

- **GIVEN** 자리와 `size`를 함께 바꾸는 Task가 새 규칙을 걸었다
- **WHEN** `size`를 거는 Ceph 명령이 실패한다
- **THEN** Task는 실패하고 먼저 건 규칙을 되돌리지 않는다
- **AND** 상태를 새로 읽은 뒤 같은 요청을 다시 보내면 남은 차이만 새 Task에 담는다

#### Scenario: 받은 뒤 풀이 사라졌거나 이레이저 코딩이다

- **WHEN** Task가 볼 때 Ceph 풀이 없거나 이레이저 코딩 풀이다
- **THEN** 아무것도 바꾸지 않고 실패한다

### Requirement: CRUSH 보기는 호스트마다 지금 자리와 레이블이 원하는 자리를 보인다

API는 `GET /ceph/crush`에 OSD가 있는 CRUSH 호스트마다 지금 자리(`now`), 그 노드의 레이블 `room`·`row`·`rack`이 원하는 자리(`want`), 옮길지(`moves`)를
답하되, Orbivisor 노드로 찾지 못한 호스트의 원하는 자리는 지금 자리로 두어야 한다(SHALL).

#### Scenario: 레이블을 달았다

- **GIVEN** `node1`은 `root=default` 바로 아래에 있고 레이블 `rack=r1`이 있다
- **WHEN** `GET /ceph/crush`를 부른다
- **THEN** `node1`의 `want`는 `{"rack": "r1"}`이고 `moves`는 true다

#### Scenario: 이름이 다른 호스트를 노드에 잇는다

- **GIVEN** CRUSH 호스트 `ms-kim-vm-2`의 OSD public 주소 `192.168.0.182`를 가진 노드는 `svc02` 하나다
- **WHEN** 보기를 부른다
- **THEN** 그 호스트의 `node`는 `svc02`이고 `svc02`의 레이블로 원하는 자리를 정한다(CRUSH 호스트와 이름이 같은 노드가 있으면 그 노드다)
- **AND** 이름과 주소가 서로 다른 노드를 가리키거나, 이름이 같은 노드가 없고 그 주소를 두 노드가 가지면 모르는 호스트로 둔다

#### Scenario: 노드가 아닌 호스트

- **GIVEN** 랙 `r9` 아래의 호스트 `far`는 Orbivisor 노드가 아니다
- **WHEN** 보기를 부른다
- **THEN** `far`의 `moves`는 false다

#### Scenario: 레이블을 지웠다

- **GIVEN** 호스트가 랙 `r1` 아래에 있는데 노드의 `rack` 레이블이 없거나 빈 값이다
- **WHEN** 보기를 부른다
- **THEN** `want`는 비어 있고 `moves`는 true다

### Requirement: 레이블로 계층을 지을 수 없으면 하나도 옮기지 않는다

API는 원하는 자리의 버킷 이름이 규칙(`A-Za-z0-9._-` 1~64자, `default` 아님)에 맞지 않거나, OSD가 있는 CRUSH 호스트의 이름과 같거나, 두 층에
쓰이거나, 두 부모 아래에 놓이면 `POST /ceph/crush`를 409 `ceph_crush_invalid`로 거절하고, 옮길 호스트가 없으면 409 `ceph_crush_in_sync`로 거절해야 한다(SHALL).

#### Scenario: 랙 이름이 호스트 이름과 겹친다

- **GIVEN** `node1`의 레이블이 `rack=node2`이고 `node2`는 CRUSH 호스트다
- **WHEN** `POST /ceph/crush`를 부른다
- **THEN** 409 `ceph_crush_invalid`이고 글에 `has the name of a Ceph host`가 있다
- **AND** `GET /ceph/crush`는 200이고 같은 까닭이 `problems`에 있다

#### Scenario: 같은 랙이 두 줄 아래에 있다

- **GIVEN** `node1`은 `row=w1`·`rack=r1`, `node2`는 `row=w2`·`rack=r1`이다
- **WHEN** 계획을 짓는다
- **THEN** `problems`에 랙 `r1`이 두 부모 아래에 있다는 줄이 있다

#### Scenario: 노드가 아닌 호스트의 자리와 어긋난다

- **GIVEN** 노드가 아닌 호스트 `far`가 `root=default` 바로 아래의 랙 `r9`에 있고, `node1`의 레이블은 `room=hall`·`rack=r9`다
- **WHEN** `POST /ceph/crush`를 부른다
- **THEN** `far`의 지금 자리도 겹침 검사에 들어 409 `ceph_crush_invalid`이고, 글에 `rack "r9" is under both root=default and room=hall`이 있다

#### Scenario: 이미 맞다

- **GIVEN** 노드에 레이블이 없고 호스트는 모두 `root=default` 바로 아래다
- **WHEN** `POST /ceph/crush`를 부른다
- **THEN** 409 `ceph_crush_in_sync`다

### Requirement: CRUSH 맞추기는 버킷을 위에서 아래로 짓고 호스트를 옮긴다

노드는 `ceph-crush-sync`에서 옮길 호스트마다 `room`·`row`·`rack` 가운데 있는 층의 버킷을 만들어 바로 위 부모 아래에 두고, 마지막에 호스트를 가장 아래
버킷(레이블이 없으면 `root=default`) 아래로 옮겨야 한다(SHALL).

#### Scenario: 방과 랙

- **WHEN** `node1`은 `room=hall`·`rack=r1`로, `node2`는 레이블 없음으로 맞춘다
- **THEN** `hall`을 `root=default` 아래, `r1`을 `room=hall` 아래, `node1`을 `rack=r1` 아래, `node2`를 `root=default` 아래로 옮긴다
- **AND** 호스트가 떠나 빈 버킷은 지우지 않는다

#### Scenario: 요청의 감사 설명

- **WHEN** `node1`(`rack=r1`)과 `node2`(`room=hall`, `rack=r2`)를 옮기는 `POST /ceph/crush`가 202로 끝난다
- **THEN** 감사 로그의 설명은 `ceph crush sync node1 rack=r1, node2 room=hall/rack=r2`다

#### Scenario: 중간에 실패한다

- **WHEN** 둘째 호스트의 Ceph 명령이 실패한다
- **THEN** Task는 실패하고 먼저 옮긴 호스트는 옮긴 자리에 남는다

### Requirement: CLI는 풀 만들기의 위험한 배치를 경고한다

CLI는 `ceph pool create`가 받아들여지면 복제 수 2, 장애 영역 `osd`, 이레이저 코딩의 m 1에 각각 stderr 경고를 내고, `--no-wait`가 아니면 Task가 끝날
때까지 최대 2시간 기다려야 한다(SHALL).

#### Scenario: 서버가 size 2를 골랐다

- **GIVEN** 자리가 둘이다
- **WHEN** `orbivisorctl ceph pool create vms`를 실행한다
- **THEN** stderr에 `warning: size 2 can lose data when one copy is down; 3 is recommended`를 쓴다
- **AND** 끝나면 `ceph: storage pool vms (Ceph pool vms, size 2) is ready`를 출력한다

#### Scenario: 기다리지 않거나 너무 오래 걸린다

- **WHEN** `--no-wait`를 준다
- **THEN** 경고를 낸 뒤 `` ceph: task {id} started; follow it with `orbivisorctl task get {id}` ``를 출력하고 끝난다
- **AND** 기다리다 2시간이 지나면 `stopped waiting for task {id} after 120 minutes …` 오류로 끝나고 Task는 멈추지 않는다

#### Scenario: 이레이저 코딩 인자

- **WHEN** `--ec 4+2`와 `--size 3`을 함께 주거나 `--ec 4`를 준다
- **THEN** 서버에 요청하지 않고 인자 오류로 끝난다

### Requirement: CLI는 정책과 CRUSH를 바꾸기 전에 보이고 확인받는다

CLI는 `ceph pool policy`와 `ceph crush apply`에서 무엇이 바뀌는지를 먼저 보이고, `--yes`가 없으면 터미널에서 정해진 이름(풀 이름, `crush`)을 다시 친
뒤에만 바꾸기를 요청하며, 터미널이 아니면 실패해야 한다(SHALL).

#### Scenario: 풀 정책

- **WHEN** 터미널에서 `orbivisorctl ceph pool policy vms --device-class ssd`를 실행한다
- **THEN** 미리보기 API의 답을 `now:`·`after:`·`places:`·`warning:` 줄로 stderr에 보이고 `vms`를 치게 한다
- **AND** 다른 글을 치면 `cancelled`로 끝나고 바꾸지 않는다

#### Scenario: 확인한 뒤 기다린다

- **WHEN** 확인하고 `--no-wait` 없이 `ceph pool policy vms …`나 `ceph crush apply`를 실행한다
- **THEN** Task가 끝날 때까지 최대 2시간 기다리며 진행 단계가 바뀔 때마다 `ceph: changing-pool on node1` 같은 줄을 stderr에 쓴다
- **AND** 끝나면 `ceph: policy of vms changed`나 `ceph: CRUSH hosts moved`를 출력하고, `--no-wait`면 Task id와 `task get` 명령만 출력한다

#### Scenario: 미리보기만

- **WHEN** `--preview`를 준다
- **THEN** 미리보기만 출력하고 끝난다(`-o json`이면 API의 답 그대로)

#### Scenario: 자리의 나머지 반쪽

- **WHEN** `--device-class any`나 `--failure-domain rack` 가운데 하나만 준다
- **THEN** 자리 전체를 새 값으로 보낸다(주지 않은 쪽은 모든 장치, `host`)

#### Scenario: CRUSH

- **WHEN** `orbivisorctl ceph crush`(또는 `ceph crush show`)를 실행한다
- **THEN** 호스트마다 `HOST`·`NODE`·`NOW`·`LABELS`·`STATE` 줄과 까닭 `problem: …` 줄을 출력하고 아무것도 바꾸지 않는다
- **AND** `orbivisorctl ceph crush apply`는 옮길 호스트와 까닭을 보인 뒤 `crush`를 치게 한다

### Requirement: 웹은 위험한 선택을 확인받기 전에는 요청하지 않는다

웹 화면은 풀 카드에서 지금 읽은 OSD로 센 자리가 모자라거나 사본 하나·장애 영역 `osd`를 확인하지 않았으면 만들기를 막고, 정책 대화상자에서는 미리보기가
성공하고 풀 이름을 다시 친 뒤에만 바꾸기를 보내야 한다(SHALL).

#### Scenario: 정책 대화상자

- **GIVEN** 풀 표의 `vmpool`에서 "정책 바꾸기"를 열고 풀 이름을 쳤다
- **WHEN** 아무 값도 고르지 않았거나 미리보기가 400으로 거절됐다
- **THEN** 바꾸기 단추가 꺼져 있고, 거절된 미리보기는 서버의 글을 보인다
- **AND** Orbivisor 풀이 아닌 `.mgr`의 "정책 바꾸기"는 꺼져 있다

#### Scenario: 정책 대화상자에서 하나만 고른다

- **GIVEN** 풀의 장치 종류가 `ssd`, 장애 영역이 `host`다
- **WHEN** 장애 영역만 `osd`로 고른다
- **THEN** `placement`는 `{"device_class": "ssd", "failure_domain": "osd"}`다(고르지 않은 쪽은 CLI와 달리 풀의 지금 값이다)

#### Scenario: 사본 하나를 확인하지 않았다

- **GIVEN** 풀 카드의 이름이 `ceph-2`이고 복제 수가 1이다
- **WHEN** 중복이 없다는 확인 상자를 켜지 않고 만들기를 누른다
- **THEN** 요청을 보내지 않고 확인하라는 글을 보인다
- **AND** 확인 상자를 켜고 다시 누르면 `{"name": "ceph-2", "size": 1}`을 보낸다

#### Scenario: 상태를 지금 읽지 못했다

- **GIVEN** 상태를 읽지 못했거나 옛 보고서(`stale`)만 있다
- **WHEN** 풀 카드에서 만들기를 누른다
- **THEN** 카드는 자리를 세지 않고, 자리가 모자란지는 서버의 답으로 안다

#### Scenario: 이레이저 코딩으로 만든다

- **WHEN** 풀 카드에서 배치 2+1을 고르고 만든다
- **THEN** 복제 수 칸이 사라지고 본문은 `size` 없이 `policy.ec`만 담는다

#### Scenario: 랙 배치

- **WHEN** 관리자가 "랙 배치"에서 맞추기를 누르고 확인한다
- **THEN** `POST /ceph/crush`를 보낸다
- **AND** 옮길 호스트가 없거나 까닭이 있으면 단추가 꺼져 있고, 자리도 레이블도 까닭도 없으면 칸 전체를 보이지 않는다

### Requirement: 웹은 지금 OSD로 셈과 장애 영역 선택지를 보인다

웹 화면은 풀 카드에 정책에 맞는 up·in OSD로 센 쓸 수 있는 용량과 견디는 장애 수를 보이고, 풀 카드와 정책 대화상자의 장애 영역 선택지에는 `host`·`osd`와
OSD가 놓인 `room`·`row`·`rack` 층만 두어야 한다(SHALL).

#### Scenario: 이레이저 코딩의 셈

- **GIVEN** 호스트 셋에 3 TiB인 up·in OSD가 하나씩 있다
- **WHEN** 풀 카드에서 배치 2+1을 고른다
- **THEN** 쓸 수 있는 용량은 약 6 TiB(9 TiB × 2/3)이고, 노드 0대가 꺼져도 계속 쓰고 1대를 잃어도 데이터가 남는다고 보인다

#### Scenario: 복제의 셈과 장애 영역 osd

- **GIVEN** 정책에 맞는 OSD의 원래 용량이 모두 400바이트이고 호스트 셋에 있다
- **WHEN** `size` 3, 장애 영역 `host`로 센다
- **THEN** 쓸 수 있는 용량은 400 ÷ 3바이트이고, 호스트 하나가 꺼져도 계속 쓰고 둘을 잃어도 데이터가 남는다
- **AND** 장애 영역이 `osd`면 견디는 장애 수 대신 한 노드에 모든 사본이 놓일 수 있다는 경고를 보인다

#### Scenario: 랙이 없는 클러스터

- **GIVEN** 랙·줄·방 아래에 놓인 OSD가 없다
- **WHEN** 장애 영역을 고른다
- **THEN** 선택지는 `host`와 `osd`뿐이고, 랙 아래에 OSD가 하나라도 놓이면 `rack`이 더해진다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 보기는 cluster.read, 바꾸기는 cluster.admin이다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/ceph.rs::crush_follows_node_labels` | 시험 |
| 준비된 Ceph의 지금 상태로만 판단한다 | `crates/orbivisor-api/src/ceph.rs::require_ceph` `crates/orbivisor-api/src/ceph.rs::require_ready` `crates/orbivisor-api/src/ceph.rs::status_view` `crates/orbivisor-api/src/ceph_pools.rs::checked` `crates/orbivisor-api/src/ceph_crush.rs::current` `crates/orbivisor-api/src/ceph.rs::read_report` | — | 코드 |
| 풀과 CRUSH 요청은 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/ceph.rs::create_ceph_pool` `crates/orbivisor-api/src/ceph_pools.rs::checked` `crates/orbivisor-api/src/ceph_crush.rs::sync_crush` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 새 풀의 이름은 비어 있어야 한다 | `crates/orbivisor-api/src/ceph.rs::create_ceph_pool` `crates/orbivisor-api/src/ceph.rs::check_ceph_pool_free` `crates/orbivisor-types/src/storage.rs::valid_ceph_name` | `crates/orbivisor-api/tests/ceph.rs::creating_a_pool_checks_the_size_against_the_hosts` | 시험 |
| 자리는 정책에 맞는 up·in OSD의 장애 영역 수다 | `crates/orbivisor-api/src/ceph_pools.rs::places` `crates/orbivisor-api/src/ceph.rs::create_ceph_pool` `crates/orbivisor-api/src/ceph.rs::replica_size` | `crates/orbivisor-api/src/ceph_pools.rs::counts_racks_only_under_racks` `crates/orbivisor-api/tests/ceph.rs::pool_policies_are_checked_against_the_osds` | 시험 |
| 복제 수와 조각 수는 자리 수를 넘지 않는다 | `crates/orbivisor-api/src/ceph.rs::create_ceph_pool` `crates/orbivisor-api/src/ceph.rs::replica_size` | `crates/orbivisor-api/tests/ceph.rs::creating_a_pool_checks_the_size_against_the_hosts` `crates/orbivisor-api/tests/ceph.rs::pool_policies_are_checked_against_the_osds` | 시험 |
| 저장 정책의 값은 정해진 범위다 | `crates/orbivisor-types/src/ceph.rs::validate` `crates/orbivisor-api/src/ceph.rs::create_ceph_pool` `crates/orbivisor-api/src/ceph_pools.rs::plan_change` | `crates/orbivisor-types/src/ceph.rs::pool_policy_is_checked` `crates/orbivisor-api/tests/ceph.rs::pool_policies_are_checked_against_the_osds` `crates/orbivisor-api/src/ceph_pools.rs::refuses_unsafe_or_foreign_changes` | 시험 |
| 풀과 CRUSH Task는 mon 노드에서 돈다 | `crates/orbivisor-api/src/ceph.rs::pool_node` `crates/orbivisor-api/src/tasks/ceph.rs::perform` `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/ceph.rs::read_report` | — | 코드 |
| 만든 풀은 관리 RBD 스토리지 풀로 등록된다 | `crates/orbivisor-api/src/tasks/ceph.rs::create_pool` `crates/orbivisor-driver/src/ceph/host.rs::create_pool` `crates/orbivisor-api/src/tasks/ceph/keys.rs::current_client_gen` `crates/orbivisor-types/src/ceph.rs::client_id` `crates/orbivisor-api/src/ceph.rs::stored_conf` `crates/orbivisor-types/src/layout.rs::stored` `crates/orbivisor-driver/src/ceph/host.rs::wait_pool_active` `crates/orbivisor-api/src/tasks/ceph/fs.rs::narrow_rbd_keys` `crates/orbivisor-api/src/ceph_fs.rs::rbd_entities` `crates/orbivisor-types/src/ceph.rs::narrows_rbd` | `crates/orbivisor-api/tests/ceph_tasks.rs::creating_a_pool_registers_an_rbd_storage_pool` `crates/orbivisor-driver/src/ceph/host.rs::creates_a_single_copy_pool` `crates/orbivisor-api/tests/ceph_tasks.rs::new_rbd_pools_are_added_to_the_narrow_key` `crates/orbivisor-api/tests/ceph_tasks.rs::a_new_rbd_pool_gets_caps_when_only_s3_is_on` | 시험 |
| 남이 쓰는 Ceph 풀은 넘겨받지 않는다 | `crates/orbivisor-driver/src/ceph/host.rs::create_pool` `crates/orbivisor-driver/src/ceph/policy.rs::apply_ec_data_pool` | `crates/orbivisor-driver/src/ceph/host.rs::resumes_a_pool_left_by_a_failed_task` `crates/orbivisor-driver/src/ceph/host.rs::refuses_an_existing_pool_and_reports_ceph_errors` `crates/orbivisor-driver/src/ceph/host.rs::does_not_take_over_another_data_pool` | 시험 |
| 사본 하나는 요청이 적었을 때만 허락한다 | `crates/orbivisor-driver/src/ceph/host.rs::create_pool` `crates/orbivisor-driver/src/ceph/policy.rs::change_pool` `crates/orbivisor-driver/src/ceph/host.rs::fit_mgr_pool` | `crates/orbivisor-driver/src/ceph/host.rs::creates_a_single_copy_pool` `crates/orbivisor-driver/src/ceph/host.rs::lowers_the_mgr_pool_only_below_its_size` `crates/orbivisor-driver/src/ceph/policy.rs::changes_a_pool_in_order` | 시험 |
| 자리는 설정을 이름에 담은 CRUSH 규칙으로 건다 | `crates/orbivisor-driver/src/ceph/policy.rs::replicated_rule` `crates/orbivisor-driver/src/ceph/policy.rs::rule_matches` `crates/orbivisor-driver/src/ceph/policy.rs::apply_replicated_rule` `crates/orbivisor-driver/src/ceph/policy.rs::set_pool_rule` | `crates/orbivisor-driver/src/ceph/policy.rs::placement_makes_the_rule_and_size_alone_does_not` `crates/orbivisor-driver/src/ceph/policy.rs::checks_an_existing_rule` `crates/orbivisor-driver/src/ceph/policy.rs::changes_a_pool_in_order` | 시험 |
| 이레이저 코딩 풀은 데이터만 이레이저 코딩 풀에 둔다 | `crates/orbivisor-driver/src/ceph/policy.rs::apply_ec_data_pool` `crates/orbivisor-driver/src/ceph/policy.rs::ec_profile` | `crates/orbivisor-driver/src/ceph/host.rs::creates_an_erasure_coded_pool_with_a_rule` `crates/orbivisord/tests/ceph.rs::orbivisord_sets_up_ceph_and_runs_a_vm_on_its_pool` | 시험 (실기 미확인) |
| 정책 미리보기와 바꾸기는 같은 판단을 쓴다 | `crates/orbivisor-api/src/ceph_pools.rs::plan_change` `crates/orbivisor-api/src/ceph_pools.rs::preview_pool_change` `crates/orbivisor-api/src/ceph_pools.rs::change_pool` | `crates/orbivisor-api/tests/ceph.rs::changing_a_pool_policy_previews_and_checks_first` | 시험 |
| 관리 스토리지 풀이 쓰는 복제 풀만 바꾼다 | `crates/orbivisor-api/src/ceph_pools.rs::plan_change` `crates/orbivisor-api/src/ceph.rs::local_report` `crates/orbivisor-driver/src/ceph/policy.rs::data_pool` `crates/orbivisor-api/src/ceph.rs::managed_rbd_pools` | `crates/orbivisor-api/src/ceph_pools.rs::refuses_unsafe_or_foreign_changes` `crates/orbivisor-api/tests/ceph.rs::changing_a_pool_policy_previews_and_checks_first` | 시험 |
| 새 복제 수와 min_size는 자리와 서로에 맞아야 한다 | `crates/orbivisor-api/src/ceph_pools.rs::plan_change` `crates/orbivisor-api/src/ceph_pools.rs::default_min_size` | `crates/orbivisor-api/src/ceph_pools.rs::refuses_unsafe_or_foreign_changes` `crates/orbivisor-api/tests/ceph.rs::changing_a_pool_policy_previews_and_checks_first` | 시험 |
| 실제로 바뀌는 값만 Task에 담는다 | `crates/orbivisor-api/src/ceph_pools.rs::plan_change` | `crates/orbivisor-api/src/ceph_pools.rs::refuses_unsafe_or_foreign_changes` `crates/orbivisor-api/src/ceph_pools.rs::previews_what_a_change_does` | 시험 |
| min_size가 새로 1이 되면 따로 확인해야 한다 | `crates/orbivisor-api/src/ceph_pools.rs::plan_change` | `crates/orbivisor-api/src/ceph_pools.rs::refuses_unsafe_or_foreign_changes` `crates/orbivisor-api/tests/ceph.rs::changing_a_pool_policy_previews_and_checks_first` | 시험 |
| 미리보기는 데이터 옮김과 장애 영역 하나를 잃을 때를 셈한다 | `crates/orbivisor-api/src/ceph_pools.rs::plan_change` | `crates/orbivisor-api/src/ceph_pools.rs::previews_what_a_change_does` | 시험 |
| 같은 일을 하는 Task가 끝나기 전에는 새로 받지 않는다 | `crates/orbivisor-api/src/ceph_pools.rs::change_pool` `crates/orbivisor-api/src/ceph_crush.rs::sync_crush` `crates/orbivisor-api/src/ceph.rs::unfinished` `crates/orbivisor-api/src/ceph.rs::busy` `crates/orbivisor-api/src/ceph.rs::create_ceph_pool` `crates/orbivisor-api/src/tasks/ceph.rs::create_pool` `crates/orbivisor-types/src/task.rs::changes_rbd_caps` | `crates/orbivisor-api/tests/ceph.rs::changing_a_pool_policy_previews_and_checks_first` `crates/orbivisor-api/tests/ceph.rs::crush_follows_node_labels` `crates/orbivisor-api/tests/ceph.rs::file_system_routes` | 시험 |
| 정책은 자리, size, min_size 차례로 건다 | `crates/orbivisor-driver/src/ceph/policy.rs::change_pool` `crates/orbivisor-api/src/tasks/ceph.rs::change_pool` | `crates/orbivisor-driver/src/ceph/policy.rs::changes_a_pool_in_order` `crates/orbivisor-driver/src/ceph/policy.rs::placement_makes_the_rule_and_size_alone_does_not` | 시험 |
| CRUSH 보기는 호스트마다 지금 자리와 레이블이 원하는 자리를 보인다 | `crates/orbivisor-api/src/ceph_crush.rs::plan` `crates/orbivisor-api/src/ceph_crush.rs::wanted` `crates/orbivisor-api/src/ceph.rs::osd_node_of` `crates/orbivisor-driver/src/ceph/json.rs::parse_osd_tree` | `crates/orbivisor-api/src/ceph_crush.rs::plans_moves_from_node_labels` `crates/orbivisor-api/tests/ceph.rs::crush_follows_node_labels` `crates/orbivisor-api/src/ceph.rs::osd_hosts_map_to_nodes` | 시험 |
| 레이블로 계층을 지을 수 없으면 하나도 옮기지 않는다 | `crates/orbivisor-api/src/ceph_crush.rs::plan` `crates/orbivisor-api/src/ceph_crush.rs::valid_bucket` `crates/orbivisor-api/src/ceph_crush.rs::sync_crush` | `crates/orbivisor-api/src/ceph_crush.rs::refuses_labels_that_cannot_build_a_tree` `crates/orbivisor-api/tests/ceph.rs::crush_follows_node_labels` | 시험 |
| CRUSH 맞추기는 버킷을 위에서 아래로 짓고 호스트를 옮긴다 | `crates/orbivisor-driver/src/ceph/crush.rs::crush_sync` `crates/orbivisor-api/src/tasks/ceph.rs::crush_sync` `crates/orbivisor-api/src/ceph_crush.rs::describe` | `crates/orbivisor-driver/src/ceph/crush.rs::moves_buckets_top_down_then_the_host` `crates/orbivisor-api/tests/ceph.rs::crush_follows_node_labels` | 시험 |
| CLI는 풀 만들기의 위험한 배치를 경고한다 | `crates/orbivisorctl/src/ceph.rs::ceph` `crates/orbivisorctl/src/ceph.rs::SIZE_TWO` `crates/orbivisorctl/src/ceph.rs::parse_ec` `crates/orbivisorctl/src/ceph.rs::wait` `crates/orbivisorctl/src/ceph.rs::started` `crates/orbivisorctl/src/client.rs::CEPH_WAIT` | — | 코드 |
| CLI는 정책과 CRUSH를 바꾸기 전에 보이고 확인받는다 | `crates/orbivisorctl/src/ceph.rs::ceph` `crates/orbivisorctl/src/ceph.rs::confirm` `crates/orbivisorctl/src/ceph.rs::policy_body` `crates/orbivisorctl/src/ceph.rs::preview_lines` `crates/orbivisorctl/src/ceph.rs::crush_lines` `crates/orbivisorctl/src/ceph.rs::wait` `crates/orbivisorctl/src/ceph.rs::stage_line` `crates/orbivisorctl/src/client.rs::CEPH_WAIT` | — | 코드 |
| 웹은 위험한 선택을 확인받기 전에는 요청하지 않는다 | `web/src/ceph/poolPolicy.tsx::PoolPolicyDialog` `web/src/ceph/poolPolicy.tsx::PoolActions` `web/src/ceph/crush.tsx::CrushSection` `web/src/ceph/ceph.ts::poolEstimate` `web/src/ceph/poolPolicy.tsx::changeRequest` `web/src/ceph/create/quick.tsx::PoolCard` `web/src/ceph/create/quick.tsx::copiesProblem` `web/src/ceph/create/quick.tsx::policyBody` | `web/src/ceph/CephPage.test.tsx` `web/src/ceph/create/quick.test.tsx` | 시험 |
| 웹은 지금 OSD로 셈과 장애 영역 선택지를 보인다 | `web/src/ceph/ceph.ts::poolEstimate` `web/src/ceph/ceph.ts::topologyDomains` `web/src/ceph/create/quick.tsx::PoolEstimateText` `web/src/ceph/poolPolicy.tsx::PoolPolicyDialog` | `web/src/ceph/ceph.test.ts` `web/src/ceph/create/quick.test.tsx` | 시험 |

## 확인 메모

- **계보** — 계획 195에서 S3만 설정한 경우에도 새 RBD 풀의 권한을 한정한다. S3를 켜거나 끌 때 RBD 풀 생성 요청을 거절하는 순서는 코드로 확인했다.
- **계보**:
  - 계획 194의 CephFS 1단계는 RBD 풀 등록 전에 풀별 권한을 적용하고 파일 시스템 생성과 요청이 겹치는지 검사한다.
  - 계획 56이 풀 만들기 Task `ceph-pool-create`(복제 수, 표시 `orbivisor-pool`, 이어서 하기)를 만들었다.
  - 계획 130-4가 `policy`(이레이저 코딩·장치 종류·장애 영역)와 기능 `ceph-pool-policy`를 더했다. 자리 수를 up이고 in인 OSD로 세는 것과 데이터
    풀의 남의 것 확인은 그 보안 검토에서 더해졌다.
  - 계획 131-1이 정책 미리보기·바꾸기와 기능 `ceph-pool-change`를, 131-2가 CRUSH 보기·맞추기와 기능 `ceph-crush-topology`를 더했다.
  - 계획 문서는 이 capability의 단락과 결과만 읽었고, 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md`는 읽지 않았다.
- **실기 확인**: 계획 130은 실험실에 OSD로 쓸 디스크가 없어 실험실 확인을 하지 않았고, 두 노드 이상의 장애 영역 `host` 이레이저 코딩은 가짜 실행기
  시험뿐이라고 적었다. 계획 131도 진짜 Ceph는 CI의 `ceph` 일(한 노드, 루프 장치 OSD 셋)에서만 돈다고 적었다. 그 CI 시험이 실제 Ceph로 보는 것은
  size 1 풀, 장애 영역 `osd`의 이레이저 코딩 2+1, size 2·장애 영역 `osd`로 바꾸기, 랙 하나로 맞추기다.
- **문서와 코드의 차이**:
  - `docs/guide/storage.md` Ceph 자동 구성 "풀 크기", `create_ceph_pool`의 API 설명, `CephPoolRequest.size`의 설명, CLI `--size` 도움말 — 기본 복제 수를
    min(3, OSD가 up인(또는 있는) 호스트 수)로 적었다 — 코드는 up이면서 in이고 장치 종류가 맞는 OSD의 장애 영역 수로 센다.
  - 같은 절 "저장 정책" — 자리 수는 장치 종류가 맞는 up OSD의 호스트 수(`osd`면 OSD 수)다 — 코드는 in인 것만 세고, `rack`·`row`·`room`이면 그 층의 이름
    수를 센다.
  - 같은 절 "랙·줄·방 장애 영역" — 기능 `ceph-crush-topology`가 모든 노드에 있어야 한다 — `GET /ceph/crush`는 기능을 확인하지 않는다.
  - 같은 절 "정책 바꾸기" — 그 장치 종류의 up OSD가 없으면 409 `ceph_not_ready` — 장애 영역이 `rack`·`row`·`room`이고 그 층에 놓인 OSD가 없을 때도 같은
    409다.
  - 같은 절 "정책 바꾸기" — Orbivisor 스토리지 풀이 아닌 Ceph 풀이면 409 `ceph_pool_foreign` — 같은 Ceph를 관리 conf가 아닌 conf로 등록한 스토리지 풀의
    Ceph 풀도 같은 409다.
  - 같은 절 "랙·줄·방 장애 영역" — 레이블 값의 규칙은 `[A-Za-z0-9._-]` 1~64자다 — 코드는 `default`도 거절하고, 오류 글도 글자와 길이만 말한다.
  - 같은 절 "랙·줄·방 장애 영역" — 웹의 풀 만들기·정책 바꾸기에서 랙·줄·방을 고를 수 있다 — 웹은 OSD가 이미 놓인 층만 보이므로 맞추기 전에는 고를 수
    없다.
  - 같은 절 "파일 위치", `create_ceph_pool`의 API 설명, CLI `ceph pool create` 도움말 — 등록하는 풀의 사용자는 `orbivisor`다 — 클라이언트 키를 바꾼 뒤에는
    지금 세대의 이름(`orbivisor-1` 등)이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 파일 시스템 이름이 있을 때의 `narrowing-keys` 단계와 등록 순서, 옛 사용자 포함, 권한 적용 실패 뒤 등록 중단은 코드로 확인했다. 풀 생성 시험은 현재 사용자의 권한에 새 풀이 포함되는지 본다.
  - 보기는 cluster.read, 바꾸기는 cluster.admin이다: "보기 역할로 풀 정책을 본다"(경로 표로 확인했다).
  - 풀과 CRUSH 요청은 모든 노드가 기능을 알릴 때만 받는다: "섞인 판에서 정책 없는 풀", "CRUSH 보기는 막지 않는다". 나머지 셋은 앞 판이 그
    기능을 모를 때만 도는 단언이다(기능 `upgrade-it`의 시험). CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않고, 이 요구사항의 시험 근거는
    이 단언들뿐이다(대장 `Q-1791`).
  - 새 풀의 이름은 비어 있어야 한다: "이레이저 코딩 데이터 풀의 이름".
  - 자리는 정책에 맞는 up·in OSD의 장애 영역 수다: "랙 아래에 없는 호스트"의 OSD 다섯 가운데 셋이라는 배치는 단위 시험의 배치다.
  - 복제 수와 조각 수는 자리 수를 넘지 않는다: "이레이저 코딩의 메타 풀".
  - 만든 풀은 관리 RBD 스토리지 풀로 등록된다: "풀을 만드는 동안 클라이언트 키를 바꿨다"(키 교체 시험은 풀을 등록한 뒤에 바꾼다), "섞인 판의 conf 경로",
    "PG가 active가 되지 않는다", "Task가 도는 동안 이름을 빼앗겼다"의 Ceph 풀을 만든 뒤 부분.
  - 자리는 설정을 이름에 담은 CRUSH 규칙으로 건다: "사람이 다르게 만든 같은 이름의 규칙"은 규칙 판정 함수와 `replicated_rule` 쪽만 시험이 있다.
  - 관리 스토리지 풀이 쓰는 복제 풀만 바꾼다: `big`의 `size`·`min_size`만 바꾸기.
  - 새 복제 수와 min_size는 자리와 서로에 맞아야 한다: "장애 영역을 알 수 없는 규칙".
  - 실제로 바뀌는 값만 Task에 담는다: "size를 바꾸면 min_size도 담는다"(시험은 둘 다 달라지는 요청만 본다).
  - min_size가 새로 1이 되면 따로 확인해야 한다: "이미 1인 풀"(CI 시험은 확인을 넘긴 채 바꾼다).
  - 미리보기는 데이터 옮김과 장애 영역 하나를 잃을 때를 셈한다: "size를 늘린다".
  - 같은 일을 하는 Task가 끝나기 전에는 새로 받지 않는다: 노드가 꺼졌을 때 덧붙는 말(같은 함수를 mgr 더하기로 보는 시험만 있다), Task가 도는 동안의 미리보기,
    "풀 만들기는 겹쳐도 받는다".
  - 정책은 자리, size, min_size 차례로 건다: "도중에 실패한다", 데이터 옮김을 기다리지 않는 것.
  - CRUSH 보기는 호스트마다 지금 자리와 레이블이 원하는 자리를 보인다: "레이블을 지웠다".
  - 레이블로 계층을 지을 수 없으면 하나도 옮기지 않는다: "노드가 아닌 호스트의 자리와 어긋난다".
  - CRUSH 맞추기는 버킷을 위에서 아래로 짓고 호스트를 옮긴다: "중간에 실패한다", 빈 버킷을 남기는 것.
  - 웹은 위험한 선택을 확인받기 전에는 요청하지 않는다: 자리가 모자랄 때와 장애 영역 `osd`의 확인 상자, "정책 대화상자에서 하나만 고른다", "상태를 지금
    읽지 못했다", 랙 배치 단추와 칸을 숨기는 조건.
  - 웹은 지금 OSD로 셈과 장애 영역 선택지를 보인다: 장애 영역 `osd`의 경고 글과 두 화면이 선택지 함수를 쓰는 것(시험은 셈 함수와 이레이저 코딩 카드를 본다).
  - 근거가 `코드`인 요구사항에도 조각을 보는 시험은 있다: Task 재시작의 실패 글은 다른 종류의 Task로 `crates/orbivisor-api/tests/tasks.rs`가, CLI의 `--ec` 해석·
    정책 본문과 미리보기 줄·CRUSH 표·이름 다시 치기의 비교는 `crates/orbivisorctl/src/ceph.rs`의 단위 시험이 본다. 명령이 확인 전에 요청하지 않는 것과 기다리기는
    보지 않는다.
- **다루지 않는 것**:
  - 파일 시스템과 전용 풀 만들기는 `ceph-fs`, RBD 권한 범위와 주기적 재계산은 `ceph-keys`
  - Ceph 부트스트랩, mon·mgr 더하기, 상태 보고서(`GET /ceph/status`)와 그 캐시의 공통 규칙, 웹의 처음 구성 마법사 — `ceph-setup`
  - OSD 더하기·빼기·디스크 바꾸기 — `ceph-osds`
  - mon·mgr 빼기와 차례 재시작 — `ceph-lifecycle`, 클라이언트 이름의 세대와 키 교체 — `ceph-keys`
  - RBD 스토리지 풀의 확인·용량·지우기와 바깥 Ceph를 `pool create --rbd`로 등록하기 — `storage-pools`
  - 노드 레이블 붙이기 — `nodes`, Task의 조회와 줄의 공통 규칙 — `tasks`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 이어서 하는 풀 만들기가 앞 정책을 되돌리지 않는다. 지금 동작 — 이미 있는 Ceph 풀(만들다 멈췄거나, Orbivisor에서만 지운 풀)을 기본
    정책으로 다시 만들면 앞서 건 `opl-rep-…` 규칙과 `rbd_default_data_pool`을 그대로 둔 채 성공한다. 그러면 복제·모든 장치로 요청한 풀이 옛 장치
    종류나 이레이저 코딩 데이터 풀을 계속 쓴다. 의심하는 까닭 — 이어서 하기는 복제 수를 요청대로 다시 맞추고, 정책 바꾸기는 기본 자리도
    `replicated_rule`로 명시해 건다. 앵커 — `crates/orbivisor-driver/src/ceph/host.rs::create_pool`,
    `crates/orbivisor-driver/src/ceph/policy.rs::apply_replicated_rule`, `crates/orbivisor-driver/src/ceph/policy.rs::set_pool_rule`.
  - 결함 의심: 랙·줄·방에 놓인 OSD가 없을 때의 글이 틀리다(`crates/orbivisor-api/src/ceph.rs::replica_size`). 지금 동작 — OSD가 모두 up이어도 풀 만들기는 `add OSDs first`, 정책 바꾸기는 `no OSD is up`으로,
    장치 종류를 적었으면 둘 다 `no OSD of device class … is up; add one first`로 거절한다. 의심하는 까닭 — 할 일은 OSD 더하기가 아니라 레이블을 달고 CRUSH를 맞추는 것이고, 시험은 코드 `ceph_not_ready`만 본다. 앵커 —
    `crates/orbivisor-api/src/ceph.rs::create_ceph_pool`, `crates/orbivisor-api/src/ceph_pools.rs::plan_change`.
  - 결함 의심: 이레이저 코딩 데이터 풀의 확인이 늦다. 지금 동작 — `{pool}-data`가 남의 것이거나 프로필이 달라 Task가 실패할 때는 메타 풀 `{pool}`과 이레이저
    코딩 프로필을 이미 만들었고 `.mgr`의 size도 낮췄을 수 있다. 다른 Ceph 풀 이름으로 다시 만들면 앞의 메타 풀이 Ceph에 남는다. 의심하는 까닭 — 메타 풀의 같은
    확인은 아무것도 바꾸기 전에 하고, 시험은 데이터 풀을 바꾸지 않는 것만 본다. 앵커 — `crates/orbivisor-driver/src/ceph/host.rs::create_pool`,
    `crates/orbivisor-driver/src/ceph/policy.rs::apply_ec_data_pool`.
  - 결함 의심: CRUSH 규칙을 읽지 못하면 정책 확인이 느슨해진다. 지금 동작 — `ceph osd crush rule dump`만 실패하면 보고서는 옛것(`stale`)이 아니고 풀의 장치
    종류·장애 영역만 빈다. 그러면 정책 바꾸기는 모든 장치의 호스트 수로 자리를 세므로, ssd 전용 풀의 `size`를 ssd 호스트 수보다 크게 늘리는 요청을 받을 수 있다.
    의심하는 까닭 — 이 API는 읽지 못한 상태로 바꾸지 않고, 호스트로 세는 갈래의 주석은 사람이 만든 규칙만 말한다. 앵커 —
    `crates/orbivisor-driver/src/ceph/host.rs::report`, `crates/orbivisor-api/src/ceph_pools.rs::plan_change`.
  - 결함 의심: CRUSH 맞추기가 `room`·`row`·`rack` 밖의 층과 다른 루트를 모른다. 지금 동작 — 지금 자리는 세 층만 읽고, 옮길 때 맨 위 버킷은 늘 `root=default`
    아래에 둔다. 그래서 사람이 datacenter 아래에 둔 랙에 호스트 하나를 더 넣는 맞추기가 그 랙을 통째로 datacenter에서 빼낼 수 있고, 보기에는 나타나지
    않는다. 의심하는 까닭 — 세 층 안에서는 같은 버킷이 다른 부모 아래면 하나도 옮기지 않는다. 앵커 —
    `crates/orbivisor-driver/src/ceph/json.rs::parse_osd_tree`, `crates/orbivisor-driver/src/ceph/crush.rs::crush_sync`.
  - 의문: CRUSH 맞추기는 장애 영역 `rack`·`row`·`room`인 풀의 자리가 복제 수보다 적어지는지 보지 않고, CLI·웹도 그것을 따로 알리지 않는다. 레이블을 지워
    호스트가 랙을 떠나면 그 풀의 사본을 둘 곳이 모자랄 수 있다. 앵커 — `crates/orbivisor-api/src/ceph_crush.rs::sync_crush`.
  - 의문: 레이블 검사는 OSD 호스트와 원하는 자리의 이름만 본다. CRUSH에 이미 있는 다른 종류의 버킷(예: datacenter)이나 OSD를
    모두 뺀 뒤 남은 빈 호스트 버킷(OSD 빼기는 `osd purge`만 한다)과 이름이 같으면 API는 받고 Task의 Ceph 명령에서 실패할 수 있다. Ceph의 답은 확인하지 않았다. 앵커 — `crates/orbivisor-api/src/ceph_crush.rs::plan`.
  - 의문: 겹침 확인과 Task 만들기가 한 번에 되지 않아 거의 함께 온 두 요청이 모두 받아들여질 수 있다(같은 노드면 줄에서 차례로 돈다). mon·mgr Task는
    `pending` 자리를 잡아 이것을 막는다. 앵커 — `crates/orbivisor-api/src/ceph_pools.rs::change_pool`, `crates/orbivisor-api/src/ceph.rs::create_exclusive`.
  - 의문: 정책 바꾸기가 끝난 뒤 5초(상태 캐시) 안의 요청은 바뀌기 전 값과 견준다. 이때 원래 값으로 돌리는 요청은 `already has this policy`로 거절될 수
    있다. CRUSH 맞추기도 같아서 막 옮긴 호스트를 다시 옮기는 Task를 만들 수 있다. 앵커 — `crates/orbivisor-api/src/ceph.rs::status_view`.
  - 의문: 풀 만들기의 size 2는 Ceph 기본 셈으로 min_size 1이 되지만 `allow_min_size_one` 같은 확인을 요구하지 않는다(CLI·웹이 경고만 한다). 정책
    바꾸기와 다른 것이 의도인지 적은 곳을 찾지 못했다. 앵커 — `crates/orbivisor-api/src/ceph.rs::create_ceph_pool`.
  - 의문: 풀의 장애 영역이 다섯 값 밖(예: `datacenter`)이면 웹은 장치 종류만 골라도 그 값을 `failure_domain`으로 보내 400이 될 것으로 보인다. 앵커 —
    `web/src/ceph/poolPolicy.tsx::changeRequest`.
