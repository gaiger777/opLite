# node-power-settings

> 기준 main `6f633c4b` (2026-12-24) · 도메인 placement · 계보 계획 93, 123 · 안내서 `docs/guide/energy.md#dpm-모드와-설정`

## Purpose

노드 전원 관리 설정은 대기에 넣은 노드를 무엇으로 다시 켤지(Wake-on-LAN·BMC·PDU 콘센트·명령) 노드마다 적어 두는 것이다. 클러스터 관리자는 API·CLI·선언
문서·웹 대화상자로 깨우기 방법의 차례, DPM에 넣을지, 대기 중 전력을 두고, 설정을 읽으면 노드의 지금 단계도 함께 보인다. 이 설정으로 노드를 재우고 깨우는
것은 `node-standby`가, 끄고 깨울 노드를 고르는 것은 `dpm`이 다룬다.

## Requirements

### Requirement: 전원 관리 설정은 노드마다 한 벌이고 통째로 바꾼다

API는 노드의 전원 관리 설정(종류 `node-power`)을 노드마다 하나만 두고, `PUT /nodes/{key}/power-settings`로 통째로 바꾸며,
`GET /nodes/{key}/power-settings`로 설정과 지금 단계를 함께 돌려줘야 한다(SHALL).

#### Scenario: 처음 둔다

- **GIVEN** 노드 `node2`에 전원 관리 설정이 없다
- **WHEN** `{"wake": [{"kind": "wol", "mac": "52:54:00:00:00:02"}], "standby_w": 6.5}`를 `PUT`한다
- **THEN** 200이고 답은 `node`가 `node2`, `spec.wake[0].kind`가 `wol`, `status.phase`가 `active`이며 `revision`이 있다

#### Scenario: 둔 적이 없다

- **WHEN** 설정이 없는 노드를 `GET`한다
- **THEN** 404 `not_found`다

#### Scenario: 그 사이 바뀌었다

- **GIVEN** 저장된 설정의 `revision`이 읽은 뒤 올라갔다
- **WHEN** 읽은 때의 값을 `If-Match`로 넣어 다른 내용을 `PUT`한다
- **THEN** 412이고 설정은 그대로다

#### Scenario: 선언 문서로 둔다

- **WHEN** `kind`가 `NodePower`이고 이름이 `node2`인 문서를 적용한다
- **THEN** `node2`의 전원 관리 설정이 된다
- **AND** 이름이 없는 노드인 문서는 미리 보기의 `summary.blocked`에 센다

#### Scenario: 주지 않은 칸

- **WHEN** `dpm`과 `standby_w`를 빼고 `wake`만 `PUT`한다
- **THEN** 200이고 `dpm`은 `auto`로 보며, 아낀 전력량은 대기 전력을 0 W로 두고 센다

### Requirement: 설정의 형식을 저장하기 전에 본다

API는 깨우기 방법이 1~3개가 아니거나, 방법의 칸이 형식에 맞지 않거나, 같은 방법이 두 번 있거나, `standby_w`가 0~200 밖이면
400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 방법의 수

- **WHEN** `wake`를 빈 배열이나 방법 넷으로 보낸다
- **THEN** 400이고 까닭은 `wake: give 1-3 methods`다

#### Scenario: 방법마다의 칸

- **WHEN** `wol`의 `mac`이 16진수 여섯 쌍이 아니거나 모두 0·모두 FF·멀티캐스트이거나, `iface`가 16자 이상이거나 공백·`/`를 담거나, `command`의
  `on`·`status`가 공백뿐이거나 1024바이트를 넘거나 줄바꿈을 담는다
- **THEN** 400이고 까닭은 `wake method 1:`처럼 1부터 센 방법 번호로 시작한다

#### Scenario: 같은 방법

- **WHEN** `bmc`를 둘 두거나, `02:00:00:00:00:01`과 `02-00-00-00-00-01`을 두 `wol`의 `mac`으로 둔다
- **THEN** 400이고 까닭은 `wake method 2 repeats method 1`이다

#### Scenario: 대기 전력

- **WHEN** `standby_w`를 201이나 -1로 보낸다
- **THEN** 400이고 까닭은 `standby_w must be between 0 and 200`이다

### Requirement: 쓸 수 없는 깨우기 방법은 받지 않는다

