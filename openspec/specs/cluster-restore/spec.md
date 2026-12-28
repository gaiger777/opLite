# cluster-restore

> 기준 main `834cb920` (2026-12-28) · 도메인 cluster · 계보 계획 143, 171, 172, 175, 176, 177 · 안내서 `docs/guide/patching.md#상태-백업에서-클러스터-되살리기`

## Purpose

투표 멤버를 모두 잃은 관리자는 클러스터 상태 백업 파일과 복구 키, CA가 잠겼을 때는 CA 복구 코드까지 사용해 노드 하나에서 클러스터를 되살린다(`orbivisord restore-state`). 되살린
클러스터는 옛 상태를 믿고 VM을 두 노드에서 켜지 않게, 관리자가 확인할 때까지 스스로 움직이지 않는 복구 보류로 시작한다. 백업 파일을 만들고
보관하는 것은 `state-backup`이 다룬다.

## Requirements

### Requirement: 되살리기는 복구 키로 풀고 확인한 뒤에만 쓴다

노드의 `orbivisord restore-state`는 파일이나 표준 입력으로만 받은 복구 키로 백업을 풀어 머리와 내용의 SHA-256, 저장소 스키마 판, 클러스터 id가 맞을 때만 새 저장소를
만들어야 한다(SHALL).

#### Scenario: 틀린 키이거나 바뀐 파일

- **WHEN** 다른 복구 키를 주거나, 머리의 한 글자를 바꾼 파일을 준다
- **THEN** 풀지 못한다고 거절하고 아무것도 쓰지 않는다

#### Scenario: 스키마 판이 다르다

- **GIVEN** 백업의 스키마 판이 이 orbivisord의 것과 다르다
- **WHEN** 되살린다
- **THEN** 백업을 쓴 orbivisord 판을 깔고 되살린 뒤 업그레이드하라고 거절한다

#### Scenario: 복구 키를 인자로 준다

- **WHEN** 명령 줄에 `--recovery-key`로 키를 적는다
- **THEN** 모르는 인자라 거절한다(`--recovery-key-file`이나 표준 입력 한 줄로만 받는다)

#### Scenario: 상태 백업이 아니거나 잘린 파일

- **WHEN** 상태 백업이 아닌 파일, 잘린 파일, 머리가 64 KiB를 넘는 파일, 머리의 형식 판이 1이나 2가 아닌 파일을 준다
- **THEN** 모두 거절하고 아무것도 쓰지 않는다

#### Scenario: 키를 받기 전에 머리를 보인다

- **WHEN** 맞는 상태 백업 파일로 실행한다
- **THEN** 복구 키를 읽기 전에 백업의 클러스터 이름과 id, 만든 때, 백업을 쓴 orbivisord 판을 찍는다

### Requirement: 되살리기는 S3 버킷에서 바로 읽을 수 있다

노드의 `orbivisord restore-state`는 `--s3`와 버킷·자격을 받으면 버킷의 `state/` 아래 `.osb` 파일을 `--list`로 보이고 `--file`에 적은 키의 파일을 바로 읽어 되살려야 한다(SHALL).

#### Scenario: 버킷 접두사와 경로 방식

- **GIVEN** 백업 저장소가 접두사 `site-a`를 쓰는 경로 방식 S3다
- **WHEN** `--s3 <끝점> --bucket bk --prefix site-a --path-style`과 `--list`, 이어서 `--file state/<클러스터 id>/20261222T023000Z.osb`로 실행한다
- **THEN** 앞은 키와 크기를 찍고, 뒤는 되살리며 보류의 `file`은 그 키다

#### Scenario: 평문 끝점과 자격

- **WHEN** 끝점이 `http://`인데 `--insecure-http`를 주지 않거나, `--s3-credentials` 파일도 `AWS_ACCESS_KEY_ID`·`AWS_SECRET_ACCESS_KEY` 환경 변수도 없다
- **THEN** 거절한다

#### Scenario: 사설 CA와 S3 인자

- **WHEN** 사설 CA로 낸 인증서를 쓰는 끝점에 `--s3-ca-file <PEM 파일>`을 주거나, `--s3` 없이 `--list`나 `--bucket`을 준다
- **THEN** 앞은 그 CA로 끝점을 확인해 읽고, 뒤는 인자 오류로 거절한다

### Requirement: 되살리기는 도는 데몬이나 이미 있는 클러스터 상태를 덮지 않는다

노드의 `orbivisord restore-state`는 orbivisord가 데이터 디렉터리나 저장소를 쓰고 있으면 멈추라고 거절하고, 클러스터 상태가 이미 있으면 `--force`가 있을 때만 옛 저장소를
옆 사본으로 남기고 바꿔야 한다(SHALL).

#### Scenario: 데몬이 떠 있다

- **GIVEN** orbivisord가 `cluster.redb`를 연 채다
- **WHEN** `--force`를 붙여 실행한다
- **THEN** `stop orbivisord first`를 담은 오류로 거절하고 저장소와 `pki`는 그대로다

#### Scenario: 이미 상태가 있다

- **WHEN** 상태가 있는 노드에서 `--force` 없이 실행하고, 이어서 `--force`로 실행한다
- **THEN** 앞은 `--force`를 붙이라고 거절하고, 뒤는 옛 저장소를 `cluster.redb.before-restore-<unix초>`로 남기고 되살린다

#### Scenario: 저장소를 열 수 없다

- **WHEN** 저장소가 망가져 열리지 않거나, 권한 같은 다른 까닭으로 열리지 않는다
- **THEN** 앞은 `--force`로 옆에 밀어 두고 되살리고, 뒤는 거절한다

### Requirement: 다른 클러스터의 노드에는 `--yes`가 있어야 되살린다

노드의 `orbivisord restore-state`는 이 노드 인증서의 CA가 백업 안 클러스터의 CA와 다르거나 이 노드의 인증서를 읽지 못하면 `--yes`가 없을 때 거절해야 한다(SHALL).

#### Scenario: CA가 다르다

- **GIVEN** 노드의 `pki`가 다른 클러스터의 CA로 낸 것이다
- **WHEN** `--yes` 없이 실행한다
- **THEN** 이 노드가 다른 클러스터의 것이라며 거절한다
- **AND** `--yes`를 붙이면 되살리고 옛 인증서는 `pki.before-restore-<unix초>`에 남는다

#### Scenario: 인증서를 읽지 못한다

