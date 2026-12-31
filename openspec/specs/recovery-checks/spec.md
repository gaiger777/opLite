# recovery-checks

> 기준 main `439f0bb0` (2026-12-31) · 도메인 protection · 계보 계획 108, 194 · 안내서 `docs/guide/backup.md#깨끗한-복구-지점-찾기와-복구-시험`

## Purpose

복구 지점 찾기는 VM 하나의 백업을 새것부터 판정해 믿을 수 있는 가장 새 백업을 권한다. 복구 시험은 백업을 밖과 끊긴 네트워크에 새 VM으로
복원해 켜 보고, 결과를 백업에 남긴 뒤 치운다. 통과한 VM을 켜 두었다가 운영으로 넘길 수도 있다(격리 복원). 랜섬웨어 사고 뒤에 어느 백업으로
돌아갈지 정하거나 백업이 실제로 부팅되는지 확인하려는 운영자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 복구 지점 찾기는 VM 하나의 준비된 백업을 새것부터 판정한다

API는 `GET /backups/recovery-points`를 받으면 `vm`이 가리키는 VM의 백업 가운데 `ready`이고 만든 시각이 있는 것을 모두(풀과 저장소) 새것부터
`points`에 담고, 그 VM도 그 이름의 백업도 없으면 404 `vm_not_found`로 답해야 한다(SHALL).

#### Scenario: VM 이름이나 id로 찾는다

- **GIVEN** VM `web`의 저장소 백업 `web-1`~`web-4`가 `ready`다
- **WHEN** `GET /backups/recovery-points?vm=web`이나 같은 VM의 id로 부른다
- **THEN** 200이고 `points`는 `web-4`, `web-3`, `web-2`, `web-1` 차례다
- **AND** 저장소 백업의 `target`은 `store:offsite`처럼 저장소 이름이고, 풀 백업의 `target`은 풀 이름이다

#### Scenario: 지운 VM

- **GIVEN** 이름이 `web`인 VM은 지금 없고 `vm_name`이 `web`인 백업이 남아 있다
- **WHEN** `vm=web`으로 부른다
- **THEN** 그 이름의 백업 가운데 가장 새것이 가리키는 VM의 백업을 판정한다
- **AND** 이름이 `web`인 VM이 지금 있으면 백업에 남은 이름보다 그 VM이 앞선다

#### Scenario: `pending`이거나 시각이 없는 백업

- **GIVEN** `pending`인 백업, 만든 시각이 없는 백업, 다른 VM의 백업이 함께 있다
- **WHEN** 복구 지점을 찾는다
- **THEN** 셋 모두 `points`에 없고 자르는 시각에도 영향을 주지 않는다

#### Scenario: 모르는 VM

- **WHEN** `vm=ghost`로 부른다
- **THEN** 404 `vm_not_found`다

#### Scenario: 백업이 없는 VM

- **GIVEN** VM `new`가 지금 있고 백업은 하나도 없다
- **WHEN** `vm=new`로 부른다
- **THEN** 404가 아니라 200이고 `points`는 비어 있으며 `recommended`가 없다

### Requirement: 가장 이른 의심 백업이나 준 시각부터는 믿지 않는다

API는 오탐으로 표시하지 않은 의심 백업 가운데 가장 이른 것의 만든 시각과 요청의 `before` 가운데 이른 것을 `cutoff`로 삼아, 그 시각과 같거나 뒤에
만든 백업을 풀 백업까지 `after-suspicion`으로 판정해야 한다(SHALL).

#### Scenario: 의심 백업이 둘이다

- **GIVEN** 만든 시각이 100·200·300·400인 백업 `b1`~`b4`가 있고 `b2`와 `b4`가 의심 백업이다
- **WHEN** 복구 지점을 찾는다
- **THEN** `cutoff.at`은 200이고 `cutoff.reason.kind`는 `suspicion`, `cutoff.reason.name`은 `b2`다
- **AND** `b4`와 `b2`는 `suspicious`, `b3`은 `after-suspicion`, `b1`은 `clean`이다

#### Scenario: 공격 시각을 안다

- **GIVEN** 만든 시각이 100·200·300인 백업이 있고 300의 것이 의심 백업이다
- **WHEN** `before=150`으로 부른다
- **THEN** `cutoff`는 `at` 150, `reason.kind` `before`다
- **AND** `before=1000`이면 더 이른 의심 백업의 시각 300으로 자른다

#### Scenario: 오탐으로 표시한 의심

- **GIVEN** 의심 백업이 `b2` 하나이고 관리자가 오탐으로 표시했다
- **WHEN** 복구 지점을 찾는다
- **THEN** `cutoff`가 없고 `b2`의 판정은 `dismissed`다

### Requirement: 백업마다 가장 앞선 흠 하나로 판정한다

API는 백업마다 `suspicious`, `after-suspicion`, `verify-failed`, `boot-failed`, `broken-chain`, `dismissed`, `clean` 차례로 보아 처음 맞는 하나를
`verdict`로, 그 까닭을 `reason`으로 답해야 한다(SHALL).

#### Scenario: 검증이나 부팅에 실패한 백업

- **GIVEN** `b3`은 청크 검증에 실패했고 `b2`의 `boot_check`는 `failed`이며 까닭이 `VM stopped after 12s`다
- **WHEN** 복구 지점을 찾는다
- **THEN** `b3`은 `verify-failed`이고 `b2`는 `boot-failed`이며 `reason`은 `boot check failed: VM stopped after 12s`다

#### Scenario: 증분 체인의 조상에 흠이 있다

- **GIVEN** `status.parent`로 `b1` ← `b2` ← `b3`처럼 이어진 증분 체인에서 `b2`가 검증에 실패했다
- **WHEN** 복구 지점을 찾는다
- **THEN** `b2`는 `verify-failed`, `b3`은 `broken-chain`이고 `b1`은 `clean`이다
- **AND** 조상이 없거나 `ready`가 아니어도 그 자손은 모두 `broken-chain`이다
- **AND** 저장소 백업의 `status.base`는 조상으로 보지 않는다

#### Scenario: 흠이 겹친다

- **GIVEN** 백업 하나가 의심 백업이면서 청크 검증에도 실패했다
- **WHEN** 복구 지점을 찾는다
- **THEN** 판정은 `suspicious`다

### Requirement: 권하는 지점은 자르기 앞의 가장 새 깨끗한 백업이다

API는 `clean`이나 `dismissed`인 백업 가운데 가장 새것을 `recommended`로 답하고, 신뢰도는 `confidence`에 적기만 하고 고르는 차례를 바꾸지 않아야
한다(SHALL).

#### Scenario: 의심 앞의 백업을 권한다

- **GIVEN** `web-3`이 의심 백업이고 `web-1`, `web-2`는 그 앞, `web-4`는 그 뒤에 만들었다
- **WHEN** 복구 지점을 찾는다
- **THEN** `recommended`는 `web-2`의 id다

#### Scenario: 신뢰도

- **GIVEN** 부팅 검증을 통과한 백업, 청크 검증만 통과한 백업, 아무 검증도 없는 백업이 있다
- **WHEN** 복구 지점을 찾는다
- **THEN** `confidence`는 차례로 `boot-checked`, `verified`, `unchecked`다

#### Scenario: 권할 백업이 없다

- **GIVEN** 백업이 의심 백업 하나뿐이다
- **WHEN** 복구 지점을 찾는다
- **THEN** 200이고 답에 `recommended` 칸이 없다

### Requirement: 시험은 같은 VM의 준비된 백업 1~5개로 만든다

API는 `POST /recovery-checks`의 후보(`backups`와 그 뒤에 붙는 `backup`)가 1~5개가 아니거나, 겹치거나, 서로 다른 VM의 것이거나, `ready`가 아니면
400 `recovery_check_invalid`로 거절하고, 맞으면 `pending`인 시험을 만들어 202로 답해야 한다(SHALL).

#### Scenario: 시험을 만든다

- **WHEN** `{"backup": "web-b1", "pool": "chk"}`로 `POST /recovery-checks`를 부른다
- **THEN** 202이고 `status.state`는 `pending`, `spec.backups`는 백업의 id다
- **AND** 이름은 서버가 `<VM 이름>-<YYYYMMDD-HHMMSS>`(UTC)로 짓고, 이미 있으면 뒤에 `-2`부터 붙인다

#### Scenario: 후보가 맞지 않는다

- **WHEN** 후보를 주지 않거나, 여섯을 주거나, VM `web`과 `db`의 백업을 섞거나, `pending`인 백업을 준다
- **THEN** 모두 400 `recovery_check_invalid`이고 시험을 만들지 않는다

#### Scenario: 없는 것을 적었다

- **WHEN** 관리자가 없는 백업이나 없는 `node`를 적는다
- **THEN** 404다
- **AND** 없는 `pool`은 400 `invalid_request`, `networks`의 없는 대상은 400 `recovery_check_invalid`다

#### Scenario: 의심으로 판정된 백업

- **GIVEN** 복구 지점 찾기가 `web-3`을 `suspicious`, `web-4`를 `after-suspicion`으로 판정했고 둘 다 `ready`다
- **WHEN** 후보 `web-4`, `web-3`으로 시험을 만든다
- **THEN** 202다(후보 검사는 복구 지점의 판정을 보지 않는다)

### Requirement: 기다릴 것과 한도는 만들 때 정한다

API는 `wait`를 주지 않으면 모든 후보의 VM에 게스트 에이전트 채널이 있을 때 `agent`, 아니면 `running`으로 채우고, 채널이 없는 후보에 `agent`나 `ip`를
청하거나 한도를 벗어난 값을 주면 400 `recovery_check_invalid`로 거절해야 한다(SHALL).

#### Scenario: 기본값

- **GIVEN** 백업 `web-b1`의 VM에는 게스트 에이전트 채널이 있고 `plain-b1`의 VM에는 없다
- **WHEN** 각각 기다림을 주지 않고 시험을 만든다
- **THEN** `spec.wait`는 `agent`와 `running`이다
- **AND** `spec.timeout_secs`는 900, `spec.settle_secs`는 60이다

#### Scenario: 채널이 없는 VM

- **WHEN** `plain-b1`에 `wait`를 `agent`나 `ip`로 준다
- **THEN** 400 `recovery_check_invalid`다

#### Scenario: 한도

