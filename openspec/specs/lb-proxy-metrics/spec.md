# lb-proxy-metrics

> 기준 main `a4202cbb` (2026-12-30) · 도메인 network · 계보 계획 67·178-1·178-4 · 안내서 `docs/guide/network.md#부하-분산-모니터링`

## Purpose

프록시의 HAProxy 통계는 요청·응답과 TLS 연결 실패, 각 규칙의 대상별 건강을 보여 준다. 운영자는 모니터 탭과 경보에서 앞단 연결과 프록시 뒤의 응답을 나눠 살핀다.

## Requirements

### Requirement: 상태 응답에 HAProxy 통계를 싣는다

에이전트는 HAProxy가 돌 때 상태 요청에서 `show stat` 결과를 열 이름으로 읽어 통계 행을 한 번에 최대 1,000개씩 보내야 한다(SHALL).

#### Scenario: 앞단과 대상

- **WHEN** `req_tot`가 9, `ssl_failed_handshake`가 4, 서버의 `rtime`이 12이면
- **THEN** 앞단의 `requests`는 9, `tls_failed`는 4, 서버의 `response_ms`는 12다

#### Scenario: 시간과 대상

- **WHEN** 데몬이 설정을 확인할 때 `running`이 참인 응답을 받으면
- **THEN** 그 프록시 VM과 부하 분산기 id로 통계 행을 넘긴다
- **AND** 기본 2초 상태 확인에 함께 받는다

### Requirement: 기본 대상과 규칙별 대상을 구별한다

데몬은 리스너 포트·1부터 센 규칙 번호·대상 주소와 포트로 서버를 구별하고 상태가 `UP`이나 `DOWN`으로 시작할 때만 건강을 판정해야 한다(SHALL).

#### Scenario: 두 번째 규칙

- **WHEN** `tcp-80-r1`의 `10.0.0.9:8080`이 `UP 1/3`이면
- **THEN** `port = 80`, `rule = 2`, `member_port = 8080`, `up = true`다

#### Scenario: 기본 대상

- **WHEN** `tcp-80`의 대상이 `DOWN`이면
- **THEN** 규칙 번호가 없고 `up = false`다
- **AND** `no check`이면 `up`이 없다

#### Scenario: 합계 행

- **WHEN** `FRONTEND`와 `BACKEND`가 함께 들어오면
- **THEN** 앞단은 포트별로 세고 주소로 읽지 못하는 `BACKEND`는 대상에 더하지 않는다

### Requirement: 첫 응답을 기준으로 누계의 증가분을 센다

데몬은 통계 행이 하나 이상인 프록시의 첫 응답을 비교 기준으로 삼고 설정 판·재시작 수가 바뀌거나 같은 행의 계수가 줄면 그 프록시의 비교 기준을 0으로 바꿔야 한다(SHALL).

#### Scenario: 앞단 통계만 남은 응답

- **WHEN** 멤버 행은 없지만 앞단 행은 있다
- **THEN** 빈 응답으로 거르지 않고 관찰 시각을 갱신한다. `all`은 마지막 관측 후 10초 미만인 자료만 제공하고 모든 프록시의 응답 여부를 검사할 때는 VM이 보고됐는지 본다

#### Scenario: 통계가 없는 응답 사이로 누계가 증가했다

- **WHEN** 같은 VM·부하 분산기의 설정 판과 재시작 수가 그대로이고 다른 계수의 감소 없이 2초 간격으로 요청 누계 1000, 통계 행 없음, 요청 누계 1020을 보낸다
- **THEN** 빈 응답은 기준값과 시각을 갱신하지 않으므로 4초간 요청 20개로 초당 5개를 집계한다
- **AND** 빈 응답만 받은 프록시는 건강 자료에 넣지 않는다. 기존 자료가 만료된 뒤 빈 응답을 반복해도 새 관측으로 살리지 않는다

#### Scenario: 첫 응답과 다음 두 응답

- **WHEN** 누계가 1,000건인 첫 응답 뒤 2초마다 1,010건과 1,040건을 받으면
- **THEN** 첫 응답만으로는 기록점이 없고 다음 두 응답의 4초간 증가분은 40건이다

