# 계획 107 설계: 네트워크 영역 — 영역 → 네트워크 → 서브넷, 모든 네트워크에 IPAM·내장 DHCP

상태: 설계(2026-12-15). 주인 요청(2026-12-15): "브리지·VXLAN·SDN(OVN)·외부(공급자)로 나뉜 네트워크를 SDN으로 통합해 관리하고, DHCP와
고정 IP 넣기도 VMware·Proxmox처럼 더 좋은 방법으로". 주인 결정: Proxmox SDN처럼 **커널 기반 내장 SDN을 기본으로, OVN은 고급 영역으로
남긴다**(OVN 수준을 다시 만들지 않는다 — 12-07 계획 92 설계의 결정과 같다). 주인 지침 "추천방식으로 끝까지 진행" — 물음은 권고안으로
정했다(§12).

## 1. 지금과 목표

### 1.1 지금(main `721f2e7d`)
- `NetworkSpec`(`crates/orbivisor-types/src/network.rs:43`)은 종류 칸이 따로 논다: `bridge`(+`vlan`)·`vxlan{vni}`·`sdn{provider?}` 가운데 꼭
  하나(`KindRequired` :308). 만든 뒤에는 SDN 서브넷 말고 바꿀 수 없다(`PATCH` 409 `network_immutable`, `orbivisor-api/src/sdn.rs:1212`).
- 서브넷·IPAM·DHCP·고정 IP는 **SDN(OVN) 네트워크에만** 있다: `SubnetsWithoutSdn`(:356), IPAM `sdn_network()`(`orbivisor-api/src/ipam.rs:205`),
  NIC `ips`는 400 `ips_without_sdn`(:262), cloud-init `sdn_subnets`(`orbivisor-reconciler/src/resolve.rs:627`). IPAM 알고리즘(`orbivisor-types/src/ipam.rs`)
  자체는 OVN과 무관하다 — `Subnet`을 받을 뿐이다.
- 브리지·VXLAN(이 문서의 "커널 네트워크")은 순수 L2다: 주소는 바깥 DHCP나 VM마다 손으로 넣는 cloud-init 고정 주소뿐. DHCP·NAT·netns
  코드는 OVN 밖에 없다. nftables 방화벽(`orbivisord/src/firewall.rs`, 보안 그룹을 건 커널 NIC만)은 MAC 위조만 막고 IP 위조는 막지 않는다
  (`orbivisor-driver/src/firewall.rs:212`).
- 웹 만들기(`web/src/networks/create/NetworkCreate.tsx`)는 첫 칸이 종류 카드 넷(브리지·VXLAN·SDN(OVN)·외부(공급자)) — 종류마다 칸이 다르고,
  서브넷 칸은 SDN·공급자에서만 보인다. VM NIC의 고정 IP 칸(`vb-ips`·`nic-*-ips`)도 SDN NIC에서만, 커널 NIC는 cloud-init 칸에 손으로 넣는다.
- OVN은 새 클러스터에서 기본으로 켜진다(계획 92 — `cluster init`, chassis 자동 설치). 업그레이드한 클러스터·꾸러미를 못 받는 곳은 OVN이 없다.

### 1.2 목표
1. **영역(zone)**: 네트워크가 "어디에 어떻게 펼쳐지나"를 영역 하나로 묶는다(Proxmox SDN zone, NSX transport zone). 종류 넷 — 커널 `bridge`
   (노드의 Linux 브리지, VLAN 태그)·커널 `vxlan`(노드 사이 터널)·OVN `overlay`(Geneve)·OVN `physnet`(물리망, flat·VLAN). 관리자가 한 번
   만들어 두면(이미 있는 네트워크의 영역은 저절로 생긴다) 사용자는 **영역 + 이름 + 태그 + 주소**만 고른다.
