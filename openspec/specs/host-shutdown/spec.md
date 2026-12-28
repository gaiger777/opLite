# host-shutdown

> 기준 main `834cb920` (2026-12-28) · 도메인 placement · 계보 계획 50, 177 (함께 읽음 101) · 안내서 `docs/guide/ha.md#배치-규칙과-ha-정책`

## Purpose

호스트가 재부팅되거나 꺼질 때 클러스터 설정 `shutdown_policy`가 그 노드의 HA VM을 묶어 둘지, 다른 노드에서 켤지, 미리 옮길지 정한다. 돌아오지
않는 얼린 노드는 얼림을 풀어 그 HA VM을 다른 노드에서 켜게 한다. 정책은 클러스터 관리자가 정하고, 얼림 풀기는 호스트 폴더로 `node.maintain`을
위임받은 운영자도 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 종료 정책은 네 값이고 기본은 적지 않는다

API는 클러스터 설정 `shutdown_policy`로 `conditional`·`freeze`·`failover`·`migrate`만 받고, 기본인 `conditional`은 설정에서 칸을 빼며, 기능
`ha-placement`를 알리지 않은 노드가 있으면 바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 정책을 바꾸고 되돌린다

- **WHEN** `PATCH /settings`로 `migrate`를 쓰고, 이어서 `conditional`을 쓴다
- **THEN** 처음 답의 `spec.shutdown_policy`는 `migrate`이고, 둘째 답에는 그 칸이 없다

#### Scenario: 모르는 값

- **WHEN** `Freeze`, `ignore`, `1`을 쓴다
- **THEN** 모두 400 `invalid_request`다

#### Scenario: 정책을 모르는 노드가 있다

- **GIVEN** 위트니스 하나가 `ha-placement`를 알리지 않았다
- **WHEN** `freeze`를 쓴다
- **THEN** 409 `cluster_upgrading`이고 저장된 설정은 바뀌지 않는다

### Requirement: 호스트가 꺼지는 중일 때만 종료 정책대로 한다

위트니스가 아닌 노드는 종료 신호를 받으면 systemd의 작업 목록으로 재부팅인지 전원 끄기인지 가려, 호스트가 꺼지는 중일 때만 정책이 정한 동작을 `status.shutdown`에
남기고 따라야 한다(SHALL).

#### Scenario: 기본 정책

- **GIVEN** `shutdown_policy`가 `conditional`이다
- **WHEN** `reboot.target`·`kexec.target`·`soft-reboot.target` 가운데 하나의 시작 작업이 있을 때 종료 신호를 받는다
- **THEN** `status.shutdown.action`은 `freeze`다
- **AND** 그것이 없고 `poweroff.target`·`halt.target`·`shutdown.target` 가운데 하나의 시작 작업이 있으면 `failover`다

#### Scenario: 종료 종류를 가리지 않는 정책

- **WHEN** 정책이 `freeze`·`failover`·`migrate`일 때 호스트를 재부팅하거나 끈다
- **THEN** `status.shutdown.action`은 두 경우 모두 정책과 같은 값이다

#### Scenario: 데몬만 멈춘다

- **WHEN** `systemctl stop orbivisord`나 업그레이드로 다시 시작해 그런 작업이 없거나, 작업 목록을 5초 안에 읽지 못한다
- **THEN** 표시를 남기지 않고 HA VM을 포함해 도는 VM을 그대로 둔다

#### Scenario: 위트니스

- **WHEN** 위트니스 호스트를 재부팅하거나 끈다
- **THEN** 정책과 상관없이 `status.shutdown`을 남기지 않는다

### Requirement: 꺼지는 호스트의 HA VM은 ACPI로 끄고 남으면 강제로 끈다

노드는 종료 정책을 따를 때 reconciler를 멈춘 뒤 그 노드에서 도는 HA VM 중 `ha.state`가 `ignored`가 아니고 이중화가 실행을 결정하지 않는 VM에 게스트 에이전트 설정과 상관없이
ACPI 종료를 보내고, `[reconciler] acpi_timeout_secs`(기본 60초) 안에 꺼지지 않은 VM을 강제로 꺼야 한다(SHALL).

