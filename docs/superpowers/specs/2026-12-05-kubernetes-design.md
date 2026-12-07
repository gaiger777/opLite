# 쿠버네티스 연동 — "Orbivisor 위에 쿠버네티스 클러스터를 세우고, PV·LoadBalancer를 Orbivisor가 대 준다" (설계)

상위 설계: 계획 54 핫플러그(`HotplugLayout`·`vm-hotplug` Task), 계획 57 cloud-init(NoCloud), 계획 58 템플릿·링크드 클론·이미지 라이브러리,
계획 62·83 폴더·권한·토큰 범위, 계획 65~67 SDN(OVN)·부하 분산, 계획 73 선언형 적용·Terraform 공급자(`terraform/` Go 모듈·`orbivisor-devserver`),
계획 79 데이터 형식·섞인 판, 계획 85 화면 틀(T1~T5).

주인의 방향(2026-11-25 로드맵, 고정): **"Kubernetes integration (CSI driver + Cluster API provider)"**. 남은 작업 문서의 다음 로드맵 첫 줄
"K8s → flow→SG → fleet → energy". 주인은 물음 없이 권고안으로 끝까지 나아가길 바란다 — 결정은 이 문서에 적고 물음은 §18에 둔다.

목표: (1) 쿠버네티스 클러스터의 노드가 Orbivisor VM일 때 **PVC가 Orbivisor 볼륨**으로 만들어지고 붙고 늘고 스냅샷·복제되며(CSI 드라이버),
(2) 노드의 정체·주소·영역과 **`type: LoadBalancer` 서비스가 Orbivisor 부하 분산기**로 이어지고(클라우드 컨트롤러 매니저, CCM),
(3) **Cluster API**로 `kubectl apply` 한 번에 Orbivisor 위 쿠버네티스 클러스터가 템플릿에서 복제되어 서고 늘고 줄고 업그레이드되며(CAPI 인프라 공급자),
(4) 이 셋이 **클러스터마다 범위를 좁힌 토큰** 하나씩으로만 움직여 다른 클러스터·다른 사용자의 VM·볼륨을 건드릴 수 없게 한다.
쿠버네티스를 Orbivisor 안에 넣지 않는다(§3.2).

## 1. 지금 있는 것(조사 2026-12-05, main `0bb16555`)

### 1.1 볼륨 — 붙이기·떼기 끝점이 없다
- 볼륨 끝점(`crates/orbivisor-api/src/volumes.rs`): `POST /volumes`(`create_volume` :242 — 리소스 + `VolumeCreate` Task, 202. `spec.base`는 400 :226),
  `DELETE /volumes/{key}`(:774 — 409 `volume_in_snapshot`·`volume_is_template`·`volume_has_clones`), `POST /volumes/{key}/resize`(:940 — 늘리기만,
  512 배수, `ResizeRequest{size_bytes}` :929, 도는 VM은 `block_resize` — `orbivisor-driver/src/hypervisor.rs:392`), `flatten`(:1015)·`import`(:402)·
  `download`(:619 — URL에서 qcow2·raw·vmdk, 체크섬, 템플릿까지). 목록·하나는 `list_and_get!`(`resources.rs:352-360`).
- **붙이기·떼기는 VM 스펙 통째 바꾸기**다: `PUT /vms/{key}`(`update_vm`, `vms.rs:1418`)로 `spec.disks[]`(`DiskSpec{volume(이름), bus, boot_order}`,
  `orbivisor-types/src/vm.rs:842`)를 고친다. 도는 VM이면 200과 머리 **`orbivisor-task`**(:1423)에 `vm-hotplug` Task. 규칙(:1387-1397): virtio-blk만,
  **끝에 더하기만**, 핫플러그로 더한 디스크만 **끝에서부터** 뗄 수 있다(가운데·켤 때 있던 디스크는 409 `vm_running`), 빈 자리 없음 409
  `hotplug_unavailable`, 핫플러그 중 409 `vm_busy`, 다른 VM에 붙은 볼륨 409 `volume_in_use`(:86, :461).
- 켤 때 두는 빈 PCIe 루트 포트는 **8개**(`HOTPLUG_PORTS`, `orbivisor-types/src/runtime.rs:132`) — 디스크와 NIC가 나눠 쓴다.
- **게스트가 디스크를 알아볼 길이 없다**: 보통 디스크는 `virtio-blk-pci,drive=…,id=disk{i}-dev`로 **serial이 없다**(`orbivisor-qemu/src/cmdline.rs:295-304`,
  핫플러그 `orbivisor-driver/src/qemu.rs:2544-2546`도). `serial=opl-disk{i}`는 파일 복원 도우미 VM뿐(`cmdline.rs:786`). WWN 없음. 버스는
  `VirtioBlk`·`Sata`(`vm.rs:868`) — virtio-scsi는 aarch64 `virt`의 CD·씨앗 ISO에만(`cmdline.rs:409`).
- QEMU에 `-uuid <VM id>`(`cmdline.rs:136`)를 준다 — 게스트의 DMI `product_uuid` = Orbivisor VM id.

### 1.2 스냅샷·복제 — VM 단위뿐
- 스냅샷은 **VM마다**(`GET/POST /vms/{key}/snapshots`, `revert`, `DELETE` — `snapshots.rs:596-912`). 볼륨 하나의 스냅샷·스냅샷에서 새 볼륨·볼륨 복제
  끝점은 없다. 풀마다 되나(`pool_kind_supports_snapshots`, `storage.rs:345`): Dir·NFS는 qcow2, LVM-thin·ZFS·RBD는 raw, 공유 LVM은 안 됨.
- VM 복제 `POST /vms/{key}/clone`(`snapshots.rs:949`, 202 Task): `CloneRequest{name, snapshot, pool, linked, node, vcpus, memory_mib, nics, disks,
  ips, cloud_init, start, folder, cpu_*}`(:60) — **`labels`가 없다**. 링크드 클론은 템플릿에서 같은 풀 안에서만(`tasks/clone.rs:117`).

### 1.3 VM·노드·주소
- 모든 리소스 봉투에 `labels: BTreeMap<String,String>`(`resource.rs:16`), 만들기·바꾸기 요청이 받는다(`vms.rs:1269`, :1460). 배치 규칙이 `vm_tag`·
  `node_tag`(`key=value`)로 고른다(`placement.rs:102-118`). VM에 tags·annotations 칸은 없다.
- 노드에 영역(zone)·랙·지역 칸이 **없다**(`NodeSpec`, `node.rs:20`) — 자유 레이블(예: `zone=rack-a`)뿐.
- `VmStatus`(`vm.rs:929`)에 **IP 칸이 없다**. SDN이 준 주소는 `NicSpec.ips`, 게스트 에이전트 주소는 살아 있는 질의 `GET /vms/{key}/guest`
  (`guest.rs:200`, `guest-network-get-interfaces`).
- `POST /vms`는 201 동기(`vms.rs:1238`), 켜기·끄기는 `POST /vms/{key}/actions/{start|stop|reboot}`(202 Task, `vms.rs:2248`), 지우기는 끈 VM만
  (`vms.rs:2106`, 볼륨은 그대로). `{key}`는 id 또는 이름(이름이 UUID 꼴이면 거절 — `resources.rs:124`).

### 1.4 cloud-init
- `CloudInit`(`orbivisor-types/src/cloud_init.rs:54`): `hostname, user, password, ssh_keys, networks[], dns, user_data(날 것 — 만든 것을 바꿔 씀, :81),
  vendor_data`. meta-data 입력은 없고 `instance-id = "iid-" + 내용 해시`(:374-387) — **VM id가 아니다**. NoCloud ISO를 켤 때마다 다시 만든다.

### 1.5 인증·권한·토큰
- `Authorization: Bearer opl_<id>_<secret>`(`orbivisor-api/src/auth.rs:44, :169`). `ApiTokenSpec{user, secret_hash, scope: Option<TokenScope>}`
  (`orbivisor-types/src/auth.rs:142`) — 토큰 권한 = 주인 권한 ∩ 범위, `TokenScope{privileges, targets: [Root|Folder{id}|Object{kind,id}]}`
  (`authz.rs:624`, `GrantTarget` :502). **만료 칸 없음**, 범위 토큰은 토큰을 못 만듦, 사용자마다 토큰 수 상한(`users.rs` ~:760). 서비스 계정은 없다 —
  역할 `None` 사용자 + 폴더 grant가 그 몫이다. 권한 30개(`authz.rs:67-111`) — 디스크만 붙이는 권한은 없고 `vm.config`가 스펙 전부를 바꾼다.

### 1.6 멱등·동시성·watch
- `Idempotency-Key` 같은 머리는 **없다**. 종류마다 이름이 하나라 같은 이름 만들기는 409 `name_taken`(`error.rs:110-112`) — 이것이 멱등 열쇠다.
  `If-Match: <revision>`(`resources.rs:112`) 틀리면 412 `revision_mismatch`, `Orbivisor-Min-Revision`(읽은 쓰기 보장, `lib.rs:178-184`).
- `GET /api/v1/watch?kinds=…&since=` WebSocket(`watch.rs:115`), 목록-다음-watch, 메모리 1024 사건.
- Task: `GET /tasks/{key}`, `TaskState = Pending|Running|Succeeded|Failed`(`task.rs:633`).

### 1.7 부하 분산·SDN
- `/load-balancers`(`load_balancers.rs:808-1156`), `LoadBalancerSpec{folder, network(IPv4 서브넷 + 라우터가 있는 오버레이 SDN 네트워크), vip(풀에서),
  external{network, ip}, listeners[≤16]{protocol tcp|udp, port, members[≤64]{vm+mac | ip, port}, health{interval, timeout, rise, fall}}, affinity_secs}`
  (`load_balancer.rs:29-170`). OVN 위, IPv4, TCP SYN·UDP 건강 검사(HTTP 검사 없음).

