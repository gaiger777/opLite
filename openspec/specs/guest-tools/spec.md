# guest-tools

> 기준 main `79184548` (2026-12-27) · 도메인 compute · 계보 계획 96, 129, 140, 141, 96-8, 175 · 안내서 `docs/guide/guest-tools.md#자동-설치-켜기`

## Purpose

게스트 도구는 VM 안에 게스트 에이전트를 까는 일을 맡는다. 자동 설치를 켠 VM은 켤 때 노드가 도구 CD를 달고 cloud-init으로 설치 스크립트를
돌리므로 망이 끊긴 곳에서도 에이전트가 깔린다. VM 운영자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 자동 설치와 다시 깔기는 모든 노드가 기능을 알릴 때만 받는다

API는 `guest-tools`를 알리지 않은 노드가 있으면 `guest_agent.install`이 참이거나 `guest_agent.kind`가 `auto`가 아닌 VM 스펙과 다시 깔기를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 자동 설치나 종류를 적은 VM

- **GIVEN** `guest-tools`를 알리지 않은 노드가 있다
- **WHEN** `guest_agent`를 `{"install": true}`나 `{"kind": "orbivisor"}`로 적어 VM을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 기본값만 쓴 VM

- **GIVEN** 같은 클러스터다
- **WHEN** `guest_agent`를 `{}`로 적어 VM을 만든다
- **THEN** 201이다

### Requirement: 기본값인 자동 설치와 종류는 스펙에 남기지 않는다

API는 `guest_agent.install`의 기본값을 거짓, `guest_agent.kind`의 기본값을 `auto`로 보고 기본값인 칸을 VM 스펙에 쓰지 않아야 한다(SHALL).

#### Scenario: 기본값이 아닌 값

- **WHEN** `guest_agent`를 `{"install": true, "kind": "orbivisor"}`로 적는다
- **THEN** 스펙에 두 칸이 그대로 남는다

#### Scenario: 모르는 종류

- **WHEN** `guest_agent.kind`를 `vmware`로 적는다
- **THEN** 스펙으로 풀지 못해 400이다(받는 값은 `auto`, `qemu_ga`, `orbivisor`다)

### Requirement: 자동 설치나 orbivisor 종류는 둘째 에이전트 포트를 단다

노드는 `guest_agent.install`이 참이거나 `guest_agent.kind`가 `orbivisor`인 VM을 켤 때 `org.qemu.guest_agent.0`과 같은 virtio-serial 장치에 둘째
포트 `io.orbivisor.agent.0`을 달아야 한다(SHALL).

#### Scenario: PCI 장치는 늘지 않는다

- **WHEN** 자동 설치를 켠 VM을 켠다
- **THEN** 둘째 포트는 `bus=qgaser.0`에 붙고, PCI 장치 수는 포트가 없을 때와 같다

#### Scenario: qemu_ga만 고른다

- **WHEN** `install` 없이 `kind`만 `qemu_ga`로 적는다
- **THEN** 둘째 포트를 달지 않는다

#### Scenario: 도는 VM에서 켠다

- **GIVEN** 게스트 에이전트를 켜지 않은 실행 중인 VM이다
- **WHEN** 자동 설치를 켠다
- **THEN** 보류 항목에 `guest_agent`(`off` → `on`)와 `agent_port`(`off` → `on`)가 나오고, 껐다 켜야 포트가 생긴다

### Requirement: 노드는 자기 판과 같은 도구 ISO를 먼저 고른다

노드는 도구 디렉터리의 `orbivisor-guest-tools-<판>.iso` 가운데 자기 빌드와 판이 같은 것을, 없으면 판 번호가 가장 높은 것을 골라 판과 SHA-256을
노드 상태 `guest_tools`로 알려야 한다(SHALL).

#### Scenario: 같은 판이 없다

- **GIVEN** 디렉터리에 `orbivisor-guest-tools-0.0.9.iso`, `orbivisor-guest-tools-0.0.10.iso`, `other.iso`가 있다
- **WHEN** 노드가 ISO를 찾는다
- **THEN** 판 `0.0.10`를 고르고, 자기 빌드와 같은 판의 파일이 생기면 그것을 고른다

#### Scenario: ISO가 없다

- **WHEN** 디렉터리가 없거나 이름이 맞는 파일이 없다
- **THEN** 노드 상태에 `guest_tools`가 없다

#### Scenario: 디렉터리를 정하지 않았다

- **WHEN** 노드 설정에 `[guest_tools] dir`이 없다
- **THEN** Linux는 `/usr/share/orbivisor/guest-tools`, macOS는 데이터 디렉터리의 `guest-tools`를 본다

### Requirement: 노드마다 가진 도구 ISO를 보인다

API는 `GET /guest-tools`에 증인 노드를 뺀 노드마다 이름과 도구 ISO의 판·SHA-256을 이름순으로 답하고, ISO가 없는 노드는 `tools`를 `null`로
답해야 한다(SHALL).

#### Scenario: ISO가 있는 노드와 없는 노드

- **WHEN** 도구 ISO가 없는 노드에서 부르고, 그 노드가 판 `1.0.0`을 알린 뒤 다시 부른다
- **THEN** 둘 다 200이고 `tools`는 처음에 `null`, 다음에 `version`이 `1.0.0`인 객체다

#### Scenario: 권한

- **WHEN** 루트의 `cluster.read`가 없는 사용자가 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 설치가 끝나지 않은 VM은 켤 때마다 도구 CD를 단다

노드는 `guest_agent.install`이 참이고 설치 상태가 `done`이 아닌 VM을 켤 때 자기 도구 ISO를 도구 CD로 달고 `status.guest_tools.state`를
`installing`으로 써야 한다(SHALL).

#### Scenario: 처음 켠다

- **GIVEN** 노드에 도구 ISO가 있고 VM `web`은 자동 설치와 cloud-init을 쓴다
- **WHEN** `web`을 켠다
- **THEN** 도구 드라이브에 노드의 ISO가 들어 있고 상태는 `installing`, `status.hardware.tools_cd`는 참이다

#### Scenario: 실패한 뒤 다시 켠다

- **GIVEN** 설치 상태가 `failed`다
- **WHEN** VM을 껐다 켠다
- **THEN** 도구 CD를 다시 달고 `installing`부터 다시 한다

#### Scenario: cloud-init이 없는 VM

- **WHEN** cloud-init이 없는 자동 설치 VM을 켠다
- **THEN** 도구 CD만 달고 상태는 `installing`이다. 사용자가 게스트 안에서 설치 스크립트를 돌린다

#### Scenario: 메모리 스냅샷으로 되살린다

- **WHEN** 메모리를 담은 스냅샷으로 VM을 되살린다
- **THEN** 도구 ISO를 넣지 않고 씨앗에 설치 부분도 더하지 않는다. 장치는 스냅샷을 찍을 때 그대로다

#### Scenario: 도구 드라이브의 자리

- **GIVEN** 자동 설치를 켠 q35 VM에 CD-ROM 드라이브 하나와 cloud-init이 있다
- **WHEN** VM을 켠다
- **THEN** 도구 드라이브(`tools-dev`)는 CD-ROM과 cloud-init 씨앗 다음 SATA 포트에 붙고 `bootindex`가 없다
- **AND** VM 스펙의 `cdroms`에는 나타나지 않는다

#### Scenario: 복제본

- **GIVEN** 원본 VM은 자동 설치를 켰고 설치 상태가 `done`이다
- **WHEN** 원본을 복제한 VM을 처음 켠다
- **THEN** `guest_agent.install`은 물려받지만 설치 상태는 물려받지 않아, 도구 CD를 달고 `installing`부터 한다

### Requirement: 씨앗에 설치 부분을 더하되 인스턴스는 그대로 둔다

