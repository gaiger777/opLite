# live-restore

> 기준 main `834cb920` (2026-12-28) · 도메인 protection · 계보 계획 68, 177 · 안내서 `docs/guide/backup.md#라이브-복원`

## Purpose

라이브 복원은 백업에서 새 VM을 만들어 디스크를 다 옮기기 전에 켜고, 뒤에서 대상 풀의 새 볼륨을 채운 뒤 그 볼륨으로 갈아탄다. 큰 디스크의
복원이 끝나기를 기다릴 수 없는 운영자가 API·CLI·웹으로 시작하고, 진행을 보고, 게스트가 쓴 것을 버리며 취소한다.

## Requirements

### Requirement: `live`를 준 복원은 라이브 복원 Task를 만든다

API는 `POST /backups/{key}/restore`의 본문에 `"live": true`가 있으면 Task `backup-live-restore`를, 없거나 `false`이면 보통 복원 Task를 만들어
202로 답해야 한다(SHALL).

#### Scenario: 저장소 백업을 라이브로 복원한다

- **GIVEN** 백업 저장소에 `ready` 백업 `web-1`이 있다
- **WHEN** `{"name": "web2", "pool": "local", "live": true}`로 `POST /backups/web-1/restore`를 부른다
- **THEN** 202이고 답의 `spec.op.kind`는 `backup-live-restore`, `spec.op.backup`은 그 백업의 id다
- **AND** 감사 로그의 설명은 `backup restore web-1 → web2 (live)`이다

#### Scenario: 복원 맵을 함께 준다

- **WHEN** `networks`·`security_groups`·`cloud_init_networks`·`cloud_init_dns`와 `"live": true`를 함께 준다
- **THEN** Task의 `spec.op.remap`에 준 맵이 그대로 있다

#### Scenario: 컨테이너 백업

- **WHEN** 권한·대상 풀 등 나머지 조건이 맞는 컨테이너 백업에 `live: true`로 복원을 요청한다
- **THEN** 409 `container_unsupported`이고 라이브 복원 작업은 생기지 않는다

### Requirement: 모든 노드가 백업 저장소 기능을 알릴 때만 받는다

API는 `backup-store`를 알리지 않은 노드가 하나라도 있으면 라이브 복원 요청과 라이브 복원 취소를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 풀 백업의 라이브 복원

- **GIVEN** 롤링 업그레이드 중이라 `backup-store`를 알리지 않은 노드가 있다
- **WHEN** 백업 풀에 있는 백업을 `"live": true`로 복원한다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 새 VM 폴더의 전원 권한도 있어야 한다

API는 라이브 복원 요청에 보통 복원의 권한에 더해 새 VM이 들어갈 폴더의 `vm.power`를 요구해야 한다(SHALL).

#### Scenario: 만들 수만 있는 사용자

- **GIVEN** 사용자가 보통 복원에 드는 권한은 모두 있지만 `vm.power`는 어느 폴더에도 없다
- **WHEN** 같은 백업을 `"live": true`로 복원한다
- **THEN** 403 `forbidden`이다

### Requirement: Task는 빈 대상 볼륨과 켜진 VM을 자기 노드에 만든다

실행기는 디스크마다 백업한 가상 크기의 빈 볼륨을 대상 풀에 만든 뒤, Task를 실행하는 노드에 원본의 이중화 설정(`spec.ft`) 없이
`spec.power`가 `running`이고 `status.live_restore.phase`가 `starting`인 새 VM을 만들어야 한다(SHALL).

#### Scenario: 12 MiB 디스크 하나인 백업

- **GIVEN** 가상 크기 12 MiB인 디스크 하나를 백업했다
- **WHEN** `web2`로 라이브 복원한다
- **THEN** `web2`의 `spec.node`는 Task의 노드이고 `spec.power`는 `running`이다
- **AND** 그 디스크의 볼륨은 `size_bytes`가 12 MiB다
- **AND** `status.live_restore`에 백업 id `backup`, Task id `task`, 시작 시각 `started_at`이 있다

#### Scenario: 이중화 VM을 라이브 복원한다

- **GIVEN** `spec.vm_spec.ft`가 있는 백업이 복원 사전 검사를 통과했다
- **WHEN** 노드 `b`에서 `web2`로 라이브 복원을 시작한다
- **THEN** `web2`의 `spec.node`는 `b`의 id이고 `spec.power`는 `running`이지만 `spec.ft`는 없다

### Requirement: 암호화 디스크의 풀 백업과 암호화 VM의 저장소 백업은 Task가 거절한다

실행기는 풀 백업의 디스크 기록에 암호화 키가 있거나 저장소 백업에 담긴 VM 스펙에 `encryption`이 있으면 라이브 복원의 VM을 만들지 않고 Task를 실패로
끝내야 한다(SHALL).

#### Scenario: 암호화 VM의 저장소 백업

- **WHEN** 암호화 VM의 저장소 백업을 라이브 복원한다
- **THEN** 요청은 202로 받고, Task는 `failed`이며 오류는
  `live restore of an encrypted VM is not supported yet; restore it normally`다

#### Scenario: 암호화 디스크의 풀 백업

- **WHEN** 암호화한 디스크가 든 풀 백업을 라이브 복원한다
- **THEN** Task의 오류는 `live restore of an encrypted backup is not supported yet; restore it normally`다
- **AND** 그 앞의 디스크로 이미 만든 대상 볼륨은 지운다

### Requirement: 게스트는 백업 위의 겹층에서 돈다

드라이버는 라이브 복원 VM의 디스크를 노드 로컬 qcow2 겹층에 붙이고 겹층 아래에 백업을 읽기 전용으로 두며, 다 옮길 때까지 대상 볼륨을 게스트 장치에
붙이지 않아야 한다(SHALL).

#### Scenario: 저장소 백업

- **WHEN** 저장소 백업에서 VM을 켠다
- **THEN** 디스크 0의 원본은 유닉스 소켓의 NBD 내보내기 `disk0`이고, 거기서 읽은 내용은 백업한 디스크와 같다
- **AND** 겹층은 VM 상태 디렉터리의 `lr-disk0.qcow2`이고 게스트가 쓴 것은 겹층으로 간다

#### Scenario: 풀 백업

- **WHEN** 백업 풀의 백업(증분이면 전체 백업까지의 체인)에서 VM을 켠다
- **THEN** QEMU가 도우미 없이 백업의 qcow2 파일 체인을 곧바로 읽는다

### Requirement: 배선이 놓인 뒤에만 켠다

노드는 라이브 복원 중인 VM을 `status.live_restore.phase`가 `starting`·`pivoting`·`failed`이거나 취소를 요청받았거나 이 노드에 배선이 없으면 켜지
않고, 그 밖이면 보통 켜기의 조건에 따라 그 배선으로 켜야 한다(SHALL).

#### Scenario: 준비 중

- **GIVEN** 라이브 복원 단계가 `starting`이다
- **WHEN** 노드가 그 VM을 맞춘다
- **THEN** VM의 `phase`는 `starting`이고 `last_error`는 `waiting for the live restore task to prepare the VM`이며 QEMU는 없다

#### Scenario: 준비가 끝났다

- **WHEN** Task가 배선을 두고 단계를 `copying`으로 넘긴다
- **THEN** VM이 그 배선으로 켜져 `running`이 된다

#### Scenario: 끝난 라이브 복원의 배선이 남았다

- **GIVEN** `status.live_restore`가 없는데 노드에 배선이 남아 있다
- **WHEN** VM을 켠다
- **THEN** 배선을 치우고 보통 VM으로 켠다

