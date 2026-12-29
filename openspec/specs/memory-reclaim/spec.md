# memory-reclaim

> 기준 main `0ae8cf42` (2026-12-29) · 도메인 placement · 계보 계획 188 · 안내서 `docs/guide/capacity.md#메모리-회수`

## Purpose

운영자는 노드의 메모리가 부족할 때도 VM마다 얼마를 남길지 정한다. 노드는 그 몫을 보호하면서 오래 쓰지 않은 메모리를 먼저 회수하고, 그래도 부족하면 게스트가 여유 있다고 알린 범위에서 벌룬을 조절한다. 운영자는 압축·스왑·벌룬으로 확보한 양과 다시 읽는 속도를 보고 보장 메모리나 배치를 조정한다.

## Requirements

### Requirement: 새 클러스터에서 회수를 켠다

초기화기는 새 클러스터의 첫 설정을 만들 때 `memory_reclaim.enabled`를 참으로 두고 이미 있는 설정은 유지해야 한다(SHALL).

#### Scenario: 새 설정

- **WHEN** 초기화기가 `cluster` 설정을 새로 만들면
- **THEN** 기본 오버커밋 한도와 `memory_reclaim: {enabled: true}`가 함께 들어간다

#### Scenario: 업그레이드한 클러스터

- **WHEN** 기존 설정에 `memory_reclaim`이 없으면
- **THEN** 회수기는 꺼진 것으로 읽고 초기화기도 값을 채우지 않는다

### Requirement: 회수 설정을 바꾸는 권한과 기능

API는 루트 `cluster.admin` 권한과 `memory-reclaim` 기능 검사를 거친 `PATCH /settings`로 회수를 켜고 끄며 끄면 설정 칸을 지워야 한다(SHALL).

#### Scenario: 권한이 없는 사용자

- **WHEN** 설정 읽기만 가능한 사용자가 회수를 켜면
- **THEN** 403 `forbidden`이다

#### Scenario: 위트니스나 롤백 대상 판이 지원하지 않음

- **WHEN** 위트니스가 기능을 알리지 않거나 진행 중인 롤백의 대상 기능 목록에 빠져 있으면
- **THEN** 관리자가 `enabled`에 `true`와 `false` 중 어느 쪽을 보내도 409 `cluster_upgrading`이다

#### Scenario: 켜기와 끄기

- **GIVEN** 모든 노드가 지원하고 롤백 제한이 없다
- **WHEN** 관리자가 `{"memory_reclaim":{"enabled":true}}`를 보내고 이어서 `false`로 바꾸면
- **THEN** 각각 200이고 감사 상세에 `settings memory-reclaim on`과 `settings memory-reclaim off`를 남긴다
- **AND** 끄고 나서 읽은 설정에는 `memory_reclaim`이 없다

#### Scenario: 다른 설정만 변경

- **GIVEN** 회수가 켜져 있다
- **WHEN** 관리자가 `memory_reclaim`을 빼고 `PATCH /settings`로 다른 설정만 바꾸면
- **THEN** 회수 기능 검사를 따로 하지 않고 `memory_reclaim.enabled`는 `true`로 남는다

#### Scenario: 선언형 설정에서 초기화

- **GIVEN** 회수가 켜져 있고 모든 노드가 기능을 지원한다
- **WHEN** 선언형 설정에서 `memory_reclaim: null`로 해당 칸을 지우면
- **THEN** 변경할 필드에 `memory_reclaim`이 들어가고 쓰기 단계에서 `enabled: false`로 같은 설정 변경 핸들러를 부른다
- **AND** 현재 설정과 선언에 모두 이 칸이 없으면 회수 설정은 변경 목록에 들지 않는다

### Requirement: CLI와 설정 화면에서 회수 전환

CLI와 웹은 회수 사용 여부를 `memory_reclaim.enabled` 불리언 하나로 보내고 웹은 노드가 모두 지원할 때만 카드를 보여야 한다(SHALL).

#### Scenario: CLI 값

- **WHEN** `orbivisorctl settings set memory_reclaim=on` 또는 `memory_reclaim=off`를 실행하면
- **THEN** 앞뒤 공백을 뺀 `on`은 참, `off`는 거짓이고 `true`는 CLI에서 거절한다

#### Scenario: 설정 저장

- **WHEN** 지원하는 노드만 있는 `/settings/resources`에서 꺼진 스위치를 켜고 저장하면
- **THEN** `memory_reclaim: {enabled: true}`를 보낸다

#### Scenario: 지원 대기

- **WHEN** 노드가 `overcommit`만 알리면
- **THEN** 메모리 회수 스위치가 없다

#### Scenario: 변경할 수 없는 화면

- **WHEN** 설정이나 노드 목록을 아직 못 읽었거나 노드가 0개면
- **THEN** 카드를 숨긴다
- **AND** 카드를 보여도 쓰기 권한이 없거나 저장 중이면 스위치를 비활성화한다

### Requirement: VM 보장 메모리의 입력 범위

API는 VM 생성·수정 시 `memory_guarantee_mib`에 0부터 `memory_mib`까지의 정수를 허용하고 값이 있으면 회수 설정과 무관하게 `memory-reclaim` 기능을 요구해야 한다(SHALL).

#### Scenario: 상한은 현재 스펙의 크기

- **WHEN** `memory_mib`가 2048이고 `max_memory_mib`가 4096인 VM에 보장 2049를 주면
- **THEN** 400 `invalid_request`이고 `memory_guarantee_mib must be at most memory_mib`다

#### Scenario: 0도 명시한 값

- **GIVEN** `vm.config` 권한은 있지만 기능을 지원하지 않는 노드가 있다
- **WHEN** `PUT /vms/{key}`로 보장 0을 지정하면
- **THEN** 409 `cluster_upgrading`이다
- **AND** 칸 자체를 빼면 보장 메모리 때문에 기능을 요구하지 않는다

### Requirement: CLI에서 보장만 변경

CLI는 `vm create`와 `vm set`에서 `--memory-guarantee`로 MiB를 지정하고 `vm set`에서 보장 지정이나 해제만으로도 스펙을 갱신해야 한다(SHALL).

#### Scenario: 보장만 설정

- **WHEN** `orbivisorctl vm set web --memory-guarantee 1024`를 실행하면
- **THEN** 변경할 스펙에 `memory_guarantee_mib: 1024`를 넣고 0을 줘도 변경으로 판단한다

#### Scenario: 보장만 해제

- **WHEN** 그 VM에 `vm set web --no-memory-guarantee`를 실행하면
- **THEN** 기존 스펙에서 그 칸만 지운다

#### Scenario: 생성과 상충하는 옵션

- **WHEN** `vm create`에 `--memory-guarantee 512`를 주면
- **THEN** 생성 요청의 `spec.memory_guarantee_mib`가 512다
- **AND** `vm set`에서 지정과 해제를 함께 주면 인자 검사에서 막힌다

### Requirement: 웹의 보장 메모리 입력

VM 일반 설정 화면은 컨테이너가 아닌 VM에서 전체 노드가 기능을 알리거나 입력값이 있을 때 보장 메모리 칸을 표시하고 빈칸은 생략하며 숫자로 쓴 범위 안의 값만 보내야 한다(SHALL).

#### Scenario: 빈칸과 0

- **WHEN** 보장 칸을 비우거나 `0`을 넣어 저장하면
- **THEN** 빈칸은 스펙에서 빠지고 0은 숫자 0으로 남아 다시 열어도 `0`이다

#### Scenario: 메모리보다 큰 값

- **WHEN** 메모리가 2048 MiB일 때 2049를 입력하면
- **THEN** `vmForm.errors.memoryGuarantee`로 막는다

#### Scenario: 기능 지원과 회수 설정은 별개

