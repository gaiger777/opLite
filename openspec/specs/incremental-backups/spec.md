# incremental-backups

> 기준 main `419a61f6` (2026-12-30) · 도메인 protection · 계보 계획 40, 42, 55, 58, 59, 68, 103, 121, 177, 194 · 안내서 `docs/guide/backup.md#백업과-복원`

## Purpose

증분 백업은 실행 중인 VM의 디스크에서 앞 백업 뒤로 바뀐 부분만 읽는 백업이다. 노드는 QEMU의 dirty bitmap(바뀐 블록을 따라가는 표)을 디스크마다
두어 바뀐 곳을 안다. 이 스펙은 백업을 청하는 운영자와 백업 작업이 언제 증분을 얻고 언제 전체를 얻는지, 노드가 비트맵을 언제 만들고 지우고
이어 가는지, 풀과 저장소의 증분이 앞 백업에 어떻게 기대는지를 적는다.

## Requirements

### Requirement: 증분은 모든 노드가 기능을 알 때만 청할 수 있다

API는 `incremental`이 `true`인 백업 요청을 기능 `incremental-backup`을 알리지 않는 노드가 하나라도 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있다

- **GIVEN** 기능 목록이 빈 노드 `old`가 클러스터에 있다
- **WHEN** `incremental: true`로 백업을 청한다
- **THEN** 409 `cluster_upgrading`이고 문구는 `some nodes do not support incremental backup yet (old); upgrade them first`이며 백업을 만들지 않는다
- **AND** `incremental` 없이 청한 백업은 받는다

#### Scenario: 모든 노드가 안다

- **WHEN** 모든 노드가 `incremental-backup`을 알리는 클러스터에 `incremental: true`로 청한다
- **THEN** 백업의 `spec.incremental`이 `true`다. 청하지 않은 백업에는 이 칸이 없다

### Requirement: 증분을 할 수 없으면 전체로 하고 까닭을 적는다

백업 Task는 증분을 청한 백업이 이 스펙이 정한 증분의 조건에 맞지 않으면 전체로 백업하며 까닭을 `status.full_reason`에 적고, 조건을 보는 데 쓰는 비트맵 목록이나 볼륨 크기를 읽지 못하면 실패해야 한다(SHALL).

#### Scenario: 첫 백업

- **GIVEN** 실행 중인 VM `web`의 백업이 풀 `bk`에 없다
- **WHEN** `bk`에 증분을 청한다
- **THEN** 백업은 `ready`이고 `status.parent`가 없으며 `status.full_reason`은 `no earlier backup of this VM in pool "bk"`다

#### Scenario: 청하지 않은 전체

- **WHEN** `incremental` 없이 백업한다
- **THEN** `status.full_reason`이 없다

#### Scenario: 비트맵을 읽지 못한다

- **WHEN** 앞 백업이 있는데 QEMU에서 비트맵 목록을 읽지 못한다
- **THEN** 전체로 바꾸지 않고 Task가 `cannot read dirty bitmaps: …`로 실패한다

#### Scenario: 볼륨 크기를 읽지 못한다

- **WHEN** 비트맵은 맞는데 디스크 `root`의 크기를 스토리지에서 읽지 못한다
- **THEN** 전체로 바꾸지 않고 Task가 `cannot read size of volume "root": …`로 실패한다

#### Scenario: 커널을 공유하는 컨테이너

- **WHEN** 노드와 커널을 공유하는 컨테이너의 증분 백업을 요청한다
- **THEN** 전체 백업으로 진행하고 `full_reason`에 `changed blocks of a container are not tracked`를 적는다

### Requirement: 앞 백업은 모든 디스크의 비트맵이 가리키는 백업이다

백업 Task는 모든 디스크에 백업 비트맵이 정확히 하나씩 같은 이름으로 있고 기록 중이며 온전하고, 그 이름이 같은 VM·같은 풀(또는 같은 저장소)의 `ready` 백업을 가리킬 때만 그 백업을 증분의 앞 백업으로 써야 한다(SHALL).

#### Scenario: 비트맵이 없는 디스크

- **WHEN** 두 디스크 가운데 `disk1`에 백업 비트맵이 없는 VM에 증분을 청한다
- **THEN** 전체로 하고 까닭은 `no dirty bitmap on disk1`이다

#### Scenario: 믿을 수 없는 비트맵

- **WHEN** `disk1`의 비트맵이 inconsistent이거나 `disk0`의 비트맵이 기록하지 않는다
- **THEN** 전체로 하고 까닭은 `dirty bitmap on disk1 is inconsistent`나 `dirty bitmap on disk0 is inconsistent`다

#### Scenario: 비트맵이 백업과 맞지 않는다

- **WHEN** 디스크마다 비트맵의 이름이 다르거나, 한 디스크에 백업 비트맵이 둘이거나, 이름이 가리키는 백업이 `bk`에 `ready`로 없다
- **THEN** 전체로 하고 까닭은 `dirty bitmaps do not match a ready backup in pool "bk"`다

#### Scenario: 두 곳에 번갈아 백업한다

- **GIVEN** 실행 중인 VM을 풀 `bk`에, 이어서 저장소 `st`에 백업했고 둘 다 앞 백업이 있다
- **WHEN** 다시 `bk`에 증분을 청한다
- **THEN** 비트맵이 `st`의 백업 것 하나뿐이라 전체로 한다

#### Scenario: 디스크를 다른 풀로 옮겼다

- **GIVEN** 백업한 VM의 디스크 `disk0`을 다른 풀로 옮겼다
- **WHEN** 증분을 청한다
- **THEN** 새 사본에는 비트맵이 없어 모든 디스크를 전체로 담는다
- **AND** 까닭은 실행 중에 옮겨 아직 끄지 않았으면 `no dirty bitmap on disk0-mv`이고, 꺼진 채 옮긴 뒤 켰으면 `no dirty bitmap on disk0`이다

### Requirement: 디스크가 앞 백업과 같아야 증분이다

백업 Task는 디스크의 볼륨 이름과 차례, 가상 크기가 앞 백업에 적힌 것과 하나라도 다르거나 마지막 이중화 전환이 기준 백업 시각과 같은 초 또는 그 뒤이면 전체로 백업해야 한다(SHALL).

#### Scenario: 앞 백업을 만든 뒤 보조로 넘어갔다

- **GIVEN** 실행 중인 VM이 `swapped` 백업을 만든 뒤 이중화한 다른 노드로 넘어갔다가 돌아왔다
- **WHEN** 디스크 이름과 크기가 같은 채로 풀 또는 저장소에 증분을 요청한다
- **THEN** 앞 백업을 사용하지 않고 전체를 읽으며 `full_reason`은 `the VM moved to its second copy since backup "swapped"`다

#### Scenario: 백업과 장애 전환의 초가 같다

- **WHEN** 기준 백업의 `created_at`이 100초이고 `status.ft.last_failover.at`이 100001밀리초다
- **THEN** 초 단위 비교에서 같으므로 전체를 읽는다
- **AND** 전환 기록은 있으나 기준 백업의 시각이 없어도 기준 시각을 0으로 본다

#### Scenario: 디스크를 늘렸다

- **GIVEN** 앞 백업 `case5`에 적힌 둘째 디스크의 크기가 지금과 다르다
- **WHEN** 증분을 청한다
- **THEN** 전체로 하고 까닭은 `disks changed since backup "case5"`다

#### Scenario: 볼륨을 바꿔 끼웠다

- **WHEN** 크기는 같지만 앞 백업의 둘째 디스크가 다른 볼륨이다
- **THEN** 전체로 하고 까닭은 `disks changed since backup "<앞 백업>"`이다

#### Scenario: 실행 중 디스크를 붙였다

