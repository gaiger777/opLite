# containers

> 기준 main `1100a375` (2026-12-31) · 도메인 compute · 계보 계획 175, 176, 189 · 안내서 `docs/guide/containers.md`

## Purpose

운영자는 카탈로그의 루트 파일 시스템 묶음으로 리눅스 시스템 컨테이너를 만든다. 컨테이너는 VM과 같은 자원으로 관리하며, 노드 커널을 함께 쓰는 일반 격리와 자기 커널로 부팅하는 강한 격리 중 하나를 쓴다.

## Requirements

### Requirement: VM과 컨테이너는 만든 뒤 서로 바꿀 수 없다

API는 생성 시 `spec.container`가 있으면 컨테이너로 분류하고 이후에는 이 칸의 추가와 제거를 거부해야 한다(SHALL).

#### Scenario: VM을 컨테이너로 바꾸거나 반대로 바꾼다

- **WHEN** `PUT /vms/vm`으로 `container: {}`를 추가하거나 `PUT /vms/ct`로 기존 `container`를 뺀다
- **THEN** 두 요청 모두 400 `container_immutable`이다

### Requirement: API에서 격리를 생략하면 노드 커널을 쓴다

API는 빈 `container`를 일반 격리로 읽고 강한 격리를 선택한 경우에만 `isolation`을 응답에 써야 한다(SHALL).

#### Scenario: 같은 이미지로 격리를 달리한다

- **WHEN** `container: {}`와 `container: {"isolation":"vm"}`을 각각 보낸다
- **THEN** 첫째는 `shared`로 해석하고 둘째에는 `isolation: vm`을 남긴다
- **AND** 루트 볼륨의 `content`는 각각 `rootfs`와 `guest-rootfs`다

### Requirement: 클러스터 전체가 격리 방식을 알아야 한다

API는 위트니스를 포함한 모든 노드가 `containers`를 알 때만 컨테이너를 허용하고 강한 격리를 요청하면 `container-vm`도 요구해야 한다(SHALL).

#### Scenario: 컨테이너를 모르는 노드가 남아 있다

- **WHEN** `POST /containers`를 보내거나 `POST /vms`로 `cdroms`도 들어 있는 컨테이너를 만든다
- **THEN** 409 `cluster_upgrading`이고 두 번째 요청에서도 설정 충돌보다 기능 부족을 먼저 알린다

#### Scenario: 강한 격리만 모르는 노드가 있다

- **WHEN** `isolation: vm`으로 만들거나 기존 일반 컨테이너의 격리를 올린다
- **THEN** 409 `cluster_upgrading`이고 기존 루트는 `rootfs`로 남는다

### Requirement: 커널을 공유할 때만 추가 권한을 요구한다

API는 일반 격리 컨테이너를 만들거나 복제할 때 대상 폴더에, 기존 일반 컨테이너의 `nesting`을 바꿀 때 그 VM에 `vm.container` 권한을 요구해야 한다(SHALL).

#### Scenario: 운영자에게 일반 VM 생성과 편집 권한만 있다

- **GIVEN** `operator`가 대상 풀과 네트워크를 쓸 수 있고 `vm.container`는 없다
- **WHEN** 일반 컨테이너 생성과 복제, `nesting: true` 변경을 각각 요청한다
- **THEN** 모두 403이고 같은 컨테이너의 이름표만 고치는 요청은 200이다

#### Scenario: 자기 커널로 실행한다

- **GIVEN** 같은 운영자가 `vm.create`와 필요한 자원 권한을 가지고 있다
- **WHEN** `POST /vms`로 `guest-rootfs`를 붙여 강한 격리로 만든다
- **THEN** 201이고 일반 컨테이너를 끄고 강한 격리로 올리는 요청도 200이다

### Requirement: 격리는 끈 뒤 강한 쪽으로만 바꾼다

API는 기존 VM의 `spec.container` 값이 달라질 때 변경 전 `spec.power`가 `stopped`이고 변경 전 `status.phase`가 `stopped` 또는 `failed`인 경우에만 변경을 허용하며 강한 격리에서 일반 격리로 돌아가는 요청은 거부해야 한다(SHALL).

#### Scenario: 일반 컨테이너를 끄지 않았다

- **WHEN** 권한이 있는 사용자가 실행 중에 `nesting`을 변경한다
- **THEN** 409 `vm_running`이다

#### Scenario: 한 번 올린 격리는 관리자로도 내릴 수 없다

- **WHEN** 정지한 컨테이너의 격리를 `vm`으로 올린 뒤 관리자가 `container: {}`로 바꾼다
- **THEN** 400 `container_isolation`이다

### Requirement: 강한 격리에 넘긴 루트에는 표시를 남긴다

API는 일반 루트를 강한 격리에 쓰기 전에 볼륨의 `content`를 `guest-rootfs`로 바꾸고 이후 일반 컨테이너에 붙이지 못하게 해야 한다(SHALL).

#### Scenario: 격리를 올린 뒤 루트를 다시 일반 격리에 쓴다

- **WHEN** `PUT /vms/ct`로 격리를 올리고 `guest-rootfs`인 볼륨을 일반 컨테이너에 붙이려 한다
- **THEN** 격리 변경은 200이고 볼륨 연결은 400 `rootfs_volume`이다

#### Scenario: 이미 쓰는 이름으로 생성한다