### 1.8 같은 저장소의 Go — Terraform 공급자
- `terraform/`(모듈 `github.com/gaiger777/opLite/terraform`, `go 1.26.0`·`toolchain go1.26.11`), 손님 `internal/client`(Bearer, Task 기다리기,
  `Orbivisor-Client: terraform/{판}`), 스키마 맞춤 시험(OpenAPI `GET /api/v1/openapi.json`), 수용 시험은 `orbivisor-devserver`(가짜 하이퍼바이저·
  메모리 스토리지 — QEMU 없이 VM이 켜짐까지)에 대해, GitHub 작업 `terraform`(`go vet`·`staticcheck`·`govulncheck`·`go mod verify`). 계획 73 §10.1이
  "공급자는 얇은 층이고 Go 생태계 도구를 그대로 쓴다"로 Go를 골랐다 — 이 계획도 같은 판단(§5).
- 저장소에 쿠버네티스·CSI 코드는 없다. 노드 코어 설계(`2026-10-20-opl-node-core-design.md:65`)가 KubeVirt를 **바탕으로 쓰는 것**을 버렸다 — 이 계획은
  그 판단을 바꾸지 않는다(쿠버네티스는 Orbivisor 위 손님).

## 2. 조사 — 다른 하이퍼바이저는 어떻게 하나 (2026-12-05)

| | Proxmox (커뮤니티) | vSphere | KubeVirt | Orbivisor 계획 88 |
|---|---|---|---|---|
| CSI | `sergelogvinov/proxmox-csi-plugin` v0.23(Go). virtio-scsi 필수, 디스크마다 PV 이름에서 뽑은 NAA-5 **WWN** → `/dev/disk/by-id/wwn-0x…`. 로컬 풀은 `topology.kubernetes.io/zone=<PVE 노드>`에 묶음, 공유 풀은 `region` 안 어디나. 기본 노드당 24개 | vSphere CSI v3.8(Go). 디스크 UUID → `wwn-0x…`(`disk.EnableUUID`), 노드 id = DMI의 VM UUID | 디스크 serial = DataVolume UID, `lsblk SERIAL`로 찾음. 핫플러그 기능 게이트 필요 | virtio-scsi + 볼륨 id에서 뽑은 **serial·WWN**, 노드 id = DMI `product_uuid` = VM id(§8) |
| CCM | `proxmox-cloud-controller-manager` v0.16 — providerID `proxmox://<region>/<vmid>`, zone = PVE 호스트, instance-type `2VCPU-2GB`, LB 없음 | vSphere CPI(노드만), LB는 NSX/AVI 따로 | — | providerID `orbivisor://<vm-id>`, zone = 노드 레이블, **LB = Orbivisor 부하 분산기**(§9) |
| CAPI | `ionos-cloud/cluster-api-provider-proxmox`(CAPMox) v0.9 — 템플릿 복제(`full: true`), cloud-init을 **ISO 주입**, IP는 in-cluster IPAM 공급자, 제어부 끝점은 kube-vip, providerID `proxmox://<biosUUID>` | CAPV v1.17 | CAPK v0.11 — providerID `kubevirt://<이름>` | 템플릿 링크드 클론 + 기존 NoCloud, IP는 SDN IPAM/DHCP, 끝점은 Orbivisor LB 또는 kube-vip(§10) |
| 언어 | 모두 Go | Go | Go | Go(§5) |
| 자격 | 구성 요소마다 사용자·토큰, 최소 역할(CSI: `VM.Config.Disk Datastore.Allocate…`, CCM: `VM.Audit VM.GuestAgent.Audit`), CAPMox는 풀 `/pool/capi`에만 VM 관리 | | split 모델(손님 클러스터에 기반 자격을 두지 않음) | 클러스터마다 폴더 + 구성 요소마다 범위 토큰 + **레이블 울타리**(§7.5) |

표준(2026-12 판):
- **CSI 스펙** v1.14.0(2026-11-17). Identity(`GetPluginInfo`·`GetPluginCapabilities`·`Probe`), Controller(`ControllerGetCapabilities`·`ValidateVolumeCapabilities` 필수,
  나머지는 능력으로), Node(`NodePublish/Unpublish`·`NodeGetCapabilities`·`NodeGetInfo` 필수, stage는 선택). `CreateVolume`·`DeleteVolume`·`ControllerPublish`는
  **반드시 멱등**, 같은 이름의 맞지 않는 볼륨은 `ALREADY_EXISTS`. 토폴로지는 `NodeGetInfo.accessible_topology`(구간 키·값)와 `CreateVolume.accessibility_requirements`.
  붙이기 흐름: provisioner → PV, 스케줄러가 노드 → `VolumeAttachment` → attacher가 `ControllerPublishVolume(volume, node)` → `publish_context` → kubelet `NodeStage`·`NodePublish`.
- **사이드카**(2026-11-23 모두 새 판): external-provisioner v6.4.1(k8s 1.34+, CSI 1.0~1.13), attacher v4.13.1, resizer v2.3.1, snapshotter v8.7.1, node-driver-registrar v2.18.1,
  livenessprobe v2.20.1, csi-test(csi-sanity) v5.6.0.
- **Cluster API** 안정 v1.14.4(2026-11-03), v1.15.0-rc.1(관리 클러스터 1.34~1.37, 작업 클러스터 1.32~1.37). v1.11에서 **v1beta2 계약**, v1beta1은 v1.16에서 내림 예고 —
  v1beta2만 짓는다. InfraMachine: `spec.providerID`, `status.initialization.provisioned`, 선택 `status.addresses`·`failureDomain`, 조건으로 문제 알림, 부트스트랩 비밀이
  생길 때까지 기다림, CRD에 레이블 `cluster.x-k8s.io/v1beta2`. InfraCluster: `spec.controlPlaneEndpoint{host, port}`, `status.initialization.provisioned`,
  `status.failureDomains`는 **목록**`{name, controlPlane, attributes}`. clusterctl: `metadata.yaml`(`releaseSeries` → 계약), `infrastructure-components.yaml`
  (Namespace 하나, 컨테이너 이름 `manager`, 레이블 `cluster.x-k8s.io/provider: infrastructure-<이름>`), `cluster-template[-flavor].yaml`.
- **CCM** `k8s.io/cloud-provider`: `InstancesV2{InstanceExists, InstanceShutdown, InstanceMetadata}`(ProviderID·InstanceType·NodeAddresses·Zone·Region·AdditionalLabels),
  `LoadBalancer{GetLoadBalancer, GetLoadBalancerName, EnsureLoadBalancer, UpdateLoadBalancer, EnsureLoadBalancerDeleted}`, `Zones`는 낡음. kubelet은 `--cloud-provider=external`.
  `LoadBalancerClass`가 있으면 기본 LB 공급자는 그 서비스를 건너뛴다.
- **노드 이미지** image-builder v0.1.55(Packer 1.9.5 + Ansible + Goss) — `qemu`·`raw` 산출물을 템플릿으로 가져오는 길이 가장 짧다.
- **시험** csi-sanity(gRPC 소켓에 대고), envtest(etcd + kube-apiserver만, kubelet 없음), kind v0.33(`kindest/node` arm64 이미지 있음).
- **Rust**: kube-rs v5.2(컨트롤러·CRD는 됨), CSI는 생성 바인딩뿐(tonic으로 직접 생성 가능), **CAPI 라이브러리(util·conditions·patch·clusterctl)는 Go뿐**.

## 3. 목표·목표 아님

### 3.1 목표
1. **CSI**(`csi.orbivisor.io`): 동적 만들기·지우기, 붙이기·떼기(핫플러그), 파일 시스템(ext4·xfs)과 **블록** 모드, 접근 방식 RWO·RWOP(`SINGLE_NODE_SINGLE_WRITER`·
   `SINGLE_NODE_MULTI_WRITER`), 온라인 늘리기, 스냅샷(`VolumeSnapshot`)·스냅샷에서 만들기·PVC 복제, 용량(`GET_CAPACITY`)·토폴로지, 볼륨 통계, 노드당 상한.
2. **CCM**: 노드 초기화(providerID·주소·instance-type·zone·region 레이블), 노드 생명(지워진 VM → Node 지움, 꺼진 VM → `shutdown` 오염), `type: LoadBalancer` →
   Orbivisor 부하 분산기(안쪽 VIP + 선택 바깥 VIP, TCP·UDP, 건강 검사), `LoadBalancerClass` 존중.
3. **CAPI 인프라 공급자**(`infrastructure-orbivisor`): `OrbivisorCluster`·`OrbivisorMachine`·`OrbivisorMachineTemplate`·`OrbivisorClusterTemplate`(v1beta2 계약),
   템플릿 링크드/전체 클론, kubeadm 부트스트랩 cloud-init, 제어부 끝점(Orbivisor LB 또는 kube-vip), 장애 영역(노드 `zone` 레이블), 배치 규칙으로 제어부 흩기,
   MachineDeployment 늘리기·줄이기·롤링 업그레이드, MachineHealthCheck가 바꾼 VM 지우기, clusterctl 꾸러미.
4. **Orbivisor 서버**에 위 셋이 기대는 것을 더한다(§7): 디스크 serial·WWN과 virtio-scsi 버스, 볼륨 붙이기·떼기 끝점(가운데 떼기), 볼륨 스냅샷·복제, cloud-init
   instance-id = VM id, 복제의 레이블, 토큰 만료·이름·**레이블 울타리**, 새 권한 `vm.disk`, 자격 꾸러미 CLI.
