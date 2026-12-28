# install-media

> 기준 main `0f8586d5` (2026-12-28) · 도메인 compute · 계보 계획 57, 88, 116 · 안내서 `docs/guide/vms.md#설치-매체와-cloud-init`

## Purpose

설치 매체는 ISO 이미지를 VM의 CD-ROM 드라이브에 넣어 운영체제를 설치하게 하고, cloud-init은 클라우드 이미지로 켠 VM에 호스트 이름·사용자·
SSH 키·주소를 넣는다. VM을 새로 만드는 운영자가 API·CLI·웹으로 쓰며, 매체는 VM이 도는 동안에도 바꿀 수 있고 cloud-init 설정은 QEMU를
켤 때마다 씨앗 ISO로 만들어 넣는다.

## Requirements

### Requirement: 드라이브에는 준비된 ISO 볼륨만 넣는다

API는 VM 스펙의 `cdroms[].iso`가 없는 볼륨이면 400으로, 아직 준비되지 않은 볼륨이면 내용이 무엇이든 409 `volume_not_ready`로, 준비됐지만 ISO가 아닌
볼륨이면 400으로 거절하고 `iso`가 없는 드라이브는 빈 드라이브로 받아야 한다(SHALL).

#### Scenario: ISO와 빈 드라이브

- **GIVEN** 준비된 ISO 볼륨 `ubuntu`가 있다
- **WHEN** `cdroms`가 `[{"iso": "ubuntu"}, {}]`인 VM을 만든다
- **THEN** 201이고 답의 `spec.cdroms`는 보낸 그대로다

#### Scenario: 디스크 볼륨이나 없는 볼륨

- **WHEN** `iso`에 준비된 디스크 볼륨 `root`를, 이어서 없는 이름 `nope`을 넣어 만든다
- **THEN** 둘 다 400이고 문구는 차례로 `volume "root" is not an ISO image`, `volume "nope" not found`다

#### Scenario: 아직 올리는 중인 ISO

- **GIVEN** 볼륨 `uploading`의 단계가 `pending`이다
- **WHEN** 그 이름을 드라이브에 넣어 만든다
- **THEN** 409 `volume_not_ready`다

### Requirement: 한 ISO를 여러 VM이 읽기 전용으로 함께 쓴다

노드는 CD-ROM 매체를 늘 읽기 전용으로 열고, API는 다른 VM이 넣은 ISO도 넣을 수 있게 해야 한다(SHALL).

#### Scenario: 두 VM이 같은 ISO로 켜진다

- **GIVEN** VM `web`의 `cdroms`는 `[{"iso": "ubuntu"}, {}]`이고 VM `db`의 `cdroms`는 `[{"iso": "ubuntu"}]`다
- **WHEN** 노드가 두 VM을 켠다
- **THEN** 둘 다 `running`이고 두 QEMU의 첫 드라이브 매체는 같은 `<볼륨 id>.raw` 파일이다
- **AND** `web`의 둘째 드라이브는 매체가 없다

### Requirement: 새로 넣는 ISO는 볼 수 있어야 한다

API는 사용자가 볼 수 없는 ISO를 VM 스펙에 새로 넣거나 매체 끝점으로 넣는 요청을 404로 거절해야 한다(SHALL).

#### Scenario: 다른 폴더의 풀에 있는 ISO

- **GIVEN** alice는 ISO `iso-b`가 있는 풀을 볼 수 없다
- **WHEN** alice가 `cdroms`에 `iso-b`를 넣어 VM을 만든다
- **THEN** 404이고 문구는 `volume "iso-b" not found`다
- **AND** 관리자의 같은 요청은 201이다

#### Scenario: 이미 들어 있는 ISO

- **GIVEN** 관리자가 넣은 `iso-b`가 VM `web`에 있고, 사용자는 `web`의 `vm.config`는 있지만 `iso-b`를 볼 수 없다
- **WHEN** 그 사용자가 `cdroms`를 그대로 두고 다른 칸을 `PUT`으로 바꾼다
- **THEN** 이미 들어 있는 ISO의 권한은 다시 보지 않는다

#### Scenario: 매체 끝점으로 다시 넣기

- **GIVEN** 같은 VM과 사용자다
- **WHEN** 그 사용자가 `POST /vms/web/cdrom`으로 `iso-b`를 넣는다
- **THEN** 이미 들어 있는 ISO여도 404 `volume "iso-b" not found`다

### Requirement: HA와 복제 VM은 공유 풀의 ISO만 넣는다

API는 HA가 켜졌거나 복제 대상이 있는 VM의 스펙에 노드 로컬 풀의 ISO가 있게 하는 요청을 400으로 거절해야 한다(SHALL).

#### Scenario: HA VM

- **GIVEN** ISO `ubuntu`는 노드 로컬 풀 `local`에, `shared-iso`는 공유 풀 `nas`에 있다
- **WHEN** `ha: true`인 VM의 드라이브에 `ubuntu`를 넣어 만든다
- **THEN** 400이고 문구는 `HA and replicated VMs can use ISOs only from shared pools`로 시작한다
- **AND** `shared-iso`와 빈 드라이브로 바꾸면 201이다

#### Scenario: 복제 VM

- **WHEN** `replication`에 대상이 있는 VM의 드라이브에 `ubuntu`를 넣어 만든다
- **THEN** 같은 문구의 400이다

#### Scenario: 로컬 ISO가 든 VM의 HA를 켠다

- **GIVEN** HA도 복제 대상도 없는 VM `web`의 드라이브에 `ubuntu`가 들어 있다
- **WHEN** `POST /vms/web/ha`에 `{"enabled": true}`를 보내거나, `PUT`으로 `replication`에 대상을 더한다
- **THEN** 둘 다 같은 문구의 400이다. 매체를 먼저 빼야 한다

### Requirement: 노드 로컬 풀의 ISO는 VM을 그 노드에 둔다

스케줄러는 노드 로컬 풀의 ISO가 든 VM을 그 파일이 있는 노드에만 두고, API는 `spec.node`가 있는 VM에 새로 넣는 ISO를 그 노드가 쓸 수 없으면 400으로
거절해야 한다(SHALL).

#### Scenario: 스케줄러가 고르는 노드

- **GIVEN** `node1`의 노드 로컬 풀에 ISO `ubuntu`가 있고 `node2`의 메모리가 더 많다
- **WHEN** `ubuntu`를 넣은 VM을 켜진 채 만든다
- **THEN** `spec.node`는 `node1`이다
- **AND** 공유 풀의 ISO를 넣은 VM은 `node2`에 놓인다

#### Scenario: 다른 노드를 고정했다

- **WHEN** `spec.node`를 `node2`로 하고 `ubuntu`를 넣어 만든다
- **THEN** 400 `node "node2" cannot use ISO "ubuntu"`다

#### Scenario: 스케줄러가 둔 도는 VM

- **GIVEN** 스케줄러가 `node2`에 둔 VM `db`가 돈다
- **WHEN** 매체 끝점으로 `db`에 `ubuntu`를 넣는다
- **THEN** 사용자가 노드를 고정하지 않았어도 같은 400이다

#### Scenario: 이미 그 노드에서 쓰던 ISO

- **GIVEN** `node1`에 고정된 VM에 `ubuntu`가 들어 있고 풀이 잠깐 준비되지 않은 상태다
- **WHEN** 드라이브와 노드를 그대로 두고 메모리만 바꾼다
- **THEN** ISO의 노드 확인은 다시 하지 않는다

### Requirement: 노드 로컬 ISO가 든 VM은 옮기지 않는다

API는 도는 QEMU의 매체(기록이 없으면 스펙의 매체)에 노드 로컬 풀의 ISO가 있으면 마이그레이션과 꺼서 옮기기를 409 `cdrom_local`로 거절하고, 매체를
대신 빼지 않아야 한다(SHALL).

#### Scenario: 로컬 ISO가 든 VM

- **GIVEN** 켜진 VM `web`의 드라이브에 노드 로컬 풀 `local`의 ISO `installer`가 있다
- **WHEN** `web`의 마이그레이션을 부른다
- **THEN** 409 `cdrom_local`이고 문구는 `eject it or keep ISOs in a shared pool`로 끝난다
- **AND** 매체를 빼면 옮길 수 있다

