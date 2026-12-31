# remotes

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 37, 90, 122, 171, 172, 174, 201 · 안내서 `docs/guide/backup.md#원격-클러스터`

## Purpose

원격은 다른 Orbivisor 클러스터의 주소, 그 클러스터 CA의 지문, 그곳에서 만든 API 토큰을 저장한 연결이다. 관리자가 등록하면 리더가 그
클러스터의 상태를 모으고 토큰을 기한 전에 바꾼다. 여러 클러스터 보기, 클러스터 사이 옮기기, 백업의 원격 복제, 그 API·watch·콘솔의
중계(`remote-proxy`)가 이 연결을 쓴다.

## Requirements

### Requirement: 원격은 루트의 권한으로 읽고 바꾼다

API는 `GET /remotes`와 `GET /remotes/{key}`에 루트의 `cluster.read`를, `POST /remotes`·`PUT /remotes/{key}`·`DELETE /remotes/{key}`·
`POST /remotes/probe`·`POST /remotes/token`·`POST /remotes/{key}/actions/refresh`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 읽기만 되는 역할

- **GIVEN** 원격 `dr`이 있고 사용자의 역할은 `operator`나 `viewer`다
- **WHEN** 목록과 `GET /remotes/dr`을 읽고, 이어서 등록·바꾸기·새로고침·`probe`·지우기를 부른다
- **THEN** 읽기는 200이고 나머지는 모두 403 `forbidden`이다

### Requirement: 저장한 토큰과 CA는 응답과 watch로 나가지 않는다

API는 원격의 응답에 토큰과 CA 인증서를 넣지 않고 토큰의 id만 `token_id`로 보이며, 종류 `remote`의 watch 구독을 받지 않아야 한다(SHALL).

#### Scenario: 등록과 조회의 답

- **WHEN** 원격 `dr`을 등록하고 목록과 하나를 읽는다
- **THEN** 답의 칸은 `id`, `name`, `revision`, `url`, `ca_fingerprint`, `token_id`, `status`이고 값이 있을 때 `next_ca_fingerprint`, `cluster_identity`가 더해지며 토큰의 비밀과 PEM은 없다

#### Scenario: watch

- **WHEN** `GET /watch?kinds=remote&since=0`을 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 주소·지문·토큰·이름은 정한 꼴이어야 한다

API는 `url`이 경로·쿼리·조각·사용자 정보 없는 `https://<호스트>[:포트]`가 아니거나, 지문이 16진수 64자의 SHA-256이 아니거나, 토큰이
`opl_<id>_<비밀>` 꼴이 아니거나, 이름이 리소스 이름 규칙에 맞지 않거나 id 꼴이거나 `probe`·`token`이면 400 `invalid_request`로 거절하고
맞는 값은 정규화해 저장해야 한다(SHALL).

#### Scenario: 정규화

- **WHEN** `url`을 끝에 `/`를 붙여, 지문을 대문자로 보내 등록한다
- **THEN** 201이고 `url`은 끝 `/`가 없으며 `ca_fingerprint`는 `sha256:<소문자 16진수 64자>`다
- **AND** 지문은 `sha256:` 없이 보내거나 `AB:CD:…`처럼 나눠 보내도 같은 값이 된다

#### Scenario: 틀린 값

- **WHEN** `http://` 주소, 토큰 없음, 토큰 꼴이 아닌 글, 이름 `probe`, 이름 `token`, id 꼴의 이름으로 각각 등록한다
- **THEN** 모두 400 `invalid_request`이고 원격은 생기지 않는다

### Requirement: 등록하기 전에 원격의 CA와 토큰을 확인한다

API는 원격을 저장하기 전에 그 주소의 CA를 받아 지문을 견주고, 이 클러스터 자신이 아닌지 보고, 그 CA로 연결해 토큰으로
`GET /auth/whoami`를 읽는 일을 이 차례로 모두 30초 안에 마쳐야 하며 하나라도 실패하면 저장하지 않아야 한다(SHALL).

#### Scenario: 확인이 실패한다

- **WHEN** 닿지 않는 주소, 다른 지문, 이 클러스터 자신의 주소, 원격에 없는 토큰으로 각각 `POST /remotes`를 부른다
- **THEN** 차례로 502 `remote_unreachable`, 400 `remote_fingerprint_mismatch`(메시지에 받은 지문), 400 `remote_is_local`, 400
  `remote_unauthorized`다
- **AND** 원격 목록은 비어 있다

#### Scenario: 원격이 느리다

- **WHEN** CA 본문을 1초에 한 바이트씩 끝없이 보내는 주소로 등록한다
- **THEN** 30초 뒤 502 `remote_unreachable`이고 메시지는 `timed out checking the remote cluster`다

#### Scenario: whoami가 401이 아닌 오류로 답한다

- **WHEN** 원격이 `GET /auth/whoami`에 500으로 답한다
- **THEN** 502 `remote_unreachable`이다

### Requirement: 옛 노드가 남아 있으면 원격을 바꾸지 않는다

API는 요청을 받은 노드의 판보다 낮은 판이거나 판을 적지 않은 노드가 하나라도 있으면 원격의 등록·바꾸기·지우기·새로고침을 409
`cluster_upgrading`으로 거절하고, 리더도 자기 판을 기준으로 그런 노드가 있는 동안 원격의 상태를 모으거나 토큰의 기한을 읽거나 토큰을 바꾸지
않아야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중 등록

- **GIVEN** 더 낮은 판을 적은 노드가 하나 있다
- **WHEN** `POST /remotes`를 부른다
- **THEN** 409 `cluster_upgrading`이고 원격은 생기지 않는다

#### Scenario: 바꿀 것이 없는 바꾸기와 저장하지 않는 요청

- **GIVEN** 같은 상태다
- **WHEN** 지금 값과 같은 `PUT /remotes/dr`과 `POST /remotes/probe`를 부른다
- **THEN** 둘 다 판을 보지 않고 200이다

#### Scenario: 롤링 업그레이드 중의 리더

- **GIVEN** 같은 상태이고 교체할 때가 된 자동 교체 토큰이 있다
- **WHEN** 리더의 수집 차례가 돈다
- **THEN** 원격에 아무 요청도 보내지 않아 `status`와 저장한 토큰이 그대로다
- **AND** 모든 노드가 리더의 판 이상을 적은 뒤의 차례부터 다시 모으고 바꾼다

### Requirement: 원격은 64개까지 등록한다

API는 원격이 이미 64개이면 등록을 원격에 연결하지 않고 409 `remote_limit`으로 거절해야 한다(SHALL).

#### Scenario: 65번째 원격

- **GIVEN** 원격이 64개 있다
- **WHEN** 하나를 더 등록한다
- **THEN** 409 `remote_limit`이다

### Requirement: 지문 미리 보기는 저장하지 않고 받은 CA의 지문만 알린다

API는 `POST /remotes/probe`를 받으면 그 주소의 인증서를 검증하지 않고 CA를 받아 정규화한 `url`과 `ca_fingerprint`만 200으로 돌려주고,
30초 안에 받지 못하면 502 `remote_unreachable`로 답해야 한다(SHALL).

#### Scenario: 지문을 본다

