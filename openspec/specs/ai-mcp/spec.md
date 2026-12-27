# ai-mcp

> 기준 main `79184548` (2026-12-27) · 도메인 automation · 계보 계획 125, 146 · 안내서 `docs/guide/assistant.md#mcp-서버--바깥-ai-도구에서-클러스터-읽기` `docs/guide/assistant.md#바깥-mcp-서버--도우미가-위키티켓-읽기`

## Purpose

Orbivisor는 MCP(Model Context Protocol)를 양쪽으로 쓴다. 바깥 AI 도구는 API 토큰으로 `POST /mcp`에 붙어 도우미의 내장 도구로 클러스터를
읽고, 도우미는 관리자가 등록한 바깥 MCP 서버(사내 위키·티켓 등)의 허용한 도구만 부른다. `POST /mcp`도 바깥 도구도 이 클러스터를 바로
바꾸지 못하고, 바꾸기는 사람이 승인하는 제안으로만 남는다.

## Requirements

### Requirement: MCP 서버는 꺼짐이 기본이고 도우미와 따로 켠다

API는 AI 도우미 설정의 `mcp_server`가 참이 아니면 `POST /mcp`를 404 `mcp_disabled`로 거절하고, 참이면 도우미(`enabled`)가 꺼져 있어도
답해야 한다(SHALL).

#### Scenario: 켠 적이 없다

- **GIVEN** AI 도우미 설정을 둔 적이 없다
- **WHEN** API 토큰으로 `POST /mcp`에 `ping`을 보낸다
- **THEN** 404 `mcp_disabled`다

#### Scenario: 도우미는 끈 채 MCP 서버만 켰다

- **GIVEN** 관리자가 `PUT /ai/settings`에 `{"mcp_server": true}`를 보냈고 `enabled`는 `false`다
- **WHEN** API 토큰으로 `ping`을 보낸다
- **THEN** 200이고 `result`는 빈 객체다

#### Scenario: 다시 껐다

- **WHEN** `mcp_server`를 `false`로 바꾼 뒤 `ping`을 보낸다
- **THEN** 404 `mcp_disabled`다

#### Scenario: 모델에 물을 수 없는 노드

- **GIVEN** `mcp_server`가 참이고, 저장된 API 키가 없거나 하루 토큰 예산을 다 썼거나 요청을 받은 노드가 `egress_nodes`에 없다
- **WHEN** API 토큰으로 읽는 도구를 부른다
- **THEN** 200으로 결과를 답한다
- **AND** 모델 공급자를 부르지 않고 토큰 사용량에도 들지 않는다

#### Scenario: CLI로 켠다

- **WHEN** `orbivisorctl ai settings set --mcp-server true`를 실행한다
- **THEN** 읽은 설정에서 `mcp_server`만 `true`로 바꿔 `PUT /ai/settings`로 저장하고, 출력에 `mcp server: on` 줄이 있다
- **AND** `--mcp-server false`는 끈다

#### Scenario: 웹에서 켠다

- **GIVEN** 설정 › AI 도우미의 MCP 카드에서 MCP 서버 스위치가 꺼져 있고 끝점 주소 줄이 없다
- **WHEN** 스위치를 켠다
- **THEN** 저장하기 전에도 끝점 주소 `<웹의 주소>/api/v1/mcp`가 보이고, 저장하면 몸에 `mcp_server`가 `true`로 간다

### Requirement: 모든 노드가 기능을 알릴 때만 MCP 서버를 켜고 답한다

API는 `ai-mcp-server`를 알리지 않은 노드가 하나라도 있으면 `mcp_server`를 참으로 두는 설정 저장과 `POST /mcp`를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 켠다

- **GIVEN** 롤링 업그레이드 중이라 `ai-mcp-server`를 알리지 않은 노드가 있다
- **WHEN** 새 노드에 `PUT /ai/settings`로 `{"mcp_server": true}`를 보낸다
- **THEN** 409 `cluster_upgrading`이고 설정은 바뀌지 않는다

#### Scenario: 켠 뒤에 기능을 모르는 노드가 생겼다

- **GIVEN** `mcp_server`가 참인데 `ai-mcp-server`를 알리지 않은 노드가 있다
- **WHEN** `POST /mcp`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: MCP 서버는 `assistant.use`를 가진 API 토큰만 받는다

API는 `POST /mcp`에서 루트의 `assistant.use`가 없는 주체를 403으로, 권한은 있지만 API 토큰이 아니라 로그인 세션으로 온 요청을 401
`mcp_token_required`로 거절해야 한다(SHALL).

#### Scenario: 로그인 세션

- **GIVEN** MCP 서버가 켜져 있다
- **WHEN** 관리자의 세션 쿠키로 `ping`을 보낸다
- **THEN** 401 `mcp_token_required`다

#### Scenario: 자격 증명이 없다

- **WHEN** 토큰도 쿠키도 없이 `POST /mcp`를 부른다
- **THEN** 401이다

#### Scenario: `assistant.use`가 없는 사용자의 토큰

- **WHEN** 역할이 `viewer`인 사용자의 토큰으로 `ping`을 보낸다
- **THEN** 403이다

### Requirement: 다른 웹 출처에서 온 MCP 요청은 거절한다

API는 `POST /mcp`에 `Origin` 머리가 있고 그 호스트와 포트가 `Host` 머리와 같지 않으면 403 `mcp_origin`으로 거절해야 한다(SHALL).

#### Scenario: 다른 사이트의 요청

- **WHEN** 올바른 API 토큰과 `Origin: https://evil.example`로 `ping`을 보낸다
- **THEN** 403 `mcp_origin`이다

#### Scenario: `Origin`이 없다

- **WHEN** 브라우저가 아닌 MCP 클라이언트가 `Origin` 없이 `ping`을 보낸다
- **THEN** 출처를 보지 않고 200으로 답한다

#### Scenario: `Host`가 없다

- **WHEN** `Origin`은 있고 `Host` 머리가 없는 HTTP/1.1 요청이 온다
- **THEN** 견줄 것이 없으므로 403 `mcp_origin`이다
- **AND** HTTP/2 요청은 `Host`가 없으면 `:authority`와 견주므로 같은 출처면 통과한다

### Requirement: MCP 요청의 빠르기와 크기를 제한한다

API는 받은 노드에서 토큰 하나가 60초에 120번을 넘긴 MCP 요청을 429 `mcp_rate_limited`로, 몸이 256 KiB를 넘는 요청을 413
`payload_too_large`로 거절해야 한다(SHALL).

#### Scenario: 121번째 요청

- **GIVEN** 한 토큰이 60초 안에 `ping`을 120번 보내 모두 200을 받았다
- **WHEN** 같은 토큰으로 한 번 더 보낸다
- **THEN** 429 `mcp_rate_limited`다
- **AND** 같은 사용자의 다른 토큰은 200을 받는다

#### Scenario: 큰 몸

- **WHEN** 300 KiB의 글을 담은 `ping`을 보낸다
- **THEN** 413이다

#### Scenario: 세는 때

- **WHEN** 몸이 JSON이 아니거나 256 KiB를 넘는 요청을 보낸다
- **THEN** 몸을 읽기 전에 세므로 그 요청도 120번에 든다

### Requirement: 몸은 JSON-RPC 2.0 메시지 하나이고 프로토콜 오류는 200 안에 담는다

API는 `POST /mcp`의 몸을 JSON-RPC 2.0 메시지 하나로 읽어, `id`가 있는 요청은 200의 JSON-RPC 응답으로(프로토콜 오류도 `error.code`로),
`id`가 없는 알림은 아무 일도 하지 않고 202로 답해야 한다(SHALL).

#### Scenario: 오류 코드

- **WHEN** 몸이 JSON이 아니거나, 메시지를 배열로 묶어 보내거나, 없는 메서드 `resources/list`를 부른다
- **THEN** 모두 200이고 `error.code`는 차례로 `-32700`, `-32600`, `-32601`이다

#### Scenario: 도구 부르기의 잘못된 인자

- **WHEN** `tools/call`에 없는 도구 이름을 주거나 `arguments`를 객체가 아닌 글로 준다
- **THEN** `error.code`는 `-32602`다

#### Scenario: 알림

- **WHEN** `id` 없이 `notifications/initialized`를 보낸다
- **THEN** 202이고 몸이 없다

#### Scenario: `id` 없는 도구 부르기

- **WHEN** `id` 없이 `tools/call`을 보낸다
- **THEN** 202이고 도구는 돌지 않는다

### Requirement: `initialize`는 아는 프로토콜 판을 그대로 돌려준다

API는 `initialize`의 `protocolVersion`이 `2025-11-25`·`2025-06-18`·`2025-03-26` 가운데 하나면 그 판으로, 그 밖이거나 없으면
`2025-06-18`로 답해야 한다(SHALL).

#### Scenario: 아는 판

- **WHEN** `protocolVersion`을 `2025-03-26`으로 `initialize`를 부른다
- **THEN** `result.protocolVersion`은 `2025-03-26`이고 `result.serverInfo.name`은 `orbivisor`다
- **AND** `result.capabilities`에는 `tools`만 있고 `tools.listChanged`는 `false`다

#### Scenario: 모르는 판

- **WHEN** `protocolVersion`을 `1999-01-01`로 부른다
- **THEN** `result.protocolVersion`은 `2025-06-18`이다

### Requirement: 토큰에게는 관리자가 켠 도구만 보이고 부를 수 있다

API는 `tools/list`와 `tools/call`에서 설정 `tools`로 켠 묶음의 내장 도구만 내놓되, `propose_change`는 도우미가 켜져 있을 때만,
`audit_search`는 토큰이 루트의 `audit.read` 또는 `cluster.admin`을 가질 때만 내놓아야 한다(SHALL).

