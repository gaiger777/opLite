# guest-agent

> 기준 main `439f0bb0` (2026-12-31) · 도메인 compute · 계보 계획 59, 96, 158, 160, 199 · 안내서 `docs/guide/vms.md#게스트-에이전트`

## Purpose

게스트 에이전트는 VM 안에서 도는 `qemu-ga`나 Orbivisor 에이전트에 말을 걸어 게스트의 OS·주소·파일 시스템·지표를 읽고, 게스트 비밀번호를
바꾸고, 게스트를 안에서부터 끈다. VM을 들여다보거나 접속이 막힌 게스트를 되살리려는 운영자가 API·CLI·웹으로 쓰며, 에이전트가 답하지 않아도 VM
운영은 이어진다.

## Requirements

### Requirement: 게스트 정보 읽기는 상태와 정보로 답한다

API는 VM을 읽을 수 있는 사용자의 `GET /vms/{key}/guest`에, 에이전트가 답했는지와 상관없이 200으로 `state`(`answered`·`no_agent`·
`not_running`·`unreachable`·`unsupported`)와 있으면 `info`를 답해야 한다(SHALL).

#### Scenario: 에이전트가 답한 VM

- **GIVEN** 도는 VM `agent`의 게스트 정보를 노드가 모아 두었다
- **WHEN** 읽기 권한만 있는 사용자가 `GET /vms/agent/guest`를 부른다
- **THEN** 200이고 `state`는 `answered`, `info`에 `collected_at`과 에이전트가 알린 칸이 있다

#### Scenario: 꺼진 VM

- **WHEN** 돌지 않는 VM의 게스트 정보를 읽는다
- **THEN** 200이고 `state`는 `not_running`, `info`는 없다

#### Scenario: 끄는 중이거나 켜는 중인 VM

- **GIVEN** 에이전트가 답한 VM이다
- **WHEN** `status.phase`가 `stopping`일 때와 `starting`일 때 읽는다
- **THEN** `stopping`이면 도는 VM으로 보아 `answered`이고, `starting`이면 `not_running`이다

#### Scenario: 없는 VM

- **WHEN** 관리자가 없는 VM의 게스트 정보를 읽는다
- **THEN** 404다

#### Scenario: 잘못된 질의

- **WHEN** `GET /vms/agent/guest?refresh=maybe`를 부른다
- **THEN** 400이다

### Requirement: 에이전트 채널이 있는 VM만 묻는다

API와 노드는 스펙에 `guest_agent`도 `ha.guest_watch`도 없는 도는 VM의 게스트 정보를 게스트에 묻지 않고 `no_agent`로 답해야 한다(SHALL).

#### Scenario: 채널이 없는 VM

- **GIVEN** 도는 VM의 스펙에 `guest_agent`도 `ha.guest_watch`도 없다
- **WHEN** 게스트 정보를 읽는다
- **THEN** `state`는 `no_agent`이고, 노드는 그 VM의 에이전트에 한 번도 묻지 않는다

#### Scenario: 게스트 감시만 켠 VM

- **GIVEN** `guest_agent`는 없고 `ha.guest_watch`만 있다
- **WHEN** VM을 켠다
- **THEN** 에이전트 채널이 달리고 노드가 게스트 정보를 모은다

### Requirement: 게스트 에이전트를 켜고 끄면 채널은 다음에 켤 때 바뀐다

API는 도는 VM의 `guest_agent`를 켜거나 꺼서 에이전트 채널이 도는 QEMU와 달라지면 다시 켤 때까지 `status.hardware.pending`에 `guest_agent`를
남기고, `freeze_fs`와 `shutdown`만 바뀌면 보류 없이 받아야 한다(SHALL).

#### Scenario: 도는 VM에서 켠다

- **GIVEN** `guest_agent`가 없는 도는 VM `web`이다
- **WHEN** 스펙의 `guest_agent`를 `{}`로 바꾼다
- **THEN** 200이고 Task가 끝나면 `status.hardware.pending`에 `guest_agent`가 있다

#### Scenario: 얼리기와 끄는 방법만 바꾼다

- **GIVEN** `guest_agent`가 `{}`인 도는 VM이다
- **WHEN** `{"freeze_fs": false, "shutdown": "acpi"}`로 바꾼다
- **THEN** 200이고 새 보류가 없으며, 다음에 끌 때부터 ACPI를 쓴다

#### Scenario: 기본값

- **WHEN** `guest_agent`를 `{}`로 적는다
- **THEN** `freeze_fs`는 참, `shutdown`은 `agent`로 보고, 기본값인 칸은 스펙에 남기지 않아 다시 읽어도 `{}`다

#### Scenario: 게스트 감시가 이미 채널을 달았다

- **GIVEN** `ha.guest_watch`를 켠 채 켜서 채널이 있는 VM이다
- **WHEN** `guest_agent`를 켜거나 끈다
- **THEN** 채널이 그대로이므로 `guest_agent` 보류가 생기지 않는다

#### Scenario: CLI로 켜고 끈다

- **WHEN** `guest_agent`가 `{"freeze_fs": false}`인 VM에 `orbivisorctl vm set web --guest-agent on`을 부른다
- **THEN** 있던 설정을 그대로 둔다
- **AND** 에이전트가 없는 VM에 `--agent-freeze off`만 주면 `the VM has no guest agent; add --guest-agent on`으로 끝난다
- **AND** `--guest-agent off`와 `--agent-freeze`나 `--agent-shutdown`을 함께 주면 요청을 보내지 않고 오류로 끝난다

### Requirement: 노드는 도는 VM의 게스트 정보를 60초마다 모은다

노드는 채널이 있고 실행 중인 VM의 에이전트에 60초마다 물어 답을 노드 메모리에 두고, 답이 없으면 앞서 모은 정보를 그대로 두며, 새 QEMU로
켜지면 바로 물어야 한다(SHALL).

#### Scenario: 모아 둔 정보로 답한다

- **GIVEN** 노드가 20초 전에 게스트 정보를 모았다
- **WHEN** `refresh` 없이 게스트 정보를 읽는다
- **THEN** 게스트에 새로 묻지 않고 20초 전의 `collected_at`이 든 정보로 답한다

#### Scenario: 에이전트가 잠시 답하지 않는다

- **GIVEN** 앞서 한 번 답한 VM이다
- **WHEN** 다음 수집에 에이전트가 답하지 않는다
- **THEN** 앞 정보가 남고 `state`는 `answered`다

#### Scenario: 아직 한 번도 답하지 않았다

- **GIVEN** 채널은 있지만 게스트에 에이전트가 깔려 있지 않다
- **WHEN** 게스트 정보를 읽는다
- **THEN** `state`는 `no_agent`다

#### Scenario: 앱 건강 검사와 수집 주기가 겹친다

- **WHEN** 앱 감시 호출이 끝나기 전에 게스트 정보와 GPU 수집 시점이 된다
- **THEN** 두 수집을 모두 뒤로 미뤄 건강 검사와 겹치지 않게 한다

### Requirement: 꺼지거나 떠난 VM의 정보는 지운다

노드는 VM의 QEMU가 끝나거나, 새 QEMU로 바뀌거나, VM이 노드를 떠나거나, 채널이 없어지면 모아 둔 게스트 정보를 지워야 한다(SHALL).

#### Scenario: 껐다 켠 VM

- **GIVEN** 주소 `10.0.2.15`를 모아 둔 VM을 껐다 켰다
- **WHEN** 새 게스트의 에이전트가 아직 답하지 않은 동안 정보를 읽는다
- **THEN** 켜기 전의 주소를 보이지 않고 `state`는 `no_agent`다

### Requirement: 새로 묻기는 VM마다 5초에 한 번이다

노드는 `refresh=true`인 읽기에 게스트에 바로 물어 답하되, 그 VM에 마지막으로 새로 물은 지 5초가 지나지 않았으면 모아 둔 정보로 답해야
한다(SHALL).

#### Scenario: 잇달아 새로 읽는다

- **WHEN** 같은 VM에 `GET /vms/{key}/guest?refresh=true`를 1초 사이로 두 번 부른다
- **THEN** 게스트에는 한 번만 묻고 두 번째는 첫 번째가 모은 정보로 답한다

#### Scenario: 새로 묻기가 실패한다

- **GIVEN** 앞서 모은 정보가 있다
- **WHEN** `refresh=true`로 물었는데 에이전트가 답하지 않는다
- **THEN** 앞 정보로 `answered`를 답하고, 실패한 물음도 5초 제한에 센다

### Requirement: 다른 노드에서 도는 VM은 그 노드에 묻는다

API는 VM이 다른 노드에서 돌면 노드 사이 통신으로 그 노드에 묻고, 노드가 offline이거나 3초(`refresh=true`면 25초) 안에 답하지 않으면
`unreachable`로, 그 노드가 이 물음을 모르면 `unsupported`로 답해야 한다(SHALL).

#### Scenario: VM이 도는 노드가 죽었다

- **GIVEN** 채널이 있는 VM이 노드 `n2`에서 돌고 `n2`는 offline이다
- **WHEN** 노드 `n1`에 게스트 정보를 읽는다
- **THEN** 200이고 `state`는 `unreachable`이다