- **WHEN** `ct`가 존재할 때 다른 `rootfs` 볼륨 `spare`를 붙여 `POST /vms`로 강한 격리의 `ct`를 요청한다
- **THEN** 409이고 `spare`는 `rootfs`로 남는다

### Requirement: 컨테이너와 함께 쓸 수 없는 설정을 한 번에 알린다

API는 컨테이너에 허용하지 않는 장치·자원·격리 옵션을 검사할 때 충돌하는 칸 이름을 `details.conflicts`에 정해진 순서로 모아야 한다(SHALL).

#### Scenario: 여러 칸이 함께 충돌한다

- **WHEN** `POST /vms`로 CD, 부팅 메모리보다 큰 상한, 게스트 에이전트 채널을 함께 지정한다
- **THEN** 400 `container_conflicts`이고 목록은 `["cdroms","max_memory_mib","guest_agent"]`다
- **AND** 같은 `POST /vm-checks`는 200이고 `problems[0].code`가 `container_conflicts`다

#### Scenario: 장치와 CPU 설정을 검사한다

- **WHEN** 두 번째 디스크, 읽기 전용 루트, TPM, GPU, `secure_boot`, `numa`, `hugepages`, 게스트 OS, 암호화, 기밀 VM, 강화 VM, 복제 설정을 각각 준다
- **THEN** 각 칸이 충돌하며, `host` 이외 CPU 모델이나 별도 CPU 플래그도 `cpu`로 잡힌다
- **AND** 코어 수와 같은 `max_vcpus`, 부팅 메모리와 같은 `max_memory_mib`, 전용 CPU 정책은 충돌하지 않는다

#### Scenario: 강한 격리의 장치와 중첩 설정

- **WHEN** 강한 격리에 `nesting: true`를 추가한다
- **THEN** 400 `container_conflicts`이고 목록은 `["nesting"]`이다
- **AND** 강한 격리에서 루트 버스가 `virtio-blk`가 아니거나 NIC 모델이 `virtio`가 아니면 각각 `disks`, `nics`로 잡힌다

### Requirement: 루트 볼륨과 VM 디스크를 구분한다

API는 기존 볼륨으로 컨테이너를 만들 때 루트 하나를 요구하고 일반 VM에 컨테이너 루트를 붙이는 요청을 거부해야 한다(SHALL).

#### Scenario: VM과 컨테이너의 디스크를 바꿔 쓴다

- **WHEN** `POST /vms`에서 컨테이너에 일반 디스크를 붙이거나 루트를 빼거나, 일반 VM에 `rootfs` 또는 `guest-rootfs`를 붙인다
- **THEN** 모두 400 `rootfs_volume`이고 `POST /vms/vm/disks`로 `rootfs`를 뒤늦게 붙여도 같다

### Requirement: 이미지에서 만들 때는 디스크를 받지 않는다

API는 `POST /containers`에서 `spec.container`가 있고 디스크가 비어 있을 때만 루트를 직접 만들어야 한다(SHALL).

#### Scenario: 루트를 이중으로 지정하거나 컨테이너 설정을 뺀다

- **WHEN** `spec.disks`에 `disk`를 넣거나 `spec.container`를 `null`로 보낸다
- **THEN** 두 요청 모두 400 `invalid_request`이고 `web-root` 볼륨은 만들어지지 않는다

### Requirement: 카탈로그와 루트 풀을 먼저 확인한다

API는 요청한 머신 아키텍처와 일치하는 카탈로그의 `rootfs` 이미지, Ceph RBD 이외의 풀, 이미지 최소 크기 이상인 양의 512바이트 배수만 받아야 한다(SHALL).

#### Scenario: 없는 이미지와 VM 디스크 이미지를 구별한다

- **WHEN** `image`에 `none`과 VM용 `ubuntu-24.04`를 각각 준다
- **THEN** 차례로 404 `not_found`와 400 `rootfs_image`다

#### Scenario: 크기가 부족하거나 풀을 쓸 수 없다

- **WHEN** 최소 크기가 512바이트보다 큰 `mini`에 `size_bytes: 512`를 주거나 없는 풀을 준다
- **THEN** 각각 400 `invalid_request`다

#### Scenario: 크기 정렬과 풀 종류

- **WHEN** 최소 크기는 넘지만 512로 나누어떨어지지 않는 크기 또는 RBD 풀을 준다
- **THEN** 400 `invalid_request`다

### Requirement: 처음 적을 값은 요청의 최상위에서 받는다

API는 컨테이너 생성 요청의 `cloud_init`에서 호스트 이름·비밀번호·SSH 키·네트워크·DNS를 검사하고 평문 비밀번호는 해시로 바꾼 뒤 응답에서 가려야 한다(SHALL).

#### Scenario: 처음 쓸 로그인과 네트워크 정보

- **WHEN** `web`에 호스트 이름 없이 비밀번호와 SSH 키를 준다
- **THEN** 작업 응답의 `spec.op.draft.cloud_init.password`는 가려지고 루트 작성 요청에는 해시와 SSH 키, 호스트 이름 `web`이 들어간다

#### Scenario: 초기화 스크립트 또는 잘못된 호스트 이름

- **WHEN** `cloud_init.user_data`를 주거나 `hostname`에 공백을 넣는다
- **THEN** 400 `invalid_request`다

### Requirement: 만드는 중에도 이름과 주소를 예약한다