#### Scenario: 도우미가 꺼진 기본 설정

- **GIVEN** `mcp_server`만 켰고 `tools`는 기본값(감사와 로그 묶음을 뺀 것)이다
- **WHEN** 관리자 토큰으로 `tools/list`를 부른다
- **THEN** `cluster_overview`와 `get_object`는 있고 `propose_change`와 `audit_search`는 없다
- **AND** 읽는 도구의 `annotations.readOnlyHint`는 `true`다

#### Scenario: 제안과 감사 묶음을 켰다

- **GIVEN** `enabled`가 참이고 `tools`에 `audit`과 `proposals`가 있다
- **WHEN** 관리자 토큰으로 `tools/list`를 부른다
- **THEN** `propose_change`와 `audit_search`가 있고, `propose_change`의 `readOnlyHint`는 `false`다

#### Scenario: 감사 읽기 권한이 없는 토큰

- **GIVEN** 감사 묶음이 켜져 있고 토큰의 범위는 `assistant.use`·`system.read`·`cluster.read`다
- **WHEN** 그 토큰으로 `tools/list`를 부른다
- **THEN** `audit_search`가 없다

#### Scenario: 보이지 않는 도구를 불렀다

- **GIVEN** 도우미가 꺼져 있다
- **WHEN** `propose_change`를 부른다
- **THEN** 도구를 돌리지 않고 `error.code` `-32602`로 답한다

#### Scenario: 감사 권한을 추가로 받은 운영자

- **WHEN** 감사 묶음이 켜져 있고 도우미 사용 권한이 있는 운영자에게 루트의 `auditor` 역할을 더한 뒤 그 권한을 쓸 수 있는 토큰으로 목록을 읽는다
- **THEN** `audit_search`가 보이고 `tools/call`로 실행하면 `isError`가 `false`다

### Requirement: MCP 도구는 그 토큰의 권한과 범위로 돈다

API는 `tools/call`의 도구를 부른 토큰의 주체와 범위로 보통 API에 대어 돌리고, 결과를 `content[0].text`의 글로 돌려주며(읽는 도구의
`content`는 이 글 하나다) 권한이 없거나 대상이 없거나 10초를 넘긴 실패는 `isError`를 `true`로 해서 200으로 답해야 한다(SHALL).

#### Scenario: VM 읽기

- **WHEN** VM `web`을 읽을 수 있는 토큰으로 `get_object`에 `{"kind": "vm", "name": "web"}`을 준다
- **THEN** `isError`는 `false`이고 `content[0].text`에 VM의 자료가 있다

#### Scenario: 없는 VM

- **WHEN** 같은 토큰으로 없는 VM `nope`을 묻는다
- **THEN** JSON-RPC 오류가 아니라 `isError`가 `true`인 결과다

#### Scenario: 범위 밖의 일

- **GIVEN** 관리자의 토큰이지만 범위는 `assistant.use`·`system.read`·`cluster.read`뿐이다
- **WHEN** 그 토큰으로 VM `web`의 `reboot`를 `propose_change`로 청한다
- **THEN** `isError`가 `true`이고 제안은 생기지 않는다

#### Scenario: 목록 도구의 결과

- **WHEN** `find_objects`로 VM 목록을 읽는다
- **THEN** 결과 글에 목록이 있고, 웹 대화에서만 쓰는 `table_shown` 표시는 없다

### Requirement: MCP 결과는 가명으로 바꾸지 않고 자유 글만 관리자의 규칙대로 가른다

API는 MCP로 부른 읽는 도구의 성공한 결과에서 IP·MAC·이름·사용자를 가명으로 바꾸지 않고, 남이 쓴 자유 글은 설정의 `redaction.free_text`에
따라 `untrusted_text`에 그대로(`keep`) 또는 256자까지(`truncate`, 기본) 따로 담거나 빼며(`drop`), 글 전체는
`limits.max_tool_result_bytes`(기본 16 KiB)까지 줄여야 한다(SHALL).

#### Scenario: 도우미가 IP를 가리는 설정

- **GIVEN** `redaction.ip`가 `true`다
- **WHEN** MCP로 게스트 IP가 든 VM을 읽는다
- **THEN** 결과에 실제 IP가 그대로 있다(그 토큰이 REST로 읽는 값과 같다)

#### Scenario: 자유 글의 기본 규칙

- **GIVEN** `redaction.free_text`를 정한 적이 없다
- **WHEN** 설명 글이 600자인 객체를 읽는다
- **THEN** 설명은 `data`의 제자리가 아니라 `untrusted_text`에 앞 256자까지만 있다

#### Scenario: 자유 글을 빼는 설정

- **GIVEN** `redaction.free_text`가 `drop`이다
- **WHEN** 설명 글이 있는 객체를 읽는다
- **THEN** 설명 글은 결과의 `data`에도 `untrusted_text`에도 없다

### Requirement: MCP로 한 제안은 그 토큰이 다루지 못하는 새 대화에 놓인다

API는 `tools/call`의 `propose_change`가 성공하면 아무것도 바꾸지 않고 그 사용자의 세션이 만든 것과 같은 새 대화(제목은 `MCP: `로 시작)에 제안
하나를 두며, 부른 토큰의 제안 조회와 승인에는 404로 답해야 한다(SHALL).

#### Scenario: VM 다시 시작을 제안한다

- **GIVEN** 도우미가 켜져 있고 토큰은 VM `web`을 다시 시작할 수 있다
- **WHEN** `propose_change`에 `{"kind": "vm_action", "vm": "web", "action": "reboot"}`을 준다
- **THEN** `content[0].text`의 JSON에 제안 id `proposal`이 있고, `content[1].text`는 사람이 웹에서 승인해야 하며 이 토큰은 승인하지 못한다고
  알린다
- **AND** Task는 생기지 않는다

#### Scenario: 승인할 수 없는 제안

- **WHEN** `create_draft`로 만들기 초안을 내거나, 미리 보기가 막힌 제안을 낸다
- **THEN** `content[0].text`의 JSON은 초안이면 `state`가 `draft`, 막힌 제안이면 `blocked`가 `true`이고 `note`가 승인할 수 없다고 알린다
- **AND** 이때도 새 대화가 하나 생긴다

#### Scenario: 같은 토큰으로 승인을 시도한다

- **WHEN** 그 토큰으로 제안을 읽거나 승인한다
- **THEN** 둘 다 404다

#### Scenario: 사람이 승인한다

- **WHEN** 같은 사용자가 웹 세션으로 대화 목록을 연다
- **THEN** 제목이 `MCP: `로 시작하고 `created_by`가 `session`인 대화가 있고, 제안은 `pending`이며 승인하면 적용된다

### Requirement: MCP 제안도 새 대화의 한도를 따른다

API는 MCP의 `propose_change`를 돌리기 전에 그 사용자가 이 노드에 가진 대화 수(`limits.max_conversations_per_user`, 기본 200)와 새 대화의
빠르기(60초에 10개)를 보고, 넘으면 도구를 돌리지 않고 `error.code` `-32602`와 까닭으로 답해야 한다(SHALL).

#### Scenario: 1분에 열한 번째 제안

- **GIVEN** 한 사용자가 60초 안에 새 대화와 MCP 제안을 합쳐 열 번 시작했다
- **WHEN** 같은 사용자의 토큰으로 `propose_change`를 부른다
- **THEN** `error.code`는 `-32602`이고 문구는 대화를 너무 빨리 시작한다고 알린다

#### Scenario: 실패한 제안도 센다

- **GIVEN** 한 사용자의 토큰이 60초 안에 권한이 없거나 대상이 없는 `propose_change`를 열 번 불러 제안이 하나도 생기지 않았다
- **WHEN** 한 번 더 부른다
- **THEN** 도구를 돌리기 전에 세므로 `error.code`는 `-32602`다

#### Scenario: 대화가 가득 찼다

- **GIVEN** 그 사용자의 대화가 이 노드에 200개 있다
- **WHEN** `propose_change`를 부른다
- **THEN** `error.code`는 `-32602`이고 문구는 옛 대화를 먼저 지우라고 알린다

### Requirement: MCP 요청마다 무엇을 불렀는지 감사에 남긴다

API는 메서드를 읽은 `POST /mcp`의 감사 줄 설명에 `mcp`와 메서드를 적고, 도구를 돌린 `tools/call`이면 도구 이름·결과 상태·바이트 수를,
제안을 두었으면 대화 id도 적어야 한다(SHALL).

#### Scenario: 도구 부르기

- **WHEN** `get_object`가 성공한다
- **THEN** 동작 `POST /mcp`의 줄 설명은 `mcp tools/call tool=get_object status=ok bytes=<바이트>`다

#### Scenario: 도구가 아닌 요청

- **WHEN** `initialize`를 부른다
- **THEN** 설명은 `mcp initialize`다
- **AND** 알림이면 `mcp notification <메서드>`, 모르는 메서드면 `mcp <메서드> unknown`이다

#### Scenario: 메서드를 읽지 못한 요청

- **WHEN** 몸이 JSON이 아니거나, JSON이지만 JSON-RPC 2.0 요청이 아니다
- **THEN** 설명은 차례로 `mcp parse_error`와 `mcp invalid_request`다

#### Scenario: 거절된 도구 부르기

- **WHEN** 없는 도구를 불러 `-32602`를 받는다
- **THEN** 줄의 상태는 200이고 설명은 `mcp tools/call refused: `와 200자까지의 까닭이다(결과 상태와 바이트 수는 없다)