- **WHEN** `timeout_secs`를 60~3600 밖으로, `settle_secs`를 600보다 크게, 또는 `settle_secs`를 `timeout_secs`와 같거나 크게 준다
- **THEN** 400 `recovery_check_invalid`다

### Requirement: 모든 노드가 기능을 알릴 때만 시험을 만든다

API는 기능 `recovery-check`를 알리지 않은 노드가 하나라도 있으면 시험 만들기와 조건이 `recovery_check_failed`인 경보 규칙의 저장을 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 섞여 있다

- **GIVEN** `recovery-check`를 알리지 않은 노드가 있다
- **WHEN** `POST /recovery-checks`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 경보 규칙

- **GIVEN** 같은 클러스터다
- **WHEN** 조건 `recovery_check_failed`인 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 거품을 만들 수 없으면 격리 네트워크를 고르게 한다

API는 후보의 VM이 쓰는 네트워크 가운데 `networks` 맵에 없는 것이 있는데 SDN이 세워지지 않았으면 400 `recovery_check_network_required`로 거절하고
그 네트워크의 이름을 문구에 담아야 한다(SHALL).

#### Scenario: SDN이 없다

- **GIVEN** SDN이 준비되지 않았고 백업 `web-b3`의 VM은 네트워크 `lan`에 NIC가 있다
- **WHEN** 맵 없이 시험을 만든다
- **THEN** 400 `recovery_check_network_required`이고 문구에 `lan`이 있다

#### Scenario: 맵으로 모두 준다

- **GIVEN** 같은 상태이고 라우터가 붙지 않은 격리 네트워크 `iso`가 있다
- **WHEN** `"networks": {"lan": "iso"}`로 시험을 만든다
- **THEN** 202다

### Requirement: 밖과 닿는 네트워크는 알고 청할 때만 받는다

API는 `networks` 맵의 대상이 브리지 네트워크, 공급자 SDN 네트워크, 라우터에 붙은 네트워크이거나 사용자 모드 NAT `user`이면
`allow_routed_networks`가 참일 때만 받고, 아니면 400 `recovery_check_not_isolated`로 거절해 그 이름들을 `details.networks`에 담아야 한다(SHALL).

#### Scenario: 브리지 네트워크를 골랐다

- **WHEN** `"networks": {"lan": "phys"}`로 시험을 만들고 `phys`는 브리지 네트워크다
- **THEN** 400 `recovery_check_not_isolated`이고 `details.networks`는 `["phys"]`다

#### Scenario: 알고 진행한다

- **WHEN** 같은 요청에 `"allow_routed_networks": true`를 더한다
- **THEN** 202다

#### Scenario: 사용자 모드 NAT

- **WHEN** 맵의 대상을 `user`로 준다
- **THEN** 400 `recovery_check_not_isolated`이고 `details.networks`에 `user`가 있다

### Requirement: 도는 시험은 둘까지이고 백업 하나에는 하나다

API는 `pending`이나 `running`인 시험이 이미 둘이거나 같은 백업을 후보로 가진 도는 시험이 있으면 409 `recovery_check_busy`로 거절해야 한다(SHALL).

#### Scenario: 셋째 시험

- **GIVEN** 도는 시험이 둘이다
- **WHEN** 다른 백업으로 시험을 만든다
- **THEN** 409 `recovery_check_busy`이고 문구에 도는 시험의 이름이 있다

#### Scenario: 같은 백업

- **GIVEN** 도는 시험 하나가 백업 `web-b1`을 후보로 가졌다
- **WHEN** 후보 `web-b2`, `web-b1`로 시험을 만든다
- **THEN** 409 `recovery_check_busy`다
- **AND** 두 노드에서 함께 만들어도 저장할 때 Raft의 겹침 키 `recovery-check-backup`이 하나만 받는다

#### Scenario: 켜 둔 시험

- **GIVEN** `web-b1`을 시험해 `kept`로 남은 시험이 있다
- **WHEN** 도는 시험의 수와 백업의 겹침을 센다
- **THEN** `kept`인 시험과 끝난 시험은 세지 않는다

#### Scenario: 켜 둔 시험을 치우는 중

- **GIVEN** 도는 시험 하나와 `kept`인 시험 하나가 있고, `kept`인 시험의 뒷정리를 리더가 시작해 `state`가 `running`으로 돌아갔다
- **WHEN** 다른 백업으로 시험을 만든다
- **THEN** 치우는 시험도 도는 시험으로 세어 409 `recovery_check_busy`다

### Requirement: 읽기는 system.read, 바꾸기는 backup.restore가 있어야 한다

API는 `GET /recovery-checks`와 `GET /recovery-checks/{key}`에 루트의 `system.read`를, 만들기·취소·뒷정리·넘기기·지우기에 루트의 `backup.restore`를
요구하고, 만들기에는 대상 풀에 디스크를 만들 권한과 맵 대상 네트워크의 `network.assign`을 더 요구하며, 복구 지점은 요청자가 볼 수 있는 백업만으로
판정해야 한다(SHALL).

#### Scenario: viewer

- **GIVEN** 역할이 `viewer`인 사용자다
- **WHEN** 시험 목록과 복구 지점을 읽고 시험 만들기와 취소를 부른다
- **THEN** 읽기는 200이고 만들기와 취소는 403이다
- **AND** 목록은 새것부터다

#### Scenario: operator

- **GIVEN** 역할이 `operator`인 사용자다
- **WHEN** 시험을 만든다
- **THEN** 202다

#### Scenario: 고른 네트워크에 권한이 없다

- **GIVEN** 사용자에게 루트의 `backup.restore`는 있고 네트워크 `iso`는 읽을 수만 있다
- **WHEN** `"networks": {"lan": "iso"}`로 시험을 만든다
- **THEN** 403이다

#### Scenario: 감사 기록

- **WHEN** 백업 `web-2`로 시험 `web-20261215-101500`을 만들고 취소한다
- **THEN** 감사 기록의 설명은 `recovery-check create web-20261215-101500 (backups web-2)`와 `recovery-check cancel web-20261215-101500`이다
- **AND** 뒷정리·넘기기·지우기는 `recovery-check cleanup`, `recovery-check promote`, `recovery-check delete`와 시험 이름이다

### Requirement: 리더가 기록에서 이어 시험을 진행한다

리더는 5초마다 끝나지 않은 시험을 보아 다음 할 일을 하고 결과를 시험의 상태에 적으며, 할 일을 내기 전에 그 시험이 이미 낸 복원·켜기·끄기 Task와
시험 VM을 찾아 다시 쓰고, 리더가 아니거나 복구 보류 중이거나 기능 `recovery-check`를 모르는 노드가 있으면 아무 일도 하지 않아야 한다(SHALL).

#### Scenario: 시작

- **GIVEN** 막 만든 `pending` 시험이다
- **WHEN** 리더가 시험을 본다
- **THEN** 상태가 `running`이 되고 `started_at`이 적히며 첫 후보의 시도가 `networks` 단계로 생긴다

#### Scenario: 복원 Task를 내고 적기 전에 리더가 바뀌었다

- **GIVEN** 앞 리더가 시험 VM의 복원 Task를 냈지만 시험의 상태에는 적지 못했다
- **WHEN** 새 리더가 같은 시도를 본다
- **THEN** 백업, VM 이름, 시험 라벨이 같은 그 Task를 이어 기다리고 새로 내지 않는다

#### Scenario: 사람이 그사이 표시를 달았다

- **GIVEN** 리더가 한 걸음을 하는 동안 사용자가 취소를 청해 상태의 판이 바뀌었다
- **WHEN** 리더가 상태를 저장한다
- **THEN** 취소·뒷정리·넘기기의 표시를 합쳐 다시 쓴다
- **AND** 다른 칸이 바뀌었으면 이번 걸음을 버리고 다음 회차에 기록에서 다시 한다

### Requirement: 맵에 없는 원본 네트워크마다 거품을 만들어 함께 쓴다

리더는 백업한 VM의 NIC 네트워크 가운데 맵에 없는 것마다 라우터와 업링크가 없는 SDN 네트워크 `rc-<시험 id 끝 8자>-<번호>`를 원본의 서브넷과, 원본이
SDN 네트워크이면 그 MTU까지 본떠 만들고, 한 시험의 시도들이 그것을 함께 쓰게 해야 한다(SHALL).

#### Scenario: 거품을 만든다

- **GIVEN** 원본 `lan`은 서브넷이 `10.20.0.0/24`, MTU가 1400인 SDN 네트워크다
- **WHEN** 시험이 돈다
- **THEN** `status.bubbles.lan`에 적힌 이름의 SDN 네트워크가 생기고 서브넷은 `10.20.0.0/24`, MTU는 1400이다
- **AND** 라벨 `orbivisor.io/recovery-check`의 값은 시험 id이고, 유동 IP 풀과 IPv6 알리기는 본뜨지 않는다

#### Scenario: 다음 후보

- **GIVEN** 첫 후보가 실패했다
- **WHEN** 둘째 후보를 시험한다
- **THEN** 첫 시도의 거품을 그대로 쓰고 새로 만들지 않는다

#### Scenario: 사용자 모드 NAT를 쓰던 NIC

- **GIVEN** 백업한 VM의 NIC가 `user`에 있고 맵에 없다
- **WHEN** 시험이 돈다
- **THEN** 그 NIC는 서브넷이 없는 거품에 붙는다

#### Scenario: 거품을 만들지 못했다

- **WHEN** 거품 만들기가 `SDN is not ready`로 실패한다
- **THEN** 시도는 `failed`이고 까닭은 `cannot create isolated network rc-000000c1-1: SDN is not ready` 꼴이다

#### Scenario: 원본이 SDN 네트워크가 아니다

- **GIVEN** 원본 `ovl`은 서브넷이 `10.30.0.0/24`, MTU가 1450인 VXLAN 네트워크다
- **WHEN** 거품을 만든다
- **THEN** 거품의 서브넷은 `10.30.0.0/24`이고 `mtu`는 정하지 않는다

#### Scenario: VM이 쓰지 않는 원본을 맵에 적었다

- **GIVEN** 후보 VM의 NIC는 `lan`에만 있고 격리 네트워크 `iso`가 있다
- **WHEN** `"networks": {"wan": "iso"}`로 시험을 만든다
- **THEN** 202이고 그 줄은 복원에 쓰지 않으며 `lan`에는 거품을 만든다

