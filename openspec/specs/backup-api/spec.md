# backup-api

> 기준 main `419a61f6` (2026-12-30) · 도메인 protection · 계보 계획 113, 177, 194 · 안내서 `docs/guide/backup-api.md#두-평면`

## Purpose

공개 백업 API는 바깥 백업 소프트웨어가 VM 디스크를 한 시점으로 전체나 바뀐 곳만 읽어 가고 볼륨에 되돌려 쓰는 세션이다. 운영자의 토큰으로 세션을
열면 티켓을 받고, 데이터는 그 티켓으로 세션이 도는 노드에서 바로 주고받는다. 이 스펙은 세션을 여닫는 규칙, 다음 증분의 시작점(체크포인트),
데이터를 내주는 통로와 한도를 적는다.

## Requirements

### Requirement: 모든 노드가 기능을 알 때만 세션을 연다

API는 읽기·복원 세션을 열 때 `backup-api`를 알리지 않은 노드가 있으면 대상 조회 전에 409 `cluster_upgrading`으로 거절하고,
모든 노드가 기능을 알아도 무중단 이중화(FT) 설정·보조·합칠 쓰기가 남은 VM이나 관련 디스크를 대상으로 하는 세션은 Task 생성 단계에서 409 `ft_active`로 거절해야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중

- **GIVEN** `backup-api`를 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에서 `POST /vms/web/backup-sessions`를 부른다
- **THEN** 409 `cluster_upgrading`이고 Task를 만들지 않는다
- **AND** VM `web`이 없어도 답은 같다

#### Scenario: 이중화를 설정한 VM의 읽기 세션

- **GIVEN** 모든 노드가 `backup-api`를 알리고, `spec.ft`가 있는 VM `web`의 디스크와 실행 노드가 준비됐다
- **WHEN** `POST /vms/web/backup-sessions`를 부른다
- **THEN** 409 `ft_active`이고 `backup-api-session` Task를 만들거나 세션 티켓을 돌려주지 않는다

#### Scenario: 꺼진 VM의 디스크나 남은 보조 사본에 쓰기

- **GIVEN** 모든 노드가 `backup-api`를 알리고, 꺼진 VM `web`에 이중화 설정이 있거나 `status.ft.replicas`에 보조 볼륨이 남아 있다
- **WHEN** 볼륨 사용 여부와 노드 검사를 통과한 `web`의 디스크 또는 그 보조 볼륨에 `POST /volumes/{key}/restore-sessions`를 부른다
- **THEN** 409 `ft_active`이고 복원 세션 Task를 만들지 않는다

### Requirement: 읽기는 VM의 백업 권한, 복원은 볼륨의 할당 권한이 든다

API는 `POST /vms/{key}/backup-sessions`에 그 VM의 `backup.create`를, `POST /volumes/{key}/restore-sessions`에 그 볼륨의 `storage.allocate`를 요구해야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **GIVEN** 사용자가 VM `web`을 볼 수 있지만 `backup.create`가 없다
- **WHEN** `web`의 읽기 세션을 연다
- **THEN** 403 `forbidden`이다

#### Scenario: 할당 권한이 없는 볼륨

- **GIVEN** 사용자가 볼륨 `spare`를 볼 수 있지만 `storage.allocate`가 없다
- **WHEN** `spare`의 복원 세션을 연다
- **THEN** 403 `forbidden`이다

### Requirement: 세션 열기는 Task를 만들고 티켓을 그 답에만 준다

API는 세션을 열면 id가 세션 id인 Task `backup-api-session`을 만들어 202로 답하고, 무작위 32바이트 티켓은 그 답에만 담고 Task에는 티켓의 SHA-256만 남겨야 한다(SHALL).

#### Scenario: 읽기 세션

- **WHEN** 켜진 VM `web`에 `{}`로 `POST /vms/web/backup-sessions`를 부른다
- **THEN** 202이고 `mode`는 `read`, `target`은 VM id, `node`는 세션이 도는 노드, `lease_s`는 600이다
- **AND** `data_url`은 `https://<그 노드의 API 주소>/api/v1/backup-data/<세션 id>`이고 `ticket`은 16진 64자다

#### Scenario: 뒤에 다시 본다

- **WHEN** `GET /backup-sessions/{id}`나 그 Task를 읽는다
- **THEN** 티켓은 어디에도 없고 Task의 `ticket_sha256`에 해시만 있다

#### Scenario: 모르는 칸

- **WHEN** 본문에 `{"bogus": 1}`을 준다
- **THEN** 거절하고 세션을 만들지 않는다

#### Scenario: 웹에서 본다

- **WHEN** 웹(한국어)의 작업 목록과 감사 기록에서 VM `web`의 읽기 세션 열기를 본다
- **THEN** Task는 `web 바깥 백업 세션`, 감사 줄은 `VM web의 바깥 백업 세션 열기`로 보인다

#### Scenario: 세션을 열 수 없는 대상

- **WHEN** 다른 조건을 갖춘 컨테이너 또는 게스트 도구를 설치해 템플릿으로 바꾸는 중인 VM에 백업 세션을 연다
- **THEN** 컨테이너는 409 `container_unsupported`, 설치 중인 VM은 409 `vm_busy`이고 세션 티켓이 없다

### Requirement: 자리 잡은 VM의 준비된 디스크만 읽는다

API는 VM이 켜지거나 꺼지는 중이거나 전원 Task·마이그레이션이 끝나지 않았으면 409 `vm_busy`로, 라이브 복원 중이면 409 `vm_restoring`으로, 디스크가 없으면 409 `no_disks`로, 만드는 중인 볼륨이 있으면 409 `volume_not_ready`로 읽기 세션을 거절해야 한다(SHALL).

#### Scenario: 켜지는 중인 VM

- **WHEN** 켜기 Task가 끝나지 않은 VM에 읽기 세션을 연다
- **THEN** 409 `vm_busy`다

#### Scenario: 디스크가 없는 VM

- **WHEN** 디스크가 없는 VM `empty`에 읽기 세션을 연다
- **THEN** 409 `no_disks`이고 문구는 `VM "empty" has no disks to back up`이다

#### Scenario: 받은 뒤 상태가 바뀌었다

- **GIVEN** 세션이 앞 Task를 기다리는 동안 VM이 켜지기 시작했다
- **WHEN** 세션 Task의 차례가 된다
- **THEN** 디스크를 열지 않고 세션이 `failed`가 된다

### Requirement: 세션은 디스크를 열 수 있는 노드에서 돈다

API는 읽기 세션을 VM이 놓인 노드에, 놓인 노드가 없는 VM의 읽기 세션과 복원 세션은 디스크의 풀을 모두 쓸 수 있는 온라인 노드(노드 로컬 볼륨이면 그 볼륨이 있는 노드) 가운데 이름이 앞선 것에 맡겨야 한다(SHALL).

#### Scenario: 놓인 노드가 꺼져 있다

- **WHEN** 놓인 노드가 오프라인인 VM에 읽기 세션을 연다
- **THEN** 409 `node_offline`이다

#### Scenario: 열 수 있는 노드가 없다

- **GIVEN** 볼륨 `spare`가 오프라인 노드의 로컬 풀에 있다
- **WHEN** `spare`의 복원 세션을 연다
- **THEN** 409 `no_node`이고 문구는 `no online node can open volume "spare"`다

### Requirement: 열린 세션은 같은 VM·볼륨의 다른 작업을 기다리게 한다

세션 노드는 읽기 세션이 닫힐 때까지 그 VM의 줄에, 복원 세션이 닫힐 때까지 그 볼륨(쓰는 VM이 있으면 그 VM)의 줄에 자기에게 맡겨진 다음 Task를 시작하지 않아야 한다(SHALL).

#### Scenario: 세션 뒤의 스냅샷

- **GIVEN** 켜진 VM `web`의 읽기 세션이 `ready`다
- **WHEN** `web`의 스냅샷을 만든다
- **THEN** 409가 아니라 202로 받고, 스냅샷 Task는 세션이 닫힐 때까지 `pending`으로 기다린다

#### Scenario: 같은 VM의 둘째 세션

- **GIVEN** 켜진 VM `web`의 세션 `s1`이 `ready`다
- **WHEN** `web`의 세션 `s2`를 연다
- **THEN** 202이고, `s1`이 닫힐 때까지 `s2`의 `state`는 `starting`이며 `s2`의 데이터 요청은 409 `session_not_ready`다

#### Scenario: 꺼진 VM이 쓰는 볼륨의 복원 세션

- **GIVEN** 꺼진 VM `web`이 쓰는 볼륨 `root`의 복원 세션이 열려 있다
- **WHEN** 같은 노드에 `web`의 백업 Task가 생긴다
- **THEN** 백업 Task는 복원 세션이 닫힌 뒤에 시작한다

### Requirement: 리스는 60초에서 3600초 사이다

API는 `lease_s`가 없으면 600초로 하고, 60~3600을 벗어난 값은 400으로 거절해야 한다(SHALL).

#### Scenario: 너무 짧은 리스

- **WHEN** `{"lease_s": 5}`로 읽기 세션을 연다
- **THEN** 400이고 문구는 `lease_s 5 is out of range (60..=3600)`이다

