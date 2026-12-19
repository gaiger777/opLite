# 계획 138-4 — 요약·원인 추정(AI): 도구 `diagnose`·`read_logs`, 원인 찾기 화면 단추, 외부 공급자 알림

가지 `feat/plan138-ai`(작업 공간 `~/ai-pjt/opLite-wt/ws138d`, 138-1·138-2·138-3이 든 main 46396f35 위). 설계
`docs/superpowers/specs/2026-12-19-plan138-logs-diagnosis-design.md` §4 요약·원인 추정(AI)·§보안의 넷째 조각.

원칙
- **같은 길**: 도우미 도구는 데몬 안에서 그 사용자의 주체로 보통 API 라우터를 부른다(계획 84 §5.2 `dispatch::Api`). 새 도구도
  `GET /diagnose`·`GET /nodes/{key}/logs`·`GET /vms/{key}/logs`를 허용 표(`AI_ROUTES`)에 더해 그대로 부른다 — 권한(경로표:
  노드 로그 루트 `cluster.admin`, VM 로그 `vm.console`, 원인 찾기 `Read`)·가림(`log_mask`)·사용자별 속도 제한(`log_reads`
  초당 5번)·감사(`node.logs.read`·`vm.logs.read`)가 REST와 한 코드다. 다시 짜지 않는다.
- 도구 결과는 기존 투영 → 근거(`evidence.rs`) → 자유 글 꺼내기(`split_free_text` — 로그 글은 `message`·`text` 칸이라 늘
  `untrusted_text`) → 가명(`redact.rs`)을 그대로 지난다.
- 새 저장 형식 없음.

## 도구

| 도구 | 묶음 | 입력 | 부르는 길 | 내는 것 |
|---|---|---|---|---|
| `diagnose` | `tasks` | `kind`(vm·node·task·alert), `id`, `at`? | `GET /diagnose` | 대상·증상·시각·창, 점검(id·상태·제목 코드·까닭 코드·값·글), 시간표(시각·갈래·수준·제목 코드·값·글), notes. 링크(`href`)는 뺀다 |
| `read_logs` | `tasks` | `kind`(node·vm), `name`, node: `source`?(기본 orbivisord)·`level`?(error·warning, 기본 error)·`range`/`since`/`until`·`search`?; vm: `run`?(current·previous); `limit`?(1~200, 기본 100) | node: `GET /nodes/{key}/logs`, vm: `GET /vms/{key}/logs`(`kind=qemu`·`qemu_previous`만 — 직렬 콘솔은 못 고른다) | node: 줄(시각·수준·유닛·글)·`more`; vm: 있나·잘렸나·끝 줄들(많아야 `limit`줄) |

- 묶음: **새 묶음을 만들지 않고 `tasks`에 넣는다.** `AiToolGroup`에 값을 더하면 저장된 설정(`AiAssistantSpec.tools`)을 옛 노드가
  못 읽어 기능 상수·판 섞임 처리가 든다. 원인 찾기는 실패한 작업을 따라가는 도구라 `tasks`가 가깝다. 공개 화면의 `tasks` "보내는
  자료" 글에 원인 찾기 결과와 가린 로그 줄을 더한다(서버 `sends()`·웹 ko/en).
- 근거: `diagnose` → `/diagnose?kind=&id=&at=`(코드 `diagnose`), `read_logs` 노드 → `/nodes/{노드}?tab=logs`(코드 `node_logs`),
  VM → `/vms/{VM}?tab=logs`(코드 `vm_logs`). 웹 `assistant.evidence.label`에 세 코드.
- 시스템 프롬프트: 도구 목록 글에 "diagnosis and logs"를 더하고 "장애·실패: `diagnose` 먼저, 더 필요하면 `read_logs`" 순서를 한
  줄 더한다(지문 값 고침 — 진행 중 대화 캐시가 한 번 깨진다).
- MCP 서버: 다른 읽기 도구와 같이 그대로 보인다(그 토큰은 REST로 같은 것을 읽는다 — 권한·가림·속도 제한·감사가 같다).