- **WHEN** `{"url": "  https://<호스트>:<포트>/"}`로 부른다
- **THEN** 200이고 답은 공백과 끝 `/`를 뗀 `url`과 `ca_fingerprint` 두 칸이다

#### Scenario: Orbivisor가 아닌 주소

- **WHEN** 그 주소가 404로 답하거나 TLS가 아니거나 PEM 인증서 하나가 아닌 것을 준다
- **THEN** 502이고, 메시지에는 HTTP 상태나 API가 정한 문구(`cannot connect`, `TLS handshake failed`,
  `the address is not an Orbivisor cluster (no CA certificate)`, `the remote CA must be a single certificate` 등)만 있고 원격이 보낸 글은 없다

### Requirement: 원격 연결은 지문을 확인해 저장한 CA만 믿는다

노드는 원격에 연결할 때 등록에서 지문을 확인해 저장한 CA 가운데 하나가 서명한 서버만 믿고, 인증서의 호스트 이름은 보지 않으며, CA를 다시 받지
않아야 한다(SHALL).

#### Scenario: 이름이 다른 노드 인증서

- **GIVEN** 원격 서버의 인증서는 저장한 CA가 서명했고 이름은 접속 주소와 다르다
- **WHEN** 중계나 상태 수집이 연결한다
- **THEN** 연결되고 `GET /cluster/ca`를 다시 부르지 않는다

#### Scenario: 다른 CA와 묶음

- **WHEN** 서버의 인증서를 저장하지 않은 CA가 서명했거나, `GET /cluster/ca` 한 번의 응답에 인증서가 둘 이상 있다
- **THEN** 연결하거나 저장하지 않는다

### Requirement: 원격 요청은 단계마다 시간을 제한하고 리다이렉트를 따르지 않는다

노드는 원격에 보내는 요청마다 새 연결을 열어 연결·TLS 10초, 요청을 다 보낸 뒤 응답 헤더 10초(백업 파일을 원격에 올리는 요청만 120초),
본문 조각 사이 60초로 제한하고 3xx를 따라가지 않아야 한다(SHALL).

#### Scenario: 답하지 않는 원격

- **WHEN** TLS를 시작하지 않는 서버와 응답 헤더를 보내지 않는 서버에 요청한다
- **THEN** 각각 약 10초 뒤 `cannot reach the remote cluster: timed out …`으로 끝난다

#### Scenario: 리다이렉트

- **WHEN** 원격이 307로 답한다
- **THEN** `Location`의 주소는 부르지 않고 307을 받은 그대로 다룬다
- **AND** 중계는 상태 307만 돌려주고(`Location`은 옮기는 헤더가 아니다), 등록 확인처럼 JSON을 읽는 요청은 실패로 본다

### Requirement: 저장한 토큰은 연결 대상이 그대로일 때만 다시 쓴다

API는 `PUT /remotes/{key}`에 `token`이 없으면 정규화한 `url`이 같고 남길 지문이 모두 기존에 신뢰한 지문일 때만 저장한 토큰을 다시 써야 한다(SHALL).

#### Scenario: 새 지문 추가와 옛 지문 제거

- **WHEN** 기존 지문 옆에 새로운 `next_ca_fingerprint`를 추가하면서 토큰을 생략한다
- **THEN** 400 `invalid_request`이며 토큰을 다시 넣어야 한다
- **AND** 두 지문을 저장한 뒤에는 기존 두 지문 중 하나만 남기는 요청에 저장한 토큰을 쓸 수 있다

#### Scenario: 다음 지문을 유지하거나 지운다

- **WHEN** 기본 `ca_fingerprint`를 유지하면서 `next_ca_fingerprint`를 생략하거나 빈 문자열로 보낸다
- **THEN** 생략하면 기존 값이 남고 빈 문자열이면 그 지문을 지운다

#### Scenario: 주소를 바꾸며 토큰을 뺐다

- **WHEN** 다른 `url`로 `token` 없이 바꾼다
- **THEN** 400이고 메시지에 `token must be given again when url or ca_fingerprint changes`가 있다

#### Scenario: 주소와 토큰을 함께 바꾼다

- **WHEN** 다른 `url`과 새 토큰을 보낸다
- **THEN** 200이고 CA를 다시 받아 확인해 저장하며 `token_id`가 바뀐다

#### Scenario: 토큰만 바꾸거나 바뀐 것이 없다

- **WHEN** 토큰만 바꾼 요청과, 지금 값과 같은 요청을 보낸다
- **THEN** 앞은 저장한 CA로 토큰만 확인하고 200이며, 뒤는 확인도 쓰기도 하지 않아 `revision`이 그대로다

#### Scenario: 이름을 바꾼다

- **WHEN** 본문의 `name`이 지금 이름과 다르다
- **THEN** 400 `invalid_request`다

### Requirement: 확인하는 사이의 상태 쓰기는 바꾸기를 막지 않는다