#### Scenario: 설정 판이 바뀜

- **WHEN** 1,000건 뒤 다른 판의 1,200건을 2초 만에 받으면
- **THEN** 초당 600건이다
- **AND** 다시 2초 뒤 같은 판으로 20건까지 줄면 초당 10건이다

### Requirement: 기록에는 실제 지난 시간으로 나눈 여덟 값을 남긴다

데몬은 5초 회차에 프록시별로 실제 지난 초를 분모로 계산한 요청·응답 종류·TLS 실패·응답 수와 대기 시간의 비율을 부하 분산기별로 더해야 한다(SHALL).

#### Scenario: 4초간 40건

- **WHEN** 앞단 요청 40건 중 2xx가 30건, 5xx가 10건이고 TLS 실패가 4건이면
- **THEN** `lb_requests`는 10, `lb_2xx`는 7.5, `lb_3xx`와 `lb_4xx`는 0, `lb_5xx`는 2.5, `lb_tls_failed`는 1이다

#### Scenario: 대상 응답의 가중치

- **WHEN** 같은 4초 동안 대상이 40건을 답하고 매번 평균이 20 ms이면
- **THEN** `lb_answered`는 10이고 `lb_wait_ms`는 200이다
- **AND** 1xx는 대상과 앞단의 응답 수에서 뺀다

#### Scenario: 통계가 오지 않음

- **WHEN** 어느 프록시에도 새 관찰이 없는 회차면
- **THEN** 0으로 채운 기록점을 만들지 않는다

### Requirement: 프록시 기록은 기본 통신 기록에 붙여 읽는다

노드는 프록시의 여덟 열을 따로 보관하고 `Lb` 상세를 읽을 때 통신 기록과 같은 시간 칸에 붙여야 한다(SHALL).

#### Scenario: 별도 파일

- **WHEN** 기록을 켠 노드에 프록시의 통계가 생기면
- **THEN** `lb-proxy/<id>.rrd`에 쓰고 `Lb` 조회에서 `LbProxy`의 열도 함께 읽는다

#### Scenario: 실시간 조회

- **WHEN** `LbProxies` 범위로 요청하면
- **THEN** `lb_proxies`에 최근 응답 중인 VM들의 메모리 통계를 담는다

### Requirement: 멤버별 몫은 최근 열두 회차로 계산한다

데몬은 최근 최대 12회차에서 새 요청 또는 연결과 바이트는 경과 초로 나누고 현재 연결 수는 관찰 횟수로 나누되 두 분모의 최솟값을 1로 두어야 한다(SHALL).

#### Scenario: 2초 간격 두 번

- **WHEN** 4초 동안 새로 40건, 받은 4,000바이트, 보낸 40,000바이트이며 각 관찰의 현재 연결은 3이면
- **THEN** `new`는 10, `bytes_in`은 1,000, `bytes_out`은 10,000, `open`은 3이다

#### Scenario: 지난 표본

- **WHEN** 한 번 집계한 뒤 12회차 동안 증가분이 없으면
- **THEN** 그 멤버의 `new`에서 옛 수치는 빠진다
- **AND** 앞단의 5xx 수에는 아직 남는다

### Requirement: 응답 시간은 대상이 답한 수에 따라 합친다

API는 프록시가 설정된 부하 분산기의 상세에서 노드 합의 `lb_wait_ms`를 `lb_answered`로 나눈 `lb_response_ms`를 내고 계산에 쓴 두 열은 빼야 한다(SHALL).

#### Scenario: 응답이 있는 칸과 없는 칸

- **WHEN** 대기 합이 100이고 답의 수가 4인 칸과 답이 0이거나 없는 칸을 함께 읽으면
- **THEN** `lb_response_ms.avg`는 `[25, null, null]`이다
- **AND** `lb_wait_ms`와 `lb_answered`는 없다

#### Scenario: 직접 나누기