#### Scenario: 경계

- **WHEN** `lease_s`를 60이나 3600으로 준다
- **THEN** 받는다

### Requirement: 리스 동안 요청이 없으면 세션을 닫는다

세션 노드는 도는 데이터 요청이 없는 채 마지막 요청(없었으면 `ready`가 된 때)에서 `lease_s`가 지나면 세션을 체크포인트 없이 닫고 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 만료

- **GIVEN** `lease_s`가 60인 세션이 `ready`다
- **WHEN** 60초 넘게 데이터 요청이 없다
- **THEN** 상태는 `failed`이고 `error`는 `the lease expired: no request for 60 s; no checkpoint was kept`다
- **AND** 노드의 세션 등록부에서 빠진다

#### Scenario: 리스를 늘린다

- **WHEN** `POST /backup-data/{id}/keepalive`를 부르거나, 세션 정보·구역·읽기·쓰기 요청을 보낸다
- **THEN** 리스를 그때부터 다시 센다. `keepalive`의 답은 204다

#### Scenario: 오래 걸리는 읽기

- **WHEN** 읽기 하나가 리스보다 오래 돈다
- **THEN** 도는 동안은 만료되지 않고, 끝난 때부터 리스를 센다

#### Scenario: 줄에서 기다린다

- **GIVEN** 같은 VM의 백업이 돌아 세션 Task가 기다린다
- **WHEN** 30분 뒤 차례가 된다
- **THEN** 리스는 디스크를 다 열어 `ready`가 된 때부터 세므로 만료되지 않는다

### Requirement: 세션은 24시간을 넘지 않는다

세션 노드는 세션 Task가 시작한 지 24시간이 되면 도는 요청이 있어도 세션을 체크포인트 없이 닫고 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 하루를 넘긴 세션

- **WHEN** 리스를 계속 늘려 온 세션이 시작한 지 24시간이 된다
- **THEN** 상태는 `failed`이고 `error`는 `the session reached its maximum length of 24 h; no checkpoint was kept`다

### Requirement: 켜진 VM은 모든 디스크를 한 시점으로 고정해 읽는다

세션 노드는 켜진 VM의 읽기 세션에서 모든 디스크를 같은 시점으로 고정해 읽기 전용으로 내보내고, 그 뒤의 게스트 쓰기가 읽는 내용을 바꾸지 않게 해야 한다(SHALL).

#### Scenario: 읽는 동안 게스트가 쓴다

- **GIVEN** 디스크가 둘인 켜진 VM의 세션이 `ready`다
- **WHEN** 게스트가 두 디스크에 쓰고 나서 그 자리를 읽는다
- **THEN** 세션을 연 때의 내용이 온다

#### Scenario: 얼리지 않는 세션

- **WHEN** `{"quiesce": false}`로 열거나 VM에 게스트 에이전트 설정이 없다
- **THEN** 게스트 파일 시스템을 얼리지 않고 시점을 잡는다

#### Scenario: 얼리지 못했다

- **GIVEN** 게스트 에이전트 설정이 있는 VM이다
- **WHEN** `quiesce`를 빼고(기본 `true`) 연 세션에서 게스트가 얼리기에 답하지 않는다
- **THEN** 세션은 열리고 세션 정보의 `warning`에 까닭이 있다

### Requirement: 시점을 지키지 못하면 읽기가 실패한다

API는 VM이 꺼졌거나 옛 블록 사본의 공간이 모자라 고정한 시점을 더 읽을 수 없으면 섞인 내용을 주지 않고 503 `disk_unavailable`로 답해야 한다(SHALL).

#### Scenario: 사본을 둘 공간이 모자란다

- **GIVEN** 읽는 동안 옛 블록 사본을 두는 곳의 남은 공간이 최소값보다 적어졌다
- **WHEN** 디스크를 읽는다
- **THEN** 503 `disk_unavailable`이고 게스트의 쓰기는 실패하지 않는다
- **AND** 노드가 이것을 알아채(1초마다 본다) 내보내기를 뗀 뒤에 세션을 끝내면 `commit`이어도 `failed`이고 체크포인트가 남지 않는다

#### Scenario: 열 때 공간이 모자란다

- **WHEN** 켜진 VM의 세션 Task가 시점을 고정하려는데 옛 블록 사본을 둘 공간이 시작에 드는 최소값보다 적다
- **THEN** 디스크를 내주지 않고 `failed`가 되며 `error`는 `cannot freeze the disks:`로 시작한다
- **AND** 새 비트맵이 남지 않고 게스트는 그대로 돈다

#### Scenario: 읽는 중에 VM을 껐다

- **WHEN** 켜진 VM의 세션을 읽는 중에 VM을 끈다
- **THEN** 읽기는 503 `disk_unavailable`이고, 세션은 끝내기·abort·만료 가운데 무엇으로 닫혀도 `failed`다

### Requirement: 꺼진 VM은 전체만 읽고 체크포인트를 남기지 않는다

세션 노드는 꺼진 VM의 디스크를 읽기 전용으로 열고, `since`가 있어도 전체 세션으로 하며, `commit`해도 체크포인트를 남기지 않아야 한다(SHALL).

#### Scenario: 꺼진 VM의 증분 요청

- **GIVEN** VM `web`이 꺼져 있다
- **WHEN** 앞 체크포인트를 `since`로 주어 세션을 연다
- **THEN** 세션 정보의 `incremental`은 `false`, `full_reason`은 `the VM is stopped; this backup is full`이고 `checkpoint`가 없다
- **AND** `commit`으로 끝내면 `committed`이고 제어 평면의 답에도 `checkpoint`가 없다

### Requirement: 체크포인트가 모든 디스크에 온전할 때만 증분이다

세션 노드는 `since`가 가리키는 체크포인트의 비트맵이 켜진 VM의 모든 디스크에 깨지지 않은 채 있을 때만 증분 세션으로 하고, 아니면 실패하지 않고 전체 세션으로 하며 까닭을 `full_reason`에 적어야 한다(SHALL).

#### Scenario: 살아 있는 체크포인트

- **GIVEN** 세션 `s1`을 `commit`했다
- **WHEN** `{"since": "<s1>"}`로 연다
- **THEN** 세션 정보의 `incremental`은 `true`, `since`는 `s1`이다

#### Scenario: 없어진 체크포인트

- **GIVEN** `s1`에서 이은 세션 `s2`를 `commit`했다
- **WHEN** 다시 `{"since": "<s1>"}`로 연다
- **THEN** `incremental`은 `false`이고 `full_reason`은 `checkpoint <s1> is gone`으로 시작한다

#### Scenario: CephFS 디스크를 꺼진 채 늘렸다

- **GIVEN** 읽기 세션 `s1`을 `commit`한 뒤 VM을 끄고 CephFS의 qcow2 디스크 크기를 늘렸다
- **WHEN** VM을 다시 켜고 `since`에 `s1`을 주어 읽기 세션을 연다
- **THEN** 크기를 바꾸기 전에 파일 드라이버가 `opl-ext-` 비트맵을 지웠으므로 `incremental`은 false다

#### Scenario: 디스크를 하나 붙였다

- **WHEN** `s1` 뒤에 실행 중 디스크를 붙이고 `since`를 `s1`로 연다
- **THEN** 새 디스크에 비트맵이 없어 모든 디스크를 전체로 읽는다

#### Scenario: VM을 껐다 켰다

- **GIVEN** 세션 `s1`을 `commit`한 VM을 정상으로 껐다가 다시 켰다
- **WHEN** `since`를 `s1`로 연다
- **THEN** 디스크가 모두 qcow2이면 증분이다
- **AND** raw 디스크가 하나라도 있으면 그 비트맵은 이미지에 저장되지 않아 전체다

### Requirement: 성공으로 끝낸 켜진 VM의 세션만 체크포인트를 남긴다

세션 노드는 켜진 VM의 읽기 세션이 `commit`으로 닫히면 세션을 연 시점부터 바뀐 곳을 따라가는 비트맵 `opl-ext-<세션 id>`를 모든 디스크에 남기고 이어 받은 `since`의 비트맵을 지우며, VM이 켜진 채 그 밖으로 닫히면 새 비트맵을 지우고 `since`의 비트맵을 남겨야 한다(SHALL).

#### Scenario: commit

- **GIVEN** 켜진 VM의 전체 세션이 `ready`다
- **WHEN** `{"commit": true}`로 끝낸다
- **THEN** 상태는 `committed`이고 `checkpoint`는 세션 id다

#### Scenario: 이어 받은 세션의 commit

- **WHEN** `since`가 `s1`인 증분 세션 `s2`를 `commit`한다
- **THEN** 체크포인트 `s1`은 없어지고 `s2`가 다음 시작점이다

#### Scenario: abort

- **WHEN** 증분 세션을 abort하거나 만료되게 둔다
- **THEN** `checkpoint`가 없고, 같은 `since`로 다시 연 세션은 증분이다

### Requirement: 바깥 체크포인트와 안쪽 백업의 비트맵은 서로 지우지 않는다

노드는 체크포인트의 비트맵을 안쪽 백업의 비트맵으로 보지 않아, 안쪽 백업이 체크포인트를 지우지 않고 세션이 안쪽 백업의 비트맵을 지우지 않게 해야 한다(SHALL).

