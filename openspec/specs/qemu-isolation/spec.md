# qemu-isolation

> 기준 main `0ae8cf42` (2026-12-29) · 도메인 compute · 계보 계획 98, 99, 177 · 안내서 `docs/guide/vms.md#qemu-격리`, `docs/guide/vms.md#부채널과-메모리-줄이기`

## Purpose

VM마다 하나씩 도는 QEMU 프로세스를 노드와 다른 VM에서 떼어 놓는다: seccomp, 넘겨준 파일 설명자, 권한 없는 사용자, SELinux 범주로 막고,
VM끼리 CPU 코어와 메모리 페이지를 나눠 쓰며 생기는 부채널을 줄이며, 게스트가 비운 메모리를 노드에 돌려받는다. 노드 운영자가 노드 설정
`[hypervisor]`로 켜고 끄고, 노드 화면과 CLI에서 노드마다의 상태를 본다.

## Requirements

### Requirement: 격리 설정은 따로 적지 않아도 켜져 있다

노드는 `[hypervisor]`에 값이 없으면 `sandbox`·`selinux`·`core_scheduling`·`free_page_reporting`을 `true`, `systemd_scope`를 Linux에서만 `true`,
`qemu_user`를 `orbivisor-qemu`, `ksm`을 `false`, `tcg_tb_size_mib`를 128로 두어야 한다(SHALL).

#### Scenario: 설정에 `[hypervisor]`가 없다

- **WHEN** `name`과 `address`만 적은 설정으로 노드를 시작한다
- **THEN** `qemu_user`는 `orbivisor-qemu`, 게스트 메모리 합치기는 꺼짐, TCG 번역 캐시는 128 MiB다
- **AND** `sandbox`, `selinux`, `core_scheduling`, `free_page_reporting`은 `true`다

#### Scenario: 사용자 이름이 아닌 값

- **WHEN** `qemu_user = "a,b"`로 노드를 시작한다
- **THEN** 설정 읽기가 `hypervisor.qemu_user must be a user name or empty`로 실패한다(영문자·숫자·`_`·`-`·`.` 32자까지, `-`로 시작하지 않음)

#### Scenario: Linux가 아닌 노드의 스코프

- **WHEN** macOS 노드를 `systemd_scope = true`로 시작한다
- **THEN** 설정 읽기가 `systemd_scope needs Linux; set it to false`로 실패한다

### Requirement: 격리는 노드가 시작할 때 한 번 정해 그 뒤에 띄우는 QEMU에 건다

노드는 시작할 때 설정과 커널·QEMU의 능력으로 격리 방식을 한 번 정한 뒤 VM을 켜거나 마이그레이션으로 받거나 무중단 이중화의 보조를 새로 띄울 때 적용하고,
기존 QEMU에 다시 붙을 때는 격리 방식을 바꾸지 않아야 한다(SHALL).

#### Scenario: 이미 돌던 VM

- **GIVEN** root로 띄운 QEMU가 도는 노드에서 `qemu_user`를 `orbivisor-qemu`로 바꾸고 orbivisord를 다시 시작했다
- **WHEN** 노드가 그 QEMU에 다시 붙는다
- **THEN** 그 QEMU는 띄울 때의 사용자·seccomp·범주로 계속 돌고, 다시 켜거나 다른 노드로 옮길 때 바뀐다

#### Scenario: 사용자를 나중에 만들었다

- **GIVEN** 시작할 때 사용자 `orbivisor-qemu`가 없었다
- **WHEN** 운영자가 사용자를 만들고 orbivisord를 다시 시작하지 않은 채 VM을 켠다
- **THEN** 켜기는 여전히 `qemu_user_unavailable`로 실패한다

#### Scenario: 전용 QEMU로 이중화 보조를 띄운다

- **GIVEN** 노드 시작 시 `qemu_user`를 `orbivisor-qemu`로 정하고 seccomp를 켰으며 이중화용 QEMU를 쓸 수 있다
- **WHEN** 노드가 이중화 보조를 새로 띄운다
- **THEN** 전용 QEMU에도 같은 사용자로 권한을 내리는 인자와 `-sandbox`를 준다

### Requirement: 노드 상태가 격리 방식을 알린다

Linux 노드는 등록할 때와 노드 점검 때 `status.qemu_isolation`에 `seccomp`, `user`, `error`, `mcs`, `mcs_error`, `core_scheduling`, `ksm`,
`free_page_reporting`을 적어야 한다(SHALL).

#### Scenario: 모두 켜진 노드

- **WHEN** QEMU가 seccomp를 받고 사용자 `orbivisor-qemu`가 있으며 SELinux로 가를 수 있는 노드의 상태를 읽는다
- **THEN** `seccomp`와 `mcs`가 `true`이고 `user`가 `orbivisor-qemu`이며 `error`와 `mcs_error`는 없다

#### Scenario: QEMU가 root로 도는 노드

- **WHEN** `qemu_user = ""`인 노드의 상태를 읽는다
- **THEN** `user`와 `error`가 모두 없다

#### Scenario: Linux가 아닌 노드

- **WHEN** macOS 노드의 상태를 읽는다
- **THEN** `qemu_isolation`이 없다

#### Scenario: 위트니스

- **WHEN** Linux에서 도는 위트니스 노드의 상태를 읽는다
- **THEN** `qemu_isolation`이 없다(위트니스는 VM을 돌리지 않아 격리 방식을 살피지도 적지도 않는다)

#### Scenario: 거짓인 칸

- **WHEN** seccomp를 받지 않는 QEMU와 `ksm = false`인 노드의 상태를 JSON으로 읽는다
- **THEN** `seccomp`와 `ksm` 칸이 응답에 없다(`mcs`와 `free_page_reporting`도 같고, 없는 칸은 `false`라는 뜻이다)

### Requirement: VM의 QEMU는 seccomp 필터 아래에서 돈다

노드는 `sandbox`가 켜져 있고 QEMU가 `-sandbox`를 받으면 VM의 QEMU를 `-sandbox on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny`로
띄워야 한다(SHALL).

#### Scenario: seccomp를 받는 QEMU

- **WHEN** Linux 노드에서 VM을 켠다
- **THEN** 그 QEMU의 `/proc/<pid>/status`에 `Seccomp: 2`(필터)가 있다

#### Scenario: 사용자를 내리는 QEMU

- **GIVEN** QEMU를 `orbivisor-qemu`로 내리는 노드다
- **WHEN** VM을 켠다
- **THEN** `-sandbox`는 `on,obsolete=deny,spawn=deny,resourcecontrol=deny`다(QEMU 자신의 사용자 바꾸기를 막지 않게 `elevateprivileges=deny`만 뺀다)

#### Scenario: seccomp 없이 빌드한 QEMU

- **WHEN** `sandbox = true`인 노드의 QEMU가 `-sandbox`를 거절한다
- **THEN** 노드는 시작할 때 경고를 남기고 `status.qemu_isolation.seccomp`를 `false`로 두며, VM은 seccomp 없이 켜진다

### Requirement: QEMU는 orbivisord와 다른 세션과 VM마다의 스코프에서 돈다

노드는 QEMU를 새 세션으로 띄우고, `systemd_scope`가 켜져 있으면(Linux 기본) VM마다 systemd 스코프 `opl-vm-<VM id>.scope`에 넣어야 한다(SHALL).

#### Scenario: 세션

- **WHEN** VM을 켠다
- **THEN** QEMU의 세션 id는 자기 pid와 같고 orbivisord의 세션과 다르다

#### Scenario: 스코프

- **GIVEN** systemd가 있는 Linux 노드다
- **WHEN** VM을 켠다
- **THEN** QEMU의 cgroup에 `opl-vm-<VM id>.scope`가 있고, 그 스코프는 `orbivisord.service` 앞에 묶여 있다
- **AND** 스코프는 `network-online.target`과 `remote-fs.target` 뒤에 묶여, 호스트가 꺼질 때 망과 원격 파일 시스템보다 먼저 멈춘다

#### Scenario: 끝난 스코프가 남아 있다

- **GIVEN** 강제로 끈 VM의 스코프를 systemd가 아직 거두지 않았다
- **WHEN** 그 VM을 곧바로 다시 켠다
- **THEN** 노드가 남은 `opl-vm-<VM id>.scope`를 멈추고 VM이 켜진다

#### Scenario: 비밀을 다루는 스코프의 스왑 제한

- **WHEN** systemd 스코프로 vTPM이나 암호화 디스크를 쓰는 VM을 띄운다
- **THEN** 회수 설정과 관계없이 `MemorySwapMax=0`을 준다. vTPM 프로세스와 비밀을 다루는 파일 복원 도우미, 키가 있는 백업 제공 유닛에도 적용한다

### Requirement: QEMU는 받은 것을 연 뒤 권한 없는 사용자로 내려간다

