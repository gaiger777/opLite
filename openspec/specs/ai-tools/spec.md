# ai-tools

> 기준 main `369fe894` (2026-12-30) · 도메인 automation · 계보 계획 84, 138, 146 · 안내서 `docs/guide/assistant.md#가리기`

## Purpose

AI 도우미의 모델은 노드가 준 내장 도구로 클러스터를 읽는다. 도구는 묻는 사람의 권한으로 보통의 REST API를 부르고 클러스터를 바꾸지 않으며, 횟수와 결과의 크기에
한도가 있다. 노드는 모델에 보내기 전에 질문과 도구 결과의 주소와 그 대화에서 배운 사용자 이름을 가명으로 바꾸고(켜면 객체 이름도), 설정 이력에서 비밀 칸의 값을 빼고, 남이 쓴 글을 자료와
나눈다. 대화와 근거 번호, CLI와 웹은 `ai-chat`이, 도구 묶음·가리기·한도의 설정은 `ai-settings`가 정한다.

## Requirements

### Requirement: 모델은 켠 묶음의 도구를 정해진 입력으로만 부른다

노드는 내장 도구 가운데 설정의 `tools`에 든 묶음의 것만 모델에 주고, 주지 않은 도구나 정해진 꼴이 아닌 입력은 아무 API도 부르지 않고 오류 결과로 답해야 한다(SHALL).

#### Scenario: 기본 묶음

- **GIVEN** 관리자가 `tools`를 고치지 않았다
- **WHEN** 모델에 도구를 준다
- **THEN** 도구는 13개이고 감사 로그를 읽는 `audit_search`와 로그를 읽는 `diagnose`·`read_logs`는 없다

#### Scenario: 로그 묶음

- **GIVEN** 모든 노드가 기능 `ai-log-tools`를 알리고 관리자가 `tools`에 `logs`를 넣었다
- **WHEN** 새 대화를 시작한다
- **THEN** 모델은 `diagnose`와 `read_logs`도 받는다

#### Scenario: 틀린 호출

- **WHEN** 모델이 묶음에 없는 `audit_search`를 부르거나, 모르는 칸 `force`를 넣거나, 꼭 있어야 하는 `name`을 뺀다
- **THEN** 결과는 `is_error`이고 까닭이 글로 있으며 근거가 붙지 않는다

#### Scenario: 기간을 준다

- **WHEN** 모델이 기간을 받는 도구에 `range`와 `since`를 함께 준다
- **THEN** API를 부르지 않고 오류 결과다
- **AND** `until`만 주면 그 시각에서 끝나는 기간을 읽으며, 길이는 `metrics`가 24시간이고 노드의 `read_logs`가 1시간이다

### Requirement: 도구는 묻는 사람이 볼 수 있는 것만 읽는다

노드는 도구마다 묻는 사람의 자격 증명으로 보통의 REST API를 불러 그 권한과 토큰 범위로 걸러진 결과만 모델에 주고, 볼 수 없는 객체는 없는 객체와 같은 글로 답해야 한다(SHALL).

#### Scenario: 사람마다 다르게 본다

- **GIVEN** 폴더 `team-a`에 `web-alpha`·`web-beta`가 있고 폴더 밖에 `secret-db`가 있다
- **WHEN** 전역 viewer와, `team-a`만 볼 수 있는 `alice`와, `team-a`로 좁힌 토큰이 VM을 찾는 도구를 돌린다
- **THEN** viewer는 셋을, 나머지 둘은 `web-alpha`와 `web-beta`만 받는다

#### Scenario: 볼 수 없는 이름을 묻는다

- **WHEN** `alice`의 질문에서 도구가 `secret-db`를 읽는다
- **THEN** 결과는 없는 이름을 물었을 때와 같은 `not found, or the user may not see it`이고 그 이름과 id가 결과의 글에 없다

#### Scenario: 감사 로그

