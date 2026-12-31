# cluster-upgrade

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 118, 143, 152, 169, 171, 177, 179, 181, 193, 194, 199, 201 · 안내서 `docs/guide/cluster.md#클러스터-업그레이드`

## Purpose

클러스터 업그레이드는 노드를 하나씩 유지보수에 넣고 VM을 비운 뒤 꾸러미를 올리고 다시 켜고, 건강을 확인하고 유지보수를 푼다.
운영자는 시작하기 전에 사전 점검과 노드 차례·VM이 갈 곳·예상 시간을 보고, 도는 동안 일시정지·중단하거나 멈춘 노드를 다시 시도하거나
건너뛴다. 진행 상태는 종류 `cluster-upgrade`의 리소스로 Raft에 있어 리더가 바뀌어도 이어진다. 노드가 새 판으로 처음 켜질 때 클러스터 저장소의
사본을 남기는 것도 여기서 다룬다.

## Requirements

### Requirement: 읽기는 클러스터 읽기, 바꾸기는 클러스터 관리 권한이다

API는 `GET /cluster-upgrades`, `GET /cluster-upgrades/{key}`, `GET /cluster-upgrades/check`, `POST /cluster-upgrades/preview`에 루트의
`cluster.read`를, 만들기·지우기와 다섯 동작에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 읽기 전용 사용자

- **GIVEN** 전역 역할이 `viewer`인 사용자와 도는 업그레이드가 있다
- **WHEN** 그 사용자가 `GET /cluster-upgrades/{key}`와 `POST /cluster-upgrades/{key}/actions/pause`를 차례로 부른다
- **THEN** 앞은 200이고 뒤는 403이다

### Requirement: 모든 노드가 기능을 알릴 때만 시작하고 나아간다

API는 기능 `cluster-upgrade`를 알리지 않은 노드(위트니스 포함)가 하나라도 있으면 `POST /cluster-upgrades`를 사전 점검보다 먼저 409
`cluster_upgrading`으로 거절하고, 리더는 그런 노드가 있는 동안 이미 만든 업그레이드를 나아가게 하지 않아야 한다(SHALL).

#### Scenario: 순차 업그레이드 도중 새 CephFS 풀을 저장하지 않는다

- **GIVEN** `ceph-fs`가 없는 이전 빌드와 기능을 알리는 새 빌드가 함께 돈다
- **WHEN** 새 노드에 `pool create files --cephfs files`를 보낸다
- **THEN** `cluster_upgrading`으로 실패한다. 업그레이드 자체의 진행 조건에는 이 기능을 더하지 않는다

#### Scenario: 구판과 신판이 섞인 동안의 SAML 영역 생성

- **GIVEN** 새로 추가된 `saml-scim`을 아직 알리지 않는 구판 노드가 남아 있다
- **WHEN** 신판 노드에 `realm add-saml`로 영역을 만들려 한다. 영역 쓰기는 판 검사 뒤에 기능을 검사한다
- **THEN** 409 `cluster_upgrading`으로 거절한다

#### Scenario: 섞인 판에서 시작한다

- **GIVEN** `cluster-upgrade`를 알리지 않은 노드가 있다
- **WHEN** `{"packages": "skip", "allow_no_quorum_margin": true}`로 `POST /cluster-upgrades`를 부른다
- **THEN** 409 `cluster_upgrading`이고 업그레이드를 만들지 않는다

#### Scenario: 업그레이드와 CA 교체의 순서

- **GIVEN** 모든 노드가 `cluster-upgrade`를 지원하고 클러스터 CA가 교체 중이다
- **WHEN** 파일 방식으로 업그레이드를 시작한다
- **THEN** `update-bundles`를 모르는 노드가 있으면 409 `cluster_upgrading`이고 모두 알리면 409 `ca_rotation_running`이다

#### Scenario: 도는 중에 옛 판의 노드가 나타난다

- **GIVEN** 업그레이드가 `running`인데 한 노드가 이 기능을 모르는 판으로 다시 켜졌다
- **WHEN** 리더의 다음 틱이 온다
- **THEN** 상태를 바꾸지 않고 기다리며, 모든 노드가 다시 알리면 그 자리에서 잇는다

### Requirement: 미리 보기와 시작은 같은 계획을 쓴다

API는 `GET /cluster-upgrades/check`(기본 선택), `POST /cluster-upgrades/preview`, `POST /cluster-upgrades`에서 같은 계획 셈을 돌려, 앞의 둘은
점검과 계획을 200으로 답하고 만들기는 `blocking` 점검이 없을 때만 202로 업그레이드를 만들고 있으면 409 `upgrade_precheck_failed`와
`details.checks`로 거절해야 한다(SHALL).

#### Scenario: 관리되는 OS의 패치 계획

- **WHEN** `packages`를 `os`로 지정한다
- **THEN** 위트니스를 제외한 노드의 패키지 관리자와 확인 여부, 원본 변경, 선택한 파일 오류, 저장소 연결 및 검사 오류를 점검한다. 보안 패치 범위에서는 공지 정보 부족도 막는다
- **AND** 다른 차단이 없고 설치나 재부팅이 필요한 노드가 하나도 없으면 `os_patches_none`으로 시작을 막는다. 일부 노드만 할 일이 없으면 그 노드는 비우지 않고 건너뛴다

#### Scenario: 예약 허용 시각과 OS 패치 옵션

- **WHEN** `start_at`이 현재 시각 이하이거나 현재보다 90일을 넘게 뒤이거나 되돌리기에 예약을 준다
- **THEN** 400으로 거절한다. 90일 뒤의 경계는 허용한다
- **AND** `os_scope`는 `packages`가 `os`일 때만 받는다. OS 패치 또는 예약 생성을 요청하면 모든 노드의 `os-patching` 기능도 검사한다
- **AND** CLI에서 `--packages os`와 함께 보낸 `--scope`는 `os_scope`에, RFC 3339 형식의 `--at`은 초를 밀리초로 바꿔 `start_at`에 넣는다

#### Scenario: 묶음으로 앞 판을 지정한다

- **GIVEN** `packages`가 `file`이고 `bundle`은 현재 노드보다 낮은 판이다
- **WHEN** `rollback`을 켜지 않은 계획을 미리 본다
- **THEN** `bundle_older`가 시작을 막는다
- **AND** `rollback: true`면 앞 판의 읽기 검사 결과를 적용하고 `rollback_lossy`에 한해서만 `accept_loss`로 손실을 받아들일 수 있다

#### Scenario: 막는 점검이 있다

- **GIVEN** 투표 노드가 하나이고 그 노드가 업데이트를 확인하지 않는다
- **WHEN** 관리자가 `GET /cluster-upgrades/check`를 부르고 `{}`로 `POST /cluster-upgrades`를 부른다
- **THEN** 앞은 200이고 `can_start`는 `false`이며 `checks`에 수준 `blocking`인 `quorum_margin`과 `updates`가 있다
- **AND** 뒤는 409 `upgrade_precheck_failed`이고 `details.checks`에 막는 점검만 있다

#### Scenario: 시작할 수 있다

- **WHEN** 같은 클러스터에 `{"packages": "skip", "restart": "daemon", "allow_no_quorum_margin": true}`로 `POST /cluster-upgrades`를 부른다
- **THEN** 202이고 이름은 `upgrade-<연월일>-<시분초>`, `status.state`는 `running`, 노드 줄의 `state`는 `pending`이다

#### Scenario: 고르지 않은 칸과 모르는 칸

- **WHEN** 본문에서 `packages`·`restart`·`move_back`을 뺀다
- **THEN** `apt`·`auto`·`false`로 본다
- **AND** 모르는 칸이나 모르는 값(`"packages": "yum"`)이 있으면 400 `invalid_request`로 거절한다

#### Scenario: 일부 노드만 목표 판에 도달했다

- **WHEN** 고른 묶음과 같은 판인 일반 노드와 아직 올려야 하는 노드가 함께 있다
- **THEN** 이미 같은 판인 노드의 계획에는 `already runs`와 판을 건너뛰는 이유로 적는다. 남은 노드의 준비가 끝나지 않으면 `bundle_not_ready`가 시작을 막는다

### Requirement: 투표 노드가 셋보다 적으면 알고 받아들여야 시작한다

사전 점검은 투표 노드가 셋보다 적으면 `quorum_margin`을 `params.voters`와 함께 내고, `allow_no_quorum_margin`이 참이면 그 수준을 `blocking`에서
`warning`으로 낮춰야 한다(SHALL).

#### Scenario: 받아들이지 않았다

- **GIVEN** 투표 노드가 하나다
- **WHEN** `GET /cluster-upgrades/check`를 부른다
- **THEN** `quorum_margin`이 `blocking`이고 `params.voters`는 `"1"`이다

#### Scenario: 알고 받아들인다

- **WHEN** 같은 클러스터에 `{"packages": "skip", "allow_no_quorum_margin": true}`로 미리 본다
- **THEN** `quorum_margin`은 `warning`이고 `can_start`는 `true`다

### Requirement: 업데이트를 확인하지 않는 노드는 apt로 올리지 않는다

사전 점검은 `packages`가 `apt`이고 업데이트 상태를 알리지 않는 노드(위트니스 제외)가 있으면 그 이름을 담은 `updates`를 `blocking`으로 내야
한다(SHALL).

#### Scenario: apt가 없는 노드

- **GIVEN** 한 노드의 `status.updates`가 없다
- **WHEN** 기본 선택으로 점검한다
- **THEN** `updates`가 `blocking`이고 `nodes`에 그 노드가 있다

#### Scenario: 꾸러미 단계를 건너뛴다

- **WHEN** 같은 클러스터에 `{"packages": "skip"}`으로 미리 본다
- **THEN** `updates` 점검이 없다

### Requirement: 꺼진 노드나 끝나지 않은 일이 있으면 시작하지 않는다

사전 점검은 끝나지 않은 업그레이드(`upgrade_running`), 오프라인 노드(`offline`), 끝나지 않은 `vm-migrate`·`node-drain`·`node-upgrade`·`node-package-install`·`node-os-patch`·
`node-restart`·`san-prepare`·`vm-move-cold`·`vm-ft-protect` Task(`busy`)가 있으면 각각 `blocking`으로 내야 한다(SHALL).

#### Scenario: 공유 LVM 준비가 대기 중이다

- **GIVEN** `pending` 상태의 `san-prepare` Task가 있다
- **WHEN** 클러스터 업그레이드를 사전 점검한다
- **THEN** `busy`가 시작을 막고 종류에 `san-prepare`를 포함한다

#### Scenario: 이동과 비우기가 돌고 있다

- **GIVEN** 끝나지 않은 `node-drain`과 `vm-migrate` Task가 있다
- **WHEN** 점검한다
- **THEN** `busy`가 `blocking`이고 `params.kinds`는 `node-drain, vm-migrate`다

#### Scenario: 꺼진 위트니스

- **GIVEN** 위트니스가 오프라인이다
- **WHEN** 점검한다
- **THEN** `offline`이 `blocking`이고 `nodes`에 위트니스의 이름이 있다

#### Scenario: 끝나지 않은 업그레이드

- **GIVEN** 업그레이드 `upgrade-20261217-101500`이 `paused`다
- **WHEN** 점검한다
- **THEN** `upgrade_running`이 `blocking`이고 `params.name`은 그 이름이다

#### Scenario: 비우기와 이중화 보호 작업이 끝나지 않았다

- **GIVEN** 끝나지 않은 `node-drain` Task 하나와 `vm-ft-protect` Task 둘이 있다
- **WHEN** 업그레이드를 미리 본다
- **THEN** `busy`가 `blocking`이고 `params.kinds`에는 중복을 빼고 이름순으로 `node-drain, vm-ft-protect`가 적힌다