root로 도는 Linux 노드는 `qemu_user`가 비어 있지 않으면 QEMU를 root로 띄우고 디스크와 소켓을 연 뒤 그 사용자로 바꾸게 해야 한다(SHALL).

#### Scenario: `-run-with`를 받는 QEMU

- **WHEN** uid와 gid가 990인 `orbivisor-qemu`로 내리게 둔 노드가 VM을 켠다
- **THEN** 명령줄에 `-run-with user=990:990`이 있고, QEMU의 실제·유효·저장·파일시스템 uid가 모두 990이다

#### Scenario: `-run-with`가 없는 QEMU

- **WHEN** QEMU가 `-runas`만 받는다
- **THEN** 명령줄에 `-runas orbivisor-qemu`가 있다

#### Scenario: 넘기지 않은 파일

- **GIVEN** QEMU를 권한 없는 사용자로 내린 VM이 돈다
- **WHEN** 그 QEMU가 root만 읽는(0600) 파일을 열려고 한다
- **THEN** `Permission denied`로 실패하고, 노드가 열어 넘긴 디스크는 실행 중에도 그대로 붙는다

#### Scenario: root로 두는 설정

- **WHEN** `qemu_user`가 빈 문자열이거나 uid가 0인 사용자이거나, orbivisord가 root로 돌지 않는다
- **THEN** 사용자를 바꾸는 인자를 붙이지 않고 `status.qemu_isolation.error`도 없다

### Requirement: 정한 사용자로 내릴 수 없는 노드는 VM을 켜지 않는다

노드는 정한 사용자가 없거나 QEMU가 `-run-with user=`와 `-runas`를 모두 거절하면, root로 대신 띄우지 않고 그 노드의 모든 VM 켜기와 받기를
`qemu_user_unavailable`로 시작하는 까닭과 함께 실패시켜야 한다(SHALL).

#### Scenario: 사용자가 없다

- **GIVEN** `qemu_user = "orbivisor-qemu"`인데 그 사용자가 없는 노드다
- **WHEN** 그 노드에서 VM을 켠다
- **THEN** QEMU를 띄우기 전에 `QEMU failed to start: qemu_user_unavailable: the QEMU user "orbivisor-qemu" does not exist on this node`로 시작하는 오류로 실패한다
- **AND** `status.qemu_isolation.error`에 같은 까닭이 있고 노드 로그에 오류가 남는다

### Requirement: 디스크는 노드가 열어 파일 설명자로 넘긴다

노드는 VM을 켤 때 파일·블록 디스크와 qcow2 기반 이미지 체인을 스스로 열고, QEMU에는 경로 대신 `/dev/fdset/<번호>`를 주어야 한다(SHALL).

#### Scenario: qcow2 디스크

- **WHEN** qcow2 디스크 하나를 가진 VM을 켠다
- **THEN** QEMU의 블록 노드는 `/dev/fdset/100`을 가리키고 디스크 경로는 보이지 않는다
- **AND** 켠 뒤 넘긴 원본 설명자를 닫아 QEMU는 그 파일을 하나만 쥔다

#### Scenario: 연결 복제의 기반 이미지

- **GIVEN** 기반 이미지를 상대 이름으로 가리키는 qcow2 디스크다
- **WHEN** VM을 켠다
- **THEN** 노드는 이름을 그 이미지의 디렉터리에서 풀고 기반을 읽기 전용으로 열어 넘긴다
- **AND** 도는 동안 다른 프로그램은 기반 이미지에 쓸 수 없고, 끈 뒤 기반 이미지는 바이트까지 그대로다

#### Scenario: 디스크 파일이 없다

- **WHEN** 디스크 파일이 없는 VM을 켠다
- **THEN** QEMU를 띄우지 않고 `could not open <경로>`가 든 시작 실패가 된다

#### Scenario: 읽기 전용 디스크

- **WHEN** 읽기 전용 raw 디스크와 읽고 쓰는 qcow2 디스크를 가진 VM을 켠다
- **THEN** 앞 디스크의 설명자는 읽기로만, 뒤 디스크의 설명자는 읽고 쓰기로 열려 있다

#### Scenario: 옛 백업 체인에서 켜는 라이브 복원

- **GIVEN** 첫 디스크의 라이브 복원 원본이 qcow2 백업 두 개의 체인이고, 디스크가 아직 원본에서 떨어지지 않았다
- **WHEN** VM을 켠다
- **THEN** 노드는 체인의 두 파일을 읽기 전용으로 열어 `/dev/fdset/150`과 `/dev/fdset/151`로 넘긴다

### Requirement: 실행 중 새로 여는 이미지도 노드가 열어 넘긴다

노드는 도는 QEMU가 새로 열 이미지(붙이는 디스크와 그 기반 체인, 디스크 옮기기의 대상, 백업 대상 qcow2, 플리싱 이미지)를 스스로 열어 QMP `add-fd`로
넘기고, 블록 노드 열기가 성공하든 실패하든 넘긴 원본을 놓게 해야 한다(SHALL).

#### Scenario: 사용자를 내린 QEMU에 디스크 붙이기

- **GIVEN** QEMU를 권한 없는 사용자로 내린 VM이 돈다
- **WHEN** qcow2 디스크를 1번으로 붙인다
- **THEN** 파일 노드 `disk1-file`은 디스크 경로 대신 `/dev/fdset/<번호>`를 열고 장치 `disk1-dev`가 붙는다

#### Scenario: 증분 백업의 대상

- **WHEN** 도는 VM의 증분 백업이 대상 파일 `disk0.qcow2.part`를 연다
- **THEN** QEMU는 `add-fd`, `blockdev-add`, `remove-fd`를 차례로 받고 `blockdev-add`의 파일 이름은 `/dev/fdset/<번호>`다

#### Scenario: 플리싱 이미지

- **WHEN** 도는 VM의 디스크 복제 회차가 옛 블록을 담을 플리싱 이미지를 만든다
- **THEN** 노드 `opl-fl-tmp-0`의 파일 이름은 `/dev/fdset/<번호>`다

#### Scenario: 노드 열기가 실패한다

- **WHEN** 디스크를 붙이는 중에 QEMU가 `blockdev-add`를 거절한다
- **THEN** 노드는 넘긴 설명자 묶음을 `remove-fd`로 지우고 붙이기를 실패시킨다

### Requirement: 설명자로 나타낼 수 없는 이미지는 경로로 연다

노드는 qcow2의 기반 이름에 `:`이 있거나(`json:`과 프로토콜 이름), 기반이 있는 이미지가 외부 데이터 파일이나 모르는 기반 형식을 쓰거나, 기반이
16개를 넘으면 그 디스크만 경고와 함께 경로로 QEMU에 주고, RBD 디스크는 늘 설명자로 넘기지 않아야 한다(SHALL).

#### Scenario: `json:` 기반

- **GIVEN** 한 디스크의 기반이 `json:{"driver":"raw"}`이고 다른 디스크는 raw 파일이다
- **WHEN** VM을 켠다
- **THEN** 앞 디스크는 경로로 열고 뒤 디스크만 설명자로 넘긴다

#### Scenario: 기반과 외부 데이터 파일을 함께 쓰는 이미지

- **WHEN** 기반이 `x.raw`이고 외부 데이터 파일 표시가 있는 qcow2 디스크, 또는 기반 형식이 `vmdk`인 qcow2 디스크를 가진 VM을 켠다
- **THEN** 그 디스크는 경로로 연다

### Requirement: CD 매체와 cloud-init 씨앗도 설명자로 넘긴다

노드는 켤 때와 실행 중에 넣는 CD 매체, cloud-init 씨앗, 게스트 도구 CD를 읽기 전용으로 열어 설명자로 넘기고, 매체를 꺼내면 그 설명자를 놓아야 한다(SHALL).

#### Scenario: 매체와 씨앗을 단 VM

- **WHEN** ISO를 넣은 CD 드라이브와 cloud-init이 있는 VM을 켠다
- **THEN** QEMU의 블록 노드는 `/dev/fdset/100000`과 `/dev/fdset/100001`이고 ISO와 씨앗의 경로는 보이지 않는다

#### Scenario: 실행 중 매체 바꾸기

- **WHEN** 도는 VM의 빈 드라이브에 다른 ISO를 넣고 처음 드라이브의 매체를 뺀다
- **THEN** QEMU는 새 ISO를 쥐고 뺀 ISO는 쥐지 않는다

### Requirement: tap과 vhost-net 장치도 노드가 열어 넘긴다

노드는 브리지·SDN NIC의 tap을 큐마다 스스로 열어 QEMU에 설명자로 넘기고, KVM 노드의 virtio NIC면 큐마다 `/dev/vhost-net`도 열어 넘겨야 한다(SHALL).

#### Scenario: 실행 중 NIC 붙이기