#### Scenario: 꺼서 옮기기

- **GIVEN** 같은 VM `web`의 디스크는 모두 공유 풀에 있다
- **WHEN** `POST /vms/web/move`에 `{"node": "node2", "cold": true}`를 보낸다
- **THEN** 같은 문구의 409 `cdrom_local`이다

#### Scenario: 노드 비우기

- **GIVEN** 노드에 그런 VM `web`이 있다
- **WHEN** 노드를 비운다
- **THEN** `web`은 옮기지 않고 결과에 같은 문구가 남는다

### Requirement: CD-ROM 드라이브는 넷까지다

API는 CD-ROM 드라이브가 넷을 넘는 VM 스펙을 400으로 거절해야 한다(SHALL).

#### Scenario: 다섯째 드라이브

- **WHEN** 빈 드라이브 다섯으로 VM을 만든다
- **THEN** 400 `a VM can have at most 4 CD-ROM drives`다

### Requirement: 부팅 순서는 디스크와 CD-ROM에서 겹치지 않는다

API는 디스크와 CD-ROM의 `boot_order`에 같은 값이 있거나, 값 없는 장치가 받을 순서가 255를 넘으면 400으로 거절해야 한다(SHALL).

#### Scenario: 같은 값

- **WHEN** 디스크와 CD-ROM 드라이브에 모두 `boot_order: 1`을 준다
- **THEN** 400 `boot_order 1 is used by more than one disk or CD-ROM drive`다

#### Scenario: 뒤에 둘 자리가 없다

- **WHEN** 첫 드라이브가 `boot_order: 255`이고 둘째 드라이브에는 값이 없다
- **THEN** 400 `boot_order leaves no room for the CD-ROM drives after it`다

### Requirement: 값 없는 CD-ROM은 디스크 뒤에서 부팅한다

노드는 CD-ROM 드라이브가 있는 VM을 켤 때 값이 하나도 없으면 디스크, CD-ROM 차례로, 값이 CD-ROM에만 있으면 디스크를 그 뒤에 차례로 두며, 값 없는
CD-ROM은 늘 가장 큰 값 뒤에 두어야 한다(SHALL).

#### Scenario: 값이 하나도 없다

- **GIVEN** 디스크 둘과 드라이브 둘에 `boot_order`가 없다
- **WHEN** VM을 켠다
- **THEN** 부팅 순서는 디스크 1, 2, CD-ROM 3, 4다

#### Scenario: CD-ROM에만 값이 있다

- **WHEN** 디스크 하나에 값이 없고 첫 드라이브가 `boot_order: 5`, 둘째 드라이브에는 값이 없다
- **THEN** 첫 드라이브 5, 디스크 6, 둘째 드라이브 7이다

#### Scenario: 디스크 일부에만 값이 있다

- **WHEN** 디스크 둘 가운데 첫째만 `boot_order: 1`이고 드라이브 둘에 값이 없다
- **THEN** 둘째 디스크로는 부팅하지 않고 드라이브는 2, 3이다

#### Scenario: CD-ROM이 없는 VM

- **WHEN** 드라이브가 없는 VM을 켠다
- **THEN** 디스크의 `boot_order`를 그대로 쓰고, 값 없는 디스크에 순서를 채우지 않는다

### Requirement: 매체 끝점은 한 드라이브의 매체만 바꾼다

`POST /vms/{key}/cdrom`은 `vm.config` 권한이 있는 요청의 `drive`(기본 0)에 해당하는 드라이브의 `iso`만 바꾸고 나머지는 스펙 바꾸기와 같은 검사로
써야 한다(SHALL).

#### Scenario: 켜진 VM의 빈 드라이브에 넣기

- **GIVEN** 켜진 VM `web`의 `cdroms`가 `[{"iso": "ubuntu"}, {}]`다
- **WHEN** `{"drive": 1, "iso": "alpine"}`으로 부른다
- **THEN** 200이고 `spec.cdroms`는 `[{"iso": "ubuntu"}, {"iso": "alpine"}]`이며 머리 `orbivisor-task`에 Task `vm-hotplug`의 id가 있다
- **AND** 감사 설명은 `vm cdrom web drive 1: insert alpine`이다

#### Scenario: 빼기

- **WHEN** `{"iso": null}`로 부른다
- **THEN** 드라이브 0이 빈 드라이브로 남고 감사 설명은 `vm cdrom web drive 0: eject`다

#### Scenario: 이미 들어 있는 매체

- **GIVEN** 켜진 VM의 드라이브 0에 스펙과 도는 매체가 모두 `ubuntu`다
- **WHEN** `{"iso": "ubuntu"}`로 부른다
- **THEN** 200이고 바뀐 하드웨어가 없으므로 머리 `orbivisor-task`가 없다

#### Scenario: 없는 드라이브

- **WHEN** `{"drive": 5}`로 부른다
- **THEN** 400 `VM "web" has no CD-ROM drive 5`다

#### Scenario: 템플릿

- **WHEN** 템플릿에 `iso`를 넣는다
- **THEN** 409 `vm_is_template`이다. 매체를 빼는 요청은 이 까닭으로 막지 않는다

### Requirement: 드라이브 수와 부팅 순서는 도는 VM에서 바뀌지 않는다

API는 도는 VM을 끄지 않으면서 드라이브 수를 바꾸는 요청을 409 `vm_running`으로 거절하고, CD-ROM의 `boot_order`만 바꾼 요청은 받아 다음 시작까지
보류로 남겨야 한다(SHALL).

#### Scenario: 도는 VM에 드라이브 더하기

- **GIVEN** 드라이브 둘인 VM `web`이 돈다
- **WHEN** 드라이브 셋인 스펙을 `PUT`으로 보낸다
- **THEN** 409 `vm_running`이고 문구는 `change the media instead or stop it first`로 끝난다

#### Scenario: 부팅 순서 바꾸기

- **WHEN** 둘째 드라이브의 `boot_order`를 5로 바꾼다
- **THEN** 200이고 Task가 끝난 뒤 보류 `cdroms[1].boot_order`가 `restart`로 남는다
- **AND** 이어서 그 드라이브의 매체를 바꿔도 이 보류는 남는다

#### Scenario: 끄면서 드라이브 더하기

- **WHEN** 도는 VM에 `power: stopped`와 드라이브 셋을 함께 담은 스펙을 `PUT`으로 보낸다
- **THEN** 200이고 핫플러그 Task 없이 다음 시작부터 드라이브가 셋이다

### Requirement: 도는 VM의 매체는 새 매체를 연 뒤 트레이를 강제로 열어 바꾼다

노드는 도는 VM의 매체를 바꿀 때 새 매체 파일을 먼저 열고, 그 뒤에 게스트가 잠갔어도 트레이를 열어 옛 매체를 빼고 새 매체를 넣은 다음 트레이를
닫아야 한다(SHALL).

#### Scenario: 매체 바꾸기

- **GIVEN** 드라이브에 `a.raw`가 들어 있다
- **WHEN** `b.raw`로 바꾼다
- **THEN** QEMU에 새 매체 열기, 강제 트레이 열기, 매체 빼기, 넣기, 옛 매체 닫기, 트레이 닫기를 차례로 보낸다

#### Scenario: 새 매체를 열지 못한다

- **WHEN** 새 매체 파일을 여는 단계가 실패한다
- **THEN** 트레이를 열지 않으므로 넣어 둔 매체는 그대로다

#### Scenario: 이미 들어 있는 매체

- **WHEN** 이미 들어 있는 `a.raw`를 다시 넣는다
- **THEN** 매체는 건드리지 않고, 트레이가 열려 있으면 닫기만 한다

### Requirement: 모든 노드가 알릴 때만 드라이브와 cloud-init을 받는다

API는 `install-media`를 알리지 않은 노드가 하나라도 있으면 `cdroms`나 `cloud_init`이 든 스펙과 매체 끝점을 409 `cluster_upgrading`으로 거절해야
한다(SHALL).

#### Scenario: 옛 노드가 있다

