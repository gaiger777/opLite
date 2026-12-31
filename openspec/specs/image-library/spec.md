# image-library

> 기준 main `419a61f6` (2026-12-30) · 도메인 compute · 계보 계획 58, 73, 102, 116, 96-8, 175, 194 · 안내서 `docs/guide/vms.md#이미지-라이브러리`

## Purpose

이미지 라이브러리는 VM의 운영체제를 담은 디스크 이미지를 한곳에서 받고 고르게 한다. 잘 알려진 클라우드 이미지의 카탈로그(내장 항목과 관리자가
더한 항목)에서 풀에 받아 원하면 템플릿까지 만들고, 풀의 볼륨 가운데 이미지로 표시한 것을 목록으로 보인다. 관리자는 이미지를 둘 기본 풀을
정하고, 인터넷에 닿지 않는 클러스터(폐쇄망)에서는 카탈로그를 감춘다.

## Requirements

### Requirement: 카탈로그는 내장 항목 뒤에 관리자 항목을 이어 보인다

API는 `GET /image-catalog`에 Orbivisor에 든 내장 항목과 클러스터 설정 `image_catalog`의 관리자 항목을 그 차례로 싣고, 항목마다 출처를 `source`에
`builtin`이나 `custom`으로 적으며, `arch`를 주면 그 아키텍처의 항목만 실어야 한다(SHALL).

#### Scenario: 내장 항목

- **GIVEN** 관리자 항목이 없다
- **WHEN** `GET /image-catalog`를 부른다
- **THEN** 200이고 `ubuntu-24.04`, `ubuntu-22.04`, `debian-12`, `rocky-9`, `alma-9`, `fedora-45`, `alpine-3.20`, `ubuntu-24.04-container`가 `x86_64`와 `aarch64`로 하나씩 모두
  16개이며 `source`는 모두 `builtin`이다
- **AND** 내장 항목은 모두 이미지와 같은 디렉터리의 체크섬 파일로 확인한다(`checksum.kind`가 `sums`)

#### Scenario: 아키텍처로 거른다

- **WHEN** `GET /image-catalog?arch=aarch64`를 부른다
- **THEN** `arch`가 `aarch64`인 항목만 온다
- **AND** 모르는 아키텍처를 주면 400 `invalid_request`다

#### Scenario: 컨테이너에 쓸 이미지와 디스크 이미지

- **WHEN** 두 아키텍처에서 `ubuntu-24.04-container`와 일반 VM 이미지를 조회한다
- **THEN** 컨테이너 이미지에는 `kind: rootfs`가 있고 디스크 이미지는 `kind`가 생략된다

### Requirement: 카탈로그는 시스템을 읽는 사람과 공간 구성원이 본다

API는 `GET /image-catalog`와 `GET /image-catalog/reachability`를 루트의 `system.read`가 있거나 어느 폴더에든 아래로 내려가는 grant를 자신이나 그룹이 가진
사용자(공간 구성원)에게만 답하고, 그 밖에는 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 공간 구성원

- **GIVEN** `alice`는 공간 폴더 하나의 `operator`이고 `bob`은 아무 권한도 없다
- **WHEN** 두 사람이 `GET /image-catalog`를 부른다
- **THEN** `alice`는 200, `bob`은 403이다
- **AND** 폴더 자체에만 건(아래로 내려가지 않는) grant만 있는 사용자도 403이다

#### Scenario: 볼 수 없는 볼륨

- **GIVEN** 공간 구성원이 볼 수 없는 볼륨이 항목의 URL에서 받아져 있다
- **WHEN** 그 구성원이 카탈로그를 읽는다
- **THEN** 항목은 보이고 `volumes`에는 그 볼륨이 없다

### Requirement: 항목은 그 URL에서 받아 둔 볼륨을 함께 알린다

API는 카탈로그 항목마다 남아 있는 `volume-download` Task 가운데 끝났고 URL이 항목과 같은 것의 대상 볼륨이 `ready`이면, 그 이름을 이름순으로 겹침 없이
`volumes`에 실어야 한다(SHALL).

#### Scenario: 받아 둔 이미지

- **GIVEN** 관리자 항목 `corp`의 URL에서 받은 볼륨 `corp-arm64`가 `ready`이고 그 Task가 `succeeded`다
- **WHEN** 카탈로그를 읽는다
- **THEN** 항목 `corp`의 `volumes`는 `["corp-arm64"]`다
- **AND** 다른 아키텍처의 항목이 같은 URL을 가리키면 그 항목에도 보인다

#### Scenario: 템플릿을 만들지 못한 받기

- **GIVEN** 받은 뒤 템플릿을 만들지 못해 Task는 `failed`이고 볼륨은 `ready`로 남았다
- **WHEN** 카탈로그를 읽는다
- **THEN** 그 볼륨도 `volumes`에 있다

### Requirement: 관리자 항목은 받을 수 있는 모양이어야 한다

API는 `POST /image-catalog`의 항목이 아래 시나리오의 규칙(id, 글 길이, URL, 체크섬, 형식, 펌웨어)에 하나라도 맞지 않으면 400 `invalid_request`로
거절하고, 맞으면 고정 해시를 소문자로 저장해 201로 답해야 한다(SHALL).

#### Scenario: 받은 항목

- **WHEN** 관리자가 `checksum`이 `{"kind": "sha256", "value": "ABAB…"}`(16진 64자)인 `aarch64` 항목 `corp`를 더한다
- **THEN** 201이고 답의 `checksum.value`는 소문자 `abab…`다
- **AND** 감사 로그의 설명은 `image catalog add corp`다

#### Scenario: id

- **WHEN** id가 `Ubuntu`, `my_os`, `myos.`, `-x`, 58자이거나 UUID 모양이다
- **THEN** 400이고 문구는 `must have 1-57 lowercase letters, digits, '.' and '-'`를 담는다
- **AND** `myos-1.0`과 57자 id는 받는다

#### Scenario: 이미지 URL

- **WHEN** URL이 `ftp://x/a.img`, 파일 이름 없이 끝나는 `https://x/dir/`, 호스트가 빈 `https:///a.img`이거나 공백이나 제어 문자를 담는다
- **THEN** 400이고 문구는 `must be an http or https URL ending in a file name`으로 끝난다

#### Scenario: URL의 사용자 정보

- **WHEN** 이미지 URL이나 체크섬 파일 URL에 `u:p@`나 `token@`이 있다
- **THEN** 400이고 문구는 `image corp: urls must not contain a user name or password`다
- **AND** 질의 문자열(`?token=…`)은 받는다

#### Scenario: 나머지 칸

- **WHEN** `title`·`os`·`version`이 비었거나, 제목이 128자, 배포판·버전이 64자, 기본 사용자가 32자를 넘는다
- **THEN** 400이다
- **AND** SHA-256이 16진 64자나 SHA-512가 16진 128자가 아니거나, 체크섬 파일 URL이 http·https가 아니거나, `source_format`이 `vmdk`이거나,
  `aarch64` 항목의 펌웨어가 `bios`여도 400이다

#### Scenario: 루트 묶음의 원본 형식

- **WHEN** `kind: rootfs`에 `source_format: qcow2`를 준다
- **THEN** 400으로 거절하며 루트 묶음은 `source_format: raw`로 검사한다

### Requirement: 관리자 항목은 id와 아키텍처로 하나이고 내장 id를 쓰지 않는다

API는 관리자 항목의 `(id, arch)`가 이미 있으면 409 `already_exists`로, id가 아키텍처와 상관없이 내장 항목의 id이거나 관리자 항목이 200개를 넘게 되면
400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 같은 항목을 두 번 더한다

- **GIVEN** 관리자 항목 `corp`(`aarch64`)가 있다
- **WHEN** 같은 id와 아키텍처로 다시 더한다
- **THEN** 409 `already_exists`다
- **AND** `corp`의 `x86_64` 항목은 201이다

#### Scenario: 내장 항목의 id

- **WHEN** 관리자가 id `ubuntu-24.04`로 항목을 더한다
- **THEN** 400이고 문구는 `image id "ubuntu-24.04" is a built-in image`다

#### Scenario: 항목이 가득 찼다

- **GIVEN** 관리자 항목이 200개다
- **WHEN** 하나를 더한다
- **THEN** 400이고 문구는 `the image catalog can have at most 200 custom images`다
- **AND** 개수를 먼저 보므로, 이미 있는 id와 아키텍처를 다시 더해도 409가 아니라 이 400이다

### Requirement: 관리자 항목은 클러스터 관리자만 바꾼다

API는 `POST /image-catalog`와 `DELETE /image-catalog/{id}`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 관리자가 아닌 사용자

- **GIVEN** 역할이 `viewer`인 사용자는 카탈로그를 읽을 수 있다
- **WHEN** 그 사용자가 `POST /image-catalog`를 부른다
- **THEN** 403이다

### Requirement: 지우기는 관리자 항목만 빼고 받은 것은 남긴다

API는 `DELETE /image-catalog/{id}`에서 `arch`를 주면 그 아키텍처의 관리자 항목만, 주지 않으면 그 id의 모든 관리자 항목을 설정에서 빼고 204로 답하며,
받은 볼륨과 템플릿은 건드리지 않아야 한다(SHALL).

#### Scenario: 한 아키텍처만 지운다

