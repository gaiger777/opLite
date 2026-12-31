# kubernetes-csi

> 기준 main `419a61f6` (2026-12-30) · 도메인 automation · 계보 계획 88, 194 · 안내서 `docs/guide/kubernetes.md#csi-storageclass스냅샷`

## Purpose

CSI 드라이버 `csi.orbivisor.io`가 쿠버네티스의 PVC를 Orbivisor 볼륨으로 대 준다. 컨트롤러는 Orbivisor API로 볼륨을 만들고·복제하고·늘리고 노드 VM에
붙이고 떼며, 노드 플러그인은 Orbivisor 자격 없이 노드 VM 안에서 그 디스크를 찾아 파일 시스템이나 블록 장치로 파드에 준다. 자격과 권한, 이름 규칙,
기능 확인은 `kubernetes`가, 볼륨과 디스크 자체의 규칙은 각 주인 스펙이 정한다.

## Requirements

### Requirement: CSI는 아는 매개변수와 한 노드 접근 방식만 받는다
IF StorageClass 매개변수가 지원하지 않는 값이거나 볼륨을 만들거나 붙이거나 노드에서 스테이징·게시할 때의 볼륨 능력이 지원하지 않는 값이면, THEN CSI 드라이버는 볼륨과 디스크를 건드리기 전에 `INVALID_ARGUMENT`로 거절해야 한다(SHALL).

#### Scenario: 매개변수
- **WHEN** `pool`이 없거나, `fsType`이 `ext4`·`xfs`가 아니거나, `format`이 `qcow2`·`raw`가 아니거나, `bus`가 `scsi`·`virtio-blk`가 아니거나, 모르는 칸이 있다
- **THEN** `INVALID_ARGUMENT`다
- **AND** `bus`를 주지 않으면 `scsi`다

#### Scenario: 여러 노드에서 쓰는 볼륨
- **WHEN** 접근 방식이 `MULTI_NODE_MULTI_WRITER`나 `MULTI_NODE_READER_ONLY`다
- **THEN** `INVALID_ARGUMENT`다

#### Scenario: 능력을 묻기만 한다
- **WHEN** 있는 볼륨에 `ValidateVolumeCapabilities`로 `MULTI_NODE_MULTI_WRITER`를 묻는다
- **THEN** 오류 없이 `confirmed`를 비우고 `message`에 까닭을 적어 답한다

#### Scenario: 디스크 형식의 기본값
- **WHEN** `format`을 주지 않는다
- **THEN** 블록 풀에는 `raw`, 파일 풀에는 `qcow2`로 만든다

### Requirement: 볼륨 크기는 GiB로 올리고 줄이지 않는다
WHEN 볼륨을 만들거나 늘리면, CSI 드라이버는 요청 크기를 GiB로 올리되 `limit_bytes`를 넘지 않게 하고 있는 볼륨을 줄이지 않아야 한다(SHALL).

#### Scenario: 크기 올림
- **WHEN** 1 GiB보다 1바이트 큰 크기를 요청한다
- **THEN** 2 GiB로 만든다
- **AND** 크기를 주지 않으면 1 GiB다

#### Scenario: 상한에 걸린다
- **WHEN** GiB로 올린 크기가 `limit_bytes`를 넘는다
- **THEN** 512바이트 단위로만 올리고, 그래도 넘으면 `OUT_OF_RANGE`다

#### Scenario: 붙은 볼륨을 늘린다
- **WHEN** 파일 시스템으로 쓰는 붙은 볼륨을 3 GiB로 늘린다
- **THEN** 서버의 볼륨을 늘리고 노드에서도 늘려야 한다고 답한다

#### Scenario: 지금보다 작은 크기를 요청한다
- **GIVEN** 볼륨이 3 GiB다
- **WHEN** `limit_bytes` 없이 `required_bytes` 2 GiB로 늘리기를 부른다
- **THEN** 서버의 볼륨을 바꾸지 않고 3 GiB로 성공한다
- **AND** `limit_bytes`가 3 GiB보다 작으면 `OUT_OF_RANGE`다

### Requirement: 만들기는 이름을 멱등 열쇠로 쓴다
WHEN CSI 드라이버가 볼륨이나 스냅샷을 만들면, 클라이언트는 같은 이름의 객체가 있을 때 모양이 같으면 그것을 쓰고 다르면 충돌로 거절해야 한다(SHALL).