- **WHEN** 도는 VM에 큐가 하나인 브리지 NIC를 1번으로 붙인다
- **THEN** QEMU는 `getfd`로 `net1-tap`을 받고 `netdev_add`는 장치 이름 대신 `fd`가 `net1-tap`이다

#### Scenario: TCG 노드

- **WHEN** KVM이 없는 노드에서 같은 NIC를 붙인다
- **THEN** vhost 설명자를 넘기지 않는다

#### Scenario: vhost-net을 열 수 없다

- **WHEN** KVM 노드에서 `/dev/vhost-net`을 열지 못한다
- **THEN** 경고를 남기고 그 NIC는 vhost 없이 붙는다(VM 켜기를 막지 않는다)

### Requirement: 내려간 QEMU에는 켠 뒤 경로로 여는 것만 그룹으로 연다

시작할 때 QEMU를 사용자로 내리기로 정한 노드는 QEMU가 켠 뒤에 경로로 여는 마이그레이션·NBD TLS 자격 증명과 클러스터 사이 옮기기의 소켓만 그 사용자의
그룹에 열고, 데이터 디렉터리는 열지 않아야 한다(SHALL).

#### Scenario: 마이그레이션 자격 증명

- **GIVEN** QEMU를 사용자로 내리는 노드다
- **WHEN** 마이그레이션을 준비한다
- **THEN** 자격 증명을 실행 디렉터리의 `qemu-tls`에 복사하고, 디렉터리는 `root:<그룹>` 0750, 파일은 0640이다
- **AND** 원본은 데이터 디렉터리에 그대로 있다

#### Scenario: 클러스터 사이 옮기기의 소켓

- **WHEN** 클러스터 사이로 VM을 보내거나 받는다
- **THEN** 보내는 소켓은 0660이고 그 디렉터리는 0710이며, 받는 소켓 디렉터리는 0770이다(모두 그 그룹)

#### Scenario: 막힌 조상 디렉터리

- **GIVEN** 그룹에 열 파일의 조상 디렉터리 하나가 `root:root` 0700이다
- **WHEN** 노드가 그 파일을 그룹에 연다
- **THEN** 그 디렉터리는 `root:<그룹>` 0710이 된다(지나가기만 주고 읽기는 주지 않는다)
- **AND** 다른 사용자가 이미 지나갈 수 있는(0755 등) 조상은 바꾸지 않는다

#### Scenario: VM의 실행 디렉터리

- **WHEN** QEMU를 사용자로 내리는 노드에서 VM을 켠다
- **THEN** 노드는 실행 디렉터리 `<run_dir>/vm/<VM id>`와 그 안의 QMP·VNC·게스트 에이전트 소켓을 그 그룹에 열지 않는다(권한 값을 따로 정하지 않아 orbivisord의 umask를 따른다)

#### Scenario: 데이터 디렉터리

- **GIVEN** orbivisord의 사용자가 가진 데이터 디렉터리의 권한이 0755다
- **WHEN** orbivisord를 시작한다
- **THEN** 권한은 0700이 된다(없으면 0700으로 만들고, 다른 사용자의 것이면 그대로 둔다)

#### Scenario: UEFI 변수

- **WHEN** UEFI VM을 켠다
- **THEN** 변수 저장소의 `-drive`는 `if=pflash,unit=1,format=raw,auto-read-only=off`로 시작한다(마이그레이션을 마칠 때 QEMU가 파일을 경로로 다시 열지 않게 한다)

### Requirement: 실행 중 붙이는 RBD 디스크의 키는 노드가 읽어 준다

시작할 때 QEMU를 사용자로 내리기로 정한 노드는 실행 중 붙이는 RBD 디스크의 Ceph 키를 키링에서 읽어 QEMU `secret` 객체로 주어야 한다(SHALL).

#### Scenario: 키링이 있다

- **GIVEN** 풀의 Ceph 사용자가 `orbivisor`다
- **WHEN** 도는 VM에 RBD 디스크를 붙인다
- **THEN** 노드는 `ceph-conf --name client.orbivisor --lookup keyring`이 알린 키링에서 `[client.orbivisor]`의 `key`를 읽어 `secret` 객체를 만들고 블록 노드는 `key-secret`으로 그것을 쓴다

#### Scenario: 키가 없다

- **WHEN** 그 키링들에 사용자의 키가 없다
- **THEN** 디스크 붙이기는 `no key for client.orbivisor in its keyrings`로 실패한다

#### Scenario: `ceph-conf`를 쓸 수 없다

- **WHEN** 노드에 `ceph-conf`가 없거나 0이 아닌 값으로 끝난다
- **THEN** 키 없이 붙이지 않고 디스크 붙이기가 실패한다

### Requirement: 내려간 GPU VM은 메모리 잠금 한도 없이 돈다

노드는 QEMU를 사용자로 내리는 GPU VM을 메모리 잠금 한도(`RLIMIT_MEMLOCK`)를 없앤 채 띄워야 한다(SHALL).

#### Scenario: GPU VM

- **WHEN** 사용자를 내리는 노드에서 GPU를 가진 VM을 켠다
- **THEN** QEMU의 잠금 한도는 soft·hard 모두 무제한이다
- **AND** GPU가 없는 VM이나 root로 도는 QEMU의 한도는 바꾸지 않는다

### Requirement: SELinux로 가를 수 없으면 까닭을 알리고 가르지 않고 띄운다

노드는 SELinux가 켜졌지만 `runcon`, 정책의 `svirt_t`(TCG는 `svirt_tcg_t`), 꾸러미 정책 모듈, QEMU 실행 파일의 `qemu_exec_t` 라벨 가운데 하나라도
갖추지 못하면 `status.qemu_isolation.mcs_error`에 까닭을 적고 VM을 가르지 않은 채 켜야 한다(SHALL).

#### Scenario: 정책 모듈이 없다

- **GIVEN** SELinux가 켜진 노드에 꾸러미 정책 모듈이 들어 있지 않다
- **WHEN** 노드를 시작한다
- **THEN** 경고를 남기고 `mcs`는 `false`, `mcs_error`는 `the Orbivisor SELinux policy module is not loaded`로 시작한다
- **AND** VM 켜기는 막지 않는다

#### Scenario: QEMU 실행 파일의 라벨이 다르다

- **GIVEN** 다른 조건은 갖췄고 QEMU 실행 파일의 타입이 `bin_t`다
- **WHEN** 노드를 시작한다
- **THEN** 노드가 그 파일에 `system_u:object_r:qemu_exec_t:s0`을 붙이고 VM을 가른다

#### Scenario: SELinux가 없거나 껐다

- **WHEN** `selinux = false`이거나 `/sys/fs/selinux/enforce`가 없거나 orbivisord가 root가 아니다
- **THEN** `mcs`는 `false`이고 `mcs_error`는 없다

### Requirement: VM마다 다른 SELinux 범주로 QEMU를 띄운다

SELinux로 가르는 노드는 VM id에서 셈한 범주 두 개로 QEMU를 `system_u:system_r:svirt_t:s0:c<A>,c<B>` 문맥에서 띄우고, 그 노드에서 도는 다른 VM의
쌍과 겹치면 다음 쌍을 써야 한다(SHALL).

#### Scenario: 같은 VM을 다시 켠다

- **WHEN** 겹치는 VM이 없는 노드에서 같은 VM을 두 번 켠다
- **THEN** 두 번 모두 같은 쌍이다(A < B, 0~1023)

#### Scenario: 쌍이 겹친다

- **GIVEN** 셈한 쌍을 다른 VM이 쓰고 있다
- **WHEN** VM을 켠다
- **THEN** 다른 쌍을 쓴다

#### Scenario: TCG 노드

- **WHEN** 가속이 TCG인 노드에서 VM을 켠다
- **THEN** 프로세스 타입은 `svirt_tcg_t`다

### Requirement: 파일의 SELinux 라벨은 누가 쓰는지로 정한다

SELinux로 가르는 노드는 VM의 실행·상태 디렉터리와 노드가 열어 넘기는 읽고 쓰는 전용 디스크·직렬 기록에 VM의 범주가 든 `svirt_image_t`를, 그 밖에 노드가 열어 넘기는
파일(기반 이미지, 읽기 전용 디스크, CD 매체, cloud-init 씨앗)에 범주 없는 `system_u:object_r:svirt_image_t:s0`을 붙여야 한다(SHALL).

#### Scenario: 연결 복제 VM

- **WHEN** 범주가 `c3,c700`인 연결 복제 VM을 켠다
- **THEN** 겹층 디스크는 `system_u:object_r:svirt_image_t:s0:c3,c700`, 기반 이미지는 `system_u:object_r:svirt_image_t:s0`이다

#### Scenario: cloud-init 씨앗

- **WHEN** 범주가 `c3,c700`인 cloud-init VM을 켠다
- **THEN** 실행 디렉터리는 `system_u:object_r:svirt_image_t:s0:c3,c700`이고 그 안의 `cidata.iso`는 `system_u:object_r:svirt_image_t:s0`이다

