# disk-encryption

> 기준 main `419a61f6` (2026-12-30) · 도메인 storage · 계보 계획 103, 177, 194 · 안내서 `docs/guide/encryption.md#암호화-vm볼륨-만들기`

## Purpose

디스크 암호화는 볼륨과 VM의 vTPM 상태를 저장 매체에 암호문으로 두고, 볼륨마다 다른 데이터 키(DEK)를 키 공급자의 키 암호화 키(KEK)로
감싸 클러스터 상태에 둔다. 저장 매체를 잃어도 데이터가 읽히지 않게 하려는 운영자가 만들 때 청하거나, 꺼진 VM을 암호화 VM으로
바꾸고 되돌린다.

## Requirements

### Requirement: 모든 노드가 기능을 알릴 때만 암호화를 받는다

API는 `disk-encryption`을 알리지 않은 노드가 하나라도 있으면 암호화 볼륨 만들기, 암호화 VM 만들기, VM의 암호화와 풀기를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 암호화 볼륨 만들기

- **GIVEN** 키 공급자 `main`이 있고 `disk-encryption`을 알리지 않은 노드가 있다
- **WHEN** `spec.encryption`을 `{}`로 `POST /volumes`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: VM 암호화와 풀기

- **GIVEN** 같은 클러스터에 꺼진 VM `v`가 있다
- **WHEN** `POST /vms/v/encrypt`나 `POST /vms/v/decrypt`를 부른다
- **THEN** 409 `cluster_upgrading`이고, VM이 켜져 있어도 이 거절이 먼저다

### Requirement: 만들기 요청은 공급자만 고르고 키는 서버가 만든다

API는 볼륨과 VM을 만들 때 `spec.encryption`으로 `{}`와 `{"provider": 이름}`만 받고, 서버가 정하는 칸이 있으면 400 `invalid_request`로
거절해야 한다(SHALL).

#### Scenario: 공급자를 고른 볼륨

- **WHEN** `spec.encryption`을 `{"provider": "main"}`으로 `POST /volumes`를 부른다
- **THEN** 202이고, 만들어진 볼륨의 `spec.encryption`에 `provider`와 서버가 정한 `kek_id`가 있다

#### Scenario: 서버가 정하는 칸을 적었다

- **WHEN** `spec.encryption`을 `{"provider": "main", "kek_id": "kek-x"}`로 `POST /volumes`를 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 암호화를 적지 않았다

- **WHEN** 출처(`source`)도 `spec.encryption`도 없이 `POST /volumes`를 부른다
- **THEN** 기본 공급자가 있어도 평문 볼륨이다

### Requirement: 공급자를 적지 않으면 기본 공급자를 쓴다

API는 공급자 이름이 없는 암호화 요청에 기본 키 공급자를 쓰고, 기본 공급자가 없으면 400 `no_key_provider`로, 적은 이름의 공급자가 없으면
400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 공급자가 하나도 없다

- **WHEN** `spec.encryption`을 `{}`로 `POST /volumes`를 부르거나, 꺼진 VM에 `{}`로 `POST /vms/{key}/encrypt`를 부른다
- **THEN** 400 `no_key_provider`이고 평문으로 만들지 않는다

#### Scenario: 없는 이름

- **WHEN** `spec.encryption`을 `{"provider": "nope"}`로 `POST /volumes`를 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 키 암호화 키를 얻지 못하면 암호화를 시작하지 않는다

