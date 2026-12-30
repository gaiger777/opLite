# login-sessions

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 5, 9, 13, 46, 74, 115, 127, 161, 171, 179, 193 · 안내서 `docs/guide/access.md#로그인과-세션`, `docs/guide/cluster.md#세션-공유`

## Purpose

로그인은 사용자 이름과 비밀번호를 확인해 세션을 만들고, 브라우저는 그 세션의 쿠키로 API를 부른다. 세션은 클러스터 저장소에 있어 앞단이 어느
노드로 보내도 이어지고, 로그아웃이나 비밀번호 변경은 모든 노드에서 통한다. CLI는 같은 로그인으로 API 토큰을 하나 만들어 로그인 파일에 두고 쓴다.
웹 UI 사용자와 `orbivisorctl`을 쓰는 운영자가 쓴다.

## Requirements

### Requirement: 맞는 이름과 비밀번호에만 세션을 준다

API는 `POST /auth/login`이 받은 이름의 로컬 사용자가 있고 비밀번호가 맞으면 200과 세션 쿠키로 답하고, 사용자가 없거나 비밀번호가 틀리면 어느
쪽인지 가리지 않고 401 `invalid_credentials`로 거절해야 한다(SHALL).

#### Scenario: 맞는 비밀번호

- **WHEN** 사용자 `admin`이 맞는 비밀번호로 `{"username": "admin", "password": "<비밀번호>"}`를 보낸다
- **THEN** 200이고 본문에 사용자의 `id`, `name`, `role`이 있으며 `Set-Cookie`에 세션 쿠키가 있다
- **AND** 그 쿠키로 부른 `GET /auth/whoami`는 200이다

#### Scenario: 틀린 비밀번호와 없는 사용자

- **WHEN** `admin`의 틀린 비밀번호로, 이어서 없는 사용자 `nobody`로 로그인한다
- **THEN** 둘 다 401 `invalid_credentials`이고 메시지는 `wrong username or password`로 같다
- **AND** 없는 사용자도 가짜 해시와 비교해 비밀번호 확인에 드는 시간을 같게 한다

#### Scenario: SAML 영역을 비밀번호로 요청한다

- **WHEN** SAML 영역을 `realm`에 넣어 `POST /auth/login`을 호출한다
- **THEN** 400 `invalid_request`다

#### Scenario: 영역을 적지 않거나 local로 적는다

- **WHEN** `realm`을 빼거나 `"realm": "local"`로 로그인한다
- **THEN** 로컬 사용자로 확인한다

### Requirement: 세션 쿠키는 두 이름에 같은 값으로 준다

API는 허용 출처의 요청이 아닌 로그인에 성공하면 `orbivisor_session`과 옛 이름 `opl_session` 두 쿠키를 같은 값과 같은 속성(`Path=/`, `HttpOnly`, `SameSite=Strict`,
정식 세션의 수명과 같은 `Max-Age`, 기본 43,200초)으로 줘야 한다(SHALL).

#### Scenario: 로그인 응답의 쿠키

- **WHEN** 같은 출처에서 로그인한다
- **THEN** `Set-Cookie`가 두 줄이고 첫 줄은 `orbivisor_session=`으로, 둘째 줄은 `opl_session=`으로 시작하며 나머지는 같다

#### Scenario: orbivisord가 여는 API

- **WHEN** `orbivisord`의 HTTPS API로 로그인한다
- **THEN** 두 쿠키에 `Secure`도 있다

### Requirement: 두 쿠키의 값이 다르면 옛 이름을 먼저 보고 새 이름을 거기에 맞춘다

API는 두 이름의 쿠키 값이 다르면 `opl_session`의 세션을 먼저 쓰고, 그 세션을 쓸 수 없을 때만 `orbivisor_session`의 세션을 쓰며, 옛 이름 쪽을 골랐으면
응답에서 `orbivisor_session`을 그 값으로 다시 써야 한다(SHALL).

#### Scenario: 둘 다 살아 있다

- **GIVEN** `orbivisor_session`은 `admin`의 세션이고 `opl_session`은 그 뒤 옛 판의 노드에서 로그인한 `viewer`의 세션이다
- **WHEN** 두 쿠키로 `GET /auth/whoami`를 부른다
- **THEN** 200이고 `name`은 `viewer`다
- **AND** 응답의 `Set-Cookie`는 `viewer`의 값을 담은 `orbivisor_session` 한 줄이고 속성은 로그인 때와 같다

#### Scenario: 옛 이름의 세션을 쓸 수 없다

- **GIVEN** `opl_session`의 세션이 끝났거나, 그 뒤 비밀번호가 바뀐 세션이다
- **WHEN** 살아 있는 `orbivisor_session`과 함께 보낸다
- **THEN** `orbivisor_session`의 사용자로 200이고 쿠키를 다시 쓰지 않는다

#### Scenario: 한 이름만 있거나 값이 같다

- **WHEN** 두 이름 가운데 하나만 보내거나 같은 값으로 둘을 보낸다
- **THEN** 그 세션으로 받고 쿠키를 다시 쓰지 않는다

### Requirement: 세션은 클러스터에 두어 모든 노드가 함께 본다

API는 모든 노드가 기능 `shared-sessions`를 알리면 로그인 세션을 종류 `session`의 리소스로 클러스터 저장소에 두고, 쿠키 값은 저장하지 않고 그
SHA-256만 이름으로 남겨야 한다(SHALL).

#### Scenario: 다른 노드로 간 요청

- **GIVEN** 노드 A에서 로그인했다
- **WHEN** 그 쿠키로 노드 B에 `GET /auth/whoami`를 부른다
- **THEN** 200이고 같은 사용자다

#### Scenario: 저장된 내용

- **WHEN** 로그인한 뒤 클러스터의 `session` 리소스를 본다
- **THEN** 이름은 쿠키 값의 SHA-256(16진수)이고 리소스 어디에도 쿠키 값이 없다

### Requirement: 정식 세션 수명은 최대 12시간이다

API는 정식 세션에 기본 12시간을 적용하되 SAML에서 받은 남은 세션 시간이 더 짧으면 그만큼으로 줄여 쿠키와 세션 기한을 함께 정하고 만료 뒤에는 401 `unauthorized`로 거절해야 한다(SHALL).

#### Scenario: SAML 세션의 남은 시간

- **WHEN** SAML 응답에 IdP 세션 종료까지 약 600초가 남았다
- **THEN** 새 쿠키의 `Max-Age`는 600초 이하이고 클러스터 세션과 메모리 세션에도 같은 수명을 쓴다
- **AND** 종료 시각이 없거나 남은 시간이 48시간이면 43,200초다

#### Scenario: 만료 시각

- **WHEN** 로컬 비밀번호로 정식 세션을 만든다
- **THEN** 세션의 `expires_at`은 지금부터 12시간 뒤이고 요청을 보내도 늘어나지 않는다

#### Scenario: 만료된 세션

- **GIVEN** 세션의 `expires_at`이 지났고 아직 지워지지 않았다
- **WHEN** 그 쿠키로 노드 A와 B에 요청한다
- **THEN** 둘 다 401이다

### Requirement: 세션은 요청마다 주인의 지금 기록과 맞춘다

API는 쿠키 요청마다 해당 노드에 반영된 사용자 기록을 다시 읽어, 주인이 없거나 비활성 상태이거나 세션을 만들 때의 세션 세대(`session_epoch`)가 지금과 다르면 401
`unauthorized`로 거절해야 한다(SHALL).

#### Scenario: 세션 세대가 올랐다

- **GIVEN** `alice`가 노드 B에서 로그인한 뒤 노드 A에서 비밀번호가 바뀌어 세션 세대가 1 올랐다(세대를 올리는 계기는 `users`·`auth-realms`·`two-factor`·`scim-provisioning`이 다룬다)
- **WHEN** 노드 B에 변경이 반영된 뒤 옛 쿠키로 요청한다
- **THEN** 401 `unauthorized`다

#### Scenario: IdP에서 계정을 끈 뒤 다시 켰다

- **WHEN** 세션이 있는 계정을 SCIM으로 비활성화했다가 다시 활성화한다
- **THEN** 이전 쿠키의 `GET /auth/whoami`는 두 상태 모두 401이다
- **AND** 노드 A에서 상태를 바꾸고 노드 B에 각 변경이 반영된 뒤 기존 관리자 쿠키로 노드 B의 `GET /users`를 호출해도 두 번 모두 401이다

#### Scenario: 옛 세션을 지우지 못했다

- **GIVEN** 비밀번호는 바뀌었지만 옛 세션 리소스를 지우는 쓰기가 실패했다
- **WHEN** 옛 쿠키로 요청한다
- **THEN** 세대가 달라 401이고, 비밀번호 바꾸기의 답은 200이며, 남은 세션은 리더의 정리가 지운다

#### Scenario: 주인을 지웠다

- **GIVEN** 로그인해 있는 `bob`을 관리자가 지웠다
- **WHEN** `bob`의 쿠키로 요청한다
- **THEN** 세션 리소스가 아직 남아 있어도 401이다

### Requirement: 세션 공유를 모르는 노드가 있으면 로그인한 노드에서만 쓴다

API는 노드 하나라도 `shared-sessions`를 알리지 않거나 진행 중인 롤백의 대상 판이 이 기능을 지원하지 않으면, 새 세션을 클러스터에 쓰지 않고
로그인을 받은 노드의 메모리에만 둬야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중의 로그인

