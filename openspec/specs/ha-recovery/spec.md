# ha-recovery

> 기준 main `dd3d6195` (2026-12-28) · 도메인 placement · 계보 계획 23, 24, 51, 109, 117, 135, 158, 159, 177 · 안내서 `docs/guide/ha.md#ha-vm과-자기-강제-차단`

## Purpose

HA VM은 돌던 노드가 죽거나 클러스터와 끊기면 다른 노드에서 다시 켜진다. 두 노드가 같은 디스크로 한 VM을 함께 돌리지 않도록, 끊긴 노드는
리스가 끝나면 자기 HA VM을 스스로 끄고(자기 강제 차단) 리더는 그 시간이 지난 뒤에만 옮긴다. 운영자는 VM마다 HA를 켜고 우선순위와 게스트 감시를
정하며, 클러스터 설정으로 복구 자리와 동시 시작 수를 정한다.

## Requirements

### Requirement: 전용 API는 정책을 지키며 HA를 켜고 끈다

API는 `POST /vms/{key}/ha`를 받으면, 켤 때 정책이 없는 VM에 기본 정책을 두고 `ignored`를 `started`로 바꾸며, 끌 때 기본 정책은 없애고 그 밖의
정책은 `ignored`로 바꾸어 나머지 값을 지켜야 한다(SHALL).

#### Scenario: 정책이 없는 VM을 켠다

- **GIVEN** VM `web`에 HA가 없다
- **WHEN** `vm.config` 권한이 있는 사용자가 `{"enabled": true}`를 보낸다
- **THEN** 200이고 `spec.ha`는 `true`(기본 정책)다
- **AND** 감사 로그의 설명은 `vm ha web on`이다

#### Scenario: 정책을 고친 VM을 껐다 켠다

- **GIVEN** `web`의 정책이 `state: started`, `priority: 80`이다
- **WHEN** `{"enabled": false}` 다음에 `{"enabled": true}`를 보낸다
- **THEN** 정책의 `state`는 `ignored`가 되었다가 `started`로 돌아오고 `priority`는 80 그대로다

#### Scenario: 이미 그 상태다

- **WHEN** HA가 켜진 VM에 `{"enabled": true}`를 다시 보낸다
- **THEN** 200이고 정책과 보호 준비 중 표가 그대로다

#### Scenario: 권한이 없다

- **WHEN** 읽기만 할 수 있는 사용자가 `{"enabled": true}`를 보낸다
- **THEN** 403이다

#### Scenario: `PUT`과 같은 검사를 받는다

- **GIVEN** `web`이 강제 차단이 꺼진 노드에 배정돼 있다
- **WHEN** `{"enabled": true}`를 보낸다
- **THEN** 409 `ha_unsupported`다
- **AND** 켜진 VM이 HA 용량 예약을 넘기면 409 `ha_capacity`다

### Requirement: 켜진 VM에서 켠 HA는 노드가 맡을 때까지 보호하지 않는다

리더는 꺼지지 않은 VM의 HA를 켤 때 API가 남긴 `status.ha.protect_pending`이 있는 동안, VM을 돌리는 노드가 리스와 watchdog를 갖추고 그 표를 지울
때까지 그 VM을 HA가 아닌 VM으로 다루어야 한다(SHALL).

#### Scenario: 노드가 확인한다

- **GIVEN** 도는 VM `web`의 HA를 켜 `status.ha.protect_pending`이 생겼다
- **WHEN** 그 노드의 리스가 살아 있고 watchdog를 연 뒤 노드가 상태를 쓴다
- **THEN** 표가 사라지고, 그 뒤 그 노드가 죽으면 리더가 `web`을 복구한다

#### Scenario: 노드가 끊긴 동안 켰다

- **GIVEN** 과반수와 끊긴 노드에서 도는 VM의 HA를 켰다
- **WHEN** 그 노드의 리스가 `recover_after_secs`를 넘겨 끝난다
- **THEN** 표가 남아 있으므로 리더는 그 VM을 다른 노드에서 켜지 않는다

#### Scenario: 확인되기 전에 끈다

- **GIVEN** `protect_pending`이 남아 있다
- **WHEN** HA를 끈다
- **THEN** 200이고 표도 지워진다

### Requirement: 켜진 VM의 HA는 모든 노드가 기능을 알릴 때만 켠다

API는 기능 `ha-live-enable`을 알리지 않은 노드가 있으면 `POST /vms/{key}/ha`를 409 `cluster_upgrading`으로, 꺼지지 않은 VM의 HA를 켜는
`PUT /vms/{key}`를 409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: 스펙 고치기로 켠다

- **GIVEN** 옛 판 노드가 남아 있고 VM `web`이 돌고 있다
- **WHEN** `ha`를 `false`에서 `true`로 바꾼 스펙을 `PUT`한다
- **THEN** 409 `vm_running`이고 메시지는 `cannot turn on HA for VM "web" while it is running until every node is upgraded; finish the upgrade or turn on HA while the VM is stopped`다

#### Scenario: 전용 API로 켠다

- **GIVEN** 같은 클러스터다
- **WHEN** `POST /vms/web/ha`를 부른다
- **THEN** VM을 찾기 전에 409 `cluster_upgrading`으로 거절된다

#### Scenario: 웹

- **GIVEN** 같은 클러스터의 켜진 VM이다
- **WHEN** VM 편집 화면을 연다
- **THEN** HA 스위치가 잠기고 VM을 멈춘 뒤 켜라는 까닭이 보인다

### Requirement: HA VM은 강제 차단이 켜진 노드에서만 돈다

API는 HA가 활성인 VM을 강제 차단이 꺼진 노드(`[ha] fencing = "off"`라 `status.ha`가 없음)에 두려 하면 409 `ha_unsupported`로, 노드를 정하지 않았는데
HA 가능 노드가 없으면 409 `no_node`로 거절해야 한다(SHALL).

#### Scenario: 강제 차단이 꺼진 노드를 정했다

- **WHEN** `node`를 강제 차단이 꺼진 노드로 정한 HA VM을 만든다
- **THEN** 409 `ha_unsupported`이고 메시지는 `node "<이름>" does not support HA (fencing is off) and cannot run HA VMs`다

#### Scenario: 위트니스를 정했다

- **WHEN** `node`를 위트니스로 정한 HA VM을 만든다
- **THEN** HA를 보기 전에 409 `node_unavailable`이고 메시지는 `node "<이름>" is a witness node and cannot run VMs`다

#### Scenario: HA 가능 노드가 하나도 없다

- **WHEN** 노드를 정하지 않은 HA VM을 켠다
- **THEN** 409 `no_node`다

#### Scenario: 강제 차단을 끄고 다시 띄운 노드

- **GIVEN** 도는 HA VM과 멈춘 HA VM이 있는 노드를 `fencing = "off"`로 다시 띄웠다
- **WHEN** 노드가 두 VM을 맞춘다
- **THEN** 도는 VM은 그대로 두고 멈춘 VM은 켜지 않으며, 둘 다 `status.last_error`가 `HA is not available on this node`다

### Requirement: HA 정책은 범위 안의 값만 받고 모든 노드가 알 때만 저장한다

API는 `ha.max_restart`나 `ha.max_relocate`가 10을, `ha.priority`가 100을 넘거나 `ha.guest_watch.timeout_secs`가 30~3600 밖이면 400으로, 기본과 다른
정책을 기능 `ha-placement`(우선순위나 게스트 감시를 두면 `fast-ha`도)를 모르는 노드가 있는 클러스터에 저장하려 하면 409 `cluster_upgrading`으로
거절해야 한다(SHALL).

#### Scenario: 범위 밖의 값

- **WHEN** `priority: 101`이나 `guest_watch: {"timeout_secs": 29}`로 VM을 만든다
- **THEN** 400이고 메시지는 `ha.priority must be between 0 and 100`, `ha.guest_watch.timeout_secs must be between 30 and 3600`이다

#### Scenario: 재시작과 옮기기 횟수

- **WHEN** `max_restart: 11`로 VM을 만든다
- **THEN** 400이고 메시지는 `ha.max_restart and ha.max_relocate must be between 0 and 10`이다
- **AND** 적지 않으면 둘 다 1이다

#### Scenario: 옛 노드가 있다

- **GIVEN** `fast-ha`를 알리지 않은 노드가 있다
- **WHEN** `priority: 80`인 VM을 만든다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `priority: 50`은 기본값이라 거절하지 않는다

#### Scenario: 감시 시간을 적지 않았다

- **WHEN** `guest_watch: {}`로 만든다
- **THEN** `timeout_secs`는 60이다

### Requirement: HA VM을 켤 때 복구용 자리를 남긴다

API는 `ha_reserve`가 있으면 온라인이고 유지보수·종료 중이 아닌 HA 가능 노드의 메모리 합에서 예약량을 뺀 뒤, 다른 VM의 사용량(이중화 보조 포함)과
켜려는 `started` HA VM의 필요량의 합이 그 자리를 넘으면 409 `ha_capacity`로 거절해야 한다(SHALL).

#### Scenario: 예약에 걸린다

- **GIVEN** 메모리 8192 MiB인 HA 가능 노드 둘(호스트 예약과 오버커밋 한도 없음), `ha_reserve`는 `{"nodes": 1}`, 켜진 VM의 합은 6144 MiB다
- **WHEN** 메모리 4096 MiB인 꺼진 HA VM `web`을 켠다
- **THEN** 409 `ha_capacity`이고 `details`는 `capacity_mib` 16384, `reserve_mib` 8192, `used_mib` 6144, `need_mib` 4096이다

#### Scenario: 보는 요청

- **WHEN** 켠 채 만들기, 꺼진 VM 켜기, 켜진 VM의 정책을 `started`로 바꾸기, 켜진 HA VM의 메모리 늘리기를 한다
- **THEN** 모두 예약을 본다
- **AND** 이미 켜진 HA VM의 다른 고치기와 HA가 아닌 VM은 예약이 넘쳤어도 거절하지 않는다

#### Scenario: 곧 옮겨 올 VM도 센다

- **GIVEN** 유지보수 중인 HA 가능 노드에 켜진 `started` HA VM이 있다
- **WHEN** 사용량을 센다
- **THEN** 그 노드는 용량에서 빠지고 그 VM의 메모리는 사용에 든다(얼리며 종료 중인 노드의 VM은 세지 않는다)

#### Scenario: 다른 VM의 이중화 보조가 복구용 자리를 쓴다

- **GIVEN** `spec.power`가 `running`인 1024 MiB VM의 주 노드 `n1`과 보조 노드 `n2`가 모두 HA 복구를 받을 수 있다
- **WHEN** 다른 HA VM을 켜기 위해 `used_mib`를 센다
- **THEN** 오버커밋 한도가 없으면 주에 1024 MiB, 보조에 실행분과 체크포인트를 합쳐 2048 MiB를 센다
- **AND** 한도가 있으면 실행분은 보통 메모리만 세고 보조의 체크포인트는 그대로 더하므로, 이 VM이 `hugepages`를 쓰면 주는 0 MiB, 보조는 1024 MiB다
- **AND** 보조가 주와 같은 노드이거나 복구를 받을 수 없는 노드에 있으면 보조 몫을 더하지 않는다