#### Scenario: 이중화한 HA VM을 넘기는 중이다

- **GIVEN** 꺼지는 노드가 보호된 HA VM의 주다
- **WHEN** 데몬이 호스트 종료 정책에 따라 HA VM을 정지한다
- **THEN** 다른 VM의 ACPI 종료에 앞서 이중화한 VM의 출력을 차단하고 보조에 인계를 시도한다
- **AND** 10초 안에 인계되지 않아도 `protected`이거나 `overlay`가 남아 있으면 일괄 종료 대상에서 뺀다

#### Scenario: HA VM과 HA가 아닌 VM이 함께 돈다

- **GIVEN** `shutdown_policy`가 `failover`이고 노드에서 HA VM `db`와 HA가 아닌 VM `plain`이 돈다
- **WHEN** 호스트를 끈다
- **THEN** orbivisord가 끝났을 때 `db`의 QEMU는 꺼져 있고 `plain`의 QEMU는 그대로 돈다

#### Scenario: 원하는 상태

- **WHEN** 정책대로 HA VM을 껐다
- **THEN** VM의 `spec.power`는 `running`으로 남는다

#### Scenario: 게스트가 ACPI에 답하지 않는다

- **GIVEN** `acpi_timeout_secs`가 60이다
- **WHEN** 60초가 지나도 HA VM이 꺼지지 않는다
- **THEN** 노드는 그 VM을 강제로 끈다

#### Scenario: 표시를 쓰지 못했다

- **GIVEN** 과반수가 없어 종료 표시를 쓰지 못한다
- **WHEN** 호스트를 끈다
- **THEN** 표시 없이 HA VM을 끄므로 리더는 평소처럼 다른 노드에서 복구한다
- **AND** 정책이 `migrate`여도 비우기를 시작하지 않고 일괄 종료 대상인 HA VM을 끈다

### Requirement: 얼린 노드의 HA VM은 다른 노드로 옮기지 않는다

리더는 `status.shutdown.action`이 `freeze`이고 오프라인인(얼린) 노드의 HA VM을 복구하지 않고, 그 노드가 돌아와 다시 켤 때까지 배정을 그대로 두어야
한다(SHALL).

#### Scenario: 재부팅

- **GIVEN** 기본 정책이고 `node-a`에서 HA VM `db`가 돈다
- **WHEN** `node-a`를 재부팅하고 `recover_after_secs`가 지난다
- **THEN** `db`의 `spec.node`는 `node-a`로 남고 `vm-ha-recover` Task를 만들지 않는다
- **AND** `node-a`가 돌아오면 `node-a`에서 다시 켜진다

#### Scenario: failover 표시

- **GIVEN** 오프라인 노드의 `status.shutdown.action`이 `failover`다
- **WHEN** `recover_after_secs`가 지난다
- **THEN** 리더는 그 노드의 HA VM을 다른 노드에서 켠다

### Requirement: `migrate`는 노드를 비운 뒤에 멈춘다

노드는 종료 정책이 `migrate`이면 자기 노드의 비우기를 Ceph에 묻지 않고 시작해 그 Task가 끝나거나 600초가 될 때까지 기다린 뒤 이중화가 실행을 결정하지 않는 나머지 HA VM을 꺼야 한다(SHALL).

#### Scenario: 전원을 끈다

- **GIVEN** 유지보수가 아닌 `node-a`에서 HA VM `db`가 돌고 `node-b`가 받을 수 있다
- **WHEN** `node-a`를 끈다
- **THEN** `node-drain`과 `vm-migrate`로 `db`가 `node-b`로 가서 돌고 `vm-ha-recover`는 생기지 않는다
- **AND** `node-a`의 `status.shutdown`은 `action`이 `migrate`, `maintenance`가 `true`이고 `spec.maintenance`는 `true`다

#### Scenario: 시간이 모자라다

- **WHEN** 비우기가 600초 안에 끝나지 않는다
- **THEN** 노드는 기다리기를 그치고 일괄 종료 대상인 나머지 HA VM을 꺼 리더가 다른 노드에서 켜게 한다