- **WHEN** 컨테이너가 아닌 VM을 편집하고 모든 노드가 기능을 알렸지만 회수는 꺼져 있으면
- **THEN** 입력 칸이 보이고 변경은 실행 중 적용되는 일반 설정으로 분류한다
- **AND** 컨테이너를 편집할 때는 기존 보장값이 있어도 입력 칸이 없다

### Requirement: 실행 상태에 따라 VM의 보장을 정한다

노드는 스펙과 실행 크기 중 큰 값을 기준으로 회수 제외 VM에는 전부를, 나머지 VM에는 명시한 값이나 생략 시 절반을 MiB 단위로 올린 값을 보장해야 한다(SHALL).

#### Scenario: 홀수 크기

- **WHEN** 1001 MiB VM의 보장을 생략하면
- **THEN** 501 MiB이고 직접 0을 지정하면 0 MiB다

#### Scenario: 실행 크기가 더 큼

- **WHEN** 스펙은 1001 MiB이고 현재 실행 중인 메모리는 3000 MiB이면
- **THEN** 기본 보장은 1500 MiB다

#### Scenario: 회수에서 제외하는 종류

- **WHEN** 컨테이너이거나 GPU·Huge Page·기밀·FT·전용 CPU VM이면
- **THEN** 보장을 0으로 지정해도 전체 크기를 보장한다
- **AND** CPU 정책과 Huge Page 여부는 실행 기록이 있으면 그 기록에서 읽는다
- **AND** 사유가 겹치면 컨테이너, GPU, Huge Page, 기밀, FT, 전용 CPU, 전부 보장 순서로 첫 사유를 고른다

#### Scenario: 재시작 전의 Huge Page 설정

- **GIVEN** 2048 MiB VM에 보장 512 MiB를 지정했고 다른 회수 제외 사유는 없다
- **WHEN** 스펙에서 Huge Page를 해제했지만 실행 기록의 `numa.page`에는 여전히 `2M`이 있으면
- **THEN** 실행 중에는 2048 MiB 전부를 보장한다. 새로 부팅해 실행 기록에서 페이지 지정이 사라지면 512 MiB를 보장한다
- **AND** 반대로 실행 기록에 페이지 지정이 없고 스펙에만 `hugepages: 2M`이 있으면 실행 중 보장은 512 MiB다

#### Scenario: 재시작 전의 CPU 정책

- **WHEN** 1001 MiB 중 100 MiB를 명시한 공유 CPU VM의 스펙만 전용으로 바꾸면
- **THEN** 실행 기록을 쓰는 동안은 100 MiB이고 실행 기록 없이 전용 정책으로 계산하면 1001 MiB다

#### Scenario: GPU 제거 대기

- **WHEN** GPU를 스펙에서 뺐어도 실행 기록의 `pending`에 `gpus`가 남아 있으면
- **THEN** `Gpu`로 회수에서 빠진다

#### Scenario: 전부 보장

- **WHEN** 1001 MiB VM의 보장도 1001 MiB이면
- **THEN** `FullGuarantee`로 회수에서 빠진다

#### Scenario: 하드웨어 화면

- **WHEN** 회수를 켠 클러스터에서 VM의 메모리 칸을 열면
- **THEN** 보통 VM에는 보장 크기를, 회수 제외 VM에는 회수하지 않는다는 문구를 보인다
- **AND** 회수를 끄면 두 표시를 모두 숨긴다

### Requirement: 보장 합은 배율을 곱하기 전의 용량과 비교한다

스케줄러는 오버커밋 한도와 회수가 모두 켜진 일반 배치에서 공유 CPU와 할당 메모리를 먼저 검사하고 새 보장이 양수이면 보장 합이 보통 메모리에서 호스트 예약을 뺀 양 이내인지 확인해야 한다(SHALL).

#### Scenario: 경계와 초과

- **GIVEN** 보통 메모리 8192 MiB, 호스트 예약 0, 메모리 배율 150%인 노드에서 8192 MiB VM이 돈다
- **WHEN** 보장 4096 MiB인 4096 MiB VM을 추가하면
- **THEN** 기존 VM의 보장이 기본 4096이면 들어가고 4097이면 `memory_guarantee`로 거절된다
- **AND** 힌트는 `4095 of 8192 MiB guaranteed left`로 보장 여유를 알린다

#### Scenario: 비상 복구와 회수 해제

- **WHEN** 같은 초과 사례에서 `Admission::Failover`를 쓰거나 회수를 끄면
- **THEN** 보장 합으로 막지 않는다

#### Scenario: 한도 없음과 보장 0

- **WHEN** 오버커밋 한도가 없거나 `Admission::Unlimited`이면
- **THEN** 보장 합 검사를 건너뛴다
- **AND** 일반 한도가 있어도 추가 보장이 0이면 기존 합의 초과만으로 막지 않는다

### Requirement: 이동과 FT 자리의 보장 합산

스케줄러는 대상 VM을 제외한 점유 자리별로 보통 메모리에 해당하는 보장을 합산하고 FT 보조 자리에는 체크포인트 사본 크기를 더해야 한다(SHALL).

#### Scenario: 마이그레이션 중

- **WHEN** 별도 배치 덮어쓰기가 없는 2048 MiB 일반 VM이 A에서 B로 이동 중이면
- **THEN** 기본 보장 1024 MiB를 두 노드에 각각 더한다
- **AND** Huge Page로 도는 VM의 게스트 메모리는 이 합에 0으로 들어간다

#### Scenario: FT 보조

- **GIVEN** 별도 배치 덮어쓰기가 없고 보통 메모리 2048 MiB인 FT VM의 주 노드가 A, 보조가 B다
- **WHEN** `spec.power`가 `running`이면
- **THEN** 다른 VM의 자리를 볼 때 A는 2048 MiB, B는 사본까지 4096 MiB로 센다
- **AND** 보조는 상태에 기록한 노드를 먼저 보고 없으면 스펙의 `secondary_node`를 쓴다
- **AND** `spec.power`가 `stopped`이면 `secondary_node`가 있어도 두 자리 모두 0 MiB로 센다

### Requirement: 실행 중 보장 증가도 입장 검사를 받는다

VM API는 한도가 있는 노드에 켜진 채로 놓을 VM의 보장만 늘어도 자기 자리를 빼고 용량을 다시 검사해야 한다(SHALL).

#### Scenario: 보장만 증가

- **GIVEN** 회수가 켜져 있고 CPU와 할당 메모리는 충분하지만 자기 몫을 뺀 보장 여유가 1024 MiB다
- **WHEN** 같은 노드의 2048 MiB VM에서 보장만 1024에서 1025 MiB로 올리면
- **THEN** 409 `memory_guarantee`다
- **AND** CPU·할당 메모리 증가 없이 보장만 낮추면 이 검사를 생략한다

#### Scenario: 재시작과 핫플러그

- **WHEN** 재시작할 때 새로 켤 보장이 실행 중 보장보다 크면
- **THEN** 다음 시작에 필요한 몫으로 다시 검사한다
- **AND** 실행 중 보통 메모리를 늘리는 핫플러그 검사에서는 보장 요구량을 늘린 뒤의 크기 이하로 제한한다

### Requirement: 부팅 때 조절 가능한 벌룬을 기록한다

VM 실행 작업자는 모든 노드가 `memory-reclaim`을 알리고 회수 제외 사유가 없거나 전부 보장뿐이면 회수 설정과 무관하게 `RunningHardware.balloon`을 켜야 한다(SHALL).

#### Scenario: 장치 하나에 두 기능

- **WHEN** 모든 노드가 기능을 알리고 일반 VM이 빈 메모리 돌려주기도 사용하면
- **THEN** 실행 사양과 하드웨어 기록의 `balloon`이 참이다
- **AND** QEMU 장치 하나가 `virtio-balloon-pci,id=balloon0,free-page-reporting=on,deflate-on-oom=on`이고 빈 메모리 돌려주기만 끄면 `free-page-reporting=on`만 빠진다

#### Scenario: 구판 노드 포함

