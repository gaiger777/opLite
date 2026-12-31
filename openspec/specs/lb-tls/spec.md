# lb-tls

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 network · 계보 계획 73·172·178-3·195 · 안내서 `docs/guide/network.md#https`

## Purpose

네트워크 관리자는 회사에서 받은 인증서를 올리거나 ACME 공유 인증서를 골라 부하 분산기의 프록시에서 TLS를 푼다. 어떤 인증서를 열었는지 살피고 만료 전에 사슬과 키를 함께 바꾼다.

## Requirements

### Requirement: 인증서를 새로 올리거나 TLS 리스너를 쓰려면 모든 노드의 지원이 필요하다

API는 `POST /tls-certificates`와 부하 분산기의 만들기·일반 변경 검사에서 TLS 또는 HTTPS 전환을 쓰는 설정에 기능 `lb-tls`를 요구해야 한다(SHALL).

#### Scenario: 인증서를 올릴 때 한 노드가 뒤처짐

- **WHEN** 모든 권한을 갖고 지원을 알리지 않은 노드가 있는 동안 올리면
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 남은 TLS 설정

- **WHEN** 기능이 빠진 채로 `tls` 리스너를 그대로 두고 부하 분산기의 설명을 바꾸면
- **THEN** 일반 검사에서 409 `cluster_upgrading`이다

### Requirement: 올린 인증서는 네트워크 폴더에 속한다

API는 `tls-certificate`의 쓰기에는 만드는 위치나 기존 객체의 `network.config`를 요구하고 조회에서는 읽을 수 있는 인증서만 보여야 한다(SHALL).

#### Scenario: 올리기

- **WHEN** 네트워크 폴더에 권한이 있고 저장된 수가 999일 때 정상적인 사슬과 키로 만들면
- **THEN** 201과 새 인증서의 보기, 요청의 레이블을 돌려준다

#### Scenario: 개수 한도

- **WHEN** 만들기 검사 때 모든 폴더를 합쳐 1,000개가 있으면
- **THEN** 409 `too_many_tls_certificates`다

#### Scenario: 읽기

- **WHEN** 읽을 수 있는 이름이 b와 a일 때 `GET /tls-certificates`를 부르면
- **THEN** `revision`과 a, b 순서의 `items`가 나온다
- **AND** `GET /tls-certificates/{key}`는 이름이나 id로 한 건을 준다

### Requirement: 사슬에는 인증서만 남긴다

API는 원문 크기를 제한하고 `chain_pem`에서 추린 각 인증서와 첫 인증서의 이름을 검사해야 한다(SHALL).

#### Scenario: 설명과 키를 함께 붙임

- **WHEN** 정상 인증서 앞뒤에 설명과 개인 키를 붙여 올리면
- **THEN** `chain_pem`에는 인증서 PEM만 남는다

#### Scenario: 읽지 못하는 중간 인증서

- **WHEN** 첫 인증서는 정상이지만 뒤에 인증서로 해석할 수 없는 DER 블록이 있으면
- **THEN** 400 `invalid_tls_certificate`다

#### Scenario: 이름

- **WHEN** 첫 인증서에서 읽은 이름에 줄바꿈이 있거나 한 이름이 253바이트를 넘으면
- **THEN** 400 `invalid_tls_certificate`다

#### Scenario: 크기

- **WHEN** 사슬이 65,537바이트이거나 키가 16,385바이트이면
- **THEN** 정리하기 전에 400 `invalid_tls_certificate`다

### Requirement: 첫 인증서와 맞는 키로 기한 안에 올린다

API는 암호가 걸린 키, 첫 인증서와 맞지 않는 키, 끝나는 시각이 현재 초 이하인 인증서를 거절해야 한다(SHALL).

#### Scenario: 다른 키

- **WHEN** 바꿀 때 다른 인증서의 키를 주거나 키 원문에 `ENCRYPTED`가 있으면
- **THEN** 400 `invalid_tls_certificate`다

#### Scenario: 기한 지남

- **WHEN** 첫 인증서의 `not_after`가 어제이면
- **THEN** 400 `invalid_tls_certificate`다

#### Scenario: 앞뒤 공백

- **WHEN** 유효한 키 앞뒤에 빈 줄을 더하면
- **THEN** 양끝 공백을 덜고 줄바꿈 하나를 뒤에 붙여 저장한다

### Requirement: 올린 키를 보기와 변경 통지에서 뺀다