API는 다른 `POST /containers`를 처리할 때 아직 저장되지 않은 생성 작업의 컨테이너와 루트도 이름과 주소 배정에 반영해야 한다(SHALL).

#### Scenario: 첫 작업이 아직 끝나지 않았다

- **GIVEN** `web`을 만드는 작업이 대기 중이다
- **WHEN** `web`과 `db` 생성을 차례로 요청한다
- **THEN** `web`은 409 `name_taken`이고 `db`는 202다
- **AND** 두 생성 작업의 `draft.spec.nics[0].mac`은 서로 다르다

### Requirement: 격리 방식에 맞는 노드에 배치한다

스케줄러는 일반 격리에 `status.containers.ready`, 강한 격리에 `status.containers.isolation.ready`를 요구하고 일반 격리와 강화 VM의 동시 배치를 양방향으로 막아야 한다(SHALL).

#### Scenario: 일반 컨테이너와 강화 VM이 자리를 두고 다툰다

- **GIVEN** 노드 `a`와 `b`가 둘 다 준비됐다
- **WHEN** 한쪽이 이미 `a`에 있고 다른 쪽을 배치한다
- **THEN** 어느 쪽이 먼저였든 `a`를 제외하고 `b`를 고른다

#### Scenario: 강한 격리만 준비된 노드

- **WHEN** `containers.ready=false`이고 `containers.isolation.ready=true`인 노드를 검사한다
- **THEN** 일반 격리에는 준비되지 않은 까닭을 돌려주고 강한 격리는 이 검사에서 통과한다

### Requirement: 컨테이너를 맡을 노드가 없으면 까닭을 알린다

API는 위트니스를 제외한 모든 후보가 컨테이너 조건으로 탈락하면 409 `container_unavailable`을 돌려주고 노드 이름을 볼 수 있는 사용자에게만 노드별 까닭을 보여야 한다(SHALL).

#### Scenario: 유일한 노드에서 crun을 쓸 수 없다

- **WHEN** 관리자가 `node1`만 있는 곳에서 일반 컨테이너를 `running` 또는 `stopped`로 만들거나 기존 컨테이너를 켠다
- **THEN** 세 요청 모두 409 `container_unavailable`이고 생성 응답의 `details.nodes.node1`에는 `crun is missing`이 들어간다

#### Scenario: 노드 이름을 볼 수 없다

- **WHEN** 해당 권한 없이 같은 생성 요청을 보낸다
- **THEN** 오류 코드는 그대로이고 `details`와 메시지에서 노드별 까닭을 뺀다

### Requirement: 루트를 완성한 뒤 컨테이너를 등록한다

API는 `POST /containers`를 수락하면 새 VM의 id를 대상으로 하는 `container-create` 작업과 202를 돌려주고 실행기는 이미지 검증과 루트 작성을 마친 뒤 그 id로 VM을 등록해야 한다(SHALL).

#### Scenario: 일반 컨테이너를 켜진 상태로 요청한다

- **WHEN** `web`을 `mini`에서 `size_bytes: 1073741824`, `power: running`으로 만든다
- **THEN** 작업이 `succeeded`가 되면 `GET /vms/web`의 id가 작업의 `spec.target`과 같고 원하는 전원은 `running`이다
- **AND** `web-root`는 `raw` 형식, `rootfs` 종류, `ready` 단계이고 받은 묶음 파일은 지워진다

#### Scenario: 강한 격리로 루트를 만든다

- **WHEN** 같은 요청에 `isolation: vm`을 준다
- **THEN** 작업은 루트 작성기에 `own_kernel=true`를 넘기고 성공한 볼륨은 `guest-rootfs`다

### Requirement: 루트 작성 실패를 정리한다

실행기는 체크섬 확인이나 루트 작성이 실패하면 작업을 실패로 끝내고 그 작업의 임시 파일과 미완성 볼륨을 정리해야 한다(SHALL).

#### Scenario: 체크섬이 맞지 않거나 systemd가 없다

- **WHEN** 잘못된 체크섬의 이미지 또는 루트 작성기가 거부한 이미지를 사용한다
- **THEN** 작업은 `failed`이고 `GET /vms/web`과 `GET /volumes/web-root`는 404이며 받은 파일이 남지 않는다
- **AND** 정상 이미지로 같은 이름을 다시 요청하면 성공한다

### Requirement: 일반 격리의 실행 환경을 점검한다

노드는 일반 격리의 실행 도구·커널·SELinux·실행 파일 감시 조건을 차례로 확인하고 처음 막힌 까닭을 `containers.reason`에 알려야 한다(SHALL).

#### Scenario: 도구 또는 커널 기능이 부족하다

- **WHEN** `crun`이 1.8 미만이거나 `mount --version`에 `idmapping`이 없거나 cgroup v2가 없거나 `user.max_user_namespaces`가 0이다
- **THEN** `ready=false`이고 처음 해당하는 항목을 알린다

#### Scenario: SELinux 또는 실행 파일 감시가 준비되지 않았다

- **WHEN** SELinux가 켜졌는데 컨테이너 도메인이 없거나 IMA가 컨테이너 제외 규칙보다 먼저 실행 파일을 측정한다
- **THEN** 앞의 경우 `container-selinux` 설치를, 뒤의 경우 노드 재시작을 안내한다
- **AND** SELinux가 없고 기존 감시 규칙이 실행 파일을 측정하면 감시를 끈 뒤 재시작하도록 안내한다