- **GIVEN** `pki` 디렉터리는 있는데 인증서 파일이 없다
- **WHEN** `--yes` 없이 실행한다
- **THEN** 인증서를 읽지 못해 다른 클러스터일 수 있다며 거절한다

### Requirement: 되살리는 노드는 백업 안의 노드 하나가 된다

노드의 `orbivisord restore-state`는 `--as <노드 이름>`이 있으면 그 이름의 노드로, 없으면 이 노드의 `node-id`가 가리키는 노드로 되살려 백업 안 CA로 새 인증서를 내고, 그런 노드가 백업에 없으면
노드 이름들을 보이며 거절해야 한다(SHALL).

#### Scenario: 백업에 없는 새 기계

- **GIVEN** 백업에 노드 `node-a`와 `node-b`가 있고 이 기계의 `node-id`는 둘 다 아니다
- **WHEN** `--as` 없이 실행한다
- **THEN** `--as <name>`을 쓰라며 `node-a`, `node-b`를 보이고 거절한다

#### Scenario: `--as`로 맡는다

- **WHEN** `--as node-b`로 실행한다
- **THEN** `node-id`는 `node-b`의 id가 되고, 그 노드의 상태(하드웨어 정보)와 호스트 신뢰 기록은 비워지며 다른 노드의 상태는 그대로다
- **AND** 끝에 `node-b`의 강제 차단(펜싱)·PDU 설정을 확인하라고 알린다

### Requirement: 되살린 클러스터는 이 노드 하나로 서고 복구 보류로 시작한다

노드의 `orbivisord restore-state`는 백업의 리소스를 그대로 담고 이 노드 하나만 투표 멤버인 저장소를 만들며, 클러스터 정보의 `restore_hold`에 백업 파일 이름, 만든 때, 되살린 때와 `--as`로 맡았으면 그 노드 이름을 적어야 한다(SHALL).

#### Scenario: 세 노드 클러스터의 백업

- **GIVEN** 투표 멤버가 셋이던 클러스터의 백업이다
- **WHEN** 한 노드에서 되살린 뒤 그 저장소로 클러스터를 연다
- **THEN** 그 노드가 유일한 멤버로 리더가 되고 백업에 있던 볼륨과 클러스터 CA 키가 그대로 있다
- **AND** `restore_hold`의 `file`은 `20261222T023000Z.osb`, `created_at`은 머리의 만든 때이고, `GET /cluster`에서 `cluster.read`가 있는 사용자에게 보인다

#### Scenario: 남은 노드

- **WHEN** 되살리기가 끝난다
- **THEN** 출력은 보류를 풀 명령과, 다른 노드는 클러스터 디렉터리를 옆으로 옮기고 새 합류 토큰으로 다시 합류해야 한다는 것을 알린다

### Requirement: 바꿔 넣다 실패하면 옛 인증서와 노드 id를 되돌린다

노드의 `orbivisord restore-state`는 새 저장소를 옆 파일에 다 만든 뒤 인증서, 노드 id, 저장소 이름 바꾸기 차례로 바꿔 넣고, 저장소 이름을 바꾸기 전에 실패하면 옛 인증서와 노드 id를
되돌려야 한다(SHALL).

#### Scenario: 바꿔 넣기 전에 죽었다

- **GIVEN** 새 저장소를 `cluster.redb.restoring`에 다 만든 뒤 프로세스가 죽었다
- **WHEN** 노드를 본다
- **THEN** 옛 저장소와 `pki`가 그대로이고, 다시 실행하면 남은 옆 파일을 지우고 끝까지 간다

#### Scenario: 노드 id를 쓰지 못한다

- **WHEN** `--as`로 되살리다 `node-id`를 쓰지 못한다
- **THEN** 옛 인증서와 옛 `node-id`로 돌아가고 새 `cluster.redb`는 들어가지 않으며, 까닭을 고친 뒤 다시 실행하면 된다

### Requirement: 되살린 저장소와 옛 사본은 주인만 읽고 쓴다

노드의 `orbivisord restore-state`는 새 저장소를 처음 만들 때부터 0600으로 두고, 옆에 남기는 옛 저장소 사본도 0600으로 바꾸며, 없던 클러스터 디렉터리는 0700으로 만들어야 한다(SHALL).

#### Scenario: 빈 노드에서 되살린다

- **WHEN** 클러스터 디렉터리가 없는 노드에서 되살린다
- **THEN** 디렉터리는 0700, `cluster.redb`는 0600이다(CA 개인 키와 비밀번호 해시가 든다)

#### Scenario: 옛 저장소를 밀어 둔다

- **GIVEN** 옛 `cluster.redb`의 권한이 0644다
- **WHEN** `--force`로 되살린다
- **THEN** `cluster.redb.before-restore-<unix초>`는 0600이다

### Requirement: 되살리기는 내장 키 공급자의 디스크를 따로 복구하라고 알린다

노드의 `orbivisord restore-state`는 백업에 내장 키 공급자로 암호화한 볼륨이나 VM이 있으면 그 수와 함께, 노드에만 있는 키(KEK)는 백업에 없으니 키 공급자 복구 키로 따로 되살리라고 알려야 한다(SHALL).

#### Scenario: 암호화 볼륨이 하나 있다

- **GIVEN** 백업에 내장 공급자로 암호화한 볼륨이 하나 있다
- **WHEN** 되살린다
- **THEN** 출력에 `1 encrypted disk(s)`와 `orbivisorctl key-provider restore` 명령이 있다

#### Scenario: 암호화 디스크가 없다

- **WHEN** 암호화한 볼륨도 VM도 없는 백업을 되살린다
- **THEN** 이 안내가 없다

### Requirement: 리더는 되살림을 감사에 한 번 남긴다

리더는 복구 보류를 처음 보면 어느 파일을 언제 되살렸고 새 기계가 어느 노드를 맡았는지를 담은 감사 기록 `cluster.restore`를 남기고, 남겼다는 표시를 보류에 적어 다시 남기지 않아야 한다(SHALL).

#### Scenario: 되살린 뒤 처음 도는 회차

- **GIVEN** `20261222T023000Z.osb`를 `--as node-b`로 되살렸다
- **WHEN** 리더의 회차가 여러 번 돈다
- **THEN** `cluster.restore` 감사는 하나이고 설명에 파일 이름과 `node-b`가 있다

### Requirement: 복구 보류 중 리더는 옛 상태로 스스로 움직이지 않는다

