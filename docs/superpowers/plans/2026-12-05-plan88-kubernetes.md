<!-- 상태: 설계·계획 작성(2026-12-05, 가지 feat/plan88-k8s) — 구현 전. 주인 물음 9개는 권고안으로 진행(설계 §18) -->
# Orbivisor 계획 88: 쿠버네티스 연동 — CSI 드라이버·클라우드 컨트롤러 매니저·Cluster API 공급자와 서버의 디스크 붙이기·볼륨 스냅샷·토큰 울타리 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Orbivisor VM 위 쿠버네티스 클러스터가 PVC를 Orbivisor 볼륨으로 만들고·붙이고·늘리고·스냅샷·복제하며(CSI `csi.orbivisor.io`), 노드 정체·주소·영역과
`type: LoadBalancer`를 Orbivisor 부하 분산기로 잇고(CCM), Cluster API로 템플릿에서 클러스터를 세우고 늘리고 줄이고 업그레이드한다(`infrastructure-orbivisor`, v1beta2 계약).
서버에는 디스크 serial·WWN과 virtio-scsi 버스, 볼륨 붙이기·떼기 끝점(가운데 떼기·멱등), 볼륨 스냅샷과 출처 있는 볼륨 만들기, cloud-init instance-id = VM id, 복제 레이블,
목록 레이블 거르기, 토큰 이름·만료·**레이블 울타리**, 새 권한 `vm.disk`, 자격 꾸러미 CLI를 더한다. 쿠버네티스 쪽은 같은 저장소 `k8s/` Go 모듈 하나. 웹은 읽기 전용 보기.
**설계:** `docs/superpowers/specs/2026-12-05-kubernetes-design.md`(§6 이름 표, §7 서버 더할 것, §15 시험, §18 주인 물음).
**선행:** 계획 54(핫플러그 배치), 57(cloud-init), 58(템플릿·링크드 클론), 62·83(폴더·권한·토큰 범위), 65~67(SDN·부하 분산), 73(`terraform/` Go·`orbivisor-devserver`·
CI `terraform` 작업), 79(데이터 형식·섞인 판), 85(화면 틀), 87(웹 메뉴 문 `menuGate`).

## 범위
| 포함 | 제외 |
|---|---|
| `DiskSpec.serial`·`wwn`, `DiskBus::Scsi`(virtio-scsi 컨트롤러·LUN 핫플러그), `VmSpec.scsi_controller`, 기능 `disk-ids` | RWX·공유 파일 시스템, 볼륨 줄이기, `ControllerModifyVolume`·볼륨 상태 RPC |
| `POST/DELETE /vms/{key}/disks`(멱등·가운데 떼기·`detach_timeout`), 권한 `vm.disk`, CLI `vm disk`, 기능 `disk-attach` | 서버 `Idempotency-Key` 머리(이름이 멱등 열쇠 — 설계 §7.8) |
| Kind `VolumeSnapshot`·`/volume-snapshots`, `POST /volumes {source}`(전체 복사), 기능 `volume-snapshots` | 링크드(얕은) 볼륨 복제, 다른 풀로 복제·스냅샷 |
| `CloudInit.instance_id`, `CloneRequest.{labels, description, scsi_controller}`, 목록 `?label=`, `user_data` 가림, 토큰 `name`·`expires_at`·`last_used_at`·`TokenScope.fence`, 경보 `token_expiring`, `orbivisorctl k8s credentials`, 기능 `k8s-integration` | CAPI가 스스로 토큰 만들기, 토큰 자동 갈기 |
| `k8s/` Go 모듈: `orbclient`·`naming`·`orbtest`, CSI(컨트롤러·노드)·CCM(InstancesV2·LoadBalancer)·CAPI(CRD 넷·조정 둘·clusterctl 꾸러미), Helm 차트 둘, 이미지 Dockerfile | CCM `Routes`, HTTP 건강 검사·IPv6 LB, L7 |
| 노드 이미지 안내(image-builder `qemu` → 템플릿)와 실험실 빠른 길 | 자체 Packer 빌더, Talos·Flatcar·Ignition |
| 웹 읽기 전용 `/kubernetes` + 상세 칩, 가이드 `docs/guide/kubernetes.md`, CI `k8s` 작업, 실험실 e2e, 탐침 수동 `k8s-kvm` | 레지스트리 게시(ghcr·Helm·clusterctl 목록), 웹 "클러스터 만들기" 마법사 |

## 단계 (이 차례로, 단계마다 리뷰 후 main에)
| 단계 | 내용 | 파일 | 시험 | 완료 기준 | 의존 |
|---|---|---|---|---|---|
| 88-1 | **디스크 serial·WWN·virtio-scsi**: `DiskSpec{serial?: 1~20자 [A-Za-z0-9._-], wwn?: u64(NAA-5)}`·`DiskBus::Scsi`(`scsi`)·`VmSpec.scsi_controller`(기본 거짓, `skip_serializing_if`), 검사(한 VM 안 겹침 400 `disk_id_conflict`, Sata는 WWN 없음), 기능 상수 `DISK_IDS = "disk-ids"`(FEATURES 끝)·`require_feature`. 명령줄: 컨트롤러 `virtio-scsi-pci,id=scsi0`(scsi 디스크가 있거나 `scsi_controller`), `scsi-hd,bus=scsi0.0,…,lun=N,serial=,wwn=`, virtio-blk `serial=` — 칸이 없으면 바이트 같음. `HotplugLayout.scsi_controller`(마이그레이션 대상 같은 배치), 도는 VM에서 `scsi_controller` 거짓 → 참은 보류. 드라이버 핫 붙이기에 `scsi-hd` 갈래(PCIe 포트를 먹지 않음 — LUN 자리 표). aarch64 `virt`에서 게스트 DMI `product_uuid` = VM id 확인(안 되면 `-smbios type=1,uuid=`). OpenAPI·`schema.d.ts`·`data-format.txt` 같은 번호 | `orbivisor-types/src/{vm,runtime,hotplug,node}.rs`, `orbivisor-qemu/src/cmdline.rs`, `orbivisor-driver/src/qemu.rs`, `orbivisor-api/src/vms.rs`, `orbivisord/src/data-format.txt`, `web/src/api/schema.d.ts` | 단위: serial·WWN 검사 표, 명령줄 고정물(칸 없음 = 지금 바이트, scsi 컨트롤러·LUN·serial·wwn, q35·virt), 배치 왕복, 보류 규칙. `qemu-it`(svc01·탐침): scsi VM에 LUN 핫 붙이기 → 게스트 `/dev/disk/by-id/wwn-0x…`·`product_uuid`, 붙인 채 라이브 마이그레이션 | 칸을 쓰지 않는 VM은 명령줄·Raft 바이트가 그대로이고, scsi VM은 PCIe 포트 없이 LUN을 핫 붙임 | — |
| 88-2 | **볼륨 붙이기·떼기 끝점**: `POST /vms/{key}/disks {volume, bus?, serial?, wwn?, read_only?}`(서버가 serial·WWN을 설계 §6 규칙으로 채움, 도는 VM이면 `vm-hotplug` Task·머리 `orbivisor-task`, 꺼진 VM은 스펙만, 답 `{disk, task?}`), `DELETE /vms/{key}/disks/{volume}`(**가운데 떼기** — 핫 자리·LUN은 차례 무관, 켤 때 virtio-blk는 409 `vm_running`), 멱등(같은 VM·같은 볼륨 200 + 진행 중 Task id, 떼기 없음 204, 다른 VM 409 `volume_in_use{vm}`), virtio-blk 떼기 `device_deleted` 30초 → `detach_timeout` + 스펙 되돌림. 권한 `vm.disk`(Privilege 31번째, `operator`에 넣음, 경로표 — `vm.disk` 또는 `vm.config` + 풀 `storage.allocate`). 기능 `disk-attach`. CLI `orbivisorctl vm disk attach\|detach`. 감사·설정 이력·계량 사건(계획 87 C 길에 "붙이기 끝점" 한 줄) | `orbivisor-types/src/{authz,node}.rs`, `orbivisor-api/src/{vms,authz_routes,lib}.rs`, `orbivisor-api/src/tasks/hotplug.rs`, `orbivisor-driver/src/qemu.rs`, `orbivisorctl/src/vm.rs`, `web/src/api/schema.d.ts` | API(FakeStorage): 붙이기·떼기 꺼진/도는 VM, 멱등 셋, 가운데 떼기(셋 붙이고 둘째 떼기), 409 넷, `vm.disk`만 가진 범위 토큰은 되고 `PUT /vms`는 403, 섞인 판 409, 계량 사건 하나. `qemu-it`: scsi LUN 셋 붙이고 가운데 떼기, virtio-blk 떼기 시간 넘김 흉내 | CSI attacher가 부를 끝점이 멱등이고 차례 없이 뗌, 권한이 디스크만 | 88-1 |
| 88-3 | **볼륨 스냅샷·출처 볼륨**: Kind `VolumeSnapshot{spec{volume}, status{state, size_bytes, created_at, error}}`(풀 폴더 따름, `Kind::ALL`·경로표·watch·가림 없음), `POST/GET/DELETE /volume-snapshots`(Task `volume-snapshot`·`volume-snapshot-delete`), 태그 `vs-<id>`(VM 스냅샷 목록·블록 스냅샷 정리가 건드리지 않음), 도는 VM의 qcow2는 QMP `blockdev-snapshot-internal-sync`, 안 되는 풀 400 `snapshot_unsupported`. `POST /volumes {source: {snapshot}\|{volume}}` → 같은 풀 전체 복사(RBD clone+flatten·ZFS send/recv·LVM-thin 스냅샷 복사·qcow2 convert), 크기 ≥ 출처, 다른 풀 400. 볼륨 지우기 409 `volume_has_snapshots`. 기능 `volume-snapshots`. CLI `volume snapshot create\|list\|delete`, `volume create --from-snapshot\|--from-volume`. 선언형·Terraform은 다루지 않음(쿠버네티스 몫 — 문서) | `orbivisor-types/src/{storage,resource,task,node}.rs`, `orbivisor-api/src/{volumes,volume_snapshots,lib,authz_routes}.rs`, `orbivisor-api/src/{tasks,tasks/volume_snapshot}.rs`, `orbivisor-driver/src/storage/*.rs`, `orbivisorctl/src/volume.rs`, `orbivisord/src/data-format.txt` | 단위: 태그 이름 공간·VM 스냅샷 목록에 안 나옴. API(FakeStorage): 만들기·지우기·출처 둘·크기 작음 400·다른 풀 400·`volume_has_snapshots`·권한(풀). 저장소 시험(svc01 `storage-dir`·`storage-api`): dir qcow2·LVM-thin·ZFS 스냅샷 → 새 볼륨 내용 같음(해시), 도는 VM qcow2 스냅샷 | CSI 스냅샷·복제가 기댈 볼륨 단위 API가 풀마다 되거나 분명히 거절 | 88-1 (88-2와 나란히 가능) |
| 88-4 | **쿠버네티스 연동 바탕**: `CloudInit.instance_id: content\|vm`, `CloneRequest.{labels, description, scsi_controller}`(복제 디스크에도 `k8s.orbivisor.io/cluster`), 목록 `?label=k=v`(VM·볼륨·볼륨 스냅샷·LB), `user_data` 가림(보기·watch·감사·이력·export·AI 도구), 토큰 `name`·`expires_at`(401 `token_expired`, 리더 정리)·`last_used_at`, **`TokenScope.fence`**(만들 때 레이블 붙임·바꾸기/지우기/붙이기/켜기는 울타리 안만·붙이기는 VM과 볼륨 둘 다·울타리 레이블 지우기 거절 → 403 `fence_violation`), 경보 조건 `token_expiring`(30일), `orbivisorctl k8s credentials create <클러스터>`(폴더·사용자 셋·grant·범위 울타리 토큰·Secret YAML 셋, `--rotate`·`--expires`), 기능 `k8s-integration`. 웹 토큰 화면 열 셋(이름·만료·마지막 사용) + 울타리 표시 | `orbivisor-types/src/{cloud_init,auth,authz,alert,node}.rs`, `orbivisor-api/src/{auth,authz/*,users,snapshots,resources,vms,volumes,load_balancers,alerts}.rs`, `orbivisor-api/src/tasks/clone.rs`, `orbivisorctl/src/k8s.rs`, `web/src/accounts/TokensPage.tsx`, `web/src/i18n/*` | 단위: 울타리 판정 표(종류 넷 × 만들기·바꾸기·지우기·붙이기·켜기·레이블 지우기), instance-id meta-data 고정물, 만료. API: 울타리 행렬(A 토큰으로 B 볼륨 지우기·B VM 붙이기 403, 울타리 레이블을 다른 값으로 만들기 403), 복제 레이블·디스크 레이블, `?label=`, 가림 왕복, 만료 401·정리, 섞인 판에서 울타리 토큰 만들기 409. CLI 스냅숏(`k8s credentials` YAML — 비밀 자리 가짜). vitest 토큰 열 | 클러스터마다 토큰 셋이 서버 쪽 울타리로 갈리고 CAPI·CSI가 쓸 cloud-init·복제 칸이 있음 | 88-2 |
| 88-5 | **`k8s/` Go 바탕**: 모듈 `github.com/gaiger777/opLite/k8s`(go·toolchain = `terraform/`), `k8s/versions.env`(k8s 라이브러리·controller-runtime·CAPI v1.14.x·사이드카·csi-test v5.6.0·kind 판 핀), `internal/orbclient`(Bearer·CA 지문·`Orbivisor-Client: orbivisor-{csi,ccm,capi}/<판>`·Task 기다리기(컨텍스트)·오류 코드 타입·409 이름 충돌 → 읽어 맞춤·레이블 거르기 목록·쪽 나눔·`GET /cluster` 판·기능 확인), `internal/naming`(설계 §6 표 전부 — providerID·serial·WWN·이름 줄이기), `internal/orbtest`(`orbivisor-devserver`를 자식으로, 울타리 토큰 셋 만드는 도우미), 스키마 맞춤 시험(손님이 쓰는 끝점·칸이 OpenAPI에 있나), Dockerfile(distroless static, amd64·arm64), CI 작업 `k8s`(setup-go, `go vet`·`gofmt`·`staticcheck`·`govulncheck`·`go mod verify`, devserver·OpenAPI는 cargo로) | `k8s/{go.mod,go.sum,versions.env,Dockerfile,Makefile}`, `k8s/internal/{orbclient,naming,orbtest}/*`, `.github/workflows/ci.yml`, `crates/orbivisord/src/bin/orbivisor-devserver.rs`(기능 넷·SDN 그대로) | Go 단위: naming 표(이름 줄이기·WWN 첫 니블 5·serial 20자), 손님 오류 대응·Task 기다리기·409 맞춤, devserver 대고 볼륨 만들기·붙이기·울타리 403. 스키마 맞춤 | 세 구성 요소가 함께 쓸 손님·이름·시험 바탕이 CI에서 돎 | 88-4 |
| 88-6 | **CSI 컨트롤러**: `cmd/orbivisor-csi --mode=controller`, `pkg/csi` Identity·Controller(설계 §8.2 표 — Create(이름 멱등·`ALREADY_EXISTS`·출처)·Delete·Publish/Unpublish(`/vms/{node}/disks`, `publish_context{wwn, serial, bus}`)·Validate·Expand(`node_expansion_required`)·스냅샷 셋·ListVolumes(레이블·published nodes)·GetCapacity·ControllerGetVolume·VOLUME_CONDITION), StorageClass 매개변수(`pool`·`fsType`·`format`·`bus`), 토폴로지(region·로컬 풀이면 node), 오류 → gRPC 코드 표, 볼륨 레이블(`csi.orbivisor.io/pvc`·`pv` — `--extra-create-metadata`), 설정 파일(Secret `config.yaml`) | `k8s/cmd/orbivisor-csi/*`, `k8s/pkg/csi/{identity,controller,topology,errors,config}.go` | Go 단위: 오류 표·매개변수·토폴로지·크기 올림. **csi-sanity 컨트롤러 몫**(devserver, 스냅샷·늘리기·복제·멱등·ListVolumes 쪽 나눔), 울타리 밖 볼륨 지우기 `PERMISSION_DENIED`, 섞인 판(devserver 기능 끔) `UNAVAILABLE` | csi-sanity 컨트롤러 시험 통과 | 88-5 (88-3 끝점) |
| 88-7 | **CSI 노드·차트**: `--mode=node` — `NodeGetInfo`(DMI `product_uuid`, `max_volumes_per_node` 32, 토폴로지 설정), Stage(WWN·serial로 `/dev/disk/by-id` 기다림·scsi host 다시 훑기·wwid 다시 확인·`SafeFormatAndMount` ext4/xfs·블록), Publish(bind·블록 장치 bind), Unpublish/Unstage(없으면 성공), Expand(`resize2fs`·`xfs_growfs`), VolumeStats(statfs·inode·`abnormal`). 장치 찾기·DMI 읽기·마운트를 갈아 끼울 틀(시험용 가짜). Helm `charts/orbivisor-csi`(컨트롤러 Deployment 복제 2 + 사이드카 핀, 노드 DaemonSet, `CSIDriver`, RBAC, StorageClass 예 — 공유 풀, 스냅샷 클래스, 스냅샷 CRD 선택 설치) | `k8s/pkg/csi/{node,device,mount,dmi}.go`, `k8s/charts/orbivisor-csi/*` | Go 단위: 장치 찾기(가짜 `/dev/disk/by-id`·`/sys`), wwid 다른 장치 거절, 비었을 때만 mkfs. **csi-sanity 전체**(노드는 가짜 마운터·가짜 장치), `helm lint`·`helm template` 고정물(사이드카 판이 `versions.env`와 같음) | csi-sanity 전체 통과, 차트가 설치 가능한 꼴 | 88-6 |
| 88-8 | **CCM**: `cmd/orbivisor-ccm`(`k8s.io/cloud-provider` 앱, 공급자 이름 `orbivisor`), InstancesV2(Exists·Shutdown·Metadata — providerID·instance-type·주소(SDN `ips` → 게스트 에이전트 30초 기억 → 유동 IP ExternalIP)·zone(노드 레이블 `zone` → 노드 이름)·region·`node.orbivisor.io/host`), LoadBalancer(이름 규칙·리스너 = 서비스 포트·멤버 = 준비된 노드 VM의 `lbNetwork` NIC·nodePort·TCP 건강 검사·`ClientIP` 친화·주석 `lb.orbivisor.io/{external-network,vip,external-ip,node-selector}`·`Local` 정책 = 엔드포인트 노드만·상한 64/16 오류 사건·서비스 UID 확인 지우기·`LoadBalancerClass`), 설정(`lbNetwork`·기본 바깥 네트워크·클래스), Helm `charts/orbivisor-ccm` | `k8s/cmd/orbivisor-ccm/*`, `k8s/pkg/ccm/{cloud,instances,loadbalancer,addresses,config}.go`, `k8s/charts/orbivisor-ccm/*` | Go 단위: 주소 고르기·instance-type·LB 셈(Local·상한·주석). devserver(SDN 세운 것처럼): InstancesV2 셋(지운 VM 거짓·끈 VM shutdown), LB 만들기 → 바꾸기(노드 늘림·포트 바꿈) → 지우기, 이름 같은 남의 LB 안 지움, 울타리 밖 VM 무시. `helm lint` | 노드 정체·LB가 Orbivisor 객체로 맞물림(devserver) | 88-5 (88-6·88-7과 나란히 가능) |
| 88-9 | **CAPI 공급자**: `api/v1alpha1`(OrbivisorCluster·Machine·MachineTemplate·ClusterTemplate, 기본값·검증 웹훅, CRD 레이블 `cluster.x-k8s.io/v1beta2`), `internal/controller` — Cluster 조정(자격·판 확인 `OrbivisorTooOld`·폴더·끝점 LB `k8s-<클러스터>-apiserver` 또는 kube-vip·`failureDomains` 목록·지우기), Machine 조정(부트스트랩 비밀 기다림·이름 이어받기 확인 `NameConflict`·`/vms/{template}/clone`(linked·labels·`scsi_controller`·`cloud_init{hostname, instance_id: vm, user_data}`)·Task를 status에 두고 다시 큐·배치 규칙(영역 should-run-on·제어부 흩기)·켜기·providerID·주소·LB 멤버·지우기(PV 디스크는 떼기만)), 브리지 IP `ipPoolRef` → `IPAddressClaim`, clusterctl 꾸러미 `k8s/templates/`(`metadata.yaml`·`infrastructure-components.yaml`·`cluster-template{,-kube-vip,-crs}.yaml`) | `k8s/api/v1alpha1/*`, `k8s/internal/controller/{cluster,machine,placement,ipam}.go`, `k8s/cmd/orbivisor-capi/*`, `k8s/config/*`, `k8s/templates/*` | Go 단위: 기본값·검증, 이름 규칙. **envtest + devserver**: 클러스터 → LB·장애 영역·provisioned, Machine → 부트스트랩 전엔 아무것도 안 함 → 복제·켜짐·providerID·주소, 이름 충돌 조건, Machine 지우기 → VM 지움·CSI PV 디스크(레이블) 남김, 옛 서버(기능 없음) 조건. `clusterctl generate cluster --from` 꾸러미 고정물·`kubectl kustomize` | Machine 하나가 devserver 위 VM 하나로 서고 지워지며 꾸러미가 clusterctl 꼴 | 88-5 (88-4 칸) |
| 88-10 | **노드 이미지·웹 보기**: `k8s/images/README.md`(image-builder `qemu` amd64·arm64 → `orbivisorctl volume download --template` → 템플릿 칸(`guest_agent`·`scsi_controller`), 판 묶음), 실험실용 `cluster-template-lab.yaml`(클라우드 이미지 + `preKubeadmCommands` 설치). 웹 `/kubernetes`(T1 — 레이블 `k8s.orbivisor.io/cluster`로 묶은 클러스터 표: 제어부·작업 VM·켜짐·PV 수·합 크기·LB 수·폴더) + 넓은 서랍(T2 — VM·PV·LB 표, 지우기 안내), VM·볼륨·LB 상세 칩 "쿠버네티스가 관리 — <클러스터>"와 지우기 확인 경고, 메뉴 문(레이블 있는 VM이 있을 때만 — 기존 VM 목록 캐시), 팔레트 낱말, i18n ko/en, 휴대폰 카드 | `k8s/images/*`, `k8s/templates/cluster-template-lab.yaml`, `web/src/kubernetes/*`, `web/src/layout/{nav,menuGate}.ts`, `web/src/{vms,storage,lb}/*`(칩), `web/src/i18n/*` | vitest: 레이블 묶기(클러스터·역할·PV 합), 메뉴 문(없으면 숨김), 칩·지우기 경고, 서랍 표, 빈 상태, 옛 서버. 스크린샷 1440·390 넘침 0·axe 0 | 운영자가 Orbivisor 화면에서 k8s 클러스터별 VM·PV·LB를 봄 | 88-4 (88-9 레이블 이름) |
| 88-11 | **마무리**: 실험실 e2e(`k8s/test/e2e`, 빌드 태그 `e2e` — 설계 §15.1: svc01 kind 관리 클러스터 → `clusterctl init` → 작업 클러스터 제어부 1 + 작업 1(arm64 TCG, 한도 60분) → CSI·CCM 설치 → PVC 쓰기·읽기·온라인 늘리기·스냅샷·스냅샷에서 PVC·블록 PVC·다른 노드에 다시 붙이기 → LB 서비스 curl → MachineDeployment 1 → 2 → 1 → 클러스터 지우기 → 레이블 VM·LB 0, 울타리 403), GitHub 탐침 수동 작업 `k8s-kvm`(x86 KVM, 같은 스위트), 문서(`docs/guide/kubernetes.md` — 그림·자격 꾸러미·CSI StorageClass·스냅샷·CCM LB 주석·CAPI 템플릿·이미지·판 표·한계·Proxmox·vSphere와 견줌, `docs/guide/access.md` `vm.disk`·울타리, `docs/architecture.md` §에 쿠버네티스 줄·Kind·기능 넷, 용어집, `docs/index.md` 진행 줄), `data-format.txt` 판단 주석, 계획 실행 기록, main CI·svc01 일반 시험 | `k8s/test/e2e/*`, `.github/workflows/ci.yml`(`linux-kvm` 옆 `k8s-kvm` — `ci-probe/**` 가지에서만·수동), `docs/guide/{kubernetes,access,glossary}.md`, `docs/architecture.md`, `docs/index.md`, `crates/orbivisord/src/data-format.txt` | e2e(실험실 한 번·탐침 수동)·svc01 일반 시험·CI `k8s`·`terraform`(devserver 바뀜이 깨지 않음) | 아래 완료 기준 모두 | 88-1~88-10 |