### Requirement: 복구 설정은 정한 범위에서만 바뀐다

API는 설정 `ha_reserve`를 노드 1~8대, 비율 1~90%, `"none"`으로만, `ha_start_concurrency`를 1~32로만 받고, `fast-ha`를 모르는 노드가 있으면 둘의
변경을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 범위 밖

- **WHEN** `PATCH /settings`에 `{"ha_reserve": {"nodes": 9}}`나 `{"ha_start_concurrency": 33}`을 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 기본값으로 되돌린다

- **WHEN** `{"ha_reserve": "none", "ha_start_concurrency": 4}`를 보낸다
- **THEN** 200이고 두 칸은 저장된 설정에서 사라지며, 복구는 대상 노드마다 4개까지 동시에 켠다

#### Scenario: CLI로 바꾼다

- **WHEN** `orbivisorctl settings set ha_reserve=nodes:1 ha_start_concurrency=8`을 부른다
- **THEN** 본문은 `{"ha_reserve": {"nodes": 1}, "ha_start_concurrency": 8}`이다

### Requirement: 노드는 프로필에서 강제 차단 시간과 복구 시간을 정해 알린다

노드는 `[ha] profile`의 값(`fast`는 강제 차단 10초와 watchdog 10초, `safe`는 30초와 30초, 적지 않으면 클러스터 링크가 둘 이상일 때 `fast`,
아니면 `safe`)과 따로 적은 값으로 `status.ha`의 `fence_after_secs`를 정하고, `recover_after_secs`를 `fence_after_secs`와 watchdog 재시작 시간과
2초의 합으로 알려야 한다(SHALL).

#### Scenario: 링크가 하나인 노드

- **GIVEN** `[ha]`를 적지 않은 Linux 노드의 클러스터 링크가 하나다
- **WHEN** 노드가 등록된다
- **THEN** `fencing`은 `watchdog`, `fence_after_secs`는 30, `recover_after_secs`는 62다
- **AND** 링크가 둘이면 10과 22다

#### Scenario: process 방식

- **WHEN** `fencing = "process"`, `fence_after_secs = 2`로 띄운다
- **THEN** watchdog 시간을 더하지 않아 `recover_after_secs`는 4다

#### Scenario: 적은 값이 이긴다

- **WHEN** `profile = "safe"`와 `fence_after_secs = 5`를 함께 적는다
- **THEN** 강제 차단은 5초, watchdog는 30초다

#### Scenario: 리스 갱신 간격

- **WHEN** 갱신 간격을 구한다
- **THEN** `fence_after_secs`의 10분의 1을 0.2초와 2초 사이로 자른 값이라 `fast`는 1초, `safe`는 2초다

#### Scenario: 고른 프로필을 알린다

- **GIVEN** 링크가 하나인 노드의 `[ha]`에 `fence_after_secs = 10`만 적었다
- **WHEN** 노드가 등록된다
- **THEN** `status.ha_profile`은 `profile: safe`, `default: true`(링크 수로 고름), `overridden: true`(시간을 따로 적음)다
- **AND** wdmd를 쓰면 `wdmd`에 그 검사 간격과 장치 제한 시간이 있다

### Requirement: 잘못된 강제 차단 설정으로는 시작하지 않는다

노드는 `[ha]`의 강제 차단 시간이 0이거나, `watchdog` 방식인데 watchdog 시간이 5~3600초 밖이거나 Linux가 아니면 시작을 거절해야 한다(SHALL).

#### Scenario: watchdog 시간이 짧다

- **WHEN** `fencing = "watchdog"`, `watchdog_timeout_secs = 4`로 띄운다
- **THEN** `ha.watchdog_timeout_secs must be between 5 and 3600` 오류로 시작하지 않는다

#### Scenario: 짧은 시간을 지킬 장치가 없다

- **GIVEN** 강제 차단 시간이 30초보다 짧고 클러스터 링크가 하나뿐이다
- **WHEN** 노드를 띄운다
- **THEN** 시작은 하되 링크를 더하거나 `profile = "safe"`를 쓰라는 경고를 남긴다

#### Scenario: systemd 밖에서 띄운다

- **GIVEN** `fencing = "watchdog"`이고 강제 차단 시간이 30초보다 짧다
- **WHEN** `NOTIFY_SOCKET` 없이 노드를 띄운다
- **THEN** 시작은 하되 systemd 유닛으로 띄우거나 `profile = "safe"`를 쓰라는 경고를 남긴다

### Requirement: 리스는 과반수의 리더가 확인하고 노드가 그 상태까지 따라온 갱신으로만 이어진다

리더는 갱신을 받을 때마다 자신이 아직 과반수의 리더인지 확인한 뒤에만 노드의 리스를 갱신하고, 노드는 리더가 돌려준 인덱스까지 적용한 갱신만
성공으로 세야 한다(SHALL).

#### Scenario: 고립된 리더

- **GIVEN** 리더가 다른 투표 멤버와 끊겼다
- **WHEN** 그 리더가 자기 리스를 갱신한다
- **THEN** 갱신에 실패하고 자기 HA VM의 리스도 끝난다

#### Scenario: 답이 오지 않는다

- **WHEN** 갱신이 간격의 두 배가 지나도록 끝나지 않는다
- **THEN** 그 갱신을 실패로 보고 다음 갱신을 보낸다

#### Scenario: 시각을 재는 자리

- **WHEN** 답이 늦게 온 갱신이 성공한다
- **THEN** 리스는 답을 받은 때가 아니라 갱신을 보낸 때부터 센다

### Requirement: 리스와 watchdog가 준비된 노드만 HA VM을 켠다

노드는 리스가 살아 있고 watchdog를 쓸 수 있으며 VM이 여전히 자기에게 배정되어 켜기로 되어 있을 때만 HA VM을 켜거나 멈춘 QEMU를 이어서 실행해야
한다(SHALL).

#### Scenario: 과반수가 없다

- **GIVEN** 시작한 뒤 한 번도 리스를 갱신하지 못한 노드에 켜기로 된 HA VM이 있다
- **WHEN** 노드가 VM을 맞춘다
- **THEN** QEMU를 띄우지 않고, 실패로 세지 않으며, 리스가 살아나면 켠다
- **AND** 그동안 상태를 쓸 수 있으면 `status.phase`는 `starting`, `last_error`는 `waiting for the cluster majority before starting an HA VM`이다

#### Scenario: watchdog를 쓸 수 없다

- **WHEN** 장치를 열지 못한다
- **THEN** 켜지 않고 `last_error`에 `cannot open the watchdog device: …`를 남긴 채 2초마다 다시 연다

#### Scenario: 장치가 더 긴 제한 시간을 골랐다

- **WHEN** 연 장치가 요청보다 긴 제한 시간을 고른다
- **THEN** 켜지 않고 `last_error`에 `the watchdog device is unusable: …`를 남긴다
- **AND** 장치를 쥔 채 다시 열지 않으므로 orbivisord를 다시 띄울 때까지 이 노드에서 HA VM을 켜지 않는다

#### Scenario: `starting`을 기록하지 못한다

- **GIVEN** 돌던 HA VM의 QEMU가 죽었고 노드가 과반수와 끊겨 상태를 쓰지 못한다
- **WHEN** 노드가 다시 켜려 한다
- **THEN** `starting`을 기록할 때까지 켜지 않는다(HA가 아닌 VM은 기록하지 못해도 켠다)

#### Scenario: 켜는 사이에 다른 노드로 배정됐다

- **WHEN** QEMU를 띄우기 직전에 다시 읽은 VM의 `spec.node`가 다른 노드다
- **THEN** 켜지 않고 상태도 쓰지 않는다

#### Scenario: 시간을 키워 다시 띄웠다

- **GIVEN** `fence_after_secs`나 `recover_after_secs`가 노드 기록의 값보다 커졌다
- **WHEN** 노드가 다시 시작한다
- **THEN** 새 `status.ha`를 기록할 때까지 HA VM을 켜지 않으며, 기록은 전체 등록을 기다리지 않고 먼저 쓰고 실패하면 0.5초마다 다시 한다

### Requirement: 리스를 잃은 노드는 자기 HA VM을 끈다

노드는 마지막으로 성공한 갱신을 보낸 때와 orbivisord가 시작한 때 중 늦은 때부터 `fence_after_secs`가 지나면, 라이브 마이그레이션 Task가 다루거나
이중화 관리에 따라 차단을 유보하는 VM을 제외하고 이 노드에서 실행 중인 HA VM을 강제로 꺼야 한다(SHALL).

#### Scenario: 과반수와 끊긴 노드

- **GIVEN** HA VM `web`과 HA가 아닌 VM `plain`이 도는 노드가 과반수와 끊겼다
- **WHEN** `fence_after_secs`가 지난다
- **THEN** `web`의 QEMU는 강제로 꺼지고 `spec.power`는 `running` 그대로이며, `plain`은 계속 돈다
- **AND** 상태를 쓸 수 있게 되면 `status.phase`는 `starting`, `last_error`는 `fenced: lost the cluster majority`이지만, 끊긴 동안에는 저장된 상태가 옛 값으로 남는다

#### Scenario: 옮기기 전에 리스가 돌아왔다

- **WHEN** 리더가 옮기기 전에 갱신이 다시 성공한다
- **THEN** 노드가 같은 노드에서 `web`을 다시 켠다

#### Scenario: 막 다시 시작한 노드

- **WHEN** 다시 시작한 orbivisord가 첫 갱신을 마치기 전이다
- **THEN** 시작한 때부터 `fence_after_secs`가 지나기 전에는 도는 HA VM을 끄지 않는다

#### Scenario: 이미 다른 노드로 배정된 VM

- **GIVEN** 이 노드가 실행 중인 HA VM으로 보고한 뒤 배정이 바뀌었거나 지워진 VM의 QEMU가 남아 있다
- **WHEN** 리스가 살아 있다
- **THEN** 끄지 않고 경고만 남기며, 리스가 끝나면 강제로 끈다

#### Scenario: 라이브 마이그레이션 중이다

- **GIVEN** 마이그레이션 Task가 다루는 HA VM이 돈다
- **WHEN** 리스가 끝난다
- **THEN** 마이그레이션이 끝나거나 풀릴 때까지 노드가 그 VM을 끄지 않는다
- **AND** `watchdog` 방식이면 쓰다듬기를 멈추므로 제한 시간 뒤 노드가 재시작된다

#### Scenario: 보호 중인 주 노드가 리스를 잃었다