#### Scenario: 같은 볼륨을 다시 만든다
- **GIVEN** `pvc-1` 볼륨이 같은 크기·풀로 이미 있다
- **WHEN** 같은 요청을 다시 보낸다
- **THEN** 새로 만들지 않고 그 볼륨이 준비될 때까지 기다려 돌려준다

#### Scenario: 이름은 같고 크기가 다르다
- **WHEN** 있는 볼륨과 크기가 다른 요청이 온다
- **THEN** CSI는 `ALREADY_EXISTS`로 답한다

#### Scenario: 보이지 않는 볼륨이 이름을 가졌다
- **WHEN** 이름으로 읽으면 없는데 만들기는 409 `name_taken`이다
- **THEN** 한 번 더 읽고, 그래도 없으면 남의 이름과 겹쳤다는 충돌로 끝낸다

#### Scenario: 앞서 실패한 스냅샷
- **WHEN** 같은 이름의 스냅샷이 같은 볼륨의 것이고 상태가 `failed`다
- **THEN** 그 스냅샷을 지우고 다시 찍는다
- **AND** 다른 볼륨의 것이면 `ALREADY_EXISTS`다

### Requirement: CSI는 준비된 같은 풀의 출처에서만 볼륨을 복제한다
IF 새 볼륨의 출처(스냅샷이나 볼륨)가 없거나, 출처 스냅샷이 준비되지 않았거나, 출처가 다른 풀에 있으면, THEN CSI 컨트롤러는 볼륨을 만들지 않고 거절해야 한다(SHALL).

#### Scenario: 출처가 없다
- **WHEN** 출처로 준 스냅샷이나 볼륨이 없다
- **THEN** `NOT_FOUND`다

#### Scenario: 준비되지 않은 스냅샷
- **WHEN** 출처 스냅샷의 상태가 `ready`가 아니다
- **THEN** `FAILED_PRECONDITION`이다

#### Scenario: 다른 풀의 출처
- **WHEN** 출처의 풀이 StorageClass의 `pool`과 다르다
- **THEN** `INVALID_ARGUMENT`다

#### Scenario: 출처보다 작은 크기
- **GIVEN** 출처가 3 GiB다
- **WHEN** 1 GiB를 요청한다
- **THEN** 3 GiB로 만든다
- **AND** `limit_bytes`가 3 GiB보다 작으면 `OUT_OF_RANGE`다

### Requirement: 볼륨의 토폴로지는 풀이 공유인지에 따른다
WHEN CSI 드라이버가 볼륨을 만들면, 드라이버는 `topology.csi.orbivisor.io/region`을 늘 알리고 공유가 아닌 풀이면 볼륨이 있는 노드의 id를 `topology.csi.orbivisor.io/node`로 함께 알려야 한다(SHALL).

#### Scenario: CephFS 파일 풀

- **WHEN** CSI가 `cephfs` 풀에 형식을 따로 정하지 않은 새 볼륨을 만든다
- **THEN** 공유 파일 풀로 분류해 기본 형식은 `qcow2`를 쓰고, 볼륨에 노드가 기록되어도 토폴로지에 region만 알린다

#### Scenario: 공유 풀
- **WHEN** 풀이 `rbd`다
- **THEN** 토폴로지에는 region만 있다

#### Scenario: 노드 로컬 풀
- **WHEN** 풀이 `lvm-thin`이다
- **THEN** 토폴로지에 그 볼륨이 있는 Orbivisor 노드의 id가 더해진다

#### Scenario: 다른 region
- **WHEN** 요청의 필수 토폴로지가 모두 다른 region이다
- **THEN** 만들지 않고 `RESOURCE_EXHAUSTED`로 답한다

#### Scenario: 풀의 여유
- **WHEN** `GetCapacity`에 `pool`을 준다
- **THEN** 노드별로 나누지 않고 풀 전체의 남은 바이트를 답한다
- **AND** `pool`이 없으면 0, 없는 풀이면 `INVALID_ARGUMENT`다

