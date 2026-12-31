# api-availability

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 46, 48, 73, 100, 171, 195 · 안내서 `docs/guide/cluster.md#앞단-프록시와-vip-api-가용성`

## Purpose

모든 노드가 같은 API를 열므로, 로드 밸런서나 VIP를 앞에 두면 노드 하나가 죽어도 API가 이어진다. 이 capability는 그 앞단이 기대는 것을
다룬다: 노드마다의 헬스 체크, 앞단이 부를 API 노드의 역할과 목록, 믿는 프록시와 허용 출처, 앞단 이름을 담은 API 인증서, 그리고 로드 밸런서
없이 노드 사이를 옮겨 다니는 내장 VIP. 앞단을 두는 운영자와 노드 밖에 웹 포털을 띄우는 사람이 쓴다.

## Requirements

### Requirement: 헬스 체크는 준비 조건을 모두 지난 노드만 200으로 답한다

API는 `GET /health`를 받으면 이 노드의 과반수·적용 지연·HA 리스·실행기·유지보수·`api` 역할을 확인해, 모두 지나면 200과 `status` `ok`로,
하나라도 실패하면 503과 `status` `unavailable`로 답하고 실패한 확인을 `failed`에 담아야 한다(SHALL).

#### Scenario: 건강한 API 노드

- **GIVEN** 노드가 리더를 알고, HA 강제 차단을 쓰지 않고, 유지보수가 아니고, 역할이 기본이다
- **WHEN** 로그인한 사용자가 `GET /health`나 `GET /health?ready`를 부른다
- **THEN** 200이고 `status`는 `ok`, `quorum`은 `true`, `lease`는 `none`, `runtimes`는 `ok`, `maintenance`는 `false`, `api`는 `true`, `failed`는
  빈 배열이다
- **AND** `node`는 이 노드의 id이고 `leader`는 이 노드가 아는 리더의 id다

#### Scenario: 유지보수 중인 노드

- **WHEN** 노드를 유지보수로 바꾼 뒤 헬스 체크를 부른다
- **THEN** 503이고 `failed`는 `["maintenance"]`다
- **AND** 유지보수를 끝내면 다시 200이다

#### Scenario: HA 강제 차단을 쓰는 노드의 리스가 끊겼다

- **GIVEN** 노드가 HA 강제 차단을 쓰고 리스가 fresh가 아니다
- **WHEN** 헬스 체크를 부른다
- **THEN** 503이고 `lease`는 `expired`, `failed`는 `["lease"]`다
- **AND** 리스가 다시 fresh가 되면 200이고 `lease`는 `fresh`다

#### Scenario: 여러 확인이 함께 실패한다

- **GIVEN** 노드가 유지보수 중이고 `api` 역할도 없다
- **WHEN** 헬스 체크를 부른다
- **THEN** 503이고 `failed`는 `maintenance`, `role` 차례로 둘 다 담는다

#### Scenario: Node 기록이 아직 없는 노드

- **GIVEN** 저장소에 이 노드의 Node 리소스가 없다
- **WHEN** 로그인한 사용자가 헬스 체크를 부른다
- **THEN** 503이고 `api`는 `false`, `failed`에 `role`이 있다

### Requirement: 과반수와 적용 지연은 5초를 문턱으로 본다

API는 리더를 모르거나, 자기가 리더인데 과반수의 답이 5초 넘게 없거나, 관찰 노드인데 붙은 노드의 진행이 5초 넘게 오지 않으면 `quorum`을, 이 노드가
받은 로그(관찰 노드는 붙은 노드와 리더가 알린 적용 인덱스 가운데 큰 것까지)를 5초 넘게 적용하지 못했으면 `apply_lag`를 실패로 봐야 한다(SHALL).

#### Scenario: 과반수와 끊긴 리더

- **GIVEN** 노드 3대 가운데 리더가 나머지와 끊겼다
- **WHEN** 과반수의 마지막 답에서 5초가 지난다
- **THEN** 그 노드는 여전히 자기를 리더로 알지만 헬스 체크는 503이고 `failed`에 `quorum`이 있다

#### Scenario: 관찰 노드

- **GIVEN** 투표하지 않는 관찰 노드가 투표 멤버의 로그를 따른다
- **WHEN** 붙은 노드의 진행이 5초 안에 왔고 리더를 안다
- **THEN** 헬스 체크는 200이고 `quorum`은 `true`다
- **AND** 투표 멤버들과 끊기면 503이고 `failed`는 `["quorum"]`이 된다

#### Scenario: 적용이 밀린 노드

- **GIVEN** 이 노드의 로그에 있는 엔트리 하나가 처음 본 때부터 6초째 적용되지 않았다
- **WHEN** 헬스 체크를 부른다
- **THEN** 503이고 `failed`에 `apply_lag`가 있으며, 로그인한 요청의 `apply_lag_ms`는 6000쯤이다
- **AND** 그 엔트리까지 적용되면 지연은 0부터 다시 잰다

### Requirement: 느린 core·api 실행기는 다음 확인까지 준비되지 않은 것으로 본다

노드는 10초마다(systemd의 `WATCHDOG_USEC`이 있으면 그 1/3, 1~10초) 실행기에 빈 작업을 돌려 보고, 마지막 회차에 `core`나 `api`가 2초(간격의
절반이 더 짧으면 그 시간) 안에 답하지 않았으면 다음 회차까지 헬스 체크를 `runtimes` 실패로 답해야 한다(SHALL).

#### Scenario: api 실행기가 늦었다

- **GIVEN** 마지막 확인에서 `api`와 `work`가 늦었다
- **WHEN** 헬스 체크를 부른다
- **THEN** 503이고 `runtimes`는 `slow`, `failed`는 `["runtimes"]`다

#### Scenario: work만 늦었다

- **GIVEN** 마지막 확인에서 `work`만 늦었다
- **WHEN** 헬스 체크를 부른다
- **THEN** 200이고 `runtimes`는 `ok`다

### Requirement: live 확인은 프로세스가 답하는지만 본다

API는 `GET /health?live`에 준비 조건과 상관없이 200과 빈 `failed`로 답해야 한다(SHALL).

#### Scenario: 준비되지 않은 노드의 live

- **GIVEN** 노드가 유지보수 중이다
- **WHEN** 로그인한 사용자가 `GET /health?live`를 부른다
- **THEN** 200이고 `failed`는 빈 배열이며 `maintenance`는 `true`로 보인다

#### Scenario: live와 ready를 함께 적었다

- **WHEN** 유지보수 중인 노드에 `GET /health?live&ready`를 부른다
- **THEN** `ready`가 이겨 503이다

#### Scenario: 저장소를 읽지 못한다

- **GIVEN** 노드의 저장소에서 Node 리소스를 읽는 것이 실패한다
- **WHEN** `GET /health?live`를 부른다
- **THEN** 200이다
- **AND** `GET /health`는 헬스 체크의 모양이 아니라 500 `internal` 오류로 답한다

#### Scenario: 최소 리비전을 붙인 요청

- **WHEN** 로그인한 사용자가 `Orbivisor-Min-Revision: soon`을 붙여 `GET /health`나 `GET /health?live`를 부른다
- **THEN** 숫자가 아니므로 400이다
- **AND** 이 노드가 5초 안에 따라잡지 못한 리비전이면 `?live`도 503 `revision_unavailable`이다
- **AND** 로그인하지 않은 요청은 이 헤더 때문에 오류를 받지 않는다

### Requirement: 헬스 체크는 인증 없이 받고 내부 정보를 감춘다

API는 로그인하지 않은 `GET /health`를 받아 `status`와 `failed`만 답하고, 세션이나 토큰으로 로그인한 요청에만 나머지 칸을 답해야 한다(SHALL).

#### Scenario: 로그인하지 않은 앞단

- **WHEN** 자격 증명 없이 유지보수 중인 노드의 `GET /health`를 부른다
- **THEN** 503이고 본문은 `{"status": "unavailable", "failed": ["maintenance"]}`뿐이다

#### Scenario: 틀린 토큰

- **WHEN** 없는 API 토큰으로 `GET /health?live`를 부른다
- **THEN** 401이 아니라 200이고 본문은 `{"status": "ok", "failed": []}`다

### Requirement: 역할을 정하지 않은 노드는 위트니스가 아니면 API 노드다

노드의 `spec.roles`가 없으면 위트니스가 아닌 노드는 `api` 역할로, 위트니스는 역할이 없는 것으로 봐야 한다(SHALL).

#### Scenario: 기본 역할

- **GIVEN** `spec.roles`가 없는 일반 노드와 위트니스가 있다
- **WHEN** 두 노드의 역할을 본다
- **THEN** 일반 노드는 `api` 노드이고 위트니스는 아니다
- **AND** 저장된 일반 노드의 `spec`에는 `roles` 칸이 없다

#### Scenario: 역할을 비운 노드

- **WHEN** 노드의 `spec.roles`를 빈 배열로 바꾼다
- **THEN** 헬스 체크는 503이고 `api`는 `false`, `failed`는 `["role"]`이다
- **AND** `GET /health?live`는 200이다

### Requirement: 역할은 모든 노드가 알 때만, 위트니스가 아닌 노드에만 준다

API는 `PUT /nodes/{key}`의 `spec.roles`에 값이 있을 때 모르는 역할이나 위트니스의 `api`이면 400으로, `node-roles` 기능을 알리지 않은 노드가
하나라도 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 위트니스에 api 역할

- **WHEN** 위트니스 `wit`의 `spec.roles`를 `["api"]`로 바꾼다
- **THEN** 400이다
- **AND** 빈 배열로 바꾸는 것은 200이다

#### Scenario: 역할을 모르는 노드가 있다

- **GIVEN** `node-roles`를 알리지 않은 노드 `old`가 있다
- **WHEN** 관리자가 `node1`의 `spec.roles`를 `["api"]`로 바꾼다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `null`로 바꿔 기본 역할로 되돌리는 것은 200이다