5. **노드 이미지** 만드는 길(image-builder `qemu` → 템플릿)과 실험실용 빠른 길(클라우드 이미지 + 부트스트랩 때 설치).
6. **웹**: 레이블로 묶은 읽기 전용 "쿠버네티스" 보기(클러스터 → VM·볼륨·LB), VM·볼륨 상세에 "쿠버네티스가 관리" 칩.
7. 진짜 쿠버네티스 없이 CI에서 도는 시험(csi-sanity·envtest·devserver)과 실험실 e2e.

### 3.2 목표 아님
- Orbivisor 안에 쿠버네티스를 넣기(관리형 k8s 제어부를 데몬이 돌리기, KubeVirt처럼 VM을 파드로) — 쿠버네티스는 손님이다.
- RWX(여러 노드 동시 쓰기) 볼륨 — 블록 공유 파일 시스템이 없다. NFS 풀이 있으면 상류 `csi-driver-nfs`를 쓰라고 안내한다.
- 볼륨 줄이기(계획 87 결정 8과 같음), `ControllerModifyVolume`(QoS 바꾸기 — 볼륨 QoS가 아직 없음), 볼륨 상태 감시 RPC(알파).
- CCM `Routes`(파드 경로) — CNI 오버레이(Cilium·Calico VXLAN)를 쓴다.
- HTTP 건강 검사·L7 LB, IPv6 LB(Orbivisor LB가 IPv4·TCP/UDP뿐 — §9.3).
- 손님 클러스터 안의 이름 해석·인그레스·인증서·모니터링 묶음(사용자 몫).
- 자체 Packer 빌더(이미지는 image-builder `qemu` 산출물을 가져온다), Talos·Flatcar 공식 지원(cloud-init을 쓰는 배포판이면 되나 시험하지 않음).
- 레지스트리 게시(컨테이너 이미지 ghcr·Helm 저장소·clusterctl 공급자 목록 등록) — 계획 73의 Terraform 게시처럼 사용자 몫(§18).

## 4. 전체 그림

```mermaid
graph LR
  subgraph mgmt["관리 클러스터 (kind·k3s·기존 k8s)"]
    CAPI["CAPI 핵심 + kubeadm 부트스트랩·제어부"]
    CAPO["orbivisor-capi-controller<br/>OrbivisorCluster·OrbivisorMachine"]
  end
  subgraph orb["Orbivisor 클러스터"]
    API["/api/v1 (REST + watch)"]
    VMS["VM (폴더 /k8s/<클러스터>)<br/>레이블 k8s.orbivisor.io/cluster"]
    VOL["볼륨 pvc-…"]
    LB["부하 분산기 (OVN)"]
  end
  subgraph wl["작업 클러스터 (Orbivisor VM 위)"]
    CSIC["orbivisor-csi controller<br/>+ provisioner·attacher·resizer·snapshotter"]
    CSIN["orbivisor-csi node (DaemonSet)<br/>자격 없음"]
    CCM["orbivisor-ccm"]
  end
  CAPO -- "토큰 capi (폴더 /k8s/c1)" --> API
  CSIC -- "토큰 csi (레이블 울타리)" --> API
  CCM -- "토큰 ccm" --> API
  API --> VMS & VOL & LB
  CSIN -. "DMI product_uuid · /dev/disk/by-id/wwn-0x…" .-> VMS
```

- 관리 클러스터는 사용자가 고른다(kind·k3s·기존 클러스터). CAPI 공급자만 거기서 돈다.
- 작업 클러스터 안에는 CSI·CCM이 돈다. **CSI 노드 플러그인은 Orbivisor 자격이 없다** — 노드 id는 DMI에서, 디스크는 WWN으로 찾는다(§8.4). 자격은 컨트롤러 파드
  둘(CSI 컨트롤러·CCM)의 Secret에만 있다.
- Orbivisor 쪽에는 새 리소스 종류가 하나(`VolumeSnapshot` — §7.3)뿐이고 "쿠버네티스 클러스터" 리소스는 두지 않는다 — 클러스터는 **폴더 + 레이블**이다(웹 보기도 레이블로 묶음).

## 5. 언어와 자리 (결정 1)

**채택: 같은 저장소의 `k8s/` 아래 Go 모듈 하나**(`github.com/gaiger777/opLite/k8s`), 실행 파일 셋과 손님 하나.

```
k8s/
  go.mod                      # go·toolchain은 terraform/과 같은 줄(1.26.x), 의존성은 따로
  cmd/orbivisor-csi/          # 한 실행 파일, --mode=controller|node
  cmd/orbivisor-ccm/
  cmd/orbivisor-capi/         # controller-runtime manager (컨테이너 이름 manager)
  internal/orbclient/         # Orbivisor REST 손님 — Task 기다리기·오류 코드·Orbivisor-Client 머리·CA 지문
  internal/orbtest/           # orbivisor-devserver를 자식으로 띄우는 시험 바탕(TestMain)
  internal/naming/            # providerID·레이블·serial·WWN·볼륨 이름 — 셋이 함께 씀 (§6)
  pkg/csi/  pkg/ccm/  api/v1alpha1/ (CAPI CRD 타입)  internal/controller/ (CAPI)
  config/  charts/orbivisor-csi/  charts/orbivisor-ccm/  templates/ (clusterctl)  images/ (노드 이미지)
  test/e2e/                   # 실험실 e2e (빌드 태그 e2e)
```

- **까닭**: CAPI 계약 도구(util·conditions·patch helper·clusterctl 꾸러미)가 Go에만 있고, CCM의 노드 컨트롤러는 `k8s.io/cloud-provider`가 통째로 준다(Rust면 노드
  초기화·생명 컨트롤러를 다시 짜야 함). CSI는 Rust(tonic)로도 되지만 세 구성 요소가 손님·이름 규칙·시험 바탕을 나누는 값이 더 크다. 참고 구현(Proxmox CSI·CCM,
  CAPMox, CAPV, CAPK)이 모두 Go라 기여자·운영자가 아는 꼴이다. 계획 73이 이미 두 번째 언어 Go와 CI 작업을 들였다(§1.8).
- **모듈 하나(terraform/과 따로)**: terraform-plugin-framework와 `k8s.io/*`·controller-runtime 의존 나무가 겹치지 않아 한 모듈이면 판 맞추기만 어렵다.
  `k8s/` 안에서 셋을 한 모듈로 두면 `naming`·`orbclient`를 판 어긋남 없이 나눈다. 손님은 terraform 것을 복사하지 않고 OpenAPI에서 필요한 끝점만 손으로(계획 73과
  같은 판단 — 생성기 `oapi-codegen`은 utoipa 산출물의 `oneOf` 꼬리표 갈래에서 쓸 만한 Go를 못 낸다; 88-5에서 다시 확인, 되면 바꿈).
- **버림 — Rust(kube-rs + tonic)**: CAPI 계약을 손으로 다시 짓고 계약 판이 오를 때마다 따라가야 한다. **버림 — 따로 저장소**: 서버 API와 같은 커밋에서 바꾸고
  시험해야 하는 고리(붙이기 끝점·serial·레이블 울타리)가 많다. 게시만 따로 하면 된다.
- 대가: Go 의존이 크다(client-go·controller-runtime·cloud-provider·CAPI) — `govulncheck`·`go mod verify`·라이선스(모두 Apache-2.0) 확인을 CI 작업에 둔다.
  컨테이너 이미지(distroless static, `linux/amd64`·`linux/arm64`)는 CI가 만들기만 하고 올리지 않는다.

## 6. 하나로 맞춘 이름 (결정 2)

Proxmox 쪽은 CSI·CCM·CAPMox의 providerID 꼴이 서로 달라 함께 쓰기 어렵다(§2). Orbivisor는 `k8s/internal/naming` 한 곳에서 정하고 세 구성 요소가 함께 쓴다.

| 무엇 | 값 | 비고 |
|---|---|---|
| providerID | `orbivisor://<vm-uuid>` | VM id는 이름을 바꿔도·옮겨도 그대로. 게스트는 `/sys/class/dmi/id/product_uuid`(소문자로)에서 안다. 여러 Orbivisor 클러스터는 region으로 가른다 |
| CSI 노드 id | `<vm-uuid>` | 같은 값. `NodeGetInfo`가 DMI에서 읽음 |
| CSI 볼륨 id | `<volume-uuid>` | 이름이 아니라 id(이름 바꾸기에 견딤) |
| 볼륨 이름 | CO가 준 이름(`pvc-<uid>`) 그대로 | Orbivisor 이름 규칙(소문자·숫자·`-`, 63자)에 맞음. 멱등 열쇠(§7.8) |
| 스냅샷 이름 | CO가 준 이름(`snapshot-<uid>`) | 같은 규칙 |
| 디스크 serial | `ov` + 볼륨 id 16진 뒤 18자 | virtio-blk serial 상한 20바이트. 볼륨 id는 v7이라 앞은 ms 시각 — 같은 ms에 만든 볼륨끼리 앞쪽이 같으므로 뒤(카운터·난수)를 쓴다 |
| 디스크 WWN | 볼륨 id에서 뽑은 **NAA-5 64비트**(`0x5` + 볼륨 id 16진 뒤 15자) | `/dev/disk/by-id/wwn-0x…`. 겹침 확률은 볼륨 2⁶⁰개 중(뒤 15자는 카운터·난수) — 한 VM 안에서만 겹치지 않으면 되고 서버가 붙일 때 같은 VM 안 겹침을 막음(§7.1) |
| VM 레이블 | `k8s.orbivisor.io/cluster=<이름>`, `k8s.orbivisor.io/role=control-plane\|worker`, `k8s.orbivisor.io/machine=<ns>/<이름>` | CAPI가 붙임. 웹 보기·레이블 울타리가 씀 |
| 볼륨 레이블 | `k8s.orbivisor.io/cluster=<이름>`, `csi.orbivisor.io/pvc=<ns>/<이름>`, `csi.orbivisor.io/pv=<pv 이름>` | CSI가 붙임(만들기 매개변수 `csi.storage.k8s.io/pvc/*` 받기 켬) |
| LB 이름·레이블 | `k8s-<클러스터>-<ns>-<서비스>`(63자 넘으면 해시 꼬리) + `k8s.orbivisor.io/service=<ns>/<이름>`·`…/service-uid` | CCM이 붙임 |
| 관리자 표시 | `orbivisor.io/managed-by=kubernetes` | 계획 73의 `terraform` 칩과 같은 자리 — 웹이 "쿠버네티스가 관리" |
| region | Orbivisor 클러스터 이름(`GET /cluster`) | `topology.kubernetes.io/region` |
| zone | VM이 도는 노드의 레이블 `zone`, 없으면 노드 이름 | `topology.kubernetes.io/zone` |
| CSI 토폴로지 키 | `topology.csi.orbivisor.io/region`(늘), `topology.csi.orbivisor.io/node`(로컬 풀을 켠 노드만) | §8.3 |
| instance-type | `c<vCPU>m<메모리 GiB>`(예 `c2m4`), 템플릿 이름이 레이블 `k8s.orbivisor.io/instance-type`에 있으면 그것 | `node.kubernetes.io/instance-type` |

