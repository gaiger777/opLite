# file-restore

> 기준 main `79184548` (2026-12-27) · 도메인 protection · 계보 계획 69, 103-3 · 안내서 `docs/guide/backup.md#파일-단위-복원`

## Purpose

VM을 통째로 되살리지 않고 백업 안의 파일을 찾아보고 꺼낸다. 백업 하나를 일회용 도우미 VM에 읽기 전용으로 붙인 **세션**을 열어 디렉터리를
나열하고, 파일을 내려받는다. 이 스펙은 세션을 열고 닫는 규칙, 도우미의 격리, 볼륨과 경로, 내려받기를 다룬다.

## Requirements

### Requirement: 모든 노드가 파일 복원을 알 때만 받는다

API는 클러스터의 모든 노드가 기능 `file-restore`를 알리지 않으면 파일 복원의 모든 요청을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남았다

- **GIVEN** 기능 `file-restore`를 알리지 않은 노드가 하나 있다
- **WHEN** `POST /backups/web-1/file-restore`, `GET /file-restore/sessions`, `GET /file-restore/sessions/{id}`를 부른다
- **THEN** 셋 다 409 `cluster_upgrading`이다

#### Scenario: 게스트의 되돌려 쓰기 능력

- **GIVEN** 같은 클러스터다
- **WHEN** `GET /vms/{key}/guest/restore-caps`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 세션은 백업과 사용자마다 하나다

API는 `POST /backups/{key}/file-restore`에 세션과 Task `file-restore-session`을 만들어 202로 답하고, 같은 사용자가 같은 백업에 연 세션이 닫히는 중이
아니면 새로 만들지 않고 그 세션을 200으로 돌려주어야 한다(SHALL).

#### Scenario: 처음 연다

- **WHEN** admin이 `POST /backups/web-1/file-restore`를 부른다
- **THEN** 202와 `session`(단계 `booting`), `task`가 오고, 세션 id는 Task의 대상이다

#### Scenario: 다시 연다

- **GIVEN** admin이 연 `web-1`의 세션이 `ready`다
- **WHEN** admin이 백업 id로 다시 연다
- **THEN** 200과 같은 세션 id가 오고 도우미 VM은 더 뜨지 않는다

#### Scenario: 다른 사용자가 연다

- **GIVEN** 사용자 `hd`가 연 `web-1`의 세션이 있다
- **WHEN** admin이 `web-1`을 연다
- **THEN** 202와 새 세션이 온다

#### Scenario: API 토큰으로 연다

- **GIVEN** admin의 API 토큰으로 `web-1`의 세션을 열었다
- **WHEN** admin이 로그인해 `web-1`을 연다
- **THEN** 200과 토큰으로 연 그 세션이 온다

### Requirement: 읽을 수 없는 백업은 열지 않는다

API는 준비되지 않은 백업을 409 `backup_not_ready`로, 지우는 중인 백업을 409 `backup_busy`로, 준비되지 않은 저장소의 백업을 409 `store_not_ready`로 거절하고, 세션
Task는 도우미를 띄우기 전에 지우는 중인지 다시 보아야 한다(SHALL).

#### Scenario: 준비되지 않은 백업

- **GIVEN** 백업 `web-2`의 단계가 `pending`이다
- **WHEN** 세션을 연다
- **THEN** 409 `backup_not_ready`다

#### Scenario: 지우는 중인 백업

- **GIVEN** 백업 `web-1`의 지우기 Task가 끝나지 않았다
- **WHEN** 세션을 연다
- **THEN** 409 `backup_busy`다

#### Scenario: 저장소가 준비되지 않았다

- **GIVEN** 백업 `web-3`을 담은 백업 저장소의 단계가 `ready`가 아니다
- **WHEN** 세션을 연다
- **THEN** 409 `store_not_ready`다

#### Scenario: 백업 풀이 없어졌다

- **GIVEN** 풀 백업 `web-2`를 담은 스토리지 풀이 이제 없다
- **WHEN** 세션을 연다
- **THEN** 409 `file_restore_unavailable`이고 글에 `no longer exists`가 있다

### Requirement: 세션은 백업을 읽을 수 있고 자리가 남은 노드에서 돈다

API는 온라인이고 위트니스도 유지보수도 아니며 도우미 이미지가 있고 백업을 읽을 수 있고 세션 자리가 남은 노드 가운데 API를 받은 노드, 세션이 적은 노드,
하드웨어 가속이 있는 노드, 이름 차례로 하나를 골라야 한다(SHALL).

#### Scenario: 이미지가 있는 노드가 없다

- **GIVEN** 어느 노드도 도우미 이미지를 알리지 않는다
- **WHEN** 세션을 연다
- **THEN** 409 `file_restore_unavailable`이고 글에 `orbivisor-restore-image`가 있다

#### Scenario: 백업 파일이 다른 노드에만 있다

- **GIVEN** 노드 로컬 풀의 백업 `web-2`를 적은 노드에 이미지가 없다
- **WHEN** 이미지가 있는 노드의 API로 `web-2`를 연다
- **THEN** 409 `file_restore_unavailable`이다

#### Scenario: 자리가 모두 찼다

- **GIVEN** 백업을 읽을 수 있는 노드가 세션 1개를 돌리고 `max_sessions`가 1이다
- **WHEN** 세션을 연다
- **THEN** 409 `file_restore_busy`다

#### Scenario: 노드 상태가 늦었다

- **GIVEN** 자리가 하나인 노드에 세션이 이미 돌지만 노드 상태에는 0개로 적혀 있다
- **WHEN** 다른 사용자가 세션을 연다
- **THEN** 202가 오지만 Task가 실패하고 세션은 `failed`이며 `error`에 `maximum number of file restore sessions`가 있다

#### Scenario: 유지보수 노드

- **GIVEN** 하나뿐인 노드를 비웠다
- **WHEN** 세션을 연다
- **THEN** 409 `file_restore_unavailable`이다

### Requirement: 노드는 검사를 지난 도우미 이미지가 있을 때만 파일 복원을 알린다

노드는 다른 모든 노드가 기능 `file-restore`를 알리고, `image_dir`의 이미지가 노드의 아키텍처, 통신 규약 판, orbivisord의 판, 커널과 initrd의 SHA-256과 모두 맞고,
`max_sessions`가 0이 아닐 때만 노드 상태에 `file_restore`(이미지 판·아키텍처·가속·세션 수·상한)를 적어야 한다(SHALL).

#### Scenario: 판이 다른 이미지

- **GIVEN** orbivisord의 판이 0.2.0이고 이미지 판이 `orbivisor 0.1.0 lock-233004539824`다
- **WHEN** 노드가 이미지를 검사한다
- **THEN** 노드 상태에 `file_restore`가 없고 까닭에 `does not match this orbivisord (0.2.0)`이 있다

#### Scenario: 해시가 다른 initrd

- **WHEN** `initrd.img`가 `manifest.json`의 해시와 다르다
- **THEN** 이미지를 쓰지 않고 까닭에 `initrd.img does not match its hash in the manifest`가 있다

#### Scenario: 이미지를 나중에 놓는다

- **GIVEN** 이미지 없이 뜬 노드이고 다른 모든 노드가 기능 `file-restore`를 알린다
- **WHEN** 맞는 이미지를 `image_dir`에 놓는다
- **THEN** 다시 시작하지 않아도 60초마다의 확인에서 노드 상태에 `file_restore`가 적힌다

#### Scenario: 옛 노드가 남았다

- **GIVEN** 이 노드의 이미지가 맞지만 기능 `file-restore`를 알리지 않은 다른 노드가 있다
- **WHEN** 노드 상태를 본다
- **THEN** 이 노드에 `file_restore`가 없다

### Requirement: 세션은 연 사용자와 클러스터 관리자만 본다

API는 남의 세션을 루트에 `cluster.admin`이 없는 사용자에게 404 `session_not_found`로 감추고, `GET /file-restore/sessions`에는 끝나지 않은 자기 세션만 주어야
한다(SHALL).

#### Scenario: 남의 세션

- **GIVEN** `hd`가 연 세션이 있다
- **WHEN** `cluster.admin`이 없는 사용자가 `GET /file-restore/sessions/{id}`를 부른다
- **THEN** 404 `session_not_found`다

#### Scenario: 모든 세션

- **WHEN** admin이 `GET /file-restore/sessions?all=true`를, `cluster.admin`이 없는 사용자가 같은 것을 부른다
- **THEN** admin은 `hd`의 세션을 보고 다른 사용자는 403이다