API는 위트니스 노드의 설정과, BMC가 없는 노드의 `bmc` 방법과, 콘센트나 그 PDU의 제어 자격 증명이 없는 노드의 `pdu` 방법을 400으로 거절해야
한다(SHALL).

#### Scenario: 위트니스

- **WHEN** 위트니스 노드에 설정을 `PUT`한다
- **THEN** 400이고 까닭은 그 노드가 VM을 돌리지 않아 대기에 넣지 않는다는 것이다

#### Scenario: BMC가 없다

- **GIVEN** 노드에 강제 차단의 Redfish·IPMI 방법도 하드웨어 감시의 BMC도 없다
- **WHEN** `{"wake": [{"kind": "bmc"}]}`를 `PUT`한다
- **THEN** 400이고 까닭에 `has no BMC`가 있다

#### Scenario: PDU 콘센트

- **GIVEN** 노드에 매핑한 콘센트의 PDU에 제어 자격 증명이 없다
- **WHEN** `{"wake": [{"kind": "pdu"}]}`를 `PUT`한다
- **THEN** 400이고, 제어 자격 증명을 둔 뒤에는 200이다
- **AND** `pdu-power`를 알리지 않은 노드가 있으면 409 `cluster_upgrading`이다

### Requirement: 끄거나 깨우는 중인 노드의 설정은 지우지 않는다

API는 단계가 `evacuating`·`powering_off`·`standby`·`waking`인 노드의 `DELETE /nodes/{key}/power-settings`를 409 `node_power_busy`로 거절해야
한다(SHALL).

#### Scenario: 켜진 노드

- **GIVEN** 단계가 `active`다
- **WHEN** 관리자가 설정을 지운다
- **THEN** 204이고 이어진 `GET`은 404다

#### Scenario: 대기 노드

- **GIVEN** 단계가 `standby`다
- **WHEN** 설정을 지운다
- **THEN** 409 `node_power_busy`이고 까닭은 먼저 깨우라는 것이다

#### Scenario: 노드를 클러스터에서 뺀다

- **WHEN** 꺼진 대기 노드를 `DELETE /nodes/{key}`로 뺀다
- **THEN** 그 노드의 전원 관리 설정도 함께 지워진다

#### Scenario: 바꾸기는 단계를 보지 않는다

- **GIVEN** 단계가 `waking`이고 첫 방법으로 깨우는 중이다
- **WHEN** `wake`를 다른 방법 둘로 바꿔 `PUT`한다
- **THEN** 200이다
- **AND** 다음 시도는 새 `wake`의 둘째 방법을 쓴다

### Requirement: 전원 관리 설정은 루트의 `cluster.read`로 보고 `cluster.admin`으로 바꾼다

API는 `GET /nodes/{key}/power-settings`에 루트의 `cluster.read`를, `PUT`과 `DELETE`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 역할마다

- **WHEN** 역할 `viewer`인 사용자가 설정을 보고, 역할 `operator`인 사용자가 설정을 바꾸거나 지운다
- **THEN** 보기는 200이고 바꾸기와 지우기는 403 `forbidden`이다

### Requirement: 모든 노드가 `dpm`을 알릴 때만 설정을 바꾼다

API는 `dpm`을 알리지 않은 노드가 하나라도 있으면 전원 관리 설정의 바꾸기와 지우기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 기능을 하나도 알리지 않은 노드 `old`가 있다
- **WHEN** `node2`의 설정을 `PUT`한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 보기

- **WHEN** 같은 상태에서 이미 둔 설정을 `GET`한다
- **THEN** 기능을 보지 않고 200이다

### Requirement: 깨우기 방법을 바꾸면 깨어난 기록을 지운다

API는 `PUT /nodes/{key}/power-settings`가 `wake`를 바꾸면 그 노드의 깨어난 기록 `wake_verified`를 지워야 한다(SHALL).

#### Scenario: 방법을 바꿨다

- **WHEN** 기록이 있는 노드의 `wake`에 `wol`을 더해 `PUT`한다
- **THEN** 200이고 `wake_verified`가 없다
- **AND** `dpm`이나 `standby_w`만 바꾸면 그대로다

### Requirement: CLI는 읽은 설정을 그대로 되돌려 쓸 수 있다