## 7. Orbivisor 서버에 더할 것

모두 새 기능 상수 뒤에 둔다(§14.1). 쓰지 않으면 QEMU 명령줄·Raft 바이트·OpenAPI의 기존 칸이 지금과 같다(고정물 시험).

### 7.1 디스크 serial·WWN과 virtio-scsi 버스 (기능 `disk-ids`)
- `DiskSpec`에 선택 칸 `serial: Option<String>`(1~20자, `[A-Za-z0-9._-]`)·`wwn: Option<u64>`(NAA-5 — 첫 니블 5). 없으면 지금처럼 아무것도 달지 않는다 —
  **기존 VM의 게스트 ABI·라이브 마이그레이션 대상 명령줄이 바뀌지 않게**(serial을 나중에 다는 것은 게스트가 보는 바뀜이라 켤 때만, 핫플러그로 붙일 때는 처음부터).
- `DiskBus::Scsi`(직렬 `scsi`): VM에 virtio-scsi 컨트롤러 하나(`virtio-scsi-pci,id=scsi0`, q35·virt 모두)를 두고 디스크는 `scsi-hd,bus=scsi0.0,channel=0,scsi-id=0,lun=N`.
  **LUN 핫플러그는 PCIe 루트 포트를 쓰지 않는다** — 8칸(§1.1)을 디스크가 먹지 않아 노드당 볼륨 상한을 크게 둘 수 있다(CSI 기본 `max_volumes_per_node` 32, 설정 1~250).
  컨트롤러는 `VmSpec.scsi_controller: bool`(기본 거짓)이 참이거나 `Scsi` 디스크가 있으면 켤 때 둔다. 핫플러그 배치(`HotplugLayout`)에 `scsi_controller`를 적어 마이그레이션
  대상도 같은 배치로 켠다. 그 VM이 도는 동안 `scsi_controller`를 거짓 → 참으로 바꾸면 보류(다음 켜기, 계획 54 규칙).
- QEMU: `scsi-hd`에 `serial=`·`wwn=`, `virtio-blk-pci`에 `serial=`(virtio-blk에는 WWN이 없음 — `by-id/virtio-<serial>`). 게스트 경로: scsi는
  `/dev/disk/by-id/wwn-0x<wwn>`·`scsi-0QEMU_QEMU_HARDDISK_<serial>`, virtio-blk는 `virtio-<serial>`.
- 검사: 한 VM 안에서 serial·WWN이 겹치면 400 `disk_id_conflict`. `Sata`는 serial만(WWN 없음). 되돌리기(이력)·선언형·Terraform 칸은 그대로 따라온다(맨 위 칸 아님 —
  Dynamic `disks` 안).

### 7.2 볼륨 붙이기·떼기 끝점 (기능 `disk-attach`)
- `POST /vms/{key}/disks` `{volume, bus?: scsi(기본, 컨트롤러가 있으면)|virtio-blk, serial?, wwn?, read_only?: false}` → 지금 `update_vm`과 같은 길(스펙에 한 줄 더하기 + 도는
  VM이면 `vm-hotplug` Task, 꺼진 VM이면 스펙만). `serial`·`wwn`을 주지 않으면 §6 규칙으로 서버가 채운다. 답: 200 `{disk: DiskSpec, task?: id}`, 머리 `orbivisor-task`.
- `DELETE /vms/{key}/disks/{volume}` → 그 볼륨 줄을 빼고 도는 VM이면 핫 떼기 Task. **가운데 떼기 허용**: 핫플러그로 붙인 디스크(배치에 핫 자리로 기록된 것)와 scsi
  LUN은 차례와 상관없이 뗀다(배치의 자리 표를 볼륨으로 찾음 — 계획 54의 "끝에서부터" 규칙은 PCIe 포트 차례 때문이었고 자리 표가 이미 볼륨을 안다). 켤 때부터 있던
  virtio-blk 디스크는 그대로 409 `vm_running`(게스트가 뽑기를 거절할 수 있는 부팅 디스크 보호).
- **멱등**: 같은 VM에 이미 같은 볼륨·같은 serial이면 200(바뀜 없음, 진행 중 Task가 있으면 그 id). 다른 VM에 붙었으면 409 `volume_in_use{vm}`. 떼기에서 이미 없으면
  204. Task가 실패하면 스펙을 되돌린다(지금 핫플러그 Task와 같음).
- 게스트가 떼기를 늦게 받는 경우(virtio-blk ACPI 뽑기 — 게스트가 무시할 수 있음): Task가 `device_deleted` 사건을 30초 기다리고 못 받으면 Task 실패 + 스펙 되돌림 +
  오류 `detach_timeout`(CSI는 다시 시도). scsi LUN은 바로 빠진다.
- 권한: 새 권한 **`vm.disk`**(VM 쪽: 디스크 붙이기·떼기만) — 이 끝점은 VM의 `vm.disk` 또는 `vm.config` + 볼륨 풀의 `storage.allocate`. `PUT /vms/{key}`는 그대로
  `vm.config`. `operator` 역할에 `vm.disk`를 넣는다.
- CLI `orbivisorctl vm disk attach|detach <vm> <volume> [--bus scsi]`.

### 7.3 볼륨 스냅샷·복제 (기능 `volume-snapshots`)
- 새 리소스 `VolumeSnapshot`(Kind 하나, 이름은 종류 안에서 하나, 볼륨의 풀 폴더를 따름): `spec{volume: id}`, `status{state: creating|ready|failed, size_bytes, created_at, error}`.
  `POST /volume-snapshots {name, volume}` → Task `volume-snapshot`(202), `GET`·`DELETE /volume-snapshots/{key}`(Task `volume-snapshot-delete`).
  - 드라이버: 풀마다 기존 스냅샷 함수(LVM-thin `-s-{tag}`, ZFS `@tag`, RBD 스냅샷, qcow2 내부 스냅샷)를 **볼륨 하나에** 부른다. 도는 VM에 붙은 qcow2는 QMP
    `blockdev-snapshot-internal-sync`(VM 스냅샷의 디스크 몫과 같은 길), 블록 풀은 그대로. 게스트 얼리기 없음(충돌 일관 — 쿠버네티스 스냅샷도 그 뜻).
  - 공유 LVM·raw 파일처럼 안 되는 풀은 400 `snapshot_unsupported`(CSI는 그 StorageClass에서 스냅샷 능력을 거절로).
  - VM 스냅샷과 이름 공간이 다르다: 태그 `vs-<snapshot id>`. VM 스냅샷 목록·블록 스냅샷 정리는 이 태그를 건드리지 않는다(링크드 클론 기반 태그와 같은 방법 — `storage.rs:529`).
- 볼륨 만들기에 출처: `POST /volumes` `{…, source?: {snapshot: <id|이름>} | {volume: <id|이름>}}` → Task가 스냅샷/볼륨에서 **전체 복사**(같은 풀이면 백엔드 빠른 길:
  RBD `clone`+`flatten`, ZFS `send|recv`, LVM-thin 스냅샷 활성화 복사, qcow2 `qemu-img convert`), 크기는 출처 이상. 다른 풀이면 400(후속). 링크드(얕은) 복제는 하지
  않는다 — PV가 스냅샷보다 오래 살아도 묶이지 않게(`volume_has_clones` 409 고리를 만들지 않음).
- 스냅샷이 있는 볼륨 지우기: 409 `volume_has_snapshots`(CSI `DeleteVolume`은 `FAILED_PRECONDITION`).
- 계량(계획 87): 스냅샷 저장소는 재지 않는다(계획 87 §3.2와 같음). 새 볼륨은 지금 사건 그대로.

### 7.4 cloud-init·복제 (기능 `k8s-integration`)
- `CloudInit.instance_id: content|vm`(기본 `content` = 지금 해시). `vm`이면 meta-data `instance-id`가 VM id — kubeadm `kubeletExtraArgs.provider-id`를
  `orbivisor://{{ ds.meta_data.instance_id }}`로 쓸 수 있고, 내용이 바뀌어도 cloud-init이 첫 부팅 일을 다시 하지 않는다.
- `CloneRequest`에 `labels`(새 VM에 붙임)·`description`·`scsi_controller`(§7.1 — 템플릿에 없어도 새 VM에 켬). 복제 Task가 만든 디스크 볼륨에도 같은 `k8s.orbivisor.io/cluster` 레이블(레이블 울타리가 그 디스크를 알아보게).
- `user_data` 상한은 이미 64 KiB(`MAX_DATA_BYTES`, `cloud_init.rs:35`)라 kubeadm 부트스트랩(인증서 포함 ~20 KiB)이 들어간다. 지금 가림은 `password`뿐(`cloud_init.rs:364`) —
  `user_data`도 가린다(§13).
