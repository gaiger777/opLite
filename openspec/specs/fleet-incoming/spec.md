# fleet-incoming

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 mobility · 계보 계획 90, 91, 103, 143, 194 · 안내서 `docs/guide/fleet.md#라이브로-옮기기`

## Purpose

다른 클러스터가 보내는 VM을 받는 쪽 클러스터의 API다. 받을 자리를 검사해 예약하고, 임대를 늘리고, 확정하거나 되돌린다.
확정 전의 VM은 `incoming` 단계의 기록 하나로 붙잡혀 있고, 보내는 쪽이 사라지면 임대가 끝나 스스로 지워진다.
대상 노드가 받을 준비를 하고 통로로 디스크·메모리·펌웨어 파일을 받는 것은 `fleet-receive`가, 요청을 만들고 단계를 밟는 보내는 쪽 Task는
`fleet-move`가 다룬다.

## Requirements

### Requirement: 기능과 규약 판

받는 쪽 API는 클러스터의 모든 노드가 기능 `fleet-migrate`를 알리고 요청의 규약 판이 1일 때만 예약을 받아야 한다(SHALL).

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** 노드 하나가 `fleet-migrate`를 알리지 않는다
- **WHEN** `POST /fleet/incoming`을 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 모르는 규약 판

- **WHEN** 본문의 `protocol`이 2인 예약을 보낸다
- **THEN** 409 `fleet_protocol_unsupported`이고 기록이 생기지 않는다

#### Scenario: 컨테이너 이동

- **WHEN** 받는 쪽에 규약 판이 맞는 일반 격리 또는 강한 격리 컨테이너의 예약을 보낸다
- **THEN** 409 `container_unsupported`이고 이동을 예약하지 않는다

### Requirement: 예약에 필요한 권한

받는 쪽 API는 요청 토큰 주인이 대상 폴더의 `vm.fleet_move`와 `vm.create`, 디스크마다 대상 풀의 `storage.allocate`(공용 풀은 공간 구성원이면 된다), 붙는 네트워크와 보안 그룹의 `network.assign`을 가질 때만 예약을 받아야 한다(SHALL).

#### Scenario: 옮겨 받을 권한이 없는 operator

- **GIVEN** 내장 역할 operator에는 `vm.fleet_move`가 없다
- **WHEN** operator의 토큰으로 `POST /fleet/incoming`을 부른다
- **THEN** 403이다

#### Scenario: 폴더에만 권한이 있는데 폴더를 적지 않았다

- **GIVEN** 토큰 주인은 루트가 아니라 폴더 `landing`에만 `vm.fleet_move`와 `vm.create`를 가진다
- **WHEN** `folder` 없이 예약을 보낸다
- **THEN** 400 `folder_required`이다

#### Scenario: 풀을 쓸 권한이 없다

- **GIVEN** 토큰 주인은 대상 풀 `fast`를 볼 수 있지만 `storage.allocate`가 없고, `fast`는 공용 풀이 아니다
- **WHEN** 디스크의 `target_pool`이 `fast`인 예약을 보낸다
- **THEN** 403이다
- **AND** 그 풀을 볼 수도 없으면 404이다

#### Scenario: 붙이는 다른 자원

- **GIVEN** VM에 꽂힌 ISO, GPU, 노드 그룹 배치, NIC의 허용 주소 가운데 하나가 있다
- **WHEN** 토큰 주인이 이 클러스터의 그 ISO, GPU 풀의 `gpu.use`, 노드 그룹의 `node_group.assign`, 네트워크의 `network.config` 가운데 필요한 것을 갖지 않고 예약한다
- **THEN** VM 만들기와 같은 권한 오류로 거절한다

### Requirement: VM과 볼륨의 정체

받는 쪽 API는 보내는 쪽의 VM id와 볼륨 id를 그대로 쓰고, 같은 id나 이름이 이미 있거나 디스크 목록이 VM과 맞지 않으면 예약을 거절해야 한다(SHALL).

#### Scenario: 같은 VM이 이미 있다

- **GIVEN** 같은 id의 VM 기록이 이 클러스터에 있다
- **WHEN** 그 VM의 예약을 보낸다
- **THEN** 409 `vm_exists`이다

#### Scenario: 이름만 겹친다

- **GIVEN** 다른 id의 VM `web`이 있다
- **WHEN** 이름이 `web`인 VM의 예약을 보낸다
- **THEN** 409 `name_conflict`이다

#### Scenario: 디스크 하나가 목록에 없다

- **GIVEN** VM 스펙에 디스크가 둘이다
- **WHEN** `disks`에 하나만 적어 보낸다
- **THEN** 400이고 기록이 생기지 않는다

#### Scenario: 요청 안의 앞뒤가 맞지 않는다

- **WHEN** `from.vm`과 `vm.id`가 다르거나, `cpu_resolved`가 있는데 `hardware`나 `source_cpu`가 없거나, VM 이름이 이름 규칙에 맞지 않는 예약을 보낸다
- **THEN** 400이다

### Requirement: 진행 중 예약 상한

받는 쪽 API는 끝나지 않은 예약이 8개이면 새 예약과 미리 보기를 거절해야 한다(SHALL).

#### Scenario: 아홉째 예약

- **GIVEN** `incoming` 단계의 VM이 8개 있다
- **WHEN** 다른 VM의 예약을 보낸다
- **THEN** 409 `fleet_busy`이다

### Requirement: 네트워크와 보안 그룹 맵

받는 쪽 API는 요청의 맵으로 NIC의 네트워크와 보안 그룹 이름만 바꾸고 MAC과 주소는 그대로 두며, 보내는 클러스터에만 뜻이 있는 칸은 빼고 경고로 알려야 한다(SHALL).

#### Scenario: 이름을 바꿔 받는다

- **GIVEN** NIC의 네트워크가 `app`이고 맵이 `app`을 `app-dc2`로 바꾼다
- **WHEN** 예약한다
- **THEN** VM 기록의 NIC는 네트워크 `app-dc2`이고 MAC은 보낸 값과 같다

#### Scenario: 클러스터에 묶인 칸

- **GIVEN** VM 스펙에 HA 그룹과 복제 대상, 노드 고정이 있다
- **WHEN** 예약한다
- **THEN** 그 칸은 새 VM 기록에 없고 `warnings`에 뺐다는 줄이 있다

