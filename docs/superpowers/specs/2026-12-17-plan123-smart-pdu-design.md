# 계획 123 설계 — 스마트 랙 PDU로 노드 전력 읽기(콘센트 계량)와 PDU 콘센트 깨우기

작성일: 2026-12-17
기준 트리: `f2021d1e`(origin/main). 사용자 승인 2026-12-17.
상위 문서: `2026-12-07-energy-design.md`(계획 93 — 전력 원천 차례·기록·DPM), 계획 82 하드웨어 감시(BMC 연결·비밀 다루기),
계획 72 `vmware/http.rs`(지문 고정 HTTPS).

## 1. 목표와 지금 있는 것

BMC가 없거나 믿기 어려운 노드(화이트박스·ARM·옛 서버)도 **벽 전력**을 정확히 읽게 한다. 랙의 스마트 PDU는 콘센트마다 실효 전력(W)과
누적 전력량(kWh)을 잰다 — 이것을 리더가 PDU마다 한 번에 읽어 노드에 나눠 준다.

| 있는 것(코드로 확인) | 곳 |
|---|---|
| 원천 차례 `bmc_redfish → bmc_ipmi → ipmi_inband → hwmon_meter → rapl → model`, 원천마다 나이 3배 넘으면 다음 | `orbivisor-types/src/power.rs` `PowerSource`·`pick_source` |
| 노드가 원천 값을 두는 캐시와 5초 표본 | `orbivisord/src/hardware/power.rs` `PowerCache` |
| 노드 전력 설정 `NodeHardwareSpec.power`(`deny_unknown_fields`) | `orbivisor-types/src/node_hardware.rs`, `PUT /nodes/{key}/hardware-settings` |
| 깨우기 방법 `wol`·`bmc`·`command`, 단계 차례(`power_sequence`) | `orbivisor-types/src/dpm.rs`, `orbivisor-api/src/node_power.rs` |
| 리더 전용 반복 작업 틀(`PowerManager`) | `orbivisor-api/src/power_manager.rs` |
| 지문 고정 HTTPS(핸드셰이크 안에서 비교 — 다르면 자격 증명을 보내기 전에 끊음), 지문만 재기(`probe`) | `orbivisor-api/src/vmware/http.rs` |
| 비밀 칸의 길(Raft에만, 보기는 `has_password`, watch 제외, 이력 가림, `Debug` 가림) | `NodeFence`·`NodeHardware`, `history.rs` `secret_paths` |
| 노드 사이 JSON gRPC(메서드 = `build.rs` 한 줄) | `orbivisor-peer` |
| 보안 기준 점검 항목 표 | `orbivisor-types/src/baseline.rs` `CHECKS` |

없는 것: SNMP 클라이언트, PDU 등록, 노드 ↔ 콘센트 매핑, `pdu` 원천, PDU 깨우기.

## 2. 범위

| 포함 | 제외(§12) |
|---|---|
| 종류 `Pdu`(클러스터 수준, admin만) — 이름·주소·프로토콜 `snmp`(v3)·`redfish`·자격 증명·제조사 프로필(`auto`는 sysObjectID로) | 입력(inlet)만 재는 PDU의 랙 합계를 노드에 나누기(추정) — 낮은 우선, 이번에 뺌 |
| 제조사 프로필: APC PowerNet-MIB rPDU2, Raritan PDU2-MIB, Eaton EATON-EPDU-MIB, Vertiv VERTIV-V5-MIB | ServerTech·Cyber Power·옛 APC `sPDU`, SNMP 트랩 |
| Redfish DMTF `PowerEquipment/RackPDUs/{id}/Outlets` — `PowerWatts`·`EnergykWh`·`PowerControl` | Redfish 세션 인증·이벤트 구독, CA로 검증(지문 고정만) |
| 노드 ↔ (PDU, 콘센트) 여럿(이중 전원 A/B 합) | 선언형 종류·Terraform 자원 `Pdu`(후속) |
| 원천 `pdu`를 차례 맨 앞에, `--power-source pdu`, API `power.source` | 경보 조건 새 종류(상태·감사로 알림 — §7) |
| 리더가 PDU마다 15~30초에 한 번(모든 콘센트를 한 질의로) 읽어 노드에 보냄 | |
| 누적 kWh 카운터로 에너지 맞춤(감김·초기화 처리) | |
| 매핑 확인: PDU 값이 그 노드의 BMC·RAPL과 크게 다르거나 켜진 노드인데 0에 가까우면 경고 | |
| 깨우기 방법 `pdu`(콘센트 켜기/끄기 — 따로 둔 쓰기 자격 증명, 기본 꺼짐) | |
| CLI `pdu add/list/show/test/probe/remove`, `node hardware set --pdu-outlet`, API, Prometheus, 웹, 안내서 | |