### Requirement: 게스트가 도는 동안 뒤에서 대상 볼륨을 채운다

실행기는 VM이 돌면 디스크마다 겹층과 백업의 내용을 대상 볼륨으로 전부 복사하는 작업을 걸고, 그동안 게스트가 쓴 것을 대상 볼륨에도 함께 쓰게 하며, 옮긴
양을 `status.live_restore`의 `done_bytes`와 `total_bytes`에 적어야 한다(SHALL).

#### Scenario: 옮기는 동안 게스트가 쓴다

- **GIVEN** 두 디스크를 옮기는 중이다
- **WHEN** 게스트가 아직 백업에만 있던 자리에 쓴다
- **THEN** 다 옮긴 대상 볼륨의 내용은 백업에 게스트가 쓴 것을 더한 것과 같다

#### Scenario: 진행을 적는 간격

- **WHEN** 단계와 까닭은 그대로이고 옮긴 양만 늘었다
- **THEN** 5초마다 보는 상태를 여섯 번에 한 번(약 30초마다) 적고, 단계나 까닭이 바뀌면 곧바로 적는다

#### Scenario: 대상에 쓰지 못해 복사가 끊겼다

- **WHEN** 디스크 0의 복사 작업이 오류로 끝난다
- **THEN** `status.live_restore.error`에 `the copy of disk 0 failed: `로 시작하는 까닭이 있고, 다음 확인에서 그 디스크를 처음부터 다시 옮긴다

### Requirement: 다 옮기면 갈아타고 보통 VM이 된다

실행기는 모든 디스크의 대상 볼륨이 게스트가 보는 내용과 맞춰지면 단계를 `pivoting`으로 적고 VM을 멈추지 않은 채 대상 볼륨으로 갈아탄 뒤, 배선·겹층·
백업 도우미를 치우고 `status.live_restore`를 지워야 한다(SHALL).

#### Scenario: 끝까지 옮겼다

- **WHEN** 모든 디스크가 다 옮겨졌다
- **THEN** Task는 `succeeded`이고 VM에 `status.live_restore`가 없다
- **AND** 겹층 파일과 백업 소켓이 없고, `vm_restoring`으로 막히던 정지가 202로 받아진다

#### Scenario: 원본과 같은 디스크

- **GIVEN** 64 MiB 디스크의 저장소 백업을 라이브 복원했다
- **WHEN** 끝난 VM을 끄고 대상 볼륨을 백업한 디스크와 비교한다
- **THEN** 내용이 같다

#### Scenario: 복원의 경고

- **GIVEN** 새 VM에 넣지 못해 비운 CD-ROM이 있다
- **WHEN** VM이 켜지고, 뒤에 디스크를 다 옮겨 갈아탄다
- **THEN** 그 경고는 VM이 켜질 때가 아니라 Task가 `succeeded`로 끝날 때 Task의 `error`에 나온다

#### Scenario: 갈아탄 뒤의 디스크 I/O 오류

- **GIVEN** 갈아탄 뒤 아직 QEMU를 껐다 켜지 않았다
- **WHEN** 디스크가 I/O 오류를 낸다
- **THEN** 게스트에 오류를 돌려주지 않고 VM이 멈춘다. 껐다 켠 뒤에는 라이브 복원하지 않은 VM과 같은 정책이다

### Requirement: 갈아타지 못한 디스크는 다시 옮긴다

실행기는 갈아타지 못한 디스크가 있다고 드라이버가 알리면 단계를 `copying`으로 되돌려 그 디스크를 다시 옮기고, 이미 갈아탄 디스크는 대상 볼륨에 둔 채 다시
옮기지 않아야 한다(SHALL).

#### Scenario: 첫 갈아타기가 실패한다

- **WHEN** 첫 갈아타기가 쓰기 오류로 실패한다
- **THEN** `error`는 `switching to the restored disks failed: `로 시작하고, 다시 옮긴 뒤 갈아타 Task가 `succeeded`로 끝난다

#### Scenario: 두 디스크 가운데 하나만 갈아탔다

- **GIVEN** 두 디스크 가운데 디스크 1만 갈아탔다
- **WHEN** QEMU가 배선으로 다시 뜬다
- **THEN** 디스크 0은 겹층에, 디스크 1은 대상 볼륨에 붙는다

#### Scenario: 갈아탔는지 알 수 없는 실패

- **WHEN** 갈아타기가 60초 안에 끝나지 않는다
- **THEN** 단계는 `pivoting`에 머물고 다음 확인에서 다시 갈아탄다

### Requirement: 백업을 읽지 못하면 멈췄다가 이어 간다

실행기는 게스트가 읽을 백업을 읽지 못해 VM이 I/O 오류로 멈추면 단계를 `paused`로 적고 백업 도우미를 다시 띄웠을 때와 약 30초마다 VM을 이어서 실행해
보며, 복사 작업만 멈췄으면 단계를 `copying`으로 둔 채 확인할 때마다 그 작업을 이어야 한다(SHALL).

#### Scenario: 저장소가 끊겼다 돌아온다

- **GIVEN** 라이브 복원 VM이 `io-error`로 멈춰 단계가 `paused`이고 `error`가 `the VM paused because it could not read the backup`으로 시작한다
- **WHEN** 백업을 다시 읽을 수 있게 된 뒤 이어서 실행한다
- **THEN** 단계는 `copying`으로 돌아온다

#### Scenario: 복사 작업만 멈췄다

- **GIVEN** 게스트는 돌고 디스크 0의 복사 작업만 백업을 읽지 못해 멈췄다
- **WHEN** 실행기가 확인한다
- **THEN** 작업을 잇고 단계는 `copying`, `error`는 `the copy of disk 0 stopped because the backup could not be read; resumed`다

### Requirement: 한 걸음이 실패해도 Task는 끝나지 않고 다시 한다

실행기는 라이브 복원 VM을 만든 뒤 백업·저장소 열기, 겹층 만들기, QEMU 명령 같은 한 걸음이 실패하면 Task를 끝내지 않고 단계를 그대로 둔 채 까닭을
`status.live_restore.error`에 적고 5초 뒤 다시 해야 한다(SHALL).

#### Scenario: 겹층을 만들지 못한다

- **WHEN** 새 VM을 만든 뒤 노드에 디스크 0의 겹층 파일을 만들지 못한다
- **THEN** 단계는 `starting`, `error`는 `cannot create the overlay of disk 0: `로 시작하고, VM은 켜지지 않은 채 Task는 `running`이다
- **AND** 까닭이 풀리거나 취소할 때까지 5초마다 다시 해 본다

#### Scenario: 다음 확인에서 풀렸다

- **GIVEN** 앞 확인의 실패로 `error`가 있다
- **WHEN** 다음 확인에서 걸음이 성공한다
- **THEN** `error`가 없어지고 라이브 복원이 이어진다

### Requirement: 저장소 백업의 도우미가 죽으면 같은 소켓으로 다시 띄운다

실행기는 저장소 백업을 내보내는 도우미 `orbivisord backup-serve`가 살아 있지 않거나 소켓이 없으면 같은 소켓 경로로 다시 띄워야 한다(SHALL).

#### Scenario: 도우미가 죽었다

- **WHEN** 옮기는 중에 도우미 프로세스가 죽는다
- **THEN** Task가 도우미를 다시 띄우고, QEMU는 끊긴 동안의 읽기를 300초까지 붙잡았다가 잇는다

#### Scenario: 비밀을 넘기는 길

- **WHEN** 암호화 저장소의 도우미를 띄운다
- **THEN** 저장소 설정과 키는 표준 입력으로만 받고 명령줄에 없다

