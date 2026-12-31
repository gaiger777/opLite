# shared-folders

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 storage · 계보 계획 194, 195 · 안내서 `docs/guide/storage.md#vm-공유-폴더계획-194-기능-shared-folders`

## Purpose

관리자는 CephFS나 NFS 풀에 공유 폴더를 만들고 여러 VM에 같은 파일을 제공한다. 사용자는 각 VM에서 태그로 폴더를 마운트한다. 관리 CephFS에서는 폴더마다 용량을 제한하고 스냅샷을 남길 수 있다.

## Requirements

### Requirement: 공유 폴더의 내부 경로를 숨긴다

API는 `GET /shares`와 `GET /shares/{key}` 및 `shared-folder`의 watch 사건에서 `status.path`를 빼야 한다(SHALL).

#### Scenario: 볼 수 있는 폴더가 둘이다

- **WHEN** 사용자가 목록을 읽고 그중 한 폴더를 이름이나 id로 읽는다
- **THEN** 목록은 `revision`과 이름순 `items`를, 단건은 해당 객체를 200으로 준다. 보이지 않는 객체는 목록에서 빠지고 단건은 404다

#### Scenario: 관리 CephFS가 경로를 돌려줬다

- **WHEN** 관리자가 `docs`를 조회하고 `used_bytes`가 42로 바뀐 사건을 받는다
- **THEN** 경로는 저장된 상태에만 남는다. 사건에는 `used_bytes`가 있지만 `path`는 없다

### Requirement: 공유 폴더를 만들 때 폴더와 풀 양쪽의 권한을 본다

API는 `POST /shares`에 모든 노드의 `shared-folders` 지원과 새 객체를 둘 자리 및 풀 양쪽의 `storage.allocate`를 요구해야 한다(SHALL).

#### Scenario: 기능을 알리지 않은 노드가 있다

- **WHEN** 관리자가 NFS 풀 `nas`에 `docs`를 만든다
- **THEN** 409 `cluster_upgrading`이다. 공유 폴더 Task 다섯 종류도 생성 시 같은 기능을 확인한다

#### Scenario: 풀을 읽을 수만 있다

- **WHEN** 공간에 할당할 수 있지만 풀에는 읽기 권한만 있는 사용자가 생성을 요청한다
- **THEN** 403 `forbidden`이다. 기존 공유 폴더의 편집·삭제와 스냅샷 생성·삭제는 그 객체의 `storage.allocate`를 확인한다

### Requirement: 용량과 일정은 관리 CephFS에서만 받는다

API는 CephFS와 NFS 풀만 받고 `quota_bytes`나 `snapshots`를 지정하면 관리 CephFS인지와 값의 범위를 검사해야 한다(SHALL).

#### Scenario: 외부 풀과 관리 풀을 가린다

- **WHEN** CephFS의 `path`가 없고 `user`가 `orbivisor-fs` 또는 그 뒤에 `-`와 1 이상인 u32 세대 번호를 앞자리 0 없이 붙인 꼴이다
- **THEN** 관리 Ceph의 `status.fs`가 이 풀의 파일 시스템 이름과 같으면 관리 풀이다. `orbivisor-fs-0`과 `orbivisor-fs-01`은 관리 사용자로 보지 않는다
- **AND** 외부 CephFS와 NFS에서 제한이나 일정을 지정하거나 디렉터리 풀을 쓰면 400 `invalid_share`다

#### Scenario: 경곗값을 지정한다

- **WHEN** 관리 풀에서 1048576바이트, `every_hours=168`, `keep=99`로 만든다
- **THEN** 허용한다. 1 MiB 미만이거나 주기가 1~168시간, 보존 수가 1~99개를 벗어나면 400 `invalid_share`다
- **AND** 디스크 상한이 있는 공간에서 제한 없이 만들면 409 `share_limit_required`다

### Requirement: 풀에 맞춰 작업 노드를 고른다

API는 관리 풀의 작업에는 온라인 mon 가운데 id가 가장 작은 노드를, 그 밖의 풀에는 그 풀을 쓸 수 있는 온라인 노드를 골라야 한다(SHALL).

#### Scenario: 관리 풀에서 mon이 모두 오프라인이다

- **WHEN** 폴더나 스냅샷을 만들려고 한다
- **THEN** 409 `node_offline`이다

#### Scenario: 외부 풀을 막 등록했다

- **WHEN** 요청을 받은 노드가 해당 풀을 쓸 수 없다
- **THEN** 쓸 수 있는 온라인 노드 중 최소 id를 고른다. 요청을 받은 노드가 풀을 쓸 수 있을 때는 그 노드를 앞세운다
- **AND** 생성 때 `pool_unavailable`이고 온라인 노드의 첫 확인이 남았으면 100 ms 간격으로 최대 10초 기다린다. 끝내 쓸 곳이 없으면 409다

### Requirement: 폴더를 실제로 만든 뒤에 준비 완료로 바꾼다

API는 `name`·`spec`·레이블로 준비 전 객체를 저장하고 202와 `share-create` Task를 돌려주며 실행기는 저장소 작업을 마치면 `ready=true`로 바꿔야 한다(SHALL).

#### Scenario: Task를 등록하지 못한다

- **WHEN** 객체를 만든 직후 Task 생성에 실패한다
- **THEN** 객체 삭제를 시도하고 원래 오류를 돌려준다

#### Scenario: Task를 등록했지만 쓰기 확인에 실패한다

- **WHEN** 사용자가 `GET /shares/docs`를 부른다
- **THEN** `ready=false`와 `error`가 있다. 붙이려 하면 409 `share_not_ready`다
- **AND** 쓰기 문제를 고치고 빈 객체 `{}`로 PATCH하면 다시 `share-create`를 받는다. 성공하면 오류가 사라진다

### Requirement: 관리 폴더 하나에 Ceph 서브볼륨 하나를 둔다

실행기는 `orbivisor` 그룹에 폴더 id를 이름으로 쓰는 서브볼륨을 만들고 크기 제한을 맞춘 뒤 경로와 사용량을 기록해야 한다(SHALL).

#### Scenario: 1 GiB를 지정한다

- **WHEN** `files`에 관리 공유 폴더를 만든다
- **THEN** 그룹 생성 후 uid·gid 2000000000, 모드 `0755`, 크기 1073741824로 서브볼륨을 만든다
- **AND** `info`에서 경로와 `bytes_used`를 읽고 `resize`로 크기를 다시 맞춘다. 제한이 없으면 `inf`다

### Requirement: 외부 풀에서는 소유자 권한으로 쓰기를 확인한다

스토리지 드라이버는 외부 CephFS와 NFS의 `shares/<id>`에 소유자가 임시 디렉터리를 만들고 지울 수 있는지 확인해야 한다(SHALL).

#### Scenario: 처음 만들거나 같은 요청을 반복한다