## 3. 자료형

### 3.1 종류 `Pdu`(orbivisor-types `pdu.rs`, 기능 `pdu-power`)

```jsonc
{ "address": "10.0.9.50",            // 호스트 이름·IP, ":포트" 가능(snmp 161, redfish 443). 스킴·경로·공백 없음
  "protocol": "snmp",                 // snmp | redfish
  "vendor": "auto",                   // auto | apc | raritan | eaton | vertiv (redfish는 무시)
  "snmp_version": "v3",               // v3(기본) | v2c(allow_legacy 필요)
  "auth": "sha256",                   // sha256(기본) | sha384 | sha512 | sha1(allow_legacy 필요). 프라이버시는 늘 AES-128
  "read": { "user": "orbi-ro", "password": "…", "priv_password": "…" },  // v3: 인증·암호 비밀번호(8자 이상) / redfish: 계정 / v2c: password = 커뮤니티
  "fingerprint": "AB:CD:…",           // redfish만, 필수(SHA-256 대문자 콜론)
  "rack_pdu": "1",                    // redfish `RackPDUs/{id}`(없으면 첫 멤버)
  "allow_legacy": false,              // v2c 커뮤니티·SHA-1을 받는다(보안 점검·웹 경고)
  "poll_secs": 20,                    // 15~30
  "control": null }                   // 콘센트 켜기/끄기 쓰기 자격 증명(read와 같은 꼴). 없으면 제어하지 않는다
```

- 비밀 칸: `read.password`·`read.priv_password`·`control.password`·`control.priv_password`. Raft에만 있고(기존 BMC·펜싱 비밀과
  같은 길 — 노드 데이터 디렉터리 0700, 따로 둔 암호화 키는 없음), `Debug`는 가리고, 보기는 `has_password`·`has_priv_password`,
  watch에 내보내지 않으며(`WATCHABLE`에 넣지 않음), 설정 이력은 가린다(`secret_paths`). 비밀번호를 빼고 다시 두면 같은 대상
  (프로토콜·주소·포트·사용자·SNMP 판·인증 방식, redfish는 지문까지)의 저장된 값을 쓰고, 대상을 바꾸며 빼면 **400** — 저장된 비밀을
  다른 곳으로 보내지 않는다(BMC와 같은 규칙).
- status(리더가 **바뀔 때만** 씀 — W 값은 쓰지 않는다): `reachable`, `vendor`(찾은 프로필), `model`(sysDescr·Redfish Model 앞 64자),
  `outlets`(콘센트 수), `control_ready`(제어 자격 증명으로 쓰기 가능을 확인했는지 — 시험 때만 셈), `error`(일반 이유만).
- 권한: 종류를 `is_account_kind`에 넣는다 → 읽기도 쓰기도 루트 `cluster.admin`.

### 3.2 노드 매핑 — `NodeHardwareSpec.power.outlets`

```jsonc
"power": { "source": "auto", "outlets": [ { "pdu": "rack3-a", "outlet": "7" }, { "pdu": "rack3-b", "outlet": "7" } ] }
```

- 1~8개, 같은 (PDU, 콘센트) 두 번 안 됨, PDU 이름은 있어야 하고(400), 콘센트 id는 1~32자 `[A-Za-z0-9._-]`.
- 다른 노드가 이미 쓰는 (PDU, 콘센트)는 **409** `outlet_in_use`(한 콘센트를 두 노드가 나누지 않는다).
- 노드 W = 매핑한 콘센트 W의 합(이중 전원). **하나라도 읽지 못하면 그 회차는 값이 없다**(반쪽 합은 틀린 값 — 다음 원천으로 내려간다).
- 옛 노드는 `outlets` 칸을 풀지 못하므로(`PowerMeterConfig`가 `deny_unknown_fields`) 모든 노드가 `pdu-power`를 알 때만 받는다.
- PDU를 지울 때 매핑한 노드가 있으면 **409** `pdu_in_use`(먼저 매핑을 뺀다).

