# ceph-fs

> 기준 main `439f0bb0` (2026-12-31) · 도메인 storage · 계보 계획 194 · 안내서 `docs/guide/storage.md#cephfs계획-194-기능-ceph-fs`

## Purpose

클러스터 관리자는 Orbivisor가 관리하는 Ceph에 메타데이터 서버(MDS)와 파일 시스템을 만들고, 노드마다 같은 파일에 접근할 수 있는 공유 풀로 등록한다.
노드는 전용 키로 CephFS를 마운트한다. 관리자는 Ceph 화면과 CLI에서 MDS 상태와 기존 RBD 연결을 쓰는 VM을 확인한다.

## Requirements

### Requirement: 클러스터 관리자만 준비된 Ceph에 파일 시스템과 MDS를 구성한다

API는 `POST /ceph/fs`, `POST /ceph/mds`, `DELETE /ceph/mds/{node}`에 루트의 `cluster.admin`을 요구하고 모든 노드가 `ceph-fs`를 알리며 관리 Ceph가 `ready`일 때만 Task를 받아야 한다(SHALL).

#### Scenario: 읽기만 할 수 있는 사용자

- **WHEN** viewer가 파일 시스템 생성이나 MDS 추가·제거를 요청한다
- **THEN** 세 요청 모두 403 `forbidden`이다

#### Scenario: 아직 기능을 모르는 노드가 있다

- **WHEN** 관리자가 `POST /ceph/fs`에 `{}`를 보내거나 MDS 추가·제거를 요청한다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `create_task_with_id`로 만드는 원격 MDS 추가와 MDS가 든 `ceph-node-restart`도 `ceph-fs`를 확인한다

#### Scenario: 관리 Ceph가 없거나 부트스트랩 중이다

- **WHEN** 기능을 갖춘 클러스터에서 `POST /ceph/fs`에 `{}`를 보낸다
- **THEN** 관리 Ceph가 없으면 404 `not_found`이고 `bootstrapping`이면 409 `ceph_not_ready`다

### Requirement: 파일 시스템과 MDS 변경은 mon·mgr 작업과 같은 자리를 쓴다

API는 파일 시스템 생성이나 MDS 추가·제거가 같은 자리를 쓰는 미완료 Task와 겹치면 409 `ceph_busy`로 거절하고, 파일 시스템 생성 때는 RBD 풀 생성과 키 변경도 확인해야 한다(SHALL).

#### Scenario: 파일 시스템 생성 Task가 끝나지 않았다

- **WHEN** MDS나 mgr을 추가하거나 RBD 풀을 만들거나 클라이언트 키를 교체한다
- **THEN** 모두 409 `ceph_busy`다

#### Scenario: 자리를 먼저 잡았다

- **GIVEN** 부트스트랩, mon·mgr·MDS 추가·제거, 파일 시스템 생성 또는 차례 재시작이 `pending`에 있다
- **WHEN** 같은 Ceph에 MDS를 추가하려 한다
- **THEN** 그 Task가 끝나지 않았거나 아직 없고 Task id가 만들어진 지 60초 미만이면 409 `ceph_busy`다
- **AND** 자리가 비어도 같은 종류의 미완료 Task가 있으면 거절한다

#### Scenario: 키 교체가 도중에 멈췄다

- **WHEN** 앞 Task는 끝났지만 `client_next`가 남아 있는 상태에서 `POST /ceph/fs`를 부른다
- **THEN** 409 `ceph_busy`이고 먼저 키 교체를 다시 하라고 알린다
- **AND** `ceph-pool-create`, `ceph-key-rotate`, `ceph-key-revoke` 중 하나라도 끝나지 않았으면 `client_next`가 없어도 거절한다

### Requirement: 관리 파일 시스템은 하나이며 같은 이름으로 등록을 마칠 수 있다

API는 `status.fs`와 `spec.keys.fs`가 모두 있으면 같은 이름의 스토리지 풀이 없어 그 이름으로 재등록할 때만 `POST /ceph/fs`를 받아야 한다(SHALL).

#### Scenario: 공유 폴더의 관리형 파일 시스템 판별

- **WHEN** 크기 제한 또는 스냅샷을 사용할 공유 폴더의 풀을 고른다
- **THEN** CephFS의 경로가 생략되고 마운트 사용자가 관리 대상이며 Ceph 상태의 파일 시스템 이름과 일치해야 관리형으로 취급한다

#### Scenario: 이미 만든 파일 시스템이 있다

- **GIVEN** 이름이 `files`이고 마운트 키가 있다
- **WHEN** `{"name":"other","size":2}`를 보낸다
- **THEN** 409 `ceph_fs_exists`다
- **AND** `files` 풀이 등록돼 있으면 같은 파일 시스템 이름으로도 409 `ceph_fs_exists`다

#### Scenario: 파일 시스템만 만들고 풀 등록에 실패했다

- **GIVEN** `files`의 이름과 마운트 키가 있고 MDS 한 대가 등록돼 있으며 `files` 스토리지 풀이 없다
- **WHEN** 다른 생성 조건도 갖춰 `{"name":"files"}`를 보낸다
- **THEN** 202이고 MDS를 자동으로 보충하지 않는다. 기존 키를 다시 쓰고 기존 RBD 연결 목록을 새로 세지 않는다

### Requirement: 파일 시스템 이름에서 두 Ceph 풀 이름을 만든다

API는 기본 이름 `files` 또는 요청의 `name`에 `-meta`와 `-data`를 붙인 두 이름을 만들고 스토리지 풀 이름과 두 Ceph 풀 이름의 사용 여부를 검사해야 한다(SHALL).

#### Scenario: 이름 길이와 모양

- **WHEN** `name`에 `a/b`, UUID로 해석되는 값 또는 `f` 60자를 보낸다
- **THEN** 400 `invalid_request`다
- **AND** 영문 소문자·숫자·가운데의 `-`로 이뤄진 이름은 접미사 5자를 더한 뒤에도 63자 이하여야 하므로 1~58자까지다

#### Scenario: 이미 등록된 이름

- **GIVEN** 아직 관리 파일 시스템이 없다
- **WHEN** `files` 스토리지 풀이 있거나 등록한 RBD 풀의 Ceph 풀 이름이 `files-meta` 또는 `files-data`인데 기본 이름으로 생성한다
- **THEN** 409 `pool_exists`다

### Requirement: 사본을 놓을 자리에 맞는 복제 정책만 받는다

API는 `POST /ceph/fs`에서 정책과 Ceph 상태를 확인하고 해당 장치 종류의 `up`·`in` OSD가 있는 장애 영역 수 안에서 1~3의 복제 수를 정해야 한다(SHALL).

#### Scenario: 이레이저 코딩과 잘못된 값

- **WHEN** `policy.ec`에 `{"k":2,"m":1}`을 보낸다
- **THEN** 400 `ceph_fs_policy`다
- **AND** `k=1`처럼 정책 자체가 잘못됐거나 `size=4`이면 400 `invalid_request`다. `device_class`는 소문자와 숫자 1~32자만 받는다

#### Scenario: 두 호스트에 나눠 둘 수 있다

- **WHEN** 서로 다른 호스트 두 곳에 쓸 수 있는 OSD가 있고 `{}`로 요청한다
- **THEN** Task의 `size`는 2다. 자리가 셋 이상이면 기본값은 3이다
- **AND** 자리가 하나뿐이면 `size=1`을 명시해야 하며 생략하거나 자리보다 큰 수를 주면 400, 자리가 없으면 409 `ceph_not_ready`다

#### Scenario: 정책으로 자리를 좁힌다

- **WHEN** `device_class=ssd`, `failure_domain=rack`을 고른다
- **THEN** `ssd`가 있는 랙을 중복 없이 세고 랙을 모르는 OSD는 제외한다
- **AND** `rack`·`row`·`room`에는 모든 노드의 `ceph-crush-topology`가 필요하다. `osd`면 개별 OSD를 센다

