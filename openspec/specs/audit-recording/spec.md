# audit-recording

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 34, 73, 77, 83, 84, 90, 151, 161, 193 · 안내서 `docs/guide/access.md#감사-로그`

## Purpose

감사 기록은 누가 어디에서 무엇을 했고 어떻게 끝났는지를 한 줄 JSON으로 남긴다. 이 스펙은 어떤 요청이 기록되고 어떤 것이 기록되지 않는지,
한 줄의 칸이 무엇을 담는지, 비밀값과 긴 값을 어떻게 다루는지, 요청이 아닌 노드의 일을 어떻게 적는지를 정한다. 기록하기는 모든 API 요청에
걸리는 공통 처리라 따로 부르는 API나 명령이 없다. 보안 담당자와 운영자는 이렇게 남은 줄을 감사 로그 조회로 읽는다.

## Requirements

### Requirement: 바꾸는 요청은 결과와 상관없이 한 줄로 남는다

API는 라우트가 맞은 요청의 메서드가 `GET`·`HEAD`·`OPTIONS`가 아니면, 적지 않기로 정한 요청을 빼고 성공·거절·실패를 가리지 않고 요청마다 감사 줄
하나를 남겨야 한다(SHALL).

#### Scenario: 성공한 요청

- **WHEN** 관리자가 `POST /users`로 사용자를 만들어 201을 받는다
- **THEN** `action`이 `POST /users`, `status`가 201, `user`가 `admin`인 줄이 남는다

#### Scenario: 권한이 없다

- **WHEN** viewer인 `vic`이 `POST /users`를 불러 403을 받는다
- **THEN** `status`가 403이고 `user`가 `vic`, `role`이 `viewer`인 줄이 남는다

#### Scenario: 인증하지 않았다

- **WHEN** 자격 증명 없이 `POST /tokens`를 불러 401을 받는다
- **THEN** `status`가 401이고 `user`가 `null`인 줄이 남는다

#### Scenario: 본문이 틀렸다

- **WHEN** 관리자가 틀린 키로 `PUT /subscription`을 불러 400을 받는다
- **THEN** `status`가 400이고 `detail`이 `null`인 줄이 남는다

#### Scenario: 따로 정하지 않은 미리 보기

- **WHEN** 관리자가 아무것도 바꾸지 않는 `POST /simulate`를 부른다
- **THEN** 다른 바꾸는 요청과 똑같이 `action`이 `POST /simulate`인 줄이 남는다

#### Scenario: 쓰기 실패로 차단한 요청

- **WHEN** `block`인 노드가 `POST /vms`를 503 `audit_unavailable`로 거절한다
- **THEN** 503 항목은 쌓지 않고 `audit.recovered`의 `refused_requests`에 센다

### Requirement: 맞는 라우트가 없는 요청은 남지 않는다

API는 `/api/v1` 아래에 맞는 경로가 없는 요청과 `GET /openapi.json`을 감사에 적지 않아야 한다(SHALL).

#### Scenario: 없는 경로

- **WHEN** 관리자가 `POST /api/v1/nope`를 부른다
- **THEN** 감사 줄이 남지 않는다

#### Scenario: API가 아닌 것

- **WHEN** 브라우저가 웹 정적 파일을 받거나 노드의 제어 소켓으로 명령을 보낸다
- **THEN** 감사 줄이 남지 않는다

#### Scenario: 경로는 있고 메서드가 없다

- **WHEN** 관리자가 유효한 토큰으로 `DELETE /vms`를 부른다(경로 `/vms`에는 `GET`과 `POST`만 있다)
- **THEN** 권한표에 없는 요청이라 인증하기 전에 403으로 끝난다
- **AND** `action`이 `DELETE /vms`, `user`가 `null`, `auth`가 `none`인 줄이 남는다

### Requirement: 읽기는 정한 넷만 남는다

API는 `GET`·`HEAD`·`OPTIONS` 요청 가운데 경로가 `/vms/{key}/console`, `/auth/oidc/callback`, `/principals`,
`/cluster/state-backup/files/{name}`인 것만 바꾸는 요청과 같은 꼴로 감사에 적어야 한다(SHALL).

#### Scenario: 보통 읽기

- **WHEN** 관리자가 `GET /users`와 `GET /vms/web-1`을 부른다
- **THEN** 앞은 200, 뒤는 404이고 둘 다 감사 줄이 남지 않는다

#### Scenario: 거절된 읽기

- **WHEN** viewer가 `GET /users`를 불러 403을 받는다
- **THEN** 감사 줄이 남지 않는다

#### Scenario: 정한 넷

- **WHEN** 콘솔 열기, OIDC 로그인 콜백, 이름으로 주체 찾기, 상태 백업 파일 내려받기를 부른다
- **THEN** 성공이든 실패든 요청마다 한 줄이 남고, `action`은 `GET /vms/{key}/console`처럼 메서드와 경로 템플릿이다
- **AND** OIDC 로그인의 시작(`GET /auth/oidc/{realm}/start`)은 남지 않는다

### Requirement: 로그와 내려받기의 읽기는 처리기가 따로 남긴다

API는 VM 로그 읽기를 `vm.logs.read`, 노드 로그 읽기를 `node.logs.read`, 원격 콘솔 열기를 `remote.console`, VM 내보내기 내려받기와 파일 복원 내려받기와 사용량
내보내기를 `GET <경로 템플릿>`이라는 `action`으로, 읽은 글이나 파일의 내용 없이 감사에 적어야 한다(SHALL).

#### Scenario: VM 로그를 거듭 읽는다

- **WHEN** 관리자가 VM `web`의 `GET /vms/web/logs`를 잇달아 두 번 부른다
- **THEN** `vm.logs.read` 줄은 하나이고 `target.key`는 VM의 id, `detail`은 `vm=web kind=qemu`이며 로그의 글은 들지 않는다
- **AND** 사람이 같은 노드에 부른 같은 사용자·VM·종류의 읽기는 5분이 지나야 다시 적는다

#### Scenario: 노드 로그를 따라 본다

- **WHEN** 관리자가 노드 로그를 한 번 읽은 뒤 `after_cursor`를 붙여 이어 읽는다
- **THEN** `node.logs.read` 줄은 첫 읽기에만 남고 `detail`은 `node=node1 source=orbivisord level=warning since=1000 until=-` 꼴이다

#### Scenario: 원인 찾기가 로그를 읽는다

- **WHEN** 관리자가 `GET /diagnose`를 불러 그 안에서 노드 로그를 읽는다
- **THEN** 읽은 노드마다 `node.logs.read`가 남는다. `path`는 `/diagnose`이고 `detail`은 `via=diagnose`로 끝난다
- **AND** 진단 대상에서 VM을 확인하면 `level=warning`, 그 밖에는 `level=error`다. QEMU 로그를 읽으면 `vm.logs.read`도 따로 남는다

#### Scenario: 내려받기가 끝나거나 끊긴다

- **WHEN** VM 내보내기 파일을 내려받는다
- **THEN** 줄은 흐름이 끝날 때 남고 `detail`에 파일의 이름과 크기가 들며, 중간에 끊기면 `interrupted after <받은 크기>`가 붙는다
- **AND** 끊겨도 `status`는 200이고, `path`의 링크 토큰 자리는 `-`다

#### Scenario: 권한이 없어 읽지 못했다

- **WHEN** viewer가 `GET /vms/web/logs`를 불러 403을 받는다
- **THEN** 감사 줄이 남지 않는다

#### Scenario: 도우미가 로그를 읽는다

- **WHEN** 관리자가 물은 도우미가 같은 VM의 로그를 5분 안에 두 번 읽는다
- **THEN** `vm.logs.read` 줄이 두 번 다 남고 `detail` 끝에 `assistant conversation=<대화 id> turn=<차례> call=<호출 id>`가 붙는다

#### Scenario: 읽지 못했다

- **WHEN** 노드 로그의 첫 읽기와 VM 로그 읽기가 꺼진 노드 때문에 503으로 끝난다
- **THEN** 노드 로그는 `status`가 503인 `node.logs.read` 줄이 남고, VM 로그는 읽은 뒤에만 적으므로 줄이 없다

#### Scenario: 기한이 지난 링크로 내려받는다

- **WHEN** 지난 링크로 `GET /vm-exports/{key}/download/{token}`을 불러 410을 받는다
- **THEN** 흐름이 시작되지 않았으므로 감사 줄이 남지 않는다

### Requirement: 잦은 확인과 업로드 조각과 화면 설정은 감사에서 뺀다

API는 `POST /vm-checks`, `POST /vm-batch-checks`, `PUT /uploads/{id}`, `PATCH /auth/preferences`를 성공·거절·실패를 가리지 않고 감사에 적지 않아야 한다(SHALL).

#### Scenario: 성공한 확인과 조각

- **WHEN** 관리자가 `POST /vm-checks`, `POST /vm-batch-checks`, `PUT /uploads/{id}`를 차례로 불러 성공한다
- **THEN** 이 세 `action`의 감사 줄은 없다

#### Scenario: 거절된 확인

- **WHEN** 자격 증명 없이 `POST /vm-checks`를 불러 401을 받는다
- **THEN** 감사 줄이 남지 않는다

#### Scenario: 원격 클러스터로 중계한 확인