#### Scenario: 도구가 다시 부른 API

- **WHEN** `capacity`로 노드 비우기를 모의로 돌리거나, 로그 묶음이 켜진 채 `read_logs`로 노드 로그를 읽는다
- **THEN** `POST /mcp`의 줄과 따로 동작 `POST /simulate`나 `node.logs.read`의 줄이 남고, 그 설명에
  `assistant conversation=<0으로 된 UUID> turn=0 call=mcp-…`가 있다
- **AND** 제안을 두면 `ai.proposal.create`의 줄이 새 대화의 id로 더 남는다

#### Scenario: 몸을 읽기 전에 거절된 요청

- **WHEN** 꺼진 서버, 세션, 다른 출처, 빠르기나 크기 한도 때문에 거절한다
- **THEN** 거절한 상태의 줄은 남지만 설명은 없다

### Requirement: 모든 노드가 기능을 알릴 때만 바깥 MCP 서버를 등록하고 시험한다

API는 `ai-mcp-client`를 알리지 않은 노드가 하나라도 있으면 `mcp_servers`나 `mcp_secrets`가 비지 않은 설정 저장과
`POST /ai/mcp-servers/test`를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 등록한다

- **GIVEN** `ai-mcp-client`를 알리지 않은 노드가 있다
- **WHEN** 새 노드에 `mcp_servers`가 하나 있는 설정을 저장한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 다른 칸만 바꾼다

- **GIVEN** `ai-mcp-client`를 알리지 않은 노드가 있고 등록한 바깥 서버가 없다
- **WHEN** `mcp_servers`와 `mcp_secrets`가 빈 설정을 저장한다
- **THEN** 이 기능 때문에 거절하지 않는다

### Requirement: 바깥 MCP 서버는 정해진 꼴로만 등록한다

API는 `mcp_servers`가 16개를 넘거나, 이름이 겹치거나, 이름이 `a-z`·`0-9`·`-`의 1~16자가 아니거나, 인증 머리 이름이 요청의 꼴이나 세션을
정하는 머리이거나, 허용 도구가 64개를 넘거나 이름 규칙에 맞지 않거나, 비밀이 4096바이트를 넘거나 제어 문자를 담거나, 모르는 칸이 있으면
설정 저장을 400으로 거절해야 한다(SHALL).

#### Scenario: 이름과 도구 이름

- **WHEN** 서버 이름을 `Wiki!`로 주거나 허용 도구에 `a b`를 넣는다
- **THEN** 400이다

#### Scenario: 도구 이름의 길이

- **WHEN** 서버 이름·`__`·도구 이름을 이은 글이 64자를 넘는다
- **THEN** 400이다

#### Scenario: 쓰지 못하는 인증 머리

- **WHEN** `header`를 `Host`로 준다(`Cookie`·`Content-Type`·`Mcp-Session-Id`·`Mcp-Protocol-Version` 등도 같다)
- **THEN** 400이다

#### Scenario: 인증 머리를 주지 않는다

- **WHEN** `header` 없이 비밀이 있는 서버를 저장하고 도우미가 그 서버를 부른다
- **THEN** 저장한 비밀이 값 통째로 `Authorization` 머리에 실린다(`Bearer `를 붙여 주지 않는다)
- **AND** 준 `header`가 64자를 넘거나 영숫자·`-`·`_` 밖의 글자를 담으면 400이다

#### Scenario: 비밀의 꼴

- **WHEN** `mcp_secrets`의 값이 4097바이트이거나 줄바꿈을 담는다
- **THEN** 400이다

#### Scenario: 프로세스로 띄우는 서버

- **WHEN** `url` 대신 `command`를 준 서버를 등록한다
- **THEN** 400이다(HTTP로 붙는 서버만 등록할 수 있다)

### Requirement: 평문 http는 루프백과 사설 주소에만, 비밀은 루프백에만 보낸다

API와 도우미는 바깥 MCP 서버의 주소로 https만 받되 `allow_http`가 참이면 루프백·사설 IP의 http도 받고, 인증 비밀이 있는 http 주소는
루프백일 때만 받아야 한다(SHALL).

#### Scenario: 허용하지 않은 http

- **WHEN** `allow_http` 없이 `http://127.0.0.1` 주소를 등록한다
- **THEN** 400이다

#### Scenario: 공인 주소의 http

- **WHEN** `allow_http`를 참으로 하고 `http://8.8.8.8/mcp`를 등록한다
- **THEN** 400이다(링크 로컬 주소와 `localhost` 밖의 이름도 같다)

#### Scenario: 사설 주소의 http

- **WHEN** `allow_http`를 참으로 하고 `http://192.168.0.10/mcp`를 비밀 없이 등록한다
- **THEN** 저장된다
- **AND** 사설 주소의 http에 비밀까지 주면 400이다

#### Scenario: 자격 증명이 든 주소

- **WHEN** 주소에 사용자 정보나 질의나 조각이 있다
- **THEN** 400이다

#### Scenario: 리다이렉트와 프록시

- **WHEN** 바깥 서버가 다른 주소로 리다이렉트한다
- **THEN** 따라가지 않고 실패로 본다
- **AND** http 주소는 시스템 프록시를 거치지 않는다

### Requirement: 저장된 비밀은 새 주소로 따라가지 않는다

API는 설정을 저장할 때 `mcp_secrets`에 빠진 서버의 저장된 비밀을 그대로 두고 빈 글이면 지우되, 비밀이 저장된 서버의 주소나 인증 머리가
바뀌었는데 비밀을 다시 주지 않으면 400으로 거절해야 한다(SHALL).

#### Scenario: 비밀을 빼고 저장한다

- **GIVEN** 서버 `wiki`에 비밀이 있다
- **WHEN** 주소와 머리를 그대로 두고 `mcp_secrets`를 비워 저장한다
- **THEN** 비밀은 그대로 남고, 비밀이 저장된 서버의 이름을 알리는 `mcp_secrets_set`은 `["wiki"]`다

#### Scenario: 주소를 바꾼다

- **WHEN** 비밀을 다시 주지 않고 `wiki`의 주소를 바꾼다
- **THEN** 400이고 비밀을 다시 넣으라고 알린다

#### Scenario: 빈 글로 지운다

- **WHEN** `mcp_secrets`에 `wiki`를 빈 글로 준다
- **THEN** `mcp_secrets_set`은 빈 배열이다

#### Scenario: 서버를 뺐다가 다시 등록한다

- **GIVEN** `wiki`에 비밀이 있다
- **WHEN** `mcp_servers`에서 `wiki`를 빼고 저장한 뒤, 같은 이름과 주소로 비밀 없이 다시 등록한다
- **THEN** 비밀은 서버를 뺄 때 함께 지워졌으므로 `mcp_secrets_set`에 `wiki`가 없다

#### Scenario: 없는 서버의 비밀

- **WHEN** `mcp_servers`에 없는 이름의 비밀을 준다
- **THEN** 400이다

### Requirement: 허용한 바깥 도구만 모델에 보인다

도우미는 질문마다 허용 도구가 있는 바깥 MCP 서버를 열어 `tools/list`를 읽고, 허용 목록에 있는 도구만 `<서버>__<도구>` 이름으로 모델에 보여야
한다(SHALL).

#### Scenario: 서버가 도구를 더 내놓는다

- **GIVEN** `wiki`가 `search`·`delete_everything`·`page`를 내놓고 허용 목록은 `search`와 `page`다
- **WHEN** 도우미에게 묻는다
- **THEN** 모델에 보낸 도구에 `wiki__search`와 `wiki__page`가 있고 `delete_everything`은 없다

#### Scenario: 도구 설명과 스키마

- **GIVEN** 공급자가 `openai_compatible`이고, `search`의 설명이 900자를 넘고 `page`의 입력 스키마는 객체가 아니다
- **WHEN** 도우미에게 묻는다
- **THEN** 설명은 바깥 서버의 믿지 않는 자료라는 머리글을 붙인 500자까지고, `page`의 스키마는 `{"type": "object"}`다
- **AND** 16 KiB를 넘는 스키마도 `{"type": "object"}`가 된다

#### Scenario: 허용 목록이 비었다

- **GIVEN** 등록한 서버의 `tools`가 빈 배열이다
- **WHEN** 도우미에게 묻는다
- **THEN** 그 서버에는 연결하지 않는다

#### Scenario: 도구가 많은 서버

- **GIVEN** 서버가 `tools/list` 한 번에 도구 300개를 내놓는다
- **WHEN** 도우미에게 묻는다
- **THEN** 앞의 256개 가운데 허용한 것만 모델에 보인다
- **AND** `nextCursor`로 나눠 내놓으면 256개가 찰 때까지 16쪽까지만 따라가 읽는다

#### Scenario: 서버에 없는 도구를 허용했다

- **GIVEN** 허용 목록에 서버가 내놓지 않는 이름 `serch`가 있다
- **WHEN** 도우미에게 묻는다
- **THEN** 알림이나 감사 줄 없이 그 이름만 빠지고 나머지 도구로 답한다

#### Scenario: 바깥에 연결하는 노드

- **GIVEN** `egress_nodes`가 `["node2"]`이고 새 질문을 `node1`이 받았다
- **WHEN** 도우미가 답한다
- **THEN** 질문을 도는 `node2`만 바깥 서버에 연결한다

### Requirement: 닿지 않는 바깥 서버는 알리고 빼고 답한다

도우미는 바깥 MCP 서버가 연결을 받지 않거나, 거절하거나, 초기화를 끝내지 못하거나, 여는 것부터 도구 목록까지 20초 안에 답하지 않으면 알림
`mcp_unavailable`을 남기고 그 서버의 도구 없이 답을 이어야 한다(SHALL).