#### Scenario: 실행 중 붙이기

- **GIVEN** 범주가 `c3,c700`인 VM이 돈다
- **WHEN** 기반 이미지가 있는 읽고 쓰는 디스크를 붙이고 CD 매체를 넣는다
- **THEN** 붙인 디스크는 `s0:c3,c700`, 그 기반 이미지와 CD 매체는 `s0`의 `svirt_image_t`다

#### Scenario: 함께 쓰는 디렉터리

- **GIVEN** SELinux로 가르고 QEMU를 사용자로도 내리는 노드다
- **WHEN** 마이그레이션 자격 증명을 `qemu-tls`에 복사하거나 클러스터 사이 옮기기의 소켓 디렉터리를 준비한다
- **THEN** 그 디렉터리와 안의 파일은 범주 없는 `system_u:object_r:svirt_image_t:s0`이다

#### Scenario: 라벨을 두지 못하는 파일 시스템

- **WHEN** 디스크가 NFS에 있어 라벨 붙이기가 `EOPNOTSUPP`로 실패한다
- **THEN** 라벨 없이 VM을 켠다

#### Scenario: 실행 디렉터리에 라벨을 붙이지 못한다

- **WHEN** VM의 실행 디렉터리에 라벨 붙이기가 `EPERM`처럼 `EOPNOTSUPP`가 아닌 오류로 실패한다
- **THEN** 가르지 않고 띄우는 대신 VM 켜기가 실패한다

#### Scenario: 가르지 않고 띄운 VM

- **GIVEN** 노드가 가르기 전에 띄워 범주가 없는 QEMU가 돈다
- **WHEN** 그 VM에 디스크를 붙인다
- **THEN** 노드는 그 디스크의 라벨을 바꾸지 않는다

### Requirement: 넘기는 NBD 소켓은 QEMU의 문맥으로 만든다

SELinux로 가른 VM의 백업 읽기나 디스크 받기를 위해 NBD 듣는 소켓을 넘길 때, 노드는 그 QEMU의 프로세스 문맥으로 소켓을 만들어야 한다(SHALL).

#### Scenario: 실행 중 백업 읽기

- **GIVEN** SELinux로 가른 VM이 돈다
- **WHEN** 백업용 시점 내보내기를 시작하고 게스트가 디스크를 덮어쓴다
- **THEN** 내보내기에 붙어 덮어쓰기 전의 데이터를 읽을 수 있다

### Requirement: 코어 스케줄링 상태는 커널의 답으로 정한다

Linux 노드는 `core_scheduling`이 켜져 있으면 시작할 때 커널에 코어 스케줄링 쿠키를 물어 그 답으로 `status.qemu_isolation.core_scheduling`을 정하고,
설정을 껐으면 `off`로 두어야 한다(SHALL).

#### Scenario: 커널의 답

- **WHEN** 커널이 성공, `ENODEV`, 그 밖의 오류로 답한다
- **THEN** 상태는 차례로 `on`, `no_smt`, `unsupported`다

#### Scenario: 커널이 못 하는 노드

- **WHEN** 상태가 `unsupported`인 노드에서 VM을 켠다
- **THEN** 노드가 시작할 때 경고를 남겼고 VM은 코어 스케줄링 없이 켜진다

### Requirement: 코어 스케줄링을 하는 노드의 VM은 저마다 쿠키를 갖는다

코어 스케줄링 상태가 `on`인 노드는 VM의 QEMU마다 새 쿠키를 만들어 그 QEMU의 모든 스레드가 물려받게 해야 한다(SHALL).

#### Scenario: VM을 켠다

- **WHEN** 상태가 `on`인 노드에서 VM을 켠다
- **THEN** QEMU의 쿠키는 0이 아니고 orbivisord의 쿠키와 다르다

#### Scenario: 쿠키를 만들지 못했다

- **WHEN** 띄우는 순간 쿠키 만들기가 실패한다
- **THEN** VM은 쿠키 없이 켜진다

### Requirement: VM의 메모리는 KSM으로 합치지 않는다

노드는 `ksm = true`이고 VM이 강화 VM도 기밀 VM도 아닐 때만 QEMU의 메모리 합치기를 그대로 두고, 그 밖에는 `-machine`에 `mem-merge=off`를 붙여야
한다(SHALL).

#### Scenario: 기본 설정

- **WHEN** 기본 설정의 KVM q35 노드에서 VM을 켠다
- **THEN** 명령줄의 `-machine`은 `q35,mem-merge=off,accel=kvm`이다

#### Scenario: KSM을 켠 노드의 강화 VM

- **GIVEN** `ksm = true`인 노드다
- **WHEN** 강화 VM과 보통 VM을 켠다
- **THEN** 강화 VM에만 `mem-merge=off`가 있다

### Requirement: KSM을 켠 설정은 꺼져 있는 노드 KSM만 켠다

Linux 노드는 `ksm = true`로 시작하면 `/sys/kernel/mm/ksm/run`이 `0`일 때만 `1`로 바꾸고 다른 값은 그대로 두어야 한다(SHALL).

#### Scenario: 노드 KSM의 값마다

- **WHEN** 값이 `0`, `1`, `2`인 노드를 각각 시작한다
- **THEN** 값은 차례로 `1`, `1`, `2`가 된다

#### Scenario: KSM이 없는 커널

- **WHEN** 그 파일이 없는 커널에서 시작한다
- **THEN** 아무것도 만들지 않고 경고만 남긴다

#### Scenario: 설정을 다시 끈다

- **GIVEN** `ksm = true`로 시작해 `/sys/kernel/mm/ksm/run`이 `1`인 노드다
- **WHEN** `ksm = false`로 바꾸고 orbivisord를 다시 시작한다
- **THEN** 값은 `1` 그대로이고, 그 뒤 켜는 VM에는 `mem-merge=off`가 붙는다

### Requirement: 빈 메모리 돌려주기 장치는 모든 노드가 알 때 새로 켜는 VM에 단다

노드는 VM을 새로 켤 때 `free_page_reporting`이 켜져 있고, 기밀 VM이 아니며 GPU와 hugepages가 없고, 모든 노드가 기능 `free-page-reporting`을 알리면
`virtio-balloon-pci,id=balloon0,free-page-reporting=on` 장치를 달아야 한다(SHALL).

#### Scenario: 모든 노드가 기능을 알린다

- **WHEN** 설정을 켠 노드에서 GPU도 hugepages도 없는 VM을 켠다
- **THEN** 다른 장치 뒤에 풍선 장치 하나가 붙고 VM의 `status.hardware.free_page_reporting`이 `true`다

#### Scenario: 섞인 판

- **GIVEN** `free-page-reporting`을 알리지 않는 노드가 하나 있다
- **WHEN** 새 노드에서 VM을 켠다
- **THEN** 장치를 달지 않고 `status.hardware.free_page_reporting`은 `false`다(JSON에서는 칸이 빠진다)

#### Scenario: GPU·hugepages·기밀 VM

- **WHEN** GPU나 hugepages를 쓰는 VM, 또는 기밀 VM을 켠다
- **THEN** 장치를 달지 않는다

#### Scenario: 별도 커널로 부팅한다

- **WHEN** 노드 설정이 꺼져 있지만 모든 노드가 `free-page-reporting`을 알리고 장치 조건을 갖춘 강한 격리 컨테이너를 시작한다
- **THEN** 이 컨테이너는 빈 페이지 반환을 켠다. 기능과 장치 조건은 그대로 적용한다

### Requirement: 받는 쪽은 켤 때 기록한 풍선 장치 유무를 따른다

마이그레이션을 받는 노드는 VM의 `status.hardware.free_page_reporting`으로, 메모리 스냅샷에서 켜는 노드는 스냅샷에 담은 하드웨어 기록의 같은 칸으로
풍선 장치를 달지 정하고 자기 설정은 보지 않아야 한다(SHALL).

#### Scenario: 받는 노드의 설정이 다르다

- **GIVEN** 풍선 장치를 달고 켠 VM과 `free_page_reporting = false`인 대상 노드가 있다
- **WHEN** VM을 그 노드로 마이그레이션한다
- **THEN** 대상 QEMU도 풍선 장치를 단다

### Requirement: TCG 노드는 번역 캐시 크기를 줄인다

노드는 가속이 TCG이고 `tcg_tb_size_mib`가 0보다 크면 VM과 파일 복원 도우미의 QEMU에 `-accel tcg,tb-size=<MiB>`를 주어야 한다(SHALL).

#### Scenario: 기본값

- **WHEN** TCG 노드에서 VM을 켠다
- **THEN** `-accel tcg,tb-size=128`이 있고 `-machine`에는 `accel=`이 없다

#### Scenario: KVM 노드나 0

