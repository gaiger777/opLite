# 계획 125 — 로컬 LLM(OpenAI 호환)·MCP 서버·MCP 클라이언트 (구현 계획)

설계: [2026-12-18-plan125-local-llm-mcp-design.md](../specs/2026-12-18-plan125-local-llm-mcp-design.md). 조각마다 브랜치
`feat/plan125-1`·`-2`·`-3`(작업 트리 `~/ai-pjt/opLite-wt/ws125`), 하나씩 병합한다.

## 125-1 OpenAI 호환 공급자

- types `ai.rs`: `AiProvider::OpenaiCompatible`, `allow_http`, `endpoint_rule`(http 규칙 — 루프백·사설 IP), 검사(OpenAI 호환은
  `base_url` 필수, http + 루프백 밖 + 키 400), `needs_api_key()`, `AiSettingsTest.context_tokens`. `node.rs` 기능 `ai-openai-compatible`.
- api `ai/client.rs`: 공용 `http_client`·재시도 루프(`with_retries`)·오류 몸 읽기, `ModelClient::wire_body`, `from_spec`(공급자 고르기).
- 새 `ai/openai.rs`: 요청 바꾸기·흐름 조립·오류 분류·`OpenAiClient`, Ollama `/api/ps` 문맥 읽기.
- `ai/api.rs`: 키 규칙(공급자 바꾸기, OpenAI 호환은 키 버림), 기능 검사, 시험에 `context_tokens`. `service.rs`: 키 선택.
  `turn.rs`: `wire_body`로 보낸 몸 적기.
- 시험: 단위(바꾸기·조립·분류·http 규칙), `tests/ai_openai.rs`(가짜 OpenAI 호환 서버 — 글·도구 호출·사용량·오류·재시도·키 머리·
  http 루프백), `tests/ai_api.rs`에 설정 규칙. bootstrap 기능 목록 넷, upgrade `MIXED_CHECKED`, data-format.
- 웹: 공급자 고르기·http 허용·키 선택 안내·문맥 경고·도구 안내, i18n ko·en, vitest.

## 125-2 MCP 서버

- types: `mcp_server`, 기능 `ai-mcp-server`.
- 새 `ai/mcp_server.rs`: `POST /mcp`(JSON-RPC), 토큰만, `Origin`, 몸 한도, 토큰별 빠르기, `tools/list` 거르기, `tools/call` →
  `run_tool`(가명 없이), `propose_change` → 토큰 없는 새 대화 + 링크, 감사 `mcp.tool`.
- 경로표·라우터, 시험 `tests/ai_mcp_server.rs`, 웹 "MCP 서버" 카드.

## 125-3 MCP 클라이언트

- types: `AiMcpServer`·`AiMcpServerView`, `mcp_servers`, 비밀 가림, 기능 `ai-mcp-client`, `AiMcpServerTest`, `AiProposalView.external_context`.
- 새 `ai/mcp_client.rs`: Streamable HTTP 클라이언트(JSON·SSE 응답), `tools/list` → 도구 정의, `tools/call` → 감싼 결과.
- `turn.rs`: 바깥 도구 정의·부르기·가리기·시스템 프롬프트 덧붙임, 대화의 바깥 결과 표시 → 제안 경고.
- `POST /ai/mcp-servers/test`(+ peer `AiOp::McpTest`), 시험 `tests/ai_mcp_client.rs`(가짜 MCP 서버), 웹 "MCP 서버 연결" 카드·승인 카드 경고.

## 보안 검토

### 125-1 (병합 전, 전체 diff 손으로 훑음)

| 찾은 것 | 고침 |
|---|---|
| 데몬 환경에 `HTTP_PROXY`가 있으면 http(루프백·사설) 공급자 요청 — 키·질문 — 이 평문으로 프록시에 갈 수 있다 | http 주소면 `no_proxy()`로 곧장 잇는다(`http_client(ca_pem, plain)` — Anthropic·OpenAI 호환·`/api/ps` 모두) |
| 공급자를 바꿀 때 저장된 키가 새 공급자·주소로 따라갈 수 있다 | 주소·CA·공급자가 바뀌면 키를 다시 받는다 — Anthropic은 400, OpenAI 호환은 저장된 키를 지운다(검사를 `validate` 앞으로) |
| 사설 IP의 http에 키를 둘 수 있다 | `validate`가 400, 클라이언트 생성이 한 번 더 막는다(루프백만) |
| 링크 로컬(169.254 — 클라우드 메타데이터)·호스트 이름 http | 받지 않는다(루프백 `localhost`만 이름 허용) |
| 모델 서버의 응답 크기·도구 호출 수·인자 크기·오류 몸 | 기존 상한(`response_cap`·`MAX_BLOCKS`·`MAX_TOOL_INPUT`·`MAX_ERROR_BODY`) 그대로, 호출 id·이름은 다듬고 잘못된 인자는 `bad_inputs` |
| `/api/ps` 엿보기 | 키 없이, 3초·64 KiB, 관리자 연결 시험에서만 |