#### Scenario: 새 주소는 꺼진 VM만

- **GIVEN** `new_ips`가 참이다
- **WHEN** 켜진 VM의 예약을 보낸다
- **THEN** 400이다
- **AND** 꺼진 VM이면 NIC 주소를 비우고 이 클러스터의 IPAM에서 새로 받는다

### Requirement: 네트워크 거절 코드

받는 쪽 API는 붙일 네트워크나 보안 그룹이 없거나 MAC이나 주소가 이미 쓰이면 까닭을 가리키는 409 코드로 예약을 거절해야 한다(SHALL).

#### Scenario: 없는 네트워크

- **WHEN** 맵을 적용한 네트워크 `app-dc2`가 이 클러스터에 없다
- **THEN** 409 `network_not_found`이다

#### Scenario: 없는 보안 그룹

- **WHEN** 맵을 적용한 보안 그룹 `web`이 이 클러스터에 없다
- **THEN** 409 `security_group_not_found`이다

#### Scenario: MAC이나 주소가 겹친다

- **WHEN** 다른 VM의 NIC가 같은 MAC을 쓴다
- **THEN** 409 `mac_conflict`이다
- **AND** 겹치는 것이 SDN 주소면 409 `ip_conflict`이다

### Requirement: 대상 노드 고르기

받는 쪽 API는 요청이 `node`를 적지 않으면 꺼진 채 받을 VM도 켜질 VM으로 셈해 자리가 있고 디스크의 대상 풀을 모두 쓸 수 있는 노드를 골라야 한다(SHALL).

#### Scenario: 꺼진 VM도 메모리를 셈한다

- **GIVEN** 메모리 8 GiB인 꺼진 VM이고 어느 노드에도 8 GiB가 남지 않았다
- **WHEN** `node` 없이 예약한다
- **THEN** 409 `no_node`이고 까닭에 노드별 판정이 실린다

#### Scenario: 노드를 적었다

- **WHEN** 이 클러스터에 없는 `node`를 적어 예약한다
- **THEN** 404이다

#### Scenario: 모든 풀을 함께 쓰는 노드가 없다

- **GIVEN** 로컬 풀 `a`는 노드 1에만, 로컬 풀 `b`는 노드 2에만 있다
- **WHEN** 디스크 둘을 `a`와 `b`로 받는 예약을 보낸다
- **THEN** 409 `pool_unavailable`이다

#### Scenario: 없는 풀

- **WHEN** `target_pool`이 이 클러스터에 없는 이름이다
- **THEN** 409 `pool_not_found`이다

#### Scenario: 예약 뒤의 자리

- **GIVEN** 메모리 8 GiB인 VM의 예약이 노드 1에 준비됐다
- **WHEN** 다른 VM의 노드를 고른다
- **THEN** 켜진 채 받는 VM이면 노드 1에서 8 GiB를 이미 쓴 것으로 센다
- **AND** 꺼진 채 받는 VM이면 세지 않는다

### Requirement: 새 VM과 같은 배치 검사

받는 쪽 API는 맵을 적용한 VM이 VM 만들기의 배치 검사(유지보수와 위트니스 노드, 오버커밋 한도, 배치 규칙, HA 용량 예약, GPU 자리, 꽂힌 ISO, VM이 쓰는 기능)를 켜질 VM으로 지나지 못하면 예약을 거절해야 한다(SHALL).

#### Scenario: VM을 놓을 수 없는 노드를 적었다

- **GIVEN** `node`로 적은 노드가 유지보수 중이거나 위트니스 노드다
- **WHEN** 예약한다
- **THEN** 409 `node_unavailable`이다

#### Scenario: 적은 노드가 오버커밋 한도를 넘는다

- **GIVEN** 클러스터에 오버커밋 한도가 있고 `node`로 적은 노드에 꺼진 VM의 vCPU나 메모리를 더하면 한도를 넘는다
- **WHEN** 예약한다
- **THEN** 409 `overcommit_cpu`나 `overcommit_memory`이다

#### Scenario: 꺼진 GPU VM

- **GIVEN** 꺼진 VM이 GPU를 하나 청구하고 `node`로 적은 노드에 빈 GPU가 없다
- **WHEN** 예약한다
- **THEN** 409 `insufficient_gpu`이다
- **AND** 청구한 GPU 풀이 이 클러스터에 없으면 400이다

#### Scenario: 꽂힌 ISO가 없다

- **GIVEN** VM의 CD-ROM에 ISO `rescue`가 꽂혀 있고 이 클러스터에는 `rescue`가 없다
- **WHEN** 예약한다
- **THEN** 400이다

#### Scenario: VM이 쓰는 기능을 모르는 노드가 있다

- **GIVEN** VM이 TPM을 쓰고 이 클러스터의 노드 하나가 그 기능을 알리지 않는다
- **WHEN** 예약한다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 켜진 VM의 CPU와 QEMU

받는 쪽 API는 켜진 VM을 받을 때 대상 노드의 가속기와 QEMU 판이 보내는 쪽과 같고 그 노드가 VM의 CPU를 그대로 낼 수 있을 때만 예약해야 한다(SHALL).

#### Scenario: 가속기가 다르다

- **GIVEN** 보내는 쪽은 KVM이고 대상 노드는 TCG이다
- **WHEN** 켜진 VM을 예약한다
- **THEN** 409 `migration_unsupported`이다

#### Scenario: QEMU 판이 다르다

- **GIVEN** 보내는 쪽 QEMU와 대상 노드의 QEMU가 다른 판이다
- **WHEN** 켜진 VM을 예약한다
- **THEN** 409 `migration_incompatible`이다
- **AND** 같은 VM을 꺼서 예약하면 이 까닭으로 막히지 않는다

#### Scenario: 호스트 CPU를 그대로 쓰는 VM

- **GIVEN** 두 노드가 모두 KVM이고, CPU 모델이 `host`나 `max`이고, 두 노드의 CPU 카탈로그 해시가 다르거나 비어 있다
- **WHEN** `force_cpu` 없이 예약한다
- **THEN** 409 `cpu_incompatible`이다
- **AND** `force_cpu`가 참이거나 두 노드가 모두 TCG이면 이 검사를 지난다

### Requirement: 대상 노드의 펌웨어

받는 쪽 API는 켜진 VM이든 꺼진 VM이든 대상 노드가 VM이 쓰는 TPM이나 Secure Boot를 낼 수 없으면 예약을 거절해야 한다(SHALL).

