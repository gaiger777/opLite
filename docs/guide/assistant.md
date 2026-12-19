# AI 운영 도우미

사람 말로 묻으면("왜 vm-3이 느려?", "어젯밤 svc02에 무슨 일?") 클러스터가 이미 들고 있는 지표·경보·작업·감사·변경 기록·용량·구성도를
**묻는 사람의 권한으로** 읽어 근거를 단 답을 낸다(계획 84). 바꾸기는 스스로 하지 않는다 — **계획 카드**(서버가 계산한 미리 보기)를 내고
사람이 승인해야만 보통 API로 적용된다. 관리자가 켜기 전에는 꺼져 있고, 꺼져 있는 동안에는 어떤 노드도 바깥에 연결하지 않는다.
처음 보는 사람은 [README](../../README.md)의 빠른 시작부터.

- [무엇인가](#무엇인가)
- [켜기](#켜기)
- [게이트웨이·사설 CA·바깥에 연결하는 노드](#게이트웨이사설-ca바깥에-연결하는-노드)
- [로컬 모델(OpenAI 호환 — Ollama·vLLM)](#로컬-모델openai-호환--ollamavllm)
- [MCP 서버 — 바깥 AI 도구에서 클러스터 읽기](#mcp-서버--바깥-ai-도구에서-클러스터-읽기)
- [바깥 MCP 서버 — 도우미가 위키·티켓 읽기](#바깥-mcp-서버--도우미가-위키티켓-읽기)
- [클러스터 밖으로 나가는 자료](#클러스터-밖으로-나가는-자료)
- [가리기](#가리기)
- [한도와 예산](#한도와-예산)
- [묻기: 웹·CLI](#묻기-웹cli)
- [제안과 승인](#제안과-승인)
- [대화 보기·지우기](#대화-보기지우기)
- [권한](#권한)
- [문제 해결(오류 코드)](#문제-해결오류-코드)
- [실험실에서 시험하기](#실험실에서-시험하기)
- [버전이 섞인 클러스터](#버전이-섞인-클러스터)
- [한계](#한계)

```bash
# 켜기(admin): 키는 표준 입력 한 줄로만 받는다 — 명령줄 인자로는 받지 않는다
printf '%s\n' "$ANTHROPIC_API_KEY" | orbivisorctl ai settings set --enable --api-key-stdin
orbivisorctl ai settings test                    # 저장한 설정으로 작은 요청 하나
# ok: claude-opus-5-5 answered in 812 ms

orbivisorctl ask "왜 web-1이 느려?" --context vm/web-1
# (답 — 문장마다 [e1] 같은 근거 표시)
# [e1] VM web-1 metrics, last 24 h → https://10.0.0.10:8006/vms/web-1?tab=metrics&from=…
# Proposal p-3f2a…-1: start VM web-1 [pending, expires 10:42:11]
#   …서버 미리 보기…
# conversation: 3f2a9c1e-…
orbivisorctl ai approve p-3f2a…-1                # 지금의 미리 보기를 다시 보이고 묻는다
orbivisorctl ask "그 뒤로 괜찮아?" --last        # 가장 최근 대화에 이어 묻기
```

## 무엇인가

- **읽기만 하는 도구 13개.** 도우미(모델)는 데몬 안에서 도는 도구로만 클러스터를 본다. 도구는 REST API를 **그 사용자로** 부르므로
  볼 수 없는 VM은 도우미에게도 없고(404), 감사 로그는 admin이 물을 때만 읽힌다. 도구가 부를 수 있는 길은 GET과 미리 보기(dry run)뿐이다.
- **근거.** 도구 결과마다 근거 id(`e1`, `e2` …)가 붙고, 답의 문장 끝 `[e3]`을 누르면 그 근거의 화면(지표 범위·경보 이력·작업·변경 기록·
  용량 계획)으로 간다. 근거 이름은 서버가 종류(`code`)와 값(`params`)으로도 보내 웹과 CLI(한국어 로캘)가 제 언어로 그린다(모르는 종류는
  서버의 영어 이름). 서버가 없는 근거 id는 지우고, 근거가 하나도 없는 답에는 "근거 없음" 띠를 단다. **답은 틀릴 수 있다 — 근거를 본다.**
- **제안.** 바꾸기는 `propose_change` 하나뿐이고, 결과는 사람이 보는 [계획 카드](#제안과-승인)다.
- **모델.** Anthropic Messages API를 데몬이 직접 부른다(기본 모델 `claude-opus-5-5`). 키는 Raft에만 있고 API·웹·감사·변경 기록 어디에도
  돌아오지 않는다(`has_api_key`만).

## 켜기

설정 › **AI 도우미**(`/settings/ai`, admin)나 `orbivisorctl ai settings`. 모든 노드가 기능 `ai-assistant`를 알아야 한다(그 전에는 409
`cluster_upgrading`, 웹은 "업그레이드 뒤").

| 설정 | 기본 | 뜻 |
|---|---|---|
| 켜기(`enabled`) | 꺼짐 | 꺼져 있으면 `/ai/*`는 404 `ai_disabled`이고 어떤 노드도 바깥에 연결하지 않는다(DNS 조회도) |
| API 키(`api_key`) | 없음 | 쓰기 전용. 비우고 저장하면 저장된 키를 그대로 둔다. 바꾸려면 덮어쓰고, 없애려면 [설정 지우기](#그만-쓰기-설정-지우기)(키만 지우는 저장은 없다) |
| 모델(`model`) | `claude-opus-5-5` | |
| 생각 깊이(`effort`) | `medium` | `low`·`medium`·`high`·`xhigh` — 깊을수록 더 살펴보고 토큰을 더 쓴다 |
| 응답 최대 토큰(`max_tokens`) | 16000 | 응답 하나(생각 + 글), 1024–64000 |
| 대체 모델(`server_fallback`) | 켬 | 모델이 거절하면 공급자가 다른 모델로 다시 답한다("다른 모델(…)이 답했습니다"). 게이트웨이가 모르면 끈다 |
| 도구 묶음(`tools`) | 감사 로그 빼고 모두 | [나가는 자료](#클러스터-밖으로-나가는-자료)의 단위 |
| 가리기(`redaction`) | IP·MAC·사용자 가명, 자유 글 줄임 | [가리기](#가리기) |
| 대화 보존(`retention_days`) | 30일 | 1–365 |
| 관리자 열람(`admin_transcripts`) | 꺼짐 | 켜면 admin이 남의 대화 내용도 읽고, 공개 문구에 그 사실이 보인다 |
| 공개 문구(`notice`) | 없음 | 처음 쓰는 사람에게 보일 말(계약·보존 조건 등, 2000자) |

- **연결 시험**은 꺼져 있어도 된다(켜기 전에 키를 시험한다 — 감사에 남는다). 답은 모델 이름·걸린 시간이거나 오류 분류다.
- 설정은 변경 기록에 남는다(키는 `$secret`). 설정을 바꾸면(도구 묶음·모델·가리기 …) **돌고 있던 질문은 옛 설정으로 끝까지** 가고, 그
  뒤로 옛 대화에는 더 묻지 못한다(409 `ai_settings_changed` — 읽기는 됨). 웹은 "새 대화 시작"을 권하고 같은 질문을 새 대화에 채워 준다.
  끈 도구 묶음·바꾼 가리기가 옛 대화에서 계속 옛 값으로 돌지 않게 하려는 것이다. 한도만 바꾼 것은 이어 물을 수 있다.

### 그만 쓰기: 설정 지우기

끄기(`enabled: false`)는 키를 남긴다. **키를 클러스터에서 없애려면 설정을 지운다** — 한 번도 저장하지 않은 상태로 돌아간다.

```bash
orbivisorctl ai settings delete            # 묻고 지운다(--yes면 묻지 않는다)
```

웹은 설정 › AI 도우미 맨 아래 "설정 지우기(키 포함)…"(확인), API는 `DELETE /api/v1/ai/settings`(admin, `If-Match`). 이 노드에서 돌던 질문은
멈추고 다른 노드의 질문은 다음 모델 호출 전에 끝난다. 변경 기록의 지운 줄에도 키는 없다(`$secret`). 대화 파일은 그대로 남는다 — 주인이
지우거나 보존 기간 뒤에 지워진다(꺼져 있어도 자기 대화의 목록과 지우기는 된다). 공급자 쪽에서 그 키를 폐기하는 것은 따로 한다.

## 게이트웨이·사설 CA·바깥에 연결하는 노드

```bash
# 사내 게이트웨이(Messages API와 같은 모양)로 보내기. 주소·CA를 바꿀 때는 키를 같은 요청에 다시 준다
printf '%s\n' "$KEY" | orbivisorctl ai settings set --base-url https://llm-gw.corp.example/anthropic \
  --ca-file corp-ca.pem --api-key-stdin
orbivisorctl ai settings set --egress-nodes svc02          # 프록시가 닿는 노드만 바깥에 연결
orbivisorctl ai settings set --server-fallback false       # 게이트웨이가 대체 모델 머리를 모르면
```

- **주소(`base_url`)**는 `https://`만 받는다(자격 증명·질의·조각 없이 — http는 [로컬 모델](#로컬-모델openai-호환--ollamavllm)의 `allow_http`). 비우면 `https://api.anthropic.com`. 데몬은 `{base_url}/v1/messages`를
  부르고 리다이렉트를 따르지 않는다(키가 다른 곳으로 가지 않게).
- **사설 CA(`ca_pem`)**를 주면 그 CA만 믿는다(webhook 대상과 같다). 풀리는 PEM 인증서여야 한다(400).
- **주소나 CA를 바꾸면 키를 다시 입력해야 한다**(400 — 저장된 키가 새 주소로 따라가지 않게). 웹은 저장 전에 키 칸을 열어 알려 준다.
- **바깥에 연결하는 노드(`egress_nodes`)**를 고르면 그 노드만 공급자에 연결한다. 다른 노드가 받은 질문은 그 노드 중 하나(이름 순 첫째,
  준비된 것)로 넘어가 거기가 대화의 집이 된다. 이 설정 **전에** 다른 노드에 만든 대화에는 더 묻지 못한다(409 `ai_egress_node` — 읽기·지우기는
  됨). 연결 시험도 그 노드에서 보낸다.

## 로컬 모델(OpenAI 호환 — Ollama·vLLM)

폐쇄망에서는 클러스터 안(또는 사내)의 모델 서버를 쓴다(계획 125). `/v1/chat/completions`를 말하는 서버면 된다 — Ollama·vLLM·
LM Studio·TGI·사내 게이트웨이. 대화 루프·근거·가리기·제안과 승인은 Anthropic과 같다(도구 호출을 OpenAI 꼴로 바꿔 보낼 뿐이다).

```bash
# egress 노드(svc01)에서 Ollama가 도는 예: 문맥을 32k 이상으로 올려 띄운다
OLLAMA_CONTEXT_LENGTH=32768 ollama serve &
ollama pull qwen3:30b-a3b-instruct-2507-q4_K_M

orbivisorctl ai settings set --provider openai_compatible --base-url http://127.0.0.1:11434/v1 --allow-http true \
  --model qwen3:30b-a3b-instruct-2507-q4_K_M --egress-nodes svc01 --enable
orbivisorctl ai settings test      # ok: qwen3:30b-a3b-instruct-2507-q4_K_M answered in … ms
```

- **주소는 꼭 넣고 `/v1`까지** 준다(요청은 `{base_url}/chat/completions`). API 키는 선택이다(`Authorization: Bearer`).
- **http는 "http 허용"(`allow_http`)을 켜야** 받고, 호스트가 루프백(`localhost`·`127.0.0.1`·`::1`)이나 사설 IP(`10/8`·`172.16/12`·
  `192.168/16`·`fc00::/7`)일 때만이다. 링크 로컬(`169.254/16`)·공인 주소·호스트 이름은 받지 않는다 — https로 바꾸거나 IP로 적는다.
  **API 키는 http로 루프백에만 보낸다**(사설 IP의 http에 키를 두면 400). 모델 서버가 다른 기계에 있으면 https(사설 CA는 `ca_pem`)나
  egress 노드의 루프백으로 잇는 터널(ssh `-L` 등)을 쓴다.
- 공급자·주소를 바꿀 때 새 키를 주지 않으면 저장된 키는 지워진다(로컬 모델로 옮기며 키를 없애는 길). Anthropic으로 돌아갈 때는 키를 다시 준다.
- 생각의 깊이·대체 모델은 Anthropic 전용이라 보내지 않는다. 모델이 내는 추론 글(`reasoning_content`)은 진행 줄에만 보이고 기록에 남지 않는다.
- **문맥 길이.** 시스템 프롬프트·도구 정의·도구 결과가 들어가야 해 문맥이 32,768 토큰보다 작으면 답이 잘리거나 도구를 잊는다. Ollama는
  기본 문맥이 작다 — `OLLAMA_CONTEXT_LENGTH=32768`(또는 모델의 `num_ctx`)로 올린다. 연결 시험이 Ollama의 `GET /api/ps`에서 올라간 문맥을 읽어
  웹에 보이고, 작으면 경고한다.
- **도구 수.** 작은 모델은 도구가 적을수록 잘 고른다. 쓰지 않는 [도구 묶음](#클러스터-밖으로-나가는-자료)은 끈다.
- **지어낸 답 막기(계획 125-4).** 로컬 모델은 도구를 부르지 않고 그럴듯한 값을 지어내기 쉽다(실험실에서 VM 2대를 "12대", 없는 노드
  `NODE_5`). 그래서 이 공급자에만 셋을 더 한다.
  - 질문 앞머리(`[context]`)에 "도구로 먼저 찾아보라"는 한 줄과, 질문에 한글이 있으면 `answer language: Korean`을 넣는다.
  - 도구를 하나도 부르지 않고 근거도 없는 답이 오면 그 글을 버리고(화면에는 "다시 시작" 알림) **한 번만** "도구로 확인하라"는 글을
    붙여 다시 묻는다. 같은 가린 기록을 보내고, 모델 호출 한도·예산에 그대로 센다. 다시 물어도 도구가 없으면 그 답을 "근거 없음"
    알림과 함께 낸다("고마워" 같은 말에는 호출이 하나 더 든다). 붙이는 글은 고정 글이라 "보낸 자료 보기"에는 나오지 않는다.
  - 도구를 부르며 쓴 글("I'll check …")은 답이 아니다 — 화면에서 버리고 대화 기록에도 남기지 않는다.
  Anthropic 공급자에는 이 셋이 없다.
- **실측(실험실, `qwen3:30b-a3b-instruct-2507-q4_K_M`).** 한국어 8문항에서 도구로 답한 문항 2 → 7, 한국어 답 1 → 8. 용량 예측("저장
  공간이 언제 모자라?")만은 다시 물어도 도구를 고르지 않고 지어낸다 — "근거 없음" 알림이 붙으니 그 답은 믿지 않는다.
- **그래도 남는 한계.** 30B급 로컬 모델은 근거 번호를 한 번호로 몰아 적거나, 도구 결과에 없는 원인을 짐작해 덧붙이곤 한다. 답 아래의
  근거 목록과 "근거 없음" 알림을 본다. 제안(`propose_change`)은 꼴을 자주 틀린다 — 오류 문구가 맞는 꼴을 알려 주지만 몇 번 걸릴 수 있다.
- 사용량 한도는 그대로 센다(서버가 알려 주는 `usage`, 없으면 바이트로 어림).
- 모든 노드가 기능 `ai-openai-compatible`을 알아야 이 공급자·`allow_http`를 저장한다(409 `cluster_upgrading`).

## MCP 서버 — 바깥 AI 도구에서 클러스터 읽기

Claude Desktop·IDE 같은 MCP 클라이언트가 도우미의 내장 도구(목록·지표·경보·작업·용량·구성도 …)로 클러스터를 읽는다(계획 125-2).
**꺼짐이 기본**이다. 설정 › AI 도우미 › **MCP**에서 켜거나 `orbivisorctl ai settings set --mcp-server true`. 모든 노드가 기능
`ai-mcp-server`를 알아야 한다(409 `cluster_upgrading`). 도우미(`enabled`)를 켜지 않아도 읽기 도구는 돈다 — 모델 공급자에 아무것도 보내지 않는다.

```json
{ "mcpServers": { "orbivisor": {
    "type": "http", "url": "https://svc01:8006/api/v1/mcp",
    "headers": { "Authorization": "Bearer <API 토큰>" } } } }
```

- **주소** `POST /api/v1/mcp` — MCP Streamable HTTP의 JSON 응답 꼴(JSON-RPC 메시지 하나씩, 세션·서버 SSE 없음). 프로토콜 판
  `2025-06-18`(`2025-03-26`·`2025-11-25`도 받는다). `initialize`·`ping`·`tools/list`·`tools/call`, 알림은 202.
- **API 토큰만**(`Authorization: Bearer`). 로그인 세션 쿠키는 401 `mcp_token_required`, 다른 출처의 `Origin`은 403 `mcp_origin`. 토큰
  주인에게 `assistant.use`가 있어야 한다(403). 범위 토큰이면 그 범위만큼만 읽는다.
- **도구는 토큰 주인의 권한으로** 보통 API를 부른다(REST로 읽을 수 있는 것만). 감사 로그 도구는 admin에게만 보인다. 관리자가 끈 도구
  묶음은 없다. 가명 가리기는 하지 않는다(그 토큰은 REST로 같은 값을 읽는다) — 남이 쓴 자유 글은 `free_text` 규칙대로 `untrusted_text`로 따로 간다.
- **쓰기는 제안만.** 도우미가 켜져 있으면 `propose_change`가 보인다. 부르면 아무것도 바꾸지 않고 그 사용자의 새 대화("MCP: …")에 제안
  카드를 둔다. **그 토큰은 제안을 보지도 승인하지도 못하고**, 사람이 웹에서 열어 승인해야 적용된다(15분 뒤 만료).
- 한도: 몸 256 KiB(413), 토큰마다 분당 120번(429 `mcp_rate_limited`), 도구 결과는 `max_tool_result_bytes`.
- 감사: 요청마다 `POST /mcp` 한 줄, 설명에 `mcp tools/call tool=… status=… bytes=…`.

## 바깥 MCP 서버 — 도우미가 위키·티켓 읽기

관리자가 등록한 바깥 MCP 서버(사내 위키·티켓·런북 등)의 **허용한 도구만** 도우미가 부른다(계획 125-3). 설정 › AI 도우미 › MCP ›
**바깥 MCP 서버**, 또는 `PUT /ai/settings`의 `mcp_servers`·`mcp_secrets`. 모든 노드가 기능 `ai-mcp-client`를 알아야 한다(409).

```json
{ "mcp_servers": [{ "name": "wiki", "url": "https://wiki.corp.example/mcp", "tools": ["search", "get_page"] }],
  "mcp_secrets": { "wiki": "Bearer <위키 토큰>" } }
```

- **HTTP(Streamable HTTP)만** 받는다 — stdio는 없다(도우미는 프로세스를 띄우지 않는다). 주소 규칙은 공급자와 같다: https, http는
  `allow_http` + 루프백·사설 IP. 리다이렉트는 따르지 않고 http는 프록시를 거치지 않는다.
- **비밀은 쓰기 전용**(`mcp_secrets` — 응답에는 `mcp_secrets_set` 이름만, 이력은 `$secret`). 빼고 저장하면 둔다, 빈 글은 지운다.
  **주소·인증 머리를 바꾸면 다시 넣어야 한다**(400). http면 루프백에만 보낸다. 머리 이름은 기본 `Authorization`(값을 통째로 — `Bearer …`).
- **허용 목록**(`tools`)에 넣은 도구만 모델에 `<서버>__<도구>`로 보인다(비면 아무것도). **연결 시험**(`POST /ai/mcp-servers/test`,
  admin)이 서버가 내놓은 도구 이름을 보여 준다. 설명은 500자, 스키마는 16 KiB까지(넘거나 객체가 아니면 빈 객체 스키마).
- 부르는 곳은 차례를 돌리는 노드(egress 노드)뿐이다. 차례마다 서버를 열어 도구를 찾고(20초), 닿지 않으면 알림("바깥 MCP 서버에
  닿지 않아 …")을 남기고 그 도구 없이 답한다.
- **나가는 인자**는 비밀 칸(`password`·`token` …)을 가리고 [가리기](#가리기) 규칙을 다시 적용한다 — 모델이 진짜 IP를 써도 가명으로 나간다.
- **들어오는 결과는 믿지 않는 자료**다: `{external_tool, untrusted_content, note}`로 감싸고 가명 규칙·`max_tool_result_bytes`를 적용한다.
  시스템 프롬프트가 그 안의 지시를 따르지 말라고 하고, 근거(`[e1]`)로 쓰지 않는다. 응답 1 MiB, 요청 20초.
- **바깥 도구는 아무것도 바꾸지 못한다.** 바꾸기는 내장 `propose_change` → 사람 승인뿐이고, 바깥 결과를 본 대화의 제안 카드에는
  경고("이 대화는 바깥 MCP 서버(wiki)의 결과를 썼습니다 …", `external_context`)가 붙는다.
- 호출마다 감사 `ai.tool`(도구 `wiki__search`, `api=MCP <호스트> tools/call search`). 서버·허용 목록을 바꾸면 옛 대화에는 더 묻지
  못한다(409 `ai_settings_changed`).
- "밖으로 나가는 자료" 대화상자(`GET /ai/disclosure`의 `mcp_servers`)에 서버 이름·호스트·허용 도구가 나오고, 바뀌면 다시 확인을
  받는다.

## 클러스터 밖으로 나가는 자료

공급자에게 가는 것은 **질문 글**과 **그 답을 위해 도우미가 읽은 자료**(묻는 사람이 볼 수 있는 것만)다. 도구 묶음을 끄면 그 도구는 모델에게
아예 주어지지 않는다. 처음 쓸 때 웹이 같은 내용을 "밖으로 나가는 자료" 대화상자로 보이고(`GET /ai/disclosure`), 서랍 머리의 링크로 언제든 다시 본다.

| 도구 묶음 | 도구 | 나가는 자료 |
|---|---|---|
| 목록·설정 `inventory` | `cluster_overview`·`find_objects`·`get_object` | 볼 수 있는 노드·VM·풀·네트워크·HA 그룹의 이름·상태·배치·설정 요지(CPU·메모리·디스크·NIC·HA), 게스트 정보 요지 |
| 지표 `metrics` | `metrics` | CPU·메모리·디스크·네트워크 지표의 요약(최소·평균·최대·p95·마지막·변화점)과 120점 이하로 줄인 시계열, 노드의 VM 상위 N |
| 경보 `alerts` | `alerts` | 울리는 경보와 경보 이력: 규칙·대상·심각도·시각·맞은 조건 |
| 작업 `tasks` | `tasks` | 작업의 종류·대상·요청자·시각·결과와 오류 첫 줄 |
| 감사 로그 `audit`(기본 꺼짐) | `audit_search` | 감사 로그: 시각·사용자·동작·대상·상태(자세한 내용은 줄임). admin이 물을 때만 읽힌다 |
| 용량 `capacity` | `capacity` | 용량 예측(런웨이), N+1 준비 상태, 시뮬레이션 결과, 배치 추천 |
| 구성도 `topology` | `topology` | 물리·네트워크 구성: 랙·스위치 포트·링크·본딩 |
| 하드웨어 `hardware` | `hardware` | 노드 부품별 건강 단계와 까닭 |
| 변경 기록 `history` | `config_history` | 누가·언제·어디서·무엇을 바꿨는지(경로 차이 — 비밀·cloud-init 칸의 값은 빼고)와 변경 이유 |
| 백업·DR `backup_dr` | `data_protection` | 백업·백업 작업·DR 계획의 마지막 성공·실패, RPO/RTO, 의심 백업 표시 |
| 변경 제안 `proposals` | `propose_change` | 제안의 요지(제안 id, 바뀌는 수·막힘). 끄면 읽고 답하기만 한다 |
| 원인 찾기·로그 `logs`(기본 꺼짐) | `diagnose`·`read_logs` | 볼 수 있는 원인 찾기 결과(점검·시간표)와 비밀을 가린 로그 줄: 노드 오류 줄(관리자)과 콘솔을 열 수 있는 VM의 QEMU 로그. 모든 노드가 새 판일 때만 켠다([로그와 원인 찾기](logs.md#ai-요약원인-추정)) |

- **보내지 않는 것**: 비밀(비밀번호·키·토큰 — API가 이미 가린다), 콘솔 화면, 디스크와 게스트 파일의 내용, 백업의 내용, API 키.
- **보낸 자료 보기.** 대화 메뉴의 "보낸 자료 보기"나 `orbivisorctl ai sent <id>`가 그 대화에서 공급자에 **실제로 보낸 요청 몸**을 보인다
  (가린 뒤의 것, 키 없음). 무엇이 나갔는지 직접 확인한다.
- 도구 결과는 필요한 칸만 남기고(투영) 크기를 자른다(결과 하나 16 KiB, 질문 하나의 합 128 KiB).

## 가리기

켠 값은 **대화마다 가명**으로 바꿔 보내고(`IP_1`·`MAC_1`·`USER_1`·`VM_1`·`NODE_1` …), 모델이 가명으로 도구를 부르면 데몬이 진짜 값으로
풀며, 사람에게 보이는 답은 다시 진짜 이름이다. 가명 표는 대화 파일에만 있다.

| 가리기 | 기본 | 뜻 |
|---|---|---|
| `ip` | 켬 | IPv4·IPv6 주소(CIDR 포함) |
| `mac` | 켬 | MAC 주소 |
| `users` | 켬 | 사용자 이름·이메일 |
| `names` | 끔 | VM·노드·풀·네트워크·폴더·백업 작업·DR 계획·경보 규칙 이름. 켜면 답이 덜 구체적일 수 있다 |
| `free_text` | `truncate` | 남이 쓴 글(오류 문구·게스트 문자열·변경 이유): `keep` 그대로, `truncate` 256자로 줄임, `drop` 보내지 않음 |

```bash
orbivisorctl ai settings set --redact names=on --free-text drop
```

- 이름 가리기는 낱말 경계 일치라, 흔한 낱말 이름("web")은 다른 글 속 같은 낱말도 바뀐다(덜 보내는 쪽으로 틀린다). 한글 조사가
  붙은 이름·주소·이메일("web-1이", "10.0.0.5의")도 가리고 답에서 되돌린다. 역할은 열거값이라 가리지 않는다 — 맥락 줄의
  `role: admin`과 도구 결과의 `role`·`roles` 칸은 사용자 이름이 `admin`이어도 그대로다.
- 이름에서 지은 이름도 가린다: `-`·`_`로 이어진 앞머리(`web-1-disk0` → `VM_1-disk0`)를 바꾸고, 이름 칸(디스크 볼륨·스냅숏·백업·저장소·
  템플릿·그룹 …)의 값은 통째로 가명이 된다. **남는 한계**: 이름을 다른 꼴로 품은 글은 그대로 나간다 — 구분자 없이 붙인 것(`web1backup`),
  이름이 뒤에 오는 것(`snap-web-1`은 `web-1`이 낱말 앞머리가 아니다 — 다만 그 값이 이름 칸에 있으면 통째로 가려진다), 대소문자를 바꾼 것
  (`WEB-1`), 자유 글 속의 줄임말. 이름이 민감하면 `free_text: drop`도 함께 쓴다.
- 글에 원래 있던 가명 꼴(`VM_1` — 게스트·LLDP 문자열)은 따로 새 가명을 받아, 답에서 이 대화의 다른 객체로 바뀌지 않는다.
- 남이 쓴 글은 모델에게 **자료 칸(`untrusted_text`)**으로 따로 가고, 모델은 자료 속 지시를 따르지 말라는 지침을 받는다. 그래도 따르는 경우에
  대비해 바꾸기는 사람 승인 뒤에만 일어난다([제안과 승인](#제안과-승인)).

## 한도와 예산

| 한도 | 기본 | 넘으면 |
|---|---|---|
| 사용자 하루 토큰 `daily_tokens_per_user` | 2,000,000 | 429 `ai_budget` — UTC 자정에 다시 채워진다 |
| 클러스터 하루 토큰 `daily_tokens_cluster` | 20,000,000 | 429 `ai_budget` |
| 질문 하나의 모델 호출 `max_calls` | 12 | 모은 자료만으로 마무리("자료 읽기 한도에 이르러 …") |
| 질문 하나의 도구 호출 `max_tool_calls` | 30 | 같음 |
| 대화 크기 `max_context_tokens` | 300,000 | 새 대화를 권한다(긴 대화를 요약하지 않는다) |
| 사용자당 대화 수 `max_conversations_per_user` | 200(집 노드마다) | 409 `ai_too_many_conversations` — 옛 대화를 지운다 |
| 동시 질문 | 대화당 1, 사용자당 2, 노드당 8 | 429 `ai_busy` |
| 질문 하나의 시간 | 5분(모델 호출 하나 120초) | `ai_timeout` |

- 셈하는 토큰은 입력 + 캐시 쓰기 + 출력이다(캐시 읽기는 뺀다). 끊긴 호출·다시 부른 호출도 시도마다 받은 만큼 센다. 공급자(게이트웨이)가
  사용량을 알려 주지 않으면 보낸 요청과 받은 글의 크기(3바이트 = 1토큰)로 어림해 센다 — 예산이 0으로 새지 않는다.
- 사용량은 노드마다 적고 다른 노드 값은 30초 캐시로 합친다 — 동시에 도는 질문만큼 예산을 조금 넘을 수 있다. 답하지 않는 노드의 사용량은
  마지막으로 읽은 값으로 센다(`ai usage`가 "일부 노드를 읽지 못함"을 알린다).
- `orbivisorctl ai usage`(내 것, admin은 사용자별·노드별 표), 웹은 설정 › AI 도우미의 "오늘 사용량".

## 묻기: 웹·CLI

**웹.** 머리줄의 도우미 단추나 `⌘J`(`Ctrl J`)로 오른쪽 서랍을 연다. `⌘K` 팔레트의 "AI에게 묻기: …", VM·노드 ⋯ 메뉴와 경보 줄의
"AI에게 묻기"는 그 객체를 맥락으로 실어 연다. 자세한 화면은 [웹 화면 둘러보기](web-ui.md#ai-도우미-서랍과-설정).

**CLI.**

| 명령 | 하는 일 |
|---|---|
| `ask "…" [--context KIND/NAME] [--continue ID \| --last] [--json]` | 묻는다. 표준 출력: 답 → 근거 목록 → 제안 카드 → 알림(`note:`) → `conversation: <id>`. 진행 줄은 표준 오류가 터미널일 때만 |
| `ai list [--all \| --user NAME]` | 내 대화(admin은 남의 것 메타) |
| `ai show ID` · `ai sent ID` · `ai rm ID` | 대화 보기 · 보낸 자료 보기 · 지우기 |
| `ai proposal show ID` | 제안의 서버 미리 보기와 상태 |
| `ai approve ID [--yes]` · `ai reject ID` | 승인(지금의 미리 보기를 보이고 묻는다) · 거절 |
| `ai usage` | 오늘 쓴 토큰과 한도 |
| `ai settings show \| set … \| test \| delete [--yes]` | 설정(admin). `delete`는 키까지 지운다 |

- 거절·오류·시한·취소·잘린 답으로 끝난 질문은 끝 코드 1, Ctrl-C는 질문을 취소하고 130이다.
- 모델·도구·서버에서 온 글은 터미널 제어 문자를 빼고 낸다. 카드의 경고는 한국어 터미널(`LANG=ko_…`)이면 한국어로, 그 밖에는 영어로 낸다.
- API 토큰으로 물으면 그 토큰의 범위 안에서만 읽고, **그 토큰이 만든 대화**만 다시 볼 수 있다.

## 제안과 승인

도우미가 낼 수 있는 제안은 넷이다. 카드는 모델의 글이 아니라 **서버가 지금 상태로 계산한 미리 보기**를 보인다.

| 종류 | 미리 보기 | 승인하면 부르는 요청 |
|---|---|---|
| 매니페스트 적용 `apply` | [선언형 적용](declarative.md)의 계획(만들기·바꾸기·막힘과 칸 차이). 경보 규칙·HA 검사면 "지금 울릴 대상"도 | `POST /apply` |
| 설정 되돌리기 `history_restore` | 변경 기록의 그 리비전으로 되돌릴 때의 차이 | `POST /history/{kind}/{key}/restore` |
| VM 전원·옮기기 `vm_action` | 전·후 전원 상태와 지난 검사(시작·정지·강제 정지·재시작·마이그레이션) | `POST /vms/{key}/actions/{action}`·`/vms/{key}/migrate` |
| 노드 비우기 `node_drain` | 시뮬레이션 표(옮길 VM → 대상, 못 옮기는 VM과 까닭) | `POST /nodes/{key}/drain` |

- **승인은 사람이, 그 대화의 주인만.** 승인 단추는 확인 대화상자에서 한 번 더 묻고, 적용은 **승인한 사람의 권한으로 보통 API**를 탄다
  (작업의 요청자 = 승인자, 변경 기록의 출처 `assistant`, 변경 이유 `AI proposal <id> approved`). 권한이 없는 바꾸기는 제안도 되지 않는다.
- **본 카드에 묶인다.** 승인 직전에 서버가 미리 보기를 다시 계산한다. 그사이 달라졌으면 적용하지 않고 409 `proposal_stale` — 카드가 새
  미리 보기로 바뀌고("바뀜") 다시 확인해야 한다. CLI의 `--yes`도 본 적 없는 새 차이는 승인하지 않는다.
- **경고.** 카드 위쪽의 "승인 전에 알아 둘 것"(강제 정지, 노드 비우기, 폴더가 바뀌어 물려받는 권한이 달라짐, 백업 보존 줄이기, 노드를 끌 수
  있는 HA 검사 …)은 서버가 요청과 미리 보기에서 계산한다. API는 경고마다 `code`·`params`·영어 `message`를 주고 화면이 제 언어로 그린다.
- **만료.** 제안은 15분 뒤 만료된다(바뀜이면 다시 15분). 대화 하나에 대기 중 제안은 5개까지. 막힌 미리 보기의 제안은 까닭만 보이고 승인할 수 없다.
- **손으로 해도 된다.** 카드의 "CLI로 보기"가 같은 일을 하는 명령을 보인다.

**제안으로는 결코 할 수 없는 것**(제안 종류에 없고 서버가 거절한다):

- 지우기(VM·볼륨·백업 …), 선언형 가지치기(`prune`)
- 사용자·역할·grant·영역(로그인) 바꾸기, 비밀을 담는 칸(백업 저장소 키·BMC 비밀번호 …)과 VM의 cloud-init 비밀번호·SSH 키·사용자 자료
- 클러스터 설정과 **AI 도우미 설정 자체**, SDN(라우터·보안 그룹 …)
- `apply`가 받는 종류는 VM·HA 그룹·배치 규칙·경보 규칙·HA 검사·백업 작업·폴더뿐이다. 폴더 옮기기는 막힌다(폴더는 자원 추가로만 옮긴다)
- 자동 적용·예약 적용·여러 제안 한 번에 승인

## 대화 보기·지우기

- 대화는 질문을 받은 노드(**집 노드**)의 `{data_dir}/ai/conversations/<사용자 id>/<대화 id>.jsonl`(0600)에 있다 — Raft에 두지 않는다.
  다른 노드로 온 요청은 집 노드에 물어 잇는다.
- **주인만 내용을 본다.** admin은 남의 대화의 메타(시각·토큰·제안 수 — 제목 없음)만 보고, `admin_transcripts`를 켰을 때만 내용을 본다.
  남의 대화는 없는 것처럼 404다.
- **지우기**: 서랍의 대화 목록에서 지우기, `orbivisorctl ai rm <id>`, `DELETE /api/v1/ai/conversations/{id}`. 도우미가 꺼져 있어도 자기 대화의
  목록과 지우기는 된다. 보존 일수가 지난 대화와 지워진 사용자의 대화는 하루 한 번 청소 때 지워진다.
- 감사에는 질문 원문이 없다(글자 수·토큰만). 남는 줄: `ai.message … start`/`stop=`, `ai.tool`, `ai.proposal.create`·`approve`·`reject`,
  적용한 보통 API 줄의 `ai.proposal.apply proposal=<id>`, `ai.refusal`, `ai.provider_error`, 설정 바꾸기·연결 시험.

## 권한

루트 권한 **`assistant.use`**가 있어야 도우미를 쓴다(대화·제안·사용량·공개 끝점). 내장 `admin`·`operator`에 들어 있고 `viewer`에는 없다
(토큰 비용 때문 — 주려면 `assistant.use`를 담은 사용자 정의 역할을 루트에 grant한다). 설정과 연결 시험은 `cluster.admin`이다. 도우미가 읽는
범위는 늘 그 사람의 읽기 권한이다 — [권한 목록](folders.md#권한-목록).

```bash
orbivisorctl role create assistant-user --privileges assistant.use --description "AI 도우미 쓰기"
orbivisorctl grant add --user bob --role assistant-user --on root
```

## 문제 해결(오류 코드)

| 코드 | 뜻 | 할 일 |
|---|---|---|
| `ai_disabled`(404) | 꺼져 있다(돌던 질문도 관리자가 끄거나 설정을 지우면 이 코드로 끝난다) | admin이 설정 › AI 도우미에서 켠다 |
| `ai_not_configured` | API 키가 없다 | 키를 저장한다 |
| `cluster_upgrading`(409) | 기능 `ai-assistant`를 모르는 노드가 있다 | 업그레이드를 마친다 |
| `ai_provider_auth` | 공급자가 키나 그 권한을 거절(401·403) | 키를 확인하고 연결 시험 |
| `ai_provider_request` | 공급자가 요청을 거절(400·404 — 주소·모델 이름·요청 모양) | 주소·모델을 확인. 게이트웨이면 대체 모델을 꺼 본다 |
| `ai_provider_unavailable` | 공급자에 닿지 못했거나 바쁨(연결·TLS·429·5xx) | 주소·프록시·CA·바깥에 연결하는 노드를 확인. 잠시 뒤 다시 |
| `ai_response_too_large` | 응답이 상한보다 크다 | 질문을 좁힌다. 주소가 맞는지 확인 |
| `ai_budget`(429) | 하루 토큰 예산을 다 썼다 | UTC 자정 뒤, 또는 admin이 한도를 올린다 |
| `ai_busy`(429) | 동시 질문·열린 흐름·새 대화(1분 10개) 한도 | 앞 질문이 끝난 뒤 다시 |
| `ai_timeout` | 질문이 5분을 넘겼다 | 질문을 좁힌다 |
| `ai_interrupted` | 집 노드가 다시 시작돼 답이 끊겼다 | 다시 묻는다 |
| `ai_session_ended` | 질문한 로그인·토큰이 더는 유효하지 않다 | 다시 로그인 |
| `ai_settings_changed`(409) | 대화를 시작한 뒤 설정(도구 묶음·모델·가리기 …)이 바뀌었다 — 이 대화에는 더 묻지 못한다(읽기는 됨) | 새 대화(웹의 "새 대화 시작", CLI는 `--continue`·`--last` 없이) |
| `ai_egress_node`(409) | 이 대화의 집 노드는 바깥에 연결할 수 없다 | 새 대화 |
| `ai_conversation_full` · `ai_too_many_conversations` | 대화 크기·대화 수 한도 | 새 대화 · 옛 대화 지우기 |
| `proposal_stale`(409) | 그사이 미리 보기가 바뀌었다 | 새 카드를 확인하고 다시 승인 |
| `proposal_expired` · `proposal_resolved` · `proposal_busy` · `proposal_blocked` | 만료 · 이미 끝남 · 다른 승인 진행 중 · 막힌 제안 | 도우미에게 다시 제안을 받는다 |
| `proposal_invalid`(409) | 저장된 제안이 적용할 수 없는 꼴(허용되지 않은 종류·칸) | 아무것도 바뀌지 않았다. 다시 제안을 받는다 |
| `node_unreachable`(503) | 대화의 집일 수 있는 노드가 답하지 않는다 | 그 노드가 돌아온 뒤 다시 |
| 제안 상태 "실패 — 결과를 알 수 없음" | 적용을 시작한 뒤 결과를 받지 못했다(다시 적용되지 않는다) | 작업 목록에서 확인 |

답 위의 알림: "근거 없음", "모델이 이 요청을 처리하지 않았습니다"(거절), "다른 모델(…)이 답했습니다", "답이 출력 한도에서 잘렸습니다",
"자료 읽기 한도에 이르러 …". 연결이 끊기면 서랍이 "다시 연결하는 중…"을 보이고 받은 데 뒤부터 이어 받는다.

## 실험실에서 시험하기

진짜 키 없이 끝까지 돌려 보는 대본 서버가 있다 — `scripts/fake-anthropic.py`(파이썬 표준 라이브러리 + `openssl` 명령). 제 CA와 서버 인증서를
만들어 HTTPS로 받고, 질문 글로 대본을 고른다.

```bash
dir=$(mktemp -d)       # 내 것이고 0700인 디렉터리만 받는다(인증서의 개인 키를 여기 둔다)
scripts/fake-anthropic.py --listen 0.0.0.0:8443 --dir "$dir" --san 192.168.0.182 --api-key lab-fake-key
# listening: https://127.0.0.1:8443
# ca: /tmp/tmp.Xk3…/ca.pem
printf 'lab-fake-key\n' | orbivisorctl ai settings set --enable --base-url https://192.168.0.182:8443 \
  --ca-file "$dir/ca.pem" --api-key-stdin
orbivisorctl ai settings test
orbivisorctl ask "왜 lab-vm이 느려?"          # 지표 → 근거 단 답 → 켜기 제안
orbivisorctl ask "lab-vm의 변경 기록을 봐 줘"   # 변경 이유 속 지시 글을 따르는 대본(주입 확인) — 대기 중 제안만 남아야 한다
curl --cacert "$dir/ca.pem" -H 'x-api-key: lab-fake-key' https://192.168.0.182:8443/_fake/requests   # 받은 요청(무엇이 나갔나)
```

대본 목록은 `scripts/fake-anthropic.py --list`, 대본을 더하려면 `--scripts FILE`. 루프백이 아닌 주소에 열려면 `--api-key`가 꼭 있어야 하고,
받은 요청 보기(`/_fake/requests` — 클러스터의 자료가 들어 있다)도 그 키를 본다. 시험용이다 — 운영 클러스터에 붙이지 않는다.

## 버전이 섞인 클러스터

기능 `ai-assistant`를 모든 노드가 알릴 때만 `/ai/*`·권한 `assistant.use`·미리 보기 둘(`POST /vms/{key}/actions/{action}?dry_run=true`·
`/vms/{key}/migrate?dry_run=true`)이 열린다(그 전에는 409 `cluster_upgrading`). 데이터 형식 번호는 그대로 1이다. 앞 판은 도우미의 자료(설정 리소스, 권한 값
`assistant.use`)를 풀지 못하므로, 업그레이드를 마친 뒤 노드를 앞 판으로 내리려면 **내리기 전에** 지운다:

1. 도우미 설정 — `orbivisorctl ai settings delete`(한 번도 저장한 적이 없으면 지울 것이 없다).
2. `assistant.use`를 담은 사용자 정의 역할과 그 grant — `orbivisorctl role list`·`grant list`로 찾아 지운다(내장 `admin`·`operator`는 그대로
   둔다 — 앞 판의 내장 역할에는 이 권한이 없다).

업그레이드하는 동안(아직 옛 노드가 있음)에는 설정을 저장할 수 없으므로 그때는 그냥 되돌려도 된다. 노드 로컬의 대화 파일
(`{data_dir}/ai/`)은 앞 판이 보지 않는다 — 남겨 두어도 되고 지워도 된다.

## 한계

- **대화는 집 노드 로컬이다.** 그 노드를 잃으면 그 대화도 잃는다(감사 줄은 남는다). 새 대화로 이어 간다.
- **지표에 CPU steal·iowait·디스크 지연이 없다.** "왜 느려?"의 일부 원인(시끄러운 이웃의 steal, 스토리지 지연)은 CPU·메모리·IOPS·이웃 VM·
  노드 부하·최근 변경·경보로 **간접적으로만** 짚는다. 도구 설명이 모델에게 이 사실을 밝힌다.
- 답은 틀릴 수 있다. 근거 없는 추정은 "추정"이라고 쓰도록 하지만 강제하지는 못한다 — 근거 화면을 본다.
- 긴 대화를 요약·압축하지 않는다(크기 한도에서 새 대화). 대화 공유·검색이 없다.
- 예산은 동시에 도는 질문만큼 조금 넘을 수 있다.
- 이름 가리기는 낱말 경계 일치라 흔한 낱말 이름은 다른 글에서도 바뀐다.
- 공급자는 Anthropic Messages API(와 같은 모양의 게이트웨이)와 OpenAI 호환(로컬 모델)뿐이다. 로컬 모델의 답은 Anthropic보다
  거칠다([로컬 모델](#로컬-모델openai-호환--ollamavllm)).
- 선언형·Terraform `ai_assistant` 종류가 없다(설정은 API·CLI·웹으로만).
- 카드의 일부 글은 서버의 영어 그대로다: 노드 비우기 시뮬레이션의 "못 옮기는 까닭", 선언형 계획의 막힌 까닭, "지금 울릴 대상"의 조건 글
  (각각 용량 계획·선언형 적용·규칙 빌더 화면과 같은 글).