### 3.3 원천 `pdu`

- `PowerSource::Pdu`를 **맨 앞**에: `pdu → bmc_redfish → bmc_ipmi → ipmi_inband → hwmon_meter → rapl → model`. 간격 30초(나이 90초 넘으면 다음
  원천). 추정이 아니다. `PowerSourceSetting::Pdu`(`--power-source pdu`), `pdu`로 고정하려면 `outlets`가 있어야 한다(400).

## 4. SNMP 클라이언트(orbivisor-api `pdu/snmp.rs`)

바깥 명령(`snmpget`)은 비밀번호를 명령 인자로 넘겨야 하고(프로세스 목록에 보임) 패키지 의존이 생기므로 **Rust로 직접** 쓴다.
`ring`(HMAC·SHA)과 이미 있는 `aes`(블록 암호 — CFB는 직접 20줄)만 쓴다.

- BER 부호화·해독(길이 짧은/긴 꼴, INTEGER, OCTET STRING, NULL, OID, Counter32·Gauge32·TimeTicks·Counter64, noSuchObject·noSuchInstance·
  endOfMibView), 받는 메시지 64 KiB까지, 깊이 제한.
- SNMPv3 USM(RFC 3414·3826·7860): 엔진 찾기(빈 엔진 id의 `Report` → `usmStatsUnknownEngineIDs`에서 엔진 id·boots·time), 키 지역화
  (비밀번호 1 MiB 늘려 해시 → `H(Ku‖engineID‖Ku)`), 인증 `usmHMAC192SHA256`·`usmHMAC256SHA384`·`usmHMAC384SHA512`(·레거시 `HMAC-SHA-96`),
  암호 AES-128-CFB(IV = boots‖time‖salt 8바이트), `notInTimeWindow` 보고면 시각을 고쳐 한 번 다시. 받은 답은 인증 확인 뒤에만 푼다.
  보안 수준은 **authPriv만**(noAuthNoPriv·authNoPriv·DES는 없음).
- v2c(`allow_legacy`만): 커뮤니티.
- 질의: `GET`, `GETBULK`로 열(column) 여럿을 한 번에 걷기(max-repetitions 64, 표 밖으로 나가면 멈춤, 걷기 하나에 요청 32개까지).
- UDP 한 번 3초, 두 번 다시(요청 id 새로), PDU 한 회차 전체 15초 제한. 엔진 id·boots·time은 PDU마다 기억한다(회차마다 찾지 않음).
- 쓰기는 `SET` 하나(콘센트 제어).

### 4.1 제조사 프로필(MIB에서 확인 — 설계 메모의 OID는 LibreNMS의 MIB 사본과 맞춰 봄)

| 프로필 | sysObjectID 앞 | 콘센트 W | 콘센트 에너지 | 콘센트 id | 켜기/끄기(쓰기) | 상태 |
|---|---|---|---|---|---|---|
| `apc` | `1.3.6.1.4.1.318` | rPDU2OutletMeteredStatusPower `…318.1.1.26.9.4.3.1.7`(W) | …Energy `.11`(0.1 kWh, 감김 2³¹) | …Number `.4` | rPDU2OutletSwitchedControlCommand `…26.9.2.4.1.5` = 1 켬 / 2 끔(행은 `.4` Number로 찾음) | …SwitchedStatusState `…26.9.2.3.1.5` 1 꺼짐 2 켜짐 |
| `raritan` | `1.3.6.1.4.1.13742` | outletSensorMeasurementsValue `…13742.6.5.4.3.1.4.{pdu}.{outlet}.5` | 같은 표 센서 8(Wh, 감김 2³²) | `{outlet}`(pdu 1), 아니면 `{pdu}.{outlet}` | switchingOperation `…13742.6.4.1.2.1.2.{pdu}.{outlet}` = 1 켬 / 0 끔 | 센서 14 상태 7 켜짐 8 꺼짐 |
| `eaton` | `1.3.6.1.4.1.534` | outletWatts `…534.6.6.7.6.5.1.3.{strap}.{outlet}` | outletWh `.4`(Wh, 감김 2³²) | `{outlet}`(strap 0), 아니면 `{strap}.{outlet}` | outletControlOnCmd `…6.6.1.4` / OffCmd `.3` = 0(곧바로) | outletControlStatus `.2` 0 꺼짐 1 켜짐 |
| `vertiv` | `1.3.6.1.4.1.21239` | pduOutletMeterRealPower `…21239.5.2.3.6.1.12`(W) | …Energy `.15`(Wh, 감김 2³²) | 표 색인 | pduOutletSwitchControl `…21239.5.2.3.5.1.6` = 2 켬 / 4 끔 | …SwitchState `.4` 1 켜짐 2 꺼짐 |