### Requirement: 비운 VM이 갈 곳과 HA 예약이 있어야 시작한다

사전 점검은 노드를 차례로 비우는 시뮬레이션에서 그 노드에 지금 도는 `live` VM이 갈 곳이 없으면 `evacuation`을, 비운 동안 설정 `ha_reserve`를
지키지 못하는 노드가 있으면 `ha_reserve`를 `blocking`으로 내야 한다(SHALL).

#### Scenario: 이중화 VM을 보조로 넘길 수 있다

- **GIVEN** 실행 노드 `a`와 보조 노드 `b`가 있고 VM은 `protected`다
- **WHEN** `a`를 비우는 단계를 계산한다
- **THEN** `b`로 인계할 수 있으면 이 VM 때문에 `evacuation`으로 막히지 않는다

#### Scenario: 받을 노드가 없다

- **GIVEN** 노드 둘 가운데 `node1`의 VM `web`을 배치 규칙 때문에 `node2`가 받을 수 없다
- **WHEN** 점검한다
- **THEN** `evacuation`이 `blocking`이고 `vms`에 `web (placement rule never)`처럼 이름과 까닭이 있다

#### Scenario: HA 예약이 깨진다

- **GIVEN** 설정 `ha_reserve`가 있고 `node2`를 비우면 그 예약을 지킬 수 없다
- **WHEN** 점검한다
- **THEN** `ha_reserve`가 `blocking`이고 `nodes`에 `node2`가 있다

#### Scenario: 되돌리기를 골랐다

- **WHEN** `move_back`을 참으로 미리 본다
- **THEN** 노드마다 앞 노드의 VM이 원래 자리로 돌아온 상태에서 갈 곳과 HA 예약을 셈한다(거짓이면 옮겨 간 상태에서 이어 셈한다)

### Requirement: 시작을 막지 않는 사정은 주의로 알린다

사전 점검은 최근 성공한 클러스터 상태 백업이 없음(`state_backup`, 일반 업그레이드 24시간·롤백 1시간), 이미 유지보수인 노드(`maintenance`), 지난 업데이트 확인
실패(`updates_failed`, `apt`만), 도는 VM 백업(`backups`), 일반 업그레이드에서 부 번호를 둘 이상 올리거나 주 번호를 바꾸는 일(`version_skip`), 노드마다 다른
데이터 형식(`data_format`), 라이브로 옮길 수 없는 VM(`unmovable_vms`)을 `warning`으로 내야 한다(SHALL).

#### Scenario: 상태 백업을 만든 뒤

- **GIVEN** 상태 백업이 한 번도 성공하지 않아 `state_backup` 주의가 있다
- **WHEN** 상태 백업이 성공한 뒤 다시 점검한다
- **THEN** `state_backup`이 없다

#### Scenario: 판을 건너뛴다

- **GIVEN** 위트니스를 뺀 노드의 가장 낮은 판이 `0.1.0`이고 노드 업데이트가 `orbivisor` 꾸러미의 `0.3.0`을 알렸다
- **WHEN** 점검한다
- **THEN** `version_skip`이 `warning`이다
- **AND** 새 판이 `0.2.0`이면 이 점검이 없다

#### Scenario: 새 판을 모른다

- **GIVEN** 업데이트 묶음을 고르지 않았고 어느 노드의 업데이트 목록에도 `orbivisor` 꾸러미가 없다
- **WHEN** 점검한다
- **THEN** 답에 `to_version`이 없고 `version_skip`도 나오지 않는다
- **AND** 묶음을 고르면 노드별 후보보다 묶음의 판을 우선해 `to_version`으로 쓴다

#### Scenario: 이미 유지보수인 노드

- **GIVEN** 위트니스가 아닌 `node3`이 유지보수다
- **WHEN** 점검하고 업그레이드를 끝까지 돌린다
- **THEN** 점검에 `maintenance` 주의와 `node3`이 있고, 업그레이드는 `node3`을 올린 뒤 유지보수를 푼다

#### Scenario: 일반 업그레이드와 롤백의 기준 판과 백업 기한

- **GIVEN** 일반 노드의 판은 `0.1.99`·`0.1.100`·`0.1.102`이고 위트니스는 `0.2.0`이며 마지막으로 성공한 상태 백업은 2시간 전이다
- **WHEN** 일반 업그레이드와 준비된 `0.1.98` 묶음으로의 롤백을 각각 미리 본다
- **THEN** 둘 다 위트니스를 빼며, 일반 업그레이드는 주·부 번호가 같아 문자열순으로 앞선 `0.1.100`을 `from_version`으로 쓰고 `state_backup` 주의가 없다
- **AND** 롤백은 판 비교로 가장 높은 `0.1.102`를 `from_version`으로 쓰고 `state_backup` 주의에 `params.hours`를 `"1"`로 담으며 `version_skip`은 검사하지 않는다

### Requirement: 위트니스가 처음이고 리더가 마지막이다

계획은 위트니스를 맨 앞, 만들 때의 리더를 맨 뒤, 나머지를 이름 순으로 놓고, 실행은 다음 노드를 고를 때 지금 리더가 아닌 기다리는 노드가 있으면
그 노드를 먼저 골라야 한다(SHALL).

#### Scenario: 계획의 차례

- **GIVEN** 노드 `a`(리더), `b`, `c`와 위트니스 `w`가 있다
- **WHEN** 미리 본다
- **THEN** 차례는 `w`, `b`, `c`, `a`이고 `role`은 `witness`, `node`, `node`, `leader`다

#### Scenario: 차례의 앞 노드가 리더다

- **GIVEN** 노드 줄이 `n1`, `n2`, `n3` 차례이고 지금 리더는 `n1`이다
- **WHEN** 끝까지 돌린다
- **THEN** `n2`, `n3`, `n1` 차례로 올린다

### Requirement: 위트니스와 `skip`을 고른 VM의 노드는 건드리지 않는다

업그레이드는 위트니스와 `skip`을 고른 켜진 VM이 있는 노드를 만들 때부터 `skipped`로 두고 까닭을 적으며, 그 노드에 어떤 단계도 내지 않아야
한다(SHALL).

#### Scenario: 위트니스

- **GIVEN** 노드 셋 가운데 하나가 건너뛸 까닭을 가졌다
- **WHEN** 끝까지 돌린다
- **THEN** 그 노드는 `skipped`이고 유지보수·비우기·꾸러미·다시 켜기가 한 번도 나가지 않으며 업그레이드는 `succeeded`다

#### Scenario: VM이 노드를 건너뛰게 한다

- **GIVEN** `node2`에 켜진 VM `build`가 있다
- **WHEN** `vm_actions`에 `build`의 id를 `skip`으로 적어 미리 본다
- **THEN** `node2`의 `skip`은 `VM build is set to skip this node`이고 `eta_secs`는 0이다

### Requirement: VM마다 고를 수 있는 처리와 기본이 정해져 있다

계획은 켜진 VM마다 고를 수 있는 처리(`choices`)를 내고, `vm_actions`에 없거나 고를 수 없는 처리를 적은 VM에는 기본 처리를 써야 한다(SHALL).

#### Scenario: 라이브로 옮길 수 있는 VM

- **WHEN** 로컬 디스크를 가진 보통 VM이 있는 노드의 계획을 본다
- **THEN** `choices`는 `live`, `cold`, `stay`, `skip`이고 `action`은 `live`다
- **AND** `disk_bytes`에 대상으로 복사할 디스크의 크기가 있다

#### Scenario: GPU VM과 기밀 VM

- **WHEN** GPU VM이나 기밀 VM이 있다
- **THEN** `choices`는 `cold`, `stay`, `skip`이고 기본은 `stay`다
- **AND** 이동 정책(`gpu_policy`, 없으면 클러스터 기본)이 `restart`면 기본은 `cold`다

#### Scenario: 옮길 길이 없는 VM

- **WHEN** 노드 로컬 풀의 ISO를 넣은 VM이나 `qemu-hvf` 노드의 VM이 있다
- **THEN** `choices`는 `stay`, `skip`이고 기본은 `stay`다

#### Scenario: 고를 수 없는 처리

- **WHEN** GPU VM에 `live`를 적어 미리 본다
- **THEN** 거절하지 않고 `action`이 그 VM의 기본 처리다

#### Scenario: 노드와 커널을 공유하는 컨테이너

- **WHEN** HVF가 아닌 노드에서 GPU·기밀 VM 조건에 해당하지 않고 노드와 커널을 공유한다
- **THEN** 사유는 `container`이고 `cold`·`stay`·`skip` 중에서 고른다
- **AND** VM에 별도 이동 정책이 없으면 클러스터 GPU 정책과 관계없이 `restart`를 적용해 `cold`가 기본이다

### Requirement: 옮길 수 없거나 갈 곳이 없는 VM은 까닭의 갈래를 알린다

계획은 라이브로 옮길 수 없는 VM과 갈 곳이 없는 `live` VM에 영어 `reason`과 갈래 `reason_code`, 값 `reason_params`를 붙여야 한다(SHALL).

#### Scenario: 노드 로컬 ISO

- **GIVEN** VM `web`의 CD-ROM에 노드 로컬 풀 `local`의 ISO `installer`가 있다
- **WHEN** `GET /cluster-upgrades/check`를 부른다
- **THEN** `web`의 `reason_code`는 `local_cdrom`이고 `reason_params`는 `{"iso": "installer", "pool": "local"}`이다

#### Scenario: 배치 규칙 때문에 갈 곳이 없다

- **GIVEN** 규칙 `never`가 `web`이 `node2`로 가는 것을 막는다
- **WHEN** 점검한다
- **THEN** `reason`은 `placement rule never`, `reason_code`는 `placement_rule`, `reason_params`는 `{"rules": "never"}`다

### Requirement: 계획은 노드마다 예상 시간을 알린다

계획은 갈 곳이 정해진 실행 VM의 이동 시간(이중화 인계는 한 대에 5초)을 보내기 칸 수대로 겹쳐 계산하고, 그 값(`move_back`이면 두 배)에
꾸러미(`apt` 120초, `file` 30초, `os` 300초, `skip` 0초), 다시 켜기(데몬 30초, 재부팅 240초), 건강 확인 15초를 더해 노드의 `eta_secs`를 내고 링크 속도를 어림한 노드를
`assumed_links`에 적어야 한다(SHALL).

#### Scenario: 업데이트 파일 설치

- **WHEN** 옮길 VM 없이 파일로 올릴 노드에서 데몬만 다시 켠다
- **THEN** 설치 30초와 데몬 재시작 30초, 건강 확인 15초를 합해 75초다

#### Scenario: 이동 셋과 되돌리기

- **GIVEN** 노드에 10초짜리 이동이 셋이고 보내기 칸은 2다
- **WHEN** `apt`, 데몬만 다시 켜기, 되돌리기로 셈한다
- **THEN** 40 + 120 + 30 + 15 = 205초다

#### Scenario: 콜드 마이그레이션

- **GIVEN** 이중화 설정이 없고 라이브로도 옮길 수 있으며 시뮬레이션이 갈 곳을 찾은 VM이 있다
- **WHEN** 그 VM의 처리를 `cold`로 고른다
- **THEN** 그 VM의 `eta_secs`는 60이다

#### Scenario: 링크 속도를 모르는 노드

- **GIVEN** `node1`이 인터페이스 속도를 알리지 않고 설정 `migration.link_mbps`도 없다
- **WHEN** 미리 본다
- **THEN** `assumed_links`는 `["node1"]`이다