#### Scenario: 두 사슬

- **GIVEN** VM `web`에 체크포인트 `s1`과 안쪽 백업 `b1`의 비트맵이 있다
- **WHEN** 안쪽 증분 백업 `b2`를 만들고, 이어서 `since`를 `s1`로 세션을 연다
- **THEN** `b2`는 `b1` 뒤의 증분이고 세션도 증분이다

### Requirement: 데이터 평면은 세션 노드에서 티켓으로만 연다

API는 `/backup-data/{id}` 아래의 요청을 로그인이나 API 토큰이 아니라 헤더 `X-Backup-Ticket`으로 확인하고, 티켓이 없거나 틀리면 세션이 없는 것과 같은 404 `session_not_found`로 답해야 한다(SHALL).

#### Scenario: 틀린 티켓

- **WHEN** `ready`인 세션에 틀린 티켓으로 `GET /backup-data/{id}`를 부른다
- **THEN** 404 `session_not_found`다. 티켓을 뺀 요청과 없는 세션 id도 답이 같다

#### Scenario: 맞는 티켓

- **WHEN** 맞는 티켓으로 `GET /backup-data/{id}`를 부른다
- **THEN** 200이고 `mode`, `state`, `incremental`, 디스크마다의 `index`·`volume`·`volume_id`·`size`와 `expires_in_s`가 있다

#### Scenario: 다른 노드로 왔다

- **WHEN** 맞는 티켓으로 세션 노드가 아닌 노드에 부른다
- **THEN** 421 `wrong_node`이고 `details.data_url`이 세션 노드의 주소다

#### Scenario: 여는 중의 세션 정보

- **GIVEN** 세션 Task가 시작해 디스크를 여는 중이다
- **WHEN** 맞는 티켓으로 `GET /backup-data/{id}`를 부른다
- **THEN** 200이고 `state`는 `starting`, `disks`는 빈 목록이다
- **AND** Task가 아직 줄에서 기다리면 같은 요청이 409 `session_not_ready`다

### Requirement: 디스크의 통로는 노드 안에만 있다

세션 노드는 디스크를 노드 안의 유닉스 소켓으로만 내보내고, 바깥에는 TLS로 받는 API의 데이터 평면으로만 내용을 주어야 한다(SHALL).

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM의 세션이 디스크를 연다
- **THEN** 디스크마다 `qemu-nbd`가 유닉스 소켓 하나로 읽기 전용으로 내보내고 TCP 포트를 열지 않는다. 소켓 디렉터리는 권한 0700으로 만든다

#### Scenario: 켜진 VM

- **WHEN** 켜진 VM의 세션이 디스크를 연다
- **THEN** QEMU가 VM 디렉터리의 `backup.sock`으로 내보내고, 세션이 닫히면 소켓이 없어진다

### Requirement: 암호화 디스크는 풀어서 주고받는다

세션 노드는 암호화 볼륨을 꺼진 VM과 복원 세션에서는 자기가 푼 키로 열고 켜진 VM에서는 QEMU가 이미 푼 디스크에서 내보내, 티켓을 가진 클라이언트가 암호화하지 않은 내용을 읽고 쓰게 해야 한다(SHALL).

#### Scenario: 꺼진 암호화 VM

- **WHEN** 암호화 디스크가 있는 꺼진 VM의 세션에서 디스크를 읽는다
- **THEN** 게스트가 보는 평문이 온다

#### Scenario: 켜진 암호화 VM

- **WHEN** 암호화 디스크가 있는 켜진 VM의 세션에서 디스크를 읽는다
- **THEN** 볼륨의 키를 다시 풀지 않고, 게스트가 보는 평문이 온다

#### Scenario: 암호화 볼륨에 복원한다

- **WHEN** 암호화 볼륨의 복원 세션에 평문을 쓴다
- **THEN** 볼륨에는 암호화돼 놓인다

#### Scenario: 키를 풀지 못한다

- **GIVEN** 꺼진 VM의 읽기 세션이나 복원 세션이다
- **WHEN** 세션 노드가 볼륨의 키를 풀지 못한다
- **THEN** 세션은 디스크를 내주지 않고 `failed`가 된다

### Requirement: 구역 질의는 한 번에 1 GiB까지 답한다

API는 `GET /backup-data/{id}/disks/{disk}/extents`에서 `kind=allocated`면 0이 아닐 수 있는 구역을, `kind=changed`면 체크포인트 뒤 바뀐 구역을 차례대로 붙은 것은 합쳐 주고, 묻는 길이는 1 GiB로 자르며 디스크가 남으면 `next`에 이어 물을 자리를 주어야 한다(SHALL).

#### Scenario: 바뀐 구역

- **GIVEN** 체크포인트 뒤 `root`의 0과 1 MiB 자리에서 64 KiB씩 바뀌었다
- **WHEN** 증분 세션에 `kind=changed`로 묻는다
- **THEN** `extents`는 `{0, 65536}`과 `{1048576, 65536}`이고 `next`가 없다

#### Scenario: 나눠 묻는다

- **WHEN** 2 MiB 디스크에 `offset=0&length=1048576`으로 묻는다
- **THEN** 앞 1 MiB 안의 구역만 오고 `next`는 1048576이다

#### Scenario: 전체 세션에 바뀐 구역을 묻는다

- **WHEN** 전체 세션에 `kind=changed`로 묻는다
- **THEN** 409 `not_incremental`이다

#### Scenario: 디스크 끝 밖을 묻는다

- **WHEN** 2 MiB 디스크에 `offset=2097152`로 묻는다
- **THEN** 오류가 아니라 200이고 `extents`는 빈 목록이며 `next`가 없다

### Requirement: 읽기는 Range로 한 번에 64 MiB까지다

API는 `GET /backup-data/{id}/disks/{disk}`에 `Range: bytes=a-b` 하나를 요구해 206과 `Content-Range`로 그 바이트를 주고, 없거나 시작이 디스크 밖이면 416 `range_not_satisfiable`로, 디스크 끝까지 자른 길이가 64 MiB를 넘으면 400 `range_too_large`로 거절해야 한다(SHALL).

#### Scenario: 일부 읽기

- **WHEN** 2 MiB 디스크에 `bytes=1000-70999`로 읽는다
- **THEN** 206이고 `Content-Range`는 `bytes 1000-70999/2097152`이며 본문은 그 70000바이트다

#### Scenario: Range가 없거나 밖이다

- **WHEN** `Range` 없이, 또는 1 MiB 디스크에 `bytes=1048576-`으로 읽는다
- **THEN** 416 `range_not_satisfiable`이다. `bytes=-10`과 여러 범위도 받지 않는다

#### Scenario: 끝이 디스크를 넘는 범위

- **WHEN** 1000바이트 디스크에 `bytes=900-5000`이나 `bytes=900-`으로 읽는다
- **THEN** 디스크 끝까지로 잘라 206으로 100바이트를 준다

#### Scenario: 너무 큰 범위

- **WHEN** 1 GiB 디스크에 `bytes=0-`으로 읽는다
- **THEN** 400 `range_too_large`다

#### Scenario: 없는 디스크

- **WHEN** 디스크가 둘인 세션의 디스크 5를 묻는다
- **THEN** 404다

### Requirement: 세션은 자기 방향으로만 읽고 쓴다

API는 읽기 세션에 쓰기를 409 `read_only_session`으로, 복원 세션에서 읽기와 구역 질의를 409 `write_only_session`으로 거절해야 한다(SHALL).

#### Scenario: 읽기 세션에 쓴다

- **WHEN** 읽기 세션에 `PUT /backup-data/{id}/disks/0`을 보낸다
- **THEN** 409 `read_only_session`이고 디스크는 바뀌지 않는다

#### Scenario: 복원 세션에서 읽는다

- **WHEN** 복원 세션에서 `bytes=0-9`를 읽는다
- **THEN** 409 `write_only_session`이다

### Requirement: 켜진 VM이 쓰는 볼륨에는 복원 세션을 열지 않는다

API와 세션 Task는 볼륨을 쓰는 VM 가운데 꺼져 있지 않은 것이 있으면 복원 세션을 열지 않아야 한다(SHALL).

#### Scenario: 켜진 VM의 디스크

- **GIVEN** 켜진 VM `web`이 볼륨 `root`를 쓴다
- **WHEN** `POST /volumes/root/restore-sessions`를 부른다
- **THEN** 409 `volume_in_use`다

#### Scenario: 붙지 않은 볼륨

- **WHEN** 어느 VM도 쓰지 않는 볼륨 `spare`의 복원 세션을 연다
- **THEN** 202이고 세션 정보의 `mode`는 `write`, 디스크는 `spare` 하나다

#### Scenario: 받은 뒤 켜졌다

- **GIVEN** 세션을 받은 뒤 그 볼륨을 쓰는 VM이 켜졌다
- **WHEN** 세션 Task가 시작한다
- **THEN** 볼륨을 열지 않고 `failed`가 된다

#### Scenario: 꺼진 VM이나 볼륨에 도구를 넣고 있다