- **GIVEN** `install-media`를 알리지 않은 노드가 있다
- **WHEN** cloud-init이 있는 VM, `cdroms: [{}]`인 VM을 만들거나 `POST /vms/web/cdrom`을 부른다
- **THEN** 셋 다 409 `cluster_upgrading`이다

#### Scenario: 두 칸이 없는 VM

- **WHEN** 같은 클러스터에서 `cdroms`도 `cloud_init`도 없는 VM을 만든다
- **THEN** 201이고 저장된 스펙에 두 칸이 없다

### Requirement: cloud-init 값은 정해진 꼴과 한도만 받는다

API는 `cloud_init`에 모르는 칸이 있거나, `hostname`이나 검색 도메인이 RFC 1123 이름이 아니거나(IP 주소도 이름이 아니다), `user`가 `root`이거나
소문자·`_`로 시작하는 32자까지의 `[a-z0-9_-]`가 아니거나, 비밀번호·SSH 키·고정 주소·게이트웨이의 꼴이 틀렸거나, SSH 키가 32개·합 16 KiB를,
`networks`가 NIC 수를, DNS 서버가 3개를, 검색 도메인이 6개를, `user_data`나 `vendor_data`가 64 KiB를 넘으면 400으로 거절해야 한다(SHALL).

#### Scenario: root 사용자

- **WHEN** `cloud_init.user`에 `root`를 준다
- **THEN** 400 `cloud_init.user: use ssh_keys with the default user instead of root`다

#### Scenario: 한도를 넘은 값

- **WHEN** SSH 키 33개, DNS 서버 4개, 64 KiB를 1바이트 넘는 `user_data`를 각각 준다
- **THEN** 모두 400이고, `user_data`의 문구는 `cloud_init.user_data is larger than 64 KiB`다

#### Scenario: 고정 주소의 꼴

- **WHEN** IPv4 칸에 IPv6 주소나 접두 길이가 없는 주소를, 또는 IPv4 칸에 `slaac`을 준다
- **THEN** 400이다. 게이트웨이가 IP 주소가 아니거나 그 칸과 주소 체계가 달라도 400이다

#### Scenario: SSH 키의 꼴

- **WHEN** `ssh_keys`의 첫 키가 두 줄이거나, `ssh-ed25519`, `ssh-rsa`, `ecdsa-sha2-nistp256`·`nistp384`·`nistp521`, `sk-ssh-ed25519@openssh.com`,
  `sk-ecdsa-sha2-nistp256@openssh.com` 가운데 하나로 시작하지 않는다
- **THEN** 400이고 문구는 `cloud_init.ssh_keys[0] must be one line starting with`로 시작한다

#### Scenario: 비밀번호의 길이

- **WHEN** 빈 비밀번호를, 이어서 crypt 해시의 꼴이 아닌 257바이트 비밀번호를 준다
- **THEN** 둘 다 400이고 문구는 차례로 `cloud_init.password must not be empty`, `cloud_init.password is longer than 256 bytes`다

### Requirement: 비밀번호의 평문은 저장하지 않는다

API는 cloud-init 비밀번호의 평문을 무작위 솔트 16자의 SHA-512 crypt 해시로 바꿔 저장하고, cloud-init이 해시로 읽는 꼴(`$6$`, `$5$`, `$1$`,
`$2a$`, `$2y$`)의 입력은 그대로 저장해야 한다(SHALL).

#### Scenario: 평문

- **WHEN** 두 VM을 같은 평문 비밀번호로 만든다
- **THEN** 저장된 값은 둘 다 `$6$`으로 시작하고 솔트가 달라 서로 다르다

#### Scenario: 해시를 직접 준다

- **WHEN** 꼴이 맞는 SHA-512 crypt 해시를 준다
- **THEN** 준 해시를 그대로 저장한다

#### Scenario: 꼴이 어긋난 값

- **WHEN** `$6$`으로 시작하지만 해시 길이가 짧은 값을 준다
- **THEN** 평문으로 보고 그 값을 해시한다

### Requirement: cloud-init이 평문으로 쓸 해시는 거절한다

API는 cloud-init 비밀번호가 `$y$`나 `$2b$`로 시작하면 400으로 거절해야 한다(SHALL).

#### Scenario: yescrypt와 bcrypt 2b

- **WHEN** 비밀번호에 `$y$`나 `$2b$`로 시작하는 해시를 준다
- **THEN** 둘 다 400이고 문구는 SHA-512 crypt 해시나 평문을 쓰라고 한다

### Requirement: 직접 준 user-data는 만든 것을 대신하고 경고한다

노드는 `cloud_init.user_data`가 있으면 만든 user-data 대신 그대로 쓰고, API는 그때 함께 있는 `user`·`password`·`ssh_keys`가 쓰이지 않는다고 응답
머리 `orbivisor-warning`으로 알려야 한다(SHALL).

#### Scenario: 쓰이지 않는 칸이 있다

- **WHEN** `user`와 `user_data`를 함께 준 VM을 만든다
- **THEN** 201이고 머리 `orbivisor-warning`은
  `cloud_init.user_data replaces the generated user-data; user, password and ssh_keys are not used`다

#### Scenario: user-data만 있다

- **WHEN** 같은 VM에서 `user`를 빼고 `PUT`한다
- **THEN** 200이고 머리 `orbivisor-warning`이 없다

### Requirement: 켤 때마다 스펙으로 NoCloud 씨앗을 만들어 단다

노드는 `cloud_init`이 있는 VM을 켤 때마다 스펙으로 `meta-data`, `user-data`와 있으면 `vendor-data`, `network-config`를 담은 라벨 `cidata`의 ISO를
VM 실행 디렉터리에 `cidata.iso`(0600)로 써서 부팅 순서 없는 읽기 전용 CD로 달아야 한다(SHALL).

#### Scenario: 씨앗의 내용

- **GIVEN** VM `web`의 cloud-init에 `user`와 비밀번호가 있고 `hostname`이 없다
- **WHEN** VM을 켠다
- **THEN** `meta-data`의 `local-hostname`은 VM 이름 `web`이고 `user-data`에는 `user`와 비밀번호의 해시가 있으며 평문은 없다
- **AND** `status.hardware.cloud_init`에 씨앗의 instance-id가 남는다

#### Scenario: 같은 씨앗

- **WHEN** 같은 스펙으로 씨앗을 다시 만든다
- **THEN** ISO의 바이트가 같다

#### Scenario: cloud-init을 껐다

- **GIVEN** 실행 디렉터리에 앞선 `cidata.iso`가 남아 있다
- **WHEN** `cloud_init`이 없는 스펙으로 VM을 켠다
- **THEN** 남은 `cidata.iso`를 지우고 씨앗 드라이브 없이 켠다

### Requirement: 만든 user-data는 기본 사용자를 설정한다

노드가 만드는 user-data는 호스트 이름의 첫 라벨을 `hostname`으로, FQDN이면 전체를 `fqdn`으로 적고, 준 `user`는 배포판 기본 사용자의 이름으로,
비밀번호와 SSH 키는 그 사용자의 것으로 적어야 한다(SHALL).

#### Scenario: FQDN과 비밀번호

- **WHEN** `hostname`이 `web-01.example.com`이고 비밀번호가 있는 VM의 씨앗을 만든다
- **THEN** `hostname`은 `web-01`, `fqdn`은 `web-01.example.com`이고 비밀번호 로그인을 켜며 비밀번호 만료는 끈다

#### Scenario: 아무 값도 없다

- **WHEN** `cloud_init: {}`인 VM `web`의 씨앗을 만든다
- **THEN** 호스트 이름은 `web`이고 사용자·비밀번호·키를 적지 않아 배포판 기본을 따른다

### Requirement: 주소를 하나라도 주면 모든 NIC를 적는다

노드는 `networks`와 `dns`가 모두 비었고 주소를 관리하는 네트워크의 NIC도 없으면 `network-config`를 넣지 않고, 하나라도 있으면 모든 NIC를 MAC과
이름 `eth{i}`로 적어야 한다(SHALL).

#### Scenario: 둘째 NIC에만 IPv6를 줬다