리더는 복구 보류 중이거나 보류를 읽지 못하면 HA 회차(검사 판정, 노드의 강제 차단, 다시 켜기, 옮기기, 되돌아가기), 배치 균형, 전원 관리, 예약 작업, 업그레이드 진행을 하지 않고, 보류가 풀리면 다음 회차부터 이어 가야 한다(SHALL).

#### Scenario: 죽은 노드의 HA VM

- **GIVEN** 복구 보류 중이고 HA VM `ha-vm`이 배정된 노드의 리스가 끝났다
- **WHEN** HA 회차가 돈다
- **THEN** `ha-vm`을 옮기지 않고, `POST /cluster/restore-confirm` 뒤에는 다른 노드로 옮긴다

#### Scenario: 예약 작업

- **GIVEN** 복구 보류 중이고 VM 백업 작업과 상태 백업의 다음 실행 시각이 지났다
- **WHEN** 리더의 회차가 돈다
- **THEN** 백업 작업의 다음 실행 시각도 그대로이고 상태 백업 Task도 만들지 않는다
- **AND** 확인하면 다음 회차에 둘 다 다시 돈다

#### Scenario: 함께 쉬는 회차

- **WHEN** 복구 보류 중에 스냅샷 일정, 백업 저장소의 정리와 검증, 로컬 디스크 복제, 복구 시험, DR 실행, VMware 이전, 클러스터 업그레이드, 배치 균형, 전원 관리의 회차가 돈다
- **THEN** 어느 것도 Task를 만들거나 노드를 비우거나 끄지 않는다
- **AND** 두 노드 클러스터의 자동 넘겨받기도 상대 노드의 전원을 끄지 않는다

#### Scenario: HA 회차 전체

- **WHEN** 복구 보류 중에 노드의 리스가 끝나거나, HA 검사가 실패로 보고되거나, HA 그룹의 우선 노드가 돌아온다
- **THEN** 리더는 노드를 강제로 차단하지도, 검사 결과로 VM을 옮기지도, 우선 노드로 되돌리지도 않는다

### Requirement: 복구 보류 중 노드는 손으로 켠 VM만 켠다

노드는 복구 보류 중이거나 보류를 읽지 못하면 배정된 VM 가운데 보류의 `started`에 없는 것을 켜지도, 멈춘 채 남은 QEMU를 이어서 실행하지도 않고 `last_error`에 확인을 기다린다는 까닭을 적어야 한다(SHALL).

#### Scenario: 되살린 상태에서 켜져 있던 VM

- **GIVEN** 되살린 상태의 VM `stale`이 이 노드에 배정되어 있고 원하는 상태가 켜짐이다
- **WHEN** 노드가 VM을 맞춘다
- **THEN** 켜지 않고 까닭을 남기며, 관리자가 확인하면 켠다

#### Scenario: 멈춘 채 남은 QEMU

- **GIVEN** 데몬이 다시 뜰 때 VM의 QEMU가 멈춘(paused) 채 남아 있다
- **WHEN** 노드가 VM을 맞춘다
- **THEN** 이어서 실행하지 않고, 보류가 풀리면 이어서 실행한다

#### Scenario: 보류 중 QEMU가 죽는다

- **GIVEN** 관리자가 보류 중에 켠 VM `manual`과, 손으로 켜지 않았지만 이 노드에서 돌던 VM `kept`가 있다
- **WHEN** 두 VM의 QEMU가 죽는다
- **THEN** `manual`은 평소의 재시작 규칙대로 다시 켜고, `kept`는 까닭을 남기고 꺼진 채 둔다

### Requirement: 복구 보류 중 VM 켜기는 루트의 `cluster.admin`만 한다

API는 복구 보류 중이면 켜기, `power`를 `running`으로 바꾸는 `PUT /vms/{key}`, 켜진 채 만들기를 루트의 `cluster.admin`이 없는 사용자에게 409 `restore_hold`로 거절하고, 관리자가 켜면 켜기를 쓴 뒤에만
그 VM을 보류의 `started`에 적어야 한다(SHALL).

#### Scenario: 운영자가 켠다

- **GIVEN** 복구 보류 중이고 `operator` 사용자가 VM `a`의 `vm.power`를 가졌다
- **WHEN** 켜기, `PUT`으로 켜기, 켜진 채 새 VM 만들기를 부른다
- **THEN** 셋 다 409 `restore_hold`이고 VM도 `started`도 바뀌지 않는다

#### Scenario: 관리자가 켠다

- **WHEN** `admin`이 같은 VM을 켠다
- **THEN** 켜기가 되고 노드가 그 VM만 켜며 `started`에 그 VM의 id가 있다

#### Scenario: 켜기가 거절된다

- **GIVEN** VM이 고정된 노드가 유지보수 중이다
- **WHEN** 관리자가 켠다
- **THEN** 409 `node_unavailable`이고 `started`에 적지 않는다

### Requirement: 되살린 백업에 있던 Task는 돌리지 않고 끝낸다

리더와 Task 실행기는 복구 보류 중에 되살린 때보다 먼저 만들어진(id의 시각으로 가린다) 끝나지 않은 Task를 시작하거나 이어 가지 않고, 되살린 뒤 다시 요청하라는 까닭의 실패로 상태만 적어 끝내야 한다(SHALL).

#### Scenario: 되살린 강제 끄기

- **GIVEN** 백업에 끝나지 않은 `vm-force-stop` Task가 있었다
- **WHEN** 되살린 클러스터의 리더 회차가 돈다
- **THEN** VM은 그대로 돌고 Task는 `failed`이며 까닭은 `not run: the cluster was restored from a state backup`으로 시작한다

#### Scenario: 보류 중 새로 요청한 Task

- **WHEN** 보류 중에 관리자가 VM 끄기나 `POST /cluster/state-backup/run`을 새로 요청한다
- **THEN** 그 Task는 평소처럼 돈다

### Requirement: 복구 보류 중 정리는 옛 상태로 고르는 일을 쉰다

리더의 클러스터 정리는 복구 보류 중이면 오프라인이거나 제거된 노드의 Task 끝내기, 만드는 Task 없이 남은 스냅샷 지우기, 저장소 잠금 풀기, 받다 만 백업 지우기, 클러스터 사이 받기 예약 되돌리기를 하지 않고, 오래된 끝난 Task·세션·API 토큰 지우기는 계속해야 한다(SHALL).