#### Scenario: 보조로 인계할 수 있는 VM의 예상 시간

- **GIVEN** 보내기 칸은 하나이고 실행 중인 이중화 VM 한 대를 보조에 넘길 수 있다
- **WHEN** `cold`를 고르고 `move_back`을 켠 채 파일로 설치하고 데몬만 다시 시작하는 계획을 세운다
- **THEN** 메모리와 디스크를 복사하지 않아 그 VM의 `eta_secs`는 5다
- **AND** 노드의 `eta_secs`는 5 × 2 + 30 + 30 + 15 = 85다

### Requirement: 끝나지 않은 업그레이드는 하나뿐이다

클러스터 저장소는 상태가 `scheduled`·`running`·`paused`·`blocked`·`aborting`인 업그레이드가 있으면 새 업그레이드의 저장을 거절해야 한다(SHALL).

#### Scenario: 예약하고 나서 시작하기 전까지

- **WHEN** 예약 시각을 기다리거나 시작 점검이 막혀 `scheduled`로 남아 있다
- **THEN** 예약도 미완료로 보아 다른 시작과 예약을 차단하고 예약 기록을 직접 삭제할 수 없다. 참조하는 묶음을 지우면 `bundle_in_use`로 거절한다
- **AND** `is_active`에서는 `scheduled`를 제외한다. 예약을 취소해 `aborting`으로 넘어가면 실제 시작 시각이 없어도 진행 중으로 본다. 노드 업데이트, 스토리지 균형, 프록시 조정, 자동 확장, CA 교체는 예약만으로 막지 않는다. CA 교체가 진행 중이면 정작 예약을 시작할 때 다시 차단된다

#### Scenario: 도는 중에 또 시작한다

- **GIVEN** 업그레이드가 `running`이다
- **WHEN** `POST /cluster-upgrades`를 다시 부른다
- **THEN** 사전 점검에 `upgrade_running`이 있어 409 `upgrade_precheck_failed`다

#### Scenario: 거의 함께 시작한다

- **WHEN** 두 요청이 모두 점검을 지난 뒤 저장한다
- **THEN** 하나만 만들어지고 다른 하나는 409 `upgrade_running`이다

### Requirement: 한 노드가 모든 단계를 마친 뒤 다음 노드로 간다

업그레이드는 노드마다 `maintenance`, `evacuate`, `packages`, `restart`, `health`, `exit_maintenance` 차례로(되돌리기를 골랐고 옮긴 VM이 있으면
`move_back`까지) 나아가고, 한 노드가 `done`이나 `skipped`가 된 뒤에만 다음 노드를 시작해야 한다(SHALL).

#### Scenario: OS 패치의 설치와 재부팅

- **WHEN** `os` 노드가 패키지 단계에 도달한다
- **THEN** 선택한 범위를 담은 `node-os-patch` 작업을 실행한다. 자동 재부팅은 설치 결과의 `reboot_required`를 따른다
- **AND** 재부팅했는데도 적용 대기가 남으면 건강 검사에서 문제로 기록한다

#### Scenario: 노드 하나의 차례

- **WHEN** VM 하나가 도는 `n2`를 올린다
- **THEN** 유지보수 켜기, 비우기, 꾸러미, 다시 켜기, 유지보수 끄기가 이 차례로 한 번씩 나간다

#### Scenario: 꾸러미 단계의 두 값

- **WHEN** `packages`가 `apt`인 업그레이드가 `packages` 단계에 온다
- **THEN** 그 노드에 `node-upgrade` Task를 내고 끝나기를 한도 없이 기다린다
- **AND** `skip`이면 Task를 내지 않고 `restart`로 간다

#### Scenario: 노드가 꺼져 있다

- **GIVEN** 시작한 뒤 다음 차례의 노드가 오프라인이 됐다
- **WHEN** 그 노드의 `maintenance` 단계에 온다
- **THEN** 노드는 `failed`, `error`는 `the node is offline`이고 업그레이드는 `blocked`다

#### Scenario: 시작한 뒤 더해진 노드와 VM

- **GIVEN** 업그레이드를 시작한 뒤 노드 `n4`가 합류했고, 아직 차례가 오지 않은 `n3`에 보통 VM이 새로 켜졌다
- **WHEN** 끝까지 돌린다
- **THEN** 노드 줄은 만들 때 정한 그대로라 `n4`는 올리지 않는다
- **AND** 새 VM은 고른 처리가 없는 VM으로 비워 라이브 마이그레이션한다

#### Scenario: 파일을 설치할 차례

- **WHEN** 선택한 묶음의 ID가 설정된 노드가 꾸러미 단계에 들어간다
- **THEN** 해당 ID를 가진 `node-package-install` Task를 노드에 맡긴다

### Requirement: 비우기는 `stay`인 VM을 남기고 옮긴 VM을 적는다

업그레이드는 `evacuate` 단계에서 그 노드에 `node-drain` Task를 내고, `stay`가 아닌 켜진 VM 가운데 끝났을 때 다른 노드에 있는 것을 노드 줄의
`moved`에 간 곳과 함께 적어야 한다(SHALL).

#### Scenario: 이중화용 QEMU를 바꾼 뒤 보조를 다시 맺지 못한다

- **GIVEN** 노드가 시작할 때 읽은 FT용 QEMU 빌드가 상대와 다르게 남아 보호할 수 없고 업그레이드가 실행 노드를 비운다
- **WHEN** FT VM을 인계할 상대가 없어 넘기기에 실패한다
- **THEN** `fault tolerant VM not handed over`로 그 VM을 옮기지 못한 것으로 남겨 업그레이드의 비우기도 막힐 수 있다

#### Scenario: 하나는 남기고 하나는 옮긴다

- **GIVEN** `n2`에 VM 둘이 돌고 하나는 `stay`다
- **WHEN** `n2`를 비운다
- **THEN** 옮길 VM으로 세는 것은 하나이고, `moved`에 그 VM의 id와 옮겨 간 노드가 있다

#### Scenario: 이미 도는 비우기

- **GIVEN** 그 노드에 끝나지 않은 `node-drain` Task가 있다
- **WHEN** 비우기를 낼 차례다
- **THEN** 새로 만들지 않고 그 Task를 기다린다(꾸러미와 다시 켜기도 같다)

### Requirement: 재부팅할지는 고른 값과 커널 꾸러미로 정한다

업그레이드는 계획의 `reboot`과 `node-restart` Task에서 `restart`가 `reboot`이면 호스트를, `daemon`이면 orbivisord만 다시 켜기로 하고, 기본값
`auto`이면 `apt`·`skip`은 목록에 `linux-image`나 `kernel`로 시작하는 꾸러미가 있는지 따르고 `file`은 호스트를 재부팅하지 않으며 `os`는 계획할 때의 예상과 설치 결과를 구별해야 한다(SHALL).

#### Scenario: OS 설치가 예상과 다르게 재부팅을 요구한다

- **WHEN** OS를 패치하고 재시작 방식을 `auto`로 둔다
- **THEN** 계획은 `expects_reboot(scope)`를 쓰고 실행은 설치 뒤 `reboot_required`를 따른다
- **AND** 재부팅했는데도 적용 대기가 해소되지 않으면 건강 검사 시간 초과 뒤 진행을 막는다. `daemon`을 골라 호스트를 재부팅하지 않은 경우에는 경고를 남긴다

#### Scenario: 파일 방식의 기본 재시작

- **WHEN** 노드의 업데이트 목록에 커널이 있지만 `packages=file`, `restart=auto`다
- **THEN** 노드 전체를 재부팅하지 않고 데몬만 다시 켠다

#### Scenario: 커널 꾸러미가 있다

- **GIVEN** `node2`의 업데이트 목록에 `linux-image-6.12.0-1-amd64`가 있다
- **WHEN** 기본 선택으로 점검한다
- **THEN** 계획에서 `node2`의 `reboot`은 `true`이고 다시 켜기를 240초로 셈한다

#### Scenario: 커널 꾸러미가 없다

- **GIVEN** `node2`의 업데이트 목록에 `orbivisor`만 있다
- **WHEN** 기본 선택으로 `node2`를 올린다
- **THEN** 계획의 `reboot`은 `false`이고, 나가는 `node-restart`의 `reboot`도 거짓이다

#### Scenario: 고른 값이 먼저다

- **GIVEN** `node2`의 업데이트 목록에 커널 꾸러미가 있다
- **WHEN** `restart`를 `daemon`으로 고른다
- **THEN** `node2`의 `reboot`은 `false`다
- **AND** `reboot`으로 고르면 커널 꾸러미가 없는 노드도 `true`다

### Requirement: 다시 켜기는 성공을 먼저 적고 데몬 밖에서 한다

노드는 `node-restart` Task를 받으면 Task를 `succeeded`로 쓴 뒤 일시 systemd 유닛으로 2초 뒤에 orbivisord를, `reboot`이 참이면 호스트를 다시 켜야
한다(SHALL).

#### Scenario: 데몬만

- **GIVEN** 업그레이드의 `restart`가 `daemon`이다
- **WHEN** Linux 노드가 `node-restart`를 받는다
- **THEN** `systemd-run --on-active=2`로 `systemctl restart orbivisord.service`를 예약하고, VM은 계속 돈다

#### Scenario: 재부팅

- **GIVEN** `restart`가 `reboot`이다
- **WHEN** 다시 켜기 단계에 온다
- **THEN** `reboot`이 참인 Task가 나가고 노드는 `systemctl reboot`을 예약한다

#### Scenario: 스스로 다시 켤 수 없는 노드

- **WHEN** Linux가 아닌 노드가 이 Task를 받는다
- **THEN** Task가 `this node cannot restart itself`로 실패하고 업그레이드는 `blocked`가 된다

#### Scenario: 다시 켜기를 예약하지 못한다

- **GIVEN** 노드가 Task를 `succeeded`로 쓴 뒤다
- **WHEN** `systemd-run`이 0이 아닌 코드로 끝난다
- **THEN** Task는 `succeeded`로 남고, 업그레이드는 새 시작 시각을 기다리다 한도(데몬 10분, 재부팅 30분)를 넘겨 멈춘다
- **AND** `systemd-run`을 실행하지도 못하면 Task가 `failed`로 바뀌고 업그레이드는 `restart: `로 시작하는 까닭으로 곧 멈춘다

### Requirement: 새 시작 시각을 보아야 다시 켜진 것이다

업그레이드는 노드가 온라인이고 `status.started_at`이 다시 켜기 전보다 뒤일 때만 건강 확인으로 넘어가고, 데몬은 10분, 재부팅은 30분을 넘기면
실패로 멈춰야 한다(SHALL).

#### Scenario: 아직 다시 켜지지 않았다

- **GIVEN** `node-restart`가 성공했고 노드가 온라인이지만 `started_at`이 그대로다
- **WHEN** 59초가 지났다
- **THEN** 기다린다

#### Scenario: 재부팅에서 돌아오지 않는다

- **WHEN** 재부팅을 낸 지 30분이 넘도록 새 `started_at`이 없다
- **THEN** 업그레이드는 `blocked`이고 노드의 `error`는 `the node did not come back within 30 minutes`다

### Requirement: 건강이 5초 이어져야 유지보수를 푼다

업그레이드는 노드가 온라인이고 클러스터에 리더가 있으며, 노드가 판을 알리고(파일 방식에서 목표 판이 있으면 그 판과 일치하고) 시작 때 알린 기능
전부(롤백은 그중 대상 판도 지원하는 기능)를 알리는 상태가 5초 이어지면 유지보수를 풀고, 5분 안에 그렇게 되지 않으면 실패로 멈춰야 한다(SHALL).