### Requirement: 강한 격리는 부팅할 때 이미지와 가속 방식을 다시 검사한다

노드는 강한 격리로 켤 때 도우미 이미지의 해시와 컨테이너 지원 여부를 확인하고 `allow_emulated_isolation`을 켰을 때만 TCG를 허용해야 한다(SHALL).

#### Scenario: 준비 상태를 보고한 뒤 부팅 조건이 달라졌다

- **WHEN** `initrd.img`가 바뀌거나 이미지에 상자 모드가 없거나 에뮬레이션을 허용하지 않은 노드에서 가속 방식이 TCG다
- **THEN** 각각 해시 불일치, 컨테이너 미지원, 하드웨어 가상화 부재로 `StartFailed`가 된다

#### Scenario: 시험용 노드가 TCG 사용을 허용한다

- **WHEN** 확인한 이미지가 상자 모드를 지원하고 TCG를 허용한다
- **THEN** `containers.isolation.ready`와 `emulated`가 모두 참이고 QEMU 인자에 `opl.box=1`이 들어간다

### Requirement: 루트 묶음은 새 루트 안에서만 푼다

노드의 도우미는 이미지의 항목 수와 경로·종류를 검사하고 루트를 벗어나는 쓰기와 특수 파일 생성을 차단해야 한다(SHALL).

#### Scenario: 묶음의 항목 수나 경로가 허용 범위를 벗어난다

- **WHEN** 항목이 2,000,000개를 넘거나 루트 밖을 가리키는 하드 링크 또는 `dev` 밖의 장치 파일이 있다
- **THEN** 풀기를 실패로 끝내고 루트 밖 파일을 바꾸지 않는다
- **AND** 배포판이 넣은 `dev/null`은 만들지 않고 건너뛴다

### Requirement: 일반 격리는 완성 표시가 있는 루트로만 시작한다

노드는 일반 컨테이너를 켤 때 ext4 슈퍼블록과 `opl-rootfs` 이름표를 확인한 뒤에만 실행 서비스를 시작해야 한다(SHALL).

#### Scenario: 이름표가 비슷한 볼륨

- **WHEN** 이름표가 `opl-rootfs2`이거나 볼륨 파일이 비어 있다
- **THEN** `rootfs is not finished`로 거부하고 실행한 서비스는 0개다

### Requirement: 노드에서 컨테이너별 사용자를 구분한다

노드는 일반 격리 컨테이너마다 겹치지 않는 65,536개씩의 사용자 번호 범위를 배정하고 SELinux를 쓸 때에는 서로 다른 범주를 줘야 한다(SHALL).

#### Scenario: 같은 노드에 세 대를 켠다

- **WHEN** SELinux를 쓰는 노드에서 일반 컨테이너 세 대를 시작한다
- **THEN** 임의의 두 `uid_base` 차이는 65,536 이상이고 `categories`도 서로 다르다

### Requirement: 중첩 허용은 경로 제한만 푼다

노드는 일반 격리에서 `nesting`을 켜면 OCI 설정의 가림·읽기 전용 경로만 비우고 다른 격리 설정은 유지해야 한다(SHALL).

#### Scenario: 일반 격리의 기본 가림 경로

- **WHEN** `nesting`이 꺼진 일반 컨테이너의 OCI 설정을 만든다
- **THEN** `linux.maskedPaths`의 12개 경로에 `/sys/devices/virtual/nvme-fabrics`가 포함된다

#### Scenario: 중첩을 허용한 실행 설정

- **WHEN** 같은 설정에서 `nesting`만 참으로 바꾼다
- **THEN** `linux.maskedPaths`와 `linux.readonlyPaths`가 빈 배열이 되고 `seccomp`, 사용자 번호 매핑과 장치 제한은 그대로다

### Requirement: 지원하지 않는 작업은 실행기에 넘기지 않는다

API는 컨테이너가 지원하지 않는 동작을 요청받으면 작업 생성 전에 409 `container_unsupported`로 거부해야 한다(SHALL).

#### Scenario: VM 전용 작업을 요청한다

- **WHEN** 일반 컨테이너에 내보내기, 암호화, 펌웨어 초기화, 템플릿 변환을 각각 요청한다
- **THEN** 네 요청 모두 409 `container_unsupported`다
- **AND** 작업 생성 검사에서도 복제 대상 노드와의 디스크 동기화, 게스트 도구 설치·업데이트와 라이브 복원을 허용하지 않는다

#### Scenario: 다른 클러스터의 컨테이너 백업을 받는다

- **WHEN** `POST /backups/receive`로 일반 격리의 백업을 보낸 뒤 같은 명세의 격리를 `vm`으로 바꿔 보낸다
- **THEN** 일반 격리는 409 `container_unsupported`이고 강한 격리는 `container-vm`이 빠진 노드가 있으면 409 `cluster_upgrading`, 모든 노드가 지원하면 수락한다

### Requirement: CLI는 노드 기능과 준비 상태로 기본 격리를 정한다

CLI는 `vm create --container`의 격리와 중첩을 생략하면 모든 노드가 `container-vm`을 알면서 위트니스 외에 강한 격리가 준비된 노드가 있거나 노드 조회가 금지된 경우에 강한 격리를 선택해야 한다(SHALL).

#### Scenario: 준비된 노드가 있어도 옛 노드가 남아 있다