#### Scenario: 도우미가 뜨지 않는다

- **WHEN** 도우미가 90초 안에 소켓에 답하지 않는다
- **THEN** `error`에 `cannot serve the backup: `로 시작하는 까닭을 적고 Task는 끝나지 않은 채 다음 확인에서 다시 해 본다

### Requirement: QEMU가 죽으면 재시작 정책과 관계없이 이어서 켠다

노드는 HA가 아닌 라이브 복원 VM의 QEMU가 옮기는 중에 죽으면 `spec.restart`가 `never`여도 같은 배선으로 다시 켜고, 실행기는 갈아타지 않은 디스크를
처음부터 다시 옮기되, 10분 안에 다섯 번째 실패면 다시 켜지 않아야 한다(SHALL).

#### Scenario: `never`인 VM의 크래시

- **GIVEN** `copying` 단계이고 `spec.restart`가 `never`다
- **WHEN** QEMU가 죽는다
- **THEN** VM이 같은 배선으로 다시 켜지고 `spec.power`는 `running` 그대로다. 게스트가 쓴 것은 겹층에 남아 있다

#### Scenario: 갈아타는 중에 죽었다

- **GIVEN** 단계가 `pivoting`이다
- **WHEN** QEMU가 죽는다
- **THEN** 노드는 배선으로 켜지 않고, Task가 대상 볼륨을 완전한 것으로 보고 배선을 치워 끝낸 뒤 보통 VM으로 켠다

#### Scenario: 연달아 죽는다

- **WHEN** `copying` 단계의 VM이 10분 안에 다섯 번 죽는다
- **THEN** 네 번째까지는 1초, 2초, 4초, 8초를 기다려 다시 켜고, 다섯 번째에는 `spec.power`가 `stopped`, VM의 `phase`가 `failed`가 된다
- **AND** 라이브 복원 단계는 `stopped`이고 배선은 남아 `start`로 잇는다

### Requirement: orbivisord가 다시 떠도 Task가 이어 간다

실행기는 다시 떴을 때 자기 노드의 `running`인 `backup-live-restore`를 VM의 `status.live_restore`와 노드의 배선에서 읽은 걸음부터 잇고, 이 Task에 시간
제한을 두지 않아야 한다(SHALL).

#### Scenario: 옮기는 중에 다시 뜬다

- **WHEN** `copying` 단계에서 orbivisord가 다시 뜬다
- **THEN** Task는 `running`으로 남아 진행을 다시 지켜보고, 다 옮기면 `succeeded`다

#### Scenario: VM을 만들기 전에 끊겼다

- **WHEN** 새 VM을 만들기 전에 orbivisord가 다시 뜬다
- **THEN** Task는 `failed`이고 오류는 `interrupted: orbivisord restarted before the restored VM was created`다

#### Scenario: 노드가 죽었다 돌아온다

- **GIVEN** `copying` 단계에서 노드의 전원이 나갔다
- **WHEN** 노드가 돌아온다
- **THEN** 노드가 오프라인인 동안 Task는 실패로 끝나지 않고 `running`으로 남아 있다가 도우미를 다시 띄우고, VM이 남은 배선으로 켜져 처음부터 다시 옮긴다

### Requirement: 라이브 복원 Task는 끝날 때까지 백업의 줄을 놓지 않는다

실행기는 `backup-live-restore`를 그 백업의 줄에 세우고, 대상 볼륨으로 갈아타 Task가 끝날 때까지 같은 노드에서 그 백업의 다음 복원이나 라이브 복원을 시작하지
않아야 한다(SHALL).

#### Scenario: 같은 백업을 한 번 더 복원한다

- **GIVEN** 노드 `n1`이 백업 `b1`을 `web2`로 라이브 복원하며 디스크를 옮기고 있다
- **WHEN** `n1`이 맡는 `b1`의 복원을 `web3`으로 한 번 더 요청한다
- **THEN** 202지만 그 Task는 첫 Task가 끝날 때까지 `pending`이고 `web3`은 아직 없다

### Requirement: 라이브 복원 중의 정지는 강제 정지만 받는다

API는 `status.live_restore`가 있는 VM의 동작 `stop`을 409 `vm_restoring`으로 거절하고 `mode=force`이면 받아야 하며, 실행기는 단계가 `pivoting`이
아닐 때 꺼진 VM의 단계를 `stopped`로 적고 겹층과 배선을 남겨야 한다(SHALL).

#### Scenario: 보통 정지

- **WHEN** `POST /vms/web2/actions/stop`을 부른다
- **THEN** 409 `vm_restoring`이다

#### Scenario: 강제 정지

- **WHEN** `POST /vms/web2/actions/stop?mode=force`를 부른다
- **THEN** 202이고 VM이 꺼진 뒤 단계는 `stopped`이며, 배선은 남고 Task는 끝나지 않는다

#### Scenario: 게스트가 스스로 꺼졌다

- **WHEN** `copying` 단계에서 게스트 안에서 시스템을 종료한다
- **THEN** `spec.power`는 `stopped`, 단계는 `stopped`가 되고 배선과 Task는 남는다

### Requirement: 다시 켜면 같은 노드에서 이어 간다

API는 단계가 `failed`가 아닌 라이브 복원 VM이 꺼져 있을 때 동작 `start`를 받으면 VM의 노드를 바꾸지 않고 `spec.power`만 `running`으로 바꾸고, 노드는 남은
배선으로 켜야 한다(SHALL).

#### Scenario: 강제로 끈 VM을 켠다

- **GIVEN** 단계가 `stopped`다
- **WHEN** `POST /vms/web2/actions/start`를 부른다
- **THEN** 202이고 VM이 같은 배선으로 켜져 단계가 `copying`으로 돌아온다

### Requirement: 라이브 복원이 쓰는 백업은 지우지 않는다

API는 끝나지 않은 라이브 복원 Task의 백업 지우기를 409 `backup_busy`로, Task가 끝났어도 VM의 `status.live_restore.backup`이 가리키는 백업의 지우기를
409 `backup_in_use`로 거절해야 한다(SHALL).

#### Scenario: 실패한 라이브 복원이 남아 있다

- **GIVEN** VM `lr`의 단계가 `failed`이고 백업 `b1`을 가리킨다
- **WHEN** `DELETE /backups/b1`과 `DELETE /backups/b1?force=true`를 부른다
- **THEN** 둘 다 409 `backup_in_use`이고 글에 `live-restored`가 있다

#### Scenario: 라이브 복원이 끝났다

- **WHEN** `status.live_restore`가 없어진 뒤 지운다
- **THEN** 202다

### Requirement: 실패한 Task는 만든 것을 정리하거나 실패로 남긴다

실행기는 자기가 돌리던 라이브 복원 Task가 새 VM을 만들지 못하고 실패하면 만든 볼륨과 펌웨어 사본을 지우고, VM을 만든 뒤에 실패하면 VM을 남긴 채 단계를
`failed`로, 까닭을 `error`에 적어야 한다(SHALL).

#### Scenario: 이름이 그새 쓰였다

- **WHEN** Task가 시작할 때 `web2`라는 VM이 이미 있다
- **THEN** Task는 `VM "web2" already exists`로 실패하고 새 볼륨은 남지 않는다

#### Scenario: VM을 만들었는지 알 수 없다

- **WHEN** VM을 만드는 쓰기가 시간을 넘기거나 클러스터에 닿지 못한다
- **THEN** Task는 실패하지만, 나중에 생길 수 있는 VM이 쓸 볼륨은 지우지 않는다

#### Scenario: VM을 만든 뒤 실패했다