#### Scenario: 비우기를 시작할 수 없다

- **GIVEN** 기능 `node-drain`을 알리지 않은 노드가 있다
- **WHEN** 호스트를 끈다
- **THEN** 경고를 남기고 곧바로 HA VM을 끈다

#### Scenario: HA가 아닌 VM

- **GIVEN** 노드에서 HA VM `db`와 HA가 아닌 공유 풀 VM `plain`이 돈다
- **WHEN** 호스트를 끈다
- **THEN** 비우기가 `plain`도 다른 노드로 옮긴다(다른 정책은 HA가 아닌 VM에 아무것도 하지 않는다)

#### Scenario: Ceph 데몬이 있는 노드

- **GIVEN** 노드에 Ceph OSD가 있고 Ceph가 지금 멈추면 안 된다고 답할 상태다
- **WHEN** 호스트를 끈다
- **THEN** `ceph_not_ok_to_stop`으로 멈추지 않고 비우기를 시작한다

#### Scenario: 이미 유지보수 중인 노드

- **GIVEN** 관리자가 노드를 유지보수로 두었고 도는 비우기는 없다
- **WHEN** 호스트를 끈다
- **THEN** 표시의 `maintenance`는 `false`이고, 노드가 돌아와도 유지보수가 남는다

### Requirement: 돌아온 노드는 표시와 정책이 켠 유지보수를 지운다

노드는 시작해 클러스터에 다시 등록할 때 `status.shutdown`을 지우고, 그 표시의 `maintenance`가 `true`일 때만 `spec.maintenance`를 꺼야 한다(SHALL).

#### Scenario: 정책이 켠 유지보수

- **GIVEN** `status.shutdown.maintenance`가 `true`이고 노드가 유지보수 중이다
- **WHEN** 노드가 다시 등록한다
- **THEN** 표시가 없어지고 `spec.maintenance`는 `false`, `status.online`은 `true`다

#### Scenario: 관리자가 켠 유지보수

- **GIVEN** `status.shutdown.maintenance`가 `false`이고 노드가 유지보수 중이다
- **WHEN** 노드가 다시 등록한다
- **THEN** 표시만 없어지고 유지보수는 남는다

#### Scenario: 꺼진 동안 관리자가 다시 켠 유지보수

- **GIVEN** 표시의 `maintenance`가 `true`인 노드가 꺼진 동안 관리자가 유지보수를 끝냈다가 다시 켰다
- **WHEN** 노드가 다시 등록한다
- **THEN** 유지보수가 꺼진다(계속 두려면 노드가 돌아온 뒤 다시 켠다)

### Requirement: 얼림 풀기는 오프라인 노드의 종료 표시를 지운다

API는 `POST /nodes/{key}/unfreeze`를 받으면 오프라인 노드의 `status.shutdown`을 지워 200으로 답하고, 온라인 노드면 409 `node_online`으로 거절해야
한다(SHALL).

#### Scenario: 돌아오지 않는 얼린 노드

- **GIVEN** 얼린 오프라인 노드 `frozen`에 HA VM이 배정돼 있다
- **WHEN** 관리자가 얼림 풀기를 부른다
- **THEN** 200이고 답에 `status.shutdown`이 없으며, 리더가 그 HA VM을 다른 노드로 옮긴다

#### Scenario: 온라인 노드

- **WHEN** 온라인 노드 `spare`에 부른다
- **THEN** 409 `node_online`이다

#### Scenario: 표시가 없다

- **WHEN** 이미 푼 노드에 다시 부른다
- **THEN** 200이고 노드의 `revision`은 그대로다

#### Scenario: 노드가 계속 바뀐다

- **WHEN** 다른 쓰기와 revision이 열 번 거듭 어긋난다
- **THEN** 409 `busy`다

#### Scenario: 웹