## 감사

REST 처리기가 이미 적는다. 도우미가 부른 것이면(요청 확장 `AiCallTag` — 데몬 안에서만 만들 수 있다) 감사 줄 detail 끝에
`assistant conversation=… turn=… call=…`을 붙인다(`node.logs.read`·`vm.logs.read`, 원인 찾기 안의 `via=diagnose` 줄도).

## 웹

- `/diagnose` 머리 오른쪽 동작에 "요약·원인 추정"(아이콘 Sparkles, "새로 읽기" 앞). 보이는 조건: 루트 `assistant.use`
  (`useAssistantAllowed`) **그리고** `GET /ai/disclosure`가 답함(켜짐 — 꺼지면 404 `ai_disabled`) **그리고** 공개의 도구 묶음에
  `tasks`가 있음(없으면 도우미에 `diagnose`가 없다).
- 누르면 `openAssistant({ question, autoSend: true })` — 질문은 "이 장애를 요약하고 가장 그럴듯한 원인과 다음에 볼 곳을 알려 줘"
  다음 줄에 `원인 찾기 대상: kind=vm, id=…, at=…`(화면이 받은 `kind`·`id`, 응답의 `at` RFC 3339). 서랍은 `autoSend`면 공개를
  확인한 사용자일 때 바로 보낸다(아직 확인 전이면 확인한 뒤 보낸다 — 질문은 입력 칸에 보인다).
- 단추 옆(머리 설명 아래 작은 글): 공급자가 OpenAI 호환이고 주소가 루프백(`localhost`·`127.*`·`::1`)이면 "클러스터 밖으로 나가지
  않음", 그 밖(Anthropic·게이트웨이·다른 주소의 OpenAI 호환 — 사설 주소도 노드 밖이다)은 "로그 일부가 {호스트}(으)로 갑니다".
  판별을 못 하면 바깥 알림(안전한 쪽).
- 문구는 `diagnoseUi`(ko·en). 도우미 조각(`@/assistant/*`)은 정적 import하지 않는다(타입만) — 공개 질의 키는 같은 값을 쓴다.

## 파일

- `crates/orbivisor-api/src/ai/tools/{mod.rs,exec.rs,dispatch.rs,project.rs}` — 정의·입력 타입·실행·투영·허용 표.
- `crates/orbivisor-api/src/ai/evidence.rs` — 근거 대상 셋.
- `crates/orbivisor-api/src/ai/prompt.rs` — 프롬프트 두 줄·지문.
- `crates/orbivisor-api/src/{node_logs.rs,vm_logs.rs,diagnose.rs}` — 감사 detail에 도우미 표시.
- `crates/orbivisor-types/src/ai.rs` — `tasks` 보내는 자료 글.
- `crates/orbivisor-api/tests/ai_tools.rs` — 도구 시험.
- 웹: `web/src/diagnose/{DiagnosePage.tsx,AiSummary.tsx,i18n}`, `web/src/layout/assistantEntry.tsx`(`autoSend`),
  `web/src/assistant/{AssistantDrawer.tsx,i18n}`, 시험.

## 시험

- 단위: 도구 목록 16개·스키마 닫힘·입력 타입 맞음(기존 시험), 근거 링크 표, 투영(diagnose의 `href` 빠짐).
- 도구(`tests/ai_tools.rs`): viewer의 `read_logs` 노드 → forbidden(가짜 journalctl을 부르지 않음), `vm.console` 없는 사용자의 VM
  로그 → forbidden, 볼 수 없는 VM의 `diagnose` → not_found(이름 없음); admin의 노드 로그·VM 로그는 가림(`token=••••`,
  `password=••••`)이 든 글이 `untrusted_text`로, 가명 켬이면 IP가 `IP_1`; 감사 줄에 `assistant conversation=`; 속도 제한 넘으면
  `429 rate_limited` 오류 결과; 모든 도구를 돌려도 리비전 그대로(기존 시험에 더함).