- **WHEN** 취소가 VM을 끄지 못해 Task가 실패한다
- **THEN** 단계는 `failed`이고 노드는 그 VM을 다시 켜지 않는다

### Requirement: 취소는 버린다는 확인과 지우기 권한을 요구한다

API는 `POST /vms/{key}/live-restore/cancel`에 그 VM의 `vm.delete`를 요구하고, `discard`가 참이 아니면 400으로, 라이브 복원 중이 아니면 409
`vm_not_restoring`으로 거절하며, 받으면 취소를 맡은 Task를 202로 돌려주어야 한다(SHALL).

#### Scenario: 확인 없이

- **WHEN** 본문 `{}`로 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 라이브 복원 중이 아닌 VM

- **WHEN** 보통 VM `web`에 `{"discard": true}`로 부른다
- **THEN** 409 `vm_not_restoring`이다

#### Scenario: VM이 아직 없다

- **GIVEN** 라이브 복원 Task가 줄에서 기다리거나 대상 볼륨을 만드는 중이라 새 VM `web2`가 아직 없다
- **WHEN** `web2`의 취소를 부른다
- **THEN** 404 `not_found`다

#### Scenario: 받아들인 취소

- **WHEN** 옮기는 중인 VM `web2`에 `{"discard": true}`로 부른다
- **THEN** 202이고 답은 그 라이브 복원 Task이며, 감사 로그의 설명은 `vm live-restore cancel web2 (discard)`다

#### Scenario: 실패로 끝난 라이브 복원

- **GIVEN** 라이브 복원 Task가 실패로 끝났고 VM이 남아 있다
- **WHEN** 취소를 부른다
- **THEN** VM이 놓인 노드에 새 `backup-live-restore` Task를 만들어 돌려준다

### Requirement: 취소는 VM과 새 디스크를 지운다

실행기는 취소를 요청받으면 VM을 강제로 끄고 배선·겹층·백업 도우미·VM·대상 볼륨을 지운 뒤 Task를 `failed`로 끝내야 한다(SHALL).

#### Scenario: 옮기는 중에 취소한다

- **WHEN** `copying` 단계의 `web3`을 취소한다
- **THEN** Task는 `failed`이고 오류는 `the live restore of VM "web3" was cancelled; the VM and its disks were deleted`다
- **AND** VM·대상 볼륨·겹층·배선이 없고 백업은 그대로 있다

#### Scenario: 유동 IP와 권한 기록

- **GIVEN** 옮기는 중인 VM에 유동 IP가 붙어 있고 그 VM에 직접 준 권한이 있다
- **WHEN** 취소한다
- **THEN** 유동 IP는 떼이고 그 VM의 권한 기록은 지워진다

#### Scenario: VM이 꺼지지 않는다

- **WHEN** 강제 정지를 요청하고 60초가 지나도 QEMU가 남아 있다
- **THEN** Task는 `cancelling the live restore: the VM did not stop`으로 실패하고 VM과 볼륨은 지우지 않는다

### Requirement: CLI는 진행을 보이고 버린다는 확인이 있을 때만 취소한다

CLI의 `vm live-restore` 묶음은 `vm live-restore status`로 단계·비율·옮긴 양·까닭을 보이고, `vm live-restore cancel`에 `--discard`가 없으면 요청을
보내지 않고 오류로 끝내야 한다(SHALL).

#### Scenario: 진행 보기

- **GIVEN** `web-dr`이 40 GiB 가운데 14.8 GiB를 옮겼다
- **WHEN** `orbivisorctl vm live-restore status web-dr`을 돌린다
- **THEN** `vm web-dr: copying 37% (14.8GiB of 40.0GiB)`처럼 한 줄이 나오고, 까닭이 있으면 ` — ` 뒤에 붙는다

#### Scenario: 라이브 복원 중이 아니다

- **WHEN** 보통 VM `web`의 상태를 본다
- **THEN** `vm web is not being live-restored`이고 성공으로 끝난다

#### Scenario: 확인 없는 취소

- **WHEN** `orbivisorctl vm live-restore cancel web-dr`을 돌린다
- **THEN** `--discard`로 확인하라는 오류로 끝나고 서버에 요청하지 않는다

#### Scenario: JSON 출력

- **WHEN** JSON 출력으로 상태를 본다
- **THEN** VM의 `status.live_restore` 객체가 그대로 나오고, 라이브 복원 중이 아니면 `null`이다

### Requirement: CLI는 `--wait`를 줄 때만 끝까지 기다린다

CLI의 `backup restore --live`는 Task를 만든 뒤 곧바로 끝나고, `--wait`를 함께 주면 갈아타고 Task가 끝날 때까지 24시간을 한도로 기다려야 한다(SHALL).

#### Scenario: 기다린다

- **WHEN** `orbivisorctl backup restore b1 --name web2 --pool local --live --wait`을 돌린다
- **THEN** `vm web2 restored from backup b1`을 보이고, 그때 VM은 `running`이며 `status.live_restore`가 없다

#### Scenario: 기다리지 않는다

- **WHEN** `--wait` 없이 돌린다
- **THEN** Task id와 `vm live-restore status web2`로 따라가라는 안내를 보이고 끝난다

#### Scenario: 24시간이 지났다

- **WHEN** `--wait`로 24시간을 기다려도 Task가 끝나지 않는다
- **THEN** CLI는 `stopped waiting for task `로 시작하는 오류로 끝나고 Task는 계속 돈다

#### Scenario: 함께 쓰지 못하는 옵션

- **WHEN** `--live` 없이 `--wait`를 주거나, `--live`를 `--isolated`와 함께 준다
- **THEN** 요청을 보내지 않고 명령줄 오류로 끝난다

### Requirement: 웹은 전원 권한이 있을 때만 라이브 복원 스위치를 둔다

웹의 복원 대화상자는 사용자가 `vm.power`를 어딘가에 가졌고 격리 복원이 아닐 때만 라이브 복원 스위치를 보이고, 켜면 요청에 `live: true`를 실어야 한다(SHALL).

#### Scenario: 스위치를 켜고 복원한다

- **WHEN** 이름 `web2`, 풀 `local`을 고르고 스위치를 켠 뒤 복원한다
- **THEN** 본문은 `{"name": "web2", "pool": "local", "live": true}`다

### Requirement: 웹은 라이브 복원 중인 VM에 진행과 취소를 보인다

웹은 `status.live_restore`가 있는 동안 VM 상세에 단계·진행 막대·까닭을 띠로 보이고, 그 VM의 정지·지우기·옮기기·백업과 바탕 백업의 지우기를 까닭과 함께
막으며, 취소는 `vm.delete`가 있는 사용자가 VM 이름을 입력해야 보내야 한다(SHALL).

#### Scenario: 멈춘 라이브 복원

- **GIVEN** 단계 `paused`, 16 GiB 가운데 8 GiB이고 `error`에 까닭(예: `the VM paused because it could not read the backup`으로 시작하는 글)이 있다
- **WHEN** VM 상세를 연다
- **THEN** 띠에 `50%`와 까닭이 보이고 정지 단추가 막혀 있다(강제 정지와 콘솔은 막지 않는다)

#### Scenario: 취소를 확인한다

- **WHEN** 취소를 누르고 VM 이름을 입력해 확인한다
- **THEN** `{"discard": true}`를 보낸다

#### Scenario: 백업과 바탕 백업