#### Scenario: 겹친 역할과 되돌리기

- **WHEN** `spec.roles`를 `["api", "api"]`로 바꾼다
- **THEN** 200이고 저장된 값은 `["api"]`다
- **AND** `null`로 바꾸면 200이고 `spec`에서 `roles`가 사라져 기본 역할로 돌아간다

#### Scenario: 모르는 역할

- **WHEN** `spec.roles`를 `["observer"]`로 바꾼다
- **THEN** 400이다

### Requirement: API 노드 목록은 api 역할 노드의 주소를 이름 순으로 준다

API는 루트의 `cluster.read`가 있는 요청의 `GET /cluster/api-endpoints`에 `api` 역할인 노드마다 `name`, `address`(`host:port`), `zone`(노드 레이블
`zone`, 없으면 `null`)을 이름 순으로 답해야 한다(SHALL).

#### Scenario: 위트니스가 있는 클러스터

- **GIVEN** 노드 `node0`·`node1`과 위트니스 `wit`가 있고 레이블이 없다
- **WHEN** 내장 `viewer` 역할의 사용자가 목록을 부른다
- **THEN** 200이고 `items`는 `node0`, `node1` 둘이며 `zone`은 모두 `null`이다

#### Scenario: 레이블과 역할을 바꾼 뒤

- **WHEN** `node0`의 역할을 비우고 `node1`에 레이블 `zone=rack-a`를 붙인 뒤 목록을 부른다
- **THEN** `items`는 `node1` 하나이고 `zone`은 `rack-a`다

#### Scenario: 로그인하지 않은 요청

- **WHEN** 자격 증명 없이 목록을 부른다
- **THEN** 401이다

#### Scenario: 준비되지 않은 API 노드

- **GIVEN** `api` 역할인 노드가 오프라인이거나 유지보수 중이다
- **WHEN** 목록을 부른다
- **THEN** 그 노드도 목록에 있다(준비되지 않은 노드는 앞단이 헬스 체크로 뺀다)

### Requirement: CLI는 API 노드 목록을 HAProxy 설정 줄로도 낸다

`orbivisorctl cluster api-endpoints`는 API 노드를 `NAME`·`ADDRESS`·`ZONE` 표나 JSON으로 찍고, `-o haproxy`이면 노드마다 클러스터 CA로 노드 인증서를
확인하는 HAProxy `server` 줄을 찍어야 한다(SHALL).

#### Scenario: HAProxy 줄

- **GIVEN** API 노드 `n1`의 주소가 `10.0.0.1:8006`이다
- **WHEN** `orbivisorctl -o haproxy cluster api-endpoints`를 실행한다
- **THEN** `server n1 10.0.0.1:8006 check ssl verify required ca-file /etc/haproxy/orbivisor-ca.pem` 한 줄이 나온다

#### Scenario: zone이 없는 노드의 표

- **WHEN** `zone` 레이블이 없는 노드를 표로 찍는다
- **THEN** `ZONE` 칸은 `-`다

#### Scenario: 다른 명령에 haproxy 출력을 준다

- **WHEN** `orbivisorctl -o haproxy node list`를 실행한다
- **THEN** 요청을 보내지 않고 `-o haproxy is only for` 로 시작하는 오류로 끝난다

### Requirement: CLI는 노드의 역할만 바꾼다

`orbivisorctl node roles <NODE> <ROLES>`는 노드를 읽어 레이블과 나머지 `spec`은 그대로 두고 `roles`만 `api`는 `["api"]`, `none`은 `[]`, `default`는
`null`로 바꿔 읽은 `revision`을 `If-Match`로 붙여 다시 써야 한다(SHALL).

#### Scenario: 앞단에서 빼기

- **WHEN** `orbivisorctl node roles n1 none`을 실행한다
- **THEN** `PUT /nodes/n1`의 `spec.roles`는 `[]`이고 `node n1: roles none`을 찍는다

#### Scenario: 모르는 값

- **WHEN** `orbivisorctl node roles n1 web`을 실행한다
- **THEN** 요청을 보내지 않고 `use api, none or default`가 든 오류로 끝난다

### Requirement: 클라이언트 주소는 믿는 프록시가 적은 것만 믿는다

API는 연결 주소가 노드 설정 `[api] trusted_proxies`에 들 때만 `X-Forwarded-For`를 오른쪽부터 보아 믿지 않는 첫 주소를 클라이언트 주소로 쓰고,
아니면 헤더를 무시하고 연결 주소를 써야 한다(SHALL).

#### Scenario: 믿는 프록시를 지난 요청

- **GIVEN** `trusted_proxies`가 `["127.0.0.0/8"]`이고 프록시가 127.0.0.1에서 붙는다
- **WHEN** `X-Forwarded-For: 198.51.100.1, 203.0.113.7`로 틀린 비밀번호의 로그인을 보낸다
- **THEN** 감사 로그의 주소와 로그인 시도 제한이 세는 주소는 `203.0.113.7`이다(클라이언트가 지어낸 왼쪽 항목은 믿지 않는다)
- **AND** 그 주소가 막혀도 같은 프록시 뒤의 `203.0.113.8`은 로그인된다

#### Scenario: 믿는 프록시를 적지 않은 노드

- **GIVEN** `trusted_proxies`가 비어 있다
- **WHEN** 같은 헤더로 127.0.0.1에서 요청한다
- **THEN** 클라이언트 주소는 `127.0.0.1`이다

#### Scenario: 헤더 전체가 믿는 프록시이거나 읽지 못한다

- **GIVEN** 믿는 범위가 `10.0.0.0/8`이고 연결 주소는 `10.0.0.2`다
- **WHEN** 헤더가 `10.0.0.7, 10.0.0.8`이다
- **THEN** 클라이언트 주소는 맨 왼쪽 `10.0.0.7`이다
- **AND** 헤더가 `203.0.113.7, garbage, 10.0.0.9`이면 읽지 못한 항목의 바로 오른쪽 `10.0.0.9`다

#### Scenario: 잘못 적은 프록시

- **WHEN** `trusted_proxies`에 `10.0.0.1/8`이나 `proxy.lan`을 적고 orbivisord를 시작한다
- **THEN** 설정 오류로 시작하지 않는다

### Requirement: 믿는 프록시가 알린 호스트와 scheme으로 자기 출처를 정한다

API는 믿는 프록시가 보낸 요청이면 `X-Forwarded-Host`의 맨 오른쪽 값을 요청의 호스트로, `X-Forwarded-Proto`의 맨 오른쪽 값(`http`·`https`)을
요청의 scheme으로 써서 같은 출처 검사와 OIDC 콜백 주소에 써야 한다(SHALL).

#### Scenario: 프록시 이름의 페이지가 쿠키로 부른다

- **GIVEN** 프록시가 `X-Forwarded-Host: orbivisor.example.com`과 `X-Forwarded-Proto: https`를 붙인다
- **WHEN** `Origin: https://orbivisor.example.com`인 쿠키 요청이 믿는 프록시에서 온다
- **THEN** 같은 출처로 보아 200이다
- **AND** 프록시가 `X-Forwarded-Proto: http`를 알렸으면 403이다

#### Scenario: 믿지 않는 연결

- **WHEN** 같은 헤더의 요청이 믿는 범위 밖에서 온다
- **THEN** 헤더를 무시하므로 403이다

#### Scenario: OIDC 로그인

- **WHEN** 위 헤더로 믿는 프록시를 지나 OIDC 로그인을 시작한다
- **THEN** 로그인 제공자에 보내는 콜백 주소는 `https://orbivisor.example.com`으로 시작한다

#### Scenario: 쓸 수 없는 값을 알린다

- **WHEN** 믿는 프록시가 `X-Forwarded-Host: a.example/x`(호스트와 포트의 글자가 아닌 것)나 `X-Forwarded-Proto: ws`를 붙인다
- **THEN** 앞의 것은 무시해 원래 `Host`를 쓰고, 뒤의 것은 scheme을 알리지 않은 것으로 본다

### Requirement: 허용 출처는 https 출처만 받는다

API는 설정 `web_origins`의 값이 32개를 넘거나, `scheme://host[:port]` 꼴이 아니거나, `https://`가 아니면(`http://`는 `localhost`·`127.0.0.1`·`[::1]`만
된다) 400으로 거절하고, 받은 값은 소문자로 바꾸고 기본 포트를 빼고 겹친 것을 하나로 해 저장해야 한다(SHALL).

#### Scenario: 정규화해 저장한다

- **WHEN** 관리자가 `PATCH /settings`에 `{"web_origins": ["HTTPS://Portal.example.com:443"]}`을 보낸다
- **THEN** 200이고 `spec.web_origins`는 `["https://portal.example.com"]`이다

#### Scenario: 경로가 붙었거나 http다

- **WHEN** `https://portal.example.com/ui`나 `http://10.0.0.1`을 적는다
- **THEN** 400이다
- **AND** 개발용 `http://localhost:5173`은 받는다

#### Scenario: 비운다

- **WHEN** `{"web_origins": []}`을 보낸다
- **THEN** 200이고 `spec`에서 `web_origins`가 사라져 같은 출처만 받는다

### Requirement: 허용 출처의 요청에는 CORS와 다른 사이트에서도 쓰는 쿠키로 답한다

API는 요청의 `Origin`이 같은 출처가 아니면서 `web_origins`에 있으면 그 출처를 허용하는 CORS 헤더로 답하고, 그 출처에서 온 로그인·로그아웃의 세션
쿠키를 `SameSite=None; Secure`로 줘야 한다(SHALL).

#### Scenario: preflight