- **WHEN** 기능을 알리지 않은 노드가 하나 있으면
- **THEN** 실행 사양과 하드웨어 기록의 `balloon`이 거짓이다

#### Scenario: 설정 전환과 이동

- **WHEN** 처음 켤 때 회수가 꺼져 있거나 보장만 전체인 일반 VM이면
- **THEN** 기능을 모두 지원할 때 조절 가능한 벌룬을 미리 단다
- **AND** 이동 대상에서 하드웨어를 적용할 때는 원래 기록을 따르고 기록에 칸이 없으면 거짓이다

### Requirement: 스왑을 막는 실행 단위

드라이버는 회수 설정과 무관하게 디스크 비밀이나 vTPM을 가진 QEMU와 swtpm의 systemd 스코프에 `MemorySwapMax=0`을 지정해야 한다(SHALL).

#### Scenario: 키가 있는 층과 vTPM

- **WHEN** 디스크 자체 또는 기반 이미지에만 키가 있거나 vTPM만 있어도
- **THEN** QEMU 스코프 인자에 `--property=MemorySwapMax=0`을 넣는다
- **AND** swtpm 스코프에도 넣고 둘 다 없는 일반 VM에는 넣지 않는다

#### Scenario: 실행 중 디스크 추가

- **WHEN** systemd 스코프를 쓰는 VM에 키가 있는 디스크를 붙이면
- **THEN** 디스크를 열기 전에 `systemctl set-property --runtime`으로 스왑을 막고 실패하면 추가를 중단한다

#### Scenario: 데몬과 복원 도우미

- **WHEN** 배포용 `orbivisord.service`를 쓰고 키가 있는 백업 복원 도우미를 스코프로 띄우면
- **THEN** 데몬의 유닛 파일에 `MemorySwapMax=0`이 있고 라이브 복원은 설정에 키가 있을 때, 파일 복원은 디스크 중 키가 하나라도 있을 때 같은 제한을 건다

### Requirement: 노드가 독립적으로 판단하는 주기

Linux 노드 데몬은 리더 여부와 무관하게 2초 간격으로 메모리를 확인하고 유효한 첫 회차와 그 뒤 15회차마다 보호 설정을 다시 맞춰야 한다(SHALL).

#### Scenario: 정상일 때

- **WHEN** `MemTotal`과 `MemAvailable`을 계속 읽을 수 있고 정상 상태가 유지되면
- **THEN** 첫 회차와 16번째 회차에 보호와 벌룬을 확인하고 그 사이에는 회수 속도 기록을 비운 뒤 일찍 끝낸다

#### Scenario: 압박과 지연

- **WHEN** 회수 또는 부족 상태가 지속되면
- **THEN** 보호 회차 사이에도 회수 대상을 읽고 처리한다
- **AND** 작업이 늦어지면 `Delay` 방식으로 다음 간격을 조정하고 종료 요청 때는 실행 중인 회차를 기다린다

#### Scenario: 읽기 실패

- **WHEN** `MemAvailable`을 읽지 못하면
- **THEN** 회차 번호와 상태를 바꾸지 않는다
- **AND** 판정 후 클러스터의 설정·작업·자기 노드·VM·볼륨을 읽지 못하면 그 회차의 보호와 회수를 건너뛴다

### Requirement: 보장에 묶인 파일 캐시를 가용량에서 뺀다

회수기와 Linux 노드 표본기는 `system.slice` 아래 VM과 데몬에서 `memory.min`으로 보호되는 파일 캐시를 사용 중인 메모리로 세어야 한다(SHALL).

#### Scenario: 보장 안의 캐시만 합산

- **WHEN** `opl-vm-` 유닛 셋의 `memory.min`이 768 MiB, `active_file + inactive_file`이 각각 200 MiB이고 `memory.current`가 700·900·2000 MiB이면
- **THEN** 각각 200·68·0 MiB를 더한다
- **AND** `orbivisord.service`의 사용 300·보호 256·파일 100 MiB에서는 56 MiB를 더하고 다른 서비스나 보호 0인 유닛은 빼서 합은 324 MiB다

#### Scenario: 노드 사용량 보정

- **WHEN** 총 2048 MiB 중 `MemAvailable`이 500 MiB이고 보호된 캐시 합이 324 MiB이면
- **THEN** 회수기의 가용량은 176 MiB다
- **AND** 노드 지표는 보정 전 사용량과 캐시를 각각 MiB로 내림해 합친 1872 MiB이고 전체 크기를 넘지 않는다

#### Scenario: 통계가 없는 유닛

- **WHEN** `memory.min`이나 파일 캐시 통계를 읽지 못하면
- **THEN** 그 유닛의 보정분을 더하지 않고 디렉터리 전체를 못 읽으면 보정분이 0이다

### Requirement: 회수와 부족의 진입·해제 문턱

노드는 보정한 가용량이 전체의 15% 미만이면 회수하고 7% 미만이면 부족으로 전환하며 부족은 10% 이상, 회수는 20% 이상에서 풀어야 한다(SHALL).

#### Scenario: 정상에서 회수로

- **WHEN** 정상에서 가용 비율이 15%, 14%, 19%, 20%로 바뀌면
- **THEN** 차례로 정상, 회수, 회수, 정상이다

#### Scenario: 부족에서 회수로

- **WHEN** 회수 중 7%, 6%, 9%, 10%로 바뀌면
- **THEN** 차례로 회수, 부족, 부족, 회수다
- **AND** 부족에서 곧바로 20%가 되면 정상이다

#### Scenario: 목표량

- **WHEN** 전체 10000 MiB 중 보정 가용량이 900 MiB이면
- **THEN** 20%인 2000 MiB까지 1100 MiB가 필요하다
- **AND** 정상에서는 필요량을 0으로 둔다

### Requirement: 실행 기록과 진행 중 작업으로 회수 대상을 가린다

회수기는 실행 하드웨어 기록이 있는 자기 노드의 VM과 FT 보조를 보호 대상으로 읽되 실제 회수와 벌룬 조절은 이동하거나 메모리를 다루는 작업이 없는 주 VM에 한정해야 한다(SHALL).

#### Scenario: FT 보조를 포함하는 시점

- **WHEN** `status.node`는 A지만 B가 `seeding` 또는 `protected` 상태의 `secondary`이고 하드웨어 기록이 있으면
- **THEN** B도 보호 설정과 필요한 스왑 차단을 확인하되 보조에서 `memory.reclaim`을 쓰거나 벌룬을 조절하지 않는다

#### Scenario: 미완료 작업

- **WHEN** VM 대상에 끝나지 않은 `SnapshotCreate`, `SnapshotRevert`, `VmMigrate`, `VmFleetMigrate`, `VmHotplug` 중 하나가 있으면
- **THEN** 그 VM의 직접 회수와 벌룬 변경을 모두 보류한다
- **AND** 작업이 없어도 `status.migration`이 있거나 `fleet_held()`가 참이면 같다

### Requirement: VM과 부모의 최소 보호량

회수기는 회수를 켰을 때 각 VM 유닛의 보통 메모리 보장에 256 MiB를 더하고 부모 `system.slice`에는 VM용 물리 한도 안의 합과 데몬 몫을 설정해야 한다(SHALL).

#### Scenario: 부모 보호의 상한

- **WHEN** 유닛 4개의 보호량이 각각 500 MiB이고 VM에 줄 수 있는 메모리가 1200 MiB이면
- **THEN** 부모는 1200에 데몬 몫 256을 더한 1456 MiB가 된다
- **AND** 이미 500 MiB인 유닛에는 다시 쓰지 않는다

#### Scenario: VM별 보호량

- **WHEN** 보장 1024 MiB인 일반 VM과 Huge Page VM을 보호하면
- **THEN** 각각 1280 MiB와 256 MiB를 `MemoryMin`으로 요청한다
- **AND** 회수를 끄면 VM마다 0, 부모에는 데몬 몫 256 MiB만 남긴다