- **GIVEN** 디스크 하나인 실행 중 VM을 백업한 뒤 둘째 디스크를 실행 중에 붙였다
- **WHEN** 증분을 청한다
- **THEN** 새 디스크에 비트맵이 없어 `no dirty bitmap on disk1`로 두 디스크를 전체로 담는다
- **AND** 그 백업이 두 디스크에 비트맵을 두어 그다음 증분은 이 백업을 부모로 쓴다

### Requirement: 풀 증분의 부모는 이 노드에서 읽을 수 있어야 한다

백업 Task는 풀에 있는 부모가 다른 노드에 적혀 있거나 이 노드의 풀에 그 매니페스트가 없으면 비트맵이 맞아도 전체로 백업해야 한다(SHALL).

#### Scenario: VM이 다른 노드로 옮겨졌다

- **GIVEN** 공유가 아닌 풀의 부모 `b1`의 `status.node`가 다른 노드다
- **WHEN** 증분을 청한다
- **THEN** 전체로 하고 까닭은 `backup "b1" is stored on another node`다

#### Scenario: 부모의 파일이 없다

- **WHEN** 부모 `b2`의 디렉터리에 `manifest.json`이 없다
- **THEN** 전체로 하고 까닭은 `files of backup "b2" are missing on this node`다

#### Scenario: 공유 풀

- **GIVEN** 백업 풀이 NFS처럼 공유라 부모에 `status.node`가 없다
- **WHEN** VM이 다른 노드로 라이브 마이그레이션된 뒤 증분을 청한다
- **THEN** 옮겨 온 노드에서 같은 부모 뒤로 증분을 한다

### Requirement: 저장소 증분의 base는 검증에 실패하지 않은 읽을 수 있는 백업이다

백업 Task는 저장소에 있는 base의 검증이 `failed`이거나 base의 매니페스트와 인덱스를 저장소에서 읽지 못하면 디스크 전체를 읽어야 한다(SHALL).

#### Scenario: 검증에 실패한 base

- **GIVEN** 비트맵이 가리키는 백업의 `status.verify.state`가 `failed`다
- **WHEN** 증분을 청한다
- **THEN** `status.base`가 없고 까닭은 `a chunk of the base backup failed verification`이다

#### Scenario: 인덱스를 읽지 못한다

- **WHEN** 저장소가 base `f1`의 인덱스를 돌려주지 못한다
- **THEN** 전체를 읽고 까닭은 `cannot read backup "f1" from the store: …`다

### Requirement: 꺼진 VM과 암호화 디스크의 풀 백업은 늘 전체다

백업 Task는 VM이 꺼져 있으면 풀이든 저장소든, 디스크가 하나라도 암호화돼 있으면 풀 백업을 전체로 해야 한다(SHALL).

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM을 증분으로 두 번 백업한다
- **THEN** 둘 다 `status.parent`가 없고 `status.full_reason`은 `VM is stopped`다

#### Scenario: 암호화 디스크를 풀에

- **WHEN** 암호화 디스크가 있는 실행 중 VM을 풀에 증분으로 청한다
- **THEN** 전체로 하고 까닭은 `the VM's disks are encrypted`다

#### Scenario: 암호화 디스크를 저장소에

- **WHEN** 같은 VM을 저장소에 증분으로 청하고 base의 조건이 모두 맞다
- **THEN** 바뀐 청크만 읽는다

### Requirement: 이어진 증분이 한도에 닿으면 전체로 한다

백업 Task는 `spec.max_chain`이 있고 앞 백업까지 거슬러 이어진 증분이 이미 그 수이면 전체로 백업해야 한다(SHALL).

#### Scenario: 풀의 체인

- **GIVEN** `max_chain`이 2이고 전체 `b1` 위에 증분 `b2`, `b3`이 있다
- **WHEN** `b4`를 증분으로 청한다
- **THEN** 전체로 하고 까닭은 `chain already has 2 incremental backup(s)`다
- **AND** 다음 `b5`는 `b4`를 부모로 한 증분이다

#### Scenario: 저장소의 이어진 증분

- **WHEN** 저장소에서 base를 따라 비트맵으로 읽은 백업이 2개 이어졌고 그 기록이 남아 있으며 `max_chain`이 2다
- **THEN** 전체를 읽고 까닭은 `the last 2 backups read only changed blocks; reading the whole disks`다

#### Scenario: 손으로 만든 백업

- **WHEN** `backup create --incremental`로 만든 백업이라 `max_chain`이 없다
- **THEN** 증분의 수를 세지 않는다

### Requirement: 풀의 증분은 바뀐 블록만 담고 부모로 이어진다

노드는 풀의 증분을 디스크마다 backing 파일이 없는 `disk{i}.qcow2`에 부모 뒤로 바뀐 블록만 쓰고, 부모의 id를 `status.parent`와 버전 2 매니페스트에 적어야 한다(SHALL).

#### Scenario: 전체 위에 증분 둘

- **GIVEN** 실행 중인 VM의 전체 백업 `b1`이 있다
- **WHEN** `b2`와 `b3`을 증분으로 만든다
- **THEN** `b2`의 `status.parent`는 `b1`, `b3`의 것은 `b2`이고, `b2`의 `manifest.json`은 `version`이 2이고 `parent`가 `b1`의 id다
- **AND** 전체 백업의 매니페스트는 `version`이 1이고 `parent`가 없다

#### Scenario: 크기

- **WHEN** 조금만 바뀐 VM을 증분으로 백업한다
- **THEN** `status.disks`의 `stored_bytes`는 그 증분 파일의 크기이고, 이 백업을 복원한 디스크는 원본과 같다

#### Scenario: 펌웨어

- **WHEN** TPM이 있는 UEFI VM을 증분으로 백업한다
- **THEN** UEFI 변수와 TPM 상태는 바뀌지 않았어도 통째로 담는다

### Requirement: 저장소의 증분은 바뀐 청크만 읽고 혼자 복원된다

노드는 저장소의 증분에서 비트맵이 바뀌었다고 알린 청크만 읽고 나머지 청크의 id를 base의 인덱스에서 옮겨, base 없이도 복원되는 완전한 인덱스를 써야 한다(SHALL).

#### Scenario: 청크 하나만 바뀌었다

- **GIVEN** 12 MiB 디스크의 저장소 백업 `f1`이 있고 그 뒤 둘째 4 MiB 청크만 바뀌었다
- **WHEN** `i1`을 증분으로 만든다
- **THEN** `status.base`는 `f1`, `store_stats.read_bytes`는 4 MiB, `new_chunks`는 1, `reused_chunks`는 2다

#### Scenario: base를 지운 뒤 복원

- **WHEN** `f1`을 지우고 `i1`을 새 VM으로 복원한다
- **THEN** 디스크의 내용이 `i1`을 만든 때와 같다

#### Scenario: 0이 된 청크

- **WHEN** 바뀐 청크를 QEMU가 0이라고 알린다
- **THEN** 읽지 않고 0 청크로 적는다

### Requirement: 새 비트맵은 백업과 같은 시점에 시작한다

노드는 실행 중인 VM을 백업할 때 이름이 `opl-{백업 id, 하이픈 없음}`인 비트맵을 모든 디스크에 백업이 담는 시점과 같은 시점으로 만들어야 한다(SHALL).

#### Scenario: 풀의 증분

- **WHEN** 디스크가 둘인 VM의 증분을 시작한다
- **THEN** 두 디스크의 비트맵 만들기와 백업 작업 시작이 QMP `transaction` 하나에 들어간다
- **AND** 비트맵은 qcow2 디스크면 이미지에 저장되고(`persistent`) raw 디스크면 저장되지 않는다

#### Scenario: 블록 풀의 전체