#### Scenario: 지난 상태만 남았다

- **WHEN** Ceph 상태 캐시가 `stale=true`인 보고서만 돌려준다
- **THEN** 503 `ceph_unreachable`로 거절하고 그 보고서로 복제 수를 정하지 않는다

### Requirement: MDS 자동 선택은 기존 서버를 포함해 두 대를 목표로 한다

API는 마운트 키가 없고 `mds`를 생략하면 유지보수 중이 아닌 온라인 비위트니스 노드에서 등록된 MDS 수를 두 대까지 채우고, 지정하면 지정한 노드만 추가 대상으로 삼아야 한다(SHALL).

#### Scenario: 앞서 한 대만 추가됐다

- **GIVEN** `status.mds`에 `node1`만 있고 마운트 키가 없다
- **WHEN** `mds` 없이 생성 요청을 다시 보낸다
- **THEN** 다른 후보 중 스케줄러가 계산한 여유 메모리가 가장 많은 한 대만 Task의 `mds`에 넣는다. 여유 메모리가 같으면 이름 오름차순이다
- **AND** 후보가 없으면 기존 한 대로 진행한다

#### Scenario: 한 대를 두 번 지정한다

- **WHEN** 기존 MDS가 없고 `mds`에 같은 온라인 노드의 이름과 id를 보낸다
- **THEN** 한 대만 추가하도록 202로 받는다. 이미 MDS가 있는 노드는 추가 대상에서 뺀다
- **AND** 명시한 노드는 유지보수 여부로 거르지 않는다

#### Scenario: 빈 목록 또는 잘못된 노드

- **WHEN** 등록된 MDS가 없는 상태에서 `{"mds":[]}`를 보낸다
- **THEN** 자동 선택을 하지 않고 400 `invalid_request`다
- **AND** 위트니스나 없는 노드를 지정하면 400 `invalid_request`, 오프라인 노드를 지정하면 409 `node_offline`이다

### Requirement: MDS 추가는 노드별 유닛이 켜진 뒤 기록한다

API는 MDS가 없는 온라인 비위트니스 노드에 `ceph-mds-add` Task를 만들고 노드는 유닛이 활성화된 뒤 `status.mds`에 자기 id를 넣어야 한다(SHALL).

#### Scenario: 독립적으로 MDS를 추가한다

- **WHEN** `POST /ceph/mds`에 `{"node":"node1"}`을 보낸다
- **THEN** 202이고 감사 설명은 `ceph mds add node1`이다. 같은 노드가 이미 MDS 목록에 있으면 409 `ceph_exists`다
- **AND** 노드가 없거나 위트니스면 400, 오프라인이면 409 `node_offline`이다

#### Scenario: 유닛과 키링

- **WHEN** `node1`에서 추가 Task가 돈다
- **THEN** Linux와 기존 Ceph 구성, `ceph-mds`를 포함한 꾸러미와 판을 확인한다. public 망 주소가 있을 때만 `ceph` 서비스의 방화벽 설정을 시도하고 데몬 설정을 쓴다
- **AND** `creating-metadata-server`에서 키링이 없으면 `mds.node1` 키링을 만들고, 기존 키링도 소유자를 맞춘 뒤 `ceph-mds.target`을 활성화하고 `ceph-mds@node1`을 즉시 시작한다
- **AND** `1node`처럼 숫자로 시작하면 MDS 이름을 `mds-1node`로 쓴다. 키링 생성 실패 시 목록에 더하지 않는다

### Requirement: 파일 시스템에 필요한 마지막 MDS는 제거할 수 없다

API는 파일 시스템 이름과 마운트 키가 모두 있을 때 `DELETE /ceph/mds/{node}`가 등록된 마지막 MDS를 빼면 거절하고 두 대에서 한 대로 줄이면 `force=true`를 요구해야 한다(SHALL).

#### Scenario: 등록된 MDS가 두 대에서 한 대로 줄어든다

- **WHEN** `node2`의 MDS를 제거한다
- **THEN** 기본은 409 `ceph_limit`이고 `?force=true`로 보내면 202 `ceph-mds-remove` Task와 감사 설명 `ceph mds remove node2 (force)`를 남긴다
- **AND** 제거가 끝나 한 대만 남으면 `force=true`여도 409 `ceph_mds_needed`다

#### Scenario: 생성이 도중에 멈췄다

- **GIVEN** 파일 시스템 이름 `status.fs`는 있고 마운트 키가 없으며 앞 Task는 실패했다
- **WHEN** 마지막 MDS의 제거를 요청한다
- **THEN** 202로 받는다. 온라인 노드에 MDS가 등록돼 있지 않으면 404 `not_found`, 노드가 오프라인이면 409 `node_offline`이다

### Requirement: MDS를 멈추기 전에 Ceph의 허용 여부를 묻는다

노드는 `ceph-mds-remove`에서 `mds ok-to-stop`이 허용할 때만 유닛을 끄고 디렉터리를 옮기고 키를 지운 뒤 MDS 목록에서 빠져야 한다(SHALL).

#### Scenario: 이어받을 서버가 없다

- **WHEN** `removing-metadata-server`에서 Ceph가 `mds ok-to-stop node1`을 거절한다
- **THEN** 요청에 `force=true`가 있었어도 Task가 실패하고 유닛과 `status.mds`를 유지한다

#### Scenario: 제거를 허용했다

- **WHEN** `node1`의 MDS 제거가 성공한다
- **THEN** `ceph-mds@node1`을 중지하고 자동 시작을 끈 뒤 `mds/ceph-node1`을 `.removed-{초}` 접미사가 붙은 이름으로 옮기고 `auth del mds.node1`을 실행한다
- **AND** mon도 mgr도 없는 노드는 MDS 추가·제거 Task가 성공하거나 실패한 뒤 임시 관리자 키링을 지운다

### Requirement: 파일 시스템 생성 Task는 한 mon에서 MDS 추가를 지휘한다

API는 온라인 mon 중 id가 가장 작은 노드에 관리 Ceph를 대상으로 한 `ceph-fs-create` Task를 만들고 그 노드는 지정된 MDS를 순서대로 추가해야 한다(SHALL).

#### Scenario: 두 노드에 MDS를 추가한다

- **WHEN** `files`, 복제 수 2, 추가할 노드 `node1`과 `node2` 순서로 생성을 요청한다
- **THEN** 202이고 감사 설명은 `ceph fs create files size 2 mds node1,node2`다. 장치 종류와 기본값이 아닌 장애 영역은 각각 `class`와 `domain` 뒤에 붙인다
- **AND** Task의 `spec.op`에 `kind`, `name`, `size`와 노드 id 목록을 넣는다. 빈 `mds`와 기본 `policy`는 생략한다

#### Scenario: 원격 노드 추가가 끝나지 않는다

- **WHEN** `adding-metadata-servers`에서 MDS가 없는 노드에 추가한다
- **THEN** 자신이면 직접 처리하고 다른 노드면 `ceph-mds-add` 하위 Task를 만들고 최대 한 시간 기다린다
- **AND** 하위 Task가 실패하거나 사라지거나 시간이 지나면 부모 Task가 실패하고 파일 시스템 생성으로 넘어가지 않는다

### Requirement: 기존 Ceph 풀과 파일 시스템의 용도를 확인한 뒤 이어서 만든다

생성 노드는 `ceph fs ls`와 `osd pool ls detail`에서 이름과 용도가 맞지 않으면 작업을 중단하고 이전에 만든 부분은 다시 만들지 않아야 한다(SHALL).

#### Scenario: 다른 용도의 풀과 이름이 겹친다