#### Scenario: Secure Boot를 켤 수 없는 노드

- **GIVEN** VM이 Secure Boot를 켰고 `node`로 적은 노드에 그 펌웨어가 없다
- **WHEN** 예약한다
- **THEN** 409 `firmware_mismatch`이다
- **AND** `node`를 적지 않으면 그런 노드를 빼고 고르고, 남는 노드가 없으면 409 `no_node`이다

### Requirement: 복사할 디스크와 그대로 쓸 디스크

받는 쪽 API는 원본과 대상 풀이 같은 저장소이고 보내는 클러스터가 이 클러스터에 원격으로 등록되어 있을 때만 디스크를 `shared`로, 그 밖에는(같은 공유 VG는 빼고) `copy`로 정해야 한다(SHALL).

#### Scenario: 미등록 원본과 같은 저장소일 수 있다

- **WHEN** 같은 VG 특례를 제외하고 양쪽 `pool_identity`가 모두 있고 같으나 원본이 미등록이다
- **THEN** 복사를 계획하면서 같은 저장소라면 디스크를 그대로 두고 이동을 거절할 수 있음을 경고한다. 식별값이 다르거나 누락되면 이 경고 없이 복사를 계획한다

#### Scenario: 등록한 클러스터의 같은 NFS

- **GIVEN** 두 풀이 같은 NFS 서버와 경로이고, 요청의 `from.ca_fingerprint`와 고정 식별자(없으면 CA 지문)가 대소문자 차이 없이 같은 원격이 등록되어 있다
- **WHEN** 미리 본다
- **THEN** 그 디스크는 `mode: shared`, `bytes: 0`이고 `format`은 원본 그대로다
- **AND** 예약하면 답의 `disks`에 같은 `volume`과 `mode`가 있다

#### Scenario: 서로 다른 이름의 풀이 같은 CephFS를 쓴다

- **GIVEN** 원본을 원격으로 등록했고 두 노드의 `ceph_fsid`와 파일 시스템 이름이 같다. 원본 경로는 `//vm/./a/`, 대상 경로는 `/vm/a`다
- **WHEN** 이 디스크의 옮기기를 미리 본다
- **THEN** 두 풀의 정체가 같으므로 `mode: shared`이고 `bytes: 0`이다
- **AND** 대상이 다른 경로 `/vm/b`이면 `mode: copy`이고 원본 형식과 가상 크기를 그대로 쓴다

#### Scenario: 등록하지 않은 클러스터의 같은 NFS

- **GIVEN** 두 풀이 같은 NFS이지만 보내는 클러스터가 원격으로 등록되어 있지 않다
- **WHEN** 미리 본다
- **THEN** 그 디스크는 `mode: copy`이고 `warnings`에 까닭이 있다

### Requirement: 같은 공유 VG

받는 쪽 API는 원본과 대상 풀이 같은 볼륨 그룹이면 sanlock을 쓰고, 보내는 클러스터가 원격으로 등록되어 있고, 모든 노드가 `lvm-shared-identity`를 알리고, 그 볼륨 그룹을 준비한 두 클러스터의 모든 노드의 잠금 호스트 번호를 알고 겹치지 않을 때만 복사 없이 받으며, 아니면 복사로 바꾸지 않고 거절해야 한다(SHALL).

#### Scenario: 넘겨받을 수 있는 VG

- **GIVEN** 두 풀의 VG UUID가 같고 sanlock을 쓰며, 그 VG를 준비한 원본 클러스터 노드들의 잠금 번호는 1과 2이고 이 클러스터는 3과 4이며, 보내는 클러스터가 등록되어 있다
- **WHEN** 예약한다
- **THEN** 디스크는 `mode: shared`이다

#### Scenario: 잠금 번호가 겹친다

- **GIVEN** 같은 VG이고 원본 클러스터의 한 노드와 이 클러스터의 한 노드(대상 노드가 아니어도 된다)의 잠금 번호가 모두 1이다
- **WHEN** 예약한다
- **THEN** 409 `lock_host_conflict`이다

#### Scenario: 넘겨받을 수 없는 VG

- **GIVEN** 같은 VG이지만 sanlock을 쓰지 않는다
- **WHEN** 예약한다
- **THEN** 409 `same_volume_group`이다

#### Scenario: 등록이나 잠금 번호를 모른다

- **GIVEN** 같은 sanlock VG이지만 보내는 클러스터가 등록되어 있지 않거나, 이 클러스터의 노드 하나가 `lvm-shared-identity`를 알리지 않거나, 어느 한쪽 노드의 잠금 번호를 모른다
- **WHEN** 예약한다
- **THEN** 409 `same_volume_group`이다

### Requirement: 형식과 남은 공간과 할당량

받는 쪽 API는 대상 풀이 원본 형식을 담지 못하면 그 풀의 기본 형식으로 받고, 복사할 크기가 남은 공간이나 폴더 할당량을 넘으면 예약을 거절해야 한다(SHALL).

#### Scenario: qcow2를 담지 못하는 풀

- **GIVEN** 원본이 qcow2이고 대상 풀이 LVM-thin이다
- **WHEN** 예약한다
- **THEN** 그 디스크의 `format`은 `raw`이다

#### Scenario: 공간이 모자란다

- **GIVEN** 풀 `fast`로 복사할 디스크의 합이 200 GiB이고 대상 노드의 `fast`에 100 GiB가 남았다
- **WHEN** 예약한다
- **THEN** 507 `insufficient_storage`이다

#### Scenario: 할당량을 넘는다

- **GIVEN** 대상 폴더의 할당량에 이 VM의 vCPU·메모리·디스크가 들어가지 않는다
- **WHEN** 예약한다
- **THEN** 409 `quota_exceeded`이다

### Requirement: 암호화한 VM의 키

받는 쪽 API는 암호화한 VM과 볼륨에 보내는 쪽 키를 받지 않고 이 클러스터의 기본 키 공급자로 새 데이터 키를 만들어야 한다(SHALL).

#### Scenario: 새 키로 받는다

- **GIVEN** 이 클러스터에 기본 키 공급자가 있다
- **WHEN** 암호화한 디스크 둘을 가진 VM을 예약한다
- **THEN** VM과 볼륨마다 이 클러스터의 공급자가 감싼 새 키가 기록된다

