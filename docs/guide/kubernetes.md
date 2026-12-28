# 쿠버네티스

Orbivisor VM 위에 쿠버네티스 클러스터를 세우고, PV와 `type: LoadBalancer`를 Orbivisor가 대 준다(계획 88,
[설계 문서](../superpowers/specs/2026-12-05-kubernetes-design.md)). 같은 저장소의 `k8s/` Go 모듈 하나에 구성 요소 셋이 있다.

| 구성 요소 | 하는 일 | 도는 곳 |
|---|---|---|
| CSI 드라이버 `csi.orbivisor.io`(`orbivisor-csi`) | PVC → Orbivisor 볼륨: 만들기·지우기·붙이기·떼기(virtio-scsi LUN)·온라인 늘리기·스냅샷·스냅샷/PVC에서 만들기·블록 모드 | 작업 클러스터(컨트롤러 Deployment + 노드 DaemonSet) |
| 클라우드 컨트롤러 매니저(`orbivisor-ccm`) | 노드 정체(providerID·주소·instance-type·영역)·지운 VM의 Node 지우기·`type: LoadBalancer` → Orbivisor 부하 분산기 | 작업 클러스터(제어부 노드) |
| Cluster API 공급자 `infrastructure-orbivisor`(`orbivisor-capi`) | 템플릿 VM을 복제해 노드를 만들고 늘리고 줄이고 지움, 제어부 끝점(Orbivisor LB 또는 kube-vip) | 관리 클러스터(kind·k3s·기존 클러스터) |