#### Scenario: 보호 쓰기 실패

- **WHEN** `memory.min`을 읽을 수 없거나 값이 같으면
- **THEN** 그 유닛에는 쓰지 않는다
- **AND** 다른 값을 `systemctl set-property --runtime`으로 적용하다 실패하면 경고를 남기고 계속한다

### Requirement: 기존 보호 VM의 스왑 차단을 보완한다

회수기는 실행 중인 vTPM이나 암호화 설정·볼륨을 가진 VM을 직접 회수에서 제외하고 회수가 꺼져 있어도 스왑이 열려 있는 VM과 vTPM 유닛을 찾아 차단을 시도해야 한다(SHALL).

#### Scenario: 보호 대상 식별

- **WHEN** VM 디스크가 암호화 볼륨 목록에 들거나 실행 기록의 `tpm`이 참이면
- **THEN** 보호 대상으로 분류한다

#### Scenario: 스왑이 열린 유닛

- **WHEN** 보호 VM과 `opl-tpm-<id>.scope`의 `memory.swap.max`가 `max`이면
- **THEN** 두 유닛이 차단 목록에 들고 0으로 읽힌 유닛은 빠진다

#### Scenario: 보호 회차

- **WHEN** 회수를 끈 채 보호 회차를 맞으면
- **THEN** 스펙의 `encryption`과 스펙·실행 기록 양쪽의 볼륨 이름도 검사하여 대상 유닛에 `MemorySwapMax=0`을 요청한다
- **AND** 스왑 한도를 읽을 수 없는 유닛은 차단 목록에서 빼고 쓰기 실패는 경고로 남긴다

### Requirement: 스왑이 있을 때만 압축과 직접 회수를 시도한다

회수기는 회수가 켜지고 `SwapTotal`이 양수일 때만 zswap을 확인하며 커널 명령줄에 명시한 zswap 설정을 덮어쓰지 않아야 한다(SHALL).

#### Scenario: 커널 지정 우선

- **WHEN** zswap의 `enabled`가 `N`이고 명령줄에 `zswap.enabled=0`이 있으면
- **THEN** `N`을 유지하고 지정이 없는 경우 `Y`를 쓴다

#### Scenario: 압축 방식과 실패

- **WHEN** 꺼진 zswap에 `zswap.` 명령줄 옵션이 없으면
- **THEN** `compressor`에 `zstd`를 먼저 시도하고 실패해도 켜기를 시도한다
- **AND** 켜기 실패는 경고로 남기고 스왑이 있으면 직접 회수는 계속 시도한다

#### Scenario: 스왑이 없는 노드

- **WHEN** `SwapTotal`이 0이거나 읽히지 않으면
- **THEN** zswap과 `memory.reclaim`을 건너뛰고 부족분을 벌룬 판단에 넘긴다

### Requirement: 보호량을 넘는 만큼에 비례해 분배한다

회수기는 `memory.current`에서 VM별 보호량을 뺀 양에 비례해 필요량을 나누고 각 VM의 초과량과 회차 한도를 넘기지 않아야 한다(SHALL).

#### Scenario: 비례 배분

- **WHEN** 두 VM의 초과량이 300·100 MiB이고 필요량이 100 MiB이며 회차 한도가 충분하면
- **THEN** 각각 75·25 MiB를 요청한다

#### Scenario: 한도에 걸린 몫 재배분

- **WHEN** 초과량이 300 MiB씩이고 200 MiB가 필요한데 첫 VM의 한도만 50 MiB이면
- **THEN** 첫 VM에 50 MiB, 둘째에 150 MiB를 배정한다

#### Scenario: 회수 제외

- **WHEN** 보호량 아래이거나 `memory.swap.max`가 0이거나 읽히지 않으면
- **THEN** 그 VM에 `memory.reclaim`을 쓰지 않는다

#### Scenario: 작은 배분량

- **WHEN** 나눈 결과가 1 MiB 미만이면
- **THEN** 그 VM을 이번 쓰기 목록에서 뺀다

### Requirement: 되읽기와 쓰기 실패에 맞춰 회수 속도를 조절한다

회수기는 VM별 익명 메모리 되읽기가 직전 관측보다 8 MiB 넘게 늘면 회차 한도를 절반으로 줄이고 그 외에는 4분의 1씩 늘리되 4~1024 MiB 안에 두어야 한다(SHALL).

#### Scenario: 첫 관측과 되읽기 급증

- **WHEN** 초깃값 64 MiB에서 첫 관측 후 되읽기가 8 MiB보다 1바이트 더 늘면
- **THEN** 첫 관측은 80 MiB, 다음은 40 MiB이며 부족 상태에서도 40 MiB다
- **AND** 다음에 늘지 않으면 일반 회수는 50 MiB, 부족은 1024 MiB다

#### Scenario: 번갈아 쓰기

- **WHEN** 200 MiB를 배정받은 VM에 쓰기가 모두 성공하면
- **THEN** 최대 64 MiB씩 다른 VM과 번갈아 64·64·64·8 MiB를 바이트로 쓴다
- **AND** 쓰기 사이에 2초 기한을 확인해 지난 뒤에는 새 쓰기를 시작하지 않는다

#### Scenario: 일부 쓰기 실패

- **WHEN** 두 번째 쓰기에서 `EAGAIN` 등 오류가 나면
- **THEN** 그 VM의 나머지 쓰기를 중단하고 저장한 회차 한도를 최소 4 MiB까지 절반으로 줄인다
- **AND** 성공한 요청량만 회수량으로 세어 필요량에서 뺀다

### Requirement: 게스트 관측과 벌룬 조회

회수기는 벌룬이 기록된 VM에서 이전에 쓴 관측이나 변경 직후의 관측을 재사용하지 않고 조회와 설정마다 VM별로 2초까지만 기다려야 한다(SHALL).

#### Scenario: 새 관측의 조건

- **WHEN** `mem_total`이 양수이고 캐시의 `collected_at`이 마지막 사용 시각보다 클 때
- **THEN** 벌룬의 현재량을 조회한다
- **AND** 새 통계가 없어도 보호 회차면 조회하지만 추가로 가져오지 않는다

#### Scenario: 실패와 대기

- **WHEN** VM별 조회가 실패하거나 2초를 넘기면
- **THEN** 그 VM을 이번 계산에서 뺀다
- **AND** 조회를 마친 VM의 변경을 병렬로 시도하고 설정 실패나 시간 초과는 경고로 남긴다

#### Scenario: 조절 뒤 관측 제한

- **WHEN** 변경 시도들을 마친 시각이 유닉스 초 100이면
- **THEN** 그 VM은 성공 여부와 관계없이 `collected_at`이 105보다 커야 새 게스트 통계로 쓴다
- **AND** 표본기에 제공하는 양은 변경 전 조회한 실제량이고 0이면 기록을 지운다

### Requirement: 벌룬으로 더 가져올 수 있는 양

회수기는 직접 회수 뒤 남은 필요량을 게스트 여유분의 절반, 남은 벌룬 한도, VM 보호량을 초과한 사용량 중 가장 작은 값에 비례해 나눠야 한다(SHALL).

#### Scenario: 남길 여유

- **WHEN** 4 GiB 게스트의 가용량이 2512 MiB이고 필요한 양과 한도가 충분하면
- **THEN** 전체의 1/8인 512 MiB를 남기는 기준으로 초과분 2000 MiB의 절반인 1000 MiB까지만 더 가져온다
- **AND** 가용량이 512 MiB이면 더 가져오지 않는다

#### Scenario: 벌룬 한도와 초과량

- **WHEN** 이미 1900 MiB를 가져왔고 한도가 2048 MiB이면
- **THEN** 여유가 많아도 목표는 2048 MiB까지다
- **AND** 현재 보호량을 초과한 사용량이 1500 MiB이면 추가로 가져갈 양도 1500 MiB 이하다