### Requirement: 시험 VM은 시험 라벨을 단 새 VM으로 복원한다

리더는 후보를 요청의 풀에 보통 복원(라이브 복원이 아님)으로 되살려, 이름은 `<VM 이름>-chk`로 짓고, NIC는 맵의 대상이나 거품에 붙이고, 만들 때부터 라벨
`orbivisor.io/recovery-check=<시험 id>`를 달아야 한다(SHALL).

#### Scenario: 시험 복구에서 공유 폴더 제외

- **WHEN** 복구 점검용 시험 VM을 만든다
- **THEN** `no_shares`를 켜서 원래 VM의 공유 폴더를 하나도 연결하지 않는다

#### Scenario: 복원

- **GIVEN** VM `web`의 백업을 거품 하나로 시험한다
- **WHEN** 복원 Task를 낸다
- **THEN** Task `backup-restore`는 하나이고 그 맵은 `lan`을 거품으로 보내며 라벨에 시험 id가 있다
- **AND** 생긴 VM `web-chk`의 NIC는 거품에 붙어 있다

#### Scenario: 이름이 이미 있다

- **GIVEN** `web-chk`라는 VM이 있다
- **WHEN** 시험 VM의 이름을 정한다
- **THEN** `web-chk-2`이고, 그것도 있으면 `web-chk-3`이다
- **AND** 63자를 넘는 이름은 꼬리를 남기고 63자로 줄인다

#### Scenario: 폴더와 표시

- **GIVEN** 백업한 VM이 폴더 `prod`에 있고 강화 VM이다
- **WHEN** 시험 VM을 복원한다
- **THEN** 폴더 `prod`가 아직 있으면 시험 VM도 그 폴더에 들고 그 폴더의 할당량을 본다
- **AND** 강화·기밀 표시는 백업의 것 그대로다

### Requirement: 통과는 실행이 이어지고 기다린 것이 보일 때다

리더는 시험 VM의 실행이 `settle_secs` 동안 이어지고 `wait`가 `agent`면 게스트 에이전트가 답하고 `ip`면 게스트가 전역 주소를 하나 이상 알렸을 때 시도를
통과로 정하고, 실행이 끊기면 곧바로, 켜진 뒤 `timeout_secs`가 지나면 그때 실패로 정해야 한다(SHALL).

#### Scenario: 게스트 에이전트가 답했다

- **GIVEN** `wait`가 `agent`, `settle_secs`가 60이다
- **WHEN** 켜진 지 30초에 노드가 모아 둔 게스트 정보에 에이전트의 답이 있다
- **THEN** 60초까지 기다린 뒤 통과이고 까닭은 `guest agent answered (Rocky Linux 10)` 꼴이다

#### Scenario: 켜졌다가 꺼졌다

- **WHEN** 켜진 지 12초에 VM이 꺼진 것을 본다
- **THEN** 시도는 `failed`이고 까닭은 `VM stopped after 12s`다

#### Scenario: 기다리는 동안 다시 켜졌다

- **GIVEN** `wait`가 `running`, `settle_secs`가 60이고 켜진 지 40초에 VM이 다시 켜졌다
- **WHEN** 처음 켜진 지 70초가 됐다
- **THEN** 아직 통과가 아니고, 다시 켜진 때부터 60초가 지나야 통과한다

#### Scenario: 주소를 기다린다

- **GIVEN** `wait`가 `ip`다
- **WHEN** 게스트가 `fe80::1`과 `127.0.0.1`만 알린다
- **THEN** 계속 기다리고, `10.0.0.5`를 알리면 `guest reported address 10.0.0.5`로 통과한다

#### Scenario: 한도가 지났다

- **GIVEN** `timeout_secs`가 900이다
- **WHEN** 켜진 지 900초가 됐는데 에이전트가 답하지 않았다
- **THEN** 시도는 `failed`이고 까닭은 `guest agent did not answer within 15m`이다

#### Scenario: 복원이 오래 걸린다

- **GIVEN** `timeout_secs`가 900이고 복원 Task가 40분 걸린다
- **WHEN** 복원과 켜기가 끝났다
- **THEN** 시도는 실패하지 않고 `waiting`으로 가며 900초는 VM이 켜진 때부터 센다

### Requirement: 부팅 결과는 켜졌던 시도만 백업에 남긴다

리더는 시험 VM이 켜졌던 시도의 통과나 실패를 그 백업의 `status.boot_check`에 덮어쓰고, 거품 만들기·복원·켜기에서 실패한 시도는 까닭을 시도의
`detail`에만 적고 백업에는 쓰지 않아야 한다(SHALL).

#### Scenario: 통과

- **WHEN** `Rocky Linux 10`을 알린 VM이 통과했다
- **THEN** 백업의 `boot_check`는 `state` `ok`, `check`는 시험 id, `os`는 `Rocky Linux 10`이고 `wait`와 `detail`이 함께 있다

#### Scenario: 켜진 뒤 실패

- **GIVEN** 백업의 `boot_check`가 앞 시험의 `ok`다
- **WHEN** 새 시험에서 VM이 켜진 뒤 멈췄다
- **THEN** `boot_check`는 `state` `failed`와 새 시험의 id로 바뀐다

#### Scenario: 복원하지 못했다

- **WHEN** 백업의 파일이 없어 복원 Task가 실패했다
- **THEN** 시도의 `result`는 `failed`, `detail`은 `restore failed:`로 시작하고 백업에는 `boot_check`가 없다

#### Scenario: 켜지 못했다

- **WHEN** 시험 VM의 켜기가 보통 켜기의 검사(켤 노드 고르기 등)에서 거절됐다
- **THEN** 시도의 `detail`은 `cannot start:`로 시작하고 백업에는 결과를 쓰지 않는다

#### Scenario: 만들 때 보지 않은 조건

- **GIVEN** 풀 백업 `web-b1`은 노드 `n1`에 있다
- **WHEN** `"node": "n2"`로 시험을 만든다
- **THEN** 202이고, 이어서 그 시도가 `restore failed:`로 시작하는 까닭으로 실패하며 백업에는 결과를 쓰지 않는다
- **AND** 폴더 할당량, 풀을 쓸 수 없는 노드, 없어진 보안 그룹도 만들 때가 아니라 복원할 때 드러난다

#### Scenario: 켜기 전에 시험 VM이 없어졌다

- **GIVEN** 복원은 끝났고 아직 켜지 않은 시험 VM을 사람이 지웠다
- **WHEN** 리더가 그 시도를 본다
- **THEN** `detail`은 `the restored VM is gone`이고 백업에는 결과를 쓰지 않는다

### Requirement: 후보를 차례로 시험해 처음 통과한 것에서 멈춘다

리더는 후보를 요청의 차례대로 하나씩 시험하고, 통과하면 남은 후보를 시험하지 않고 `status.passed`에 그 백업을 적으며, 모두 실패하면 시험을 `failed`로
끝내야 한다(SHALL).

#### Scenario: 둘째가 통과했다

- **GIVEN** 후보가 `web-b1`, `web-b2`이고 `web-b1`은 복원할 수 없다
- **WHEN** 시험이 끝난다
- **THEN** `state`는 `passed`, `passed`는 `web-b2`이고 시도는 둘이다

#### Scenario: 모두 실패했다

- **WHEN** 마지막 후보도 실패했다
- **THEN** `state`는 `failed`이고 `passed`는 없다

#### Scenario: 후보가 그사이 없어졌다

- **GIVEN** 시험을 만든 뒤 첫 후보의 백업을 지웠다
- **WHEN** 그 후보의 차례가 된다
- **THEN** 복원하지 않고 `backup is gone`으로 실패한 뒤 다음 후보로 간다
- **AND** `ready`가 아니게 된 후보는 `backup is not ready`다

### Requirement: 정한 시도의 시험 VM과 시험의 거품을 치운다

리더는 정해진 시도의 시험 VM을 강제로 끄고 지운 뒤 디스크 지우기 Task를 기다려 다음 후보로 가고, 시험을 끝내기 전에 거품을 지우되, VM과 네트워크는
라벨이 이 시험인 것만 지우며, VM 끄기·VM 지우기·거품 지우기의 요청이 거절되면 까닭을 `status.error`에 적고 다음 회차에 다시 해야 한다(SHALL).

#### Scenario: 통과한 시험

- **WHEN** `keep`이 아닌 시험이 `passed`로 끝났다
- **THEN** 시험 VM `web-chk`와 거품 네트워크가 없고 시도의 `phase`는 `cleaned`다

#### Scenario: 끄기 요청이 거절됐다

- **GIVEN** 치울 시험 VM이 라이브 마이그레이션 중이다
- **WHEN** 리더의 끄기 요청이 Task를 만들지 못하고 거절됐다
- **THEN** `status.error`는 그 거절의 문구이고 시도는 `cleaning`에 머물며 다음 회차에 다시 끈다
- **AND** 다음에 요청이 받아들여지면 `status.error`를 지운다

#### Scenario: 같은 이름의 남의 네트워크

- **GIVEN** 거품 이름과 같은 이름의 네트워크가 이 시험의 라벨 없이 있다
- **WHEN** 거품을 만들려 한다
- **THEN** 그 네트워크를 쓰거나 지우지 않고 시도가 실패한다

#### Scenario: 치울 수 없는 동안

- **GIVEN** 사람이 시험 VM에 스냅샷을 만들었다
- **WHEN** 리더가 꺼진 시험 VM을 지우려 한다
- **THEN** VM 지우기가 `vm_has_snapshots`로 거절되어 `status.error`에 그 문구가 남고 시험은 `running`으로 남아 도는 시험 하나로 센다
- **AND** 취소를 청해도 스냅샷을 지울 때까지 끝나지 않는다
- **AND** 거품에 다른 VM `db`가 붙어 있으면 거품 지우기도 `network rc-000000c1-1 is used by VM db` 꼴로 거절되어 같다

### Requirement: 격리 복원은 통과한 VM을 거품 안에 켜 둔다

리더는 `keep`인 시험이 통과하면 시험 VM과 거품을 치우지 않고 시험을 `kept`로 두고, 사람이 뒷정리·넘기기·취소를 청할 때까지 아무 일도 하지 않아야
한다(SHALL).

#### Scenario: 통과했다

