# acme-certificates

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 automation · 계보 계획 73, 178, 197, 195, 201 · 안내서 `docs/guide/cluster.md#api-인증서acme`

## Purpose

ACME 인증서는 공개 API·웹 리스너, 부하 분산기, S3 게이트웨이가 쓸 인증서를 Let's Encrypt 같은 공인 CA나 사내 ACME 서버에서 받고 갱신한다. 운영자가 계정·DNS 공급자·인증서를
등록하면 리더가 받을 때를 정하고, 고른 노드가 소유 확인(HTTP-01·DNS-01)을 거쳐 주문하며, 노드는 받은 인증서를 다시 시작하지 않고 끼운다. 만료와 이어진
실패는 경보 조건 둘로 알린다.

## Requirements

### Requirement: ACME를 모르는 노드가 있으면 만들거나 바꾸지 않는다

API는 기능 `acme`를 알리지 않은 노드가 하나라도 있으면 계정·DNS 공급자·인증서의 만들기와 바꾸기, 계정 확인, 지금 갱신, 설정 `acme` 바꾸기,
조건이 `certificate_expiring`·`certificate_renew_failed`인 경보 규칙의 만들기와 바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있을 때 인증서 만들기

- **GIVEN** `acme`를 알리지 않은 노드가 하나 있다
- **WHEN** 관리자가 `POST /certificates`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 옛 노드가 있을 때 설정 바꾸기

- **GIVEN** 같은 상태다
- **WHEN** `PATCH /settings`에 `{"acme": {"renew_jitter": false}}`를 보낸다
- **THEN** 409다

#### Scenario: 옛 노드가 있을 때 인증서 경보 규칙

- **GIVEN** 같은 상태다
- **WHEN** 조건이 `certificate_expiring`이나 `certificate_renew_failed`인 경보 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 옛 노드가 있을 때의 리더

- **GIVEN** 같은 상태이고 갱신할 때가 된 인증서가 있다
- **WHEN** 리더의 60초 틱이 돈다
- **THEN** 주문 Task를 만들지 않는다

### Requirement: 읽기는 cluster.read, 쓰기는 cluster.admin이다

API는 `/acme-accounts`·`/acme-dns`·`/certificates`의 읽기에 루트의 `cluster.read`를, 만들기·바꾸기·지우기·계정 확인·지금 갱신에 루트의 `cluster.admin`을
요구해야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **GIVEN** 역할이 `viewer`인 사용자가 있다
- **WHEN** `GET /acme-dns`와 `POST /acme-dns`를 차례로 부른다
- **THEN** 앞은 200이고 뒤는 403이다

#### Scenario: 목록의 꼴

- **WHEN** `GET /acme-accounts`나 `GET /certificates`를 부른다
- **THEN** 200이고 본문은 `revision`과 `items`다

### Requirement: 저장한 비밀은 다시 보이지 않는다

API는 계정 키(`spec.key`), EAB의 `hmac_key`, DNS 공급자의 `api_token`·`secret_access_key`·`secret`·`api_key`, 공유 인증서의 키(`status.shared_key`)를
응답과 watch 이벤트에서 빼야 한다(SHALL).

#### Scenario: 계정과 DNS 공급자 보기

- **WHEN** `GET /acme-accounts/{key}`와 `GET /acme-dns/{key}`를 부른다
- **THEN** 계정의 `spec`에 `key`가 없고, DNS 공급자의 `provider`에 비밀 칸 넷이 없다
- **AND** `kind`와 비밀이 아닌 칸(`zone_id`·`access_key_id`·`server`·`key_name`·`url`·`path` 등)은 그대로 보인다

#### Scenario: EAB로 묶은 계정

- **WHEN** EAB를 준 계정 만들기가 201로 끝난다
- **THEN** 응답의 `spec.eab`에는 `kid`만 있다

#### Scenario: 공유 인증서

- **GIVEN** 공유 인증서를 받아 키가 status에 있다
- **WHEN** `cluster.read`만 가진 사용자가 `GET /certificates`와 `GET /certificates/{key}`를 부른다
- **THEN** `status.shared`의 일련번호·사슬은 보이고 `shared_key`는 없다

#### Scenario: watch로 받는 이벤트

- **WHEN** 종류 `acme-account`·`acme-dns`·`certificate`의 이벤트가 나간다
- **THEN** API 응답과 같은 칸이 빠진다

### Requirement: 계정을 만들면 서버가 만든 키로 CA에 등록한다

API는 `POST /acme-accounts`를 받으면 계정 키(ES256)를 스스로 만들어 디렉터리의 CA에 등록하고, 등록이 끝났을 때만 계정을 저장해 201로 답해야 한다(SHALL).

#### Scenario: 등록에 성공한다

- **WHEN** `directory`, `email`, `agree_tos: true`를 준다
- **THEN** 201이고 `status.url`에 CA의 계정 URL, `registered_at`, `terms`, `profiles`(디렉터리가 알린 프로필 이름)가 있다
- **AND** 감사 설명은 `acme-account create le (letsencrypt, tos agreed)` 꼴이다(EAB를 주면 `, eab`가 붙는다)

#### Scenario: 디렉터리의 꼴

- **WHEN** `directory`가 별명 `letsencrypt`·`letsencrypt-staging`·`zerossl`·`google`도 `https://` URL도 아니다(예 `http://ca/directory`)
- **THEN** CA에 묻지 않고 400 `invalid_acme`다
- **AND** `agree_tos`가 거짓이거나 `eab`의 `kid`·`hmac_key`가 비어도 같다

#### Scenario: CA가 외부 계정 묶기를 요구한다

- **GIVEN** 디렉터리가 EAB를 요구한다
- **WHEN** `eab` 없이 만든다
- **THEN** 400 `acme_rejected`이고 계정은 저장되지 않는다
- **AND** 맞는 `eab`를 주면 201이다

#### Scenario: CA가 답하지 않거나 막는다

- **WHEN** CA에 닿지 않거나 CA가 5xx로 답한다
- **THEN** 502 `acme_unreachable`이다
- **AND** CA가 속도 한도로 거절하면 429 `acme_rate_limited`다

#### Scenario: 사내 CA의 루트

- **WHEN** `ca_bundle`에 PEM 루트를 준다
- **THEN** 그 계정의 ACME 요청은 그 루트만 믿는다

### Requirement: 계정은 연락처와 루트만 바꾸고 그때 CA에 다시 확인한다

API는 `PATCH /acme-accounts/{key}`에서 `email`과 `ca_bundle`만 받아 CA 등록을 다시 해 본 뒤 저장하고, `POST /acme-accounts/{key}/actions/check`에서는
같은 등록을 다시 해 결과를 status에 적어야 한다(SHALL).

#### Scenario: 다시 확인한다

- **GIVEN** 등록된 계정 `le`가 있다
- **WHEN** `POST /acme-accounts/le/actions/check`를 부른다
- **THEN** 200이고 `status.url`은 처음과 같은 계정이다

#### Scenario: 확인이 실패한다

- **WHEN** 확인하는데 CA에 닿지 않는다
- **THEN** `status.error`에 까닭을 적고 나머지 status는 그대로 둔 채 502 `acme_unreachable`이다

#### Scenario: 디렉터리를 바꾼다

- **WHEN** `PATCH`에 `directory`나 `eab`를 준다
- **THEN** 400이다(새 계정을 만들어야 한다)

#### Scenario: 바꾸기가 CA에서 막힌다

- **WHEN** `email`을 바꾸는데 CA가 거절한다
- **THEN** 400 `acme_rejected`이고 저장된 계정은 바뀌지 않는다

### Requirement: 쓰는 인증서가 있는 계정과 공급자는 지우지 않는다

API는 인증서가 이름으로 가리키는 계정의 `DELETE /acme-accounts/{key}`를 409 `account_in_use`로, DNS 공급자의 `DELETE /acme-dns/{key}`를 409 `dns_in_use`로
거절해야 한다(SHALL).

#### Scenario: 쓰는 계정과 공급자

- **GIVEN** 인증서 `a`가 계정 `le`를, 인증서 `vip`이 공급자 `cf`를 쓴다
- **WHEN** 관리자가 `le`와 `cf`를 지운다
- **THEN** 409 `account_in_use`와 409 `dns_in_use`이고 메시지에 쓰는 인증서의 이름이 있다

#### Scenario: 쓰지 않는 계정

- **WHEN** 가리키는 인증서가 없는 계정을 지운다
- **THEN** 204이고, CA 쪽 계정은 그대로 둔다

#### Scenario: 인증서를 지운다

- **WHEN** `DELETE /certificates/{key}`로 인증서를 지운다
- **THEN** 204이고 가리키던 계정과 공급자는 남으며, CA에 폐기를 요청하지 않는다

### Requirement: DNS 공급자는 다섯 갈래이고 저장하기 전에 꼴을 검사한다

API는 `POST /acme-dns`와 `PATCH /acme-dns/{key}`에서 공급자 `cloudflare`·`route53`·`rfc2136`·`power_dns`·`hook`만 받고, 필요한 칸이 비었거나 노드가 쓸 수 없는
값이면 400으로 거절해야 한다(SHALL).

#### Scenario: 비밀이 base64가 아니다

- **WHEN** `rfc2136`의 `secret`이 base64가 아니다
- **THEN** 400 `invalid_acme`다

#### Scenario: 훅 경로

- **WHEN** `hook`의 `path`가 `/etc/orbivisor/acme-hooks/`나 `/etc/opl/acme-hooks/` 아래 파일이 아니거나 `..`이 들었다
- **THEN** 400 `invalid_acme`다

#### Scenario: 전파 기다림의 범위

- **WHEN** `propagation.timeout_s`가 10~3600 밖이다
- **THEN** 400 `invalid_acme`다(주지 않으면 180이고 `check`는 `authoritative`)

#### Scenario: 서버 주소와 기본값

- **WHEN** `rfc2136`의 `server`가 IP 주소와 포트로 읽히지 않는다(예 `ns1.example.com:53`)
- **THEN** 400 `invalid_acme`다(포트가 없는 IPv4 주소는 53으로 읽는다)
- **AND** 주지 않은 칸은 Route 53 `region`이 `us-east-1`, PowerDNS `server_id`가 `localhost`, `rfc2136` `algorithm`이 `hmac-sha256`이다

#### Scenario: 공급자를 바꾼다

- **WHEN** `PATCH`에 `provider`를 준다
- **THEN** 공급자 칸을 통째로 바꾸므로 비밀도 다시 줘야 한다(비우면 400)

### Requirement: 인증서 스펙은 CA에 묻기 전에 검사한다