- **WHEN** `spec.proxy`가 없는 부하 분산기에 예전 프록시 열이 남아 있으면
- **THEN** `lb_new`는 남기고 `lb_5xx`와 응답 시간 같은 프록시 열은 뺀다

### Requirement: 상세 조회에서 규칙별로 대상의 수치를 더한다

API는 현재 보기에 있는 멤버와 리스너·규칙·주소·대상 포트가 같은 표본끼리 더해야 한다(SHALL).

#### Scenario: 같은 주소를 두 번 씀

- **WHEN** 기본과 규칙 1에서 같은 주소의 새 요청 수치가 각각 3과 5이고 규칙 1에 수치 0인 다른 대상도 있으면
- **THEN** `members`에 규칙 없는 3, 규칙 1의 5와 0이 따로 나온다

### Requirement: 프록시가 응답할 수 있는 노드에만 현재 수치를 묻는다

API는 `serving`인 부하 분산기의 프록시 VM들이 보고한 노드 중 `lb-proxy`를 지원하는 노드에만 `LbProxies`를 물어야 한다(SHALL).

#### Scenario: 해당 노드 없음

- **WHEN** 프록시가 VIP를 맡지 않았거나 `status.node`가 모두 비었으면
- **THEN** 다른 노드에 묻지 않고 빈 목록을 준다

#### Scenario: 응답 시각

- **WHEN** 최근 관찰 뒤 10초가 지난 VM과 8초 지난 VM이 있으면
- **THEN** 노드의 `all`에는 8초 지난 VM만 들어간다
- **AND** 답하지 않은 노드의 자료는 합산에서 빠진다

### Requirement: 프록시 하나라도 대상에 닿으면 온라인으로 보인다

API는 프록시가 VIP를 맡은 뒤 검사를 켠 리스너의 유효한 대상마다 수집된 판정에 참이 있으면 `online`, 거짓만 있으면 `offline`, 판정이 없으면 `unchecked`로 보여야 한다(SHALL).

#### Scenario: 주소 멤버의 판정

- **WHEN** 프록시 한 대 이상이 기본 멤버와 첫 규칙의 첫 대상에 닿고 두 프록시 모두 둘째 대상에 닿지 못하면
- **THEN** 기본 멤버와 첫 대상은 `online`, 둘째 대상은 `offline`이다

#### Scenario: 현재 수치를 묻지 않음

- **WHEN** 같은 부하 분산기를 `live=false`로 보면
- **THEN** 도달할 주소가 있는 세 멤버 모두 `unchecked`다

### Requirement: 경보용 프록시 자료에는 유효 시간이 있다

경보 리더는 관련 조건이 있는 활성 규칙을 평가할 때 프록시 읽기를 뒤에서 실행하고 요청 시작부터 60초 미만인 마지막 성공 결과를 써야 한다(SHALL).

#### Scenario: 다시 읽기

- **WHEN** 마지막 성공 요청을 시작한 지 15초가 지났고 진행 중인 읽기가 없으면
- **THEN** 새 읽기를 시작하고 아직 유효한 결과를 쓴다

#### Scenario: 기한 만료

- **WHEN** 시작한 지 60초가 될 때까지 다음 결과가 없으면
- **THEN** 이전 결과를 넘기지 않는다
- **AND** 멤버 장애·살아 있는 멤버 없음·5xx 비율의 세 조건이 이 자료를 쓴다

### Requirement: 서버 오류 비율은 최소 스무 응답부터 본다

경보 평가기는 프록시에 HTTP 리스너가 있는 부하 분산기마다 `sdn_lb_server_errors`에서 최근 최대 60회차의 2xx부터 5xx까지 응답이 20개 이상이고 5xx 비율이 `percent` 이상이면 참으로 판단해야 한다(SHALL).

#### Scenario: 5퍼센트 경계

- **WHEN** `percent = 5`이고 200건 중 10건이 5xx이면
- **THEN** 한 프록시가 답하지 않았어도 참이다
- **AND** 모든 프록시가 전 구간을 보고한 200건 중 9건은 거짓이다

#### Scenario: 응답이 적거나 일부만 봄