## 서버 몫 요약
- **타입**: `DiskSpec.{serial, wwn}`, `DiskBus::Scsi`, `VmSpec.scsi_controller`, `HotplugLayout.scsi_controller`, Kind `VolumeSnapshot`, `CloudInit.instance_id`,
  `ApiTokenSpec.{name, expires_at}`·status `last_used_at`, `TokenScope.fence`, 권한 `vm.disk`, 경보 조건 `token_expiring`, 기능 `disk-ids`·`disk-attach`·`volume-snapshots`·`k8s-integration`.
- **새 끝점**: `POST /vms/{key}/disks`, `DELETE /vms/{key}/disks/{volume}`, `POST/GET/DELETE /volume-snapshots`, `POST /volumes {source}`, 목록 `?label=`.
  **바뀜**: `CloneRequest.{labels, description, scsi_controller}`, `user_data` 가림, 토큰 만들기 칸. **CLI**: `vm disk`, `volume snapshot`, `volume create --from-*`, `k8s credentials`.
- **Go(`k8s/`)**: `orbivisor-csi`(controller·node), `orbivisor-ccm`, `orbivisor-capi` + 차트 둘 + clusterctl 꾸러미.

## 첫 화면 묶음 예산
- 계획 87 끝 값보다 늘지 않는다(메뉴 항목 하나·칩 문구만 첫 묶음, `/kubernetes`는 늦게 받는 조각).

## 완료 기준 (계획 88)
- [ ] 새 칸을 쓰지 않는 VM은 QEMU 명령줄·Raft 바이트·OpenAPI 기존 칸이 계획 88 전과 같음(고정물)
- [ ] scsi VM에 LUN을 PCIe 포트 없이 핫 붙이고 가운데에서 떼며, 게스트가 `/dev/disk/by-id/wwn-0x…`로 찾고 DMI `product_uuid` = VM id(x86·aarch64)
- [ ] 붙이기·떼기 끝점이 멱등이고 `vm.disk`만 가진 토큰으로 되며 `PUT /vms`는 403
- [ ] 볼륨 스냅샷·스냅샷/볼륨에서 새 볼륨이 dir qcow2·LVM-thin·ZFS·RBD에서 내용이 같고, 안 되는 풀은 `snapshot_unsupported`
- [x] 레이블 울타리: 클러스터 A의 토큰으로 B의 볼륨·VM·LB를 바꾸거나 지우거나 붙일 수 없음(API·e2e) — API 시험 `k8s_fence.rs`(88-4), 실험실 e2e(A의 CSI 토큰으로 B 볼륨 지우기·붙이기 403)
- [x] csi-sanity v5.6 전체 통과(devserver), envtest CAPI·CCM 시험 통과, CI `k8s` 작업(vet·staticcheck·govulncheck·mod verify) — 이 Mac `make -C k8s fmt vet lint vuln charts test-devserver`(88-11). GitHub의 CI `k8s` 작업은 main에 합친 뒤 볼 것
- [x] 실험실(또는 탐침 `k8s-kvm`)에서 clusterctl로 작업 클러스터가 서고 PVC 쓰기·늘리기·스냅샷·복원·블록·다시 붙이기·LB 서비스·늘리기/줄이기·지우기가 됨, 남는 VM·LB 0 — 실험실(svc01·svc02 aarch64 TCG) 한 번 통과 32분(아래). 탐침 `k8s-kvm`은 돌리지 않음
- [ ] CSI 노드 플러그인에 Orbivisor 자격이 없음, 부트스트랩 `user_data`가 보기·watch·감사·이력·export에서 가려짐
- [ ] 섞인 판에서 새 끝점·울타리 토큰 만들기가 409 `cluster_upgrading`, Go 구성 요소가 옛 서버에서 분명한 오류
- [x] 웹 `/kubernetes`·칩 — 폭 1440·390 × ko/en 넘침 0, axe 0 (88-10 웹 — 가짜 API 스크린샷 34장)
- [ ] 이 Mac(fmt·clippy·Rust·웹·Go)·svc01 일반 시험·GitHub 탐침, main CI, 첫 화면 묶음 예산

## 알고 받아들인 제한 (설계 §16)
- RWX 없음 — NFS 풀이면 상류 `csi-driver-nfs` 안내.
- 로컬 풀 PV는 VM이 그 노드에 고정될 때만(배치 규칙 + HA 끔). 기본 예·문서는 공유 풀.
- 영역이 바뀌는 VM 옮김에서 노드 `topology.kubernetes.io/zone` 레이블이 낡을 수 있음(공유 풀 PV에는 영향 없음).
- Orbivisor LB는 IPv4·TCP/UDP·멤버 64·리스너 16 — `Local` 정책은 엔드포인트 노드만 멤버로, 큰 클러스터는 다른 `LoadBalancerClass`와 함께.
- 부트스트랩 비밀은 VM 스펙에 남음(가림 + kubeadm 토큰 TTL).
- 로컬 풀의 `GetCapacity`는 근사.
- aarch64 TCG 실험실의 e2e는 느림(클러스터 서기 수십 분) — 전체는 탐침 `k8s-kvm`에서.
- 레지스트리 게시(이미지·차트·clusterctl 목록)는 하지 않음.