- **GIVEN** `web_origins`가 `["https://portal.example.com"]`이다
- **WHEN** 그 출처에서 `Access-Control-Request-Method: POST`와 `Access-Control-Request-Headers: content-type`을 붙여 `OPTIONS`를 보낸다
- **THEN** 204이고 `Access-Control-Allow-Origin`은 그 출처, `Access-Control-Allow-Credentials`는 `true`, 허용 메서드는
  `GET, POST, PUT, PATCH, DELETE`, 허용 헤더는 `content-type`, `Access-Control-Max-Age`는 `600`이다

#### Scenario: 포털에서 로그인한다

- **WHEN** 그 출처에서 로그인한다
- **THEN** 세션 쿠키에 `SameSite=None`과 `Secure`가 있고, 그 쿠키로 보낸 다음 요청은 200이다
- **AND** 응답의 `Access-Control-Expose-Headers`는 `orbivisor-revision, orbivisor-task, orbivisor-warning`이다

#### Scenario: 허용하지 않은 출처

- **WHEN** `https://evil.example`에서 preflight를 보낸다
- **THEN** 응답에 `Access-Control-Allow-Origin`이 없다

#### Scenario: 같은 출처의 로그인

- **WHEN** `Origin`이 없거나 같은 출처인 로그인을 보낸다
- **THEN** 세션 쿠키는 `SameSite=Strict`다

### Requirement: 쿠키로 인증한 요청은 같은 출처나 허용 출처에서만 받는다

API는 쿠키로 인증한 요청과 세션 쿠키가 붙은 로그아웃의 `Origin`이 같은 출처도 허용 출처도 아니면, 또는 `web_origins`가 비어 있지 않은데 `Origin` 없는 쓰기나
WebSocket 업그레이드가 `Sec-Fetch-Site`로 다른 사이트에서 왔다고 알리면 403 `cross_origin`으로 거절해야 한다(SHALL).

#### Scenario: 다른 출처의 페이지

- **WHEN** `Origin: https://evil.example`로 유효한 쿠키를 붙여 `POST /auth/logout`을 부른다
- **THEN** 403 `cross_origin`이고 세션은 살아 있다
- **AND** 세션 쿠키가 없는 로그아웃이면 출처를 보지 않고 204다

#### Scenario: API 토큰으로 부른다

- **WHEN** `Authorization: Bearer`로 API 토큰을 붙이고 `Origin: https://evil.example`로 부른다
- **THEN** 출처 때문에 거절하지 않는다

#### Scenario: Origin 없는 다른 사이트의 쓰기

- **GIVEN** `web_origins`에 값이 있다
- **WHEN** `Origin` 없이 `Sec-Fetch-Site: cross-site`로 `PATCH /settings`를 부르거나 `/watch`를 WebSocket으로 연다
- **THEN** 403 `cross_origin`이다
- **AND** `Sec-Fetch-Site`가 `same-origin`·`same-site`·`none`이면 출처 때문에 거절하지 않는다

#### Scenario: 브라우저 밖의 클라이언트

- **GIVEN** `web_origins`에 값이 있다
- **WHEN** `Origin`도 `Sec-Fetch-Site`도 없이 쿠키로 로그인해 `POST /tokens`와 로그아웃을 차례로 부른다
- **THEN** 모두 받는다

#### Scenario: 허용 출처를 쓰지 않는 클러스터

- **GIVEN** `web_origins`가 비어 있다
- **WHEN** `Origin` 없이 `Sec-Fetch-Site: cross-site`로 쿠키 쓰기 요청을 보낸다
- **THEN** 출처 때문에 거절하지 않는다

### Requirement: API 이름은 DNS 이름이나 IP만 받는다

API는 설정 `api_names`의 값이 32개를 넘거나 DNS 이름이나 IP가 아니면(와일드카드, 포트, 대괄호, 숫자로만 된 끝 라벨 포함) 400으로 거절하고,
받은 값은 IP는 표준 표기로, 이름은 소문자로 바꾸고 끝 점을 뺀 뒤 겹친 것을 하나로 해 저장해야 한다(SHALL).

#### Scenario: 이름과 IP를 적는다

- **WHEN** 관리자가 `{"api_names": ["Orbivisor.Example.com", "192.168.0.200"]}`을 보낸다
- **THEN** 200이고 `spec.api_names`는 `["orbivisor.example.com", "192.168.0.200"]`이다

#### Scenario: 와일드카드

- **WHEN** `*.example.com`을 적는다
- **THEN** 400이다

#### Scenario: 관리자가 아니다

- **WHEN** 내장 `viewer`가 `api_names`를 바꾼다
- **THEN** 403이다

#### Scenario: S3 호스트와 관리 이름이 겹친다

- **GIVEN** S3가 `s3.example.com`을 쓴다
- **WHEN** `PATCH /settings`로 `api_names`에 `opl.s3.example.com`을, 또는 `web_origins`에 `https://s3.example.com:8006`을 넣는다
- **THEN** 두 경우 모두 400 `invalid_request`다. 두 목록에서 새로 준 이름이나 출처의 호스트가 S3 호스트와 같거나 그 아래에 있으면 거절한다
- **AND** 다른 도메인이라도 S3 인증서의 이름과 일치하거나 한 레이블 와일드카드가 덮는 이름이면 거절한다. 그 조건에 들지 않는 `opl.example.com`은 허용한다

### Requirement: 노드는 CA 잠금에 맞춰 API 이름을 담은 인증서를 교체한다

노드는 설정 `api_names`가 바뀌면 CA가 열려 있을 때 직접 서명하고 잠겨 있을 때 서명받은 API 인증서를 불러와, 리스너를 멈추지 않고 새 TLS
연결부터 쓰고 노드 간 통신의 인증서는 그대로 둬야 한다(SHALL).

#### Scenario: 이름을 더한다

- **GIVEN** CA가 열려 있고 노드가 `127.0.0.1`을 담은 노드 인증서로 API를 연다
- **WHEN** `api_names`에 `orbivisor.example.com`을 넣는다
- **THEN** 다시 시작하지 않아도 새 연결은 `orbivisor.example.com`과 `127.0.0.1` 둘 다로 인증서 확인을 통과한다
- **AND** 이미 열린 연결은 끊기지 않는다

#### Scenario: 비운다

- **WHEN** `api_names`를 빈 배열로 바꾼다
- **THEN** 노드 인증서로 돌아가 `orbivisor.example.com`의 확인은 실패한다

#### Scenario: 노드를 다시 시작한다

- **GIVEN** CA가 열려 있고 `api_names`에 이름이 있다
- **WHEN** 노드를 다시 시작한다
- **THEN** 리스너를 열기 전에 인증서를 만들어 첫 연결부터 그 이름을 쓴다

#### Scenario: 잠긴 CA에서 저장한 인증서를 쓴다

- **GIVEN** API 이름을 설정했고 CA 개인 키가 잠겨 있다
- **WHEN** 아직 새 이름을 담은 인증서가 없다
- **THEN** 디스크에 저장한 API 인증서가 있으면 그것을 쓰고 없으면 노드 인증서를 쓴다
- **AND** `CertKeeper`는 빠진 이름이 있거나 남은 기간이 60일 미만이면 서명을 요청한다. 관리자가 서명해 저장된 인증서는 갱신 알림 뒤에 적용한다

#### Scenario: CA 교체 중 외부 연결

- **GIVEN** 우선할 관리 인증서나 ACME 인증서가 없고 노드 인증서는 새 CA로 교체했다
- **WHEN** CA 교체가 아직 진행 중이고 이전 API 인증서를 디스크에서 읽을 수 있다
- **THEN** 외부에는 이전 API 인증서를 계속 내보낸다

#### Scenario: 서명하지 못했다

- **WHEN** 인증서를 만들다 실패한다
- **THEN** 쓰던 인증서를 그대로 두고 10초 뒤 다시 한다

### Requirement: API 이름용 인증서로는 노드가 될 수 없다

노드는 `api_names`로 서명하는 API 인증서에 새 키를 쓰고 용도를 서버 인증으로만 하고 노드 id를 담지 않아, 노드 간 통신이 그 인증서를 노드로
받지 않게 해야 한다(SHALL).

#### Scenario: API 인증서로 노드 간 서버에 붙는다

- **GIVEN** 멤버의 노드 인증서 이름으로 만든 API 인증서와 키가 있다
- **WHEN** 그것을 클라이언트 인증서로 써서 다른 노드의 노드 간 서버를 부른다
- **THEN** 거절된다

### Requirement: 관리자 인증서와 ACME 인증서가 API 이름보다 먼저다

노드는 설정 파일 `[api] tls_cert`·`tls_key`가 있으면 API 리스너에 그 인증서만 쓰고, 없으면 이 노드에 끼울 살아 있는 ACME 인증서를, 그것도 없으면
`api_names`로 서명한 인증서나 노드 인증서를 써야 한다(SHALL).

#### Scenario: 관리자 인증서

- **GIVEN** `[api] tls_cert`와 `tls_key`에 사내 CA의 인증서와 키가 있다
- **WHEN** 노드를 시작한다
- **THEN** API는 그 인증서를 그대로 내보이고 `api_names`나 ACME 인증서로 바꾸지 않는다
- **AND** 파일은 시작할 때만 읽어, 도는 중에 파일을 바꿔도 다시 시작해야 새 인증서를 쓴다

#### Scenario: 파일을 읽지 못하거나 하나만 적었다

- **GIVEN** 노드가 클러스터에 들어 있고 위트니스가 아니다
- **WHEN** `tls_key`에 적은 파일이 없는 채로 시작한다
- **THEN** 그 파일 경로가 든 오류로 시작하지 않는다
- **AND** `tls_cert`만 적으면 클러스터에 들었는지와 상관없이 `api.tls_cert and api.tls_key must be given together`로 시작하지 않는다

#### Scenario: ACME 인증서를 지운다

- **GIVEN** 이 노드가 ACME 인증서를 내보이고 있다
- **WHEN** 그 인증서를 지운다
- **THEN** 다시 시작하지 않고 클러스터 CA의 인증서로 돌아간다