- **WHEN** 모든 프록시가 전 구간을 보고했고 19건이 모두 5xx이면
- **THEN** 거짓이다
- **AND** 한 프록시가 60회차를 채우지 못했거나 서비스 중인 프록시의 응답이 빠지면 이 경우 모름이다

### Requirement: 멤버 경보는 앞단과 규칙별 목적지를 함께 본다

경보 평가기는 OVN 관찰이 있을 때 프록시 자체와 검사를 켠 리스너의 비지 않은 기본·규칙별 목록을 나눠 멤버 장애와 살아 있는 멤버 없음을 판정한다. 목록에서 직접 지정한 주소와 인접한 네트워크에서 찾은 NIC만 세며, 그중 명시적으로 `offline`인 대상만 장애로 세어야 한다(SHALL).

#### Scenario: 한 규칙만 모두 죽음

- **WHEN** 기본 대상은 살아 있고 첫 규칙에서 프록시에 넣을 수 있는 대상이 하나 이상이며 이들이 전부 `offline`인 상태로 모든 프록시가 답하면
- **THEN** `sdn_lb_no_members`에 `tcp/80 rule 1`이 나온다

#### Scenario: 일부 응답

- **WHEN** 프록시 하나가 빠지고 나머지에서 대상 하나가 죽은 것으로 보이며 앞단 장애도 없으면
- **THEN** `sdn_lb_member_down`은 모름이다
- **AND** 남은 응답만으로 전부 살았음을 알면 거짓이다

#### Scenario: 프록시 전부 멈춤

- **WHEN** 프록시 응답이 전혀 없어도 OVN 관찰에 80번의 두 프록시가 모두 `offline`이면
- **THEN** `sdn_lb_no_members`는 참이고 `tcp/80`을 가리킨다

### Requirement: 웹은 리스너에 맞춰 그래프를 더한다

웹은 프록시에서 HTTP를 읽으면 요청·응답 코드·응답 시간 그래프를, TLS를 풀면 실패한 연결 그래프를 더해야 한다(SHALL).

#### Scenario: HTTPS의 두 대상

- **WHEN** `tcp/443`의 기본 멤버 수치가 6이고 규칙 2의 멤버 수치가 2이면
- **THEN** 추가 그래프 네 개와 규칙 2 표시가 나온다
- **AND** 대상별 몫은 각각의 목록에서 100%다

#### Scenario: 직접 나누기