- **WHEN** 관리자가 `POST /remotes/dr/api/vm-checks`로 원격 `dr`의 확인을 중계로 부른다
- **THEN** 이 클러스터에는 `action`이 `POST /remotes/{key}/api/{*path}`인 줄이 남고, 원격 클러스터에는 남지 않는다

#### Scenario: 개인 화면 설정 저장

- **WHEN** 로그인한 사용자가 `PATCH /auth/preferences`로 화면 설정을 저장한다
- **THEN** `GET /audit`에서 로그인 줄은 보이지만 설정 저장 줄은 없다

### Requirement: 처리기가 조용히 넘기는 요청은 처리기에 닿은 뒤에만 빠진다

API는 VM 동작·이동·스냅샷과 클러스터 사이 옮기기의 `dry_run`, 옮기기 예약의 연장과 이미 없는 예약의 취소, 공개 백업 API의 리스 늘리기와 데이터 블록 요청을
처리기가 그렇게 표시했을 때 감사에 적지 않고, 표시하기 전에 거절한 것은 적어야 한다(SHALL).

#### Scenario: VM 동작의 미리 보기

- **WHEN** 관리자가 `POST /vms/web/actions/stop?dry_run=true`를 불러 200을 받는다
- **THEN** 감사 줄이 남지 않는다

#### Scenario: 처리기가 거절한 미리 보기

- **WHEN** 관리자가 꺼진 VM에 `POST /vms/{key}/actions/reboot?dry_run=true`를 불러 4xx를 받는다
- **THEN** 감사 줄이 남지 않는다

#### Scenario: 권한이 없는 미리 보기

- **WHEN** 볼 수만 있는 사용자가 `POST /vms/web/actions/stop?dry_run=true`를 불러 403을 받는다
- **THEN** `status`가 403인 줄이 남는다

#### Scenario: 표시하는 자리는 처리기마다 다르다

- **WHEN** 관리자가 이름의 꼴이 틀린 `POST /vms/web/snapshots?dry_run=true`를 불러 400을 받는다
- **THEN** 스냅샷은 이름을 본 뒤에 표시하므로 `status`가 400인 줄이 남는다

#### Scenario: 이미 없는 예약을 취소한다

- **WHEN** 다른 클러스터가 이미 지워진 예약에 `POST /fleet/incoming/{vm}/abort`를 불러 200을 받는다
- **THEN** 감사 줄이 남지 않고, 예약이 있어서 취소했으면 `vm.fleet_migrate.abort`로 시작하는 설명이 든 줄이 남는다

### Requirement: 동작과 대상은 경로에서 정한다

API는 요청의 감사 줄에 `action`을 `<메서드> <경로 템플릿>`으로, `path`를 `/api/v1` 아래의 실제 경로에서 쿼리를 뺀 것으로, `target`을 템플릿의 첫 조각(`kind`)과
첫 매개변수의 값(`key`)으로 적고 매개변수가 없으면 `target`을 `null`로 적어야 한다(SHALL).

#### Scenario: 매개변수가 있는 경로

- **WHEN** 관리자가 `DELETE /users/carol?reason=secret`을 부른다
- **THEN** `action`은 `DELETE /users/{key}`, `path`는 `/users/carol`, `target`은 `{"kind":"users","key":"carol"}`다
- **AND** 쿼리의 `reason=secret`은 어느 칸에도 없다

#### Scenario: 매개변수가 여럿이다

- **WHEN** `POST /vms/web-1/actions/start`를 부른다
- **THEN** `action`은 `POST /vms/{key}/actions/{action}`, `target`은 `{"kind":"vms","key":"web-1"}`이고 어느 동작인지는 `path`에만 있다

#### Scenario: 매개변수가 없는 경로

- **WHEN** `POST /users`를 부른다
- **THEN** `target`은 `null`이다

#### Scenario: 이름에 다른 글자가 있다

- **WHEN** 경로의 이름이 퍼센트로 인코딩되어 온다
- **THEN** `path`와 `target.key`는 풀지 않은 그대로다

### Requirement: 주체는 인증된 사용자이고 인증 방식은 시도한 대로 적는다

API는 SCIM 전용 주체를 포함해 인증된 요청의 줄에 `user`·`user_id`·`role`을 그 사용자로 적고 인증되지 않았으면 셋을 `null`로 적으며, `auth`를 세션이면 `session`, `Bearer` 토큰이면
인증에 실패해도 `token`, 그 밖에는 `none`으로 적어야 한다(SHALL).

#### Scenario: SCIM 쓰기와 SAML 로그인

- **WHEN** 영역 `corp`의 유효한 SCIM 토큰으로 감사 대상 요청을 보낸다
- **THEN** `user`는 `scim:corp`, `user_id`는 모두 0인 UUID, 역할은 `none`, 인증 방식은 `token`이다
- **AND** SAML 응답을 받아 로그인이 완료되면 사용자와 세션 인증을 기록하고 `detail`에는 영역과 사용자 이름을 적는다

#### Scenario: 토큰

- **WHEN** 관리자가 API 토큰으로 `POST /users`를 부른다
- **THEN** `user`는 `admin`, `role`은 `admin`, `auth`는 `token`이고 `user_id`가 있다

#### Scenario: 틀린 토큰

- **WHEN** 틀린 `Bearer` 토큰으로 `DELETE /users/vic`을 불러 401을 받는다
- **THEN** `user`와 `user_id`는 `null`이고 `auth`는 `token`이다

#### Scenario: 세션

- **WHEN** 로그인한 쿠키로 `POST /tokens`를 부른다
- **THEN** `user`는 로그인한 사용자이고 `auth`는 `session`이다

#### Scenario: 끝난 세션

- **WHEN** 만료된 세션 쿠키로 `POST /tokens`를 불러 401을 받는다
- **THEN** `user`는 `null`이고 `auth`는 `none`이다

#### Scenario: 누구 것인지 알지만 받지 않은 자격 증명

- **WHEN** 만료되거나 폐기된 토큰으로, 또는 둘째 단계가 남은 세션으로 `POST /tokens`를 불러 401을 받는다
- **THEN** 두 줄 모두 `user`가 `null`이고 `auth`는 차례로 `token`과 `none`이다

#### Scenario: 둘째 단계가 남은 로그인

- **WHEN** 2단계 인증을 쓰는 `alice`가 맞는 비밀번호로 `POST /auth/login`을 불러 200을 받고, 둘째 단계를 틀려 401을 받는다
- **THEN** 두 줄 모두 `user`는 `alice`이고 `auth`는 `session`이다

#### Scenario: 세션 표로 부르는 공개 백업 API

- **WHEN** 백업 프로그램이 세션 표로 `POST /backup-data/{id}/finish`를 부른다
- **THEN** 사용자로 인증하는 경로가 아니므로 `user`는 `null`, `auth`는 `none`이다

### Requirement: 줄은 요청을 받은 노드가 이름·주소·때를 붙여 남긴다

요청을 받은 노드는 감사 줄마다 새 UUID v7인 `id`, 자기 이름인 `node`, 클라이언트 주소인 `ip`, 답의 상태인 `status`, 답이 정해진 때인 `time`(유닉스 밀리초)과 받아서
답이 정해지기까지의 `duration_ms`를 적어야 한다(SHALL).

#### Scenario: 노드와 주소

- **WHEN** 노드 `node1`이 `127.0.0.1`에서 온 바꾸는 요청을 받는다
- **THEN** 줄의 `node`는 `node1`, `ip`는 `127.0.0.1`이다

#### Scenario: 믿는 프록시 뒤

- **GIVEN** 믿는 프록시로 정한 주소에서 `X-Forwarded-For: 203.0.113.7`이 붙어 온다
- **WHEN** 로그인에 실패한다
- **THEN** `ip`는 `203.0.113.7`이고, 같은 요청을 프록시를 믿지 않는 노드가 받으면 프록시의 주소다

#### Scenario: IPv4가 IPv6 꼴로 온다

- **WHEN** 연결 주소가 `::ffff:10.0.0.1`이다
- **THEN** `ip`는 `10.0.0.1`이다

#### Scenario: 다른 노드가 일을 하는 요청

- **WHEN** 노드 `node1`이 받은 요청의 일을 노드 `node2`가 한다
- **THEN** 노드 사이 호출은 감사에 남지 않으므로 줄은 `node`가 `node1`인 것 하나다

### Requirement: 설명은 처리기가 남긴 짧은 글이고 요청 본문은 적지 않는다

API는 감사 줄의 `detail`에 처리기가 마지막으로 남긴 글만 적고, 요청 본문과 쿼리를 그대로 옮기지 않으며, 처리기가 남긴 글이 없으면 `detail`을 `null`로 적어야
한다(SHALL).

#### Scenario: 키를 넣는 요청

- **WHEN** 관리자가 `PUT /subscription`으로 id가 `sub-1`인 구독 키를 넣는다
- **THEN** `detail`은 `id=sub-1`이고 키 자체는 없다

#### Scenario: 비밀번호를 보내는 요청

- **WHEN** 로그인에 한 번 실패하고 한 번 성공한다
- **THEN** 두 줄의 `detail`은 `username=<이름>`이고 감사 로그 파일 어디에도 `<비밀번호>`가 없다