#### Scenario: 끼운 ACME 인증서가 만료된다

- **GIVEN** 이 노드가 내보이던 ACME 인증서의 기한이 지났고 끼울 다른 ACME 인증서가 없다
- **WHEN** 노드가 인증서를 다시 맞춘다(설정이나 인증서가 바뀔 때, 바뀐 것이 없으면 한 시간 뒤)
- **THEN** `api_names`로 서명한 인증서나 노드 인증서로 바꾼다

### Requirement: API는 HTTP/2와 HTTP/1.1을 함께 받는다

노드의 API 리스너는 TLS 협상(ALPN)에서 `h2`와 `http/1.1`을 알려 클라이언트가 고른 판으로 답하고, HTTP/2 위에서도 같은 출처 검사와 WebSocket을 HTTP/1.1처럼
다뤄야 한다(SHALL).

#### Scenario: 브라우저가 HTTP/2로 붙는다

- **GIVEN** 클라이언트가 `h2`를 고르고 요청에 `Host` 헤더 없이 `:authority`만 보낸다
- **WHEN** 같은 출처의 `Origin`을 붙여 쿠키로 API를 부른다
- **THEN** 200이고, 다른 출처의 `Origin`이면 403이다

#### Scenario: HTTP/1.1만 아는 클라이언트

- **WHEN** `http/1.1`만 알리는 클라이언트가 붙는다
- **THEN** HTTP/1.1로 답한다

### Requirement: 끝나지 않는 TLS 협상이 다른 연결을 막지 않는다

노드의 API 리스너는 TLS 협상을 연결마다 따로 진행해 10초 안에 끝나지 않은 연결을 끊고, 동시에 256개까지만 협상하며 다 차면 자리가 날 때까지 새 연결을
받지 않고 기다려야 한다(SHALL).

#### Scenario: 협상을 끝내지 않는 클라이언트

- **GIVEN** 클라이언트 하나가 TCP로 붙은 뒤 TLS 협상을 시작하지 않는다
- **WHEN** 다른 클라이언트가 API를 부른다
- **THEN** 기다리지 않고 200을 받는다
- **AND** 앞의 연결은 10초가 지나면 끊긴다

#### Scenario: 협상이 몰린다

- **GIVEN** 협상을 끝내지 않은 연결이 256개다
- **WHEN** 새 클라이언트가 붙는다
- **THEN** 협상 하나가 끝나거나 10초가 지나 끊길 때까지 새 연결을 받지 않는다

### Requirement: VIP 설정은 Linux의 일반 노드에서만 받는다

orbivisord는 `[vip] addresses`에 값이 있을 때 Linux가 아니거나, 위트니스이거나, `interface`가 올바른 인터페이스 이름이 아니거나, 같은 IP가 두 번
있거나, 주소가 VIP로 쓸 수 있는 IPv4가 아니면 설정 오류로 시작하지 않아야 한다(SHALL).

#### Scenario: 올바른 설정

- **WHEN** Linux 노드에 `addresses = ["192.168.0.200/24", "192.168.0.201"]`, `interface = "eth0"`을 적는다
- **THEN** 접두사를 적지 않은 둘째 주소는 `/32`로 받는다

#### Scenario: 잘못된 설정

- **WHEN** `interface`를 빼거나, 위트니스에 `[vip]`을 두거나, `192.168.0.200/24`와 `192.168.0.200/25`를 함께 적는다
- **THEN** 시작하지 않는다

#### Scenario: IPv6나 쓸 수 없는 주소

- **WHEN** `fd00::1/64`, `10.0.0.5/0`, `127.0.0.1/8`, `224.0.0.1/24` 가운데 하나를 적는다
- **THEN** 시작하지 않는다

### Requirement: 리더는 VIP를 가장 적게 가진 노드에 주고 살아 있는 주인은 옮기지 않는다

리더는 관리 VIP마다 주인을 `vip-holder` 기록으로 정하되, 살아 있고 그 VIP를 가질 수 있다고 알리는 주인은 그대로 두고, 그런 주인이 없는 VIP는 그 VIP를
가질 수 있다고 알린 노드 가운데 VIP를 가장 적게 가진 노드(같으면 id가 작은 노드)에 줘야 한다(SHALL).

#### Scenario: 한 게이트웨이에 S3 주소와 관리 VIP가 함께 몰렸다

- **GIVEN** 일반 배정과 대기 중인 이전이 없고 새 리더의 한 리스 대기도 끝났다
- **WHEN** S3 주소를 두 개 이상 적게 가진 다른 노드가 S3 주소를 맡을 수 있는 상태로 20초를 채우고 이동 대상 주소도 맡을 수 있다
- **THEN** 리더는 `orbivisor.io/s3-address` 표시가 있는 주소 중 하나씩 재분배할 수 있다. 이때 기존 관리 VIP는 옮기지 않는다

#### Scenario: VIP 둘과 노드 둘

- **GIVEN** 두 노드가 모두 `10.0.0.1`과 `10.0.0.2`를 가질 수 있다고 알린다
- **WHEN** 리더가 처음 배정한다
- **THEN** 두 VIP의 주인은 서로 다른 노드다

#### Scenario: 노드가 더해진다

- **WHEN** VIP가 없는 셋째 노드가 같은 VIP를 가질 수 있다고 알린다
- **THEN** 두 VIP의 주인은 바뀌지 않는다

#### Scenario: 주인이 그 VIP를 설정에서 뺐다

- **GIVEN** 주인은 살아 있지만 가질 수 있는 VIP 목록에 `10.0.0.1`이 더는 없다
- **WHEN** 리더가 다시 배정한다
- **THEN** `10.0.0.1`은 그것을 가질 수 있는 다른 노드로 간다

#### Scenario: 어느 노드도 그 VIP를 알리지 않는다

- **GIVEN** 모든 노드의 설정에서 `10.0.0.1`을 뺐다
- **WHEN** 리더가 다시 배정한다
- **THEN** `10.0.0.1`의 `vip-holder` 기록은 지워지지 않고 남는다

#### Scenario: 주인을 API로 보려 한다

- **WHEN** `GET /watch?kinds=vip-holder&since=0`을 부른다
- **THEN** 400이다
- **AND** 주인 기록을 읽는 API 경로와 CLI 명령도 없다

### Requirement: 리더는 VIP를 쥐고 있을 수 있는 주인의 리스가 끝나야 옮긴다

리더는 관리 VIP의 주인이 살아 있는 채로 그 VIP를 가질 수 있다고 더는 알리지 않을 때를 빼면, 주인의 마지막 리스 갱신에서 3초가 지나고 자기가 리더로서 배정을 시작한
지 3초가 지나야 VIP를 다른 노드로 옮기고, 옮기는 동안 옛 주인의 갱신을 거부해야 한다(SHALL).

#### Scenario: 주인이 죽는다

- **GIVEN** 노드 `n1`이 `10.0.0.1`의 주인이고 다른 노드도 그 VIP를 가질 수 있다
- **WHEN** `n1`의 갱신이 끊긴다
- **THEN** 마지막 갱신에서 3초가 지나기 전에는 주인이 그대로이고, 그 뒤 다른 노드로 바뀐다
- **AND** 다른 VIP의 주인은 바뀌지 않는다

#### Scenario: 새 리더

- **GIVEN** 새 리더가 `10.0.0.1`의 주인 기록은 보지만 그 주인의 갱신을 아직 받지 못했다
- **WHEN** 다른 노드가 그 VIP를 가질 수 있다고 갱신한다
- **THEN** 배정을 시작한 지 3초가 지나기 전에는 옮기지 않는다

#### Scenario: 옮기는 중인 옛 주인의 갱신

- **GIVEN** 리더가 `n1`의 VIP를 옮기려고 `n1`의 갱신을 막았다
- **WHEN** `n1`이 VIP 리스를 갱신한다
- **THEN** 거부되고 리더가 아는 `n1`의 마지막 갱신 시각은 바뀌지 않는다
- **AND** 옮기는 쓰기의 결과를 모르면(시간 초과) 그 쓰기가 보이거나 임기가 바뀔 때까지 막아 둔다

### Requirement: 노드는 준비된 동안에만, 리스가 끝나기 전까지만 VIP를 쥔다

노드는 `[vip]`에 지정한 관리 VIP를 헬스 체크가 200일 때만 새로 맡을 후보에 포함하고, 1초마다 리스를 갱신해 자기가 주인인 VIP를 마지막으로 성공한 갱신을 보낸 때부터 2.5초까지만
인터페이스에 붙여 두며, 준비되지 않으면 다음 갱신 차례에, 멈추면 곧바로 떼야 한다(SHALL).

#### Scenario: 유지보수로 바꾼다

- **GIVEN** 노드가 VIP를 쥐고 있다
- **WHEN** 노드를 유지보수로 바꾼다
- **THEN** 다음 갱신 차례에 VIP를 뗀다

#### Scenario: 리더와 끊긴다

- **GIVEN** VIP를 쥔 노드가 리더에 닿지 못한다
- **WHEN** 마지막으로 성공한 갱신을 보낸 지 2.5초가 된다
- **THEN** 답을 더 기다리지 않고 VIP를 뗀다

#### Scenario: 게이트웨이의 응답과 관리 VIP를 구분한다

- **WHEN** 노드가 API 역할 검사만 통과하지 못하고 S3 게이트웨이는 응답한다
- **THEN** 관리 VIP를 새로 맡지 않는다. `[vip]` 설정이 없어도 게이트웨이는 자신에게 연결된 서브넷의 S3 주소를 맡을 수 있다
- **AND** 반대로 API가 준비된 채 게이트웨이만 응답을 멈추면 S3 주소를 떼고 관리 VIP는 유지한다

#### Scenario: 맡을 수 있는 마지막 주소를 놓는다