- **WHEN** LVM-thin·ZFS·RBD 디스크의 실행 중 VM을 풀에 전체로 백업한다
- **THEN** VM을 멈춰 블록 스냅샷을 찍고, 이어서 실행하기 전에 비트맵을 만든다

#### Scenario: 저장소

- **WHEN** 실행 중인 VM을 저장소에 백업한다
- **THEN** 시점을 고정하는 `transaction`에서 새 비트맵을 만들고, 그때까지의 부모 비트맵을 꺼진 임시 비트맵 `opl-fl-point`에 옮겨 바뀐 곳을 그것으로 읽는다
- **AND** 시점 뒤의 게스트 쓰기는 이번 백업에 들어가지 않고 새 비트맵에 남는다

### Requirement: 성공한 백업은 자기 비트맵 하나만 남긴다

노드는 비트맵을 두는 실행 중 VM의 백업이 성공하고 디스크 읽기까지 닫히면 증분을 청하지 않은 전체 백업이었어도 디스크에서 다른 백업의 비트맵을 지우고, 이름이 백업 비트맵의 꼴이 아닌 비트맵은 남겨야 한다(SHALL).

#### Scenario: 전체를 두 번 한 뒤의 증분

- **GIVEN** 저장소에 `f1`, `f2`를 전체로 백업했다
- **WHEN** `i1`을 증분으로 청한다
- **THEN** 디스크의 비트맵은 `f2`의 것 하나였고 `i1`의 `status.base`는 `f2`다

#### Scenario: 복제 비트맵과 함께

- **GIVEN** 디스크에 로컬 디스크 복제의 비트맵 `opl-repl-…`이 있다
- **WHEN** 증분 `b2`와 전체 `b3`을 차례로 만든다
- **THEN** `b2`는 앞 백업에서 증분이고, 끝에는 복제 비트맵과 `b3`의 비트맵만 남는다

#### Scenario: 비트맵을 두지 않는 백업

- **GIVEN** `b1`의 비트맵이 있는 실행 중 VM이고, `incremental-backup`을 모르는 노드가 클러스터에 들어왔다
- **WHEN** 풀에 `b2`를 백업한다
- **THEN** `b2`는 `ready`이고 새 비트맵을 만들지 않으며 `b1`의 비트맵은 지우지 않는다

#### Scenario: 저장소 백업의 읽기를 닫지 못했다

- **GIVEN** `f1`의 비트맵이 있는 실행 중 VM이다
- **WHEN** 저장소 백업 `i1`이 매니페스트까지 쓴 뒤 디스크 내보내기를 닫지 못한다
- **THEN** `i1`은 `ready`이고 로그에 경고가 남으며, `i1`의 비트맵을 지우고 `f1`의 비트맵을 남긴다
- **AND** 다음 증분은 `f1`을 base로 쓴다

### Requirement: 꺼진 VM의 백업은 qcow2 디스크에 비트맵을 둔다

노드는 꺼진 VM의 백업이 디스크를 다 읽으면 qcow2 디스크에서 다른 백업의 비트맵을 지우고 이 백업의 비트맵을 두며, raw 디스크에는 아무것도 하지 않아야 한다(SHALL).

#### Scenario: qcow2와 raw

- **GIVEN** 꺼진 VM에 qcow2 디스크 `root`와 raw 디스크 `data`가 있다
- **WHEN** `s1`, `s2`를 차례로 백업한다
- **THEN** `root`의 이미지에는 `s2`의 비트맵 하나만 있고 `data`는 raw 그대로다

#### Scenario: 켠 뒤의 증분

- **GIVEN** qcow2 디스크만 있는 VM을 꺼진 채 풀에 백업한 뒤 켰다
- **WHEN** 증분을 청한다
- **THEN** 꺼진 때의 백업을 부모로 증분을 한다

### Requirement: 비트맵을 두면 안 되는 디스크에는 두지 않는다

노드는 풀 백업에서 `incremental-backup`을 모르는 노드가 있거나 VM이 템플릿이거나 디스크가 연결 복제의 기반이면, 저장소 백업에서 VM이 템플릿이면 비트맵을 만들지 않아야 한다(SHALL).

#### Scenario: 청한 뒤 옛 노드가 들어왔다

- **GIVEN** 증분을 청한 뒤 Task가 돌기 전에 기능을 모르는 노드가 들어왔다
- **WHEN** 풀 백업 Task가 돈다
- **THEN** 백업은 성공하고 까닭은 `some nodes do not support incremental backups yet`이며 디스크에 비트맵이 없다

#### Scenario: 템플릿

- **WHEN** 템플릿을 풀에 백업한다(연결 복제가 아직 없어도 같다)
- **THEN** 기반 qcow2 파일은 1바이트도 바뀌지 않는다

### Requirement: 풀 백업과 꺼진 VM의 백업은 비트맵을 만들지 못해도 성공한다

노드는 실행 중인 VM을 풀에 전체로 백업하거나 꺼진 VM을 풀이나 저장소에 백업할 때 QEMU나 `qemu-img`가 비트맵 만들기를 거절하면 비트맵 없이 백업을 끝내야 한다(SHALL).

#### Scenario: 스냅샷과 함께 만들지 못한다

- **GIVEN** 실행 중인 qcow2 VM의 임시 스냅샷과 비트맵을 함께 만드는 명령을 QEMU가 거절한다
- **WHEN** 풀에 전체 백업 `b2`를 만든다
- **THEN** 비트맵 없이 스냅샷을 다시 찍어 `b2`가 `ready`가 되고 앞 백업의 비트맵도 남지 않는다
- **AND** 다음 증분 요청은 `no dirty bitmap on disk0`으로 전체다

#### Scenario: 블록 풀의 디스크에 만들지 못한다

- **WHEN** 블록 풀 디스크의 실행 중 VM을 풀에 전체로 백업하는데, VM을 멈춘 동안 QEMU가 비트맵 만들기를 거절한다
- **THEN** 이미 찍은 블록 스냅샷으로 백업을 이어 `ready`가 되고 앞 백업의 비트맵도 남지 않는다

#### Scenario: 꺼진 디스크에 두지 못한다

- **WHEN** 꺼진 VM을 풀이나 저장소에 백업하는데 qcow2 디스크에 비트맵을 두는 `qemu-img`가 실패한다
- **THEN** 로그에 경고만 남기고 백업은 `ready`다

### Requirement: 디스크 하나라도 다 쓰지 못하면 그 증분은 실패한다

노드는 풀의 증분에서 디스크 하나의 백업 작업이 실패하면 나머지 작업을 취소하고, 대상 파일을 닫지 못해도 그 증분을 실패로 끝내야 한다(SHALL).

#### Scenario: 한 디스크의 작업이 실패한다

- **WHEN** 두 디스크 가운데 하나의 작업이 `No space left on device`로 끝난다
- **THEN** 다른 작업을 취소하고 먼저 실패한 작업의 오류로 실패한다

#### Scenario: 대상 파일을 닫지 못한다

- **WHEN** 작업은 모두 성공했지만 QEMU가 대상 노드를 닫지 못한다
- **THEN** 증분은 실패이고 부모의 비트맵은 남는다

### Requirement: 실패한 백업은 앞 백업의 비트맵을 남긴다

노드는 실행 중인 VM의 디스크를 읽다가 백업이 실패하면 새 비트맵만 지워 다음 증분이 마지막으로 성공한 백업에서 이어지게 해야 한다(SHALL).

#### Scenario: 증분이 실패한 다음

- **GIVEN** `b1` 뒤의 증분 `bad`가 작업 오류로 실패했다
- **WHEN** 증분 `again`을 청한다
- **THEN** 디스크에는 `b1`의 비트맵만 있었고 `again`의 `status.parent`는 `b1`이다