CLI는 `node power-settings get`으로 설정과 단계를 보이고, `node power-settings set -f`로 파일의 설정을 통째로 두되 파일이 `get --json`의
출력이면 그 `spec`을 보내고 `revision`을 `If-Match`로 넣어야 한다(SHALL).

#### Scenario: 설정을 본다

- **GIVEN** `svc02`가 `standby`이고 방법이 `eno1`의 `wol`과 `bmc`, `standby_w`가 6.5이며 `wol`로 95초에 깨어난 기록이 있다
- **WHEN** `orbivisorctl node power-settings get svc02`를 실행한다
- **THEN** `node svc02: standby`, `wake: wol 52:54:00:00:00:02 (eno1), bmc`, `dpm: auto`, `standby: 6.5 W`, `wake verified: wol in 95 s`를 줄마다
  보인다
- **AND** 깨어난 기록이 없으면 `wake verified: no (run node power-test)`를, `last_error`가 있으면 `last error:` 줄을 보인다

#### Scenario: 읽은 출력을 다시 둔다

- **WHEN** `revision`이 4인 `get --json`의 출력을 파일로 `set`한다
- **THEN** 본문은 `spec`뿐이고 `If-Match`는 4다
- **AND** `-f -`이면 표준 입력을 읽고, `revision`이 없는 파일이면 `If-Match`를 보내지 않는다

#### Scenario: 설정을 지운다

- **WHEN** `orbivisorctl node power-settings delete svc02`를 실행한다
- **THEN** `node svc02: power settings removed`를 보인다

### Requirement: 웹은 확인한 설정만 읽은 판 위에 저장한다

웹의 전원 관리 대화상자는 방법이 하나 이상이고 MAC·명령·대기 전력이 맞으며 같은 방법이 없을 때만 설정을 통째로 보내고, 읽은 설정이 있으면 그
`revision`을 `If-Match`로 넣어야 한다(SHALL).

#### Scenario: 대화상자를 연다

- **WHEN** 노드 상세의 하드웨어 탭을 연다
- **THEN** 전원 관리 단추는 루트의 `cluster.admin`이 있고 모든 노드가 `dpm`을 알릴 때만 있다

#### Scenario: 틀린 입력

- **WHEN** 방법을 모두 빼거나, MAC이 틀리거나, 명령의 칸이 비었거나, BMC 방법이 둘이거나, 대기 전력이 201인 채 저장한다
- **THEN** 요청을 보내지 않고 그 칸에 까닭을 보인다

#### Scenario: 포트를 고른다

- **GIVEN** 노드가 WoL 포트 `eno1`(`3c:ec:ef:12:34:56`)을 알렸다
- **WHEN** Wake-on-LAN 방법에서 포트 `eno1`을 고른다
- **THEN** MAC 칸이 `3c:ec:ef:12:34:56`으로 채워진다
- **AND** WoL을 지원하지 않는 포트에는 그렇다는 표시가 붙는다

#### Scenario: 클러스터 관리자가 아니다

- **WHEN** 루트의 `cluster.admin`이 없는 사용자가 방법을 더한다
- **THEN** 고를 수 있는 종류는 Wake-on-LAN과 BMC 켜기뿐이다

#### Scenario: 설정을 지운다