- 목록 끝점에 레이블 거르기 `?label=k=v`(여러 번 = 그리고)가 없다 — VM·볼륨·볼륨 스냅샷·부하 분산기 목록에 더한다(CSI `ListVolumes`·CCM·웹 보기가 씀).

### 7.5 토큰: 이름·만료·레이블 울타리 (기능 `k8s-integration`)
- `ApiTokenSpec`에 `name`(사람용, 사용자 안에서 하나)·`expires_at`(유닉스 초, 선택 — 지나면 401 `token_expired`, 리더 정리 작업이 지움)·`last_used_at`(60초에 한 번,
  세션과 같은 방법 — status).
- **레이블 울타리** `TokenScope.fence: Option<BTreeMap<String,String>>`(키 1~4개): 이 토큰은
  (a) VM·볼륨·볼륨 스냅샷·부하 분산기를 **만들 때 그 레이블을 반드시 붙이고**(서버가 붙임 — 요청이 다른 값을 주면 403 `fence_violation`),
  (b) 그 종류의 **바꾸기·지우기·붙이기·켜기/끄기는 그 레이블이 다 있는 객체에만**(없으면 403, 읽을 수 없으면 404 그대로),
  (c) 볼륨 붙이기는 VM과 볼륨 **둘 다** 울타리 안이어야 한다,
  (d) 울타리 레이블을 지우거나 바꾸는 쓰기는 거절.
  읽기는 범위(폴더)를 따른다 — 울타리는 쓰기만 좁힌다. 같은 Ceph 풀을 여러 쿠버네티스 클러스터가 나눠 써도 클러스터 A의 CSI 토큰이 B의 PV를 지울 수 없다
  (풀 하나의 `storage.allocate`만으로는 그 풀의 모든 볼륨을 지울 수 있음 — 볼륨에는 자기 폴더가 없다).
- 감사 줄에 토큰 이름. 웹 토큰 화면에 이름·만료·마지막 사용·울타리(계획 85 설정 틀 안, 표 열 셋).

### 7.6 자격 꾸러미 CLI
`orbivisorctl k8s credentials create <클러스터> --folder /k8s/<클러스터> --pool <풀>… --network <네트워크>… [--lb-network <SDN>] [--expires 365d] [-o yaml]`
- 만드는 것(모두 한 번에, 다시 부르면 그대로 두고 토큰만 새로 — `--rotate`):
  - 폴더 `/k8s/<클러스터>`(VM 트리, 없으면 — 할당량은 사용자가 `folder quota`로).
  - 역할 `None` 사용자 셋 `k8s-<클러스터>-{capi,csi,ccm}` + grant + 범위·울타리 토큰(`fence {k8s.orbivisor.io/cluster: <클러스터>}`):

  | 구성 요소 | grant(대상) | 범위 권한 |
  |---|---|---|
  | capi | 폴더: `vm.create vm.delete vm.config vm.power vm.disk`, 템플릿: `vm.clone`, 풀: `storage.allocate`, 네트워크: `network.assign`, LB 네트워크 폴더: `network.config`, 루트: `system.read`(노드·풀·템플릿 보기) | 같음 |
  | csi | 폴더: `vm.disk system.read`, 풀: `storage.allocate system.read` | 같음 — `vm.config` 없음 |
  | ccm | 폴더: `system.read`, LB 네트워크 폴더: `network.config`, 루트 노드 읽기 `system.read` | 같음 |

  - 출력: 작업 클러스터용 Secret 둘(`orbivisor-csi`·`orbivisor-ccm` — `config.yaml{url, token, ca_fingerprint, cluster, region}`)과 관리 클러스터용 Secret 하나
    (`orbivisor-capi-credentials`). 비밀은 표준 출력에만, 파일·감사에 남지 않음.
- CAPI가 작업 클러스터에 CSI·CCM Secret을 자동으로 넣는 길(ClusterResourceSet)은 꾸러미 문서로 안내(§10.6) — 공급자가 스스로 토큰을 만들지 않는다(범위 토큰은 토큰을
  못 만듦 — §1.5, 그 규칙을 지킴).

### 7.7 노드 영역
- 새 칸을 두지 않는다. **노드 레이블 `zone`**(이미 배치 규칙이 쓰는 꼴)을 영역으로 읽는다(문서·웹 노드 서랍에 "영역" 이름 붙임). `GET /nodes`에 이미 레이블이 있다.

### 7.8 멱등 (결정 3)
- 일반 `Idempotency-Key` 머리는 **두지 않는다**. 쿠버네티스 쪽 모든 만들기가 CO가 정한 이름을 가진다(PVC → `pvc-<uid>`, 스냅샷 → `snapshot-<uid>`, Machine 이름) —
  이름 하나 규칙(409 `name_taken`)이 곧 멱등 열쇠다. 손님 규칙: 409를 받으면 그 이름을 읽어 (a) 레이블(`csi.orbivisor.io/pv`·`k8s.orbivisor.io/machine`)과 모양(크기·풀·출처)이
  맞으면 성공, (b) 다르면 CSI `ALREADY_EXISTS`·CAPI 조건 `NameConflict`.
- Task를 내는 쓰기는 응답의 Task id를 객체 레이블이 아니라 손님 쪽 상태(CR status·`VolumeAttachment`는 다시 부르면 그만)에 둔다. 서버 쪽 붙이기·떼기는 §7.2대로 멱등.
- 버림: 서버 멱등 머리 — Raft에 열쇠 표와 보존이 생기고(24시간), 이름이 이미 그 몫을 한다. 이름이 없는 동작(켜기·끄기)은 원래 멱등이다.

## 8. CSI 드라이버 (`csi.orbivisor.io`)

### 8.1 꼴
- 컨트롤러 Deployment(복제 2, 리더 뽑기 — 사이드카가 함): `orbivisor-csi --mode=controller` + external-provisioner(`--feature-gates=Topology=true`, `--extra-create-metadata`),
  attacher, resizer, snapshotter, livenessprobe. 스냅샷 CRD·snapshot-controller는 상류 것을 안내(차트 선택 설치).
- 노드 DaemonSet: `orbivisor-csi --mode=node`(특권, `/dev`·`/sys`·kubelet 디렉터리) + node-driver-registrar + livenessprobe. **Orbivisor 자격 없음**.
- `CSIDriver{attachRequired: true, podInfoOnMount: false, fsGroupPolicy: File, volumeLifecycleModes: [Persistent]}`.

### 8.2 컨트롤러 능력 → Orbivisor
| RPC | Orbivisor |
|---|---|
| `CreateVolume` | 이름으로 찾기(§7.8) → 없으면 `POST /volumes {name, pool, size_bytes(1 GiB 올림, 512 배수), format(풀이 블록이면 raw, 파일이면 qcow2), labels, source?}` → Task 기다림(컨텍스트 마감까지, 넘으면 `DEADLINE_EXCEEDED` — 다시 부르면 이어서) → `accessible_topology` |
| `DeleteVolume` | id로 찾기, 없으면 성공. 울타리 밖이면 `PERMISSION_DENIED`. 붙어 있으면 `FAILED_PRECONDITION`. `DELETE /volumes/{id}` Task |
| `ControllerPublishVolume` | `POST /vms/{node_id}/disks {volume, bus: scsi}` → Task → `publish_context{wwn, serial, bus}` |
| `ControllerUnpublishVolume` | `DELETE /vms/{node_id}/disks/{volume}` (없으면 성공, VM이 없으면 성공) |
| `ValidateVolumeCapabilities` | 블록·마운트, RWO·RWOP만 |
| `ControllerExpandVolume` | `POST /volumes/{id}/resize` → `node_expansion_required: true`(마운트 모드), 블록 모드는 거짓 |
| `CreateSnapshot`·`DeleteSnapshot`·`ListSnapshots` | `/volume-snapshots` |
| `CLONE_VOLUME` | `CreateVolume`의 `volume_content_source` → `source` |
| `ListVolumes` | `GET /volumes?label=k8s.orbivisor.io/cluster=<이름>`(쪽 나눔 — 레이블 거르기는 §7.4에서 더함) + `published_node_ids` |
| `GetCapacity` | 풀 `available_bytes`(`StoragePoolStatus`, `storage.rs:505`). 로컬 풀은 노드마다 값이 없으면 풀 값(근사 — §16) |
| `ControllerGetVolume` | 붙은 VM(`published_node_ids`)·`VOLUME_CONDITION`은 볼륨 상태 `failed`면 비정상 |

- 능력 표: CREATE_DELETE_VOLUME, PUBLISH_UNPUBLISH_VOLUME, EXPAND_VOLUME, CREATE_DELETE_SNAPSHOT, LIST_SNAPSHOTS, CLONE_VOLUME, LIST_VOLUMES,
  LIST_VOLUMES_PUBLISHED_NODES, GET_CAPACITY, GET_VOLUME, VOLUME_CONDITION, SINGLE_NODE_MULTI_WRITER. 플러그인 능력 CONTROLLER_SERVICE,
  VOLUME_ACCESSIBILITY_CONSTRAINTS, 온라인 늘리기.
- 오류 대응: 404 → `NOT_FOUND`, 403·`fence_violation` → `PERMISSION_DENIED`, 409 `volume_in_use` → `FAILED_PRECONDITION`, 409 `hotplug_unavailable` →
  `RESOURCE_EXHAUSTED`, 409 `vm_busy`·412 → `ABORTED`(CO가 다시), 503 `cluster_upgrading` → `UNAVAILABLE`, 할당량 초과 → `RESOURCE_EXHAUSTED`.

