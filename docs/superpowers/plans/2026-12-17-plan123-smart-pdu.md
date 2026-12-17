# 계획 123 — 스마트 랙 PDU 전력 읽기·콘센트 깨우기 (구현 계획)

설계: [2026-12-17-plan123-smart-pdu-design.md](../specs/2026-12-17-plan123-smart-pdu-design.md). 브랜치 `feat/plan123`.

## 정한 것(설계에 없던 세부)

- **PDU 이름으로 매핑한다**(id가 아니라). CLI·YAML이 읽기 쉽고 이름은 바꾸지 않는다. PDU를 지우려면 매핑을 먼저 뺀다(409).
- **노드가 어긋남을 본다.** PDU 값과 BMC·RAPL 값을 둘 다 가진 곳이 노드의 `PowerCache`라 확인을 노드에 둔다(리더가 노드 값을 다시 묻지 않는다).
- **시험은 받은 노드가 한다.** 폴링은 리더지만 시험은 요청을 받은 노드에서 한 번 읽는다(리더로 넘기는 길을 새로 만들지 않음 — 답에 `tested_from`).
- **카운터 맞춤은 리더 메모리.** 리더가 바뀌면 처음부터(카운터 기준만 다시 잡음).

## 123-1 자료형(orbivisor-types)

- `pdu.rs`: `PduSpec`·`PduStatus`·`PduCredential`(가린 `Debug`)·`PduProtocol`·`PduVendor`·`SnmpVersion`·`SnmpAuthProtocol`, `validate`(주소·비밀번호 길이·레거시·
  지문·폴링 간격), `OutletRef`, `counter_delta`, `EnergyTrack`(맞춤), `pdu_check`(어긋남 판정) — 순수.
- `Kind::Pdu`(`pdu`), 이력 추적 + 비밀 칸, `is_account_kind`, 기능 `pdu-power`(4 목록), `PowerSource::Pdu`(맨 앞, 30초)·`PowerSourceSetting::Pdu`,
  `PowerMeterConfig.outlets`, `NodePowerInfo.pdu_check`, `WakeMethod::Pdu`·`WakeKind::Pdu`, 보안 점검 `pdu-legacy`.
- 단위 시험: 원천 차례(pdu 먼저·90초 오래됨), 검사, 비밀 가림, 카운터 감김·초기화·큰 Δ, 맞춤 수렴·눈금 안 흔들림 없음, 어긋남 판정(BMC·RAPL·0 W).

## 123-2 SNMP·Redfish 클라이언트(orbivisor-api `pdu/`)

- `snmp.rs`: BER, USM(키 지역화·HMAC·AES-CFB), 엔진 찾기·시각 고침, GET·GETBULK 걷기·SET, v2c. 단위 시험: RFC 3414 A.3 키 지역화 벡터(SHA-1),
  BER 왕복, 메시지 서명·암호 왕복, 위조 답 거절.
- `vendors.rs`: sysObjectID → 프로필, 프로필마다 걷을 열과 해석(APC·Raritan·Eaton·Vertiv), 쓰기 OID·값. 단위 시험: 제조사마다 걷기 결과 → 콘센트 표.
- `redfish.rs`: 지문 고정 `HttpClient`, RackPDUs·Outlets 확장/하나씩, PowerControl. 단위 시험: 답 해석.
- 가짜: `tests/pdu_fake/`(시험 전용 — 같은 BER·USM으로 답하는 UDP 에이전트, 지문 고정 HTTPS Redfish PDU).

## 123-3 폴러·노드 전달·API

- 노드 사이 RPC `PduPower`(peer `pdu.rs` + `build.rs`), orbivisord 수집기의 받는 쪽(`PowerCache`에 `pdu` 값), 어긋남 확인을 `info()`에.
- `pdu/poller.rs` `PduPoller`(리더만, 2초 틱, PDU마다 간격·물러남, 노드마다 합·맞춤, status는 바뀔 때만), Prometheus(리더만).
- `pdus.rs` API: 목록·하나·만들기·바꾸기·지우기·시험·지문, 비밀 보존 규칙, 속도 제한, 감사. `node_hardware.rs`: `outlets` 검사(PDU 있음·
  다른 노드가 쓰는 콘센트 409·기능). `node_power.rs`: 깨우기 `pdu`(검사·켜기·잠금 확인), 대기 들어갈 때 끄기.
- 경로표·OpenAPI·보안 점검 입력.
- API 시험(`tests/pdu.rs`, FakeStorage): 만들기·보기에 비밀 없음·watch에 없음·비밀 보존/400·레거시 거절·권한(operator 403)·지우기 409·시험(가짜 SNMP·
  Redfish)·지문 409·매핑 검사·폴러가 노드에 값을 보냄(가짜 싱크)·깨우기 pdu 켜기·잠금 확인.

## 123-4 CLI

- `orbivisorctl pdu add|set|list|show|test|probe|remove`, `node hardware set --pdu-outlet`·`--power-source pdu`, `node power`의 `pdu check` 줄.

## 123-5 웹

- 설정 › 일반 **스마트 PDU** 카드(목록·추가/편집·시험·지우기·레거시 경고), 전력 원천 대화상자의 PDU 콘센트 줄·원천 `PDU`·어긋남 글, 전원 관리
  대화상자 깨우기 "PDU 콘센트". vitest.

## 123-6 문서·실험실

- `docs/guide/energy.md`(원천 표·PDU 절·깨우기·보안·한계), `hardware.md`(전력 원천 줄), `docs/index.md` 계획 목록, `scripts/fake-pdu.py`(Redfish PDU +
  net-snmp `pass_persist` 뒷단).
- 실험실(svc01·svc02): svc02에 `snmpd`(net-snmp 5.9, v3 사용자 SHA-256/AES) + `pass_persist`로 APC 콘센트 표, svc01에 가짜 Redfish PDU → PDU 둘
  등록·시험·매핑(svc01 → APC 콘센트 1+2, svc02 → Redfish 콘센트 3) → 노드 원천 `pdu`·kWh·Prometheus → 잘못된 매핑 경고 → 화면 찍기
  `~/ai-pjt/opLite-wt/shots-p123/`.

## 123-7 보안 검토·합치기

- diff 보안 검토(설계 §11 표를 하나씩), 고친 것 기록, `--no-ff` 합치기, 실험실 새 main 배포, CI 5분마다.