- **GIVEN** 관리자 항목 `corp`가 `x86_64`와 `aarch64`로 있다
- **WHEN** `DELETE /image-catalog/corp?arch=x86_64`를 부른다
- **THEN** 204이고 설정의 `image_catalog`에는 `aarch64` 항목 하나가 남는다
- **AND** 이어서 `arch` 없이 지우면 칸 `image_catalog`가 설정에서 사라진다

#### Scenario: 지울 수 없는 항목

- **WHEN** 내장 항목 `ubuntu-24.04`나 없는 항목 `nowhere`를 지운다
- **THEN** 앞은 400이고 문구는 `image "ubuntu-24.04" is a built-in image and cannot be removed`, 뒤는 404 `not_found`다

### Requirement: 항목 URL의 비밀은 관리자에게만 보인다

API는 이미지와 체크섬 파일 URL의 질의 문자열과 사용자 정보를, 설정을 쓸 수 없는 사용자에게 내는 `GET /image-catalog`와 `GET /settings`에서, 그리고
누구에게 내든 watch의 설정 이벤트와 설정 이력에서 가려야 한다(SHALL).

#### Scenario: 관리자와 조회 사용자

- **GIVEN** 항목의 URL이 `https://mirror.lan/corp.qcow2?token=…`이고 체크섬 파일 URL이 `https://mirror.lan/SHA256SUMS?sig=…`다
- **WHEN** 관리자와 `viewer`가 카탈로그와 설정을 읽는다
- **THEN** 관리자에게는 저장한 그대로, `viewer`에게는 `https://mirror.lan/corp.qcow2?***`와 `https://mirror.lan/SHA256SUMS?***`로 보인다

#### Scenario: 설정 이벤트와 이력

- **WHEN** 관리자가 watch로 설정 이벤트를 받거나 설정 이력을 본다
- **THEN** 두 URL의 질의 문자열은 관리자에게도 `?***`로 보인다

### Requirement: 닿음은 노드가 짧게 묻고 10분 동안 기억한다

API는 `GET /image-catalog/reachability`에서 설정 `images.offline`이 참이면 묻지 않고 `reachable`을 거짓으로 답하고, 아니면 첫 내장 이미지의 주소에
제한 시간 3초의 HEAD를 보내 HTTP 답이 오면 상태와 상관없이 `reachable`을 참으로 답하며, 그 답을 노드마다 10분 동안 다시 써야 한다(SHALL).

#### Scenario: 폐쇄망으로 정했다

- **GIVEN** 설정 `images.offline`이 `true`다
- **WHEN** 닿음을 묻는다
- **THEN** 200이고 본문은 `{"reachable": false, "offline": true}`다

#### Scenario: 서버가 404로 답한다

- **WHEN** 묻는 주소의 서버가 HTTP 404로 답한다
- **THEN** 닿는 것으로 본다
- **AND** 연결하지 못하면 닿지 않는 것으로 본다

#### Scenario: 10분 안에 다시 묻는다

- **GIVEN** 이 노드가 5분 전에 닿지 않는다고 확인했다
- **WHEN** 다시 묻는다
- **THEN** 요청을 보내지 않고 `reachable`을 거짓으로 답한다
- **AND** 다른 노드에 물으면 그 노드가 확인한 답이 온다

### Requirement: 받기는 항목의 URL과 체크섬으로 받기 Task를 만든다

API는 `POST /image-catalog/{id}/download`에서 디스크 이미지를 받으면 항목의 URL, 원본 형식, 체크섬(고정 해시나 체크섬 파일)을 담은 `volume-download` Task와 그 대상
볼륨을 만들어 202로 답해야 한다(SHALL).

#### Scenario: 볼륨만 받는다

- **GIVEN** 관리자 항목 `corp`의 체크섬은 고정 SHA-256이고 원본 형식은 `qcow2`다
- **WHEN** `{"pool": "local"}`로 받는다
- **THEN** 202이고 Task의 `spec.op`은 항목의 `url`과 `sha256`, `source_format`이 `qcow2`다
- **AND** 감사 로그의 설명은 `image download corp to pool local`이고, 템플릿도 만들면 뒤에 ` (template corp-tmpl)`이 붙는다

#### Scenario: 체크섬 파일로 확인하는 항목

- **WHEN** 내장 항목을 받는다
- **THEN** Task의 `checksum_url`이 항목의 체크섬 파일 URL이고 `sha256`과 `sha512`는 비어 있다

#### Scenario: 볼륨의 형식

- **WHEN** 같은 항목을 디렉터리 풀과 ZFS 풀에 하나씩 받는다
- **THEN** 볼륨의 형식은 풀의 기본 형식이라 앞은 `qcow2`, 뒤는 `raw`다
- **AND** 요청에는 형식 칸이 없어 `format`을 적으면 400 `invalid_request`다

#### Scenario: 없는 항목과 풀

- **WHEN** 카탈로그에 없는 id `nowhere`로 받는다
- **THEN** 404 `not_found`다
- **AND** 없는 풀을 적으면 400 `invalid_request`다

#### Scenario: 루트 묶음을 디스크 이미지로 받는다

- **WHEN** `kind: rootfs`인 항목 `mini`로 `POST /image-catalog/mini/download`를 요청한다
- **THEN** 400 `rootfs_image`이고 해당 이미지는 컨테이너 생성에 사용한다

#### Scenario: 풀의 첫 확인이 진행 중이다

- **WHEN** 온라인 노드의 첫 풀 확인이 남아 있고 받기 노드 선택이 `pool_unavailable`로 실패한다
- **THEN** 100ms 간격으로 최대 10초 동안 다시 확인한다
- **AND** 확인이 끝났거나 다른 오류이면 기다리지 않고 검사 결과를 반환한다

### Requirement: 적지 않은 아키텍처와 볼륨 이름은 받는 노드와 id로 정한다

API는 받기 요청에 `arch`가 없으면 풀에서 받을 노드의 아키텍처로 항목을 고르고, `name`이 없으면 항목 id의 `.`을 `-`로 바꾸고 `aarch64`면 `-arm64`를 붙인
이름을 볼륨에 써야 한다(SHALL).

#### Scenario: 노드의 아키텍처

- **GIVEN** 받을 노드가 `aarch64`이고 항목 `corp`가 두 아키텍처로 있다
- **WHEN** `arch`와 `name` 없이 받는다
- **THEN** `aarch64` 항목을 받고 볼륨 이름은 `corp-arm64`다
- **AND** 받을 노드가 아키텍처를 알리지 않았으면 요청을 받은 노드의 아키텍처로 고른다

#### Scenario: 받을 노드가 없다

- **GIVEN** 풀을 쓸 수 있는 온라인 노드가 없다
- **WHEN** 그 풀로 받는다
- **THEN** 409 `pool_unavailable`이고 볼륨과 Task를 만들지 않는다

#### Scenario: 기본 이름

- **WHEN** `ubuntu-24.04`를 `x86_64`로 이름 없이 받는다
- **THEN** 볼륨 이름은 `ubuntu-24-04`다

#### Scenario: 이름이 쓰였다

- **GIVEN** 볼륨 `busy`가 있다
- **WHEN** `name`을 `busy`로 받는다
- **THEN** 409 `name_taken`이고 Task를 만들지 않는다

#### Scenario: 쓸 수 없는 이름

- **WHEN** `name`을 리소스 이름이 아닌 `Corp_1`이나 예약 이름 `import`·`download`로 적는다
- **THEN** 400 `invalid_request`이고, 예약 이름의 문구는 `the name import is reserved` 꼴이다

### Requirement: 받기에는 풀의 할당 권한이, 템플릿에는 루트의 만들기 권한도 든다

API는 카탈로그 받기에 대상 풀의 `storage.allocate`를, `template`을 주면 루트의 `vm.create`도 요구해야 한다(SHALL).

#### Scenario: 폴더에서만 VM을 만드는 사용자

- **GIVEN** 사용자가 풀의 `storage.allocate`와 한 폴더의 `vm.create`는 있지만 루트의 `vm.create`는 없다
- **WHEN** `template`을 넣어 받는다
- **THEN** 403 `forbidden`이고 볼륨을 만들지 않는다
- **AND** `template` 없이 받으면 202다

### Requirement: 카탈로그를 쓰는 요청은 모든 노드가 알 때만 받는다

API는 `templates`를 알리지 않은 노드가 하나라도 있으면 항목 더하기와 받기를, `install-media`를 알리지 않은 노드가 하나라도 있으면 받기를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 받기가 다른 검사보다 먼저 막힌다

- **GIVEN** `templates`를 알리지 않은 노드가 있다
- **WHEN** 카탈로그에 없는 id `nowhere`로 받는다
- **THEN** 404가 아니라 409 `cluster_upgrading`이다

#### Scenario: 항목 더하기와 지우기

- **GIVEN** `templates`를 알리지 않은 노드가 있다
- **WHEN** 관리자 항목을 더하고, 있던 항목을 지운다
- **THEN** 더하기는 409 `cluster_upgrading`이고 지우기는 204다

#### Scenario: 루트 묶음이나 에이전트 설치를 모르는 노드가 있다

- **WHEN** `containers`를 모르는 노드가 있을 때 `rootfs` 항목을 추가하거나, `guest-tools-inject`를 모르는 노드가 있을 때 `template.guest_tools=true`로 받는다
- **THEN** 각각 409 `cluster_upgrading`이다