- **GIVEN** 묶음 `audit`이 켜져 있다
- **WHEN** 루트 `audit.read`와 `cluster.admin`이 모두 없는 사용자의 질문에서 `audit_search`를 돌린다
- **THEN** 결과는 `forbidden`이다

#### Scenario: 권한이 줄었다

- **GIVEN** `alice`가 grant로 보던 VM을 한 번 읽었다
- **WHEN** 그 grant를 지운 뒤 도구가 같은 VM을 다시 읽는다
- **THEN** 결과는 없는 객체와 같고 질문은 이어진다

#### Scenario: 감사 읽기 권한을 받은 사용자

- **WHEN** 도우미와 감사 묶음을 쓸 수 있는 사용자가 루트 `audit.read`를 갖고 `audit_search`를 실행한다
- **THEN** 같은 주체로 `GET /audit`을 호출할 때 허용되는 감사 기록을 읽는다

### Requirement: 도구는 클러스터를 바꾸지 않는다

노드는 도구에 정해진 읽기 요청과 미리 보기만 허락하고, 쓰는 끝점의 미리 보기는 늘 `dry_run=true`를 붙여 불러야 한다(SHALL).

#### Scenario: 모든 도구를 돌린다

- **WHEN** 관리자의 자격으로 모든 도구를 제안까지 포함해 돌린다
- **THEN** 클러스터의 리비전과 VM이 그대로이고 새 Task가 없다

#### Scenario: 모델이 경로를 끼워 넣는다

- **WHEN** 모델이 이름 자리에 `web-alpha/actions/stop`이나 `../users`를 준다
- **THEN** 이름 한 조각으로 인코딩되어 다른 경로에 닿지 않고 아무것도 바뀌지 않는다

### Requirement: 도구의 횟수와 결과의 크기에는 한도가 있다

노드는 질문 하나에서 모델 호출이 `limits.max_calls`(12), 도구 호출이 `limits.max_tool_calls`(30), 대화의 크기가 `limits.max_context_tokens`에 이르면 도구 실행을 금지한 마무리 요청으로 모은 것에 답하게 하고, 도구 결과는 하나를
`limits.max_tool_result_bytes`(16 KiB)로 줄이고 합이 `limits.max_turn_tool_bytes`(128 KiB)에 이르면 더 돌리지 않아야 한다(SHALL).

#### Scenario: 도구 한도

- **GIVEN** `max_tool_calls`가 2다
- **WHEN** 모델이 한 번에 도구 셋을 부른다
- **THEN** 둘만 돌고 셋째는 한도를 넘었다는 오류 결과이며, 마지막 요청은 `tool_choice`가 `none`이고 화면에 알림 `tool_limit`이 있다

#### Scenario: 큰 결과

- **GIVEN** `max_tool_result_bytes`가 300이다
- **WHEN** 객체 찾기의 결과가 그보다 크다
- **THEN** 결과는 300바이트 이하이고 `truncated`가 참이며 좁혀 물으라는 `hint`가 있다

#### Scenario: 결과의 합

- **GIVEN** `max_turn_tool_bytes`가 300이고 첫 도구의 결과가 그보다 컸다
- **WHEN** 도구를 하나 더 부른다
- **THEN** API를 부르지 않고 오류 결과다

#### Scenario: 도구가 오래 걸린다

- **WHEN** 내장 도구 하나가 10초를 넘긴다
- **THEN** 그 도구는 `timed out after 10 s` 오류 결과이고 질문은 이어진다
- **AND** 모델이 한 번에 여러 도구를 부르면 넷까지 함께 돈다

#### Scenario: 로컬 모델이 마무리 요청에서도 도구를 요구한다

- **WHEN** 도구 정의와 `tool_choice: none`을 받은 OpenAI 호환 모델이 도구 호출을 돌려준다
- **THEN** 노드는 그 도구를 실행하거나 대화에 넣지 않고 사용량을 알린 뒤 도구 정의를 비워 한 번 더 요청한다

