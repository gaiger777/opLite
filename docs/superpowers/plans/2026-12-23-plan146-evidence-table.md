<!-- 상태: 완료 -->
# Orbivisor 계획 146: AI 도우미 근거 표

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans (Native). 단계는 `- [ ]`로 센다.

**Goal:** 목록을 돌려주는 도구(찾기·경보·경보 기록·Task 목록)의 결과를 서버가 **표**로 만들어 근거(`AiEvidence.table`)에 붙이고,
웹 AI 도우미가 답 아래에 그 표를 그린다. 모델은 줄을 옮겨 적지 않고 요약과 인용(`[e1]`)만 쓴다.

**배경(12-23):** "vm 목록 알려줘"의 답이 모델이 옮겨 적은 평문 목록이었다(노드는 UUID, "실행 중 (running)" 섞임). 값이 실제
API 결과가 아니라 모델의 글이라 틀릴 수 있고, 로컬 모델(qwen3)은 모양이 들쭉날쭉하다. 사용자가 방법 B(서버가 표를 만든다)를 골랐다.

**Architecture:** 도구 실행(`tools/exec.rs`)이 투영한 자료에서 순수 함수(`tools/table.rs`)로 표를 짓고 `Done.table`로 넘긴다.
`run_tool`이 근거에 붙인다 — 가명 가리기 **앞**의 값(사용자가 REST로 받는 값의 부분)이다. 모델에게 가는 결과에는
`"table_shown": true`만 더하고 프롬프트가 "줄을 다시 쓰지 말라"고 이른다. 웹은 `Turn.evidence` 가운데 표가 있는 것을 답 아래에 그린다.

**Tech Stack:** Rust(orbivisor-types·orbivisor-api, serde·utoipa), React/TS(web, i18next, `components/ui/table.tsx`).

## 설계

1. **타입(`orbivisor-types/src/ai.rs`):**
   ```rust
   pub struct AiTable { pub columns: Vec<AiTableColumn>, pub rows: Vec<AiTableRow>, pub more: u64 }
   pub struct AiTableColumn { pub code: String, pub label: String, pub kind: AiCellKind }
   pub enum AiCellKind { Text, Number, Time, ObjectKind, VmPhase, NodeState, TaskState, AlertSeverity, AlertState }
   pub struct AiTableRow { pub cells: Vec<Option<String>>, pub href: Option<String> }
   ```
   `AiEvidence.table: Option<AiTable>`(`skip_serializing_if = None`, `default`) — `AiEvidence`는 `deny_unknown_fields`가 아니라
   옛 노드는 칸을 무시한다(대화 이벤트 중계·저장 그대로). `code`는 칸 이름의 번역 키(`assistant.table.column.<code>`), `label`은
   영어 이름(모르는 code·CLI). `Time` 칸 값은 유닉스 밀리초 글, `Number`는 숫자 글. `more`는 표에 넣지 못한 줄 수(도구의 `more` +
   표 상한으로 자른 수).
2. **표 짓기(`orbivisor-api/src/ai/tools/table.rs`, 순수):** 상한 `MAX_ROWS = 50`, `MAX_CELL = 200`자(넘으면 `…`).
   - `search_table(items, node_names)`: 칸의 값 종류는 칸마다 하나라 VM 상태와 노드 상태를 나눈다 — `kind`(ObjectKind), `name`,
     `phase`(VmPhase, VM 줄), `node_state`(NodeState, 노드 줄), `node`(Text — `summary.node` id를 `node_names`로 이름, 모르면 id
     앞 8자), `vcpus`(Number), `memory_mib`(Number). 모든 줄이 빈 칸은 뺀다. 줄 `href`: `vm`→`/vms/{name}`, `node`→`/nodes/{name}`,
     그 밖은 `evidence::href(Object…)`의 목록 화면.
   - `alerts_table(alerts)`: `severity`(AlertSeverity)·`rule`·`subject`(종류/이름 — `subject.name`, 없으면 `subject.node`)·
     `state`(AlertState)·`since`(Time)·`value`(Number).
   - `alert_history_table(records)`: `at`(Time)·`rule`·`subject`·`state`(AlertState).
   - `tasks_table(tasks)`: `op`(Text)·`target`·`state`(TaskState)·`started_at`(Time)·`error`(Text). 줄 `href`는 `/tasks?task={id}`
     (지금 `EvidenceTarget::Task` 경로와 같은 것 — `evidence::href`를 쓴다).
3. **실행(`tools/exec.rs`):** `Done`에 `table: Option<AiTable>`. `find_objects`는 표에 VM 줄이 있고 노드를 읽지 않았으면 `GET /nodes`를
   한 번 더 읽어 이름 표를 만든다(실패하면 id 앞 8자 — 결과는 그대로 성공). `alerts`(지금·기록)와 `tasks`(목록, `id` 없을 때)도 표를 낸다.
   그 밖의 도구는 `None`.