#### Scenario: 옛 판 노드

- **GIVEN** 채널이 있는 VM이 도는 노드가 게스트 에이전트 물음을 모르는 판이다
- **WHEN** 게스트 정보를 읽는다
- **THEN** 200이고 `state`는 `unsupported`다

### Requirement: 답하지 못한 명령의 칸만 비운다

노드는 에이전트 판, OS, 호스트 이름, 네트워크 인터페이스, 파일 시스템을 차례로 묻고, 에이전트가 오류로 답한 명령의 칸만 비운 채 나머지를
`info`에 담아야 한다(SHALL).

#### Scenario: 파일 시스템 명령을 막은 게스트

- **GIVEN** 에이전트가 `guest-get-fsinfo`에 오류로 답한다
- **WHEN** 노드가 게스트 정보를 모은다
- **THEN** `os`·`hostname`·`interfaces`는 채워지고 `filesystems`는 비며 `state`는 `answered`다

#### Scenario: 읽을 수 없는 주소

- **WHEN** 에이전트가 접두사 길이가 32를 넘는 IPv4 주소를 알린다
- **THEN** 그 주소만 버리고 나머지 주소는 담는다

### Requirement: 게스트가 보낸 값은 상한으로 자른다

노드는 게스트가 보낸 정보를 NIC 64개, NIC마다 주소 32개, 파일 시스템 64개, 문자열 256바이트로 자르고, 1 MiB를 넘는 답은 오류로 다뤄야
한다(SHALL).

#### Scenario: 긴 호스트 이름

- **WHEN** 게스트가 한글로 된 600바이트 호스트 이름을 보낸다
- **THEN** `info.hostname`은 256바이트를 넘지 않고 글자 중간에서 잘리지 않는다

#### Scenario: 너무 큰 답

- **WHEN** 에이전트가 줄바꿈 없이 1 MiB를 넘게 보낸다
- **THEN** 노드는 더 읽지 않고 그 물음을 오류로 끝낸다

### Requirement: 게스트가 알린 OS 이름은 꺼진 뒤에도 남는다

노드는 에이전트가 OS를 알리면 그 표시 이름을 VM의 `status.guest_os`에 적고, VM이 꺼져도 지우지 않아야 한다(SHALL).

#### Scenario: 꺼진 VM의 OS

- **GIVEN** 에이전트가 이름 `Debian GNU/Linux`와 판 `13`을 알린 VM이다
- **WHEN** VM을 끈 뒤 `GET /vms/{key}`를 부른다
- **THEN** 이름에 판이 없으므로 판을 붙여 `status.guest_os`는 `Debian GNU/Linux 13`이다

#### Scenario: 이름에 판이 있거나 이름이 없다

- **WHEN** 에이전트가 이름 `Ubuntu 24.04.1 LTS`와 판 `24.04`를 알리거나, 이름과 판 없이 `id` `mswindows`만 알린다
- **THEN** 앞의 것은 `Ubuntu 24.04.1 LTS` 그대로, 뒤의 것은 `mswindows`로 적는다

### Requirement: Orbivisor 에이전트가 답하면 그 포트를 쓴다

노드는 VM에 Orbivisor 에이전트 포트(`io.orbivisor.agent.0`)가 있으면 그 포트에 먼저 물어 답하면 모든 에이전트 호출을 그 포트로 보내고, 답하지
않으면 `qemu-ga` 포트(`org.qemu.guest_agent.0`)를 써야 한다(SHALL).

#### Scenario: 두 에이전트가 모두 도는 게스트

- **GIVEN** 두 포트가 있고 두 에이전트가 모두 답한다
- **WHEN** 노드가 게스트 정보를 모은다
- **THEN** Orbivisor 에이전트의 답을 쓰고 `info.agent_kind`는 `orbivisor`다

#### Scenario: 아직 깔리지 않은 게스트

- **GIVEN** VM을 켠 지 1분이 안 됐고 Orbivisor 포트가 답하지 않는다
- **WHEN** 노드가 게스트에 묻는다
- **THEN** `qemu-ga` 포트를 쓴다
- **AND** 그 뒤 정보 수집이나 HA 게스트 감시가 물을 때 Orbivisor 포트를 다시 확인하되, 켜거나 다시 부팅한 뒤 5분 동안은 앞 확인에서 10초, 그
  뒤에는 5분이 지났을 때만 한다
- **AND** 게스트 감시가 없는 VM은 60초마다의 수집이 물으므로, 새로 묻기가 없으면 처음 5분에도 60초에 한 번 확인한다

#### Scenario: Orbivisor 에이전트가 멈췄다

- **GIVEN** Orbivisor 포트를 쓰던 VM이다
- **WHEN** 다음 정보 수집이나 게스트 감시가 물을 때 그 포트가 연결을 맞추는 데 답하지 않는다
- **THEN** 그 물음은 답을 얻지 못한 채 끝나고, 다음 물음부터 `qemu-ga` 포트를 쓴다

### Requirement: Orbivisor 에이전트의 지표를 정보에 싣는다

노드는 Orbivisor 에이전트가 답한 VM의 `info`에 `agent_kind` `orbivisor`와 게스트 안에서 잰 `metrics`(CPU 사용률·메모리·스왑·부하, CPU를 많이
쓰는 프로세스 10개까지)를 싣고, `qemu-ga`만 답한 VM에는 `agent_kind` `qemu_ga`만 실어야 한다(SHALL).

#### Scenario: 지표가 있는 VM

- **GIVEN** Orbivisor 에이전트가 도는 VM이다
- **WHEN** 게스트 정보를 읽는다
- **THEN** `info.metrics`에 `cpus`, `mem_total`, `mem_available`이 있고 `top`은 10개를 넘지 않는다

#### Scenario: 이상한 값

- **WHEN** 에이전트가 부하에 음수를 보내거나 프로세스를 20개 보낸다
- **THEN** 음수는 0으로, 프로세스는 앞의 10개로 자른다

#### Scenario: 게스트가 켠 vCPU와 메모리

- **WHEN** Linux 게스트의 Orbivisor 에이전트가 답한다
- **THEN** `info.metrics.hotplug`에 켜진·꺼진 vCPU 수(`cpus_online`·`cpus_offline`)와 메모리 바이트(`memory_online`·`memory_offline`)가 있고,
  이 값을 보내지 않는 에이전트면 `hotplug` 칸이 없다

### Requirement: 게스트 지표를 Prometheus로 내보낸다

노드는 Prometheus 출력에 자기 노드에서 도는, 지표를 모은 VM마다 `orbivisor_vm_guest_memory_available_bytes`,
`orbivisor_vm_guest_memory_total_bytes`, `orbivisor_vm_guest_cpu_ratio`를 레이블 `vm_id`로 내보내야 한다(SHALL).

#### Scenario: 사용률 42%인 VM

- **GIVEN** 모아 둔 `metrics`의 `cpu_percent`가 42다
- **WHEN** 그 노드의 Prometheus 출력을 읽는다
- **THEN** `orbivisor_vm_guest_cpu_ratio`는 0.42이고, 게스트에 새로 묻지 않는다

#### Scenario: qemu-ga만 도는 VM

- **WHEN** 지표가 없는 VM이 있는 노드의 출력을 읽는다
- **THEN** 그 VM의 `orbivisor_vm_guest_` 줄은 없다

### Requirement: 게스트 비밀번호를 에이전트로 바꾼다

API는 `POST /vms/{key}/guest/password`의 `user`와 `password`를 VM이 도는 노드의 에이전트로 보내 게스트 계정의 비밀번호를 바꾸고 200으로
`user`만 답해야 한다(SHALL).

#### Scenario: Windows 관리자 비밀번호

- **GIVEN** 에이전트가 답하는 도는 VM `agent`다
- **WHEN** `user`를 `Administrator`로 하여 새 비밀번호를 보낸다
- **THEN** 200이고 답은 `{"user": "Administrator"}`다

#### Scenario: 형식이 틀린 요청

- **WHEN** `user`가 비었거나 64바이트를 넘거나 제어 문자가 있거나, `password`가 비었거나 256바이트를 넘는다
- **THEN** 400이고, 오류 글에 비밀번호가 없다

### Requirement: 비밀번호를 바꾸려면 VM 설정 권한이 있어야 한다

API는 `POST /vms/{key}/guest/password`에 그 VM의 `vm.config` 권한을 요구해야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **GIVEN** VM을 읽을 수만 있는 사용자다
- **WHEN** 게스트 비밀번호를 바꾸려 한다
- **THEN** 403이고, 같은 사용자의 게스트 정보 읽기는 200이다

### Requirement: 비밀번호를 바꾸지 못하면 까닭을 답한다

API는 VM이 돌지 않으면 409 `vm_not_running`으로, 채널이 없거나 에이전트가 바꾸지 못했으면 409 `guest_agent_unavailable`로, VM이 도는
노드가 offline이거나 15초 안에 답하지 않으면 503 `node_unreachable`로 거절해야 한다(SHALL).

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM의 게스트 비밀번호를 바꾸려 한다
- **THEN** 409 `vm_not_running`이고, 없는 VM이면 404다