API는 `POST /certificates`와 `PATCH /certificates/{key}`에서 이름의 꼴과 수, 도전 방식과 맞는지, 키 종류, 참조가 있는지를 보고 틀리면 400 `invalid_acme`로
거절하고 S3 설치에는 모든 노드의 `ceph-s3` 지원과 공유 범위를 요구하며 S3가 참조하는 인증서의 삭제와 호환되지 않는 변경을 막아야 한다(SHALL).

#### Scenario: 와일드카드 이름

- **WHEN** `*.example.com`을 `http01`로 만든다
- **THEN** 400 `invalid_acme`다(와일드카드는 `dns01`만 된다)

#### Scenario: 노드 자리

- **WHEN** `scope`가 `shared`인데 이름에 `{node}`나 `{node_address}`가 있다
- **THEN** 400 `invalid_acme`다
- **AND** `per_node`이면 노드마다 그 노드의 이름과 주소(포트를 뗀 것)로 펼친다

#### Scenario: 이름의 수와 갱신 날

- **WHEN** 이름이 없거나 100개를 넘거나, `renew.days`가 1~365 밖이다
- **THEN** 400 `invalid_acme`다

#### Scenario: 없는 참조와 만들 수 없는 키

- **WHEN** 없는 `account`나 없는 DNS 공급자를 적거나, `key`가 `rsa2048`이다
- **THEN** 400 `invalid_acme`다(키는 `ecdsa-p256`(기본)·`ecdsa-p384`만 된다)

#### Scenario: 준 칸만 바꾼다

- **GIVEN** `profile`이 `shortlived`인 인증서가 있다
- **WHEN** `PATCH`에 `{"profile": null}`을 보낸다
- **THEN** 바꾼 뒤의 스펙 전체를 같은 검사로 본 뒤 200이고, `profile`만 없어지고 나머지 칸은 그대로다(`preferred_chain`도 `null`로 지운다)

#### Scenario: 모르는 칸

- **WHEN** 본문에 스펙에 없는 칸 `bogus`가 있다
- **THEN** 400이고 메시지에 그 칸 이름이 있다

#### Scenario: S3 설치 대상을 고른다

- **WHEN** ACME를 지원하는 클러스터에서 관리자가 `install=s3`로 요청한다
- **THEN** `ceph-s3`를 모르는 노드가 있으면 409 `cluster_upgrading`이다. 기능이 갖춰져도 `per_node` 범위는 400 `invalid_acme`다
- **AND** `shared` 범위의 DNS-01에는 게이트웨이가 아직 없어도 된다. DNS 공급자와 계정 검사는 그대로 적용한다

#### Scenario: 사용 중인 인증서를 고친다

- **GIVEN** S3가 `good`을 참조하고 호스트는 `s3.example.com`이다
- **WHEN** `PATCH /certificates/good`에서 S3용을 유지하고 이름을 `other.example.com`으로만 바꾸거나 관리 API의 이름까지 포함한다
- **THEN** 400 `invalid_s3`다. 호스트는 정확히 일치하거나 한 레이블 와일드카드로 증명해야 하며 노드 이름이나 주소까지 증명해서도 안 된다
- **AND** 삭제하거나, 다른 설치 대상으로 바꾸면서 그 대상의 선행 검증을 통과해도 409 `certificate_in_use`다

#### Scenario: API용으로 S3 이름을 요청한다

- **WHEN** 관리 API용으로 `opl.s3.example.com`을 신청했는데 S3의 호스트가 `s3.example.com`이다
- **THEN** 계정 조회 전에 400 `invalid_request`다. S3 호스트 자체와 그 하위 이름, S3 인증서가 증명하는 이름에도 같은 제한을 둔다

### Requirement: HTTP-01 인증서는 설치 대상에 따라 응답할 곳을 확인한다

API는 부하 분산기에 설치하는 경우를 빼고 `challenge`가 `http01`인 인증서를 만들거나 바꿀 때 덮는 노드(위트니스를 빼고, `per_node`에 고른 노드가 있으면 그 노드, 아니면 모두이며 S3용은 등록 게이트웨이로 한정) 가운데 기능
`http01`을 알리지 않은 노드가 있으면 400 `http01_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 게이트웨이가 답하는 HTTP-01

- **WHEN** 관리자가 S3용 HTTP-01 인증서를 신청한다
- **THEN** `status.rgw`가 비었으면 400 `invalid_acme`로 먼저 S3를 켜거나 DNS-01을 쓰라고 알린다. 등록한 게이트웨이 중 응답 기능이 없는 노드만 오류에 나열한다
- **AND** 일반 노드 둘 중 게이트웨이인 `node1`만 포트 80 리스너를 갖췄어도 다른 조건이 맞으면 201이다

#### Scenario: 부하 분산기가 답하는 HTTP-01의 주문과 연결 해제

- **WHEN** 리더의 주문 주기에 부하 분산용 HTTP-01 인증서가 어느 부하 분산기에도 붙지 않았다
- **THEN** 주문 후보에서 뺀다. 부하 분산용 설치는 공유 범위와 `lb-tls`를 요구하고 프록시가 응답하므로 노드의 80번 포트 검사는 생략한다. 연결 목록을 읽지 못하면 그 주기를 끝낸다. DNS-01에는 이 대기 조건이 없다
- **AND** 이미 부하 분산기가 참조하는 인증서의 삭제는 409 `certificate_in_use`로 거절한다. 선행 검증을 통과해도 다른 설치 대상으로 바꿀 수 없으며 같은 부하 분산용을 유지할 때도 HTTP-01 조건을 다시 본다

#### Scenario: 리스너가 없는 노드

- **GIVEN** 노드 `node1`이 `[api] http_listen`을 켜지 않았다
- **WHEN** 모든 노드에 받는 `http01` 인증서를 만든다
- **THEN** 400 `http01_unavailable`이고 메시지에 `node1`이 있다

#### Scenario: 리스너를 켠 노드

- **GIVEN** 모든 노드가 `http_listen`을 켜 `http01`을 알린다
- **WHEN** 같은 인증서를 만든다
- **THEN** 201이다

#### Scenario: 없는 노드를 골랐다

- **WHEN** `scope.nodes`에 없는 노드 id가 있다
- **THEN** 400 `invalid_acme`다

### Requirement: 리더가 60초마다 받을 인증서를 골라 주문 Task를 만든다

리더는 60초마다 받은 것이 없거나, 펼친 이름이나 키 종류가 스펙과 다르거나, `renew_at`이 지난 칸(`per_node`는 노드마다, `shared`는 하나)마다 Task `acme-order`를
클러스터 전체에 동시에 둘까지 만들어야 한다(SHALL).

#### Scenario: 새 인증서

- **GIVEN** 온라인 노드 둘과 꺼진 노드 하나가 있다
- **WHEN** `per_node` 인증서를 만든 뒤 리더의 틱이 돈다
- **THEN** 온라인 노드마다 Task 하나를 그 노드에서 돌게 만들고, 꺼진 노드는 돌아온 뒤 틱에서 잇는다

#### Scenario: 이름이나 키 종류를 바꾼다

- **WHEN** 받은 인증서의 `names`나 `key`를 바꾼다
- **THEN** `renew_at` 전이라도 다음 틱에 다시 주문한다

#### Scenario: 도전 방식만 바꾼다

- **WHEN** 받은 인증서의 `challenge`·`account`·`profile`·`preferred_chain`만 바꾼다
- **THEN** 다음 틱에 다시 주문하지 않고, 이미 정한 `renew_at`이 지나 갱신할 때 새 값을 쓴다

#### Scenario: 동시 한도

- **GIVEN** `acme-order` 둘이 돌고 있다
- **WHEN** 다른 칸이 받을 때가 된다
- **THEN** 그 칸은 자리가 나는 다음 틱에 주문한다

#### Scenario: 같은 TXT 이름을 쓰는 주문

- **GIVEN** 같은 DNS 공급자의 같은 `_acme-challenge` 이름을 쓰는 두 칸이 있다
- **WHEN** 둘 다 받을 때가 된다
- **THEN** 하나만 만들고 다른 하나는 다음 틱으로 미룬다

### Requirement: 한 칸의 주문은 하나만 돈다

API와 리더는 인증서의 칸(노드 또는 `shared`)을 Task id로 먼저 잡고, 다른 살아 있는 Task가 잡고 있으면 그 칸의 주문을 더 만들지 않아야 한다(SHALL).

#### Scenario: 지금 갱신을 두 번 누른다

- **GIVEN** 인증서 `a`의 주문이 돌고 있다
- **WHEN** `POST /certificates/a/actions/renew`를 부른다
- **THEN** 409 `acme_order_running`이고 물러서기도 지우지 않는다

#### Scenario: 칸을 놓친 Task

- **GIVEN** 다른 Task가 이미 칸을 잡았다
- **WHEN** Task `acme-order`가 시작한다
- **THEN** CA에 묻지 않고 성공으로 끝나며, 경고에 그 주문에 맡겼다고 적고 실패 수는 늘지 않는다

#### Scenario: 끝난 Task가 잡아 둔 칸

- **GIVEN** 칸을 잡은 Task가 끝났거나, 만들어지지 않은 채 120초가 지났다
- **WHEN** 지금 갱신을 부른다
- **THEN** 202이고 새 Task가 칸을 잡는다

### Requirement: 지금 갱신은 물러서기를 지우고 곧 주문한다

API는 `POST /certificates/{key}/actions/renew`를 받으면 받을 때와 물러서기에 상관없이 온라인인 덮는 노드마다(`shared`면 노드 하나) Task `acme-order`를 만들어 202와
`tasks`로 답해야 한다(SHALL).

#### Scenario: 노드마다 인증서

- **GIVEN** 온라인 노드 하나를 덮는 `per_node` 인증서가 있다
- **WHEN** 지금 갱신을 부른다
- **THEN** 202이고 `tasks`에 `spec.op.kind`가 `acme-order`, `spec.op.node`가 그 노드인 Task 하나가 있다

#### Scenario: 덮는 노드가 여럿이다

- **GIVEN** 온라인 노드 셋을 덮는 `per_node` 인증서가 있다
- **WHEN** 지금 갱신을 부른다
- **THEN** Task 셋을 한꺼번에 만든다(동시 둘 한도와 같은 TXT 이름 미루기는 리더의 틱에만 있다)

#### Scenario: 주문할 노드가 없다

- **GIVEN** 덮는 노드가 모두 꺼졌다
- **WHEN** 지금 갱신을 부른다
- **THEN** 409 `no_node`다

### Requirement: 노드마다 인증서의 키는 그 노드에만, 공유 인증서의 키는 클러스터에 둔다

노드는 `per_node` 인증서의 키를 자기 디스크의 `{data_dir}/pki/acme/{인증서 id}.{일련번호}.key`(0600)에만 두고, `shared` 인증서는 노드 하나가 한 번 받아
키를 클러스터 저장소의 status에 적어야 한다(SHALL).

#### Scenario: 노드마다 인증서를 받는다

- **WHEN** HTTP-01 `per_node` 주문이 끝난다
- **THEN** `status.nodes`에 그 노드의 일련번호·이름·사슬·`renew_at`이 있고 키 파일의 권한은 0600이다
- **AND** 저장된 인증서 객체에 개인 키가 없다

#### Scenario: 공유 인증서를 받을 노드

- **WHEN** `shared` 인증서 주문을 실행할 후보를 고른다
- **THEN** `acme`를 알리는 온라인 일반 노드 중 리더를 우선한다. 리더가 후보에 없으면 후보 중 id가 가장 작은 노드를 고른다. 후보가 없으면 주문을 건너뛴다

#### Scenario: 받은 결과를 남긴다

- **WHEN** 주문이 성공한다
- **THEN** Task의 경고에 일련번호·이름·만료가 있다
- **AND** 감사에 `acme-order api issued (serial …, until …)` 꼴의 줄이 남는다(`shared`면 `, shared`가 붙는다)

### Requirement: 옛 키는 새 사슬을 적은 뒤에만 지운다

노드는 새로 받은 키를 새 일련번호의 파일로 먼저 쓰고 사슬을 status에 적은 뒤, 다시 읽은 status가 가리키는 키만 남기고 그 인증서의 나머지 키 파일을 지워야
한다(SHALL).

#### Scenario: 적기가 실패한다

- **GIVEN** 새 인증서를 받아 키를 썼다
- **WHEN** 사슬을 status에 적지 못했고 status가 여전히 옛 일련번호를 가리킨다
- **THEN** 키 파일을 하나도 지우지 않아 끼운 인증서와 키의 짝이 깨지지 않는다

#### Scenario: 시간 초과로 끝난 적기가 실제로 적혔다

- **WHEN** 적기가 오류로 끝났지만 다시 읽은 status가 새 일련번호를 가리킨다
- **THEN** 새 키를 남기고 옛 키를 지우며 실패로 세지 않는다

#### Scenario: 지운 인증서의 키

- **WHEN** 노드가 API 인증서를 다시 맞추는데(설정·인증서가 바뀔 때, 바뀐 것이 없으면 한 시간마다) 지운 인증서의 키 파일이 있다
- **THEN** 쓴 지 한 시간이 넘은 것만 지운다

### Requirement: 끊긴 주문은 잇고 갱신은 옛 인증서를 알린다

주문하는 노드는 status `orders`에 남은 주문이 CA에서 `pending`이나 `ready`이면 그 주문을 잇고, 아니면 새 주문을 내되 이미 받은 인증서가 있으면 그것을 `replaces`로
알려야 한다(SHALL).

#### Scenario: 재시작으로 끊겼다

- **GIVEN** `acme-order`가 도는 중에 orbivisord가 다시 시작했다
- **WHEN** 노드가 돌아온다
- **THEN** 그 Task는 실패로 끝나지만 인증서의 실패 수와 물러서기는 늘지 않는다
- **AND** 다음 틱의 새 Task가 남은 주문을 잇는다

#### Scenario: CA가 replaces를 받지 않는다

- **WHEN** `replaces`를 단 주문을 CA가 속도 한도가 아닌 까닭으로 거절한다
- **THEN** `replaces` 없이 한 번 더 낸다

#### Scenario: 프로필

- **WHEN** 스펙의 `profile`이 CA의 디렉터리에 없다
- **THEN** 프로필을 보내지 않고 주문한다

#### Scenario: 고른 사슬이 없다

- **WHEN** `preferred_chain`의 루트 CN과 맞는 사슬을 CA가 주지 않는다
- **THEN** 기본 사슬을 쓴다

### Requirement: 포트 80 리스너는 도전 답과 https 넘기기만 한다

`[api] http_listen`을 켠 노드는 `/.well-known/acme-challenge/{token}`에 클러스터 저장소에 적힌 살아 있는 도전 값으로 답하고, 그 밖의 요청은 설정 `acme.http_redirect`가
켜져 있으면 API 포트로 308 넘기고 꺼져 있으면 404로 답해야 한다(SHALL).

#### Scenario: 어느 노드에서 물어도 답한다

- **GIVEN** 다른 노드의 주문이 도전 값을 적었고 10분이 지나지 않았다
- **WHEN** CA가 이 노드의 포트 80에 그 토큰을 묻는다
- **THEN** 200이고 본문은 그 도전 값이다

#### Scenario: 모르거나 지난 토큰

- **WHEN** 없는 토큰, 기한이 지난 토큰, 영문자·숫자·`-`·`_` 밖의 글자가 든 토큰을 묻는다
- **THEN** 404다

#### Scenario: 그 밖의 경로

- **WHEN** `Host: web.example.com`으로 `/ui/vms?x=1`을 묻고 API 포트가 8006이다
- **THEN** 308이고 `Location`은 `https://web.example.com:8006/ui/vms?x=1`이다
- **AND** 넘기기가 켜져 있어도 `Host`가 없거나 이름·주소에 쓰지 않는 글자가 들었으면 404다
- **AND** GET·HEAD가 아니면 405다