- 웹(vitest): 단추 보임 조건(권한 없음·꺼짐·`tasks` 없음 → 없음), 알림 글(로컬·원격·Anthropic), 누르면 도우미 저장소에 질문과
  `autoSend`, 서랍이 `autoSend` 질문을 보냄.

## 보안

- 권한: 도구는 REST 처리기를 그 사용자 주체로 부른다 — 노드 로그 루트 `cluster.admin`, VM 로그 `vm.console`, 원인 찾기 `Read`.
  도구 입력이 출처(고정 열거)·수준(error·warning)·VM 로그 종류(qemu·qemu_previous — 직렬 콘솔은 못 고름)를 좁힌다.
- 가림: REST 응답이 이미 `log_mask`를 지났다. 그 위에 도우미 가명(IP·MAC·사용자·이름)과 자유 글 분리(`untrusted_text`).
- 프롬프트 주입: 로그 글은 늘 `untrusted_text`(시스템 프롬프트가 지시로 따르지 않게 함). 링크는 서버 근거 규칙으로만.
- 속도 제한·감사: REST와 같은 `log_reads`·감사 줄(+ 도우미 표시). 도구 결과 크기 상한(`max_tool_result_bytes`)·줄 200.
- 바깥으로 나감: 웹 단추 옆에 공급자 호스트 알림, 공개 화면 `tasks` 글에 로그 줄을 밝힘.

## 결과

- 계획대로. 도구 16개(`diagnose`·`read_logs`는 `tasks` 묶음), 허용 표에 GET 셋, 근거 대상 셋(`diagnose`·`node_logs`·`vm_logs`).
- 투영에서 원인 찾기의 열거값은 `data`에 남는 칸 이름으로 옮겼다(증상 `symptom.code`, 점검 까닭 `code`, 시간표 제목 `kind`) —
  그 밖의 칸 이름이면 자유 글 규칙이 열거값까지 `untrusted_text`로 꺼낸다.
- VM 로그 감사: REST는 같은 사용자·VM·종류를 5분에 한 번만 적지만, 도우미가 읽은 것은 늘 적는다(대화와 잇기).
- 시스템 프롬프트 지문이 바뀌었다(`ba7a4777…`).
- `gen:api` 바뀜 없음(새 API·형식 없음). 저장 형식·기능 상수 바뀜 없음.

### 보안 검토 뒤 고침

- 묶음: `tasks`에 넣었던 두 도구를 **새 묶음 `logs`**로 옮기고 기본 묶음에서 뺐다(`audit`처럼 관리자가 켜야 한다 — 올리기만으로
  로그 줄이 공급자에게 가지 않는다). 옛 노드는 `logs`를 풀지 못하므로 `PUT /ai/settings`는 기능 `ai-log-tools`를 모든 노드가
  알릴 때만 `logs`를 받는다(409 `cluster_upgrading`). `tasks`의 보내는 자료 글은 원래대로, `logs` 글은 새로(서버·웹 ko/en).
  `/diagnose` 단추는 공개 묶음에 `logs`가 있을 때만.
- 공개 확인 표시(`disclosureMark`)에 묶음마다 보내는 자료 글을 넣었다 — 글이 바뀌면 다시 묻는다(이번 판에서 모두 한 번 다시 묻는다).
- 원인 찾기 질문의 대상은 주소가 아니라 서버가 푼 `target.kind`·`target.id`이고 `^[A-Za-z0-9._:/@+-]{1,200}$`가 아니면 단추를
  보이지 않는다. 서버 `resolve_alert`는 `AlertSubject::key` 꼴만 받는다(`<규칙>/<종류>/<id>`, 노드의 `/<포트>`·`/hw/<부품>` —
  꼬리에 다른 글·줄바꿈이 붙으면 400). 빈칸이 든 부품 이름(`coretemp Package id 0`)의 경보는 서버는 받지만 단추는 없다.