- **WHEN** `"keep": true`인 시험이 통과했다
- **THEN** `state`는 `kept`이고 VM `web-chk`가 거품 안에서 돌며 `finished_at`은 없다
- **AND** 백업의 `boot_check`는 이미 적혔다

#### Scenario: 실패했다

- **WHEN** `keep`인 시험의 후보가 모두 실패했다
- **THEN** 보통 시험처럼 치우고 `failed`로 끝낸다

#### Scenario: CLI로 시작한다

- **WHEN** `orbivisorctl backup restore web-1 --pool p --isolated --network lan=iso`를 부른다
- **THEN** `{"backups": ["web-1"], "pool": "p", "networks": {"lan": "iso"}, "keep": true}`로 `POST /recovery-checks`를 부른다
- **AND** `--name`이나 `--live`, 보안 그룹·주소·GPU 맵을 함께 주면 요청을 보내지 않고 오류로 끝난다

#### Scenario: 웹 복원 대화상자로 시작한다

- **GIVEN** 백업 `web-2`의 복원 대화상자에서 "격리된 네트워크에서 켜 보기(격리 복원)"를 켰다
- **WHEN** 풀 `local`을 고르고 시작한다
- **THEN** 이름·네트워크 맵·보안 그룹·라이브 복원 칸은 없고 `backups`(그 백업의 id), `pool` `local`, `keep` `true`만 `POST /recovery-checks`로 보낸다
- **AND** 만든 시험의 서랍이 열린다

### Requirement: 뒷정리는 켜 둔 VM을 지우고 통과로 끝낸다

API는 `POST /recovery-checks/{key}/actions/cleanup`을 `kept`이고 넘기기를 청하지 않은 시험에서만 받아 리더가 VM과 거품을 지우고 `passed`로 끝내게 하고,
아니면 409 `recovery_check_not_kept`로 거절해야 한다(SHALL).

#### Scenario: 켜 둔 시험

- **WHEN** `kept`인 시험의 뒷정리를 부른다
- **THEN** 200이고 이어서 VM과 거품이 없어지고 `state`는 `passed`가 된다

#### Scenario: 켜 둔 VM이 없다

- **WHEN** 이미 `passed`로 끝난 시험이나 도는 시험의 뒷정리를 부른다
- **THEN** 409 `recovery_check_not_kept`다

#### Scenario: 거듭 부른다

- **GIVEN** 뒷정리를 청했고 아직 치우는 중이다
- **WHEN** 뒷정리를 다시 부른다
- **THEN** 200이고 지금 시험을 그대로 돌려준다
- **AND** 치우는 동안 취소도 청하면 `passed`가 아니라 `cancelled`로 끝난다

### Requirement: 넘기기는 켜 둔 시험에서 있는 네트워크로만 받는다

API는 `POST /recovery-checks/{key}/actions/promote`를 받으면 `networks`의 원본이 이 시험의 것이 아니거나 대상이 없으면 400으로, 대상의
`network.assign`이 없으면 403으로 거절하고, 이미 넘기기를 청한 시험이면 바꾸지 않고 200으로 답하며, 그 밖에는 `kept`이고 뒷정리나 취소를 청하지 않은
시험에서만 `status.promote`에 적고 아니면 409 `recovery_check_not_kept`로 거절해야 한다(SHALL).

#### Scenario: 아직 켜 두지 않았다

- **WHEN** `pending`인 시험의 넘기기를 부른다
- **THEN** 409 `recovery_check_not_kept`다

#### Scenario: 맵이 틀렸다

- **GIVEN** `kept`인 시험의 원본 네트워크는 `lan` 하나다
- **WHEN** `{"networks": {"wan": "lan"}}`이나 `{"networks": {"lan": "nowhere"}}`로 부른다
- **THEN** 둘 다 400이다

#### Scenario: 허용 주소가 있는 NIC

- **GIVEN** 시험 VM의 NIC에 `allowed_addresses`가 있다
- **WHEN** 대상 네트워크의 `network.config`가 없는 사용자가 넘기기를 부른다
- **THEN** 403이다

#### Scenario: 이미 넘기기를 청했다

- **GIVEN** `kept`인 시험에 `{"networks": {"lan": "prod"}}`로 넘기기를 청했고 리더가 아직 끝내지 않았다
- **WHEN** `{"networks": {"lan": "dmz"}}`로 다시 부른다
- **THEN** 200이고 `status.promote.networks`는 처음 것 `{"lan": "prod"}` 그대로다
- **AND** 이미 `promoted`로 끝난 시험에 다시 불러도 409가 아니라 200이고 상태를 바꾸지 않는다

### Requirement: 넘긴 VM은 꺼진 채 원본 네트워크로 돌아간다

리더는 넘기기를 청한 시험의 VM을 강제로 끄고, NIC를 맵의 대상이나 원본 네트워크로 바꾸고 시험 라벨을 뗀 뒤 거품을 지워 `promoted`로 끝내고, NIC를 바꾸지
못하면 요청을 거두고 `kept`로 남겨야 한다(SHALL).

#### Scenario: 넘겼다

- **GIVEN** `lan`을 거품으로 바꿔 켜 둔 VM `web-chk`다
- **WHEN** 맵 없이 넘기기를 부른다
- **THEN** `state`는 `promoted`이고 VM의 NIC는 `lan`에 있으며 시험 라벨과 거품이 없다
- **AND** VM은 꺼진 채이고 이름은 `web-chk` 그대로다

#### Scenario: 원본이 주소를 쥐고 있다

- **WHEN** NIC 바꾸기가 `ip_in_use`로 실패했다
- **THEN** `state`는 `kept`, `status.promote`는 없고 `status.error`는 `cannot promote:`로 시작한다
- **AND** 켜 둔 VM은 꺼진 채 거품에 남고 넘기기를 다시 청할 수 있다

#### Scenario: 두 원본을 한 격리 네트워크로 보냈다

- **GIVEN** 맵이 `lan`과 `dmz`를 모두 `iso`로 보냈다
- **WHEN** 넘기기를 부른다
- **THEN** 어느 원본으로 되돌릴지 정할 수 없으므로 두 NIC는 `iso`에 그대로 남는다

#### Scenario: 켜 둔 VM이 없다

- **GIVEN** `kept`인 시험의 VM을 사람이 지웠다
- **WHEN** 넘기기를 부른다
- **THEN** 200이고, 이어서 리더가 요청을 거두어 `state`는 `kept`, `status.promote`는 없고 `status.error`는 `cannot promote: the kept VM is gone`이다

#### Scenario: 거품만 지우지 못했다

- **GIVEN** NIC를 되돌리고 시험 라벨을 뗀 뒤 거품에 다른 VM이 붙어 있어 지우지 못했다
- **WHEN** 리더의 다음 회차가 돈다
- **THEN** 요청을 거두지 않고 `state` `kept`와 `status.error`를 둔 채 거품 지우기만 다시 하고, 지우면 `promoted`로 끝낸다

### Requirement: 취소한 시험은 지금 시도를 치우고 끝난다

API는 `POST /recovery-checks/{key}/actions/cancel`을 받으면 끝나지 않은 시험에 `cancel_requested`를 적어 200으로 답하고, 리더는 도는 Task를 기다린 뒤 시험
VM과 거품을 치우고 다음 후보로 가지 않고 `cancelled`로 끝내야 한다(SHALL).

#### Scenario: 기다리는 중

- **GIVEN** 시도가 `waiting`이다
- **WHEN** 취소를 부른다
- **THEN** 200이고 `status.cancel_requested`는 `true`이며, 이어서 VM이 없어지고 `state`는 `cancelled`가 된다
- **AND** 시도의 `detail`은 `cancelled`이고 `result`는 없다

#### Scenario: 복원 중

- **GIVEN** 복원 Task가 돌고 있다
- **WHEN** 취소를 부른다
- **THEN** 복원을 끊지 않고 끝나기를 기다린 뒤 생긴 VM을 지운다

#### Scenario: 시작 전이거나 이미 끝났다

- **WHEN** 리더가 아직 보지 않은 `pending` 시험을 취소한다
- **THEN** 시도 없이 `cancelled`로 끝난다
- **AND** 이미 끝난 시험의 취소는 200이고 상태를 바꾸지 않는다

#### Scenario: 상태가 계속 바뀐다

- **WHEN** 취소·뒷정리·넘기기의 표시를 쓰는 동안 시험의 판이 열 번 이어서 바뀌었다
- **THEN** 409 `busy`이고 표시를 쓰지 않는다

### Requirement: 끝났고 남은 것이 없는 시험만 지운다

API는 `DELETE /recovery-checks/{key}`를 받으면 시험이 끝나지 않았거나 이 시험의 라벨이 붙은 VM이나 네트워크가 남았으면 409 `recovery_check_leftovers`로
거절하고, 리더는 끝났고 남은 것이 없는 시험을 새것 50개만 남기고 지워야 한다(SHALL).

#### Scenario: 끝나지 않았다

- **WHEN** 도는 시험이나 `kept`인 시험을 지운다
- **THEN** 409 `recovery_check_leftovers`다

#### Scenario: 끝난 시험에 VM이 남았다

- **GIVEN** `passed`인 시험의 라벨이 붙은 VM이 있다
- **WHEN** 시험을 지운다
- **THEN** 409 `recovery_check_leftovers`이고 `details.vms`와 `details.networks`에 남은 이름이 있다

#### Scenario: 남은 것이 없다

- **WHEN** 끝났고 남은 것이 없는 시험을 지운다
- **THEN** 204이고 백업의 `boot_check`는 남는다

#### Scenario: 기록이 쌓였다

- **GIVEN** 끝났고 남은 것이 없는 시험이 51개다
- **WHEN** 리더의 회차가 돈다
- **THEN** 가장 오래된 하나를 지운다
- **AND** VM이나 거품이 남은 시험은 세지도 지우지도 않는다

### Requirement: 모든 후보가 실패한 시험은 경보 조건을 채운다

경보 엔진은 조건 `recovery_check_failed`를 끝난 시험마다 보아 `failed`이면 참으로 하고 후보마다의 까닭을 알림에 담으며, 시험을 지우면 풀리게 해야
한다(SHALL).

#### Scenario: 울리고 풀린다

- **GIVEN** 조건이 `recovery_check_failed`인 규칙이 있고 시험 `web-ok`는 `passed`, `web-bad`는 `failed`다
- **WHEN** 엔진이 규칙을 본다
- **THEN** `web-bad`만 울리고 알림에 `guest agent did not answer within 15m`이 있다
- **AND** `web-bad`를 지우면 `resolved` 알림이 간다