- **WHEN** 유지보수로 들어가며 지금 맡은 VIP를 모두 떼는 데 성공한다
- **THEN** 에이전트가 직전 리스에 남아 있던 주소를 빼고 빈 목록을 한 번 보내 리더가 만료 전에도 다른 노드에 줄 수 있게 한다
- **AND** API 역할 검사만 실패하고 관리 VIP를 떼지 못했다면 아직 붙은 주소를 갱신 목록에 포함한다. 다른 준비 조건도 실패하고 떼지 못한 주소가 남았으면 리스 갱신을 중단한다

#### Scenario: 늦게 깬 노드

- **GIVEN** 노드가 멈췄다가 리스가 끝난 뒤에 깼다
- **WHEN** 다시 돈다
- **THEN** 갱신하기 전에 VIP를 먼저 떼고, 갱신에 성공한 뒤 다시 붙인다

#### Scenario: 다른 노드가 주인이다

- **GIVEN** 이 노드도 같은 VIP를 설정했지만 주인은 살아 있는 다른 노드다
- **WHEN** 이 노드가 리스를 갱신한다
- **THEN** VIP를 붙이지 않는다

#### Scenario: 정상 종료

- **WHEN** orbivisord를 정상으로 멈춘다
- **THEN** API를 닫기 전에 VIP를 먼저 뗀다

### Requirement: 붙인 VIP는 이웃에 알리고 지워지면 되살린다

노드는 VIP를 붙일 때 gratuitous ARP를 세 번(`arping -U -c 3`) 보내고, 갱신 5번에 한 번(5초마다) 쥔 VIP가 인터페이스에 있는지 맞춰 밖에서
지워졌으면 다시 붙이고 다시 알려야 한다(SHALL).

#### Scenario: 밖에서 주소가 지워진다

- **GIVEN** 노드가 VIP를 쥐고 있고 한 번 알렸다
- **WHEN** 인터페이스를 다시 읽는 다른 도구가 주소를 지운다
- **THEN** 노드는 주소를 다시 붙이고 한 번 더 알린다
- **AND** 붙어 있으면 다시 알리지 않는다

#### Scenario: arping이 없다

- **WHEN** `arping`이 없거나 5초 안에 끝나지 않는다
- **THEN** 경고만 남기고 VIP는 그대로 쥔다

### Requirement: 모든 노드가 vip 기능을 알 때만 내장 VIP를 쓴다

리더와 노드는 기능 `vip`을 알리지 않은 노드(위트니스 포함)가 하나라도 있으면 VIP의 주인을 정하지 않고 VIP 리스를 갱신하지 않아야 한다(SHALL).

#### Scenario: 옛 위트니스가 남아 있다

- **GIVEN** `vip`을 알리지 않은 위트니스가 있고 두 노드에 `[vip]`이 있다
- **WHEN** 노드들이 돈다
- **THEN** `vip-holder` 기록이 생기지 않고 어느 노드도 VIP를 붙이지 않는다
- **AND** 그 위트니스가 업그레이드되어 `vip`을 알리면 배정을 시작한다

### Requirement: 죽은 프로세스가 남긴 VIP는 기록을 보고 뗀다

노드는 VIP를 붙이기 전에 데이터 디렉터리의 `vips` 파일에 적고, orbivisord를 시작할 때와 `orbivisord --release-vips`를 부를 때 지금 설정과 상관없이
기록된 VIP를 모두 떼야 한다(SHALL).

#### Scenario: kill -9 뒤 다시 시작한다

- **GIVEN** VIP를 쥔 orbivisord가 kill -9로 죽어 주소가 인터페이스에 남았다
- **WHEN** orbivisord를 다시 시작한다
- **THEN** VIP 리스를 받기 전에 남은 주소를 뗀다

#### Scenario: 기록에 없는 주소가 붙어 있다

- **GIVEN** `vips` 파일에는 없지만 지금 설정의 `[vip] addresses`에 있는 주소가 인터페이스에 붙어 있다
- **WHEN** 노드가 VIP를 다루기 시작한다
- **THEN** VIP 리스를 받기 전에 그 주소도 뗀다

#### Scenario: systemd가 멈춘 뒤 부른다

- **GIVEN** orbivisord가 돌지 않고 기록에 VIP가 있다
- **WHEN** 유닛의 `ExecStopPost`가 `orbivisord --release-vips`를 부른다
- **THEN** 기록된 VIP를 떼고 종료 코드 0으로 끝난다
- **AND** 설정 파일이 없거나 다른 칸이 틀렸어도 0으로 끝난다

#### Scenario: 도는 orbivisord가 있다

- **GIVEN** 다른 orbivisord가 데이터 디렉터리의 잠금을 쥐고 있다
- **WHEN** `orbivisord --release-vips`를 부른다
- **THEN** 아무것도 떼지 않고 0으로 끝난다

#### Scenario: 인터페이스가 없어졌다

- **GIVEN** 기록된 인터페이스가 이제 없다
- **WHEN** 기록된 VIP를 뗀다
- **THEN** 경고하고 그 줄을 기록에서 지운다
- **AND** 다른 까닭으로 떼지 못한 줄은 남겨 다음에 다시 뗀다

#### Scenario: 기록하지 못했다

- **WHEN** VIP를 붙이기 전에 기록 파일에 쓰지 못한다
- **THEN** 그 VIP를 붙이지 않는다

### Requirement: 웹 UI를 끈 노드는 API만 연다

orbivisord는 설정 `[web] enabled`가 `false`이면(기본 `true`) `/api/` 밖의 경로에 웹 화면 대신 404로 답하고 API는 그대로 열어야 한다(SHALL).

#### Scenario: 포털을 따로 둔 노드