#### Scenario: 전체가 실패한 다음

- **WHEN** 실행 중인 VM의 전체 백업이 임시 스냅샷을 내보내다 실패한다
- **THEN** 새 비트맵만 지워지고 `b1`의 비트맵은 남는다

#### Scenario: 저장소에 쓰다 실패한다

- **WHEN** 저장소의 증분이 청크를 올리다 실패한다
- **THEN** 새 비트맵을 지우고 base의 비트맵은 기록을 이어 간다

#### Scenario: 바뀐 블록을 다 쓴 뒤 실패한다

- **WHEN** 풀의 증분이 바뀐 블록을 다 써서 부모의 비트맵을 지운 뒤, 매니페스트를 쓰다 실패한다
- **THEN** 백업은 `failed`이고 다음 증분 요청은 맞는 비트맵이 없어 전체다

#### Scenario: 노드 데몬이 다시 떴다

- **WHEN** 실행 중인 VM의 백업을 하던 데몬이 다시 떠 그 백업이 `failed`가 된다
- **THEN** 저장소 백업이면 새 비트맵을 지워 다음도 증분이고, 풀 백업이면 비트맵이 둘 남아 다음은 전체다

### Requirement: 지워지는 부모 위에는 쌓지 않는다

백업 Task는 고른 앞 백업을 먼저 백업의 기록에 적은 다음, 그 앞 백업을 지우는 Task가 끝나지 않았거나 앞 백업이 `ready`가 아니면 전체로 백업해야 한다(SHALL).

#### Scenario: 부모를 지우는 중이다

- **GIVEN** `b1`을 지우는 `backup-delete` Task가 다른 노드에서 돌고 있다
- **WHEN** `b1`의 비트맵이 있는 VM에 증분을 청한다
- **THEN** 전체로 하고 까닭은 `backup "b1" is being deleted`이며 `status.parent`가 없다

#### Scenario: 만드는 사이 부모가 없어졌다

- **WHEN** 풀의 증분이 매니페스트를 쓴 뒤 보니 부모 `b1`의 기록이 없다
- **THEN** `parent backup "b1" was deleted during the backup`으로 실패하고, 백업 비트맵을 모두 지워 다음은 전체다

### Requirement: qcow2 디스크의 비트맵만 재시작 뒤에 남는다

노드는 qcow2 디스크의 백업 비트맵을 이미지에 저장해 VM을 껐다 켜도 이어 쓰고, raw 디스크의 비트맵은 QEMU가 끝나면 잃어야 한다(SHALL).

#### Scenario: raw 디스크를 껐다 켰다

- **GIVEN** raw 디스크가 있는 실행 중 VM을 백업했다
- **WHEN** VM을 껐다 켠 뒤 증분을 청한다
- **THEN** 그 디스크에 비트맵이 없어 전체로 한다

#### Scenario: qcow2 디스크를 껐다 켰다

- **WHEN** qcow2 디스크만 있는 VM을 정상으로 껐다 켠 뒤 증분을 청한다
- **THEN** 끄기 전의 비트맵으로 증분을 한다

### Requirement: 깨진 비트맵은 막기 전에 지운다

노드는 QEMU가 비정상으로 끝나 inconsistent로 남은 `opl-` 비트맵을 VM을 켤 때와 마이그레이션·실행 중 크기 바꾸기 앞에서 지우고, 디렉터리·NFS·CephFS 풀의 꺼진 qcow2 디스크는 크기를 바꾸기 전에 `opl-` 비트맵을 모두 지워야 한다(SHALL).

#### Scenario: QEMU가 죽은 뒤 켰다

- **GIVEN** 백업 비트맵이 있는 qcow2 디스크를 쓰던 QEMU가 `SIGKILL`로 끝났다
- **WHEN** VM을 다시 켠다
- **THEN** 그 비트맵이 지워지고, 크기 늘리기와 마이그레이션이 비트맵 때문에 막히지 않는다
- **AND** 다음 증분 요청은 `no dirty bitmap on disk0`으로 전체다

#### Scenario: 죽은 채로 크기를 늘린다

- **WHEN** 같은 디스크를 VM이 꺼진 채 2 GiB로 늘린다
- **THEN** 비트맵을 지운 뒤 크기가 바뀐다

#### Scenario: CephFS에서 정상 비트맵이 있는 디스크 크기를 늘린다

- **GIVEN** VM이 꺼져 있고 CephFS의 qcow2 디스크에 온전한 `opl-` 비트맵과 다른 이름의 비트맵이 있다
- **WHEN** 파일 드라이버로 크기를 늘린다
- **THEN** 크기를 늘리기 전에 `opl-`로 시작하는 비트맵만 모두 지운다

### Requirement: 라이브 마이그레이션은 비트맵을 함께 옮긴다

보내는 노드는 로컬 복제본을 따라잡는 경우가 아니면 공유 qcow2 디스크의 비트맵을 이미지로, raw 디스크나 다른 이미지로 미러하는 디스크의 비트맵을 QEMU의 `dirty-bitmaps` 능력으로 넘겨야 한다(SHALL).

#### Scenario: raw 디스크가 있다

- **GIVEN** 저장되지 않는 `opl-` 비트맵이 있는 raw 디스크를 쓰는 VM이다
- **WHEN** 라이브 마이그레이션한다
- **THEN** `migrate-set-capabilities`에서 `dirty-bitmaps`가 `true`다

#### Scenario: 공유 qcow2뿐이다

- **WHEN** 미러 없이 공유 qcow2 디스크만 있는 VM을 옮긴다
- **THEN** `dirty-bitmaps`를 켜지 않아, 마이그레이션이 실패해도 원본의 비트맵이 깨진 채 남지 않는다

#### Scenario: qcow2를 raw로 옮긴다

- **WHEN** 로컬 qcow2 디스크를 raw 볼륨으로 미러한다
- **THEN** 미러를 시작하기 전에 그 디스크의 `opl-` 비트맵을 지우고, 다음 증분 요청은 전체다

#### Scenario: 복제본으로 옮긴다

- **WHEN** 로컬 복제본을 따라잡아 옮긴다
- **THEN** `dirty-bitmaps`가 `false`라 원본의 비트맵이 넘어가지 않고, 복제본 이미지에 백업 비트맵이 없으면 다음 증분 요청은 전체다

#### Scenario: 실행 중 옮긴 디스크가 있다

- **GIVEN** 실행 중에 디스크를 옮겨 QEMU의 노드 이름이 `disk0-mv`이고, `dirty-bitmaps`로 넘길 비트맵이 있다
- **WHEN** 라이브 마이그레이션한다
- **THEN** `block-bitmap-mapping`이 `disk0-mv`의 비트맵을 받는 쪽의 `disk0`에 같은 이름으로 잇는다

### Requirement: 남은 증분 작업을 먼저 치운다

노드는 실행 중인 VM의 스냅샷을 찍거나 풀의 증분이나 저장소 백업의 읽기를 시작하기 전과 실패한 풀 백업을 정리할 때 앞선 증분이 QEMU에 남긴 `opl-backup-*` 작업을 취소하고 지워야 한다(SHALL).

#### Scenario: 데몬이 죽어 작업이 남았다

- **GIVEN** 앞선 증분의 작업 `opl-backup-0`이 아직 돌고 있다
- **WHEN** 새 증분을 시작한다
- **THEN** `opl-backup-0`을 취소하고 지운 뒤에 대상 파일을 연다
- **AND** 이름이 `opl-backup-`, `opl-mirror-`, `opl-repl-`, `opl-catchup-` 가운데 하나로 시작하지 않는 작업은 건드리지 않는다

#### Scenario: 스냅샷 만들기