API는 원격을 확인하는 사이에 상태만 바뀌었으면 다시 확인하지 않고 새 `revision`에 쓰고, spec이 바뀌었으면 `If-Match`가 있는 요청을 412
`revision_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 수집기가 끼어들었다

- **GIVEN** `If-Match`가 지금 `revision`과 같다
- **WHEN** 원격이 답하기 전에 이 클러스터가 원격의 상태를 적는다
- **THEN** 200이고 새 토큰이 저장된다

#### Scenario: 다른 관리자가 끼어들었다

- **WHEN** 원격이 답하기 전에 다른 요청이 토큰을 바꾼다
- **THEN** 412 `revision_mismatch`이고 다른 요청의 토큰이 남는다

#### Scenario: `If-Match`가 없다

- **WHEN** `If-Match` 없이 바꾸는데, 원격이 답하기 전에 다른 요청이 spec을 바꾼다
- **THEN** 바뀐 원격을 다시 읽고 다시 확인한 뒤 그 위에 쓴다(200)

#### Scenario: 끝없이 바뀐다

- **WHEN** 열 번 거듭해도 쓰지 못한다
- **THEN** 409 `busy`다

### Requirement: 클러스터 사이 옮기기가 쓰는 원격은 지우지 않는다

API는 VM의 `status.fleet_move`가 그 원격을 가리키거나 그 원격으로 가는 옮기기 Task가 끝나지 않았으면 `DELETE /remotes/{key}`를 409
`remote_in_use`로 거절해야 한다(SHALL).

#### Scenario: 옮기는 중

- **GIVEN** VM `web`이 원격 `b`로 옮겨지는 중이다
- **WHEN** `DELETE /remotes/b`를 부른다
- **THEN** 409 `remote_in_use`이고 메시지에 VM 이름이 있다

#### Scenario: 쓰지 않는 원격

- **WHEN** 옮기기가 쓰지 않는 원격을 지운다
- **THEN** 204이고 원격 클러스터에는 아무 요청도 보내지 않아 그곳의 토큰은 남는다
- **AND** `If-Match`가 지금 `revision`과 다르면 412 `revision_mismatch`다

#### Scenario: 옮기는 중에 바꾼다

- **GIVEN** VM `web`이 원격 `b`로 옮겨지는 중이다
- **WHEN** `PUT /remotes/b`로 토큰을 바꾼다
- **THEN** `remote_in_use`로 막지 않고 보통 때처럼 확인하고 저장한다

### Requirement: 원격의 상태는 바뀔 때만 적는다

리더와 새로고침 API는 원격마다 10초 안에 읽은 상태가 저장된 것과 다를 때만 `checked_at`을 지금으로 해 적고, 읽지 못했으면 `reachable`을
false로 하고 `error`에 까닭을 적으며 `cluster_name`·`version`·`nodes`·`vms`·`cpus`·`memory_gib`를 비워야 한다(SHALL).

#### Scenario: 등록 직후

- **WHEN** 노드 하나짜리 원격을 등록한다
- **THEN** 답의 `status`는 `reachable` true, `cluster_name`, `version`(가장 낮은 노드 판), `nodes` `{total: 1, online: 1}`, `vms`,
  `cpus`, `memory_gib`를 담는다(위트니스는 `nodes`와 `memory_gib`에서 뺀다)

#### Scenario: 새로고침

- **WHEN** 원격이 그대로일 때와 원격에 VM이 하나 생긴 뒤 `POST /remotes/dr/actions/refresh`를 부른다
- **THEN** 둘 다 200이고 앞은 `revision`이 그대로, 뒤는 `status.vms.total`이 1이고 `revision`이 늘었다

#### Scenario: 원격이 꺼졌다

- **WHEN** 원격이 멈춘 뒤 리더가 모은다
- **THEN** `reachable`은 false, `error`는 까닭이고 `vms`는 없으며, 앞서 읽은 `status.token`은 그대로다

#### Scenario: 모으는 사이 다른 쓰기가 있었다

- **WHEN** 새로고침이 모은 상태를 적기 전에 그 원격의 `revision`이 올라갔다
- **THEN** 모은 상태를 적지 않고, 답은 모은 값이 아니라 저장된 원격이다(등록과 바꾸기의 답도 같다)

### Requirement: 매니페스트의 원격은 토큰을 드러내지 않고 저장한 토큰을 같은 대상에만 쓴다

API는 매니페스트 `Remote`의 계획과 내보내기에 토큰의 값과 `ca_pem`을 보이지 않고, 토큰 참조는 `url`·`ca_fingerprint`·`next_ca_fingerprint`가 지금 원격과 모두
같을 때만 저장한 토큰으로 채워야 한다(SHALL).

#### Scenario: 적용하고 내보낸다

- **WHEN** `url`, `ca_fingerprint`, `token`이 든 `Remote` `dr`을 계획하고 적용한 뒤 내보낸다
- **THEN** 계획과 내보낸 글에 토큰의 값이 없고, 내보낸 `spec`에 `ca_pem`도 없다
- **AND** 내보낸 글을 그대로 적용하면 저장한 토큰이 남는다

#### Scenario: 대상을 바꾸며 토큰 참조를 그대로 둔다

- **WHEN** 내보낸 글에서 `url`만 바꿔 계획한다
- **THEN** 코드 `secret_target_changed`인 문제로 막힌다

#### Scenario: 계획은 원격에 연결하지 않는다

- **WHEN** 닿지 않는 주소의 `Remote`를 계획한다
- **THEN** 연결하지 않으므로 계획은 막히지 않고, 적용할 때 등록과 같은 확인에서 `remote_unreachable`로 실패한다

### Requirement: 아이디와 암호로 원격에서 이 클러스터용 토큰을 받는다

API는 `POST /remotes/token`을 받으면 원격의 CA가 준 지문과 같을 때만 로그인해 토큰 `remote-<이 클러스터 표시 이름>`(60바이트까지)을 만들고 그
세션을 닫은 뒤 토큰과 그 이름·기한·교체 가능 여부를 돌려주며, 암호와 2단계 인증 코드를 저장·감사·응답에 넣지 않아야 한다(SHALL).

#### Scenario: 토큰을 받는다

- **WHEN** 이름이 `test`인 클러스터에서 `url`, `ca_fingerprint`, `username`, `password`로 두 번 부른다
- **THEN** 200이고 `name`은 `remote-test`, `remote-test-2`다(`-9`까지)
- **AND** 원격이 `api-token-policy`를 알면 `rotatable`은 true이고 원격의 토큰은 이 클러스터 ID에 묶인다
- **AND** 감사 설명은 `token remote-test obtained from remote <url> as user ops`이고 원격은 저장하지 않는다

#### Scenario: 지문이 다르다

- **WHEN** 받은 CA의 지문이 준 것과 다르다
- **THEN** 400 `remote_fingerprint_mismatch`이고 원격에 로그인을 보내지 않는다
- **AND** 받은 CA가 이 클러스터의 것이면 400 `remote_is_local`이다

#### Scenario: 영역이 있는 사용자

- **WHEN** `username`이 `alice@corp`다
- **THEN** 원격의 영역 `corp`에 `alice`로 로그인한다
- **AND** `username`이 비었거나 256바이트를 넘으면 원격에 연결하지 않고 400 `invalid_request`다

#### Scenario: 받지 못했다

- **WHEN** CA 받기부터 로그아웃까지 30초를 넘기거나 원격에 닿지 못한다
- **THEN** 502 `remote_unreachable`이고, 감사에는 `token for remote <url> as user <이름>`이 남는다

#### Scenario: 만료를 고른다

- **WHEN** `expires_at`과 `no_expiry: true`를 함께 준다
- **THEN** 400 `invalid_request`다(`no_expiry`만 주면 자동 교체 없는 토큰을 요청한다)

### Requirement: 원격 로그인의 거절은 까닭마다 다른 코드로 알린다

API는 원격이 로그인이나 2단계 인증을 거절하면 다시 시도하지 않고, 그 거절과 토큰 만들기의 거절을 까닭마다 다른 코드로 나누어 이 클러스터의
로그인 문제로 보이는 401이 아닌 상태로 답해야 한다(SHALL).

#### Scenario: 암호와 시도 제한

- **WHEN** 원격이 로그인을 400·401·403으로, 429로, 또는 5xx로 거절한다
- **THEN** 차례로 400 `remote_login_failed`, 429 `remote_too_many_attempts`, 502 `remote_unreachable`이다

#### Scenario: 2단계 인증

- **WHEN** 계정이 코드를 요구하는데 `otp`가 없거나, 패스키만 있거나, 2단계 인증 등록이 남았다
- **THEN** 차례로 400 `remote_otp_required`, 400 `remote_passkey_only`, 400 `remote_second_factor_enroll`이다

#### Scenario: 토큰 만들기 거절

- **WHEN** 로그인은 됐지만 원격이 토큰 만들기를 거절한다
- **THEN** 400 `remote_token_refused`다
- **AND** 이름이 이미 쓰였다는 409이면 다음 번호의 이름으로 다시 만들고, 아홉 이름이 모두 쓰였으면 409 `remote_token_refused`다

### Requirement: 리더는 저장한 토큰의 기한을 원격에서 읽어 적는다

리더는 원격마다 10분에 한 번(교체할 때가 그보다 가까우면 그때, 교체할 수 없다고 판정한 토큰은 하루에 한 번), 저장한 토큰이 바뀌면 다음
차례에 원격의 `GET /auth/whoami`를 읽어 `status.token`에 `expires_at`, `rotatable`, `rotation_ends_at`, `rotated_at`, `error`를 적고, 상태
수집은 이 칸을 지우지 않아야 한다(SHALL).

#### Scenario: 교체할 수 없는 보통 토큰

- **GIVEN** 90일 기한의 보통 토큰으로 등록했다
- **WHEN** 리더가 기한을 읽는다
- **THEN** `status.token.expires_at`이 있고 `rotatable`은 false다

#### Scenario: 기한을 알려 주지 않는 원격

- **WHEN** 원격의 답에 `token` 칸이 없다
- **THEN** `error`에 `the remote cluster does not report token expiry (upgrade it)`를 적고 하루 뒤 다시 본다

#### Scenario: 읽지 못했다

- **WHEN** 원격이 답하지 않거나 20초를 넘긴다
- **THEN** `status.token`을 고치지 않고 10분에서 두 배씩 늘려 1시간까지 물러선다

### Requirement: 자동 교체 토큰은 기한이 다가오면 리더가 바꾼다

리더는 `rotatable`인 토큰이 수명의 2/3을 지났거나 14일 이하로 남으면(수명이 28일 미만이면 절반을 지나면) 원격의
`POST /auth/tokens/self/rotate`로 새 토큰을 받아, 저장된 토큰이 여전히 옛 토큰일 때만 원격의 spec에 써야 한다(SHALL).

#### Scenario: 교체할 때

- **WHEN** 수명 90일 토큰이 60일째, 30일 토큰이 16일째, 10일 토큰이 5일째가 된다
- **THEN** 각각 그때 바꾸고, 기한이 없는 토큰은 바꾸지 않는다

#### Scenario: 교체가 됐다

- **WHEN** 원격이 새 토큰을 201로 돌려준다
- **THEN** `token_id`가 새 토큰의 id로 바뀌고 `status.token.rotated_at`이 적히며 감사 `remote.token_rotated`에 두 id만 남는다

#### Scenario: 그 사이 사람이 토큰을 바꿨다

- **WHEN** 새 토큰을 쓰기 전에 저장된 토큰이 다른 것이 됐다
- **THEN** 새 토큰을 쓰지 않고 사람이 넣은 토큰을 둔다

#### Scenario: 바꿀 수 없다

- **WHEN** 교체할 때가 됐는데 토큰이 교체 불가이거나, 원격이 이미 교체된 토큰이라고 알리거나, 원격이 교체를 403·404나 코드 `busy`가 아닌
  409로 거절한다
- **THEN** 앞의 둘은 교체를 부르지 않고 셋 모두 `status.token.error`에 까닭을 적고 하루 뒤 다시 보며, 거절은 감사
  `remote.token_rotation_failed`로도 남는다

#### Scenario: 교체가 끝까지 되지 않았다

- **WHEN** 교체 요청이 원격에 닿지 못하거나 원격이 `busy`나 5xx로 거절하거나, 받은 새 토큰을 저장하는 쓰기가 첫 번째와 1·2·4·8·16·32초씩
  쉰 뒤의 여섯 번까지 모두 실패한다
- **THEN** `status.token.error`에 까닭을 적고 10분에서 두 배씩 1시간까지 늘려 다시 본다
- **AND** 거절과 쓰기 실패는 감사 `remote.token_rotation_failed`로도 남는다

### Requirement: 바뀌지 않는 토큰이 곧 끝나면 경보를 울린다

리더는 조건 `remote_token_expiring`의 규칙이 있으면, 저장한 토큰이 `days`(기본 14, 1~365)일 안에 끝나는데 교체 불가이거나 `error`가 있는
원격과 자동 교체의 끝(`rotation_ends_at`)이 30일 안인 원격마다 경보를 울려야 한다(SHALL).

#### Scenario: 교체 불가와 교체 가능

- **GIVEN** 두 원격의 토큰이 5일 뒤 끝나고 `stuck`은 교체 불가, `fine`은 교체 가능이다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 대상이 `stuck`인 경보만 울린다

#### Scenario: 교체 계열의 끝

- **WHEN** 교체가 잘 되는 토큰의 `rotation_ends_at`이 20일 뒤다
- **THEN** 다시 로그인하라는 경보가 울린다

#### Scenario: 아직 읽지 않은 원격과 지운 원격

- **WHEN** `status.token`이 아직 없는 원격을 평가하거나, 경보가 울리는 원격을 지운다
- **THEN** 앞은 울리지 않고, 뒤는 `The remote was deleted.`로 풀린다

#### Scenario: 옛 노드가 있다

- **GIVEN** `api-token-policy`를 알리지 않은 노드가 있다
- **WHEN** 이 조건의 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: CLI는 받은 지문을 사람이 확인하게 한다

CLI는 `remote add`에 `--ca-fingerprint`가 없으면 원격의 CA를 받아 지문을 보이고, `--yes`이거나 터미널에서 `y`·`yes`라고 답했을 때만 등록을
보내야 한다(SHALL).

#### Scenario: 답에 따라

- **WHEN** 터미널에서 `Is this the CA of the remote cluster? [y/N]`에 그냥 Enter를 누른다
- **THEN** `cancelled`로 끝나고 등록하지 않는다

#### Scenario: 터미널이 아니다

- **WHEN** `--yes` 없이 터미널이 아닌 곳에서 실행한다
- **THEN** `run again with --ca-fingerprint <지문>`을 안내하고 실패한다

#### Scenario: 토큰을 표준 입력으로 준다

- **WHEN** `--token-file -`에 `--ca-fingerprint`도 `--yes`도 없다
- **THEN** 토큰을 읽거나 연결하기 전에 `reading the token from stdin needs --ca-fingerprint or --yes`로 실패한다

### Requirement: CLI의 원격 관리 명령은 같은 API를 쓴다

CLI는 `remote` 아래의 `remote list`·`remote show`·`remote set`·`remote refresh`·`remote remove`로 원격 API를 부르고, `remote set`은 준 값만
바꾸고 토큰을 주지 않았으면 `token`을 빼서 보내야 한다(SHALL).

#### Scenario: 준 것만 바꾼다

- **WHEN** `remote set dr --token-file <파일>`을 실행한다
- **THEN** 지금 원격을 읽어 `url`·`ca_fingerprint`는 그대로, `token`만 새로 담아 읽은 `revision`을 `If-Match`로 보낸다

#### Scenario: 목록

- **WHEN** `remote list`를 실행한다
- **THEN** 열은 `NAME`, `CLUSTER`, `VERSION`, `NODES`, `VMS`, `STATUS`, `FRESHNESS`이고, `FRESHNESS`는 이 클러스터의 `GET /fleet`에서 온다
- **AND** `GET /fleet`을 읽지 못하면 그 열만 `-`이고 명령은 성공하며, `-o json`은 `GET /remotes`의 항목 배열만 내고 신선함을 넣지 않는다

### Requirement: 웹은 지문을 확인하기 전에는 원격을 저장하지 않는다

웹 화면 `/fleet/connections`는 서버가 받아 온 지문을 보이고, 주소나 지문이 저장된 것과 다르면 사람이 확인 상자를 켜고 토큰을 다시 넣거나
로그인으로 받기 전에는 등록과 바꾸기를 보내지 않아야 한다(SHALL).

#### Scenario: 새 원격

- **WHEN** 주소를 넣고 확인 상자를 켜지 않은 채 만들기를 누른다
- **THEN** 지문을 확인하라는 오류를 보이고 `POST /remotes`를 보내지 않는다

#### Scenario: 저장된 그대로 고치기

- **WHEN** 주소를 바꾸지 않고 토큰 칸을 비운 채 저장한다
- **THEN** 확인 상자 없이 `token`이 없는 `PUT /remotes/dr`을 `If-Match` 없이 보낸다

#### Scenario: 아이디와 암호로 받기

- **WHEN** 로그인으로 토큰을 받는 방식을 골라 만든다
- **THEN** `POST /remotes/token`으로 받은 토큰만 `POST /remotes`에 담고 암호는 담지 않는다

#### Scenario: 새 원격 카드가 CA를 받는다

- **WHEN** 새 원격 카드에 `https://dr2.example:8006/`을 치고 0.6초 멈춘다
- **THEN** `POST /remotes/probe`를 한 번 불러 지문을 보이고, 이름은 호스트의 첫 낱말 `dr2`로 채운다(IP 주소면 `remote`)
- **AND** 그 뒤 주소를 고치면 받은 지문을 버리고, 받지 못하면 까닭과 다시 받는 단추를 보인다