#### Scenario: 오프라인 노드의 Task

- **GIVEN** 복구 보류 중이고 끝나지 않은 새 Task의 노드가 오프라인이다
- **WHEN** 리더의 정리가 돈다
- **THEN** Task를 실패로 끝내지 않고, 보류가 풀린 뒤의 정리에서 다시 본다

#### Scenario: 만료된 토큰

- **WHEN** 같은 때 만료된 API 토큰이나 세션이 있다
- **THEN** 평소처럼 지운다

### Requirement: 복구 보류 중 지금 멤버가 아닌 노드의 Raft 요청을 거절한다

노드는 복구 보류 중이거나 보류를 읽지 못하면 지금 Raft 멤버십에 없는 노드와 자기와 같은 노드 id를 단 기계의 Raft 요청(로그 붙이기·투표·스냅숏)을 거절하고, 리더가 새로 더한 노드의 요청은 받아야 한다(SHALL).

#### Scenario: 저장소를 비우지 않은 옛 노드

- **GIVEN** 되살린 노드가 복구 보류 중이고 옛 노드는 관찰 노드 목록에만 있다
- **WHEN** 옛 노드가 투표를 요청한다
- **THEN** 저장소를 비우고 다시 합류하라며 거절한다
- **AND** 같은 노드의 다른 노드 사이 요청(ping)은 받는다

#### Scenario: `--as`로 넘겨준 옛 기계

- **WHEN** 되살린 노드와 같은 노드 id의 인증서를 가진 다른 기계가 투표를 요청한다
- **THEN** 거절한다

#### Scenario: 비우고 다시 합류한다

- **WHEN** 저장소를 비운 노드를 리더가 더한다
- **THEN** 그 노드는 상태를 따라잡고 투표 멤버가 될 수 있다

### Requirement: 다른 노드에서 도는 VM은 도는 노드가 적고 두 번 켜지 않는다

복구 보류 중 모든 멤버가 `restore-running-on`을 알리면 노드는 다른 노드에 배정됐지만 여기서 도는 VM 중 이중화 보조를 제외하고 `running_on`에
자기 노드를 기록해 실행이 끝나면 지우고, API는 기록된 VM의 켜기를 409 `vm_running_elsewhere`로 거절해야 한다(SHALL).

#### Scenario: 백업 뒤 옮긴 VM

- **GIVEN** 백업 뒤 다른 노드로 옮긴 VM `moved`가 살아남은 노드 `survivor`에서 돈다
- **WHEN** `survivor`가 저장소를 비우고 다시 합류한다
- **THEN** 보류의 `running_on`에 `moved`가 `survivor`로 적히고 VM은 계속 돈다
- **AND** 관리자가 `moved`를 켜면 409 `vm_running_elsewhere`이고 메시지에 `survivor`가 있다

#### Scenario: 이미 적혔거나 손으로 켰다

- **WHEN** 다른 노드가 먼저 그 VM을 적었거나 관리자가 보류 중에 그 VM을 켰다
- **THEN** 노드는 덮어쓰거나 새로 적지 않고 오류 로그를 남긴다

#### Scenario: 섞인 판

- **GIVEN** 지금 멤버 가운데 `restore-running-on`을 알리지 않은 노드가 있다
- **WHEN** 다른 노드에 배정된 VM이 이 노드에서 돈다
- **THEN** `running_on`에 적지 않고 경고 로그만 남긴다

#### Scenario: 적은 VM이 꺼진다

- **GIVEN** 노드 `survivor`가 `running_on`에 `moved`를 적었다
- **WHEN** `moved`의 QEMU가 `survivor`에서 끝난다
- **THEN** `survivor`가 그 항목을 지우고, 뒤이은 확인은 `moved`를 켜거나 배정하지 않는다

#### Scenario: 다른 노드에 배정된 VM의 보조가 돈다

- **GIVEN** 복구 보류 중 VM `db`의 배정 노드는 `n1`이고 `status.ft.secondary`는 `n2`다
- **WHEN** `n2`가 여기서 도는 `db`를 확인하고 `status.ft.state.kind`가 `seeding` 또는 `protected`다
- **THEN** `n2`는 `running_on`에 `db`를 새로 적거나 기존 항목을 바꾸지 않는다

### Requirement: 확인은 남은 Task를 끝내고 도는 자리로 배정한 뒤 보류를 푼다

API는 `POST /cluster/restore-confirm`을 받으면 되살린 끝나지 않은 Task를 먼저 실패로 끝내고 `running_on`의 VM을 도는 노드에 켜진 채 배정한 뒤 보류를 지워 204로 답하고 감사 기록에 옮긴 VM을 적어야 한다(SHALL).

#### Scenario: 관리자가 확인한다

- **GIVEN** `running_on`에 `moved`가 `survivor`로 적혀 있다
- **WHEN** 관리자가 `orbivisorctl cluster restore-confirm`이나 웹 머리의 복구 보류 띠로 확인한다
- **THEN** 204이고 `moved`는 노드 `survivor`, `power` `running`이 되며 `GET /cluster`에서 `restore_hold`가 사라진다
- **AND** 감사 설명은 `restore-confirm: restored from <파일>`로 시작하고 `assigned 1 VM(s)`와 `moved→survivor`가 있다

#### Scenario: 관리자가 아니거나 보류가 아니다

- **WHEN** `operator`가 부르거나, 보류가 아닌 클러스터에서 관리자가 부른다
- **THEN** 앞은 403, 뒤는 409 `not_in_restore_hold`다

#### Scenario: 없어진 노드에 적힌 VM

- **GIVEN** `running_on`이 가리키는 노드가 클러스터에 없다
- **WHEN** 확인한다
- **THEN** 그 VM은 건드리지 않고 보류를 푼다

#### Scenario: 끝내거나 배정하지 못한다

- **WHEN** 되살린 Task를 끝내지 못하거나, 배정하는 사이 노드가 새 VM을 계속 적는다
- **THEN** 앞은 409 `restore_tasks_busy`, 뒤는 409 `restore_busy`이고 보류는 그대로다

#### Scenario: 지웠거나 이미 맞는 VM

- **GIVEN** `running_on`에 적힌 VM 하나는 그 뒤 지워졌고, 다른 하나는 이미 그 노드에 `power` `running`으로 적혀 있다
- **WHEN** 확인한다
- **THEN** 둘 다 쓰지 않고 보류를 풀며, 감사 설명의 옮긴 VM에도 넣지 않는다