노드는 도구 CD를 단 VM의 cloud-init 씨앗에 설치 스크립트를 도는 부분을, `guest_os`가 `windows`면 user-data에 아니면 vendor-data에 MIME
multipart로 더하고, 사용자가 쓴 내용과 instance-id는 그대로 두어야 한다(SHALL).

#### Scenario: 사용자 vendor-data가 있는 Linux VM

- **GIVEN** 사용자 vendor-data가 `#cloud-config`로 시작한다
- **WHEN** 종류 `orbivisor`로 설치 부분을 더한다
- **THEN** 앞 부분은 사용자 내용 그대로(`text/cloud-config`)이고 뒤 부분은 둘째 줄이 `set -- orbivisor`인
  `text/x-shellscript`(`orbivisor-guest-tools.sh`)다
- **AND** instance-id는 바뀌지 않는다

#### Scenario: 이미 MIME인 vendor-data

- **WHEN** 사용자 vendor-data가 `Content-Type:`으로 시작한다
- **THEN** 머리까지 통째로 한 부분으로 넣는다

#### Scenario: Windows VM

- **WHEN** `guest_os`가 `windows`인 VM이다
- **THEN** user-data를 감싸 `#ps1_sysnative`로 시작하는 `orbivisor-guest-tools.ps1` 부분을 더하고 vendor-data는 그대로 둔다

### Requirement: 에이전트가 처음 답하면 설치를 끝낸다

노드는 자동 설치를 켠 VM의 에이전트(종류가 `orbivisor`면 Orbivisor 에이전트)가 처음 답하면 설치 상태를 `done`으로 쓰고 답한 에이전트의 종류와
판을 남기며, 다음 시작부터는 도구 CD도 설치 부분도 달지 않아야 한다(SHALL).

#### Scenario: 첫 답

- **GIVEN** `installing`인 VM이다
- **WHEN** Orbivisor 에이전트가 판 `9.2.0`으로 답한다
- **THEN** 상태는 `done`, `agent`는 `orbivisor`, `version`은 `9.2.0`이고 도구 CD의 매체를 뺀다(드라이브는 빈 채 남는다)

#### Scenario: 끝난 뒤 다시 켠다

- **GIVEN** 상태가 `done`이다
- **WHEN** VM을 껐다 켠다
- **THEN** 도구 드라이브가 없고 vendor-data에 설치 부분이 없으며 상태는 `done` 그대로다

#### Scenario: 이미지에 깔린 qemu-ga가 먼저 답한다

- **GIVEN** `kind`가 `orbivisor`인 VM의 이미지에 qemu-ga가 깔려 있다
- **WHEN** qemu-ga가 답한다
- **THEN** 상태는 `installing` 그대로이고 도구 CD도 남으며, Orbivisor 에이전트가 답해야 `done`이 된다

#### Scenario: 에이전트가 이미 답하는 VM에서 자동 설치를 켠다

- **GIVEN** 게스트 에이전트가 답하는 실행 중인 VM이고 종류는 `auto`다
- **WHEN** `guest_agent.install`을 켠다
- **THEN** 다시 켜거나 도구 CD를 달지 않아도 다음 게스트 정보 수집(60초마다)에서 상태가 `done`이 된다

#### Scenario: 끝난 뒤 종류를 바꾼다

- **GIVEN** `kind`가 `auto`이고 상태가 `done`(`agent`는 `qemu_ga`)이다
- **WHEN** `kind`를 `orbivisor`로 바꾸고 VM을 껐다 켠다
- **THEN** 도구 CD를 달지 않고 상태는 `done` 그대로다. 새 종류를 깔려면 다시 깔기를 불러야 한다

### Requirement: 20분 안에 답이 없으면 실패로 남긴다

노드는 `installing`이 된 지 20분이 지나도록 에이전트가 답하지 않으면 설치 상태를 `failed`로 쓰고 까닭을 `error`에 남기되, VM을 끄지 않고 도구 CD도
빼지 않아야 한다(SHALL).

#### Scenario: 답이 없다

- **WHEN** 에이전트가 20분 동안 답하지 않는다
- **THEN** 상태는 `failed`이고 `error`에 `did not answer within 20 minutes`와 게스트 안 기록의 경로가 있다
- **AND** 도구 CD의 매체가 남아 손으로 깔 수 있다

#### Scenario: cloud-init이 없는 VM

- **WHEN** cloud-init이 없는 VM이 같은 시간을 넘긴다
- **THEN** `error`는 `the VM has no cloud-init; install the agent by hand from the OBVTOOLS CD`로 시작한다

#### Scenario: 늦게 답한다

- **GIVEN** 상태가 `failed`다
- **WHEN** 에이전트가 답한다
- **THEN** 상태가 `done`이 되고 도구 CD의 매체를 뺀다

### Requirement: 도구 ISO가 없는 노드는 VM을 켜고 설치 실패를 알린다

노드는 자기에게 도구 ISO가 없으면 자동 설치 VM을 도구 CD 없이 켜고 설치 상태를 `failed`로 써야 한다(SHALL).

#### Scenario: 꾸러미를 깔지 않은 노드

- **GIVEN** 노드에 도구 ISO가 없다
- **WHEN** 자동 설치 VM을 켠다
- **THEN** VM은 `running`이고 `guest_tools.error`는 `this node has no guest tools ISO (install the orbivisor-guest-tools package)`다

### Requirement: 끝난 뒤 바뀐 에이전트 판을 따라간다

노드는 설치 상태가 `done`인 VM에서 기록과 같은 종류의 에이전트가 다른 판을 알리면 `guest_tools.version`을 그 판으로 고쳐야 한다(SHALL).

#### Scenario: 다시 돈 설치가 판을 바꿨다

- **GIVEN** `done`이고 `agent`는 `orbivisor`, `version`은 `0.1.0`이다
- **WHEN** Orbivisor 에이전트가 판 `0.1.1`을 알린다
- **THEN** `version`은 `0.1.1`이고 상태는 `done` 그대로다

#### Scenario: 다른 종류가 답한다

- **GIVEN** 같은 VM이다
- **WHEN** qemu-ga가 답한다
- **THEN** 기록을 고치지 않는다

### Requirement: 설치 중인 VM은 같은 클러스터 안에서 라이브로 옮기지 않는다

API는 도구 CD를 달고 켠 VM의 설치 상태가 `installing`이면 같은 클러스터의 다른 노드로 옮기는 라이브 마이그레이션을 409 `vm_busy`로 거절해야
한다(SHALL).

#### Scenario: 설치 중에 옮긴다

- **WHEN** `installing`인 VM `web`에 `POST /vms/{key}/migrate`를 부른다
- **THEN** 409 `vm_busy`이고 문구에 `the guest agent is being installed from the guest tools CD`가 있다

#### Scenario: 설치가 끝났다

- **WHEN** 상태가 `done`이나 `failed`가 된 뒤 옮긴다
- **THEN** 이 까닭으로는 막지 않고, 대상 노드는 도구 드라이브를 빈 채로 단다

### Requirement: Linux와 FreeBSD 설치 스크립트는 종류대로 에이전트를 고른다

도구 CD의 Linux와 FreeBSD 설치 스크립트는 에이전트가 없는 게스트에서 종류가 `auto`면 배포판의 `qemu-guest-agent`를 깔고 그것이 안 될 때 CD의
Orbivisor 에이전트를 깔며, `qemu_ga`면 앞의 것만, `orbivisor`면 뒤의 것만 깔아야 한다(SHALL).

#### Scenario: auto이고 저장소에 닿는다

- **WHEN** 꾸러미 관리자가 `qemu-guest-agent`를 깐다
- **THEN** 그 서비스를 켜고 Orbivisor 에이전트는 깔지 않는다

#### Scenario: auto이고 망이 끊겼다

