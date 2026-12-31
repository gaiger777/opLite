# vm-config

> 기준 main `439f0bb0` (2026-12-31) · 도메인 compute · 계보 계획 1, 4, 5, 8, 85, 136, 137, 96-8, 175, 176, 177, 194 · 안내서 `docs/guide/web-ui.md#상세-화면과-파괴-동작`, `docs/guide/ft.md`

## Purpose

VM 하나의 기록을 만들고, 보고, 설정을 바꾸고, 지운다. 운영자와 폴더 사용자가 API·CLI·웹·Terraform으로 쓰며, 서버는 틀린 스펙과
다른 작업과 부딪치는 변경을 저장하기 전에 거절한다. VM을 켜고 끄는 일과 장치마다의 자세한 규칙은 다른 capability가 맡는다.

이 문서에서 이중화(FT) 편집 제한은 `spec.ft`가 있거나 `status.ft`에 진행 중인 짝(`seeding`·`protected`), 보조 노드, 사본 또는 합칠 덧씌움이 남은 동안 적용된다. 일반 `PUT`에서 `ft`를 빼도 기존 설정은 유지된다.

## Requirements

### Requirement: 목록은 볼 수 있는 VM만 준다

`GET /vms`는 부른 사람이 볼 수 있는 VM(`vm`)만 `{revision, items}`로 돌려주고 `label` 조건이 있으면 그 레이블을 모두 가진 VM만 남겨야 한다(SHALL).

#### Scenario: 폴더 사용자의 목록

- **GIVEN** 폴더 A에 VM `a1`·`a2`, 폴더 B에 `b1`, 루트에 `r1`이 있고 alice는 폴더 A의 권한만 있다
- **WHEN** alice와 관리자가 각각 `GET /vms`를 부른다
- **THEN** alice는 `a1`·`a2`만, 관리자는 넷을 모두 받는다

#### Scenario: 레이블로 거르기

- **GIVEN** VM `vm-a`는 레이블 `k8s.orbivisor.io/cluster=a`, `vm-b`는 `k8s.orbivisor.io/cluster=b`다
- **WHEN** `GET /vms?label=k8s.orbivisor.io/cluster=b`를 부른다
- **THEN** `vm-b`만 받는다. `label`을 여러 번 주면 모두 맞는 VM만 남고, 값 없이 키만 주면 그 키가 있는 VM이 남는다

#### Scenario: 빈 레이블 키

- **WHEN** `GET /vms?label==x`를 부른다
- **THEN** 400 `label: give key=value or key`다

### Requirement: VM은 id나 이름으로 본다

`GET /vms/{key}`는 `{key}`가 UUID면 id로, 아니면 이름으로 VM을 찾고, 없는 VM과 볼 수 없는 VM에 같은 404 `not_found`를 줘야 한다(SHALL).

#### Scenario: 없는 VM

- **WHEN** 관리자가 없는 이름 `missing`으로 `GET /vms/missing`을 부른다
- **THEN** 404 `not_found`(`vm "missing" not found`)다

#### Scenario: 볼 수 없는 VM

- **GIVEN** VM `b1`은 alice에게 권한이 없는 폴더에 있다
- **WHEN** alice가 `GET /vms/b1`과 `DELETE /vms/b1`을 부른다
- **THEN** 둘 다 404이고, 보기의 글은 `vm "b1" not found`로 없는 VM과 같은 꼴이다

### Requirement: 응답은 cloud-init의 비밀을 가린다

VM을 담은 응답은 cloud-init의 `password`와 `user_data`를 누구에게나, `vendor_data`를 VM을 바꿀 수 없는 사람에게 `********`로 가리고, 가린 값을 그대로 되보내면 저장된 값을 남겨야 한다(SHALL).

#### Scenario: 관리자와 보기만 하는 사용자

- **GIVEN** VM `web`의 cloud-init에 `user_data`와 `vendor_data`가 있다
- **WHEN** 관리자와 viewer가 `GET /vms/web`을 부른다
- **THEN** `user_data`는 둘 다 `********`이고, `vendor_data`는 관리자에게만 그대로 보인다

#### Scenario: 받은 스펙을 고쳐 되보내기

- **GIVEN** `web`의 비밀번호가 저장돼 있다
- **WHEN** `password`가 `********`인 채 `hostname`만 바꿔 `PUT /vms/web`을 보낸다
- **THEN** 200이고 저장된 비밀번호 해시는 그대로다

#### Scenario: 저장된 값이 없는 가린 값

- **WHEN** `password`가 `********`인 cloud-init으로 새 VM을 만든다
- **THEN** 400 `cloud_init.password: give a new password`이고 VM이 생기지 않는다

### Requirement: 만들기는 폴더의 vm.create와 붙이는 자원의 권한이 필요하다

`POST /vms`는 `spec.folder`에 `vm.create`가 있고 새로 붙이는 네트워크·볼륨·ISO·GPU·노드 그룹을 쓸 권한이 있는 사람의 요청만 받아야 한다(SHALL).

#### Scenario: 공유 폴더 연결

- **WHEN** VM을 만들거나 붙인 공유 폴더 설정을 변경한다
- **THEN** 결과 목록이 비어 있지 않으면 변경하지 않은 연결만 있어도 `shared-folders`가 공통이어야 한다. 비어 있으면 이 기능 검사를 건너뛴다. 새로 붙이거나 바꾸는 항목은 준비 상태와 `share.use`를 확인하고, 볼 수 없는 폴더는 없는 폴더처럼 처리한다
- **AND** VM 한 대에 최대 네 개를 붙인다. 잘못된 태그는 스펙 검사에서 거절한다

#### Scenario: USB 참조와 보장량을 포함한 VM 변경

- **WHEN** 보장량을 0으로 명시하고 클러스터의 메모리 회수는 꺼져 있다
- **THEN** 보장은 0부터 `memory_mib`까지다. 0을 지정한 경우에도 `memory-reclaim` 기능을 확인한다. USB를 새로 붙일 때는 별도로 `usb.use` 권한과 장치를 확인한다

#### Scenario: 폴더를 주지 않은 폴더 사용자

- **GIVEN** alice는 폴더 A에서만 `vm.create`가 있다
- **WHEN** alice가 `folder` 없이 VM을 만든다
- **THEN** 400 `folder_required`다. 볼 수 없는 폴더 B를 주면 404, 폴더 A를 주면 201이다

#### Scenario: 볼 수 없는 네트워크

- **GIVEN** 네트워크 `lan-b`는 alice가 볼 수 없는 폴더에 있다
- **WHEN** alice가 폴더 A에 `lan-b` NIC를 가진 VM을 만든다
- **THEN** 404이고 VM이 생기지 않는다. 볼 수 있는 `lan-a`면 201이다

#### Scenario: 보기만 하는 사용자

- **WHEN** viewer가 `POST /vms`를 부른다
- **THEN** 403 `forbidden`이다. 같은 사용자의 `GET /vms`는 200이다

#### Scenario: 기존 루트로 컨테이너를 만든다

- **WHEN** 필요한 자원 권한이 있는 `operator`가 `vm.container` 없이 일반 격리와 강한 격리의 컨테이너를 각각 `POST /vms`로 만든다
- **THEN** 일반 격리는 403이고 적합한 `guest-rootfs`를 붙인 강한 격리는 201이다

### Requirement: 이름은 규칙을 지키고 겹치지 않는다

VM 이름은 1~63자의 영문 소문자·숫자·`-`로 `-`로 시작하거나 끝나지 않고 UUID 모양이 아니어야 하며, 같은 이름의 VM이 있으면 만들기를 409 `name_taken`으로 거절해야 한다(SHALL).

#### Scenario: 이름 겹침

- **GIVEN** VM `web`이 있다
- **WHEN** 이름 `web`으로 VM을 만든다
- **THEN** 409 `name_taken`이다. 다른 노드가 동시에 받은 같은 이름의 만들기도 하나만 저장된다

#### Scenario: UUID 모양의 이름

- **WHEN** 이름을 `01900000-0000-7000-8000-000000000001`로 만든다
- **THEN** 400이다

### Requirement: 스펙은 저장 전에 검증하고 빠진 칸은 기본값으로 채운다

만들기와 바꾸기는 모르는 칸과 범위 밖 값을 400으로 거절하고, 빠진 칸은 소켓 1, 펌웨어 `uefi`, 전원 `stopped`, 디스크와 NIC 없음으로 채워야 한다(SHALL).

#### Scenario: 최소 스펙

- **WHEN** 코어 수와 메모리만 정해 VM을 만든다
- **THEN** 201이고 답의 `power`는 `stopped`, `node`는 비어 있다

#### Scenario: 범위 밖 메모리

- **WHEN** `memory_mib`를 1로 만든다
- **THEN** 400 `invalid_request`다. 메모리는 64 MiB부터다

#### Scenario: 모르는 칸

- **WHEN** 스펙에 없는 칸을 넣어 만들거나 고친다
- **THEN** 400이고 아무것도 저장하지 않는다

#### Scenario: 핫플러그 상한

- **WHEN** `max_vcpus`를 지금 vCPU 수보다 작게, 또는 `max_memory_mib`를 128의 배수가 아니게 준다
- **THEN** 400이다. 상한은 256 vCPU와 524288 MiB다

### Requirement: 머신 종류는 노드의 CPU 아키텍처를 따른다

