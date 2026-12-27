# ai-settings

> 기준 main `79184548` (2026-12-27) · 도메인 automation · 계보 계획 84, 125 · 안내서 `docs/guide/assistant.md#켜기`

## Purpose

AI 도우미 설정은 클러스터에 하나뿐인 리소스로, 어느 공급자에 어떤 키로 연결하는지, 무엇을 모델에 보내도 되는지, 하루에 토큰을 얼마나
쓰는지를 정한다. 관리자가 API·CLI·웹으로 바꾸고 연결을 시험하며, 도우미를 쓰는 사람은 무엇이 어디로 나가는지와 오늘 쓴 양을 읽는다.
켜기 전에는 꺼져 있고, 끄면 대화와 제안이 멈춘다.

## Requirements

### Requirement: 설정은 클러스터 관리자만 다룬다

API는 `GET /ai/settings`, `PUT /ai/settings`, `DELETE /ai/settings`, `POST /ai/settings/test`에 루트의 `cluster.admin`을 요구하고, 없으면 403
`forbidden`으로 거절해야 한다(SHALL).

#### Scenario: operator가 설정을 읽는다

- **WHEN** 내장 역할 `operator`나 `viewer`인 사용자가 `GET /ai/settings`나 `PUT /ai/settings`를 부른다
- **THEN** 403이다

#### Scenario: 도우미를 쓸 권한만 있다

- **GIVEN** 사용자가 루트에서 `assistant.use`만 담은 역할을 받았다
- **WHEN** `GET /ai/disclosure`와 `GET /ai/settings`를 부른다
- **THEN** 앞의 것은 200이고 뒤의 것은 403이다

#### Scenario: 설정의 변경을 구독한다

- **WHEN** `operator`가 `/watch?kinds=ai-assistant`로 연결한다
- **THEN** 연결이 거절된다

### Requirement: 모든 노드가 그 기능을 알릴 때만 받는다

API는 `ai-assistant`를 알리지 않은 노드가 있으면 설정·공개·사용량의 모든 요청을, 저장하려는 값이 쓰는 기능을 알리지 않은 노드가 있으면 그
저장을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 도우미를 모르는 노드가 있다

- **GIVEN** `ai-assistant`를 알리지 않은 노드가 있다
- **WHEN** `GET /ai/settings`, `PUT /ai/settings`, `POST /ai/settings/test`, `GET /ai/disclosure`, `GET /ai/usage`를 부른다
- **THEN** 모두 409 `cluster_upgrading`이고 저장된 것은 없다

#### Scenario: OpenAI 호환 공급자를 모르는 노드가 있다

- **GIVEN** `ai-openai-compatible`을 알리지 않은 노드가 있다
- **WHEN** `provider`가 `openai_compatible`이거나 `allow_http`가 참인 설정을 저장한다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `provider`가 `anthropic`이고 `allow_http`가 거짓인 설정은 200이다

#### Scenario: 로그 도구 묶음

- **WHEN** 도구 묶음 `logs`를 `ai-log-tools`를 모르는 노드가 있을 때 저장한다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 둔 적 없는 설정은 꺼진 기본값이다

API는 저장된 설정(종류 `ai-assistant`, 이름 `default`)이 없으면 `GET /ai/settings`에 `revision` 없이 꺼진 기본값을 돌려줘야 한다(SHALL).

#### Scenario: 처음 읽는다

- **GIVEN** 설정을 저장한 적이 없다
- **WHEN** 관리자가 `GET /ai/settings`를 부른다
- **THEN** 200이고 `enabled`는 `false`, `has_api_key`는 `false`, `provider`는 `anthropic`, `model`은 `claude-opus-5-5`, `effort`는 `medium`,
  `max_tokens`는 16000, `retention_days`는 30, `admin_transcripts`는 `false`다
- **AND** `revision` 칸이 없다

#### Scenario: 기본으로 켜진 도구 묶음과 가리기

- **WHEN** 빈 몸 `{}`로 저장한다
- **THEN** `tools`에 `audit`과 `logs`가 없고 나머지 열 묶음이 있다
- **AND** `redaction`은 `ip`·`mac`·`users`가 켜짐, `names`가 꺼짐, `free_text`가 `truncate`다

### Requirement: 저장은 설정 전체를 바꾼다

API는 `PUT /ai/settings`의 몸을 설정 전체로 보아 빠진 칸과 빈 `base_url`·`ca_pem`·`notice`를 기본값으로 두고(`api_key`와 `mcp_secrets`는 뺀다), 저장된 설정을
바꿀 때 `If-Match`가 지금의 `revision`과 다르면 412로 거절해야 한다(SHALL).

#### Scenario: 칸을 뺀 저장

- **GIVEN** `enabled`가 참인 설정이 저장되어 있다
- **WHEN** `enabled` 없이 새 `api_key`만 담아 저장한다
- **THEN** 200이고 `enabled`는 `false`다

#### Scenario: 낡은 판

- **GIVEN** 읽은 뒤에 다른 저장이 있었다
- **WHEN** 읽은 `revision`을 `If-Match`로 주고 바뀐 값을 저장한다
- **THEN** 412이고 저장된 설정은 그대로다

#### Scenario: 묶음의 차례와 겹침

- **WHEN** `tools`를 `["metrics", "inventory", "metrics"]`로 저장한다
- **THEN** 저장된 값은 `["inventory", "metrics"]`다
- **AND** `egress_nodes`도 이름 순으로 정렬되고 겹친 이름은 하나만 남는다

#### Scenario: 빈 글은 없음과 같다

- **GIVEN** 저장된 키가 없다
- **WHEN** `base_url`, `ca_pem`, `notice`에 빈 글이나 빈칸뿐인 글을 담아 저장한다
- **THEN** 200이고 답에 세 칸이 없다

### Requirement: 저장한 비밀은 되돌아 나오지 않는다

API는 저장한 `api_key`와 `mcp_secrets`의 값을 어떤 응답·변경 구독·설정 이력·감사 기록에도 싣지 않고, 있는지만 `has_api_key`와
`mcp_secrets_set`(서버 이름)으로 알려야 한다(SHALL).

#### Scenario: 저장하고 읽는다

- **WHEN** `api_key`에 `<비밀값>`을 담아 저장하고 다시 읽는다
- **THEN** 두 응답 모두 `has_api_key`가 `true`이고 `api_key` 칸이 없다

#### Scenario: 변경 구독과 이력

- **WHEN** 관리자가 `/watch?kinds=ai-assistant`와 `GET /history/ai-assistant/default`를 읽는다
- **THEN** 구독의 이벤트에는 `api_key` 칸이 없고, 이력에는 값 대신 `$secret` 표시가 있다

#### Scenario: 감사 기록

- **WHEN** `GET /audit`를 읽는다
- **THEN** `/ai/settings`를 바꾼 줄은 있고 키의 값은 없다

### Requirement: 저장된 키는 새 주소로 따라가지 않는다

API는 키가 저장되어 있을 때 `api_key`가 없거나 빈 글인 저장에서 공급자·주소·CA가 그대로면 저장된 키를 두고, 하나라도 바뀌면 바꾼 뒤의 공급자가 `anthropic`일
때는 400 `invalid_request`로 거절하고 `openai_compatible`일 때는 저장된 키를 버려야 한다(SHALL).

#### Scenario: 다른 칸만 바꾼다

- **GIVEN** 키가 저장되어 있다
- **WHEN** `api_key` 없이, 또는 `"api_key": ""`로 `effort`를 바꿔 저장한다
- **THEN** 200이고 `has_api_key`는 `true`이며 저장된 키는 그대로다

#### Scenario: 주소의 끝 빗금과 CA의 줄 끝만 다르다

- **WHEN** 키 없이 `base_url` 끝에 `/`를 더하거나 `ca_pem`의 줄 끝을 CRLF로 바꿔 저장한다
- **THEN** 같은 주소·CA로 보고 200이며 저장된 키를 둔다

#### Scenario: Anthropic 게이트웨이의 주소를 바꾼다

- **GIVEN** `provider`가 `anthropic`이고 키가 저장되어 있다
- **WHEN** 키 없이 `base_url`의 호스트·포트·경로를 바꾸거나 `base_url`이나 `ca_pem`을 빼고 저장한다
- **THEN** 400 `invalid_request`이고 문구에 `base_url`과 `api_key`가 나오며 저장된 설정은 그대로다

#### Scenario: 로컬 모델로 옮긴다

- **GIVEN** `provider`가 `anthropic`이고 키가 저장되어 있다
- **WHEN** 키 없이 `provider`를 `openai_compatible`로 바꿔 저장한다
- **THEN** 200이고 `has_api_key`는 `false`다

#### Scenario: 새 키를 함께 준다