- **WHEN** `files`가 아직 없는데 `files-data`에 `rbd` 용도가 있거나, `files`가 `m`과 `d`라는 다른 풀로 이미 만들어져 있다
- **THEN** Task는 MDS 추가와 RBD 권한 변경 전에 실패한다

#### Scenario: 이름을 바꿔 재시도한다

- **GIVEN** 마운트 키가 없고 상태에 이전 시도의 이름 `old`가 남아 있다
- **WHEN** `files`로 생성 Task를 실행한다
- **THEN** Ceph에 `old`가 있으면 이전 이름으로 마치라고 알리고 실패한다. 없고 다른 충돌도 없으면 `files`로 진행한다

#### Scenario: 같은 이름으로 재시도한다

- **WHEN** `files-meta`와 `files-data`가 용도 표시 없이 남아 있고 `files`가 없다
- **THEN** 두 풀은 다시 만들지 않고 복제 수를 맞춘 뒤 `fs new`를 재시도한다. 장치 종류가 지정됐거나 장애 영역이 `host`가 아닌 경우에만 CRUSH 규칙을 설정한다
- **AND** 이미 그 두 풀로 만든 `files`가 있으면 복제 수나 규칙을 바꾸지 않고 활성 MDS를 기다린다

### Requirement: 파일 시스템의 풀을 만들기 전에 RBD 권한을 풀별로 좁힌다

생성 노드는 `status.fs`에 이름을 쓴 뒤 `narrowing-keys`에서 현재와 폐기하지 않은 옛 세대의 RBD 클라이언트 모두에 풀별 권한을 적용해야 한다(SHALL).

#### Scenario: 허용할 풀을 고른다

- **WHEN** `files`를 만들기 전에 현재 풀과 관리 설정을 쓰는 등록 RBD 풀 이름을 모은다
- **THEN** `cephfs` 용도와 `files-meta`·`files-data`, 유효하지 않은 Ceph 이름은 제외한다. `rgw`·`mgr` 용도는 등록된 RBD 풀일 때만 넣는다
- **AND** 용도 표시가 없는 풀과 아직 Ceph 목록에 없는 등록 RBD 풀도 넣는다. 정렬하고 중복을 뺀 뒤 `osd`·`mgr`에 각각 `profile rbd pool=<이름>`을 나열한다

#### Scenario: 대상 풀이 하나도 없다

- **WHEN** 권한을 계산한다
- **THEN** `mon`의 `profile rbd`만 남기고 `osd`·`mgr` 권한을 넣지 않는다

#### Scenario: 권한 적용 실패

- **WHEN** `auth caps`가 실패한다
- **THEN** Task가 `cannot narrow the RBD client key to its pools`로 시작하는 오류를 남기고 `osd pool create`와 `fs new`를 실행하지 않는다

### Requirement: 기존 RBD 연결을 쓰는 QEMU를 기록하기 전에 이동 완료를 기다린다

생성 노드는 권한을 좁힌 뒤 마운트 키가 아직 없으면 관리 RBD 풀을 쓰는 VM과 이동 대상을 조사하고, 첫 조사 때 이동 중이던 VM이나 볼륨이 한도까지 이동을 마치지 못하면 생성을 중단해야 한다(SHALL).

#### Scenario: VM을 옮기는 중이다

- **WHEN** 첫 조사에서 `web`이 `migrating`이고 기다림 한도까지 같은 작업이 진행 중이다
- **THEN** Task는 `VM "web" is still moving`을 알리고 풀을 만들지 않는다
- **AND** 해당 VM의 `incoming` 단계와 관리 RBD 풀이 목적지인 미완료 `volume-move`도 기다린다. VM 스펙 외에 `status.hardware`에 남은 디스크와 마이그레이션 목적지도 조사한다

#### Scenario: 켜는 중인 VM만 남았다

- **WHEN** 처음 확인한 이동은 모두 끝났고 켜는 중인 VM이 기다림 한도까지 남았다
- **THEN** 기다림을 끝내고 그때 확인되는 QEMU를 `status.wide`에 기록해 생성을 계속한다. 기본 한도는 5분이다
- **AND** `starting`·`running`·`stopping`·`migrating`의 실행 노드와 무중단 이중화 보조 노드를 VM id·노드 id·`started_at`으로 구분한다

### Requirement: 두 복제 풀에 PG가 활성화된 뒤 파일 시스템을 만든다

생성 노드는 `creating-file-system`에서 메타데이터 풀과 데이터 풀에 같은 복제 정책을 적용하고 두 풀의 PG가 모두 활성화된 뒤 `fs new`를 실행해 활성 MDS를 기다려야 한다(SHALL).

#### Scenario: 두 호스트에 사본 두 개

- **WHEN** `size=2`로 `files`를 처음 만들며 `up`인 OSD가 있는 호스트가 둘이고 `.mgr`의 복제 수가 3이다
- **THEN** `files-meta`와 `files-data` 순으로 만들고 두 풀의 복제 수를 2로 맞춘다. 데이터 풀에 `bulk=true`를 주고 `.mgr`도 2로 낮춘다
- **AND** 풀마다 PG가 하나 이상이고 전부 `active`이면 `fs new files files-meta files-data`를 실행한다

#### Scenario: 사본 하나를 허용했다

- **WHEN** `size=1`로 새 파일 시스템을 만든다
- **THEN** 전역 `mon_allow_pool_size_one`을 `true`로 설정하고 복제 수를 1로 바꿀 때 `--yes-i-really-mean-it`을 붙인다

#### Scenario: 활성 MDS가 없다

- **WHEN** `fs new` 뒤 기다림 한도까지 `fs status files`가 활성 MDS를 보고하지 않는다
- **THEN** Task가 실패한다. 활성 MDS가 하나 있으면 대기 MDS까지 기다리지 않고 다음 단계로 간다

### Requirement: 마운트 전용 키를 Ceph에 넣은 뒤 공유 풀을 등록한다

생성 노드는 `adding-key`에서 해당 파일 시스템만 읽고 쓰는 마운트 키를 저장하고 Ceph에 넣은 뒤 `registering-pool`에서 같은 이름의 `cephfs` 풀을 등록해야 한다(SHALL).

#### Scenario: 첫 등록

- **WHEN** 세대 0의 클라이언트를 쓰는 클러스터에 `files`를 만든다
- **THEN** `spec.keys.fs`가 비었으면 현재 RBD 키와 같은 형식의 새 키를 저장한다. `client.orbivisor-fs`로 가져오고 풀에는 `user=orbivisor-fs`와 관리 `conf`를 적는다
- **AND** `fs=files`, `path=null`, `nodes=[]`, `shared=true`이고 백업은 기본으로 꺼져 있다. 등록 직전에 같은 이름의 풀이 생기면 덮어쓰지 않고 파일 시스템은 만들어졌다고 알리며 실패한다

#### Scenario: 세대별 권한과 키 전달

- **WHEN** 세대 2의 `files` 마운트 키를 넣는다
- **THEN** `client.orbivisor-fs-2`에 `mds`는 `allow rw fsname=files`, `mon`은 `allow r fsname=files`, `osd`는 `allow rw tag cephfs data=files`만 준다
- **AND** 스냅샷 `s`와 할당량·배치 `p`는 주지 않는다. `auth import`에 0600 임시 키링 경로만 넘기고 사용 뒤 파일을 지운다

### Requirement: 노드는 마운트 키를 RBD 키링과 분리한다

Ceph 에이전트는 mon이 등록돼 있으면 Linux 비위트니스 노드의 관리 설정 디렉터리에 각 세대의 마운트 키를 별도 0600 파일로 써야 한다(SHALL).

#### Scenario: 세대가 바뀐다

- **WHEN** 세대 0에서 1로 교체한다
- **THEN** `ceph.client.orbivisor-fs.secret`과 `ceph.client.orbivisor-fs-1.secret`에 각각 해당 키만 쓴다. 현재·다음·옛 세대 목록에서 빠진 세대의 파일은 지운다
- **AND** RBD 키링에 마운트 키를 넣지 않고 Raft 저장 시 `fs.key`, `fs.next`와 `fs.old`의 각 `key`를 봉인 대상으로 삼는다

