<!-- 상태: 100-1 완료, 100-2 다음 -->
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
- [ ] API가 h2로 REST·WebSocket(watch·콘솔·원격 중계)을 준다, h1 클라이언트도 그대로
- [ ] 1시간 차트가 스트림으로 점을 더하고, 끊기면 폴링, 다시 이어지면 한 번 메운다
- [ ] fmt·clippy·전체 Rust·웹·main CI·실험실 배포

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