#### Scenario: 두 VM이 나눠서 부담

- **WHEN** 같은 4 GiB 게스트 둘의 가용량이 2512·1512 MiB이고 300 MiB가 더 필요하면
- **THEN** 다른 제한이 없을 때 각각 200·100 MiB씩 가져온다

#### Scenario: 장치와 보장으로 정하는 한도

- **WHEN** 부팅 1024 MiB에 핫플러그로 1024 MiB를 더했고 보장이 1024 MiB이면
- **THEN** 현재 크기에서 보장을 뺀 1024 MiB와 부팅 크기에서 256 MiB를 뺀 768 MiB 중 작은 768 MiB가 한도다
- **AND** 게스트에 남길 가용량의 최솟값도 256 MiB이고 암호화 디스크나 vTPM만으로는 벌룬을 제외하지 않는다

### Requirement: 게스트와 노드의 여유에 따라 벌룬을 되돌린다

회수기는 게스트의 여유가 남길 기준의 절반 미만이면 가져온 양 안에서 그 기준만큼 우선 돌려주고 일반 반환과 한도 초과분 반환은 노드의 보정 가용량 중 20% 초과분을 대상 VM들이 나눠 쓰도록 제한해야 한다(SHALL).

#### Scenario: 게스트가 부족함

- **WHEN** 4 GiB 게스트에서 1000 MiB를 가져온 상태로 가용량 200 MiB를 보고하면
- **THEN** 노드 여유가 0이어도 512 MiB를 돌려줘 목표가 488 MiB가 된다

#### Scenario: 새 게스트 통계가 없음

- **GIVEN** 보호 회차에 반환 대상 VM은 한 대이고 한도 안에서 1000 MiB를 가져온 상태다
- **WHEN** 새 게스트 통계 없이 노드가 부족하면
- **THEN** 더 가져오지 않는다
- **AND** 필요량이 0이고 노드 여유가 256 MiB 이상이면 가져온 양의 1/4인 250 MiB와 256 MiB 중 큰 쪽을 돌려줘 744 MiB가 남는다. 여유가 100 MiB면 900 MiB가 남는다

#### Scenario: 회수를 끄거나 보장을 늘림

- **GIVEN** 보호 회차에 반환 대상 VM은 한 대이고 새 게스트 통계가 없다
- **WHEN** 벌룬으로 가져간 양이 1000 MiB인데 한도가 500 MiB로 내려가면
- **THEN** 노드 여유가 500 MiB 이상이면 초과한 500 MiB를 돌려준다
- **AND** 회수를 꺼 한도가 0이어도 노드 여유가 100 MiB뿐이면 900 MiB가 남는다

#### Scenario: 한도 초과분을 돌려줄 여유가 없음

- **GIVEN** 4 GiB 게스트에서 1000 MiB를 가져왔고 새 한도는 500 MiB다
- **WHEN** 보호 회차에 노드의 보정 가용량이 전체의 20%이고 새 게스트 통계가 없으면
- **THEN** 반환에 쓸 노드 여유가 0이므로 한도 초과분 500 MiB를 바로 돌려주지 않고 벌룬 목표 변경을 요청하지 않는다
- **AND** 같은 조건에서 게스트의 새 가용량이 200 MiB로 확인되면 게스트 부족 분기를 먼저 적용해 목표를 488 MiB로 바꾼다

### Requirement: QMP 목표는 부팅 메모리 기준이다

QEMU 드라이버는 벌룬 명령의 목표와 가져온 실제량을 `query-memory-size-summary`의 `base-memory` 기준으로 계산해야 한다(SHALL).

#### Scenario: 조회와 설정

- **WHEN** 기본 1024 MiB에서 256 MiB를 가져오도록 요청하면
- **THEN** `balloon`의 `value`는 768 MiB에 해당하는 바이트이고 `query-balloon`의 `actual`을 기본 크기에서 빼 실제량을 얻는다
- **AND** 조회만 하면 `balloon` 명령은 보내지 않는다

#### Scenario: QEMU가 바쁨

- **WHEN** `snapshot-save`로 사용 중인 VM에 조회하면
- **THEN** 오류로 끝난다

### Requirement: VM 표본은 압축과 디스크 스왑을 나눠 기록한다

Linux 표본기는 VM 스코프에서 읽은 압축 전 크기, 압축분을 뺀 스왑 크기, 벌룬 실제량을 MiB로 기록하고 익명 메모리 되읽기 증가량을 초당 바이트로 환산해야 한다(SHALL).

#### Scenario: 스왑 중 압축 전 크기

- **WHEN** `memory.swap.current`가 1000바이트, `zswap`이 100, `zswapped`가 300, `workingset_refault_anon`이 2이면
- **THEN** 압축 300바이트, 디스크 스왑 700바이트, 되읽기 누계는 페이지 크기의 두 배다

#### Scenario: 연속 표본

- **GIVEN** 해당 VM의 첫 관측에서는 카운터만 저장하고 표본은 만들지 않았다
- **WHEN** 같은 PID의 5초 사이 되읽기가 5000바이트 늘고 압축 3 MiB, 스왑 1 MiB이면
- **THEN** 두 번째 시점의 `memory`에 `compressed_mib: 3`, `swapped_mib: 1`, `balloon_mib: 0`, `refault_bps: 1000`을 싣는다

#### Scenario: 누계가 줄거나 벌룬만 있음

- **GIVEN** 같은 PID의 이전 VM 카운터가 있고 이번 VM 표본을 만들 수 있다
- **WHEN** 이전 메모리 카운터가 없거나 되읽기 누계가 줄거나 경과 시간이 양수가 아니면
- **THEN** 되읽기 속도는 없다
- **AND** 현재 스코프의 `memory.stat`을 못 읽어도 벌룬 관측이 256 MiB이면 `memory`에 `balloon_mib: 256`을 싣는다
- **AND** PID가 바뀐 첫 관측은 벌룬 기록이 있어도 VM 표본을 만들지 않는다

### Requirement: Prometheus에 VM별 네 지표를 낸다

Prometheus 응답기는 VM 표본에서 얻을 수 있는 회수 지표를 `vm_id` 하나로 구분한 `gauge`로 내야 한다(SHALL).

#### Scenario: 크기와 속도

- **WHEN** `GET /metrics`의 원본 표본에서 압축 3 MiB, 디스크 스왑 1 MiB, 벌룬 0 MiB, 되읽기 1000바이트/초이면
- **THEN** `orbivisor_vm_memory_compressed_bytes`는 3145728, `orbivisor_vm_memory_swapped_bytes`는 1048576이다
- **AND** `orbivisor_vm_memory_balloon_bytes`는 0, `orbivisor_vm_memory_refault_bytes_per_second`는 1000이다

#### Scenario: 빠진 측정값

- **WHEN** 표본에 `memory`가 없으면
- **THEN** 해당 VM의 네 줄을 생략한다
- **AND** `memory`는 있지만 `refault_bps`가 없거나 유한하지 않으면 속도만 생략하고 한 줄도 없는 지표는 `HELP`·`TYPE`도 생략한다

### Requirement: 웹의 현재 회수량 표시

웹은 최근 VM 표본의 회수 항목 중 값이 0이 아닌 것만 현재 지표 줄에 표시해야 한다(SHALL).

#### Scenario: 압축과 벌룬만 사용

- **WHEN** 압축 512 MiB, 스왑 0, 벌룬 256 MiB, 되읽기 0인 표본을 받으면
- **THEN** 512 MiB와 256 MiB를 보여 주고 스왑 항목은 숨긴다

#### Scenario: 되읽기 속도 표시

- **WHEN** 최근 60초 조회의 마지막 표본에서 되읽기 속도가 10485760바이트/초이면
- **THEN** MiB로 반올림해 `10 MiB/s`로 표시한다

### Requirement: 되읽기 지표의 기능 검사