### 8.3 StorageClass 매개변수·토폴로지
- 매개변수: `pool`(필수), `fsType`(ext4 기본·xfs), `format`(선택 — 풀 기본), `bus`(`scsi` 기본·`virtio-blk`).
- 토폴로지: **공유 풀**(RBD·NFS·공유 LVM·공유 Dir)은 `topology.csi.orbivisor.io/region=<클러스터>`만 — 어느 VM에든 붙는다. **로컬 풀**(LVM-thin·ZFS·로컬 Dir)은
  볼륨이 한 Orbivisor 노드에 묶이므로 `topology.csi.orbivisor.io/node=<노드>`를 더하고, 노드 플러그인은 설정 `--report-host-topology`일 때만 그 키를 알린다.
  CSINode의 토폴로지는 등록 때 한 번 정해지므로(바뀌지 않음) **로컬 풀은 VM이 그 노드에 고정**될 때만 맞다 — CAPI 템플릿 `localStorage: true`가 배치 규칙
  "must run on" + HA 끔으로 VM을 고정한다. 기본 문서·차트 예는 공유 풀만(결정 4).
- `WaitForFirstConsumer`를 권함(로컬 풀은 필수) — 노드가 정해진 뒤 그 노드의 풀에 만든다.

### 8.4 노드 플러그인
- `NodeGetInfo`: `node_id` = `/sys/class/dmi/id/product_uuid`(소문자, 비면 `/sys/class/dmi/id/product_serial`로 넘어가지 않고 실패 — 잘못된 노드에 붙는 것보다 낫다),
  `max_volumes_per_node`(설정, 기본 32), 토폴로지(region은 설정 값, 노드 키는 위 설정일 때 — 노드 이름은 Downward API가 아니라 CCM이 붙인 레이블을 읽지 않고
  설정으로 받음; 자격 없이).
- `NodeStageVolume`: `publish_context`의 WWN으로 `/dev/disk/by-id/wwn-0x<wwn>`(scsi) 또는 `virtio-<serial>`을 기다림(udev, 최대 60초, `rescan-scsi`처럼
  `/sys/class/scsi_host/host*/scan` 한 번) → 블록이면 그대로, 마운트면 `blkid`로 비었으면 `mkfs.<fs>`(ext4 `-E nodiscard`, xfs `-K`) → 스테이징 경로에 마운트.
  `k8s.io/mount-utils` `SafeFormatAndMount` 사용.
- `NodePublishVolume`: bind 마운트(블록은 장치 파일 bind). `NodeUnpublish`·`NodeUnstage`는 없는 경로에 성공.
- `NodeExpandVolume`: `resize2fs`·`xfs_growfs`(scsi는 크기 바뀜이 게스트에 바로 보임 — `rescan` 한 번).
- `NodeGetVolumeStats`: statfs·inode, 블록은 크기만. 장치가 사라졌으면 `abnormal`.
- 겹침 막기: 장치를 찾은 뒤 `/sys/block/<dev>/device/wwid`(scsi)·`serial`을 한 번 더 읽어 같은지 본다.

## 9. 클라우드 컨트롤러 매니저 (`orbivisor-ccm`)

### 9.1 InstancesV2
- `InstanceExists(node)`: providerID(없으면 노드 이름 = VM 이름으로 찾음 — 울타리 레이블이 있는 VM만) → `GET /vms/{id}`, 404면 거짓(→ Node 지움).
- `InstanceShutdown`: VM 전원 `stopped`·`paused`면 참(→ `node.cloudprovider.kubernetes.io/shutdown` 오염 — 파드 옮김이 빨라짐). 마이그레이션 중은 거짓.
- `InstanceMetadata`: providerID, instance-type(§6), 주소(`InternalIP` = SDN `NicSpec.ips` 먼저, 없으면 게스트 에이전트 주소(`GET /vms/{id}/guest`, 30초 기억),
  `ExternalIP` = 그 NIC에 붙은 유동 IP, `Hostname` = VM 이름), zone·region(§6), 덧붙일 레이블 `node.orbivisor.io/host=<노드>`(정보용 — 옮기면 CCM이 주기적으로 고침).
- 옮김: VM이 다른 노드로 옮겨도 providerID는 그대로. zone 레이블은 cloud-provider가 처음에만 쓰므로 영역이 바뀌는 옮김(HA·DRS)은 노드 레이블이 낡을 수 있다 →
  문서에 적고, 덧붙인 `node.orbivisor.io/host`만 주기적으로 맞춘다(§16).

### 9.2 LoadBalancer
- `EnsureLoadBalancer(svc, nodes)` → `POST|PATCH /load-balancers/{이름}`: `network` = 설정 `lbNetwork`(SDN 오버레이, 노드 VM이 그 네트워크에 NIC가 있어야 함),
  리스너 = 서비스 포트마다(TCP·UDP), 멤버 = 준비된 노드 VM마다 `{vm, mac(lbNetwork의 NIC), port: nodePort}`, 건강 검사 = TCP `nodePort`(간격 5초),
  `affinity_secs` = `sessionAffinity: ClientIP`면 `timeoutSeconds`. 바깥 VIP: 주석 `lb.orbivisor.io/external-network: <공급자 네트워크>`(또는 설정 기본), 고정 주소는
  `spec.loadBalancerIP`(낡음)·주석 `lb.orbivisor.io/vip`·`…/external-ip`. 상태 `ingress[].ip` = 바깥 VIP가 있으면 그것과 안 VIP.
- `externalTrafficPolicy: Local`: OVN 건강 검사는 TCP뿐이라 `healthCheckNodePort`(HTTP)를 쓸 수 없다 → 멤버를 **그 서비스의 엔드포인트가 있는 노드만**으로 좁혀
  같은 효과(EndpointSlice를 봄). 문서에 적음.
- `LoadBalancerClass`: 설정 `loadBalancerClass`(기본 비움 = 기본 공급자). 다른 클래스(MetalLB 등)를 단 서비스는 건드리지 않는다.
- 상한: 리스너 16·멤버 64(§1.7) — 넘으면 `EnsureLoadBalancer` 오류 사건 "Orbivisor LB 상한(멤버 64) — 노드 묶음을 줄이거나 `lb.orbivisor.io/node-selector`"
  (주석으로 멤버 노드 고르기).
- `EnsureLoadBalancerDeleted`: 레이블 `k8s.orbivisor.io/service-uid`가 맞을 때만 지움(이름이 같은 남의 LB 보호).

### 9.3 배치
- Deployment(복제 2, 리더 뽑기), `--cloud-provider=orbivisor`, 컨트롤러 `cloud-node,cloud-node-lifecycle,service`(route 끔). kubelet은 `--cloud-provider=external`
  (CAPI 템플릿이 넣음). 차트 `charts/orbivisor-ccm`.

## 10. Cluster API 인프라 공급자 (`infrastructure-orbivisor`)

### 10.1 CRD (`infrastructure.cluster.x-k8s.io/v1alpha1`, 계약 v1beta2)
- `OrbivisorCluster.spec`: `controlPlaneEndpoint{host, port}`(비우면 공급자가 채움), `endpoint: {loadBalancer: {network, externalNetwork?}} | {kubeVip: {address}}`,
  `folder`(기본 `/k8s/<클러스터>`), `region`(읽기), `credentialsRef`(Secret, 기본 `orbivisor-capi-credentials`), `placement: {spreadControlPlane: true}`.
  `status`: `initialization.provisioned`, `failureDomains[]{name: <zone>, controlPlane: true, attributes{nodes}}`, 조건 `Ready`·`LoadBalancerReady`.
- `OrbivisorMachine.spec`: `providerID`(공급자가 채움), `template`(템플릿 VM 이름), `linkedClone: true`(기본 — 템플릿과 같은 풀이고 풀이 되면, 아니면 전체), `pool`,
  `vcpus`·`memoryMiB`·`diskSizeGiB`(루트 늘림), `network{devices[]{network, ipPoolRef?}}`, `scsiController: true`(기본 — CSI용, §7.1), `localStorage: false`,
  `failureDomain`(Machine에서). `status`: `initialization.provisioned`, `addresses[]`, `vmID`, `node`, 조건 `VMProvisioned`·`VMReady`.
- `OrbivisorMachineTemplate`·`OrbivisorClusterTemplate`(ClusterClass용).

### 10.2 OrbivisorCluster 조정
1. 자격 Secret을 읽고 `GET /cluster`로 판·기능(`k8s-integration`·`disk-attach`·`volume-snapshots`)을 확인 — 없으면 조건 `OrbivisorTooOld`.
2. 폴더가 있는지(없으면 만듦 — capi 토큰은 폴더 만들기 권한이 없으면 실패 조건).
3. 끝점: `loadBalancer`면 LB `k8s-<클러스터>-apiserver`(리스너 TCP 6443, 멤버는 제어부 Machine이 생길 때마다 더함, 건강 검사 TCP 6443) → VIP를
   `controlPlaneEndpoint`로. `kubeVip`면 주어진 주소(kube-vip 정적 파드는 템플릿이 넣음 — 브리지 네트워크용).
4. 장애 영역: `GET /nodes`의 레이블 `zone` 모음(없으면 노드마다 하나 — 그러면 제어부가 노드마다 흩어짐).
5. 지우기: 클러스터의 Machine이 다 사라진 뒤 LB를 지우고 폴더는 비어 있으면 지움.

### 10.3 OrbivisorMachine 조정
1. `Machine.spec.bootstrap.dataSecretName`이 생길 때까지 기다림.
2. VM 이름 = Machine 이름. 있으면 레이블 `k8s.orbivisor.io/machine`이 맞을 때만 이어받음(아니면 조건 `NameConflict`).
3. 없으면 `POST /vms/{template}/clone {name, linked, pool, folder, vcpus, memory_mib, disks: [{size}], nics, labels, cloud_init: {hostname: <이름>,
   instance_id: vm, user_data: <부트스트랩 비밀>, networks}, start: false}` → Task id를 status에 두고 다시 큐(막지 않음).
