# vm-ft

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 compute · 계보 계획 177, 181, 194 · 안내서 `docs/guide/ft.md#무중단-이중화ft`

## Purpose

무중단 이중화(FT)는 서로 다른 두 노드에 같은 VM을 띄우고 디스크와 메모리, 네트워크 출력을 맞춘다. 운영자는 한쪽을 잃었을 때 남은 쪽에서 실행을 이어 가도록 설정하고, 보호 상태를 확인하거나 시험으로 보조에 넘겨 볼 수 있다. 두 쪽이 모두 꺼졌을 때는 어느 디스크로 다시 시작할지 정할 수 있다.

## Requirements

### Requirement: 모든 노드가 이중화 기능을 알아야 한다

API는 노드 하나라도 `vm-ft`를 알리지 않으면 이중화 설정이 든 VM, 이중화 Task와 이중화 경보 규칙을 새로 쓰는 요청을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 VM 만들기

- **GIVEN** `vm-ft`가 `status.features`에 없는 노드가 하나 있다
- **WHEN** `spec.ft`가 `{}`인 VM을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 기존 VM과 경보 규칙

- **WHEN** 같은 클러스터에서 이중화를 켜거나 `ft_unprotected` 조건을 넣어 경보 규칙을 만든다
- **THEN** 각각 409 `cluster_upgrading`이다

### Requirement: 동작과 보조 위치에 따라 권한을 확인한다

API는 시험으로 넘기기에는 VM의 `vm.power`를, 나머지 이중화 변경에는 `vm.config`를 요구하고 설정을 켜거나 바꾸면 보조 디스크를 둘 풀마다 VM 디스크 할당 권한을, 보조 노드를 새로 지정하면 VM의 `vm.migrate`도 요구해야 한다(SHALL).

#### Scenario: 같은 설정을 다시 보낸다

- **WHEN** 이미 설정한 값과 같은 이중화 설정을 다시 보낸다
- **THEN** `vm.config`는 필요하며 풀과 보조 위치에 대한 추가 권한 검사는 건너뛴다

#### Scenario: 보조 풀과 노드 선택

- **GIVEN** `web`의 디스크가 공용이 아닌 풀 `local`에 있다
- **WHEN** `vm.config`만 가진 사용자가 `PUT /vms/{key}/ft`에 `{}`를 보낸다
- **THEN** `local`의 `storage.allocate`가 없어 403이다(공용 풀을 쓰는 공간 구성원 예외는 [객체별 권한 확인](../effective-permissions/spec.md)을 따른다)
- **AND** 할당 권한을 더하면 자동 선택은 200이지만 `vm.migrate` 없이 `secondary_node`를 새로 지정하면 403이다

#### Scenario: 전원 권한과 설정 권한

- **WHEN** `vm.power`만으로 일시 해제·재개·끄기 또는 보호 시작 Task 취소를 요청한다
- **THEN** 403이다
- **AND** `vm.config`로 보호 시작 Task의 취소 권한 검사를 통과해도 `vm.power`가 없으면 시험으로 넘기기는 403이다

### Requirement: 설정 저장과 보호 시작을 구별한다

API는 `PUT /vms/{key}/ft`로 받은 설정을 `spec.ft`에 저장해 200과 VM을 돌려주고, 꺼진 상태가 아닌 VM에서 처음 켰으면 재시작 안내를 `orbivisor-warning`에 실어야 한다(SHALL).

#### Scenario: 이중화 조작을 감사 기록에서 찾는다

- **WHEN** `web`의 이중화를 켜고 잠시 풀기·재개·시험 전환·수동 인계·끄기를 각각 허용되는 상태에서 요청한다
- **THEN** 감사 설명에 `vm ft web`과 해당 동작인 `on`·`pause`·`resume`·`test failover`·`take-over`·`off`를 적는다

#### Scenario: 켜져 있는 VM에 처음 설정한다

- **WHEN** 실행 중인 `web`에 `{}`로 이중화를 켠다
- **THEN** `spec.ft`는 `{}`이고 응답 헤더에 VM을 다시 시작할 때까지 보호되지 않는다고 알린다
- **AND** 감사 기록의 설명은 `vm ft web on`이다

#### Scenario: 보조 위치를 고친다

- **GIVEN** 이미 이중화를 켠 VM에 새 보조 노드와 풀을 지정할 권한이 있다
- **WHEN** 다른 노드의 id와 풀의 id를 `secondary_node`, `pool`로 보낸다
- **THEN** 200이고 두 id가 새 설정에 들어가며 처음 켤 때의 재시작 안내를 붙이지 않는다
- **AND** 현재 짝은 그대로이고 다음 보조를 고를 때 새 설정을 쓴다

### Requirement: 이중화와 함께 쓸 수 없는 항목을 모아 알린다

API는 보조 위치와 겹치는 작업을 검사한 뒤 이중화와 맞지 않는 VM 설정·디스크·스냅샷을 찾으면 그 이름을 `details.conflicts`에 담아 409 `ft_conflict`로 거절해야 한다(SHALL).

#### Scenario: 실행 중인 하드웨어의 공유 폴더

- **WHEN** 현재 스펙에서 공유 폴더를 떼었지만 실행 중인 VM에는 아직 붙어 있다
- **THEN** 이중화 시작을 막는 충돌 목록에 `shares`를 중복 없이 넣는다

#### Scenario: VM과 디스크에 각각 걸리는 것이 있다

- **GIVEN** TPM이 있고 암호화한 볼륨에 스냅샷이 있다
- **WHEN** 이중화를 켠다
- **THEN** 409 `ft_conflict`이고 `details.conflicts`는 `["tpm","encryption","snapshots"]`다
- **AND** VM 스냅샷도 `snapshots`로 센다

#### Scenario: 크기와 장치 한도

- **WHEN** VM 설정을 이중화와 대조한다
- **THEN** 현재 vCPU 수와 `max_vcpus` 중 큰 값이 4를 넘으면 `vcpus`, 디스크 0개는 `no_disks`, 5개 이상은 `disks`, NIC 5개 이상은 `nics`다
- **AND** NIC의 큐가 2개 이상이면 `nic_queues`, IPv6 주소가 있으면 `ipv6`다
- **AND** `shared_disks`, `cdroms`, `gpus`, `container`, `tpm`, `encryption`, `hardened`, `confidential`, `template`, `snapshot_schedule`, `replication`도 함께 쓸 수 없다

#### Scenario: 위치나 진행 중인 작업이 먼저 걸린다

- **WHEN** 관리자가 주 노드를 보조로 지정하거나 존재하지 않는 노드 또는 풀의 id를 보낸다
- **THEN** 400 `invalid_request`다
- **AND** VM의 백업 또는 이중화 끄기 Task가 끝나지 않았으면 위치 검사 전에 409 `vm_busy`다

### Requirement: 짝이 쓰는 VM과 디스크를 다른 작업에서 보호한다

API는 이중화 설정·보조·합칠 쓰기가 남은 동안 VM이나 관련 볼륨을 바꾸는 금지 작업을 막고 보조 사본을 다른 VM에 내주지 않아야 한다(SHALL).

#### Scenario: 설정을 생략한 일반 고치기

- **WHEN** 이중화한 VM에 일반 고치기로 `ft`를 생략하고 레이블 `team=x`를 보낸다
- **THEN** 레이블을 바꾸고 기존 `spec.ft`는 보존한다
- **AND** 전원·HA·폴더 변경은 이중화 검사에서 허용하지만 메모리 변경이나 디스크 추가는 409 `ft_active`다

#### Scenario: 잠시 풀어도 남는 제약

- **WHEN** 이중화 중이거나 `paused`인 VM 또는 그 디스크에 마이그레이션·핫플러그·스냅샷·복제·내보내기·암호 변경·디스크 옮기기나 크기 변경 Task를 만들려고 한다
- **THEN** 이중화 검사는 409 `ft_active`로 막는다
- **AND** 전원 동작과 백업은 이 검사에서 허용한다

#### Scenario: 노드의 SAN 작업을 판정한다

- **WHEN** `san-prepare` 또는 `san-volume-group-create`의 이중화 제약을 판정한다
- **THEN** 둘 다 `Allowed`에 속해 이중화 규칙은 보호를 먼저 풀도록 요구하지 않는다

#### Scenario: 보조 사본을 가리키는 요청

- **WHEN** `replicas`에 든 `a-ft`를 다른 VM에 붙이거나 지우려 한다
- **THEN** 409 `volume_in_use`이고 크기 변경은 409 `ft_active`다
- **AND** 아직 기록에 없는 사본도 `orbivisor.io/ft-vm` 레이블이 있으면 다른 VM에 붙이거나 복사하지 못하며 일반 레이블 고치기로 표시를 떼지 못한다

### Requirement: 노드의 가속 방식과 전용 QEMU를 확인한다

노드는 KVM 또는 명시적으로 허용한 TCG에서 전용 QEMU가 11.1 이상이고 `colo-compare`, `filter-rewriter`, `replication`을 제공할 때만 `status.ft.ready`를 `true`로 알려야 한다(SHALL).

#### Scenario: 대기 노드에서 펌웨어 상태를 다시 불러온다

- **WHEN** `orbivisor-qemu-ft` 11.1.2-4에서 장치 상태를 불러온다
- **THEN** pflash 저장 장치가 없으면 반환하고 있으면 섹터마다 기존 값을 읽어 다르거나 읽지 못한 섹터만 다시 쓴다