## 주인 물음 (설계 §18 — 답이 없으면 권고안으로 진행)
1. 자리·언어: 같은 저장소 `k8s/` Go 모듈 하나
2. 기본 디스크 버스: virtio-scsi LUN(노드당 32)
3. 로컬 풀: 고정 VM 선택(기본은 공유 풀)
4. 레이블 울타리: 더함
5. 새 권한 `vm.disk`: 더함(operator에 넣음)
6. e2e: 실험실 한 번 + 탐침 수동 `k8s-kvm`(약 30분)
7. 게시: CI는 만들기만, 게시는 주인이 때를 정함
8. 웹: 읽기 전용 `/kubernetes`
9. CAPI 기본 끝점: SDN이면 Orbivisor LB, 브리지면 kube-vip

## 함께 할 수 있는 것
- 88-2와 88-3은 88-1 뒤 나란히(따로 작업 트리, 차례로 cherry-pick — `FEATURES`·경로표 충돌은 끝에 붙이기라 작음).
- 88-6·88-7(CSI)과 88-8(CCM)·88-9(CAPI)는 88-5 뒤 나란히. 88-10 웹은 88-4 뒤 언제든(msw 흉내로 시작 가능).
- 88-11은 마지막.

## 실행 후 기록

### 단계 (2026-12-05, 가지 `feat/plan88-k8s`)

| 단계 | 커밋 | 한 것 |
|---|---|---|
| 88-1 | 33bb1bcb + 리뷰 1(이 기록의 커밋) | `DiskSpec.serial·wwn`·`DiskBus::Scsi`·`VmSpec.scsi_controller`·검사(`disk_id_conflict`)·기능 `disk-ids`, 명령줄 `vscsi0`·`scsi-hd`·`serial=`·`wwn=`(칸 없으면 바이트 같음), `HotplugLayout.scsi_controller`·scsi LUN 핫 붙이기(포트 없이)·컨트롤러 보류, 드라이버 `scsi-hd` 갈래, OpenAPI·`schema.d.ts`·`data-format.txt` 같은 번호 1 |
| 88-2 | 81caa09d + 리뷰 1(이 기록의 커밋) | `POST`·`DELETE /vms/{key}/disks`(멱등, 서버가 serial·WWN 채움)·실행 중 가운데 떼기(`HotplugLayout.disk_slots`)·`DiskSpec.read_only`·권한 `vm.disk`(operator)·기능 `disk-attach`·CLI `vm disk attach\|detach`·계량 설계 C16·OpenAPI·`schema.d.ts`·`data-format.txt` 같은 번호 1 |
| 88-3 | 016dd160 + 리뷰 1(이 기록의 커밋) | Kind `VolumeSnapshot`·`POST/GET/DELETE /volume-snapshots`(Task `volume-snapshot`·`volume-snapshot-delete`, 태그 `vs-<id>`)·켜진 VM qcow2는 QMP로 디스크 하나·`POST /volumes {source}`(Task `volume-copy`)·`volume_has_snapshots`·로컬 디스크 마이그레이션 409·기능 `volume-snapshots`·CLI `volume snapshot`·`volume create --from-*`·devserver 스냅샷·OpenAPI·`schema.d.ts`·i18n(Task 이름)·`data-format.txt` 같은 번호 1·문서 `storage.md` |
| 88-4 | 91f61214 + 리뷰 1(이 기록의 커밋) | `CloudInit.instance_id`·`CloneRequest.{labels, description, scsi_controller}`(디스크 레이블)·목록 `?label=`·`user_data` 늘 가림(보기·watch·Task·이력·볼륨·export·감사·AI)·토큰 `expires_at`(401 `token_expired`, 리더 정리)·`last_used_at`·`TokenScope.fence`(403 `fence_violation`)·경보 `token_expiring`·`k8s credentials`·기능 `k8s-integration`·웹 토큰 열 셋 + 울타리·규칙 빌더·OpenAPI·`schema.d.ts`·`data-format.txt` 같은 번호 1·문서 `folders.md`·`vms.md` |
| 88-5 | c0f59f6f + 리뷰 1(이 기록의 커밋) | `k8s/` Go 모듈(go·toolchain = `terraform/`)·`versions.env` 핀·Makefile·Dockerfile(distroless static, `COMPONENT` 인자)·`internal/orbclient`(Bearer·CA 지문·`Orbivisor-Client`·오류 타입·Task 기다리기·이름 멱등·`?label=`·쪽 나눔·기능 확인)·`internal/naming`(§6 표)·`internal/orbtest`(devserver 자식·울타리 토큰 셋)·OpenAPI 맞춤 시험·서버 `GET /cluster/features`·devserver `--without-feature`·CI 작업 `k8s` |
| 88-6 | b8d7e8a7 + 리뷰 1 bc9d9c3a·f0107563(기록은 이 기록의 커밋) | `pkg/csi` identity(Probe = 기능 넷)·controller(만들기 이름 멱등·출처·지우기·붙이기/떼기 `publish_context{wwn, serial, bus}`·검사·늘리기·스냅샷 셋·목록 쪽 나눔·용량·볼륨 읽기)·토폴로지·오류 → gRPC 표·StorageClass 매개변수·설정 파일·gRPC 서버(unix/tcp)·`cmd/orbivisor-csi --mode=controller`·csi-sanity v5.6.0 컨트롤러 몫(devserver)·CI 이미지 빌드(amd64+arm64, 올리지 않음) |
| 88-7 | ddbcd34c + 리뷰 1 df0a3f2b(기록은 이 기록의 커밋) | `orbivisor-csi --mode=node`(NodeGetInfo DMI·32·토폴로지, Stage 장치 기다림·다시 훑기·wwid/serial 확인·`SafeFormatAndMount`·블록, Publish bind·블록 bind·단일 작성자, Unpublish/Unstage, Expand rescan + `resize2fs`/`xfs_growfs`, Stats statfs·inode, Health INACCESSIBLE)·갈아 끼울 틀 `Devices`·`DMI`·`Mounter`·csi-sanity v5.6.0 전체(devserver + 노드 가짜)·Helm `charts/orbivisor-csi` + 고정물 시험·노드 이미지 `orbivisor-csi-node`·CI helm·qemu |
| 88-8 | c62b6cf9·8d7acf47 + 리뷰 1 829d28f9(기록은 이 기록의 커밋) — 가지 `feat/plan88-ccm` | `cmd/orbivisor-ccm`(cloud-provider 앱, 공급자 `orbivisor`)·`pkg/ccm` InstancesV2(providerID·이름 — 클러스터 레이블 VM만, stopped·failed = shutdown, instance-type, 주소 SDN → 게스트 에이전트(MAC 맞춤·30초) → 유동 IP, zone·region·`node.orbivisor.io/host` + 5분 맞춤)·LoadBalancer(이름 규칙·리스너·멤버 `lbNetwork` NIC·nodePort·TCP 건강 검사·친화·주석 넷·Local = EndpointSlice 노드·상한 오류·UID 확인 지우기·남의 LB 안 건드림)·설정(Secret + `--orbivisor-settings`)·`orbclient/cloud.go`·차트 `charts/orbivisor-ccm`·`make charts`. 서버: LB NIC 멤버 = VM의 `vm.config` 또는 `network.config`, `k8s credentials` CCM grant(`--external-network`·`k8s-cluster-read`) |
| 88-10(웹) | eb770b16 + 리뷰 1(이 기록의 커밋) — 가지 `feat/plan88-web` | `/kubernetes`(레이블 `k8s.orbivisor.io/cluster`로 묶은 k8s 클러스터 표·넓은 서랍 VM·PV·LB 표·지우기 안내·빈 상태·옛 서버 안내·휴대폰 카드)·칩 "쿠버네티스가 관리 — <클러스터>"(VM 머리·LB 서랍·볼륨 줄)·지우기 확인 경고(VM·볼륨·LB·VM 일괄)·메뉴 문 `NavItem.vmLabel`(VM 목록 캐시)·팔레트 낱말·i18n ko/en·도움말. 이미지 README·`cluster-template-lab.yaml`은 Go 단계와 함께 |
| 88-9 | 731c5af6 + 리뷰 1 419290e0(기록은 이 기록의 커밋) — 가지 `feat/plan88-capi` | `api/v1alpha1`(OrbivisorCluster·Machine·MachineTemplate·ClusterTemplate, 계약 v1beta2, 기본값·검증 웹훅, CRD 레이블)·`internal/controller`(Cluster: 자격·기능 `OrbivisorTooOld`·폴더·끝점 LB 또는 kube-vip·장애 영역·지우기 / Machine: 부트스트랩 기다림·`NameConflict`·복제 Task·영역 노드·켜기·providerID·주소·LB 멤버·지우기(PV 떼기만, 복제 디스크 지움)·`ipPoolRef` → `IPAddressClaim`)·`cmd/orbivisor-capi`·`config/`(kustomize)·`templates/`(metadata·components·`cluster-template{,-kube-vip,-crs,-lab}`)·`orbivisorctl k8s credentials` CAPI `cluster.read`·Makefile `generate`·`release-manifests`·`envtest`·CI envtest·clusterctl |
| 88-11 | 7bc1dbe3·2400739e·846d49b2·a9a8caaa·788849cf·7e207f01 + 문서(이 기록의 커밋) | 실험실 e2e가 찾은 고침 셋(끝점 LB 폴더 `endpoint.loadBalancer.folder`·`ORBIVISOR_LB_FOLDER`, clusterctl이 받는 정식 이미지 이름, CAPI 토큰의 바깥 네트워크 `network.assign`)·`k8s/test/e2e`(빌드 태그 `e2e`)·`kvm-host.sh`·CI `k8s-kvm`(수동, `ci-probe/**`)·Makefile vet·lint에 e2e 태그·간헐 실패 `sweep_stops_leftover_helpers_and_removes_their_files` 고침·문서(`kubernetes.md` 새로·`k8s/images/README.md`·`access.md`·`folders.md`·`architecture.md`·용어집·`index.md`)·`data-format.txt` 판단 주석 |

### 88-1 — 설계와 달라진 점
- **컨트롤러 id는 `vscsi0`**(버스 `vscsi0.0`): virt의 CD-ROM·씨앗 컨트롤러가 이미 `scsi0`(`virtio-scsi-pci,id=scsi0`, 맨 뒤)라 겹치지 않게 따로 두고
  디스크 앞에 단다(CD 쪽 PCI 주소가 그대로). 계획·설계의 `scsi0`은 이 이름으로 읽는다.
- **WWN의 JSON은 `"0x5…"` 16진 문자열**(`Wwn(u64)` 새 형식): u64 숫자는 자바스크립트(웹·Terraform JSON)가 2⁵³ 위에서 정밀도를 잃는다. 받을 때 `0x` 없이·대문자도
  받고 숫자는 400. QEMU에는 숫자(`wwn=0x…`, QMP는 정수)로 넘긴다.
- 실행 중 붙인 scsi 디스크의 `disk_ports` 자리는 `NO_PORT`(255) — 포트 표가 디스크 순번과 나란한 꼴을 그대로 쓴다. `ports`(8)보다 커 빈 포트 셈에 들지 않는다.
- **aarch64 DMI**: 이 Mac(QEMU 11.1, `virt` + HVF + `edk2-aarch64-code.fd`, `-uuid 0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b`)에서 UEFI 셸 `smbiosview -t 1`이
  Type 1 UUID 바이트 `B2 A1 93 01 D4 C3 5F 7E 8A 9B 0C 1D 2E 3F 4A 5B` — 그 UUID의 SMBIOS 리틀엔디언 꼴 그대로다. QEMU `virt`는 `-uuid`를 펌웨어 SMBIOS 표에
  넘기므로 게스트 `/sys/class/dmi/id/product_uuid` = VM id이고 **`-smbios type=1,uuid=`는 달지 않는다**(명령줄 그대로).
- `qemu-it`은 게스트 없이 QMP로 본다(이 Mac): 컨트롤러만 둔 VM에 LUN 2~4 핫 붙이기(serial·WWN), 다시 붙이기 `AlreadyPresent`, `info qtree`의 `serial`·`wwn`·
  `lun`, LUN 3·1 떼고 3 다시 붙이기. 게스트 `/dev/disk/by-id/wwn-0x…`와 붙인 채 라이브 마이그레이션은 88-11 e2e(svc01 TCG·탐침)로 미룬다.

### 88-1 리뷰 1
- Mock의 "버스 없음" 오류가 컨트롤러 이름을 글자로 적던 것을 `cmdline::SCSI_CONTROLLER`로(이름이 바뀌어도 실제 QEMU와 같은 글).
- 본 것(고칠 것 없음): 칸 없는 VM의 명령줄 고정물이 그대로(기존 스냅숏 바뀜 0), 실행 중 디스크의 serial·WWN 바꾸기는 지금 규칙대로 409 `vm_running`(게스트가
  보는 바뀜 — 붙일 때만 단다), OVF 내보내기는 virtio-blk처럼 SCSI 컨트롤러에 둔다, 복제가 serial·WWN을 그대로 옮기는 것은 VM 안에서만 겹치지 않으면 된다(설계 §6).

### 88-1 시험
- 이 Mac: types·qemu·driver·reconciler·api·orbivisord·orbivisorctl·cluster 5,220개 통과(새: types 6 — 칸 왕복·WWN 꼴·검사 표·scsi 포트 없음·컨트롤러 보류·배치 왕복,
  qemu 6 — 칸 없음 바이트 같음·x86/aarch64 scsi 고정물·컨트롤러만·WWN은 scsi만, reconciler 1, api 2 `vm_disks.rs`), `qemu-it` `scsi_luns_are_hotplugged_without_root_ports`
  (QEMU 11.1 HVF). fmt·clippy `-D warnings` 깨끗.

### 88-2 — 설계와 달라진 점
- **가운데 떼기는 배치의 QEMU 번호 표(`HotplugLayout.disk_slots`)로**: QEMU 노드·장치 id(`disk{i}`·`disk{i}-dev`)와 scsi LUN이 디스크 순번이라 가운데를
  떼면 뒤 디스크의 이름이 순번과 어긋난다(설계 "자리 표를 볼륨으로 찾음"은 지금 배치에 없는 것). 표는 디스크마다 번호(늘 커지는 차례, 비면 순번 — 가운데를
  뗀 적이 없는 VM은 쓰지 않음)이고, 끝에 붙이는 디스크는 마지막 번호 다음이다. 쓰는 곳: 마이그레이션 대상 명령줄(노드·장치·LUN — scsi vmstate는
  channel:id:lun으로 맞추므로 LUN이 같아야 함)·`qemu_devices`·`device_name`·떼는 중(`unplugging`) 알아보기·Task의 붙이기/떼기·Mock. 드라이버에서
  순번으로 부르는 곳(늘리기·미러 원본·받는 쪽 NBD 내보내기·미러 비트맵 판단)은 번호 차례로 읽은 노드 목록에서 순번째를 고른다. 켤 때 단 scsi 디스크를
  떼면 `boot_disks`가 준다. 기록 표는 기능 `disk-attach` 뒤(가운데 떼기는 모든 노드가 알 때만 — PUT도).