- **WHEN** 단계가 `active`가 아닌 노드의 대화상자를 연다
- **THEN** 지우기 단추가 잠겨 있다
- **AND** `active`이면 읽은 `revision`을 `If-Match`로 넣어 `DELETE`를 보낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 전원 관리 설정은 노드마다 한 벌이고 통째로 바꾼다 | `crates/orbivisor-api/src/node_power.rs::put_power_settings`, `crates/orbivisor-api/src/node_power.rs::get_power_settings`, `crates/orbivisor-api/src/declarative/kinds/node_power.rs::NodePowerAdapter` | `crates/orbivisor-api/tests/node_power.rs::power_settings_are_kept_per_node_for_admins`, `crates/orbivisor-api/tests/node_power.rs::power_settings_apply_declaratively` | 시험 |
| 설정의 형식을 저장하기 전에 본다 | `crates/orbivisor-types/src/dpm.rs::validate`, `crates/orbivisor-types/src/dpm.rs::parse_mac`, `crates/orbivisor-types/src/dpm.rs::same_method` | `crates/orbivisor-types/src/dpm/tests.rs::node_power_spec_round_trips_and_validates` | 시험 |
| 쓸 수 없는 깨우기 방법은 받지 않는다 | `crates/orbivisor-api/src/node_power.rs::put_power_settings`, `crates/orbivisor-api/src/node_power.rs::bmc_method`, `crates/orbivisor-api/src/pdu/mod.rs::can_switch` | `crates/orbivisor-api/tests/node_power.rs::power_settings_are_kept_per_node_for_admins`, `crates/orbivisor-api/tests/pdu.rs::pdu_wake_checks_the_interlock_and_cycles_the_outlets` | 시험 |
| 끄거나 깨우는 중인 노드의 설정은 지우지 않는다 | `crates/orbivisor-api/src/node_power.rs::delete_power_settings`, `crates/orbivisor-api/src/node_power.rs::delete_with_node`, `crates/orbivisor-api/src/cluster.rs::delete_node` | — | 코드 |
| 전원 관리 설정은 루트의 `cluster.read`로 보고 `cluster.admin`으로 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-api/src/node_power.rs::get_power_settings`, `crates/orbivisor-api/src/node_power.rs::put_power_settings` | `crates/orbivisor-api/tests/node_power.rs::power_settings_are_kept_per_node_for_admins` | 시험 |
| 모든 노드가 `dpm`을 알릴 때만 설정을 바꾼다 | `crates/orbivisor-api/src/node_power.rs::put_power_settings`, `crates/orbivisor-api/src/node_power.rs::delete_power_settings`, `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/node_power.rs::old_nodes_block_power_settings` | 시험 |
| 깨우기 방법을 바꾸면 깨어난 기록을 지운다 | `crates/orbivisor-api/src/node_power.rs::put_power_settings`, `crates/orbivisor-api/src/node_power.rs::clear_verified` | `crates/orbivisor-api/tests/node_power.rs::a_node_goes_to_standby_and_wakes_by_bmc` | 시험 |
| CLI는 읽은 설정을 그대로 되돌려 쓸 수 있다 | `crates/orbivisorctl/src/power.rs::power_settings` | `crates/orbivisorctl/src/power.rs::settings_show_the_methods_and_set_sends_the_spec` | 시험 |
| 웹은 확인한 설정만 읽은 판 위에 저장한다 | `web/src/nodes/NodePowerDialog.tsx::powerErrors`, `web/src/nodes/NodePowerDialog.tsx::NodePowerDialog`, `web/src/nodes/NodePowerDialog.tsx::TestArea`, `web/src/hardware/HardwareTab.tsx` | — | 코드 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-07-energy-design.md` §8·§10·§11·§15와 계획 93이 전원 관리 설정·단계·대기와 깨우기·깨우기 시험을 만들었다.
  - 계획 123이 깨우기 방법 `pdu`와 기능 `pdu-power`를 더했다.
- **문서와 코드의 차이**:
  - `docs/guide/glossary.md` 깨우기·깨우기 방법, `docs/guide/energy.md` 첫머리, CLI `node power-settings`의 도움말, `PUT`의 API 설명 — 방법은
    Wake-on-LAN·BMC·명령 — `pdu`도 받는다.
  - `docs/guide/energy.md` DPM: 모드와 설정이 `bmc` 방법으로 쓸 BMC의 차례를 거꾸로 적은 것은 대장 D-396(`node-standby`)이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 전원 관리 설정은 노드마다 한 벌이고 통째로 바꾼다: "그 사이 바뀌었다", "주지 않은 칸".
  - 설정의 형식을 저장하기 전에 본다: 멀티캐스트·모두 0·모두 FF인 `mac`, `/`를 담은 `iface`. HTTP 400은 빈 `wake`만 단언한다.
  - 쓸 수 없는 깨우기 방법은 받지 않는다: `pdu-power`의 409.
  - 모든 노드가 `dpm`을 알릴 때만 설정을 바꾼다: 지우기의 409와 "보기".
  - 깨우기 방법을 바꾸면 깨어난 기록을 지운다: `dpm`·`standby_w`만 바꾼 때.
  - CLI는 읽은 설정을…: 표준 입력, `revision`이 없는 파일, `last error:` 줄, "설정을 지운다".
  - 근거가 `코드`인 웹 요구사항에도 일부를 보는 시험이 있다. `web/src/nodes/NodePowerDialog.test.tsx`는 MAC 채우기, 저장한 본문, 고를 수 있는 종류를 보지만,
    지우기 단추가 잠기는 것과 틀린 입력을 막는 것은 보지 않는다.