#### Scenario: 시험용 노드와 준비되지 않은 노드

- **WHEN** 필요한 기능을 갖춘 QEMU `11.1.2 (x)`를 TCG 노드에서 `[ft] allow_emulated = true`로 검사한다
- **THEN** `ready`와 `emulated`가 모두 `true`이고 `qemu`에는 빌드 표시까지 들어간다
- **AND** 허용하지 않은 TCG, HVF, 꾸러미가 없는 노드, 11.0.3이나 디스크 복제 기능이 빠진 QEMU는 `ready=false`와 `reason`을 알린다

#### Scenario: FT용 QEMU만 교체했다

- **GIVEN** 두 Linux 노드가 `11.1.2 (orbivisor-2)`를 알리던 중 두 곳에 `11.1.2-3`을 설치했다
- **WHEN** 한 노드에서만 `orbivisord`를 다시 시작했다
- **THEN** 다시 시작한 노드는 `status.ft.qemu`에 `11.1.2 (orbivisor-3)`을 알리고 다른 노드는 기존 값을 유지해 새 짝을 맺을 수 없다
- **AND** 다른 노드도 데몬을 다시 시작해 같은 빌드를 알리면 빌드 차이로는 짝을 거절하지 않는다

### Requirement: 보조를 돌릴 자리와 한도를 함께 센다

스케줄러는 주·보조를 합해 노드마다 이중화 VM 4개까지, 보조는 VM 메모리의 두 배로 자리를 계산하고 공간 한도 계산기는 `spec.ft`가 있으면 보조 몫도 더해야 한다(SHALL).

#### Scenario: 실제 보조가 설정과 다르다

- **GIVEN** 1,024 MiB의 hugepages VM이 `n2`를 보조로 지정했고 현재 기록의 보조는 `n3`다
- **WHEN** 실행 중인 VM이 차지하는 노드별 자원을 계산한다
- **THEN** `n3`에 보조의 총 2,048 MiB를 잡으며 그중 1,024 MiB는 일반 메모리다
- **AND** `spec.power`가 `stopped`면 주와 보조 모두 현재 노드 할당량에 넣지 않는다

#### Scenario: 공간의 할당량

- **WHEN** 메모리 1,024 MiB인 일반 VM에 이중화를 설정하고 공간 사용량을 계산한다
- **THEN** VM 수는 1, 메모리는 3,072 MiB이고 vCPU·전용 vCPU·디스크 바이트는 각각 원래 몫의 2배다

#### Scenario: 주와 보조가 섞인 노드

- **WHEN** 다른 이중화 VM 4개의 주 또는 보조 자리를 이미 잡은 노드를 새 짝에 넣으려 한다
- **THEN** 주 노드든 보조 후보든 한도에 걸린다
- **AND** 자리 수가 남아도 1,024 MiB VM의 보조 자리에 2,048 MiB를 낼 수 없으면 후보에서 빠진다

### Requirement: 보조 노드는 지정한 곳 또는 조건에 맞는 후보 중에서 고른다

스케줄러는 준비 상태와 QEMU 빌드, 디스크 풀, 마이그레이션 수용 조건과 필수 배치 규칙을 만족하는 다른 노드 중에서 지정한 노드를 우선하고, 지정이 없을 때만 자동으로 골라야 한다(SHALL).

#### Scenario: 지난 짝과 장애 구역

- **GIVEN** 주는 `east`, 후보는 `east`의 `near`와 `west`의 `far`이고 둘 다 자리가 있다
- **WHEN** 보조를 자동으로 고른다
- **THEN** 지난 짝이 없으면 여유 메모리가 더 적어도 `far`를 고르고, 지난 짝이 `near`이면 `near`를 고른다
- **AND** 지난 짝 여부와 주와 같은 `zone` 레이블인지가 같으면 여유 메모리가 큰 순, 노드 이름순이다

#### Scenario: 지정한 노드의 빌드가 다르다

- **WHEN** 주의 QEMU는 `11.1.2 (orbivisor-2)`, 지정한 보조는 `11.1.2 (orbivisor-1)`이다
- **THEN** 그 노드를 쓸 수 없는 까닭을 돌려주며 다른 후보로 바꾸지 않는다

### Requirement: 주 노드가 보호 시작을 예약한다

주 노드는 이중화를 설정한 VM을 5초마다 살피고, 실행이 안정된 `unprotected` 또는 `solo` 상태에서 합칠 쓰기와 끝나지 않은 대상 Task가 없고 보조를 고를 수 있을 때 `vm-ft-protect` Task를 자기 노드에 만들어야 한다(SHALL).

#### Scenario: 처음 켜진 VM

- **WHEN** 주 노드가 맡은 VM에 아직 `status.ft`가 없고 이 노드에 실행 중인 손님이 등록돼 있다
- **THEN** 먼저 `epoch=0`, `state.kind=unprotected`, `state.reason.code=waiting`인 기록을 쓰고 이번 점검을 마친다. 등록된 손님이 없으면 첫 기록을 쓰지 않는다
- **AND** `spec.power`와 `status.phase`가 모두 `running`이고 손님이 그 회차에 혼자 도는 것을 확인한 뒤 보호를 시작하며, 뒤이은 점검에서 같은 Task를 겹쳐 만들지 않는다

#### Scenario: 보조를 둘 곳이 없다

- **WHEN** 두 후보 모두 `ready=false`이다
- **THEN** Task를 만들지 않고 실패 까닭을 기록하며 같은 까닭이 이어지면 기록을 다시 쓰지 않는다
- **AND** 노드별 상세 사유는 주 노드 로그에 남긴다

### Requirement: 잃은 짝과 연속 실패에 따라 다시 시작할 때를 정한다

주 노드는 이전 짝의 복귀를 기다리고, VM을 켠 뒤 끝난 보호 시작 Task 중 마지막 성공 이후의 연속 실패 횟수에 따라 재시도 간격을 늘려야 한다(SHALL).

#### Scenario: 잃은 노드가 다시 온다

- **WHEN** 유지보수 중이 아닌 짝을 `peer-lost`로 잃는다
- **THEN** 홀로 실행하는 것을 처음 본 뒤 15초 동안은 온라인 표시가 남아도 기다리며 오프라인이면 최대 60초 기다린다
- **AND** 56초에 돌아오면 그때, 돌아오지 않으면 60초가 지난 뒤 보조를 다시 고를 수 있다

#### Scenario: 거듭 실패하거나 사용자가 재개한다

- **WHEN** 보호 시작이 1회부터 6회까지 이어 실패한다
- **THEN** 마지막 종료 뒤 각각 1·2·4·8·16·30분을 기다리고 이후에도 최대 30분이며 `started_at` 앞의 실패는 세지 않는다
- **AND** 사용자가 다시 시작시켜 `waiting`이 되면 실패에 따른 대기를 건너뛴다
- **AND** `link-lost`, `no-room`, `guest-stalled`로 풀린 짝은 60초가 지나야 다시 시도한다

### Requirement: 이전 사본을 쓸 수 있는지 디스크별로 결정한다

보호 시작 Task는 `spec.disks` 순서로 보조 볼륨을 준비하며 이전 사본이 보조 노드에 준비되어 있고 풀·크기·형식이 맞으면 다시 쓰고 아니면 새 볼륨을 만들어야 한다(SHALL).

#### Scenario: 보조 노드 변경

- **GIVEN** 디스크 `a`의 이전 사본 `a-ft`가 있고 `pool` 지정은 없다
- **WHEN** 같은 노드와 다른 노드에서 각각 보조를 준비한다
- **THEN** 조건이 맞는 같은 노드에서는 `a-ft`를 쓰고 다른 노드에서는 원본과 같은 이름의 풀에 `a-ft2`를 만든다
- **AND** 새 볼륨은 `base`를 비우고 `orbivisor.io/ft-vm`에 VM id를 적어 보조 노드의 `volume-create` Task가 끝나기를 기다린다

#### Scenario: 시작 진행률과 남은 사본

- **WHEN** 보호 Task가 보조 디스크를 준비하고 복사한다
- **THEN** 진행 단계는 `preparing`에서 `copying-disks`로 바뀌고 대역폭 제한이 있으면 사본 수로 나눈다
- **AND** 성공하거나 실패한 뒤 VM 설정·실행 장치·이중화 기록이 모두 놓은 사본은 같은 볼륨의 미완료 삭제가 없을 때 소속 노드에 삭제 Task를 만든다

### Requirement: 기록에 적힌 짝만 보조를 준비하고 전송을 받는다

보조 노드는 `seeding` 기록의 회차·주·보조가 준비 요청과 일치하는지 확인하고 디스크·메모리·패킷 전송에 짝의 인증서를 확인하는 TLS를 써야 한다(SHALL).

#### Scenario: 준비 요청보다 기록이 늦거나 옛 보조가 남았다

- **WHEN** 보조 노드가 준비 요청을 받는다
- **THEN** 종료 중이면 거절한다. 기록이 늦으면 최대 10초 기다리고 이전 회차의 실행 사본 정리는 별도로 최대 30초 기다린다
- **AND** 같은 회차 또는 더 새 회차의 실행 사본이 있거나 대기 기한을 넘기면 준비를 거절한다