#### Scenario: 채널이 없는 VM

- **GIVEN** `guest_agent`도 게스트 감시도 없이 켠 VM이다
- **WHEN** 게스트 비밀번호를 바꾸려 한다
- **THEN** 409 `guest_agent_unavailable`이고, 글은 `guest_agent`를 켜고 VM을 다시 시작하라고 한다

#### Scenario: 에이전트가 답하지 않는다

- **GIVEN** 채널은 있지만 게스트에 에이전트가 돌지 않는다
- **WHEN** 게스트 비밀번호를 바꾸려 한다
- **THEN** 409 `guest_agent_unavailable`이다

#### Scenario: 노드에 닿지 못한다

- **GIVEN** VM이 도는 다른 노드가 offline이다
- **WHEN** 게스트 비밀번호를 바꾸려 한다
- **THEN** 503 `node_unreachable`이다

### Requirement: 비밀번호를 남기지 않는다

API와 노드는 게스트 비밀번호를 저장하지 않고 응답·오류·감사 로그·디버그 출력에도 넣지 않으며, 감사 로그에는 VM과 사용자 이름만 적어야
한다(SHALL).

#### Scenario: 감사 로그

- **WHEN** VM `agent`의 `Administrator` 비밀번호를 바꾼다
- **THEN** 감사 설명은 `vm guest password agent user Administrator`이고, 응답과 감사 로그 어디에도 비밀번호가 없다

### Requirement: 모든 노드가 기능을 알 때만 쓴다

API는 `guest-agent`를 알리지 않은 노드가 하나라도 있으면 `guest_agent`가 든 VM 스펙 쓰기와 게스트 비밀번호 바꾸기를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중

- **GIVEN** `guest-agent`를 모르는 노드가 남아 있다
- **WHEN** `guest_agent`를 켠 VM을 만들거나 게스트 비밀번호를 바꾼다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 정보 읽기는 막지 않는다

- **GIVEN** 같은 클러스터다
- **WHEN** 게스트 정보를 읽는다
- **THEN** 200이다. 모르는 노드에서 도는 VM은 채널이 있으면 `unsupported`, 없으면 `no_agent`이고, 돌지 않으면 `not_running`이다

### Requirement: 에이전트가 답한 VM은 에이전트로 끈다

노드는 `spec.power`가 `stopped`가 되어 VM을 끌 때, `guest_agent.shutdown`이 `agent`(기본값)이고 지금 QEMU의 에이전트가 노드의 정기 수집이나
HA 게스트 감시에 한 번이라도 답했으면 ACPI 대신 에이전트에 종료를 요청해야 한다(SHALL).

#### Scenario: 답한 적이 있는 VM

- **GIVEN** 노드의 60초마다의 수집에 이 VM의 에이전트가 한 번 답했다
- **WHEN** VM을 끈다
- **THEN** 노드는 에이전트로 `guest-shutdown`을 보내고, 답 없이 연결이 끊기거나 시간이 지나도 보낸 것으로 본다

#### Scenario: ACPI를 고른 VM

- **GIVEN** `guest_agent.shutdown`이 `acpi`다
- **WHEN** 에이전트가 답하는 VM을 끈다
- **THEN** ACPI로 종료를 요청한다

#### Scenario: 답한 적이 없는 VM

- **GIVEN** 채널은 있지만 이번에 켠 뒤로 에이전트가 답한 적이 없다
- **WHEN** VM을 끈다
- **THEN** 에이전트를 기다리지 않고 ACPI로 종료를 요청한다

#### Scenario: 게스트 감시만 켠 VM

- **GIVEN** `ha.guest_watch`는 있고 `guest_agent`는 없는 VM의 에이전트가 답한다
- **WHEN** VM을 끈다
- **THEN** ACPI로 종료를 요청한다

### Requirement: 에이전트로 끄지 못하면 곧바로 ACPI로 끈다

노드는 에이전트 종료 요청이 오류로 끝나면 기다리지 않고 ACPI 종료를 요청해야 한다(SHALL).

#### Scenario: 멈춘 에이전트

- **GIVEN** 앞서 답했던 에이전트가 게스트 안에서 멈췄다
- **WHEN** VM을 끈다
- **THEN** 에이전트와 말이 통하지 않는 것을 확인하고 바로 ACPI 종료를 보낸다

### Requirement: 에이전트와의 말은 VM마다 한 번에 하나다

노드는 한 VM의 에이전트 호출을 차례로 하나씩 하고, 연결할 때마다 새 표식으로 맞춰 앞 연결에 늦게 온 답을 버려야 한다(SHALL).

#### Scenario: 파일 시스템을 얼리는 중이다

- **GIVEN** 스냅샷이 게스트 파일 시스템을 얼리고 있다
- **WHEN** 다른 호출이 에이전트를 쓰려 한다
- **THEN** 정보 수집과 비밀번호 바꾸기는 2초까지 기다리고, 그래도 얼리는 중이면 `the guest agent is busy freezing or thawing file systems`로 끝난다
- **AND** 에이전트 종료는 2초 뒤 ACPI 종료로 넘어가고, HA 감시의 ping이 `GuestAgentBusy`를 받으면 미응답 시간을 초기화한다
- **AND** 게스트 파일 일(되돌려 쓰기, NIC 주소 적용, 에이전트 업데이트)은 160초(얼리기 75초와 녹이기 80초, 여유 5초)까지 기다린다

#### Scenario: 앞 물음의 답이 늦게 온다

- **GIVEN** 앞 연결이 시간을 넘겨 끊긴 뒤 게스트가 그 답을 이제 보낸다
- **WHEN** 노드가 새로 연결해 묻는다
- **THEN** 늦은 답을 버리고 새 물음의 답을 쓴다

### Requirement: 얼린 채 남은 게스트는 다음에 물을 때 먼저 녹인다

노드는 얼린 게스트 파일 시스템을 녹이지 못하면 VM 실행 디렉터리에 표시 파일 `fsfrozen`을 남기고, 다음 정보 수집·게스트 감시 ping·파일 일을 할
때와 orbivisord가 다시 떠서 그 VM에 붙을 때 먼저 녹여야 한다(SHALL).

#### Scenario: 다음 물음이 녹인다

- **GIVEN** 녹이지 못해 `fsfrozen`이 남은 VM이다
- **WHEN** 노드가 다음 `guest-ping`을 보내려 한다
- **THEN** `guest-fsfreeze-thaw`를 먼저 보내고, 녹으면 `fsfrozen`을 지운 뒤 `guest-ping`을 보낸다

#### Scenario: 얼린 채 orbivisord가 죽었다

- **GIVEN** 스냅샷이 게스트를 얼린 사이 orbivisord가 죽었다
- **WHEN** 다시 뜬 orbivisord가 도는 VM에 붙는다
- **THEN** 게스트를 녹이고 `fsfrozen`을 지운다

#### Scenario: 얼린 작업이 도중에 버려졌다

- **WHEN** 얼린 뒤 녹이기 전에 그 작업이 취소된다
- **THEN** 바로 뒤에서 녹이기 시작하고, 끝날 때까지 다른 에이전트 호출은 끼어들지 못한다

#### Scenario: 녹이기가 거듭 실패한다

- **WHEN** 에이전트가 녹이기에 답하지 않는다
- **THEN** 얼리기 직후에는 적어도 3번, 시작 후 80초가 지날 때까지 다시 하고, 그래도 안 되면 `fsfrozen`을 남겨 다음 물음에 넘긴다
- **AND** 다음 물음이 남은 표시를 보고 시도할 때는 적어도 3번, 15초가 지날 때까지 다시 한다

### Requirement: Orbivisor 에이전트는 qemu-ga 규약으로 답하고 포트를 스스로 다시 연다

게스트 안의 Orbivisor 에이전트는 `io.orbivisor.agent.0` 포트를, 없으면 `org.qemu.guest_agent.0` 포트를 열어 `qemu-ga`와 같은 줄 규약으로 답하고,
연결이 끊기면 0.5초 뒤, 포트가 없으면 2초마다 다시 열어야 한다(SHALL).

#### Scenario: 둘째 포트가 없는 VM

- **GIVEN** `guest_agent`가 `{}`라 `org.qemu.guest_agent.0` 포트만 있고, 게스트에 Orbivisor 에이전트가 돈다
- **WHEN** 노드가 게스트 정보를 모은다
- **THEN** 같은 명령으로 정보를 얻고 `info.agent_kind`는 `orbivisor`다

#### Scenario: 모르는 명령과 너무 긴 요청

- **WHEN** 모르는 명령 `guest-suspend-disk`나 2 MiB를 넘는 요청 한 줄을 보낸다
- **THEN** 앞의 것은 class가 `CommandNotFound`인 오류로, 뒤의 것은 오류로 답하고, 그다음 줄은 정상으로 받는다

#### Scenario: 얼어 있는 동안

- **GIVEN** 에이전트가 파일 시스템을 얼려 두었다
- **WHEN** `guest-file-open`이나 `guest-set-user-password`를 보낸다
- **THEN** `the agent is in frozen state`가 든 오류로 거절하고, 동기화·`guest-ping`·`guest-info`·얼림 상태·녹이기·`orbivisor-hello`·
  `orbivisor-hooks`는 받는다

