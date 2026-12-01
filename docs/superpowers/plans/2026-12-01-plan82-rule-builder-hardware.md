# Orbivisor 계획 82: 규칙 빌더와 하드웨어 감시 — 다중 조건(AND/OR/NOT) 경보·HA 검사, 그림 편집기, PSU·팬·온도·디스크·메모리·BMC 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 경보 규칙과 HA 검사가 조건 여러 개를 그리고·또는·아님으로 묶을 수 있게 하고(잎마다 지속 시간, 3값 논리, 어느 조건이 맞았는지 알림에), 웹에서 카드·묶음을
끌어 놓아 만들며 사람 말 문장과 "지금 이 규칙이면 울리나"를 바로 보이고, 노드의 하드웨어(전원 공급 장치·이중화·팬·온도·전압·메모리 ECC·디스크 SMART·RAID·BMC·포트 오류)를
읽어 노드 상태에 요약하고 경보·HA 조건으로 쓴다. 펜싱으로 이어지는 다중 조건은 안전 규칙과 관찰 모드로 묶는다.
**설계:** `docs/superpowers/specs/2026-12-01-rule-builder-hardware-design.md`.
**선행:** 계획 1~80(계획 60 경보, 52 HA 검사, 51 펜싱, 75 물리 관계·링크 경보, 71 `dnd`, 79 기본 안전 규칙, 80 시각 언어). 계획 81(다른 가지)과는 기본 규칙 설치 장치·조건 목록이 겹친다 — 합칠 때 둘 다.

## 범위
| 포함 | 제외 |
|---|---|
| 조건 트리 `all`·`any`·`not`, 잎 `for_secs`·`on: host`·`within_secs`, Kleene 평가, `matched` | 대상 사이 셈("노드 두 대 이상") — 계획 81 클러스터 대상 위에 다음에 |
| `POST /alert-rules/-preview`, 식 언어 `--when`, Terraform `alert_rule`·`ha_check`·`node_hardware` | 지난 기록으로 백테스트 |
| 웹 규칙 편집기(부품 상자·카드·묶음·끌어 놓기·문장·지금 평가·템플릿·CLI로 보기) | 자유 산술 식·규칙 사이 참조 |
| 하드웨어 수집: hwmon·EDAC·SMART·mdraid·in-band IPMI·Redfish·IPMI LAN·SEL/로그 | 스위치 SNMP/gNMI, 광 모듈 DOM, GPU, `storcli`·`ssacli` |
| `NodeStatus.hardware`, `NodeHardware`(BMC 자격 증명), `GET /nodes/{key}/hardware` | 펌웨어 업데이트, BMC 사용자 관리 |
| 경보 `hw_*` 아홉·`node_power_off`·`TempMax`·`NetErrors`·`speed_drop`, 기본 규칙 넷 | 하드웨어 예측 자동 대응(볼륨 옮기기) |
| HA 검사 `when`·역할 `node`·`power_off` 잎·안전 규칙·관찰 모드 | 다중 조건 검사의 노드별 덮기(`nodes`) |

