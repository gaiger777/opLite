# ai-chat

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 automation · 계보 계획 84, 125, 201 · 안내서 `docs/guide/assistant.md#묻기-웹cli`

## Purpose

AI 도우미는 운영자가 사람 말로 물으면 클러스터의 지표·경보·작업·구성을 묻는 사람의 권한으로 읽어 근거를 단 답을 낸다. 대화는 답한 노드의
파일에 남고 그 주인만 다시 본다. 웹의 서랍과 CLI의 `ask`로 쓴다. 모델이 부르는 도구와 모델에 보내기 전의 가리기는 `ai-tools`가
정한다. 바꾸는 일은 제안까지만 한다.

## Requirements

### Requirement: 권한과 기능이 있어야 대화를 쓴다

API는 `/ai/conversations` 아래의 요청을 루트에서 `assistant.use`를 가진 사용자에게만 받고, 기능 `ai-assistant`를 알리지 않은 노드가 하나라도 있으면
409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 내장 역할

- **WHEN** 내장 역할의 사용자가 `GET /ai/conversations`를 부른다
- **THEN** `admin`과 `operator`는 200이고 `viewer`는 403이다
- **AND** 로그인하지 않은 요청은 401이다

#### Scenario: 옛 노드가 섞였다

- **GIVEN** `ai-assistant`를 알리지 않은 노드가 하나 있다
- **WHEN** 관리자가 목록·새 질문·보기·지우기·이어 묻기·흐름·취소·보낸 자료를 부른다
- **THEN** 모두 409 `cluster_upgrading`이고 공급자에 나간 요청은 없다

#### Scenario: 권한이 없는 웹 사용자

- **WHEN** `assistant.use`가 없는 사용자가 웹을 연다
- **THEN** 머리줄의 도우미 단추와 VM·노드 메뉴의 "AI에게 묻기"가 없고 단축키로도 열리지 않는다

### Requirement: 질문을 받으면 바로 202로 답하고 뒤에서 처리한다

API는 `POST /ai/conversations`가 앞뒤 빈칸을 뺀 1–8000자의 질문을 담고 있으면 새 대화의 `id`와 `turn` 1을 202로 답하고 답은 뒤에서 만들며, 질문이나 맥락이 틀리면
400으로 거절해야 한다(SHALL).

#### Scenario: 새 질문

- **WHEN** `{"question": "왜 클러스터가 느려?"}`로 `POST /ai/conversations`를 부른다
- **THEN** 202이고 `turn`은 1이다
- **AND** 끝난 뒤 `GET /ai/conversations/{id}`는 `running`이 거짓이고, 제목은 질문의 앞 80자이며, 이벤트는 `turn_start`·`user`로 시작해 `turn_end`로 끝난다

#### Scenario: 모델이 받는 맥락

- **GIVEN** 이름 `admin`인 관리자가 가리기를 모두 끈 채 묻는다
- **WHEN** 모델에 첫 요청이 나간다
- **THEN** 질문 앞에 묻는 사람과 역할, 시각, 클러스터 이름과 노드 수가 붙고 시스템 프롬프트에는 그런 값이 없다
- **AND** 질문에 한글이 있으면 답할 언어가 한국어라는 줄이 붙는다

#### Scenario: 틀린 질문

- **WHEN** 빈칸뿐인 질문, 8001자인 질문, `context.kind`가 `VM!`인 질문을 보낸다
- **THEN** 모두 400이다

### Requirement: 이어 묻기는 시작할 때의 설정과 크기 안에서만 된다

API는 `POST /ai/conversations/{id}/messages`를 받으면 앞의 기록에 이어 답하되, 대화를 시작한 뒤 모델에 보내는 꼴을 정하는 설정이 바뀌었으면 409 `ai_settings_changed`로,
대화가 `limits.max_context_tokens`에 이르렀으면 409 `ai_conversation_full`로 거절해야 한다(SHALL).

#### Scenario: 이어 묻는다

- **GIVEN** 도구를 부르고 답한 차례 하나가 있는 대화다
- **WHEN** `{"text": "더 있어?"}`로 이어 묻는다
- **THEN** 202이고 `turn`은 2이며, 모델은 앞 차례의 메시지를 바뀌지 않은 채로 받고 그 뒤에 새 질문을 받는다

#### Scenario: 관리자가 도구 묶음을 바꿨다

- **GIVEN** 대화를 시작한 뒤 관리자가 `tools`를 `["inventory"]`로 저장했다
- **WHEN** 그 대화에 이어 묻는다
- **THEN** 409 `ai_settings_changed`이고 공급자에 보내지 않으며, 대화를 읽는 것은 200이다
- **AND** 공급자·모델·`effort`·`max_tokens`·`server_fallback`·가리기를 바꿔도 같다

#### Scenario: 관리자가 바깥 MCP 서버를 바꿨다

- **GIVEN** 대화를 시작한 뒤 관리자가 `mcp_servers`에 서버를 더하거나 빼거나, 등록한 서버의 주소·머리 이름·허용 도구를 바꿨다
- **WHEN** 그 대화에 이어 묻는다
- **THEN** 409 `ai_settings_changed`다
- **AND** 그 서버의 비밀(`mcp_secrets`)만 바꿨으면 이어 물을 수 있다

#### Scenario: 요청의 꼴과 관계없는 설정을 바꿨다

- **WHEN** 관리자가 `limits`만 바꾼 뒤 이어 묻는다
- **THEN** 202이고 새 한도로 답한다
- **AND** API 키·`base_url`·`ca_pem`·`egress_nodes`·`notice`·`retention_days`·`admin_transcripts`를 바꾼 것도 `ai_settings_changed`의 까닭이 아니다

#### Scenario: 제품의 판을 올렸다

- **GIVEN** 설정은 그대로이고 새 판의 시스템 프롬프트가 대화를 시작할 때와 다르다
- **WHEN** 옛 대화에 이어 묻는다
- **THEN** 409 `ai_settings_changed`다

#### Scenario: 대화가 크기 한도에 이르렀다

- **GIVEN** `max_context_tokens`가 100이고 마지막 모델 호출의 입력이 100 토큰이었다
- **WHEN** 이어 묻는다
- **THEN** 409 `ai_conversation_full`이다
- **AND** 한도에 이른 차례에는 알림 `conversation_full`이 남아 있다

### Requirement: 동시 질문과 새 대화의 수를 막는다

API는 답하는 노드마다 따로 세어, 도는 질문이 대화에 하나, 사용자에 둘, 노드에 여덟이거나 사용자가 1분에 대화 10개를 시작했으면 429 `ai_busy`로, 그 노드에 있는
사용자의 대화가 `limits.max_conversations_per_user`(기본 200)에 이르렀으면 새 대화를 409 `ai_too_many_conversations`로 거절해야 한다(SHALL).

#### Scenario: 도는 질문이 있다

- **GIVEN** 관리자의 대화 둘이 답을 기다린다
- **WHEN** 그 가운데 하나에 이어 묻거나 새 질문을 보낸다
- **THEN** 429 `ai_busy`이고 다른 사용자의 질문은 202다
- **AND** 429에는 `Retry-After: 5`가 있고, 다른 노드에서 도는 질문은 세지 않는다

#### Scenario: 새 대화를 잇달아 만든다

- **GIVEN** 사용자가 1분 안에 대화 10개를 만들었고 모두 끝났다
- **WHEN** 열한째 대화를 만든다
- **THEN** 429 `ai_busy`다