#### Scenario: 다른 노드가 붙으려 한다

- **WHEN** 회차 4의 주가 아닌 노드가 보조 준비를 요청하거나 같은 클러스터의 다른 노드 인증서로 연결한다
- **THEN** 준비 요청을 거절하고 다른 노드의 인증서로는 NBD·메모리 전송·패킷 복사와 비교 통로를 쓸 수 없다
- **AND** 기록에 지정한 주의 인증서로는 네 통로에 연결할 수 있다

#### Scenario: 덧씌움을 둘 자리가 모자란다

- **WHEN** 보조 노드의 상태 디스크에 64 MiB만 남아 있다
- **THEN** 보조 QEMU와 tap을 만들기 전에 실패한다
- **AND** 필요한 바이트는 2 GiB와 디스크 가상 크기 합을 100으로 정수 나누어 10을 곱한 값 중 큰 쪽이다

### Requirement: 보조가 실제로 진행한 뒤에만 보호됨으로 바꾼다

주 노드는 보호 시작 때 회차를 올려 `seeding`을 기록하고 디스크와 메모리를 전송한 뒤 보조의 COLO 실행 중 `vcpu_ns`가 두 번 이상 늘어야 `protected`를 기록해야 한다(SHALL).

#### Scenario: 보조가 진행한다

- **WHEN** 회차 0에서 준비를 시작해 보조가 뜨고 COLO 실행 중 `vcpu_ns`가 10·20·30으로 관찰된다
- **THEN** 준비·전송·세 번의 진행 확인 동안 `seeding`이고 그 뒤 `epoch=1`, `state.kind=protected`다
- **AND** 디스크 미러는 메모리 전송 중에도 유지하고 `pre-switchover`에서 끝내 복제 장치로 전환한다

#### Scenario: 시작 중 정지·취소·중단

- **WHEN** 보조가 500 ms 간격의 확인에서 30초 동안 나아가지 않는다
- **THEN** `unprotected`와 `guest-stalled`를 기록하고 짝을 정리한다
- **AND** 복사 중 취소로 실패하면 주는 혼자 계속 돌고, 사용자가 먼저 풀었으면 `paused`를 유지한다
- **AND** 재시작 뒤 끝나지 않은 보호 Task 없이 `seeding`만 남으면 `the start was interrupted`로 실패를 기록한다

### Requirement: tap을 짝의 상태에 맞춰 제한한다

노드의 네트워크 드라이버는 닫힌 tap에서는 양방향을 차단하고, 열린 FT tap에서는 IPv6를 버리며 짝이 있는 주의 ARP·RARP 송신은 갱신이 유효할 때만 허용해야 한다(SHALL).

#### Scenario: 갱신이 멎는다

- **WHEN** 짝이 있는 주의 tap을 마지막으로 갱신하고 2.5초가 지났다
- **THEN** 기본 2초가 지나 ARP는 나가지 않고 IPv4는 지나가며 IPv6는 여전히 막힌다
- **AND** 혼자 도는 `Open` 상태에서는 같은 시간이 지나도 ARP가 나간다

### Requirement: 같은 회차의 새 박동으로 상대의 생존을 판단한다

두 노드는 200 ms마다 박동을 교환하고 짝에게서 같은 회차의 더 큰 순번을 1초 동안 받지 못하거나 QEMU가 짝을 잃으면 주부터 혼자 이어 가기를 시도하고 보조는 500 ms 더 기다려야 한다(SHALL).

#### Scenario: 박동만 끊긴다

- **GIVEN** 양쪽이 회차 4로 보호되고 재시작 예고는 없다
- **WHEN** 마지막 새 박동을 받고 1,000 ms가 지난다
- **THEN** 주는 `Claim`, 보조는 `Lost`로 판정하고 1,500 ms가 되면 보조도 `Claim`으로 판정한다
- **AND** 같은 순번을 다시 받거나 다른 노드가 보낸 박동은 기다릴 시간을 늘리지 않는다

#### Scenario: 데몬이 재시작을 알리고 떠난다

- **WHEN** 주가 `leaving=true`를 보내고 1초가 지나기 전에 보조의 대기 응답을 받는다
- **THEN** 주는 ARP를 17초 살려 두고 보조는 새 박동을 최대 20초 기다린다
- **AND** 그 사이 주가 돌아와 같은 회차의 박동을 다시 주고받으면 보호를 유지한다

### Requirement: 기록 경쟁에서 이긴 한쪽만 혼자 이어 간다

두 노드는 보호 중 상대를 잃으면 먼저 tap을 닫고 읽은 리비전과 회차로 `solo` 전환을 시도해 이긴 노드만 출력을 열고 진 쪽은 과반의 기록을 확인한 뒤 손님을 종료해야 한다(SHALL).

#### Scenario: 데몬 재시작 뒤 보조 사본이 계속 실행 중이다

- **WHEN** 보조 노드가 남아 있는 실행 사본을 다시 관리한다
- **THEN** 같은 회차에 자기 노드가 보조인 `seeding`·`protected` 기록이면 실행을 이어 가며, 로컬 기록의 회차가 뒤처져도 사본을 지우지 않는다
- **AND** 짝에서 빠진 실행 사본을 정리하기 전에 과반이 아는 기록으로 확인한다

#### Scenario: 양쪽이 동시에 이어 가려고 한다

- **GIVEN** 회차 4의 `protected` 기록에 주 A와 보조 B가 있다
- **WHEN** 두 노드가 자신을 주인으로 기록하려 한다
- **THEN** 한 노드만 회차 5의 `solo`를 쓰고 다른 쪽의 회차 4 요청은 오래된 것으로 거절된다
- **AND** 응답을 잃은 승자가 같은 요청을 되풀이하면 회차를 다시 늘리지 않는다

#### Scenario: 과반을 확인할 수 없다

- **WHEN** A가 과반과 끊긴 사이 B가 이어 간다
- **THEN** A는 기록에 실패하고 혼자 네트워크를 열지 못한다
- **AND** A가 따라잡아 B가 이겼음을 확인하면 A의 손님과 덧씌움을 정리한다

### Requirement: 보조의 NBD 서버를 멈출 때 TLS 연결 처리도 진행한다

FT용 QEMU는 보조의 인계 중 `nbd-server-stop`으로 기존 연결의 종료를 기다릴 때 TLS 협상도 진행되도록 입출력 처리와 함께 GLib 기본 문맥을 처리해야 한다(SHALL).

#### Scenario: TLS를 시작한 연결이 응답하지 않는다

- **GIVEN** `orbivisor-qemu-ft` `11.1.2-3`의 NBD 서버가 클라이언트의 TLS 시작 요청을 받아들였다
- **WHEN** 클라이언트가 협상을 마치기 전에 `nbd-server-stop`을 보낸다
- **THEN** 시험의 10초 제한 안에 QMP가 `{"return": {}}`로 응답한다

### Requirement: 보조가 이기면 디스크 주인을 바꾸고 쓰기를 합친다

보조 노드는 이어 가기로 기록한 뒤 자기 디스크를 VM의 디스크로 옮겨 적고 덧씌움을 합쳐야 하며, 도중에 꺼지면 다음에 켜기 전에 합치기를 마쳐야 한다(SHALL).

#### Scenario: B의 사본으로 이어 간다

- **GIVEN** A의 `a`와 B의 `a-ft`로 보호하고 보조를 B로 지정해 두었다
- **WHEN** B가 이어 간다
- **THEN** `last_failover`에는 출발·도착 노드와 시각, 마지막 박동부터 걸린 `took_ms`가 남는다
- **AND** `spec.node`는 B, `spec.disks`와 `status.hardware.disks`의 볼륨은 `a-ft`, 지정한 보조는 A가 된다
- **AND** `spec.ft.pool`을 지정했고 옛 주의 첫 잔여 볼륨에서 풀을 찾을 수 있으면 지정한 풀도 그 풀의 id로 바뀐다
- **AND** `a-ft`의 사본 표시를 떼고 `a`에 붙이며 `replicas`에 `a`의 id를 남기고 합친 뒤 `overlay`를 비운다

#### Scenario: 합치는 중 자리가 모자라거나 노드가 꺼진다

- **WHEN** 합치는 동안 상태 디스크의 남은 자리가 1 GiB 아래로 떨어진다
- **THEN** 손님을 잠시 멈추고 합치며 합치기 한도는 1,800초다
- **AND** 합치기 전에 꺼져 `overlay`가 남으면 옛 주는 켜지 못하고 새 주는 오프라인으로 합친 뒤에만 켠다
- **AND** 필요한 덧씌움이 손상됐거나 자리 파일이 사라졌으면 `ft_unmerged`가 든 오류로 켜기를 막는다

### Requirement: 멈춘 짝이나 공간이 부족한 짝을 푼다

주 노드는 보호 중 한쪽 손님만 15초 이상 나아가지 않으면 진행하는 쪽이 이어 가게 하고 보조의 덧씌움 자리가 1 GiB 미만이면 주에서 혼자 이어 가야 한다(SHALL).

#### Scenario: 한쪽만 멈추거나 둘 다 쉰다

- **WHEN** 보조만 15초 동안 뒤처진다
- **THEN** 주가 `solo`가 되고 까닭은 `guest-stalled`다
- **AND** 주만 뒤처지면 보조에 넘기며 양쪽 모두 쉬는 동안에는 60초가 지나도 멈춤으로 판정하지 않는다

