# 계획 100 — 지표 실시간 스트림(watch 연결에 싣기)과 API HTTP/2

날짜 2026-12-11. 상태: 설계. 앞선 것: 계획 60(지표 기록), 계획 85(실시간 표시), 2026-12-11 재연결 기한 수정(`LiveProvider`).

## 1. 왜

- 지금 웹의 지표는 폴링이다. 차트마다 `GET …/metrics/history`를 1시간 범위면 5초, 그 밖은 60초마다 부른다(`web/src/charts/metrics.ts:19`).
  API 노드는 요청이 올 때마다 노드들에 `ReadMetrics`·`ReadMetricsHistory`를 묻는다(끌어오기). 노드 사이에도 밀어 주기가 없다.
- 화면 하나에 차트가 여럿이고 보는 사람이 여럿이면 요청이 그만큼 곱해진다. 사용자가 고른 방향(2026-12-11): **끝에서 끝까지 밀어 주기**
  (노드 → API 노드 → 브라우저), **끊기면 폴링으로 보고 다시 이어지면 스트림으로 돌아온다**, 스트림은 **따로 연결이 아니라 지금의
  `/watch` WebSocket에 싣는다**.
- API는 TLS ALPN에 `http/1.1`만 알린다(`crates/orbivisor-peer/src/tls.rs:141`). 브라우저는 출처마다 연결 6개만 쓰므로 답하지 않는 요청이
  쌓이면 다른 요청까지 줄을 선다(2026-12-11 "재연결 중" 멈춤을 키운 요인). 폴링 폴백도 이 길을 쓴다. 그래서 HTTP/2를 앞 단계로 둔다.

## 2. 목표·목표 아님

### 목표
1. **100-1 HTTP/2**: API가 ALPN `h2`, `http/1.1`을 알린다. REST는 h2로 다중화하고 WebSocket은 그대로 동작한다.
2. **100-2 노드 스트림**: 노드가 표본(5초)을 찍을 때마다 구독한 API 노드에 밀어 준다(peer 서버 스트리밍 RPC `StreamMetrics`).
3. **100-3 watch에 싣기**: 브라우저가 watch 연결로 지표 구독을 보내고, 같은 연결로 표본을 받는다. 권한은 구독할 때와 권한이 바뀔 때 다시 본다.
4. **100-4 웹**: 1시간 범위의 노드·VM 차트는 스트림으로 점을 더한다. 끊기면 폴링하고, 다시 이어지면 빈 구간을 한 번 메운 뒤 폴링을 멈춘다.

### 목표 아님
- 1일·1주·1년 범위(RRD 집계, 60초 폴링으로 충분), 클러스터 요약(`/metrics/cluster` — 10초 캐시의 집계), 에너지·GPU 기록 차트: 폴링 그대로.
- 원격 범위(계획 90-4 중계) 화면의 스트림: 폴링 그대로.
- WebTransport·SSE·gRPC-Web: 고르지 않는다(§9).

## 3. 100-1 API HTTP/2

- `api_server_config_with`의 ALPN을 `[h2, http/1.1]`로. axum `http2` 기능을 켠다(`axum::serve`는 hyper-util auto 빌더라 둘을 받는다).
- WebSocket: 브라우저는 h2 연결에서 서버가 `SETTINGS_ENABLE_CONNECT_PROTOCOL`(RFC 8441)을 알리면 그 위로, 아니면 따로 HTTP/1.1 연결을 열어
  WebSocket을 쓴다. 먼저 axum 0.8 + hyper 1.12에서 h2 확장 CONNECT가 되는지 확인하고, 되면 켠다(연결 하나). 안 되면 꺼 두어 브라우저가
  h1로 따로 열게 한다 — 어느 쪽이든 동작은 같다.
- 앞단 프록시·VIP(설계 §7.6): 문서의 nginx·HAProxy 예시가 h2 뒤에서 WebSocket을 넘기는지 시험한다. 바꿀 것이 있으면 안내서에 적는다.
- 다른 TLS 서버(peer gRPC, ACME HTTP-01, 콘솔)는 바꾸지 않는다.
- 시험: rustls 클라이언트로 ALPN h2 협상·REST 응답, h1 클라이언트가 그대로 되는지, 브라우저 e2e(Playwright)에서 `/watch`·콘솔이 열리는지.

## 4. 100-2 노드 스트림