#### Scenario: 대화가 너무 많다

- **GIVEN** 사용자의 대화가 151개이고 `max_conversations_per_user`가 100이다
- **WHEN** 새 대화를 만든다
- **THEN** 409 `ai_too_many_conversations`이고, 있던 대화에 이어 묻는 것은 202다

### Requirement: 대화는 답하는 노드에 있고 어느 노드로도 닿는다

노드는 대화를 자기 데이터 디렉터리의 `ai/conversations/<사용자 id>/<대화 id>.jsonl`에만 권한 0600으로 적고, API는 요청을 어느 노드가 받아도 그 노드의 대화로 이어야
한다(SHALL).

#### Scenario: 다른 노드로 부른다

- **GIVEN** node1이 받아 답한 대화가 있다
- **WHEN** 같은 토큰으로 node2에서 목록·보기·보낸 자료·흐름·이어 묻기·취소·지우기를 부른다
- **THEN** 모두 node1에서 부른 것과 같은 답이고 `home_node`는 `node1`이며, node2에는 대화 파일이 생기지 않는다

#### Scenario: 집 노드가 답하지 않는다

- **GIVEN** 물은 노드에 그 대화가 없다
- **WHEN** 대화를 가졌을 수 있는 노드 하나가 꺼졌거나 답하지 않는다
- **THEN** 503 `node_unreachable`이고, 모든 노드가 없다고 답했으면 404 `not_found`다

#### Scenario: 집 노드가 바깥에 연결하지 못하게 되었다

- **GIVEN** node1에 대화가 있고 관리자가 `egress_nodes`를 `["node2"]`로 저장했다
- **WHEN** 그 대화에 이어 묻는다
- **THEN** 409 `ai_egress_node`이고 대화를 읽는 것은 200이다

### Requirement: 대화는 주인과 그것을 만든 자격만 다룬다

API는 남의 대화를 관리자가 아닌 사용자에게 없는 것처럼 404 `not_found`로 답하고, API 토큰에는 같은 사용자의 대화라도 그 토큰이 만들지 않은 것을 남의 대화로 다루어야 한다(SHALL).

#### Scenario: 남의 대화

- **GIVEN** `alice`의 대화가 있다
- **WHEN** `operator`인 `bob`이 보기·보낸 자료·흐름·지우기·이어 묻기·취소를 부른다
- **THEN** 모두 404 `not_found`이고 답에 대화의 글이 없으며, `bob`의 목록은 비어 있다

#### Scenario: 다른 토큰

- **GIVEN** 관리자가 아닌 `alice`의 첫째 토큰이 만든 대화와 브라우저 세션이 만든 대화가 있다
- **WHEN** 둘째 토큰으로 두 대화를 부른다
- **THEN** 모두 404이고 목록은 비어 있으며, 첫째 토큰의 목록에는 제가 만든 것만 있다

#### Scenario: 세션은 모두 본다

- **WHEN** `alice`가 브라우저 세션으로 부른다
- **THEN** 두 대화가 다 보이고, 토큰이 만든 대화에 이어 묻고 지울 수 있다

#### Scenario: 관리자의 토큰

- **GIVEN** 관리자의 브라우저 세션이 만든 대화가 있다
- **WHEN** 그 관리자의 관리자 권한 토큰으로 부른다
- **THEN** 목록에는 없고 이어 묻기와 지우기는 404지만, `GET /ai/conversations/{id}`는 남의 대화를 볼 때처럼 200에 `meta_only`가 참이다

### Requirement: 관리자는 남의 대화를 메타로만 본다

API는 관리자가 남의 대화를 보면 제목과 이벤트 없이 메타만 `meta_only`로 답하고, 설정 `admin_transcripts`가 켜졌을 때만 내용을 보여야 한다(SHALL).

#### Scenario: 기본

- **GIVEN** `admin_transcripts`가 거짓이다
- **WHEN** 관리자가 `alice`의 대화를 읽는다
- **THEN** 200이고 `meta_only`는 참, `events`는 비었고 `meta.title`은 빈 글이다
- **AND** `GET /ai/conversations/{id}/sent`와 `GET /ai/conversations/{id}/stream`은 403이다

#### Scenario: 열람을 켰다

- **GIVEN** `admin_transcripts`가 참이다
- **WHEN** 관리자가 같은 대화의 내용·보낸 자료·흐름을 읽는다
- **THEN** 모두 200이고 제목과 답이 보인다

#### Scenario: 관리자도 남의 대화를 고치지 못한다

- **WHEN** 관리자가 `alice`의 대화에 이어 묻거나 지운다
- **THEN** 404다

### Requirement: 목록은 모든 노드에서 모으고 새 것부터 보인다

API는 `GET /ai/conversations`에 부른 사용자의 대화를 모든 노드에서 모아 고친 시각이 새 것부터 답하고, `all`과 `user`로 남의 것을 찾는 것은 관리자에게만 허락해야 한다(SHALL).

#### Scenario: 내 목록

- **WHEN** 관리자가 조건 없이 부른다
- **THEN** 자기 대화만 있고 `alice`의 대화는 없다

#### Scenario: 남의 목록

- **WHEN** `?all=true`나 `?user=alice`로 부른다
- **THEN** 관리자는 200이고 `alice`의 대화가 제목 없이 있으며, 관리자가 아니면 403이다
- **AND** 관리자가 `?user=nobody`처럼 없는 사용자 이름을 주면 404다

#### Scenario: 답하지 않는 노드

- **WHEN** 온라인으로 표시된 노드 하나가 답하지 않는다
- **THEN** 200이고 닿은 노드의 대화를 답하며 `unreachable`에 그 노드의 이름이 있다

### Requirement: 흐름은 지난 이벤트를 보낸 뒤 새 이벤트를 잇는다

API는 `GET /ai/conversations/{id}/stream`에 SSE로 받은 자리 뒤의 기록을 차례대로 보낸 다음 새 이벤트를 이어 보내고, 이벤트 이름은 이벤트의 `type`으로 `id`는 늘어나는 `seq`로
적으며, 이미 내보낸 글을 버리고 다시 쓸 때는 알림 `stream_reset`을 먼저 보내야 한다(SHALL).

#### Scenario: 답이 오기 전에 붙는다

- **WHEN** 질문 직후 흐름을 연다
- **THEN** `turn_start`, `user`, 진행과 답 글, `usage`, `turn_end`가 오고, 끝난 뒤 읽은 대화의 이벤트와 같다

#### Scenario: 끊긴 자리부터 잇는다

- **GIVEN** 셋째 이벤트까지 받았다
- **WHEN** 그 `seq`를 `Last-Event-ID`로 주어 다시 연다
- **THEN** 넷째 이벤트부터 온다
- **AND** `?after=`로도 같고, 둘을 함께 주면 `Last-Event-ID`를 쓴다

#### Scenario: 내보낸 글을 버린다

- **GIVEN** 답의 글 일부가 나간 뒤 공급자의 답이 오류로 끊겼다
- **WHEN** 노드가 모델을 다시 부른다
- **THEN** 알림 `stream_reset`이 온 뒤 새 글이 처음부터 온다
- **AND** CLI와 웹은 마지막 `usage`(없으면 `turn_start`) 뒤에 받은 `text`와 `progress`를 버리고 새 글만 답으로 보인다

#### Scenario: 다른 모델이 답한다