#### Scenario: 한도

- **WHEN** 도전이 아닌 요청이 1초에 100개를 넘는다
- **THEN** 넘는 요청은 503과 `Retry-After: 1`이고, 도전 요청은 이 한도에 들지 않는다
- **AND** 요청 머리가 8 KiB를 넘으면 431, 경로에 보이는 ASCII가 아닌 글자가 있으면 400이다(머리가 UTF-8이 아니면 답 없이 끊는다)

#### Scenario: 포트가 겹친다

- **WHEN** `http_listen`의 포트가 `listen`이나 `cluster_listen`과 같다
- **THEN** orbivisord는 설정 오류로 시작하지 않는다

### Requirement: HTTP-01은 CA에 묻기 전에 스스로 확인한다

주문하는 노드는 인증서의 `precheck`가 참(기본)이면 도전 값을 적은 뒤 이름마다 `http://{이름}/.well-known/acme-challenge/{token}`을 불러 보고, 답이 맞지 않으면 CA에
검증을 요청하지 않고 주문을 실패로 끝내야 한다(SHALL).

#### Scenario: 포트 80이 닿지 않는다

- **WHEN** 5초쯤 다시 해 봐도 스스로 부른 확인이 맞는 답을 받지 못한다
- **THEN** 적은 도전 값을 치우고 실패하며, 오류는 포트 80과 `http_listen`을 보라고 하고 `precheck: false`로 건너뛸 수 있다고 알린다

#### Scenario: 확인을 끈다

- **GIVEN** 인증서의 `precheck`가 `false`다
- **WHEN** 주문한다
- **THEN** 스스로 부르지 않고 곧바로 CA에 검증을 요청한다

### Requirement: DNS-01은 TXT가 권한 서버에 보인 뒤 CA에 알린다

주문하는 노드는 `dns01`이면 `_acme-challenge.{이름}`(CNAME이 있으면 따라간 이름)에 TXT를 넣고 권한 서버가 모두 그 값을 답할 때까지 `propagation.timeout_s`
안에서 기다린 뒤 CA에 알리고, 검증이 끝나면 넣은 TXT를 지워야 한다(SHALL).

#### Scenario: 와일드카드와 기본 이름

- **GIVEN** 이름이 `*.wild.test`와 `wild.test`인 공유 인증서와 훅 공급자가 있다
- **WHEN** 지금 갱신을 부른다
- **THEN** 같은 TXT 이름에 값 둘을 넣어 두 이름을 모두 담은 인증서를 받는다

#### Scenario: 묻는 서버

- **GIVEN** 노드 설정에 `[acme] dns_resolver`가 있다
- **WHEN** 전파를 확인한다
- **THEN** 그 서버만 권한 서버로 보고 묻는다(없으면 영역의 NS를 찾아 모두 묻는다)

#### Scenario: 퍼지지 않는다

- **WHEN** 기한 안에 모든 서버가 값을 답하지 않는다
- **THEN** 넣은 TXT를 지우고 주문이 실패한다
- **AND** `propagation.check`가 `skip`이면 묻지 않고 곧 알린다

#### Scenario: 맡은 영역 밖으로 이어지는 CNAME

- **GIVEN** 공급자의 `zones`가 `example.com`이다
- **WHEN** `_acme-challenge` 이름의 CNAME이 그 영역 밖을 가리킨다
- **THEN** TXT를 쓰지 않고 주문이 실패한다

### Requirement: DNS 공급자에서 우리 값만 더하고 뺀다

주문하는 노드는 Route 53과 PowerDNS의 같은 이름에 다른 TXT 값이 있으면 그 값과 TTL을 남기고 자기 값만 더하고 빼야 한다(SHALL).

#### Scenario: 다른 값이 있는 이름에 넣는다

- **GIVEN** `_acme-challenge` 이름에 다른 쪽이 넣은 TXT 하나(TTL 120)가 있다
- **WHEN** PowerDNS나 Route 53에 값 둘을 넣는다
- **THEN** 쓴 레코드 묶음에는 그 값과 우리 값 둘이 함께 있고 TTL은 120이다

#### Scenario: 그 사이 Route 53의 값이 바뀌었다

- **WHEN** 읽은 뒤 다른 쪽이 레코드를 바꿔 Route 53이 400으로 거절한다
- **THEN** 다시 읽어 세 번까지 시도한다

#### Scenario: 영역을 찾는다

- **GIVEN** 영역 id를 주지 않은 공급자의 `zones`가 `example.com`과 `sub.example.com`이다
- **WHEN** Cloudflare·Route 53·PowerDNS에 `_acme-challenge.a.sub.example.com`의 TXT를 쓴다
- **THEN** 이름을 담는 가장 긴 영역 `sub.example.com`에 쓴다
- **AND** `zones`가 비었으면 Cloudflare와 Route 53은 긴 접미사부터 공급자에 물어 찾고, PowerDNS는 서버의 영역 목록에서 가장 긴 것을 고른다

#### Scenario: 영역을 정해 준 공급자

- **WHEN** Cloudflare에 `zone_id`나 Route 53에 `hosted_zone_id`를 주었다
- **THEN** `zones`보다 먼저 그 id의 영역에 쓴다
- **AND** RFC 2136은 `zone`에, 없으면 그 서버에 SOA를 물어 찾은 영역에 쓰고, 훅은 영역을 찾지 않는다

### Requirement: 훅은 검사를 지난 파일만 비운 환경에서 부른다