- Raritan 소수 자리(`outletSensorDecimalDigits` `…13742.6.3.5.4.1.7`)는 처음 읽을 때 콘센트 1의 센서 5·8 것을 한 번 읽어 모든 콘센트에 쓴다
  (한 PDU 안에서 같다).
- 음수 W(Eaton "읽기 없음")·`-1`(APC "지원 안 함")은 값 없음.
- 입력 합(inlet)은 화면 참고로만 읽는다(APC `rPDU2DeviceStatusPower` 0.01 kW, Raritan 입력 센서 5, Eaton `inputWatts` 총합 줄, Vertiv 없음) — 노드에 나누지 않는다.

## 5. Redfish PDU(orbivisor-api `pdu/redfish.rs`)

- **HTTPS만**, 지문 고정 `HttpClient`(계획 72)로 — 지문이 다르면 TLS 안에서 끊어 Basic 자격 증명을 보내지 않는다. 지문 없이 만들면
  **409** `untrusted_certificate`(`details.fingerprint` — 확인하고 다시 보냄, VMware 원본과 같은 틀). `pdu probe ADDRESS`는 지문만 잰다.
- 경로는 고정 틀만: `/redfish/v1/PowerEquipment/RackPDUs`(첫 멤버 찾기), `…/RackPDUs/{id}/Outlets?$expand=.($levels=1)` 한 번 —
  답의 `Members`에 `PowerWatts`가 없으면(확장을 모르는 PDU) 매핑된 콘센트만 하나씩(32개까지) 읽는다. `rack_pdu`·콘센트 id는
  `[A-Za-z0-9._-]`만(경로 주입 없음). 리다이렉트는 따르지 않는다. 답 1 MiB까지, 요청 하나 10초.
- 값: `PowerWatts.Reading`(W), `EnergykWh.Reading`(kWh, 감김 없음 — 줄면 초기화), `PowerState`.
- 제어: `POST …/Outlets/{n}/Actions/Outlet.PowerControl` `{"PowerState": "On"|"Off"}`(제어 계정으로). `PowerControlLocked: true`면 거절.

## 6. 리더 폴러(orbivisor-api `pdu/poller.rs` — `PduPoller`)

- 모든 노드에서 띄우고 **리더에서만** 일한다(`PowerManager`와 같은 틀). 2초 틱, PDU마다 다음 때가 되면 읽는다(`poll_secs` + 0~2초
  흔들기). PDU 하나에 동시에 읽기 하나, 실패하면 30초 → 60 → … 5분까지 물러난다.
- 한 회차: 모든 콘센트(W·에너지·이름)를 한 질의(GETBULK 걷기 / Redfish 확장 한 번)로 → 매핑을 모아 노드마다 합 → 노드에 보냄.
- **노드에 보내기**: 새 노드 사이 RPC `PduPower { watts, energy_wh?, age_ms }`(JSON, 2초 제한, 리더 자신이면 직접). 노드는 그 값을 `pdu` 원천으로
  `PowerCache`에 둔다(나이 = 받은 때 − `age_ms`). 노드가 이 RPC를 모르면(`unimplemented`) 그 노드는 건너뛴다(기능 상수로 막혀 생기지 않음).
- status는 바뀔 때만 쓴다(`reachable`·`vendor`·`model`·`outlets`·`error`).
- 리더가 바뀌면 메모리(엔진 시각·카운터·맞춤 상태)는 비고 새 리더가 다시 센다 — 노드는 90초 안에 새 값을 받는다(그 사이 값이 없으면 다음 원천).