- **WHEN** 공급자가 대체 모델로 넘겨 답한다
- **THEN** 알림 `fallback`에 그 모델의 이름이 있고 대화 메타의 `fallback_used`가 참이다

#### Scenario: 받는 쪽이 밀렸다

- **WHEN** 받는 쪽이 이벤트 1024개를 넘게 밀리거나 그 대화가 지워진다
- **THEN** 흐름이 닫힌다
- **AND** 밀려서 닫혔으면 `Last-Event-ID`로 빠짐없이 이어 받는다

### Requirement: 열린 흐름도 자격을 다시 보고 수를 막는다

API는 열린 흐름마다 차례가 시작할 때와 30초마다 자격 증명과 권한과 도우미가 켜졌는지를 다시 보아 볼 수 없게 되었으면 닫고, 요청을 받은 노드에 그 사용자의 열린 흐름이 여덟이면 새 흐름을 429
`ai_busy`로 거절해야 한다(SHALL).

#### Scenario: 관리자 열람을 끈다

- **GIVEN** 관리자가 `admin_transcripts`가 켜진 동안 `alice`의 흐름을 듣고 있다
- **WHEN** `admin_transcripts`를 끈 뒤 `alice`가 이어 묻는다
- **THEN** 관리자의 흐름은 새 차례의 이벤트를 하나도 보내지 않고 닫힌다

#### Scenario: 아홉째 흐름

- **GIVEN** 사용자가 한 노드에 흐름 여덟을 열어 두었다
- **WHEN** 하나를 더 연다
- **THEN** 429이고, 열린 것을 닫으면 다시 열 수 있다

### Requirement: 취소는 도는 질문을 멈춘다

API는 `POST /ai/conversations/{id}/cancel`을 받으면 그 대화에서 도는 질문을 멈추고 `cancelled`로 멈춘 것이 있었는지를 200으로 답해야 한다(SHALL).

#### Scenario: 도는 질문을 취소한다

- **GIVEN** 공급자의 답을 기다리는 대화다
- **WHEN** 취소한다
- **THEN** 200에 `cancelled`는 참이고, 차례는 `stop_reason`이 `cancelled`인 `turn_end`로 끝난다

#### Scenario: 도는 질문이 없다

- **WHEN** 끝난 대화를 취소한다
- **THEN** 200에 `cancelled`는 거짓이다

### Requirement: 답 없이 끝난 질문은 화면에만 남는다

노드는 질문이 취소·거절·공급자 오류·300초 시한·데몬의 멈춤으로 답 없이 끝나면 까닭을 이벤트로 남기고, 그 차례의 메시지를 다음 질문에 모델로 보내는 기록에서 빼야 한다(SHALL).

#### Scenario: 모델이 거절한다

- **GIVEN** 도구 하나를 돌린 뒤 모델이 답을 거절했다
- **WHEN** 대화를 읽고 다시 묻는다
- **THEN** 받은 글은 버려지고 알림 `refusal`과 `stop_reason` `refusal`이 있으며, 다음 요청에는 거절된 질문과 도구 호출이 없다

#### Scenario: 공급자 오류

- **WHEN** 공급자가 401로 답한다
- **THEN** 오류 이벤트의 `code`는 `ai_provider_auth`이고 `stop_reason`은 `error`다
- **AND** 관리자는 `HTTP 401`로 시작하는 공급자의 문구를, 그 밖의 사용자는 관리자에게 알리라는 고정 문구를 본다

#### Scenario: 출력 한도에서 잘렸다

- **WHEN** 모델이 `max_tokens`로 멈춘다
- **THEN** 알림 `truncated`가 있고 잘린 도구 호출은 돌리지 않으며 그 차례는 기록에서 빠진다
- **AND** 도구 호출 없이 글만 잘렸으면 화면에도 기록에도 남는다

#### Scenario: 모델이 다 쓰지 않고 멈췄다

- **WHEN** 모델이 서버가 모르는 까닭으로 멈춘다
- **THEN** 알림 `incomplete`와 `stop_reason` `incomplete`로 끝나고, 도구 호출 없이 글만 있으면 화면에도 기록에도 남는다
- **AND** 모델이 빈 답을 냈으면 오류 `ai_provider_unavailable`로 끝나고 기록에서 빠진다

#### Scenario: 시한을 넘겼다

- **WHEN** 질문이 300초를 넘는다
- **THEN** 오류 `ai_timeout`과 `stop_reason` `timeout`으로 끝난다

#### Scenario: 도는 동안 데몬이 멈췄다

- **WHEN** 답하는 동안 노드의 데몬을 정상으로 멈추거나 다시 시작한다
- **THEN** 그 차례는 취소한 것처럼 `stop_reason`이 `cancelled`인 `turn_end`로 끝난다
- **AND** 데몬이 끝을 적지 못하고 죽었으면 그 대화를 다음에 읽을 때 오류 `ai_interrupted`와 `stop_reason` `interrupted`로 닫힌다

#### Scenario: 처리하던 코드가 패닉을 냈다

- **WHEN** 질문을 처리하는 도중에 패닉이 난다
- **THEN** 그 차례만 오류 `internal`과 `stop_reason` `error`로 끝난다
- **AND** 같은 대화에 다시 물으면 답하고, 끊긴 질문은 모델에 가지 않는다

### Requirement: 보낸 자료 보기는 공급자에 보낸 요청 몸을 보인다

API는 `GET /ai/conversations/{id}/sent`에 그 대화에서 공급자에 보내려고 만든 요청 몸을 가린 뒤의 꼴로 차례대로 답하고 API 키를 담지 않으며, 합이 8 MiB를 넘으면 오래된 것부터 빼고
`truncated`를 참으로 해야 한다(SHALL).

#### Scenario: 두 번 부른 질문

- **GIVEN** 공급자가 `anthropic`이고 모델을 두 번 불러 끝난 질문이다
- **WHEN** 주인이 보낸 자료를 읽는다
- **THEN** `requests`는 공급자가 받은 두 몸과 같고 `truncated`는 거짓이며 키가 없다

#### Scenario: 가린 대화

- **GIVEN** 질문에 `10.20.30.40`이 있고 IP 가리기가 켜졌다
- **WHEN** 보낸 자료를 읽는다
- **THEN** 진짜 주소는 없고 가명 `IP_1`이 있다

#### Scenario: 다시 물으며 붙인 글

- **GIVEN** 공급자가 `openai_compatible`이고 도구 없이 답한 모델에 도구로 확인하라는 글을 붙여 다시 물었다
- **WHEN** 보낸 자료를 읽는다
- **THEN** 다시 물은 요청은 있고 그때 붙인 고정 글은 나오지 않는다

### Requirement: 대화는 주인이 지우거나 보존 일수가 지나면 없어진다

API는 `DELETE /ai/conversations/{id}`를 받으면 도는 질문을 멈추고 대화 파일을 지워 204로 답하고, 노드는 시작할 때와 1시간마다 마지막으로 고친 지 `retention_days`가 지난 대화와
지워진 사용자의 대화를 지워야 한다(SHALL).

#### Scenario: 주인이 지운다

- **WHEN** 주인이 대화를 지운다
- **THEN** 204이고 집 노드의 파일이 없어지며, 다시 읽으면 404다

#### Scenario: 보존 일수