- **WHEN** 꾸러미 관리자가 실패한다
- **THEN** CD의 Orbivisor 에이전트를 `/usr/local/sbin/orbivisor-agent`에 놓고 서비스를 켜며 종료 코드는 0이다

#### Scenario: qemu_ga이고 망이 끊겼다

- **WHEN** 꾸러미 관리자가 실패한다
- **THEN** 종료 코드 1이고 Orbivisor 에이전트를 깔지 않는다

#### Scenario: 이미 qemu-ga가 돈다

- **GIVEN** 종류가 `auto`나 `qemu_ga`이고 `qemu-guest-agent`가 돌고 있다
- **WHEN** 스크립트를 돌린다
- **THEN** 아무것도 깔지 않고 종료 코드 0으로 끝난다

#### Scenario: FreeBSD

- **WHEN** FreeBSD 게스트에서 종류 `auto`로 돌린다
- **THEN** `pkg install`로 `qemu-guest-agent`를 깔고 `qemu_guest_agent_enable=YES`로 켜며, 안 되면 CD의 `freebsd/orbivisor-agent.amd64`를 깐다
- **AND** CD에 FreeBSD 바이너리가 없으면(CI가 만드는 ISO) 뒤의 길은 종료 코드 1이다

### Requirement: Windows 설치 스크립트는 드라이버를 먼저 보고 종류대로 MSI를 고른다

도구 CD의 Windows 설치 스크립트는 에이전트가 없는 게스트에서 VirtIO Serial 드라이버를 먼저 확인하고, 종류가 `auto`면 virtio-win CD의 qemu-ga MSI를
깔고 그것이 없거나 실패할 때 도구 CD의 Orbivisor 에이전트 MSI를 깔며, `qemu_ga`면 앞의 것만, `orbivisor`면 뒤의 것만 깔아야 한다(SHALL).

#### Scenario: 드라이버도 virtio-win CD도 없다

- **GIVEN** VirtIO Serial 드라이버가 없고 `guest-agent` 폴더가 있는 CD도 붙어 있지 않다
- **WHEN** 어느 종류로든 스크립트를 돌린다
- **THEN** 아무것도 깔지 않고 종료 코드 1로 끝나며, 기록에 `the VirtIO Serial driver is missing; attach the virtio-win ISO and run this again`이 남는다

#### Scenario: auto이고 virtio-win CD가 있다

- **GIVEN** VirtIO Serial 드라이버가 있고 virtio-win CD에 qemu-ga MSI가 있다
- **WHEN** 종류 `auto`로 돌린다
- **THEN** `msiexec /qn`으로 qemu-ga를 깔고 Orbivisor 에이전트는 깔지 않는다

#### Scenario: virtio-win CD가 없다

- **GIVEN** VirtIO Serial 드라이버가 있고 virtio-win CD는 없다
- **WHEN** 종류 `auto`와 `qemu_ga`로 각각 돌린다
- **THEN** `auto`는 도구 CD의 `windows\orbivisor-agent-<x64|arm64>.msi`를 깔고, `qemu_ga`는 종료 코드 1로 끝난다

### Requirement: 체크섬이 다른 에이전트는 깔지 않는다

도구 CD의 설치 스크립트는 Orbivisor 에이전트를 깔거나 바꾸려 할 때 그 체크섬이 CD의 `SHA256SUMS`와 다르면 깔거나 바꾸지 않고 종료 코드 1로
끝나야 한다(SHALL).

#### Scenario: Linux에서 처음 깐다

- **GIVEN** `SHA256SUMS`의 체크섬이 바이너리와 다르다
- **WHEN** 망이 끊긴 채 종류 `auto`로 돌린다
- **THEN** 종료 코드 1이고 `/var/log/orbivisor-tools.log`에 `checksum mismatch`가 남으며 바이너리를 놓지 않는다

#### Scenario: 이미 깔린 에이전트가 있다

- **GIVEN** Linux 게스트에 다른 판의 Orbivisor 에이전트가 깔려 있다
- **WHEN** 체크섬이 다른 CD로 종류 `auto`나 `orbivisor`를 돌린다
- **THEN** 종료 코드 1이고, 깔린 바이너리는 그대로이며 서비스를 다시 시작하지 않는다

#### Scenario: Windows와 FreeBSD

- **GIVEN** 에이전트가 없는 Windows나 FreeBSD 게스트다
- **WHEN** CD의 Orbivisor 에이전트를 깔려는데 MSI나 바이너리의 체크섬이 다르다
- **THEN** 깔지 않고 종료 코드 1로 끝난다

#### Scenario: Orbivisor 에이전트를 건드리지 않는다

- **GIVEN** `SHA256SUMS`의 체크섬이 Orbivisor 에이전트와 다르다
- **WHEN** 종류 `auto`로 돌렸는데 qemu-ga가 이미 돌거나 배포판에서 깔린다
- **THEN** 체크섬을 보지 않고 종료 코드 0이다

### Requirement: 깔린 Orbivisor 에이전트를 갱신할 때 정책과 서비스 파일을 보존한다

Linux 설치 스크립트는 종류가 `orbivisor`이거나, `auto`이고 qemu-ga가 돌지 않을 때, 이미 깔린 Orbivisor 에이전트가 CD의 것과 다르면 바이너리를
바꾼 뒤 서비스를 다시 시작하고, 정책 파일과 서비스 파일은 덮지 않아야 한다(SHALL).

#### Scenario: CD의 것과 다르다

- **GIVEN** 옛 바이너리와 게스트 주인이 고친 `policy.toml`이 있다
- **WHEN** qemu-ga가 돌지 않는 게스트에서 종류 `auto`로 돌린다
- **THEN** 바이너리는 CD의 것이 되고 `policy.toml`은 그대로이며 기록에 `updated orbivisor-agent`가 남는다

#### Scenario: CD의 것과 같다

- **WHEN** 깔린 바이너리의 SHA-256이 CD의 것과 같다
- **THEN** 서비스를 다시 시작하지 않고 종료 코드 0이다

#### Scenario: Windows와 FreeBSD

- **WHEN** 종류가 `orbivisor`이거나 `auto`이고 qemu-ga가 돌지 않으며, Orbivisor 에이전트가 이미 깔려 있다
- **THEN** 판이 달라도 바꾸지 않고 `orbivisor-agent is already installed`를 남기며 종료 코드 0이다

#### Scenario: 깔린 에이전트를 보지 않는 종류

- **GIVEN** Linux 게스트에 CD와 다른 Orbivisor 에이전트가 깔려 있다
- **WHEN** 종류 `qemu_ga`로 돌리거나, 종류 `auto`로 돌렸는데 qemu-ga가 이미 돈다
- **THEN** Orbivisor 에이전트의 바이너리를 바꾸지 않는다

### Requirement: Orbivisor 에이전트는 서비스로 깔고 게스트 주인의 정책을 지킨다

도구 CD의 설치 스크립트와 MSI는 Orbivisor 에이전트를 부팅 때 뜨는 서비스로 등록해 켜고, 이미 있는 정책 파일 `policy.toml`은 덮지 않아야 한다(SHALL).

#### Scenario: Linux에서 처음 깐다

- **WHEN** Orbivisor 에이전트가 없던 Linux 게스트에 깐다
- **THEN** systemd면 `orbivisor-agent.service`(`Restart=always`, `RestartSec=2`)를 놓고 `systemctl enable --now`로, OpenRC면 `rc-update add`로 켠다
- **AND** `/etc/orbivisor-agent`에 `policy.toml`과 훅·건강 검사 폴더를 만든다

#### Scenario: 정책 파일이 이미 있다

- **GIVEN** 게스트 주인이 고친 `policy.toml`이 있고 에이전트는 깔려 있지 않다
- **WHEN** Linux나 FreeBSD 설치 스크립트, Windows의 MSI가 에이전트를 깐다
- **THEN** `policy.toml`은 그대로다