- **WHEN** 증분이 실패한 VM의 스냅샷을 만든다
- **THEN** 스냅샷 앞에서도 남은 작업을 치운다

### Requirement: CLI는 증분이 됐는지와 아니면 까닭을 보인다

CLI의 `backup create --incremental`은 Task가 끝난 뒤 백업을 읽어 증분이 됐는지, 전체로 했으면 그 까닭을 출력해야 한다(SHALL).

#### Scenario: 증분이 됐다

- **WHEN** 풀에 만든 백업에 `status.parent`가 있다
- **THEN** `backup web-1 of vm web created (incremental)`을 출력한다

#### Scenario: 저장소에 만들었다

- **WHEN** 저장소에 만든 백업에 `status.base`와 `status.store_stats`가 있다
- **THEN** `backup web-1 of vm web created (incremental): new <새로 쓴 크기> of <논리 크기>`를 출력한다. 전체로 했으면 `(full: <까닭>)` 뒤에 같은 꼬리가 붙는다

#### Scenario: 전체로 했다

- **WHEN** 만든 백업의 `status.full_reason`이 `VM is stopped`다
- **THEN** `backup nightly of vm web created (full: VM is stopped)`을 출력한다

#### Scenario: 청하지 않았다

- **WHEN** `--incremental` 없이 만든다
- **THEN** 요청에 `incremental` 칸을 넣지 않고 증분에 관한 말을 출력하지 않는다

### Requirement: 웹은 앞 백업과 전체로 한 까닭을 보인다

웹의 백업 표는 앞 백업으로 가는 링크(앞 백업이 표에 없으면 그 id)와 `status.full_reason`을 종류 열에 보여야 한다(SHALL).

#### Scenario: 풀의 증분

- **WHEN** 부모가 `web-full`인 증분 `web-inc`를 표에서 본다
- **THEN** 종류는 증분이고 `web-full` 행으로 가는 링크가 있으며, 크기 열에 자기 파일의 크기와 체인 전체의 크기가 함께 보인다

#### Scenario: 전체로 한 풀 백업

- **WHEN** `full_reason`이 있는 풀 백업을 본다
- **THEN** 종류는 전체이고 "전체로 한 이유"와 그 까닭이 보인다

#### Scenario: 저장소 백업

- **WHEN** `status.base`와 `full_reason`이 적힌 저장소 백업을 본다
- **THEN** 종류는 저장소 백업의 것이고 "기준"의 링크와 "전체를 읽은 까닭"이 보인다

#### Scenario: 지금 백업