#### Scenario: 울리지 않는 때

- **WHEN** 시험이 `cancelled`나 `promoted`로 끝났다
- **THEN** 조건은 참이 아니다
- **AND** 기본 경보 규칙에는 이 조건이 없어 규칙을 만들지 않으면 `failed`여도 알리지 않는다

### Requirement: CLI는 권하는 지점부터 시험을 시작하고 끝까지 따라갈 수 있다

CLI는 `backup recovery-points`에 `--check`가 있으면 권하는 지점부터 `clean`과 `dismissed`인 백업 `--count`개(1~5, 기본 3)로, `backup check`는 준 백업 하나로
시험을 시작하고, `--wait-done`이면 시험이 멈출 때까지 다시 읽어 통과하지 못하면 0이 아닌 코드로 끝나야 한다(SHALL).

#### Scenario: 찾기만 한다

- **WHEN** `orbivisorctl backup recovery-points web --before 2026-11-29T02:00:00Z`를 부른다
- **THEN** `recommended: web-2 (verified)` 꼴의 줄과 자른 곳, 열이 `NAME CREATED TARGET VERDICT CONFIDENCE REASON`인 표를 보인다

#### Scenario: 찾아서 시험한다

- **GIVEN** 권하는 지점 `web-2` 뒤로 검증에 실패한 `web-1b`와 오탐으로 표시한 `web-1`이 있다
- **WHEN** `--check --pool local --count 3`을 더한다
- **THEN** 후보는 `web-2`, `web-1`이다
- **AND** `--pool`이 없거나 `--count`가 6이면 요청을 보내지 않고 오류이고, 후보가 없으면 `no clean backup of web to check`로 시작하는 오류다

#### Scenario: 끝까지 기다린다

- **WHEN** `orbivisorctl backup check web-1 --pool local --wait-done`을 부르고 시험이 `failed`로 끝난다
- **THEN** 단계가 바뀔 때마다 stderr에 한 줄을 쓰고 후보마다의 까닭을 담은 오류로 끝난다
- **AND** `passed`, `kept`, `promoted`는 성공이다

#### Scenario: 시험을 다룬다

- **WHEN** `recovery-check list`, `recovery-check get`, `recovery-check cancel`, `recovery-check cleanup`, `recovery-check promote`, `recovery-check delete`를 부른다
- **THEN** 각각 같은 이름의 API를 부른다
- **AND** `recovery-check list`의 열은 `NAME STATE CANDIDATES PASSED STARTED TOOK`이다

#### Scenario: 24시간이 지났다

- **GIVEN** `--wait-done`으로 기다린 지 24시간이 됐고 시험은 아직 돈다
- **WHEN** CLI가 다음에 시험을 읽는다
- **THEN** `stopped waiting for recovery check`로 시작하는 오류로 끝나고 시험은 취소하지 않는다

### Requirement: 웹은 상태에 맞는 동작만 보이고 넘기기는 이름을 쳐야 보낸다

웹 화면은 시험의 상태에 맞는 동작만 `backup.restore`가 있는 사용자에게 보이고, 넘기기는 시험 이름을 그대로 쳐야 보내며, 시험 만들기에서는 고친 값만
보내야 한다(SHALL).

#### Scenario: 상태마다의 동작

- **WHEN** 시험 서랍을 연다
- **THEN** 도는 시험에는 취소만, `kept`에는 넘기기와 뒷정리만, 끝난 시험에는 지우기만 있다

#### Scenario: 운영으로 넘기기

- **GIVEN** 시험 `web-kept`가 `kept`이고 원본 네트워크는 `lan`과 `dmz`다
- **WHEN** 넘기기를 고르고 `lan`의 대상만 `prod`로 바꾼다
- **THEN** 이름 `web-kept`를 치기 전에는 단추가 꺼져 있고, 친 뒤 `{"networks": {"lan": "prod"}}`를 보낸다

#### Scenario: 시험 만들기

- **WHEN** 복구 지점 찾기에서 후보를 차례로 검증하기를 고르고 풀만 정한다
- **THEN** 쓸 수 있는 지점을 새것부터 셋까지 `backups`에 담아 `backups`와 `pool`만 보낸다
- **AND** 기다림 한도는 분으로 1~60만 받고, `user` 네트워크의 맵과 `allow_routed_networks`는 화면에 없다

#### Scenario: 백업 서랍

- **GIVEN** 백업 `web-ok`의 `boot_check`는 `ok`이고 `os`는 `Rocky Linux 10`이다
- **WHEN** 백업 서랍을 연다
- **THEN** "부팅 검증" 칸에 마지막 결과의 시각과 까닭, `게스트 OS: Rocky Linux 10`, 그 시험의 서랍으로 가는 링크가 있다
- **AND** 백업이 `ready`이면 그 백업으로 시험을 시작하는 단추가 있다

#### Scenario: 복구 시험 탭

- **WHEN** `/backups?tab=checks&open=<시험 id>`를 열거나 조건 `recovery_check_failed`인 경보의 대상을 누른다
- **THEN** 복구 시험 탭에서 그 시험의 서랍이 열린다
- **AND** 루트의 `system.read`가 없는 사용자에게는 복구 시험 탭이 보이지 않는다

### Requirement: 웹은 자른 곳과 권하는 지점을 보이고 지점에서 바로 시작하게 한다

웹 화면은 복구 지점 찾기에서 고른 VM의 지점을 새것부터 보이고, 자르는 시각보다 먼저 만든 첫 지점 앞에 띠를 두고, 권하는 지점에 "권함"을 달고, 지점마다
복원·격리 복원·부팅 검증을 그 백업으로 열어야 한다(SHALL).

#### Scenario: 의심 백업에서 잘렸다

- **GIVEN** 만든 시각이 100·200·300·400인 `web-1`~`web-4`에서 `web-3`이 의심 백업이고 `web-2`를 권한다
- **WHEN** 복구 지점 찾기에서 VM `web`을 고른다
- **THEN** 줄은 `web-4`, `web-3`, 띠, `web-2`, `web-1` 차례이고 띠에 `web-3`이 까닭으로 있다
- **AND** "권함"은 `web-2`에만 있고, 자르기가 없으면 띠가 없다

#### Scenario: 공격 시각을 준다

- **WHEN** "공격 시각 이전만"에 `2026-12-01T10:00`을 넣는다
- **THEN** 그 시각을 브라우저의 시간대로 보아 유닉스 초로 바꾼 값을 `before`로 보낸다

#### Scenario: 모두 자른 뒤다

- **GIVEN** 모든 지점이 자르는 시각과 같거나 뒤에 만들어졌다
- **WHEN** 목록을 보인다
- **THEN** 띠는 목록의 맨 끝에 있고, 깨끗한 지점을 찾지 못했다는 문구가 있다

#### Scenario: 지점에서 시작한다

- **WHEN** `web-2`의 복원, 격리 복원, 부팅 검증을 차례로 고른다
- **THEN** 복원은 `web-2`의 복원 대화상자를, 격리 복원은 VM을 켜 두기가 켜진 시험 대화상자를, 부팅 검증은 꺼진 시험 대화상자를 연다

#### Scenario: VM을 고른다

