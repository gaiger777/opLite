<!-- 상태: 완료(100-1~5) -->
# Orbivisor 계획 100: 지표 실시간 스트림(watch 연결에 싣기)과 API HTTP/2

**Goal:** 웹 차트 지표를 노드 → API 노드 → 브라우저로 밀어 준다. 지금의 `/watch` WebSocket에 싣고, 끊기면 폴링, 다시 이어지면
한 번 메우고 스트림으로. 앞 단계로 API를 HTTP/2로.

**설계:** `docs/superpowers/specs/2026-12-11-metrics-stream-design.md`.

## 단계

| 단계 | 내용 | 시험 |
|---|---|---|
| 100-1 | API ALPN `h2, http/1.1`, axum `http2`. h2 앞 손질(`orbivisor_api::h2_compatible`): `Host`가 없으면 `:authority`로, WebSocket 확장 CONNECT는 GET + `Upgrade: websocket`으로(라우트·권한·감사가 h1과 같게), `WebSocketUpgrade`를 꺼내는 추출기 `WsUpgrade`만 CONNECT로 | peer `tls` 단위(ALPN h2·h1 그대로), API `h2`(REST·같은 출처·WebSocket 확장 CONNECT), 브라우저 e2e 전부(Chrome이 h2로) |
| 100-2 | 노드 `Store` broadcast `Tick` + peer `StreamMetrics` + 기능 `metrics-stream` | 노드 단위, peer |
| 100-3 | watch 프로토콜(`metrics-subscribe`·`metrics`·`metrics-denied`·`metrics-gap`) + `MetricsRouter`(합치기·권한·이주·묻기 폴백) | API |
| 100-4 | 웹 `LiveProvider.subscribeMetrics`, 차트 훅 스트림/폴링/복귀 | vitest |
| 100-5 | 문서(아키텍처·web-ui·앞단 프록시), 규모 시험, 실험실 | 실험실 |

## 완료 기준
- [x] API가 h2로 REST·WebSocket(watch·콘솔·원격 중계)을 준다, h1 클라이언트도 그대로
- [x] 1시간 차트가 스트림으로 점을 더하고, 끊기면 폴링, 다시 이어지면 한 번 메운다
- [x] fmt·clippy·전체 Rust·웹·main CI·실험실 배포

## 실행 후 기록
### 100-1 (2026-12-13)
- ALPN `h2, http/1.1`(API만 — peer gRPC·ACME HTTP-01·백업 받기는 그대로), axum `http2`, hyper `http2`. `axum::serve`가 이미
  `enable_connect_protocol`을 켠다.
- 설계는 "CONNECT를 손잡이 앞에서 되돌림"이었지만 감사(`GET`=읽기)·권한 규칙(`rule(method, …)`)·펜스·쓰기 출처 확인
  (`Upgrade: websocket`)·원격 중계(`method == GET`)가 모두 WebSocket을 `GET`으로 본다. 그래서 요청은 끝까지 `GET` +
  `Upgrade: websocket`이고, `WebSocketUpgrade`를 꺼내는 추출기 `WsUpgrade`(watch·콘솔·원격 중계)만 잠깐 `CONNECT`로 둔다.
- `Host` 채우기가 없으면 h2 쿠키 요청이 403 `cross_origin`이다(시험이 그것 없이 실패함을 확인).
- `RemoteClient`(클러스터 사이)·orbivisorctl(reqwest, http2 기능 없음)은 h1 그대로.
- 앞단: nginx 예(`proxy_http_version 1.1`)는 그대로, HAProxy는 `alpn h2,http/1.1`을 더하면 브라우저 쪽도 h2(실험실에 HAProxy가
  없어 확인하지 않음). 브라우저 h2 WebSocket은 linux-kvm 브라우저 e2e(Chrome, 노드 TLS)가 본다.

### 100-2 (2026-12-13)
- `MetricsStore::push_tick(at, node, vms)`가 샘플러의 `push_node`·`push_vm` 고리를 갈음한다: 넣고, 구독자가 있을 때만 묶음
  `orbivisor_peer::MetricsTick { at, node, vms }`을 `broadcast`(버퍼 4)로 보낸다(없으면 복사도 없다).
- `MetricsSource::subscribe()`(기본 `None`), `StoreSource`가 저장소 방송을 준다. 시험 가짜 지표들은 그대로.
- peer `StreamMetrics(StreamMetricsRequest { node, vms }) → stream MetricsTick`(JSON 서버 스트림, bulk 레인). 서버는
  `MetricsTick::select`로 바란 것만, 남는 것이 없는 틱은 보내지 않고, 뒤처지면(`Lagged`) 다음 틱부터. 소스가 없거나 밀어 주지
  않으면 `unimplemented` → 클라이언트 `Peers::stream_metrics`가 `Ok(None)`.
- 기능 `metrics-stream`(`FEATURES` 끝). 옛 노드에 `ReadMetrics`로 묻는 폴백은 API 노드의 `MetricsRouter` 일이라 100-3에서.
- 시험: 저장소 `a_tick_is_stored_and_sent_to_subscribers`, peer `metrics_ticks_are_streamed_from_a_member`(고르기·빈 틱 빼기·
  옛 노드 `None`·멤버 아님 403).

### 100-3 (2026-12-13)
- `WatchQuery.metrics: bool`(`heartbeat`처럼 `metrics=true`, 기본 거짓 — 없으면 들어오는 메시지를 지금처럼 버린다).
- `crates/orbivisor-api/src/metrics_stream.rs`: `MetricsRouter`(`AppState.metrics_router`)와 연결마다 `Subscription`(떨구면 빠짐).
  구독을 바꿀 때와 연결이 5초마다 부르는 `refresh`(라우터 전체에 5초 한 번)에 노드별로 합쳐(`rebalance`) 노드마다 흐름 작업
  하나 — 바라는 것이 바뀌면 `watch` 채널로 알려 다시 열고, 바라는 노드가 아니게 되면 보내는 쪽을 떨궈 끝낸다.