- **GIVEN** `retention_days`가 7이고 대화를 고친 지 8일이 지났다
- **WHEN** 청소가 돈다
- **THEN** 대화가 없어지고, 6일이 지났을 때는 남아 있다
- **AND** 답하는 중인 대화는 지우지 않는다

#### Scenario: 사용자를 지웠다

- **WHEN** 대화가 있는 사용자를 지운 뒤 청소가 돈다
- **THEN** 그 사용자의 대화가 모두 없어진다

### Requirement: 자격이 끝나면 도구와 질문도 끝난다

노드는 내장 도구를 부를 때마다 질문을 시작한 세션이나 토큰과 그 사용자를 다시 확인하고, 더는 쓸 수 없으면 도구를 거절하고 모델을 다시 부르지 않은 채 질문을 `session_ended`로 끝내야 한다(SHALL).

#### Scenario: 도중에 로그아웃한다

- **GIVEN** 세션으로 물은 질문이 내장 도구를 부르기 전이다
- **WHEN** 그 세션이 로그아웃한다
- **THEN** 도구 결과는 `forbidden`이고 오류 `ai_session_ended`가 있으며 둘째 모델 호출은 나가지 않는다
- **AND** 토큰을 폐기하거나 사용자를 지워도 같다

### Requirement: 답의 근거 표시는 서버가 확인한다

노드는 성공한 도구 결과마다 대화 안에서 이어지는 번호 `e1`, `e2`와 화면 링크를 붙이고, 답에서 그 대화에 없는 번호는 지우며, 인사·감사만 담긴 질문에 도구 없이 답한 경우를 제외하고 근거도 제안도 없는 답에는 알림 `no_evidence`를 붙여야 한다(SHALL).

#### Scenario: 없는 근거

- **GIVEN** 도구 둘이 `e1`과 `e2`를 만들었다
- **WHEN** 모델이 `[e1]`, `[e2]`, `[e9]`를 단 답을 낸다
- **THEN** `[e9]`만 지워지고 알림 `citations_removed`가 있다

#### Scenario: 인사

- **WHEN** `안녕하세요! 감사합니다.`에 모델이 도구 없이 답한다
- **THEN** `no_evidence`가 없다. 대소문자를 무시하고 영숫자 단어가 하나 이상이며 전부 인사·감사 목록에 있어야 한다

#### Scenario: 근거 없는 답

- **WHEN** 일반 질문에 모델이 근거나 제안 없이 최종 답을 반환한다
- **THEN** 답은 그대로 보이고 알림 `no_evidence`가 있다

#### Scenario: OpenAI 호환 모델

- **GIVEN** 공급자가 `openai_compatible`이다
- **WHEN** 도구가 제공됐고 모델 호출 횟수에 여유가 있으며 입력 토큰과 캐시 생성·읽기 입력 토큰의 합이 `max_context_tokens` 미만인 상태에서 모델이 도구 호출·제안·유효한 인용 없이 처음으로 답을 마친다
- **THEN** 그 글을 버리고 한 번만 다시 묻는다. 합이 한도와 같거나 크면 이 재질문을 하지 않는다. 인사나 감사뿐이면 도구 없이 짧게 답해도 된다고 안내한다
- **AND** 도구를 부르며 쓴 글은 답에 넣지 않는다

### Requirement: 도우미의 일은 질문 글 없이 감사에 남는다

노드는 차례의 시작과 끝을 `ai.message`로, 결과가 나온 도구 호출마다 `ai.tool`로, 거절과 공급자 오류를 `ai.refusal`과 `ai.provider_error`로 대화 id와 함께 적고, 질문과 답의 글은 적지 않아야 한다(SHALL).

#### Scenario: 도구 둘을 쓴 질문

- **WHEN** 도구 둘을 쓴 질문이 끝난다
- **THEN** `ai.tool` 두 줄에 도구 이름·결과·부른 API가, `ai.message`의 끝 줄에 `stop=end_turn`이 있다
- **AND** 감사 로그 어디에도 질문의 글과 API 키가 없다

#### Scenario: 질문을 보낸 요청

- **WHEN** 사용자가 새 질문을 보내거나 이어 묻는다
- **THEN** 그 요청의 보통 감사 줄의 설명은 `ai.conversation.create`나 `ai.conversation.message`로 시작하고 대화 id와 질문의 글자 수 `chars=`를 담는다

#### Scenario: 미리 보기

- **WHEN** 도구가 `POST /simulate`를 부른다
- **THEN** 묻는 사람의 보통 감사 줄로 남고 설명은 `assistant conversation=<대화 id> turn=1 call=<호출 id>`로 시작한다
- **AND** 도구의 GET은 줄을 남기지 않는다(로그 읽기는 로그 API가 남긴다)

### Requirement: CLI의 ask는 답을 끝까지 받고 얻지 못하면 실패한다

CLI는 `ask`로 질문을 보내 그 차례의 흐름을 끝까지 읽은 뒤 답·근거 링크·제안·알림·대화 id를 표준 출력에 내고, 거절·오류·취소·시한·잘림·덜 끝난 답으로 끝났으면 0이 아닌 코드로 끝나야 한다(SHALL).

#### Scenario: 보통의 질문

- **WHEN** `ask "why is vm-3 slow?"`를 실행한다
- **THEN** 답, `Evidence:` 아래 서버 주소가 붙은 근거 링크, `conversation: <대화 id>`가 나온다
- **AND** `--json`이면 `conversation`·`answer`·`evidence`·`proposals`·`notices`·`usage`를 담은 JSON 하나가 나온다

#### Scenario: 답이 잘렸다

- **WHEN** 질문이 `stop_reason` `max_tokens`나 `incomplete`로 끝난다
- **THEN** 받은 데까지의 글과 대화 id를 내고, 답이 잘렸거나 덜 끝났다고 알리며 실패한다

#### Scenario: 앞의 대화에 잇는다

- **WHEN** `--continue <id>`나 `--last`에 `--context vm/web-1`을 함께 준다
- **THEN** 그 대화나, 부른 자격이 보는 목록의 첫 대화에 맥락과 함께 이어 묻고 새 차례의 답만 낸다
- **AND** `--continue`와 `--last`를 함께 주거나 `--context`가 `KIND/NAME` 꼴이 아니면 명령을 풀지 못해 실패한다

#### Scenario: 흐름이 끊겼다

- **WHEN** 답을 받는 중에 연결이 끊긴다
- **THEN** 받은 자리 뒤부터 다시 잇고, 이벤트를 하나도 받지 못한 채 잇달아 다섯 번을 넘게 실패하면 `ai show`로 보라고 알리며 실패한다
- **AND** 다시 잇는 요청에 서버가 4xx나 5xx로 답하면 더 기다리지 않고 그 오류로 실패한다

#### Scenario: 사람이 멈춘다

- **WHEN** Ctrl-C를 누른다
- **THEN** 질문을 취소하고 130으로 끝난다
- **AND** 330초 안에 끝나지 않으면 질문을 취소하고 실패한다

#### Scenario: 한국어 터미널

- **GIVEN** `LC_ALL`·`LC_MESSAGES`·`LANG` 가운데 처음으로 비어 있지 않은 값이 `ko`로 시작한다
- **WHEN** 근거를 낸다
- **THEN** 아는 `code`의 근거 이름은 `VM ai-lab-inject 설정 이력`처럼 한국어이고, 모르는 `code`는 서버가 준 영어 이름이다

### Requirement: CLI의 ai는 대화를 보이고 지운다