- **WHEN** 노드 한 대에 `container-vm`이 없거나 강한 격리를 켤 수 있는 노드가 없다
- **THEN** `spec.container`는 `{"nesting":false}`이고 일반 격리가 된다

#### Scenario: 노드를 조회할 수 없다

- **WHEN** `GET /nodes`가 403 `forbidden`이다
- **THEN** `isolation: vm`으로 생성 요청을 보낸다

#### Scenario: 사용자가 격리 또는 중첩을 지정했다

- **WHEN** 머신을 지정하고 `--isolation vm`, `--isolation shared`, `--nesting`을 각각 따로 준다
- **THEN** 격리 선택을 위해 노드를 조회하지 않고 각각 강한 격리, 일반 격리, `nesting: true`인 일반 격리를 보낸다

### Requirement: 만들기 화면은 같은 Ubuntu의 VM과 일반 격리 컨테이너를 비교한다

웹은 컨테이너 만들기 화면에서 사용자가 선택한 격리 방식과 관계없이 Ubuntu VM과 일반 격리 컨테이너의 차이를 일곱 항목으로 안내해야 한다(SHALL).

#### Scenario: 만들기 전에 두 방식을 비교한다

- **WHEN** 컨테이너 만들기 화면을 연다
- **THEN** 비교표에 메모리, 가상 장치, 커널, 시작 시간, 이미지, 격리 수준, 실행 중 이동이 차례로 나온다
- **AND** VM은 자체 커널을 부팅하고, 일반 격리 컨테이너는 노드 커널을 공유하며 Ubuntu만 실행한 예에서 약 60 MB를 쓴다고 안내한다

#### Scenario: 강한 격리를 선택한다

- **WHEN** 격리 선택을 강한 격리로 바꾼다
- **THEN** 표의 두 번째 비교 대상은 여전히 일반 격리다. 격리 수준과 실행 중 이동 행에는 강한 격리에서 격리 수준이 높아지고 실행 중 이동도 가능하다는 설명이 있다

### Requirement: 웹 화면은 사용할 수 있는 격리 방식을 표시한다

웹 화면은 강한 격리가 준비되면 이를 먼저 선택하고 `vm.container` 권한이 없는 사용자에게 일반 격리 선택을 막아야 한다(SHALL).

#### Scenario: 노드가 두 격리 방식을 모두 지원한다

- **WHEN** `vm.container`가 없는 운영자가 컨테이너 만들기 화면을 연다
- **THEN** 강한 격리가 선택되고 일반 격리는 비활성화되며 중첩 허용 칸은 나타나지 않는다

#### Scenario: 강한 격리를 지원하지만 현재 켤 수 없다

- **GIVEN** 유일한 노드 `node-a`가 `container-vm`을 알리고 일반 격리만 준비됐으며 강한 격리의 까닭은 `this node has no hardware virtualization (KVM)`이다
- **WHEN** 관리자가 만들기 화면을 열고 기본으로 선택된 일반 격리에서 강한 격리로 바꾼다
- **THEN** 노드 이름과 함께 물리 서버에서는 BIOS의 Intel VT-x 또는 AMD-V를, VM에서는 중첩 가상화를 켜라는 안내가 나온다

### Requirement: 웹은 선택한 격리 방식으로 켤 수 없는 까닭을 노드별로 보인다

컨테이너 만들기 화면은 위트니스를 뺀 노드 중 선택한 격리 방식이 준비된 곳이 하나도 없으면 각 노드가 알린 까닭을 정해진 접두사에 따라 화면 언어로 바꿔 보여야 한다(SHALL).

#### Scenario: 일반 격리를 고른다

- **WHEN** 일반 격리의 `status.containers.reason`이 `crun is not installed`인 노드만 있다
- **THEN** 그 노드에 crun 1.8 이상이 필요하다고 안내한다
- **AND** 일반 격리가 준비된 노드가 하나라도 있으면 노드별 목록을 보이지 않는다

#### Scenario: 강한 격리를 고른다

- **WHEN** 모두 강한 격리가 준비되지 않았고 `status.containers.isolation.reason`이 한 노드에는 `no helper image in`으로 시작하고 다른 노드에는 없다
- **THEN** 첫 노드에는 같은 버전의 `orbivisor-restore` 설치를, 둘째 노드에는 업그레이드를 안내한다

#### Scenario: 번역할 수 있는 까닭과 모르는 까닭

- **WHEN** 서버가 KVM, 도우미 이미지, crun, mount의 사용자 ID 변환, cgroup v2, 사용자 네임스페이스, SELinux 컨테이너 도메인 중 하나에 해당하는 접두사를 보낸다
- **THEN** 해당 안내 문구로 바꾸며 `crun did not answer in time`처럼 접두사가 맞지 않는 글은 원문으로 보인다

### Requirement: 복구 보류 중 즉시 시작할 컨테이너에는 관리자 권한이 필요하다

API는 복구 보류 중 `POST /containers`로 즉시 실행을 요청하면 루트의 `cluster.admin` 권한을 확인해야 한다(SHALL).

#### Scenario: 즉시 실행과 정지 생성

- **WHEN** 관리 권한 없이 `spec.power=running`으로 요청한다
- **THEN** 작업을 만들기 전에 409 `restore_hold`로 거절한다
- **AND** 정지 상태로 만들 때는 이 검사를 거치지 않는다