### 6.1 카운터로 에너지 맞춤

PDU의 W는 순간값이고 kWh 기록은 W × 시간의 적분이다(계획 93 §5). 순간값이 몇 % 치우치면 kWh도 치우친다. PDU의 누적 카운터는 정확하므로
**보내는 W를 카운터에 맞춘다**:

```
Δ = counter_delta(이전, 지금, 감김)   // 늘면 차이, 줄었는데 이전이 감김의 90 % 위면 감김, 아니면 초기화 → 기준만 다시(Δ 없음)
E_pdu += Δ                            // 노드마다(콘센트 합)
E_sent += W_sent(이전) × dt          // 노드가 기록한 것
e = E_pdu − E_sent; e' = sign(e)·max(0, |e| − 해상도)     // 카운터 한 눈금 안은 무시(APC 100 Wh, 나머지 1 Wh, Redfish 1 Wh로 봄)
W_sent = W_inst + clamp(e' × 3600 / 900, ±10 % W_inst)   // 15분에 걸쳐 갚음
```

- 순수 함수(`orbivisor-types/src/pdu.rs` `counter_delta`·`EnergyTrack`)로 시험한다: 감김, 초기화, 너무 큰 Δ(20 kW × dt 넘음 → 초기화로 봄), 5 % 치우친 순간값이
  긴 시간에 카운터와 같아짐, 눈금 안 흔들림 없음.
- 콘센트 하나라도 에너지가 없으면 맞춤 없이 순간값만. Prometheus `orbivisor_pdu_node_energy_kwh_total{node}`(리더 노드만 — 리더가 바뀌면 0부터 — 카운터 꼴)로도 낸다.

## 7. 매핑 확인(잘못 꽂은 콘센트 잡기)

노드가 자기 `PowerCache`의 값으로 본다(PDU 값과 다른 원천 값을 둘 다 가진 곳):

- **벽 전력 원천**(BMC Redfish·IPMI·호스트 안 IPMI·hwmon 전력계) 가운데 값이 있는 첫 것과 견주어 `|pdu − ref| > max(40 W, 30 % × max(pdu, ref))`.
- 벽 원천이 없고 **RAPL**만 있으면 `pdu + 20 W < rapl`(CPU·메모리만으로도 콘센트보다 많이 씀 — 다른 콘센트).
- 원천과 상관없이 노드가 켜져 있는데 `pdu < 5 W`(빈 콘센트·꺼진 콘센트).
- 조건이 **5분 이어지면** `NodeStatus.power.pdu_check = {pdu_w, other, other_w, since}`(바뀔 때만 씀 — 값이 아니라 "어긋남 시작"만), 5분 이어 맞으면 지운다.
  로그 한 줄. 웹 전력 원천 대화상자·PDU 카드가 노란 글 "PDU 값이 BMC와 크게 다릅니다 — 콘센트 매핑을 확인하세요", CLI `node power`가
  `pdu check: …` 줄, `GET /pdus/{key}`의 노드 줄에 `mismatch`.

## 8. 깨우기 방법 `pdu`

- `WakeMethod::Pdu`(칸 없음). 넣으려면 이 노드에 `outlets`가 있고 그 PDU **모두에 `control`이 있어야** 한다(400). 기능 `pdu-power`.
- **대기에 들어갈 때**(`powering_off → standby`, 리스 끊김·OS 종료 확인 뒤) 깨우기 방법에 `pdu`가 있으면 매핑한 콘센트를 **끈다** — 단
  **잠금 확인**: 노드가 오프라인이고 그 콘센트 W 합이 `max(2 × standby_w, 40 W)`(100 W까지) 아래일 때만(서버가 정말 꺼졌다 — 잘못된 매핑이 다른 켜진 서버를 끊지 않게).
  넘으면 끄지 않고 `last_error`·감사에 남긴다.
- **깨우기**: 콘센트를 켠다. 모두 이미 켜져 있으면(대기 때 끄지 못함) 같은 잠금 확인 뒤 끄고 10초 뒤 켠다(AC 복구로 켜짐). 서버 BIOS의
  "AC 전원 복구 = 켜기(Power On)"가 필요하다(안내서). 실패는 다른 방법과 같은 차례(곧 다음 방법).
