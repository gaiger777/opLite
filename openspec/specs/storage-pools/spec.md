# storage-pools

> 기준 main `439f0bb0` (2026-12-31) · 도메인 storage · 계보 계획 2, 15, 16, 17, 18, 21, 116, 181, 192, 194 · 안내서 `docs/guide/storage.md#스토리지-풀과-nfs`

## Purpose

스토리지 풀은 VM 디스크를 두는 곳이다. 관리자가 디렉터리·NFS·LVM-thin·ZFS·Ceph RBD·CephFS·공유 LVM을 풀로 등록하면 노드마다 그 풀을
쓸 수 있는지와 남은 공간을 스스로 확인해 알리고, 배치와 볼륨 작업과 VM 켜기가 그 상태를 따른다. 운영자는 API·CLI·웹으로 풀을 만들고
바꾸고 지우며, 풀이 차오르면 경보로 안다.

## Requirements

### Requirement: 백엔드 값은 만들 때 검사한다

API는 `POST /storage-pools`의 백엔드(`dir`·`nfs`·`lvm-thin`·`zfs`·`rbd`·`cephfs`·`lvm-shared`) 값이나 `nodes`가 규칙에 맞지 않으면 풀을 만들지
않고 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 상대 경로 디렉터리

- **WHEN** 관리자가 `{"kind": "dir", "path": "pool"}`로 풀을 만든다
- **THEN** 400 `invalid_request`다

#### Scenario: NFS 서버와 내보내기

- **WHEN** 서버를 `nas:2049`로, 또는 내보내기를 `srv/vm`으로 적는다
- **THEN** 400 `invalid_request`다(서버에 `:`를 쓸 수 있는 것은 괄호 없는 IPv6 주소뿐이고 내보내기는 `/`로 시작한다)

#### Scenario: LVM과 ZFS 이름

- **WHEN** VG를 `-vg`로, thin pool을 `a/b`로, 데이터셋을 `tank/-opl`이나 `tank/opl@s`로 적는다
- **THEN** 모두 400 `invalid_request`다
- **AND** LVM 이름은 1~127자이고, 데이터셋은 영문자로 시작하는 177자 이하다

#### Scenario: Ceph 이름과 conf

- **WHEN** Ceph 풀을 `-rbd`로, 네임스페이스를 `a/b`로, 사용자를 `client.admin`으로, conf를 `/etc/ceph/a,b.conf`로 적는다
- **THEN** 모두 400 `invalid_request`다(이름은 1~63자, 사용자는 `client.` 없이 적는다)

#### Scenario: CephFS를 모르는 노드가 있다

- **WHEN** 노드 하나가 `ceph-fs`를 알리지 않을 때 `{"kind":"cephfs","fs":"files"}`를 백엔드로 보낸다
- **THEN** 409 `cluster_upgrading`이고 풀은 생기지 않는다

#### Scenario: 외부 CephFS의 이름과 경로

- **GIVEN** 모든 노드가 `ceph-fs`를 알린다
- **WHEN** `fs`나 `user`가 1~63자의 영숫자·`_`·`.`·`-` 범위를 벗어나거나 `-`로 시작하거나, `user`에 `client.`를 붙인다
- **THEN** 400 `invalid_request`다
- **AND** `path`는 절대 경로이고 `..` 경로 요소·쉼표·제어 문자가 없어야 한다. `/a/..b`와 `/a/b c`는 허용한다
- **AND** `conf`는 절대 경로이고 쉼표·콜론·등호·제어 문자가 없어야 한다

#### Scenario: 없는 노드

- **WHEN** `nodes`에 클러스터에 없는 노드 id를 넣는다
- **THEN** 400 `invalid_request`이고 메시지는 `node <id> not found`다

#### Scenario: 모르는 칸

- **WHEN** `spec`에 정해지지 않은 칸 `"shard": true`를 넣는다
- **THEN** 400 `invalid_request`다

### Requirement: 공유 여부는 백엔드가 정한다

API는 NFS·CephFS·RBD·공유 LVM 풀을 늘 공유로, LVM-thin·ZFS 풀을 늘 노드 로컬로 만들고, 이와 어긋나는 `shared`를 적은 요청은 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: shared를 적지 않은 NFS 풀

- **WHEN** `shared` 없이 NFS 풀을 만든다
- **THEN** 201이고 `spec.shared`는 `true`다

#### Scenario: 백업을 담는 CephFS 풀

- **GIVEN** 모든 노드가 `ceph-fs`를 알린다
- **WHEN** `fs`가 `files`, `path`가 `/vms`인 풀에 `backups: true`만 더하고 `shared`를 생략한다
- **THEN** 201이고 `spec.shared`가 `true`다
- **AND** 만들 때 `shared: false`를 주면 400 `invalid_request`다

#### Scenario: 공유가 아니라고 적은 RBD 풀

- **WHEN** `"shared": false`로 RBD 풀을 만든다
- **THEN** 400 `invalid_request`이고 메시지는 `rbd pools are always shared`다

#### Scenario: 공유라고 적은 ZFS 풀

- **WHEN** `"shared": true`로 ZFS 풀을 만든다
- **THEN** 400 `invalid_request`이고 메시지는 `zfs pools are node-local; shared must be false`다

#### Scenario: 디렉터리 풀

- **WHEN** `shared` 없이 디렉터리 풀을 만든다
- **THEN** 201이고 `spec.shared`는 `false`다(`true`로 적으면 공유 풀이 된다)

### Requirement: 만들기는 클러스터 관리자가, 바꾸기와 지우기는 그 풀의 storage.config로 한다

API는 풀 만들기를 만들 자리의 `storage.config`와 루트의 `cluster.admin`이 모두 있는 사용자에게만, 풀 바꾸기와 지우기를 그 풀에 유효한
`storage.config`(폴더에서 물려받은 것 포함)가 있는 사용자에게만 허락해야 한다(SHALL).

#### Scenario: 폴더의 storage.config만 있다

- **GIVEN** 사용자가 스토리지 폴더 하나의 `storage.config`만 가졌다
- **WHEN** 그 폴더에 디렉터리 풀을 만든다
- **THEN** 403 `forbidden`이고 메시지는 `creating a storage pool needs cluster.admin`으로 시작한다

#### Scenario: 폴더를 적지 않은 위임 사용자

- **GIVEN** 같은 사용자다
- **WHEN** `folder` 없이 풀을 만든다
- **THEN** 400 `folder_required`다

#### Scenario: viewer와 operator

- **WHEN** 내장 역할 `viewer`나 `operator`인 사용자가 풀을 만들거나 바꾼다
- **THEN** 403 `forbidden`이다

#### Scenario: 폴더의 storage.config로 있는 풀을 다룬다

- **GIVEN** 풀 `pool-a`가 든 폴더의 `storage.config`만 가진 사용자다
- **WHEN** `{"backups": true}`를 보내거나 빈 `pool-a`를 지운다
- **THEN** 바꾸기는 200, 지우기는 204다(`cluster.admin`은 필요 없다)
- **AND** `shared` 바꾸기, `wipe_on_delete` 낮추기, `iscsi_chap`·`iscsi_portals`·`nvme_auth`·`nvme_portals` 바꾸기에는 루트 `cluster.admin`도 든다

### Requirement: 읽을 수 있는 풀만 보인다

API는 `GET /storage-pools`에서 사용자가 읽을 수 있는 풀만 돌려주고, `GET /storage-pools/{key}`에서는 읽을 수 없는 풀을 없는 풀과 같은
404로 답해야 한다(SHALL).

#### Scenario: 공간 사용자

- **GIVEN** 사용자가 풀 `a-pool`만 읽을 수 있다
- **WHEN** `GET /storage-pools`를 부른다
- **THEN** 200이고 항목은 `a-pool` 하나다

#### Scenario: id와 이름

- **WHEN** 관리자가 `{key}`에 풀의 id나 이름을 넣어 조회한다
- **THEN** 같은 풀을 200으로 돌려준다

### Requirement: 바꾸기는 정한 칸만 받는다

API는 `PATCH /storage-pools/{key}`에서 `shared`, `backups`, `backup_lock_days`, `wipe_on_delete`, `iscsi_chap`, `iscsi_portals`, `nvme_auth`, `nvme_portals`만 받고,
다른 칸이 있거나 하나도 적지 않은 요청은 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 쓸 노드를 바꾼다

- **WHEN** `{"shared": true, "nodes": []}`를 보낸다
- **THEN** 400 `invalid_request`다(이름, `nodes`, 백엔드의 종류와 경로·서버·VG 같은 위치 값은 이 요청으로 바꾸지 못한다)

#### Scenario: 빈 요청

- **WHEN** `{}`를 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 같은 값

- **GIVEN** 디렉터리 풀의 `shared`가 `true`다
- **WHEN** `{"shared": true}`를 보낸다
- **THEN** 200이고 `revision`이 바뀌지 않는다

#### Scenario: If-Match가 다르다

- **WHEN** 지금과 다른 revision을 `If-Match`로 보낸다
- **THEN** 412 `revision_mismatch`다

#### Scenario: If-Match 없이 겹친 바꾸기

- **GIVEN** `If-Match` 없이 보낸 바꾸기를 쓰기 전에 다른 요청이 같은 풀을 먼저 썼다
- **WHEN** API가 쓰다가 revision이 달라진 것을 안다
- **THEN** 풀을 다시 읽어 모두 10번까지 시도하고, 10번 다 겹치면 409 `busy`다

### Requirement: 디렉터리 풀의 공유 여부만 클러스터 관리자가 바꾼다

API는 디렉터리가 아닌 풀에 `shared`를 적은 바꾸기를 같은 값이어도 400으로, 디렉터리 풀의 `shared`를 실제로 바꾸는 요청을 루트
`cluster.admin`이 없으면 403으로 거절해야 한다(SHALL).

#### Scenario: 다른 백엔드

- **WHEN** 관리자가 NFS·CephFS·RBD·LVM-thin·ZFS 풀에 `shared`를 보낸다
- **THEN** 400 `invalid_request`이고 메시지는 `only dir pools can change shared;`로 시작한다

#### Scenario: 풀의 storage.config만 있다

- **GIVEN** 사용자가 풀 `pool-a`의 `storage.config`만 가졌다
- **WHEN** `{"shared": true}`를 보낸다
- **THEN** 403 `forbidden`이다

#### Scenario: 로컬에서 공유로

- **GIVEN** 로컬 디렉터리 풀 `local`에 백업과 백업 저장소가 없다
- **WHEN** 관리자가 `{"shared": true}`를 보낸다
- **THEN** 200이고 `spec.shared`는 `true`다
- **AND** 모든 노드가 같은 파일을 보는지는 확인하지 않는다

### Requirement: 볼륨을 다른 노드에서 쓰는 풀은 로컬로 되돌리지 않는다