- **게스트가 늦게 내려 주는 떼기는 지금 규칙 그대로**(설계의 "30초 → `detach_timeout` + 스펙 되돌림" 대신): 시간 안에 내려 주지 않으면 Task는 실패하고
  디스크는 스펙에서 빠진 채 `unplugging`에 남는다(볼륨은 `vm_uses_volume`이 계속 쥔 것으로 봐 다른 VM에 붙지 않음). 같은 `DELETE`를 다시 부르면 떼기를
  다시 하는 Task를 돌려준다(CSI가 다시 시도하는 길과 같음). 스펙을 되돌리면 사용자가 뗀 것을 다시 붙인 것처럼 보이고 다음 Task가 다시 붙이려 해 계획 54의
  규칙과 어긋난다. 실패 코드 `detach_timeout`(웹 사전 몫)도 더하지 않았다 — 원문 "was not removed: the guest did not release it within …".
- **권한 검사 자리**: 경로표는 `Read(Vm)`(볼 수 없으면 404)이고 처리기가 `vm.disk` 또는 `vm.config`를 본다(표의 규칙은 권한 하나라). 경로표 시험의
  "쓰기를 읽기만으로 막음" 예외에 이 두 경로를 넣었다. 붙일 볼륨 풀의 `storage.allocate`는 처리기(`require_volumes`), 떼기는 VM 권한만.
- `read_only`는 같은 볼륨을 여러 VM에 붙이는 것까지는 하지 않는다(볼륨은 VM 하나 — ReadOnlyMany는 88-6 CSI가 정함).
- 다르게 붙은 같은 볼륨(버스·serial·WWN·read_only가 다름)은 409 `volume_in_use`(설계의 "같은 serial이면 200"의 나머지).

### 88-2 리뷰 1
- `PUT /vms/{key}` 문서가 "가운데 떼기 409 `vm_running`"이던 것을 계획 88 규칙으로(실행 중 붙인·scsi 디스크는 가운데서도, 기능 없으면 409
  `cluster_upgrading`), CLI `vm disk remove` 도움말도. `schema.d.ts` 다시 만듦.
- 시험 채움: PUT의 가운데 떼기가 섞인 판에서 409 `cluster_upgrading`이고 끝에서 떼기는 그대로 되는 것(`check_middle_removal`이 시험 밖이었다).
- 본 것(고칠 것 없음): Task의 기록 쓰기는 다시 할 때마다 새로 읽은 기록에서 장치 id로 디스크를 찾아 빼므로 거듭돼도 같다, 다시 붙이기(`AlreadyPresent`)는
  같은 번호를 다시 셈한다, Mock의 형식·비트맵 목록은 번호보다 작은 디스크 장치 수(순번) 자리를 쓴다.

### 88-2 시험
- 이 Mac: 8개 크레이트 5,228개 통과(`backup_receive` 하나는 업로드 연결 끊김 `Connection reset by peer`로 한 번 지고 다시 돌려 26/26 — 이 변경과 무관),
  새: types 2(가운데 떼기 계획 — scsi 켤 때 디스크·실행 중 virtio-blk·떼는 중 번호·마이그레이션 장치 id, 배치 번호 표), qemu 1, api 6 + 리뷰 1의 섞인 판
  PUT(`vm_disks.rs` 8개), api lib 1(서버 serial·WWN), CLI 1, `hotplug.rs`의 "가운데 떼기 409" 줄은 이제 되는 동작이라 뺐다. `qemu-it`(QEMU 11.1 HVF):
  `disk_numbers_survive_a_middle_removal_and_read_only_disks` + `qemu_driver` 24·`qemu_migration`·`qemu_replica` 모두 통과(미러·내보내기 노드 고르기 바뀜).

### 88-3 — 설계와 달라진 점
- **스냅샷의 주인은 볼륨의 풀**(계획 "풀 폴더 따름"): 붙은 VM이 아니다 — CSI 토큰(풀 `storage.allocate`)이 붙은 PV도 찍는다. 찍기·출처 복사는 그에 더해 볼륨을 볼 수
  있어야 한다(`system.read` — 볼 수 없으면 404). 지우기는 경로표 `Object(VolumeSnapshot, storage.allocate)`. 내장 역할로는 볼륨처럼 operator가 쓴다.
- **찍지 못한 스냅샷은 `failed`와 까닭으로 남긴다**(지우면 이름을 다시 쓴다 — CSI가 같은 이름으로 다시 시도하려면 지운다). `creating` 중에는 지우기 409 `snapshot_not_ready`.
- **QMP 찍기**: 켜진 VM이 쓰는 파일 풀(qcow2) 디스크는 설계대로 `blockdev-snapshot-internal-sync`(메모리 없는 VM 스냅샷의 `transaction`을 그 디스크 노드 하나로),
  지우기는 `snapshot-delete` 일(`Hypervisor::snapshot_disk`·`snapshot_disk_delete` 새로). 블록 풀(LVM-thin·ZFS·RBD)은 VM이 켜져 있어도 저장소 스냅샷(충돌 일관).
- **켜진 VM이 쓰는 볼륨을 출처로**(스냅샷 없이) 하면 잠깐 태그 `vs-<새 볼륨 id>`를 찍어 거기서(잠금 무시) 읽고 지운다. 그 풀이 스냅샷을 못 하면 409 `vm_running`.
- **볼륨 스냅샷이 있는 노드 로컬 디스크는 스토리지 마이그레이션 409 `migration_unsupported`**(VM 스냅샷과 같은 규칙 — 태그는 옮기지 않는다). 계획 표에 없던 것.
- ZFS는 가장 최근 스냅샷으로만 되돌리므로 VM 스냅샷보다 나중에 찍은 볼륨 스냅샷이 있으면 그 VM 스냅샷 되돌리기가 지금 오류로 거절된다(문서에 적음).
- CLI는 `orbivisorctl/src/volume.rs`(`volume snapshot …`·`create_from_body`), `volume create`는 `--pool`·`--size`가 출처가 있으면 선택(생략하면 출처의 풀·크기·형식).
- 저장소 시험은 이 Mac의 dir qcow2(`storage-it`)만 새로 — LVM-thin·ZFS·RBD는 같은 풀 `copy_volume`(태그)의 기존 시험(VM 스냅샷 복제)이 같은 길이다. svc01 `storage-*`
  단계가 그대로 돈다.

### 88-3 리뷰 1
- 켜진 VM이 쓰는 볼륨의 복사가 잠깐 찍은 태그를 지우기 전에 노드가 멈추면 다시 하는 Task의 찍기가 "이미 있음"으로 지던 것 — 찍기 전에 같은 태그를 지워 본다(QMP·저장소
  지우기는 없는 태그를 건너뛴다).
- 본 것(고칠 것 없음): `vs-<uuid>` 태그는 ZFS·RBD 이름 글자·LVM LV 이름(`opl-<id>-s-vs-<id>`, 82자)에 맞고, 블록 스냅샷 정리(`sweep_block_tags`)는 UUID 태그만 보므로
  건드리지 않는다. 고아 볼륨 정리·실패한 만들기 정리는 `pending` 볼륨만 지워 스냅샷이 남을 수 없다. 볼륨 스냅샷의 watch는 볼륨 주인으로 거른다.

### 88-3 시험
- 이 Mac: types 963·api lib 805·api 통합 전부(새 `volume_snapshots.rs` 7, `migrate.rs` 1)·orbivisord·orbivisorctl·driver 통과, `storage-it`
  `a_volume_snapshot_copies_into_a_new_volume_of_the_same_pool`(qemu-img, 해시 같음), web typecheck·vitest(tasks·i18n). fmt·clippy `-D warnings` 깨끗.

### 88-4 — 설계와 달라진 점
- **토큰 이름은 지금 리소스 이름**(전역에서 하나): 사용자마다가 아니다 — 자격 꾸러미는 `k8s-<클러스터>-<구성 요소>`로 겹치지 않게 짓는다.
- **VM에는 설명 칸이 없어** 복제의 `description`(200자까지)을 레이블 `orbivisor.io/description`으로 둔다. 복제의 `labels`는 새 VM의 레이블 전부다(템플릿의 레이블은
  예전처럼 옮기지 않는다).
- **울타리 집행 자리**: 경로표 미들웨어가 울타리 토큰의 읽기 아닌 요청을 구성 요소가 쓰는 경로(`fence::FENCED_WRITES` — VM 만들기·바꾸기·지우기·동작·디스크
  붙이기/떼기·복제·`vm-checks`, 볼륨 만들기·지우기·늘리기, 볼륨 스냅샷 만들기·지우기, LB 만들기·고치기·지우기)로만 열고 경로 객체(복제는 원본이라 뺌)가 울타리
  안인지 본다. 만들기의 레이블 붙이기·붙일 볼륨·레이블 지키기는 처리기가 본다. 볼륨 스냅샷과 출처 볼륨 복사는 출처 볼륨이 울타리 안이어야 한다. **LB 멤버(VM)는
  울타리로 보지 않는다**(멤버는 주소·NIC만 고르고 VM을 바꾸지 않음 — 범위 읽기로 충분). 떼기는 VM만 본다(울타리 안 VM에서 떼는 것은 그 VM의 쓰기).
- **`user_data`는 쓰기 권한자에게도 가린다**(계획 "가림"의 뜻 — 부트스트랩 토큰): 가린 값을 PUT·선언형 적용(참조 `secretRef`)으로 되보내면 저장한 값이 남는다.
  선언형 VM의 비밀 칸에 `cloud_init.user_data`를 더해(`secretFrom`도 받음) 내보내기는 참조, 계획 diff는 `(changed)`다. 이력의 VM 비밀 칸에도 더했다(옛 줄은
  그대로). `vendor_data`는 예전 규칙(읽기만 하는 주체에게만 가림).
- **관리자가 남의 토큰을 만든다**(`POST /tokens {user}` — `k8s credentials`가 전역 역할 없는 구성 요소 사용자의 토큰을 만들려고). 토큰 관리 권한(admin)이 있어야 한다.
- **`last_used_at`은 Raft 쓰기**(토큰마다 60초에 한 번, 세션 손대기와 같은 간격): 통합 시험의 "아무것도 쓰지 않음" 검사가 첫 사용의 쓰기를 세지 않게 시험
  로그인(`common::login_at`)이 토큰을 한 번 쓴다.
- **자격 꾸러미의 역할**: grant는 역할 하나씩이라 사용자 정의 역할 `k8s-capi-vms`·`k8s-csi-vms`(`vm.disk storage.allocate system.read` — 붙은 PV 늘리기에 VM 폴더의
  `storage.allocate`가 필요)·`k8s-clone`·`k8s-allocate`·`k8s-assign`·`k8s-lb`·`k8s-read`를 없으면 만든다(클러스터끼리 나눠 씀). 범위는 권한 목록이 하나라 구성 요소
  역할 권한의 합 × grant 대상 전부다(주인 grant와의 교집합이 대상별 권한을 지킨다). 템플릿은 `--template`(여럿)로 받는다(설계 명령줄에 없던 것). `--rotate`는
  옛 토큰을 지우고 같은 이름으로 새로 만든다(이름이 하나라 먼저 만들 수 없음 — 그사이 실패하면 다시 부른다). Secret은 셋 다 `stringData.config.yaml{url, token,
  ca_fingerprint, cluster, region}`이고 CAPI 것은 네임스페이스를 정하지 않는다.
- 경보 `token_expiring`은 이미 만료된(정리 전) 토큰도 잡는다. 웹 규칙 빌더의 "인증서" 묶음에 넣었다(일수 칸).

### 88-4 리뷰 1
- `k8s credentials`가 사용자를 새로 만들 때만 grant를 걸어, 앞 실행이 grant 도중 멈추면 다시 불러도 빠진 grant가 채워지지 않던 것 — 사용자의 grant를 읽어 빠진
  것만 더한다(역할·대상 종류·id로 견줌, 시험 `grants_compare_by_role_and_target`).
- 웹 감사 동작 이름표에 88-2·88-3의 새 쓰기 경로 넷(`POST /vms/{key}/disks`, `DELETE /vms/{key}/disks/{volume}`, `POST /volume-snapshots`,
  `DELETE /volume-snapshots/{key}`)이 빠져 `audit/describe.test.ts`의 "바꾸는 경로는 모두 이름이 있다" 시험이 지던 것 — en·ko 이름을 더했다(전체 vitest로 찾음).
- CLI 선언형 시험 `sizes_and_secrets_are_resolved_before_sending`이 `user_data`의 `secretFrom`을 "비밀 칸 아님" 예로 쓰던 것 — 이제 비밀 칸이므로 그 예를
  `vendor_data`로(svc01 일반 시험으로 찾음).
- 본 것(고칠 것 없음): 울타리 토큰이 PUT·만들기로 울타리 밖 볼륨을 디스크로 넣는 길은 `check_attachments`가 막는다, LB 고치기에는 레이블 칸이 없다, 울타리
  토큰은 기능이 있을 때만 생기므로 복제 Task의 새 칸(`CloneOverrides.labels`)이 옛 노드에 가지 않는다, 원격 복제의 스펙 견주기(`copied_spec`)는 두 쪽을 같이
  가려 `user_data` 가림이 어긋남을 만들지 않는다.

### 88-4 시험
- 이 Mac: types 964·api lib 808·api 통합 전부(새 `k8s_fence.rs` 5 — 울타리 행렬·`?label=`·만료 401과 마지막 사용·`user_data` 가림 왕복·섞인 판 409, `clones.rs` 1 —
  복제 레이블·디스크 레이블·scsi·설명 길이), orbivisord(기능 목록·`data-format`)·orbivisorctl(새 `k8s` 4 — 표·이름·Secret YAML 스냅숏·grant 견주기) 통과. 바뀐 시험:
  `cloud_init.rs`·`watch.rs`(쓰기 권한자도 `user_data` 가림), `manifest.rs`(`user_data`는 `secretFrom` 칸). web typecheck·eslint·전체 vitest 3,606(토큰 열 시험 1). fmt·clippy `-D warnings` 깨끗.

### 88-5 — 설계와 달라진 점
- **판·기능 확인은 `GET /cluster/features`**(새 끝점, 경로표 `Handler` — 로그인한 누구나): `GET /cluster`는 루트 `cluster.read`를 바라고 멤버 주소를 내는데
  `k8s credentials`의 구성 요소 토큰(특히 CSI — 루트 grant 없음)에는 그 권한이 없다. 답은 `{name, version(받은 노드의 빌드), features(모든 노드가 알리는 것,
  이름 순)}`이고 멤버는 없다. 손님은 이 끝점이 없으면(404 — 계획 88 전 서버) 기능 모두가 없는 것으로 본다(`MissingFeaturesError`). API 시험 1(`cluster.rs`),
  OpenAPI·`schema.d.ts`.
- **devserver의 기능 넷은 이미 켜져 있었다**(`FEATURES` 전부를 알림). 대신 `--without-feature <이름>`(여러 번)으로 섞인 판을 흉내 낸다 — 이 빌드에 없는 이름은 거절.
  `disk-attach`를 빼면 `vm.disk`가 든 역할을 만들 수 없어(권한 기능 문) 울타리 토큰 셋도 못 만들므로 섞인 판 시험은 `volume-snapshots`를 뺀다.