- **GIVEN** `[web] enabled = false`다
- **WHEN** `/`와 `GET /health`를 부른다
- **THEN** `/`는 404이고 헬스 체크는 200이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 헬스 체크는 준비 조건을 모두 지난 노드만 200으로 답한다 | `crates/orbivisor-api/src/health.rs::get_health` `crates/orbivisor-api/src/health.rs::check` | `crates/orbivisor-api/tests/health.rs::health_is_ready_on_a_healthy_api_node` `crates/orbivisor-api/tests/health.rs::maintenance_and_roles_take_a_node_out_of_rotation` `crates/orbivisor-api/tests/health.rs::a_fencing_node_needs_a_fresh_lease` `crates/orbivisord/tests/cluster.rs::health_and_api_endpoints_follow_roles_and_maintenance` | 시험 |
| 과반수와 적용 지연은 5초를 문턱으로 본다 | `crates/orbivisor-cluster/src/cluster.rs::health` `crates/orbivisor-cluster/src/health.rs::QUORUM_ACK_MAX` `crates/orbivisor-cluster/src/health.rs::ApplyLag` `crates/orbivisor-api/src/health.rs::MAX_APPLY_LAG` | `crates/orbivisor-cluster/tests/health.rs::an_isolated_leader_loses_quorum` `crates/orbivisor-api/tests/health.rs::an_observer_is_ready_while_it_follows_a_voter` `crates/orbivisor-cluster/src/health.rs::lag_counts_from_when_an_unapplied_entry_was_first_seen` | 시험 |
| 느린 core·api 실행기는 다음 확인까지 준비되지 않은 것으로 본다 | `crates/orbivisord/src/notify.rs::Liveness` `crates/orbivisord/src/notify.rs::timing` `crates/orbivisord/src/notify.rs::LastCheck` `crates/orbivisor-api/src/health.rs::RuntimeProbe` | `crates/orbivisor-api/tests/health.rs::slow_core_or_api_runtimes_fail_readiness` `crates/orbivisord/src/notify.rs::pets_only_while_core_and_api_run_tasks` `crates/orbivisord/src/notify.rs::timing_follows_watchdog_usec` | 시험 |
| live 확인은 프로세스가 답하는지만 본다 | `crates/orbivisor-api/src/health.rs::get_health` `crates/orbivisor-api/src/health.rs::check` `crates/orbivisor-api/src/revision.rs::wait_for` | `crates/orbivisor-api/tests/health.rs::maintenance_and_roles_take_a_node_out_of_rotation` `crates/orbivisor-api/tests/cluster.rs::reads_wait_for_the_min_revision_header` | 시험 |
| 헬스 체크는 인증 없이 받고 내부 정보를 감춘다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/health.rs::Health` | `crates/orbivisor-api/tests/health.rs::anonymous_health_is_brief` | 시험 |
| 역할을 정하지 않은 노드는 위트니스가 아니면 API 노드다 | `crates/orbivisor-types/src/node.rs::NodeRole` `crates/orbivisor-types/src/node.rs::is_api` | `crates/orbivisor-types/src/node.rs::roles_default_to_api_unless_witness_and_are_omitted_when_unset` `crates/orbivisor-api/tests/health.rs::maintenance_and_roles_take_a_node_out_of_rotation` | 시험 |
| 역할은 모든 노드가 알 때만, 위트니스가 아닌 노드에만 준다 | `crates/orbivisor-api/src/resources.rs::update_node` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/health.rs::roles_are_checked_and_need_every_node_to_know_them` `crates/orbivisor-api/tests/health.rs::maintenance_and_roles_take_a_node_out_of_rotation` | 시험 |
| API 노드 목록은 api 역할 노드의 주소를 이름 순으로 준다 | `crates/orbivisor-api/src/cluster.rs::list_api_endpoints` | `crates/orbivisor-api/tests/health.rs::api_endpoints_list_api_role_nodes` | 시험 |
| CLI는 API 노드 목록을 HAProxy 설정 줄로도 낸다 | `crates/orbivisorctl/src/cli.rs::haproxy_servers` `crates/orbivisorctl/src/cli.rs::run_cli` | `crates/orbivisorctl/src/cli.rs::api_endpoints_print_a_table_json_or_haproxy_servers` | 시험 |
| CLI는 노드의 역할만 바꾼다 | `crates/orbivisorctl/src/cli.rs::node_roles` `crates/orbivisorctl/src/cli.rs::roles_value` `crates/orbivisorctl/src/cli.rs::put_node_at` | `crates/orbivisorctl/src/cli.rs::node_roles_puts_the_spec` | 시험 |
| 클라이언트 주소는 믿는 프록시가 적은 것만 믿는다 | `crates/orbivisor-api/src/proxy.rs::client_ip` `crates/orbivisor-api/src/proxy.rs::apply_forwarded` `crates/orbivisor-api/src/proxy.rs::layer` `crates/orbivisord/src/config.rs::ApiSection` | `crates/orbivisor-api/tests/proxy.rs::forwarded_for_is_the_client_only_behind_a_trusted_proxy` `crates/orbivisor-api/src/proxy.rs::client_is_the_rightmost_untrusted_forwarded_address` `crates/orbivisord/src/config.rs::api_section_lists_trusted_proxies` | 시험 (실기 미확인) |
| 믿는 프록시가 알린 호스트와 scheme으로 자기 출처를 정한다 | `crates/orbivisor-api/src/proxy.rs::apply_forwarded` `crates/orbivisor-api/src/auth.rs::same_origin` `crates/orbivisor-api/src/oidc_login.rs::oidc_start` | `crates/orbivisor-api/tests/proxy.rs::forwarded_host_and_proto_decide_the_same_origin` `crates/orbivisor-api/tests/oidc_login.rs::behind_a_trusted_proxy_the_callback_uses_the_forwarded_host` `crates/orbivisor-api/src/proxy.rs::last_forwarded_value_is_used` | 시험 (실기 미확인) |
| 허용 출처는 https 출처만 받는다 | `crates/orbivisor-api/src/settings.rs::web_origins` `crates/orbivisor-api/src/settings.rs::normalize_origin` `crates/orbivisor-api/src/settings.rs::secure_origin` | `crates/orbivisor-api/src/settings.rs::web_origins_are_checked_and_deduplicated` `crates/orbivisor-api/src/settings.rs::origins_are_compared_in_browser_form` `crates/orbivisor-api/tests/proxy.rs::web_origins_accept_cookie_requests_from_the_portal` | 시험 |
| 허용 출처의 요청에는 CORS와 다른 사이트에서도 쓰는 쿠키로 답한다 | `crates/orbivisor-api/src/proxy.rs::allowed_origin` `crates/orbivisor-api/src/proxy.rs::layer` `crates/orbivisor-api/src/users.rs::session_set_cookie` | `crates/orbivisor-api/tests/proxy.rs::web_origins_accept_cookie_requests_from_the_portal` | 시험 |
| 쿠키로 인증한 요청은 같은 출처나 허용 출처에서만 받는다 | `crates/orbivisor-api/src/auth.rs::check_cookie_origin` `crates/orbivisor-api/src/users.rs::logout` `crates/orbivisor-api/src/proxy.rs::unsafe_without_origin` | `crates/orbivisor-api/tests/proxy.rs::cross_site_cookie_writes_and_logouts_are_refused` `crates/orbivisor-api/tests/proxy.rs::cli_login_works_with_web_origins` `crates/orbivisor-api/src/proxy.rs::writes_without_origin_need_a_same_site_fetch` | 시험 |
| API 이름은 DNS 이름이나 IP만 받는다 | `crates/orbivisor-api/src/settings.rs::api_names` `crates/orbivisor-api/src/settings.rs::normalize_api_name` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/ceph_s3.rs::check_api_names` `crates/orbivisor-api/src/ceph_s3.rs::proves` | `crates/orbivisor-api/src/settings.rs::api_names_are_dns_names_or_ips` `crates/orbivisor-api/tests/api_cert.rs::api_names_are_added_to_the_api_certificate` `crates/orbivisor-api/tests/ceph.rs::an_api_name_under_the_s3_host_is_refused` | 시험 |
| 노드는 CA 잠금에 맞춰 API 이름을 담은 인증서를 교체한다 | `crates/orbivisor-api/src/api_cert.rs::ApiCertAgent` `crates/orbivisor-api/src/api_cert.rs::Issuer` `crates/orbivisor-pki/src/lib.rs::api_cert` `crates/orbivisor-peer/src/tls.rs::ApiCert` `crates/orbivisor-api/src/cert_keeper.rs::wants` `crates/orbivisor-api/src/cert_keeper.rs::reason` `crates/orbivisor-pki/src/lib.rs::needs_renewal` | `crates/orbivisor-api/tests/api_cert.rs::a_locked_cluster_serves_the_certificate_kept_on_disk` `crates/orbivisor-api/tests/api_cert.rs::api_names_are_added_to_the_api_certificate` `crates/orbivisor-peer/src/tls.rs::api_cert_is_replaced_without_restarting_the_listener` `crates/orbivisord/tests/cluster.rs::api_names_are_served_by_the_api_listener` | 시험 |
| API 이름용 인증서로는 노드가 될 수 없다 | `crates/orbivisor-pki/src/lib.rs::sign_api` `crates/orbivisor-pki/src/lib.rs::api_cert` | `crates/orbivisor-peer/tests/grpc.rs::strangers_and_non_members_are_refused` `crates/orbivisor-pki/src/lib.rs::api_cert_adds_names_to_those_of_the_node_cert` | 시험 |
| 관리자 인증서와 ACME 인증서가 API 이름보다 먼저다 | `crates/orbivisord/src/config.rs::read_tls` `crates/orbivisord/src/member.rs::Services` `crates/orbivisor-api/src/api_cert.rs::Issuer` `crates/orbivisor-api/src/api_cert.rs::RECHECK` `crates/orbivisor-api/src/acme/install.rs::installable` | — | 코드 |
| API는 HTTP/2와 HTTP/1.1을 함께 받는다 | `crates/orbivisor-peer/src/tls.rs::api_server_config_with` `crates/orbivisor-api/src/h2.rs::h2_compatible` `crates/orbivisor-api/src/h2.rs::before_routing` | `crates/orbivisor-api/tests/h2.rs::the_api_speaks_h2_with_rest_same_origin_cookies_and_websockets` `crates/orbivisor-api/tests/h2.rs::http1_clients_still_work` | 시험 |
| 끝나지 않는 TLS 협상이 다른 연결을 막지 않는다 | `crates/orbivisor-peer/src/tls.rs::TlsListener` `crates/orbivisor-peer/src/tls.rs::HANDSHAKE_TIMEOUT` `crates/orbivisor-peer/src/tls.rs::MAX_HANDSHAKES` | `crates/orbivisor-peer/src/tls.rs::serves_axum_over_tls_with_the_node_certificate` | 시험 |
| VIP 설정은 Linux의 일반 노드에서만 받는다 | `crates/orbivisord/src/config.rs::validate_vip` `crates/orbivisor-driver/src/vip.rs::VipAddress` | `crates/orbivisord/src/config.rs::vip_and_web_sections` `crates/orbivisor-driver/src/vip.rs::parses_vip_addresses` | 시험 |
| 리더는 VIP를 가장 적게 가진 노드에 주고 살아 있는 주인은 옮기지 않는다 | `crates/orbivisor-api/src/vip.rs::plan` `crates/orbivisor-api/src/vip.rs::VipManager` `crates/orbivisor-types/src/vip.rs::VipHolderSpec` `crates/orbivisor-api/src/watch.rs::parse_kinds` `crates/orbivisor-api/src/vip.rs::spread` `crates/orbivisor-api/src/vip.rs::track` `crates/orbivisor-api/src/vip.rs::spread_s3` | `crates/orbivisor-api/src/vip.rs::spreads_vips_over_nodes` `crates/orbivisor-api/src/vip.rs::keeps_a_live_holder_and_moves_an_expired_one` `crates/orbivisor-api/tests/vip.rs::gives_each_vip_to_a_different_node_and_moves_only_expired_holders` `crates/orbivisor-api/src/vip.rs::spreads_s3_addresses_over_steady_gateways` | 시험 |
| 리더는 VIP를 쥐고 있을 수 있는 주인의 리스가 끝나야 옮긴다 | `crates/orbivisor-api/src/vip.rs::keeps` `crates/orbivisor-api/src/vip.rs::tick` `crates/orbivisor-api/src/vip.rs::VIP_LEASE` `crates/orbivisor-cluster/src/vip.rs::VipTable` | `crates/orbivisor-api/tests/vip.rs::gives_each_vip_to_a_different_node_and_moves_only_expired_holders` `crates/orbivisor-api/tests/vip.rs::a_new_leader_waits_a_lease_before_moving_an_unknown_holder` `crates/orbivisor-cluster/tests/vip_lease.rs::vip_fenced_node_is_rejected_until_the_mark_is_cleared` | 시험 (실기 미확인) |
| 노드는 준비된 동안에만, 리스가 끝나기 전까지만 VIP를 쥔다 | `crates/orbivisor-api/src/vip.rs::agent` `crates/orbivisor-api/src/vip.rs::wanted` `crates/orbivisor-api/src/vip.rs::renew_limit` `crates/orbivisor-api/src/vip.rs::VIP_RELEASE_MARGIN` `crates/orbivisord/src/member.rs::Services` `crates/orbivisor-api/src/vip.rs::ready` `crates/orbivisor-api/src/vip.rs::S3Places` | `crates/orbivisor-api/tests/vip.rs::the_agent_holds_the_vip_only_while_it_is_the_ready_owner` `crates/orbivisor-api/tests/vip.rs::an_agent_that_wakes_up_late_releases_before_renewing` `crates/orbivisor-api/tests/vip.rs::the_agent_does_not_take_a_vip_owned_by_another_node` `crates/orbivisor-api/src/vip.rs::a_node_holds_its_vips_only_until_its_deadline` `crates/orbivisor-api/src/vip.rs::renewals_wait_at_most_until_the_deadline` `crates/orbivisor-api/tests/vip.rs::the_management_vip_does_not_depend_on_the_gateway` `crates/orbivisor-api/tests/vip.rs::an_s3_address_follows_the_answering_gateway` `crates/orbivisor-api/tests/vip.rs::maintenance_moves_the_s3_address_first` | 시험 (실기 미확인) |
| 붙인 VIP는 이웃에 알리고 지워지면 되살린다 | `crates/orbivisor-api/src/vip.rs::restore` `crates/orbivisor-api/src/vip.rs::announce` `crates/orbivisor-api/src/vip.rs::REASSERT_EVERY` `crates/orbivisor-driver/src/vip.rs::announce_args` | `crates/orbivisor-api/tests/vip.rs::a_vip_removed_outside_is_added_again` `crates/orbivisor-driver/src/vip.rs::builds_ip_and_arping_arguments` | 시험 (실기 미확인) |
| 모든 노드가 vip 기능을 알 때만 내장 VIP를 쓴다 | `crates/orbivisor-api/src/vip.rs::every_node_knows_vips` `crates/orbivisor-api/src/cluster.rs::missing_feature` | `crates/orbivisor-api/tests/vip.rs::vips_wait_until_every_node_knows_them` | 시험 |
| 죽은 프로세스가 남긴 VIP는 기록을 보고 뗀다 | `crates/orbivisor-driver/src/vip.rs::VipRecord` `crates/orbivisor-driver/src/vip.rs::release_recorded` `crates/orbivisor-api/src/vip.rs::agent` `crates/orbivisord/src/main.rs::release_vips` `crates/orbivisord/src/main.rs::release_vips_and_exit` | `crates/orbivisord/tests/vip.rs::one_node_holds_the_vip_and_it_moves_when_that_node_stops` `crates/orbivisord/tests/release_vips.rs::release_vips_never_fails` `crates/orbivisor-driver/src/vip.rs::recorded_vips_are_released_as_recorded` `crates/orbivisor-api/tests/vip.rs::the_agent_holds_the_vip_only_while_it_is_the_ready_owner` | 시험 |
| 웹 UI를 끈 노드는 API만 연다 | `crates/orbivisord/src/config.rs::WebSection` `crates/orbivisord/src/member.rs::Services` | `crates/orbivisord/tests/cluster.rs::the_built_in_web_ui_can_be_turned_off` | 시험 |

## 확인 메모

- **계보** — 계획 195에서 관리 VIP와 S3 주소가 리스와 기록을 함께 쓴다. 주인이 살아 있으면 유지하는 일반 배정과 S3 전용 재분배를 구분했다. 역할 검사만 실패하는 경우와 빈 목록을 보내는 순서는 코드 대조다. S3 응답 판정과 주소별 후보는 `s3-gateway`에서 다룬다.
- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` §4가 헬스 체크·API 이름·내장 VIP·앞단 프록시를 정했고, §13(계획 46)이 만들며
    바꾼 것을 적었다: 적용 지연은 리더의 커밋이 아니라 이 노드의 로그로 재고, Raft에는 VIP의 주인만 두고 리스는 리더의 메모리에 둔다.
  - 계획 48이 관찰 노드의 과반수·적용 지연 판정을 더했다. 계획 73이 API 인증서의 차례에 ACME 인증서를 끼웠고, 계획 100이 HTTP/2를 더했다. VIP 갱신의 리더 확인은 계획 47의
    리스 확인 묶기를 함께 쓴다.