API는 인증서의 보기·감사 설명·watch 통지에서 개인 키를 빼야 한다(SHALL).

#### Scenario: 올린 직후 조회

- **WHEN** 이름이 하나인 인증서를 만들고 목록·상세·이력과 감사 기록을 읽으면
- **THEN** 개인 키 PEM은 나오지 않는다
- **AND** 보기에는 `names`, `not_before`, `not_after`가 있고 `spec.key_pem`은 없다

#### Scenario: 변경 통지

- **WHEN** watch에서 `tls-certificate` 변경을 보내면
- **THEN** 통지의 스펙에서도 `key_pem`을 지운다

#### Scenario: 감사 설명

- **WHEN** `web`의 사슬과 키를 바꾸면
- **THEN** `tls-certificate update web` 뒤에 인증서 이름들과 끝나는 때가 온다

### Requirement: 갱신은 같은 id에서 두 칸을 함께 바꾼다

API는 `PATCH /tls-certificates/{key}`에서 사슬과 키를 함께 받고 판이 맞으면 폴더·레이블·id를 지킨 채 교체해야 한다(SHALL).

#### Scenario: 이름이 늘어남

- **WHEN** 두 이름을 담은 새 사슬과 맞는 키를 함께 주면
- **THEN** 200과 기존 id, 새 `names` 두 개를 돌려준다

#### Scenario: S3가 같은 인증서를 쓴다

- **GIVEN** S3의 호스트가 `s3.example.com`이고 이 인증서를 참조한다
- **WHEN** 관리 권한이 있는 사용자가 사슬과 키를 교체한다
- **THEN** 사슬과 키가 유효해도 새 이름이 S3 호스트를 증명하지 못하거나 관리 API나 노드 이름까지 증명하면 `If-Match` 확인 전 400 `invalid_s3`로 거절한다
- **AND** 이름 대조는 대소문자를 구분하지 않는다. `*.example.com`은 `s3.example.com`을 증명하며 `a.s3.example.com`은 증명하지 못한다

#### Scenario: 비교할 판

- **WHEN** `If-Match`를 빼고 바꾸면
- **THEN** 처리기가 읽은 `revision`으로 쓰기를 시도한다
- **AND** 그 뒤 다른 쓰기가 앞서면 `revision_mismatch`로 막힌다

### Requirement: 부하 분산기가 가리키는 인증서는 지우지 않는다

API는 인증서를 지우기 전 S3 게이트웨이와 리스너의 참조를 확인하고 쓰는 곳이 하나라도 있으면 409 `certificate_in_use`로 거절해야 한다(SHALL).

#### Scenario: 올린 인증서

- **WHEN** `front`에 붙은 것을 `DELETE /tls-certificates/{key}`로 지우면
- **THEN** 409가 나고 읽을 수 있는 `front`가 설명에 나온다
- **AND** 모든 사용처가 보이지 않으면 이름을 쓰지 않는다

#### Scenario: 공유 인증서

- **WHEN** 붙은 ACME 인증서를 지우면
- **THEN** 같은 409를 준다

#### Scenario: S3 참조가 남았다

- **WHEN** S3와 부하 분산기 양쪽이 참조하는 올린 인증서를 지운다
- **THEN** 409 `certificate_in_use`이며 먼저 확인한 S3 게이트웨이를 사용처로 알린다. 부하 분산기에서만 떼어도 같은 결과다

#### Scenario: 마지막 참조를 뺌

- **WHEN** S3에서 쓰지 않는 인증서의 마지막 사용처인 부하 분산기를 지우고 올린 인증서의 삭제를 다시 요청하면
- **THEN** 성공 시 204이고 남은 권한을 정리한다

### Requirement: 한 리스너에는 같은 인증서를 두 번 넣지 않는다

부하 분산기 API는 프록시의 TCP 리스너마다 `tls.certificates`에 서로 다른 출처·id 쌍을 1개에서 16개까지 받아야 한다(SHALL).

#### Scenario: 잘못된 개수

- **WHEN** 빈 목록이나 17개를 주거나 같은 `acme` id를 두 번 주면
- **THEN** `invalid_load_balancer`로 거절한다

#### Scenario: HTTP 없이 쓰기

- **WHEN** 프록시가 있는 `tcp/443`에 `http` 없이 `tls`만 주면
- **THEN** 검사를 통과할 수 있다
- **AND** 프록시가 없으면 `NeedsProxy`다

### Requirement: 새로 붙는 인증서의 권한만 검사한다