API는 공유 디렉터리 풀을 로컬로 바꿀 때 그 풀의 볼륨을 쓰는 VM이 볼륨을 만든 노드가 아닌 노드에 있거나 라이브 마이그레이션 중이면 409
`pool_in_use`로 거절해야 한다(SHALL).

#### Scenario: 옮겨 간 VM이 있다

- **GIVEN** 공유 풀 `nas`의 볼륨을 `node1`이 만들었고 그 볼륨을 쓰는 VM `web`이 `node2`에 있다
- **WHEN** `{"shared": false}`를 보낸다
- **THEN** 409 `pool_in_use`이고 메시지에 `"web"`이 있으며 풀은 공유로 남는다

#### Scenario: 마이그레이션이 끝나지 않았다

- **GIVEN** `web`은 볼륨의 노드에 있지만 끝나지 않은 마이그레이션 Task가 있다
- **WHEN** `{"shared": false}`를 보낸다
- **THEN** 409 `pool_in_use`다
- **AND** 그 Task가 실패로 끝난 뒤에는 200이다

#### Scenario: 쓰는 사이에 VM이 옮겨 갔다

- **GIVEN** 검사는 지났지만 풀을 쓰는 사이 다른 노드가 VM을 옮겼다
- **WHEN** API가 쓴 뒤 다시 검사한다
- **THEN** 풀을 공유로 되돌리고 409 `pool_in_use`로 답한다
- **AND** 그 사이 누가 풀을 또 바꿨으면 되돌리지 않고 409로만 답한다

### Requirement: 백업 풀 표시는 파일 풀에만 하고 백업이 남은 동안 지킨다

API는 `backups`를 디렉터리·NFS·CephFS 풀에만 켜게 하고, 그 풀에 백업이나 백업 저장소가 남아 있으면 `shared` 바꾸기와 (잠금 정책이 없는 풀의)
`backups` 끄기를 409 `pool_in_use`로 거절해야 한다(SHALL).

#### Scenario: 블록 풀

- **WHEN** LVM-thin·ZFS·RBD·공유 LVM 풀을 `"backups": true`로 만들거나 ZFS 풀에 `{"backups": true}`를 보낸다
- **THEN** 400 `invalid_request`이고 메시지는 `only dir, nfs and cephfs pools can store backups`다

#### Scenario: 백업이 남은 풀

- **GIVEN** 디렉터리 풀 `backups`에 백업이 하나 있다
- **WHEN** `{"backups": false}`나 `{"shared": true}`를 보낸다
- **THEN** 409 `pool_in_use`이고 메시지는 `pool "backups" holds backups`다
- **AND** 백업을 지운 뒤에는 `{"backups": false}`가 200이다

#### Scenario: 잠금 정책이 있는 백업 풀

- **GIVEN** 풀 `backups`의 `backup_lock_days`가 30이다
- **WHEN** `{"backups": false}`를 보낸다
- **THEN** 백업이 남았는지와 상관없이 400 `invalid_request`이고 메시지는 `backup_lock_days needs a backup pool (backups: true)`다

### Requirement: 지우기 방법을 낮추는 것은 클러스터 관리자만 한다

API는 `wipe_on_delete`를 `zero` → `discard` → `none` 쪽으로 낮추는 바꾸기를 루트 `cluster.admin`이 없으면 403으로 거절하고, 바꾼 앞뒤
값을 감사 로그의 설명에 남겨야 한다(SHALL).

#### Scenario: 풀의 storage.config만 있다

- **GIVEN** `viewer`에 루트 `storage.config`를 더한 사용자다
- **WHEN** `none`에서 `discard`로, 다시 `zero`로 올린다
- **THEN** 모두 200이다
- **AND** `zero`에서 `discard`나 `none`으로 낮추면 403이고 값은 `zero`로 남는다

#### Scenario: 관리자가 낮춘다

- **WHEN** 관리자가 `zero`를 `none`으로 바꾼다
- **THEN** 200이고 감사 로그의 설명은 `wipe_on_delete zero -> none`이다

### Requirement: 내용이 남은 풀은 지우지 않는다

API는 `DELETE /storage-pools/{key}`에서 풀에 볼륨, 백업, 백업 저장소, VM 내보내기 가운데 하나라도 남아 있으면 409 `pool_in_use`로 거절해야
한다(SHALL).

#### Scenario: 공유 폴더가 남아 있는 풀

- **WHEN** VM이 붙어 있지 않아도 풀 이름을 참조하는 공유 폴더가 있는 상태에서 풀을 지운다
- **THEN** 409 `pool_in_use`로 거절하고 남은 공유 폴더 이름을 알린다

#### Scenario: 볼륨이 남았다

- **GIVEN** 풀 `local`에 볼륨 `root`가 있다
- **WHEN** 풀을 지운다
- **THEN** 409 `pool_in_use`다
- **AND** 볼륨을 지운 뒤에는 204다

#### Scenario: 백업이나 내보내기가 남았다

- **WHEN** 백업(아직 끝나지 않은 것도)이나 VM 내보내기가 있는 풀을 지운다
- **THEN** 409 `pool_in_use`다

#### Scenario: 빈 풀

- **WHEN** 빈 RBD 풀을 지운다
- **THEN** 204이고 풀 리소스만 지운다(Ceph 풀·VG·데이터셋·디렉터리는 건드리지 않는다)

#### Scenario: 백업 작업만 가리키는 풀

- **GIVEN** 백업 작업이 풀 `bk`를 대상으로 삼지만 `bk`에 백업은 없다
- **WHEN** `bk`를 지운다
- **THEN** 204다(그 뒤 작업이 돌면 백업은 `storage pool "bk" not found`로 거절된다)

#### Scenario: If-Match가 다른 지우기

- **WHEN** 지금과 다른 revision을 `If-Match`로 보내 빈 풀을 지운다
- **THEN** 412 `revision_mismatch`이고 풀은 남는다

### Requirement: 노드는 쓸 수 있는 풀마다 상태를 알린다

위트니스가 아닌 노드는 자기를 허용하는 풀(`nodes`가 비었거나 자기를 담은 풀)마다 준비 여부·용량·오류를 노드의 `status.pools`에
`[pools] refresh_secs`(기본 15초)마다, 그리고 풀 리소스가 바뀌면 곧바로 확인해 적어야 한다(SHALL).

#### Scenario: 준비된 풀과 없는 디렉터리

- **GIVEN** 디렉터리가 있는 풀 `local`, 디렉터리가 없는 풀 `missing`, 다른 노드만 쓰는 풀 `elsewhere`가 있다
- **WHEN** 노드가 풀을 확인한다
- **THEN** `local`은 `ready: true`와 `total_bytes`·`available_bytes`, `missing`은 `ready: false`와 경로가 든 `error`다
- **AND** `elsewhere`는 적지 않는다
- **AND** 상태마다 그 풀의 id가 `pool_id`에 있다

#### Scenario: 새로 만든 풀

- **GIVEN** 확인 주기가 3600초다
- **WHEN** 디렉터리 풀을 만든다
- **THEN** 주기를 기다리지 않고 준비됐다고 적는다

#### Scenario: 주기를 0으로 둔다

- **WHEN** 설정에 `refresh_secs = 0`을 적는다
- **THEN** `pools.refresh_secs must be at least 1`로 설정을 거절한다

#### Scenario: orbivisord를 다시 시작한다

- **GIVEN** 노드의 `status.pools`에 풀 `local`의 상태가 있다
- **WHEN** orbivisord가 다시 시작해 노드를 등록한다
- **THEN** `local`의 상태를 지우지 않고, 다음 확인이 새 값으로 바꾼다

### Requirement: 파일 풀은 쓰기가 되어야 준비된다

노드는 디렉터리·NFS·CephFS 풀의 루트에 작은 파일을 만들고 지운 뒤 용량을 읽을 수 있을 때만 준비됐다고 적고, 가져오기 폴더 읽기까지 합친 그
확인이 10초 안에 끝나지 않으면 준비되지 않았다고 적은 뒤 끝날 때까지 새 확인을 시작하지 않아야 한다(SHALL).

#### Scenario: 멈춘 NFS 서버

- **GIVEN** 마운트된 NFS 풀 `nas`의 서버가 응답하지 않는다
- **WHEN** 노드가 풀을 확인한다
- **THEN** `error`는 `nfs server not responding`이다(디렉터리 풀이면 `pool directory not responding`)
- **AND** 앞 확인이 끝나기 전의 확인은 건너뛰고, 끝난 뒤 다시 확인해 준비됨으로 바꾼다

#### Scenario: CephFS의 준비 상태와 클러스터 식별자

- **GIVEN** 커널 마운트 원본이 `사용자@<fsid>.files=/`이고 `fsid`는 UUID다
- **WHEN** 노드가 쓰기와 용량 확인을 마친다
- **THEN** `ready: true`와 `ceph_fsid`를 보고한다. 옛 원본 표기 `모니터주소:/`에서는 식별자를 얻지 못한다
- **AND** 다음 확인이 10초를 넘기면 `ready: false`이고 `error`는 `the ceph file system is not responding`이다

### Requirement: NFS·CephFS 풀은 노드마다 스스로 마운트하고 다시 시도한다

노드는 NFS·CephFS 풀을 `{data_dir}/pools/{풀 id}`에 30초 제한으로 마운트하고, 실패하면 오류를 적은 채 15초부터 실패할 때마다 두 배로 최대
5분까지 기다렸다가 다시 시도해야 한다(SHALL).

#### Scenario: 서버가 거절한다

- **WHEN** 마운트가 `mount.nfs: access denied by server`로 실패한다
- **THEN** 풀은 `ready: false`이고 `error`가 그 글이며 15초 동안 다시 마운트하지 않는다
- **AND** 다시 실패하면 다음 간격은 30초다

#### Scenario: 멈춘 마운트

- **GIVEN** NFS 풀 `slow`의 마운트가 끝나지 않는다
- **WHEN** 노드가 풀을 확인한다
- **THEN** `slow`는 `mount in progress`이고, 디렉터리 풀과 다른 NFS 풀은 기다리지 않고 준비됨으로 적힌다

#### Scenario: CephFS 마운트가 실패한다

- **WHEN** `mount` 오류에 `error 524`가 있다
- **THEN** `ready: false`이고 커널이 `aes256k` 키 형식을 모른다는 안내와 원래 오류를 남긴다
- **AND** `no mds` 오류면 활성 MDS와 사용자의 파일 시스템 권한을 확인하라고 안내한다

### Requirement: NFS·CephFS 마운트는 setuid·장치·실행을 허용하지 않는다

노드는 NFS·CephFS 마운트에 늘 `nosuid,nodev,noexec`를 넣고, API는 NFS 마운트의 성격을 바꾸는 옵션(`bind`·`rbind`·`remount`·`move`·`suid`·`dev`·`exec`·`helper`·`bg`·`x-*`)이 든 `options`를 400으로 거절해야 한다(SHALL).