- **WHEN** KVM 노드이거나 `tcg_tb_size_mib = 0`이다
- **THEN** `-accel` 인자가 없다

### Requirement: CLI는 노드의 격리를 한 줄로 보인다

CLI는 `orbivisorctl node get`에서 JSON 출력이 아니고 `status.qemu_isolation`이 있으면 seccomp, 사용자, SELinux 상태를 한 줄로 stderr에 내야 한다(SHALL).

#### Scenario: 가른 노드

- **WHEN** `seccomp`와 `mcs`가 `true`이고 `user`가 `q`인 노드를 본다
- **THEN** `qemu isolation: seccomp yes, user q, selinux yes`다

#### Scenario: VM을 켤 수 없는 노드

- **WHEN** `seccomp`가 `true`이고 `error`가 `no user`인 노드를 본다
- **THEN** `qemu isolation: seccomp yes, VMs cannot start: no user`다

#### Scenario: 가르지 못한 노드

- **WHEN** `mcs_error`가 `no module`이고 `seccomp`와 `user`가 없는 노드를 본다
- **THEN** `qemu isolation: seccomp no, user root, selinux no (no module)`다

#### Scenario: 알리지 않는 노드

- **WHEN** 옛 판이나 macOS 노드처럼 `qemu_isolation`이 없다
- **THEN** 그 줄이 없다

### Requirement: 웹 노드 목록은 격리와 메모리 줄이기 상태를 보인다

웹 화면은 노드 목록의 펌웨어 칸에 격리 상태를 보이고, `error`가 있으면 그 대신 VM을 켤 수 없는 까닭을 오류 색으로 보여야 한다(SHALL).

#### Scenario: 모두 켜진 노드

- **WHEN** `seccomp`·`mcs`·`free_page_reporting`이 `true`이고 `user`가 `orbivisor-qemu`, `core_scheduling`이 `no_smt`인 노드를 본다
- **THEN** 칸에 "QEMU 격리: seccomp 예 · 사용자 orbivisor-qemu · SELinux 예"와 "코어 스케줄링: SMT 없음 · KSM: 아니오 · 빈 메모리 돌려주기: 예"가 있다

#### Scenario: 가르지 못한 노드

- **WHEN** `mcs_error`가 `no policy module`이고 `core_scheduling`이 없는 노드를 본다
- **THEN** "SELinux 아니오(no policy module)"가 보이고 코어 스케줄링 줄은 없다

#### Scenario: VM을 켤 수 없는 노드