#### Scenario: 남은 공간의 경계

- **WHEN** 보조의 `overlay_left`가 1,073,741,824에서 1,073,741,823바이트로 줄어든다
- **THEN** 앞 값에서는 보호를 유지하고 뒤 값에서는 주가 `solo`가 되며 까닭은 `no-room`이다

### Requirement: 전원을 멈추거나 다시 켤 때 다른 쪽의 실행을 확인한다

노드는 이중화한 VM을 의도적으로 멈출 때 짝부터 풀고, 다시 켜기 전에는 과반의 기록으로 이 노드가 켜도 되는지 확인해야 한다(SHALL). 호스트 종료 정책을 적용할 때는 일반 HA 종료에 앞서 보호 중인 VM을 보조에 인계하도록 시도해야 한다(SHALL).

#### Scenario: 보호 중이 아닌 VM의 배정 노드가 바뀌었다

- **GIVEN** VM에 합칠 덧씌움이 없고 `protected` 상태도 아니다
- **WHEN** 새로 배정된 노드가 VM을 켠다
- **THEN** `Rehome`으로 주를 바꾸고 회차를 올려 보조를 비우되 사용자가 잠시 풀어 둔 상태는 유지한다

#### Scenario: 이중화 관리자가 없는 노드에서 시작한다

- **WHEN** 이중화 설정이 있거나 상태가 `ft_busy()`인 VM을 켜려 한다
- **THEN** 실행을 막는다. 설정을 끄고 `ft_busy()`가 거짓인 상태 기록만 남은 경우에는 이 검사에서 허용한다

#### Scenario: 주 호스트를 종료한다

- **WHEN** 호스트 종료 정책이 적용되고 이 노드에 등록된 보호 VM의 주가 이 노드다
- **THEN** 박동 실행을 멈추고 해당 VM의 네트워크 출력을 닫도록 시도한 뒤 보조에 인계되기를 최대 10초 기다린다
- **AND** 일반 HA 종료 대상에서 `protected`이거나 `overlay`가 남은 VM을 뺀다. 데몬만 재시작할 때는 `leave`로 재시작을 알린다

#### Scenario: 사용자가 전원을 끈다

- **WHEN** `protected`인 주에 정지 또는 강제 정지를 요청한다
- **THEN** 주가 `solo`와 `stopped`를 기록하도록 시도하고 짝 정리가 허용되기 전에는 정지를 기다린다
- **AND** 손님이 스스로 꺼졌을 때도 짝을 풀고 `spec.power`를 `stopped`로 맞춘다

#### Scenario: 주 QEMU가 죽고 보호 기록은 남았다

- **WHEN** 마지막 주가 VM을 다시 켜려고 한다
- **THEN** 첫 시도부터 10초 동안 보조가 이어 갈 기회를 주고 그 뒤에도 그대로면 주가 `solo`와 `restarted`를 기록한 뒤 켠다
- **AND** 그 사이 보조가 이기면 옛 주는 다시 켜지 않으며 VM 상태도 덮어쓰지 않는다

### Requirement: 누가 잠시 풀었는지에 따라 재개한다

주 노드는 사용자가 푼 이중화는 사용자 요청으로만 재개하고 백업 Task가 푼 이중화는 그 Task가 끝나거나 사라지면 재개해야 한다(SHALL).

#### Scenario: 사용자가 풀고 되돌린다

- **WHEN** 보호된 VM에 `POST /vms/{key}/ft/pause`를 보낸다
- **THEN** 200과 VM을 돌려주고 `state.kind=paused`이며 `task`가 없다
- **AND** 다시 풀면 409 `ft_state`, `POST /vms/{key}/ft/resume`은 200이고 `unprotected`와 `waiting`이 되며 한 번 더 재개하면 409 `ft_state`다
- **AND** 이중화를 켠 적이 없으면 두 요청 모두 409 `ft_off`다

#### Scenario: 설정만 있고 실행한 적이 없다

- **WHEN** `spec.ft`가 있지만 `status.ft`와 `spec.node`가 모두 없는 VM에 잠시 풀기를 요청한다
- **THEN** 409 `ft_state`이고 새 상태를 쓰지 않는다. 배정 노드만 있으면 그 노드로 초기 상태를 만들어 전이를 시도한다

#### Scenario: 백업 중 사용자가 풀었다

- **GIVEN** 백업 Task가 `paused`에 자기 id를 적고 주가 혼자 돌 때까지 기다렸다
- **WHEN** 백업이 실패로 끝나거나 Task 기록이 사라진다
- **THEN** 같은 Task가 풀어 둔 상태면 `waiting`으로 되돌린다
- **AND** 백업 전이나 도중에 사용자가 직접 풀었다면 Task id가 없어 `paused`를 유지한다

### Requirement: 시험과 노드 비우기는 보호된 짝에 넘긴다

주 노드는 시험 또는 노드 비우기로 보호된 VM을 보조에 넘길 때 상대와 연락이 되는지 확인한 뒤 출력을 막고 박동을 멈춰 주인과 VM 설정이 함께 넘어가기를 기다려야 한다(SHALL).

#### Scenario: 시험을 요청한다

- **WHEN** `POST /vms/{key}/ft/test-failover`를 보낸다
- **THEN** 이중화 설정이 없으면 409 `ft_off`, `protected`가 아니면 409 `ft_state`, 보호 중이면 주에 `vm-ft-test-failover` Task를 만들어 202로 답한다
- **AND** 실행 시 짝과 연락할 수 없으면 Task는 실패하며, 넘기기를 시작해도 10초 안에 주인과 `spec.node`가 모두 바뀌지 않으면 양보를 거두고 실패한다

#### Scenario: 주 또는 보조 노드를 비운다

- **WHEN** 건강한 짝의 주 노드를 비운다
- **THEN** 보조가 이어 가고 `spec.node`도 보조로 바뀐다
- **AND** 보조 노드가 유지보수에 들어가면 주가 `drained`로 혼자 이어 가며 라이브 마이그레이션 대상을 고르는 검사에서는 이중화 VM을 `ft_live_migration_unsupported`로 제외한다

### Requirement: 주를 잃은 보호 기록은 확인을 받아 보조로 넘긴다

API는 마지막 주가 오프라인이거나 사라진 `protected` 기록을 풀거나 끄지 못하게 하고 보조 노드가 온라인이며 VM 이름 확인이 맞을 때만 `POST /vms/{key}/ft/take-over`로 보조에 실행을 맡겨야 한다(SHALL).

#### Scenario: 두 쪽이 꺼진 뒤 보조 노드만 돌아온다

- **GIVEN** `web`의 회차 7 보호 기록에 오프라인 주 A와 온라인 보조 B가 있다
- **WHEN** 잠시 풀거나 끄려고 한다
- **THEN** 409 `ft_primary_lost`이고 보호 기록이 남는다
- **AND** 이어 가기 요청의 `confirm`이 `wrong`이면 400, `web`이면 200이고 회차 8의 `solo`와 `restarted`가 되며 `primary`는 B다
- **AND** `last_failover.took_ms`는 0이고 옛 주의 디스크는 `replicas`, 보조의 디스크는 합칠 `overlay.disks`에 들어간다

#### Scenario: 사본을 선택할 수 없다

- **WHEN** 이미 `paused` 또는 `solo`이거나 주가 온라인이거나 보조도 오프라인인 VM에 이름을 맞게 보낸다
- **THEN** 409 `ft_state`다
- **AND** 이중화가 꺼져 있고 남은 기록도 없으면 이름이 맞아도 409 `ft_off`다

### Requirement: 끌 때는 남은 짝과 디스크부터 정리한다

API는 `DELETE /vms/{key}/ft`를 받으면 이중화 상태 기록이 없는 설정은 즉시 지우고 기록이 있으면 주 노드에서 짝과 합칠 쓰기를 정리한 뒤 설정을 지우는 Task를 만들어야 한다(SHALL).

#### Scenario: 짝을 만든 적이 없다

- **WHEN** `spec.ft`만 있는 VM에서 끈다
- **THEN** 200과 설정이 지워진 VM을 돌려주고 다시 끄면 409 `ft_off`다

#### Scenario: 보조와 회차가 있다

- **WHEN** 회차 7의 보호된 VM에서 주 노드가 온라인일 때 끈다
- **THEN** 사용자 해제 상태로 바꾸고 202와 `vm-ft-disable` Task를 돌려준다
- **AND** 꺼진 VM에 합칠 쓰기가 남으면 Task가 실패하고 설정을 보존한다
- **AND** 성공하면 돌던 주는 계속 돌고 회차와 `last_failover`를 남긴 채 설정과 짝을 지우며, 보조 디스크를 가진 노드가 오프라인이어도 그 노드에 `volume-delete` Task를 만든다

### Requirement: 보호 상실과 실패 횟수와 전환 시각으로 경보를 판단한다

리더는 이중화를 설정한 VM마다 미보호·연속 실패 조건을 실행 중인 VM에서 평가하고 넘어감 조건을 마지막 전환 시각으로 평가해야 한다(SHALL).

#### Scenario: 이중화 경보를 CLI에서 만든다

- **WHEN** `alert rule create r --condition ft_failover`로 규칙을 만든다
- **THEN** 요청의 `spec.condition`은 `{"kind":"ft_failover"}`다
- **AND** `ft_unprotected`와 `ft_seed_failed`도 같은 방식으로 조건 종류를 지정할 수 있다