#### Scenario: 처리기가 글을 남기지 않는다

- **WHEN** 관리자가 틀린 키로 `PUT /subscription`을 부른다
- **THEN** `detail`은 `null`이다

#### Scenario: 처리기가 본문이나 쿼리에서 골라 적는다

- **WHEN** 위임자가 `GET /principals?q=ali`로 주체 둘을 찾는다
- **THEN** `path`는 `/principals`이고 `detail`은 `principal search "ali": 2 found`다

#### Scenario: 거절되기 전에 남긴 글

- **WHEN** 처리기가 글을 남긴 뒤에 요청이 거절된다
- **THEN** 실패한 줄의 `detail`에도 그 글이 있으므로 한 일인지는 `status`로 가린다

#### Scenario: 만들기의 처리기가 글을 남기지 않는다

- **WHEN** 관리자가 `POST /users`로 사용자를 만든다
- **THEN** 줄의 `target`과 `detail`이 모두 `null`이라 만든 이름은 이 줄에 없다

### Requirement: 비밀을 받는 칸은 설명에 넣지 않고 정한 값은 가려 적는다

API는 비밀번호·토큰·키를 받는 칸의 값을 감사 줄에 넣지 않고, 받기 URL의 사용자 정보는 `***@`로 쿼리는 `?***`로, 이름의 꼴이 아닌 로그인 이름은 `<invalid>`로, 내려받기 링크의
토큰은 `-`로 바꿔 적어야 한다(SHALL).

#### Scenario: 자격이 든 URL에서 볼륨을 받는다

- **WHEN** 관리자가 사용자 정보와 쿼리가 든 URL로 `POST /volumes/download`를 부른다
- **THEN** `detail`의 URL은 `https://***@images.example.com/a.img?***` 꼴이다

#### Scenario: 이름의 꼴이 아닌 로그인 이름

- **WHEN** 이름 칸에 로컬 사용자 이름의 꼴이 아닌 글을 넣어 로그인에 실패한다
- **THEN** `detail`은 `username=<invalid>`다

#### Scenario: 게스트의 비밀번호를 바꾼다

- **WHEN** 관리자가 VM `web`의 게스트 사용자 `root`의 비밀번호를 바꾼다
- **THEN** `detail`은 `vm guest password web user root`다

#### Scenario: 원격에 로그인해 토큰을 받는다

- **WHEN** 관리자가 원격 클러스터의 사용자 `ops`로 토큰을 받는다
- **THEN** `detail`은 `token for remote <원격 주소> as user ops`이고 비밀번호와 받은 토큰은 없다

### Requirement: 대신 부른 쪽은 설명의 앞뒤에 붙는다

API는 `detail`을 도우미의 표시, 처리기의 글, `on-behalf-of=<값>`의 차례로 `; `로 이어 적고, `<값>`은 `X-Orbivisor-On-Behalf-Of` 머리에서 보이는 ASCII 글자만 200바이트까지
옮겨야 한다(SHALL).

#### Scenario: 다른 클러스터가 중계한 요청

- **WHEN** 원격 클러스터가 `X-Orbivisor-On-Behalf-Of: test/admin`이 붙은 `POST /vms/web/actions/start`를 받는다
- **THEN** `user`는 토큰의 주인이고 `detail`은 `on-behalf-of=test/admin`이다

#### Scenario: 머리에 다른 글자가 있다

- **WHEN** 머리의 값이 `lab/a b`이거나 공백뿐이거나 300바이트다
- **THEN** 차례로 `on-behalf-of=lab/ab`가 되고, 붙지 않고, 값이 200바이트로 잘린다

#### Scenario: 도우미가 부른 요청

- **WHEN** 사용자가 물은 도우미가 대화 안에서 `POST /simulate`를 부른다
- **THEN** 줄의 `user`와 `ip`는 물은 사용자의 것이고 `detail`은 `assistant conversation=<대화 id> turn=1 call=<호출 id>`로 시작한다

#### Scenario: 승인한 도우미 제안

- **WHEN** 사용자가 도우미의 제안을 승인해 VM 동작이 적용된다
- **THEN** 적용한 요청의 줄은 승인한 사용자의 것이고 `detail`은 `ai.proposal.apply proposal=<제안 id>`다

#### Scenario: 중계가 아닌 요청에 머리가 있다

- **WHEN** 중계가 아닌 요청이나 인증에 실패한 요청에 `X-Orbivisor-On-Behalf-Of`가 붙어 있다
- **THEN** 확인하지 않고 똑같이 `on-behalf-of=<값>`을 붙이므로 이 값은 보낸 쪽이 댄 말이다

### Requirement: 상태만으로 알 수 없는 결과는 따로 적는다

API는 처리기가 미리 보기였다고 알린 요청의 줄에 `outcome`을 `dry_run`으로, 302로 끝난 OIDC 콜백과 303으로 끝난 SAML 응답 처리의 실패에 `failed`로 적고, 그 밖의 줄에는 `outcome` 칸을 두지 않아야 한다(SHALL).

#### Scenario: SAML의 두 가지 303 응답

- **WHEN** 허용된 역할이 없어 SAML 로그인 완료 단계가 `no_role`로 실패한다
- **THEN** 303 응답이더라도 감사 결과는 `failed`다
- **AND** IdP에서 시작해 다시 로그인을 시작하도록 보내는 303에는 실패 표시가 없다

#### Scenario: 적용의 미리 보기

- **WHEN** 관리자가 `POST /apply?dry_run=true`를 불러 200을 받는다
- **THEN** 줄의 `outcome`은 `dry_run`이고 `task`는 없다

#### Scenario: 진짜 적용

- **WHEN** 같은 본문으로 `POST /apply`를 불러 202를 받는다
- **THEN** 줄에 `outcome`이 없다

#### Scenario: 실패한 콜백

- **WHEN** 허용된 역할이 없는 사용자가 OIDC로 로그인해 302로 로그인 화면에 돌아간다
- **THEN** 줄의 `status`는 302, `outcome`은 `failed`다

#### Scenario: 미리 보기를 알리는 다른 요청

- **WHEN** GPU 풀 만들기·바꾸기, 권한 주기, 폴더로 옮기기, 설정 되돌리기, SDN 자동 설정과 잠금, 네트워크 옮기기를 `dry_run`으로 부른다
- **THEN** 200으로 끝난 줄의 `outcome`은 `dry_run`이다

### Requirement: 요청이 만든 첫 Task의 id를 적는다

API는 요청을 처리하면서 Task를 만들었으면 감사 줄의 `task`에 가장 먼저 만든 Task의 id를 적고, 만들지 않았으면 `task` 칸을 두지 않아야 한다(SHALL).

#### Scenario: Task를 시작한 요청

- **WHEN** 관리자가 `POST /apply`를 불러 202와 Task를 받는다
- **THEN** 줄의 `task`는 답에 든 Task의 id다

#### Scenario: Task를 여럿 만든다

- **WHEN** 한 요청이 Task 둘을 만든다
- **THEN** `task`는 먼저 만든 것의 id다

### Requirement: 다룬 폴더의 id를 적는다

API는 폴더 쓰기, 폴더로 옮기기, 폴더에 준 권한의 주기와 빼기, 클러스터 사이 옮기기의 시작·예약·확정·풀기를 받아들인 줄에 그 요청이 다룬 폴더의 id를 루트와 겹치는 것을
빼고 `folders`에 적고, 그 밖의 줄에는 `folders` 칸을 두지 않아야 한다(SHALL).

#### Scenario: 폴더 이름을 바꾼 뒤

- **GIVEN** 폴더 `team-a`에 하위 폴더를 만들고 권한을 준 뒤 이름을 `team-x`로 바꾸고, 새 폴더 `team-a`를 만들었다
- **WHEN** 앞 폴더의 id로 감사 로그를 거른다
- **THEN** 옛 이름으로 남은 줄이 나오고, 새 `team-a`를 만든 줄은 나오지 않는다

#### Scenario: 폴더로 옮긴다

- **WHEN** 폴더 A의 VM을 폴더 B로 옮긴다
- **THEN** `folders`에는 A와 B의 id가 있다

#### Scenario: 루트에서 다룬다

- **WHEN** 루트에 폴더를 만든다
- **THEN** `folders`에는 새 폴더의 id만 있다

#### Scenario: 거절되거나 바뀐 것이 없다

- **WHEN** 폴더 쓰기가 403이나 409로 거절되거나, `PATCH /folders/{id}`가 지금과 같은 값이라 바뀐 것 없이 200으로 끝난다
- **THEN** 줄에 `folders` 칸이 없다

#### Scenario: VM에 권한을 준다

- **WHEN** 관리자가 폴더가 아니라 VM을 대상으로 `POST /grants`를 부른다
- **THEN** 그 VM이 폴더에 들어 있어도 `folders` 칸이 없다

### Requirement: 메서드는 32바이트에서 나머지 긴 값은 512바이트에서 자른다

노드는 감사 줄의 `path`, `target.key`, `detail`, `user`, `action`이 512바이트를 넘거나 `method`가 32바이트를 넘으면 해당 한도 안의 글자 경계에서 자르고 끝에 `…`를 붙여야 한다(SHALL).

#### Scenario: 긴 경로와 한글 설명