### Requirement: 템플릿으로 받기는 템플릿을 만들 수 있을 때만 시작한다

API는 `template`을 준 받기에서 템플릿 VM의 이름, 네트워크, 디스크 크기, 아키텍처가 맞는 노드, 초안으로 만든 VM 스펙을 먼저 확인하고, 하나라도 맞지 않으면
볼륨과 Task를 만들지 않고 거절해야 한다(SHALL).

#### Scenario: 이름이 쓰였다

- **GIVEN** VM `taken`이 있다
- **WHEN** 템플릿 이름을 `taken`으로 받는다
- **THEN** 409 `name_taken`이다

#### Scenario: 네트워크가 없다

- **WHEN** `network`에 없는 `lan`을 적는다
- **THEN** 400이고 문구는 `network "lan" not found`다
- **AND** `user`는 네트워크 리소스가 없어도 받는다

#### Scenario: 디스크 크기

- **GIVEN** 항목의 `min_size_bytes`가 2 MiB다
- **WHEN** `size_bytes`를 1 MiB로 적거나 512의 배수가 아니게 적는다
- **THEN** 400이고 앞의 문구는 `template.size_bytes must be at least 2097152 bytes`로 시작한다

#### Scenario: 아키텍처가 맞는 노드가 없다

- **GIVEN** 풀을 쓸 수 있는 노드가 모두 `aarch64`다
- **WHEN** `x86_64` 항목을 템플릿으로 받는다
- **THEN** 400 `machine_arch_mismatch`다
- **AND** 아키텍처를 알리지 않은 노드는 막지 않고, `template` 없이 받으면 이 검사를 하지 않는다

#### Scenario: VM이 될 수 없는 초안

- **WHEN** 템플릿의 `name`을 `My_Tmpl`로, `vcpus`를 0으로, `memory_mib`를 63으로 하나씩 적는다
- **THEN** 셋 다 400 `invalid_request`이고, 뒤의 둘은 문구가 `cpu.cores must be at least 1`과 `memory_mib must be at least 64`를 담는다

#### Scenario: 받은 디스크에 에이전트까지 넣는다

- **WHEN** `template.guest_tools=true`로 받되 작업 노드가 파일 복원 도우미 또는 게스트 도구 ISO를 보고하지 않았다
- **THEN** 각각 409 `file_restore_unavailable`, 409 `guest_tools_missing`이다
- **AND** 준비된 요청은 감사 설명의 템플릿 이름 뒤에 `with guest tools`를 붙이고 실행기는 디스크에 설치한 뒤 템플릿을 만든다

### Requirement: 템플릿 초안에는 호스트 이름과 고정 주소를 두지 않고 비밀번호는 해시로 둔다

API는 템플릿 초안의 `cloud_init`에 호스트 이름이나 고정 IP가 있으면 400 `invalid_request`로 거절하고, 평문 비밀번호는 SHA-512 crypt 해시로 바꾼 뒤에만
Task에 담으며, Task를 답할 때는 비밀번호를 `********`로 가려야 한다(SHALL).

#### Scenario: 호스트 이름과 고정 IP

- **WHEN** `cloud_init.hostname`을 `web`으로 적거나 네트워크에 `{"mode": "static", …}`를 적는다
- **THEN** 400이고 문구는 앞은 `template.cloud_init.hostname: a template has no host name; give it when deploying`, 뒤는 `no static IP address`를 담는다

#### Scenario: 비밀번호

- **WHEN** 평문 비밀번호를 적어 받는다
- **THEN** 저장한 Task의 비밀번호는 `$6$`로 시작하고, 받기의 답과 `GET /tasks/{key}`는 `********`를 보인다
- **AND** 가린 글 `********`를 그대로 보내면 400이고 문구는 `template.cloud_init.password: give a new password`다

### Requirement: 템플릿 초안의 CPU와 노드 자원은 그 권한과 기능을 따른다

API는 템플릿 초안에 관리자만 켤 수 있는 CPU 플래그가 있거나 전용 CPU·hugepages가 있는데 권한이 없으면 403으로, `host`·`max`가 아닌 CPU 모델이나 플래그를 주었는데
`cpu-models`를, CPU 정책·스레드 정책·에뮬레이터 정책·vNUMA·hugepages 가운데 하나라도 주었는데 `numa`를 알리지 않은 노드가 있으면 409 `cluster_upgrading`으로
거절해야 한다(SHALL).

#### Scenario: 전용 CPU

- **GIVEN** 사용자에게 루트의 `vm.dedicated`가 없다
- **WHEN** `cpu_policy`를 `dedicated`로 적어 템플릿으로 받는다
- **THEN** 403 `forbidden`이고 문구는 `dedicated CPUs and hugepages need the vm.dedicated privilege`다

#### Scenario: 관리자 플래그

- **GIVEN** 사용자가 클러스터 관리자가 아니다
- **WHEN** `cpu_flags`에 `+vmx`를 적는다
- **THEN** 403 `cpu_flag_restricted`다

#### Scenario: 기능을 모르는 노드

- **GIVEN** `numa`를 알리지 않은 노드가 있다
- **WHEN** `cpu_policy`를 기본값과 같은 `shared`로 적거나 `cpu_thread_policy`만 적어 템플릿으로 받는다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: CPU 모델 별칭

- **WHEN** `cpu_model`에 별칭 `Icelake-Server`를 적는다
- **THEN** Task에는 항목 아키텍처의 카탈로그에서 고정한 버전 모델이 담기고, 감사 설명에 `cpu=<버전 모델> (from Icelake-Server)`가 붙는다

### Requirement: 받은 볼륨으로 만드는 템플릿은 정한 꼴이다

`volume-download`는 템플릿 초안이 있으면 가져오기를 마친 볼륨을 초안의 크기가 더 클 때만 늘리고, 그 볼륨을 첫 부팅 `virtio-blk` 디스크로, 초안의
네트워크에 붙은 virtio NIC 하나와 cloud-init을 가진 꺼진 템플릿 VM을 루트에 만들어야 한다(SHALL).

#### Scenario: 크기를 늘린 템플릿

- **GIVEN** 받은 이미지의 가상 크기는 2 MiB이고 초안은 이름 `ubuntu-tmpl`, 네트워크 `user`, 크기 8 MiB다
- **WHEN** Task가 끝난다
- **THEN** 볼륨은 8 MiB이고, VM `ubuntu-tmpl`은 `template`이 참, 전원 `stopped`, 2 vCPU, 2048 MiB, 디스크 `boot_order` 1이다
- **AND** NIC에는 MAC이 정해져 있다

#### Scenario: 머신과 펌웨어

- **WHEN** 펌웨어가 `uefi`인 `aarch64` 항목을 템플릿으로 받는다
- **THEN** 초안의 머신은 `virt`, 펌웨어는 `uefi`다
- **AND** `x86_64` 항목의 머신은 `q35`다

#### Scenario: 이미지보다 작은 크기

- **GIVEN** 항목의 `min_size_bytes`가 0(모름)이라 요청이 작은 크기를 받았다
- **WHEN** 받은 이미지의 크기가 초안의 크기보다 크다
- **THEN** 볼륨은 이미지 크기 그대로 두고 템플릿을 만든다

### Requirement: 들여오기는 이미지로 받는 디스크 볼륨에만 이미지 표시를 붙인다

API는 디스크 볼륨을 `image`를 참으로 해서 올리거나 받거나 풀 폴더에서 가져오거나, 카탈로그에서 `template` 없이 받으면 볼륨에 레이블
`orbivisor.io/role=image`를 붙이고, 들여오기에서 `image`를 적지 않았거나 ISO이거나 `template`을 주었으면 붙이지 않으며, `POST /volumes`의 `labels`에 적은
표시는 그대로 저장해야 한다(SHALL).

#### Scenario: 조각 업로드

- **WHEN** `POST /uploads`에 `"image": true`를 적어 열고 조각을 보낸 뒤 끝낸다
- **THEN** 업로드의 답에 `image`가 `true`이고, Task가 끝난 볼륨에 `orbivisor.io/role=image`가 있다
- **AND** `image`를 적지 않은 업로드는 답에 `image`가 없고 볼륨에 표시가 붙지 않는다

#### Scenario: 다른 길로 들여온다

- **WHEN** `POST /volumes/import?image=true`, `POST /volumes/download`의 `"image": true`, 풀 폴더 가져오기의 `"image": true`로 디스크 볼륨을 만든다
- **THEN** 셋 다 표시가 붙는다
- **AND** `content`가 `iso`면 `image`를 적어도 붙지 않는다

#### Scenario: 카탈로그에서 받는다

- **WHEN** 카탈로그 이미지를 하나는 `template` 없이, 하나는 `template`을 넣어 받는다
- **THEN** 앞의 볼륨에만 표시가 붙고, 뒤의 볼륨은 템플릿의 디스크다

#### Scenario: 레이블로 직접 적는다

- **WHEN** `POST /volumes`의 `labels`에 `orbivisor.io/role: image`를 적어 빈 볼륨 `img`를 만든다
- **THEN** 적은 레이블을 그대로 저장하므로 `img`도 이미지다

#### Scenario: 사전 확인에는 칸이 없다