#### Scenario: NFS 버전을 지정하는 옵션

- **WHEN** 사용자가 `vers`·`nfsvers` 또는 `v2`·`v3`·`v4`·`v4.0`·`v4.1`·`v4.2` 중 하나를 지정한다
- **THEN** 최초 요청에 기본 `vers=4.1`을 추가하지 않는다. `vers=4.2`를 지정한 경우 프로토콜 미지원 오류에도 한 번만 시도한다

#### Scenario: CephFS 마운트와 키 파일

- **WHEN** `fs: files`만 주고 노드의 기본 설정 폴더에 이 사용자의 `.secret` 파일이 없다
- **THEN** 노드는 `mount -t ceph`에 원본 `admin@.files=/`와 옵션 `nosuid,nodev,noexec,recover_session=clean,conf=/etc/ceph/ceph.conf`를 준다
- **AND** `user: opl`, `path: /vm`, `conf: /etc/ceph/x.conf`이고 같은 폴더에 `ceph.client.opl.secret`이 있으면 원본은 `opl@.files=/vm`이며 옵션에 지정한 `conf`와 `secretfile=/etc/ceph/ceph.client.opl.secret`을 넣는다. 키 값은 인자에 넣지 않는다

#### Scenario: 사용자 옵션

- **WHEN** `options`가 `vers=4.2`인 풀을 마운트한다
- **THEN** 옵션은 `nosuid,nodev,noexec,retry=0,vers=4.2`다
- **AND** `retry`는 막지 않으므로 `options`가 `retry=5`면 `nosuid,nodev,noexec,retry=0,vers=4.1,retry=5`로 넘긴다

#### Scenario: 버전을 정하지 않은 풀

- **WHEN** `options`에 NFS 버전이 없는 풀을 마운트한다
- **THEN** `vers=4.1`로 마운트하고, 서버가 "Protocol not supported"로 답하면 버전 없이 다시 마운트한다

#### Scenario: 명시한 NFS 버전과 재시도

- **WHEN** `vers=4.1`을 직접 지정하고 첫 마운트가 프로토콜 미지원으로 실패한다
- **THEN** `vers=4.1`이 사용자 옵션의 처음에 오면 버전 지정 없이 다시 시도한다. 뒤의 `hard`는 유지한다
- **AND** `hard,vers=4.1` 또는 `nfsvers=4.1`, `vers=4.2`일 때는 이 재시도를 하지 않는다

#### Scenario: 막힌 옵션

- **WHEN** `options`를 `vers=4.2,exec`로 적어 풀을 만든다
- **THEN** 400 `invalid_request`다(대소문자를 가리지 않는다)

#### Scenario: 공백이 든 옵션

- **WHEN** `options`를 `vers=4.2, hard`로 적는다
- **THEN** 400 `invalid_request`다

### Requirement: 쓰지 않게 된 NFS·CephFS 풀은 쓰는 VM이 없을 때 언마운트한다

노드는 지워졌거나 자기가 쓸 수 없게 된 NFS·CephFS 풀을 언마운트하고 마운트 지점을 지우되, 그 풀의 볼륨을 디스크로 쓰는 VM이 이 노드에서
`starting`·`running`·`stopping`인 동안에는 미뤄야 한다(SHALL).

#### Scenario: 도는 VM이 있다

- **GIVEN** 노드의 켜진 VM이 풀 `nas`의 볼륨을 디스크로 쓰고, `nas`는 더는 이 노드를 허용하지 않는다
- **WHEN** 노드가 풀을 확인한다
- **THEN** `status.pools`에서 `nas`를 빼지만 언마운트하지 않는다
- **AND** VM이 멈춘 뒤 `umount`하고(`-f` 없이) 마운트 지점을 지운다

#### Scenario: CephFS 사용자를 바꾼 뒤 유지보수에 들어간다

- **GIVEN** 마운트 원본의 사용자가 풀의 현재 사용자와 다르고 이 노드에서 그 풀의 디스크를 쓰는 VM이 없다
- **WHEN** 노드가 유지보수에 들어가지만 이 노드에 아직 끝나지 않은 Task가 있다
- **THEN** 평상시처럼 기존 마운트를 유지한다
- **AND** 이 노드의 Task가 모두 끝나면 언마운트하고 뒤이은 확인에서 새 사용자로 마운트한다

#### Scenario: orbivisord를 멈춘다

- **WHEN** 노드의 orbivisord를 멈춘다
- **THEN** 마운트는 그대로 둔다

### Requirement: LVM-thin·ZFS 풀은 관리자가 만든 저장소를 확인한다

노드는 LVM-thin 풀의 LV가 thin pool일 때와 ZFS 풀의 데이터셋이 zvol이 아닐 때만 준비됐다고 적고, 아니거나 10초 안에 확인하지 못하면 까닭을
`error`에 적어야 한다(SHALL).

#### Scenario: thin pool

- **GIVEN** `vg0/tp`가 100 GiB이고 60%를 쓴 thin pool이다
- **WHEN** 노드가 풀을 확인한다
- **THEN** `ready: true`이고 전체 100 GiB, 남은 40 GiB, `device`는 `lvm-thin:vg0/tp`다

#### Scenario: thin pool이 아닌 LV

- **WHEN** 풀이 보통 LV `vg0/data`를 가리킨다
- **THEN** `error`는 `vg0/data is not a thin pool`이다

#### Scenario: ZFS 데이터셋

- **GIVEN** `tank/opl`의 `available`이 40 GiB, `used`가 60 GiB다
- **WHEN** 노드가 풀을 확인한다
- **THEN** 전체는 둘을 더한 100 GiB, 남은 공간은 40 GiB다
- **AND** 가리킨 것이 zvol이면 `tank/vol is a volume, not a filesystem dataset`이다

#### Scenario: 명령이 멈춘다

- **WHEN** `lvs`나 `zfs`가 10초 안에 끝나지 않는다
- **THEN** `error`는 `lvs timed out`이나 `zfs timed out`이고 다른 풀의 상태는 그대로 적힌다

### Requirement: RBD 풀은 QEMU와 Ceph에 모두 닿아야 준비된다

노드는 QEMU에 rbd 블록 드라이버가 있고 `rbd ls`와 `ceph df`가 10초 안에 성공할 때만 RBD 풀을 준비됐다고 적어야 한다(SHALL).

#### Scenario: 접근할 수 있는 풀

- **GIVEN** `ceph df`의 `max_avail`이 40 GiB, `stored`가 60 GiB다
- **WHEN** 사용자를 적지 않은 풀을 확인한다
- **THEN** `admin`으로 접속하고, 전체는 100 GiB, 남은 공간은 40 GiB다
- **AND** Ceph 클러스터의 fsid를 읽었으면 `ceph_fsid`에 적는다(읽기가 오류로 끝나도 준비됨이다)

#### Scenario: rbd 드라이버가 없다

- **WHEN** QEMU가 `Unknown driver 'rbd'`로 답한다
- **THEN** `error`는 `qemu has no rbd block driver`이고 `rbd`를 부르지 않는다
- **AND** 드라이버를 설치하면 다음 확인에서 준비되고, 그 뒤에는 드라이버를 다시 보지 않는다

#### Scenario: 멈춘 Ceph

- **WHEN** 확인이 10초를 넘긴다
- **THEN** `error`는 `rbd timed out`이다

### Requirement: Linux가 아닌 노드는 디렉터리 풀만 쓴다

Linux가 아닌 노드는 NFS·CephFS·LVM-thin·ZFS·RBD·공유 LVM 풀을 확인하거나 마운트하지 않고 지원하지 않는다고 적으며, 그런 풀의 디스크가 있는
VM은 다시 시도하지 않고 까닭과 함께 꺼야 한다(SHALL).

#### Scenario: macOS 노드의 CephFS 풀

- **WHEN** macOS 노드가 CephFS 풀을 확인한다
- **THEN** 마운트를 시도하지 않고 `ready: false`와 `cephfs pools are not supported on macOS`를 알린다

#### Scenario: macOS 노드의 NFS 풀

- **WHEN** macOS 노드가 NFS 풀을 확인한다
- **THEN** `error`는 `nfs pools are not supported on macOS`다
- **AND** 그 노드에 놓인 NFS 디스크의 VM은 꺼지고 `last_error`에 까닭이 남는다

### Requirement: 작은 용량 변화는 노드 상태를 다시 쓰지 않는다

노드는 풀의 전체·남은 공간이 모두 1 GiB 미만으로 바뀌었으면 앞 용량을 그대로 두고, 풀의 자료 크기(`data_bytes`)는 64 MiB와 앞 값의 1%
가운데 큰 것보다 많이 바뀌었을 때만 다시 써야 한다(SHALL).

#### Scenario: 1 GiB보다 적은 변화

- **WHEN** 남은 공간이 1 GiB에서 1바이트 모자라게 바뀐다
- **THEN** 노드의 `revision`은 그대로다
- **AND** 1 GiB가 바뀌면 새 용량을 쓴다

#### Scenario: 자료 크기

- **GIVEN** 앞서 적은 `data_bytes`가 10 GiB다
- **WHEN** 100 MiB 늘어난 값을 잰다
- **THEN** 10 GiB로 둔다
- **AND** 110 MiB 늘면 새 값을 쓴다

#### Scenario: 자료 크기를 적는 풀

- **WHEN** 노드가 준비된 풀을 확인한다
- **THEN** 로컬 디렉터리 풀은 풀 디렉터리의 파일이 차지한 크기를 5분마다 따로 재어 `data_bytes`에 적는다(그 안에 놓인 다른 디렉터리
  풀과 다른 마운트는 빼고 하드 링크는 한 번만 센다)
- **AND** LVM-thin·ZFS 풀은 확인할 때마다 읽은 사용량을 적고, 공유 디렉터리·NFS·CephFS·RBD 풀은 적지 않는다

### Requirement: 풀을 쓸 수 있는 노드는 한 규칙으로 정한다

스케줄러와 API는 위트니스가 아니고 풀의 `nodes`가 허용하며 그 풀(`pool_id`가 같은 상태)을 준비됐다고 알린 노드만 풀을 쓸 수 있다고 보되,
디렉터리 풀은 상태를 아직 알리지 않은 노드도 쓸 수 있다고 보아야 한다(SHALL).

#### Scenario: 상태를 알리지 않은 노드

- **GIVEN** 노드가 풀 상태를 아직 알리지 않았다
- **WHEN** 디렉터리 풀과 NFS 풀을 본다
- **THEN** 디렉터리 풀은 쓸 수 있고 NFS 풀은 쓸 수 없다(까닭은 `no status reported yet`)

#### Scenario: 같은 이름으로 다시 만든 풀