- **WHEN** VM 화면에서 "증분(가능하면)"을 켜고 백업한다
- **THEN** 요청에 `incremental: true`가 들어간다. 이 칸은 처음에 꺼져 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 증분은 모든 노드가 기능을 알 때만 청할 수 있다 | `crates/orbivisor-api/src/backups.rs::create_backup` | `crates/orbivisor-api/tests/backups.rs::incremental_backups_need_every_node_to_support_them` | 시험 |
| 증분을 할 수 없으면 전체로 하고 까닭을 적는다 | `crates/orbivisor-api/src/tasks/backup.rs::choose_parent` `crates/orbivisor-api/src/tasks/backup.rs::backup` `crates/orbivisor-api/src/tasks/backup_store.rs::choose_base` `crates/orbivisor-api/src/tasks/backup.rs::NO_BITMAPS` | `crates/orbivisor-api/tests/backup_tasks.rs::incremental_requests_fall_back_to_full_backups_with_a_reason` | 시험 |
| 앞 백업은 모든 디스크의 비트맵이 가리키는 백업이다 | `crates/orbivisor-api/src/tasks/backup.rs::choose_parent` `crates/orbivisor-api/src/tasks/backup_store.rs::choose_base` `crates/orbivisor-types/src/backup.rs::is_backup_bitmap` `crates/orbivisor-driver/src/qemu/disk_move.rs::move_disk_in_place` | `crates/orbivisor-api/tests/backup_tasks.rs::incremental_requests_fall_back_to_full_backups_with_a_reason` | 시험 |
| 디스크가 앞 백업과 같아야 증분이다 | `crates/orbivisor-api/src/tasks/backup.rs::choose_parent` `crates/orbivisor-api/src/tasks/backup_store.rs::choose_base` `crates/orbivisor-api/src/ft.rs::failed_over_since` | `crates/orbivisor-api/tests/backup_tasks.rs::incremental_requests_fall_back_to_full_backups_with_a_reason` `crates/orbivisor-api/tests/backup_tasks.rs::a_disk_added_while_running_makes_the_next_backup_full` | 시험 |
| 풀 증분의 부모는 이 노드에서 읽을 수 있어야 한다 | `crates/orbivisor-api/src/tasks/backup.rs::choose_parent` `crates/orbivisor-api/src/tasks/backup.rs::has_manifest` | `crates/orbivisor-api/tests/backup_tasks.rs::parents_must_be_readable_on_this_node` | 시험 |
| 저장소 증분의 base는 검증에 실패하지 않은 읽을 수 있는 백업이다 | `crates/orbivisor-api/src/tasks/backup_store.rs::choose_base` | `crates/orbivisor-api/tests/backup_store_tasks.rs::verify_quarantines_bad_chunks_and_the_next_backup_heals_them` | 시험 |
| 꺼진 VM과 암호화 디스크의 풀 백업은 늘 전체다 | `crates/orbivisor-api/src/tasks/backup.rs::choose_parent` `crates/orbivisor-api/src/tasks/backup_store.rs::backup` | `crates/orbivisor-api/tests/backup_tasks.rs::stopped_vm_backups_are_full_and_leave_their_bitmap_on_qcow2_disks` | 시험 |
| 이어진 증분이 한도에 닿으면 전체로 한다 | `crates/orbivisor-api/src/tasks/backup.rs::increments` `crates/orbivisor-api/src/tasks/backup_store.rs::bitmap_runs` | `crates/orbivisor-api/tests/backup_tasks.rs::chains_longer_than_the_limit_start_over_with_a_full_backup` `crates/orbivisor-api/src/tasks/backup_store.rs::bitmap_runs_follow_the_base_chain` | 시험 |
| 풀의 증분은 바뀐 블록만 담고 부모로 이어진다 | `crates/orbivisor-api/src/tasks/backup.rs::incremental_disks` `crates/orbivisor-api/src/tasks/backup.rs::backup` | `crates/orbivisor-api/tests/backup_tasks.rs::incremental_backup_writes_changed_blocks_after_its_parent` `crates/orbivisord/tests/backup.rs::incremental_backup_of_a_running_vm_restores_the_same_disk` | 시험 |
| 저장소의 증분은 바뀐 청크만 읽고 혼자 복원된다 | `crates/orbivisor-api/src/tasks/backup_store.rs::write_disk` | `crates/orbivisor-api/tests/backup_store_tasks.rs::running_vm_backups_are_incremental_from_the_dirty_bitmap` `crates/orbivisord/tests/backup_store.rs::running_vm_store_backups_restore_and_survive_gc` | 시험 |
| 새 비트맵은 백업과 같은 시점에 시작한다 | `crates/orbivisor-driver/src/qemu.rs::backup_into` `crates/orbivisor-driver/src/qemu.rs::bitmap_add` `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags` `crates/orbivisor-driver/src/qemu/store_backup.rs::open_exports` | `crates/orbivisor-driver/src/qemu.rs::incremental_backup_runs_one_job_per_disk` `crates/orbivisor-driver/tests/qemu_fleece.rs::fleecing_exports_the_point_in_time_with_the_parent_bitmap` | 시험 |
| 성공한 백업은 자기 비트맵 하나만 남긴다 | `crates/orbivisor-api/src/tasks/backup.rs::backup` `crates/orbivisor-api/src/tasks/backup_store.rs::backup` `crates/orbivisor-driver/src/qemu.rs::remove_bitmaps` `crates/orbivisor-driver/src/qemu/store_backup.rs::end_store_read` | `crates/orbivisor-api/tests/backup_tasks.rs::replica_bitmaps_do_not_disturb_incremental_backups` `crates/orbivisor-api/tests/backup_store_tasks.rs::full_backups_drop_older_bitmaps_so_incrementals_continue` | 시험 |
| 꺼진 VM의 백업은 qcow2 디스크에 비트맵을 둔다 | `crates/orbivisor-api/src/tasks/backup.rs::full_disks` `crates/orbivisor-api/src/tasks/backup_store.rs::backup` `crates/orbivisor-driver/src/storage.rs::set_backup_bitmap` `crates/orbivisor-driver/src/storage/lvm.rs::set_backup_bitmap` | `crates/orbivisor-api/tests/backup_tasks.rs::stopped_vm_backups_are_full_and_leave_their_bitmap_on_qcow2_disks` `crates/orbivisor-driver/tests/dir_storage.rs::backup_bitmaps_of_stopped_volumes` | 시험 |
| 비트맵을 두면 안 되는 디스크에는 두지 않는다 | `crates/orbivisor-api/src/tasks/backup.rs::backup` `crates/orbivisor-api/src/tasks/backup.rs::is_base` `crates/orbivisor-api/src/tasks/backup_store.rs::backup` | `crates/orbivisor-api/tests/backup_tasks.rs::backups_leave_no_bitmaps_while_a_node_does_not_know_them` `crates/orbivisor-api/tests/backup_tasks.rs::template_backups_leave_no_bitmap_on_the_base` | 시험 |
| 풀 백업과 꺼진 VM의 백업은 비트맵을 만들지 못해도 성공한다 | `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags` `crates/orbivisor-api/src/tasks/backup.rs::full_disks` `crates/orbivisor-api/src/tasks/backup_store.rs::backup` | `crates/orbivisor-api/tests/backup_tasks.rs::full_backups_do_not_fail_on_bitmaps` | 시험 |
| 디스크 하나라도 다 쓰지 못하면 그 증분은 실패한다 | `crates/orbivisor-driver/src/qemu.rs::incremental_backup` `crates/orbivisor-driver/src/qemu.rs::wait_jobs` | `crates/orbivisor-driver/src/qemu.rs::failed_incremental_backup_cancels_the_other_jobs_and_drops_the_new_bitmap` `crates/orbivisor-driver/src/qemu.rs::incremental_backup_fails_when_a_target_cannot_be_closed` | 시험 |
| 실패한 백업은 앞 백업의 비트맵을 남긴다 | `crates/orbivisor-api/src/tasks/backup.rs::drop_new_bitmap` `crates/orbivisor-driver/src/qemu.rs::incremental_backup` `crates/orbivisor-driver/src/qemu/store_backup.rs::end_store_read` `crates/orbivisor-api/src/tasks/backup_store.rs::discard` | `crates/orbivisor-api/tests/backup_tasks.rs::failed_backups_keep_the_bitmap_of_the_last_good_backup` `crates/orbivisor-driver/tests/qemu_fleece.rs::fleecing_exports_the_point_in_time_with_the_parent_bitmap` | 시험 |
| 지워지는 부모 위에는 쌓지 않는다 | `crates/orbivisor-api/src/tasks/backup.rs::parent_going` `crates/orbivisor-api/src/tasks/backup.rs::backup` `crates/orbivisor-api/src/tasks/backup_store.rs::backup` | `crates/orbivisor-api/tests/backup_tasks.rs::parents_being_deleted_are_not_built_on` | 시험 |
| qcow2 디스크의 비트맵만 재시작 뒤에 남는다 | `crates/orbivisor-driver/src/qemu.rs::bitmap_add` | `crates/orbivisor-driver/tests/qemu_driver.rs::raw_disk_bitmaps_do_not_survive_a_restart` `crates/orbivisor-driver/tests/qemu_driver.rs::incremental_backup_holds_only_changed_blocks` `crates/orbivisord/tests/backup.rs::incremental_backup_of_a_running_vm_restores_the_same_disk` | 시험 |
| 깨진 비트맵은 막기 전에 지운다 | `crates/orbivisor-driver/src/qemu.rs::remove_inconsistent_bitmaps` `crates/orbivisor-driver/src/qemu.rs::block_resize` `crates/orbivisor-driver/src/storage.rs::resize_volume` `crates/orbivisor-driver/src/storage/storages.rs::Kind::of` `crates/orbivisor-driver/src/storage.rs::remove_backup_bitmaps` | `crates/orbivisor-driver/tests/qemu_migration.rs::inconsistent_bitmaps_are_dropped_and_do_not_block_migration` `crates/orbivisor-driver/tests/qemu_driver.rs::inconsistent_bitmaps_do_not_block_offline_resize_or_restart` | 시험 |
| 라이브 마이그레이션은 비트맵을 함께 옮긴다 | `crates/orbivisor-driver/src/qemu.rs::migrate` `crates/orbivisor-driver/src/qemu.rs::migrated_bitmaps` `crates/orbivisor-driver/src/qemu.rs::bitmap_mapping` `crates/orbivisor-driver/src/qemu.rs::mirror_disks` | `crates/orbivisor-driver/src/qemu.rs::migrate_sets_up_tls_and_waits_for_completion` `crates/orbivisor-driver/src/qemu.rs::mirror_disks_starts_one_mirror_per_disk_and_waits_until_ready` `crates/orbivisor-driver/src/qemu.rs::only_volatile_opl_bitmaps_need_bitmap_migration` `crates/orbivisor-driver/src/qemu.rs::mirrored_disks_need_bitmap_migration` `crates/orbivisor-driver/src/qemu.rs::migrate_sends_the_last_catch_up_pass_at_pre_switchover` `crates/orbivisor-driver/tests/qemu_migration.rs::inconsistent_bitmaps_are_dropped_and_do_not_block_migration` `crates/orbivisor-driver/tests/qemu_migration.rs::migrates_local_disks_by_mirroring_them` `crates/orbivisor-driver/tests/qemu_migration.rs::migration_to_a_replica_sends_only_the_changes` | 시험 |
| 남은 증분 작업을 먼저 치운다 | `crates/orbivisor-driver/src/qemu.rs::clear_backup_leftovers` `crates/orbivisor-driver/src/qemu/store_backup.rs::begin_store_read` `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags` `crates/orbivisor-api/src/tasks/backup.rs::discard` | `crates/orbivisor-api/tests/backup_tasks.rs::running_vm_backups_and_snapshots_clear_left_backup_jobs` `crates/orbivisor-driver/src/qemu.rs::incremental_backup_clears_leftovers_and_checks_targets` | 시험 |
| CLI는 증분이 됐는지와 아니면 까닭을 보인다 | `crates/orbivisorctl/src/cli.rs::backup_create` | `crates/orbivisorctl/src/cli.rs::backup_create_reports_incremental_or_why_full` | 시험 |
| 웹은 앞 백업과 전체로 한 까닭을 보인다 | `web/src/backups/BackupTable.tsx` `web/src/backups/create/BackupNow.tsx::backupNowBody` | `web/src/backups/BackupsPage.test.tsx` `web/src/backups/storeBackups.test.tsx` `web/src/backups/VmBackups.test.tsx` | 시험 |

## 확인 메모

- **이번 증분** — 계획 177의 장애 전환은 `vm-ft`가 기록한다. 풀 백업의 전환 사유는 직접 시험한다. 저장소의 전환 분기, 시각이 없는 경우와 같은 초 경계는 코드로 확인했다.