#### Scenario: 건강 검사

- **GIVEN** `health.d`에 성공하는 스크립트 `db`와 종료 코드 2로 끝나는 `web`이 있다
- **WHEN** `orbivisor-health`를 보낸다
- **THEN** 이름 순으로 돌려 `db`는 `ok` 참, `web`은 거짓인 결과 목록을 답하고, 모든 스크립트가 하나의 기한을 공유한다

#### Scenario: 앞 검사가 전체 기한을 다 씀

- **GIVEN** 건강 검사 기한을 500ms로 두고 세 스크립트가 각각 5초를 기다린다
- **WHEN** 앞 스크립트로 기한이 끝난다
- **THEN** 뒤 스크립트는 실행하지 않고 `ok=false`, `timed_out=true`, 빈 출력을 돌려준다

#### Scenario: 앱 감시의 호스트 호출

- **WHEN** 노드가 `orbivisor-hello`에서 부호 없는 64비트 정수인 `health_secs`를 확인한다
- **THEN** `orbivisor-health`를 최대 35초 기다리고 실패한 검사 이름만 전달한다. 검사 목록이 비면 결과를 모름으로 본다
- **AND** 한도가 없거나 음수·소수이면 `BadReply`로 끝내고 건강 검사를 요청하지 않는다

#### Scenario: 실패한 검사와 해동 훅의 이름 제한

- **WHEN** 앱 검사 결과 또는 `post-thaw` 결과에 `ok=true`가 아닌 항목이 여섯 개 있다
- **THEN** 해당 결과의 순서대로 앞 다섯 개의 이름만 전달한다
- **AND** 이름별로 처음 64문자만 쓰며 공백과 그 밖의 표시 가능한 ASCII 범위 밖 문자는 `?`로 바꾼다. 문자열 이름이 없으면 빈 문자열을 쓴다

### Requirement: Orbivisor 에이전트는 정책 파일이 막은 일을 하지 않는다

게스트 안의 Orbivisor 에이전트는 정책 파일(`policy.toml`)의 `deny`에 든 명령(규약 명령 다섯은 뺀다), `allow_exec`에 없는 프로그램 실행,
`allow_file_paths`가 정한 경로 밖의 파일 열기를 거절하고, `guest-info`에는 막은 명령을 쓸 수 없는 것으로 알려야 한다(SHALL).

#### Scenario: 게스트 패치 확인과 설치의 별도 정책

- **WHEN** 관리자가 `orbivisor-patch-apply`만 정책으로 막는다
- **THEN** 패치 설치를 거절한다. `orbivisor-patch-check`는 독립적으로 허용하거나 막을 수 있다

#### Scenario: 막은 명령

- **GIVEN** 정책의 `deny`에 `guest-set-user-password`가 있다
- **WHEN** 노드가 게스트 비밀번호를 바꾸려 한다
- **THEN** 에이전트는 `The command guest-set-user-password has been disabled: denied by the agent policy`로 거절하고 비밀번호는 그대로다
- **AND** `guest-info`의 `supported_commands`에서 그 명령의 `enabled`는 거짓이다

#### Scenario: 막을 수 없는 명령

- **WHEN** `deny`에 `guest-sync`, `guest-sync-delimited`, `guest-ping`, `guest-info`, `orbivisor-hello`를 적는다
- **THEN** 다섯 모두 그대로 받고 `guest-info`에도 쓸 수 있는 것으로 알린다

#### Scenario: 파일 경로

- **GIVEN** `allow_file_paths`가 `["/srv/restore"]`다
- **WHEN** `/srv/restore/a/b`, `/srv/restore2/x`, `/srv/restore/../../etc/passwd`를 연다
- **THEN** 첫째만 연다(경로 성분 단위로 견주고 `..`이 든 경로는 거절한다)
- **AND** `allow_file_paths`가 비었으면 절대 경로는 모두 열고, 상대 경로와 `..`이 든 경로는 그래도 거절한다

#### Scenario: 기본 정책의 프로그램 실행

- **GIVEN** Linux 패키지가 깐 기본 정책이다
- **WHEN** `mkdir`·`mv`·`rm` 밖의 프로그램을 실행하라고 한다
- **THEN** 에이전트가 거절한다

#### Scenario: 읽지 못하는 정책

- **GIVEN** 정책 파일에 모르는 칸이나 틀린 문법이 있다
- **WHEN** 에이전트를 시작한다
- **THEN** 명령을 받지 않고 종료 코드 1로 끝난다(파일이 없으면 기본 정책으로 뜬다)

### Requirement: Orbivisor 에이전트는 얼리기 앞뒤에 훅을 돌린다

게스트 안의 Orbivisor 에이전트는 파일 시스템을 얼리기 전에 `pre-freeze` 훅을, 녹인 뒤에 `post-thaw` 훅을 이름 순으로 돌리고, `pre-freeze` 훅
하나라도 실패하거나 훅들이 공유하는 전체 기한(기본 60초)을 넘기면 얼리지 않아야 한다(SHALL).

#### Scenario: 데이터베이스를 멈추는 훅

- **GIVEN** `pre-freeze`와 `post-thaw`에 성공하는 스크립트가 하나씩 있다
- **WHEN** 노드가 얼리기와 녹이기를 차례로 요청한다
- **THEN** `pre-freeze`, 얼리기, 녹이기, `post-thaw` 차례로 돈다

#### Scenario: 훅이 실패한다

- **WHEN** `pre-freeze` 훅이 0이 아닌 코드로 끝난다
- **THEN** 얼리지 않고 `pre-freeze hook failed: <훅 이름>` 오류로 답하며 `post-thaw` 훅을 돌려 되돌린다

#### Scenario: Windows 게스트

- **WHEN** Windows에서 도는 Orbivisor 에이전트에 얼리기를 요청한다
- **THEN** VSS로 얼려 둘 수 없다는 오류로 답하고, 볼륨의 버퍼만 디스크에 내린다

#### Scenario: FreeBSD 게스트

- **WHEN** FreeBSD에서 도는 Orbivisor 에이전트에 얼리기를 요청한다
- **THEN** `The command guest-fsfreeze-freeze is unsupported on freebsd` 오류로 답한다

#### Scenario: 훅으로 보지 않는 파일

- **GIVEN** `pre-freeze`에 실행 권한이 없는 파일, `.hidden`, `x~`, 실행할 수 있는 `10-good`이 있다
- **WHEN** 얼리기를 요청한다
- **THEN** `10-good`만 돌린다(Windows는 실행 권한 대신 `*.ps1`인지를 본다)

#### Scenario: 앞선 훅이 기한을 소진한다

- **WHEN** 앞에서 실행한 훅이 해당 단계의 공통 기한을 소진한다
- **THEN** `pre-freeze`의 나머지는 실행하지 않고 시간 초과로 남긴다
- **AND** `post-thaw`는 남은 시간이 5초 미만이면 공통 기한 뒤 15초 한도 안에서 각 훅에 최대 5초를 확보한다. 여유 시간도 없으면 시간 초과로 남긴다

### Requirement: CLI는 게스트 정보를 줄과 표로 보인다

CLI `vm guest`는 OS·호스트 이름·에이전트·모은 때를 줄로, NIC와 파일 시스템을 표로 보이고, `state`가 `answered`가 아니면 까닭 한 줄을 보이고
성공으로 끝나야 한다(SHALL).

#### Scenario: 답한 VM

- **WHEN** `orbivisorctl vm guest web --refresh`를 부른다
- **THEN** `refresh=true`로 읽어 `hostname:` 줄과 `NIC`·`MAC`·`ADDRESSES`, `MOUNT`·`TYPE`·`USED`·`SIZE` 표를 보인다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM `web`에 `orbivisorctl vm guest web`을 부른다
- **THEN** `vm web: the VM is not running`을 보이고 종료 코드는 0이다

#### Scenario: JSON 출력

- **WHEN** `-o json`으로 부른다
- **THEN** `state`가 무엇이든 서버의 답을 JSON 그대로 찍는다

### Requirement: CLI는 비밀번호를 인자로 받지 않는다

CLI `vm guest password`는 비밀번호를 터미널에서 두 번 묻거나 표준 입력의 첫 줄로 받고, 인자로 받거나 출력하지 않아야 한다(SHALL).

#### Scenario: 스크립트에서 바꾼다

- **WHEN** 비밀번호 한 줄을 표준 입력으로 넘겨 `orbivisorctl vm guest password web --user root`를 부른다
- **THEN** `vm web: password of guest user root set`을 보이고 비밀번호는 보이지 않는다

#### Scenario: 두 번 넣은 값이 다르다

- **WHEN** 터미널에서 두 번 다른 값을 넣는다
- **THEN** `the passwords do not match`로 끝나고 요청을 보내지 않는다

#### Scenario: 표준 입력이 비었다

- **WHEN** 표준 입력의 첫 줄이 비었다
- **THEN** `no password on standard input`으로 끝나고 요청을 보내지 않는다

### Requirement: 웹의 게스트 탭은 알린 정보나 답하지 않은 까닭을 보인다