- **GIVEN** 노드에 남은 상태의 `pool_id`가 지금 풀의 id와 다르다
- **WHEN** NFS 풀을 본다
- **THEN** 알리지 않은 것으로 보아 쓸 수 없다

#### Scenario: 위트니스

- **WHEN** 준비됐다고 알린 위트니스에서 풀을 본다
- **THEN** 쓸 수 없다

#### Scenario: 쓸 수 있는 노드가 없다

- **GIVEN** 어느 온라인 노드도 NFS 풀 `nas`를 준비됐다고 알리지 않았다
- **WHEN** `nas`에 볼륨을 만든다
- **THEN** 409 `pool_unavailable`이다

### Requirement: 마운트되지 않았거나 응답하지 않는 파일 풀의 작업은 다시 시도할 오류로 끝난다

노드는 NFS·CephFS 풀의 마운트 지점이 `/proc/self/mountinfo`의 `nfs`·`nfs4`·`ceph` 목록에 없으면 그 풀의 볼륨을 만들거나 열지 않고, 파일 풀의 파일시스템 호출이
30초 안에 끝나지 않으면 더 기다리지 않고, 다시 시도할 수 있는 오류로 끝내야 한다(SHALL).

#### Scenario: 마운트가 풀렸다

- **GIVEN** NFS 풀의 마운트 지점이 빈 로컬 디렉터리로 남았다
- **WHEN** 그 풀의 디스크로 VM을 켠다
- **THEN** 로컬 디렉터리를 쓰지 않고 `storage pool is not mounted at …`으로 미룬다

#### Scenario: 마운트는 있지만 서버가 멈췄다

- **GIVEN** NFS 풀이 마운트돼 있고 서버가 응답하지 않는다
- **WHEN** 볼륨 작업이 그 풀의 파일이 있는지 본다
- **THEN** 30초 뒤 `storage pool at … is not responding`으로 끝나고, 이 오류는 다시 시도할 수 있는 것으로 다룬다

### Requirement: 준비되지 않은 풀의 VM은 끄지 않고 기다린다

노드는 자기가 준비되지 않았다고 알린 풀의 디스크가 있는 VM을 켤 때 실패로 세지 않고 `starting`에 둔 채 풀이 준비될 때까지 다시 시도해야
한다(SHALL).

#### Scenario: 풀이 돌아온다

- **GIVEN** 노드가 풀 `local`을 `pool directory not responding`으로 알렸다
- **WHEN** 그 풀의 디스크를 쓰는 VM을 켠다
- **THEN** VM은 `phase: starting`에 머물고 `last_error`에 `pool directory not responding`이 있다
- **AND** 풀이 준비되면 켜지고 `last_error`가 빈다

### Requirement: 풀 사용률이 문턱을 넘으면 경보가 울린다

노드는 `pool_usage` 규칙에서 준비된 풀의 사용률(전체에서 남은 공간을 뺀 비율)이 `percent`를 넘으면 경보로 판정하되, 로컬 풀은 그 노드가,
공유 풀은 준비된 온라인 노드 가운데 id가 가장 작은 노드 하나가 판정해야 한다(SHALL).

#### Scenario: 90% 찬 로컬 풀

- **GIVEN** 100 GiB 가운데 10 GiB가 남은 풀 `local`과 `{"kind": "pool_usage", "percent": 85}` 규칙이 있다
- **WHEN** 노드가 규칙을 평가한다
- **THEN** 대상이 풀 `local`, 값이 90, 문턱이 85인 알림을 보낸다
- **AND** 노드를 유지보수로 두어도 이 경보는 남는다

#### Scenario: 준비되지 않은 로컬 풀

- **WHEN** 로컬 풀이 준비되지 않았거나 전체 크기가 0이다
- **THEN** 값을 모르는 것으로 본다

#### Scenario: 범위를 벗어난 문턱

- **WHEN** `percent`를 101로 적는다
- **THEN** 규칙 검사에서 거절된다

### Requirement: CLI로 풀을 만들 때 종류를 하나만 고른다

CLI의 `pool create`는 `--path`·`--nfs`·`--lvm-thin`·`--zfs`·`--rbd`·`--cephfs`·`--lvm-shared` 가운데 정확히 하나를 받고, 다른 종류의 옵션이 섞이면 서버에 보내지
않고 거절해야 한다(SHALL).

#### Scenario: NFS 풀

- **WHEN** `pool create nas --nfs '[fd00::1]:/srv/vm'`을 부른다
- **THEN** 서버 `fd00::1`, 내보내기 `/srv/vm`으로 요청하고 `shared`는 보내지 않는다

#### Scenario: CephFS와 선택 인자

- **WHEN** `pool create files --cephfs files:/vms --cephfs-user opl --cephfs-conf /etc/ceph/x.conf --backups`를 부른다
- **THEN** 백엔드에 `kind: cephfs`, `fs: files`, `path: /vms`와 지정한 `user`·`conf`를 넣고 `backups: true`를 보내며 `shared`는 빼 둔다
- **AND** `--cephfs files`만 쓰면 `path`·`user`·`conf`는 null이다
- **AND** `files:vms`처럼 상대 경로를 쓰거나 `--shared`를 함께 주거나 `--cephfs` 없이 `--cephfs-user`나 `--cephfs-conf`를 주면 인자 오류다

#### Scenario: 섞인 옵션

- **WHEN** 종류 없이, `--path`와 `--nfs`를 함께, `--nfs`와 `--shared`를 함께, `--lvm-thin`과 `--backups`를 함께 준다
- **THEN** 모두 인자 오류로 끝난다

#### Scenario: NVMe/TCP 접속을 지정한다

- **WHEN** `pool create fast --lvm-shared vg1 --nvme-portal san-a --nvme-nqn nqn.example`을 부른다
- **THEN** `spec.backend.nvme`로 `{"portals":["san-a"],"nqn":"nqn.example"}`을 보낸다
- **AND** `--lvm-shared` 대신 `--path`를 주거나 iSCSI 접속도 함께 주면 풀 만들기 요청을 보내지 않는다

### Requirement: CLI는 노드마다 풀이 준비됐는지 보인다

CLI의 `pool list`는 풀마다 `NAME KIND LOCATION NODES READY`를, `pool get`은 풀의 값과 노드별 `NODE READY SIZE AVAILABLE ERROR`(ERROR 앞에
iSCSI는 `INITIATOR SESSIONS`, NVMe/TCP는 `HOST NQN`과 `PATHS`도)를 보이고, READY는 온라인이면서 준비된 노드만 세야 한다(SHALL).

#### Scenario: CephFS의 맨 위 폴더

- **WHEN** `fs`가 `files`이고 경로를 생략한 풀을 `pool list`와 `pool get`으로 본다
- **THEN** 두 명령 모두 위치가 `files:/`이고 `pool get`에는 지정한 `user`와 `conf`도 나온다

#### Scenario: 다섯 노드의 NFS 풀

- **GIVEN** 준비된 온라인 노드 하나, 마운트에 실패한 노드, 상태를 알리지 않은 노드, 준비됐다고 알렸지만 꺼진 노드, 옛 풀의 상태만 남은 노드와
  위트니스 하나가 있다
- **WHEN** `pool list`를 부른다
- **THEN** READY는 `1/5`다(위트니스는 세지 않는다)
- **AND** `pool get`의 ERROR는 차례로 `-`, `mount failed`, `no status reported yet`, `node offline`, `no status reported yet`이다

#### Scenario: 목록의 없는 노드

- **WHEN** 풀의 `nodes`에 클러스터에 없는 노드가 있다
- **THEN** `pool get`은 그 id의 줄에 `node not found`를 적는다

#### Scenario: 나머지 명령

- **WHEN** `pool set nas --no-shared --backups false`나 `pool delete nas`를 부른다
- **THEN** `pool set`은 준 값만 `PATCH`로 보내고 `pool delete`는 `DELETE`를 부른다(`pool`의 모든 명령은 같은 API를 쓴다)
- **AND** `pool set`에 바꿀 값을 하나도 주지 않거나 `--shared`와 `--no-shared`를 함께 주면 요청 없이 인자 오류로 끝난다

#### Scenario: NVMe/TCP 경로 조회와 변경

- **WHEN** NVMe/TCP 풀 `fast`의 경로가 둘이고 하나가 끊긴 상태에서 `pool get fast`를 부른다
- **THEN** 노드의 `PATHS`에는 `san-a live, san-b down`처럼 포털과 상태가 쌍으로 나온다
- **AND** `pool set fast --nvme-portal san-a --no-nvme-auth`는 `{"nvme_portals":["san-a"],"nvme_auth":null}`을 보낸다
- **AND** 키를 바꿀 때는 `--nvme-key-file`과 선택한 `--nvme-mutual-key-file`을 읽어 `nvme_auth`에 담는다

#### Scenario: JSON 출력

- **WHEN** `-o json`으로 `pool list`나 `pool get nas`를 부른다
- **THEN** 풀 리소스를 JSON으로 출력하고 노드는 읽지 않는다(노드별 준비 여부와 용량은 없다)

### Requirement: 웹 화면은 할 수 있는 동작만 보인다

웹의 `/storage-pools` 화면은 만들기 단추와 공유 스위치를 루트 `cluster.admin`이 있을 때만, 백업 스위치와 삭제를 그 풀의 `storage.config`가 있을
때만 보이고, 풀에 볼륨이나 백업이 있거나 그 목록을 읽지 못하면 삭제를 까닭과 함께 막아야 한다(SHALL).

#### Scenario: 균형 보기와 설정

- **GIVEN** 종류 안내 문구가 준비됐고 사용자가 루트 `cluster.read`를 가졌다
- **WHEN** `/storage-pools?tab=balance`를 연다
- **THEN** 풀 목록·균형·종류 안내 순서로 보이며 균형 보기가 열린다
- **AND** 설정 쓰기 권한이 있는 경우에만 균형 설정 단추가 있다

#### Scenario: 균형 조회 권한이 없다

- **WHEN** 루트 `cluster.read` 없이 `?tab=balance`로 들어간다
- **THEN** 균형 항목이 없고 풀 목록을 연다

#### Scenario: 폴더 위임 사용자

- **GIVEN** 사용자가 풀이 든 폴더의 `storage.config`만 가졌다
- **WHEN** 화면을 연다
- **THEN** 만들기 단추는 없고 그 풀의 삭제 항목은 있다

#### Scenario: 볼륨 목록을 읽지 못한다

- **WHEN** `GET /volumes`가 403이다
- **THEN** 삭제 항목은 꺼져 있고 확인할 수 없다는 까닭을 말한다

#### Scenario: 고른 노드가 사라졌다

- **GIVEN** 만들기 화면에서 `node-b`만 골랐다
- **WHEN** 만들기 전에 `node-b`가 클러스터에서 빠진다
- **THEN** 요청을 보내지 않고 노드를 다시 고르게 한다

#### Scenario: 서랍의 설정 탭