- **GIVEN** 주 노드에서 도는 HA VM의 `status.ft.state.kind`가 `protected`다
- **WHEN** 리스가 끝난다
- **THEN** 노드에 이중화 관리자가 없거나 상대의 첫 신호를 받아 연락이 살아 있고 아직 단독 실행을 요청하지 않았으면(`in_touch`) 리스 만료로 이 VM을 끄지 않는다
- **AND** `in_touch`가 거짓이어도 관리자가 게스트의 외부 출력을 막아 두었고(`held_back`) 모든 디스크가 이 노드의 비공유 풀에 있으면 끄지 않는다
- **AND** 관리자가 있고 `in_touch`가 거짓이며 이 예외에도 해당하지 않으면 `protected` 기록이 남아 있어도 강제로 끈다

#### Scenario: 다른 노드에 배정된 VM의 보조를 발견한다

- **GIVEN** `spec.node`는 `n1`이고 `status.ft.secondary`는 `n2`이며 상태는 `seeding` 또는 `protected`다
- **WHEN** `n2`가 전체 동기화에서 실행 중인 QEMU 목록을 확인한다
- **THEN** 이 보조를 배정되지 않은 채 남은 QEMU로 경고하지 않는다

### Requirement: 리스 없이 HA VM이 돌면 watchdog 쓰다듬기를 멈춘다

노드는 HA VM을 처음 켜거나 도는 HA VM에 붙을 때 watchdog 장치를 열고, 그 뒤 리스가 살아 있거나 도는 HA VM이 없을 때만 1초마다 쓰다듬어야
한다(SHALL).

#### Scenario: HA VM이 없는 노드

- **WHEN** 켤 HA VM도 도는 HA VM도 없다
- **THEN** 장치를 열지 않는다

#### Scenario: 끄지 못한 HA VM이 있다

- **GIVEN** 리스가 끝났는데 HA VM이 아직 돈다
- **WHEN** 장치의 제한 시간이 지난다
- **THEN** 쓰다듬지 않아 노드가 재시작된다
- **AND** 그 전에 HA VM이 꺼지면 다시 쓰다듬는다

#### Scenario: 데몬이 막혔다

- **GIVEN** orbivisord의 비동기 실행기가 막혀 갱신이 돌지 않는다
- **WHEN** 마지막 갱신에서 `fence_after_secs`가 지난다
- **THEN** 전용 스레드 `orbivisor-watchdog`가 스스로 시간을 재어, HA VM이 돌면 쓰다듬기를 멈춘다

### Requirement: 도는 HA VM을 두고 멈춘 노드는 watchdog를 멈추지 않는다

노드는 정상 종료 때 도는 HA VM이 없을 때만 watchdog를 멈추고, 있으면 장치의 타이머가 도는 채로 두어야 한다(SHALL).

#### Scenario: HA VM이 없다

- **WHEN** 연 장치를 쥔 orbivisord가 도는 HA VM 없이 정상 종료한다
- **THEN** 장치에 magic close를 쓰고 닫아 노드가 재시작되지 않는다

#### Scenario: HA VM이 돈다

- **WHEN** HA VM이 도는 채로 정상 종료한다
- **THEN** magic close 없이 닫고 경고를 남기며, orbivisord가 제한 시간 안에 돌아오지 않으면 노드가 재시작된다

### Requirement: sanlock의 wdmd가 도는 노드는 wdmd로 watchdog를 나눠 쓴다

`fencing = "watchdog"`인 노드는 `watchdog_device`가 `"wdmd"`이거나, 기본값인데 `/run/wdmd/wdmd.sock`이 있으면 장치를 직접 열지 않고 wdmd의
클라이언트로 쓰며, wdmd의 기한과 장치 제한 시간을 `recover_after_secs`에 더해야 한다(SHALL).

#### Scenario: 복구 시간

- **GIVEN** `fast` 노드의 wdmd 검사 간격이 10초, 장치 제한 시간이 60초다
- **WHEN** 노드가 등록된다
- **THEN** 기한은 20초(watchdog 시간과 검사 간격의 두 배 중 긴 것)이고 `recover_after_secs`는 10 + 20 + 60 + 2 = 92다

#### Scenario: 적어 둔 wdmd를 쓸 수 없다

- **WHEN** `watchdog_device = "wdmd"`인데 wdmd에 물을 수 없다
- **THEN** 노드가 시작하지 않는다
- **AND** 저절로 고른 때는 경고만 남기고 장치를 직접 연다

#### Scenario: wdmd의 시간이 길어졌다

- **GIVEN** 노드가 검사 간격 10초, 장치 제한 시간 60초로 등록했다
- **WHEN** wdmd를 여는 때의 두 시간으로 셈한 재시작 시간이 그보다 길다
- **THEN** HA VM을 켜지 않고 `last_error`에 두 시간을 견준 글과 `restart orbivisord`를 남긴다

#### Scenario: 새 데몬이 이전 연결을 받음

- **GIVEN** systemd가 보관한 wdmd 연결이 유효하고 리스가 신선하다
- **WHEN** 새 데몬이 실행 목록의 VM을 모두 식별하고 이 노드에서 강제 차단이 필요한 HA VM(`needs_fencing`)이 모두 꺼졌음을 개별 조회로 확인한다
- **THEN** VM 작업자가 없어도 연결을 이어 쓴다
- **AND** 실행 목록에 식별할 수 없는 VM이나 강제 차단 대상이 있거나 개별 조회에서 차단 대상의 종료를 확인하지 못하면 이 경로로 인수하지 않는다

#### Scenario: 이중화로 보호된 VM이나 보조만 실행 중이다

- **GIVEN** 리스가 신선하고 이전 데몬의 wdmd 연결이 아직 인수되지 않았다
- **WHEN** 이 노드에서 확인한 VM이 모두 `protected` 상태이거나 `status.ft.secondary`가 이 노드를 가리키는 `seeding` 상태의 보조다
- **THEN** 이 VM들은 개별 종료 확인 대상에서 제외하고, 다른 차단 대상 HA VM이 모두 꺼졌음을 확인하면 연결을 이어 쓴다
- **AND** `seeding` 상태의 주 VM은 차단 대상 HA VM이면 개별 종료 확인에서 제외하지 않는다

### Requirement: 리더는 노드가 스스로 껐을 시간이 지난 뒤에 복구한다

리더는 1초마다 리스를 보고, 다른 HA 가능 노드의 리스가 그 노드의 `recover_after_secs`보다 오래 끝났거나 전원이 꺼진 것을 확인했을 때만 그 노드의
HA VM 중 이중화가 소유권을 결정하지 않는 VM을 옮겨야 한다(SHALL).

#### Scenario: 이중화가 보호하거나 디스크를 합치는 중이다

- **GIVEN** 일반 HA 조건도 갖춘 VM이 `protected`이거나 `status.ft.overlay`가 남아 있다
- **WHEN** 주 노드의 리스가 끊기고 복구 시간이 지난다
- **THEN** 리더는 일반 HA 복구나 재배치 대상으로 세지 않는다
- **AND** `solo`나 `paused`로 바뀌어도 덧씌움이 남으면 제외하고 합치기가 끝나면 일반 HA 조건으로 다시 판단한다

#### Scenario: 노드가 죽었다

- **GIVEN** `recover_after_secs`가 22인 노드가 갱신을 멈췄다
- **WHEN** 22초가 지난다
- **THEN** 다음 확인에서 그 노드의 HA VM을 옮긴다

#### Scenario: 리더가 막 바뀌었다

- **GIVEN** 새 리더의 리스 표가 비어 있다
- **WHEN** 갱신한 적 없는 노드를 본다
- **THEN** 새 리더가 된 때부터 `recover_after_secs`를 센다

#### Scenario: 전원이 꺼진 것을 확인했다

- **WHEN** 강제 차단이 그 노드의 전원을 끄고 꺼짐을 확인했으며 그 뒤 받은 갱신이 없다
- **THEN** `recover_after_secs`를 기다리지 않고 옮긴다

#### Scenario: 상태 백업에서 되살린 클러스터

- **GIVEN** 클러스터가 복구 보류 중이다
- **WHEN** 리스가 끝난 노드가 있다
- **THEN** 보류가 풀릴 때까지 HA VM을 옮기지 않는다

### Requirement: 켜기로 된 HA VM을 우선순위 차례로 옮긴다

리더는 죽은 노드에 배정된 HA VM 가운데 이중화가 소유권을 결정하는 VM을 빼고 켜기로 된 것과 `state: stopped`인 것을 `ha.priority`가 높은 것부터, 같으면 이름 순서로 옮겨야 한다(SHALL).

#### Scenario: 차례

- **GIVEN** 죽은 노드에 `b`(우선순위 80), `a`(50), `c`(50)가 켜져 있다
- **WHEN** 복구한다
- **THEN** `b`, `a`, `c` 차례로 옮긴다

#### Scenario: 남는 VM

- **WHEN** 죽은 노드에 HA가 아닌 VM, 꺼진 `started` HA VM, `ignored` VM이 있다
- **THEN** 셋 다 그 노드에 배정된 채 남는다

#### Scenario: 옮기고 켜지 않는 VM

- **GIVEN** `state: stopped`인 HA VM이다
- **WHEN** 복구한다
- **THEN** 대상 노드로 옮기고 `spec.power`를 `stopped`로 둔다

#### Scenario: 건드리지 않는 VM

- **WHEN** 라이브 복원 중이거나 다른 클러스터와 주고받는 중인 VM, 호스트 종료 정책으로 얼린 노드의 VM이 있다
- **THEN** 옮기지 않는다

### Requirement: 살아 있고 VM을 돌릴 수 있는 노드로만 복구한다

리더는 HA 가능 노드이고 리스가 그 노드의 `fence_after_secs`보다 새로우며 VM의 배치 조건과 반드시 지킬 배치 규칙에 맞는 노드 가운데 가장 나은 곳으로,
그런 노드가 없고 막는 규칙이 모두 `ha_may_violate`면 위반이 가장 적은 노드로(노드 로컬 풀 디스크가 있는 VM은 복제본의 시점이 가장 새로운 노드 가운데
위반이 가장 적은 곳으로) 복구해야 한다(SHALL).

#### Scenario: 함께 죽은 노드

- **GIVEN** 두 노드가 함께 죽었고 한쪽만 `recover_after_secs`가 지났다
- **WHEN** 지난 쪽의 VM을 옮긴다
- **THEN** 리스가 `fence_after_secs`보다 오래된 다른 쪽은 대상이 아니다

#### Scenario: 빼는 노드

- **WHEN** 대상을 고른다
- **THEN** 죽은 노드, 진행 중이던 마이그레이션의 대상 노드, 이 리더가 전원 끄기를 시작한 노드, 그 VM에 영향을 주는 HA 상태 검사가 실패한 노드를 뺀다
- **AND** 끄기에 실패한 노드도 다시 갱신하거나 임기가 바뀔 때까지 뺀다

#### Scenario: 규칙을 어겨도 되는 VM

- **GIVEN** 규칙 `r1`이 `ha_may_violate`이고 살아 있는 노드가 모두 `r1`을 어긴다
- **WHEN** 복구한다
- **THEN** 까닭을 남기고 기다리지 않고 위반이 가장 적은 노드로 옮긴다