경보 API는 `vm_metric`의 `mem_refault`를 쓰는 규칙에 `memory-reclaim` 기능을 요구하고 VM의 유한한 `refault_bps`를 평가값으로 써야 한다(SHALL).

#### Scenario: VM 지표 판독

- **WHEN** `metric: mem_refault`인 조건에 `refault_bps: 5`인 표본을 넣으면
- **THEN** 평가값은 5이고 `memory`가 없는 표본은 측정값 없음으로 본다

#### Scenario: 조건 트리의 잎

- **WHEN** 다른 규칙 기능은 지원하지만 `memory-reclaim`이 빠진 노드가 있고 트리 잎 하나가 `mem_refault`이면
- **THEN** 규칙 등록을 409 `cluster_upgrading`으로 거절한다

### Requirement: 노드 부족과 VM 되읽기의 기본 경보

리더는 기본 규칙 설치 조건이 맞으면 회수 설정과 무관하게 노드 메모리 사용률과 VM 되읽기에 별도 규칙을 설치해야 한다(SHALL).

#### Scenario: 기본 규칙 이름

- **WHEN** 모든 기능이 준비되어 기본 경보를 설치하면
- **THEN** `default-node-memory-low`와 `default-vm-memory-refault`가 대상 목록이 빈 규칙으로 설치된다

#### Scenario: 회수 기능을 지원하지 않는 노드가 있음

- **WHEN** 모든 노드가 `alert-safety`와 `rule-builder`를 알리지만 일부가 `memory-reclaim`을 알리지 않으면
- **THEN** 두 규칙 중 노드용만 설치 대상이다

#### Scenario: 노드의 임계치

- **GIVEN** `default-node-memory-low` 규칙이 활성화되어 있다
- **WHEN** 유지보수 중이 아닌 일반 노드에서 `node_metric`의 `mem_percent`가 93을 초과한 관측이 60초간 이어지면
- **THEN** `critical`이 발생하며 정확히 93이면 조건이 거짓이다
- **AND** 위트니스와 유지보수 중인 노드에서는 이 노드 지표를 평가하지 않는다

#### Scenario: VM의 임계치