주문하는 노드는 훅을 부를 때마다 파일의 주인이 root나 orbivisord를 돌리는 사용자이고 그룹·다른 사용자가 쓸 수 없으며 실행할 수 있는지 보고, 지나면 `PATH`만 둔
환경에서 `{path} add|remove {fqdn} {value}`로 60초까지 불러야 한다(SHALL).

#### Scenario: 다른 사용자가 쓸 수 있는 파일

- **WHEN** 훅 파일의 권한이 0757이다
- **THEN** 부르지 않고 주문이 실패하며 오류에 `must not be writable by group or others`가 있다

#### Scenario: 훅이 실패한다

- **WHEN** 훅이 0이 아닌 코드로 끝난다
- **THEN** 인증서의 오류에는 끝 상태와 표준 오류의 첫 줄(200자까지)만 실린다
- **AND** 표준 출력과 오류는 저마다 4 KiB까지만 읽어 그 노드의 debug 로그에 남긴다

### Requirement: 실패한 주문은 물러섰다가 다시 한다

주문하는 노드는 주문이 실패하면 그 칸의 실패 수와 오류를 적고 다음 주문을 5분 × 2^(실패 수−1)(6시간까지) 뒤로 미루되, CA가 속도 한도와 함께 `Retry-After`를 주면 그
시간만큼 미뤄야 한다(SHALL).

#### Scenario: 공유 인증서의 첫 실패

- **WHEN** 공유 인증서의 주문이 처음 실패한다
- **THEN** Task는 `failed`이고 `status.failures`는 1, `status.next_attempt_at`은 5분 뒤, `status.error`에 까닭이 있다
- **AND** 그동안 리더는 그 인증서를 주문하지 않는다

#### Scenario: 한 노드만 실패한다

- **GIVEN** 노드 둘을 덮는 `per_node` 인증서에서 `n1`의 주문이 실패했다
- **WHEN** 리더의 틱이 돈다
- **THEN** `n2`의 주문은 막히지 않고, `n1`의 실패는 `status.node_failures`에 따로 있다
- **AND** `status.failures`와 `status.error`(`n1: …`)는 가장 많이 실패한 노드의 요약이다

#### Scenario: CA가 끝내지 않는다

- **WHEN** CA의 이름 하나의 검증이나 인증서 발급이 10분 안에 끝나지 않는다
- **THEN** 주문은 실패로 끝나고 같은 물러서기를 적는다(Task 전체의 시간 한도는 없다)

#### Scenario: 다시 성공한다

- **WHEN** 실패했던 칸의 주문이 성공한다
- **THEN** 그 칸의 실패 수·물러서기·오류만 지워진다

#### Scenario: 범위를 바꾼다

- **WHEN** 실패가 남은 인증서의 `scope`를 `per_node`에서 `shared`로 바꾼다
- **THEN** 다음 틱에 옛 범위의 실패와 물러서기를 지우고 처음부터 센다

### Requirement: 갱신할 때는 CA의 갱신 창을 따른다

주문하는 노드는 받은 인증서의 `renew_at`을 `renew`가 `ari`(기본)이면 CA가 준 갱신 창(ARI) 안의 시각으로, 창이 없으면 유효 기간의 1/3이 남은 때로,
`days_before`이면 만료 그 날 수 전으로 정해야 한다(SHALL).

#### Scenario: 갱신 창이 있다

- **WHEN** CA가 갱신 창을 주고 설정 `acme.renew_jitter`가 켜져 있다
- **THEN** `renew_at`은 창 안의 무작위 시각이다(끄면 창의 시작)

#### Scenario: 90일 인증서

- **GIVEN** 갱신 창이 없다
- **WHEN** 90일짜리 인증서를 받는다
- **THEN** `renew_at`은 만료 30일 전, 곧 유효 기간이 시작하고(`not_before`) 60일 뒤다
- **AND** `renew`가 `days_before`이고 `days`가 10이면 만료 10일 전이다

#### Scenario: 수명보다 긴 날 수

- **GIVEN** `renew`가 `days_before`이고 `days`가 7이다
- **WHEN** 6일짜리 인증서를 받는다
- **THEN** `renew_at`은 유효 기간의 1/3이 남은 만료 이틀 전이고, 그 인증서의 `error`에 바꾼 까닭을 알린다

#### Scenario: 창을 다시 묻는다

- **GIVEN** `renew`가 `ari`인 인증서가 있다
- **WHEN** 갱신 창을 물은 지 하루가 지났다(CA가 하루보다 긴 `Retry-After`를 주었으면 그만큼 지났다)
- **THEN** 리더가 다시 묻고, 창이 바뀌었으면 `renew_at`도 다시 정한다
- **AND** CA에 닿지 못했으면 한 시간 뒤 다시 묻는다

### Requirement: 설정 acme는 넘기기와 시각 흩뜨리기 둘이다

API는 설정 `acme`에서 `http_redirect`와 `renew_jitter`만 받아 준 칸만 바꾸고, 둘 다 기본값(참)이 되면 저장한 설정에서 `acme`를 빼야 한다(SHALL).

#### Scenario: 넘기기를 끈다

- **WHEN** `PATCH /settings`에 `{"acme": {"http_redirect": false}}`를 보낸다
- **THEN** 200이고 `spec.acme`는 `{"http_redirect": false, "renew_jitter": true}`다

#### Scenario: 기본값으로 되돌린다

- **WHEN** 이어서 `{"acme": {"http_redirect": true}}`를 보낸다
- **THEN** 응답의 `spec`에 `acme`가 없다

### Requirement: 노드는 살아 있는 인증서를 이름으로 골라 낸다

노드는 자기를 덮는 `install`이 `api`(기본)인 인증서 가운데 받은 것이 만료되지 않았고 키가 맞는 것을 모두 끼워, 클라이언트가 보낸 SNI 이름이 맞는
것을 내고 없으면 노드마다 인증서를 공유 인증서보다 앞세워 기본으로 내야 한다(SHALL).

#### Scenario: 노드 이름과 VIP 이름

- **GIVEN** `node1.example.com`의 노드마다 인증서와 `vip.example.com`의 공유 인증서가 있다
- **WHEN** 두 이름으로 저마다 연결한다
- **THEN** 이름에 맞는 인증서를 낸다
- **AND** SNI 이름이 없으면 노드마다 인증서를 낸다

#### Scenario: 와일드카드 이름

- **WHEN** `*.w.example.com` 인증서에 `x.w.example.com`과 `y.x.w.example.com`으로 연결한다
- **THEN** 앞은 그 인증서를 내고 뒤는 기본 인증서를 낸다(한 레이블만 덮는다)

#### Scenario: 갱신한 인증서

- **WHEN** 갱신으로 새 일련번호를 받는다
- **THEN** 새 연결은 새 인증서를 받고 열려 있던 연결은 그대로 이어진다

#### Scenario: 키가 없거나 맞지 않는다

- **WHEN** 이 노드의 인증서를 가리키는 키 파일이 없거나 사슬과 짝이 맞지 않는다
- **THEN** 로그에 경고하고 그 인증서를 끼우지 않으며 다음 인증서를 낸다

#### Scenario: 받기만 한다

- **WHEN** `install`이 `none`이다
- **THEN** 받고 갱신하지만 리스너에 끼우지 않는다

### Requirement: 만료 조건은 노드가 낼 인증서 가운데 가장 이른 만료를 본다

노드는 경보 조건 `certificate_expiring`에서 자기 공개 리스너가 낼 수 있는 인증서(기본과 이름 붙은 것, 출처에 상관없이)와 내부 노드 인증서 가운데 가장 먼저
끝나는 것의 남은 날이 `days`(기본 14, 1~365)보다 적으면 참으로 봐야 한다(SHALL).

#### Scenario: 30일 남은 노드 인증서

- **GIVEN** 조건의 `days`가 45이고 노드의 내부 인증서가 30일 남았다
- **WHEN** 노드가 규칙을 평가한다
- **THEN** 그 노드를 대상으로 경보가 울리고 값은 남은 날(내림)이다

#### Scenario: 읽을 인증서가 없다

- **WHEN** 볼 인증서가 하나도 없다
- **THEN** 값을 모르는 것으로 본다

### Requirement: 갱신 실패 조건은 이어진 실패 수를 본다

리더는 경보 조건 `certificate_renew_failed`에서 인증서마다 이어진 실패 수(`per_node`면 가장 많이 실패한 노드의 수)가 `failures`(기본 3, 1~100) 이상이면 그 인증서를
대상으로 참으로 봐야 한다(SHALL).

#### Scenario: 공유 인증서가 세 번 실패했다

- **GIVEN** `failures`가 2인 규칙과 실패가 3번 이어진 공유 인증서가 있다
- **WHEN** 리더가 평가한다
- **THEN** 알림에 `failed 3 ACME orders`와 마지막 오류가 있다

#### Scenario: 노드마다 인증서

- **GIVEN** `node1`에서만 2번 이어 실패한 `per_node` 인증서가 있다
- **WHEN** 같은 규칙을 평가한다
- **THEN** 알림에 `on 1 node(s)`와 `2 in a row: node1: …`이 있다

#### Scenario: 노드를 고른 규칙

- **WHEN** 이 조건의 규칙에 `nodes`를 준다
- **THEN** 규칙은 거절된다(대상이 노드가 아니라 인증서다)

### Requirement: CLI는 비밀을 인자로 받지 않고 같은 API를 쓴다

CLI는 `orbivisorctl cert`의 명령으로 계정·DNS 공급자·인증서를 다루고, EAB HMAC 키와 DNS 공급자 비밀은 인자의 값으로 받지 않고 파일, 환경
변수, 터미널 가운데서 받아야 한다(SHALL).

#### Scenario: RFC 2136 서버와 API 서버 지정

- **WHEN** RFC 2136 DNS 자격 증명을 CLI로 등록한다
- **THEN** `--dns-server`를 요청의 `server`에 담는다. 전역 `--server`는 API 접속 주소로 사용한다

#### Scenario: 계정과 공급자

- **WHEN** `cert account add`, `cert account list`, `cert account get`, `cert account check`, `cert account delete`와 `cert dns add`, `cert dns list`, `cert dns get`,
  `cert dns delete`를 쓴다
- **THEN** 저마다 `/acme-accounts`와 `/acme-dns`의 같은 일을 한다
- **AND** `cert account add`는 `--agree-tos`가 없으면 요청을 보내지 않는다

#### Scenario: 비밀을 받는 길

- **WHEN** `cert dns add`에 `--secret-file`을 주지 않거나 `-`를 준다
- **THEN** 환경 변수 `ORBIVISOR_ACME_DNS_SECRET`을 쓰고, 없으면 터미널에서 묻는다
- **AND** `cert account add`의 `--eab-kid`와 `--eab-hmac-file`은 함께 줘야 하고, 파일이 `-`일 때만 `ORBIVISOR_ACME_EAB_HMAC`, 그다음 터미널을 쓴다