- **WHEN** 노드 화면에서 `freeze` 표시가 있는 오프라인 노드와, 표시가 남았지만 온라인인 노드를 본다
- **THEN** 앞의 노드에만 "얼림" 배지와 (그 노드의 `node.maintain`이 있으면) "얼림 풀기" 메뉴가 있고, 메뉴는 확인을 받은 뒤 요청을 보낸다

#### Scenario: CLI

- **WHEN** `orbivisorctl node unfreeze n1`을 실행한다
- **THEN** 같은 API를 부르고 `node n1: shutdown mark cleared; HA moves its VMs to other nodes`를 출력한다

### Requirement: 호스트가 꺼질 때 VM은 orbivisord보다 늦게 멈춘다

노드는 systemd가 있는 호스트에서 QEMU를 `Before=orbivisord.service`인 스코프로 띄워, 호스트가 꺼질 때 orbivisord가 종료 정책을 마칠 때까지(유닛의
`TimeoutStopSec`은 15분) VM이 살아 있게 해야 한다(SHALL).

#### Scenario: VM 스코프의 순서

- **WHEN** 노드가 VM을 켠다
- **THEN** 스코프 `opl-vm-<VM id>`의 속성은 `Before=orbivisord.service`와 `After=network-online.target remote-fs.target`이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 종료 정책은 네 값이고 기본은 적지 않는다 | `crates/orbivisor-types/src/settings.rs::ShutdownPolicy` `crates/orbivisor-api/src/settings.rs::SettingsPatch` `crates/orbivisor-types/src/node.rs::HA_PLACEMENT` | `crates/orbivisor-api/tests/settings.rs::shutdown_policy_is_written_unless_default_and_waits_for_the_feature` `crates/orbivisor-types/src/settings.rs::shutdown_policy_is_written_only_when_set` | 시험 |
| 호스트가 꺼지는 중일 때만 종료 정책대로 한다 | `crates/orbivisord/src/shutdown.rs::parse_list_jobs` `crates/orbivisord/src/shutdown.rs::detect` `crates/orbivisord/src/shutdown.rs::action` `crates/orbivisord/src/member.rs::prepare_shutdown` `crates/orbivisor-types/src/node.rs::NodeShutdown` | `crates/orbivisord/src/shutdown.rs::list_jobs_tells_reboot_from_poweroff` `crates/orbivisord/src/shutdown.rs::action_follows_the_policy_only_on_a_host_shutdown` `crates/orbivisord/tests/ha.rs::a_host_reboot_with_the_default_policy_freezes_the_ha_vm_on_its_node` `crates/orbivisord/tests/ha.rs::a_host_poweroff_with_failover_stops_the_ha_vm_and_another_node_runs_it` | 시험 |
| 꺼지는 호스트의 HA VM은 ACPI로 끄고 남으면 강제로 끈다 | `crates/orbivisord/src/member.rs::stop_ha_vms` `crates/orbivisord/src/member.rs::shutdown` `crates/orbivisord/src/member.rs::prepare_shutdown` `crates/orbivisor-types/src/vm.rs::ha_active` `crates/orbivisord/src/config.rs::default_acpi_timeout` `crates/orbivisor-api/src/ft.rs::hand_over` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-api/tests/ft.rs::a_host_shutdown_hands_over` | 시험 |
| 얼린 노드의 HA VM은 다른 노드로 옮기지 않는다 | `crates/orbivisor-types/src/node.rs::frozen` `crates/orbivisor-api/src/ha.rs::tick` `crates/orbivisor-api/src/ha.rs::recover_node` | `crates/orbivisor-api/tests/ha.rs::a_frozen_offline_node_is_not_recovered_until_unfrozen` `crates/orbivisord/tests/ha.rs::a_host_reboot_with_the_default_policy_freezes_the_ha_vm_on_its_node` | 시험 |
| `migrate`는 노드를 비운 뒤에 멈춘다 | `crates/orbivisord/src/member.rs::migrate_away` `crates/orbivisord/src/member.rs::SHUTDOWN_MIGRATE_LIMIT` `crates/orbivisord/src/member.rs::prepare_shutdown` `crates/orbivisor-api/src/drain.rs::start_drain` | `crates/orbivisord/tests/ha.rs::a_host_poweroff_with_migrate_drains_the_node_before_stopping` | 시험 |
| 돌아온 노드는 표시와 정책이 켠 유지보수를 지운다 | `crates/orbivisord/src/bootstrap.rs::end_shutdown_maintenance` `crates/orbivisord/src/bootstrap.rs::record_node` | `crates/orbivisord/src/bootstrap.rs::registration_clears_the_shutdown_mark_and_its_maintenance` | 시험 |
| 얼림 풀기는 오프라인 노드의 종료 표시를 지운다 | `crates/orbivisor-api/src/drain.rs::unfreeze_node` `crates/orbivisorctl/src/cli.rs::node_unfreeze` `web/src/nodes/NodeActions.tsx::isFrozen` | `crates/orbivisor-api/tests/ha.rs::a_frozen_offline_node_is_not_recovered_until_unfrozen` `crates/orbivisorctl/src/cli.rs::node_unfreeze_posts_to_the_node` `web/src/nodes/NodesPage.test.tsx` | 시험 |
| 호스트가 꺼질 때 VM은 orbivisord보다 늦게 멈춘다 | `crates/orbivisor-driver/src/qemu.rs::scope_args` `packaging/deb/orbivisord.service::TimeoutStopSec` | `crates/orbivisor-driver/src/qemu.rs::the_vm_scope_is_ordered_before_opld` | 시험 |

## 확인 메모

- **이번 증분** — `vm-ft`의 호스트 종료 인계와 데몬만 재시작할 때의 박동 유예를 구분한다. 보조가 이어 가는 경우는 시험으로, 인계가 늦어질 때의 일괄 종료 제외는 코드로 확인했다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` 8절·17절과 계획 50이 종료 정책, 종료 표시, 얼림 풀기, systemd 순서를 만들었다.
  - 설계 `docs/superpowers/specs/2026-12-12-node-folders-design.md`(계획 101)가 권한 `node.maintain`과 `POST /nodes/{key}/maintenance`를 더했다.