## 단계 (이 차례로, 단계마다 리뷰 후 main에)
| 단계 | 내용 | 서버 | 의존 |
|---|---|---|---|
| 82-1 | 타입: `Term`·`AlertCondition::{All,Any,Not}`·손 `Deserialize`, 검증(잎 16·깊이 4·대상 하나·평가 자리 하나·긍정 잎·경로 붙은 오류), 순수 평가(Kleene·타이머·`matched`), 식 언어(`alert/expr.rs` 파서·프린터·고정 표 `tests/fixtures/rule-expr.json`), 기능 `rule-builder`, OpenAPI·`gen:api` | 타입 | — |
| 82-2 | 경보 엔진에 트리(노드·리더), 잎 타이머(메모리), `ActiveAlert.matched`, 알림 `Condition:`·`Matched:`·webhook `matched`, `POST /alert-rules/-preview`(peer `AlertPreview`, 3초·429·200 대상), 목록 `evaluator`·`expression`, CLI `--when`·`-f`·`alert rule preview`, Terraform 종류 둘, 기본 규칙 설치 → 깐 이름 목록(`status.alerts.defaults`) | **API·peer** | 82-1 |
| 82-3 | 웹 `web/src/rules/`: 트리 모델·`describeTree`(ko/en)·`RuleTree`·카드·묶음·연결 띠·부품 상자(대상별·자리 섞임 흐림)·`dnd` 끌기·`[+ 조건]`·한도, `/alerts/rules/-new`·`/{name}` 쪽, 지금 평가(800 ms 늦춤), 템플릿 서랍, CLI로 보기, 목록 조건 열·자리 배지, 390 폭, axe | 82-2 사용 | 82-2 |
| 82-4 | 노드 `orbivisord/src/hardware/`: hwmon·EDAC·SMART·mdraid·in-band IPMI 수집기, 건강 단계 판정(순수), `NodeStatus.hardware` 바뀔 때만 쓰기(오류 수 1분 묶음), `NodeSample.temp_max_c`, `GET /nodes/{key}/hardware`(peer), `[test] hardware_root`·`hardware_path`, `scripts/fakehw/`(시나리오·가짜 `smartctl`·`ipmitool`), 기능 `hardware-health` | **노드·API** | — (82-1과 나란히) |
| 82-5 | BMC: 종류 `NodeHardware`, `PUT/GET /nodes/{key}/hardware-settings`·`…/test`(admin, 비밀 가림·`has_password`·watch 제외), `from_fence`, Redfish(롤업 60초·상세 10분·로그 5분, 옛/새 스키마)·IPMI LAN, 동시 하나·물러남, `scripts/fake-redfish.py`, 선언형 종류 | **API·노드** | 82-4 |
| 82-6 | 하드웨어 경보: `hw_psu_redundancy_lost`·`hw_psu_failed`·`hw_fan_failed`·`hw_temperature`·`hw_disk_failing`·`hw_memory_errors`·`hw_raid_degraded`·`hw_bmc_unreachable`·`hw_sensor`·`hw_event`, `node_power_off`, 지표 `temp_max`·`net_errors`, `node_link_down.speed_drop`, `AlertSubject.component`, `NodeOffline` 전원 detail, 기본 규칙 넷, 웹 노드 상세 "하드웨어" 탭·BMC 대화상자·대시보드 칩·KPI·맵 표·포트 오류·"이 부품 경보 만들기", CLI `node hardware …`, 편집기 하드웨어 묶음 | API·웹 | 82-2·82-3·82-5 |
| 82-7 | HA: `HaCheckSpec.when`(target과 하나만)·역할 `node`·`observe`, 노드 `CheckReport.parts`·`rev`, 리더 트리 평가(리스 오래됨 → 모름)·`power_off` 읽기(5초·15초 시한)·안전 규칙(DNF 가지 증거·grace 30·한 번에 하나·과반 경고), 관찰 Task `ha-check-observe`·조건 `ha_check_observed`, 웹 HA 편집기(`RuleTree` 재사용)·목록 "관찰"·"했을 일", CLI `ha-check add --when`·`preview` | **HA** | 82-1·82-3·82-6 |
| 82-8 | 문서(`docs/guide/` 경보·HA·하드웨어 절, 리스 경로와 다중 조건 검사의 경계 그림, 되돌리기 전 새 규칙 지우기), 실험실(svc01·svc02 가짜 sysfs·가짜 Redfish 시나리오), 리뷰 두 번, `docs/index.md` | 없음 | 82-1~82-7 |

## 섞인 판·데이터 형식
- 기능 상수 `rule-builder`(트리·`matched`·HA `when`)와 `hardware-health`(하드웨어 상태·종류·조건·끝점) — 모든 노드가 알릴 때만 받음(409 `cluster_upgrading`). 웹은 클러스터 기능이 없으면 카드 하나 모드·하드웨어 탭 "업그레이드 뒤".
- 데이터 형식 번호 1 그대로, `data-format.txt`에 같은 번호의 새 지문(기능 상수로 막힘 — 계획 79·81 판단).