#### Scenario: 인증서를 더한다

- **WHEN** `cert add api --account le --name api.example.com --shared --dns01 cf --key p384 --days-before 20 --no-precheck`를 쓴다
- **THEN** 본문에는 준 칸만 있다: 범위 `shared`, 도전 `dns01`과 `cf`, 키 `ecdsa-p384`, `renew`의 `days` 20, `precheck` `false`
- **AND** `--shared`와 `--per-node`를 함께 쓰거나 `--name`이 없으면 요청을 보내지 않는다

#### Scenario: 지금 갱신

- **WHEN** `cert renew web`을 쓴다
- **THEN** 만든 Task의 id를 알리고 끝난다
- **AND** `--wait`이면 Task가 모두 성공한 뒤 인증서 표를 찍고, Task 하나가 실패하거나 15분 안에 끝나지 않으면 표를 찍지 않고 오류로 끝난다

#### Scenario: 목록

- **WHEN** `cert list`를 쓴다
- **THEN** `NAME`·`SCOPE`·`CHALLENGE`·`NODE`·`SERIAL`·`EXPIRES`·`RENEW`·`ERROR` 표이고 `per_node`면 노드마다 한 줄이다
- **AND** 하나의 자세한 내용은 `cert get`이 JSON으로, 지우기는 `cert delete`가 한다

### Requirement: 웹은 막히는 스펙을 보내지 않고 리스너가 없는 노드를 미리 알린다

웹 화면 `/settings/certificates`의 인증서 작성기는 `http01`에 와일드카드 이름이 있으면 요청을 보내지 않고, 설치 대상이 `api`이고 `http01`인데 포트 80 리스너가 없는 노드가 있으면 그 이름을
경고로 보여야 한다(SHALL).

#### Scenario: S3용 인증서와 비슷하게 만든다

- **WHEN** 루트 `cluster.admin`이 있는 관리자가 S3용 공유 인증서에서 비슷하게 만들기를 연다
- **THEN** 이름 목록과 공유 범위는 이어받고 설치 대상은 API가 된다. 선택지는 API와 부하 분산기뿐이다. API를 유지하면 요청에서 `install`을 생략한다
- **AND** CLI의 `cert add`에도 S3 설치 대상 선택은 없다. 서버의 `POST /certificates`는 `install=s3`를 받는다

#### Scenario: 부하 분산기에 설치한다

- **WHEN** 웹에서 부하 분산기 설치를 고른다
- **THEN** 공유 범위를 쓰고 `install=load_balancer`를 보내며 노드의 HTTP 리스너 경고를 표시하지 않는다. 기본 API 설치에서는 `install`을 생략한다
- **AND** CLI `cert add --for-load-balancer`는 `--shared`가 필요하고 `--no-install`과 함께 쓸 수 없다

#### Scenario: 와일드카드를 HTTP-01로 만든다

- **GIVEN** 이름이 `*.example.com`이고 도전을 HTTP-01로 골랐다
- **WHEN** 만들기를 누른다
- **THEN** 요청을 보내지 않고 이름 칸으로 데려가 DNS-01이 필요하다고 알린다

#### Scenario: 계정과 DNS 공급자의 빠른 카드

- **WHEN** 새 계정 카드에서 약관 동의를 끄고 만들기를 누른다
- **THEN** 요청을 보내지 않고 약관에 동의해야 한다고 알린다
- **AND** EAB HMAC 키와 DNS 공급자의 비밀은 비밀번호 칸으로 받는다
- **AND** 계정이 하나도 없으면 인증서 작성기의 계정 칸에서 바로 계정을 만들 수 있다

#### Scenario: 비슷하게 만들기

- **WHEN** 인증서 `old`의 메뉴에서 비슷하게 만들기를 고른다
- **THEN** 이름이 `old-2`인 작성기가 열린다

#### Scenario: 쓰기 권한이 없는 사용자

- **WHEN** `cluster.admin`이 없는 사용자가 연다
- **THEN** 목록은 보이고 만들기·지금 갱신·지우기 단추는 없다

#### Scenario: 만료 칩

- **WHEN** 받은 인증서가 7일보다 적게 남았다
- **THEN** 칩은 빨강이고, 21일보다 적으면 노랑이다

### Requirement: Terraform과 매니페스트로도 같은 인증서를 다룬다

Terraform 자원 `orbivisor_certificate`와 `Certificate` 매니페스트는 인증서 스펙의 모든 칸을 싣고 같은 만들기·바꾸기·지우기 검사를 지나야 한다(SHALL).

#### Scenario: Terraform으로 이름을 더한다

- **GIVEN** `orbivisor_certificate`로 만든 공유 인증서가 있다
- **WHEN** `names`에 이름 하나를 더해 적용한다
- **THEN** 새로 만들지 않고 그 자리에서 바꾼다

#### Scenario: 노드를 이름으로 적는다

- **WHEN** 매니페스트의 `scope.nodes`에 노드 이름을 적는다
- **THEN** 저장할 때는 그 노드의 id로 바꾸고, 내보낼 때는 다시 이름으로 적는다

### Requirement: ACME 계정과 DNS 공급자도 매니페스트로 다룬다

API는 `AcmeAccount`·`AcmeDns` 매니페스트를 적용할 때 `/acme-accounts`·`/acme-dns`와 같은 권한과 검사를 지나게 하고, 계정은 `email`과 `ca_bundle`만, DNS
공급자는 `provider`·`propagation`·`zones`를 바꿀 수 있어야 한다(SHALL).

#### Scenario: 새 계정

- **WHEN** 없는 계정의 매니페스트를 적용한다
- **THEN** 서버가 계정 키를 만들어 CA에 등록하고, 등록이 끝났을 때만 저장한다
- **AND** 미리 확인은 CA에 묻지 않고 만들기 단계 하나를 보이며, 계획에 계정 키가 없다

#### Scenario: 있는 계정을 바꾼다

- **GIVEN** 계정 `zs`가 있다
- **WHEN** `email`만 다른 문서와 `directory`도 다른 문서를 차례로 미리 확인한다
- **THEN** 앞은 `update` 하나이고, 뒤는 `blocked`이며 문제의 코드가 `immutable`이다

#### Scenario: 공급자의 갈래를 바꾼다