### Requirement: 대표 mon이 풀 구성이 바뀔 때 RBD 권한을 다시 계산한다

Ceph 에이전트는 `ready`인 Ceph에 `status.fs`가 있으면 온라인 mon 중 id가 가장 작은 노드에서 클라이언트 이름과 필요한 권한을 계산하고 마지막으로 적용한 값과 다를 때만 다시 적용해야 한다(SHALL).

#### Scenario: 관리 풀과 Ceph의 목록이 각각 바뀐다

- **WHEN** `vms`를 관리 RBD 풀로 등록하고 나중에 Ceph에만 용도 표시가 없는 `byhand`를 만든다
- **THEN** 처음에는 `vms`에, 다음에는 `byhand`와 `vms`에 권한을 준다
- **AND** 마운트 키가 생기기 전에도 계산한다. Ceph·스토리지 풀 변경이나 20초 대기 후 다시 돌며 대표에서 빠지면 적용 기록을 비운다

### Requirement: MDS 부족과 이전 연결의 해소를 Ceph 상태에 반영한다

대표 mon의 에이전트는 파일 시스템 이름과 마운트 키가 있으면 이전 연결 목록에서 끝난 QEMU를 빼고 `ceph fs dump`로 판단한 MDS 부족 상태를 `fs_trouble`에 반영해야 한다(SHALL).

#### Scenario: 이전 QEMU가 바뀐다

- **WHEN** `web`을 옮겨 실행 노드가 달라지거나 껐다 켜서 `started_at`이 달라진다
- **THEN** 기존 노드와 시작 시각에 해당하는 항목이 빠진다. 같은 QEMU인 이중화 보조의 기록은 유지한다

#### Scenario: 활성과 대기가 차례로 돌아온다

- **WHEN** 해당 파일 시스템에 `laggy_since`가 없는 `up:active`가 하나도 없다
- **THEN** `no-active`다. 활성은 있고 덤프의 `standbys`가 비었으면 `no-standby`다
- **AND** 둘 다 갖추면 표시를 지운다. 덤프 읽기 실패 시 앞 값을 유지한다

### Requirement: Ceph 구성과 현재 파일 시스템 보고서를 구분한다

API는 루트 `cluster.read`로 `GET /ceph`에서 등록 정보와 기존 연결을 조회하게 하고, `GET /ceph/status`의 새 보고서에는 이름과 마운트 키가 모두 있을 때 조회한 파일 시스템 상태만 넣어야 한다(SHALL).

#### Scenario: 구성에 파일 시스템 이름만 남았다

- **WHEN** `status.fs=files`이고 마운트 키가 없을 때 두 API를 읽고 상태를 `?refresh=true`로 갱신한다
- **THEN** 구성에는 `fs`가 있지만 보고서에는 `fs`가 없다. 파일 시스템만 읽지 못해도 나머지 Ceph 보고서가 정상이면 200으로 내보낸다
- **AND** 구성에는 `mds`와 현재도 일치하는 VM id 목록 `wide_vms`를 넣고 빈 목록과 마운트 키는 싣지 않는다

#### Scenario: 데이터 풀 사용량과 활성 MDS

- **WHEN** `ceph fs status files`가 rank 0의 활성 `b`, 대기 `a`, 연결 2개를 보고한다
- **THEN** `fs.active=b`, `standby=["a"]`, `state=active`, `clients=2`이고 첫 `data` 풀의 `used`·`avail`을 `used_bytes`·`available_bytes`로 보낸다
- **AND** 대기는 이름순이다. `replay`나 `active(laggy)`는 상태 문자열만 남고 활성 이름은 없다. Ceph 응답의 `clients` 배열이 비면 보고서에서 `fs`를 뺀다

### Requirement: Linux 노드는 풀 id별로 CephFS를 커널에 마운트한다

노드는 사용 가능한 `cephfs` 풀의 `{mount_root}/{풀 id}`에 `mount -t ceph`로 연결하고 항상 `nosuid,nodev,noexec,recover_session=clean`과 설정 파일 경로를 지정해야 한다(SHALL).

#### Scenario: 비밀 파일이 있다

- **WHEN** `files`의 사용자 `orbivisor-fs`에 해당하는 `ceph.client.orbivisor-fs.secret`이 `conf` 옆에 있다
- **THEN** `orbivisor-fs@.files=/`를 마운트하며 `secretfile`에는 경로만 넣는다. 파일이 없으면 이 옵션을 뺀다

#### Scenario: 바깥 Ceph의 일부 경로를 쓴다

- **WHEN** `fs=cold`, `path=/vm`이고 사용자와 설정을 생략한다
- **THEN** `admin@.cold=/vm`과 `conf=/etc/ceph/ceph.conf`를 쓴다
- **AND** macOS에서는 마운트하지 않고 `cephfs pools are not supported on macOS`로 준비되지 않았음을 알린다

### Requirement: 노드는 마운트와 쓰기를 확인해 풀의 준비 상태를 알린다

노드는 마운트와 풀 확인에 각각 기본 30초와 10초 한도를 적용하고 확인에 성공한 풀만 `ready=true`로 보고해야 한다(SHALL).

#### Scenario: 마운트와 용량 확인에 성공했다

- **WHEN** `/proc/self/mountinfo`의 `ceph` 원본이 `사용자@fsid.files=/`이고 풀 디렉터리 확인이 성공한다
- **THEN** 확인용 파일 쓰기·삭제와 용량 측정 후 가져오기 폴더의 파일 목록을 보고하고 유효한 UUID를 `ceph_fsid`로 기록한다. 옛 `mon주소:/경로` 꼴에서는 fsid를 얻지 못한다

#### Scenario: 마운트와 확인이 지연된다

- **WHEN** 마운트가 진행 중이거나 실패한다
- **THEN** 진행 중에는 `mount in progress`, 실패하면 해당 오류를 적는다. 재시도 간격은 15초부터 두 배로 늘어나며 최대 300초다
- **AND** 마운트 후 확인이 한도를 넘으면 `the ceph file system is not responding`으로 준비되지 않았음을 알리고 앞 확인이 끝날 때까지 같은 검사를 겹쳐 실행하지 않는다

#### Scenario: 커널이나 MDS의 오류

- **WHEN** 마운트 오류에 `error 524`가 있다
- **THEN** `aes256k`를 인식할 수 없는 커널을 갱신하라고 알린다. `no mds`가 있으면 활성 MDS와 해당 파일 시스템에 대한 사용자의 권한을 확인하라고 알린다

### Requirement: 마운트 사용자가 바뀌면 유지보수 때 다시 연결한다

노드는 유지보수 중에 마운트된 Ceph 사용자가 풀의 사용자와 다르면 이 노드의 미완료 Task와 해당 풀을 쓰는 VM을 확인하고 기존 마운트를 해제한 뒤 새 사용자로 다시 연결해야 한다(SHALL).

#### Scenario: 노드가 백업 중이다

- **WHEN** 풀의 사용자가 `orbivisor-fs`에서 `orbivisor-fs-1`로 바뀐다
- **THEN** 평상시에는 기존 마운트를 유지하고 유지보수 중이어도 이 노드에 끝나지 않은 Task가 있으면 미룬다
- **AND** 사용 중이 아니게 되면 `umount` 뒤 다음 처리에서 `orbivisor-fs-1@.files=/`로 연결한다

#### Scenario: 풀을 지웠거나 노드가 대상에서 빠졌다

- **WHEN** 더 이상 유지할 필요가 없는 풀의 마운트가 남아 있다
- **THEN** 이 노드의 `starting`·`running`·`stopping` VM의 디스크로 확인되면 해제를 미루고, 아니면 강제 옵션 없이 해제하고 빈 마운트 지점을 정리한다