### Requirement: 주소와 사용자 이름은 가명으로 보낸다

노드는 켜진 가리기에 따라 IP·MAC 주소와 이메일, 그 대화에서 배운 사용자 이름(묻는 사람과 도구 결과의 사용자 칸)을 모델에 보내는 질문과 도구 결과에서 대화마다 같은 가명으로 바꾸고, 모델이 가명으로 부른 도구는 진짜 값으로 돌리며, 사람에게 보이는 답은 진짜 값으로 되돌려야
한다(SHALL).

#### Scenario: 기본 가리기

- **GIVEN** 가리기가 기본값(`ip`·`mac`·`users` 켬, `names` 끔)이고 이름이 `erin-ops`인 사용자다
- **WHEN** `10.20.30.40`과 `52:54:00:aa:bb:cc`와 자기 이름을 적어 묻는다
- **THEN** 공급자가 받은 몸에는 세 값이 없고 `IP_1`·`MAC_1`·`USER_1`이 있다
- **AND** 모델이 `IP_1`이라고 답하면 화면에는 `10.20.30.40`으로 보이고, 이어 물어도 같은 주소는 `IP_1`이다

#### Scenario: 한국어 조사가 붙은 값

- **WHEN** `erin-ops가`나 `10.20.30.40의`나 `admin@example.com으로`처럼 적는다
- **THEN** 조사만 남고 값은 가명으로 나가며, 답에서 조사가 붙은 가명도 진짜 값으로 돌아온다

#### Scenario: 역할은 가리지 않는다

- **GIVEN** 사용자 이름과 역할이 모두 `admin`이다
- **WHEN** 모델에 보낸다
- **THEN** 사용자 이름은 가명이고 역할 칸의 `admin`은 그대로다

### Requirement: 이름 가리기를 켜면 객체 이름도 가명이다

노드는 `redaction.names`가 켜졌으면 VM·노드·풀·네트워크·폴더·그룹과 그 밖의 이름 칸의 값을 배워 가명으로 보내고, 그 대화에 없는 가명을 모델이 도구에 주면 도구를 돌리지 않아야 한다(SHALL).

#### Scenario: 켰을 때

- **GIVEN** `names`가 켜졌다
- **WHEN** VM과 노드를 찾는 도구를 돌린다
- **THEN** 결과에 `web-alpha`·`node1`·`team-a`가 없고 `VM_1`·`NODE_1` 같은 가명이 있다
- **AND** 모델이 그 가명으로 VM을 읽으면 진짜 VM을 읽고, 사람이 보는 근거에는 `web-alpha`가 보인다

#### Scenario: 질문에 든 이름

- **GIVEN** `names`가 켜졌다
- **WHEN** 첫 질문에 `why is web-alpha slow?`라고 묻는다
- **THEN** 묻는 사람이 볼 수 있는 이름(인벤토리의 앞 200개와 노드·백업 작업·DR 계획·경보)을 먼저 배워 `web-alpha`가 가명으로 나간다
- **AND** 10초 안에 읽지 못했거나 그 밖에 있는 이름은 도구 결과에서 배운 뒤부터 가명으로 나간다
- **AND** `alice`가 볼 수 없는 `secret-db`는 가명 표에 들지 않는다

#### Scenario: 모르는 가명

- **WHEN** 모델이 표에 없는 `VM_999`를 읽는다
- **THEN** API를 부르지 않고 `unknown pseudonym` 오류 결과다

### Requirement: 남이 쓴 글은 자료와 따로 보낸다

노드는 도구 결과에서 알려진 칸의 짧고 이름 꼴인 값과 UUID·숫자·시각 꼴의 값만 `data`에 두고 그 밖의 글은 `untrusted_text`로 옮겨, `redaction.free_text`가 `truncate`면 256자로 줄이고 `drop`이면 보내지 않고 `keep`이면
그대로 보내야 한다(SHALL).