- **WHEN** 새 `base_url`과 새 `api_key`를 한 요청에 담는다
- **THEN** 200이고 둘 다 새 값이다

### Requirement: 공급자 주소는 https이거나 허락한 가까운 http다

API는 `base_url`이 자격 증명·질의·조각이 없는 https 주소가 아니면, `allow_http`가 참이고 호스트가 `localhost`·루프백·사설 IP(`10/8`,
`172.16/12`, `192.168/16`, `fc00::/7`)인 http 주소일 때만 받고 그 밖은 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 허락하지 않은 http

- **WHEN** `allow_http` 없이 `http://gw.example`을 저장한다
- **THEN** 400이다

#### Scenario: 허락해도 받지 않는 호스트

- **GIVEN** `allow_http`가 참이다
- **WHEN** 링크 로컬 주소 `169.254.169.254`, 공인 주소 `8.8.8.8`, 이름 `ollama.lan`의 http 주소를 저장한다
- **THEN** 모두 400 `invalid_request`다

#### Scenario: 사설 주소의 http

- **WHEN** `allow_http`를 켜고 키 없이 `http://192.168.0.10:11434/v1`을 `openai_compatible`로 저장한다
- **THEN** 200이다

### Requirement: http로는 루프백에만 키를 보낸다

API는 `base_url`이 루프백이 아닌 http 주소인데 API 키가 있는 설정을 400 `invalid_request`로 거절하고, 공급자 클라이언트는 그런 주소에 키를 붙여
연결하지 않으며 http 주소에는 프록시를 거치지 않아야 한다(SHALL).

#### Scenario: 사설 IP의 http에 키를 둔다

- **WHEN** `allow_http`를 켜고 `http://10.0.0.5:11434/v1`과 `api_key`를 함께 저장한다
- **THEN** 400 `invalid_request`다

#### Scenario: 루프백의 http에 키를 둔다

- **GIVEN** `provider`가 `openai_compatible`이다
- **WHEN** 루프백 http 주소와 `api_key`를 저장하고 연결 시험을 한다
- **THEN** 저장은 200이고, 시험 요청의 `Authorization` 머리는 `Bearer <비밀값>`이다

#### Scenario: 데몬의 환경에 프록시가 있다

- **GIVEN** 데몬의 환경 변수가 프록시를 가리킨다
- **WHEN** http 주소의 공급자에 연결한다
- **THEN** 프록시를 거치지 않고 그 주소로 바로 연결한다

### Requirement: 공급자마다 꼭 있어야 하는 것이 다르다

API는 `provider`가 `openai_compatible`이면 `base_url`을 꼭 요구하되 키는 없어도 받고, `anthropic`이면 `base_url`이 없을 때
`https://api.anthropic.com`을 쓰되 키가 없는 동안 질문을 409 `ai_not_configured`로 거절해야 한다(SHALL).

#### Scenario: 주소 없는 OpenAI 호환

- **WHEN** `provider`를 `openai_compatible`로 하고 `base_url` 없이 저장한다
- **THEN** 400 `invalid_request`다

#### Scenario: 키 없이 켠 Anthropic

- **GIVEN** `provider`가 `anthropic`이고 키를 둔 적이 없다
- **WHEN** `enabled`를 참으로 저장하고 `POST /ai/conversations`로 묻는다
- **THEN** 저장은 200이고 질문은 409 `ai_not_configured`다

### Requirement: 사설 CA는 풀리는 인증서만 받고 그것만 믿는다

API는 `ca_pem`이 64 KiB 이하이고 모든 블록이 풀리는 X.509 인증서인 PEM이 아니면 400 `invalid_request`로 거절하고, 공급자 클라이언트는
`ca_pem`이 있으면 그 CA만 믿어야 한다(SHALL).

#### Scenario: 인증서가 아닌 것이 섞였다

- **WHEN** 깨진 인증서나 `PRIVATE KEY` 블록이 섞인 묶음을 저장한다
- **THEN** 400 `invalid_request`이고 문구는 `ca_pem `으로 시작한다

#### Scenario: 다른 CA로 서명한 게이트웨이

- **WHEN** 게이트웨이의 인증서를 서명하지 않은 CA를 `ca_pem`으로 주고 연결한다
- **THEN** 연결이 실패하고 분류는 `ai_provider_unavailable`이다

### Requirement: 칸마다 형식과 범위를 본다

API는 모르는 칸이 있거나 값이 범위를 벗어난 설정을 400 `invalid_request`로 거절하고 아무것도 저장하지 않아야 한다(SHALL).

#### Scenario: 숫자의 범위

- **WHEN** `max_tokens`가 1024–64000 밖이거나 `retention_days`가 1–365 밖이거나 `limits`의 어느 값이 0이다
- **THEN** 400이다

#### Scenario: 글의 형식

- **WHEN** `model`이 비었거나 128바이트를 넘거나 빈칸을 담았거나, `api_key`가 512바이트를 넘거나 앞뒤에 빈칸이 있거나 제어 문자를 담았거나, `notice`가 2000자를 넘거나
  줄바꿈이 아닌 제어 문자를 담았다
- **THEN** 400이다

#### Scenario: 바깥에 연결할 노드가 너무 많다

- **WHEN** `egress_nodes`에 서로 다른 이름 65개를 담는다
- **THEN** 400이다

#### Scenario: 모르는 칸

- **WHEN** `{"nope": true}`를 저장한다
- **THEN** 400이고 저장된 설정은 없다

### Requirement: 정한 노드만 공급자에 연결한다

API는 `egress_nodes`에 있는 노드 이름만 받고, 비어 있지 않은데 받은 노드가 그 가운데 없으면 새 질문과 연결 시험을 그 가운데 닿는 첫 노드(이름 순)로 넘기며
하나도 닿지 않으면 503 `node_unreachable`로 답해야 한다(SHALL).

#### Scenario: 없는 노드

- **WHEN** `egress_nodes`에 없는 이름 `nope`을 적어 저장한다
- **THEN** 400 `invalid_request`다

#### Scenario: 다른 노드가 받은 요청

- **GIVEN** `egress_nodes`가 `["node2"]`다
- **WHEN** node1의 API로 연결 시험을 하고 새 대화를 시작한다
- **THEN** 두 요청 모두 node2가 공급자에 보내고, 새 대화의 `home_node`는 `node2`다

#### Scenario: 받은 노드가 목록에 있다

- **GIVEN** `egress_nodes`가 `["node1", "node2"]`다
- **WHEN** node2의 API로 연결 시험을 한다
- **THEN** 이름 순으로 node1이 앞서도 node2가 직접 공급자에 보낸다

#### Scenario: 연결할 노드가 꺼져 있다

- **GIVEN** `egress_nodes`가 `["node2"]`이고 node2가 오프라인이다
- **WHEN** node1에서 연결 시험을 한다
- **THEN** 503 `node_unreachable`이고 문구에 `node2`가 나오며, node1은 공급자에 연결하지 않는다

### Requirement: 설정을 지우면 둔 적 없는 상태로 돌아간다

API는 `DELETE /ai/settings`를 받으면 저장된 설정을 키까지 지우고 감사 기록에 `ai.settings.delete`를 남기며 204로 답해야 한다(SHALL).

#### Scenario: 지운다

- **GIVEN** 켜진 설정과 키가 저장되어 있다
- **WHEN** 지금의 `revision`을 `If-Match`로 주고 지운다
- **THEN** 204이고, `GET /ai/settings`는 `revision` 없는 꺼진 기본값이며 `GET /ai/disclosure`는 404 `ai_disabled`다
- **AND** 요청을 받은 노드에서 돌던 질문은 `cancelled`로 바로 멈추고 대화 파일은 지우지 않는다

#### Scenario: 낡은 판으로 지운다

- **WHEN** 지금과 다른 `revision`을 `If-Match`로 준다
- **THEN** 412이고 키는 그대로 있다

#### Scenario: 저장된 것이 없다

- **WHEN** 저장한 적 없는 클러스터에서 지운다
- **THEN** 204다

#### Scenario: 다시 저장한다

- **WHEN** 지운 뒤 키 없이 저장한다
- **THEN** 200이고 `has_api_key`는 `false`다

### Requirement: 연결 시험은 저장된 설정으로 작은 요청 하나를 보낸다

API는 `POST /ai/settings/test`를 받으면 도우미가 꺼져 있어도 저장된 설정으로 출력 토큰 16의 요청 하나를 보내되 답을 받기 전의 실패는 다시 시도하지 않고,
결과를 감사 기록에 남겨야 한다(SHALL).

#### Scenario: 꺼 둔 채 시험한다

- **GIVEN** `enabled`가 거짓이고 주소와 키가 저장되어 있다
- **WHEN** 시험을 부르고 공급자가 답한다
- **THEN** 200이고 `ok`는 `true`, `model`은 답한 모델, `latency_ms`는 걸린 시간이다
- **AND** 감사 설명은 `ai.settings.test ok`이고 도우미는 켜지지 않는다