CLI는 `ai` 아래의 `ai list`·`ai show`·`ai sent`·`ai rm`으로 대화의 목록·내용·보낸 자료·지우기를 다루고, 모델과 도구와 서버에서 온 글의 터미널 제어 문자를 사람이 읽는 출력에서는 빼고 JSON 출력에서는 `\u` 꼴로 적어야 한다(SHALL).

#### Scenario: 목록

- **WHEN** `ai list`를 실행한다
- **THEN** 대화마다 id·고친 시각·만든 자격·토큰·도구 호출 수·기다리는 제안 수·제목이 나온다
- **AND** `--all`이나 `--user <이름>`이면 주인 칸이 더 있고, 둘은 함께 쓸 수 없다

#### Scenario: 대화 하나

- **WHEN** `ai show <id>`, `ai sent <id>`, `ai rm <id>`를 실행한다
- **THEN** 차례로 질문마다 답과 근거, 보낸 요청 몸의 JSON, `conversation <id> removed`가 나온다

#### Scenario: 답에 든 이스케이프 열

- **WHEN** 모델의 글이나 도구 이름에 색을 바꾸거나 화면을 지우는 이스케이프 열이 있다
- **THEN** 표준 출력과 진행 줄에 그 열이 없다

#### Scenario: JSON에 든 이스케이프 문자

- **WHEN** `ai sent`나 `--json`으로 내는 값에 이스케이프 문자가 있다
- **THEN** `\u001b`처럼 적혀 값은 지켜지고 날것의 제어 문자는 나오지 않는다

### Requirement: 웹은 모델의 글을 글자로만 그린다

웹 도우미는 모델의 답을 글자로만 그려 그 글에서 링크·그림·단추를 만들지 않고, 링크는 서버가 지은 근거의 같은 출처 화면 경로로만 걸어야 한다(SHALL).

#### Scenario: 답에 든 태그와 주소

- **WHEN** 답에 `<img>` 태그, `[Approve](javascript:…)`, 아는 근거 `[e1]`, 모르는 근거 `[e9]`가 있다
- **THEN** 모두 글자로 보이고 링크는 `e1` 하나뿐이며 바깥으로 나가는 요청이 없다
- **AND** 굵게·제목·백틱의 마크다운 표시와, 보이지 않거나 글의 방향을 뒤집는 문자는 지우고 그린다

#### Scenario: 이상한 근거 링크

- **WHEN** 근거의 `href`가 `https://`나 `//`나 `javascript:`로 시작하거나 `/api/` 아래다
- **THEN** 링크를 걸지 않는다

#### Scenario: 흐름을 더 볼 수 없다

- **WHEN** 끊긴 흐름을 다시 잇는데 403이나 404가 온다
- **THEN** 다시 잇지 않고 까닭을 보인다

### Requirement: 웹 서랍은 사람이 보낼 때만 묻고 확인한 뒤에 지운다

웹 도우미 서랍은 화면이 질문이나 맥락을 건네며 열면 새 대화의 입력 칸에 채워 두기만 하고 사람이 보낼 때 물으며, 열린 대화에는 이어 묻고, 대화는 확인을 받은 뒤에만 지워야
한다(SHALL).

#### Scenario: 도우미 서랍의 폭을 조절한다

- **WHEN** 넓은 화면에서 왼쪽 가장자리를 끌거나 초점을 두고 왼쪽 또는 오른쪽 화살표를 누른다
- **THEN** 왼쪽은 넓히고 오른쪽은 좁힌다. 키 한 번에 40px씩 바꾸고 360px부터 창 폭의 96%를 반올림한 값까지로 제한한다
- **AND** 사용자의 `sheet.assistant`에 폭을 기억한다. 가장자리를 두 번 누르면 기본 폭으로 돌아가고 작은 화면에서는 조절 손잡이를 감춘다

#### Scenario: 화면이 질문을 건네며 연다

- **WHEN** VM `web-1`의 맥락과 질문 `why is it slow?`를 건네며 서랍을 연다
- **THEN** 새 대화의 입력 칸에 질문이, 그 옆에 맥락 `VM web-1`이 보이고 아직 아무 질문도 보내지 않는다
- **AND** 사람이 보내기를 누르면 질문과 `context`를 담아 `POST /ai/conversations`를 부른다

#### Scenario: 이어 묻고 멈춘다

- **GIVEN** 답이 끝난 대화가 열려 있다
- **WHEN** 질문을 더 보내고 답하는 동안 멈추기를 누른다
- **THEN** 같은 대화의 `/messages`로 묻고 `/cancel`을 한 번 부른다

#### Scenario: 설정이 바뀐 대화

- **WHEN** 이어 묻기가 409 `ai_settings_changed`로 거절된다
- **THEN** 까닭과 새 대화를 시작하는 단추를 보인다
- **AND** 그 단추를 누르면 같은 질문이 새 대화의 입력 칸에 채워져 있다

#### Scenario: 목록에서 지운다

- **WHEN** 대화 목록에서 하나를 지우려 한다
- **THEN** 확인 대화상자에서 지우기를 누른 뒤에만 `DELETE /ai/conversations/{id}`를 부른다
- **AND** 목록의 `unreachable`에 든 노드는 그 노드의 대화가 빠졌다는 글로 알린다

#### Scenario: 메타만 보이는 대화