### 4.1 노드 안
- `metrics::Store`의 `push_node`·`push_vm`(`crates/orbivisord/src/metrics/store.rs:90,100`)이 틱마다 한 번 `broadcast`로 묶음
  `Tick { at, node: NodeSample, vms: Vec<(Uuid, VmSample)> }`을 보낸다(버퍼 4 — 뒤처진 구독자는 `Lagged`, 다음 틱부터 이어 받는다).
  구독자가 없으면 보내지 않는다(비용 0).
- 인터페이스별 값(`interfaces`)과 GPU 값도 표본에 있는 그대로 싣는다(차트가 쓰는 칸만 남기는 것은 API 노드에서).

### 4.2 peer RPC
- `StreamMetrics(StreamMetricsRequest { node: bool, vms: Vec<Uuid> }) returns (stream MetricsTick)` — 서버 스트리밍, 벌크 레인.
  요청이 고른 것만 보낸다(`vms`가 비면 VM은 없음). 구독을 바꾸려면 새 스트림을 열고 옛것을 닫는다(바꿈은 드물다 — 화면 이동).
- 기능 `metrics-stream`을 `FEATURES` 끝에 더한다. 그 기능을 알리지 않는 노드(업그레이드 중)는 API 노드가 5초마다 `ReadMetrics`로 물어
  같은 `MetricsTick`을 만든다(§5.2). 브라우저는 차이를 모른다.
- 노드가 끊기거나 다시 시작하면 스트림이 끝난다. API 노드는 1초부터 30초까지 backoff로 다시 연다.

## 5. 100-3 watch 연결에 싣기

### 5.1 프로토콜(watch에 더함)
- 지금 watch는 서버 → 브라우저만 쓰고 들어오는 텍스트는 버린다(`crates/orbivisor-api/src/watch.rs:523-526`). 들어오는 메시지를 읽는다:
  - `{"type":"metrics-subscribe","targets":[{"kind":"node","id":…},{"kind":"vm","id":…}]}` — 지금 구독을 이것으로 **바꾼다**(멱등). 빈 목록 = 끊기.
- 나가는 메시지 추가:
  - `{"type":"metrics","kind":"node"|"vm","id":…,"at":<ms>,"sample":{…}}` — 차트 칸(`NodeSample`·`VmSample`의 공개 칸).
  - `{"type":"metrics-denied","targets":[…]}` — 권한 없는 대상(나머지는 받는다). 그 대상은 브라우저가 폴링으로 둔다(폴링도 403이면 지금처럼 오류 표시).
- 연결 쿼리에 `metrics=1`을 주고 서버 기능 `metrics-stream`이 클러스터 전체에 있을 때만 브라우저가 구독을 보낸다(옛 서버는 모르는 메시지를 버리므로
  보내도 해는 없지만, 폴백 판단을 분명히 한다).
- 상한: 연결마다 대상 64개(차트 화면 한 장에 충분), 넘으면 앞 64개만 받고 `metrics-denied`에 `reason:"limit"`.

### 5.2 API 노드의 구독 합치기(`MetricsRouter`)
- API 노드에 하나. 브라우저 연결들의 구독을 노드별로 합쳐(참조 수) 노드마다 스트림 **하나**를 연다. 같은 VM을 열 사람이 봐도 노드 스트림은 하나다.
- VM이 어느 노드에 있는지는 Raft의 `status.node`(이주하면 바뀜 — watch로 따라가 옛 노드 구독을 빼고 새 노드에 더함).
- 받은 틱을 구독한 연결들에 나눠 준다(연결마다 버퍼 8; 넘치면 그 연결에 `{"type":"metrics-gap"}`을 보내고 다음 틱부터 — 브라우저는 그 대상만 한 번
  다시 읽는다). 지표 때문에 watch 연결을 닫지 않는다(변경 사건이 우선).
- 권한: 구독할 때 노드는 `Root(ClusterRead)`, VM은 `Read(Vm)`(지금 `/nodes/{key}/metrics`·`/vms/{key}/metrics`와 같다, `authz_routes.rs:224,232`).
  권한이 바뀌면 watch가 이미 `permissions`로 연결을 닫는다(`watch.rs:293-` `judge`) — 다시 연결하면 구독을 다시 보내므로 새 권한으로 다시 본다.

## 6. 100-4 웹