2. **모든 네트워크에 서브넷**: 커널 네트워크도 서브넷(CIDR·게이트웨이·DNS·풀)을 갖고, NIC마다 IPAM이 주소를 정해 둔다(`NicSpec.ips`, SDN과 같은
   칸·같은 겹침 키). 주소 주기는 서브넷마다 셋 — **DHCP**(내장)·**고정**(cloud-init으로 넣음)·**관리 안 함**(서브넷 없음, 지금처럼 바깥 DHCP).
3. **내장 DHCP(Rust, 꾸러미 없음)**: 커널 네트워크의 DHCP 서브넷은 orbivisord가 **VM tap 위에서** 그 NIC의 정해 둔 주소로만 답한다(OVN의
   포트별 native DHCP와 같은 모양). 바깥 LAN·다른 노드로 나가지 않으므로 물리망의 기존 DHCP와 부딪히지 않는다.
4. **포트 보안**: 주소가 정해진 커널 NIC는 nftables로 MAC·IP(ARP 포함) 위조를 막는다 — OVN `port_security`와 같은 보장.
5. **한 흐름의 화면**: 네트워크 만들기 = 영역 → 이름·태그 → 주소(DHCP/고정/관리 안 함) → 폴더. 영역 화면(목록·만들기)은 관리자용. VM NIC는
   서브넷이 있는 네트워크면 종류와 상관없이 "주소: 자동/직접 입력"을 보인다.

### 1.3 하지 않는 것(§11)
- 커널 영역의 라우터·SNAT·유동 IP·네트워크 사이 라우팅(OVN `overlay`·`physnet` 영역과 라우터가 한다), EVPN·BGP, QinQ.
- 커널 네트워크의 IPv6 DHCP·RA(IPv6 서브넷은 고정만), DHCP 릴레이, DNS 서버.
- 영역 사이 네트워크 옮기기(계획 67 단순 → SDN 옮기기는 그대로 쓴다), 영역별 노드 부분 집합(모든 노드가 모든 영역).
- OVN 꾸러미 번들(계획 92의 B안 — 이 계획 밖).

## 2. 영역(NetworkZone)

### 2.1 리소스
새 Raft 종류 `Kind::NetworkZone`(경로 `/network-zones`, 이름은 네트워크 이름 규칙과 같음, 폴더 없음 — 클러스터 전체).

```rust
pub struct NetworkZoneSpec {
    pub backing: ZoneBacking,          // 만든 뒤 바꿀 수 없다
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// 새 네트워크의 기본 MTU(vxlan·overlay만, 1280~9000). 없으면 종류 기본(1450·1442).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtu: Option<u16>,
    /// 태그를 자동으로 고를 범위(bridge·physnet은 VLAN 1~4094, vxlan은 VNI). 없으면 종류 전체.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<TagRange>,        // {start, end} 양 끝 포함
}

#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ZoneBacking {
    Bridge { bridge: String },          // 노드마다 같은 이름의 Linux 브리지(예: vmbr0)
    Vxlan,                              // 커널 VXLAN(모든 노드)
    Overlay,                            // OVN Geneve
    Physnet { physnet: String },        // OVN 물리망(노드 physnet 매핑은 지금처럼 NodeSpec.sdn.physnets)
}
```
- 상태(`NetworkZoneStatus`)는 비어 있다 — 화면·API가 노드 상태에서 셈해 보인다(§2.4).
- Raft 겹침 키 `zone-backing` = `bridge/<bridge>`·`vxlan`·`overlay`·`physnet/<physnet>` — 한 뒷받침에 영역 하나(이름 둘이 같은 브리지를 가리키면
  화면이 헷갈린다). 그래서 `vxlan`·`overlay` 영역은 클러스터에 하나씩이다.
- 권한: 읽기 `SystemRead`, 쓰기는 루트 `cluster.admin`(브리지·physnet을 고르는 것은 노드 설정이다 — 지금 bridge·provider 네트워크 만들기와 같다).
  지우기는 그 영역의 네트워크가 없을 때만(409 `zone_in_use`).
- 기능 `network-zones`(모든 노드가 알릴 때만 쓰기, 409 `cluster_upgrading`).