- **WHEN** 사용 VM의 `vm-template-tools` 또는 볼륨 대상의 도구 설치를 포함한 `volume-download`가 끝나기 전에 그 볼륨으로 복원 세션을 연다
- **THEN** 앞의 경우 409 `vm_busy`, 뒤의 경우 409 `volume_in_use`다

### Requirement: 쓰기와 0 쓰기는 볼륨 안에서만 된다

API는 `PUT /backup-data/{id}/disks/{disk}`에서 `Content-Range`와 본문 길이가 같고 64 MiB를 넘지 않는 쓰기만, `POST /backup-data/{id}/disks/{disk}/zero`에서 볼륨 안의 범위만 받아 204로 답하고, 볼륨 끝을 넘으면 416 `range_not_satisfiable`로 거절해야 한다(SHALL).

#### Scenario: 쓰고 0으로 만든다

- **GIVEN** 1 MiB 볼륨이 `0xaa`로 차 있다
- **WHEN** `Content-Range: bytes 4096-4099/*`로 4바이트를 쓰고 `{"offset": 0, "length": 4096}`을 0으로 만든 뒤 `commit`한다
- **THEN** 앞 4096바이트는 0, 다음 4바이트는 쓴 값이고 나머지는 `0xaa` 그대로다

#### Scenario: 길이가 맞지 않는다

- **WHEN** `Content-Range: bytes 0-9/*`로 3바이트를 보내거나 `Content-Range`를 뺀다
- **THEN** 400이고 볼륨은 바뀌지 않는다

#### Scenario: 너무 큰 쓰기

- **WHEN** `Content-Range`가 64 MiB를 넘는다
- **THEN** 400 `range_too_large`다. 0 쓰기에는 길이 한도가 없다

#### Scenario: 볼륨에 쓰지 못했다

- **WHEN** 볼륨 쓰기나 0 쓰기가 실패한다
- **THEN** 503 `disk_unavailable`이고 세션은 `ready`로 남으며, 다음 쓰기는 볼륨에 새 연결을 연다

### Requirement: 복원 세션은 쓴 것을 되돌리지 않는다

세션 노드는 복원 세션의 쓰기를 연결 하나로 차례로 볼륨에 바로 쓰고, `commit`이면 내려 쓰기(flush)를 한 뒤 닫으며, `commit`이 아니면 내려 쓰기 없이 닫고 이미 쓴 것을 되돌리지 않아야 한다(SHALL).

#### Scenario: 복원을 그만둔다

- **GIVEN** 볼륨의 앞 절반을 썼다
- **WHEN** 세션을 abort한다
- **THEN** 상태는 `aborted`이고 볼륨에는 쓴 앞 절반이 남을 수 있다

#### Scenario: 내려 쓰지 못한다

- **WHEN** `commit`의 내려 쓰기가 실패한다
- **THEN** 상태는 `failed`이고 `error`는 `cannot flush volume`으로 시작한다

### Requirement: 끝내기는 접수하고 세션 Task가 닫는다

API는 `POST /backup-data/{id}/finish`에 202로 답하고, 디스크를 여는 중이면 409 `session_not_ready`로, 이미 닫힌 세션이면 409 `session_closed`로 답하며, 세션 노드는 먼저 온 닫기만 따라야 한다(SHALL).

#### Scenario: 성공으로 끝낸다

- **WHEN** `ready`인 세션에 `{"commit": true}`로 끝내기를 부른다
- **THEN** 202이고, 도는 데이터 요청을 30초까지 기다린 뒤 닫혀 상태가 `committed`가 된다

#### Scenario: commit 없이 끝낸다

- **WHEN** `{"commit": false}`로 끝낸다
- **THEN** 상태는 `aborted`이고 `error`는 `finished without commit; no checkpoint was kept`다

#### Scenario: 여는 중이다

- **WHEN** 세션이 `starting`일 때 끝내기나 읽기를 부른다
- **THEN** 409 `session_not_ready`다

#### Scenario: 닫힌 뒤

- **WHEN** 끝난 세션에 데이터 요청을 보낸다
- **THEN** 409 `session_closed`다
- **AND** 아직 닫는 중(`closing`)이면 끝내기는 202로 받지만 세션 노드에 먼저 닿은 닫기를 따르므로, `{"commit": true}`여도 앞선 abort대로 `aborted`가 된다

### Requirement: 어느 노드에서든 세션을 abort할 수 있다

API는 `DELETE /backup-sessions/{id}`에 204로 답하고, 세션 노드는 `ready`인 세션을 1초쯤 안에 닫기 시작해 도는 요청을 30초까지 기다린 뒤 체크포인트 없이 닫아야 한다(SHALL).

#### Scenario: 열린 세션

- **WHEN** 세션 노드가 아닌 노드에 abort를 부른다
- **THEN** 204이고 Task 레이블 `backup-api.close`가 `abort`가 되며, 세션 노드가 그것을 보고 닫아 `aborted`가 된다
- **AND** `error`는 `aborted by the client; no checkpoint was kept`다

#### Scenario: 이미 끝난 세션

- **WHEN** `committed`인 세션을 abort한다
- **THEN** 204이고 상태는 바뀌지 않는다

#### Scenario: 기다리거나 여는 중인 세션

- **GIVEN** 세션 Task가 줄에서 기다리거나 디스크를 여는 중이다
- **WHEN** 세션을 abort한다
- **THEN** 204이고, 차례가 와 디스크를 다 연 뒤에 닫혀 `aborted`가 되며 `since`의 체크포인트는 남는다

### Requirement: 세션은 연 사용자에게만 보인다

API는 `GET /backup-sessions`에서 자기가 연 세션만 새것부터 주고, 남의 세션의 `GET /backup-sessions/{id}`와 abort는 루트 `cluster.admin`이 아니면 404 `session_not_found`로 답해야 한다(SHALL).

#### Scenario: 다른 사용자

- **GIVEN** 관리자가 연 세션이 있다
- **WHEN** `operator` 역할의 사용자가 그 세션을 읽고 목록을 본다
- **THEN** 읽기는 404이고 목록은 비어 있다

#### Scenario: 모든 세션

- **WHEN** `GET /backup-sessions?all=true`를 부른다
- **THEN** 루트 `cluster.admin`이면 모든 세션을, 아니면 403 `forbidden`을 받는다
- **AND** `target=<VM이나 볼륨 id>`를 더하면 그 대상의 세션만 온다

### Requirement: 세션 상태는 Task에서 셈한다

API는 세션 상태를 Task에서 셈해, 디스크를 열기 전이면 `starting`, 열었으면 `ready`, 닫는 중이면 `closing`, 성공으로 끝났으면 `committed`, 체크포인트 없이 닫혔으면 `aborted`, 실패했으면 `failed`로 어느 노드에서나 같게 답해야 한다(SHALL).

#### Scenario: 한 번의 백업

- **WHEN** 세션을 열고, 다 읽고, `commit`한다
- **THEN** 제어 평면의 `state`는 `starting`, `ready`, `closing`을 거쳐 `committed`가 된다

#### Scenario: 디스크를 열지 못했다

- **WHEN** 세션 Task가 디스크를 여는 데 실패한다
- **THEN** `state`는 `failed`이고 `error`에 까닭이 있다

#### Scenario: 세션 노드가 죽었다

- **GIVEN** 세션이 `ready`인 채 세션 노드가 꺼졌다
- **WHEN** 다른 노드에서 그 세션을 보고 abort한다
- **THEN** `state`는 `ready`이고, abort는 204지만 닫을 노드가 없어 상태가 바뀌지 않는다
- **AND** 데몬이 다시 뜨거나, 그 노드가 클러스터에서 빠지거나, HA가 그 VM을 다른 노드로 옮기면 `failed`가 된다

#### Scenario: 보관이 끝난 세션

- **WHEN** 끝난 세션의 Task가 보관 기한이나 개수를 넘어 지워졌다
- **THEN** 목록에서 빠지고 `GET /backup-sessions/{id}`는 404 `session_not_found`다
- **AND** 디스크에 남은 체크포인트는 그 id를 `since`로 주면 그대로 쓰인다

### Requirement: 노드 데몬이 다시 뜨면 세션은 실패로 끝난다

세션 노드는 `orbivisord`가 다시 뜨면 열려 있던 세션을 잇지 않고 Task를 실패로 끝내며, 켜진 VM에 남은 시점 고정과 내보내기를 떼어야 한다(SHALL).

#### Scenario: 읽는 중에 다시 떴다

- **GIVEN** 켜진 VM `web`의 세션이 `ready`다
- **WHEN** 세션 노드의 `orbivisord`가 다시 뜬다
- **THEN** 상태는 `failed`이고 `error`는 `interrupted: orbivisord restarted while the task was running`이다
- **AND** `web`은 계속 돌고, 다시 붙을 때 남은 내보내기와 옛 블록 사본이 없어진다

### Requirement: 여닫은 것만 감사에 남는다

API는 세션 열기·abort·끝내기를 감사에 적고, 형식이 맞는 리스 늘리기·쓰기·0 쓰기 요청과 데이터 읽기는 적지 않아야 한다(SHALL).

#### Scenario: 증분 세션 열기