#### Scenario: 키가 없다

- **GIVEN** `provider`가 `anthropic`이고 저장된 키가 없다
- **WHEN** 시험을 부른다
- **THEN** 400이고 공급자에 연결하지 않는다

#### Scenario: Ollama의 문맥 길이

- **GIVEN** `provider`가 `openai_compatible`이고 서버가 Ollama다
- **WHEN** 시험이 성공한다
- **THEN** 답의 `context_tokens`는 `GET /api/ps`가 알린 그 모델의 문맥 길이이고, 읽지 못하면 이 칸이 없다

#### Scenario: 시험의 시한

- **GIVEN** 요청을 받은 노드가 직접 공급자에 보낸다
- **WHEN** 응답 머리나 그 뒤의 첫 조각이 각각 20초 안에 오지 않거나 시도 하나가 30초를 넘는다
- **THEN** 200이고 `ok`는 `false`, `error.code`는 `ai_provider_unavailable`이다

#### Scenario: 시험은 예산에 들지 않는다

- **WHEN** 시험이 성공한 뒤 `GET /ai/usage`를 읽는다
- **THEN** 시험이 쓴 토큰은 `tokens`와 `cluster_tokens`에 없다

### Requirement: 공급자의 실패는 분류와 서버의 문구로만 알린다

API는 연결 시험이 실패하면 200으로 답하면서 `ok`를 `false`로, `error`에 분류 코드와 공급자의 HTTP 상태와 서버가 쓴 고정 문구만 담고 공급자의
응답 글은 싣지 않아야 한다(SHALL).

#### Scenario: 분류

- **WHEN** 공급자가 401, 404, 529로 답한다
- **THEN** `error.code`는 차례로 `ai_provider_auth`, `ai_provider_request`, `ai_provider_unavailable`이고 `error.status`는 그 상태다
- **AND** 공급자가 보낸 오류 종류·문구·요청 번호는 답에 없다

#### Scenario: 연결하지 못했다

- **WHEN** TLS 확인이 실패한다
- **THEN** `error.code`는 `ai_provider_unavailable`이고 `error.status` 칸이 없다

### Requirement: Anthropic 요청은 Messages API의 정해진 꼴이다

공급자 클라이언트는 `provider`가 `anthropic`이면 `{base_url}/v1/messages`에 `x-api-key`와 `anthropic-version` 머리로 저장된 `model`·`effort`를 보내고,
`server_fallback`이 켜져 있으면 대체 모델을 청해야 한다(SHALL).

#### Scenario: 시험 요청의 몸

- **GIVEN** `effort`가 `low`이고 `server_fallback`이 켜져 있다
- **WHEN** 연결 시험을 한다
- **THEN** 몸의 `model`은 저장된 모델, `max_tokens`는 16, `output_config.effort`는 `low`, `fallbacks`는 `default`다

### Requirement: OpenAI 호환 요청은 chat completions의 꼴이다

공급자 클라이언트는 `provider`가 `openai_compatible`이면 `{base_url}/chat/completions`에 대화를 chat completions의 꼴로 바꿔 보내고, 생각의 깊이와
대체 모델은 보내지 않아야 한다(SHALL).

#### Scenario: 도구를 쓰는 대화

- **WHEN** 로컬 모델에 묻고 모델이 도구를 부른다
- **THEN** 첫 요청의 `messages[0].role`은 `system`이고 도구는 `tools[].function`에 있으며 `thinking`과 `output_config` 칸이 없다
- **AND** 도구 결과는 `role`이 `tool`인 메시지로 `tool_call_id`와 함께 간다

#### Scenario: 키가 없다

- **WHEN** 키를 저장하지 않은 로컬 모델에 보낸다
- **THEN** 요청에 `Authorization` 머리가 없다

#### Scenario: 흐름이 아닌 답

- **WHEN** 서버가 흐름 대신 `Content-Type: application/json`의 답 하나를 보낸다
- **THEN** `choices[0].message`의 글과 도구 호출을 같은 답으로 읽는다

#### Scenario: 모델의 추론 글

- **WHEN** 서버가 `reasoning_content`나 `reasoning`으로 추론 글을 보낸다
- **THEN** 추론 글은 `progress` 이벤트로만 나가고, 답 글과 다음 요청의 `messages`에는 없다

#### Scenario: 도구를 더 쓰지 않고 답을 요청한다

- **WHEN** 도구 목록이 남아 있고 도구 한도 때문에 마지막 답만 요청한다
- **THEN** `tools`에는 앞과 같은 정의가 남고 `tool_choice`는 `none`이다

### Requirement: 공급자의 리다이렉트를 따르지 않는다

공급자 클라이언트는 공급자가 3xx로 답하면 따라가거나 다시 시도하지 않고 `ai_provider_request`로 끝내야 한다(SHALL).

#### Scenario: 다른 곳으로 보내는 답

- **WHEN** 공급자가 301·302·303·307·308과 다른 서버의 `Location`으로 답한다
- **THEN** 분류는 `ai_provider_request`이고, 가리킨 서버는 요청을 받지 않는다

### Requirement: 다시 시도는 버릴 답이 없을 때만 한다

공급자 클라이언트는 답을 하나도 받기 전의 429·5xx·연결 실패를 2번까지 다시 시도하고, 답을 받던 도중의 오류는 받은 것을 버리고 한 번만 다시 시도하며, 그
밖의 실패는 다시 시도하지 않아야 한다(SHALL).

#### Scenario: 기다릴 시간

- **WHEN** 공급자가 429나 5xx로 답한다
- **THEN** `retry-after`만큼 기다리고, 그 머리가 없으면 1초부터 두 배씩 기다린다
- **AND** 기다릴 시간이 30초를 넘으면 기다리지 않고 실패한다

#### Scenario: 다시 해도 소용없는 실패

- **WHEN** 공급자가 400·401·403·404로 답하거나, Anthropic이 월 지출 한도의 429로 답한다
- **THEN** 요청은 한 번뿐이다

#### Scenario: 시한

- **WHEN** 응답 머리나 그 뒤의 첫 조각이 각각 60초 안에 오지 않거나 시도 하나가 120초를 넘는다
- **THEN** 다시 시도하지 않고 `ai_provider_unavailable`로 끝난다

### Requirement: 공급자의 답에는 크기 상한이 있다

공급자 클라이언트는 시도 하나의 답이 `max_tokens` × 512바이트(적어도 256 KiB)를 넘거나 도구 입력 하나가 256 KiB를 넘거나 블록이 128개를
넘으면 다시 시도하지 않고 `ai_response_too_large`로 끝내야 한다(SHALL).

#### Scenario: 너무 긴 답

- **GIVEN** `max_tokens`가 1024다
- **WHEN** 공급자가 512 KiB를 넘는 답을 보낸다
- **THEN** 다 받지 않고 끝나며 요청은 한 번뿐이다

### Requirement: 꺼져 있으면 대화와 제안이 답하지 않는다

API는 도우미가 꺼져 있으면 `GET /ai/disclosure`·`GET /ai/usage`와 대화·제안의 요청을 404 `ai_disabled`로 거절하고 공급자에 연결하지 않으며, 자기 대화의
목록과 지우기는 받아야 한다(SHALL).

#### Scenario: 꺼진 동안의 요청

- **GIVEN** 설정을 둔 적이 없거나 `enabled`가 거짓이다
- **WHEN** 새 질문, 대화 읽기·이어 묻기·흐름·취소·보낸 자료, 제안 읽기·승인·거절, `GET /ai/usage`를 부른다
- **THEN** 모두 404 `ai_disabled`이고 공급자가 받은 요청은 없다

#### Scenario: 자기 기록을 치운다

- **GIVEN** `enabled`가 거짓이고 사용자에게 대화가 있다
- **WHEN** 사용자가 `GET /ai/conversations`로 목록을 읽고 그 대화를 지운다
- **THEN** 목록은 200이고 지우기는 204다

### Requirement: 끄면 돌던 질문도 다음 모델 호출 전에 끝난다

노드는 질문을 처리하는 동안 모델을 부를 때마다 저장된 설정을 다시 보고, 꺼졌거나 다른 노드가 받은 지우기로
없어졌으면 부르지 않고 오류 이벤트 `ai_disabled`로 그 질문을 끝내야 한다(SHALL).

#### Scenario: 질문이 도는 중에 끈다

- **GIVEN** 모델이 도구를 불러 다음 모델 호출이 남은 질문이 있다
- **WHEN** 관리자가 `enabled`를 거짓으로 저장한다
- **THEN** 이미 보낸 호출은 끝까지 받고, 다음 호출은 나가지 않으며 질문은 `ai_disabled`로 끝난다