- **WHEN** 드라이버가 디렉터리를 연다
- **THEN** 새 상위 디렉터리는 `0711`로 두고 하위 디렉터리의 소유자와 `0755` 모드를 맞춘다. 다시 만들어도 안의 파일은 남고 디렉터리 자리에 심은 링크는 거절한다

#### Scenario: 서버가 root의 소유자 변경을 거절한다

- **WHEN** 권한 오류로 정상 생성이 막힌다
- **THEN** 빈 하위 디렉터리 제거를 시도하고 상위 모드를 `1777`로 바꿔 소유자로 다시 만든다
- **AND** 소유자로 `.orbivisor-probe`를 만들고 지우지 못하면 빈 폴더 제거를 시도하고 오류를 낸다

### Requirement: 같은 폴더의 미완료 작업을 확인한다

API는 수정·삭제·스냅샷 작업을 시작하기 전에 같은 id의 미완료 공유 폴더 Task를 발견하면 409 `share_busy`로 거절하되, 스냅샷은 해당 동작에 필요한 준비 상태, 중복 또는 누락, 개수 제한을 먼저 검사해야 한다(SHALL).

#### Scenario: 작업이 진행 중이다

- **WHEN** `docs`의 크기를 조정하는 동안 같은 폴더 삭제를 요청한다
- **THEN** 요청은 거절된다. 실행 노드에서는 대상 id별로 공유 폴더 작업을 줄 세운다
- **AND** `share-delete`는 실행기의 공통 시간 제한을 받지 않는다. 나머지 네 종류에는 공통 제한이 적용된다

### Requirement: 제한과 일정을 각각 바꾸거나 해제한다

API는 `PATCH /shares/{key}`로 크기 제한과 일정만 바꾸고 준비된 폴더에는 202와 `share-update` Task를 돌려줘야 한다(SHALL).

#### Scenario: 일정은 그대로 두고 크기 제한만 푼다

- **WHEN** 디스크 상한이 없는 곳에서 `{"quota_bytes":null}`을 보낸다
- **THEN** `snapshots`는 그대로이고 관리 풀에서 `resize`에 `inf`를 준다. `snapshots:null`은 일정만 끄고 이미 만든 스냅샷을 남긴다

#### Scenario: 읽은 뒤 상태가 바뀌었다

- **WHEN** 사용자가 지난 `If-Match`를 보낸다
- **THEN** 412 `revision_mismatch`로 거절한다. 생략하면 처리기가 읽은 리비전으로 스펙을 저장한 뒤 Task를 만든다

### Requirement: VM이 쓰는 공유 폴더를 지우지 않는다

API와 상태 머신은 VM의 `spec.shares` 또는 `status.hardware.shares`에 이름이 남아 있으면 해당 공유 폴더의 삭제 시작을 막아야 한다(SHALL).

#### Scenario: VM에 붙어 있다

- **WHEN** `DELETE /shares/{key}`를 요청한다
- **THEN** 409 `share_in_use`다. 볼 수 있는 VM 하나의 이름을 알리고 모두 숨겨져 있으면 `a VM`으로만 알린다

#### Scenario: 연결과 삭제가 겹친다

- **WHEN** 한쪽이 새 VM에 `docs`를 넣고 다른 쪽이 그 폴더를 삭제 상태로 바꾼다
- **THEN** 먼저 연결되면 삭제 표시가 거절된다. 먼저 `deleting=true`가 되면 새 연결은 409 `share_gone`이다
- **AND** 스펙에서 떼었더라도 실행 중인 하드웨어에 그 폴더가 남아 있으면 지우지 못한다

### Requirement: 저장소 내용을 지운 뒤 객체를 없앤다

API는 처음 삭제할 때 확인한 리비전으로 삭제 표시를 남기고 202와 `share-delete`를 주며 실행기는 저장소 정리 뒤 공유 폴더 객체를 지워야 한다(SHALL).

#### Scenario: 실제 스냅샷이 기록보다 많다

- **WHEN** 상태에는 `before`만 있지만 Ceph에는 `lost`도 있다
- **THEN** 실제 목록에서 두 이름을 읽어 스냅샷을 모두 지운 뒤 서브볼륨과 객체를 지우고 고아 grant를 정리한다. 이후 조회는 404다

#### Scenario: 외부 폴더에 다른 폴더를 가리키는 링크가 있다

- **WHEN** 외부 풀의 폴더를 삭제한다
- **THEN** 하위 파일과 링크는 지우고 링크가 가리키는 다른 폴더는 남긴다. root로 지우지 못하면 소유자로 다시 시도한다

#### Scenario: 삭제를 다시 요청한다

- **WHEN** 처음 Task 등록에 실패하거나 등록 후 저장소 작업에 실패한다
- **THEN** 처음 등록이 실패하면 새 삭제 표시를 되돌리려 한다. 실행 중 실패한 경우 삭제 표시가 남아도 재요청할 수 있다
- **AND** 풀이 아예 없으면 요청 노드가 객체를 정리한다. 객체도 없으면 삭제 Task는 성공으로 끝난다

### Requirement: 관리 폴더의 스냅샷을 이름으로 만들고 지운다

API는 준비가 끝나고 삭제 중이 아닌 관리 폴더의 스냅샷 요청을 202와 `share-snapshot-create` 또는 `share-snapshot-delete` Task로 받아야 한다(SHALL).

#### Scenario: 손으로 만든다

- **WHEN** `POST /shares/{key}/snapshots`에 `{"name":"before"}`를 보낸다
- **THEN** 성공한 Task는 이름과 생성 시각을 기록한다. 수동분은 `scheduled`가 거짓이고 응답에서 생략된다
- **AND** 같은 이름을 다시 쓰면 409 `share_snapshot_exists`, `../x` 같은 잘못된 이름이나 NFS 풀은 400이다

#### Scenario: 하나만 지운다

- **WHEN** `DELETE /shares/{key}/snapshots/{name}`을 부른다
- **THEN** 상태에 없는 이름이면 404다. 있으면 Task가 Ceph에서 지운 뒤 상태 목록에서 뺀다
- **AND** 스냅샷 작업 실패는 `snapshot failed: `로 시작하는 오류로 남긴다. 스냅샷 성공은 다른 종류의 오류를 지우지 않는다

### Requirement: 일정이 새 스냅샷을 만들 자리까지 예약한다

API는 수동 생성이나 일정 수정 때 수동분과 설정된 자동 보존 수에 자동 생성용 한 자리까지 더해 100을 넘기면 409 `too_many_share_snapshots`로 거절해야 한다(SHALL).

#### Scenario: 열 개를 남기는 일정이다

- **WHEN** 수동 스냅샷이 89개인 폴더에 `keep=10`을 지정한다
- **THEN** 89+10+1이 100이므로 된다. 수동분을 하나 더 만들면 거절한다. 일정이 없을 때 수동분 계산에는 추가 한 자리가 들지 않는다