API는 부하 분산기 전체에서 새로 붙이는 `uploaded` 참조에는 인증서의 `network.config`와 토큰 울타리를, `acme`에는 루트 `cluster.admin`과 `install = load_balancer`를 요구해야 한다(SHALL).

#### Scenario: 보이지 않는 인증서

- **WHEN** 읽을 수 없는 올린 인증서를 추가하면
- **THEN** 400 `invalid_load_balancer`이고 실제 이름 없이 id로 못 찾았다고 한다

#### Scenario: 울타리

- **WHEN** 레이블 울타리 밖의 올린 인증서를 추가하면
- **THEN** 403 `fence_violation`이다

#### Scenario: 관리 화면의 인증서

- **WHEN** 관리자가 `install`이 `load_balancer`가 아닌 ACME 인증서를 붙이면
- **THEN** 400 `invalid_load_balancer`다

#### Scenario: 순서 변경

- **WHEN** 루트 관리 권한이 없는 사용자가 이미 붙은 ACME 인증서를 첫째로 옮기면
- **THEN** 해당 인증서에 대한 추가 권한 검사는 없다
- **AND** 새 ACME 인증서라면 403이다

### Requirement: HTTP-01은 계정 하나와 80번을 쓴다

API는 HTTP-01로 발급할 인증서가 붙으면 한 부하 분산기에서 그 계정을 하나로 제한하고 TLS 없는 HTTP 80번 리스너를 요구해야 한다(SHALL).

#### Scenario: 80번을 8080번으로 바꿈

- **WHEN** HTTP-01 인증서가 남은 채로 80번을 바꾸면
- **THEN** 400 `invalid_load_balancer`에 `port 80`이 나온다

#### Scenario: 둘째 계정

- **WHEN** 80번이 있어도 계정이 다른 HTTP-01 두 개를 붙이면
- **THEN** 같은 계정을 쓰라는 오류를 준다
- **AND** 둘째가 DNS-01이면 계정이 달라도 이 검사를 지난다

#### Scenario: 발급 조건 변경

- **WHEN** ACME 인증서를 바꿔 여러 사용처 중 한 곳에서 두 계정이 되면
- **THEN** 인증서 변경 검사에서도 400으로 막는다

### Requirement: HTTPS 전환은 멤버가 없는 리스너에서 한다

API는 `http.redirect_https`가 참이면 그 리스너에 `tls`·규칙·멤버가 없고 443번에 TLS 리스너가 있을 때만 허용해야 한다(SHALL).

#### Scenario: 도착 포트가 다름

- **WHEN** TLS 리스너가 8443에만 있으면
- **THEN** 전환 설정은 `Redirect`로 거절된다

#### Scenario: 전환 전용

- **WHEN** 443에 TLS가 있고 80에 전환만 넣으면
- **THEN** 프록시 설정에 `redirect scheme https code 308`이 들어간다
- **AND** 80에 멤버나 규칙도 넣으면 검사를 통과하지 못한다

### Requirement: 80번에서 도전에 먼저 답한다

데몬은 HTTP-01 계정 키의 지문을 구하면 프록시의 HTTP 80번에서 도전에 답하는 설정을 HTTPS 전환과 규칙보다 앞에 두어야 한다(SHALL).

#### Scenario: 발급 전

- **WHEN** 계정 지문이 있고 인증서를 기다리는 동안 80번에 HTTPS 전환도 있으면
- **THEN** `/.well-known/acme-challenge/` 뒤의 영숫자·밑줄·붙임표 1자에서 128자에 대해 토큰과 지문을 점으로 이어 200으로 답하도록 쓴다
- **AND** 308 전환은 뒤에 온다

### Requirement: 프록시 설정에는 쓸 수 있는 인증서를 순서대로 넣는다

데몬은 파일이 준비된 참조만 선언 순서대로 `crt`에 넣고 한 개도 없으면 해당 TLS 리스너를 열지 않아야 한다(SHALL).

#### Scenario: 모두 대기

- **WHEN** 첫 발급 전이고 80번에서 도전에 답할 수 있으면
- **THEN** `frontend tcp-80`만 쓰고 `frontend tcp-443`은 뺀다

#### Scenario: 둘째만 준비

- **WHEN** 첫째 ACME가 아직 없고 둘째가 올린 인증서이면
- **THEN** 둘째만 `crt`에 넣는다
- **AND** 발급 뒤에는 첫째와 둘째를 순서대로 넣는다