- **WHEN** 프록시가 없는 부하 분산기로 바꾸면
- **THEN** 새 연결 그래프는 보이고 요청 그래프는 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 상태 응답에 HAProxy 통계를 싣는다 | `crates/orbivisor-restore/src/agent/proxy.rs::handle`, `crates/orbivisor-restore/src/proxy.rs::MAX_ROWS`, `crates/orbivisor-restore/src/proxy.rs::parse_stats`, `crates/orbivisord/src/lb_proxy.rs::sync` | `crates/orbivisor-restore/src/proxy.rs::stats_are_read_by_column_name`, `crates/orbivisor-restore/src/proxy.rs::other_text_is_not_stats` | 시험 |
| 기본 대상과 규칙별 대상을 구별한다 | `crates/orbivisord/src/metrics/lb_proxy.rs::place`, `crates/orbivisord/src/metrics/lb_proxy.rs::row_key`, `crates/orbivisord/src/metrics/lb_proxy.rs::up` | `crates/orbivisord/src/metrics/lb_proxy.rs::growth_becomes_rates_and_the_first_answer_is_only_a_base`, `crates/orbivisord/src/metrics/lb_proxy.rs::a_reload_starts_from_zero` | 시험 |
| 첫 응답을 기준으로 누계의 증가분을 센다 | `crates/orbivisord/src/metrics/lb_proxy.rs::observe_at`, `crates/orbivisord/src/metrics/lb_proxy.rs::observe`, `crates/orbivisord/src/metrics/lb_proxy.rs::tick` `crates/orbivisord/src/metrics/lb_proxy.rs::ProxyTraffic::observe_at` `crates/orbivisord/src/metrics/lb_proxy.rs::all` `crates/orbivisor-types/src/alert/sdn.rs::all_proxies_answered` | `crates/orbivisord/src/metrics/lb_proxy.rs::growth_becomes_rates_and_the_first_answer_is_only_a_base`, `crates/orbivisord/src/metrics/lb_proxy.rs::a_reload_starts_from_zero` `crates/orbivisord/src/metrics/lb_proxy.rs::tests::an_answer_without_statistics_keeps_the_base` `crates/orbivisord/src/metrics/lb_proxy.rs::tests::a_proxy_without_statistics_has_not_answered` `crates/orbivisord/src/metrics/lb_proxy.rs::an_answer_without_statistics_keeps_the_base` `crates/orbivisord/src/metrics/lb_proxy.rs::a_proxy_without_statistics_has_not_answered` | 시험 |
| 기록에는 실제 지난 시간으로 나눈 여덟 값을 남긴다 | `crates/orbivisord/src/metrics/lb_proxy.rs::observe`, `crates/orbivisord/src/metrics/lb_proxy.rs::tick`, `crates/orbivisord/src/metrics/lb_proxy.rs::run`, `crates/orbivisord/src/metrics/history.rs::record_lb_proxy`, `crates/orbivisor-types/src/metrics.rs::LB_PROXY_FIELDS` | `crates/orbivisord/src/metrics/lb_proxy.rs::growth_becomes_rates_and_the_first_answer_is_only_a_base` | 시험 |
| 프록시 기록은 기본 통신 기록에 붙여 읽는다 | `crates/orbivisord/src/metrics/rrd.rs::lb_proxy_path`, `crates/orbivisord/src/metrics/history.rs::Key::alloc`, `crates/orbivisord/src/metrics/history.rs::series`, `crates/orbivisord/src/metrics/history.rs::read` | — | 코드 |
| 멤버별 몫은 최근 열두 회차로 계산한다 | `crates/orbivisord/src/metrics/lb_proxy.rs::members`, `crates/orbivisord/src/metrics/lb_proxy.rs::tick`, `crates/orbivisord/src/metrics/lb_proxy.rs::observe` | `crates/orbivisord/src/metrics/lb_proxy.rs::growth_becomes_rates_and_the_first_answer_is_only_a_base`, `crates/orbivisord/src/metrics/lb_proxy.rs::old_ticks_leave` | 시험 |
| 응답 시간은 대상이 답한 수에 따라 합친다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics`, `crates/orbivisor-api/src/load_balancers/metrics.rs::proxy_columns` | `crates/orbivisor-api/src/load_balancers/metrics.rs::response_time_is_weighted_by_the_answers`, `crates/orbivisor-api/tests/lb_proxy.rs::members_show_what_the_proxies_see` | 시험 |
| 상세 조회에서 규칙별로 대상의 수치를 더한다 | `crates/orbivisor-api/src/load_balancers.rs::lb_view`, `crates/orbivisor-api/src/load_balancers/metrics.rs::member_traffic`, `crates/orbivisord/src/metrics/history.rs::read` | `crates/orbivisor-api/tests/lb_proxy.rs::members_show_what_the_proxies_see` | 시험 |
| 프록시가 응답할 수 있는 노드에만 현재 수치를 묻는다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::proxies`, `crates/orbivisor-api/src/load_balancers.rs::live_health`, `crates/orbivisord/src/metrics/lb_proxy.rs::all` | — | 코드 |
| 프록시 하나라도 대상에 닿으면 온라인으로 보인다 | `crates/orbivisor-api/src/load_balancers.rs::lb_view`, `crates/orbivisor-api/src/load_balancers.rs::live_health`, `crates/orbivisor-types/src/metrics.rs::member_up` | `crates/orbivisor-api/tests/lb_proxy.rs::members_show_what_the_proxies_see`, `crates/orbivisor-types/src/alert/sdn/tests.rs::members_behind_proxies_and_their_errors` | 시험 |
| 경보용 프록시 자료에는 유효 시간이 있다 | `crates/orbivisor-api/src/alerts/engine.rs::lb_proxies`, `crates/orbivisor-api/src/alerts/engine.rs::on_proxies`, `crates/orbivisor-api/src/alerts/engine.rs::PROXIES_STALE` | — | 코드 |
| 서버 오류 비율은 최소 스무 응답부터 본다 | `crates/orbivisor-types/src/alert/sdn.rs::lb_server_errors`, `crates/orbivisor-types/src/alert/sdn.rs::all_proxies_answered`, `crates/orbivisord/src/metrics/lb_proxy.rs::all` | `crates/orbivisor-types/src/alert/sdn/tests.rs::members_behind_proxies_and_their_errors`, `crates/orbivisord/src/metrics/lb_proxy.rs::old_ticks_leave` | 시험 |
| 멤버 경보는 앞단과 규칙별 목적지를 함께 본다 | `crates/orbivisor-types/src/alert/sdn.rs::lb_member_down`, `crates/orbivisor-types/src/alert/sdn.rs::proxied_members_down`, `crates/orbivisor-types/src/alert/sdn.rs::all_proxies_answered` | `crates/orbivisor-types/src/alert/sdn/tests.rs::members_behind_proxies_and_their_errors` | 시험 |
| 웹은 리스너에 맞춰 그래프를 더한다 | `web/src/lb/monitor/MonitorTab.tsx::MonitorTab`, `web/src/lb/monitor/MonitorTab.tsx::MemberTraffic`, `web/src/lb/monitor/monitor.ts::shares` | `web/src/lb/monitor/MonitorTab.test.tsx` | 시험 |

