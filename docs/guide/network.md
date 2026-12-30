# 네트워크

영역·네트워크·서브넷(내장 DHCP·포트 보안), VXLAN 네트워크, VM 방화벽(보안 그룹), 물리 네트워크(포트·본딩·LLDP), SDN(OVN) 네트워크.
처음 보는 사람은 [README](../../README.md)의 빠른 시작부터.

- [영역·네트워크·서브넷](#영역네트워크서브넷)
- [VXLAN 네트워크](#vxlan-네트워크)
- [VM 방화벽 (보안 그룹)](#vm-방화벽-보안-그룹)
- [물리 네트워크: 포트·본딩·LLDP](#물리-네트워크-포트본딩lldp)
- [SDN (OVN)](#sdn-ovn)

## 영역·네트워크·서브넷

계획 107부터 네트워크는 **영역(zone) → 네트워크 → 서브넷** 한 흐름으로 만든다(Proxmox SDN의 zone·VNet·subnet, NSX의 transport
zone·segment와 같은 자리). 영역은 네트워크가 "어디에 어떻게 펼쳐지나"다 — 노드의 Linux 브리지, 노드 사이 커널 VXLAN, OVN 오버레이,
OVN 물리망. 관리자가 영역을 한 번 두면(이미 있는 네트워크의 영역은 저절로 생긴다) 사용자는 **영역 + 이름 + 태그 + 주소**만 고른다.
OVN이 없는 커널 네트워크(브리지·VXLAN)도 서브넷·IPAM·고정 IP·**내장 DHCP**·**포트 보안**을 갖는다. OVN은 라우터·유동 IP·부하 분산이
필요할 때 쓰는 고급 영역으로 남는다.

```
영역(zone)            bridge-vmbr0          vxlan              overlay             physnet-ext
  뒷받침              노드 브리지 vmbr0      커널 VXLAN         OVN Geneve          OVN 물리망 ext
  태그                VLAN(없으면 flat)      VNI(없으면 자동)    없음                VLAN(없으면 flat)
   │
   └─ 네트워크        lan (VLAN 20)          lab (VNI 1000)     tenant-a            dmz (VLAN 100)
        │
        └─ 서브넷     192.168.20.0/24 고정   10.9.0.0/24 DHCP   10.10.0.0/24 DHCP   198.51.100.0/24
             │
             └─ VM NIC 주소(IPAM, NIC 스펙 `ips`) → 내장 DHCP·OVN DHCP·cloud-init이 게스트에 넣음
```

### 영역 다섯

| 종류(`kind`) | 뒷받침 | 태그 | 주소를 주는 것 | 쓸 수 있는 때 | 만드는 사람 |
|---|---|---|---|---|---|
| `bridge` | 노드마다 같은 이름의 Linux 브리지(`vmbr0`, 관리자가 만들어 둠) | VLAN 1~4094(브리지가 VLAN-aware여야), 없으면 태그 없음 | 내장 DHCP·cloud-init 고정, 또는 바깥 LAN DHCP | 그 브리지가 있는 노드가 하나 이상 | 루트 `cluster.admin` |
| `vxlan` | 커널 VXLAN([VXLAN 네트워크](#vxlan-네트워크), OVN 없음) | VNI 1~16777215, 없으면 영역 범위에서 비어 있는 가장 작은 VNI | 내장 DHCP·cloud-init 고정 | 늘 | 폴더 `network.config` |
| `evpn` | 커널 VXLAN을 BGP EVPN으로 물리 스위치까지([EVPN 영역](#evpn-영역), OVN 없음) | 영역 범위 안의 VNI, 없으면 비어 있는 가장 작은 VNI | 내장 DHCP·cloud-init 고정 | 노드의 underlay 주소가 있을 때 | 폴더 `network.config` |
| `overlay` | OVN Geneve 논리 스위치([SDN](#sdn-ovn)) | 없음 | OVN DHCPv4·DHCPv6·RA | SDN이 준비됨 | 폴더 `network.config` |
| `physnet` | OVN 물리망([공급자 네트워크](#외부공급자-네트워크와-노드-physnet)) | VLAN 1~4094, 없으면 flat | OVN DHCP(기본 끔) | SDN이 준비되고 그 physnet이 준비된 노드가 하나 이상 | 루트 `cluster.admin` |

"만드는 사람"은 그 영역에 **네트워크**를 만드는 권한이다(지금 브리지·공급자 네트워크와 같은 규칙). 영역 자체를 만들고 바꾸고 지우는 것은
늘 루트 `cluster.admin`이고, 보기는 루트 `system.read`나 공간 구성원(비관리자도 네트워크를 만들 때 영역을 고른다)이다.

```bash
orbivisorctl zone create bridge-vmbr0 --bridge vmbr0 --description "rack LAN"
orbivisorctl zone create vxlan --vxlan --mtu 8950 --tags 1000-1999   # 점보 underlay
orbivisorctl zone create physnet-ext --physnet ext
orbivisorctl zone list
# NAME          KIND     BACKING  NETWORKS  NODES  USABLE
# bridge-vmbr0  bridge   vmbr0    1         3/3    yes
# vxlan         vxlan    -        1         3/3    yes
# overlay       overlay  -        1         3/3    yes
# physnet-ext   physnet  ext      1         2/3    yes
# bridge-vmbr9  bridge   vmbr9    0         0/3    no (bridge_missing)
orbivisorctl zone show vxlan                                # JSON(셈한 칸 포함)
orbivisorctl zone update vxlan --no-mtu --tags 1000-4999    # 설명·MTU·태그 범위만
orbivisorctl zone delete bridge-vmbr9                       # 그 영역의 네트워크가 없어야 한다
```

- **영역 하나에 뒷받침 하나.** 같은 브리지·같은 physnet을 가리키는 영역은 둘이 될 수 없고(409 `zone_backing_in_use`), 그래서 `vxlan`·
  `overlay` 영역은 클러스터에 하나씩이다. 뒷받침은 만든 뒤 바꿀 수 없다(409 `zone_immutable`). 이름은 네트워크 이름 규칙과 같고 영역은
  폴더 밖(클러스터 전체)이다.
- **MTU·태그 범위.** `--mtu`(1280~9000)는 `vxlan`·`overlay`만 — 그 영역의 새 네트워크가 MTU를 주지 않을 때 쓴다(없으면 VXLAN 1450·
  오버레이 1442). `--tags A-B`는 `bridge`·`physnet`이면 VLAN, `vxlan`이면 VNI 범위이고 `overlay`에는 없다. 범위는 **자동으로 고를
  때만** 쓰인다(VXLAN의 VNI 자동) — 범위 밖 태그를 직접 주는 것은 막지 않는다. `--no-mtu`·`--no-tags`는 빼기, `--description ""`은 설명 빼기.
- **영역 화면의 셈.** `NETWORKS`는 그 영역의 네트워크 수(읽을 수 없는 것도 센다), `NODES`는 위트니스를 뺀 노드 가운데 그 영역을 실을
  수 있는 노드(bridge는 그 브리지가 있는 노드, vxlan은 underlay가 있는 노드, overlay는 chassis `ready`, physnet은 그 physnet이 `ready`)다.
  못 쓰는 까닭은 `sdn_not_ready`(SDN이 서지 않음)·`bridge_missing`(브리지가 있는 노드가 없음)·`physnet_missing`(그 physnet이 준비된
  노드가 없음). bridge 영역은 `vlan_aware`(브리지가 있는 모든 노드에서 `vlan_filtering 1`인지 — 태그 네트워크를 만들 수 있는지)도 보인다.
- **저절로 생기는 영역.** 리더가 30초마다 네트워크의 뒷받침마다 영역이 있는지 보고 없으면 만든다 — 이름 `bridge-<브리지>`·`vxlan`·
  `overlay`·`physnet-<physnet>`(소문자, `[a-z0-9-]` 밖은 `-`; 이름이 이미 쓰였으면 `-2`, `-3` …), 설명 "created automatically for
  existing networks", 감사 시스템 항목 `network-zone.auto`. SDN이 준비되면 네트워크가 없어도 `overlay` 영역을 만든다. 그래서 업그레이드한
  클러스터는 손대지 않아도 지금 네트워크가 모두 어느 영역에 든다. 영역은 네트워크 스펙에 저장하지 않고 뒷받침 칸에서 셈하므로(네트워크의
  `bridge`·`vxlan`·`sdn` 칸 그대로) 영역을 지우고 다시 만들어도 네트워크는 바뀌지 않는다. 다만 네트워크가 남은 영역은 지울 수 없다(409
  `zone_in_use`, `details.networks` = 수).

### 영역에 네트워크 만들기

```bash
orbivisorctl network create lan --zone bridge-vmbr0 --tag 20 --subnet 192.168.20.0/24,static,gw=192.168.20.1,dns=192.168.20.53
orbivisorctl network create lab --zone vxlan --subnet 10.9.0.0/24              # VNI 자동, IPv4는 내장 DHCP(기본)
orbivisorctl network create tenant-a --zone overlay --subnet 10.10.0.0/24 --folder /teamA
orbivisorctl network create dmz --zone physnet-ext --tag 100 --subnet 198.51.100.0/24,dhcp
orbivisorctl network list
# NAME      ZONE          TYPE      BRIDGE    VLAN/VNI  MTU   SUBNETS
# lan       bridge-vmbr0  bridge    vmbr0     20        -     192.168.20.0/24
# lab       vxlan         vxlan     oplv1000  1000      8950  10.9.0.0/24
# tenant-a  overlay       sdn       br-int    -         1442  10.10.0.0/24
# dmz       physnet-ext   provider  br-int    ext:100   1500  198.51.100.0/24
```

서버가 영역과 `--tag`를 지금 꼴의 네트워크 스펙으로 펼친다 — bridge → `bridge`+`vlan`, vxlan → `vxlan{vni}`(+영역 MTU), overlay →
`sdn{}`(+영역 MTU), physnet → `sdn{provider{physnet, vlan}}`. 저장되는 네트워크는 뒷받침 칸으로 만든 것과 바이트까지 같고, 옛 꼴
(`--bridge`·`--vxlan`·`--sdn`, API `{"spec": {"vxlan": …}}`)도 그대로 받는다. `ZONE` 열은 목록이 영역을 읽어 찾는다(읽을 수 없으면 `-`).

- **태그.** `--tag`는 `--zone`과만 쓴다. bridge·physnet은 VLAN(없으면 태그 없음), vxlan은 VNI(없으면 영역 범위에서 비어 있는 가장 작은 VNI,
  다 쓰였으면 409 `vni_in_use`), overlay에 주면 400.
- **오류.** `--zone`과 뒷받침 칸(`--bridge`·`--vlan`·`--vxlan`·`--sdn`·`--provider`)을 함께 주면 400 `zone_with_backing`, 없는 영역 404
  `zone_not_found`, 못 쓰는 영역 409 `zone_unusable`(`details.reason`은 위 까닭). MTU(`--mtu`)는 vxlan·overlay·physnet 네트워크만(bridge는
  브리지의 MTU — 400). 권한·폴더·할당량은 뒷받침 칸으로 만들 때와 같다.
- **VNI 겹침.** 같은 VNI는 API 앞검사(409 `vni_in_use`)에 더해 Raft가 막는다 — 두 API 노드가 동시에 같은 VNI를 만들어도 하나만 된다
  (키가 생기기 전에 겹쳐 있던 네트워크는 그대로 두고 새 쓰기만 막는다).

### 주소: DHCP·고정·관리 안 함

네트워크의 주소 주기는 서브넷마다 셋 가운데 하나다. 서브넷이 있으면 **IPAM**이 NIC마다 주소를 정해 NIC 스펙 `ips`에 둔다(SDN과 같은 칸·
같은 겹침 검사 — [IPAM](#개념)·[VM NIC 주소](#vm-nic-주소)). 어느 길이든 게스트가 받는 주소는 Orbivisor가 정한 그 주소다.

| 주소 주기 | 서브넷 | 커널 네트워크(bridge·vxlan) | OVN 네트워크(overlay·physnet) |
|---|---|---|---|
| **DHCP 자동 할당** | 있음, `dhcp` | orbivisord의 내장 DHCP가 VM tap 위에서 그 NIC의 주소만 준다(아래). cloud-init은 `dhcp` | OVN 내장 DHCP |
| **고정 주소** | 있음, `static`(`dhcp=off`) | cloud-init이 network-config에 `static` 주소·게이트웨이(준 경우)·DNS를 넣는다 | cloud-init `static` |
| **관리 안 함** | 없음 | 지금처럼 L2만 — 바깥 LAN DHCP나 게스트 설정, VM마다 cloud-init 칸 | L2만(포트 보안은 MAC만) |

- **`--subnet CIDR[,dhcp|static][,gw=IP][,dns=IP+IP][,pool=A-B+C-D]`**(`gw=`는 `gateway=`와 같고 `dhcp=on|off`도 된다). 낱말을 빼면
  IPv4는 overlay·커널 네트워크에서 DHCP, physnet에서 고정이다. 서브넷은 체계마다 하나, 나중에 `network subnet add|set|remove`로 바꾼다
  (커널 네트워크도 — [서브넷 바꾸기](#네트워크와-서브넷)). 서브넷을 더하면 주소가 없는 NIC(켜진 VM 포함)가 곧바로 주소를 받는다.
- **이미 쓰는 네트워크에 서브넷을 더할 때.** 켜진 VM의 NIC도 주소를 받는 순간 [포트 보안](#포트-보안)이 몇 초 안에 켜진다 — 게스트가
  바깥 DHCP나 손으로 둔 다른 주소를 쓰고 있으면 그 주소로 보내는 것이 막힌다(DHCP 서브넷이면 게스트가 주소를 다시 받을 때 — 갱신 실패 뒤나
  재부팅 — 정한 주소를 받고, 고정이면 게스트 설정을 바꾼다). 바깥 DHCP를 쓰던 bridge 네트워크라면 VM을 끄거나 게스트 주소를 먼저 맞춘다.
- **커널 네트워크 서브넷의 제약.** IPv6는 고정만이다(`dhcp`·`ipv6-mode` 400 `invalid_subnet` — 커널 영역에는 RA·DHCPv6가 없다).
  `floating`은 공급자 네트워크 전용 그대로(400).
- **게이트웨이는 준 경우에만 알린다.** 커널 네트워크는 `gw=`를 준 서브넷만 DHCP 옵션 3·cloud-init `gateway`로 기본 경로를 준다. 주지
  않으면 첫 호스트 주소를 예약만 하고 알리지 않는다 — 밖으로 나갈 길이 없는 격리 VXLAN 망이 게스트의 기본 경로를 빼앗지 않게.
  (OVN 쪽은 지금 규칙 그대로 — 라우터에 붙은 네트워크와 공급자 네트워크만.)
- **물리망 주소는 풀 안에서.** 서브넷이 있는 bridge 네트워크는 공급자 네트워크처럼 비관리자가 `ip=`로 할당 범위(`pool`) 밖 주소를 고를 수
  없다(400) — 물리 LAN의 주소를 마음대로 잡지 못하게. bridge 네트워크의 서브넷 바꾸기(`PATCH`)도 루트 `cluster.admin`이다.
- **어떤 것을 고르나.** 격리 사설망(vxlan·overlay)은 DHCP. 이미 DHCP 서버가 있는 물리 LAN(bridge·physnet)은 관리 안 함이 기본이고,
  Orbivisor가 주소를 정하게 하려면 **고정**을 권한다 — 내장 DHCP도 바깥 DHCP와 부딪히지 않지만(아래) 바깥 DHCP의 범위와 겹치지 않게
  `pool=`을 그 범위 밖으로 둔다.

### 내장 DHCP

커널 네트워크의 DHCP 서브넷은 **노드의 orbivisord가 VM tap 위에서** 답한다(꾸러미·dnsmasq 없음, OVN의 포트별 DHCP와 같은 모양).

- **대상.** 이 노드의 tap 가운데 커널 네트워크의 NIC이고, 네트워크에 DHCP IPv4 서브넷이 있고, NIC `ips`에 그 서브넷의 IPv4가 있는 것.
  tap마다 `AF_PACKET` 소켓 하나(BPF로 tap에서 들어오는 IPv4 UDP 67만)를 열고 답을 **같은 tap으로만** 내보낸다 — 브리지·물리 LAN·다른
  노드로 나가지 않는다. 그래서 노드마다 자기 VM만 알고, 같은 브리지의 다른 DHCP 서버와도 부딪히지 않는다.
- **그 NIC의 주소만.** DHCPv4(DISCOVER→OFFER, REQUEST→ACK, 다른 주소를 청하면 NAK, INFORM→ACK)뿐이고, 보낸 MAC이 NIC의 MAC과
  다르면 답하지 않는다(게스트 안 다른 MAC·중첩 VM에는 주지 않음). RELEASE·DECLINE에도 주소는 풀로 돌아가지 않는다 — 주소는 IPAM이
  정한 것이다. 옵션: 서브넷 마스크, 라우터(게이트웨이를 준 경우만), DNS(`dns=`를 준 경우만), 호스트 이름(VM 이름), MTU(네트워크 MTU,
  bridge는 노드 브리지의 MTU), 임대 86400초·T1·T2, 서버 식별자(게이트웨이 또는 예약된 첫 호스트 주소 — 프레임이 tap 밖으로 나가지 않으므로
  실제 주소가 아니어도 된다). 서버 MAC은 네트워크로 정해져 VM이 노드를 옮겨도 같다.
- **바깥 LAN DHCP와 함께.** bridge 영역의 물리 LAN에 이미 DHCP 서버가 있어도 된다. 내장 DHCP NIC는 nftables의 **DHCP 가드**(`udp dport
  67 drop`)가 게스트의 DHCP 요청을 브리지로 넘기지 않으므로 바깥 서버는 그 요청을 보지 못하고 내장 답만 받는다. 서브넷이 없는 NIC
  (관리 안 함)와 고정 서브넷 NIC는 가드가 없어 바깥 DHCP를 지금처럼 쓴다.
- **수명.** VM 켜기·멈춤·마이그레이션·NIC 핫플러그·서브넷 바꾸기마다 대상을 다시 셈하고 60초마다 다시 맞춘다. tap을 만든 직후 에이전트를 깨우므로
  게스트의 첫 DHCP를 놓치지 않는다. VM을 껐다 켜거나 다른 노드로 옮겨도 같은 주소다.
- **노드 요구와 상태.** Linux 노드만(`AF_PACKET`) — 노드는 기능 `kernel-dhcp`를 알리고, 스케줄러는 내장 DHCP NIC가 있는 VM을 그 노드에만
  둔다(아니면 409 `no_node`, 까닭 `kernel_dhcp_unsupported` — macOS 노드·옛 노드). `node get`의 `status.dhcp`는 `{serving: 답하는 tap 수,
  errors: ["<tap>: <까닭>"]}`(둘 다 없으면 칸 없음). 소켓을 열지 못한 tap이 5분 넘게 남으면 기본 경보 `default-dhcp-failing`(조건
  `dhcp_failing`, warning — [기본 안전 규칙](cluster.md#기본-안전-규칙))이 울린다.

### 포트 보안

주소(`ips`)가 있는 커널 NIC는 보안 그룹이 없어도 노드 nftables가 **위조를 막는다** — OVN `port_security`와 같은 보장이다.

- 나가는 프레임의 보낸 MAC은 NIC의 MAC, IPv4 보낸 주소는 NIC 주소나 `0.0.0.0`(DHCP DISCOVER), ARP 보낸 주소는 NIC 주소나 `0.0.0.0`, IPv6
  보낸 주소는 NIC 주소·링크 로컬 `fe80::/10`·`::`만 지난다. 나머지는 버린다 — 주소가 없는 체계(IPv4 서브넷만 있는 NIC의 IPv6)는
  `0.0.0.0`·링크 로컬만 지난다. 내장 DHCP NIC는 위의 DHCP 가드도 붙는다.
- 그룹이 없는 NIC는 이 검사만 하고 받아들인다(들어오는 것은 거르지 않음). 그룹이 있으면 검사 뒤 [보안 그룹](#vm-방화벽-보안-그룹) 규칙을 본다.
  테이블은 보안 그룹과 같은 `bridge opl_<태그>`의 `o_<tap>`·`i_<tap>` 체인이다.
- 그래서 **주소가 있는 커널 NIC의 VM은 방화벽이 되는 노드(`status.firewall: true`)에만 간다**(그룹을 건 VM과 같다 — 노드를 정해 두었으면 409
  `firewall_unsupported`). 켜기 직전에 규칙을 넣고, 넣지 못하면 켜지 않는다.
- 켜진 VM의 주소 바꾸기는 SDN과 같다 — 바꾸는 동안 포트 보안이 옛 주소도 받고, 내장 DHCP는 새 주소만 준다([켜진 VM의 주소
  바꾸기](#켜진-vm의-주소-바꾸기)). 서브넷이 없는 NIC는 지금과 바이트까지 같다(검사 없음).

#### 허용 주소 (라우터·방화벽 VM)

남의 패킷을 넘겨주는 VM(라우터·방화벽·VPN 같은 VNF)은 제 주소가 아닌 보낸 주소로 내보낸다. 포트 보안은 이것을 버리므로
그런 NIC에는 **허용 주소**(`allowed_addresses`, 계획 139-2)를 준다 — 포트 보안이 NIC 주소와 함께 받는 대역이다.

```sh
orbivisorctl vm nic add fw lan --allowed-address 10.20.0.0/16 --allowed-address 0.0.0.0/0
orbivisorctl vm nic set fw 1 --allowed-address 0.0.0.0/0      # 준 것으로 바꿈
orbivisorctl vm nic set fw 1 --no-allowed-addresses           # 모두 뺌
orbivisorctl vm get fw                                        # stderr: nic 1 (lan): allowed 0.0.0.0/0
```

- 대역은 NIC마다 16개까지, 서로 겹치지 않게(같은 대역 포함), **주소(`ips`)가 있는 NIC에만** 준다(아니면 400 `invalid_nic` — 주소가
  없으면 포트 보안도 없다). `0.0.0.0/0`·`::/0`도 된다(모든 곳으로 가는 라우터). IPv4 대응 IPv6(`::ffff:10.0.0.0/104`)는 선 위의
  패킷과 맞지 않으므로 400 `invalid_nic`이다 — IPv4(`10.0.0.0/8`)로 쓴다.
- **템플릿.** 허용 주소가 있는 VM도 템플릿이 된다(템플릿은 주소를 지우지만 허용 주소는 지닌다). 배포한 VM은 주소를 새로 받고
  허용 주소를 그대로 가져가며, 배포하는 사용자에게 `network.config`가 있어야 한다(아래).
- MAC 검사는 그대로다(VNF도 제 MAC으로 보낸다). 보안 그룹 규칙도 그대로 걸린다. 내장 DHCP·ARP 응답·IPAM은 NIC 주소만 쓴다 —
  허용 주소에는 DHCP 임대도 ARP 응답도 주지 않는다.
- 켜진 VM에서도 바꿀 수 있고 곧바로 적용된다(장치가 아니다). 웹은 VM 편집의 NIC 주소 칸 아래 [허용 주소] 칸(쉼표로 여럿)이고,
  값이 있으면 "이 NIC는 다른 주소로 송신할 수 있습니다(라우터·방화벽 VM용)"을 보인다.
- **보안.** 허용 주소는 같은 네트워크의 다른 VM 주소로 보내기(흉내)를 연다. 그래서 VM 설정 권한(`vm.config`)이나 NIC 붙이기
  (`network.assign`)로는 안 되고, **그 NIC 네트워크의 `network.config`**가 있어야 넣거나 넓힌다(403). VM 만들기·고치기·NIC 더하기뿐
  아니라 복제·템플릿 배포(원본의 허용 주소를 가져올 때), 스냅샷 되돌리기(지금보다 넓은 목록을 되살릴 때), 백업 복원, 다른 클러스터에서
  옮겨 오기, 네트워크 옮기기(허용 주소 NIC가 있으면 대상 네트워크의), 복구 시험 넘기기도 같다. 그대로 두거나 빼기만 하는 편집은 권한을
  보지 않는다. 바꾼 것은 VM 편집 감사 설명에 `nic[0].allowed=0.0.0.0/0`으로 남는다. 꼭 필요한 대역만 주고, 넓은 대역을 준 VM은
  보안 그룹으로 좁힌다.
- 모든 노드가 `nic-allowed-addresses`를 알릴 때만 받는다(버전이 섞인 클러스터는 409 `cluster_upgrading`).

### 요구와 버전이 섞인 클러스터

- **노드.** 커널 네트워크의 내장 DHCP·포트 보안은 Linux 노드와 nftables(`status.firewall: true`)가 필요하다. 위트니스·macOS 노드에는 그런
  VM이 가지 않는다. OVN 영역은 지금처럼 SDN([설정하기](#설정하기)).
- **기능.** `network-zones`(영역 리소스·영역 꼴 만들기·키퍼)와 `kernel-ipam`(커널 네트워크 서브넷·커널 NIC 주소·경보 `dhcp_failing`)은
  **클러스터의 모든 노드가 알려야** 쓴다 — 그 전에는 영역 쓰기, `--zone` 만들기, 서브넷이 있는 커널 네트워크 만들기·바꾸기, 커널 NIC
  `ip=`가 409 `cluster_upgrading`이고 키퍼는 쉰다. `kernel-dhcp`는 노드별(Linux 노드가 알림)이라 배치 조건으로만 본다.
- **바뀌지 않는 것.** 서브넷이 없는 커널 네트워크와 그 VM은 아무것도 바뀌지 않는다(IPAM·DHCP·포트 보안 모두 꺼짐, nftables 글·cloud-init
  그대로). 키퍼가 만드는 영역은 표시용 리소스뿐이다. 옛 웹·스크립트가 뒷받침 칸으로 만드는 요청도 그대로 받는다.

### CLI와 API

| CLI | 하는 일 |
|---|---|
| `zone list` | 영역 표(`NAME KIND BACKING NETWORKS NODES USABLE`) |
| `zone show Z` | 영역 하나(JSON, 셈한 칸 포함) |
| `zone create NAME --bridge B\|--vxlan\|--overlay\|--physnet P [--mtu N] [--tags A-B] [--description T]` | 영역 만들기(admin) |
| `zone update Z [--mtu N\|--no-mtu] [--tags A-B\|--no-tags] [--description T]` | 설명·MTU·태그 범위 바꾸기(admin, `If-Match`) |
| `zone delete Z` | 지우기(admin, 네트워크가 없어야) |
| `network create NAME --zone Z [--tag N] [--subnet …]… [--mtu N] [--folder F]` | 영역에 네트워크 |
| `network subnet add\|set\|remove`, `network ips NAME [--fill]` | 서브넷·주소(커널 네트워크도 — `UP`·`NODE`는 OVN 네트워크만, 커널은 `-`) |
| `vm create … --nic NET[,ip=A+B]` | NIC 주소(자동, 또는 직접) |

| API | 내용 |
|---|---|
| `GET /api/v1/network-zones` | `{revision, items}` — 항목은 영역(`id`·`name`·`labels`·`revision`·`spec`) + `networks`·`nodes_ready`·`nodes_total`·`vlan_aware`(bridge만)·`usable`·`reason`(못 쓸 때만). 루트 `system.read` 또는 공간 구성원 |
| `GET /api/v1/network-zones/{name}` | 하나(이름이나 id) |
| `POST /api/v1/network-zones` | `{"name": "bridge-vmbr0", "spec": {"backing": {"kind": "bridge", "bridge": "vmbr0"}, "description": "…", "tags": {"start": 100, "end": 199}}}` — `backing`은 `{"kind": "vxlan"}`·`{"kind": "overlay"}`·`{"kind": "physnet", "physnet": "ext"}`도, `mtu`는 vxlan·overlay만. 201 |
| `PUT /api/v1/network-zones/{name}` | `{"labels"?, "spec"}` 통째(`If-Match` 선택). 뒷받침이 다르면 409 `zone_immutable` |
| `DELETE /api/v1/network-zones/{name}` | 204, 네트워크가 있으면 409 `zone_in_use` |
| `POST /api/v1/networks` | 영역 꼴 `{"name": "lab", "zone": "vxlan", "tag": 1000, "spec": {"subnets": [{"cidr": "10.9.0.0/24"}], "folder": "…", "mtu": 1450}}`(`tag`·`spec` 선택) |
| `PATCH /api/v1/networks/{name}` | `{"subnets": […]}` — 커널 네트워크도 |
| `GET /api/v1/networks/{name}/ips` | 서브넷이 있는 모든 네트워크(서브넷 없는 커널 네트워크는 409 `network_immutable`), 커널 네트워크는 `live` 없음 |
| Node `status.dhcp` | `{serving, errors}` |

| 오류 코드 | 뜻 |
|---|---|
| 409 `zone_backing_in_use` | 같은 뒷받침의 영역이 이미 있음 |
| 409 `zone_immutable` | 영역의 뒷받침 바꾸기 |
| 409 `zone_in_use` | 네트워크가 남은 영역 지우기(`details.networks`) |
| 400 `zone_with_backing` | `zone`과 뒷받침 칸을 함께 줌 |
| 404 `zone_not_found` | 없는 영역 |
| 409 `zone_unusable` | 지금 못 쓰는 영역(`details.reason`: `sdn_not_ready`·`bridge_missing`·`physnet_missing`) |
| 409 `vni_in_use` | VNI가 쓰임, 또는 영역 범위에 빈 VNI 없음 |
| 400 `ips_without_subnet` | 서브넷이 없는 네트워크의 NIC에 `ip=`(옛 `ips_without_sdn`) |
| 400 `cloud_init_managed_nic` | 서브넷이 있는 NIC 자리의 cloud-init 주소 항목(옛 `cloud_init_sdn_nic`) |
| 409 `no_node` … `kernel_dhcp_unsupported` | 내장 DHCP NIC가 있는 VM을 둘 Linux 노드 없음 |

웹은 네트워크 화면의 **영역** 탭(`?tab=zones` — 영역 표, 영역 만들기 서랍의 [종류]·[기반]·[이름]·[MTU·태그 범위], 상세 서랍 `?zone=<이름>`의 네트워크·노드 준비·지우기)과 네트워크 작성기의 [영역]·[이름]·태그 패널(영역 종류마다 [태그(VLAN)]·[VNI와 MTU]·[MTU])·[주소](DHCP로 자동·고정 주소·관리 안 함)·[폴더]다. 쓰고 있는 커널 네트워크에 서브넷을 더하면 저장 전에 붙은 NIC 수와 주소·포트 보안이 켜진다는 경고를 보인다. 노드의 내장 DHCP 상태는 노드 상세 **네트워크** 탭에 있다.
선언형은 종류 `NetworkZone`(내보내기 `300-network-zones.yaml`, 네트워크보다 먼저 적용), Terraform은 `orbivisor_network_zone`([선언형](declarative.md)).

### Proxmox·NSX와 견주기

| | Proxmox VE 8 SDN | VMware NSX 4 | Orbivisor 계획 107 |
|---|---|---|---|
| 묶음 | zone(simple·VLAN·QinQ·VXLAN·EVPN) → VNet → subnet | transport zone(overlay·VLAN) → segment | 영역(bridge·vxlan·overlay·physnet) → 네트워크 → 서브넷 |
| 설정 적용 | `/etc/pve/sdn`을 "적용"으로 노드마다 ifupdown2 | NSX Manager → 전송 노드 | Raft에 쓰면 곧바로(적용 단추 없음), 이미 있는 네트워크의 영역은 저절로 |
| OVN 없는 영역의 IPAM | pve IPAM·NetBox·phpIPAM | IP 풀·세그먼트 DHCP 범위 | Raft IPAM(NIC 스펙 `ips`), 커널 영역도 |
| OVN 없는 영역의 DHCP | dnsmasq(simple 영역만, 노드마다 서버) | 세그먼트 DHCP·게이트웨이 DHCP(Edge) | 노드 tap 위 내장 DHCP — 그 NIC의 주소만, LAN 밖으로 나가지 않음 |
| 고정 IP | IPAM 항목 + 게스트 설정 | IPAM 정적 바인딩 | `ip=` 또는 자동 + cloud-init `static` |
| 위조 막기 | pve-firewall `ipfilter`(켜야) | SpoofGuard(세그먼트 프로필) | 주소 있는 NIC는 늘(nftables 포트 보안, OVN `port_security`) |
| 라우팅·SNAT | simple 영역 SNAT, EVPN 출구 | Tier-0/1 | overlay·physnet 영역의 OVN 라우터·SNAT·유동 IP — 커널 영역은 L2만 |

**아직 없는 것.** 커널 영역의 게이트웨이·SNAT(격리 VXLAN 망이 밖으로 나가려면 overlay 영역 + [라우터](#라우터와-경로)), 커널 네트워크의
DHCPv6·RA·DHCP 릴레이·DNS 서버, EVPN·QinQ 영역, 영역별 노드 부분 집합(모든 노드가 모든 영역), 외부 IPAM(NetBox·phpIPAM) 연동, 네트워크의
영역 바꾸기(커널 → OVN은 [옮기기 도구](#단순-네트워크를-sdn으로-옮기기)).

## VXLAN 네트워크

`vxlan` 영역의 네트워크다 — 노드 사이를 L2로 잇는 네트워크를 OVN 없이 orbivisord가 커널 VXLAN으로 만든다(Proxmox SDN의 VXLAN
영역과 같은 자리). 물리 스위치에 VLAN을 설정하지 않아도 여러 노드의 VM이 한 네트워크에 있다. 영역 안의 태그가 VNI다.
서브넷을 두면 [내장 DHCP](#내장-dhcp)·고정 주소·[포트 보안](#포트-보안)이 붙는다([영역·네트워크·서브넷](#영역네트워크서브넷)). 네트워크마다 모든 노드(위트니스와 macOS 노드 빼고)에 브리지
`oplv<VNI>`와 VXLAN 장치 `oplx<VNI>`(UDP 4789)를 만들고, 다른 노드의 underlay 주소를 FDB에 넣어 브로드캐스트를
복제한다(유니캐스트 헤드엔드 복제, 멀티캐스트·EVPN 없음). VM NIC의 tap은 그 브리지에 붙는다.

```bash
orbivisorctl network create ov --zone vxlan --tag 1000      # MTU 기본 1450(영역 MTU가 있으면 그것)
orbivisorctl network create jumbo --zone vxlan --mtu 8950    # VNI 자동(1001), underlay가 9000을 실을 때
orbivisorctl network create lab --zone vxlan --subnet 10.9.0.0/24   # 내장 DHCP로 주소
orbivisorctl network create old --vxlan 1003                 # 옛 꼴(영역 없이 VNI) — 같은 네트워크가 된다
orbivisorctl network list
# NAME   ZONE          TYPE    BRIDGE    VLAN/VNI  MTU   SUBNETS
# lan    bridge-vmbr0  bridge  vmbr0     10        -     -
# ov     vxlan         vxlan   oplv1000  1000      1450  -
# jumbo  vxlan         vxlan   oplv1001  1001      8950  -
# lab    vxlan         vxlan   oplv1002  1002      1450  10.9.0.0/24
# old    vxlan         vxlan   oplv1003  1003      1450  -
orbivisorctl node list                             # UNDERLAY 열: VXLAN 패킷을 주고받는 노드 주소
orbivisorctl vm create web --memory 1024 --disk root --nic ov --start
```

웹은 네트워크 작성기의 [영역] 카드에서 VXLAN 영역을 고르고(VNI는 다음 빈 값 자동), 목록에 영역·VLAN/VNI·MTU를, 노드 목록에
"언더레이 주소"를 보인다. API는 `POST /api/v1/networks`의 `{"name": "ov", "zone": "vxlan", "tag": 1000}`(옛 꼴
`{"spec": {"vxlan": {"vni": 1000}, "mtu": 1450}}`도 받음, `tag`·`mtu`는 선택), Node `status.underlay`다.

```toml
# /etc/orbivisor/orbivisord.toml (노드마다, 선택)
[network]
underlay = "10.1.0.11"    # VXLAN 패킷을 주고받을 이 노드의 주소. 없으면 address가 IP면 그것, 이름이면 푼 주소(loopback·link-local 빼고 IPv4 먼저)
```

- **규칙.** 뒷받침 칸으로 만들면 `bridge`(와 `vlan`)과 `vxlan`(과 `mtu`) 중 하나만 쓴다(400). VNI는 1~16777215이고 클러스터
  안에서 겹치면 **409** `vni_in_use`("VNI 1000 is used by network \"ov\"", 계획 107부터 같은 VNI를 동시에 만드는 두 요청도 Raft가
  하나만 받는다 — 그 전에는 두 네트워크의 VM이 같은 `oplv<VNI>`에 붙어 L2를 나눌 수 있었다). MTU는 1280~9000. `oplv<숫자>`·
  `oplx<숫자>` 모양의 이름은 `--bridge`로 쓸 수 없다(400, "… is reserved for Orbivisor VXLAN networks"). 네트워크는 서브넷 말고는
  바꿀 수 없고(지우고 다시 만든다), VM이 쓰는 네트워크는 지울 수 없다(409 `network_in_use`).
- **업그레이드 먼저.** VXLAN 네트워크를 만들기 전에 클러스터의 모든 노드를 이 기능이 있는 버전으로 올린다.
  예전 orbivisord는 새 모양의 네트워크를 읽지 못해 네트워크 목록부터 실패한다.
- **언제 생기나.** orbivisord는 시작할 때, Network·Node가 바뀔 때(1초 모아 한 번), 그리고 60초마다 장치를 맞춘다. 장치를
  만들거나 지우면 곧바로 브리지 목록을 알리므로 새 네트워크를 몇 초 안에 쓸 수 있다. 스케줄러는 브리지 네트워크와
  같이 `oplv<VNI>`가 있는 노드에만 VM을 둔다. underlay가 없는 노드(이름을 풀지 못하면 경고)에는 장치를 만들지
  않으므로 그 네트워크의 VM이 가지 않는다. 다시 시작할 때 이름을 풀지 못하면 기록된 underlay를 그대로 쓰고, 이 노드의
  underlay를 모르는 동안에는 장치를 고치지도 지우지도 않는다. 장치 만들기가 실패하면 경고를 남기고 다음 차례에 다시
  하며, 한 네트워크의 실패가 다른 네트워크를 막지 않는다. 지운 네트워크의 장치는 orbivisord가 지운다(브리지에 tap 따위
  포트가 남아 있으면 두 장치를 남기고 경고한다). orbivisord를 멈춰도 장치는 남는다(도는 VM이 계속 쓴다). `cluster leave`로
  클러스터에서 빠지면 이 노드의 장치를 지운다.
- **소유 표시.** orbivisord는 자기가 만든 두 장치의 alias를 `opl:<클러스터 태그>`(클러스터 CA 지문의 앞 12자)로 두고
  그런 장치만 고치거나 지운다. `oplv<숫자>`·`oplx<숫자>` 모양의 이름은 Orbivisor가 쓰는 예약 이름이다. 그 모양이라도
  alias가 다른 장치(관리자가 만든 것, 같은 호스트의 다른 클러스터 것)나 포트가 있거나 올라가 있는 alias 없는 장치는
  건드리지 않는다(그 네트워크만 오류로 남는다). alias 없이 내려가 있고 포트도 없는 장치는 orbivisord가 만들다 멈춘 것으로
  보고 다시 만든다. 노드의 브리지 목록에는 이 클러스터의 `oplv<VNI>`만 오르고, 다른 `oplv…`에는 VM tap을 붙이지
  않는다. `ip -d link show oplx1000`으로 id·local·dstport·alias를 볼 수 있다.
- **MTU.** 기본 1450은 underlay 1500에서 VXLAN 머리 50바이트를 뺀 값이다. underlay는 `MTU + 50`을 실어야 한다
  (점보 프레임이면 `--mtu 8950`). IPv6 underlay는 바깥 머리가 70바이트라 `MTU + 70`(기본 1450이면 1520)이다. 브리지·
  VXLAN 장치·tap이 그 MTU를 쓰고, virtio NIC는 `host_mtu`로 게스트에게도 알린다. e1000e NIC는 게스트 안에서 MTU를
  맞춘다. tap MTU는 관리자가 만든 브리지에서도 그 브리지의 MTU를 따른다(예: MTU 9000인 `vmbr0`이면 tap도 9000).
- **underlay.** 노드 사이에 **UDP 4789**를 연다. VXLAN은 암호화·인증이 없으므로 underlay는 믿을 수 있는 전용 망이어야
  한다(아무나 UDP 4789로 VM 네트워크에 패킷을 넣을 수 있다). 모든 노드의 underlay는 같은 주소 체계(IPv4끼리나 IPv6끼리)
  여야 한다. 다른 체계의 노드는 FDB에 넣지 않고 경고한다. underlay를 바꾸고 orbivisord를 다시 띄우면 장치를 다시 만들고
  다른 노드가 FDB를 고친다.
- **한계.** 라우팅·SNAT, DHCPv6·RA, 암호화는 없다(서브넷이 없으면 게스트 주소는 게스트나 VM이 둔 DHCP 서버가 정한다 —
  주소는 [서브넷](#주소-dhcp고정관리-안-함)으로, 밖으로 나가는 길은 overlay 영역과 [라우터](#라우터와-경로)로).
  노드 사이 브로드캐스트를 노드 수만큼 복제하므로 수십 노드까지가 알맞다. 브리지 `oplv<VNI>`를 다시 만들면(누가
  지웠을 때 등) 이미 도는 VM의 tap은 다시 붙지 않는다 — VM을 껐다 켠다. 한 호스트에서 두 클러스터가 같은 VNI를
  쓰면 서로 방해할 수 있다(장치 이름이 겹쳐 나중 쪽의 그 네트워크는 장치를 만들지 못한다) — 클러스터마다 VNI를 나눈다.

### EVPN 영역

VXLAN 네트워크를 클러스터 외부의 VTEP(leaf 스위치 등)까지 연장한다. 물리 서버와 VM이 같은 L2에 있게 된다. 노드는 leaf나 route reflector와
BGP EVPN 세션을 맺어 MAC 주소를 주고받고, 노드 사이는 VXLAN 영역처럼 직접 잇는다. 세션이 끊겨도 노드 사이 통신은 그대로다.

```sh
orbivisorctl zone create fabric --evpn-asn 65010 \
  --neighbor 10.0.0.3,asn=65000,password-file=/root/leaf1.pw --neighbor 10.0.0.4,asn=65000 \
  --vtep 10.0.0.3 --vtep 10.0.0.4 --tags 10000-10999
orbivisorctl network create app --zone fabric --tag 10010
orbivisorctl zone update fabric --vtep 10.0.0.3 --vtep 10.0.0.4 --vtep 10.0.0.5   # 전체를 교체한다
```

웹에서는 네트워크 › 영역의 "영역 생성"에서 EVPN을 고른다. 영역 상세에 노드와 이웃마다의 세션이 있다.

- **준비**: 모든 노드에 `frr`([라우터의 BGP](#라우터의-bgp)와 같다)와 IPv4 underlay 주소. 스위치에는 노드마다의 underlay 주소를 이웃으로 적고, 라우트
  타깃을 `<AS>:<VNI>`로 둔다(FRR과 대부분의 스위치에서 자동 값). AS 번호가 같으면 iBGP로 맺으며, 이때는 route reflector를 이웃으로 적는다.
  iBGP 이웃과 eBGP 이웃을 함께 적을 수 없다.
- **VNI**: `--tags`가 반드시 있어야 한다. 이 범위의 VNI만 물리망과 이어지고, 이미 있는 네트워크를 범위 밖에 두는 변경은 받지 않는다(409
  `zone_in_use`). 스위치의 L3VNI 번호는 클러스터의 다른 VXLAN 네트워크·포트 미러링의 VNI와 겹치지 않게 한다: 그 라우트 타깃이 함께 든
  경로는 받지 않는다.
- **VTEP**: 적은 VTEP의 경로와 VXLAN만 받는다. 클러스터 노드의 주소는 적을 수 없다.
- **암호화**: [노드 간 암호화](#노드-간-암호화)를 사용해도 노드와 VTEP 사이는 **평문이다**(스위치는 WireGuard를 지원하지 않는다). 노드 사이의
  통신은 계속 암호화된다. 다만 VTEP이 VM의 MAC 주소를 자기 것으로 알리면 그 VM으로 가는 통신은 VTEP으로 간다. 신뢰하는 스위치만
  VTEP으로 적는다.
- **한계**: L2만 잇는다(L3 EVPN 없음). underlay는 IPv4만이다. 이미 있는 VXLAN 네트워크를 EVPN 영역으로 옮길 수 없다. 이웃에는 BFD를 쓰지 않는다.
  물리망에 DHCP 서버가 있으면 서브넷을 두지 않거나 고정 주소를 쓴다.

노드가 어느 이웃과도 1분 넘게 연결되지 않으면 경보 `evpn_down`이 그 노드에 울린다. 영역을 만들고 바꾸려면 루트의 `cluster.admin`이 필요하다.

## 노드 간 암호화

다른 노드에 있는 VM끼리의 통신(VXLAN 네트워크와 SDN의 Geneve)을 WireGuard로 암호화한다. 기본은 꺼짐이다. 네트워크·VM 설정과 VM의
MTU는 바뀌지 않는다.

```sh
orbivisorctl network encryption enable --dry-run   # 켤 수 있는지, 경고
orbivisorctl network encryption enable
orbivisorctl network encryption show               # 단계, 노드마다의 상태, 막는 까닭
orbivisorctl network encryption disable            # 다시 평문으로(확인을 받는다)
```

켜기 전에 준비할 것:

- 모든 노드에 `wireguard-tools`(패키지가 권장 의존으로 함께 깐다).
- 노드 사이의 **UDP 51820**. 터널 주소의 방화벽 영역에서 연다. 풀려서 나온 터널 패킷은 장치 `oplwg0`로 들어오므로, `oplwg0`의 영역(정하지
  않으면 기본 영역)이 6081/udp·4789/udp를 막으면 켜기가 첫 단계에서 멈추고 열 명령을 보인다. Orbivisor는 방화벽 설정을 바꾸지 않는다.
- 물리망 MTU는 1580 이상을 권한다. 1500에서도 되지만 꽉 찬 패킷이 조각나 느려진다.
- FIPS 모드인 노드에서는 켤 수 없다(WireGuard의 암호는 FIPS 승인 알고리즘이 아니다).

**켜고 끄는 동안 통신이 끊기지 않는다.** 리더가 모든 노드를 한 단계씩 옮긴다.

| 단계 | 노드가 하는 일 |
|---|---|
| `keys` | 장치와 키를 만들고 서로 연결되는지 확인한다. 통신은 아직 평문이다 |
| `sending` | 암호화해 보낸다. 받는 것은 둘 다 받는다 |
| `enforced` | 평문 터널 패킷을 보내지도 받지도 않는다 |

한 노드라도 마치지 못하면 그 단계에 머문다. 꺼진 노드가 있으면 켜지도 끄지도 못하므로 노드를 다시 켜거나 클러스터에서 뺀다.
다 켜진 뒤에는 상대의 키를 모르거나 연결되지 않는 노드와의 VM 통신이 **막힌다**(평문으로 물러서지 않는다). 이런 상태가 3분 이어지면
경보 `wire_encryption_failed`가 울린다.

키는 노드마다 만들고 디스크에 남기지 않으며, 노드가 재부팅되면 새로 만든다. 재부팅한 노드는 OVS·OVN이 뜨기 전에 평문부터 막는다
(`orbivisor-wire-block.service`). 공개 키는 노드끼리 인증서로 확인한 연결로 직접 주고받는다.

지키는 것과 지키지 않는 것:

- 지킨다: 물리망에서 엿보기, 끼워 넣기, 노드 주소 사칭.
- 지키지 않는다: 노드의 root를 빼앗긴 경우, 브리지·공급자 네트워크처럼 물리망에 바로 붙은 NIC, 통신량과 시각.
- 마이그레이션·저장소 통신은 이 기능의 대상이 아니다.
- 클러스터 CA의 키가 잠기지 않은 클러스터에서는 노드 하나를 빼앗으면 다른 노드로 위장할 수 있다. 켤 때 경고한다(`cluster ca rotate`로 잠근다).

API는 `GET`·`POST /cluster/wire-encryption`이고 켜기·끄기는 루트의 `cluster.admin`이 필요하다.

## 포트 미러링

VM NIC가 주고받는 패킷을 침입 탐지 센서 VM이나 외부 수집기로 복사한다. 브리지·VXLAN·SDN 네트워크의 NIC에 모두 쓸 수 있고, 원본 통신은 바뀌지
않는다. 원본이나 센서가 다른 노드로 마이그레이션되면 복사도 따라간다.

```sh
orbivisorctl network mirror create ids --network web-net --to-vm sensor --to-nic 1
orbivisorctl network mirror create tap1 --vm db1 --nic 0 --collector 192.0.2.9 --session-id 10 --hours 4
orbivisorctl network mirror show ids                # 노드마다의 상태, 제외된 NIC
orbivisorctl network mirror update ids --limit 500
orbivisorctl network mirror delete ids
```

- **원본**: VM, 폴더, 네트워크, 보안 그룹, 라벨. 나중에 거기 든 VM도 자동으로 복사한다. 센서 자신의 NIC, 수집기 주소를 가진 NIC, 시스템이
  관리하는 VM은 뺀다.
- **센서 VM**: 다른 노드에 있어도 VLAN 태그까지 원래 프레임 그대로 받는다. 센서 NIC는 미러링 전용으로 두는 것이 좋다. 노드 간 암호화를 켰으면
  복사본도 암호화된다. 다른 노드의 센서로 보내려면 두 노드의 터널 주소가 IPv4여야 한다.
- **외부 수집기**: ERSPAN Type II·III, GRE. 수집기 주소와 노드의 터널 주소가 IPv4여야 한다. **암호화하지 않고** 클러스터 밖으로 나가므로 믿는 망에서만 쓴다.
- **한도**: 노드마다 기본 1,000 Mbit/s이고 넘은 복사본은 버린다. 원본은 제한하지 않는다.
- 클러스터에 32개, 한 미러링에 NIC 256개, NIC 하나에 미러링 4개까지다.

복사하지 못하는 상태(센서가 꺼졌거나 지워짐, 노드가 장치를 두지 못함)가 5분 이어지면 경보 `port_mirror_failed`가 울린다. 노드마다 보낸 양과
한도를 넘어 버린 패킷 수는 Prometheus의 `orbivisor_port_mirror_sent_bytes_total`·`orbivisor_port_mirror_dropped_packets_total`(레이블
`node`·`mirror`)로 본다.

API는 `/port-mirrors`이고 보기는 루트의 `cluster.read`, 추가·수정·삭제는 루트의 `cluster.admin`이 필요하다. 지금 복사되는 NIC는 그 VM을 볼 수
있는 사람이면 `GET /vms/{key}/port-mirrors`로 확인할 수 있다. 추가·수정·삭제는 감사 로그에 원본과 대상까지 남는다.

## VM 방화벽 (보안 그룹)

보안 그룹은 VM NIC에 거는 규칙 목록이다(Proxmox의 VM 방화벽, 클라우드의 security group과 같은 자리). 그룹을 건
NIC는 방화벽이 켜져 규칙에 맞는 것만 들어오고, 노드의 orbivisord가 nftables bridge family 규칙으로 tap에서 거른다.
그룹을 걸지 않은 NIC는 지금처럼 거르지 않는다(주소가 있는 커널 NIC는 그룹 없이도 [포트 보안](#포트-보안) 검사만 한다).

```bash
orbivisorctl security-group create web --description "web servers" \
  --rule "in accept tcp 80" --rule "in accept tcp 22 10.0.0.0/8" --rule "out drop tcp 25"
orbivisorctl security-group rule add web "in accept icmp"    # 맨 끝에 더한다
orbivisorctl security-group rule add web "in drop tcp 22 10.0.9.0/24" --at 1  # 1번 자리에 넣는다
orbivisorctl security-group rule rm web 3                    # 3번 규칙(1부터)을 뺀다
orbivisorctl security-group list
# NAME  RULES  DESCRIPTION
# web   4      web servers
orbivisorctl security-group get web                          # 규칙을 순서대로(JSON)
orbivisorctl vm create web1 --memory 1024 --disk root --nic lan,sg=web+ssh --start  # NIC에 그룹 둘(web, ssh)
orbivisorctl vm nic-sg web1 0 web                            # 0번 NIC의 그룹을 web 하나로(실행 중에도 된다)
orbivisorctl vm nic-sg web1 0                                # 0번 NIC의 그룹을 모두 뺀다(방화벽 끔)
orbivisorctl security-group delete web                       # 그룹을 쓰는 NIC가 없어야 한다
```

웹은 인프라 › 방화벽(보안 그룹)에서 그룹을 만들고 지우며, 그룹 화면의 규칙 표에서 방향·동작·프로토콜·포트·원격 CIDR을
고치고 순서를 바꿔 저장한다. VM 편집의 NIC마다 그룹을 고른다. API는 `/api/v1/security-groups`(목록·만들기·읽기·
지우기)와 `PATCH /api/v1/security-groups/{name}`(`{"description": …, "rules": […]}` 중 보낸 것만, `If-Match`로
revision), VM NIC의 `security_groups: ["web"]`, Node `status.firewall`이다.

- **규칙.** `in|out accept|drop [tcp|udp|icmp|icmpv6] [PORTS] [CIDR]`. `in`은 VM으로 들어오는 것, `out`은 VM에서
  나가는 것이다. 프로토콜을 빼면 모든 프로토콜이다. `PORTS`는 목적지 포트 `22`나 `8000-8080`(tcp·udp에서만),
  `CIDR`은 `in`이면 보낸 쪽, `out`이면 받는 쪽 주소다(`10.0.0.0/8`, `2001:db8::/32`, 접두사를 빼면 주소 하나,
  `0.0.0.0/0`은 IPv4 전체). IPv4 CIDR은 IPv4 패킷에만, IPv6 CIDR은 IPv6에만 맞는다. `icmp`는 IPv4 CIDR과만,
  `icmpv6`는 IPv6 CIDR과만 쓴다. 그룹당 규칙 200개, NIC당 그룹 8개(겹치면 안 된다)까지다. 잘못된 규칙은 400
  (`rule 3: …`처럼 번호를 붙인다), VM이 쓰는 그룹 지우기는 409 `security_group_in_use`다.
- **순서와 기본 정책.** NIC의 그룹 순서대로, 그룹 안에서는 적힌 순서대로 보고 **처음 맞는 규칙**을 따른다. 맞는
  규칙이 없으면 **들어오기는 막고 나가기는 보낸다**. 그래서 규칙 없는 그룹 하나만 걸면 "들어오기 모두 막기, 나가기
  모두 허용"이다. 같은 브리지의 방화벽 VM 둘 사이 패킷은 보낸 VM의 `out`과 받는 VM의 `in`을 모두 통과해야 한다
  (`out accept`는 끝이 아니라 받는 쪽 검사로 넘긴다). 노드 자신과 주고받는 것(브리지에 노드 주소가 있을 때)도 같다.
- **늘 허용되는 것.** 이미 맺은 연결의 응답(conntrack `established,related`, 그래서 나가는 연결의 응답은 `in`
  규칙이 없어도 들어온다), ARP, IPv6 이웃 찾기(neighbor solicit·advert, router advert), DHCP 응답(UDP 67→68,
  547→546). 잘못된 연결 상태(`invalid`)의 패킷과 **NIC의 MAC이 아닌 보낸 MAC**(위조)은 늘 막는다. 주소(IPAM `ips`)가 있는 NIC는
  **NIC 주소가 아닌 보낸 IP·ARP**(IP·ARP 위조)도 막는다([포트 보안](#포트-보안), 계획 107).
- **NIC에 걸기.** 브리지·VXLAN 네트워크 NIC와 SDN 네트워크 NIC(계획 66 — OVN ACL, [SDN NIC의 보안
  그룹](#sdn-nic의-보안-그룹))에 건다(`user` 네트워크는 400). 없는 그룹은 400이다(VM 복제도
  원본 스펙의 그룹이 모두 있어야 한다). 노드를 정해 둔 VM에 그룹을 걸면 그 노드에 방화벽이 있어야 한다(409
  `firewall_unsupported` — 단순 NIC만 본다. SDN NIC만 그룹이 있는 VM은 nftables가 없는 chassis에도 간다). 실행 중인 VM의 그룹을 바꾸거나(`vm nic-sg`, 웹 VM 편집, `PUT /api/v1/vms/{name}`) 그룹
  규칙을 바꾸면 VM을 다시 켜지 않아도 몇 초 안에 적용된다. 다만 실행 중인 VM은 그룹이 없어도 NIC를 더하거나 빼거나
  순서·MAC을 바꿀 수 없고, 그룹을 건 NIC가 있는(바꾸기 전이나 뒤) VM은 실행 중에 **그룹만** 바꿀 수 있다 — 먼저
  끈다(409 `vm_running`; 규칙은 NIC 순번과 MAC으로 tap을 찾으므로 도는 tap과 어긋나지 않게). 도는 NIC의 네트워크·모델
  바꾸기는 그룹이 없어도 409다(이 버전의 노드가 켠 VM — 마이그레이션 대상이 도는 NIC로 켠다). 모든 노드가 `hotplug`를
  알면 실행 중에도 NIC를 끝에 붙이고 실행 중 붙인 것을 끝에서부터 뗄 수 있다(그룹을 건 NIC는 붙이기 전에 규칙을 먼저
  넣는다) — [VM 무중단 유형 변경](vms.md#vm-무중단-유형-변경).
- **누가 바꾸나.** 그룹을 만들고 바꾸고 지우는 것은 admin만이다. VM NIC에 그룹을 걸거나 떼는 것은 VM 쓰기
  권한(operator 포함)이라 operator도 VM의 방화벽을 끌 수 있다(그룹을 모두 떼면 거르지 않는다).
- **실시간 적용.** 노드마다 orbivisord가 클러스터의 모든 방화벽 NIC를 테이블 `bridge opl_<클러스터 태그>`(CA 지문 앞 12자)
  하나로 만들어 `nft -f`로 한 번에 바꾼다(바꾸는 동안 규칙이 빈 순간이 없다). orbivisord 시작, VM·보안 그룹이 바뀔 때
  (0.5초 모아 한 번), 그리고 60초마다(누가 테이블을 지웠어도 되살린다) 넣는다. 그룹을 건 VM은 켜기(마이그레이션
  받기 포함) 직전에 규칙을 넣고, 넣지 못하면 켜지 않는다("failed to start: firewall: …", 방화벽 없이 도는 순간이
  없다). 이미 도는 VM에 다시 붙거나 멈춘 채 남은 VM을 이어서 실행할 때(orbivisord를 다시 시작한 뒤 등)도 먼저 넣는다. 방화벽 NIC가 하나도
  없으면 테이블을 지운다. orbivisord를 멈춰도 규칙은 남고(도는 VM을 계속 지킨다), `cluster leave`로 빠지면 지운다.
  `nft list table bridge opl_<태그>`로 볼 수 있다(NIC마다 체인 `o_<tap>`·`i_<tap>`). 없는 그룹을 건 NIC(그룹을
  저장소에서 바로 지운 때 등)는 들어오기와 나가기를 모두 막는다.
- **비는 때와 실패.** 누가 `nft flush ruleset`을 하거나 `nftables.service`를 다시 읽으면(`systemctl reload
  nftables`, 보통 `flush ruleset`으로 시작한다) 테이블이 사라져 **다음 60초 차례까지 그 노드의 방화벽 VM이 열린다.**
  nftables 설정을 다시 읽은 뒤에는 orbivisord를 다시 시작하면 곧바로 되살린다. 에이전트의 규칙 넣기 실패(VM 켜기 직전
  확인 말고)는 orbivisord 로그에 경고로만 남고 API·웹에는 보이지 않는다 — 그동안은 마지막으로 넣은 규칙이 남는다.
- **노드 요구.** Linux, `nftables`(`nft` 명령), bridge family conntrack이 되는 커널 5.3 이상, root로 도는 orbivisord.
  orbivisord는 시작할 때 이 클러스터의 테이블을 실제로 넣어 보아(`table bridge opl_<태그> {}` — 있는 규칙은 그대로 둔다)
  되면 `node get`의 `status.firewall: true`를 알리고, 안 되면(nftables 없음, root 아님) 경고와 함께 `false`다.
  이 시험은 시작 때 한 번만 하므로, 실패했다면 nftables를 고친 뒤 **orbivisord를 다시 시작해야** 방화벽이 켜진다.
  스케줄러는 그룹을 건 VM과 주소 있는 커널 NIC의 VM을 `true`인 노드에만 둔다. 위트니스와 macOS 노드는 방화벽이 없다.
- **업그레이드 먼저.** 보안 그룹을 VM NIC에 걸기 전에 클러스터의 모든 노드를 이 기능이 있는 버전으로 올린다.
  예전 orbivisord는 `security_groups`가 있는 NIC를 읽지 못한다.
- **br_netfilter와 호스트 iptables.** 이 규칙은 브리지 단계에서 걸러 br_netfilter가 켜져 있어도 그대로 적용된다.
  다만 br_netfilter가 켜져 있고 `net.bridge.bridge-nf-call-iptables`가 1이면 브리지를 지나는 VM 트래픽이 호스트의
  iptables(`FORWARD`)도 지난다. Docker처럼 `FORWARD` 기본 정책을 DROP으로 두는 프로그램이 있으면 보안 그룹이 허용한
  VM 트래픽도 막힐 수 있다 — 그 sysctl을 0으로 두거나 iptables에서 VM 브리지를 허용한다.
- **원격 그룹**(계획 89, 기능 `sg-remote-group`). 규칙의 원격을 CIDR 대신 다른 그룹으로: CLI `in accept tcp 5432 @app`, API
  `{"remote_group": "app"}`. 그 그룹을 건 **SDN NIC의 주소**(IPAM `ips`)가 구성원이다 — 노드 nftables에는 이름 있는 집합 `sg_<그룹 id 끝 12자>_v4/_v6`,
  OVN에는 `Address_Set` `opl_<태그>_sg_<…>_ip4/_ip6`로 그려지고 구성원이 바뀌면 집합만 바뀐다(규칙 글·ACL은 그대로). 단순 NIC는 주소를 모르고 보낸 IP를
  위조할 수 있어 구성원이 아니다(그룹 status `unresolved_members`로 센다). `remote`와 함께면 400 `remote_conflict`, 없는 그룹 400 `remote_group_not_found`,
  다른 그룹 규칙이 가리키는 그룹 지우기는 409 `security_group_in_use{by_rule}`. 선언형·Terraform `rule.remote_group`, 웹 규칙 편집기의 원격 고르기.
- **기록만 모드**(계획 89, 기능 `sg-audit`). `mode: audit` 그룹은 drop 규칙에 맞은 새 연결을 **기록하고 통과**시킨다(`would_deny`) — 새 그룹을 걸기 전에
  무엇이 막힐지 실제 흐름으로 본다. 기본 들어오기 막기는 NIC의 그룹이 **모두** 기록만일 때만 늦춘다(이미 집행 중인 그룹이 있는 NIC는 느슨해지지 않음).
  CLI `security-group create … --mode audit`, `security-group mode GROUP enforce|audit`, API `PATCH {mode}`. 그룹 목록의 "기록 전용" 칩.
  막힐 뻔한 것은 [흐름](flows.md#흐름-보기)·[규칙 맞은 수](flows.md#규칙-맞은-수)(`orbivisorctl security-group hits`)로 본다.
- **통신 확인**(계획 120). 그룹 화면 아래 "통신 확인" 카드는 "이 VM(NIC)에서 저 VM(또는 주소)으로 tcp 443 새 연결이 지나가나"를
  보낸 쪽 나가기와 받는 쪽 들어오기로 나눠 답하고 어느 그룹의 몇 번 규칙(또는 기본값) 때문인지 말한다("허용 — admin → web 22/tcp ·
  들어오기(web, 10.0.0.5): 그룹 ssh의 규칙 1번이 허용합니다."). 판정은 노드 nftables·OVN ACL이 쓰는 것과 같은 펼치기다. 처음 값은 받는 쪽 =
  이 그룹을 건 NIC, 보낸 쪽 = 다른 VM, 포트 = 이 그룹의 첫 들어오기 허용 규칙(없으면 443)이다. 규칙 표를 고치고 저장하지 않았으면 "저장하지
  않은 고침 얹기"(기본 켬)로 그 고침을 얹어 본다. 상대 주소를 몰라(단순 NIC에 서브넷이 없음) 주소·원격 그룹 규칙을 맞춰 보지 못하면 "알 수 없음",
  기록만 그룹이 막을 것이면 "기록 전용이라 통과하지만 집행하면 차단"이다. 라우팅·게스트 방화벽은 보지 않고, 이미 맺은 연결의 응답은 늘 지나간다.
  API는 `POST /api/v1/security-groups/-check` — 몸 `{from: {vm, nic} | {address}, to: …, protocol, port, change?}`(`change`는 `-simulate`와
  같은 꼴, 아무것도 바꾸지 않음, 끝 VM을 볼 수 있어야 함 — 아니면 404) → `{result: allow|deny|would_deny|unknown, from_ip, to_ip, out, in}`
  (쪽마다 `verdict`·`group`·`rule`(1부터)·`default`·`missing_group`·`groups`). 읽기만 하는 끝점이라 기능 상수가 없다 — 옛 노드가 받으면 404라
  웹은 확인하지 못했다고 보인다.
- **기록·맞은 수.** 관측(`FlowWatch`)한 NIC의 판정 줄마다 같은 맞춤의 NFLOG 기록 줄과 NIC 카운터 `fl_<tap>`이 붙는다(관측 아닌 NIC의 규칙 글은 그대로) —
  [흐름 관측과 보안 그룹 제안](flows.md).
- **한계.** 걸러내는 것은 L3·L4 주소·포트와 보낸 MAC이다. 보낸 IP 위조(MAC은 맞고 IP만 다른 것)와 ARP 위조는
  서브넷이 없는(주소를 모르는) NIC에서는 막지 않는다 — 막으려면 네트워크에 서브넷을 둔다([포트 보안](#포트-보안)). 규칙에서 허용을 빼도 이미 맺은 연결은 끊기지 않는다(conntrack 항목이 끝날 때까지 간다). 원격 그룹은 SDN NIC 구성원만
  센다. 속도 제한, 기본 정책 바꾸기, ICMP 형 칸, L7 규칙은 없다.

위 설명(nftables, 노드마다의 테이블, `status.firewall`)은 **단순 NIC**의 것이다. 같은 그룹을 SDN NIC에 걸면 뜻(순서, 처음
맞는 규칙, 기본 정책, 늘 허용되는 것)은 같고 OVN ACL이 집행한다 — 다른 점 셋은 [SDN NIC의 보안 그룹](#sdn-nic의-보안-그룹)에
있다. 그룹 목록의 "인터페이스" 칸은 그룹을 쓰는 NIC를 "단순 n · SDN n"으로 센다.

## vhost-net과 멀티큐

방화벽·라우터 같은 VNF VM이나 트래픽이 많은 VM의 NIC 성능을 올리는 두 가지다(계획 139-1). 둘 다 virtio NIC에만 걸리고, tap이 없는
`user` 네트워크와 e1000e는 지금 그대로다.

- **vhost-net은 칸 없이 저절로.** 가속이 KVM인 노드는 VM을 켤 때(또는 NIC를 붙일 때) tap이 있는 virtio NIC의 큐마다
  `/dev/vhost-net`을 열어 QEMU에 넘긴다 — 패킷을 QEMU가 아니라 커널이 나른다. TCG 노드(랩의 aarch64 노드 포함)는 쓰지 않는다.
  장치를 열지 못하면 VM은 vhost 없이 켜지고 노드 로그에 경고가 남는다. 노드 목록의 하이퍼바이저 칸에 "vhost-net"이 보이면
  그 노드가 켤 때 열어 본 것이다(`NodeStatus.vhost_net`). 노드마다 달라도 게스트에는 보이지 않아 마이그레이션에 상관없다.
- **멀티큐.** `queues`(2~16)를 주면 NIC 하나가 보내기·받기 큐를 그만큼 갖는다 — 큐마다 다른 vCPU가 패킷을 처리한다. 노드는
  tap을 `multi_queue`로 만들고(SDN NIC의 OVS tap도 같다) virtio 장치를 `mq=on`으로 단다. 게스트 Linux는 vCPU 수까지 저절로
  켠다(`ethtool -L eth0 combined N`으로 바꿈). 큐 수는 VM의 vCPU 수(`max_vcpus`가 있으면 그것)보다 많을 수 없고, 없거나 1이면
  큐 하나라 지금과 같다.

```sh
orbivisorctl vm nic add fw lan --queues 4      # 붙일 때(켜진 VM이면 핫플러그)
orbivisorctl vm nic set fw 0 --queues 8        # 있는 NIC — 꺼진 VM만
orbivisorctl vm get fw                         # stderr에 "nic 0 (lan): queues 8"
```

API는 VM 스펙의 `nics[i].queues`다. 큐가 범위 밖이거나 e1000e·`user` 네트워크이거나 vCPU보다 많으면 **400** `invalid_nic`,
켜진 VM의 큐 바꾸기는 **409** `vm_running`, 모든 노드가 이 버전이 아니면(노드가 알리는 기능 `nic-multiqueue`) **409**
`cluster_upgrading`이다. 웹은 NIC 편집의 "큐" 칸(virtio일 때만)이다.

**보안.** 새 권한은 없다 — 큐 수는 VM 스펙을 바꿀 수 있는 사용자만 바꾸고 16과 vCPU 수로 묶인다(VM 하나가 노드에 여는 fd의
상한). 장치는 orbivisord가 열어 그 VM의 QEMU에만 넘기며(`O_CLOEXEC`), SELinux 정책은 넘긴 vhost fd의 읽기·쓰기만 허용하고
QEMU가 `/dev/vhost-net`을 스스로 여는 것은 허용하지 않는다.

## 물리 네트워크: 포트·본딩·LLDP

Orbivisor는 호스트의 NIC·본딩·VLAN을 설정하지 않는다(그대로 Debian `ifupdown`·NetworkManager 몫). 노드는 있는 것을 **읽어서** 알리고,
API가 "물리 포트 → 본딩 → VLAN → 브리지 → 네트워크 → VM" 사슬로 엮어 홈 대시보드·지도·링크 경보가 함께 쓴다(계획 75,
[운영자 대시보드](web-ui.md#운영자-대시보드), [링크 경보](cluster.md#링크-경보)).
[영역](#영역네트워크서브넷)으로 보면 `bridge` 영역은 이 사슬의 노드 브리지(`vmbr0`)를 이름으로, `physnet` 영역은 노드 physnet이 가리키는
브리지를 쓰고, `vxlan`·`overlay` 영역은 underlay 주소를 가진 인터페이스에 실린다 — 그래서 포트·본딩 장애의 영향(`impact`)이 그 영역의
네트워크와 VM으로 이어진다. 영역의 `NODES`(준비된 노드 수)와 bridge 영역의 `vlan_aware`도 노드가 알린 이 브리지 목록에서 셈한다.

- **노드가 알리는 것.** 30초마다 `ip -j -d addr show`와 sysfs로 인터페이스(이름·종류·operstate·carrier·속도·MAC·주소·`master`), 본딩
  상태(모드·구성 포트마다 up/down/LACP 어긋남/속도 어긋남/사라짐), **MTU**, 관리자 UP(`ip link set … down`이면 거짓), VLAN·macvlan의
  **아래 장치**(`ip`의 `link`)와 **VLAN id**를 노드 상태(`status.interfaces`)에 쓴다. 역할이 업링크·underlay·service인 포트는 이름으로
  **기억한다**(`status.known_ports`: 종류·역할·스스로 가진 주소·든 본딩·위 브리지·사라짐·본 때 — 지난 기억에서 이어 가므로 다시 시작해도 남음).
  링크가 끊길 때 NetworkManager가 주소를 떼어도 그 포트를 그 역할 그대로 보고, netdev가 사라지면(PCIe 장애·드라이버 unbind·핫플러그 제거
  — 커널이 본딩·브리지에서도 뺀다) `missing`으로 남긴다: 본딩 구성 포트였으면 본딩이 저하, 본딩 밖 브리지 업링크였으면 그 브리지가 그만큼
  업링크를 잃는다. 다시 나타나 감시 밖 역할이 되거나 본딩에 새 이름의 구성 포트가 들어오면 잊는다. **NIC를 교체·뺐으면 잊기**:
  `orbivisorctl node forget-ports <노드> <포트>…`([링크 경보](cluster.md#링크-경보)). 본딩 상태(사라진 구성 포트 포함)가 바뀌면 감사 항목과
  기록 Task `bond-degraded`도 남는다([HA 상태 검사](ha.md#ha-상태-검사)).
- **LLDP(스위치 쪽 이웃).** 노드에 **lldpd**가 있으면 같은 30초 회차에 `lldpcli -f json show neighbors`(3초 상한)를 따로 띄워(검사
  회차를 막지 않음) 끝난 뒤의 회차가 포트마다 건너편 스위치 이름·섀시 id·스위치 포트·포트 설명·관리 주소를 붙인다. 없으면 칸이 비고 화면이 "lldpd를 설치하면 스위치 포트가 표시됩니다."를 보인다.
  Orbivisor가 직접 LLDP를 받지는 않는다.

  ```bash
  apt install lldpd                  # Debian·Ubuntu (RHEL 계열은 EPEL의 lldpd: dnf install lldpd)
  systemctl enable --now lldpd
  lldpcli show neighbors             # 스위치가 보이는지 먼저 확인
  ```

  `lldpcli`가 없으면 노드가 5분마다 다시 찾으므로 orbivisord를 다시 시작하지 않아도 된다(5분 안에 칸이 찬다).

  **스위치 쪽에서도 LLDP를 켠다**(제조사마다 `lldp run`·`feature lldp`·`lldp enable` 등 — 많은 스위치가 기본으로 켜져 있지만 포트마다
  송신을 끈 곳이 있다). 이웃이 30초 회차 안에 보이지 않으면 lldpd의 첫 교환(기본 30초 간격)을 기다린다. lldpd가 멈추면 다음 회차에 이웃이 빈다.
- **역할.** 포트마다 `uplink`(브리지·본딩 아래와 본딩), `underlay`(VXLAN·SDN 터널 주소를 가진 것과 그 아래 — 주소가 떨어졌으면
  그 주소를 기억한 포트. 아무 인터페이스도 그 주소를 갖지 않으면 링크가 살아 있어도 underlay 레일은 `down`), `service`(그 밖에 전역 주소를 가진 물리 포트와 그 아래 — 스토리지·복제·관리·클러스터 링크망; 노드의 클러스터
  링크 주소·API 주소면 `uses`에 `cluster`·`management`), `unused`(묶이지 않고 주소도 없는 이더넷), `other`(업링크가 아닌 브리지, 묶이지 않은
  가상 장치)다. 주소를 잃은 기억 포트와 그 아래는 기억한 역할 그대로다. 링크 경보의 기본(`role: uplink`)과 지도의 포트 줄·영향은
  `uplink`·`underlay`·`service`를 본다.
- **`GET /api/v1/topology/physical`**(루트 `cluster.read`, 온라인 노드가 모두 기능 `operator-dashboard`를 알아야 함 — 아니면 **409**
  `cluster_upgrading`, 꺼진 옛 노드는 막지 않음):
  `{"nodes":[{"node","online","legacy","ports":[{name,kind,state,carrier,speed_mbps,mtu,mac,master,parent,vlan_id,lldp,bond,role,uses,addresses,health}],"bridges":[{name,
  uplinks,vlan_filtering,networks,vm_nics,health}],"underlay","physnets","impact":[{port,severity,bond,missing,bridges,underlay,uses,networks,vms,vm_ids}],
  "unreachable":[{network,vms,vm_ids}]}],"networks":[{id,name,kind,carrier,vlan,nodes:[{node,state}]}]}`(노드는 이름 순, veth는 포트에서 뺌).
  `health`는 그 포트에서 아래로 본 상태(본딩은 본딩 상태, VLAN은 아래 장치, 브리지는 업링크들 — 관리자가 내린 브리지는 `down`, 주소를 잃은
  기억 포트는 `down`)다. 사라진 기억 포트는 목록 끝에 `state: "missing"`·`health: "down"`으로 오고, 본딩의 `members`에도 `missing`으로 든다.
  `addresses`는 포트가 가진 전역 주소(주소를 잃었거나 사라진 포트는 마지막으로 가졌던 것)다. `impact`는
  포트·본딩 장애마다 하나다 — 포트 carrier 없음·주소 잃음·사라짐(`missing: true`)·본딩 끊김·네트워크가 실리는데 관리자가 내린 브리지면 그 위 브리지·네트워크·이 노드의 VM이 `down`, 본딩 저하·
  구성 포트 하나만 끊김이면 `degraded`(이중화 잃음), `vm_ids`는 50개까지. 오프라인 노드의 `impact`는 마지막으로 본 값이다(화면은 그렇게 적고
  배지에 세지 않는다). `unreachable`은 이 노드에서 도는 VM이 NIC를 붙였는데 이 노드에 실을 수단이 없는 네트워크다. `networks`는
  네트워크마다 노드별 레일 상태다: 사슬이 끝까지 up이면 `up`, 본딩 저하면 `degraded`, 끊기면 `down`, 그 노드에 그 네트워크를 실을 수단이
  없으면 `absent`, 노드가 오프라인이거나 underlay 주소의 인터페이스를 찾지 못했고 전에 본 것도 없으면 `unknown`. 사슬은 bridge·VLAN 네트워크 → 노드 브리지, SDN 공급자 → 노드 physnet 브리지, VXLAN·SDN 오버레이 → underlay 주소를 가진
  인터페이스, 그다음 브리지 업링크(`master`) → VLAN이면 아래 장치 → 본딩이면 구성 포트다. 상태 머신 리비전이 같으면 이전 결과를 준다.
- **옛 판 노드**(`legacy: true` — 업그레이드하지 않은 채 꺼진 노드, 온라인 옛 노드가 있으면 끝점이 409다)는 MTU·LLDP가 없고 VLAN 아래
  장치를 이름(`eno1.100` → `eno1`)으로 짐작한다.
- **한계.** 포트·본딩 설정 바꾸기, SNMP, 노드 사이 실제 경로 추적, 인터페이스별 트래픽 기록은 없다(트래픽은 마지막 표본뿐 —
  [지표](cluster.md#측정)).

## SDN (OVN)

SDN 네트워크는 [OVN](https://www.ovn.org/)의 논리 스위치다(계획 65). 서브넷을 두면 **Orbivisor가 VM NIC의 IP 주소를 정하고
(IPAM) OVN 내장 DHCP가 그 주소를 준다.** OVN은 orbivisord가 배포판 저장소(apt·dnf)에서 설치하고 세우며, Orbivisor는 OpenStack Neutron
ML2/OVN이 하는 자리(OVN에 원하는 상태를 쓰는 관리 시스템)를 맡는다. 지금의 브리지·VLAN·VXLAN 네트워크와 보안 그룹은
"단순 네트워크"로 그대로 있고, 한 VM에 단순 NIC와 SDN NIC를 섞을 수 있다. [영역](#영역네트워크서브넷)으로는 SDN 네트워크가 `overlay` 영역,
공급자 네트워크가 `physnet` 영역이고, 단순 네트워크는 `bridge`·`vxlan` 영역(계획 107부터 서브넷·내장 DHCP도)이다.

**계획 92부터 SDN은 기본으로 켜진다.** `orbivisorctl cluster init`으로 만든 새 클러스터는 첫 노드에 SDN을 켜 두고(`--no-sdn`으로 끔),
리더의 **자동 관리자**가 OVN을 세우고, 들어오는 노드마다 chassis를 깔고, 중앙을 목표 수(기본 3)까지 홀수로 늘린다 — 손 명령이 없다
([자동 관리](#자동-관리-계획-92)). SDN을 켜지 않은 클러스터(`--no-sdn`, 켤 수 없는 첫 노드, 이 판으로 올린 옛 클러스터)는 지금처럼
아무것도 설치하지 않고 OVN에 붙지도 않는다 — 켜는 것은 관리자가 미리 보기를 본 뒤 `sdn enable`·웹 "SDN 활성화"로 한다.

계획 66부터 SDN 네트워크는 밖과 이어진다: 노드의 물리 망에 붙는 **외부(공급자) 네트워크**, SDN 네트워크를 잇는 **분산
라우터**와 정적 경로, 라우터의 바깥 포트를 노드 사이에서 넘기는 **게이트웨이 HA**, **SNAT**와 **유동 IP**(플로팅 IP),
**IPv6 SLAAC·DHCPv6·RA**, 그리고 SDN NIC의 **보안 그룹**(OVN ACL). 자세한 비교는 [Neutron·Proxmox SDN·NSX와
견주기](#neutronproxmox-sdnnsx와-견주기).

계획 67은 **서비스와 운영**이다: OVN 내장 **로드 밸런싱**(VIP·건강 검사·바깥 VIP), NIC마다 **QoS**(속도 제한·DSCP — 단순 NIC도 tc로
속도 제한), 네트워크·라우터·VM·LB를 한 그림으로 보는 **토폴로지**(계획 78부터 세로 층 그림), 단순 네트워크의 VM NIC를 SDN으로 옮기는 **옮기기 도구**
(미리 보기·라이브·되돌리기), 지운 노드를 끊는 **OVN 접근 잠금**(SB RBAC·주소 허용 목록), **SDN 경보** 여덟, 네트워크 폴더 할당량
`networks`·`load_balancers`. 기능 하나 **`sdn-services`**가 이것을 가린다. 견주기는 [부하 분산·QoS·옮기기: Octavia·Proxmox·NSX와
견주기](#부하-분산qos옮기기-octaviaproxmoxnsx와-견주기).

| | Proxmox VE SDN | OpenStack Neutron ML2/OVN | Orbivisor 계획 65~67 |
|---|---|---|---|
| 데이터 평면 | Linux 브리지 + VLAN·QinQ·VXLAN·EVPN(FRR) | OVS + OVN(Geneve) | OVS + OVN(Geneve) |
| 제어 | `/etc/pve/sdn` 설정을 노드마다 ifupdown2로 적용 | API가 NB에 쓰고 주기적으로 고침 | Raft의 원하는 상태를 리더 `OvnSync`가 NB에 맞춤 |
| OVN 설치 | 해당 없음 | 배포 도구(kolla·charm 따위)가 따로 | orbivisord가 Task로(중앙 1·3·5, 노드마다 chassis) |
| 서브넷·IPAM | VNet › 서브넷, pve·NetBox·phpIPAM | 서브넷, Neutron DB | 네트워크 안 서브넷, Raft(NIC 스펙의 `ips`) — 계획 107부터 브리지·VXLAN 네트워크도 |
| DHCP | dnsmasq(simple 영역) | OVN 내장 | OVN 내장 DHCPv4·DHCPv6, RA — 브리지·VXLAN은 노드 tap 위 내장 DHCPv4(계획 107) |
| 라우터·NAT·플로팅 IP | EVPN 출구·SNAT | 분산 라우터, 게이트웨이 HA | 분산 라우터, 게이트웨이 HA, SNAT, 유동 IP(계획 66) |
| 부하 분산 | 없음 | Octavia(Amphora VM 또는 OVN 공급자) | OVN 내장 `Load_Balancer`, 건강 검사, 바깥 VIP(계획 67) |
| QoS | NIC `rate`(tc) | QoS 정책(OVN `QoS` 행) | NIC `qos` — SDN은 OVN `QoS` 행, 단순 NIC는 tc(계획 67) |
| 테넌트 | 없음(권한 경로) | 프로젝트 | [네트워크 폴더](folders.md) |

### 개념

- **중앙(central).** OVN의 northbound DB(NB, 원하는 논리 망), southbound DB(SB, chassis와 바인딩), `ovn-northd`(NB를 SB의
  흐름으로 바꿈)가 도는 노드다. NB·SB는 ovsdb의 Raft 클러스터이고, northd는 SB 잠금으로 한 번에 하나만 일한다. 중앙은
  관리자가 고른 **고정 집합**(1·3·5개)이고 Orbivisor의 투표 멤버를 저절로 따라가지 않는다(Ceph mon과 같은 방식).
- **chassis.** VM을 돌리는 노드의 `ovn-controller`와 Open vSwitch다. SB에서 흐름을 받아 `br-int`에 깔고, 다른 chassis와
  Geneve(UDP 6081)로 잇는다. chassis 이름은 **노드 UUID**(노드 인증서 CN과 같음), Geneve 주소는 노드의 underlay 주소
  (VXLAN과 같은 값, `node list`의 UNDERLAY)다. 위트니스와 macOS 노드는 chassis가 될 수 없다.
- **논리 스위치.** SDN 네트워크 하나가 NB의 `Logical_Switch` `opl-<네트워크 id>` 하나다. 네트워크끼리는 L2가 섞이지 않고,
  [라우터](#라우터와-경로)에 함께 붙이기 전에는 L3로도 닿지 않는다(고립 망). 그래서 폴더(테넌트)가 다른 네트워크는 같은
  CIDR을 써도 된다(같은 라우터에는 못 붙는다).
- **서브넷.** 네트워크마다 IPv4 하나·IPv6 하나까지. CIDR(IPv4 `/8`~`/29`, IPv6 `/48`~`/124`), 게이트웨이(없으면 첫 호스트
  주소 — 늘 예약해 두고 라우터에 붙이면 라우터 포트의 주소가 된다), DHCP(IPv4 기본 켬 — 공급자 네트워크는 기본 끔),
  IPv6 모드(`ipv6-mode`, [IPv6](#ipv6-slaacdhcpv6ra)), DNS 서버 4개까지, 할당 범위(pool) 16개까지, 유동 IP 범위
  (`floating`, 공급자 네트워크의 IPv4만), 설명.
- **IPAM.** 주소의 출처는 Raft의 VM 스펙(`nics[].ips`)이다. API가 MAC처럼 새 NIC에 서브넷의 가장 낮은 빈 주소를 주고,
  직접 고른 주소(`ip=`)면 그것을 검사한다. 한 네트워크 안에서 같은 주소를 두 NIC가 갖지 못하게 Raft 상태 머신이 막는다
  (MAC과 같은 겹침 검사 — 두 API 노드가 동시에 골라도 하나만 되고 다른 쪽은 다음 빈 주소로 다시 고른다).
- **DHCP.** OVN 내장이라 DHCP 서버 VM·에이전트가 없고 노드마다 ovn-controller가 답한다. 논리 포트의 주소만 답한다(Orbivisor가
  정한 주소만 나감). 임대 86400초, MTU, DNS를 준다. **기본 경로(`router`)는 라우터에 붙은 네트워크와 공급자 네트워크에서만
  준다** — 라우터가 없는 네트워크는 밖으로 나갈 길이 없고, 단순 NIC와 함께 쓰는 VM의 기본 경로를 빼앗지 않게.
- **포트 보안.** NIC마다 논리 포트 `opl-<VM id>-<MAC 12자리>`가 생기고 `port_security`가 늘 켜져 있다. NIC는 자기 MAC과
  받은 주소로만 보낼 수 있다(MAC·IP 위조와 ARP 위조를 OVN이 막는다). 꺼진 VM의 포트도 NB에 남아 주소를 잡아 둔다.
  서브넷이 있는 네트워크에서 주소가 하나도 없는 NIC(빈 주소가 없어 템플릿 되돌리기가 주소 없이 둠, 복원 실패)의
  포트는 **꺼 둔다**(`enabled=false` — 아무것도 오가지 않음). MAC만인 포트 보안은 어느 IP든 보내게 두기 때문이다. 주소를
  받으면(VM 편집 — 켜진 VM도 된다, `network ips --fill`) 다음 동기화에 켜진다. 웹의 VM 상세·IP 표는 이 NIC를 "꺼짐: 주소
  없음"으로 보인다. 서브넷이 없는 SDN 네트워크는 L2만이라 MAC만으로 켠다.
- **허용 주소.** 라우터·방화벽 VM의 NIC는 [허용 주소](#허용-주소-라우터방화벽-vm)의 대역을 `port_security` 끝에 `IP/plen`으로
  붙인다(`addresses`는 그대로 — DHCP·ARP 응답은 NIC 주소만). OVN은 들어오는 쪽 목적지도 같은 목록으로 보므로, 라우터 정책이나 정적
  경로로 이 VM에 보낸 남의 목적지 패킷도 들어간다. 그 네트워크의 `network.config`가 있어야 준다.

### 설정하기

길은 둘이다. **자동 관리**(새 클러스터의 기본, 옛 클러스터는 `sdn enable`)는 Orbivisor가 첫 중앙·chassis·중앙 늘리기·꺼진 중앙 바꾸기를
한다 — [자동 관리](#자동-관리-계획-92). **손으로 세우기**(`sdn init`·`sdn central add`·`sdn chassis install`, 아래 명령)는 계획 65~67 그대로이고
나중에 들어오는 노드에 저절로 깔지 않는다. 노드 준비·포트·RHEL 계열·TLS·다시 하기는 두 길이 같다(자동 관리자도 같은 Task를 만든다).

**노드 준비.** 중앙·chassis는 Linux(Ubuntu 24.04·Debian 13, 또는 RHEL 계열 Rocky·Alma·RHEL·CentOS Stream 10 — OVN
24.03 이상)이고 꾸러미 저장소에 닿아야 한다. OVN 꾸러미(`ovn-central`·`ovn-host`·`openvswitch-switch`, chassis는 뒤의 둘)는
**설정 Task가 깐다** — 미리 깔 필요가 없고, 빠진 것만 `apt-get install`한다. 배포판은 `/etc/os-release`의 `ID`·`ID_LIKE`로
안다(그 밖의 배포판은 400 "SDN (OVN) setup supports Debian/Ubuntu and RHEL-family …"). 노드에 underlay 주소가 있어야 한다(없으면 400 "node has no underlay address", `[network] underlay`는
[VXLAN 네트워크](#vxlan-네트워크)). 다음 포트를 관리망 안에서 연다:

| 포트 | 어디 사이 | 쓰임 |
|---|---|---|
| UDP 6081 | 모든 chassis 사이(underlay) | Geneve |
| TCP 6641·6642 | 모든 노드 → 중앙 | NB·SB(클러스터 CA mTLS) |
| TCP 6643·6644 | 중앙끼리 | NB·SB의 Raft |
| TCP 6645 | 중앙끼리 | SB 특권 포트 — northd만([OVN 접근 잠금](#ovn-접근-잠금)을 켰을 때) |

잠금을 켜면(새 클러스터는 기본으로 켜짐) 6641·6642는 클러스터 멤버 노드의 주소에서만, 6643~6645는 중앙 주소에서만, Geneve는
멤버 노드에서만 받는다.

**RHEL 계열(Rocky·Alma 10).** OVN·OVS는 CentOS NFV SIG 저장소(`centos-nfv-openvswitch`)에 있고 판 번호가 꾸러미 이름에
든다(`ovn26.03-central`·`ovn26.03-host`·`openvswitch3.5`). Task는 위 Debian 이름을 그 이름으로 바꿔 `dnf -y install`한다:

- 저장소에 `ovn*` 꾸러미가 없으면 먼저 `dnf -y install centos-release-nfv-openvswitch`(Rocky·Alma는 기본으로 켜진 extras
  저장소에 있다)로 저장소를 켠다. RHEL 본판처럼 그 꾸러미가 없는 곳은 NFV SIG 저장소를 직접 켜 두어야 한다(400, 까닭과 함께).
- **OVN 판 고르기:** 노드에 이미 깔린 `ovnY.MM*`가 있으면 그 판. 없으면 SDN이 이미 도는 판(`sdn status`의 OVN — 노드마다 같은
  판이어야 한다, 저장소에 없으면 실패), 첫 중앙이면 저장소에서 24.03 이상의 **가장 새 LTS**(짝수 해의 `YY.03` — 24.03·26.03),
  LTS가 없으면 가장 새 판이다. 2026년 11월 Rocky 10에서는 `ovn26.03`이다.
- **OVS 판:** OVN 꾸러미는 OVS를 요구하지 않으므로 따로 고른다 — 깔린 `openvswitchX.Y`가 있으면 그것, 없으면 3.3 이상의 가장
  새 판(지금 `openvswitch3.5`). OVS 꾸러미가 SELinux 정책 `openvswitch-selinux-extra-policy`를 함께 끌어온다.
- Debian과 달리 꾸러미가 OVS를 켜지 않으므로 설치 뒤 `systemctl enable --now openvswitch.service`를 한다. 배포판 중앙 단위는
  `ovn-northd.service` 하나(NB·SB DB도 이것이 띄운다)이고 끄고 가리는 대상이다. chassis는 `ovn-controller.service`를 켠다
  (Debian의 `ovn-host.service` 묶음이 없다). 배포판 ovn-controller는 OVS 사용자(`/etc/sysconfig/openvswitch`의
  `OVS_USER_ID`, 보통 `openvswitch:openvswitch`)로 돌므로 OVN TLS `/etc/orbivisor/ovn/`은 `openvswitch` 그룹에 디렉터리
  0750·파일 0640이다(Debian은 root 0700·0600). 노드 SDN 에이전트가 이 권한도 맞춘다. OVS가 다른 그룹으로 돌면(DPDK 꾸러미의
  `openvswitch:hugetlbfs`처럼 다른 서비스와 함께 쓰는 그룹) 키를 열지 않고 오류로 알린다 — `OVS_USER_ID="openvswitch:openvswitch"`로
  바꾸고 openvswitch를 다시 켠다.
- **OVN 인증서는 노드끼리 서로 고정한다(계획 173).** `/etc/orbivisor/ovn/`의 `node.crt`·`node.key`는 이 노드가 **스스로 서명한** OVN
  인증서(CN은 노드 id — SB 잠금의 chassis 이름, OU `orbivisor-ovn`)이고, `ca.crt`는 믿는 노드들의 인증서를 모은 묶음이다. 인증서를 내는
  CA가 없으므로 빼앗을 키도 없다. 노드는 자기 인증서를 노드 신원 키로 보증해 `status.ovn_pins`에 올리고, 다른 노드는 자기 디스크의 클러스터
  CA로 그 보증을 확인한 것만 믿는다. Orbivisor 자신이 중앙에 붙을 때는 그 중앙이 올린 인증서와 바이트까지 같은지 본다. 노드 간 통신·QEMU
  마이그레이션·NBD는 클러스터 CA만 믿으므로, OVS 사용자가 읽는 OVN 키로는 그쪽에 붙지 못한다.
  - 인증서는 824일짜리이고 만료 30일 전이나 노드 인증서의 이름이 바뀌면 저절로 새로 만든다. 다른 노드가 새것을 믿는다고 알린 뒤에 바꾼다.
  - 단계는 `orbivisorctl node get NAME -o json`의 `status.sdn.ovn_tls`에 보인다(`cert`는 내미는 것, `trusts`는 믿는 것들의 지문). 확인하지
    못해 뺀 노드가 있으면 `status.sdn.error`가 이름과 까닭을 적는다.
  - **OVN 키가 샌 것 같으면** 그 노드에서 `{data_dir}/pki/ovn.pem`을 지운다. 1분쯤 안에 새로 만들고 다른 노드는 옛것을 믿지 않는다.
    그동안 그 노드의 OVN 제어 연결이 잠깐 끊길 수 있다(이미 만든 연결 규칙은 그대로다). 노드를 빼면 그 인증서도 곧바로 믿지 않는다.
  - **막지 못하는 것:** 빼앗긴 노드는 **자기** 인증서로 여전히 붙는다. NB(6641)와 northd 포트(6645)는 역할로 나뉘지 않아 믿는 인증서면
    쓸 수 있다(중앙의 주소 허용 목록이 줄일 뿐이다). 신원 키까지 빼앗긴 노드는 클러스터에서 뺀다. 묶음은 TLS 규격 때문에 OVN 노드 600대쯤이
    한계다.
- **앞 판에서 올리기.** 0.1.17까지는 클러스터에 저장한 OVN 전용 CA(그 전에는 클러스터 CA)가 OVN 인증서를 냈다. 모든 노드를 올리고 업그레이드가
  끝나면 SDN 에이전트가 끊김 없이 옮긴다: ① 옛 CA와 다른 노드들의 인증서를 함께 믿고, ② OVN이 깔린 다른 노드가 모두 자기 것을 믿는다고 알리면
  자기 인증서를 내밀고, ③ 모두 그렇게 했다고 알리면 옛 CA를 믿지 않는다. 그다음 리더가 저장된 OVN CA를 지운다(`cluster status`에서
  `ovn_ca_fingerprint`가 사라진다). 꺼진 노드가 있으면 그 자리에서 기다린다. **옮긴 뒤에는 0.1.17 이하로 되돌리지 못한다.** 그 판에서 만든 상태
  백업에는 OVN CA 키가 남아 있다. 옮긴 뒤에는 아무도 그 CA를 믿지 않지만, 그 백업으로 되살리면 노드들이 다시 옮길 때까지 믿는다.
- **옛 노드 키 사본.** 계획 79 전 판은 여기에 **노드 신원 키 사본**을 두었다. 에이전트는 SDN을 뗀 노드에서도, OVS 그룹을 거절하는
  노드에서도(거절보다 먼저) 그 사본을 지운다. **RHEL 계열에서 계획 79 전 판으로 SDN을 썼다면** 그 키가 OVS 사용자(와 그 그룹 —
  DPDK 꾸러미면 `hugetlbfs`)에게 열려 있었다. 노드 키를 새로 만드는 절차는 없으므로 그런 노드는 클러스터에서 빼고(`cluster
  remove-node`) 데이터 디렉터리를 비운 뒤 다시 합류하는 것을 권한다.
- **SELinux(enforcing).** 정책은 systemd가 `ovsdb-server`(`openvswitch_exec_t`)를 바로 띄우면 `openvswitch_t`로 옮기는데, 이
  영역은 6641~6645(`unreserved_port_t`)에 듣지 못하고 Orbivisor가 만든 DB(`/var/lib/orbivisor/ovn`, `var_lib_t`)를 쓰지
  못한다. 그래서 RHEL 계열의 `orbivisor-ovn-nb`·`-sb` 단위는 `ExecStart=/usr/bin/env /usr/sbin/ovsdb-server …`로 띄워 배포판
  `ovn-ctl`이 띄우는 중앙 DB와 같은 `unconfined_service_t`로 돈다(northd·ovn-controller도 그렇다). 파일 컨텍스트를 따로 바꾸지
  않는다. 로컬 OVS(`ovsdb-server`·`ovs-vswitchd`)는 배포판 단위대로 `openvswitch_t`다. 막힌 것이 의심되면
  `ausearch -m avc -ts recent`.
- **firewalld.** Rocky·Alma는 firewalld가 기본으로 켜져 있다. **SDN을 켜기 전에** 위 표의 포트를 모든 노드의 underlay 영역에 연다(예:
  `firewall-cmd --permanent --add-port=6641-6645/tcp --add-port=6081/udp && firewall-cmd --reload` — 영역이 `public`이 아니면 `--zone=…`).
  Orbivisor는 firewalld를 바꾸지 않는다. 계획 92부터 SDN Task의 확인 단계가 firewalld가 돌고 underlay 인터페이스의 영역이 포트를 받지 않으면
  경고 줄을 남긴다(Task 경고·`sdn` CLI의 `warning:` 줄 — `firewalld zone "public" (interface eth0) does not allow OVN port(s) 6081/udp; open them
  with …`처럼 막힌 포트와 열 명령, 중앙이면 6641~6645/tcp도). 영역이
  `trusted`·target ACCEPT면 열린 것으로 보고, `--query-port`만 보므로 서비스(`--add-service`)로 연 포트에는 경고가 하나 더 날 수 있다.
  막힌 채로 두면 chassis가 `configuring`에 머물러 `sdn_chassis_down`이 울린다.

**손으로 세우기 — 중앙은 셋을 고른다.** 하나면 그 노드가 죽을 때 OVN 제어 평면이 멈추고(도는 VM의 흐름은 남는다), 셋이면 하나를, 다섯이면
둘을 견딘다. 짝수는 하나 적은 홀수보다 더 견디지 못하므로 경고가 나온다. 장애 영역이 다른 투표 멤버 셋이 좋다.

```bash
orbivisorctl cluster init --name prod --no-sdn   # 손으로 세울 클러스터(자동 관리 없이). 이미 있는 클러스터면 그대로
orbivisorctl sdn init n1                  # n1에 꾸러미 설치, NB·SB Raft 클러스터와 northd, n1을 chassis로
# sdn: installing-packages on n1  … (단계마다 stderr에 한 줄)
# sdn: OVN is ready (central and chassis on n1)
orbivisorctl sdn central add n2           # 중앙은 한 번에 하나씩 바뀐다(둘이면 짝수 경고)
orbivisorctl sdn central add n3
orbivisorctl sdn chassis install --all    # 나머지 Linux 노드(이미 준비된 chassis·위트니스·macOS 빼고, 오프라인은 건너뛰고 알림)
orbivisorctl sdn chassis install n4 n5    # 노드를 골라서
orbivisorctl sdn status
# phase: ready
# OVN: 24.03.8
# sync: term 7 index 4182 at … (nb_cfg 12, chassis caught up)
#
# CENTRAL  ADDRESS   NB      SB        NORTHD
# n1       10.1.0.11 leader  follower  active
# n2       10.1.0.12 follower leader   standby
# n3       10.1.0.13 follower follower standby
#
# NODE  CHASSIS  ENCAP-IP   OVN      ERROR
# n1    ready    10.1.0.11  24.03.8  -
# …
orbivisorctl sdn central remove n3        # 마지막 중앙은 뺄 수 없다(409 sdn_last_central). 꺼진 노드는 다른 중앙이 내쫓는다
```

웹은 **인프라 › 네트워크 › SDN 상태** 보기의 "SDN 활성화"가 여는 작성기 서랍이다. 모든 노드가 계획 92 판이면 맨 위 [관리 방식]의 기본이
"Orbivisor가 관리"([자동 관리](#자동-관리-계획-92))이고, 둘째 카드 "직접 선택"이 손으로 세우기다(만들기 개편 CX-11 — [중앙 노드](투표 멤버 셋
자동)·[첫 노드 주소]·[연결할 노드(chassis)](기본 다른 노드 모두) → "설치"를 누르면 첫 세우기·나머지 중앙 합류·chassis 설치를 차례로, 실패하면 멈추고 "다시").
옛 노드가 남은 클러스터는 관리 방식 없이 직접 고르기만 보인다. 자세한 것은 [웹 화면 둘러보기](web-ui.md#sdn-화면). 손으로 세우는 API는
`GET/POST /api/v1/sdn`(`{"node": "n1", "address": "10.1.0.11"}`), `POST /api/v1/sdn/centrals`(`{"node": "n2"}`),
`DELETE /api/v1/sdn/centrals/{node}`, `POST /api/v1/sdn/chassis`(`{"nodes": [...]}` 또는 `{"all": true}`, 노드마다 Task 목록)이다.
모두 루트 `cluster.admin`(읽기는 `cluster.read`)이다.

- **무엇을 하나.** 중앙 Task는 빠진 꾸러미를 깔고, OVN 전용 TLS를 `/etc/orbivisor/ovn/`에 쓰고, 배포판의 중앙 단위(`ovn-central`·
  `ovn-northd`·`ovn-ovsdb-server-nb`·`-sb`, RHEL 계열은 `ovn-northd`)를 끄고 가린 뒤(끈 목록은 `/etc/orbivisor/ovn/distro-units`) Orbivisor 단위
  `orbivisor-ovn-nb`·`orbivisor-ovn-sb`·`orbivisor-ovn-northd`를 띄운다. DB는 `/var/lib/orbivisor/ovn/{nb,sb}.db`, 로그는 `/var/log/orbivisor/ovn-*.log`다.
  NB·SB는 노드 클러스터 주소 하나에만 듣는다(`--address`로 노드의 다른 주소 — 노드 주소나 클러스터 링크의 주소 — 를 고를
  수 있다. 루프백·링크 로컬·`0.0.0.0`은 다른 중앙과 chassis가 닿지 못해 400이다. 노드 주소 자체가 127.0.0.1인 한 기계
  클러스터만 루프백을 쓴다). chassis 구성은
  로컬 OVS의 `external_ids`(`system-id`=노드 UUID, `ovn-remote`=모든 중앙의 `ssl:…:6642`, `ovn-encap-type=geneve`,
  `ovn-encap-ip`=underlay)와 `ovs-vsctl set-ssl`이다.
- **다시 하기.** Task는 단계마다 지금 상태를 먼저 보므로 실패한 것을 같은 노드로 다시 부르면 이어서 한다(DB를 다시 만들지
  않는다). 끝나지 않은 `sdn init`을 주소 없이 다시 하면 지난번 `--address`로 한다. 다른 주소로 다시 하면 아직 아무도 쓰지
  않은 DB를 `*.left-<시각>`으로 치우고 새 주소로 만든다. 준비된 SDN에서는 DB가 없어도 새 OVN 클러스터를 만들지 않고
  실패한다(다른 중앙과 갈라진 NB·SB가 서지 않게 — 파일을 되살리거나, 중앙이 더 있으면 빼고 다시 더한다). 중앙 Task는
  클러스터에서 한 번에 하나다(바쁘면 409 `sdn_busy`). apt 때문에 시간 제한이 없다.
- **중앙 더하기가 실패하면** 합류한 Raft를 다시 떠나고(`cluster/leave`) 단위를 멈추고 DB는 이름만 바꾼다 — 목록에 없는
  멤버가 남아 정족수를 깎지 않게. 아직 합류 중이거나(OVS는 합류 중 떠나기를 거절한다) 서버가 한 번도 돌지 않은(클러스터
  id를 아직 모르는) DB는 Raft 구성에 없으므로 떠나기 없이 멈추고 치운다. 떠나지 못하면(멤버인데 서버가 돌지 않음 등) 그대로
  둔다: 노드 상태가 중앙 칸을 알리고(`sdn status`·웹의 "잔여 중앙 DB"), `sdn central add`로 다시 하거나 `sdn central remove`로
  떠나게 한다.
- **아무것도 몰래 지우지 않는다.** 다른 OVN·OpenStack이 쓰는 노드(`ovn-remote`가 이미 있고 이 클러스터 표시가 아님),
  Raft가 모르는 클러스터 id의 DB, 논리 스위치가 든 배포판 NB DB가 있으면 거절한다(400, 까닭과 함께). 중앙에서 빠진 노드의
  DB는 `*.left-<시각>`으로 이름만 바꾼다.
- **새 노드.** 자동 관리면 들어오는 Linux 노드는 손 명령 없이 chassis가 된다([자동 관리](#자동-관리-계획-92)). 손으로 세운 SDN(`auto`
  없음)은 나중에 합류한 노드를 `sdn chassis install`로 고른다 — 저절로 깔게 하려면 `sdn auto on`.
- **노드 SDN 에이전트.** 노드마다 orbivisord가 시작할 때, 중앙 목록·underlay가 바뀔 때, 60초마다(`[sdn] refresh_secs`)
  `ovn-remote`·`encap-ip`·OVN TLS를 맞추고, 중앙이면 멈춘 단위를 다시 켜고 OVN 꾸러미를 올린 뒤의 DB 스키마 변환을 한다.
  재부팅 뒤 장치가 없는 이 클러스터의 OVS 포트를 지운다(남의 포트는 둔다). 노드 상태 `status.sdn`(chassis 상태
  `missing`·`configuring`·`ready`·`down`, OVN·OVS 판, encap 주소, 중앙이면 NB·SB Raft 역할과 northd 활성)을 알린다.
  `cluster leave`면 chassis 구성의 이 클러스터 칸만 지우고 ovn-controller를 멈춘다(꾸러미·DB는 남김). 중앙이거나 남은 중앙
  DB를 알린 노드의 `cluster leave`는 409 `sdn_central_on_node`다 — 먼저 `sdn central remove`.
- **꺼진 중앙 빼기.** `sdn central remove`는 노드가 온라인이면 그 노드가 떠나고(`cluster/leave`), 꺼졌으면 살아 있는 다른
  중앙이 그 노드의 Raft 주소(`ssl:IP:6643`·`:6644`)를 `cluster/kick`으로 내쫓고 목록에서 뺀다(Task `sdn-central-kick`).
  꺼진 노드의 단위와 DB는 손대지 못하므로 그 노드를 되살리면 "잔여 중앙 DB"로 보이고 다시 `sdn central remove`로 치운다.
  내쫓기도 Raft 정족수(중앙 셋이면 둘)가 있어야 한다.
- **노드 지우기.** 목록의 중앙인 노드는 먼저 `sdn central remove`(409 `sdn_central_on_node` — 꺼졌으면 위처럼 내쫓는다. 자동 관리면 409 글에
  그 안내가 붙고, 웹은 "중앙 역할 이전 후 제거"로 빼기 Task를 기다린 뒤 지운다. 손으로 뺀 노드는 `no_central`에 들어가 자동 관리자가 다시
  중앙으로 넣지 않으며, 지우면 그 노드 id는 `no_chassis`·`no_central`·자동 기록에서 빠진다).
  끝나지 않은 중앙 더하기의 DB를 알린 채 꺼진 노드는 막지 않는다: 지운 뒤 `SdnStatus.departed`에 적고 살아 있는 중앙이
  내쫓는 Task를 만든다(응답 경고에 그 Task, 다른 중앙 Task가 돌면 나중에 `sdn central remove 이름`). chassis만인 노드의 SB
  `Chassis` 행은 **SB Raft 리더인 중앙의 에이전트**가 로컬 소켓으로 지운다(계획 67 — 모든 노드가 `sdn-services`를 알기 전에는
  리더 OvnSync가). 그 노드가 옮기기 다리 노드였으면 그 옮기기는 멈춘다([옮기기](#단순-네트워크를-sdn으로-옮기기)).

```toml
# /etc/orbivisor/orbivisord.toml (노드마다, 선택 — 기본값)
[sdn]
central_packages = ["ovn-central", "ovn-host", "openvswitch-switch"]   # RHEL 계열은 판이 든 이름으로 바꿔 깐다(그 밖의 이름은 그대로)
host_packages = ["ovn-host", "openvswitch-switch"]
install_timeout_secs = 1800   # apt-get update·install(dnf repoquery·install) 하나의 한도
refresh_secs = 60             # 에이전트가 다시 맞추는 간격
```

### 자동 관리 (계획 92)

`SdnSpec.auto`가 있으면 **리더의 SDN 자동 관리자**(`SdnAutoKeeper`)가 손 명령 없이 OVN을 세우고 맞춘다(Proxmox VE가 8.1부터 SDN 꾸러미를
기본으로 까는 것과 같은 방향 — 다만 OVN 제어 평면까지 Orbivisor가 맡는다). 자동 관리자는 Raft의 `Sdn`·노드·Task가 바뀌면(2초 모아)
그리고 30초마다 깨어, 순수 판단(`orbivisor_types::sdn::auto::plan`)이 고른 일을 손 명령과 **같은 Task**(`sdn-init`·`sdn-central-add`·
`sdn-central-remove`·`sdn-central-rebuild`·`sdn-chassis-install` — 같은 검사·같은 409)로 만든다. 감사 로그는 `system`의 `sdn.auto` 줄이다.

**새 클러스터는 켜진 채로.** `orbivisorctl cluster init`은 기본으로 SDN을 켠다 — 첫 노드에 `Sdn{lockdown: true, auto: 기본값}`을
같은 init에서 만들고, 자동 관리자가 곧 그 노드에 첫 중앙을 세운다. 출력 끝 줄이 결과를 말한다:

```bash
orbivisorctl cluster init --name prod
# …
# SDN (OVN): setting up in the background on n1; follow it with `orbivisorctl sdn status`
orbivisorctl cluster init --name lab --no-sdn
# SDN (OVN): off (--no-sdn); turn it on later with `orbivisorctl sdn enable`
```

- **인터넷(배포판 저장소)이 필요하다.** 꾸러미는 노드의 apt·dnf 저장소에서 받는다(Rocky·Alma는 NFV SIG release 꾸러미까지). 망이 끊긴
  사이트는 `--no-sdn`으로 만든다. 켠 채로 받지 못해도 클러스터는 SDN 없이 정상이고, 자동 관리자가 물러서며 다시 하고 경보를 낸다 —
  `sdn disable`로 끈다(아래). 오프라인 꾸러미 번들(B안)은 후속이다.
- **켤 수 없는 첫 노드는 끈 채로 만든다**(실패시키지 않음): macOS("this node runs macOS; SDN (OVN) needs Linux nodes"), Debian/Ubuntu·RHEL 계열이
  아닌 배포판, underlay 주소 없음(`[network] underlay`), `[sdn] central_packages`가 빔. 끝 줄이 "SDN (OVN): off (까닭); turn it on later with
  `orbivisorctl sdn enable`"이다. 이때 꾸러미는 찾지도 않는다.
- **소켓 요청에 칸이 없으면 끈다.** 제어 소켓 `/v1/init` 본문의 `sdn`이 없으면(옛 스크립트·시험·devserver) 계획 92 전과 바이트까지 같다.
  CLI는 늘 `sdn`을 보낸다. 새 CLI와 옛 orbivisord는 같이 쓰지 않는다(같은 꾸러미로 함께 올린다).
- **합류.** `cluster join` 출력 끝에 "SDN (OVN): this node becomes an OVN chassis automatically; follow it with `orbivisorctl sdn status`"가 붙는다
  (자동 관리면). 웹 "노드 추가" 대화상자에도 같은 줄이 있다.

**자동 관리자가 하는 일.**

| 일 | 언제 | 어떻게 |
|---|---|---|
| 첫 중앙 | SDN이 준비 전(`bootstrapping`) | 정해진 첫 노드(`init_node` — `cluster init`이면 그 노드)에 `sdn-init`. 그 노드가 유지보수면 기다리고, `replace_after_secs`보다 오래 꺼졌거나 지워졌으면 다른 후보(투표 멤버 → 이름)로 옮긴다 |
| SDN 경보 여덟 | 자동 관리인 SDN이 `ready`일 때 한 번(손으로 세운 SDN에 자동 관리를 켜도) | [권하는 묶음](#sdn-경보)을 대상 없이(화면에만) 깐다. 같은 이름이 있으면 둔다, 지운 규칙은 다시 깔지 않는다(`status.auto.sdn_rules_installed`) |
| chassis | 준비된 뒤, 아직 chassis가 아닌 노드마다 | 온라인 Linux 노드(위트니스·macOS·underlay 없음·`no_chassis` 빼고)에 `sdn-chassis-install`, 이름 차례로 **동시 4개까지**(저장소 몰림 막기) |
| 중앙 늘리기 | 정족수가 있고 다른 중앙 일이 없을 때 | 후보 = chassis가 `ready`·온라인·유지보수 아님·`no_central` 밖·판 같음, 투표 멤버 → 다른 영역(`[node] zone`) → 이름. 목표(`centrals`, 1·3·5 — 기본 3)를 넘지 않는 **가장 큰 홀수**까지 **하나씩**(`pending`). 노드 둘이면 중앙 하나 그대로, 목표보다 많으면 **줄이지 않는다** |
| 꺼진 중앙 바꾸기 | 중앙이 `replace_after_secs`(기본 1800초, 300~86400) 넘게 오프라인 | 정족수와 후보가 있으면 **새 중앙을 먼저 더하고** 다음 틱에 꺼진 것을 내쫓는다(`sdn-central-kick`, 이미 다섯이면 빼고 더함). 유지보수 노드는 바꾸지 않는다. 후보가 없으면 "central c3 offline for 31m; no node can replace it", 정족수가 없으면 "no quorum: …"을 대기 까닭에 적고 기다린다. 리더가 바뀌면 꺼진 시간을 다시 센다 |
| 죽은 하나뿐인 중앙(계획 186) | 중앙이 하나이고 그 노드가 오프라인(유지보수 아님)일 때. 다른 노드와의 터널이 이어져 있으면 하지 않는다. 다른 게이트웨이 후보가 모두 터널 끊김을 알리면 곧바로, 외부 라우터가 없어 터널 상태를 모르면 `replace_after_secs` 뒤 | 남은 chassis에 `sdn-central-rebuild`: 새 NB·SB를 세우고(옛 중앙의 SB가 아직 답하면 하지 않음) 리더가 Raft에서 NB를 다 채운 뒤 노드들이 옮겨 온다. 옮기기 전까지 VM 사이 통신은 옛 흐름대로 이어진다 |
| 남은 중앙 DB 치우기 | 목록 밖인데 중앙 DB를 알리는 온라인 노드(stray — 돌아온 옛 중앙 등) | `sdn-central-remove`로 떠나게 한다(chassis로는 남음) |

**하나뿐인 중앙(노드 둘 이상).** 중앙이 하나면 중앙 단위는 부팅 때 저절로 켜지지 않는다. orbivisord가 "아직 중앙이다"를 과반에게
확인한 뒤 켠다. 꺼진 사이 중앙이 다른 노드로 옮겨졌으면 켜지 않고 옛 DB는 `{nb,sb}.db.left-<시각>`으로 이름만 바꾼다. 다시 세울 노드에
`ovn-central` 꾸러미가 없으면 그때 저장소에서 받으므로, 저장소에 닿지 않는 사이트는 두 노드에 미리 깔아 둔다.

**실패와 다시 하기.** 자동 관리자가 만든 Task가 실패하면 노드마다 시도 수·마지막 오류·원인 코드·다음 시각을 `status.auto.nodes`에 적는다.

- **물러서기.** 2분 → 10분 → 30분 → 1시간, 그 뒤 6시간마다. 일시 오류(`package_install_failed` — apt·dnf 실패, 망 끊김)는 이렇게 다시 한다.
- **영구 오류는 멈춘다**(`blocked`): `sdn_unsupported_host`(지원 안 되는 배포판 등), `sdn_foreign_ovn`(다른 OVN·OpenStack이 쓰는 노드 —
  `ovn-remote`가 남의 것), `sdn_release_mismatch`(클러스터 OVN 판 — 첫 중앙이 정함 — 이 그 노드 저장소에 없음, 섞인 배포판), `sdn_no_ovn_packages`
  (OVN·OVS 꾸러미가 아예 없음, NFV 저장소를 켜지 못함). 노드의 모양(판·기능·`status.sdn`·underlay)이 바뀌거나 손으로 다시 할 때까지 그대로다.
- **"지금 재시도".** 그 노드에 손 명령(`sdn init 노드`·`sdn central add 노드`·`sdn chassis install 노드`, 웹 자동 기록의 "지금 재시도")을 하면 기록을
  지우고 곧바로 Task를 만든다. 성공하면 기록이 사라진다 — chassis는 노드가 chassis를 알릴 때(보통 1~2분, ovn-controller가 SB에 붙을 때)까지
  2분 기다리는 기록으로 남고 그 사이 다시 깔지 않는다. 2분이 지나도 알리지 않으면 다시 깔아 확인 단계가 까닭(firewalld 따위)을 경고한다.
- **경보 `sdn_auto_failed`**(대상 노드 — 아래 [SDN 경보](#sdn-경보)): 둘째 실패부터 또는 멈췄을 때. 기본 안전 규칙
  `default-sdn-auto-failed`(warning, 0초, 화면에만)가 모든 노드가 `sdn-builtin`을 알면 한 번 깔린다 — 알림을 보내려면 `alert rule attach-defaults`.
  문구는 "SDN (OVN) automatic setup on n2 keeps failing (attempt 2, next try in 10m): …" 또는 "… stopped: …; fix it and run `orbivisorctl sdn chassis
  install n2`"다.
- 자동 관리자가 Task를 만들지 못하면(그새 409·400) 시도로 세지 않고 까닭과 2분 뒤 시각만 적는다.

**켜기·끄기·바꾸기 (CLI).** 모두 루트 `cluster.admin`(보기는 `cluster.read`)이고, 켜기·바꾸기는 모든 노드가 기능 `sdn`·`sdn-builtin`을 알아야
한다(아니면 409 `cluster_upgrading` — 미리 보기도).

```bash
orbivisorctl sdn enable --dry-run          # SDN이 없는 클러스터: 켜면 할 일(쓰지 않음)
# first central: n1
# centrals to add: n2, n3
# chassis to install: n4
# skipped: w1 (witness node)
orbivisorctl sdn enable                    # 켬 — 자동 관리 기본값(중앙 3, 바꾸기 30분)
orbivisorctl sdn enable --centrals 5 --node n2 --address 10.1.0.12 --replace-after 1h
orbivisorctl sdn auto on --dry-run         # 손으로 세운 SDN: 자동 관리를 켜면 할 일
orbivisorctl sdn auto on                   # 손 관리 → 자동 관리
orbivisorctl sdn auto set --centrals 3 --replace-after 2h
orbivisorctl sdn auto set --no-chassis store1 store2    # 자동으로 chassis를 깔지 않을 노드(손으로는 깔 수 있음)
orbivisorctl sdn auto set --allow-chassis store2
orbivisorctl sdn auto set --no-central n4 --allow-central n5   # 자동으로 중앙에 넣지 않을 노드 / 되돌리기
orbivisorctl sdn auto off                  # 자동 관리 끔 — SDN은 그대로, 손으로 관리
orbivisorctl sdn disable                   # 준비 전에만: 세우기를 멈추고 Sdn을 지움(깔린 꾸러미는 남음)
orbivisorctl sdn status
# phase: ready
# …
# auto: on (centrals 3, replace an offline central after 1800s, turned on with the cluster)
# no automatic chassis: store1
# waiting: adding central 3 of 3
# last action: adding central n3 (attempt 1)
#
# NODE  ROLE     ATTEMPTS  NEXT                  ERROR
# n4    chassis  2         2026-12-15T08:10:00Z  …(apt-get 오류)
# n5    chassis  1         stopped               …(OVN 판을 저장소에서 찾지 못함)
```

- **`sdn status`의 AUTO 절**은 자동 관리일 때만: 뜻(목표·바꾸기 시간·켠 곳), 빠진 노드 이름, 대기 까닭(`waiting`), 마지막 일, 노드마다
  ROLE(`init`·`chassis`·`central`)·ATTEMPTS·NEXT(다음 시각, 도는 Task면 `running`, 멈췄으면 `stopped`)·ERROR. `--json`은 `GET /sdn` 그대로.
- **`cluster status`**는 SDN이 없고 모든 노드가 `sdn-builtin`이면 "SDN: off — preview turning it on with `orbivisorctl sdn enable --dry-run`" 한 줄을 더한다.
- **`sdn enable`**은 Sdn이 없을 때 만들고(잠금은 모든 노드가 `sdn-services`면 켬, `--node`·`--address`는 `sdn init`과 같은 검사), 있으면
  자동 관리 값만 통째로 바꾼다(`--node`·`--address`를 주면 400). **`sdn auto set`**은 지금 값을 읽어 바꾼 것만 고쳐 보낸다(노드는 이름이나 id).
- **`sdn disable`**은 준비 전(`bootstrapping`)·중앙 없음·`pending` 없음·끝나지 않은 SDN Task 없음일 때만 된다(아니면 409 `sdn_exists` —
  준비된 SDN, `sdn_busy` — 도는 세우기). 준비된 SDN을 끄고 OVN을 지우는 길은 없다 — 자동 관리만 끈다(`sdn auto off`).
- **손으로 뺀 중앙**(`sdn central remove n3`)은 자동 관리면 `no_central`에 들어가 다시 넣지 않는다(응답 경고 줄). 되돌리기는
  `sdn auto set --allow-central n3`. 손 명령과 자동 관리자는 같은 `pending`·같은 검사를 쓰므로 서로 밟지 않는다.

API는 `PUT /api/v1/sdn/auto`(본문 `{centrals?, replace_after_secs?, no_chassis?, no_central?, node?, address?}` — 노드는 이름이나 id, 비운 칸은
기본값, 200 `SdnView`; `?dry_run=true`면 쓰지 않고 200 `{init_node, centrals_to_add, chassis_to_install, skipped: [{node, reason}]}` — 모든
단계가 성공한다고 보고 같은 판단을 끝까지 돌린 결과), `DELETE /api/v1/sdn/auto`(손 관리로, 200), `DELETE /api/v1/sdn`(준비 전만, 204), 그리고
`GET /api/v1/sdn`의 `auto`(뜻, 노드 이름이 붙은 기록, `waiting`, `last_action`, `created_with_cluster`)다. 값 검사는 400 `invalid_sdn_auto`
(`centrals` 1·3·5, `replace_after_secs` 300~86400, 목록 64개까지).

**웹.** SDN 상태 보기(인프라 › 네트워크 › SDN 상태)에서:

- SDN이 없으면 빈 상태의 **"SDN 활성화"** — 작성기 [관리 방식]의 기본 "Orbivisor가 관리"(권장): [중앙 노드](1·3·5, 기본 3)·[첫 노드](자동 또는 고름)·
  [첫 노드 주소](고를 때만)·[빠질 노드](chassis·중앙 두 목록)·[할 일](값이 바뀔 때마다 받는 미리 보기). "켜기"를 누르면 서랍이 닫히고 상태
  보기가 진행을 그린다.
- 준비 전에는 맨 위 띠 "SDN 자동 구성 중"(첫 세우기 Task 단계·대기 까닭·마지막 오류)과 **"SDN 비활성화"**(확인 — 도는 Task가 있으면 막힘).
- **"자동 관리" 구획** — 켬·끔, 목표, 바꾸기 시간, 빠진 노드, 대기 까닭, 마지막 일, 첫 세우기·중앙 기록과 "지금 다시". admin에게 "바꾸기"(목표·
  바꾸기 시간·빠질 노드)와 "끄기"(SDN은 그대로). chassis 표 줄에는 자동 기록(설치 중·실패 n번째·다음 시각·멈춤 까닭)과 실패한 줄의 "지금 재시도".
- 손으로 세운 준비된 SDN에는 **"자동 관리 활성화"** 카드(미리 보기 대화상자 → 켜기).
- 처음 설정 도우미 맨 앞의 SDN 줄(꺼짐 "SDN 켜기 →"·"나중에", 세우는 중·마지막 오류, 준비됨 ✓)과 네트워크 단계의 종류 기본값 SDN(준비됐을 때),
  노드 목록 SDN 칸의 자동 설치 칩, 노드 지우기의 "중앙 역할 이전 후 제거" — [웹 화면 둘러보기](web-ui.md#sdn-화면).

**이미 있는 클러스터(업그레이드).** 판을 올려도 **아무것도 바뀌지 않는다**: SDN이 없던 클러스터는 Sdn이 생기지 않고(꾸러미도 찾지 않음),
손으로 세운 SDN은 `auto` 없이 그대로 손 관리다. 모든 노드를 올린 뒤(기능 `sdn-builtin`):

1. SDN이 없으면 `orbivisorctl sdn enable --dry-run`(또는 웹 SDN 화면·처음 설정 도우미의 "SDN 활성화")으로 할 일을 보고 켠다.
2. 손으로 세운 SDN이면 `orbivisorctl sdn auto on --dry-run` → `sdn auto on`(웹 "자동 관리 활성화"). 이미 있는 중앙·chassis는 그대로 쓰고,
   빠진 chassis와 목표까지의 중앙만 더한다.
3. 일부 노드만 올린 동안은 켜기·미리 보기가 409 `cluster_upgrading`이고 자동 관리자는 쉰다("waiting for every node to be upgraded").

`auto`를 켠 뒤 앞 판으로 되돌리기는 지원하지 않는다(옛 판은 `SdnSpec`의 모르는 칸을 거절한다 — 기능 상수 규칙). `sdn auto off`로 `auto`를
지운 바이트는 옛 판도 읽는다.

**한계.** 중앙은 저절로 줄지 않고 투표 멤버를 따라 옮기지 않는다. 준비된 SDN 끄기·OVN 지우기, firewalld 포트 열기, 합류 명령의
`--no-sdn-chassis`, 기본 SDN 네트워크·라우터 만들기, OVN 판 올리기는 없다(후속). 섞인 배포판에서 클러스터 OVN 판을 받을 수 없는 노드는
chassis가 되지 않는다(`sdn_release_mismatch`로 멈춤).

### 네트워크와 서브넷

```bash
orbivisorctl network create tenant-a --zone overlay --subnet 10.10.0.0/24,dns=10.0.0.53   # --sdn과 같다
orbivisorctl network create tenant-b --sdn --mtu 1400 \
  --subnet 10.20.0.0/24,gateway=10.20.0.254,pool=10.20.0.10-10.20.0.199 --subnet fd00:20::/64 --folder /teamB
orbivisorctl network list
# NAME      ZONE     TYPE  BRIDGE  VLAN/VNI  MTU   SUBNETS
# tenant-a  overlay  sdn   br-int  -         1442  10.10.0.0/24
# tenant-b  overlay  sdn   br-int  -         1400  10.20.0.0/24,fd00:20::/64
orbivisorctl network ips tenant-a                                    # VM을 붙인 뒤
# SUBNET        SIZE  USED  FREE
# 10.10.0.0/24  253   2     251
#
# VM    NIC  MAC                ADDRESSES  UP   NODE
# web1  0    52:54:00:12:34:56  10.10.0.2  yes  n1
# db1   0    52:54:00:ab:cd:ef  10.10.0.3  no   -
orbivisorctl network subnet add tenant-a fd00:10::/64                # 체계마다 하나(주소 없는 NIC는 이때 받는다)
orbivisorctl network subnet set tenant-a 10.10.0.0/24,dns=1.1.1.1+8.8.8.8,pool=10.10.0.100-10.10.0.199
orbivisorctl network subnet remove tenant-b fd00:20::/64             # 그 주소를 쓰는 NIC가 없어야 한다
```

`--subnet`은 `CIDR[,dhcp|static][,gateway=IP][,dhcp=on|off][,dns=IP+IP][,pool=A-B+C-D][,floating=A-B+C-D]
[,ipv6-mode=slaac|dhcpv6-stateful|dhcpv6-stateless][,description=TEXT]`이다(`floating`은 [공급자 네트워크](#외부공급자-네트워크와-노드-physnet),
`ipv6-mode`는 [IPv6](#ipv6-slaacdhcpv6ra)). 웹은 네트워크 작성기의
[영역] 카드의 오버레이(OVN) 영역과 [주소] 패널(다음 빈 /24 자동), 목록에서 이름(또는 "열기")을 누르면 여는 상세 서랍 `?network=<이름>`(개요 탭의 라우터·서브넷 편집, 연결된 VM 탭의 IP 표,
권한 탭)이다. API는 `POST /api/v1/networks`의
`{"name": "tenant-a", "zone": "overlay", "spec": {"subnets": [{"cidr": "10.10.0.0/24", "dns_servers": ["10.0.0.53"]}]}}`(옛 꼴
`{"spec": {"sdn": {}, "mtu": 1442, "subnets": […]}}`도),
`PATCH /api/v1/networks/{name}`(`{"subnets": [...]}` — 목록 전체, `If-Match`), `GET /api/v1/networks/{name}/ips`(`?live=false`면
OVN 포트 상태를 읽지 않음)다.

- **MTU.** 기본 1442(underlay 1500에서 Geneve 머리 58바이트를 뺀 값, Neutron과 같음), 1280~9000. IPv6 underlay면 1422 이하로
  둔다. tap MTU와 virtio `host_mtu`, DHCP의 MTU 옵션이 이 값이다.
- **먼저 SDN을 세운다.** SDN이 준비되지 않았으면 409 `sdn_not_ready`. 서브넷 오류는 400 `invalid_subnet`(`subnet 2: …`처럼
  번호). 계획 107부터 단순 네트워크도 `PATCH`로 서브넷을 바꾼다(서브넷 없는 단순 네트워크의 `GET …/ips`는 409 `network_immutable`). 브리지 이름 `br-int`는 브리지 네트워크에 쓸 수 없다.
- **서브넷 바꾸기.** DHCP·DNS·할당 범위·설명은 바꿀 수 있고 CIDR·게이트웨이는 바꿀 수 없다(빼고 다시 더한다). 할당 범위를
  줄여도 이미 준 범위 밖 주소는 남는다. 서브넷을 빼려면 그 주소를 쓰는 NIC가 없어야 한다(409 `subnet_in_use`와 VM 이름들).
- **서브넷을 더하면 주소가 하나도 없는 NIC가 그 서브넷의 주소를 받는다**(켜진 VM 포함). 주소 없는 NIC의 포트는 꺼지므로
  (포트 보안) L2만이던 네트워크에 첫 서브넷을 더하는 순간 그 NIC들이 끊기지 않게 같은 `PATCH`가 채운다. 켜진 게스트는 다음
  DHCP 갱신(또는 재부팅)에서 새 주소를 받는다 — 그동안 정적 주소를 쓰던 게스트는 그 주소가 포트 보안에 막히므로 서브넷을
  더하기 전에 맞춘다. 모두 줄 빈 주소가 없으면 409 `ip_exhausted`(주소 없는 NIC 수와 서브넷마다 남은 수)이고 아무것도 바뀌지
  않는다. 이미 주소가 있는 NIC의 빠진 체계(IPv4만 있는데 IPv6 서브넷을 더함)는 채우지 않는다 — `orbivisorctl network ips
  tenant-a --fill`(켜진 VM은 주소 없는 NIC만 채우고 나머지는 알린다). 새로 붙는 NIC는 곧바로 받는다. 웹 서랍의 서브넷 편집도
  저장 전에 몇 개의 NIC가 주소를 받을지 알린다.
- **`network ips`의 UP·NODE**는 API 노드가 OVN에서 읽은 논리 포트의 `up`과 바인딩한 chassis다. OVN을 읽지 못하면 `-`이고
  까닭이 경고로 나온다(주소 표는 Raft에서 오므로 그대로 나온다). 목록에는 부른 사용자가 읽을 수 있는 VM의 NIC만 나온다 —
  네트워크를 함께 쓰는 다른 폴더의 VM은 `USED`에만 들고 수로만 알린다(API `hidden`). 409 `ip_in_use`와 409
  `subnet_in_use`도 읽을 수 있는 VM만 이름으로 대고 나머지는 수로 댄다.
- **권한.** SDN 네트워크는 VXLAN처럼 노드 자원이 아니라서 네트워크 폴더의 `network.config`로 만들고 바꾸고 지운다. NIC
  붙이기와 `ip=` 고르기는 그 네트워크의 `network.assign`, `ips` 보기는 네트워크 읽기다. 네트워크 폴더가 곧 테넌트다
  ([공간과 권한](folders.md)).

### VM NIC 주소

```bash
orbivisorctl vm create web1 --memory 1024 --disk root --nic tenant-a --start            # 10.10.0.2를 받는다
orbivisorctl vm create db2 --memory 2048 --disk root --nic tenant-a,ip=10.10.0.50+fd00:10::50
orbivisorctl vm create gw --memory 512 --disk root --nic lan --nic tenant-a              # 단순 NIC와 섞기
orbivisorctl vm get db2                     # nic 0 (tenant-a): 10.10.0.50, fd00:10::50
orbivisorctl vm clone web1 web2 --ip 10.10.0.20                 # 복제는 새 주소(주지 않으면 서브넷에서)
orbivisorctl template deploy ubuntu --name app1 --ip nic1=10.10.0.30   # NIC 1에. --count 2 이상과는 함께 못 씀
orbivisorctl import run esx-db --ip 10.10.0.40                # 가져오기도 같은 --ip
```

- **`ip=`**는 체계마다 하나까지(`A+B`, IPv4 대응 IPv6 `::ffff:a.b.c.d`는 IPv4로 바꿔 저장)이고 서브넷 안이어야 한다. 할당 범위 밖이어도 서브넷 안이면 받는다(Neutron의 고정 IP).
  예약 주소(망·브로드캐스트·게이트웨이)나 서브넷 밖은 400, 다른 NIC가 쓰는 주소는 409 `ip_in_use`, 빈 주소가 없으면 409
  `ip_exhausted`, 서브넷이 없는 네트워크(SDN 아닌)에 주면 400 `ips_without_subnet`(계획 107 전에는 `ips_without_sdn`). 서브넷이 있는
  브리지·VXLAN 네트워크의 NIC도 같은 `ip=`·자동 주소를 받는다([영역·네트워크·서브넷](#주소-dhcp고정관리-안-함)).
- **NIC 일생.** 새 NIC(새 VM, 붙인 NIC, 네트워크를 바꾼 NIC)는 서브넷마다 주소를 받는다. 있던 NIC를 주소 없이 보내면(주소를
  모르는 클라이언트의 `PUT`) 지금 주소를 둔다 — 그래서 `PUT`으로 주소를 비울 수는 없다. NIC를 빼거나 VM을 지우면 주소가
  풀린다. 템플릿으로 바꾸면 주소를 지우고, 템플릿에서 되돌리면 새로 받는다. 복제·템플릿 배포·가져오기는 새 주소(`--ip`로
  고름). 복제·배포가 NIC를 SDN 네트워크로 옮기면(배포의 네트워크 바꾸기) 그 NIC의 보안 그룹과 cloud-init 주소 항목을
  빼고 Task 경고에 적는다. 복제·가져오기의 `--ip`는 권한(새 VM의 폴더·네트워크)을 본 뒤에 본다. 백업 복원은 원래 주소가 비어 있으면 그대로, 아니면 새로 받고 Task 경고에 적는다. 스냅샷 되돌리기는 주소도
  되돌리고, 그 사이 다른 VM이 그 주소를 잡았으면 409 `ip_in_use`(몰래 바꾸지 않는다). 라이브 마이그레이션·HA는 그대로.
- **켜진 VM의 주소도 바꿀 수 있다**(계획 128 — 모든 노드가 `live-nic-ip`를 알 때). 바꾸는 동안 옛 주소도 함께 받는다 —
  [켜진 VM의 주소 바꾸기](#켜진-vm의-주소-바꾸기). 켜진 VM에 새로 붙이는 NIC는 주소를 받는다(핫플러그). 주소가 하나도 없던 NIC에
  주기는 늘 켜진 채로 된다 — 그 포트는 꺼져 있어 잃을 것이 없고 게스트는 DHCP 갱신에서 받는다.
- **템플릿 되돌리기**가 서브넷에 빈 주소가 없어 주소 없이 끝나면 Task 경고에 적는다(그 NIC의 포트는 꺼져 있다).
- **게스트 쪽.** IPv4 서브넷의 DHCP가 켜져 있으면 게스트가 DHCP로 받는다(cloud-init이 없는 이미지도). cloud-init이 있는 VM은
  network-config에 SDN NIC를 IPv4 `dhcp`(DHCP를 끈 서브넷이면 `static` 주소/접두사·DNS), IPv6 `static`(`ipv6-mode`가 있고
  라우터에 붙었으면 `ipv6_slaac`·`ipv6_dhcpv6-stateless`·`ipv6_dhcpv6-stateful`)으로 적는다. 고정 주소의 게이트웨이는 라우터에
  붙은 네트워크와 공급자 네트워크에서만 적는다(서브넷 게이트웨이). 서브넷이 있는 브리지·VXLAN NIC도 같은 꼴(IPv4 `dhcp`·`static`, IPv6 `static`)이고
  게이트웨이는 서브넷에 준 경우에만 적는다. 서브넷이 있는 NIC 자리의 `cloud_init.networks[i]`는 빈 `{}`만 받는다(400 `cloud_init_managed_nic`,
  계획 107 전에는 `cloud_init_sdn_nic` — 주소는 IPAM이 정한다). NIC 주소가 바뀌면 instance-id가 바뀌어 게스트가 다시 적용하고, 서브넷의 DNS·DHCP만 바꾸면 그대로다(DHCP
  NIC는 임대 갱신 때 받는다).
- **보안 그룹.** SDN NIC에도 건다(`--nic tenant-a,sg=web`, 계획 66 — [SDN NIC의 보안 그룹](#sdn-nic의-보안-그룹)). 그룹을
  걸지 않은 SDN NIC는 포트 보안이 위조만 막고 들어오는 것을 거르지 않으니, 같은 SDN 네트워크의 VM끼리, 라우터를 지나 다른
  네트워크와 유동 IP로 밖에서도 닿는다.

### 켜진 VM의 주소 바꾸기

계획 128. 켜진 VM의 NIC 주소(`ips`)를 바꾸면 그 NIC가 **옛 주소도 함께 받는 전환**에 든다. 게스트는 아직 옛 주소를 쓰므로,
포트 보안이 새 주소만 받으면 연결이 곧바로 끊긴다. 전환 동안:

- **포트 보안**(OVN `port_security`, 커널 NIC의 nftables)은 MAC과 새 주소, 옛 주소를 받는다. OVN `addresses`(DHCP·ARP 응답)와
  내장 DHCP는 **새 주소만** 준다 — 게스트가 갱신하면 새 주소를 받고, 옛 주소를 달라는 요청은 거절(NAK)한다.
- **IPAM은 옛 주소를 잡아 둔다.** 다른 NIC가 그 주소를 달라면 409 `ip_in_use`다(API 검사와 Raft 겹침 키 둘 다 — 동시 요청도 하나만
  된다). 같은 VM의 다른 NIC에도 주지 않는다.
- 전환은 VM 스펙의 `nics[i].ip_transition`(`old_ips`, 시작한 켜짐 `boot` = `status.started_at`, `started_at`, `expires_at`, 유닉스 ms)에
  남는다(Raft). 서버만 쓴다 — 요청의 값은 무시한다.

**끝나는 때**(리더가 15초마다 보고, 끝내면 감사 `vm.ip-transition.end`에 까닭을 남긴다):

| 까닭 | 언제 |
| --- | --- |
| `guest` | 게스트 에이전트가 그 MAC의 인터페이스에 새 주소를 모두 알림(60초마다 모으는 게스트 정보) |
| `restarted` | VM을 끄거나 다시 켬, HA가 다른 노드에서 켬(`started_at`이 바뀜 — 그 순간부터 옛 주소는 받지 않는다) |
| `timeout` | 30분이 지남(리더가 15초 안에 지운다 — 그 사이 다시 적는 포트 보안도 시한이 지난 주소는 넣지 않는다) |

**함께 쓰기:**

- **전환 중 또 바꾸기**: 옛 주소를 모으고 시한을 30분으로 되돌린다. 체계(IPv4·IPv6)마다 옛 주소가 둘을 넘으면 409
  `ip_transition_busy`. 옛 주소로 되돌리면 그 주소는 옛 목록에서 빠진다. 주소를 더하기만 하면(옛 것이 모두 남음) 전환이 없다.
- **라이브 마이그레이션**은 전환을 그대로 가져간다(`started_at`이 같다). **스냅샷 되돌리기·백업 복원·복제·템플릿**은 전환 칸을
  복사해도 쓰지 않는다(켜짐이 다르다) — 리더가 곧 지운다. 네트워크 옮기기·템플릿 바꾸기는 전환을 지운다.
- **NIC 빼기·VM 지우기**는 옛 주소도 곧바로 놓는다.
- **버전이 섞인 클러스터**(어느 노드든 `live-nic-ip`를 모름)는 지금처럼 409 `vm_running`이다.
- 한계: 유동 IP의 NAT와 보안 그룹의 원격 그룹 주소는 새 주소만 본다.

**게스트에서 주소 다시 올리기.** 웹의 고치기 화면은 바꾼 NIC 아래에 할 일과 명령을 보인다. 콘솔에서 네트워크를 다시 올린다:

| 서브넷 | 명령 |
| --- | --- |
| DHCP | `sudo networkctl reconfigure <if>`(`renew`는 옛 임대를 갱신할 뿐이라 바뀐 주소를 받지 못한다) · `sudo nmcli device up <if>`(`nmcli device reapply`는 DHCP를 다시 하지 않는다) · `sudo dhclient -r <if> && sudo dhclient <if>` · Windows `ipconfig /release` 뒤 `ipconfig /renew` |
| 고정 | netplan(`addresses:`를 고치고 `sudo netplan apply`) · `sudo nmcli connection modify <conn> ipv4.addresses A/P ipv4.gateway G && sudo nmcli connection up <conn>` · ifupdown(`/etc/network/interfaces`를 고치고 `ifdown`·`ifup`) · Windows `netsh interface ipv4 set address name="<name>" static IP MASK GW` |

cloud-init은 다음 켤 때 새 주소를 다시 적는다(주소가 바뀌면 instance-id가 바뀐다).

**에이전트로 적용**(`POST /vms/{key}/nics/{index}/guest-apply`, `vm.config`, 웹 VM 상세 NIC 표의 "에이전트로 적용", `orbivisorctl vm
guest net-apply VM --nic N`): 서버가 IPAM에서 만든 요청만 게스트 에이전트로 보낸다.

1. Orbivisor 에이전트가 `orbivisor-net-apply`를 알리면 그것(MAC으로 NIC를 찾아 DHCP 갱신이나 고정 주소 — [게스트 도구](guest-tools.md#orbivisor-게스트-에이전트)).
2. 아니면 에이전트가 `guest-exec`를 열어 두었을 때 정해진 명령만: Linux DHCP `/usr/bin/networkctl reconfigure IF` → `/usr/bin/nmcli
   device up IF` → `/usr/sbin/dhclient -r IF` 뒤 `/usr/sbin/dhclient IF`(앞 것이 실패하면 다음), Linux 고정 `/usr/bin/nmcli device
   modify IF ipv4.method manual ipv4.addresses A/P …`(다시 켜면 연결 설정을 따른다), Windows `ipconfig.exe /release`·`/renew`, `netsh.exe
   interface ipv4 set address`·`set dnsservers`. `IF`는 게스트 에이전트가 그 MAC에 알린 이름이고 맞지 않는 이름이면 돌리지 않는다.
   셸을 거치지 않는다.
3. 둘 다 안 되면 409 `guest_apply_refused`(까닭) — 콘솔에서 한다.

결과(`via`·`method`·`persistent`)와 함께 감사 `vm nic apply VM nicN via … …`에 남는다. qemu-ga로 쓰려면 게스트 관리자가 정책에서
그 프로그램을 연다(RHEL·Rocky qemu-ga는 기본으로 `guest-exec`를 막는다 — [게스트 도구](guest-tools.md#orbivisor-게스트-에이전트)).

### 켜기·마이그레이션·HA

- **스케줄러.** SDN NIC가 있는 VM은 chassis가 `ready`인 노드에만 간다(마이그레이션 대상·HA 복구·비우기도 같다). 둘 곳이
  없으면 "… is an SDN (OVN) chassis for VMs on SDN networks"가 든 409다. 공급자 네트워크 NIC가 있는 VM은 그 physnet이
  `ready`인 노드에만 간다("… has the physical networks (physnets) of its provider networks").
- **켜기.** tap을 `br-int`에 붙이고(OVS `external_ids:iface-id`=논리 포트) QEMU를 띄운다. 리더가 그 포트의
  `requested-chassis`를 이 노드로 바꾸면 ovn-controller가 바인딩한다(보통 1초 안). 바인딩을 기다리느라 켜기를 막지 않는다
  — 게스트 DHCP가 다시 묻는다. 10초 안에 바인딩되지 않으면 orbivisord 로그에 경고만 남는다.
- **라이브 마이그레이션.** 옮기는 동안 리더가 `requested-chassis`를 "원본,대상"으로, `activation-strategy=rarp`로 둔다. 받는
  쪽은 받을 QEMU를 띄우기 전에 tap을 붙이고 OVN이 포트를 깔기(`ovn-installed`)를 30초까지 기다린다 — 안 오면 받기를 거절해
  마이그레이션이 시작 전에 깨끗이 실패하고 VM은 원본에서 그대로 돈다. QEMU가 끝에 보내는 RARP가 대상 쪽 포트를 열고, 끝나면
  리더가 대상 하나로 되돌린다. 주소·MAC은 그대로다.
- **HA·비우기**는 다시 켜기와 같다. 죽은 노드의 포트는 `requested-chassis`가 새 노드로 바뀌며 넘어간다.
- **중앙이 정족수를 잃으면** 도는 VM의 흐름은 ovn-controller가 가진 마지막 것으로 계속 간다. 새 바인딩·바꾸기는 정족수가
  돌아올 때까지 미뤄지고 `sdn status`의 sync 오류와 중앙의 Raft 역할에 보인다.

### 외부(공급자) 네트워크와 노드 physnet

**외부(공급자) 네트워크**는 노드의 물리 망(flat 또는 VLAN)에 붙는 SDN 네트워크다(OVN `localnet` 포트, 계획 66). VM을 곧바로
붙일 수도 있고, 라우터의 바깥쪽과 유동 IP의 주소 풀로도 쓴다. 물리 망은 **physnet**이라는 이름으로 부르고, 노드마다 그
physnet이 어느 Linux 브리지인지 정한다.

```bash
# 노드마다: physnet ext = 관리자가 만들어 둔 Linux 브리지 vmbr1, 게이트웨이 후보(우선순위 200·100)
orbivisorctl node sdn n1 --physnet ext=vmbr1
orbivisorctl node sdn n2 --physnet ext=vmbr1 --gateway 200
orbivisorctl node sdn n3 --physnet ext=vmbr1 --gateway          # 우선순위 100
orbivisorctl node sdn n2                                         # 아무 칸 없이 부르면 보이기
# sdn: physnets ext=vmbr1 (ready); gateway priority 200
orbivisorctl node sdn n1 --no-physnet ext                        # 빼기(그 physnet을 쓰는 VM이 n1에서 돌면 409)
orbivisorctl node sdn n3 --no-gateway

# 공급자 네트워크(admin): flat이면 PHYSNET, VLAN이면 PHYSNET:VLAN
orbivisorctl network create ext --sdn --provider ext \
  --subnet 203.0.113.0/24,gateway=203.0.113.1,pool=203.0.113.10-203.0.113.99,floating=203.0.113.100-203.0.113.199 \
  --subnet 2001:db8:0:1::/64,gateway=2001:db8:0:1::1
orbivisorctl network create dmz --sdn --provider ext:100 --subnet 198.51.100.0/24,dhcp=on   # = --zone physnet-ext --tag 100
orbivisorctl network list
# NAME  ZONE         TYPE      BRIDGE  VLAN/VNI  MTU   SUBNETS
# ext   physnet-ext  provider  br-int  ext       1500  203.0.113.0/24,2001:db8:0:1::/64
# dmz   physnet-ext  provider  br-int  ext:100   1500  198.51.100.0/24
```

웹은 **인프라 › 노드·클러스터 › 노드 › 노드 상세의 "SDN 물리 네트워크" 카드**(physnet 표 — 이름 → 브리지, 준비·적용 중·빼는 중·오류 — 와
게이트웨이 줄, admin의 "수정" 대화상자)와 **네트워크 만들기의 종류 "외부(공급자)"**(admin만, SDN 설정 전에는 막힘 — physnet은
노드가 알린 이름을 제안하는 입력, VLAN, MTU 기본 1500, 서브넷 표에 "유동 IP 범위"와 DHCP 기본 끔)다. 네트워크 목록은 공급자
행에 `physnet[:vlan]`과 physnet이 준비된 chassis를 보인다. 자세한 것은 [웹 화면 둘러보기](web-ui.md#sdn-화면).

- **잇는 모양.** 노드의 SDN 에이전트가 관리자의 Linux 브리지에 **veth 짝 하나**를 매달고(`oplp<h8>b`), 다른 끝(`oplp<h8>o`)을
  Orbivisor가 만든 OVS 브리지 `oplp<h8>x`에 넣은 뒤 OVS의 `external_ids:ovn-bridge-mappings`에 `<physnet>:oplp<h8>x`를 더한다
  (`h8`은 클러스터 태그와 physnet 이름의 해시). ovn-controller가 `br-int`와 그 브리지 사이에 patch 포트를 만든다. **관리자의
  브리지와 물리 NIC는 고치지 않는다** — 주소·본딩·VLAN 설정은 그대로이고 브리지 포트가 veth 하나 늘 뿐이다(Neutron 관례처럼
  NIC를 OVS로 옮기지 않으므로 잘못돼도 노드가 끊기지 않는다. 대가는 veth 한 단).
- **VLAN.** 브리지가 VLAN 인식(`vlan_filtering 1`)이면 veth를 매달 때 `vid 2-4094`를 트렁크로 연다(flat 공급자는 브리지의 기본
  pvid). 아니면 태그 프레임이 그대로 지난다. 매단 뒤에 관리자가 `vlan_filtering`을 켜면 다음에 다시 매달 때까지(physnet을
  뺐다 넣거나 veth가 사라졌을 때) 트렁크가 열리지 않는다.
- **남의 설정은 둔다.** `ovn-bridge-mappings`의 남의 항목(OpenStack 따위)은 차례 그대로 두고 내 항목만 더하고 뺀다. 같은
  physnet이 남의 브리지에 매핑돼 있으면 덮지 않고 그 physnet을 `ready: false`("… mapped to … by someone else")로 알린다.
- **노드 상태.** `node get`의 `sdn:` 줄과 노드 상세 "SDN 물리 네트워크" 카드가 physnet마다 준비·오류를 보인다(브리지가 없음,
  매핑 충돌, 명령 실패, "this node is not an SDN (OVN) chassis"). 설정이 바뀌면 1초 안에, 그리고 60초마다 맞춘다. 브리지가
  잠시 없거나 명령이 실패해도 이미 만든 것은 지우지 않는다(빼기는 설정에서 빠질 때만).
- **재부팅.** veth는 재부팅하면 사라지고(OVS 브리지는 남음) orbivisord가 시작할 때 다시 만든다 — 부팅 뒤 orbivisord가 뜰
  때까지 그 노드의 공급자 트래픽은 끊겨 있다.
- **설정 규칙.** `PUT /api/v1/nodes/{name}`의 `spec.sdn`(`{"physnets": {"ext": "vmbr1"}, "gateway": 200}` — 칸이 없으면 그대로,
  `{}`는 지우기). 루트 `cluster.admin`. physnet 이름은 `[a-z][a-z0-9-]{0,30}`, 노드마다 8개, 브리지는 `br-int`·Orbivisor 장치가
  아닌 이름, 게이트웨이 우선순위 1~1000(400 `invalid_node_sdn`). 위트니스·macOS 노드는 400, SDN 전은 409 `sdn_not_ready`.
  빠지거나 **브리지가 바뀌는** physnet을 쓰는 공급자 네트워크 NIC의 VM이 그 노드에서 돌거나 그리로 마이그레이션 중이면 409
  `physnet_in_use`(`details.vms`) — 브리지를 바꾸면 에이전트가 veth를 새 브리지로 옮겨 도는 VM이 다른 L2로 가므로 먼저 멈추거나
  옮긴다. **브리지만 바꾸는** physnet은 그 노드가 그 physnet으로 나가는 라우터의 게이트웨이 후보이거나(`details.routers`) 그
  노드의 VM에 그 physnet의 유동 IP가 붙었을 때도(`details.floating_ips`) 409다 — physnet이 준비된 채라 OVN이 아무것도 옮기지
  않고(BFD도 Geneve로 살아 있다) SNAT·유동 IP가 말없이 다른 L2로 가기 때문이다. 그럴 때는 physnet을 먼저 빼고(`--no-physnet` —
  게이트웨이는 다음 후보로, 유동 IP는 중앙으로 넘어간다) 새 브리지로 다시 넣는다. `cluster leave`는 매핑·veth·OVS 브리지도 뺀다.
- **공급자 네트워크 만들기·바꾸기·지우기는 루트 `cluster.admin`**(물리 망은 노드 자원 — 브리지 네트워크와 같다). 폴더는
  `network.assign`을 나눠 주는 자리일 뿐이다(Neutron의 공유 외부 네트워크). 같은 `(physnet, VLAN)`은 클러스터에 하나(409
  `physnet_conflict`). physnet이 준비된 노드가 없어도 만들 수 있고 경고(`orbivisor-warning`)가 나온다.
- **서브넷의 뜻.** `gateway`는 **물리 라우터의 주소**, `pool`은 VM NIC 주소, **`floating`은 라우터 바깥 주소와 유동 IP**다.
  라우터·유동 IP는 `floating`이 있으면 거기서만, 없으면 `pool`에서 고른다. 주소를 직접 줄 때(`fip create --ip`, 라우터
  `external ips`)도 그 범위 안이어야 한다 — 루트 `cluster.admin`만 범위 밖(서브넷 안)의 주소를 고른다(400 "only a cluster
  administrator …"). 물리 망의 다른 장비(DNS·NTP 따위) 주소를 테넌트가 유동 IP로 가로채지 못하게 하려는 것이다(Neutron도 고른
  유동 IP 주소는 관리자만). NIC의 자동 할당은 `floating`을 건너뛴다. 셋은 한 주소 공간이라 한 주소는 NIC·라우터·유동 IP 가운데
  하나만 갖는다(409 `ip_in_use` "… by a router or floating IP").
- **DHCP는 기본 끔**(`dhcp=on`으로 켬). 물리 망에 DHCP 서버가 있으면 그것도 VM에 답하고, VM이 다른 주소를 받으면 포트 보안이
  막는다 — 그 VLAN에 다른 DHCP가 없을 때만 켠다. 켜면 기본 경로(`router` = 서브넷 게이트웨이)도 준다. MTU 기본은 **1500**
  (1280~9000, 물리 망에 맞춘다).
- **VM을 곧바로 붙이기.** `--nic ext`처럼 붙이면 VM이 물리 망에 그대로 선다(주소는 `pool`에서, `network.assign` 권한). `ip=`로
  고르는 주소도 **`pool` 안**(유동 IP 범위 밖)이어야 한다 — 루트 `cluster.admin`만 그 밖(서브넷 안)을 고른다(400 "only a cluster
  administrator …"). 공급자 네트워크에서는 IPAM 주소가 포트 보안의 주소라, 아니면 유동 IP를 만들라고 `network.assign`을 받은
  테넌트가 물리 망의 다른 장비(DNS·게이트웨이) 주소를 NIC 주소로 잡아 가로챌 수 있다(Neutron도 고정 IP 고르기는 관리자만).
  이미 가진 주소와 오버레이 SDN 네트워크(계획 65)는 그대로다. VM은 physnet이 준비된 노드에서만 돈다. 라이브 마이그레이션 동안(두 chassis 바인딩) OVN이 터널을 쓰므로 그 몇 초 동안 1442바이트보다
  큰 패킷은 버려진다.
- **IPv6와 물리 라우터의 RA.** 공급자 IPv6 서브넷의 NIC는 cloud-init에 고정 주소(`static6`, 물리 라우터 게이트웨이)와 함께
  **`accept-ra: false`**를 받는다. 물리 라우터가 A 플래그 RA를 보내면 게스트가 SLAAC 주소를 하나 더 만들고, 그 주소로 나가는
  패킷은 포트 보안(IPAM 주소만)이 막아 IPv6가 가끔 끊기기 때문이다(오버레이는 Orbivisor 라우터만 RA를 보내 이런 일이 없다).
  cloud-init을 쓰지 않는 게스트는 그 NIC의 SLAAC를 끄거나, 물리 라우터가 SLAAC를 광고하는 망이면 서브넷에 `ipv6-mode=slaac`를
  줘 IPAM 주소를 게스트가 만드는 EUI-64와 같게 한다.
- **지우기.** 라우터의 바깥이거나 유동 IP가 있으면 409 `network_in_use`(읽을 수 있는 것은 이름, 나머지는 "N router(s) you
  cannot see"처럼 수만). 라우터·유동 IP가 쓰는 서브넷 빼기는 409 `subnet_in_use`. 지운 네트워크 이름을 라우터·유동 IP가 아직
  가리키면(지우기와 라우터 만들기가 겹침) 그 이름으로 새 네트워크를 만들 수 없다(409 `network_in_use` — 남의 라우터가 새
  네트워크의 기본 경로가 되지 않게). 그 가리킴을 먼저 지운다.

### 라우터와 경로

라우터·유동 IP·부하 분산기를 바꾸거나 지우기 전에 끊길 통신을 볼 수 있다: [저장하기 전에 미리 보기](flows.md#저장하기-전에-미리-보기).

라우터는 오버레이 SDN 네트워크들을 잇고, 바깥(공급자 네트워크)이 있으면 그리로 나간다. OVN 분산 라우터(`Logical_Router`)라서
**같은 라우터의 네트워크 사이 트래픽(동서)은 보낸 VM의 노드에서 라우팅돼** 받는 VM의 노드로 곧장 간다 — 게이트웨이 노드를
지나지 않는다(여러 노드 시험에서 게이트웨이 노드의 Geneve 캡처 0개).

```bash
orbivisorctl network create t1 --sdn --subnet 10.10.0.0/24 --folder /teamA
orbivisorctl network create t2 --sdn --subnet 10.20.0.0/24 --subnet fd00:20::/64,ipv6-mode=slaac --folder /teamA
orbivisorctl router create r1 --external ext --interface t1 --interface t2 --folder /teamA
# router r1 created (external 203.0.113.100, 2001:db8:0:1::2)
orbivisorctl router route add r1 192.168.50.0/24 10.10.0.254      # 정적 경로(다음 홉은 붙은 서브넷 안)
orbivisorctl router route remove r1 192.168.50.0/24
orbivisorctl router interface remove r1 t2
orbivisorctl router detach t2                                     # 내 네트워크를 남의 라우터에서 떼기(네트워크의 network.config)
orbivisorctl router external set r1 ext,snat=off                  # 같은 네트워크면 바깥 주소는 그대로
orbivisorctl router external set r1 ext,ip=203.0.113.150          # 바깥 주소를 직접
orbivisorctl router external clear r1
orbivisorctl router list
# NAME  EXTERNAL            SNAT  INTERFACES  GATEWAY
# r1    ext 203.0.113.100   on    t1,t2       n2
orbivisorctl router get r1
# router r1
# interfaces: t1, t2
# external: ext 203.0.113.100, 2001:db8:0:1::2 (snat on)
#
# NODE  PRIORITY  NODE-PRIORITY  ACTIVE
# n2    32767     200            yes
# n3    32766     100            -
#
# routes the physical router needs (no NAT):
#   fd00:20::/64 via 2001:db8:0:1::2
orbivisorctl router delete r1                                     # 인터페이스가 없어야 한다(409 router_in_use)
```

웹은 **인프라 › 네트워크 › 라우터·유동 IP › 라우터**(`/routers`) 보기다. "라우터 생성" 작성기 서랍([바깥 네트워크](없으면 창 안 공급자 망 빠른 카드)·[이을 네트워크] — 만든 뒤 "열기")와, 이름을 누르면
여는 서랍: 인터페이스 더하기·빼기(붙일 수 있는 네트워크만 보임), 바깥 네트워크와 SNAT 바꾸기, 정적 경로 표, 게이트웨이 표
(노드·노드 우선순위·순위·주인), "게이트웨이 노드 없음" 경고 띠, 물리 라우터에 둘 IPv6 경로.

- **인터페이스.** 서브넷이 있는 오버레이 SDN 네트워크(공급자 아님)만 붙는다. 그 네트워크 서브넷의 **게이트웨이 주소가 라우터
  포트의 주소**가 되므로 한 네트워크는 라우터 하나에만 붙는다(409 `network_in_use` — 읽을 수 없는 라우터면 "a router you cannot
  see"). 네트워크 주인(그 네트워크의 `network.config`)은 라우터를 읽을 수 없어도 `orbivisorctl router detach NET`(`DELETE
  /api/v1/networks/{name}/router`)으로 뗀다 — 다른 폴더의 라우터에 이어 준 뒤 권한을 거뒀을 때 되찾는 길이다(그 길로 라우팅되는
  유동 IP가 있으면 409 `fip_in_use`). 한 라우터의 인터페이스·바깥 서브넷끼리
  CIDR이 겹치면 400이다(폴더가 다른 네트워크는 같은 CIDR을 써도 되지만 같은 라우터에는 못 붙는다). 인터페이스 16개까지.
  인터페이스인 네트워크에 다른 인터페이스와 겹치는 서브넷을 더하면 400 `invalid_subnet`.
- **바깥(external).** 공급자 네트워크 하나. 바깥 주소는 체계마다 하나이고 주지 않으면 서버가 `floating`(없으면 `pool`)에서
  고른다. 바깥이 있으면 **기본 경로**(`0.0.0.0/0`·`::/0`)가 그 서브넷 게이트웨이로 저절로 생기고 사용자 경로로 기본 경로를 줄
  수 없다(400).
- **정적 경로.** 64개까지, 목적지와 다음 홉은 같은 체계, 다음 홉은 붙은 서브넷 안, 같은 목적지 두 번은 400(ECMP 없음). 가장
  긴 접두사가 이긴다.
- **기본 경로를 게스트에.** 라우터에 붙은 네트워크의 DHCP가 `router` 옵션(= 서브넷 게이트웨이)을 준다. 이미 켜진 게스트는 임대
  갱신 때(최대 12시간 — 임대 86400초의 절반) 받는다 — 곧바로 원하면 게스트에서 DHCP를 다시 받는다. DHCP를 끈 서브넷의 고정
  주소 게스트는 cloud-init에 게이트웨이가 적히지만 instance-id가 NIC 주소로만 정해지므로 **이미 부팅한 게스트는 다시 적용하지
  않는다** — 게스트에서 기본 경로를 직접 더하거나 새로 만든 VM부터 받는다. VM이 라우터 있는 네트워크에 SDN NIC를 둘 이상
  가지면 기본 경로가 둘이 된다(Neutron과 같은 한계).
- **MTU.** 라우터 포트는 네트워크 MTU를 `gateway_mtu`로 갖는다. 바깥에서 들어오는 큰 패킷은 [MTU](#mtu-바깥에서-들어오는-큰-패킷)를 본다.
- **권한·테넌트.** 라우터는 네트워크 폴더에 산다(아래 [폴더 권한과 할당량](#폴더-권한과-할당량)). 라우터 하나에 바깥은
  하나이고 라우터끼리 잇기는 없다.
- **API.** `GET|POST /api/v1/routers`, `GET|PATCH|DELETE /api/v1/routers/{name}`. 만들기는 `{"name": "r1", "spec":
  {"external": {"network": "ext", "snat": true}, "interfaces": [{"network": "t1"}], "routes": [{"destination": "192.168.50.0/24",
  "nexthop": "10.10.0.254"}], "folder": "<id>"}}`, `PATCH`는 보낸 칸만(`description`·`external`(null은 지우기)·`interfaces`·
  `routes` — 목록은 통째로, `If-Match`). 경로나 바깥을 바꾸는 `PATCH`는 **모든 인터페이스 네트워크의 `network.config`**가
  있어야 한다(경로·바깥은 그 네트워크들 모두의 길이다). 바깥 주소는 `external`을 보낸 `PATCH`만 채운다(설명만 바꾸는 `PATCH`가
  바깥 네트워크에 새로 생긴 체계의 주소를 받지 않는다). 읽기는 보기(`gateways` — 후보마다 `online`(노드가 살아 있음) —
  `gateway_error`·`hosting`·`live_error`·`upstream_routes`)이고
  `?live=false`면 OVN을 읽지 않는다. 지금 주인(`hosting`·`active`)은 OVN NB의 게이트웨이 포트 칸 셋만 읽는다(라우터 하나면 그
  포트 하나). 루트 `cluster.read`가 없는 사용자(폴더 테넌트)에게는 게이트웨이 노드 이름(`gateways[].node`·`hosting`)이 빈 글이다
  — 순위·우선순위·주인 표시는 보인다. `If-Match` 없이 지워도 읽은 리비전으로 지워, 그사이 인터페이스가 더해졌으면 지우지 않는다.

### 라우터 정책과 서비스 체이닝

라우터 정책(계획 139-3)은 "이 네트워크에서 들어온, 이런 주소·프로토콜의 트래픽은 저 VNF로 돌려라(또는 버려라·그대로 보내라)"를
라우터에 적는다. 경로는 받는 주소만 보지만 정책은 **들어온 네트워크·보낸 주소·받는 주소·프로토콜·받는 포트**를 함께 본다. OVN
`Logical_Router_Policy`를 그대로 쓰고(Neutron·NSX의 정책 경로와 같은 쓰임), 경로보다 먼저 본다.

```bash
orbivisorctl router policy add r1 --priority 100 --from t1 --destination 0.0.0.0/0 --reroute 10.30.0.5
orbivisorctl router policy add r1 --priority 50 --protocol tcp --ports 23 --drop --description "텔넷 막기"
orbivisorctl router policy add r1 --priority 40 --source 10.10.0.0/24 --destination 10.20.0.0/24 --allow
orbivisorctl router policy remove r1 50
orbivisorctl router get r1
# ...
# PRIORITY  FROM  SOURCE        DESTINATION   PROTOCOL  ACTION
# 100       t1    -             0.0.0.0/0     -         reroute 10.30.0.5
# 40        -     10.10.0.0/24  10.20.0.0/24  -         allow
```

- **칸.** 우선순위 1~32767(클수록 먼저, 라우터 안에서 겹치지 않음), 들어온 네트워크(`--from` — 이 라우터의 인터페이스만), 보낸
  주소·받는 주소(CIDR), 프로토콜 `tcp`·`udp`·`icmp`(icmp는 주소 체계를 따라 ICMP·ICMPv6), 받는 포트(`80`·`80-443`, tcp·udp만),
  동작(`--reroute IP` 다른 다음 홉으로 돌림 · `--drop` 버림 · `--allow` 그대로 보냄 — 낮은 정책을 건너뜀), 설명 200자. 조건이 하나도
  없으면 400이다(모든 트래픽을 잡는 정책은 실수이기 쉽다 — 정말 모두면 `--destination 0.0.0.0/0`). 라우터 하나에 64개까지.
- **다음 홉.** 정적 경로와 같다: 붙은 서브넷 안의 주소(보통 VNF VM의 NIC 주소), 보낸·받는 주소와 같은 체계. VNF VM은 남의 주소를
  보내고 받으므로 그 NIC에 허용 주소(계획 139-2)를 준다.
- **조건식은 쓰지 않는다.** 서버가 칸에서 OVN `match`를 만든다. 예: `inport == "opl-lrp-<t1 id>" && ip4 && tcp && tcp.dst >= 80 &&
  tcp.dst <= 443`(접두사 0인 주소는 그 체계 전체 `ip4`로).
- **웹.** 라우터 서랍의 **정책** 표(우선순위 순 — 조건·동작·설명, 빼기)와 "정책 추가" 폼.
- **API.** `RouterSpec.policies`(목록) — 만들기와 `PATCH /api/v1/routers/{name}`의 `policies`(목록 통째로, `If-Match`). 한 정책은
  `{"priority": 100, "from_network": "t1", "destination": "0.0.0.0/0", "protocol": "tcp", "ports": "80-443", "action": {"type":
  "reroute", "nexthop": "10.30.0.5"}, "description": "..."}`이고 동작은 `{"type": "drop"}`·`{"type": "allow"}`도 된다. 정책이 든
  요청은 모든 노드가 기능 `router-policies`를 알려야 한다(아니면 409 `cluster_upgrading`). 다음 홉은 NB `Logical_Router_Policy`의
  `nexthops` 열(OVN 20.06부터)에 쓴다 — 지원하는 배포판(Debian 13, Rocky·Alma 소스 빌드)의 OVN은 모두 그 뒤다.

**체이닝(방화벽 → IDS).** "체인" 리소스는 따로 없다. 정책을 **수신 네트워크**로 이어 건다. t1의 VM이 바깥으로 나가는 트래픽을
방화벽 VNF(svc1 망의 10.30.0.5)에, 방화벽을 나온 것을 IDS VNF(svc2 망의 10.40.0.5)에 지나게 하려면:

```text
 t1 VM ──▶ r1 ──(정책 100: from t1 → 10.30.0.5)──▶ 방화벽 VNF (svc1)
                                                     │ 걸러 r1로 돌려보냄
 r1 ◀────────────────────────────────────────────────┘
 r1 ──(정책 90: from svc1 → 10.40.0.5)──▶ IDS VNF (svc2)
                                             │ 살펴 r1로 돌려보냄
 r1 ◀────────────────────────────────────────┘
 r1 ──(svc2에서 온 것: 정책 없음, 보통 경로)──▶ 바깥(ext)
```

```bash
orbivisorctl router create r1 --external ext --interface t1 --interface svc1 --interface svc2
orbivisorctl router policy add r1 --priority 100 --from t1 --destination 0.0.0.0/0 --reroute 10.30.0.5 --description 방화벽
orbivisorctl router policy add r1 --priority 90 --from svc1 --destination 0.0.0.0/0 --reroute 10.40.0.5 --description IDS
```

VNF는 받은 패킷을 걸러 자기 기본 경로(그 망의 라우터 주소)로 돌려보내기만 하면 된다. 안쪽 네트워크끼리(동서) 트래픽을 체인에서
빼려면 그 목적지를 `--allow`로 더 높은 우선순위에 둔다. 정책은 한 방향이다: 바깥에서 돌아오는 응답은 VNF를 거치지 않는다.
체인의 돌리기 정책에는 늘 `--from`을 준다 — `--from` 없이 주소로만 고른 돌리기는 VNF가 라우터로 돌려보낸 패킷도 다시 잡아 그
VNF로 돌려 고리가 된다.

**보안.** 정책은 그 라우터를 지나는 트래픽만 바꾼다(들어온 네트워크는 그 라우터의 인터페이스만). 권한은 라우터 편집과 같고, 정책을
바꾸면 경로처럼 **그 라우터의 모든 인터페이스 네트워크의 `network.config`**가 있어야 한다. 사용자 글은 OVN에 들어가지 않는다(주소·
포트는 숫자로 검사한 값, 포트 이름은 서버가 정함). 정책 바꾸기는 감사에 `router policies r1 (N)`으로 남는다. 네트워크 주인이
`router detach`로 자기 네트워크를 떼면 그 네트워크에서 들어온 것을 고르던 정책도 함께 빠진다.

### 라우터의 BGP

라우터가 물리 라우터와 BGP로 직접 이야기해 자기 뒤의 주소를 알리고 외부 경로를 받는다. 물리 라우터에 정적 경로를 손으로 넣지 않아도 된다.

```sh
orbivisorctl router bgp set edge --asn 65010 \
  --neighbor 203.0.113.1,asn=65000,password-file=/root/tor1.pw --neighbor 203.0.113.2,asn=65000 \
  --advertise-subnet 10.10.0.0/24 --accept 0.0.0.0/0
orbivisorctl router bgp show edge      # 게이트웨이 노드, 이웃마다의 세션, 알리는 접두사
orbivisorctl router bgp clear edge
```

웹에서는 네트워크 › 라우터의 라우터 상세에 있다. 물리 라우터에 넣을 설정의 예도 거기서 복사한다.

- **준비**: 모든 노드에 `frr`. RPM은 권장 의존으로 함께 깐다. Debian·Ubuntu에서는 직접 깔고, 패키지가 저절로 켜는 단위를
  `systemctl disable --now frr`로 끈다. 노드에서 관리자의 `frr.service`가 돌고 있으면 BGP를 시작하지 않고 까닭을
  보인다. Orbivisor는 따로 띄운 자기 FRR만 관리한다.
- **이웃**: 외부 서브넷 안의 물리 라우터 1~4개. 세션은 **라우터의 외부 주소**로 맺으므로 물리 라우터에는 노드가 아니라 그 주소를 적는다. BFD는
  기본으로 켜져 있고, 물리 라우터가 지원하지 않으면 `bfd=off`로 끈다.
- **알리는 것**: 이 라우터의 유동 IP와 부하 분산 주소(기본), 고른 내부 서브넷(외부 네트워크의 SNAT를 끈 라우터만). 정적 경로와 받은
  경로는 알리지 않는다. 내부 서브넷은 관리자가 적은 접두사만 알리므로, 네트워크의 서브넷을 바꾸면 새 서브넷은 관리자가 추가할 때까지 알리지
  않는다.
- **받는 것**: `--accept`의 접두사와 그 안의 더 좁은 경로뿐이고 기본은 아무것도 받지 않는다. `0.0.0.0/0`은 기본 경로 하나만 뜻하며, 넣으면 외부
  서브넷의 게이트웨이 대신 받은 경로를 쓴다. 이 라우터의 서브넷과 알리는 주소에 겹치는 경로는 받지 않는다. 이웃 하나가 경로를 1,000개 넘게
  보내면 세션을 내리고 10분 뒤 다시 맺는다.
- **게이트웨이가 다른 노드로 넘어가면** 새 노드가 같은 주소로 세션을 다시 맺는다. 그동안 물리 라우터가 경로를 지우지 않게 하려면 물리 라우터에서도
  graceful restart를 켠다. 받은 경로로 나가는 통신은 새 세션이 맺힐 때까지 몇 초 끊긴다.
- BGP를 켠 라우터의 유동 IP 통신은 모두 게이트웨이 노드를 거친다.
- 비밀번호(TCP MD5)는 사칭을 어렵게 할 뿐 암호화가 아니다. 저장할 때 봉인하고 응답·감사 로그에는 가린다. CLI는 명령줄로 받지 않고
  `password-env`나 `password-file`로만 받는다.

세션이 1분 넘게 끊기면 경보 `router_bgp_down`이 게이트웨이 노드에 울린다. BGP를 설정·수정·비활성화하려면 물리망의 경로를 바꾸므로 루트의
`cluster.admin`이 필요하다. BGP를 켠 라우터의 외부 네트워크를 바꿀 때도 그렇다. 라우터의 다른 칸은 전처럼 `network.config`로 바꾼다.

### 게이트웨이 HA

라우터의 바깥 포트(OVN 분산 게이트웨이 포트)는 **한 번에 한 게이트웨이 노드**에 있다. SNAT, 중앙 유동 IP, 물리 망에 대한 ARP
답이 그 노드에서 나간다. 그 노드가 죽으면 OVN이 BFD로 알아채고 다음 노드로 넘긴다(`HA_Chassis_Group`).

- **후보.** `node sdn --gateway`를 준 노드 가운데 **유지보수가 아니고 바깥 네트워크의 physnet이 준비된** 노드. 노드가 살아
  있는지는 OVN이 BFD로 고르므로 후보 조건이 아니다.
- **죽은 노드 빼기(계획 186).** OVN은 살아 있는 터널이 하나도 없는 노드를 고립된 것으로 보고 게이트웨이를 넘기지 않는다. 노드가 둘인
  클러스터에서는 늘 그렇다. 그래서 노드가 오프라인이고(10초) 온라인인 다른 후보가 모두 그 노드와의 터널도 끊겼다고 알리면 리더가 그
  노드를 후보에서 뺀다. 돌아오면 다시 넣는다. orbivisord만 멈춘 노드는 터널이 살아 있으므로 빼지 않는다. 모든 노드가 기능
  `sdn-failover`를 알아야 한다. 죽은 노드에 하나뿐인 OVN 중앙이 있었으면 자동 관리자가 중앙을 먼저 다시 세운다([자동
  관리](#자동-관리-계획-92)의 "죽은 하나뿐인 중앙"). 자동 관리가 꺼져 있으면 그 노드가 돌아올 때까지 바깥 통신이 끊긴다.
- **순위.** 관리자 우선순위가 높은 순, 같은 우선순위 안에서는 라우터·노드의 해시(HRW) 순으로 앞 **5개**를 라우터마다 고른다
  (`HA_Chassis.priority` 32767, 32766, …). 같은 우선순위의 게이트웨이 노드에 라우터들이 고르게 나뉘고, 노드를 더하거나 빼도
  그 노드가 이기거나 지던 라우터만 움직인다. 관리자 우선순위는 "이 노드를 먼저"의 손잡이다(바깥 회선이 좋은 노드 200, 나머지
  100 따위). `router get`·웹 라우터 서랍의 게이트웨이 표가 순위와 지금 주인(`ACTIVE`, OVN의 `hosting-chassis`)을 보인다. 웹
  라우터 목록의 **"1순위 게이트웨이"** 칸은 OVN을 읽지 않고 순위가 가장 높은 후보(또는 "게이트웨이 노드 없음")와 "지금 활성
  노드는 라우터를 열어 봅니다" 줄을 보인다. 그 노드가 꺼져 있으면(`gateways[].online` 거짓) "중단 — 대기 노드가 인계" 칩이
  붙는다(OVN이 다음 살아 있는 후보로 넘겼다). 서랍의 표도 노드마다 같은 칩을 달고, OVN을 읽지 못했으면 활성 칸이 "?"(모름)다.
- **후보가 없으면** 바깥 포트를 꺼 둔다(물리 망에 라우터가 보이지 않음, SNAT·유동 IP 없음). 동서 라우팅은 그대로 된다.
  `router get`이 "warning: no gateway node has physnet ext ready; the external gateway is off", 웹이 "게이트웨이 노드 없음" 띠를
  보이고 유동 IP는 `unrouted`다.
- **넘김 시간**(여러 노드 시험 — 한 러너의 컨테이너 셋, OVN 24.03, BFD 기본값):

| 일 | 주인이 바뀜 | SNAT ping이 다시 닿음 |
|---|---|---|
| 게이트웨이 노드의 `systemctl stop ovn-controller`(점잖은 멈춤) | 0.11~0.16초 | 0.15~0.2초 |
| `kill -9` ovs-vswitchd·ovn-controller(BFD가 끊김) | 2.8~3.1초 | 4.1~4.4초 |
| 노드 통째로 죽음(`docker kill` — Orbivisor 투표 멤버·OVN 중앙·게이트웨이 주인이 함께) | 3.1초 | 3.1초 |
| 되돌아감(높은 노드가 돌아옴) | 1.1~1.9초 | 2.4~3.1초 |

  실제 하드웨어 장애(전원·링크)는 BFD 감지 시간이 비슷하리라 보지만 재지 않았다. 점잖은 멈춤은 ovn-controller가 바인딩을 놓아
  BFD를 기다리지 않는다. CI(`sdn-multinode`)는 바쁜 러너에서 거짓 실패가 없게 넘김 상한을 60초로 넉넉히 두고 잰 값을 로그
  (`PROBE`)에 남긴다.
- **맺은 SNAT 연결은 끊긴다.** conntrack은 노드마다라 새 게이트웨이로 옮겨지지 않는다 — 넘김 뒤 새로 맺는다(Neutron L3 HA·NSX
  액티브·스탠바이와 같다). 넘긴 노드가 GARP로 물리 망에 알린다.
- **되돌아감은 늘 일어난다.** 우선순위가 높은 노드가 돌아오면 OVN이 곧바로 다시 그쪽으로 넘긴다(두 번째 짧은 끊김). OVN에
  되돌아감 막기가 없으므로 Orbivisor도 두지 않는다. 고친 노드를 돌려놓을 때는 **유지보수로 둔 채 켜서 확인한 뒤** 원하는
  시각에 유지보수를 푼다(그때 넘어간다).
- **유지보수·비우기.** 유지보수를 켜면(`node drain` 포함) 그 노드가 후보에서 빠져 그 노드가 주인인 라우터가 다음 후보로 넘어간다
  — 계획된 넘김. 노드를 지우면 다음 동기화에서 그 노드의 `HA_Chassis`가 빠진다.

### SNAT와 유동 IP

**SNAT.** 바깥이 있는 라우터는 기본으로 인터페이스 네트워크의 **IPv4 서브넷마다** 보낸 주소를 라우터 바깥 IPv4 주소로 바꾼다
(OVN `snat`, 게이트웨이 노드에서 — 여러 노드 시험에서 SNAT 패킷은 주인 게이트웨이의 물리 포트로만 나갔다). `snat=off`면
라우팅만 하므로 물리 라우터가 안쪽 CIDR을 라우터 바깥 주소로 보내는 경로를 가져야 한다(`router get`의 "routes the physical
router needs"가 그 줄을 보인다). IPv6에는 NAT가 없다(아래).

**유동 IP**(플로팅 IP)는 공급자 네트워크의 IPv4 주소 하나를 VM NIC 하나에 1:1로 잇는다(OVN `dnat_and_snat`). 밖에서 그 주소로
들어오고, 그 NIC에서 나가는 패킷의 보낸 주소도 그 주소가 된다(라우터의 SNAT보다 앞선다). 리소스라서 VM보다 오래 살고(VM을
바꿔 붙여도 같은 주소) 권한·할당량이 주소에 붙는다.

```bash
orbivisorctl fip create --network ext                           # floating 범위에서. 이름은 주소의 점을 -로
# floating IP 203-0-113-101 created (203.0.113.101)
orbivisorctl fip create --network ext --ip 203.0.113.120 --name web --attach web1:0 --folder /teamA
orbivisorctl fip attach 203-0-113-101 db1:52:54:00:ab:cd:ef      # NIC는 순번(0부터)이나 MAC
orbivisorctl fip list
# NAME           ADDRESS        NETWORK  VM                        STATE
# web            203.0.113.120  ext      web1/52:54:00:12:34:56    distributed n1
# 203-0-113-101  203.0.113.101  ext      db1/52:54:00:ab:cd:ef     centralized
orbivisorctl fip get 203-0-113-101
# …
# centralized: the VM is not running
orbivisorctl fip detach web
orbivisorctl fip delete web                                     # 붙어 있어도 지운다(떼고 지움)
```

웹은 **인프라 › 네트워크 › 라우터·유동 IP › 유동 IP**(`/floating-ips`) 보기다. 목록(주소·붙은 VM 링크·상태 칩), "유동 IP 생성" 빠른 카드(바깥 네트워크 하나면 자동,
주소는 빈 첫 주소 자동·이름은 선택, 곧바로 붙일 곳), 행마다 "연결"(라우팅되는 오버레이 SDN 인터페이스만 고를 수 있고, 못 고르는 것에는 까닭 —
템플릿, 라우터에 없음, IPv4 없음, 다른 유동 IP가 붙음, 권한 없음. 라우팅은 서버가 `GET /routers`의 `routed`로 알려 볼 수 없는
라우터 뒤의 인터페이스도 고를 수 있다)·"분리"·삭제. VM 상세 › 하드웨어의 NIC 표에 "유동 IP" 칸(링크)이 있다
— 붙이기·떼기는 유동 IP 보기에서 한다.

- **붙일 수 있는 NIC.** NIC의 네트워크가 **유동 IP의 네트워크를 바깥으로 가진 라우터의 인터페이스**이고 NIC에 IPv4 주소가 있어야
  한다(아니면 409 `fip_not_routable`과 까닭). NIC 하나에 유동 IP 하나(409 `fip_in_use`), 템플릿에는 못 붙인다. 붙인 유동 IP가
  있는 네트워크를 라우터에서 빼거나 라우터 바깥을 바꾸면 409 `fip_in_use`(먼저 뗀다).
- **상태**(`fip list`의 STATE, 웹의 칩): `unattached`(붙지 않음), `distributed n1`(분산 — 그 노드에서 바로 나감), `centralized`(중앙
  — 게이트웨이 노드가 맡음, 까닭과 함께), `unrouted`(라우팅 안 됨 — 게이트웨이 후보가 없거나 경로가 끊김, 까닭과 함께). 붙은 VM을
  읽을 수 없는 사용자에게는 까닭에 VM 이름 대신 "the target VM"이, 루트 `cluster.read`가 없으면 노드 이름이 빈다.
- **분산과 중앙은 저절로 고른다.** VM이 도는 노드(마이그레이션 중이면 두 노드 모두)가 **바깥 네트워크의 physnet을 준비됨으로
  알리면 분산**이다: NAT를 VM의 노드가 하고 물리 망에 유동 IP의 MAC으로 NIC MAC을 알리므로, 트래픽이 게이트웨이 노드를 지나지
  않는다(게이트웨이 대역폭이 병목이 되지 않고 게이트웨이 넘김에 끊기지 않는다). 아니면(꺼진 VM, physnet이 없는 노드) **중앙**:
  게이트웨이 노드가 NAT를 한다. 그래서
  - 모든 계산 노드에 바깥 망이 닿으면(노드마다 `--physnet`) 유동 IP는 대개 분산이다 — 권하는 모양.
  - 바깥 망이 게이트웨이 노드 몇에만 닿는 클러스터도 유동 IP가 된다(중앙) — Neutron의 전역 스위치
    `enable_distributed_floating_ip`처럼 바깥 망이 없는 계산 노드에서 끊기는 일이 없다.
  - 바뀌는 때는 VM이 노드를 옮길 때와 노드의 physnet이 바뀔 때뿐이다. 여러 노드 시험: 분산 유동 IP 패킷은 VM 노드의 물리
    포트로만, 그 노드의 physnet을 빼면 게이트웨이 노드로(이웃 표의 MAC이 라우터 MAC으로), 다시 넣으면 분산. VM을 c1 → c3로
    라이브 마이그레이션하면 끝난 뒤 **약 8초**(GARP가 물리 브리지의 MAC 표를 고칠 때까지) 지나 c3의 물리 포트로 옮겨 갔다.
- **VM을 지우면** 그 VM을 가리키는 유동 IP가 떨어져(`unattached`) 남는다. 복제·템플릿 배포·복원·가져오기는 새 MAC이라 유동
  IP를 물려받지 않는다. 원격 복제의 받는 클러스터로도 가지 않는다.
- **API.** `GET|POST /api/v1/floating-ips`(`{"name"?: …, "spec": {"network": "ext", "address"?: …, "target"?: {"vm": "<id>",
  "mac": "52:54:…"}, "folder"?: …}}`), `GET|PATCH|DELETE /api/v1/floating-ips/{name}`(`PATCH {"target": {…} | null,
  "description": …}`). 읽기 보기에 `state`와 `vm_name`. 목록은 붙은 VM만 읽는다(유동 IP가 없으면 다른 것을 읽지 않음). 웹 VM
  상세는 유동 IP가 있을 때만 30초마다 다시 읽는다.
- 포트 포워딩(주소 하나의 포트를 여러 VM에)·IPv6 유동 IP는 없다.

### IPv6: SLAAC·DHCPv6·RA

IPv6 서브넷에 `ipv6-mode`를 주면 게스트가 라우터 광고(RA)와 DHCPv6로 주소를 받는다(계획 66). 없으면 계획 65 그대로 cloud-init
고정 주소다.

| `ipv6-mode` | NIC 주소(IPAM) | OVN | cloud-init |
|---|---|---|---|
| `slaac` | **EUI-64**(MAC에서) | RA `slaac` | `ipv6_slaac` |
| `dhcpv6-stateless` | EUI-64 | RA `dhcpv6_stateless` + DHCPv6(DNS만) | `ipv6_dhcpv6-stateless` |
| `dhcpv6-stateful` | 할당 범위에서 | RA `dhcpv6_stateful` + DHCPv6(주소·DNS) | `ipv6_dhcpv6-stateful` |

```bash
orbivisorctl network subnet add t1 fd00:10::/64,ipv6-mode=slaac,dns=fd00::53
orbivisorctl vm create web3 --memory 1024 --disk root --nic t1      # fd00:10::5054:ff:fe…(EUI-64)를 받는다
```

- **RA는 라우터 포트가 보낸다.** 그래서 RA(와 RA를 따르는 cloud-init 항목)는 **라우터에 붙은 네트워크에서만** 나간다. 라우터가
  없으면 DHCPv6 행만 생기고(상태 있음은 게스트가 스스로 물으면 받는다) cloud-init은 고정 주소를 쓴다 — `ipv6-mode`를 줄 수는
  있다. RA는 주기적으로도 나가고 MTU(1280 이상)·첫 IPv6 DNS 서버(OVN은 RDNSS 하나만)를 싣는다. 기본 경로는 라우터 포트의 링크
  로컬 주소다(시험: `default via fe80::… mtu 1442`).
- **SLAAC 계열은 `/64`만, 주소는 EUI-64.** 게스트가 MAC에서 만드는 주소와 같아야 포트 보안을 지나기 때문이다. `ip=`로 다른 주소를
  주면 400. 게스트의 **임시 주소(RFC 4941)와 안정 불투명 주소(RFC 7217)는 포트 보안이 막으므로** 게스트는 EUI-64 주소 만들기를
  써야 한다(Neutron과 같다). Ubuntu 24.04 클라우드 이미지는 cloud-init `ipv6_slaac`로 EUI-64 주소를 쓴다(GitHub `ovn` 작업의 실제
  게스트가 그 주소로 ping6에 답했다). 상태 있는 DHCPv6는 busybox `udhcpc6`로 확인했다.
- **바꾸기.** 그 서브넷의 IPv6 주소를 쓰는 NIC가 있으면 `ipv6-mode` 바꾸기는 409 `subnet_in_use`다(EUI-64와 할당 범위 주소가
  서로 달라 몰래 주소를 바꾸지 않는다). 새 `slaac` 서브넷을 더하면 주소 없는 NIC가 EUI-64 주소를 받는다.
- **NAT66은 없다.** 안쪽 IPv6 접두사는 라우팅만 되므로 물리 라우터가 그 접두사를 라우터 바깥 IPv6 주소로 보내는 정적 경로를
  가져야 한다. 바깥 네트워크에 IPv6 서브넷이 있으면 라우터가 바깥 IPv6 주소를 받고 `::/0`이 바깥 게이트웨이로 간다. `router get`·
  웹 라우터 서랍이 물리 라우터에 둘 줄(`fd00:20::/64 via 2001:db8:0:1::2`)을 보인다. 접두사 위임·BGP 광고는 없다.

### SDN NIC의 보안 그룹

[보안 그룹](#vm-방화벽-보안-그룹)은 SDN NIC에도 건다(계획 66). **같은 그룹 리소스, 같은 뜻**이다: NIC의 그룹 순서 → 그룹 안
순서로 **처음 맞는 규칙**, 맞는 것이 없으면 들어오기 막기·나가기 보내기, `out accept`는 받는 쪽 `in` 검사로 넘김, 늘 허용
(응답·DHCP 응답), 없는 그룹이면 찾은 그룹의 규칙 뒤에서 모두 막기. 그래서 이미 쓰던 그룹(drop 규칙·순서 포함)을 SDN NIC에
그대로 건다. 집행은 노드의 nftables가 아니라 OVN ACL이다.

```bash
orbivisorctl vm create web1 --memory 1024 --disk root --nic t1,sg=web+ssh --start
orbivisorctl vm nic-sg web1 0 web          # 실행 중에도 그룹만 바꾼다(단순 NIC와 같은 규칙)
```

**단순 NIC와 다른 것**(집행하는 곳이 주는 차이뿐):

| | 단순 NIC(nftables, 노드마다) | SDN NIC(OVN ACL) |
|---|---|---|
| 보낸 IP 위조 | 주소(서브넷) 있는 NIC는 막는다(nftables [포트 보안](#포트-보안), 계획 107), 없으면 보낸 MAC만 | **막는다**(포트 보안이 MAC·IP 모두) |
| 규칙에서 허용을 빼면 | 맺은 연결은 conntrack 항목이 끝날 때까지 간다 | **맺은 연결도 끊긴다**(OVN은 요청 방향을 늘 ACL에 다시 비추고, 막히면 그 연결의 응답도 막음) |
| IPv6 이웃 찾기·RA(NS·NA·RS·RA·MLD) | 들어오기는 늘 허용, 나가기는 규칙을 따름 | **양 방향 늘 허용** |
| IP가 아니고 ARP도 아닌 프레임(LLDP, 다른 이더타입) | 들어오기는 막음(기본 막기가 ARP 말고 모두) | **들어오기도 지나감**(OVN 기본 막기는 `ip`만) |
| 노드 요구 | `status.firewall`(nftables), 409 `firewall_unsupported` | chassis면 된다 |
| 적용 | 노드 에이전트(0.5초 모아, 60초마다) | 리더 OvnSync(0.5초 모아, 60초마다) |
| 원격 그룹(계획 89) | 구성원이 아니다(주소 모름) — 가리키는 규칙은 집합(SDN NIC 주소)으로 거른다 | **구성원**(IPAM 주소) — `Address_Set` |
| 기록만·흐름 기록(계획 89) | 기록 줄 `log group 4211`(NFLOG), 카운터 `fl_<tap>` | ACL `log`·`name`·`meter`, 관측 NIC는 따로 된 관측 Port_Group |

- **처음 맞는 규칙을 OVN에서.** OVN ACL은 한 층 안에서 가장 높은 우선순위의 맞는 ACL 하나가 판정하므로, NIC의 **그룹 목록**
  (순서 있음)마다 `Port_Group` 하나를 두고 그 목록의 펼친 규칙을 우선순위 내림차순(32000, 31999, …)으로 그린다. 같은 목록의
  NIC는 같은 Port_Group에 든다(`[web, ssh]`와 `[ssh, web]`은 다른 목록). 그룹을 걸지 않은 SDN NIC는 거르지 않는다.
- **열린 순간이 없다.** 새 목록의 Port_Group과 ACL을 먼저 쓰고, 포트를 넣거나 목록을 바꾸는 트랜잭션은 그 Port_Group이 있는지
  확인한 뒤에만 포트를 넣는다 — Port_Group 쓰기가 실패하면 포트가 생기지 않는다(ACL 없는 포트가 없다). 켜진 VM의 그룹 바꾸기는
  한 트랜잭션이다. GitHub `ovn` 작업에서 목록을 네 번 바꾸는 동안 막혀야 할 연속 탐침은 **232번 중 0번** 붙었고, 같은 그룹을
  건 nftables 이름공간과 OVN 이름공간의 탐침 표가 같았다.
- **라우터를 지나 들어오는 것.** 유동 IP로 들어오는 패킷은 DNAT 뒤 VM 포트의 `in` 규칙이 본다. 라우터·공급자 포트 자체에는
  ACL을 걸 수 없다(OVN).
- **남의 ACL.** 관리자가 `ovn-nbctl`로 만든 Port_Group·ACL(주인 표시 없음)은 두고, 클러스터 전체 칸인 `NB_Global
  options:default_acl_drop`도 건드리지 않는다.
- **업그레이드 먼저.** 모든 노드가 기능 `sdn-routing`을 알려야 SDN NIC에 그룹을 건다(아니면 409 `cluster_upgrading`). 섞인
  클러스터의 복제는 계획 65처럼 SDN NIC의 그룹을 뺀다.

### 부하 분산

부하 분산기(LB, 계획 67)는 VIP 하나로 오는 TCP·UDP 연결을 VM NIC(또는 주소) 여럿에 L4로 나눈다. OVN 내장 `Load_Balancer`라
서비스 VM·에이전트가 없고(Octavia의 OVN 공급자와 같은 자리), 안쪽 트래픽은 **클라이언트 chassis에서 분산**으로 DNAT된다(게이트웨이를
지나지 않음). 건강 검사가 죽은 멤버를 빼고, 라우터 바깥의 유동 IP 범위에서 받은 **외부 VIP**로 물리 망에도 연다.

```bash
orbivisorctl lb create web-lb --network t1 --listener tcp/80 --listener tcp/443 --folder /tenant-a   # VIP는 t1 풀에서
orbivisorctl lb member add web-lb tcp/80 web1             # VM NIC 멤버(NIC 0, 리스너 포트)
orbivisorctl lb member add web-lb tcp/80 web2:1@8080      # NIC 1의 8080으로(VM 멤버의 포트는 @ — MAC에 :가 있다)
orbivisorctl lb member add web-lb tcp/80 10.20.0.30:80    # 주소 멤버(라우터 인터페이스 서브넷 안)
orbivisorctl lb health set web-lb tcp/80 --interval 5 --timeout 3 --rise 2 --fall 3   # 주지 않은 값은 기본 5초·3초·2·3
orbivisorctl lb external set web-lb ext                   # 바깥 VIP(ext의 유동 IP 범위에서, ip=A로 고름)
orbivisorctl lb get web-lb
# load balancer web-lb
# vip: 10.10.0.50 on t1
# external: 203.0.113.130 on ext
#
# LISTENER  MEMBER     ADDRESS     PORT  HEALTH   WARNING
# tcp/80    web1       10.10.0.11  80    online   -
# tcp/80    web2:1     10.20.0.12  8080  offline  -
# tcp/80    10.20.0.30 10.20.0.30  80    unchecked -
orbivisorctl lb list                                      # NAME NETWORK VIP EXTERNAL LISTENERS MEMBERS
```

- **VIP 네트워크.** 서브넷(IPv4)이 있는 오버레이 SDN 네트워크이고 **어떤 라우터의 인터페이스**여야 한다(아니면 400
  `lb_network_not_routed`). LB는 그 라우터와 라우터의 모든 인터페이스 스위치에 붙는다 — 라우터가 VIP의 ARP에 답해 **같은 서브넷
  클라이언트도 VIP에 닿고**(GitHub `ovn` 작업: 같은 서브넷·다른 서브넷 클라이언트 모두 두 멤버가 16·14로 나눔, 바깥을 뗀 라우터도
  같음), 다른 인터페이스 네트워크의 클라이언트는 자기 스위치에서 DNAT한다. VIP는 직접 주면 그 서브넷의 NIC 범위(풀) 안이어야 하고,
  없으면 풀에서 받는다. VIP 네트워크는 바꿀 수 없다(새로 만든다). LB가 VIP를 둔 네트워크를 라우터에서 떼거나, 바깥 VIP가 쓰는
  라우터 바깥을 바꾸면 409 `lb_in_use`.
- **리스너와 멤버.** 화면에서는 리스너마다 옆에 **대상 VM** 칸이 따로 있다(CLI·API의 멤버). 리스너는 `tcp|udp/포트` 1~16개, 리스너마다 멤버 64개까지. NIC 멤버는 그 NIC의 네트워크가 VIP 네트워크이거나
  **같은 라우터의 다른 인터페이스**이고 IPv4가 있어야 한다(아니면 400 `lb_member_unreachable`과 까닭). 붙은 뒤 깨지면(NIC를 빼거나
  VM을 지움) 멤버는 스펙에 남고 흐름에서만 빠져 `missing`(까닭)으로 보인다 — 몰래 스펙을 바꾸지 않는다(Octavia의 `ERROR`와 같다).
  멤버가 하나도 남지 않은 리스너는 연결을 바로 거절한다(RST·ICMP — 조용히 버리지 않음).
- **나누기와 출발지 고정.** OVN 기본(`dp_hash`, 5튜플 해시)이다. `--affinity SECS`(1~65535)면 같은 클라이언트 주소를 그 시간 동안
  같은 멤버로 보낸다(시험: 60초면 10번 모두 같은 멤버).
- **건강 검사.** 리스너마다 켠다(NIC 멤버만 — 주소 멤버는 `unchecked`). OVN 서비스 모니터가 멤버의 chassis에서 검사하고, `fall`번
  실패하면 그 멤버를 **새 연결**에서 뺀다(맺은 연결은 conntrack에 남아 그 멤버로 가다 끊긴다), `rise`번 되면 다시 넣는다. 기본값이면
  죽은 멤버를 약 15초 안에 뺀다. 잰 값: 간격 2초·`fall` 2로 노드 하나에서 3.6~3.7초, 여러 chassis(멤버 c1·c3, 클라이언트 c2)에서
  4.4초 뒤 남은 멤버만 답했고, 되살리면 2초에 `online`, 둘 다 죽으면 곧바로 `refused`. **UDP 검사는 약하다** — "ICMP 포트 닿지 않음이
  오지 않으면 online"이라 듣지 않는 서비스도 살아 보일 수 있다. 검사는 **IPv4만**이다(VIP도 IPv4만).
- **검사 출발 주소와 보안 그룹.** 검사는 LB와 멤버 네트워크마다 IPAM에서 잡은 주소(`monitors` — `network ips`의 `lb-monitor` 행)에서
  온다. 멤버 NIC에 보안 그룹이 있으면 그 주소에서 멤버 포트로 오는 것과 클라이언트를 받아야 한다(Octavia와 같다). API는 만들기·바꾸기
  때 멤버 NIC의 그룹이 검사·클라이언트를 막는지 셈해 경고 헤더와 `lb get`의 WARNING을 단다(막지는 않음 — 일부러 닫아 둘 수 있다).
  클라이언트 NIC의 `out` 규칙은 DNAT **앞**(목적지 = VIP), 멤버 NIC의 `in` 규칙은 DNAT **뒤**(목적지 = 멤버, 출발지 = 클라이언트)를 본다.
  멤버 NIC를 같은 라우터의 다른 인터페이스 네트워크로 옮기면(`PUT /vms`, 꺼진 VM) 그 LB의 검사 출발 주소를 다시 고른다 — 새 네트워크에
  주소를 잡고 쓰지 않게 된 네트워크의 것은 놓는다(전에는 옮긴 멤버가 검사 없이 늘 건강하게 보였다).
- **바깥 VIP.** VIP 네트워크 라우터의 바깥이 그 공급자 네트워크여야 하고, 주소는 유동 IP 범위에서 온다(범위 밖은 루트
  `cluster.admin`). 물리 망 → 게이트웨이 chassis에서 DNAT → 분산 라우팅으로 멤버. **SNAT가 없어 멤버는 바깥 클라이언트 주소를 그대로
  본다.** 게이트웨이가 넘어가면 새 게이트웨이가 바깥 VIP도 GARP로 알린다 — 여러 노드 시험에서 게이트웨이 주인이 0.25초에 바뀌고 물리 쪽
  ARP 캐시를 그대로 둔 채 1.3초에 다시 닿았다. 게이트웨이 후보가 없으면 `external_state: unrouted`(까닭)이고 경보
  `sdn_gateway_unavailable`이 뜬다. 바깥 VIP는 폴더 할당량 `floating_ips`를 하나 쓴다.
- **자동 확장.** 멤버 VM이 바쁘면 고른 VM을 복제해 붙이고, 한가하면 그 복제만 떼고 지운다 — [자동 확장](#자동-확장).
- **다른 기능과.** 같은 멤버 NIC에 유동 IP를 붙여도 된다. 멤버 VM이 라이브 마이그레이션하면 검사 chassis가 따라간다. LB는 VM 복제·
  템플릿·원격 복제를 따라가지 않는다(멤버는 MAC으로 가리키고 복제본은 새 MAC). 호스트·경로로 나누는 HTTP 규칙은 [프록시로 나누기](#프록시로-나누기)에
  있고, 그 방식의 리스너는 TLS도 푼다.
- **API.** `GET|POST /api/v1/load-balancers`, `GET|PATCH|DELETE /api/v1/load-balancers/{key}`(`PATCH`는 보낸 칸만, `listeners`는 통째로,
  `If-Match`). 보기 `LoadBalancerView`는 리소스에 `vip_state`·`external_state`(`ready | unrouted {reason}`)와 멤버마다 `address`·`health`
  (`online|offline|error|unchecked|missing`)·`warning`, `live_error`를 더한다(`?live=false`면 OVN을 읽지 않음). 감사 `lb create web-lb …`.
  웹 목록은 `?live=false`(OVN을 읽지 않음)를 watch 사건마다 다시 읽고, 멤버 건강만 `live`로 30초마다 따로 읽어 얹는다. 한 멤버의 경고가
  여럿이면(`; `로 이음) 하나씩 번역해 보인다. 부른 사람이 읽을 수 없는 VM의 멤버는 보기에서 VM id·MAC·주소 없이 건강만 나오고, 웹은
  "볼 수 없는 VM"으로 보인다. 웹 고치기(만들기와 같은 작성기 — 바꾼 칸만 `PATCH`)는 바깥 VIP나 주소를 바꿨을 때만 `external`을 보낸다 — 라우터의 외부
  네트워크를 볼 수 없어도 있는 바깥 VIP가 그대로 남는다. 라우터를 읽을 수 없으면 멤버 후보 NIC를 라우터에 붙은 모든 오버레이
  네트워크에서 내놓고, 닿지 않는 것은 서버(400 `lb_member_unreachable`)가 가린다.

#### 자동 확장

멤버 VM들이 바쁘면 고른 멤버 VM을 [복제](vms.md#vm-복제)해 붙이고, 한가해지면 **그렇게 만든 복제만** 떼고 지운다(계획 156). 처음부터 있던
VM은 끄거나 지우지 않는다. 화면은 부하 분산기 만들기의 **자동 확장** 칸이고(복제할 VM은 고른
대상 VM 중 하나), 만든 뒤에는 서랍의 같은 이름 칸이다.

```bash
orbivisorctl lb autoscale set web-lb --source web1        # 기본: CPU 90% 이상 5분 → 1대 늘림, 50% 이하 10분 → 1대 줄임, 최대 3대
orbivisorctl lb autoscale set web-lb --max 5 --out-cpu 80 --out-memory 85 --out-minutes 5 --in-percent 40 --in-minutes 10
orbivisorctl lb autoscale set web-lb --pause              # 만든 복제는 그대로 쓰고 움직이지 않음(--resume으로 다시)
orbivisorctl lb autoscale set web-lb --max 0              # 복제를 하나씩 모두 지움
orbivisorctl lb autoscale clear web-lb                    # 없앰 — 복제는 보통 VM과 멤버로 남음
orbivisorctl lb get web-lb                                # 설정, 복제마다의 단계, 마지막 문제
```

- **판단.** 켜져 있는 멤버 VM들의 **평균**(최근 60초)을 10초마다 본다. 늘리기는 켠 조건(CPU·메모리) 가운데 **하나라도** 문턱 이상으로
  이어질 때, 줄이기는 **모두** 문턱 이하로 이어질 때다. 하나 줄인 뒤의 평균이 늘리기 문턱에 닿을 것 같으면 줄이지 않는다. 한 번에
  1대이고, 끝난 뒤 5분 쉰다. 리더가 바뀌면 이어진 시간은 처음부터 센다.
- **메모리**는 게스트 안에서 본 사용률이다. 원본에 Orbivisor 게스트 에이전트가 있어야 켤 수 있고(400 `invalid_autoscale`) 시간은 3분
  이상이다.
- **폴더.** 복제는 원본의 폴더에 만들고 그 폴더의 할당량을 쓴다. 원본을 다른 폴더로 옮기면 그 뒤의 복제도 그 폴더에 생긴다.
- **늘리기.** 원본의 전원은 건드리지 않고 임시 스냅샷에서 복제해 켠다. IP는 자동으로 받는다. 켜진 뒤 60초를 기다려, 원본이 든
  리스너마다 같은 포트로 붙인다. 멤버는 스펙이 아니라 상태에 있어 리스너를 통째로 고치거나 매니페스트를 적용해도 남는다.
- **줄이기.** 가장 최근 복제를 떼고 60초 뒤 게스트를 끄고(3분 안에 꺼지지 않으면 강제) VM과 그 디스크를 지운다.
- **지우지 않는 것.** 복제에 스냅샷을 찍었거나, 다른 디스크를 붙였거나, 레이블 `orbivisor.io/autoscale`을 바꿨거나, 부하 분산기의 멤버로 직접
  넣었으면(다른 부하 분산기도) 떼기만 하고 "확인 필요"로
  둔다(필요 없으면 직접 지운다). 사용자가 지운 복제는 목록에서 빠진다. 떼어 간 디스크는 두고 간다.
- **실패**하면 만들던 것을 치우고 1분 → 2분 → … 30분으로 물러나며, 까닭은 화면·`lb get`·감사(`lb.autoscale`)에 남는다. 폴더
  할당량을 넘거나 놓을 노드가 없을 때도 그렇다. 업그레이드 중이거나 상태 백업에서 되살린 것을 확인하기 전에는 움직이지 않는다.
- **막히는 때.** 일하는 중에는 없앨 수 없고, 없앤 뒤 몇 초는 부하 분산기를 지우거나 다시 켤 수 없다(409 `autoscale_busy`). 복제가 있는 동안에는 원본을 바꾸거나 부하 분산기를 지울 수 없다(409
  `autoscale_has_clones`). 멈추기·최대 수 낮추기·없애기는 원본이 꺼졌거나 지워졌어도 된다. 최대 수를 낮추려면 복제 VM마다 `vm.power`·
  `vm.delete`가 있어야 한다.
- **매니페스트.** 없애면 복제가 보통 멤버로 스펙에 들어가므로, 그 전에 내보낸 매니페스트를 다시 적용하면 그 멤버가 빠진다.
- **상태 백업.** 되살린 상태에는 그때의 복제 목록이 들어 있다. 되살리기를 확인하기 전에 자동 확장 목록을 보고, 그 뒤에 넘겨받은 VM이 있으면
  자동 확장을 먼저 끈다.
- **서비스는 부팅 때 스스로 떠야 한다.** 복제는 디스크를 복사해 새로 켠 VM이다. user-data로 한 번 띄운 프로그램은 복제에서 뜨지 않을 수
  있다(Alpine의 tiny-cloud는 디스크마다 한 번만 user-data를 돌린다). 그러면 복제가 멤버로 붙어도 건강 검사에 실패해 연결을 받지 못한다.
  systemd·OpenRC 서비스로 깔아 둔다.
- **맞지 않는 VM.** 복제는 디스크를 그대로 복사하므로 호스트 이름·SSH 호스트 키가 같다. 게스트 안에 IP를 직접 적은 VM은 주소가 겹치고,
  디스크에 자료를 쌓는 VM(데이터베이스)은 자료가 갈라진다. GPU·공유 디스크가 붙은 VM과 템플릿은 고를 수 없다.
- 모든 노드가 기능 `lb-autoscale`을 알려야 한다(아니면 409 `cluster_upgrading`). 매니페스트의 `autoscale.source`는 VM 이름이고, 칸이 없으면
  지금 설정을 둔다(없애려면 `autoscale: null`).

#### 프록시로 나누기

보통은 노드의 SDN이 연결을 대상에게 바로 나눈다(L4). 호스트나 경로로 나누려면 **프록시**를 켠다(계획 178). 시스템이 디스크 없는 작은
프록시 VM(HAProxy)을 2~4대 만들어 서로 다른 노드에 놓고, 모두 함께 VIP의 연결을 받는다. 화면은 부하 분산기 만들기·고치기의 **나누는
방식** 칸이고, 상태와 프록시 VM은 서랍에 나온다.

```bash
orbivisorctl lb proxy set web-lb                                   # 켜기: 2대, 1 vCPU, 256 MiB
orbivisorctl lb proxy set web-lb --count 3 --memory 512 --folder /infra
orbivisorctl lb get web-lb                                         # "serving the VIP"가 되면 규칙을 더한다
orbivisorctl lb rule add web-lb tcp/80 --host api.example.com --member api1@8080 --member api2@8080
orbivisorctl lb rule add web-lb tcp/80 --path /static --member 10.20.0.30:80
orbivisorctl lb health set web-lb tcp/80 --http-path /healthz      # 연결만 보지 않고 이 경로가 2xx·3xx인지
orbivisorctl lb rule remove web-lb tcp/80 1
orbivisorctl lb rule clear web-lb tcp/80                           # 규칙을 없애고 TCP로
orbivisorctl lb proxy clear web-lb                                 # 끄기: 프록시 VM을 지움
```

- **쓰던 부하 분산기는 프록시를 먼저 켜고 규칙은 나중에 더한다.** 프록시가 모두 준비될 때까지 VIP는 전처럼 대상에게 바로 가지만, HTTP로
  읽는 리스너는 그동안 연결을 거절한다. 규칙을 모르는 채로 엉뚱한 대상에게 보내지 않기 위해서다.
- **규칙.** 리스너마다 32개까지. 위에서부터 보고 처음 맞는 규칙의 대상으로 보내고, 맞는 것이 없으면 리스너의 대상으로 간다. 호스트와
  경로를 둘 다 적으면 둘 다 맞아야 한다. `*.example.com`은 그 아래 모든 이름이고, 경로 `/api`는 `/api`와 `/api/x`에 맞고 `/apix`에는 맞지
  않는다. 규칙에 대상이 없으면 503으로 답한다.
- **다르게 적은 주소도 같은 규칙에 맞는다.** 견줄 때 `%61` 같은 표기를 풀고, 이어진 `/`를 하나로 보고, 호스트 끝의 점을 뗀다. 경로 규칙이
  있는 리스너는 `..`이 든 경로와 풀 수 없는 경로를 400으로 거절한다. 대문자와 소문자는 경로에서 다르다. 규칙은 나누는 것이지 막는 것이
  아니다. 접근 통제는 대상이 직접 한다.
- **자동 확장과 함께** 쓰면 최대 수까지 늘었을 때의 크기로 센다. 규칙의 대상은 그때 모두 합쳐 1,024개까지다.
- **TCP만** 된다. UDP 리스너가 있으면 프록시를 켤 수 없다(400). HTTP로 읽지 않는 리스너는 TCP 그대로 나눈다.
- **대상이 보는 주소는 프록시의 주소**다. HTTP로 읽는 리스너는 `X-Forwarded-For`로 클라이언트 주소를 알린다. 대상 NIC의 보안 그룹은 VIP
  네트워크에서 오는 것을 받아야 한다. 막혀 있으면 경고를 단다.
- **프록시 하나가 멈추면** 그 프록시를 지나던 연결은 끊긴다. 새 연결은 남은 프록시가 받고, 시스템이 그 자리를 다시 채운다. 크기를 바꾸면
  한 대씩 새로 만들어 바꾼다.
- **대상을 빼면** 새 연결은 곧바로 그 대상에 가지 않는다. 이미 이어진 연결은 5분까지 이어지고, 그동안 프록시에서 그 대상으로 가는 길도 열려
  있다.
- **프록시 VM은 부하 분산기만 바꾼다.** 고른 폴더의 할당량을 쓴다. 보기와 켜진 채 옮기기는 되고, 전원·설정·콘솔·복제·백업·지우기는
  막힌다(409 `managed_vm`).
- **켜려면** 그 VM 폴더의 `vm.create`가 있어야 하고(울타리 토큰은 안 됨), 하드웨어 가상화(KVM)가 되고 강한 격리를 켤 수 있는 노드가 있어야
  한다(아니면 409 `proxy_unavailable`). 모든 노드가 기능 `lb-proxy`를 알려야 한다.
- **건강.** 대상은 프록시가 검사한다(주소로 적은 대상도). 프록시 하나라도 닿으면 살아 있는 것으로 보인다.
- **API·매니페스트.** 스펙의 `proxy`(`count`·`vcpus`·`memory_mib`·`folder`), 리스너의 `http.rules`, `health.http_path`. `PATCH`의
  `proxy: null`은 끄기이고, HTTP를 쓰는 리스너가 남아 있으면 400이다. 매니페스트에 칸이 없으면 지금 설정을 둔다.

##### HTTPS

프록시가 TLS를 풀고 대상에게는 HTTP나 TCP로 보낸다(계획 178-3). 암호를 풀지 않고 443을 그대로 대상에게 넘기려면 TLS를 켜지 않은 TCP
리스너를 쓴다.

```bash
# 회사 인증 기관이나 폐쇄망의 인증서를 올린다(웹: 네트워크 › TLS 인증서)
orbivisorctl cert uploaded add web-2027 --chain fullchain.pem --key key.pem --folder /infra
# 또는 ACME로 저절로 받는다(웹: 설정 › 인증서)
orbivisorctl cert add web-acme --account le --name www.example.com --shared --dns01 cf --for-load-balancer
orbivisorctl lb tls set web-lb tcp/443 --cert web-2027 --cert acme:web-acme --min-version 1.3
orbivisorctl lb tls redirect web-lb tcp/80                         # 80으로 온 요청을 모두 https로(308)
orbivisorctl lb get web-lb                                         # 인증서마다 상태와 끝나는 날
orbivisorctl cert uploaded replace web-2027 --chain new.pem --key new-key.pem
orbivisorctl lb tls clear web-lb tcp/443
```

- **인증서.** 리스너마다 16개까지. 클라이언트가 부른 도메인에 맞는 것을 쓰고, 맞는 것이 없으면 첫째를 쓴다. 바꾸거나 갱신하면 프록시가
  연결을 끊지 않고 새것을 읽는다. 가장 낮은 버전은 TLS 1.2(기본)나 1.3이다.
- **아직 받지 않은 인증서는 빼고 시작한다.** 쓸 수 있는 인증서가 하나도 없으면 그 리스너는 닫혀 있다.
- **HTTP-01로 받으려면** 도메인이 부하 분산기의 VIP를 가리키고, 같은 부하 분산기에 TLS 없이 HTTP로 읽는 80번 리스너가 있어야 한다(없으면
  400). 프록시가 인증 기관에 답한다. 한 부하 분산기의 HTTP-01 인증서들은 같은 ACME 계정을 써야 한다. 바깥에서 80번에 닿지 않으면 DNS-01을 쓴다.
  노드가 VIP의 도메인에 닿지 못하는 망이면 인증서를 `--no-precheck`로 만든다(주문 전 자기 확인을 건너뜀).
- **HTTPS로 보내기**는 그 리스너가 하는 일의 전부라 대상·규칙·TLS를 함께 둘 수 없고, 443번에 TLS 리스너가 있어야 한다.
- **개인 키**는 저장할 때 잠그고 API·감사·이력에 내지 않는다. 암호가 걸린 키, 짝이 맞지 않는 키, 끝난 인증서는 받지 않는다(400
  `invalid_tls_certificate`). 연결을 받는 동안 키는 프록시 VM의 메모리에 있다. 새어 나갔다고 보면 새 키로 다시 발급해 바꾼다.
- **권한.** 올린 인증서는 네트워크 폴더의 객체다. 올리고 붙이려면 그 폴더의 `network.config`, ACME 인증서를 붙이려면 루트의
  `cluster.admin`이 있어야 한다. 이미 붙은 것은 부하 분산기를 고치는 사람이 그대로 둘 수 있다. 쓰는 인증서는 지우지 못한다(409
  `certificate_in_use`). 울타리 토큰은 울타리 레이블이 있는 올린 인증서만 새로 붙인다(403 `fence_violation`). 올린 인증서는 클러스터 전체에
  1,000개까지다(409 `too_many_tls_certificates`).
- **만료.** 올린 인증서는 저절로 갱신되지 않는다. 경보 `sdn_lb_certificate_expiring`이 끝나기 14일 전부터 알린다([SDN 경보](#sdn-경보)).
- 모든 노드가 기능 `lb-tls`를 알려야 한다(아니면 409 `cluster_upgrading`).

#### 부하 분산 모니터링

부하 분산기를 열고 **모니터** 탭을 봅니다. 목록에는 지난 1시간의 새 연결이 작은 그래프로 나옵니다(계획 178).

- **차트.** 초당 새 연결, 열린 연결, 통신량(받음 = 클라이언트에서 온 것, 보냄 = 클라이언트로 간 것). 기간은 다른 지표처럼 고릅니다.
- **대상마다 지난 1분.** 최근 12회(5초마다)의 평균이라 막 시작했으면 짧고, 측정이 늦거나 실패하면 1분보다 깁니다. 리스너 안에서의 몫, 초당 새 연결, 열린 연결, 통신량. 볼 권한이 없는 VM은 이름과 주소를 감추고 수치만 냅니다.
- **프록시를 켠 부하 분산기**는 HTTP로 읽는 리스너의 초당 요청, 응답 코드(2xx~5xx), 평균 응답 시간(대상이 답을 시작하기까지, 최근 요청 수백
  개의 평균)과 TLS 리스너의 실패한 연결도 보인다(계획 178-4). 대상마다의 값은 규칙별로 나뉘고, HTTP 리스너에서는 연결이 아니라 요청의 수다.
- **자동 확장.** 대상 VM의 평균 CPU·메모리와 기준선, 켜진 대상 수, 늘림(▲)·줄임(▼)·실패(✕)가 있은 때, 다음에 일어날 일. 원본 VM을 볼 수
  없으면 나오지 않습니다.
- **API.** `GET /api/v1/load-balancers/{이름}/metrics?range=hour`, 목록은 `GET /api/v1/metrics/load-balancers`.
- **경보.** 살아 있는 대상이 없음(`sdn_lb_no_members`), 자동 확장이 최대인데 바쁨(`sdn_lb_autoscale_max`), 프록시의 5xx 답이 많음(`sdn_lb_server_errors`) — [SDN 경보](#sdn-경보).

알아 둘 것:

- 노드마다 5초에 한 번 커널의 연결 표를 읽어 셉니다. 그 사이에 생겼다가 완전히 사라진 연결은 세지 못합니다.
- 프록시의 값은 데몬이 2초마다 프록시에 물어 셉니다. 요청의 경로와 내용은 모으지 않습니다. 설정이 바뀌는 순간의 2초쯤과, 그때 이미 열려 있던
  연결의 나머지 통신량은 대상마다의 값에서 빠집니다.
- 통신량을 세려고 커널 설정 `net.netfilter.nf_conntrack_acct`를 1로 켭니다. 켜기 전에 있던 연결의 통신량은 세지 않습니다.
- 답하지 않은 노드나 이 기능이 없는 이전 버전 노드의 몫은 빠지고, 화면에 그 노드를 적습니다.
- 지표 기록을 끈 노드(`[metrics] history = false`)의 몫은 그래프에 없습니다. 대상마다의 지난 1분에는 있습니다.

### QoS

NIC마다 보내기·받기 속도 상한과 DSCP 표시를 둔다(계획 67). **SDN NIC는 OVN `QoS` 행**, **단순 NIC(브리지·VLAN·VXLAN)는 tap의 tc**가
집행하고 둘 다 **폴리싱**(넘으면 버림)이라 같은 칸이 같은 뜻이다 — [옮기기](#단순-네트워크를-sdn으로-옮기기) 앞뒤에서도 그대로다.

```bash
orbivisorctl vm create web1 --memory 1024 --disk root --nic t1,qos-out=100,qos-in=200,dscp=46 --start
orbivisorctl vm nic-qos web1 0 out=50                     # 실행 중에도 곧바로(준 값만 바꿈)
orbivisorctl vm nic-qos web1 0 burst=4000                 # 버스트(kbit) — 없으면 속도의 80%
orbivisorctl vm nic-qos web1 0 --clear                    # 모두 뺌
```

| 칸 | 뜻 | SDN NIC | 단순 NIC |
|---|---|---|---|
| `out_mbps`(`out=`) | VM이 보내는 속도 상한, 1~100000 Mbit/s | `from-lport` `QoS` 행(우선순위 2000) | tap ingress의 matchall `police`(우선순위 49152) |
| `in_mbps`(`in=`) | VM이 받는 속도 상한 | `to-lport` `QoS` 행 | tap egress의 `police` |
| `burst_kbit`(`burst=`) | 버스트, 1~10000000 kbit, 기본 속도의 80% | 행의 `bandwidth.burst` | `police burst`(바이트로 적음) |
| `dscp` | VM이 보내는 IP 패킷의 DSCP, 0~63 | 행의 `action.dscp` | **없음** — 400 `qos_dscp_needs_sdn` |

- **정확도(잰 값, GitHub).** SDN NIC: `out_mbps=50` → 50.0, `in_mbps=30` → 30.1, 실행 중 20으로 → 20.1 Mbit/s, 여러 chassis
  (Geneve 너머 c1 → c3) 50 → 50.3, DSCP 46이 받는 쪽에 `tos 0xb8`로 보였다. 단순 NIC(tc): 40 → 38.8, 25 → 24.1, 바꾼 15 → 14.5.
- **버스트.** 폴리싱은 처음에 버스트만큼 더 보낸다 — 기본 버스트(속도의 0.8초분)가 짧은 측정을 부풀린다(5초 iperf3에서 50 Mbit/s 제한이
  57.7). 잴 때는 앞 몇 초를 빼고(`iperf3 -O 3`) 길게 잰다. TCP는 버림을 보고 줄여 대개 제한 근처로 모이고, **UDP는 넘는 만큼 잃는다**.
- **실행 중 바꾸기**는 장치 변경이 아니다(SDN은 OvnSync 한 차례, 단순 NIC는 핫플러그 Task의 `SetNicQos` 한 단계 — 바뀐 훅만 다시 넣고 같은
  값이면 건드리지 않음). 단순 NIC의 tc가 실패하면 스펙은 그대로 두고 보류(`failed`)로 남아 `vm hotplug`가 다시 한다.
- **노드.** 단순 NIC QoS는 tc `clsact`를 쓸 수 있는 노드(`NodeStatus.qos` — 시작할 때 시험 장치로 확인, macOS는 거짓)에만 놓이고
  (스케줄러, 아니면 409 `qos_unsupported`), 그 노드의 tap을 만들 때(켜기·마이그레이션 받기·핫플러그) 건다. 우선순위 49152만 우리 것으로
  보고 남의 tc 필터는 건드리지 않는다. QoS 없는 VM의 tap 명령은 바이트 그대로다. 웹 VM 폼의 QoS 칸은 고른 노드(없으면 모든 노드)가
  `qos`를 알리지 않으면 단순 NIC 속도 제한 옆에 "이 노드(모든 노드)에서 걸 수 없음"을 보인다. 오류 코드(`qos_unsupported` 따위)는 번역된다.
- **따라가는 것.** 라이브 마이그레이션(SDN은 포트를 따라, 단순은 받는 노드가 tap에 다시 건다), 템플릿·복제·가져오기·원격 복제(NIC 칸).
  SDN NIC의 행은 유동 IP·LB 트래픽도 함께 제한한다(같은 포트를 지나므로).
- `user` 네트워크 NIC의 `qos`는 400 `invalid_qos`(tap이 없어 아무것도 하지 않게 되므로). 권한은 VM의 `vm.config`(보안 그룹과 같다).
  감사는 VM 줄에 `nic-qos 0 out=100 in=200 dscp=46`(뺐으면 `nic-qos 0 clear`).

### 토폴로지

웹 **인프라 › 네트워크 › 네트워크 구성도**(`/networks/topology`)는 두 가지로 본다.

- **통신 경로**(기본). 왼쪽에서 오른쪽으로 **외부 → 라우터 → 네트워크**이고, 네트워크 안에 로드 밸런서와 그 대상 VM, 바로 붙은 VM이 있다.
  로드 밸런서에서 대상으로 선이 이어지고 대상의 상태를 말한다. **라우터를 거쳐 다른 네트워크의 VM으로 보내는 로드 밸런서**는 그 VM이 있는
  네트워크 안에 점선 카드("t1의 로드 밸런서 · r1 경유")와 대상 묶음으로 나오고, 로드 밸런서 쪽에는 "t2의 대상"이 나온다. 로드 밸런서를 누르면
  라우터와 대상 네트워크까지 강조된다. 외부로 나가지 않는 라우터는 "외부 연결 없음", 단순 네트워크는 "물리
  네트워크(호스트 브리지)"에서 바로 이어진다. 여러 라우터에 붙은 네트워크는 첫 라우터(이름 순) 옆에 한 번 놓이고 다른 라우터는 선으로 잇는다.
  좁은 화면에서는 위에서 아래로 쌓인다.
- **노드 배치.** 네트워크(줄) × 노드(열)에 놓인 VM. 노드를 고르면 그 노드가 멈출 때 영향을 받는 VM, 서비스가 끊기거나 대상이 줄어드는 로드
  밸런서, 그 노드가 게이트웨이인 라우터가 나온다. HA로 다른 노드에서 다시 켜지는 것은 셈에 넣지 않는다.

쓰는 법:

- **항목을 누르면** 이어진 경로가 강조되고 나머지는 그대로 보인다. 외부·네트워크 상자는 빈 곳을 눌러도 된다. 그림 아래에 상태와 외부부터의 경로가 단계로 나오고, **상세 화면 열기**로 그 항목으로 간다.
  다시 누르거나 뒤로 가면 풀린다. 고른 것은 주소에 있다(`?focus=router:<id>` — `external`·`router`·`network`·`lb`·`vm`).
- **VM이 많은 묶음(12대 초과)은 요약으로** 보인다: 상태마다의 수, 확인할 VM(실패, 응답 없는 대상)의 카드, 노드마다의 막대. 노드를 누르면 그
  노드의 VM이 24대씩 나온다. 그래서 VM이 수백 대여도 그림의 크기가 같다. 노드 배치 보기는 한 칸에 4대(고른 것·실패한 것 먼저)와 "더 보기"다.
- **네트워크가 8개를 넘으면** 네트워크마다 한 줄이 된다. VM은 한 칸씩(40칸, 넘으면 "+N")이고 문제가 있는 것만 이름이 나온다. 줄 끝의 화살표로
  펼친다.
- **확인 필요.** 실패한 VM, 답하지 않는 대상이 있는 로드 밸런서, 게이트웨이 노드가 없는 라우터를 위에 적는다. 누르면 그 자리로 간다.
- **찾기·필터.** VM·IP·유동 IP·네트워크·CIDR·라우터·로드 밸런서 이름으로 찾고 네트워크·노드·VM 상태·네트워크 폴더로 거른다. 두 보기에 같이
  걸린다.

```bash
orbivisorctl network topology --folder /tenant-a     # 같은 자료를 글 나무로(읽을 수 있는 것만)
```

API는 `GET /api/v1/network-topology?folder=&live=`(`system.read`)다. 읽을 수 없는 것은 빼고 `hidden`에 세며, 루트 `cluster.read`가
없으면 노드 이름을 비운다. 읽을 수 없는 VM인 LB 멤버는 주소도 비우고, 읽을 수 없는 폴더로 거르면 404다(남의 폴더의 감춘 수를 캐 보지
못하게). `live=true`면 OVN의 게이트웨이 주인과 LB 멤버 건강을 한 번씩 읽는다(기본 `false`). 화면은 그림을 `live=false`로 읽어 watch
사건(1초 모음)마다 다시 읽고, 살아 있는 상태는 `live=true`를 30초마다 **따로** 읽어 그림에 얹는다. 그래서 바쁜 클러스터에서도 사건마다
NB·SB를 읽지 않는다.

**물리(공급자) 네트워크에 NIC가 있는 VM**이 있으면 그 물리 네트워크가 네트워크 칸에도 나온다. **NIC가 모두 볼 수 없는 네트워크에 있는 VM**은
그리지 않고 "볼 권한이 없는 네트워크에만 있는 VM N대는 표시하지 않습니다" 한 줄로 수만 알린다.

### 단순 네트워크를 SDN으로 옮기기

옮기기 도구(계획 67)는 단순 네트워크(브리지·VLAN·VXLAN) **S**의 VM NIC를 서브넷이 있는 SDN 네트워크 **T**로 옮긴다. **주소를 그대로
가져가고**, VM마다 꺼진 채·다시 켜며·**라이브**(tap만 옮김)로 하나씩 옮기며, 그동안 두 쪽 L2를 OVN `l2gateway` 다리로 잇고, 언제든
되돌린다. 옮기는 것은 NIC 스펙(`network`, 주소, cloud-init NIC 항목)뿐이고 MAC·모델·보안 그룹·QoS는 그대로다(보안 그룹은 같은 뜻의 OVN
ACL이 된다). 원본 네트워크는 지우지 않는다.

```bash
orbivisorctl network create t-lan --sdn --subnet 10.66.0.0/24,gateway=10.66.0.1   # 보통 원본 L2와 같은 CIDR, 게이트웨이 = 물리 라우터
orbivisorctl network migrate lan --to t-lan --dry-run     # 계획만(리소스를 만들지 않음)
# VM    NIC  MODE     ADDRESS     SOURCE       BLOCKER/WARNING
# web1  0    live     10.66.0.21  guest-agent  -
# db1   0    offline  10.66.0.11  cloud-init   the cloud-init instance-id changes: …
# app1  0    blocked  -           -            the VM runs on n4, which is not an OVN chassis
# bridge: on node n1
orbivisorctl network migrate lan --to t-lan --ip app2=10.66.0.40    # 만들고 시작(이름 lan-to-t-lan, 쓰였으면 -2 …), 막힌 VM은 건너뜀
orbivisorctl network migration get lan-to-t-lan            # VM NIC마다 MODE·ADDRESS·STATE·ERROR
orbivisorctl network migration pause lan-to-t-lan          # 지금 VM이 끝난 뒤 멈춤 — resume으로 이어 감
orbivisorctl network migration rollback lan-to-t-lan web1  # 이 VM만 원본으로(없으면 모두)
orbivisorctl network migration finish lan-to-t-lan --router r1   # 다리를 걷고 T를 r1 인터페이스로
```

- **미리 보기.** `--dry-run`(API `POST /network-migrations?dry_run=true`)이 VM NIC마다 방식·옮겨 갈 주소와 출처·막는 까닭·경고, 다리 노드를
  보인다. 만들 때 이 계획을 적고, Task가 VM마다 **그때 다시** 계획해 달라졌으면(전원·주소가 바뀜) 그 VM만 `failed`(까닭)로 둔다.
  막는 까닭: 템플릿 VM, T 서브넷 밖·예약 주소, 다른 VM과 같은 주소(단순 네트워크에는 IPAM이 없어 겹칠 수 있다), 이미 쓰는 주소, 같은
  VM의 다른 NIC가 이미 T에(같은 옮기기가 옮긴 NIC는 빼고 — 원본에 NIC가 둘인 VM은 둘 다 옮긴다), 다른 옮기기 중, 켜진 VM이 chassis가
  아닌 노드에 있음, 권한 없음. 경고: 주소가 바뀜(`ipam`), MTU가 줄어듦, 게스트 에이전트 없음, 원본에 보안 그룹 없음, DHCP 다툼, IPAM이
  원본 L2의 다른 장비 주소를 모름(다리), cloud-init instance-id 바뀜. **읽을 수 없는 VM**(`system.read` 없음)은 계획에 이름·MAC·주소 없이
  수(`hidden`)만 나오고 옮기지 않으며 리소스의 VM 기록에도 적히지 않는다. 스펙의 `vms`·`addresses`에 그런 VM을 주면 없는 VM과
  같다(400). `network-migrate` Task의 오류·경고는 VM id 없이 수만 적는다(`2 NIC(s) failed to move`) — 까닭은 옮기기 기록의 VM마다
  `error`에 있고, 읽을 수 없는 VM의 것은 보기에서 빠진다.
- **웹 마법사.** 네트워크 목록의 단순 네트워크 줄 "SDN으로 전환"(진행 중이면 진행 칩)가 연다. 순서는 ① 대상(또는 같은 CIDR의 새 SDN
  네트워크)과 방식·다리 노드, ② 계획 표, ③ 진행, ④ 끝내기다. 마법사가 지키는 것:
  - **미리 보기는 늘 원본의 모든 VM이다.** VM을 빼면 그 줄이 흐려지고 다시 넣을 수 있다. `vms`는 만들 때만 보낸다.
  - **화면의 계획대로만 시작한다.** 방식이나 주소를 고치면 시작 단추가 막히고 "계획 다시 생성"을 하라고 알린다.
  - **만들 때 서버가 다시 계획한다.** 그새 VM이 켜져 `auto`가 꺼진 채 → 라이브·다시 켬이 되는 따위로 달라졌으면, 시작하기 전에 다른 점을
    보이고 묻는다. 꺼졌다 켜지거나 라이브로 옮겨질 VM이 맨 앞이다. 시작하지 않으면 옮기기는 `planned`로 남아 진행 단계에서 시작하거나
    지운다. 시작이 실패해도 그렇다.
  - **이름은 서버가 고른다.** `<원본>-to-<대상>`이고, 끝난 기록이 그 이름을 쓰면 `-2`, `-3`…이다(API `name`을 비우면 — CLI `--name`이
    없을 때도). 그래서 같은 원본을 다른 방식으로 다시 옮길 때 옛 기록을 먼저 지우지 않아도 된다. 이름을 주면 그 이름이다(쓰였으면 409).
  - **연 옮기기는 끝내거나 모두 되돌린 뒤에도 기록으로 보인다.** "기록 지우기"와 "닫기"가 있다.
  - **시작 단추 위에 무엇이 일어나는지 센다**: 꺼졌다 켜질 VM, 라이브로 옮겨질 VM(약 1초 끊김), 꺼진 채 바뀔 VM(뺀 VM·막힌 NIC 빼고).
    다시 켜질 VM이 있으면 경고색이다.
  - **공급자 대상에는 `bridge: false`를 보낸다**(다리를 놓지 않으니 같은 공급자 네트워크로 여럿을 함께 옮길 수 있다).
  - **다리 노드가 꺼지거나 지워지면** 진행 단계에 "새 브리지 노드"가 나와 다른 노드로 이어 한다(꺼진 노드는 후보에서 뺌).
  - **이어 가기의 새 다리 노드 후보는 원본 브리지가 있는 chassis뿐이다.**
  - **볼 수 없는 VM은 수로만 나온다.** 원본에 그런 VM이 있으면 "볼 수 없는 VM N대 — 옮기지 않음"이다.
- **방식**(`--mode`, 옮기기 하나에 하나 — 기본 `auto`):

| 방식 | 언제(`auto`) | 하는 일 | 끊김 |
|---|---|---|---|
| `offline` | VM이 꺼짐 | 스펙만 바꾼다(다음 켜기에 스케줄러가 chassis를 고름) | 없음 |
| `live` | 켜짐, VM 노드가 chassis, 게스트가 볼 MTU가 줄지 않음(또는 `--allow-mtu-shrink`), 주소를 앎 | tap을 Linux 브리지에서 떼어 `br-int`에 붙이고 `ovn-installed`를 30초까지 기다린 뒤 QMP `set_link` 끔·켬(게스트가 링크를 다시 보고 DHCP를 다시 묻게). QEMU 장치·PID는 그대로, 게스트에 NIC가 빠졌다 꽂히지 않는다. 오지 않으면 tap을 되돌리고 그 VM은 `failed` | 보통 1초 안 |
| `restart` | 켜짐, `live`가 안 됨 | ACPI 끄기 → 스펙 바꾸기와 켜기를 한 번에(켜지 못하거나 15분 안에 켜지지 않으면 끄고 원래 네트워크로 되돌려 다시 켬) | 끄기 + 켜기 |
| `blocked` | 막는 까닭이 있음 | 건너뜀 | — |

  `--mode live`인데 안 되는 VM은 `blocked`다(몰래 다시 켜지 않는다). VM마다 다른 방식이 필요하면 그 VM을 빼고(`--vm`) 끝낸 뒤 새 옮기기로
  한다. 원본 MTU는 VXLAN이면 그 MTU, 브리지·VLAN은 1500으로 본다(오버레이 T는 1442라 그대로면 `restart`). `--parallel N`(1~8, 기본 1).
- **주소.** 출처 차례는 `given`(`--ip VM[:NIC]=A[+B]`) → `guest-agent`(게스트 에이전트가 이 MAC에 보고한, T 서브넷 안의 주소) →
  `cloud-init`(그 NIC의 고정 주소) → `ipam`(T 풀의 새 주소 — 주소가 바뀜). 주소를 모르고(`ipam`) 게스트가 고정 주소면 옮긴 뒤 포트 보안이
  그 주소를 막으므로 `--ip`로 주거나 게스트 에이전트를 켠 뒤 한다. cloud-init 고정 주소 항목은 지우고(SDN NIC의 주소는 IPAM이 정함)
  되돌리기가 되살린다. 되돌리면 단순 네트워크가 받지 않는 `qos.dscp`는 빠진다(속도 제한은 그대로).
- **주소 잡아 두기.** 끝나지 않은 옮기기가 계획한 주소(원본에 남은 VM이 아직 쓴다)와 원본에 NIC가 있는 VM의 cloud-init 고정 주소(T 서브넷
  안)는 T에서 **쓴 주소**다: 새 VM·다른 옮기기의 `ipam` 주소·LB VIP·건강 검사 주소·유동 IP·라우터 바깥이 받지 않고, 준 주소면 409
  `ip_in_use`다(다리가 두 L2를 잇는 동안 ARP가 겹치지 않게). **계획에 없이 원본에 남는 켜진 VM**(읽을 수 없거나 뺀 VM)이 게스트
  에이전트로 알린 T 서브넷 안의 주소도 만들 때 서버가 물어 VM id 없이 잡아 둔다(보기에는 나오지 않는다). 옮기는 VM은 그 주소로 간다.
  끝내거나 모두 되돌리면 풀린다. IPAM은 원본 L2의
  다른 장비(물리 라우터·서버, 게스트 에이전트 없는 VM)의 주소를 모르므로, 다리를 놓는 동안 T의 풀에서 그 주소를 빼 둔다(계획 경고).
- **cloud-init instance-id가 바뀐다.** 씨앗 키가 cloud-init 주소 항목과 NIC 주소를 함께 세므로 옮긴 VM의 instance-id가 달라지고, 그
  게스트는 **다음 부팅에 인스턴스마다 하는 일(SSH 호스트 키 새로 만들기 따위)을 다시 한다.** 계획과 웹 마법사가 cloud-init이 있는 VM에
  이 경고를 단다. 피할 수 없다면 옮긴 뒤 SSH 호스트 키가 바뀐다고 알린다.
- **브리지**(`l2gateway`). 대상이 오버레이면 첫 VM 앞에서 T 스위치에 `l2gateway` 포트 `opl-l2gw-<옮기기 id>`를 두고, **브리지 노드**(원본
  브리지가 있는 chassis 가운데 옮길 VM이 가장 많은 노드, 또는 `--bridge-node`)가 계획 66 physnet 길(veth `oplp<h8>{o,b}`·OVS 브리지·
  `ovn-bridge-mappings`의 `mig<h8>`)로 원본 브리지에 잇는다. 옮긴 VM과 남은 VM이 같은 서브넷으로 서로 닿는다(잰 값: 노드 하나 ping 1.0초
  안, 여러 노드 VXLAN 원본 0.04초 — 다리 노드의 veth를 지남). 다리 동안 T의 DHCP는 `router` = 서브넷 게이트웨이(원본 망의 물리
  라우터)를 주고, T를 라우터 인터페이스로 붙이는 것은 409 `network_migrating`이다(라우터 포트가 같은 게이트웨이 주소를 가지므로).
  `--no-bridge`면 놓지 않는다. 대상이 원본과 같은 L2의 공급자 네트워크면 다리가 필요 없다(놓으면 고리) — 공급자 대상의 옮기기는 만들 때
  `bridge: false`로 적혀 아래의 "대상 하나에 하나"에 걸리지 않는다. **한 대상 네트워크에 다리를 놓을 수
  있는 끝나지 않은 옮기기는 하나다**(Raft `migration-target` — 둘째는 409 `migration_overlap`; 한 스위치에 다리 둘이면 물리 L2와 고리가
  생기거나 두 VLAN이 하나로 이어진다). 다른 원본을 같은 T로 함께 옮기려면 `--no-bridge`로 하거나 앞의 옮기기를 끝낸 뒤 한다. 같은
  원본·같은 VM의 겹침도 409 `migration_overlap`이다.
- **DHCP 다툼.** 원본 망에 DHCP 서버가 있으면 그 응답도 다리를 건너 옮긴 VM에 온다. 보통 같은 chassis의 OVN DHCP가 먼저 답하지만, 다른
  주소를 받으면 포트 보안이 막는다 — 원본 DHCP 서버에 같은 주소로 예약하거나 옮기는 동안 끈다.
- **되돌리기.** `rollback [VM…]`이 옮긴(또는 실패한) NIC를 거꾸로 옮긴다 — 켜진 VM은 `live`(tap만 옮긴 VM이거나 MTU가 줄지 않으면,
  아니면 `restart`), 꺼진 VM은 `offline`. 원본 네트워크·보안 그룹·cloud-init 항목을 되살리고 IPAM 주소를 놓는다. 마지막 VM이 돌아가면 다리를
  걷고 `rolled-back`. `finished` 뒤에는 되돌리기가 없다(그 뒤는 VM 편집이나 새 옮기기).
- **끝내기.** `finish [--router R]`이 다리를 걷고(노드가 physnet을 걷기까지 120초 기다림), `--router`면 같은 Task가 T를 그 라우터
  인터페이스로 붙인다(물리 라우터에서 OVN 라우터로 기본 경로 넘김 — DHCP 게스트는 다음 갱신, 고정 주소 게스트는 게이트웨이가 같은 주소라
  바로). 원본에 NIC가 남은 VM이 있으면 경고만. 끝난 옮기기는 기록으로 남는다(`network migration list`, 지우기는 언제든 — 도는 Task가
  있으면 409 `migration_in_progress`).
- **다리 노드 바꾸기.** 다리 노드를 클러스터에서 지우면(`node remove`) 그 옮기기는 `paused`가 되고 다리 기록이 지워진다 — `network
  migration resume M --bridge-node n2`로 새 다리 노드에서 이어 간다. 다리 노드가 **오프라인**이면(지우지 않았어도) 같은 `resume
  --bridge-node`로 바꾼다 — 다리 기록을 지우고 새 노드에 놓으며, 그 노드가 돌아오면 에이전트가 기록에 없는 다리를 걷는다(끝내기도 오프라인
  다리 노드를 기다리지 않고 경고만). **온라인 노드에 다리가 놓인 동안 바꾸기는 409 `migration_bridge_laid`**다: 모두 되돌린 뒤 `network
  migrate … --bridge-node n2`로 다시 한다.
- **견디기.** Task는 VM마다 상태를 리소스에 적고 VM 스펙·전원·도는 NIC를 보고 다음 한 걸음을 하므로 orbivisord가 다시 떠도 이어 간다(시간 제한
  없음). 다리는 노드 하나를 지나는 길이다(넘김 없음 — 다리 노드가 죽으면 다리가 끊기고 경보 `sdn_physnet_not_ready`가 `mig…`로 뜬다).
  라이브 옮기기가 옮기기 전에 만든 핫플러그 Task를 기다렸는데 tap이 그대로면 새 Task로 한 번 더 하고, 그래도 안 되면 스펙을 원본으로
  되돌린다(스펙만 T에 남아 다음 켜기가 말없이 옮기지 않게).
- **잰 값(GitHub `ovn`, 노드 하나).** `start` 4.1초(다리 준비 + 꺼진 VM 스펙 + QEMU VM 라이브 tap 옮기기 — QEMU PID 그대로), QEMU VM
  되돌리기 1.1초, 끝내기 5.1초 뒤 `l2gateway` 행·매핑·veth·OVS 브리지가 모두 사라짐.
- **권한.** 원본 네트워크의 `network.config` + 대상의 `network.assign` + 옮길 VM마다 `vm.config`(막힌 VM은 "권한 없음"). 멈춤·지우기는
  네트워크 권한만, 끝내며 붙일 라우터는 그 라우터와 대상의 `network.config`. 리소스는 원본 네트워크의 폴더에 산다. 실행 중 VM의 NIC
  네트워크를 일반 `PUT`으로 바꾸면 409 `nic_network_live`("use network migrate"). 감사 `network migrate lan → t-lan (3 VMs, live 2, restart 1)`.
  옮기기를 읽는 사람(`GET`·목록·watch)에게는 읽을 수 없는 VM의 기록(MAC·주소·까닭)과 준 주소가 빠진다.

### OVN 접근 잠금

계획 65의 OVN은 "클러스터 CA mTLS"라 이 클러스터의 노드 인증서만 있으면 NB·SB·Raft에 붙어 무엇이든 쓸 수 있었다. 잠금(계획 67)은 셋을
막는다: **망가진 chassis가 남의 SB 행을 쓰는 것**(SB RBAC), **클러스터에서 지운 노드가 살아 있는 인증서로 다시 붙는 것**(주소 허용 목록),
NB·Raft 포트가 모든 곳에 열린 것.

```bash
orbivisorctl sdn lockdown on --dry-run      # 바꾸지 않고 허용 집합과 집합 밖에서 붙은 상대를 보임
# lockdown on: members 10.1.0.11, 10.1.0.12, 10.1.0.13, 10.1.0.14
# centrals: 10.1.0.11, 10.1.0.12, 10.1.0.13
# no connected peer is outside the allowed sets
orbivisorctl sdn lockdown on                # 중앙을 하나씩 바꾼 뒤 허용 목록을 건다
orbivisorctl sdn lockdown on --force        # 집합 밖 상대가 있어도
orbivisorctl sdn status | grep lockdown     # lockdown: on (3/3 centrals, firewall on 5/5 nodes)
orbivisorctl sdn lockdown off
```

- **SB 역할 포트와 특권 포트.** SB `ovsdb-server`가 설정 파일 `/etc/orbivisor/ovn/sb.json`(0600)로 뜬다: **6642**는 `role=ovn-controller`
  (chassis는 인증서 CN = 노드 UUID = chassis 이름인 **자기 `Chassis`·`Encap`·`Chassis_Private` 행만** 쓴다 — 남의 행·`SB_Global` 쓰기는
  `RBAC rules … prohibit …`으로 거절, GitHub에서 확인), **6645**는 northd만 쓰는 특권 포트(중앙 주소만 받음), `punix`는 중앙의 root.
  OvnSync·API의 SB 읽기(바인딩·서비스 모니터)는 6642로 한다. 지운 노드의 `Chassis` 청소는 이제 SB 리더인 중앙의 에이전트가 로컬
  소켓으로 한다. NB에는 RBAC가 없다(OVN).
- **주소 허용 목록**(nftables 표 `inet opl_ovn_<태그>`, 입력 훅, 우리 포트만 거름):

| 노드 | 포트 | 받는 출발 주소 |
|---|---|---|
| 중앙 | TCP 6641(NB)·6642(SB 역할) | **멤버 집합**: Raft 노드 가운데 위트니스·macOS가 아닌 노드의 클러스터 주소(IP일 때)와 underlay 주소 |
| 중앙 | TCP 6643·6644(Raft)·6645(SB 특권) | **중앙 집합**: 중앙 주소와 그 노드들의 underlay |
| chassis | UDP 6081(Geneve) | 멤버 집합과 알린 Geneve 주소 |

  그 밖의 출발 주소는 버린다(맺은 연결도). 루프백은 `127.0.0.1`·`::1`만 받는다. SSH·Orbivisor API·gRPC는 건드리지 않고, 집합을 읽지 못하면
  마지막 표를 둔다(비우지 않음). 노드를 지우면 1초 안에 모든 에이전트가 그 주소를 빼고 — **잰 값: `cluster remove-node` 뒤 1.1초에 지운 노드의
  인증서가 남은 중앙의 6641·6642에 붙지 못했다** — 그 노드의 `Chassis`도 지워져 다른 chassis의 터널이 사라진다. 인증서는 여전히 CA로 맞지만
  쓸 길이 없다.
- **켜고 끄기.** `sdn lockdown on|off`(`POST /api/v1/sdn/lockdown {enabled, force?}`, 루트 `cluster.admin`)가 `sdn-lockdown` Task를 만든다.
  중앙마다 에이전트가 **자기 차례**(다른 중앙이 모두 온라인이고 리더·팔로어)에 설정을 쓰고 SB를 다시 띄워 따라잡은 뒤 적용을 알린다 —
  한 번에 하나라 OVN 정족수가 남고, northd는 잠긴 중앙엔 6645·아직 아닌 중앙엔 6642로 붙는다. 모든 중앙이 끝난 **뒤에** 허용 목록을 건다.
  끄기는 거꾸로(표를 먼저 걷고 중앙을 하나씩). 잰 값: 노드 하나 켜기 3.1초·끄기 5.1초, 중앙 셋 켜기 10.5초(그동안 VM ping 61/61)·끄기
  6.2초(40/40) — **잃은 패킷 0**. 중앙 Task(더하기·빼기)와 동시에 돌지 않는다(409 `sdn_busy`).
  허용 목록도 **중앙은 하나씩** 건다(목록에서 앞선 중앙이 표를 걸었다고 알린 뒤). **잠금 켜기 Task가 도는 동안 처음 거는** 중앙은 걸기
  전의 NB·SB `cluster/status`를 적어 두고, 건 뒤 선거 시간 두 배에 1초를 더한 만큼 기다려 견준다 — 여전히 멤버이고 리더를 알며, 리더면
  **걸기 전에 듣던** 다른 중앙마다·팔로어면 리더에게서 **건 뒤에** 소식을 받았어야 한다(다섯 번까지). 걸기 전부터 꺼졌던 중앙이나 중앙이
  아닌 Raft 서버(내쫓지 못한 것)는 보지 않는다. 끊겼으면 **표를 곧바로 걷고** 오류(`the address allow-list cut the OVN Raft connections …`)를
  알리며, `sdn-lockdown` Task는 그 중앙과 까닭으로 실패하고 **잠금을 다시 끈다**(`SdnSpec.lockdown = false` — 에이전트가 SB를 하나씩
  되돌리고 걸었던 표를 걷는다, 걷기가 실패하면 차례마다 다시). Task가 끝나거나 orbivisord를 다시 띄워도 그 표를 다시 넣지 않는다. orbivisord를 다시
  띄운 뒤의 다시 걸기나 이미 받아들인 표는 Raft를 보지 않으므로, 중앙 하나가 꺼져 있다고 맞게 걸린 표를 걷지 않는다. **중앙이 둘이면** 차례마다
  SB를 다시 띄우는 동안 남은 하나로는 과반이 아니어서 SB가 몇 초 멈춘다(데이터 길은 그대로) — 미리 확인이 경고하고, 셋째 중앙을 더하면
  없다.
- **미리 확인과 `--force`.** `--dry-run`(`?dry_run=true`)은 허용 집합과, 지금 중앙의 6641·6642에 붙은 상대 주소(중앙 에이전트가 `ss`로 읽어
  알림) 가운데 집합 밖인 것을 보인다 — NAT·다른 출발 주소로 붙은 노드를 미리 찾는다. **Raft 6643·6644에 붙은 상대도 중앙 집합과 견준다**
  (여러 망에 걸친 중앙이 중앙 주소가 아닌 출발 주소로 Raft를 보내면 표가 그것을 끊어 NB·SB가 정족수를 잃는다 — 그런 상대는 `(Raft)`로
  나온다). 루프백은 표와 같게 `127.0.0.1`·`::1`만 뺀다(`127.0.0.2` 따위는 밖). 집합 밖 상대가 **하나라도** 있으면 켜기를 막는다(409
  `lockdown_peers_outside`, `--force`로만 — 주소만으로는 NAT 뒤 멤버인지 지운 노드인지 가릴 수 없다). 막지 않는 경고(`warnings` — 중앙
  둘)도 함께 나온다.
- **새 클러스터는 켜진 채로.** `sdn init`·`sdn enable`과 SDN을 켠 `cluster init`(계획 92)은 모든 노드가 `sdn-services`를 알면 잠금을 켠 채로 세운다(첫 중앙부터 잠근 모양). 계획 65·66으로
  세운 클러스터는 관리자가 켤 때까지 그대로다(업그레이드가 OVN 단위를 바꾸지 않는다). 잠금이 꺼져 있으면 OVN 단위는 계획 66과 바이트까지
  같다. 중앙 더하기는 잠금 상태를 따르고, 더할 노드는 합류 전에 중앙 집합에 든다.
- **보기.** `GET /api/v1/sdn`의 `lockdown { enabled, applied, pending, error, allowed, nodes[{node, firewall, error}] }`(켠 적이 있을 때만),
  `sdn status`의 잠금 줄, 웹 SDN 보기의 잠금 카드. 켜졌는데 표가 맞지 않는 노드는 경보 `sdn_sync_failed`의 까닭으로 보인다. 웹 잠금 카드의
  "사전 확인"은 집합 밖 상대마다 그 중앙을 보이고, Raft 포트(6643·6644)에서 본 상대에는 "Raft" 꼬리표를 단다. 서버 경고(예: 중앙이 둘이면
  차례마다 정족수를 잃음)도 보인다. 켜기 Task가 중간에 실패하면(켜짐인데 아직 바꾸는 중이거나 오류, 도는 Task 없음) 칩이 "중간에 중단됨"이
  되고 "활성화 완료하기"가 나온다. 끄기가 중간에 멈추면 같은 칩에 "비활성화 완료하기"(`POST {enabled: false}`)가 나온다. 서버의 잠금 경고·오류
  문장은 번역해 보인다. 같은 `POST {enabled: true}`가 남은 일을 마저 하고, 새 미리 확인에서 집합 밖 상대가 있으면 "그래도 켬"을 골라야
  한다.
- **남는 것.** OVN 24.03 RBAC는 `Port_Binding`·`MAC_Binding`·`FDB` 쓰기에 id를 보지 않는다 — 망가진 chassis가 남의 포트를 자기에게
  바인딩할 수 있다(OVN이 막지 않음, `network ips`의 NODE가 VM 노드와 다르게 보인다). NB는 여전히 모든 멤버 노드가 쓴다. 인증서 폐기·CA
  바꾸기, Geneve 암호화는 없다.

### SDN 경보

[알림](cluster.md#알림)의 경보 규칙에 SDN 조건 여덟이 있다(계획 67). 모두 **리더가 평가**하고(`for_secs`·`repeat_secs`·`severity`·대상은 다른
규칙과 같다), 입력은 Raft의 노드·SDN 상태와 리더 OvnSync가 10초마다 읽는 관찰(게이트웨이 주인, LB 멤버 건강)이다. 관찰은 맞추기 루프와
따로 도는 Task가 이어 쓰는 연결과 2초 시간 제한으로 읽으므로, 꺼진 중앙이 NB 쓰기(새 포트·라이브 마이그레이션 relink)를 늦추지 않는다.
읽을 때마다 그 중앙이 아직 클러스터에 붙어 있는지(`_Server.Database.connected`) 보고, 떨어졌으면 연결을 버리고 다른 중앙에 붙는다 —
갈라진 중앙의 얼어붙은 사본을 새 관찰로 적지 않는다(붙을 중앙이 없으면 관찰이 낡아 경보 엔진이 모르는 것으로 본다).
SDN을 세우기 전에는 모두 거짓이다. 계획 92의 아홉째 `sdn_auto_failed`만 첫 세우기 중에도 본다(자동 관리가 없으면 대상이 없다).

| 조건 | 대상 | 참일 때 |
|---|---|---|
| `sdn_quorum_lost` | SDN | NB 또는 SB에 리더를 알리는 중앙이 없거나, 리더·팔로어인 중앙이 과반 미만. 오프라인 노드의 중앙은 모름으로 센다(orbivisord를 다시 켜도 OVN 중앙은 돈다) — 모름을 모두 살아 있다고 쳐도 과반 미만일 때만 울리고, 그 사이는 단계를 그대로 둔다. 정말 죽은 노드는 `node_offline`·`sdn_central_down`이 알린다 |
| `sdn_central_down` | 노드 | 중앙의 NB·SB 가운데 하나가 꺼짐·후보이거나 노드가 오프라인 |
| `sdn_chassis_down` | 노드 | 온라인 chassis 노드의 ovn-controller가 꺼짐·구성 중 |
| `sdn_gateway_unavailable` | 라우터 | 바깥이 있는데 게이트웨이 후보가 없음, 또는 모든 후보가 오프라인 |
| `sdn_gateway_failover` | 라우터 | (이벤트) 게이트웨이 주인 노드가 바뀜 — 문구에 옛·새 노드. 주인이 없던 관찰을 지나 바뀌어도 잡고(같은 임기에서 마지막으로 안 주인과 견줌), 같은 라우터의 같은 넘김(A→B)은 규칙의 `repeat_secs` 안에 한 번만 보낸다(오가는 BFD) |
| `sdn_sync_failed` | SDN | OvnSync 오류, 또는 300초 넘게 동기화 없음, 또는 잠금 표가 맞지 않는 노드 — 문구에 실패한 묶음 |
| `sdn_physnet_not_ready` | 노드 | 설정한 physnet(옮기기 다리 `mig…` 포함)이 준비 안 됨 — 문구에 까닭 |
| `sdn_lb_member_down` | LB | 건강 검사 멤버 가운데 `offline`·`error`가 있음(LB마다 하나 — 문구에 멤버 목록). 프록시를 켰으면 프록시가 검사한 대상과 프록시 자신 |
| `sdn_lb_no_members` | LB | (계획 178) 리스너 하나의 대상이 모두 `offline`·`error`. 건강 검사를 하지 못하는 주소 대상이 있으면 울리지 않음 |
| `sdn_lb_autoscale_max` | LB | (계획 178) 자동 확장이 최대 수인데 늘림 기준이 정한 시간 넘게 이어짐 |
| `sdn_lb_certificate_expiring` | LB | (계획 178-3) TLS 리스너에 붙은 인증서가 `days`(기본 14)일 안에 끝나거나 이미 끝남(LB마다 하나 — 문구에 도메인 목록) |
| `sdn_lb_server_errors` | LB | (계획 178-4) 프록시가 지난 5분에 보낸 HTTP 답 가운데 5xx가 `percent`(기본 5)% 이상. 답이 20개보다 적으면 울리지 않음 |
| `sdn_auto_failed` | 노드 | (계획 92) 자동 관리자의 그 노드 일(첫 세우기·chassis·중앙 더하기)이 두 번 이상 잇달아 실패했거나 멈춤(영구 오류) — 문구에 시도·다음 시각·까닭과 다시 할 명령. 오프라인 노드는 모르는 것으로 둔다. 만들기는 모든 노드가 `sdn-builtin`을 알아야 함([자동 관리](#자동-관리-계획-92)) |

```bash
orbivisorctl alert rule add-sdn-defaults --target ops-mail       # 권하는 규칙을 한 번에(같은 이름은 그대로 둠)
orbivisorctl alert rule create gw --condition sdn_gateway_unavailable --for 30s --severity critical --target phone
```

- **권하는 묶음**(`add-sdn-defaults`, `POST /api/v1/alert-rules/sdn-defaults {targets}` → `{created, existing}`, 웹 SDN 보기의 "SDN 경보
  켜기"): `sdn-quorum-lost` critical 0초, `sdn-central-down`·`sdn-chassis-down` warning 60초, `sdn-gateway-unavailable` critical 30초,
  `sdn-gateway-failover` info(이벤트), `sdn-sync-failed` warning 120초, `sdn-physnet-not-ready` warning 60초, `sdn-lb-member-down` warning
  30초, `sdn-lb-no-members` critical 30초, `sdn-lb-autoscale-max` warning 0초(뒤의 둘은 모든 노드가 `lb-metrics`를 알 때만), `sdn-lb-certificate-expiring` warning 0초(모든 노드가 `lb-tls`를 알 때만), `sdn-lb-server-errors` warning 60초(모든 노드가 `lb-proxy`를 알 때만), 반복 4시간, 해제 알림. 만든 뒤는 보통 규칙이고 다시 불러도 안전하다(같은 이름이면 건드리지 않음 — 웹·CLI가 같은 서버 묶음을 부른다).
  SDN 정족수는 [기본 안전 규칙](cluster.md#기본-안전-규칙) `default-sdn-quorum-lost`가 맡으므로, 그 규칙이 있으면 `sdn-quorum-lost`는
  만들지 않고 `existing`에 넣는다(같은 사건에 경보 두 벌). 앞 판이 만든 권하는 그대로의 `sdn-quorum-lost`는 리더가 대상을 기본 규칙에
  옮기고 지운다(손으로 고친 것은 둠).
- **자동 관리면 저절로.** 자동 관리인 SDN이 `ready`이면(손으로 세운 SDN에 켰을 때도) 위 규칙을 대상 없이(화면에만) 한 번 깐다(같은 이름은 둠, 지운 것은 다시
  깔지 않음). `sdn_auto_failed`는 [기본 안전 규칙](cluster.md#기본-안전-규칙) `default-sdn-auto-failed`(warning, 0초)로 깔린다. 알림을 보내려면
  `alert rule attach-defaults --target …`(기본 안전 규칙)과 `add-sdn-defaults --target …`(같은 이름이면 그대로이므로, 대상은 `alert rule
  update`나 웹 규칙 화면에서 붙인다).
- **노드 거르기**(`--node`)는 대상이 노드인 조건(`central_down`·`chassis_down`·`physnet_not_ready`·`auto_failed`)에만 쓴다(나머지는 400).
- **리더가 바뀌면** 관찰 기반 조건(게이트웨이 넘김·LB 멤버)은 새 리더의 첫 관찰까지 평가하지 않고(거짓으로 풀지 않음), 넘김은 같은 임기의
  관찰끼리만 견준다. 대상이 사라진 firing 경보(라우터·노드를 지움, 중앙이 아니게 됨)는 해제로 알린다. 오프라인 노드의 `chassis_down`·
  `physnet_not_ready`는 모르는 것으로 둔다(`node-offline`이 알림).
- **잰 값(여러 노드 시험, 지속 시간 5초로 줄임).** LB 멤버 듣기 멈춤 → `sdn_lb_member_down` 11.5초, 게이트웨이 후보를 모두 빼면
  `sdn_gateway_unavailable` 9.5초(되돌리면 해제 62.6초 — 해제 대기 60초), 게이트웨이 노드의 ovn-controller 멈춤 → 넘김 확인 때
  `sdn_gateway_failover`("moved from c2 to c3")와 `sdn_chassis_down`이 이미 와 있음, 중앙 컨테이너 죽이기 → `sdn_central_down` 17.0초.
  `sdn_quorum_lost`는 순수 시험 표로만 보았다(컨테이너 셋에서 중앙 둘을 죽이면 Orbivisor Raft도 정족수를 잃어 평가할 리더가 없다).

### 폴더 권한과 할당량

라우터·유동 IP·부하 분산기·옮기기는 **네트워크 폴더**에 산다(네트워크 폴더가 테넌트, [공간과 권한](folders.md)).

| 일 | 필요한 것 |
|---|---|
| 공급자 네트워크 만들기·바꾸기·지우기, 노드 `sdn`(physnet·게이트웨이) | 루트 `cluster.admin` |
| 라우터 만들기·바꾸기·지우기 | 라우터(만들기는 넣을 폴더)의 `network.config` |
| 라우터 인터페이스 더하기 | + 그 네트워크의 `network.config` — 그 네트워크의 모든 VM 기본 경로(DHCP `router`)가 라우터로 가므로 NIC 붙이기(`network.assign`)보다 크다 |
| 라우터 경로·바깥 바꾸기 | + 모든 인터페이스 네트워크의 `network.config` |
| 내 네트워크를 라우터에서 떼기 | 그 네트워크의 `network.config`(라우터 권한 없이 — `router detach`) |
| 라우터 바깥 정하기 | + 바깥 네트워크의 `network.assign` |
| 유동 IP 만들기·지우기 | 유동 IP 폴더의 `network.config` + 바깥 네트워크의 `network.assign`(주소를 직접 주면 유동 IP 범위 안 — 밖은 루트 `cluster.admin`) |
| 유동 IP 붙이기·떼기 | 유동 IP의 `network.config` + 대상 VM의 `vm.config`. 떼기는 유동 IP의 `network.config` **또는** 지금 붙은 VM의 `vm.config`(계획 67 — 유동 IP를 읽을 수 없어도 VM 주인이 뗄 수 있다) |
| 부하 분산기 만들기·바꾸기·지우기 | LB(만들기는 폴더)의 `network.config` + VIP 네트워크의 `network.assign`(지우기는 LB의 `network.config`만) |
| LB 자동 확장 | LB의 `network.config` + 원본 VM의 `vm.clone`·`vm.config` + 그 폴더의 `vm.create`·`vm.power`·`vm.delete` + 원본이 쓰는 풀·네트워크 권한. 울타리 토큰은 못 한다 |
| LB 멤버 | NIC 멤버는 + 그 VM의 `vm.config`(남의 VM으로 트래픽을 보내지 않게), 주소 멤버는 + 그 서브넷 네트워크의 `network.assign` |
| LB 바깥 VIP | + 공급자 네트워크의 `network.assign`(유동 IP 범위 밖 주소는 루트 `cluster.admin`) |
| NIC `qos` | VM의 `vm.config` |
| 옮기기 만들기·시작·끝내기·되돌리기 | 원본 네트워크의 `network.config` + 대상의 `network.assign` + 옮길 VM마다 `vm.config`(멈춤·지우기는 네트워크 권한만) |
| OVN 잠금 켜고 끄기, SDN 경보 규칙 | 루트 `cluster.admin` |
| 보기 | `system.read`(라우터·유동 IP·네트워크·LB·옮기기·토폴로지). 다른 폴더의 VM은 이름을 감추고, 루트 `cluster.read`가 없으면 노드 이름도 감춘다. 오류 문구도 읽을 수 없는 라우터·유동 IP는 이름 없이 센다. `GET /routers`의 `routed`는 읽을 수 있는 네트워크 가운데 라우터 인터페이스인 것과 그 바깥(라우터 이름 없이)이다 — 웹이 읽을 수 없는 라우터 뒤의 NIC에도 유동 IP를 붙이게 한다 |
| 보안 그룹 | 지금 그대로(만들고 바꾸기는 admin) |

- 라우터·유동 IP·부하 분산기·옮기기에도 객체 grant를 준다(`/api/v1/grants`의 대상 `router/<id>`·`floating-ip/<id>`·`load-balancer/<id>`·
  `network-migration/<id>`, 웹의 행마다 권한 서랍).
- **할당량.** 네트워크 폴더에 `routers`·`floating_ips`와 계획 67의 `networks`·`load_balancers`(하위 트리의 수)를 둔다 — 공인 주소가
  테넌트에게 가장 귀한 것이라서다. **LB의 바깥 VIP는 `floating_ips`도 하나 쓴다**(공인 주소는 어떤 리소스가 잡든 같은 것 — LB에 바깥
  VIP를 붙이는 바꾸기도 센다). 옮기기는 세지 않는다. `ips` 차원은 두지 않는다: 오버레이 주소는 테넌트 자기 망의 것이고 공유 공급자 망의
  주소는 `floating_ips`와 관리자가 준 `network.assign`으로 이미 묶인다.
  VM 폴더에 주면 400("quota routers cannot be set on a vm folder"), 넘으면 409 `quota_exceeded`(Raft 상태 머신이 커밋 순서대로
  센다). `orbivisorctl folder quota set network:/tenant --routers 2 --floating-ips 8 --networks 10 --load-balancers 4`(`folder usage
  network:/tenant`), API `PATCH /api/v1/folders/{id}`의 `quota: {"routers": 2, "floating_ips": 8, "networks": 10, "load_balancers": 4}`, 웹
  네트워크 폴더 상세의 할당량 탭. `GET /api/v1/folders/{id}/usage`가 넷을 센다(0이면 칸이 없음). 계획 67 차원은 기능 `sdn-services` 뒤다.
- **옮기기.** `orbivisorctl folder members move network:/tenant router/r1 fip/web lb/web-lb`, 웹 네트워크 폴더의 내용 탭(라우터·유동 IP·LB도
  종류 칸과 함께 나오고 끌어 놓기·"폴더로 이동"), API `POST /api/v1/folders/{id}/members {"items": [{"kind": "router", "key":
  "r1"}, {"kind": "floating-ip", "key": "web"}]}`. 객체 grant도 CLI가 받는다(`orbivisorctl grant add --user bob --role operator --on router/r1`).

### MTU: 바깥에서 들어오는 큰 패킷

오버레이 네트워크의 MTU는 1442, 공급자 네트워크는 1500이다. 안 → 밖은 게스트가 1442를 알고 있어 문제가 없다. **밖 → 안의
1500바이트 DF(조각내지 말 것) 패킷은 ICMP "Frag Needed" 없이 조용히 버려진다** — OVN 24.03의 `gateway_mtu`는 게이트웨이
포트로 **나가는** 패킷만 재기 때문이다(GitHub `ovn` 작업의 탐침: 바깥 이름공간에서 유동 IP로 보낸 DF 1500 ping이 답도 ICMP도
없이 사라짐). 그래서 경로 MTU 찾기가 그 방향에서 되지 않는다.

- **TCP는 대개 괜찮다.** 안쪽 VM이 연결을 맺을 때 MSS 1402를 알리므로 밖의 상대가 그보다 큰 조각을 보내지 않는다.
- **막히는 것.** 큰 UDP(DNS over UDP의 큰 답, 일부 VPN·스트리밍), DF를 켠 큰 ICMP, MSS를 무시하는 장비 뒤의 TCP.
- **고치는 길**(하나를 고른다):
  1. **물리 망(underlay) MTU를 오버레이 + 58 이상으로**(예: 1558 — 점보 프레임이면 underlay 9000, 오버레이 네트워크 `--mtu 8942`)
     올려, 바깥 1500 패킷이 안쪽에 그대로 들어가게 한다. 가장 깨끗하다.
  2. **공급자 네트워크 MTU를 오버레이에 맞춰 줄인다**(`network create ext … --mtu 1442`, 물리 라우터의 그 인터페이스 MTU도 함께).
  3. 물리 라우터·방화벽에서 TCP MSS를 1402로 고정(MSS clamping)하고 UDP 큰 패킷은 받아들인다.

### Neutron·Proxmox SDN·NSX와 견주기

| | OpenStack Neutron ML2/OVN | Proxmox VE 8 SDN | VMware NSX 4 | Orbivisor 계획 66 |
|---|---|---|---|---|
| 라우터 | OVN 분산 라우터(에이전트 없음) | 라우터 객체 없음. simple 영역은 노드 브리지 게이트웨이, EVPN은 VRF·출구 노드(FRR) | Tier-1/Tier-0: 호스트의 분산 라우터 + Edge의 서비스 라우터 | OVN 분산 라우터 + 분산 게이트웨이 포트 |
| 외부 연결 | `localnet` + `ovn-bridge-mappings`(NIC를 OVS 브리지로) | 노드 브리지(관리자 구성) | Edge 업링크, VLAN 세그먼트 | `localnet` + 노드 physnet(관리자 Linux 브리지에 veth, NIC는 그대로) |
| 게이트웨이 HA | `HA_Chassis_Group` 우선순위 + BFD, "가장 덜 쓴 chassis" 스케줄러 | EVPN 출구 노드 여럿(BGP 경로) | Edge 클러스터 액티브·스탠바이(BFD) | `HA_Chassis_Group` 라우터마다, 관리자 우선순위 + HRW로 흩음(상태 없음) |
| SNAT | 게이트웨이 chassis | 영역의 SNAT 선택(노드 iptables) | SR의 NAT | 게이트웨이 노드(OVN `snat`) |
| 유동 IP | `dnat_and_snat`, 전역 스위치로 분산(외부 망 없는 계산 노드면 끊김) | 없음 | NAT 규칙(Edge, 중앙) | 리소스, VM 노드에 physnet이 있으면 **저절로** 분산, 아니면 중앙 |
| IPv6 | RA·DHCPv6, NAT 없음 | DHCP는 IPv4 위주 | SLAAC·DHCPv6 서버 | RA·DHCPv6(SLAAC·상태 있음·없음), EUI-64 IPAM, NAT 없음 |
| 방화벽 뜻 | 허용만·순서 없음(그룹의 합집합) | pve-firewall(SDN과 따로, 순서 있는 규칙) | 분산 방화벽: 범주별 순서대로 처음 맞는 규칙 | 보안 그룹 그대로(순서대로 처음 맞는 규칙, drop 규칙) — 단순 NIC와 같은 리소스·뜻 |
| 테넌트·할당량 | 프로젝트, 라우터·유동 IP 할당량 | 없음 | 프로젝트·VPC | 네트워크 폴더, 할당량 `routers`·`floating_ips` |
| 설치·운영 | 배포 도구가 따로 | 내장(SDN은 FRR 따로) | NSX Manager·Edge VM | orbivisord가 OVN 설치, physnet·게이트웨이는 노드 설정 한 줄 |
| 정책 경로·서비스 삽입 | 정책 경로 없음(포트 쌍 SFC는 networking-sfc, ML2/OVN 지원 적음) | 없음 | 정책 기반 라우팅·서비스 삽입(Partner SVM) | 라우터 정책(계획 139-3): 들어온 네트워크·주소·프로토콜로 reroute·drop·allow, 들어온 네트워크로 이어 체이닝 |

### 부하 분산·QoS·옮기기: Octavia·Proxmox·NSX와 견주기

| | OpenStack Octavia(Amphora / OVN 공급자) | Proxmox VE 8 | VMware NSX 4(NSX ALB·NSX LB) | Orbivisor 계획 67 |
|---|---|---|---|---|
| LB 모양 | Amphora: 테넌트마다 HAProxy 서비스 VM(액티브·스탠바이), L7·TLS. OVN 공급자: NB `Load_Balancer`, L4만 | 없음(사용자가 HAProxy VM) | Edge의 서비스 라우터(L4·L7), NSX ALB는 서비스 엔진 VM | OVN 내장 `Load_Balancer`(OVN 공급자와 같은 자리), L4 TCP·UDP |
| 데이터 길 | Amphora는 VM을 지남. OVN 공급자는 클라이언트 chassis에서 분산 DNAT | — | Edge 노드에 모임 | 클라이언트 chassis에서 분산 DNAT, 바깥 VIP만 게이트웨이 chassis |
| 건강 검사 | Amphora: HTTP·TCP 따위. OVN 공급자: TCP·UDP(서비스 모니터, 네트워크마다 `ovn-lb-hm` 포트) | — | 능동·수동 모니터, L7 | TCP·UDP 서비스 모니터, LB·네트워크마다 출발 주소, 멤버 SG 경고 |
| 넘김 | Amphora 짝 VRRP, OVN 공급자는 모니터 + 게이트웨이 HA | — | Edge 액티브·스탠바이 | 죽은 멤버 빼기 3.6~4.4초(간격 2초·fall 2 측정), 바깥 VIP는 게이트웨이 HA(GARP로 1.3초) |
| 바깥 주소 | 유동 IP를 VIP 포트에 붙임 | — | VIP를 Tier-0/1에 광고 | LB의 `external` 칸(유동 IP 범위·`floating_ips` 할당량), SNAT 없음 |
| 운영 부담 | Amphora 이미지·업그레이드·자원 셈 | — | Edge·서비스 엔진 VM | NB 행뿐(VM·에이전트 없음) |
| QoS | Neutron QoS 정책(대역폭·DSCP·최소 대역폭) | NIC `rate`(tc, 속도만) | 세그먼트 프로필(셰이핑·DSCP) | NIC 칸: 속도·버스트·DSCP(SDN), 단순 NIC도 tc 속도 — 같은 폴리싱 뜻 |
| 네트워크 옮기기 | 없음(사용자가 포트를 바꿈) | 실행 중 브리지 바꾸기(NIC마다 손으로) | Migration Coordinator(단계별·되돌리기, VLAN → 세그먼트 다리) | 미리 보기 계획, 주소 가져가기, VM마다 offline·live·restart, `l2gateway` 다리, 되돌리기, 끝내며 라우터 붙이기 |
| 제어 평면 접근 | SB RBAC(`ovn-controller` 역할) | — | 관리자·전송 노드 인증서 | SB RBAC + northd 특권 포트 + Raft 멤버십을 따르는 주소 허용 목록(지운 노드 1.1초에 끊김) |

**고르지 않은 것.** L7(HTTP 규칙·TLS 종료·쿠키 고정)·SCTP·IPv6 VIP는 넣지 않았다 — 서비스 VM이 필요하거나(L7) OVN 서비스 모니터가 IPv4만이라서다.
L7이 필요하면 LB 뒤에 HAProxy VM을 둔다. 최소 대역폭 보장은 스케줄러의 대역폭 셈이 필요해 나중이다.

### OvnSync: Raft에서 OVN으로

API는 Raft만 쓰고 OVN을 부르지 않는다. **리더의 `OvnSync`**가 Raft의 SDN 네트워크·서브넷·VM NIC·라우터·유동 IP·보안
그룹·부하 분산기·옮기기 다리를 NB의 행(`Logical_Switch`·`Logical_Switch_Port`·`DHCP_Options`, 계획 66부터 `Logical_Router`·라우터
포트·정적 경로·`NAT`·`HA_Chassis_Group`·`Port_Group`·`ACL`, 계획 67부터 `Load_Balancer`·`Load_Balancer_Health_Check`·`QoS`·`l2gateway`
포트)으로 그려 지금 NB와 다른 것만 쓴다. 트랜잭션은 그룹 목록 Port_Group마다 → LB마다 → 네트워크마다(QoS 행·다리·LB 붙이기 포함) →
라우터마다 → 지울 것 차례이고, 하나가 실패해도 다른 것은 쓰인다(`sync`의 오류가 그 이름을 댄다 — 실패한 묶음은 경보
`sdn_sync_failed`의 문구에도). Network·Vm·Sdn·Router·FloatingIp·SecurityGroup·LoadBalancer·NetworkMigration이 바뀌거나 노드의 게이트웨이 우선순위·유지보수·준비된 physnet이 바뀌면 0.5초
모아 한 번, 리더가 된 직후, 그리고 60초마다(누가 NB를 고쳐도 되살린다) 돈다. NB는 다시 만들 수 있는
파생물이다 — 지워도 다음 차례에 되살아난다. 리더 OvnSync는 차례 뒤와 10초마다 게이트웨이 주인·LB 멤버 건강을 읽어 경보 엔진에 넘긴다
(Raft에 쓰지 않음). LB·QoS·다리를 쓰지 않으면 NB 행은 계획 66과 같다.

- **주인 표시.** Orbivisor가 만든 NB 행은 `external_ids:orbivisor:cluster=<클러스터 태그>`를 갖고, OvnSync는 그런 행만 바꾸고
  지운다. 관리자가 `ovn-nbctl`로 만든 행은 남는다.
- **강제 차단.** 쓰기마다 NB_Global의 토큰 `"<Raft 임기>:<인덱스>"`를 `wait`으로 확인하고 올린다. 더 큰 임기의 토큰을 본 옛 리더는
  쓰지 않는다. 그래서 리더가 바뀌는 순간에도 낡은 상태가 새 리더의 쓰기를 덮지 못한다.
- **동기화 보기.** `sdn status`의 `sync`(임기·인덱스·시각·오류, `nb_cfg`와 chassis가 따라잡았는지 — "caught up"이면 모든
  chassis가 반영함), 웹 SDN 보기의 "마지막 동기화".

### 버전이 섞인 클러스터

모든 SDN 칸(`Sdn` 리소스, 네트워크의 `sdn`·`subnets`, NIC `ips`, 노드 `status.sdn`, Task `sdn-*`)은 기능 `sdn` 뒤에 있다.
**클러스터의 모든 노드를 이 버전으로 올리기 전에는** `/sdn` 쓰기, SDN 네트워크 만들기, NIC 주소가 409 `cluster_upgrading`이고,
노드는 `status.sdn`을 쓰지 않는다(옛 노드가 새 칸을 읽지 못하므로). 올린 뒤에도 SDN을 켜기 전에는(`sdn init`·`sdn enable`) OvnSync와 에이전트가
쉬어서 SDN을 쓰지 않는 클러스터는 지금과 바이트까지 같다(꾸러미도 찾지 않는다).

계획 66의 칸(공급자 네트워크, 서브넷 `floating`·`ipv6-mode`, 노드 `spec.sdn`과 `status.sdn.physnets`·`gateway`, 라우터, 유동
IP, 네트워크 폴더 할당량 `routers`·`floating_ips`, SDN NIC의 보안 그룹)은 기능 **`sdn-routing`** 뒤에 있다 — 모든 노드가 알리기
전에는 409 `cluster_upgrading`이다. 라우터·공급자 네트워크·`ipv6-mode`·SDN NIC 그룹을 쓰지 않으면 OvnSync가 계획 65와 같은
NB 행을 쓰고(업그레이드가 NB를 건드리지 않는다) 단순 NIC의 nftables 규칙 글도 바이트 그대로다.

계획 67의 칸(부하 분산기, 옮기기, NIC `qos`, OVN 잠금, SDN 경보 조건, 네트워크 폴더 할당량 `networks`·`load_balancers`)은 기능
**`sdn-services`** 뒤에 있다 — 모든 노드가 알리기 전에는 409 `cluster_upgrading`이고, 노드는 `status.qos`·잠금 상태를 쓰지 않는다.
LB·QoS·옮기기를 쓰지 않으면 NB 행, QoS 없는 VM의 tap 명령, nftables 글, cloud-init 씨앗이 바이트 그대로이고, 잠금을 켜지 않은 클러스터의
OVN 단위도 그대로다.

계획 92의 칸(`SdnSpec.auto`·`SdnStatus.auto`, 경보 조건 `sdn_auto_failed`, Task 실패 코드 `sdn_unsupported_host`·`sdn_foreign_ovn`·
`sdn_release_mismatch`·`sdn_no_ovn_packages`, `PUT/DELETE /sdn/auto`·`DELETE /sdn`)은 기능 **`sdn-builtin`** 뒤에 있다 — 모든 노드가 알리기 전에는
켜기가 409 `cluster_upgrading`이고 자동 관리자는 쉰다. `auto`가 없는 Sdn은 바이트 그대로이고 자동 관리자는 아무것도 만들지 않는다(손으로 세운 SDN,
SDN 없는 클러스터). [업그레이드 길](#자동-관리-계획-92)은 미리 보기 뒤 켜기다.

계획 107의 칸(`NetworkZone` 리소스·영역 꼴 만들기는 기능 **`network-zones`**, 브리지·VXLAN 네트워크의 서브넷·NIC 주소·경보 조건 `dhcp_failing`은
**`kernel-ipam`**)도 모든 노드가 알리기 전에는 409 `cluster_upgrading`이다. 노드별 기능 `kernel-dhcp`(Linux 노드)는 배치 조건이다 —
[요구와 버전이 섞인 클러스터](#요구와-버전이-섞인-클러스터).

### 보안

- **OVN 연결은 모두 클러스터 CA mTLS다.** NB·SB·Raft 포트는 `pssl`만 열고(평문 `ptcp` 없음) 노드 인증서
  (`/etc/orbivisor/ovn/{ca.crt,node.crt,node.key}`, `{data_dir}/pki`의 사본, 0600 root, 디렉터리 0700)로 서로 확인한다. 이 클러스터의
  노드 인증서가 없으면 NB·SB에 붙을 수 없다(다른 CA의 인증서·인증서 없음·평문은 거절 — `ovn` CI 작업이 본다). 노드 인증서가
  다시 서명되면 에이전트가 사본을 바꾼다.
- OVS·OVN 서버는 상대 인증서의 CA만 보고 이름은 보지 않는다. Orbivisor의 OVSDB 클라이언트(OvnSync)는 서버 인증서의 이름도
  중앙 주소·노드 주소와 견준다.
- 로컬 `punix` 소켓(`/run/orbivisor/ovn/{nb,sb}.sock`)은 root만 쓴다.
- Geneve(UDP 6081)는 VXLAN처럼 평문이다. 믿을 수 없는 망을 지나면 [노드 간 암호화](#노드-간-암호화)를 켠다.
- **잠금을 켜면**(새 클러스터의 기본) chassis는 SB에서 자기 행만 쓰고, northd만 특권 포트를 쓰며, 지운 노드는 인증서가 살아 있어도 붙지
  못한다([OVN 접근 잠금](#ovn-접근-잠금)). 계획 65·66으로 세운 클러스터는 `sdn lockdown on`을 할 때까지 chassis가 SB의 다른 chassis 행도
  쓸 수 있다.

### 문제 풀기

```bash
# NB 보기(중앙 노드에서, root). 팔로어의 소켓에는 ovn-nbctl의 기본(--leader-only)이 붙지 못한다 — 리더 노드에서 하거나:
ovn-nbctl --db=unix:/run/orbivisor/ovn/nb.sock --no-leader-only show
ovn-sbctl --db=unix:/run/orbivisor/ovn/sb.sock --no-leader-only show          # chassis와 포트 바인딩
ovs-appctl -t /run/orbivisor/ovn/nb.ctl cluster/status OVN_Northbound          # NB Raft(SB는 sb.ctl·OVN_Southbound)
ovn-appctl -t ovn-controller connection-status                          # chassis가 SB에 붙었나
ovs-vsctl list Open_vSwitch . | grep external_ids                       # system-id·ovn-remote·encap
ovs-vsctl --columns=name,external_ids list Interface             # VM tap의 iface-id(논리 포트)·ovn-installed
journalctl -u orbivisor-ovn-nb -u orbivisor-ovn-sb -u orbivisor-ovn-northd; less /var/log/orbivisor/ovn-nb.log
# 라우터·NAT·게이트웨이(계획 66). 이름은 opl-r-<라우터 id>, 바깥 포트 opl-gw-<라우터 id>, HA 그룹 opl-ha-<라우터 id>
ovn-nbctl --db=unix:/run/orbivisor/ovn/nb.sock --no-leader-only lr-list
ovn-nbctl --db=unix:/run/orbivisor/ovn/nb.sock --no-leader-only lr-nat-list opl-r-<id>
ovn-nbctl --db=unix:/run/orbivisor/ovn/nb.sock --no-leader-only ha-chassis-group-list
ovn-nbctl --db=unix:/run/orbivisor/ovn/nb.sock --no-leader-only --bare get Logical_Router_Port opl-gw-<id> status:hosting-chassis
ovn-nbctl --db=unix:/run/orbivisor/ovn/nb.sock --no-leader-only acl-list opl_<태그>_<h16>    # 그룹 목록 Port_Group의 ACL
ovs-vsctl get Open_vSwitch . external_ids:ovn-bridge-mappings                # 노드의 physnet 매핑
ip -br link show master vmbr1                                                # 관리자 브리지에 매단 veth oplp…b
# 부하 분산·QoS(계획 67). LB 행은 opl-lb-<LB id>-<tcp|udp>
ovn-nbctl --db=unix:/run/orbivisor/ovn/nb.sock --no-leader-only lb-list
ovn-sbctl --db=unix:/run/orbivisor/ovn/sb.sock --no-leader-only list Service_Monitor    # 멤버 건강(online·offline)
ovn-nbctl --db=unix:/run/orbivisor/ovn/nb.sock --no-leader-only qos-list opl-<네트워크 id>
tc filter show dev <tap> ingress; tc filter show dev <tap> egress            # 단순 NIC의 police(pref 49152)
# 잠금(계획 67)
ovs-appctl -t /run/orbivisor/ovn/sb.ctl ovsdb-server/list-remotes                  # 잠겼으면 pssl:6642·pssl:6645·punix
nft list table inet opl_ovn_<태그>                                            # 허용 집합 members·centrals·geneve
# 옮기기 다리(계획 67). 포트 opl-l2gw-<옮기기 id>, 다리 노드의 매핑 mig<h8>
ovn-nbctl --db=unix:/run/orbivisor/ovn/nb.sock --no-leader-only lsp-list opl-<대상 네트워크 id> | grep l2gw
```

- `sdn status`의 CHASSIS가 `down`이면 ovn-controller가 SB에 붙지 않은 것이다(중앙에 닿는지, TCP 6642). `configuring`은 붙었으나
  SB에 chassis 행이 아직 없는 것이다.
- VM이 주소를 받지 못하면 `network ips`의 UP을 본다. `no`면 포트가 바인딩되지 않았다(chassis 상태, orbivisord 로그의 "port
  not bound" 경고). 게스트가 서브넷의 DHCP를 켰는지, 게스트 안 MTU가 1442 이하인지 본다.
- `sdn status`의 동기화가 멈춰 있고 리더 orbivisord 로그에 "fence token from a newer Raft term" 오류가 차례마다 나오면 NB에
  지금 Raft보다 큰 임기의 토큰이 남은 것이다(Orbivisor 클러스터를 새로 세우고 OVN DB는 둔 경우). NB 리더에서
  `ovn-nbctl remove NB_Global . external_ids orbivisor:<태그>:fence`로 지운다.
- 배포판 단위를 되살리려면 `/etc/orbivisor/ovn/distro-units`의 단위를 `systemctl unmask`·`enable`한다(Orbivisor 단위를 먼저 멈춘다).
- **physnet이 준비되지 않음.** `node sdn NODE`의 오류를 본다: 브리지 이름이 틀렸거나 없음(`ip link show vmbr1`), 같은 physnet이
  남의 OVS 브리지에 매핑됨(`ovn-bridge-mappings`), 노드가 chassis가 아님(`sdn chassis install`).
- **라우터가 밖에 닿지 않음.** `router get`의 경고("no gateway node has physnet … ready" — 게이트웨이 후보가 없음)와 ACTIVE 노드를
  본다. 물리 라우터에 돌아오는 경로가 있는지(SNAT를 끈 IPv4, 모든 IPv6), 게스트가 기본 경로를 받았는지(DHCP 갱신 전이면 다시
  받기) 본다.
- **유동 IP가 `unrouted`.** 까닭(`fip get`)을 본다: NIC의 네트워크가 그 바깥의 라우터에 없음, NIC에 IPv4 없음, 게이트웨이 후보 없음.
- **보안 그룹을 바꾸자 SDN VM의 맺은 연결이 끊김.** 허용을 뺀 규칙에 걸린 연결은 OVN에서 끊기는 것이 뜻이다([SDN NIC의 보안
  그룹](#sdn-nic의-보안-그룹)).
- **밖에서 들어오는 큰 UDP·DF 패킷이 사라짐.** [MTU](#mtu-바깥에서-들어오는-큰-패킷).
- **LB 멤버가 `offline`인데 서비스는 산다.** 멤버 NIC의 보안 그룹이 검사 주소(`network ips`의 `lb-monitor` 행)에서 오는 것을 막는지
  본다(`lb get`의 WARNING). UDP 검사는 ICMP 포트 닿지 않음으로만 죽음을 안다.
- **VIP에 닿지 않음.** `lb get`의 `vip_state`·`external_state` 까닭(라우터 인터페이스가 아님, 게이트웨이 후보 없음)과 `lb-list`의 행을 본다.
  멤버가 하나도 없거나 모두 죽었으면 연결이 곧바로 거절된다.
- **QoS 측정이 제한보다 크다.** 처음 몇 초는 버스트다 — 앞을 빼고 길게 잰다. 단순 NIC 노드를 다시 띄운 뒤 tc가 어긋나 보이면 `vm hotplug`가
  맞춘다.
- **옮긴 VM이 주소를 잃음.** 원본 DHCP 서버가 다른 주소를 줬는지(다리를 건너 옴), 게스트가 고정 주소인데 계획이 `ipam`이었는지 본다.
  되돌리기(`network migration rollback`)는 언제든 된다.
- **잠금 켜기가 409 `lockdown_peers_outside`.** `--dry-run`의 밖 상대가 NAT 뒤 멤버면 그 출발 주소를 노드 underlay로 알리게 고치거나
  `--force`, 지운 노드면 그대로 켠다. 켠 뒤 노드가 붙지 못하면 `sdn status`의 잠금 줄과 그 노드의 `firewall`·오류를 본다. 밖 상대가
  `(Raft)`면 그 중앙이 Raft를 중앙 주소로 보내게(라우팅·출발 주소) 고친다 — 억지로 켜면 그 중앙이 표를 건 뒤 Raft가 끊긴 것을 보고 걷는다.
- **잠금 켜기 Task가 `could not keep its address allow-list … turned the OVN lockdown off again`으로 실패.** 그 중앙이 표를 건 뒤
  NB·SB Raft가 끊겨 표를 걷었고, Task가 잠금을 다시 껐다(에이전트가 되돌린다 — `sdn status`의 잠금 줄). `--dry-run`의 `(Raft)` 상대를
  보고 고친 뒤 `sdn lockdown on`을 다시 한다.
- **옮기기 만들기가 409 `migration_overlap`.** 같은 원본·같은 VM, 또는 다리를 놓는 같은 대상의 끝나지 않은 옮기기가 있다 — 끝내거나 되돌린 뒤,
  또는 `--no-bridge`로.

### 계획 67이 아직 하지 않는 것

- 부하 분산의 L7(HTTP 규칙·TLS 종료·쿠키 고정), SCTP, IPv6 VIP·건강 검사, 라우터 없는 네트워크·공급자 네트워크에 곧바로 둔 VIP, LB끼리
  VIP 나누기, `Load_Balancer_Group`.
- QoS 정책 리소스·네트워크 기본 QoS, 최소 대역폭 보장, 유동 IP QoS, 단순 NIC의 DSCP.
- SDN → 단순 옮기기(되돌리기만), VXLAN 장치를 통째로 OVN으로 바꾸기, 실행 중 단순 ↔ 단순 NIC 네트워크 바꾸기.
- OVN 잠금 다음: `Port_Binding` 주인 견주기 경보, 클러스터 CA 바꾸기·인증서 폐기, Geneve IPsec, NB 읽기 전용 원격.
- 토폴로지에서 끌어 놓아 잇기(라우터 인터페이스 만들기 따위), 노드·랙 배치(계획 70의 2.5D 클러스터 보기).
- 라우터끼리 잇기, 공급자 네트워크를 인터페이스로, 바깥 게이트웨이 여럿·ECMP, 포트 포워딩. (정책 경로는 계획 139-3 —
  [라우터 정책과 서비스 체이닝](#라우터-정책과-서비스-체이닝). 정책의 ECMP·L2 투명 서비스 삽입·체인 리소스는 아직 없다.)
- 보안 그룹을 폴더에(테넌트가 자기 그룹을 만듦), 관리자 정책 층. (다른 그룹을 원격으로 가리키는 규칙과 ACL 로그·맞은 수는 계획 89 —
  [흐름 관측과 보안 그룹 제안](flows.md).)
- 서브넷 `default_route: false`(SDN NIC 여럿인 VM), DNS 이름, 접두사 위임, BGP·EVPN 광고, OVN 연동(IC), physnet에 물리 NIC를
  직접, 하드웨어 오프로드·DPDK, SDN 끄기와 OVN 지우기, 중앙 자동 교체.

### 한계

- **꺼진 중앙을 내쫓아도 그 노드는 모른다.** 내쫓은 노드의 단위·DB는 그대로라, 되살리면 옛 OVN 서버가 다시 켜진다(클러스터는
  받지 않는다). "잔여 중앙 DB"로 보이므로 `sdn central remove`로 치운다.
- **여러 노드 시험은 컨테이너다.** chassis 셋 사이의 Geneve, 실제 OVN Raft 셋, 두 chassis 라이브 마이그레이션, 게이트웨이 넘김,
  노드 통째 죽음과 죽은 중앙의 실제 `cluster/kick`, 계획 67의 여러 chassis 보안 그룹(c1 → c3 ping이 그룹을 건 뒤 2.1초에 막힘, tcp 22는
  됨)·LB 넘김·바깥 VIP의 게이트웨이 넘김·Geneve 너머 QoS·VXLAN 원본 옮기기와 다리 노드 바꾸기·잠금과 지운 노드·경보는 GitHub
  `sdn-multinode` 작업(한 러너의 systemd 컨테이너 셋, 커널 하나)이 본다. 실제 하드웨어 장애의 넘김 시간, 실제 물리 VLAN 스위치와 그
  DSCP 처리, 높은 속도의 QoS 정확도(veth), 게스트 OS의 응답(게스트 없는 VM)은 보지 않았다.
- **연 라우터 서랍의 지금 게이트웨이, LB 목록의 멤버 건강, 토폴로지의 살아 있는 상태는 30초마다 읽는다**(OVN의 상태라 사건이 없다).
  라우터·유동 IP·LB·옮기기 목록은 계획 67부터 watch다.
- `vm get`은 NIC의 유동 IP를 따로 보이지 않는다(웹 하드웨어 표·`fip list`). 그래서 **유동 IP를 읽을 수 없는 VM 주인은 웹에서 그 유동 IP를
  찾을 길이 없다**(떼기 권한은 있음 — 키를 알면 CLI·API로).
- **보안 그룹 쓰기가 실패하면.** 한 그룹 목록의 Port_Group 쓰기가 계속 실패하면(같은 이름의 남의 Port_Group 따위) 그 목록을 쓰는
  네트워크의 포트 쓰기가 모두 실패한다(그 네트워크의 새 VM은 포트가 없어 켜지지 않음 — 닫힌 쪽으로 실패). 이미 있는 목록의 규칙을
  더 좁히는 쓰기가 실패하면 그 목록의 포트는 옛(더 넓은) 규칙에 남는다. 둘 다 `sdn status`의 동기화 오류로 보인다.
- **게이트웨이 표에 chassis 상태가 없다**(`sdn status`가 보인다). 넘김·chassis 꺼짐은 [SDN 경보](#sdn-경보)로 안다.
- "10초 안에 포트가 바인딩되지 않음" 경고는 orbivisord 로그에만 있고 API·웹에는 없다.
- 주소가 있는 NIC의 빠진 체계 채우기(`--fill`)는 CLI만이다. 주소 없는 NIC는 서브넷을 더할 때 서버가 채운다.
- 서브넷은 체계마다 하나, DHCP 릴레이·여러 서브넷·DNS 이름은 없다. 템플릿 배포 `--count` 2 이상에는 주소를 고를 수 없다.
- 원격 복제(계획 55)를 받는 클러스터에는 같은 이름의 SDN 네트워크가 있어야 하고, 주소가 겹치면 받기가 실패한다.
- 중앙 판은 첫 중앙의 OVN 판과 주·부 판이 같아야 한다(꾸러미를 올릴 때는 모든 중앙을 함께).
- **부하 분산.** VIP·건강 검사는 IPv4만, UDP 검사는 약하다. 죽은 멤버는 새 연결에서만 빠진다(맺은 연결은 그 멤버로 가다 끊김). VIP 네트워크는
  라우터 인터페이스여야 한다. LB는 복제·템플릿·원격 복제를 따라가지 않는다.
- **QoS는 폴리싱이다.** 넘는 패킷을 버리므로 UDP는 넘는 만큼 잃고 처음 몇 초는 버스트만큼 더 간다. 단순 NIC의 tc는 orbivisord를 다시 띄워도
  다시 맞추지 않는다(커널이 tap과 함께 들고 있음 — 어긋나면 `vm hotplug`).
- **옮기기.** cloud-init이 있는 VM은 instance-id가 바뀌어 다음 부팅에 인스턴스마다 하는 일(SSH 호스트 키 따위)을 다시 한다. 방식은 옮기기
  하나에 하나다. 켜진 VM이 chassis가 아닌 노드에 있으면 막힌다. 다리는 노드 하나를 지나고 넘김이 없으며, 살아 있는 다리 노드는 바꿀 수 없다
  (모두 되돌린 뒤 `--bridge-node`로 다시). 브리지·VLAN 원본의 MTU는 1500으로 본다.
- **잠금.** `Port_Binding`·`MAC_Binding`·`FDB` 가로채기는 OVN이 막지 않는다. NB는 여전히 모든 멤버 노드가 쓴다. 미리 확인은 집합 밖 상대가
  하나라도 있으면 막는다(`--force`). 계획 65·66으로 세운 클러스터는 켤 때까지 잠기지 않는다.
- **경보.** `sdn_quorum_lost`는 순수 시험으로만 보았다. 넘김 이벤트는 리더가 바뀐 직후의 첫 관찰과 견주지 않는다.
- **토폴로지.** 네트워크 200·VM 2000을 넘으면 폴더로 거르거나 VM을 감추라는 띠가 뜬다(접기가 기본이라 네트워크마다 카드는 많아야 약 24장).
  여러 라우터에 붙은 네트워크는 처음 라우터 밑에만 그려 둘째 라우터와 이어진 선이 없다(밝히기에서만 보인다).