### Requirement: CSI가 만든 볼륨은 그 클러스터의 것으로 표시하고 그것만 보인다
CSI 드라이버는 만든 볼륨에 클러스터·PVC·PV 레이블을 붙이고, 목록에는 자기 클러스터 레이블이 있는 볼륨과 스냅샷만 내야 한다(SHALL).

#### Scenario: 볼륨의 레이블
- **WHEN** `app/data` PVC의 볼륨을 클러스터 `c1`에 만든다
- **THEN** 볼륨에 `k8s.orbivisor.io/cluster=c1`, `csi.orbivisor.io/pvc=app/data`, `csi.orbivisor.io/pv=<PV 이름>`, `orbivisor.io/managed-by=kubernetes`가 붙는다

#### Scenario: 다른 클러스터의 볼륨
- **GIVEN** 같은 풀에 클러스터 `c2`의 볼륨이 있다
- **WHEN** `c1`의 컨트롤러가 `ListVolumes`를 받는다
- **THEN** `c2`의 볼륨은 목록에 없다

### Requirement: CSI는 디스크 하나씩 붙이고 떼며 떼기는 되풀이할 수 있다
WHEN CO가 볼륨을 노드에 붙이라고 하면, CSI 컨트롤러는 그 VM의 디스크 붙이기 끝점으로 볼륨을 붙이고 노드가 디스크를 찾을 값(`wwn`, `serial`, `bus`)을 돌려주고, 떼라고 하면 디스크를 떼며 이미 없는 VM이나 볼륨은 뗀 것으로 보아야 한다(SHALL).

#### Scenario: 붙인다
- **WHEN** `ControllerPublishVolume`을 부른다
- **THEN** `publish_context`에 볼륨 id에서 나온 `wwn`과 `serial`, `bus`가 있다
- **AND** 그 볼륨의 `published_node_ids`는 그 VM이다

#### Scenario: 두 번 뗀다
- **WHEN** 같은 볼륨을 같은 노드에서 두 번 뗀다
- **THEN** 두 번 모두 성공한다

#### Scenario: 노드를 주지 않고 뗀다
- **WHEN** `ControllerUnpublishVolume`에 노드 id가 없다
- **THEN** 이 클러스터의 VM 가운데 그 볼륨이 붙은 모든 곳에서 뗀다

#### Scenario: 붙은 볼륨을 지운다
- **WHEN** 붙어 있는 볼륨에 `DeleteVolume`을 부른다
- **THEN** `FAILED_PRECONDITION`이고 볼륨이 남는다

#### Scenario: 다른 꼴로 이미 붙어 있다
- **GIVEN** 볼륨이 그 VM에 읽기·쓰기로 붙어 있다
- **WHEN** 같은 VM에 읽기 전용이나 다른 `bus`로 붙이라고 한다
- **THEN** `ALREADY_EXISTS`다

### Requirement: 서버의 거절은 CO가 다시 할지 알 수 있는 코드로 옮긴다
WHEN Orbivisor가 요청을 거절하면, CSI 드라이버는 오류 코드를 다시 해도 되는 것과 아닌 것을 가르는 gRPC 코드로 옮겨야 한다(SHALL).

#### Scenario: 다시 하면 되는 오류
- **WHEN** 서버가 `cluster_upgrading`·`cluster_no_quorum`을 주거나 닿지 않는다
- **THEN** `UNAVAILABLE`이다
- **AND** `vm_busy`와 `revision_mismatch`는 `ABORTED`다

#### Scenario: 권한과 자격
- **WHEN** 서버가 `fence_violation`이나 `forbidden`을 준다
- **THEN** `PERMISSION_DENIED`다
- **AND** `token_expired`는 `UNAUTHENTICATED`다

#### Scenario: 자리가 없다
- **WHEN** 서버가 `hotplug_unavailable`·`quota_exceeded`·`no_capacity`를 준다
- **THEN** `RESOURCE_EXHAUSTED`다

### Requirement: CSI 노드 플러그인은 Orbivisor 자격 없이 DMI에서 노드를 안다
CSI 노드 플러그인은 Orbivisor 토큰 없이 돌고 노드 id를 게스트의 DMI `product_uuid`에서만 읽어야 한다(SHALL).