- **WHEN** VM 상세의 백업 탭에서 복구 지점 찾기를 연다
- **THEN** VM을 고르는 칸이 없고 그 VM의 id로 찾는다
- **AND** 백업 화면에서 열면 백업이 있는 VM을 고르고, 지운 VM은 백업에 남은 이름으로 나온다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 복구 지점 찾기는 VM 하나의 준비된 백업을 새것부터 판정한다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::recovery_points_of` `crates/orbivisor-types/src/recovery_check.rs::recovery_points` | `crates/orbivisor-api/tests/recovery_checks.rs::recovery_points_recommend_the_newest_clean_backup_before_a_suspicion` `crates/orbivisor-types/src/recovery_check/tests.rs::other_vms_and_unready_backups_are_ignored` | 시험 |
| 가장 이른 의심 백업이나 준 시각부터는 믿지 않는다 | `crates/orbivisor-types/src/recovery_check.rs::recovery_points` | `crates/orbivisor-types/src/recovery_check/tests.rs::two_suspicions_cut_at_the_earliest` `crates/orbivisor-types/src/recovery_check/tests.rs::before_cuts_alone_and_the_earlier_of_both_wins` `crates/orbivisor-types/src/recovery_check/tests.rs::pool_backups_are_cut_by_time_too` `crates/orbivisor-types/src/recovery_check/tests.rs::dismissed_suspicion_is_clean_and_does_not_cut` | 시험 |
| 백업마다 가장 앞선 흠 하나로 판정한다 | `crates/orbivisor-types/src/recovery_check.rs::judge` `crates/orbivisor-types/src/recovery_check.rs::chain_break` | `crates/orbivisor-types/src/recovery_check/tests.rs::verify_and_boot_failures_are_skipped` `crates/orbivisor-types/src/recovery_check/tests.rs::broken_incremental_chains` | 시험 |
| 권하는 지점은 자르기 앞의 가장 새 깨끗한 백업이다 | `crates/orbivisor-types/src/recovery_check.rs::recovery_points` `crates/orbivisor-types/src/recovery_check.rs::confidence` | `crates/orbivisor-types/src/recovery_check/tests.rs::one_suspicion_cuts_it_and_later_backups` `crates/orbivisor-types/src/recovery_check/tests.rs::confidence_levels` `crates/orbivisor-types/src/recovery_check/tests.rs::no_candidate_recommends_nothing` | 시험 |
| 시험은 같은 VM의 준비된 백업 1~5개로 만든다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check` `crates/orbivisor-api/src/recovery_checks/mod.rs::candidates` `crates/orbivisor-types/src/recovery_check.rs::RecoveryCheckSpec::validate` | `crates/orbivisor-api/tests/recovery_checks.rs::creating_a_check_validates_the_request` `crates/orbivisor-types/src/recovery_check/tests.rs::validate_spec` | 시험 |
| 기다릴 것과 한도는 만들 때 정한다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check` `crates/orbivisor-types/src/recovery_check.rs::RecoveryCheckSpec::validate` | `crates/orbivisor-api/tests/recovery_checks.rs::creating_a_check_validates_the_request` `crates/orbivisor-types/src/recovery_check/tests.rs::validate_spec` | 시험 |
| 모든 노드가 기능을 알릴 때만 시험을 만든다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/node.rs::RECOVERY_CHECK` | `crates/orbivisor-api/tests/recovery_checks.rs::creating_a_check_validates_the_request` | 시험 |
| 거품을 만들 수 없으면 격리 네트워크를 고르게 한다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check` `crates/orbivisor-api/src/recovery_checks/mod.rs::bubble_sources` `crates/orbivisor-api/src/sdn.rs::require_ready` | `crates/orbivisor-api/tests/recovery_checks.rs::creating_a_check_validates_the_request` | 시험 |
| 밖과 닿는 네트워크는 알고 청할 때만 받는다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check` `crates/orbivisor-api/src/bubble.rs::routed` | `crates/orbivisor-api/tests/recovery_checks.rs::creating_a_check_validates_the_request` | 시험 |
| 도는 시험은 둘까지이고 백업 하나에는 하나다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check` `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` | `crates/orbivisor-api/tests/recovery_checks.rs::creating_a_check_validates_the_request` `crates/orbivisor-cluster/src/exclusive.rs::extracts_the_backups_of_active_recovery_checks` | 시험 |
| 읽기는 system.read, 바꾸기는 backup.restore가 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check` `crates/orbivisor-api/src/recovery_checks/mod.rs::recovery_points_of` `crates/orbivisor-api/src/authz/mod.rs::require_pool` `crates/orbivisor-api/src/authz/mod.rs::require_networks` | `crates/orbivisor-api/tests/recovery_checks.rs::creating_a_check_validates_the_request` | 시험 |
| 리더가 기록에서 이어 시험을 진행한다 | `crates/orbivisor-api/src/recovery_checks/scheduler.rs::tick` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::step_check` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::save` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::restore` | — | 코드 |
| 맵에 없는 원본 네트워크마다 거품을 만들어 함께 쓴다 | `crates/orbivisor-types/src/recovery_check.rs::networks` `crates/orbivisor-types/src/recovery_check.rs::bubble_name` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::create_bubble` `crates/orbivisor-api/src/bubble.rs::ensure` `crates/orbivisor-api/src/bubble.rs::subnets_like` | `crates/orbivisor-api/tests/recovery_checks.rs::a_check_boots_the_backup_in_a_bubble_records_it_and_cleans_up` `crates/orbivisor-types/src/recovery_check/tests.rs::bubbles_are_shared_between_attempts` `crates/orbivisor-types/src/recovery_check/tests.rs::restore_error_from_the_executor_fails_the_attempt` | 시험 |
| 시험 VM은 시험 라벨을 단 새 VM으로 복원한다 | `crates/orbivisor-api/src/recovery_checks/scheduler.rs::restore` `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-types/src/recovery_check.rs::check_vm_name` | `crates/orbivisor-api/tests/recovery_checks.rs::a_check_boots_the_backup_in_a_bubble_records_it_and_cleans_up` `crates/orbivisor-types/src/recovery_check/tests.rs::names` | 시험 |
| 통과는 실행이 이어지고 기다린 것이 보일 때다 | `crates/orbivisor-types/src/recovery_check.rs::waiting` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::observe` | `crates/orbivisor-types/src/recovery_check/tests.rs::passing_attempt_records_cleans_up_and_deletes_bubbles` `crates/orbivisor-types/src/recovery_check/tests.rs::stopping_before_settle_fails_and_records_boot` `crates/orbivisor-types/src/recovery_check/tests.rs::restart_during_settle_waits_for_a_full_settle` `crates/orbivisor-types/src/recovery_check/tests.rs::ip_wait_needs_a_global_address` `crates/orbivisor-types/src/recovery_check/tests.rs::timeout_fails_with_the_wait_in_the_reason` | 시험 |
| 부팅 결과는 켜졌던 시도만 백업에 남긴다 | `crates/orbivisor-types/src/recovery_check.rs::decided` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::record_boot` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::start` | `crates/orbivisor-api/tests/recovery_checks.rs::failed_candidates_move_on_and_the_last_failure_fails_the_check` `crates/orbivisor-api/tests/recovery_checks.rs::a_check_boots_the_backup_in_a_bubble_records_it_and_cleans_up` | 시험 |
| 후보를 차례로 시험해 처음 통과한 것에서 멈춘다 | `crates/orbivisor-types/src/recovery_check.rs::next_or_finish` | `crates/orbivisor-api/tests/recovery_checks.rs::failed_candidates_move_on_and_the_last_failure_fails_the_check` `crates/orbivisor-types/src/recovery_check/tests.rs::last_candidate_failing_fails_the_check` `crates/orbivisor-types/src/recovery_check/tests.rs::missing_or_unready_candidates_fail_without_booting` | 시험 |
| 정한 시도의 시험 VM과 시험의 거품을 치운다 | `crates/orbivisor-types/src/recovery_check.rs::cleaning` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::delete_vm` `crates/orbivisor-api/src/dr/scheduler.rs::remove_vm_task` `crates/orbivisor-api/src/bubble.rs::remove` `crates/orbivisor-api/src/vms.rs::delete_vm` | `crates/orbivisor-api/tests/recovery_checks.rs::a_check_boots_the_backup_in_a_bubble_records_it_and_cleans_up` `crates/orbivisor-types/src/recovery_check/tests.rs::cleanup_failures_are_retried_with_the_error_kept` | 시험 |
| 격리 복원은 통과한 VM을 거품 안에 켜 둔다 | `crates/orbivisor-types/src/recovery_check.rs::decided` `crates/orbivisor-types/src/recovery_check.rs::plan` `crates/orbivisorctl/src/cli.rs::isolated_body` `web/src/backups/BackupTable.tsx::RestoreDialog` | `crates/orbivisor-api/tests/recovery_checks.rs::a_kept_check_is_promoted_to_production` `crates/orbivisor-types/src/recovery_check/tests.rs::keep_leaves_the_vm_running_and_cleanup_finishes_passed` `crates/orbivisorctl/src/cli.rs::recovery_check_arguments` `web/src/backups/recovery/recovery.test.tsx` | 시험 |
| 뒷정리는 켜 둔 VM을 지우고 통과로 끝낸다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::cleanup_check` | `crates/orbivisor-api/tests/recovery_checks.rs::cleanup_and_cancel_remove_the_test_vm` | 시험 |
| 넘기기는 켜 둔 시험에서 있는 네트워크로만 받는다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::promote_check` `crates/orbivisor-api/src/recovery_checks/mod.rs::mark` | `crates/orbivisor-api/tests/recovery_checks.rs::a_kept_check_is_promoted_to_production` | 시험 |
| 넘긴 VM은 꺼진 채 원본 네트워크로 돌아간다 | `crates/orbivisor-types/src/recovery_check.rs::promoting` `crates/orbivisor-types/src/recovery_check.rs::promote_networks` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::promote` | `crates/orbivisor-api/tests/recovery_checks.rs::a_kept_check_is_promoted_to_production` `crates/orbivisor-types/src/recovery_check/tests.rs::promote_stops_remaps_and_deletes_bubbles` `crates/orbivisor-types/src/recovery_check/tests.rs::promote_failure_or_a_gone_vm_withdraws_the_request` | 시험 |
| 취소한 시험은 지금 시도를 치우고 끝난다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::cancel_check` `crates/orbivisor-api/src/recovery_checks/mod.rs::mark` `crates/orbivisor-types/src/recovery_check.rs::plan` | `crates/orbivisor-api/tests/recovery_checks.rs::cleanup_and_cancel_remove_the_test_vm` `crates/orbivisor-types/src/recovery_check/tests.rs::cancel_cleans_the_current_attempt_and_ends_cancelled` | 시험 |
| 끝났고 남은 것이 없는 시험만 지운다 | `crates/orbivisor-api/src/recovery_checks/mod.rs::delete_check` `crates/orbivisor-api/src/recovery_checks/mod.rs::leftovers` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::prune` | — | 코드 |
| 모든 후보가 실패한 시험은 경보 조건을 채운다 | `crates/orbivisor-api/src/alerts/engine.rs::recovery_check_findings` | `crates/orbivisor-api/tests/alerts.rs::failed_recovery_checks_fire_until_deleted` `crates/orbivisor-types/src/alert.rs::recovery_check_failed_condition` | 시험 |
| CLI는 권하는 지점부터 시험을 시작하고 끝까지 따라갈 수 있다 | `crates/orbivisorctl/src/recovery_check.rs::recovery_points` `crates/orbivisorctl/src/recovery_check.rs::start_check` `crates/orbivisorctl/src/recovery_check.rs::follow` `crates/orbivisorctl/src/recovery_check.rs::finish` `crates/orbivisorctl/src/recovery_check.rs::recovery_check` | `crates/orbivisorctl/src/recovery_check.rs::recovery_points_head_rows_and_candidates` `crates/orbivisorctl/src/recovery_check.rs::result_lines` `crates/orbivisorctl/src/cli.rs::recovery_check_arguments` | 시험 |
| 웹은 상태에 맞는 동작만 보이고 넘기기는 이름을 쳐야 보낸다 | `web/src/backups/recovery/RecoveryCheckSheet.tsx::RecoveryCheckSheet` `web/src/backups/recovery/CheckDialog.tsx::CheckDialog` `web/src/backups/recovery/points.ts::candidates` `web/src/backups/BackupSheet.tsx::BackupSheet` `web/src/backups/BackupsPage.tsx::BackupsPage` `web/src/tasks/target.ts` | `web/src/backups/recovery/recovery.test.tsx` | 시험 |
| 웹은 자른 곳과 권하는 지점을 보이고 지점에서 바로 시작하게 한다 | `web/src/backups/recovery/RecoveryPointsDialog.tsx::RecoveryPointsDialog` `web/src/backups/recovery/points.ts::cutoffIndex` `web/src/backups/recovery/points.ts::beforeSecs` | `web/src/backups/recovery/recovery.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 시험 복구에서 공유 폴더 제외 조건을 반영했다. 해당 경계는 코드 대조다.

- **계보**: 설계 `docs/superpowers/specs/2026-12-15-recovery-check-design.md`와 계획 108이 복구 지점 찾기, 복구 시험, 넘기기, 기능 `recovery-check`를 만들었다.
  거품은 계획 76의 DR 시험 장애 조치에서 `crates/orbivisor-api/src/bubble.rs`로 나눠 함께 쓴다. 넘기기의 허용 주소 권한은 계획 139에서 더해졌다.