- [그림](#그림)
- [시작하기](#시작하기)
- [자격 꾸러미](#자격-꾸러미)
- [CSI: StorageClass·스냅샷](#csi-storageclass스냅샷)
- [CCM: 노드와 LoadBalancer](#ccm-노드와-loadbalancer)
- [Cluster API](#cluster-api)
- [노드 이미지](#노드-이미지)
- [웹 화면](#웹-화면)
- [판 묶음](#판-묶음)
- [섞인 판](#섞인-판)
- [e2e](#e2e)
- [한계](#한계)
- [Proxmox·vSphere와 견주기](#proxmoxvsphere와-견주기)

## 그림

```mermaid
graph LR
  subgraph mgmt["관리 클러스터 (kind·k3s·기존 k8s)"]
    CAPI["Cluster API 핵심 + kubeadm"]
    CAPO["orbivisor-capi<br/>OrbivisorCluster·OrbivisorMachine"]
  end
  subgraph orb["Orbivisor 클러스터"]
    API["/api/v1"]
    VMS["VM (폴더 /k8s/<클러스터>)<br/>레이블 k8s.orbivisor.io/cluster"]
    VOL["볼륨 pvc-…"]
    LB["부하 분산기 (OVN)"]
  end
  subgraph wl["작업 클러스터 (Orbivisor VM 위)"]
    CSIC["orbivisor-csi 컨트롤러<br/>+ provisioner·attacher·resizer·snapshotter"]
    CSIN["orbivisor-csi 노드 (DaemonSet)<br/>자격 없음"]
    CCM["orbivisor-ccm"]
  end
  CAPO -- "토큰 capi" --> API
  CSIC -- "토큰 csi" --> API
  CCM -- "토큰 ccm" --> API
  API --> VMS & VOL & LB
  CSIN -. "DMI product_uuid · /dev/disk/by-id/wwn-0x…" .-> VMS
```

- 쿠버네티스 클러스터는 Orbivisor에서 **폴더 + 레이블**이다(따로 된 리소스가 없다). 노드 VM·PV 볼륨·LB에 레이블
  `k8s.orbivisor.io/cluster=<클러스터>`가 붙고, 구성 요소의 토큰은 그 레이블 안만 바꾼다(레이블 울타리 — [자격 꾸러미](#자격-꾸러미)).
- **CSI 노드 플러그인은 Orbivisor 자격이 없다.** 노드 id는 DMI `product_uuid`(= VM id)에서, 디스크는 WWN으로 찾는다. 자격은 CSI
  컨트롤러·CCM 파드의 Secret에만 있다.
- 이름 규칙: providerID `orbivisor://<vm-id>`, CSI 볼륨 id = 볼륨 id, 디스크 serial `ov` + 볼륨 id 16진 뒤 18자, WWN NAA-5
  `0x5` + 볼륨 id 16진 뒤 15자, region = Orbivisor 클러스터를 만들 때의 이름([이름을 바꿔도](cluster.md#클러스터-이름-바꾸기) 그대로), zone = VM이 도는 노드의 레이블 `zone`(없으면 노드 이름),
  instance-type `c<vCPU>m<GiB>`.

## 시작하기

준비: SDN(OVN) 네트워크와 그 앞 라우터([네트워크](network.md#sdn-ovn)), 공유 풀(RBD·NFS·공유 LVM·`--shared` 디렉터리), LB를 둘 네트워크
폴더, 노드 이미지 템플릿([노드 이미지](#노드-이미지)).

```bash
# 1. 자격(관리자): 폴더·사용자·grant·울타리 토큰 셋, Secret YAML 셋
orbivisorctl folder create /k8s --kind network
orbivisorctl k8s credentials create prod --pool ceph --network k8s-nodes --lb-network network:/k8s \
  --external-network public --template k8s-1-36-4 > prod-creds.yaml

# 2. 관리 클러스터: Cluster API + 공급자(이미지는 make -C k8s images로 만든다 — 게시하지 않음)
kubectl apply -f <(yq 'select(.metadata.name == "orbivisor-capi-credentials")' prod-creds.yaml)
clusterctl init --config clusterctl.yaml --infrastructure orbivisor:v0.1.0      # clusterctl.yaml은 아래 Cluster API

# 3. 작업 클러스터
ORBIVISOR_TEMPLATE=k8s-1-36-4 ORBIVISOR_POOL=ceph ORBIVISOR_NETWORK=k8s-nodes ORBIVISOR_LB_NETWORK=k8s-nodes \
ORBIVISOR_LB_FOLDER=network:/k8s clusterctl generate cluster prod --config clusterctl.yaml \
  --infrastructure orbivisor:v0.1.0 --kubernetes-version v1.36.4 --control-plane-machine-count 3 \
  --worker-machine-count 3 | kubectl apply -f -
clusterctl get kubeconfig prod > prod.kubeconfig

# 4. 작업 클러스터에 CNI, CSI·CCM Secret, CCM, CSI
kubectl --kubeconfig prod.kubeconfig apply -f <CNI 매니페스트>
kubectl --kubeconfig prod.kubeconfig apply -f <(yq 'select(.metadata.name != "orbivisor-capi-credentials")' prod-creds.yaml)
helm install orbivisor-ccm k8s/charts/orbivisor-ccm -n kube-system --kubeconfig prod.kubeconfig \
  --set loadBalancer.lbNetwork=k8s-nodes --set loadBalancer.lbFolder=network:/k8s --set loadBalancer.externalNetwork=public
helm install orbivisor-csi k8s/charts/orbivisor-csi -n kube-system --kubeconfig prod.kubeconfig \
  --set region=<Secret의 region> --set storageClass.pool=ceph --set snapshotController.install=true
```

`cluster-template-crs.yaml`을 쓰면 4의 Secret·차트를 ClusterResourceSet이 넣는다(템플릿 머리 주석).

## 자격 꾸러미

`orbivisorctl k8s credentials create <클러스터>`(관리자, 기능 `k8s-integration`)가 클러스터마다 만드는 것:

| 무엇 | 이름 |
|---|---|
| VM 폴더 | `/k8s/<클러스터>`(`--folder`로 바꿈, 없으면 만듦) |
| 사용자(전역 역할 없음) | `k8s-<클러스터>-capi`·`-csi`·`-ccm` |
| 사용자 정의 역할(클러스터끼리 나눔) | `k8s-capi-vms`·`k8s-csi-vms`·`k8s-clone`·`k8s-allocate`·`k8s-assign`·`k8s-lb`·`k8s-read`·`k8s-cluster-read` |
| 토큰(울타리 `k8s.orbivisor.io/cluster=<클러스터>`, 만료 `--expires`, 기본 365일) | 사용자 이름과 같음 |
| Secret YAML 셋(표준 출력) | `orbivisor-capi-credentials`(관리 클러스터, 네임스페이스 없음), `orbivisor-csi`·`orbivisor-ccm`(작업 클러스터 `kube-system`) |

| 구성 요소 | grant |
|---|---|
| CAPI | VM 폴더 `k8s-capi-vms`(`vm.create vm.delete vm.config vm.power vm.disk`), 템플릿마다 `k8s-clone`, 풀마다 `k8s-allocate`, `--network`·`--external-network`마다 `k8s-assign`, `--lb-network` 폴더 `k8s-lb`(`network.config`), 루트 `k8s-cluster-read`(`cluster.read` — 장애 영역) |
| CSI | VM 폴더 `k8s-csi-vms`(`vm.disk storage.allocate` — `vm.config` 없음: CPU·메모리·NIC를 못 바꾼다), 풀마다 `k8s-allocate` |
| CCM | VM 폴더 `k8s-lb`(노드 VM을 LB 멤버로만), `--network`·`--external-network`마다 `k8s-assign`, `--lb-network` 폴더 `k8s-lb`, 루트 `k8s-cluster-read` |

- Secret의 `config.yaml`은 `{url, token, ca_fingerprint, cluster, region}`이다(CA를 교체하는 동안은 `ca_fingerprint`에 옛 지문과 새 지문을 쉼표로 잇는다). `url`은 `orbivisorctl`이 로그인한 서버 주소라
  관리 클러스터·작업 클러스터 파드가 닿는 주소로 로그인한 뒤 만든다(`127.0.0.1`로 로그인했으면 쓸 수 없다).
- **레이블 울타리**(서버 쪽): 울타리 토큰은 VM·볼륨·볼륨 스냅샷·LB를 만들 때 울타리 레이블을 붙이고, 바꾸기·지우기·붙이기·켜기는
  그 레이블이 있는 것만, 울타리 레이블을 지우거나 바꾸지 못한다 — **403** `fence_violation`. 같은 풀·같은 SDN을 나눠 쓰는
  클러스터끼리 서로의 PV를 지우거나 붙일 수 없다. 자세한 규칙은 [공간과 권한](folders.md#api-토큰의-범위).
- `--rotate`는 옛 토큰을 지우고 같은 이름으로 새로 만든다(새 Secret을 다시 넣는다). 다시 불러도 빠진 grant만 채운다.
- 만료 30일 앞에 경보 조건 `token_expiring`이 울린다.
- **지우는 명령은 없다.** 클러스터를 다 지운 뒤 사용자 셋(`orbivisorctl user delete k8s-<클러스터>-capi` …), 그 토큰·grant,
  빈 VM 폴더, 다른 클러스터가 쓰지 않는 `k8s-*` 역할을 지운다.

## CSI: StorageClass·스냅샷

차트 `k8s/charts/orbivisor-csi`: 컨트롤러 Deployment(복제 2, 사이드카 provisioner·attacher·resizer·snapshotter·livenessprobe),
노드 DaemonSet(node-driver-registrar, 특권 — 자격·API 토큰 없음), `CSIDriver`, 예시 StorageClass `orbivisor`와 VolumeSnapshotClass
`orbivisor`, 스냅샷 CRD(`crds/`, 이미 있으면 `--skip-crds`), 선택 snapshot-controller(`snapshotController.install` — kubeadm·Cluster API
클러스터에는 없으므로 켠다).

| 값 | 뜻 |
|---|---|
| `region` | **필수.** Orbivisor 클러스터를 만들 때의 이름(`GET /cluster/features`의 `name`, Secret의 `region`과 같아야 함). 노드 플러그인은 Secret이 없어 여기서 받는다 |
| `storageClass.pool` | 공유 풀(필수) |
| `storageClass.fsType` | `ext4`(기본)·`xfs` |
| `storageClass.format` | `qcow2`·`raw`(비면 풀 종류로 — 블록 풀 raw, 파일 풀 qcow2) |
| `storageClass.bus` | `scsi`(기본, virtio-scsi LUN — PCIe 포트를 먹지 않음)·`virtio-blk` |
| `node.maxVolumesPerNode` | 32(노드 VM의 LUN) |
| `node.hostTopologyFile` | 노드 로컬 풀만: 노드 VM 안의 파일(그 VM이 고정된 Orbivisor 노드 id) |

```yaml
apiVersion: storage.k8s.io/v1
kind: StorageClass
metadata: { name: fast }
provisioner: csi.orbivisor.io
parameters: { pool: ceph, csi.storage.k8s.io/fstype: xfs, format: raw, bus: scsi }
allowVolumeExpansion: true
volumeBindingMode: WaitForFirstConsumer
```

- **되는 것**: RWO·RWOP(`SINGLE_NODE_SINGLE_WRITER`·`MULTI_WRITER`), 파일 시스템·블록 모드, 온라인 늘리기, `VolumeSnapshot`
  (Orbivisor 볼륨 스냅샷 — `/volume-snapshots`), 스냅샷에서 PVC·PVC 복제(같은 풀 전체 복사), 용량(`GetCapacity`), 볼륨 통계·건강
  (`NodeGetVolumeHealth` — 장치 없음·다른 장치·마운트 없음).
- 볼륨 레이블: `k8s.orbivisor.io/cluster`, `csi.orbivisor.io/pvc=<ns>/<이름>`, `csi.orbivisor.io/pv=<PV>`, 출처가 있으면
  `csi.orbivisor.io/source=snapshot/<id>|volume/<id>`. 웹이 PV를 이 레이블로 센다.
- 크기: 요청 없으면 1 GiB, GiB로 올림(`limit_bytes`를 넘으면 512바이트 올림, 그래도 넘으면 `OUT_OF_RANGE`), 줄이기 없음.
- 토폴로지: `topology.csi.orbivisor.io/region`(늘), 노드 로컬 풀이면 `topology.csi.orbivisor.io/node`. 기본·권장은 공유 풀이다.
- 오류: 서버 409 `cluster_upgrading` → `UNAVAILABLE`, 403(울타리) → `PERMISSION_DENIED`, 다른 VM에 붙은 볼륨 → `FAILED_PRECONDITION`,
  다른 풀의 출처 → `INVALID_ARGUMENT`.
- 볼륨 스냅샷을 못 하는 풀은 400 `snapshot_unsupported`([스토리지](storage.md)).

## CCM: 노드와 LoadBalancer

차트 `k8s/charts/orbivisor-ccm`: Deployment(복제 2, 리더 뽑기, `hostNetwork`, 제어부 노드, `uninitialized` 견딤), 컨트롤러
`cloud-node`·`cloud-node-lifecycle`·`service-lb`(route 끔). kubelet은 `--cloud-provider=external`(Cluster API 템플릿이 넣음).

| 값 | 뜻 |
|---|---|
| `loadBalancer.lbNetwork` | VIP를 둘 SDN 네트워크(라우터 뒤). 노드 VM마다 이 네트워크 NIC가 있어야 멤버가 된다. 비면 LB 끔 |
| `loadBalancer.lbFolder` | LB를 둘 네트워크 폴더(`/k8s`·`network:/k8s`·`workspace:/…`·id) — 자격의 `--lb-network`. 비면 루트 |
| `loadBalancer.externalNetwork` | 바깥 VIP의 기본 공급자 네트워크(비면 안쪽 VIP만) |

- **노드**: providerID·instance-type·주소(SDN `ips` → 게스트 에이전트(VM NIC MAC과 맞는 NIC, 30초 기억) → 유동 IP는 ExternalIP)·
  `topology.kubernetes.io/{region,zone}`·`node.orbivisor.io/host`(5분마다 맞춤). VM이 `stopped`·`failed`면 shutdown, 없으면 Node 지움.
  클러스터 레이블이 없는 VM은 없는 것으로 본다.
- **LoadBalancer**: 이름 `k8s-<클러스터>-<ns>-<서비스>`(63자 넘으면 해시 꼬리), 레이블 `k8s.orbivisor.io/service`·`…/service-uid`,
  리스너 = 서비스 포트(TCP·UDP), 멤버 = 노드 VM의 `lbNetwork` NIC + nodePort, TCP 건강 검사(5초·3초·2·3), `ClientIP` 친화.
  `externalTrafficPolicy: Local`이면 엔드포인트가 있는 노드만(EndpointSlice). 상태 `ingress`는 바깥 VIP(있으면) 다음 안 VIP.
- 주석:

| 주석 | 뜻 |
|---|---|
| `lb.orbivisor.io/external-network: <공급자 네트워크>` | 바깥 VIP 네트워크(`""`이면 기본 바깥을 끔) |
| `lb.orbivisor.io/vip: <IP>` | 안쪽 VIP 고정(`lbNetwork` 서브넷 안) |
| `lb.orbivisor.io/external-ip: <IP>` | 바깥 VIP 고정 |
| `lb.orbivisor.io/node-selector: <레이블 선택자>` | 멤버로 쓸 노드 |

- `spec.loadBalancerClass`를 단 서비스(MetalLB·Cilium 따위)는 건드리지 않는다. 이름이 같고 다른 클러스터·레이블 없는 LB는 오류
  사건만 내고 건드리지 않는다. 지우기는 서비스 UID 레이블이 맞을 때만.
- 상한(Orbivisor LB): 리스너 16·멤버 64, IPv4, TCP·UDP(SCTP·`allocateLoadBalancerNodePorts: false`는 오류 사건).

## Cluster API

공급자 `infrastructure-orbivisor`(계약 v1beta2, Cluster API v1.14.x). CRD `OrbivisorCluster`·`OrbivisorMachine`·
`OrbivisorMachineTemplate`·`OrbivisorClusterTemplate`(`infrastructure.cluster.x-k8s.io/v1alpha1`). 레지스트리·clusterctl 공식 목록에
게시하지 않았으므로 로컬 저장소로 쓴다:

```yaml
# clusterctl.yaml — <repo>/infrastructure-orbivisor/v0.1.0/에 k8s/templates의 infrastructure-components.yaml,
# metadata.yaml, cluster-template*.yaml을 둔다
providers:
  - name: orbivisor
    type: InfrastructureProvider
    url: file:///<repo>/infrastructure-orbivisor/v0.1.0/infrastructure-components.yaml
```

```bash
make -C k8s images PLATFORMS=linux/amd64 VERSION=v0.1.0        # orbivisor-capi:v0.1.0 (올리지 않음)
kind load docker-image orbivisor-capi:v0.1.0 --name mgmt         # 또는 사설 레지스트리에 올린다
ORBIVISOR_CAPI_IMAGE=docker.io/library/orbivisor-capi:v0.1.0 clusterctl init --config clusterctl.yaml --infrastructure orbivisor:v0.1.0
```

`ORBIVISOR_CAPI_IMAGE`는 **정식 이름**(`docker.io/library/…`, `registry.corp/…`)이어야 한다 — clusterctl이 `orbivisor-capi:dev`
같은 짧은 이름을 "repository name must be canonical"로 거절한다(계획 88-11 실험실에서 찾음, 기본값을 `docker.io/library/orbivisor-capi:dev`로).

| 템플릿(flavor) | 끝점 | 변수 |
|---|---|---|
| `cluster-template.yaml`(기본) | Orbivisor LB `k8s-<클러스터>-apiserver` | `ORBIVISOR_TEMPLATE`·`POOL`·`NETWORK`·`LB_NETWORK`·`LB_FOLDER`, `KUBERNETES_VERSION` |
| `-kube-vip` | kube-vip(브리지 네트워크) | 위 + `CONTROL_PLANE_ENDPOINT_IP`·`KUBE_VIP_VERSION`(기본 v1.0.0) |
| `-crs` | Orbivisor LB + ClusterResourceSet(CSI·CCM과 Secret) | 기본과 같음 + Secret·ConfigMap(머리 주석) |
| `-lab` | Orbivisor LB, 클라우드 이미지에 부팅 때 설치 | 기본과 같음 |

선택 변수: `POD_CIDR`(기본 192.168.0.0/16 — 노드 망과 겹치면 바꾼다), `ORBIVISOR_{CONTROL_PLANE,WORKER}_{VCPUS,MEMORY_MIB,DISK_GIB}`.

- **OrbivisorCluster** `spec.endpoint.loadBalancer{network, folder, externalNetwork, port}` 또는 `kubeVip{address, port}`,
  `folder`(VM 폴더, 기본 `/k8s/<클러스터>`), `credentialsRef`(기본 `orbivisor-capi-credentials`), `placement.spreadControlPlane`.
  `endpoint.loadBalancer.folder`는 계획 88-11에서 더했다 — 자격 토큰은 `--lb-network` 폴더에서만 LB를 만들 수 있어 비면 400
  `folder_required`·403이다. `externalNetwork`가 있으면 끝점은 바깥 VIP다(관리 클러스터가 그 주소에 닿아야 함). 조건 이유:
  `CredentialsError`·`OrbivisorTooOld`·`FolderError`·`LoadBalancerError`·`NameConflict`·`CloneFailed`·`WaitingFor…`.
- **OrbivisorMachine** `template`·`pool`·`vcpus`·`memoryMiB`·`diskSizeGiB`·`network.devices[{network, ipPoolRef?}]`·`linkedClone`
  (기본 참)·`scsiController`(기본 참). 부트스트랩 비밀이 생기면 템플릿을 복제(레이블·`cloud_init{hostname, instance_id: vm, user_data}`)
  해 켜고, providerID·주소를 채우고, 제어부면 끝점 LB 멤버로 넣는다. 노드는 Machine의 장애 영역(노드 `zone`) 안에서 이 클러스터
  VM이 가장 적은 노드(배치 규칙은 만들지 않음 — 울타리 토큰은 루트 권한이 없다). Machine을 지우면 VM을 끄고 **PV 디스크는 떼기만**
  하고 VM과 복제 디스크를 지운다.
- 장애 영역 = Orbivisor 노드 레이블 `zone`(없으면 노드 이름). `ipPoolRef`는 브리지 네트워크의 고정 주소(`IPAddressClaim`).
- 업그레이드: 새 판 템플릿 VM + 새 `OrbivisorMachineTemplate`으로 Cluster API 롤링(MachineHealthCheck가 바꾼 VM도 같은 길).

## 노드 이미지

[`k8s/images/README.md`](../../k8s/images/README.md): image-builder `qemu` 산출물(qcow2)을 템플릿으로 — 따로 된 한 번 명령은 없고
있는 명령 넷이다(설계의 `volume download --template`은 없다):

```bash
orbivisorctl volume import k8s-1-36-4 --pool ceph --file ubuntu-2404-kube-v1.36.4 --source-format qcow2
#   또는 volume download k8s-1-36-4 --pool ceph --url https://images.corp/….qcow2 --sha256 <hex> --source-format qcow2
orbivisorctl vm create k8s-1-36-4 --disk k8s-1-36-4 --nic k8s-nodes --cores 2 --memory 2048
orbivisorctl vm set k8s-1-36-4 --guest-agent on
orbivisorctl template convert k8s-1-36-4
```

virtio-scsi 컨트롤러는 공급자가 복제할 때 단다(`scsiController`). 실험실은 Ubuntu 24.04 클라우드 이미지 + `-lab` 템플릿.

## 웹 화면

가상 머신 묶음의 **Kubernetes**(`/kubernetes`, 레이블 `k8s.orbivisor.io/cluster`가 있는 VM이 있을 때만 메뉴에 보임): 클러스터마다
제어부·작업 VM 수, 켜짐, PV 수·합 크기, LB 수, 폴더. 줄을 누르면 VM·PV·LB 표와 "지우려면 관리 클러스터에서 `kubectl delete cluster`"
안내. VM 상세·볼륨 목록·LB 서랍에 칩 "쿠버네티스가 관리 — <클러스터>", 지우기 확인에 경고. 읽기 전용이다([웹 화면 둘러보기](web-ui.md)).

## 판 묶음

`k8s/versions.env`가 한 곳이다(go.mod·차트·CI·e2e가 읽음).

| 무엇 | 판 |
|---|---|
| Go | 1.26.12 (`terraform/`과 같음) |
| 쿠버네티스 라이브러리 | k8s.io/* v0.36.3, controller-runtime v0.24.1 |
| Cluster API | v1.14.4 (계약 v1beta2) |
| CSI 스펙·csi-sanity·gRPC | v1.13.0 · v5.6.0 · v1.83.2 |
| CSI 사이드카 | provisioner v6.4.1, attacher v4.13.1, resizer v2.3.1, snapshotter·snapshot-controller v8.7.1, node-driver-registrar v2.18.1, livenessprobe v2.20.1 |
| 작업 클러스터 | 쿠버네티스 1.34 이상(provisioner v6.4 요구), e2e는 1.36.4 |
| kind(관리·e2e) | v0.33.0, `kindest/node:v1.36.4` |
| Helm·controller-gen·kustomize·envtest | v3.22.1 · v0.21.0 · v5.8.1 · 1.36.2 |
| 이미지 바탕 | distroless static(nonroot), CSI 노드 `debian:bookworm-slim` |

구성 요소는 같은 판의 Orbivisor와 한 판 앞까지 받는다. 이미지는 CI가 만들기만 한다(`make -C k8s images`, amd64·arm64) — 게시는 하지 않는다.

## 섞인 판

기능 넷 — `disk-ids`(serial·WWN·virtio-scsi), `disk-attach`(붙이기·떼기 끝점·`vm.disk`), `volume-snapshots`, `k8s-integration`
(instance-id·복제 레이블·토큰 만료·울타리·`?label=`) — 을 모든 노드가 알려야 새 끝점이 답한다(아니면 409 `cluster_upgrading`).
구성 요소는 `GET /cluster/features`(로그인한 누구나 — 이름·판·기능)로 확인한다: CSI Probe `FAILED_PRECONDITION`(RPC는 `UNAVAILABLE`),
CCM은 시작 실패, CAPI는 조건 `OrbivisorTooOld`. 그 끝점이 없는(계획 88 전) 서버는 기능이 하나도 없는 것으로 본다.

## e2e

`k8s/test/e2e`(빌드 태그 `e2e`, 설계 §15.1)가 진짜 Orbivisor 위에서 한 번에 돈다: kind 관리 클러스터(또는 `E2E_MGMT_KUBECONFIG`) →
`clusterctl init`(로컬 저장소) → `k8s credentials` → `-lab` 템플릿으로 제어부 1 + 작업 1 → CNI(기본 flannel)·CSI·CCM →
PVC 쓰기·읽기 → 온라인 늘리기 → 스냅샷 → 스냅샷에서 PVC → 블록 PVC → 작업 노드 2로 늘려 다른 노드에서 다시 붙이기 → LB 서비스
curl → 작업 노드 1로 → 울타리(B 클러스터 토큰의 볼륨을 A의 CSI 토큰이 지우기·붙이기 403) → 네임스페이스 지우기(PV·스냅샷·LB 0)
→ 클러스터 지우기(레이블 VM·볼륨·LB 0) → 자격·kind 정리.

```bash
cd k8s && go test -tags e2e -count=1 -timeout 3h -v ./test/e2e
```

| 변수 | 뜻 |
|---|---|
| `E2E_ORBIVISOR_URL`·`_TOKEN`·`_CA_FINGERPRINT` | 관리자 토큰(확인·정리) |
| `E2E_TEMPLATE`·`E2E_POOL`·`E2E_NETWORK`·`E2E_LB_FOLDER` | 필수 |
| `E2E_LB_NETWORK`·`E2E_EXTERNAL_NETWORK` | VIP 네트워크(기본 노드 것)·바깥 VIP 공급자 네트워크(관리 클러스터·시험이 닿는 곳) |
| `E2E_MGMT_KUBECONFIG`·`E2E_CAPI_IMAGE_ARCHIVE`·`E2E_IMAGE_TAG` | 관리 클러스터(비면 kind), kind에 넣을 `docker save` 파일, 이미지 태그(기본 `e2e`) |
| `E2E_NODE_IMAGES_URL` | 노드가 kubeadm 전에 `ctr images import`할 CSI·CCM 이미지 묶음 URL(게시하지 않으므로) |
| `E2E_CLUSTER`·`E2E_CLUSTER_TIMEOUT`·`E2E_STEP_TIMEOUT`·`E2E_KEEP` | 이름(기본 `e2e`), 60분·20분, 1이면 정리 안 함 |
| `ORBIVISOR_{CONTROL_PLANE,WORKER}_{VCPUS,MEMORY_MIB,DISK_GIB}` | 노드 크기 |

PATH에 `kubectl`·`clusterctl`·`helm`·`orbivisorctl`(관리자로 로그인 — `ORBIVISOR_CONFIG`), kind를 쓰면 `kind`.

- **GitHub 탐침 `k8s-kvm`**(`.github/workflows/ci.yml`): `ci-probe/**` 가지에서 손으로(workflow_dispatch)만. x86 KVM 러너에
  `k8s/test/e2e/kvm-host.sh`가 Orbivisor 한 노드(공유 dir 풀, OVN, NAT 브리지의 공급자 네트워크, 라우터 뒤 SDN, Ubuntu 클라우드 이미지
  템플릿)를 세우고 같은 스위트를 돌린다.
- **실험실**(svc01·svc02, aarch64 TCG): svc01에 NFS 공유 풀 `e2e-nfs`, NAT 브리지 `k8sbr0`(10.78.0.1/24)의 공급자 네트워크 `e2e-ext`,
  라우터 `e2e-r` 뒤 SDN `e2e-k8s`(10.77.0.0/24), 네트워크 폴더 `/k8s-e2e`, Ubuntu 24.04 arm64 템플릿 `e2e-node-tmpl`, root podman의 kind
  관리 클러스터 — 끝점·서비스 LB는 바깥 VIP(10.78.0.5x)로 닿는다. 노드는 제어부 2560 MiB·작업 2048 MiB, 각 10 GiB. 단계별 결과와 시간은
  계획 88 실행 기록의 "88-11 실험실 e2e".

## 한계

- RWX 없음 — NFS 풀이면 상류 `csi-driver-nfs`. 볼륨 줄이기·`ControllerModifyVolume`·다른 풀로 복제/스냅샷 없음.
- 노드 로컬 풀 PV는 VM이 그 노드에 고정될 때만(기본·문서는 공유 풀). 로컬 풀의 `GetCapacity`는 풀 전체 여유(근사).
- 영역이 바뀌는 VM 옮김에서 노드 `topology.kubernetes.io/zone`이 낡을 수 있다(공유 풀 PV는 무관, `node.orbivisor.io/host`만 갱신).
- Orbivisor LB: IPv4·TCP/UDP·리스너 16·멤버 64·TCP 건강 검사만. 큰 클러스터는 다른 `LoadBalancerClass`와 함께.
  `lbFolder`를 바꿔도 있는 LB를 옮기지 않는다. 클래스 이름으로 Orbivisor LB를 고르는 것은 없다.
- 부트스트랩 `user_data`는 VM 스펙에 남는다(누구에게나 가림 + kubeadm 토큰 TTL).
- Cluster API: 배치 규칙을 만들지 않아 켠 뒤 HA·DRS가 제어부를 한 노드로 모을 수 있다. ClusterClass 꾸러미·`clusterctl move`·ignition은
  없다. kube-vip 템플릿은 실험실에서 확인하지 않았다.
- CSI 볼륨 건강은 `NodeGetVolumeHealth`(CSI 1.13) — kubelet이 아직 부르지 않으면 쿠버네티스에 보이지 않는다.
- 설정 이력의 출처는 구성 요소 요청도 `api`로 적는다(주체 칸에 토큰 이름 `k8s-<클러스터>-csi` …).
- 레지스트리 게시(이미지·차트·clusterctl 목록)는 하지 않는다. 자격 꾸러미를 지우는 명령이 없다.
- aarch64 TCG 실험실의 e2e는 느리다(노드 하나 서는 데 수십 분) — 전체는 탐침 `k8s-kvm`.

## Proxmox·vSphere와 견주기

| | Proxmox VE(커뮤니티) | vSphere | Orbivisor |
|---|---|---|---|
| CSI | `proxmox-csi-plugin` — virtio-scsi, PV 이름에서 뽑은 WWN, 로컬 풀은 노드 영역, 노드당 24 | vSphere CSI — 디스크 UUID → `wwn-0x…`, 노드 id = DMI VM UUID | virtio-scsi LUN, 볼륨 id의 serial·WWN, 노드 id = DMI = VM id, 노드당 32, 스냅샷·복제·블록·온라인 늘리기 |
| CCM | providerID `proxmox://<region>/<vmid>`, zone = 호스트, LB 없음 | CPI(노드만), LB는 NSX·AVI | providerID `orbivisor://<vm-id>`, zone = 노드 레이블, **LB = Orbivisor 부하 분산기**(바깥 VIP·Local 정책) |
| Cluster API | CAPMox — 전체 복제, cloud-init ISO, in-cluster IPAM, kube-vip | CAPV | 템플릿 링크드 클론 + NoCloud, SDN IPAM·`ipPoolRef`, Orbivisor LB 또는 kube-vip |
| 자격 | 구성 요소마다 사용자·토큰, 최소 역할 | 서비스 계정·역할 | 클러스터마다 폴더 + 구성 요소마다 범위 토큰 + **서버 쪽 레이블 울타리** |
| 운영 화면 | 없음 | vSphere with Tanzu(유료) | 읽기 전용 `/kubernetes` + "쿠버네티스가 관리" 칩 |

Proxmox·vSphere 칸은 설계 조사(2026-12-05)의 공개 문서 값이다.