### Requirement: 리더가 마지막 자동 생성 시각을 기준으로 일정을 실행한다

리더는 읽기 장벽을 통과하고 복구 보류가 아닐 때 준비된 폴더 중 삭제 중이 아닌 것에 대해 마지막 자동 생성 이후의 시간을 확인해야 한다(SHALL).

#### Scenario: 두 시간 간격이고 수동 스냅샷도 있다

- **WHEN** 마지막 자동 생성 후 7200000 ms가 지났다
- **THEN** 그 사이 수동 생성과 관계없이 실행할 때다. 자동분이 하나도 없으면 첫 검사부터 대상이다

#### Scenario: 작업 시작을 시도했다

- **WHEN** 60초 주기 검사에서 대상 폴더를 찾았다
- **THEN** UTC `auto-YYYYMMDD-HHMMSS` 이름과 `scheduled=true`로 요청한다. 시도 시각부터 600초 미만에는 같은 폴더를 다시 시도하지 않는다
- **AND** 리더가 아닌 노드는 시도 시각 기록을 비운다

### Requirement: 자동으로 만든 것 중 보존 수를 넘는 분량만 정리한다

실행기는 자동 스냅샷을 기록한 뒤 현재 일정의 `keep`만큼 최신 자동분을 남기고 초과분만 제거해야 한다(SHALL).

#### Scenario: 보존 수가 하나다

- **WHEN** `by-hand`, `auto-1`, `auto-2` 순서로 만들어 마지막 작업이 끝난다
- **THEN** `by-hand`와 `auto-2`가 남는다. 일정이 꺼져 있으면 정리 대상은 없다

### Requirement: CephFS의 사용량은 풀마다 한 노드가 갱신한다

각 노드는 첫 회부터 다섯 회마다 준비된 CephFS 공유 폴더 중 삭제 중이 아닌 것을 살피고 해당 풀을 쓸 수 있는 온라인 노드 중 최소 id인 경우만 사용량을 읽어야 한다(SHALL).

#### Scenario: 이전 측정값이 있다

- **WHEN** Linux 노드가 폴더에서 `ceph.dir.rbytes`를 읽는다
- **THEN** 새 값이 다를 때만 `used_bytes`를 바꾼다. 읽기 실패나 값 없음은 이전 값을 유지한다. NFS는 건너뛴다

### Requirement: 한 VM 안에서는 공유 폴더 이름과 태그가 각각 고유하다

API는 한 VM에 `shares`를 네 개까지 허용하고 같은 이름이나 태그의 중복, 잘못된 태그와 소유자 번호를 거절해야 한다(SHALL).

#### Scenario: 태그와 소유자를 지정한다

- **WHEN** 서로 다른 폴더 두 개에 `docs`와 `b-2`를 지정한다
- **THEN** 각 태그는 영문 소문자·숫자·하이픈 1~36자다. `Docs`, 밑줄, 37자, 두 번째 `docs`는 허용하지 않는다
- **AND** `owner`의 uid와 gid는 각각 0~65535다. `read_only`는 기본 거짓이다

#### Scenario: 이미 붙인 이름이다

- **WHEN** 이미 `docs`를 쓰는 VM에 다른 태그로 같은 폴더를 추가한다
- **THEN** 중복으로 거절한다. 다른 VM에서는 같은 폴더를 쓸 수 있다

### Requirement: 새 연결과 변경된 연결은 공유 폴더의 사용 권한을 요구한다

API는 VM에 공유 폴더를 새로 붙이거나 연결 설정을 바꾸면 해당 폴더의 `share.use`와 토큰 울타리, 준비 상태를 확인해야 한다(SHALL).

#### Scenario: 이름과 권한을 확인한다

- **WHEN** VM을 만들 수 있는 사용자가 `shares`에 `docs`를 넣는다
- **THEN** 보이지 않거나 없으면 동일하게 400이다. 보이지만 사용 권한이 없으면 403 `forbidden`, 울타리 밖이면 403 `fence_violation`이다
- **AND** 준비 전은 409 `share_not_ready`, 삭제 중은 409 `share_gone`이다. 복제본에 같은 폴더를 붙여도 `share.use`가 필요하다

#### Scenario: 태그나 읽기 전용 설정만 바꾼다

- **WHEN** 기존 VM의 연결 항목에서 `read_only`를 참으로 바꾼다
- **THEN** 이전 항목과 달라져 다시 검사한다. 그대로 두는 항목과 제거하는 항목은 새 연결 검사를 건너뛴다. 결과 목록이 비지 않으면 공통 기능은 여전히 확인한다
- **AND** 목록을 바꾸면 감사 설명에 `vm.shares docs:ro`처럼 이름과 읽기 전용 여부를 남기고 모두 떼면 `vm.shares none`을 쓴다

### Requirement: 호환되지 않는 VM 설정에 연결을 허용하지 않는다

VM 설정 검사는 강화 VM·기밀 VM·FT VM·컨테이너에서 공유 폴더를 충돌 항목으로 판정해야 한다(SHALL).

#### Scenario: 스펙과 실제 연결이 다르다

- **WHEN** `docs`가 든 VM 스펙으로 네 가지 구성을 각각 검사한다
- **THEN** 충돌 목록에 `shares`가 들어간다. FT를 켤 때는 스펙에서 뺐더라도 실행 기록에 남아 있으면 409 `ft_conflict`다

#### Scenario: 메모리를 저장한다

- **WHEN** 다른 충돌 없이 실행 중인 VM에 `docs`를 연결한 채 메모리까지 담는 스냅샷을 요청한다
- **THEN** 409 `share_state_not_savable`이다

### Requirement: 켜진 VM의 연결 변경은 다음 시작까지 기다린다

노드는 VM 시작 시 스펙의 폴더를 연결하고 실행 중 변경은 `shares`의 재시작 대기로 표시하며 마이그레이션 수신 시 기록된 실행 구성을 우선해야 한다(SHALL).

#### Scenario: 끄기 전에 노드를 옮긴다

- **WHEN** 스펙에서 `docs`를 떼었지만 `status.hardware.shares`에는 남았다
- **THEN** 수신 노드에서도 `docs`를 연결한다. 상태에 하드웨어 기록이 없으면 스펙을 쓴다
- **AND** 이미 도는 VM에 다시 연결할 때는 사라진 공유 폴더를 건너뛴다. 새로 시작할 때는 찾지 못하면 실패한다

#### Scenario: 다른 클러스터로 옮긴다

- **WHEN** 실행 구성이나 스펙에 `docs`가 있는 VM을 다른 클러스터로 보내려 한다
- **THEN** `fleet-migrate`와 `fleet-move` 모두 409 `share_attached`다

### Requirement: Linux 노드는 virtiofsd와 사용자 번호 범위를 확인한다