### Requirement: 공개는 무엇이 어디로 나가는지를 답한다

API는 켜진 동안 `GET /ai/disclosure`에 `assistant.use`가 있는 사용자에게 공급자·호스트·모델, 켠 도구 묶음마다 보내는 자료, 가리기, 보존 일수, 관리자
열람, 공개 문구, 보내지 않는 것, 바깥 MCP 서버를 비밀 없이 답해야 한다(SHALL).

#### Scenario: 게이트웨이를 쓰는 클러스터

- **GIVEN** `base_url`이 `https://gw.example:8443/anthropic`이고 `admin_transcripts`가 참이다
- **WHEN** `operator`가 공개를 읽는다
- **THEN** 200이고 `host`는 `gw.example:8443`(경로는 없다), `admin_transcripts`는 `true`, `tools`의 줄마다 `sends`가 있다
- **AND** `not_sent`는 `secrets`, `console`, `disk_contents`, `backup_contents`다

#### Scenario: 권한이 없다

- **WHEN** 내장 역할 `viewer`인 사용자가 읽는다
- **THEN** 403이다

### Requirement: 웹은 공개를 확인받은 뒤에만 묻는다

웹 도우미는 이 브라우저에서 그 사용자가 지금의 공개 내용을 확인하지 않았으면 공개 대화상자를 보이고, 확인할 때까지 질문을 보내지 않아야 한다(SHALL).

#### Scenario: 처음 쓴다

- **WHEN** 공개를 확인하지 않은 사용자가 도우미를 열고 질문을 보내려 한다
- **THEN** 대화상자가 뜨고 `POST /ai/conversations`는 나가지 않는다

#### Scenario: 나가는 것이 바뀌었다

- **GIVEN** 사용자가 공개를 확인했다
- **WHEN** 호스트·모델·공급자·가리기·보존·관리자 열람·도구 묶음과 그 자료·공개 문구·바깥 MCP 서버 가운데 하나가 바뀐다
- **THEN** 다시 확인을 받는다

### Requirement: 하루 토큰 예산을 넘으면 묻지 못한다

노드는 질문을 받을 때와 모델을 부를 때마다 오늘(UTC) 쓴 토큰을 모든 노드에서 합쳐(다른 노드의 값은 30초 동안 다시 묻지 않는다), 사용자의 합이 `limits.daily_tokens_per_user` 이상이거나 클러스터의 합이
`limits.daily_tokens_cluster` 이상이면 429 `ai_budget`으로 막아야 한다(SHALL).

#### Scenario: 사용자의 예산

- **GIVEN** 사용자가 오늘 120 토큰을 썼고 `daily_tokens_per_user`가 100이다
- **WHEN** 새 질문이나 이어 묻기를 보낸다
- **THEN** 429 `ai_budget`이고 `Retry-After`는 다음 UTC 자정까지의 초이며 공급자에 보내지 않는다

#### Scenario: 클러스터의 예산

- **GIVEN** 두 사용자가 120씩 썼고 `daily_tokens_cluster`가 240이다
- **WHEN** 어느 쪽이든 묻는다
- **THEN** 429 `ai_budget`이다

#### Scenario: 질문 도중에 넘는다

- **GIVEN** `daily_tokens_per_user`가 100이고 첫 모델 호출이 120을 썼다
- **WHEN** 도구 결과로 둘째 호출을 할 차례다
- **THEN** 둘째 호출은 나가지 않고 질문은 오류 이벤트 `ai_budget`으로 끝난다

#### Scenario: 다른 노드가 답하지 않는다

- **GIVEN** node2에서 쓴 120을 node1이 읽어 두었고 `daily_tokens_per_user`가 100이다
- **WHEN** node2가 답하지 않는 동안 node1에서 묻는다
- **THEN** 마지막으로 읽은 값으로 세어 429 `ai_budget`이다

#### Scenario: 다른 노드에서 방금 썼다

- **GIVEN** node1이 node2의 사용량을 읽은 지 30초가 지나지 않았다
- **WHEN** 사용자가 그 사이에 node2에서 한도를 넘게 쓰고 node1에서 묻는다
- **THEN** node1은 앞서 읽은 값으로 세어 질문을 받는다

#### Scenario: 도는 중에 한도를 바꾼다

- **GIVEN** 다음 모델 호출이 남은 질문이 돌고 있다
- **WHEN** 관리자가 `daily_tokens_per_user`를 그 사용자가 이미 쓴 양보다 작게 저장한다
- **THEN** 도는 질문은 받을 때의 한도로 끝까지 세고, 다음 질문부터 429 `ai_budget`이다

### Requirement: 끊긴 호출과 알리지 않은 사용량도 센다

노드는 입력·캐시 쓰기·출력 토큰의 합(캐시 읽기는 뺀다)을 사용량으로 세되, 취소·오류로 끊긴 시도와 다시 시도한 호출도 더하고 글을 받았는데 공급자가 사용량을
알리지 않은 시도는 보낸 몸과 받은 글의 바이트를 3으로 나눠 어림해야 한다(SHALL).

#### Scenario: 사용량을 알리지 않는 게이트웨이

- **WHEN** 공급자가 모든 사용량을 0으로 알리며 답한다
- **THEN** 보낸 몸과 받은 글의 바이트를 3으로 나눈 만큼 센다

#### Scenario: 다시 시도한 호출

- **WHEN** 입력 100과 출력 1을 알린 시도가 답 전에 실패하고, 다음 시도가 입력 100과 출력 20으로 끝난다
- **THEN** 221을 센다

#### Scenario: 답을 받던 중에 취소한다

- **WHEN** 입력 100을 알린 호출이 글을 보내는 도중에 사용자가 취소한다
- **THEN** 입력 100과 받은 글의 어림을 센다

#### Scenario: 아무것도 받지 못한 호출

- **WHEN** 공급자가 답을 시작하기 전에 사용자가 취소한다
- **THEN** 그 호출은 0으로 센다

### Requirement: 사용량은 내 것과 클러스터의 합을 답한다

API는 켜진 동안 `GET /ai/usage`에 `assistant.use`가 있는 사용자에게 오늘(UTC) 자기가 쓴 토큰과 클러스터의 합과 두 한도를 답하고, 사용자별·노드별 표는
`cluster.admin`이 있을 때만 담아야 한다(SHALL). 노드는 보존 청소 때 90일보다 오래된 날의 사용량 기록을 지워야 한다(SHALL).

#### Scenario: 관리자가 읽는다

- **WHEN** 관리자가 360 토큰을 쓴 뒤 읽는다
- **THEN** `tokens`와 `cluster_tokens`는 360이고 `users[0].nodes`에 노드마다의 값이 있다

#### Scenario: 관리자가 아니다

- **WHEN** `operator`가 읽는다
- **THEN** 자기 `tokens`와 `cluster_tokens`는 있고 `users` 칸이 없다

#### Scenario: 답하지 않는 노드

- **GIVEN** 오늘 node2의 값을 읽은 적이 있다
- **WHEN** node2가 답하지 않는다
- **THEN** 마지막으로 읽은 값을 합에 넣고 `unreachable`에 `node2`를 적는다

#### Scenario: 오래된 사용량

- **WHEN** 노드의 보존 청소가 돌 때 90일보다 오래된 날의 사용량 기록이 있다
- **THEN** 그 노드는 그 기록을 지운다

#### Scenario: 관리자의 표

- **GIVEN** 오늘 토큰을 쓴 사용자 하나가 지워졌다
- **WHEN** 관리자가 읽는다
- **THEN** `users`는 많이 쓴 사용자부터이고, 지워진 사용자의 줄은 `name` 없이 남아 합에 든다

#### Scenario: 데몬을 다시 시작한다

- **GIVEN** 노드가 오늘 15 토큰을 적었다
- **WHEN** 데몬을 다시 시작한 뒤 읽는다
- **THEN** 그 15 토큰이 남아 있다

### Requirement: CLI는 준 것만 바꾸고 키를 인자로 받지 않는다

CLI는 `ai settings set`에서 지금 설정을 읽어 준 옵션만 바꾼 뒤 읽은 `revision`을 `If-Match`로 저장하고, API 키는 `--api-key-stdin`이나 `--api-key-file`로만
받아 출력하지 않아야 한다(SHALL).

#### Scenario: 키를 표준 입력으로 준다

- **WHEN** `ai settings set --enable --api-key-stdin`에 키 한 줄을 넣는다
- **THEN** 저장 요청의 몸에만 키가 있고 출력에는 `api key: stored`가 있다

#### Scenario: 키를 인자로 준다

- **WHEN** `--api-key`나 `--api-key-stdin=<비밀값>`처럼 명령줄에 키를 적는다
- **THEN** 명령을 풀지 못해 실패한다

#### Scenario: 빈 키