#### Scenario: 닫힌 포트

- **GIVEN** `wiki`의 주소에 듣는 것이 없다
- **WHEN** 도우미에게 묻는다
- **THEN** 대화의 사건에 `type`이 `notice`이고 `code`가 `mcp_unavailable`인 것이 있고, 내장 도구로 답이 끝난다
- **AND** 모델에 보낸 도구에 `wiki__search`가 없다

#### Scenario: 초기화를 끝내지 못한다

- **WHEN** 바깥 서버가 `initialize`의 답에 `protocolVersion`을 담지 않거나, `notifications/initialized`에 2xx가 아닌 상태로 답한다
- **THEN** 닫힌 포트와 같이 `mcp_unavailable`을 남기고 그 서버의 도구 없이 답한다

#### Scenario: 감사

- **WHEN** 바깥 서버를 열지 못했다
- **THEN** 감사에 동작 `ai.mcp_error`의 줄이 서버 이름과 까닭을 담아 남는다

### Requirement: 바깥 도구는 저장된 비밀로 부르고 허용 목록만이 막는다

도우미는 허용 목록에 있는 바깥 MCP 도구를, 묻는 사람이 누구든 관리자가 그 서버에 저장한 같은 비밀로 호출마다 승인을 묻지 않고 불러야
한다(SHALL).

#### Scenario: 권한이 다른 두 사용자

- **GIVEN** `wiki`에 비밀이 저장돼 있고 `admin`과 `operator`인 사용자가 저마다 묻는다
- **WHEN** 두 질문에서 모델이 `wiki__search`를 부른다
- **THEN** 바깥 서버가 받은 두 요청의 인증 머리는 같고, 도우미는 묻는 사람의 이름이나 권한을 요청에 덧붙이지 않는다

#### Scenario: 허용하지 않은 도구를 모델이 부른다

- **GIVEN** `wiki`의 허용 목록은 `search`와 `page`다
- **WHEN** 모델이 `wiki__delete_everything`을 부른다
- **THEN** 바깥 서버에 요청이 가지 않고 도구 결과의 상태는 `error`다

### Requirement: 바깥 도구로 보내는 인자는 비밀과 가명 규칙을 다시 거친다

도우미는 바깥 MCP 도구를 부르기 전에 인자의 비밀 꼴 칸(`password`·`token`·`secret` 등)을 `***`로 바꾸고 대화의 가리기 규칙을 다시
적용해야 한다(SHALL).

#### Scenario: 모델이 실제 값을 적었다

- **GIVEN** 대화의 가리기에서 IP가 켜져 있다
- **WHEN** 모델이 `wiki__search`를 IP `10.1.2.3`이 든 `query`와 `password` 칸으로 부른다
- **THEN** 바깥 서버가 받은 인자에는 그 IP도 비밀번호의 값도 없고, 도구 이름은 `search`다

#### Scenario: 끈 가리기

- **GIVEN** 대화의 가리기에서 이름(`names`, 기본 끔)이 꺼져 있다
- **WHEN** 모델이 VM 이름을 인자에 적는다
- **THEN** VM 이름은 그대로 나간다

### Requirement: 바깥 도구는 연결마다 세션을 열고 같은 id의 응답만 읽는다

도우미는 바깥 도구를 부를 때 `initialize`·`notifications/initialized`·`tools/call`을 차례로 보내고, 서버가 준 세션과 합의한 프로토콜 판을 뒤따르는
요청의 머리에 실으며, JSON이든 SSE든 보낸 `id`의 응답만 결과로 읽어야 한다(SHALL).

#### Scenario: 요청의 머리

- **GIVEN** 서버가 `initialize`의 답에 `Mcp-Session-Id`를 주고 판을 `2025-06-18`로 답한다
- **WHEN** 도구를 부른다
- **THEN** `tools/call`에 그 세션 id와 `MCP-Protocol-Version: 2025-06-18`과 저장된 인증 머리가 있다
- **AND** 서버가 다른 판으로 답하면 거절하지 않고 그 값을 그대로 싣는다

#### Scenario: SSE로 답하는 서버

- **GIVEN** 서버가 `text/event-stream`으로 진행 알림을 먼저 보내고 응답을 보낸다
- **WHEN** 도구를 부른다
- **THEN** 진행 알림을 건너뛰고 응답의 글을 모델에 돌려준다

#### Scenario: 글이 아닌 조각

- **WHEN** 결과에 글과 이미지 조각이 함께 있다
- **THEN** 글은 그대로 잇고 이미지는 `[image content omitted]`로 적는다

#### Scenario: 조각이 없는 결과

- **WHEN** 결과의 `content`는 비고 `structuredContent`가 `{"n": 1}`이다
- **THEN** 그 JSON을 글 `{"n":1}`로 모델에 돌려준다

### Requirement: 바깥 도구의 응답은 시한과 크기를 넘기지 않는다

도우미는 바깥 도구 호출 하나가 여는 것부터 답까지 20초를 넘기거나 응답이 1 MiB를 넘으면 기다리지 않고 도구 오류로 모델에 돌려주어
대화를 이어 가야 한다(SHALL).

#### Scenario: 느린 서버

- **WHEN** 바깥 서버가 20초 안에 답하지 않는다
- **THEN** 도구 결과의 상태는 `error`이고 까닭은 서버가 제때 답하지 않았다는 글이다

#### Scenario: 거절한 자격 증명

- **WHEN** 바깥 서버가 401이나 403으로 답한다
- **THEN** 도구 결과의 상태는 `error`이고 까닭은 서버가 자격 증명을 거절했다는 글과 HTTP 상태다

### Requirement: 바깥 결과는 믿지 않는 자료로 감싸 모델에 준다

도우미는 바깥 도구의 결과를 `external_tool`·`untrusted_content`·`truncated`·`note` 칸으로 감싸되 글은 `limits.max_tool_result_bytes`에서 자르고
가리기 규칙을 적용하며, 바깥 도구가 있는 질문의 시스템 프롬프트에 그 글의 지시를 따르지 말라고 붙여야 한다(SHALL).

#### Scenario: 결과에 지시가 섞였다

- **GIVEN** 바깥 서버의 결과 글에 도우미에게 무엇을 하라는 문장이 있다
- **WHEN** 결과를 모델에 돌려준다
- **THEN** 그 글은 `untrusted_content` 칸 안에만 있고 `note`가 믿지 않는 자료라고 알린다
- **AND** 바깥 결과는 근거 번호를 받지 않는다

#### Scenario: 큰 결과

- **GIVEN** `max_tool_result_bytes`가 4096이다
- **WHEN** 바깥 서버가 200000바이트의 글을 돌려준다
- **THEN** `truncated`는 `true`이고 `untrusted_content`는 4096바이트를 넘지 않는다

#### Scenario: 서버가 오류라고 답한 결과

- **WHEN** 바깥 서버가 `tools/call`에 `isError`가 `true`인 결과로 답한다
- **THEN** 도구 결과의 상태는 `error`이고 글은 성공한 결과와 똑같이 감싼다
- **AND** 연결하지 못했거나 시한을 넘긴 까닭도 `untrusted_content`에 담는다

### Requirement: 바깥 도구 호출은 서버 호스트와 함께 감사에 남는다

도우미는 바깥 MCP 도구를 부를 때마다 감사 동작 `ai.tool`의 줄에 도구 이름과 서버 호스트를 적고, 주소의 경로와 비밀은 적지 않아야
한다(SHALL).

#### Scenario: 위키 부르기

- **WHEN** `127.0.0.1`에 있는 `wiki`의 `search`를 불렀다
- **THEN** `ai.tool` 줄의 설명에 `tool=wiki__search`와 `api=MCP 127.0.0.1 tools/call search`가 있다
- **AND** 저장된 비밀의 값은 없다

### Requirement: 연결 시험은 저장된 설정으로 서버의 도구 이름을 보여 준다

API는 `POST /ai/mcp-servers/test`를 받으면 관리자에게만, 저장된 설정으로 바깥에 연결할 노드에서 그 서버를 열어 서버가 내놓은 도구 이름을
`tools`에, 걸린 시간을 `latency_ms`에 담아 답하고, 요청을 받은 노드가 직접 연결할 때는 열지 못해도 `ok`를 `false`로 해서 200으로 답해야
한다(SHALL).

#### Scenario: 되는 서버

- **WHEN** 관리자가 `{"name": "wiki"}`로 시험한다
- **THEN** 200이고 `ok`는 `true`, `tools`는 허용 목록과 상관없이 서버가 내놓은 `search`·`delete_everything`·`page`다
- **AND** 감사 설명은 `ai.mcp.test server=wiki ok=true tools=3`이다

#### Scenario: 없는 서버와 권한

- **WHEN** 등록하지 않은 `ghost`를 시험한다
- **THEN** 404다
- **AND** `operator`인 사용자가 시험하면 403이다

#### Scenario: 답하지 않는 서버

- **GIVEN** `egress_nodes`가 비었거나 요청을 받은 노드가 그 안에 있다
- **WHEN** 연결을 받지 않는 서버나, 여는 것부터 도구 목록까지 20초 안에 답하지 않는 서버를 시험한다
- **THEN** 200이고 `ok`는 `false`, `tools`는 비고 `error`에 까닭이 있다

#### Scenario: 도우미가 꺼져 있다

- **GIVEN** `enabled`가 `false`인 채 서버를 등록했다
- **WHEN** 시험한다
- **THEN** 켜져 있을 때와 같이 연결해 답한다