#### Scenario: 기본 공급자가 없다

- **WHEN** 기본 키 공급자가 없는 클러스터에 암호화한 VM을 예약한다
- **THEN** 409 `no_key_provider`이다

#### Scenario: vTPM이 있는 암호화 VM

- **WHEN** 암호화하고 TPM을 붙인 VM을 예약한다
- **THEN** 409 `vtpm_encrypted`이다

### Requirement: 미리 보기

`POST /fleet/incoming`은 `dry_run`이 참이면 예약과 같은 검사를 하고 기록을 쓰지 않은 채 고른 노드, 디스크와 NIC의 계획, 경고를 200으로 답해야 한다(SHALL).

#### Scenario: 아무것도 쓰지 않는다

- **WHEN** 받을 수 있는 VM을 `dry_run: true`로 보낸다
- **THEN** 200이고 본문에 `target_node`, `disks`, `nics`, `warnings`가 있다
- **AND** VM과 볼륨 기록이 생기지 않는다

#### Scenario: 이어지지 않는 네트워크

- **GIVEN** NIC의 대상 네트워크가 VXLAN 오버레이다
- **WHEN** 미리 본다
- **THEN** 막지 않고 L2가 따로라는 경고를 싣는다

#### Scenario: 규칙이 다른 보안 그룹

- **GIVEN** 두 클러스터에 보안 그룹 `web`이 있고 규칙이 서로 다르다
- **WHEN** 미리 본다
- **THEN** 막지 않고 규칙이 다르다는 경고를 싣는다

### Requirement: 예약할 VM의 cloud-init 비밀번호는 해시로 저장한다

받는 API는 배치를 정한 뒤 `vm.spec.cloud_init.password`가 평문이면 SHA-512 crypt 해시로 바꾸고 이미 인식하는 crypt 해시면 그대로 저장해야 한다(SHALL).

#### Scenario: 평문을 넣어 예약한다

- **WHEN** 꺼진 VM의 `cloud_init.password`에 평문을 넣어 `POST /fleet/incoming`으로 예약한다
- **THEN** 201이고 저장된 VM의 `spec.cloud_init.password`는 `$6$`로 시작한다

#### Scenario: 이미 해시인 값으로 예약한다

- **WHEN** 켜진 VM의 예약에 올바른 SHA-512 crypt 해시를 넣는다
- **THEN** 저장한 값은 요청의 해시와 같다

### Requirement: 예약 기록과 답

`POST /fleet/incoming`은 검사를 지나면 볼륨과 VM을 확정 전 기록으로 남기고 통로 표와 끝점, 120초 임대를 201로 답해야 한다(SHALL).

#### Scenario: 예약에 성공한다

- **WHEN** 디스크 하나를 복사할 VM을 예약한다
- **THEN** 201이고 `ticket`, `endpoints`, `target_node`, `disks`, `lease_secs: 120`을 답한다
- **AND** VM 기록의 단계는 `incoming`이고 볼륨 기록에 받는 중 표시가 있다

#### Scenario: 노드 준비가 실패한다

- **GIVEN** 기록을 쓴 뒤 대상 노드가 받을 준비를 하지 못했다
- **WHEN** 예약 요청이 끝난다
- **THEN** 까닭에 따라 409 `target_failed`, `target_refused`, `migration_incompatible`, `shared_volume_missing`이나 503 `target_unavailable`이고, 이 예약이 쓴 VM과 볼륨 기록을 지운다

#### Scenario: 쓰는 사이 다른 요청이 먼저 잡았다

- **GIVEN** 검사를 지난 뒤 기록을 쓰기 전에 다른 요청이 같은 이름, MAC, 주소 가운데 하나를 잡았다
- **WHEN** 예약이 VM 기록을 쓴다
- **THEN** 차례로 409 `name_conflict`, `mac_conflict`, `ip_conflict`이고 먼저 쓴 볼륨 기록을 지운다

### Requirement: 확정 전 VM 붙잡기

클러스터는 `incoming` 단계의 VM을 켜거나 옮기거나 지우지 않고, 그 VM에 대한 다른 API 동작을 거절해야 한다(SHALL).

#### Scenario: 받는 중인 VM을 지우거나 끈다

- **GIVEN** 예약된 VM `web`이 있다
- **WHEN** `web`을 지우거나 끄라고 요청한다
- **THEN** 409 `vm_busy`이다

#### Scenario: 받는 중인 VM을 고친다

- **GIVEN** 예약된 VM `web`이 있다
- **WHEN** `PUT /vms/web`으로 스펙이나 레이블을 바꾼다
- **THEN** 409 `vm_busy`이고 기록은 그대로다

#### Scenario: 스스로 도는 작업

- **GIVEN** 예약된 VM `web`이 백업 작업과 예약 스냅샷의 대상이다
- **WHEN** 백업 작업, 예약 스냅샷, HA 복구, 균형 맞추기, 노드 비우기가 돈다
- **THEN** `web`을 건너뛴다

### Requirement: 예약 상태 읽기

`GET /fleet/incoming/{vm}`은 그 VM의 예약이 준비 중인지, 준비됐는지, 되돌리는 중인지, 확정됐는지, 없는지를 200으로 답해야 한다(SHALL).

#### Scenario: 준비된 예약

- **GIVEN** 예약이 준비를 마쳤다
- **WHEN** 상태를 읽는다
- **THEN** `phase: ready`와 `task`, `lease_until`을 답한다

#### Scenario: 확정된 VM과 없는 VM

- **WHEN** 확정된 VM의 상태를 읽는다
- **THEN** `phase: committed`이다
- **AND** 기록이 없는 id면 `phase: absent`이다

### Requirement: 예약 뒤 요청의 권한

받는 쪽 API는 기록이 있는 VM의 상태 읽기, 임대 늘리기, 기다리기, 확정, 취소, 통로 요청마다 그 VM의 `vm.fleet_move`를 요구해야 한다(SHALL).

#### Scenario: viewer가 통로를 연다

- **GIVEN** 유효한 통로 표가 있다
- **WHEN** viewer의 토큰으로 `GET /fleet/incoming/{vm}/tunnel/{channel}`을 부른다
- **THEN** 403이다

#### Scenario: 볼 수 없는 VM