웹 화면은 VM의 게스트 탭에 에이전트가 답했으면 알린 정보와 모은 때를, 답하지 않았으면 `state`마다 다른 까닭을 보이고, 60초마다 다시 읽어야
한다(SHALL).

#### Scenario: 답한 VM

- **GIVEN** 에이전트가 `Ubuntu` 판 `24.04`, 주소 `127.0.0.1/8`·`10.0.0.5/24`, 16 GiB 가운데 4 GiB를 쓴 파일 시스템 `/`를 알렸다
- **WHEN** 게스트 탭을 연다
- **THEN** 맨 위 카드에 `Ubuntu 24.04`와 루프백을 뺀 `10.0.0.5/24`가 있고, 아래에 커널, 에이전트의 종류와 판, NIC 표, 사용률 25%인 파일 시스템 표,
  모은 때가 있다

#### Scenario: Orbivisor 에이전트의 지표

- **GIVEN** `info.metrics`의 `cpu_percent`가 13, `cpus`가 2, `load_x100`이 `[50, 25, 100]`이다
- **WHEN** 게스트 탭을 연다
- **THEN** CPU 13 %와 2 CPU, 부하 `0.50 0.25 1.00`, 메모리, CPU를 많이 쓰는 프로세스의 이름·PID를 보인다

#### Scenario: 답하지 않은 VM

- **WHEN** `state`가 `no_agent`, `not_running`, `unreachable`, `unsupported` 가운데 하나다
- **THEN** 넷이 서로 다른 글을 한 번만 보이고 파일 시스템 표는 없다
- **AND** `no_agent`이고 `status.guest_tools.state`가 `pending`이나 `installing`이면 깔라고 하지 않고 설치 중이라고 한다

#### Scenario: 에이전트별로 되는 일

- **GIVEN** 답한 에이전트가 `orbivisor`다
- **WHEN** 게스트 탭의 "에이전트별로 되는 일" 표를 본다
- **THEN** Orbivisor 에이전트 열에 이 VM이라고 표시하고, `no_agent`인 VM이면 에이전트 없음 열에 표시한다

### Requirement: 웹은 새로 고침과 비밀번호 창을 서버 규칙에 맞춘다

웹 화면은 게스트 탭의 새로 고치기를 누른 뒤 5초 동안 막고, 게스트 비밀번호 단추를 `vm.config` 권한이 있는 사용자에게만 보이며 VM이 실행 중일
때만 누르게 해야 한다(SHALL).

#### Scenario: 개요 화면

- **WHEN** VM 상세의 개요를 연다
- **THEN** 게스트 정보를 요청하지 않는다
- **AND** 게스트 탭과, 채널이 있는 도는 VM을 보이는 VM 목록·미리 보기·대시보드의 VM 사용량, 핫플러그 상한이 있는 VM의 하드웨어 탭은 `refresh` 없이
  읽는다

#### Scenario: 비밀번호를 바꾼다

- **GIVEN** 권한이 있는 사용자가 실행 중인 VM의 비밀번호 창을 열었다
- **WHEN** 사용자 이름과 같은 비밀번호를 두 번 넣고 저장한다
- **THEN** 요청을 보내고, 창을 닫으면 넣은 비밀번호가 남지 않는다
- **AND** 두 값이 다르거나 서버의 길이 규칙에 어긋나면 요청을 보내지 않는다

#### Scenario: 채워 둔 사용자 이름

- **WHEN** 비밀번호 창을 연다
- **THEN** 알린 OS의 `id`가 `mswindows`면 `Administrator`, 아니면 `root`가 채워져 있고 바꿀 수 있다

#### Scenario: 서버가 거절한다

- **WHEN** 서버가 409 `guest_agent_unavailable`로 답한다
- **THEN** 창에 서버가 준 까닭을 보인다

### Requirement: VM 메모리 비율은 게스트가 알려 준 전체와 사용 가능량으로 구한다

웹은 실행·이동 중인 VM의 `answered` 응답에 양수인 `info.metrics.mem_total`이 있을 때 전체에서 `mem_available`을 뺀 양을 0 이상으로 제한해 MiB로 환산해야 한다(SHALL).

#### Scenario: 게스트 응답과 노드 지표를 함께 받는다

