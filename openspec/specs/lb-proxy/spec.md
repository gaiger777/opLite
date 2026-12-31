# lb-proxy

> 기준 main `439f0bb0` (2026-12-31) · 도메인 network · 계보 계획 67·156·178-2, 199 · 안내서 `docs/guide/network.md#프록시로-나누기`

## Purpose

운영자는 TCP 연결을 프록시로 보내고 HTTP 요청을 호스트와 경로에 맞춰 나눌 수 있다. 리더는 이를 맡을 디스크 없는 VM을 만들고 교체하며, 각 노드는 자기 프록시의 HAProxy 설정을 맞춘다.

## Requirements

### Requirement: 처음 켤 때는 프록시를 실행할 노드가 필요하다

API는 프록시를 켜거나 설정을 바꿀 때 모든 노드의 `lb-proxy` 지원을 요구하고 처음 켤 때는 강한 격리 준비를 알린 노드가 하나 이상인지 확인해야 한다(SHALL).

#### Scenario: 지원하지 않는 노드

- **WHEN** 일부 노드에 기능이 빠진 채 `proxy`를 새로 주면
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 준비된 노드가 없음

- **WHEN** 모든 노드에서 `containers.isolation.ready`가 참이 아니면
- **THEN** 켜기 요청은 409 `proxy_unavailable`이다
- **AND** 기존 프록시의 크기만 바꾸면 이 준비 검사를 생략한다

### Requirement: 프록시를 설정하려면 VM을 만들 권한이 필요하다

API는 새로 주거나 바꾼 프록시 설정에는 선택한 VM 폴더 또는 루트의 `vm.create`를 요구하고 울타리 토큰을 거절해야 한다(SHALL).

#### Scenario: 설정 변경

- **WHEN** 네트워크에 필요한 권한만 있는 사용자가 메모리를 512 MiB로 바꾸면
- **THEN** 403이다
- **AND** `vm.create`도 있으면 200으로 바뀐다

#### Scenario: 폴더 확인

- **WHEN** 관리자가 없는 폴더 id를 주면
- **THEN** 404 `not_found`다
- **AND** 존재해도 VM을 받지 않는 폴더면 400 `invalid_load_balancer`다

#### Scenario: 설정 해제

- **WHEN** 프록시 전용 칸이 없는 리스너에서 네트워크 권한만으로 `proxy: null`을 쓰면
- **THEN** `vm.create` 없이도 200으로 끌 수 있다

### Requirement: 대수와 VM 크기에는 한도가 있다

API는 프록시 수를 2대에서 4대, 한 대의 크기를 1개에서 8개 vCPU, 256 MiB에서 8,192 MiB로 제한해야 한다(SHALL).

#### Scenario: 빈 객체

- **WHEN** `proxy`에 빈 객체를 주면
- **THEN** 2대, 1 vCPU, 256 MiB, 폴더 지정 없음이다

#### Scenario: 한도 밖

- **WHEN** `count`가 9이거나 `memory_mib`가 255이면
- **THEN** 400 `invalid_load_balancer`다

### Requirement: 프록시는 TCP 리스너만 받는다

API는 프록시를 쓰면 UDP를 거절하고 쓰지 않으면 `http`·`tls`·`health.http_path`를 거절해야 한다(SHALL).

#### Scenario: UDP가 섞임

- **WHEN** UDP 리스너가 하나라도 있는 부하 분산기에 프록시를 켜면
- **THEN** 400 `invalid_load_balancer`다

#### Scenario: HTTP 검사가 남음

- **WHEN** HTTP 규칙을 모두 없앴어도 `health.http_path`를 둔 채 프록시를 끄면
- **THEN** `NeedsProxy`로 거절된다

### Requirement: HTTP 규칙은 호스트나 경로를 하나 이상 지정한다

API는 한 리스너에 HTTP 규칙 32개까지, 규칙마다 호스트 16개와 멤버 64개까지 받고 호스트와 경로가 모두 빠지면 거절해야 한다(SHALL).

#### Scenario: 규칙 수

- **WHEN** 조건이 있는 규칙이 32개이면
- **THEN** 수 검사를 통과하고 33개면 `TooManyRules`다

#### Scenario: 빈 규칙

- **WHEN** 멤버만 있고 `hosts`와 `path_prefix`가 비었으면
- **THEN** `RuleMatch`다
- **AND** 호스트가 17개여도 같은 오류다

#### Scenario: 잘못된 호스트

- **WHEN** `a:80`, `a..b`, `*.*.a` 또는 길이 64인 이름 마디를 주면
- **THEN** `Host` 오류다
- **AND** 앞의 `*.`를 뺀 길이는 최대 253이고 각 마디는 1자에서 63자다

#### Scenario: 규칙별 멤버

- **WHEN** 한 규칙에 서로 다른 멤버 65개를 두면
- **THEN** 기본 멤버가 하나도 없어도 거절된다

### Requirement: 규칙의 경로는 풀어 쓴 형태로 받는다

API는 경로 조건과 건강 검사 경로에 빗금으로 시작하는 최대 256자의 허용 문자열을 요구하고 조건에는 퍼센트 표기·연속 빗금·점 하나나 둘뿐인 마디를 허용하지 않아야 한다(SHALL).

#### Scenario: 두 경로에 공통

- **WHEN** 맨 앞 빗금이 없거나 공백·물음표가 있으면
- **THEN** `path_prefix`와 `health.http_path` 모두 `Path`로 거절된다

#### Scenario: 조건에만 적용