#### Scenario: 없는 백업으로 거른다

- **WHEN** `GET /file-restore/sessions?backup=no-such-backup`을 부른다
- **THEN** 200과 빈 목록이다

### Requirement: 세션 요청마다 백업의 권한을 다시 본다

API는 세션을 여는 때뿐 아니라 세션을 쓰는 요청마다 그 백업에 `backup.file_restore`가 있는지 다시 보아야 한다(SHALL).

#### Scenario: 권한이 없는 운영자

- **GIVEN** 내장 역할 `operator`에는 `backup.file_restore`가 없다
- **WHEN** operator가 `POST /backups/web-1/file-restore`를 부른다
- **THEN** 403이다

#### Scenario: 열린 뒤에 권한을 뺀다

- **GIVEN** `hd`가 `web-1`의 세션을 열고 나열했다
- **WHEN** 관리자가 `hd`의 권한을 빼고 `hd`가 다시 나열한다
- **THEN** 403이고, `hd`의 세션 목록도 비어 있다

#### Scenario: 내장 admin

- **WHEN** `GET /access-roles/admin`을 부른다
- **THEN** 권한에 `backup.file_restore`가 있다

#### Scenario: 백업이 없어진 세션

- **GIVEN** 세션의 백업이 이제 없다
- **WHEN** 세션을 연 사용자(`cluster.admin` 없음)와 admin이 각각 세션을 본다
- **THEN** 연 사용자는 404 `session_not_found`이고, admin은 200이다

### Requirement: 세션 보기는 단계와 닫힐 때를 알린다

API는 `GET /file-restore/sessions/{id}`에 단계 `booting`·`ready`·`failed`·`closed`와 볼륨, 닫힐 시각 `expires_at`을 주고, 세션 노드가 답하지 않으면 Task의 기록으로 만든
보기를 주어야 한다(SHALL).

#### Scenario: 준비된 세션

- **WHEN** 도우미가 디스크를 다 찾았다
- **THEN** 단계가 `ready`이고 `volumes`가 차 있으며 `expires_at`은 유휴 시간과 최대 시간 가운데 이른 쪽이다

#### Scenario: 다른 노드에서 도는 세션

- **GIVEN** 이미지가 노드 B에만 있고 세션이 B에서 돈다
- **WHEN** 노드 A의 API로 보기, 나열, 내려받기, 닫기를 부른다
- **THEN** 모두 B의 세션에 닿고 A에는 도우미가 뜨지 않는다

#### Scenario: 세션 노드가 답하지 않는다

- **GIVEN** `ready`인 세션의 노드가 오프라인이다
- **WHEN** 보기와 나열을 부른다
- **THEN** 보기는 200이고 볼륨이 비고 `expires_at`이 0이며, 나열은 503 `node_unreachable`이다

#### Scenario: 준비되기 전에 나열한다

- **GIVEN** 세션의 단계가 `booting`이다
- **WHEN** 나열을 부른다
- **THEN** 409 `session_not_ready`다

### Requirement: 쓰지 않는 세션과 오래된 세션은 스스로 닫힌다

세션 Task는 `idle_minutes` 동안 세션을 쓴 요청(나열, 항목 보기, 링크 만들기, 내려받기, 되돌려 쓰기)이 없거나 연 지 `max_hours`가 지나면 세션을 닫고, 그 까닭을 경고로 남긴 채
성공해야 한다(SHALL).

#### Scenario: 유휴로 닫힌다

- **GIVEN** `idle_minutes`가 15다
- **WHEN** 세션을 15분 동안 쓰지 않는다(세션 보기는 쓴 것으로 치지 않는다)
- **THEN** Task가 `succeeded`이고 경고가 `closed after 15 min without use`다

#### Scenario: 내려받는 동안

- **GIVEN** 유휴 시간보다 오래 걸리는 내려받기가 돌고 있다
- **WHEN** 유휴 시간이 지난다
- **THEN** 세션은 열려 있고, `max_hours`가 되면 내려받는 중이어도 닫힌다

### Requirement: 닫은 세션은 더 쓰지 못한다

API는 `DELETE /file-restore/sessions/{id}`에 204로(열린 세션의 노드에 닿지 않으면 503 `node_unreachable`로) 답하고, 닫힌 세션의 나열과 내려받기를 409 `session_closed`로
거절해야 한다(SHALL).

#### Scenario: 닫고 나서 나열한다

- **GIVEN** `ready`인 세션이다
- **WHEN** 세션을 닫고 Task가 끝난 뒤 나열한다
- **THEN** Task는 경고 없이 `succeeded`이고, 단계는 `closed`이며, 나열은 409 `session_closed`다

#### Scenario: 닫은 뒤 다시 연다

- **WHEN** 닫힌 백업을 같은 사용자가 다시 연다
- **THEN** 다른 id의 새 세션이 온다

#### Scenario: Task가 시작하기 전에 닫는다

- **GIVEN** 세션 Task가 아직 시작하지 않았다
- **WHEN** 세션을 닫는다
- **THEN** 204이고, Task는 시작할 때 도우미를 띄우지 않고 경고 `closed before it started`로 끝난다

#### Scenario: 세션 노드에 닿지 않는다

- **GIVEN** `ready`인 세션의 노드가 오프라인이다
- **WHEN** 세션을 닫는다
- **THEN** 503 `node_unreachable`이고 세션은 닫히지 않는다. 이미 끝난 세션이면 그 노드가 오프라인이어도 204다

### Requirement: 끝난 세션은 도우미와 디렉터리를 남기지 않는다

노드는 세션이 닫히거나 도우미가 죽거나 띄우기에 실패하면 도우미 VM을 끝내고 세션의 실행·상태 디렉터리를 지우고, orbivisord가 시작할 때 자기 실행·상태 디렉터리에 디렉터리가
남은 세션의 도우미와 그 디렉터리를 치워야 한다(SHALL).

#### Scenario: 도우미가 죽는다

- **GIVEN** `ready`인 세션이다
- **WHEN** 도우미의 QEMU가 죽는다
- **THEN** 세션 Task가 실패하고 까닭에 `exited`가 있으며 세션 디렉터리가 없다

#### Scenario: 도우미가 뜨지 못한다

- **WHEN** 도우미의 커널이 에이전트의 인사 전에 멈춘다
- **THEN** 세션은 `failed`이고 `error`에 QEMU 로그의 마지막 줄(QEMU 로그가 비었으면 콘솔의 마지막 줄)이 있으며 노드의 세션 자리가 비어 있다

#### Scenario: orbivisord가 다시 뜬다

- **GIVEN** 세션이 열린 채 orbivisord가 죽어(`SIGKILL`) 도우미와 세션 디렉터리가 남았다
- **WHEN** orbivisord가 다시 뜬다
- **THEN** 남은 도우미와 디렉터리가 없어지고 세션 Task는 실패하며, 같은 백업을 새 세션으로 열 수 있다

#### Scenario: 다른 orbivisord의 도우미

- **GIVEN** 같은 호스트에 실행 디렉터리가 다른 orbivisord의 세션이 있다
- **WHEN** 한쪽이 다시 뜬다
- **THEN** 다른 쪽의 도우미와 디렉터리는 그대로다

#### Scenario: NBD 프로세스가 남았다

- **WHEN** 시작할 때 이전 파일 복원 세션의 실행 디렉터리에서 `--socket=<실행 디렉터리>/nbd`를 쓰는 프로세스를 찾는다
- **THEN** 노드는 그 프로세스도 세션의 남은 작업으로 보고 종료를 시도한다

### Requirement: 백업에는 쓰지 않는다

노드는 백업의 디스크를 읽기 전용으로 붙이고 도우미의 쓰기를 세션마다 새로 만든 덮개로만 받으며, 덮개의 합이 `overlay_max_mib`를 넘으면 세션을 닫아야 한다(SHALL).

#### Scenario: 저널이 끝나지 않은 디스크

- **GIVEN** 백업한 ext4에 재생하지 않은 저널이 있다
- **WHEN** 세션으로 그 파일을 읽는다
- **THEN** 재생한 내용이 보이고, 재생이 쓴 블록은 덮개에만 있다

#### Scenario: 풀의 증분 백업

- **GIVEN** 풀 백업 `full`과 그 위 증분 `incr`이 있다
- **WHEN** `incr`과 `full`을 각각 연다
- **THEN** `incr`은 증분까지 붙인 디스크를, `full`은 처음 내용을 보인다