### Requirement: 웹은 원격마다 모은 상태를 카드로 보인다

웹 화면 `/remotes`는 원격마다 연결 상태와 모은 요약을 카드로 보이고 10초마다 다시 읽으며, 새로고침 단추와 추가 링크는 `cluster.admin`이 있는
사용자에게만 보여야 한다(SHALL).

#### Scenario: 닿는 원격과 닿지 않는 원격

- **GIVEN** `dr`은 닿고 `lab`은 `error`가 `connection refused`다
- **WHEN** 관리자가 화면을 연다
- **THEN** `dr` 카드는 주소, 클러스터 이름, 버전, 켜진 노드 수/전체, 실행 중 VM 수/전체, CPU, 메모리를 보이고 이름은 `/remotes/dr`로 간다
- **AND** `lab` 카드는 `connection refused`를 보이고 요약 칸은 `—`다

#### Scenario: 관리자 권한이 없는 사용자

- **WHEN** `viewer`가 원격 관리 주소 `/fleet/connections`를 연다
- **THEN** 진입을 막는다. 별도 `/remotes` 상태 카드는 읽을 수 있지만 관리·재해 복구 링크는 숨긴다. 등록 정보 조회 API의 `cluster.read`와 전체 클러스터 화면의 `cluster.admin`은 서로 다른 조건이다