#### Scenario: 어길 수 있는 노드가 여럿이다

- **GIVEN** 규칙을 모두 지키는 노드가 없고, `n1`은 `ha_may_violate` 규칙 둘을, `n2`는 하나를 어긴다
- **WHEN** 노드 로컬 풀 디스크가 없는 VM을 복구한다
- **THEN** `n2`로 옮기고, 어기는 수가 같으면 보통의 후보 차례로 고른다
- **AND** 노드 로컬 풀 디스크가 있는 VM은 `n1`의 복제본이 `n2`의 것보다 새로우면 `n1`로 옮긴다

#### Scenario: 먼저 옮긴 VM의 자리

- **GIVEN** 같은 노드에서 복구할 `a`와 `b`가 있고 `a`가 먼저다
- **WHEN** `a`를 남은 메모리가 가장 많은 노드로 옮긴다
- **THEN** `b`의 대상은 `a`가 쓸 메모리·전용 CPU와 `a`에 걸린 같은 노드·다른 노드 규칙을 센 자리로 고른다

#### Scenario: CPU가 맞지 않는 노드

- **WHEN** VM의 CPU 모델을 돌릴 수 없는 노드가 있다
- **THEN** 그 노드로 복구하지 않는다

#### Scenario: TPM 상태를 가진 노드가 죽었다

- **GIVEN** 켤 vTPM VM의 `tpm_node`가 죽은 노드이고 `firmware_copies`가 `[b]`다
- **WHEN** 복구한다
- **THEN** `b`로만 옮기고, `b`를 쓸 수 없으면 새 TPM으로 켜지 않고 까닭을 남긴다

### Requirement: 놓을 곳이 없는 HA VM은 까닭을 남기고 기다린다

리더는 복구할 노드가 없으면 VM의 배정을 바꾸지 않고 `status.last_error`에 까닭을 남긴 채 확인마다 다시 골라야 한다(SHALL).

#### Scenario: 맞는 노드가 없다

- **WHEN** 조건에 맞는 노드가 하나도 없다
- **THEN** `last_error`가 `HA cannot find a node for this VM`으로 시작하고, 같은 까닭이면 상태를 다시 쓰지 않는다
- **AND** TPM 상태를 가진 노드가 죽었고 쓸 수 있는 사본 노드가 없으면 `the TPM state of VM "<이름>" is on node`로 시작한다

#### Scenario: GPU 자리가 없다

- **WHEN** GPU VM을 받을 GPU 자리가 살아 있는 노드에 없다
- **THEN** `status.ha.waiting`이 `insufficient_gpu`가 되고, 놓을 곳이 생겨 옮기면 지워진다

#### Scenario: 배치 규칙이 모든 노드를 막는다

- **GIVEN** 규칙 `r1`이 `ha_may_violate`가 아니다
- **WHEN** `r1` 때문에 놓을 노드가 없다
- **THEN** `status.ha.error`와 `last_error`가 `HA cannot place this VM: placement rule r1`이다

### Requirement: 장애 전에 고른 대상이 아직 맞으면 그대로 쓴다

리더는 복구할 노드가 없는 동안 10초마다 노드마다 그 노드가 죽을 때의 대상을 미리 고르고, 복구할 때 30초가 지나지 않은 그 대상이 지금도 조건에
맞고 동시 시작 상한에 걸리지 않으면 그 대상을 써야 한다(SHALL).

#### Scenario: 그사이 더 나은 노드가 생겼다

- **GIVEN** `web`의 대상으로 `x`를 미리 골랐다
- **WHEN** 노드가 죽을 때 `x`가 여전히 조건과 규칙에 맞는다
- **THEN** 점수가 더 나은 노드가 있어도 `x`로 옮긴다

#### Scenario: 대상이 유지보수에 들어갔다

- **WHEN** 노드가 죽을 때 `x`가 유지보수 중이거나 새 배치 규칙에 어긋난다
- **THEN** 그 자리에서 다시 고른다

#### Scenario: 대상이 상한에 걸렸다

- **GIVEN** 미리 고른 `x`로 옮겨 아직 켜지지 않은 VM이 `ha_start_concurrency`개다
- **WHEN** 다시 고른다
- **THEN** 다른 노드가 나오면 그리로 옮기고, 다시 고른 노드도 상한이면 차선으로 넘기지 않고 다음 확인을 기다린다

### Requirement: 한 노드에 몰리는 시작을 나눈다

리더는 자신이 노드 복구로 한 대상 노드에 옮긴 뒤 아직 켜지지 않은 VM이 `ha_start_concurrency`개면 그 노드로 켤 VM을 더 옮기지 않아야 한다(SHALL).

#### Scenario: 상한에 걸린다

- **GIVEN** `ha_start_concurrency`가 4이고 살아 있는 노드가 `spare` 하나다
- **WHEN** 죽은 노드의 HA VM 여섯을 복구한다
- **THEN** 넷만 옮기고, 넷 가운데 하나가 `spare`에서 켜지면 다섯째를 옮긴다

#### Scenario: 켜지지 않는 VM

- **WHEN** 옮긴 VM이 120초가 지나도 켜지지 않거나, 꺼지거나, 다른 노드로 간다
- **THEN** 그 VM은 더 세지 않는다

#### Scenario: 세지 않는 VM

- **WHEN** 리더가 바뀌었거나, 거듭 실패한 VM을 다른 노드로 옮겼다
- **THEN** 앞 리더가 옮긴 VM과 거듭 실패해 옮긴 VM은 세지 않으므로 한 노드에 상한보다 많이 옮길 수 있다

### Requirement: 옮긴 VM의 남은 Task를 끝내고 기록을 남긴다

리더는 VM의 상태를 비우고 `spec.node`를 대상으로 바꾼 뒤, 죽은 노드가 맡았던 그 VM의 끝나지 않은 Task를 `ha_node_failed`로 실패시키고 성공 상태의
Task `vm-ha-recover`를 남겨야 한다(SHALL).

#### Scenario: 옮긴 뒤

- **GIVEN** 노드 `n1`이 죽어 `web`을 `n2`로 옮겼다
- **WHEN** 옮기기가 끝난다
- **THEN** `web`의 `status.phase`는 `stopped`, `last_error`는 `recovering: node n1 failed`이고 `spec.power`는 `running` 그대로라 `n2`가 켠다
- **AND** `vm-ha-recover` Task의 `from`은 `n1`, `node`는 `n2`이고 어느 노드도 이 Task를 실행하지 않는다

#### Scenario: 죽은 노드에서 돌던 Task

- **GIVEN** `n1`이 맡은 `web`의 Task가 `running`이다
- **WHEN** `web`을 옮긴다
- **THEN** 그 Task는 `failed`이고 오류는 `node n1 failed; the VM was recovered by HA`, 원인 코드는 `ha_node_failed`다
- **AND** `web`의 다른 조작이 그 Task 때문에 409 `vm_busy`로 막히지 않는다

### Requirement: 복구하는 동안 죽은 노드의 리스 갱신을 거절한다

리더는 노드를 복구하기 시작해 그 노드에 대한 복구 쓰기의 결과를 모두 알 때까지 그 노드의 리스 갱신을 거절해야 한다(SHALL).

#### Scenario: 복구 도중 노드가 돌아왔다

- **WHEN** HA VM을 옮기는 동안 죽은 줄 알았던 노드가 갱신을 보낸다
- **THEN** 갱신이 거절되어 그 노드는 옛 배정대로 VM을 켜지 않는다

#### Scenario: 쓰기의 결과를 모른다

- **GIVEN** 복구 쓰기가 시간 초과로 끝나 커밋됐는지 모른다
- **WHEN** 같은 임기의 다음 확인이 돈다
- **THEN** 같은 쓰기를 다시 보내고 결과를 알 때까지 거절을 이어 간다

#### Scenario: 임기가 바뀌었다

- **WHEN** 결과를 모르는 쓰기가 있는 채 임기가 바뀐다
- **THEN** 거절을 풀고, 이 노드가 다시 리더이고 VM이 옮겨져 있으면 남은 Task 정리와 기록을 마저 한다

### Requirement: 크래시한 HA VM은 같은 노드에서 먼저 다시 켠다

노드는 `started` HA VM이 크래시하면, 10분 창 안에 이 노드에서 센 실패(크래시와 일시적인 켜기 실패)가 `max_restart`번 이하일 때는 같은 노드에서 다시
켜고, 넘으면 켜지 않은 채 옮겨 달라는 표를 남겨야 한다(SHALL).

#### Scenario: 첫 크래시

- **GIVEN** `max_restart`가 1 이상이다
- **WHEN** 창 안의 첫 크래시가 난다
- **THEN** 기다리지 않고 곧바로 다시 켠다(둘째부터는 간격을 두고 켠다)

#### Scenario: 횟수를 넘겼다

- **GIVEN** `max_restart`가 1이다
- **WHEN** 창 안에서 두 번 크래시한다
- **THEN** `status.phase`는 `failed`, `last_error`는 `VM crashed 2 times on this node; asking HA to move it`, `status.ha.relocate_from`은 이 노드다

#### Scenario: `max_restart`가 0이다

- **WHEN** 첫 크래시가 난다
- **THEN** 다시 켜지 않고 곧바로 옮겨 달라고 한다

#### Scenario: `state: stopped`인 VM

- **GIVEN** `state: stopped`인 HA VM을 켜 두었다
- **WHEN** 크래시한다
- **THEN** `max_restart`가 아니라 VM의 재시작 정책을 따른다

#### Scenario: 섞인 판

- **GIVEN** `ha-placement`를 알리지 않은 노드가 있다
- **WHEN** HA VM이 크래시한다
- **THEN** HA 정책이 아니라 VM의 재시작 정책을 따른다

### Requirement: 거듭 실패한 VM은 정한 횟수까지만 다른 노드로 옮긴다

리더는 옮겨 달라는 표가 있는 HA VM을 표를 남긴 노드가 살아 있는 동안 다른 노드로 옮기되, 10분 창 안에서 이미 `max_relocate`번 옮겼으면 옮기지 않고
꺼야 한다(SHALL).

#### Scenario: 옮긴다

- **GIVEN** `max_relocate`가 1이고 창 안에 옮긴 기록이 없다
- **WHEN** `n1`이 `web`을 옮겨 달라고 한다
- **THEN** `web`은 `n1`이 아닌 노드로 옮겨져 켜지고, `status.ha.relocations`에 시각 하나가, `relocated_from`에 `n1`이 남는다

#### Scenario: 포기한다

- **WHEN** 옮겨 간 노드에서도 창 안에 다시 옮겨 달라고 한다
- **THEN** `spec.power`는 `stopped`, `status.phase`는 `failed`, `status.ha.error`는 `gave up after 1 relocations`다

#### Scenario: `max_relocate`가 0이다