- **문서와 코드의 차이**:
  - `docs/guide/ha.md` 노드 정상 종료 정책 "돌아오면" — 얼림 풀기는 admin이다 — 그 노드의 `node.maintain`이면 된다.
    `crates/orbivisor-api/src/authz_routes.rs::ROUTES`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 호스트가 꺼지는 중일 때만 종료 정책대로 한다: 작업 목록을 읽지 못한 때, "위트니스". 실제 systemd의 재부팅·전원 끄기는 시험이 흉내 값(`[test] host_shutdown`)으로
    대신한다.
  - (근거가 `코드`인 "꺼지는 호스트의 HA VM은 ACPI로 끄고…"는 `a_host_poweroff_with_failover_stops_the_ha_vm_and_another_node_runs_it`가 orbivisord가 끝난 뒤
    HA VM의 QEMU가 없고 HA가 아닌 VM의 QEMU가 남는 것만 본다.)
  - `migrate`는 노드를 비운 뒤에 멈춘다: "시간이 모자라다", "비우기를 시작할 수 없다", "HA가 아닌 VM", "Ceph 데몬이 있는 노드", "이미 유지보수 중인 노드"의 앞 절반.
  - 돌아온 노드는 표시와 정책이 켠 유지보수를 지운다: "꺼진 동안 관리자가 다시 켠 유지보수"의 차례(같은 값의 조합은 시험이 본다).
  - 얼림 풀기는 오프라인 노드의 종료 표시를 지운다: "노드가 계속 바뀐다".
  - 호스트가 꺼질 때 VM은 orbivisord보다 늦게 멈춘다: 시험은 스코프 인자만 본다. 유닛의 15분은 꾸러미 시험(`packaging/tests/build-deb-test.sh`)이 본다.