API는 `POST /vms`에 `spec.machine`이 없으면 노드의 아키텍처로 `q35`나 `virt`를 고르고, 만들기와 바꾸기에서 지정한 노드의 아키텍처와 맞지 않는 머신을 400 `machine_arch_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 머신 생략

- **GIVEN** 위트니스를 뺀 노드가 모두 `x86_64`다
- **WHEN** `machine` 없이 만든다
- **THEN** `q35`로 저장된다. 모두 `aarch64`면 `virt`다

#### Scenario: 바꾸기에서 머신 생략

- **WHEN** `machine`을 뺀 스펙으로 `PUT /vms/web`을 보낸다
- **THEN** 400이다. 서버가 머신을 채우는 것은 만들기뿐이다

#### Scenario: 아키텍처가 섞인 클러스터

- **GIVEN** `x86_64`와 `aarch64` 노드가 함께 있고 노드를 지정하지 않았다
- **WHEN** `machine` 없이 만든다
- **THEN** 400 `give spec.machine: the cluster has nodes of more than one architecture`다

#### Scenario: 노드와 맞지 않는 머신

- **GIVEN** 노드 `node1`은 `x86_64`다
- **WHEN** `node1`을 지정하고 `machine: virt`로 만들거나 고친다
- **THEN** 400 `machine_arch_mismatch`다. 아키텍처를 아직 모르는 노드면 통과한다

### Requirement: NIC의 MAC은 서버가 채우고 겹치지 않는다

MAC이 없는 NIC에는 `52:54:00:`으로 시작하는 MAC을 채워 저장하고, 다른 VM이 쓰는 MAC은 409 `mac_in_use`로 거절해야 한다(SHALL).

#### Scenario: MAC 생략

- **WHEN** MAC 없는 NIC 하나로 VM을 만든다
- **THEN** 답의 그 NIC에 `52:54:00:`으로 시작하는 MAC이 있다. 그 MAC을 담은 스펙으로 고치면 그대로 남고, MAC을 빼고 고치면 새 MAC을 받는다

#### Scenario: 다른 VM의 MAC

- **GIVEN** VM `web`의 NIC MAC이 `52:54:00:00:00:01`이다
- **WHEN** 같은 MAC으로 VM `db`를 만든다
- **THEN** 409 `mac_in_use`다

### Requirement: 디스크와 네트워크는 있는 것만 붙인다

만들기와 바꾸기는 있는 네트워크와 준비된 볼륨만 받고, 다른 VM이 쓰는 볼륨은 409 `volume_in_use`로 거절해야 한다(SHALL).

#### Scenario: 없는 네트워크

- **WHEN** 없는 네트워크 `nope`의 NIC로 만든다
- **THEN** 400 `network "nope" not found`다

#### Scenario: 준비되지 않은 볼륨

- **GIVEN** 볼륨 `disk0`은 아직 만드는 중이다
- **WHEN** `disk0`을 붙여 VM을 만든다
- **THEN** 409 `volume_not_ready`다

#### Scenario: 다른 VM의 볼륨

- **GIVEN** 볼륨 `disk0`이 VM `web`에 붙어 있다
- **WHEN** `disk0`을 붙여 VM `db`를 만든다
- **THEN** 409 `volume_in_use`다. 공유로 표시한 볼륨은 `shared-disks`의 규칙을 따른다

#### Scenario: 두 번 적은 볼륨과 ISO

- **WHEN** 디스크 목록에 `disk0`을 두 번 적거나, ISO 볼륨 `ubuntu`를 디스크로 적는다
- **THEN** 400이고 글은 각각 `volume "disk0" is attached more than once`와 `volume "ubuntu" is an ISO image; attach it as a CD-ROM`이다

#### Scenario: 지우는 중인 볼륨

- **GIVEN** 볼륨 `disk0`을 지우는 Task가 끝나지 않았다
- **WHEN** `disk0`을 붙여 VM을 만들거나 고친다
- **THEN** 409 `volume_in_use`이고 글에 그 Task의 id가 있다

#### Scenario: 받은 볼륨에 템플릿용 에이전트를 설치 중이다

- **WHEN** 카탈로그에서 받은 볼륨에 에이전트를 넣는 작업이 끝나기 전에 VM 디스크로 붙인다
- **THEN** 409 `volume_in_use`로 거절하고 진행 중인 작업 id를 알린다

### Requirement: 지정한 노드는 VM을 둘 수 있어야 한다

`spec.node`로 준 노드가 없으면 400으로, 위트니스이거나 새로 줄 때 유지보수 중이면 409 `node_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 위트니스

- **GIVEN** 노드 `w`는 위트니스다
- **WHEN** `w`를 지정해 VM을 만든다
- **THEN** 409 `node_unavailable`(`node "w" is a witness node and cannot run VMs`)이다

#### Scenario: 유지보수 중인 노드

- **GIVEN** 노드 `node2`가 유지보수 중이다
- **WHEN** VM의 노드를 `node2`로 새로 정한다
- **THEN** 409 `node_unavailable`(`node "node2" is in maintenance and cannot take VMs; end maintenance first`)이다. 이미 `node2`에 정해져
  있던 VM의 다른 칸은 고칠 수 있다

### Requirement: 켜진 채 만들면 노드를 고른다

전원을 `running`으로 만들면서 노드를 주지 않으면 서버가 VM을 둘 노드를 골라 함께 저장하고, 둘 노드가 없으면 VM을 만들지 않고 409로 까닭을 알려야 한다(SHALL).

#### Scenario: 꺼진 채 만들기

- **WHEN** 전원을 정하지 않고 만든다
- **THEN** 노드를 고르지 않는다(`node`가 비어 있다)

#### Scenario: 둘 노드가 없음

- **GIVEN** 하나뿐인 노드가 유지보수 중이다
- **WHEN** 관리자가 `power: running`으로 만든다
- **THEN** 409 `no_node`이고 `details.nodes`에 노드마다의 까닭이 있다. VM은 생기지 않는다

#### Scenario: 노드를 볼 수 없는 사용자

- **GIVEN** 같은 상황에서 alice에게 클러스터 루트의 읽기 권한이 없다
- **WHEN** alice가 `power: running`으로 만든다
- **THEN** 409 `no_node`이지만 `details`에 노드 이름과 까닭이 없다

### Requirement: guest_os는 Arm용 Windows의 장치를 정한다

API는 `spec.guest_os`에 `windows`만 허용하고 이중화 편집 제한이 없는 꺼진 VM에서만 변경을 받아야 하며, 노드는 `windows`와 `virt`를 함께 쓸 때만 화면을 `ramfb`로, CD-ROM과 cloud-init 드라이브를 USB 저장 장치로 설정해야 한다(SHALL).

#### Scenario: virt와 q35

- **GIVEN** `guest_os: windows`인 VM 둘의 머신이 하나는 `virt`, 하나는 `q35`다
- **WHEN** 노드가 두 VM의 QEMU 명령줄을 만든다
- **THEN** `virt`는 `ramfb`와 USB CD-ROM을 쓰고, `q35`의 명령줄은 `guest_os`가 없을 때와 같다

#### Scenario: 켜진 VM

- **GIVEN** 이중화 편집 제한이 없는 VM `win`이 켜져 있다
- **WHEN** `PUT /vms/win`으로 `guest_os`를 바꾼다
- **THEN** 409 `vm_running`이다. 꺼진 VM이면 200이다

#### Scenario: 옛 노드가 남은 클러스터

- **GIVEN** 기능 `guest-os`를 알리지 않은 노드가 있다
- **WHEN** `guest_os`를 넣어 VM을 만든다
- **THEN** 409 `cluster_upgrading`이고 글에 그 노드가 나온다

#### Scenario: 이중화 중 게스트 OS 변경

- **GIVEN** 모든 노드가 `guest-os`를 지원하고 VM `win`에 `spec.ft`가 있으나 `guest_os`는 없다
- **WHEN** 다른 설정은 그대로 두고 `guest_os`를 `windows`로 바꾼다
- **THEN** 실행 여부를 검사하기 전에 409 `ft_active`로 거절하며 꺼진 상태에서도 같다

### Requirement: 바꾸기는 스펙과 레이블을 통째로 바꾼다

`PUT /vms/{key}`는 `vm.config`가 있는 사람의 요청을 받아 보낸 `spec`과 `labels`로 서버가 정하는 칸을 뺀 VM의 설정 전체를 바꾸고 200과 새 VM을 돌려줘야 한다(SHALL).

#### Scenario: 레이블 바꾸기

- **WHEN** `PUT /vms/web`에 받은 스펙과 `labels: {"tier": "web"}`을 보낸다
- **THEN** 답의 레이블은 `tier=web`이다. `labels`를 빼고 보내면 레이블이 모두 없어진다

#### Scenario: 폴더 사용자의 바꾸기

- **GIVEN** alice가 폴더 A에서 operator다
- **WHEN** alice가 자기 폴더의 `a2`의 `memory_mib`를 512로 바꾼다
- **THEN** 200이다

### Requirement: 폴더·이전 출처·템플릿·이중화 설정은 일반 편집으로 바뀌지 않는다

`PUT /vms/{key}`는 `spec.folder`를 바꾸는 요청을 400으로 거절하고, 만들 때 서버만 다는 이전 출처 레이블과 `spec.template`, `spec.ft`는 요청에 무엇이 있든 지금 값으로 남겨야 한다(SHALL).

#### Scenario: 일반 편집에서 이중화 설정을 빼고 보낸다

- **GIVEN** 이중화를 켠 VM `web`에 `spec.ft`가 있다
- **WHEN** `PUT /vms/web`에 `ft`를 빼고 레이블 `team`을 `x`로 바꿔 보낸다
- **THEN** 200이고 레이블은 바뀌지만 이중화 설정은 남는다
- **AND** 같은 VM의 메모리 크기를 바꾸거나 디스크를 더하면 409 `ft_active`다

#### Scenario: 폴더 바꾸기