#### Scenario: 한도를 넘는 배정

- **WHEN** `moved`를 `survivor`에 배정하면 오버커밋 한도를 넘거나 배치 규칙에 어긋난다
- **THEN** 이미 도는 자리를 기록에 맞추는 일이라 한도와 규칙을 보지 않고 배정한다

### Requirement: 웹은 복구 보류를 모든 화면 위에 알리고 확인은 관리자에게만 보인다

웹 화면은 복구 보류 동안 `cluster.read`가 있는 사용자에게 모든 화면의 본문 위에 복구 보류 띠를 보이고, 확인 단추는 `cluster.admin`이 있는 사용자에게만 보여야 한다(SHALL).

#### Scenario: 관리자의 확인 창

- **GIVEN** `20261222T023000Z.osb`를 `--as node-b`로 되살렸고 `running_on`에 VM 둘이 있다
- **WHEN** 관리자가 띠의 확인 단추를 누른다
- **THEN** 창에 백업 파일과 만든 때, `node-b`의 강제 차단·PDU 설정을 확인하라는 줄, 다른 노드에서 도는 VM이 둘이라는 줄이 보인다
- **AND** 확인하면 `POST /cluster/restore-confirm`을 부르고 띠가 사라진다

#### Scenario: 관리자가 아니다

- **WHEN** `operator`가 화면을 연다
- **THEN** 띠는 보이고 확인 단추는 없다

#### Scenario: 맡은 노드가 없다

- **WHEN** `--as` 없이 되살린 클러스터에서 확인 창을 연다
- **THEN** 강제 차단·PDU 줄이 없다

### Requirement: 잠긴 CA를 복원하려면 CA 복구 코드도 필요하다

노드는 백업 안의 CA 키가 잠겨 있으면 별도의 CA 복구 코드를 받아 풀고 새 노드 인증서를 발급해야 한다(SHALL).

#### Scenario: 옳은 백업 복구 키와 틀린 CA 복구 코드

- **WHEN** `--ca-recovery-code-file`로 다른 코드를 준다
- **THEN** 복구 코드 오류를 내고 `cluster.redb`를 새로 만들지 않는다

#### Scenario: 현재 CA로 인증서 발급

- **WHEN** 잠긴 CA에 맞는 코드를 준다
- **THEN** 백업 안 CA가 선택한 노드 id에 발급한 새 인증서가 생긴다

#### Scenario: 잠그지 않은 옛 CA

- **WHEN** 평문 CA 키가 있는 백업으로 복구한다
- **THEN** CA 복구 코드를 요구하지 않고 CA가 잠기지 않았다는 안내와 교체 권고를 남긴다

### Requirement: 미완료 CA 교체와 옛 서명 요청은 이어 가지 않는다

클러스터 저장소는 복구 보류를 기록할 때 `ca_rotation`과 기존 노드들의 `ca-request`를 제거해야 한다(SHALL).

#### Scenario: 교체 도중 뜬 백업

- **WHEN** 교체 중인 클러스터의 상태를 한 노드에 되살린다
- **THEN** `ca_rotation`이 사라지고 이전 노드의 `ca-request`가 0건이다

### Requirement: 저장된 비밀의 키를 로컬에 되살린다

노드는 형식 2에서 복구한 키를 새 클러스터 저장소를 들이기 전에 로컬 키 고리에 저장해야 한다(SHALL).

#### Scenario: 빈 노드에서 복구

- **WHEN** 키 하나를 포함한 백업을 빈 노드에 `--as node-a`로 복원한다
- **THEN** `keys`에서 해당 키 id가 보이고 저장된 `shared_key`를 읽을 수 있다

### Requirement: 커널을 공유하는 컨테이너를 알린다

노드는 백업에서 노드의 커널을 함께 쓰는 컨테이너를 찾으면 이름과 강한 격리로 바꾸는 방법을 복구 결과에 보여야 한다(SHALL).

#### Scenario: 두 격리 방식이 함께 있음