Linux 노드는 등록 전과 이후 주기 검사에서 `virtiofsd`가 1.13 이상이고 전용 사용자의 uid와 gid 범위가 맞는지 확인해 `shares.ready`와 실패 사유를 알려야 한다(SHALL).

#### Scenario: 패키지 설치 시 계정 준비

- **WHEN** Debian 또는 RPM 설치 후 스크립트가 공유 계정을 준비한다
- **THEN** `orbivisor-share` 계정이 없으면 생성을 시도한다. 하위 사용자·그룹 번호 파일마다 `orbivisor-share:2000000000:65536` 줄이 없을 때만 더한다
- **AND** 계정을 만들거나 줄을 추가하지 못하면 경고한다. 실제 사용 가능 여부는 노드가 따로 검사한다

#### Scenario: 데몬을 설치하거나 번호를 바꿨다

- **WHEN** 검사기가 처음으로, 이후 12회차마다 `/usr/libexec/virtiofsd --version`과 `/etc/subuid`·`/etc/subgid`를 확인한다
- **THEN** 1.12는 거절한다. 두 파일 모두 `orbivisor-share`에 시작 번호 2000000000부터 최소 65536개를 할당해야 한다
- **AND** 스케줄러는 스펙이나 실행 구성에 공유 폴더가 있으면 이 준비 보고가 없거나 거짓인 노드와 확인된 해당 풀을 쓸 수 없는 노드를 제외한다

### Requirement: 관리 폴더 마운트는 마지막 사용자가 끝날 때까지 유지한다

노드는 경로가 기록된 CephFS 공유 폴더를 `<mount_root>/shares/<id>`에 따로 마운트하고 그 노드에서 쓰거나 옮겨 받는 VM이 남아 있으면 해제 대상에서 빼야 한다(SHALL).

#### Scenario: 같은 폴더를 두 VM이 쓴다

- **WHEN** 첫 VM을 시작한 뒤 두 번째 VM을 시작한다
- **THEN** 이미 붙은 CephFS는 재사용한다. 경로가 없는 외부 폴더는 풀 마운트 아래 `shares/<id>`를 사용한다
- **AND** 별도 마운트와 시작 중 디렉터리 확인은 각각 30초가 한도다. 디렉터리 자체가 링크이면 거절한다

#### Scenario: 첫 VM을 끈다

- **WHEN** 나머지 VM이 이 노드에서 시작·실행·정지 중이거나 이 노드가 받을 대상이다
- **THEN** 스펙과 실행 기록을 모두 보고 공유 폴더와 풀의 마운트를 보존한다. 별도 마운트 해제와 서비스 시작은 같은 잠금을 쓴다

### Requirement: VM의 공유 폴더마다 독립된 서비스를 띄운다

드라이버는 각 폴더를 `orbivisor-share` 사용자의 `opl-fs-<VM id>-<순번>` 유닛 안에 `/mnt`로 연결하고 이름공간과 소유자 매핑을 설정해야 한다(SHALL).

#### Scenario: 읽기 전용으로 붙인다

- **WHEN** `read_only=true`로 서비스를 시작한다
- **THEN** `BindReadOnlyPaths`와 `--readonly`를 같이 쓴다. 쓰기 허용은 `BindPaths`다
- **AND** 전용 네트워크와 `AF_UNIX`만 허용하는 설정을 쓰고 메모리는 512M, 작업 수는 64로 제한한다. 보조 CPU가 지정되면 그 집합에 고정한다

#### Scenario: 소유자를 하나로 보인다

- **WHEN** `owner`를 생략하거나 `1000:100`으로 지정한다
- **THEN** 기본 uid·gid 매핑은 게스트 0~65535를 호스트 2000000000부터로 옮긴다. 단일 소유자 지정 시 쓰기는 이름공간의 0으로 모으고 게스트에는 지정한 번호를 보인다
- **AND** NFS만 생략 시 `0:0`을 단일 소유자로 쓴다. 마이그레이션은 `--migration-mode=find-paths`와 `--migration-on-error=guest-error`로 설정한다

### Requirement: QEMU는 연결된 소켓과 공유 메모리로 장치를 연다

드라이버는 공유 폴더마다 미리 연결한 소켓 하나를 QEMU에 전달하고 공유 가능 메모리와 `vhost-user-fs-pci` 장치를 설정해야 한다(SHALL).

#### Scenario: 소켓 연결을 기다린다

- **WHEN** 남아 있던 같은 유닛을 끝내고 새 유닛을 시작했다
- **THEN** VM의 소켓 레이블을 적용해 `/run/<유닛>/s` 연결을 50 ms 간격으로 최대 5초 시도한다. 시간 초과 시 저널 마지막 세 줄을 조회하고 유닛을 중지한 뒤 시작 실패를 알린다

#### Scenario: 폴더 두 개를 건넨다

- **WHEN** 스펙 순서로 `data`와 `docs`를 전달한다
- **THEN** 소켓이 두 개가 아니면 `ShareFds` 오류다. 두 개면 `fs0`·`fs1`에 각각 태그와 `queue-size=1024`를 붙이고 memfd에 `share=on`을 쓴다
- **AND** 실행 중 유닛 디렉터리가 사라지면 그 순번의 태그를 `status.failed_shares`에 넣는다

### Requirement: 선언형 적용에서 풀 참조는 고정한다

선언형 처리기는 `SharedFolder` 문서의 풀을 이름으로 참조하고 스펙에서 크기 제한과 일정만 제자리 변경 대상으로 받아야 한다(SHALL).

#### Scenario: 같은 문서를 다시 적용한다

- **WHEN** `POST /apply`로 `nas`에 `docs`를 만든 뒤 같은 문서로 미리 확인한다
- **THEN** `unchanged=1`이다. 풀을 바꾸면 `blocked=1`이다. `GET /manifests?kinds=SharedFolder`로 원래 풀이 든 문서를 읽을 수 있다
- **AND** 같은 계획에 풀이 있으면 사전 풀 검사를 건너뛰며 생성·수정·삭제 시 각 API 처리기가 만든 Task id를 적용기에 돌려준다

#### Scenario: 스토리지 폴더 경로와 이전 형식의 id를 읽는다

- **WHEN** `metadata.folder`에 `/team`을 넣어 `SharedFolder`를 적용하고 다시 내보낸다
- **THEN** 저장된 `spec.folder`는 폴더 id다. 내보낸 문서는 `metadata.folder`에 `/team`을 넣고 그 id를 싣지 않는다
- **AND** 0.1.61까지 내보냈던 문서처럼 경로 없이 `spec.folder`에 같은 id만 적어도 나머지가 같으면 `unchanged`다

### Requirement: CLI는 폴더 변경 Task를 기다린다

CLI의 `share`와 `share snapshot`은 목록·단건 조회 결과를 출력하고 변경 명령에서는 받은 Task의 결과를 기다려야 한다(SHALL).