4. `scsiController`는 복제 요청 칸 `scsi_controller`로(§7.4 — 복제 뒤 `PUT`을 하지 않음). 장애 영역 → 배치 규칙
   `k8s-<클러스터>-cp-<zone>`(그 zone 레이블 노드에 "should run on")과 제어부 흩기 규칙(`vm_tag k8s.orbivisor.io/role=control-plane` 서로 떨어짐 — 계획 50 규칙).
5. 켜기 → `providerID = orbivisor://<vm-id>`, 주소(§9.1과 같은 규칙), `provisioned = true`. 제어부면 끝점 LB 멤버에 더함.
6. 지우기: 제어부면 LB 멤버에서 빼고 → 강제 끄기 → `DELETE /vms/{id}`(볼륨 중 복제 디스크는 지우고, CSI가 붙인 PV 디스크는 **떼기만** — 레이블
   `csi.orbivisor.io/pv`가 있는 디스크는 지우지 않음, 그런 디스크가 남아 있으면 먼저 떼고 지움). CSI가 붙인 디스크가 남은 채 VM이 사라지면 볼륨은 남고
   attacher가 다음에 정리.
- 부트스트랩 비밀은 VM 스펙 `cloud_init.user_data`에 들어가 Raft에 있다 — 계획 72·73처럼 비밀로 다룸(보기·watch·감사·이력·export에서 가림, §13).

### 10.4 IP
- SDN 네트워크: Orbivisor IPAM/DHCP가 준다(복제 요청의 `ips`를 비우면 풀에서) — CAPI IPAM 공급자 필요 없음.
- 브리지 네트워크: DHCP(기본) 또는 `ipPoolRef`로 CAPI in-cluster IPAM의 `IPAddressClaim` → 받은 주소를 cloud-init `networks[]` 고정으로. 88-9에서 claim 흐름까지,
  IPAM 공급자 설치는 사용자.

### 10.5 업그레이드·건강
- kubeadm 제어부·MachineDeployment 롤링은 CAPI 몫 — 공급자는 새 Machine을 만들고 옛 것을 지울 뿐. 새 k8s 판은 새 템플릿(이미지)으로.
- MachineHealthCheck가 지우라 하면 위 지우기. Orbivisor HA가 VM을 다른 노드로 다시 켜는 것과 겹치지 않게 CAPI VM은 HA 묶음에 넣지 않는다(기본 — 문서).

### 10.6 꾸러미
- `k8s/templates/`: `metadata.yaml`(`releaseSeries` v0.1 → `v1beta2`), `infrastructure-components.yaml`(Namespace `orbivisor-capi-system`, CRD 레이블, RBAC,
  Deployment 컨테이너 `manager`, 레이블 `cluster.x-k8s.io/provider: infrastructure-orbivisor`), `cluster-template.yaml`(LB 끝점, SDN), `cluster-template-kube-vip.yaml`
  (브리지), `cluster-template-crs.yaml`(ClusterResourceSet으로 CSI·CCM·Secret 넣기). clusterctl 설정의 `providers:`에 주소로 등록(공식 목록 등록은 사용자 몫).
- 변수: `ORBIVISOR_URL`, `ORBIVISOR_TEMPLATE`, `ORBIVISOR_POOL`, `ORBIVISOR_NETWORK`, `ORBIVISOR_LB_NETWORK`, `ORBIVISOR_CA_FINGERPRINT`, `KUBERNETES_VERSION`.

## 11. 노드 이미지
- **운영 길**: image-builder `make build-qemu-ubuntu-2404`(amd64)·arm64 변형 → qcow2 → `orbivisorctl volume download --template`(계획 58 이미지 길) → 템플릿 VM
  (`guest_agent` 켬, `scsi_controller` 켬, cloud-init 씨앗). `k8s/images/README.md`가 판 묶음(k8s·containerd·image-builder 판)과 명령을 적는다 — Packer 빌더를 새로 짓지 않음.
- **실험실 길**: Ubuntu 24.04 클라우드 이미지(arm64) 템플릿 + `KubeadmConfigTemplate.preKubeadmCommands`가 containerd·kubeadm·kubelet을 설치(느림 — TCG에서 수 분,
  인터넷 필요). e2e는 이 길(이미지 빌드를 CI·실험실에 들이지 않음).

## 12. 웹 — 읽기 전용 "쿠버네티스" 보기
- 서버 새 끝점 없이 레이블로: `/kubernetes`(T1 목록 — 클러스터마다 제어부·작업 VM 수, 켜짐, PV 수·합 크기, LB 수, 폴더), 줄 → 넓은 서랍(T2 — VM 표·PV 표(PVC 이름 레이블)·
  LB 표(서비스 이름)·"이 클러스터를 지우려면 관리 클러스터에서 `kubectl delete cluster`" 안내).
- VM·볼륨·LB 상세에 칩 "쿠버네티스가 관리 — <클러스터>"와 "여기서 바꾸면 쿠버네티스가 되돌릴 수 있음" 안내(계획 73 Terraform 칩 자리 그대로). 지우기 확인에 같은 경고.
- 메뉴: VM 묶음 "템플릿" 뒤가 아니라 **레이블 있는 VM이 하나라도 있을 때만** 보이는 항목(`menuGate`, 계획 87과 같은 방법 — 첫 화면에 질의를 더하지 않게 기존 VM 목록 캐시로).
- 낱말(ko/en): 쿠버네티스 Kubernetes · 클러스터 Cluster(쿠버네티스 클러스터 — Orbivisor 클러스터와 섞이지 않게 화면에서는 "k8s 클러스터") · 제어부 Control plane · 작업 노드
  Worker · PV Persistent volume · 서비스 LB Service load balancer.

## 13. 보안
- **최소 권한**: 구성 요소마다 사용자·토큰(§7.6). CSI 노드는 자격 없음. CSI 컨트롤러는 `vm.config`이 없어 CPU·메모리·NIC를 못 바꾼다(`vm.disk`만). CCM은 읽기 + LB.
- **레이블 울타리**(§7.5)가 같은 풀·같은 SDN을 나눠 쓰는 클러스터끼리를 서버 쪽에서 가른다 — 손님 코드를 믿지 않는다. 시험: A의 토큰으로 B의 볼륨 지우기·B의 VM에
  붙이기·울타리 레이블 지우기·울타리 없는 볼륨 붙이기가 모두 403.
- **비밀**: 토큰은 k8s Secret(컨트롤러 파드만 마운트). 부트스트랩 user-data(kubeadm 조인 토큰·인증서 키)는 Raft VM 스펙에 남는다 → 가림 목록에 `cloud_init.user_data`
  (지금 `password`처럼 — 보기·watch·감사·이력·export·AI 도구에서 `***`), 노드는 VM이 켜진 뒤 kubeadm 조인 토큰 TTL(기본 24시간·CAPI가 갈아 줌)에 기댐.
- **CA**: 손님은 `ca_fingerprint` 고정(계획 73 공급자와 같은 꼴, `insecure` 없음).
- **만료**: 토큰 `expires_at` 기본 없음, CLI `--expires`로 권함 365일, 만료 30일 앞 경보(`token_expiring`, 기존 경보 엔진 조건 하나).
- **감사**: 토큰 이름·`Orbivisor-Client: orbivisor-csi/<판>` 등이 감사·설정 이력 "무엇으로"에 남는다(계획 87 리뷰의 CLI 머리 문제와 달리 손님이 늘 보냄).
- **공급망**: Go `govulncheck`·`go mod verify`, 이미지 distroless·비루트(노드 플러그인만 특권), SBOM은 후속.

## 14. 판·호환·업그레이드

### 14.1 기능·섞인 판
- 새 기능 상수 넷(`FEATURES` 끝): `disk-ids`(serial·WWN·scsi), `disk-attach`(붙이기·떼기 끝점·`vm.disk`), `volume-snapshots`(Kind·끝점), `k8s-integration`
  (instance-id·복제 레이블·토큰 이름·만료·울타리·레이블 거르기). 모든 노드가 알릴 때만 받음(`require_feature`, 아니면 409 `cluster_upgrading`).
- 새 칸은 모두 `skip_serializing_if`로 비면 쓰지 않아 옛 노드가 푼다. 새 Kind `VolumeSnapshot`과 권한 `vm.disk`(모르는 권한은 옛 노드가 읽을 때 버림 — 지금 규칙)는
  `data-format.txt` 판단에 적음(계획 79). 섞인 판에서 울타리 토큰을 만들 수 없다(옛 노드가 울타리를 모르고 지나치지 않게 — 기능 게이트가 만들기를 막음).

### 14.2 손님 판
- Go 구성 요소는 판을 Orbivisor 판과 같이 붙인다(같은 태그). 시작할 때 `GET /cluster`의 판·기능을 보고 모자라면 분명한 오류(CSI `Probe` 실패, CCM 시작 실패, CAPI 조건).
- 지원 창: **Orbivisor는 같은 판과 한 판 앞까지**의 손님을 받는다(API는 추가만 하므로). 쿠버네티스는 작업 클러스터 **1.34 이상**(external-provisioner v6.4 요구), CAPI는
  v1.14.x(v1beta2 계약) — 88-5에서 판을 핀하고 문서 표에 적는다. CSI 스펙은 사이드카가 받는 1.13까지(1.14의 알파 RPC는 쓰지 않음).

### 14.3 업그레이드
- Orbivisor 롤링 업그레이드 중에는 새 끝점이 409 `cluster_upgrading` → CSI `UNAVAILABLE`(다시 시도), CAPI 조건. 업그레이드가 끝나면 저절로 이어진다.
- CSI·CCM 업그레이드는 Helm(Deployment 롤링, DaemonSet `maxUnavailable: 1`) — 노드 플러그인은 붙은 볼륨에 영향 없음(마운트는 커널).
- CRD는 v1alpha1로 시작, v1beta1로 올릴 때 변환 웹훅(후속).