- **실기 확인**: 설계 §13의 "배포 뒤 확인" 표와 안내서가 다음을 아직 하지 않았다고 적었다. 앞의 다섯이 드는 요구사항 다섯에 `(실기 미확인)`을 붙였다.
  - 실제 HAProxy 뒤에서 감사 로그의 요청 주소가 클라이언트 주소인지("HAProxy·콘솔·감사 주소는 아직").
  - 실제 HAProxy 뒤의 로그인과 콘솔(WebSocket). 안내서의 HAProxy 예가 `X-Forwarded-Host`·`X-Forwarded-Proto`를 붙이므로 자기 출처를 정하는 규칙이 이 흐름에 든다.
  - 주인의 전원을 끈 뒤 다른 노드가 VIP를 갖기까지.
  - `systemctl stop` 뒤 VIP가 옮겨 가는 것과 리더와 끊긴 주인이 스스로 떼는 것.
  - 이웃의 ARP 캐시가 새 주인으로 바뀌는 것.
  - 실제 HAProxy의 `httpchk`로 노드가 빠지고 돌아오는 것(노드가 내는 503과 200, `-o haproxy` 출력은 테스트 VM에서 확인했다고 적어 표시하지 않았다).
  - HAProxy가 HTTP/2 WebSocket을 넘기는 것(노드가 아니라 프록시의 일이라 표시하지 않았다).
  - 같은 표는 `api_names`를 넣고 비울 때의 인증서 교체를 테스트 VM에서 확인했다고 적었다. Linux CI(`net-it`)는 한 호스트의 dummy 인터페이스로 VIP를 본다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` 헬스 체크 — `?live`는 "늘 200" — 로그인한 요청의 `Orbivisor-Min-Revision` 헤더를 읽지 못하면 400이고, 그 리비전을
    기다리다 못 따라잡으면 503이다.
  - 같은 문서 내장 VIP — "새 리더는 리더가 된 뒤 3초 동안 옮기지 않는다" — 3초는 리더가 된 때가 아니라 그 임기에서 처음 배정을 돌린 때부터 재고,
    주인이 없던 VIP와 주인이 설정에서 뺀 VIP는 그 3초를 기다리지 않고 준다.
  - 같은 절 — `ExecStopPost=/usr/bin/orbivisord --config /etc/orbivisor/orbivisord.toml --release-vips` — 패키지의 유닛
    (`packaging/deb/orbivisord.service`)에는 `--config`가 없다(기본 경로를 읽으므로 결과는 같다).
  - 같은 절의 "알려진 한계" — 두 노드가 같은 VIP를 갖는 경우를 셋으로 적었다 — 코드로는 주소를 떼는 `ip addr del`이 거듭 실패하는 경우도 있다(남은 의문).
  - 설계 §13 — CORS에 "Expose-Headers 없음" — 코드는 `orbivisor-revision, orbivisor-task, orbivisor-warning`을 노출한다.
  - 설계 §4 — 관찰 노드는 API 노드에서 뺀다, 기본은 "투표 멤버면 api" — 코드의 기본은 위트니스가 아닌 모든 노드라 관찰 노드도 목록에 든다(안내서와는 같다).
  - `docs/guide/cluster.md` 내장 VIP와 설계 §13 — VIP를 떼면 아직 끝나지 않은 알림도 멈춘다 — 알림을 기다리는 작업만 멈추고 이미 띄운 `arping` 프로세스는
    끝내지 않는다(남은 의문).
  - `docs/guide/cluster.md` "알려진 한계(내장 VIP)" — 갱신의 리더 확인을 "계획 47의 리스 확인 묶기에서 함께 줄인다"고 앞일로 적었다 — 이미 들어 있다. 같은 때에 온 갱신은 확인
    한 번을 나눠 쓴다. 갱신 하나가 앞뒤로 두 번 확인하는 것은 그대로다.
  - 같은 문서 API 노드 — 역할을 바꾸려면 "모든 노드가 이 판 이상" — 판이 아니라 기능 `node-roles`를 보고, 기본으로 되돌리는 것(`default`)은 모르는 노드가 있어도 된다.
  - 같은 문서 내장 VIP — 헬스가 503이면 "곧바로 떼고" — 헬스는 1초 간격의 갱신 차례에만 보므로 길면 1초쯤 뒤에 뗀다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 헬스 체크는 준비 조건을 모두 지난 노드만 200으로 답한다: "여러 확인이 함께 실패한다", "Node 기록이 아직 없는 노드".
  - 과반수와 적용 지연은 5초를 문턱으로 본다: "과반수와 끊긴 리더"의 HTTP 503(시험은 `quorum` 판정까지 본다), "적용이 밀린 노드"의 503과
    `apply_lag_ms`(시험은 지연을 재는 셈만 본다), 관찰 노드의 적용 지연.
  - live 확인은 프로세스가 답하는지만 본다: "live와 ready를 함께 적었다", "저장소를 읽지 못한다", "최소 리비전을 붙인 요청"의 `?live`와 503, 로그인하지 않은
    요청(시험은 `GET /health`의 400만 본다).
  - 역할은 모든 노드가 알 때만, 위트니스가 아닌 노드에만 준다: 모르는 노드가 있을 때 저장된 역할을 `null`로 되돌리는 것(시험은 역할이 없던 노드의 다른 칸을 바꾼다).
  - 믿는 프록시가 알린 호스트와 scheme으로 자기 출처를 정한다: "쓸 수 없는 값을 알린다"(시험은 호스트의 글자 검사만 함수로 본다).
  - 허용 출처의 요청에는 CORS와 다른 사이트에서도 쓰는 쿠키로 답한다: "preflight"의 메서드 목록 전체(시험은 `POST`가 있는지만 본다)와 `Access-Control-Max-Age`, "같은 출처의 로그인"에서
    같은 출처의 `Origin`을 붙인 때.
  - API 노드 목록은 api 역할 노드의 주소를 이름 순으로 준다: "준비되지 않은 API 노드".
  - 쿠키로 인증한 요청은 같은 출처나 허용 출처에서만 받는다: "허용 출처를 쓰지 않는 클러스터"(시험은 `Sec-Fetch-Site`도 없는 요청만 본다), "API 토큰으로 부른다",
    세션 쿠키가 없는 로그아웃.
  - 노드는 CA 잠금에 맞춰 API 이름을 담은 인증서를 교체한다 — 서명 실패와 CA 교체 중 외부 인증서 유지, 갱신 기한은 코드에서 확인했다.
  - 끝나지 않는 TLS 협상이 다른 연결을 막지 않는다: 10초와 256개의 한도, "협상이 몰린다".
  - 리더는 VIP를 가장 적게 가진 노드에 주고 살아 있는 주인은 옮기지 않는다: "어느 노드도 그 VIP를 알리지 않는다"의 기록이 남는 것(시험은 옮기지 않는 셈만 본다), "주인을 API로 보려 한다".
  - 리더는 VIP를 쥐고 있을 수 있는 주인의 리스가 끝나야 옮긴다: "옮기는 중인 옛 주인의 갱신"의 쓰기 결과를 모를 때.
  - 노드는 준비된 동안에만, 리스가 끝나기 전까지만 VIP를 쥔다: "리더와 끊긴다"(시험은 마감 셈을 함수로 본다), 정상 종료의 차례. 시험의 리스는 2초다.
  - 붙인 VIP는 이웃에 알리고 지워지면 되살린다: "arping이 없다".
  - 죽은 프로세스가 남긴 VIP는 기록을 보고 뗀다: "기록하지 못했다".
- **시험이 일부만 보는 요구사항**(근거 `코드`): "관리자 인증서와 ACME 인증서가 API 이름보다 먼저다"는 두 인증서가 `api_names`보다 먼저인지 보는 시험이 없다. 관리자 인증서를 내보이고 파일이
  없으면 시작하지 않는 것(`crates/orbivisord/tests/cluster.rs::an_admin_certificate_is_served_as_is`), 두 칸을 함께 적어야 하는 것
  (`crates/orbivisord/src/config.rs::api_tls_files_go_together`), ACME 인증서가 노드 인증서보다 먼저이고 지우면 돌아가는 것
  (`crates/orbivisor-api/tests/acme_api.rs::acme_certificates_are_installed_and_picked_by_sni`)은 시험이 있다.
- **다루지 않는 것**:
  - 로그인·로그아웃과 세션 공유, 세션 쿠키의 수명과 이름, `orbivisorctl login --system-ca` — `login-sessions`, 로그인 시도 제한 — `login-policy`,
    OIDC 로그인 — `oidc-sso`, 패스키의 출처 — `two-factor`
  - ACME 계정·주문·갱신·HTTP-01 리스너와 끼울 인증서 고르기, 인증서 만료 경보 — `acme-certificates`
  - `GET /cluster/ca`와 `cluster ca`, 노드 인증서의 발급 — `cluster-membership`
  - `PUT /nodes/{key}`의 권한과 나머지 칸, `node list`의 `ROLES` 열 — `nodes`, 유지보수 — `node-maintenance`
  - `GET /settings`·`PATCH /settings`와 `settings set`의 공통 규칙, 옛 판의 노드가 있으면 `web_origins`·`api_names`를 채우지 못하는 것 —
    `cluster-settings`, 선언으로 바꾸는 설정 — `declarative-apply`
  - 기능 협상 `GET /cluster/features`와 `GET /version`, 판 비교 — `version-compat`
  - `/watch`의 구독 규칙 — `watch-stream`. 확장 CONNECT로 여는 `/watch`는 `watch-stream`, 콘솔은 `vm-console`이 주인이다.
  - 앞단 프록시의 시간 제한 — 안내서의 HAProxy 예(`timeout tunnel 1h`)일 뿐 제품의 동작이 아니다. 웹 포털 묶음(`packaging/portal/`) — 지도에 주인이 없다.
  - 관찰 노드와 투표 멤버 — `raft-voters`, 노드의 온라인 판정 — `node-liveness`
  - HA 리스와 강제 차단 — `ha-recovery`, 콘솔의 출처 검사 — `vm-console`
  - 부하 분산기의 VIP — `load-balancers`(VM 앞의 VIP이고 이 스펙의 내장 VIP와 다르다), 웹 화면의 틀 — `web-shell`, 웹 설정 화면의 틀과 저장 막대 — `settings-ui`
  - `PUT /nodes/{key}`에서 `roles` 칸을 빼면 저장된 역할이 기본으로 돌아가는 것의 의문 — `nodes`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 주소를 떼지 못한 노드는 리스가 끝난 뒤에도 VIP를 붙여 둔다(확신 높음). 지금 동작 — `ip addr del`이 실패하면 오류 로그만 남기고 다음 회차에 다시 뗀다.
    `ip` 명령에는 시간 제한이 없어 명령이 끝나지 않으면 그 자리에서 기다린다. 그사이 리더는 리스가 끝난 것만 보고 다른 노드에 준다. 의심하는 까닭 — 설계 §4는 두 노드가
    같은 VIP를 갖는 시간이 없다고 하고, 안내서의 알려진 한계에 이 경우가 없다. 앵커 — `crates/orbivisor-api/src/vip.rs::sync`, `crates/orbivisor-api/src/vip.rs::agent`,
    `crates/orbivisor-driver/src/net.rs::run`.
  - 결함 의심: VIP를 떼도 이미 띄운 `arping` 프로세스를 끝내지 않는다(동작은 확신 높음). 지금 동작 — 떼면 알림을 기다리는 작업만 멈추고, 5초 시간 초과 때도 프로세스는 남는다. 의심하는
    까닭 — 안내서와 설계 §13은 늦은 알림이 새 주인을 가리지 않게 떼면 알림이 멈춘다고 하고, 같은 crate의 다른 명령들은 `kill_on_drop`으로 끝낸다. 시험
    `crates/orbivisor-api/tests/vip.rs::releasing_a_vip_stops_its_announcement`는 가짜 알림만 본다. 알림은 세 번뿐이라 영향은 작아 보이고, 뗀 뒤 실제로 더 나가는지는 보지 않았다. 앵커 —
    `crates/orbivisor-api/src/vip.rs::sync`, `crates/orbivisor-driver/src/vip.rs::announce`, `crates/orbivisor-driver/src/net.rs::run`.
  - 결함 의심: 노드가 합류해 기능을 적기 전까지 모든 내장 VIP가 떨어질 수 있다(확신 중간). 지금 동작 — 합류를 받은 노드는 새 노드(위트니스 포함)의 기록을 기능 목록이 빈 채로 만들고, 새 노드는
    따라잡아 등록할 때 기능을 적는다. 그사이 모든 주인이 갱신을 멈춰 마지막 갱신에서 2.5초 뒤 VIP를 떼고, 등록하지 못하고 멈춘 노드가 있으면 그 노드가 등록하거나 빠질 때까지 돌아오지 않는다. 이미
    기록이 있던 노드의 다시 합류는 기능을 지우지 않는다. 의심하는 까닭 — 이 게이트는 옛 판의 노드를 위한 것이고(로그인 세션의 코드 주석은 합류 중이라 기능을 아직 적지 않은 노드를 따로 다룬다), 안내서는 노드가 더해져도 VIP를 옮기지 않는다고만 하며 끊김을 한계로 적지
    않았다. 등록에 걸리는 시간은 재지 않았다. 앵커 — `crates/orbivisor-api/src/cluster.rs::join`, `crates/orbivisor-api/src/vip.rs::every_node_knows_vips`,
    `crates/orbivisord/src/bootstrap.rs::record_node`.
  - 결함 의심: VIP를 붙이지 못하는 노드가 주인으로 남아 VIP가 어디에도 붙지 않는다(동작은 확신 높음). 지금 동작 — 인터페이스가 없거나 `vips` 파일에 쓰지 못해 붙이기가 실패하면 로그만 남기고 다음 회차에
    다시 한다. 헬스 체크는 200이고 갱신에 그 VIP가 그대로 실려 리더는 주인을 옮기지 않는다. 의심하는 까닭 — VIP는 노드 하나의 고장에도 API를 잇기 위한 것인데 가질 수 있는 다른 노드가 있어도 넘어가지 않고,
    안내서의 알려진 한계에 없다. 설정 검사는 인터페이스 이름의 꼴만 본다. 앵커 — `crates/orbivisor-api/src/vip.rs::sync`, `crates/orbivisor-api/src/vip.rs::agent`,
    `crates/orbivisor-api/src/vip.rs::keeps`, `crates/orbivisord/src/config.rs::validate_vip`.
  - 결함 의심: 리더와 끊긴 learner의 헬스 체크가 `quorum`을 계속 참으로 본다(확신 중간, 대장 `Q-1415`). 지금 동작 — learner는 선거를 하지 않아 마지막으로 안 리더를 그대로 두고, 리더가 남이면
    시간을 보지 않는다. 의심하는 까닭 — 리더 자신과 관찰 노드에는 5초 문턱이 있다. 지표 쪽은 `prometheus`의 같은 의문이다. 앵커 — `crates/orbivisor-cluster/src/cluster.rs::health`.
  - `Q-637` — CA가 열려 있는 동안은 이름과 저장 인증서가 그대로면 다시 발급하지 않는다. 계획 171에서 잠긴 CA의 API 인증서에는 갱신 요청이 추가됐다. 근거는 `crates/orbivisor-api/src/api_cert.rs::Issuer`, `crates/orbivisor-api/src/cert_keeper.rs::wants`다.
  - 의문(낮음): 역할이 저장된 노드는 `node-roles`를 모르는 노드가 끼면 다른 칸도 `PUT /nodes/{key}`로 바꿀 수 없다. `roles`가 바뀌었는지 보지 않고 값이
    있으면 기능을 요구한다. 앵커 — `crates/orbivisor-api/src/resources.rs::update_node`.
  - 의문(낮음): 적용 지연은 물을 때만 재므로, 한동안 아무도 묻지 않던 노드는 밀린 지 5초가 넘었어도 첫 물음에는 지연 0으로 답한다. 헬스 체크 말고도 지표 `GET /metrics`, 세션 만들기와 끝내기, 로그인
    정책이 같은 값을 묻고, VIP를 쓰는 노드는 1초마다 스스로 묻는다. 안내서는 이 값을 "어림"이라고만 적었다. 앵커 — `crates/orbivisor-cluster/src/health.rs::ApplyLag`,
    `crates/orbivisor-cluster/src/cluster.rs::health`.