- **GIVEN** 사용자가 `storage.config`만 가졌고 `cluster.admin`은 없다
- **WHEN** 디렉터리 풀의 설정 탭을 연다
- **THEN** 백업 스위치는 있고, 공유 여부는 스위치 없이 글과 관리자만 바꾼다는 안내로 보인다
- **AND** 디렉터리·NFS·CephFS 외의 풀에는 백업 스위치가 없다
- **AND** 관리자가 공유 스위치를 누르면 확인 대화상자에서 확인한 뒤에만 요청을 보낸다

#### Scenario: CephFS 종류의 표시 조건

- **WHEN** 새 풀을 만들 때 노드 목록이 비었거나 아직 없거나 한 노드가 `ceph-fs`를 알리지 않는다
- **THEN** 종류 선택에서 CephFS를 숨긴다. 이미 선택한 CephFS는 그대로 보인다

#### Scenario: 웹에서 CephFS를 등록한다

- **WHEN** CephFS를 고르고 파일 시스템 이름 `files`와 백업 표시만 채운다
- **THEN** `backend`는 `{"kind":"cephfs","fs":"files"}`이고 `backups: true`를 보낸다. `shared`와 빈 `path`·`user`·`conf`는 보내지 않는다
- **AND** 이름을 비우거나 상대 경로 `vm`, 사용자 `client.x`를 쓰면 해당 칸에 오류가 뜬다

#### Scenario: 지우기 방법을 모르는 노드가 있다

- **GIVEN** 한 노드가 `volume-wipe`를 알리지 않는다
- **WHEN** 만들기 화면을 연다
- **THEN** 지우기 방법 칸이 없다
- **AND** 설정 탭에서는 지금 값이 `none`이 아닐 때만 지금 값과 `none` 가운데 고를 수 있다

### Requirement: 웹 목록은 노드마다의 풀 상태를 하나로 모아 보인다

웹의 풀 목록은 풀을 쓸 노드마다의 상태를 준비됨·일부 준비·준비 안 됨·오프라인·모름 가운데 하나로 모아 보이고, 사용량은 공유 풀이면 준비된
온라인 노드 하나의 값, 로컬 풀이면 가장 찬 노드의 값으로 보여야 한다(SHALL).

#### Scenario: CephFS의 위치

- **WHEN** 파일 시스템 이름이 `files`인 풀의 위치를 본다
- **THEN** 경로가 없으면 `files`, 경로가 `/vm`이면 `files:/vm`이다

#### Scenario: 일부만 준비된 NFS 풀

- **GIVEN** 노드 넷 가운데 하나는 준비됐고, 하나는 `access denied by server`, 하나는 알리지 않았고, 하나는 준비됐다고 알렸지만 꺼졌다
- **WHEN** 목록을 연다
- **THEN** 상태는 일부 준비 `1/4`이고 사용량은 준비된 온라인 노드의 값 하나다

#### Scenario: 노드마다 다른 로컬 풀

- **GIVEN** 128 GiB 풀 `local`에서 남은 공간이 `node-a`는 32 GiB, `node-b`는 96 GiB다
- **WHEN** 목록을 연다
- **THEN** 사용량은 `96 / 128 GiB`이고 가장 찬 노드가 `node-a`라고 알린다

#### Scenario: 디스크를 나눠 쓰는 풀

- **GIVEN** 사용량을 보인 노드에서 `local`과 백업 풀 `bk`의 `device`가 같다
- **WHEN** 목록을 연다
- **THEN** 두 풀의 사용량에 디스크 전체의 사용량이라는 표시가 붙는다
- **AND** `bk`에는 백업이 VM 디스크와 같은 디스크에 있다는 주의가 붙는다

#### Scenario: 상태로 정렬한다

- **WHEN** 상태 열을 심각한 차례로 정렬한다
- **THEN** 준비 안 됨과 오프라인, 일부 준비, 모름, 준비됨 차례다

### Requirement: 웹은 새 풀의 종류를 권하고 베껴 만들 때 자리는 비운다

웹은 `/storage-pools?tab=guide`에서 노드 수·공유 저장 장치·HA 필요의 답으로 풀 종류를 권하고, 있는 풀과 비슷하게 만들 때는 그 풀의 자리를 가리키는
값과 비밀을 비운 채 나머지를 채워야 한다(SHALL).

#### Scenario: 공유 저장 장치가 있다

- **WHEN** 공유 저장 장치로 NAS를 고른다
- **THEN** NFS를 권한다
- **AND** SAN이면 공유 LVM을 권한다

#### Scenario: 공유 저장 장치가 없다

- **WHEN** 장치 없음과 HA 필요를 고르고 노드 수를 셋 이상으로 고른다
- **THEN** Ceph RBD를 권하고, 관리자에게는 `/storage-pools?create=1&preset=kind:rbd` 만들기 링크를 보인다
- **AND** 노드가 둘이면 공유 저장 장치가 있어야 한다는 까닭과 함께 NFS를 권한다
- **AND** 노드가 하나이거나 HA가 필요 없으면 LVM-thin을 권한다

#### Scenario: 종류를 견준다

- **WHEN** 안내를 연다
- **THEN** 일곱 종류의 공유·HA·스냅샷·형식·준비물을 표로 보인다
- **AND** CephFS는 공유·HA·스냅샷에 가능으로 표시하고 Ceph 클러스터와 MDS가 필요하다고 안내한다

#### Scenario: 비슷하게 만들기

- **GIVEN** 백업을 담는 NFS 풀 `nas`의 내보내기가 `/srv/vm`이다
- **WHEN** 관리자가 `nas`와 비슷하게 만든다
- **THEN** 이름은 `nas-2`이고 종류·서버·쓸 노드·백업 표시는 그대로 채우며 내보내기 경로는 비운다
- **AND** CephFS는 파일 시스템 이름·사용자·설정 파일을 복사하고 폴더 경로를 비운다
- **AND** 다른 종류에서는 디렉터리 경로, thin pool, ZFS 데이터셋, RBD 네임스페이스, 공유 VG, CHAP 비밀과 NVMe 키를 비운다

### Requirement: Terraform은 풀을 읽기만 한다

Terraform 공급자의 `data.orbivisor_storage_pool`은 이름으로 풀 하나를 읽어 `id`, 백엔드 종류 `backend`, `shared`, `nodes`, `backups`,
`backup_lock_days`를 돌려주고, 읽지 못하면 오류로 끝내야 한다(SHALL).

#### Scenario: 디렉터리 풀

- **WHEN** `data "orbivisor_storage_pool" "local" { name = "local" }`을 읽는다
- **THEN** `backend`는 `dir`이다
- **AND** 잠금 정책이 없는 풀의 `backup_lock_days`는 null이다

#### Scenario: 없는 풀

- **WHEN** `name`이 없는 풀 `nope`이다
- **THEN** `Cannot read storage pool nope` 오류로 끝난다

### Requirement: 선언형 적용은 풀의 바꿀 수 있는 칸만 바꾼다

선언형 적용은 이미 있는 풀에서 `shared`·`backups`·`backup_lock_days`·`wipe_on_delete`, iSCSI의 CHAP·추가 포털, NVMe의 인증·포털만 바꾸고,
`nodes`나 `backend`의 다른 값이 다른 `StoragePool` 매니페스트는 코드 `immutable`인 문제로 막아야 한다(SHALL).

#### Scenario: 백업 표시를 바꾼다

- **GIVEN** 매니페스트로 만든 디렉터리 풀 `fast`가 있다
- **WHEN** `backups`만 `true`로 바꾼 매니페스트로 계획한다
- **THEN** 계획은 바꾸기 하나다

#### Scenario: 경로를 바꾼다

- **WHEN** `backend.path`를 `/elsewhere`로 바꾼 매니페스트로 계획한다
- **THEN** 막힌 단계 하나이고 문제의 코드는 `immutable`이다

#### Scenario: NVMe의 서브시스템을 바꾼다

- **WHEN** 내보낸 풀의 `backend.nvme.nqn`만 `nqn.other`로 바꿔 계획한다
- **THEN** `immutable` 문제가 있다

#### Scenario: 노드 이름