## 완료 기준 (계획 82)
- [ ] 단일 조건 규칙의 JSON·평가·경보 키·알림 문구가 바뀌지 않음(바이트 같음 시험), 옛 규칙 그대로 동작
- [ ] 트리 규칙(`node.cpu > 90 for 5m and (node.mem_percent > 95 or hw.psu_redundancy_lost)`)이 API·CLI `--when`·선언형·Terraform으로 만들어지고, 알림 본문에 `Condition`·`Matched` 줄
- [ ] 잎 16·깊이 4·대상 섞임·평가 자리 섞임·긍정 잎 없음이 경로 붙은 400, 모름이 거짓으로 새지 않음(Kleene 표 시험)
- [ ] 웹 편집기: 마우스 끌기·키보드 끌기·`[+ 조건]`만으로 같은 트리를 만들 수 있고, 문장 미리 보기(ko/en)·지금 평가(참·거짓·모름·matched)·템플릿 7개·CLI로 보기, 390 폭 가로 넘침 0, axe 0
- [ ] 하드웨어: 가짜 sysfs·가짜 명령·가짜 Redfish 시나리오(PSU 빠짐·팬 고장·온도 위험·SMART 실패·NVMe 마모·ECC·md 저하·BMC 닿지 않음)마다 노드 상세 탭·경보가 맞고, 값만 바뀔 때 Raft 쓰기 0번
- [ ] BMC 비밀번호가 응답·watch·로그·Task 오류 어디에도 없음, `from_fence` 동작, 가짜 Redfish 요청 수 시간당 ≤ 120(노드 하나)
- [ ] 기본 규칙 넷이 이미 13개를 깐 클러스터에 한 번만 더해짐(계획 81과 합친 뒤에도)
- [ ] HA: 모름·하드웨어만 가지·`not`만 가지·과반 참·두 노드 동시 참·리더 자신에서 **끄지 않음** 시험 통과, `power_off` 확인 → 끄기 없이 복구, `link and pool` 둘 다 실패 → 펜싱 요청, 관찰 모드는 기록만
- [ ] 이 Mac(fmt·clippy·Rust·웹·e2e)·svc01 일반 시험·GitHub 탐침, main CI, 첫 화면 묶음 예산(편집기·하드웨어 탭은 늦게 받는 조각)
- [ ] 실험실: svc01·svc02에서 PSU2 빼기 → 화면·webhook 경보(`matched`) → 되돌리기 → 해제, HA 관찰 검사의 "했을 일" 기록, 가짜 Redfish 1시간 요청 수 기록

## 알고 받아들인 제한
- 잎 타이머는 메모리 — 노드 재시작·리더 교체 뒤 `for`를 처음부터 다시 잰다(늦게 울릴 뿐 두 번 울리지 않음).
- 지금 평가는 지속 시간을 따지지 않는다(저장된 규칙이면 노드 타이머로 "참인 채 N분"만 덧붙임).
- 다중 조건 HA 검사는 노드별 덮기(`nodes`)가 없다 — 인터페이스 이름이 다르면 검사를 나눈다.
- 실험실(UTM, TCG)에는 실제 센서·BMC가 없다 — 실제 BMC 모양은 DMTF 공개 목업 JSON으로만 확인(실제 서버가 생기면 한 번 더).
- 트리·하드웨어 규칙을 만든 뒤 노드를 앞 판으로 내려 깔면 그 노드가 규칙을 풀지 못한다(되돌리기 전 지우기 안내 — 계획 79·81과 같음).

## 실행 후 기록

- **단계**(2026-12-01): 82-1 조건 트리 타입·3값 평가·식 언어 → 82-2 경보 엔진 트리·`POST /alert-rules/-preview`·CLI `--when`·Terraform →
  82-3 웹 규칙 빌더 → 82-4 노드 하드웨어 수집(hwmon·EDAC·SMART·mdraid·in-band IPMI) → 82-5 BMC 감시(Redfish·IPMI LAN, `NodeHardware`,
  `/hardware-settings`) → 82-6 하드웨어 경보·화면 → 82-7 HA 다중 조건 검사(`when`·역할 `node`·관찰 모드·펜싱 안전 규칙) → 82-8 문서.