- **WHEN** 관리자가 `meta_only`인 남의 대화를 연다
- **THEN** 내용을 볼 수 없다는 글만 있고 질문 칸이 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 권한과 기능이 있어야 대화를 쓴다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ai/api.rs::ready` `crates/orbivisor-api/src/ai/api.rs::list_conversations` `crates/orbivisor-api/src/ai/api.rs::delete_conversation` `crates/orbivisor-types/src/node.rs::AI_ASSISTANT` `web/src/layout/assistantEntry.tsx::useAssistantAllowed` | `crates/orbivisor-api/tests/ai_chat.rs::nothing_runs_while_disabled_or_upgrading` `crates/orbivisor-api/tests/ai_chat.rs::conversations_belong_to_their_owner` `crates/orbivisor-api/tests/ai_settings.rs::builtin_roles_carry_assistant_use` `web/src/layout/HeaderTools.test.tsx` `web/src/vms/detail/VmDetail.test.tsx` `web/src/nodes/NodeHeader.test.tsx` | 시험 |
| 질문을 받으면 바로 202로 답하고 뒤에서 처리한다 | `crates/orbivisor-api/src/ai/api.rs::create_conversation` `crates/orbivisor-api/src/ai/service.rs::ask` `crates/orbivisor-api/src/ai/turn.rs::run` `crates/orbivisor-api/src/ai/prompt.rs::user_text` | `crates/orbivisor-api/tests/ai_chat.rs::a_question_runs_tools_and_answers_with_evidence` `crates/orbivisor-api/tests/ai_chat.rs::budgets_and_busy_limits_answer_429_and_cancel_stops_a_turn` `crates/orbivisor-api/src/ai/prompt.rs::the_context_goes_before_the_question` | 시험 |
| 이어 묻기는 시작할 때의 설정과 크기 안에서만 된다 | `crates/orbivisor-api/src/ai/api.rs::post_message` `crates/orbivisor-api/src/ai/service.rs::ask` `crates/orbivisor-api/src/ai/service.rs::fingerprint` | `crates/orbivisor-api/tests/ai_chat.rs::changed_settings_close_old_conversations_to_new_questions` `crates/orbivisor-api/tests/ai_chat.rs::retention_and_the_conversation_size_limit` `crates/orbivisor-api/src/ai/service.rs::the_fingerprint_follows_what_shapes_the_request` | 시험 |
| 동시 질문과 새 대화의 수를 막는다 | `crates/orbivisor-api/src/ai/service.rs::ask` `crates/orbivisor-api/src/ai/service.rs::may_create` `crates/orbivisor-api/src/ai/service.rs::MAX_TURNS_PER_USER` `crates/orbivisor-api/src/ai/service.rs::MAX_TURNS_PER_NODE` `crates/orbivisor-api/src/ai/service.rs::CREATE_BURST` | `crates/orbivisor-api/tests/ai_chat.rs::budgets_and_busy_limits_answer_429_and_cancel_stops_a_turn` `crates/orbivisor-api/tests/ai_chat.rs::many_conversations_stay_bounded_and_can_be_deleted_while_disabled` | 시험 |
| 대화는 답하는 노드에 있고 어느 노드로도 닿는다 | `crates/orbivisor-api/src/ai/store.rs::conversation_path` `crates/orbivisor-api/src/ai/store.rs::private_file` `crates/orbivisor-api/src/ai/service.rs::home` `crates/orbivisor-api/src/ai/service.rs::conversation_call` | `crates/orbivisor-api/tests/two_nodes.rs::ai_conversations_are_reached_through_any_node` `crates/orbivisor-api/tests/two_nodes.rs::ai_questions_are_handed_to_an_egress_node` `crates/orbivisor-api/tests/ai_chat.rs::a_question_runs_tools_and_answers_with_evidence` `crates/orbivisor-api/tests/two_nodes.rs::ai_unreachable_nodes_keep_their_last_usage_and_may_hold_a_conversation` | 시험 |
| 대화는 주인과 그것을 만든 자격만 다룬다 | `crates/orbivisor-api/src/ai/service.rs::allows` `crates/orbivisor-api/src/ai/service.rs::local_call` | `crates/orbivisor-api/tests/ai_chat.rs::conversations_belong_to_their_owner` `crates/orbivisor-api/tests/ai_chat.rs::a_token_only_reaches_the_conversations_it_created` | 시험 |
| 관리자는 남의 대화를 메타로만 본다 | `crates/orbivisor-api/src/ai/api.rs::get_conversation` `crates/orbivisor-api/src/ai/api.rs::get_conversation_sent` `crates/orbivisor-api/src/ai/service.rs::local_call` | `crates/orbivisor-api/tests/ai_chat.rs::conversations_belong_to_their_owner` | 시험 |
| 목록은 모든 노드에서 모으고 새 것부터 보인다 | `crates/orbivisor-api/src/ai/api.rs::list_conversations` `crates/orbivisor-api/src/ai/service.rs::list_local` `crates/orbivisor-api/src/ai/service.rs::peer_nodes` | `crates/orbivisor-api/tests/ai_chat.rs::conversations_belong_to_their_owner` `crates/orbivisor-api/tests/two_nodes.rs::ai_conversations_are_reached_through_any_node` | 시험 |
| 흐름은 지난 이벤트를 보낸 뒤 새 이벤트를 잇는다 | `crates/orbivisor-api/src/ai/api.rs::stream_conversation` `crates/orbivisor-api/src/ai/api.rs::sse_event` `crates/orbivisor-api/src/ai/service.rs::local_stream` `crates/orbivisor-api/src/ai/service.rs::STREAM_BUFFER` `crates/orbivisor-api/src/ai/turn.rs::CallStream` `web/src/assistant/reducer.ts::reduce` | `crates/orbivisor-api/tests/ai_chat.rs::the_stream_replays_then_follows_and_resumes_by_last_event_id` `crates/orbivisor-api/tests/ai_chat.rs::resets_and_fallbacks_are_told` `crates/orbivisorctl/src/ask.rs::a_dropped_stream_is_resumed_and_a_reset_discards_text` `web/src/assistant/AssistantDrawer.test.tsx` | 시험 |
| 열린 흐름도 자격을 다시 보고 수를 막는다 | `crates/orbivisor-api/src/ai/api.rs::StreamGuard` `crates/orbivisor-api/src/ai/api.rs::guarded` `crates/orbivisor-api/src/ai/api.rs::STREAM_RECHECK` `crates/orbivisor-api/src/ai/service.rs::stream_slot` | `crates/orbivisor-api/tests/ai_chat.rs::open_streams_are_capped_and_reauthorised` | 시험 |
| 취소는 도는 질문을 멈춘다 | `crates/orbivisor-api/src/ai/api.rs::cancel_conversation` `crates/orbivisor-api/src/ai/service.rs::local_call` | `crates/orbivisor-api/tests/ai_chat.rs::budgets_and_busy_limits_answer_429_and_cancel_stops_a_turn` | 시험 |
| 답 없이 끝난 질문은 화면에만 남는다 | `crates/orbivisor-api/src/ai/service.rs::cut` `crates/orbivisor-api/src/ai/service.rs::TURN_TIMEOUT` `crates/orbivisor-api/src/ai/service.rs::from_loaded` `crates/orbivisor-api/src/ai/turn.rs::provider_error` `crates/orbivisor-api/src/ai/turn.rs::end` `crates/orbivisor-api/src/ai/service.rs::detach` `crates/orbivisord/src/member.rs::Services` | `crates/orbivisor-api/tests/ai_chat.rs::refusals_errors_and_cut_answers_truncate_the_api_history` `crates/orbivisor-api/tests/ai_chat.rs::budgets_and_busy_limits_answer_429_and_cancel_stops_a_turn` `crates/orbivisor-api/tests/ai_chat.rs::a_panic_inside_a_turn_ends_only_that_turn` | 시험 |
| 보낸 자료 보기는 공급자에 보낸 요청 몸을 보인다 | `crates/orbivisor-api/src/ai/api.rs::get_conversation_sent` `crates/orbivisor-api/src/ai/service.rs::record_sent` `crates/orbivisor-api/src/ai/store.rs::sent_bodies` `crates/orbivisor-api/src/ai/store.rs::MAX_SENT_BYTES` | `crates/orbivisor-api/tests/ai_chat.rs::a_question_runs_tools_and_answers_with_evidence` `crates/orbivisor-api/tests/ai_chat.rs::redaction_hides_values_from_the_provider_and_restores_them_for_the_user` | 시험 |
| 대화는 주인이 지우거나 보존 일수가 지나면 없어진다 | `crates/orbivisor-api/src/ai/api.rs::delete_conversation` `crates/orbivisor-api/src/ai/service.rs::sweep` `crates/orbivisor-api/src/ai/store.rs::sweep` `crates/orbivisor-api/src/janitor.rs::AI_SWEEP_EVERY` | `crates/orbivisor-api/tests/ai_chat.rs::retention_and_the_conversation_size_limit` `crates/orbivisor-api/tests/ai_chat.rs::a_question_runs_tools_and_answers_with_evidence` `crates/orbivisor-api/src/ai/store.rs::the_sweep_removes_old_conversations_deleted_users_and_old_usage` | 시험 |
| 자격이 끝나면 도구와 질문도 끝난다 | `crates/orbivisor-api/src/ai/tools/dispatch.rs::live_principal` `crates/orbivisor-api/src/ai/turn.rs::run_tools` | `crates/orbivisor-api/tests/ai_tools.rs::tools_stop_when_the_session_or_token_ends` `crates/orbivisor-api/tests/ai_chat.rs::a_turn_ends_when_its_session_or_user_is_gone` | 시험 |
| 답의 근거 표시는 서버가 확인한다 | `crates/orbivisor-api/src/ai/turn.rs::Citations` `crates/orbivisor-api/src/ai/evidence.rs::EvidenceIds` `crates/orbivisor-api/src/ai/evidence.rs::href` `crates/orbivisor-api/src/ai/turn.rs::with_nudge` `crates/orbivisor-api/src/ai/turn.rs::run` `crates/orbivisor-api/src/ai/prompt.rs::is_greeting` | `crates/orbivisor-api/tests/ai_chat.rs::a_question_runs_tools_and_answers_with_evidence` `crates/orbivisor-api/tests/ai_chat.rs::limits_finish_the_turn_with_tool_choice_none` `crates/orbivisor-api/tests/ai_openai.rs::a_local_model_that_skips_the_tools_is_asked_once_more` `crates/orbivisor-api/tests/ai_openai.rs::notes_before_tool_calls_are_not_the_answer` `crates/orbivisor-api/src/ai/prompt.rs::only_a_message_made_of_greeting_words_is_a_greeting` | 시험 |
| 도우미의 일은 질문 글 없이 감사에 남는다 | `crates/orbivisor-api/src/ai/service.rs::audit` `crates/orbivisor-api/src/ai/turn.rs::run_tools` `crates/orbivisor-api/src/ai/tools/dispatch.rs::AiCallTag` `crates/orbivisor-api/src/ai/api.rs::create_conversation` `crates/orbivisor-api/src/ai/api.rs::post_message` | `crates/orbivisor-api/tests/ai_chat.rs::a_question_runs_tools_and_answers_with_evidence` `crates/orbivisor-api/tests/ai_chat.rs::refusals_errors_and_cut_answers_truncate_the_api_history` `crates/orbivisor-api/tests/ai_tools.rs::preview_posts_are_audited_with_the_conversation` | 시험 |
| CLI의 ask는 답을 끝까지 받고 얻지 못하면 실패한다 | `crates/orbivisorctl/src/ask.rs::ask_within` `crates/orbivisorctl/src/ask.rs::follow` `crates/orbivisorctl/src/ask.rs::cancel_turn` `crates/orbivisorctl/src/ask.rs::TURN_DEADLINE` `crates/orbivisorctl/src/ask.rs::outcome` `crates/orbivisorctl/src/ask.rs::RECONNECTS` `crates/orbivisorctl/src/ask.rs::evidence_label` | `crates/orbivisorctl/src/ask.rs::a_typical_turn_prints_the_answer_and_its_evidence` `crates/orbivisorctl/src/ask.rs::continuing_asks_the_conversation_and_skips_older_turns` `crates/orbivisorctl/src/ask.rs::a_refusal_fails_with_its_reason` `crates/orbivisorctl/src/ask.rs::ctrl_c_cancels_the_turn` `crates/orbivisorctl/src/ask.rs::a_turn_past_the_deadline_is_cancelled_and_fails` `crates/orbivisorctl/src/ask.rs::a_dropped_stream_is_resumed_and_a_reset_discards_text` `crates/orbivisorctl/src/ask.rs::json_output_is_one_document` `crates/orbivisorctl/src/ask.rs::a_cut_off_or_incomplete_answer_is_shown_and_fails` `crates/orbivisorctl/src/ask.rs::evidence_labels_are_drawn_from_their_code` | 시험 |
| CLI의 ai는 대화를 보이고 지운다 | `crates/orbivisorctl/src/ask.rs::ai` `crates/orbivisorctl/src/ask.rs::print_conversation` `crates/orbivisorctl/src/ask.rs::clean_line` `crates/orbivisorctl/src/ask.rs::print_json` | `crates/orbivisorctl/src/ask.rs::conversations_proposals_and_usage` `crates/orbivisorctl/src/ask.rs::escape_sequences_from_the_model_never_reach_the_terminal` `crates/orbivisorctl/src/ask.rs::control_and_escape_sequences_are_stripped` `crates/orbivisorctl/src/ask.rs::every_server_error_text_is_cleaned` | 시험 |
| 웹은 모델의 글을 글자로만 그린다 | `web/src/assistant/text.tsx::AnswerText` `web/src/assistant/href.ts::safeHref` `web/src/assistant/useConversation.ts::useConversation` | `web/src/assistant/text.test.tsx` `web/src/assistant/href.test.ts` `web/src/assistant/AssistantDrawer.test.tsx` | 시험 |
| 웹 서랍은 사람이 보낼 때만 묻고 확인한 뒤에 지운다 | `web/src/assistant/AssistantDrawer.tsx::AssistantDrawer` `web/src/layout/assistantEntry.tsx::openAssistant` `web/src/components/ui/sheet.tsx::ResizableContent` `web/src/components/resize.tsx::Edge` `web/src/assistant/AssistantDrawer.tsx` `web/src/components/resize.tsx::useSheetWidth` | `web/src/assistant/AssistantDrawer.test.tsx` `web/src/components/resize.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 공통 서랍의 `assistant` 폭 조절과 이름별 저장을 새 구현에서 확인했다. 작은 화면과 실제 포인터 조작은 실기 미확인이다.