- **GIVEN** VM `a2`가 폴더 A에 있다
- **WHEN** 스펙의 `folder`를 폴더 B로 바꿔 보낸다
- **THEN** 400이고 글은 `POST /folders/{id}/members`로 옮기라고 알린다

#### Scenario: 이전 출처 레이블

- **GIVEN** VM `web`에 서버가 단 레이블 `orbivisor.io/migrated-from`이 있다
- **WHEN** 이 레이블을 빼거나 다른 값으로 바꿔 `PUT`을 보낸다
- **THEN** 200이고 레이블은 앞의 값 그대로다

#### Scenario: 만들 때의 이전 출처

- **WHEN** `POST /vms?migrated_from=disk_image`로 VM을 만든다
- **THEN** 답에 레이블 `orbivisor.io/migrated-from=disk_image`가 있다. 질의 없이 본문의 `labels`에 적은 이 레이블은 버리고, VM에 다른 값
  `migrated_from=orbivisor`를 주면 400이다

#### Scenario: 템플릿 표시

- **GIVEN** `base`는 템플릿이고 `web`은 보통 VM이다
- **WHEN** `template`을 뺀 스펙으로 `base`를, `template: true`인 스펙으로 `web`을 고친다
- **THEN** 둘 다 200이고 `base`는 템플릿으로, `web`은 보통 VM으로 남는다

#### Scenario: 컨테이너 여부를 바꾼다

- **WHEN** VM에 `container: {}`를 더하거나 기존 컨테이너에서 이 칸을 제거한다
- **THEN** 두 경우 모두 400 `container_immutable`이다

### Requirement: 바꾸기는 읽은 뒤의 변경을 덮어쓰지 않는다

`If-Match`가 있는 `PUT /vms/{key}`는 VM의 revision이 다르면 스펙의 값을 검증하기 전에 412 `revision_mismatch`로 거절하고, 없으면 최신 VM 위에서 다시 검증한 뒤에만 저장해야 한다(SHALL).

#### Scenario: 낡은 revision

- **GIVEN** VM `web`을 읽은 뒤 다른 사람이 먼저 고쳤다
- **WHEN** 읽은 revision을 `If-Match`로 `PUT`을 보낸다
- **THEN** 412 `revision_mismatch`이고, `memory_mib: 1`처럼 값이 범위를 벗어났더라도 400이 아니라 412다
- **AND** 모르는 칸처럼 본문의 꼴이 틀린 400과 진행 중인 작업의 409는 412보다 먼저다

#### Scenario: 숫자가 아닌 If-Match

- **WHEN** `If-Match: abc`로 보낸다
- **THEN** 400 `If-Match must be a resource revision`이다

#### Scenario: 계속 바뀌는 VM

- **GIVEN** `If-Match` 없이 보낸 바꾸기를 저장할 때마다 다른 쪽이 먼저 VM을 고친다
- **WHEN** 서버가 처음을 포함해 10번 해도 저장하지 못한다
- **THEN** 409 `busy`(`the VM kept changing while being updated; try again`)다

### Requirement: 진행 중인 작업이 있으면 바꾸거나 지우지 않는다

API는 마이그레이션·클러스터 사이 옮기기·스냅샷 만들기·스냅샷 되돌리기·백업·복제·내보내기·템플릿 되돌리기·템플릿용 에이전트 설치가 끝나지 않은 VM의 `PUT`과 `DELETE`를, 라이브 복원 중이면 지우기와 디스크·노드 바꾸기를 409로 거절해야 한다(SHALL).

#### Scenario: 마이그레이션 중

- **GIVEN** VM `web`이 다른 노드로 마이그레이션 중이다
- **WHEN** `PUT /vms/web`이나 `DELETE /vms/web`을 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: 백업 중

- **GIVEN** 꺼진 VM `web`의 백업 Task가 끝나지 않았다
- **WHEN** `web`을 지운다
- **THEN** 409 `vm_busy`다. 내보내기 중이면 409 `vm_exporting`, 라이브 복원 중이면 409 `vm_restoring`이다

#### Scenario: 다른 클러스터로 옮기는 중

- **GIVEN** VM `web`을 다른 클러스터로 보내거나 다른 클러스터에서 받는 중이다
- **WHEN** `web`을 고치거나 지운다
- **THEN** 409 `vm_busy`(`VM "web" is moving between clusters; try again when the move has finished`)다

#### Scenario: 라이브 복원 중의 바꾸기

- **GIVEN** VM `web`이 라이브 복원 중이다
- **WHEN** 디스크나 노드를 바꾸는 `PUT`을 보낸다
- **THEN** 409 `vm_restoring`이다. 디스크와 노드가 그대로인 `PUT`은 이 까닭으로 막지 않는다

#### Scenario: 꺼진 디스크에 게스트 에이전트를 넣는 중이다

- **WHEN** `vm-template-tools`가 끝나기 전에 `PUT /vms/web` 또는 `DELETE /vms/web`을 보낸다
- **THEN** 두 요청 모두 409 `vm_busy`다

### Requirement: 켜진 VM의 노드는 바꾸기로 옮기지 않는다

API는 `PUT /vms/{key}`로 이미 배정된 노드를 바꿀 때 이중화 편집 제한에 걸리면 409 `ft_active`로, 이 검사를 통과해도 VM이 꺼지지 않았으면 409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: 켜진 VM의 노드 바꾸기

- **GIVEN** 이중화 편집 제한이 없는 VM `web`이 `node1`에서 켜져 있다
- **WHEN** 스펙의 `node`를 `node2`로 바꿔 보낸다
- **THEN** 409 `vm_running`(`cannot move VM "web" …`)이고 VM은 `node1`에서 계속 돈다

#### Scenario: 꺼진 VM의 노드 바꾸기

- **GIVEN** 이중화 편집 제한이 없는 VM `web`이 꺼져 있고 `node2`는 VM을 둘 수 있는 노드다
- **WHEN** 스펙의 `node`를 `node2`로 바꿔 보낸다
- **THEN** 200이고 다음 시작 때 `node2`에서 켠다

#### Scenario: 이중화한 VM을 다른 노드로 재배정

- **GIVEN** `spec.ft`가 있는 VM `web`의 `spec.node`는 `node1`이고 `node2`는 보조로 지정되지 않은 유효한 노드다
- **WHEN** 다른 검사를 통과한 스펙에서 `node`만 `node2`로 바꿔 보낸다
- **THEN** VM이 켜져 있든 꺼져 있든 409 `ft_active`이고 `spec.node`는 `node1`로 남는다
- **AND** 기존 `spec.node`가 비어 있을 때의 첫 배정은 이중화 편집 검사에서 허용한다

### Requirement: 켜진 VM의 하드웨어 변경은 Task로 적용한다

API는 모든 노드가 핫플러그를 지원할 때 실행 중인 VM을 켠 채로 하드웨어를 바꾸는 `PUT /vms/{key}`가 이중화 편집 검사와 핫플러그 검사를 통과하면 스펙을 저장하고, Task를 만들면 그 id를 응답 헤더 `orbivisor-task`로 알려야 한다(SHALL).

#### Scenario: vCPU 늘리기

- **GIVEN** 모든 노드가 핫플러그를 알고, 이중화 편집 제한이 없는 VM `web`은 핫플러그를 켠 채 시작했다
- **WHEN** 코어 수를 늘려 `PUT`을 보낸다
- **THEN** 200이고 헤더 `orbivisor-task`에 `vm-hotplug` Task의 id가 있다. 적용 규칙은 `vm-hotplug`를 따른다

#### Scenario: 핫플러그를 모르는 노드가 있음

- **GIVEN** 핫플러그 기능을 알리지 않은 노드가 있고 이중화 편집 제한이 없는 VM `web`이 켜져 있다
- **WHEN** 코어 수만 바꾸거나, 디스크를 하나 더 붙이는 `PUT`을 보낸다
- **THEN** 코어 수는 200(헤더 없음)으로 저장해 다음 시작부터 쓰고, 디스크는 409 `vm_running`(`cannot change the disks of VM "web" while it is running; stop it first`)이다

#### Scenario: Task 없이 저장하는 바꾸기

- **GIVEN** 이중화 편집 검사를 통과하고 모든 노드가 핫플러그를 지원한다
- **WHEN** 코어 수를 바꾸면서 같은 `PUT`으로 `power: stopped`를 보내거나, `power`는 `running`이지만 `phase`는 `stopped` 또는 `failed`이고 하드웨어 기록과 진행 중인 전원 Task가 없는 VM의 코어 수를 바꾼다
- **THEN** 200이고 헤더 `orbivisor-task`가 없으며 다음 시작부터 쓴다. 스펙을 저장한 뒤 Task를 만들지 못했을 때도 헤더 없는 200이다
- **AND** `power`를 `running`으로 보낸 하드웨어 변경은 VM이 켜지거나 꺼지는 중이면 저장하지 않고 409 `vm_busy`다. `power`가 `stopped`면 끝나지
  않은 핫플러그 Task가 없는 한 꺼지는 중에도 200이다

#### Scenario: 일반 컨테이너의 CPU와 메모리를 늘린다

- **WHEN** 최대값을 미리 정하지 않은 실행 중 일반 컨테이너에 `cpu.cores=3`과 현재보다 100 MiB 큰 `memory_mib`를 보낸다
- **THEN** 200과 작업 id를 받고 성공하면 vCPU가 3개가 되고 메모리가 100 MiB 늘어난다

#### Scenario: 이중화한 VM의 코어 변경

- **GIVEN** `spec.ft`가 있는 VM의 소켓은 1개이고 `cpu.cores`는 2, `cpu.max_vcpus`는 4다
- **WHEN** `cpu.cores`만 4로 바꿔 보낸다
- **THEN** 핫플러그 가능 여부를 판단하기 전에 409 `ft_active`로 거절하며 스펙을 저장하거나 Task를 만들지 않는다