- 모든 켜기·끄기는 시스템 감사 줄 `pdu.outlet`(`detail`: `dpm: rack3-a/7 off (node svc04)`)과 Task 기록(`node-wake` `method: pdu`).

## 9. API·CLI·Prometheus·웹

| 할 일 | API(모두 루트 `cluster.admin`) | CLI |
|---|---|---|
| 목록·하나 | `GET /pdus`, `GET /pdus/{key}`(콘센트를 매핑한 노드와 어긋남) | `pdu list`, `pdu show NAME` |
| 만들기 | `POST /pdus` `{name, …}` 201 | `pdu add NAME --address A --snmp --user U --auth sha256 [--vendor V]`(비밀번호 둘은 표준 입력 두 줄), `--redfish --user U --fingerprint F`(비밀번호 표준 입력), `--v2c --allow-legacy`(커뮤니티 표준 입력), `--control-user U`(제어 비밀번호 표준 입력 뒤 줄) |
| 바꾸기 | `PUT /pdus/{key}`(If-Match, 통째로 — 비밀은 빼면 같은 대상의 것) | `pdu set NAME …` |
| 지우기 | `DELETE /pdus/{key}`(매핑 있으면 409 `pdu_in_use`) | `pdu remove NAME` |
| 시험 | `POST /pdus/{key}/test` — 그 자리에서 한 번 읽음(받은 노드가): 찾은 프로필·모델·콘센트 표(id·이름·W·kWh·켜짐)·입력 W | `pdu test NAME` |
| 지문 | `POST /pdus/probe {address}` → `{fingerprint}`(자격 증명 없이) | `pdu probe ADDRESS` |
| 매핑 | `PUT /nodes/{key}/hardware-settings` `power.outlets` | `node hardware set NODE --pdu-outlet rack3-a:7 --pdu-outlet rack3-b:7`(`--pdu-outlet none`은 지움), `--power-source pdu` |
| 깨우기 | `PUT /nodes/{key}/power-settings` `wake: [{kind: "pdu"}]` | `node power-settings set -f` |

- 오류 문구에 주소·비밀을 넣지 않는다(일반 이유: `timed out`, `authentication failed`, `unknown user`, `decryption failed`, `wrong digest`,
  `not in time window`, `unknown vendor (sysObjectID …)` 만).
- **속도 제한**: 시험·지문은 PDU(주소)마다 5초에 한 번(넘으면 429 `rate_limited`), 시험과 폴러는 같은 PDU 자물쇠.
- **SSRF**: 주소는 admin이 등록한 것만 쓰고(시험도 저장한 PDU만), 형식 검사(스킴·경로·사용자 정보·공백·제어 문자 없음, 253자),
  Redfish 경로는 고정 틀 + 안전한 id 글자, 리다이렉트를 따르지 않음. `probe`는 TLS 핸드셰이크만(요청을 보내지 않음).
- Prometheus(리더 노드만): `orbivisor_pdu_up{pdu}`, `orbivisor_pdu_outlets{pdu}`, `orbivisor_pdu_node_energy_kwh_total{node}`. 노드 W는 그대로
  `orbivisor_node_power_watts{node, source="pdu"}`.
- 보안 점검: 클러스터 항목 `pdu-legacy`(경고 — v2c·SHA-1 PDU가 있으면, 이름을 `detail`에).
- 웹(최소): **설정 › 일반**의 에너지 카드 옆 **스마트 PDU** 카드(목록 — 이름·주소·프로토콜·프로필·닿음·매핑 노드 수·제어 켬·레거시 경고, 추가/편집
  대화상자, 시험 결과 표, 지우기), 노드 하드웨어 탭 **전력 원천** 대화상자에 "PDU 콘센트" 줄(PDU 고르기 + 콘센트 id, 줄 더하기)·원천 `PDU`·어긋남
  노란 글, **전원 관리** 대화상자 깨우기 방법 "PDU 콘센트".

## 10. 섞인 판

