# 계획 139 설계: NFV 1차 — vhost-net·멀티큐, 허용 주소, 라우터 정책(서비스 체이닝)

## 문제(사용자)

"네트워크 SDN에서 NFV 기능이 포함되어 있나?" → 조사 결과 OVN 안의 네트워크 기능(분산 라우터·SNAT·유동 IP·L4 LB·분산 방화벽·QoS)은
있지만, 방화벽·라우터 같은 **VNF VM을 올려 쓰는 데 필요한 것**이 없다. 사용자: "하드웨어 없이 되는 것부터 계획 세워서 진행해줘".
하드웨어가 필요한 SR-IOV NIC·DPDK·오프로드는 이 계획에서 뺀다(x86 장비가 들어온 뒤).

지금 막히는 것:

1. **패킷 처리 성능.** QEMU 명령 줄이 `-netdev tap,fd=N`뿐이라 vhost-net 없이 QEMU 사용자 공간이 모든 패킷을 나른다
   (계획 98-4부터 orbivisord가 tap을 열어 넘기고, SELinux로 QEMU는 `/dev/vhost-net`을 스스로 열 수 없다). 큐도 하나라 VNF의
   vCPU 여럿이 NIC 하나를 나눠 쓰지 못한다.
2. **포트 보안.** 주소가 있는 NIC는 제 주소로만 보낼 수 있다(커널 NIC nftables, OVN `port_security`). 남의 패킷을 넘겨주는
   라우터·방화벽 VM은 버려진다(OpenStack `allowed_address_pairs`가 없음).
3. **서비스 삽입·체이닝.** 라우터는 목적지 정적 경로뿐이다. "t1에서 바깥으로 가는 것은 방화벽 VM을 지나게"를 표현할 길이 없다.

## 고른 꼴

### 139-1 vhost-net·멀티큐

- **vhost-net은 칸 없이 저절로.** 노드가 VM을 켤 때(또는 NIC를 핫플러그할 때) 가속이 KVM이고 `/dev/vhost-net`을 열 수 있으면
  virtio NIC 큐마다 vhost fd를 열어 tap fd와 함께 넘긴다: `-netdev tap,id=netI,fds=a:b,vhostfds=c:d` (큐 하나면
  `fd=`·`vhostfd=`). TCG·장치 없음·e1000e·사용자 NIC는 지금처럼 vhost 없이. 실패해도 VM 켜기를 막지 않는다(열지 못하면 vhost
  없이 + 노드 로그 경고). 노드 상태 `NodeStatus.vhost_net: bool`(열어 본 결과)로 웹·CLI에 보인다.
- **SELinux.** 넘긴 fd라 QEMU가 장치를 열지 않는다. vhost fd는 tap처럼 라벨을 붙이지 않는다(장치). 정책 모듈(계획 98-6)에
  `vhost_device_t` `rw`가 없으면 더한다 — svirt 기본 정책에 이미 있으면 그대로.
- **멀티큐 칸.** `NicSpec.queues: Option<u8>` — 없음·1 = 큐 하나(지금과 바이트까지 같다). 2~16, virtio만(e1000e면 400
  `invalid_nic`), VM 최대 vCPU 이하(400). 큐가 둘 이상이면 tap을 `multi_queue`로 만들고(`ip tuntap add … multi_queue`, OVS tap도
  같은 tuntap으로 만든 뒤 붙이므로 같다) `IFF_MULTI_QUEUE`로 큐마다 연다. virtio 장치는 `mq=on,vectors=2N+2`.
- **핫플러그.** NIC 더하기는 큐마다 `getfd`(`netI-tap0`…·`netI-vhost0`… — 큐 하나면 옛 이름 `netI-tap`·`netI-vhost`) 뒤 `netdev_add {type:tap, fds:"a:b", vhostfds:"c:d"}`.
  실패하면 넘긴 이름을 `closefd`.
- **마이그레이션.** 큐 수는 스펙이라 양쪽이 같다. vhost 여부는 노드마다 달라도 된다(게스트에 보이지 않음).
- **기능 상수** `nic-multiqueue`: 모든 노드가 알릴 때만 `queues`를 받는다(옛 노드는 NIC 스펙의 모르는 칸을 거절 — 409
  `cluster_upgrading`). vhost-net 자체는 상수가 필요 없다(노드 안의 일).