#### Scenario: 차트의 노드 DaemonSet
- **WHEN** `orbivisor-csi` 차트를 렌더링한다
- **THEN** 노드 DaemonSet에는 Secret 볼륨과 환경 변수가 없고 `automountServiceAccountToken`이 거짓이다

#### Scenario: UUID를 읽지 못한다
- **WHEN** `product_uuid`가 비었거나 UUID가 아니다
- **THEN** 다른 값으로 대신하지 않고 플러그인이 시작하지 않는다

#### Scenario: 노드가 받는 볼륨 수
- **WHEN** 상한을 따로 주지 않는다
- **THEN** `NodeGetInfo`는 노드 id로 VM id를, `max_volumes_per_node`로 32를 답한다

#### Scenario: region을 주지 않는다
- **WHEN** `region` 없이 차트를 렌더링하거나 플러그인을 켠다
- **THEN** 실패한다
- **AND** 예시 StorageClass를 만드는 차트는 `storageClass.pool`이 없어도 렌더링에 실패한다

### Requirement: 노드 플러그인은 신원이 같은 디스크만 쓴다
WHEN 노드 플러그인이 붙은 디스크를 찾으면, 플러그인은 `/dev/disk/by-id` 링크의 장치가 알려 주는 WWN이나 serial이 받은 값과 같을 때만 그 장치를 써야 한다(SHALL).

#### Scenario: 디스크가 늦게 보인다
- **WHEN** 링크가 아직 없다
- **THEN** SCSI 호스트를 한 번 다시 훑고 기본 60초까지 기다린다
- **AND** 그래도 없으면 `NOT_FOUND`다

#### Scenario: 링크가 다른 디스크를 가리킨다
- **WHEN** 장치의 `wwid`나 `serial`이 다르거나 읽을 수 없다
- **THEN** 마운트하지 않고 `FAILED_PRECONDITION`이다

### Requirement: 노드 플러그인은 빈 디스크에만 파일 시스템을 만든다
WHEN 파일 시스템 볼륨을 스테이징하면, 노드 플러그인은 디스크에 파일 시스템이 없을 때만 포맷하고 있으면 그대로 마운트해야 한다(SHALL).

#### Scenario: 여러 번 스테이징한다
- **WHEN** 같은 볼륨을 세 번 스테이징하고, 떼었다가 다시 스테이징한다
- **THEN** 포맷은 처음 한 번뿐이다

#### Scenario: 블록 볼륨
- **WHEN** 블록 모드 볼륨을 스테이징하고 게시한다
- **THEN** 포맷하지 않고 장치를 대상 파일에 bind 마운트한다

#### Scenario: 스테이징 경로에 다른 디스크가 있다
- **WHEN** 스테이징 경로에 다른 장치가 마운트되어 있다
- **THEN** `FAILED_PRECONDITION`이다

### Requirement: 노드 플러그인은 볼륨마다 한 작업씩 하고 단일 쓰기를 지킨다
WHILE 한 볼륨의 스테이징·게시·해제·늘리기가 도는 동안, 노드 플러그인은 그 볼륨의 같은 부류 작업을 `ABORTED`로 거절하고 `SINGLE_NODE_SINGLE_WRITER`인 파일 시스템 볼륨을 한 대상에만 게시해야 한다(SHALL).

#### Scenario: 겹친 작업
- **WHEN** 작업 중인 볼륨에 `NodeUnpublishVolume`이 온다
- **THEN** `ABORTED`다
- **AND** `NodeGetVolumeStats`와 `NodeGetVolumeHealth`는 작업 중에도 답한다

#### Scenario: 단일 쓰기 볼륨의 둘째 대상
- **GIVEN** `SINGLE_NODE_SINGLE_WRITER`인 파일 시스템 볼륨이 한 대상에 게시되어 있다
- **WHEN** 다른 대상에 게시한다
- **THEN** `FAILED_PRECONDITION`이고, 같은 대상에 다시 게시하는 것은 성공한다

### Requirement: 노드 플러그인은 늘어난 디스크에 파일 시스템을 맞춘다
WHEN `NodeExpandVolume`이 오면, 노드 플러그인은 장치의 용량을 다시 읽은 뒤 파일 시스템 볼륨이면 파일 시스템을 늘려야 한다(SHALL).