#### Scenario: 폴더와 스냅샷을 확인한다

- **WHEN** `share list`, `share get`, `share snapshot list`를 실행한다
- **THEN** 목록 표는 이름·풀·사용량·제한·스냅샷 수·상태를 보인다. 단건은 JSON이고 스냅샷 표의 생성 주체는 `user`나 `schedule`이다

#### Scenario: 폴더와 일정을 관리한다

- **WHEN** `share create`에 `--pool`과 필요에 따라 `--folder`, `--quota`, `--snapshot-every`·`--snapshot-keep` 쌍을 준다
- **THEN** 생성 후 `share set`에서 `--no-quota`와 `--no-snapshots`로 각각 해제할 수 있다. 변경값이 없으면 요청하지 않는다
- **AND** `share snapshot create`와 `share snapshot delete`는 폴더와 스냅샷 이름을 받는다. 폴더 자체의 `share delete`는 `--yes`가 없으면 요청하지 않는다

### Requirement: CLI는 VM의 폴더를 이름으로 추가하고 뺀다

CLI는 `vm share`에서 VM 스펙의 목록을 조회하고 폴더 이름을 기준으로 추가·제거해야 한다(SHALL).

#### Scenario: 태그를 생략한다

- **WHEN** `vm share add`로 `logs`에 `--read-only --owner 1000:100`을 준다
- **THEN** 태그는 `logs`이고 uid는 1000, gid는 100이다. `--tag`로 바꿀 수 있다. `vm share list` 표는 실패한 태그에 `failed`를 표시한다
- **AND** `vm share remove`는 이름을 찾아 목록에서 빼고 VM 스펙을 저장한다. 이름이 없으면 실패한다

### Requirement: 웹은 풀과 권한에 따라 폴더 관리 동작을 보인다

웹 `/shares`는 사용할 수 있는 기능과 권한에 맞춰 생성·편집·스냅샷·삭제 동작을 제공하고 목록을 5초마다 갱신해야 한다(SHALL).

#### Scenario: 폴더를 만든다

- **WHEN** 기능 미지원으로 판정되지 않았고 `storage.allocate`가 있는 사용자가 생성 창을 연다
- **THEN** CephFS와 NFS 중 관리 풀을 먼저 고른다. 일정 기본은 24시간 간격, 7개다. 5 GiB는 5368709120바이트로 보낸다. NFS에는 제한과 일정을 보내지 않는다

#### Scenario: 기존 폴더를 관리한다

- **WHEN** 할당 권한으로 삭제 중이 아닌 관리 폴더를 편집한다
- **THEN** 비운 제한과 끈 일정은 `null`로 보낸다. 편집과 폴더 삭제에는 `If-Match`를 넣는다. 스냅샷은 최신순이다
- **AND** 사용 VM이 보이면 삭제를 막고, 삭제할 때는 폴더 이름을 다시 입력받는다

### Requirement: 웹은 VM의 설정과 실행 중인 연결을 구분한다

웹은 VM 설정과 실제 연결을 비교해 변경 대기와 실패를 표시하고 게스트 운영체제에 맞는 마운트 명령을 제공해야 한다(SHALL).

#### Scenario: 연결을 추가한다

- **WHEN** 기능 지원이 확인되고 VM의 `vm.config`와 어딘가의 `share.use`가 있다
- **THEN** 네 개를 채우면 추가를 막는다. 후보는 준비됐고 삭제 중이 아니며 아직 스펙에 없고 사용 권한이 있는 폴더다. 다른 사용 VM도 알린다
- **AND** 기본 태그는 이름에서 최대 33자를 취해 겹치면 `-2`부터 붙인다. NFS는 단일 소유자로 설정한다. VM 저장에는 `If-Match`를 보낸다

#### Scenario: 현재 연결과 비교한다

- **WHEN** 실행 목록이 있으면 이름·태그·읽기 전용·소유자 번호를 비교한다
- **THEN** 일치하면 `attached` 또는 실패 태그의 `failed`, 다르면 `pending`이다. 실행 목록에만 남은 이름은 `detaching`, 실행 목록 자체가 없으면 `off`다

#### Scenario: 마운트 방법을 연다