4. **근거(`tools/dispatch.rs`·`evidence.rs`):** `EvidenceIds::assign`이 받은 표를 근거에 넣는다. 표가 있으면 모델 결과의 `data`
   객체에 `"table_shown": true`.
5. **프롬프트(`ai/prompt.rs` Answering):** "When a tool result says table_shown, the operator already sees its rows as a table under
   your answer: do not list the rows again; give the count and what stands out, and cite it."
6. **웹:** `assistant/EvidenceTable.tsx` — 차례가 끝난 뒤(`!running`) 표가 있는 근거마다 답 아래(근거 목록 위)에 머리 줄
   `[e1] 근거 이름`과 표. 칸 머리 `t("assistant.table.column."+code, {defaultValue: label})`, 값은 kind별:
   VmPhase→`vms.phase.*`, TaskState→`tasks.state.*`, AlertSeverity→`alerts.severity.*`, AlertState→`alerts.phase.*`,
   NodeState→`assistant.table.nodeState.*`, ObjectKind→`assistant.evidence.kind.*`(evidenceLabel과 같은 규칙), Time→로컬 시각
   (기존 시각 형식 함수), 모르는 값→글자 그대로. 첫 칸 중 `name` 칸은 줄 `href`가 `safeHref`를 지나면 링크. 모든 값은 `cleanText`.
   `more > 0`이면 표 아래 "외 N개 — 전체 보기"(근거 `href`). 넓은 표는 가로로 스크롤(`overflow-x-auto`), 셀은 줄바꿈하지 않음
   (`whitespace-nowrap`, 한국어 낱말 중간 줄바꿈 금지 규칙).
7. **schema.d.ts:** `pnpm gen:api`로 다시 만든다.

## 보안

- **새 읽기 없음(한 가지 빼고):** 표는 도구가 이미 그 사용자의 권한으로 읽은 투영 자료에서만 짓는다. `find_objects`의 노드 이름용
  `GET /nodes`도 같은 `Api`(같은 주체·감사 줄·`called`)로 읽는다 — 볼 수 없으면 403이고 id 앞 8자만 보인다.
- **숨은 객체:** `ai_tools.rs`의 `hidden_objects_never_show_in_any_tool_result`가 이미 근거 전체(JSON)를 숨은 이름으로 검사한다 —
  표도 근거 안이라 같은 시험이 막는다. 표가 실제로 생기는지도 그 시험 옆에서 본다.
- **가명:** 표는 사용자에게만 가고 모델에게 가지 않는다(가명 가리기 앞 값, 지금 근거 이름과 같다). 모델 결과에는 `table_shown`만 더한다.
- **그리기:** 웹은 표 값을 글자로만 그린다(React 이스케이프 + `cleanText`). 링크는 서버가 지은 `href`가 `safeHref`(같은 출처
  상대 경로)를 지날 때만. 남이 쓴 글(Task 오류 첫 줄)도 REST가 그 사용자에게 보이는 값이다.
- **크기:** 줄 50·셀 200자 상한 — 대화 파일(이벤트 기록)이 크게 늘지 않는다.
- **섞인 판:** 옛 노드는 `table`을 무시한다(옛 웹은 그리지 않을 뿐). 기능 표시는 필요 없다.

## Global Constraints

- 한국어 글: 낱말 중간 줄바꿈 금지, 짧은 이름은 한 줄, 만든 말 금지(`ko-wrap-and-terms`).
- 새 API 타입은 `orbivisord data_format` 시험을 돌린다(형식 지문 — 바뀌면 시험이 알려 주는 줄을 넣는다).
- 커밋은 경로를 지정해서(`git commit -a` 금지 — `web/tsconfig.tsbuildinfo`).

## Review Focus

1. 도구가 `more`를 준 목록 — 표의 `more`가 도구의 `more` + 표 상한으로 자른 수와 같아야 한다(`table.rs` 단위 시험).
2. VM과 노드가 섞인 찾기 결과 — VM 줄의 `node_state`, 노드 줄의 `phase`는 빈 칸(`None`)(단위 시험).
3. `GET /nodes`가 403인 사용자 — 찾기는 성공하고 노드 칸은 id 앞 8자(`ai_tools.rs` 범위 사용자 시험).
4. 셀에 200자 넘는 글·보이지 않는 문자 — 서버는 자르고, 웹은 `cleanText`(단위·웹 시험).
5. 표 없는 근거만 있는 차례 — 웹은 표 영역을 그리지 않는다(웹 시험).

---

### Task 1: 타입과 표 짓기

**Files:** Modify `crates/orbivisor-types/src/ai.rs`; Create `crates/orbivisor-api/src/ai/tools/table.rs` (`tools/mod.rs`에 `pub mod table;`).