- **WHEN** 60 KiB인 경로와 3바이트 글자 300자인 설명이 온다
- **THEN** 경로는 앞 512바이트 뒤에 `…`가 붙고, 설명은 앞 170자(510바이트) 뒤에 `…`가 붙는다

#### Scenario: 긴 메서드

- **WHEN** ASCII 문자 400,000개로 된 `method`로 `action`을 만든다
- **THEN** `method`는 앞 32자, `action`은 앞 512자 뒤에 각각 `…`가 붙는다

### Requirement: 사용자를 모르는 요청은 주소마다 1분에 60줄까지 남는다

노드는 기록 대기열로 보내기 전에 `AuditLog::record`에 들어온 `user`가 없는 줄을 IPv4 주소나 IPv6 `/64` 네트워크마다, 주소가 없는 줄은 모두 한 묶음으로 세어 첫 줄부터 1분에 60개까지만 적고, 넘친 수를 그 1분이 지난 뒤나
멈출 때 `audit.suppressed` 한 줄로 적어야 한다(SHALL).

#### Scenario: 한 주소에서 로그인 실패가 몰린다

- **WHEN** `10.0.0.1`에서 로그인 실패 62개가 1분 안에 온다
- **THEN** 60줄만 남고, 1분이 지난 뒤 `action`이 `audit.suppressed`, `ip`가 `10.0.0.1`, `detail`이 `2 unauthenticated requests not recorded since <시작 시각 RFC 3339>`인 줄이
  새 요청이 없어도 남는다

#### Scenario: 로그인한 사용자

- **WHEN** 같은 주소에서 로그인한 사용자가 1분에 100번 바꾸는 요청을 보낸다
- **THEN** 100줄이 모두 남는다

#### Scenario: IPv6

- **WHEN** 같은 `/64` 안의 서로 다른 주소 61개에서 한 번씩 실패한다
- **THEN** 60줄이 저마다의 주소로 남고 `audit.suppressed`의 `ip`는 `2001:db8:1:2::/64` 꼴이다

#### Scenario: 세는 주소가 너무 많다

- **GIVEN** 주소 10,000개를 세고 있다
- **WHEN** 새 주소에서 요청이 온다
- **THEN** 가장 먼저 시작한 주소를 그만 세고, 그 주소에서 넘친 수가 있으면 곧바로 적는다

#### Scenario: 노드가 스스로 남기는 줄

- **WHEN** 한 노드가 `AuditLog::record`로 사용자도 주소도 없는 줄을 1분 안에 61개 남긴다
- **THEN** 60줄만 남고 1분이 지난 뒤 `ip`가 빈 `audit.suppressed` 줄이 1개가 넘쳤다고 적는다
- **AND** 사용자를 채운 줄(여러 VM 만들기, 선언형 적용, 도우미)은 세지 않는다

### Requirement: 요청은 감사 쓰기를 기다리지 않는다

노드는 감사 줄을 10,000개까지 담는 대기열로 넘겨 요청이 디스크를 기다리지 않게 하고, 대기열이 차서 버린 줄이 있으면 넘침이 풀린 뒤 버린 수를 `audit.dropped`로 적어야 한다(SHALL).

#### Scenario: 대기열이 찬다

- **WHEN** 쓰기가 밀려 대기열이 찬 동안 줄 3개가 더 온다
- **THEN** 셋은 버려지고 요청은 그대로 끝난다
- **AND** 복구 표시 뒤에 `action`이 `audit.dropped`, `status`가 0, `detail`이 `3 entries dropped`인 줄이 남는다

### Requirement: 전송 대기열과 밀린 항목 한도를 넘어 버린 줄을 센다

노드는 전송 대기열이 찼거나 쓰는 쪽이 끝나 넘기지 못한 줄과 밀린 항목 한도를 넘어 버린 줄을 `audit.dropped`의 수로 세고 재시도할 줄은 빼야 한다(SHALL).

#### Scenario: 디스크가 차서 쓰지 못했다

- **WHEN** 디스크가 차 있는 동안 줄 5개를 파일에 쓰지 못하고, 자리가 난 뒤 줄 하나를 쓴다
- **THEN** 한도 안에서 기다린 5개는 복구 후 기록되며 그 실패만으로 `audit.dropped`가 생기지 않는다

#### Scenario: 버린 수를 적은 뒤

- **WHEN** 버린 수 3을 `audit.dropped`로 적은 뒤 더 버린 것 없이 줄이 이어진다
- **THEN** 수는 0부터 다시 세므로 `audit.dropped`가 더 남지 않는다

### Requirement: 노드가 스스로 한 일은 이름 붙인 동작으로 적는다

노드는 스스로 남기는 줄을 `user`·`user_id`·`role` 없이 `auth` `none`, 빈 `ip`·`method`·`path`, `status` 0으로 적고 `<무엇>.<일>` 꼴의 `action`과 대상과 설명을 채우되,
`audit.dropped`와 `audit.suppressed`는 대상을 `null`로 두어야 한다(SHALL).

#### Scenario: 본딩 포트가 내려간다

- **WHEN** 노드 `n1`이 `bond0`의 포트 `eno2`가 내려간 것을 적는다
- **THEN** `action`은 `node.bond-degraded`, `target`은 `{"kind":"nodes","key":"n1"}`, `detail`은 `bond0: eno2 down`이다
- **AND** `user`는 `null`, `ip`는 빈 글, `status`는 0이다

#### Scenario: Task가 한 일

- **WHEN** 볼륨 지우기 Task가 데이터를 지운다
- **THEN** `volume.wiped` 줄에 사용자는 없고 `task`에 그 Task의 id가 있다

### Requirement: 노드가 스스로 한 일은 정한 것만 남는다

노드는 요청 없이 스스로 한 일 가운데 본딩과 GPU 구성의 바뀜, 넘겨받기·되살림·클러스터 업그레이드의 끝, 기준 CPU의 바뀜, 자동 옮기기, 노드의 대기·깨우기와 PDU 콘센트, 네트워크 영역과
SDN의 자동 구성, 옛 주소 허용의 끝, 계정 잠금, 토큰의 재사용과 원격 토큰의 교체, 종류 폴더 바꾸기, 겹친 경보 규칙 지우기, 인증서 받기, 볼륨 데이터 지우기, 클러스터 사이 옮기기와 VMware
이전의 결과, 해시 사슬의 시작과 깨짐, 서명 키·보존 기간·삭제·시계 변화·쓰기 복구를 감사에 적어야 한다(SHALL).

#### Scenario: 노드와 클러스터의 일

- **WHEN** 본딩, GPU 드라이버와 MIG 구성, 기준 CPU가 바뀌거나 넘겨받기, 되살림, 업그레이드의 끝, 자동 옮기기, 대기와 깨우기, 콘센트 켜고 끄기가 일어난다
- **THEN** `action`은 차례로 `node.bond-degraded`·`node.bond-down`·`node.bond-recovered`, `node.gpu-bind`, `node.mig-layout`, `cpu.baseline`, `cluster.takeover`,
  `cluster.restore`, `cluster-upgrade.finish`, `placement.move`, `power.standby`, `power.wake`, `pdu.outlet`이다

#### Scenario: 네트워크·접근·데이터의 일

- **WHEN** 그 밖의 정한 일이 일어난다
- **THEN** `action`은 `network-zone.auto`, `sdn.auto`, `vm.ip-transition.end`, `user.locked`, `api_token.reuse_detected`, `remote.token_rotated`, `remote.token_rotation_failed`,
  `folder.convert`, `alert-rule.fold`, `acme.order`, `volume.wiped`, `volume.wipe-failed`, `vm.fleet_move.*`, `vm.fleet_migrate.*`, `vmware-vm.*` 가운데 하나다

#### Scenario: 계정이 잠긴다

- **WHEN** `alice`의 로그인이 정한 수 5번을 잇달아 실패해 계정이 잠긴다
- **THEN** 요청의 줄과 따로 `action`이 `user.locked`, `target`이 `{"kind":"users","key":"alice"}`, `detail`이 `5 failed logins`인 줄이 남는다

#### Scenario: API를 끈 노드의 Task

- **WHEN** API를 끈 노드가 볼륨 데이터 지우기나 클러스터 사이 옮기기의 Task를 맡는다
- **THEN** `volume.wiped`나 `vm.fleet_move.out` 같은 줄이 남지 않는다

#### Scenario: 감사 로그 자체의 상태 변화

- **WHEN** 서명 키 알림, 보존 일수 변경, 만료 삭제, 하루를 넘긴 시계 변화, 쓰기 복구가 일어난다
- **THEN** 차례로 `audit.signing-key`, `audit.retention`, `audit.expired`, `audit.clock-jumped`, `audit.recovered`를 적는다

### Requirement: 사용자가 시킨 일의 줄은 그 사용자를 채운다

노드는 선언형 적용과 여러 VM 만들기의 Task와 도우미가 요청 밖에서 남기는 줄에 그 일을 시킨 사용자의 `user`·`user_id`·`role`을 채우고, 그 Task가 안에서 부른 처리기의 요청 줄은
따로 남기지 않아야 한다(SHALL).

#### Scenario: 여러 VM 만들기

- **WHEN** 관리자가 `POST /vm-batches`로 VM 3대를 만든다
- **THEN** 요청의 줄 하나와 `user`가 `admin`인 `vm-batch.create` 줄 셋이 남고, 대마다의 `POST /vms` 줄은 없다