- **WHEN** 모든 노드가 회수 기능도 알리고 실행 중인 VM의 `mem_refault`가 10485760바이트/초를 초과한 관측이 300초간 이어지면
- **THEN** `warning`이 발생하며 정확히 10 MiB/초이면 조건이 거짓이다
- **AND** 두 기본 규칙의 반복 간격은 14400초이고 발화 후 거짓 관측이 60초간 이어지면 해제한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 새 클러스터에서 회수를 켠다 | `crates/orbivisor-api/src/overcommit_api.rs::install_new_cluster_overcommit` `crates/orbivisor-types/src/settings.rs::SettingsSpec` `crates/orbivisord/src/reclaim.rs::load` | — | 코드 |
| 회수 설정을 바꾸는 권한과 기능 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/authz.rs::kind_privilege` `crates/orbivisor-types/src/reclaim.rs::MemoryReclaimSettings` `crates/orbivisor-api/src/declarative/plan.rs::compare` `crates/orbivisor-api/src/declarative/diff.rs::overlay` `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter::normalize` `crates/orbivisor-api/src/declarative/kinds/settings.rs::patch_body` `crates/orbivisor-api/src/declarative/kinds/settings.rs::write` | — | 코드 |
| CLI와 설정 화면에서 회수 전환 | `crates/orbivisorctl/src/cli.rs::settings_set_body` `web/src/settings/MemoryReclaimSection.tsx::MemoryReclaimSection` `web/src/storage/san.ts::clusterHas` | `web/src/settings/MemoryReclaimSection.test.tsx` | 시험 |
| VM 보장 메모리의 입력 범위 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-types/src/vm.rs::VmSpec::validate` `crates/orbivisor-api/src/cpu.rs::validation_error` `crates/orbivisor-api/src/error.rs::bad_request` `crates/orbivisor-api/src/cluster.rs::require_feature` | — | 코드 |
| CLI에서 보장만 변경 | `crates/orbivisorctl/src/cli.rs::VmCreate` `crates/orbivisorctl/src/cli.rs::VmSet::changes_hardware` `crates/orbivisorctl/src/cli.rs::VmSet::changes_spec` `crates/orbivisorctl/src/cli.rs::vm_set_spec` `crates/orbivisorctl/src/cli.rs::vm` | `crates/orbivisorctl/src/cli.rs::vm_set_changes_only_the_given_cpu_and_memory_values` | 시험 |
| 웹의 보장 메모리 입력 | `web/src/vms/form/useVmEdit.tsx::useVmEdit` `web/src/vms/form/GeneralSection.tsx::GeneralSection` `web/src/vms/form.ts::maxErrors` `web/src/vms/form.ts::toSpec` `web/src/vms/form.ts::fromVm` `web/src/vms/form/changes.ts::SETTINGS` | `web/src/vms/form.test.ts` | 시험 |
| 실행 상태에 따라 VM의 보장을 정한다 | `crates/orbivisor-types/src/reclaim.rs::memory_mib` `crates/orbivisor-types/src/reclaim.rs::guarantee_mib` `crates/orbivisor-types/src/hotplug.rs::RunningHardware::memory_now` `crates/orbivisor-types/src/reclaim.rs::no_reclaim` `crates/orbivisor-types/src/reclaim.rs::on_hugepages` `web/src/vms/guarantee.ts::guaranteedMib` `web/src/vms/detail/HardwareTab.tsx::HardwareTab` | `crates/orbivisor-types/src/reclaim.rs::the_guarantee_is_half_unless_set` `crates/orbivisor-types/src/reclaim.rs::vms_that_cannot_be_reclaimed_keep_all_their_memory` `web/src/vms/guarantee.test.ts` | 시험 |
| 보장 합은 배율을 곱하기 전의 용량과 비교한다 | `crates/orbivisor-api/src/scheduler.rs::Inventory::room_check_as` `crates/orbivisor-api/src/scheduler.rs::RoomRefusal::code` `crates/orbivisor-api/src/scheduler.rs::overcommit_hint_for` `crates/orbivisor-types/src/overcommit.rs::vm_memory_mib` | `crates/orbivisor-api/src/scheduler.rs::guaranteed_memory_stays_within_the_physical_memory` | 시험 |
| 이동과 FT 자리의 보장 합산 | `crates/orbivisor-api/src/placement.rs::guaranteed` `crates/orbivisor-api/src/placement.rs::Assign::indexed` `crates/orbivisor-api/src/ft_api.rs::enable_ft` `crates/orbivisor-api/src/placement.rs::seat_on` `crates/orbivisor-api/src/placement.rs::load_on` `crates/orbivisor-api/src/placement.rs::Load::of` `crates/orbivisor-api/src/placement.rs::ft_secondary` `crates/orbivisor-api/src/scheduler.rs::vm_small_mib` `crates/orbivisor-api/src/scheduler.rs::RoomNeed::fits` | — | 코드 |
| 실행 중 보장 증가도 입장 검사를 받는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/vms.rs::check_hotplug_memory` `crates/orbivisor-api/src/scheduler.rs::RoomNeed::of` `crates/orbivisor-api/src/scheduler.rs::RoomNeed::running` `crates/orbivisor-api/src/scheduler.rs::RoomNeed::fits_start` | — | 코드 |
| 부팅 때 조절 가능한 벌룬을 기록한다 | `crates/orbivisor-reconciler/src/worker.rs::Worker::hardware_at_start` `crates/orbivisor-types/src/node.rs::all_have` `crates/orbivisor-types/src/vm.rs::RunningHardware` `crates/orbivisor-reconciler/src/resolve.rs::apply_hardware` `crates/orbivisor-qemu/src/cmdline.rs::build` | `crates/orbivisor-reconciler/tests/hotplug.rs::the_balloon_needs_every_node` `crates/orbivisor-qemu/src/cmdline.rs::free_page_reporting_adds_one_balloon_after_the_other_devices` | 시험 |
| 스왑을 막는 실행 단위 | `crates/orbivisor-driver/src/qemu.rs::vm_scope_args` `crates/orbivisor-driver/src/qemu.rs::keeps_secrets` `crates/orbivisor-driver/src/qemu.rs::add_disk` `crates/orbivisor-driver/src/qemu.rs::set_unit_property` `crates/orbivisor-driver/src/tpm.rs::scope_args` `crates/orbivisor-driver/src/backup_serve.rs::start_backup_serve` `crates/orbivisor-driver/src/file_restore.rs::launch_qemu` `crates/orbivisor-driver/src/file_restore.rs::helper_scope_args` `packaging/deb/orbivisord.service` | `crates/orbivisor-driver/src/qemu.rs::vms_with_secrets_are_never_swapped_out` `crates/orbivisor-driver/src/tpm.rs::swtpm_runs_detached_and_terminates_with_its_qemu` | 시험 |
| 노드가 독립적으로 판단하는 주기 | `crates/orbivisord/src/member.rs::Member::start_inner` `crates/orbivisord/src/reclaim.rs::Reclaimer::spawn` `crates/orbivisord/src/reclaim.rs::State::round` `crates/orbivisord/src/reclaim.rs::Reclaimer::shutdown` | — | 코드 |
| 보장에 묶인 파일 캐시를 가용량에서 뺀다 | `crates/orbivisord/src/reclaim.rs::locked_cache` `crates/orbivisord/src/reclaim.rs::State::round` `crates/orbivisord/src/metrics/host.rs::LinuxProbe::memory` `crates/orbivisord/src/metrics/host.rs::parse_meminfo` | `crates/orbivisord/src/reclaim.rs::cache_inside_a_guarantee_is_not_available` | 시험 |
| 회수와 부족의 진입·해제 문턱 | `crates/orbivisord/src/reclaim.rs::level` `crates/orbivisord/src/reclaim.rs::State::round` | `crates/orbivisord/src/reclaim.rs::levels_have_separate_ways_in_and_out` | 시험 |
| 실행 기록과 진행 중 작업으로 회수 대상을 가린다 | `crates/orbivisord/src/reclaim.rs::load` `crates/orbivisord/src/reclaim.rs::holds_memory` `crates/orbivisor-types/src/ft.rs::VmStatus::ft_pairs_on` | — | 코드 |
| VM과 부모의 최소 보호량 | `crates/orbivisord/src/reclaim.rs::load` `crates/orbivisord/src/reclaim.rs::protections` `crates/orbivisord/src/reclaim.rs::State::round` `crates/orbivisor-driver/src/qemu.rs::set_unit_property` `crates/orbivisor-types/src/overcommit.rs::vm_memory_mib` | `crates/orbivisord/src/reclaim.rs::writes_go_to_the_scopes_above_their_floor` | 시험 |
| 기존 보호 VM의 스왑 차단을 보완한다 | `crates/orbivisord/src/reclaim.rs::keeps_secrets` `crates/orbivisord/src/reclaim.rs::swap_open` `crates/orbivisord/src/reclaim.rs::load` `crates/orbivisord/src/reclaim.rs::State::round` | `crates/orbivisord/src/reclaim.rs::vms_with_a_tpm_or_an_encrypted_volume_keep_secrets` `crates/orbivisord/src/reclaim.rs::writes_go_to_the_scopes_above_their_floor` | 시험 |
| 스왑이 있을 때만 압축과 직접 회수를 시도한다 | `crates/orbivisord/src/reclaim.rs::Host::enable_zswap` `crates/orbivisord/src/reclaim.rs::State::round` | `crates/orbivisord/src/reclaim.rs::zswap_is_turned_on_unless_the_operator_decided` | 시험 |
| 보호량을 넘는 만큼에 비례해 분배한다 | `crates/orbivisord/src/reclaim.rs::share` `crates/orbivisord/src/reclaim.rs::reclaim` | `crates/orbivisord/src/reclaim.rs::the_need_is_shared_by_what_is_above_the_guarantee` `crates/orbivisord/src/reclaim.rs::writes_go_to_the_scopes_above_their_floor` | 시험 |
| 되읽기와 쓰기 실패에 맞춰 회수 속도를 조절한다 | `crates/orbivisord/src/reclaim.rs::Pace::seen` `crates/orbivisord/src/reclaim.rs::Pace::step` `crates/orbivisord/src/reclaim.rs::reclaim` | `crates/orbivisord/src/reclaim.rs::a_vm_that_reads_its_memory_back_is_reclaimed_more_slowly` `crates/orbivisord/src/reclaim.rs::writes_go_to_the_scopes_above_their_floor` | 시험 |
| 게스트 관측과 벌룬 조회 | `crates/orbivisord/src/reclaim.rs::State::balloon` `crates/orbivisord/src/guest.rs::GuestInfoStore::cached` `crates/orbivisord/src/reclaim.rs::Balloons::of` | — | 코드 |
| 벌룬으로 더 가져올 수 있는 양 | `crates/orbivisord/src/reclaim.rs::load` `crates/orbivisord/src/reclaim.rs::State::round` `crates/orbivisord/src/reclaim.rs::Guest::keep` `crates/orbivisord/src/reclaim.rs::balloons` | `crates/orbivisord/src/reclaim.rs::balloons_follow_what_the_guest_can_spare` | 시험 |
| 게스트와 노드의 여유에 따라 벌룬을 되돌린다 | `crates/orbivisord/src/reclaim.rs::State::balloon` `crates/orbivisord/src/reclaim.rs::share` `crates/orbivisord/src/reclaim.rs::Guest::keep` `crates/orbivisord/src/reclaim.rs::balloons` `crates/orbivisord/src/reclaim.rs::State::round` `crates/orbivisord/src/reclaim.rs::load` | `crates/orbivisord/src/reclaim.rs::balloons_follow_what_the_guest_can_spare` | 시험 |
| QMP 목표는 부팅 메모리 기준이다 | `crates/orbivisor-driver/src/qemu.rs::balloon` | `crates/orbivisor-driver/src/qemu.rs::balloon_targets_are_below_the_boot_memory` | 시험 |
| VM 표본은 압축과 디스크 스왑을 나눠 기록한다 | `crates/orbivisord/src/metrics/host.rs::LinuxProbe::vm_memory` `crates/orbivisord/src/metrics/sampler.rs::vm_sample` `crates/orbivisord/src/metrics/sampler.rs::Sampler::sample_vms` `crates/orbivisor-types/src/metrics.rs::VmReclaimSample` | `crates/orbivisord/src/metrics/host.rs::linux_probe_reads_a_proc_and_sys_tree` `crates/orbivisord/src/metrics/sampler.rs::vm_rates_start_on_the_second_tick` `crates/orbivisord/src/metrics/sampler.rs::vm_baseline_is_taken_again_when_the_pid_changes_or_a_counter_drops` | 시험 |
| Prometheus에 VM별 네 지표를 낸다 | `crates/orbivisor-api/src/prometheus.rs::render` `crates/orbivisor-api/src/prometheus.rs::mib` `crates/orbivisor-api/src/prometheus.rs::Family::add` `crates/orbivisor-api/src/prometheus.rs::Family::write` | — | 코드 |
| 웹의 현재 회수량 표시 | `web/src/charts/Pressure.tsx::VmPressure` `web/src/charts/Pressure.tsx::PressureLine` | `web/src/charts/Pressure.test.tsx` | 시험 |
| 되읽기 지표의 기능 검사 | `crates/orbivisor-types/src/alert.rs::AlertCondition::is_memory_reclaim` `crates/orbivisor-types/src/alert.rs::VmAlertMetric::read` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-api/src/alerts/engine.rs::Engine::observe` | `crates/orbivisor-types/src/alert.rs::memory_refaults_need_the_reclaim_feature` `crates/orbivisor-types/src/alert.rs::reads_metrics_from_samples` | 시험 |
| 노드 부족과 VM 되읽기의 기본 경보 | `crates/orbivisor-api/src/alerts/engine.rs::Engine::install_defaults` `crates/orbivisor-api/src/alerts/engine.rs::Engine::node_rules` `crates/orbivisor-api/src/alerts/engine.rs::Engine::observe` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-types/src/alert.rs::advance` `crates/orbivisor-types/src/alert.rs::NodeAlertMetric::read` | `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety` `crates/orbivisor-types/src/alert.rs::default_safety_rules_are_named_after_their_conditions` | 시험 |

## 확인 메모

- **계보**: `docs/superpowers/specs/2026-12-29-plan188-memory-reclaim-design.md` §3~§8. 계획 188이 보장·회수·벌룬·스왑 보호·지표를 추가했다. `b62ce3f4`가 회수기와 노드 지표에서 보호된 캐시를 보정했고 `0ae8cf42`가 FT 보조를 보호 대상에 넣고 CLI에서 보장만 바꿀 수 있게 했다.
- **문서와 코드의 차이**
  - `D-1442` `docs/guide/capacity.md` 메모리 회수에서는 HA 비상 복구만 보장 합을 보지 않는다. 오버커밋 한도가 없거나 회수가 꺼져 있거나 새 보장 요구량이 0일 때도 보장 합을 검사하지 않는다.
  - `D-1443` `docs/guide/capacity.md` 메모리 회수에서는 보장 변경은 실행 중 바로 적용된다. 다음 회수 판단은 바뀐 스펙을 쓰지만 `MemoryMin` 갱신은 15회차마다 하며 벌룬의 한도 초과분은 노드 여유에 따라 나누어 돌려준다.
  - `D-1444` 계획 188 설계 §3에서는 20% 위에서 회수를, 10% 위에서 부족을 벗어난다. 정확히 20%와 10%에 도달해도 해당 상태를 벗어난다.
  - `D-1445` 계획 188 설계 §5에서는 벌룬 목표는 지금 꽂힌 메모리에서 뺀다. 목표는 QMP의 `base-memory`에서 뺀다. 핫플러그한 메모리는 보장과 벌룬 한도의 계산에만 반영한다.
  - `D-1446` 계획 188 설계 §4·§6·§7에서는 회수 제외 사유, 보호 VM이 벌룬만 쓰는 이유, 노드별 회수 상태와 압축·스왑·벌룬을 보여 준다. VM 하드웨어에는 보장 크기나 회수 제외 문구, 현재 지표에 양수인 회수값이 보인다. 노드 표본에 회수 단계나 VM처럼 분리한 회수량은 없다.
  - `D-1447` 계획 188 설계 §7에서는 `cluster settings memory-reclaim on` 명령과 `node_memory_low`·`vm_memory_reclaim_cost` 경보를 둔다. `settings set memory_reclaim=on`을 쓰며 두 경보는 기존 `node_metric`·`vm_metric`의 `mem_percent`·`mem_refault`다.
- **시험이 없는 시나리오**: `CLI 값` · `변경할 수 없는 화면` · `생성과 상충하는 옵션` · `기능 지원과 회수 설정은 별개` · `회수에서 제외하는 종류` · `재시작 전의 Huge Page 설정` · `하드웨어 화면` · `한도 없음과 보장 0` · `설정 전환과 이동` · `실행 중 디스크 추가` · `데몬과 복원 도우미` · `노드 사용량 보정` · `통계가 없는 유닛` · `목표량` · `VM별 보호량` · `보호 쓰기 실패` · `보호 회차` · `압축 방식과 실패` · `스왑이 없는 노드` · `작은 배분량` · `번갈아 쓰기` · `일부 쓰기 실패` · `장치와 보장으로 정하는 한도` · `한도 초과분을 돌려줄 여유가 없음` · `누계가 줄거나 벌룬만 있음` · `되읽기 속도 표시` · `조건 트리의 잎` · `회수 기능을 지원하지 않는 노드가 있음` · `노드의 임계치` · `VM의 임계치`. 시험이 있는 시나리오에서도 CLI의 실제 HTTP 왕복, 보호 대상 분류 뒤의 실제 systemd 적용, 게스트가 메모리를 돌려주는 과정과 기본 규칙별 발화·해제 시각은 단위 시험의 단언 범위 밖이다.
- **다루지 않는 것**: 설정 공통 권한·리비전은 `cluster-settings`, 선언형 비교와 적용은 `declarative-compare`·`declarative-apply`, 배율과 위험 확인은 `overcommit`, 호스트 예약량은 `host-reserve`, FT 짝 선택과 복구는 `vm-ft`, 핫플러그는 `vm-hotplug`, 빈 메모리 돌려주기는 `qemu-isolation`, 스왑 암호화 점검은 `security-baseline`, 지표 보관과 노출은 `metrics-history`·`prometheus`, 기본 규칙 설치와 공통 경보 전이는 `alert-defaults`·`alerts`가 다룬다.
- **선언형 비교의 경계** — `declarative-compare`의 `Q-1682`와 같은 경로에서 앞서 켠 `memory_reclaim` 객체를 적용 묶음에서 통째로 빼면 `forget_dropped`가 `enabled`만 지운다. 남은 빈 객체는 필수 칸이 없어 계획 단계에서 400 `manifest_invalid`가 된다.
  명시한 `enabled: false`는 비교 단계에서 객체로 남지만 설정 API가 저장할 때는 칸을 없앤다. 따라서 다음 비교에서도 추가로 잡힐 수 있다(`Q-1689`의 저장 형식 차이와 유사). 두 경로 모두 `crates/orbivisor-api/src/declarative/plan.rs::compare`와 `crates/orbivisor-api/src/declarative/diff.rs::forget_dropped`에서 코드로 대조했다.
- **남은 의문**
  - `Q-1999` 결함 의심 · 회수가 끝난 뒤 VM 되읽기 경보. 압축·스왑·벌룬이 모두 0 MiB이고 되읽기도 0이면 표본에서 `memory`를 통째로 뺀다. `mem_refault`는 값 없음이 되어 대기·발화 상태를 유지한다. 실제로 측정한 0이 거짓 관측으로 전달되지 않는다. 다음 초과 때 대기 시간이 이어지거나 발화한 경보가 해제되지 않고 반복될 수 있다. `crates/orbivisord/src/metrics/sampler.rs::Sampler::sample_vms` `crates/orbivisor-types/src/alert.rs::VmAlertMetric::read` `crates/orbivisor-types/src/alert.rs::advance`. 코드로만 확인, 재현하지 않음.
  - `Q-2000` Rust 모의 재현 · FT 보조 선정 때 체크포인트 사본의 보장. `pick_ft_secondary`는 `migration_fits`에서 VM 한 벌의 보장을 검사하고 두 벌의 크기는 배율을 적용한 메모리 여유와 비교한다. 이후 점유 합에는 사본 보장까지 든다. VM용 8192 MiB에 배율 150%, 다른 점유가 없을 때 5120 MiB VM 한 벌은 보장 안에 들고 두 벌 10240 MiB도 배율 한도 안이지만 보장 합은 물리를 넘는다. `crates/orbivisor-api/src/scheduler.rs::pick_ft_secondary` `crates/orbivisor-api/src/scheduler.rs::RoomNeed::fits` `crates/orbivisor-api/src/placement.rs::Load::of`. [격리 시험](../../reviews/0ae8cf42/reproduction.md)에서 150%일 때 선정을 허용하고 `placement::guaranteed`가 10240 MiB를 반환했다. 100%일 때 거부했다. 실기 장애 여부는 미확인이다.
  - `U-169` KVM 게스트에서 메모리 회수가 성능에 미치는 영향. 실험실은 TCG다. 계획 188 설계 §8에서 KVM 성능을 미측정으로 남긴다. 이 스펙의 수치는 설정값과 판단 기준이다.