- **WHEN** `ai settings set --api-key-stdin`에 빈 줄을 넣는다
- **THEN** `the API key is empty`로 실패하고 저장 요청을 보내지 않는다

#### Scenario: 읽기 명령

- **WHEN** `ai settings show`를 실행한다
- **THEN** 키는 `stored`나 `not set`으로, 사설 CA는 `set`이나 `-`로, 등록한 바깥 MCP 서버는 이름만 보인다
- **AND** `ai usage`는 `GET /ai/usage`의 날짜, 내 것과 클러스터의 합·한도를 보이고 관리자에게는 사용자별 표도 보인다

### Requirement: CLI의 지우기는 묻고 시험의 실패는 명령의 실패다

CLI는 `ai settings delete`에서 `--yes`가 없으면 묻고 표준 입력이 터미널이 아니면 지우지 않고 실패하며, `ai settings test`는 공급자가 답하지 않으면 실패로
끝나야 한다(SHALL).

#### Scenario: 스크립트에서 지운다

- **WHEN** 터미널이 아닌 곳에서 `--yes` 없이 `ai settings delete`를 실행한다
- **THEN** `--yes`를 주라는 오류로 실패하고 지우는 요청을 보내지 않는다

#### Scenario: 지울 것이 없다

- **GIVEN** 저장된 설정이 없다
- **WHEN** `ai settings delete --yes`를 실행한다
- **THEN** 지우는 요청을 보내지 않고 `no AI assistant settings are stored; nothing to delete`를 출력한다

#### Scenario: 시험이 실패한다

- **WHEN** `ai settings test`의 답이 `ok: false`다
- **THEN** 분류 코드와 HTTP 상태를 담은 오류로 실패한다

### Requirement: 웹 설정 화면은 키를 보이지 않고 다시 묻는다

웹 화면 `/settings/ai`는 관리자에게만 설정과 오늘 사용량을 열고, 저장된 키는 있는지만 보이며, 서버가 거절할 저장(`anthropic`에서 새 키 없이 바꾼
공급자·주소·CA, 주소 없는 로컬 모델, 허용하지 않은 http)과 확인받지 않은 지우기는 보내지 않아야 한다(SHALL).

#### Scenario: 주소를 바꾼다

- **GIVEN** 키가 저장되어 있다
- **WHEN** 키를 넣지 않고 공급자 주소를 바꿔 저장을 누른다
- **THEN** 키 칸이 열리고 저장 요청은 나가지 않는다

#### Scenario: 관리자가 아니거나 업그레이드 중이다

- **WHEN** `operator`가 화면을 열거나, 관리자가 열었는데 API가 409 `cluster_upgrading`이다
- **THEN** 관리자만 바꿀 수 있다는 글이나 업그레이드 뒤에 쓸 수 있다는 글이 보이고 설정 칸은 없다

#### Scenario: 로컬 모델의 문맥이 작다

- **WHEN** 연결 시험의 `context_tokens`가 32768보다 작다
- **THEN** 문맥이 작다는 경고가 보인다

#### Scenario: 로컬 모델로 바꾼다

- **GIVEN** 모델 이름이 기본값이다
- **WHEN** 공급자를 OpenAI 호환으로 바꾸고 주소 없이, 또는 http 허용을 켜지 않고 http 주소로 저장을 누른다
- **THEN** 모델 이름이 로컬 모델의 것으로 채워지고 생각 깊이와 대체 모델 줄이 숨으며, 저장 요청은 나가지 않는다

#### Scenario: 설정을 지운다

- **GIVEN** 읽은 설정의 `revision`이 7이다
- **WHEN** 설정 지우기를 누르고 대화상자에서 확인한다
- **THEN** 확인한 뒤에만 `If-Match: 7`로 `DELETE /ai/settings`를 보낸다
- **AND** 저장된 설정이 없으면 지우기 단추가 없다

#### Scenario: 오늘 사용량