#### Scenario: 파일 시스템 볼륨
- **WHEN** 마운트된 볼륨에 `NodeExpandVolume`을 부른다
- **THEN** 장치를 다시 훑고 파일 시스템을 늘린다

#### Scenario: 블록 볼륨을 늘린다
- **WHEN** 블록 볼륨에 `NodeExpandVolume`을 부른다
- **THEN** 장치를 다시 훑기만 하고 새 크기를 답한다

#### Scenario: 볼륨 경로가 없다
- **WHEN** `volume_path`가 없는 경로다
- **THEN** `NOT_FOUND`다

### Requirement: 노드 플러그인은 볼륨의 사용량과 닿지 않는 까닭을 알린다
WHEN CO가 볼륨의 사용량이나 상태를 물으면, 노드 플러그인은 사용량을 답하고 디스크나 마운트가 없으면 까닭과 함께 `INACCESSIBLE`을 알려야 한다(SHALL).

#### Scenario: 사용량
- **WHEN** 마운트된 볼륨에 `NodeGetVolumeStats`를 부른다
- **THEN** 바이트와 inode의 전체·남은·쓴 값을 답한다
- **AND** 블록 볼륨이면 전체 바이트만 답한다

#### Scenario: 닿지 않는 볼륨
- **WHEN** `NodeGetVolumeHealth`를 부를 때 디스크가 VM에 없다
- **THEN** `INACCESSIBLE`이고 까닭은 `DiskMissing`이다
- **AND** 링크가 다른 디스크를 가리키면 `WrongDevice`, 게시 폴더에 마운트가 없으면 `NotMounted`다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| CSI는 아는 매개변수와 한 노드 접근 방식만 받는다 | `k8s/pkg/csi/config.go::parseParams` `k8s/pkg/csi/controller.go::supportedCapability` `k8s/pkg/csi/controller.go::CreateVolume` | `k8s/pkg/csi/controller_test.go::TestParameters` `k8s/pkg/csi/controller_test.go::TestCapabilities` | 시험 |
| 볼륨 크기는 GiB로 올리고 줄이지 않는다 | `k8s/pkg/csi/controller.go::volumeSize` `k8s/pkg/csi/controller.go::ControllerExpandVolume` | `k8s/pkg/csi/controller_test.go::TestVolumeSize` `k8s/pkg/csi/devserver_test.go::TestPublishContextAndPublishedNodes` | 시험 |
| 만들기는 이름을 멱등 열쇠로 쓴다 | `k8s/internal/orbclient/resources.go::CreateVolume` `k8s/internal/orbclient/resources.go::CreateSnapshot` `k8s/pkg/csi/errors.go::Code` | `k8s/internal/orbclient/client_test.go::TestCreateVolumeIsIdempotentByName` `k8s/pkg/csi/controller_test.go::TestErrorCodes` | 시험 |
| CSI는 준비된 같은 풀의 출처에서만 볼륨을 복제한다 | `k8s/pkg/csi/controller.go::contentSource` `k8s/pkg/csi/controller.go::volumeSize` | — | 코드 |
| 볼륨의 토폴로지는 풀이 공유인지에 따른다 | `k8s/pkg/csi/controller.go::CreateVolume` `k8s/internal/orbclient/resources.go::IsShared` `k8s/pkg/csi/controller.go::GetCapacity` `k8s/internal/orbclient/resources.go::IsBlock` `k8s/pkg/csi/topology.go::volumeTopology` | `k8s/pkg/csi/controller_test.go::TestTopology` `k8s/internal/orbclient/client_test.go::TestPoolKinds` | 시험 (실기 미확인) |
| CSI가 만든 볼륨은 그 클러스터의 것으로 표시하고 그것만 보인다 | `k8s/pkg/csi/controller.go::CreateVolume` `k8s/pkg/csi/controller.go::ListVolumes` `k8s/pkg/csi/controller.go::ListSnapshots` | `k8s/pkg/csi/devserver_test.go::TestPublishContextAndPublishedNodes` `k8s/pkg/csi/devserver_test.go::TestDeletingOutsideTheFenceIsPermissionDenied` | 시험 |
| CSI는 디스크 하나씩 붙이고 떼며 떼기는 되풀이할 수 있다 | `k8s/pkg/csi/controller.go::ControllerPublishVolume` `k8s/pkg/csi/controller.go::ControllerUnpublishVolume` `k8s/internal/orbclient/resources.go::AttachDisk` `k8s/internal/orbclient/resources.go::DetachDisk` | `k8s/pkg/csi/devserver_test.go::TestPublishContextAndPublishedNodes` | 시험 |
| 서버의 거절은 CO가 다시 할지 알 수 있는 코드로 옮긴다 | `k8s/pkg/csi/errors.go::Code` `k8s/pkg/csi/errors.go::Status` | `k8s/pkg/csi/controller_test.go::TestErrorCodes` `k8s/pkg/csi/devserver_test.go::TestDeletingOutsideTheFenceIsPermissionDenied` | 시험 |
| CSI 노드 플러그인은 Orbivisor 자격 없이 DMI에서 노드를 안다 | `k8s/pkg/csi/node.go::NewNode` `k8s/pkg/csi/node.go::NodeGetInfo` `k8s/pkg/csi/dmi.go::ProductUUID` `k8s/charts/orbivisor-csi/templates/node.yaml` `k8s/charts/orbivisor-csi/templates/storageclass.yaml` | `k8s/charts/csi_chart_test.go::TestCSIChart` `k8s/pkg/csi/node_test.go::TestNodeGetInfoAndCapabilities` `k8s/pkg/csi/dmi_test.go::TestSysDMI` | 시험 |
| 노드 플러그인은 신원이 같은 디스크만 쓴다 | `k8s/pkg/csi/device.go::Find` `k8s/pkg/csi/device.go::Lookup` `k8s/pkg/csi/device.go::checkIdentity` | `k8s/pkg/csi/device_test.go::TestSysDevicesRefuseAnotherDisk` `k8s/pkg/csi/device_test.go::TestSysDevicesFindWaitsAndRescans` `k8s/pkg/csi/node_test.go::TestNodeErrors` | 시험 |
| 노드 플러그인은 빈 디스크에만 파일 시스템을 만든다 | `k8s/pkg/csi/node.go::NodeStageVolume` `k8s/pkg/csi/node.go::NodePublishVolume` `k8s/pkg/csi/node.go::publishBlock` | `k8s/pkg/csi/node_test.go::TestNodeMountVolumeLifecycle` `k8s/pkg/csi/node_test.go::TestNodeBlockVolume` `k8s/pkg/csi/node_test.go::TestNodeErrors` `k8s/pkg/csi/mount_linux_test.go::TestFormatOnlyAnEmptyDisk` | 시험 |
| 노드 플러그인은 볼륨마다 한 작업씩 하고 단일 쓰기를 지킨다 | `k8s/pkg/csi/node.go::lock` `k8s/pkg/csi/node.go::checkSingleWriter` | `k8s/pkg/csi/node_test.go::TestNodeSingleWriter` `k8s/pkg/csi/node_test.go::TestNodeErrors` | 시험 |
| 노드 플러그인은 늘어난 디스크에 파일 시스템을 맞춘다 | `k8s/pkg/csi/node.go::NodeExpandVolume` | `k8s/pkg/csi/node_test.go::TestNodeMountVolumeLifecycle` `k8s/pkg/csi/node_test.go::TestNodeBlockVolume` `k8s/pkg/csi/node_test.go::TestNodeErrors` | 시험 |
| 노드 플러그인은 볼륨의 사용량과 닿지 않는 까닭을 알린다 | `k8s/pkg/csi/node.go::NodeGetVolumeStats` `k8s/pkg/csi/node.go::NodeGetVolumeHealth` | `k8s/pkg/csi/node_test.go::TestNodeMountVolumeLifecycle` `k8s/pkg/csi/node_test.go::TestNodeBlockVolume` `k8s/pkg/csi/node_test.go::TestNodeVolumeHealth` | 시험 |