- **1100a375 대조** — 도우미 서랍을 끌거나 화살표 키로 조절하고 초기화하는 동작을 확인했다. 키와 폭 저장은 공통 서랍 시험에 근거한다.

- **계보**:
  - 계획 84(설계 `docs/superpowers/specs/2026-12-02-ai-ops-design.md`)가 대화·근거·CLI·웹 서랍과 권한 `assistant.use`, 기능 `ai-assistant`를 만들었다.
    그 리뷰가 토큰마다 대화를 나누기, 흐름의 재확인, 패닉 뒤의 정리를 더했다.
  - OpenAI 호환 모델에 다시 묻기는 계획 125가 더했다.
  - 2026-12-26에 읽기 도구와 가리기를 `ai-tools`로 나눴다.
- **실기 확인**: 계획 84는 두 노드 실험실에서 가짜 공급자로 질문·근거·보낸 자료, CLI의 명령, 토큰이 만든 대화만 보이는 것, 감사와 예산을 확인했다고 적었다. 계획 125의
  "실측"은 실험실에서 진짜 로컬 모델(OpenAI 호환)로 `ask --json` 여덟 문항을 고침 앞뒤로 돌린 기록이다. 진짜 Anthropic 키로 보낸 확인은 남아 있다(대장 `U-127`).
- **문서와 코드의 차이**:
  - `docs/guide/assistant.md` 대화 보기·지우기 — 청소가 "하루 한 번" — 코드는 데몬이 뜰 때와 1시간마다 한다.
  - 같은 절 — 대화는 "질문을 받은 노드"에 있다 — `egress_nodes`가 있으면 넘겨받은 노드에 있다. 같은 안내서의 `egress_nodes` 설명은 맞게 적었다.
  - `docs/guide/assistant.md` 켜기 — "한도만 바꾼 것은 이어 물을 수 있다" — 코드는 주소·CA·API 키·`egress_nodes`·공개 문구·보존 일수·`admin_transcripts`·`mcp_secrets`만 바꿔도
    이어 묻게 한다(설계 §13.3은 앞의 여섯을 적었다).
  - `docs/guide/assistant.md` 한도와 예산 — 동시 질문이 "사용자당 2" — 코드는 답하는 노드마다 센다.
  - `docs/guide/assistant.md` 문제 해결 — `ai_interrupted`는 집 노드가 다시 시작돼 답이 끊긴 것 — 정상으로 멈추거나 다시 시작하면 `cancelled`로 끝나고, `ai_interrupted`는 데몬이 끝을 적지 못하고
    죽었을 때만 붙는다.