- 흐름 열기: 이 노드는 `MetricsSource::subscribe`(없으면 묻기), 다른 노드는 `metrics-stream`을 알리면 `Peers::stream_metrics`
  (`None`이면 묻기), 아니면 묻기. 끝나거나 열지 못하면 1초부터 30초까지 backoff. 묻기는 5초마다 `read_node`, 처음은 자리만
  잡는다(브라우저는 구독 전에 이미 읽었다).
- 나눠 주기: 대상마다 JSON 한 번 만들고 연결마다 틱 하나를 묶음으로 `try_send`(버퍼 8), 찼으면 그 틱을 버리고 틈 표시 →
  연결이 다음 묶음 뒤 `metrics-gap`.
- 권한: 노드는 `Read(Node)`(호스트 폴더), VM은 `Read(Vm)` — 읽을 수 있는 목록(`authz.filter`)에 있는 것만. 없거나 읽을 수 없으면
  `forbidden`(존재를 드러내지 않는다), 64개 넘으면 `limit`. 권한이 바뀌면 watch가 이미 `permissions`로 닫는다.
- 표본은 REST와 같은 `NodeSample`·`VmSample` 그대로(인터페이스 값 포함).
- 시험 `tests/metrics_stream.rs`: 이 노드 방송(노드·VM, 구독 안 한 VM은 안 옴, 빈 목록이면 흐름 닫힘, 상한), 권한 없는 사용자,
  `metrics=true` 없으면 무시, 밀어 주지 않는 소스는 묻기. 다른 노드 흐름은 peer 시험(100-2)과 실험실(100-5)이 본다.

### 100-4 (2026-12-13)
- 차트 캐시는 점 배열이 아니라 기록 응답(`start`·`step_ms`·열)이다. 그래서 서버 `metrics` 메시지에 `values`(기록 칸 이름 → 값,
  `NODE_FIELDS`+`POWER_FIELDS`·`VM_FIELDS` — 기록 파일 5초 칸과 같은 값)를 더하고, 웹 `appendPoint`가 칸 `floor(at/step)*step`에
  넣는다(앞이면 버림, 건너뛰면 비움, 범위를 넘게 건너뛰면 그대로, 앞을 잘라 길이 유지, 열에 없는 칸은 비움).
- `web/src/api/metricsStream.ts` `MetricsHub`: 대상마다 참조 수, 묶음이 바뀌면 100 ms 모아 `metrics-subscribe`, 연결마다(`attach`)
  바로 전체를 보냄, 끊기면(`detach`) 모두 폴링. 대상의 "스트림 중"은 이 연결에서 첫 점을 받은 뒤부터 끊김·거절까지.
- `LiveProvider`: 이 클러스터면 `&heartbeat=true&metrics=true`, 열리면 `attach`, `retry`·정리에서 `detach`, `metrics*` 메시지를
  모으기로. 원격 범위는 `MetricsContext`가 `null`(폴링만). 기능 검사는 없다 — 번들을 준 API 노드가 늘 그 쿼리를 알고, 옛 노드는
  API 노드가 묻기로 메운다.
- 차트 훅 `useNodeHistory`·`useVmHistory`: 1시간 범위·보이는 탭·id를 알 때 구독(노드 이름 키는 노드 목록 캐시에서 id). 첫 점과
  `gap`이면 한 번 다시 읽음. 스트림 중이면 `refetchInterval` 1분(요약 `stats`·`pct`를 새로), 아니면 지금처럼 5초.
- 시험: `metricsStream.test.ts`(칸 넣기·겹침·빈 칸, 모으기 묶음·첫 점·틈·끊김·거절), `LiveProvider.test.tsx`(쿼리, 구독 메시지, 첫 점
  더하고 한 번 다시 읽기, 다음 점 더하기), API `metrics_stream`이 `values`를 본다.

### 100-5 (2026-12-13)
- main CI: 100-1(eae6aebf) 모든 작업 통과 — linux-kvm 브라우저 e2e가 Chrome h2로 watch·콘솔 WebSocket을 쓴다. 100-2~4는 c29ed812.
- 실험실(svc01·svc02, c29ed812 배포): `curl --http2`가 `http_version` 2. svc01 API의 watch(`metrics=true`, 토큰)에 svc02 노드·svc02의
  VM(`san-vm`)·svc01 노드·svc01의 VM(`test-vm`)을 구독하니 3초 안에 첫 점, 그 뒤 5초마다 넷 모두(svc02 것은 peer `StreamMetrics`,
  svc01 것은 저장소 방송) `values`와 함께 왔다. 시험 토큰은 지웠다.
- 규모: API 시험 `many_connections_share_one_stream_per_node` — 연결 50개가 같은 노드를 구독해도 노드 흐름(방송 구독)은 하나, 모두
  닫으면 흐름도 닫힌다.
- 남은 것: 앞단 HAProxy h2(`alpn h2,http/1.1`)는 실험실에 HAProxy가 없어 보지 않았다. 롤링 업그레이드 중 앞단이 API 노드 여럿을
  나눠 주면 새 번들의 `metrics=true`(·`heartbeat=true`)를 옛 노드가 400으로 거절할 수 있다(하트비트와 같은 위험 — 업그레이드가 끝나면
  풀린다).