- **WHEN** `/%61`, `/a//`, `/a/../b`를 조건으로 넣으면
- **THEN** `PathForm`이다
- **AND** `/.well-known/a..b/`는 통과한다

### Requirement: 자동 확장의 최대 수로 규칙의 크기를 검사한다

API는 최대 복제 수를 적용해 각 목록의 한도까지 늘린 뒤 모든 규칙의 멤버 합이 1,024개를 넘거나 생성할 설정의 추정 길이가 256 KiB를 넘으면 거절해야 한다(SHALL).

#### Scenario: 규칙 32개에 원본 하나씩

- **WHEN** `max_clones`가 31이면
- **THEN** 32 곱하기 32로 1,024개라 통과한다
- **AND** 32이면 1,056개라 `TooManyRuleMembers`다

#### Scenario: 긴 설정

- **WHEN** 호스트와 경로를 길게 넣어 추정한 설정이 262,144바이트를 넘으면
- **THEN** `TooLong`이다

### Requirement: 호스트와 경로는 요청을 정규화해 순서대로 비교한다

데몬은 규칙 순서대로 한 규칙의 호스트 중 하나와 지정된 경로 조건을 함께 검사하고 맞지 않으면 리스너의 기본 멤버를 고르도록 설정해야 한다(SHALL).

#### Scenario: 호스트와 경로

- **WHEN** 조건이 `api.example.com` 또는 `*.api.example.com`과 `/v1`이면
- **THEN** 호스트의 포트와 끝 점을 떼고 소문자로 비교하며 경로는 `/v1` 또는 `/v1/`로 시작하는 경우에 맞춘다
- **AND** `/v10`은 이 경로에 맞지 않는다

#### Scenario: 같은 경로의 다른 표기

- **WHEN** 경로 조건이 있는 리스너의 설정을 만들면
- **THEN** `url_dec`와 이어진 빗금을 하나로 줄이는 비교값을 쓴다
- **AND** 값이 없거나 `.`·`..` 마디가 있으면 400으로 거절하도록 쓴다

#### Scenario: 규칙별 목적지

- **WHEN** `tcp/80`의 첫 규칙과 둘째 규칙에 모두 맞을 수 있으면
- **THEN** `tcp-80-r0`, `tcp-80-r1` 순으로 검사하고 기본 목적지는 `tcp-80`이다
- **AND** 멤버 없는 규칙도 서버가 없는 별도 목적지로 남는다

### Requirement: 프록시는 HTTP 전달 헤더를 다시 쓴다

데몬은 HTTP를 대상에 보낼 때 `Forwarded`를 지우고 요청 출발 주소와 프록시 쪽 프로토콜로 전달 헤더를 설정하도록 해야 한다(SHALL).

#### Scenario: 평문 HTTP

- **WHEN** TLS 없이 HTTP로 전달하면
- **THEN** `X-Forwarded-For`는 `%[src]`, `X-Forwarded-Proto`는 `http`로 덮어쓰도록 설정한다

#### Scenario: TLS 종료

- **WHEN** HTTP와 TLS가 함께 있으면
- **THEN** `X-Forwarded-Proto`는 `https`다

### Requirement: 프록시가 기본 멤버와 규칙의 멤버를 직접 검사한다

데몬은 건강 검사가 있는 리스너의 모든 목적지에 검사 조건을 넣고 HTTP 경로가 있으면 그 경로의 GET 응답 200부터 399까지를 성공으로 설정해야 한다(SHALL).

#### Scenario: 규칙의 주소 멤버

- **WHEN** 호스트 `Api.example.com`과 검사 경로 `/up`을 둔 규칙에 주소 멤버가 있으면
- **THEN** `Host`에 별표가 없는 첫 호스트를 쓰고 기본 검사 값이면 `check inter 5s rise 2 fall 3`과 제한 시간 3초를 넣는다

#### Scenario: 기본 멤버

- **WHEN** HTTP 검사의 규칙 호스트가 없으면
- **THEN** `Host localhost`다
- **AND** TCP 검사라면 `httpchk`를 쓰지 않는다

### Requirement: 친화가 있으면 프록시가 출발 주소로 대상을 고른다

데몬은 `affinity_secs`가 있으면 HAProxy 목적지에 출발 주소 기준의 일관 해시를 쓰고 없으면 순환 방식을 써야 한다(SHALL).

#### Scenario: 친화 있음

- **WHEN** `affinity_secs`를 설정하면
- **THEN** `balance source`와 `hash-type consistent`가 들어간다
- **AND** HAProxy의 이 설정에 초 수를 따로 쓰지 않는다

#### Scenario: 친화 없음

- **WHEN** 친화를 지정하지 않으면
- **THEN** 기본 목적지와 규칙마다 `balance roundrobin`이다

### Requirement: 리더가 작업할 수 있는 때에만 상태를 맞춘다

리더는 모든 노드가 기능을 지원하고 진행 중인 클러스터 업그레이드와 복원 보류가 없으며 읽기 장벽을 통과했을 때만 프록시를 조정해야 한다(SHALL).

#### Scenario: 시작을 기다리는 예약 업그레이드

- **WHEN** 클러스터 업그레이드가 `scheduled` 상태로만 남아 있다
- **THEN** 업그레이드가 예약된 사실만으로 프록시 조정을 건너뛰지 않는다. 기능 지원과 복원 보류, 읽기 장벽 조건은 그대로다

#### Scenario: 공통 회차

- **WHEN** 기본 10초 회차가 오면
- **THEN** 프록시를 자동 확장보다 먼저 처리한다

#### Scenario: 멈춘 회차