#### Scenario: 보호되지 않은 채 실행한다

- **WHEN** VM이 `running`이고 아직 상태가 없거나 `unprotected`, `solo`, `seeding` 또는 백업으로 `paused`다
- **THEN** `ft_unprotected`가 참이고 기본 규칙은 300초 지속하면 경고한다
- **AND** 이 상태에서 이번 기동 이후 보호 시작이 두 번 이어 실패하면 `ft_seed_failed`는 거짓이고 세 번부터 참이며 기본 규칙은 대기 없이 심각 경보를 낸다
- **AND** 보호됨·사용자 해제·정지 상태는 두 조건에서 모두 빠진다

#### Scenario: 넘어간 시각의 경계

- **WHEN** `planned`가 거짓이고 `last_failover.at`이 1,000 ms 전이다
- **THEN** 지금은 보호되더라도 `ft_failover`가 참이고 정확히 3,600,000 ms 전이면 거짓이다
- **AND** 기본 규칙은 대기·반복·해소 통지 없이 경고한다

### Requirement: CLI는 응답 종류에 맞춰 결과와 상태를 보인다

CLI는 `vm ft`에서 선택한 보조 위치를 id로 보내고, Task를 받은 변경은 `--no-wait`가 없으면 끝날 때까지 기다리며, 상태 조회는 VM의 이중화 설정과 기록을 읽어야 한다(SHALL).

#### Scenario: 위치 지정과 변경 결과

- **WHEN** `vm ft enable`에 `web --node svc02 --pool fast`를 준다
- **THEN** 노드와 풀을 조회한 id를 `secondary_node`와 `pool`로 보내며 응답에 경고가 있으면 출력한다
- **AND** `vm ft disable`이 VM을 받으면 바로 끝나고, 이 명령과 `vm ft test-failover`가 Task를 받으면 `--no-wait`일 때만 기다리지 않고 Task id를 보인다

#### Scenario: 해제·재개와 이름 확인

- **WHEN** `vm ft pause`, `vm ft resume`을 차례로 실행한다
- **THEN** 각각 `pause`, `resume`에 POST를 보낸다
- **AND** `vm ft take-over`는 `--confirm`이 없으면 인수를 거절하고 있으면 그 값을 `confirm`으로 보낸다

#### Scenario: 상태를 읽는다

- **WHEN** `vm ft status`로 `solo`인 VM을 조회한다
- **THEN** 글로는 까닭·주·보조·합치는 중인지와 마지막 넘어감을 보이며 이름을 찾지 못하면 id를 쓰고 `took_ms=0`이면 걸린 시간을 생략한다
- **AND** JSON 출력의 `spec`과 `status`는 각각 VM의 `spec.ft`와 `status.ft`다

### Requirement: 웹은 준비 상태와 권한에 따라 조작을 제한한다

웹 화면은 노드의 준비 상태에 따라 이중화 켜기 메뉴를 정하고 VM 개요에서는 보호 상태와 권한에 맞는 조작만 보여야 한다(SHALL).

#### Scenario: 켜기 메뉴와 안내

- **WHEN** 일반 VM에서 읽은 노드 목록이 비지 않았고 `vm-ft`를 알리지 않는 노드가 있거나 준비된 노드가 2개 미만이다
- **THEN** 켜기 메뉴를 숨기고 개요에 까닭을 보이며 목록을 아직 모르면 서버 판단에 맡긴다
- **AND** 켜기 창은 미검증 안내와 보조 메모리, 네트워크·IPv6·재시작 주의 사항을 보이고 `vm.migrate`가 있을 때만 현재 노드(`spec.node` 우선, 없으면 `status.node`)를 제외하고 `status.ft.ready`가 참인 노드 중에서 보조를 고르게 하며 후보가 없으면 선택 칸을 숨긴다

#### Scenario: 주 노드를 잃은 보호된 VM

- **WHEN** 개요에 `protected`가 보이고 읽어 온 노드 목록이 비어 있지 않으며 그 안에 온라인 주가 없다
- **THEN** 잠시 풀기와 시험으로 넘기기를 숨기고 `vm.config`가 있으면 보조로 이어 가기를 보인다
- **AND** 확인 창에 VM 이름 `web`을 입력해야 요청을 보낼 수 있다
- **AND** 읽기 전용 사용자는 보호 상태와 까닭은 볼 수 있지만 조작 단추는 없다

#### Scenario: 거절 목록이나 보호 진행률을 표시한다

- **WHEN** 켜기 요청이 `ft_conflict`로 거절되고 알려진 항목과 모르는 항목이 함께 온다
- **THEN** 알려진 항목은 번역하고 모르는 항목은 식별자를 그대로 표시한다
- **AND** `seeding` 중 실행 중인 보호 Task가 있으면 카드에 진행률을 표시하고, 이중화 VM의 복제·이동·스냅샷 메뉴는 먼저 이중화를 끄라고 안내한다

### Requirement: 목록에서는 VM 하나에 이중화 상태를 함께 보인다

VM 목록은 이중화 설정·보조 노드·사본·합칠 덧씌움 중 하나라도 남은 VM이 원본 목록에 있으면 역할과 상태 열을 추가하고, 동기화 중이거나 보호 중인 보조 사본은 같은 VM에 딸린 별도 행으로 표시해야 한다(SHALL).

#### Scenario: 보호 중인 VM의 보조 노드를 안다

- **GIVEN** `pair`의 주 노드는 `node-a`이고 `status.ft.state.kind=protected`이며 `secondary`는 `node-b`다
- **WHEN** 표에서 `node-b`로 걸러 본다
- **THEN** `pair`의 주 행에는 `node-a`·Primary·보호됨, 바로 아래 보조 행에는 `node-b`·Secondary·동기화됨이 보인다
- **AND** `seeding`도 보조 ID가 있으면 동기화 중으로 보인다. 보조 행에는 선택 상자나 별도 조작 메뉴가 없고 VM 수와 일괄 작업 대상은 하나다
- **AND** 카드에서는 역할·상태와 보조 노드를 한 카드 안에 표시한다. 주 노드 판별은 `spec.node`를 우선하고 없으면 `status.node`를 쓴다

#### Scenario: 목록에 바로 들어가거나 보호가 멈췄다

- **WHEN** `spec.ft`가 있는 두 VM 중 하나는 `paused`이고 다른 하나는 아직 `status.ft`가 없다
- **THEN** 기본 번역의 `vms.ftList`에서 각각 Primary와 일시 중지됨 또는 시작 전을 읽고 보조 행은 만들지 않는다
- **AND** 이중화가 없는 VM의 역할 칸에는 `—`를 표시한다. 보호 중이어도 보조 ID가 없으면 주 행만 표시한다

### Requirement: 이중화와 USB의 충돌

VM의 이중화 호환 검사에서 USB 장치 목록이 비어 있는지 확인해야 한다(SHALL).

#### Scenario: 장치가 하나 이상 있다

- **WHEN** 비어 있지 않은 USB 목록으로 이중화 충돌을 조사한다
- **THEN** 충돌 목록에 `usb`가 들어간다

### Requirement: 유지보수 전환을 장애 경보에서 제외한다

FT 관리자는 보조가 인계할 때 기존 주 노드의 유지보수 여부를 전환 기록에 남기고 경보 평가기는 계획된 전환을 제외해야 한다(SHALL).

#### Scenario: 마지막 전환의 종류를 표시한다

- **WHEN** `last_failover.planned`가 참이다
- **THEN** CLI와 웹의 전환 노드 쌍에 유지보수 표시가 붙는다. 거짓은 직렬화에서 생략하고 값이 없으면 거짓으로 읽는다

#### Scenario: 주 노드를 비운다

- **WHEN** 유지보수 중인 주 노드의 보호된 VM을 보조에 넘긴다
- **THEN** `last_failover.planned`가 참이며 이 전환 때문에 `ft_failover`가 울리지 않는다

#### Scenario: 일반 종료나 수동 인수