- **GIVEN** `shared-sessions`를 알리지 않은 노드가 남아 있다
- **WHEN** 노드 A에서 로그인한다
- **THEN** 노드 A에서는 200이고 노드 B에서는 401이며, 클러스터에 `session` 리소스가 생기지 않는다

#### Scenario: 노드가 다시 시작한다

- **GIVEN** 노드 A의 메모리에만 있는 세션이다
- **WHEN** 노드 A의 `orbivisord`가 다시 시작한다
- **THEN** 그 쿠키는 401이고 다시 로그인해야 한다

#### Scenario: 세션 공유가 없는 판으로 롤백하는 동안의 로그인

- **GIVEN** 모든 노드가 `shared-sessions`를 알리지만 끝나지 않은 롤백의 `rollback.features`에는 이 기능이 없다
- **WHEN** 사용자가 노드 A에서 로그인해 새 세션을 받는다
- **THEN** 노드 A의 메모리에만 세션이 생기고 Raft에 해당 `session` 리소스가 생기지 않는다

### Requirement: 과반수가 없으면 로그인한 노드에서만 쓰는 세션을 준다

API는 클러스터에 과반수가 없거나 세션 쓰기가 리더에 닿지 못하면(시간 초과, 연결 실패, 리더 아님) 비밀번호가 맞은 로그인을 실패시키지 않고 그 노드의
메모리에만 있는 세션을 줘야 한다(SHALL).

#### Scenario: 과반수를 잃은 노드

- **GIVEN** 두 노드 가운데 하나가 멈춰 남은 노드가 과반수를 잃었다
- **WHEN** 남은 노드에서 `admin`으로 로그인한다
- **THEN** 쓰기 제한 시간을 기다리지 않고 200이고, 그 쿠키로 `GET /vms`를 읽을 수 있다
- **AND** 클러스터에 `session` 리소스가 없고, 다른 노드에서는 그 쿠키를 쓸 수 없다

#### Scenario: 둘째 단계가 남은 사용자

- **GIVEN** 과반수를 잃었고, `carol`에게 2단계 인증 요소가 있거나 정책이 2단계 인증을 요구한다
- **WHEN** `carol`이 맞는 비밀번호로 로그인한다
- **THEN** 200이지만 그 노드의 메모리에만 있는 대기 세션이고, 둘째 단계와 강제 등록이 503 `cluster_no_quorum`이라 로그인을 끝내지 못한다(`two-factor`의 "과반수가 없다")

#### Scenario: 과반수가 돌아온 뒤

- **GIVEN** 과반수가 없을 때 노드 A에서 로그인했고, 그 뒤 과반수가 돌아왔다
- **WHEN** 그 쿠키로 노드 A와 B에 요청한다
- **THEN** 세션을 클러스터로 옮기지 않으므로 A에서만 200이고 B에서는 401이다
- **AND** 노드 B에서 로그아웃하면 로그아웃 표시로 A에서도 끝난다

### Requirement: 한 사용자의 클러스터 세션은 32개까지다

API는 새 세션을 클러스터에 만들기 전에 그 사용자의 세션이 32개 이상이면 새 세션까지 32개가 되도록 `expires_at`이 이른 것부터 지워야 한다(SHALL).

#### Scenario: 33번째 로그인

- **GIVEN** `admin`의 세션이 32개 있다
- **WHEN** `admin`으로 한 번 더 로그인한다
- **THEN** 가장 먼저 끝날 세션 하나가 지워져 32개이고, 새 세션은 200으로 쓸 수 있다

#### Scenario: 오래된 세션을 지우지 못했다

- **WHEN** 한도 때문에 지우려던 세션의 쓰기가 실패한다
- **THEN** 노드 로그에 경고만 남기고 새 세션을 만든다(그 사용자의 세션이 32개를 넘을 수 있다)

### Requirement: 로그아웃은 세션을 모든 노드에서 끝내고 쿠키를 지운다

API는 `POST /auth/logout`을 받으면 보낸 세션 쿠키의 세션을(두 이름의 값이 다르면 둘 다) 끝내고, 세션이 있었는지와 상관없이 204와 두 이름의 쿠키를
`Max-Age=0`으로 지우는 `Set-Cookie`로 답해야 한다(SHALL).

#### Scenario: 다른 노드에서 로그아웃한다

- **GIVEN** 노드 A에서 로그인했다
- **WHEN** 그 쿠키로 노드 B에 `POST /auth/logout`을 부른다
- **THEN** 204이고 `session` 리소스가 지워지며, 노드 A에서도 그 쿠키는 401이다
- **AND** `Set-Cookie`는 `orbivisor_session=;`과 `opl_session=;` 두 줄이고 둘 다 `Max-Age=0`이다

#### Scenario: 이미 끝난 세션

- **WHEN** 이미 로그아웃한 쿠키로, 또는 쿠키 없이 로그아웃한다
- **THEN** 204다

#### Scenario: 두 이름의 값이 다르다

- **GIVEN** 두 쿠키가 서로 다른 살아 있는 세션이다
- **WHEN** 두 쿠키를 함께 보내 로그아웃한다
- **THEN** 두 세션 모두 401이 된다

### Requirement: 세션을 지우지 못한 로그아웃은 실패로 답한다

API는 클러스터에 있는 세션을 지우는 쓰기가 실패하면 로그아웃을 5XX로 답하고 쿠키를 지우지 않아야 한다(SHALL).

#### Scenario: 과반수가 없을 때의 로그아웃

- **GIVEN** 클러스터에 있는 세션으로 로그인해 있고, 그 뒤 과반수를 잃었다
- **WHEN** `POST /auth/logout`을 부른다
- **THEN** 쓰기 제한 시간 10초가 지난 뒤 503 `cluster_no_quorum`이고 응답에 `Set-Cookie`가 없다

### Requirement: 다른 노드의 메모리에만 있는 세션도 로그아웃으로 끝난다

API는 모든 노드가 `shared-sessions`를 알리고 과반수가 있을 때 로그아웃한 쿠키의 세션이 이 노드의 메모리에도 클러스터에도 없으면 그 쿠키의 해시 이름으로 이미 끝난 `session`(로그아웃 표시)을 클러스터에 남기고,
메모리 세션을 쓸 때마다 같은 이름의 끝난 `session`이 있으면 거절해야 한다(SHALL).

#### Scenario: 업그레이드 중에 만든 세션을 다른 노드에서 끝낸다

- **GIVEN** 노드 A의 메모리에만 있는 세션이 있고, 그 뒤 모든 노드가 `shared-sessions`를 알린다
- **WHEN** 노드 B에서 그 쿠키로 로그아웃한다
- **THEN** 204이고 주인이 없는 `session` 하나가 생기며, 노드 A에서 그 쿠키는 401이다
- **AND** 다시 로그아웃해도 표시는 하나 그대로다

#### Scenario: 과반수가 없거나 세션 공유를 모르는 노드가 있다

- **WHEN** 그런 때 모르는 쿠키로 로그아웃한다
- **THEN** 표시를 남기지 않고 204다

### Requirement: 로그아웃 표시는 수를 제한한다

API는 인증 없이 부르는 로그아웃으로 로그아웃 표시가 쌓이지 않게, 표시를 남기는 로그아웃을 클라이언트 주소의 로그인 실패로 세고, 그 주소가 막혔거나
표시가 2,000개이거나 쿠키가 16진수 64자가 아니면 표시를 남기지 않고 204로 답해야 한다(SHALL).

#### Scenario: SAML 요청의 일회성 표시와 구분한다

- **WHEN** 주인 없는 세션에 로그아웃 표시 1,999개와 SAML 사용 표시 1개가 있다
- **THEN** `epoch=0`인 1,999개만 상한에 포함하고 `epoch=1`인 SAML 표시는 제외한다

#### Scenario: 한 주소에서 되풀이한다

- **WHEN** 한 주소에서 서로 다른 모르는 쿠키로 30번 로그아웃한다
- **THEN** 30번 모두 204이고 표시는 20개만 생긴다

### Requirement: 리더가 쓸 수 없는 세션을 지운다

리더는 정리 주기(`tick_secs`, 기본 10초)마다 사용자의 세션 중 `expires_at`이 지났거나, 주인이 없거나, 만든 뒤 주인의 세션 세대가 바뀐 `session`을 한 번에 200개까지 지우고, 로그아웃 표시는 남긴 지
12시간이 지난 뒤에 지워야 한다(SHALL).

#### Scenario: 만료된 세션

- **GIVEN** 1초 전에 만료된 세션과 1시간 뒤에 만료되는 세션이 있다
- **WHEN** 리더의 정리가 돈다
- **THEN** 앞의 것만 지워진다

#### Scenario: 로그아웃 표시

- **GIVEN** 로그아웃 표시가 있다
- **WHEN** 12시간이 지나기 전과 지난 뒤에 정리가 돈다
- **THEN** 앞에는 남고(표시가 끝내려던 메모리 세션이 그때까지 살 수 있다) 뒤에는 지워진다

### Requirement: 마지막 사용 시각은 60초에 한 번까지만 적는다