#### Scenario: 감사 줄에 넣은 글

- **GIVEN** 누군가 없는 VM 이름 자리에 지시 글을 넣어 API를 불러 감사 줄이 남았다
- **WHEN** 관리자의 질문에서 `audit_search`가 그 줄을 읽는다
- **THEN** 그 글은 `untrusted_text`에만 있고 `data`에는 자리 표시만 있다

#### Scenario: 긴 글

- **WHEN** 300자인 설명 글이 결과에 있다
- **THEN** `truncate`면 256자에 줄임표가 붙고, `drop`이면 그 칸이 없다

### Requirement: 비밀 칸의 값은 보내지도 남기지도 않는다

노드는 설정 이력의 차이에서 cloud-init과 비밀 칸의 값을 빼고 바뀐 칸의 이름만 모델에 보내며, 모델이 준 도구 입력의 비밀 칸은 `***`로 바꿔 화면·감사·다음 요청의 기록에 남겨야 한다(SHALL).

#### Scenario: cloud-init을 바꾼 이력

- **GIVEN** VM의 `cloud_init.user_data`와 `cloud_init.ssh_keys`를 바꾼 이력이 있다
- **WHEN** 도구가 그 차이를 읽는다
- **THEN** 두 칸의 이름과 `values_hidden`이 있고 옛 값과 새 값은 없다

#### Scenario: 모델이 비밀을 적는다

- **WHEN** 모델이 도구 입력에 `password`나 `api_key` 칸을, 또는 `cloud_init`이 든 JSON 매니페스트를 넣는다
- **THEN** 남는 요약과 기록에서 그 값은 `***`이고 다른 칸은 그대로다

### Requirement: 목록을 읽은 근거에는 표가 붙는다

노드는 객체 찾기·경보·경보 이력·작업 목록의 결과로 50줄, 칸마다 200자까지의 표를 지어 근거에 붙이고, 모델에는 표 대신 `table_shown`만 알려야 한다(SHALL).

#### Scenario: VM 목록

- **WHEN** 전역 viewer의 질문에서 VM을 찾는다
- **THEN** 표의 `web-alpha` 줄에 상태와 노드 이름이 있고 링크는 `/vms/web-alpha`다
- **AND** 모델이 받은 결과에는 `table_shown`이 참이고 표의 칸은 없다

#### Scenario: 노드를 볼 수 없는 사람

- **GIVEN** 묻는 사람이 그 노드를 볼 수 없다
- **WHEN** VM을 찾는다
- **THEN** 노드 칸에는 노드 id의 앞 8자가 있다

#### Scenario: 줄이 많거나 없다

- **WHEN** 작업이 60개일 때 모델이 작업 목록을 `limit` 없이 읽는다
- **THEN** 표는 기본인 20줄이고 남은 수는 40이다
- **AND** `limit`을 50으로 주면 50줄과 남은 수 10이며, 빈 목록이면 표도 `table_shown`도 없다

### Requirement: 로그 도구는 로그 API의 권한과 한도를 따른다

노드는 도구 `diagnose`와 `read_logs`를 원인 찾기·노드 로그·VM 로그 API로만 돌려 그 권한과 가림과 사용자마다 초당 5번의 한도를 그대로 따르고, 로그 줄은 200줄까지 `untrusted_text`로 보내야
한다(SHALL).

#### Scenario: VM 진단으로 로그를 읽는다

- **WHEN** 관리자의 `diagnose` 도구가 VM `web`의 진단을 요청한다
- **THEN** 모델에 주는 도구 설명은 사건 앞뒤 15분의 오류와 대상 VM을 가리키는 경고가 포함된다고 알린다
- **AND** 시간표의 `title_code`는 `kind`로 옮기므로 경고는 `log_warning`이고, `href`는 빼고 로그 본문은 신뢰하지 않는 글로 다룬다
- **AND** 시간표를 앞에서 80줄까지 주고, 넘친 수를 `more`에 담는다. `read_logs`의 한도는 200줄이다