#### Scenario: 덮개가 커진다

- **GIVEN** `overlay_max_mib`가 2048이다
- **WHEN** 부팅 중이거나 `ready`인 도우미의 덮개 합이 2048 MiB를 넘는다
- **THEN** 도우미를 끝내고 세션은 까닭 `the disk overlays grew past 2048 MiB`로 실패한다

### Requirement: 백업의 파일 시스템은 네트워크 없는 도우미 VM이 푼다

노드는 백업의 디스크를 호스트에 마운트하지 않고 네트워크·화면·USB 장치가 없는 도우미 VM에서만 열고, Linux에서 orbivisord가 root이고 `run_as`가 비지 않으면 도우미의 QEMU를
그 사용자로 내려 돌려야 한다(SHALL).

#### Scenario: 도우미의 장치

- **WHEN** 디스크 1개짜리 백업을 연다
- **THEN** QEMU 인자는 `-nodefaults -no-user-config -net none -display none`이고 장치는 virtio-blk 하나, virtio-serial, virtio-rng, 파일로 적는 직렬 콘솔뿐이다

#### Scenario: 권한 내리기

- **GIVEN** orbivisord가 root로 돌고 `run_as`가 `nobody`다
- **WHEN** 도우미를 띄운다
- **THEN** QEMU에 `-run-with user=nobody`(없으면 `-runas nobody`)를 주고, 둘 다 받지 않는 QEMU면 root로 돌리지 않고 세션을 실패시킨다

#### Scenario: 자원 한도

- **GIVEN** systemd scope를 쓰는 노드에서 `memory_mib`가 512, `vcpus`가 2다
- **WHEN** 도우미를 띄운다
- **THEN** scope `orbivisor-fr-<세션 id>.scope`에 `MemoryMax` 768 MiB, `TasksMax=64`, `CPUQuota` 200%가 걸린다

#### Scenario: 디스크가 너무 많다

- **WHEN** 디스크가 25개인 백업을 연다
- **THEN** 세션이 실패하고 까닭은 도우미가 24개까지만 받는다는 것이다

#### Scenario: 권한을 내리지 않게 정했다

- **GIVEN** orbivisord가 root로 돌고 `run_as`가 `""`다
- **WHEN** 도우미를 띄운다
- **THEN** 도우미의 QEMU는 root로 돈다

#### Scenario: seccomp

- **GIVEN** Linux 노드의 QEMU가 `-sandbox`를 받는다
- **WHEN** 도우미를 띄운다
- **THEN** QEMU에 `-sandbox on,…`을 준다. 받지 않는 QEMU면 `-sandbox` 없이 띄운다

### Requirement: 암호화 백업의 키는 도우미 안으로 들어가지 않는다

노드는 저장소 백업을 orbivisord가 풀어 읽기 전용 NBD로 넘기고, 암호화 풀 백업은 봉한 문구로 QEMU에 넘기며, 그 덮개도 같은 문구로 암호화해야 한다(SHALL).

#### Scenario: 암호화 저장소의 백업

- **GIVEN** 암호화 저장소에 담은 백업이다
- **WHEN** 세션을 열고 파일을 내려받는다
- **THEN** 원본과 같은 내용이 온다

#### Scenario: 암호화 풀 백업

- **GIVEN** 암호화 디스크를 풀에 담은 백업이다
- **WHEN** 세션을 연다
- **THEN** 덮개는 LUKS이고, 봉한 문구를 여는 키 파일은 도우미의 채널이 열린 뒤 지워진다

### Requirement: 볼륨은 디스크·파티션·LVM 논리 볼륨마다 하나다

세션은 파티션이 없는 디스크를 `disk{i}`, 파티션을 `disk{i}p{n}`, LVM 논리 볼륨을 `lvm/{vg}/{lv}`로 알리고, 모르는 볼륨 id를 404 `volume_not_found`로 거절해야 한다(SHALL).

#### Scenario: 섞인 디스크

- **GIVEN** 디스크 0에 파티션 둘과 볼륨 그룹 `vg0`이, 디스크 1에는 파티션이 없는 백업이다
- **WHEN** 세션이 `ready`가 된다
- **THEN** 볼륨은 `disk0p1`, `disk0p2`, `disk1`, `lvm/vg0/data`다(디스크와 파티션이 디스크 번호 차례로 먼저, 논리 볼륨이 뒤)

#### Scenario: 모르는 볼륨

- **WHEN** `GET /file-restore/sessions/{id}/volumes/{volume}/entries`에 `disk9`나 `..%2Fx`를 준다
- **THEN** 404 `volume_not_found`다

#### Scenario: 볼륨이 아닌 것

- **WHEN** 디스크에 MBR 확장 파티션이나 LVM 씬 풀이 있다
- **THEN** 그 둘은 목록에 없다. 확장 파티션 안의 논리 파티션과 씬 풀 위의 논리 볼륨은 저마다 볼륨이다

#### Scenario: 볼륨이 아주 많다

- **WHEN** 찾은 볼륨이 256개를 넘는다
- **THEN** 앞에서부터 256개만 알린다

### Requirement: 볼륨은 처음 쓸 때 읽기 전용으로 붙인다

도우미는 볼륨을 처음 쓰는 요청에서 `ro,nodev,nosuid,noexec`로 붙이고, 읽을 줄 모르거나 암호화된 볼륨을 409 `volume_not_mountable`로 거절해야 한다(SHALL).

#### Scenario: 처음 나열한다

- **GIVEN** `disk0p1`의 상태가 `unmounted`다
- **WHEN** 그 루트를 나열한다
- **THEN** 200이고 볼륨의 상태가 `mounted`가 된다

#### Scenario: 읽는 파일 시스템

- **WHEN** 볼륨이 ext2·ext3·ext4, XFS, Btrfs, NTFS, FAT, exFAT다
- **THEN** 붙인다. XFS는 `nouuid`, Btrfs는 `subvolid=5`를 더한다

#### Scenario: 저널을 재생하지 못한다

- **WHEN** ext4를 저널 재생으로 붙이지 못하고 `noload`로 붙인다
- **THEN** 볼륨의 `note`가 `journal not replayed — recent changes may be missing`이다

#### Scenario: 암호화된 게스트 볼륨

- **WHEN** LUKS나 BitLocker 볼륨을 나열한다
- **THEN** 409 `volume_not_mountable`이고 `note`는 `encrypted (LUKS) — not supported` 꼴이다

#### Scenario: 보이지만 붙이지 못하는 볼륨

- **WHEN** swap·ZFS·mdraid·ReFS 파티션이나 활성화하지 못한 논리 볼륨이 있다
- **THEN** 목록에 `mountable: false`로 있고 `note`가 차례로 `<종류> — not supported`, `logical volume could not be activated`다. 나열하면 409 `volume_not_mountable`이다

### Requirement: 경로는 볼륨 밖으로 나가지 않는다

도우미는 경로의 조각마다 심볼릭 링크를 따라가지 않고 내려가고, API는 빈 조각·`.`·`..`이 든 경로를 나열·항목의 질의에서는 400 `invalid_path`로, 내려받기 링크의 본문에서는
400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 링크를 지나는 경로

- **GIVEN** 백업 안에 볼륨 밖을 가리키는 심볼릭 링크 `etc/out`이 있다
- **WHEN** `etc/out/secret`을 읽거나 `etc/out`을 나열한다
- **THEN** 내용 없이 거절된다

#### Scenario: 링크 자체

- **WHEN** `GET /file-restore/sessions/{id}/volumes/{volume}/stat?path=/etc/localtime`을 부른다
- **THEN** `kind`가 `symlink`이고 `link_target`이 `/usr/share/zoneinfo/UTC`다

#### Scenario: 잘못된 경로

- **WHEN** `path`로 `/etc/../x`, `/nope`, 파일 `/etc/hostname`을 나열한다
- **THEN** 차례로 400 `invalid_path`, 404 `entry_not_found`, 400 `invalid_path`다

#### Scenario: 본문의 잘못된 경로

- **WHEN** `POST /file-restore/sessions/{id}/download-link`의 `paths`에 `/etc/../x`를 준다
- **THEN** 400 `invalid_request`이고 링크를 만들지 않는다

### Requirement: 디렉터리는 이름 차례로 쪽을 나누어 준다

API는 항목을 이름의 바이트 차례로 한 쪽에 200개(`limit`으로 1000개까지)를 주고, 더 있으면 이어 받을 `next`를 주어야 한다(SHALL).