남은 위험: 관리자가 정한 주소로의 SSRF는 기존과 같다(관리자만 바꾸고 감사·변경 기록에 남는다).

### 125-2 (병합 전, 전체 diff 손으로 훑음)

| 찾은 것 | 고침 |
|---|---|
| 몸을 `Bytes`로 받으면 상한 검사 전에 전역 한도(수 MiB)까지 메모리에 읽는다 | `to_bytes(body, 256 KiB)`로 읽으며 자른다 — 인증·빠르기 검사 뒤에만 읽는다 |
| 로그인한 브라우저가 다른 사이트에서 부르게 되는 길(CSRF·DNS 리바인딩) | 쿠키 요청은 401(토큰만), `Origin`이 있으면 같은 출처만(403) |
| `assistant.use` 없는 사용자도 도우미 도구를 쓸 수 있었다(라우트 규칙 없음) | `authz_routes`에 `POST /mcp` = `assistant.use`(viewer 403) |
| MCP 토큰이 자기가 만든 제안을 승인(사람 없는 쓰기) | 제안은 토큰 없는 새 대화에 둔다 — `allows(user, token)`이 막아 토큰에는 404, 웹 세션만 승인 |
| 제안 감사 줄의 대화 id가 비어 있었다(MCP에는 대화가 없다) | `ai.proposal.create`가 제안의 대화 id를 적는다 |
| 토큰 하나가 도구를 쏟아붓기 | 토큰마다 분당 120(429), 새 제안 대화는 기존 `may_create`(사용자당 수·분당 10), 도구 시한 10초·결과 상한 |
| 감사 기록 도구가 admin 아닌 토큰에 보임 | 목록에서 빼고, 불러도 보통 API가 403 |

남은 위험: 가명 가리기를 하지 않는다(그 토큰은 REST로 같은 값을 읽는다 — 설계대로). HTTP/2에서 `Host`가 없고 `Origin`만 있는 브라우저 요청은 403(보수적).

### 125-3 (병합 전, 전체 diff 손으로 훑음)

| 찾은 것 | 고침 |
|---|---|
| 비밀이 목록 안 칸이면 이력 마스킹(`$secret`)이 닿지 않는다 | 비밀을 `mcp_secrets` 맵으로 따로 두고 이력은 `Values(["mcp_secrets"])`, watch·Debug·보기에서 뺀다 |
| 주소만 바꿔 저장된 비밀을 다른 서버로 보내기 | 주소·머리가 바뀐 서버의 비밀은 따라가지 않는다(400 — 다시 넣는다), 없는 서버 이름의 비밀은 400 |
| 인증 머리 이름으로 요청의 꼴·세션을 바꾸기(`Host`·`Cookie`·`Mcp-Session-Id` …) | 예약 머리 이름은 400 |
| 바깥 결과의 프롬프트 주입 | `untrusted_content`로 감싸고 `note`·시스템 프롬프트 추가, 근거로 쓰지 않음, 바깥 도구는 쓰기 없음, 그 뒤의 제안에 `external_context` 경고 |
| 모델이 진짜 값을 인자에 넣어 바깥으로 | `mask_secrets` + 가명 규칙을 나가는 인자에 다시 적용 |
| 응답 폭탄·느린 서버 | 응답 1 MiB(SSE도 읽는 동안 셈), 요청 20초, 도구 256개·스키마 16 KiB·설명 500자, 결과는 `max_tool_result_bytes`, 차례의 도구 바이트 한도 |
| 바깥 서버가 내놓은 도구로 내장 도구 흉내 | 허용 목록만, 이름은 늘 `<서버>__<도구>`(내장 이름에는 `__`가 없다) |
| stdio | 없다 — `command` 같은 칸은 `deny_unknown_fields`로 400 |

남은 위험: 허용한 도구의 설명·스키마 글도 모델에 들어간다(500자·16 KiB로 자르고 "untrusted" 머리를 붙인다 — 허용 목록을 고르는 관리자가
판단). 사설 CA는 받지 않는다.