- **WHEN** `since`를 주어 VM `web`의 세션을 연다
- **THEN** 감사 설명은 `backup-session open web since <since>`다. 복원 세션은 `restore-session open <볼륨>`, abort는 `backup-session abort <세션 id>`다

#### Scenario: 데이터 요청

- **WHEN** 티켓으로 디스크를 읽거나 `PUT`·`zero`·`keepalive`를 부른다
- **THEN** 감사 줄이 남지 않는다
- **AND** `PUT`·`zero`·`keepalive`의 세션 id가 UUID가 아니거나 `zero`의 본문이 형식에 맞지 않으면 그 요청은 감사에 남는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 기능을 알 때만 세션을 연다 | `crates/orbivisor-api/src/backup_api.rs::open_backup_session` `crates/orbivisor-api/src/backup_api.rs::open_restore_session` `crates/orbivisor-api/src/backup_api.rs::check_volume_free` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/ft_api.rs::check_op` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-types/src/ft.rs::ft_allows` `crates/orbivisor-api/src/ft_api.rs::touches` `crates/orbivisor-api/src/tasks/ft_protect.rs::held` | `crates/orbivisor-api/tests/backup_api.rs::sessions_need_the_feature_on_every_node` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 읽기는 VM의 백업 권한, 복원은 볼륨의 할당 권한이 든다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz_routes.rs::check` | — | 코드 |
| 세션 열기는 Task를 만들고 티켓을 그 답에만 준다 | `crates/orbivisor-api/src/backup_api.rs::open_backup_session` `crates/orbivisor-api/src/backup_api.rs::view_of` `crates/orbivisor-types/src/backup_api.rs::ticket_digest` `crates/orbivisor-types/src/backup_api.rs::OpenBackupSession` `web/src/i18n/ko.json` `web/src/audit/i18n/ko.json` `crates/orbivisor-api/src/containers.rs::refuse` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | — | 코드 |
| 자리 잡은 VM의 준비된 디스크만 읽는다 | `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/backups.rs::vm_disks` `crates/orbivisor-api/src/tasks/backup_api.rs::open_read` | — | 코드 |
| 세션은 디스크를 열 수 있는 노드에서 돈다 | `crates/orbivisor-api/src/backup_api.rs::choose_node` | — | 코드 |
| 열린 세션은 같은 VM·볼륨의 다른 작업을 기다리게 한다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/backup_api.rs::data_session` | — | 코드 |
| 리스는 60초에서 3600초 사이다 | `crates/orbivisor-types/src/backup_api.rs::lease` | `crates/orbivisor-types/src/backup_api.rs::leases_have_bounds` `crates/orbivisor-api/tests/backup_api.rs::leases_expire_and_others_cannot_see_sessions` | 시험 |
| 리스 동안 요청이 없으면 세션을 닫는다 | `crates/orbivisor-api/src/backup_api.rs::ApiSession` `crates/orbivisor-api/src/backup_api.rs::Busy` `crates/orbivisor-api/src/tasks/backup_api.rs::wait` | `crates/orbivisor-api/tests/backup_api.rs::leases_expire_and_others_cannot_see_sessions` | 시험 |
| 세션은 24시간을 넘지 않는다 | `crates/orbivisor-types/src/backup_api.rs::SESSION_MAX_S` `crates/orbivisor-api/src/tasks/backup_api.rs::wait` | — | 코드 |
| 켜진 VM은 모든 디스크를 한 시점으로 고정해 읽는다 | `crates/orbivisor-api/src/tasks/backup_api.rs::open_read` `crates/orbivisor-driver/src/qemu/store_backup.rs::open_exports` | `crates/orbivisor-driver/tests/qemu_fleece.rs::fleecing_exports_the_point_in_time_with_the_parent_bitmap` | 시험 |
| 시점을 지키지 못하면 읽기가 실패한다 | `crates/orbivisor-api/src/backup_api.rs::nbd_failed` `crates/orbivisor-driver/src/qemu/store_backup.rs::spawn_guard` `crates/orbivisor-driver/src/qemu/store_backup.rs::begin_store_read` `crates/orbivisor-driver/src/qemu/store_backup.rs::check_reserve` `crates/orbivisor-api/src/tasks/backup_api.rs::close` | `crates/orbivisor-driver/tests/qemu_fleece.rs::the_fleece_guard_stops_the_read_and_the_guest_keeps_writing` `crates/orbivisor-driver/tests/qemu_fleece.rs::a_full_fleece_breaks_the_read_not_the_guest` | 시험 |
| 꺼진 VM은 전체만 읽고 체크포인트를 남기지 않는다 | `crates/orbivisor-api/src/tasks/backup_api.rs::open_read` `crates/orbivisor-driver/src/storage.rs::nbd_source` | — | 코드 |
| 체크포인트가 모든 디스크에 온전할 때만 증분이다 | `crates/orbivisor-api/src/tasks/backup_api.rs::open_read` `crates/orbivisor-driver/src/qemu.rs::bitmap_add` `crates/orbivisor-driver/src/storage/storages.rs::Kind::of` `crates/orbivisor-driver/src/storage.rs::resize_volume` `crates/orbivisor-driver/src/storage.rs::remove_backup_bitmaps` | `crates/orbivisor-api/tests/backup_api.rs::full_then_incremental_backup_session` | 시험 |
| 성공으로 끝낸 켜진 VM의 세션만 체크포인트를 남긴다 | `crates/orbivisor-api/src/tasks/backup_api.rs::run` `crates/orbivisor-driver/src/qemu/store_backup.rs::end_store_read` | `crates/orbivisor-api/tests/backup_api.rs::full_then_incremental_backup_session` | 시험 |
| 바깥 체크포인트와 안쪽 백업의 비트맵은 서로 지우지 않는다 | `crates/orbivisor-types/src/backup_api.rs::checkpoint_bitmap` `crates/orbivisor-types/src/backup.rs::is_backup_bitmap` `crates/orbivisor-driver/src/qemu.rs::remove_bitmaps` `crates/orbivisor-driver/src/storage.rs::set_backup_bitmap` `crates/orbivisor-driver/src/qemu/store_backup.rs::end_store_read` | — | 코드 |
| 데이터 평면은 세션 노드에서 티켓으로만 연다 | `crates/orbivisor-api/src/backup_api.rs::data_session` `crates/orbivisor-types/src/backup_api.rs::ticket_matches` | `crates/orbivisor-api/tests/backup_api.rs::full_then_incremental_backup_session` `crates/orbivisor-api/tests/backup_api.rs::data_requests_on_another_node_are_redirected` | 시험 |
| 디스크의 통로는 노드 안에만 있다 | `crates/orbivisor-driver/src/storage.rs::nbd_source` `crates/orbivisor-driver/src/storage.rs::nbd_target` `crates/orbivisor-driver/src/storage.rs::spawn_qemu_nbd` `crates/orbivisor-driver/src/qemu/store_backup.rs::open_exports` `crates/orbivisor-peer/src/tls.rs::TlsListener` | — | 코드 |
| 암호화 디스크는 풀어서 주고받는다 | `crates/orbivisor-api/src/tasks/backup_api.rs::open_read` `crates/orbivisor-api/src/tasks/backup_api.rs::open_write` `crates/orbivisor-driver/src/qemu/store_backup.rs::open_exports` `crates/orbivisor-driver/src/storage.rs::nbd_target_args` | — | 코드 |
| 구역 질의는 한 번에 1 GiB까지 답한다 | `crates/orbivisor-api/src/backup_api.rs::data_extents` `crates/orbivisor-types/src/backup_api.rs::clip_extents` | `crates/orbivisor-api/tests/backup_api.rs::full_then_incremental_backup_session` `crates/orbivisor-types/src/backup_api.rs::extents_clip_and_merge` | 시험 |
| 읽기는 Range로 한 번에 64 MiB까지다 | `crates/orbivisor-api/src/backup_api.rs::data_read` `crates/orbivisor-types/src/backup_api.rs::parse_range` | `crates/orbivisor-api/tests/backup_api.rs::full_then_incremental_backup_session` `crates/orbivisor-types/src/backup_api.rs::ranges_parse_and_clip` | 시험 |
| 세션은 자기 방향으로만 읽고 쓴다 | `crates/orbivisor-api/src/backup_api.rs::write_session` `crates/orbivisor-api/src/backup_api.rs::data_read` `crates/orbivisor-api/src/backup_api.rs::data_extents` | `crates/orbivisor-api/tests/backup_api.rs::full_then_incremental_backup_session` `crates/orbivisor-api/tests/backup_api.rs::restore_session_writes_a_stopped_volume` | 시험 |
| 켜진 VM이 쓰는 볼륨에는 복원 세션을 열지 않는다 | `crates/orbivisor-api/src/backup_api.rs::check_volume_free` `crates/orbivisor-api/src/tasks/backup_api.rs::open_write` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` `crates/orbivisor-api/src/volumes.rs::check_not_injecting` `crates/orbivisor-types/src/task.rs::needs_guest_tools_inject` | `crates/orbivisor-api/tests/backup_api.rs::restore_session_writes_a_stopped_volume` | 시험 |
| 쓰기와 0 쓰기는 볼륨 안에서만 된다 | `crates/orbivisor-api/src/backup_api.rs::data_write` `crates/orbivisor-api/src/backup_api.rs::data_zero` `crates/orbivisor-api/src/backup_api.rs::with_writer` | `crates/orbivisor-api/tests/backup_api.rs::restore_session_writes_a_stopped_volume` | 시험 |
| 복원 세션은 쓴 것을 되돌리지 않는다 | `crates/orbivisor-api/src/backup_api.rs::with_writer` `crates/orbivisor-api/src/tasks/backup_api.rs::close` | — | 코드 |
| 끝내기는 접수하고 세션 Task가 닫는다 | `crates/orbivisor-api/src/backup_api.rs::data_finish` `crates/orbivisor-api/src/tasks/backup_api.rs::run` | `crates/orbivisor-api/tests/backup_api.rs::full_then_incremental_backup_session` | 시험 |
| 어느 노드에서든 세션을 abort할 수 있다 | `crates/orbivisor-api/src/backup_api.rs::abort_backup_session` `crates/orbivisor-api/src/tasks/backup_api.rs::wait` `crates/orbivisor-api/src/tasks/backup_api.rs::run` | — | 코드 |
| 세션은 연 사용자에게만 보인다 | `crates/orbivisor-api/src/backup_api.rs::find_session` `crates/orbivisor-api/src/backup_api.rs::list_backup_sessions` | `crates/orbivisor-api/tests/backup_api.rs::leases_expire_and_others_cannot_see_sessions` | 시험 |
| 세션 상태는 Task에서 셈한다 | `crates/orbivisor-api/src/backup_api.rs::state_of` `crates/orbivisor-api/src/backup_api.rs::find_session` `crates/orbivisor-api/src/janitor.rs::decide` `crates/orbivisor-api/src/janitor.rs::expired_tasks` `crates/orbivisor-api/src/ha.rs::finish` | `crates/orbivisor-api/tests/backup_api.rs::full_then_incremental_backup_session` | 시험 |
| 노드 데몬이 다시 뜨면 세션은 실패로 끝난다 | `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-driver/src/qemu.rs::clear_left_fleecing` | — | 코드 |
| 여닫은 것만 감사에 남는다 | `crates/orbivisor-api/src/backup_api.rs::open_backup_session` `crates/orbivisor-api/src/backup_api.rs::data_keepalive` `crates/orbivisor-api/src/backup_api.rs::data_zero` `crates/orbivisor-api/src/audit.rs::layer` | — | 코드 |

## 확인 메모

- **계보**: 계획 194 1부에서 CephFS의 qcow2 파일도 꺼진 채 크기를 늘릴 때 바깥 체크포인트를 지운다.
  계획 113(`docs/superpowers/specs/2026-12-16-plan113-migrate-backup-api-design.md` §4~§6, §11)이 세션·체크포인트·티켓·리스를 정했다. 시점 고정은 계획 68의 fleecing을, 쓰기는
  계획 72의 `qemu-nbd` 쓰기 대상을 쓴다. 설계 §11은 실험실 두 노드에서 실제 QEMU로 복원 → 꺼진 VM 전체 → 켜진 VM 전체 → 증분, 421, 404, abort, 만료를 확인했다고 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/backup-api.md` "체크포인트 규칙", 설계 §4 — `commit`하면 앞 체크포인트를 지워 VM마다 마지막 하나만 유효하다 — `since`로 이어 받은 것만 지운다. `since` 없이, 또는 `since`가 없어져
    전체가 된 세션을 `commit`하면 앞의 다른 체크포인트가 남아 그것으로도 증분이 된다. `crates/orbivisor-driver/src/qemu/store_backup.rs::end_store_read`
  - 같은 문서 "리스와 줄", 설계 §11 — VM의 `freeze_fs`가 켜져 있을 때만 얼린다 — 에이전트 설정이 있기만 하면 얼린다(남은 의문). `crates/orbivisor-api/src/tasks/backup_api.rs::open_read`
  - 같은 절 — 읽는 중에 VM을 끄면 세션을 abort해야 한다 — abort해도 닫기가 켜진 QEMU를 찾지 못해 상태는 `aborted`가 아니라 `failed`다. `crates/orbivisor-api/src/tasks/backup_api.rs::run`
  - 설계 §4 "줄" — 켜기·끄기도 세션이 끝날 때까지 기다린다 — 전원 Task는 줄이 없어 기다리지 않는다(안내서는 끄기를 바로 적었다). `crates/orbivisor-api/src/tasks.rs::queue`
  - 설계 §5 — 티켓은 base64url, 목록은 `?vm=`이고 `cluster.admin`은 모두 봄, 답의 칸은 `vm`, 공간 부족은 503 `fleece_lost`, 구역에 `zero` 칸 — 티켓은 16진, 목록은 `target`(id)과 `all`이고
    관리자도 `all` 없이는 자기 것만, 칸은 `target`, 오류는 `disk_unavailable`이고, `zero` 칸은 없다. `crates/orbivisor-types/src/backup_api.rs::SessionOpened`
  - `crates/orbivisor-api/src/backup_api.rs::abort_backup_session`의 API 설명 — 1초 안에 닫는다 — 1초는 알아채는 간격이고 도는 요청을 30초까지 더 기다린다. 줄에서 기다리거나 디스크를 여는 중이면 차례가 와 디스크를 다 연 뒤에 닫는다.
  - `docs/guide/backup-api.md` "체크포인트 규칙", 설계 §4 — 로컬 디스크를 옮긴 라이브 마이그레이션이면 체크포인트가 없어진다 — 미러하는 디스크의 `opl-` 비트맵을 함께 넘기고, qcow2를 raw로 옮길 때만 지운다(로컬
    복제본을 따라잡는 경우는 `incremental-backups`). `crates/orbivisor-driver/src/qemu.rs::migrated_bitmaps`
  - 같은 두 곳 — 디스크를 늘리면 체크포인트가 없어진다 — 실행 중 늘리기는 깨진 비트맵만 지우고 온전한 체크포인트를 남기며, 세션은 크기가 달라졌는지 보지 않아 늘린 뒤에도 증분으로 연다. 꺼진 채 늘리면 디렉터리·NFS·CephFS
    풀의 qcow2에서 `opl-` 비트맵을 지운다. `crates/orbivisor-driver/src/qemu.rs::block_resize` `crates/orbivisor-driver/src/storage.rs::resize_volume`
  - 같은 두 곳 — 체크포인트가 없어지는 때의 목록 — raw 디스크가 있는 VM을 껐다 켠 때가 빠져 있다. `crates/orbivisor-driver/src/qemu.rs::bitmap_add`
  - 설계 §6, `crates/orbivisor-api/src/tasks/backup_api.rs`의 파일 주석 — 데몬이 다시 뜬 뒤 남은 시점 고정은 다음 `fleece_begin`이나 다른 백업이 치운다 — 데몬이 VM에 다시 붙을 때 바로 치운다.
    `crates/orbivisor-driver/src/qemu.rs::clear_left_fleecing`