### Requirement: 바꾸기의 power는 전원 Task 없이 저장한다

`PUT /vms/{key}`로 `spec.power`를 바꾸면 API는 전원 Task를 만들지 않고 바라는 전원 상태만 저장하며, 노드가 없는 VM을 `running`으로 바꿀 때는 저장하기 전에 VM을 둘 노드를 골라야 한다(SHALL).

#### Scenario: 꺼진 VM을 켜는 바꾸기

- **GIVEN** 꺼진 VM `web`의 `node`가 비어 있다
- **WHEN** `power: running`인 스펙으로 `PUT /vms/web`을 보낸다
- **THEN** 200이고 답의 `node`에 고른 노드가 있으며 헤더 `orbivisor-task`는 없다. 둘 노드가 없으면 저장하지 않고 409 `no_node`다

#### Scenario: 노드가 정해진 VM

- **GIVEN** 꺼진 VM `db`가 `node1`에 정해져 있고 hard 배치 규칙은 `db`를 `node2`에만 두게 한다
- **WHEN** `power: running`인 스펙으로 `PUT /vms/db`를 보낸다
- **THEN** 다른 노드를 고르지 않고 409 `placement_rule`이다. `vm-power`의 `start`는 `node2`를 골라 켠다

#### Scenario: 장치를 바꾼 채 꺼지는 VM

- **GIVEN** `PUT`으로 디스크를 더하면서 끈 VM `web`의 QEMU가 아직 돌고 있다
- **WHEN** `power: running`인 스펙으로 다시 `PUT`을 보낸다
- **THEN** 409 `vm_busy`(`VM "web" is stopping with changed devices; start it after it stops`)다

### Requirement: 크기와 HA의 변경은 감사 기록에 남는다

API는 `PUT /vms/{key}`가 vCPU·메모리·핫플러그 상한을 바꾸면 감사 기록의 설명에 전과 뒤의 값을, HA를 켜거나 끄면 `ha=on`이나 `ha=off`를 적어야 한다(SHALL).

#### Scenario: 크기 바꾸기

- **WHEN** VM `web`의 vCPU를 1에서 2로, 메모리를 256에서 512 MiB로 바꾼다
- **THEN** 감사 기록의 설명에 `vcpus=1→2`와 `memory_mib=256→512`가 있다

#### Scenario: HA 바꾸기

- **WHEN** HA가 없던 VM `web`에 HA를 켜고, 뒤에 우선순위만 바꾼다
- **THEN** 앞의 설명에는 `ha=on`이 있고, 뒤의 바꾸기에는 HA 설명이 붙지 않는다

#### Scenario: 적을 것이 없는 바꾸기

- **WHEN** 레이블만 바꾼다
- **THEN** 바꾸기 요청은 감사 기록에 남지만 이 설명은 붙지 않는다

### Requirement: 꺼지고 스냅샷이 없는 VM만 지운다

`DELETE /vms/{key}`는 `vm.delete`가 있는 사람이 부르고 VM이 꺼졌고 스냅샷이 없으며 템플릿이 아닐 때만 지워야 한다(SHALL).

#### Scenario: 켜진 VM

- **GIVEN** VM `web`이 켜져 있거나 꺼지는 중이다
- **WHEN** `web`을 지운다
- **THEN** 409 `vm_running`(`cannot delete VM "web" while it is running; stop it first`)이다

#### Scenario: 스냅샷이 남은 VM

- **GIVEN** 꺼진 VM `web`에 스냅샷 2개가 있다
- **WHEN** `web`을 지운다
- **THEN** 409 `vm_has_snapshots`(`VM "web" has 2 snapshot(s); delete them first`)다

#### Scenario: 템플릿

- **GIVEN** `base`는 템플릿이다
- **WHEN** `base`를 지운다
- **THEN** 409 `vm_is_template`이고 글은 먼저 VM으로 되돌리라고 알린다

#### Scenario: 켜지 못한 VM

- **GIVEN** VM `web`의 `phase`가 `failed`다
- **WHEN** `web`을 지운다
- **THEN** `power`가 `stopped`면 204이고, `running`이면 QEMU가 없어도 409 `vm_running`이라 먼저 꺼야 한다

#### Scenario: If-Match를 단 지우기

- **WHEN** 지울 수 있는 VM `web`에 지금과 다른 revision을 `If-Match`로 `DELETE`를 보낸다
- **THEN** 412 `revision_mismatch`이고 VM은 남는다. 숫자가 아니면 400이다

### Requirement: 지우기는 볼륨과 백업을 남긴다

API는 VM을 지울 때 일반 볼륨과 백업은 남기고 유동 IP와 VM 권한을 떼며, VM 자체는 Task 없이 삭제해 204를 돌려주되 이중화 레이블이 붙은 사본에는 별도 삭제 Task를 예약하도록 시도해야 한다(SHALL).

#### Scenario: 디스크가 있는 VM 지우기

- **GIVEN** 꺼진 VM `web`에 이중화 레이블이 없는 일반 볼륨 `disk0`이 붙어 있다
- **WHEN** `web`을 지운다
- **THEN** 204이고 `disk0`은 남아 다른 VM에 붙일 수 있다

#### Scenario: 백업이 있는 VM 지우기

- **GIVEN** 꺼진 VM `web`의 끝난 백업 2개가 있다
- **WHEN** `web`을 지운다
- **THEN** 204이고 백업 2개는 남는다

#### Scenario: 유동 IP와 권한

- **GIVEN** 유동 IP가 `web`의 NIC에 붙어 있고, 어떤 사용자에게 `web`에 대한 권한을 줬다
- **WHEN** `web`을 지운다
- **THEN** 유동 IP는 아무 VM에도 붙지 않은 채 남고, 그 권한은 사라진다

#### Scenario: 이중화용 볼륨 정리

- **GIVEN** 볼륨 `disk0-ft`의 `orbivisor.io/ft-vm` 레이블 값이 VM `web`의 id이고 `status.node`는 `node2`다
- **WHEN** `web`을 지우고 같은 볼륨에 끝나지 않은 `volume-delete` Task가 없다
- **THEN** API는 `node2`에 `volume-delete` Task를 만들려고 하며 그 Task의 완료를 기다리지 않는다
- **AND** 볼륨에 노드가 없거나 삭제 Task가 이미 진행 중이면 건너뛰고, 정리 예약에 실패해도 경고만 남기고 204를 돌려준다

### Requirement: CLI는 VM 목록과 자세한 정보를 보여준다

`vm list`는 이름·전원·상태·노드·HA·PID·오류를 표로, `vm get`은 VM을 JSON으로 stdout에 찍고 `-o json`이 아니면 요약을 stderr에 찍어야 한다(SHALL).

#### Scenario: 마이그레이션 중인 VM

- **GIVEN** VM `web`이 노드 `id-a`에서 `id-b`로 옮겨지고 있다
- **WHEN** `orbivisorctl vm list`를 부른다
- **THEN** NODE 칸은 `id-a -> id-b`다

#### Scenario: 템플릿

- **GIVEN** `base`는 템플릿이다
- **WHEN** `orbivisorctl vm list`를 부른다
- **THEN** `base`의 PHASE 칸은 `template`이다

#### Scenario: 폴더로 거르기

- **WHEN** `orbivisorctl vm list --recursive`를 `--folder` 없이 부른다
- **THEN** 명령을 거절한다. `--folder`만 주면 그 폴더에 바로 든 VM만, `--recursive`까지 주면 아래 폴더의 VM도 보인다

#### Scenario: 스크립트에서 쓰기

- **WHEN** `orbivisorctl vm get web`의 stdout을 파일로 받는다
- **THEN** 파일에는 JSON만 있고 하드웨어·부팅 순서·재시작 대기 등의 요약 줄은 stderr에 있다. `-o json`이면 요약을 찍지 않는다

### Requirement: CLI의 vm create는 꺼진 채 만든다

`vm create`는 옵션으로 정한 스펙으로 꺼진 VM을 만들고 `--start`를 줬을 때만 이어서 켜야 한다(SHALL).

#### Scenario: 옵션 없이 만들기

- **WHEN** `orbivisorctl vm create web --machine virt`를 부른다
- **THEN** 1소켓 1코어, 메모리 1024 MiB, UEFI인 꺼진 VM이 생기고 `vm web created`를 찍는다

#### Scenario: 머신 종류를 정할 수 없음

- **GIVEN** 클러스터에 `x86_64`와 `aarch64` 노드가 함께 있다
- **WHEN** `--machine`과 `--node` 없이 만든다
- **THEN** `POST /vms`를 보내지 않고 `--machine`을 달라는 오류로 끝난다. 노드를 읽을 권한이 없는 사용자도 `--machine` 없이는 `cannot read the
  nodes to choose a machine type; …`로 끝난다

#### Scenario: 만들지 않고 확인하기

- **WHEN** `--dry-run`을 준다
- **THEN** `POST /vm-checks`로 확인만 하고 VM을 만들지 않는다. `--count`와 함께면 `POST /vm-batch-checks`다. 확인 규칙은 `vm-create-check`를 따른다

#### Scenario: 디스크와 부팅 순서

- **WHEN** `--disk root --disk data`로 만든다
- **THEN** 두 디스크는 `virtio-blk`로 붙고 `root`의 `boot_order`만 1이다. `--boot`를 주면 그 차례를 쓴다

#### Scenario: Windows 11 미리 채우기