- **WHEN** 처음 옮겨 달라고 한다
- **THEN** 옮기지 않고 `status.ha.error`에 `gave up after 0 relocations`를 남기고 끈다

#### Scenario: 옮길 곳이 없다

- **WHEN** 조건에 맞는 다른 노드가 없다
- **THEN** 요청한 노드가 살아 있어도 VM은 꺼진 채 남고, 리더는 까닭을 `last_error`에 남긴 채 확인마다 다시 고른다

#### Scenario: 포기한 VM을 다시 켠다

- **WHEN** 사용자가 포기한 VM을 켠다
- **THEN** 노드가 켜며 `status.ha.error`와 옮기기 요청을 지우고, 옮긴 기록 `relocations`는 남긴다

### Requirement: 게스트 감시는 답하다 멈춘 게스트를 다시 켠다

노드는 감시 중인 `started` HA VM에서 한 번 응답한 에이전트가 기한 동안 응답하지 않거나 `app` 모드에서 한 번 정상이었던 앱이 기한 이상 연속 실패하면,
이중화 관리자가 맡은 짝은 먼저 풀고 여전히 이 노드가 소유한 VM만 강제 종료한 뒤 크래시 복구 규칙을 적용해야 한다(SHALL).

#### Scenario: 게스트가 멈췄다

- **GIVEN** `timeout_secs`가 60이고 에이전트가 답한 적이 있다
- **WHEN** 60초 동안 답이 없다
- **THEN** QEMU를 끄고 `last_error`를 `guest agent did not answer for 60s; restarting`으로 남긴 뒤 다시 켠다

#### Scenario: 에이전트가 없는 게스트

- **WHEN** 이 QEMU에서 에이전트가 한 번도 답하지 않았다
- **THEN** 다시 켜지 않는다

#### Scenario: 세지 않는 시간

- **WHEN** VM이 일시 정지했거나 마이그레이션 중이거나, 재부팅한 게스트의 에이전트가 아직 답하지 않는다
- **THEN** 그동안은 답이 없는 시간으로 세지 않는다

#### Scenario: 앱 감시 기능의 보급

- **WHEN** `guest-watch-app` 기능이 없는 노드가 섞여 있을 때 `ha.guest_watch.mode=app`으로 VM을 만든다
- **THEN** 409 `cluster_upgrading`이다. 같은 요청에서 기본 모드인 `agent`를 지정하면 201이고 기본 `timeout_secs`는 60이다

#### Scenario: 앱이 정상으로 올라온 뒤 계속 실패

- **GIVEN** `app` 모드에서 한 번 모든 검사가 성공했고 기한은 60초다
- **WHEN** 실행 중인 같은 VM에서 첫 실패 결과부터 60초 이상 실패 결과가 이어진다
- **THEN** 재시작 여유가 있으면 한 번 다시 켜고 새 QEMU에서 첫 성공이 있기 전에는 앱 실패만으로 다시 시작하지 않는다

#### Scenario: 실패 사이에 검사가 없거나 답을 모름

- **WHEN** 실패가 이어지다가 검사 목록이 비거나 점검 호출이 실패한다
- **THEN** 연속 실패 시간을 지운다. 검사 자체가 없다는 결과는 첫 정상으로 세지 않는다

#### Scenario: 긴 앱 검사 중의 에이전트 확인

- **WHEN** 기본 5초 간격의 ping 차례에 이전 `orbivisor-health` 호출이 아직 실행 중이다
- **THEN** 같은 채널에 ping을 추가하지 않는다. 건강 검사 응답을 처리한 뒤 기본 30초가 지나면 다음 검사를 시도한다

#### Scenario: 동결 중인 에이전트의 잠금을 기다렸다

- **WHEN** 한 번 답했던 게스트의 ping이 `GuestAgentBusy`로 끝난다
- **THEN** 기존 미응답 시간을 지운다. 이후 바쁨이 아닌 첫 미응답부터 다시 세며 이전 시간을 더하지 않는다

#### Scenario: 멈춘 게스트가 이중화 중이다

- **GIVEN** 이중화 관리자가 있고 `status.ft.state.kind`가 `seeding` 또는 `protected`다
- **WHEN** 게스트 감시 기한이 지나 노드가 짝 해제(`before_stop`)를 요청한다
- **THEN** 해제가 실패하면 QEMU를 강제로 끄지 않고, 성공하면 VM 기록을 다시 읽어 실행할 노드를 확인한다
- **AND** 상대가 소유권을 넘겨받았으면 이 작업자는 QEMU를 끄거나 크래시로 세지 않고 즉시 다시 조정한다

### Requirement: 게스트 감시는 멈춘 VM에서만 켜고 끈다

API는 꺼지지 않은 VM의 `ha.guest_watch`가 생기거나 없어지는 `PUT /vms/{key}`를 409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: 도는 VM의 감시를 끈다

- **GIVEN** 감시를 켠 채 도는 VM이다
- **WHEN** `ha`를 `true`(감시 없음)로 바꾼 스펙을 보낸다
- **THEN** 409 `vm_running`이고 메시지에 `guest_watch can be turned on or off only while the VM is stopped`가 있다

#### Scenario: 시간만 바꾼다

- **WHEN** 같은 VM의 `timeout_secs`를 60에서 120으로 바꾼다
- **THEN** 200이다

#### Scenario: 실행 중 감시 모드만 바꾼다

- **WHEN** 모든 노드가 앱 감시를 지원하며 켜져 있는 감시의 모드만 `agent`에서 `app`으로 바꾼다
- **THEN** 200으로 처리한다. 감시를 켜거나 끌 때의 정지 조건을 적용하지 않는다

### Requirement: 복구가 끝나면 경보로 알린다

노드는 자기로 복구된 VM의 `vm-ha-recover` Task가 생기면 조건 `ha_recovery`인 켜진 경보 규칙 가운데 그 VM과 노드에 걸리는 것마다 이벤트를 한 번
보내야 한다(SHALL).

#### Scenario: 복구 알림

- **GIVEN** 조건 `ha_recovery`인 규칙이 있다
- **WHEN** `web`이 `n2`로 복구된다
- **THEN** `n2`가 `HA recovery of web VM web is back on node n2`라는 글로 이벤트를 보낸다

#### Scenario: 규칙의 범위 밖

- **WHEN** 규칙이 다른 VM이나 다른 노드만 고른다
- **THEN** 보내지 않는다

### Requirement: CLI는 준 HA 값만 바꾸고 HA를 끄면 정책을 없앤다

CLI는 `orbivisorctl vm create`와 `vm set`에서 `--ha-state`·`--ha-group`·`--max-restart`·`--max-relocate`·`--ha-priority`·`--guest-watch`·`--guest-watch-mode`·`--no-guest-watch`로 준
값만 지금 정책에 덮어 보내고, `vm set --no-ha`면 정책 전체를 `false`로 바꿔야 한다(SHALL).

#### Scenario: 값 하나를 바꾼다

- **GIVEN** `web`의 정책에 그룹 `rack`과 `priority: 80`이 있다
- **WHEN** `vm set web --max-restart 2`를 부른다
- **THEN** 보내는 정책은 `max_restart`만 2로 바뀌고 나머지는 그대로다
- **AND** `--ha-group ""`는 그룹에서 뺀다

#### Scenario: `--ha`만 준다

- **WHEN** `vm set web --ha`를 부른다
- **THEN** 정책이 없으면 `true`(기본 정책), `ignored`면 `started`로 바꾸고 나머지 값은 그대로 보낸다

#### Scenario: `--no-ha`로 끈다

- **WHEN** `vm set web --no-ha`를 부른다
- **THEN** `ha: false`를 보내 우선순위와 그룹도 사라진다(전용 API의 끄기는 `ignored`로 남긴다)
- **AND** `--no-ha`는 다른 HA 옵션과 함께 쓸 수 없다

#### Scenario: 목록

- **WHEN** `vm list`를 부른다
- **THEN** HA 열은 정책 객체가 있으면 `state` 이름, 없으면 `true`나 `false`다

#### Scenario: 감시 시간과 모드를 따로 지정한다

- **WHEN** `vm set`에서 `app` 감시의 기한만 `--guest-watch 90`으로 바꾼다
- **THEN** 모드는 `app`이고 기한은 90초다
- **AND** `--guest-watch-mode app`만 주면 기존 기한을 그대로 쓰고 기한이 없으면 기본값을 따른다

### Requirement: 웹 VM 목록은 HA 보호 상태를 보이고 켤 수 없으면 까닭을 보인다

웹 VM 목록은 HA를 꺼짐, 보호 준비 중(`protect_pending`), 보호 중 가운데 하나로 보이고, 모든 노드가 `ha-live-enable`을 알 때 `vm.config` 권한이 있는
사용자에게 HA 스위치를 보여야 한다(SHALL).

#### Scenario: 상태

- **GIVEN** HA가 켜진 VM의 `status.ha.protect_pending`이 있다
- **WHEN** 목록을 연다
- **THEN** "보호 준비 중"으로 보이고, 노드가 표를 지우면 보호 중으로 바뀐다

#### Scenario: 켤 수 없다

- **WHEN** VM이 템플릿이거나, 강제 차단이 꺼진 노드에 있거나, 노드 로컬 풀의 ISO를 넣었다
- **THEN** 스위치가 잠기고 까닭이 보인다
- **AND** 이미 켜진 HA를 끄는 것은 막지 않는다

#### Scenario: 옛 노드가 남았다

- **WHEN** `ha-live-enable`을 알리지 않은 노드가 있다
- **THEN** 목록에 스위치가 없다
- **AND** 노드를 읽을 권한이 없는 사용자에게는 스위치를 보이고 서버가 판단한다

#### Scenario: 복제 대상이 없는 로컬 디스크의 경고

- **GIVEN** 볼륨과 풀 목록을 읽었고 템플릿도 이중화 VM도 아닌 VM의 첫 로컬 디스크에 복제 대상이 없다
- **WHEN** 목록에서 HA 칸을 본다
- **THEN** HA가 보호 중이거나 보호 준비 중이면 경고 아이콘과 화면 읽기용 경고를 보인다
- **AND** HA가 꺼져 있으면 아이콘 없이 켤 수 있는 스위치 칸의 `title`에만 경고를 남기며, 켜기를 막은 경우에는 차단 사유를 우선한다
- **AND** HA가 꺼져 있고 스위치가 없으면 복제 경고가 없으며, `holdsFt`가 참이면 HA 상태와 무관하게 복제 경고를 만들지 않는다

#### Scenario: 끄기와 여러 대