- **시험이 없는 시나리오**(코드로만 확인):
  - CephFS의 꺼진 qcow2 크기 변경 뒤 바깥 체크포인트를 잃고 다음 세션이 전체로 열리는 흐름은 코드로 확인했다.
  - 모든 노드가 기능을 알 때만 세션을 연다: 섞인 판에서 복원 세션을 열거나 없는 대상을 찾을 때의 409, 이중화 VM의 읽기와 디스크·보조 사본 쓰기의 `ft_active`. `rolling_upgrade_from_the_previous_build`의 단언은 앞 판이 `backup-api`를 모를 때만 돈다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 읽기 세션의 409는 API 시험이 따로 본다
  - 리스는 60초에서 3600초 사이다: "너무 짧은 리스"의 문구(시험은 400만 본다)
  - 리스 동안 요청이 없으면 세션을 닫는다: "오래 걸리는 읽기", "줄에서 기다린다". 시험은 마지막 사용 시각을 앞당겨 만료를 본다
  - 켜진 VM은 모든 디스크를 한 시점으로 고정해 읽는다: "얼리지 않는 세션", "얼리지 못했다"
  - 시점을 지키지 못하면 읽기가 실패한다: HTTP 503과 세션 상태(드라이버의 읽기 실패와 끝내기 오류만 시험이 본다), "열 때 공간이 모자란다"의 `failed`와 `error`(드라이버 시험은 거절과
    비트맵이 남지 않는 것을 본다), "읽는 중에 VM을 껐다"
  - 체크포인트가 모든 디스크에 온전할 때만 증분이다: "디스크를 하나 붙였다", "VM을 껐다 켰다"(qcow2 쪽은 설계 §11이 실험실에서 봤다고 적었다)
  - 성공으로 끝낸 켜진 VM의 세션만 체크포인트를 남긴다: "abort"의 다음 세션
  - 데이터 평면은 세션 노드에서 티켓으로만 연다: 티켓이 없는 요청, 오류 코드 `session_not_found`, `details.data_url`, "여는 중의 세션 정보"
  - 구역 질의는 한 번에 1 GiB까지 답한다: "디스크 끝 밖을 묻는다"
  - 읽기는 Range로 한 번에 64 MiB까지다: "너무 큰 범위"의 400, "끝이 디스크를 넘는 범위"의 206(자르는 셈만 타입 시험이 본다)
  - 세션은 자기 방향으로만 읽고 쓴다: 오류 코드(시험은 409만 본다)
  - 켜진 VM이 쓰는 볼륨에는 복원 세션을 열지 않는다: "받은 뒤 켜졌다"
  - 쓰기와 0 쓰기는 볼륨 안에서만 된다: 볼륨 끝을 넘는 쓰기, `Content-Range`를 뺀 쓰기, "너무 큰 쓰기", "볼륨에 쓰지 못했다"
  - 끝내기는 접수하고 세션 Task가 닫는다: "commit 없이 끝낸다", "여는 중이다", 닫는 중에 온 끝내기
  - 세션은 연 사용자에게만 보인다: "모든 세션"
  - 세션 상태는 Task에서 셈한다: "한 번의 백업"의 `starting`과 `closing`, "디스크를 열지 못했다", "세션 노드가 죽었다", "보관이 끝난 세션"