노드는 사용자 활동으로 치는 쿠키 요청(머리글 `Orbivisor-Idle: 1`이 없는 것)을 받으면 세션의 `last_used`가 60초 이상 지났을 때만 세션마다 60초에 한 번까지 지금 시각을 적고, 그 쓰기를 기다리지 않고 요청에
답해야 한다(SHALL).

#### Scenario: 1분 안에 다시 쓴다

- **WHEN** 로그인한 직후 같은 쿠키로 요청한다
- **THEN** 세션 리소스의 리비전이 그대로다

#### Scenario: 1분이 지난 뒤 쓴다

- **GIVEN** `last_used`가 2분 전이다
- **WHEN** 같은 쿠키로 요청한다
- **THEN** 200이고 곧 `last_used`가 지금으로 바뀐다

### Requirement: 로그인한 때를 본인에게만 알린다

API는 대화형 로그인이 끝날 때마다 사용자의 마지막 로그인 때를 적고 앞의 값을 그 앞 로그인 때로 옮겨, `GET /auth/whoami`의 `last_login_at`과
`previous_login_at`으로 본인에게만 보여야 한다(SHALL).

#### Scenario: 두 번째 로그인

- **GIVEN** `erin`이 전에 한 번 로그인했다
- **WHEN** 다시 로그인해 `GET /auth/whoami`를 부른다
- **THEN** `previous_login_at`은 앞 로그인의 때이고 `last_login_at`은 그보다 이르지 않다
- **AND** 관리자의 `GET /users`에는 두 칸이 없다

#### Scenario: 토큰으로 부른다

- **WHEN** `erin`의 API 토큰으로 요청한다
- **THEN** 로그인으로 세지 않아 두 값이 그대로다

#### Scenario: 과반수가 없다

- **WHEN** 과반수가 없는 노드에서 로그인한다
- **THEN** 로그인은 되고 때는 적지 않는다

### Requirement: whoami는 지금 주체와 요청을 받은 노드를 알린다

API는 유효한 세션 쿠키나 API 토큰이 붙은 `GET /auth/whoami`에 사용자의 `user`(id), `name`, `role`과 요청을 받은 `node`의 `id`·`name`으로 답하고, 자격이 없으면
401 `unauthorized`로 거절해야 한다(SHALL).

#### Scenario: 노드 목록을 읽지 못하는 사용자

- **GIVEN** 전역 역할이 `none`이라 `GET /nodes`가 빈 목록인 사용자다
- **WHEN** `GET /auth/whoami`를 부른다
- **THEN** 200이고 `role`은 `none`이며 `node`는 요청을 받은 노드의 id와 이름이다

#### Scenario: 자격이 없다

- **WHEN** 쿠키도 토큰도 없이 부른다
- **THEN** 401 `unauthorized`다

#### Scenario: 클러스터 식별

- **WHEN** `GET /auth/whoami`를 처리할 때 로컬 클러스터의 식별자를 읽어 정규화할 수 있다
- **THEN** 응답에 `cluster_id`가 들어간다
- **AND** 식별자를 구하지 못하면 그 칸만 생략한다

### Requirement: 로그인과 로그아웃을 비밀번호 없이 감사 로그에 남긴다

API는 경고문 동의 확인을 지난 로그인의 상태와 `username=<이름>`을, 로그아웃에는 끝낸 세션의 사용자를 감사 로그에 적고, 비밀번호와 이름의 꼴이 아닌 사용자
이름은 적지 않아야 한다(SHALL).

#### Scenario: 실패한 로그인

- **WHEN** `admin`으로 틀린 비밀번호를, 이어서 이름의 꼴이 아닌 `Not A Name`으로 로그인한다
- **THEN** `POST /auth/login` 401 항목이 둘이고 설명은 `username=admin`과 `username=<invalid>`이며 `user`는 비어 있다

#### Scenario: 성공한 로그인

- **WHEN** `admin`이 맞는 비밀번호로 로그인한다
- **THEN** 200 항목의 `user`는 `admin`, `auth`는 `session`이고, 감사 로그 파일 어디에도 보낸 비밀번호가 없다

#### Scenario: 로그아웃

- **WHEN** `admin`의 세션으로 로그아웃하고, 이어서 쿠키 없이 로그아웃한다
- **THEN** 첫 항목의 `user`는 `admin`이고 둘째 항목은 사용자가 없다
- **AND** 두 이름의 쿠키가 서로 다른 세션이면 옛 이름 쪽 사용자를 적는다

#### Scenario: 이름이나 항목이 남지 않는 때

- **WHEN** 동의를 요구하는 경고문에 동의하지 않아 로그인이 400 `notice_not_acknowledged`로 끝난다
- **THEN** 항목에 `username=`이 없다(이름을 적기 전에 거절한다)
- **AND** 실패한 로그인처럼 사용자가 없는 항목은 클라이언트 주소마다 1분에 60개까지만 남는다(`audit-recording`)

### Requirement: CLI login은 세션으로 API 토큰을 만들고 세션을 닫는다

CLI는 `login`을 받으면 `--user`(기본 `admin`)와 `--realm`(기본 `local`)으로 로그인해 이름이 `oplctl-`로 시작하는 API 토큰을 만들고, 로그인에 쓴 세션을
로그아웃한 뒤 그 토큰을 로그인 파일에 저장해야 한다(SHALL).

#### Scenario: 비밀번호 파일로 로그인한다

- **GIVEN** 그 서버의 CA를 이미 저장했다
- **WHEN** `orbivisorctl login --server https://10.0.0.11:8006 --user alice --password-file pw`를 부른다
- **THEN** 차례로 `POST /auth/login`, `POST /tokens`, `POST /auth/logout`을 부른다(비밀번호는 파일 끝의 줄바꿈을 뺀 것이다)
- **AND** `logged in to https://10.0.0.11:8006 as alice`를 출력하고, 영역 사용자면 서버가 정한 이름(`alice@corp`)을 보인다

#### Scenario: 영역을 준다

- **WHEN** `--realm corp`를 주거나 주지 않는다
- **THEN** 로그인 본문에 `"realm": "corp"`를 넣거나 `realm` 칸을 넣지 않는다

#### Scenario: 둘째 단계가 남았다

- **GIVEN** 로그인 응답에 `second_factor`가 있다
- **WHEN** `--code`를 주고 부른다
- **THEN** 같은 쿠키로 `POST /auth/login/second-factor`를 먼저 보내고, 통과한 뒤에만 `POST /tokens`를 부른다(코드의 꼴과 묻기는 `two-factor`)

#### Scenario: 서버가 거절한다

- **WHEN** 서버가 `POST /auth/login`을 거절한다
- **THEN** `login failed: <서버의 메시지>`로 끝나고 토큰을 만들지 않으며 로그인 파일은 그대로다

#### Scenario: 토큰의 기한

- **WHEN** 로그인해 토큰을 만든다
- **THEN** 요청에 기한을 넣지 않으므로 서버의 기본 기한(90일, 정책 `max_days`가 더 짧으면 그것 — `api-tokens`)이 지나면 다시 로그인해야 한다

#### Scenario: SAML 영역

- **WHEN** `--realm adfs`를 주고 서버가 `adfs`의 종류를 `saml`로 알린다
- **THEN** 비밀번호 로그인을 보내지 않고 웹에서 API 토큰을 만들어 `orbivisorctl login --token-file`로 쓰도록 안내한다

#### Scenario: OIDC 영역

- **WHEN** `--realm okta`를 주고 서버의 로그인 영역 목록에 `okta`가 `oidc`로 있다
- **THEN** 비밀번호를 묻지 않고 `orbivisorctl login --token-file`을 쓰라는 오류로 끝나며 로그인을 보내지 않는다

### Requirement: 웹에서 만든 토큰으로 CLI에 로그인할 수 있다

CLI는 `login --token-file <파일|->`을 받으면 그 토큰으로 `GET /auth/whoami`를 불러 200일 때만 로그인 파일에 저장해야 한다(SHALL).

#### Scenario: 받는 토큰

- **WHEN** 웹 UI에서 만든 토큰이 든 파일로 로그인한다
- **THEN** `whoami`가 알린 이름으로 `logged in to <서버> as <이름>`을 출력하고 그 토큰을 저장한다

#### Scenario: 받지 않는 토큰

- **WHEN** 서버가 그 토큰을 401로 거절한다
- **THEN** `the API token was not accepted`로 실패하고 로그인 파일을 만들지 않는다

#### Scenario: 비밀번호 로그인과 함께 준다

- **WHEN** `--token-file`을 `--user`·`--realm`·`--password-file`·`--code` 가운데 하나와 함께 준다
- **THEN** 인자 오류로 끝난다

### Requirement: 처음 로그인하는 HTTPS 서버는 CA 지문을 확인한다

CLI는 HTTPS 서버에 처음 로그인하면 서버의 클러스터 CA를 받아 `--ca-fingerprint`와 같을 때만 비밀번호나 토큰을 보내고, 그 CA를 저장해 다음부터 서버
인증서를 그 CA로만 확인해야 한다(SHALL).

#### Scenario: 지문을 주지 않는다

- **WHEN** 저장한 CA가 없는 서버에 `--ca-fingerprint` 없이 로그인한다
- **THEN** 받은 CA의 지문을 담은 오류로 끝나고 로그인하지 않는다

#### Scenario: 지문이 다르다

- **WHEN** `--ca-fingerprint sha256:00`으로 로그인한다
- **THEN** `the server's cluster CA does not match`를 담은 오류로 끝난다