- **WHEN** 주 노드가 유지보수 표시 없이 종료되거나 관리자가 `take-over`로 인수한다
- **THEN** `planned`는 거짓이고 전환 시각이 최근 한 시간 범위에 있는지 평가한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 이중화 기능을 알아야 한다 | `crates/orbivisor-api/src/ft_api.rs::enable_ft` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::needs_ft` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-api/tests/ft.rs::ft_waits_for_every_node` | 시험 |
| 동작과 보조 위치에 따라 권한을 확인한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ft_api.rs::check_use_of` `crates/orbivisor-api/src/authz/mod.rs::require_pool` `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool` `crates/orbivisor-api/src/disk_move.rs::cancel_task` | `crates/orbivisor-api/tests/ft_api.rs::ft_needs_the_right_to_the_other_node` | 시험 |
| 설정 저장과 보호 시작을 구별한다 | `crates/orbivisor-api/src/ft_api.rs::enable_ft` `crates/orbivisor-api/src/vms.rs::is_stopped` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/scheduler.rs::pick_ft_secondary` `crates/orbivisor-api/src/ft_api.rs::pause_ft` `crates/orbivisor-api/src/ft_api.rs::resume_ft` `crates/orbivisor-api/src/ft_api.rs::test_ft_failover` `crates/orbivisor-api/src/ft_api.rs::take_over_ft` `crates/orbivisor-api/src/ft_api.rs::disable_ft` | — | 코드 |
| 이중화와 함께 쓸 수 없는 항목을 모아 알린다 | `crates/orbivisor-api/src/ft_api.rs::check_idle` `crates/orbivisor-api/src/ft_api.rs::check_conflicts` `crates/orbivisor-types/src/ft.rs::ft_conflicts` | `crates/orbivisor-api/tests/ft_api.rs::conflicts_are_named` `crates/orbivisor-types/src/ft.rs::ft_conflicts` | 시험 |
| 짝이 쓰는 VM과 디스크를 다른 작업에서 보호한다 | `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-api/src/ft_api.rs::check_attach` `crates/orbivisor-api/src/ft_api.rs::check_op` `crates/orbivisor-types/src/ft.rs::ft_allows` `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/tasks/ft_protect.rs::keep_label` `crates/orbivisor-api/src/volumes.rs::delete_volume` | `crates/orbivisor-api/tests/ft_api.rs::only_names_and_power_can_change` `crates/orbivisor-api/src/ft_api.rs::every_task_has_an_ft_rule` `crates/orbivisor-api/tests/ft_api.rs::a_replica_volume_cannot_be_attached` `crates/orbivisor-api/tests/ft_api.rs::nobody_else_moves_the_label_of_a_replica` | 시험 |
| 노드의 가속 방식과 전용 QEMU를 확인한다 | `crates/orbivisor-driver/src/qemu/ft.rs::probe` `crates/orbivisor-driver/src/qemu/ft.rs::check_qemu` `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisor-api/src/tasks/ft_protect.rs::cannot_pair` `packaging/qemu-ft/pflash-postload.patch` `packaging/qemu-ft/qemu.lock` | `crates/orbivisor-driver/src/qemu/ft.rs::probe_reports_why` `crates/orbivisor-api/src/tasks/ft_protect.rs::different_qemu_builds_do_not_pair` | 시험 |
| 보조를 돌릴 자리와 한도를 함께 센다 | `crates/orbivisor-api/src/scheduler.rs::pick_ft_secondary` `crates/orbivisor-api/src/placement.rs::seat_on` `crates/orbivisor-api/src/placement.rs::of` `crates/orbivisor-types/src/quota.rs::vm_usage` `crates/orbivisor-api/src/placement.rs::ft_secondary` | `crates/orbivisor-api/src/scheduler.rs::four_ft_guests_per_node` `crates/orbivisor-types/src/quota.rs::vm_usage_counts_allocation_and_templates_count_disks_only` `crates/orbivisor-api/src/placement.rs::the_secondary_takes_its_place` | 시험 |
| 보조 노드는 지정한 곳 또는 조건에 맞는 후보 중에서 고른다 | `crates/orbivisor-api/src/scheduler.rs::pick_ft_secondary` `crates/orbivisor-api/src/tasks/ft_protect.rs::cannot_pair` | `crates/orbivisor-api/src/scheduler.rs::the_secondary_avoids_the_primary_zone` `crates/orbivisor-api/src/tasks/ft_protect.rs::different_qemu_builds_do_not_pair` | 시험 |
| 주 노드가 보호 시작을 예약한다 | `crates/orbivisor-api/src/ft/keep.rs::keep_on` `crates/orbivisor-api/src/ft/keep.rs::keep_vm` `crates/orbivisor-api/src/ft/keep.rs::protect_again` `crates/orbivisor-api/src/ft/keep.rs::note` `crates/orbivisor-api/src/ft.rs::first_record` `crates/orbivisor-types/src/ft.rs::new` | `crates/orbivisor-api/tests/ft.rs::protects_itself_after_boot_and_after_a_failover` `crates/orbivisor-api/tests/ft.rs::backs_off_and_says_why` | 시험 |
| 잃은 짝과 연속 실패에 따라 다시 시작할 때를 정한다 | `crates/orbivisor-api/src/ft/keep.rs::partner_may_return` `crates/orbivisor-api/src/ft/keep.rs::protect_again` `crates/orbivisor-api/src/ft/keep.rs::failed_starts` `crates/orbivisor-api/src/ft/keep.rs::backoff` | `crates/orbivisor-api/tests/ft.rs::waits_for_the_old_partner_first` `crates/orbivisor-api/tests/ft.rs::backs_off_and_says_why` `crates/orbivisor-api/src/ft/keep.rs::failures_before_the_vm_started_do_not_count` `crates/orbivisor-api/src/ft/keep.rs::retries_slow_down_to_half_an_hour` | 시험 |
| 이전 사본을 쓸 수 있는지 디스크별로 결정한다 | `crates/orbivisor-api/src/tasks/ft_protect.rs::run` `crates/orbivisor-api/src/tasks/ft_protect.rs::start` `crates/orbivisor-api/src/tasks/ft_protect.rs::replica_pool` `crates/orbivisor-api/src/tasks/ft_protect.rs::replicas` `crates/orbivisor-api/src/tasks/ft_protect.rs::free_name` `crates/orbivisor-api/src/tasks/ft_protect.rs::drop_unused` | `crates/orbivisor-api/src/tasks/ft_protect.rs::replicas_are_reused` | 시험 |
| 기록에 적힌 짝만 보조를 준비하고 전송을 받는다 | `crates/orbivisor-api/src/ft.rs::my_round` `crates/orbivisor-api/src/ft.rs::prepare_seat` `crates/orbivisor-api/src/ft_secondary.rs::take` `crates/orbivisor-driver/src/qemu/ft.rs::start_secondary` `crates/orbivisor-driver/src/qemu/ft.rs::make_overlays` `crates/orbivisor-driver/src/qemu/ft.rs::wire_secondary` `crates/orbivisor-driver/src/qemu/ft.rs::packet_link` | `crates/orbivisor-api/tests/ft.rs::only_the_recorded_primary_may_prepare` `crates/orbivisor-driver/tests/qemu_ft.rs::a_wrong_peer_certificate_is_refused` `crates/orbivisor-driver/tests/qemu_ft.rs::no_room_for_the_overlay_refuses_before_touching_the_vm` `crates/orbivisor-api/tests/ft.rs::a_new_secondary_waits_for_the_old_one_to_go` | 시험 |
| 보조가 실제로 진행한 뒤에만 보호됨으로 바꾼다 | `crates/orbivisor-types/src/ft.rs::step` `crates/orbivisor-api/src/ft.rs::protect` `crates/orbivisor-api/src/ft.rs::pair` `crates/orbivisor-driver/src/qemu/ft.rs::join_secondary` `crates/orbivisor-api/src/ft.rs::until_it_runs` `crates/orbivisor-api/src/ft.rs::end_start` `crates/orbivisor-api/src/ft/keep.rs::keep_vm` `crates/orbivisor-api/src/tasks/ft_protect.rs::discard` | `crates/orbivisor-api/tests/ft.rs::protects_in_order` `crates/orbivisor-api/tests/ft.rs::a_secondary_that_stands_still_is_not_protection` `crates/orbivisor-api/tests/ft.rs::a_failed_or_cancelled_start_leaves_nothing` `crates/orbivisor-api/tests/ft.rs::a_start_without_its_task_is_not_left_behind` | 시험 (실기 미확인) |
| tap을 짝의 상태에 맞춰 제한한다 | `crates/orbivisor-driver/src/ft_gate.rs::set_rules` `crates/orbivisor-driver/src/ft_gate.rs::refresh_rules` `crates/orbivisor-api/src/ft.rs::keep_alive` | `crates/orbivisor-driver/tests/ft_gate.rs::the_kernel_decides_what_leaves_the_tap` `crates/orbivisor-driver/src/ft_gate.rs::rules_name_only_this_tap` | 시험 |
| 같은 회차의 새 박동으로 상대의 생존을 판단한다 | `crates/orbivisor-api/src/ft.rs::run` `crates/orbivisor-api/src/ft.rs::watch` `crates/orbivisor-api/src/ft.rs::hear` `crates/orbivisor-api/src/ft.rs::contact` `crates/orbivisor-api/src/ft.rs::leave` `crates/orbivisor-api/src/ft.rs::go_on` | `crates/orbivisor-api/tests/ft.rs::lost_after_one_second` `crates/orbivisor-api/tests/ft.rs::a_planned_restart_keeps_the_protection` | 시험 (실기 미확인) |
| 기록 경쟁에서 이긴 한쪽만 혼자 이어 간다 | `crates/orbivisor-api/src/ft.rs::claim` `crates/orbivisor-api/src/ft.rs::record` `crates/orbivisor-types/src/ft.rs::step` `crates/orbivisor-api/src/ft.rs::give_up` `crates/orbivisor-api/src/ft.rs::confirmed_lost` `crates/orbivisor-api/src/ft.rs::go_alone` `crates/orbivisor-api/src/ft.rs::resume_seat` `crates/orbivisor-api/src/ft.rs::go_on` | `crates/orbivisor-api/tests/ft.rs::one_winner_when_both_claim` `crates/orbivisor-api/tests/ft.rs::asking_again_after_a_lost_reply_still_wins` `crates/orbivisor-api/tests/ft.rs::no_quorum_means_no_claim` `crates/orbivisor-api/tests/ft.rs::never_two_open_gates` `crates/orbivisor-api/tests/ft.rs::a_loser_that_wakes_up_dies` `crates/orbivisor-api/tests/ft.rs::an_orphan_secondary_is_removed` `crates/orbivisor-api/tests/ft.rs::a_lagging_store_neither_starts_nor_kills` | 시험 (실기 미확인) |
| 보조의 NBD 서버를 멈출 때 TLS 연결 처리도 진행한다 | `crates/orbivisor-driver/src/qemu/ft.rs::promote` `packaging/qemu-ft/nbd-stop-handshake.patch` `packaging/qemu-ft/qemu.lock::release` `packaging/qemu-ft/build.sh::lock` | `packaging/tests/qemu-ft-test.sh` | 시험 |
| 보조가 이기면 디스크 주인을 바꾸고 쓰기를 합친다 | `crates/orbivisor-api/src/ft.rs::record` `crates/orbivisor-api/src/ft.rs::go_alone` `crates/orbivisor-api/src/ft.rs::adopt` `crates/orbivisor-api/src/ft.rs::merged` `crates/orbivisor-api/src/ft.rs::before_start` `crates/orbivisor-driver/src/qemu/ft.rs::merge` `crates/orbivisor-driver/src/qemu/ft.rs::merge_offline` | `crates/orbivisor-api/tests/ft.rs::the_winner_owns_the_vm_and_its_disks` `crates/orbivisor-api/tests/ft.rs::both_die_right_after_a_failover` `crates/orbivisor-driver/tests/qemu_ft.rs::a_filling_disk_holds_the_guest_while_merging` `crates/orbivisor-driver/tests/qemu_ft.rs::a_broken_overlay_does_not_boot` | 시험 (실기 미확인) |
| 멈춘 짝이나 공간이 부족한 짝을 푼다 | `crates/orbivisor-api/src/ft/keep.rs::look` `crates/orbivisor-api/src/ft/keep.rs::part` `crates/orbivisor-api/src/ft.rs::yield_to_partner` | `crates/orbivisor-api/tests/ft.rs::a_stalled_guest_ends_the_pair` `crates/orbivisor-api/tests/ft.rs::an_idle_guest_does_not` `crates/orbivisor-api/tests/ft.rs::a_filling_overlay_ends_the_pair` | 시험 (실기 미확인) |
| 전원을 멈추거나 다시 켤 때 다른 쪽의 실행을 확인한다 | `crates/orbivisor-api/src/ft.rs::before_start` `crates/orbivisor-api/src/ft.rs::before_stop` `crates/orbivisor-api/src/ft.rs::claim_cold` `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisor-reconciler/src/worker.rs::write_power_off` `crates/orbivisor-reconciler/src/worker.rs::write_status` `crates/orbivisord/src/member.rs::shutdown` `crates/orbivisord/src/member.rs::stop_ha_vms` `crates/orbivisor-api/src/ft.rs::hand_over` `crates/orbivisor-types/src/ft.rs::decides` `crates/orbivisor-api/src/ft.rs::record` `crates/orbivisor-types/src/ft.rs::step` | `crates/orbivisor-reconciler/tests/ft.rs::stopping_ends_the_pair_first` `crates/orbivisor-reconciler/tests/ft.rs::the_loser_writes_nothing` `crates/orbivisor-api/tests/ft.rs::a_cold_start_lets_the_other_side_win` `crates/orbivisor-api/tests/ft.rs::stopping_does_not_fail_over` `crates/orbivisor-api/tests/ft.rs::a_host_shutdown_hands_over` `crates/orbivisor-api/tests/ft.rs::a_moved_vm_starts_on_its_new_node` `crates/orbivisor-reconciler/tests/ft.rs::a_node_without_the_guard_does_not_start_ft_vms` `crates/orbivisor-reconciler/tests/ft.rs::a_vm_with_fault_tolerance_off_starts_anywhere` | 시험 (실기 미확인) |
| 누가 잠시 풀었는지에 따라 재개한다 | `crates/orbivisor-api/src/ft_api.rs::pause_ft` `crates/orbivisor-api/src/ft_api.rs::resume_ft` `crates/orbivisor-api/src/ft_api.rs::change` `crates/orbivisor-api/src/ft_api.rs::rewrite` `crates/orbivisor-types/src/ft.rs::step` `crates/orbivisor-api/src/ft/keep.rs::pause_for` `crates/orbivisor-api/src/ft/keep.rs::keep_vm` `crates/orbivisor-api/src/tasks.rs::perform` | `crates/orbivisor-api/tests/ft_api.rs::pausing_and_testing_follow_the_record` `crates/orbivisor-api/tests/ft.rs::a_backup_pauses_and_resumes` `crates/orbivisor-api/tests/ft.rs::a_dead_backup_task_does_not_leave_it_paused` `crates/orbivisor-api/tests/ft.rs::a_user_pause_stays` | 시험 |
| 시험과 노드 비우기는 보호된 짝에 넘긴다 | `crates/orbivisor-api/src/ft_api.rs::test_ft_failover` `crates/orbivisor-api/src/tasks.rs::perform` `crates/orbivisor-api/src/ft.rs::yield_to_partner` `crates/orbivisor-api/src/ft.rs::go_on` `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/tasks/drain.rs::target` | `crates/orbivisor-api/tests/ft_api.rs::pausing_and_testing_follow_the_record` `crates/orbivisor-api/tests/ft.rs::draining_moves_the_secondary_or_hands_over` | 시험 (실기 미확인) |
| 주를 잃은 보호 기록은 확인을 받아 보조로 넘긴다 | `crates/orbivisor-api/src/ft_api.rs::take_over_ft` `crates/orbivisor-api/src/ft_api.rs::online` `crates/orbivisor-api/src/ft_api.rs::change` `crates/orbivisor-api/src/ft_api.rs::rewrite` `crates/orbivisor-types/src/ft.rs::step` `crates/orbivisor-api/src/ft.rs::before_start` | `crates/orbivisor-api/tests/ft_api.rs::an_administrator_goes_on_with_the_second_copy` `crates/orbivisor-api/tests/ft.rs::the_secondary_starts_when_an_administrator_says_so` | 시험 |
| 끌 때는 남은 짝과 디스크부터 정리한다 | `crates/orbivisor-api/src/ft_api.rs::disable_ft` `crates/orbivisor-api/src/ft.rs::turn_off` `crates/orbivisor-api/src/ft.rs::alone` `crates/orbivisor-types/src/ft.rs::step` `crates/orbivisor-api/src/tasks/ft_protect.rs::disable` `crates/orbivisor-api/src/tasks/ft_protect.rs::drop_unused` | `crates/orbivisor-api/tests/ft_api.rs::disabling_removes_the_replica` `crates/orbivisor-api/tests/ft.rs::turning_off_lets_the_pair_go` `crates/orbivisor-types/src/ft.rs::turning_off_keeps_the_epoch` | 시험 |
| 보호 상실과 실패 횟수와 전환 시각으로 경보를 판단한다 | `crates/orbivisor-api/src/alerts/engine.rs::ft_findings` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-api/src/ft/keep.rs::failed_starts` `crates/orbivisorctl/src/alerts.rs::parse_sdn_condition` | `crates/orbivisor-api/tests/alerts.rs::fault_tolerance_alerts` `crates/orbivisor-types/src/alert.rs::ft_conditions` `crates/orbivisorctl/src/alerts.rs::rule_arguments_become_the_spec` | 시험 |
| CLI는 응답 종류에 맞춰 결과와 상태를 보인다 | `crates/orbivisorctl/src/ft.rs::run` `crates/orbivisorctl/src/ft.rs::id_of` `crates/orbivisorctl/src/ft.rs::finish` `crates/orbivisorctl/src/ft.rs::print_status` | `crates/orbivisorctl/src/ft.rs::turns_it_on_and_off` `crates/orbivisorctl/src/ft.rs::pauses_resumes_and_hands_over` `crates/orbivisorctl/src/ft.rs::goes_on_with_the_second_copy` `crates/orbivisorctl/src/ft.rs::status_says_why_and_where` | 시험 |
| 웹은 준비 상태와 권한에 따라 조작을 제한한다 | `web/src/vms/ft/model.ts::ftBlock` `web/src/vms/ft/model.ts::ftItem` `web/src/vms/ft/FtDialog.tsx::FtDialog` `web/src/vms/detail/FtCard.tsx::On` `web/src/vms/ft/FtDialog.tsx` `web/src/vms/VmMenu.tsx` | `web/src/vms/detail/FtCard.test.tsx` | 시험 |
| 목록에서는 VM 하나에 이중화 상태를 함께 보인다 | `web/src/vms/VmListPage.tsx::VmListPage` `web/src/vms/VmListPage.tsx::VmCard` `web/src/vms/ft/FtRole.tsx::FtRole` `web/src/vms/ft/model.ts::ftCopyNode` `web/src/vms/ft/copyRow.tsx::ftCopyCells` `web/src/i18n/ko.json` `web/src/vms/ft/model.ts::holdsFt` `web/src/vms/ft/i18n/ko.json` | `web/src/vms/VmListPage.test.tsx` | 시험 |
| 이중화와 USB의 충돌 | `crates/orbivisor-types/src/ft.rs::ft_conflicts` | — | 코드 |
| 유지보수 전환을 장애 경보에서 제외한다 | `crates/orbivisor-api/src/ft.rs::FtManager::record` `crates/orbivisor-api/src/ft.rs::FtManager::drains` `crates/orbivisor-api/src/ft_api.rs::take_over_ft` `crates/orbivisor-api/src/alerts/engine.rs::ft_findings` `crates/orbivisor-types/src/ft.rs::FtFailover` `crates/orbivisorctl/src/ft.rs::print_status` `web/src/vms/detail/FtCard.tsx::FtCard` | `crates/orbivisor-api/tests/ft.rs::draining_moves_the_secondary_or_hands_over` `crates/orbivisor-api/tests/ft.rs::a_host_shutdown_hands_over` `crates/orbivisor-api/tests/alerts.rs::fault_tolerance_alerts` `crates/orbivisorctl/src/ft.rs::goes_on_with_the_second_copy` `web/src/vms/detail/FtCard.test.tsx` | 시험 |

## 확인 메모

- **전용 QEMU 교체** — `docs/guide/ft.md`의 업데이트 절은 두 노드에 설치하고 양쪽 데몬을 차례로 다시 시작해 빌드 표시를 맞춘 뒤, 기존 VM의 두 프로세스를 교체하는 순서를 구분한다. 실행 중인 VM은 `pause` 후 `paused`, `resume` 후 `protected`를 확인하고 `test-failover`로 전환한다. 보호를 푼 동안과 전환 직후에는 보호 공백이 있다. 이 순서의 실기 확인은 U-183에 남겼다.

- **8c7a58b3 대조** — 설명과 오류 메시지는 실행 중인 VM과 대기 VM으로 구분한다. 기존 본문의 주·보조는 이 두 역할이며 저장 형식은 유지된다. 전용 QEMU 패치와 배포 버전을 확인했다. 실제 체크포인트 부하와 장애 전환 실측은 제외했다.

- **439f0bb0 대조** — 실행 중인 하드웨어의 공유 폴더 조건을 반영했다. 해당 경계는 코드 대조다.

- **코드 대조** — 첫 기록의 로컬 등록 조건, 미완료 삭제 중복 방지의 범위, 인계 뒤 지정 풀 변경, 배정 전 일시 해제와 비활성 상태 인계 거절, 빈 노드 목록의 처리와 인계 시간 경계는 코드로 확인했다. 설정 재전송 시의 권한과 이중화 보조 디스크용 공용 풀의 구성원 예외, 동작별 감사 설명과 보조 준비의 정확한 기한도 코드로 대조했다.

- **계보** — `docs/superpowers/specs/2026-12-27-plan177-ft-design.md`의 판정 기록과 네트워크·디스크 보호, `docs/superpowers/plans/2026-12-27-plan177-ft-1.md`의 전용 QEMU·두 노드 시험, `docs/superpowers/plans/2026-12-27-plan177-ft-2.md`의 API·재시도·백업·CLI·웹을 대조했다. 설계 3절의 두 노드 결과는 TCG에서 잰 값이다. 안내서 `docs/guide/ft.md`가 밝힌 대로 KVM에서의 속도와 안정성은 실기 미확인이다(대장 `U-163`).
- **전용 꾸러미와 확인 범위** — 잠금 파일의 QEMU 11.1.2, `release=4`에 패치 다섯 개를 적용한다. `nbd-stop-handshake.patch`는 `aio_poll`이 처리한 일이 없을 때 `g_main_context_iteration`을 호출하고 양쪽 모두 일이 없으면 1 ms 쉰다. 10초는 꾸러미 시험의 제한이다. 설계 끝의 2026-12-28 TCG 실험 기록은 인계 3회 성공, ping 응답 간격 1.4~1.9초, 재보호 중 한 번 5.9초, 이중화를 켠 클러스터 업그레이드 중 최대 1.7초와 손님 재시작 없음을 보고했다. KVM은 측정하지 않았다.
- **업데이트 순서** — `docs/guide/ft.md`는 두 노드에 꾸러미를 설치하고 양쪽 데몬을 차례로 다시 시작한 뒤 VM을 껐다 켜도록 안내한다. 새 짝의 빌드 확인은 노드가 알린 값을 쓴다.
- **문서와 코드의 차이**
  - `D-1402` — 설계 4절에는 마지막 체크포인트 시각도 있으나 `FtStatus`에 시각을 담는 기록은 `last_failover`뿐이다.
  - `D-1403` — 설계 5·6절에는 의도적으로 풀 때 `solo`부터 쓰고 ARP를 0.5초마다 갱신한다고 적혀 있다. 사용자 해제는 `paused`를 바로 기록하며 평소 ARP 갱신 시도는 200 ms 박동 주기를 따른다.
  - `D-1404` — 설계 9절의 거절 목록에 백업이 있고 편집은 이름·설명만 허용한다고 한다. 일반 VM 백업은 짝을 풀고 진행하며 전원·HA·폴더도 이중화 검사에서 허용한다. 안내서의 백업 설명은 구현과 맞다. 설계 11절의 켜기·끄기 권한은 `vm.update`지만 라우트는 `vm.config`를 검사한다. 9절은 비우기에서 건너뛰거나 보조만 다시 만든다고 하지만 주를 비우면 보호 중인 VM을 보조에 넘긴다.
  - `D-1405` — 안내서 ‘상태의 뜻’의 다른 노드 자동 선택은 보조를 고정하지 않았을 때에 해당한다. `secondary_node`가 지정돼 있으면 그 노드를 쓸 수 없는 동안은 이유를 남긴다.
  - `D-1406` — 설계 8절은 패치를 바꾸고 꾸러미 번호를 그대로 두면 빌드가 멈춘다고 설명한다. `packaging/qemu-ft/build.sh::lock`으로 읽은 `patches`와 실제 패치 묶음의 합이 다르면 멈춘다. `release`는 비어 있는지만 검사하고 이전 번호와 비교하지 않는다. 꾸러미 시험도 합을 갱신하지 않은 경우를 검사한다.
- **시험이 없는 시나리오** — SAN 작업 두 종류의 이중화 판정, 데몬을 한쪽만 다시 시작했을 때의 공지 차이, 섞인 판의 기존 VM·경보 요청, 켜기 중 `vm_busy`, 폴더 변경, 후보가 모두 동률일 때의 이름순, 노드별 로그, 복사 진행률과 대역폭 나눗셈, 덧씌움 공간 산식, 미러 전환과 진행 확인의 정확한 시간, ARP 17초와 합치기 1,800초, 넘겨 보기 10초 만료와 비우기 대상 검사 코드, 수동 인계의 `took_ms=0`, 백업 중 미보호 경보, CLI의 재시작 경고와 웹의 노드 선택 권한은 코드로 확인했다. 저장소 목록 시험은 `web/src/test/setup.ts`에서 두 언어의 이중화 문구를 미리 넣고 영어 표의 한 줄·보조 이름·일시 해제·일반 VM을 확인한다. 카드, 주 노드 선택 순서, 보조 ID 표시와 누락, 정렬 값, 경고색, 사본만 남은 경우와 시작 전 표시는 회귀 시험에 없다.
- **다루지 않는 것** — Linux 브리지에 붙는 tap·veth의 노드 쪽 MAC은 `networks`, 일반 VM 편집과 전원은 `vm-config`·`vm-power`, 필수 배치 규칙과 공간 한도 집행은 `placement-rules`·`folder-quotas`, 노드 비우기와 HA 복구·장애 노드 강제 차단은 `node-maintenance`·`ha-recovery`·`node-fencing`, 전환 뒤 증분 백업 기준은 `incremental-backups`, Task의 공통 대기·정리는 `tasks`, 기본 경보 설치와 일반 평가 주기는 `alert-defaults`·`alerts`에서 다룬다. 로컬 디스크 경고의 웹·CLI 차이는 `local-replication`의 `Q-1972`에 적었다.
- **남은 의문** — 결함 의심(대장 `Q-1956`, 수동 인계 상태와 경보 문구를 별도의 모의 시험으로 확인, 실기 미확인). 두 쪽이 다 꺼져 관리자가 보조 디스크로 다시 켜는 경우에도 `take_over_ft`가 `last_failover`를 기록한다. `ft_findings`는 이 시각만 보고 1시간 동안 `ft_failover`의 설명에 `without a restart`를 넣는다. 실제로 새로 부팅한 경우를 무중단 전환으로 오인할 수 있다. 근거는 `crates/orbivisor-api/src/ft_api.rs::take_over_ft`, `crates/orbivisor-api/src/ft.rs::before_start`, `crates/orbivisor-api/src/alerts/engine.rs::ft_findings`다.
  - `Q-1971`·`Q-1975` — 예전 사본 안내와 번역 키 노출은 목록 재구성 후 같은 시작 전 조건에서 재현되지 않았다. 별도 [모의 시험](../../reviews/93aabc94/reproduction.md)에서 이중화 번역 묶음을 비우고 목록에 바로 진입해 `Primary`·`Not started`와 보조 행 부재를 확인했다.
- **증분 근거** — 카드, 노드 필터, 동기화 중과 보조 ID가 없을 때의 표시는 코드를 대조했다.

- **추가 확인** — 일반 종료와 노드 비우기는 기록의 표지를 단언한다. 직접 인수의 표지와 경보 시간식은 코드를 대조했다. 회수 기능 사용 시 보조와 사본의 물리 보장 경계는 `memory-reclaim`에서 다룬다.