- **WHEN** 리더가 바뀌거나 `scheduled`가 아닌 미완료 업그레이드가 있으면
- **THEN** 그 회차에 프록시를 만들지 않고 메모리의 연속 장애 시작 시각을 비운다

#### Scenario: 겹친 쓰기

- **WHEN** 부하 분산기 판이 바뀌어 상태 저장이 실패하면
- **THEN** 그 회차의 상태 변경 감사 기록을 쓰지 않는다
- **AND** 성공한 변경은 `lb.proxy`로 기록한다

### Requirement: 프록시의 id와 MAC을 먼저 정한다

리더는 만들 프록시의 id와 MAC을 `starting`으로 기록한 다음 그 값과 설정한 크기로 할당량을 검사해 시스템 VM을 만들어야 한다(SHALL).

#### Scenario: 두 대 만들기

- **WHEN** 기본 설정으로 켠 뒤 처음 조정하면
- **THEN** `starting`은 둘이고 실제 VM은 0대다
- **AND** 다음 회차에서 성공하면 메모리 256 MiB·디스크 0개·주소 하나의 VM 두 대가 생긴다

#### Scenario: VM 구성

- **WHEN** `front`의 프록시를 만들면
- **THEN** 이름은 `front-px-`로 시작하고 VIP 네트워크에 virtio NIC 하나, `power = running`, `appliance.load_balancer`와 `orbivisor.io/lb-proxy` 레이블을 둔다

### Requirement: 복원 도우미와 프록시의 초기 램 디스크를 구분한다

일반 이미지 빌드는 같은 커널과 에이전트를 사용해 복원용 `initrd.img`와 프록시용 `proxy.img`를 따로 만들고 `manifest.json`에 각 파일의 해시와 프록시의 파일명·HAProxy 버전을 기록해야 한다(SHALL).

#### Scenario: 프록시 전용 라이브러리

- **WHEN** `debian.lock`과 `proxy.lock`에 서로 다른 libc를 지정하고 일반 이미지를 만든다
- **THEN** 프록시 이미지에는 HAProxy와 `proxy.lock`에서 가져온 라이브러리, 네트워크에 필요한 모듈이 들어가고 복원 도구는 빠진다

#### Scenario: 라이브러리가 빠졌다

- **WHEN** HAProxy가 필요로 하는 라이브러리가 프록시 잠금 파일의 패키지에 없다
- **THEN** 빠진 라이브러리 이름을 알리고 빌드가 실패한다

### Requirement: 프록시 안에서 주소를 적용하고 이웃에게 알린다

프록시 에이전트는 NIC의 주소와 MTU를 검사하고 네트워크를 설정한 뒤 HAProxy 설정을 적용해야 한다(SHALL).

#### Scenario: 주소와 경로를 설정한다

- **WHEN** 올바른 IPv4와 접두 길이 1~32, MTU 576~65535를 받는다
- **THEN** 링크를 켜고 MTU와 주소를 지정한다. 게이트웨이를 받았을 때만 기본 경로를 설정하는 메시지를 보낸다

#### Scenario: 잘못된 주소

- **WHEN** 주소나 게이트웨이가 미지정 주소 `0.0.0.0`, 루프백, 멀티캐스트 또는 `255.255.255.255`이거나 접두 길이·MTU가 범위 밖이다
- **THEN** 네트워크와 HAProxy에 새 설정을 적용하기 전에 오류를 반환한다

#### Scenario: 주소를 알리지 못했다

- **WHEN** 설정 적용이 끝났지만 이웃에게 주소를 알리는 과정에서 오류가 난다
- **THEN** 오류를 기록하고 프록시 상태를 응답한다

### Requirement: 실행할 때 프록시용 이미지를 검사한다

QEMU 드라이버는 프록시를 켜기 전에 호스트 아키텍처와 빌드에 맞는 보조 이미지를 검사하고 프록시용 초기 램 디스크가 있는지 확인해야 한다(SHALL).

#### Scenario: 컨테이너용만 있음

- **WHEN** 강한 격리 컨테이너용 파일만 있고 프록시용 이미지가 없으면
- **THEN** `StartFailed`와 `cannot start load balancer proxies`가 나온다

#### Scenario: 가상화 가속

- **WHEN** TCG이고 흉내 내기를 허용하지 않았으면
- **THEN** 이미지를 쓰기 전에 `StartFailed`로 막는다

### Requirement: 같은 노드에 모인 프록시를 다시 나눈다

스케줄러는 같은 부하 분산기의 프록시끼리 다른 노드를 선호하고 리더는 같은 노드에서 서비스 중인 여분의 프록시가 300초를 채웠을 때 빈 후보가 있으면 교체를 시도해야 한다(SHALL).

#### Scenario: 노드 한 대

- **WHEN** 한 노드에 두 대를 두고 400초가 지나면
- **THEN** 둘 다 남아 있다
- **AND** 배치 규칙은 가중치 100의 `SoftAntiAffinity`다

#### Scenario: 새 노드

- **WHEN** 다른 후보가 생기면
- **THEN** 서비스 중인 둘을 두고 한 대를 `starting`에 넣어 새 노드에 만든다

### Requirement: 목표 대수가 모두 준비된 뒤 VIP를 넘긴다

리더는 실행 중이고 준비를 알린 온라인 노드의 프록시가 목표 대수만큼 `in-service`에 들면 처음 `serving`을 켜고 OVN은 그 단계의 프록시들만 목적지로 써야 한다(SHALL).

#### Scenario: 두 대 중 한 대만 준비

- **WHEN** 아직 `serving`이 거짓이면
- **THEN** 기존 TCP 전용 22번은 실제 멤버로 가고 HTTP 80번은 목적지가 비어 있다