### Requirement: CLI로 파일 시스템을 만들고 MDS를 추가하거나 제거한다

CLI는 `ceph fs`의 생성과 `ceph mds`의 추가·제거를 대응하는 API에 보내고 `--no-wait`가 없으면 최대 두 시간 동안 Task 결과를 기다려야 한다(SHALL).

#### Scenario: 복제 정책과 MDS 지정

- **WHEN** `ceph fs create nas --size 2 --device-class ssd --failure-domain rack --mds n1 --mds n2`를 실행한다
- **THEN** `name=nas`, `size=2`, `policy={"device_class":"ssd","failure_domain":"rack"}`, `mds=["n1","n2"]`를 보낸다
- **AND** `ceph fs create`만 실행하면 `{"name":"files"}`를 보낸다. 응답 Task의 복제 수가 2이면 stderr에 3개를 권하는 경고를 쓴다

#### Scenario: MDS 추가·제거

- **WHEN** `ceph mds add node2 --no-wait`를 실행한다
- **THEN** `{"node":"node2"}`를 보내고 Task id와 `task get`으로 확인하는 법을 출력한다
- **AND** `ceph mds remove node2 --force`는 이름을 다시 입력받은 뒤 `?force=true`로 제거한다. `--yes`로 이름 확인을 생략할 수 있으며 비대화식 입력에는 `--yes`가 필요하다

### Requirement: CLI는 Ceph 상태에 MDS와 이전 연결을 표시한다

CLI는 `ceph status`의 일반 출력에 파일 시스템 보고서가 있으면 MDS와 사용량을 한 줄로 보이고 기존 RBD 연결이 남은 VM이 있으면 별도로 경고해야 한다(SHALL).

#### Scenario: 활성과 대기 모두 없다

- **WHEN** `files`에 활성 이름이 없고 대기 목록이 비었다
- **THEN** `fs: files, no active metadata server, no standby` 뒤에 클라이언트 수와 사용량·여유 공간을 보인다

#### Scenario: 기존 RBD 연결이 남아 있다

- **WHEN** `GET /ceph`의 `wide_vms`가 `["b","a"]`이고 VM 목록에서 `b`의 이름 `web`만 찾았다
- **THEN** stderr에 `a, web` 순으로 표시하고 실시간 마이그레이션이나 전원을 껐다 켜는 방법을 알린다
- **AND** `-o json`은 `GET /ceph/status` 응답만 출력한다

### Requirement: 웹은 관리 풀의 등록 여부에 따라 파일 시스템 생성을 연다

웹의 `/ceph` 화면은 모든 노드가 `ceph-fs`를 알리면 관리자에게 MDS 추가를 보이고, 풀 목록을 읽었고 관리 CephFS 풀이 없으면 파일 시스템 생성도 보여야 한다(SHALL).

#### Scenario: 생성과 재시도

- **WHEN** `ready`인 Ceph에 MDS가 없고 파일 시스템 생성 화면을 연다
- **THEN** 미완료된 `ceph.fs`가 있으면 그 이름을, 없으면 `files`부터 중복되지 않는 이름을 제안하고 MDS 자동 선택 시 `mds`를 보내지 않는다. 수동 선택은 유지보수 중이 아닌 온라인 비위트니스 노드 id를 보낸다
- **AND** MDS 한 대를 고르면 경고한다. 기존 MDS가 있으면 선택란을 숨기고 `mds`를 생략한다

#### Scenario: 복제 정책과 MDS 추가

- **WHEN** 파일 시스템의 사본을 1개로 하거나 장애 영역을 `osd`로 고른다
- **THEN** 각각의 확인란을 선택해야 한다. 장치 종류와 장애 영역을 바꾸면 복제 수를 다시 계산하고 기본 정책은 전송하지 않는다
- **AND** 별도의 MDS 추가 화면은 위트니스와 이미 MDS를 맡은 노드를 제외하고 `POST /ceph/mds`에 선택한 노드 id를 보낸다

#### Scenario: 기존 풀과 옛 노드

- **WHEN** 관리 설정 경로를 쓰는 `cephfs` 풀이 이미 등록돼 있다
- **THEN** 파일 시스템 생성은 숨기고 MDS 추가는 유지한다. `ceph-fs`를 모르는 노드가 있으면 둘 다 숨긴다
- **AND** 관리 Ceph가 `ready`가 아니면 표시된 생성·추가 단추를 비활성화한다

### Requirement: 웹에서 파일 시스템과 MDS 상태를 보고 제거를 확인한다

웹은 Ceph 상태 보고서가 있고 파일 시스템 이름이나 등록된 MDS가 있으면 파일 시스템 칸을 보이며 관리자가 MDS를 제거할 때 노드 이름을 다시 입력받아야 한다(SHALL).

#### Scenario: MDS와 파일 시스템 상태

- **WHEN** 보고서에 활성 `node-a`, 대기 `node-b`가 있고 등록 목록에 `node-c`도 있다
- **THEN** 각 행은 활성·대기·응답 없음이다. 사용량과 여유 공간, 연결 수와 등록된 풀 링크를 함께 보인다
- **AND** 파일 시스템 상태가 `active(laggy)`이면 중지로 표시하고 대기가 없으면 경고한다. `wide_vms`는 VM 이름 또는 id를 정렬해 보여 준다

#### Scenario: 파일 시스템 보고서만 없다

- **WHEN** `ceph.fs`는 있지만 Ceph 보고서에 `fs`가 없다
- **THEN** MDS 상태는 알 수 없음이다. 관리 풀이 있으면 읽기 실패, 없으면 생성 미완료로 알린다

#### Scenario: 관리 파일 시스템에 등록된 MDS를 줄인다