#### Scenario: 원격으로 사본을 보내는 백업 작업

- **GIVEN** 백업 작업 `nightly`는 원격 `dr`의 풀 `dr-bk`로 사본을 보내고 `local-only`는 보내지 않는다
- **WHEN** 화면을 연다
- **THEN** 아래 표에 `nightly`와 대상 `dr / dr-bk`만 있다

### Requirement: 웹은 저절로 이어지지 않는 원격 토큰을 알린다

웹은 `status.token`에서 이미 끝난 토큰, 14일 안에 끝나는데 교체 불가이거나 `error`가 있는 토큰, `rotation_ends_at`이 30일 안인 토큰을
`/fleet/connections`의 목록과 고치기, `/remotes`의 카드에서 알려야 한다(SHALL).

#### Scenario: 남은 날

- **WHEN** 토큰이 5일 뒤 끝나는데 교체 불가이거나, 교체가 잘 되고 `rotation_ends_at`이 20일 뒤다
- **THEN** 앞은 5일 남았다고, 뒤는 20일 안에 다시 로그인하라고 알린다

#### Scenario: 알리지 않는 토큰

- **WHEN** 토큰이 5일 뒤 끝나고 교체 가능하며 `error`가 없거나, 교체 불가이지만 40일 남았거나, 아직 `status.token`이 없다
- **THEN** 아무것도 보이지 않는다

### Requirement: 원격 CA 교체 중에는 확인한 새 인증서를 더한다

API는 `next_ca_fingerprint`가 있는 원격의 CA를 다시 받을 때 현재 지문이 두 지문 중 하나와 일치하는지 검사하고 다음 CA의 지문도 허용된 다른 지문인 경우에만 신뢰 목록에 추가해야 한다(SHALL).

#### Scenario: 두 인증서를 따로 검증

- **WHEN** `remote set`에서 `--next-ca-fingerprint`와 토큰을 주고 원격이 `/cluster/ca/next`로 새 인증서를 돌려준다
- **THEN** 기본 CA와 서로 다르고 등록 지문에 맞는 두 인증서가 `ca_pem`에 들어간다

#### Scenario: 아직 다음 인증서가 없음

- **WHEN** 현재 지문은 맞지만 원격의 `/cluster/ca/next`가 404다
- **THEN** 추가 CA 없이 현재 CA로 `GET /auth/whoami` 검사를 계속한다

#### Scenario: 새 필드를 모르는 노드

- **WHEN** `ca-lock`을 지원하지 않는 노드가 있는데 다음 지문을 추가한다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 원격 신원은 교체한 TLS 지문과 구분한다

API는 원격의 `GET /auth/whoami`가 직접 등록한 기본 CA 지문과 다른 클러스터 id를 알려 오면 로컬·기존 원격 신원과의 충돌을 검사하고 `cluster_identity`로 저장해야 한다(SHALL).

#### Scenario: 교체 뒤 새로 등록

- **WHEN** 원격 `dr`을 새 CA 지문으로 등록하고 원격이 교체 전 id를 알린다
- **THEN** 201이고 `cluster_identity`는 최초 지문, `ca_fingerprint`는 새 지문이다

#### Scenario: 신원 충돌