#### Scenario: 비관리자가 진단한다

- **WHEN** 진단할 권한은 있지만 노드 로그는 읽을 수 없다
- **THEN** API가 생략한 로그를 다시 읽지 않고 `notes`의 `node_logs_admin_only`를 진단 결과에 남긴다

#### Scenario: 관리자가 노드 로그를 읽는다

- **WHEN** `read_logs`를 노드 이름만 주고 돌린다
- **THEN** `orbivisord`의 `error` 줄을 읽고, 줄의 비밀은 `••••`로 IP는 가명으로 바뀐다

#### Scenario: 권한이 없다

- **WHEN** `viewer`의 질문에서 노드 로그나 VM 로그를 읽는다
- **THEN** 결과는 `forbidden`이고 노드에서 로그를 읽는 명령이 돌지 않는다

#### Scenario: 직렬 콘솔

- **WHEN** 모델이 VM 로그에 `run`을 `serial`로 주거나 노드 로그의 `source`를 준다
- **THEN** API를 부르지 않고 오류 결과다

#### Scenario: 잇달아 읽는다

- **WHEN** 1초 안에 여섯 번 읽는다
- **THEN** 넘은 것은 `429 rate_limited` 오류 결과다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모델은 켠 묶음의 도구를 정해진 입력으로만 부른다 | `crates/orbivisor-api/src/ai/turn.rs::tool_defs` `crates/orbivisor-api/src/ai/tools/mod.rs::definitions` `crates/orbivisor-api/src/ai/tools/dispatch.rs::run_tool` `crates/orbivisor-types/src/node.rs::AI_LOG_TOOLS` `crates/orbivisor-api/src/ai/tools/exec.rs::window` | `crates/orbivisor-api/src/ai/tools/mod.rs::groups_filter_the_list` `crates/orbivisor-api/src/ai/tools/mod.rs::schemas_match_the_input_types` `crates/orbivisor-api/tests/ai_tools.rs::results_are_capped_and_inputs_are_checked` `crates/orbivisor-api/tests/ai_settings.rs::the_logs_group_is_off_by_default_and_waits_for_every_node` `crates/orbivisor-api/src/ai/tools/exec.rs::windows` | 시험 |
| 도구는 묻는 사람이 볼 수 있는 것만 읽는다 | `crates/orbivisor-api/src/ai/tools/dispatch.rs::Api` `crates/orbivisor-api/src/ai/tools/dispatch.rs::live_principal` `crates/orbivisor-api/src/ai/tools/dispatch.rs::Failure` `crates/orbivisor-api/src/ai/tools/exec.rs::audit_search` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz/mod.rs::holds` | `crates/orbivisor-api/tests/ai_tools.rs::tool_results_equal_what_rest_shows_the_same_user` `crates/orbivisor-api/tests/ai_tools.rs::hidden_objects_never_show_in_any_tool_result` `crates/orbivisor-api/tests/ai_tools.rs::tools_stop_when_the_session_or_token_ends` | 시험 |
| 도구는 클러스터를 바꾸지 않는다 | `crates/orbivisor-api/src/ai/tools/dispatch.rs::AI_ROUTES` `crates/orbivisor-api/src/ai/tools/dispatch.rs::uri` | `crates/orbivisor-api/tests/ai_tools.rs::running_every_tool_changes_nothing` `crates/orbivisor-api/src/ai/tools/dispatch.rs::the_allowlist_is_reads_and_known_previews` `crates/orbivisor-api/src/ai/tools/dispatch.rs::names_stay_inside_their_path_segment` | 시험 |
| 도구의 횟수와 결과의 크기에는 한도가 있다 | `crates/orbivisor-api/src/ai/turn.rs::run_tools` `crates/orbivisor-api/src/ai/turn.rs::run` `crates/orbivisor-api/src/ai/tools/project.rs::envelope` `crates/orbivisor-api/src/ai/tools/dispatch.rs::run_tool` `crates/orbivisor-api/src/ai/tools/dispatch.rs::TOOL_TIMEOUT` `crates/orbivisor-api/src/ai/turn.rs::TOOL_CONCURRENCY` `crates/orbivisor-api/src/ai/openai.rs::chat_body` | `crates/orbivisor-api/tests/ai_chat.rs::limits_finish_the_turn_with_tool_choice_none` `crates/orbivisor-api/tests/ai_tools.rs::results_are_capped_and_inputs_are_checked` | 시험 |
| 주소와 사용자 이름은 가명으로 보낸다 | `crates/orbivisor-api/src/ai/redact.rs::Pseudonyms` `crates/orbivisor-api/src/ai/redact.rs::redact_text` `crates/orbivisor-api/src/ai/redact.rs::restore_text` `crates/orbivisor-api/src/ai/redact.rs::ENUM_FIELDS` | `crates/orbivisor-api/tests/ai_chat.rs::redaction_hides_values_from_the_provider_and_restores_them_for_the_user` `crates/orbivisor-api/tests/ai_chat.rs::a_korean_question_is_redacted_and_restored_with_particles` `crates/orbivisor-api/src/ai/redact.rs::role_values_are_never_pseudonymised` | 시험 |
| 이름 가리기를 켜면 객체 이름도 가명이다 | `crates/orbivisor-api/src/ai/redact.rs::learn_name` `crates/orbivisor-api/src/ai/redact.rs::NAME_FIELDS` `crates/orbivisor-api/src/ai/redact.rs::restore_value` `crates/orbivisor-api/src/ai/tools/dispatch.rs::learn_visible_names` | `crates/orbivisor-api/tests/ai_tools.rs::pseudonyms_round_trip_through_tools` | 시험 |
| 남이 쓴 글은 자료와 따로 보낸다 | `crates/orbivisor-api/src/ai/redact.rs::split_free_text` `crates/orbivisor-api/src/ai/redact.rs::SAFE_KEYS` `crates/orbivisor-api/src/ai/redact.rs::FREE_TEXT_MAX` | `crates/orbivisor-api/tests/ai_tools.rs::request_paths_and_boot_scripts_do_not_reach_the_model_as_data` `crates/orbivisor-api/src/ai/redact.rs::strings_outside_known_safe_keys_are_untrusted` `crates/orbivisor-api/src/ai/redact.rs::free_text_is_moved_out_and_shortened` | 시험 |
| 비밀 칸의 값은 보내지도 남기지도 않는다 | `crates/orbivisor-api/src/ai/tools/project.rs::project_history_detail` `crates/orbivisor-api/src/ai/tools/project.rs::hidden_path` `crates/orbivisor-api/src/ai/redact.rs::mask_secrets` `crates/orbivisor-api/src/ai/turn.rs::scrubbed` `crates/orbivisor-api/src/ai/turn.rs::excerpt` | `crates/orbivisor-api/tests/ai_tools.rs::request_paths_and_boot_scripts_do_not_reach_the_model_as_data` `crates/orbivisor-api/src/ai/redact.rs::secrets_are_masked_for_audit_excerpts` `crates/orbivisor-api/src/ai/turn.rs::stored_tool_inputs_lose_their_secrets_only` | 시험 |
| 목록을 읽은 근거에는 표가 붙는다 | `crates/orbivisor-api/src/ai/tools/table.rs::search_table` `crates/orbivisor-api/src/ai/tools/table.rs::MAX_ROWS` `crates/orbivisor-api/src/ai/tools/table.rs::MAX_CELL` `crates/orbivisor-api/src/ai/tools/exec.rs::find_objects` `crates/orbivisor-api/src/ai/tools/exec.rs::tasks` | `crates/orbivisor-api/tests/ai_tools.rs::list_tools_show_tables_to_the_user_only` `crates/orbivisor-api/src/ai/tools/table.rs::rows_are_capped_and_counted` `crates/orbivisor-api/src/ai/tools/table.rs::long_cells_are_cut` `crates/orbivisor-api/src/ai/tools/table.rs::search_mixed_rows_split_state_columns` `crates/orbivisor-api/src/ai/tools/table.rs::empty_columns_and_lists_are_dropped` | 시험 |
| 로그 도구는 로그 API의 권한과 한도를 따른다 | `crates/orbivisor-api/src/ai/tools/mod.rs::all` `crates/orbivisor-api/src/ai/tools/project.rs::project_diagnosis` `crates/orbivisor-api/src/ai/tools/exec.rs::diagnose` `crates/orbivisor-api/src/ai/tools/exec.rs::read_logs` `crates/orbivisor-api/src/ai/tools/project.rs::project_node_logs` `crates/orbivisor-api/src/ai/tools/project.rs::MAX_LOG_LINES` | `crates/orbivisor-api/src/ai/tools/project.rs::diagnosis_keeps_codes_and_drops_links` `crates/orbivisor-api/tests/ai_diagnose_tools.rs::admins_read_masked_logs_and_diagnoses_through_the_tools` `crates/orbivisor-api/tests/ai_diagnose_tools.rs::log_tools_follow_the_api_permissions` `crates/orbivisor-api/tests/ai_diagnose_tools.rs::log_tools_share_the_per_user_read_limit` | 시험 |

## 확인 메모

- **계보**:
  - 계획 84(설계 `docs/superpowers/specs/2026-12-02-ai-ops-design.md`)가 읽기 도구와 가리기를 만들었고, 그 리뷰가 비밀 칸 가리기를 더했다.
  - 계획 138(설계 `docs/superpowers/specs/2026-12-19-plan138-logs-diagnosis-design.md`)이 도구 `diagnose`·`read_logs`와 묶음 `logs`, 기능 `ai-log-tools`를 더했다.
  - 계획 146이 목록 도구의 근거 표를 더했다.
  - 2026-12-26에 `ai-chat`에서 나눴다.
- **실기 확인**: 실제 journald로 노드 로그를 읽는 것은 `system-logs`의 `U-125`다. 계획 146은 끝난 단계의 칸도 비어 있어 빈 칸이 확인하지 않았다는 뜻이 아니고, 뒤의 커밋 글이
  실험실에서 본 것을 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/assistant.md` 무엇인가 — "읽기만 하는 도구 13개" — 코드의 도구는 16개이고 기본으로 켜진 13개에는 읽기가 아닌 `propose_change`가 든다.
  - `crates/orbivisor-types/src/ai.rs`의 가리기 주석 — 가명 꼴이 `ip-1`·`vm-a1` — 코드는 `IP_1`·`VM_1`을 쓴다(옛 파일의 꼴은 읽기만 한다).
  - `docs/guide/assistant.md` 가리기 — `users`가 사용자 이름과 이메일을 가린다 — 이메일이 아닌 이름은 그 대화에서 배운 것만 가려서, 첫 질문에 적은 다른 사용자의 이름은 그대로 나간다.
  - 묶음 `topology`로 흐름 기록이 나가는 것을 안내서와 공개 글이 알리지 않는 것은 `ai-settings`의 `D-1139`와 `Q-1571`이다.