## 확인 메모

- **419a61f6 대조** — `TestPoolKinds`가 CephFS의 공유·블록 여부를 직접 본다. CSI 제어기와 토폴로지 시험은 별도이며 실제 Kubernetes에서 CephFS 볼륨을 붙이지 않았다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-05-kubernetes-design.md` 8절과 계획 88의 88-6(컨트롤러)·88-7(노드 플러그인과 차트)이 드라이버를 만들었다.
    2026-12-26에 `kubernetes`에서 나눴다.
- **실기 확인**: 계획 88의 "88-11 실험실 e2e"는 클러스터 서기, PVC 쓰기·늘리기·스냅샷·블록·다시 붙이기, 서비스 부하 분산기, 노드 늘리기·줄이기,
  울타리 403, 지우기를 aarch64 실험실에서 NFS 풀로 한 번 통과했다고 적었다. 같은 절이 확인하지 않았다고 적은 것:
  - 노드 로컬 풀과 RBD·LVM·ZFS 풀. 토폴로지 요구사항에 `(실기 미확인)`을 붙였다.
  - x86, 실행 중 가운데 떼기.
- **문서와 코드의 차이**:
  - `docs/guide/kubernetes.md` "섞인 판" — 기능이 빠지면 CSI의 RPC는 `UNAVAILABLE`이다 — RPC마다 기능을 따로 보지 않아, 서버가 409
    `cluster_upgrading`으로 막은 것만 그렇다(`k8s/pkg/csi/identity.go::Probe`, `k8s/pkg/csi/errors.go::Code`).
  - 디스크 붙이기·스냅샷 쪽 설계와의 차이는 D-34, D-35, D-185, D-186, D-190~D-192다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 접근 방식: "디스크 형식의 기본값", "능력을 묻기만 한다".
  - 볼륨 크기: "지금보다 작은 크기를 요청한다"의 `limit_bytes`가 없을 때의 성공.
  - 한 작업씩: 사용량·상태 조회가 작업 중에도 답하는 것.
  - 토폴로지: "다른 region"의 `RESOURCE_EXHAUSTED`, "풀의 여유". 신원 확인: 기본 60초.
  - 붙이기·떼기: "노드를 주지 않고 뗀다", "다른 꼴로 이미 붙어 있다", VM이나 볼륨이 이미 없을 때의 떼기.
  - 목록: 스냅샷 목록(`ListSnapshots`)에서 다른 클러스터의 것을 빼는 것.
  - 이름 멱등: "앞서 실패한 스냅샷". 차트: `storageClass.pool`이 없을 때.
- **다루지 않는 것**:
  - 자격을 만드는 `k8s credentials create`, CSI 사용자의 권한(`k8s-csi-vms`·`k8s-allocate`)과 울타리 토큰, Secret `orbivisor-csi` — `kubernetes`. 토큰의 범위·만료·울타리
    규칙 — `api-tokens`.
  - 서버 CA의 지문 확인, 쿠버네티스 이름을 볼륨 이름으로 바꾸는 규칙, 볼륨 id에서 serial과 WWN을 뽑는 규칙 — `kubernetes`.
  - 기능 확인(Probe의 `FAILED_PRECONDITION`, `volume-snapshots`가 빠진 클러스터에서 스냅샷과 복제의 `UNAVAILABLE`) — `kubernetes`.
  - 머신을 지울 때 PV 볼륨을 떼기만 하고 남기는 것, PV를 클러스터마다 세어 보이는 웹 화면 — `kubernetes`.
  - 디스크 붙이기·떼기 끝점, serial·WWN, virtio-scsi — `vm-disks`. 볼륨 스냅샷과 출처에서 만들기 — `volume-snapshots`.
  - 볼륨 만들기·늘리기·지우기 — `volumes`. 풀의 종류와 여유 — `storage-pools`.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 단일 쓰기 블록 볼륨을 둘째 대상에도 게시한다. 지금 동작 — 블록 볼륨은 단일 쓰기 확인보다 먼저 갈라진다. 의심하는 까닭 — 같은 접근 방식의
    파일 시스템 볼륨은 거절한다. `k8s/pkg/csi/node.go::NodePublishVolume`, `k8s/pkg/csi/node.go::publishBlock`.
  - 의문: CSI 컨트롤러와 CCM은 자격을 시작할 때 한 번만 읽는다(`k8s/pkg/ccm/cloud.go::Register`, `k8s/pkg/csi/config.go::LoadConfig`). `--rotate` 뒤 파드를 다시
    시작해야 하는지 안내서에 말이 없다.