- **쪽 나눔은 손님이 자른다**: 서버 목록에는 쪽이 없다(`?label=`만). `orbclient.Page`가 id 순(UUIDv7 — 새 것이 뒤)으로 정렬한 목록에서 "앞 쪽 마지막 id 다음"을
  자른다 — 토큰의 객체가 그사이 지워져도 되고 그사이 만든 것은 뒤 쪽에 나온다(CSI `ListVolumes`·`ListSnapshots`가 씀). UUID 꼴이 아닌 토큰은 `ErrBadPageToken`.
- **볼륨을 쓰는 VM은 VM 스펙에서 읽는다**: `VolumeStatus.attached_to`는 서버가 쓰지 않는 칸이다. `orbclient.DiskUsers`가 VM 목록(`?label=`)의 `spec.disks[].volume`(이름)으로
  볼륨 → VM id를 만든다(CSI `published_node_ids`).
- **지우기 Task**: 지운 볼륨·스냅샷의 Task는 그 객체가 주인이라 객체가 사라지면 루트 권한 없는 토큰에게 404가 된다. `DeleteVolume`·`DeleteSnapshot`은 Task가 404면
  객체가 없어질 때까지 보고 성공으로 친다(객체가 남아 있으면 Task가 보이고 그 오류를 낸다).
- 손님은 `oapi-codegen`을 다시 시도하지 않고 손으로 썼다 — 쓰는 끝점이 18개뿐이고 `TestClientMatchesTheOpenAPI`가 끝점·`?label=`·손님 타입의 모든 JSON 칸(oneOf 갈래·
  안쪽 객체까지)을 OpenAPI와 견준다.
- `versions.env`의 쿠버네티스 라이브러리는 CAPI v1.14.4가 쓰는 줄(`k8s.io/*` v0.36.3, controller-runtime v0.24.1 — v0.37도 나왔지만 한 모듈에서 CAPI와 맞춤),
  CSI 스펙 v1.13.0·csi-test v5.6.0·gRPC v1.83.1, 사이드카(provisioner v6.4.1·attacher v4.13.1·resizer v2.3.1·snapshotter/snapshot-controller v8.7.1·
  node-driver-registrar v2.18.1·livenessprobe v2.20.1), kind v0.33.0(`kindest/node:v1.36.4`), staticcheck·govulncheck는 `terraform` 작업과 같은 판. Makefile이
  `versions.env`를 읽어 CI도 같은 판을 쓴다.
- Dockerfile은 하나(`--build-arg COMPONENT=orbivisor-csi|ccm|capi`, 빌드는 `BUILDPLATFORM`에서 교차 컴파일). CI의 이미지 만들기는 첫 실행 파일이 생기는 88-6에 둔다.
- `orbtest.NewCredentials`는 `k8s credentials`와 같은 폴더·역할·사용자·grant·울타리 토큰을 API로 만든다(네트워크·템플릿·LB 폴더 grant는 빼고 — 그것이 필요한 88-8·88-9
  시험이 더한다).

### 88-5 리뷰 1
- devserver `--without-feature`의 "모르는 이름 거절"이 Rust 시험 밖이었다 — `devserver.rs`에 시험 1(틀린 이름이면 연결 줄 없이 실패). 섞인 판 시험이 틀린 이름으로
  조용히 지나가지 않게.
- 오류 코드 상수에 `not_leader`·`unauthorized`를 더했다(88-6 gRPC 코드 표가 씀).
- 본 것(고칠 것 없음): 손님의 `TransportError`는 요청 컨텍스트의 마감도 감싸므로 `errors.Is(err, context.DeadlineExceeded)`가 그대로 된다, 이름 멱등은 같은 이름의 볼륨이
  만드는 중(`pending`)이면 준비될 때까지 기다리고 그사이 Task가 실패해 볼륨이 지워지면 "다시 시도" 오류다, 이 토큰이 볼 수 없는 볼륨이 이름을 쥐면 `NameConflictError{owner}`.
- 남은 것: 설정 이력의 출처(`ChangeSource`)는 `Orbivisor-Client: orbivisor-csi/…`를 `api`로 적는다(`cli`·`terraform`·`web`만 앎) — 새 출처는 Raft 기록 꼴 바뀜이라 이
  단계에서 하지 않았다. 감사·이력의 주체 칸에는 토큰 이름(`k8s-<클러스터>-csi`)이 남는다.

### 88-5 시험
- 이 Mac: Go `naming` 5·`orbclient` 단위 12(머리·오류 타입·전송 오류·설정 검사·CA 지문 고정·기능 확인 셋·Task 기다리기·이름 멱등 넷·만들기 본문·지우기/떼기 멱등·
  레이블 질의·쪽 나눔·풀 종류)·OpenAPI 맞춤 1·devserver 2(울타리 토큰으로 만들기·이름 멱등·붙이기 serial/WWN·`?label=`·다른 클러스터 지우기 403·남의 VM 404·
  울타리 밖 볼륨 붙이기 403·떼기 두 번·지우기 / 섞인 판 기능 확인·스냅샷 409) 통과, gofmt·`go vet`·staticcheck v0.8.2·govulncheck v1.9.0(취약점 없음)·`go mod verify`
  깨끗. Rust: api `cluster.rs` 새 시험 1·`authz_routes` 4·`openapi` 1, orbivisord devserver 2·단위 1, fmt·clippy `-D warnings` 깨끗. web `schema.d.ts` 다시 만듦.

### 88-6 — 설계와 달라진 점
- **`VOLUME_CONDITION`은 빠졌다**: CSI 스펙 v1.13.0에는 그 능력·`VolumeCondition` 칸이 없다(v1.13에서 `VolumeHealth`·`GET_VOLUME_HEALTH`로 바뀜 — 사이드카
  external-health-monitor가 아직 그쪽을 쓰지 않는다). 컨트롤러 능력은 나머지 열둘(만들기/지우기·붙이기/떼기·`PUBLISH_READONLY`·늘리기·스냅샷 만들기/지우기·
  스냅샷 목록·복제·볼륨 목록·published nodes·용량·볼륨 읽기·`SINGLE_NODE_MULTI_WRITER`). 볼륨 건강은 88-7 노드 몫(`NodeGetVolumeStats`)으로 미룬다.
- **크기**: 요청이 없으면 1 GiB(한도가 그보다 작으면 한도), 아니면 GiB로 올림 — 그 값이 `limit_bytes`를 넘으면 512바이트 단위로 올림, 그래도 넘으면 `OUT_OF_RANGE`.
  출처(스냅샷·볼륨)가 있으면 출처 크기 이상. 늘리기에서 `limit_bytes`가 지금 크기보다 작으면 `OUT_OF_RANGE`(줄이지 않음).
- **형식 기본값**: `format`이 없으면 블록 풀(dir·NFS 아님)은 raw, 파일 풀은 qcow2.
- **이름 멱등의 "같은가"**: 풀·크기(요청 범위 안)·출처 레이블(`csi.orbivisor.io/source=snapshot/<id>|volume/<id>` — 새 레이블)·클러스터 레이블. 형식은 견주지 않는다.
- **출처 검사**: 스냅샷·볼륨이 없으면 `NOT_FOUND`, 다른 풀이면 `INVALID_ARGUMENT`(복사는 풀 안에서), 스냅샷이 `ready`가 아니면 `FAILED_PRECONDITION`.
  다른 클러스터의 볼륨·스냅샷을 출처로 쓰면 서버 울타리가 403(`PERMISSION_DENIED`) — 드라이버는 따로 거르지 않는다.
- **Probe**: 기능 넷 중 빠진 것이 있으면 `FAILED_PRECONDITION`(이름을 적음), 서버에 닿지 못하면 `UNAVAILABLE`. 시작할 때 빠진 기능은 경고만 남기고 띄운다(롤링 업그레이드
  중 CrashLoop 대신 RPC마다 `UNAVAILABLE` — 서버 409 `cluster_upgrading`).
- **region**: 설정 `region`이 없으면 `GET /cluster/features`의 클러스터 이름(시작할 때 한 번).
- **`ControllerUnpublishVolume`에 node가 없으면** 이 클러스터 VM(레이블) 중 그 볼륨을 가진 것 모두에서 뗀다. VM이 없으면(404) 끝난 것으로 친다.
- **같은 볼륨을 다른 `read_only`·bus로 다시 붙이면 `ALREADY_EXISTS`**(CSI 규칙 — `PUBLISH_READONLY`를 알려서 csi-sanity가 이 경우를 본다).
- **gRPC 의존성**: govulncheck가 gRPC v1.83.1(GO-2026-6443)·x/net v0.56.0(GO-2026-6603·6611·6612·6617)을 짚어 gRPC v1.83.2·x/net v0.60.0으로 올렸다
  (`versions.env` `GRPC_VERSION`도). 위 88-5 기록의 "gRPC v1.83.1"은 그때의 핀이다.
- 이미지 이름은 명령 이름 그대로(`orbivisor-csi:<판>` — 88-5 Makefile은 `orbivisor-orbivisor-csi`였다). CI `k8s` 작업 끝에 `docker/setup-buildx-action` +
  `make images VERSION=ci`(linux/amd64·arm64, 올리지 않음).
- **노드 서비스는 만들지 않았다**(88-7): `--mode=node`는 "이 빌드에 아직 없음" 오류로 끝난다. csi-sanity가 컨트롤러 시험에 쓰는 노드 쪽은 **시험 안의 껍데기**
  (`stubNode` — `NodeGetInfo`(devserver VM id·region 토폴로지·최대 32)·`NodeGetCapabilities`(없음)·`NodeUnpublishVolume`·`NodeUnstageVolume`(할 일 없음)·
  identity 셋)이고 제품 코드에는 없다. csi-sanity의 "Node Service" 묶음은 `-ginkgo.skip`으로 건너뛴다.

### 88-6 리뷰 1
- 늘리기에 지금 크기보다 작은 `limit_bytes`가 오면 아무것도 안 하고 지금 크기를 성공으로 냈다 — `OUT_OF_RANGE`로(devserver 시험 1 단언).
- 울타리 밖 출처: c1이 c2 볼륨을 복제·스냅샷하면 서버가 `fence_violation`으로 막는지 시험에 없었다 — 단언 둘을 더했다(드라이버 쪽 거르기는 필요 없음을 확인).
- `Serve`가 닫힌 리스너를 오류 문자열로 가렸다 — `net.ErrClosed`로.
- **88-5 몫 둘을 svc01 시험이 짚었다**(f0107563): `GET /cluster/features`의 응답 자료형 `ClusterFeatures`가 API 스키마 지문(`data_format` 시험)을 바꿨는데
  `data-format.txt`에 적지 않았다 — 저장하지 않는 응답 자료형이라 같은 번호 1로 적음. devserver.rs 새 시험(88-5 리뷰 1)의 줄 나눔이 rustfmt와 달랐다(그 커밋에서
  `cargo fmt --check`를 다시 돌리지 않음) — 고침.
- 본 것(고칠 것 없음): 다른 VM에 붙은 볼륨을 붙이면 서버 `volume_in_use` → `FAILED_PRECONDITION`, 붙은 볼륨 지우기도 같음(시험), 쪽 토큰은 볼륨·스냅샷 id(UUID)라
  틀린 토큰은 `ABORTED`, 로그(인터셉터)에는 요청 본문·토큰을 남기지 않는다.
- devserver의 가짜 하이퍼바이저는 켜진 VM의 디스크를 실제로 늘리지 않아 서버가 옛 크기를 다시 적는다(`record_grown_size`) — 제품 결함이 아니라 devserver 흉내의 한계라
  시험이 그 뒤 크기에 기대지 않게 했다. 늘리기 응답은 요청한(올린) 크기를 낸다 — 블록 풀의 extent 올림은 GiB 크기에는 생기지 않는다.
- 남은 것: 88-5의 이력 출처(`api`) 그대로. `GetCapacity`는 풀 전체 여유(노드 로컬 풀도 — 설계 §16 근사).

### 88-6 시험
- 이 Mac: Go `pkg/csi` 단위 8(오류 표 29경우·크기 올림 11경우·능력·매개변수·토폴로지·설정 파일·엔드포인트·필수 칸 16 RPC) 통과.
  **csi-sanity v5.6.0**(devserver, `pool=local`, 1 GiB): **53 Passed | 0 Failed | 1 Pending | 49 Skipped**(103 중 53 실행) — 건너뜀은 "Node Service" 묶음(27)·
  GroupController(6)·ModifyVolume(8)·GetSnapshot(3)·VolumeHealth(3)·`SNAPSHOT_ACCESSIBILITY_CONSTRAINTS`·노드 붙이기 상한 시험 꺼짐(각 1), Pending 1은 csi-test가
  꺼 둔 ListVolumes 쪽 나눔 시험(`XIt`). devserver 시험 3: 울타리 밖 지우기 `PERMISSION_DENIED`·남의 볼륨 붙이기/복제/스냅샷 `PERMISSION_DENIED`·목록에 안 보임 /
  섞인 판(`--without-feature volume-snapshots`) Probe `FAILED_PRECONDITION`(이름)·스냅샷·복제 `UNAVAILABLE`·만들기는 됨 / `publish_context`(WWN·serial·scsi)·
  레이블·토폴로지(node)·`published_node_ids`·붙은 볼륨 지우기 `FAILED_PRECONDITION`·온라인 늘리기·줄이기 `OUT_OF_RANGE`·떼기 두 번. 88-5 시험(naming 5·orbclient
  12 + OpenAPI 1 + devserver 2)도 그대로 통과. gofmt·`go vet`·staticcheck·govulncheck(호출되는 취약점 없음)·`go mod verify` 깨끗. 이미지: `make images` linux/arm64로
  만들어 `--version`·`--mode=node` 오류·사용자 65532 확인(14 MB), linux/amd64·arm64 교차 컴파일 확인.
- svc01(`svctest.sh`, 88-5의 Rust 바뀜 때문): bc9d9c3a에서 fmt·test(`data_format` 지문) 둘이 실패 → f0107563에서 RESULT 13개(fmt·clippy·test·test-api·starve·
  scale·storage-dir·storage-api·vmware·vmware-nbd·vmware-qemu·devserver·declarative-qemu) 모두 ok, Rust 시험 5641 통과·실패 0.

### 88-7 — 설계와 달라진 점
- **"abnormal"은 `NodeGetVolumeHealth`로**: CSI v1.13은 `NodeGetVolumeStats`의 `volume_condition`(필드 2)을 지웠다(88-6의 `VOLUME_CONDITION`과 같은 까닭).
  노드 능력 `GET_VOLUME_HEALTH` — 볼륨 id에서 셈한 WWN·serial(설계 §6)로 장치를 찾아 없으면 `INACCESSIBLE`·`DiskMissing`, 다른 장치가 그 이름을 쥐면
  `WrongDevice`, 붙인 디렉터리에 마운트가 없으면 `NotMounted`. kubelet이 이 RPC를 아직 부르지 않으면 쿠버네티스 쪽에는 보이지 않는다(사이드카 몫 — 88-11에서 본다).
  `NodeGetVolumeStats`는 statfs 바이트·inode(블록은 장치 크기)만.