- **WHEN** 관리자가 화면을 연다
- **THEN** 클러스터의 합과 한도, 사용자마다의 토큰과 노드별 값이 많이 쓴 순서로 보이고, `unreachable`이 있으면 그 노드 이름과 합이 모자랄 수 있다는 글이 보인다
- **AND** 도우미가 꺼져 있으면 오류가 아니라 켜면 보인다는 안내가 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 설정은 클러스터 관리자만 다룬다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-types/src/authz.rs::is_account_kind` | `crates/orbivisor-api/tests/ai_settings.rs::who_can_read_settings_and_disclosure`, `crates/orbivisor-api/tests/ai_settings.rs::deleting_the_settings_removes_the_key_from_the_cluster`, `crates/orbivisor-api/tests/ai_client.rs::the_settings_test_sends_one_small_request` | 시험 |
| 모든 노드가 그 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/ai/api.rs::put_ai_settings`, `crates/orbivisor-api/src/ai/api.rs::ready` | `crates/orbivisor-api/tests/ai_settings.rs::endpoints_wait_for_every_node`, `crates/orbivisor-api/tests/ai_openai.rs::settings_rules_for_local_models`, `crates/orbivisor-api/tests/ai_settings.rs::the_logs_group_is_off_by_default_and_waits_for_every_node`, `crates/orbivisor-api/tests/ai_mcp_server.rs::a_mixed_cluster_cannot_turn_it_on`, `crates/orbivisor-api/tests/ai_mcp_client.rs::settings_rules_and_the_connection_test`, `crates/orbivisor-api/tests/ai_chat.rs::nothing_runs_while_disabled_or_upgrading`, `crates/orbivisor-api/tests/ai_client.rs::the_settings_test_works_while_disabled_and_never_connects_from_a_non_egress_node` | 시험 |
| 둔 적 없는 설정은 꺼진 기본값이다 | `crates/orbivisor-api/src/ai/api.rs::view`, `crates/orbivisor-types/src/ai.rs::AiAssistantSpec::default` | `crates/orbivisor-api/tests/ai_settings.rs::the_api_key_is_write_only`, `crates/orbivisor-api/tests/ai_settings.rs::the_logs_group_is_off_by_default_and_waits_for_every_node`, `crates/orbivisor-types/src/ai.rs::tests::kind_and_defaults` | 시험 |
| 저장은 설정 전체를 바꾼다 | `crates/orbivisor-api/src/ai/api.rs::put_ai_settings`, `crates/orbivisor-api/src/ai/api.rs::settings_of` | `crates/orbivisor-api/tests/ai_settings.rs::the_api_key_is_write_only` | 시험 |
| 저장한 비밀은 되돌아 나오지 않는다 | `crates/orbivisor-types/src/ai.rs::AiSettingsView::new`, `crates/orbivisor-types/src/ai.rs::redact_json`, `crates/orbivisor-api/src/watch.rs::redact`, `crates/orbivisor-types/src/history.rs::secret_paths` | `crates/orbivisor-api/tests/ai_settings.rs::the_api_key_is_write_only`, `crates/orbivisor-types/src/ai.rs::tests::the_api_key_never_shows_in_debug_views_or_redacted_json`, `crates/orbivisor-api/tests/ai_mcp_client.rs::settings_rules_and_the_connection_test` | 시험 |
| 저장된 키는 새 주소로 따라가지 않는다 | `crates/orbivisor-api/src/ai/api.rs::settings_of`, `crates/orbivisor-api/src/ai/api.rs::endpoint` | `crates/orbivisor-api/tests/ai_settings.rs::repointing_the_provider_needs_the_key_again`, `crates/orbivisor-api/tests/ai_openai.rs::settings_rules_for_local_models`, `crates/orbivisor-api/tests/ai_settings.rs::the_api_key_is_write_only` | 시험 |
| 공급자 주소는 https이거나 허락한 가까운 http다 | `crates/orbivisor-types/src/ai.rs::check_endpoint`, `crates/orbivisor-types/src/ai.rs::http_host_kind` | `crates/orbivisor-api/tests/ai_openai.rs::settings_rules_for_local_models`, `crates/orbivisor-types/src/ai.rs::tests::http_is_only_for_loopback_and_private_addresses` | 시험 |
| http로는 루프백에만 키를 보낸다 | `crates/orbivisor-types/src/ai.rs::AiAssistantSpec::validate`, `crates/orbivisor-api/src/ai/openai.rs::key_may_go_to`, `crates/orbivisor-api/src/ai/client.rs::AnthropicClient::new`, `crates/orbivisor-api/src/ai/client.rs::http_client` | `crates/orbivisor-api/tests/ai_openai.rs::settings_rules_for_local_models`, `crates/orbivisor-api/src/ai/openai.rs::the_key_is_not_sent_over_http_off_loopback` | 시험 |
| 공급자마다 꼭 있어야 하는 것이 다르다 | `crates/orbivisor-types/src/ai.rs::AiAssistantSpec::validate`, `crates/orbivisor-types/src/ai.rs::AiAssistantSpec::needs_api_key`, `crates/orbivisor-api/src/ai/service.rs::AiService::ask` | `crates/orbivisor-api/tests/ai_openai.rs::settings_rules_for_local_models`, `crates/orbivisor-api/tests/ai_chat.rs::nothing_runs_while_disabled_or_upgrading` | 시험 |
| 사설 CA는 풀리는 인증서만 받고 그것만 믿는다 | `crates/orbivisor-api/src/ai/client.rs::check_ca_pem`, `crates/orbivisor-api/src/ai/client.rs::http_client` | `crates/orbivisor-api/tests/ai_settings.rs::ca_pem_must_be_real_certificates`, `crates/orbivisor-api/tests/ai_client.rs::the_gateway_ca_must_be_trusted` | 시험 |
| 칸마다 형식과 범위를 본다 | `crates/orbivisor-types/src/ai.rs::AiAssistantSpec::validate`, `crates/orbivisor-types/src/ai.rs::AiLimits::validate` | `crates/orbivisor-api/tests/ai_settings.rs::bad_settings_are_rejected`, `crates/orbivisor-types/src/ai.rs::tests::validation` | 시험 |
| 정한 노드만 공급자에 연결한다 | `crates/orbivisor-api/src/ai/api.rs::egress_here`, `crates/orbivisor-api/src/ai/api.rs::forward_to_egress`, `crates/orbivisor-api/src/ai/api.rs::settings_of`, `crates/orbivisor-api/src/ai/service.rs::peer_nodes` | `crates/orbivisor-api/tests/two_nodes.rs::ai_questions_are_handed_to_an_egress_node`, `crates/orbivisor-api/tests/ai_client.rs::the_settings_test_works_while_disabled_and_never_connects_from_a_non_egress_node`, `crates/orbivisor-api/tests/ai_settings.rs::bad_settings_are_rejected` | 시험 |
| 설정을 지우면 둔 적 없는 상태로 돌아간다 | `crates/orbivisor-api/src/ai/api.rs::delete_ai_settings`, `crates/orbivisor-api/src/ai/service.rs::AiService::cancel_all` | `crates/orbivisor-api/tests/ai_settings.rs::deleting_the_settings_removes_the_key_from_the_cluster` | 시험 |
| 연결 시험은 저장된 설정으로 작은 요청 하나를 보낸다 | `crates/orbivisor-api/src/ai/api.rs::test_ai_settings`, `crates/orbivisor-api/src/ai/api.rs::run_settings_test`, `crates/orbivisor-api/src/ai/openai.rs::ollama_context` | `crates/orbivisor-api/tests/ai_client.rs::the_settings_test_works_while_disabled_and_never_connects_from_a_non_egress_node`, `crates/orbivisor-api/tests/ai_client.rs::the_settings_test_needs_a_stored_key`, `crates/orbivisor-api/tests/ai_client.rs::the_settings_test_sends_one_small_request`, `crates/orbivisor-api/tests/ai_openai.rs::a_local_model_answers_through_tools` | 시험 |
| 공급자의 실패는 분류와 서버의 문구로만 알린다 | `crates/orbivisor-api/src/ai/api.rs::provider_error`, `crates/orbivisor-api/src/ai/client.rs::ModelError::code`, `crates/orbivisor-api/src/ai/client.rs::ModelError::summary` | `crates/orbivisor-api/tests/ai_client.rs::the_settings_test_sends_one_small_request` | 시험 |
| Anthropic 요청은 Messages API의 정해진 꼴이다 | `crates/orbivisor-api/src/ai/client.rs::request_body`, `crates/orbivisor-api/src/ai/client.rs::AnthropicClient::attempt` | `crates/orbivisor-api/tests/ai_client.rs::the_settings_test_sends_one_small_request`, `crates/orbivisor-api/tests/ai_client.rs::headers_and_body_are_exactly_what_the_api_takes` | 시험 (실기 미확인) |
| OpenAI 호환 요청은 chat completions의 꼴이다 | `crates/orbivisor-api/src/ai/openai.rs::chat_body`, `crates/orbivisor-api/src/ai/openai.rs::OpenAiClient::attempt`, `crates/orbivisor-api/src/ai/openai.rs::Assembler::on_data`, `crates/orbivisor-api/src/ai/turn.rs::CallStream` | `crates/orbivisor-api/tests/ai_openai.rs::a_local_model_answers_through_tools`, `crates/orbivisor-api/src/ai/openai.rs::history_is_converted_to_chat_messages`, `crates/orbivisor-api/src/ai/openai.rs::a_text_stream_is_assembled`, `crates/orbivisor-api/src/ai/openai.rs::stop_reasons_and_broken_streams` | 시험 |
| 공급자의 리다이렉트를 따르지 않는다 | `crates/orbivisor-api/src/ai/client.rs::http_client`, `crates/orbivisor-api/src/ai/client.rs::classify` | `crates/orbivisor-api/tests/ai_client.rs::a_redirect_is_not_followed_and_the_key_stays_home` | 시험 |
| 다시 시도는 버릴 답이 없을 때만 한다 | `crates/orbivisor-api/src/ai/client.rs::with_retries`, `crates/orbivisor-api/src/ai/client.rs::ClientConfig::default` | `crates/orbivisor-api/tests/ai_client.rs::retries_happen_before_any_content_and_honour_retry_after`, `crates/orbivisor-api/tests/ai_client.rs::a_midstream_error_is_retried_once_after_discarding`, `crates/orbivisor-api/tests/ai_client.rs::errors_that_a_retry_cannot_fix_are_not_retried`, `crates/orbivisor-api/tests/ai_client.rs::slow_answers_time_out`, `crates/orbivisor-api/tests/ai_openai.rs::retries_and_errors` | 시험 |
| 공급자의 답에는 크기 상한이 있다 | `crates/orbivisor-api/src/ai/client.rs::response_cap`, `crates/orbivisor-api/src/ai/client.rs::Assembler::on_event`, `crates/orbivisor-api/src/ai/openai.rs::Assembler::tool_delta` | `crates/orbivisor-api/tests/ai_client.rs::oversized_answers_fail_without_a_retry` | 시험 |
| 꺼져 있으면 대화와 제안이 답하지 않는다 | `crates/orbivisor-api/src/ai/service.rs::enabled_spec`, `crates/orbivisor-api/src/ai/api.rs::ready`, `crates/orbivisor-api/src/ai/service.rs::AiService::local_call` | `crates/orbivisor-api/tests/ai_chat.rs::nothing_runs_while_disabled_or_upgrading`, `crates/orbivisor-api/tests/ai_chat.rs::many_conversations_stay_bounded_and_can_be_deleted_while_disabled` | 시험 |
| 끄면 돌던 질문도 다음 모델 호출 전에 끝난다 | `crates/orbivisor-api/src/ai/turn.rs::run` | — | 코드 |
| 공개는 무엇이 어디로 나가는지를 답한다 | `crates/orbivisor-api/src/ai/api.rs::get_ai_disclosure`, `crates/orbivisor-types/src/ai.rs::AiDisclosure::new`, `crates/orbivisor-types/src/ai.rs::AiToolGroup::sends` | `crates/orbivisor-api/tests/ai_settings.rs::who_can_read_settings_and_disclosure`, `crates/orbivisor-types/src/ai.rs::tests::disclosure_names_the_host_and_tools`, `crates/orbivisor-types/src/ai.rs::tests::disclosure_names_external_mcp_servers` | 시험 |
| 웹은 공개를 확인받은 뒤에만 묻는다 | `web/src/assistant/Disclosure.tsx::disclosureMark`, `web/src/assistant/Disclosure.tsx::isAcknowledged`, `web/src/assistant/AssistantDrawer.tsx::AssistantDrawer` | `web/src/assistant/AssistantDrawer.test.tsx` | 시험 |
| 하루 토큰 예산을 넘으면 묻지 못한다 | `crates/orbivisor-api/src/ai/service.rs::AiService::check_budget`, `crates/orbivisor-api/src/ai/service.rs::until_utc_midnight`, `crates/orbivisor-api/src/ai/turn.rs::run`, `crates/orbivisor-api/src/ai/service.rs::AiService::peer_usage`, `crates/orbivisor-api/src/ai/service.rs::AiService::ask` | `crates/orbivisor-api/tests/ai_chat.rs::budgets_and_busy_limits_answer_429_and_cancel_stops_a_turn`, `crates/orbivisor-api/tests/ai_chat.rs::interrupted_calls_are_charged_and_the_budget_is_checked_before_every_call`, `crates/orbivisor-api/tests/two_nodes.rs::ai_unreachable_nodes_keep_their_last_usage_and_may_hold_a_conversation`, `crates/orbivisor-api/tests/two_nodes.rs::ai_works_across_three_nodes_with_an_egress_node` | 시험 |
| 끊긴 호출과 알리지 않은 사용량도 센다 | `crates/orbivisor-api/src/ai/turn.rs::Meter`, `crates/orbivisor-types/src/ai.rs::AiUsage::counted` | `crates/orbivisor-api/tests/ai_chat.rs::usage_is_estimated_when_unreported_and_early_retries_are_charged`, `crates/orbivisor-api/tests/ai_chat.rs::interrupted_calls_are_charged_and_the_budget_is_checked_before_every_call`, `crates/orbivisor-api/tests/ai_chat.rs::budgets_and_busy_limits_answer_429_and_cancel_stops_a_turn`, `crates/orbivisor-api/src/ai/client.rs::a_stream_is_assembled_into_blocks` | 시험 |
| 사용량은 내 것과 클러스터의 합을 답한다 | `crates/orbivisor-api/src/ai/api.rs::get_ai_usage`, `crates/orbivisor-api/src/ai/service.rs::AiService::usage_by_node`, `crates/orbivisor-api/src/ai/store.rs::UsageBook`, `crates/orbivisor-api/src/ai/store.rs::USAGE_DAYS` | `crates/orbivisor-api/src/ai/store.rs::the_sweep_removes_old_conversations_deleted_users_and_old_usage`, `crates/orbivisor-api/tests/ai_chat.rs::budgets_and_busy_limits_answer_429_and_cancel_stops_a_turn`, `crates/orbivisor-api/tests/two_nodes.rs::ai_unreachable_nodes_keep_their_last_usage_and_may_hold_a_conversation`, `crates/orbivisor-api/src/ai/store.rs::usage_adds_up_per_user_and_day` | 시험 |
| CLI는 준 것만 바꾸고 키를 인자로 받지 않는다 | `crates/orbivisorctl/src/ask.rs::settings_set`, `crates/orbivisorctl/src/ask.rs::settings_body`, `crates/orbivisorctl/src/ask.rs::read_key` | `crates/orbivisorctl/src/ask.rs::settings_set_sends_the_key_and_never_prints_it`, `crates/orbivisorctl/src/ask.rs::the_api_key_comes_from_stdin_or_a_file_never_from_argv`, `crates/orbivisorctl/src/ask.rs::settings_show_and_test`, `crates/orbivisorctl/src/ask.rs::conversations_proposals_and_usage` | 시험 |
| CLI의 지우기는 묻고 시험의 실패는 명령의 실패다 | `crates/orbivisorctl/src/ask.rs::settings_delete`, `crates/orbivisorctl/src/ask.rs::confirm_from`, `crates/orbivisorctl/src/ask.rs::settings_test` | `crates/orbivisorctl/src/ask.rs::settings_delete_asks_and_sends_the_revision`, `crates/orbivisorctl/src/ask.rs::settings_show_and_test` | 시험 |
| 웹 설정 화면은 키를 보이지 않고 다시 묻는다 | `web/src/assistant/AiSettingsPage.tsx::Form`, `web/src/assistant/AiSettingsPage.tsx::AiSettingsPage`, `web/src/assistant/AiSettingsPage.tsx::UsageCard` | `web/src/assistant/AiSettingsPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-02-ai-ops-design.md` §3과 계획 84가 설정·공개·연결 시험·예산을 만들었다. 설정 지우기와 끊긴 호출의 셈은 같은 설계
    §13.3(리뷰 2)에서 더해졌다.
  - 설계 `docs/superpowers/specs/2026-12-18-plan125-local-llm-mcp-design.md`와 계획 125가 OpenAI 호환 공급자와 `allow_http`를 더해 "https만"을 풀었다.