### 2.2 네트워크와 영역 잇기 — 저장하지 않고 셈한다
네트워크 스펙에 영역 칸을 **두지 않는다**. 영역은 네트워크의 뒷받침 칸에서 셈한다(순수 `NetworkSpec::zone_key() -> String`):
`bridge` 네트워크 → `bridge/<bridge>`, `vxlan` → `vxlan`, `sdn` 공급자 없음 → `overlay`, 공급자 → `physnet/<physnet>`.
- 까닭: 네트워크를 이름으로 가리키는 곳이 많고(NIC·라우터·유동 IP·LB·옮기기·Raft `ip` 키) 스펙은 만든 뒤 바뀌지 않는다. 칸을 더하면
  모든 기존 네트워크를 다시 써야 하고(옛 노드가 못 읽는 판 섞임), 칸과 뒷받침이 어긋날 수 있다. 셈하면 기존 네트워크·reconciler·
  overlay 에이전트·OvnSync·스케줄러가 **바이트까지 그대로**다.

### 2.3 이미 있는 네트워크의 영역 — 리더가 채운다
리더의 `ZoneKeeper`(30초마다, 기능 `network-zones`가 모든 노드에 있을 때만): 네트워크의 `zone_key`마다 그 키의 영역이 없으면 만든다 —
이름 `bridge-<bridge>`·`vxlan`·`overlay`·`physnet-<physnet>`(이름이 이미 쓰였으면 `-2`…), 설명 "자동으로 만든 영역". 또한 SDN이
`Ready`인데 `overlay` 영역이 없으면 만든다(빈 클러스터에서도 사용자가 바로 고를 수 있게). 겹침 키로 동시 만들기는 하나만 이긴다(멱등).
사용자가 지운 자동 영역은 그 영역의 네트워크가 남아 있으면 다시 생긴다(지우기가 409라 실제로는 네트워크를 먼저 지워야 한다).

### 2.4 영역의 상태(셈)
`GET /network-zones`·`/network-zones/{name}`은 스펙에 더해 셈한 값을 돌려준다(`status`를 저장하지 않고 응답에 붙임, 응답 타입 `NetworkZoneView`):
- `networks`: 그 영역의 네트워크 수.
- `nodes_ready`·`nodes_total`(위트니스 빼고): bridge는 노드 `status.bridges`에 그 이름이 있는 노드, vxlan은 underlay가 있는 노드, overlay는
  chassis `ready`, physnet은 그 physnet이 `ready`인 노드.
- `vlan_aware`(bridge만): 모든 노드의 그 브리지가 `vlan_filtering`인지 — 태그 네트워크를 만들 수 있는지.
- `usable` + `reason`: overlay·physnet은 SDN `Ready`·기능 `sdn`/`sdn-routing`, bridge는 한 노드 이상에 브리지. 못 쓰면 까닭 코드
  (`sdn_not_ready`·`bridge_missing`·`physnet_missing`).

## 3. 네트워크 만들기 — 영역으로

`POST /networks`는 지금 몸통을 그대로 받고, 새 꼴도 받는다(기능 `network-zones`):
```json
{"name":"web","zone":"bridge-vmbr0","tag":20,"subnets":[...],"folder":"..."}
```
- API가 영역을 읽어 지금 칸으로 펼친다: bridge → `bridge`+`vlan: tag`, vxlan → `vxlan{vni: tag}`(+영역 `mtu`), overlay → `sdn{}`(+`mtu`),
  physnet → `sdn{provider{physnet, vlan: tag}}`. 저장되는 스펙은 지금과 똑같다(§2.2). `zone`과 뒷받침 칸을 같이 주면 400 `zone_with_backing`.
- `tag` 없음: bridge·physnet은 태그 없음(flat), vxlan은 영역 범위(없으면 전체)에서 **비어 있는 가장 작은 VNI**를 고른다(지금 웹
  `nextFreeVni`와 같은 셈을 서버로). overlay에 `tag`는 400.