- **WHEN** `--preset windows11`로 만든다
- **THEN** 스펙은 `q35`·UEFI·Secure Boot·TPM·게스트 에이전트, 2코어, 4096 MiB이고 디스크는 SATA, NIC는 `e1000e`다. `--cores`·`--memory`·
  `--tpm off`처럼 따로 준 값이 이긴다
- **AND** `--machine virt`나 BIOS 펌웨어와 함께 주면 만들지 않고 오류로 끝난다

### Requirement: CLI의 vm set은 준 값만 바꾼다

`vm set`은 VM을 읽어 옵션으로 준 칸만 바꾼 스펙을 읽은 revision의 `If-Match`로 보내고, 그사이 바뀌었거나 VM이 바쁘면 다시 읽어 시도해야 한다(SHALL).

#### Scenario: 코어 수만 바꾸기

- **GIVEN** VM `web`은 2코어, 4096 MiB, 핫플러그 상한 8 vCPU다
- **WHEN** `orbivisorctl vm set web --cores 4`를 부른다
- **THEN** 보낸 스펙은 코어 수만 4이고 메모리와 상한은 그대로다

#### Scenario: 다시 시도하는 횟수

- **WHEN** 서버가 412 `revision_mismatch`나 409 `vm_busy`로 거절한다
- **THEN** `revision_mismatch`는 바로 3번까지, `vm_busy`는 1초마다 30번까지 다시 하고, 다른 오류는 바로 보인다

#### Scenario: 옵션 없이 부르기

- **WHEN** 바꿀 옵션 없이 `orbivisorctl vm set web`을 부른다
- **THEN** 요청을 보내지 않고 사용법 오류로 끝난다

#### Scenario: 일반 컨테이너의 격리를 올린다

- **WHEN** 중첩을 켠 컨테이너에 `vm set ct --isolation vm`을 준다
- **THEN** `container`를 `{"isolation":"vm"}`으로 바꾸고 `nesting`은 빼며 `--isolation shared`로 낮추는 옵션은 받지 않는다

### Requirement: CLI의 vm delete는 스냅샷을 함께 지울 수 있다

`vm delete --with-snapshots`는 VM이 꺼졌고 모든 스냅샷이 준비됐는지 먼저 확인한 뒤 스냅샷을 모두 지우고 VM을 지워야 한다(SHALL).

#### Scenario: 스냅샷과 함께 지우기

- **GIVEN** 꺼진 VM `web`에 준비된 스냅샷 `a`·`b`가 있다
- **WHEN** `orbivisorctl vm delete web --with-snapshots`를 부른다
- **THEN** 스냅샷을 하나씩 지우고 끝나기를 기다린 뒤 VM을 지우고 `vm web deleted`를 찍는다. 예약 스냅샷이 켜져 있었으면 먼저 끈다

#### Scenario: 지울 수 없는 VM

- **GIVEN** VM `web`이 켜져 있거나, 꺼졌어도 스냅샷 `b`를 만드는 중이다
- **WHEN** 같은 명령을 부른다
- **THEN** 아무 스냅샷도 지우지 않고 까닭을 알리며 끝난다

### Requirement: 웹에서 지우려면 이름이나 수를 입력한다

웹은 VM 하나를 지울 때는 그 이름을, 여럿을 지울 때는 실제로 지울 수를 입력해야 지우기 단추를 열어야 한다(SHALL).

#### Scenario: VM 하나 지우기

- **GIVEN** 스냅샷이 없는 꺼진 VM `db`가 있다
- **WHEN** 목록(`/vms`)에서 `db`의 메뉴로 지우기를 연다
- **THEN** 단추는 막혀 있고, `db`를 입력하면 열린다. 스냅샷이 있으면 함께 지우기도 골라야 열린다

#### Scenario: 여럿 지우기

- **GIVEN** 켜진 `web`과 꺼진 `db`·`app`을 골랐다
- **WHEN** 한꺼번에 지우기를 연다
- **THEN** `web`은 켜져 있어 빠지고, `2`를 입력해야 단추가 열린다

#### Scenario: 지우기 창이 보이는 영향

- **GIVEN** 꺼진 VM `db`에 디스크 1개, 만드는 중인 스냅샷 1개, 백업 2개가 있다
- **WHEN** `db`의 지우기 창을 연다
- **THEN** 남는 디스크 수, 스냅샷 수, 남는 백업 수를 보이고, 이름을 입력하고 함께 지우기를 골라도 스냅샷이 끝날 때까지 단추를 막는다

#### Scenario: 창을 연 뒤 VM이 켜짐

- **GIVEN** 지우기 창을 연 뒤 다른 사람이 그 VM을 켰다
- **WHEN** 이름을 입력하고 확인한다
- **THEN** 스냅샷도 VM도 지우지 않는다

### Requirement: 웹의 VM 화면은 할 수 있는 동작만 내놓는다

웹은 VM 목록(`/vms`), 상세(`/vms/:name`), 편집(`/vms/:name/edit`) 화면을 주고, 목록과 상세에는 사용자의 권한에 있는 동작만 내놓아야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **WHEN** viewer가 `/vms`를 연다
- **THEN** VM은 보이지만 만들기 단추, 행의 동작 메뉴, 고르기 상자는 없다
- **AND** 만들기는 `vm.create`가, 고르기는 일괄 동작의 권한이, 행 메뉴는 `vm.power`·`vm.config`·`vm.delete`·`vm.snapshot`·`vm.console` 같은 동작
  권한이 하나라도 있으면 보인다

#### Scenario: 찾기로 가려진 VM

- **GIVEN** 목록에서 `web`·`db`·`app`을 모두 골랐다
- **WHEN** 찾기에 `d`를 넣어 `db`만 남기고 한꺼번에 시작한다
- **THEN** `db`만 시작한다. 가려진 VM은 고르기에서 빠진다. 목록은 50개씩 나눠 보인다

#### Scenario: 일괄 스냅샷

- **WHEN** 목록에서 VM 여럿을 골라 스냅샷을 찍는다
- **THEN** VM마다 이름이 `bulk-YYYYMMDD-HHMM`(브라우저의 시각)이고 메모리를 담지 않는 스냅샷 만들기를 보낸다
- **AND** `vm.snapshot`이 없는 VM, 템플릿, 켜지거나 꺼지거나 옮기는 중인 VM은 까닭을 보이고 보내지 않는다

#### Scenario: 최적 배치에서 제외

- **GIVEN** 사용자에게 VM `web`의 `vm.config`가 있다
- **WHEN** 행 메뉴에서 최적 배치 제외를 켠다
- **THEN** 읽은 revision의 `If-Match`로 `placement.pinned`만 켠 스펙을 보내고 다른 칸은 그대로 둔다

#### Scenario: 상세의 탭

- **WHEN** `/vms/web`을 연다
- **THEN** 개요·모니터·하드웨어·스냅샷과 백업·게스트·로그·기록·권한 탭이 있고, GPU 탭은 GPU를 청하거나 쓰는 VM에만 있다
- **AND** 옛 주소 `?tab=metrics`는 모니터 탭으로 넘기고, 실패한 VM은 개요의 맨 앞에 마지막 오류를 보인다

#### Scenario: 없는 VM의 상세

- **WHEN** 없는 이름 `gone`으로 `/vms/gone`을 연다
- **THEN** `There is no VM gone`이라는 제목을 보인다

### Requirement: 웹 편집은 바뀐 것과 적용 시점을 보인다

편집 화면은 저장 전에 고친 항목 수와 적용 시점을 보이고, 읽은 revision의 `If-Match`와 함께 폼에서 다루지 않는 최상위 설정을 유지한 전체 스펙을 보내야 한다(SHALL).

#### Scenario: 바뀐 것 목록

- **GIVEN** 핫플러그 상한 안에서 메모리를 늘릴 수 있는 켜진 VM `web`의 편집 화면을 열었다
- **WHEN** 메모리를 4096으로 바꾸고 게스트 에이전트를 켠다
- **THEN** 저장 막대가 바뀐 것 2개를 보이고, 펼치면 메모리는 바로, 게스트 에이전트는 재시작 뒤 적용된다고 보인다. 꺼진 VM이면 다음에 켤 때다

#### Scenario: 메모리를 바꾸고 디스크 하나를 뺀다

- **GIVEN** 정지한 VM에 `gpus`의 `a100` 청구, `scsi_controller: true`, `placement: {pinned: true, node_group: gpu, mode: soft}`, `cloud_init.instance_id: vm`과 디스크 `root`(`serial: S1`, `read_only: true`)와 `data`가 있다
- **WHEN** 웹에서 메모리를 4096 MiB로 바꾸고 `data`를 빼서 저장한다
- **THEN** `PUT /vms/{key}` 본문은 `memory_mib: 4096`과 기존 GPU 청구, SCSI 컨트롤러, 배치 설정, `instance_id`를 함께 보낸다
- **AND** 디스크는 `root`만 남고 같은 `volume`의 `serial: S1`과 `read_only: true`가 유지된다

#### Scenario: 노드 고정과 cloud-init을 끈다

- **GIVEN** 노드 그룹 `gpu`에 `mode: soft`로 배치한 VM에 `pinned: true`와 `cloud_init.instance_id: vm`이 있다
- **WHEN** 고정을 풀고 cloud-init을 끈 채 저장한다
- **THEN** 보낼 `placement`에는 `node_group: gpu`와 `mode: soft`만 남고 `cloud_init`은 보내지 않는다

#### Scenario: 앞 디스크를 빼도 남은 볼륨의 식별자를 유지한다

- **GIVEN** 정지한 VM의 `gpu_policy`는 `restart`, `gpu_guest_metrics`는 `true`이고 첫 디스크 `a`와 둘째 디스크 `b`의 `wwn`이 서로 다르다
- **WHEN** 편집 폼에서 `a`를 빼고 `b`의 부팅 순서를 1로 바꿔 저장한다
- **THEN** 요청에는 두 GPU 설정이 그대로 남고 유일한 디스크 `b`는 기존 `b`의 `wwn`과 새 `boot_order: 1`을 가진다