#### Scenario: 설치 전 판이 계속 실행된다

- **WHEN** 파일 방식의 목표가 `9.9.9`인데 노드가 `9.9.8`을 알린다
- **THEN** 건강 확인에 실패하고 기존에 쌓은 연속 정상 시간도 인정하지 않는다

#### Scenario: 잠깐 건강하다

- **GIVEN** 건강 확인이 처음 지난 지 2초다
- **WHEN** 다음 틱이 온다
- **THEN** 기다리고, 5초가 되면 `exit_maintenance`로 간다

#### Scenario: 기능이 줄었다

- **GIVEN** 노드가 시작할 때 알린 기능 `c`를 다시 켠 뒤 알리지 않으며, 롤백이라면 대상 판도 `c`를 지원한다
- **WHEN** 5분이 넘는다
- **THEN** `blocked`이고 `error`는 `the node is not healthy: features went missing: c`다

#### Scenario: 판이 그대로다

- **GIVEN** 노드가 다시 켜기 전과 같은 판으로 켜졌다
- **WHEN** 건강한 상태가 5초 이어진다
- **THEN** 앞뒤 판을 견주지 않고 유지보수를 풀어 노드는 `done`이다

#### Scenario: 건강한 뒤 꺼졌다

- **GIVEN** `exit_maintenance`에서 노드가 오프라인이다
- **WHEN** 중단도 건너뛰기도 하지 않았다
- **THEN** 노드가 돌아올 때까지 한도 없이 기다린다

#### Scenario: 되돌릴 판에 없는 기능만 빠졌다

- **GIVEN** 노드의 `features_before`는 `a`·`b`·`new`이고 `rollback.features`는 `a`·`b`·`c`다
- **WHEN** 노드가 대상 판으로 켜져 `a`·`b`를 알리고 다른 건강 조건도 5초 동안 충족한다
- **THEN** `new`는 대상 판에 없고 `c`는 시작 때 알리지 않았으므로 두 기능이 없어도 건강 확인을 통과한다
- **AND** 시작할 때 알린 기능이 `a`·`c`·`new`였다면 `features went missing: c`가 건강 확인을 막는다

### Requirement: 실패한 단계에서 멈추고 다시 시도나 건너뛰기를 기다린다

업그레이드는 유지보수 풀기와 되돌리기가 아닌 단계가 실패하면 그 노드를 `failed`, 업그레이드를 `blocked`로 두고 아무 일도 하지 않다가,
`POST /cluster-upgrades/{key}/actions/retry`면 같은 단계를 다시 하고 `POST /cluster-upgrades/{key}/actions/skip`이면 그 노드의 유지보수를 풀고 다음
노드로 가야 한다(SHALL).

#### Scenario: 꾸러미가 실패한 뒤 다시 시도한다

- **GIVEN** 첫 노드의 꾸러미 단계가 실패해 `error`가 `packages: `로 시작한다
- **WHEN** 원인을 고치고 다시 시도한다
- **THEN** 꾸러미 단계를 다시 내고 끝까지 가 `succeeded`가 된다

#### Scenario: 건너뛴다

- **WHEN** 같은 때 건너뛴다
- **THEN** 그 노드는 다시 켜지 않고 유지보수에서 풀려 `skipped`가 되며, 나머지 노드를 올리고 `succeeded`로 끝난다

#### Scenario: 건너뛸 노드가 꺼져 있다

- **GIVEN** 유지보수에 들어간 노드가 실패로 멈췄고 지금 오프라인이다
- **WHEN** 그 노드를 건너뛴다
- **THEN** 유지보수를 풀지 않은 채 `skipped`로 두고 `warnings`에 `the node is offline; take it out of maintenance yourself`를 남긴다
- **AND** 유지보수에 들어가기 전에 오프라인으로 멈춘 노드면 `warnings` 없이 `skipped`다

#### Scenario: 다시 켠 뒤 멈춘 노드를 건너뛴다

- **GIVEN** 노드가 다시 켜진 뒤 건강 확인이 5분을 넘겨 멈췄다
- **WHEN** 그 노드를 건너뛴다
- **THEN** 새 판으로 켜졌어도 `skipped`이고 `version_after`가 없으며, 요약의 올린 노드 수에 들지 않는다

#### Scenario: 유지보수 풀기가 실패한다

- **GIVEN** 노드가 `exit_maintenance` 단계다
- **WHEN** 노드의 유지보수를 끄는 쓰기가 실패한다
- **THEN** `blocked`가 되지 않고 다음 틱에 다시 한다

#### Scenario: 멈춰 있지 않다

- **GIVEN** 업그레이드가 `running`이다
- **WHEN** 다시 시도나 건너뛰기를 부른다
- **THEN** 409 `upgrade_not_blocked`다

### Requirement: 일시정지는 다음 일을 시작하지 않는다

업그레이드는 `POST /cluster-upgrades/{key}/actions/pause`를 받으면 이미 낸 Task는 그대로 두고 `paused`가 되어 새 일을 내지 않으며,
`POST /cluster-upgrades/{key}/actions/resume`이면 그 자리에서 이어야 한다(SHALL).

#### Scenario: 멈췄다가 잇는다

- **GIVEN** 업그레이드가 `running`이다
- **WHEN** 일시정지한 뒤 이어 간다
- **THEN** 일시정지의 답은 200이고 `pause_requested`가 참이며, 리더가 받으면 `paused`다
- **AND** 이어 가면 남은 노드를 올려 `succeeded`가 된다

#### Scenario: 이미 멈춘 업그레이드

- **WHEN** `blocked`인 업그레이드에 일시정지나 이어 가기를 부른다
- **THEN** 200이고 상태는 `blocked` 그대로다

#### Scenario: 중단하는 중이다

- **GIVEN** 업그레이드가 `aborting`이다
- **WHEN** 일시정지나 이어 가기, 또는 중단을 다시 부른다
- **THEN** 200이고 아무것도 바뀌지 않는다

#### Scenario: 기록이 계속 바뀐다

- **WHEN** 동작을 저장하려 할 때마다 그사이 기록이 바뀌어 열 번 내리 어긋난다
- **THEN** 409 `busy`다

#### Scenario: CA 교체 중 다시 시작

- **WHEN** 교체가 진행 중일 때 일시정지한 업그레이드의 `resume`을 요청한다
- **THEN** 409 `ca_rotation_running`으로 거절하고 일시정지를 풀지 않는다

### Requirement: 중단은 지금 노드를 유지보수에서 풀고 끝낸다

업그레이드는 `POST /cluster-upgrades/{key}/actions/abort`를 받으면 꾸러미나 다시 켜기를 시작하지 않은 노드와 실패로 멈춘 노드는 바로 유지보수에서
풀고, 시작해 도는 노드는 건강 확인까지 마친 뒤 풀며, 기다리던 노드를 `skipped`로 두고 `aborted`로 끝나야 한다(SHALL).

#### Scenario: 유지보수에 들어간 뒤 중단한다

- **GIVEN** `n2`가 유지보수에 들어갔고 꾸러미는 시작하지 않았다
- **WHEN** 중단한다
- **THEN** `n2`의 유지보수가 풀리고 모든 노드가 `skipped`, 업그레이드는 `aborted`다

#### Scenario: 비우는 중에 중단한다

- **GIVEN** `node-drain` Task가 돌고 있다
- **WHEN** 중단한다
- **THEN** 비우기가 끝나기를 기다리지 않고 유지보수를 풀며, 이미 옮긴 VM을 되돌리지 않는다

#### Scenario: 꾸러미를 올리는 중에 중단한다

- **GIVEN** `packages`가 `apt`이고 꾸러미 Task가 돌고 있다
- **WHEN** 중단하고 그 Task가 성공한다
- **THEN** 다시 켜기와 건강 확인을 마친 뒤 유지보수를 풀고 그 노드는 `done`이다

#### Scenario: 멈춘 업그레이드를 중단한다

- **GIVEN** `n2`의 꾸러미 단계가 실패해 업그레이드가 `blocked`다
- **WHEN** 중단한다
- **THEN** `n2`를 다시 켜지 않고 유지보수에서 풀어 `skipped`로 두고 `aborted`로 끝난다

#### Scenario: 되돌리기를 고른 업그레이드를 중단한다

- **GIVEN** `move_back`이 참이고 VM을 비운 `n2`의 꾸러미 Task가 돌고 있다
- **WHEN** 중단한다
- **THEN** `n2`는 유지보수를 푼 뒤 되돌리는 이동을 내지 않고 `done`이다
- **AND** 되돌리는 이동을 이미 냈으면 그 이동이 끝나기를 기다린 뒤 끝낸다

### Requirement: 되돌리기는 옮긴 VM을 원래 노드로 옮기고 실패해도 멈추지 않는다

업그레이드는 `move_back`이 참이면 유지보수를 푼 뒤 `moved`의 VM 가운데 옮겨 간 노드에서 아직 도는 것을 원래 노드로 라이브 마이그레이션하고,
옮기지 못한 VM은 `warnings`에 적고 다음 노드로 가야 한다(SHALL).

#### Scenario: 둘을 되돌린다

- **GIVEN** `n2`의 VM 둘을 `n1`로 옮겼다
- **WHEN** `n2`의 유지보수를 푼다
- **THEN** 두 VM의 이동이 함께 나가고, 끝나면 둘 다 `n2`에서 돈다

#### Scenario: 되돌리지 못한 VM

- **WHEN** 배치 규칙이나 GPU 때문에 이동을 만들 수 없다
- **THEN** `warnings`에 `move back started (… not moved: <VM>: <까닭>)`이 남고 노드는 `done`이 된다

### Requirement: 리더가 Raft의 기록에서 이어 간다

리더는 2초마다 끝나지 않은 업그레이드를 Raft의 기록에서 읽어 나아가게 하고, 리더가 바뀌면 새 리더가 기록된 Task를 다시 내지 않고 이어야
한다(SHALL).

#### Scenario: 예약 시작의 재검사와 기한

- **GIVEN** 예약한 시각까지 `scheduled`로 기다린다
- **WHEN** 예약 시각이 도래하고 30분이 지나기 전이다
- **THEN** 리더가 계획을 다시 계산한다. 차단 사유가 생겼거나 예약 때보다 멈춰야 하는 VM이 추가되면 시작하지 않고 사유를 남긴다
- **AND** 시작하지 못한 채 예약 시각에서 30분 이상 지나면 `aborted`와 종료 시각, 시작하지 못한 이유를 남긴다

#### Scenario: 꾸러미 Task가 도는 중에 리더가 바뀐다

- **GIVEN** `n2`의 꾸러미 Task가 기록돼 있고 아직 돈다
- **WHEN** 다른 노드가 리더가 된다
- **THEN** 새 리더는 그 Task를 기다리고, 끝까지 돌아도 `n2`의 꾸러미 Task는 하나다

#### Scenario: 리더 노드를 다시 켠다

- **WHEN** 마지막 차례인 리더 노드를 다시 켠다
- **THEN** 업그레이드가 이어져 `succeeded`가 된다

#### Scenario: 다시 켜기를 낸 직후 리더가 바뀐다

- **GIVEN** 리더가 `node-restart`를 만들고 그 id를 기록하기 전에 리더가 바뀌었고, 그 Task는 이미 끝났다
- **WHEN** 새 리더가 잇는다
- **THEN** `node-restart`를 한 번 더 내 그 노드가 두 번 다시 켜질 수 있다

#### Scenario: 복구 보류