- **GIVEN** NIC 둘인 VM의 `networks`가 `[{}, {"ipv6": {"mode": "static", "address": "2001:db8::5/64"}}]`다
- **WHEN** 씨앗을 만든다
- **THEN** `eth0`은 IPv4 DHCP이고, `eth1`은 IPv6 고정 주소만 있고 IPv4 설정은 없다

#### Scenario: DNS만 줬다

- **WHEN** NIC 둘인 VM에 DNS 서버만 준다
- **THEN** 두 NIC를 IPv4 DHCP로 적고 `nameserver`를 더한다

### Requirement: instance-id는 씨앗 내용이 바뀔 때만 바뀐다

노드는 `instance_id`가 `content`(기본)이면 VM id와 씨앗 내용의 해시로 만든 `iid-` 뒤 16자를 instance-id로 쓰고, `vm`이면 VM id를 그대로 써야
한다(SHALL).

#### Scenario: 내용이 같다

- **WHEN** 스펙을 바꾸지 않고 VM을 껐다 켠다
- **THEN** instance-id가 같아 cloud-init은 인스턴스마다 하는 일을 다시 하지 않는다

#### Scenario: 호스트 이름을 바꿨다

- **WHEN** `hostname`을 바꾸고 VM을 껐다 켠다
- **THEN** instance-id가 바뀌어 cloud-init이 사용자·키·네트워크 설정을 다시 적용한다

#### Scenario: VM id로 고정

- **GIVEN** 모든 노드가 `k8s-integration`을 알리고 `instance_id`가 `vm`이다
- **WHEN** `user_data`를 바꾸고 다시 켠다
- **THEN** 게스트가 보는 instance-id는 여전히 VM id다
- **AND** `status.hardware.cloud_init`에는 VM id가 아니라 내용의 해시로 만든 `iid-<16자>-vm`이 남아, 내용이 바뀐 것은 이 값으로 안다
- **AND** `k8s-integration`을 알리지 않은 노드가 있으면 `instance_id: vm`인 스펙은 409 `cluster_upgrading`이다

### Requirement: 도는 VM의 cloud-init 변경은 다음 시작에 적용한다

API는 도는 VM의 cloud-init을 바꾸는 요청을 받아 다음에 만들 씨앗이 도는 씨앗과 다르면 보류 `cloud_init`(`restart`)으로 남기고, 켜 둔
cloud-init의 내용이 바뀌어 켤 때 단 NIC로 셈한 씨앗도 달라졌으면 다시 켤 때까지 그 VM의 마이그레이션을 409 `restart_required`로 거절해야 한다(SHALL).

#### Scenario: 호스트 이름 바꾸기

- **GIVEN** cloud-init이 있는 VM `web`이 돈다
- **WHEN** `hostname`을 바꿔 `PUT`한다
- **THEN** 200이고 핫플러그 Task는 `pending until restart: cloud_init (restart)`로 끝나며 도는 QEMU의 씨앗은 그대로다
- **AND** 보류 `cloud_init`의 `running`은 지금 instance-id, `wanted`는 새 instance-id다

#### Scenario: 다시 켜기 전에 옮기기

- **WHEN** 그 상태에서 `web`의 마이그레이션을 부른다
- **THEN** 409 `restart_required`이고 문구는 `restart the VM before migrating it`으로 끝난다

#### Scenario: 켜기와 끄기

- **WHEN** cloud-init이 없던 도는 VM에 `cloud_init: {}`를 넣는다
- **THEN** 200이고 보류 `cloud_init`은 `none` → 새 instance-id, `restart`다. 있던 것을 빼면 `wanted`가 `none`이다

#### Scenario: 씨앗이 그대로인 변경

- **GIVEN** `user_data`가 있는 VM이 돈다
- **WHEN** 쓰이지 않는 `user`만 바꾼다
- **THEN** 200이고 씨앗의 내용이 같으므로 보류 `cloud_init`도 마이그레이션 거절도 없다

#### Scenario: 실행 중 NIC를 붙였다

- **GIVEN** `networks`에 고정 주소가 있는 VM이 돈다
- **WHEN** 실행 중에 NIC를 하나 붙인다
- **THEN** 새 NIC가 다음 씨앗에 들어가므로 보류 `cloud_init`이 생기지만, 이 보류는 마이그레이션을 막지 않는다

### Requirement: CLI의 iso 명령은 ISO 볼륨만 다룬다

`iso upload`와 `iso download`는 내용이 `iso`인 raw 볼륨을 만들고 `--no-wait`을 준 `iso download`가 아니면 끝나기를 기다리며, `iso list`와 `iso delete`는 내용이 `iso`인 볼륨만 다뤄야
한다(SHALL).

#### Scenario: 올리기

- **WHEN** `iso upload inst --pool local --file inst.iso`를 부른다
- **THEN** `content=iso`, 형식 `raw`로 올리고 끝나면 `iso inst uploaded`를 찍는다
- **AND** ISO 9660도 UDF도 아닌 파일이면 `not an ISO 9660 or UDF image`로 실패한다

#### Scenario: 받기

- **WHEN** `iso download alpine --pool nas --url <URL> --sha256 <HEX>`를 부른다
- **THEN** 진행 줄을 표준 오류에 쓰며 기다리고 끝나면 `iso alpine downloaded`를 찍는다. `--no-wait`이면 Task id만 알린다

#### Scenario: 목록

- **GIVEN** ISO `inst`를 VM `web`은 스펙에, VM `db`는 아직 빼지 못한 도는 매체에 두고 있다
- **WHEN** `iso list`를 부른다
- **THEN** `NAME POOL SIZE NODE USED-BY` 표에 디스크 볼륨은 없고, `inst`의 `USED-BY`는 `web, db`다. `NODE`는 노드 로컬 풀의 ISO에만 있다
- **AND** `--pool local`을 주면 그 풀의 ISO만 보이고, `-o json`이면 쓰는 VM 없이 ISO 볼륨의 배열을 찍는다

#### Scenario: 디스크 볼륨 지우기

- **WHEN** 디스크 볼륨 `root`로 `iso delete root`를 부른다
- **THEN** 지우지 않고 `volume delete`를 쓰라는 오류로 끝난다

### Requirement: CLI의 vm cdrom은 매체와 드라이브를 바꾼다

`vm cdrom insert`와 `vm cdrom eject`는 매체 끝점을 부르고 `--no-wait`이 없으면 핫플러그 Task를 기다리며, `vm cdrom add`와 `vm cdrom remove`는 VM
스펙의 드라이브 목록을 고쳐 써야 한다(SHALL).

#### Scenario: 도는 VM에서 빼고 넣기

- **WHEN** `vm cdrom eject web`과 `vm cdrom insert web tools --drive 1`을 차례로 부른다
- **THEN** 각각 `vm web: cdrom0 ejected`, `vm web: tools inserted in cdrom1`과 `vm web: applied while running`을 찍는다

#### Scenario: 도는 VM에 드라이브 더하기

- **WHEN** 도는 VM에 `vm cdrom add web`을 부른다
- **THEN** 서버의 409 `vm_running`으로 실패한다

#### Scenario: 번호 없이 빼기

- **GIVEN** 꺼진 VM `web`에 드라이브 둘이 있다
- **WHEN** `vm cdrom remove web`을 부른다
- **THEN** 마지막 드라이브를 빼고 `vm web: cdrom1 removed`를 찍는다

#### Scenario: 꺼진 VM에 드라이브 더하기

- **GIVEN** 꺼진 VM `web`에 드라이브 하나가 있다
- **WHEN** `vm cdrom add web tools --boot-order 2`를 부른다
- **THEN** 끝에 `{"iso": "tools", "boot_order": 2}`를 더하고 `vm web: cdrom1 added`를 찍는다. ISO를 주지 않으면 빈 드라이브다

#### Scenario: 없는 드라이브 빼기

- **WHEN** 드라이브 둘인 VM에 `vm cdrom remove web --drive 5`를, 드라이브가 없는 VM `db`에 `vm cdrom remove db`를 부른다
- **THEN** 스펙을 쓰지 않고 차례로 `VM web has no CD-ROM drive 5`, `VM db has no CD-ROM drives`로 실패한다

### Requirement: CLI의 vm create와 vm set은 매체와 cloud-init을 옵션으로 받는다