- VNI 겹침: 지금은 API만 검사해(409 `vni_in_use`) 동시 만들기가 샌다 — Raft 겹침 키 `vni`(=`<vni>`)를 더해 막는다(옛 노드는 키를 모르지만
  기능 문 뒤라 섞이지 않는다; 이미 있는 겹침은 그대로 두고 새 쓰기만 막는다).
- 권한: 지금 규칙 그대로(bridge·physnet 영역의 네트워크는 루트 `cluster.admin`, vxlan·overlay는 폴더 `network.config`).

## 4. 모든 네트워크에 서브넷·IPAM

### 4.1 타입
- `SubnetsWithoutSdn`을 없앤다: `bridge`·`vxlan` 네트워크도 `subnets`를 갖는다(기능 `kernel-ipam` — 모든 노드가 알릴 때만; 옛 노드는 이 칸이 든
  커널 네트워크를 만나도 뜻만 모를 뿐 스펙은 푼다 — 칸은 이미 있다).
- 커널 네트워크 서브넷의 제약(400 `invalid_subnet`의 새 까닭):
  - IPv4는 DHCP 켬·끔 둘 다, IPv6는 고정만(`dhcp: true`·`ipv6_mode` 400 — 커널 영역에는 RA·DHCPv6가 없다).
  - `floating_pools`는 400(공급자 전용 그대로).
- `Subnet.dhcp` 기본값(`NetworkSpec::subnet_dhcp`): overlay IPv4 참(지금 그대로), physnet 거짓(그대로), **커널 IPv4 참**(서브넷을 단 까닭이
  대개 주소 주기이므로 — 화면은 bridge 영역에서 고정을 권한다, §8.2).
- **게이트웨이**: 커널 네트워크에서 `gateway`를 **준 경우에만** 알린다(DHCP option 3·cloud-init `gateway`). 주지 않으면 첫 호스트 주소를 예약만 하고
  알리지 않는다(격리된 VXLAN 망에 없는 게이트웨이를 기본 경로로 주지 않게). OVN 쪽 규칙(라우터·공급자일 때만 `router=`)은 그대로.

### 4.2 IPAM
- `sdn_network()` → `ipam_network()`: 서브넷이 하나 이상인 네트워크(종류 무관). `assign`·`assign_new`·`fill_empty`·`check_provider_ips`·`HeldIps`·
  `GET /networks/{key}/ips`·`PATCH /networks/{key}`(서브넷 바꾸기)가 모두 이것을 쓴다. `ips_without_sdn` → `ips_without_subnet`(서브넷 없는
  네트워크에 `ips` — 400, 코드 이름만 바뀜; 옛 코드는 별칭으로 남기지 않는다, 웹이 함께 바뀐다).
- 커널 네트워크에서도 비관리자는 풀 안 주소만(`check_provider_ips`를 bridge 네트워크에 넓힘 — 물리망 주소를 마음대로 고르면 안 된다).
- `PATCH /networks/{key}`의 `network_immutable`은 "서브넷 말고 다른 칸"에만 — 커널 네트워크도 서브넷을 더하고 바꾼다. 서브넷을 더하면 주소 없는
  NIC를 채운다(지금 `fill_empty`).
- cloud-init: 서브넷이 있는 NIC에 `cloud_init.networks[i]`를 주면 400 `cloud_init_sdn_nic` → `cloud_init_managed_nic`(같은 뜻, 종류 무관).

### 4.3 cloud-init
`sdn_subnets` → `managed_subnets`(서브넷 있는 모든 NIC). 커널 NIC 렌더(`network_config`):
- IPv4 `dhcp: true` → `dhcp`(내장 DHCP가 같은 주소를 준다). `dhcp: false` → `static` IPAM 주소 + 게이트웨이(준 경우만) + DNS.
- IPv6 → `static6`(IPAM 주소, 게이트웨이 준 경우만).
- instance-id 해시에 `ips`가 들어가는 것은 그대로(주소가 바뀌면 cloud-init이 다시 돈다).