#### Scenario: 전환 뒤

- **WHEN** `in-service` 둘과 `starting`·`draining` 각 하나가 있으면
- **THEN** OVN에 보낼 80번 목적지는 서비스 중인 두 프록시의 80번뿐이다
- **AND** 프록시에 보내는 실제 멤버 설정은 그대로다

#### Scenario: 앞단 건강 검사

- **WHEN** 프록시로 전환한 뒤 OVN에 보낼 검사를 만들면
- **THEN** 간격과 제한은 각 1초, 성공과 실패는 각 2회다

### Requirement: 서비스 중에는 한 번에 하나씩 교체한다

리더는 VIP를 맡긴 뒤 연속 60초 동안 건강하지 않거나 이미지·크기·폴더·네트워크가 낡은 프록시를 바꿀 때 시작 중인 프록시가 없으면 한 대만 더해야 한다(SHALL).

#### Scenario: 잠깐 회복

- **WHEN** 50초 만에 준비를 다시 알렸다가 다시 준비되지 않으면
- **THEN** 앞의 50초는 세지 않는다
- **AND** 새로 60초가 차면 기존 둘을 남기고 `starting` 하나를 더한다

#### Scenario: 판과 크기

- **WHEN** 노드의 이미지가 v1에서 v2로 바뀌거나 메모리를 256에서 512 MiB로 바꾸면
- **THEN** 새 VM이 차례로 대신한다
- **AND** 목표가 둘이면 교체 중에도 기존 둘 이상이 `in-service`에 남는다

#### Scenario: 목록 상한

- **WHEN** 예전 VM을 지우지 못해 더하면 12개가 넘으면
- **THEN** `last_error`에 노드 복구나 제거가 필요하다는 까닭을 남기고 추가하지 않는다

### Requirement: 시작 실패가 이어지면 대기를 늘린다

리더는 만들기에서 4xx가 나거나 만든 VM이 300초 동안 준비되지 않으면 실패를 세고 다시 만들 때까지 기다려야 한다(SHALL).

#### Scenario: 배치 불가

- **WHEN** 후보가 모두 오프라인이라 만들지 못하면
- **THEN** `failures`가 1이 되고 `last_error`에 까닭을 남긴다
- **AND** 10초 뒤에도 실패 수는 1이다

#### Scenario: 시작 제한

- **WHEN** 만든 지 300초가 되어도 준비되지 않으면
- **THEN** `deleting`으로 넘기고 첫 대기는 60초, 이어지는 실패는 두 배씩 최대 1,800초다

#### Scenario: 서버 쪽 일시 오류

- **WHEN** 만들기에서 503이 나오면
- **THEN** `last_error`만 쓰고 이번 오류를 `failures`에 더하지 않는다

### Requirement: 프록시를 끄거나 지우면 시스템이 VM을 정리한다

리더는 프록시를 끄면 서비스 중인 VM을 `draining`으로 넘기고 부하 분산기 상태에 남지 않은 프록시도 찾아 정리해야 한다(SHALL).

#### Scenario: TCP로 복귀

- **WHEN** `proxy: null`로 끄면
- **THEN** 남은 VM과 무관하게 OVN 입력은 실제 멤버로 돌아간다
- **AND** 서비스하던 VM은 `draining` 60초 뒤 `deleting`이 되고 정리가 끝나면 `status.proxy`가 사라진다

#### Scenario: 종료를 기다림

- **WHEN** 온라인 노드에서 지우는 단계에 든 뒤 180초가 지나도 멈추지 않았으면
- **THEN** 이미 진행 중이거나 끝난 지 60초 미만인 강제 종료가 없을 때 강제 종료를 시도한다
- **AND** 오프라인이면 강제 종료 대기를 0초로 본다

#### Scenario: 부하 분산기 삭제

- **WHEN** 프록시를 둔 부하 분산기를 지우면
- **THEN** 204 뒤에도 리더는 어느 상태 목록에도 없는 프록시를 찾아 없앤다

### Requirement: 사용자는 프록시 VM을 직접 고치지 못한다

API는 사용자 권한을 확인한 뒤 프록시 VM 경로에서 콘솔을 뺀 읽기와 `/migrate`를 제외한 조작을 409 `managed_vm`으로 막아야 한다(SHALL).

#### Scenario: 관리자 요청

- **WHEN** 설정 변경·삭제·콘솔·전원 끄기·복제·스냅샷·백업·내보내기·꺼서 옮기기를 요청하면
- **THEN** 각각 409 `managed_vm`이다
- **AND** 켜진 채 옮기기는 이 검사에서 거절하지 않는다

#### Scenario: 권한부터 검사

- **WHEN** 읽기만 가능한 사용자에게서 DELETE를 받으면
- **THEN** 403이다

#### Scenario: 일반 VM에 표시 추가

- **WHEN** 사용자가 VM 만들기에 `appliance`를 넣으면
- **THEN** 400이다

### Requirement: 조회에서 보이지 않는 프록시를 가린다

API는 부하 분산기 보기에서 읽을 수 없는 기존 프록시 VM을 빼고 노드 이름을 볼 수 없으면 프록시의 `last_error`를 숨겨야 한다(SHALL).

#### Scenario: 부하 분산기만 보임

- **WHEN** 목록이나 상세에서 서비스 상태를 보면
- **THEN** `serving`은 남고 기존 프록시의 id와 노드 이름이 든 오류가 나오지 않는다

#### Scenario: 변경 통지

- **WHEN** watch에 보낼 상태를 가리면
- **THEN** `status.proxy.vms`와 `last_error`에 같은 검사를 한다