- CLI `vm nic add … --queues 4`·`vm nic set … --queues`(꺼진 VM만 — 켜진 VM 409 `vm_running`), `vm get`에 `queues`. 웹 NIC 편집에
  "큐" 숫자 칸(virtio일 때만, 도움말: 게스트 Linux는 vCPU 수까지 저절로 켠다).

### 139-2 허용 주소

- **칸.** `NicSpec.allowed_addresses: Vec<Cidr>` — 16개까지, 겹침 허용 안 함(400), 주소가 있는(`ips`) NIC에만(없으면 이미 검사가
  없으므로 400 `invalid_nic` "allowed addresses need NIC addresses"). `0.0.0.0/0`·`::/0`도 된다(라우터 VNF).
- **뜻.** 보낸 주소 검사가 `ips`(+계획 128 전환 주소)와 함께 이 대역을 받는다. MAC 검사는 그대로(VNF는 제 MAC으로 보낸다).
  보안 그룹 규칙은 그대로 적용된다. 내장 DHCP·IPAM·ARP 응답은 `ips`만(허용 주소에 DHCP·ARP를 주지 않는다).
  - 커널 NIC: `PortSecurity.ips` 옆에 `prefixes: Vec<Cidr>` — nft 집합을 `flags interval`로 두고 대역을 넣는다.
  - OVN: `port_security`의 주소 목록 끝에 대역을 붙인다(OVN은 `MAC IP/plen` 꼴을 받는다). 들어오는 쪽(목적지 검사)도 같은
    목록이라 VNF로 라우팅된 남의 목적지 패킷이 들어간다.
- **권한(보안).** 허용 주소는 같은 네트워크의 남의 주소를 흉내 낼 수 있게 하므로 VM 편집 권한(`vm.config`)만으로는 안 된다:
  바꾸는 요청(만들기·NIC 더하기·NIC 고치기·복제 템플릿에서 가져오기 포함)은 그 NIC 네트워크의 `network.config`가 있어야 한다
  (없으면 403). 값이 그대로인 편집은 권한을 보지 않는다. 감사 로그에 남는다(기존 VM 편집 감사).
- **기능 상수** `nic-allowed-addresses`(옛 노드는 모르는 칸 거절 — 409 `cluster_upgrading`).
- CLI `vm nic add|set … --allowed-address 10.0.0.0/8 --allowed-address 0.0.0.0/0`, `--no-allowed-addresses`. 웹 NIC 편집에 "허용 주소"
  글 칸(쉼표로 여럿), 경고 글 "이 NIC가 다른 주소로 보낼 수 있습니다(라우터·방화벽 VM용)".

### 139-3 라우터 정책(서비스 체이닝)

- **칸.** `RouterSpec.policies: Vec<RouterPolicy>` — 64개까지.
  ```
  RouterPolicy {
    priority: u16,              // 1..=32767, 높을수록 먼저. 같은 우선순위 둘은 400
    from_network: Option<String>, // 이 라우터 인터페이스 네트워크에서 들어온 것만(inport)
    source: Option<Cidr>, destination: Option<Cidr>,
    protocol: Option<PolicyProtocol>, // tcp | udp | icmp
    ports: Option<PortRange>,   // 목적지 포트, tcp·udp일 때만
    action: PolicyAction,       // reroute { nexthop: IpAddr } | drop | allow
    description: Option<String> // 200자 이하
  }
  ```
  - `from_network`는 이 라우터의 인터페이스여야 하고, `reroute.nexthop`은 붙은 서브넷 안(정적 경로와 같은 규칙), 출발·목적지와
    같은 체계. 조건이 하나도 없으면 400(모든 트래픽을 잡는 정책은 실수다 — 필요하면 `0.0.0.0/0`을 적는다).
  - 사용자는 OVN 조건식을 쓰지 않는다. 서버가 구조화된 칸으로 `match`를 만든다(주입 없음):
    `inport == "lrp-…" && ip4.src == 10.10.0.0/24 && ip4.dst == 0.0.0.0/0 && tcp && tcp.dst >= 80 && tcp.dst <= 443`.