- **WHEN** `docs`의 명령을 확인한다
- **THEN** Linux는 `mount -t virtiofs`와 `/etc/fstab`의 `nofail` 줄을 보인다. 읽기 전용이면 `ro`도 넣는다. Windows는 `virtiofs.exe`에 `-t docs -m Z:`를 준다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 공유 폴더의 내부 경로를 숨긴다 | `crates/orbivisor-api/src/shares.rs::list_shares` `crates/orbivisor-api/src/shares.rs::get_share` `crates/orbivisor-api/src/shares.rs::view` `crates/orbivisor-api/src/watch.rs::redact` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/share.rs::redact_status_json` | `crates/orbivisor-api/tests/shares.rs::watch_hides_the_path` `crates/orbivisor-api/tests/ceph_tasks.rs::a_managed_shared_folder_is_a_subvolume` | 시험 |
| 공유 폴더를 만들 때 폴더와 풀 양쪽의 권한을 본다 | `crates/orbivisor-api/src/shares.rs::create_share` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::is_share` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/shares.rs::an_old_node_keeps_shared_folders_off` `crates/orbivisor-api/tests/shares.rs::attaching_needs_share_use` | 시험 |
| 용량과 일정은 관리 CephFS에서만 받는다 | `crates/orbivisor-api/src/shares.rs::check_spec` `crates/orbivisor-api/src/shares.rs::check_limit` `crates/orbivisor-api/src/ceph_fs.rs::managed_fs` `crates/orbivisor-types/src/ceph.rs::is_fs_client_id` `crates/orbivisor-types/src/ceph.rs::fs_client_id` `crates/orbivisor-types/src/share.rs::validate` | `crates/orbivisor-types/src/share.rs::limits_and_snapshots_need_a_managed_file_system` `crates/orbivisor-api/tests/shares.rs::an_nfs_share_is_a_folder_without_limits` `crates/orbivisor-api/tests/shares.rs::a_folder_with_a_disk_quota_needs_limited_shares` | 시험 |
| 풀에 맞춰 작업 노드를 고른다 | `crates/orbivisor-api/src/shares.rs::task_node` `crates/orbivisor-api/src/shares.rs::create_share` `crates/orbivisor-api/src/shares.rs::start_snapshot` `crates/orbivisor-api/src/ceph.rs::pool_node` `crates/orbivisor-api/src/volumes.rs::pool_node` `crates/orbivisor-api/src/volumes.rs::usable_node` `crates/orbivisor-api/src/volumes.rs::once_pool_checked` `crates/orbivisor-api/src/volumes.rs::wait_checked` | — | 코드 |
| 폴더를 실제로 만든 뒤에 준비 완료로 바꾼다 | `crates/orbivisor-api/src/shares.rs::create_share` `crates/orbivisor-api/src/shares.rs::patch_share` `crates/orbivisor-api/src/shares.rs::check_ready` `crates/orbivisor-api/src/shares.rs::update_status` `crates/orbivisor-api/src/tasks/share.rs::perform` `crates/orbivisor-api/src/tasks/share.rs::run` `crates/orbivisor-api/src/tasks/share.rs::ready` `crates/orbivisor-types/src/share.rs::ShareStatus` | `crates/orbivisor-api/tests/shares.rs::a_failed_share_says_why_and_can_be_tried_again` `crates/orbivisor-api/tests/shares.rs::an_nfs_share_is_a_folder_without_limits` | 시험 |
| 관리 폴더 하나에 Ceph 서브볼륨 하나를 둔다 | `crates/orbivisor-api/src/tasks/share.rs::run` `crates/orbivisor-api/src/tasks/share.rs::resize` `crates/orbivisor-driver/src/ceph/subvolume.rs::create_subvolume` `crates/orbivisor-driver/src/ceph/subvolume.rs::subvolume_info` `crates/orbivisor-driver/src/ceph/subvolume.rs::resize_subvolume` | `crates/orbivisor-api/tests/ceph_tasks.rs::a_managed_shared_folder_is_a_subvolume` `crates/orbivisor-driver/src/ceph/subvolume.rs::a_folder_is_a_subvolume_owned_by_the_guest_root` `crates/orbivisor-driver/src/ceph/subvolume.rs::limits_and_snapshots_change_by_name` | 시험 |
| 외부 풀에서는 소유자 권한으로 쓰기를 확인한다 | `crates/orbivisor-driver/src/storage.rs::create_share` `crates/orbivisor-driver/src/storage/share_dir.rs::make` `crates/orbivisor-driver/src/storage/share_dir.rs::make_as_root` `crates/orbivisor-driver/src/storage/share_dir.rs::create` | `crates/orbivisor-driver/src/storage/share_dir.rs::a_folder_is_made_once_and_kept_when_made_again` `crates/orbivisor-driver/src/storage/share_dir.rs::a_server_that_refuses_root_gets_the_folder_from_its_owner` `crates/orbivisor-driver/src/storage/share_dir.rs::a_link_planted_in_the_pool_is_refused` `crates/orbivisor-driver/src/storage/share_dir.rs::a_folder_nobody_can_write_is_refused_and_removed` | 시험 |
| 같은 폴더의 미완료 작업을 확인한다 | `crates/orbivisor-api/src/shares.rs::check_idle` `crates/orbivisor-api/src/shares.rs::patch_share` `crates/orbivisor-api/src/shares.rs::delete_share` `crates/orbivisor-api/src/shares.rs::start_snapshot` `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-types/src/task.rs::is_share` | — | 코드 |
| 제한과 일정을 각각 바꾸거나 해제한다 | `crates/orbivisor-api/src/shares.rs::patch_share` `crates/orbivisor-api/src/shares.rs::SharePatch` `crates/orbivisor-api/src/tasks/share.rs::run` `crates/orbivisor-api/src/tasks/share.rs::resize` `crates/orbivisor-api/src/error.rs::ApiError::from` | `crates/orbivisor-api/tests/ceph_tasks.rs::a_managed_shared_folder_is_a_subvolume` | 시험 |
| VM이 쓰는 공유 폴더를 지우지 않는다 | `crates/orbivisor-api/src/shares.rs::delete_share` `crates/orbivisor-api/src/shares.rs::refuse_used` `crates/orbivisor-types/src/share.rs::in_use` `crates/orbivisor-cluster/src/shares.rs::check_attach` `crates/orbivisor-cluster/src/shares.rs::check_status` | `crates/orbivisor-api/tests/shares.rs::a_share_in_use_stays` `crates/orbivisor-cluster/src/shares.rs::deleting_and_attaching_never_both_succeed` | 시험 |
| 저장소 내용을 지운 뒤 객체를 없앤다 | `crates/orbivisor-api/src/shares.rs::delete_share` `crates/orbivisor-api/src/tasks/share.rs::run` `crates/orbivisor-api/src/tasks/share.rs::delete` `crates/orbivisor-api/src/tasks/share.rs::forget` `crates/orbivisor-driver/src/storage/share_dir.rs::remove` `crates/orbivisor-driver/src/ceph/subvolume.rs::subvolume_snapshots` `crates/orbivisor-driver/src/ceph/subvolume.rs::remove_subvolume` | `crates/orbivisor-api/tests/ceph_tasks.rs::a_managed_shared_folder_is_a_subvolume` `crates/orbivisor-api/tests/shares.rs::an_nfs_share_is_a_folder_without_limits` `crates/orbivisor-driver/src/storage/share_dir.rs::removing_empties_the_folder_but_not_what_its_links_point_at` | 시험 |
| 관리 폴더의 스냅샷을 이름으로 만들고 지운다 | `crates/orbivisor-api/src/shares.rs::create_share_snapshot` `crates/orbivisor-api/src/shares.rs::delete_share_snapshot` `crates/orbivisor-api/src/shares.rs::start_snapshot` `crates/orbivisor-api/src/tasks/share.rs::snapshot` `crates/orbivisor-api/src/tasks/share.rs::remove_snapshot` `crates/orbivisor-api/src/tasks/share.rs::perform` `crates/orbivisor-types/src/share.rs::ShareSnapshot` | `crates/orbivisor-api/tests/ceph_tasks.rs::a_managed_shared_folder_is_a_subvolume` `crates/orbivisor-api/tests/shares.rs::an_nfs_share_is_a_folder_without_limits` | 시험 |
| 일정이 새 스냅샷을 만들 자리까지 예약한다 | `crates/orbivisor-api/src/shares.rs::check_room` `crates/orbivisor-api/src/shares.rs::by_hand` `crates/orbivisor-api/src/shares.rs::patch_share` `crates/orbivisor-api/src/shares.rs::create_share_snapshot` `crates/orbivisor-types/src/share.rs::MAX_SNAPSHOTS` | `crates/orbivisor-api/src/shares.rs::the_schedule_needs_room_for_one_more_than_it_keeps` | 시험 |
| 리더가 마지막 자동 생성 시각을 기준으로 일정을 실행한다 | `crates/orbivisor-api/src/share_keeper.rs::run` `crates/orbivisor-api/src/share_keeper.rs::due` `crates/orbivisor-api/src/share_keeper.rs::snapshots` `crates/orbivisor-api/src/share_keeper.rs::auto_name` `crates/orbivisor-api/src/share_keeper.rs::SHARE_KEEPER_INTERVAL` `crates/orbivisord/src/member.rs::start_inner` | `crates/orbivisor-api/src/share_keeper.rs::a_schedule_counts_from_the_last_snapshot_it_took` `crates/orbivisor-api/src/share_keeper.rs::scheduled_names_are_valid_snapshot_names` | 시험 |
| 자동으로 만든 것 중 보존 수를 넘는 분량만 정리한다 | `crates/orbivisor-api/src/tasks/share.rs::snapshot` `crates/orbivisor-api/src/tasks/share.rs::trim` `crates/orbivisor-api/src/tasks/share.rs::surplus` `crates/orbivisor-api/src/tasks/share.rs::remove_snapshot` | `crates/orbivisor-api/src/tasks/share.rs::only_old_scheduled_snapshots_are_surplus` `crates/orbivisor-api/tests/ceph_tasks.rs::a_scheduled_snapshot_replaces_the_oldest_one_it_took` | 시험 |
| CephFS의 사용량은 풀마다 한 노드가 갱신한다 | `crates/orbivisor-api/src/share_keeper.rs::run` `crates/orbivisor-api/src/share_keeper.rs::usage` `crates/orbivisor-api/src/share_keeper.rs::place` `crates/orbivisor-api/src/volumes.rs::usable_node` `crates/orbivisor-driver/src/storage.rs::share_used` `crates/orbivisor-driver/src/storage/share_dir.rs::used` | — | 코드 |
| 한 VM 안에서는 공유 폴더 이름과 태그가 각각 고유하다 | `crates/orbivisor-types/src/share.rs::validate` `crates/orbivisor-types/src/share.rs::VmShare` `crates/orbivisor-types/src/vm.rs::validate` | `crates/orbivisor-types/src/share.rs::tags_are_short_and_do_not_repeat` `crates/orbivisor-types/src/share.rs::a_plain_share_writes_only_its_pool` `crates/orbivisor-types/src/vm.rs::a_vm_without_shares_is_unchanged` | 시험 |
| 새 연결과 변경된 연결은 공유 폴더의 사용 권한을 요구한다 | `crates/orbivisor-api/src/shares.rs::check_vm` `crates/orbivisor-api/src/shares.rs::note` `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-api/src/vms.rs::attachment_problems` `crates/orbivisor-api/src/vms.rs::create_vm` `crates/orbivisor-api/src/vms.rs::update_vm` | `crates/orbivisor-api/tests/shares.rs::attaching_needs_share_use` `crates/orbivisor-api/tests/shares.rs::a_fenced_token_attaches_only_folders_inside_its_fence` `crates/orbivisor-api/tests/shares.rs::copies_need_share_use_and_the_vm_stays_in_its_cluster` `crates/orbivisor-api/tests/shares.rs::a_share_in_use_stays` | 시험 |
| 호환되지 않는 VM 설정에 연결을 허용하지 않는다 | `crates/orbivisor-types/src/vm.rs::hardened_missing` `crates/orbivisor-types/src/vm.rs::confidential_conflicts` `crates/orbivisor-types/src/ft.rs::ft_conflicts` `crates/orbivisor-types/src/container.rs::container_conflicts` `crates/orbivisor-api/src/ft_api.rs::check_conflicts` `crates/orbivisor-api/src/snapshots.rs::state_not_savable` | `crates/orbivisor-types/src/vm.rs::a_vm_without_shares_is_unchanged` | 시험 |
| 켜진 VM의 연결 변경은 다음 시작까지 기다린다 | `crates/orbivisor-types/src/hotplug.rs::changes` `crates/orbivisor-types/src/hotplug.rs::hardware_changed` `crates/orbivisor-types/src/hotplug.rs::share_summary` `crates/orbivisor-reconciler/src/resolve.rs::resolve` `crates/orbivisor-reconciler/src/resolve.rs::share` `crates/orbivisor-api/src/shares.rs::refuse` `crates/orbivisor-api/src/fleet_move.rs::check_source_vm` `crates/orbivisor-api/src/fleet_move.rs::fleet_migrate_vm` | — | 코드 |
| Linux 노드는 virtiofsd와 사용자 번호 범위를 확인한다 | `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisord/src/checks.rs::ShareWatch` `crates/orbivisord/src/checks.rs::SHARES_EVERY` `crates/orbivisord/src/bootstrap.rs::record_node` `crates/orbivisor-driver/src/virtiofs.rs::supported` `crates/orbivisor-driver/src/virtiofs.rs::check_version` `crates/orbivisor-driver/src/virtiofs.rs::check_ids` `crates/orbivisor-api/src/scheduler.rs::no_shares` `packaging/rpm/post` `packaging/deb/postinst` `packaging/rpm/orbivisor.spec` `packaging/deb/control.in` | `crates/orbivisor-driver/src/virtiofs.rs::an_old_virtiofsd_is_refused_with_its_version` `crates/orbivisor-driver/src/virtiofs.rs::the_share_user_needs_its_ids` `crates/orbivisor-api/src/scheduler.rs::shared_folders_need_a_node_that_can_serve_them` `packaging/tests/maint-test.sh` | 시험 |
| 관리 폴더 마운트는 마지막 사용자가 끝날 때까지 유지한다 | `crates/orbivisor-reconciler/src/resolve.rs::share` `crates/orbivisor-driver/src/virtiofs.rs::start` `crates/orbivisor-driver/src/virtiofs.rs::mount` `crates/orbivisor-driver/src/virtiofs.rs::check_dir` `crates/orbivisor-driver/src/virtiofs.rs::hold_mounts` `crates/orbivisord/src/pools.rs::busy_pool_dirs` `crates/orbivisord/src/pools.rs::unmount_unused` | `crates/orbivisor-driver/src/virtiofs.rs::a_link_in_the_place_of_the_folder_is_refused` `crates/orbivisord/src/pools.rs::a_shared_folder_stays_mounted_until_its_last_vm_ends` | 시험 |
| VM의 공유 폴더마다 독립된 서비스를 띄운다 | `crates/orbivisor-driver/src/virtiofs.rs::unit_args` `crates/orbivisor-driver/src/virtiofs.rs::daemon_args` `crates/orbivisor-reconciler/src/resolve.rs::share` | `crates/orbivisor-driver/src/virtiofs.rs::the_unit_sees_one_folder_and_no_network` `crates/orbivisor-driver/src/virtiofs.rs::guest_ids_stay_inside_the_ids_of_the_share_user` `crates/orbivisor-driver/src/virtiofs.rs::read_only_and_one_owner_are_kept_by_the_daemon` | 시험 |
| QEMU는 연결된 소켓과 공유 메모리로 장치를 연다 | `crates/orbivisor-driver/src/virtiofs.rs::start` `crates/orbivisor-driver/src/virtiofs.rs::last_words` `crates/orbivisor-driver/src/virtiofs.rs::stopped` `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-driver/src/qemu.rs::stopped_shares` `crates/orbivisor-qemu/src/cmdline.rs::build` `crates/orbivisor-qemu/src/cmdline.rs::numa_args` `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-types/src/runtime.rs::VmRuntimeSpec` | `crates/orbivisor-qemu/src/cmdline.rs::shared_folders_need_shared_memory_and_come_last` `crates/orbivisor-driver/tests/qemu_shares.rs::a_shared_folder_reaches_an_selinux_separated_vm` | 시험 |
| 선언형 적용에서 풀 참조는 고정한다 | `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::ShareAdapter` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::updatable` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::refs` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::precheck` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::create` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::update` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::delete` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::tree` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::to_store` `crates/orbivisor-api/src/declarative/kinds/mod.rs::manifest_of` | `crates/orbivisor-api/tests/shares.rs::shared_folders_are_declared` | 시험 |
| CLI는 폴더 변경 Task를 기다린다 | `crates/orbivisorctl/src/share.rs::ShareCmd` `crates/orbivisorctl/src/share.rs::ShareSnapshotCmd` `crates/orbivisorctl/src/share.rs::LimitArgs` `crates/orbivisorctl/src/share.rs::share` `crates/orbivisorctl/src/share.rs::snapshot` | `crates/orbivisorctl/src/share.rs::lists_shared_folders_and_their_snapshots` `crates/orbivisorctl/src/share.rs::deleting_files_needs_yes_and_a_change_needs_a_value` | 시험 |
| CLI는 VM의 폴더를 이름으로 추가하고 뺀다 | `crates/orbivisorctl/src/share.rs::VmShareCmd` `crates/orbivisorctl/src/share.rs::parse_owner` `crates/orbivisorctl/src/share.rs::vm_share` | `crates/orbivisorctl/src/share.rs::adds_and_removes_by_name` `crates/orbivisorctl/src/share.rs::an_owner_is_two_numbers` | 시험 |
| 웹은 풀과 권한에 따라 폴더 관리 동작을 보인다 | `web/src/shares/SharesPage.tsx::SharesPage` `web/src/shares/SharesPage.tsx::ShareSheet` `web/src/shares/SharesPage.tsx::SnapshotsSheet` `web/src/shares/shares.ts::useShares` `web/src/shares/shares.ts::sharePools` `web/src/shares/shares.ts::managedFs` `web/src/shares/shares.ts::shareLimits` `web/src/shares/shares.ts::usersOf` | `web/src/shares/shares.test.tsx` | 시험 |
| 웹은 VM의 설정과 실행 중인 연결을 구분한다 | `web/src/shares/VmSharesSection.tsx::VmSharesSection` `web/src/shares/VmSharesSection.tsx::AttachSheet` `web/src/shares/shares.ts::tagFor` `web/src/shares/shares.ts::attachErrors` `web/src/shares/shares.ts::vmShareRows` `web/src/shares/shares.ts::mountCommand` `web/src/shares/shares.ts::fstabLine` | `web/src/shares/shares.test.tsx` | 시험 (실기 미확인) |

## 확인 메모

- **8c7a58b3 대조** — 공유 폴더를 내보내고 다시 적용할 때의 폴더 경로와 관리 CephFS 마운트 사용자의 세대 표기를 대조했다.

- **계보**
  - `docs/superpowers/specs/2026-12-30-plan194-cephfs-shares-design.md` 3~7절과 `docs/guide/storage.md`의 VM 공유 폴더 절을 현재 코드와 대조했다.
- **문서와 코드의 차이**
  - 설계 3.1절은 내용이 있는 폴더의 이름을 다시 입력한다고 설명한다. `web/src/shares/SharesPage.tsx::SharesPage`는 내용 유무를 확인하지 않고 이름을 요구한다. `crates/orbivisorctl/src/share.rs::share`는 `--yes`로 확인한다.
- **시험이 없는 시나리오**
  - 세대 번호의 0과 앞자리 0을 거르는 동작은 코드로 확인했다.
  - 조회 권한별 목록·정렬, 생성의 두 권한과 모든 Task의 기능 검사, Task 등록 실패 되돌리기, 지난 리비전, 삭제 재시도, 숨겨진 VM 이름은 코드 대조다.
  - 스냅샷 개별 삭제와 오류 보존, 리더의 검사·재시도 주기, 복구 보류, 권한을 다시 확인하는 변경의 범위와 감사 문구도 코드 대조다.
  - 노드 검사 주기, 마운트 잠금과 시간 한도, NFS 기본 소유자, 소켓 연결 실패 처리, 실행 디렉터리 소멸 감지, 선언형 사전 검사, CLI의 일정 옵션과 실제 대기, 웹의 재조회 간격과 편집 조건은 코드에서 확인했다.
- **다루지 않는 것**
  - CephFS 구성 — `ceph-fs`. 풀 삭제의 `pool_in_use` — `storage-pools`. 공간별 디스크 합산 — `folder-quotas`. 권한의 상속과 위임 — `effective-permissions`, `permissions`.
  - VM 재시작 대기 — `vm-hotplug`. 메모리 스냅샷의 `share_state_not_savable` — `vm-snapshots`. 백업 복원 시 연결 제외 — `backup-restore`. 복제 — `templates-clones`. 노드 사이 이동 절차 — `live-migration`.
  - `share_nearly_full`과 `share_failed` 판정 — `alert-rules`. Task 수명 — `tasks`. 선언형 적용 순서 — `declarative-apply`.
- **남은 의문**
  - 결함 의심(Q-2032, 모의 재현). `crates/orbivisor-api/src/shares.rs::check_room`은 이미 남은 자동분을 세지 않는다. 자동 99개에서 보존 수를 1로 줄이고 수동 1개를 더하면 `crates/orbivisor-api/src/tasks/share.rs::snapshot`이 다음 자동 생성 시 전체 100개 상한에서 멈춰 `trim`에 이르지 못한다.
  - 결함 의심(Q-2036, 화면 모의 재현). `web/src/shares/SharesPage.tsx::ShareSheet`가 기존 제한을 GiB 소수점 세 자리로 바꾸고 `web/src/shares/shares.ts::shareLimits`가 다시 바이트로 보낸다. 1 MiB로 시작하면 일정만 편집해도 1048576바이트가 1073742바이트로 달라질 수 있다.
  - 의문(`Q-2037`). `web/src/shares/shares.ts::managedFs`는 경로와 사용자 이름을 보지만 `crates/orbivisor-api/src/ceph_fs.rs::managed_fs`는 파일 시스템 이름과 `crates/orbivisor-types/src/ceph.rs::is_fs_client_id`의 표준 세대 표기까지 확인한다. 웹은 `orbivisor-fs-0` 또는 `orbivisor-fs-01`도 받는다. 외부 CephFS가 같은 사용자 이름을 쓰면 웹에서 보이는 기능을 서버가 거절할 수 있다.
  - 안내서는 Windows 게스트의 마운트 명령을 실기 미확인으로 표시한다. 이 검토에서는 실제 스토리지·게스트·노드 간 마이그레이션을 실행하지 않았다.