#### Scenario: 관리자가 즉시 실행을 허용한다

- **WHEN** 권한이 있는 관리자의 즉시 실행 요청으로 작업이 만들어진다
- **THEN** 해당 VM을 복구 보류 중에도 시작할 수 있도록 기록한다
- **AND** 감사 상세에는 이름·이미지·풀과 중첩 허용 시 `with nesting`이 남는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| VM과 컨테이너는 만든 뒤 서로 바꿀 수 없다 | `crates/orbivisor-api/src/containers.rs::check_spec` | `crates/orbivisor-api/tests/containers.rs::a_vm_never_becomes_a_container_or_back` | 시험 |
| API에서 격리를 생략하면 노드 커널을 쓴다 | `crates/orbivisor-types/src/container.rs::ContainerSpec` `crates/orbivisor-types/src/container.rs::root_content` | `crates/orbivisor-types/src/container.rs::strong_isolation_is_written_only_when_chosen` `crates/orbivisor-types/src/container.rs::only_shared_containers_use_the_kernel_of_the_node` | 시험 |
| 클러스터 전체가 격리 방식을 알아야 한다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/containers.rs::require_containers` `crates/orbivisor-api/src/containers.rs::create_container` | `crates/orbivisor-api/tests/containers.rs::containers_wait_for_every_node` `crates/orbivisor-api/tests/containers.rs::creation_requests_are_checked_before_anything_is_made` `crates/orbivisor-api/tests/containers.rs::isolation_only_goes_up_and_marks_the_root` `crates/orbivisor-api/tests/containers.rs::strong_isolation_needs_no_container_privilege` | 시험 |
| 커널을 공유할 때만 추가 권한을 요구한다 | `crates/orbivisor-api/src/containers.rs::check_privilege` `crates/orbivisor-api/src/vms.rs::create_vm` `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/snapshots.rs::plan_clone` | `crates/orbivisor-api/tests/containers.rs::creating_a_container_needs_its_own_privilege` `crates/orbivisor-api/tests/containers.rs::strong_isolation_needs_no_container_privilege` `crates/orbivisor-api/tests/containers.rs::isolation_only_goes_up_and_marks_the_root` | 시험 |
| 격리는 끈 뒤 강한 쪽으로만 바꾼다 | `crates/orbivisor-api/src/containers.rs::check_spec` `crates/orbivisor-api/src/vms.rs::is_stopped` | `crates/orbivisor-api/tests/containers.rs::isolation_only_goes_up_and_marks_the_root` | 시험 |
| 강한 격리에 넘긴 루트에는 표시를 남긴다 | `crates/orbivisor-api/src/containers.rs::mark_root` `crates/orbivisor-api/src/containers.rs::check_volume` `crates/orbivisor-api/src/vms.rs::create_vm` `crates/orbivisor-api/src/vms.rs::update_vm` | `crates/orbivisor-api/tests/containers.rs::isolation_only_goes_up_and_marks_the_root` `crates/orbivisor-api/tests/containers.rs::a_guest_root_never_backs_a_shared_container` `crates/orbivisor-api/tests/containers.rs::a_taken_name_leaves_the_root_alone` | 시험 |
| 컨테이너와 함께 쓸 수 없는 설정을 한 번에 알린다 | `crates/orbivisor-types/src/container.rs::container_conflicts` `crates/orbivisor-api/src/containers.rs::check_spec` | `crates/orbivisor-api/tests/containers.rs::every_conflict_is_listed_at_once` `crates/orbivisor-api/tests/containers.rs::strong_isolation_needs_no_container_privilege` `crates/orbivisor-types/src/container.rs::conflicts_name_each_field` `crates/orbivisor-types/src/container.rs::equal_limits_and_dedicated_cpus_are_allowed` | 시험 |
| 루트 볼륨과 VM 디스크를 구분한다 | `crates/orbivisor-api/src/containers.rs::check_spec` `crates/orbivisor-api/src/containers.rs::check_volume` | `crates/orbivisor-api/tests/containers.rs::root_volumes_are_only_for_containers` `crates/orbivisor-api/tests/containers.rs::a_guest_root_never_backs_a_shared_container` | 시험 |
| 이미지에서 만들 때는 디스크를 받지 않는다 | `crates/orbivisor-api/src/containers.rs::create_container` | `crates/orbivisor-api/tests/containers.rs::creation_requests_are_checked_before_anything_is_made` | 시험 |
| 카탈로그와 루트 풀을 먼저 확인한다 | `crates/orbivisor-api/src/containers.rs::create_container` `crates/orbivisor-api/src/containers.rs::check_root_pool` | `crates/orbivisor-api/tests/containers.rs::creation_requests_are_checked_before_anything_is_made` | 시험 |
| 처음 적을 값은 요청의 최상위에서 받는다 | `crates/orbivisor-api/src/containers.rs::guest_values` `crates/orbivisor-api/src/volumes.rs::public_task` `crates/orbivisor-api/src/tasks/container.rs::create` | `crates/orbivisor-api/tests/containers.rs::one_request_makes_a_running_container` `crates/orbivisor-api/tests/containers.rs::creation_requests_are_checked_before_anything_is_made` | 시험 |
| 만드는 중에도 이름과 주소를 예약한다 | `crates/orbivisor-api/src/containers.rs::pending` `crates/orbivisor-api/src/containers.rs::create_container` `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-api/tests/containers.rs::names_are_taken_while_a_container_is_being_made` | 시험 |
| 격리 방식에 맞는 노드에 배치한다 | `crates/orbivisor-api/src/scheduler.rs::no_container` | `crates/orbivisor-api/src/scheduler.rs::containers_need_a_ready_node_without_hardened_vms` | 시험 |
| 컨테이너를 맡을 노드가 없으면 까닭을 알린다 | `crates/orbivisor-api/src/containers.rs::unavailable` `crates/orbivisor-api/src/containers.rs::build_node` `crates/orbivisor-api/src/vms.rs::hide_node_reasons` | `crates/orbivisor-api/tests/containers.rs::a_container_goes_only_to_a_ready_node` | 시험 |
| 루트를 완성한 뒤 컨테이너를 등록한다 | `crates/orbivisor-api/src/containers.rs::create_container` `crates/orbivisor-api/src/tasks/container.rs::create` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` | `crates/orbivisor-api/tests/containers.rs::one_request_makes_a_running_container` `crates/orbivisor-api/tests/containers.rs::a_strong_container_gets_a_marked_root` | 시험 |
| 루트 작성 실패를 정리한다 | `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks/clone.rs::discard` `crates/orbivisor-api/src/tasks/download.rs::fetch_checked` | `crates/orbivisor-api/tests/containers.rs::a_failed_build_leaves_nothing` | 시험 |
| 일반 격리의 실행 환경을 점검한다 | `crates/orbivisor-driver/src/container/probe.rs::not_ready` `crates/orbivisor-driver/src/container/probe.rs::records_containers` | `crates/orbivisor-driver/src/container/probe.rs::crun_must_be_new_enough` `crates/orbivisor-driver/src/container/probe.rs::mount_must_shift_ids` `crates/orbivisor-driver/src/container/probe.rs::the_kernel_must_have_cgroup2_and_user_namespaces` `crates/orbivisor-driver/src/container/probe.rs::selinux_needs_the_container_domain` `crates/orbivisor-driver/src/container/probe.rs::the_executable_watch_must_leave_out_containers` | 시험 |
| 강한 격리는 부팅할 때 이미지와 가속 방식을 다시 검사한다 | `crates/orbivisor-driver/src/qemu.rs::box_image` `crates/orbivisor-driver/src/container/isolation.rs::probe` | `crates/orbivisor-driver/src/qemu.rs::a_container_needs_a_checked_kernel_image` `crates/orbivisor-driver/src/container/isolation.rs::a_node_needs_virtualization_and_a_checked_image` | 시험 (실기 미확인) |
| 루트 묶음은 새 루트 안에서만 푼다 | `crates/orbivisor-driver/src/container/build.rs::inside` `crates/orbivisor-driver/src/container/unpack.rs::unpack` | `crates/orbivisor-driver/src/container/unpack.rs::bad_archives_are_refused_and_write_nothing_outside` `crates/orbivisor-driver/src/container/unpack.rs::too_many_files_are_refused` `crates/orbivisor-driver/src/container/unpack.rs::a_system_archive_is_unpacked_without_its_devices` | 시험 |
| 일반 격리는 완성 표시가 있는 루트로만 시작한다 | `crates/orbivisor-driver/src/container/driver.rs::start` `crates/orbivisor-driver/src/container/rootfs.rs::finished` | `crates/orbivisor-driver/src/container/driver.rs::only_a_finished_root_starts` | 시험 |
| 노드에서 컨테이너별 사용자를 구분한다 | `crates/orbivisor-driver/src/container/driver.rs::launch` `crates/orbivisor-driver/src/container/ids.rs::allocate` | `crates/orbivisor-driver/src/container/driver.rs::containers_on_a_node_share_no_ids` | 시험 |
| 중첩 허용은 경로 제한만 푼다 | `crates/orbivisor-driver/src/container/config.rs::oci_config` `crates/orbivisor-driver/src/container/config.rs::MASKED` | `crates/orbivisor-driver/src/container/config.rs::nesting_only_uncovers_proc` | 시험 |
| 지원하지 않는 작업은 실행기에 넘기지 않는다 | `crates/orbivisor-api/src/containers.rs::refuse` `crates/orbivisor-api/src/containers.rs::check_op` `crates/orbivisor-types/src/container.rs::container_allows` `crates/orbivisor-api/src/backup_receive.rs::adapt_spec` | `crates/orbivisor-api/tests/containers.rs::unsupported_actions_say_so` `crates/orbivisor-api/src/containers.rs::tasks_that_a_container_cannot_do_are_not_created` `crates/orbivisor-api/tests/containers.rs::containers_are_not_received_from_other_clusters` | 시험 |
| CLI는 노드 기능과 준비 상태로 기본 격리를 정한다 | `crates/orbivisorctl/src/cli.rs::default_isolation` `crates/orbivisorctl/src/cli.rs::container_body` | `crates/orbivisorctl/src/cli.rs::vm_create_container_prefers_strong_isolation` `crates/orbivisorctl/src/cli.rs::vm_create_container_builds_it_from_an_image` | 시험 |
| 웹은 선택한 격리 방식으로 켤 수 없는 까닭을 노드별로 보인다 | `web/src/vmBuilder/ContainerCreate.tsx::ContainerCreate` `web/src/vms/container.ts::containerReason` `web/src/i18n/ko.json` `crates/orbivisor-driver/src/container/probe.rs::not_ready` `crates/orbivisor-driver/src/container/isolation.rs::probe` | `web/src/vmBuilder/ContainerCreate.test.tsx` | 시험 |
| 만들기 화면은 같은 Ubuntu의 VM과 일반 격리 컨테이너를 비교한다 | `web/src/vmBuilder/ContainerCreate.tsx::ContainerCreate` `web/src/vmBuilder/i18n/ko.json` `web/src/vmBuilder/i18n/en.json` | `web/src/vmBuilder/ContainerCreate.test.tsx` | 시험 |
| 웹 화면은 사용할 수 있는 격리 방식을 표시한다 | `web/src/vmBuilder/ContainerCreate.tsx::ContainerCreate` `web/src/vms/container.ts::containerReason` | `web/src/vmBuilder/ContainerCreate.test.tsx` | 시험 |
| 복구 보류 중 즉시 시작할 컨테이너에는 관리자 권한이 필요하다 | `crates/orbivisor-api/src/containers.rs::create_container` `crates/orbivisor-api/src/restore_hold.rs::check_start` `crates/orbivisor-api/src/restore_hold.rs::allow_start` | — | 코드 |