## 확인 메모

- **계보** — `docs/superpowers/specs/2026-12-27-plan178-lb-modes-design.md` §9에서 계획 178-1의 앞단 연결 집계에 HAProxy가 본 응답과 대상별 관찰을 더했다. `docs/guide/network.md` ‘부하 분산 모니터링’·‘SDN 경보’와 대조했다.
- **문서와 코드의 차이** — 안내서가 보완된 `D-1413`처럼 대상별 1분은 최대 12회차다. `whole`은 60회차가 쌓였다는 표시다. 응답이 없던 회차도 센다. `crates/orbivisord/src/metrics/lb_proxy.rs::old_ticks_leave`는 빈 회차를 채운 뒤에도 참임을 단언한다.
- **시험이 없는 시나리오** — 게스트에서 통계 묻기와 기본 주기, 재시작 수만 바뀐 경우, 1xx 제외와 여러 프록시 합산, 실제 5초 기록 및 노드 간 읽기, 웹의 규칙별 100% 계산은 코드로 보았다. `members_show_what_the_proxies_see`는 모의 노드 자료로 조회한다.
- **다루지 않는 것** — 프록시 VM·전환은 `lb-proxy`, 인증서 관리는 `lb-tls`, 통신과 자동 확장의 공통 조회는 `lb-metrics`, 일반 멤버 경보는 `load-balancers`, 경보 등록과 유지 시간은 `alert-rules`·`alert-defaults`·`alerts`가 다룬다.
- **남은 의문**
  - `Q-1976` 빈 응답이 이전 누계를 지우지 않게 바뀌었다. 동일한 프록시와 통계 세대에서 다음 관측까지의 시간을 포함한다.
  - 의문(`Q-1977`, 별도 Rust 시험에서 재현) — 응답이 끊겨도 VM이 노드 목록에 남으면 현재 상태의 `all`에서 10초 뒤 빠진 대상이 상세의 `members`에는 최대 12회차의 수치와 함께 남을 수 있다. `crates/orbivisord/src/metrics/lb_proxy.rs::members`, `crates/orbivisord/src/metrics/lb_proxy.rs::all`, `crates/orbivisord/src/metrics/history.rs::read`.
  - `Q-1978` 빈 응답이 마지막 응답 시각을 연장하지 않는다. 과거 유효한 행이 남은 유예 구간과 그 뒤의 미관측을 구분한다.

- **추가 대조** — 앞단 통계만 있는 경우는 코드로 확인했다. 빈 응답만 반복한 경우의 결과를 일반화하지 않는다.