### Requirement: 노드가 설정을 만들 때 NIC와 대상의 변경을 반영한다

데몬은 프록시의 첫 NIC에 맞는 IPv4·게이트웨이·MTU와 실제 멤버를 반영한 HAProxy 설정으로 판을 정해야 한다(SHALL).

#### Scenario: 라우팅 변경

- **WHEN** `/24`와 MTU 1400이 같고 광고할 게이트웨이만 사라지면
- **THEN** 게이트웨이가 없는 다른 판이 된다
- **AND** 리스너 포트를 80에서 81로 바꿔도 판이 달라진다

#### Scenario: 소유자 없음

- **WHEN** 일반 VM이거나 `appliance.load_balancer`가 가리키는 객체가 없어지면
- **THEN** 보낼 설정을 만들지 않는다

### Requirement: 드라이버는 같은 요청의 응답만 모은다

드라이버는 같은 흐름 번호의 상태와 통계 행을 끝 표시까지 모으고 응답 한도나 제한 시간을 넘으면 `NoAnswer`로 처리해야 한다(SHALL).

#### Scenario: 예전 응답

- **WHEN** 다른 번호의 7행 뒤에 이번 번호로 상태와 2행, 1행, 끝이 오면
- **THEN** 이번 3행만 돌려준다

#### Scenario: 수신 한도

- **WHEN** 상태가 없거나 4,096행 또는 총 4 MiB를 넘기면
- **THEN** `NoAnswer`다
- **AND** 명시적 거절은 `Refused`이고 제어 문자를 공백으로 바꿔 최대 512자까지 준다

### Requirement: 새 설정을 거절해도 실행 중인 이전 판을 구별한다

데몬은 HAProxy가 돌고 적용된 판이 있으면 새 설정의 거절 사유가 있어도 준비된 것으로 보고해야 한다(SHALL).

#### Scenario: 이전 판 유지

- **WHEN** `running`이 참이고 판이 있는데 새 설정을 거절하면
- **THEN** `ready`는 참이고 `error`에 거절 사유가 남는다

#### Scenario: 재시도

- **WHEN** 기본 2초마다 확인할 때 같은 판을 거절한 지 60초가 지나지 않았으면
- **THEN** 다시 보내지 않는다
- **AND** VM 하나에 진행 중인 요청이 있으면 다음 회차를 건너뛴다

#### Scenario: 응답 없음

- **WHEN** 한 요청이 20초를 넘겨 기존 보고가 있는 VM에서 `NoAnswer`가 나면
- **THEN** `ready`를 거짓으로 바꾼다
- **AND** 실행 중인 VM의 바뀐 상태는 성공한 쓰기 뒤 10초 이상 간격을 두고 알린다

### Requirement: 게스트는 새 설정을 검사한 뒤 다시 읽는다

프록시 에이전트는 새 설정을 검사해 통과한 뒤 교체하고 HAProxy를 시작하거나 다시 읽게 해야 한다(SHALL).

#### Scenario: 검사 또는 다시 읽기 실패

- **WHEN** 검사가 실패하면
- **THEN** 기존 설정 파일을 바꾸지 않는다
- **AND** 교체 뒤 다시 읽기가 실패하고 옛 설정을 읽어 두었으면 그 파일을 복구한다

#### Scenario: 이전 연결과 용량

- **WHEN** 게스트 총 메모리가 196,608 KiB로 읽히면
- **THEN** `maxconn`은 96 KiB로 나눈 2,048이며 하한은 256이다
- **AND** 이전 작업자의 `hard-stop-after`는 5분이다

#### Scenario: 다시 시작

- **WHEN** 적용된 판이 있는 HAProxy가 3회 연속 응답하지 않으면
- **THEN** 기존 프로세스를 끝내고 `restarts`를 올린 뒤 다시 시작을 시도한다

### Requirement: 선언에서 프록시 폴더를 경로로 적는다

선언형 API는 프록시의 VM 폴더를 경로로 바꾸고 선언에 `proxy`가 없으면 현재 값을 보존해야 한다(SHALL).

#### Scenario: 기존 설정

- **WHEN** `proxy.folder`가 `/edge`인 문서에서 `proxy`를 생략하고 미리 보면
- **THEN** `unchanged`가 1이다
- **AND** `null`을 주면 `update`가 1이다

#### Scenario: 새 폴더

- **WHEN** 없는 `/new`를 주면
- **THEN** `missing_reference`가 나온다
- **AND** 같은 묶음에 새 VM 폴더를 선언하면 이 문제가 사라진다

### Requirement: CLI는 지정한 프록시 칸과 HTTP 규칙만 고친다

CLI는 `lb proxy`와 `lb rule`에서 기존 설정을 읽어 지정한 칸이나 순번에 변경을 반영해야 한다(SHALL).

#### Scenario: 프록시 수

- **WHEN** `lb proxy set`으로 대수만 3으로 바꾸면
- **THEN** 기존 1 vCPU·256 MiB가 유지된다
- **AND** `lb proxy clear`는 `proxy: null`을 보낸다

#### Scenario: 규칙 순서

- **WHEN** `lb rule add`에 `--at 1`을 주면
- **THEN** 기존 첫째 앞에 넣고 생략하면 마지막에 넣는다
- **AND** `lb rule remove`도 1부터 세며 마지막 하나를 지워도 `http`는 남는다

#### Scenario: TCP로 전환

- **WHEN** `lb rule clear`를 쓰면
- **THEN** 선택한 리스너의 `http`를 지우되 `health.http_path`는 남긴다
- **AND** `lb health set`에서 `--http-path off`로 검사 경로를 따로 없앤다