## 확인 메모

- **계보**: `docs/superpowers/specs/2026-12-26-plan175-containers-design.md` §§3–7은 일반 격리와 노드에서 만든 루트의 경계를 정한다. `docs/superpowers/specs/2026-12-27-plan176-strong-isolation-design.md` §§4–8은 강한 격리와 `guest-rootfs`를 더하고 권한·배치·이동 조건을 격리별로 나눈다.
  - `6649f324`에서 추가한 비교표를 `docs/guide/containers.md`의 첫 표와 ‘VM과 다른 점’에 대조했다. 안내서의 약 60 MB는 강한 격리에서 더 드는 양이고, 화면의 약 60 MB는 일반 격리에서 Ubuntu만 실행한 예다. 두 수치는 측정 대상이 다르며 생성 요청의 메모리 기본값이나 하한을 정하지 않는다.
- **문서와 코드의 차이**:
  - `D-1330` 설계 176 §4는 루트와 스펙을 같은 커밋에 바꾼다고 한다. `crates/orbivisor-api/src/containers.rs::mark_root`가 볼륨을 먼저 저장한 뒤 `crates/orbivisor-api/src/vms.rs::update_vm`이 VM을 별도로 저장한다. 중간에 끊기면 루트만 `guest-rootfs`가 되어 일반 격리로 쓸 수 없다.
  - `D-1331` 안내서 첫 표와 설계 176 §8은 강한 격리로 켤 수 있는 노드가 있으면 웹과 CLI가 이를 고른다고 요약한다. `crates/orbivisorctl/src/cli.rs::default_isolation`은 전체 노드의 기능을 확인하며 `--nesting`이면 일반, 노드 조회가 403이면 강한 격리를 고른다. `web/src/vmBuilder/ContainerCreate.tsx::ContainerCreate`는 노드 자료가 없거나 일반 격리 권한이 없어도 강한 격리를 먼저 고른다.