- **실기 확인**: 계획 84(`docs/superpowers/plans/2026-12-02-plan84-ai-ops.md`)는 실험실을 대본 서버로 돌렸고 "진짜 키 확인"을 선택으로 남겼다.
  `docs/superpowers/plans/2026-12-04-remaining-work.md`도 이를 남은 일로 적었으므로 Anthropic 요청의 꼴에 `(실기 미확인)`을 붙였다. OpenAI 호환은
  `docs/superpowers/plans/2026-12-18-plan125-local-llm-mcp.md`의 실측 절이 진짜 로컬 모델로 확인했다고 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/assistant.md` 켜기의 표 — 도구 묶음의 기본은 "감사 로그 빼고 모두"다(설계 §3도 같다) — 코드는 로그 묶음 `logs`도 뺀다. 같은 안내서의 나가는
    자료 표는 `logs`를 "기본 꺼짐"으로 적어 맞다.
  - 같은 표 — 꺼져 있으면 `/ai/*`는 404이고 "어떤 노드도 바깥에 연결하지 않는다" — 설정 끝점과 자기 대화의 목록·지우기는 답하고, 연결 시험은 꺼져 있어도
    공급자에 연결한다(같은 절의 뒤쪽 글은 맞게 적었다). 바깥 MCP 서버의 시험 `POST /ai/mcp-servers/test`도 꺼진 채 바깥에 연결한다.
  - 같은 안내서의 로컬 모델 — "공급자·주소를 바꿀 때" 새 키가 없으면 저장된 키가 지워진다 — `ca_pem`만 바꿔도 지워진다.
  - 같은 안내서의 오류 코드 표 — `ai_provider_auth`는 401·403이다 — 402도 같은 분류다.
  - `PUT /ai/settings`의 API 설명 — 키를 다시 줘야 하는 때로 `base_url`과 `ca_pem`만 든다 — `provider`를 바꿀 때도 같다.
  - 같은 API 설명 — 새 값이 요구하는 기능으로 `ai-assistant`·`ai-openai-compatible`·`ai-mcp-server`만 든다 — `mcp_servers`·`mcp_secrets`는 `ai-mcp-client`를, 묶음
    `logs`는 `ai-log-tools`를 요구한다.
  - 같은 안내서의 나가는 자료 표와 설계 §5.1 — 묶음 `topology`의 도구는 `topology`이고 나가는 자료는 랙·스위치 포트·링크·본딩이다 — 이 묶음의 도구 `flows`(계획 89)가 흐름
    기록의 상대·포트·판정과 보안 그룹 규칙의 맞은 수도 보낸다.
  - 같은 안내서의 로컬 모델 — 추론 글은 "기록에 남지 않는다" — 모델에 다시 보내는 기록에는 없지만, `progress` 이벤트로 대화 파일에 적혀 대화를 다시 읽을 때 나온다.
  - CLI `ai settings set --limit`의 도움말 — 한도 일곱을 든다 — `max_conversations_per_user`도 받는다.
  - CLI `ai usage`의 경고 — 답하지 않는 노드의 것은 빠졌다(`what they hold is left out`) — 서버는 마지막으로 읽은 값을 합에 넣는다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 저장은 설정 전체를 바꾼다: "빈 글은 없음과 같다"와 `egress_nodes`의 정렬.
  - 저장한 비밀은 되돌아 나오지 않는다: `mcp_secrets`의 변경 구독(응답·이력·감사는 시험이 있다).
  - http로는 루프백에만 키를 보낸다: 프록시를 거치지 않는 것.
  - 사설 CA는 풀리는 인증서만 받고 그것만 믿는다: 64 KiB 상한.
  - 칸마다 형식과 범위를 본다: 바이트 상한(`model` 128, `api_key` 512), `api_key` 앞뒤의 빈칸, `egress_nodes` 65개. 모르는 칸은 시험이 4xx인지만 보고, 400은 코드로 확인했다.
  - 정한 노드만 공급자에 연결한다: 받은 노드가 목록에 없고 여럿이 닿을 때 이름 순으로 고르는 것, 이름이 뒤인 노드가 받아 직접 보내는 것, 온라인으로 적힌 노드가 답하지 않는 경우(이때도
    503 `node_unreachable`이지만 문구에 노드 이름이 없다).
  - 설정을 지우면 둔 적 없는 상태로 돌아간다: 돌던 질문이 멈추는 것과 대화 파일이 남는 것.
  - 연결 시험은 저장된 설정으로 작은 요청 하나를 보낸다: 시한(20초·30초)과 시험이 쓴 토큰을 세지 않는 것.
  - OpenAI 호환 요청은 chat completions의 꼴이다: "흐름이 아닌 답"을 클라이언트가 머리로 가려 읽는 길(조립은 시험이 있다)과 추론 글이 다음 요청에 없는 것(조립한 답에 없는 것은 시험이 있다).
  - 다시 시도는 버릴 답이 없을 때만 한다: 기본값(2번, 1초, 30초, 60초, 120초). 시험은 짧은 값을 넣어 돈다.
  - 웹은 공개를 확인받은 뒤에만 묻는다: 호스트·묶음의 자료 글·바깥 MCP 서버 말고 모델·공급자·가리기·보존·관리자 열람·공개 문구가 바뀐 경우.
  - 하루 토큰 예산을 넘으면 묻지 못한다: "다른 노드에서 방금 썼다"(30초)와 "도는 중에 한도를 바꾼다".
  - 사용량은 내 것과 클러스터의 합을 답한다: 서버가 많이 쓴 순서로 두는 것과 지워진 사용자의 줄에 `name`이 없는 것(화면의 순서와 표시는 웹 시험이 있다).
  - CLI는 준 것만 바꾸고 키를 인자로 받지 않는다: "읽기 명령"에서 CA가 있을 때의 `set`과 등록한 바깥 MCP 서버의 이름만 보이는 것.
  - 웹 설정 화면은 키를 보이지 않고 다시 묻는다: 꺼져 있을 때 사용량 자리의 안내.
- **다루지 않는 것**:
  - 대화의 규칙(동시 질문 수, 새 대화의 빠르기, `max_conversations_per_user`, 이어 묻기의 크기 한도, 설정이 바뀐 대화의 409 `ai_settings_changed`, 보존 청소, 남의 대화
    열람), 권한 `assistant.use`와 기능 `ai-assistant`의 뜻 — `ai-chat`
  - 도구 묶음마다의 도구와 가리기의 방법, 질문 하나의 호출·도구·문맥·결과 크기의 한도, 기능 `ai-log-tools`의 뜻 — `ai-tools`
  - 제안의 상태와 승인 — `ai-proposals`
  - MCP 서버의 규칙(`mcp_server`로 따로 켜고, 도우미가 꺼져 있어도 읽기 도구를 답하는 것 포함), 그것을 켜는 웹의 스위치와 끝점 주소 줄과 CLI `--mcp-server`, 바깥 MCP 서버의 등록(이름·주소·머리·허용 도구·비밀을 두고 지우는 규칙)과 그 시험,
    기능 `ai-mcp-server`·`ai-mcp-client`와 그것을 모르는 노드가 있을 때의 409 — `ai-mcp`
  - 화면의 "요약·원인 추정" 단추와 원인 찾기 — `diagnose`, 로그 줄을 읽고 가리는 규칙 — `system-logs`
  - 변경 구독의 공통 규칙 — `watch-stream`, 이력과 되돌리기 — `config-history`, 감사 줄의 공통 칸 — `audit-recording`. 이 종류는 매니페스트로 다루지 않는다 —
    적용은 `declarative-apply`, 내보내기는 `manifest-export`
  - 역할과 권한의 셈 — `permissions`·`effective-permissions`, 섞인 판의 공통 규칙 — `version-compat`, 웹 설정 화면의 저장 막대 — `settings-ui`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 꺼진 노드의 사용량이 알림 없이 0으로 세일 수 있다. 지금 동작 — 물어볼 노드의 목록에서 오프라인 노드를 빼므로, 오늘 그 노드의 값을 읽은 적이 없는
    노드(다시 시작한 뒤 등)는 그 사용량을 0으로 세고 `unreachable`에도 적지 않는다. `GET /ai/usage`의 합이 모자란 것을 알 수 없다. 의심하는
    까닭 — 설계 §13.1은 읽은 적이 없으면 0으로 세고 통과시키되(여기까지는 의도다) `unreachable`로 알린다고 적었고, 안내서도 `ai usage`가 알린다고 한다. 앵커 —
    `crates/orbivisor-api/src/ai/service.rs::peer_nodes`, `crates/orbivisor-api/src/ai/service.rs::AiService::usage_by_node`.
  - 결함 의심: 저장된 설정이 없으면 저장이 `If-Match`를 보지 않는다. 지금 동작 — 다른 관리자가 설정을 지운 뒤 옛 `revision`을 `If-Match`로 준 저장은 412가 아니라 새
    설정을 만든다. 지운 설정이 키 없이 되살아난다. 의심하는 까닭 — 저장된 것이 있을 때는 같은 머리로 412이고, CLI와 웹은 읽은 판을 지키려고 이 머리를 보낸다. 같은 저장소의 클러스터 설정은 저장된 것이 없으면 판을
    0으로 보고 다른 `If-Match`를 412로 거절한다(`crates/orbivisor-api/src/settings.rs::write`). 앵커 — `crates/orbivisor-api/src/ai/api.rs::put_ai_settings`.
  - 결함 의심: 도구 호출만 받은 답은 사용량을 알리지 않으면 0으로 센다. 지금 동작 — 어림은 글이나 생각을 하나라도 받은 시도에만 하고 도구 입력은 받은 글로 치지 않으므로, 사용량을
    알리지 않는 게이트웨이가 글 없이 도구만 부르면 보낸 몸까지 0이다. 의심하는 까닭 — 설계 §13.3은 "아무것도 받지 못한 호출"만 0이라 하고, 안내서는 "예산이 0으로 새지 않는다"고 한다.
    앵커 — `crates/orbivisor-api/src/ai/turn.rs::Meter`.
  - 결함 의심: 다른 노드로 넘긴 연결 시험이 10초에 끊긴다. 지금 동작 — 시험은 첫 조각 20초·전체 30초를 기다리게 되어 있지만 넘기는 호출의 시한은 10초라, 공급자가 10초 넘게 늦으면(로컬
    모델을 처음 올릴 때 등) 시험 결과 대신 503 `node_unreachable`이 나온다. 목록에 다음 노드가 있으면 거기로도 같은 시험을 보내고, 감사 설명에 결과가 남지 않는다. 의심하는 까닭 — 같은
    설정도 정한 노드에서 부르면 결과가 나오고, API 설명은 공급자가 답하지 않아도 200이라고 한다. 앵커 — `crates/orbivisor-api/src/ai/service.rs::PEER_TIMEOUT`,
    `crates/orbivisor-api/src/ai/api.rs::forward_to_egress`, `crates/orbivisor-api/src/ai/api.rs::run_settings_test`.
  - 결함 의심: 없어진 노드가 `egress_nodes`에 남으면 그 이름을 빼지 않은 모든 저장이 400이다. 지금 동작 — 저장할 때마다 이름이 있는지 보는데 노드를 없앨 때 이 칸을 고치는 코드가 없어,
    도우미를 끄는 저장(`ai settings set --disable`)도 막힌다. 의심하는 까닭 — 바꾸지 않은 칸 때문에 급히 끄는 길이 막히고, 문서는 이 경우를 적지 않았다(이름을 함께 빼거나 설정을
    지우면 된다). 앵커 — `crates/orbivisor-api/src/ai/api.rs::settings_of`.
  - 결함 의심: 위트니스를 `egress_nodes`로 받는다. 지금 동작 — 저장은 노드가 있는지만 보지만 넘길 노드를 고를 때는 위트니스를 빼므로, 위트니스만 적으면 저장은 200이고 다른 노드가 받은 새 질문과
    시험은 늘 503이다(이어 묻기는 409 `ai_egress_node`). 의심하는 까닭 — 쓸 수 없는 값을 저장할 때 알리지 않는다. 앵커 — `crates/orbivisor-api/src/ai/api.rs::settings_of`,
    `crates/orbivisor-api/src/ai/service.rs::peer_nodes`.
  - 결함 의심: 공개가 흐름 기록을 알리지 않는다. 지금 동작 — 기본으로 켜진 묶음 `topology`의 도구 `flows`가 흐름 기록의 상대·포트·판정을 공급자에 보내는데(묻는 사람이 볼 수 있는 VM의 것만,
    IP 가리기는 적용된다), `GET /ai/disclosure`의 `sends`와 웹의 묶음 설명에는 랙·스위치 포트·링크·본딩만 있다. 의심하는 까닭 — 공개는 묶음마다 보내는 자료를 알리는 것이고, 묶음
    `logs`는 로그 줄을 밝힌다. 앵커 — `crates/orbivisor-types/src/ai.rs::AiToolGroup::sends`, `crates/orbivisor-api/src/ai/tools/exec.rs::flows`.
  - 저장된 것과 같은 값의 저장은 낡은 `If-Match`여도 200이다(쓰지 않으므로). 클러스터 설정은 같은 값이어도 판을 먼저 본다. 의도인지는 정하지 못했다. 앵커 — `crates/orbivisor-api/src/ai/api.rs::put_ai_settings`.
  - 설정을 지우면 대화 보존이 기본 30일로 돌아가, 더 길게 두었던 클러스터에서는 다음 청소가 30일 넘은 대화를 지운다. 안내서는 대화 파일이 "그대로 남는다"며 보존 기간
    뒤에 지워진다고만 적고, 설계 §13.3은 지우기를 둔 적 없는 상태와 같다고 적어 의도로 볼 여지가 있다. 앵커 — `crates/orbivisor-api/src/ai/service.rs::AiService::sweep_at`(청소의 주인은 `ai-chat`).