- **WHEN** 한 번 올리기의 사전 확인 `POST /volumes/import/check`에 `image=true`를 적는다
- **THEN** 모르는 칸이라 400 `invalid_request`다
- **AND** `image`를 빼고 확인한 뒤 `POST /volumes/import?image=true`로 올리면 표시가 붙는다

### Requirement: 준비된 디스크 볼륨의 이미지 표시를 바꾼다

API는 `PUT /volumes/{key}/role`을 볼륨의 `storage.allocate`가 있는 사용자에게만 허락하고, 볼륨이 준비된 디스크면 `image`가 참일 때 표시를 붙이고 거짓일 때
떼어 204로 답해야 한다(SHALL).

#### Scenario: 붙이고 뗀다

- **GIVEN** 빈 볼륨 `base`가 준비됐다
- **WHEN** `{"image": true}`를 두 번 보내고 `{"image": false}`를 보낸다
- **THEN** 셋 다 204이고, 표시는 붙었다가 없어진다
- **AND** 이미 같은 값이면 볼륨을 쓰지 않고, 감사 로그의 설명은 `volume base marked as an image`와 `volume base is a data disk`다

#### Scenario: 이미지가 될 수 없는 볼륨

- **WHEN** ISO 볼륨이나 아직 `pending`인 볼륨의 표시를 바꾼다
- **THEN** 앞은 400 `invalid_request`, 뒤는 409 `volume_not_ready`다
- **AND** 없는 볼륨은 404다

### Requirement: VM이 쓰는 디스크는 이미지가 되지 못한다

API는 `PUT /volumes/{key}/role`이 표시를 붙이려 할 때 그 볼륨이 VM이나 템플릿의 스펙에 있는 디스크이거나 도는 게스트가 아직 놓지 않은 디스크이면 409
`volume_in_use`로 거절해야 한다(SHALL).

#### Scenario: VM의 디스크

- **GIVEN** 볼륨 `root`가 VM `web`의 디스크다
- **WHEN** `{"image": true}`를 보낸다
- **THEN** 409 `volume_in_use`이고 문구는 디스크를 새 볼륨에 먼저 복사하라고 한다(`copy the disk to a new volume first`)

#### Scenario: 떼는 중인 디스크

- **GIVEN** 켜진 VM `web`의 스펙에서 볼륨 `data`를 뺐지만 `status.hardware`의 디스크에는 아직 있다
- **WHEN** `data`에 `{"image": true}`를 보낸다
- **THEN** 409 `volume_in_use`다

#### Scenario: 표시를 뗀다

- **GIVEN** 이미지로 표시한 볼륨이 VM에 붙었다
- **WHEN** `{"image": false}`를 보낸다
- **THEN** 204이고 표시가 없어진다

### Requirement: 이미지 설정은 있는 풀과 폐쇄망 여부를 칸마다 바꾼다

API는 모든 노드가 `image-library`를 알릴 때만 `PATCH /settings`의 `images`를 받아, 준 칸만 바꾸고 `pool`이 `""`이면 지우며 모두 기본값이면 설정에서 칸
`images`를 빼야 한다(SHALL).

#### Scenario: 칸 하나만 바꾼다

- **GIVEN** 설정 `images`가 `{"pool": "local", "offline": true}`다
- **WHEN** `{"images": {"offline": false}}`를 보낸다
- **THEN** `images`는 `{"pool": "local"}`이다
- **AND** 감사 로그의 설명은 `settings images pool=local offline=false`다

#### Scenario: 모두 기본값으로 돌린다

- **GIVEN** 설정 `images`가 `{"pool": "local"}`이다
- **WHEN** `{"images": {"pool": ""}}`를 보낸다
- **THEN** 설정에 `images` 칸이 없다

#### Scenario: 없는 풀

- **WHEN** `images.pool`에 없는 `ghost`를 적는다
- **THEN** 400이고 문구는 `images.pool: storage pool "ghost" does not exist`다

#### Scenario: 저장소로 정한 풀을 지운다

- **GIVEN** 설정 `images.pool`이 `nas`이고 풀 `nas`는 비어 있다
- **WHEN** 풀 `nas`를 지운다
- **THEN** 지우기는 이 설정을 보지 않아 204이고, 설정에는 `nas`가 그대로 남는다
- **AND** 웹의 이미지 화면은 없는 풀 대신 추천하는 풀을 보인다

#### Scenario: 옛 노드가 있다

- **GIVEN** `image-library`를 알리지 않은 노드가 있다
- **WHEN** `images`를 바꾼다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: CLI는 카탈로그를 보고 받고 관리자 항목을 다룬다

`orbivisorctl image`는 `image list`로 카탈로그를 표로 보이고, `image get`(별칭 `image download`)으로 항목을 받아 끝나기를 기다리며, `image catalog`의
`image catalog add`와 `image catalog remove`로 관리자 항목을 더하고 지워야 한다(SHALL).

#### Scenario: 목록

- **WHEN** `image list --arch x86_64`를 돌린다
- **THEN** 열은 `ID ARCH OS VERSION FIRMWARE SOURCE VOLUMES`이고 받은 볼륨이 없으면 `VOLUMES`는 `-`다

#### Scenario: 템플릿까지 받는다

- **WHEN** `image get tiny --pool local --template tiny-tmpl --network user --size 128M --ci-user orbi`가 끝난다
- **THEN** `volume tiny ready`(받은 항목이 `aarch64`면 `volume tiny-arm64 ready`)와 `template tiny-tmpl created`를 낸다
- **AND** `--no-wait`이면 Task의 id만 알리고 끝난다

#### Scenario: 템플릿 값은 템플릿과 함께만

- **WHEN** `--template` 없이 `--network`, `--ci-user`, `--cpu-model`, `--cpu-policy`를 하나씩 준다
- **THEN** 요청을 보내지 않고 거절한다
- **AND** `--template`을 주고 `--network`가 없어도 거절한다

#### Scenario: 관리자 항목 더하기

- **WHEN** `image catalog add noble --url … --checksum-url … --os ubuntu --version 24.04`를 돌린다
- **THEN** 제목은 id, 아키텍처는 `x86_64`, 형식은 `qcow2`, 펌웨어는 `uefi`로 보낸다
- **AND** `--sha256`·`--sha512`·`--checksum-url` 가운데 하나를 꼭 하나만 주지 않으면 거절한다

### Requirement: 이미지 화면은 이미지로 표시한 볼륨과 그것으로 만든 VM을 보인다

웹의 이미지 화면(`/images`)은 디스크 이미지 보기에 표시가 붙은 디스크 볼륨만 이름순으로 싣고, 줄마다 어느 노드에서 쓸 수 있는지와 그 이미지를 복사한
디스크를 가진 VM을 보여야 한다(SHALL).

#### Scenario: 목록

- **GIVEN** 표시가 붙은 `ubuntu`(NFS 풀)와 `debian`(로컬 풀), 표시 없는 볼륨 `data`, ISO `alpine`이 있고, 레이블 `orbivisor.io/image=ubuntu`인 볼륨을 VM `web`이 쓴다
- **WHEN** `/images`를 연다
- **THEN** `ubuntu`와 `debian`만 보이고, `ubuntu`에는 모든 노드가 쓴다는 말과 VM `web`이, `debian`에는 한 노드에만 있다는 말이 있다

#### Scenario: 이미지로 VM을 만든다

- **WHEN** `ubuntu`의 VM 만들기를 누른다
- **THEN** `/vms/-new?purpose=image&image=ubuntu`가 열린다
- **AND** 아직 준비되지 않은 이미지는 만들기·표시 떼기·지우기를 막고, 지우기는 이름을 적어야 한다

#### Scenario: 볼륨 화면에서 이미지로 표시한다

- **WHEN** 볼륨 화면에서 VM이 쓰지 않는 준비된 디스크 볼륨의 메뉴를 연다
- **THEN** 이미지로 표시하는 동작이 있고, ISO와 이미 표시된 볼륨에는 없다

### Requirement: 웹은 닿지 않는 카탈로그 보기를 감춘다

웹의 이미지 화면은 읽은 설정의 `images.offline`이 참이거나 닿음 확인이 `reachable`을 거짓으로 답하면 카탈로그 보기를 목록에서 빼고, 디스크 이미지 보기에 그
까닭을 한 줄로 알려야 한다(SHALL).

#### Scenario: 닿지 않는 노드

- **GIVEN** `GET /image-catalog/reachability`가 `{"reachable": false, "offline": false}`로 답한다
- **WHEN** `/images`를 연다
- **THEN** 보기는 디스크 이미지와 ISO 둘뿐이고, 인터넷 카탈로그에 닿지 않는다는 한 줄이 있다
- **AND** ISO 보기(`/images?tab=iso`)에서는 카탈로그 보기만 빠지고 그 한 줄이 없다

#### Scenario: 아직 모른다

- **WHEN** 답을 기다리는 중이거나 그 주소를 모르는 옛 노드라 묻기가 실패한다
- **THEN** 카탈로그 보기를 그대로 둔다
- **AND** 주소에 `?tab=catalog`를 적어 열면 닿지 않아도 보기가 열린다

### Requirement: 웹은 올리는 이미지를 이미지 저장소에 두자고 한다