- **WHEN** `error`가 `no such user`인 노드를 본다
- **THEN** "VM을 켤 수 없음: no such user"가 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 격리 설정은 따로 적지 않아도 켜져 있다 | `crates/orbivisord/src/config.rs::HypervisorSection` `crates/orbivisord/src/config.rs::user_name_ok` `crates/orbivisord/src/config.rs::validate` | `crates/orbivisord/src/config.rs::qemu_user_defaults_to_the_package_user` `crates/orbivisord/src/config.rs::hypervisor_section_picks_and_overrides_the_profile` `crates/orbivisord/src/config.rs::ksm_is_off_and_the_tcg_cache_is_small_by_default` | 시험 |
| 격리는 노드가 시작할 때 한 번 정해 그 뒤에 띄우는 QEMU에 건다 | `crates/orbivisord/src/host.rs::detect_sandbox` `crates/orbivisord/src/host.rs::qemu_config` `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-driver/src/qemu.rs::attach` `crates/orbivisor-driver/src/qemu/ft.rs::start_secondary` | — | 코드 |
| 노드 상태가 격리 방식을 알린다 | `crates/orbivisord/src/host.rs::qemu_isolation` `crates/orbivisord/src/bootstrap.rs::qemu_isolation` `crates/orbivisord/src/checks.rs::qemu_isolation` `crates/orbivisord/src/bootstrap.rs::register_witness` `crates/orbivisor-types/src/node.rs::QemuIsolation` | — | 코드 |
| VM의 QEMU는 seccomp 필터 아래에서 돈다 | `crates/orbivisor-qemu/src/cmdline.rs::VM_SANDBOX` `crates/orbivisor-qemu/src/cmdline.rs::HELPER_SANDBOX_DROPPED` `crates/orbivisor-driver/src/qemu.rs::sandbox_supported` `crates/orbivisor-driver/src/qemu.rs::launch` | `crates/orbivisor-driver/tests/qemu_driver.rs::vm_qemu_runs_under_seccomp_in_its_own_session` | 시험 |
| QEMU는 orbivisord와 다른 세션과 VM마다의 스코프에서 돈다 | `crates/orbivisor-driver/src/qemu.rs::spawn_detached` `crates/orbivisor-driver/src/qemu.rs::vm_scope_args` `crates/orbivisor-driver/src/qemu.rs::scope_args` `crates/orbivisor-driver/src/qemu.rs::clear_stale_scope` `crates/orbivisor-driver/src/qemu.rs::vm_scope_args` `crates/orbivisor-driver/src/file_restore.rs::helper_scope_args` `crates/orbivisor-driver/src/backup_serve.rs::start_backup_serve` `crates/orbivisor-driver/src/tpm.rs::scope_args` | `crates/orbivisor-driver/tests/qemu_driver.rs::vm_qemu_runs_under_seccomp_in_its_own_session` `crates/orbivisor-driver/tests/qemu_driver.rs::qemu_runs_in_its_own_systemd_scope` `crates/orbivisor-driver/src/qemu.rs::vms_with_secrets_are_never_swapped_out` | 시험 |
| QEMU는 받은 것을 연 뒤 권한 없는 사용자로 내려간다 | `crates/orbivisor-driver/src/qemu_user.rs::resolve` `crates/orbivisor-driver/src/qemu_user.rs::QemuUser` | `crates/orbivisor-driver/tests/qemu_driver.rs::vm_qemu_drops_to_an_unprivileged_user` `crates/orbivisor-driver/src/qemu_user.rs::drop_arguments` | 시험 |
| 정한 사용자로 내릴 수 없는 노드는 VM을 켜지 않는다 | `crates/orbivisor-driver/src/qemu_user.rs::resolve` `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisord/src/host.rs::detect_sandbox` | — | 코드 |
| 디스크는 노드가 열어 파일 설명자로 넘긴다 | `crates/orbivisor-driver/src/disk_fds.rs::open_disks` `crates/orbivisor-driver/src/disk_fds.rs::open_launch` `crates/orbivisor-driver/src/disk_fds.rs::backing_chain` `crates/orbivisor-driver/src/qemu.rs::drop_fdsets` `crates/orbivisor-qemu/src/cmdline.rs::PassedDisk` `crates/orbivisor-qemu/src/cmdline.rs::live_restore_source` | `crates/orbivisor-driver/tests/qemu_driver.rs::disks_are_passed_as_descriptors` `crates/orbivisor-driver/tests/qemu_driver.rs::a_linked_clone_disk_opens_its_backing_file` `crates/orbivisor-driver/src/disk_fds.rs::disks_open_with_their_access_and_missing_files_fail_the_start` `crates/orbivisor-qemu/src/cmdline.rs::passed_media_and_live_restore_chains_open_their_fdsets` | 시험 |
| 실행 중 새로 여는 이미지도 노드가 열어 넘긴다 | `crates/orbivisor-driver/src/qemu.rs::open_disk_nodes` `crates/orbivisor-driver/src/qemu.rs::pass_disk` `crates/orbivisor-driver/src/qemu.rs::release_fdsets` `crates/orbivisor-qemu/src/qmp.rs::blockdev_add_qcow2` `crates/orbivisor-qemu/src/qmp.rs::blockdev_add_with_fd` | `crates/orbivisor-driver/tests/qemu_driver.rs::vm_qemu_drops_to_an_unprivileged_user` `crates/orbivisor-driver/src/qemu.rs::add_and_remove_disk_use_the_disk_nodes_and_the_port` `crates/orbivisor-qemu/src/qmp.rs::bitmap_blockdev_and_job_commands_send_their_arguments` `crates/orbivisor-driver/src/qemu.rs::replicate_disks_sends_one_backup_per_disk_in_one_transaction` | 시험 |
| 설명자로 나타낼 수 없는 이미지는 경로로 연다 | `crates/orbivisor-driver/src/disk_fds.rs::open_disk` `crates/orbivisor-driver/src/disk_fds.rs::backing_chain` `crates/orbivisor-driver/src/disk_fds.rs::qcow2_backing` `crates/orbivisor-driver/src/disk_fds.rs::MAX_CHAIN` | `crates/orbivisor-driver/src/disk_fds.rs::chains_a_descriptor_cannot_express_fall_back_to_paths` | 시험 |
| CD 매체와 cloud-init 씨앗도 설명자로 넘긴다 | `crates/orbivisor-driver/src/disk_fds.rs::open_launch` `crates/orbivisor-qemu/src/qmp.rs::change_drive_medium` | `crates/orbivisor-driver/tests/qemu_driver.rs::cdrom_media_change_and_the_cloud_init_seed` | 시험 |
| tap과 vhost-net 장치도 노드가 열어 넘긴다 | `crates/orbivisor-driver/src/net.rs::open_tap_device` `crates/orbivisor-driver/src/net.rs::open_vhosts` `crates/orbivisor-driver/src/disk_fds.rs::open_taps` | `crates/orbivisor-driver/src/qemu.rs::opened_taps_are_passed_by_name` `crates/orbivisor-driver/src/qemu.rs::multi_queue_nics_pass_a_tap_and_vhost_fd_per_queue` `crates/orbivisor-driver/src/qemu.rs::tcg_nodes_do_not_pass_vhost` | 시험 |
| 내려간 QEMU에는 켠 뒤 경로로 여는 것만 그룹으로 연다 | `crates/orbivisor-driver/src/qemu.rs::tls_dir` `crates/orbivisor-driver/src/qemu.rs::grant_socket` `crates/orbivisor-driver/src/qemu.rs::listen_incoming_unix` `crates/orbivisor-driver/src/qemu_user.rs::copy_tls` `crates/orbivisor-driver/src/qemu_user.rs::grant` `crates/orbivisor-driver/src/qemu_user.rs::traverse` `crates/orbivisord/src/main.rs::prepare_data_dir` `crates/orbivisor-qemu/src/cmdline.rs::build` | — | 코드 |
| 실행 중 붙이는 RBD 디스크의 키는 노드가 읽어 준다 | `crates/orbivisor-driver/src/qemu.rs::open_disk_nodes` `crates/orbivisor-driver/src/qemu_user.rs::rbd_key` | — | 코드 |
| 내려간 GPU VM은 메모리 잠금 한도 없이 돈다 | `crates/orbivisor-driver/src/qemu.rs::unlimited_memlock` `crates/orbivisor-driver/src/qemu.rs::launch` | — | 코드 |
| SELinux로 가를 수 없으면 까닭을 알리고 가르지 않고 띄운다 | `crates/orbivisor-driver/src/selinux.rs::resolve` `crates/orbivisor-driver/src/selinux.rs::label_qemu` `crates/orbivisord/src/host.rs::detect_sandbox` | — | 코드 |
| VM마다 다른 SELinux 범주로 QEMU를 띄운다 | `crates/orbivisor-driver/src/selinux.rs::categories` `crates/orbivisor-driver/src/selinux.rs::wrap` `crates/orbivisor-driver/src/qemu.rs::running_categories` | `crates/orbivisor-driver/src/selinux.rs::categories_follow_the_vm_and_skip_taken_pairs` `crates/orbivisor-driver/src/selinux.rs::contexts_and_wrapping` | 시험 |
| 파일의 SELinux 라벨은 누가 쓰는지로 정한다 | `crates/orbivisor-driver/src/disk_fds.rs::label` `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-driver/src/qemu.rs::running_label` `crates/orbivisor-driver/src/qemu.rs::label_shared` `crates/orbivisor-driver/src/selinux.rs::set_dir` `crates/orbivisor-driver/src/selinux.rs::SHARED` | — | 코드 |
| 넘기는 NBD 소켓은 QEMU의 문맥으로 만든다 | `crates/orbivisor-driver/src/selinux.rs::bind_listener` `crates/orbivisor-driver/src/qemu.rs::running_process_label` | `crates/orbivisor-driver/tests/qemu_fleece.rs::fleecing_exports_from_an_selinux_separated_vm` | 시험 |
| 코어 스케줄링 상태는 커널의 답으로 정한다 | `crates/orbivisor-driver/src/core_sched.rs::resolve` `crates/orbivisor-driver/src/core_sched.rs::classify` | `crates/orbivisor-driver/src/core_sched.rs::the_kernel_answer_decides_the_state` | 시험 |
| 코어 스케줄링을 하는 노드의 VM은 저마다 쿠키를 갖는다 | `crates/orbivisor-driver/src/core_sched.rs::create_cookie` `crates/orbivisor-driver/src/qemu.rs::spawn_detached` | `crates/orbivisor-driver/tests/qemu_driver.rs::vm_qemu_gets_its_own_core_scheduling_cookie` | 시험 |
| VM의 메모리는 KSM으로 합치지 않는다 | `crates/orbivisor-qemu/src/cmdline.rs::build` `crates/orbivisord/src/config.rs::host_profile` | `crates/orbivisor-qemu/src/cmdline.rs::ksm_off_and_tcg_cache_size_change_only_the_machine_options` `crates/orbivisor-qemu/src/cmdline.rs::hardened_vm_turns_off_ksm_even_when_the_node_merges` | 시험 (실기 미확인) |
| KSM을 켠 설정은 꺼져 있는 노드 KSM만 켠다 | `crates/orbivisord/src/host.rs::start_ksm` `crates/orbivisord/src/host.rs::detect_sandbox` | `crates/orbivisord/src/host.rs::ksm_starts_only_when_it_is_off` | 시험 |
| 빈 메모리 돌려주기 장치는 모든 노드가 알 때 새로 켜는 VM에 단다 | `crates/orbivisor-reconciler/src/worker.rs::hardware_at_start` `crates/orbivisor-reconciler/src/worker.rs::reports_free_pages` `crates/orbivisor-types/src/node.rs::FREE_PAGE_REPORTING` `crates/orbivisor-qemu/src/cmdline.rs::build` | `crates/orbivisor-reconciler/tests/hotplug.rs::free_page_reporting_needs_the_setting_and_every_node` `crates/orbivisor-reconciler/src/worker.rs::gpu_and_hugepage_vms_do_not_report_free_pages` `crates/orbivisor-qemu/src/cmdline.rs::free_page_reporting_adds_one_balloon_after_the_other_devices` `crates/orbivisor-qemu/src/cmdline.rs::sev_snp_vm` `crates/orbivisor-qemu/src/cmdline.rs::tdx_vm` | 시험 |
| 받는 쪽은 켤 때 기록한 풍선 장치 유무를 따른다 | `crates/orbivisor-reconciler/src/resolve.rs::apply_hardware` `crates/orbivisor-reconciler/src/worker.rs::snapshot_hardware` `crates/orbivisor-types/src/vm.rs::RunningHardware` | — | 코드 |
| TCG 노드는 번역 캐시 크기를 줄인다 | `crates/orbivisor-qemu/src/cmdline.rs::tcg_accel` `crates/orbivisor-qemu/src/cmdline.rs::build_restore_helper_cmdline` | `crates/orbivisor-qemu/src/cmdline.rs::ksm_off_and_tcg_cache_size_change_only_the_machine_options` `crates/orbivisor-qemu/src/cmdline.rs::tcg_helper_gets_a_smaller_translation_cache` | 시험 |
| CLI는 노드의 격리를 한 줄로 보인다 | `crates/orbivisorctl/src/firmware.rs::node_qemu_line` | `crates/orbivisorctl/src/firmware.rs::node_qemu_isolation` | 시험 |
| 웹 노드 목록은 격리와 메모리 줄이기 상태를 보인다 | `web/src/nodes/NodesPage.tsx::NodesPage` | `web/src/nodes/NodesPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-10-qemu-hardening-design.md`와 계획 98이 seccomp(98-1), 설명자 넘기기(98-2~98-4), 사용자 내리기(98-5),
    SELinux 가르기(98-6)를 더했다.
  - 설계 `docs/superpowers/specs/2026-12-14-side-channel-memory-design.md`와 계획 99가 코어 스케줄링, KSM 끔, 빈 메모리 돌려주기(기능
    `free-page-reporting`), TCG 번역 캐시를 더했다. vhost-net 설명자는 뒤의 계획 139가 더했다.