- **시험이 없는 시나리오**:
  - VM 진단의 도구 설명과 `log_warning`·`node_logs_admin_only` 전달은 코드로 확인했다. 시험은 `log_error`와 `node_logs_rate_limited`를 넣어 변환을 확인한다.
  - 도구: `logs`를 켠 뒤 모델이 두 도구를 받는 것, 대화의 크기로 마무리하는 것, 10초 시한과 넷까지 함께 도는 것, 작업 목록의 기본 20줄, 가리기의 10초와 앞 200개, 로그 도구의 200줄 상한, `until`만 준 `metrics`의 24시간과 `read_logs`의 1시간(단위 시험은 창을 셈하는 함수만 본다).
- **다루지 않는 것**:
  - 대화의 규칙 — `ai-chat`: `/ai/conversations` 아래의 권한 `assistant.use`와 기능 `ai-assistant`, CLI `ask`·`ai`와 웹 서랍, 세션·토큰·사용자가 없어졌을 때 도구를 거절하고 질문을 끝내는
    것("자격이 끝나면 도구와 질문도 끝난다"), 근거의 번호 `e1`과 링크, 대화의 크기 한도에 이른 알림 `conversation_full`, 설정이 바뀐 대화의 409 `ai_settings_changed`, 감사 줄 `ai.tool`,
    보낸 자료 보기.
  - 묶음을 켜는 설정과 가리기·한도의 설정, 묶음마다 보내는 자료의 공개 — `ai-settings`.
  - `propose_change`의 결과와 제안 카드, 초안 — `ai-proposals`. `POST /mcp`, 바깥 MCP 서버의 등록과 그 도구(모델에 주는 것, 결과와 인자의 규칙) — `ai-mcp`.
  - 원인 찾기 화면의 "요약·원인 추정" 단추와 로그가 가는 곳의 글 — `diagnose`(여기는 그 뒤의 대화가 부르는 도구만 쓴다).
  - 도구가 읽는 자료의 뜻 — `metrics`, `metrics-history`, `alerts`, `system-logs`, `diagnose`, `flow-observe`, `network-topology`, `backup-suspicion`(백업 목록 도구는 의심 표시를 그대로 싣는다),
    `floating-ips`와 `inventory-view`(찾기 도구는 인벤토리 검색을 그대로 부른다). `/vm-checks`는 도구의 허용 표에 없어 부르지 못한다 — `vm-create-check`.
  - 도우미가 부른 API의 보통 감사 줄 — `audit-recording`.