#### Scenario: 틀린 입력

- **WHEN** NIC의 MAC에 `zz`를 넣고 저장한다
- **THEN** 요청을 보내지 않고, 틀린 입력이 있는 첫 구획을 열어 그 입력에 포커스를 준다

#### Scenario: 저장하지 않고 떠나기

- **GIVEN** 메모리를 바꾸고 저장하지 않았다
- **WHEN** 다른 화면으로 간다
- **THEN** 버릴지 묻고, 버리기를 골라야 떠난다. 구획 탭을 오갈 때는 묻지 않는다

#### Scenario: 편집 중에 바뀐 설정

- **GIVEN** 메모리를 4096으로 고치는 동안 다른 사람이 재시작 정책을 바꿨다
- **WHEN** 저장하기 전에 다시 읽기를 누른다
- **THEN** 메모리는 4096으로 남고 재시작 정책은 새 값이 된다. 같은 칸을 둘 다 바꿨으면 서버 값을 쓰고 되돌린 수를 알린다
- **AND** VM의 상태만 바뀌었으면 알리지 않고 새 revision으로 저장한다

#### Scenario: 저장할 때의 충돌

- **GIVEN** 편집 화면을 연 뒤 다른 사람이 같은 VM을 고쳤다
- **WHEN** 다시 읽지 않고 저장한다
- **THEN** 서버가 412로 거절해 저장되지 않고, 다른 사람이 먼저 바꿨다고 알리며 다시 읽기를 준다

#### Scenario: 하드웨어 탭의 서랍

- **GIVEN** 상세의 하드웨어 탭에서 한 구획의 서랍을 열어 메모리를 4096으로 고쳤다
- **WHEN** 서랍의 링크로 편집 화면에 간다
- **THEN** 편집 화면이 그 값을 이어 받아 바뀐 것 1개로 보인다

### Requirement: Terraform은 VM을 선언한 대로 맞춘다

`orbivisor_vm`은 VM을 만들고 선언한 칸을 맞추고 지우며, `state`를 정하지 않으면 전원을 건드리지 않고 비밀번호는 상태 파일에 남기지 않아야 한다(SHALL).

#### Scenario: 전원을 정하지 않은 VM

- **GIVEN** `orbivisor_vm.web`에 `state`가 없고 사람이 그 VM을 켰다
- **WHEN** `terraform apply`를 한다
- **THEN** 전원을 바꾸지 않는다

#### Scenario: 밖에서 지운 VM

- **GIVEN** `orbivisor_vm.web`으로 만든 VM을 Terraform 밖에서 지웠다
- **WHEN** `terraform plan`을 한다
- **THEN** 새로 만들 VM으로 보인다

#### Scenario: 템플릿으로 바꾼 VM 지우기

- **GIVEN** Terraform이 만든 VM을 누군가 템플릿으로 바꿨다
- **WHEN** `terraform destroy`를 한다
- **THEN** 먼저 VM으로 되돌린 뒤 지운다

#### Scenario: 켜진 VM 지우기

- **GIVEN** `state = "running"`인 `orbivisor_vm.web`이 켜져 있다
- **WHEN** `terraform destroy`를 한다
- **THEN** 서버가 VM을 끄고 600초까지 기다린 뒤 지운다. `DELETE /vms/{key}`처럼 409로 거절하지 않는다

#### Scenario: 비밀번호

- **WHEN** `cloud_init_password_wo`에 비밀번호를 주고 적용한다
- **THEN** 비밀번호는 서버에 저장되지만 상태 파일에는 없다. 뒤에는 `cloud_init_password_wo_version`을 바꿀 때만 다시 보낸다

#### Scenario: 가져오기