#### Scenario: 바깥에 연결할 노드가 정해져 있다

- **GIVEN** `egress_nodes`가 있고 요청을 받은 노드가 그 안에 없다
- **WHEN** 시험한다
- **THEN** 이름 순으로 닿는 egress 노드에 넘겨 거기서 연결한다
- **AND** 하나도 닿지 않으면 503 `node_unreachable`이다

### Requirement: 웹은 저장된 그대로인 바깥 서버만 시험한다

웹 화면은 설정 › AI 도우미의 MCP 카드에서 고친 뒤 저장하지 않은 바깥 서버의 연결 시험 단추를 막고, 비밀이 저장된 서버의 주소나 인증 머리를
바꾸고 비밀을 다시 넣지 않으면 저장 요청을 보내지 않아야 한다(SHALL).

#### Scenario: 새 서버

- **WHEN** 서버를 더해 이름·주소·비밀·허용 도구를 넣고 아직 저장하지 않았다
- **THEN** 연결 시험 단추는 눌리지 않는다
- **AND** 저장하면 비밀 칸은 비고 단추를 누를 수 있다

#### Scenario: 주소를 바꿨다

- **GIVEN** `wiki`에 비밀이 저장돼 있다
- **WHEN** 주소만 바꾸고 저장을 누른다
- **THEN** 비밀을 다시 넣으라는 문구가 나오고 `PUT /ai/settings`는 나가지 않는다

#### Scenario: 시험의 결과

- **WHEN** 저장된 `wiki`의 연결 시험이 12 ms에 도구 `search`·`page`·`delete_all`로 답한다
- **THEN** 걸린 시간과 서버의 도구 이름이 보인다
- **AND** `ok`가 `false`면 연결하지 못했다는 글과 `error`의 까닭이 보인다

#### Scenario: http를 허용한 서버와 서버의 수