- **WHEN** 다른 지문으로 등록하는 원격이 이 클러스터 또는 이미 등록한 다른 원격의 id를 알린다
- **THEN** 로컬 신원이면 400 `remote_is_local`, 다른 원격의 신원이면 409 `remote_identity_taken`이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 원격은 루트의 권한으로 읽고 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/authz.rs::kind_privilege` | `crates/orbivisor-api/tests/remotes.rs::everyone_reads_remotes_and_only_admins_change_them` | 시험 |
| 저장한 토큰과 CA는 응답과 watch로 나가지 않는다 | `crates/orbivisor-api/src/remotes.rs::RemoteView` `crates/orbivisor-api/src/watch.rs::WATCHABLE` | `crates/orbivisor-api/tests/remotes.rs::remotes_are_checked_registered_and_read_without_the_token` | 시험 |
| 주소·지문·토큰·이름은 정한 꼴이어야 한다 | `crates/orbivisor-types/src/remote.rs::RemoteSpec` `crates/orbivisor-api/src/remotes.rs::create_remote` `crates/orbivisor-api/src/resources.rs::check_name` | `crates/orbivisor-api/tests/remotes.rs::remotes_that_fail_a_check_are_not_kept` `crates/orbivisor-types/src/remote.rs::validates_urls` `crates/orbivisor-types/src/remote.rs::normalizes_fingerprints` `crates/orbivisor-types/src/remote.rs::validates_tokens` `crates/orbivisor-api/tests/remote_token.rs::refusals_are_clear` | 시험 |
| 등록하기 전에 원격의 CA와 토큰을 확인한다 | `crates/orbivisor-api/src/remotes.rs::verify` `crates/orbivisor-api/src/remotes.rs::verify_now` | `crates/orbivisor-api/tests/remotes.rs::remotes_that_fail_a_check_are_not_kept` `crates/orbivisor-api/tests/remotes.rs::checking_a_slow_remote_times_out` | 시험 |
| 옛 노드가 남아 있으면 원격을 바꾸지 않는다 | `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/remotes.rs::update_remote` `crates/orbivisor-api/src/remotes.rs::delete_remote` `crates/orbivisor-api/src/remotes.rs::refresh_remote` `crates/orbivisor-api/src/fleet_collector.rs::tick` | `crates/orbivisor-api/tests/remotes.rs::remotes_wait_until_every_node_runs_this_build` | 시험 |
| 원격은 64개까지 등록한다 | `crates/orbivisor-api/src/remotes.rs::check_remote_limit` `crates/orbivisor-api/src/remotes.rs::MAX_REMOTES` | `crates/orbivisor-api/tests/fleet.rs::hub_endpoints_need_an_admin_every_node_and_a_remote_limit` | 시험 |
| 지문 미리 보기는 저장하지 않고 받은 CA의 지문만 알린다 | `crates/orbivisor-api/src/remotes.rs::probe_remote` `crates/orbivisor-api/src/remote_client.rs::fetch_ca` | `crates/orbivisor-api/tests/remotes.rs::probes_show_the_remote_ca_fingerprint` `crates/orbivisor-api/tests/remote_client.rs::fetch_ca_errors_do_not_repeat_what_the_remote_said` | 시험 |
| 원격 연결은 지문을 확인해 저장한 CA만 믿는다 | `crates/orbivisor-api/src/remote_client.rs::RemoteClient` `crates/orbivisor-api/src/remote_client.rs::AnyName` `crates/orbivisor-api/src/remote_client.rs::single_cert` | `crates/orbivisor-api/tests/remote_client.rs::trusts_the_remote_ca_whatever_the_node_name` `crates/orbivisor-api/tests/remote_client.rs::rejects_a_server_signed_by_another_ca` `crates/orbivisor-api/tests/remote_client.rs::a_fetched_ca_must_be_a_single_certificate` `crates/orbivisor-api/tests/remotes.rs::the_proxy_uses_the_stored_ca` | 시험 |
| 원격 요청은 단계마다 시간을 제한하고 리다이렉트를 따르지 않는다 | `crates/orbivisor-api/src/remote_client.rs::send` `crates/orbivisor-api/src/remote_client.rs::connect` `crates/orbivisor-api/src/remote_client.rs::IdleTimeout` `crates/orbivisor-api/src/tasks/replicate.rs::FILE_ANSWER_TIMEOUT` | `crates/orbivisor-api/tests/remote_client.rs::stalled_servers_time_out` `crates/orbivisor-api/tests/remote_client.rs::does_not_follow_redirects` | 시험 |
| 저장한 토큰은 연결 대상이 그대로일 때만 다시 쓴다 | `crates/orbivisor-api/src/remotes.rs::spec_of` `crates/orbivisor-api/src/remotes.rs::update_remote` | `crates/orbivisor-api/tests/remotes.rs::the_token_is_kept_only_while_the_url_and_ca_stay` `crates/orbivisor-api/src/remotes.rs::the_token_is_kept_only_for_the_same_url_and_ca` | 시험 |
| 확인하는 사이의 상태 쓰기는 바꾸기를 막지 않는다 | `crates/orbivisor-api/src/remotes.rs::update_remote` | `crates/orbivisor-api/tests/remotes.rs::a_status_write_during_the_check_does_not_fail_if_match` | 시험 |
| 클러스터 사이 옮기기가 쓰는 원격은 지우지 않는다 | `crates/orbivisor-api/src/remotes.rs::check_not_in_use` `crates/orbivisor-api/src/remotes.rs::delete_remote` | `crates/orbivisor-api/tests/fleet_incoming.rs::source_preview_asks_the_remote_and_maps_its_refusals` | 시험 |
| 원격의 상태는 바뀔 때만 적는다 | `crates/orbivisor-api/src/remotes.rs::record` `crates/orbivisor-api/src/remotes.rs::refresh` `crates/orbivisor-api/src/fleet_collector.rs::poll_remote` `crates/orbivisor-api/src/fleet_collector.rs::status_of` `crates/orbivisor-api/src/fleet_collector.rs::outcome_status` `crates/orbivisor-api/src/remotes.rs::recorded` | `crates/orbivisor-api/tests/remotes.rs::refresh_collects_now_and_writes_only_changes` `crates/orbivisor-api/tests/remotes.rs::the_poller_records_changes_only_and_unreachable_remotes` `crates/orbivisor-api/src/remotes.rs::a_lost_status_write_returns_the_stored_remote` | 시험 |
| 매니페스트의 원격은 토큰을 드러내지 않고 저장한 토큰을 같은 대상에만 쓴다 | `crates/orbivisor-api/src/declarative/kinds/remote.rs::RemoteAdapter` `crates/orbivisor-api/src/declarative/kinds/secret.rs::restore_kept_if` | `crates/orbivisor-api/tests/declarative_kinds_a.rs::remotes_apply_and_keep_their_token` | 시험 |
| 아이디와 암호로 원격에서 이 클러스터용 토큰을 받는다 | `crates/orbivisor-api/src/remote_login.rs::remote_token` `crates/orbivisor-api/src/remote_login.rs::obtain` `crates/orbivisor-api/src/remote_login.rs::with_session` `crates/orbivisor-api/src/remote_login.rs::token_name` | `crates/orbivisor-api/tests/remote_token.rs::a_password_sign_in_gets_a_rotatable_token` `crates/orbivisor-api/tests/remote_token.rs::refusals_are_clear` | 시험 |
| 원격 로그인의 거절은 까닭마다 다른 코드로 알린다 | `crates/orbivisor-api/src/remote_login.rs::login_error` `crates/orbivisor-api/src/remote_login.rs::with_session` | `crates/orbivisor-api/tests/remote_token.rs::refusals_are_clear` `crates/orbivisor-api/tests/remote_token.rs::second_factors_need_an_otp_or_point_to_the_web` | 시험 |
| 리더는 저장한 토큰의 기한을 원격에서 읽어 적는다 | `crates/orbivisor-api/src/remote_tokens.rs::tick` `crates/orbivisor-api/src/remote_tokens.rs::keep` `crates/orbivisor-api/src/remote_tokens.rs::TokenKeeper` `crates/orbivisor-api/src/fleet_collector.rs::tick` | `crates/orbivisor-api/tests/remote_token.rs::the_leader_records_expiry_and_rotates` | 시험 |
| 자동 교체 토큰은 기한이 다가오면 리더가 바꾼다 | `crates/orbivisor-api/src/remote_tokens.rs::rotation_due_at` `crates/orbivisor-api/src/remote_tokens.rs::keep` `crates/orbivisor-api/src/remote_tokens.rs::store_token` `crates/orbivisor-api/src/remote_tokens.rs::WRITE_BACKOFF` | `crates/orbivisor-api/tests/remote_token.rs::the_leader_records_expiry_and_rotates` `crates/orbivisor-api/src/remote_tokens.rs::rotation_is_due_at_two_thirds_or_fourteen_days_left` | 시험 |
| 바뀌지 않는 토큰이 곧 끝나면 경보를 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::remote_token_findings` `crates/orbivisor-types/src/alert.rs::ROTATION_END_WARN_SECS` | `crates/orbivisor-api/tests/alerts.rs::remote_tokens_and_reuse_raise_alerts` | 시험 |
| CLI는 받은 지문을 사람이 확인하게 한다 | `crates/orbivisorctl/src/cli.rs::remote` `crates/orbivisorctl/src/cli.rs::confirm_fingerprint` | `crates/orbivisorctl/src/cli.rs::remote_fingerprint_needs_a_confirmation` `crates/orbivisorctl/src/cli.rs::remote_add_from_stdin_needs_a_fingerprint_or_yes` | 시험 |
| CLI의 원격 관리 명령은 같은 API를 쓴다 | `crates/orbivisorctl/src/cli.rs::remote` `crates/orbivisorctl/src/cli.rs::remote_set_body` `crates/orbivisorctl/src/fleet.rs::freshness_by_remote` | `crates/orbivisorctl/src/cli.rs::remote_commands_call_the_api` `crates/orbivisorctl/src/cli.rs::remote_list_and_refresh` | 시험 |
| 웹은 지문을 확인하기 전에는 원격을 저장하지 않는다 | `web/src/remotes/create/remote.tsx::remoteError` `web/src/remotes/RemotesManagePage.tsx::RemotesManagePage` `web/src/remotes/create/remote.tsx::CaProbe` | `web/src/remotes/RemotesManagePage.test.tsx` `web/src/remotes/create/requests.test.ts` | 시험 |
| 웹은 원격마다 모은 상태를 카드로 보인다 | `web/src/remotes/RemotesPage.tsx::RemotesPage` `web/src/remotes/remotes.ts::useRemotes` `web/src/layout/nav.ts::pageVisible` `web/src/remotes/RemotesPage.tsx` | `web/src/remotes/RemotesPage.test.tsx` `web/src/layout/nav.test.ts` | 시험 |
| 웹은 저절로 이어지지 않는 원격 토큰을 알린다 | `web/src/remotes/tokenState.tsx::tokenProblem` | `web/src/remotes/tokenState.test.ts` `web/src/remotes/RemotesManagePage.test.tsx` | 시험 |
| 원격 CA 교체 중에는 확인한 새 인증서를 더한다 | `crates/orbivisor-api/src/remotes.rs::verify_now` `crates/orbivisor-api/src/remotes.rs::check_next_ca` `crates/orbivisor-api/src/remote_client.rs::anonymous` `crates/orbivisorctl/src/cli.rs::remote_set_body` | — | 코드 |
| 원격 신원은 교체한 TLS 지문과 구분한다 | `crates/orbivisor-api/src/remotes.rs::set_identity` `crates/orbivisor-types/src/remote.rs::identity` | `crates/orbivisor-api/tests/ca_identity.rs::a_rotated_remote_is_known_by_its_first_ca` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 등록 정보 조회와 관리 화면 진입 조건을 분리했다. 원격 중계 조건은 remote-proxy에 기록했다.