- **WHEN** `nodes: ["node1"]`인 매니페스트로 풀을 만든 뒤 `GET /manifests/storage-pool/fast`로 내보낸다
- **THEN** 풀에는 `node1`의 id가 저장되고, 내보낸 문서의 `nodes`는 다시 `["node1"]`이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 백엔드 값은 만들 때 검사한다 | `crates/orbivisor-api/src/resources.rs::create_pool` `crates/orbivisor-api/src/resources.rs::check_pool_spec` `crates/orbivisor-types/src/storage.rs::StoragePoolSpec` `crates/orbivisor-types/src/storage.rs::valid_ceph_name` `crates/orbivisor-types/src/storage.rs::check_ceph_client` | `crates/orbivisor-api/tests/pools.rs::rejects_bad_backend_values` `crates/orbivisor-api/tests/pools.rs::nfs_pools_are_always_shared` `crates/orbivisor-types/src/storage.rs::validates_backend_values` `crates/orbivisor-types/src/storage.rs::validates_lvm_names` `crates/orbivisor-types/src/storage.rs::validates_zfs_dataset_names` `crates/orbivisor-types/src/storage.rs::validates_rbd_names_and_conf` `crates/orbivisor-types/src/storage.rs::cephfs_is_a_shared_file_pool` `crates/orbivisor-api/tests/pools.rs::cephfs_pools_are_always_shared` | 시험 |
| 공유 여부는 백엔드가 정한다 | `crates/orbivisor-api/src/resources.rs::check_pool_spec` `crates/orbivisor-types/src/storage.rs::is_shared` | `crates/orbivisor-api/tests/pools.rs::nfs_pools_are_always_shared` `crates/orbivisor-api/tests/pools.rs::lvm_thin_pools_are_node_local_and_hold_raw_volumes` `crates/orbivisor-api/tests/pools.rs::zfs_pools_are_node_local_and_hold_raw_volumes` `crates/orbivisor-api/tests/pools.rs::rbd_pools_are_always_shared_and_hold_raw_volumes` `crates/orbivisor-api/tests/pools.rs::cephfs_pools_are_always_shared` | 시험 |
| 만들기는 클러스터 관리자가, 바꾸기와 지우기는 그 풀의 storage.config로 한다 | `crates/orbivisor-api/src/resources.rs::create_pool` `crates/orbivisor-api/src/resources.rs::require_host_admin` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/permissions.rs::host_pools_and_bridges_need_cluster_admin` `crates/orbivisor-api/tests/auth.rs::roles_limit_what_users_can_do` `crates/orbivisor-api/tests/pools.rs::patch_changes_shared_of_dir_pools` | 시험 |
| 읽을 수 있는 풀만 보인다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/resources.rs::lookup` | `crates/orbivisor-api/tests/workspaces.rs::one_workspace_one_grant_covers_every_kind` `crates/orbivisor-api/tests/shared_resources.rs::space_members_use_shared_networks_pools_and_templates` | 시험 |
| 바꾸기는 정한 칸만 받는다 | `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-api/src/resources.rs::PoolPatch` | `crates/orbivisor-api/tests/pools_nvme.rs::nvme_keys_are_write_only_and_can_be_replaced` `crates/orbivisor-api/tests/pools.rs::patch_changes_shared_of_dir_pools` | 시험 |
| 디렉터리 풀의 공유 여부만 클러스터 관리자가 바꾼다 | `crates/orbivisor-api/src/resources.rs::patch_pool` | `crates/orbivisor-api/tests/pools.rs::patch_changes_shared_of_dir_pools` `crates/orbivisor-api/tests/permissions.rs::host_pools_and_bridges_need_cluster_admin` | 시험 |
| 볼륨을 다른 노드에서 쓰는 풀은 로컬로 되돌리지 않는다 | `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-api/src/resources.rs::check_pool_local` | `crates/orbivisor-api/tests/pools.rs::patch_to_local_needs_vms_on_their_volume_nodes` | 시험 |
| 백업 풀 표시는 파일 풀에만 하고 백업이 남은 동안 지킨다 | `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-api/src/backups.rs::check_no_backups` `crates/orbivisor-types/src/storage.rs::StoragePoolSpec` | `crates/orbivisor-api/tests/pools.rs::only_dir_and_nfs_pools_can_store_backups` `crates/orbivisor-api/tests/backups.rs::pools_holding_backups_stay` `crates/orbivisor-api/tests/pools.rs::cephfs_pools_are_always_shared` | 시험 |
| 지우기 방법을 낮추는 것은 클러스터 관리자만 한다 | `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-api/src/resources.rs::wipe_strength` | `crates/orbivisor-api/tests/volume_wipe.rs::only_cluster_admins_lower_the_wipe_policy` | 시험 |
| 내용이 남은 풀은 지우지 않는다 | `crates/orbivisor-api/src/resources.rs::delete_pool` `crates/orbivisor-api/src/backups.rs::check_no_backups` `crates/orbivisor-api/src/vm_exports.rs::check_no_exports` | `crates/orbivisor-api/tests/volumes.rs::creates_and_deletes_volume_files` `crates/orbivisor-api/tests/backups.rs::pools_holding_backups_stay` `crates/orbivisor-api/tests/backups.rs::pools_with_a_new_backup_cannot_be_deleted` `crates/orbivisor-api/tests/vm_exports.rs::refuses_what_it_cannot_export` `crates/orbivisor-api/tests/shares.rs::a_share_in_use_stays` | 시험 |
| 노드는 쓸 수 있는 풀마다 상태를 알린다 | `crates/orbivisord/src/pools.rs::PoolMounter` `crates/orbivisord/src/pools.rs::run_pools` `crates/orbivisord/src/pools.rs::pool_changed` `crates/orbivisord/src/pools.rs::Pools` `crates/orbivisord/src/config.rs::PoolsSection` `crates/orbivisord/src/member.rs::start_witness` `crates/orbivisord/src/bootstrap.rs::record_node` | `crates/orbivisord/src/pools.rs::records_dir_and_nfs_pools_usable_on_this_node` `crates/orbivisord/src/pools.rs::refreshes_as_soon_as_a_pool_is_created` `crates/orbivisord/src/config.rs::pools_section_sets_the_refresh_interval_but_not_to_zero` `crates/orbivisord/src/bootstrap.rs::node_status_writes_keep_pools_written_meanwhile` | 시험 |
| 파일 풀은 쓰기가 되어야 준비된다 | `crates/orbivisord/src/pools.rs::check_all` `crates/orbivisord/src/pools.rs::check` `crates/orbivisord/src/pools.rs::CHECK_TIMEOUT` `crates/orbivisord/src/pools.rs::tick` `crates/orbivisor-driver/src/mounts.rs::cephfs_fsid` | `crates/orbivisord/src/pools.rs::stuck_check_reports_not_responding_and_is_skipped_until_it_ends` `crates/orbivisord/src/pools.rs::cephfs_pools_are_mounted_checked_and_unmounted` `crates/orbivisor-driver/src/mounts.rs::finds_cephfs_mounts_and_their_cluster` | 시험 |
| NFS·CephFS 풀은 노드마다 스스로 마운트하고 다시 시도한다 | `crates/orbivisord/src/pools.rs::step` `crates/orbivisord/src/pools.rs::next_backoff` `crates/orbivisord/src/pools.rs::MOUNT_TIMEOUT` `crates/orbivisor-driver/src/mounts.rs::cephfs_mount_error` | `crates/orbivisord/src/pools.rs::mount_failure_is_reported_and_retried` `crates/orbivisord/src/pools.rs::mount_backoff_doubles_up_to_five_minutes` `crates/orbivisord/src/pools.rs::a_hung_mount_does_not_hold_up_other_pools` `crates/orbivisord/tests/nfs.rs::nfs_pool_mounts_holds_volumes_and_unmounts` `crates/orbivisord/src/pools.rs::cephfs_pools_are_mounted_checked_and_unmounted` `crates/orbivisor-driver/src/mounts.rs::explains_cephfs_mount_errors` | 시험 |
| NFS·CephFS 마운트는 setuid·장치·실행을 허용하지 않는다 | `crates/orbivisord/src/pools.rs::mount_args` `crates/orbivisor-types/src/storage.rs::StoragePoolSpec` `crates/orbivisord/src/pools.rs::step` `crates/orbivisor-driver/src/mounts.rs::cephfs_mount_args` `crates/orbivisor-driver/src/mounts.rs::cephfs_secret_file` `crates/orbivisord/src/pools.rs::sets_nfs_version` `crates/orbivisord/src/pools.rs::mount_nfs` | `crates/orbivisord/src/pools.rs::builds_mount_arguments` `crates/orbivisor-types/src/storage.rs::validates_backend_values` `crates/orbivisord/src/pools.rs::cephfs_pools_are_mounted_checked_and_unmounted` `crates/orbivisor-driver/src/mounts.rs::builds_cephfs_mount_arguments_without_the_key` `crates/orbivisord/src/pools.rs::an_nfs_pool_avoids_version_4_2_unless_it_is_chosen` | 시험 |
| 쓰지 않게 된 NFS·CephFS 풀은 쓰는 VM이 없을 때 언마운트한다 | `crates/orbivisord/src/pools.rs::unmount_unused` `crates/orbivisord/src/pools.rs::busy_pool_dirs` `crates/orbivisord/src/pools.rs::PoolMounter` `crates/orbivisord/src/pools.rs::tick` `crates/orbivisor-driver/src/mounts.rs::cephfs_user` | `crates/orbivisord/src/pools.rs::unmounts_nfs_pools_no_longer_usable_unless_a_running_vm_uses_them` `crates/orbivisord/tests/nfs.rs::nfs_pool_mounts_holds_volumes_and_unmounts` `crates/orbivisord/src/pools.rs::cephfs_pools_are_mounted_checked_and_unmounted` `crates/orbivisord/src/pools.rs::cephfs_is_mounted_again_with_the_new_key_in_maintenance` | 시험 |
| LVM-thin·ZFS 풀은 관리자가 만든 저장소를 확인한다 | `crates/orbivisord/src/pools.rs::spawn_lvm_check` `crates/orbivisord/src/pools.rs::spawn_zfs_check` | `crates/orbivisord/src/pools.rs::records_lvm_thin_pool_states` `crates/orbivisord/src/pools.rs::hung_lvs_times_out` `crates/orbivisord/src/pools.rs::records_zfs_pool_states` `crates/orbivisord/src/pools.rs::hung_zfs_times_out` | 시험 |
| RBD 풀은 QEMU와 Ceph에 모두 닿아야 준비된다 | `crates/orbivisord/src/pools.rs::spawn_rbd_check` `crates/orbivisord/src/pools.rs::qemu_rbd_result` | `crates/orbivisord/src/pools.rs::records_rbd_pool_states` `crates/orbivisord/src/pools.rs::records_the_ceph_fsid_of_rbd_pools` `crates/orbivisord/src/pools.rs::rbd_pools_need_the_qemu_rbd_driver` `crates/orbivisord/src/pools.rs::hung_rbd_times_out` | 시험 |
| Linux가 아닌 노드는 디렉터리 풀만 쓴다 | `crates/orbivisord/src/pools.rs::step` `crates/orbivisord/src/pools.rs::NFS_UNSUPPORTED` `crates/orbivisor-reconciler/src/resolve.rs::usable_pool` `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisord/src/pools.rs::CEPHFS_UNSUPPORTED` | `crates/orbivisord/src/pools.rs::nfs_is_not_mounted_where_unsupported` `crates/orbivisord/src/pools.rs::lvm_thin_is_not_checked_where_unsupported` `crates/orbivisord/src/pools.rs::zfs_is_not_checked_where_unsupported` `crates/orbivisord/src/pools.rs::rbd_is_not_checked_where_unsupported` `crates/orbivisor-reconciler/tests/reconcile.rs::nfs_disk_on_a_node_without_nfs_powers_off` | 시험 |
| 작은 용량 변화는 노드 상태를 다시 쓰지 않는다 | `crates/orbivisord/src/pools.rs::keep_capacity` `crates/orbivisord/src/pools.rs::measure_data` `crates/orbivisord/src/pools.rs::du` `crates/orbivisord/src/pools.rs::DATA_EVERY` `crates/orbivisor-types/src/storage.rs::USAGE_MIN_CHANGE` | `crates/orbivisord/src/pools.rs::records_dir_and_nfs_pools_usable_on_this_node` `crates/orbivisord/src/pools.rs::data_bytes_change_needs_the_threshold` `crates/orbivisord/src/pools.rs::dir_pools_record_their_device_and_data` `crates/orbivisord/src/pools.rs::du_counts_allocated_blocks_and_skips_other_pools` | 시험 |
| 풀을 쓸 수 있는 노드는 한 규칙으로 정한다 | `crates/orbivisor-types/src/storage.rs::pool_usable_on` `crates/orbivisor-types/src/storage.rs::pool_state_on` `crates/orbivisor-api/src/volumes.rs::pool_node` `crates/orbivisor-api/src/volumes.rs::usable_node` | `crates/orbivisor-types/src/storage.rs::usable_on_needs_the_node_list_and_a_ready_state` `crates/orbivisor-api/src/scheduler.rs::local_volumes_stay_on_their_node_and_shared_pools_need_a_ready_node` `crates/orbivisor-api/tests/pools.rs::volume_tasks_go_to_a_node_where_the_pool_is_ready` `crates/orbivisor-api/tests/pools.rs::volume_tasks_never_go_to_a_witness` | 시험 |
| 마운트되지 않았거나 응답하지 않는 파일 풀의 작업은 다시 시도할 오류로 끝난다 | `crates/orbivisor-driver/src/storage.rs::check_pool_root` `crates/orbivisor-driver/src/storage.rs::pool_dir` `crates/orbivisor-driver/src/storage.rs::on_pool` `crates/orbivisor-driver/src/storage.rs::FS_TIMEOUT` `crates/orbivisor-driver/src/storage.rs::check_pool_root_with` `crates/orbivisor-driver/src/mounts.rs::pool_mount_points` | `crates/orbivisor-driver/src/storage.rs::nfs_pool_is_mounted_only_when_mountinfo_lists_it` `crates/orbivisor-driver/src/storage.rs::unmounted_nfs_pool_is_refused_everywhere` `crates/orbivisor-driver/src/storage.rs::missing_volume_on_a_pool_unmounted_meanwhile_is_not_mounted` `crates/orbivisor-driver/src/storage.rs::stuck_pool_calls_time_out` `crates/orbivisor-reconciler/tests/resolve.rs::refuses_nfs_volumes_until_mounted` `crates/orbivisor-driver/src/mounts.rs::finds_cephfs_mounts_and_their_cluster` | 시험 |
| 준비되지 않은 풀의 VM은 끄지 않고 기다린다 | `crates/orbivisor-reconciler/src/resolve.rs::usable_pool` `crates/orbivisor-reconciler/src/worker.rs::start` | `crates/orbivisor-reconciler/tests/reconcile.rs::unavailable_pool_is_retried_without_powering_off` `crates/orbivisor-reconciler/tests/resolve.rs::refuses_pools_this_node_reports_not_ready` | 시험 |
| 풀 사용률이 문턱을 넘으면 경보가 울린다 | `crates/orbivisor-types/src/alert.rs::observe_pool` `crates/orbivisor-api/src/alerts/engine.rs::observe` | `crates/orbivisor-api/tests/alerts.rs::pool_usage_and_maintenance` `crates/orbivisor-types/src/alert.rs::reads_metrics_from_samples` `crates/orbivisor-types/src/alert.rs::validates_rules` | 시험 |
| CLI로 풀을 만들 때 종류를 하나만 고른다 | `crates/orbivisorctl/src/cli.rs::PoolCreate` `crates/orbivisorctl/src/cli.rs::pool_create_body` `crates/orbivisorctl/src/cli.rs::run_cli` `crates/orbivisorctl/src/san.rs::NvmeArgs` `crates/orbivisorctl/src/cli.rs::parse_cephfs` | `crates/orbivisorctl/src/cli.rs::parses_pool_create_commands` `crates/orbivisorctl/src/cli.rs::parses_lvm_thin_pool_create` `crates/orbivisorctl/src/cli.rs::pool_create_sends_the_backend` `crates/orbivisorctl/src/cli.rs::pool_create_marks_backup_pools` `crates/orbivisorctl/src/cli.rs::creates_a_cephfs_pool` | 시험 |
| CLI는 노드마다 풀이 준비됐는지 보인다 | `crates/orbivisorctl/src/cli.rs::pool_row` `crates/orbivisorctl/src/cli.rs::pool_node_rows` `crates/orbivisorctl/src/cli.rs::pool_iscsi_node_rows` `crates/orbivisorctl/src/cli.rs::describe_pool` `crates/orbivisorctl/src/cli.rs::PoolSet` `crates/orbivisorctl/src/cli.rs::pool_set_body` `crates/orbivisorctl/src/cli.rs::pool_nvme_node_rows` `crates/orbivisorctl/src/cli.rs::run_cli` `crates/orbivisorctl/src/san.rs::NvmeAuthArgs` `crates/orbivisorctl/src/cli.rs::pool_location` | `crates/orbivisorctl/src/cli.rs::pool_list_and_details_show_each_node` `crates/orbivisorctl/src/cli.rs::pool_get_shows_iscsi_initiators_and_sessions` `crates/orbivisorctl/src/cli.rs::parses_pool_set` | 시험 |
| 웹 화면은 할 수 있는 동작만 보인다 | `web/src/storage/PoolsPage.tsx::PoolsPage` `web/src/storage/PoolSheet.tsx::PoolSettings` `web/src/storage/create/pool.ts::poolErrors` `web/src/storage/create/PoolCreate.tsx::poolSpec` `web/src/storage/create/pool.ts::poolRequest` `web/src/storage/pools.ts::cephfsPathError` `web/src/storage/san.ts::clusterHas` `web/src/storage/PoolSheet.tsx::holdsBackups` | `web/src/storage/PoolsPage.test.tsx` `web/src/storage/kinds/KindGuide.test.tsx` `web/src/storage/balance/BalanceView.test.tsx` `web/src/storage/create/pool.test.ts` `web/src/storage/pools.test.ts` | 시험 |
| 웹 목록은 노드마다의 풀 상태를 하나로 모아 보인다 | `web/src/storage/pools.ts::poolHealth` `web/src/storage/pools.ts::poolCapacity` `web/src/storage/pools.ts::fullestCapacity` `web/src/storage/PoolsPage.tsx::HEALTH_RANK` `web/src/storage/pools.ts::poolLocation` | `web/src/storage/PoolsPage.test.tsx` `web/src/storage/pools.test.ts` | 시험 |
| 웹은 새 풀의 종류를 권하고 베껴 만들 때 자리는 비운다 | `web/src/storage/kinds/kinds.ts::recommend` `web/src/storage/kinds/KindGuide.tsx::KindGuide` `web/src/storage/create/pool.ts::poolFormFrom` `web/src/storage/kinds/kinds.ts::TABLE` | `web/src/storage/create/pool.test.ts` `web/src/storage/kinds/kinds.test.ts` `web/src/storage/kinds/KindGuide.test.tsx` `web/src/storage/PoolsPage.test.tsx` | 시험 |
| Terraform은 풀을 읽기만 한다 | `terraform/internal/datasources/datasources.go::storagePool` `terraform/internal/datasources/datasources.go::poolModel` | `terraform/internal/provider/acc_test.go::TestAccDataSources` | 시험 |
| 선언형 적용은 풀의 바꿀 수 있는 칸만 바꾼다 | `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::PoolAdapter` `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::fixed_backend` | `crates/orbivisor-api/tests/pools_nvme.rs::declarative_keeps_nvme_keys_by_reference` `crates/orbivisor-api/tests/declarative.rs::pools_terraform_labels_and_single_deletes` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 공유 폴더의 풀 삭제 제한과 NFS 4.1 기본값·재시도를 대조했다. 기본 옵션 뒤에 붙은 `vers=4.1` 접두사만 검사해 명시한 버전도 재시도 때 빠질 수 있다. 실제 NFS 서버와의 협상은 미확인이다.