**Interfaces — Produces:** `AiTable`·`AiTableColumn`·`AiTableRow`·`AiCellKind`(`serde rename_all = "snake_case"`, openapi ToSchema);
`AiEvidence.table: Option<AiTable>`; `table::{search_table(items: &[Value], nodes: &BTreeMap<String, String>) -> Option<AiTable>,
alerts_table(items: &[Value]) -> Option<AiTable>, alert_history_table(items: &[Value]) -> Option<AiTable>,
tasks_table(items: &[Value]) -> Option<AiTable>}` — 입력은 투영 자료의 `items`, 도구의 `more`는 호출한 쪽이 `with_more(t, n)`으로 더한다. 빈 목록이면 `None`.

- [ ] 단위 시험(`table.rs` 안): `search_mixed_rows_split_state_columns`(VM 줄 phase=running·node="node1", 노드 줄 node_state=online, 모두 빈 칸은 빠짐),
  `rows_are_capped_and_counted`(60개 → rows 50, more 10 + 도구 more), `long_cells_are_cut`(201자 → 200자 `…` 끝), `alerts_and_tasks_columns`.
- [ ] 구현 → `cargo test -p orbivisor-api --lib table` 통과.
- [ ] 커밋.

### Task 2: 도구·근거·프롬프트

**Files:** Modify `tools/exec.rs`(Done.table, find_objects 노드 이름), `tools/dispatch.rs`(근거에 표, `table_shown`), `evidence.rs`(`assign`이 표를 받음),
`ai/prompt.rs`(한 줄, prompt 시험의 문구 단언), `tests/ai_tools.rs`(표 시험).

- [ ] 시험 `find_objects_shows_a_table_with_node_names`(alice: VM 줄의 node 칸이 노드 이름, href `/vms/web-alpha`, 모델 결과에 `table_shown`),
  `tasks_and_alerts_have_tables`, 범위 사용자(`ci`)는 노드 칸이 id 앞 8자이고 성공. 숨은 객체 시험은 그대로 통과해야 한다.
- [ ] 구현 → `cargo test -p orbivisor-api --test ai_tools` 및 `--lib ai::` 통과.
- [ ] 커밋.

### Task 3: 웹 표

**Files:** Create `web/src/assistant/EvidenceTable.tsx`, `EvidenceTable.test.tsx`; Modify `Conversation.tsx`, `assistant/i18n/{ko,en}.json`, `web/src/api/schema.d.ts`(gen), `fixtures.ts`.

- [ ] 시험: 표 그리기(칸 머리 한국어, `running`→"실행 중", 이름 링크), `more` 줄과 전체 보기 링크, 위험한 href는 링크 아님, 표 없는 근거면 아무것도 없음.
- [ ] 구현 → `pnpm test -- assistant`·`pnpm lint`·`npx tsc -b` 통과.
- [ ] 커밋.

### Task 4: 문서·마무리

- [ ] `docs/guide/` AI 도우미 안내(근거 표 단락), `docs/index.md` 계획 줄. 보안 검토(하위 에이전트) → 고칠 것 고침 → 실행 기록.
- [ ] svctest 전체, main, 배포, 실험실에서 "vm 목록 알려줘" 화면 사진.

## 실행 기록

- 146-1(3ff2033c): 타입과 `table.rs`. 계획과 달리 표는 `Done`이 아니라 `EvidenceDraft.table`(빌더 `.table(…)`)에 담았다 — `Done`과
  `assign`의 꼴이 그대로다.
- 146-2(e7fa86dd): 찾기·경보·경보 이력·작업 목록. `ToolRun.tables`를 더했다 — 도우미 대화만 `true`, MCP 서버는 `false`(바깥 클라이언트는
  표를 그리지 않으므로 `table_shown`도 없다, `ai_mcp_server.rs` 단언). 폴더 viewer(앨리스)의 `/nodes`는 200 빈 목록이라 노드 칸이 id
  앞 8자다(시험이 REST 응답으로 기대값을 정한다).
- 146-3(cf38be47): 웹 `EvidenceTable.tsx`. 알림 상태 낱말은 `alerts.phase`에 `resolved`·`event`·`test`가 없어 도우미 문구
  `assistant.table.alertState`에 두었다. 객체 종류 낱말에 템플릿·라우터·유동 IP·부하 분산기를 더했다.
- 보안 검토(하위 에이전트, 12-23): high·medium 없음. 표는 이미 읽은 투영 자료에서 빼기만 하고, 알림 기록의 `target`·`error`는 쓰지
  않으며, 모델·MCP에 가지 않는다. 웹은 글자만·`safeHref`. 고친 low: L1 작업 목록에 `name` 칸이 없어 줄 링크가 보이지 않던 것(이름 칸이
  없으면 첫 칸에 링크), L2 MCP 호출에서도 표용 `GET /nodes`를 읽던 것(`exec::run`이 `tables`를 받는다). 남긴 것: 대화 기록 파일에 바이트
  상한이 없어 표(최악 약 210 KB)가 쌓일 수 있음(차례당 도구 30번 상한), 잘린 결과에도 `table_shown`(표는 다 보이므로 참).