- **WHEN** `ct-shared`는 `shared`, `ct-own`은 `vm`인 백업을 복구한다
- **THEN** 공유 목록에 `ct-shared`만 나오고 `--isolation vm`을 안내한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 되살리기는 복구 키로 풀고 확인한 뒤에만 쓴다 | `crates/orbivisord/src/restore_state.rs::prepare` `crates/orbivisor-store/src/state_file.rs::decode_with_keys` `crates/orbivisor-store/src/state_file.rs::split_header` `crates/orbivisor-cluster/src/restore.rs::check_schema` `crates/orbivisord/src/restore_state.rs::read_key` | `crates/orbivisord/src/restore_state.rs::wrong_key_is_refused` `crates/orbivisor-store/src/state_file.rs::tampered_header_fails` `crates/orbivisor-store/src/state_file.rs::digest_checked` `crates/orbivisor-store/src/state_file.rs::truncated_fails` `crates/orbivisor-cluster/tests/restore.rs::schema_mismatch_is_clear_error` `crates/orbivisord/src/restore_state.rs::command_line` | 시험 |
| 되살리기는 S3 버킷에서 바로 읽을 수 있다 | `crates/orbivisord/src/restore_state.rs::run` `crates/orbivisord/src/restore_state.rs::s3_target` `crates/orbivisord/src/restore_state.rs::list_s3` | `crates/orbivisord/src/restore_state.rs::restores_from_an_s3_bucket` | 시험 (실기 미확인) |
| 되살리기는 도는 데몬이나 이미 있는 클러스터 상태를 덮지 않는다 | `crates/orbivisord/src/restore_state.rs::ensure_not_open` `crates/orbivisord/src/restore_state.rs::prepare` `crates/orbivisord/src/restore_state.rs::commit` | `crates/orbivisord/src/restore_state.rs::refuses_while_daemon_holds_lock` `crates/orbivisord/src/restore_state.rs::force_moves_current_aside` `crates/orbivisord/src/restore_state.rs::store_open_errors_fail_closed` | 시험 |
| 다른 클러스터의 노드에는 `--yes`가 있어야 되살린다 | `crates/orbivisord/src/restore_state.rs::prepare` | `crates/orbivisord/src/restore_state.rs::other_cluster_needs_yes` `crates/orbivisord/src/restore_state.rs::unreadable_pki_needs_yes` | 시험 |
| 되살리는 노드는 백업 안의 노드 하나가 된다 | `crates/orbivisord/src/restore_state.rs::prepare` `crates/orbivisor-cluster/src/restore.rs::rewrite_objects` | `crates/orbivisord/src/restore_state.rs::a_node_not_in_the_backup_needs_as` `crates/orbivisord/src/restore_state.rs::as_rewrites_node_id_and_clears_status` | 시험 |
| 되살린 클러스터는 이 노드 하나로 서고 복구 보류로 시작한다 | `crates/orbivisor-cluster/src/restore.rs::restore_fresh` `crates/orbivisord/src/restore_state.rs::commit` `crates/orbivisor-types/src/cluster.rs::RestoreHold` | `crates/orbivisor-cluster/tests/restore.rs::restored_store_opens_as_single_member_leader` `crates/orbivisord/src/restore_state.rs::restores_a_node_in_the_backup` `crates/orbivisor-api/tests/restore_hold.rs::confirm_requires_admin_and_audits` | 시험 (실기 미확인) |
| 바꿔 넣다 실패하면 옛 인증서와 노드 id를 되돌린다 | `crates/orbivisord/src/restore_state.rs::commit` `crates/orbivisord/src/restore_state.rs::swap_in` | `crates/orbivisord/src/restore_state.rs::crash_midway_leaves_old_store` `crates/orbivisord/src/restore_state.rs::failed_swap_puts_old_certificates_back` | 시험 |
| 되살린 저장소와 옛 사본은 주인만 읽고 쓴다 | `crates/orbivisor-cluster/src/restore.rs::restore_fresh` `crates/orbivisord/src/restore_state.rs::prepare` `crates/orbivisord/src/restore_state.rs::commit` | `crates/orbivisor-cluster/tests/restore.rs::restored_store_opens_as_single_member_leader` | 시험 |
| 되살리기는 내장 키 공급자의 디스크를 따로 복구하라고 알린다 | `crates/orbivisord/src/restore_state.rs::contents` `crates/orbivisord/src/restore_state.rs::prepare` | `crates/orbivisord/src/restore_state.rs::warns_about_encrypted_disks` `crates/orbivisord/src/restore_state.rs::restores_a_node_in_the_backup` | 시험 |
| 리더는 되살림을 감사에 한 번 남긴다 | `crates/orbivisor-api/src/restore_hold.rs::leader_tick` `crates/orbivisor-api/src/restore_hold.rs::describe` | `crates/orbivisor-api/tests/restore_hold.rs::audits_restore_once` | 시험 (실기 미확인) |
| 복구 보류 중 리더는 옛 상태로 스스로 움직이지 않는다 | `crates/orbivisor-api/src/restore_hold.rs::active` `crates/orbivisor-api/src/ha.rs::tick` `crates/orbivisor-api/src/backup_jobs.rs::tick` `crates/orbivisor-api/src/schedule.rs::tick` `crates/orbivisor-api/src/replication.rs::tick` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::tick` `crates/orbivisor-api/src/dr/scheduler.rs::tick` `crates/orbivisor-api/src/vmware_scheduler.rs::tick` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::tick` `crates/orbivisor-api/src/balancer.rs::tick` `crates/orbivisor-api/src/power_manager.rs::tick_once` `crates/orbivisor-api/src/failover.rs::fence_and_take_over` | `crates/orbivisor-api/tests/restore_hold.rs::hold_blocks_ha_restart` `crates/orbivisor-api/tests/restore_hold.rs::hold_blocks_scheduled_jobs_and_confirm_resumes` | 시험 (실기 미확인) |
| 복구 보류 중 노드는 손으로 켠 VM만 켠다 | `crates/orbivisor-reconciler/src/worker.rs::restore_held` | `crates/orbivisor-reconciler/tests/restore_hold.rs::a_restored_cluster_neither_starts_nor_resumes_vms_until_confirmed` `crates/orbivisor-api/tests/restore_hold.rs::hold_blocks_autostart_and_manual_start_allowed` | 시험 (실기 미확인) |
| 복구 보류 중 VM 켜기는 루트의 `cluster.admin`만 한다 | `crates/orbivisor-api/src/restore_hold.rs::check_start` `crates/orbivisor-api/src/restore_hold.rs::allow_start` `crates/orbivisor-api/src/vms.rs::update_vm` | `crates/orbivisor-api/tests/restore_hold.rs::only_cluster_admin_starts_during_hold` `crates/orbivisor-api/tests/restore_hold.rs::rejected_start_is_not_recorded` `crates/orbivisor-api/tests/restore_hold.rs::hold_blocks_autostart_and_manual_start_allowed` | 시험 (실기 미확인) |
| 되살린 백업에 있던 Task는 돌리지 않고 끝낸다 | `crates/orbivisor-api/src/restore_hold.rs::from_backup` `crates/orbivisor-api/src/restore_hold.rs::holds_task` `crates/orbivisor-api/src/restore_hold.rs::fail_restored_tasks` `crates/orbivisor-api/src/tasks.rs::run` | `crates/orbivisor-api/tests/restore_hold.rs::restored_tasks_are_ended_not_run` | 시험 (실기 미확인) |
| 복구 보류 중 정리는 옛 상태로 고르는 일을 쉰다 | `crates/orbivisor-api/src/janitor.rs::tick` | — | 코드 (실기 미확인) |
| 복구 보류 중 지금 멤버가 아닌 노드의 Raft 요청을 거절한다 | `crates/orbivisor-peer/src/server.rs::authorize_raft` | `crates/orbivisor-peer/tests/grpc.rs::restore_hold_refuses_raft_rpcs_from_non_members` | 시험 (실기 미확인) |
| 다른 노드에서 도는 VM은 도는 노드가 적고 두 번 켜지 않는다 | `crates/orbivisor-types/src/node.rs::RESTORE_RUNNING_ON` `crates/orbivisor-reconciler/src/reconciler.rs::note_foreign` `crates/orbivisor-reconciler/src/worker.rs::note_running_here` `crates/orbivisor-reconciler/src/worker.rs::forget_not_running` `crates/orbivisor-reconciler/src/worker.rs::edit_running_on` `crates/orbivisor-api/src/restore_hold.rs::check_not_running_elsewhere` `crates/orbivisor-reconciler/src/worker.rs::is_secondary` | `crates/orbivisor-reconciler/tests/restore_hold.rs::a_vm_running_here_but_restored_elsewhere_is_recorded` `crates/orbivisor-reconciler/tests/restore_hold.rs::another_nodes_record_is_not_overwritten` `crates/orbivisor-api/tests/restore_hold.rs::a_vm_running_on_another_node_is_assigned_there_on_confirm` | 시험 (실기 미확인) |
| 확인은 남은 Task를 끝내고 도는 자리로 배정한 뒤 보류를 푼다 | `crates/orbivisor-api/src/restore_hold.rs::confirm_restore` `crates/orbivisor-api/src/restore_hold.rs::assign_running` `web/src/layout/RestoreHoldBanner.tsx::RestoreHoldBanner` | `crates/orbivisor-api/tests/restore_hold.rs::a_vm_running_on_another_node_is_assigned_there_on_confirm` `crates/orbivisor-api/tests/restore_hold.rs::confirm_ends_restored_tasks_first` `crates/orbivisor-api/tests/restore_hold.rs::confirm_requires_admin_and_audits` `web/src/layout/RestoreHoldBanner.test.tsx` | 시험 (실기 미확인) |
| 웹은 복구 보류를 모든 화면 위에 알리고 확인은 관리자에게만 보인다 | `web/src/layout/RestoreHoldBanner.tsx::RestoreHoldBanner` `web/src/layout/AppLayout.tsx` | `web/src/layout/RestoreHoldBanner.test.tsx` | 시험 (실기 미확인) |
| 잠긴 CA를 복원하려면 CA 복구 코드도 필요하다 | `crates/orbivisord/src/restore_state.rs::prepare` `crates/orbivisord/src/restore_state.rs::read_code` | `crates/orbivisord/src/restore_state.rs::a_locked_backup_needs_the_recovery_code` | 시험 |
| 미완료 CA 교체와 옛 서명 요청은 이어 가지 않는다 | `crates/orbivisor-cluster/src/restore.rs::rewrite_objects` | `crates/orbivisor-cluster/tests/restore.rs::restored_store_opens_as_single_member_leader` | 시험 |
| 저장된 비밀의 키를 로컬에 되살린다 | `crates/orbivisord/src/restore_state.rs::prepare` `crates/orbivisord/src/restore_state.rs::commit` | `crates/orbivisord/src/restore_state.rs::the_keys_of_the_stored_secrets_come_back_with_the_state` | 시험 |
| 커널을 공유하는 컨테이너를 알린다 | `crates/orbivisord/src/restore_state.rs::contents` `crates/orbivisord/src/restore_state.rs::prepare` | `crates/orbivisord/src/restore_state.rs::names_the_containers_that_share_the_kernel` | 시험 |