- **노드 설정은 플래그**(`--region`·`--max-volumes-per-node`·`--host-topology-file`): 노드 플러그인은 Secret을 마운트하지 않으므로 region(= Orbivisor 클러스터 이름)을
  차트 값 `region`(필수)으로 받는다 — Secret의 `region`과 같아야 한다. 로컬 풀용 노드 키는 설계의 "설정 `--report-host-topology`" 대신 노드 VM 안의 파일(고정된 Orbivisor
  노드 id, 88-6 토폴로지가 id라서)을 hostPath로 읽는다 — DaemonSet은 노드마다 다른 플래그를 줄 수 없다.
- **`publish_context`가 없으면 `INVALID_ARGUMENT`**(볼륨 id로 셈하지 않음 — 이 드라이버가 붙인 디스크만 다룬다). 버스 `scsi`는 `wwn-0x…`, `virtio-blk`는 `virtio-<serial>`로
  찾고, 찾은 장치의 `/sys/block/<dev>/device/wwid`(= `naa.<WWN>`)·`serial`이 다르거나 읽을 수 없으면 `FAILED_PRECONDITION`(기다리지 않음). 60초 안에 안 나오면 `NOT_FOUND`.
- **블록 볼륨은 Stage에서 장치 확인만**(마운트 없음), Publish가 장치를 대상 파일에 bind. 단일 작성자(`SINGLE_NODE_SINGLE_WRITER`) 검사는 마운트 볼륨만(스테이징의
  `GetMountRefs`) — 블록 bind는 `/proc/mounts`에 `devtmpfs`로 보여 참조를 셀 수 없다(스케줄러의 RWOP가 막음).
- 같은 볼륨의 RPC가 겹치면 뒤의 것은 `ABORTED`(CO가 다시). `NodeExpandVolume`은 마운트된 장치를 rescan(`/sys/block/<dev>/device/rescan`) 뒤 늘리고 장치 크기를 낸다.
- 노드 서비스의 플러그인 능력은 컨트롤러와 같은 것(`CONTROLLER_SERVICE` 포함 — csi-sanity가 노드 주소의 identity로 컨트롤러 시험 갈래를 정한다).
- **노드 이미지는 따로**: distroless에는 mount-utils가 부르는 도구가 없어 Dockerfile `csi-node` 단계(Debian bookworm-slim + `e2fsprogs xfsprogs util-linux mount`, 같은
  바이너리, 198 MB)를 `orbivisor-csi-node:<판>`으로 만든다. `versions.env` `NODE_BASE_IMAGE`. arm64 `apt-get`을 위해 CI에 `docker/setup-qemu-action`.
- **차트**: 스냅샷 CRD는 `crds/`(external-snapshotter v8.7.1 그대로 — 같은 릴리스에서 `VolumeSnapshotClass`를 만들려면 CRD가 먼저 있어야 해서 템플릿 조건 대신 Helm
  CRD 디렉터리, 끄려면 `--skip-crds`), snapshot-controller는 `snapshotController.install`(기본 끔 — kubeadm·CAPI 클러스터는 켬). 노드 DaemonSet은
  `automountServiceAccountToken: false`(API 토큰도 없음). 컨트롤러는 비루트 65532·읽기 전용 루트. `kubeVersion >=1.34`.
- helm은 Go에 넣지 않고 바이너리(`HELM_VERSION=v3.22.1`, CI `azure/setup-helm`) — 시험은 helm이 없으면 건너뛰고 CI(`CI` 변수)에서는 실패한다.
- `k8s/images/README.md`(88-10 Go 몫)는 하지 않았다: 설계의 `orbivisorctl volume download --template`은 지금 CLI에서 `image get <카탈로그 id> --template`(카탈로그 항목만)이라
  image-builder qcow2를 템플릿으로 만드는 길(카탈로그 더하기·`scsi_controller` 켜기)을 확인한 뒤 88-10/88-11에서 적는다.

### 88-7 리뷰 1
- external-provisioner `--feature-gates=Topology=true`를 뺐다 — v6.4.1에서 GA·기본 켬이라 할 일이 없고, 게이트가 지워지는 판에서는 뜨지 못한다(설계 §8.1의 인자는 옛 판 기준).
  csi-snapshotter `--extra-create-metadata`도 뺐다(`CreateSnapshot`은 매개변수를 쓰지 않음).
- 컨트롤러·노드 기본 `nodeSelector: kubernetes.io/os: linux`(노드 모드는 리눅스가 아니면 뜨지 않음). 고정물 다시 만듦.
- 본 것(고칠 것 없음): Stage는 마운트를 다시 확인할 때 같은 장치인지 보고(`/proc/mounts`의 장치 = by-id 링크를 푼 경로), Unpublish·Unstage는 `CleanupMountPoint`(깨진
  마운트도 다룸)로 경로까지 지운다, 블록 대상 파일의 마운트 확인은 파일과 부모의 장치 번호가 달라 된다, 노드 파드에는 hostPath 말고 볼륨이 없고 환경 변수도 없다(차트 시험),
  컨트롤러의 liveness는 Probe를 부르므로 Orbivisor가 오래 닿지 않으면 컨트롤러 컨테이너가 다시 뜬다(5번 × 30초 — 사이드카는 그대로, 상류 드라이버와 같은 꼴).

### 88-7 시험
- 이 Mac: Go `pkg/csi` 새 단위 — 장치 찾기 4(가짜 `/dev/disk/by-id`·`/sys`: wwn·virtio·버스 모름, wwid·serial 다른 장치와 식별 파일 없음 거절, 다시 훑기(`- - -`)·
  기다림·시간 넘김, 크기 rescan)·`diskFromContext` 6경우·DMI 4경우·노드 6(정보·능력, 마운트 볼륨 일생 — 세 번 Stage에 mkfs 한 번·ro bind·stats·늘리기·두 번 떼기·
  경로 지움·다시 Stage에 mkfs 없음, 블록 볼륨, 단일 작성자, 오류 표 — 빠진 칸·문맥·btrfs·다중 노드·Stage 전 Publish·다른 장치가 쥔 스테이징·없는 경로·바쁨·장치 없음/다름,
  건강 넷), 차트 2(`helm lint --strict`·region 없으면 실패·`helm template` 고정물 `charts/testdata/orbivisor-csi.yaml`·사이드카 일곱이 versions.env와 같음·컨트롤러 복제 2와
  Secret·노드 파드에 hostPath 말고 볼륨·환경 없음·API 토큰 끔 / `crds/` 셋). 리눅스 전용 2는 golang:1.26.11-bookworm 컨테이너에서: mkfs는 빈 디스크에만(`blkid` 가짜
  exec — ext4 `-E nodiscard -F -m0`·xfs `-K -f`·있는 ext4/xfs/파티션 표는 안 함), 루프 장치(특권 컨테이너, `ORBIVISOR_CSI_LOOP_TEST=1`) — 실제 mkfs·다시 마운트에 파일
  남음·64 → 128 MiB `resize2fs`·statfs.
  **csi-sanity v5.6.0 전체**(devserver `pool=local` 1 GiB + 노드 가짜 마운터·장치, `TestSanity`): **79 Passed | 0 Failed | 1 Pending | 23 Skipped**(103 중 79 실행) —
  88-6보다 노드 묶음 26개가 더 돈다. 건너뜀은 ModifyVolume(8)·GroupController(6)·GetSnapshot(3)·컨트롤러 VolumeHealth(3)·`SNAPSHOT_ACCESSIBILITY_CONSTRAINTS`·노드 붙이기
  상한 시험 꺼짐·`NodeGetStorageHealth`(각 1), Pending 1은 csi-test가 꺼 둔 ListVolumes 쪽 나눔. 88-5·88-6 시험(naming·orbclient·devserver 3) 그대로 통과.
  gofmt·`go vet`(darwin·linux)·staticcheck v0.8.2(darwin·linux)·govulncheck v1.9.0(호출되는 취약점 없음)·`go mod verify` 깨끗. 이미지: `orbivisor-csi-node` linux/arm64로
  만들어 도구 여덟(blkid·mkfs.ext4·mkfs.xfs·fsck·mount·umount·resize2fs·xfs_growfs)·`--version`·region 없음/DMI 없음 오류 확인. Rust 바뀜 없음.

### 88-10(웹) — 설계와 달라진 점
- **이 몫은 웹만**: 표의 `k8s/images/README.md`·`cluster-template-lab.yaml`은 Go 단계(다른 작업 트리)와 함께 한다.
- **볼륨은 상세 화면이 없어** 칩을 볼륨 목록 이름 칸에 둔다 — 줄을 넓히지 않게 작은 꼴(바퀴 아이콘 + 클러스터 이름, 읽어 주는 이름은 "쿠버네티스가 관리 — <클러스터>").
  VM은 상세 머리(Terraform 칩 옆), LB는 서랍 제목 옆. 칩은 그 클러스터 서랍(`/kubernetes?cluster=`)으로 잇고 풍선이 "여기서 바꾸면 쿠버네티스가 되돌릴 수 있습니다".
- **PV는 레이블 `csi.orbivisor.io/pv`가 있는 볼륨만**: 88-4가 복제 디스크(노드 VM의 루트)에도 클러스터 레이블을 달아 클러스터 레이블만으로는 PV가 아니다. 합 크기는
  `spec.size_bytes`. LB는 클러스터 레이블로 세고(서비스 이름은 `k8s.orbivisor.io/service`), CAPI 끝점 LB `k8s-<클러스터>-apiserver`도 그 레이블을 달면 든다(88-9가 정함).
- **VM 없이 PV·LB만 남은 클러스터도 줄**(클러스터를 지운 뒤 남은 것 — 서랍이 "노드 VM 없음"으로 알림). 메뉴 문은 설계대로 VM 레이블만 본다.
- **폴더 열은 VM이 가장 많이 든 폴더**(CAPI 기본 `/k8s/<클러스터>`). 지우기 안내 명령은 Machine 레이블(`<ns>/<이름>`)의 네임스페이스를 `-n`으로 붙인다. 서랍 VM 표에
  Machine 열은 두지 않았다(Machine 이름 = VM 이름 — 설계 §10.3, 서랍 폭에서 표가 옆으로 밀림).
- **옛 서버**: `k8s-integration`을 모르는 노드가 있으면 클러스터가 없을 때 빈 상태 대신 "아직 쿠버네티스 연동을 모릅니다"(모든 노드 올리기), 있으면 표 위 안내 한 줄.
  화면은 이미 있는 목록 셋(VM·볼륨·LB)만 읽어 옛 서버에서도 열린다.
- **메뉴 문**: `NavItem.vmLabel` + `Gate.labelled` — `menuGate`가 VM 목록 캐시(`LiveProvider`가 받은 것)를 `select`로 레이블 키 모음 글 하나로 받아 VM 사건마다가
  아니라 키 모음이 바뀔 때만 메뉴를 다시 그린다. 읽는 중·VM을 읽을 수 없으면 감춘다. 자리는 VM 묶음 "사용량" 뒤, 아이콘 `ShipWheel`.
- **사이드바 줄 높이**: 위 메뉴가 18개가 되면 1440×900에서 27px 넘쳐 스크롤이 생겼다(계획 80 규칙 — 스크롤 없이 다 보임). 키 낮은 창(높이 960 이하 데스크톱)의 줄을
  28 → 26px로(계획 83·87과 같은 방법, 휴대폰 서랍은 30px 그대로). nav 시험의 항목 수 17 → 18, AppLayout 시험의 줄 높이.
- 표에 없던 것: VM 일괄 지우기 대화상자에도 경고(고른 VM 가운데 쿠버네티스가 관리하는 수).
- web-it(Playwright e2e) spec은 더하지 않았다: 레이블은 CAPI·CSI·CCM이 붙이므로 88-11 실험실 e2e가 실제 클러스터로 본다. 스크린샷은 계획 87처럼 vite 개발 서버 +
  가짜 API(scratch 도구 `shots.mjs`)로 찍었다.

### 88-10(웹) 리뷰 1
- 주소로 연 서랍(`?cluster=`)이 따로 읽는 LB 목록보다 VM 목록을 먼저 받으면 LB만 남은 클러스터를 "없음"으로 알리고 닫던 것, 그동안 표가 "k8s 클러스터가 없습니다"를
  잠깐 보이던 것 — VM·볼륨·LB 목록을 다 읽은 뒤에만 판단하고 그 전에는 읽는 중 줄(시험 `waits for the load balancers …`).
- en 일괄 경고 "1 of the selected VMs are …" → "Kubernetes manages 1 of the selected VMs — …". `VolumesPage` import 차례.
- 본 것(고칠 것 없음): 팔레트도 `useMenuGate`라 사이드바와 같은 문, 주소로 바로 열면 권한만 본다(빈 상태가 알림), 칩·경고는 레이블 값이 빈 글이면 없음, 레이블 키
  모음 글은 줄바꿈으로 잇는데 쿠버네티스 레이블 키에 줄바꿈은 올 수 없다, LB 목록은 SDN 전에도 빈 목록이라 LB 열 0이 오류를 숨기지 않는다.

### 88-10(웹) 시험
- 이 Mac: web typecheck·eslint·prettier 깨끗, vitest 284 파일 3,624 통과(새 17 — `kubernetes/model.test.ts` 3: 묶기·역할·PV 합·루트 디스크 뺌·남은 클러스터·지우기 명령,
  `KubernetesPage.test.tsx` 8: 표·서랍 표 셋과 지우기 안내·주소로 열기·빈 상태·옛 서버 둘·휴대폰 카드·LB 늦게 받기, `chip.test.tsx` 6: VM 칩·경고, 레이블 없는 VM,
  볼륨 칩·경고, LB 서랍 칩·경고, 일괄 경고, 메뉴 문(없으면 숨김·있으면 보임) — axe 셋; 바뀐: nav 항목 수, 사용량 메뉴 문 기대, AppLayout 줄 높이), build.
- 스크린샷(vite + 가짜 API, `~/ai-pjt/opLite-wt/shots-p88w/`): `/kubernetes` 목록·서랍·빈 상태·옛 서버, VM 상세 칩, VM 지우기 경고, 볼륨 목록 칩, LB 서랍 칩
  × 폭 1440·390 × ko/en 32장 + 1440×900 사이드바 ko/en 2장 — 문서 가로 넘침 0, 서랍·대화상자 넘침 0, 표 안 가로 스크롤 0(LB 화면 390의 화면 안 탭 줄은 원래
  가로 스크롤 꼴), axe 0, 1440×900 위 메뉴(쿠버네티스 항목 있음) 스크롤 없음.
- **첫 화면 묶음**(index.html module script + modulepreload gzip -9 + 가장 큰 언어 조각): 이 가지 앞(863323a0) ko 507.5·en 498.6 KB → 뒤 509.0·500.1 KB(+1.5 — 메뉴
  항목·아이콘·메뉴 문·경로, 칩·경고 조각 0.7 KB, 칩·경고·메뉴 문구 0.3 KB). 계획 87 끝 값(506.0·497.7)은 88-1~88-4에서 이미 넘었고(+1.5·+0.9) 이 단계로 +3.0·+2.4 —
  **예산을 넘음(열린 일)**. `/kubernetes`는 늦게 받는 조각 3.5 KB + 문구 1.1(ko)·0.9(en) KB.