#### Scenario: 같은 서버에 다시 로그인한다

- **GIVEN** 그 서버에 로그인해 CA를 저장했다
- **WHEN** `--ca-fingerprint` 없이 다시 로그인한다
- **THEN** 저장한 CA로 확인해 로그인한다

#### Scenario: HTTP 서버

- **WHEN** `--server http://127.0.0.1:8006`으로 지문 없이 로그인한다
- **THEN** CA를 받지 않고 로그인하며 로그인 파일에 `ca_pem`이 없다

### Requirement: login --system-ca는 서버를 OS 신뢰 저장소로 확인한다

CLI는 `login --system-ca`를 받으면 클러스터 CA를 받지 않고 서버 인증서를 OS 신뢰 저장소로 확인하며, 그 방식을 저장해 다음 명령과 같은 서버의 다음
로그인에도 써야 한다(SHALL).

#### Scenario: 방식을 기억한다

- **WHEN** `--system-ca`로 로그인한 뒤 같은 서버에 옵션 없이 다시 로그인한다
- **THEN** 두 번 다 로그인 파일의 `system_ca`는 `true`이고 `ca_pem`이 없다

#### Scenario: 클러스터 CA로 돌아간다

- **GIVEN** `--system-ca`로 로그인했다
- **WHEN** 같은 서버에 `--ca-fingerprint`를 주거나 다른 서버에 로그인한다
- **THEN** 클러스터 CA로 확인하고 `system_ca`를 저장하지 않는다
- **AND** `--system-ca`와 `--ca-fingerprint`를 함께 주면 인자 오류다

### Requirement: CLI는 login이 만든 토큰만 서버에서 지운다

CLI는 `logout`과 같은 서버의 다시 로그인에서 저장해 둔 이전 토큰을 버릴 때, 서버에 있는 그 토큰의 이름이 `oplctl-`로 시작할 때만 서버에서도 지우고, 다시
로그인에서는 새 토큰을 저장한 뒤에 지워야 한다(SHALL).

#### Scenario: login이 만든 토큰으로 로그아웃한다

- **WHEN** `logout`을 부른다
- **THEN** 서버의 그 토큰을 지우고 로그인 파일에서 토큰을 뺀 뒤 `logged out`을 출력한다
- **AND** 그 뒤의 명령은 `orbivisorctl login`을 하라는 오류로 끝난다

#### Scenario: 웹에서 만든 토큰으로 로그아웃한다

- **GIVEN** 이름이 `laptop`인 토큰을 `--token-file`로 저장했다
- **WHEN** `logout`을 부른다
- **THEN** 서버의 토큰은 두고 로그인 파일에서만 빼며 `the token stays valid on the server; delete it in the web UI`를 출력한다

#### Scenario: 같은 서버에 다시 로그인한다

- **WHEN** login이 만든 토큰이 저장된 채 같은 서버에 다시 로그인한다
- **THEN** 새 토큰을 저장한 뒤 이전 토큰을 지워 서버에 login 토큰이 하나만 남는다
- **AND** 이전 토큰이 `laptop`이거나 새 토큰과 같으면 지우지 않는다

#### Scenario: 다른 서버에 로그인한다

- **WHEN** 저장한 것과 다른 주소로 로그인한다(끝의 `/`만 다르면 같은 주소로 본다)
- **THEN** 로그인 파일의 서버와 토큰을 새것으로 바꾸고, 앞 서버의 이전 토큰은 지우지 않는다

#### Scenario: 토큰이 서버에서 이미 지워졌다

- **WHEN** 웹에서 그 토큰을 지운 뒤 `logout`을 부른다
- **THEN** 로그인 파일에서 토큰을 빼고 `logged out`을 출력하며 종료 코드 0으로 끝난다

### Requirement: 로그인 파일은 주인만 읽는다

CLI는 서버 주소·토큰·CA를 로그인 파일(기본 `~/.config/orbivisor/orbivisorctl.json`, `--config`로 바꿈)에 권한 0600으로 쓰고, 임시 파일에 다 쓴 뒤 이름을 바꿔 넣어야
한다(SHALL).

#### Scenario: 권한이 느슨한 파일이 있다

- **GIVEN** 로그인 파일이 0644로 있다
- **WHEN** 다시 저장한다
- **THEN** 파일의 권한은 0600이고 저장한 값이 그대로 읽힌다

### Requirement: 옛 로그인 파일은 읽기만 하고 토큰은 지운다

CLI는 `--config`(또는 `ORBIVISOR_CONFIG`)를 주지 않았고 새 기본 파일이 없으면 옛 `~/.config/opl/oplctl.json`을 읽어 쓰되, 저장은 새 파일에 하고 `login`과 `logout`이 끝나면 옛 파일의
토큰을 지워야 한다(SHALL).

#### Scenario: 옛 CLI에서 로그인해 둔 사용자

- **GIVEN** 옛 파일만 있다
- **WHEN** 명령을 부른다
- **THEN** 옛 파일의 서버와 토큰을 쓴다
- **AND** 새 파일이 생긴 뒤로는 새 파일만 읽는다

#### Scenario: 로그아웃한다

- **GIVEN** 옛 파일에 토큰이 있다
- **WHEN** `logout`을 부른다
- **THEN** 옛 파일의 토큰이 지워지고 나머지 칸은 남는다(옛 파일이 없으면 만들지 않는다)

#### Scenario: 옛 파일을 고칠 수 없다

- **GIVEN** 새 로그인 파일이 있고, 옛 파일의 내용은 JSON이 아니다
- **WHEN** `logout`을 부른다
- **THEN** 새 파일의 토큰은 지워지고 `warning: cannot clear the token in the old login file`을 stderr에 낸 뒤 종료 코드 0으로 끝난다

### Requirement: CLI는 고른 서버나 저장한 서버에 저장한 토큰을 보낸다

CLI는 API를 부르는 명령에서 `--server`(없으면 환경 변수 `ORBIVISOR_SERVER`)의 주소, 그것도 없으면 로그인 파일의 서버에 로그인 파일의 토큰으로 요청해야
한다(SHALL).

#### Scenario: 저장한 서버

- **GIVEN** `orbivisorctl login --server https://10.0.0.11:8006`으로 로그인했다
- **WHEN** `--server` 없이 `orbivisorctl vm list`를 부른다
- **THEN** `https://10.0.0.11:8006`에 저장한 토큰으로 요청한다

#### Scenario: 이번만 다른 노드에 묻는다

- **WHEN** `--server https://10.0.0.12:8006`을 주고 `orbivisorctl vm list`를 부른다
- **THEN** 같은 토큰으로 그 주소에 요청하고 로그인 파일의 서버는 바꾸지 않는다

#### Scenario: 저장한 서버가 없다

- **WHEN** 로그인 파일도 `--server`도 없이 `login`이나 다른 API 명령을 부른다
- **THEN** `login`은 `--server is required for the first login`, 다른 명령은 `not logged in`으로 시작해 `orbivisorctl login --server <url>`을 하라는 오류로 실패한다

#### Scenario: 로그아웃한 뒤 다시 로그인한다

- **GIVEN** `logout`이 로그인 파일에서 토큰만 뺐다
- **WHEN** `--server`와 `--ca-fingerprint` 없이 `login`을 부른다
- **THEN** 남아 있는 서버 주소와 CA(또는 `system_ca`)로 로그인한다

### Requirement: 로그인 화면은 비밀번호로 로그인할 영역이 둘 이상일 때만 고르게 한다

웹 로그인 화면은 `GET /auth/realms`에 로컬·LDAP 영역이 둘 이상일 때만 영역 고르기를 보여 고른 영역으로 로그인하고, 로그인이 거절되면 화면에 남아 오류
코드에 맞는 문구를 보여야 한다(SHALL).

#### Scenario: LDAP 영역이 있다

- **GIVEN** 영역이 `local`, 표시 이름이 `Corp directory`인 LDAP `corp`, 표시 이름이 없는 LDAP `lab`이다
- **WHEN** 로그인 화면을 연다
- **THEN** 고르기의 처음 값은 `local`이고 보기는 "로컬 사용자", `Corp directory`, `lab`이다
- **AND** `corp`를 고르면 로그인 본문에 `"realm": "corp"`를 넣고, `local`이면 `realm` 칸을 넣지 않는다

#### Scenario: SSO와 비밀번호 영역이 함께 있다

- **WHEN** 서버가 `local`, LDAP `corp`, OIDC `okta`와 SAML `adfs`를 알린다
- **THEN** 고르기에 `local`과 `corp`만 나오고 SAML 링크는 `/api/v1/auth/saml/adfs/start`를 가리킨다

#### Scenario: 나머지 영역이 OIDC뿐이다

- **GIVEN** 영역이 `local`과 OIDC `okta`뿐이다
- **WHEN** 로그인 화면을 연다
- **THEN** 영역 고르기가 없고 비밀번호 칸은 로컬 사용자로만 로그인한다(`okta`로 가는 링크는 `oidc-sso`)

#### Scenario: 영역 목록을 읽지 못한다

- **WHEN** `GET /auth/realms`가 실패한다
- **THEN** 영역 고르기 없이 로컬 사용자로만 로그인할 수 있다

#### Scenario: 로그인이 거절된다