- **증분 계보**: 계획 171의 두 CA 동시 신뢰와 클러스터 신원 고정, 172의 토큰 봉인, 174의 원격 토큰 이름을 대조했다. CA 교체는 `cluster-ca`, 토큰 봉인은 `stored-secrets`가 다룬다.
- **계보**:
  - 계획 37이 원격 등록·상태 수집과 CLI·웹을 만들었다.
  - 계획 90(설계 `docs/superpowers/specs/2026-12-06-fleet-design.md`)이 수집을 fleet 수집기로 바꾸고, 64개 상한과
    `remote_in_use`를 더했다.
  - 계획 122(설계 `docs/superpowers/specs/2026-12-17-plan122-remote-token-design.md`)가 아이디·암호로 토큰 받기, 기한 읽기, 자동 교체,
    경보 `remote_token_expiring`을 더했다.
- **실기 확인**: `docs/superpowers/plans/2026-12-06-plan90-fleet.md`의 "90-10 실험실"이 등록·상태 수집·`remote set`을 확인했다고 적었다.
  계획 122의 흐름(토큰 받기·기한·교체·경보)은 계획 문서가 "아래 '실험실'"을 가리키지만 그 절이 없어 확인했는지 알 수 없다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md` 원격 클러스터 — 이름으로 `probe`만 쓸 수 없다 — 코드는 `token`도 거절한다.
  - 같은 절 상태 수집 — 원격마다 30초마다 `/cluster`·`/nodes`·`/vms`를 읽는다 — `fleet-view`를 아는 원격은 15초마다 `/fleet/summary`를 읽고,
    30초와 세 경로는 옛 원격에만 쓴다.
  - 같은 절 orbivisorctl — `-o json`이면 API 응답 그대로다 — `remote add`·`set`·`remove`는 늘 글로 출력하고, `remote list`는 항목 배열만 낸다.
    `remote list`의 예에는 `FRESHNESS` 열이 없다.
  - 같은 절과 설계 §4의 감사 문구 `token obtained …` — 코드는 `token <이름> obtained from remote <url> as user <이름>`이고, 받지 못했으면
    `token for remote <url> as user <이름>`이다.
  - 같은 절 등록할 때의 확인 — `cluster_upgrading` 다음에 원격의 CA를 받는다 — 그 사이에 64개 상한(409 `remote_limit`)을 본다.
  - 같은 절 API — 응답 `status`의 칸에 `token`이 없다 — `status.token`도 함께 낸다.
  - 같은 절 웹 — "원격 클러스터" 화면에서 "CA 받기"로 추가하고 고치고 지운다 — `/remotes`에는 새로고침과 링크만 있고 추가·고치기·지우기는
    `/fleet/connections`에 있으며, 추가 카드는 단추 없이 스스로 CA를 받는다.
  - 같은 절 권한은 두 번 — admin 토큰은 쓰지 않고 보통 operator로 만든다 — 웹의 로그인으로 토큰 받기는 "원격 클러스터의 관리자 계정"을 넣으라고
    안내한다.
  - `docs/guide/fleet.md` 원격 잇기와 토큰 구성 — 원격을 지우면 진행 중 옮기기가 다음 호출에서 실패한다 — 같은 줄의 앞 문장처럼 409
    `remote_in_use`로 지우지 못한다.
  - 계획 122 설계 §3.2 — 새 토큰 쓰기는 최대 6번이고 감사는 `token <옛 id> → <새 id>`다 — 첫 시도까지 7번이고 `token <옛 id> rotated to <새 id>`다.
  - 계획 122 설계 §6 — "토큰 받기" 단추와 "토큰 교체 실패" 칩이 있다 — 토큰은 만들기나 저장을 누를 때 함께 받고, 교체 실패는 14일 안에 끝날 때
    남은 날과 함께만 보인다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 매니페스트에서 `next_ca_fingerprint`까지 같아야 토큰 참조를 복원하는 조건과 표시 이름 변경 후 원격 토큰 이름을 확인하는 시나리오는 코드로 대조했다.
  - 저장한 토큰과 CA는 응답과 watch로 나가지 않는다: "watch".
  - 등록하기 전에 원격의 CA와 토큰을 확인한다: "whoami가 401이 아닌 오류로 답한다".
  - 옛 노드가 남아 있으면 원격을 바꾸지 않는다: 시험은 등록만 본다. 바꾸기·지우기·새로고침, "바꿀 것이 없는 바꾸기와 저장하지 않는 요청",
    "롤링 업그레이드 중의 리더".
  - 원격 요청은 단계마다 시간을 제한하고 리다이렉트를 따르지 않는다: 본문 조각 사이 60초, 백업 파일의 120초, 중계가 307을 받은 때.
  - 확인하는 사이의 상태 쓰기는 바꾸기를 막지 않는다: "`If-Match`가 없다", "끝없이 바뀐다".
  - 클러스터 사이 옮기기가 쓰는 원격은 지우지 않는다: 메시지의 VM 이름, 끝나지 않은 Task만 있는 경우, 원격의 토큰이 남는 것, 지우기의 `If-Match`,
    "옮기는 중에 바꾼다".
  - 매니페스트의 원격은 토큰을 드러내지 않고 저장한 토큰을 같은 대상에만 쓴다: "대상을 바꾸며 토큰 참조를 그대로 둔다"(공통 함수의 단위 시험만 있다),
    "계획은 원격에 연결하지 않는다".
  - 아이디와 암호로 원격에서 이 클러스터용 토큰을 받는다: "영역이 있는 사용자", "받지 못했다", "만료를 고른다", 받은 CA가 이 클러스터의 것인 경우,
    감사 설명의 전체 글.
  - 원격 로그인의 거절은 까닭마다 다른 코드로 알린다: 429, 5xx, `remote_second_factor_enroll`, "토큰 만들기 거절".
  - 리더는 저장한 토큰의 기한을 원격에서 읽어 적는다: 간격 숫자, "기한을 알려 주지 않는 원격", "읽지 못했다".
  - 자동 교체 토큰은 기한이 다가오면 리더가 바꾼다: "그 사이 사람이 토큰을 바꿨다", "바꿀 수 없다", "교체가 끝까지 되지 않았다".
  - 바뀌지 않는 토큰이 곧 끝나면 경보를 울린다: "교체 계열의 끝", "아직 읽지 않은 원격과 지운 원격", "옛 노드가 있다".
  - CLI의 원격 관리 명령은 같은 API를 쓴다: `GET /fleet`을 읽지 못한 때, `-o json`.
  - 웹은 원격마다 모은 상태를 카드로 보인다: 10초 간격, 읽기만 되는 사용자에게 추가 링크가 없는 것.
  - 웹은 저절로 이어지지 않는 원격 토큰을 알린다: `/remotes`의 카드와 고치기의 띠(판정 함수와 목록의 칩은 시험이 있다).
- **다루지 않는 것**:
  - 원격 API·watch·콘솔의 중계(루트 관리자 권한과 연결 중 권한 재확인, 경로·헤더 규칙, 원격 실패의 알림, 감사, WebSocket 32개 한도)와 그것을 쓰는 CLI
    `remote vms`·`remote vm`, 웹 `/remotes/:name` — `remote-proxy`
  - 리더가 원격을 읽는 간격과 물러섬(`[fleet] summary_interval`, `[remotes] interval`), 요약·인벤토리 읽기와 캐시, 신선함, 찾기, 낮은 판의 노드가 있는
    동안 상태를 모으지 않는 것 — `fleet-view`. 들어가기 화면 `/fleet/c/*` — `fleet-remote-screens`. 낮은 판의 노드를 가리는 공통 조건과 409 `cluster_upgrading`의 공통 판정 —
    `version-compat`
  - 토큰 만들기 정책, 원격 쪽 `POST /auth/tokens/self/rotate`, 유예와 재사용 감지, 경보 `token_reuse_detected` — `api-tokens`
  - 클러스터 사이 옮기기와 통로 — `fleet-move`, `fleet-incoming`, `fleet-receive`
  - watch의 공통 규칙 — `watch-stream`
  - 매니페스트의 계획·적용의 공통 규칙 — `declarative-apply`, 내보내기 — `manifest-export`, 설정 이력 — `config-history`
  - 원격으로 백업 사본을 보내는 Task(120초를 쓰는 요청) — `backup-copies`
  - 경보 규칙과 알림의 공통 규칙 — `alert-rules`, `alerts`, 기본 규칙 `default-remote-token-expiring` 깔기 — `alert-defaults`
  - 감사 기록의 공통 규칙 — `audit-recording`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1681`(`declarative-compare`): 비밀 칸을 적지 않은 매니페스트가 원격의 토큰을 보낼 곳만 바꾸면 막히지 않는다.
  - 대장 `Q-899`(`audit-recording`): 원격이 토큰 교체를 거절한 응답의 글이 감사에 그대로 실린다.
  - 결함 의심: 새 토큰 쓰기가 적용됐는데 오류로 돌아오면 교체를 사람이 바꾼 것으로 본다. 지금 동작 — 다시 읽은 토큰이 옛 토큰과 다르면 새
    토큰과 같은지 보지 않고 끝내, 감사 `remote.token_rotated`와 `rotated_at`이 남지 않는다. 의심하는 까닭 — 설계 §3.2는 교체를 감사에
    남긴다고 한다. 앵커 — `crates/orbivisor-api/src/remote_tokens.rs::store_token`.
  - 결함 의심: 매니페스트의 미리 확인이 이름 `token`을 막지 않는다. 지금 동작 — `probe`만 막아 계획은 통과하고 적용에서 400이 된다. 의심하는
    까닭 — 등록 처리기는 두 이름을 같이 막는다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/remote.rs::RemoteAdapter`.
  - 노드가 멈추면 진행 중인 토큰 교체와 새 토큰 쓰기가 그 자리에서 끊겨 새 토큰을 잃을 수 있다. 설계 §3.2와 계획 122의 "남는 것"은 새 토큰을
    잃으면 계열이 폐기되고 사람이 다시 받는 것을 알려진 결과로 적었지만, 노드가 멈추는 경우는 말하지 않는다. 앵커 —
    `crates/orbivisor-api/src/fleet_collector.rs::run`, `crates/orbivisor-api/src/remote_tokens.rs::keep`.
  - 원격에 오래 닿지 못해 기한 읽기부터 실패하면 `status.token.error`가 비어, 교체 가능 토큰은 기한이 지나도 경보가 울리지 않는다. `keep`의
    주석은 상태 수집의 `reachable`이 알린다고 하지만 그 상태를 보는 경보 조건은 찾지
    못했다. 웹은 지난 기한을 교체 가능 여부와 관계없이 끝난 것으로 보여 서버의 경보와 다르다.
  - 토큰 확인은 원격을 하나씩 차례로 보고 상태 수집과 같은 반복 안에서 돈다. 답이 느린 원격이 여럿일 때 수집이 얼마나 밀리는지는 재지 않았다.
  - `POST /remotes/token`이 30초를 넘겨 끊기면 원격의 세션을 닫지 않고, 이미 만든 토큰이 있으면 원격에 남는 것으로 읽힌다.
  - 백업 작업의 원격 복제나 복구 계획이 가리키는 원격은 지우기가 막지 않는다. 그 뒤의 동작은 각 capability에서 볼 일이다.