- **다루지 않는 것**:
  - 답의 `status`에 담긴 단계의 뜻과 바뀌는 차례, 대기·깨우기·깨우기 시험, 방법마다 실제로 켜는 동작과 다음 방법으로 넘어가는 때, `bmc`가 쓸 BMC를 고르는
    차례, `wake_verified`를 적는 것(지우는 것은 이 스펙), 꺼진 노드도 세는 기능 `dpm`의 셈, 대화상자의 깨우기 시험, 실기 확인 여부 — `node-standby`
  - `dpm` 칸(`auto`·`exclude`)을 읽어 끄고 깨울 노드를 고르는 것, 기능 `dpm` — `dpm`
  - `standby_w`를 쓰는 셈: 아낀 전력량 — `node-standby`, 대기 시간의 전력량 — `energy`, 콘센트를 끄기 전 잠금 확인의 문턱 — `pdu`
  - 강제 차단의 Redfish·IPMI 방법 — `node-fencing`, 하드웨어 감시의 BMC 설정 — `hardware-health`, 콘센트 매핑과 제어 자격 증명, 기능 `pdu-power` — `pdu`
  - 노드를 클러스터에서 빼는 것 — `cluster-membership`
  - 선언 적용의 공통 규칙 — `declarative-apply`, 설정의 이력과 되돌리기 — `config-history`, 종류 `node-power`의 구독 — `watch-stream`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: `command` 방법의 `on`·`status` 글이 루트의 `cluster.read`(역할 `viewer`도)에게 그대로 보인다. 지금 동작 — `GET /nodes/{key}/power-settings`,
    `GET /watch`의 `node-power` 사건, 설정 이력, `GET /manifests`의 `NodePower` 문서가 같은 권한으로 글을 가리지 않고 낸다. `GET /dpm`과 CLI `get`의 글
    출력은 방법의 종류만, 기록 Task의 오류는 종료 상태만 보인다. BMC의 비밀번호는 이 설정에 들지 않아 이 길로 나가지 않는다. 의심하는 까닭 — 명령은 관리자가
    쓰는 1024바이트까지의 셸 글이고 비밀을 따로 두는 칸이 없어 `--password <비밀번호>` 같은 인자가 섞일 수 있는데, 안내서는 넣지 말라고 하지 않는다. 같은
    꼴의 강제 차단 명령은 `cluster.admin`만 읽고 구독할 수 없으며, 웹은 관리자가 아니면 이 글을 그리지 않는다. 구독 목록의 주석은 이 종류에 비밀이 없다고
    한다. 앵커 — `crates/orbivisor-api/src/node_power.rs::get_power_settings`, `crates/orbivisor-api/src/watch.rs::redact`,
    `crates/orbivisor-types/src/history.rs::secret_paths`, `crates/orbivisor-types/src/manifest.rs::secret_fields`.
  - 결함 의심(낮음): 깨우기에 실패한 노드의 설정을 지우면 유지보수를 풀 주인이 없어진다. 지금 동작 — `wake_failed`에서 지우기가 204이고
    `maintenance_by_power`도 함께 사라져, 노드가 돌아와도 유지보수에 남는다. 의심하는 까닭 — API 설명은 깨울 방법을 잃지 않게 막는다고 하고 웹은 `active`일
    때만 지우기를 연다. 앵커 — `crates/orbivisor-api/src/node_power.rs::delete_power_settings`.
  - 의문: 저장된 것과 같은 설정을 `PUT`하면 낡은 `If-Match`여도 200이고, 설정이 없는 노드에는 `If-Match`를 보지 않고 만든다. 앵커 —
    `crates/orbivisor-api/src/node_power.rs::put_power_settings`.
  - 의문: 웹은 `command` 방법을 하나만 받는다. API는 `on`이 다른 명령 둘을 받으므로, 그렇게 둔 설정은 웹에서 고쳐 저장할 수 없다. 앵커 —
    `web/src/nodes/NodePowerDialog.tsx::powerErrors`.
  - 호스트 폴더의 `node.power`만 받은 사용자가 `GET /nodes/{key}/power-settings`로 단계를 읽지 못하는 것은 대장 Q-477(`node-standby`)이다.