- **WHEN** 서버의 http 허용을 켠다
- **THEN** 암호화되지 않는다는 표시가 보인다
- **AND** 서버가 16개면 서버를 더하는 단추가 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| MCP 서버는 꺼짐이 기본이고 도우미와 따로 켠다 | `crates/orbivisor-api/src/ai/mcp_server.rs::mcp` `crates/orbivisor-api/src/ai/service.rs::stored_spec` `crates/orbivisor-types/src/ai.rs::AiAssistantSpec` `crates/orbivisorctl/src/ask.rs::settings_body` `web/src/assistant/AiSettingsPage.tsx::Form` | `crates/orbivisor-api/tests/ai_mcp_server.rs::the_mcp_server_is_off_by_default_and_reads_with_the_token` `web/src/assistant/AiSettingsPage.test.tsx` | 시험 |
| 모든 노드가 기능을 알릴 때만 MCP 서버를 켜고 답한다 | `crates/orbivisor-api/src/ai/api.rs::put_ai_settings` `crates/orbivisor-api/src/ai/mcp_server.rs::mcp` `crates/orbivisor-types/src/node.rs::AI_MCP_SERVER` | `crates/orbivisor-api/tests/ai_mcp_server.rs::a_mixed_cluster_cannot_turn_it_on` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| MCP 서버는 `assistant.use`를 가진 API 토큰만 받는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ai/mcp_server.rs::mcp` | `crates/orbivisor-api/tests/ai_mcp_server.rs::the_mcp_server_is_off_by_default_and_reads_with_the_token` `crates/orbivisor-api/tests/ai_mcp_server.rs::writes_only_become_proposals_that_a_person_approves` | 시험 |
| 다른 웹 출처에서 온 MCP 요청은 거절한다 | `crates/orbivisor-api/src/ai/mcp_server.rs::same_origin` `crates/orbivisor-api/src/h2.rs::before_routing` | `crates/orbivisor-api/tests/ai_mcp_server.rs::the_mcp_server_is_off_by_default_and_reads_with_the_token` | 시험 |
| MCP 요청의 빠르기와 크기를 제한한다 | `crates/orbivisor-api/src/ai/mcp_server.rs::McpRate` `crates/orbivisor-api/src/ai/mcp_server.rs::RATE_LIMIT` `crates/orbivisor-api/src/ai/mcp_server.rs::MAX_BODY` | `crates/orbivisor-api/tests/ai_mcp_server.rs::each_token_is_rate_limited` `crates/orbivisor-api/tests/ai_mcp_server.rs::the_mcp_server_is_off_by_default_and_reads_with_the_token` | 시험 |
| 몸은 JSON-RPC 2.0 메시지 하나이고 프로토콜 오류는 200 안에 담는다 | `crates/orbivisor-api/src/ai/mcp_server.rs::mcp` `crates/orbivisor-api/src/ai/mcp_server.rs::rpc_error` `crates/orbivisor-api/src/ai/mcp_server.rs::call_tool` | `crates/orbivisor-api/tests/ai_mcp_server.rs::the_mcp_server_is_off_by_default_and_reads_with_the_token` | 시험 |
| `initialize`는 아는 프로토콜 판을 그대로 돌려준다 | `crates/orbivisor-api/src/ai/mcp_server.rs::PROTOCOL_VERSIONS` `crates/orbivisor-api/src/ai/mcp_server.rs::DEFAULT_VERSION` | `crates/orbivisor-api/tests/ai_mcp_server.rs::the_mcp_server_is_off_by_default_and_reads_with_the_token` | 시험 |
| 토큰에게는 관리자가 켠 도구만 보이고 부를 수 있다 | `crates/orbivisor-api/src/ai/mcp_server.rs::visible_tools` `crates/orbivisor-api/src/ai/tools/mod.rs::definitions` `crates/orbivisor-api/src/authz/mod.rs::holds` | `crates/orbivisor-api/tests/ai_mcp_server.rs::the_mcp_server_is_off_by_default_and_reads_with_the_token` `crates/orbivisor-api/tests/ai_mcp_server.rs::writes_only_become_proposals_that_a_person_approves` `crates/orbivisor-api/tests/ai_mcp_server.rs::the_audit_tool_follows_audit_read` | 시험 |
| MCP 도구는 그 토큰의 권한과 범위로 돈다 | `crates/orbivisor-api/src/ai/mcp_server.rs::call_tool` `crates/orbivisor-api/src/ai/tools/dispatch.rs::run_tool` `crates/orbivisor-api/src/ai/tools/dispatch.rs::live_principal` `crates/orbivisor-api/src/ai/tools/dispatch.rs::TOOL_TIMEOUT` | `crates/orbivisor-api/tests/ai_mcp_server.rs::the_mcp_server_is_off_by_default_and_reads_with_the_token` `crates/orbivisor-api/tests/ai_mcp_server.rs::writes_only_become_proposals_that_a_person_approves` | 시험 |
| MCP 결과는 가명으로 바꾸지 않고 자유 글만 관리자의 규칙대로 가른다 | `crates/orbivisor-api/src/ai/mcp_server.rs::mcp_settings` `crates/orbivisor-api/src/ai/redact.rs::split_free_text` `crates/orbivisor-api/src/ai/tools/project.rs::envelope` | — | 코드 |
| MCP로 한 제안은 그 토큰이 다루지 못하는 새 대화에 놓인다 | `crates/orbivisor-api/src/ai/mcp_server.rs::McpProposals` `crates/orbivisor-api/src/ai/service.rs::mcp_proposal` `crates/orbivisor-api/src/ai/service.rs::allows` `crates/orbivisor-api/src/ai/proposal.rs::tool_result` | `crates/orbivisor-api/tests/ai_mcp_server.rs::writes_only_become_proposals_that_a_person_approves` | 시험 |
| MCP 제안도 새 대화의 한도를 따른다 | `crates/orbivisor-api/src/ai/mcp_server.rs::call_tool` `crates/orbivisor-api/src/ai/service.rs::may_create` | — | 코드 |
| MCP 요청마다 무엇을 불렀는지 감사에 남긴다 | `crates/orbivisor-api/src/ai/mcp_server.rs::call_tool` `crates/orbivisor-api/src/ai/mcp_server.rs::mcp` `crates/orbivisor-api/src/audit.rs::AuditNote` `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/audit.rs::via_assistant` `crates/orbivisor-api/src/ai/tools/dispatch.rs::AiCallTag` | `crates/orbivisor-api/tests/ai_mcp_server.rs::the_mcp_server_is_off_by_default_and_reads_with_the_token` | 시험 |
| 모든 노드가 기능을 알릴 때만 바깥 MCP 서버를 등록하고 시험한다 | `crates/orbivisor-api/src/ai/api.rs::put_ai_settings` `crates/orbivisor-api/src/ai/api.rs::test_mcp_server` `crates/orbivisor-types/src/node.rs::AI_MCP_CLIENT` | `crates/orbivisor-api/tests/ai_mcp_client.rs::settings_rules_and_the_connection_test` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 바깥 MCP 서버는 정해진 꼴로만 등록한다 | `crates/orbivisor-types/src/ai.rs::AiMcpServer` `crates/orbivisor-types/src/ai.rs::MAX_MCP_SERVERS` `crates/orbivisor-types/src/ai.rs::MAX_MCP_TOOLS` `crates/orbivisor-types/src/ai.rs::MAX_MCP_SECRET` `crates/orbivisor-types/src/ai.rs::RESERVED_HEADERS` | `crates/orbivisor-api/tests/ai_mcp_client.rs::settings_rules_and_the_connection_test` `crates/orbivisor-api/tests/ai_mcp_client.rs::external_tools_are_allowlisted_masked_wrapped_and_warned` | 시험 |
| 평문 http는 루프백과 사설 주소에만, 비밀은 루프백에만 보낸다 | `crates/orbivisor-types/src/ai.rs::check_endpoint` `crates/orbivisor-types/src/ai.rs::http_host_kind` `crates/orbivisor-api/src/ai/mcp_client.rs::McpConn` `crates/orbivisor-api/src/ai/client.rs::http_client` | `crates/orbivisor-api/tests/ai_mcp_client.rs::settings_rules_and_the_connection_test` `crates/orbivisor-api/src/ai/mcp_client.rs::a_secret_is_not_sent_over_http_off_loopback` `crates/orbivisor-types/src/ai.rs::http_is_only_for_loopback_and_private_addresses` | 시험 |
| 저장된 비밀은 새 주소로 따라가지 않는다 | `crates/orbivisor-api/src/ai/api.rs::mcp_secrets_of` | `crates/orbivisor-api/tests/ai_mcp_client.rs::settings_rules_and_the_connection_test` | 시험 |
| 허용한 바깥 도구만 모델에 보인다 | `crates/orbivisor-api/src/ai/turn.rs::run` `crates/orbivisor-api/src/ai/mcp_client.rs::discover` `crates/orbivisor-api/src/ai/mcp_client.rs::list_tools` `crates/orbivisor-api/src/ai/mcp_client.rs::exposed_name` `crates/orbivisor-api/src/ai/service.rs::ask` | `crates/orbivisor-api/tests/ai_mcp_client.rs::external_tools_are_allowlisted_masked_wrapped_and_warned` `crates/orbivisor-api/src/ai/mcp_client.rs::exposed_names_fit_the_model_rules` | 시험 |
| 닿지 않는 바깥 서버는 알리고 빼고 답한다 | `crates/orbivisor-api/src/ai/turn.rs::run` `crates/orbivisor-api/src/ai/mcp_client.rs::discover` `crates/orbivisor-api/src/ai/mcp_client.rs::open` `crates/orbivisor-api/src/ai/mcp_client.rs::CALL_TIMEOUT` | `crates/orbivisor-api/tests/ai_mcp_client.rs::big_results_are_cut_sse_works_and_a_dead_server_is_skipped` | 시험 |
| 바깥 도구는 저장된 비밀로 부르고 허용 목록만이 막는다 | `crates/orbivisor-api/src/ai/mcp_client.rs::call` `crates/orbivisor-api/src/ai/turn.rs::run_one` `crates/orbivisor-api/src/ai/turn.rs::run_external` | — | 코드 |
| 바깥 도구로 보내는 인자는 비밀과 가명 규칙을 다시 거친다 | `crates/orbivisor-api/src/ai/turn.rs::run_external` `crates/orbivisor-api/src/ai/redact.rs::mask_secrets` `crates/orbivisor-api/src/ai/redact.rs::redact_value` | `crates/orbivisor-api/tests/ai_mcp_client.rs::external_tools_are_allowlisted_masked_wrapped_and_warned` | 시험 |
| 바깥 도구는 연결마다 세션을 열고 같은 id의 응답만 읽는다 | `crates/orbivisor-api/src/ai/mcp_client.rs::McpConn` `crates/orbivisor-api/src/ai/mcp_client.rs::reply_of` `crates/orbivisor-api/src/ai/mcp_client.rs::result_text` | `crates/orbivisor-api/tests/ai_mcp_client.rs::external_tools_are_allowlisted_masked_wrapped_and_warned` `crates/orbivisor-api/tests/ai_mcp_client.rs::big_results_are_cut_sse_works_and_a_dead_server_is_skipped` `crates/orbivisor-api/src/ai/mcp_client.rs::replies_are_matched_by_id_and_errors_are_short` `crates/orbivisor-api/src/ai/mcp_client.rs::results_keep_text_and_name_other_content` | 시험 |
| 바깥 도구의 응답은 시한과 크기를 넘기지 않는다 | `crates/orbivisor-api/src/ai/mcp_client.rs::call` `crates/orbivisor-api/src/ai/mcp_client.rs::MAX_RESPONSE` `crates/orbivisor-api/src/ai/mcp_client.rs::CALL_TIMEOUT` `crates/orbivisor-api/src/ai/turn.rs::run_external` | — | 코드 |
| 바깥 결과는 믿지 않는 자료로 감싸 모델에 준다 | `crates/orbivisor-api/src/ai/turn.rs::run_external` `crates/orbivisor-api/src/ai/mcp_client.rs::UNTRUSTED_NOTE` `crates/orbivisor-api/src/ai/prompt.rs::EXTERNAL_PROMPT` | `crates/orbivisor-api/tests/ai_mcp_client.rs::external_tools_are_allowlisted_masked_wrapped_and_warned` `crates/orbivisor-api/tests/ai_mcp_client.rs::big_results_are_cut_sse_works_and_a_dead_server_is_skipped` | 시험 |
| 바깥 도구 호출은 서버 호스트와 함께 감사에 남는다 | `crates/orbivisor-api/src/ai/turn.rs::run_external` `crates/orbivisor-api/src/ai/mcp_client.rs::host_of` | `crates/orbivisor-api/tests/ai_mcp_client.rs::external_tools_are_allowlisted_masked_wrapped_and_warned` | 시험 |
| 연결 시험은 저장된 설정으로 서버의 도구 이름을 보여 준다 | `crates/orbivisor-api/src/ai/api.rs::test_mcp_server` `crates/orbivisor-api/src/ai/api.rs::run_mcp_test` `crates/orbivisor-api/src/ai/api.rs::forward_to_egress` `crates/orbivisor-api/src/ai/mcp_client.rs::test` | `crates/orbivisor-api/tests/ai_mcp_client.rs::settings_rules_and_the_connection_test` | 시험 |
| 웹은 저장된 그대로인 바깥 서버만 시험한다 | `web/src/assistant/AiSettingsPage.tsx::McpServers` `web/src/assistant/AiSettingsPage.tsx::Form` | `web/src/assistant/AiSettingsPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-18-plan125-local-llm-mcp-design.md`와 계획 125의 조각 125-2가 `POST /mcp`와 기능 `ai-mcp-server`를,
    125-3이 바깥 MCP 서버·연결 시험·기능 `ai-mcp-client`를 만들었다. `assistant.use` 확인, 토큰 없는 새 대화, 저장된 비밀이 새 주소로
    따라가지 않는 규칙은 계획 125의 병합 전 검토에서 더해졌다.
  - 계획 146이 웹 대화의 근거 표를 더하면서 MCP 결과에는 `table_shown`을 붙이지 않게 했다.
- **실기 확인**: 계획 125의 실험실 실측은 로컬 모델의 답 품질만 다룬다. MCP 서버와 바깥 MCP 서버를 실제 장비나 실제 MCP 제품으로 확인했다는
  기록도, 확인하지 못했다고 밝힌 곳도 찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/assistant.md` MCP 서버 한도 — "토큰마다 분당 120번" — 요청을 받은 노드의 메모리에서 세므로 여러 노드에 나눠 보내면 노드마다
    120번이다(`crates/orbivisor-api/src/ai/mcp_server.rs::McpRate`).
  - 설계 125-2 — 제안의 결과로 "제안 id와 웹 링크"를 돌려준다 — 코드는 제안 id와 대화 id가 든 안내 글을 돌려주고 링크는 없다
    (`crates/orbivisor-api/src/ai/mcp_server.rs::call_tool`).
  - 계획 125의 125-2 — 감사 `mcp.tool` — 따로 된 동작은 없고 `POST /mcp` 줄의 설명에 적는다.
  - `docs/guide/assistant.md` 바깥 MCP 서버 — "요청 20초"이고 `mcp_client.rs`의 주석도 요청 하나의 시한이라고 한다 — 20초는 여는 것부터 답까지
    한 묶음 전체에 걸린다. 도구 찾기는 서버를 하나씩 차례로 열므로 닿지 않는 서버마다 20초가 더해진다.
  - 설계 125-2 — `GET`·`DELETE /mcp`는 405 — 경로표에 그 메서드의 규칙이 없어 인증을 보기 전에 403 `forbidden`으로 막고, 부를 때마다 노드
    로그에 오류를 남긴다. 다른 API 경로도 같은 꼴이다(`crates/orbivisor-api/src/authz_routes.rs::layer`).
  - 설계 125-2와 안내서 MCP 서버 — 감사는 요청마다 `POST /mcp` 한 줄 — 제안을 두면 `ai.proposal.create`가, 도구가 `/simulate`나 `/apply`의 미리
    보기를 부르거나 로그를 읽으면 그 줄이 더 남는다. VM 동작과 이동의 미리 보기는 남지 않는다(`crates/orbivisor-api/src/audit.rs::layer`).
  - 계획 125의 125-2 남은 위험 — HTTP/2에서 `Host`가 없고 `Origin`만 있는 요청은 403 — `Host`가 없으면 `:authority`로 채우므로 같은 출처면
    통과한다(`crates/orbivisor-api/src/h2.rs::before_routing`).
  - 설계 125-3 — 바깥 도구의 스키마는 "엄격 스키마가 아니므로 `strict` 없이 보낸다" — Anthropic에 보내는 몸은 모든 도구에 `strict: true`를 붙이고
    스키마를 엄격하게 검사한다(`crates/orbivisor-api/src/ai/client.rs::request_body`). 그 결과는 아래 첫 결함 의심이다.
  - 안내서 "권한"의 "도우미가 읽는 범위는 늘 그 사람의 읽기 권한"과 "클러스터 밖으로 나가는 자료"의 "묻는 사람이 볼 수 있는 것만" — 바깥 도구의
    자료는 묻는 사람이 아니라 저장된 비밀의 권한으로 읽는다. 그 사람이 바깥 시스템에서 직접 볼 수 없는 자료도 답에 나올 수 있다
    (`crates/orbivisor-api/src/ai/mcp_client.rs::call`).
  - 안내서 바깥 MCP 서버와 웹의 도움말 — "바깥 도구는 아무것도 바꾸지 못한다" — 코드가 막는 것은 이 클러스터를 바로 바꾸는 길뿐이다. 바깥
    시스템에 쓰는 도구를 허용하면 승인 없이 불리고, 서버가 알리는 `annotations`는 보지 않는다. 설계는 "이 클러스터에서"라고 적었다
    (`crates/orbivisor-api/src/ai/turn.rs::run_external`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - MCP 서버는 꺼짐이 기본이고 도우미와 따로 켠다: "모델에 물을 수 없는 노드", "CLI로 켠다"(시험은 꺼졌을 때의 `mcp server: off` 줄만 본다).
  - 모든 노드가 기능을 알릴 때만 MCP 서버를 켜고 답한다: "켠 뒤에 기능을 모르는 노드가 생겼다", 섞인 판에서 켤 때 설정이 바뀌지 않는 것.
    `rolling_upgrade_from_the_previous_build`의 단언은 앞 판이 `ai-mcp-server`를 모를 때만 돈다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`).
    켜기의 409는 API 시험이 따로 본다.
  - 다른 웹 출처에서 온 MCP 요청은 거절한다: "`Host`가 없다". 같은 출처의 `Origin`을 보내 통과하는 시험도 없다.
  - MCP 요청의 빠르기와 크기를 제한한다: "세는 때", 413의 오류 코드.
  - 몸은 JSON-RPC 2.0 메시지 하나이고 프로토콜 오류는 200 안에 담는다: "`id` 없는 도구 부르기", 알림의 답에 몸이 없는 것.
  - `initialize`는 아는 프로토콜 판을 그대로 돌려준다: `capabilities`에 `tools`만 있는 것과 `listChanged`(시험은 `tools`가 객체인지만 본다).
  - MCP 도구는 그 토큰의 권한과 범위로 돈다: 10초 시한, 범위 밖 객체를 **읽는** 도구가 거절되는 것. 범위 밖 제안은
    `isError`만 보고 까닭과 제안이 생기지 않는 것은 보지 않는다.
  - MCP로 한 제안은 그 토큰이 다루지 못하는 새 대화에 놓인다: "승인할 수 없는 제안". `content[1].text`는 승인을 말하는 낱말만 본다.
  - MCP 요청마다 무엇을 불렀는지 감사에 남긴다: 바이트 수와 대화 id, 알림과 모르는 메서드, "메서드를 읽지 못한 요청", "거절된 도구 부르기",
    "도구가 다시 부른 API"(도우미 대화의 `/simulate` 줄만 `ai_tools.rs`가 본다), "몸을 읽기 전에 거절된 요청".
  - 모든 노드가 기능을 알릴 때만 바깥 MCP 서버를 등록하고 시험한다: "섞인 판에서 다른 칸만 바꾼다", 연결 시험의 409.
    `rolling_upgrade_from_the_previous_build`의 단언은 앞 판이 `ai-mcp-client`를 모를 때만 돈다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`).
    등록의 409는 API 시험이 따로 본다.
  - 바깥 MCP 서버는 정해진 꼴로만 등록한다: "도구 이름의 길이", "비밀의 꼴", `header`의 길이와 글자, 서버 16개와 도구 64개의 상한.
  - 평문 http는 루프백과 사설 주소에만, 비밀은 루프백에만 보낸다: "리다이렉트와 프록시"(MCP 연결로 보는 시험은 없다), 사용자 정보와 질의가 든
    주소(공급자 주소로만 시험한다).
  - 저장된 비밀은 새 주소로 따라가지 않는다: "서버를 뺐다가 다시 등록한다".
  - 허용한 바깥 도구만 모델에 보인다: 16 KiB를 넘는 스키마, "허용 목록이 비었다", "도구가 많은 서버"(두 쪽을 따라가는 것은 시험이 있다), "서버에
    없는 도구를 허용했다", "바깥에 연결하는 노드". 시험은 모두 공급자 `openai_compatible`로 돈다.
  - 닿지 않는 바깥 서버는 알리고 빼고 답한다: 거절한 서버와 20초 시한, "초기화를 끝내지 못한다", "감사".
  - 바깥 도구로 보내는 인자는 비밀과 가명 규칙을 다시 거친다: "끈 가리기".
  - 바깥 도구는 연결마다 세션을 열고 같은 id의 응답만 읽는다: 세 요청의 차례, 다른 판으로 답한 서버.
  - 바깥 결과는 믿지 않는 자료로 감싸 모델에 준다: 근거 번호를 받지 않는 것, "서버가 오류라고 답한 결과", 결과 글에 가리기를 적용하는 것.
  - 바깥 도구 호출은 서버 호스트와 함께 감사에 남는다: 주소의 경로가 없는 것.
  - 연결 시험은 저장된 설정으로 서버의 도구 이름을 보여 준다: `latency_ms`, 감사 설명, "답하지 않는 서버", "도우미가 꺼져 있다", "바깥에 연결할
    노드가 정해져 있다".
  - 웹은 저장된 그대로인 바깥 서버만 시험한다: `ok`가 `false`일 때의 글, 서버가 16개일 때.