- **비교표 검증 범위** — 영어 화면 시험은 표 제목과 메모리·커널 문구를 확인한다. 행 순서와 나머지 다섯 항목, 격리를 바꿔도 비교 대상이 유지되는 조건과 한국어 문구는 코드에서 확인했다. 메모리와 시작 시간을 실측하지 않았다.
- **시험이 없는 시나리오**: 실행 중 `nesting` 변경의 409, 강한 격리의 장치 모델 충돌, 루트 크기 정렬·RBD 거절, 강한 격리만 준비된 노드의 배치, 노드별 까닭 숨김은 코드에서 확인했다. 묶음 수 상한 시험은 3개와 2개를 사용하며 운영 상한 2,000,000개는 상수에서 확인했다. 만들기 시험은 영어의 중첩 가상화 안내와 crun 1.8 문구를 확인한다. BIOS 안내, 준비된 노드가 섞인 경우, 도우미 이미지·업그레이드와 나머지 접두사 분기는 코드로 확인했다. 별도 모의 시험에서 한국어 KVM 안내와 crun 응답 지연 원문을 확인했다.
- **다루지 않는 것**: 노드 개요의 컨테이너 안내는 `host-trust`, 전원은 `vm-power`, 콘솔은 `vm-console`, 루트 가져오기는 `volume-import`, 자원 변경은 `vm-hotplug`, 스냅샷과 되돌리기는 `vm-snapshots`, 복제는 `templates-clones`, 백업·복원은 `backups`·`backup-restore`, 클러스터 사이의 백업 전송은 `backup-copies`, 이동은 `cold-move`·`live-migration`이 다룬다.
- **남은 의문**: `U-154` 설계 176 §§3·10과 계획 176의 작업 12에 KVM 실물 검증이 남았다. 커밋 `bd7b54a7`에 커널 판이 다른 노드 간 이동 확인이 있으나 KVM 사용 여부는 명시하지 않았다. 도우미 이미지와 가속 설정을 검증하는 시험과 KVM 장비에서의 부팅을 구별했다.

- **시험이 없는 시나리오** — NVMe 경로의 추가는 `MASKED` 상수와 OCI 구성 코드를 확인했다. 일반 격리와 중첩 허용을 구분하며 실제 컨테이너에서 확인하지 않았다.