## 확인 메모

- **증분 계보**: 계획 171의 잠긴 CA와 교체 취소, 172의 저장 비밀 키 복원, 175·176의 컨테이너 격리 안내를 대조했다.
- **계보**: 설계 `docs/superpowers/specs/2026-12-22-plan143-state-backup-patching-design.md`(143-3 복구와 복구 보류)와 계획
  `docs/superpowers/plans/2026-12-22-plan143-state-backup-patching.md`(Task 5·6, 실행 후 기록, 보안 검토 뒤 고친 것)가 만들었다. 보안 검토 뒤 되살린 Task를 돌리지 않는
  것, 켜기를 루트 `cluster.admin`으로 좁힌 것, Raft 요청 거절, 정리 쉼, `running_on`이 더해졌다. 같은 계획의 업그레이드 전 사본,
  QEMU 판 사이 이동, 취약점 권고는 이 스펙이 아니다.
- **문서와 코드의 차이**:
  - `docs/guide/patching.md#상태-백업에서-클러스터-되살리기` 3 — 보류 중 새로 요청한 Task는 된다고 한다 — 재시작은 끈 뒤 켜지 못하고 라이브 마이그레이션한 VM은 대상에서 멈춘 채
    남는다(아래 결함 의심). `crates/orbivisor-reconciler/src/worker.rs::restore_held`
  - 같은 절 4 — 도는 VM은 데몬을 다시 띄워도 그대로 돈다고 한다 — 되살린 상태가 그 노드에 꺼짐으로 적은 VM은 노드가 끈다(아래 결함 의심). `crates/orbivisor-reconciler/src/worker.rs::reconcile`
  - 같은 절의 끝 — 감사 `cluster.restore`에 복구한 파일 머리가 남는다고 한다 — 파일 이름, 만든 때, 되살린 때, 맡은 노드만 남고 클러스터 id·로그 위치·판은 없다.
    `crates/orbivisor-api/src/restore_hold.rs::describe`
- **의도라고 주석이 밝힌 경계**: 되살림 감사는 표시보다 먼저 남겨, 표시를 쓰지 못하면 다음 회차에 한 번 더 남을 수 있다(`crates/orbivisor-api/src/restore_hold.rs::leader_tick`). 보류를 읽지 못하면 리더의
  회차·노드의 켜기·Raft 요청은 보류로 보지만, Task 실행기는 보류가 아닌 것으로 보고 Task를 시작한다(`crates/orbivisor-api/src/restore_hold.rs::holds_task`).
- **실기 미확인의 근거**: 계획 143의 "실행 후 기록"은 복구한 상태로 데몬을 띄우지 않았고 그 까닭이 옆 데몬이 랩 VM을 건드릴 수 있어서라고 적는다. 그래서 되살린 상태로 데몬이 떠야
  일어나는 흐름(클러스터가 서는 것과 복구 보류 단계 전부, 웹의 띠)에 붙였다. 같은 계획의 "남은 빈틈"은 실제 MinIO·RGW로는 하지 않았다고 적는다(S3에서 되살리기). `restore-state` 자체와 파일 권한은 랩에서 확인했다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인):
  - "다른 노드에 배정된 VM의 보조가 돈다"에서 `seeding`과 `protected`인 보조가 `running_on`을 바꾸지 않는 경우.
  - 옛 `ca-request`를 지우는 처리와 `--ca-recovery-code-file`로 읽는 경로 자체는 코드로 확인했다.
  - 되살리기: 형식 판이 1이나 2가 아닌 파일, 먼저 찍는 머리, `--s3-ca-file`로 실제 TLS 끝점을 읽는 것, 0700 디렉터리와 옛 사본의 0600, 머리와 내용의 클러스터 id가 다른 파일, S3 자격이 없는 경우, 끝의 다른 노드 안내 문장.
  - 복구 보류: "HA 회차 전체"와 "함께 쉬는 회차" 전부, 보류를 읽지 못할 때, 보류 중 죽은 QEMU, 보류 중 지금 백업, 확인 때 지웠거나 이미 맞는 VM과 한도를 넘는 배정, `running_on`의 섞인 판(기능을 알리는지는 `crates/orbivisord/tests/upgrade.rs`가 본다)과 `started`에 있는 VM의 오류 로그, 409 `restore_tasks_busy`·`restore_busy`. 업그레이드 시험의 그 단언은 앞 판이 그 기능을 모를 때만 돈다(대장 `Q-1791`).