- **WHEN** 로그인의 답이 401 `invalid_credentials`, 403 `no_role`, 503 `realm_unavailable`, 429 `too_many_attempts` 가운데 하나다
- **THEN** 로그인 화면에 남아 차례로 이름이나 비밀번호가 틀렸다, 디렉터리 계정에 역할이 없다, 디렉터리에 연결할 수 없다, 시도가 너무 많다는 문구를 보인다

### Requirement: 웹은 로그인한 뒤 이 사이트의 원래 화면으로만 돌아간다

웹은 로그인하지 않은 사용자를 `/login?next=<보던 주소>`로 보내고, 로그인하면 `next`가 `/`로 시작하는 같은 출처의 주소일 때만 그리로, 아니면 `/`로 보내야
한다(SHALL).

#### Scenario: 보던 화면으로 돌아간다

- **WHEN** 로그인하지 않고 `/somewhere`를 연 뒤 `/login` 화면에서 로그인한다
- **THEN** `/somewhere`로 돌아간다

#### Scenario: 다른 사이트의 주소

- **WHEN** `next`가 `//evil.example`이나 `https://evil.example`, `/\evil.example`이다
- **THEN** `/`로 간다

#### Scenario: 직접 로그아웃한다

- **WHEN** 계정 메뉴에서 로그아웃한다
- **THEN** `next` 없이 `/login`으로 가 다음 사용자를 앞 사용자의 화면으로 보내지 않는다
- **AND** 로그아웃의 답을 기다리는 동안 다른 요청이 401을 받아도 `next`를 남기지 않는다

#### Scenario: 이미 로그인해 있다

- **WHEN** 로그인한 채 `/login?next=%2Fvms`를 연다
- **THEN** 로그인 폼 없이 `/vms`로 간다(`next`가 없으면 `/`)

#### Scenario: 세션을 확인하는 동안

- **WHEN** `/login`을 열고 `GET /auth/whoami`의 답을 기다린다
- **THEN** 로그인 폼을 그리지 않는다

### Requirement: 웹은 세션이 끝나면 앞 사용자의 화면 상태를 버린다

웹은 로그아웃하거나 로그인 밖의 요청이 401을 받으면 읽어 둔 데이터, 알림, 지켜보던 Task, 진행 중인 업로드와 저장하지 않은 초안을 버리고 로그인 화면으로
가되, 마지막 로그인·로그아웃 전에 보낸 요청의 늦은 답은 무시해야 한다(SHALL).

#### Scenario: 로그아웃한다

- **GIVEN** 지켜보는 Task와 올리는 중인 파일, 저장하지 않은 복구 계획 초안이 있다
- **WHEN** 로그아웃한다
- **THEN** 업로드를 멈추고 알림과 초안을 버리며, 나중에 끝난 Task를 알리지 않는다

#### Scenario: 다시 로그인한 뒤 온 옛 요청의 401

- **GIVEN** 앞 세션에서 보낸 요청이 있고 그 사이 다시 로그인했다
- **WHEN** 앞 요청이 401을 받는다
- **THEN** 새 로그인을 유지한다

#### Scenario: 개인 화면 설정이 있는 사용자