- **시험이 없는 시나리오**:
  - 질문과 한도: 제목의 80자, 노드마다 여덟의 동시 질문과 다른 노드의 질문을 세지 않는 것과 `Retry-After: 5`, 공급자·`effort`·가리기·바깥 MCP 서버·시스템 프롬프트가 바뀐 대화의 409(단위 시험은
    도구 묶음과 모델만 본다), 연결 칸·공개 문구·`admin_transcripts`·`mcp_secrets`를 바꾼 뒤 이어 묻는 것, 대화에 하나라는 한도를 사용자의 둘과 따로 보는 것.
  - 대화와 흐름: 집일 수 있는 노드가 꺼졌을 때의 503(답하지 않을 때는 시험이 있다), 목록의 `unreachable`, 관리자의 토큰, 흐름의 30초마다 재확인, 1024개를 넘게 밀리거나 지워져 닫히는 것, 보낸 자료의
    8 MiB 상한과 다시 물으며 붙인 글, 1시간마다의 청소, 목록이 고친 시각이 새 것부터인 것, 도는 질문을 멈추며 지우는 것.
  - 끝나는 까닭: 300초 시한, 정상으로 멈춘 데몬의 `cancelled`, `ai_interrupted`, 서버의 `incomplete`와 빈 답, 글만 잘린 답이 기록에 남는 것.
  - 감사: 감사 줄의 `chars=`와 이어 묻기의 `ai.conversation.message`.
  - CLI와 웹: 다섯 번을 넘게 실패했을 때의 안내, 4xx·5xx에 바로 실패하는 것, 330초라는 값(시험은 줄인 시한을 쓴다), 로캘로 한국어를 고르는 것, `ai show`의 이스케이프 열, 웹 흐름의 404(시험은 403).
- **다루지 않는 것**:
  - 모델이 부르는 내장 도구와 가리기 — `ai-tools`: 도구 묶음마다의 도구와 입력, 도구의 권한, 도구의 횟수와 결과 크기의 한도(한도에 이르러 도구 없이 한 번 더 불러 마무리하는 것도),
    질문 글과 도구 결과의 가명, 남이 쓴 글, 비밀 칸, 근거에 붙는 표, 로그 도구와 기능 `ai-log-tools`. 자격이 끝난 뒤의 도구 거절과 근거의 번호·링크는 이 스펙에 있다.
  - 꺼졌을 때의 404 `ai_disabled`, 키가 없을 때의 거절, 하루 토큰 예산과 사용량, `egress_nodes`로 넘기기, 공급자 요청의 꼴과 다시 시도, 공개와 웹의 확인, 묶음을 켜는 설정, 도우미를 끄면 도는 질문이 끝나는 것 — `ai-settings`.
  - `propose_change`의 결과와 제안 카드, 승인·거절과 그 감사, 초안, `/ai/proposals` 아래의 권한과 409 `cluster_upgrading` — `ai-proposals`. `POST /mcp`, 바깥 MCP 서버의 등록과
    그 도구(모델에 주는 것, 결과와 인자의 규칙) — `ai-mcp`.
  - 원인 찾기 화면의 "요약·원인 추정" 단추와 로그가 가는 곳의 글 — `diagnose`(도우미를 열고 질문을 보내는 것까지 그 스펙이 가졌다. 여기는 그 뒤의 대화만 쓴다).
  - 역할에 권한을 넣는 규칙과 기능의 짝 — `permissions`. 도우미가 부른 API의 보통 감사 줄 — `audit-recording`.
- **남은 의문**:
  - 결함 의심: 보내지 않은 요청이 보낸 자료에 나온다. 노드는 요청 몸을 적은 다음에 도우미가 켜져 있는지와 예산을 본다. 그래서 꺼졌거나 예산이 다해 나가지 않은 마지막 호출도
    `GET /ai/conversations/{id}/sent`의 `requests`에 들어간다. 이 보기는 실제로 나간 것을 확인하려고 만든 것이라 의심한다. `crates/orbivisor-api/src/ai/turn.rs::run`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: OpenAI 호환 공급자에서는 보낸 자료가 실제로 보낸 몸과 다르다. 기록은 `messages`를 뺀 머리와 메시지의 수만 적고 볼 때 안쪽 기록으로 다시 채운다. 그래서 시스템 메시지가 빠지고 도구 호출과
    결과가 chat completions의 꼴이 아닌 안쪽 꼴로 나온다(Anthropic은 같다). 안내서와 설계는 실제로 보낸 요청 몸이라고 하고, 시험은 `stream_options`가 있는지만 본다.
    `crates/orbivisor-api/src/ai/service.rs::record_sent` `crates/orbivisor-api/src/ai/store.rs::sent_bodies` `crates/orbivisor-api/src/ai/openai.rs::chat_body`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 꺼진 노드에 있는 대화가 목록에서 알림 없이 빠진다. 묻기 전에 온라인이 아닌 노드를 빼므로 `unreachable`에도 이름이 없다. 그 대화를 하나 읽으면 503이고, 사용량은 이 노드가 데몬이 뜬 뒤 오늘 한 번이라도 읽은 꺼진 노드면 `unreachable`에 넣어 서로 다르다(읽은 적이 없으면 사용량에서도 빠진다 —
    `ai-settings`의 `Q-1565`). `crates/orbivisor-api/src/ai/service.rs::peer_nodes` `crates/orbivisor-api/src/ai/api.rs::list_conversations`. 코드로만 확인, 재현하지 않음.
  - 의문: 관리자의 토큰이 `admin_transcripts`로 자기 사용자의 다른 자격이 만든 대화의 흐름을 열면, 그 설정을 꺼도 흐름이 닫히지 않는다. 다시 볼 때 남의 대화인지를 사용자만으로 가린다.
    `crates/orbivisor-api/src/ai/api.rs::StreamGuard`. 코드로만 확인, 재현하지 않음.
  - 의문: 새 대화의 빠르기를 동시 질문의 자리보다 먼저 세어, `ai_busy`로 거절된 새 질문도 1분의 열 개에 든다. `crates/orbivisor-api/src/ai/service.rs::may_create`. 코드로만 확인.
  - 의문: CLI의 `--last`는 목록의 `unreachable`을 보지 않아, 가장 최근 대화가 답하지 않는 노드에 있으면 알리지 않고 더 오래된 대화에 이어 묻는다. `crates/orbivisorctl/src/ask.rs::last_conversation`.
    코드로만 확인.
  - `Q-1605`(자격이 끝난 뒤에도 바깥 MCP 도구를 부른다)는 `ai-mcp`가 올렸다. 이 스펙의 "자격이 끝나면 도구와 질문도 끝난다"는 내장 도구만 말한다.
  - `Q-844`(근거의 감사 링크 조건을 화면이 버린다), `Q-899`(공급자의 오류 글이 거르지 않고 `ai.provider_error`에 남는다), `Q-913`(원인 찾기가 노드 로그를 읽지 못해도 감사는 200)은 대장에 있다.