- **다루지 않는 것**:
  - 유지보수 API, 비우기의 동작과 거절, 옮기지 못한 VM의 까닭 — `node-maintenance`(정책 `migrate`가 비우기를 시작하고 기다리는 것은 이 스펙이 다룬다)
  - 얼림 풀기의 권한 `node.maintain`과, 종료 표시가 있는 노드에 VM을 새로 놓지 않는 것 — `node-maintenance`
  - 유지보수·비우기 전에 Ceph에 묻기(409 `ceph_not_ok_to_stop`, `force`, CLI `--force`)와 `noout` — `ceph-lifecycle`(종료 정책이 묻지 않는 것은 이 스펙이 다룬다)
  - 노드 목록의 종료 표시 칸 — `nodes`, `PATCH /settings`의 공통 규칙 — `cluster-settings`
  - 죽은 노드의 HA VM 복구와 watchdog — `ha-recovery`, 얼린 노드의 전원을 끄지 않는 것 — `node-fencing`, 얼린 노드의 상태 검사 — `ha-checks`(끄기 요청을 넘기지
    않는 것)·`ha-check-conditions`(트리 검사의 대응을 하지 않는 것), 끊김을 세지 않는 것 — `ha-flap`, 호스트 종료 미리 보기 — `ha-simulation`
  - 종료 표시가 다른 기능에 미치는 것: 진단의 `node_shutdown` — `diagnose`, HA 용량 예약이 그 노드의 VM을 세는 것 — `ha-recovery`
  - 사용자가 VM을 끌 때 에이전트로 끌지 정하는 것 — `guest-agent`, Task의 공통 규칙 — `tasks`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 이미 비우는 중인 노드의 호스트가 `migrate` 정책으로 꺼지면 도는 비우기를 기다리지 않는다. 지금 동작 — 새 비우기가 409 `node_busy`로
    거절되면 경고만 남기고 곧바로 실행기를 멈추고 일괄 종료 대상인 나머지 HA VM을 끈다. 의심하는 까닭 — 안내서와 `prepare_shutdown`의 주석은 비우기가 끝나거나 10분이 될
    때까지 기다린다고 한다. 앵커 — `crates/orbivisord/src/member.rs::migrate_away`, `crates/orbivisor-api/src/drain.rs::start_drain`.
  - 결함 의심: 얼림 풀기가 `migrate` 표시도 지워 정책이 켠 유지보수가 남는다. 지금 동작 — 동작의 종류를 보지 않고 오프라인 노드의 표시를 지우므로,
    `maintenance`가 `true`인 표시를 지운 노드는 돌아와도 유지보수를 끄지 않는다. 의심하는 까닭 — API 설명과 CLI 도움말은 `freeze`로 얼린 노드만 말하고,
    유지보수를 켠 것이 정책이라는 기록은 그 표시에만 있다. 웹은 얼린 노드에만 메뉴를 보인다. 앵커 —
    `crates/orbivisor-api/src/drain.rs::unfreeze_node`, `crates/orbivisord/src/bootstrap.rs::end_shutdown_maintenance`.
  - 결함 의심(대장 `Q-359`): 손으로 한 비우기와 종료 정책 `migrate`의 비우기도 업그레이드의 `stay`·`cold`를 따른다. 지금 동작 — 끝나지 않은(일시정지·막힘 포함) 업그레이드의
    노드 목록에 그 노드가 있기만 하면, 그 노드의 차례가 아니거나 이미 끝났어도 `stay`인 VM을 남긴 채 성공하고 남긴 VM을 알리지 않는다. 의심하는 까닭 —
    계획 118은 그 노드를 지금 올리는 업그레이드의 처리를 읽는다고 하고, 안내서는 비우기의 성공이 노드가 빈 것이라고 한다. 앵커 —
    `crates/orbivisor-api/src/tasks/drain.rs::upgrade_vm_actions`.
  - 정책이 유지보수를 켠 노드가 다시 켜졌지만 등록을 마치기 전에 또 꺼지면, 새 표시가 `maintenance: false`로 앞의 기록을 덮어 정책이 켠 유지보수가 돌아온 뒤에도
    남는다. 과반수 없이 시작한 때의 좁은 틈이라 알고 둔 것인지 정하지 못했다(코드로만 확인). 앵커 — `crates/orbivisord/src/member.rs::prepare_shutdown`.