### 88-8 — 설계와 달라진 점
- **CCM 권한(서버 바뀜)**: 부하 분산기 NIC 멤버를 더하려면 그 VM의 `vm.config`가 있어야 했다 — 설계 §13 "CCM은 읽기 + LB"로는 노드 VM을 멤버로 넣을 수 없다.
  `load_balancers.rs`의 멤버 권한을 **VM의 `vm.config` 또는 `network.config`**로 넓혔다(VM 폴더의 `network.config`는 그 밖에 하는 일이 없고, 울타리 토큰은
  `POST /networks`가 경로표에서 막힌다). `orbivisorctl k8s credentials`의 CCM grant: VM 폴더 `k8s-lb`(network.config — 전에는 `k8s-read`), `--network`와 새
  `--external-network`(여럿)의 `k8s-assign`(VIP·바깥 VIP 네트워크의 `network.assign` — 루트 폴더 네트워크도 객체라 본다), 루트 새 역할 `k8s-cluster-read`
  (`cluster.read` — 노드 영역을 읽는 `GET /nodes`가 루트 `cluster.read`). 시험용 `orbtest.NewCCMToken`이 같은 grant를 만든다(`NewCredentials`의 `k8s-<c>-ccm`은 그대로).
- **설정 둘**: `--cloud-config` = `orbivisor-ccm` Secret의 `config.yaml`(url·token·ca_fingerprint·cluster·region), `--orbivisor-settings` = 차트 ConfigMap
  (`lbNetwork`·**`lbFolder`**·`externalNetwork`, 뒤 파일이 이김). `lbFolder`는 표에 없던 칸 — LB를 둘 네트워크 폴더(`--lb-network`와 같은 경로·`workspace:/…`·id)로,
  없으면 루트라 토큰에 루트 `network.config`가 필요해진다. `lbNetwork`가 비면 LoadBalancer를 끈다. 시작할 때 `k8s-integration` 기능이 없으면 실패.
- **`LoadBalancerClass` 설정은 두지 않았다**: 상류 service 컨트롤러(`wantsLoadBalancer`)가 클래스 없는 서비스만 공급자에 넘기므로 클래스를 단 서비스(MetalLB 등)는
  이미 건드리지 않는다(설계의 목적). 클래스 이름으로 Orbivisor LB를 고르게 하려면 service 컨트롤러를 따로 둬야 해 후속.
- **멤버는 Ready로 거르지 않는다**: 상류 service 컨트롤러가 1.27부터 노드 준비 바뀜에는 LB를 다시 맞추지 않으므로 Ready로 거르면 멤버가 낡는다. 멤버 = 컨트롤러가 넘긴
  노드 ∩ `node.kubernetes.io/exclude-from-external-load-balancers` 없음 ∩ 주석 `lb.orbivisor.io/node-selector`(레이블 선택자) ∩ (Local이면 엔드포인트 노드) ∩ 이
  클러스터 레이블 VM의 `lbNetwork` NIC가 있는 것. 죽은 노드는 TCP 건강 검사(5초·3초·2·3)가 뺀다. NIC 없는 노드는 빼고 경고 로그.
- **Local 정책**: 상류 service 컨트롤러는 엔드포인트를 보지 않는다 — CCM이 EndpointSlice 정보원을 보고, 마지막으로 만든 때와 엔드포인트 노드 집합이 달라진 Local
  서비스만 `UpdateLoadBalancer`(작업 큐, 다시 시도). 정보원이 첫 목록을 받기 전에는 오류로 다시 시도(CCM이 다시 뜰 때 멤버가 0이 되지 않게).
- **LB 바꾸기**: PATCH는 VIP 네트워크·VIP를 못 바꾼다 — `lbNetwork`나 고정 VIP(주석)가 바뀌면 지우고 다시 만든다(주소 바뀜). 바뀐 것이 없으면 쓰지 않는다(리비전
  그대로). 이름이 같고 **같은 클러스터·같은 서비스 레이블인데 UID만 다른 LB**(지운 뒤 같은 이름으로 다시 만든 서비스의 남은 것)는 갈아 끼우고, 다른 클러스터·레이블 없는
  같은 이름 LB는 오류(서비스 사건)를 내고 건드리지 않는다. 지우기는 UID 레이블이 맞을 때만. 상태 `ingress` = 바깥 VIP(있으면) 다음 안 VIP.
- **주소 칸**: `spec.loadBalancerIP`(낡음)는 바깥 네트워크가 있으면 바깥 IP, 없으면 VIP(주석이 이김). 주석 `lb.orbivisor.io/external-network: ""`는 기본 바깥을 끈다.
  IPv4가 아니면 오류. UDP 리스너는 건강 검사 없음(TCP만), SCTP·nodePort 없는 서비스(`allocateLoadBalancerNodePorts: false`)는 오류. 상한(리스너 16·멤버 64)은
  `LimitError` → 상류가 서비스 사건 `SyncLoadBalancerFailed`로 남긴다. 친화는 `timeoutSeconds`(기본 10800)를 1~65535로 자른다.
- **InstancesV2**: shutdown = VM `stopped`·`failed`(Orbivisor에 `paused` 상태가 없음, `migrating`은 거짓). providerID가 가리키는 VM도 클러스터 레이블이 없으면 없는
  것으로(토큰이 루트 `system.read`라 모든 VM을 읽는다). 게스트 에이전트 주소는 **VM NIC MAC과 맞는 게스트 NIC만**(CNI 브리지·터널 제외)·루프백·링크 로컬 뺌, 실패한
  질문은 기억하지 않는다. 노드에서 돌지 않는 VM은 zone·host 레이블 없음. host 레이블은 5분마다 맞춘다(`HostSyncPeriod`, 노드 `PATCH`).
- **devserver 시험**: devserver 노드는 OVN chassis가 아니라 SDN NIC VM을 켤 수 없다 — 켜진 VM 경우(zone·host)는 NIC 없는 VM으로, SDN 주소·유동 IP·LB 멤버는 꺼진
  VM으로 본다(LB 검사는 NIC가 라우터 안인지만 본다).
- **의존성**: `k8s.io/cloud-provider` v0.36.3(`K8S_LIBS_VERSION` 줄 — `versions.env` 그대로). 그것이 끌어온 otel v1.44를 govulncheck가 짚어(GO-2026-6974·6975·6505)
  otel v1.47.0으로(yaml/v3 v3.0.5·genproto도 따라 오름). 이미지는 `make images`의 `cmd/*` 흐름 그대로 `orbivisor-ccm:<판>`.
- 차트 `charts/orbivisor-ccm`: Deployment 복제 2·리더 뽑기(`orbivisor-ccm`)·`hostNetwork`·제어부 노드·`uninitialized` 견딤, 컨트롤러 셋(`cloud-node-controller`·
  `cloud-node-lifecycle-controller`·`service-lb-controller`, route 끔), ConfigMap 설정·Secret은 차트 밖, RBAC(노드·서비스·EndpointSlice·리스·사건), 비루트·읽기 전용 루트.
  CI `k8s` 작업에 `make charts`(`helm lint --strict`).

### 88-8 리뷰 1
- 첫 커밋 전에 고친 것: Local 정보원이 첫 목록 전이면 오류(멤버 0 방지), 쓰지 않는 `orbclient.LoadBalancers` 지움, `make vuln`이 otel을 짚어 올림.
- 829d28f9: NIC 없는 노드를 멤버에서 뺄 때 V(2) → 경고. 시험에 없던 셋 — 5분 host 레이블 맞춤(fake clientset, 옮긴 노드만 고침), 고정 VIP 주석 → 새 LB, 같은 이름 새 UID
  서비스 → 옛 LB 갈아 끼움.
- 본 것(고칠 것 없음): 남의 LB는 손님 UID 확인과 서버 울타리(다른 클러스터의 LB는 경로표가 403) 둘이 지킨다, VM 폴더의 `network.config`가 공간(workspace) 폴더면
  네트워크 만들기까지 넓어질 수 있지만 울타리 토큰은 `POST /networks`가 막힌다, 바깥 VIP를 다시 줄 때 같은 네트워크·IP 없음이면 서버가 지금 주소를 둔다.
- 남은 것: `lbFolder`를 바꿔도 있는 LB를 옮기지 않음(옮기기 끝점 필요), 클래스 이름으로 고르는 LB(후속), CAPI 토큰의 바깥 네트워크 grant는 88-9 몫, 문서
  `docs/guide/kubernetes.md`의 CCM 절(주석·설정·Local·한계)은 88-11. Rust 바뀜(`load_balancers.rs`·`orbivisorctl/src/k8s.rs`)의 svc01 일반 시험은 아직.

### 88-8 시험
- 이 Mac: Go `pkg/ccm` 단위 10(주소 고르기 5경우·게스트 30초 기억·instance-type·shutdown 표·LB 셈(리스너·멤버·라벨·SCTP·nodePort)·노드 고르기(Local·선택자·exclude·
  친화)·상한 둘(17 리스너·65 멤버 → 주석 안내, 16·64는 됨)·주소 주석 10경우·주인/갈아 끼움/patch 판단·엔드포인트 노드·설정 둘) + devserver 2(InstancesV2: 꺼진 VM
  providerID·이름·c2m2·SDN 주소·유동 IP·shutdown, 켜진 VM zone·host·region `devserver`, host 레이블 맞춤, 지운 VM 거짓·`InstanceNotFound`, 다른 클러스터·레이블
  없는 VM 무시, 다른 공급자 ID 오류 / LoadBalancer: 만들기(레이블 넷·폴더·바깥 VIP·멤버 w1·w2, 다른 클러스터 VM 빠짐)·다시 불러도 안 씀·노드 늘림+포트 바꿈+UDP
  (같은 LB·같은 VIP)·Local·남의 같은 이름 LB 오류·안 지움·고정 VIP 새 LB·옛 서비스 LB 갈아 끼움·다른 UID 안 지움·지우기 두 번) + orbclient OpenAPI 맞춤 1(CCM
  끝점 8·타입 9) 통과, 나머지 `./...`(csi-sanity 포함) 그대로 통과. gofmt·`go vet`·staticcheck·govulncheck(호출되는 취약점 0)·`go mod verify` 깨끗, `helm lint --strict`
  ·`helm template`(--kube-version 1.34) 깨끗. 이미지 linux/arm64 `make images` 꼴로 만들어 `--help`(`--orbivisor-settings`)·사용자 65532 확인(64.7 MB).
- Rust: api `sdn_services` 새 1(읽기만 403·`network.config` 201·바꾸기도 같음) + 그 파일 6·`k8s_fence` 5 통과, orbivisorctl `k8s` 4(CCM grant 표) 통과, fmt·clippy
  `-D warnings`(api·orbivisorctl) 깨끗, `schema.d.ts` 다시 만듦(설명 두 줄). svc01은 돌리지 않음.

### 88-9 — 설계와 달라진 점
- **배치 규칙을 만들지 않는다**: 배치 규칙(`k8s-<클러스터>-cp-<zone>`·제어부 흩기)은 루트 `ClusterAdmin`이 있어야 만들 수 있어 울타리 capi 토큰으로는 안 된다.
  대신 복제 요청의 `node`로 둔다 — Machine의 `failureDomain`(zone)에 든 쓸 수 있는 노드(증인·유지 보수 아님) 중 이 클러스터 VM이 가장 적은 노드(제어부는
  `spreadControlPlane`이면 제어부 VM끼리만 셈, 같으면 이름 차례). 켠 뒤 HA·마이그레이션이 옮기는 것은 막지 않는다(규칙이 없으므로 — 열린 일).
- **capi 토큰에 `cluster.read`**: 장애 영역·노드 고르기가 읽는 `GET /nodes`는 루트 `cluster.read`가 있어야 한다. `orbivisorctl k8s credentials`의 CAPI 루트 grant를
  `k8s-read`에서 새 역할 `k8s-cluster-read`(`cluster.read`·`system.read`)로 바꿨다(Rust, 단위 시험 고침). 88-8(CCM)도 같은 역할을 더한다 — 합칠 때 `ROLES` 한 줄이 겹친다.
- **`OrbivisorTooOld`는 조건 이유**다(조건 종류가 아님): `Ready`(클러스터)·`VMProvisioned`(Machine)가 False·이 이유·빠진 기능 이름. 이유는 그 밖에 `CredentialsError`·
  `FolderError`·`LoadBalancerError`·`NameConflict`·`CloneFailed`·`WaitingFor{ClusterInfrastructure,BootstrapData,IPAddress,Machines}`·`Cloning`·`PoweringOn`.
- **울타리 레이블 값**은 자격 Secret의 `cluster`(없으면 CAPI Cluster 이름) — 폴더 기본값 `/k8s/<그 값>`, LB 이름 `k8s-<그 값>-apiserver`. status `clusterLabel`·`region`
  (`GET /cluster/features`의 이름)·`folderID`·`loadBalancer{id, name, vip, externalIP}`.
- **폴더는 공급자가 만든 것만 지운다**(리뷰 1, status `folderCreated`): `k8s credentials`가 만든 폴더는 CSI·CCM grant가 가리켜 남긴다.
- **VM 지우기는 볼륨을 남긴다**(`DELETE /vms`): 공급자가 VM의 볼륨 중 `csi.orbivisor.io/pv`가 없는 것(복제 디스크 `{vm}-{volume}`)을 status `volumes`에 적고, 지울 때
  강제 끄기 → PV 레이블 디스크 떼기 → VM 지우기 → 적은 볼륨 중 클러스터 레이블이 맞고 PV 레이블이 없는 것만 지운다.
- **`linked`**: 기본(`linkedClone: true`)은 칸을 보내지 않는다(서버가 연결할 수 있는 디스크는 연결, 나머지는 복사), `false`면 `linked: false`. devserver 저장소는 연결 복제를
  못 해 시험은 `linkedClone: false`.
- **복제 Task**: status `task`와 함께 공급자 메모리에도 둔다 — status 패치가 캐시에 늦게 닿으면 같은 Machine을 다시 복제했다(시험에서 실패 Task가 60 ms마다 쌓임).
  실패한 Task는 `CloneFailed`로 보이고 `retryAfter`(1분) 뒤 다시 복제한다.
- **빠진 칸**: `OrbivisorMachine.spec.localStorage`·`failureDomain`(영역은 Machine의 `spec.failureDomain`, 결과는 status `failureDomain`)은 만들지 않았다.
- **`ipPoolRef`는 브리지 네트워크용**: 서버가 SDN NIC의 cloud-init 주소 칸을 지운다(`strip_sdn_nic_config`, 경고) — 웹훅은 네트워크 종류를 모르니 막지 않는다. claim
  이름 `<machine>-<NIC 번호>`, Machine이 주인, 레이블 `cluster.x-k8s.io/cluster-name`, 지울 때 지움.