API는 공급자의 지금 KEK가 이 노드에 없고 다른 노드나 KMS에서도 받지 못하면 암호화 볼륨·VM 만들기와 VM 암호화를 409
`kek_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 어느 노드에도 KEK가 없다

- **GIVEN** 내장 공급자 `local`의 KEK를 가진 온라인 노드가 없다
- **WHEN** 꺼진 VM에 `POST /vms/{key}/encrypt`를 부른다
- **THEN** 409 `kek_unavailable`이고 Task를 만들지 않는다

#### Scenario: 풀기는 KEK를 미리 보지 않는다

- **GIVEN** 암호화 VM `v`의 디스크를 감싼 KEK가 Task를 맡을 노드에 없다
- **WHEN** `POST /vms/v/decrypt`를 부른다
- **THEN** 202로 받고, Task는 `is not on this node yet`이 든 오류로 실패하며 VM은 옛 볼륨을 계속 쓴다

### Requirement: 만들기와 전환은 볼륨마다 새 데이터 키를 만들어 그 볼륨에 묶어 감싼다

API와 실행기는 볼륨·VM을 암호화로 만들거나 VM을 암호화할 때 새 볼륨과 그 VM마다 무작위 32바이트 DEK를 만들고, 그 id와 용도(`disk`·`tpm`)를
붙여 KEK로 AES-256-GCM 감싼 것만 스펙에 두어야 한다(SHALL).

#### Scenario: 감싼 키를 다른 곳에 옮겨 붙인다

- **GIVEN** 볼륨 A의 id와 용도 `disk`로 감싼 DEK가 있다
- **WHEN** 다른 볼륨의 id, 용도 `tpm`, 또는 다른 KEK로 푼다
- **THEN** 풀리지 않는다

#### Scenario: 저장된 기록

- **WHEN** 기본 공급자로 볼륨을 만든다
- **THEN** 클러스터 상태의 감싼 DEK를 노드의 KEK로 풀면 저장소가 LUKS 문구로 받은 값(DEK의 base64)과 같다

### Requirement: 감싼 데이터 키는 보기에 내지 않는다

API는 볼륨 목록과 조회, VM·VM 스냅샷·백업의 응답, watch 이벤트, 설정 이력에서 `encryption`의 `wrapped`와 `nonce`를 빼거나 가려야 한다(SHALL).

#### Scenario: 볼륨과 VM 보기

- **WHEN** 공급자 `main`으로 만든 암호화 볼륨이나 암호화 VM을 읽는다
- **THEN** `spec.encryption`은 `provider`와 `kek_id`뿐이다

#### Scenario: 풀 백업 보기

- **WHEN** 암호화 VM의 풀 백업을 `GET /backups/{key}`로 읽는다
- **THEN** `status.disks[].encryption`과 `spec.vm_spec.encryption`에 `wrapped`가 없다

### Requirement: 암호화 VM의 디스크는 모두 암호화 볼륨이다

API는 암호화 VM의 만들기·고치기·디스크 붙이기에서 평문 볼륨인 디스크가 하나라도 있으면 400 `disk_not_encrypted`로 거절해야 한다(SHALL).

#### Scenario: 평문 디스크로 만들기

- **WHEN** 평문 볼륨 `plain`을 디스크로, `spec.encryption`을 `{}`로 `POST /vms`를 부른다
- **THEN** 400 `disk_not_encrypted`이고 문구에 `plain`이 있다

#### Scenario: 평문 디스크 붙이기

- **WHEN** 암호화 VM `v1`에 `{"volume": "plain"}`으로 `POST /vms/v1/disks`를 부른다
- **THEN** 400 `disk_not_encrypted`다

#### Scenario: 막지 않는 조합

- **WHEN** 평문 VM에 암호화 볼륨을 붙이거나, 암호화 VM의 CD-ROM에 ISO를 넣는다
- **THEN** 이 규칙으로 거절하지 않는다

### Requirement: VM 고치기는 암호화 상태를 바꾸지 않는다

API는 `PUT /vms/{key}`에서 저장된 이중화 설정과 요청의 `spec.encryption`이 충돌하면 409 `ft_conflict`로 거절하고,
충돌 검사를 통과한 경우에는 저장된 암호화 값을 그대로 유지해야 한다(SHALL).

#### Scenario: 본문에서 암호화를 뺐다

- **GIVEN** 암호화 VM `v1`이 있다
- **WHEN** `spec`에서 `encryption`을 빼고 `PUT /vms/v1`을 부른다
- **THEN** 200이고 감싼 DEK까지 전과 같다

#### Scenario: 평문 VM에 암호화를 넣었다

- **GIVEN** 이중화를 설정하지 않은 평문 VM `web`이 있다
- **WHEN** 기존 스펙에 `"encryption": {}`만 더해 `PUT /vms/web`을 부른다
- **THEN** 200이고 VM은 평문으로 남는다

#### Scenario: 이중화한 평문 VM에 암호화를 넣었다

- **GIVEN** 평문 VM `web`에 `spec.ft`가 있고 모든 노드가 `vm-ft`를 알린다
- **WHEN** 기존 스펙에 `"encryption": {}`만 더해 `PUT /vms/web`을 부른다
- **THEN** 저장된 암호화 값을 복원하기 전에 409 `ft_conflict`로 거절하고 `details.conflicts`에 `encryption`이 들어 있다
- **AND** VM은 평문으로 남는다

### Requirement: 키가 준비된 노드에만 배치한다

스케줄러는 VM의 vTPM과 디스크 볼륨이 쓰는 KEK 가운데 하나라도 `status.crypto.ready_keks`에 없는 노드를 배치 후보에서 빼야 한다(SHALL).

#### Scenario: KEK를 알린 노드가 없다

- **GIVEN** 노드가 아직 `ready_keks`에 KEK를 알리지 않았다
- **WHEN** 암호화 볼륨을 쓰는 VM을 노드를 적지 않고 켜진 채 만든다
- **THEN** 만들지 않고, 까닭에 `does not have the key encryption key`가 있다

#### Scenario: KEK를 알린 뒤

- **WHEN** 노드가 `ready_keks`에 그 KEK를 알린 뒤 같은 요청을 보낸다
- **THEN** 201이고 `spec.node`가 그 노드다

### Requirement: 노드는 자기 키로 풀어 켜고 키가 없으면 기다린다

노드는 VM을 켤 때 자기가 가진 KEK로 디스크와 vTPM의 DEK를 풀고, KEK가 없으면 QEMU를 띄우지 않고 간격을 두고 다시 시도해야 한다(SHALL).

#### Scenario: 연결 복제 디스크

- **GIVEN** dir·nfs·cephfs 풀에 있는 암호화 연결 복제 디스크이고 그 기반도 암호화 볼륨이다
- **WHEN** VM을 켠다
- **THEN** 복제 볼륨의 층과 기반의 층에 저마다 자기 볼륨의 DEK를 풀어 넘긴다

#### Scenario: KEK가 아직 없다

- **WHEN** KEK가 없는 노드에서 암호화 VM을 켠다
- **THEN** `the key encryption key … is not on this node yet`로 켜지 않고, 켜기 실패로 세지 않은 채 다시 시도한다

#### Scenario: 감싼 키가 풀리지 않는다

- **WHEN** KEK는 있지만 감싼 DEK가 그 KEK로 풀리지 않는다
- **THEN** 다시 시도하지 않고 VM을 끈 상태로 두며 까닭을 남긴다

### Requirement: 암호화 볼륨은 LUKS로 만들어 평문을 매체에 남기지 않는다

드라이버는 qcow2 볼륨을 qcow2 내장 LUKS로, raw 볼륨을 QEMU의 `luks` 형식으로 만들어야 한다(SHALL).

#### Scenario: 파일 풀의 두 형식

- **GIVEN** 16 MiB 암호화 볼륨을 qcow2와 raw로 하나씩 만들었다
- **WHEN** 키를 붙여 표시 글을 쓴 뒤 볼륨 파일의 바이트를 읽는다
- **THEN** 표시 글이 평문으로 나오지 않는다
- **AND** 키 없이 열면 읽지 못하고, 키를 붙이면 쓴 내용이 읽힌다

### Requirement: 블록 볼륨은 LUKS 머리만큼 더 크게 만든다

드라이버는 블록 풀(LVM-thin·공유 LVM·ZFS·RBD)의 raw 암호화 볼륨을 LUKS 머리가 들 만큼 더 크게 만들어 게스트가 요청한 크기를 모두 쓰게 해야 한다(SHALL).

#### Scenario: LVM-thin의 1 GiB 암호화 볼륨

- **WHEN** LVM-thin 풀에 `size_bytes`가 1 GiB인 암호화 볼륨을 만든다
- **THEN** LV는 `qemu-img measure`가 알린 필요 크기(1 GiB + LUKS 머리) 이상이고, 게스트가 보는 크기는 LV에서 머리를 뺀 값이라 1 GiB 이상이다
- **AND** 머리를 쓰지 못하면 만든 LV를 지우고 실패한다

#### Scenario: ZFS의 1 GiB 암호화 볼륨

- **GIVEN** 노드의 QEMU가 알린 LUKS 머리가 2,068,480바이트다
- **WHEN** ZFS 풀에 `size_bytes`가 1 GiB인 암호화 볼륨을 만든다
- **THEN** zvol은 1 MiB 배수로 올린 1,026 MiB이고 게스트가 보는 크기는 1 GiB보다 28,672바이트 크다
- **AND** 볼륨 기록의 `size_bytes`도 게스트가 보는 크기로 바뀐다

#### Scenario: RBD의 암호화 볼륨

- **WHEN** RBD 풀에 암호화 볼륨을 만든다
- **THEN** QEMU가 이미지를 LUKS 머리와 함께 만들고, 실패하면 만들다 만 이미지를 지운다

### Requirement: QEMU 명령줄에 디스크 문구를 싣지 않는다

드라이버는 VM을 켤 때 암호화 디스크의 문구를 그때 새로 만든 실행 마스터 키로 봉한 값만 명령줄에 싣고, 마스터 키 파일은 0600으로 두었다가
QMP가 붙으면 지워야 한다(SHALL).

#### Scenario: 암호화 디스크가 있는 VM을 켠다

- **WHEN** qcow2와 raw 암호화 디스크를 가진 VM을 켠다
- **THEN** 명령줄에 `secret,id=master0`은 있지만 디스크 문구는 없다
- **AND** 켜진 뒤 실행 디렉터리에 `master.key`가 없다

#### Scenario: 켜진 VM에 암호화 디스크를 붙인다

- **WHEN** 도는 VM에 암호화 볼륨을 붙인다
- **THEN** 문구는 마스터 키로 봉하지 않고(`format`이 `raw`) QMP `object-add`의 `secret` 객체로 넘기며, 디스크 노드는 그 객체를 `key-secret`으로 연다

### Requirement: 이미지 도구에는 문구를 비밀 파일로 넘긴다

드라이버는 `qemu-img`와 `qemu-nbd`에 문구를 0700 디렉터리의 0600 파일로만 넘기고 쓴 뒤 그 파일을 지워야 한다(SHALL).

#### Scenario: 암호화 볼륨 만들기 명령

- **WHEN** `qemu-img create`로 암호화 볼륨을 만든다
- **THEN** 인자는 `--object secret,id=sec0,file=…,format=raw`이고 문구가 들어 있지 않다
- **AND** 끝나면 비밀 파일이 없다

### Requirement: 암호화 디스크로 켠 VM의 옛 블록 사본은 실행 디렉터리에 둔다

드라이버는 암호화 디스크를 하나라도 가지고 켠 VM을 백업하거나 복제할 때 게스트가 덮어쓰는 블록의 옛 내용 사본을 노드의 상태 디렉터리가 아니라 그 VM의
실행 디렉터리에 두어야 한다(SHALL).

#### Scenario: 켜진 VM의 저장소 백업과 로컬 디스크 복제

- **GIVEN** 암호화 디스크를 가지고 켠 VM이고 `run_dir`은 기본값 `/run/orbivisor`다
- **WHEN** 백업 저장소로 백업하거나 로컬 디스크 복제를 하는 동안 게스트가 블록을 덮어쓴다
- **THEN** 옛 블록 사본은 `/run/orbivisor` 아래 그 VM의 실행 디렉터리에 생긴다

#### Scenario: 암호화 디스크 없이 켠 VM

- **WHEN** 평문 디스크만으로 켠 VM을 같은 방법으로 백업한다
- **THEN** 옛 블록 사본은 그 VM의 상태 디렉터리에 생긴다

### Requirement: 암호화 VM의 vTPM 상태는 그 VM의 키로 암호화한다

드라이버는 암호화 VM의 swtpm을 AES-256-CBC 상태 키와 함께 띄우고 그 키를 명령줄이 아니라 파일 서술자로 넘겨야 한다(SHALL).

#### Scenario: 암호화 VM과 평문 VM

- **WHEN** vTPM이 있는 암호화 VM을 켠다
- **THEN** swtpm 인자에 `--key fd=<번호>,mode=aes-256-cbc,format=binary,remove=true`가 있다
- **AND** 평문 VM이면 `--key`가 없고 다른 인자는 같다

### Requirement: 꺼진 일반 VM만 암호화 상태를 바꾼다

API는 `POST /vms/{key}/encrypt`와 `POST /vms/{key}/decrypt`에서 템플릿이면 400 `invalid_request`로, 꺼져 있지 않으면 409 `vm_running`으로,
전원, 라이브 마이그레이션, 클러스터 사이 옮기기, 스냅샷 만들기·되돌리기, VM 복제, 백업이 끝나지 않았으면 409 `vm_busy`로 거절해야 한다(SHALL).

#### Scenario: 켜진 VM

- **WHEN** 도는 VM에 `POST /vms/{key}/encrypt`를 부른다
- **THEN** 409 `vm_running`이다

#### Scenario: 다른 작업이 끝나지 않았다

- **WHEN** 꺼진 VM에 백업 Task가 남아 있을 때 암호화나 풀기를 부른다
- **THEN** 409 `vm_busy`다(내보내는 중이면 409 `vm_exporting`, 라이브 복원 중이면 409 `vm_restoring`)

#### Scenario: 템플릿

- **WHEN** 템플릿에 암호화를 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 받은 뒤 켜진 VM

- **WHEN** 202로 받은 Task가 시작할 때 VM이 꺼져 있지 않다
- **THEN** Task는 `VM is running; stop it first`로 실패하고 디스크는 그대로다

#### Scenario: 컨테이너와 도구 설치 중인 VM

- **WHEN** 다른 조건이 맞는 컨테이너 또는 `vm-template-tools`가 끝나지 않은 꺼진 VM에 암호화 요청을 보낸다
- **THEN** 컨테이너는 409 `container_unsupported`, 도구 설치 중인 VM은 409 `vm_busy`다

### Requirement: 스냅샷이 있는 VM은 바꾸지 않는다

API는 VM 스냅샷이 하나라도 있으면 암호화와 풀기를 409 `vm_has_snapshots`로 거절해야 한다(SHALL).

#### Scenario: 스냅샷이 하나 있다

- **GIVEN** 꺼진 암호화 VM `v`에 스냅샷 `s1`이 있다
- **WHEN** `POST /vms/v/decrypt`를 부른다
- **THEN** 409 `vm_has_snapshots`이고, `s1`을 지운 뒤 다시 부르면 202다

#### Scenario: 받은 뒤 스냅샷이 생겼다

- **WHEN** 202로 받은 전환 Task가 시작하기 전에 `POST /vms/v/snapshots`로 스냅샷을 만든다
- **THEN** 전환 Task는 `VM has snapshots; delete them first`로 실패하고 디스크는 그대로다

### Requirement: 이미 그 상태인 VM은 다시 바꾸지 않는다

API는 암호화 VM의 암호화를 409 `vm_encrypted`로, 평문 VM의 풀기를 409 `vm_not_encrypted`로 거절해야 한다(SHALL).

#### Scenario: 거듭 부르기

- **WHEN** 암호화가 끝난 VM에 `POST /vms/{key}/encrypt`를, 평문 VM에 `POST /vms/{key}/decrypt`를 부른다
- **THEN** 차례로 409 `vm_encrypted`, 409 `vm_not_encrypted`다

#### Scenario: 앞 Task가 끝나기 전에 또 청했다

- **GIVEN** 앞선 `vm-encrypt` Task가 아직 끝나지 않아 둘째 요청도 202로 받았다
- **WHEN** 앞 Task가 성공한 뒤 둘째 Task가 돈다
- **THEN** 둘째 Task는 아무것도 바꾸지 않고 성공한다

### Requirement: 강화 VM은 풀지 않는다

API는 `hardened`인 VM의 풀기를 400 `hardened_requires`로 거절해야 한다(SHALL).

#### Scenario: 강화 VM 풀기

- **GIVEN** 강화 VM `v1`은 암호화 VM이다
- **WHEN** `POST /vms/v1/decrypt`를 부른다
- **THEN** 400 `hardened_requires`이고 `details.missing`은 `["encryption"]`이다

### Requirement: 전환은 VM 설정 권한으로 Task를 만든다

API는 VM의 `vm.config` 권한이 있는 요청에만 `vm-encrypt`나 `vm-decrypt` Task를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 읽기만 할 수 있는 사용자

- **WHEN** `viewer` 역할의 사용자가 `POST /vms/v/encrypt`를 부른다
- **THEN** 403이다

#### Scenario: 받은 요청

- **WHEN** 관리자가 꺼진 평문 VM `v`에 `{}`로 암호화를 부른다
- **THEN** 202이고 답은 VM의 `spec.node`, 없으면 `status.node`에 배정한 Task다(그 노드가 온라인인지는 보지 않는다)
- **AND** 감사 로그의 설명은 `vm encrypt v provider <공급자>`다(풀기는 `vm decrypt v`)

#### Scenario: 노드가 정해지지 않은 VM

- **GIVEN** VM의 `spec.node`와 `status.node`가 모두 없다
- **WHEN** 암호화나 풀기를 부른다
- **THEN** 첫 디스크의 풀이 공유 풀이면 그 풀을 쓸 수 있는 노드에, 아니면 그 볼륨을 만든 노드에 Task를 배정한다

### Requirement: 디스크마다 같은 풀의 새 볼륨으로 바꿔 끼운다

실행기는 상태를 바꿀 디스크마다 같은 풀에 옛 볼륨과 형식이 같고 그 크기를 모두 담는 새 볼륨을 만들어 내용을 복사하고, VM의 디스크를 새 볼륨으로
바꿔 끼운 뒤 옛 볼륨을 지워야 한다(SHALL).

#### Scenario: 암호화한 뒤 푼다

- **GIVEN** 꺼진 평문 VM `v`의 디스크가 볼륨 `d`다
- **WHEN** 암호화한 뒤 스냅샷 없이 다시 푼다
- **THEN** 디스크는 암호화 볼륨 `d-enc`가 되고 `d`는 없어지며, 푼 뒤에는 평문 볼륨 `d-enc-plain`이 된다
- **AND** VM의 `spec.encryption`은 암호화 뒤에 생기고 푼 뒤에 없어진다

#### Scenario: 이미 암호화 볼륨인 디스크

- **GIVEN** 평문 VM의 디스크 둘 가운데 하나가 이미 암호화 볼륨이다
- **WHEN** VM을 암호화한다
- **THEN** 평문 디스크만 새 볼륨으로 바뀌고, 암호화 볼륨은 키까지 그대로 쓴다

#### Scenario: 옛 볼륨을 지우지 못했다

- **WHEN** 바꿔 끼운 뒤 옛 볼륨 지우기가 실패한다
- **THEN** Task는 성공하고 옛 볼륨은 붙지 않은 채 남는다

#### Scenario: 새 볼륨의 이름과 레이블

- **GIVEN** 레이블이 있는 디스크 볼륨 `d`를 가진 VM이 있고, 볼륨 `d-enc`도 이미 있다
- **WHEN** VM을 암호화한다
- **THEN** 새 볼륨은 `d-enc-2`이고 `d`의 레이블을 그대로 가진다
- **AND** 이름이 63자를 넘으면 앞부분을 잘라 63자 안으로 맞춘다

#### Scenario: 옛 볼륨의 남은 데이터

- **GIVEN** 풀의 `wipe_on_delete`가 `zero`다
- **WHEN** 암호화가 옛 평문 볼륨을 지운다
- **THEN** 내용을 0으로 덮은 뒤 지우고 감사 `volume.wiped`를 남긴다
- **AND** `none`이면 덮지 않고 지우지만, 풀기가 지우는 옛 암호화 볼륨은 `none`이어도 LUKS 머리를 없앤 뒤 지운다

### Requirement: 연결 복제 디스크는 바꾸지 않는다

실행기는 상태를 바꿀 디스크가 연결 복제이면 Task를 실패시켜야 한다(SHALL).

#### Scenario: 연결 복제로 배포한 VM

- **WHEN** 연결 복제 디스크 `web-root`를 가진 VM의 암호화 요청이 202로 받아져 Task가 돈다
- **THEN** Task는 `volume "web-root" is a linked clone; flatten it first`로 실패하고 VM은 그대로다

### Requirement: vTPM 상태도 새 키로 바꿔 쓴다

실행기는 기록된 TPM 상태가 있는 VM을 전환할 때 그 상태를 새 키(풀기는 평문)로 바꿔 쓰고, 새 해시와 이 노드를 VM status에 기록하고 옛 키의
사본 기록을 비워야 한다(SHALL).

#### Scenario: TPM 상태가 있다

- **GIVEN** `status.tpm_sha256`이 있는 꺼진 평문 VM이다
- **WHEN** 암호화한다
- **THEN** 상태 파일이 새 키의 것으로 바뀌고 `tpm_sha256`은 새 파일의 해시, `tpm_node`는 Task를 돈 노드, `firmware_copies`는 빈 배열이다

#### Scenario: 한 번도 켜지 않았다

- **GIVEN** `spec.tpm`은 참이지만 `status.tpm_sha256`이 없다
- **WHEN** 암호화한다
- **THEN** 성공하고 상태 바꾸기를 부르지 않는다

#### Scenario: 상태를 가져오지 못한다

- **GIVEN** `status.tpm_sha256`의 상태가 Task를 맡은 노드에 없고, 그것을 가진 노드가 모두 오프라인이다
- **WHEN** 전환 Task가 돈다
- **THEN** 새 볼륨을 만들기 전에 실패한다

### Requirement: 실패한 전환은 VM을 전대로 둔다

실행기는 디스크를 바꿔 끼우기 전에 전환이 오류나 시간 초과로 실패하면 VM 스펙과 옛 볼륨을 그대로 두고 새로 만든 볼륨을 지워야 한다(SHALL).

#### Scenario: 둘째 디스크 복사가 실패한다

- **GIVEN** 디스크 둘 가운데 첫째의 복사가 끝났다
- **WHEN** 둘째의 복사가 실패한다
- **THEN** Task는 `cannot convert volume "<이름>":`으로 시작하는 오류로 실패한다
- **AND** 새 볼륨 둘을 지우고 VM은 옛 볼륨을 계속 가리킨다

#### Scenario: 복사 중에 orbivisord가 다시 시작했다

- **WHEN** 복사하던 노드의 orbivisord가 다시 시작한다
- **THEN** Task는 실패로 끝나고, 준비되지 않은 새 볼륨은 그 노드가 시작하며 지운다

#### Scenario: 바꿔 끼우려는데 VM이 켜져 있다

- **GIVEN** 디스크를 모두 복사하고 vTPM 상태를 새 키로 바꿔 썼다
- **WHEN** VM 스펙을 쓰려 할 때 VM이 꺼져 있지 않다
- **THEN** Task는 `VM was started again`으로 실패하고, vTPM 상태를 옛 키로 되돌려 쓰며 새 볼륨을 지운다

### Requirement: 전환이 끝나기 전에는 VM을 켜지 않는다

API는 `vm-encrypt`나 `vm-decrypt` Task가 끝나지 않은 VM의 켜기·재시작과 `spec.power`를 `running`으로 바꾸는 고치기를 409 `vm_busy`로 거절해야 한다(SHALL).

#### Scenario: 복사 중에 켠다

- **WHEN** `vm-encrypt`가 도는 VM에 `POST /vms/{key}/actions/start`를 부른다
- **THEN** 409 `vm_busy`다

### Requirement: CLI는 같은 요청을 보내고 끝까지 기다린다

CLI는 `vm encrypt`와 `vm decrypt`로 전환을 청하고 `--no-wait`이 없으면 Task가 끝날 때까지 기다려야 한다(SHALL).

#### Scenario: 기다리지 않는다

- **WHEN** `orbivisorctl vm encrypt web --provider kms --no-wait`를 부른다
- **THEN** `{"provider": "kms"}`로 `POST /vms/web/encrypt`를 보내고 `vm web: encrypt task <id>`를 찍는다
- **AND** `--provider`가 없으면 본문이 `{}`이고, `vm decrypt`는 본문이 없다

#### Scenario: 만들 때 암호화

- **WHEN** `volume create`나 `vm create`에 `--encrypt` 또는 `--encrypt=kms`를 준다
- **THEN** `spec.encryption`은 차례로 `{}`, `{"provider": "kms"}`다

#### Scenario: 15분 안에 끝나지 않는다

- **WHEN** 기다리는 Task가 15분 안에 끝나지 않는다
- **THEN** CLI는 `did not finish in 15 minutes` 오류로 끝난다

### Requirement: 웹은 바꿀 수 없는 VM의 전환을 막는다

웹 화면은 암호화·암호화 풀기 대화상자에서 VM이 켜져 있거나 스냅샷이 있거나 암호화할 공급자가 없으면 까닭을 보이고 확인 단추를 막아야 한다(SHALL).

#### Scenario: 켜진 VM

- **WHEN** 켜진 VM의 암호화 대화상자가 열린다
- **THEN** 끄라는 까닭이 보이고 확인 단추를 누를 수 없다

#### Scenario: 메뉴에 보이는 항목

- **WHEN** 꺼진 VM의 메뉴를 연다
- **THEN** 암호화 VM이면 암호화 풀기, 평문 VM이면 모든 노드가 `disk-encryption`을 알릴 때만 암호화가 보인다
- **AND** 템플릿에는 둘 다 없다

#### Scenario: 컨테이너

- **WHEN** 암호화 항목을 볼 권한으로 꺼진 컨테이너의 메뉴를 연다
- **THEN** 지원하지 않는다는 까닭과 함께 암호화 전환을 막는다

### Requirement: 웹은 등록된 키 공급자에서 고르게 한다

웹 화면은 VM 암호화 대화상자와 볼륨 만들기 카드에서 등록된 키 공급자를 고르게 하고 고른 공급자를 만들기·암호화 요청에 실어야 한다(SHALL).

#### Scenario: 대화상자의 공급자가 둘이다

- **GIVEN** 공급자 `local`(기본)과 `kms`가 있다
- **WHEN** 꺼진 VM의 암호화 대화상자에서 `kms`를 고르고 확인한다
- **THEN** 고르기 칸은 처음에 `local`이고, 요청 본문은 `{"provider": "kms"}`다
- **AND** 공급자가 하나뿐이면 고르기 칸 없이 그 이름을 보낸다

#### Scenario: 볼륨 만들기 카드

- **GIVEN** 모든 노드가 `disk-encryption`을 알리고 키 공급자가 있다
- **WHEN** 원본 없이 새 볼륨을 만드는 카드를 연다
- **THEN** "암호화" 칩의 처음 값은 평문이고, 기본 공급자를 고르면 `spec.encryption`은 `{}`, 다른 공급자를 고르면 `{"provider": 이름}`이다
- **AND** 공급자가 없거나 원본에서 복사하는 카드에는 칩이 없다

### Requirement: 웹은 암호화한 VM과 볼륨에 자물쇠 칩을 보인다

웹 화면은 VM 목록과 VM 머리, 볼륨 목록에서 `spec.encryption`이 있는 것에만 "암호화" 칩을 보여야 한다(SHALL).

#### Scenario: 볼륨 목록

- **GIVEN** 공급자 `local`로 암호화한 볼륨과 평문 볼륨이 있다
- **WHEN** 볼륨 목록을 연다
- **THEN** 암호화한 볼륨의 줄에만 "암호화" 칩이 있고, 칩의 풍선에 `local`이 있다

#### Scenario: VM 목록과 VM 머리

- **WHEN** 암호화 VM이 있는 VM 목록이나 그 VM의 화면을 연다
- **THEN** 그 VM에 같은 칩이 보이고, 평문 VM에는 보이지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 기능을 알릴 때만 암호화를 받는다 | `crates/orbivisor-api/src/encryption.rs::fill` `crates/orbivisor-api/src/vm_encrypt.rs::check` `crates/orbivisor-types/src/node.rs::DISK_ENCRYPTION` | `crates/orbivisor-api/tests/encryption.rs::encrypted_creation_waits_for_every_node_to_know_disk_encryption` `crates/orbivisor-api/tests/encryption.rs::encrypt_needs_a_stopped_vm_and_a_key_provider` | 시험 |
| 만들기 요청은 공급자만 고르고 키는 서버가 만든다 | `crates/orbivisor-api/src/encryption.rs::fill` `crates/orbivisor-types/src/key_provider.rs::is_request` `crates/orbivisor-api/src/volumes.rs::create_volume` `crates/orbivisor-api/src/vms.rs::create_vm` | `crates/orbivisor-api/tests/encryption.rs::encrypted_volume_gets_its_own_wrapped_key_from_the_default_provider` | 시험 |
| 공급자를 적지 않으면 기본 공급자를 쓴다 | `crates/orbivisor-api/src/encryption.rs::provider` | `crates/orbivisor-api/tests/encryption.rs::encrypted_volume_gets_its_own_wrapped_key_from_the_default_provider` `crates/orbivisor-api/tests/encryption.rs::encrypt_needs_a_stopped_vm_and_a_key_provider` | 시험 |
| 키 암호화 키를 얻지 못하면 암호화를 시작하지 않는다 | `crates/orbivisor-api/src/encryption.rs::kek` `crates/orbivisor-api/src/vm_encrypt.rs::encrypt_vm` `crates/orbivisor-api/src/key_ring.rs::kek` `crates/orbivisor-api/src/tasks/encrypt.rs::copy_into` | — | 코드 |
| 만들기와 전환은 볼륨마다 새 데이터 키를 만들어 그 볼륨에 묶어 감싼다 | `crates/orbivisor-types/src/disk_key.rs::wrap` `crates/orbivisor-types/src/disk_key.rs::aad` `crates/orbivisor-api/src/encryption.rs::fresh` | `crates/orbivisor-types/src/disk_key.rs::wrong_kek_volume_or_purpose_fails` `crates/orbivisor-types/src/disk_key.rs::wrap_then_unwrap_gives_the_same_key` `crates/orbivisor-api/tests/encryption.rs::encrypted_volume_gets_its_own_wrapped_key_from_the_default_provider` | 시험 |
| 감싼 데이터 키는 보기에 내지 않는다 | `crates/orbivisor-types/src/key_provider.rs::redact` `crates/orbivisor-types/src/key_provider.rs::redact_encryption_json` `crates/orbivisor-api/src/vms.rs::mask_password` `crates/orbivisor-api/src/watch.rs::redact` `crates/orbivisor-api/src/watch.rs::public` `crates/orbivisor-types/src/history.rs::secret_paths` `crates/orbivisor-api/src/resources.rs::list_volumes` `crates/orbivisor-api/src/resources.rs::get_volume` `crates/orbivisor-api/src/snapshots.rs::mask_snapshot` `crates/orbivisor-api/src/backups.rs::mask_backup` | `crates/orbivisor-api/tests/encryption.rs::encrypted_volume_gets_its_own_wrapped_key_from_the_default_provider` `crates/orbivisor-api/tests/encryption.rs::encrypted_vm_takes_only_encrypted_disks_and_keeps_its_key_on_update` `crates/orbivisor-api/tests/backup_tasks.rs::encrypted_pool_backup_keeps_the_key_and_restores_with_a_new_one` `crates/orbivisor-types/src/history.rs::view_redaction_is_covered_by_history_mask` | 시험 |
| 암호화 VM의 디스크는 모두 암호화 볼륨이다 | `crates/orbivisor-api/src/vms.rs::check_encrypted_disks` | `crates/orbivisor-api/tests/encryption.rs::encrypted_vm_takes_only_encrypted_disks_and_keeps_its_key_on_update` | 시험 |
| VM 고치기는 암호화 상태를 바꾸지 않는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/ft_api.rs::check_conflicts` `crates/orbivisor-types/src/ft.rs::VmSpec::ft_conflicts` | `crates/orbivisor-api/tests/encryption.rs::encrypted_vm_takes_only_encrypted_disks_and_keeps_its_key_on_update` | 시험 |
| 키가 준비된 노드에만 배치한다 | `crates/orbivisor-api/src/scheduler.rs::missing_kek` `crates/orbivisor-api/src/scheduler.rs::base_fits` | `crates/orbivisor-api/tests/encryption.rs::nodes_without_the_key_encryption_key_are_not_chosen` | 시험 |
| 노드는 자기 키로 풀어 켜고 키가 없으면 기다린다 | `crates/orbivisor-reconciler/src/resolve.rs::unwrap_key` `crates/orbivisor-reconciler/src/resolve.rs::volume_secret` `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisor-reconciler/src/resolve.rs::secrets` | `crates/orbivisor-reconciler/tests/resolve.rs::encrypted_volumes_carry_their_unwrapped_passphrase` | 시험 |
| 암호화 볼륨은 LUKS로 만들어 평문을 매체에 남기지 않는다 | `crates/orbivisor-driver/src/storage/luks.rs::create_args` `crates/orbivisor-driver/src/storage.rs::create_encrypted_volume` | `crates/orbivisor-driver/tests/dir_storage.rs::encrypted_volumes_keep_no_plaintext_on_disk` `crates/orbivisor-driver/tests/qemu_driver.rs::encrypted_disks_open_with_sealed_secrets` | 시험 |
| 블록 볼륨은 LUKS 머리만큼 더 크게 만든다 | `crates/orbivisor-driver/src/storage/luks.rs::luks_device_bytes` `crates/orbivisor-driver/src/storage/lvm.rs::create_encrypted_volume` `crates/orbivisor-driver/src/storage/zfs.rs::create_encrypted_volume` `crates/orbivisor-driver/src/storage/lvm.rs::create_lv` `crates/orbivisor-driver/src/storage/zfs.rs::zvol_size` `crates/orbivisor-driver/src/storage/rbd.rs::create_encrypted_volume` `crates/orbivisor-api/src/tasks.rs::mark_ready` | — | 코드 (실기 미확인) |
| QEMU 명령줄에 디스크 문구를 싣지 않는다 | `crates/orbivisor-qemu/src/secret.rs::seal` `crates/orbivisor-driver/src/qemu.rs::write_master_key` `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-qemu/src/qmp.rs::add_secret` | `crates/orbivisor-driver/tests/qemu_driver.rs::encrypted_disks_open_with_sealed_secrets` `crates/orbivisor-qemu/src/cmdline.rs::encrypted_disks_take_sealed_secrets_per_layer` `crates/orbivisor-driver/src/qemu.rs::add_disk_opens_encrypted_volumes_with_a_secret` | 시험 |
| 이미지 도구에는 문구를 비밀 파일로 넘긴다 | `crates/orbivisor-driver/src/storage/luks.rs::SecretFile` | `crates/orbivisor-driver/src/storage/luks.rs::secret_file_is_private_and_removed_on_drop` `crates/orbivisor-driver/src/storage/luks.rs::create_and_open_options_name_the_secret_only` | 시험 |
| 암호화 디스크로 켠 VM의 옛 블록 사본은 실행 디렉터리에 둔다 | `crates/orbivisor-driver/src/qemu.rs::fleece_dir` `crates/orbivisor-driver/src/qemu.rs::launch` | — | 코드 |
| 암호화 VM의 vTPM 상태는 그 VM의 키로 암호화한다 | `crates/orbivisor-driver/src/tpm.rs::swtpm_args` `crates/orbivisor-reconciler/src/resolve.rs::unwrap_key` | `crates/orbivisor-driver/src/tpm.rs::encrypted_vm_passes_the_state_key_by_fd` | 시험 |
| 꺼진 일반 VM만 암호화 상태를 바꾼다 | `crates/orbivisor-api/src/vm_encrypt.rs::check` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_migration` `crates/orbivisor-api/src/tasks/encrypt.rs::run` `crates/orbivisor-api/src/containers.rs::refuse` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | — | 코드 |
| 스냅샷이 있는 VM은 바꾸지 않는다 | `crates/orbivisor-api/src/vm_encrypt.rs::check` `crates/orbivisor-api/src/snapshots.rs::count_snapshots` `crates/orbivisor-api/src/tasks/encrypt.rs::run` | `crates/orbivisor-api/tests/encryption.rs::encrypt_and_decrypt_move_the_disks_of_a_stopped_vm` | 시험 |
| 이미 그 상태인 VM은 다시 바꾸지 않는다 | `crates/orbivisor-api/src/vm_encrypt.rs::encrypt_vm` `crates/orbivisor-api/src/vm_encrypt.rs::decrypt_vm` `crates/orbivisor-api/src/tasks/encrypt.rs::run` | `crates/orbivisor-api/tests/encryption.rs::encrypt_and_decrypt_move_the_disks_of_a_stopped_vm` | 시험 |
| 강화 VM은 풀지 않는다 | `crates/orbivisor-api/src/vm_encrypt.rs::decrypt_vm` `crates/orbivisor-api/src/vms.rs::hardened_requires` | `crates/orbivisor-api/tests/hardened.rs::hardened_vm_keeps_its_requirements_until_hardened_is_off` | 시험 |
| 전환은 VM 설정 권한으로 Task를 만든다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/vm_encrypt.rs::encrypt_vm` `crates/orbivisor-api/src/snapshots.rs::vm_node` `crates/orbivisor-api/src/snapshots.rs::vm_placement` | `crates/orbivisor-api/tests/encryption.rs::encrypt_needs_a_stopped_vm_and_a_key_provider` `crates/orbivisor-api/tests/encryption.rs::encrypt_and_decrypt_move_the_disks_of_a_stopped_vm` | 시험 |
| 디스크마다 같은 풀의 새 볼륨으로 바꿔 끼운다 | `crates/orbivisor-api/src/tasks/encrypt.rs::run` `crates/orbivisor-api/src/tasks/encrypt.rs::copy_into` `crates/orbivisor-api/src/tasks/encrypt.rs::swap` `crates/orbivisor-api/src/tasks.rs::remove_volume_wiping` `crates/orbivisor-api/src/tasks/clone.rs::volume_name` `crates/orbivisor-api/src/tasks.rs::wipe_before_delete` | `crates/orbivisor-api/tests/encryption.rs::encrypt_and_decrypt_move_the_disks_of_a_stopped_vm` | 시험 |
| 연결 복제 디스크는 바꾸지 않는다 | `crates/orbivisor-api/src/tasks/encrypt.rs::run` | — | 코드 |
| vTPM 상태도 새 키로 바꿔 쓴다 | `crates/orbivisor-api/src/tasks/encrypt.rs::run` `crates/orbivisor-driver/src/tpm.rs::convert_state` `crates/orbivisor-api/src/tasks/firmware.rs::current_tpm` | `crates/orbivisor-api/tests/encryption.rs::encrypt_and_decrypt_convert_the_vtpm_state` `crates/orbivisor-api/tests/encryption.rs::a_vm_without_vtpm_state_converts_nothing` | 시험 |
| 실패한 전환은 VM을 전대로 둔다 | `crates/orbivisor-api/src/tasks/encrypt.rs::run` `crates/orbivisor-api/src/tasks/clone.rs::discard` `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks.rs::sweep_orphans` `crates/orbivisor-api/src/tasks/encrypt.rs::swap` | — | 코드 |
| 전환이 끝나기 전에는 VM을 켜지 않는다 | `crates/orbivisor-api/src/vm_firmware.rs::check_no_firmware_reset_task` `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/vms.rs::write_spec` | — | 코드 |
| CLI는 같은 요청을 보내고 끝까지 기다린다 | `crates/orbivisorctl/src/key_provider.rs::vm_crypt` `crates/orbivisorctl/src/key_provider.rs::EncryptArg` `crates/orbivisorctl/src/client.rs::wait_task` | `crates/orbivisorctl/src/key_provider.rs::vm_encrypt_and_decrypt` `crates/orbivisorctl/src/key_provider.rs::encrypt_arg` | 시험 |
| 웹은 바꿀 수 없는 VM의 전환을 막는다 | `web/src/vms/VmEncryptDialog.tsx::VmEncryptDialog` `web/src/vms/VmMenu.tsx::useEncryptItem` | `web/src/vms/VmEncryptDialog.test.tsx` | 시험 |
| 웹은 등록된 키 공급자에서 고르게 한다 | `web/src/vms/VmEncryptDialog.tsx::VmEncryptDialog` `web/src/encryption/model.ts::defaultProvider` `web/src/storage/create/VolumeCard.tsx::VolumeCard` | `web/src/vms/VmEncryptDialog.test.tsx` `web/src/storage/VolumesPage.test.tsx` | 시험 |
| 웹은 암호화한 VM과 볼륨에 자물쇠 칩을 보인다 | `web/src/encryption/LockChip.tsx::LockChip` `web/src/storage/VolumesPage.tsx` `web/src/vms/VmListPage.tsx` `web/src/vms/detail/VmHeader.tsx` | `web/src/storage/VolumesPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 194 1부에서 CephFS 연결 복제를 켤 때 기반 파일의 키도 따로 푼다.
  - 설계 `docs/superpowers/specs/2026-12-14-disk-encryption-design.md`와 계획 103이 키 계층, 암호화 볼륨·VM, 전환 Task를 만들었다.
    103-5의 실험실 고침이 전환할 때 vTPM 상태를 저장·불러오기로 바꿔 쓰게 했다.
  - 뒤 계획은 이웃 기능을 고쳤다: 계획 104(강화 VM은 암호화를 요구), 계획 127(지울 때 LUKS 머리 덮기), 계획 144(블록 풀로 암호화
    복사), 계획 145(암호화 볼륨 옮기기). 여기서는 계획 103의 문서만 찾아 읽었고 나머지는 코드 주석으로 알았다.
- **실기 확인**: 계획 103은 공유 LVM raw와 로컬 qcow2 디스크의 암호화 VM 켜기, vTPM VM의 암호화·풀기 뒤 켜기, KEK 없는 노드로의
  마이그레이션 거절을 실험실에서 확인했다. 공유 LVM raw 1 GiB 볼륨의 LV는 1 GiB + 4 MiB였다. 확인 못 했다고 적은 것은 HA의 노드 죽이기,
  ZFS·RBD의 암호화 볼륨 만들기(블록 풀은 공유 LVM만 확인), 웹 화면 실물이다.
- **문서와 코드의 차이**:
  - `docs/guide/encryption.md` 암호화 VM·볼륨 만들기 — `PUT /vms/{key}`는 `encryption`을 넣거나 빼거나 바꾸지 못한다 — 코드는 거절하지
    않고 본문의 값을 버린 뒤 200으로 답한다.
  - 같은 문서 웹 절 — 서버의 거절 예로 `vtpm_encrypted`를 든다(`web/src/vms/VmEncryptDialog.tsx`의 주석도 같다) — 암호화·풀기 API는 이
    코드를 내지 않는다. 다른 클러스터로 옮길 때만 난다(`crates/orbivisor-api/src/fleet_incoming.rs`).
  - 같은 문서 있는 VM 암호화·풀기 — 조건으로 꺼짐, 스냅샷 없음, 이미 그 상태가 아님, 연결 복제 평탄화만 적었다 — 코드는 템플릿, 끝나지 않은
    Task, 공유 디스크(암호화), 강화 VM(풀기)도 막는다.
  - 같은 절 — 복사하는 동안 풀에 디스크 하나만큼 자리가 더 있어야 한다 — 바꿀 디스크를 모두 복사하고 바꿔 끼운 뒤에 옛 볼륨을 지우므로 같은
    풀에 있는 바꿀 디스크를 모두 합한 만큼 든다. API와 실행기는 자리를 미리 보지 않는다(`crates/orbivisor-api/src/tasks/encrypt.rs::run`).
  - 같은 절 — 진행률은 아직 없다 — 복사의 진행률은 없지만, 남은 데이터를 지울 것이 있으면 옛 볼륨을 지우는 동안 Task에 `wiping` 진행을 쓴다
    (`crates/orbivisor-api/src/tasks.rs::wipe_before_delete`).
  - 같은 문서 되는 것과 안 되는 것 — 실행 중 백업·복제의 옛 블록 사본은 노드 tmpfs에 두어 디스크에 평문을 쓰지 않는다 — 암호화 디스크 없이 켠
    VM에 실행 중 붙인 암호화 디스크에는 맞지 않는다("남은 의문").
  - 설계 §7 — 전환의 진행률·취소는 기존 복사 작업과 같다 — 복사의 진행률을 쓰지 않고, 전환 Task는 취소할 수 없다
    (`crates/orbivisor-api/src/disk_move.rs::cancellable`).
- **시험 범위** `crates/orbivisor-api/tests/containers.rs::unsupported_actions_say_so`가 보는 것은 컨테이너에서의 거절이다. 일반 VM의 전체 선행 조건은 코드로 확인했다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 암호화된 CephFS 겹층과 기반 볼륨을 각각 조회해 `DiskSecrets.image`와 `backing`을 채우는 동작은 코드로 확인했다.
  - 모든 노드가 기능을 알릴 때만 암호화를 받는다: 풀기, 암호화 VM 만들기, 켜진 VM에서의 차례.
  - 만들기 요청은 공급자만 고르고 키는 서버가 만든다, 공급자를 적지 않으면 기본 공급자를 쓴다: 시험은 400만 보고 `invalid_request`는
    보지 않는다. 공급자가 있을 때 요청 없는 볼륨이 평문인 것은 시험이 있다.
  - 감싼 데이터 키는 보기에 내지 않는다: VM 스냅샷 응답과 watch 이벤트(가리는 함수의 단위 시험만 있다).
  - 암호화 VM의 디스크는 모두 암호화 볼륨이다: 문구의 볼륨 이름, ISO.
  - VM 고치기는 암호화 상태를 바꾸지 않는다: "평문 VM에 암호화를 넣었다", "이중화한 평문 VM에 암호화를 넣었다".
  - 노드는 자기 키로 풀어 켜고 키가 없으면 기다린다: 간격을 두고 다시 시도하는 것과 실패로 세지 않는 것(시험은 키가 없다는 오류로 QEMU 정의를
    만들지 않는 것까지 본다), "감싼 키가 풀리지 않는다".
  - QEMU 명령줄에 디스크 문구를 싣지 않는다: 마스터 키 파일의 0600.
  - 이미지 도구에는 문구를 비밀 파일로 넘긴다: 디렉터리의 0700과 `qemu-nbd`의 인자.
  - 스냅샷이 있는 VM은 바꾸지 않는다: "받은 뒤 스냅샷이 생겼다".
  - 이미 그 상태인 VM은 다시 바꾸지 않는다: "앞 Task가 끝나기 전에 또 청했다".
  - 강화 VM은 풀지 않는다: `details.missing`.
  - 전환은 VM 설정 권한으로 Task를 만든다: 풀기의 403, 배정 노드, 감사 설명, "노드가 정해지지 않은 VM".
  - 디스크마다 같은 풀의 새 볼륨으로 바꿔 끼운다: "이미 암호화 볼륨인 디스크", "옛 볼륨을 지우지 못했다", "옛 볼륨의 남은 데이터", "새 볼륨의
    이름과 레이블"(이름 붙이기 함수의 단위 시험만 있다). 복사한 내용이 같은지는 가짜 저장소라 시험이 보지 않는다.
  - vTPM 상태도 새 키로 바꿔 쓴다: "상태를 가져오지 못한다".
  - CLI는 같은 요청을 보내고 끝까지 기다린다: 기다리는 갈래와 "15분 안에 끝나지 않는다".
  - 웹은 바꿀 수 없는 VM의 전환을 막는다: 공급자가 없을 때와 템플릿.
  - 웹은 등록된 키 공급자에서 고르게 한다: 공급자가 하나일 때, 원본에서 복사하는 카드, 다른 공급자를 고른 카드.
  - 웹은 암호화한 VM과 볼륨에 자물쇠 칩을 보인다: "VM 목록과 VM 머리", 칩의 풍선.
- **다루지 않는 것**:
  - 키 공급자, KEK 나누기와 회전, 복구 키, `ready_keks` 알리기 — `key-providers`
  - 암호화 볼륨을 출처로 한 복사 — `volume-snapshots`, 지울 때 LUKS 머리 덮기 — `volumes`, 다른 풀로 옮기기 — `volume-move`
  - 공유 디스크가 있는 VM의 암호화 거절(409 `shared_disk`) — `shared-disks`
  - 암호화 VM의 복제·템플릿 배포(블록 풀의 연결 복제가 기반의 DEK를 함께 쓰는 `shared_from` 포함) — `templates-clones`, 백업 — `backups`, 복원 — `backup-restore`, 라이브 복원 — `live-restore`,
    파일 복원 — `file-restore`, 평문 내보내기의 감사 표시 — `vm-export`, 클러스터 사이 옮기기 — `fleet-incoming`
  - `POST /vm-checks`의 암호화 요청 확인 — `vm-create-check`, VM 만들기 화면의 암호화 칸 — `vm-create-wizard`, 볼륨 만들기 카드의 다른 칸 — `volumes`
  - 강화 VM의 요구 칸 — `hardened-vm`, vTPM 켜기와 상태 파일의 노드 사이 이동 — `vm-firmware`
  - 암호화 디스크가 있는 VM의 직렬 콘솔을 기록하지 않는 것 — `system-logs`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 큰 디스크의 전환이 10분에서 끊긴다. 지금 동작 — `vm-encrypt`·`vm-decrypt`는 시간 제한이 없는 Task 목록에 없어 기본 600초가
    지나면 `timed out after`로 실패하고 새 볼륨을 지운다. orbivisord는 이 값을 바꾸지 않는다. 디스크를 모두 복사하고 옛 볼륨을 지우는
    시간까지 이 안에 들어야 한다. 의심하는 까닭 — 디스크 크기만큼 복사하는 볼륨 복사·옮기기·내보내기는 같은 자리의 주석이 그 까닭으로
    제한을 두지 않는다. 앵커 — `crates/orbivisor-api/src/tasks.rs::execute`, `crates/orbivisor-api/src/tasks/encrypt.rs::run`.
  - 결함 의심: 전환이 볼륨 스냅샷이 있는 옛 볼륨을 스냅샷과 함께 지운다. 지금 동작 — API와 실행기는 VM 스냅샷만 세고, 바꿔 끼운 뒤 옛 볼륨을
    지울 때도 쓰는 VM만 본다. 드라이버의 지우기는 스냅샷까지 없앤다: LVM-thin은 스냅샷 LV를 함께 지우고, ZFS는 `zfs destroy -r`, RBD는
    `snap purge`를 쓰며, qcow2 내부 스냅샷은 파일이나 LV와 함께 사라진다. 볼륨 스냅샷 기록은 `ready`로 남고, 그것으로 볼륨을 만들면 404다.
    의심하는 까닭 — 볼륨 지우기는 같은 볼륨을 API와 Task에서 모두 막고(409 `volume_has_snapshots`), 주석은 스냅샷이 디스크와 함께
    사라지기 때문이라고 적었다. 앵커 — `crates/orbivisor-api/src/vm_encrypt.rs::check`, `crates/orbivisor-api/src/tasks/encrypt.rs::run`,
    `crates/orbivisor-api/src/tasks.rs::remove_volume_wiping`, `crates/orbivisor-api/src/tasks.rs::check_deletable`.
  - 결함 의심: 다른 VM의 스냅샷이 가리키는 옛 볼륨도 지운다. 지금 동작 — 스냅샷이 있는 VM에서 뗀 볼륨을 다른 VM에 붙여 전환하면, 전환하는 VM의
    스냅샷만 세므로 그 볼륨을 지운다. 의심하는 까닭 — 볼륨 지우기는 409 `volume_in_snapshot`으로 막는다. 앞 VM의 되돌리기가 어떻게
    끝나는지는 따라가지 않았다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::count_snapshots`,
    `crates/orbivisor-api/src/volumes.rs::delete_volume`.
  - `Q-161`의 공유 변경 응답은 변경 유무와 관계없이 감싼 키와 논스를 가린다. `shared-disks`의 응답 시험과 `crates/orbivisor-api/src/shared_disks.rs::redacted` 참조.
  - 결함 의심: 전환 중에 뗀 디스크의 볼륨을 지운다. 지금 동작 — 디스크 떼기는 전환 Task를 보지 않는다. 복사하는 동안 떼면 바꿔 끼우기는 그 디스크를
    건너뛰지만 실행기는 옛 볼륨을 지워, 내용은 붙지 않은 `-enc`·`-plain` 볼륨에만 남는다. 의심하는 까닭 — 사용자가 떼어 둔 볼륨이 사라진다.
    켜기는 같은 Task를 409 `vm_busy`로 막는다. 앵커 — `crates/orbivisor-api/src/vm_disks.rs::detach_disk`,
    `crates/orbivisor-api/src/vms.rs::write_spec`, `crates/orbivisor-api/src/tasks/encrypt.rs::run`.
  - 결함 의심: 암호화 중에 붙인 평문 디스크가 암호화 VM에 남는다. 지금 동작 — 복사하는 동안 VM은 아직 평문이라 평문 볼륨을 붙일 수 있고, 바꿔
    끼우기는 디스크를 다시 검사하지 않고 `encryption`을 쓴다. 의심하는 까닭 — 암호화 VM의 디스크는 모두 암호화 볼륨이어야 하고, 그 뒤 이 VM의
    고치기는 400 `disk_not_encrypted`가 된다. 앵커 — `crates/orbivisor-api/src/tasks/encrypt.rs::swap`,
    `crates/orbivisor-api/src/vms.rs::check_encrypted_disks`.
  - 결함 의심: 전환 중에 VM을 지울 수 있다. 지금 동작 — VM 지우기는 전환 Task를 보지 않는다. 지우면 바꿔 끼우기가 VM을 찾지 못해 Task가 실패하고 새
    볼륨을 지운다. 옛 볼륨은 남는다. 의심하는 까닭 — 지우기는 백업·복제 Task가 남았으면 409 `vm_busy`다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::delete_vm`.
  - 결함 의심: 실행 중 붙인 암호화 디스크의 옛 블록 사본이 노드 디스크에 평문으로 남을 수 있다. 지금 동작 — 실행 디렉터리의 `encrypted` 표시는 켤 때
    암호화 디스크가 있어야 쓰고, 실행 중 붙이기는 쓰지 않는다. 평문 디스크만으로 켠 VM에 암호화 볼륨을 붙인 뒤 백업·복제하면 상태 디렉터리를
    고른다. 의심하는 까닭 — 표시의 주석은 노드 디스크에 평문을 남기지 않으려는 것이라고 적었다. 앵커 —
    `crates/orbivisor-driver/src/qemu.rs::fleece_dir`, `crates/orbivisor-driver/src/qemu.rs::add_disk`.
  - 결함 의심: KEK를 잃은 노드는 도는 VM에 다시 붙지 못한다. 지금 동작 — orbivisord가 다시 시작하면 이미 디스크를 연 QEMU에 붙을 때도 DEK를 풀어,
    KEK가 없으면(KMIP의 KEK는 메모리에만 있다) `VM is unresponsive: the key encryption key …`를 적고 간격을 두고 다시 한다. QEMU는 끄지
    않는다. 의심하는 까닭 — 이미 연 디스크에는 문구가 필요 없다. 그동안 끄기·백업이 되는지는 보지 않았다. 앵커 —
    `crates/orbivisor-reconciler/src/worker.rs::reattach`, `crates/orbivisor-reconciler/src/resolve.rs::running_spec`.
  - 결함 의심: 암호화 볼륨을 붙인 평문 `virt` VM의 로그 응답이 직렬 콘솔을 기록한다고 답한다(대장 `Q-167`, 응답의 규칙은 `system-logs`). 지금 동작 — 드라이버는 암호화
    디스크가 있으면 기록하지 않고, API는 VM의 `spec.encryption`만 보고 `serial_port`를 참으로 답한다. 의심하는 까닭 — 칸의 주석은 기록하는
    VM이라는 뜻이라고 적었다. 앵커 — `crates/orbivisor-api/src/vm_logs.rs`, `crates/orbivisor-driver/src/qemu.rs::launch`.
  - 결함 의심: 루트 `cluster.read`가 없는 사용자는 웹에서 VM을 암호화할 수 없다. 지금 동작 — 대화상자는 공급자 목록을 읽지 못하면 까닭 없이 확인
    단추를 막는다. 목록은 루트 `cluster.read`가 있어야 읽는다. 의심하는 까닭 — API는 VM의 `vm.config`만 있으면 `{}`를 받는다. 앵커 —
    `web/src/vms/VmEncryptDialog.tsx::VmEncryptDialog`, `crates/orbivisor-api/src/authz_routes.rs::ROUTES`.
  - 결함 의심: VM 스펙 쓰기의 결과가 모호할 때(시간 초과 등) 새 볼륨을 지운다. 지금 동작 — 쓰기가 판 어긋남이 아닌 오류로 끝나면 vTPM
    상태를 옛 키로 되돌리고 Task를 실패시키며, 정리가 새 볼륨을 지운다. 정리는 그때의 VM 스펙만 보므로 쓰기가 뒤늦게 확정되면 VM이 지운
    볼륨을 가리킨다. 의심하는 까닭 — 복제는 같은 오류에서 새 볼륨을 남긴다. 앵커 — `crates/orbivisor-api/src/tasks/encrypt.rs::swap`,
    `crates/orbivisor-api/src/tasks/clone.rs::clone`, `crates/orbivisor-api/src/tasks/clone.rs::discard`.
  - 결함 의심: 전환 Task를 VM 권한으로 읽을 수 없다. 지금 동작 — Task 주인 표에 `VmEncrypt`·`VmDecrypt`가 없어 루트 `cluster.read`로 본다.
    `vm.config`만 가진 사용자는 전환을 시작하지만 그 Task를 읽지 못해 기다리는 CLI가 실패한다. 의심하는 까닭 — 같은 VM Task인
    `VmFirmwareReset`·`VmExport`는 표에 있다. 앵커 — `crates/orbivisor-api/src/authz/owners.rs::task`.
  - 결함 의심: vTPM 상태 파일과 VM 기록이 어긋날 수 있다. vTPM 상태를 바꾼 뒤 VM 스펙을 쓰기 전에 orbivisord가 죽거나 시간 제한에 걸리면 상태 파일은 새 키, VM 기록은 옛 키로 남는다. 이를
    맞추는 코드를 찾지 못했다. 바꿔 끼운 뒤 TPM 기록 쓰기가 실패하면 VM은 이미 새 볼륨을 쓰는데 Task는 실패로 끝나고 옛 볼륨이 남는다.
    앵커 — `crates/orbivisor-api/src/tasks/encrypt.rs::run`.
  - 결함 의심: 새 볼륨을 준비됨으로 바꾼 뒤 바꿔 끼우기 전에 orbivisord가 죽으면 새 볼륨이 남는다. 지금 동작 — 만든 볼륨 목록은 메모리에만 있고,
    시작할 때의 정리는 준비되지 않은 볼륨만 지운다. 의심하는 까닭 — 실행기의 주석은 실패하면 새 볼륨을 정리가 지운다고 적었다. 앵커 —
    `crates/orbivisor-api/src/tasks/encrypt.rs::run`, `crates/orbivisor-api/src/tasks.rs::sweep_orphans`.
  - 꺼서 옮기기(`vm-move-cold`) Task가 남은 VM의 전환도 꺼져 있으면 받는다. 꺼서 옮기기 API는 같은 Task를 409 `vm_busy`로 막지만 전환의 검사는
    보지 않는다. 둘이 겹칠 때의 결과는 따라가지 않았다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::check_no_migration`.
  - 로컬 디스크 복제를 켠 VM을 전환하면 옛 볼륨의 복제본은 대상 노드의 청소(시작할 때와 10분마다)나 다음 받기 준비가 지운다. 그때까지 평문 복제본이 대상에 남는다
    (풀린 의문, 대장 `Q-174`, 복제본의 주인은 `local-replication`).
  - 다른 노드에 남은 옛 vTPM 사본 파일(암호화 전이면 평문)은 전환이 지우지 않는다. 안내서가 밝힌 동작이다.