`vm create`와 `vm set`은 `--boot`의 목록 차례를 부팅 순서로, `--ci-*`를 cloud-init 값으로 넣고, `vm set`은 준 cloud-init 값만 바꿔야 한다(SHALL).

#### Scenario: 드라이브와 부팅 순서

- **WHEN** `vm create web --disk root --cdrom inst --cdrom none --boot cdrom,disk`를 부른다
- **THEN** 드라이브는 `inst`와 빈 드라이브이고 `cdrom0`이 1, `disk0`이 2다. 목록에 없는 장치에는 순서를 주지 않는다

#### Scenario: 없는 장치를 적었다

- **WHEN** 디스크 하나인 VM에 `--boot disk1`이나 `--boot net0`을 준다
- **THEN** VM을 만들거나 고치지 않고 `the VM has no disk1`이나 `diskN or cdromN`을 쓰라는 오류로 끝난다

#### Scenario: 준 값만 바꾸기

- **GIVEN** `web`의 cloud-init에 사용자, 비밀번호와 SSH 키 하나가 있다
- **WHEN** `vm set web --ci-hostname web2`를 부른다
- **THEN** 비밀번호는 받은 가린 값을 되보내 저장된 해시가 남고, 사용자와 키도 그대로다
- **AND** `--ci-ssh-key`는 지금 키 뒤에 더하고 `--no-cloud-init`은 cloud-init을 끈다

#### Scenario: IPv6만 주기

- **GIVEN** 첫 NIC의 cloud-init에 IPv4 설정이 없다(새 VM도 그렇다)
- **WHEN** `--ci-ip6 slaac`만 준다
- **THEN** 그 NIC에 IPv4 설정을 두지 않는다. IPv4 DHCP도 쓰려면 `--ci-ip nic0=dhcp`를 함께 준다
- **AND** `vm set`에서 이미 IPv4 설정이 있던 NIC라면 그 설정은 남는다

#### Scenario: 비밀번호를 주는 길

- **WHEN** 첫 줄이 비밀번호인 파일을 `--ci-password-file`로 준다(`-`이면 표준 입력)
- **THEN** 첫 줄만 비밀번호로 보낸다
- **AND** `--ci-password-prompt`의 두 입력이 다르면 `the passwords do not match`로, `--ci-password-hash`가 crypt 해시의 꼴이 아니면
  `--ci-password-hash is not a crypt hash`로 시작하는 오류로 끝나고 VM을 만들거나 고치지 않는다

#### Scenario: 키 파일과 지우기

- **WHEN** `vm set web --ci-ssh-key @keys.pub`를 부른다
- **THEN** 파일의 빈 줄과 `#` 줄을 건너뛰고 지금 키 뒤에 더하며, 이미 있는 키는 다시 더하지 않는다
- **AND** `--ci-no-password`는 비밀번호를, `--ci-clear-ssh-keys`는 지금 키를 지운다

### Requirement: 웹은 쓰지 않는 ISO만 지우고 쓸 수 있는 ISO만 고르게 한다

웹 화면은 VM의 스펙이나 도는 매체에 있는 ISO의 지우기를 막고, 매체를 고를 때 준비된 ISO만 보이되 HA·복제 VM에는 공유 풀의 ISO만 보여야
한다(SHALL).

#### Scenario: 쓰는 VM이 있는 ISO

- **GIVEN** ISO `inst`를 VM `web`이 드라이브에 넣었다
- **WHEN** ISO 화면을 연다
- **THEN** `inst`의 행에 `web`이 보이고 지우기를 고를 수 없다. VM 목록을 아직 읽지 못했어도 고를 수 없다

#### Scenario: HA VM의 매체 고르기

- **GIVEN** 준비된 ISO `a`는 노드 로컬 풀에, `b`는 NFS 풀에 있고 `c`는 아직 `pending`이다
- **WHEN** HA VM에 넣을 ISO를 고른다
- **THEN** `b`만 보인다. 풀 목록을 읽지 못했으면 공유 여부를 몰라 `a`도 보이고, 고르면 서버가 거절한다

#### Scenario: 도는 VM의 편집 화면

- **GIVEN** 드라이브 둘인 VM이 돈다
- **WHEN** 편집 화면의 CD-ROM 구역을 연다
- **THEN** 매체는 고를 수 있지만 드라이브를 더하는 단추는 없고 빼는 단추는 눌리지 않는다. 하드웨어 기록이 없는 VM이면 매체도 고를 수 없다

#### Scenario: 도는 VM의 매체 바꾸기

- **WHEN** VM 상세의 하드웨어 탭에서 도는 VM의 매체를 넣거나 뺀다
- **THEN** `POST /vms/{key}/cdrom`을 부르고 돌려받은 Task를 따라간다

### Requirement: 웹의 cloud-init 카드는 틀린 값을 보내지 않고 저장된 비밀번호를 지킨다

웹 화면의 cloud-init 카드는 입력이 서버의 꼴이나 한도에 어긋나면 그 칸에 오류를 보이고 저장하지 않으며, 저장된 비밀번호를 바꾸지 않으면 받은 가린 값을
되보내야 한다(SHALL).

#### Scenario: 틀린 입력

- **WHEN** 사용자에 `root`를, SSH 키에 `not a key`를 넣고 저장한다
- **THEN** 두 칸에 오류가 보이고 요청을 보내지 않는다

#### Scenario: 저장된 비밀번호

- **GIVEN** 비밀번호가 저장된 VM의 편집 화면을 연다
- **WHEN** 호스트 이름만 바꿔 저장한다
- **THEN** 비밀번호 칸 대신 설정됐다는 글이 보이고, 본문의 `cloud_init.password`는 `********`다
- **AND** 바꾸기를 누르고 비워 두면 `password`를 보내지 않아 비밀번호가 지워진다

#### Scenario: 주소를 관리하는 네트워크의 NIC

- **GIVEN** NIC가 서브넷이 있는 네트워크나 SDN 네트워크에 붙어 있다
- **WHEN** cloud-init 카드를 연다
- **THEN** 그 NIC에는 주소 칸 대신 네트워크가 주소를 관리한다는 글이 보이고, `networks`를 보낼 때 그 자리는 `{}`다

#### Scenario: NIC를 뺀다

- **GIVEN** NIC 둘에 각각 고정 주소를 넣었다
- **WHEN** 편집 화면에서 첫 NIC를 뺀다
- **THEN** 첫 NIC의 주소도 빠지고 남은 NIC는 제 주소를 그대로 갖는다

#### Scenario: user-data가 다른 칸을 대신한다