- **GIVEN** 토큰 주인이 그 VM을 읽을 수도 없다
- **WHEN** `POST /fleet/incoming/{vm}/commit`을 부른다
- **THEN** 404이다

### Requirement: 임대 늘리기

`POST /fleet/incoming/{vm}/renew`는 같은 Task의 살아 있는 예약이면 임대를 지금부터 120초로 늘리고, 아니면 거절해야 한다(SHALL).

#### Scenario: 살아 있는 예약

- **WHEN** 예약한 Task가 임대 안에 부른다
- **THEN** 200이고 `lease_until`이 지금부터 120초 뒤다

#### Scenario: 임대가 지났다

- **WHEN** 임대가 끝난 예약에 부른다
- **THEN** 409 `lease_expired`이고 임대가 되살아나지 않는다

#### Scenario: 다른 Task

- **WHEN** 예약과 다른 Task id로 부른다
- **THEN** 409 `incoming_aborted`이다

### Requirement: 확정

`POST /fleet/incoming/{vm}/commit`은 준비됐고 임대 안이며 Task가 같은 예약을 VM 기록 쓰기 한 번으로 이 클러스터의 VM으로 바꿔야 한다(SHALL).

#### Scenario: 켜진 VM을 확정한다

- **GIVEN** 준비된 켜진 VM의 예약이 임대 안에 있다
- **WHEN** 그 Task로 확정한다
- **THEN** 200이고 VM의 단계는 `running`, 예약 표시는 없다
- **AND** 꺼진 채 받은 VM이면 단계는 `stopped`이다
- **AND** 대상 노드가 받은 QEMU를 이어 돌리고 볼륨 기록은 받는 중 표시 없이 `ready`이다

#### Scenario: 답을 잃고 다시 확정한다

- **GIVEN** 이미 확정된 VM이다
- **WHEN** 같은 확정을 다시 보낸다
- **THEN** 200이고 `phase: committed`이다
- **AND** 앞선 확정이 볼륨의 받는 중 표시를 지우다 끊겼으면 남은 표시를 마저 지운다

#### Scenario: 임대가 지난 뒤 확정한다

- **WHEN** 임대가 끝난 예약을 확정한다
- **THEN** 409 `lease_expired`이고 VM은 이 클러스터의 것이 되지 않는다

### Requirement: 취소

`POST /fleet/incoming/{vm}/abort`는 확정 전이면 받는 QEMU를 끄고 복사받은 디스크와 볼륨·VM 기록을 지우며, `shared` 디스크의 이미지는 지우지 않아야 한다(SHALL).

#### Scenario: 받던 것을 되돌린다

- **GIVEN** 준비된 예약이 있다
- **WHEN** 그 Task로 취소한다
- **THEN** 200이고 `phase: absent`이며 VM과 볼륨 기록이 없다
- **AND** 같은 취소를 다시 보내도 200이다

#### Scenario: 이미 확정됐다

- **WHEN** 확정된 VM을 취소한다
- **THEN** 409 `incoming_committed`이고 VM은 그대로다

#### Scenario: 같은 저장소의 디스크

- **GIVEN** 디스크가 `shared`인 예약이 있다
- **WHEN** 취소한다
- **THEN** 볼륨 기록만 지우고 저장소의 이미지는 남긴다

#### Scenario: 대상 노드에 닿지 않는다

- **WHEN** 대상 노드에 닿지 않을 때 준비된 예약을 취소한다
- **THEN** 200이고 VM과 볼륨 기록을 지운다
- **AND** 대상 노드에 남은 받는 QEMU와 디스크는 그 노드의 정리가 치운다

### Requirement: 끝난 임대의 청소

리더의 정리 작업은 10초마다 임대가 지난 예약을 찾아 되돌리는 중으로 바꾼 뒤 그 볼륨과 VM 기록을 지워야 한다(SHALL).

#### Scenario: 보내는 쪽이 사라졌다

- **GIVEN** 임대가 끝난 예약 `web`이 있다
- **WHEN** 리더의 정리가 돈다
- **THEN** `web`의 기록이 없어지고 같은 이름으로 VM을 만들 수 있다

### Requirement: 받는 쪽 감사

받는 쪽 API는 예약과 확정과 취소를 토큰 주인의 이름과 함께 감사에 남기며 설명(`detail`)을 `vm.fleet_migrate.in`, `vm.fleet_migrate.commit`, `vm.fleet_migrate.abort`로 시작하고, 검사를 지난 미리 보기와 임대 늘리기는 남기지 않아야 한다(SHALL).

#### Scenario: 예약 한 줄

- **WHEN** Task가 VM `web`을 예약한다
- **THEN** 동작이 `POST /fleet/incoming`인 줄의 설명이 `vm.fleet_migrate.in`으로 시작하고 보낸 클러스터와 VM, Task, 보낸 쪽 사용자, 대상 노드, 디스크마다의 방식을 담는다

#### Scenario: 남기지 않는 요청