- **WHEN** 노드 현재 값이 있고 게스트가 전체보다 큰 사용 가능량을 보낸다
- **THEN** 게스트 사용량은 0이다. 홈·VM 목록·개요에서 비율과 노드가 쓴 메모리를 구분한다
- **AND** 꺼졌거나 답이 없거나 전체가 0이면 게스트 계산 결과는 없다. 노드의 현재 사용량을 VM 할당량으로 나눠 대신 표시하지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 게스트 정보 읽기는 상태와 정보로 답한다 | `crates/orbivisor-api/src/guest.rs::get_guest` `crates/orbivisor-api/src/guest.rs::running_node` `crates/orbivisor-types/src/guest.rs::GuestInfoState` | `crates/orbivisor-api/tests/vtpm_api.rs::guest_information_comes_from_the_node_running_the_vm` | 시험 |
| 에이전트 채널이 있는 VM만 묻는다 | `crates/orbivisor-types/src/vm.rs::agent_channel` `crates/orbivisor-api/src/guest.rs::has_channel` `crates/orbivisor-reconciler/src/worker.rs::poll_guest` | `crates/orbivisor-api/tests/vtpm_api.rs::guest_information_comes_from_the_node_running_the_vm` `crates/orbivisor-reconciler/tests/tpm.rs::vms_without_an_answering_agent_shut_down_with_acpi` `crates/orbivisor-reconciler/tests/resolve.rs::only_guest_watched_vms_get_a_guest_agent_channel` | 시험 |
| 게스트 에이전트를 켜고 끄면 채널은 다음에 켤 때 바뀐다 | `crates/orbivisor-types/src/hotplug.rs::agent_channel_differs` `crates/orbivisor-types/src/vm.rs::GuestAgentSpec` `crates/orbivisorctl/src/firmware.rs::firmware_update` | `crates/orbivisor-api/tests/vtpm_api.rs::tpm_and_agent_channel_changes_wait_for_a_restart` `crates/orbivisor-types/src/vm.rs::firmware_and_guest_agent_fields_are_written_only_when_set` `crates/orbivisorctl/src/firmware.rs::firmware_update_sets_only_given_values` `crates/orbivisorctl/src/firmware.rs::agent_options_need_the_agent` | 시험 |
| 노드는 도는 VM의 게스트 정보를 60초마다 모은다 | `crates/orbivisor-reconciler/src/worker.rs::poll_guest` `crates/orbivisor-reconciler/src/config.rs::GUEST_INFO_INTERVAL` `crates/orbivisord/src/guest.rs::GuestInfoStore` | `crates/orbivisor-reconciler/tests/tpm.rs::an_answering_agent_is_polled_and_shuts_the_vm_down` `crates/orbivisord/src/guest.rs::info_reports_not_running_no_agent_and_answers` | 시험 |
| 꺼지거나 떠난 VM의 정보는 지운다 | `crates/orbivisor-reconciler/src/worker.rs::poll_guest` `crates/orbivisor-reconciler/src/worker.rs::forget_guest` `crates/orbivisord/src/guest.rs::GuestInfoStore` | `crates/orbivisor-reconciler/tests/tpm.rs::an_answering_agent_is_polled_and_shuts_the_vm_down` `crates/orbivisord/src/guest.rs::info_reports_not_running_no_agent_and_answers` | 시험 |
| 새로 묻기는 VM마다 5초에 한 번이다 | `crates/orbivisord/src/guest.rs::may_refresh` `crates/orbivisord/src/guest.rs::REFRESH_EVERY` | `crates/orbivisord/src/guest.rs::refresh_is_limited_per_vm` | 시험 |
| 다른 노드에서 도는 VM은 그 노드에 묻는다 | `crates/orbivisor-api/src/guest.rs::ask` `crates/orbivisor-api/src/guest.rs::GUEST_READ_TIMEOUT` `crates/orbivisor-api/src/guest.rs::GUEST_REFRESH_TIMEOUT` | `crates/orbivisor-api/tests/two_nodes.rs::the_guest_agent_of_a_vm_on_another_node_is_reached` `crates/orbivisor-peer/tests/grpc.rs::guest_agent_requests_reach_the_node_running_the_vm` `crates/orbivisor-api/src/guest.rs::errors_become_states_or_api_errors` | 시험 |
| 답하지 못한 명령의 칸만 비운다 | `crates/orbivisor-qemu/src/qga.rs::guest_info` | `crates/orbivisor-qemu/src/qga.rs::guest_info_collects_what_the_agent_answers` | 시험 |
| 게스트가 보낸 값은 상한으로 자른다 | `crates/orbivisor-types/src/guest.rs::truncate` `crates/orbivisor-qemu/src/qga.rs::MAX_REPLY_BYTES` | `crates/orbivisor-types/src/guest.rs::truncate_caps_counts_and_string_lengths` `crates/orbivisor-qemu/src/qga.rs::oversized_and_malformed_replies_are_errors` | 시험 |
| 게스트가 알린 OS 이름은 꺼진 뒤에도 남는다 | `crates/orbivisor-reconciler/src/worker.rs::poll_guest` `crates/orbivisor-types/src/guest.rs::display` | `crates/orbivisor-reconciler/tests/tpm.rs::the_guest_os_is_kept_in_the_status` | 시험 |
| Orbivisor 에이전트가 답하면 그 포트를 쓴다 | `crates/orbivisor-driver/src/qemu.rs::pick_agent` `crates/orbivisor-driver/src/qemu.rs::AgentPick` `crates/orbivisor-driver/src/qemu.rs::agent_port_failed` `crates/orbivisor-driver/src/qemu.rs::agent_rebooting` | `crates/orbivisor-driver/src/qemu.rs::the_orbivisor_agent_port_is_used_when_it_answers` `crates/orbivisor-driver/src/qemu.rs::agent_port_is_asked_often_right_after_a_boot` | 시험 |
| Orbivisor 에이전트의 지표를 정보에 싣는다 | `crates/orbivisor-driver/src/qemu.rs::guest_info` `crates/orbivisor-types/src/guest.rs::from_agent` | `crates/orbivisor-types/src/guest.rs::guest_metrics_are_parsed_and_clipped` `crates/orbivisor-driver/src/qemu.rs::the_orbivisor_agent_port_is_used_when_it_answers` `crates/orbivisor-driver/src/qemu.rs::guest_info_and_password_go_through_the_agent` | 시험 |
| 게스트 지표를 Prometheus로 내보낸다 | `crates/orbivisor-api/src/prometheus.rs::guest_families` | `crates/orbivisor-api/src/prometheus.rs::renders_guest_lines` | 시험 |
| 게스트 비밀번호를 에이전트로 바꾼다 | `crates/orbivisor-api/src/guest.rs::set_guest_password` `crates/orbivisor-types/src/guest.rs::validate_guest_password` `crates/orbivisor-qemu/src/qga.rs::set_user_password` | `crates/orbivisor-api/tests/vtpm_api.rs::the_guest_password_is_set_but_never_recorded` `crates/orbivisor-types/src/guest.rs::password_request_is_checked_without_echoing_the_password` `crates/orbivisor-qemu/src/qga.rs::set_user_password_sends_base64` | 시험 |
| 비밀번호를 바꾸려면 VM 설정 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/vtpm_api.rs::the_guest_password_is_set_but_never_recorded` | 시험 |
| 비밀번호를 바꾸지 못하면 까닭을 답한다 | `crates/orbivisor-api/src/guest.rs::set_guest_password` `crates/orbivisor-api/src/guest.rs::agent_error` `crates/orbivisor-api/src/guest.rs::GUEST_PASSWORD_TIMEOUT` | `crates/orbivisor-api/tests/two_nodes.rs::the_guest_agent_of_a_vm_on_another_node_is_reached` `crates/orbivisor-api/tests/vtpm_api.rs::the_guest_password_is_set_but_never_recorded` `crates/orbivisor-api/src/guest.rs::errors_become_states_or_api_errors` | 시험 |
| 비밀번호를 남기지 않는다 | `crates/orbivisor-api/src/guest.rs::GuestPasswordRequest` `crates/orbivisor-api/src/guest.rs::set_guest_password` | `crates/orbivisor-api/tests/vtpm_api.rs::the_guest_password_is_set_but_never_recorded` `crates/orbivisor-api/src/guest.rs::the_password_never_shows_in_debug_output` `crates/orbivisor-peer/src/guest.rs::the_password_never_shows_in_debug_output` | 시험 |
| 모든 노드가 기능을 알 때만 쓴다 | `crates/orbivisor-types/src/node.rs::GUEST_AGENT` `crates/orbivisor-api/src/guest.rs::set_guest_password` `crates/orbivisor-api/src/vms.rs` | `crates/orbivisor-api/tests/vtpm_api.rs::old_nodes_refuse_tpm_secure_boot_and_the_guest_agent` | 시험 |
| 에이전트가 답한 VM은 에이전트로 끈다 | `crates/orbivisor-reconciler/src/worker.rs::stop_mode` `crates/orbivisor-qemu/src/qga.rs::shutdown` | `crates/orbivisor-reconciler/tests/tpm.rs::an_answering_agent_is_polled_and_shuts_the_vm_down` `crates/orbivisor-reconciler/tests/tpm.rs::vms_without_an_answering_agent_shut_down_with_acpi` `crates/orbivisor-qemu/src/qga.rs::shutdown_without_a_reply_counts_as_sent` | 시험 |
| 에이전트로 끄지 못하면 곧바로 ACPI로 끈다 | `crates/orbivisor-driver/src/qemu.rs::agent_shutdown` | `crates/orbivisor-driver/src/qemu.rs::agent_stop_falls_back_to_acpi` | 시험 |
| 에이전트와의 말은 VM마다 한 번에 하나다 | `crates/orbivisor-driver/src/qemu.rs::agent_lock` `crates/orbivisor-driver/src/qemu.rs::file_session` `crates/orbivisor-driver/src/qemu.rs::guest_ping` `crates/orbivisor-driver/src/qemu.rs::agent_shutdown` `crates/orbivisor-qemu/src/qga.rs::Session` `crates/orbivisor-driver/src/qemu.rs::GUEST_FILE_LOCK_WAIT` `crates/orbivisor-reconciler/src/worker.rs::guest_hung` | `crates/orbivisor-driver/src/qemu.rs::the_agent_lock_covers_only_the_freeze_window` `crates/orbivisor-qemu/src/qga.rs::a_hanging_agent_times_out_and_a_new_session_resyncs` `crates/orbivisor-reconciler/tests/ha.rs::a_guest_busy_freezing_is_not_hung` | 시험 |
| 얼린 채 남은 게스트는 다음에 물을 때 먼저 녹인다 | `crates/orbivisor-driver/src/qemu/agent.rs::thaw_left` `crates/orbivisor-driver/src/qemu/agent.rs::thaw_tries` `crates/orbivisor-driver/src/qemu/agent.rs::Freezer` `crates/orbivisor-driver/src/qemu/agent.rs::THAW_WINDOW` `crates/orbivisor-driver/src/qemu/agent.rs::THAW_LEFT_WINDOW` | `crates/orbivisor-driver/src/qemu.rs::file_systems_left_frozen_are_thawed_by_the_next_poll` `crates/orbivisor-driver/src/qemu.rs::reattaching_thaws_file_systems_left_frozen` `crates/orbivisor-driver/src/qemu.rs::an_abandoned_freeze_keeps_the_agent_lock_until_thawed` | 시험 |
| Orbivisor 에이전트는 qemu-ga 규약으로 답하고 포트를 스스로 다시 연다 | `crates/orbivisor-agent/src/main.rs::run` `crates/orbivisor-agent/src/main.rs::open_port` `crates/orbivisor-agent/src/proto.rs::LineReader` `crates/orbivisor-agent/src/agent.rs::FROZEN_ALLOWED` `crates/orbivisor-agent/src/agent.rs::health` `crates/orbivisor-qemu/src/qga.rs::health` `crates/orbivisor-driver/src/qemu.rs::guest_health` `crates/orbivisor-qemu/src/qga.rs::failed_names` | `crates/orbivisor-agent/tests/qga_compat.rs::guest_info_is_filled` `crates/orbivisor-agent/src/agent.rs::sync_ping_and_unknown_commands` `crates/orbivisor-agent/src/proto.rs::an_overlong_line_is_dropped_once_and_the_next_line_works` `crates/orbivisor-agent/src/agent.rs::a_frozen_agent_refuses_file_commands` `crates/orbivisor-agent/tests/qga_compat.rs::orbivisor_hello_metrics_and_health` `crates/orbivisor-agent/src/agent.rs::health_checks_share_one_deadline` `crates/orbivisor-driver/src/qemu.rs::guest_health_names_only_the_failed_checks` | 시험 |
| Orbivisor 에이전트는 정책 파일이 막은 일을 하지 않는다 | `crates/orbivisor-agent/src/policy.rs::denies` `crates/orbivisor-agent/src/policy.rs::allows_file` `crates/orbivisor-agent/src/policy.rs::ALWAYS_ALLOWED` `crates/orbivisor-agent/src/agent.rs::COMMANDS` `crates/orbivisor-agent/src/main.rs::run` `crates/orbivisor-agent/src/agent.rs::dispatch` `crates/orbivisor-agent/src/patch.rs::resume` | `crates/orbivisor-agent/tests/qga_compat.rs::the_host_client_sees_the_commands_and_the_policy` `crates/orbivisor-agent/tests/qga_compat.rs::exec_runs_allowed_programs_only` `crates/orbivisor-agent/tests/qga_compat.rs::file_restore_writes_inside_the_allowed_paths` `crates/orbivisor-agent/src/policy.rs::deny_and_path_prefixes` `crates/orbivisor-agent/src/policy.rs::the_default_policy_opens_only_what_file_restore_uses` `crates/orbivisor-agent/src/policy.rs::a_bad_policy_is_an_error_and_a_missing_one_is_the_default` `crates/orbivisor-agent/src/agent.rs::policy_denies_and_guest_info_says_so` | 시험 |
| Orbivisor 에이전트는 얼리기 앞뒤에 훅을 돌린다 | `crates/orbivisor-agent/src/agent.rs::run_hooks` `crates/orbivisor-agent/src/agent.rs::freeze` `crates/orbivisor-agent/src/agent.rs::thaw` `crates/orbivisor-agent/src/exec.rs::scripts_in` `crates/orbivisor-qemu/src/qga.rs::FREEZE_TIMEOUT` | `crates/orbivisor-agent/src/agent.rs::hooks_run_around_a_freeze_and_a_failing_pre_freeze_hook_aborts_it` `crates/orbivisor-agent/src/agent.rs::a_hook_over_its_time_limit_fails` `crates/orbivisor-agent/src/agent.rs::windows_hooks_run_and_freeze_reports_that_it_cannot_hold_vss` `crates/orbivisor-agent/src/exec.rs::scripts_are_listed_in_order_and_run` | 시험 |
| CLI는 게스트 정보를 줄과 표로 보인다 | `crates/orbivisorctl/src/firmware.rs::guest` `crates/orbivisorctl/src/firmware.rs::guest_state_line` `crates/orbivisorctl/src/firmware.rs::guest_lines` | `crates/orbivisorctl/src/firmware.rs::guest_info_is_shown_as_lines_and_tables` `crates/orbivisorctl/src/cli.rs::firmware_reset_and_guest_requests` | 시험 |
| CLI는 비밀번호를 인자로 받지 않는다 | `crates/orbivisorctl/src/firmware.rs::guest_password` `crates/orbivisorctl/src/firmware.rs::read_guest_password` | `crates/orbivisorctl/src/firmware.rs::the_password_is_the_first_line_of_stdin` `crates/orbivisorctl/src/cli.rs::firmware_reset_and_guest_requests` | 시험 |
| 웹의 게스트 탭은 알린 정보나 답하지 않은 까닭을 보인다 | `web/src/vms/VmGuest.tsx::VmGuestCard` `web/src/vms/VmGuest.tsx::VmGuestTab` `web/src/vms/AgentCapabilities.tsx::AgentCapabilities` `web/src/vms/guest.ts::useGuest` | `web/src/vms/VmGuest.test.tsx` `web/src/vms/guest.test.ts` | 시험 |
| 웹은 새로 고침과 비밀번호 창을 서버 규칙에 맞춘다 | `web/src/vms/VmGuest.tsx::GuestPasswordDialog` `web/src/vms/VmGuest.tsx::VmGuestTab` `web/src/vms/guest.ts::guestPasswordErrors` `web/src/vms/facts.ts::useGuestInfos` | `web/src/vms/VmGuest.test.tsx` `web/src/vms/guest.test.ts` | 시험 |
| VM 메모리 비율은 게스트가 알려 준 전체와 사용 가능량으로 구한다 | `web/src/vms/facts.ts::guestMemory` `web/src/vms/UsageCell.tsx::UsageCell` `web/src/dashboard/VmUsageWidget.tsx::UsageCell` `web/src/vms/detail/OverviewTab.tsx::UsageTiles` | `web/src/vms/UsageCell.test.tsx` `web/src/vms/detail/VmDetail.test.tsx` `web/src/dashboard/Home.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 게스트 패치 확인과 설치의 별도 정책 조건을 반영했다. 해당 경계는 코드 대조다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-18-vtpm-secure-boot-guest-agent-design.md`(§8·§9)와 계획 59가 채널, 게스트 정보, 에이전트 종료,
    비밀번호 바꾸기, 기능 `guest-agent`를 만들었다.
  - 설계 `docs/superpowers/specs/2026-12-10-guest-tools-design.md`(§5·§6)와 계획 96이 Orbivisor 에이전트, 둘째 포트, 게스트 안 지표, 정책 파일,
    훅을 더했다.
- **실기 확인**: `crates/orbivisord/tests/vtpm.rs`의 실제 게스트 시험은 Ubuntu 게스트의 호스트 이름·OS 읽기와 에이전트 종료를 보지만, 게스트에
  `qemu-guest-agent`가 깔리지 않으면 건너뛴다. 계획 96은 Windows·FreeBSD 게스트를 CI에서 보지 않고 실험실 손 확인으로 남겼다.
- **문서와 코드의 차이**:
  - `docs/guide/guest-tools.md` — Orbivisor 포트가 답하지 않으면 5분 뒤 다시 묻는다 — 코드는 정보 수집이나 게스트 감시가 물을 때만
    다시 확인하고, 켜거나 다시 부팅한 뒤 5분 동안은 그 가장 짧은 간격이 10초다.
  - `docs/guide/vms.md` 게스트 에이전트 — VM 요약의 "게스트 에이전트" 카드가 게스트 정보를 보인다 — 웹 시험은 개요가 게스트에 묻지 않고, 알린
    정보는 게스트 탭 맨 위에 보인다고 단언한다.
  - 같은 절의 CLI 예 — `collected:` 줄이 초까지 보인다 — 코드는 분까지만 찍는다.
  - 같은 절(설계 §9도 같다) — 비밀번호 바꾸기 권한은 `Write` Vm — 코드는 `vm.config`다.
  - 설계 2026-12-10 §6 — Prometheus 이름 `orbivisor_vm_guest_mem_available_bytes`·`orbivisor_vm_guest_cpu_percent`와 파일 시스템 지표 — 코드의
    이름은 위 요구사항의 셋이고 파일 시스템 지표는 없다.
  - 설계 2026-12-10 §5.3 — 훅 명령 `orbivisor-hooks`, 건강 검사를 HA 게스트 감시가 쓴다 — 앱 감시에서 `orbivisor-health`를 호출한다. 훅은 얼리기 명령이 직접 돌린다.
  - `docs/guide/vms.md` 게스트 에이전트의 "넣지 않은 것" — VM 목록의 IP 열은 없다 — 웹 VM 목록에 IP 열과 OS 열이 있다.
  - 같은 절 — `guest-exec`도 `guest-file-*`도 넣지 않았다 — 그대로 부르는 API는 없지만 노드가 파일 되돌리기, NIC 주소 다시 올리기, GPU 지표에
    이 명령들을 쓴다. 같은 절의 NIC 문단도 `guest-exec`를 쓴다고 적는다.
  - 같은 절의 fs-freeze — Windows는 VSS로 일관된 시점이 된다 — Windows의 Orbivisor 에이전트는 얼리지 못하고 오류로 답한다. `docs/guide/guest-tools.md`의
    한계는 코드와 같다.
  - 설계 2026-12-10 §5.2 — Windows는 VSS 요청자로 얼리고 Linux 비밀번호는 `chpasswd -e`(해시)로 바꾼다 — Windows는 오류로 답하고, 호스트가 늘
    `crypted: false`로 보내 Linux는 `-e` 없이 `chpasswd`를 돌린다.
  - 설계 2026-12-10 §5.3·§6 — 지표에 파일 시스템 사용과 NVIDIA GPU가, 정보에 `agent {kind, version, policy}`가 있다 — 호스트는 에이전트가 보낸
    `filesystems`를 읽지 않고 GPU 칸은 없으며, 정보에는 `agent_kind`와 `agent_version`만 있다.
  - `crates/orbivisor-types/src/guest.rs::GuestMetrics`의 주석 — 첫 표본에는 CPU 사용률이 없다 — 세 OS의 에이전트가 첫 표본에 0을 보내 정보와
    Prometheus에 0으로 나온다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 앱 검사 중 정보 수집 연기와 해동 훅의 추가 기한, 최초 해동과 후속 해동의 시간 차이는 코드로 확인했다.
  - 호스트가 음수·소수 한도를 거절하는 조건과 실패 이름의 개수·문자 제한은 코드에서 확인했다.
  - 앱 감시의 호스트 호출에서 35초 제한은 코드에서 확인했다.
  - 게스트 정보 읽기: "끄는 중이거나 켜는 중인 VM", "없는 VM".
  - 게스트 에이전트를 켜고 끄기: 얼리기와 끄는 방법만 바꿀 때 보류가 없다는 것(시험은 200만 본다), "게스트 감시가 이미 채널을 달았다".
  - 노드는 도는 VM의 게스트 정보를 60초마다 모은다: "에이전트가 잠시 답하지 않는다", 60초라는 간격 자체.
  - 꺼지거나 떠난 VM의 정보: 시험은 끈 뒤 지우는 것만 본다. 새 QEMU로 바뀜, 노드를 떠남, 채널이 없어짐은 코드로만 확인했다.
  - 새로 묻기는 VM마다 5초에 한 번이다: "새로 묻기가 실패한다".
  - 다른 노드에서 도는 VM은 그 노드에 묻는다: 3초·25초 한도.
  - 게스트가 알린 OS 이름: "이름에 판이 있거나 이름이 없다"(웹의 같은 규칙만 시험이 있다).
  - Orbivisor 에이전트가 답하면 그 포트를 쓴다: 다시 부팅한 뒤 포트를 다시 고르는 것, 실제로 다시 확인하는 때(시험은 간격 판정만 본다).
  - 비밀번호를 바꾸지 못하면 까닭을 답한다: 15초 한도, 없는 VM의 404.
  - 모든 노드가 기능을 알 때만 쓴다: "정보 읽기는 막지 않는다".
  - 에이전트가 답한 VM은 에이전트로 끈다: "게스트 감시만 켠 VM", 게스트 감시에 답한 것도 답한 것으로 치는 것.
  - 에이전트와의 말은 VM마다 한 번에 하나다: 오류 글의 전체(시험은 `busy`가 든 것까지 본다), 비밀번호와 종료의 2초, 파일 일의 160초.
  - 얼린 채 남은 게스트: "녹이기가 거듭 실패한다", 정보 수집과 파일 일이 먼저 녹이는 것(시험은 ping으로 본다).
  - Orbivisor 에이전트의 규약과 포트: 포트를 고르는 차례와 0.5초·2초 뒤 다시 열기, 얼어 있는 동안의 비밀번호 거절, 건강 검사의 30초.
  - 정책 파일: 종료 코드 1(정책 읽기가 오류인 것만 시험이 있다), `deny`에 적은 다섯 가운데 `guest-ping`과 `guest-info`가 아닌 셋.
  - 훅: "데이터베이스를 멈추는 훅"의 성공한 차례(시험은 실패 경로만 본다), Windows의 버퍼 내리기. "FreeBSD 게스트"는 Linux가 아닌 곳에서 돌린 시험만
    본다.
  - CLI: "꺼진 VM"의 종료 코드 0, "JSON 출력", "두 번 넣은 값이 다르다", 비밀번호를 인자로 받지 않는 것.
  - 웹의 게스트 탭: 60초마다 다시 읽기, 설치 상태가 `pending`인 때.
  - 웹의 새로 고침과 비밀번호 창: 채널이 있는 VM의 개요(시험은 채널이 없는 VM으로 본다), 다른 화면이 읽는 것, `Administrator`가 채워지는 것.
- **다루지 않는 것**:
  - 디스크 스냅샷 때 게스트 파일 시스템을 얼릴지와 그 경고(남은 것을 녹이기는 이 스펙) — `vm-snapshots`, 백업의 얼리기 — `backups`, 복제 회차의 얼리기 — `local-replication`
  - 끄기 요청 뒤 `acpi_timeout_secs`가 지나 강제로 끄기와 전원 Task — `vm-power`
  - 스펙 고치기의 공통 규칙과 웹 저장 막대 — `vm-config`, 보류의 공통 규칙과 새 vCPU·메모리를 게스트에서 켜기 — `vm-hotplug`
  - 에이전트 자동 설치·종류·둘째 포트 달기·다시 깔기와 도구 ISO — `guest-tools`, 켜진 VM의 에이전트 업데이트 — `guest-agent-update`, 만들기 화면 — `vm-create-wizard`, cloud-init — `install-media`
  - 게스트에 파일 쓰기와 `GET /vms/{key}/guest/restore-caps` — `guest-file-restore`, NIC 주소를 게스트에 다시 올리기 — `live-nic-ip`
  - 게스트에서 읽는 GPU 지표 — `gpu-monitoring`, Prometheus 끝점·권한 — `prometheus`, 지표 저장과 그래프 — `metrics`·`metrics-history`
  - 게스트 감시(`ha.guest_watch`)로 멈춘 VM을 되살리기 — `ha-recovery`, 호스트가 꺼질 때의 종료 정책 — `host-shutdown`(이때 도는 HA VM은 노드가
    에이전트 설정과 상관없이 ACPI로 끈다: `crates/orbivisord/src/member.rs::stop_ha_vms`)
  - 감사 로그 조회 — `audit-log`, Task 공통 규칙 — `tasks`
  - `guest_agent`가 든 백업의 받기·복원을 옛 노드가 있을 때 막기 — `backup-copies`(받기), `backup-restore`(복원)
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음. `guest-agent-update`와 함께 적힌 것은
  Q-287·Q-289다):
  - 결함 의심: 라이브 마이그레이션 중인 VM을 꺼진 것으로 본다. 지금 동작 — API는 phase가 `running`·`stopping`일 때만 도는 VM으로 보아,
    `migrating`이면 게스트 정보는 `not_running`이고 비밀번호는 409 `vm_not_running`이다. 의심하는 까닭 — 옮기는 동안에도 원본 QEMU와 게스트는
    돌고, 웹 목록은 `migrating`도 도는 VM으로 보고 묻는다. 앵커 — `crates/orbivisor-api/src/guest.rs::running_node`.
  - 결함 의심: 시간을 넘긴 물음 뒤에도 같은 연결로 에이전트 종류를 묻는다. 지금 동작 — 다섯 명령 가운데 하나가 시간을 넘기면 모은 데까지
    돌려주고, 드라이버는 그 연결로 `orbivisor-hello`를 보낸다. 늦게 온 앞 답을 hello의 답으로 읽으면 `qemu-ga`를 `orbivisor`로 적을 수 있고,
    거의 빈 정보가 앞 정보를 덮는다. 명령 도중에 연결이 끊겨도 수집은 성공으로 끝나고, hello도 실패해 Orbivisor 에이전트를 `qemu_ga`로 적는다. 의심하는 까닭 — 시간을 넘긴 연결은 버린다는 것이 `qga.rs`의 전제다. 앵커 —
    `crates/orbivisor-driver/src/qemu.rs::guest_info`, `crates/orbivisor-qemu/src/qga.rs::guest_info`.
  - 결함 의심: 에이전트가 거절한 값을 "답하지 않았다"고 알린다. 지금 동작 — API가 받는 비밀번호 안의 줄바꿈이나 사용자 이름의 `:`를 Orbivisor
    에이전트가 거절하면 409 `guest_agent_unavailable`에 `did not answer`가 든 글이 나온다. 정책이 막은 명령이나 없는 사용자도 같다. 대장 `Q-289`. 도구 ISO를 읽지 못한
    오류가 에이전트 오류로 보이는 것(`guest-agent-update`)도 같은 번호다. 의심하는 까닭 — 에이전트는 답했고, 고칠 것은 입력이다.
    앵커 — `crates/orbivisor-api/src/guest.rs::agent_error`, `crates/orbivisor-types/src/guest.rs::validate_guest_password`.
  - 결함 의심: 멈춘 에이전트의 지표가 Prometheus에 계속 지금 값으로 나온다. 지금 동작 — 답이 없으면 앞 정보를 두고, Prometheus는 모은 때를 보지 않고
    그 `metrics`를 낸다. 의심하는 까닭 — 같은 저장소의 게스트 GPU 지표는 90초가 지나면 버린다. 앵커 — `crates/orbivisor-api/src/prometheus.rs::guest_families`,
    `crates/orbivisord/src/guest.rs::GUEST_GPU_MAX_AGE`.
  - `Q-291`의 10초 제한은 해소됐다. `crates/orbivisor-qemu/src/qga.rs::FREEZE_TIMEOUT`은 75초이고 사전 훅 전체의 기본 기한은 60초다.
  - 결함 의심: 웹의 게스트 카드가 기본 설정의 VM을 얼리지 않는 것으로 보인다. 지금 동작 — 서버는 `freeze_fs`가 참이면 칸을 빼고, 카드는 없는 칸을 거짓으로
    읽는다. `guest_agent`가 `{}`인 VM이 그렇다. 의심하는 까닭 — 같은 웹의 편집 폼과 CLI `vm get`은 없는 칸을 켬으로 본다. 앵커 —
    `web/src/vms/VmGuest.tsx::settingLine`, `web/src/vms/form.ts`, `crates/orbivisor-types/src/vm.rs::GuestAgentSpec`.
  - 의문: 실행 중에 `guest_agent`를 스펙에서 뺀 VM. API는 도는 하드웨어의 채널을 인정하지만 노드의 정보 읽기는 스펙만 본다. 그래서 다시 시작할 때까지
    정보는 `no_agent`인데 비밀번호는 바뀐다. 의도인지 확인하지 못했다. 앵커 — `crates/orbivisor-api/src/guest.rs::has_channel`,
    `crates/orbivisord/src/guest.rs::info`.
  - 의문: 비밀번호 바꾸기와 에이전트 종료는 마지막에 고른 포트를 그대로 쓴다. Orbivisor 에이전트가 막 멈췄으면 다음 수집이 포트를 다시 고를 때까지
    비밀번호 바꾸기는 `qemu-ga`가 돌고 있어도 409다(종료는 ACPI로 넘어간다).
  - 의문: 새로 묻기는 명령마다 5초까지 기다려 가장 나쁠 때 25초 한도에 닿을 수 있다. 그때 다른 노드의 VM은 모아 둔 정보가 있어도 `unreachable`이다.
  - Q-296 해소. 앱 감시 모드가 `crates/orbivisor-qemu/src/qga.rs`에서 `orbivisor-health`를 호출한다.
- **증분 근거** — 게스트 계산 함수는 이동 중에도 값을 받을 수 있다. VM 목록과 개요는 실행 중이며 사용 지표를 읽은 경우에 값을 표시한다. 가용량 초과와 전체 0은 [별도 모의 시험](../../reviews/93aabc94/reproduction.md)으로 확인했다.