- **WHEN** 관리자가 MDS 세 대 중 `node-c`를 선택하고 이름을 다시 입력한다
- **THEN** 웹은 `DELETE /ceph/mds/node-c?force=false`를 보내고 Task를 추적한다
- **AND** 파일 시스템을 완성했고 두 대이면 경고 뒤 `force=true`를 보내며 한 대이면 제거 동작을 비활성화한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 클러스터 관리자만 준비된 Ceph에 파일 시스템과 MDS를 구성한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ceph_fs.rs::create_fs` `crates/orbivisor-api/src/ceph_fs.rs::add_mds` `crates/orbivisor-api/src/ceph_fs.rs::remove_mds` `crates/orbivisor-api/src/ceph.rs::require_ready` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::needs_ceph_fs` | `crates/orbivisor-api/tests/ceph.rs::file_system_routes` `crates/orbivisor-types/src/task.rs::ceph_ops_are_tagged_by_kind` | 시험 |
| 파일 시스템과 MDS 변경은 mon·mgr 작업과 같은 자리를 쓴다 | `crates/orbivisor-api/src/ceph_fs.rs::create_fs` `crates/orbivisor-api/src/ceph.rs::create_exclusive` `crates/orbivisor-api/src/ceph.rs::check_busy` `crates/orbivisor-api/src/ceph.rs::pending_running` `crates/orbivisor-api/src/ceph.rs::create_ceph_pool` `crates/orbivisor-api/src/ceph_keys.rs::key_task_running` | `crates/orbivisor-api/tests/ceph.rs::file_system_routes` | 시험 |
| 관리 파일 시스템은 하나이며 같은 이름으로 등록을 마칠 수 있다 | `crates/orbivisor-api/src/ceph_fs.rs::made` `crates/orbivisor-api/src/ceph_fs.rs::create_fs` `crates/orbivisor-api/src/tasks/ceph/fs.rs::create_fs` `crates/orbivisor-api/src/ceph_fs.rs::managed_fs` `crates/orbivisor-api/src/shares.rs::check_spec` | `crates/orbivisor-api/tests/ceph.rs::the_last_mds_cannot_be_removed_while_the_file_system_exists` `crates/orbivisor-api/tests/ceph_tasks.rs::a_managed_shared_folder_is_a_subvolume` | 시험 |
| 파일 시스템 이름에서 두 Ceph 풀 이름을 만든다 | `crates/orbivisor-api/src/ceph_fs.rs::create_fs` `crates/orbivisor-driver/src/ceph/fs.rs::fs_pools` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-types/src/resource.rs::validate_name` `crates/orbivisor-api/src/ceph.rs::check_ceph_pool_free` `crates/orbivisor-types/src/storage.rs::valid_ceph_name` | `crates/orbivisor-api/tests/ceph.rs::file_system_routes` | 시험 |
| 사본을 놓을 자리에 맞는 복제 정책만 받는다 | `crates/orbivisor-api/src/ceph_fs.rs::create_fs` `crates/orbivisor-types/src/ceph.rs::CephPoolPolicy` `crates/orbivisor-api/src/ceph.rs::replica_size` `crates/orbivisor-api/src/ceph_pools.rs::places` `crates/orbivisor-api/src/ceph.rs::status_view` | `crates/orbivisor-api/tests/ceph.rs::file_system_routes` | 시험 |
| MDS 자동 선택은 기존 서버를 포함해 두 대를 목표로 한다 | `crates/orbivisor-api/src/ceph_fs.rs::mds_nodes` `crates/orbivisor-api/src/ceph.rs::daemon_node` `crates/orbivisor-api/src/scheduler.rs::free_memory_mib` | `crates/orbivisor-api/tests/ceph.rs::file_system_routes` `crates/orbivisor-api/tests/ceph.rs::an_unfinished_file_system_is_filled_or_given_up` | 시험 |
| MDS 추가는 노드별 유닛이 켜진 뒤 기록한다 | `crates/orbivisor-api/src/ceph_fs.rs::add_mds` `crates/orbivisor-api/src/ceph.rs::daemon_node` `crates/orbivisor-api/src/tasks/ceph/fs.rs::add_mds` `crates/orbivisor-api/src/tasks/ceph.rs::install` `crates/orbivisor-api/src/tasks/ceph.rs::open_firewall` `crates/orbivisor-driver/src/ceph/install.rs::FIREWALL_DAEMONS` `crates/orbivisor-driver/src/ceph/fs.rs::create_mds` `crates/orbivisor-types/src/ceph.rs::mds_name` | `crates/orbivisor-api/tests/ceph.rs::the_last_mds_cannot_be_removed_while_the_file_system_exists` `crates/orbivisor-api/tests/ceph_tasks.rs::adding_and_removing_an_mds` `crates/orbivisor-driver/src/ceph/fs.rs::creates_and_removes_an_mds` `crates/orbivisor-types/src/ceph.rs::file_system_keys_follow_the_client_generation` | 시험 |
| 파일 시스템에 필요한 마지막 MDS는 제거할 수 없다 | `crates/orbivisor-api/src/ceph_fs.rs::remove_mds` `crates/orbivisor-api/src/ceph_fs.rs::made` | `crates/orbivisor-api/tests/ceph.rs::the_last_mds_cannot_be_removed_while_the_file_system_exists` `crates/orbivisor-api/tests/ceph.rs::an_unfinished_file_system_is_filled_or_given_up` | 시험 |
| MDS를 멈추기 전에 Ceph의 허용 여부를 묻는다 | `crates/orbivisor-api/src/tasks/ceph/fs.rs::remove_mds` `crates/orbivisor-driver/src/ceph/fs.rs::remove_mds` `crates/orbivisor-driver/src/ceph/lifecycle.rs::retire_dir` `crates/orbivisor-api/src/tasks/ceph.rs::finished` `crates/orbivisor-api/src/tasks/ceph.rs::drop_admin_keyring` | `crates/orbivisor-api/tests/ceph_tasks.rs::adding_and_removing_an_mds` `crates/orbivisor-driver/src/ceph/fs.rs::creates_and_removes_an_mds` | 시험 |
| 파일 시스템 생성 Task는 한 mon에서 MDS 추가를 지휘한다 | `crates/orbivisor-api/src/ceph_fs.rs::create_fs` `crates/orbivisor-api/src/ceph.rs::pool_node` `crates/orbivisor-types/src/task.rs::CephFsCreate` `crates/orbivisor-api/src/tasks/ceph/fs.rs::create_fs` `crates/orbivisor-api/src/tasks/ceph.rs::run_on` | `crates/orbivisor-api/tests/ceph.rs::file_system_routes` `crates/orbivisor-types/src/task.rs::ceph_ops_are_tagged_by_kind` `crates/orbivisor-api/tests/ceph_tasks.rs::creating_a_file_system_registers_a_cephfs_pool` | 시험 |
| 기존 Ceph 풀과 파일 시스템의 용도를 확인한 뒤 이어서 만든다 | `crates/orbivisor-api/src/tasks/ceph/fs.rs::create_fs` `crates/orbivisor-driver/src/ceph/fs.rs::check_fs` `crates/orbivisor-driver/src/ceph/fs.rs::create_fs` `crates/orbivisor-driver/src/ceph/policy.rs::apply_replicated_rule` | `crates/orbivisor-driver/src/ceph/fs.rs::creating_a_file_system_resumes` `crates/orbivisor-driver/src/ceph/fs.rs::does_not_take_over_other_pools_or_file_systems` `crates/orbivisor-api/tests/ceph_tasks.rs::an_unfinished_file_system_keeps_its_name` `crates/orbivisor-api/tests/ceph_tasks.rs::a_file_system_is_not_made_when_the_rbd_key_cannot_be_narrowed` | 시험 |
| 파일 시스템의 풀을 만들기 전에 RBD 권한을 풀별로 좁힌다 | `crates/orbivisor-api/src/tasks/ceph/fs.rs::create_fs` `crates/orbivisor-api/src/tasks/ceph/fs.rs::narrow_rbd_keys` `crates/orbivisor-api/src/ceph.rs::managed_rbd_pools` `crates/orbivisor-api/src/ceph_fs.rs::rbd_entities` `crates/orbivisor-driver/src/ceph/fs.rs::rbd_caps` `crates/orbivisor-driver/src/ceph/fs.rs::narrow_rbd_clients` | `crates/orbivisor-driver/src/ceph/fs.rs::rbd_caps_name_every_pool_but_the_file_system_ones` `crates/orbivisor-driver/src/ceph/fs.rs::narrowing_changes_every_client_and_reports_a_failure` `crates/orbivisor-api/tests/ceph_tasks.rs::a_file_system_is_not_made_when_the_rbd_key_cannot_be_narrowed` | 시험 |
| 기존 RBD 연결을 쓰는 QEMU를 기록하기 전에 이동 완료를 기다린다 | `crates/orbivisor-api/src/tasks/ceph/fs.rs::wide_qemus` `crates/orbivisor-api/src/ceph_fs.rs::rbd_qemus` `crates/orbivisor-api/src/vms.rs::vm_uses_volume` `crates/orbivisor-types/src/ceph.rs::CephWideVm` `crates/orbivisor-driver/src/ceph/host.rs::CephOptions` | `crates/orbivisor-api/tests/ceph_tasks.rs::vms_that_move_while_the_key_is_narrowed_are_counted` `crates/orbivisor-api/tests/ceph_tasks.rs::creating_a_file_system_registers_a_cephfs_pool` `crates/orbivisor-types/src/ceph.rs::a_moved_or_restarted_vm_is_another_qemu` | 시험 |
| 두 복제 풀에 PG가 활성화된 뒤 파일 시스템을 만든다 | `crates/orbivisor-api/src/tasks/ceph/fs.rs::create_fs` `crates/orbivisor-driver/src/ceph/fs.rs::create_fs` `crates/orbivisor-driver/src/ceph/host.rs::fit_mgr_pool` `crates/orbivisor-driver/src/ceph/host.rs::wait_pool_active` `crates/orbivisor-driver/src/ceph/host.rs::set_pool_size` `crates/orbivisor-driver/src/ceph/policy.rs::apply_replicated_rule` `crates/orbivisor-driver/src/ceph/fs.rs::wait_mds` | `crates/orbivisor-driver/src/ceph/fs.rs::creates_a_file_system` `crates/orbivisor-driver/src/ceph/fs.rs::does_not_take_over_other_pools_or_file_systems` | 시험 |
| 마운트 전용 키를 Ceph에 넣은 뒤 공유 풀을 등록한다 | `crates/orbivisor-api/src/tasks/ceph/fs.rs::create_fs` `crates/orbivisor-api/src/ceph.rs::new_key_like` `crates/orbivisor-api/src/ceph_fs.rs::pool_spec` `crates/orbivisor-driver/src/ceph/fs.rs::import_fs_key` `crates/orbivisor-driver/src/ceph/keys.rs::import_key` | `crates/orbivisor-api/tests/ceph_tasks.rs::creating_a_file_system_registers_a_cephfs_pool` `crates/orbivisor-driver/src/ceph/fs.rs::the_mount_key_cannot_make_snapshots` | 시험 |
| 노드는 마운트 키를 RBD 키링과 분리한다 | `crates/orbivisor-api/src/ceph_agent.rs::sync` `crates/orbivisor-driver/src/ceph/host.rs::write_client` `crates/orbivisor-driver/src/ceph/host.rs::write_mount_secrets` `crates/orbivisor-types/src/ceph.rs::fs_keys` `crates/orbivisor-types/src/sealed.rs::fields` | `crates/orbivisor-api/tests/ceph_tasks.rs::rotating_the_client_key_also_rotates_the_mount_key` `crates/orbivisor-types/src/ceph.rs::file_system_keys_follow_the_client_generation` `crates/orbivisor-types/src/sealed.rs::every_secret_is_sealed_and_opens_again` | 시험 |
| 대표 mon이 풀 구성이 바뀔 때 RBD 권한을 다시 계산한다 | `crates/orbivisor-api/src/ceph_agent.rs::run` `crates/orbivisor-api/src/ceph_agent.rs::ceph_changed` `crates/orbivisor-api/src/ceph_agent.rs::represents` `crates/orbivisor-api/src/ceph_agent.rs::sync_fs` `crates/orbivisor-driver/src/ceph/fs.rs::rbd_client_caps` | `crates/orbivisor-api/tests/ceph_tasks.rs::the_agent_keeps_caps_and_the_file_system_state` | 시험 |
| MDS 부족과 이전 연결의 해소를 Ceph 상태에 반영한다 | `crates/orbivisor-api/src/ceph_agent.rs::sync_fs` `crates/orbivisor-api/src/ceph_fs.rs::still_wide` `crates/orbivisor-types/src/ceph.rs::CephWideVm` `crates/orbivisor-driver/src/ceph/json.rs::parse_fs_trouble` | `crates/orbivisor-api/tests/ceph_tasks.rs::the_agent_keeps_caps_and_the_file_system_state` `crates/orbivisor-driver/src/ceph/json.rs::fs_dump_tells_missing_metadata_servers` `crates/orbivisor-types/src/ceph.rs::a_moved_or_restarted_vm_is_another_qemu` | 시험 |
| Ceph 구성과 현재 파일 시스템 보고서를 구분한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ceph.rs::get_ceph` `crates/orbivisor-api/src/ceph.rs::local_report` `crates/orbivisor-types/src/ceph.rs::CephView` `crates/orbivisor-driver/src/ceph/json.rs::parse_fs_status` | `crates/orbivisor-api/tests/ceph.rs::the_status_includes_the_file_system` `crates/orbivisor-api/tests/ceph.rs::the_last_mds_cannot_be_removed_while_the_file_system_exists` `crates/orbivisor-driver/src/ceph/json.rs::reads_a_file_system_status` `crates/orbivisor-types/src/ceph.rs::ceph_status_without_fs_is_unchanged` | 시험 |
| Linux 노드는 풀 id별로 CephFS를 커널에 마운트한다 | `crates/orbivisord/src/pools.rs::step` `crates/orbivisor-driver/src/mounts.rs::cephfs_mount_args` `crates/orbivisor-driver/src/mounts.rs::cephfs_secret_file` `crates/orbivisor-driver/src/storage/rbd.rs::DEFAULT_USER` | `crates/orbivisor-driver/src/mounts.rs::builds_cephfs_mount_arguments_without_the_key` `crates/orbivisord/src/pools.rs::cephfs_pools_are_mounted_checked_and_unmounted` `crates/orbivisord/src/pools.rs::nfs_is_not_mounted_where_unsupported` | 시험 |
| 노드는 마운트와 쓰기를 확인해 풀의 준비 상태를 알린다 | `crates/orbivisord/src/pools.rs::tick` `crates/orbivisord/src/pools.rs::step` `crates/orbivisord/src/pools.rs::check_all` `crates/orbivisord/src/pools.rs::check` `crates/orbivisord/src/pools.rs::next_backoff` `crates/orbivisor-driver/src/mounts.rs::cephfs_fsid` `crates/orbivisor-driver/src/mounts.rs::cephfs_mount_error` | `crates/orbivisord/src/pools.rs::cephfs_pools_are_mounted_checked_and_unmounted` `crates/orbivisord/src/pools.rs::mount_backoff_doubles_up_to_five_minutes` `crates/orbivisor-driver/src/mounts.rs::finds_cephfs_mounts_and_their_cluster` `crates/orbivisor-driver/src/mounts.rs::explains_cephfs_mount_errors` | 시험 |
| 마운트 사용자가 바뀌면 유지보수 때 다시 연결한다 | `crates/orbivisord/src/pools.rs::tick` `crates/orbivisord/src/pools.rs::unmount_unused` `crates/orbivisord/src/pools.rs::busy_pool_dirs` `crates/orbivisor-driver/src/mounts.rs::cephfs_user` | `crates/orbivisord/src/pools.rs::cephfs_is_mounted_again_with_the_new_key_in_maintenance` `crates/orbivisord/src/pools.rs::cephfs_pools_are_mounted_checked_and_unmounted` | 시험 |
| CLI로 파일 시스템을 만들고 MDS를 추가하거나 제거한다 | `crates/orbivisorctl/src/ceph.rs::CephFsCmd` `crates/orbivisorctl/src/ceph.rs::MdsCmd` `crates/orbivisorctl/src/ceph.rs::ceph` `crates/orbivisorctl/src/ceph.rs::fs_body` `crates/orbivisorctl/src/ceph.rs::daemon_remove` `crates/orbivisorctl/src/ceph.rs::confirm` `crates/orbivisorctl/src/ceph.rs::wait` `crates/orbivisorctl/src/client.rs::CEPH_WAIT` | `crates/orbivisorctl/src/ceph.rs::file_system_body_has_only_what_was_given` `crates/orbivisorctl/src/ceph.rs::removal_needs_the_exact_name` | 시험 |
| CLI는 Ceph 상태에 MDS와 이전 연결을 표시한다 | `crates/orbivisorctl/src/ceph.rs::ceph` `crates/orbivisorctl/src/ceph.rs::fs_line` `crates/orbivisorctl/src/ceph.rs::wide_warning` | `crates/orbivisorctl/src/ceph.rs::file_system_line_shows_missing_metadata_servers` `crates/orbivisorctl/src/ceph.rs::names_the_vms_with_the_old_permissions` | 시험 |
| 웹은 관리 풀의 등록 여부에 따라 파일 시스템 생성을 연다 | `web/src/ceph/CephStatusView.tsx::CephStatusView` `web/src/ceph/ceph.ts::isManagedPool` `web/src/storage/san.ts::clusterHas` `web/src/ceph/create/quick.tsx::FsCard` `web/src/ceph/create/quick.tsx::copiesProblem` `web/src/ceph/create/quick.tsx::MonCard` | `web/src/ceph/CephPage.test.tsx` `web/src/ceph/create/quick.test.tsx` | 시험 |
| 웹에서 파일 시스템과 MDS 상태를 보고 제거를 확인한다 | `web/src/ceph/CephStatusView.tsx::CephStatusView` `web/src/ceph/fs.tsx::FsSection` `web/src/ceph/fs.tsx::WideVms` `web/src/ceph/ceph.ts::mdsName` `web/src/ceph/lifecycle.tsx::DaemonActions` | `web/src/ceph/CephPage.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 공유 폴더의 관리형 파일 시스템 판별 조건을 반영했다. 관리형 하위 볼륨은 모의 명령으로 확인한다. 이름이 다를 때의 처리는 코드 근거다.

- **계보**
  - `docs/superpowers/specs/2026-12-30-plan194-cephfs-shares-design.md` 2·6·7절은 관리 CephFS와 MDS, 풀별 RBD 권한, 커널 마운트와 실험 범위를 설명한다.
  - `docs/superpowers/plans/2026-12-30-plan194-cephfs-1.md`의 작업 1~6과 `docs/guide/storage.md`의 CephFS 절을 구현과 대조했다.
  - `docs/superpowers/plans/2026-12-30-plan194-shares-2.md`의 VM 공유 폴더·virtiofs 연결·할당량·폴더 스냅샷은 `shared-folders`에 반영했다. 이 스펙은 호스트가 마운트하는 공유 파일 풀까지 다룬다.
- **문서와 코드의 차이** (`D-1471`~`D-1476`)
  - 안내서 CephFS 절은 “MDS가 둘 이상이어야 한다”고 적었다. `crates/orbivisor-api/src/ceph_fs.rs::mds_nodes`는 기존 서버와 추가 대상을 합쳐 한 대여도 허용한다. 한 대만 고르면 웹에서 경고한다.
  - 설계 2.1절·6절의 `--mds node1,node2`와 `ceph fs status`에 대응하는 CLI는 `--mds node1 --mds node2`와 `ceph status`다. `crates/orbivisorctl/src/ceph.rs::CephFsCmd`에는 생성만 있다.
  - 안내서의 “Task 하나”는 요청의 응답 기준이다. 설계 2.1절은 노드마다 MDS Task를 먼저 만든다고 적었지만 `crates/orbivisor-api/src/tasks/ceph/fs.rs::create_fs`는 생성 Task 안에서 로컬 MDS를 직접 추가하고 원격 노드에만 하위 Task를 만든다.
  - 설계 2.1절은 메타데이터 풀의 `bulk`를 끈다고 적었다. `crates/orbivisor-driver/src/ceph/fs.rs::create_fs`는 데이터 풀의 `bulk`만 켜며 메타데이터 풀에는 이 설정을 쓰지 않는다.
  - 설계 2.3절은 `rgw`·`mgr` 용도의 풀을 제외한다고 적었다. `crates/orbivisor-driver/src/ceph/fs.rs::rbd_caps`는 관리 RBD로 등록한 풀에는 두 용도의 예외를 둔다. `cephfs` 용도와 만들 파일 시스템의 두 풀은 항상 제외한다.
  - 1부 작업 3은 MDS 키 삭제 뒤 디렉터리를 지운다고 적었다. `crates/orbivisor-driver/src/ceph/fs.rs::remove_mds`는 디렉터리를 다른 이름으로 보존한 뒤 키를 지운다.
- **시험이 없는 시나리오** (근거가 `시험`인 규칙 중 아래 세부 조건은 코드로 확인)
  - 권한과 동시 실행은 제거 시 기능 누락, 관리 Ceph 없음·부트스트랩 중, 자리 유예와 역방향 충돌, `client_next`가 남은 요청이다.
  - 생성 요청은 같은 이름 재등록과 등록 충돌, 58자 경계·UUID, 장치 종류와 장애 영역별 자리 계산, 사본 하나 확인, 지난 상태 거절이다.
  - MDS는 자동 선택 정렬·유지보수 제외, 중복·명시한 유지보수 노드·오프라인 처리, 자동 보충 없이 한 대로 진행, 추가 감사 설명, 방화벽 처리와 기존 키링 재사용, 제거 시 디렉터리의 새 이름과 `force` 이후의 중지 확인이다.
  - 생성 Task는 대표 mon 선정, 감사 설명의 정책 부분, 원격 하위 Task 실패·시간 초과, 등록한 `rgw`·`mgr` 풀, 이동하는 볼륨·떼는 중인 디스크, 기본 대기 시간, 기본 정책에서의 CRUSH 규칙 생략, 사본 하나 설정과 등록 충돌 시점이다.
  - 키와 상태는 비밀 파일의 모드, 대표 교체와 재검사 주기, 덤프 실패 시 앞 값 유지, 보고서 일부만 읽지 못한 경우, 조회 시 이전 연결 거르기와 빈 목록 생략이다.
  - 마운트는 기본 시간 한도와 사용자의 기본값, 해제 시 VM의 단계별 판정과 대상 노드 제외다.
  - CLI는 옵션 반복·HTTP 전송·결과 대기와 표준 오류 출력 시점, JSON 분기다. 웹은 MDS 추가 요청, 사본 하나·OSD 확인, 보고서만 없는 등록 풀과 두 대 중 하나를 제거할 때 보내는 `force=true`다.
- **다루지 않는 것**
  - 관리 Ceph 부트스트랩과 상태 캐시 — `ceph-setup`, RBD 풀 정책과 CRUSH 계층 — `ceph-pools`
  - 유지보수·차례 재시작 — `ceph-lifecycle`, 세대 교체와 옛 키 폐기 — `ceph-keys`, 노드 제거 후 MDS 기록 정리 — `cluster-membership`
  - 바깥 CephFS의 등록·풀 사용 범위 — `storage-pools`, 파일 볼륨 형식과 생성 — `volumes`, MDS 부족의 경보 조건과 지속 시간 — `alert-rules`
- **남은 의문**
  - [Q-2027 모의 재현](../../reviews/419a61f6/reproduction.md#q-2027). 미완료 상태에서 웹과 API가 마지막 MDS를 다르게 취급한다. `web/src/ceph/fs.tsx::FsSection`은 `ceph.fs`에 이름만 있으면 등록 대수를 `web/src/ceph/lifecycle.tsx::DaemonActions`에 넘겨 한 대의 제거를 막는다. `crates/orbivisor-api/src/ceph_fs.rs::made`는 키까지 있어야 완성으로 본다. `crates/orbivisor-api/tests/ceph.rs::an_unfinished_file_system_is_filled_or_given_up`은 이름만 남았을 때 마지막 MDS 제거 요청을 202로 받는다고 단언한다.
  - [Q-2026 모의 재현](../../reviews/419a61f6/reproduction.md#q-2026). `web/src/ceph/create/quick.tsx::FsCard`는 `web/src/lib/validName.ts::validName`으로 63자까지 받는다. `crates/orbivisor-api/src/ceph.rs::check_ceph_pool_free`는 접미사를 붙인 뒤 길이를 확인하므로 59~63자의 소문자 이름은 전송 후 거절된다. `crates/orbivisor-api/tests/ceph.rs::file_system_routes`는 60자 요청의 400을 확인한다.
  - 이 대조는 코드와 시험 본문 기준이다. 실제 노드 사이의 하위 Task, MDS 장애 인계, 커널 연결 복구와 키 교체 중 I/O는 직접 재현하지 않았다.