- `LiveProvider`가 연결 상태와 함께 `subscribeMetrics(target)`(참조 수, 해제 함수)을 준다. 구독 묶음이 바뀌면 100 ms 모아 `metrics-subscribe` 한 번.
- 차트 훅(`useNodeHistory`·`useVmHistory`, 1시간 범위만):
  - **스트림**: 연결이 `live`이고 대상이 거부되지 않았으면 `refetchInterval: false`. `metrics` 메시지를 받으면 TanStack 캐시
    `["history", kind, key, "hour"]`의 점 배열 끝에 더한다(시각이 마지막 점보다 클 때만 — 겹침 없음, 1시간 넘은 앞 점은 잘라 냄).
  - **폴링**: 연결이 `offline`·`connecting`이거나 거부·`metrics-gap`이면 지금처럼 5초 폴링.
  - **복귀**: 다시 `live`가 되고 구독이 확인되면(첫 `metrics` 도착) 기록을 **한 번** 다시 읽어 빈 구간을 메우고 폴링을 멈춘다. 메운 뒤 온 틱은
    시각으로 겹침을 거른다.
  - 숨은 탭: 지금처럼 폴링을 멈추고(`refetchIntervalInBackground: false`), 구독도 푼다(보이면 다시 구독 + 한 번 메우기).
- 표시: 차트 머리에 "실시간"/"5초마다" 같은 표시는 더하지 않는다(계획 85 §3.12 — 평소 상태는 숨김).

## 7. 호환·업그레이드

- 섞인 판: 새 API 노드 + 옛 노드 → §4.2 대신 묻기. 옛 API 노드 + 새 브라우저 번들 → 기능이 없으므로 구독을 보내지 않고 폴링.
- 롤백: 기능 하나를 빼면 지금과 같다(데이터 형식 바뀜 없음 — Raft·RRD 그대로).

## 8. 시험

| 단 | 무엇 |
|---|---|
| 노드 단위 | `Store` broadcast: 구독자 없을 때 보내지 않음, Lagged 뒤 이어 받음 |
| peer | `StreamMetrics` 고른 VM만, 노드 다시 시작하면 스트림 끝남, 기능 없는 노드는 묻기로 같은 틱 |
| API | 구독 바꾸기(멱등), 권한 없는 대상 `metrics-denied`, 참조 수 합치기(연결 둘 → 노드 스트림 하나), VM 이주 때 노드 바꿈, 느린 연결 `metrics-gap` |
| 웹 | 스트림 → 끊김 → 폴링 → 복귀(한 번 메우기, 겹침 없음), 거부 대상만 폴링, 숨은 탭 구독 해제 |
| 랩 | 노드 2대, 브라우저 2개로 같은 VM 차트 — 노드 스트림 수 1, 요청 수(폴링 대비) 비교, orbivisord 재시작 중 차트 이어짐 |
| 규모 | `scale-it`에 구독 100개 + 노드 100개: API 노드 CPU·메모리, 틱 지연 p99 |

## 9. 고르지 않은 것

- **SSE**: `Last-Event-ID`가 revision과 맞고 재연결이 내장이지만, 브라우저 → 서버 구독 바꾸기를 따로 REST로 해야 하고 h1에서는 연결 슬롯을 하나 차지한다.
  watch를 이미 WebSocket으로 하므로 둘을 두면 재연결·권한 처리가 두 벌이 된다.
- **별도 `/metrics/stream` WebSocket**: 같은 이유(재연결·폴백·권한 두 벌, 오늘 고친 멈춤 같은 버그 자리가 둘).
- **WebTransport(HTTP/3)**: UDP 443, 앞단 프록시·VIP 대부분이 못 받음.

## 10. 단계

| 단계 | 내용 | 끝 기준 |
|---|---|---|
| 100-1 | HTTP/2(ALPN, axum http2, WebSocket 확인, 프록시 문서) | rustls·브라우저 e2e·랩 VIP |
| 100-2 | 노드 broadcast + `StreamMetrics` + 기능 `metrics-stream` | peer 시험 |
| 100-3 | watch 프로토콜 더함 + `MetricsRouter`(합치기·권한·이주·묻기 폴백) | API 시험 |
| 100-4 | 웹 구독·스트림/폴링/복귀 | 웹 시험, 랩 비교 |
| 100-5 | 문서(아키텍처 §7.3·§12, 안내서 web-ui), 규모 시험 | 규모 수치 |