#### Scenario: 쪽을 잇는다

- **GIVEN** `/etc`에 `hostname`, `localtime`, `nginx`가 있다
- **WHEN** `limit=2`로 나열하고 온 `next`를 `cursor`로 다시 부른다
- **THEN** 첫 쪽은 `hostname`·`localtime`, 둘째 쪽은 `nginx`이고 `next`가 없다

#### Scenario: UTF-8이 아닌 이름

- **WHEN** 이름이 UTF-8이 아닌 디렉터리를 나열한다
- **THEN** 항목의 `raw`에 원래 바이트의 base64가 있고, `path_b64`로 그 안을 나열할 수 있다

### Requirement: 세션 하나의 동시 흐름과 기다림에 한도가 있다

노드는 세션 하나에서 도는 요청 흐름을 4개까지 받고, 도우미가 60초 안에 답하지 않은 요청을 504 `file_restore_timeout`으로 끝내며, 끝난 흐름 없이 요청 셋이 잇달아 시간을 넘기거나
도우미가 통신 규약을 어기면 도우미와의 채널을 닫고 그 뒤의 요청을 409 `session_closed`로 거절해야 한다(SHALL).

#### Scenario: 다섯째 흐름

- **GIVEN** 내려받기 넷이 돌고 있다
- **WHEN** 다섯째를 시작한다
- **THEN** 429 `file_restore_busy`다

#### Scenario: 끊은 내려받기

- **WHEN** 큰 내려받기 다섯을 차례로 받다가 끊는다
- **THEN** 흐름의 자리가 돌아와 다음 내려받기가 끝까지 된다

#### Scenario: 멈춘 내려받기

- **GIVEN** 받는 쪽이 내려받기 하나를 멈추었다
- **WHEN** 같은 세션에서 나열한다
- **THEN** 나열은 기다리지 않고 답한다

#### Scenario: 백업을 읽지 못한다

- **GIVEN** 백업 저장소가 끊겨 도우미가 디스크를 읽지 못한다
- **WHEN** 그 디스크의 파일을 내려받기 시작한다
- **THEN** 502 `file_restore_io`이고 세션은 닫히지 않는다

### Requirement: 내려받기 링크는 만든 사용자가 60초 안에 한 번 쓴다

API는 `POST /file-restore/sessions/{id}/download-link`에 60초 동안 한 번만 쓸 수 있는 `url`을 주고, 세션을 볼 수 있는 다른 사용자(`cluster.admin`)의 사용을 403으로, 지났거나 쓴
링크를 410 `link_expired`로 거절해야 한다(SHALL).

#### Scenario: 두 번 쓴다

- **WHEN** 받은 `url`(`GET /file-restore/sessions/{id}/download/{token}`)을 두 번 부른다
- **THEN** 첫째는 200, 둘째는 410 `link_expired`다

#### Scenario: 다른 관리자가 쓴다

- **GIVEN** admin이 만든 링크다
- **WHEN** 다른 admin이 부른다
- **THEN** 403이고 링크는 남아 만든 admin이 쓸 수 있다

#### Scenario: 고른 것이 잘못되었다

- **WHEN** `paths`가 비었거나 1000개를 넘거나, 두 항목에 `format`으로 `raw`를 준다
- **THEN** 400 `invalid_path`이고 링크를 만들지 않는다

#### Scenario: 관리자가 아닌 다른 사용자가 쓴다

- **GIVEN** admin이 만든 링크다
- **WHEN** `cluster.admin`이 없는 다른 사용자가 부른다
- **THEN** 404 `session_not_found`이고 링크는 남아 있다

#### Scenario: 실패한 내려받기도 링크를 쓴다

- **GIVEN** 세션에서 흐름 넷이 돌고 있다
- **WHEN** 링크를 불러 429 `file_restore_busy`를 받고, 흐름이 끝난 뒤 같은 링크를 다시 부른다
- **THEN** 둘째는 410 `link_expired`다

### Requirement: 파일 하나는 그대로, 나머지는 아카이브로 준다

API는 `format`이 `auto`이면 일반 파일 하나를 그대로, 그 밖을 zip으로 주고, `raw`·`zip`·`tar.gz`를 주면 그 꼴로 주어야 한다(SHALL).

#### Scenario: 파일 하나

- **WHEN** `/etc/hostname`(7바이트)을 `auto`로 내려받는다
- **THEN** `Content-Length`가 7, 종류가 `application/octet-stream`, 이름이 `hostname`이다

#### Scenario: 디렉터리

- **WHEN** 백업 `web-1`의 `/etc`를 `auto`로 내려받는다
- **THEN** 종류가 `application/zip`, 이름이 `web-1-etc.zip`이고 길이 머리는 없다

#### Scenario: 디렉터리를 raw로

- **WHEN** `/etc`를 `raw`로 내려받는다
- **THEN** 400 `invalid_path`다

#### Scenario: 이름을 준다

- **WHEN** `tar.gz`로 두 디렉터리를 이름 `picked.tar.gz`로 내려받는다
- **THEN** 종류가 `application/gzip`이고 그 이름으로 온다. 이름이 `../x`면 링크를 만들 때 400이다

#### Scenario: 그대로 받다가 읽기에 실패한다

- **GIVEN** 3 MiB 파일을 `raw`로 받고 있다
- **WHEN** 중간에 백업을 읽지 못한다
- **THEN** 답은 이미 200이라 연결이 끊기고, 받은 크기가 `Content-Length`(3145728)보다 작다

### Requirement: 아카이브는 빠진 것을 보고서로 알린다

API는 zip과 tar.gz에 넣지 못한 항목, 읽다가 실패한 파일, 이름을 바꾼 항목을 아카이브 끝의 `ORBIVISOR-RESTORE-REPORT.txt`에 적고, 항목이 `download_max_entries`를 넘으면 받은 데까지로
아카이브를 맺어야 한다(SHALL).

#### Scenario: zip의 심볼릭 링크

- **GIVEN** `/etc`에 심볼릭 링크 `localtime`이 있다
- **WHEN** zip으로 받는다
- **THEN** `localtime`은 없고 보고서가 있다

#### Scenario: tar.gz의 링크와 권한

- **WHEN** 같은 디렉터리를 tar.gz로 받는다
- **THEN** 심볼릭 링크·하드 링크·모드·소유자·시각이 남고, 장치·FIFO·소켓은 넣지 않고 보고서에 적는다

#### Scenario: 풀 때 위험한 이름