- **GIVEN** 서버가 MAC을 채운 VM `web`이 있다
- **WHEN** VM의 id로 `terraform import`를 한다
- **THEN** 상태의 `id`는 이름 `web`이고, 서버가 채운 MAC은 상태에 넣지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 목록은 볼 수 있는 VM만 준다 | `crates/orbivisor-api/src/resources.rs::list` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` `crates/orbivisor-api/tests/vms.rs::list_returns_revision_and_items` `crates/orbivisor-api/tests/k8s_fence.rs::lists_filter_by_label` | 시험 |
| VM은 id나 이름으로 본다 | `crates/orbivisor-api/src/resources.rs::lookup` | `crates/orbivisor-api/tests/vms.rs::create_assigns_mac_and_validates_spec` `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` | 시험 |
| 응답은 cloud-init의 비밀을 가린다 | `crates/orbivisor-api/src/vms.rs::mask_spec` `crates/orbivisor-api/src/vms.rs::public_vm` `crates/orbivisor-api/src/vms.rs::keep_masked_data` | `crates/orbivisor-api/tests/cloud_init.rs::passwords_are_stored_as_sha512_crypt_and_never_returned` `crates/orbivisor-api/tests/cloud_init.rs::a_mask_needs_a_stored_password_and_hashes_are_kept` `crates/orbivisor-api/tests/cloud_init.rs::user_data_is_hidden_from_readers` | 시험 |
| 만들기는 폴더의 vm.create와 붙이는 자원의 권한이 필요하다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/usb.rs::check` `crates/orbivisor-types/src/vm.rs::validate` `crates/orbivisor-api/src/vms.rs::create_vm` `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-api/src/authz/mod.rs::require_new` `crates/orbivisor-api/src/containers.rs::check_privilege` `crates/orbivisor-api/src/shares.rs::check_vm` `crates/orbivisor-types/src/share.rs::validate` | `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` `crates/orbivisor-api/tests/vms.rs::operators_manage_vms_and_viewers_only_read` `crates/orbivisor-api/tests/containers.rs::strong_isolation_needs_no_container_privilege` `crates/orbivisor-api/tests/shares.rs::attaching_needs_share_use` `crates/orbivisor-api/tests/shares.rs::a_fenced_token_attaches_only_folders_inside_its_fence` `crates/orbivisor-types/src/vm.rs::a_vm_without_shares_is_unchanged` | 시험 |
| 이름은 규칙을 지키고 겹치지 않는다 | `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-types/src/resource.rs::validate_name` `crates/orbivisor-cluster/src/state_machine.rs::apply_command_keeping` | `crates/orbivisor-api/tests/vms.rs::create_assigns_mac_and_validates_spec` `crates/orbivisor-types/src/resource.rs::validates_names` | 시험 |
| 스펙은 저장 전에 검증하고 빠진 칸은 기본값으로 채운다 | `crates/orbivisor-types/src/vm.rs::validate` | `crates/orbivisor-api/tests/vms.rs::create_assigns_mac_and_validates_spec` `crates/orbivisor-api/tests/vms.rs::hotplug_maximums_are_stored_as_given_and_wait_for_all_nodes` | 시험 |
| 머신 종류는 노드의 CPU 아키텍처를 따른다 | `crates/orbivisor-api/src/vms.rs::fill_machine` `crates/orbivisor-api/src/vms.rs::default_machine` `crates/orbivisor-api/src/vms.rs::check_node_arch` | `crates/orbivisor-api/tests/vms.rs::create_without_machine_uses_the_cluster_architecture` `crates/orbivisor-api/tests/vms.rs::machine_must_match_the_node_architecture` | 시험 |
| NIC의 MAC은 서버가 채우고 겹치지 않는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` | `crates/orbivisor-api/tests/vms.rs::create_assigns_mac_and_validates_spec` `crates/orbivisor-api/tests/vms.rs::update_checks_if_match_revision` | 시험 |
| 디스크와 네트워크는 있는 것만 붙인다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::deleting_volumes` `crates/orbivisor-api/src/volumes.rs::check_not_injecting` | `crates/orbivisor-api/tests/vms.rs::disks_must_exist_and_belong_to_one_vm` `crates/orbivisor-api/tests/vms.rs::create_assigns_mac_and_validates_spec` `crates/orbivisor-api/tests/template_tools.rs::a_downloaded_volume_is_not_attached_while_the_agent_is_added` | 시험 |
| 지정한 노드는 VM을 둘 수 있어야 한다 | `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-api/tests/vms.rs::a_witness_cannot_hold_vms` `crates/orbivisor-api/tests/vms.rs::a_maintenance_node_cannot_be_chosen` | 시험 |
| 켜진 채 만들면 노드를 고른다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/scheduler.rs::schedule_with` `crates/orbivisor-api/src/vms.rs::hide_node_reasons` | `crates/orbivisor-api/tests/vms.rs::running_creation_follows_placement_rules` `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` | 시험 |
| guest_os는 Arm용 Windows의 장치를 정한다 | `crates/orbivisor-qemu/src/cmdline.rs::build_cmdline` `crates/orbivisor-types/src/node.rs::GUEST_OS` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-qemu/src/cmdline.rs::windows_on_arm_uses_ramfb_and_usb_cdroms` `crates/orbivisor-api/tests/vtpm_api.rs::windows_on_arm_spec_is_accepted` | 시험 |
| 바꾸기는 스펙과 레이블을 통째로 바꾼다 | `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/vms.rs::update_checks_if_match_revision` `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` | 시험 |
| 폴더·이전 출처·템플릿·이중화 설정은 일반 편집으로 바뀌지 않는다 | `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-types/src/resource.rs::keep_migrated_from` `crates/orbivisor-types/src/resource.rs::set_migrated_from` `crates/orbivisor-api/src/containers.rs::check_spec` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-api/src/ft_api.rs::holds` | `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` `crates/orbivisor-api/tests/vms.rs::the_server_alone_sets_the_migrated_from_label` `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` `crates/orbivisor-api/tests/containers.rs::a_vm_never_becomes_a_container_or_back` `crates/orbivisor-api/tests/ft_api.rs::only_names_and_power_can_change` | 시험 |
| 바꾸기는 읽은 뒤의 변경을 덮어쓰지 않는다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/resources.rs::if_match` | `crates/orbivisor-api/tests/vms.rs::update_checks_if_match_revision` | 시험 |
| 진행 중인 작업이 있으면 바꾸거나 지우지 않는다 | `crates/orbivisor-api/src/snapshots.rs::check_no_migration` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/snapshots.rs::check_not_restoring` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | `crates/orbivisor-api/tests/migrate.rs::assert_busy` `crates/orbivisor-api/tests/backups.rs::an_unfinished_backup_holds_the_vm` `crates/orbivisor-api/tests/templates_api.rs::an_unfinished_untemplate_blocks_start_update_and_delete` `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` `crates/orbivisor-api/tests/fleet_incoming.rs::reservations_hold_renew_and_commit_once` `crates/orbivisor-api/tests/template_tools.rs::refused_before_a_task_is_made` | 시험 |
| 켜진 VM의 노드는 바꾸기로 옮기지 않는다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` | `crates/orbivisor-api/tests/vms.rs::start_schedules_and_stop_completes` | 시험 |
| 켜진 VM의 하드웨어 변경은 Task로 적용한다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::check_hot_change` `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` | `crates/orbivisor-api/tests/hotplug.rs::put_applies_vcpus_while_running` `crates/orbivisor-api/tests/hotplug.rs::put_without_hotplug_keeps_the_old_rules` `crates/orbivisor-api/tests/containers.rs::a_running_container_is_resized_at_once` `crates/orbivisor-api/tests/hotplug.rs::put_that_stops_the_vm_changes_hardware_for_the_next_start` `crates/orbivisor-api/tests/hotplug.rs::put_on_a_vm_without_qemu_keeps_the_old_rules` `crates/orbivisor-api/tests/hotplug.rs::put_waits_for_a_settled_vm` | 시험 |
| 바꾸기의 power는 전원 Task 없이 저장한다 | `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::check_stopping_devices` | `crates/orbivisor-api/tests/hotplug.rs::a_vm_stopping_with_changed_devices_starts_after_it_stops` `crates/orbivisor-api/tests/vms.rs::a_node_outside_node_affinity_is_refused_or_replaced_at_start` | 시험 |
| 크기와 HA의 변경은 감사 기록에 남는다 | `crates/orbivisor-api/src/vms.rs::size_note` `crates/orbivisor-api/src/vms.rs::ha_note` | `crates/orbivisor-api/src/vms.rs::audit_notes_size_changes` `crates/orbivisor-api/src/vms.rs::audit_notes_ha_on_and_off` | 시험 |
| 꺼지고 스냅샷이 없는 VM만 지운다 | `crates/orbivisor-api/src/vms.rs::delete_vm` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/vms.rs::start_schedules_and_stop_completes` `crates/orbivisor-api/tests/snapshots.rs::snapshots_block_vm_and_volume_deletion` `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` | 시험 |
| 지우기는 볼륨과 백업을 남긴다 | `crates/orbivisor-api/src/vms.rs::delete_vm` `crates/orbivisor-api/src/permissions.rs::drop_orphans` `crates/orbivisor-api/src/routing.rs::detach_vm` `crates/orbivisor-api/src/tasks/ft_protect.rs::drop_unused` | `crates/orbivisor-api/tests/volumes.rs::creates_and_deletes_volume_files` `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisor-api/tests/permissions.rs::deleting_users_folders_and_objects_drops_their_grants` `crates/orbivisor-api/src/tasks/ft_protect.rs::replicas_are_reused` | 시험 |
| CLI는 VM 목록과 자세한 정보를 보여준다 | `crates/orbivisorctl/src/cli.rs::vm_row` `crates/orbivisorctl/src/cli.rs::vm_get` `crates/orbivisorctl/src/access.rs::FolderFilter` | `crates/orbivisorctl/src/cli.rs::vm_list_shows_migration_target` `crates/orbivisorctl/src/cli.rs::vm_get_writes_the_summary_to_stderr` | 시험 |
| CLI의 vm create는 꺼진 채 만든다 | `crates/orbivisorctl/src/cli.rs::vm` `crates/orbivisorctl/src/cli.rs::default_machine` `crates/orbivisorctl/src/firmware.rs::apply_preset` `crates/orbivisorctl/src/firmware.rs::check_preset` | — | 코드 |
| CLI의 vm set은 준 값만 바꾼다 | `crates/orbivisorctl/src/cli.rs::vm_set_spec` `crates/orbivisorctl/src/cli.rs::put_spec` `crates/orbivisorctl/src/cli.rs::SpecRetries` | `crates/orbivisorctl/src/cli.rs::vm_set_changes_only_the_given_cpu_and_memory_values` `crates/orbivisorctl/src/cli.rs::spec_update_retries_mismatch_and_busy` `crates/orbivisorctl/src/cli.rs::vm_set_raises_the_isolation_only` | 시험 |
| CLI의 vm delete는 스냅샷을 함께 지울 수 있다 | `crates/orbivisorctl/src/cli.rs::vm` `crates/orbivisorctl/src/cli.rs::check_deletable` `crates/orbivisorctl/src/cli.rs::schedule_is_on` | `crates/orbivisord/tests/snapshots.rs::stopped_vm_snapshot_restores_disk_content` `crates/orbivisord/tests/snapshots.rs::running_vm_snapshots_revert_resize_and_delete` `crates/orbivisorctl/src/cli.rs::delete_with_snapshots_checks_everything_first` `crates/orbivisorctl/src/cli.rs::delete_with_snapshots_turns_a_schedule_off` | 시험 |
| 웹에서 지우려면 이름이나 수를 입력한다 | `web/src/vms/VmDeleteDialog.tsx::VmDeleteDialog` `web/src/vms/VmBulkDialog.tsx::VmBulkDialog` `web/src/vms/bulk.ts::TYPED` | `web/src/vms/VmListPage.test.tsx` | 시험 |
| 웹의 VM 화면은 할 수 있는 동작만 내놓는다 | `web/src/vms/VmListPage.tsx` `web/src/vms/VmMenu.tsx::VmMenu` `web/src/vms/VmBulkDialog.tsx::VmBulkDialog` `web/src/vms/bulk.ts::bulkReason` `web/src/vms/bulk.ts::snapshotName` `web/src/vms/quick.ts::withExcluded` `web/src/vms/VmDetailPage.tsx` `web/src/vms/detail/tabs.ts::VM_TABS` | `web/src/vms/VmListPage.test.tsx` `web/src/vms/bulk.test.ts` `web/src/vms/VmQuickActions.test.tsx` `web/src/vms/VmDetailPage.test.tsx` `web/src/vms/detail/VmDetail.test.tsx` | 시험 |
| 웹 편집은 바뀐 것과 적용 시점을 보인다 | `web/src/vms/VmFormPage.tsx::VmForm` `web/src/vms/form/changes.ts::formChanges` `web/src/vms/form/useVmEdit.tsx::useVmEdit` `web/src/vms/form/useVmEdit.tsx::rebase` `web/src/vms/form.ts::toSpec` `web/src/vms/form.ts::keepUnedited` `web/src/vms/form/submit.ts::updateVm` `web/src/vms/detail/HardwareSheet.tsx::HardwareSheet` | `web/src/vms/form/submit.test.ts` `web/src/vms/VmFormPage.test.tsx` `web/src/vms/detail/VmDetail.test.tsx` | 시험 |
| Terraform은 VM을 선언한 대로 맞춘다 | `terraform/internal/resources/kinds.go` `terraform/internal/resources/resource.go` `crates/orbivisor-api/src/declarative/kinds/vm.rs::to_store` | `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 공유 폴더 연결 조건을 반영했다. 권한과 토큰 범위는 API 시험, 태그는 자료형 시험을 대조했다.

- **이번 증분** — 계획 177의 `vm-ft`에서 이중화를 켜고 끈다. 이중화 설정을 지우더라도 짝이 바쁘거나 보조·보관 볼륨이 남아 있으면 `holds`가 참일 수 있어 편집 제한이 이어진다. 이 경계는 코드로 확인했다.

- **계보**:
  - 계획 1이 VM 리소스와 스펙을, 계획 4가 노드에서 스펙을 맞추는 reconciler를, 계획 5가 API와 CLI를, 계획 8이 웹의 VM 화면을 만들었다
    (설계 `docs/superpowers/specs/2026-10-20-opl-node-core-design.md`).
  - 계획 85는 웹의 화면 틀, 계획 136은 용어와 켜진 VM을 고칠 때 언제 적용되는지의 안내, 계획 137은 목록 행의 빠른 동작을 바꿨다.
  - 계획 96-8의 편집 차단은 `docs/guide/guest-tools.md`의 디스크 설치 절에, 계획 175·176의 격리 변경은 `docs/guide/containers.md`의 강한 격리로 바꾸기 절에 있다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` 상세 화면과 파괴 동작 — "그 아래 요약 카드 줄이다"(VM은 노드·vCPU·메모리·고정 IP) — VM 상세는 요약 카드 대신
    제목 아래 한 줄로 노드·크기·주소를 보인다(`web/src/vms/VmDetailPage.test.tsx`의 "shows one line of facts under the VM header instead of
    summary cards").
  - `docs/guide/web-ui.md` 상세 화면과 파괴 동작 — "여럿(일괄 지우기·강제 정지)은 고른 수를 입력해야" — 고른 수가 아니라 실제로 할 수 있는 VM의
    수를 입력해야 한다. 셋을 골라도 하나가 켜져 있으면 지우기는 `2`다(`web/src/vms/VmBulkDialog.tsx::VmBulkDialog`).
- **시험이 없는 시나리오**(읽은 시험 기준):
  - 이중화 중 `guest_os`·기존 노드·코어 변경의 409와 첫 노드 배정 허용, VM 삭제 뒤 사본 정리 호출과 예약 오류 처리, 핫플러그 Task 생성 실패 뒤 헤더 없는 200은 코드로 확인했다. 노드 변경 시험은 실행 중 배정 해제를, `replicas_are_reused`는 VM이 남아 있을 때 미사용 사본만 한 번 예약하는 동작을 단언한다.
  - API: `GET /vms/{key}`에 id 주기, 빈 레이블 키, UUID 모양의 이름, 다른 노드가 동시에 받은 같은 이름, 아키텍처가 섞인 클러스터의 서버 글, `machine`을 뺀 PUT, MAC을 뺀
    PUT, 두 번 적은 볼륨, 지우는 중인 볼륨을 디스크로 붙이기, 없는 노드의 400, 숫자가 아닌 If-Match, 계속 바뀌는 VM의 409 `busy`,
    `labels`를 뺀 PUT이 레이블을 지우는 것, 다른 클러스터로 옮기는 중의 PUT과 보내는 쪽 DELETE, 내보내기 중 지우기의 409 `vm_exporting`, 라이브 복원 중
    디스크·노드를 바꾸는 PUT, 꺼진 VM의 노드 바꾸기, 꺼지는 중인 VM에 `power: stopped`로 보낸 하드웨어 변경의 200, 노드 없는 꺼진 VM을 PUT으로 켜기, 레이블만 바꾼 감사
    기록, 켜지 못한 VM 지우기, If-Match를 단 지우기, 백업이 있는 VM 지우기
  - CLI·웹·Terraform: `vm list`의 템플릿 PHASE와 `--recursive` 거절, 옵션 없는 `vm set` 거절, 지우기 창의 남는 디스크·백업 수, 꺼진 VM에서 다음에
    켤 때라는 안내, Terraform에서 전원을 정하지 않은 VM·밖에서 지운 VM·템플릿 지우기·`cloud_init_password_wo_version`
  - 웹 편집의 "앞 디스크를 빼도 남은 볼륨의 식별자를 유지한다"는 저장소의 시험에 없다. `Q-236` 회귀 시험은 모의 PUT 본문의 GPU 청구·SCSI 컨트롤러·배치·`instance_id`·`serial`·읽기 전용과 삭제한 디스크를 확인하며, 서버 저장 결과나 `gpu_policy`·`gpu_guest_metrics`·`wwn`은 직접 확인하지 않는다.
  - 근거가 `코드`인 `vm create`에서도 `--dry-run`, 머신 고르기, Windows 11 미리 채우기는 시험이 있다
    (`crates/orbivisorctl/src/cli.rs`, `crates/orbivisorctl/src/firmware.rs`)
- **다루지 않는 것**:
  - 이중화 설정과 보호 상태 전환은 `vm-ft`에서 다룬다.
  - 켜기·끄기·재시작과 VM 상태 글 — `vm-power`. 켜진 VM의 vCPU·메모리·장치 적용 — `vm-hotplug`. 디스크 붙이기·떼기와
    SATA 버스의 제한(머신과 개수), 디스크 `serial`·`wwn`·읽기 전용 — `vm-disks`
  - 만들기 전 미리 확인 — `vm-create-check`, 만들기 화면 — `vm-create-wizard`. 한꺼번에 여러 대 만들기 — `vm-batch`
  - ISO·CD-ROM과 cloud-init의 해시·경고 — `install-media`. UEFI 변수·vTPM·Secure Boot와 지운 VM의 노드 상태 디렉터리 정리 — `vm-firmware`
  - CPU 모델·플래그 — `cpu-models`. NUMA와 CPU 고정 — `numa-pinning`. GPU — `vm-gpus`. NIC·QoS — `vm-nics`. 고정 IP — `ipam-dhcp`
  - HA 정책과 복구 — `ha-recovery`·`ha-groups`. 배치 규칙 — `placement-rules`. 노드 그룹 — `node-groups`. 노드 복제 — `local-replication`
  - 오버커밋 한도 — `overcommit`. 만들기와 `PUT`이 사용량을 늘려 폴더 상한을 넘으면 409 `quota_exceeded`로 거절하는
    셈과 꼴 — `folder-quotas`. 복구 보류 중의 켜기 — `cluster-restore`
  - 스냅샷 — `vm-snapshots`. 템플릿과 복제 — `templates-clones`. 볼륨 — `volumes`·`volume-move`. 공유 볼륨 — `shared-disks`.
    디스크 암호화 — `disk-encryption`. 강화·기밀 VM — `hardened-vm`·`confidential-vm`
  - 폴더 옮기기 — `folder-members`. 권한 주기와 역할 — `permissions`. 감사 기록의 저장과 보기 — `audit-log`. 레이블 울타리 토큰 — `api-tokens`
  - 게스트 에이전트·게스트 도구 — `guest-agent`·`guest-tools`. 콘솔 — `vm-console`. 선언형 문서의 적용 — `declarative-apply`.
    Task의 공통 규칙 — `tasks`. 유동 IP — `floating-ips`
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **이번 증분의 임시 시험** — 저장소 밖의 모의 PUT에서 앞 디스크를 뺀 뒤 남은 디스크의 `wwn`, 바꾼 `boot_order: 1`, `gpu_policy: restart`와 `gpu_guest_metrics: true`를 추가로 확인했다. 저장소의 회귀 시험 범위에는 포함하지 않았다.
- **남은 의문**(별도 표시가 없으면 코드로만 확인, 재현하지 않음):
  - `Q-1963` 의문 — WWN이 있는 디스크의 볼륨을 그대로 두고 버스만 `scsi`에서 `sata`로 바꾸면 기존 `wwn`이 남는다. 임시 모의 PUT에서 `bus: sata`와 기존 `wwn`이 함께 전송됐다. 서버는 이 조합을 `SataWwn`으로 거절한다(400). 웹에는 WWN을 지울 입력이 없어 버스 변경을 어떻게 처리하려는지 불분명하다. 실제 서버로 요청하지 않았다. 앵커 — `web/src/vms/form/DisksSection.tsx::DisksSection`, `web/src/vms/form.ts::keepUnedited`, `crates/orbivisor-types/src/vm.rs::validate_disk_ids`, `crates/orbivisor-api/src/cpu.rs::validation_error`.
  - 결함 의심: `vm.power` 없이 VM을 켜고 끌 수 있다 · `PUT /vms/{key}`는 `vm.config`만, `POST /vms`는 `vm.create`만 보고 `spec.power`를 따로 확인하지
    않는다. 켜면서 복제하기(`start: true`)도 `vm.power`를 보지 않는다 · 안내서 `docs/guide/folders.md`는 켜기·끄기를 `vm.power`로 나누고, 새 VM을 바로 켜는 라이브 복원은 `vm.create`와 함께 `vm.power`를
    요구한다. 내장 역할 `operator`는 둘 다 있어 드러나지 않고 사용자 정의 역할과 범위 토큰에서 생긴다. 의도라고 밝힌 곳은 찾지 못했다 ·
    `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-api/src/vms.rs::update_vm`,
    `crates/orbivisor-api/src/vms.rs::create_vm`, `crates/orbivisor-api/src/snapshots.rs::clone_vm`
  - 결함 의심: VM 지우기의 확인과 지우기가 원자적이지 않다 · 지우기는 만들기·바꾸기와 달리 `vm_lock`을 잡지 않고, `If-Match`가 없으면 확인한
    revision을 조건으로 걸지 않는다. 확인한 뒤 지우기 전에 켜기가 저장되면 `power: running`인 VM의 기록이 지워질 수 있다 · 이미 있는 Task를 보지
    않는 Q-164·Q-203과 뿌리가 다르다. 켜기는 스펙을 먼저 쓰고 Task를 뒤에 만들므로 Task 검사를 더해도 이 틈이 남고, `vm_lock`은 노드 안에서만
    막으므로(Q-65) 확인한 revision을 조건으로 걸어야 닫힌다 · `crates/orbivisor-api/src/vms.rs::delete_vm`
  - 결함 의심: CLI가 머신을 고를 때 위트니스의 아키텍처도 센다 · `--machine`과 `--preset windows11`이 없고 아키텍처를 아는 `--node`도 주지 않았을 때,
    아키텍처가 다른 위트니스가 하나 있으면 `vm create`가 `--machine`을 달라며 실패한다 · 서버와 웹은 위트니스를 빼고 고르며, 위트니스에는 VM을 둘
    수 없다 · `crates/orbivisorctl/src/cli.rs::default_machine`, `crates/orbivisor-api/src/vms.rs::default_machine`
  - 의문: 편집 주소는 권한을 보지 않고 열린다 · `vm.config`가 없으면 편집으로 가는 단추는 숨지만 `/vms/:name/edit`을 주소로 열면 폼이 열린다. 저장은
    서버가 거절한다 · 의도인지 문서에서 찾지 못했다 · `web/src/vms/VmFormPage.tsx::VmEditPage`
  - 이미 대장에 있는 것: 지우기가 전원·암호화 Task를 보지 않음(Q-164, Q-203), PUT의 `encryption`을 거절하지 않고 버림(D-137), PUT으로 켜면 정해진
    노드 말고 다른 노드를 고르지 않음(D-2)