## 5. 내장 DHCP(orbivisord `dhcp` 에이전트)

### 5.1 어디서 답하나 — VM tap 위
- 대상 NIC: 이 노드에서 도는 VM의 커널 NIC 가운데 네트워크에 IPv4 서브넷이 있고 `dhcp`가 참이며 `ips`에 IPv4가 있는 것. tap 이름은
  `NetworkSpec::tap_name`(:457)으로 안다.
- tap마다 `AF_PACKET`(`SOCK_RAW`, **`ETH_P_ALL`**) 소켓을 묶고 BPF로 IPv4 UDP 67만 받는다. 게스트가 보낸 DHCP는 호스트 쪽 tap에서 들어오는 프레임이다.
  (`ETH_P_IP` 소켓은 브리지 포트의 `rx_handler`가 프레임을 먹은 뒤라 받지 못한다 — `ptype_all`만 브리지 앞에서 받는다.)
  답은 같은 tap으로 내보낸다 — **브리지·바깥 LAN·다른 노드로 나가지 않는다.** 그래서 물리 LAN의 다른 DHCP 서버, 다른 노드의 에이전트와
  부딪히지 않고, 노드마다 자기 VM만 안다.
- 게스트의 DHCP 요청이 브리지로도 새어 바깥 DHCP가 먼저 답하는 것을 막으려고, nftables 테이블(§6)에 그 tap에서 나가는 UDP 67(목적) 프레임을
  브리지 쪽에서 버리는 규칙을 둔다 — 내장 DHCP를 쓰는 NIC만.

### 5.2 프로토콜(자체 코덱, 새 의존성 없음)
- DHCPv4(RFC 2131/2132)만: DISCOVER→OFFER, REQUEST→ACK(다른 주소를 청하면 NAK), INFORM→ACK(주소 없이 옵션만), RELEASE·DECLINE은 무시(주소는
  IPAM이 정해 둔 것이라 풀로 돌아가지 않는다; DECLINE은 경고 로그).
- 주소는 그 NIC의 `ips` IPv4 하나뿐(MAC이 `nic.mac`과 다르면 답하지 않음 — 게스트 안의 다른 MAC·중첩 VM에는 주지 않는다).
- 옵션: 1 서브넷 마스크, 3 라우터(게이트웨이를 준 경우만), 6 DNS(서브넷 `dns_servers`, 없으면 보내지 않음), 12 호스트 이름(VM 이름),
  26 MTU(네트워크 MTU — 브리지는 노드 브리지 MTU), 51 임대 86400초, 54 서버 식별자(게이트웨이, 없으면 예약된 첫 호스트 주소 — 프레임이
  tap 밖으로 나가지 않으므로 실제 주소가 아니어도 된다; OVN도 게이트웨이를 쓴다), 58·59(T1·T2 기본).
- 서버 MAC: tap의 호스트 쪽 MAC이 아니라 `ipam::server_mac(net)`(OVN과 같은 셈 — 게스트가 보는 서버 MAC이 노드를 옮겨도 같다).
- 코덱은 `orbivisor-types`가 아닌 `orbivisor-driver/src/dhcp/`(순수 부호화·해독 + 소켓 고리)에, 결정 로직(`reply(request, lease) -> Option<Reply>`)은
  순수 함수로 두어 단위 시험한다.

### 5.3 수명
- 에이전트는 VM 시작·멈춤·이주·NIC 핫플러그·서브넷 바꾸기(Raft watch)마다 대상 tap 집합을 다시 셈해 소켓을 열고 닫는다. 60초마다 다시 맞춘다.
- tap이 VM 시작 직후에 생기므로 tap이 아직 없으면 다음 고리에서 다시 본다 — 게스트 DHCP는 몇 초 다시 보내므로 첫 요청 하나를 놓쳐도 된다.
  다만 놓치지 않게 reconciler가 tap을 만든 뒤 에이전트를 깨운다(알림 채널).