- **실기 확인**: 계획 108의 실험실 기록은 찾기, 부팅 검증의 통과와 치우기, 격리 복원, 넘기기, 거품 밖에서 시험 VM에 닿지 않는 것을 확인했다고 적었다.
  실제 장비로 확인하지 않았다고 밝힌 흐름은 찾지 못했다. 실패한 뒤의 다음 후보, 뒷정리, 취소를 확인했다는 기록은 없다.
- **오류 코드**: `recovery_check_invalid`, `recovery_check_network_required`, `recovery_check_not_isolated`, `recovery_check_busy`, `recovery_check_not_kept`,
  `recovery_check_leftovers`는 `crates/orbivisor-types/src/recovery_check.rs`의 `ERR_*` 상수 6개이고 모두 응답으로 나간다. 계약 목록에 없는 것은 `Q-676`이다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md` 같은 절의 "복원" 단계 — 시험 VM을 "폴더 없이" 복원한다 — 코드는 백업한 VM의 폴더가 아직 있으면 그 폴더에 두고 할당량도 그 폴더에서
    본다(`crates/orbivisor-api/src/backups.rs::start_restore`).
  - 설계 §3.2 — 거품 이름은 시험 id의 앞 8자 — 코드와 안내서는 끝 8자다.
  - 설계 §3.3·§3.5·§7 — 넘길 때 이름을 바꾼다(`name`, `--name`), `backup restore --isolated`에 `--name`을 준다 — 이름 바꾸기는 없고 `--isolated`는 `--name`을 거절한다
    (계획 108-2가 까닭을 적었다).
  - 계획 108-2의 API 요약 — 없는 풀은 404 — 코드는 400 `invalid_request`다.
  - `docs/guide/backup.md` 같은 절의 "거품과 격리"와 설계 §3.2 — 거품의 MTU가 원본과 같다 — 원본이 SDN 네트워크일 때만 본뜨고 VXLAN 네트워크의 `mtu`는 옮기지
    않는다(`crates/orbivisor-api/src/recovery_checks/scheduler.rs::create_bubble`).
  - 설계 §8 — 넘기기는 대상 네트워크의 쓰기 권한을 본다 — 코드와 안내서는 붙이는 권한 `network.assign`이고, 허용 주소가 있는 NIC만 `network.config`를 더 본다
    (`crates/orbivisor-api/src/recovery_checks/mod.rs::promote_check`).
  - `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check`의 주석 — 기능, 풀·네트워크 권한, 후보 검사 차례 — 코드는 후보의 수(400)와 없는 백업(404)을 풀·네트워크
    권한(403)보다 먼저 본다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 복구 지점 찾기는 VM 하나의 준비된 백업을 새것부터 판정한다: "지운 VM"의 지금 VM이 앞서는 것, "백업이 없는 VM".
  - 백업마다 가장 앞선 흠 하나로 판정한다: "흠이 겹친다", `status.base`를 조상으로 보지 않는 것.
  - 시험은 같은 VM의 준비된 백업 1~5개로 만든다: "없는 것을 적었다", 이름의 `-2`, "의심으로 판정된 백업". 겹친 후보는 타입의 검사만 시험한다.
  - 모든 노드가 기능을 알릴 때만 시험을 만든다: "경보 규칙"은 앞 판이 기능을 모를 때만 도는 `crates/orbivisord/tests/upgrade.rs`의 단언이다.
  - 밖과 닿는 네트워크는 알고 청할 때만 받는다: "사용자 모드 NAT", 공급자 네트워크와 라우터에 붙은 네트워크.
  - 도는 시험은 둘까지이고 백업 하나에는 하나다: 겹침 키의 거부가 409 `recovery_check_busy`로 바뀌는 것(`crates/orbivisor-api/src/error.rs`), "켜 둔 시험을 치우는 중".
  - 읽기는 system.read, 바꾸기는 backup.restore가 있어야 한다: "고른 네트워크에 권한이 없다", 풀 권한, 볼 수 있는 백업만으로 판정하는 것, "감사 기록".
  - 맵에 없는 원본 네트워크마다 거품을 만들어 함께 쓴다: "사용자 모드 NAT를 쓰던 NIC", 유동 IP 풀과 IPv6 알리기를 빼는 것, "원본이 SDN 네트워크가 아니다", "VM이 쓰지 않는
    원본을 맵에 적었다".
  - 시험 VM은 시험 라벨을 단 새 VM으로 복원한다: "폴더와 표시".
  - 통과는 실행이 이어지고 기다린 것이 보일 때다: "복원이 오래 걸린다".
  - 부팅 결과는 켜졌던 시도만 백업에 남긴다: "켜지 못했다", "만들 때 보지 않은 조건", "켜기 전에 시험 VM이 없어졌다".
  - 정한 시도의 시험 VM과 시험의 거품을 치운다: "같은 이름의 남의 네트워크", 라벨이 다른 VM을 지우지 않는 것, "치울 수 없는 동안". "끄기 요청이 거절됐다"는
    거절을 상태 기계에 직접 넣은 시험이고, 실제로 거절되는 조건은 코드로만 보았다.
  - 격리 복원은 통과한 VM을 거품 안에 켜 둔다: "실패했다".
  - 뒷정리는 켜 둔 VM을 지우고 통과로 끝낸다: "거듭 부른다", 도는 시험의 409, 취소도 청했을 때 `cancelled`로 끝나는 것.
  - 넘기기는 켜 둔 시험에서 있는 네트워크로만 받는다: "허용 주소가 있는 NIC", 403, "이미 넘기기를 청했다".
  - 넘긴 VM은 꺼진 채 원본 네트워크로 돌아간다: "두 원본을 한 격리 네트워크로 보냈다", "거품만 지우지 못했다". "켜 둔 VM이 없다"의 시험은 요청을
    거두는 것까지만 단언하고 문구는 코드로 보았다.
  - 취소한 시험은 지금 시도를 치우고 끝난다: "상태가 계속 바뀐다".
  - 모든 후보가 실패한 시험은 경보 조건을 채운다: "울리지 않는 때"의 `cancelled`와 `promoted`.
  - CLI는 권하는 지점부터 시험을 시작하고 끝까지 따라갈 수 있다: "시험을 다룬다"의 API 부름, 후보가 없을 때의 오류, "24시간이 지났다".
  - 웹은 상태에 맞는 동작만 보이고 넘기기는 이름을 쳐야 보낸다: `system.read`가 없을 때 탭을 숨기는 것, 경보의 대상에서 여는 것, `ready`가 아닌 백업의 단추.
  - 웹은 자른 곳과 권하는 지점을 보이고 지점에서 바로 시작하게 한다: "모두 자른 뒤다"의 문구, "VM을 고른다"의 지운 VM.
  - "끝났고 남은 것이 없는 시험만 지운다"는 절반을 단언하는 시험이 없어 근거를 `코드`로 두었다. 끝나지 않은 시험의 409와 남은 것이 없는 시험의 204는
    `crates/orbivisor-api/tests/recovery_checks.rs`가 단언한다.
- **다루지 않는 것**:
  - 의심 백업의 탐지와 오탐 표시, 마지막 깨끗한 백업의 자동 잠금 — `backup-suspicion`, `backup-locks`. 청크 검증 — `backup-store-upkeep`
  - 백업 복원의 나머지(맵, 새 MAC, SDN 주소, 복원할 노드 고르기) — `backup-restore`. `backup list`의 BOOT 열 — `backups`. 라이브 복원 — `live-restore`
  - 백업 작업이 고르는 VM — `backup-jobs`. 일정에 따라 저절로 하는 부팅 검증은 코드에 없다(안내서도 없다고 적었다)
  - VM에 볼륨 붙이기 — `vm-disks`, NIC 고치기 — `vm-nics`
  - DR 계획의 시험 장애 조치와 그 거품 — `dr-plans`, `dr-runs`
  - 켤 노드 고르기 — `vm-power`. 거기서 보는 신뢰·기밀·강화·한도 조건 — `host-trust`, `confidential-vm`, `hardened-vm`, `overcommit`. 복원이 강화·기밀 기능을 보지 않는 것은 `Q-882`다
  - 폴더 할당량 — `folder-quotas`. 복구 보류 — `cluster-restore`. 경보 규칙의 만들기와 울림 — `alert-rules`, `alerts`. 시험의 watch 사건 — `watch-stream`
  - 게스트 에이전트의 정보 — `guest-agent`. 콘솔 화면 — `vm-console`. 라우터 — `sdn-routers`, 네트워크 옮기기 — `network-migration`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1268`: 복구 시험을 만들 때 허용 주소의 권한을 보지 않는다(허용 주소의 규칙은 `vm-nics`).
  - 결함 의심: 뒷정리가 시험이 만들지 않은 볼륨까지 지운다. 지금 동작 — 시험이 돌거나 `kept`인 동안 사람이 시험 VM에 원래 있던 볼륨을 붙이면, 치울 때 그 순간 VM의 디스크
    목록 전부에 지우기를 낸다. 복원이 만든 볼륨인지 가리지 않고, 볼륨 붙이기도 시험 VM인지 보지 않는다. 다른 VM이 쓰거나 스냅샷·연결 복제가 있는 볼륨만 볼륨 지우기가 거절한다.
    의심하는 까닭 — VM과 네트워크는 시험 라벨이 맞는 것만 지우는데 볼륨에는 그런 확인이 없고, 설계·안내서는 붙인 볼륨을 말하지 않는다. DR의 시험 VM도 같은 함수를 쓴다. 앵커 —
    `crates/orbivisor-api/src/dr/scheduler.rs::remove_vm_task`, `crates/orbivisor-api/src/volumes.rs::delete_volume`, `crates/orbivisor-api/src/vm_disks.rs::attach_disk`.
  - 결함 의심: 시험 VM의 NIC를 다른 네트워크로 바꾸는 것을 막지 않는다. 지금 동작 — VM을 고칠 권한과 대상 네트워크의 `network.assign`이 있는 사용자가 시험 중이나 `kept`인 VM의 NIC를
    운영 네트워크로 바꾸면 시험 VM이 그 네트워크에 붙고 시험은 알리지 않고 이어진다. VM 고치기는 시험 라벨을 보지 않는다. 켜진 VM을 SDN과 SDN이 아닌 네트워크 사이로 바꾸는 것만 409
    `nic_network_live`인데 시험 때문이 아니다. 의심하는 까닭 — 안내서는 시험 VM이 운영의 주소와 이름으로 뜬다고 경고하고, 정한 길인 넘기기는 VM을 먼저 끈다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::update_vm`, `crates/orbivisor-api/src/vms.rs::check_running_network`, `crates/orbivisor-api/src/recovery_checks/scheduler.rs::observe`.
  - 결함 의심: 격리는 시험을 만들 때 한 번만 본다. 지금 동작 — 만든 뒤나 `kept`로 남은 동안 고른 네트워크나 거품에 라우터가 붙어도 복원·켜기 앞에서 다시 보지 않는다. 라우터 검사도
    네트워크의 라벨을 보지 않아 서브넷이 있는 거품은 라우터의 인터페이스가 될 수 있다. 그러면 시험 VM이 밖과 닿는다. 의심하는 까닭 — 안내서는 거품이 밖과 끊긴다고 하고 `kept`는
    기한이 없다. 앵커 — `crates/orbivisor-api/src/recovery_checks/scheduler.rs::restore`, `crates/orbivisor-api/src/bubble.rs::ensure`,
    `crates/orbivisor-api/src/routing.rs::check_router`.
  - 결함 의심: 치우는 Task의 실패가 시험에 남지 않는다. 지금 동작 — `status.error`에는 요청이 거절된 것만 적는다. 낸 끄기 Task가 실패하면 까닭 없이 끄기를 다시 내고 앞의 오류도
    비운다. 디스크 지우기는 거절되면 경고 로그만 남기고, Task가 실패해도 VM이 없으면 `cleaned`로 넘어가 시험이 `passed`로 끝난다. 디스크가 여럿이면 마지막 Task만 기다린다. 남은 것을
    세는 곳도 VM과 네트워크만 본다. 의심하는 까닭 — `error` 칸의 설명은 치우기의 마지막 오류이고, 내지 못한 끄기·VM 지우기·거품 지우기는 적고 다시 한다. DR의 시험 VM도 같은 함수를
    쓴다. 앵커 — `crates/orbivisor-types/src/recovery_check.rs::cleaning`, `crates/orbivisor-api/src/dr/scheduler.rs::remove_vm_task`,
    `crates/orbivisor-api/src/recovery_checks/mod.rs::leftovers`.
  - 결함 의심: 기다리는 동안 시험 VM을 지우거나 라벨을 떼면 백업이 부팅 실패로 남는다. 지금 동작 — 시도가 `the VM is gone`으로 실패하고, 켜졌던 시도라 백업의 `boot_check`에 `failed`를
    써서 복구 지점이 `boot-failed`가 된다. 라벨만 뗐으면 VM은 거품 안에서 계속 돌고, 거품을 지울 수 없어 시험이 `running`에 머문다. VM 고치기는 요청의 라벨로 통째로 바꾸고 이전 출처
    라벨만 지킨다. 의심하는 까닭 — 안내서는 환경 탓일 수 있는 실패는 백업을 `boot-failed`로 만들지 않는다고 한다. 앵커 —
    `crates/orbivisor-types/src/recovery_check.rs::waiting`, `crates/orbivisor-types/src/recovery_check.rs::decided`, `crates/orbivisor-api/src/vms.rs::write_spec`.
  - 결함 의심: `recovery-check promote --wait-done`이 넘기지 못해도 끝 코드 0이다. 지금 동작 — 리더가 요청을 거두면 시험은 넘기기 없는 `kept`가 되고, CLI는 그것을 쉬는 상태이자 성공으로
    보아 VM이 격리 네트워크에서 계속 돈다는 줄을 낸다. `status.error`는 보이지 않고 VM은 꺼져 있을 수 있다. 의심하는 까닭 — 같은 함수가 통과하지 못한 시험은 끝 코드 1로 끝내고, 여기서
    `kept`는 청한 넘기기가 되지 않았다는 뜻이다. 앵커 — `crates/orbivisorctl/src/recovery_check.rs::resting`, `crates/orbivisorctl/src/recovery_check.rs::finish`,
    `crates/orbivisorctl/src/recovery_check.rs::result_line`.
  - 결함 의심(낮음): 웹의 부팅 검증·격리 복원 단추가 루트 권한을 보지 않는다. 지금 동작 — 폴더에서만 `backup.restore`를 받은 사용자에게도 단추가 보이고 서버는 403으로 거절한다. 의심하는
    까닭 — API는 루트의 권한을 요구하고 시험 서랍의 동작은 루트로 본다. 앵커 — `web/src/backups/recovery/RecoveryPointsDialog.tsx::RecoveryPointsDialog`,
    `web/src/backups/BackupSheet.tsx::BackupSheet`.
  - 의문: 고른 격리 네트워크가 운영 VM이 쓰는 네트워크여도 받는다. 맵의 대상이 라우터가 없는 SDN 네트워크나 VXLAN 네트워크이면 운영 VM이 붙어 있어도, 원본과 같은 네트워크여도 202다.
    안내서의 한계가 "맵 대상의 격리는 브리지·공급자·라우터·`user`만 본다"고 적어 의문으로 둔다. 앵커 — `crates/orbivisor-api/src/bubble.rs::routed`,
    `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check`.
  - 의문: 네트워크 옮기기의 다리를 보지 않는다. 다리가 놓인 동안 대상 오버레이는 `l2gateway` 포트로 원본의 물리망과 L2로 이어지는데, 그것을 맵의 대상으로 주어도 밖과 닿는 네트워크로 세지
    않는다. 라우터 검사는 같은 네트워크를 409 `network_migrating`으로 거절한다. 위와 같은 안내서의 한계에 든다. 앵커 — `crates/orbivisor-api/src/bubble.rs::routed`,
    `crates/orbivisor-api/src/ovn_sync/migration.rs`.
  - 의문: 시험을 거치면 `vm.create` 없이 운영 VM이 생긴다. 만들기는 루트의 `backup.restore`와 풀·네트워크 권한만 보고, 넘긴 VM은 백업한 VM의 폴더에 남는다. 보통 복원은 그 폴더의
    `vm.create`를, 전용 CPU·hugepages VM이면 `vm.dedicated`도 본다. 안내서는 시험 VM의 폴더 권한을 보지 않는다고만 적고 넘긴 뒤는 말하지 않는다. 앵커 —
    `crates/orbivisor-api/src/recovery_checks/scheduler.rs::restore`, `crates/orbivisor-api/src/backups.rs::start_restore`,
    `crates/orbivisor-api/src/recovery_checks/mod.rs::promote_check`.
  - 의문: 넘기기를 청한 뒤에도 취소를 받는다. 라벨을 떼기 전이면 넘기려던 VM을 지우고, 뗀 뒤면 VM은 남고 시험은 `cancelled`로 끝난다. 뒷정리는 같은 때 409다. 앵커 —
    `crates/orbivisor-api/src/recovery_checks/mod.rs::cancel_check`, `crates/orbivisor-types/src/recovery_check.rs::plan`.
  - 의문: 시험 VM이 도는 노드가 죽으면 시험이 게스트와 상관없이 정해질 수 있다. VM의 단계는 그 노드가 스스로 쓰므로 죽은 뒤에도 `running`으로 남고, `wait`가 `running`이면 통과할 수 있고
    `agent`나 `ip`이면 한도가 지나 백업에 `failed`를 쓸 수 있다. 앵커 — `crates/orbivisor-api/src/recovery_checks/scheduler.rs::observe`,
    `crates/orbivisor-types/src/recovery_check.rs::waiting`.
  - 의문: 복구 지점 찾기가 볼 수 없는 VM이 있는지를 드러낸다. 볼 수 없는 VM의 이름이면 200에 빈 `points`이고 없는 이름이면 404다. 앵커 —
    `crates/orbivisor-api/src/recovery_checks/mod.rs::recovery_points_of`.
  - 의문(낮음): 도는 시험이 둘을 넘을 수 있다. 수는 만들기 전에 읽어 세므로 두 노드에서 함께 만들면 넘고, `kept`인 시험을 치우기 시작해 `running`으로 돌아가는 상태 쓰기는 수도 겹침 키도
    보지 않는다. 앵커 — `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check`, `crates/orbivisor-types/src/recovery_check.rs::plan`.
  - 의문(낮음, 고칠 자리는 `backup-jobs`): 모든 VM을 고르는 백업 작업은 시험 VM도 고른다. `kept`로 오래 남으면 시험 VM의 백업이 쌓인다. 앵커 —
    `crates/orbivisor-types/src/backup_job.rs::VmSelector`.
  - 이미 대장에 있는 것: 의심 백업이 없어지거나 `failed`가 되면 그 뒤의 백업이 깨끗한 복구 지점이 되는 것은 `Q-957`, 검증이나 부팅 검증에 실패한 백업도 "마지막 깨끗한 백업"이 되는 것은
    `Q-958`(복구 지점 찾기는 둘 다 뺀다), 웹 시험 서랍의 콘솔 링크가 `vm.console` 권한과 VM 상태를 보지 않는 것은 `Q-302`다.
- **확인하지 못한 것**:
  - 노드가 죽었을 때 시험 VM이 어떻게 보이는지는 실행해 보지 않았다. VM의 단계를 쓰는 곳을 검색해 그 노드의 reconciler, HA 복구, 옮기기뿐임을 보았고, 죽은 노드에 낸 끄기 Task가 어떻게
    끝나는지는 따라가지 않았다.
  - `check_router`는 끝까지 읽었다. 네트워크의 라벨은 보지 않고, 옮기기 다리가 있는 네트워크와 서브넷이 없는 네트워크를 거절한다.
  - 네트워크 옮기기의 실행기는 다리를 그리는 `crates/orbivisor-api/src/ovn_sync/migration.rs`의 설명과 그 시험의 설명만 읽었고 본문은 읽지 않았다.
  - 저장소 백업의 복원 실행기(`crates/orbivisor-api/src/tasks/backup_store.rs::restore`)는 맵과 시험 라벨을 넣고 MAC과 HA를 비우는 줄만 보았다. 풀 백업의 실행기에도 맵·라벨·MAC의 같은 줄이
    있다. 나머지는 읽지 않았다.