- **GIVEN** 갈래가 `cloudflare`인 공급자 `cf`가 있다
- **WHEN** `provider`를 `power_dns`의 칸(비밀 값도 준다)으로 적은 문서를 적용한다
- **THEN** `update` 하나로 `provider`를 통째로 바꿔 옛 갈래의 칸이 남지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| ACME를 모르는 노드가 있으면 만들거나 바꾸지 않는다 | `crates/orbivisor-api/src/acme/api.rs::create_certificate` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/acme/renewer.rs::tick` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::is_acme` | `crates/orbivisor-api/tests/acme_api.rs::accounts_dns_and_certificates_are_redacted_and_checked` | 시험 |
| 읽기는 cluster.read, 쓰기는 cluster.admin이다 | `crates/orbivisor-api/src/authz_routes.rs` `crates/orbivisor-api/src/acme/api.rs::list_view` | `crates/orbivisor-api/tests/acme_api.rs::accounts_dns_and_certificates_are_redacted_and_checked` | 시험 |
| 저장한 비밀은 다시 보이지 않는다 | `crates/orbivisor-types/src/acme.rs::redact_account_json` `crates/orbivisor-types/src/acme.rs::redact_dns_json` `crates/orbivisor-types/src/acme.rs::redact_certificate_status_json` `crates/orbivisor-api/src/watch.rs` | `crates/orbivisor-api/tests/acme_api.rs::accounts_dns_and_certificates_are_redacted_and_checked` `crates/orbivisor-types/src/acme.rs::account_validation_and_redaction` `crates/orbivisor-types/src/acme.rs::certificate_status_hides_the_shared_key` `crates/orbivisor-api/tests/acme.rs::dns01_hook_shared_wildcard` `crates/orbivisor-api/tests/acme.rs::external_account_binding` | 시험 |
| 계정을 만들면 서버가 만든 키로 CA에 등록한다 | `crates/orbivisor-api/src/acme/api.rs::create_account` `crates/orbivisor-api/src/acme/api.rs::register` `crates/orbivisor-api/src/acme/api.rs::acme_api_error` `crates/orbivisor-types/src/acme.rs::AcmeAccountSpec` | `crates/orbivisor-api/tests/acme.rs::http01_per_node_issue_install_and_renew` `crates/orbivisor-api/tests/acme.rs::external_account_binding` `crates/orbivisor-types/src/acme.rs::account_validation_and_redaction` | 시험 (실기 미확인) |
| 계정은 연락처와 루트만 바꾸고 그때 CA에 다시 확인한다 | `crates/orbivisor-api/src/acme/api.rs::patch_account` `crates/orbivisor-api/src/acme/api.rs::check_account` | — | 코드 (실기 미확인) |
| 쓰는 인증서가 있는 계정과 공급자는 지우지 않는다 | `crates/orbivisor-api/src/acme/api.rs::delete_account` `crates/orbivisor-api/src/acme/api.rs::delete_dns` `crates/orbivisor-api/src/acme/api.rs::delete_certificate` | `crates/orbivisor-api/tests/acme_api.rs::accounts_dns_and_certificates_are_redacted_and_checked` | 시험 |
| DNS 공급자는 다섯 갈래이고 저장하기 전에 꼴을 검사한다 | `crates/orbivisor-types/src/acme.rs::DnsProvider` `crates/orbivisor-types/src/acme.rs::hook_rest` `crates/orbivisor-api/src/acme/api.rs::check_dns` | `crates/orbivisor-types/src/acme.rs::dns_providers_round_trip_and_redact` `crates/orbivisor-api/tests/acme_api.rs::accounts_dns_and_certificates_are_redacted_and_checked` | 시험 |
| 인증서 스펙은 CA에 묻기 전에 검사한다 | `crates/orbivisor-types/src/acme.rs::CertificateSpec` `crates/orbivisor-api/src/acme/api.rs::check_certificate` `crates/orbivisor-api/src/acme/api.rs::CreateCertificateRequest` `crates/orbivisor-api/src/acme/api.rs::patch_certificate` `crates/orbivisor-api/src/acme/api.rs::delete_certificate` `crates/orbivisor-api/src/load_balancers/tls.rs::check_change` `crates/orbivisor-api/src/load_balancers/tls.rs::refuse_used` `crates/orbivisor-api/src/ceph_s3.rs::check_replaced` `crates/orbivisor-api/src/ceph_s3.rs::check_api_names` | `crates/orbivisor-types/src/acme.rs::certificate_validation_and_names` `crates/orbivisor-api/tests/acme_api.rs::accounts_dns_and_certificates_are_redacted_and_checked` `crates/orbivisor-api/tests/ceph.rs::s3_settings_are_shown_and_changed` `crates/orbivisor-api/tests/ceph.rs::an_api_name_under_the_s3_host_is_refused` | 시험 |
| HTTP-01 인증서는 설치 대상에 따라 응답할 곳을 확인한다 | `crates/orbivisor-api/src/acme/api.rs::check_certificate` `crates/orbivisor-api/src/acme/mod.rs::covered_nodes` `crates/orbivisord/src/bootstrap.rs::node_features` `crates/orbivisor-api/src/acme/renewer.rs::tick` `crates/orbivisor-api/src/acme/api.rs::delete_certificate` `crates/orbivisor-api/src/load_balancers/tls.rs::refuse_used` `crates/orbivisor-api/src/load_balancers/tls.rs::check_change` `crates/orbivisor-types/src/acme.rs::validate` | `crates/orbivisor-api/tests/acme_api.rs::accounts_dns_and_certificates_are_redacted_and_checked` `crates/orbivisor-api/tests/lb_tls.rs::attaching_needs_the_right_on_each_new_certificate` `crates/orbivisor-api/tests/acme_api.rs::an_s3_certificate_is_answered_by_the_gateway_nodes` | 시험 |
| 리더가 60초마다 받을 인증서를 골라 주문 Task를 만든다 | `crates/orbivisor-api/src/acme/renewer.rs::due` `crates/orbivisor-api/src/acme/renewer.rs::plan` `crates/orbivisor-api/src/acme/renewer.rs::tick` | `crates/orbivisor-api/src/acme/renewer.rs::due_per_node_and_shared` `crates/orbivisor-api/src/acme/renewer.rs::plan_respects_open_tasks_and_the_cluster_limit` `crates/orbivisor-api/src/acme/renewer.rs::orders_sharing_a_txt_name_run_one_at_a_time` | 시험 |
| 한 칸의 주문은 하나만 돈다 | `crates/orbivisor-api/src/acme/order.rs::claim` `crates/orbivisor-api/src/acme/order.rs::claim_live` `crates/orbivisor-api/src/acme/order.rs::run` | `crates/orbivisor-api/tests/acme_api.rs::one_order_per_certificate_and_node` | 시험 |
| 지금 갱신은 물러서기를 지우고 곧 주문한다 | `crates/orbivisor-api/src/acme/api.rs::renew_certificate` `crates/orbivisor-types/src/acme.rs::CertificateStatus` | `crates/orbivisor-api/tests/acme_api.rs::accounts_dns_and_certificates_are_redacted_and_checked` | 시험 |
| 노드마다 인증서의 키는 그 노드에만, 공유 인증서의 키는 클러스터에 둔다 | `crates/orbivisor-api/src/acme/order.rs::run` `crates/orbivisor-api/src/acme/order.rs::write_key` `crates/orbivisor-api/src/acme/renewer.rs::shared_runner` | `crates/orbivisor-api/tests/acme.rs::http01_per_node_issue_install_and_renew` `crates/orbivisor-api/tests/acme.rs::dns01_hook_shared_wildcard` `crates/orbivisor-api/src/acme/renewer.rs::due_per_node_and_shared` | 시험 (실기 미확인) |
| 옛 키는 새 사슬을 적은 뒤에만 지운다 | `crates/orbivisor-api/src/acme/order.rs::keep_after_commit` `crates/orbivisor-api/src/acme/order.rs::remove_keys` `crates/orbivisor-api/src/acme/install.rs::remove_deleted_keys` | `crates/orbivisor-api/src/acme/order.rs::keys_kept_after_commit_follow_the_reread_status` `crates/orbivisor-api/src/acme/order.rs::failures_after_issuance_back_off` `crates/orbivisor-api/src/acme/install.rs::removes_only_old_keys_of_deleted_certificates` | 시험 |
| 끊긴 주문은 잇고 갱신은 옛 인증서를 알린다 | `crates/orbivisor-api/src/acme/order.rs::open_order` `crates/orbivisor-api/src/acme/client.rs::new_order` `crates/orbivisor-api/src/acme/client.rs::certificate` `crates/orbivisor-api/src/tasks.rs::start` | — | 코드 (실기 미확인) |
| 포트 80 리스너는 도전 답과 https 넘기기만 한다 | `crates/orbivisor-api/src/acme/http01.rs::respond` `crates/orbivisor-api/src/acme/http01.rs::answer` `crates/orbivisor-api/src/acme/http01.rs::serve_one` `crates/orbivisord/src/config.rs::validate` | `crates/orbivisor-api/tests/acme_api.rs::http01_listener_answers_from_raft_and_redirects` `crates/orbivisor-api/src/acme/http01.rs::parses_heads_and_hosts` | 시험 |
| HTTP-01은 CA에 묻기 전에 스스로 확인한다 | `crates/orbivisor-api/src/acme/order.rs::precheck` `crates/orbivisor-api/src/acme/order.rs::prepare` | — | 코드 (실기 미확인) |
| DNS-01은 TXT가 권한 서버에 보인 뒤 CA에 알린다 | `crates/orbivisor-api/src/acme/order.rs::prepare` `crates/orbivisor-api/src/acme/order.rs::cleanup` `crates/orbivisor-api/src/acme/dns/mod.rs::wait_propagated` `crates/orbivisor-api/src/acme/dns/query.rs::follow_cname` | `crates/orbivisor-api/tests/acme.rs::dns01_hook_shared_wildcard` `crates/orbivisor-api/src/acme/dns/mod.rs::zone_candidates` | 시험 (실기 미확인) |
| DNS 공급자에서 우리 값만 더하고 뺀다 | `crates/orbivisor-api/src/acme/dns/route53.rs::with_values` `crates/orbivisor-api/src/acme/dns/route53.rs::without_values` `crates/orbivisor-api/src/acme/dns/pdns.rs::PowerDns` `crates/orbivisor-api/src/acme/dns/mod.rs::candidates` `crates/orbivisor-api/src/acme/dns/cloudflare.rs::Cloudflare` `crates/orbivisor-api/src/acme/dns/rfc2136.rs::Rfc2136` | `crates/orbivisor-api/tests/acme_api.rs::dns_providers_send_the_right_requests` `crates/orbivisor-api/src/acme/dns/route53.rs::merges_only_our_values` `crates/orbivisor-api/src/acme/dns/mod.rs::zone_candidates` | 시험 (실기 미확인) |
| 훅은 검사를 지난 파일만 비운 환경에서 부른다 | `crates/orbivisor-api/src/acme/dns/hook.rs::check_file` `crates/orbivisor-api/src/acme/dns/hook.rs::Hook` | `crates/orbivisor-api/src/acme/dns/hook.rs::runs_checked_hooks_only` | 시험 |
| 실패한 주문은 물러섰다가 다시 한다 | `crates/orbivisor-api/src/acme/order.rs::backoff` `crates/orbivisor-api/src/acme/order.rs::record_failure` `crates/orbivisor-types/src/acme.rs::CertificateStatus` | `crates/orbivisor-api/src/acme/order.rs::backoff_doubles_up_to_six_hours` `crates/orbivisor-api/tests/acme.rs::failures_back_off` `crates/orbivisor-types/src/acme.rs::per_node_failures_are_separate` `crates/orbivisor-api/src/acme/renewer.rs::one_node_backing_off_does_not_block_others` `crates/orbivisor-types/src/acme.rs::scope_change_resets_failures` | 시험 |
| 갱신할 때는 CA의 갱신 창을 따른다 | `crates/orbivisor-api/src/acme/ari.rs::renew_at` `crates/orbivisor-api/src/acme/order.rs::issue` `crates/orbivisor-api/src/acme/renewer.rs::refresh_ari` | `crates/orbivisor-api/src/acme/ari.rs::renew_time_policies` `crates/orbivisor-api/src/acme/renewer.rs::ari_is_asked_once_a_day_even_without_a_window` | 시험 (실기 미확인) |
| 설정 acme는 넘기기와 시각 흩뜨리기 둘이다 | `crates/orbivisor-types/src/settings.rs::AcmeSettings` `crates/orbivisor-api/src/settings.rs::AcmeSettingsPatch` | `crates/orbivisor-api/tests/acme_api.rs::accounts_dns_and_certificates_are_redacted_and_checked` `crates/orbivisor-types/src/settings.rs::history_and_acme_are_written_only_when_set` | 시험 |
| 노드는 살아 있는 인증서를 이름으로 골라 낸다 | `crates/orbivisor-api/src/acme/install.rs::installable` `crates/orbivisor-api/src/api_cert.rs::Issuer` `crates/orbivisor-peer/src/tls.rs::ApiCert` | `crates/orbivisor-api/tests/acme_api.rs::acme_certificates_are_installed_and_picked_by_sni` `crates/orbivisor-api/src/acme/install.rs::per_node_first_and_only_live_ones` `crates/orbivisor-peer/src/tls.rs::named_certs_are_picked_by_sni` `crates/orbivisor-api/tests/acme.rs::http01_per_node_issue_install_and_renew` | 시험 |
| 만료 조건은 노드가 낼 인증서 가운데 가장 이른 만료를 본다 | `crates/orbivisor-api/src/acme/mod.rs::soonest_expiry` `crates/orbivisor-api/src/alerts/engine.rs::cert_days` `crates/orbivisor-types/src/alert.rs::AlertCondition` | — | 코드 |
| 갱신 실패 조건은 이어진 실패 수를 본다 | `crates/orbivisor-api/src/alerts/engine.rs::renew_findings` `crates/orbivisor-types/src/alert.rs::AlertCondition` | `crates/orbivisor-api/tests/alerts.rs::certificate_alerts_follow_expiry_and_renew_failures` `crates/orbivisor-types/src/alert.rs::certificate_and_drift_conditions` | 시험 |
| CLI는 비밀을 인자로 받지 않고 같은 API를 쓴다 | `crates/orbivisorctl/src/cert.rs::cert` `crates/orbivisorctl/src/cert.rs::secret` `crates/orbivisorctl/src/cert.rs::certificate_body` `crates/orbivisorctl/src/client.rs::wait_task` `crates/orbivisorctl/src/cert.rs::DnsAddArgs` | `crates/orbivisorctl/src/cert.rs::bodies_carry_only_what_was_given` `crates/orbivisorctl/src/cert.rs::rows_per_node` `crates/orbivisorctl/src/cert.rs::renew_reports_the_tasks` | 시험 |
| 웹은 막히는 스펙을 보내지 않고 리스너가 없는 노드를 미리 알린다 | `web/src/certs/create/cert.tsx::certProblems` `web/src/certs/create/cert.tsx::similarCert` `web/src/certs/create/account.tsx::QuickAccount` `web/src/certs/create/dns.tsx::QuickDns` `web/src/certs/api.ts::http01Missing` `web/src/certs/CertificatesPage.tsx::CertificatesPage` `web/src/certs/create/cert.tsx::certRequest` `crates/orbivisorctl/src/cert.rs::certificate_body` `web/src/certs/CertificatesPage.tsx::IssuedCells` `web/src/certs/create/cert.tsx::certSpec` `web/src/layout/nav.ts::GROUPS` | `web/src/certs/CertificatesPage.test.tsx` `web/src/certs/create/requests.test.ts` | 시험 |
| Terraform과 매니페스트로도 같은 인증서를 다룬다 | `crates/orbivisor-api/src/declarative/kinds/certificate.rs::CertificateAdapter` `terraform/internal/resources/kinds.go` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::acme_kinds_keep_secrets_out_and_round_trip` `terraform/internal/provider/acc_test.go::TestAccCertificate` | 시험 |
| ACME 계정과 DNS 공급자도 매니페스트로 다룬다 | `crates/orbivisor-api/src/declarative/kinds/acme_account.rs::AccountAdapter` `crates/orbivisor-api/src/declarative/kinds/acme_dns.rs::DnsAdapter` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::acme_kinds_keep_secrets_out_and_round_trip` | 시험 |