- **남은 의문**:
  - 의문: 질문에 사람이 적은 비밀은 주소·사용자 이름과 달리 가리지 않고 공급자와 대화 파일에 남는다. 안내서의 "보내지 않는 것: 비밀"은 API가 가린 도구 결과를 말한다.
  - 의문: 도구 입력의 비밀 가리기는 JSON 매니페스트 글은 풀어 보지만 초안의 몸 글(`body`)은 풀지 않고, `recovery_key`를 비밀 칸 이름으로 보지 않는다. 초안이 받는 일곱 종류의 만들기 요청에는 비밀 칸이 없음을
    타입으로 확인했다. 남는 것은 모델이 그 꼴이 아닌 몸에 비밀을 적는 경우로, 초안은 거절되지만 적은 글은 요약과 감사와 기록에 남을 수 있다. JSON이 아닌 매니페스트 글은 요약과 감사에는 바이트 수만 남지만 기록에는
    그대로 남는다. `crates/orbivisor-api/src/ai/redact.rs::mask_secrets` `crates/orbivisor-api/src/ai/turn.rs::scrubbed`.
  - 의문: 자료와 나눠 보낸 남의 글을 모델이 지시로 따를 수 있다. 코드는 시스템 프롬프트로만 말린다. 그때도 내장 도구는 읽기와 미리 보기뿐이라 결과는 틀린 답이나 사람이 승인해야 하는 제안에 그친다.
    관리자가 바깥 MCP 도구를 허용했으면 승인 없이 그 도구를 부르는 데까지 갈 수 있다(`ai-mcp`).
  - `Q-1549`의 등급 누락은 `system-logs`에서 고쳤다. 이미 정보 수준으로 저장한 오류는 `read_logs`의 기본값(`orbivisord`·`error`)에서 빠진다.
  - `Q-913`(원인 찾기가 노드 로그를 읽지 못해도 감사는 200)은 대장에 있다.