#### Scenario: Windows 서비스

- **WHEN** Windows에서 MSI를 깐다
- **THEN** 서비스 `OrbivisorAgent`가 LocalSystem과 자동 시작으로 등록되고, 죽으면 5초 뒤 다시 뜬다

#### Scenario: Windows의 데이터 폴더

- **WHEN** MSI가 `%ProgramData%\Orbivisor`를 만든다
- **THEN** 상속을 끊고 SYSTEM과 Administrators만 쓰게, Users는 읽기만 하게 한다(에이전트가 이 안의 훅과 건강 검사를 SYSTEM으로 돌린다)
- **AND** MSI를 지워도 폴더와 `policy.toml`은 남는다

### Requirement: 도구 ISO는 같은 입력이면 같은 바이트다

ISO 만들기 스크립트는 같은 입력과 같은 시각이면 바이트까지 같은 ISO를 만들고, 이름표 `OBVTOOLS`와 담은 파일의 체크섬 목록 `SHA256SUMS`를 넣어야
한다(SHALL).

#### Scenario: 두 번 만든다

- **GIVEN** 저장소의 커밋이 같다(`VERSION` 둘째 줄에 커밋이 들어간다)
- **WHEN** 같은 에이전트, 판 `9.9.9`, 같은 `SOURCE_DATE_EPOCH`로 두 번 만든다
- **THEN** 두 ISO가 같고, 풀어 본 파일이 모두 `SHA256SUMS`와 맞는다

#### Scenario: 에이전트 바이너리가 빠졌다

- **WHEN** `--allow-missing` 없이 에이전트 바이너리를 주지 않는다
- **THEN** 만들지 않고 실패한다

#### Scenario: 서명 키가 있다

- **WHEN** 환경 변수 `ORBIVISOR_TOOLS_KEY`가 비밀 키 파일을 가리킨다
- **THEN** `SHA256SUMS`의 Ed25519 서명 `SHA256SUMS.sig`를 함께 넣고, 키가 없으면 서명 없이 만든다

### Requirement: 다시 깔기는 설치 상태를 pending으로 되돌린다

API는 `POST /vms/{key}/guest/tools/reinstall`을 받으면 자동 설치를 켠 VM의 설치 상태를 `pending`으로 되돌려 200으로 답하고, 자동 설치를 켜지 않은
VM이면 400으로 거절해야 한다(SHALL).

#### Scenario: 끝난 VM을 다시 깐다

- **GIVEN** 꺼진 VM `web`의 설치 상태가 `done`이다
- **WHEN** 다시 깔기를 부른다
- **THEN** 200이고 답과 VM 상태의 `state`는 `pending`이다
- **AND** 감사 로그의 설명은 `vm guest tools reinstall web`이다

#### Scenario: 자동 설치가 꺼진 VM

- **WHEN** `guest_agent.install`이 없는 VM `plain`에 부른다
- **THEN** 400이고 문구는 `turn on guest_agent.install first`로 끝난다

### Requirement: 다시 깔기 표는 모든 노드가 알 때만 쓴다

API는 다시 깔기를 받을 때 모든 노드가 `guest-tools-rerun`을 알리면 무작위 16자 16진 표를 `guest_tools.reinstall`에 함께 쓰고, 모르는 노드가 있으면
거절하지 않고 표 없이 `pending`만 써야 한다(SHALL).

#### Scenario: 거듭 청한다

- **WHEN** 모든 노드가 기능을 알리는 클러스터에서 다시 깔기를 두 번 부른다
- **THEN** 둘 다 200이고 `reinstall`은 서로 다른 16자 16진 소문자다

#### Scenario: 섞인 판

- **GIVEN** `guest-tools-rerun`을 알리지 않은 노드가 있다
- **WHEN** 다시 깔기를 부른다
- **THEN** 200이고 `state`는 `pending`이며 `reinstall` 칸이 없다

### Requirement: 다시 깔기 표가 있으면 부팅마다 도는 설치 부분을 넣는다

노드는 다시 깔기 표가 있는 VM을 켤 때 첫 설치 부분 대신 그 표를 담은 `text/cloud-boothook` 부분을 vendor-data에 넣고 instance-id는 바꾸지
않아야 한다(SHALL).

#### Scenario: 표가 있는 VM을 켠다

- **GIVEN** 상태가 `pending`이고 `reinstall`이 `0123456789abcdef`다
- **WHEN** VM을 켠다
- **THEN** vendor-data에 `token=0123456789abcdef`가 든 `orbivisor-tools-reinstall.sh` 부분이 있고 `text/x-shellscript` 설치 부분은 없다
- **AND** 상태는 `installing`이고 표가 남으며, instance-id는 표가 없을 때와 같다

#### Scenario: 16진이 아닌 표

- **WHEN** 표가 `$(reboot)`처럼 16자 16진 소문자가 아니다
- **THEN** 표를 쓰지 않고 첫 설치 부분을 넣는다

#### Scenario: Windows VM

- **WHEN** `guest_os`가 `windows`인 VM에 표가 있다
- **THEN** 표가 없을 때와 같은 user-data를 만든다

### Requirement: 다시 깔기 스크립트는 설치가 성공해야 표를 적는다

다시 깔기 스크립트는 `/var/lib/orbivisor-agent/reinstall`에 적힌 표가 받은 표와 다르면 설치를 cloud-init에서 떼어 돌리고, 설치가 성공한 뒤에만 그
파일에 받은 표를 적어야 한다(SHALL).

#### Scenario: 처음 보는 표

- **WHEN** 표시 파일이 없는 systemd 게스트가 부팅한다
- **THEN** `systemd-run --no-block`으로 단위 `orbivisor-tools-reinstall`을 띄우고, systemd가 없으면 `nohup`으로 뗀다

#### Scenario: 설치가 실패했다

- **WHEN** 떼어 돈 설치가 실패한다
- **THEN** 표시 파일을 쓰지 않고 기록에 `failed; retrying at next boot`를 남겨, 같은 표가 든 씨앗으로 다시 부팅하면 다시 한다
- **AND** 같은 표가 드는 때는 게스트 안에서 다시 부팅했을 때와, 설치 상태가 `done`이 아닌 채 VM을 껐다 켰을 때다

#### Scenario: 이미 끝낸 표

- **GIVEN** 표시 파일의 표가 받은 표와 같다
- **WHEN** 다시 부팅한다
- **THEN** 아무것도 하지 않는다

### Requirement: 다시 깔기로 켠 VM은 끝나도 도구 CD를 빼지 않는다

노드는 다시 깔기 표를 가지고 켠 VM의 설치 상태가 `done`이 되면 표를 지우되 도구 CD의 매체는 빼지 않아야 한다(SHALL).

#### Scenario: 옛 에이전트가 먼저 답한다

- **GIVEN** 표가 있는 `installing` VM에 옛 Orbivisor 에이전트가 깔려 있다
- **WHEN** 그 에이전트가 판 `0.1.0`으로 답한다
- **THEN** 상태는 `done`이고 `reinstall` 칸이 없으며 도구 CD의 매체는 그대로다(떼어 돈 설치가 읽는 중일 수 있다)

### Requirement: 다시 깔기는 VM 설정 권한이 있어야 한다

API는 `POST /vms/{key}/guest/tools/reinstall`에 그 VM의 `vm.config`를 요구해야 한다(SHALL).

#### Scenario: 읽기만 할 수 있는 사용자

- **WHEN** `viewer` 역할의 사용자가 다시 깔기를 부른다
- **THEN** 403이다

### Requirement: CLI의 자동 설치 옵션은 에이전트를 함께 켠다

CLI는 `vm create`와 `vm set`의 `--guest-agent-install on`이나 `--guest-agent-kind`를 받으면 게스트 에이전트가 꺼진 VM에서도 `guest_agent`를 함께
켜야 한다(SHALL).