기능 상수 `pdu-power`. 이것 없이는 `Pdu` 만들기·`outlets`·원천 `pdu`·깨우기 `pdu`가 **409** `cluster_upgrading`. 옛 노드는 `PduPower` RPC를 모른다(보내지
않음). `NodePowerInfo.pdu_check`는 새 칸(옛 판은 버림). 데이터 형식 번호는 그대로(새 종류·새 칸 — 기능으로 막힘). 되돌리기 전에 `Pdu`·매핑·깨우기
`pdu`를 지운다.

## 11. 보안

| 위협 | 막는 것 |
|---|---|
| 평문 SNMP(v1/v2c 커뮤니티 도청·위조) | 기본은 **SNMPv3 authPriv**(SHA-256 이상 + AES-128)만. v2c·SHA-1은 `allow_legacy: true`를 명시해야 받고, 웹 카드가 노란 경고, 보안 점검 `pdu-legacy` 경고. noAuthNoPriv·authNoPriv·DES는 지원하지 않는다 |
| Redfish 중간자(자격 증명 가로채기) | HTTPS만, **지문 고정**(TLS 핸드셰이크 안에서 비교 — 다르면 요청을 보내기 전에 끊음). 지문 없이 만들면 409로 서버 지문을 보이고 사람이 확인해 넣는다. 읽기 계정은 **읽기 전용 역할**을 권함(안내서·웹 도움말) |
| 비밀 새어 나감 | Raft에만(BMC·펜싱 비밀과 같은 길 — 따로 둔 암호화 키는 없다는 것을 안내서에 적음), API 응답·watch·설정 이력·감사·로그·오류 문구에 없음, `Debug` 가림, 비밀을 다른 대상으로 다시 쓰지 않음(대상 바뀌면 400). SNMP 비밀번호는 명령 인자로 넘기지 않는다(바깥 명령을 쓰지 않음) |
| 콘센트 제어 남용(다른 서버 전원 끊기) | 제어는 **따로 둔 쓰기 자격 증명**(`control`)이 있어야만, 기본 꺼짐. 깨우기 방법 `pdu`도 admin이 따로 넣어야 함. 끄기는 대기 차례 안에서만, **잠금 확인**(콘센트 W 합이 대기 수준일 때만). 모든 켜기·끄기는 감사 `pdu.outlet`. API에 콘센트를 마음대로 켜고 끄는 끝점은 두지 않는다 |
| SSRF(아무 내부 주소로 요청) | admin만 PDU를 등록. 시험은 저장한 PDU만. 주소 형식 검사, Redfish 경로 고정 틀·안전한 id, 리다이렉트 안 따름, `probe`는 핸드셰이크만. 시간 제한(UDP 3초×3, HTTP 10초, 회차 15초)과 속도 제한(시험·지문 5초에 한 번, 폴링 15초 이상) |
| 위조 응답·큰 답으로 데몬 괴롭히기 | SNMPv3 답은 HMAC 확인 뒤에만 해독·해석, 요청 id·메시지 id 대조, 답 64 KiB·BER 깊이·걷기 요청 수 상한, Redfish 답 1 MiB. W는 0~100 kW 밖이면 버림 |
| 권한 | `Pdu`는 계정 종류처럼 읽기·쓰기 모두 루트 `cluster.admin`. 경로표(`authz_routes`)에 모든 끝점. 만들기·바꾸기·지우기·시험·지문은 감사(`AuditNote`), 노드 사이 `PduPower`는 클러스터 mTLS(멤버만)이고 값 범위를 검사 |

## 12. 한계(이번에 뺀 것)

- **실제 PDU는 확인하지 않았다.** OID는 제조사 MIB 사본으로 맞추고, SNMPv3는 실험실의 net-snmp 5.9 `snmpd`(SHA-256·AES)와, Redfish는 가짜 서버와 시험했다.
- 입력만 재는 PDU의 랙 합계를 노드에 나누기(추정)는 뺐다 — 콘센트 계량 PDU만 노드 원천이 된다(입력 W는 시험·화면 참고).
- 선언형 `Pdu`·Terraform 자원, SNMP 트랩, Redfish CA 검증(지문 고정만), AES-192/256(표준이 아닌 키 늘리기)·DES는 없다.
- 새 경보 조건은 두지 않았다(매핑 어긋남은 상태·로그·화면). 콘센트별 W 기록(RRD)은 없다(노드 합만 노드 기록에).