- **다루지 않는 것**:
  - 안쪽 백업 만들기·보기·지우기 — `backups`, 안쪽 증분과 비트맵, 비트맵이 마이그레이션·크기 바꾸기·재시작에서 살아남는 규칙 — `incremental-backups`, 백업에서 VM 되살리기 — `backup-restore`,
    청크 저장소 — `backup-stores`. 데몬의 `orbivisord backup-serve`(`crates/orbivisord/src/backup_serve.rs`)는 저장소 백업을 내보내는 것으로 이 API가 쓰지 않는다 — `live-restore`
  - 옛 블록 사본의 공간 문턱(`fleece_reserve_min_mib`, `fleece_min_free_mib`) — `backups`, 사본을 두는 자리 — `disk-encryption`
  - 공유 볼륨의 복원 세션에 드는 VM 권한 — `shared-disks`, 지우는 중인 볼륨의 409 `volume_in_use` — `volumes`
  - API 토큰의 발급·폐기·울타리 — `api-tokens`, 세션 쿠키 — `login-sessions`(백업 세션은 로그인 세션이 아니다), 파일 복원 세션 — `file-restore`
  - Task의 줄을 정하는 규칙·제한 시간·보관 기한과 개수·오프라인 노드의 Task 끝내기·Task를 읽을 권한 — `tasks`, HA가 옮긴 VM의 Task 끝내기 — `ha-recovery`, 감사 줄의 꼴과 조용히 넘기는 요청 — `audit-recording`, 라이브 복원 중의 거절 — `live-restore`
  - `orbivisorctl`에는 이 API의 명령이 없고, 웹에는 세션을 여닫는 화면이 없다(Task와 감사 줄의 이름만 보인다).
  - 예제 클라이언트 `scripts/backup-api-client.py`는 계약을 보이려는 예라 요구사항으로 쓰지 않았다. `state.json`에 마지막 체크포인트를 두고, 증분이 아니거나 디스크 크기가 바뀌었으면 전체로 받는다.