- **WHEN** 검사를 지나는 `dry_run` 예약, 임대 늘리기, 없는 예약의 취소를 부른다
- **THEN** 감사 줄이 생기지 않는다
- **AND** 거절된 `dry_run` 예약은 설명 없는 감사 줄을 남긴다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 기능과 규약 판 | `crates/orbivisor-api/src/fleet_incoming.rs::plan` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservation_checks_refuse_with_codes` | 시험 |
| 예약에 필요한 권한 | `crates/orbivisor-api/src/fleet_incoming.rs::plan` `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool` `crates/orbivisor-api/src/vms.rs::check_attachments` | — | 코드 |
| VM과 볼륨의 정체 | `crates/orbivisor-api/src/fleet_incoming.rs::plan` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservations_preview_record_conflict_and_abort` | 시험 |
| 진행 중 예약 상한 | `crates/orbivisor-types/src/fleet_move.rs::MAX_INCOMING` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservation_checks_refuse_with_codes` | 시험 |
| 네트워크와 보안 그룹 맵 | `crates/orbivisor-types/src/fleet_move.rs::apply_maps` | `crates/orbivisor-types/src/fleet_move.rs::maps_rename_networks_and_groups_and_drop_cluster_bound_fields` | 시험 (실기 미확인) |
| 네트워크 거절 코드 | `crates/orbivisor-api/src/fleet_incoming.rs::incoming_error` | `crates/orbivisor-api/src/fleet_incoming.rs::prepare_errors_become_reservation_codes` | 시험 |
| 대상 노드 고르기 | `crates/orbivisor-api/src/fleet_incoming.rs::plan` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/scheduler.rs::schedule_with` | — | 코드 |
| 새 VM과 같은 배치 검사 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::check_not_in_maintenance` `crates/orbivisor-api/src/vms.rs::cdrom_volume` | — | 코드 |
| 켜진 VM의 CPU와 QEMU | `crates/orbivisor-types/src/fleet_move.rs::fleet_cpu_check` `crates/orbivisor-api/src/incoming.rs::incoming` | `crates/orbivisor-types/src/fleet_move.rs::cpu_check_table` `crates/orbivisor-api/tests/incoming.rs::fleet_tunnel_keeps_exact_check` | 시험 |
| 대상 노드의 펌웨어 | `crates/orbivisor-api/src/fleet_incoming.rs::plan` | — | 코드 |
| 복사할 디스크와 그대로 쓸 디스크 | `crates/orbivisor-api/src/fleet_incoming.rs::plan` `crates/orbivisor-api/src/fleet_incoming.rs::origin_registered` `crates/orbivisor-types/src/storage.rs::pool_identity` `crates/orbivisor-types/src/remote.rs::identity` `crates/orbivisor-api/src/fleet_incoming.rs::target_format` `crates/orbivisor-types/src/storage.rs::pool_formats` | `crates/orbivisor-api/tests/fleet_move.rs::the_same_storage_moves_without_copying_and_a_failed_start_warns` `crates/orbivisor-types/src/storage.rs::identity_table` `crates/orbivisor-api/tests/fleet_move.rs::an_image_the_move_did_not_make_is_never_deleted` | 시험 |
| 같은 공유 VG | `crates/orbivisor-types/src/fleet_move.rs::same_vg_mode` `crates/orbivisor-types/src/fleet_move.rs::lock_hosts_conflict` `crates/orbivisor-types/src/storage.rs::pool_lock_host_ids` | `crates/orbivisor-types/src/fleet_move.rs::same_vg_mode_table` `crates/orbivisor-api/tests/fleet_incoming.rs::shared_lvm_reservations_hand_over_or_refuse_clearly` | 시험 (실기 미확인) |
| 형식과 남은 공간과 할당량 | `crates/orbivisor-api/src/fleet_incoming.rs::target_format` `crates/orbivisor-api/src/fleet_incoming.rs::plan` `crates/orbivisor-api/src/quota.rs::precheck_new_vm` | — | 코드 |
| 암호화한 VM의 키 | `crates/orbivisor-api/src/fleet_incoming.rs::plan` `crates/orbivisor-api/src/encryption.rs::provider` | — | 코드 |
| 미리 보기 | `crates/orbivisor-api/src/fleet_incoming.rs::reserve_incoming` `crates/orbivisor-types/src/fleet_move.rs::l2_continuity` `crates/orbivisor-api/src/fleet_incoming.rs::rules_hash` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservations_preview_record_conflict_and_abort` | 시험 |
| 예약할 VM의 cloud-init 비밀번호는 해시로 저장한다 | `crates/orbivisor-api/src/fleet_incoming.rs::plan` `crates/orbivisor-api/src/fleet_incoming.rs::reserve_incoming` `crates/orbivisor-api/src/vms.rs::hash_password` `crates/orbivisor-api/src/vms.rs::crypt_password` `crates/orbivisor-types/src/cloud_init.rs::is_crypt_hash` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservations_store_the_password_hashed` | 시험 |
| 예약 기록과 답 | `crates/orbivisor-api/src/fleet_incoming.rs::reserve_incoming` `crates/orbivisor-api/src/fleet_incoming.rs::target_error` `crates/orbivisor-api/src/fleet_incoming.rs::write_error` `crates/orbivisor-api/src/fleet_incoming.rs::remove_records` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservations_preview_record_conflict_and_abort` | 시험 |
| 확정 전 VM 붙잡기 | `crates/orbivisor-types/src/vm.rs::fleet_held` `crates/orbivisor-api/src/snapshots.rs::check_not_migrating` `crates/orbivisor-api/src/vms.rs::write_spec` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservations_hold_renew_and_commit_once` | 시험 |
| 예약 상태 읽기 | `crates/orbivisor-api/src/fleet_incoming.rs::get_incoming` `crates/orbivisor-types/src/fleet_move.rs::incoming_phase` | `crates/orbivisor-types/src/fleet_move.rs::phases` | 시험 |
| 예약 뒤 요청의 권한 | `crates/orbivisor-api/src/fleet_incoming.rs::reserved_vm` `crates/orbivisor-api/src/fleet_tunnel.rs::tunnel` | `crates/orbivisor-api/tests/fleet_tunnel.rs::bad_tickets_channels_and_tokens_are_refused` | 시험 |
| 임대 늘리기 | `crates/orbivisor-api/src/fleet_incoming.rs::renew_incoming` `crates/orbivisor-types/src/fleet_move.rs::renew_transition` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservations_hold_renew_and_commit_once` | 시험 |
| 확정 | `crates/orbivisor-api/src/fleet_incoming.rs::commit_incoming` `crates/orbivisor-types/src/fleet_move.rs::commit_transition` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservations_hold_renew_and_commit_once` `crates/orbivisor-api/tests/fleet_migrate.rs::a_running_vm_moves_live_with_its_disk_copied` | 시험 |
| 취소 | `crates/orbivisor-api/src/fleet_incoming.rs::abort_incoming` `crates/orbivisor-api/src/incoming.rs::abort_fleet` | `crates/orbivisor-api/tests/fleet_incoming.rs::reservations_preview_record_conflict_and_abort` | 시험 |
| 끝난 임대의 청소 | `crates/orbivisor-api/src/fleet_incoming.rs::upkeep` `crates/orbivisor-api/src/janitor.rs::tick` | `crates/orbivisor-api/tests/fleet_incoming.rs::expired_leases_are_rolled_back_by_the_janitor` | 시험 |
| 받는 쪽 감사 | `crates/orbivisor-api/src/fleet_incoming.rs::reserve_incoming` `crates/orbivisor-api/src/fleet_incoming.rs::commit_incoming` `crates/orbivisor-api/src/fleet_incoming.rs::abort_incoming` `crates/orbivisor-api/src/audit.rs::layer` | — | 코드 |

## 확인 메모

- **8c7a58b3 대조** — 미등록 원격의 계획과 실제 이미지 충돌 시점을 구분했다. 실제 NFS·RBD의 별칭 판정은 제외했다.

- **계보**: 계획 194 1부에서 원본과 대상의 CephFS 풀 정체도 비교한다.
  계획 90(예약·임대·확정·취소), 91(같은 공유 VG를 넘겨받기), 103(받는 볼륨의 새 키), 143(통로로 받을 때는 QEMU 판이 정확히 같아야 함). 까닭은 `docs/superpowers/specs/2026-12-06-fleet-design.md` 8절과 13절에 있다.
- **실기 확인**: `docs/guide/fleet.md#한계`는 실험실(aarch64 TCG)에서 같은 저장소·복사 라이브와 꺼진 채 옮기기를 확인했다고 적었다. 확인하지 않았다고 적은 복사 중 대상 죽이기의 뒷정리는 `fleet-receive`가 다룬다. 계획 90의 90-10 기록은 `host_id` 겹침의 409와 SDN·IPAM 주소 옮기기를 하지 않았다고 적어 "같은 공유 VG"와 "네트워크와 보안 그룹 맵"에 표시했다(대장 `U-34`, `U-35`).
- **없는 예약의 답**: VM 기록이 없는 id는 권한을 보지 않고 `absent`(확정·임대 늘리기·기다리기는 409 `incoming_aborted`)다. 보내는 쪽이 이 답으로 확정되지 않았다고 판정하므로 의도다(설계 8.9절).
- **호스트 장치 패스스루**: VM 스펙에는 일반 PCI·USB 장치 칸이 없고 GPU 청구만 있다. 켜진 GPU VM과 기밀 VM은 보내는 쪽이 409로 막고(`fleet-move`) 받는 쪽 예약은 따로 막지 않는다. 막을 칸이 없으므로 결함 의심이 아니라 문서 차이로 적었다.
- **문서와 코드의 차이**
  - `docs/guide/fleet.md` 한계 절의 같은 저장소 목록에는 CephFS가 없다. `plan`은 같은 `cephfs://` 정체가 양쪽에 있고 원본이 등록돼 있으면 공유로 판정한다.
  - 안내서 `docs/guide/fleet.md` 라이브로 옮기기는 UEFI 변수 템플릿의 크기가 다르면 409 `firmware_mismatch`라고 한다. API 크레이트에서 이 코드를 내는 곳은 TPM과 Secure Boot 지원을 보는 한 곳뿐이다(`crates/orbivisor-api/src/fleet_incoming.rs::plan`).
  - 설계 8.3절과 API 설명은 서브넷 밖 주소를 409 `ip_out_of_subnet`이라고 한다. 코드는 일반 400을 낸다(의문 2).
  - 설계 8.3절은 임대가 끝나면 대상 노드에 취소를 보낸다고 한다. 코드는 기록만 지운다(의문 3).
  - OpenAPI의 응답 목록에는 200·201·4XX만 있다. 코드는 503 `target_unavailable`과 507 `insufficient_storage`도 낸다.
  - 설계 13절은 받는 쪽이 호스트 PCI·USB 장치가 있는 VM을 409 `migration_unsupported`로 막는다고 하고 안내서도 막히는 VM에 호스트 장치 패스스루를 든다. 받는 쪽에 그 검사가 없다(`crates/orbivisor-api/src/fleet_incoming.rs::plan`).
  - 안내서 "같은 저장소"는 서로 등록하지 않은 클러스터 사이면 늘 복사한다고 한다. 같은 공유 VG는 409 `same_volume_group`이고, 같은 NFS·RBD·CephFS에서 이미 대상 이미지가 있는 켜진 VM은 409 `target_failed`다(`crates/orbivisor-types/src/fleet_move.rs::same_vg_mode`, `crates/orbivisor-api/src/incoming.rs::create_recorded`).
  - 안내서의 받는 쪽 권한 목록에는 보안 그룹의 `network.assign`과 ISO, GPU, 노드 그룹, 허용 주소의 권한이 없다(`crates/orbivisor-api/src/vms.rs::check_attachments`).