- **WHEN** 로그인한 사용자의 `GET /auth/preferences` 결과가 `theme=dark`다
- **THEN** 웹은 사용자 화면을 표시하기 전에 해당 사용자의 테마를 적용한다
- **AND** `light`로 바꾸고 로그아웃하면 `PATCH /auth/preferences`를 먼저 시도하며 최대 1초만 기다린 뒤 `POST /auth/logout`을 호출한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 맞는 이름과 비밀번호에만 세션을 준다 | `crates/orbivisor-api/src/users.rs::login` `crates/orbivisor-api/src/users.rs::login_local` `crates/orbivisor-api/src/users.rs::wrong_credentials` `crates/orbivisor-api/src/auth.rs::dummy_hash` `crates/orbivisor-api/src/users.rs::login_realm` | `crates/orbivisor-api/tests/auth.rs::login_checks_password_and_session_cookie_works` | 시험 |
| 세션 쿠키는 두 이름에 같은 값으로 준다 | `crates/orbivisor-api/src/users.rs::session_set_cookie` `crates/orbivisor-api/src/auth.rs::SESSION_COOKIE` `crates/orbivisor-api/src/auth.rs::LEGACY_SESSION_COOKIE` `crates/orbivisor-api/src/auth.rs::SESSION_TTL` | `crates/orbivisor-api/tests/auth.rs::login_checks_password_and_session_cookie_works` `crates/orbivisor-api/tests/auth.rs::a_different_old_name_session_rewrites_the_new_name_cookie` | 시험 |
| 두 쿠키의 값이 다르면 옛 이름을 먼저 보고 새 이름을 거기에 맞춘다 | `crates/orbivisor-api/src/auth.rs::session_cookies` `crates/orbivisor-api/src/auth.rs::session_login` `crates/orbivisor-api/src/auth.rs::resync_session_cookie` | `crates/orbivisor-api/tests/auth.rs::legacy_session_cookie_name_is_accepted` `crates/orbivisor-api/tests/auth.rs::a_different_old_name_session_rewrites_the_new_name_cookie` `crates/orbivisor-api/src/auth.rs::session_cookies_put_a_different_old_name_first` | 시험 |
| 세션은 클러스터에 두어 모든 노드가 함께 본다 | `crates/orbivisor-api/src/auth.rs::create_session` `crates/orbivisor-api/src/auth.rs::create_session_for` `crates/orbivisor-api/src/auth.rs::find_session_any` `crates/orbivisor-types/src/auth.rs::SessionSpec` `crates/orbivisor-types/src/node.rs::FEATURES` | `crates/orbivisor-api/tests/auth.rs::sessions_live_in_the_cluster_and_work_on_every_node` | 시험 |
| 정식 세션 수명은 최대 12시간이다 | `crates/orbivisor-api/src/auth.rs::SESSION_TTL` `crates/orbivisor-api/src/auth.rs::create_session` `crates/orbivisor-api/src/auth.rs::create_session_for` `crates/orbivisor-api/src/auth.rs::find_session_any` `crates/orbivisor-api/src/saml_login.rs::complete` `crates/orbivisor-api/src/users.rs::new_session` | `crates/orbivisor-api/tests/auth.rs::sessions_live_in_the_cluster_and_work_on_every_node` `crates/orbivisor-api/tests/auth.rs::expired_sessions_are_rejected_everywhere` `crates/orbivisor-api/tests/saml_login.rs::a_session_ends_with_the_one_at_the_identity_provider` | 시험 |
| 세션은 요청마다 주인의 지금 기록과 맞춘다 | `crates/orbivisor-api/src/auth.rs::session_login` `crates/orbivisor-types/src/auth.rs::SessionSpec` `crates/orbivisor-api/src/scim.rs::turn` | `crates/orbivisor-api/tests/auth.rs::password_change_ends_sessions_on_other_nodes` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` `crates/orbivisor-api/tests/two_nodes.rs::turning_a_scim_user_off_on_one_node_ends_access_on_the_other` | 시험 |
| 세션 공유를 모르는 노드가 있으면 로그인한 노드에서만 쓴다 | `crates/orbivisor-api/src/auth.rs::create_session` `crates/orbivisor-api/src/auth.rs::create_session_for` `crates/orbivisor-api/src/auth.rs::Sessions` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/cluster.rs::rollback_features` | `crates/orbivisor-api/tests/auth.rs::sessions_stay_on_the_node_while_a_node_is_not_upgraded` | 시험 |
| 과반수가 없으면 로그인한 노드에서만 쓰는 세션을 준다 | `crates/orbivisor-api/src/auth.rs::create_session` `crates/orbivisor-api/src/auth.rs::create_session_for` `crates/orbivisor-api/src/auth.rs::find_session_any` `crates/orbivisor-api/src/two_factor.rs::count_attempt` | `crates/orbivisor-api/tests/two_nodes.rs::login_works_without_quorum_on_the_node_left` | 시험 |
| 한 사용자의 클러스터 세션은 32개까지다 | `crates/orbivisor-api/src/auth.rs::limit_user_sessions` `crates/orbivisor-api/src/auth.rs::MAX_USER_SESSIONS` | `crates/orbivisor-api/tests/auth.rs::a_user_keeps_at_most_32_sessions` | 시험 |
| 로그아웃은 세션을 모든 노드에서 끝내고 쿠키를 지운다 | `crates/orbivisor-api/src/users.rs::logout` `crates/orbivisor-api/src/auth.rs::end_session` | `crates/orbivisor-api/tests/auth.rs::sessions_live_in_the_cluster_and_work_on_every_node` `crates/orbivisor-api/tests/auth.rs::login_checks_password_and_session_cookie_works` `crates/orbivisor-api/tests/auth.rs::legacy_session_cookie_name_is_accepted` | 시험 |
| 세션을 지우지 못한 로그아웃은 실패로 답한다 | `crates/orbivisor-api/src/users.rs::logout` `crates/orbivisor-api/src/auth.rs::end_session` `crates/orbivisor-api/src/auth.rs::deleted` `crates/orbivisor-cluster/src/cluster.rs::request_within` `crates/orbivisord/src/member.rs::WRITE_TIMEOUT` | — | 코드 |
| 다른 노드의 메모리에만 있는 세션도 로그아웃으로 끝난다 | `crates/orbivisor-api/src/auth.rs::mark_logged_out` `crates/orbivisor-api/src/auth.rs::find_session_any` | `crates/orbivisor-api/tests/auth.rs::logging_out_on_another_node_ends_a_node_local_session` | 시험 |
| 로그아웃 표시는 수를 제한한다 | `crates/orbivisor-api/src/auth.rs::mark_logged_out` `crates/orbivisor-api/src/auth.rs::MAX_LOGOUT_MARKS` `crates/orbivisor-api/src/limit.rs::begin_ip` `crates/orbivisor-api/src/auth.rs::use_once` | `crates/orbivisor-api/tests/auth.rs::logout_marks_from_one_address_are_limited` | 시험 |
| 리더가 쓸 수 없는 세션을 지운다 | `crates/orbivisor-api/src/janitor.rs::stale_sessions` `crates/orbivisor-api/src/janitor.rs::tick` `crates/orbivisor-api/src/janitor.rs::TASK_DELETES_PER_TICK` | `crates/orbivisor-api/src/janitor.rs::expired_orphaned_and_old_epoch_sessions_go` `crates/orbivisor-api/src/janitor.rs::logout_marks_stay_for_a_session_lifetime` `crates/orbivisor-api/tests/janitor.rs::expired_sessions_are_deleted` | 시험 |
| 마지막 사용 시각은 60초에 한 번까지만 적는다 | `crates/orbivisor-api/src/auth.rs::authenticate` `crates/orbivisor-api/src/auth.rs::touch_session` `crates/orbivisor-api/src/auth.rs::touch_due` `crates/orbivisor-api/src/auth.rs::SESSION_TOUCH_INTERVAL` | `crates/orbivisor-api/tests/auth.rs::last_use_is_recorded_in_the_cluster` `crates/orbivisor-api/src/auth.rs::session_use_is_recorded_at_most_once_per_interval` `crates/orbivisor-api/tests/login_policy.rs::idle_sessions_end` | 시험 |
| 로그인한 때를 본인에게만 알린다 | `crates/orbivisor-api/src/login_policy.rs::record_login` `crates/orbivisor-api/src/users.rs::whoami` | `crates/orbivisor-api/tests/login_policy.rs::logins_are_recorded_for_the_user_alone` | 시험 |
| whoami는 지금 주체와 요청을 받은 노드를 알린다 | `crates/orbivisor-api/src/users.rs::whoami` `crates/orbivisor-api/src/auth.rs::authenticate` `crates/orbivisor-api/src/users.rs::WhoAmI` `crates/orbivisor-api/src/remote_tokens.rs::local_cluster_id` | `crates/orbivisor-api/tests/permissions.rs::whoami_names_the_serving_node` `crates/orbivisor-api/tests/auth.rs::login_checks_password_and_session_cookie_works` | 시험 |
| 로그인과 로그아웃을 비밀번호 없이 감사 로그에 남긴다 | `crates/orbivisor-api/src/users.rs::login` `crates/orbivisor-api/src/users.rs::login_local` `crates/orbivisor-api/src/users.rs::logout` `crates/orbivisor-api/src/login_policy.rs::check_acknowledged` | `crates/orbivisor-api/tests/audit.rs::logins_are_recorded_without_the_password` `crates/orbivisor-api/tests/audit.rs::session_requests_and_logout_name_the_user` `crates/orbivisor-api/tests/audit.rs::logout_with_two_different_session_cookies_names_the_later_login` | 시험 |
| CLI login은 세션으로 API 토큰을 만들고 세션을 닫는다 | `crates/orbivisorctl/src/cli.rs::login` `crates/orbivisorctl/src/cli.rs::oidc_login_refused` `crates/orbivisorctl/src/cli.rs::LOGIN_TOKEN_PREFIX` | `crates/orbivisorctl/src/cli.rs::login_sends_the_second_factor` `crates/orbivisorctl/src/cli.rs::login_sends_the_realm` `crates/orbivisorctl/src/cli.rs::login_refuses_an_oidc_realm` | 시험 |
| 웹에서 만든 토큰으로 CLI에 로그인할 수 있다 | `crates/orbivisorctl/src/cli.rs::token_login` `crates/orbivisorctl/src/cli.rs::LoginArgs` | `crates/orbivisorctl/src/cli.rs::token_file_login_checks_and_saves_the_token` `crates/orbivisorctl/src/cli.rs::token_file_login_does_not_save_a_refused_token` `crates/orbivisorctl/src/cli.rs::token_file_login_conflicts_with_password_login` | 시험 |
| 처음 로그인하는 HTTPS 서버는 CA 지문을 확인한다 | `crates/orbivisorctl/src/cli.rs::server_ca` `crates/orbivisorctl/src/cli.rs::is_https` `crates/orbivisorctl/src/client.rs::fetch_ca` `crates/orbivisorctl/src/client.rs::fingerprint` | `crates/orbivisord/tests/smoke.rs::single_node_cluster_serves_cli_over_https_and_survives_restarts` | 시험 |
| login --system-ca는 서버를 OS 신뢰 저장소로 확인한다 | `crates/orbivisorctl/src/cli.rs::login_system_ca` `crates/orbivisorctl/src/cli.rs::run_cli` `crates/orbivisorctl/src/config.rs::CliConfig` | `crates/orbivisorctl/src/cli.rs::system_ca_login_is_remembered` `crates/orbivisorctl/src/config.rs::system_ca_is_saved_only_when_set` | 시험 |
| CLI는 login이 만든 토큰만 서버에서 지운다 | `crates/orbivisorctl/src/cli.rs::run_cli` `crates/orbivisorctl/src/cli.rs::remove_login_token` `crates/orbivisorctl/src/cli.rs::token_id` | `crates/orbivisorctl/src/cli.rs::logout_deletes_only_tokens_made_by_login` `crates/orbivisorctl/src/cli.rs::token_file_login_checks_and_saves_the_token` `crates/orbivisord/tests/smoke.rs::single_node_cluster_serves_cli_over_https_and_survives_restarts` | 시험 |
| 로그인 파일은 주인만 읽는다 | `crates/orbivisorctl/src/config.rs::save` `crates/orbivisorctl/src/config.rs::default_paths` | `crates/orbivisorctl/src/config.rs::saves_privately_and_loads_back` | 시험 |
| 옛 로그인 파일은 읽기만 하고 토큰은 지운다 | `crates/orbivisorctl/src/config.rs::paths_in` `crates/orbivisorctl/src/config.rs::clear_legacy_token` `crates/orbivisorctl/src/cli.rs::run_cli` | `crates/orbivisorctl/src/config.rs::reads_the_old_file_until_the_new_one_exists` `crates/orbivisorctl/src/config.rs::clears_the_token_in_the_old_file` `crates/orbivisorctl/tests/legacy_env.rs::logout_warns_when_the_old_login_file_cannot_be_cleared` | 시험 |
| CLI는 고른 서버나 저장한 서버에 저장한 토큰을 보낸다 | `crates/orbivisorctl/src/cli.rs::Cli` `crates/orbivisorctl/src/cli.rs::run_cli` | `crates/orbivisord/tests/smoke.rs::single_node_cluster_serves_cli_over_https_and_survives_restarts` | 시험 |
| 로그인 화면은 비밀번호로 로그인할 영역이 둘 이상일 때만 고르게 한다 | `web/src/pages/LoginPage.tsx::LoginPage` `web/src/auth/AuthProvider.tsx::AuthProvider` | `web/src/App.test.tsx` | 시험 |
| 웹은 로그인한 뒤 이 사이트의 원래 화면으로만 돌아간다 | `web/src/auth/RequireAuth.tsx::RequireAuth` `web/src/auth/RequireAuth.tsx::safeNext` `web/src/auth/AuthProvider.tsx::AuthProvider` `web/src/pages/LoginPage.tsx::LoginPage` | `web/src/App.test.tsx` `web/src/auth/AuthProvider.test.tsx` | 시험 |
| 웹은 세션이 끝나면 앞 사용자의 화면 상태를 버린다 | `web/src/auth/AuthProvider.tsx::AuthProvider` `web/src/api/client.ts::setUnauthorizedHandler` `web/src/auth/AuthProvider.tsx::loadMe` `web/src/lib/prefsSync.ts::flushPrefs` | `web/src/auth/AuthProvider.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 193 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md`는 SAML 세션 기한과 SCIM 비활성화를 다룬다.
  - 계획 161이 사용자별 화면 설정을 로그인과 로그아웃에 연결했고 계획 171은 CA 교체 뒤에도 식별할 수 있도록 `whoami`에 `cluster_id`를 더했다.
  - 계획 5가 로컬 사용자 로그인과 `orbivisorctl login`을, 계획 9가 웹의 로그인 화면을 만들었다(제목으로만 확인했고 두 계획을 통독하지 않았다).
  - 설계 `docs/superpowers/specs/2026-10-28-api-security-design.md` 3절과 계획 13이 세션 세대를 더해 비밀번호 변경이 다른 노드의 세션도 끝내게 했다.
  - 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` "세션 공유(§4)"와 계획 46이 노드 메모리에 있던 세션을 클러스터로 옮기고 32개 한도, 로그아웃
    표시, 과반수 없는 로그인을 더했다. 과반수가 돌아온 뒤 메모리 세션을 클러스터로 옮기는 것은 계획 46이 범위에서 뺐다.
  - 계획 74가 쿠키와 로그인 파일의 이름을 바꾸고 옛 이름을 한 릴리스 동안 함께 받게 했다. 코드의 주석은 옛 쿠키 이름과 맞추기를 다음 판에서 뺀다고 적는다.
  - 계획 115의 뒤 작업(2026-12-19)이 홈 화면의 "마지막 접속 이후"를 위해 `last_login_at`·`previous_login_at`을 더했다. 계획 127의 유휴 끊기와 비밀번호 먼저 바꾸기는 `login-policy`가 다룬다.
- **실기 확인**: 가용성 설계의 확인 표는 테스트 VM에서 한 노드의 로그인 쿠키로 다른 노드가 200이고, 다른 노드에서 로그아웃하면 두 노드 모두 401인 것을 확인했다고 적었다.
  같은 줄이 아직이라고 적은 것은 HAProxy·콘솔·감사 주소라 이 스펙의 요구사항에는 "실기 미확인"을 붙이지 않았다. 노드 하나를 끈 뒤에도 세션이 이어지는지는 그 줄의 확인
  항목에 있지만 결과를 적지 않았다. 계획 74는 옛 판과 새 판이 섞인 동안 두 이름의 쿠키가 양쪽에서 200인 것을 확인했다고 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` 세션 공유에서는 비활성화가 모든 노드에 곧바로 반영되고 옛 비밀번호로도 로그인된다고 적었다. 로컬 사용자의 `PUT /users/{key}`에는 비활성화 칸이 없다.
    SCIM에 등록한 외부 사용자는 `active=false`로 비활성화할 수 있고, 각 노드에 변경이 반영된 뒤부터 이전 세션을 거절한다(`crates/orbivisor-api/src/users.rs::UpdateUserRequest`,
    `crates/orbivisor-api/src/scim.rs::turn`, `crates/orbivisor-api/src/auth.rs::session_login`).
  - 같은 절에서는 32개를 넘으면 가장 오래된 세션이 끝난다고 적었다. 구현은 `expires_at`이 이른 것부터 지운다. 나중에 만든 5분짜리 대기 세션이나 IdP 기한이 짧은 SAML 정식 세션이
    먼저 지워질 수 있다(`crates/orbivisor-api/src/auth.rs::limit_user_sessions`).
  - 같은 절 — 정족수가 없을 때는 로컬 사용자 로그인이 그 노드에서만 쓰는 세션으로 된다 — 역할과 그룹 값이 그대로인 LDAP 사용자도 사용자 기록을 쓰지 않으므로 같은 길로
    로그인된다(`crates/orbivisor-api/src/users.rs::upsert_external`, `crates/orbivisor-api/src/auth.rs::create_session` `crates/orbivisor-api/src/auth.rs::create_session_for`). 2단계 인증이 남은 사용자가 끝내지 못하는 것은 `two-factor`에 있다.
  - `docs/guide/access.md` 외부 인증(LDAP) "웹" — 로그인 화면은 `local` 말고도 영역이 있으면 영역 고르기를 보인다 — 나머지 영역이 OIDC·SAML뿐이면 고르기가 없다. 로컬·LDAP 영역이
    둘 이상일 때만 보인다(`web/src/pages/LoginPage.tsx::LoginPage`). 같은 문서의 SSO(OIDC) "웹"은 고르기에 로컬과 LDAP 영역만 있다고 맞게 적었다.
  - `POST /auth/login`의 API 명세(OpenAPI) — 응답은 200과 4XX다 — LDAP 영역의 디렉터리에 닿지 못하면 503 `realm_unavailable`이다. 같은 명세의 설명 글에는 503이 있고 응답 목록에만
    없다(`crates/orbivisor-api/src/users.rs::login`, `crates/orbivisor-api/src/users.rs::login_realm`).
  - `POST /auth/logout`의 API 명세(OpenAPI) — 응답은 204와 5XX다 — 세션 쿠키가 붙은 다른 출처의 요청은 403 `cross_origin`이다(`crates/orbivisor-api/src/users.rs::logout`,
    `crates/orbivisor-api/src/auth.rs::check_cookie_origin`).
  - `docs/guide/access.md` 비밀번호 변경의 "열려 있는 콘솔은 끊기지 않는다"는 대장 `D-29`에 있다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 클러스터 id를 읽지 못했을 때 생략하는 것, 웹이 설정 저장을 기다리는 1초의 상한.
  - 맞는 이름과 비밀번호에만 세션을 준다: 가짜 해시와의 비교, 메시지가 같은 것, `"realm": "local"`.
  - SAML 비밀번호 요청과 CLI 거절, 서버 저장 기한의 단축, SAML 일회성 표시의 상한 제외는 코드로 확인했다. SAML 시험은 쿠키 수명을 직접 본다.
  - 세션 쿠키는 두 이름에 같은 값으로 준다: "orbivisord가 여는 API"(`crates/orbivisord/src/member.rs`가 `secure_cookies`를 켠다). `Max-Age=43200`은 다시 쓴 쿠키와 SAML 로그인 응답의 기본 기한·상한 시험에서 확인했다.
  - 정식 세션 수명은 최대 12시간이다: 요청해도 `expires_at`이 늘지 않는 것.
  - 세션은 요청마다 주인의 지금 기록과 맞춘다: "옛 세션을 지우지 못했다", "주인을 지웠다"(시험은 세션 리소스가 지워진 것만 본다).
  - 세션 공유를 모르는 노드가 있으면 로그인한 노드에서만 쓴다: "노드가 다시 시작한다".
  - 과반수가 없으면 로그인한 노드에서만 쓰는 세션을 준다: 과반수는 있지만 쓰기가 시간 초과 등으로 리더에 닿지 못한 때, 다른 노드에서 쓸 수 없는 것, "둘째 단계가 남은
    사용자", "과반수가 돌아온 뒤".
  - 한 사용자의 클러스터 세션은 32개까지다: "오래된 세션을 지우지 못했다", 나중에 만든 수명이 짧은 SAML 세션이 먼저 지워지는 경우.
  - 다른 노드의 메모리에만 있는 세션도 로그아웃으로 끝난다: "과반수가 없거나 세션 공유를 모르는 노드가 있다".
  - 로그아웃 표시는 수를 제한한다: 2,000개 한도, 쿠키의 꼴.
  - 리더가 쓸 수 없는 세션을 지운다: 정리 주기의 기본값 10초.
  - 로그인한 때를 본인에게만 알린다: "과반수가 없다".
  - whoami는 지금 주체와 요청을 받은 노드를 알린다: "자격이 없다"는 `/nodes`로만 단언한다(`crates/orbivisor-api/tests/auth.rs::requests_without_credentials_are_rejected`).
  - 로그인과 로그아웃을 비밀번호 없이 감사 로그에 남긴다: "이름이나 항목이 남지 않는 때"의 `username=`이 없는 것.
  - CLI login은 세션으로 API 토큰을 만들고 세션을 닫는다: 토큰 이름이 `oplctl-`로 시작하는 것과 기한을 넣지 않는 것(시험은 만든 토큰의 요청 본문을 보지 않는다), "서버가 거절한다".
  - 웹에서 만든 토큰으로 CLI에 로그인할 수 있다: 표준 입력(`-`).
  - 처음 로그인하는 HTTPS 서버는 CA 지문을 확인한다: 지문의 대소문자를 가리지 않는 것, CA 본문의 64 KiB 한도, "HTTP 서버"의 `ca_pem`이
    없는 것.
  - CLI는 login이 만든 토큰만 서버에서 지운다: "다른 서버에 로그인한다", "토큰이 서버에서 이미 지워졌다".
  - 옛 로그인 파일은 읽기만 하고 토큰은 지운다: `login`이 옛 파일의 토큰을 지우는 것, `--config`를 주면 옛 파일을 건드리지 않는 것.
  - CLI는 고른 서버나 저장한 서버에 저장한 토큰을 보낸다: "이번만 다른 노드에 묻는다"의 로그인 파일을 바꾸지 않는 것, "저장한 서버가 없다", "로그아웃한 뒤 다시 로그인한다".
  - 로그인 화면은 비밀번호로 로그인할 영역이 둘 이상일 때만 고르게 한다: "영역 목록을 읽지 못한다".
  - 웹은 로그인한 뒤 이 사이트의 원래 화면으로만 돌아간다: "이미 로그인해 있다".
  - “세션 공유가 없는 판으로 롤백하는 동안의 로그인”은 새 세션의 저장 위치를 코드로 확인했다.