- **WHEN** 사용자·비밀번호·SSH 키 가운데 하나가 있는데 `user-data`를 넣는다
- **THEN** 저장하기 전에 그 칸들이 쓰이지 않는다고 화면에 알린다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 드라이브에는 준비된 ISO 볼륨만 넣는다 | `crates/orbivisor-api/src/vms.rs::cdrom_volume` `crates/orbivisor-types/src/vm.rs::CdromSpec` | `crates/orbivisor-api/tests/vms.rs::cdrom_media_must_be_ready_isos_shared_by_vms` | 시험 |
| 한 ISO를 여러 VM이 읽기 전용으로 함께 쓴다 | `crates/orbivisor-reconciler/src/resolve.rs::medium` `crates/orbivisor-qemu/src/cmdline.rs` | `crates/orbivisor-reconciler/tests/cdrom.rs::vms_share_an_iso_and_start_with_their_seed` `crates/orbivisor-api/tests/vms.rs::cdrom_media_must_be_ready_isos_shared_by_vms` | 시험 |
| 새로 넣는 ISO는 볼 수 있어야 한다 | `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-api/src/authz/mod.rs::require_isos` `crates/orbivisor-api/src/vms.rs::cdrom_media` | `crates/orbivisor-api/tests/permissions.rs::migrate_pools_isos_and_clone_folders_are_checked` | 시험 |
| HA와 복제 VM은 공유 풀의 ISO만 넣는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::set_vm_ha` | `crates/orbivisor-api/tests/vms.rs::cdrom_media_must_be_ready_isos_shared_by_vms` | 시험 |
| 노드 로컬 풀의 ISO는 VM을 그 노드에 둔다 | `crates/orbivisor-api/src/scheduler.rs::reaches_disks` `crates/orbivisor-api/src/vms.rs::check_cdrom_node` | `crates/orbivisor-api/tests/vms.rs::the_scheduler_keeps_a_local_iso_on_its_node` `crates/orbivisor-api/tests/vms.rs::cdrom_media_must_be_ready_isos_shared_by_vms` | 시험 |
| 노드 로컬 ISO가 든 VM은 옮기지 않는다 | `crates/orbivisor-api/src/vms.rs::local_cdrom` `crates/orbivisor-api/src/vms.rs::local_cdrom_iso` `crates/orbivisor-api/src/tasks/drain.rs` `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/vms.rs::start_cold_move` | `crates/orbivisor-api/tests/migrate.rs::cdroms_with_local_isos_do_not_migrate` `crates/orbivisor-api/tests/drain.rs::vms_with_a_local_iso_are_reported` | 시험 |
| CD-ROM 드라이브는 넷까지다 | `crates/orbivisor-types/src/vm.rs::validate` `crates/orbivisor-types/src/vm.rs::MAX_CDROMS` | `crates/orbivisor-types/src/vm.rs::validate_checks_cdrom_count_and_sata_ports` | 시험 |
| 부팅 순서는 디스크와 CD-ROM에서 겹치지 않는다 | `crates/orbivisor-types/src/vm.rs::validate` `crates/orbivisor-types/src/vm.rs::boot_slots` | `crates/orbivisor-types/src/vm.rs::validate_checks_boot_order_across_disks_and_cdroms` | 시험 |
| 값 없는 CD-ROM은 디스크 뒤에서 부팅한다 | `crates/orbivisor-types/src/vm.rs::effective_boot` `crates/orbivisor-reconciler/src/resolve.rs` | `crates/orbivisor-types/src/vm.rs::effective_boot_puts_cdroms_after_disks` `crates/orbivisor-reconciler/tests/cdrom.rs::vms_share_an_iso_and_start_with_their_seed` | 시험 |
| 매체 끝점은 한 드라이브의 매체만 바꾼다 | `crates/orbivisor-api/src/vms.rs::cdrom_media` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/hotplug.rs::hardware_changed` | `crates/orbivisor-api/tests/hotplug.rs::cdrom_media_change_while_running` `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` | 시험 |
| 드라이브 수와 부팅 순서는 도는 VM에서 바뀌지 않는다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::check_hot_change` `crates/orbivisor-types/src/hotplug.rs::changes` | `crates/orbivisor-api/tests/hotplug.rs::cdrom_drives_and_boot_order_wait_for_a_restart` | 시험 |
| 도는 VM의 매체는 새 매체를 연 뒤 트레이를 강제로 열어 바꾼다 | `crates/orbivisor-qemu/src/qmp.rs::change_drive_medium` `crates/orbivisor-driver/src/qemu.rs::change_medium` | `crates/orbivisor-driver/src/qemu.rs::change_medium_inserts_replaces_and_ejects` `crates/orbivisor-driver/src/qemu.rs::a_failed_medium_change_closes_what_it_opened` | 시험 |
| 모든 노드가 알릴 때만 드라이브와 cloud-init을 받는다 | `crates/orbivisor-types/src/node.rs::INSTALL_MEDIA` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::cdrom_media` | `crates/orbivisor-api/tests/cloud_init.rs::old_nodes_refuse_cdroms_and_cloud_init` | 시험 |
| cloud-init 값은 정해진 꼴과 한도만 받는다 | `crates/orbivisor-types/src/cloud_init.rs::validate` `crates/orbivisor-types/src/cloud_init.rs::check_ip` `crates/orbivisor-types/src/cloud_init.rs::valid_name` `crates/orbivisor-types/src/cloud_init.rs::SSH_KEY_TYPES` | `crates/orbivisor-types/src/cloud_init.rs::validate_checks_names_and_users` `crates/orbivisor-types/src/cloud_init.rs::validate_checks_ssh_keys` `crates/orbivisor-types/src/cloud_init.rs::validate_checks_networks` `crates/orbivisor-types/src/cloud_init.rs::validate_checks_dns_and_data` `crates/orbivisor-types/src/cloud_init.rs::rejects_typos` | 시험 |
| 비밀번호의 평문은 저장하지 않는다 | `crates/orbivisor-api/src/vms.rs::hash_password` `crates/orbivisor-api/src/vms.rs::crypt_password` `crates/orbivisor-types/src/cloud_init.rs::is_crypt_hash` | `crates/orbivisor-api/tests/cloud_init.rs::passwords_are_stored_as_sha512_crypt_and_never_returned` `crates/orbivisor-api/tests/cloud_init.rs::a_mask_needs_a_stored_password_and_hashes_are_kept` `crates/orbivisor-api/tests/cloud_init.rs::unsupported_crypt_hashes_are_refused` | 시험 |
| cloud-init이 평문으로 쓸 해시는 거절한다 | `crates/orbivisor-types/src/cloud_init.rs::is_unsupported_hash` | `crates/orbivisor-api/tests/cloud_init.rs::unsupported_crypt_hashes_are_refused` | 시험 |
| 직접 준 user-data는 만든 것을 대신하고 경고한다 | `crates/orbivisor-api/src/vms.rs::user_data_warning` `crates/orbivisor-types/src/cloud_init.rs::render_managed` | `crates/orbivisor-api/tests/cloud_init.rs::user_data_that_replaces_generated_fields_is_warned` `crates/orbivisor-types/src/cloud_init.rs::custom_user_data_replaces_the_generated_one` | 시험 |
| 켤 때마다 스펙으로 NoCloud 씨앗을 만들어 단다 | `crates/orbivisor-reconciler/src/resolve.rs` `crates/orbivisor-driver/src/qemu.rs::write_seed` `crates/orbivisor-qemu/src/iso9660.rs::cidata_files` | `crates/orbivisor-driver/src/qemu.rs::launch_writes_the_cloud_init_seed` `crates/orbivisor-reconciler/tests/cdrom.rs::vms_share_an_iso_and_start_with_their_seed` `crates/orbivisor-qemu/src/iso9660.rs::same_input_gives_the_same_bytes` | 시험 |
| 만든 user-data는 기본 사용자를 설정한다 | `crates/orbivisor-types/src/cloud_init.rs::render_managed` | `crates/orbivisor-types/src/cloud_init.rs::renders_the_four_nocloud_files` `crates/orbivisor-types/src/cloud_init.rs::minimal_settings_use_the_vm_name_and_distribution_defaults` | 시험 |
| 주소를 하나라도 주면 모든 NIC를 적는다 | `crates/orbivisor-types/src/cloud_init.rs::network_config` | `crates/orbivisor-types/src/cloud_init.rs::every_nic_is_written_once_any_address_is_set` | 시험 |
| instance-id는 씨앗 내용이 바뀔 때만 바뀐다 | `crates/orbivisor-types/src/cloud_init.rs::instance_id` `crates/orbivisor-types/src/cloud_init.rs::InstanceIdMode` | `crates/orbivisor-types/src/cloud_init.rs::instance_id_follows_the_content` `crates/orbivisor-types/src/cloud_init.rs::instance_id_vm_is_the_vm_id` | 시험 |
| 도는 VM의 cloud-init 변경은 다음 시작에 적용한다 | `crates/orbivisor-types/src/hotplug.rs::changes` `crates/orbivisor-types/src/hotplug.rs::seed_matches` `crates/orbivisor-api/src/vms.rs::check_migration` | `crates/orbivisor-api/tests/cloud_init.rs::cloud_init_changed_while_running_is_pending` `crates/orbivisor-types/src/hotplug.rs::cloud_init_changes_are_pending_until_restart` `crates/orbivisor-types/src/hotplug.rs::a_hot_plugged_nic_keeps_the_seed` | 시험 |
| CLI의 iso 명령은 ISO 볼륨만 다룬다 | `crates/orbivisorctl/src/media.rs::iso` `crates/orbivisorctl/src/media.rs::iso_rows` `crates/orbivisorctl/src/media.rs::watch_download` | `crates/orbivisord/tests/install_media.rs::cdroms_and_cloud_init_through_the_cli` `crates/orbivisorctl/src/media.rs::iso_list_rows` | 시험 |
| CLI의 vm cdrom은 매체와 드라이브를 바꾼다 | `crates/orbivisorctl/src/media.rs::vm_cdrom` `crates/orbivisorctl/src/media.rs::change_medium` | `crates/orbivisord/tests/install_media.rs::cdroms_and_cloud_init_through_the_cli` | 시험 |
| CLI의 vm create와 vm set은 매체와 cloud-init을 옵션으로 받는다 | `crates/orbivisorctl/src/media.rs::parse_boot` `crates/orbivisorctl/src/media.rs::cloud_init_update` `crates/orbivisorctl/src/cli.rs::media_set` `crates/orbivisorctl/src/media.rs::CloudInitArgs` `crates/orbivisorctl/src/media.rs::key_lines` | `crates/orbivisorctl/src/media.rs::parses_boot_lists` `crates/orbivisorctl/src/media.rs::updates_an_existing_cloud_init` `crates/orbivisorctl/src/cli.rs::vm_set_cloud_init_and_boot_order` `crates/orbivisorctl/src/media.rs::reads_passwords` `crates/orbivisorctl/src/media.rs::reads_ssh_keys_from_a_file` | 시험 |
| 웹은 쓰지 않는 ISO만 지우고 쓸 수 있는 ISO만 고르게 한다 | `web/src/isos/IsoView.tsx` `web/src/isos/isos.ts::usedBy` `web/src/isos/isos.ts::choosableIsos` `web/src/vms/detail/HardwareTab.tsx::Cdroms` `web/src/vms/form/CdromsSection.tsx::CdromsSection` | `web/src/isos/isos.test.ts` `web/src/vms/VmDetailPage.test.tsx` `web/src/isos/IsoView.test.tsx` `web/src/vms/VmFormPage.test.tsx` | 시험 |
| 웹의 cloud-init 카드는 틀린 값을 보내지 않고 저장된 비밀번호를 지킨다 | `web/src/vms/cloudInit.ts::cloudInitErrors` `web/src/vms/cloudInit.ts::toCloudInit` `web/src/vms/cloudInit.ts::userDataWarning` `web/src/vms/form/CloudInitSection.tsx::CloudInitSection` `web/src/vms/form/useVmEdit.tsx` | `web/src/vms/cloudInit.test.ts` `web/src/vms/VmFormPage.test.tsx` `web/src/sdn/vmNics.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-17-install-media-cloud-init-design.md`와 계획 57이 ISO 볼륨, CD-ROM 드라이브, 부팅 순서, cloud-init 씨앗과
    기능 `install-media`를 만들었다.
  - 계획 88이 `cloud_init.instance_id`와 `user_data`를 누구에게나 가리는 규칙을 더했다(코드 주석과 안내서로 확인, 계획 본문은 읽지 않음).
  - 계획 116은 지도에 계보로 적힌 메뉴 정리 계획이다. 본문은 읽지 않았고 이 스펙의 동작을 여기서 끌어오지 않았다.