- Linux에서만(`AF_PACKET`). 노드는 기능 `kernel-dhcp`를 알리고, 스케줄러는 내장 DHCP NIC가 있는 VM을 이 기능이 있는 노드에만 놓는다
  (`no_node` 까닭 `kernel_dhcp_unsupported`).
- 노드 상태 `NodeStatus.dhcp: Option<DhcpStatus{serving: u32, errors: Vec<String>}>`(소켓을 못 연 tap 수·까닭) — 화면 노드 네트워크 칸과
  경보 기본 규칙 `default-dhcp-failing`(오류가 5분 넘게 남음, 경고).

## 6. 포트 보안(nftables)
- 방화벽 에이전트의 대상을 넓힌다: 지금은 "보안 그룹을 건 커널 NIC"; 새로는 "보안 그룹을 걸었거나 **`ips`가 있는** 커널 NIC". 테이블·고리는 그대로
  (`bridge opl_<tag>`).
- `FirewallNic`에 `ips: Vec<IpAddr>`와 `dhcp_guard: bool`을 더한다. out 체인 머리(지금 MAC 검사 다음):
  - `ips`가 있으면 IPv4 `ip saddr != {ips, 0.0.0.0} drop`(0.0.0.0은 DHCP DISCOVER), ARP `arp saddr ip != {ips, 0.0.0.0} drop`, IPv6
    `ip6 saddr != {ips, fe80::/10, ::} drop`.
  - `dhcp_guard`면 `udp dport 67 drop`(내장 DHCP가 tap에서 먼저 받으므로 브리지로 넘기지 않는다 — §5.1).
- 보안 그룹이 없는 NIC는 규칙 체인 없이 위 검사만 하고 받아들인다(지금 "그룹 없음 = 테이블 밖"이 "주소 있음 = 검사만").
- 스케줄러의 `has_simple_firewall`(`VmSpec`, vm.rs:740)도 "ips가 있는 커널 NIC"를 셈한다 — nftables 없는 노드에는 놓지 않는다.

## 7. API 요약
| 경로 | 바뀜 |
|---|---|
| `GET/POST /network-zones`, `GET/PUT/DELETE /network-zones/{name}` | 새것. PUT은 `description`·`mtu`·`tags`만(뒷받침은 409 `zone_immutable`) |
| `POST /networks` | `zone`+`tag` 꼴, 커널 네트워크 `subnets` |
| `PATCH /networks/{key}` | 커널 네트워크도 서브넷 바꾸기 |
| `GET /networks/{key}/ips` | 서브넷 있는 모든 네트워크 |
| VM 만들기·바꾸기 | 커널 NIC `ips`, `ips_without_subnet`, `cloud_init_managed_nic` |
| 오류 코드 | `zone_in_use`(409)·`zone_immutable`(409)·`zone_with_backing`(400)·`zone_not_found`(404)·`zone_unusable`(409, details.reason) |

CLI(`orbivisorctl`): `zone list|show|create|update|delete`, `network create --zone <z> [--tag N] [--subnet CIDR[,dhcp|static]...]`.

## 8. 화면

### 8.1 네트워크 목록
- 탭 둘: **네트워크**·**영역**(관리자에게만 영역 만들기 단추). 네트워크 표의 "종류" 열 → "영역"(영역 이름 + 종류 칩), "주소" 열(서브넷 CIDR·
  DHCP/고정, 없으면 "관리 안 함").
- 영역 표: 이름·종류(브리지·VXLAN·오버레이(OVN)·물리망(OVN))·뒷받침(vmbr0·physnet 이름)·네트워크 수·노드 준비 `n/m`·쓸 수 있음(까닭).