- **GIVEN** 상태 백업에서 되살린 클러스터가 복구 보류 중이다
- **WHEN** 리더의 틱이 온다
- **THEN** 노드를 비우거나 다시 켜지 않고, 보류를 풀면 잇는다

### Requirement: 끝나면 한 줄 요약을 남긴다

업그레이드는 끝날 때 시작 시 정한 `from_version`과 `to_version`, 업그레이드 또는 롤백을 마친 노드 수, 건너뛴 노드 수, 옮긴 VM 수와 걸린 분을
`status.summary`에 적고 같은 글을 감사 로그 `cluster-upgrade.finish`로 남겨야 한다(SHALL).

#### Scenario: 성공

- **GIVEN** 만들 때 노드의 판이 `0.1.0`이고 노드 업데이트가 `orbivisor` 꾸러미의 `0.2.0`을 알렸다
- **WHEN** 노드 셋을 올리고 VM 셋을 옮겨 `succeeded`가 된다
- **THEN** 요약은 `cluster upgrade 0.1.0 -> 0.2.0 finished: 3 node(s) upgraded, 0 skipped, 3 VM(s) moved, <분> min`이다
- **AND** 새 판을 알린 노드가 없었으면 `cluster upgrade from 0.1.0 finished: …`로 시작한다

#### Scenario: 중단

- **WHEN** 중단으로 끝난다
- **THEN** 요약의 `finished` 자리가 `aborted`다

#### Scenario: 롤백을 마쳤다

- **GIVEN** `spec.rollback`이 있고 `from_version`은 `0.1.25`, `to_version`은 `0.1.24`다
- **WHEN** 노드 하나를 되돌리고 노드를 건너뛰거나 VM을 옮기지 않은 채 90초 만에 성공한다
- **THEN** `status.summary`는 `cluster rollback 0.1.25 -> 0.1.24 finished: 1 node(s) rolled back, 0 skipped, 0 VM(s) moved, 2 min`이다
- **AND** `cluster-upgrade.finish`의 감사 기록에도 같은 글이 남는다

### Requirement: 끝난 업그레이드는 지울 수만 있다

API는 끝난(`succeeded`·`aborted`) 업그레이드에 온 다섯 동작을 409 `upgrade_finished`로, 끝나지 않은 업그레이드에 온
`DELETE /cluster-upgrades/{key}`를 409 `upgrade_running`으로 거절하고, 리더는 끝난 업그레이드를 새것부터 20개만 남겨야 한다(SHALL).

#### Scenario: 도는 업그레이드를 지운다

- **GIVEN** 업그레이드가 `running`이다
- **WHEN** 지운다
- **THEN** 409 `upgrade_running`이고, 끝난 업그레이드면 204다

#### Scenario: 끝난 뒤 중단한다

- **GIVEN** 업그레이드가 `succeeded`다
- **WHEN** 중단을 부른다
- **THEN** 409 `upgrade_finished`다

#### Scenario: 스물한 번째

- **GIVEN** 끝난 업그레이드가 21개다
- **WHEN** 리더의 틱이 온다
- **THEN** 가장 오래된 것이 지워진다

### Requirement: CLI는 이름을 풀고 끝나거나 멈출 때까지 따라간다

CLI는 `cluster upgrade preview`와 `cluster upgrade start`의 `--vm VM=ACTION`에서 VM 이름을 id로 바꿔 보내고, `cluster upgrade start --wait`이면
업그레이드가 끝나거나 멈출 때까지 3초마다 읽어 단계를 stderr에 쓰며 `succeeded`가 아니면 0이 아닌 코드로 끝나야 한다(SHALL).

#### Scenario: 앞 판으로 내리면서 VM 배치도 복귀시킨다

- **WHEN** `cluster upgrade preview` 또는 `cluster upgrade start`에 `--bundle 0.1.24 --rollback --accept-loss --move-back`을 준다
- **THEN** 앞 판으로 내리는 `rollback`과 손실 동의 `accept_loss`, 옮긴 VM을 제자리로 돌리는 `move_back`을 각각 참으로 보낸다

#### Scenario: 서명한 업데이트 파일을 선택한다

- **WHEN** `cluster upgrade preview --bundle 9.9.9` 또는 `cluster upgrade start --bundle 9.9.9`를 실행한다
- **THEN** `packages=file`과 `bundle=9.9.9`를 보낸다. 묶음 관리와 노드별 준비 조건은 `update-bundles`가 다룬다.

#### Scenario: 기다린다

- **WHEN** `orbivisorctl cluster upgrade start --packages skip --wait`를 실행했는데 한 노드에서 멈춘다
- **THEN** stderr에 `node2: restart` 같은 줄이 단계마다 한 번 나오고, `blocked`가 되면 노드 표를 보이고 실패로 끝난다

#### Scenario: 기다리는 동안 읽지 못한다

- **GIVEN** `--wait`로 기다리는 중에 CLI가 붙은 노드가 다시 켜지고 있다
- **WHEN** 업그레이드를 읽는 요청이 실패한다
- **THEN** stderr에 `error: … (retrying)`을 쓰고 끝내지 않으며, 3초마다 한도 없이 다시 읽는다

#### Scenario: 이름을 주지 않는다

- **WHEN** `cluster upgrade status`, `cluster upgrade pause`, `cluster upgrade resume`, `cluster upgrade abort`, `cluster upgrade retry`,
  `cluster upgrade skip`을 이름 없이 실행한다
- **THEN** 가장 최근 업그레이드를 쓰고, 하나도 없으면 `there is no cluster upgrade`로 실패한다

#### Scenario: 점검과 목록

- **WHEN** `cluster upgrade check`와 `cluster upgrade list`를 실행한다
- **THEN** 앞은 기본 선택의 점검·노드 차례·VM 표를, 뒤는 `NAME KIND VERSIONS STATE NODES MOVED STARTED BY`를 새것부터 보인다
- **AND** `cluster upgrade history`도 같은 목록이다. `spec.rollback`이 객체인 기록은 `rollback`으로, 나머지는 `upgrade`로 표시한다
- **AND** 관리자가 시작한 롤백 기록의 판이 0.1.25와 0.1.24이고 `created_by`가 `admin`이면 `0.1.25 -> 0.1.24`와 `admin`이 나온다

### Requirement: 웹은 시작할 수 있는 계획을 본 뒤에만 시작한다

웹은 설정 › 업데이트 화면을 루트 `cluster.admin`이 있는 사용자에게만 열어, 끝나지 않은 업그레이드가 없으면 고를 것과 계획을, 있으면 노드마다의 단계와 그 상태에서 할 수 있는 동작을 보이고,
`can_start`가 참인 계획을 받은 뒤에만 시작 단추를 열어야 한다(SHALL).

#### Scenario: VM의 처리를 바꾼다

- **GIVEN** 계획에 VM `web-1`이 있다
- **WHEN** 처리를 `cold`로 바꾼다
- **THEN** 바꾼 `vm_actions`로 미리 보기를 다시 부르고, 시작하면 같은 선택을 보낸다

#### Scenario: 멈춘 업그레이드

- **GIVEN** 업그레이드가 `blocked`다
- **WHEN** 화면을 연다
- **THEN** 실패한 노드의 단계와 까닭, 다시 시도와 건너뛰기가 보이고 건너뛰기는 확인을 묻는다

#### Scenario: 화면이 모르는 점검

- **WHEN** 서버가 화면이 모르는 `code`의 점검을 보낸다
- **THEN** 서버의 `message`를 그대로 보인다

#### Scenario: 시작할 때 점검이 바뀌었다

- **GIVEN** 시작할 수 있는 계획을 본 뒤 한 노드가 오프라인이 됐다
- **WHEN** 시작을 눌러 409 `upgrade_precheck_failed`를 받는다
- **THEN** 미리 보기를 다시 불러 새 점검을 보인다

#### Scenario: 관리 권한이 없는 사용자

- **WHEN** 루트 `cluster.read`만 있는 사용자가 `/settings/updates`를 연다
- **THEN** 접근할 수 없다고 알리고 계획과 조작 단추를 표시하지 않는다. API의 계획 조회 권한은 유지된다

#### Scenario: 단계가 바뀐다

- **GIVEN** 도는 업그레이드를 보고 있다
- **WHEN** 변경 구독으로 `cluster-upgrade`의 변경이 온다
- **THEN** 목록을 다시 읽어 노드의 단계가 따라 바뀐다

### Requirement: 판이 바뀐 노드는 사본을 남긴 뒤에만 저장소를 연다

orbivisord는 cluster 디렉터리의 `last-version`이 지금 판과 다르면 `cluster.redb`를 열기 전에 `cluster.redb.before-upgrade-<옛판>-<unix초>`로
해당 전환의 사본이 아직 없으면 모드 0600으로 만들어 최근 두 개만 남기고, 만들지 못하면 `--skip-upgrade-copy`로 켜지 않은 한 저장소를 열지 않아야 한다(SHALL).

#### Scenario: 새 판으로 처음 켠다

- **GIVEN** `last-version`이 `1.0.0`이다
- **WHEN** `1.1.0`이 켜진다
- **THEN** `cluster.redb.before-upgrade-1.0.0-<unix초>`가 같은 내용과 모드 0600으로 생긴다
- **AND** 저장소를 연 뒤 `last-version`은 `1.1.0`이고 `cluster.redb`도 0600이다

#### Scenario: 사본이 필요 없다

- **WHEN** 판이 같거나 `last-version`이나 저장소가 없다
- **THEN** 사본을 만들지 않고 연다

#### Scenario: 사본이 셋이 된다

- **GIVEN** 앞선 사본이 둘 있다
- **WHEN** 또 판이 바뀌어 사본을 만든다
- **THEN** 가장 오래된 하나를 지운다

#### Scenario: 쓸 수 없는 디렉터리

- **GIVEN** 판이 바뀌었고 cluster 디렉터리에 새 파일을 만들 수 없다
- **WHEN** orbivisord를 켠다
- **THEN** 오류에 `--skip-upgrade-copy`가 있고 저장소를 열지 않으며 반쯤 쓴 사본을 남기지 않는다

#### Scenario: 사본 없이 연다

- **WHEN** 같은 때 `orbivisord --skip-upgrade-copy`로 켠다
- **THEN** 경고만 남기고 사본 없이 연다

#### Scenario: 판을 바꾼 뒤 저장소를 다시 열기 전에 재시작한다