- **계보**: 계획 194 1부에서 CephFS 디스크도 파일 볼륨의 크기 변경 경로를 쓴다.
  계획 40(증분 백업, `docs/superpowers/specs/2026-11-09-incremental-backup-design.md`)이 풀의 증분과 비트맵 규칙을 두었다. 계획 42가 미러하는 디스크의 비트맵을,
  계획 55가 백업 비트맵과 복제 비트맵의 구분을, 계획 58이 템플릿의 예외를, 계획 59가 증분에도 통째로 담는 TPM 상태를, 계획 68(`docs/superpowers/specs/2026-11-23-backup-store2-design.md`)이 저장소의 증분(`base`)을, 계획 103이
  암호화 디스크의 예외를, 계획 121(`docs/superpowers/specs/2026-12-17-disk-move-shared-disk-design.md`)이 옮긴 디스크의 이름 짝을 더했다. 계획 40의 설계는 3.1~3.5절을 읽었고, 나머지 설계와 계획은 비트맵·증분을 검색한 곳만 읽었다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md` "백업·복원" 항목 — 연결 복제 디스크가 있는 VM의 백업도 비트맵을 만들지 않는다 — 코드는 템플릿과 연결 복제의 **기반**인 디스크만 뺀다. 연결 복제 VM의 겹층에는 비트맵을 만든다(`crates/orbivisor-api/src/tasks/backup.rs::is_base`).
  - `docs/guide/backup.md` "비트맵 규칙" — 실패한 백업은 앞 비트맵을 남겨 다음도 증분이다 — 풀의 증분이 바뀐 블록을 다 쓴 뒤 실패했거나 데몬이 다시 떠 끊긴 풀 백업의 다음은 전체다.
  - 같은 항목 — 성공한 백업은 다른 `opl-` 비트맵을 지운다 — 백업 비트맵의 꼴(`opl-`와 16진 32자)만 지우고 복제(`opl-repl-`)·바깥 백업(`opl-ext-`)의 비트맵은 남긴다.
  - 같은 절, 전체로 한 이유의 목록 — 암호화 디스크의 `the VM's disks are encrypted`가 없다.
  - `docs/guide/vms.md` 실행 중 장치 붙이기의 항목 — 실행 중 붙인 디스크는 비트맵이 없어 다음 증분이 그 디스크를 전체로 담는다 — 비트맵이 없는 디스크가 하나라도 있으면 VM의 모든 디스크를 전체로 담는다(`crates/orbivisor-api/src/tasks/backup.rs::choose_parent`).
  - `docs/guide/backup.md` "비트맵 규칙" — `dirty-bitmaps` 능력은 raw 디스크에 비트맵이 있을 때만 켠다 — 다른 이미지로 미러하는 qcow2 디스크에 `opl-` 비트맵이 있어도 켠다(`crates/orbivisor-driver/src/qemu.rs::migrated_bitmaps`).
- **시험이 없는 시나리오**:
  - CephFS에서 꺼진 qcow2 디스크의 정상 비트맵도 지우는 동작은 파일 드라이버 코드로 확인했다.
  - 증분을 할 수 없으면 전체로 하고 까닭을 적는다: "비트맵을 읽지 못한다", "볼륨 크기를 읽지 못한다"
  - 앞 백업은 모든 디스크의 비트맵이 가리키는 백업이다: "두 곳에 번갈아 백업한다", "디스크를 다른 풀로 옮겼다"
  - 풀 증분의 부모는 이 노드에서 읽을 수 있어야 한다: "공유 풀"
  - 저장소 증분의 base는 검증에 실패하지 않은 읽을 수 있는 백업이다: "인덱스를 읽지 못한다"
  - 꺼진 VM과 암호화 디스크의 풀 백업은 늘 전체다: "암호화 디스크를 풀에", "암호화 디스크를 저장소에". 요구사항의 암호화 쪽 절반은 코드로만 확인했다. "꺼진 VM"의 시험도 풀 백업만 본다
  - 이어진 증분이 한도에 닿으면 전체로 한다: "저장소의 이어진 증분", "손으로 만든 백업"
  - 풀의 증분은 바뀐 블록만 담고 부모로 이어진다: "펌웨어"
  - 저장소의 증분은 바뀐 청크만 읽고 혼자 복원된다: "0이 된 청크"
  - 새 비트맵은 백업과 같은 시점에 시작한다: "블록 풀의 전체"
  - 성공한 백업은 자기 비트맵 하나만 남긴다: "비트맵을 두지 않는 백업"(새 비트맵이 없는 것만 시험이 단언한다), "저장소 백업의 읽기를 닫지 못했다"
  - 꺼진 VM의 백업은 qcow2 디스크에 비트맵을 둔다: "켠 뒤의 증분"
  - 비트맵을 두면 안 되는 디스크에는 두지 않는다: 연결 복제의 기반과 저장소에 담은 템플릿은 시나리오가 없고 코드로만 확인했다
  - 풀 백업과 꺼진 VM의 백업은 비트맵을 만들지 못해도 성공한다: "블록 풀의 디스크에 만들지 못한다", "꺼진 디스크에 두지 못한다"
  - 실패한 백업은 앞 백업의 비트맵을 남긴다: "바뀐 블록을 다 쓴 뒤 실패한다", "노드 데몬이 다시 떴다"
  - 지워지는 부모 위에는 쌓지 않는다: "만드는 사이 부모가 없어졌다"
  - 라이브 마이그레이션은 비트맵을 함께 옮긴다: "실행 중 옮긴 디스크가 있다". 넘어간 비트맵으로 다음 백업이 증분이 되는 것까지 잇는 시험은 찾지 못했다
  - CLI는 증분이 됐는지와 아니면 까닭을 보인다: "저장소에 만들었다"
- **다루지 않는 것**:
  - 백업 요청의 나머지 검사, 노드 고르기, 백업 만들기·보기·지우기의 공통 규칙, 증분의 부모와 만드는 중인 백업의 base를 지우지 못하는 것(409 `backup_in_use`), `backup get`의 체인 — `backups`
  - 체인을 이어 읽는 복원, 복원하는 노드가 `incremental-backup`을 알아야 하는 것 — `backup-restore`, 라이브 복원 — `live-restore`
  - `full_every`의 값과 `max_chain` 채우기, 보존이 남는 증분의 조상을 지키는 것 — `backup-jobs`, 잠긴 증분의 체인 — `backup-locks`
  - 청크·인덱스의 꼴 — `backup-stores`, 커밋·쓸기·검증과 깨진 청크 다시 올리기 — `backup-store-upkeep`
  - 체인을 원격으로 보내고 받기(`incremental-replication`), 풀 백업을 저장소로 옮기기 — `backup-copies`
  - 바깥 백업의 체크포인트와 비트맵 `opl-ext-…` — `backup-api`, 로컬 복제의 비트맵 `opl-repl-…` — `local-replication`
  - 스냅샷으로 되돌리기 전에 비트맵을 지우는 것 — `vm-snapshots`, 디스크 옮기기의 절차 — `volume-move`, 마이그레이션의 나머지 — `live-migration` `local-disk-migration`