- **다루지 않는 것**:
  - CA 교체는 `cluster-ca`, 키 배포는 `stored-secrets`, 격리 방식은 `containers`가 다룬다.
  - 파일의 꼴과 봉인, 복구 키 만들기, 보관 정리 — `state-backup`. 되살린 뒤 쓴 새 백업이 옛 파일보다 먼저 지워지는 것(대장 `Q-599`)과 보류 중에 손으로 돌린 지금 백업의 보관 정리(대장 `Q-606`)도
    그 스펙의 남은 의문에 있다
  - VM 백업 작업 — `backup-jobs`, 저장소의 정리·검증 — `backup-store-upkeep`
  - HA의 다시 켜기와 옮기기 — `ha-recovery`, 끊김 세기 — `ha-flap`, HA 점검의 틱 — `ha-checks`·`ha-check-conditions`, 그룹 — `ha-groups`, 판정과 시뮬레이션 — `ha-simulation`
  - 노드의 강제 차단 — `node-fencing`, 두 노드 자동 넘겨받기와 손으로 올리기 — `two-node-failover`, 전원 관리 — `dpm`, 대기와 깨우기 — `node-standby`
  - 배치 균형 — `optimal-placement`, 로컬 디스크 복제 — `local-replication`, 켤 때의 한도 — `overcommit`
  - 스냅샷 일정 — `vm-snapshots`, 복구 시험 — `recovery-checks`, DR 실행 — `dr-runs`, VMware 이전 — `vmware-migration`·`vmware-sync`·`vmware-cutover`
  - 업그레이드 진행 — `cluster-upgrade`, 보류 중에도 리더가 종류 폴더를 공간으로 바꾸는 것 — `folder-spaces`
  - 켜기·`PUT`·만들기의 다른 규칙 — `vm-power`·`vm-config`, 묶음 만들기의 409 `restore_hold` — `vm-batch`
  - 보류 중 노드 쪽 정리의 쉼: Task 없는 볼륨 — `volumes`, 주인 없는 블록 스냅샷 태그 — `vm-snapshots`, VM 상태 디렉터리 — `vm-firmware`, 남은 마이그레이션 QEMU와 사본 — `local-disk-migration`, 받는 QEMU — `fleet-receive`
  - 클러스터 사이 받기 예약 — `fleet-incoming`, 노드 합류와 합류 토큰 — `cluster-membership`, Task의 보관 — `tasks`, 키 공급자 복구 — `key-providers`
  - 되살린 노드의 멤버십에 적는 링크 목록 — `multi-link`
  - 감사 기록의 조회 — `audit-log`, 노드 사이 연결의 인증 — 가진 capability가 없다(대장 `Q-28`)
- **계약 목록에 없는 명령**: `orbivisord restore-state`는 데몬의 하위 명령이라 계약 목록과 지도의 `owns`에 없다(대장 `Q-28`). 동작은 이 스펙이 다룬다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-404`: 보류 중 배치 균형이 쉬는 까닭을 상태에 보이지 않는다. 대장 `Q-480`: 보류 중에도 손 대기와 깨우기를 받는다.
    대장 `Q-1766`(`telemetry`): 보류 중에도 켜 둔 텔레메트리는 백업 때의 보고 id와 끝점으로 보고를 보낸다.
  - 대장 `Q-200`·`Q-208`·`Q-216`·`Q-333`·`Q-548`: 켜기 미리 보기, 메모리 스냅샷 되돌리기, 만들기 확인, 켜면서 복제, 클러스터 사이 받기가 보류를 보지 않는다.
  - 대장 `Q-668`(`two-node-failover`): `rejoin` 표시가 남은 노드에서 되살리면 선거를 끈 채 떠 리더가 생기지 않는다.
  - 결함 의심: 보류 중 노드가 도는 VM을 끈다. 지금 동작 — 백업 때 꺼져 있다가 그 뒤 같은 노드에서 켠 VM은 되살린 상태가 꺼짐이라, 노드가 끄기를 요청하고 시간이 지나면 강제로 끈다(이 갈래는 보류를 보지 않는다). 의심하는
    까닭 — 설계와 안내서는 도는 VM이 그대로 돈다고 하고, 다른 노드에 배정된 채 도는 VM은 `running_on`으로 지킨다. `crates/orbivisor-reconciler/src/worker.rs::reconcile`
  - 결함 의심: 보류 중 라이브 마이그레이션한 VM이 대상에서 멈춘 채 남는다. 지금 동작 — 옮기기 요청과 확정은 보류를 보지 않아 원본이 끝나는데, 대상의 멈춘 QEMU를 잇는 것은 대상 노드의 조정뿐이고 `started`에 없는 VM이면 잇지
    않는다. 확인하거나 관리자가 그 VM을 켤 때까지 게스트가 선다. 의심하는 까닭 — 안내서는 보류 중 새로 요청한 Task는 된다고 한다. `crates/orbivisor-reconciler/src/worker.rs::restore_held`
    `crates/orbivisor-api/src/vms.rs::migrate_vm` `crates/orbivisor-api/src/tasks/migrate.rs::commit`
  - 결함 의심: 보류 중 재시작한 VM이 꺼진 채 남는다. 지금 동작 — 보류 검사는 켜기에만 있어 재시작을 받고, VM을 끈 뒤 `power`를 `running`으로 쓰지만 노드가 켜지 않아 Task가 600초에 실패한다. 의심하는 까닭 — 같은 때 켜기는
    관리자가 아니면 409 `restore_hold`다. 대장 `Q-208`과 갈래가 같고 고칠 함수가 다르다. `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/tasks.rs::reboot`
  - 의문: `orbivisorctl cluster status`의 표 출력에 복구 보류가 보이지 않는다. 웹은 모든 화면에 띠를 보인다. `crates/orbivisorctl/src/cli.rs::print_cluster_status`