- **GIVEN** VM `web`이 백업 `web-s1`에서 라이브 복원 중이다
- **WHEN** `web`의 백업 탭과 백업 화면을 연다
- **THEN** `web`의 지금 백업 단추와 `web-s1`의 지우기가 까닭과 함께 막혀 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| `live`를 준 복원은 라이브 복원 Task를 만든다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/backups.rs::restore_backup` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/containers.rs::check_op` | `crates/orbivisor-api/tests/backup_stores.rs::store_backup_requests_copy_and_cancel` `crates/orbivisor-api/tests/backups.rs::restore_maps_ride_on_the_task` | 시험 |
| 모든 노드가 백업 저장소 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/vms.rs::cancel_live_restore` | — | 코드 |
| 새 VM 폴더의 전원 권한도 있어야 한다 | `crates/orbivisor-api/src/backups.rs::start_restore` | — | 코드 |
| Task는 빈 대상 볼륨과 켜진 VM을 자기 노드에 만든다 | `crates/orbivisor-api/src/tasks/live_restore.rs::begin` `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/tasks/backup_store.rs::restore` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` | `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` | 시험 |
| 암호화 디스크의 풀 백업과 암호화 VM의 저장소 백업은 Task가 거절한다 | `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/tasks/backup_store.rs::restore` | — | 코드 |
| 게스트는 백업 위의 겹층에서 돈다 | `crates/orbivisor-api/src/tasks/live_restore.rs::wire` `crates/orbivisor-api/src/tasks/live_restore.rs::sources` `crates/orbivisor-qemu/src/cmdline.rs::live_restore_source` | `crates/orbivisor-qemu/src/cmdline.rs::live_restore_wires_backup_overlay_and_target` `crates/orbivisor-driver/tests/qemu_live_restore.rs::live_restore_boots_copies_reconnects_and_pivots` `crates/orbivisor-api/tests/live_restore_tasks.rs::cancel_deletes_the_vm_and_pool_backups_wire_their_chain` | 시험 |
| 배선이 놓인 뒤에만 켠다 | `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-reconciler/src/worker.rs::LIVE_RESTORE_NOT_STARTED` `crates/orbivisor-driver/src/qemu/live_restore.rs::read_wiring` | `crates/orbivisor-reconciler/tests/reconcile.rs::live_restore_vms_start_only_with_their_wiring` | 시험 |
| 게스트가 도는 동안 뒤에서 대상 볼륨을 채운다 | `crates/orbivisor-api/src/tasks/live_restore.rs::step` `crates/orbivisor-api/src/tasks/live_restore.rs::drive` `crates/orbivisor-driver/src/qemu/live_restore.rs::live_restore_jobs` `crates/orbivisor-qemu/src/qmp.rs::blockdev_mirror_active` | `crates/orbivisor-driver/tests/qemu_live_restore.rs::live_restore_boots_copies_reconnects_and_pivots` | 시험 |
| 다 옮기면 갈아타고 보통 VM이 된다 | `crates/orbivisor-api/src/tasks/live_restore.rs::pivot` `crates/orbivisor-api/src/tasks/live_restore.rs::finish` `crates/orbivisor-api/src/tasks/live_restore.rs::release` `crates/orbivisor-api/src/tasks/live_restore.rs::run` | `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` `crates/orbivisord/tests/backup_store.rs::store_backup_live_restore_boots_and_pivots` | 시험 |
| 갈아타지 못한 디스크는 다시 옮긴다 | `crates/orbivisor-api/src/tasks/live_restore.rs::pivot` `crates/orbivisor-driver/src/qemu/live_restore.rs::mark_pivoted` | `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` `crates/orbivisor-qemu/src/cmdline.rs::pivoted_live_restore_disks_attach_their_target` | 시험 |
| 백업을 읽지 못하면 멈췄다가 이어 간다 | `crates/orbivisor-api/src/tasks/live_restore.rs::step` `crates/orbivisor-api/src/tasks/live_restore.rs::PAUSED` `crates/orbivisor-driver/src/qemu/live_restore.rs::live_restore_jobs` | `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` | 시험 |
| 한 걸음이 실패해도 Task는 끝나지 않고 다시 한다 | `crates/orbivisor-api/src/tasks/live_restore.rs::drive` `crates/orbivisor-api/src/tasks/live_restore.rs::wire` | — | 코드 |
| 저장소 백업의 도우미가 죽으면 같은 소켓으로 다시 띄운다 | `crates/orbivisor-api/src/tasks/live_restore.rs::ensure_source` `crates/orbivisor-driver/src/backup_serve.rs::start_backup_serve` `crates/orbivisord/src/backup_serve.rs::run` `crates/orbivisor-qemu/src/cmdline.rs::LIVE_RESTORE_RECONNECT_SECS` | — | 코드 |
| QEMU가 죽으면 재시작 정책과 관계없이 이어서 켠다 | `crates/orbivisor-reconciler/src/worker.rs::on_event` `crates/orbivisor-reconciler/src/worker.rs::record_failure` `crates/orbivisor-api/src/tasks/live_restore.rs::step` | `crates/orbivisor-reconciler/tests/reconcile.rs::live_restore_vms_start_only_with_their_wiring` | 시험 (실기 미확인) |
| orbivisord가 다시 떠도 Task가 이어 간다 | `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks/live_restore.rs::run` `crates/orbivisor-api/src/janitor.rs::decide` | `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` `crates/orbivisord/tests/backup_s3.rs::s3_pauses_and_kills_during_backup_and_live_restore` | 시험 |
| 라이브 복원 Task는 끝날 때까지 백업의 줄을 놓지 않는다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` | — | 코드 |
| 라이브 복원 중의 정지는 강제 정지만 받는다 | `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/snapshots.rs::check_not_restoring` `crates/orbivisor-api/src/tasks/live_restore.rs::step` `crates/orbivisor-reconciler/src/worker.rs::write_power_off` | `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` | 시험 |
| 다시 켜면 같은 노드에서 이어 간다 | `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-reconciler/src/worker.rs::reconcile` | `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` | 시험 |
| 라이브 복원이 쓰는 백업은 지우지 않는다 | `crates/orbivisor-api/src/backups.rs::live_restore_in_use` `crates/orbivisor-api/src/backups.rs::check_backup_idle` | `crates/orbivisor-api/tests/backups.rs::backups_under_a_live_restore_cannot_be_deleted` | 시험 |
| 실패한 Task는 만든 것을 정리하거나 실패로 남긴다 | `crates/orbivisor-api/src/tasks/live_restore.rs::failed` `crates/orbivisor-api/src/tasks/clone.rs::discard` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` | — | 코드 |
| 취소는 버린다는 확인과 지우기 권한을 요구한다 | `crates/orbivisor-api/src/vms.rs::cancel_live_restore` `crates/orbivisor-api/src/tasks/live_restore.rs::request_cancel` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/backup_stores.rs::store_backup_requests_copy_and_cancel` | 시험 |
| 취소는 VM과 새 디스크를 지운다 | `crates/orbivisor-api/src/tasks/live_restore.rs::cancel` | `crates/orbivisor-api/tests/live_restore_tasks.rs::cancel_deletes_the_vm_and_pool_backups_wire_their_chain` | 시험 |
| CLI는 진행을 보이고 버린다는 확인이 있을 때만 취소한다 | `crates/orbivisorctl/src/backup_store.rs::live_restore` | — | 코드 |
| CLI는 `--wait`를 줄 때만 끝까지 기다린다 | `crates/orbivisorctl/src/cli.rs::BackupCmd` `crates/orbivisorctl/src/client.rs::BACKUP_WAIT` `crates/orbivisorctl/src/client.rs::wait_task_watch` | `crates/orbivisord/tests/backup_store.rs::store_backup_live_restore_boots_and_pivots` | 시험 |
| 웹은 전원 권한이 있을 때만 라이브 복원 스위치를 둔다 | `web/src/backups/BackupTable.tsx` | — | 코드 |
| 웹은 라이브 복원 중인 VM에 진행과 취소를 보인다 | `web/src/backups/LiveRestoreStrip.tsx::LiveRestoreStrip` `web/src/vms/actions.ts::availability` `web/src/backups/VmBackups.tsx` `web/src/backups/BackupTable.tsx` | `web/src/backups/storeBackups.test.tsx` `web/src/vms/actions.test.ts` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-23-backup-store2-design.md` §11(도우미·배선·차례·죽거나 끊기면·옛 백업), §13·§14의 해당 줄, §18
  스테이지 5·6과 리뷰 1·2(I2 백업 지우기, I3 갈아타기), 계획 `docs/superpowers/plans/2026-11-23-plan68-backup2.md`의 해당 줄, 안내서
  `docs/guide/backup.md` 라이브 복원 절을 읽었다. `(실기 미확인)`의 까닭: 계획 68의 범위 밖·나중 할 일이 QEMU를 도중에 죽이는 시험은 가짜 하이퍼바이저로만
  했다고 적었다(`docs/architecture.md`의 "계획 68에서 확인하지 못한 것"도 나머지는 가짜 하이퍼바이저로 본다고 한다).