#### Scenario: 에이전트가 없던 VM

- **WHEN** `--guest-agent-install on --guest-agent-kind orbivisor`를 준다
- **THEN** 스펙의 `guest_agent`는 `{"install": true, "kind": "orbivisor"}`다

#### Scenario: 기본값으로 되돌린다

- **WHEN** 이어서 `--guest-agent-install off --guest-agent-kind auto`를 준다
- **THEN** 두 칸을 빼 `guest_agent`는 `{}`다

#### Scenario: 에이전트를 끄면서 자동 설치를 켠다

- **WHEN** `--guest-agent off`와 `--guest-agent-install on`을 함께 준다
- **THEN** VM 스펙을 만들거나 고치는 요청을 보내지 않고, `--guest-agent off`를 빼라는 오류로 끝난다

### Requirement: CLI는 VM 보기에 설치 상태를 보인다

CLI는 `vm get`에 설치 상태를 종류·판이나 실패 까닭과 함께 보여야 한다(SHALL).

#### Scenario: vm get

- **WHEN** 상태가 `done`(`orbivisor`, `1.2.0`)인 VM과 `failed`(`no ISO`)인 VM을 `--json` 없이 본다
- **THEN** 표준 오류에 각각 `guest tools: done (orbivisor 1.2.0)`, `guest tools: failed (no ISO)` 줄이 있다

#### Scenario: vm guest reinstall

- **WHEN** `vm guest reinstall web`이 성공한다
- **THEN** `vm web: the guest agent will be installed again at the next start`를 출력하고 VM을 다시 켜지 않는다

### Requirement: 웹 게스트 탭은 설치 상태를 보인다

웹의 게스트 탭은 VM의 설치 상태를 종류·판이나 실패 까닭과 함께 보이고, "다시 깔기" 단추는 쓰기 권한이 있고 자동 설치가 켜져 있으며 상태가
`pending`이 아닐 때만 보여야 한다(SHALL).

#### Scenario: 실패한 설치

- **GIVEN** 자동 설치를 켠 VM의 상태가 `failed`다
- **WHEN** 쓰기 권한이 있는 사용자가 게스트 탭을 연다
- **THEN** 실패와 까닭이 보이고, "다시 깔기"를 누르면 다시 깔기를 부른다

#### Scenario: 다시 깔기 단추가 없는 때

- **WHEN** 상태가 `pending`이거나, `guest_agent.install`을 끈 VM이거나, `viewer`가 연다
- **THEN** 설치 상태는 보이고 "다시 깔기" 단추는 없다

#### Scenario: 아직 까는 중이다

- **GIVEN** 상태가 `pending`이나 `installing`이고 에이전트가 답하지 않는다(게스트 정보의 `state`가 `no_agent`)
- **WHEN** 게스트 탭을 연다
- **THEN** 게스트 안에 에이전트를 깔라는 말 대신 자동으로 까는 중이라는 문구를 한 번 보인다

### Requirement: 꺼진 Linux 디스크에 에이전트를 설치한 뒤에만 템플릿으로 바꾼다

노드는 `guest_tools=true`로 템플릿을 만들 때 게스트 도구 ISO의 Linux 파일을 각각 검증한 뒤 쓰기 도우미 VM으로 설치하고 성공해야만 `guest_agent.kind`를 `orbivisor`로 기록해야 한다(SHALL).

#### Scenario: 도구 ISO와 쓰기 도우미를 쓸 수 있다

- **WHEN** 꺼진 Linux VM의 `vm-template-tools` 작업이 성공한다
- **THEN** 게스트에 에이전트 파일과 서비스 시작 링크가 생기고 `spec.template=true`, `guest_agent.kind=orbivisor`가 된다
- **AND** 쓰기 대상으로 연 디스크가 1개인 이 시험에서 끝난 뒤 남은 세션 디렉터리는 0개다

#### Scenario: 파일의 체크섬이 다르거나 설치 대상이 맞지 않는다

- **WHEN** 도구 ISO의 파일이 `SHA256SUMS`와 다르거나 도우미가 게스트의 초기화 체계를 인식할 수 없다
- **THEN** 해당 설치가 실패하고 원래 VM은 템플릿이 되지 않는다

#### Scenario: 도우미 세션이 모두 사용 중이다

- **WHEN** 설치 시점에 파일 복원과 공유하는 도우미 세션 자리가 없다
- **THEN** 작업은 `this node already runs its maximum number of file restore helpers`로 실패한다

### Requirement: Linux의 데이터베이스 훅 예제는 체크섬을 확인해 별도로 둔다

Linux 설치 스크립트는 Orbivisor 에이전트를 설치하거나 갱신할 때 체크섬이 맞는 데이터베이스 훅 예제만 복사하고 자동으로 활성화하지 않아야 한다(SHALL).

#### Scenario: 설치 매체에 예제가 있다

- **WHEN** `postgresql`·`mysql`·`oracle`의 예제 파일이 있고 각 SHA-256이 매체의 `SHA256SUMS`와 일치한다
- **THEN** `/usr/local/share/orbivisor-agent/hooks`에 `0755`로 두고 실행 훅 디렉터리에는 연결하지 않는다

#### Scenario: 한 예제의 체크섬이 다르다