- [Q-2028 모의 재현](../../reviews/419a61f6/reproduction.md#q-2028) · `pool_mount_points`가 반환하는 경로 집합은 NFS와 CephFS를 구별하지 않는다. `check_pool_root_with`는 풀의 경로에 다른 종류가 마운트되어도 통과시킨다. 실제 볼륨에 쓰는 시험은 하지 않았다.

- **계보**:
  - 계획 194 1부에서 CephFS 공유 파일 풀과 커널 마운트를 추가했다(`docs/superpowers/specs/2026-12-30-plan194-cephfs-shares-design.md` 제2.2절).
  - 계획 192(`docs/superpowers/specs/2026-12-30-plan192-storage-balance-design.md` 제5절)에서 균형 보기와 설정 진입점을 추가했다.
  - 계획 2가 디렉터리 풀과 볼륨을 만들었다. 계획 15(설계 `docs/superpowers/specs/2026-10-28-shared-storage-nfs-design.md`)가 백엔드 구조와
    NFS, 노드가 알리는 풀 상태를 더했다.
  - 계획 16(LVM-thin)·17(ZFS)·18(Ceph RBD)이 블록 백엔드를 하나씩 더했다. 계획 21이 디렉터리 풀의 `shared` 바꾸기를, 계획 116이 웹의 스토리지
    종류 안내를 더했다.
  - 계획 181(`docs/superpowers/specs/2026-12-28-plan181-san-connect-design.md` §3·§5)이 공유 LVM 풀에 NVMe/TCP 접속과 인증 변경을 더했다.
- **실기 확인**: 계획 15~18·21에서 "실기"·"미확인"으로 찾아 "실기 미확인"이라고 밝힌 동작은 없었다(통독하지는 않았다). 계획 15~18은 실제
  NFS·LVM·ZFS·Ceph 시험을 Linux CI에서 돌린다고 적었다. 이 스펙을 쓰며 시험을 돌리지는 않았다.
- **문서와 코드의 차이**:
  - `docs/superpowers/plans/2026-12-30-plan194-cephfs-1.md`의 풀 이름 시험안은 64자까지 허용한다. 실제 `valid_ceph_name`은 파일 시스템 이름과 사용자 모두 63자까지 받고 첫 글자 `-`도 막는다.
  - `docs/guide/storage.md` 풀 종류 표 — 디렉터리·NFS·CephFS 풀의 형식이 `qcow2`다 — 코드(`crates/orbivisor-types/src/storage.rs::pool_formats`)는
    `qcow2`와 `raw`를 받고 기본이 `qcow2`다(같은 안내서의 본문은 둘 다 적었다).
  - 웹 종류 안내(`web/src/storage/kinds/i18n/ko.json`) — 디렉터리·NFS·CephFS의 형식을 `qcow2`로만 보인다 — 위와 같이 코드는 `raw`도 받는다.
  - 같은 안내서 — 풀을 "만들거나 지우면" 곧바로 확인한다 — 코드는 풀을 바꿔도 곧바로 확인한다.
  - `docs/guide/storage.md#lvm-thin-풀` — 가져오기에서 `format`을 생략하면 LVM-thin은 raw, "그 밖은 qcow2"다 — 코드
    (`crates/orbivisor-types/src/storage.rs::default_pool_format`)는 ZFS·RBD도 raw로 정한다.
  - `docs/guide/folders.md` 권한 표 — `storage.config`가 "풀 만들기·바꾸기"다 — 만들기에는 루트 `cluster.admin`도 들고, 풀 지우기도 이 권한이다.
  - `docs/guide/folders.md` "노드 자원" 항목 — 폴더의 `storage.config`로는 풀의 `backups` 바꾸기와 지우기만 한다 — 코드(`patch_pool`)는
    `wipe_on_delete` 올리기도 받는다.
  - `docs/superpowers/specs/2026-10-28-shared-storage-nfs-design.md` §3 — 옵션이 없으면 `nosuid,nodev,noexec`만 쓴다 — 코드는 `retry=0`도 붙인다
    (같은 문서 §5는 맞다). §10 — 풀을 바꾸는 API가 없다 — 지금은 `PATCH /storage-pools/{key}`가 있다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS에서 `conf` 오류, `shared`를 넣은 변경, 마운트 재시도 간격과 실제 키링 사용, 디스크 사용 중 언마운트 보류, `data_bytes` 생략과 마운트가 풀린 뒤 볼륨 열기는 코드로 확인했다. 웹에서 종류를 숨기거나 선택을 유지하는 조건, 설정 탭의 백업 스위치, 비교표의 개별 값은 직접 단언하는 시험을 찾지 못했다.
  - 백엔드 값은 만들 때 검사한다: "없는 노드".
  - 만들기는 클러스터 관리자가, 바꾸기와 지우기는 그 풀의 storage.config로 한다: "폴더를 적지 않은 위임 사용자"(시험은 다른 종류의 리소스로
    `folder_required`를 본다), 위임 사용자의 풀 지우기 204, NVMe 접속 변경의 추가 권한.
  - 읽을 수 있는 풀만 보인다: 읽을 수 없는 풀 하나를 조회한 404(시험은 VM·네트워크의 404와 풀의 목록만 본다).
  - 바꾸기는 정한 칸만 받는다: "If-Match 없이 겹친 바꾸기".
  - 볼륨을 다른 노드에서 쓰는 풀은 로컬로 되돌리지 않는다: "쓰는 사이에 VM이 옮겨 갔다".
  - 백업 풀 표시는 파일 풀에만 하고 백업이 남은 동안 지킨다: "잠금 정책이 있는 백업 풀"(시험은 값 검사 함수만 본다).
  - 내용이 남은 풀은 지우지 않는다: 백업 저장소가 남은 풀, "빈 풀"에서 바깥 저장소를 건드리지 않는 것, "백업 작업만 가리키는 풀",
    "If-Match가 다른 지우기".
  - 노드는 쓸 수 있는 풀마다 상태를 알린다: 위트니스가 상태를 알리지 않는 것.
  - 파일 풀은 쓰기가 되어야 준비된다: 디렉터리 풀의 `pool directory not responding`(시험은 NFS·CephFS만 본다), 가져오기 폴더 읽기도 같은 10초에
    드는 것.
  - NFS·CephFS 마운트는 setuid·장치·실행을 허용하지 않는다: `retry=5`를 뒤에 붙이는 것.
  - 쓰지 않게 된 NFS·CephFS 풀은 쓰는 VM이 없을 때 언마운트한다: "orbivisord를 멈춘다".
  - Linux가 아닌 노드는 디렉터리 풀만 쓴다: VM 끄기는 NFS만 상태까지 보는 시험이 있고, Linux가 아닌 곳에서만 돈다.
  - 작은 용량 변화는 노드 상태를 다시 쓰지 않는다: "자료 크기를 적는 풀"에서 5분 간격, 공유 디렉터리 풀을 재지 않는 것, 하드 링크.
  - 마운트되지 않았거나 응답하지 않는 파일 풀의 작업은 다시 시도할 오류로 끝난다: 30초라는 값(시험은 짧은 제한으로 본다).
  - 풀 사용률이 문턱을 넘으면 경보가 울린다: 공유 풀을 노드 하나만 판정하는 것, "준비되지 않은 로컬 풀"의 준비되지 않은 쪽.
  - CLI로 풀을 만들 때 종류를 하나만 고른다: NFS 풀에서 `shared`를 보내지 않는 것, "NVMe/TCP 접속을 지정한다".
  - CLI는 노드마다 풀이 준비됐는지 보인다: `pool delete`, "JSON 출력", "NVMe/TCP 경로 조회와 변경".
  - 웹 화면은 할 수 있는 동작만 보인다: "균형 조회 권한이 없다", "지우기 방법을 모르는 노드가 있다"의 설정 탭 쪽.
  - 웹은 새 풀의 종류를 권하고 베껴 만들 때 자리는 비운다: "비슷하게 만들기"의 NFS가 아닌 종류.
  - Terraform은 풀을 읽기만 한다: "없는 풀", null인 `backup_lock_days`.
  - 선언형 적용은 풀의 바꿀 수 있는 칸만 바꾼다: `nodes`가 다른 매니페스트.
- **다루지 않는 것**:
  - Ceph 파일 시스템·MDS 만들기 — `ceph-fs`. VM 공유 폴더의 생성과 연결은 `shared-folders`에서 다룬다.
  - 그룹 설정, 추천 및 자동 이동 — `storage-balance`
  - NVMe/TCP 대상 검사·접속·인증, LUN 찾기와 공유 VG 만들기, 경로 경보 — `san-connect`
  - 공유 LVM의 준비·iSCSI·CHAP·잠금과 `pool get`의 iSCSI·VG 열 — `shared-lvm`
  - 볼륨 만들기, `wipe_on_delete`가 실제로 지우는 방식, 볼륨 Task의 노드 고르기 — `volumes`
  - 기능 `volume-wipe`를 모르는 노드가 있으면 `none`이 아닌 `wipe_on_delete`를 409 `cluster_upgrading`으로 거절하는 것 — `volumes`
  - 가져오기 폴더 — `pool-import-folder`. 디스크 옮기기 — `volume-move`. 스냅샷 — `vm-snapshots`·`volume-snapshots`
  - `backup_lock_days` 정책을 켜고 늘리는 규칙 — `backup-locks`. 백업 작업의 실행과 거절 — `backup-jobs`
  - 디스크를 함께 쓰는 풀의 용량 묶기 — `capacity`. 풀 성능 기록 — `metrics-history`
  - Ceph 설치와 Ceph 풀 만들기 — `ceph-setup`·`ceph-pools`. 클러스터 사이의 같은 저장소 판정 — `fleet-incoming`
  - 폴더 — `folders`, 목록의 `--folder`·`--recursive` 거르기(여러 종류가 같은 코드를 쓴다) — `folder-members`
  - 매니페스트와 계획의 공통 규칙 — `declarative-apply`. 규칙과 알림의 공통 동작 — `alert-rules`·`alerts`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심. `crates/orbivisord/src/pools.rs::step`과 `crates/orbivisor-driver/src/storage.rs::check_pool_root_with`는 `pool_mount_points`가 모은 경로만 본다. CephFS 풀 위치에 잘못 연결된 NFS도 쓰기 확인을 통과할 수 있고, 반대도 같다. 이 경우 기대한 저장소와 다른 곳에 쓸 우려가 있다.
  - 결함 의심(대장 `Q-531`, 주인은 `local-disk-migration`): 마이그레이션이 디스크를 복사하는 동안 대상 풀의 기록을 지울 수 있다. 지금 동작 — 풀 지우기는 볼륨 기록의 풀만
    보는데 복사 중인 볼륨은 아직 원본 풀을 가리킨다. 확정되면 볼륨이 없는 풀을 가리키고 되돌리면 사본이 남는다. 앵커 — `crates/orbivisor-api/src/resources.rs::delete_pool`.
  - 결함 의심: 풀 리소스의 `status.total_bytes`·`status.available_bytes`가 늘 비어 있는데 두 곳이 이 칸을 용량으로 내보인다. NFS 설계 §3은 이 칸을
    비워 두고 노드별 값을 기준으로 삼기로 했고, 이 칸을 쓰는 코드도 없다. 그래서 Terraform `data.orbivisor_storage_pool`의
    `total_bytes`·`available_bytes`는 늘 null이고, 인벤토리의 풀에는 용량이 나오지 않는다.
    `terraform/internal/datasources/datasources.go::poolModel`, `crates/orbivisor-types/src/storage.rs::StoragePoolStatus`,
    `crates/orbivisor-api/src/inventory.rs`.
  - 결함 의심: 공유 풀을 로컬로 바꿀 때 라이브 마이그레이션 Task만 보고 꺼진 VM 옮기기(`vm-move-cold`) Task와 CD-ROM에 넣은 ISO는 보지 않는다.
    옮기는 중이거나 ISO를 다른 노드에서 쓰는 풀이 로컬이 될 수 있어 보인다. `crates/orbivisor-api/src/resources.rs::check_pool_local`.
  - 결함 의심: 멈춘 디렉터리 풀 확인에 앞 상태가 없으면 디렉터리 풀인데도 `nfs server not responding`으로 적는다. 보통은 처음 멈췄을 때 적은
    상태가 남아 있어, 그 상태를 노드에 쓰지 못했을 때 정도로 드물다. `crates/orbivisord/src/pools.rs::tick`.
  - 결함 의심: NFS·CephFS 풀을 언마운트해도 되는지 볼 때 `migrating`인 VM과 CD-ROM에 넣은 ISO를 세지 않는다. 다른 코드(지표·OVN)는 `migrating`도 도는
    VM으로 본다. `umount`를 `-f` 없이 부르므로 파일이 열려 있으면 실패하고 다시 시도할 것으로 보인다.
    `crates/orbivisord/src/pools.rs::busy_pool_dirs`.
  - 결함 의심: RBD 풀 확인에서 `ceph fsid`가 오류로 끝나면 준비됨이지만, 멈추면 `rbd ls`와 `ceph df`가 성공했어도 10초 뒤 `rbd timed out`이다.
    주석은 fsid를 읽지 못해도 준비됐다고 한다. `crates/orbivisord/src/pools.rs::spawn_rbd_check`.
  - 결함 의심: 풀 지우기와 볼륨 만들기가 겹치면 풀이 없는 볼륨이 남을 수 있어 보인다. 지우기는 볼륨 목록을 본 뒤 지우고, 만들기는 볼륨을 쓴 뒤
    풀이 남았는지 다시 보지 않는다. 만들기 Task가 돌기 전에 풀이 사라졌으면 Task가 실패하며 볼륨을 치우므로 틈은 좁다.
    `crates/orbivisor-api/src/resources.rs::delete_pool`, `crates/orbivisor-api/src/volumes.rs::create_volume`.
  - 결함 의심: 웹의 설정 탭은 `cluster.admin`이 없는 사용자에게도 지우기 방법을 낮추는 값을 고르게 하고, 고르면 서버가 403으로 거절한다. 같은
    탭의 공유 스위치는 관리자에게만 보인다. `web/src/storage/PoolSheet.tsx::PoolSettings`.
  - 의문: "도는 VM이 있다"의 앞 상태(풀이 이 노드를 더는 허용하지 않음)는 `nodes`를 바꾸는 API가 없어 지금은 만들 수 없다. 시험은 저장소에 직접
    써서 만든다. 실제로 언마운트하는 때는 풀을 지웠을 때다.
  - 뺀 노드의 로컬 풀에 남은 VM 내보내기는 지울 수 없어 그 풀도 지울 수 없다(대장 `Q-1146`, 주인은 `vm-export`).
  - 의문: VM 내보내기가 남은 풀은 지울 수 없지만 `shared`는 바꿀 수 있다(`patch_pool`이 `check_no_exports`를 부르지 않는다). 의도인지 알 수 없다.