### 8.2 네트워크 만들기(작성기 개편)
패널: **영역**(넓게) → **이름** → **태그**(bridge·physnet: VLAN, 비우면 태그 없음 / vxlan: VNI 자동 제안 / overlay: 숨김) → **주소** → **폴더**.
- 영역 카드: 영역마다 하나(이름 + 종류 + 한 줄 설명 + 노드 준비). 못 쓰는 영역은 막고 까닭(SDN 준비 안 됨 → `/sdn` 링크, 브리지 없음).
  비관리자에게는 vxlan·overlay 영역만. 영역이 하나뿐이면 저절로 골라 둔다. 관리자에게는 카드 끝에 "영역 만들기"(서랍).
- 주소 패널: 셋 가운데 하나 — **DHCP로 자동**(서브넷 + 내장 DHCP; overlay는 OVN DHCP), **고정 주소**(서브넷 + cloud-init으로 넣음), **관리 안 함**
  (서브넷 없음 — 바깥 DHCP나 게스트 설정). DHCP·고정이면 서브넷 편집기(지금 `SubnetsEditor`: CIDR 자동 제안·게이트웨이·DNS·풀).
  기본: vxlan·overlay → DHCP + 자동 /24, bridge·physnet → 관리 안 함(물리망에는 대개 이미 DHCP가 있다; 고르면 고정을 권함).
- 프리셋: "격리된 사설망"(overlay, 없으면 vxlan + DHCP), "물리망 VLAN"(첫 bridge/physnet 영역 + VLAN + 관리 안 함), "물리망 고정 주소"
  (bridge 영역 + 고정). 요청 보기·도우미는 지금 작성기 그대로(새 꼴 `zone`·`tag`).
- 종류 카드(`KindCards`)는 없앤다 — 종류는 영역이 정한다.

### 8.3 영역 만들기(관리자)
작성기 서랍: **종류**(카드 넷: 브리지 — "노드의 Linux 브리지(vmbr0)에 VLAN으로", VXLAN — "OVN 없이 노드 사이 터널", 오버레이(OVN) — "라우터·유동
IP·분산 방화벽", 물리망(OVN) — "OVN으로 물리망에 붙고 라우터 바깥쪽") → 뒷받침(브리지 이름: 노드 브리지 목록에서 고르기, 모든 노드에 있는지
표시 / physnet: 노드 physnet 목록) → 이름(자동 `bridge-vmbr0`) → MTU·태그 범위(접힘). OVN 종류는 SDN 준비 전에는 막고 `/sdn` 링크.

### 8.4 VM NIC
- 빌더 NIC 칸·VM 폼 NIC: 네트워크에 서브넷이 있으면 종류와 상관없이 "주소: 자동(IPAM) / 직접 입력"과 그 서브넷의 주는 방식(DHCP/고정)을 보인다.
  cloud-init의 NIC별 IP 칸은 서브넷 있는 NIC에서 숨기고 "네트워크가 주소를 관리합니다" 한 줄(지금 SDN의 `vmForm.ciSdn`을 넓힘).
- 서브넷 없는 커널 NIC는 지금처럼 cloud-init DHCP/고정 칸.

## 9. 판 섞임·업그레이드
- 기능 셋: `network-zones`(영역 종류·`zone` 꼴), `kernel-ipam`(커널 네트워크 서브넷·NIC `ips`), `kernel-dhcp`(노드 내장 DHCP — Linux만).
  쓰기는 모든 노드가 앞의 둘을 알릴 때만(409 `cluster_upgrading`). `kernel-dhcp`는 노드별(배치 조건).
- 데이터 형식: 새 종류·칸은 모두 기능 문 뒤이고 옛 스펙은 바이트까지 같다 → `DATA_FORMAT` 그대로, `data-format.txt`에 같은 N의 새 지문 줄.
- 이미 있는 커널 네트워크·VM은 아무것도 바뀌지 않는다(서브넷이 없으면 IPAM·DHCP·포트 보안 모두 꺼짐). 영역 자동 만들기(§2.3)는 표시용 리소스만 쓴다.
- 옛 웹(캐시)이 새 서버에 종류 꼴로 만들기를 보내도 받는다(§3 — 지금 몸통 그대로 받음).