- **WHEN** 설치된 에이전트와 매체의 바이너리가 같지만 한 예제의 체크섬이 다르다
- **THEN** 바이너리가 같은지 비교하기 전에 예제를 확인하고 불일치를 기록한 뒤 해당 파일을 건너뛴다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 자동 설치와 다시 깔기는 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/guest.rs::reinstall_guest_tools` | `crates/orbivisor-api/tests/vtpm_api.rs::old_nodes_refuse_guest_tools_fields` | 시험 |
| 기본값인 자동 설치와 종류는 스펙에 남기지 않는다 | `crates/orbivisor-types/src/vm.rs::GuestAgentSpec` `crates/orbivisor-types/src/vm.rs::AgentKind` | `crates/orbivisor-types/src/vm.rs::firmware_and_guest_agent_fields_are_written_only_when_set` | 시험 |
| 자동 설치나 orbivisor 종류는 둘째 에이전트 포트를 단다 | `crates/orbivisor-types/src/vm.rs::orbivisor_port` `crates/orbivisor-qemu/src/cmdline.rs::build_cmdline` `crates/orbivisor-types/src/guest_tools.rs::AGENT_PORT` | `crates/orbivisor-qemu/src/cmdline.rs::agent_port_adds_a_second_serial_port` `crates/orbivisor-types/src/hotplug.rs::records_and_compares_tpm_secure_boot_and_agent_channel` | 시험 |
| 노드는 자기 판과 같은 도구 ISO를 먼저 고른다 | `crates/orbivisord/src/guest_tools.rs::find` `crates/orbivisord/src/config.rs::guest_tools_dir` `crates/orbivisord/src/bootstrap.rs::record_node` | `crates/orbivisord/src/guest_tools.rs::prefers_this_builds_version_then_the_highest` | 시험 |
| 노드마다 가진 도구 ISO를 보인다 | `crates/orbivisor-api/src/guest.rs::list_guest_tools` | `crates/orbivisor-api/tests/guest_tools_api.rs::guest_tools_are_listed_per_node` | 시험 |
| 설치가 끝나지 않은 VM은 켤 때마다 도구 CD를 단다 | `crates/orbivisor-reconciler/src/worker.rs::guest_tools_to_install` `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisor-reconciler/src/worker.rs::start_stopped` `crates/orbivisor-qemu/src/cmdline.rs::build_cmdline` | `crates/orbivisor-reconciler/tests/guest_tools.rs::the_tools_cd_is_attached_until_the_agent_answers` | 시험 |
| 씨앗에 설치 부분을 더하되 인스턴스는 그대로 둔다 | `crates/orbivisor-types/src/cloud_init.rs::add_guest_tools` `crates/orbivisor-reconciler/src/worker.rs::start` `packaging/guest-tools/linux/bootstrap.sh` | `crates/orbivisor-types/src/cloud_init.rs::adds_a_shell_script_part_without_changing_the_instance` `crates/orbivisor-types/src/cloud_init.rs::keeps_the_users_vendor_data_as_a_part` `crates/orbivisor-types/src/cloud_init.rs::windows_wraps_the_user_data` | 시험 |
| 에이전트가 처음 답하면 설치를 끝낸다 | `crates/orbivisor-reconciler/src/worker.rs::guest_tools_answered` `crates/orbivisor-driver/src/qemu.rs::set_tools_medium` | `crates/orbivisor-reconciler/tests/guest_tools.rs::the_tools_cd_is_attached_until_the_agent_answers` `crates/orbivisor-reconciler/tests/guest_tools.rs::a_preinstalled_qemu_ga_does_not_end_an_orbivisor_agent_install` | 시험 |
| 20분 안에 답이 없으면 실패로 남긴다 | `crates/orbivisor-reconciler/src/worker.rs::guest_tools_timeout` `crates/orbivisor-types/src/guest_tools.rs::INSTALL_TIMEOUT_SECS` | `crates/orbivisor-reconciler/tests/guest_tools.rs::an_agent_that_never_answers_fails_the_install` | 시험 |
| 도구 ISO가 없는 노드는 VM을 켜고 설치 실패를 알린다 | `crates/orbivisor-reconciler/src/worker.rs::start_stopped` `crates/orbivisor-reconciler/src/worker.rs::guest_tools_to_install` | `crates/orbivisor-reconciler/tests/guest_tools.rs::a_node_without_the_tools_iso_reports_it` | 시험 |
| 끝난 뒤 바뀐 에이전트 판을 따라간다 | `crates/orbivisor-reconciler/src/worker.rs::guest_tools_answered` | `crates/orbivisor-reconciler/tests/guest_tools.rs::a_reinstall_token_reruns_the_installer_and_keeps_the_cd` | 시험 |
| 설치 중인 VM은 같은 클러스터 안에서 라이브로 옮기지 않는다 | `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-reconciler/src/resolve.rs::apply_hardware` | — | 코드 |
| Linux와 FreeBSD 설치 스크립트는 종류대로 에이전트를 고른다 | `packaging/guest-tools/linux/install.sh::install_qga` `packaging/guest-tools/linux/install.sh::install_oga` `packaging/guest-tools/freebsd/install.sh` | `packaging/tests/guest-tools-test.sh` | 시험 |
| Windows 설치 스크립트는 드라이버를 먼저 보고 종류대로 MSI를 고른다 | `packaging/guest-tools/windows/install.ps1` | — | 코드 (실기 미확인) |
| 체크섬이 다른 에이전트는 깔지 않는다 | `packaging/guest-tools/linux/install.sh::check_oga` `packaging/guest-tools/windows/install.ps1` `packaging/guest-tools/freebsd/install.sh` | `packaging/tests/guest-tools-test.sh` | 시험 |
| 깔린 Orbivisor 에이전트를 갱신할 때 정책과 서비스 파일을 보존한다 | `packaging/guest-tools/linux/install.sh::update_oga` | `packaging/tests/guest-tools-test.sh` | 시험 |
| Orbivisor 에이전트는 서비스로 깔고 게스트 주인의 정책을 지킨다 | `packaging/guest-tools/linux/install.sh::install_oga` `packaging/guest-tools/linux/orbivisor-agent.service` `packaging/guest-tools/linux/orbivisor-agent.openrc` `packaging/guest-tools/freebsd/install.sh` `packaging/guest-tools/wix/orbivisor-agent.wxs` | — | 코드 |
| 도구 ISO는 같은 입력이면 같은 바이트다 | `packaging/guest-tools/build.sh` | `packaging/tests/guest-tools-test.sh` | 시험 |
| 다시 깔기는 설치 상태를 pending으로 되돌린다 | `crates/orbivisor-api/src/guest.rs::reinstall_guest_tools` | `crates/orbivisor-api/tests/guest_tools_api.rs::reinstall_resets_the_install_state` | 시험 |
| 다시 깔기 표는 모든 노드가 알 때만 쓴다 | `crates/orbivisor-api/src/guest.rs::reinstall_token` `crates/orbivisor-types/src/node.rs::GUEST_TOOLS_RERUN` | `crates/orbivisor-api/tests/guest_tools_api.rs::reinstall_resets_the_install_state` | 시험 |
| 다시 깔기 표가 있으면 부팅마다 도는 설치 부분을 넣는다 | `crates/orbivisor-types/src/cloud_init.rs::add_guest_tools` `crates/orbivisor-types/src/guest_tools.rs::is_reinstall_token` `crates/orbivisor-reconciler/src/worker.rs::reinstall_token` | `crates/orbivisor-types/src/cloud_init.rs::a_reinstall_token_adds_a_boothook_instead` `crates/orbivisor-types/src/cloud_init.rs::a_bad_reinstall_token_is_ignored` `crates/orbivisor-types/src/cloud_init.rs::windows_ignores_the_reinstall_token` `crates/orbivisor-reconciler/tests/guest_tools.rs::a_reinstall_token_reruns_the_installer_and_keeps_the_cd` | 시험 |
| 다시 깔기 스크립트는 설치가 성공해야 표를 적는다 | `packaging/guest-tools/linux/reinstall.sh` `crates/orbivisor-reconciler/src/worker.rs::reinstall_token` | `packaging/tests/guest-tools-test.sh` | 시험 |
| 다시 깔기로 켠 VM은 끝나도 도구 CD를 빼지 않는다 | `crates/orbivisor-reconciler/src/worker.rs::guest_tools_answered` | `crates/orbivisor-reconciler/tests/guest_tools.rs::a_reinstall_token_reruns_the_installer_and_keeps_the_cd` | 시험 |
| 다시 깔기는 VM 설정 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/guest_tools_api.rs::reinstall_resets_the_install_state` | 시험 |
| CLI의 자동 설치 옵션은 에이전트를 함께 켠다 | `crates/orbivisorctl/src/firmware.rs::firmware_update` | `crates/orbivisorctl/src/firmware.rs::guest_tools_options_turn_on_the_agent` | 시험 |
| CLI는 VM 보기에 설치 상태를 보인다 | `crates/orbivisorctl/src/firmware.rs::firmware_lines` `crates/orbivisorctl/src/cli.rs::vm_get` `crates/orbivisorctl/src/firmware.rs::guest` | `crates/orbivisorctl/src/firmware.rs::firmware_lines_show_tpm_secure_boot_and_agent` | 시험 |
| 웹 게스트 탭은 설치 상태를 보인다 | `web/src/vms/VmGuest.tsx::ToolsStatus` `web/src/vms/VmGuest.tsx::StateMessage` | `web/src/vms/VmGuest.test.tsx` | 시험 |
| 꺼진 Linux 디스크에 에이전트를 설치한 뒤에만 템플릿으로 바꾼다 | `crates/orbivisor-api/src/tasks/agent_inject.rs::inject` `crates/orbivisor-api/src/tasks/agent_inject.rs::template` `crates/orbivisor-driver/src/guest_tools.rs::inject_files` `crates/orbivisor-api/src/tasks/download.rs::make_template` | `crates/orbivisor-api/tests/template_tools.rs::the_agent_is_added_before_the_vm_becomes_a_template` `crates/orbivisor-api/tests/template_tools.rs::a_disk_that_cannot_take_the_agent_stays_a_vm` `crates/orbivisor-driver/src/guest_tools.rs::files_must_match_the_checksums_of_the_iso` | 시험 |
| Linux의 데이터베이스 훅 예제는 체크섬을 확인해 별도로 둔다 | `packaging/guest-tools/linux/install.sh::put_hooks` `packaging/guest-tools/linux/install.sh::update_oga` | `packaging/tests/guest-tools-test.sh` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-10-guest-tools-design.md`와 계획 96이 자동 설치, 도구 ISO, 설치 스크립트, Orbivisor 에이전트를 만들었다.
  - 계획 129가 Windows MSI를 도구 ISO에 넣고, 씨앗의 설치 부분에서 ASCII가 아닌 주석을 뺐다.
  - 계획 140이 켜진 VM의 에이전트 업데이트와 설치 스크립트의 바이너리 바꾸기를 더했다.
  - 계획 141이 다시 깔기 표와 부팅마다 도는 설치 부분을 더했다.
  - 계획 96-8의 꺼진 디스크에 설치하는 경로는 `docs/guide/guest-tools.md`의 cloud-init 없는 Linux 템플릿 절에 있다. 설계 175 §3에서 컨테이너는 게스트 에이전트 채널을 쓰지 않는다.
- **문서와 코드의 차이**:
  - 설계 §7 — `POST /vms/{key}/guest/tools {action: install|update|eject}`, CLI `vm guest tools install|update|eject`와 `guest-tools info`가 있고, 켜진
    VM의 `install`은 지금 QMP로 CD를 넣으며, `GET /guest-tools`는 내용 목록도 낸다 — 코드는 `reinstall`·`update` 두 경로와 `vm guest reinstall`·
    `vm guest update`이고, 다시 깔기는 다음 시작에만 CD를 단다. 매체를 빼는 경로와 도구 ISO를 보는 CLI 명령은 없고, 목록은 판과 SHA-256뿐이다.
  - 설계 §3.2 — 답한 에이전트의 칸 이름은 `kind`다 — 코드는 `agent`다.
  - 설계 §4.5 — 시간이 지나면 사건 `guest_tools_failed`를 남기고 같은 이름의 경보 조건을 둔다 — 코드에 그 이름이 없다. 실패는 VM 상태에만 남는다.
  - 설계 §9.2 — `install.sh`도 박힌 공개 키로 서명을 확인한다 — 설치 스크립트는 `SHA256SUMS`의 체크섬만 견준다. 서명은 에이전트의
    `orbivisor-update`만 확인한다.
  - 설계 §4.4 — 템플릿을 만들 때 에이전트를 디스크에 넣는다 — 코드에 없다. 안내서의 한계 절도 아직 없다고 적는다.
  - 계획 141 §설계 결정 1 — 다시 깔기 표는 `done`과 `failed`에서 빠진다 — 시간이 지나 `failed`가 될 때는 표가 남는다.
  - 안내서 "설치 상태와 문제 풀기"와 계획 141 §설계 결정 2 — 다시 깔기가 실패하면 다음 부팅에 다시 한다 — 옛 에이전트가 먼저 답해 `done`이
    되면 표가 지워져, VM을 껐다 켠 부팅에는 다시 하지 않는다. 게스트 안 재부팅에만 맞다.
  - `crates/orbivisor-types/src/guest_tools.rs::NodeGuestTools`의 주석 — `sha256`으로 마이그레이션 받는 쪽이 같은 ISO를 가졌는지 본다 — 견주는
    코드가 없다. 받는 쪽은 늘 빈 드라이브다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 바이너리가 같은 경우의 예제 검사 순서와 잘못된 예제의 건너뛰기는 코드로 확인했다.
  - 자동 설치와 다시 깔기는 모든 노드가 기능을 알릴 때만 받는다: 다시 깔기의 409.
  - 기본값인 자동 설치와 종류는 스펙에 남기지 않는다: "모르는 종류"의 400(시험은 스펙을 풀지 못하는 것만 본다).
  - 자동 설치나 orbivisor 종류는 둘째 에이전트 포트를 단다: "도는 VM에서 켠다"(시험의 VM은 게스트 에이전트가 이미 켜져 있다).
  - 노드는 자기 판과 같은 도구 ISO를 먼저 고른다: 노드 상태로 알리는 것, "디렉터리를 정하지 않았다".
  - 노드마다 가진 도구 ISO를 보인다: 증인 노드를 빼는 것, 이름순, "권한".
  - 설치가 끝나지 않은 VM은 켤 때마다 도구 CD를 단다: "실패한 뒤 다시 켠다", "cloud-init이 없는 VM", "메모리 스냅샷으로 되살린다",
    "도구 드라이브의 자리", "복제본".
  - 에이전트가 처음 답하면 설치를 끝낸다: "에이전트가 이미 답하는 VM에서 자동 설치를 켠다", "끝난 뒤 종류를 바꾼다".
  - 20분 안에 답이 없으면 실패로 남긴다: "cloud-init이 없는 VM", "늦게 답한다".
  - 끝난 뒤 바뀐 에이전트 판을 따라간다: "다른 종류가 답한다".
  - Linux와 FreeBSD 설치 스크립트는 종류대로 에이전트를 고른다: "FreeBSD".
  - 체크섬이 다른 에이전트는 깔지 않는다: "Windows와 FreeBSD", "Orbivisor 에이전트를 건드리지 않는다".
  - 깔린 Orbivisor 에이전트를 갱신할 때 정책과 서비스 파일을 보존한다: "Windows와 FreeBSD", "깔린 에이전트를 보지 않는 종류".
  - 도구 ISO는 같은 입력이면 같은 바이트다: "서명 키가 있다". 나머지도 시험 기계에 `xorriso`가 없으면 건너뛴다.
  - 다시 깔기는 설치 상태를 pending으로 되돌린다: 감사 로그의 설명.
  - 다시 깔기 스크립트는 설치가 성공해야 표를 적는다: 설치 상태가 `done`이 아닌 채 껐다 켠 뒤 다시 하는 것.
  - CLI는 VM 보기에 설치 상태를 보인다: "vm guest reinstall", 표준 오류로 내는 것.
  - 웹 게스트 탭은 설치 상태를 보인다: "다시 깔기 단추가 없는 때", 상태가 `pending`일 때의 까는 중 문구.
  - 디스크에 설치할 때 파일 복원 세션이 이미 상한에 닿은 경우와 카탈로그 초안에서 실행하는 순서는 코드로 확인했다.
- **다루지 않는 것**:
  - 켜진 VM의 Orbivisor 에이전트를 다시 켜지 않고 새 판으로 바꾸는 것(`vm guest update`, 웹의 새 판 알림)과 그때 에이전트가 하는 서명 확인 — `guest-agent-update`
  - 게스트 정보와 지표, 비밀번호, 두 에이전트 포트 가운데 쓸 것을 고르는 규칙, 정책 파일의 뜻·훅·건강 검사, 웹의 "에이전트별로 되는 일" 표 — `guest-agent`
  - 핫플러그한 vCPU와 메모리를 게스트 안에서 켜는 것, 보류 항목의 공통 규칙 — `vm-hotplug`
  - 도구 드라이브까지 센 q35의 SATA 여섯 자리 — `vm-disks`(웹의 포트 셈이 이 드라이브를 빼먹는 것은 대장 `Q-256`)
  - cloud-init 씨앗의 나머지와 instance-id, 사용자의 매체와 부팅 순서 — `install-media`
  - 만들기 화면이 cloud-init과 함께 자동 설치를 켜는 것 — `vm-create-wizard`. VM 고치기와 설정 화면 — `vm-config`
  - 템플릿과 복제본으로 넘어가는 설정 — `templates-clones`. 여러 VM 한꺼번에 만들기 — `vm-batch`
  - 백업 복원과 다른 클러스터에서 받은 백업의 `guest-tools` 검사 — `backup-restore`, `backup-copies`
  - 라이브 마이그레이션의 나머지 거절 — `live-migration`. 다른 클러스터로 옮기기의 검사 — `fleet-move`
  - Task의 줄·취소·재시작·읽기 권한 — `tasks`
  - 같은 서명 키를 쓰는 취약점 권고 — `security-advisories`
  - 템플릿 변환은 `templates-clones`, 카탈로그로 받기는 `image-library`, 컨테이너의 채널 제한은 `containers`가 다룬다.
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 켜진 VM의 다시 깔기가 다시 켜기 전에 사라진다. 지금 동작 — 에이전트가 답하는 켜진 VM에 다시 깔기를 부르면 상태가 `pending`이 되지만,
    다음 게스트 정보 수집(60초마다)이 `pending`을 첫 답과 같은 길로 보아 `done`으로 되돌리고 표도 지운다. 그 뒤에 다시 켜면 도구 CD도 설치 부분도
    달지 않는다. 다음 수집 전에 끄면 다시 깔기가 되고, 종류가 `orbivisor`면 Orbivisor 에이전트가 답할 때만 사라진다. 의심하는 까닭 — 안내서와
    API 설명은 켜진 VM이면 다시 시작하라고 하고, 그 사이에 표가 사라진다는 말이 없다. 앵커 —
    `crates/orbivisor-reconciler/src/worker.rs::guest_tools_answered`, `crates/orbivisor-api/src/guest.rs::reinstall_guest_tools`.
  - 결함 의심: 다시 깔기의 실패가 상태에 보이지 않고 껐다 켜도 다시 하지 않는다. 지금 동작 — 다시 깔기로 켠 VM에서 옛 에이전트가 먼저 답하면 설치
    결과와 상관없이 옛 판의 `done`이 되고 표가 지워진다. 설치가 체크섬 불일치 따위로 실패해도 까닭은 게스트의
    `/var/log/orbivisor-tools.log`에만 있고, 껐다 켜면 도구 CD도 표도 없다. 의심하는 까닭 — 안내서와 스크립트의 주석은 실패하면 다음 부팅에 다시
    한다고 한다. 앵커 — `crates/orbivisor-reconciler/src/worker.rs::guest_tools_answered`, `packaging/guest-tools/linux/reinstall.sh`.
  - 결함 의심: 도구 ISO가 없는 노드에서 켜면 다시 깔기 표를 잃는다. 지금 동작 — 그 노드가 `failed`를 새로 쓰며 표를 버리므로, 나중에 ISO가 있는
    노드에서 켜면 첫 설치 부분이 들어간다. 그 부분은 인스턴스마다 한 번만 돌아 이미 부팅한 게스트에서는 다시 돌지 않는다(cloud-init의 동작이라 이
    저장소의 코드로는 확인하지 못했다). 의심하는 까닭 — 같은 함수의 주석은 표가 `done`까지 남는다고 한다. 앵커 —
    `crates/orbivisor-reconciler/src/worker.rs::start_stopped`.
  - 결함 의심: 메모리 스냅샷으로 되살린 VM의 실패 까닭이 틀릴 수 있다. 지금 동작 — 설치가 끝나지 않은 VM을 도구 드라이브 없이 찍은 스냅샷으로
    되살리면 노드에 도구 ISO가 있어도 `this node has no guest tools ISO`로 실패를 쓰고 표도 버린다. 의심하는 까닭 — 판단이 ISO가 있는지가 아니라
    되살린 하드웨어의 `tools_cd`를 본다. 앵커 — `crates/orbivisor-reconciler/src/worker.rs::start_stopped`,
    `crates/orbivisor-reconciler/src/worker.rs::snapshot_hardware`.
  - 결함 의심: 다시 깔기로 켠 VM은 설치가 CD를 읽는 중에도 옮길 수 있다. 지금 동작 — 옛 에이전트가 먼저 답하면 곧 `done`이 되고 마이그레이션 검사는
    `installing`만 막는다. 대상의 도구 드라이브는 비어 있다. 의심하는 까닭 — 노드는 같은 까닭(떼어 돈 설치가 읽는 중)으로 매체를 빼지 않는다.
    앵커 — `crates/orbivisor-reconciler/src/worker.rs::guest_tools_answered`, `crates/orbivisor-api/src/vms.rs::check_migration`.
  - 결함 의심: 다른 클러스터로 옮기는 라이브 마이그레이션은 설치 중을 막지 않는다. 지금 동작 — `POST /vms/{key}/fleet-migrate`의 검사는 설치 상태와
    도구 CD를 보지 않아 `installing`인 VM도 옮긴다. 대상의 도구 드라이브는 비어 있다. 의심하는 까닭 — 같은 클러스터 안의 라이브 마이그레이션은 같은
    까닭으로 409 `vm_busy`다. 앵커 — `crates/orbivisor-api/src/fleet_move.rs::check_source_vm`, `crates/orbivisor-api/src/fleet_move.rs::check_movable`.
  - 결함 의심: 설치 중에 자동 설치를 끄면 에이전트가 답해도 실패가 된다. 지금 동작 — 답을 받는 쪽은 `install`이 꺼졌으면 그냥 돌아가지만 시간을 재는
    쪽은 `install`을 보지 않아, 20분 뒤 `did not answer within 20 minutes`로 `failed`가 되고 도구 CD도 빠지지 않는다. 의심하는 까닭 — 에이전트가
    답하고 있고 사용자가 끈 일인데 실패로 보인다. 앵커 — `crates/orbivisor-reconciler/src/worker.rs::guest_tools_timeout`,
    `crates/orbivisor-reconciler/src/worker.rs::guest_tools_answered`.
  - 결함 의심: 도구 ISO 파일이 사라지면 설치가 끝나지 않은 VM이 켜지지 않는다. 지금 동작 — orbivisord가 시작할 때 한 번 찾은 경로를 VM을 켤 때 열고,
    열지 못하면 켜기 전체가 오류다. 의심하는 까닭 — ISO가 처음부터 없는 노드는 CD 없이 켜고 실패만 알린다. 파일 이름에 판이 들어 있어, orbivisord를
    다시 시작하지 않고 도구 꾸러미만 올리면 생길 수 있다(꾸러미가 올라가는 차례는 보지 않았다). 앵커 —
    `crates/orbivisor-driver/src/disk_fds.rs::open_launch`, `crates/orbivisord/src/member.rs`.
  - 결함 의심: Windows 설치 스크립트가 드라이버를 깔지 못해도 깔았다고 남기고 이어 간다. 지금 동작 — virtio-win CD에서 `vioser.inf`를 찾지 못하거나
    `pnputil`이 실패해도 확인하지 않고 `installed the VirtIO Serial driver`를 남긴 뒤 MSI를 깐다. x64에서는 경로에 `\x64\`가 든 파일만 찾는데,
    virtio-win CD의 64비트 폴더 이름은 `amd64`로 알려져 있어 늘 못 찾을 수 있다(CD의 구조는 저장소 밖이라 확인하지 못했다). 의심하는 까닭 — 스크립트와
    설계는 드라이버가 없으면 어떤 에이전트도 쓸 수 없어 실패로 알린다고 한다. 앵커 — `packaging/guest-tools/windows/install.ps1`.
  - 대장 `Q-220`: 만들기 화면의 CLI 탭이 게스트 에이전트 자동 설치를 빠뜨린다. 옵션은 `--guest-agent-install`이다.
  - 실제 장비로 확인되지 않은 것: Windows 에이전트의 MSI(계획 129 — 실험실에 Windows 게스트가 없어 CI로만 확인한다), FreeBSD의 Orbivisor 에이전트(안내서 한계 —
    링크할 sysroot가 없어 빌드 확인만 하고 도구 ISO에도 없다), 다시 깔기 재실행의 FreeBSD `nohup` 길과 Debian 12 밖의 배포판(안내서 한계, 계획 141).