- **리뷰 1**: BMC 전원 요약은 켜짐이 없을 때만 꺼짐(엇갈리면 모름), grace 뒤 새 읽기·세대 번호, 새 리더는 기록을 읽기 전 Held, 10분 간격은 모든
  위험 대응 기록, 관찰 모드는 `still_failing` 아님, 얼린·유지보수 노드 뺌, 선언형 비밀은 같은 대상일 때만 되살림(`secret_target_changed` —
  realm·remote·알림 대상·acme_dns도), 값만 바뀐 경보는 다시 쓰지 않음, 요약 이유에 잰 값 없음, Redfish 롤업 성공은 닿음, sysfs 읽기 겹침 막기,
  리스가 오래되면 BMC 읽기 멈춤·SIGTERM 먼저, 지금 평가 덧말 `{code,message}`. 웹: 잎 하나일 때 칸, BMC 비밀번호 안내, 옛 답 버리기 등.
- **리뷰 2**: (중요) 늦게 끝난 옛 "꺼짐" 읽기가 세대 1로 다시 통과하던 것 → 하나뿐인 증가 세대, 읽기 **시작** 시각으로 새것 판정. BMC 읽기
  하나로 복구하던 것 → 노드 리스가 그 노드의 `fence_after`를 넘고 응답한 모든 방법이 꺼짐·오류 없음일 때만(끄기 명령을 보내는 길은 BMC가
  잘못 설정되면 다른 서버를 끄므로 고르지 않음). 같은 대상 키 발견 합치기·Redfish 본 이벤트는 넣은 차례로 2000개, 빈 PSU 슬롯은 부품 아님,
  BMC를 정하면 in-band IPMI 작업 취소, 선언형 비교는 처리기와 같은 정규화(CRLF·앞뒤 공백), 백업 저장소 S3 키도 대상이 같을 때만, `power_off`와
  노드 잎이 같은 가지면 400. 웹: 트리가 바뀌면 지금 평가 목록을 흐리게·고른 것은 대상 키로, 큰 시험 시한 15초 등.
- **검증**: 이 Mac(fmt·clippy·Rust 전체·웹 2983·web-it 9), svc01 일반 시험 13단계 모두 통과, GitHub 탐침 23작업 중 web-it만 실패 —
  main의 맵 서랍 변경에서 온 것(서랍 뒤 맵 보기와 겹친 찾기, 막 연 VM 서랍의 Esc가 큰 맵 서랍까지 닫던 Radix 층 갱신 틈 — main
  `e7e701b4`에서 고침).
- **합침·배포**: main(계획 81·83 포함)을 두 번 합침 — 기능 차례 `… CAPACITY_FORECAST, FOLDER_WORKSPACES, RULE_BUILDER,
  HARDWARE_HEALTH`, 기본 규칙 설치 표지는 79·81 표지를 이어받음, `data-format.txt` 합친 지문(번호 1). main `6c6b3615`(ff), svc02 → svc01.
- **실험실**: 두 노드 `rule-builder`·`hardware-health`, 경보 규칙 20개(하드웨어 기본 넷 포함). `GET /nodes/svc01/hardware`는 원천 다섯이
  unavailable(UTM VM이라 센서 없음, smartctl 없음 — 기대대로 overall unknown). `alert rule preview --when 'node.cpu > 1 for 1m and
  node.mem_percent > 5'` → svc01 참·맞은 조건 줄, svc02 거짓, 지속 시간 덧말. `ha-check preview --role node --on-fail fence --grace 30 --when
  'power_off or link(enp0s1)'` → 두 노드 거짓·nothing, power_off "리스가 살아 있음", 덧말 둘. 연속 미리 보기는 5초 제한(429)대로.
- **남은 것**: 실제 BMC(iDRAC·iLO)와 센서 있는 서버로 확인, 관찰 모드에서 켜기까지 실제 장애로 확인.