#### Scenario: 선언형 적용

- **WHEN** 관리자가 폴더 하나를 만드는 문서를 적용한다
- **THEN** 요청의 줄 `POST /apply`와 Task가 남긴 `apply.create` 줄이 따로 있고, 뒤 줄의 `ip`와 `path`는 비어 있다

#### Scenario: 도우미가 요청 밖에서 남기는 줄

- **WHEN** `admin`이 물은 도우미가 대화를 시작하고 도구를 부른다
- **THEN** `ai.message`와 `ai.tool` 줄의 `user`·`role`·`auth`·`ip`는 물은 사용자의 것이고 `target`은 `{"kind":"ai","key":"<대화 id>"}`다
- **AND** `method`와 `path`는 비고 `status`는 0이다

### Requirement: 감사 줄은 같은 요청의 설정 이력과 id로 이어진다

API는 감사 줄의 `id`를 그 요청이 남긴 설정 이력 줄의 `request`와 같은 값으로 적어야 한다(SHALL).

#### Scenario: 폴더를 만든다

- **WHEN** 관리자가 `POST /folders`로 폴더를 만든다
- **THEN** 그 폴더의 설정 이력 줄의 `request`를 `id`로 가진 감사 줄이 있고 `action`은 `POST /folders`다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 바꾸는 요청은 결과와 상관없이 한 줄로 남는다 | `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/lib.rs::router` `crates/orbivisor-api/src/authz_routes.rs::refuse_unaudited` | `crates/orbivisor-api/tests/audit.rs::a_changing_request_is_recorded_with_who_and_what` `crates/orbivisor-api/tests/audit.rs::denied_and_unauthenticated_requests_are_recorded` `crates/orbivisor-api/tests/audit.rs::a_subscription_key_is_recorded_by_its_id` `crates/orbivisor-api/tests/audit.rs::block_refuses_audited_requests_until_the_log_is_written_again` | 시험 |
| 맞는 라우트가 없는 요청은 남지 않는다 | `crates/orbivisor-api/src/lib.rs::router` `crates/orbivisor-api/src/authz_routes.rs::layer` | — | 코드 |
| 읽기는 정한 넷만 남는다 | `crates/orbivisor-api/src/audit.rs::layer` | `crates/orbivisor-api/tests/audit.rs::reads_are_not_recorded_but_opening_a_console_is` `crates/orbivisor-api/tests/oidc_login.rs::callbacks_are_audited` `crates/orbivisor-api/tests/inventory.rs::delegates_find_principals_by_name` `crates/orbivisor-api/tests/state_backup.rs::audit_on_set_run_download` | 시험 |
| 로그와 내려받기의 읽기는 처리기가 따로 남긴다 | `crates/orbivisor-api/src/audit.rs::record_action` `crates/orbivisor-api/src/audit.rs::record_stream` `crates/orbivisor-api/src/vm_logs.rs::get_vm_logs` `crates/orbivisor-api/src/vm_logs.rs::first_read` `crates/orbivisor-api/src/node_logs.rs::get_node_logs` `crates/orbivisor-api/src/vm_exports.rs::DownloadAudit` `crates/orbivisor-api/src/audit.rs::via_assistant` `crates/orbivisor-api/src/diagnose.rs::log_entries` | `crates/orbivisor-api/tests/vm_logs.rs::needs_vm_console_and_is_audited_without_the_text` `crates/orbivisor-api/tests/node_logs.rs::admins_read_masked_node_logs` `crates/orbivisor-api/tests/diagnose.rs::a_failed_start_is_diagnosed_as_wont_start` `crates/orbivisor-api/tests/vm_exports.rs::exports_a_stopped_vm_and_streams_an_ova_that_imports_back` `crates/orbivisor-api/tests/usage.rs::export_is_deterministic_and_audited` `crates/orbivisor-api/tests/remotes.rs::the_proxy_relays_the_console` `crates/orbivisor-api/tests/ai_diagnose_tools.rs::admins_read_masked_logs_and_diagnoses_through_the_tools` | 시험 |
| 잦은 확인과 업로드 조각과 화면 설정은 감사에서 뺀다 | `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/audit.rs::QUIET_CHECK` `crates/orbivisor-api/src/audit.rs::QUIET_BATCH_CHECK` `crates/orbivisor-api/src/audit.rs::QUIET_CHUNK` `crates/orbivisor-api/src/audit.rs::quiet_route` | `crates/orbivisor-api/tests/vm_checks.rs::checks_are_not_audited` `crates/orbivisor-api/tests/vm_batches.rs::a_batch_creates_volumes_and_vms_without_plain_passwords` `crates/orbivisor-api/tests/uploads.rs::uploads_keep_the_fingerprint_and_audit_only_open_complete_discard` `crates/orbivisor-api/tests/user_prefs.rs::preferences_are_not_audited` | 시험 |
| 처리기가 조용히 넘기는 요청은 처리기에 닿은 뒤에만 빠진다 | `crates/orbivisor-api/src/audit.rs::AuditNote` `crates/orbivisor-api/src/vms.rs::vm_action` `crates/orbivisor-api/src/vms.rs::migrate_vm` `crates/orbivisor-api/src/backup_api.rs::data_write` `crates/orbivisor-api/src/fleet_incoming.rs::renew_incoming` `crates/orbivisor-api/src/backup_api.rs::data_keepalive` `crates/orbivisor-api/src/fleet_incoming.rs::abort_incoming` | `crates/orbivisor-api/tests/ai_proposals.rs::the_two_dry_runs_check_without_writing` | 시험 |
| 동작과 대상은 경로에서 정한다 | `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/audit.rs::target` `crates/orbivisor-api/src/audit.rs::api_path` | `crates/orbivisor-api/tests/audit.rs::a_changing_request_is_recorded_with_who_and_what` `crates/orbivisor-api/src/audit.rs::target_is_the_first_segment_and_the_first_parameter` | 시험 |
| 주체는 인증된 사용자이고 인증 방식은 시도한 대로 적는다 | `crates/orbivisor-api/src/audit.rs::note_auth` `crates/orbivisor-api/src/audit.rs::AuditSlot` `crates/orbivisor-api/src/auth.rs::Principal` `crates/orbivisor-api/src/users.rs::login` `crates/orbivisor-api/src/auth.rs::PendingPrincipal` `crates/orbivisor-api/src/scim.rs::authenticate` `crates/orbivisor-api/src/saml_login.rs::saml_acs` | `crates/orbivisor-api/tests/audit.rs::denied_and_unauthenticated_requests_are_recorded` `crates/orbivisor-api/tests/audit.rs::session_requests_and_logout_name_the_user` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` `crates/orbivisor-api/tests/saml_login.rs::a_login_goes_through_the_identity_provider` | 시험 |
| 줄은 요청을 받은 노드가 이름·주소·때를 붙여 남긴다 | `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/limit.rs::ClientIp` | `crates/orbivisor-api/tests/audit.rs::a_changing_request_is_recorded_with_who_and_what` `crates/orbivisor-api/tests/proxy.rs::forwarded_for_is_the_client_only_behind_a_trusted_proxy` `crates/orbivisor-api/src/audit.rs::writes_and_reads_back_with_private_permissions` | 시험 |
| 설명은 처리기가 남긴 짧은 글이고 요청 본문은 적지 않는다 | `crates/orbivisor-api/src/audit.rs::AuditNote` `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/principals.rs::list_principals` | `crates/orbivisor-api/tests/audit.rs::a_subscription_key_is_recorded_by_its_id` `crates/orbivisor-api/tests/audit.rs::logins_are_recorded_without_the_password` `crates/orbivisor-api/tests/inventory.rs::delegates_find_principals_by_name` | 시험 |
| 비밀을 받는 칸은 설명에 넣지 않고 정한 값은 가려 적는다 | `crates/orbivisor-api/src/users.rs::login_local` `crates/orbivisor-api/src/volumes.rs::download_volume` `crates/orbivisor-types/src/image_catalog.rs::redact_source_url` `crates/orbivisor-api/src/remote_login.rs` `crates/orbivisor-api/src/guest.rs` `crates/orbivisor-api/src/vm_exports.rs::download_export` | `crates/orbivisor-api/tests/audit.rs::logins_are_recorded_without_the_password` `crates/orbivisor-api/tests/audit.rs::a_subscription_key_is_recorded_by_its_id` `crates/orbivisor-api/src/volumes.rs::redact_url_hides_user_info_only` | 시험 |
| 대신 부른 쪽은 설명의 앞뒤에 붙는다 | `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/audit.rs::on_behalf_of` `crates/orbivisor-api/src/ai/tools/dispatch.rs::AiCallTag` | `crates/orbivisor-api/src/audit.rs::on_behalf_of_keeps_visible_ascii_only` `crates/orbivisor-api/tests/remotes.rs::proxied_changes_are_audited_here` `crates/orbivisor-api/tests/ai_tools.rs::preview_posts_are_audited_with_the_conversation` `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver` | 시험 |
| 상태만으로 알 수 없는 결과는 따로 적는다 | `crates/orbivisor-api/src/audit.rs::AuditNote` `crates/orbivisor-types/src/audit.rs::AuditOutcome` `crates/orbivisor-api/src/oidc_login.rs::failure` `crates/orbivisor-api/src/saml_login.rs::saml_acs` | `crates/orbivisor-api/tests/audit.rs::a_dry_run_and_a_started_task_are_told_apart` `crates/orbivisor-api/tests/oidc_login.rs::callbacks_are_audited` `crates/orbivisor-api/tests/saml_login.rs::a_login_goes_through_the_identity_provider` | 시험 |
| 요청이 만든 첫 Task의 id를 적는다 | `crates/orbivisor-api/src/audit.rs::note_task` `crates/orbivisor-api/src/audit.rs::layer` | `crates/orbivisor-api/tests/audit.rs::a_dry_run_and_a_started_task_are_told_apart` | 시험 |
| 다룬 폴더의 id를 적는다 | `crates/orbivisor-api/src/audit.rs::AuditNote` `crates/orbivisor-api/src/folders.rs::move_members` `crates/orbivisor-api/src/permissions.rs::target_folder` `crates/orbivisor-types/src/audit.rs::AuditEntry` | `crates/orbivisor-api/tests/previews.rs::audit_filters_by_folder` | 시험 |
| 메서드는 32바이트에서 나머지 긴 값은 512바이트에서 자른다 | `crates/orbivisor-api/src/audit.rs::truncate_fields` `crates/orbivisor-api/src/audit.rs::MAX_FIELD_BYTES` `crates/orbivisor-api/src/audit.rs::MAX_METHOD_BYTES` | `crates/orbivisor-api/src/audit.rs::long_fields_are_cut_at_512_bytes` | 시험 |
| 사용자를 모르는 요청은 주소마다 1분에 60줄까지 남는다 | `crates/orbivisor-api/src/audit.rs::Unauthenticated` `crates/orbivisor-api/src/audit.rs::unauthenticated_key` `crates/orbivisor-api/src/audit.rs::suppressed_entry` | `crates/orbivisor-api/src/audit.rs::unauthenticated_entries_are_limited_per_ip_and_window` `crates/orbivisor-api/src/audit.rs::an_ended_window_is_written_without_new_requests` `crates/orbivisor-api/src/audit.rs::ipv6_is_limited_per_slash_64` `crates/orbivisor-api/src/audit.rs::the_oldest_window_goes_when_too_many_ips_are_counted` | 시험 |
| 요청은 감사 쓰기를 기다리지 않는다 | `crates/orbivisor-api/src/audit.rs::Inner` `crates/orbivisor-api/src/audit.rs::write_dropped` `crates/orbivisor-api/src/audit.rs::CHANNEL_CAPACITY` | `crates/orbivisor-api/src/audit.rs::an_overflow_is_recorded_as_audit_dropped` | 시험 |
| 전송 대기열과 밀린 항목 한도를 넘어 버린 줄을 센다 | `crates/orbivisor-api/src/audit.rs::Inner` `crates/orbivisor-api/src/audit.rs::write_dropped` `crates/orbivisor-api/src/audit.rs::Writer` `crates/orbivisor-api/src/audit.rs::run` `crates/orbivisor-api/src/audit.rs::settle` | `crates/orbivisor-api/src/audit.rs::recovery_is_recorded_with_reason_and_counts` | 시험 |
| 노드가 스스로 한 일은 이름 붙인 동작으로 적는다 | `crates/orbivisor-api/src/audit.rs::system_entry` `crates/orbivisor-api/src/tasks.rs::audit_wipe` | `crates/orbivisor-api/src/audit.rs::system_entries_have_a_target_and_detail_but_no_request` | 시험 |
| 노드가 스스로 한 일은 정한 것만 남는다 | `crates/orbivisor-api/src/audit.rs::system_entry` `crates/orbivisor-api/src/login_policy.rs` `crates/orbivisor-api/src/balancer.rs::start_moves` `crates/orbivisor-api/src/node_power.rs` `crates/orbivisor-api/src/zone_keeper.rs` `crates/orbivisor-api/src/spaces.rs` `crates/orbivisor-api/src/tasks.rs::audit_wipe` `crates/orbivisor-api/src/tasks/fleet_move.rs::audit` `crates/orbivisord/src/checks.rs` `crates/orbivisor-api/src/audit.rs::Writer::write_own` `crates/orbivisor-api/src/audit.rs::Writer::expire` `crates/orbivisor-api/src/audit.rs::settle` | `crates/orbivisor-api/tests/login_policy.rs::failed_logins_lock_the_account_until_unlocked` `crates/orbivisor-api/tests/token_policy.rs::reuse_after_the_grace_revokes_the_family` `crates/orbivisor-api/tests/volume_wipe.rs::deleting_a_volume_wipes_it_by_the_pool_policy` `crates/orbivisor-api/tests/cpu_models.rs::a_weaker_node_lowers_the_auto_baseline_and_running_vms_avoid_it` `crates/orbivisor-api/tests/restore_hold.rs::audits_restore_once` `crates/orbivisor-api/src/audit.rs::expires_only_files_older_than_the_days` `crates/orbivisor-api/src/audit.rs::recovery_is_recorded_with_reason_and_counts` | 시험 |
| 사용자가 시킨 일의 줄은 그 사용자를 채운다 | `crates/orbivisor-api/src/vm_batches.rs::record` `crates/orbivisor-api/src/declarative/apply.rs::record` `crates/orbivisor-api/src/audit.rs::as_principal` `crates/orbivisor-api/src/ai/service.rs::audit` | `crates/orbivisor-api/tests/vm_batches.rs::a_batch_creates_volumes_and_vms_without_plain_passwords` `crates/orbivisor-api/tests/ai_chat.rs::a_question_runs_tools_and_answers_with_evidence` | 시험 |
| 감사 줄은 같은 요청의 설정 이력과 id로 이어진다 | `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/audit.rs::change_meta` | `crates/orbivisor-api/tests/config_history.rs::api_writes_carry_actor_client_reason_and_audit_id` | 시험 |

## 확인 메모

- **369fe894 대조** — 시험은 SCIM 주체 이름과 SAML 성공·역할 거절의 상세를 확인한다. 결과 표시의 분기, 노드별 로그 감사 수준과 추가 QEMU 감사는 코드로 대조했다.

- **계보**: 설계 `docs/superpowers/specs/2026-11-06-enterprise-design.md` 2장과 계획 34가 미들웨어 하나로 모든 바꾸는 요청을 적는 방식, 한 줄의 칸, 콘솔 열기, 대기열과
  `audit.dropped`, 사용자를 모르는 줄의 상한을 정했다. 계획 73이 감사 줄의 id를 설정 이력과 이었고, 계획 77이 `outcome`과 `task`를 더하고 업로드 조각을 뺐다. 계획 83이
  `folders`와 주체 찾기의 기록을, 계획 84가 VM 동작·이동 미리 보기를 적지 않는 것과 도우미 표시를, 계획 90이 `on-behalf-of`와 `remote.console`을 더했다. 설계 2.1의 `action`(`vm.start`)과 `target.kind`(`vm`)는 같은 설계 2.6절이 지금 꼴로 바로잡았다. 해시 사슬의 칸(`seq`·`prev`·`hash`)은
  계획 127의 것이다. 계획 151이 쓰기 실패·긴 메서드 처리와 서명·보존을 더했고 계획 161은 개인 화면 설정을 기록에서 뺐다.
- **문서와 코드의 차이**:
  - `docs/guide/access.md` 감사 로그 — 콘솔 열기와 OIDC 콜백 말고 다른 `GET`은 적지 않는다 — `GET /principals`와 상태 백업 파일 내려받기도 적고, 로그 읽기·원격 콘솔·내보내기와 파일
    복원 내려받기·사용량 내보내기는 처리기가 따로 적는다.
  - 같은 절 — 바꾸는 API 요청(`POST`·`PUT`·`PATCH`·`DELETE`)을 적는다 — `POST /vm-checks`, `POST /vm-batch-checks`, `PUT /uploads/{id}`, `PATCH /auth/preferences`와 처리기가 조용히 넘기는 요청이 빠진다는 말이 없다(앞의 셋은 `docs/guide/vms.md`에 저마다 있다).
  - 같은 절 — 맞는 라우트가 없는 요청은 적지 않는다 — 경로는 있고 메서드만 없는 요청은 403으로 사용자 없이 남는다.
  - 같은 절의 항목 — 계획 77-7부터 더 있을 수 있는 칸은 `outcome`과 `task` 둘이다 — `folders`도 있다.
  - 같은 절 — `dry_run`은 `POST /apply`, 되돌리기, SDN 잠금, 네트워크 옮기기의 미리 보기다 — GPU 풀 만들기·바꾸기, 권한 주기, 폴더로 옮기기, SDN 자동 설정도 있다.
  - 같은 절 — IP마다의 상한은 인증 없는 항목(인증 실패·로그인 실패·익명)에 걸린다 — 노드가 스스로 적는 줄에도 걸린다(남은 의문).
  - 같은 절의 "한계" — 리버스 프록시 뒤에서는 `ip`가 프록시 주소다 — `[api] trusted_proxies`에 적은 프록시 뒤에서는 `X-Forwarded-For`의 클라이언트 주소다(`docs/guide/cluster.md`는 맞다).
  - 같은 "한계" — 각 문자열 필드는 512바이트까지만 적는다 — `path`·`target.key`·`detail`·`user`·`action`은 512바이트, `method`는 32바이트에서 자른다("항목"은 맞다).
  - 같은 절의 첫 문단 — API 요청과 로그인·로그아웃·콘솔·콜백을 적는다 — 노드가 스스로 적는 줄, 여러 VM 만들기와 선언형 적용의 Task가 적는 줄, 도우미가 요청 밖에서 적는 줄도 있다.
  - 같은 절의 "항목" — 비밀번호·키·토큰은 어디에도 넣지 않는다 — 정해진 칸의 값만 그렇다. 잘못 넣은 값과 바깥 시스템의 오류 글은 남을 수 있다(남은 의문). 이름 칸에 대해서는 같은 절의 "한계"가 인정한다.
  - 같은 "항목" — `user`는 인증 전이거나 실패하면 `null`이다 — 둘째 단계를 틀린 401에는 비밀번호가 맞은 그 사용자가 있다.
  - `docs/guide/usage.md`의 첫 절과 설계 `docs/superpowers/specs/2026-12-03-metering-design.md` — 리더가 계량을 처음 켜는 것은 감사 로그에 시스템으로 남는다 — 설정 쓰기와 데몬 로그만 있고
    감사 줄은 없다.
  - 설계 `docs/superpowers/specs/2026-11-25-declarative-design.md`의 감사 — 적용 Task의 단계 줄은 같은 요청 id로 묶인다 — 줄마다 새 `id`이고 `task`도 없으며 `detail`의 `plan <id>`로만 묶인다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 바꾸는 요청은 결과와 상관없이 한 줄로 남는다: "따로 정하지 않은 미리 보기"는 도우미가 부른 `POST /simulate`로만 시험한다.
  - 읽기는 정한 넷만 남는다: "거절된 읽기". 주체 찾기와 상태 백업 내려받기의 실패가 남는 것.
  - 로그와 내려받기의 읽기는 처리기가 따로 남긴다: 5분, 끊긴 내려받기, `path`의 `-`(시험의 단언은 토큰 자리를 직접 보지 않는다), "권한이 없어 읽지 못했다". "읽지 못했다", "기한이 지난 링크로 내려받는다". 5분은 단위 시험 `crates/orbivisor-api/src/vm_logs.rs`가 기억하는 쪽만 본다.
  - 잦은 확인과 업로드 조각과 화면 설정은 감사에서 뺀다: "거절된 확인". "원격 클러스터로 중계한 확인".
  - 처리기가 조용히 넘기는 요청은 처리기에 닿은 뒤에만 빠진다: 스냅샷, 클러스터 사이 옮기기, 예약 연장, 백업 데이터 블록. 시험은 VM 동작과 이동만 본다. "이미 없는 예약을 취소한다".
  - 동작과 대상은 경로에서 정한다: "이름에 다른 글자가 있다".
  - 주체는 인증된 사용자이고 인증 방식은 시도한 대로 적는다: "끝난 세션". "누구 것인지 알지만 받지 않은 자격 증명", "둘째 단계가 남은 로그인", "세션 표로 부르는 공개 백업 API".
  - 줄은 요청을 받은 노드가 이름·주소·때를 붙여 남긴다: `id`가 UUID v7인 것, `time`과 `duration_ms`의 뜻, "IPv4가 IPv6 꼴로 온다"(상한을 세는 쪽만 시험이 있다). "다른 노드가 일을 하는 요청".
  - 대신 부른 쪽은 설명의 앞뒤에 붙는다: 셋이 함께 있을 때의 차례와 `; `. "중계가 아닌 요청에 머리가 있다".
  - 상태만으로 알 수 없는 결과는 따로 적는다: "미리 보기를 알리는 다른 요청".
  - 요청이 만든 첫 Task의 id를 적는다: "Task를 여럿 만든다".
  - 설명은 처리기가 남긴 짧은 글이고 요청 본문은 적지 않는다: "거절되기 전에 남긴 글", "만들기의 처리기가 글을 남기지 않는다".
  - 비밀을 받는 칸은 설명에 넣지 않고 정한 값은 가려 적는다: "게스트의 비밀번호를 바꾼다", "원격에 로그인해 토큰을 받는다", 가린 URL이 실제 줄에 남는 것(시험은 가리는 함수만 본다).
  - 노드가 스스로 한 일은 정한 것만 남는다: "API를 끈 노드의 Task", 앵커의 시험이 보는 다섯 밖의 동작 이름, 목록 밖의 일이 남지 않는 것.
  - 다룬 폴더의 id를 적는다: `folders` 칸을 직접 보지 않고 거른 결과로만 본다. "루트에서 다룬다", 클러스터 사이 옮기기. "거절되거나 바뀐 것이 없다", "VM에 권한을 준다", 권한 주기와 빼기의 폴더.
  - 사용자를 모르는 요청은 주소마다 1분에 60줄까지 남는다: 멈출 때 적는 것은 상한 시험의 다른 주소로 본다. "노드가 스스로 남기는 줄".
  - 전송 대기열과 밀린 항목 한도를 넘어 버린 줄을 센다: 디스크가 찬 경우의 대기 수 5개와 버린 수 초기화 뒤의 추가 줄은 코드로 확인했다.
  - 요청은 감사 쓰기를 기다리지 않는다: 용량 10,000(시험은 2로 줄여 본다).
  - 노드가 스스로 한 일은 이름 붙인 동작으로 적는다: "Task가 한 일"의 `task` 칸(`volume.wiped`가 남는 것만 `crates/orbivisor-api/tests/volume_wipe.rs`가 본다).
  - 사용자가 시킨 일의 줄은 그 사용자를 채운다: "선언형 적용", 대마다의 `POST /vms` 줄이 없는 것.
- **다루지 않는 것**:
  - 가진 계약 항목은 없다. 기록하기는 모든 요청에 걸리는 공통 처리라 API·명령·설정이 따로 없다.
  - 쓰기 실패 중 거절과 재시도, 기간 보존 — `audit-policy`. 화면 설정의 저장 — `user-preferences`.
  - 파일·회전·동기화·journald와 `[audit]` 설정, `GET /audit`과 폴더로 거르기, CLI와 웹 — `audit-log`. 해시 사슬의 칸과 확인, `audit.chain-started`·`audit.chain-broken` — `audit-chain`.
  - 콘솔 열기의 기록 — `vm-console`, 업로드의 열기·끝내기·버리기와 URL 가리기 — `volume-import`, 상태 백업의 `detail` — `state-backup`, 로그인·로그아웃의 `detail` — `login-sessions`,
    OIDC 콜백의 `detail` — `oidc-sso`, `X-Orbivisor-On-Behalf-Of`를 붙이는 쪽과 `remote.console` — `remote-proxy`, `PATCH /settings`의 `detail` — `cluster-settings`.
  - 만들기 전 확인 — `vm-create-check`, 묶음의 미리 보기와 대마다의 줄 — `vm-batch`, VM 동작의 미리 보기 — `vm-power`, 스냅샷의 미리 보기 — `vm-snapshots`, 이동의 `detail` — `live-migration`,
    클러스터 사이 옮기기의 줄 — `fleet-move`·`fleet-incoming`, 데이터 블록 요청 — `backup-api`.
  - 폴더 쓰기와 옮기기의 `detail` — `folders`·`folder-members`, 권한 주기의 `detail`과 주체 찾기 — `permissions`. 데이터 지우기의 줄 — `volumes`.
  - 로그 읽기의 권한과 글 가리기 — `system-logs`, 원인 찾기 — `diagnose`, 내보내기와 사용량과 파일 복원 — `vm-export`·`usage-reports`·`file-restore`.
  - 도우미가 요청 밖에서 남기는 줄(`ai.tool` 등)의 내용 — `ai-chat`, 제안과 승인 — `ai-proposals`, `POST /mcp`의 `detail` — `ai-mcp`. 적용 단계의 `detail` — `declarative-apply`.
  - 노드가 스스로 적는 줄마다의 `detail`과 적는 때 — 그 일을 하는 capability(`user.locked` — `login-policy`, `placement.move` — `optimal-placement`, `power.*` — `dpm`·`node-standby`,
    `pdu.outlet` — `pdu`, `folder.convert` — `folder-spaces`, `volume.wiped` — `volumes`, `remote.token_rotated` — `remotes`, `cluster.takeover` — `two-node-failover`, `cluster.restore` — `cluster-restore` 등).
  - 옛 판 노드가 남긴 줄에 `outcome`·`task`·`folders`가 없는 것을 읽는 쪽이 다루는 법 — `audit-log`.
  - 설정 이력의 출처·사유·토큰 이름 — `config-history`. 프록시 뒤의 클라이언트 주소를 정하는 규칙 — `api-availability`(실제 HAProxy 뒤의 확인은 대장 `U-45`). Task를 만든 사용자 — `tasks`.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: `detail`이 길면 끝에 붙는 `on-behalf-of`가 먼저 잘린다. 지금 동작 — 세 글을 이은 뒤에 512바이트로 자르므로, 처리기의 글이 길면 중계한 쪽의 사용자가 일부나 전부 사라진다. 의심하는
    까닭 — 원격 클러스터의 `user`는 토큰의 주인뿐이라 누가 시켰는지는 이 글에만 있고, 계획 90은 양쪽 감사에 남긴다고 한다. 앵커 — `crates/orbivisor-api/src/audit.rs::layer`, `crates/orbivisor-api/src/audit.rs::truncate_fields`.
  - 결함 의심: 답하기 전에 연결이 끊긴 바꾸는 요청은 줄이 남지 않을 수 있다. 지금 동작 — 줄은 처리기가 답을 돌려준 뒤에 만들고, 도중에 버려진 요청을 적는 장치가 없다. 의심하는 까닭 —
    내려받기는 끊겨도 적도록 따로 만들었고, 설계는 미들웨어가 바꾸는 요청을 빠짐없이 적는다고 한다. 연결이 끊기면 서버 라이브러리가 처리기를 버린다는 것은 대장 `Q-156`과 같은 전제다.
    앵커 — `crates/orbivisor-api/src/audit.rs::layer`, `crates/orbivisor-api/src/vm_exports.rs::DownloadAudit`.
  - 결함 의심: 바깥 시스템이 돌려준 오류 글을 거르지 않고 감사에 싣는다. 지금 동작 — `ai.provider_error`, `ai.mcp_error`, `remote.token_rotation_failed`, `vmware-vm.rollback`, `power.wake`,
    `volume.wipe-failed`와 실패한 `apply.*`의 `detail`에 오류 글이 그대로 붙어, 그 글에 자격 증명이 들어 있으면 남는다. 의심하는 까닭 — 원격 토큰 교체에는 원격의 말에 토큰이 섞이지 않게 종류만 남기는
    함수가 있는데 원격이 거절한 응답의 길은 쓰지 않는다. 실제로 섞이는지는 확인하지 못했다. 앵커 — `crates/orbivisor-api/src/remote_tokens.rs::plain`, `crates/orbivisor-api/src/ai/turn.rs::provider_error`,
    `crates/orbivisor-api/src/declarative/apply.rs::record`.
  - 결함 의심: 이름 칸에 잘못 넣은 값을 가리는 범위가 로그인마다 다르다. 지금 동작 — 로컬 로그인은 이름의 꼴이 아니면 `<invalid>`로 적고, 영역 로그인은 대문자와 `.`·`_`까지 꼴로 보며, 원격 로그인은
    꼴을 보지 않고 256바이트까지 그대로 적는다. 의심하는 까닭 — 로컬 로그인의 주석은 비밀번호를 잘못 넣었을 수 있어 가린다고 한다. 로컬에서 꼴이 맞는 값이 남는 것은 안내서의 "한계"가 인정한다.
    앵커 — `crates/orbivisor-api/src/users.rs::login_local`, `crates/orbivisor-api/src/users.rs::login_realm`, `crates/orbivisor-api/src/remote_login.rs`.
  - 의문: 받기 URL의 경로는 가리지 않는다. 지금 동작 — 사용자 정보와 쿼리만 가려, 경로에 토큰이 든 URL이면 그 토큰이 `detail`에 남는다. 안내서도 두 곳만 가린다고 하지만 알림 대상의 URL은 경로까지
    가린다. 앵커 — `crates/orbivisor-types/src/image_catalog.rs::redact_source_url`, `crates/orbivisor-types/src/alert.rs::redact_url`.
  - 의문: 부르는 사람이 경로와 찾는 글에 적은 값은 그대로 남는다. 지금 동작 — `path`와 `target.key`는 앞 512바이트까지 실패한 요청에도 남고, 성공한 주체 찾기의 `detail`에는 찾은 글이 남아
    비밀을 거기에 잘못 적으면 그대로 적힌다. 이름 칸과 달리 안내서에 주의가 없다. 앵커 — `crates/orbivisor-api/src/audit.rs::target`, `crates/orbivisor-api/src/principals.rs::list_principals`.
  - 의문: 노드가 스스로 적는 줄도 사용자가 없어 상한에 걸린다. 지금 동작 — 한 노드의 모든 노드 줄이 한 묶음이라 1분에 60개를 넘으면 `user.locked`, `volume.wiped`, `audit.chain-broken`도 버려진 채
    `audit.suppressed`에 `unauthenticated requests`로만 세어진다. `system_entry`의 주석은 상한을 함께 받는다고 적어 의도로 보이지만, 안내서는 인증 없는 요청의 상한이라고만 한다. 앵커 —
    `crates/orbivisor-api/src/audit.rs::AuditLog`, `crates/orbivisor-api/src/audit.rs::system_entry`.
  - 의문: 경로는 있고 메서드가 없는 요청은 유효한 토큰으로 불러도 `user`가 `null`로 남고 위 상한에 세어진다. 권한표에 없는 요청을 인증 전에 거절하기 때문이다. 앵커 —
    `crates/orbivisor-api/src/authz_routes.rs::layer`.
  - 의문: 설명을 남기지 않는 쓰기 처리기가 80개쯤이고 그 가운데 22개쯤은 대상도 비어 무엇을 만들었는지 줄에 없다. 지금 동작 — `POST /users`, `/tokens`, `/realms`, `/networks`, `/volumes` 등이 그렇고
    `PUT /users/{key}`는 바꾼 칸이 남지 않는다. 같은 `id`의 설정 이력에서만 안다. 수는 처리기의 서명에 `AuditNote`가 없는 것(바꾸는 API 365개 가운데 109개)에서 미리 보기와 확인으로 보이는 경로를 뺀
    어림이다. 폴더·역할·그룹 만들기는 이름을 적는다. `Q-569`와 같은 꼴이다. 앵커 — `crates/orbivisor-api/src/audit.rs::AuditNote`, `crates/orbivisor-api/src/users.rs::update_user`.
  - 의문: 만료되거나 폐기된 토큰을 쓴 요청에 토큰의 주인이 남지 않는다. 지금 동작 — 토큰을 찾은 뒤 거절하지만 `user`는 `null`이다. 폐기된 토큰의 재사용만 `api_token.reuse_detected`가 토큰 이름을 따로
    남긴다. 앵커 — `crates/orbivisor-api/src/audit.rs::note_auth`.
  - 의문: 둘째 단계를 마치지 못한 로그인도 200에 `user`가 있어 `POST /auth/login` 줄만 보면 로그인한 것처럼 보인다. 뒤에 둘째 단계의 줄이 있는지 봐야 안다. 앵커 — `crates/orbivisor-api/src/users.rs::login`.
  - 의문: 노드 대기의 미리 보기가 `outcome` 없이 200으로 남는다. 지금 동작 — `POST /nodes/{key}/standby?dry_run=true`의 줄은 상태(진짜는 202) 말고는 진짜 대기와 같다. 다른 미리 보기는 적지 않거나
    `dry_run`을 단다. 앵커 — `crates/orbivisor-api/src/node_power.rs::standby_node`.
  - 의문: `on-behalf-of`는 아무 요청자나 댈 수 있다. 상수의 주석은 쓴 쪽이 댄 말이라고 적어 알고 둔 것으로 보이지만 안내서에는 그 주의가 없다. 앵커 — `crates/orbivisor-api/src/audit.rs::on_behalf_of`.
  - 의문: HA가 VM을 다른 노드에서 다시 켠 일, 노드 강제 차단, 재해 복구와 예약 작업의 실행, 자동 정리는 감사에 남지 않는다. Task·경보·로그에만 보인다. 안내서는 말이 없고 계량 설계의 배경 절은 감사에
    HA의 일이 없다고 적었다. `Q-754`에서 정리 대상을 바로잡았다. 정리 자체의 감사 기록은 별개다. 앵커 — `crates/orbivisor-api/src/ha.rs`, `crates/orbivisor-api/src/node_fence.rs`, `crates/orbivisor-api/src/janitor.rs`.
  - 의문: 모두 거절된 폴더로 옮기기가 200에 `detail` `null`로 남아 성공처럼 보인다. 항목마다의 결과는 답에만 있다. 앵커 — `crates/orbivisor-api/src/folders.rs::move_members`.
  - 의문: 원인 찾기가 노드 로그를 읽지 못해도 `node.logs.read` 줄의 `status`는 200이다. 직접 읽으면 503 같은 실제 상태를 적는다. 앵커 — `crates/orbivisor-api/src/diagnose.rs`.
  - 의문: 앞선 읽기 없이 `after_cursor`를 준 노드 로그 읽기는 감사에 남지 않는다(대장 `Q-1551`). 앵커 — `crates/orbivisor-api/src/node_logs.rs::get_node_logs`.
  - 이미 대장에 있는 것: 여러 절을 바꾼 설정의 설명은 마지막 것만 남는다 `Q-566`(처리기의 마지막 글만 남는 공통 규칙의 결과), 설명이 없는 설정 절 `Q-569`, `force`로 넘긴 확인이 남지 않는다 `Q-340`, 토큰의
    이름은 감사 줄에 없다 `D-31`, grant의 고아 정리가 감사에 남지 않는다, grant의 설명이 일부 종류를 id로 적는다 `Q-764`, 쓰지 않은 항목도 옮긴 것처럼 적는다 `Q-798`, 감사 로그를 닫은 뒤의 줄은 수도
    남지 않는다 `Q-850`.