- **시험이 없는 시나리오**(근거가 "시험"인 요구사항 안에서 코드로만 확인한 것)
  - CephFS의 정체 문자열은 형식 시험이 단언한다. 대상의 등록 확인과 경로별 `shared`·`copy` 분기, 실제 예약은 코드로 확인했다.
  - VM과 볼륨의 정체: 디스크 목록이 맞지 않을 때와 요청의 앞뒤가 맞지 않을 때의 400.
  - 네트워크와 보안 그룹 맵: HA 그룹과 노드 고정의 경고. 복사할 디스크와 그대로 쓸 디스크: 등록하지 않은 클러스터. 미리 보기: 규칙이 다른 보안 그룹.
  - 켜진 VM의 예약과 이미 받은 crypt 해시의 보존. `dry_run`도 같은 계획을 세운 뒤 VM을 저장하지 않고 미리 보기만 돌려준다.
  - 예약 기록과 답: 노드 준비 실패, 쓰는 사이 먼저 잡힌 이름. 확정 전 VM 붙잡기: `PUT /vms/{key}`, 스스로 도는 작업.
  - 예약 뒤 요청의 권한: 통로 밖의 요청, 볼 수 없는 VM의 404. 임대 늘리기: 늘어난 값(시험은 줄지 않은 것만 본다).
  - 확정: 끊긴 볼륨 표시. 취소: 받는 QEMU 끄기, 복사한 디스크 지우기, `shared` 이미지 남기기, 닿지 않는 노드.