## 15. 시험

| 층 | 무엇 | 어디서 |
|---|---|---|
| Rust 단위 | serial·WWN 셈·검사, `scsi-hd` 명령줄 고정물(없으면 바이트 같음), 핫플러그 배치에 scsi, 가운데 떼기 자리 표, 울타리 판정 표(만들기·바꾸기·지우기·붙이기·레이블 지우기), 토큰 만료, instance-id | 이 Mac·svc01 |
| Rust API(FakeStorage) | `POST/DELETE /vms/{key}/disks` 멱등·409·권한(`vm.disk`만 가진 토큰), 볼륨 스냅샷·출처 만들기·`volume_has_snapshots`, 복제 레이블, 울타리 행렬, 섞인 판 409, OpenAPI 경로표 | 이 Mac·svc01·CI |
| Rust QEMU(`qemu-it`) | scsi 컨트롤러 VM에 LUN 핫 붙이기·가운데 떼기, 게스트 `by-id/wwn-0x…`, 붙인 채 라이브 마이그레이션(배치 같음), 도는 qcow2 볼륨 스냅샷 | svc01(TCG), GitHub 탐침 linux-kvm |
| Go 단위 | 이름 규칙, 오류 대응 표, Task 기다리기, 주소 고르기, LB 멤버 셈(Local 정책·상한), CRD 기본값·검증 | CI(`k8s` 작업) |
| csi-sanity v5.6 | 컨트롤러는 **진짜 `orbivisor-devserver`**에 대고, 노드는 가짜 마운터(`mount-utils` Fake)·가짜 장치 찾기(임시 디렉터리)로 — 전체 스위트(스냅샷·늘리기·복제·멱등 포함) | CI |
| envtest + devserver | CAPI 조정: OrbivisorCluster(LB 끝점·장애 영역), OrbivisorMachine(부트스트랩 기다림·복제·켜짐·providerID·이름 충돌·지우기에서 PV 디스크 남김), 업그레이드한 판 확인 | CI |
| CCM + devserver | InstancesV2 셋, LB 만들기·바꾸기·지우기(서비스 UID 보호·Local 정책·주석) — `k8s.io/cloud-provider` fake 노드 객체 | CI |
| 실험실 e2e | §15.1 | svc01·svc02 |

### 15.1 실험실 e2e (88-11)
- 관리 클러스터: svc01 위 **kind**(arm64 `kindest/node`, podman 또는 docker — 컨테이너라 중첩 가상화 필요 없음) + `clusterctl init --infrastructure orbivisor`
  (로컬 공급자 주소).
- 작업 클러스터: 제어부 1 + 작업 1(각 2 vCPU·3 GiB, Ubuntu 24.04 arm64 클라우드 이미지 템플릿 + 부트스트랩 때 설치, SDN 네트워크, 끝점 Orbivisor LB) — TCG라 느림:
  시험 시간 한도를 넉넉히(클러스터 서기 60분). 그다음: CSI·CCM 설치 → PVC(RBD 또는 NFS 공유 풀) 쓰고 읽기 → 늘리기(온라인) → 스냅샷 → 스냅샷에서 PVC → 블록 모드 PVC →
  파드 지우고 다른 노드에서 붙이기(작업 노드 2로 늘린 뒤) → `type: LoadBalancer`(nginx) 바깥에서 curl → MachineDeployment 1 → 2 → 1 → 클러스터 지우기 → Orbivisor에
  레이블 붙은 VM·LB 0, PV 볼륨은 `Retain`만 남음.
- 울타리: 클러스터 둘(작은 둘을 동시에 세울 자원이 없으면 두 번째는 VM 하나 + 손으로 만든 볼륨)로 A 토큰이 B 볼륨에 403.
- **한계**: aarch64 TCG는 게스트 명령을 흉내 내 kubeadm init·이미지 받기가 수십 분. 전체 스위트를 매번 돌리지 않고 실험실은 배포 뒤 한 번, GitHub 탐침에 **수동 실행
  `k8s-kvm`**(x86 KVM, 같은 스위트, 약 30분 예상)을 둔다(§18 물음 6). kind만으로는 CSI·CCM e2e를 할 수 없다 — kind 노드는 Orbivisor VM이 아니다.

## 16. 위험
| 위험 | 대응 |
|---|---|
| aarch64 `virt` + UEFI에서 DMI `product_uuid`가 비어 있음 | QEMU `virt`는 fw_cfg로 SMBIOS를 AAVMF에 넘김 — 88-1 QEMU 시험에서 게스트 `product_uuid` = VM id를 본다. 안 되면 `-smbios type=1,uuid=` 명시 |
| virtio-scsi LUN 핫플러그 뒤 게스트가 장치를 늦게 봄 | 노드 플러그인이 scsi host 다시 훑기 + 60초 기다림, 실패는 다시 시도(멱등) |
| virtio-blk 핫 떼기를 게스트가 무시 | 기본 버스 scsi. virtio-blk는 `detach_timeout`으로 드러남 |
| 로컬 풀 PV와 VM 옮김(HA·DRS·비우기) | 기본 공유 풀만. 로컬은 고정 VM만(배치 규칙 + HA 끔), 고정 VM은 노드 비우기에서 "쿠버네티스 로컬 PV — 손으로" 막힘 |
| 영역이 바뀌는 VM 옮김에 노드 zone 레이블이 낡음 | 공유 풀은 토폴로지가 region뿐이라 무관. 문서·`node.orbivisor.io/host`만 갱신 |
| Orbivisor LB 상한(멤버 64·리스너 16)·TCP 건강 검사뿐 | 노드 고르기 주석, Local 정책은 엔드포인트 노드만, 큰 클러스터는 MetalLB·Cilium LB를 `LoadBalancerClass`로 함께 |
| 부트스트랩 비밀이 Raft에 남음 | 가림 + kubeadm 토큰 TTL. 후속: 켜진 뒤 user-data를 지우는 선택 |
| Go 의존 판 따라가기 비용(k8s 마이너 넉 달마다) | 판을 한 파일(`k8s/versions.env`)에 핀, Renovate 같은 자동 갱신은 후속 |
| `GetCapacity`가 로컬 풀의 노드별 여유를 모름 | 공유 풀은 정확. 로컬 풀은 근사(문서) — 후속으로 풀 status에 노드별 여유 |
| 이름 충돌(같은 Orbivisor에 같은 이름 Machine) | 이어받기 전 `k8s.orbivisor.io/machine` 레이블 확인, 다르면 조건 |

## 17. 범위 밖·후속
- RWX(공유 파일 시스템), 볼륨 QoS·`ControllerModifyVolume`, 볼륨 상태 감시, 다른 풀로 복제·스냅샷.
- 관리형 쿠버네티스(웹에서 "k8s 클러스터 만들기" 마법사가 CAPI 없이) — 이 계획의 웹은 읽기만.
- CAPI가 작업 클러스터 자격을 스스로 만들기(서비스 계정 토큰 발급 권한 — 새 권한 설계 필요), 토큰 자동 갈기.
- Ignition(Flatcar)·Talos, 자체 Packer 빌더, 이미지 서명.
- 노드 수 64 넘는 LB, IPv6·이중 스택 LB, HTTP 건강 검사.
- 레지스트리 게시(ghcr 이미지·Helm 저장소·clusterctl 공식 목록·Artifact Hub).
- 계량(계획 87)에 "쿠버네티스 클러스터별" 묶음 — 레이블로 거르는 질의는 후속.

## 18. 주인에게 물을 것 (권고 기본값과 함께)
1. **자리·언어** — 같은 저장소 `k8s/` Go 모듈 하나(CSI·CCM·CAPI). 대안: 따로 저장소, 또는 CSI만 Rust. 권고: **`k8s/` Go**(§5).
2. **기본 디스크 버스** — CSI 볼륨을 virtio-scsi LUN으로(노드당 32, PCIe 포트를 먹지 않음, WWN). 대안: virtio-blk(노드당 많아야 8 − NIC 수). 권고: **scsi**.
3. **로컬 풀** — 1차는 공유 풀만 권하고 로컬 풀은 고정 VM 선택. 권고: **그대로**(로컬은 문서 "고급").
4. **레이블 울타리** — 서버 쪽 쓰기 울타리를 토큰에 더함(같은 풀을 나누는 클러스터끼리 가름). 대안: 클러스터마다 풀을 따로(울타리 없음). 권고: **더함**.
5. **새 권한 `vm.disk`** — 디스크 붙이기·떼기만(operator 역할에 넣음). 대안: `vm.config` 그대로(CSI가 CPU·메모리도 바꿀 수 있음). 권고: **더함**.
6. **e2e 자리** — 실험실(aarch64 TCG, 느림)은 배포 뒤 한 번 + GitHub 탐침에 수동 `k8s-kvm` 작업. 탐침 러너 시간(약 30분)을 써도 되나? 권고: **씀**(수동 실행만).
7. **게시** — 컨테이너 이미지·Helm 차트·clusterctl 공급자 이름(`infrastructure-orbivisor`, ghcr `ghcr.io/gaiger777/orbivisor-*`). 권고: CI는 만들기만, 게시는 주인이 때를 정함.
8. **웹 보기** — 읽기 전용 `/kubernetes`(레이블 있는 VM이 있을 때만 메뉴). 대안: 칩만 두고 화면 없음. 권고: **읽기 전용 화면**.
9. **CAPI 기본 끝점** — SDN 네트워크면 Orbivisor LB, 브리지면 kube-vip. 권고: **그대로**.

**결정(추천안 채택, 2026-12-05)** — 주인의 답이 없어 위 권고를 그대로 따른다(계획 88 단계의 기준). 답이 오면 해당 단계 앞에서 바꾼다.