## 확인 메모

- **계보** — 계획 195에서 S3 전용 공유 인증서를 추가했다. 계획 201에서 관리 화면은 루트 `cluster.admin`으로 제한했다. 인증서 조회 API에는 `cluster.read`를 쓴다.
- **남은 의문** — 결함 의심 `Q-2063`. 작성기에 S3 선택지가 없다. S3용 공유 인증서에서 비슷하게 만들기를 선택하면 `similarCert`가 설치 대상을 API로 바꾸는 현상을 모의 재현했다. 사용 중인 S3 이름을 유지하면 API용 중복 검사에서 거절될 수 있다(`web/src/certs/create/cert.tsx::certSpec`, `web/src/certs/create/cert.tsx::similarCert`, `web/src/certs/create/cert.tsx::certRequest`, `crates/orbivisor-api/src/acme/api.rs::check_certificate`). 게이트웨이 편집 화면의 기존 인증서 선택은 `s3-gateway`의 `Q-2057`에서 다룬다.
- **시험이 없는 시나리오** — S3 기능 미지원과 노드별 범위, DNS-01의 게이트웨이 미등록, S3 참조 삭제와 설치 대상 변경, CLI와 웹에서 직접 고를 수 있는 설치 대상의 범위는 코드로 확인했다.
- **439f0bb0 대조** — RFC 2136 서버와 API 서버 지정 조건을 반영했다. CLI 인자와 본문 변환을 대조했다. 외부 DNS 갱신은 미실행이다.

- **369fe894 대조** — `crates/orbivisor-api/src/acme/renewer.rs::shared_runner`는 위트니스를 계속 제외한다. 후보를 고르는 규칙만 확인했으며 실제 임시 리더에서 인증서 주문을 실행하지 않았다. 인계는 `raft-voters`에 있다.

- **계보**: 설계 `docs/superpowers/specs/2026-11-25-declarative-design.md`(계획 73) §11과 스테이지 4 보고가 계정·주문·도전·갱신·끼우기·만료 경보를 정했고, 뒤이은 리뷰
  둘이 노드마다의 실패 수, 일련번호를 담은 키 파일, 칸 잡기, 같은 TXT 이름의 주문 나누기, 다시 묻기 표시를 더했다. 계획 74가 훅 디렉터리의 이름을 바꿨다.
- **실기 미확인의 근거**: `docs/guide/cluster.md` "API 인증서(ACME)"의 "한계"와 `docs/architecture.md`의 "계획 73(선언형 운영)에서 확인하지 못한 것"이 실제 Let's Encrypt·ZeroSSL·
  Google과 실제 Cloudflare·Route 53·PowerDNS를 시험하지 않았고 스테이징 손 확인의 결과도 없다고 적었다. `docs/superpowers/plans/2026-11-25-plan73-declarative.md`의 실기 기록은
  Pebble 인증서도 실험실에서 돌리지 않았다고 적었다(GitHub 작업이 맡음). HTTP-01의 스스로 확인은 설계 스테이지 4 보고가 Pebble 시험에서 끈다고 적었다. CA와 주고받는 흐름과 그
  DNS 공급자를 쓰는 요구사항에만 붙였다.
- **문서와 코드의 차이**:
  - `docs/architecture.md`(API 인증서) — 노드마다 ACME 키가 `{data_dir}/pki/acme/{id}.key`에 있다 — 코드는 `{id}.{일련번호}.key`이고 옛 꼴은 지울 때만 안다
    (`crates/orbivisor-api/src/acme/order.rs::key_path`). `docs/guide/cluster.md`는 코드와 같다.
  - `docs/architecture.md`(포트 80 리스너) — 초당 100 한도 — 코드는 도전 요청에는 걸지 않는다(`crates/orbivisor-api/src/acme/http01.rs::serve_one`). `docs/guide/cluster.md`는 코드와 같다.
  - `docs/guide/cluster.md` "인증서" — 지운 인증서의 키 파일은 각 노드가 한 시간 뒤에 지운다 — 코드는 파일을 쓴 때부터 한 시간을 재므로, 받은 지 오래된 인증서를 지우면 곧
    지운다(`crates/orbivisor-api/src/acme/install.rs::remove_deleted_keys`).
  - 설계 스테이지 4 보고 — Route 53은 UPSERT로 쓰고 지운 인증서의 키 파일은 지우지 않는다 — 지금은 읽은 묶음을 DELETE하고 고친 것을 CREATE하며 키 파일도 지운다(뒤 리뷰가 바꿈).
  - 설계 §11.5 — 짝이 맞지 않거나 이 노드 이름이 빠졌으면 끼우지 않고 status `nodes[id].error`에 적는다 — 코드는 짝만 보고 로그에만 경고한다(스테이지 보고가 status를 쓰지 않은 까닭을 적었다).
  - 설계 §11.2 — 키는 없거나 키 종류가 바뀌었을 때만 만든다 — 코드는 주문마다 새 키를 만든다(`crates/orbivisor-api/src/acme/order.rs::issue`).
  - `CertificatePatch`의 설명(API 문서에 실린다)과 `crates/orbivisor-api/src/declarative/kinds/certificate.rs`의 주석 — 도전이 바뀌면 리더가 다음 틱에 다시 받는다 — 코드는 받은 것이 없음·
    이름·키 종류·`renew_at`만 본다(`crates/orbivisor-api/src/acme/renewer.rs::need`). 설계 §11.2의 할 일 목록은 코드와 같다.
  - `docs/guide/cluster.md` "만료 경보"와 "한계"가 인증서 경보 조건은 CLI 경보 명령과 웹 규칙 폼에 아직 없다고 한 것은 `D-1090`이다(`web/src/rules/RuleTree.tsx::AlertLeafFields`,
    `crates/orbivisor-types/src/alert/expr.rs::parse`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인):
  - ACME를 모르는 노드가 있으면 만들거나 바꾸지 않는다: "옛 노드가 있을 때 인증서 경보 규칙", "옛 노드가 있을 때의 리더"
  - 읽기는 cluster.read, 쓰기는 cluster.admin이다: "목록의 꼴"의 `revision`
  - 저장한 비밀은 다시 보이지 않는다: "watch로 받는 이벤트"
  - 계정을 만들면 서버가 만든 키로 CA에 등록한다: "CA가 답하지 않거나 막는다"(문제 문서의 갈래만 `crates/orbivisor-api/src/acme/client.rs::problem_documents_map_to_errors`가 본다), "등록에 성공한다"의 `registered_at`·`terms`·감사 설명, "디렉터리의 꼴"의 빈 `eab`
    칸, "사내 CA의 루트"의 그 루트만 믿는 것
  - 쓰는 인증서가 있는 계정과 공급자는 지우지 않는다: "쓰지 않는 계정", "인증서를 지운다", "쓰는 계정과 공급자"의 메시지에 든 인증서 이름
  - DNS 공급자는 다섯 갈래이고 저장하기 전에 꼴을 검사한다: "전파 기다림의 범위", "서버 주소와 기본값", "공급자를 바꾼다", "비밀이 base64가 아니다"의
    오류 코드(시험은 400만 본다)
  - 인증서 스펙은 CA에 묻기 전에 검사한다: "이름의 수와 갱신 날"의 이름 수, "없는 참조와 만들 수 없는 키"의 없는 DNS 공급자
  - HTTP-01 인증서는 설치 대상에 따라 응답할 곳을 확인한다: "없는 노드를 골랐다"
  - 리더가 60초마다 받을 인증서를 골라 주문 Task를 만든다: "도전 방식만 바꾼다"
  - 한 칸의 주문은 하나만 돈다: "지금 갱신을 두 번 누른다"의 물러서기를 지우지 않는 것, "끝난 Task가 잡아 둔 칸"의 Task가 끝난 경우
  - 지금 갱신은 물러서기를 지우고 곧 주문한다: "덮는 노드가 여럿이다", "주문할 노드가 없다"
  - 노드마다 인증서의 키는 그 노드에만, 공유 인증서의 키는 클러스터에 둔다: "받은 결과를 남긴다", "공유 인증서를 받을 노드"의 리더가 위트니스인
    경우(자동 선거는 꺼져 있지만 기록 인계 중에 위트니스가 잠시 리더가 될 수 있다 — `crates/orbivisor-cluster/src/bridge.rs::run_witness`)
  - 포트 80 리스너는 도전 답과 https 넘기기만 한다: "한도"의 431·503 응답과 답 없이 끊기, "그 밖의 경로"의 `Host`가 없을 때, "포트가 겹친다"
  - DNS-01은 TXT가 권한 서버에 보인 뒤 CA에 알린다: "묻는 서버"의 NS 찾기, "퍼지지 않는다", "맡은 영역 밖으로 이어지는 CNAME", 검증 뒤 TXT를 지우는 것과 CNAME을 따라가는 것
  - DNS 공급자에서 우리 값만 더하고 뺀다: "그 사이 Route 53의 값이 바뀌었다", "영역을 정해 준 공급자"의 영역 id와 SOA로 찾기
  - 훅은 검사를 지난 파일만 비운 환경에서 부른다: 파일의 주인과 실행 권한 검사, 60초 한도, "훅이 실패한다"의 4 KiB와 debug 로그
  - 실패한 주문은 물러섰다가 다시 한다: "CA가 끝내지 않는다", CA의 `Retry-After`를 따르는 것
  - 갱신할 때는 CA의 갱신 창을 따른다: "창을 다시 묻는다"의 `renew_at` 다시 정하기와 한 시간 뒤 다시 묻기, "수명보다 긴 날 수"의 `error`
  - 노드는 살아 있는 인증서를 이름으로 골라 낸다: "키가 없거나 맞지 않는다"의 짝이 맞지 않는 것, SNI 이름을 보내지 않은 연결(시험은 다른 루트로 검증이
    실패하는 것만 본다)
  - 근거가 `코드`인 요구사항에도 일부만 보는 시험이 있다: "만료 조건은 노드가 낼 인증서 가운데 가장 이른 만료를 본다"에서 인증서가 하나인 때의 만료는 시험이 본다(`crates/orbivisor-api/tests/alerts.rs::certificate_alerts_follow_expiry_and_renew_failures`,
    `crates/orbivisor-types/src/alert.rs::certificate_and_drift_conditions`), 여럿 가운데 가장 이른 것을 고르는 것은 시험이 없다. 공개 리스너의 인증서를 보는 것, "읽을 인증서가 없다", "30일 남은 노드 인증서"의 값도 시험이 없다
  - CLI는 비밀을 인자로 받지 않고 같은 API를 쓴다: "비밀을 받는 길", "계정과 공급자", "지금 갱신"의 `--wait`
  - Terraform과 매니페스트로도 같은 인증서를 다룬다: "노드를 이름으로 적는다"
  - ACME 계정과 DNS 공급자도 매니페스트로 다룬다: "새 계정"의 적용(시험은 미리 확인까지만 본다), "공급자의 갈래를 바꾼다"의 옛 칸이 남지 않는 것(시험은 `update` 하나만 본다)