웹의 이미지 화면은 이미지 저장소로 설정 `images.pool`의 풀을, 정하지 않았거나 그 풀이 없으면 백업 풀이 아닌 풀(모두 백업 풀이면 모든 풀)을 공유 파일, 공유
블록, 로컬 차례로(같으면 여유가 큰 것, 이름순) 골라 보이고, 올리기 카드에서는 가져오기 폴더의 파일을 고른 것이 아니면 쓸 수 있는 그 풀을 먼저 골라 두며, 데이터
디스크로 올리는 파일의 이름이 OS 이미지 같으면 이미지 화면을 권해야 한다(SHALL).

#### Scenario: 정하지 않았다

- **GIVEN** `images.pool`이 없고 로컬 풀 `local`과 NFS 풀 `nas`가 있다
- **WHEN** `/images`를 연다
- **THEN** 이미지 저장소로 `nas`가 추천이라는 말과 함께 보인다

#### Scenario: CephFS와 RBD가 함께 있다

- **GIVEN** `images.pool`이 없으며 CephFS 풀 `files`와 RBD 풀 `rbd` 중 어느 쪽도 백업 풀이 아니다
- **WHEN** 여유 공간이 `rbd`에 더 많을 때 이미지 저장소 추천을 본다
- **THEN** `files`가 공유 파일 풀로 분류되어 공유 블록 풀 `rbd`보다 앞선다
- **AND** `files`에만 백업 표시를 켜면 후보에서 빠져 `rbd`가 추천된다

#### Scenario: 관리자가 바꾼다

- **GIVEN** 설정을 쓸 수 있는 사용자이고 모든 노드가 `image-library`를 알린다
- **WHEN** 이미지 저장소를 고르거나 폐쇄망을 켠다
- **THEN** `PATCH /settings`의 `images`에 그 칸만 보낸다
- **AND** 기능을 모르는 노드가 있거나 설정을 쓸 수 없으면 고르는 칸이 없다

#### Scenario: 저장소를 쓸 수 없는 노드로 올린다

- **GIVEN** 이미지 저장소가 접속한 노드에서 쓸 수 없는 풀이다
- **WHEN** 파일을 골라 올리기 카드를 채운다
- **THEN** 그 노드에서 쓸 수 있는 풀 가운데 여유가 가장 큰 풀을 골라 둔다

#### Scenario: 가져오기 폴더의 파일을 고른다

- **GIVEN** 이미지 저장소는 `nas`이고 풀 `local`의 가져오기 폴더에 `noble.qcow2`가 있으며, 두 풀 모두 쓸 수 있다
- **WHEN** 이미지 화면의 올리기 카드에서 그 파일을 고르고 풀은 고르지 않는다
- **THEN** `nas`가 아니라 파일이 있는 `local`을 골라 둔다

#### Scenario: 데이터 디스크로 올린다

- **WHEN** 볼륨 화면의 올리기 카드에서 파일 `ubuntu-24.04-server-cloudimg-amd64.img`를 고른다
- **THEN** OS 이미지처럼 보인다는 말과 이미지 화면(`/images?create=1`)으로 가는 링크가 있다
- **AND** 이름이 `data.raw`면 없고, 이미지 화면이나 ISO의 올리기 카드에는 나오지 않는다

### Requirement: 웹의 카탈로그 보기는 받은 볼륨과 받는 중 진행을 함께 보인다

웹의 카탈로그 보기(`/images?tab=catalog`)는 항목마다 아키텍처, 펌웨어, 파일 확인 방법, 출처, 받은 볼륨을 표로 보이고, 읽은 URL이 항목의 것과 같고 끝나지 않은
`volume-download` Task가 있으면 그 진행을 같은 줄에 보여야 한다(SHALL).

#### Scenario: 받는 중인 항목과 받은 항목

- **GIVEN** `ubuntu-24.04`(`x86_64`)의 URL에서 받는 Task가 `running`이고 단계가 `checksum`이며, 관리자 항목 `myos-1.0`의 `volumes`는 `["myos-1-0-arm64"]`다
- **WHEN** `/images?tab=catalog`를 연다
- **THEN** `ubuntu-24.04`의 줄에는 기본 제공이라는 출처, 배포처 체크섬 파일로 확인한다는 말, 체크섬 파일을 받는 중이라는 진행이 있다
- **AND** `myos-1.0`의 줄에는 `myos-1-0-arm64`가 있고, 받은 볼륨이 없는 줄은 `—`다

#### Scenario: 아키텍처로 거른다

- **WHEN** 아키텍처 거르기에서 `aarch64`를 고른다
- **THEN** `GET /image-catalog?arch=aarch64`로 다시 묻고 그 아키텍처의 항목만 보인다
- **AND** 고른 값은 화면 주소의 `?arch=aarch64`에 남는다

#### Scenario: 받기가 끝난다

- **WHEN** 받기 Task가 `succeeded`로 끝난다
- **THEN** 카탈로그를 다시 읽어 새 볼륨의 이름이 그 항목의 줄에 나타난다

#### Scenario: 카탈로그 항목이 컨테이너 루트다

- **WHEN** `rootfs` 항목에 대한 작업을 선택한다
- **THEN** 일반 받기 카드 대신 `/vms/-new?kind=container`로 이동한다
- **AND** 어느 곳에도 `vm.container` 권한이 없으면 이 작업을 선택할 수 없다

### Requirement: 웹의 받기 카드는 고르지 않은 값을 채우고 틀린 템플릿을 보내지 않는다

웹의 카탈로그 보기는 받기 카드에서 여유가 가장 큰 풀과 서버의 기본 볼륨 이름을 채우고, 템플릿 이름이 쓰였거나 네트워크를 고르지 않았거나 디스크가
이미지보다 작으면 요청을 보내지 않아야 한다(SHALL).

#### Scenario: Enter 한 번

- **GIVEN** 쓸 수 있는 풀이 `local` 하나다
- **WHEN** `ubuntu-24.04`(`x86_64`)의 받기 카드에서 Enter를 누른다
- **THEN** `{"pool": "local", "arch": "x86_64"}`를 보내고 이름은 서버가 정한다

#### Scenario: 템플릿도 만든다

- **WHEN** 템플릿을 켜고 네트워크를 고르지 않거나 디스크 크기를 이미지보다 작게 적는다
- **THEN** 보내지 않고 그 칸의 문제를 보인다
- **AND** 루트의 `vm.create`가 없으면 템플릿 칸이 없다

#### Scenario: 관리자 항목

- **WHEN** 관리자가 알려진 배포판의 이미지 URL을 더하기 카드에 적는다
- **THEN** id·제목·배포판·버전·아키텍처·형식을 파일 이름에서 짐작해 채우고, 서버와 같은 id·해시 규칙에 맞지 않으면 보내지 않는다
- **AND** 관리자가 아니면 더하기와 지우기 단추가 없고, 내장 항목에는 지우기가 없다

### Requirement: Terraform은 카탈로그 항목 하나를 읽는다

Terraform 데이터 소스 `orbivisor_image`는 `id`와 적은 `arch`에 맞는 항목이 하나일 때만 그 `title`·`url`·`source_format`·`firmware`·`default_user`·
`min_size_bytes`·`volumes`를 돌려주어야 한다(SHALL).

#### Scenario: 아키텍처를 적었다

- **WHEN** `id = "ubuntu-24.04"`, `arch = "aarch64"`로 읽는다
- **THEN** 그 항목의 `source_format`은 `qcow2`다

#### Scenario: 하나로 정해지지 않는다