#### Scenario: 프록시 전환 전

- **WHEN** TLS가 있는 443번에서 프록시의 `serving`이 거짓이면
- **THEN** OVN에 보일 멤버가 0개라 대상의 평문 포트로 바로 가지 않는다

### Requirement: 최저 TLS 버전과 HTTP 여부를 설정에 반영한다

데몬은 `min_version`의 기본값 1.2 또는 명시한 1.3을 적용하고 세션 티켓을 끄며 HTTP일 때만 `alpn h2,http/1.1`을 붙여야 한다(SHALL).

#### Scenario: HTTP 기본값

- **WHEN** 버전을 빼고 HTTP로 읽으면
- **THEN** `ssl-min-ver TLSv1.2`, `ciphers ECDHE+AESGCM:ECDHE+CHACHA20`, `no-tls-tickets`와 ALPN이 들어간다

#### Scenario: TCP 전용

- **WHEN** `1.3`을 주고 HTTP를 빼면
- **THEN** `ssl-min-ver TLSv1.3 no-tls-tickets`가 들어가고 ALPN은 빠진다

### Requirement: 발급을 기다릴 때와 키를 열지 못할 때를 구별한다

데몬은 아직 발급되지 않은 인증서는 건너뛰고 이미 있는 인증서의 키가 비어 있으면 그 프록시에 새 설정을 보내지 않아야 한다(SHALL).

#### Scenario: 공유 키가 비어 있음

- **WHEN** `status.shared`가 있지만 공유 키를 꺼낼 수 없으면
- **THEN** 설정 전체를 만들지 않아 기존 설정이 유지된다

#### Scenario: 올린 인증서

- **WHEN** `chain_pem`과 `key_pem`을 읽을 수 있으면
- **THEN** 사슬 뒤에 줄바꿈과 키를 붙여 한 파일 분량으로 만든다
- **AND** 키가 비었으면 새 설정을 만들지 않는다

### Requirement: 인증서 파일을 설정보다 먼저 건넨다

데몬은 사슬과 키를 합친 내용의 해시를 파일 이름으로 써서 `Apply` 전에 프록시에 보내야 한다(SHALL).

#### Scenario: 인증서 교체

- **WHEN** 리스너가 참조한 인증서의 id는 같고 사슬이 바뀌어 데몬이 새 설정을 전송할 때
- **THEN** 새 파일 이름이 설정에 들어가 판이 바뀌고 `Certificate`가 `Apply`보다 먼저 간다

#### Scenario: 게스트에서 파일 관리

- **WHEN** 프록시 에이전트가 새 파일을 받으면
- **THEN** `/run/proxy/certs` 아래에 권한 `0600`으로 만든다
- **AND** 파일당 128 KiB를 넘거나 새 파일을 추가할 때 이미 512개이면 거절한다

#### Scenario: 다시 읽기

- **WHEN** 네트워크 설정과 HAProxy 적용을 시도한 뒤에는
- **THEN** 남은 설정에서 가리키지 않는 인증서 파일을 지우려 한다

### Requirement: 리스너별 인증서 상태에서 읽지 못하는 이름을 숨긴다

API는 부하 분산기의 `certificates`에 리스너·참조·상태와 아는 만료 시각을 싣고 읽을 수 있는 인증서에만 객체 이름을 붙여야 한다(SHALL).

#### Scenario: 아직 받지 못한 ACME 인증서

- **WHEN** ACME 읽기 권한 없이 붙은 인증서를 보면
- **THEN** `state`는 `waiting`이고 `name`이 없다
- **AND** 공유 인증서가 생기면 `ready`와 `not_after`가 나온다

#### Scenario: 올린 인증서

- **WHEN** 읽을 수 있는 `web`을 443번에 붙이고 `live=false`로 보면
- **THEN** `listener`가 `tcp/443`, `name`은 `web`, `state`는 `ready`다

#### Scenario: 참조만 남음

- **WHEN** 가리키는 객체가 사라졌으면
- **THEN** `missing`이고 `not_after`가 없다

### Requirement: 만료 경보는 기한 안의 인증서를 부하 분산기마다 모은다

경보 평가기는 `sdn_lb_certificate_expiring`에서 인증서가 붙은 부하 분산기마다 기한이 지났거나 남은 온전한 날 수가 `days`보다 작은 인증서를 모아 한 건으로 판단해야 한다(SHALL).

#### Scenario: 14일 경계