- **다루지 않는 것**:
  - 관리자 인증서(`[api] tls_cert`)와 `api_names` 인증서의 차례, 끼울 것이 없을 때 돌아가기, 만료된 뒤 바꾸기 — `api-availability`
  - 내부 노드 인증서의 발급과 클러스터 CA — `cluster-membership`
  - 경보 규칙을 저장할 때의 검사 차례, 평가·지연·보내기 — `alert-rules`·`alerts`, 기본 만료 규칙 `default-certificate-expiring` — `alert-defaults`
  - `PATCH /settings`의 공통 규칙 — `cluster-settings`, 새 훅 디렉터리를 모든 노드가 새 배치일 때만 받는 것 — `node-layout`
  - Task의 줄·조회·재시작으로 끊긴 Task의 공통 처리 — `tasks`, 이벤트를 보낼 대상과 재구독 — `watch-stream`
  - `AcmeAccount`·`AcmeDns`·`Certificate`를 적용하는 공통 틀 — `declarative-apply`, 선언한 칸의 비교와 비밀 참조, 계획의 비밀 가리기 — `declarative-compare`, 내보내기와
    `/manifests` 읽기·지우기 — `manifest-export`
  - 설정 이력에서 비밀을 가리고 되돌리는 것 — `config-history`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1681`(`declarative-compare`): 비밀 칸을 적지 않은 매니페스트가 DNS 공급자의 비밀을 보낼 곳만 바꾸면 막히지 않는다.
  - 결함 의심: 덮는 노드에서 뺀 노드가 옛 인증서를 만료될 때까지 계속 낸다. 지금 동작 — `per_node` 인증서의 `scope.nodes`에서 노드를 빼도 `status.nodes`의 그 노드 칸은 남고, 끼울 것을 고를
    때는 범위를 보지 않고 그 칸만 본다. 갱신은 덮는 노드에만 하므로 그 인증서는 갱신되지 않는다. 의심하는 까닭 — `install.rs`의 주석과 설계 §11.5는 "이 노드를 덮는" 인증서만 끼운다고
    한다. 앵커 — `crates/orbivisor-api/src/acme/install.rs::installable`, `crates/orbivisor-api/src/acme/renewer.rs::due`.
  - 결함 의심: DNS 공급자에 넣다가 도중에 실패하면 이미 넣은 TXT가 남는다. 지금 동작 — `rfc2136`과 `hook`은 값을 하나씩 넣다가 뒤 값이 실패하면 앞 값을 지우지 않고 오류를 돌려주고,
    Route 53은 바꾼 뒤 `INSYNC` 기다림이 2분을 넘기면 넣은 값을 둔 채 실패한다. 주문은 넣기에 성공한 이름만 치운다. 재시작으로 끊긴 주문을 이으면 같은
    값을 다시 넣고 값으로 지우므로 대개 치워지지만, 새 주문이 되거나 그 이름의 검증이 이미 끝났거나 레코드 id로 지우는 Cloudflare이면 남는다. 의심하는 까닭 — 같은 자리에서 Cloudflare는 넣은 것을 지우고 실패한다. 앵커 — `crates/orbivisor-api/src/acme/dns/mod.rs::Provider`, `crates/orbivisor-api/src/acme/dns/route53.rs::Route53`,
    `crates/orbivisor-api/src/acme/order.rs::prepare`.
  - 결함 의심: `[api] tls_cert`를 쓰는 노드에서는 지운 인증서의 키 파일이 남는다. 지금 동작 — 키 파일 치우기는 API 인증서를 맞추는 작업 안에서만 하고 그 작업은 `tls_cert`가 없을 때만 뜬다.
    노드마다 주문은 `tls_cert`와 상관없이 돈다. 의심하는 까닭 — 안내서는 각 노드가 지운다고 한다. 앵커 — `crates/orbivisord/src/member.rs::Services`,
    `crates/orbivisor-api/src/acme/install.rs::remove_deleted_keys`.
  - 결함 의심(낮음): 범위를 `per_node`에서 `shared`로 바꾸면 `cert list`가 공유 인증서를 보이지 않는다. 지금 동작 — 범위를 바꿔도 `status.nodes`가 남고, CLI는 그 칸이 비었을 때만 `shared`를
    본다. 의심하는 까닭 — 웹은 둘을 모두 보인다. 앵커 — `crates/orbivisorctl/src/cert.rs::rows`, `web/src/certs/api.ts::issued`.
  - 결함 의심(낮음): 계정의 `email`을 `null`로 지워도 CA 쪽 연락처는 남는다. 지금 동작 — 연락처를 맞추는 요청은 `email`이 있을 때만 보낸다. 의심하는 까닭 — `AccountPatch`의 설명은 `null`이면
    연락처를 지운다고 한다. 앵커 — `crates/orbivisor-api/src/acme/api.rs::register`.
  - 결함 의심(낮음): 이름을 바꾼 뒤 남은 주문을 이으면 한 번 실패한다. 지금 동작 — 재시작으로 끊긴 주문과 CA와의 HTTP 오류로 실패한 주문이 남는데, 그 주문이 지금 이름과 같은지 보지 않고 잇고, CSR은 새 이름으로 만든다. CA가 이를 거절하면 물러선 뒤 새
    주문을 낸다. 의심하는 까닭 — 이름이 바뀌면 다시 받는 것은 새 이름을 위한 것이다. 앵커 — `crates/orbivisor-api/src/acme/order.rs::open_order`,
    `crates/orbivisor-api/src/acme/order.rs::note_failure`.
  - 결함 의심(낮음): `renew`를 `days_before`로 바꾸거나 날 수를 고쳐도 이미 받은 인증서에는 듣지 않는다. 지금 동작 — `renew_at`은 받을 때와 갱신 창이 바뀌었을 때만 정하고, 창은 `renew`가
    `ari`일 때만 다시 묻는다. 바꾼 값은 다음에 받을 때부터 쓴다. 의심하는 까닭 — 날 수를 늘려 앞당기려 해도 이번 갱신은 그대로이고, API도 안내서도 이를 알리지 않는다. 앵커 —
    `crates/orbivisor-api/src/acme/renewer.rs::need`, `crates/orbivisor-api/src/acme/renewer.rs::refresh_ari`.
  - 결함 의심(낮음): `dns01` 인증서는 `scope.nodes`에 없는 노드의 id를 적어도 받는다. 지금 동작 — 없는 노드인지는 `http01`일 때만 본다. 덮는 노드가 없으면 리더가 주문을 만들지 않고 오류도 남기지
    않으며, 지금 갱신만 409 `no_node`다. 의심하는 까닭 — 같은 칸을 `http01`에서는 400으로 거절한다. 앵커 — `crates/orbivisor-api/src/acme/api.rs::check_certificate`.
  - 결함 의심(낮음): 웹의 비슷하게 만들기가 옮기지 못하는 칸을 알리지 않고 버린다. 지금 동작 — 고른 노드, `renew`, `preferred_chain`, `install`, `precheck`가 빠져, 노드를 고른 인증서를 본뜨면
    모든 노드를 덮는 인증서가 된다. 의심하는 까닭 — 안내서는 작성기에 이 칸(`precheck` 말고)이 없다고 하지만 본뜰 때 빠진다고는 알리지 않는다. 앵커 — `web/src/certs/create/cert.tsx::similarCert`.
  - 결함 의심(낮음): 웹 작성기의 이름 미리 보기가 `{node_address}`를 포트까지 넣어 펼친다. 지금 동작 — 노드의 `address`를 그대로 넣는다. 의심하는 까닭 — 서버는 포트를 떼고 펼치므로 보이는
    이름과 받는 이름이 다르다. 앵커 — `web/src/certs/create/cert.tsx::expand`, `crates/orbivisor-api/src/acme/mod.rs::node_address`.
  - 의문(낮음): 지우기 셋은 `acme`를 모르는 노드가 있어도 된다. `crates/orbivisor-api/src/acme/api.rs`의 모듈 주석은 모든 쓰기가 기능을 요구한다고 하고, 안내서와 설계 §13도
    예외를 적지 않았다. 지우기는 옛 노드가 풀지 못할 새 값을 쓰지 않으므로 일부러 뺀 것인지 정하지 못했다.
  - 의문(낮음): 계정 만들기는 이름이 겹치는지 보기 전에 CA에 등록하므로, 이름이 겹쳐 실패하면 쓰지 않는 계정이 CA에 남는다(`crates/orbivisor-api/src/acme/api.rs::create_account`).
- **증분 근거** — 연결·삭제 제한은 모의 API 시험, 주문 주기의 후보 제거와 조회 실패는 코드로 확인했다. 외부 CA 발급은 실행하지 않았다.
- **안내 차이** — `D-1431`. CLI와 미발급 화면은 연결한 뒤 주문한다고 안내한다. 리더가 연결을 기다리는 도전은 HTTP-01뿐이다.