### Requirement: 웹은 노드 지원과 규칙 입력을 확인한다

웹은 노드 목록으로 프록시 지원을 확인하고 대수·크기와 HTTP 조건 오류가 있으면 저장을 막아야 한다(SHALL).

#### Scenario: 지원하지 않는 노드

- **WHEN** 목록의 한 노드가 `lb-proxy`를 알리지 않으면
- **THEN** 프록시를 고르는 단추가 잠긴다

#### Scenario: 새 HTTP 규칙

- **WHEN** 호스트와 경로를 모두 비우면
- **THEN** 둘 중 하나를 넣으라고 한다
- **AND** 대수 3과 유효한 규칙을 보내면 `proxy.count`가 3이고 규칙별 대상은 `http.rules[].members`에 들어간다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 처음 켤 때는 프록시를 실행할 노드가 필요하다 | `crates/orbivisor-api/src/load_balancers.rs::check_proxy`, `crates/orbivisor-api/src/load_balancers.rs::create_load_balancer`, `crates/orbivisor-api/src/load_balancers.rs::patch_load_balancer` | `crates/orbivisor-api/tests/lb_proxy.rs::proxy_settings_are_checked` | 시험 |
| 프록시를 설정하려면 VM을 만들 권한이 필요하다 | `crates/orbivisor-api/src/load_balancers.rs::check_proxy`, `crates/orbivisor-api/src/load_balancers.rs::patch_load_balancer` | `crates/orbivisor-api/tests/lb_proxy.rs::proxy_settings_are_checked` | 시험 |
| 대수와 VM 크기에는 한도가 있다 | `crates/orbivisor-types/src/lb_proxy.rs::LbProxy::validate`, `crates/orbivisor-types/src/lb_proxy.rs::default_count`, `crates/orbivisor-types/src/lb_proxy.rs::default_vcpus`, `crates/orbivisor-types/src/lb_proxy.rs::default_memory` | `crates/orbivisor-types/src/lb_proxy.rs::defaults_and_the_stored_form`, `crates/orbivisor-types/src/lb_proxy.rs::http_needs_the_proxy_mode_and_the_proxy_mode_needs_tcp`, `crates/orbivisor-api/tests/lb_proxy.rs::proxy_settings_are_checked` | 시험 |
| 프록시는 TCP 리스너만 받는다 | `crates/orbivisor-types/src/lb_proxy.rs::validate` | `crates/orbivisor-types/src/lb_proxy.rs::http_needs_the_proxy_mode_and_the_proxy_mode_needs_tcp`, `crates/orbivisor-types/src/lb_proxy.rs::tls_is_checked` | 시험 |
| HTTP 규칙은 호스트나 경로를 하나 이상 지정한다 | `crates/orbivisor-types/src/lb_proxy.rs::validate`, `crates/orbivisor-types/src/lb_proxy.rs::valid_host`, `crates/orbivisor-types/src/load_balancer.rs::LoadBalancerSpec::validate` | `crates/orbivisor-types/src/lb_proxy.rs::rules_are_bounded_and_their_members_are_checked`, `crates/orbivisor-types/src/lb_proxy.rs::text_that_could_change_the_config_is_refused` | 시험 |
| 규칙의 경로는 풀어 쓴 형태로 받는다 | `crates/orbivisor-types/src/lb_proxy.rs::valid_path`, `crates/orbivisor-types/src/lb_proxy.rs::decoded_path`, `crates/orbivisor-types/src/lb_proxy.rs::validate` | `crates/orbivisor-types/src/lb_proxy.rs::text_that_could_change_the_config_is_refused` | 시험 |
| 자동 확장의 최대 수로 규칙의 크기를 검사한다 | `crates/orbivisor-types/src/lb_proxy.rs::fully_scaled`, `crates/orbivisor-types/src/lb_proxy.rs::validate` | `crates/orbivisor-types/src/lb_proxy.rs::the_clones_that_autoscale_may_add_are_counted`, `crates/orbivisor-types/src/lb_proxy.rs::a_config_the_proxy_could_not_take_is_refused` | 시험 |
| 호스트와 경로는 요청을 정규화해 순서대로 비교한다 | `crates/orbivisor-types/src/lb_proxy.rs::haproxy_config` | `crates/orbivisor-types/src/lb_proxy.rs::the_config_follows_the_spec` | 시험 |
| 프록시는 HTTP 전달 헤더를 다시 쓴다 | `crates/orbivisor-types/src/lb_proxy.rs::haproxy_config` | `crates/orbivisor-types/src/lb_proxy.rs::the_config_follows_the_spec`, `crates/orbivisor-types/src/lb_proxy.rs::the_config_opens_tls_only_with_a_certificate` | 시험 |
| 프록시가 기본 멤버와 규칙의 멤버를 직접 검사한다 | `crates/orbivisor-types/src/lb_proxy.rs::backend`, `crates/orbivisor-types/src/load_balancer.rs::member_addrs` | `crates/orbivisor-types/src/lb_proxy.rs::the_config_follows_the_spec` | 시험 |
| 친화가 있으면 프록시가 출발 주소로 대상을 고른다 | `crates/orbivisor-types/src/lb_proxy.rs::backend` | `crates/orbivisor-types/src/lb_proxy.rs::the_config_follows_the_spec` | 시험 |
| 리더가 작업할 수 있는 때에만 상태를 맞춘다 | `crates/orbivisor-api/src/lb_autoscale.rs::run`, `crates/orbivisor-api/src/lb_autoscale.rs::may_act`, `crates/orbivisor-api/src/lb_proxy.rs::ProxyTicker::tick_once`, `crates/orbivisor-api/src/lb_proxy.rs::step` `crates/orbivisor-types/src/upgrade.rs::is_active` | — | 코드 |
| 프록시의 id와 MAC을 먼저 정한다 | `crates/orbivisor-api/src/lb_proxy.rs::decide`, `crates/orbivisor-api/src/lb_proxy.rs::push`, `crates/orbivisor-api/src/lb_proxy.rs::create` | `crates/orbivisor-api/tests/lb_proxy.rs::makes_the_proxies_then_takes_the_vip_and_gives_it_back` | 시험 |
| 복원 도우미와 프록시의 초기 램 디스크를 구분한다 | `packaging/restore-image/build.sh`, `packaging/restore-image/imagetool.py`의 cmd_manifest 함수, `packaging/restore-image/proxy.lock` | `packaging/tests/restore-image-test.sh` | 시험 |
| 프록시 안에서 주소를 적용하고 이웃에게 알린다 | `crates/orbivisor-restore/src/agent/proxy.rs::handle`, `crates/orbivisor-restore/src/agent/proxy.rs::announce`, `crates/orbivisor-restore/src/agent/netlink.rs::check`, `crates/orbivisor-restore/src/agent/netlink.rs::messages` | `crates/orbivisor-restore/src/agent/netlink.rs::addresses_no_host_can_have_are_refused`, `crates/orbivisor-restore/src/agent/netlink.rs::every_message_states_its_own_length` | 시험 |
| 실행할 때 프록시용 이미지를 검사한다 | `crates/orbivisor-driver/src/qemu.rs::box_image` | `crates/orbivisor-driver/src/qemu.rs::a_container_needs_a_checked_kernel_image` | 시험 |
| 같은 노드에 모인 프록시를 다시 나눈다 | `crates/orbivisor-api/src/scheduler.rs::proxy_rules`, `crates/orbivisor-api/src/lb_proxy.rs::crowded`, `crates/orbivisor-api/src/lb_proxy.rs::decide` | `crates/orbivisor-api/tests/lb_proxy.rs::spreads_the_proxies_when_another_node_appears` | 시험 |
| 목표 대수가 모두 준비된 뒤 VIP를 넘긴다 | `crates/orbivisor-api/src/lb_proxy.rs::healthy`, `crates/orbivisor-api/src/lb_proxy.rs::decide`, `crates/orbivisor-types/src/lb_proxy.rs::front_spec`, `crates/orbivisor-types/src/lb_proxy.rs::front_health`, `crates/orbivisor-api/src/ovn_sync/lb.rs::desired_rows` | `crates/orbivisor-api/tests/lb_proxy.rs::makes_the_proxies_then_takes_the_vip_and_gives_it_back`, `crates/orbivisor-types/src/lb_proxy.rs::ovn_sees_the_proxies_only_once_they_serve` | 시험 |
| 서비스 중에는 한 번에 하나씩 교체한다 | `crates/orbivisor-api/src/lb_proxy.rs::outdated`, `crates/orbivisor-api/src/lb_proxy.rs::decide`, `crates/orbivisor-api/src/lb_proxy.rs::tick_once` | `crates/orbivisor-api/tests/lb_proxy.rs::replaces_outdated_proxies_one_by_one`, `crates/orbivisor-api/tests/lb_proxy.rs::replaces_a_proxy_that_stays_silent` | 시험 |
| 시작 실패가 이어지면 대기를 늘린다 | `crates/orbivisor-api/src/lb_proxy.rs::push`, `crates/orbivisor-api/src/lb_proxy.rs::fail`, `crates/orbivisor-api/src/lb_autoscale.rs::backoff` | `crates/orbivisor-api/tests/lb_proxy.rs::keeps_a_proxy_on_a_dead_node_until_the_node_is_back`, `crates/orbivisor-api/tests/lb_proxy.rs::says_why_and_cleans_up_after_the_balancer` | 시험 |
| 프록시를 끄거나 지우면 시스템이 VM을 정리한다 | `crates/orbivisor-api/src/lb_proxy.rs::retire_all`, `crates/orbivisor-api/src/lb_proxy.rs::push`, `crates/orbivisor-api/src/lb_proxy.rs::remove`, `crates/orbivisor-api/src/lb_proxy.rs::tick_once`, `crates/orbivisor-api/src/lb_autoscale.rs::stop_vm`, `crates/orbivisor-types/src/lb_proxy.rs::front_spec` | `crates/orbivisor-api/tests/lb_proxy.rs::makes_the_proxies_then_takes_the_vip_and_gives_it_back`, `crates/orbivisor-api/tests/lb_proxy.rs::says_why_and_cleans_up_after_the_balancer` | 시험 |
| 사용자는 프록시 VM을 직접 고치지 못한다 | `crates/orbivisor-api/src/lb_proxy.rs::check_route`, `crates/orbivisor-api/src/authz_routes.rs::layer`, `crates/orbivisor-api/src/vms.rs::prepare_with`, `crates/orbivisor-api/src/lb_proxy.rs::check_op` | `crates/orbivisor-api/tests/lb_proxy.rs::users_cannot_touch_the_proxies` | 시험 |
| 조회에서 보이지 않는 프록시를 가린다 | `crates/orbivisor-api/src/load_balancers.rs::hide_proxy`, `crates/orbivisor-api/src/load_balancers.rs::redact_json`, `crates/orbivisor-api/src/load_balancers.rs::lb_view` | `crates/orbivisor-api/tests/lb_proxy.rs::proxy_settings_are_checked` | 시험 |
| 노드가 설정을 만들 때 NIC와 대상의 변경을 반영한다 | `crates/orbivisord/src/lb_proxy.rs::wanted`, `crates/orbivisord/src/lb_proxy.rs::run`, `crates/orbivisor-types/src/load_balancer.rs::member_networks` | `crates/orbivisord/src/lb_proxy.rs::the_config_follows_the_balancer_and_the_network` | 시험 |
| 드라이버는 같은 요청의 응답만 모은다 | `crates/orbivisor-driver/src/lb_proxy.rs::ask`, `crates/orbivisor-driver/src/lb_proxy.rs::exchange`, `crates/orbivisor-driver/src/lb_proxy.rs::clean` | `crates/orbivisor-driver/src/lb_proxy.rs::an_answer_is_collected_until_its_end`, `crates/orbivisor-driver/src/lb_proxy.rs::a_broken_or_endless_answer_is_no_answer`, `crates/orbivisor-driver/src/lb_proxy.rs::a_refusal_carries_its_reason` | 시험 |
| 새 설정을 거절해도 실행 중인 이전 판을 구별한다 | `crates/orbivisord/src/lb_proxy.rs::sync`, `crates/orbivisord/src/lb_proxy.rs::report`, `crates/orbivisord/src/lb_proxy.rs::tell`, `crates/orbivisord/src/lb_proxy.rs::run` | `crates/orbivisord/src/lb_proxy.rs::a_proxy_that_refused_a_change_is_still_ready` | 시험 |
| 게스트는 새 설정을 검사한 뒤 다시 읽는다 | `crates/orbivisor-restore/src/agent/proxy.rs::apply`, `crates/orbivisor-restore/src/agent/proxy.rs::global_config`, `crates/orbivisor-restore/src/agent/proxy.rs::tend`, `crates/orbivisor-restore/src/agent/proxy.rs::handle` | — | 코드 |
| 선언에서 프록시 폴더를 경로로 적는다 | `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::to_manifest`, `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::keep_server_fields`, `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::proxy_folder` | `crates/orbivisor-api/tests/lb_proxy.rs::manifests_name_the_proxy_folder` | 시험 |
| CLI는 지정한 프록시 칸과 HTTP 규칙만 고친다 | `crates/orbivisorctl/src/lb.rs::lb`, `crates/orbivisorctl/src/lb.rs::patch_lb` | `crates/orbivisorctl/src/lb.rs::proxy_and_rules_keep_the_rest_of_the_spec` | 시험 |
| 웹은 노드 지원과 규칙 입력을 확인한다 | `web/src/lb/proxy/proxy.ts::proxySupport`, `web/src/lb/proxy/proxy.ts::checkProxy`, `web/src/lb/create/LbCreate.tsx::ProxyPicker`, `web/src/lb/create/LbCreate.tsx::lbRequest`, `web/src/lb/lb.ts::checkListeners` | `web/src/lb/LoadBalancersPage.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 시작 예약과 실행 중인 업그레이드를 구분했다. 예약만 있을 때의 동시 동작은 코드 대조다.

- **배포 검토** — 모의 패키지를 쓴 이미지 시험에서 해시와 파일 구성·빠진 라이브러리 오류를 확인했다. 주소와 메시지 구성은 단위 시험으로 확인했다. Linux에서 경로를 만들거나 이웃에게 실제로 알리는 동작과 알림 실패 뒤 응답은 코드로 대조했다.

- **계보** — `docs/superpowers/specs/2026-12-27-plan178-lb-modes-design.md` §7과 `docs/guide/network.md` ‘프록시로 나누기’를 대조했다. 계획 67의 OVN 앞단과 156의 자동 확장 멤버 사이에 178-2가 HAProxy VM을 둔다.
- **문서와 코드의 차이** — `D-1415`에서 안내서 끝의 L7 미제공 설명과 달리 HTTP 규칙을 받는다. `D-1416`에서 서로 다른 노드 배치는 선호 규칙이라 후보가 한 대면 겹쳐 놓는다.
- **시험이 없는 시나리오** — 변경 때의 준비 검사 생략, 울타리 토큰과 폴더 종류, 거절의 HTTP 상태 전부, 호스트·경로의 모든 길이 경계, 실제 요청 규칙 선택과 헤더 전달, VM의 할당량·레이블과 부팅 시 가속 검사, 300초 경계와 정리 대기·오래된 목록 한도, 폴더·네트워크 변경, 503 재시도, watch·보고 시간·거절 대기, 총 수신 바이트 한도, CLI의 프록시 해제·규칙 삭제·경로 끄기는 코드로 보았다. `crates/orbivisor-driver/tests/lb_proxy.rs::a_proxy_boots_and_follows_its_config`는 `restore-it`과 이미지 경로가 필요하며 경로가 없으면 돌아간다.
- **다루지 않는 것** — VIP와 외부 주소, 멤버 권한·경고는 `load-balancers`, 원본과 복제는 `lb-autoscale`, TLS 종료와 인증서는 `lb-tls`, 대상별 건강·통신량·5xx는 `lb-proxy-metrics`, 일반 배치 규칙과 할당량은 `placement-rules`·`folder-quotas`가 다룬다.
- **남은 의문** — `U-167`은 KVM에서의 메모리와 처리량이다. 설계 §5·§7.9의 수치는 TCG 두 노드에서 잰 값이다. §7.9의 응답 없이 사라진 프록시 쪽 연결 기록과 클라이언트 출발 포트 재사용 문제는 이번 검토에서 다시 재현하지 않았다.