## 10. 시험
- 타입: 영역 스펙 검증·`zone_key`·커널 서브넷 제약·`subnet_dhcp` 기본·게이트웨이 알림 규칙·겹침 키(`zone-backing`·`vni`).
- 드라이버: DHCP 코덱(실제 패킷 바이트 — dhclient·systemd-networkd·cirros udhcpc DISCOVER/REQUEST 표본 골든), `reply` 결정 표(MAC 다름·다른 주소
  REQUEST→NAK·INFORM·게이트웨이 없음), nftables 규칙 스냅샷(주소 있음·DHCP 가드·IPv6).
- API(FakeStorage 시험 — CI check에 qemu-img 없음): 영역 CRUD·권한·`zone_in_use`, 키퍼가 이미 있는 네트워크의 영역을 만듦(멱등·동시), 영역으로
  네트워크 만들기(펼침 결과가 지금 꼴과 바이트 같음), VNI 자동·겹침, 커널 네트워크 IPAM(자동·직접·풀 밖 비관리자·소진·PATCH 채우기),
  cloud-init 렌더(커널 DHCP/고정/IPv6), 판 섞임 409.
- 노드(linux-kvm, root): VXLAN 네트워크 + DHCP 서브넷 VM이 내장 DHCP로 정해 둔 주소를 받음(cirros/alpine 게스트 `ip -4 addr`), 같은 망에
  dnsmasq를 띄워도 내장 답만 받음(DHCP 가드), 주소 위조 프레임이 버려짐(포트 보안).
- 웹: 작성기(영역 카드·태그·주소 셋·프리셋·요청 바이트), 영역 탭·만들기, NIC 주소 칸, i18n 짝.
- 실험실(svc01·svc02): 자동 영역 생성 확인, bridge 영역 VLAN 없는 네트워크 + 고정 주소 VM(cloud-init), VXLAN 영역 + 내장 DHCP VM이 두 노드 사이
  이주 뒤에도 같은 주소.

## 11. 하지 않는 것·뒤로 미룸
- 커널 영역 SNAT·게이트웨이(노드가 게이트웨이 주소를 가지고 밖으로 NAT — Proxmox Simple zone). 격리 VXLAN 망이 밖으로 나가려면 overlay 영역 +
  라우터를 쓴다. 필요하면 후속(노드마다 같은 게이트웨이를 두는 분산 anycast는 ARP 충돌 처리가 필요하다).
- EVPN(BGP)·QinQ 영역, 영역별 노드 부분 집합, 외부 IPAM(NetBox·phpIPAM)·DNS 연동.
- 커널 네트워크 IPv6 DHCPv6·RA, DHCP 릴레이.
- 네트워크의 영역 바꾸기(커널 ↔ OVN) — 계획 67 옮기기를 쓴다(영역 화면에서 "옮기기"로 이음만).

## 12. 정한 것(권고안)
1. 영역 칸을 네트워크에 저장하지 않고 뒷받침에서 셈한다(§2.2) — 기존 데이터·소비자 무변경.
2. 내장 DHCP는 tap 위 AF_PACKET + 자체 코덱(§5) — dnsmasq·새 크레이트 없음, LAN·다른 노드와 부딪힘 없음.
3. 커널 서브넷 IPv4 DHCP 기본 참, 화면은 bridge·physnet에서 "관리 안 함"을 기본으로(물리망 기존 DHCP 존중).
4. 게이트웨이는 커널 네트워크에서 준 경우에만 알림(§4.1).
5. 주소가 있는 커널 NIC는 포트 보안을 늘 켬(§6) — OVN과 같은 보장, nftables 없는 노드는 배치 제외.
6. VNI를 Raft 겹침 키로(§3).
7. 단계: 107-1 타입·클러스터 → 107-2 API(영역·키퍼·만들기·IPAM·cloud-init) → 107-3 노드(DHCP·포트 보안·배치) → 107-4 웹 → 107-5 문서·e2e·실험실.