- **LB 멤버**: 이 클러스터 레이블·`role=control-plane`·켜진 VM의 VIP 네트워크 NIC(없으면 첫 NIC)를 클러스터마다 잠금 아래 셈하고 다르면 리스너 통째로 `PATCH`
  (Machine 조정과 Cluster 조정 둘 다 — 놓친 것을 따라잡음). 지우는 Machine의 VM은 빼고 셈.
- **부트스트랩 형식**은 `cloud-config`만(ignition은 조건 오류). providerID는 kubelet `provider-id: orbivisor://{{ ds.meta_data.instance_id }}`(복제가
  `instance_id: vm`)와 `cloud-provider: external`(CCM)로 템플릿이 넣는다.
- **꾸러미 변수**: `ORBIVISOR_URL`·`ORBIVISOR_CA_FINGERPRINT`는 쓰지 않는다(자격 Secret에 있음). kube-vip 템플릿은 `CONTROL_PLANE_ENDPOINT_IP`·`KUBE_VIP_VERSION`
  (기본 v1.0.0 — 실험실에서 확인 안 함), 모두 `POD_CIDR`·`ORBIVISOR_{CONTROL_PLANE,WORKER}_{VCPUS,MEMORY_MIB,DISK_GIB}` 기본값. `externalNetwork`는 주석(빈 기본값을
  clusterctl이 필수 변수로 셈). CRS 템플릿은 사용자가 만든 Secret `<클러스터>-orbivisor-credentials`(CSI·CCM Secret)·ConfigMap `<클러스터>-orbivisor-addons`(차트
  `helm template`)를 가리킨다. kube-vip는 `kubeadm init` 동안 `super-admin.conf`(1.29+).
- **`cluster-template-lab.yaml`도 여기서**(표에서는 88-10): 기본 템플릿 + 노드마다 `/usr/local/sbin/orbivisor-lab-install.sh <판>`(containerd·qemu-guest-agent·
  pkgs.k8s.io kubeadm·kubelet·kubectl). `k8s/images/README.md`는 하지 않았다.
- **도구 판**(`versions.env`): controller-gen v0.21.0, kustomize v5.8.1(v5.8.3은 go 1.27을 요구), setup-envtest `release-0.24` + envtest k8s 1.36.2. 이 Mac의
  kubectl 1.28 kustomize는 여러 문서 패치 파일을 못 읽어 패치를 둘로 나눴다. API 패키지는 controller-runtime `scheme.Builder`(staticcheck 폐기 경고) 대신 apimachinery.
- 웹훅: 클러스터 `endpoint`·`folder`는 못 바꾸고 `controlPlaneEndpoint`는 한 번 채움, Machine 스펙은 `providerID`를 한 번 채우는 것 말고 못 바꿈, MachineTemplate은
  `providerID` 금지.

### 88-9 리뷰 1
- 클러스터 지우기가 비어 있으면 `k8s credentials`의 폴더까지 지우려 했다(토큰에 권한이 없어 보통 실패하지만, 있으면 CSI·CCM grant의 대상이 사라짐) — 공급자가 만든
  폴더만(status `folderCreated`), 시험 단언 2.
- 끝점 LB를 status id로만 지웠다 — 만들기 응답을 잃어 id가 없으면 LB가 남는다. 이름으로도 찾아 클러스터 레이블이 맞을 때만 지움.
- 본 것(고칠 것 없음): 부트스트랩 `user_data`는 VM 보기에서 가려짐(시험 단언), 남의 VM(머신 레이블 다름)은 이어받지도 지우지도 않음(시험), 지우는 볼륨은 클러스터
  레이블을 다시 봄, 자격 없는 클러스터 지우기는 Orbivisor 객체를 남기고 끝냄(로그), Secret 읽기는 클러스터 전체(CAPI 공급자 관례), 쓰지 않던 함수 둘 지움(staticcheck).
- 남은 것: 배치 고정(위), kube-vip 판·실험실 템플릿은 88-11 e2e에서 확인, ClusterClass 꾸러미 없음, `clusterctl move` 안 해 봄.

### 88-9 시험
- 이 Mac(go 1.26.11): `api/v1alpha1` 단위 7(클러스터 검증 11경우·Machine 검증 11경우·바꾸기·기본값·웹훅 오류), `internal/controller` 단위 8(장애 영역·노드 고르기
  6경우·주소·멤버 NIC·멤버 견주기·이유 5경우·LB 이름·고정 주소) + OpenAPI 맞춤 1(끝점 13·스키마 7), **envtest(k8s 1.36.2) + devserver** 5 — 클러스터·Machine 일생
  (LB 레이블·VIP 끝점·장애 영역·Ready·웹훅 기본값 → 부트스트랩 전 VM 없음 → 복제(레이블·cloud-init `instance_id: vm`·hostname·SCSI·폴더·메모리·디스크 2 GiB)·켜짐·
  providerID·주소·LB 멤버 → CSI PV 붙인 채 지우기: VM·복제 디스크 지움, PV 남음, 멤버 0 → 클러스터 지우기: LB 지움, 자격 폴더 남음)·이름 충돌(남의 VM 그대로)·옛 서버
  (`--without-feature volume-snapshots` → `OrbivisorTooOld`)·IPAM(claim 기다림 → `IPAddress` → cloud-init 고정 주소 → 지우면 claim 지움)·웹훅(끝점 없음·스펙 바꾸기 거절,
  providerID 한 번), `templates` 3(clusterctl v1.14.4 `generate cluster --from` 네 템플릿 고정물 + Orbivisor 객체 검증, kustomize 빌드 = `infrastructure-components.yaml`·
  레이블·컨테이너 `manager`·CRD 4, metadata) — 24 통과. 모듈 전체 `go test ./...`(88-5·88-6 포함) 통과. gofmt·`go vet`·staticcheck·govulncheck(호출되는 취약점 없음)·
  `go mod verify` 깨끗, `make generate`가 같은 파일을 냄, 이미지 `orbivisor-capi` linux/arm64 빌드.
- Rust: `orbivisorctl` `cargo fmt --check`·clippy `-D warnings`·`k8s` 단위 4 통과. svc01 일반 시험은 돌리지 않았다(이 기록 뒤 — Rust 바뀜은 `orbivisorctl` 한 파일).

### 88-11 — 설계와 달라진 점
- **CAPI 끝점 LB 폴더**: `k8s credentials`의 CAPI 토큰은 `--lb-network` 폴더에서만 LB를 만들 수 있는데 `OrbivisorCluster`에 폴더 칸이 없어 루트에 만들려다 400
  `folder_required`였다(88-9 envtest는 루트 grant라 못 봄). `spec.endpoint.loadBalancer.folder`(경로·id, `FolderByPath`)·템플릿 변수 `ORBIVISOR_LB_FOLDER`(셋 모두,
  필수)를 더하고 envtest는 네트워크 폴더에만 `k8s-lb` grant로 바꿔 단언.
- **CAPI 토큰의 바깥 네트워크**: 끝점 LB의 `externalNetwork`도 공급자 네트워크의 `network.assign`이 필요한데 CAPI grant에 `--external-network`가 빠져 403이었다
  — CCM과 같이 `--network`·`--external-network`마다 `k8s-assign`(Rust 단위 시험 고침). 저장 자료형은 그대로라 `data-format.txt`는 판단 주석만.
- **CAPI 이미지 이름**: clusterctl v1.14가 `orbivisor-capi:dev`를 "repository name must be canonical"로 거절 — 기본값 `docker.io/library/orbivisor-capi:dev`.
- **노드 이미지**: 설계의 `volume download --template`은 없다. 있는 명령 넷(`volume import|download --source-format qcow2` → `vm create --disk` → `vm set --guest-agent on`
  → `template convert`)으로 쓰고 실험실에서 그대로 했다(`k8s/images/README.md`). `scsi_controller`는 템플릿이 아니라 공급자가 복제마다 단다. image-builder 산출물은
  실험실에서 만들지 않았다(클라우드 이미지 + `-lab` 템플릿).
- **e2e가 노드에 이미지를 넣는 길**: 게시하지 않으므로 `E2E_NODE_IMAGES_URL`(`docker save` 묶음)을 `-lab`의 설치 줄 뒤 `ctr images import`로 덧붙이고, 끝점에
  `externalNetwork`를 더한다(clusterctl이 주석을 지우고 키를 정렬하므로 `    loadBalancer:` 줄로 찾음). 관리 클러스터는 kind(svc01 root podman).
- 시험 정리: 중간 단계가 실패하면 클러스터만 지워 CSI·CCM이 없어진 뒤라 PV·스냅샷·서비스 LB가 남았다 — 네임스페이스 지우기 정리를 먼저 등록(성공했으면 건너뜀).

### 88-11 실험실 e2e (2026-12-06, svc01·svc02 Rocky 10 aarch64 TCG)
- 배포: 이 가지 7bc1dbe3 빌드(svc01·svc02, 기능 넷 확인 — 빌드 4분 16초). 준비: svc01 NFS 풀 `e2e-nfs`, NAT 브리지 `k8sbr0`의 공급자 네트워크 `e2e-ext`, 라우터 뒤 SDN
  `e2e-k8s`, 네트워크 폴더 `/k8s-e2e`, Ubuntu 24.04 arm64 클라우드 이미지 템플릿, kind v0.33.0 관리 클러스터(만들기 33초, `clusterctl init` 처음 약 50초). 노드: 제어부
  2560 MiB·작업 2048 MiB·10 GiB(줄임). `orbivisorctl`은 고친 판(846d49b2)을 svc01에서 빌드해 썼다.
- 실행 6번 — 앞 다섯은 고친 것을 찾았다: (1) clusterctl 정식 이름, (2) `patchClusterYAML`(주석이 사라짐), (3) 끝점 LB 폴더 400, (4) 끝점 바깥 VIP 403, (5) 차트를
  macOS tar로 옮긴 `._*` 파일이 CRD로 읽힘(환경 탓, 저장소 무관), (6) 울타리 볼륨의 빈 format 400(시험 탓) — 그 실행에서 울타리 전 단계는 모두 통과했다.
- **마지막 실행 통과**(`--- PASS: TestWorkloadCluster (1914.77s)`, 04:12~04:44 KST):

| 단계 | 결과 | 시간 |
|---|---|---|
| `clusterctl init`(이미 깔림) | 통과 | 2초 |
| 제어부 초기화(복제·켜기·부팅 때 패키지 설치·kubeadm) | 통과 | 8분 42초 |
| CNI(flannel)·Secret·CCM·CSI 차트 | 통과 | 33초 |
| 노드 2 Ready + CCM 초기화(providerID `orbivisor://<vm>`, uninitialized 테인트 없음) | 통과 | 7분 6초 |
| PVC 쓰기·읽기(붙이기 → WWN으로 찾기 → 마운트, busybox 받기 포함) | 통과 | 1분 22초 |
| 온라인 늘리기 1 → 2 GiB(`df`) | 통과 | 1분 25초 |
| VolumeSnapshot 준비 | 통과 | 10초 |
| 스냅샷에서 PVC + 읽기 | 통과 | 21초 |
| 블록 PVC(`dd`) | 통과 | 10초 |
| MachineDeployment 1 → 2 + 새 노드 초기화 | 통과 | 8분 26초 |
| 다른 노드 VM에 PVC 다시 붙이기(떼기 → 붙이기, 볼륨 사용자 확인) | 통과 | 32초 |
| `type: LoadBalancer` → Orbivisor LB(바깥 VIP 10.78.0.52) + curl | 통과 | 11초 + 7초 |
| MachineDeployment 2 → 1 + curl | 통과 | 40초 + 20초 |
| 울타리: B 클러스터 CSI 토큰의 볼륨을 A의 CSI 토큰이 지우기·붙이기 → 403 | 통과 | — |
| 네임스페이스 지우기 → PV·스냅샷·서비스 LB 0 | 통과 | 0초(지우기 기다림 뒤) |
| 클러스터 지우기 → 레이블 VM·볼륨·LB 0 | 통과 | 24초 |
| 자격(사용자·토큰·grant·`k8s-*` 역할·폴더) 정리 | 통과 | — |

- 확인된 것: aarch64 `virt` 게스트에서 CSI 노드 id(DMI `product_uuid`) = VM id이고 붙인 LUN을 WWN으로 찾음, 끝점 LB 바깥 VIP로 관리 클러스터가 API 서버에 닿음,
  새 노드의 PV 노드 친화(영역)는 CCM이 레이블을 붙인 뒤 맞음(몇 초 `FailedScheduling`).
- 확인하지 않은 것: x86(탐침 `k8s-kvm` — 돌리지 않음), kube-vip·CRS 템플릿, image-builder 이미지, `externalTrafficPolicy: Local`, 노드 로컬 풀, 제어부 3, 업그레이드
  롤링, 실행 중 가운데 떼기(서버 시험만), RBD·LVM·ZFS 풀(NFS만).
- 정리: 작업 클러스터·kind·자격 셋(e2e·e2e-b)·PV·스냅샷·LB·템플릿·볼륨·라우터·네트워크 둘·네트워크 폴더·풀·svc01 physnet·게이트웨이·관리자 토큰, svc01 NFS 내보내기·
  `nfs-server` 멈춤(원래 꺼짐)·브리지·nft 표(`k8se2e`·podman의 `netavark`)·firewalld·`ip_forward` 0·podman(`dnf history undo`)·컨테이너 저장소·`~/e2e` 모두 지움. 실패한
  실행 뒤 남은 PV 셋·스냅샷·LB는 손으로 지웠다. 실험실 VM은 `test-vm`·`sus78`만 남음.

### 88-11 시험
- 이 Mac: `cargo fmt --check`·clippy `--workspace --all-targets -D warnings` 깨끗, `orbivisorctl` `k8s` 4·`orbivisord` `data_format` 3·driver
  `sweep_stops_leftover_helpers_and_removes_their_files` 통과. `make -C k8s fmt vet lint vuln charts test-devserver`(e2e 태그 vet·staticcheck 포함) 통과 — controller envtest
  24.8초(끝점 LB 폴더 단언), templates 고정물. 웹은 바뀌지 않음.
- svc01 일반 시험(0eeee02c, 실험실 e2e를 마친 뒤): fmt·clippy·test·test-api·starve·scale·storage-dir·storage-api·vmware·vmware-nbd·vmware-qemu·devserver·
  declarative-qemu 13단계 모두 ok, 5,642 통과·0 실패 — 88-9 때 test 단계를 떨어뜨린 `sweep_stops_leftover_helpers_and_removes_their_files`도 통과.

### 88-11 열린 일
- 탐침 `k8s-kvm`(x86 KVM)을 `ci-probe/**` 가지에서 한 번 돌리기 — 작업은 만들었지만 돌려 보지 않았다(`kvm-host.sh` 포함).
- main 합치기와 GitHub CI(`k8s`·`terraform`·`check`) — 이 가지는 밀지 않았다.
- 실험실 배포판은 7bc1dbe3 빌드다. 846d49b2(CLI grant)는 svc01에서 따로 빌드한 `orbivisorctl`로만 썼고 노드 패키지에는 없다.
- 확인하지 않은 것(위 목록), 배치 고정(88-9), 자격 꾸러미 지우기 명령 없음, 레지스트리 게시.