- **남은 의문**:
  - `Q-181`(옮긴 디스크의 다음 증분이 전체가 되는지)의 답: 전체다. 시나리오 "디스크를 다른 풀로 옮겼다"로 적었다. 코드로만 확인.
  - 결함 의심: 옮긴 디스크나 뗀 가운데 디스크가 있으면 풀의 증분이 실패한다. 지금 동작 — 증분 대상의 이름을 차례대로 `disk0`, `disk1`…로 지어 QEMU의 노드 이름과 똑같은지 견준다. 실행 중 옮긴 디스크의 노드는 `disk{n}-mv`이고, 실행 중 가운데를 뗀 VM의
    번호는 `disk0`, `disk2`처럼 건너뛴다. 그래서 바로 다음 전체 백업은 되지만 그 뒤의 증분은 `backup targets … do not match the disks`로 실패하고 전체로 바꾸지도 않는다. 실패한 백업은 이어진 증분의 수에 들지 않아 `max_chain`도 전체로 돌려놓지 않고, VM을 껐다 켜는
    등으로 이름이 돌아올 때까지 되풀이된다. 의심하는 까닭 — 마이그레이션과 저장소 백업은 바뀐 이름과 번호를 다루고, 디스크 옮기기의 설계는 다음 증분이 전체가 된다고만 적었다. 앵커 — `crates/orbivisor-api/src/tasks/backup.rs::incremental_disks`,
    `crates/orbivisor-driver/src/qemu.rs::incremental_backup`, `crates/orbivisor-driver/src/qemu/disk_move.rs::other_name`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 저장소에서 보존이 `full_every`보다 짧으면 주기적 전체 읽기가 오지 않는다. 지금 동작 — 이어진 증분의 수는 `status.base`를 거슬러 세다가 지워진 백업에서 멈추고, 저장소의 base는 만드는 중인 백업이 쓰지 않으면 지울 수 있다. 조건과 결과 — 보존으로 남는
    그 VM의 백업 수가 `full_every`보다 적으면 센 수가 한도에 닿지 않아, 첫 백업 뒤로 늘 바뀐 청크만 읽는다(남는 수가 `full_every` 이상이면 닿는다). 의심하는 까닭 — 설계와 안내서는 비트맵이 틀렸을 경우를 주기적으로 씻으려고 이어서 읽은 수가 N이면 전체를 읽는다고 한다. 앵커 —
    `crates/orbivisor-api/src/tasks/backup_store.rs::bitmap_runs`, `crates/orbivisor-api/src/tasks/backup_store.rs::base_in_use`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 실행 중 VM의 저장소 백업은 비트맵을 만들지 못하면 실패한다. 지금 동작 — 새 비트맵 만들기가 시점을 고정하는 `transaction`에 들어 있고, QEMU가 거절하면 비트맵 없이 다시 하지 않아 `cannot freeze the disks for the backup: …`로 실패한다. 증분을 청하지 않은
    전체도 같다. 의심하는 까닭 — 풀 백업은 비트맵 때문에 백업이 실패하지 않게 비트맵 없이 다시 찍고, 안내서는 비트맵을 만들지 못해도 백업은 성공한다고 하며 저장소도 같은 비트맵 규칙이라고 한다. 실제로 거절되는 이미지가 있는지는 모른다. 앵커 —
    `crates/orbivisor-driver/src/qemu/store_backup.rs::open_exports`, `crates/orbivisor-driver/src/qemu.rs::insert_filters`, `crates/orbivisor-api/src/tasks/backup_store.rs::backup`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 실행 중 옮긴 사본이 원본보다 크면 저장소의 증분이 VM을 다시 켤 때까지 늘 전체다. 지금 동작 — 블록 풀로 옮긴 raw 사본이 더 크면 QEMU는 원본 크기만 보이게 연다. 백업에는 그 크기가 적히는데 다음 증분은 스토리지에서 읽은 큰 크기와 견주어
    `disks changed since backup …`로 전체를 읽는다. 의심하는 까닭 — 디스크는 바뀌지 않았고, 그렇게 두려는 뜻을 설계에서 찾지 못했다. 데이터는 틀어지지 않는다. 앵커 — `crates/orbivisor-driver/src/qemu/disk_move.rs::fit_target`,
    `crates/orbivisor-api/src/tasks/backup_store.rs::choose_base`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 공유 LVM의 꺼진 qcow2 디스크는 크기를 바꾸기 전에 비트맵을 지우지 않는다. 디렉터리 풀의 코드는 깨진 비트맵이 있으면 `qemu-img`가 크기를 바꾸지 못한다며 먼저 지운다. 결과 — QEMU가 죽은 뒤 켜지 않은 VM의
    크기 늘리기가 실패할 수 있다. 앵커 — `crates/orbivisor-driver/src/storage/lvm.rs::resize_qcow2`, `crates/orbivisor-driver/src/storage.rs::resize_volume`. 코드로만 확인, 재현하지 않음.
  - 의문(대장 `Q-1037`): 복제본으로 옮겼다 돌아온 VM의 증분. 옮기고 남은 원본의 qcow2는 그대로 복제본이 되고 전체 회차도 그 파일 위에 쓰므로, 옮기기 전의 백업 비트맵이 남아 있을 수 있다. 다시 그 노드로 돌아왔을 때 그 비트맵이 `ready` 백업을 가리키면 전체가 아니라 그 옛 백업 뒤의
    증분이 된다. 그사이의 쓰기가 비트맵에 남는지는 QEMU의 동작에 달렸다. 앵커 — `crates/orbivisor-api/src/replica_receive.rs::prepare_full`, `crates/orbivisor-driver/src/storage/storages.rs::commit_overlay`. 코드로만 확인.
  - 의문(대장 `Q-1038`): 비트맵이 모르는 쓰기. Orbivisor 밖에서 꺼진 디스크를 고치면 크기와 볼륨이 같은 한 다음 증분이 그 바뀐 곳을 놓친다. 안내서가 한계로 적고 전체 백업을 하라고 한다. 제품 안의 길에서는 이런 틈을 찾지 못했지만 일부는 아래 "확인하지 못한 것"의 판단에 기댄다. 앵커 —
    `crates/orbivisor-api/src/tasks/backup.rs::choose_parent`.
  - 차이 대장에 이미 있는 줄: `Q-993`(사라진 청크를 물려받은 증분), `Q-956`(실패한 백업이 올려 둔 청크와 의심 판정), `Q-969`(저장소 작업의 보관 미리보기가 증분을 체인으로 모의함), `Q-446`(뺀 복제 대상의 비트맵이 남음).
- **확인하지 못한 것**:
  - 비트맵이 걸린 볼륨에 쓰는 길 가운데 누락 검증이 따라가지 못해 이번에 코드를 읽은 것: 암호화 키 돌리기(`crates/orbivisor-api/src/key_providers.rs::rewrap`)는 감싼 키의 기록만 바꾸고 디스크에는 쓰지 않는다. 게스트로 파일 복원(`crates/orbivisor-api/src/tasks/file_restore.rs::to_guest`)은
    게스트 에이전트를 거친 게스트 안의 쓰기라 실행 중인 QEMU의 비트맵에 남는다. VMware 전환을 되돌린 뒤의 다시 동기화는 대상 VM을 지우고 다음 전환이 새 id의 VM을 만들므로 앞 백업이 없어 전체다.
  - 클러스터 사이 옮기기는 일부만 보았다. 꺼진 채 복사하면 받는 쪽이 볼륨을 새로 만들고, 같은 저장소면 이미지를 그대로 넘긴다. 라이브로 받는 쪽이 볼륨을 준비하는 코드와, 떠났던 클러스터로 돌아왔을 때의 비트맵은 끝까지 따라가지 않았다.
  - 복제본에 쓰기(`qemu-img commit`과 받는 QEMU), 바깥 백업의 쓰기 세션(`qemu-nbd`), 다른 VM에 붙였다 돌아온 디스크는 QEMU가 이미지에 저장된 비트맵을 이어 쓴다는 동작에 기댄 판단이다. 이 저장소에는 그것을 단언하는 시험이 없다.
  - 깨진 비트맵이나 옛 판의 qcow2에서 QEMU와 `qemu-img`가 실제로 무엇을 거절하는지는 코드의 주석과 시험의 준비 단계로만 알 수 있다.