- **다루지 않는 것**: 받을 VM의 기밀 충돌, 강화 요구, 노드 조건의 검사(예약이 만들기와 같은 검사를 지나고 그 오류 코드는 그대로 나간다) — `confidential-vm`, `hardened-vm`. 대상 노드의 받는 QEMU와 복사받을 디스크 준비, 통로 표의 확인과 통로 잇기와 연결 상한, 메모리를 다 받을 때까지 기다리기, 꺼진 채 받는 디스크와 펌웨어 파일, 대상 노드에 남은 것의 정리는 `fleet-receive`(기다리기와 통로 요청의 권한은 이 스펙이 다룬다). 보내는 쪽 검사와 Task, 확정 재시도와 판정, `resolve`, 대역폭 제한은 `fleet-move`. 원격 등록과 토큰 보관은 `remotes`. 공유 VG의 잠금은 `shared-lvm`. 키 공급자와 볼륨 암호화는 `key-providers`와 `disk-encryption`. CPU 모델과 카탈로그는 `cpu-models`. 오버커밋 한도의 셈은 `overcommit`. 이미 대장에 있는 것: 노드 비우기가 받는 중인 VM을 기다리지 않는 것 `Q-360`(확정도 노드의 유지보수를 다시 보지 않는다), 받는 쪽이 `vm.dedicated`를 보지 않는 것 `Q-265`.
- `fleet-receive` Q-535의 기존 이미지 삭제 경로는 차단됐다. 같은 저장소를 인식하지 못하면 복사 시도 자체가 거절될 수 있다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음)
  1. 결함 의심: 확정한 뒤에도 확정이 4xx로 끝날 수 있고 그러면 VM이 두 벌이 될 수 있다. 지금 동작 — 앞선 확정 쓰기가 적용됐는데 그 답을 잃고 이 노드의 복제본이 아직 그 쓰기를 받지 못했으면, 쉬지 않고 세 번 다시 읽어 모두 어긋나 409 `busy`다. VM을 확정한 뒤 볼륨의 받는 중 표시를 지우는 쓰기가 실패해도 그 오류(기록이 사라졌으면 404)가 그대로 답이 된다. 보내는 쪽은 4xx를 확정되지 않은 것으로 보고 원본을 다시 돌리며, 되돌림 요청의 409 `incoming_committed`도 경고로만 남긴다. 의심하는 까닭 — 설계 8.9절은 모호한 확정을 상태로 물어 정한다고 한다(`crates/orbivisor-api/src/fleet_incoming.rs::transition`, `crates/orbivisor-api/src/fleet_incoming.rs::commit_incoming`, `crates/orbivisor-api/src/fleet_commit.rs::commit`).
  2. 결함 의심: 서브넷 밖 주소가 409 `ip_out_of_subnet`이 아니라 일반 400으로 나간다. 코드 바꾸기는 `ips:`로 시작하는 오류만 보는데 주소 할당이 내는 오류는 `NIC`로 시작한다(`crates/orbivisor-api/src/fleet_incoming.rs::incoming_error`, `crates/orbivisor-api/src/ipam.rs::assign`).
  3. 결함 의심: 켜진 VM의 예약이 임대가 끝나 되돌려질 때 대상 노드에 취소를 보내지 않는다. 받는 QEMU와 복사받던 디스크는 노드의 정리가 다음에 돌 때까지(기본 30분, 복구 보류 중이면 더) 남는다. 설계와 함수 주석은 취소를 보낸다고 한다. 꺼진 채 받은 볼륨은 2초마다 도는 청소가 지우므로 해당하지 않는다(`crates/orbivisor-api/src/fleet_incoming.rs::upkeep`, `crates/orbivisor-api/src/fleet_incoming.rs::roll_back`).
  4. 결함 의심: 임대 120초가 대상 노드 준비 전부터 흐르고 준비가 끝나도 늘지 않는다. 노드 준비 호출의 제한도 120초이고 보내는 쪽은 답을 받고 30초 뒤에 처음 늘리므로, 준비가 길면 늘리기 전에 임대가 끝날 수 있다(`crates/orbivisor-api/src/fleet_incoming.rs::reserve_incoming`).
  5. 결함 의심: VM 만들기가 요구하는 CPU 플래그 권한(403 `cpu_flag_restricted`)을 예약은 보지 않는다. `Q-265`와 갈래가 같고 빠진 함수가 다르다(`crates/orbivisor-api/src/fleet_incoming.rs::plan`, `crates/orbivisor-api/src/cpu.rs::check_flag_privilege`).
  6. 결함 의심: 노드를 볼 권한이 없는 토큰 주인에게도 노드 이름이 나간다. 미리 보기의 `target_node_name`과 `no_node`, `firmware_mismatch`, `pool_unavailable`, `insufficient_storage`의 문구가 그렇다. VM 만들기는 같은 까닭에서 노드 이름을 가린다. 예약의 `endpoints`는 통로를 곧장 열려는 설계라 해당하지 않는다(`crates/orbivisor-api/src/fleet_incoming.rs::plan`, `crates/orbivisor-api/src/vms.rs::hide_node_reasons`).
  7. 의문: 이 클러스터의 VM이면 예약으로 들어온 적이 없어도, 또 다른 Task가 불러도 확정이 200이고 확정 감사 줄이 남는다. 그 VM의 `vm.fleet_move`가 있어야 하고 상태는 바뀌지 않는다. 되풀이 확정을 200으로 받으려는 설계의 결과다(`crates/orbivisor-api/src/fleet_incoming.rs::commit_incoming`).
  8. 의문: 복구 보류 중에도 예약과 확정을 받고 끝난 임대의 청소는 멈춘다. VM 만들기는 켜진 채 만들 때, 루트의 `cluster.admin`이 없는 사용자에게만 409 `restore_hold`다. 설계가 받기를 보류 대상으로 적었는지는 찾지 못했다. `Q-200`·`Q-216`·`Q-333`과 갈래가 같고 고칠 자리가 다르다(`crates/orbivisor-api/src/fleet_incoming.rs::reserve_incoming`, `crates/orbivisor-api/src/restore_hold.rs::check_start`).
  9. 의문: `force_cpu`와 `from.ca_fingerprint`는 요청이 스스로 밝힌 값이다. 받는 쪽은 `force_cpu`에 관리자 권한을 요구하지 않고(보내는 쪽이 본다), 식별자가 등록된 원격의 것인지만 보고 요청이 그 클러스터에서 왔는지는 확인하지 않는다. 꺼진 VM의 `shared` 디스크는 이미지가 보이는지도 확인하지 않는다(`crates/orbivisor-api/src/fleet_incoming.rs::origin_registered`, `crates/orbivisor-api/src/fleet_incoming.rs::prepare_target`).
  10. 의문: 확정은 예약이 `ready`이고 임대가 남았는지만 보고, 메모리나 꺼진 VM의 디스크를 다 받았는지는 보지 않는다. 꺼진 VM의 예약은 만들자마자 `ready`다. 차례는 보내는 쪽이 지킨다(`crates/orbivisor-types/src/fleet_move.rs::commit_transition`).