- **문서와 코드의 차이**:
  - 대장 `D-8`, `D-674`, `D-691`(복원도 한도·신뢰·기밀 기술로 거른다는 문서의 말).
  - `docs/guide/backup.md` 라이브 복원의 단계 — `failed`는 취소하거나 새 Task로 잇는다 — 이어 가는 새 Task를 만드는 API가 없다. 새 Task는 취소만 만들고, 같은
    이름의 복원 요청은 409 `name_taken`이다(`crates/orbivisor-api/src/tasks/live_restore.rs::request_cancel`).
  - 웹 스위치의 설명(`web/src/i18n/ko.json`의 `liveRestore.switchOnHint`) — HA는 끝난 뒤부터 지킨다 — 복원은 새 VM의 `spec.ha`를 늘 비우므로 끝난 뒤 HA를 따로 켜야
    한다. 설계 §11.3의 "스펙대로"는 §18 스테이지 5가 "복원처럼 뺌"으로 고쳐 적었다(`crates/orbivisor-api/src/tasks/backup.rs::restore`).
  - 안내서 같은 절의 API 항목 — 노드는 서버가 고른다 — 요청에 `node`가 없을 때의 말이다. API의 `node`와 CLI의 `--node`는 라이브 복원에도 듣고, 노드 칸이 없는 것은
    웹뿐이다(`crates/orbivisor-api/src/backups.rs::restore_store_node`).
  - 안내서 같은 절의 "끝날 때까지 막히는 것" — 마이그레이션·스냅샷·백업·디스크 핫플러그·크기·템플릿·노드 사이 복제·정지·지우기·디스크와 노드 바꾸기를 든다 — VM 복제,
    볼륨 스냅샷, 평탄화, 디스크 옮기기, 내보내기, 백업 API 세션, 펌웨어 초기화, 암호화 전환, 클러스터 사이 옮기기도 409 `vm_restoring`이다
    (`crates/orbivisor-api/src/snapshots.rs::check_not_busy`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - `live`를 준 복원은…: 감사 설명.
  - Task는 빈 대상 볼륨과…: `status.live_restore`의 `backup`·`task`·`started_at`, 만들 때의 단계 `starting`, 볼륨이 빈 것, "이중화 VM을 라이브 복원한다".
  - 배선이 놓인 뒤에만…: 보통 켜기의 나머지 조건(템플릿·복구 보류·백오프)이 라이브 복원 VM에 걸리는 것.
  - 게스트가 도는 동안…: `done_bytes`·`total_bytes`를 적는 것, "진행을 적는 간격", "대상에 쓰지 못해 복사가 끊겼다".
  - 다 옮기면…: "복원의 경고", "갈아탄 뒤의 디스크 I/O 오류"(설계 §11.2가 다음 재시작까지 남는다고 적은 정책이고, 갈아탄 뒤의 QEMU 움직임은 시험이 없다).
  - 갈아타지 못한 디스크는…: `error`의 글, "갈아탔는지 알 수 없는 실패".
  - 백업을 읽지 못하면…: `error`의 글과 30초 간격, "복사 작업만 멈췄다".
  - QEMU가 죽으면…: 겹층에 게스트가 쓴 것이 남는 것, 처음부터 다시 옮기는 것, 갈아타는 중에 죽은 뒤 Task가 끝내는 것, "연달아 죽는다".
  - orbivisord가 다시 떠도…: "VM을 만들기 전에 끊겼다", "노드가 죽었다 돌아온다", 시간 제한이 없는 것.
  - 라이브 복원 중의 정지는…: "게스트가 스스로 꺼졌다". 다시 켜면…: 노드를 바꾸지 않는 것(시험은 노드가 하나다).
  - 라이브 복원이 쓰는 백업은…: 끝나지 않은 Task의 `backup_busy`(시험은 상태 409만 본다).
  - 취소는 버린다는 확인과…: 시험은 확인 없는 400과 409 `vm_not_restoring`만 본다. `vm.delete`, 400의 코드, "받아들인 취소", "실패로 끝난 라이브 복원", "VM이 아직 없다".
  - 취소는 VM과 새 디스크를…: "VM이 꺼지지 않는다", "유동 IP와 권한 기록", 백업이 그대로인 것.
  - CLI는 `--wait`를…: "기다리지 않는다"의 출력, "24시간이 지났다", "함께 쓰지 못하는 옵션". 웹은 라이브 복원 중인…: `vm.delete`가 없을 때.
  - 근거를 `코드`로 둔 까닭: "저장소 백업의 도우미가 죽으면…"은 도우미 시험이 시험 안에서 직접 다시 띄우고, S3 시험(`s3_pauses_and_kills_during_backup_and_live_restore`)은
    옮기기가 먼저 끝나면 도우미를 죽이지 않고 지나간다(명령줄에 키가 없는 것은 도우미 시험이, 300초는 명령줄 시험이 단언한다). "웹은 전원 권한이…"는 시험이 스위치를 켠
    본문만 보고, 권한이 없거나 격리 복원일 때 스위치가 없는 것은 보지 않는다.
- **다루지 않는 것**:
  - 복원 요청의 나머지 검사(이름·풀·네트워크·보안 그룹·노드 고르기), 복원 맵, 새 VM의 MAC·펌웨어·매체, 암호화 백업을 새 키로 되살리는 것 — `backup-restore`. 백업
    지우기의 나머지 — `backups`. 증분 체인 — `incremental-backups`. 기능 `backup-store`와 저장소의 상태 — `backup-stores`. 저장소의 GC와 검증 — `backup-store-upkeep`
  - 라이브 복원 중 409 `vm_restoring`: 디스크·노드 바꾸기와 지우기 — `vm-config`, 핫플러그 — `vm-hotplug`, 매체·디스크 — `vm-disks`, 스냅샷 — `vm-snapshots`
    `volume-snapshots`, 크기 — `volumes`, 옮기기 — `volume-move` `live-migration` `cold-move` `fleet-move`, 복제 — `local-replication` `templates-clones`,
    펌웨어 — `vm-firmware`, 암호화 전환 — `disk-encryption`, 백업 — `backups`, 백업 API 세션 — `backup-api`, 내보내기 — `vm-export`
  - HA가 라이브 복원 VM을 되살리거나 옮기지 않는 것 — `ha-recovery` `ha-groups`. 켜기 실패와 크래시의 백오프·포기의 공통 규칙, `reboot` — `vm-power`. 노드 비우기 —
    `node-maintenance`
  - Task가 서는 줄을 정하는 공통 규칙·이어 가기의 공통 규칙·읽을 권한(`Q-17`·`Q-170`) — `tasks`. 폴더 할당량 — `folder-quotas`
  - DR 실행의 라이브 복원 — `dr-plans` `dr-runs` `dr-failover`, 격리 복원 — `recovery-checks`, 파일 복원 — `file-restore`, QEMU 격리와 파일 설명자 — `qemu-isolation`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장에 있는 것: 배치 검사를 거치지 않고 켜는 묶음 `Q-2`·`Q-714`·`Q-851`·`Q-881`, 강제로 끈 VM의 켜기 `Q-857`, 강화 노드 `Q-915`(암호화 VM의 백업은 위 요구사항대로
    거절된다), NBD 소켓의 권한 `Q-320`, 도우미의 OOM 점수 `Q-324`와 CPU 친화 `Q-342`.
  - 결함 의심(높음): 노드를 클러스터에서 빼면 그 노드의 라이브 복원을 취소할 수 없다. 지금 동작 — 노드를 빼면 리더가 Task를 실패로 끝내지만 VM의
    `status.live_restore`는 그대로다. 취소는 VM의 노드(빠진 노드)에 새 Task를 만들고 리더가 그것도 실패로 끝낸다. VM 지우기와 노드 바꾸기는 409
    `vm_restoring`, 백업 지우기는 409 `backup_in_use`로 남는다. 노드가 오프라인이기만 하면, 도는 Task가 있을 때의 취소는 노드가 돌아와야 실행되고,
    이미 실패로 끝난 라이브 복원이면 취소가 만든 새 Task를 오프라인 유예 뒤 리더가 실패로 끝내 노드가 돌아온 뒤 다시 취소해야 한다. 의심하는 까닭 —
    안내서와 설계 §11.4는 노드를 영영 잃으면 취소하고 다시 복원하라고 한다. 앵커 — `crates/orbivisor-api/src/tasks/live_restore.rs::request_cancel`,
    `crates/orbivisor-api/src/janitor.rs::decide`, `crates/orbivisor-api/src/vms.rs::delete_vm`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(높음): 라이브 복원 도중에 뜬 상태 백업으로 클러스터를 되살리면 그 VM에 남는 길이 VM과 디스크를 지우는 취소뿐이다. 지금 동작 — 상태
    백업에 `status.live_restore`와 끝나지 않은 Task가 들어 있으면, 되살린 뒤 그 Task는 상태만 `failed`로 적히고 실패 정리를 하지 않아 단계가
    `copying` 등으로 남고 이어 갈 Task가 없다. 백업을 뜬 뒤 실제로는 갈아타기까지 끝난 VM이어도 정지·스냅샷·옮기기·지우기가 409이고, 꺼지면 배선이
    없어 노드가 켜지 않는다. 취소는 받아지지만 완성된 VM과 디스크를 지운다(데이터를 잃을 수 있다). 의심하는 까닭 — 되살린 Task의 정리를 하지 않는
    것은 옛 상태를 믿고 볼륨을 지우지 않으려는 의도로 주석에 있지만, 라이브 복원 상태가 남는 것을 다룬 곳이 코드에도 이 capability의 문서에도 없다.
    앵커 — `crates/orbivisor-api/src/restore_hold.rs::fail_restored_tasks`, `crates/orbivisor-reconciler/src/worker.rs::reconcile`,
    `crates/orbivisor-api/src/tasks/live_restore.rs::cancel`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(중간): `pivoting`에서 QEMU가 없으면 대상이 완전한지 다시 보지 않고 겹층을 지운다. 지금 동작 — 단계를 `pivoting`으로 적은 뒤 어느
    디스크의 복사가 대상 쓰기 오류로 끝나고, orbivisord가 그것을 보기 전에(다시 뜨는 중이거나 갈아타기가 시간을 넘긴 사이) QEMU가 끝나면 대상을
    완전한 것으로 보고 배선과 겹층을 지운다. 복사가 끊긴 뒤 게스트가 겹층에만 쓴 것이 사라진다(데이터를 잃을 수 있다). QEMU가 살아 있으면 같은 실패를
    알아보고 `copying`으로 돌아간다. 의심하는 까닭 — 설계 §18 리뷰 1 I3은 `pivoting`부터 대상이 늘 게스트 디스크와 같아 잃는 것이 없다고 보았고, 대상
    쓰기 오류가 남는 경우는 `actively-synced`가 없는 옛 QEMU만 들었다. 앵커 — `crates/orbivisor-api/src/tasks/live_restore.rs::step`,
    `crates/orbivisor-api/src/tasks/live_restore.rs::release`, `crates/orbivisor-driver/src/qemu/live_restore.rs::pivot`. 코드로만 확인, 재현하지
    않음.
  - 결함 의심(중간, 대장 `Q-941`): 평문 VM에 붙인 암호화 디스크는 저장소 백업에서 평문 볼륨으로 되살아난다. 지금 동작 — 저장소 백업은
    디스크마다의 암호화를 기록하지 않고 복원은 백업한 VM 스펙의 `encryption`만 본다. 그래서 `spec.encryption`이 없는 VM에 암호화 볼륨이 붙어 있었으면
    라이브 복원도 거절되지 않고, 겹층과 새 볼륨이 암호화되지 않는다. 보통 복원도 같은 함수라 새 볼륨이 평문이다. 백업과 복원이 끝까지 성공하는 것은
    코드로 이어 본 것이다. 의심하는 까닭 — 안내서는 겹층이 평문이 되므로 암호화 백업의 라이브 복원은 안 된다고 하고, 풀 백업은 디스크 기록을 보아
    거절하거나 새 키로 되살린다. 경고도 없다. 앵커 — `crates/orbivisor-api/src/tasks/backup_store.rs::restore`,
    `crates/orbivisor-api/src/tasks/backup_store.rs::write_backup`, `crates/orbivisor-api/src/vms.rs::check_encrypted_disks`. 코드로만 확인, 재현하지
    않음.
  - 결함 의심(높음): 템플릿의 백업을 라이브 복원하면 끝나지 않는다. 지금 동작 — 요청과 Task가 `spec.template`을 보지 않아 켜진 템플릿을 만들고,
    노드는 템플릿을 켜지 않으며, Task는 단계 `copying`으로 QEMU를 계속 기다린다(취소는 된다). 의심하는 까닭 — `start`는 템플릿을 409
    `vm_is_template`으로 막는다. 앵커 — `crates/orbivisor-api/src/backups.rs::start_restore`, `crates/orbivisor-api/src/tasks/clone.rs::create_vm`,
    `crates/orbivisor-reconciler/src/worker.rs::TEMPLATE_NOT_STARTED`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(중간): 라이브 복원이 유지보수 노드·아키텍처·배치 규칙도 보지 않는다. 지금 동작 — `Q-2` 묶음에 적힌 네 가지 말고 이 셋도 요청이나
    Task에서 보는 곳을 찾지 못했다. 노드를 고를 때는 온라인인지와 저장소·풀을 쓸 수 있는지(증인 노드, 풀의 노드 목록, 풀 상태)만 본다. 의심하는 까닭
    — `start`는 셋을 모두 본다. 뿌리는 `Q-2` 묶음과 같다. 앵커 — `crates/orbivisor-api/src/backups.rs::restore_store_node`,
    `crates/orbivisor-types/src/storage.rs::pool_usable_on`, `crates/orbivisor-api/src/vms.rs::start_spec`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(중간): 라이브 복원 중에 HA를 켠 VM은 옮겨 달라는 상태에서 멈춘 채 남는다. 지금 동작 — VM이 `max_restart`를 넘겨 죽거나, 디스크가 공유
    풀에 있어 HA 검사의 `restart_elsewhere`가 그 VM을 고르면 노드는 QEMU를 다시 켜지 않고(뒤의 것은 도는 QEMU를 끝내고) 옮겨 달라고 적는다. 리더는
    라이브 복원 중인 VM을 옮기지 않고 노드는 그 표시가 있는 동안 켜지 않아, 강제 정지 뒤 다시 켤 때까지 멈춘다. 의심하는 까닭 — 설계 §11.4는 QEMU가
    죽으면 같은 노드에서 같은 겹층으로 다시 켠다고 하고, 안내서는 HA가 라이브 복원 VM을 옮기지 않는다고 한다. 검사의 대상을 고르는 곳은 라이브 복원을
    보지 않는다. 앵커 — `crates/orbivisor-api/src/ha.rs::relocating`, `crates/orbivisor-api/src/ha_health.rs::restart_elsewhere`,
    `crates/orbivisor-reconciler/src/worker.rs::record_crash`, `crates/orbivisor-reconciler/src/worker.rs::evict`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(중간): 라이브 복원 중에 저장소의 S3 자격 증명이나 CA를 바꿔도 도는 도우미는 옛 것을 쓴다. 지금 동작 — 도우미는 띄울 때 받은 설정으로
    돌고, 실행기는 도우미가 살아 있으면 다시 띄우지 않는다. 옛 자격 증명을 막으면 읽기가 실패해 VM이 `paused`에 머물고, 도우미가 끝나야 새 설정으로
    뜬다. 의심하는 까닭 — 저장소 고치기는 자격 증명과 CA를 바꾸게 하면서 도는 라이브 복원을 알리지 않고, 다른 저장소 Task는 열 때마다 지금 설정을
    읽는다. 앵커 — `crates/orbivisor-api/src/tasks/live_restore.rs::ensure_source`, `crates/orbivisor-api/src/backup_stores.rs::patch_store`.
    코드로만 확인, 재현하지 않음.
  - 결함 의심(중간): 갈아타는 사이에 받은 취소가 사라질 수 있다. 지금 동작 — 갈아탄 뒤의 정리는 취소 표시를 보지 않고 `status.live_restore`를 지워
    Task가 성공하고 VM이 남는다. 의심하는 까닭 — API는 202로 취소를 받았다고 답했다. 앵커 — `crates/orbivisor-api/src/tasks/live_restore.rs::finish`.
    코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 백업 지우기 Task가 아직 VM을 만들지 않은 라이브 복원을 보지 않는다. 지금 동작 — 복원과 지우기 요청이 엇갈려 둘 다 받아지고 서로
    다른 노드가 맡으면, 지우기 Task는 끝나지 않은 보통 복원 Task와 이미 있는 라이브 복원 VM만 확인하고 백업을 지운다. 라이브 복원은 실패하거나, VM이
    생긴 뒤라면 `the backup was deleted`를 되풀이한다. 의심하는 까닭 — 같은 자리에서 보통 복원 Task는 확인해 지우기를 실패로 끝낸다. 앵커 —
    `crates/orbivisor-api/src/tasks/backup.rs::delete`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 실패한 라이브 복원의 취소가 같은 백업의 다른 라이브 복원을 기다린다. 지금 동작 — 취소를 맡은 새 Task도 백업의 줄에 서므로, 같은
    노드에서 같은 백업의 다른 라이브 복원이 돌면 그것이 끝날 때까지 VM이 지워지지 않는다. 의심하는 까닭 — 취소는 백업을 읽지 않으므로 기다릴 까닭이
    없고, 줄에 세우는 까닭으로 주석이 든 것은 백업 지우기를 막는 것이다. 앵커 — `crates/orbivisor-api/src/tasks.rs::queue`,
    `crates/orbivisor-api/src/tasks/live_restore.rs::request_cancel`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 옮기는 사이 orbivisord가 다시 뜨면 복원의 경고가 사라진다. 지금 동작 — 경고는 메모리에만 있어 다시 뜬 뒤 이어 간 Task는 경고
    없이 `succeeded`가 된다. 의심하는 까닭 — 비운 CD-ROM이나 바뀐 주소는 운영자가 고쳐야 할 것이고, Task는 다시 떠도 이어 가는 것으로 설계했다. 앵커
    — `crates/orbivisor-api/src/tasks/live_restore.rs::run`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): I/O 오류로 멈춘 까닭을 늘 백업을 읽지 못한 것으로 적는다. 지금 동작 — 겹층은 쓰기 오류에도 멈추므로 상태 디렉터리가 가득 차도
    단계 `paused`와 같은 글일 수 있다. 의심하는 까닭 — 글은 백업을 다시 읽을 수 있으면 이어 간다고 안내해 원인과 다른 곳을 보게 한다. 앵커 —
    `crates/orbivisor-api/src/tasks/live_restore.rs::step`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 취소가 대상 볼륨을 지우지 못해도 디스크를 지웠다고 한다. 지금 동작 — 볼륨 지우기의 실패는 경고 로그만 남고 Task의 오류는 VM과
    디스크를 지웠다는 글이다. 의심하는 까닭 — 안내서는 남김없이 지운다고 한다. 앵커 — `crates/orbivisor-api/src/tasks/live_restore.rs::cancel`.
    코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 라이브 복원이 끝나거나 취소돼도 도우미의 로그 파일이 남는다. 지금 동작 — 정리는 소켓과 pid 파일만 지우고 데이터 디렉터리의
    `backup-run`에 있는 `lr-<vm>.log`는 지우지 않는다. 그 디렉터리를 치우는 다른 코드도 찾지 못했다. 의심하는 까닭 — 안내서는 취소가 도우미까지
    남김없이 지운다고 한다. 앵커 — `crates/orbivisor-api/src/tasks/live_restore.rs::release`,
    `crates/orbivisor-driver/src/backup_serve.rs::stop_backup_serve`. 코드로만 확인, 재현하지 않음.
  - 의문(중간): `stop`은 409인데 `reboot`과 `PUT`의 전원 끄기는 막지 않는다. 지금 동작 — `reboot`은 라이브 복원 중에도 받아 껐다가 같은 배선으로 켜고
    갈아타지 않은 디스크를 처음부터 다시 옮긴다. `PUT`의 `spec.power: stopped`도 라이브 복원을 까닭으로 막지 않는다. 의심하는 까닭 — 의도인지 분명히
    적은 곳을 찾지 못했다. 막는 함수의 주석에 있는 "강제 정지와 다시 켜기는 된다"의 다시 켜기가 `reboot`인지 `start`인지 알 수 없다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::act_on_vm`, `crates/orbivisor-api/src/snapshots.rs::check_not_restoring`. 코드로만 확인, 재현하지 않음.
  - 의문(낮음): 단계가 `failed`인 VM의 `start`를 받는다. 지금 동작 — `start`는 단계를 보지 않아 202를 주지만 노드는 `failed`인 VM을 켜지 않으므로
    Task `vm-start`가 기본 제한 시간 600초 뒤에 실패한다. 의심하는 까닭 — 켜지지 않을 것을 요청 때 알 수 있는데 거절하지 않는다. 템플릿은 같은
    자리에서 409로 거절한다. 앵커 — `crates/orbivisor-api/src/vms.rs::act_on_vm`, `crates/orbivisor-reconciler/src/worker.rs::reconcile`. 코드로만
    확인, 재현하지 않음.