- **WHEN** 두 아키텍처가 있는 id를 `arch` 없이 읽거나 없는 id를 읽는다
- **THEN** 앞은 `Image is ambiguous`, 뒤는 `Image not found` 오류로 끝난다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 카탈로그는 내장 항목 뒤에 관리자 항목을 이어 보인다 | `crates/orbivisor-api/src/images.rs::list_catalog` `crates/orbivisor-types/src/image_catalog.rs::BUILTIN` `crates/orbivisor-types/src/image_catalog.rs::builtin` | `crates/orbivisor-api/tests/templates_api.rs::the_image_catalog_lists_adds_and_removes_images` `crates/orbivisor-types/src/image_catalog.rs::builtin_images_are_valid_unique_and_cover_both_arches` `crates/orbivisor-types/src/image_catalog.rs::root_archives_are_marked` | 시험 |
| 카탈로그는 시스템을 읽는 사람과 공간 구성원이 본다 | `crates/orbivisor-api/src/authz/mod.rs::require_root_or_member` `crates/orbivisor-types/src/authz_eval.rs::is_member` `crates/orbivisor-api/src/images.rs::list_catalog` `crates/orbivisor-api/src/images.rs::catalog_reachability` | `crates/orbivisor-api/tests/shared_resources.rs::space_members_use_shared_networks_pools_and_templates` | 시험 |
| 항목은 그 URL에서 받아 둔 볼륨을 함께 알린다 | `crates/orbivisor-api/src/images.rs::list_catalog` | `crates/orbivisor-api/tests/templates_api.rs::the_image_catalog_lists_adds_and_removes_images` | 시험 |
| 관리자 항목은 받을 수 있는 모양이어야 한다 | `crates/orbivisor-types/src/image_catalog.rs::validate` `crates/orbivisor-api/src/images.rs::add_catalog_image` | `crates/orbivisor-types/src/image_catalog.rs::custom_images_are_checked` `crates/orbivisor-api/tests/templates_api.rs::catalog_urls_carry_no_user_info_and_are_redacted_for_non_admins` `crates/orbivisor-types/src/image_catalog.rs::root_archives_are_marked` | 시험 |
| 관리자 항목은 id와 아키텍처로 하나이고 내장 id를 쓰지 않는다 | `crates/orbivisor-types/src/image_catalog.rs::validate_custom` `crates/orbivisor-api/src/images.rs::catalog_error` | `crates/orbivisor-types/src/image_catalog.rs::custom_images_are_checked` `crates/orbivisor-api/tests/templates_api.rs::the_image_catalog_lists_adds_and_removes_images` | 시험 |
| 관리자 항목은 클러스터 관리자만 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/images.rs::add_catalog_image` `crates/orbivisor-api/src/images.rs::remove_catalog_image` | `crates/orbivisor-api/tests/templates_api.rs::the_image_catalog_lists_adds_and_removes_images` | 시험 |
| 지우기는 관리자 항목만 빼고 받은 것은 남긴다 | `crates/orbivisor-api/src/images.rs::remove_catalog_image` | `crates/orbivisor-api/tests/templates_api.rs::the_image_catalog_lists_adds_and_removes_images` | 시험 |
| 항목 URL의 비밀은 관리자에게만 보인다 | `crates/orbivisor-api/src/images.rs::redact_image` `crates/orbivisor-api/src/settings.rs::get_settings` `crates/orbivisor-api/src/watch.rs::public` `crates/orbivisor-types/src/history.rs::history_mask` | `crates/orbivisor-api/tests/templates_api.rs::catalog_urls_carry_no_user_info_and_are_redacted_for_non_admins` `crates/orbivisor-api/src/watch.rs::settings_events_hide_catalog_url_queries` `crates/orbivisor-api/src/images.rs::history_masks_what_the_catalog_view_hides` | 시험 |
| 닿음은 노드가 짧게 묻고 10분 동안 기억한다 | `crates/orbivisor-api/src/images.rs::catalog_reachability` `crates/orbivisor-api/src/images.rs::probe` `crates/orbivisor-api/src/images.rs::REACH_TTL` | `crates/orbivisor-api/tests/image_library.rs::an_offline_cluster_does_not_reach_the_catalog` `crates/orbivisor-api/src/images.rs::probe_tells_whether_a_server_answers` | 시험 |
| 받기는 항목의 URL과 체크섬으로 받기 Task를 만든다 | `crates/orbivisor-api/src/images.rs::download_catalog_image` `crates/orbivisor-api/src/volumes.rs::start_download` `crates/orbivisor-api/src/volumes.rs::new_volume_format` `crates/orbivisor-api/src/volumes.rs::once_pool_checked` `crates/orbivisor-api/src/volumes.rs::wait_checked` | `crates/orbivisor-api/tests/templates_api.rs::download_a_catalog_image_as_a_template` `crates/orbivisord/tests/templates.rs::image_catalog_downloads_a_template` `crates/orbivisor-api/tests/containers.rs::creation_requests_are_checked_before_anything_is_made` | 시험 |
| 적지 않은 아키텍처와 볼륨 이름은 받는 노드와 id로 정한다 | `crates/orbivisor-api/src/images.rs::download_catalog_image` `crates/orbivisor-types/src/image_catalog.rs::default_volume_name` `crates/orbivisor-api/src/volumes.rs::pool_node` `crates/orbivisor-api/src/volumes.rs::check_volume_name` | `crates/orbivisor-api/tests/templates_api.rs::download_a_catalog_image_as_a_template` `crates/orbivisor-types/src/image_catalog.rs::default_volume_names` `crates/orbivisord/tests/templates.rs::image_catalog_downloads_a_template` | 시험 |
| 받기에는 풀의 할당 권한이, 템플릿에는 루트의 만들기 권한도 든다 | `crates/orbivisor-api/src/images.rs::download_catalog_image` | — | 코드 |
| 카탈로그를 쓰는 요청은 모든 노드가 알 때만 받는다 | `crates/orbivisor-api/src/images.rs::download_catalog_image` `crates/orbivisor-api/src/images.rs::add_catalog_image` `crates/orbivisor-api/src/images.rs::draft` | `crates/orbivisor-api/tests/templates_api.rs::old_nodes_refuse_template_requests` | 시험 |
| 템플릿으로 받기는 템플릿을 만들 수 있을 때만 시작한다 | `crates/orbivisor-api/src/images.rs::draft` `crates/orbivisor-types/src/template.rs::vm_spec` `crates/orbivisor-api/src/guest.rs::check_can_inject` `crates/orbivisor-api/src/tasks/download.rs::make_template` | `crates/orbivisor-api/tests/templates_api.rs::download_a_catalog_image_as_a_template` | 시험 |
| 템플릿 초안에는 호스트 이름과 고정 주소를 두지 않고 비밀번호는 해시로 둔다 | `crates/orbivisor-api/src/images.rs::draft` `crates/orbivisor-api/src/volumes.rs::public_task` | `crates/orbivisor-api/tests/templates_api.rs::download_a_catalog_image_as_a_template` | 시험 |
| 템플릿 초안의 CPU와 노드 자원은 그 권한과 기능을 따른다 | `crates/orbivisor-api/src/images.rs::download_catalog_image` `crates/orbivisor-api/src/images.rs::draft` `crates/orbivisor-api/src/cpu.rs::check_flag_privilege` `crates/orbivisor-api/src/numa.rs::require_privilege` `crates/orbivisor-api/src/cpu.rs::require_cpu_feature` `crates/orbivisor-api/src/cpu.rs::check_cpu` `crates/orbivisor-api/src/cpu.rs::audit_requested_cpu` | — | 코드 |
| 받은 볼륨으로 만드는 템플릿은 정한 꼴이다 | `crates/orbivisor-api/src/tasks/download.rs::make_template` `crates/orbivisor-types/src/template.rs::vm_spec` | `crates/orbivisor-api/tests/downloads.rs::a_download_with_a_draft_makes_a_template` `crates/orbivisord/tests/templates.rs::image_catalog_downloads_a_template` | 시험 |
| 들여오기는 이미지로 받는 디스크 볼륨에만 이미지 표시를 붙인다 | `crates/orbivisor-types/src/storage.rs::set_image` `crates/orbivisor-api/src/uploads.rs::complete_upload` `crates/orbivisor-api/src/volumes.rs::import_volume` `crates/orbivisor-api/src/volumes.rs::start_download` `crates/orbivisor-api/src/pool_import.rs::import_pool_file` `crates/orbivisor-api/src/images.rs::download_catalog_image` `crates/orbivisor-api/src/volumes.rs::create_volume` `crates/orbivisor-api/src/volumes.rs::ImportCheckQuery` | — | 코드 |
| 준비된 디스크 볼륨의 이미지 표시를 바꾼다 | `crates/orbivisor-api/src/volumes.rs::set_volume_role` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/image_library.rs::the_role_of_a_ready_disk_can_change` | 시험 |
| VM이 쓰는 디스크는 이미지가 되지 못한다 | `crates/orbivisor-api/src/volumes.rs::set_volume_role` `crates/orbivisor-api/src/vms.rs::vm_uses_volume` | `crates/orbivisor-api/tests/image_library.rs::a_vm_disk_cannot_become_an_image` | 시험 |
| 이미지 설정은 있는 풀과 폐쇄망 여부를 칸마다 바꾼다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/settings.rs::ImageSettings` `crates/orbivisor-api/src/resources.rs::delete_pool` `web/src/images/library.ts::imageStore` | `crates/orbivisor-api/tests/image_library.rs::image_settings_keep_the_pool_and_offline` `crates/orbivisor-api/tests/image_library.rs::image_settings_wait_for_every_node_to_know_image_library` | 시험 |
| CLI는 카탈로그를 보고 받고 관리자 항목을 다룬다 | `crates/orbivisorctl/src/template.rs::image` `crates/orbivisorctl/src/media.rs::watch_download` | `crates/orbivisorctl/src/template.rs::image_bodies` `crates/orbivisorctl/src/template.rs::image_list_row` `crates/orbivisord/tests/templates.rs::image_catalog_downloads_a_template` | 시험 |
| 이미지 화면은 이미지로 표시한 볼륨과 그것으로 만든 VM을 보인다 | `web/src/images/DiskImagesView.tsx::DiskImagesView` `web/src/images/library.ts::vmsFromImage` `web/src/storage/VolumesPage.tsx::VolumesPage` | `web/src/images/DiskImagesView.test.tsx` | 시험 |
| 웹은 닿지 않는 카탈로그 보기를 감춘다 | `web/src/images/ImagesPage.tsx::ImagesPage` `web/src/images/DiskImagesView.tsx::StoreBar` | `web/src/images/DiskImagesView.test.tsx` | 시험 |
| 웹은 올리는 이미지를 이미지 저장소에 두자고 한다 | `web/src/images/library.ts::imageStore` `web/src/images/library.ts::recommendStore` `web/src/images/library.ts::looksLikeOsImage` `web/src/images/DiskImagesView.tsx::StoreBar` `web/src/storage/create/ImageCard.tsx::ImageCard` `web/src/images/library.ts::storeRank` `web/src/storage/pools.ts::isShared` `web/src/storage/pools.ts::holdsFiles` | `web/src/images/DiskImagesView.test.tsx` | 시험 |
| 웹의 카탈로그 보기는 받은 볼륨과 받는 중 진행을 함께 보인다 | `web/src/images/CatalogView.tsx::CatalogView` `web/src/images/images.ts::activeDownloads` | `web/src/images/CatalogView.test.tsx` | 시험 |
| 웹의 받기 카드는 고르지 않은 값을 채우고 틀린 템플릿을 보내지 않는다 | `web/src/images/create/download.ts::downloadProblems` `web/src/images/create/DownloadCard.tsx::DownloadCard` `web/src/images/create/CatalogCard.tsx::guessCatalog` `web/src/images/CatalogView.tsx::CatalogView` | `web/src/images/CatalogView.test.tsx` | 시험 |
| Terraform은 카탈로그 항목 하나를 읽는다 | `terraform/internal/datasources/datasources.go::Read` | — | 코드 |

## 확인 메모

- **계보**: 계획 194 1부에서 웹의 공유 파일 풀 추천에 CephFS를 포함했다.
  설계 `docs/superpowers/specs/2026-11-17-templates-linked-clones-design.md` §8과 스테이지 보고(S1·S4·S5·S6·S7), 계획
  `docs/superpowers/plans/2026-11-18-plan58-templates.md`, `docs/superpowers/plans/2026-12-17-plan116-menus.md`(116-2·116-3)를 검색해 읽었다. 계획 58이
  카탈로그·관리자 항목·받기와 템플릿을, 73이 설정 이력에서 URL 가림을, 102가 공간 구성원의 카탈로그 읽기를, 116이 이미지 표시·이미지 저장소·폐쇄망·
  닿음과 지금의 이미지 화면을 더했다.
  - 계획 175의 루트 묶음과 계획 96-8의 디스크 설치를 `docs/guide/containers.md` 만들기와 `docs/guide/guest-tools.md`의 Linux 템플릿 절에서 대조했다.
- **문서와 코드의 차이**(문서 위치 — 문서의 말 — 코드의 동작):
  - `docs/guide/vms.md` 이미지 라이브러리의 "이미지 저장소" — 섞인 판이면 설정과 표시 바꾸기가 409 `cluster_upgrading`이다 — 설정 `images`만 그렇고
    `PUT /volumes/{key}/role`은 기능을 보지 않는다(표시는 레이블이라 기능과 상관없다는 것이 핸들러의 주석이다).
    `crates/orbivisor-api/src/volumes.rs::set_volume_role`
  - 같은 절의 "받기 → 템플릿" — 웹 화면은 가상 머신 › 이미지·ISO › OS 이미지다 — 가상 머신 › 이미지의 카탈로그 보기(`/images?tab=catalog`)다.
    `web/src/images/ImagesPage.tsx::ImagesPage`
  - CLI 도움말 `image catalog add <ID>` — id에 `_`를 쓸 수 있다 — 서버는 `_`가 든 id를 400으로 거절한다.
    `crates/orbivisor-types/src/image_catalog.rs::validate`
  - 설계(2026-11-17) 스테이지 보고 S1 — 관리자 항목의 검사를 `PATCH /settings`도 부른다 — `PATCH /settings`에는 `image_catalog` 칸이 없고 항목은
    `POST /image-catalog`와 `DELETE /image-catalog/{id}`로만 바뀐다(같은 문서의 S5가 고쳐 적었다). `crates/orbivisor-api/src/settings.rs::SettingsPatch`
  - 계획 116의 결정 — 설정은 `image_pool`과 `offline`이다 — `images.pool`과 `images.offline`이다. `crates/orbivisor-types/src/settings.rs::ImageSettings`
  - 계획 116-3 — 이미지 줄에 템플릿 만들기가 있다 — 줄의 동작은 VM 만들기·데이터 디스크로 바꾸기·지우기다. `web/src/images/DiskImagesView.tsx::DiskImagesView`
  - `docs/guide/vms.md` 이미지 라이브러리의 "링크 확인"과 `docs/architecture.md` 10.4·17절 — 내장 항목의 링크를 주 1회 확인한다 — 작업의 계기가
    `workflow_dispatch`뿐이라 손으로 시작할 때만 돈다(파일의 주석은 2026-12-20부터라고 한다). `.github/workflows/catalog.yml`
  - `docs/guide/vms.md` 이미지 라이브러리 — URL 받기 경로는 `POST /volumes/-download`다 — 대장 D-43과 같다.
  - `docs/guide/web-ui.md` VM 만들기 화면의 용도 카드와 OS 고르기 — 라이브러리에서 받은 이미지는 템플릿이 된다 — 대장 D-179와 뿌리가 같다. `template`을 준
    받기만 템플릿이 되고, 아니면 이미지로 표시한 볼륨이 된다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS와 RBD의 추천 순서와 백업 표시 예외는 코드로 확인했다. `web/src/storage/pools.test.ts`는 CephFS의 공유·파일 분류까지만 단언한다.
  - 카탈로그의 컨테이너 만들기 권한 검사와 이동 경로는 코드로 확인했다.
  - 카탈로그에서 받을 때 풀의 첫 확인을 기다리는 시간과 즉시 반환 조건은 코드로 확인했다.
  - 카탈로그는 내장 항목 뒤에 관리자 항목을 이어 보인다: 내장 항목이 16개라는 것(시험은 id마다 두 아키텍처가 있음을 본다), 모르는 아키텍처의 400.
  - 카탈로그는 시스템을 읽는 사람과 공간 구성원이 본다: "볼 수 없는 볼륨", 닿음 경로의 권한, 아래로 내려가지 않는 grant만 있을 때의 403.
  - 항목은 그 URL에서 받아 둔 볼륨을 함께 알린다: "템플릿을 만들지 못한 받기", 같은 URL의 다른 아키텍처 항목.
  - 관리자 항목은 받을 수 있는 모양이어야 한다: 감사 설명. 칸마다의 거절은 타입 시험이 단언하고 API의 400은 사용자 정보와 `aarch64` BIOS만 본다.
  - 관리자 항목은 id와 아키텍처로 하나이고 내장 id를 쓰지 않는다: "항목이 가득 찼다"의 HTTP 400(타입 시험은 오류 종류만 본다)과 겹침보다 개수를 먼저 보는
    것.
  - 관리자 항목은 클러스터 관리자만 바꾼다: 지우기의 403.
  - 지우기는 관리자 항목만 빼고 받은 것은 남긴다: 받은 볼륨과 템플릿이 남는 것.
  - 닿음은 노드가 짧게 묻고 10분 동안 기억한다: "10분 안에 다시 묻는다", 3초 제한과 HEAD, 묻는 주소(시험은 제한 시간을 스스로 주고 확인
    함수의 참·거짓만 본다).
  - 받기는 항목의 URL과 체크섬으로 받기 Task를 만든다: "볼륨만 받는다"의 `template` 없는 202(시험은 템플릿과 함께 받는다), 감사 설명, "체크섬 파일로
    확인하는 항목"의 Task 칸, "볼륨의 형식"(시험의 `qcow2` 단언은 볼륨이 남아 있을 때만 돈다), 없는 풀의 400.
  - 적지 않은 아키텍처와 볼륨 이름은 받는 노드와 id로 정한다: "받을 노드가 없다", "쓸 수 없는 이름", 아키텍처를 알리지 않은 노드. 볼륨 이름을 늘 단언하는
    `image_catalog_downloads_a_template`은 기능 `qemu-it`를 켜야 돈다.
  - 카탈로그를 쓰는 요청은 모든 노드가 알 때만 받는다: "항목 더하기와 지우기", `install-media`를 모르는 노드.
  - 템플릿으로 받기는 템플릿을 만들 수 있을 때만 시작한다: 512의 배수가 아닌 크기, `template` 없이 받을 때 아키텍처를 보지 않는 것, "VM이 될 수 없는
    초안".
  - 템플릿 초안에는 호스트 이름과 고정 주소를 두지 않고 비밀번호는 해시로 둔다: 가린 글을 보냈을 때의 400.
  - 받은 볼륨으로 만드는 템플릿은 정한 꼴이다: "이미지보다 작은 크기", `x86_64`의 `q35`.
  - 준비된 디스크 볼륨의 이미지 표시를 바꾼다: "이미지가 될 수 없는 볼륨"의 ISO·`pending`(404는 시험이 본다), 권한, 감사 설명, 같은 값이면 쓰지 않는 것.
  - VM이 쓰는 디스크는 이미지가 되지 못한다: "떼는 중인 디스크", "표시를 뗀다", 템플릿의 디스크.
  - 이미지 설정은 있는 풀과 폐쇄망 여부를 칸마다 바꾼다: 감사 설명, "저장소로 정한 풀을 지운다".
  - CLI는 카탈로그를 보고 받고 관리자 항목을 다룬다: `--no-wait`, `--cpu-model`·`--cpu-policy`의 거절.
  - 이미지 화면은 이미지로 표시한 볼륨과 그것으로 만든 VM을 보인다: 준비되지 않은 이미지의 막힌 동작, "볼륨 화면에서 이미지로 표시한다".
  - 웹은 닿지 않는 카탈로그 보기를 감춘다: "아직 모른다", `images.offline`으로 감추는 것, ISO 보기에 까닭이 없는 것.
  - 웹은 올리는 이미지를 이미지 저장소에 두자고 한다: 올리기 카드가 저장소를 먼저 골라 두는 것, "관리자가 바꾼다", "저장소를 쓸 수 없는 노드로 올린다",
    "가져오기 폴더의 파일을 고른다", "데이터 디스크로 올린다", 여유와 이름으로 가르는 차례, 모두 백업 풀일 때.
  - 웹의 카탈로그 보기는 받은 볼륨과 받는 중 진행을 함께 보인다: "받기가 끝난다", 주소에 남는 `?arch=`, 받은 볼륨이 없을 때의 `—`.
  - 근거를 `코드`로 둔 "들여오기는 이미지로 받는 디스크 볼륨에만 이미지 표시를 붙인다"는 일부 길만 시험이 있다: 조각 업로드(`a_chunked_upload_can_become_an_image`)와
    레이블로 만든 볼륨(`the_role_of_a_ready_disk_can_change`의 끝). 나머지 네 길, ISO, 사전 확인은 코드로만 확인했다.
  - `rootfs` 항목의 기능 검사와 템플릿 초안의 `guest_tools` 검사·감사 설명은 코드로 확인했다.
- **다루지 않는 것**:
  - 올리기·URL 받기의 확인, 체크섬 파일을 읽는 법과 체크섬 불일치, 사설 주소 거절, 받기의 단계, 템플릿을 만들지 못했을 때 받은 볼륨을 남기고
    알리는 것, 받기 Task의 URL 가림 — `volume-import`
  - 풀 폴더에서 가져오기 — `pool-import-folder`, 볼륨 만들기·지우기 — `volumes`, 이미지를 새 볼륨으로 복사 — `volume-snapshots`
  - 이미지 화면의 ISO 보기와 ISO·cloud-init — `install-media`, 게스트 도구 — `guest-tools`
  - 템플릿의 배포와 되돌리기 — `templates-clones`, 이미지에서 VM을 만드는 화면 — `vm-create-wizard`, 여러 대 — `vm-batch`, 만들기 전 확인 — `vm-create-check`
  - CPU 모델 고정과 플래그 — `cpu-models`, 클러스터 CPU 기준 — `cpu-baseline`, 전용 CPU·hugepages — `numa-pinning`, 디스크 파일로 VM을 이전하며 이미지로도 남기기 — `vm-import`
  - 설정의 다른 칸과 쓰기의 공통 규칙 — `cluster-settings`, 설정 이력 — `config-history`, 매니페스트로 설정 바꾸기 — `declarative-apply`
  - 이웃 스펙에도 있는 같은 규칙(값은 같다): 풀 폴더 가져오기의 이미지 표시 — `pool-import-folder`, 받기 Task의 cloud-init 가림(`user_data`·`vendor_data`까지의
    공통 규칙) — `tasks`, 카탈로그 템플릿의 루트 `vm.dedicated` — `numa-pinning`
  - 내장 항목의 링크를 확인하는 작업(`.github/workflows/catalog.yml`, `crates/orbivisorctl/tests/catalog.rs`)은 제품의 동작이 아니라 뺐다. 지금은 손으로 시작할
    때만 돈다.
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**:
  - 결함 의심: 공간 구성원이 웹에서 카탈로그를 볼 수 없다. 지금 동작 — 서버는 공간 구성원에게 `GET /image-catalog`와 닿음을 답하지만, 웹은 루트의
    `system.read`가 없으면 묻지 않고 권한이 필요하다고 알린다. 의심하는 까닭 — 계획 102가 서버의 권한을 넓혔고 `docs/guide/folders.md`도 공간
    구성원이 카탈로그 목록을 본다고 하는데, 웹의 주석과 시험(`CatalogView.test.tsx`)은 아직 서버가 루트 `system.read`를 본다고 전제한다. 이 사용자는
    닿음도 묻지 않고 설정(루트 `cluster.read`)도 읽지 못해 폐쇄망에서도 카탈로그 보기가 목록에 남는다. 앵커 — `web/src/images/CatalogView.tsx::CatalogView`,
    `web/src/images/ImagesPage.tsx::ImagesPage`, `crates/orbivisor-api/src/images.rs::list_catalog`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: URL에 질의 문자열이 든 항목의 받는 중 표시가 관리자에게 보이지 않는다. 지금 동작 — 웹은 Task의 URL과 항목의 URL이 같은지 보는데, Task의
    URL은 누구에게나 가려 나가고 관리자의 항목 URL은 가리지 않는다. 의심하는 까닭 — 관리자가 아니면 둘 다 가려져 맞는다. 앵커 —
    `web/src/images/images.ts::activeDownloads`, `crates/orbivisor-api/src/volumes.rs::public_task`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 새 판의 내장 id와 겹친 관리자 항목은 지울 수 없고 다른 항목도 더하지 못한다. 지금 동작 — 관리자가 쓰던 id가 새 판의 내장 목록에 들어오면,
    지우기는 관리자 항목이 있는지 보기 전에 내장 id라서 400이고, 더하기는 저장된 목록 전체를 다시 검사해 상관없는 새 항목도 400 `image id … is a built-in
    image`다. 목록에는 같은 id와 아키텍처가 두 번 나오고 받기는 내장 항목을 고른다. 의심하는 까닭 — 내장 목록은 판마다 바뀌는데 관리자 항목을 바꾸는 길은
    이 둘뿐이라(`PATCH /settings`와 매니페스트에는 칸이 없다) API로 풀 수 없다. 앵커 — `crates/orbivisor-api/src/images.rs::remove_catalog_image`,
    `crates/orbivisor-api/src/images.rs::add_catalog_image`, `crates/orbivisor-types/src/image_catalog.rs::validate_custom`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 템플릿으로 받기가 네트워크의 `network.assign`을 보지 않는다. 지금 동작 — 초안의 네트워크는 있는지만 보고 Task도 권한을 보지 않아, 루트의
    `vm.create`와 풀의 `storage.allocate`만 있으면 붙일 권한이 없는 네트워크에 NIC를 둔 템플릿을 만든다. 볼 수 없는 네트워크가 있는지도 400의 유무로
    드러난다. 의심하는 까닭 — VM 만들기·복제·백업 복원·VM 가져오기는 NIC의 네트워크마다 `network.assign`을 요구하고, 안내서는 받기가 VM 만들기와 같은
    검사를 미리 한다고 한다. 내장 역할 `operator`는 두 권한을 함께 가져 사용자 정의 역할에서 드러난다. 앵커 — `crates/orbivisor-api/src/images.rs::draft`,
    `crates/orbivisor-api/src/vms.rs::check_attachments`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: id가 `import`나 `download`인 `x86_64` 항목은 이름 없이 받을 수 없다. 지금 동작 — 더하기는 201인데 기본 볼륨 이름이 볼륨의 예약 이름이라 `name`
    없이 받으면 늘 400이다(`name`을 적으면 받는다). 의심하는 까닭 — id 검사는 기본 볼륨 이름이 늘 쓸 수 있는 이름이 되는 id만 받으려는 것인데 예약 이름을
    보지 않는다. 앵커 — `crates/orbivisor-types/src/image_catalog.rs::valid_id`, `crates/orbivisor-api/src/volumes.rs::check_volume_name`. 코드로만 확인,
    재현하지 않음.
  - 의문: 항목의 `volumes`가 Task 기록이 남아 있는 동안만 보인다. 지금 동작 — 끝난 Task를 정리하면(`tasks`의 보존 규칙) 볼륨이 있어도 목록에서
    빠지고, CLI·Terraform의 `volumes`도 같다. 볼륨에 출처를 남기지 않는 것이 의도인지 적은 곳을 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/images.rs::list_catalog`.
  - 의문: 서버가 이미지로 표시한 볼륨을 VM에 바로 붙이는 것을 막지 않는다. 레이블 상수의 주석은 VM이 이미지를 바로 붙이지 않고 복사해 쓴다고 하지만
    표시를 읽는 함수를 쓰는 서버 코드가 없고, 붙은 뒤에도 표시가 남아 화면은 이미지로 보인다. 앵커 —
    `crates/orbivisor-types/src/storage.rs::is_image`, `crates/orbivisor-api/src/volumes.rs::set_volume_role`.
  - 의문: 매니페스트가 바꿀 수 있는 설정 칸의 목록에 `images`가 없다. `PATCH /settings`는 `images`를 받지만, 지금과 다른 `images`를 선언한 매니페스트는
    계획에서 `immutable`로 막힌다. 같은 목록에서 빠진 칸이 더 있어 의도인지 정하지 못했다(`declarative-apply`의 몫). 앵커 — `crates/orbivisor-api/src/declarative/kinds/settings.rs::PATCHABLE`.
  - 대장에 이미 오른 것: 이미지로 만드는 VM의 서버 확인이 늘 실패한다(Q-212), CLI 탭이 이미지 복사를 빠뜨린다(Q-219), 암호화 이미지를 복사하는 묶음을
    잘못 거절한다(Q-247). 받기 Task를 만들지 못하면 `pending` 볼륨이 남는 것(Q-42)은 카탈로그 받기도 같은 함수(`start_download`)를 써서 같다. 템플릿 초안의
    `cloud_init`에서 비밀번호의 `********`만 거절하고 `user_data`의 것은 그대로 담는 것은 Q-252에 들어 있다.