- **WHEN** 스위치로 HA를 끄거나 여러 VM을 골라 켜고 끈다
- **THEN** 끄기는 확인 창을 거치고, 여러 대에서는 이미 그 상태인 VM을 까닭과 함께 뺀다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 전용 API는 정책을 지키며 HA를 켜고 끈다 | `crates/orbivisor-api/src/vms.rs::set_vm_ha` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/vms.rs::check_ha_capacity` | `crates/orbivisor-api/tests/vms.rs::ha_turned_on_for_a_running_vm_stays_pending_until_the_node_confirms` | 시험 |
| 켜진 VM에서 켠 HA는 노드가 맡을 때까지 보호하지 않는다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/ha.rs::protected` `crates/orbivisor-reconciler/src/worker.rs::fencing_ready` | `crates/orbivisor-api/tests/vms.rs::ha_turned_on_for_a_running_vm_stays_pending_until_the_node_confirms` `crates/orbivisor-api/src/ha.rs::unconfirmed_ha_vms_are_not_recovered` | 시험 |
| 켜진 VM의 HA는 모든 노드가 기능을 알릴 때만 켠다 | `crates/orbivisor-api/src/vms.rs::set_vm_ha` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-types/src/node.rs::HA_LIVE_ENABLE` `web/src/vms/form/useVmEdit.tsx` | `crates/orbivisor-api/tests/vms.rs::ha_vms_need_an_ha_capable_node` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` `web/src/vms/VmFormPage.test.tsx` | 시험 |
| HA VM은 강제 차단이 켜진 노드에서만 돈다 | `crates/orbivisor-api/src/vms.rs::check_ha_capable` `crates/orbivisor-types/src/node.rs::ha_capable` `crates/orbivisor-reconciler/src/worker.rs::ha_blocked` `crates/orbivisor-reconciler/src/worker.rs::attach_ha` `crates/orbivisor-api/src/vms.rs::check_not_witness` | `crates/orbivisor-api/tests/vms.rs::ha_vms_need_an_ha_capable_node` `crates/orbivisor-reconciler/tests/ha.rs::ha_vm_does_not_start_on_a_node_without_fencing` `crates/orbivisor-reconciler/tests/ha.rs::running_ha_vm_on_a_node_without_fencing_is_left_running` `crates/orbivisor-api/tests/vms.rs::a_witness_cannot_hold_vms` | 시험 |
| HA 정책은 범위 안의 값만 받고 모든 노드가 알 때만 저장한다 | `crates/orbivisor-types/src/vm.rs::VmHa` `crates/orbivisor-types/src/vm.rs::uses_fast_ha` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-types/src/node.rs::HA_PLACEMENT` | `crates/orbivisor-api/tests/vms.rs::priority_and_guest_watch_wait_for_all_nodes` `crates/orbivisor-types/src/vm.rs::validate_checks_ha_counts` `crates/orbivisor-types/src/vm.rs::validate_checks_priority_and_guest_watch` | 시험 |
| HA VM을 켤 때 복구용 자리를 남긴다 | `crates/orbivisor-api/src/scheduler.rs::ha_capacity` `crates/orbivisor-api/src/scheduler.rs::ha_room` `crates/orbivisor-api/src/vms.rs::check_ha_capacity` `crates/orbivisor-api/src/vms.rs::ha_capacity_error` `crates/orbivisor-api/src/placement.rs::ft_secondary` `crates/orbivisor-api/src/placement.rs::Load` `crates/orbivisor-api/src/scheduler.rs::vm_small_mib` `crates/orbivisor-types/src/hotplug.rs::allocated_memory_mib` | `crates/orbivisor-api/tests/vms.rs::ha_vms_start_only_within_the_ha_reserve` `crates/orbivisor-api/src/scheduler.rs::ha_capacity_reserves_the_largest_nodes_or_a_percentage` `crates/orbivisor-api/src/scheduler.rs::ha_capacity_counts_ha_vms_leaving_maintenance_or_shutting_down_nodes` `crates/orbivisor-api/src/placement.rs::the_secondary_takes_its_place` `crates/orbivisor-api/src/scheduler.rs::ha_reserve_counts_allocatable_memory_under_limits` | 시험 |
| 복구 설정은 정한 범위에서만 바뀐다 | `crates/orbivisor-api/src/settings.rs` `crates/orbivisor-types/src/settings.rs::ha_start_concurrency` `crates/orbivisorctl/src/cli.rs::ha_reserve_value` | `crates/orbivisor-api/tests/settings.rs::ha_reserve_and_start_concurrency_are_checked_and_wait_for_the_feature` `crates/orbivisorctl/src/cli.rs::settings_set_body_maps_known_keys` | 시험 |
| 노드는 프로필에서 강제 차단 시간과 복구 시간을 정해 알린다 | `crates/orbivisor-types/src/node.rs::HaProfile` `crates/orbivisor-types/src/node.rs::from_times` `crates/orbivisord/src/config.rs::node_ha` `crates/orbivisord/src/config.rs::renew_interval` `crates/orbivisord/src/config.rs::node_profile` | `crates/orbivisord/src/config.rs::ha_profiles_set_the_times_and_explicit_values_win` `crates/orbivisord/src/config.rs::the_default_ha_profile_follows_the_link_count` `crates/orbivisord/src/config.rs::ha_section_sets_fencing_and_recover_after` `crates/orbivisord/src/config.rs::renew_interval_is_a_tenth_of_fence_after_within_bounds` | 시험 |
| 잘못된 강제 차단 설정으로는 시작하지 않는다 | `crates/orbivisord/src/config.rs::ha_warnings` `crates/orbivisord/src/config.rs::MIN_WATCHDOG_TIMEOUT_SECS` | `crates/orbivisord/src/config.rs::ha_section_validates_times` `crates/orbivisord/src/config.rs::ha_warnings_flag_fast_fencing_without_safeguards` | 시험 |
| 리스는 과반수의 리더가 확인하고 노드가 그 상태까지 따라온 갱신으로만 이어진다 | `crates/orbivisor-cluster/src/lease.rs::renew` `crates/orbivisor-cluster/src/cluster.rs::renew_lease` `crates/orbivisor-reconciler/src/ha.rs::renew_loop` | `crates/orbivisor-cluster/tests/lease.rs::isolated_leader_cannot_renew_its_own_lease` `crates/orbivisor-reconciler/src/ha.rs::a_hung_renewal_times_out_after_twice_the_interval` `crates/orbivisor-reconciler/src/ha.rs::fresh_until_fence_after_from_the_last_renewal_sent` `crates/orbivisor-cluster/tests/lease.rs::renewal_waits_until_the_leaders_index_is_applied_here` `crates/orbivisor-cluster/tests/lease.rs::isolated_follower_cannot_renew` | 시험 |
| 리스와 watchdog가 준비된 노드만 HA VM을 켠다 | `crates/orbivisor-reconciler/src/worker.rs::ha_blocked` `crates/orbivisor-reconciler/src/worker.rs::ha_recheck` `crates/orbivisor-reconciler/src/ha.rs::arm` `crates/orbivisord/src/bootstrap.rs::record_raised_ha` `crates/orbivisor-reconciler/src/worker.rs::start_stopped` | `crates/orbivisor-reconciler/tests/ha.rs::ha_vm_waits_for_the_lease_before_starting` `crates/orbivisor-reconciler/tests/ha.rs::ha_vm_does_not_start_when_the_watchdog_cannot_be_opened` `crates/orbivisor-reconciler/tests/ha.rs::ha_vm_reassigned_while_starting_is_not_started` `crates/orbivisor-reconciler/src/ha.rs::arm_waits_until_longer_timings_are_recorded` `crates/orbivisord/src/bootstrap.rs::raised_ha_timings_are_recorded_alone_and_release_the_guard` `crates/orbivisor-reconciler/tests/no_quorum.rs::ha_vm_is_not_restarted_without_recording_starting` | 시험 |
| 리스를 잃은 노드는 자기 HA VM을 끈다 | `crates/orbivisor-reconciler/src/worker.rs::fence` `crates/orbivisor-reconciler/src/ha.rs::HaGuard` `crates/orbivisor-reconciler/src/worker.rs::unassigned` `crates/orbivisor-reconciler/src/worker.rs::paired` `crates/orbivisor-reconciler/src/worker.rs::owns_its_disks` `crates/orbivisor-api/src/ft.rs::in_touch` `crates/orbivisor-api/src/ft.rs::held_back` `crates/orbivisor-reconciler/src/worker.rs::report_running` `crates/orbivisor-reconciler/src/worker.rs::is_secondary` `crates/orbivisor-reconciler/src/reconciler.rs::full_sync` | `crates/orbivisor-reconciler/tests/ha.rs::lost_lease_force_stops_ha_vms_and_restarts_them_when_it_returns` `crates/orbivisor-reconciler/src/ha.rs::without_renewal_stale_starts_counting_from_the_start` `crates/orbivisor-reconciler/tests/ha.rs::ha_vm_moved_away_while_running_stays_running` `crates/orbivisor-reconciler/tests/ha.rs::ha_vm_moved_away_after_the_lease_ended_is_force_stopped` `crates/orbivisor-reconciler/tests/ha.rs::a_stale_lease_does_not_stop_a_protected_vm` `crates/orbivisor-reconciler/tests/ha.rs::a_node_with_only_ft_guests_is_not_rebooted` `crates/orbivisor-reconciler/tests/ha.rs::a_lost_pair_is_fenced_like_an_ordinary_ha_vm` `crates/orbivisor-reconciler/tests/ha.rs::a_held_back_guest_with_its_own_disks_keeps_running` | 시험 |
| 리스 없이 HA VM이 돌면 watchdog 쓰다듬기를 멈춘다 | `crates/orbivisor-reconciler/src/ha.rs::ping_loop` `crates/orbivisor-reconciler/src/ha.rs::arm` `crates/orbivisor-reconciler/src/ha.rs::DeviceWatchdog` | `crates/orbivisor-reconciler/src/ha.rs::pings_only_while_fresh_or_without_running_ha_vms` `crates/orbivisor-reconciler/src/ha.rs::the_watchdog_thread_pings_while_the_runtime_is_blocked` | 시험 |
| 도는 HA VM을 두고 멈춘 노드는 watchdog를 멈추지 않는다 | `crates/orbivisor-reconciler/src/ha.rs::close` | `crates/orbivisor-reconciler/src/ha.rs::close_stops_the_watchdog_without_running_ha_vms` `crates/orbivisor-reconciler/src/ha.rs::close_leaves_the_watchdog_running_with_running_ha_vms` `crates/orbivisor-reconciler/tests/ha.rs::shutdown_keeps_running_ha_vms_armed` | 시험 |
| sanlock의 wdmd가 도는 노드는 wdmd로 watchdog를 나눠 쓴다 | `crates/orbivisord/src/config.rs::resolve_wdmd` `crates/orbivisor-types/src/node.rs::WdmdTimes` `crates/orbivisor-reconciler/src/wdmd.rs::WdmdWatchdog` `crates/orbivisord/src/notify.rs::take_wdmd` `crates/orbivisor-reconciler/src/wdmd.rs::inherit` `crates/orbivisor-reconciler/src/reconciler.rs::claim_watchdog` `crates/orbivisor-reconciler/src/worker.rs::needs_fencing` `crates/orbivisor-reconciler/src/worker.rs::is_secondary` | `crates/orbivisord/src/config.rs::wdmd_times_lengthen_recover_after` `crates/orbivisor-reconciler/src/wdmd.rs::the_expiry_is_at_least_two_test_intervals` `crates/orbivisor-reconciler/tests/ha.rs::an_inherited_watchdog_is_taken_over_without_ha_vms` `crates/orbivisor-reconciler/tests/ha.rs::an_inherited_watchdog_is_not_taken_over_with_an_unknown_ha_vm` | 시험 |
| 리더는 노드가 스스로 껐을 시간이 지난 뒤에 복구한다 | `crates/orbivisor-api/src/ha.rs::tick` `crates/orbivisor-api/src/ha.rs::dead` `crates/orbivisor-api/src/ha.rs::base_at` `crates/orbivisor-api/src/ha.rs::protected` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-api/tests/ha.rs::leaves_vms_of_a_node_whose_lease_is_alive` `crates/orbivisor-api/tests/ha.rs::a_node_is_not_fenced_before_recover_after_from_becoming_leader` `crates/orbivisor-api/tests/ha.rs::powers_off_a_node_past_fence_after_once_and_recovers_without_waiting` `crates/orbivisor-api/tests/restore_hold.rs::hold_blocks_ha_restart` `crates/orbivisor-api/src/ha.rs::ha_leaves_ft_vms_alone` | 시험 (실기 미확인) |
| 켜기로 된 HA VM을 우선순위 차례로 옮긴다 | `crates/orbivisor-api/src/ha.rs::recoverable` `crates/orbivisor-api/src/ha.rs::recovery_order` | `crates/orbivisor-api/tests/ha.rs::recovers_higher_priority_vms_first_then_by_name` `crates/orbivisor-api/tests/ha.rs::recovers_ha_vms_of_a_failed_node_in_name_order` `crates/orbivisor-api/tests/ha.rs::a_stopped_ha_vm_moves_without_starting_and_an_ignored_one_stays` `crates/orbivisor-api/tests/ha.rs::a_frozen_offline_node_is_not_recovered_until_unfrozen` | 시험 |
| 살아 있고 VM을 돌릴 수 있는 노드로만 복구한다 | `crates/orbivisor-api/src/ha.rs::ready` `crates/orbivisor-api/src/ha.rs::may_receive` `crates/orbivisor-api/src/ha.rs::recovery_pick` `crates/orbivisor-api/src/ha.rs::tpm_copies` `crates/orbivisor-api/src/ha.rs::pick_by` `crates/orbivisor-api/src/ha.rs::count_move` | `crates/orbivisor-api/tests/ha.rs::does_not_recover_to_a_node_that_died_too` `crates/orbivisor-api/src/ha.rs::a_tpm_vm_is_recovered_only_on_a_node_with_a_current_copy` `crates/orbivisor-api/src/scheduler.rs::ha_recovery_picks_only_nodes_that_can_run_the_cpu` `crates/orbivisor-api/tests/ha.rs::recovery_avoids_a_node_failing_a_storage_check` `crates/orbivisor-api/tests/ha.rs::a_hard_rule_blocks_recovery_unless_it_may_be_violated` `crates/orbivisor-api/tests/ha.rs::anti_affinity_recovers_two_vms_to_different_nodes` `crates/orbivisor-api/tests/ha.rs::affinity_recovers_two_vms_to_the_same_node` `crates/orbivisor-api/tests/ha.rs::recovers_ha_vms_of_a_failed_node_in_name_order` | 시험 |
| 놓을 곳이 없는 HA VM은 까닭을 남기고 기다린다 | `crates/orbivisor-api/src/ha.rs::placed` `crates/orbivisor-api/src/ha.rs::pick_error` `crates/orbivisor-api/src/ha.rs::pick` `crates/orbivisor-types/src/firmware.rs::tpm_unavailable` | `crates/orbivisor-api/tests/ha.rs::records_the_error_once_when_no_node_can_take_the_vm` `crates/orbivisor-api/tests/gpu_moves.rs::ha_waits_for_gpu_room_and_recovers_on_another_gpu_node` | 시험 |
| 장애 전에 고른 대상이 아직 맞으면 그대로 쓴다 | `crates/orbivisor-api/src/ha.rs::plan` `crates/orbivisor-api/src/ha.rs::Plans` `crates/orbivisor-api/src/ha.rs::recover_vm` | `crates/orbivisor-api/tests/ha.rs::recovers_to_the_target_chosen_before_the_failure` `crates/orbivisor-api/tests/ha.rs::a_planned_target_in_maintenance_is_picked_again` `crates/orbivisor-api/src/ha.rs::plans_are_made_again_after_plan_every_and_not_used_when_old` | 시험 |
| 한 노드에 몰리는 시작을 나눈다 | `crates/orbivisor-api/src/ha.rs::Starting` `crates/orbivisor-api/src/ha.rs::HA_START_TIMEOUT` | `crates/orbivisor-api/tests/ha.rs::starts_at_most_the_concurrency_limit_on_one_target_node` `crates/orbivisor-api/src/ha.rs::starting_vms_leave_when_running_moved_stopped_gone_or_timed_out` | 시험 |
| 옮긴 VM의 남은 Task를 끝내고 기록을 남긴다 | `crates/orbivisor-api/src/ha.rs::recover_vm` `crates/orbivisor-api/src/ha.rs::finish` `crates/orbivisor-api/src/ha.rs::fail_task` `crates/orbivisor-api/src/tasks.rs::execute` | `crates/orbivisor-api/tests/ha.rs::fails_a_task_of_the_failed_node_created_before_the_spec_write` `crates/orbivisor-api/tests/ha.rs::the_task_runner_does_not_run_a_record_task` `crates/orbivisor-api/tests/ha.rs::recovers_ha_vms_of_a_failed_node_in_name_order` | 시험 |
| 복구하는 동안 죽은 노드의 리스 갱신을 거절한다 | `crates/orbivisor-api/src/ha.rs::Fence` `crates/orbivisor-api/src/ha.rs::settled` `crates/orbivisor-api/src/ha.rs::settled_by_term` `crates/orbivisor-cluster/src/lease.rs::begin_fence` | `crates/orbivisor-cluster/tests/lease.rs::fenced_node_is_rejected_until_the_mark_is_cleared` `crates/orbivisor-api/tests/ha.rs::holds_the_fence_until_an_unknown_write_settles` `crates/orbivisor-api/tests/ha.rs::finishes_a_spec_write_settled_by_a_new_term` | 시험 |
| 크래시한 HA VM은 같은 노드에서 먼저 다시 켠다 | `crates/orbivisor-reconciler/src/worker.rs::record_crash` `crates/orbivisor-reconciler/src/worker.rs::ha_restarts` `crates/orbivisor-reconciler/src/backoff.rs::record_first_free` `crates/orbivisor-reconciler/src/worker.rs::record_failure` | `crates/orbivisor-reconciler/tests/ha.rs::first_crash_of_an_ha_vm_restarts_at_once` `crates/orbivisor-reconciler/tests/ha.rs::ha_vm_crashing_past_max_restart_asks_to_be_relocated` `crates/orbivisor-reconciler/tests/ha.rs::with_an_old_node_ha_vm_crashes_follow_the_restart_policy` `crates/orbivisor-reconciler/tests/ha.rs::max_restart_zero_asks_to_be_relocated_on_the_first_crash` | 시험 |
| 거듭 실패한 VM은 정한 횟수까지만 다른 노드로 옮긴다 | `crates/orbivisor-api/src/ha.rs::relocate_vm` `crates/orbivisor-api/src/ha.rs::give_up` `crates/orbivisor-api/src/ha.rs::RELOCATE_WINDOW` | `crates/orbivisor-api/tests/ha.rs::relocates_a_vm_that_failed_too_often_then_gives_up` `crates/orbivisor-api/tests/ha.rs::relocations_outside_the_window_are_dropped` `crates/orbivisor-reconciler/tests/ha.rs::restarting_clears_the_relocation_request_and_the_ha_error` | 시험 |
| 게스트 감시는 답하다 멈춘 게스트를 다시 켠다 | `crates/orbivisor-reconciler/src/worker.rs::guest_hung` `crates/orbivisor-reconciler/src/worker.rs::restart_hung` `crates/orbivisor-reconciler/src/worker.rs::app_failed` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-qemu/src/qga.rs::health` `crates/orbivisor-reconciler/src/worker.rs::end_pair` `crates/orbivisor-reconciler/src/worker.rs::owns` `crates/orbivisor-types/src/ft.rs::owner` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-reconciler/tests/ha.rs::hung_guest_is_restarted_and_counted_as_a_crash` `crates/orbivisor-reconciler/tests/ha.rs::guest_agents_that_never_answered_are_not_watched` `crates/orbivisor-reconciler/tests/ha.rs::paused_time_does_not_count_against_the_guest` `crates/orbivisor-reconciler/tests/ha.rs::a_rebooting_guest_is_not_watched_until_its_agent_answers_again` `crates/orbivisor-reconciler/tests/ha.rs::a_failing_app_restarts_the_vm_once_until_it_is_healthy_again` `crates/orbivisor-api/tests/vms.rs::guest_watch_app_waits_for_all_nodes` `crates/orbivisor-reconciler/tests/ha.rs::unknown_or_short_app_failures_do_not_restart` `crates/orbivisor-reconciler/tests/ha.rs::a_slow_health_check_neither_restarts_nor_blocks_the_worker` `crates/orbivisor-reconciler/tests/ha.rs::a_guest_busy_freezing_is_not_hung` `crates/orbivisor-reconciler/tests/ha.rs::a_hung_protected_guest_is_unpaired_before_its_restart` | 시험 |
| 게스트 감시는 멈춘 VM에서만 켜고 끈다 | `crates/orbivisor-api/src/vms.rs::write_spec` | `crates/orbivisor-api/tests/vms.rs::guest_watch_is_turned_on_or_off_only_while_stopped` | 시험 |
| 복구가 끝나면 경보로 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::on_task` `crates/orbivisor-types/src/alert.rs::HaRecovery` | — | 코드 |
| CLI는 준 HA 값만 바꾸고 HA를 끄면 정책을 없앤다 | `crates/orbivisorctl/src/cli.rs::ha_set` `crates/orbivisorctl/src/cli.rs::HaPolicy` `crates/orbivisorctl/src/cli.rs::ha_cell` | `crates/orbivisorctl/src/cli.rs::parses_vm_ha_commands` `crates/orbivisorctl/src/cli.rs::ha_values_keep_the_old_shape_unless_a_policy_is_given` `crates/orbivisorctl/src/cli.rs::priority_and_guest_watch_flags_change_the_policy` | 시험 |
| 웹 VM 목록은 HA 보호 상태를 보이고 켤 수 없으면 까닭을 보인다 | `web/src/vms/HaCell.tsx::HaCell` `web/src/vms/VmListPage.tsx::VmListPage` `web/src/vms/haList.ts::haCaution` `web/src/vms/ft/model.ts::holdsFt` `web/src/vms/haList.ts::haProtection` `web/src/vms/haList.ts::haBlock` `web/src/vms/haList.ts::haToggleReady` `web/src/vms/bulk.ts::bulkReason` | `web/src/vms/haList.test.ts` `web/src/vms/VmListPage.test.tsx` | 시험 |

## 확인 메모

- **이번 증분** — 계획 177의 이중화 판정과 디스크 합치기는 `vm-ft`가 맡는다. `crates/orbivisor-api/src/ha.rs::fail_back`에서는 이중화 설정이 남은 VM을 원래 노드로 자동 복귀시키지 않는다.

- **계보**: 계획 23(리스와 자기 강제 차단), 24(리더의 복구), 51(빠른 HA: 프로필·우선순위·미리 고른 대상·동시 시작·예약·게스트 감시), 109(실험실
  장애 주입, wdmd), 117(경우 표, 링크 수에 따른 기본 프로필), 135(켜진 VM에서 HA 켜기), 158(앱 감시), 159(wdmd 연결 인수). 계획 문서는 통독하지 않고 상태 줄, 실행 후 기록,
  실험실 확인만 찾아 읽었다.
- **실기 확인**(문서의 기록이며 다시 재지 않았다):
  - 망 210초 끊김에서 자기 강제 차단 12초대, 다른 노드에서 켜짐 92초대(wdmd, `recover_after_secs` 92) — `docs/reliability.md`
  - 계획 159 이전의 실험에서는 wdmd 노드의 orbivisord를 강제로 죽인 뒤 88.5초에 노드가 재시작됐다 — 같은 문서
  - 도는 VM의 HA를 `POST /vms/{key}/ha`로 켜고 노드가 표를 지우는 것 — 계획 135
  - 실제 장비로 확인되지 않은 것: BMC가 없어 전원 끄기 뒤의 이른 복구를 확인하지 않았다(`docs/reliability.md`의 "한계"). CI의 `ha-it`은 `process`
    방식만 돈다.
- **문서와 코드의 차이**:
  - `docs/guide/ha.md`는 wdmd를 거치는 `safe`의 복구 시간을 112초로 적은 곳이 둘, 122초로 적은 곳이 하나다. 코드의 셈은 30 + 30 + 60 + 2 = 122초다.
    `crates/orbivisor-types/src/node.rs::from_times`, `crates/orbivisor-types/src/node.rs::WdmdTimes`
  - `docs/guide/ha.md`는 `recover_after_secs`의 기본을 22초(`process` 12초, wdmd 92초)로 적은 곳이 여럿이다. 이것은 `fast`의 값이고, 링크가 하나인
    노드의 기본은 `safe`라 62초(32초, 122초)다. `crates/orbivisord/src/config.rs::node_ha`
  - `docs/guide/ha.md`의 CLI 예는 `vm list`의 HA 열을 `true/false`로 적었다. 정책 객체가 있으면 `state` 이름이 나온다.
    `crates/orbivisorctl/src/cli.rs::ha_cell`
  - `docs/guide/ha.md`의 웹 설명은 실행 중이고 HA가 꺼진 VM이면 켜기를 막는다고 적었다. 모든 노드가 `ha-live-enable`을 알면 켤 수 있다.
    `web/src/vms/form/useVmEdit.tsx`
  - `docs/superpowers/specs/2026-11-02-ha-fencing-witness-design.md`는 여유를 5초(기본 65초), 받을 노드의 리스 조건을 `recover_after`로 적었다. 코드의
    여유는 2초이고 받을 노드는 `fence_after_secs`로 본다. `crates/orbivisor-types/src/node.rs::from_times`, `crates/orbivisor-api/src/ha.rs::ready`
  - HA 용량 예약의 용량에서 호스트 예약을 먼저 빼는 것은 대장 `D-4`와 같은 사실이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 가운데 코드로만 보았거나 단언을 찾지 못한 것):
  - "멈춘 게스트가 이중화 중이다"의 `seeding`과 해제 후 소유권 변경. 시험은 `protected` 상태에서 해제 요청이 거절되면 재시작하지 않는지 확인한다.
  - "이중화로 보호된 VM이나 보조만 실행 중이다"와 실행 목록의 VM 기록을 읽지 못한 경우. 연결 인수 시험은 일반 HA VM의 실행 여부와 개별 조회가 불확실한 경우를 본다.
  - "다른 노드에 배정된 VM의 보조를 발견한다"의 전체 동기화 경고 제외. `unassigned`에서 실행 중인 HA VM으로 이미 보고한 QEMU를 다루는 절차와 구분한다.
  - "다른 VM의 이중화 보조가 복구용 자리를 쓴다"의 `hugepages`와 한도를 함께 적용한 `used_mib`, 주와 겹치거나 복구할 수 없는 보조의 제외. 시험은 한도가 없는 예약 합과 `hugepages` 보조의 메모리 몫을 따로 확인한다.
  - 앱 감시의 기본 간격 30초와 실제 60초 대기는 코드로 확인했다. 재시작 시험은 짧은 기한을 사용한다.
  - 노드가 확인한다의 표가 사라진 뒤의 복구까지 이은 흐름(함수 단위로는 `unconfirmed_ha_vms_are_not_recovered`가 단언한다)
  - 전용 API로 켤 때의 409 `ha_unsupported`와 `ha_capacity`
  - 켜진 VM의 HA는 모든 노드가 기능을 알릴 때만 켠다의 `rolling_upgrade_from_the_previous_build`: 단언은 앞 판이 `ha-live-enable`을 모를 때만 돈다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 같은 409는 API 시험이 따로 본다
  - 장치가 더 긴 제한 시간을 골랐다, 라이브 마이그레이션 중이다, wdmd의 시간이 길어졌다
  - 적어 둔 wdmd를 쓸 수 없다
  - 건드리지 않는 VM의 라이브 복원·다른 클러스터와 주고받는 VM
  - 어길 수 있는 노드가 여럿이다(시험은 어기고 놓는 것까지만 보고 여럿 가운데 고르는 차례는 보지 않는다)
  - 대상이 상한에 걸렸다의 다시 고르기, 세지 않는 VM
  - `state: stopped`인 VM의 크래시, 켜기 실패와 크래시를 함께 세는 것, 옮길 곳이 없다
  - CLI의 목록, 웹에서 여러 대를 끌 때의 제외 사유, 보호 준비 중 경고와 차단 사유 우선순위, 스위치가 없을 때의 경고. 목록 시험은 한 대의 끄기 확인과 여러 대의 켜기, 복제 경고 글과 스위치 칸의 `title`을 확인한다.
- **다루지 않는 것**:
  - 앞 노드가 쥔 디스크 이미지 잠금이 풀릴 때까지 기다리기 — `vm-power`(HA VM과 HA가 아닌 VM이 같다)
  - 비상 천장과 설정 배율, 예약을 할당 가능 메모리로 세기 — `overcommit`
  - 노드 전원 끄기의 방법·순서·확인 — `node-fencing`. HA 상태 검사와 `restart_elsewhere` — `ha-checks`. 플랩 감지 — `ha-flap`
  - 우선 노드, `restricted`, 되돌아가기(failback)와 그것이 `status.ha.relocations`에 옮기기 한 번으로 드는 것 — `ha-groups`. 노드 그룹 자원에 `ha_reserve` 값을 두고 고치는 것 — `node-groups`. 배치 규칙과 위반 표시 — `placement-rules`
  - N+1 판정과 장애 미리보기 — `ha-simulation`. 유지보수 — `node-maintenance`. 호스트 종료 정책과 얼린 노드 — `host-shutdown`. 자리가 모자랄 때 대기 노드 깨우기 — `dpm`
  - 로컬 디스크 VM을 복제본에서 되살리기와, 규칙을 지키는 노드 가운데서 복제본의 시점을 그룹 우선순위보다 먼저 보는 것 — `local-replication`
  - vTPM 상태 사본을 밀고 받기 — `vm-firmware`. GPU 자리 — `vm-gpus`
  - HA가 아닌 VM의 크래시와 재시작 정책, 고정 노드에서 켜기 — `vm-power`. Task의 종류·목록 표시 — `tasks`. 에이전트 채널 — `guest-agent`
  - 복구 보류의 시작과 끝 — `cluster-restore`. 경보 규칙 — `alert-rules`, 경보 목록 — `alerts`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 거듭 실패한 VM을 옮길 때는 대상 조건이 복구보다 느슨하다. 지금 동작 — 리스가 `recover_after_secs`보다 새로우면 대상이 되고, 전원을
    끄는 중이거나 끈 노드를 빼지 않는다. 의심하는 까닭 — 복구는 `fence_after_secs`로 보고 그런 노드를 뺀다. 이미 자기 HA VM을 끄고 있을 노드로 옮겨
    켜지는 것이 늦어질 수 있다. `crates/orbivisor-api/src/ha.rs::relocate_vm`, `crates/orbivisor-api/src/ha.rs::ready`
  - 결함 의심: 미리 고른 대상을 쓸 때 vTPM 상태 사본이 아직 그 노드에 있는지 다시 보지 않는다. 지금 동작 — 자리, 규칙, 동시 시작 상한만 다시 본다.
    의심하는 까닭 — 리더는 노드가 끊긴 뒤에도 복구 전까지 10초마다 다시 고르므로 보통은 맞지만, 다른 노드를 복구하느라 고르기를 쉬었거나, 전원 끄기를
    확인해 일찍 복구하거나, TPM 상태를 가진 다른 노드가 함께 끊긴 때는 사본이 없는 노드로 옮길 수 있다. 그때 대상 노드가 새 TPM으로 켜지 않는 것은
    `vm-firmware`의 규칙이다. `crates/orbivisor-api/src/ha.rs::recover_vm`, `crates/orbivisor-api/src/ha.rs::tpm_copies`
  - 결함 의심: `ha_recovery` 경보가 VM이 켜지기 전에 "is back on node"라고 알린다. 지금 동작 — 배정을 바꾼 직후 만든 기록 Task를 보고 보내며
    `state: stopped`라 켜지 않는 VM에도 같은 글이다. 의심하는 까닭 — 대상 노드에서 켜지지 못해도 복구됐다고 읽힌다.
    `crates/orbivisor-api/src/alerts/engine.rs::on_task`, `crates/orbivisor-api/src/ha.rs::finish`
  - 의문: 거듭 실패해 옮긴 VM과 포기한 VM은 기록 Task `vm-ha-recover`도 `ha_recovery` 경보도 남기지 않는다. 지금 동작 — `status.ha`와 `last_error`에만
    남는다. 의심하는 까닭 — 포기하면 VM이 꺼진 채 남는데 알림이 없고, 설계 문서도 알릴지 말지를 적지 않았다.
    `crates/orbivisor-api/src/ha.rs::relocate_vm`, `crates/orbivisor-api/src/ha.rs::give_up`