- **WHEN** `days = 14`이고 어제 끝난 인증서와 13일, 14일이 남은 인증서가 붙었으면
- **THEN** 조건은 참이고 문구에는 앞의 둘만 들어간다

#### Scenario: 기한을 아직 모름

- **WHEN** 14일이 남은 것과 아직 받지 않은 것만 붙었으면
- **THEN** 거짓이다
- **AND** TLS가 없는 부하 분산기는 평가 대상이 아니다

#### Scenario: 여러 이름

- **WHEN** 한 인증서가 이름을 둘 담고 두 리스너가 함께 쓰면
- **THEN** 만료 자료에는 그 참조에 대해 첫 이름 한 건만 넣는다

### Requirement: 선언에서 인증서의 이름과 비밀 참조를 보존한다

선언형 API는 `TlsCertificate`와 사용하는 `LoadBalancer`를 함께 적용하고 다시 내보낼 때 개인 키를 숨긴 채 읽을 수 있는 참조는 이름으로 나타내야 한다(SHALL).

#### Scenario: 정규화와 재적용

- **WHEN** 같은 묶음에서 `uploaded`에 `web`을 쓰고 사슬에 설명과 키도 섞어 적용하면
- **THEN** 저장한 리스너는 인증서 id를 갖고 내보낸 문서는 `web`을 쓴다
- **AND** 적용 묶음과 Task에 개인 키가 없으며 내보낸 두 문서를 다시 미리 보면 `unchanged`가 2다

#### Scenario: 이름이 안 보이는 참조

- **WHEN** ACME를 볼 수 없는 사람이 부하 분산기 하나를 내보내면
- **THEN** 그 `acme` 값은 id다
- **AND** 그대로 미리 보면 `unchanged`가 1이다

### Requirement: CLI로 인증서를 올리고 교체한다

CLI는 `cert uploaded`에서 사슬과 키 파일을 함께 읽어 올리거나 교체하고 목록과 삭제도 제공해야 한다(SHALL).

#### Scenario: 처음 올림

- **WHEN** `cert uploaded add`에 `--chain`, `--key`, `--folder`를 주면
- **THEN** 파일을 읽고 네트워크 폴더를 id로 풀어 `spec`에 넣는다

#### Scenario: 교체와 관리

- **WHEN** `cert uploaded replace`로 바꾸면
- **THEN** 두 PEM만 PATCH 본문에 싣는다
- **AND** `cert uploaded list` 일반 표에는 이름·도메인·만료가 나오고 `cert uploaded delete`는 이름 또는 id로 지운다

### Requirement: CLI에서 인증서와 최저 버전을 따로 바꾼다

CLI는 `lb tls`로 선택한 리스너의 TLS나 HTTPS 전환 설정을 고칠 때 요청하지 않은 칸을 유지해야 한다(SHALL).

#### Scenario: 두 출처

- **WHEN** `lb tls set`에 `--cert web --cert acme:pub`를 주면
- **THEN** 각각 `uploaded`와 `acme`의 id를 이 순서로 보내고 기존 버전 1.2를 유지한다

#### Scenario: 버전만

- **WHEN** 기존 TLS에 `--min-version 1.3`만 주면
- **THEN** 인증서 목록이 남는다
- **AND** 처음 켜면서 `--cert`를 빼면 CLI에서 중단한다

#### Scenario: 끄기

- **WHEN** `lb tls clear`로 끄면
- **THEN** 해당 `tls` 칸을 지운다
- **AND** `lb tls redirect`는 `http.redirect_https`를 켜고 `--off`면 그 칸만 지운다

### Requirement: 웹은 사용처를 보이고 읽은 판으로 교체한다

웹은 `/tls-certificates`에 만료와 사용처를 표시하고 교체 때 두 PEM과 읽은 판을 보내야 한다(SHALL).

#### Scenario: 목록에 항목이 없다

- **WHEN** 빈 목록 화면이 열린다
- **THEN** 제목 옆에는 `tlsCerts` 도움말이 있고 빈 목록에는 `tlsCertificate` 그림과 `tlsCerts.page` 설명이 표시된다

#### Scenario: 기한이 5일 남음

- **WHEN** `web-lb`가 쓰는 인증서의 판 번호가 3인 상태에서 교체하면
- **THEN** 목록에 남은 5일과 사용처 링크가 보이고 PATCH에 `If-Match: 3`을 보낸다

#### Scenario: 암호가 있는 개인 키