- **OVN.** `Logical_Router_Policy` 행(`external_ids`에 클러스터 꼬리표 — 지금 정적 경로처럼 내 것만 맞춘다), 라우터의 `policies`
  열. `reroute`는 `nexthops: [ip]`.
- **체이닝.** 정책을 "들어온 네트워크"로 이어 건다: `from t1 → VNF1(svc1 망)`, `from svc1 → VNF2(svc2 망)`, svc2에서 온 것은 정책
  없이 보통 경로. 안내서에 이 예(방화벽 → IDS 차례)를 그림과 함께 둔다. 따로 "체인" 리소스는 만들지 않는다(정책으로 충분, 더 쉬운
  꼴은 쓰임을 본 뒤).
- **기능 상수** `router-policies`. CLI `router policy add r1 --priority 100 --from t1 --destination 0.0.0.0/0 --reroute 10.30.0.5`,
  `router policy remove r1 100`, `router get`에 정책 표. 웹 라우터 서랍에 "정책" 표(더하기·빼기).
- **권한.** 라우터 편집과 같다(라우터의 `network.config`). 정책은 그 라우터에 붙은 네트워크의 트래픽만 바꾼다.

## 접근 방법(고른 까닭)

- vhost: (가) 칸 없이 저절로 ← 고름(OpenStack·Proxmox 모두 기본으로 켠다, 끌 까닭이 없다) (나) NIC마다 켜고 끄는 칸 — 쓸모가
  없고 칸만 는다.
- 허용 주소: (가) CIDR 목록 ← 고름(Neutron `allowed_address_pairs`와 같은 쓰임, 좁게 줄 수 있다) (나) 포트 보안 끄기 하나 —
  단순하지만 MAC 위조까지 열고 너무 넓다. (가)로 `0.0.0.0/0`을 주면 거의 같은 효과에 MAC 검사는 남는다.
- 체이닝: (가) 라우터 정책 ← 고름(OVN에 있는 그대로, Neutron·NSX도 정책 경로로 서비스 삽입) (나) OVN 네트워크 기능
  삽입(`Network_Function`, OVN 25.09 이후) — 우리 OVN 판에 없을 수 있고 L2 투명 삽입이라 VNF 구성이 다르다. 나중. (다) 따로 체인
  리소스 — 정책 위에 얹는 편의라 쓰임을 본 뒤.

## 보안

- 139-1: 새 권한 없음. 노드가 여는 장치가 늘 뿐(`/dev/vhost-net`, orbivisord 권한). QEMU에 넘기는 fd는 그 VM의 것만. SELinux는
  넘긴 fd 사용만 허용(QEMU가 장치를 여는 허용은 더하지 않는다).
- 139-2: 주소 흉내 위험 → `network.config` 권한, 주소 있는 NIC만, 16개 상한, MAC 검사 유지, 감사 로그. 기본은 빈 목록(지금과 같음).
- 139-3: 사용자 입력이 OVN `match`가 되므로 문자열을 받지 않고 구조화된 칸에서 서버가 만든다(이름은 서버가 정한 `lrp-` 포트 이름).
  정책은 같은 라우터 안의 트래픽만 바꾼다. 64개 상한.
- 각 하위 계획은 머지 전 자기 diff 보안 검토를 한다.

## 시험

- 단위: 명령 줄(`fds`/`vhostfds`/`mq`), tap 여는 깃발, 스펙 검사(큐·허용 주소·정책), nft 규칙 글, OVN NB 행(가짜 OVSDB).
- API: 권한(허용 주소 403), 409 `cluster_upgrading`, 라우터 정책 CRUD.
- 랩(svc01/svc02, aarch64 TCG): 멀티큐 tap과 `mq=on` 게스트 부팅, 허용 주소로 VNF VM이 남의 출발 주소로 보내기(커널 NIC), vhost는
  TCG라 꺼진 길만 본다(KVM 길은 x86 장비가 들어온 뒤). OVN 정책은 sdn 다중 노드 시험(컨테이너)과 가짜 OVSDB.

## 하지 않는 것

SR-IOV NIC VF·PCI 패스스루, DPDK·OVS-DPDK·하드웨어 오프로드(장비 필요), L2 투명 서비스 삽입, ECMP 정책, 정책의 IPv6 흐름 표시,
VNF 관리(MANO·VNFM), 체인 리소스.