- **WHEN** 같은 이전 판으로 만든 사본의 파일명에 있는 초가 `last-version`의 마지막 수정 시각을 초로 나타낸 값 이상이다
- **THEN** 사본을 다시 만들지 않는다. 더 이른 사본만 있으면 새로 만든다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 읽기는 클러스터 읽기, 바꾸기는 클러스터 관리 권한이다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/cluster_upgrades.rs::create_and_control` | 시험 |
| 모든 노드가 기능을 알릴 때만 시작하고 나아간다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::tick` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-types/src/node.rs::CLUSTER_UPGRADE` `crates/orbivisor-api/src/ca_rotation.rs::refuse_during_rotation` `crates/orbivisor-api/src/realms.rs::require_role_features` `crates/orbivisord/tests/upgrade.rs::MIXED_CHECKED` `crates/orbivisor-api/src/resources.rs::create_pool` | `crates/orbivisor-api/tests/cluster_upgrades.rs::mixed_versions_refuse_upgrades_and_migration_settings` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade` | 시험 |
| 미리 보기와 시작은 같은 계획을 쓴다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::check_upgrade` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::preview_upgrade` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade` `crates/orbivisor-types/src/upgrade.rs::UpgradeOptions` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::bundle_checks` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::rollback_checks` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::check_os_options` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::os_checks` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::os_work` `crates/orbivisorctl/src/upgrade.rs::body` | `crates/orbivisor-api/tests/cluster_upgrades.rs::precheck_and_plan` `crates/orbivisor-api/tests/cluster_upgrades.rs::create_and_control` `crates/orbivisor-api/tests/update_bundles.rs::older_and_equal_bundles_do_not_start_an_upgrade` `crates/orbivisor-api/tests/update_bundles.rs::each_rollback_check_blocks_and_names_the_record` `crates/orbivisor-api/tests/os_patches.rs::options_that_do_not_fit_are_refused` `crates/orbivisorctl/src/upgrade.rs::os_patching_sends_the_scope_and_the_start_time` | 시험 |
| 투표 노드가 셋보다 적으면 알고 받아들여야 시작한다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` | `crates/orbivisor-api/tests/cluster_upgrades.rs::precheck_and_plan` | 시험 |
| 업데이트를 확인하지 않는 노드는 apt로 올리지 않는다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` | `crates/orbivisor-api/tests/cluster_upgrades.rs::precheck_and_plan` | 시험 |
| 꺼진 노드나 끝나지 않은 일이 있으면 시작하지 않는다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` | — | 코드 |
| 비운 VM이 갈 곳과 HA 예약이 있어야 시작한다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/simulate_api.rs::simulate_upgrade_drain` `crates/orbivisor-api/src/simulate_api.rs::drain` | `crates/orbivisor-api/src/simulate_api.rs::a_protected_vm_is_handed_to_its_second_copy` | 시험 |
| 시작을 막지 않는 사정은 주의로 알린다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/state_backup.rs::no_recent_backup` `crates/orbivisor-types/src/upgrade.rs::skips_versions` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::candidate` `crates/orbivisor-types/src/upgrade.rs::major_minor` `crates/orbivisor-types/src/version.rs::compare` | — | 코드 |
| 위트니스가 처음이고 리더가 마지막이다 | `crates/orbivisor-types/src/upgrade.rs::order_nodes` `crates/orbivisor-types/src/upgrade.rs::pick_next` | `crates/orbivisor-types/src/upgrade.rs::order_and_versions` `crates/orbivisor-types/src/upgrade.rs::nodes_go_one_by_one_through_every_step_with_the_leader_last` `crates/orbivisord/tests/rolling.rs::rolling_upgrade_with_a_failing_step_and_a_leader_change` | 시험 |
| 위트니스와 `skip`을 고른 VM의 노드는 건드리지 않는다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-types/src/upgrade.rs::ClusterUpgradeStatus` | `crates/orbivisor-types/src/upgrade.rs::stay_vms_are_not_drained_and_skipped_nodes_are_not_touched` | 시험 |
| VM마다 고를 수 있는 처리와 기본이 정해져 있다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::classify` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/scheduler.rs::cold_only` `crates/orbivisor-api/src/scheduler.rs::gpu_policy` | `crates/orbivisor-api/src/scheduler.rs::containers_are_moved_by_a_restart` | 시험 |
| 옮길 수 없거나 갈 곳이 없는 VM은 까닭의 갈래를 알린다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::classify` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/vms.rs::local_cdrom_iso` | `crates/orbivisor-api/tests/migrate.rs::an_upgrade_plan_codes_why_a_vm_has_nowhere_to_go` `crates/orbivisor-api/tests/migrate.rs::cdroms_with_local_isos_do_not_migrate` | 시험 |
| 계획은 노드마다 예상 시간을 알린다 | `crates/orbivisor-types/src/upgrade.rs::node_eta_secs` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-types/src/admission.rs::makespan_secs` `crates/orbivisor-api/src/admission.rs::link_mbps` | `crates/orbivisor-types/src/upgrade.rs::order_and_versions` `crates/orbivisor-api/tests/cluster_upgrades.rs::precheck_and_plan` | 시험 |
| 끝나지 않은 업그레이드는 하나뿐이다 | `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade` `crates/orbivisor-types/src/upgrade.rs::is_active` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/update_bundles.rs::delete_bundle` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::start` | `crates/orbivisor-cluster/src/exclusive.rs::only_one_unfinished_cluster_upgrade` `crates/orbivisor-api/tests/cluster_upgrades.rs::create_and_control` `crates/orbivisor-api/tests/os_patches.rs::a_scheduled_upgrade_checks_again_and_starts` | 시험 |
| 한 노드가 모든 단계를 마친 뒤 다음 노드로 간다 | `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-types/src/upgrade.rs::UpgradeStep` `crates/orbivisor-types/src/upgrade.rs::ClusterUpgradeStatus` `crates/orbivisor-api/src/tasks/drain.rs::upgrade_vm_actions` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::act` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::package_op` | `crates/orbivisor-types/src/upgrade.rs::nodes_go_one_by_one_through_every_step_with_the_leader_last` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::the_os_step_makes_a_patch_task_with_its_scope` `crates/orbivisor-types/src/upgrade.rs::os_patching_reboots_only_the_nodes_that_need_it` `crates/orbivisor-types/src/upgrade.rs::a_node_that_boots_the_old_kernel_stops_the_patching` | 시험 |
| 비우기는 `stay`인 VM을 남기고 옮긴 VM을 적는다 | `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-types/src/upgrade.rs::record` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::act` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::open_task` `crates/orbivisor-api/src/tasks/ft_protect.rs::cannot_pair` `crates/orbivisor-api/src/tasks/drain.rs::drain` | `crates/orbivisor-types/src/upgrade.rs::stay_vms_are_not_drained_and_skipped_nodes_are_not_touched` `crates/orbivisor-types/src/upgrade.rs::nodes_go_one_by_one_through_every_step_with_the_leader_last` | 시험 |
| 재부팅할지는 고른 값과 커널 꾸러미로 정한다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::kernel_update` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-types/src/upgrade.rs::RestartMode` | — `crates/orbivisor-types/src/upgrade.rs::choosing_not_to_reboot_leaves_a_warning` | 코드 |
| 다시 켜기는 성공을 먼저 적고 데몬 밖에서 한다 | `crates/orbivisor-api/src/tasks/restart.rs::restart` `crates/orbivisor-api/src/tasks/restart.rs::RestartMethod` `crates/orbivisor-types/src/task.rs::NodeRestart` `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-api/src/tasks.rs::fail` | — | 코드 |
| 새 시작 시각을 보아야 다시 켜진 것이다 | `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-types/src/upgrade.rs::RESTART_TIMEOUT_MS` `crates/orbivisor-types/src/upgrade.rs::REBOOT_TIMEOUT_MS` `crates/orbivisord/src/bootstrap.rs::process_started_at` | `crates/orbivisor-types/src/upgrade.rs::restart_waits_for_a_new_start_and_times_out` | 시험 |
| 건강이 5초 이어져야 유지보수를 푼다 | `crates/orbivisor-types/src/upgrade.rs::health_problems` `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-types/src/upgrade.rs::HEALTHY_FOR_MS` `crates/orbivisor-types/src/upgrade.rs::HEALTH_TIMEOUT_MS` | `crates/orbivisor-types/src/upgrade.rs::health_needs_quorum_and_the_same_features_for_a_while` `crates/orbivisord/tests/rolling.rs::rolling_upgrade_with_a_failing_step_and_a_leader_change` `crates/orbivisor-types/src/upgrade.rs::a_bundle_upgrade_is_healthy_only_on_the_bundles_version` `crates/orbivisor-types/src/upgrade.rs::rolling_back_may_lose_only_the_newer_features` | 시험 |
| 실패한 단계에서 멈추고 다시 시도나 건너뛰기를 기다린다 | `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-types/src/upgrade.rs::fail` `crates/orbivisor-types/src/upgrade.rs::record` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::decide` | `crates/orbivisor-types/src/upgrade.rs::a_failed_step_blocks_and_retry_or_skip_go_on` `crates/orbivisor-api/tests/cluster_upgrades.rs::create_and_control` `crates/orbivisord/tests/rolling.rs::rolling_upgrade_with_a_failing_step_and_a_leader_change` | 시험 |
| 일시정지는 다음 일을 시작하지 않는다 | `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::pause_upgrade` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::resume_upgrade` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::save` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::abort_upgrade` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::mark` `crates/orbivisor-api/src/ca_rotation.rs::refuse_during_rotation` | `crates/orbivisor-types/src/upgrade.rs::pause_stops_before_the_next_step_and_resume_continues` `crates/orbivisor-api/tests/cluster_upgrades.rs::create_and_control` | 시험 |
| 중단은 지금 노드를 유지보수에서 풀고 끝낸다 | `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::abort_upgrade` | `crates/orbivisor-types/src/upgrade.rs::abort_releases_the_current_node_and_skips_the_rest` | 시험 |
| 되돌리기는 옮긴 VM을 원래 노드로 옮기고 실패해도 멈추지 않는다 | `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-types/src/upgrade.rs::record` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::act` | `crates/orbivisor-types/src/upgrade.rs::move_back_returns_the_moved_vms` | 시험 |
| 리더가 Raft의 기록에서 이어 간다 | `crates/orbivisor-api/src/cluster_upgrades/manager.rs::tick` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::step` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::save` `crates/orbivisor-api/src/restore_hold.rs::active` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::open_task` `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::start` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::new_stops` | `crates/orbivisor-types/src/upgrade.rs::a_new_leader_resumes_from_the_record` `crates/orbivisord/tests/rolling.rs::rolling_upgrade_with_a_failing_step_and_a_leader_change` `crates/orbivisor-api/tests/os_patches.rs::a_scheduled_upgrade_checks_again_and_starts` `crates/orbivisor-types/src/upgrade.rs::a_missed_schedule_never_starts_late` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::a_scheduled_start_knows_which_stops_are_new` | 시험 |
| 끝나면 한 줄 요약을 남긴다 | `crates/orbivisor-types/src/upgrade.rs::summary` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::step` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::candidate` | `crates/orbivisor-types/src/upgrade.rs::nodes_go_one_by_one_through_every_step_with_the_leader_last` `crates/orbivisor-types/src/upgrade.rs::abort_releases_the_current_node_and_skips_the_rest` `crates/orbivisor-types/src/upgrade.rs::the_summary_says_rollback` | 시험 |
| 끝난 업그레이드는 지울 수만 있다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::mark` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::delete_upgrade` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::prune` `crates/orbivisor-types/src/upgrade.rs::KEEP_FINISHED` | `crates/orbivisor-api/tests/cluster_upgrades.rs::create_and_control` | 시험 |
| CLI는 이름을 풀고 끝나거나 멈출 때까지 따라간다 | `crates/orbivisorctl/src/upgrade.rs::upgrade` `crates/orbivisorctl/src/upgrade.rs::follow` `crates/orbivisorctl/src/upgrade.rs::resolve` `crates/orbivisorctl/src/upgrade.rs::body` `crates/orbivisorctl/src/upgrade.rs::show_plan` | `crates/orbivisorctl/src/upgrade.rs::history_tells_rollbacks_apart` | 시험 |
| 웹은 시작할 수 있는 계획을 본 뒤에만 시작한다 | `web/src/settings/ClusterUpgradeSection.tsx::ClusterUpgradeSection` `web/src/settings/ClusterUpgradeSection.tsx::Planner` `web/src/settings/ClusterUpgradeSection.tsx::Progress` `web/src/settings/ClusterUpgradeSection.tsx::checkText` `web/src/api/live.ts::REFRESH_ON` `web/src/layout/nav.ts::GROUPS` `web/src/layout/nav.ts::pageVisible` `web/src/layout/AppLayout.tsx::AppLayout` | `web/src/layout/nav.test.ts` `web/src/settings/ClusterUpgradeSection.test.tsx` | 시험 |
| 판이 바뀐 노드는 사본을 남긴 뒤에만 저장소를 연다 | `crates/orbivisord/src/upgrade_copy.rs::before_open` `crates/orbivisord/src/upgrade_copy.rs::mark_opened` `crates/orbivisord/src/upgrade_copy.rs::prune` `crates/orbivisord/src/main.rs::skip_upgrade_copy` `crates/orbivisord/src/upgrade_copy.rs::copied_since` | `crates/orbivisord/src/upgrade_copy.rs::copies_when_version_changes` `crates/orbivisord/src/upgrade_copy.rs::keeps_two_newest` `crates/orbivisord/src/upgrade_copy.rs::refuses_when_copy_fails` `crates/orbivisord/src/upgrade_copy.rs::skip_flag_skips` `crates/orbivisord/src/upgrade_copy.rs::no_copy_when_same_or_first_start` `crates/orbivisord/src/upgrade_copy.rs::mark_opened_writes_version_private` `crates/orbivisord/src/upgrade_copy.rs::restarts_keep_the_copy_taken_before_the_upgrade` | 시험 |

## 확인 메모

- **439f0bb0 대조** — OS 설치 단계와 예약 시작의 재검사·30분 기한을 대조했다. 로컬 모의 실행기와 상태 전이 시험 범위다. 실제 운영체제 설치와 재부팅은 미확인이다.

- **419a61f6 대조** — 혼용 시험은 이전 노드가 `ceph-fs`를 모르고 아직 마지막 노드를 올리기 전일 때 거절을 단언한다. 실제 Ceph 클러스터의 MDS를 재시작하는 시험은 아니다.

- **369fe894 대조** — 혼용 시험의 추가 단언은 SAML 생성 CLI의 `(cluster_upgrading)`에 한정된다. 새 기능이 아닌 조합에서는 이 단언을 건너뛴다. 어느 검사에서 거절했는지는 이 단언으로 구분할 수 없다. HTTP 상태는 `crates/orbivisor-api/src/cluster.rs::upgrading`과 `crates/orbivisor-api/src/cluster.rs::lacking_feature`에서 확인했다. SCIM 토큰·영역 만료 경보의 별도 조건은 `scim-tokens`·`alert-rules`에서 다룬다.

- **이번 증분** — `upgrade-rollback`은 계획 179에서 추가된 버전 롤백을 다룬다. 기존 `move_back`은 VM 배치만 복귀시킨다. 세 CLI 옵션을 함께 보내는 예는 코드 기준이다. 계획 177의 보조 인계와 재보호 대기는 `node-maintenance`에서 다룬다.

- **계보**:
  - 계획 201에서 설정 화면을 관리자 전용으로 바꿨다. 계획 API를 읽을 수 있어도 설정 › 업데이트로 직접 들어갈 수 없는 경우가 있다.
  - 설계 `docs/superpowers/specs/2026-12-17-operator-experience-design.md` §4와 계획 118이 사전 점검·계획·조율·CLI·웹과 Task `node-restart`, 기능
    `cluster-upgrade`를 만들었다. 같은 기능이 이동 입장 제어의 설정도 막는다(`migration-admission`).
  - 설계 `docs/superpowers/specs/2026-12-22-plan143-state-backup-patching-design.md` 143-1이 저장소 사본과 `state_backup` 주의를, 143-3이 복구 보류 중
    멈춤을 더했다.
- **실기 확인**: `docs/reliability.md` "클러스터 업그레이드 조율"의 결과는 가짜 하이퍼바이저와 흉내 낸 꾸러미 단계, 프로세스를 끝내는 다시 켜기로 돌린
  것이다. 계획 118-6은 실험실 2노드의 `skip` 업그레이드를 넣었지만 "결과"에는 돌렸다는 말도 못 했다는 말도 없다. 실제 장비에서 확인하지 못했다고
  밝힌 문서가 없어 `(실기 미확인)`을 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` 클러스터 업그레이드 "노드마다" — 건강 확인은 "연달아 두 번"이다(계획 118도 같다) — 코드는 횟수가 아니라 5초 동안 이어지는지를
    본다. 앵커 `crates/orbivisor-types/src/upgrade.rs::HEALTHY_FOR_MS`.
  - 같은 곳 — "중단은 하던 단계를 끝내고 지금 노드의 유지보수를 푼다" — 비우는 중이면 비우기가 끝나기를 기다리지 않고 유지보수를 풀고, 꾸러미를
    시작했으면 그 단계만이 아니라 건강 확인까지 간다. 앵커 `crates/orbivisor-types/src/upgrade.rs::next`.
  - 같은 절 "사전 점검" — `busy`는 마이그레이션·비우기·노드 업그레이드다 — `node-restart`·`vm-move-cold`·`san-prepare`도 막는다. 주의 목록에 `state_backup`이 없다
    (`docs/guide/patching.md`에는 있다). 앵커 `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan`.
  - 같은 절 "고를 것"과 "한계" — 처리를 고르지 않은 VM과 도중에 생긴 VM의 기본은 `live`다 — 라이브로 옮길 수 없는 VM은 `stay`(정책 `restart`인 GPU·기밀 VM은 `cold`)다. 앵커
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs::classify`.
  - `docs/guide/patching.md` 롤링 업그레이드 순서와 `docs/guide/cluster.md` 클러스터 업그레이드 첫 단락 — 위트니스를 처음에 올린다 — 위트니스는
    건너뛰고 운영자가 직접 올린다(cluster.md의 "한계"는 맞다). 앵커 `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan`.
  - 계획 118-3 — 다른 업그레이드가 끝나지 않았으면 만들기는 409 `upgrade_running`이다 — 사전 점검에서 걸려 409 `upgrade_precheck_failed`이고,
    `upgrade_running`은 두 요청이 거의 함께 왔을 때만 나온다. 앵커 `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade`.
  - `docs/guide/cluster.md` 클러스터 업그레이드의 웹 설명 — 처리를 고르는 칸은 라이브로 못 옮기는 VM에 있다 — 고를 처리가 둘 이상인 VM, 곧 모든
    VM에 보인다. 앵커 `web/src/settings/ClusterUpgradeSection.tsx::PlanView`.
  - `docs/guide/patching.md` "업그레이드 전에"와 계획 143 설계 143-1 — `last-version`은 데이터 디렉터리에 있다 — 그 아래 `cluster` 디렉터리에 있고 사본도
    거기 생긴다(계획 143 본문은 맞다). 앵커 `crates/orbivisord/src/member.rs::cluster_dir_of`.
  - 설계 2026-12-17 §4 "실행" — 건강 확인에 `healthz`가 있다 — 온라인, 리더, 판, 기능만 본다. 앵커
    `crates/orbivisor-types/src/upgrade.rs::health_problems`.
  - 같은 설계 §4 "확인" — 로컬 디스크 VM은 옮길 수 없는 목록에 든다 — 디스크를 복사해 라이브로 옮긴다(계획 118의 결정이 바꿨다). 앵커
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs::classify`.
  - 웹의 확인 문구(`web/src/settings/i18n/ko.json`과 `en.json`의 `settingsUi.upgrade.confirm`) — 중단은 하던 단계를 끝내고, 건너뛴 노드는 옛 판으로
    남는다 — 비우기는 끝내지 않고, 다시 켠 뒤 멈춘 노드는 이미 새 판일 수 있다. 앵커 `crates/orbivisor-types/src/upgrade.rs::next`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - FT용 QEMU 빌드 차이부터 비우기 실패까지는 `docs/guide/ft.md`와 코드로 대조했다. 짝 검사 단위 시험은 실제 업그레이드를 하지 않는다.
  - 진행 중인 `san-prepare`를 보고 시작을 막는 경우는 코드로 확인했다.
  - 파일 방식의 75초 예상, 기본 재시작, 일부 노드 건너뛰기, 설치 Task 선택, CA 교체 중 재개 거절과 기능 검사 순서는 코드에서 확인했다.
  - 모든 노드가 기능을 알릴 때만 시작하고 나아간다: "도는 중에 옛 판의 노드가 나타난다".
    `rolling_upgrade_from_the_previous_build`의 단언은 앞 판이 `cluster-upgrade`를 모를 때만 돈다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`).
    시작의 409는 API 시험이 따로 본다.
  - 미리 보기와 시작은 같은 계획을 쓴다: "고르지 않은 칸과 모르는 칸"의 기본값(4xx는 시험이 있다), `details.checks`에 막는 점검만 있는 것.
  - 업데이트를 확인하지 않는 노드는 apt로 올리지 않는다: "꾸러미 단계를 건너뛴다"(시험은 `can_start`만 본다).
  - 위트니스와 `skip`을 고른 VM의 노드는 건드리지 않는다: 계획이 두 까닭으로 `skip`을 채우는 것.
  - 옮길 수 없거나 갈 곳이 없는 VM은 까닭의 갈래를 알린다: `hvf`·`gpu`·`confidential`.
  - 계획은 노드마다 예상 시간을 알린다: "콜드 마이그레이션", 재부팅과 `skip`의 값.
  - 끝나지 않은 업그레이드는 하나뿐이다: "거의 함께 시작한다"의 409 `upgrade_running`(겹침 키만 시험이 있다), "도는 중에 또 시작한다"의 코드 이름.
  - 한 노드가 모든 단계를 마친 뒤 다음 노드로 간다: "꾸러미 단계의 두 값"의 `skip`, "노드가 꺼져 있다", "시작한 뒤 더해진 노드와
    VM".
  - 비우기는 `stay`인 VM을 남기고 옮긴 VM을 적는다: "이미 도는 비우기".
  - 새 시작 시각을 보아야 다시 켜진 것이다: 데몬의 10분 한도(시험은 재부팅의 30분만 본다).
  - 건강이 5초 이어져야 유지보수를 푼다: "기능이 줄었다"의 5분과 `blocked`(까닭 글만 시험이 있다), "건강한 뒤 꺼졌다".
  - 실패한 단계에서 멈추고 다시 시도나 건너뛰기를 기다린다: "건너뛸 노드가 꺼져 있다", "다시 켠 뒤 멈춘 노드를 건너뛴다", "유지보수
    풀기가 실패한다".
  - 일시정지는 다음 일을 시작하지 않는다: "이미 멈춘 업그레이드", "중단하는 중이다", "기록이 계속 바뀐다".
  - 중단은 지금 노드를 유지보수에서 풀고 끝낸다: "비우는 중에 중단한다", "꾸러미를 올리는 중에 중단한다", "멈춘 업그레이드를 중단한다",
    "되돌리기를 고른 업그레이드를 중단한다".
  - 되돌리기는 옮긴 VM을 원래 노드로 옮기고 실패해도 멈추지 않는다: "되돌리지 못한 VM".
  - 리더가 Raft의 기록에서 이어 간다: "다시 켜기를 낸 직후 리더가 바뀐다", "복구 보류", 2초 간격.
  - 끝나면 한 줄 요약을 남긴다: 감사 로그 `cluster-upgrade.finish`, 요약의 정확한 글(시험은 일부 글만 본다), 새 판을 모를 때의 글.
  - 끝난 업그레이드는 지울 수만 있다: "끝난 뒤 중단한다", 끝난 것의 204, "스물한 번째". "도는 업그레이드를 지운다"의 시험은 409만 본다.
  - 주의 점검의 `state_backup`은 `crates/orbivisor-api/tests/state_backup.rs`에서, 판 비교는 함수 시험에서 일부 확인한다.
  - 웹 시험은 계획 보기·처리 바꾸기·멈춘 화면·점검 문구와 역할별 주소 판정을 본다. 공통 권한 안내, 시작할 때 점검이 바뀐 경우와 변경 구독에 따른 재조회는 코드로 대조했다.
  - “보조로 인계할 수 있는 VM의 예상 시간”의 5초 적용과 되돌리기 합산은 코드로 확인했다.
  - “롤백을 마쳤다”의 요약 첫 부분은 시험이 있고, 전체 문구·분 올림과 감사 기록은 코드로 확인했다.
- **다루지 않는 것**:
  - 이동의 입장 순서, 함께 옮기는 수, 몫과 이동 한 건의 예상 시간, `PATCH /settings`의 `migration`을 이 기능으로 막는 것 — `migration-admission`
  - 유지보수와 비우기 Task가 VM을 고르고 `stay`·`cold`를 따르는 방법, 비우기의 실패 글 — `node-maintenance`, 꺼서 옮기기 — `cold-move`, 라이브 이동의 검사 —
    `live-migration`, 비우기 시뮬레이션 — `ha-simulation`, HA 용량 예약의 셈 — `ha-recovery`
  - 꾸러미 Task `node-upgrade`와 업데이트 확인·채널 — `node-updates`, 라이선스 — `license`
  - 상태 백업 — `state-backup`, 복구 보류 — `cluster-restore`, 기능 협상과 데이터 형식 번호 — `version-compat`, 투표 노드와 위트니스 — `raft-voters`, 온라인 판정 — `node-liveness`
  - 위트니스가 아닌 노드를 재우고 깨우는 것 — `node-standby`, Task의 줄과 재시작 뒤 처리 — `tasks`, 설정 화면의 틀 — `settings-ui`
  - 전원 관리가 노드를 재우고 깨우는 판단 — `dpm`, 변경 구독과 그 필터 — `watch-stream`
  - 모든 노드가 새 판이 된 뒤 리더가 종류 폴더를 공간으로 바꾸고 합치는 것 — `folder-spaces`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-864`(`host-trust`): 노드의 신뢰 판정을 보지 않고 유지보수를 끝내고 다음 노드로 넘어간다.
  - 결함 의심: 꾸러미를 `apt`로 올리면 다시 켜기 `auto`가 커널을 올린 노드도 재부팅하지 않는 것으로 보인다. 지금 동작 — 재부팅할지를 다시 켜기 단계에서 노드의 업데이트 목록에 커널 꾸러미가 남아 있는지로 정하는데, `node-upgrade`
    Task는 끝나기 전에 업데이트를 다시 확인해 그 목록을 새로 쓴다. 커널이 올라갔으면 목록에서 빠져 orbivisord만 다시 켠다. 다시 확인이 실패해도 목록이 비어 같다. 거꾸로 `skip`이면 설치하지 않은 커널이 목록에 남아 있어 재부팅한다. 의심하는
    까닭 — 계획의 `reboot`은 올리기 전 목록으로 셈해 재부팅이라 하고, 설계 §4와 안내서 둘도 커널 꾸러미가 있으면 재부팅이라고 한다. 앵커 — `crates/orbivisor-types/src/upgrade.rs::next`,
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs::kernel_update`, `crates/orbivisor-api/src/updates.rs::upgrade`.
  - 결함 의심: 계획이 요청자가 볼 수 없는 VM을 가리지 않는다(대장 `Q-485`와 뿌리가 같다). 지금 동작 — `GET /cluster-upgrades/check`와 `POST /cluster-upgrades/preview`는 요청한 주체를 받지 않고,
    루트의 `cluster.read`만 있으면 켜진 모든 VM의 id·이름·메모리·갈 곳을 답한다. 점검의 `vms`와 업그레이드 기록의 건너뛴 까닭·`error`(비우기 실패)·`warnings`에도 VM 이름이 있다. 의심하는 까닭 — 같은 권한의
    `GET /placement`와 `POST /simulate`는 그런 VM을 수로만 알린다. 의도로 적은 문서는 찾지 못했다. 루트의 `cluster.read`가 있으면서 일부 VM을 읽지 못하는 주체에게만 차이가 난다. 앵커 —
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs::check_upgrade`, `crates/orbivisor-api/src/cluster_upgrades/mod.rs::preview_upgrade`,
    `crates/orbivisor-types/src/upgrade.rs::PlanVm`, `crates/orbivisor-api/src/simulate_api.rs::hidden_vms`.
  - 결함 의심: 중단하는 중에 단계가 실패하면 중단이 잊힌다. 지금 동작 — `aborting`에서 꾸러미·다시 켜기·건강 확인이 실패하면 `blocked`가 되고, 그 뒤 다시 시도나
    건너뛰기를 부르면 `running`으로 돌아가 남은 노드를 계속 올린다. 다시 중단해야 끝난다. 의심하는 까닭 — 중단을 받았다는 표시가 남지 않고, 안내서는 중단이 지금
    노드에서 끝난다고 한다. 앵커 — `crates/orbivisor-types/src/upgrade.rs::fail`, `crates/orbivisor-types/src/upgrade.rs::next`.
  - 결함 의심: 비우기가 한 번 실패하면 그때까지 옮긴 VM을 잊는다. 지금 동작 — 옮긴 VM은 비우기가 성공할 때만 적고, 다시 시도하면 옮길 VM을 그때 남은 것으로
    새로 적는다. 앞에서 옮긴 VM은 되돌리지 않고 요약의 수에도 빠진다. 실패한 뒤 건너뛰거나 중단해도, 비우는 중에 중단해도 옮긴 VM을 적지 않는다. 의심하는 까닭 — 안내서는 되돌리기가 그 노드에서 옮겼던 VM을 되돌린다고 한다. 앵커 —
    `crates/orbivisor-types/src/upgrade.rs::next`, `crates/orbivisor-types/src/upgrade.rs::record`.
  - 결함 의심: 계획이 `cold`로 옮길 자리를 확인하지 않고 못 찾아도 알리지 않는다. 지금 동작 — `evacuation`은 `live`인 VM만 세어, 같은 VM을 `cold`로
    바꾸면 점검이 사라지고 시작할 수 있다. 시뮬레이션은 `cold`인 VM도 라이브 조건으로 자리를 찾는데 실제 비우기는 켤 때의 조건으로 찾는다. GPU·기밀 VM은
    시뮬레이션이 늘 거절해 `cold`여도 `to`와 `eta_secs`가 비고 노드의 시간에도 들지 않는다. 의심하는 까닭 — 꺼서 옮기기도 받을 노드가 있어야 하고, 점검의
    글은 자리가 없을 때 `cold`를 고르라고 한다. 자리가 없으면 비우기가 실패해 멈춘다. 앵커 — `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan`,
    `crates/orbivisor-api/src/tasks/drain.rs::target`, `crates/orbivisor-api/src/tasks/drain.rs::move_gpu_vm`.
  - 결함 의심: 되돌리기를 고르지 않으면 앞 노드에서 옮겨 온 VM이 뒤 노드의 계획에서 빠진다. 지금 동작 — 시뮬레이션은 옮겨 온 VM도 함께 비우지만 결과는
    처음부터 그 노드에 있던 VM에만 대조한다. 옮겨 온 VM이 갈 곳이 없어도 `evacuation`이 없고, 다시 옮기는 시간이 `eta_secs`에 들지 않는다. 의심하는 까닭 —
    실제 비우기는 그 VM도 옮겨야 하고, 설계 §4는 각 노드의 VM이 나머지 노드에 들어가는지를 본다고 한다. 앵커 —
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan`, `crates/orbivisor-api/src/simulate_api.rs::simulate_upgrade_drain`.
  - 결함 의심: 중단의 요약이 건너뛴 노드를 적게 센다. 지금 동작 — 기다리던 노드를 `skipped`로 바꾸기 전의 상태로 요약을 만들어, 노드 셋 가운데 첫 노드에서
    중단하면 노드 줄은 셋 다 `skipped`인데 요약과 감사 로그는 `0 node(s) upgraded, 1 skipped`다. 의심하는 까닭 — 같은 답의 노드 줄과 수가 어긋난다. 앵커 —
    `crates/orbivisor-types/src/upgrade.rs::next`, `crates/orbivisor-types/src/upgrade.rs::summary`.
  - 결함 의심: 전원 관리가 업그레이드 도중 다른 노드를 재울 수 있다(고칠 자리는 `dpm`). 지금 동작 — 끄기를 멈추는 `upgrading`은 끝나지 않은 `node-upgrade`
    Task만 본다. 비우기·다시 켜기·건강 확인 동안과 `packages`가 `skip`인 업그레이드 내내는 멈추지 않는다. 의심하는 까닭 — 재운 노드의 차례가 오면
    `the node is offline`으로 업그레이드가 멈추고, 안내서는 업그레이드 전에 대기 노드를 모두 깨우라고 한다. 다른 안전 규칙이 얼마나 막는지는 재지 않았다.
    앵커 — `crates/orbivisor-api/src/node_power.rs::collect`, `crates/orbivisor-types/src/dpm.rs::plan`.
  - 결함 의심: 노드마다 알린 새 판이 다르면 `to_version`이 틀릴 수 있다. 지금 동작 — 글자 순으로 가장 큰 것을 골라 `0.9.3`이 `0.10.0`을 이긴다.
    `from_version`은 주·부 번호로 견주지만 그 아래는 글자 순이라 `0.1.10`이 `0.1.9`보다 낮다. 의심하는 까닭 — 두 칸이 견주는 방법이 다르고, 틀린 값이
    `version_skip`과 요약에 번진다. 앵커 — `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan`.
  - 의문: 섞인 판에서 점검과 미리 보기는 기능을 보지 않아 `can_start`가 참일 수 있는데, 그때 시작은 409 `cluster_upgrading`이다. 점검이 이 사정을 알려야 하는지
    적은 문서는 찾지 못했다. 앵커 — `crates/orbivisor-api/src/cluster_upgrades/mod.rs::check_upgrade`,
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade`.
  - 의문: 요약의 뒤 판은 노드가 다시 켜진 뒤 알린 판이 아니라 만들 때 정한 `to_version`이다. 판이 그대로여도 `succeeded`이고 요약은 `<옛판> -> <새판>`이라고
    적는다. 앵커 — `crates/orbivisor-types/src/upgrade.rs::summary`, `crates/orbivisor-types/src/upgrade.rs::health_problems`.
  - 의문: 꾸러미 단계는 `POST /nodes/{key}/upgrade`가 하는 라이선스 확인(409 `license_required`) 없이 `node-upgrade` Task를 만든다. 라이선스가 막히면 APT 인증 키를 내주지 않는 것까지 봤고, 그때
    apt가 어떻게 실패하는지는 따라가지 않았다. 앵커 — `crates/orbivisor-api/src/cluster_upgrades/manager.rs::act`, `crates/orbivisor-api/src/updates.rs::check_license`.
  - 이미 대장에 있는 것: `Q-125`(Ceph에 묻지 않고 다음 노드로 간다. `busy`도 Ceph의 차례 재시작을 세지 않는다), `Q-359`(손으로 한 비우기도 업그레이드의 처리를 따른다), `Q-361`(GPU·기밀 VM에 고른 `cold`가
    먹지 않는다. `gpu_policy`가 `stop`이면 옮기지 않고 꺼진 채 비우기가 성공한다), `Q-420`(계획의 비우기 차례가 비우기 Task와 다르다), `Q-484`(대기 노드를 오프라인으로만 본다),
    `Q-1754`(클러스터 업그레이드가 끝나기 전에 별도 노드를 올리는 요청은 이제 `node-updates`에서 막는다).