- **실기 미확인**: 상용 백업 제품과의 연동(`docs/guide/backup-api.md` "확인한 것과 아직인 것"). 스펙의 요구사항에는 이 흐름이 없다.
- **확인하지 못한 것**: QEMU 자체의 동작(이미지 잠금, 끝날 때의 비트맵 저장, 늘린 디스크의 비트맵)과 `backup.sock`의 실제 권한은 코드로 확정하지 못했다. 소켓을 만드는 코드는 권한을 따로 정하지 않는다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 공유 디스크가 있는 VM의 읽기 세션 — 대장 `Q-61`. `backup-api-session`을 VM·볼륨 권한으로 읽지 못하는 것 — 대장 `Q-17`·`Q-170`과 뿌리가 같다(`tasks`). 세션을 연 사용자는
    `GET /backup-sessions/{id}`로 상태를 볼 수 있다. Orbivisor 밖에서 꺼진 디스크를 고친 때의 증분 — 대장 `Q-1038`과 같은 한계다(`incremental-backups`).
  - 결함 의심: 세션이 열린 동안 그 디스크를 쓰는 VM을 켤 수 있다. 지금 동작 — 켜기·설정 바꾸기·VM 지우기의 검사는 스냅샷·복제·백업·내보내기 Task만 보고 `backup-api-session`은 보지 않는다. 전원 Task는 줄이 없고,
    열린 세션은 VM의 상태를 다시 보지 않는다. 결과 — 꺼진 VM의 읽기 세션은 이미지 잠금을 끄고 열므로 여러 시점이 섞인 사본이 `committed`로 끝날 수 있다. 복원 세션이 쓰는 중에 켜지면 게스트와 세션이 같은 볼륨에
    쓸 수 있다(복원 쪽은 잠금을 끄지 않아 파일·블록 장치는 QEMU가 막을 수도 있으나 확인하지 못했다). 설정에서 디스크를 떼면 볼륨 지우기는 VM이 아니라 볼륨의 줄에 서서 세션을 기다리지 않는다. 의심하는 까닭 — 같은 꺼진
    디스크를 읽는 `vm-backup`·`vm-export`는 켜기를 409로 막고, 설계 §4는 켜기도 세션을 기다린다고 한다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task`,
    `crates/orbivisor-driver/src/storage.rs::nbd_source_args`, `crates/orbivisor-api/src/vms.rs::act_on_vm`.
  - 결함 의심: 복원 세션이 볼륨의 쓰임을 보지 않는다. 지금 동작 — 쓰는 VM이 꺼졌는지와 지우는 중인지만 본다. 템플릿의 디스크, 연결 복제의 기반, 스냅샷이 있는 볼륨, ISO도 받는다. 연결 복제 VM의 스펙에는 기반의
    이름이 없어 그 VM이 켜져 있어도 받는다. 준비되지 않은 볼륨도 상태를 보지 않는다(노드 로컬이면 409 `no_node`가 될 수 있다). 결과 — 기반을 파일로 이어 쓰는 풀에서 기반 볼륨에 쓰면 연결 복제의 내용이 깨질 수 있다.
    의심하는 까닭 — 볼륨 지우기는 409 `volume_is_template`·`volume_has_clones`로, 디스크 옮기기도 기반과 스냅샷을 막는다. 앵커 — `crates/orbivisor-api/src/backup_api.rs::check_volume_free`,
    `crates/orbivisor-api/src/volumes.rs::delete_volume`.
  - 결함 의심: `guest_agent.freeze_fs`를 꺼도 세션이 게스트를 얼린다. 지금 동작 — 요청에 `quiesce: false`를 주지 않는 한 에이전트 설정이 있으면 얼린다. 의심하는 까닭 — 풀·저장소 백업, 스냅샷, 복제는 모두
    `freeze_fs`를 보고, 안내서와 설계도 그렇다고 한다. 앵커 — `crates/orbivisor-api/src/tasks/backup_api.rs::open_read`, `crates/orbivisor-api/src/tasks/backup_store.rs::backup`.
  - 결함 의심: 쓰지 않는 체크포인트 비트맵이 디스크에 쌓인다. 지금 동작 — `since` 없는 `commit`은 앞 체크포인트를 남긴다. 노드 데몬이 다시 떠 끊긴 세션과 읽는 중에 VM이 꺼진 세션은 새 비트맵을 지우지 않는다(VM이
    꺼지면 닫을 QEMU가 없다. qcow2면 이미지에 남을 수 있다). 그 비트맵을 `since`로 이어 `commit`하지 않는 한 스냅샷 되돌리기나 디렉터리·NFS·CephFS 풀의 꺼진 qcow2 늘리기 같은 일이 있을 때까지 남는다. 실패한 그 세션의
    id를 `since`로 주어도 증분이 된다. 의심하는 까닭 — 문서는 하나만 남고 실패하면 남지 않는다고 하며, 저장소 백업은 끊긴 뒤 새 비트맵을 지운다. 앵커 —
    `crates/orbivisor-driver/src/qemu/store_backup.rs::end_store_read`, `crates/orbivisor-api/src/tasks.rs::cleanup`.
  - 결함 의심: 복원 세션이 내려 쓰지 못했는데 `committed`가 될 수 있다. 조건 — 마지막 쓰기가 실패해 연결을 버렸고 `commit` 때 새 연결도 열리지 않는다(`qemu-nbd`가 죽은 때). 결과 — flush 없이 성공으로
    끝나, 앞서 204를 받은 쓰기가 볼륨에 내려갔는지 알 수 없다(실패한 쓰기 자체는 503으로 알렸다). 의심하는 까닭 — 연결이 있을 때의 flush 실패는 세션을 실패로 끝낸다. 앵커 —
    `crates/orbivisor-api/src/tasks/backup_api.rs::close`.
  - 결함 의심: `orbivisord`가 갑자기 죽으면 꺼진 VM·복원 세션의 `qemu-nbd`가 볼륨을 쥔 채 남을 수 있다. 지금 동작 — 이 프로세스는 자기를 띄운 값이 버려질 때만 끝나고, 서비스는 `KillMode=process`라 함께 끝나지
    않으며, 시작할 때 찾아 끝내는 코드를 찾지 못했다. 결과 — Task는 `failed`인데 볼륨은 쓰기로 열려 있어 그 볼륨을 쓰는 일이 막힐 수 있다. 정상 종료 때는 실행기가 도는 Task를 멈추며 값을 버려 끝낸다(복원 쪽도
    SIGTERM이 아니라 SIGKILL이라 이미지를 정상으로 닫지 못한다). 앵커 — `crates/orbivisor-driver/src/storage.rs::spawn_qemu_nbd`, `crates/orbivisor-driver/src/storage.rs::NbdTarget`.
  - 결함 의심: 디스크의 이름과 내용이 어긋날 수 있다. 조건 — 켜진 VM의 QEMU에 붙은 디스크와 스펙의 디스크가 다르다(떼는 중이라 아직 붙은 디스크, 아직 붙지 않은 디스크). 지금 동작 — QEMU가 내보낸 디스크를 스펙의
    같은 차례 볼륨과 짝짓고, 수가 넘치면 마지막 볼륨의 이름을 준다. 결과 — 세션 정보의 `volume`·`volume_id`가 다른 디스크의 것일 수 있고, 아직 붙지 않은 디스크는 경고 없이 빠진 채 `committed`가 된다. 의심하는
    까닭 — 볼륨 스냅샷과 로컬 복제는 도는 하드웨어 기록(`status.hardware`)의 차례를 쓴다. 앵커 — `crates/orbivisor-api/src/tasks/backup_api.rs::open_read`.
  - 결함 의심: 쓰는 중에 사라진 클라이언트의 세션은 리스로 닫히지 않는다. 조건 — 복원 세션의 `PUT` 본문을 받는 중에 클라이언트가 연결을 닫지 못하고 사라진다. 지금 동작 — 본문을 다 받을 때까지 도는 요청으로 세고,
    본문 읽기의 시간 한도와 API 연결의 TCP keepalive를 찾지 못했다. 결과 — 리스와 상관없이 24시간까지 볼륨과 줄을 붙잡을 수 있다(abort로는 닫힌다). 의심하는 까닭 — 안내서는 데이터 요청이 `lease_s` 동안 없으면
    만료된다고 한다. 앵커 — `crates/orbivisor-api/src/backup_api.rs::data_write`, `crates/orbivisor-api/src/backup_api.rs::ApiSession`.
  - 결함 의심: 저장소가 답하지 않으면 닫기가 끝나지 않을 수 있다. 조건 — 복원 세션의 쓰기가 저장소에서 멈춘다. 지금 동작 — 닫기는 도는 요청을 30초 기다린 뒤 쓰기 연결의 잠금을 한도 없이 기다리고, NBD 클라이언트에도
    시간 한도가 없으며, 이 Task는 제한 시간이 없는 종류다. 결과 — 24시간이 지나거나 abort해도 `closing`에 머물며 줄을 붙잡는다. 의심하는 까닭 — 제한 시간을 두지 않은 주석은 세션이 리스와 최대 시간으로 스스로
    끝난다고 전제한다. 앵커 — `crates/orbivisor-api/src/tasks/backup_api.rs::close`, `crates/orbivisor-store/src/nbd/client.rs::NbdClient`.
  - 결함 의심: 세션 뒤에 선 마이그레이션이 VM의 다른 동작을 막는다. 조건 — 세션이 열린 켜진 VM에 마이그레이션 Task가 생긴다(사람이나 자동 균형). 지금 동작 — 접수 검사가 세션을 보지 않아 받고, Task는 세션 뒤에서
    기다린다. 끝나지 않은 마이그레이션 Task가 있으면 켜기·끄기·강제 정지·설정 바꾸기가 409 `vm_busy`다. 결과 — 세션이 닫히거나 마이그레이션을 취소할 때까지(길게는 24시간) VM을 강제로도 끌 수 없다. 의심하는 까닭 —
    접수 검사와 자동 균형은 `vm-backup`이 도는 VM을 피하고, 강제 정지를 막는 주석은 마이그레이션이 시간 제한으로 끝난다고 전제한다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::check_no_migration`,
    `crates/orbivisor-api/src/vms.rs::check_migration`, `crates/orbivisor-api/src/balance.rs`.
  - 결함 의심: 복원 세션과 그 VM의 다른 Task가 다른 노드에서 겹칠 수 있다. 조건 — 공유 풀의 볼륨을 쓰는 꺼진 VM이 있고, VM이 놓인 노드와 이름이 앞선 온라인 노드가 다르다. 지금 동작 — 복원 세션은 VM의 노드를 보지
    않고 이름이 앞선 노드로, 스냅샷·백업은 VM의 노드로 가며 줄은 노드마다 따로다. 결과 — 쓰는 중인 볼륨을 백업하거나 스냅샷으로 찍어 섞인 내용이 담길 수 있다. 의심하는 까닭 — `queue`의 주석은 쓰기 세션도 크기
    늘리기처럼 쓰는 VM의 줄에 선다고 한다. 뿌리는 대장 `Q-38`·`Q-74`·`Q-179`·`Q-505`와 같다. 앵커 — `crates/orbivisor-api/src/backup_api.rs::choose_node`, `crates/orbivisor-api/src/tasks.rs::queue`.
  - 결함 의심: 리더 없는 때가 쓰기 한도(기본 5초)를 넘으면 상태가 어긋난다. 지금 동작 — `ready` 단계는 한 번만 쓰고, 실패하면 경고만 남기고 다시 쓰지 않는다. `commit`은 비트맵을 정리한 뒤에 레이블을 쓰고, 레이블 쓰기가
    실패하면 Task가 실패한다. 결과 — 데이터 평면은 열렸는데 제어 평면은 닫힐 때까지 `starting`일 수 있고, `commit`한 세션이 `checkpoint` 없는 `failed`가 되면서 이어 받은 앞 체크포인트는 이미 지워져 있을 수 있다.
    의심하는 까닭 — 안내서는 실패한 세션의 앞 체크포인트가 그대로 유효하다고 한다. 앵커 — `crates/orbivisor-api/src/tasks/migrate.rs::update_progress`, `crates/orbivisor-api/src/tasks/backup_api.rs::run`.
  - 의문: 티켓은 연 사람의 권한과 떨어져 있다. 세션을 연 토큰이 폐기되거나 사용자가 `backup.create`를 잃어도 티켓은 세션이 닫힐 때까지(길게는 24시간) 디스크를 읽고 쓴다. 닫는 길은 연 사용자나 루트
    `cluster.admin`의 abort뿐이다. 설계는 티켓 인증을 정했지만 권한을 잃은 뒤는 적지 않았다. 앵커 — `crates/orbivisor-api/src/backup_api.rs::data_session`.
  - 의문: 내준 데이터의 양과 읽은 쪽이 남지 않는다. 디스크 읽기는 감사 대상이 아니고, `keepalive`·`PUT`·`zero`는 티켓을 보기 전에 조용히 넘기기로 표시해 틀린 티켓도 적지 않는다(`finish`의 틀린 티켓은
    적는다). 의심스러운 읽기를 뒤에 알 길이 세션 열기 줄뿐이다. 앵커 — `crates/orbivisor-api/src/backup_api.rs::data_write`, `crates/orbivisor-api/src/audit.rs::layer`.
  - 의문: 데이터 요청의 동시 수와 세션 수에 한도가 없다. 읽기 하나가 64 MiB까지를 메모리에 모아 답하므로 한 세션이 노드 메모리를 많이 쓸 수 있고, 같은 VM에 여러 번 연 세션은 모두 줄에 쌓인다. 앵커 —
    `crates/orbivisor-api/src/backup_api.rs::data_read`, `crates/orbivisor-api/src/backup_api.rs::open_backup_session`.
  - 의문: 도는 세션을 다른 자동 동작이 모른다. 자동 균형과 로컬 복제의 일정, 업그레이드 전 확인의 `backups` 경고는 `vm-backup`만 본다. 이들이 만든 Task는 같은 VM의 줄에서 세션이 끝날 때까지(길게는
    24시간) 기다린다. 마이그레이션이면 위의 결함 의심으로 이어진다. 앵커 — `crates/orbivisor-api/src/balance.rs`, `crates/orbivisor-api/src/replication.rs`,
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs`.
  - 의문: 암호화 VM을 평문으로 내주는데 표시가 없다. 암호화 디스크가 있어도 읽기는 `backup.create`, 복원은 `storage.allocate`만 보고, 감사 설명과 답에 평문이라는 표시가 없다. 견준 곳 — `vm-export`는 같은 경우 감사
    설명에 평문 내보내기라고 적는다. 앵커 — `crates/orbivisor-api/src/backup_api.rs::open_backup_session`, `crates/orbivisor-api/src/vm_exports.rs`.
  - 의문: 같은 사용자의 다른 토큰이 세션을 보고 닫을 수 있다. 보기·목록·abort는 사용자 id만 견주므로, 권한을 좁힌 토큰이나 그 VM의 권한을 잃은 사용자도 자기 이름의 세션을 닫을 수 있다. 티켓은 다시 보이지 않아
    데이터에는 닿지 않고, 레이블 울타리를 건 토큰은 abort가 막힌다. 앵커 — `crates/orbivisor-api/src/backup_api.rs::find_session`, `crates/orbivisor-api/src/fence.rs::check_route`.