- **WHEN** zip에 `\`나 제어 문자나 UTF-8이 아닌 바이트가 든 이름을 담는다
- **THEN** 그 바이트를 `%XX`로 바꾸고 보고서에 적는다

#### Scenario: 항목이 너무 많다

- **GIVEN** `download_max_entries`가 1,000,000이다
- **WHEN** 그보다 많은 항목이 든 디렉터리를 zip으로 받는다
- **THEN** 200이고 아카이브는 열리는 채로 끝나며, 보고서의 머리 글 바로 아래에 `stopped:`로 시작하는 줄이 있다

#### Scenario: 빠진 것이 없다

- **WHEN** 일반 파일과 디렉터리만 든 것을 zip으로 받는다
- **THEN** 보고서가 없다

#### Scenario: 읽다가 실패한 파일

- **WHEN** 아카이브에 담던 파일을 끝까지 읽지 못한다
- **THEN** 보고서에 그 파일의 `incomplete:` 줄이 있다. tar.gz는 모자란 데를 0으로 채워 다음 항목이 깨지지 않는다

#### Scenario: 이름이 같은 항목 둘

- **WHEN** `/etc/hosts`와 `/srv/hosts`를 함께 골라 받는다
- **THEN** 앞의 `hosts`만 담기고 보고서에 `another selected item has the same name`이 있다

#### Scenario: zip이 담지 못하는 것

- **WHEN** zip에 하드 링크 둘, 65,535바이트를 넘는 경로, 이름 목록이 256 MiB에 이르는 항목들을 담는다
- **THEN** 하드 링크는 저마다 내용을 담고, 긴 경로와 그 아래는 빼고 보고서에 적으며, 목록이 256 MiB에 이르면 `stopped:` 줄을 적고 그때까지로 맺는다

#### Scenario: 보고서가 길다

- **WHEN** 빠진 항목이 1000개를 넘는다
- **THEN** 보고서는 1000줄(256 KiB)까지만 적고 끝에 `… and N more line(s) not listed`를 적는다

### Requirement: 파일을 꺼낸 일을 감사에 남긴다

API는 세션 열기·닫기, 링크 만들기, 게스트로 되돌려 쓰기를 백업 이름과 경로로 감사에 적고, 내려받기는 흐름이 끝날 때 형식·항목 수·크기와 함께 적어야 한다(SHALL).

#### Scenario: 내려받기를 마친다

- **WHEN** `web-1`의 `disk0p1:/etc`를 zip으로 다 받는다
- **THEN** 감사에 `backup file-restore download web-1 disk0p1:/etc (zip, 4 entries`로 시작하는 줄이 있다

#### Scenario: 도중에 끊는다

- **WHEN** 받는 쪽이 내려받기를 끊는다
- **THEN** 감사의 설명에 `interrupted after`와 받은 크기가 있다

#### Scenario: 많은 경로

- **WHEN** 항목 8개의 링크를 만든다
- **THEN** 감사에는 처음 5개와 `and 3 more`가 적히고 제어 문자는 이스케이프된다

### Requirement: CLI는 백업 이름만으로 세션을 다룬다

`orbivisorctl`의 `backup files volumes`·`ls`·`get`·`restore`는 그 백업의 자기 세션을 열거나 다시 쓰고 `ready`까지 기다린 뒤 일해야 한다(SHALL).

#### Scenario: 세션 없이 나열한다

- **WHEN** `backup files ls web-1 disk0p1:/etc`를 돌린다
- **THEN** 세션을 열고 기다린 뒤 모든 쪽을 이어 받아 이름을 찍는다. 디렉터리는 끝에 `/`, 링크는 `-> 대상`을 붙이고 `--long`이면 모드·소유자·크기·시각도 보인다

#### Scenario: 여닫고 본다

- **WHEN** `backup files open web-1 --wait`, `backup files sessions`, `backup files close web-1`을 차례로 돌린다
- **THEN** 세션 id를 보이고, 자기 세션(`--all`이면 모두)의 표를 보이고, 그 백업의 자기 세션을 닫는다. `close`는 세션 id도 받는다

#### Scenario: 볼륨이 섞인 경로

- **WHEN** `backup files get web-1 disk0p1:/etc disk1:/srv`를 돌린다
- **THEN** 요청을 보내기 전에 `all paths must be on the same volume`으로 끝난다

#### Scenario: 되돌려 쓰고 기다린다

- **WHEN** `backup files restore web-1 disk0p1:/etc --vm web --to /srv --wait`을 돌린다
- **THEN** Task가 끝날 때까지 기다려 결과 글을 찍는다. `--conflict`의 기본은 `keep`이다

#### Scenario: 받을 자리

- **WHEN** `backup files get web-1 disk0p1:/etc/hostname`을 돌린다
- **THEN** 지금 디렉터리에 서버가 준 이름 `hostname`으로 쓴다. `-O -`이면 표준 출력으로 보내고, 받은 크기가 `Content-Length`보다 작으면 `the download was cut off`로 실패한다

### Requirement: 웹은 할 수 있을 때만 찾아보기를 연다

웹은 기능 `file-restore`를 모르는 노드가 있으면 백업의 "파일 찾아보기"를 감추고, 도우미 이미지가 있는 노드가 없으면 까닭과 함께 막으며, 찾아보기는 `/backups/:id/files`에서 해야 한다(SHALL).

#### Scenario: 이미지가 없다

- **GIVEN** 모든 노드가 기능을 알리지만 `file_restore`를 적은 노드가 없다
- **WHEN** 백업 표를 연다
- **THEN** "파일 찾아보기"가 막혀 있다

#### Scenario: 노드를 볼 수 없는 사용자

- **GIVEN** 폴더에만 권한이 있어 노드를 읽지 못하는 사용자다
- **WHEN** 백업 표를 연다
- **THEN** 동작을 열어 두고 서버의 답에 맡긴다

#### Scenario: 숨은 문자가 든 이름

- **WHEN** 이름에 제어 문자나 글 방향을 바꾸는 문자가 든 항목을 보인다
- **THEN** 그 문자를 눈에 보이는 이스케이프로 바꾸어 보인다

#### Scenario: VM으로 복원

- **WHEN** "VM으로 복원"을 연다
- **THEN** 사용자가 되돌려 쓸 수 있는 VM만 보이고, 에이전트가 막은 선택은 까닭과 함께 꺼진다

#### Scenario: 세션 노드에 잠깐 닿지 않는다

- **GIVEN** `/etc`를 보며 `hosts`를 골라 두었다
- **WHEN** 세션 노드에 잠깐 닿지 않아 보기에 볼륨이 비어 온다
- **THEN** 볼륨과 목록과 고른 것을 그대로 두고 다시 묻는다

#### Scenario: 1000개를 넘게 고른다

- **GIVEN** 항목이 1001개인 `/etc`를 끝까지 읽고 이름을 거르지 않았다
- **WHEN** 모두 골라 zip으로 받는다
- **THEN** `/etc` 하나로 청한다. 다 읽지 않았거나 일부만 1000개를 넘게 고르면 내려받기와 VM으로 복원이 막힌다

### Requirement: 노드마다 파일 복원의 한도를 정한다

노드는 `[file_restore]`의 값을 범위 안에서만 받고, 빠진 칸은 기본값으로 채우며, 모르는 칸이나 범위 밖의 값이 있으면 시작하지 않아야 한다(SHALL).

#### Scenario: 기본값

- **WHEN** `[file_restore]`가 없다
- **THEN** `max_sessions` 4, `memory_mib` 512, `vcpus` 2, `boot_timeout_secs` 300, `idle_minutes` 15, `max_hours` 8, `overlay_max_mib` 2048, `run_as` `nobody`, `guest_max_bytes` 4 GiB,
  `guest_max_files` 10,000, `download_max_entries` 1,000,000이다

#### Scenario: 범위 밖의 값

- **WHEN** `max_sessions`가 65이거나 `memory_mib`가 64이거나 모르는 칸이 있다
- **THEN** 설정을 읽지 못하고 시작하지 않는다

#### Scenario: 세션을 받지 않는 노드

- **WHEN** `max_sessions`가 0이다
- **THEN** 이미지가 있어도 노드 상태에 `file_restore`를 적지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 파일 복원을 알 때만 받는다 | `crates/orbivisor-api/src/file_restore.rs::open_session`, `crates/orbivisor-api/src/file_restore.rs::find_session`, `crates/orbivisor-api/src/guest.rs::restore_caps` | `crates/orbivisor-api/tests/file_restore.rs::sessions_need_the_privilege_and_stay_with_their_owner` | 시험 |
| 세션은 백업과 사용자마다 하나다 | `crates/orbivisor-api/src/file_restore.rs::open_session`, `crates/orbivisor-api/src/file_restore.rs::open_sessions` | `crates/orbivisor-api/tests/file_restore.rs::a_session_browses_downloads_and_closes`, `crates/orbivisor-api/tests/file_restore.rs::sessions_need_the_privilege_and_stay_with_their_owner` | 시험 |
| 읽을 수 없는 백업은 열지 않는다 | `crates/orbivisor-api/src/file_restore.rs::open_session`, `crates/orbivisor-api/src/backups.rs::check_not_deleting`, `crates/orbivisor-api/src/tasks/file_restore.rs::run`, `crates/orbivisor-api/src/file_restore.rs::backup_reader` | — | 코드 |
| 세션은 백업을 읽을 수 있고 자리가 남은 노드에서 돈다 | `crates/orbivisor-types/src/file_restore.rs::choose_session_node`, `crates/orbivisor-api/src/file_restore.rs::choose_node`, `crates/orbivisor-api/src/file_restore.rs::backup_reader`, `crates/orbivisor-driver/src/file_restore.rs::try_open` | `crates/orbivisor-types/src/file_restore.rs::session_node_order`, `crates/orbivisor-api/tests/file_restore.rs::sessions_need_a_node_with_the_image_and_a_free_slot`, `crates/orbivisor-api/tests/file_restore.rs::draining_the_node_closes_its_sessions` | 시험 |
| 노드는 검사를 지난 도우미 이미지가 있을 때만 파일 복원을 알린다 | `crates/orbivisor-driver/src/file_restore.rs::check_image`, `crates/orbivisor-driver/src/file_restore.rs::FileRestoreState`, `crates/orbivisord/src/file_restore.rs::spawn`, `crates/orbivisord/src/file_restore.rs::node_value` | `crates/orbivisor-driver/src/file_restore/tests.rs::image_check`, `crates/orbivisor-driver/src/file_restore/tests.rs::node_state_follows_the_image_and_the_sessions`, `crates/orbivisord/src/file_restore.rs::the_reporter_follows_the_image_and_the_sessions` | 시험 |
| 세션은 연 사용자와 클러스터 관리자만 본다 | `crates/orbivisor-api/src/file_restore.rs::find_session`, `crates/orbivisor-api/src/file_restore.rs::list_sessions` | `crates/orbivisor-api/tests/file_restore.rs::sessions_need_the_privilege_and_stay_with_their_owner` | 시험 |
| 세션 요청마다 백업의 권한을 다시 본다 | `crates/orbivisor-api/src/file_restore.rs::find_session`, `crates/orbivisor-api/src/file_restore.rs::list_sessions` | `crates/orbivisor-api/tests/file_restore.rs::sessions_need_the_privilege_and_stay_with_their_owner`, `crates/orbivisor-api/tests/file_restore_types.rs::file_restore_privilege_needs_every_node` | 시험 |
| 세션 보기는 단계와 닫힐 때를 알린다 | `crates/orbivisor-api/src/file_restore.rs::view_of`, `crates/orbivisor-api/src/file_restore.rs::raft_view`, `crates/orbivisor-api/src/file_restore.rs::peer_of` | `crates/orbivisor-api/tests/file_restore.rs::a_session_browses_downloads_and_closes`, `crates/orbivisor-api/tests/two_nodes.rs::file_restore_sessions_on_another_node_are_reached_through_any_api` | 시험 |
| 쓰지 않는 세션과 오래된 세션은 스스로 닫힌다 | `crates/orbivisor-api/src/file_restore.rs::wait_close`, `crates/orbivisor-api/src/file_restore.rs::Busy`, `crates/orbivisor-api/src/tasks/file_restore.rs::run`, `crates/orbivisor-api/src/file_restore.rs::stat` | `crates/orbivisor-api/tests/file_restore.rs::a_helper_that_fails_or_idles_ends_the_session`, `crates/orbivisor-api/src/file_restore.rs::sessions_close_when_idle_or_asked` | 시험 |
| 닫은 세션은 더 쓰지 못한다 | `crates/orbivisor-api/src/file_restore.rs::close_session_route`, `crates/orbivisor-api/src/file_restore.rs::take_closed_early`, `crates/orbivisor-api/src/tasks/file_restore.rs::run` | `crates/orbivisor-api/tests/file_restore.rs::a_session_browses_downloads_and_closes`, `crates/orbivisor-api/src/file_restore.rs::early_closes_are_taken_once_and_expire` | 시험 |
| 끝난 세션은 도우미와 디렉터리를 남기지 않는다 | `crates/orbivisor-driver/src/file_restore.rs::start_helper`, `crates/orbivisor-driver/src/file_restore.rs::stop_helper`, `crates/orbivisor-driver/src/file_restore.rs::sweep_leftovers`, `crates/orbivisor-api/src/tasks/file_restore.rs::Registered` `crates/orbivisor-driver/src/file_restore.rs::stop_leftover` | `crates/orbivisor-driver/src/file_restore/tests.rs::a_helper_that_dies_before_hello_reports_why_and_cleans_up`, `crates/orbivisor-driver/src/file_restore/tests.rs::sweep_stops_leftover_helpers_and_removes_their_files`, `crates/orbivisord/tests/file_restore.rs::killed_helpers_and_restarts_leave_nothing_behind` | 시험 |
| 백업에는 쓰지 않는다 | `crates/orbivisor-qemu/src/cmdline.rs::helper_source`, `crates/orbivisor-driver/src/file_restore.rs::boot_guard`, `crates/orbivisor-driver/src/file_restore.rs::monitor_qemu`, `crates/orbivisor-api/src/tasks/file_restore.rs::sources` | `crates/orbivisor-qemu/src/cmdline.rs::restore_helper_cmdline_aarch64_tcg`, `crates/orbivisor-driver/src/file_restore/tests.rs::the_overlay_guard_runs_while_booting`, `crates/orbivisord/tests/file_restore.rs::an_incremental_pool_chain_shows_the_latest_disk` | 시험 |
| 백업의 파일 시스템은 네트워크 없는 도우미 VM이 푼다 | `crates/orbivisor-qemu/src/cmdline.rs::build_restore_helper_cmdline`, `crates/orbivisor-driver/src/file_restore.rs::isolation`, `crates/orbivisor-driver/src/file_restore.rs::helper_scope_args` | `crates/orbivisor-qemu/src/cmdline.rs::restore_helper_cmdline_aarch64_tcg`, `crates/orbivisor-qemu/src/cmdline.rs::restore_helper_cmdline_variants` | 시험 |
| 암호화 백업의 키는 도우미 안으로 들어가지 않는다 | `crates/orbivisor-api/src/tasks/file_restore.rs::sources`, `crates/orbivisor-driver/src/file_restore.rs::launch_qemu`, `crates/orbivisor-qemu/src/cmdline.rs::build_restore_helper_cmdline` | `crates/orbivisor-qemu/src/cmdline.rs::restore_helper_opens_encrypted_backups_with_sealed_secrets`, `crates/orbivisord/tests/file_restore.rs::store_backup_files_are_listed_downloaded_and_cleaned_up` | 시험 |
| 볼륨은 디스크·파티션·LVM 논리 볼륨마다 하나다 | `crates/orbivisor-types/src/file_restore.rs::valid_volume_id`, `crates/orbivisor-restore/src/agent/probe.rs::build_volumes`, `crates/orbivisor-api/src/file_restore.rs::check_volume` | `crates/orbivisor-types/src/file_restore.rs::volume_ids`, `crates/orbivisor-api/tests/file_restore.rs::a_session_browses_downloads_and_closes`, `crates/orbivisor-restore/src/agent/probe/tests.rs::volumes_from_fixtures` | 시험 |
| 볼륨은 처음 쓸 때 읽기 전용으로 붙인다 | `crates/orbivisor-restore/src/agent/mount.rs::classify`, `crates/orbivisor-restore/src/agent/mount.rs::mountability`, `crates/orbivisor-api/src/file_restore.rs::ensure_mounted`, `crates/orbivisor-restore/src/agent/linux.rs::mount_once` | — | 코드 |
| 경로는 볼륨 밖으로 나가지 않는다 | `crates/orbivisor-restore/src/agent/fs.rs::DirFs`, `crates/orbivisor-types/src/file_restore.rs::EntryPath`, `crates/orbivisor-api/src/file_restore.rs::helper_error` | `crates/orbivisor-restore/tests/agent.rs::dirfs_symlinks_never_lead_outside`, `crates/orbivisor-types/src/file_restore.rs::entry_path_parses_strings`, `crates/orbivisor-api/tests/file_restore.rs::a_session_browses_downloads_and_closes` | 시험 |
| 디렉터리는 이름 차례로 쪽을 나누어 준다 | `crates/orbivisor-api/src/file_restore.rs::list_entries`, `crates/orbivisor-api/src/file_restore.rs::query_path`, `crates/orbivisor-restore/src/agent/mod.rs::list` | `crates/orbivisor-restore/tests/agent.rs::dirfs_list_pages_in_name_order`, `crates/orbivisor-api/tests/file_restore.rs::a_session_browses_downloads_and_closes` | 시험 |
| 세션 하나의 동시 흐름과 기다림에 한도가 있다 | `crates/orbivisor-driver/src/file_restore.rs::ClientOptions`, `crates/orbivisor-driver/src/file_restore.rs::HelperClient`, `crates/orbivisor-api/src/file_restore.rs::helper_error` | `crates/orbivisor-driver/src/file_restore/tests.rs::concurrent_streams_are_limited_and_dropped_streams_are_cancelled`, `crates/orbivisor-driver/src/file_restore/tests.rs::silent_requests_time_out_and_three_strikes_close_the_session`, `crates/orbivisor-driver/src/file_restore/tests.rs::a_stalled_stream_does_not_block_the_others`, `crates/orbivisor-api/src/file_restore.rs::helper_errors_become_api_errors` | 시험 |
| 내려받기 링크는 만든 사용자가 60초 안에 한 번 쓴다 | `crates/orbivisor-api/src/file_restore.rs::take_link`, `crates/orbivisor-api/src/file_restore.rs::download_link`, `crates/orbivisor-api/src/file_restore.rs::find_session`, `crates/orbivisor-api/src/file_restore.rs::local_download` | `crates/orbivisor-api/src/file_restore.rs::links_are_single_use_per_user_and_expire`, `crates/orbivisor-api/tests/file_restore.rs::a_session_browses_downloads_and_closes` | 시험 |
| 파일 하나는 그대로, 나머지는 아카이브로 준다 | `crates/orbivisor-api/src/file_restore.rs::download`, `crates/orbivisor-api/src/file_restore.rs::default_name`, `crates/orbivisor-types/src/file_restore.rs::content_disposition`, `crates/orbivisor-api/src/file_restore.rs::pump_raw` | `crates/orbivisor-api/tests/file_restore.rs::a_session_browses_downloads_and_closes`, `crates/orbivisor-api/src/file_restore.rs::default_names_follow_the_selection` | 시험 |
| 아카이브는 빠진 것을 보고서로 알린다 | `crates/orbivisor-restore/src/archive/zip.rs::ZipWriter`, `crates/orbivisor-restore/src/archive/tar.rs::TarGzWriter`, `crates/orbivisor-restore/src/archive/mod.rs::Report`, `crates/orbivisor-api/src/file_restore.rs::pump_archive` | `crates/orbivisor-restore/tests/archive.rs::zip_files_dirs_and_report`, `crates/orbivisor-restore/tests/archive.rs::zip_without_report_when_clean`, `crates/orbivisor-restore/tests/archive.rs::zip_escapes_non_utf8_backslash_and_control_names`, `crates/orbivisor-restore/tests/archive.rs::tar_headers_pax_links_and_errors` | 시험 |
| 파일을 꺼낸 일을 감사에 남긴다 | `crates/orbivisor-api/src/file_restore.rs::describe`, `crates/orbivisor-api/src/file_restore.rs::DownloadAudit`, `crates/orbivisor-api/src/audit.rs::record_stream` | `crates/orbivisor-api/tests/file_restore.rs::a_session_browses_downloads_and_closes`, `crates/orbivisor-api/tests/file_restore.rs::files_are_restored_into_a_running_guest`, `crates/orbivisor-api/src/file_restore.rs::describe_cuts_paths_and_escapes_names` | 시험 |
| CLI는 백업 이름만으로 세션을 다룬다 | `crates/orbivisorctl/src/file_restore.rs::files`, `crates/orbivisorctl/src/file_restore.rs::ensure`, `crates/orbivisorctl/src/file_restore.rs::same_volume`, `crates/orbivisorctl/src/file_restore.rs::download` | `crates/orbivisorctl/src/file_restore.rs::ls_opens_the_session_and_reads_every_page`, `crates/orbivisorctl/src/file_restore.rs::restore_sends_the_request_and_waits_for_the_task` | 시험 |
| 웹은 할 수 있을 때만 찾아보기를 연다 | `web/src/fileRestore/availability.ts::fileRestoreAction`, `web/src/fileRestore/FileRestorePage.tsx::FileRestorePage`, `web/src/fileRestore/RestoreToVmDialog.tsx::RestoreToVmDialog`, `web/src/fileRestore/SafeName.tsx::SafeName`, `web/src/fileRestore/FileBrowser.tsx::FileBrowser` | `web/src/fileRestore/fileRestore.test.ts`, `web/src/fileRestore/FileRestorePage.test.tsx` | 시험 |
| 노드마다 파일 복원의 한도를 정한다 | `crates/orbivisord/src/config.rs::FileRestoreSection` | `crates/orbivisord/src/config.rs::file_restore_section` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-24-file-restore-design.md`(계획 69)는 §9~§13의 한도·끊김·되돌려 쓰기와 스테이지·리뷰 기록을 골라 읽었고, 안내서
  `docs/guide/backup.md`의 파일 단위 복원 절은 모두 읽었다. 계획 문서 `docs/superpowers/plans/2026-11-24-plan69-file-restore.md`는
  동작을 말하는 줄만 골라 읽었고, 암호화 풀 백업(계획 103-3)의 본문은 읽지 않았다.
  게스트로 되돌려 쓰기는 `guest-file-restore`로 나눴다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md` 찾아보기와 내려받기, 오류 코드 — 노드의 세션이 꽉 차면 429 `file_restore_busy`다 — 세션 열기는 409 `file_restore_busy`이고, 429는 한 세션의 동시 흐름이
    넷을 넘을 때만이다. `crates/orbivisor-api/src/file_restore.rs::choose_node`, `crates/orbivisor-api/src/file_restore.rs::helper_error`
  - `docs/guide/backup.md` 찾아보기와 내려받기, 오류 코드 — 걷기 한도를 넘으면 413 `file_restore_too_large`다 — 이 코드가 API의 답으로 나가는 길이 없다. 내려받기는 200인 채
    `stopped:`로 맺고, 되돌려 쓰기는 Task가 실패한다. `crates/orbivisor-api/src/file_restore.rs::pump_archive`, `crates/orbivisor-api/src/file_restore.rs::helper_error`
  - `docs/guide/backup.md` 찾아보기와 내려받기, 보안 모형 — `stopped:`는 보고서의 첫 줄(맨 앞)이다 — 첫 줄은 머리 글이고 빈 줄 뒤에 `stopped:`가 온다.
    `crates/orbivisor-restore/src/archive/mod.rs::Report`
  - `docs/guide/backup.md` 보안 모형 — 다른 사용자가 링크를 쓰면 403이다 — 403은 세션을 볼 수 있는 `cluster.admin`에게만이고, 그 밖의 사용자는 404 `session_not_found`다.
    `crates/orbivisor-api/src/file_restore.rs::find_session`, `crates/orbivisor-api/src/file_restore.rs::take_link`
- **실기 미확인**: `docs/guide/backup.md`의 한계 절은 같은 VG UUID를 가진 LVM 디스크 둘이 한 백업에 든 때를 확인하지 않았다고 적었다(요구사항으로 쓰지 않았다).
- **도우미를 실제로 띄우는 시험**: `crates/orbivisord/tests/file_restore.rs`와 `crates/orbivisor-driver/tests/restore_helper.rs`는 기능 `restore-it`로 빌드하고 도우미 이미지와 고정물을 환경
  변수로 줄 때만 돌며, 없으면 건너뛰고 통과한다. 이번에는 돌리지 않고 본문만 읽었다.
- **시험이 없는 시나리오**(코드로만 확인): 기능을 모르는 노드가 있을 때의 `restore-caps`, 지우는 중인 백업의 409 `backup_busy`와 Task의 다시 확인, 세션 노드가 답하지 않을 때의 보기와
  503, 시작 전에 닫은 세션의 Task 결과(닫기를 담아 두는 것은 시험이 있다), root에서 권한을 내릴 방법을 고르는 것과 내리지 못한 세션의 실패, scope의 자원 한도, 디스크 25개인 백업의 세션 결과(명령줄의 거절은 시험이 있다),
  키 파일을 지우는 때, 마운트 옵션 `ro,nodev,nosuid,noexec`, 저널을 재생하지 못한 볼륨의 `note`, `path_b64`로 나열하기, 내려받기의 429, 보고서의 `stopped:`까지 이어지는 항목 한도,
  감사의 `interrupted after`, 준비되지 않은 저장소와 없어진 풀, 백업이 없어진 세션, 502 `file_restore_io`, 404로 거절된 링크가 남는 것, 실패한 내려받기 뒤의 410, `raw`가 끊기는 것,
  이름이 같은 항목 둘, `run_as`가 빈 도우미, 볼륨 256개, CLI `get`이 쓰는 자리, CLI의 `open`·`sessions`·`close`(기능 `restore-it`의 시험만 본다).
- **다루지 않는 것**:
  - 백업의 파일을 실행 중인 VM 안으로 되돌려 쓰는 것(`POST /file-restore/sessions/{id}/restore-to-vm`, Task `file-restore-to-guest`): 백업과 VM의 권한과 게스트 에이전트의 능력, 쓸 자리와 이름,
    있는 파일의 처리, 한도와 결과 글, 다른 Task와의 차례와 끊김 — `guest-file-restore`
  - 세션이 열린 백업의 지우기 거절과 `force`가 세션을 닫는 것 — `backups`, 잠긴 백업 — `backup-locks`. 백업 작업의 보존이 그 거절을 받아 세션이 열린 백업을 이번 차례에 건너뛰고
    나중에 다시 하는 것 — `backup-jobs`(규칙이 보존 코드 `crates/orbivisor-api/src/backup_jobs.rs`에 있다). 저장소의 GC는 세션을 보지 않는데, 설계 §10.5가 의도로 적었다(지우지
    않은 백업의 청크는 남는다)
  - VM 단위 복원 — `backup-restore`, 라이브 복원 — `live-restore`, 읽기 전용 저장소의 백업을 여는 것 — `backup-store-dr`, 저장소의 암호화와 준비 상태 — `backup-stores`
  - 암호화 디스크의 키와 봉한 문구 — `disk-encryption`, VM의 QEMU 격리와 TCG 번역 캐시 크기 — `qemu-isolation`, 도우미의 친화와 OOM 점수 — `host-reserve`
  - 비우기가 세션을 닫는 것 — `node-maintenance`, Task의 줄 규칙·시간 제한·조회 권한(세션 Task는 백업, 되돌려 쓰기 Task는 VM을 따른다) — `tasks`, 역할과 토큰 범위에 `backup.file_restore`를 넣는 때의 기능 검사 — `permissions`
  - 감사 기록의 저장과 가리기 — `audit-recording`, 로그인 세션 — `login-sessions`
  - 도우미 이미지의 빌드와 배포 — 계약 항목이 없다(대장 `Q-28`)
- **남은 의문**:
  - 결함 의심: 도우미가 답하지 않거나 규약을 어겨 채널이 닫혀도 세션은 `ready`로 남는다. 지금 동작 — 채널만 닫혀 나열과 내려받기는 409 `session_closed`인데 세션 Task와 QEMU는 끝나지 않고, 같은
    사용자가 다시 열면 그 세션을 200으로 준다. `idle_minutes`나 `max_hours`가 지나거나 사용자가 닫아야 끝나고, 거절된 나열도 마지막 사용 시각을 민다. 의심하는 까닭 — 안내서 보안 모형과 설계 스테이지 4의
    기록은 세션을 닫는다고 적었다. 앵커 — `crates/orbivisor-driver/src/file_restore.rs::HelperClient`, `crates/orbivisor-api/src/tasks/file_restore.rs::run`. 확신 높음. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 세션 노드가 죽으면 그 사용자는 같은 백업을 다시 열 수 없다. 지금 동작 — 치우기는 오프라인 노드의 `running` Task를 그대로 두므로 다시 열면 볼륨이 빈 옛 세션이 200으로 오고, 나열과 닫기는 503이다.
    시간 한도가 없고, 노드가 돌아와 orbivisord가 다시 뜨거나 노드를 클러스터에서 빼야 풀린다(다른 사용자는 새 세션을 연다). 의심하는 까닭 — 안내서와 설계 §10.5는 노드가 죽으면 세션이 실패로 끝나고 다시 연다고
    적었다. 앵커 — `crates/orbivisor-api/src/janitor.rs::decide`, `crates/orbivisor-api/src/file_restore.rs::open_session`, `crates/orbivisor-api/src/file_restore.rs::raft_view`. 확신 높음.
    코드로만 확인, 재현하지 않음.
  - 결함 의심: CLI의 `backup files ls`와 `volumes`가 백업 안의 이름과 레이블에 든 제어 문자를 그대로 터미널에 찍는다. 지금 동작 — 받은 문자열을 바꾸지 않고 찍는다. 의심하는 까닭 — 이름은 게스트가 정한 믿을 수
    없는 값이고, 웹과 감사와 보고서는 눈에 보이는 꼴로 바꾼다. 앵커 — `crates/orbivisorctl/src/file_restore.rs::short_name`, `crates/orbivisorctl/src/output.rs::cell`. 확신 높음. 코드로만 확인,
    재현하지 않음.
  - 결함 의심: orbivisord를 멈출 때 도우미가 남을 수 있다. 지금 동작 — 세션 Task를 버리면 세션의 정리가 pid 파일이 든 디렉터리를 먼저 지운다. 부팅 중인 QEMU에는 함께 끝내는 표시가 없고, `ready`이면 따로 도는
    지킴이가 끝내지만 종료가 그것을 기다리지 않는다. 의심하는 까닭 — 다음 시작의 치우기는 남은 디렉터리에서 찾은 세션만 끝낸다. 도우미는 채널이 끊기면 스스로 꺼지게 짜여 있으나 정말 꺼지는지는 확인하지
    못했다. 앵커 — `crates/orbivisor-driver/src/file_restore.rs::launch_qemu`, `crates/orbivisor-driver/src/file_restore.rs::sweep_leftovers`,
    `crates/orbivisor-api/src/tasks/file_restore.rs::Registered`. 확신 낮음. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 세션이 다른 노드에서 돌면 잘못된 `cursor`와 내려받기 이름의 오류 코드가 달라진다. 지금 동작 — 세션 노드의 API는 400 `invalid_request`인데 다른 노드를 거치면 400
    `file_restore_error`다. 의심하는 까닭 — 노드 사이에서 옮기는 코드 목록에 `invalid_request`가 없고 쓰이지 않는 `bad_request`가 있다. 앵커 —
    `crates/orbivisor-api/src/file_restore.rs::CODES`, `crates/orbivisor-api/src/file_restore.rs::from_fault`. 확신 높음. 코드로만 확인, 재현하지 않음.
  - 의문: 부팅 중에 닫으면 204를 바로 답하지만 Task는 도우미가 다 뜨거나 `boot_timeout_secs`가 지날 때까지 닫지 않는다. 그동안 같은 사용자가 다시 열면 곧 닫힐 세션을 200으로 받는다. 앵커 —
    `crates/orbivisor-api/src/tasks/file_restore.rs::run`, `crates/orbivisor-api/src/file_restore.rs::closing`. 코드로만 확인.
  - 의문: 이미지의 다시 확인은 `manifest.json`의 크기와 시각만 본다. 커널이나 initrd만 바뀌면 해시를 다시 보지 않는다. 앵커 —
    `crates/orbivisor-driver/src/file_restore.rs::refresh_image`. 코드로만 확인.
  - 의문: 볼륨이 256개를 넘으면 나머지를 알림 없이 뺀다. 한도는 안내서가 의도로 적었고, 빠진 것을 알리지 않는 것이 의도인지 정하지 못했다. 앵커 —
    `crates/orbivisor-restore/src/agent/probe.rs::build_volumes`, `crates/orbivisor-restore/src/proto.rs::MAX_VOLUMES`. 코드로만 확인.
  - 의문: CLI의 `backup files get`은 같은 이름의 파일이 있으면 묻지 않고 비우고 새로 쓰며, 끊기면 덜 받은 파일을 남긴다(대장 `Q-1141`, 끊긴 파일은 `vm-export`의 `Q-1161`과 같은 함수). 앵커 — `crates/orbivisorctl/src/file_restore.rs::download`. 코드로만 확인.
  - 의문: 도우미를 띄운 뒤 키 파일을 지우지 못하면 QEMU를 끝내지 않고 실패로 돌아간다. 앵커 — `crates/orbivisor-driver/src/file_restore.rs::start_helper`. 코드로만 확인.
  - 의문: 볼륨 하나를 붙이는 데 오래 걸리면 같은 세션의 다른 볼륨 요청도 기다리다 504가 된다. 이때는 취소의 답이 셈을 0으로 되돌려 채널은 닫히지 않는다. 앵커 —
    `crates/orbivisor-restore/src/agent/linux.rs::SystemVolumes`, `crates/orbivisor-driver/src/file_restore.rs::HelperClient`. 코드로만 확인.
  - 다른 사용자의 백업이나 호스트를 읽는 틈은 아래 범위에서 찾지 못했다: 도우미의 경로 내려가기(조각마다 링크를 따라가지 않고 열고, 파일은 연 뒤 일반 파일인지 다시 본다), 특수 파일은 내용 없이 종류만 주는
    것, API의 경로 검사, 세션 경로 전부와 목록이 요청마다 주인과 `backup.file_restore`를 다시 보는 것, 링크를 쓸 때의 사용자 확인. 커널의 파일 시스템 코드와 QEMU 자체는 보지 않았다.
  - 이미 대장에 있는 것: 지우기 Task가 파일 복원 세션을 다시 보지 않는다(`Q-978`), QEMU 옵션 확인이 느리면 못 함으로 굳는다(`Q-321`), 도우미가 전용 CPU에서도 돌 수 있다(`Q-343`),
    파일 복원 내려받기의 감사를 안내서가 빠뜨렸다(`D-699`).