- **실기 확인**: 계획 57을 "실험실", "확인하지", "확인 못"으로 검색해 확인하지 않았다고 밝힌 동작을 찾지 못했다. 계획을 통독하지는 않았다.
  `crates/orbivisord/tests/install_media.rs`의 `guest` 모듈이 KVM에서 실제 설치 ISO와 클라우드 이미지를 켜 보지만, 이 작업에서 돌리지 않았다.
- **문서와 코드의 차이**:
  - 설계 §9 — `user_data`는 VM 쓰기 권한자에게 그대로 보인다 — 코드는 누구에게나 `********`로 가린다(안내서는 맞다). 규칙의 주인은 `vm-config`다.
  - `crates/orbivisor-api/src/vms.rs::mask_data`의 주석 — 쓰기 권한이 있으면 `user_data`·`vendor_data`가 그대로다 — `mask_spec`은
    `mask_password`로 `user_data`를 먼저 가린다.
  - `POST /vms/{key}/cdrom`의 API 설명은 머리 `orbivisor-task`만 적는다 — 코드는 `user_data`와 쓰이지 않는 칸이 함께 있으면 `orbivisor-warning`도 준다
    (설계 §8은 이 끝점도 경고한다고 적었다).
  - 설계 §10 — instance-id는 VM id와 네 내용의 해시다 — 코드는 NIC에 IPAM 주소(`ips`)가 있으면 그 주소도 해시에 넣는다.
  - `docs/guide/vms.md` 설치 매체와 cloud-init — 실행 중 cloud-init을 켜고 끄면 마이그레이션은 409 `restart_required`다 — 코드는 장치 차이를 먼저 보아
    409 `vm_busy`다(`crates/orbivisor-api/src/vms.rs::check_migration`). 아래 결함 의심과 같은 자리다.
  - 같은 절, 설계 §11과 `POST /vms/{key}/migrate`의 API 설명 — 호스트 이름 없는 VM의 이름을 바꿔도 마이그레이션이 막힌다 — VM 이름을 바꾸는 API를 찾지
    못했다. 고치기 본문은 `labels`와 `spec`만 받는다(`crates/orbivisor-api/src/resources.rs::UpdateRequest`). 견주는 함수는 이름도 본다.
  - 설계 §12 — 웹 메뉴 "ISO 이미지"(`/isos`)다 — 지금은 이미지 화면의 탭 `/images?tab=iso`이고 `/isos`는 그리로 보낸다(`web/src/layout/nav.ts`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 한 ISO를 여러 VM이 읽기 전용으로 함께 쓴다: 읽기 전용으로 여는 것은 `crates/orbivisor-qemu/src/cmdline.rs`의 명령줄 시험이 따로 본다.
  - 새로 넣는 ISO는 볼 수 있어야 한다: "이미 들어 있는 ISO", "매체 끝점으로 다시 넣기".
  - HA와 복제 VM은 공유 풀의 ISO만 넣는다: "로컬 ISO가 든 VM의 HA를 켠다"(시험은 만들기만 본다).
  - 노드 로컬 풀의 ISO는 VM을 그 노드에 둔다: "스케줄러가 둔 도는 VM", "이미 그 노드에서 쓰던 ISO".
  - 노드 로컬 ISO가 든 VM은 옮기지 않는다: "꺼서 옮기기".
  - 매체 끝점은 한 드라이브의 매체만 바꾼다: "이미 들어 있는 매체", "템플릿"의 빼기.
  - 드라이브 수와 부팅 순서는 도는 VM에서 바뀌지 않는다: "끄면서 드라이브 더하기".
  - 도는 VM의 매체는 새 매체를 연 뒤 트레이를 강제로 열어 바꾼다: "새 매체를 열지 못한다"(시험은 넣기 단계의 실패만 본다).
  - 드라이브 수·부팅 순서·cloud-init 값의 한도는 시험이 타입 검증의 오류만 단언한다. HTTP 400으로 답하는 것은 코드로 확인했다.
  - instance-id는 씨앗 내용이 바뀔 때만 바뀐다: `instance_id: vm`의 409.
  - 도는 VM의 cloud-init 변경은 다음 시작에 적용한다: "씨앗이 그대로인 변경". "켜기와 끄기"와 "실행 중 NIC를 붙였다"는 타입의 단위 시험이 보류와
    씨앗 견주기를 본다.
  - CLI의 iso 명령은 ISO 볼륨만 다룬다: "받기"의 출력과 `--no-wait`, `--pool`과 함께 쓴 `-o json`, "디스크 볼륨 지우기".
  - CLI의 vm cdrom은 매체와 드라이브를 바꾼다: "꺼진 VM에 드라이브 더하기"의 명령 전체(드라이브 값은 단위 시험이 본다), "없는 드라이브 빼기".
  - CLI의 vm create와 vm set은 매체와 cloud-init을 옵션으로 받는다: `--boot`가 틀렸을 때 VM을 만들거나 고치지 않는 것, "IPv6만 주기"의 서버 쪽 결과와
    이미 있던 IPv4 설정이 남는 것, 비밀번호를 두 번 묻기.
  - 웹은 쓰지 않는 ISO만 지우고 쓸 수 있는 ISO만 고르게 한다: VM 목록을 읽지 못했을 때 지우기를 막는 것, 하드웨어 기록이 없는 VM의 편집 화면.
  - 웹의 cloud-init 카드는 틀린 값을 보내지 않고 저장된 비밀번호를 지킨다: "NIC를 뺀다".
- **다루지 않는 것**:
  - ISO 볼륨의 올리기·받기 규칙(풀 종류, raw만, 내용 확인, 사설 주소, 체크섬)과 `volume download` — `volume-import`. 풀 폴더에서 가져오기 —
    `pool-import-folder`. ISO 지우기, 지우는 중인 ISO 넣기, 크기 바꾸기 — `volumes`
  - 웹 편집에서 cloud-init을 계속 쓰면 기존 `cloud_init.instance_id`를 보존하고 끄면 `cloud_init`을 보내지 않는 규칙(`Q-236`) — `vm-config`
  - cloud-init 비밀의 가림과 가린 값 되보내기, `guest_os: windows`의 USB CD-ROM — `vm-config`. 만들기 전 미리 확인 — `vm-create-check`,
    만들기 화면 — `vm-create-wizard`
  - 매체 바꾸기의 Task와 실패한 뒤의 스펙·기록·보류·다시 하기, 켜는 동안 바뀐 매체 — `vm-hotplug`
  - SATA 디스크는 q35만, CD-ROM·cloud-init·게스트 도구 드라이브와 합쳐 여섯까지, 디스크를 붙일 때의 부팅 순서 겹침 — `vm-disks`
  - 주소를 관리하는 네트워크의 NIC에 cloud-init 주소를 줄 때의 400 `cloud_init_managed_nic`과 그 NIC의 `network-config` — `ipam-dhcp`
  - 게스트 도구 CD와 씨앗에 더하는 설치 스크립트 — `guest-tools`. 템플릿 초안의 cloud-init 제한 — `image-library`.
    복제본의 같은 주소·이름 경고 — `templates-clones`. 한꺼번에 만들 때의 호스트 이름과 주소 — `vm-batch`
  - 백업 복원에서 없는 ISO의 드라이브 비우기와 `--ip` 주소 바꾸기 — `backup-restore`. 옛 노드가 있는 클러스터로 백업을 받을 때 드라이브와 cloud-init 버리기 —
    `backup-copies`
  - 마이그레이션의 나머지 거절 — `live-migration`, 꺼서 옮기기의 나머지 거절 — `cold-move`. 노드 비우기의 결과 — `node-maintenance`
  - Terraform의 VM 자원 — `vm-config`, 선언형 문서의 비밀 참조 — `declarative-compare`
- **남은 의문**:
  - 대장 `Q-92`: 공유 풀을 로컬로 되돌릴 때 CD-ROM의 ISO를 보지 않는다. 노드 로컬 ISO가 VM을 그 노드에 묶는 규칙과 뿌리가 같다.
  - 대장 `Q-94`: 언마운트 검사가 CD-ROM의 ISO를 세지 않는다.
  - 대장 `Q-75`·`Q-779`: 볼 수 없는 것과 없는 것의 응답 코드가 다르다. ISO도 볼 수 없으면 404, 없으면 400이고 문구는 같다
    (`crates/orbivisor-api/src/authz/mod.rs::require_isos`, `crates/orbivisor-api/src/vms.rs::cdrom_volume`).
  - `결함 의심`: 템플릿의 매체를 막는 규칙이 길마다 다르다. `POST /vms/{key}/cdrom`은 템플릿에 ISO를 넣는 요청을 409 `vm_is_template`으로 거절하지만,
    `PUT /vms/{key}`는 템플릿의 디스크 목록만 비교하므로 `cdroms[].iso`를 바꿀 수 있다. `POST`의 빼기도 막지 않는다. 앵커는
    `crates/orbivisor-api/src/vms.rs::cdrom_media`, `crates/orbivisor-api/src/vms.rs::check_template_spec`. 코드로만 확인, 재현하지 않음.
  - 대장 `Q-228`: 앞 단계가 실패해 하지 않은 매체 바꾸기는 보류로 남지 않는다. 그래서 매체 바꾸기 실패는 이 스펙의 요구사항으로 쓰지 않았다.
  - `결함 의심`: 복제·배포의 `cloud_init` 덮어쓰기가 가린 `user_data`·`vendor_data`를 글자 그대로 저장한다. 덮어쓰기는 비밀번호의 `********`만 빼고, 새 VM은
    `POST /vms`의 준비 단계를 거치지 않아 새 VM의 user-data가 `********`가 되고 템플릿의 것을 잃는다. 만들기와 고치기는 같은 값을 거절하거나 저장된 값으로
    되돌린다. 이미지에서 만드는 템플릿 초안도 비밀번호의 가린 값만 거절한다. 웹과 CLI의 배포는 빈 값에서 시작해 가린 값을 보내지 않으므로, 읽은 스펙을
    되보내는 API 사용자가 겪는다. 고칠 곳은 `templates-clones`의 코드다. 앵커는 `crates/orbivisor-api/src/snapshots.rs::overrides`,
    `crates/orbivisor-types/src/template.rs::merge_cloud_init`, `crates/orbivisor-api/src/vms.rs::keep_masked_data`,
    `crates/orbivisor-api/src/images.rs::draft`. 코드로만 확인, 재현하지 않음.
  - `결함 의심`: 도는 VM에서 cloud-init을 켜거나 끄면 마이그레이션 거절이 풀 수 없는 방법을 알려 준다. 409 `vm_busy`이고 문구는 ``run `vm hotplug` or
    restart it``이지만, cloud-init은 켤 때만 바뀌어 `vm hotplug`로는 풀리지 않는다. 안내서는 켜고 끄기도 `restart_required`라고 하고, 코드 주석도 기다려도
    풀리지 않으므로 `vm_busy`가 아니라고 한다. 앵커는 `crates/orbivisor-api/src/vms.rs::check_migration`,
    `crates/orbivisor-types/src/hotplug.rs::devices_match`. 코드로만 확인, 재현하지 않음.
  - `결함 의심`: 실패한 매체 바꾸기를 같은 명령으로 다시 부르면 하지 않고 끝났다고 답한다. 스펙은 이미 새 매체라 바뀐 하드웨어가 없다고 보고 Task 없이 200이며,
    CLI는 `vm web: tools inserted in cdrom1`을 찍는다. 게스트에는 새 매체가 없다. `vm hotplug`나 웹의 다시 적용으로만 다시 할 수 있다. 앵커는
    `crates/orbivisor-api/src/vms.rs::write_spec`, `crates/orbivisor-types/src/hotplug.rs::hardware_changed`,
    `crates/orbivisorctl/src/cli.rs::hotplug_result`. 코드로만 확인, 재현하지 않음.
  - `결함 의심`: 넣기 단계에서 실패하면 기록이 옛 매체로 남는다. 옛 매체를 뺀 뒤 새 매체를 넣다 실패하면 드라이브는 비지만 `status.hardware.cdroms`에는 옛 ISO가
    남아, 다시 하기 전까지 `iso list`의 `USED-BY`, ISO 지우기, `cdrom_local`이 옛 ISO를 쓰는 중으로 본다. 드라이버의 시험은 실패한 뒤 드라이브가 빈다고
    단언하고, Task는 기록을 고치지 않는다. 앵커는 `crates/orbivisor-qemu/src/qmp.rs::change_drive_medium`, `crates/orbivisor-api/src/tasks/hotplug.rs::apply`.
    코드로만 확인, 재현하지 않음.
  - `결함 의심`: 웹의 SATA 포트 셈이 게스트 도구 드라이브를 빼먹는다. 화면은 SATA 디스크·CD-ROM·cloud-init만 더하지만 서버는 `guest_agent.install`도 세므로,
    화면을 통과한 구성이 400으로 거절될 수 있다. 규칙의 주인은 `vm-disks`다. 앵커는 `web/src/vms/form.ts::cdromErrors`,
    `crates/orbivisor-types/src/vm.rs::validate`. 코드로만 확인, 재현하지 않음.