- **다루지 않는 것**:
  - `mcp_secrets`의 값을 응답·구독·이력·감사에 싣지 않고 이름만 `mcp_secrets_set`으로 알리는 것, 도우미 설정의 나머지 칸과
    `PUT /ai/settings`의 공통 규칙(`If-Match`, API 키), CLI `ai settings show`가 등록한 서버를 이름만 보이는 것, `GET /ai/disclosure`에 바깥 서버의
    이름·호스트·허용 도구가 나오는 것, 도우미를 끄거나 설정을 지우면 도는 질문이 끝나는 것 — `ai-settings`
  - 내장 도구마다의 입력과 결과, 자유 글 가르기와 가명 규칙의 세부, 질문 하나의 도구 수와 결과 바이트 한도 — `ai-tools`
  - 바깥 서버나 허용 도구를 바꾸면 옛 대화에 더 묻지 못하는 것(409 `ai_settings_changed`), 새 대화의 한도 — `ai-chat`
  - 제안의 미리 보기·만료(15분)·승인·적용과 승인 카드의 표시, 바깥 도구를 부른 대화의 제안에 붙는 경고 `external_context` — `ai-proposals`
  - API 토큰의 발급·범위·만료 — `api-tokens`, 권한 계산 — `effective-permissions`
  - 감사 줄의 공통 칸과 기록하는 요청 — `audit-recording`, 설정 이력의 가리기 — `config-history`, 구독으로 나가는 `ai-assistant`에서
    `mcp_secrets`를 빼는 것 — `watch-stream`
  - `cluster_upgrading`과 기능 알리기의 공통 규칙 — `version-compat`
  - 바깥 서버의 오류 글이 `ai.mcp_error`로 감사에 남는 것 — 대장 `Q-899`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 기본 공급자에서는 바깥 도구가 보이면 질문이 실패한다. 지금 동작 — 공급자가 `anthropic`(기본값)일 때 모델에 보일 바깥 도구 가운데
    하나라도 입력 스키마의 어떤 객체에 `additionalProperties: false`가 없으면, 바깥 도구가 필요 없는 질문까지 모델을 부르기 전에 `internal`로
    끝난다. 객체가 아니거나 큰 스키마 대신 넣는 `{"type": "object"}`도 이 검사에 걸린다. 연결 시험은 `ok`이고 까닭은 노드 로그에만 남는다.
    의심하는 까닭 — 설계 125-3은 `strict` 없이 보낸다고 하고, 바깥 도구의 시험은 모두 `openai_compatible`로 돌아 이 길을 보지 않는다. 앵커 —
    `crates/orbivisor-api/src/ai/client.rs::request_body`, `crates/orbivisor-api/src/ai/client.rs::strict_schema`,
    `crates/orbivisor-api/src/ai/mcp_client.rs::discover`.
  - 결함 의심: 바깥 서버가 같은 도구를 두 번 내놓으면 질문이 실패한다. 지금 동작 — 허용한 도구의 이름이 `tools/list`에 두 번 나오면(`cursor`를
    무시하고 같은 쪽을 되풀이하는 서버도 같다) 겹친 것을 거르지 않고, 두 공급자의 몸 만들기가 모두 겹친 이름을 거절해 `internal`로 끝난다.
    의심하는 까닭 — 쓸 수 없는 바깥 서버는 알리고 그 도구 없이 답한다는 규칙과 어긋난다. 앵커 —
    `crates/orbivisor-api/src/ai/mcp_client.rs::discover`, `crates/orbivisor-api/src/ai/client.rs::request_body`,
    `crates/orbivisor-api/src/ai/openai.rs::chat_body`.
  - 결함 의심: 자격이 끝난 뒤에도 바깥 도구를 부른다. 지금 동작 — 질문이 도는 사이 세션이나 토큰이 끝나거나 사용자가 지워져도, 모델이 바깥
    도구만 부르는 동안에는 바깥 호출과 모델 호출이 질문의 시한(300초) 안에서 이어진다. 내장 도구를 부르는 순간 끝난다. 의심하는 까닭 — 내장
    도구는 부를 때마다 주체를 다시 확인해 질문까지 끝내는데(`ai-chat`의 "자격이 끝나면 도구와 질문도 끝난다"), 바깥 도구에는 그 확인이 없다. 앵커 —
    `crates/orbivisor-api/src/ai/turn.rs::run_one`, `crates/orbivisor-api/src/ai/turn.rs::run_external`,
    `crates/orbivisor-api/src/ai/tools/dispatch.rs::live_principal`.
  - 결함 의심: 다른 노드로 넘긴 연결 시험이 10초에 끊긴다. 지금 동작 — 받은 노드가 `egress_nodes`에 없어 시험을 넘기면 노드 사이 호출의 시한이
    10초라, 바깥 MCP 서버가 10초 넘게 늦으면 `ok`가 든 결과 대신 503 `node_unreachable`이고 다음 egress 노드로도 같은 시험을 보내며 감사에 시험의
    결과가 없다. 의심하는 까닭 — 시험 자체는 20초를 기다리고, 직접 연결한 노드에서는 같은 서버가 200이다. 공급자 연결 시험의 같은 의심
    (`ai-settings`)과 뿌리가 같다. 앵커 — `crates/orbivisor-api/src/ai/service.rs::PEER_TIMEOUT`,
    `crates/orbivisor-api/src/ai/api.rs::forward_to_egress`.
  - 결함 의심: 승인할 수 없는 제안에도 승인을 기다린다고 알린다. 지금 동작 — `create_draft`와 막힌 제안에서 `content[0]`은 승인할 수 없다고 하고
    `content[1]`은 사람의 승인을 기다린다고 한다. 의심하는 까닭 — 한 결과의 두 글이 서로 어긋난다. 앵커 —
    `crates/orbivisor-api/src/ai/mcp_server.rs::call_tool`, `crates/orbivisor-api/src/ai/proposal.rs::tool_result`.
  - 결함 의심: 매니페스트 제안의 대화 제목이 비어 있다. 지금 동작 — `apply` 제안은 대상 칸이 빈 글이라 MCP가 만든 대화의 제목과 질문 줄이
    `MCP: `뿐이다. 의심하는 까닭 — 다른 종류의 제안은 대상 이름이 들어가고, 제목은 사람이 승인할 대화를 찾는 단서다. 앵커 —
    `crates/orbivisor-api/src/ai/proposal.rs::propose`, `crates/orbivisor-api/src/ai/service.rs::mcp_proposal`.
  - 결함 의심: 막힌 제안의 까닭은 자유 글을 빼는 설정에서도 나간다. 지금 동작 — `propose_change`의 결과는 자유 글 가르기와
    `max_tool_result_bytes`를 거치지 않아, `redaction.free_text`가 `drop`이어도 REST가 쓴 막힌 까닭(객체 이름이 들 수 있다, 300자까지)이
    `untrusted_text`로 나간다. 의심하는 까닭 — 실패한 도구의 결과는 같은 종류의 글을 `drop`이면 뺀다. 도우미 대화의 같은 도구도 같은 코드다.
    앵커 — `crates/orbivisor-api/src/ai/tools/dispatch.rs::propose_change`, `crates/orbivisor-api/src/ai/tools/dispatch.rs::failed`,
    `crates/orbivisor-api/src/ai/proposal.rs::tool_result`.
  - 결함 의심: 연결 시험이 바깥 주소가 쓴 글을 돌려준다. 지금 동작 — 바깥 서버가 JSON-RPC 오류로 답하면 `error`에 그 `message`를 200자까지,
    `code`는 숫자인지도 길이도 보지 않고 받은 JSON 그대로(응답 상한 1 MiB까지) 담고, 도구 이름은 글자를 가리지 않고 64자까지 256개를
    `tools`에 담아 답한다. 의심하는 까닭 — 설계 125의 보안 표는 연결 시험이 고정 문구와
    숫자만 돌려준다고 하고, 같은 파일의 공급자 연결 시험은 임의 주소의 응답을 읽어 주는 길이 되지 않게 서버가 쓴 고정 문구만 낸다. 도구
    이름을 돌려주는 것은 설계의 의도지만 오류 문구는 아니다. 앵커 — `crates/orbivisor-api/src/ai/mcp_client.rs::test`,
    `crates/orbivisor-api/src/ai/mcp_client.rs::reply_of`, `crates/orbivisor-api/src/ai/api.rs::provider_error`.
  - 결함 의심: 바깥 서버의 오류 문구가 관리자가 아닌 사용자에게 보인다. 지금 동작 — 알림 `mcp_unavailable`의 `message`에 서버 이름과 바깥
    서버가 쓴 오류 문구가 300자까지 들어 대화의 사건으로 남고, CLI `ask`는 그 글을 `note:` 줄로 출력한다. 웹은 번역한 문구만 보인다.
    의심하는 까닭 — 같은 파일의 공급자 오류는 관리자에게만 문구를 보이고 다른 사용자에게는 관리자에게 확인하라는 글로 바꾼다. 앵커 —
    `crates/orbivisor-api/src/ai/turn.rs::run`, `crates/orbivisor-api/src/ai/turn.rs::provider_error`.
  - 결함 의심: 이름에 `-`가 든 바깥 서버나 도구는 감사와 화면에 다른 이름으로 남는다. 지금 동작 — 도구 이름을 적는 함수가 영숫자와 `_`만 남겨
    서버 `my-wiki`의 `get-page`가 `mywiki__getpage`로 적힌다(감사의 `api` 칸에는 실제 도구 이름과 호스트가 남는다). 의심하는 까닭 — 서버와 도구
    이름은 `-`를 허용하고 같은 줄의 호출 id를 다듬는 함수는 `-`를 남긴다. 이 함수는 바깥 도구가 생기기 전에 만들어졌다. 앵커 —
    `crates/orbivisor-api/src/ai/turn.rs::tool_name`, `crates/orbivisor-api/src/ai/mcp_client.rs::exposed_name`.
  - 결함 의심: 답하지 않는 바깥 서버가 많으면 질문이 답 없이 끝날 수 있다. 지금 동작 — 도구 찾기는 서버를 하나씩 20초까지 기다리고 질문
    하나의 시한은 300초이므로, 연결을 붙잡고 답하지 않거나 패킷이 버려져 연결되지 않는 서버가 15개 이상이면 모델을 부르기 전에
    `ai_timeout`이 된다(연결만의 시한은 따로 없다). 그보다 적어도 모델에 남는 시간이 서버마다 20초씩 준다. 등록은 16개까지 된다. 의심하는 까닭 — 닿지 않는 서버는 알리고 그 도구 없이 답한다는 규칙과 어긋난다. 앵커 —
    `crates/orbivisor-api/src/ai/mcp_client.rs::discover`, `crates/orbivisor-api/src/ai/service.rs::TURN_TIMEOUT`.
  - 의문: 서버의 이름을 바꾸면 저장된 비밀이 아무 말 없이 사라진다. 저장된 비밀을 새 이름으로 찾으므로 400도 경고도 없이 비밀 없는 서버로
    저장된다. 주소를 바꿀 때처럼 다시 묻지 않는 것이 의도인지 알 수 없다. 앵커 — `crates/orbivisor-api/src/ai/api.rs::mcp_secrets_of`.
  - 의문: 웹에서는 저장된 비밀만 지울 수 없다. 화면이 빈 비밀을 보내지 않아 API의 빈 글로 지우는 길에 닿지 않고, 서버를 빼야 지워진다. 앵커 —
    `web/src/assistant/AiSettingsPage.tsx::Form`.
  - 의문: 도는 질문은 시작할 때 읽은 바깥 서버 목록과 비밀을 끝까지 쓴다. 관리자가 서버를 빼거나 비밀을 지워도 그 질문이 끝날 때까지(300초
    안) 부를 수 있다. 도우미 끄기는 모델 호출마다 다시 본다. 앵커 — `crates/orbivisor-api/src/ai/turn.rs::run`.
  - 의문: 바깥 서버에 연 세션을 닫지 않는다. 질문마다, 도구 호출마다 새 세션을 열고 끝낼 때 알리지 않아 바깥 서버에 세션이 쌓일 수 있다.
    앵커 — `crates/orbivisor-api/src/ai/mcp_client.rs::McpConn`.
  - 의문: 바깥 도구의 설명과 스키마 글에는 경고가 따르지 않는다. 등록한 뒤 바깥 서버가 허용 도구의 설명이나 스키마의 글을 바꾸면 도구를 부르지
    않아도 그 글이 모델에 간다. 설명에는 머리글이 붙지만 스키마 안의 글에는 표시가 없고, 시스템 프롬프트의 주의는 결과만 말하며, 부른 기록이
    없어 제안에 `external_context`도 붙지 않는다. 글이 모델에 가는 것은 계획 125가 남은 위험으로 받아들였지만 경고가 빠지는 것은 적지 않았다.
    앵커 — `crates/orbivisor-api/src/ai/mcp_client.rs::discover`, `crates/orbivisor-api/src/ai/prompt.rs::EXTERNAL_PROMPT`,
    `crates/orbivisor-api/src/ai/service.rs::with_external_warning`.
  - 의문: 바깥 결과는 자른 뒤에 가린다. 상한이 주소나 이름의 한가운데를 지나면 남은 앞부분은 가명 규칙에 걸리지 않고 모델에 갈 수 있다. 앵커 —
    `crates/orbivisor-api/src/ai/turn.rs::run_external`.
  - 의문: 이름이 `key`나 `headers`인 인자도 비밀로 가린다. 티켓 번호를 `key`로 받는 바깥 도구에는 `***`가 가고 모델에는 알리지 않는다. 설계는
    "비밀 꼴 칸"이라고만 적었다. 앵커 — `crates/orbivisor-api/src/ai/redact.rs::secret_key`.