- **다루지 않는 것**:
  - 화면 설정의 동기화와 재시도 — `user-preferences`. CA 교체와 클러스터 식별 — `cluster-ca`.
  - 로그인 시도 제한(429 `too_many_attempts`)과 계정 잠금, 비밀번호 정책과 403 `password_change_required`, 유휴 끊기와 `Orbivisor-Idle`, 로그인 경고문과 400
    `notice_not_acknowledged`, `whoami`의 `password_change_required`·`password_expires_at`·`session_idle_minutes` — `login-policy`
  - 5분짜리 대기 세션과 둘째 단계, 대기 세션이 정식 세션이 되는 것, CLI의 코드 묻기와 강제 등록, 2단계 인증 초기화가 세션을 끝내는 것 — `two-factor`
  - LDAP 영역의 로그인, `GET /auth/realms`의 답, 외부 사용자 만들기와 로그인 때의 역할 변경이 세션을 끝내는 것, 지운 영역의 세션 — `auth-realms`, OIDC 로그인, 로그인 화면의 SSO 링크와
    IdP에서 돌아온 실패 코드 — `oidc-sso`·`saml-sso`. SCIM 계정 상태는 `scim-provisioning`에서 다룬다.
  - 토큰의 비밀·기한·범위와 `whoami`의 `token`·`token_policy`, 토큰으로 하는 인증 — `api-tokens`
  - 비밀번호를 바꾸면 세션 세대를 올리고 저장된 세션을 지우며 API 토큰은 남기는 것, 역할만 바꾸면 세션이 남고 다음 요청부터 새 역할인 것, 사용자를 지울 때 딸린 것을
    지우는 것, `PUT /users/{key}`와 `DELETE /users/{key}`의 권한 — `users`, 유효 권한의 셈 — `effective-permissions`
  - 쿠키 요청의 출처 검사와 허용 출처의 `SameSite=None; Secure` 쿠키, 믿는 프록시의 클라이언트 주소 — `api-availability`
  - 원격 클러스터에 아이디와 암호로 토큰을 받는 것 — `remotes`, 세션이 끝난 콘솔 닫기 — `vm-console`, `/watch` — `watch-stream`
  - 감사 로그의 저장과 조회 — `audit-log`, 기록하는 요청과 항목의 공통 규칙, 인증 없는 요청의 상한 — `audit-recording`, 옛 환경 변수 `OPL_*` — `node-layout`, 정리의 나머지 일(끝난 Task 등) — `tasks`
  - 백업 세션과 파일 복원 세션은 로그인 세션이 아니다 — `backup-api`, `file-restore`
  - 로그인 세션을 나열하거나 하나만 골라 끊는 API·CLI·화면은 계약 목록에서 찾지 못했다. 사용자의 세션을 한꺼번에 끝내는 길은 비밀번호 변경과 사용자 삭제(`users`), 2단계 인증
    초기화(`two-factor`), 외부 사용자의 로그인 때 역할 변경과 영역 삭제(`auth-realms`), SCIM 비활성화와 역할 변경(`scim-provisioning`)이다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(중간): 웹의 로그아웃이 실패해도 로그아웃한 것으로 보인다. 지금 동작 — `POST /auth/logout`이 5XX이거나 서버에 닿지 못해도 웹은 오류를 버리고 로그인 화면으로 간다. 세션과
    쿠키는 남아 있어 화면을 새로 고치면 같은 사용자로 돌아간다. 유휴 자동 로그아웃도 같은 함수를 쓴다. 의심하는 까닭 — 서버는 세션을 지우지 못한 것을 알리려고 5XX로 답하고 쿠키를
    남기는데, 웹은 사용자에게 알리지 않는다. 앵커 — `web/src/auth/AuthProvider.tsx::AuthProvider`, `crates/orbivisor-api/src/users.rs::logout`.
  - 결함 의심(중간): CLI `logout`이 서버의 토큰을 지우지 못해도 알리지 않는다. 지금 동작 — 토큰 목록을 읽지 못하거나 토큰 지우기가 실패하면 결과를 버리고 로그인 파일에서만 토큰을 뺀 뒤
    `logged out`만 출력한다. `--server`나 `ORBIVISOR_SERVER`가 토큰을 만든 클러스터가 아닌 곳을 가리킬 때도 같다. 토큰은 기한까지 서버에서 유효하다. 웹에서 만든 토큰이어도
    목록을 읽지 못하면 서버에 남는다는 안내가 나오지 않는다. 의심하는 까닭 — 서버에 두기로 한
    웹 토큰은 `the token stays valid on the server`라고 알린다. 앵커 — `crates/orbivisorctl/src/cli.rs::remove_login_token`, `crates/orbivisorctl/src/cli.rs::run_cli`.
  - 결함 의심(낮음): CLI `login`이 비밀번호 단계 뒤에 실패하면 그 세션을 닫지 않는다. 지금 동작 — `POST /tokens`가 실패하면(토큰 100개 한도, 403 `password_change_required` 등) 로그아웃을
    부르지 않고 끝난다. 정식 세션이 남아, 유휴 한도 뒤에는 쓸 수 없지만 리소스는 만들 때부터 12시간까지 남고 32개 한도에도 든다. 둘째 단계에서 실패하면 남는 것은 5분짜리 대기
    세션이다. 의심하는 까닭 — 같은 일을 하는 원격 로그인은 토큰을 만들지 못해도 세션을 닫는다. 앵커 — `crates/orbivisorctl/src/cli.rs::login`,
    `crates/orbivisor-api/src/remote_login.rs::obtain`, `crates/orbivisor-api/src/janitor.rs::stale_sessions`.
  - 결함 의심(낮음): 이미 지워진 세션의 로그아웃을 로그인 실패로 센다. 지금 동작 — 웹에서 자기 비밀번호를 바꾸면 서버가 지금 세션까지 지우고 웹이 곧바로 `POST /auth/logout`을 부르므로,
    바꿀 때마다 로그아웃 표시 하나와 그 주소의 로그인 실패 하나가 남는다. 다음 로그인이 성공해도 자기 시도만 빼므로 이 실패는 그 주소의 마지막 시도 뒤 15분까지 남는다. 정리나 유휴 끊기가 지운 세션의
    로그아웃도 같다. 의심하는 까닭 — 안내서와 가용성 설계가 세기로 한 것은 어디서도 찾지 못한 쿠키(다른 노드의 메모리 세션일 수 있는 것)인데, 정상 흐름이 늘 여기에 걸린다고 적은
    문서는 없다. 믿는 프록시를 적지 않은 앞단 뒤처럼 여러 사람이 한 주소를 쓰면 주소의 20번 한도에 보태진다. 앵커 — `crates/orbivisor-api/src/auth.rs::end_session`,
    `crates/orbivisor-api/src/auth.rs::mark_logged_out`, `web/src/accounts/ChangePasswordDialog.tsx::ChangePasswordDialog`.
  - 의문: 비밀번호를 먼저 바꿔야 하는 사용자는 CLI로 로그인할 수 없다. `POST /tokens`가 403 `password_change_required`이고, `user passwd`는 저장한 토큰이 있어야 한다. 저장한 토큰이 없는 CLI
    사용자는 웹에서 바꿔야 하는데, 오류 문구는 API 경로만 알린다. 의도인지 확인하지 못했다. 앵커 — `crates/orbivisorctl/src/cli.rs::login`,
    `crates/orbivisor-api/src/login_policy.rs::allowed_while_changing`.
  - 의문(낮음): 웹을 열 때 `GET /auth/whoami`가 5XX이거나 서버에 닿지 못해도 로그인하지 않은 것으로 보아 로그인 화면으로 보낸다. 세션은 살아 있지만 새로 고칠 때까지 다시 확인하지 않는다.
    앵커 — `web/src/auth/AuthProvider.tsx::AuthProvider`.
  - 의문(낮음): 같은 클러스터의 다른 노드 주소로 다시 로그인해도 다른 서버로 보아 이전 `oplctl-` 토큰을 지우지 않는다. 주소를 글자로 견주기 때문이며, 노드를 바꿔 가며 로그인하면
    토큰이 기한까지 쌓인다. 앵커 — `crates/orbivisorctl/src/cli.rs::run_cli`.
  - 의문(낮음): `http://` 서버에 `--ca-fingerprint`를 함께 줘도 지문을 확인하지 않고 알리지도 않는다. 주석은 HTTP 서버에 CA가 없다고만 적었다. 앵커 —
    `crates/orbivisorctl/src/cli.rs::server_ca`.
  - 의문(낮음): 상태 백업에는 로그인 세션도 들어가고, 되살릴 때 세션을 지우는 코드를 찾지 못했다. 백업 뒤에 로그아웃한 세션도 `expires_at`이 지나지 않았으면 되살린 클러스터에서 다시
    통할 수 있다. 되살리기는 사용자와 토큰도 백업 때로 돌리므로 받아들인 것일 수 있다. 앵커 — `crates/orbivisor-cluster/src/restore.rs::rewrite_objects`, `crates/orbivisor-api/src/auth.rs::find_session_any`.
  - 의문(낮음): 시험 `crates/orbivisor-api/tests/login_policy.rs::logins_are_recorded_for_the_user_alone`이 없는 API `GET /users/erin`의 본문에 `login_at`이 없는지 보면서 상태는 보지 않는다. 늘 통과하는
    단언이라 사용자 하나의 보기를 확인하지 못한다. 앵커 — `crates/orbivisor-api/src/lib.rs`, `crates/orbivisor-api/src/users.rs::UserView`.
  - 이미 대장에 있는 것: 세션이 끝난 뒤에도 이어지는 원격 콘솔과 `/watch`는 `Q-585`(토큰 쪽은 `Q-20`), 두 쿠키의 값이 다를 때와 세션 확인이 인증보다 좁은 콘솔은 `Q-298`·`Q-299`, 시간 제한으로
    끊긴 원격 토큰 받기가 남기는 세션은 `Q-592`, 403 `cross_origin`이 계약 표에 없는 것은 `Q-676`, 둘째 단계를 마치지
    못한 로그인도 감사에서는 200에 사용자가 있는 것은 `Q-907`이다.