- **WHEN** 암호가 걸린 PEM을 붙여 넣고 교체를 누르면
- **THEN** 경고만 보여 주고 요청은 0건이다

#### Scenario: 리스너에서 선택

- **WHEN** 기존 인증서의 사용 권한이 없으면
- **THEN** 새 후보가 아니어도 이미 붙은 참조는 선택 목록에 남는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 인증서를 새로 올리거나 TLS 리스너를 쓰려면 모든 노드의 지원이 필요하다 | `crates/orbivisor-api/src/tls_certificates.rs::create_tls_certificate`, `crates/orbivisor-api/src/load_balancers/tls.rs::check`, `crates/orbivisor-api/src/load_balancers.rs::patch_load_balancer` | `crates/orbivisor-api/tests/lb_tls.rs::uploaded_certificates_are_redacted_renewed_and_kept_while_used` | 시험 |
| 올린 인증서는 네트워크 폴더에 속한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-api/src/tls_certificates.rs::create_tls_certificate`, `crates/orbivisor-api/src/tls_certificates.rs::list_tls_certificates`, `crates/orbivisor-api/src/tls_certificates.rs::get_tls_certificate`, `crates/orbivisor-types/src/tls_certificate.rs::MAX_TLS_CERTIFICATES` | — | 코드 |
| 사슬에는 인증서만 남긴다 | `crates/orbivisor-api/src/tls_certificates.rs::check`, `crates/orbivisor-api/src/tls_certificates.rs::clean_chain`, `crates/orbivisor-types/src/tls_certificate.rs::MAX_CHAIN` | `crates/orbivisor-api/src/tls_certificates.rs::only_a_matching_pair_is_stored_and_the_chain_keeps_only_certificates`, `crates/orbivisor-api/tests/lb_tls.rs::uploaded_certificates_are_redacted_renewed_and_kept_while_used` | 시험 |
| 첫 인증서와 맞는 키로 기한 안에 올린다 | `crates/orbivisor-api/src/tls_certificates.rs::check` | `crates/orbivisor-api/src/tls_certificates.rs::an_expired_certificate_is_refused_and_the_view_has_no_key`, `crates/orbivisor-api/src/tls_certificates.rs::only_a_matching_pair_is_stored_and_the_chain_keeps_only_certificates` | 시험 |
| 올린 키를 보기와 변경 통지에서 뺀다 | `crates/orbivisor-api/src/tls_certificates.rs::view`, `crates/orbivisor-api/src/tls_certificates.rs::note`, `crates/orbivisor-api/src/watch.rs::redact`, `crates/orbivisor-types/src/tls_certificate.rs::redact_json` | `crates/orbivisor-api/tests/lb_tls.rs::uploaded_certificates_are_redacted_renewed_and_kept_while_used`, `crates/orbivisor-api/src/tls_certificates.rs::an_expired_certificate_is_refused_and_the_view_has_no_key` | 시험 |
| 갱신은 같은 id에서 두 칸을 함께 바꾼다 | `crates/orbivisor-api/src/tls_certificates.rs::TlsCertificatePatch`, `crates/orbivisor-api/src/tls_certificates.rs::patch_tls_certificate` `crates/orbivisor-api/src/ceph_s3.rs::check_replaced` `crates/orbivisor-api/src/ceph_s3.rs::check_cert_names` `crates/orbivisor-api/src/ceph_s3.rs::proves` | `crates/orbivisor-api/tests/lb_tls.rs::uploaded_certificates_are_redacted_renewed_and_kept_while_used` | 시험 |
| 부하 분산기가 가리키는 인증서는 지우지 않는다 | `crates/orbivisor-api/src/tls_certificates.rs::delete_tls_certificate`, `crates/orbivisor-api/src/load_balancers/tls.rs::refuse_used`, `crates/orbivisor-api/src/load_balancers/tls.rs::check_change` `crates/orbivisor-api/src/load_balancers/tls.rs::s3_uses` | `crates/orbivisor-api/tests/lb_tls.rs::uploaded_certificates_are_redacted_renewed_and_kept_while_used`, `crates/orbivisor-api/tests/lb_tls.rs::attaching_needs_the_right_on_each_new_certificate` | 시험 |
| 한 리스너에는 같은 인증서를 두 번 넣지 않는다 | `crates/orbivisor-types/src/lb_proxy.rs::validate`, `crates/orbivisor-types/src/lb_proxy.rs::LbCertRef` | `crates/orbivisor-types/src/lb_proxy.rs::tls_is_checked` | 시험 |
| 새로 붙는 인증서의 권한만 검사한다 | `crates/orbivisor-api/src/load_balancers/tls.rs::check` | `crates/orbivisor-api/tests/lb_tls.rs::attaching_needs_the_right_on_each_new_certificate` | 시험 |
| HTTP-01은 계정 하나와 80번을 쓴다 | `crates/orbivisor-api/src/load_balancers/tls.rs::http01_problem`, `crates/orbivisor-api/src/load_balancers/tls.rs::check_change` | `crates/orbivisor-api/src/load_balancers/tls.rs::http01_needs_port_80_and_one_account`, `crates/orbivisor-api/tests/lb_tls.rs::attaching_needs_the_right_on_each_new_certificate` | 시험 |
| HTTPS 전환은 멤버가 없는 리스너에서 한다 | `crates/orbivisor-types/src/lb_proxy.rs::validate`, `crates/orbivisor-types/src/lb_proxy.rs::haproxy_config` | `crates/orbivisor-types/src/lb_proxy.rs::tls_is_checked`, `crates/orbivisor-types/src/lb_proxy.rs::the_config_opens_tls_only_with_a_certificate` | 시험 |
| 80번에서 도전에 먼저 답한다 | `crates/orbivisor-types/src/lb_proxy.rs::haproxy_config`, `crates/orbivisord/src/lb_proxy.rs::Certs::of` | `crates/orbivisor-types/src/lb_proxy.rs::the_config_opens_tls_only_with_a_certificate`, `crates/orbivisord/src/lb_proxy.rs::a_missing_certificate_is_skipped_but_a_locked_key_keeps_the_old_config` | 시험 |
| 프록시 설정에는 쓸 수 있는 인증서를 순서대로 넣는다 | `crates/orbivisor-types/src/lb_proxy.rs::haproxy_config`, `crates/orbivisor-types/src/lb_proxy.rs::tls_bind`, `crates/orbivisor-types/src/lb_proxy.rs::front_spec` | `crates/orbivisor-types/src/lb_proxy.rs::the_config_opens_tls_only_with_a_certificate`, `crates/orbivisor-types/src/lb_proxy.rs::a_tls_listener_is_closed_until_the_proxies_serve` | 시험 |
| 최저 TLS 버전과 HTTP 여부를 설정에 반영한다 | `crates/orbivisor-types/src/lb_proxy.rs::tls_bind`, `crates/orbivisor-types/src/lb_proxy.rs::TlsVersion` | `crates/orbivisor-types/src/lb_proxy.rs::the_config_opens_tls_only_with_a_certificate` | 시험 |
| 발급을 기다릴 때와 키를 열지 못할 때를 구별한다 | `crates/orbivisord/src/lb_proxy.rs::Certs::of`, `crates/orbivisord/src/lb_proxy.rs::wanted`, `crates/orbivisord/src/lb_proxy.rs::run` | `crates/orbivisord/src/lb_proxy.rs::a_missing_certificate_is_skipped_but_a_locked_key_keeps_the_old_config`, `crates/orbivisord/src/lb_proxy.rs::an_uploaded_certificate_is_sent_with_its_key` | 시험 |
| 인증서 파일을 설정보다 먼저 건넨다 | `crates/orbivisord/src/lb_proxy.rs::Certs::of`, `crates/orbivisord/src/lb_proxy.rs::sync`, `crates/orbivisor-restore/src/agent/proxy.rs::store_certificate`, `crates/orbivisor-restore/src/agent/proxy.rs::handle`, `crates/orbivisor-restore/src/agent/proxy.rs::drop_certificates`, `crates/orbivisor-restore/src/proxy.rs::MAX_CERTIFICATE` | — | 코드 |
| 리스너별 인증서 상태에서 읽지 못하는 이름을 숨긴다 | `crates/orbivisor-api/src/load_balancers/tls.rs::views` | `crates/orbivisor-api/tests/lb_tls.rs::attaching_needs_the_right_on_each_new_certificate`, `crates/orbivisor-api/tests/lb_tls.rs::uploaded_certificates_are_redacted_renewed_and_kept_while_used` | 시험 |
| 만료 경보는 기한 안의 인증서를 부하 분산기마다 모은다 | `crates/orbivisor-api/src/load_balancers/tls.rs::expiries`, `crates/orbivisor-types/src/alert/sdn.rs::lb_certificate_expiring` | `crates/orbivisor-types/src/alert/sdn/tests.rs::lb_certificates_near_their_end_hold` | 시험 |
| 선언에서 인증서의 이름과 비밀 참조를 보존한다 | `crates/orbivisor-api/src/declarative/kinds/tls_certificate.rs::normalize`, `crates/orbivisor-api/src/declarative/kinds/tls_certificate.rs::keep_server_fields`, `crates/orbivisor-api/src/declarative/kinds/tls_certificate.rs::redact_declared`, `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::certificates`, `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::to_manifest` | `crates/orbivisor-api/tests/lb_tls.rs::manifests_name_the_certificates_and_keep_the_key`, `crates/orbivisor-api/tests/lb_tls.rs::attaching_needs_the_right_on_each_new_certificate` | 시험 |
| CLI로 인증서를 올리고 교체한다 | `crates/orbivisorctl/src/cert.rs::uploaded`, `crates/orbivisorctl/src/cert.rs::PairArgs::body` | — | 코드 |
| CLI에서 인증서와 최저 버전을 따로 바꾼다 | `crates/orbivisorctl/src/lb.rs::lb`, `crates/orbivisorctl/src/lb.rs::patch_lb` | `crates/orbivisorctl/src/lb.rs::tls_sends_certificate_ids_and_keeps_the_rest` | 시험 |
| 웹은 사용처를 보이고 읽은 판으로 교체한다 | `web/src/lb/tls/TlsCertificatesPage.tsx::TlsCertificatesPage`, `web/src/lb/tls/TlsCertificatesPage.tsx::CertSheet`, `web/src/lb/tls/api.ts::certChoices` `web/src/help/diagramIds.ts` `web/src/help/diagrams/index.tsx` | `web/src/lb/tls/TlsCertificatesPage.test.tsx` | 시험 |

## 확인 메모

- **계보** — 계획 195의 S3 참조를 삭제와 갱신 때도 확인한다. 올린 인증서가 두 서비스에 함께 붙은 경우는 코드로 확인했다. ACME의 설치 대상과 변경 조건은 `acme-certificates`, 게이트웨이의 참조 지정은 `s3-gateway`에서 다룬다.
- **계보** — `docs/superpowers/specs/2026-12-27-plan178-lb-modes-design.md` §8은 계획 73의 ACME 공유 인증서와 계획 172의 비밀값 보관을 프록시와 잇고, 올린 인증서와 HTTPS 전환을 더했다. `docs/guide/network.md` ‘HTTPS’와 대조했다.
- **문서와 코드의 차이** — `D-1415`의 L7 미제공 설명과 달리 TLS를 푼다. `D-1417`에서 안내서는 만료 14일 전부터라고 하나 `days = 14`인 조건은 정확히 14일이면 거짓이다. `D-1418`에서 설계 §8.4의 `waiting for certificate …` 대신 조회의 `certificates[].state`가 `waiting`이다.
- **시험이 없는 시나리오** — TLS가 남은 부하 분산기의 기능 재검사, 이름 253바이트와 키 16 KiB 경계, 암호 표지와 정확한 만료 초, watch·감사 설명의 세부 칸, 갱신 판 충돌, 보이지 않는 사용처와 삭제 뒤 권한 정리, ACME 쪽에서 계정을 바꾸는 경로, 사라진 인증서, 만료 자료 중복 제거, CLI 최초 인증서 누락·전환 켜기, 웹의 기존 참조 후보는 코드로 보았다. 자료형 시험은 설정 문자열·거절 사유를 확인한다. 실제 HTTP 응답·TLS 협상과 API 상태 전체를 단언하지 않는다.
- **다루지 않는 것** — 발급·갱신과 ACME 계정은 `acme-certificates`, 키의 저장 방식은 `stored-secrets`, 프록시 VM과 설정을 다시 읽는 절차는 `lb-proxy`, 실패한 TLS 연결 지표는 `lb-proxy-metrics`, 권하는 경보 규칙은 `alert-defaults`, 선언의 공통 처리와 내보내기는 `declarative-apply`·`manifest-export`가 다룬다.
- **남은 의문** — 설계 §7.9는 TCG 두 노드에서 인증서 교체와 ACME 갱신 결과를 적었다. 이번 검토에서는 실제 발급이나 프록시의 연결 유지를 다시 시험하지 않았다.

- **시험이 없는 시나리오** — 빈 목록의 그림·도움말 연결은 웹 구현에서 확인했다.