- **실기 확인**: 계획 104는 강화 VM의 `mem-merge=off`를 단위 시험으로만 확인했다고 적었다. 그래서 "VM의 메모리는 KSM으로 합치지 않는다"에 `(실기 미확인)`을 붙였다(대장 `U-64`). 미확인은 시나리오
  "KSM을 켠 노드의 강화 VM"이고, 기본 설정의 보통 VM에 `mem-merge=off`가 붙어 뜨는 것은 계획 99가 실험실(QEMU 10.1, aarch64 TCG)에서 확인했다고 적었다.
  계획 98은 실험실(QEMU 10.1, Rocky enforcing)에서 seccomp, 사용자 내리기, SELinux 범주가 다른 VM의 디스크·노드 데이터 거부를
  확인했다고 적었다. 계획 99는 실험실 노드에 SMT가 없어 `no_smt`만 확인했고 쿠키는 SMT가 있는 CI 러너의 시험에 맡겼다. 같은 계획은 풍선 장치가
  붙는 것은 확인했지만 게스트가 메모리를 돌려주는 효과와 번역 캐시 전후의 메모리 비교는 확인하지 못했다고 밝혔다. 이 스펙은 장치와 인자만
  요구사항으로 쓰고 그 효과는 쓰지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md` QEMU 격리 — 디스크는 "QEMU는 경로를 보지 않는다", 설명자 넘기기는 "늘 켬" — 기반 이름에 `:`이 있거나, 기반이 있으면서 외부 데이터
    파일이나 모르는 기반 형식을 쓰거나, 기반이 16개를 넘는 디스크는 경로로 연다. UEFI 변수, 라이브 복원 겹층과 NBD 원본, RBD도 설명자로 넘기지 않는다.
  - 같은 절 — 켜기는 `qemu_user_unavailable`로 실패한다 — API 오류 코드가 아니라 `QEMU failed to start:` 뒤에 붙는 까닭의 앞머리다.
  - 같은 절 — GPU VM은 메모리 잠금 한도를 없앤 채 띄운다 — 사용자를 내릴 때만 없앤다.
  - 같은 절 — `orbivisorctl node get`이 "QEMU 격리: seccomp 예 …"처럼 보인다 — CLI는 영어 한 줄(`qemu isolation: seccomp yes, …`)을 stderr에 내고
    JSON 출력이면 내지 않는다. 한국어 줄은 웹만 보인다.
  - `docs/guide/vms.md` 부채널과 메모리 줄이기 — 빈 메모리 돌려주기는 GPU·hugepages VM에 달지 않는다 — 기밀 VM에도 달지 않는다.
  - 같은 절 — 설정은 모두 이미 도는 VM을 다시 켜거나 옮길 때 바뀐다 — 빈 메모리 돌려주기는 옮겨도 바뀌지 않는다. 받는 쪽은 켤 때 기록을 따른다.
  - `docs/guide/security.md` 점검 항목 `qemu-user` — 고칠 설정을 "`[hypervisor]` user"라고 적었다 — 설정 이름은 `qemu_user`이고, 이 절은 모르는 칸을
    거절하므로 `user`로 적으면 설정 읽기가 실패한다.
  - 설계 98 §3.1·§3.3 — 설정 `[qemu] user`, 기능 `qemu-unprivileged` — 설정은 `[hypervisor] qemu_user`이고 그 기능은 없다(계획 98-5가 두지
    않기로 적었다).
  - 설계 98 §3.2 — VM 실행 디렉터리 `root:orbivisor-qemu` 0770, UEFI 변수 0660, `/dev/vfio` 소유권 바꾸기, 켤 때의 RBD `secret` — 코드에 없다.
    QEMU가 root로 떠서 모두 연 뒤 내리므로 켤 때는 필요 없고, RBD `secret`은 실행 중 붙일 때만 쓴다.
  - 설계 98 §5 — VM 상태 `VmStatus.qemu_isolation`과 `vm get` 표시 — 없다. 어느 VM이 옛 격리로 도는지 API로 알 수 없다.
  - 설계 99 §2 — SMT 여부를 `/sys/devices/system/cpu/smt/active`로 본다 — 커널의 `PR_SCHED_CORE_GET` 답만 본다(계획 99가 바꿨다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것). 실제 QEMU를 띄우는 `qemu_driver.rs`와 `qemu_fleece.rs`의 시험은 조건
  (root, SELinux, SMT, seccomp가 있는 QEMU, `ORBIVISOR_TEST_SYSTEMD`)이 맞지 않으면 건너뛴다. CI는 이 둘을 root로 돌리지만 우분투 러너라 SELinux 시험은 돌지 않는
  것으로 보인다.
  - 격리 설정은 따로 적지 않아도 켜져 있다: `sandbox`·`selinux`·`core_scheduling`·`free_page_reporting`의 기본값, 오류 글(실패만 단언).
  - VM의 QEMU는 seccomp 필터 아래에서 돈다: `-sandbox`의 인자 값(사용자를 내리든 아니든 단언하지 않음), "seccomp 없이 빌드한 QEMU".
  - QEMU는 orbivisord와 다른 세션과 VM마다의 스코프에서 돈다: 망·원격 파일 시스템보다 먼저 멈추는 것.
  - QEMU는 받은 것을 연 뒤 권한 없는 사용자로 내려간다: uid 0인 사용자, orbivisord가 root가 아닌 노드.
  - 디스크는 노드가 열어 파일 설명자로 넘긴다: 옛 백업 체인의 파일을 실제로 여는 것(명령줄의 번호만 시험).
  - 실행 중 새로 여는 이미지도 노드가 열어 넘긴다: "노드 열기가 실패한다", 디스크 옮기기의 대상.
  - 설명자로 나타낼 수 없는 이미지는 경로로 연다: 16개를 넘는 기반, RBD.
  - CD 매체와 cloud-init 씨앗도 설명자로 넘긴다: 게스트 도구 CD.
  - tap과 vhost-net 장치도 노드가 열어 넘긴다: 켤 때의 tap과 vhost. "vhost-net을 열 수 없다"는 실행 중 붙이기만 시험이 단언하고 경고와 켜기는 단언하지 않는다.
  - VM마다 다른 SELinux 범주로 QEMU를 띄운다: 도는 VM의 쌍을 실제로 모으는 것(순수 함수만 시험).
  - 넘기는 NBD 소켓은 QEMU의 문맥으로 만든다: 디스크 받기(시험은 백업 읽기만 본다).
  - 코어 스케줄링: "커널이 못 하는 노드", "쿠키를 만들지 못했다".
  - KSM을 켠 설정은 꺼져 있는 노드 KSM만 켠다: "설정을 다시 끈다".
  - TCG 노드는 번역 캐시 크기를 줄인다: `tcg_tb_size_mib = 0`은 일부만 시험이 단언한다. `cmdline.rs::host_cpu_falls_back_to_max_under_tcg`가 `-machine`의 `q35,accel=tcg`를
    단언하고, `-accel` 인자가 없는 것은 단언하지 않는다.
  - CLI: JSON 출력일 때 줄이 없는 것과 stderr.
  - 근거가 `코드`인 요구사항 가운데 일부만 단언하는 시험: RBD 키는 `qemu_user.rs::reads_the_key_of_the_client_section`이 키링에서 칸을 고르는 것만, 노드 상태는
    `bootstrap.rs::witness_registration_records_only_the_role_and_architecture`가 위트니스 상태만, UEFI 변수는 `cmdline.rs`의 Secure Boot 시험이 인자만 단언한다.
- **다루지 않는 것**:
  - 강화 VM의 요구 칸과 강화 노드 판정(`hardened_requires`, `not_hardened`) — `hardened-vm`, 기밀 VM의 펌웨어와 메모리 — `confidential-vm`
  - 격리 항목의 점검과 점수(`qemu-mcs`, `core-scheduling`, `ksm-shared` 등) — `security-baseline`
  - 공유 디스크의 라벨과 `O_DIRECT` — `shared-disks`, 디스크 문구와 마스터 키 — `disk-encryption`
  - TPM·swtpm의 동작과 AppArmor에 막힌 swtpm을 능력 없음으로 알리는 것 — `vm-firmware`. swtpm의 AppArmor 규칙 파일과 설치 스크립트 — 맡은 capability가
    없다(대장 Q-28)
  - 전용 CPU의 스레드 고정과 스코프 `AllowedCPUs`, hugepages — `numa-pinning`, 노드의 CPU·NUMA 구성 보기 — `node-topology`
  - OOM 점수와 호스트 메모리 예약 — `host-reserve`
  - NIC 멀티큐와 vhost-net 성능 — `vm-nics`, 콘솔 소켓 — `vm-console`, 직렬 기록과 QEMU 로그 — `system-logs`
  - 메모리 오버커밋의 위험 확인 — `overcommit`, 켜기·끄기의 상태 전이 — `vm-power`
  - 실행 중 디스크·메모리 붙이기의 절차 — `vm-hotplug`, 디스크 옮기기 — `volume-move`, 백업 — `backups`, 비트맵 — `incremental-backups`, 라이브 복원 — `live-restore`
  - 마이그레이션 자격 증명 만들기와 받기 — `live-migration`, 클러스터 사이 통로 — `fleet-move`·`fleet-receive`
  - 파일 복원 도우미의 사용자·seccomp·cgroup 한도(`[file_restore] run_as`) — `file-restore`, 로컬 디스크 복제를 받는 QEMU — `local-replication`
  - 꾸러미가 사용자와 정책 모듈을 만들고 지우는 것 — 맡은 capability가 없다(대장 Q-28).
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(높음): 스케줄러가 VM을 켤 수 없는 노드를 거르지 않는다. 지금 동작 — `status.qemu_isolation.error`가 있는 노드에서는 모든 켜기가
    실패하지만, 스케줄러는 `qemu_isolation`을 강화 VM의 판정에만 읽는다. 의심하는 까닭 — 노드 상태에 까닭이 있는데도 보통 VM의 후보로 남고,
    강화 VM은 같은 값으로 그 노드를 거른다. 앵커 — `crates/orbivisor-api/src/scheduler.rs::not_hardened`,
    `crates/orbivisor-driver/src/qemu.rs::launch`.
  - 결함 의심(중간): 격리의 뒷조치가 도는 QEMU가 아니라 노드의 지금 설정을 본다. 지금 동작 — `qemu_user`를 비우거나 다른 사용자로 바꾸거나 그 사용자를 쓸 수
    없게 된 채 orbivisord를 다시 시작하면, 이미 내려간 QEMU에 옛 그룹으로 열린 사본 대신 0700 데이터 디렉터리의 TLS 자격 증명 원본이나 새 그룹의 사본을 주고
    소켓과 RBD 키도 같은 조건으로 정한다. SELinux도 끄거나 가를 수 없게 되면 이미 가른 VM에 붙이는 디스크에 라벨을 붙이지 않는다. 의심하는 까닭 — 도는 VM은
    옮길 때 새 설정으로 바뀐다고 하는데 그 마이그레이션이 자격 증명을 읽지 못해 실패할 수 있고, VM을 켤 수 없게 된 노드에서 VM을 빼내는 길도 막힐 수 있다. root에서
    사용자로 바꾸는 쪽은 옛 QEMU가 root라 해당하지 않는다. 앵커 — `crates/orbivisor-driver/src/qemu.rs::tls_dir`,
    `crates/orbivisor-driver/src/qemu.rs::grant_socket`, `crates/orbivisor-driver/src/qemu.rs::open_disk_nodes`,
    `crates/orbivisor-driver/src/qemu.rs::running_label`, `crates/orbivisor-driver/src/qemu_user.rs::gid`.
  - 결함 의심(권한은 높음, 그 뒤 QEMU의 움직임은 중간): 사용자를 내린 QEMU가 라이브 복원의 NBD 원본에 다시 붙지 못할 수 있다. 지금 동작 — 원본 소켓은 0700 데이터
    디렉터리 안의 `backup-run/`에 0600으로 있고 QEMU 그룹에 여는 코드가 없다(여기까지 확신 높음). 처음 연결은 QEMU가 root일 때 하지만, 백업 도우미가 죽어
    다시 뜨면 소켓을 새로 만들므로 300초까지 다시 붙으려는 QEMU는 내려간 사용자로 열어야 한다(실제로 어떻게 끝나는지는 확신 중간). 의심하는 까닭 — 켠 뒤
    경로로 여는 다른 소켓은 그룹에 연다. 앵커 — `crates/orbivisor-qemu/src/cmdline.rs::live_restore_source`,
    `crates/orbivisor-store/src/nbd/serve.rs::bind`, `crates/orbivisor-api/src/tasks/live_restore.rs::ensure_source`,
    `crates/orbivisor-driver/src/qemu.rs::grant_socket`.
  - 결함 의심(중간): 시작할 때의 느린 QEMU 확인이 "못 함"으로 굳는다. 지금 동작 — `-run-with`·`-runas`·`-sandbox`를 받는지 QEMU를 10초까지 돌려 보고, 넘기면 거절과
    똑같이 못 한다고 정해 orbivisord를 다시 시작할 때까지 바꾸지 않는다. 앞의 둘이 모두 넘기면 그 노드는 모든 VM 켜기를 거절하고, 셋째가 넘기면 seccomp 없이
    띄운다. 의심하는 까닭 — 까닭 글은 이 QEMU가 못 한다고 단정하고, 시간을 넘긴 것은 알리지 않는다. 앵커 —
    `crates/orbivisor-driver/src/file_restore.rs::qemu_accepts`, `crates/orbivisord/src/host.rs::detect_sandbox`.
  - 결함 의심(중간): 읽기 전용 파일 시스템의 매체나 기반 이미지 때문에 가르는 노드에서 켜기가 실패할 수 있다. 지금 동작 — 읽기만 할 파일에도 라벨을 새로 쓰고, 이미 맞는
    라벨인지 먼저 보지 않으며, `EOPNOTSUPP`만 넘어가므로 `EROFS`면 켜기나 붙이기가 실패한다. 의심하는 까닭 — 라벨을 두지 못하는 파일 시스템은 건너뛴다는
    같은 함수의 주석과 어긋나고, QEMU 실행 파일은 지금 라벨을 먼저 본다. 앵커 — `crates/orbivisor-driver/src/selinux.rs::set_fd`,
    `crates/orbivisor-driver/src/selinux.rs::ignore_unsupported`, `crates/orbivisor-driver/src/disk_fds.rs::label`.
  - 결함 의심(높음): 기밀 VM의 기록과 장치가 다르다. 지금 동작 — 켤 때 `free_page_reporting`을 정하는 함수는 기밀 VM을 보지 않아
    `status.hardware.free_page_reporting`이 `true`일 수 있는데, 명령줄은 장치를 달지 않는다. 의심하는 까닭 — 기록은 QEMU의 장치 모양을 뜻한다. 앵커 —
    `crates/orbivisor-reconciler/src/worker.rs::reports_free_pages`, `crates/orbivisor-qemu/src/cmdline.rs::build`.
  - 결함 의심(중간, 주인은 `host-reserve`, 대장 `Q-324`): 라이브 복원의 백업 도우미는 orbivisord의 OOM 점수 조정(-900)을 그대로 물려받는다. 의심하는 까닭 — VM의 QEMU,
    복제를 받는 QEMU, 파일 복원 도우미는 모두 0으로 되돌리고, 계획 147 설계에 백업 도우미의 이름이 없다. swtpm도 물려받지만 그 설계 §2.2·§6이 작거나 짧다는 까닭으로 받아들인
    한계다. 앵커 — `crates/orbivisor-driver/src/backup_serve.rs::start_backup_serve`, `crates/orbivisor-driver/src/qemu.rs::reset_oom_child`.
  - 의문: 이 스펙의 겹은 VM의 QEMU에만 걸린다. 로컬 디스크 복제를 받는 QEMU(`crates/orbivisor-driver/src/qemu.rs::launch_receiver`)는 root로 seccomp·SELinux
    범주·쿠키 없이 돌고(계획 98-5가 그대로 둔다고 적었다), swtpm에는 사용자나 SELinux 문맥을 따로 주지 않는다. swtpm에 쿠키를 주지 않는 것은 설계 99 §2가 의도라고
    적었지만, 사용자와 문맥 쪽은 의도인지 적힌 곳을 찾지 못했다.
  - 의문: 사용자 하나를 모든 VM이 함께 쓰므로 SELinux가 없는 노드(AppArmor 포함)에서는 VM끼리 가르는 겹이 없다. 안내서와 계획 98이 남은 일로 적었다.
  - 의문: 도는 다른 VM의 범주는 QMP에 붙은 QEMU에서만 모은다. 응답하지 않아 붙지 못한 QEMU의 쌍은 겹침 확인에서 빠진다. 앵커 —
    `crates/orbivisor-driver/src/qemu.rs::running_categories`.
  - 의문: 쿠키 만들기가 실패해도 기록이 남지 않아 노드 상태는 `on` 그대로다(설계 99 §2가 정한 것). 앵커 — `crates/orbivisor-driver/src/qemu.rs::spawn_detached`.
  - 의문: 가르는 노드에서 경로로 여는 디스크에는 라벨을 붙이지 않아, 열리는지는 그 파일의 원래 라벨에 달렸다. VM을 끈 뒤에도 붙인 라벨은 되돌리지 않는다(뒤쪽은 계획
    98-6이 남은 일로 적었다). 앵커 — `crates/orbivisor-driver/src/disk_fds.rs::label`.
  - 의문: cloud-init 씨앗은 한 VM만 읽는데 범주 없는 라벨을 받는다. 실행 디렉터리에 범주를 붙인 뒤 넘기는 매체로 다시 붙이기 때문이고, 일부러 그런 것인지 적힌 곳을 찾지
    못했다. 디렉터리에는 범주가 남는다. 앵커 — `crates/orbivisor-driver/src/disk_fds.rs::open_launch`.
  - 의문: 기반 없이 외부 데이터 파일만 쓰는 qcow2는 경고 없이 설명자로 넘긴다. 같은 파일의 주석은 외부 데이터 파일이면 경로로 둔다고 한다. 그런 이미지로 켰을 때 QEMU가
    여는지는 확인하지 못했다. 앵커 — `crates/orbivisor-driver/src/disk_fds.rs::qcow2_backing`.
  - 대장 `Q-301`(`vm-console`과 함께): 실행 디렉터리와 `vnc.sock`의 권한 값을 정하는 코드가 없다. "VM의 실행 디렉터리" 시나리오가 지금 동작이다.
