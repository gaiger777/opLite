<!-- 상태: 완료(2026-12-15) -->
# Orbivisor 계획 107: 네트워크 영역 — 영역 → 네트워크 → 서브넷, 모든 네트워크에 IPAM·내장 DHCP

**Goal:** 브리지·VXLAN·SDN(OVN)·외부(공급자)로 나뉜 네트워크를 Proxmox SDN처럼 **영역(zone)** 아래 한 흐름(영역 → 이름·태그 → 주소)으로 만들고,
OVN이 없는 커널 네트워크(브리지·VXLAN)에도 서브넷·IPAM·고정 IP·**내장 DHCP(Rust, tap 위)**·포트 보안을 준다. OVN은 고급 영역(오버레이·물리망)으로 남는다.

**설계:** `docs/superpowers/specs/2026-12-15-network-zones-design.md`(§ 번호는 이 문서). 주인 요청 2026-12-15("SDN으로 통합, DHCP·고정 IP를
VMware·Proxmox처럼"), 주인 결정: 커널 기반 내장 SDN 기본 + OVN 고급 영역(OVN을 다시 만들지 않음).

**Architecture:** 네트워크 스펙은 바꾸지 않고 영역을 뒷받침 칸에서 셈한다(`NetworkSpec::zone_key`) — 새 Raft 종류 `NetworkZone`은 이름·설명·기본 MTU·
태그 범위만 든 표시·기본값 리소스이고, 리더 `ZoneKeeper`가 이미 있는 네트워크의 영역을 채운다. IPAM의 `is_sdn` 문을 "서브넷이 있음"으로 넓히고,
노드 에이전트가 VM tap마다 `AF_PACKET`(`ETH_P_ALL`+BPF) 소켓으로 그 NIC의 IPAM 주소만 DHCP로 답한다. nftables 방화벽이 주소 있는 커널 NIC의
MAC·IP·ARP 위조와 브리지로 새는 DHCP 요청을 막는다.

**Tech Stack:** Rust(orbivisor-types·cluster·api·driver·reconciler·orbivisord·orbivisorctl), nftables, Linux `AF_PACKET`, React+TS(vitest), Terraform 공급자(Go).

## 단계
순서: 107-1(타입·클러스터·cloud-init 렌더) → 107-2(API·키퍼·CLI·Terraform)와 107-3(노드: DHCP·포트 보안·reconciler·배치 조건)은 따로 짓고
합친다 → 107-4(웹) → 107-5(안내서·실험실).
각 단계 끝에 `CARGO_INCREMENTAL=0 cargo build --workspace --tests --all-features`, clippy `--all-targets --all-features -D warnings`, 바뀐 크레이트
시험, 스키마가 바뀌면 data-format 줄(`cargo test -p orbivisord --bins data_format`이 알려 줌)과 terraform `TestSchemasMatchTheServer`
(`ORBIVISOR_OPENAPI`), 옛 이름 검사 `sh packaging/tests/name-test.sh`. **Linux 전용 시험 파일(`#![cfg(... target_os = "linux")]`)의 구조체
리터럴도 고친다** — 이 Mac에서는 빌드되지 않는다(`NodeStatus`는 `grep -rn "NodeStatus {" crates`로 `..Default::default()` 없는 곳).

| 단계 | 내용 | 시험 |
|---|---|---|
| 107-1 | `orbivisor-types`: 새 `network_zone.rs` — `NetworkZoneSpec{backing: ZoneBacking, description, mtu: Option<u16>, tags: Option<TagRange{start,end}>}`(설계 §2.1, 빈 칸 쓰지 않음), `ZoneBacking`(`#[serde(tag="kind", rename_all="kebab-case")]` `Bridge{bridge}`·`Vxlan`·`Overlay`·`Physnet{physnet}`), `NetworkZoneStatus{}`, `validate`(브리지 이름은 `NetworkSpec`의 브리지 규칙 재사용 — 관리 이름·`br-int` 거절, physnet 이름 규칙 재사용, `mtu`는 vxlan·overlay만 1280~9000, `tags`는 bridge·physnet 1~4094·vxlan 1~16777215·overlay 거절·start≤end), `ZoneBacking::key()`(`bridge/<b>`·`vxlan`·`overlay`·`physnet/<p>`)·`auto_name()`(`bridge-<b>`·`vxlan`·`overlay`·`physnet-<p>`)·`expand(tag) -> Result<NetworkSpec 뒷받침 칸>`(설계 §3 펼침, overlay+tag 거절); `NetworkSpec::zone_key()`(§2.2); `Kind::NetworkZone`(`Kind::ALL` 크기 59→60, `as_str` `network-zone`, 경로 `network-zones`, 이력 추적, authz 읽기 `SystemRead`·쓰기 `NetworkConfig` + API가 루트 `cluster.admin` 검사, 폴더 없음 `FolderKind::of` → None); `orbivisor-cluster/src/exclusive.rs` 키 `zone-backing`(NetworkZone)·`vni`(vxlan Network, `<vni>`); `SubnetsWithoutSdn` 없앰 → 커널 서브넷 제약(IPv6 `dhcp: true`·`ipv6_mode` 400, `floating_pools` 400 그대로) 새 오류 `KernelSubnetDhcp6`·`KernelSubnetIpv6Mode`; `subnet_dhcp` 커널 IPv4 기본 참; `NetworkSpec::advertised_gateway(&Subnet) -> Option<IpAddr>`(커널은 준 경우만, OVN은 지금 규칙 — 라우터/공급자 판단은 부르는 쪽이 넘김); 기능 상수 `NETWORK_ZONES="network-zones"`·`KERNEL_IPAM="kernel-ipam"`(둘 다 `FEATURES` 끝)·`KERNEL_DHCP="kernel-dhcp"`(**`FEATURES`에 넣지 않음** — 107-3이 Linux 노드에서만 알림); `NodeStatus.dhcp: Option<DhcpStatus{serving: u32, errors: Vec<String>}>`(빈 칸 안 씀); `cloud_init.rs` `render_sdn`·`sdn_subnets` → `render_managed`·`ManagedNic{subnets, dhcp4, gateway: Option<IpAddr>, kernel: bool}` 꼴로 커널 NIC 렌더(설계 §4.3 — DHCP면 `dhcp`, 고정이면 `static` IPAM 주소+게이트웨이(있을 때)+DNS, IPv6 `static6`), SDN NIC 출력은 **바이트까지 그대로**; data-format 줄 | 단위: 영역 직렬화 왕복(넷 종류·빈 칸 없음·모르는 kind 거절)·검증 표·`key`·`auto_name`·`expand`(넷 × 태그 있음/없음 → 지금 꼴과 같은 `NetworkSpec`), `zone_key`(넷 종류), 커널 서브넷 받기(bridge·vxlan IPv4 DHCP/고정·IPv6 고정)·거절(IPv6 DHCP·ipv6_mode·floating), `subnet_dhcp` 기본 표, `advertised_gateway` 표, 겹침 키(영역 둘 같은 뒷받침·vxlan 네트워크 둘 같은 VNI), cloud-init 골든(커널 DHCP·커널 고정+게이트웨이·게이트웨이 없음·IPv6 고정·SDN 기존 골든 그대로), `Kind::ALL` 짝(as_str 왕복) |
| 107-2 | API: `network_zones.rs` — `GET/POST /network-zones`, `GET/PUT/DELETE /network-zones/{name}`(PUT은 description·mtu·tags만, 뒷받침 바꾸기 409 `zone_immutable`; 쓰기는 기능 `network-zones` 409 `cluster_upgrading` → 루트 `cluster.admin` → 검증 400; 지우기는 `zone_key`가 같은 네트워크가 있으면 409 `zone_in_use`), 응답 `NetworkZoneView`(스펙 + 셈: `networks`·`nodes_ready`·`nodes_total`·`vlan_aware`·`usable`·`reason` — 설계 §2.4, 위트니스 빼고), `authz_routes.rs` 줄; 리더 `zone_keeper.rs` `ZoneKeeper`(30초, 기능 모든 노드일 때만, 네트워크마다 영역 없으면 `auto_name`(쓰였으면 `-2`…)으로 만들기, SDN `Ready`면 `overlay` 영역, 겹침 키 거절은 조용히 넘김 — `sdn_auto.rs`가 리더에서 도는 자리 옆에 띄움); `resources.rs` `create_network` — 몸통에 `zone`·`tag`(새 요청 타입, `zone`과 뒷받침 칸 함께 400 `zone_with_backing`, 없는 영역 404 `zone_not_found`, 못 쓰는 영역 409 `zone_unusable` `details.reason`), `ZoneBacking::expand`, vxlan 태그 없음이면 영역 범위에서 비어 있는 가장 작은 VNI(`next_free_vni`), 영역 `mtu` 채움, 권한은 펼친 뒤 지금 규칙(bridge·physnet 루트 admin), 커널 네트워크 `subnets`는 기능 `kernel-ipam`; IPAM(`ipam.rs`) `sdn_network` → `ipam_network`(서브넷 있음), 오류 `ips_without_sdn` → `ips_without_subnet`, `cloud_init_sdn_nic` → `cloud_init_managed_nic`, `check_provider_ips`를 bridge 네트워크에도, `assign_new` 경고 문구; `sdn.rs` `patch_network`·`GET /networks/{key}/ips`를 서브넷 있는 모든 네트워크로(커널 네트워크 서브넷 더하기는 기능 `kernel-ipam`, `network_immutable`은 서브넷 밖 칸만), `fill_empty`; 스케줄러 `no_node` 까닭 `kernel_dhcp_unsupported`(내장 DHCP NIC — 커널 네트워크·IPv4 서브넷 DHCP·`ips` IPv4 — 가 있는 VM은 기능 `kernel-dhcp` 노드만, `base_fits`·`starts_on`·`--node`), `has_simple_firewall`이 주소 있는 커널 NIC도 셈(`VmSpec`에 네트워크 지도를 넘기는 새 함수 `needs_simple_firewall(&nets)`); CLI `orbivisorctl zone list\|show\|create\|update\|delete`(`--bridge`·`--vxlan`·`--overlay`·`--physnet`, `--mtu`, `--tags A-B`), `network create --zone Z [--tag N] [--subnet CIDR[,dhcp\|static][,gw=IP][,dns=IP]...]`, `network show`에 영역 줄; Terraform `kinds.go` `orbivisor_network_zone` 자원 + 네트워크 `zone`·`tag` 속성 없음(서버가 펼친 칸이 상태라 그대로); OpenAPI 등록 | API(FakeStorage — CI check에 qemu-img 없음; 노드 기능은 시험이 노드 상태에 씀): 영역 CRUD·권한(비관리자 403)·검증 400·`zone_immutable`·`zone_in_use`·뷰 셈(브리지 있는 노드 수·vlan_aware·SDN 없음 usable 거짓 까닭), 키퍼(기존 bridge·vxlan·공급자 네트워크 → 영역 셋, 다시 돌려도 그대로, 이름 겹침 `-2`, SDN Ready면 overlay), 영역으로 만들기(넷 종류 → 저장 스펙이 옛 꼴로 만든 것과 같음, VNI 자동·범위·겹침 409 `vni_in_use`, `zone_with_backing`·`zone_not_found`·`zone_unusable`), 커널 IPAM(자동·직접·풀 밖 비관리자 403/400·소진 409·같은 주소 409·PATCH 서브넷 더하면 빈 NIC 채움·`ips_without_subnet`·`cloud_init_managed_nic`), 판 섞임 409(`network-zones`·`kernel-ipam` 없는 노드), 배치 `kernel_dhcp_unsupported`; 단위: CLI 꼴, terraform `TestSchemasMatchTheServer` |
| 107-3 | 노드: `orbivisor-driver/src/dhcp/` — `codec.rs`(DHCPv4 BOOTP 고정부·옵션 TLV 해독/부호화, 매직 쿠키, 옵션 53·50·54·55·61·12·1·3·6·26·51·58·59, 오버로드 무시, 길이 검사), `reply.rs`(순수 `reply(req: &Request, lease: &Lease) -> Option<Reply>` — 설계 §5.2 표: MAC 다르면 None, DISCOVER→OFFER, REQUEST(50/ciaddr가 lease와 같음)→ACK·다르면 NAK, INFORM→ACK(yiaddr 0), RELEASE·DECLINE→None), `frame.rs`(이더넷+IPv4+UDP 짓기·풀기, 체크섬), `socket.rs`(Linux: `socket(AF_PACKET, SOCK_RAW, htons(ETH_P_ALL))` → `bind(sll_ifindex)` → `SO_ATTACH_FILTER` BPF(IPv4·UDP·dport 67) → tokio `AsyncFd`, 보내기는 같은 소켓 `sendto`; 그 밖 OS는 `Unsupported`); `orbivisord/src/dhcp.rs` 에이전트(Raft watch: 이 노드에서 도는 VM·네트워크 → 대상 NIC = 커널 네트워크·IPv4 서브넷 `dhcp`·`ips` IPv4 → `Lease{mac, ip, mask, gateway(advertised), dns, mtu(네트워크 또는 노드 브리지 MTU), hostname=VM 이름, server_id=gateway 또는 첫 호스트, server_mac=ipam::server_mac}`; tap마다 작업 하나, 집합이 바뀌면 열고 닫음, 60초 재맞춤, reconciler가 tap을 만든 뒤 깨우는 `Notify`(`orbivisor-reconciler` → orbivisord 연결 자리에), `NodeStatus.dhcp` 바뀔 때만 씀, 등록(`record_node`)이 칸을 지우지 않게); `feature_list`가 Linux에서 `kernel-dhcp`를 더함; 방화벽 — 드라이버 `FirewallNic`에 `ips: Vec<IpAddr>`·`dhcp_guard: bool`, out 체인 머리 규칙(설계 §6: `ip saddr != {ips,0.0.0.0} drop`, `arp saddr ip != {…} drop`, `ip6 saddr != {ips, fe80::/10, ::} drop`, `dhcp_guard`면 `udp dport 67 drop`), 보안 그룹 없는 NIC는 검사만 하고 accept; `orbivisord/src/firewall.rs` 대상 = 그룹 있음 ∪ 주소 있는 커널 NIC(SDN NIC는 그대로 제외); reconciler `resolve.rs` `sdn_subnets` → 커널 NIC도 `ManagedNic`(107-1 렌더), 커널 NIC `ips`가 instance-id에 듦; 경보 기본 규칙 `default-dhcp-failing`(노드 `status.dhcp.errors` 비지 않음 5분, 경고 — `alerts/engine.rs` `install_defaults`의 `eligible`과 **`done`** 식 둘 다, 기본 규칙 수를 세는 시험 18→19, `tests/alerts.rs` 목록 셋); linux-kvm 통합 시험 `orbivisord/tests/kernel_dhcp.rs`(root·KVM, 기존 qemu-it 게스트 이미지로: VXLAN 네트워크 + DHCP 서브넷 VM이 정해 둔 주소를 받음, 같은 브리지에 다른 주소를 주는 dnsmasq를 띄워도 내장 답만(가드), 위조 프레임 drop) | 단위: 코덱 골든(dhclient·systemd-networkd·udhcpc DISCOVER/REQUEST 실제 바이트 — 표본은 시험 파일에 hex, 출처를 주석에), `reply` 표 전부, 프레임 체크섬, BPF 프로그램 바이트, 에이전트 대상 셈(네트워크 종류·서브넷 DHCP 끔·ips 없음·다른 노드 VM·SDN NIC 제외), nftables 규칙 스냅샷(주소 v4·v6·가드·그룹 없음·그룹 있음), resolve가 커널 NIC cloud-init에 주소를 넣음, 경보 규칙 설치·발화; linux-kvm 통합(위) |
| 107-4 | 웹: `pnpm gen:api`; `networks/zones.ts`(영역 뷰 타입·종류 이름·`zoneOf(network, zones)`·`backingLabel`); 네트워크 목록 탭 **네트워크·영역**(`?tab=zones`), 네트워크 표 "종류" 열 → "영역"(이름+종류 칩), "주소" 열(서브넷·DHCP/고정/관리 안 함); 영역 표(설계 §8.1)와 영역 만들기 서랍 `networks/zones/ZoneCreate.tsx`(작성기 — 종류 카드 넷·브리지/physnet 고르기(노드 목록에서, 모든 노드에 있는지)·이름 자동·MTU·태그 범위, OVN 종류는 SDN 준비 전 막고 `/sdn` 링크), 영역 상세 서랍(그 영역의 네트워크 목록·노드 준비·지우기); `NetworkCreate.tsx` 개편 — `KindCards` 없앰, 패널 영역(넓게, 카드: 이름·종류·설명·노드 준비, 못 쓰면 까닭, 비관리자는 vxlan·overlay만, 하나면 자동 선택, 관리자에게 "영역 만들기")·이름·태그(종류별, VNI 제안)·주소(DHCP로 자동/고정 주소/관리 안 함 + `SubnetsEditor`, 기본 설계 §8.2)·폴더, 요청 `{name, zone, tag?, subnets, folder}`, 프리셋 셋(설계 §8.2), `network.ts` `NetworkForm`을 `zone`·`tag`·`addressing`으로; VM 빌더 NIC 칸·`Inspector` `vb-ips`와 VM 폼 `NicsSection` `nic-*-ips`를 서브넷 있는 모든 네트워크로, `CloudInitSection`의 SDN 분기를 "서브넷 있는 NIC"로(`vmForm.ciSdn` 문구 → 관리 문구); 오류 번역 새 코드(`zone_*`·`ips_without_subnet`·`cloud_init_managed_nic`·`kernel_dhcp_unsupported`), 노드 개요 네트워크 칸에 DHCP 상태(serving·오류); 메뉴는 그대로(`/networks` 안의 탭); i18n 두 언어 | vitest: 작성기(영역 카드·막힘 까닭·비관리자 목록·하나면 자동·태그 칸 종류별·VNI 제안·주소 셋·기본값·프리셋·요청 바이트 넷 종류), 영역 탭 표·만들기 서랍(종류 넷·브리지 고르기·OVN 막힘)·상세·지우기 409, NIC 주소 칸(커널+서브넷에서 보임·서브넷 없으면 cloud-init 칸), 오류 번역, `NetworksPage.test.tsx`의 `chooseKind` 시험을 영역으로 고침; `pnpm lint`·`pnpm build`·i18n 짝 |
| 107-5 | 안내서 `docs/guide/network.md` 머리에 "영역·네트워크·서브넷" 절(개념 그림, 영역 넷 표, 주소 셋, 내장 DHCP가 tap에서만 답함·바깥 DHCP와 함께 쓰기, 포트 보안, Proxmox·NSX와 견주기 표 고침), 기존 "VXLAN 네트워크"·"물리 네트워크" 절을 영역 말로, CLI·API 표; `docs/index.md` 설계·계획 줄; `docs/guide/`의 보안 그룹 절에 IP 위조 막기 한 줄; 실험실 배포·확인(아래) | 링크 검사; 실험실 기록을 이 파일에 |
| 실험실 | svc01·svc02(Rocky 10 aarch64 TCG, nftables 있음): 업그레이드 뒤 키퍼가 기존 네트워크의 영역을 만듦(`zone list`), bridge 영역 태그 없는 네트워크 + 고정 주소 서브넷 → VM cloud-init 주소·게이트웨이, VXLAN 영역 + DHCP 서브넷 → 게스트가 내장 DHCP로 주소(게스트 이미지는 실험실 기존 것), 노드 사이 이주 뒤 같은 주소·DHCP 갱신, 주소 위조 drop(`nft list table bridge opl_*`), 기존 VM(test-vm·san-vm) 그대로 | 기록을 이 파일에 |

## 완료 기준
- [x] 타입·영역·커널 서브넷·cloud-init 렌더·겹침 키 — 107-1
- [x] API 영역·키퍼·영역으로 만들기·커널 IPAM·배치·CLI·Terraform — 107-2
- [x] 내장 DHCP·포트 보안·reconciler·경보·linux-kvm 통합 — 107-3
- [x] 웹 영역 탭·만들기 개편·NIC 주소 — 107-4
- [x] 안내서 — 107-5
- [x] main 합침·CI·실험실

## 주의(앞 계획에서 배운 것)
- 구조체 필드를 더한 뒤 `cargo build --workspace --tests --all-features`, 그리고 Linux 전용 시험 파일의 리터럴을 grep으로 확인. `NodeStatus.dhcp`는
  `..Default::default()` 없는 리터럴에 `dhcp: None`.
- `Kind::ALL` 크기가 박혀 있다(59). 새 종류는 `as_str`·경로·authz·폴더·`exclusive_values`·watch·선언형(`declarative`)·공간(spaces)·할당량에서 빠진
  `match`가 컴파일 오류로 알린다 — `Kind::Router`를 grep해 자리를 모두 본다.
- 기본 경보 규칙을 더하면(107-3 `default-dhcp-failing`) `alerts/engine.rs` `install_defaults`의 `eligible`과 **`done`** 식 둘 다 고친다(104 실험실
  버그 3d47f70f), 기본 규칙 수를 세는 시험(`tests/alerts.rs` 18 → 19, 목록 셋)도 함께(105 합침에서 깨졌던 꼴).
- 107-1이 `FEATURES`에 두 기능을 더하면 기능 목록을 세는 시험(`bootstrap.rs` 시험의 기능 배열 넷 곳, `upgrade.rs` `MIXED_CHECKED`)도 고친다.
  `kernel-dhcp`는 `feature_list`가 Linux에서 덧붙이므로 macOS 시험 기댓값에는 없다.
- 디버그 스택: `tasks::perform`에 상자 없는 새 팔을 더하지 않는다(1da0c017). 새 Task가 필요하면 `Box::pin`.
- SDN NIC의 cloud-init·OvnSync 출력은 바이트까지 그대로여야 한다(기존 골든이 지킴). 커널 네트워크에 서브넷이 없으면 지금과 같아야 한다(IPAM·DHCP·
  방화벽 모두 꺼짐 — 방화벽 테이블 내용이 그대로인지 스냅샷).
- 내장 DHCP 소켓: `ETH_P_IP`로 묶으면 브리지 포트에서 받지 못한다 — 반드시 `ETH_P_ALL` + BPF(설계 §5.1).
- 새 오류 코드는 웹 `errors.*` 두 언어 모두(i18n 시험이 요구), 새 바꾸는 라우트(`/network-zones`)는 감사 문구(`audit` 라우트 이름)도.
- utoipa: `Resource<…>` 필드는 `#[schema(inline)]`, 새 enum은 `openapi` 기능 아래 `ToSchema`.
- 노드 상태 칸은 바뀔 때만 쓴다. 프로세스 전역에 `Arc<Cluster>`를 쥐지 않는다.
- `web/tsconfig.tsbuildinfo`·`.dripper` 커밋 금지, `git commit -a` 금지(경로를 하나씩 stage). 디스크: `CARGO_INCREMENTAL=0`, 끝난 작업트리 지움
  (`*-target` 포함).

## 실행 후 기록

### 107-1 (2026-12-15)
- `orbivisor-types/src/network_zone.rs`: `NetworkZoneSpec`·`ZoneBacking`·`TagRange`·`NetworkZoneStatus`·`ZoneError`·`MAX_VLAN`·`MAX_VNI`·
  `MAX_ZONE_DESCRIPTION`(200). **`ZoneBacking::Vxlan {}`·`Overlay {}`는 빈 구조체 변형**이다 — 단위 변형이면 serde 내부 태그 enum이
  `{"kind":"vxlan","bridge":"x"}`의 모르는 칸을 받아 버려서(`deny_unknown_fields`가 단위 변형에 듣지 않음). JSON은 그대로 `{"kind":"vxlan"}`.
- `ZoneBacking::expand(tag: Option<u32>) -> Result<NetworkSpec, ZoneError>`는 뒷받침 칸만 채운다(MTU·서브넷·폴더는 107-2 API가). vxlan은
  태그 없으면 `VniRequired`(자동 VNI는 API `next_free_vni`), overlay+태그 `TagWithOverlay`, 범위 밖 `BadTag(tag, max)`. 영역 `tags`
  범위 밖의 직접 태그는 막지 않는다(범위는 자동 고르기용 — 설계 §2.1).
- `auto_name()`은 리소스 이름 규칙에 맞춘다: 브리지 이름을 소문자로, `[a-z0-9-]` 밖은 `-`, 끝 `-` 뗌(`br.LAN_10` → `bridge-br-lan-10`).
  이름 겹침 `-2`는 키퍼(107-2) 몫.
- `NetworkSpec::zone_backing() -> Option<ZoneBacking>`(키퍼가 `auto_name`에 씀)와 `zone_key() -> String`(종류 칸 없으면 빈 문자열).
- `network.rs`: 브리지 규칙을 `pub fn check_bridge`로 빼 영역 검증이 재사용. `SubnetsWithoutSdn` 없앰. 새 오류는
  `SubnetError::KernelDhcp6`·`SubnetError::KernelIpv6Mode`(계획표의 `KernelSubnet*` 이름 대신 — `NetworkError::Subnet(i, …)`로 싸여
  API는 지금처럼 400 `invalid_subnet`); 커널 네트워크는 서브넷 일반 검증 **앞에서** 보므로 IPv6 `dhcp: true`는 옛 `Dhcpv6`가 아니라
  `KernelDhcp6`. floating_pools는 옛 `FloatingPoolsWithoutProvider` 그대로. `subnet_dhcp`는 식이 이미 커널 IPv4 참이라 코드 변경
  없이 문서·시험만. `advertised_gateway(&Subnet, routed: bool) -> Option<IpAddr>` — 공급자 판단은 스펙이 하고 라우터 판단만 부르는 쪽이
  넘긴다(커널은 `routed`를 보지 않음).
- `Kind::NetworkZone`(ALL 60, 끝, `network-zone`, 이력 추적 37), authz 읽기 `SystemRead`·쓰기 `NetworkConfig`(루트 `cluster.admin`은
  107-2 API가), `FolderKind::of` None(기본 `_`), watch `WATCHABLE`에 더함(40, 루트 구독 — 107-4 영역 탭용). 그 밖의 `Kind::Router` 자리
  (폴더·할당량·공간·선언형·OvnSync·grant 대상·인벤토리)는 영역이 폴더 밖·OVN 무관이라 넣지 않았다 — 모두 `_`/목록이라 컴파일 오류 없음.
  선언형(`ManifestKind`)·`/network-zones` 경로·감사 문구·OpenAPI 등록은 107-2.
- 겹침 키: `zone-backing`(영역 스펙을 풀어 `backing.key()`), `vni`(`spec.vxlan.vni` 문자열). **상태 머신 `check_exclusive`에 `held`를
  더함**: 바꾸기에서 지금 리소스가 이미 쥔 값은 다시 보지 않는다 → 키가 생기기 전에 VNI가 겹친 네트워크도 다른 칸(서브넷·폴더)을 바꿀
  수 있고 새 쓰기만 막힌다(설계 §3 "새 쓰기만"). 옛 노드는 모든 값을 보지만, 일관된 데이터에서는 두 판의 판정이 같다. 남는 위험: 섞인
  판에서 같은 VNI 동시 만들기는 옛 노드가 받고 새 노드가 거절할 수 있다(API의 `vni_in_use` 앞검사가 그대로라 경합일 때만) — 107-2가
  vxlan 만들기의 `vni` 키 의존을 기능 문 뒤로 둘지 정한다.
- 기능: `NETWORK_ZONES`·`KERNEL_IPAM`을 `FEATURES` 끝에, `KERNEL_DHCP`는 상수만. `orbivisord` `bootstrap.rs` 시험 기능 배열 넷, `upgrade.rs`
  `MIXED_CHECKED`에 둘을 적음 — **섞인 판 단언은 아직 없다(107-2가 `mixed_checks`에 409 단언을 더할 것)**.
- `NodeStatus.dhcp: Option<DhcpStatus{serving, errors}>`(`errors` 비면 안 씀). `bootstrap.rs` 등록이 `status.dhcp.take()`로 칸을 지우지 않게
  이미 해 둠(107-3은 쓰기만). `..Default::default()` 없는 리터럴(Linux 전용 시험 포함 8곳)에 `dhcp: None`.
- cloud-init: `render_sdn`→`render_managed`, `SdnSubnets`→`ManagedSubnets`, `SdnNicNetwork`→`ManagedNic`, `sdn_subnets`(렌더 안)→
  `managed_subnets`. **`ManagedNic`은 계획표의 `{subnets, dhcp4, gateway, kernel}` 대신 지금 꼴 `{spec: NetworkSpec, routed: bool}`을
  그대로 둠** — 게이트웨이·DHCP는 서브넷마다(IPv4·IPv6) 다르고 스펙에서 `subnet_dhcp`·`advertised_gateway`로 셈하면 되므로. 커널
  NIC는 `routed: false`로 넣으면 된다. 게이트웨이만 `advertised_gateway`로 바꿈. SDN 출력 바이트는 기존 두 골든의 SHA-256으로 고정
  (`dc17abf3…`·`6f0c0a6b…`). reconciler `resolve.rs`는 이름만 바꿈 — **커널 NIC를 맵에 넣는 것은 107-3**(`net.spec.is_sdn()` 조건을
  "서브넷 있음"으로).
- data-format: 같은 번호 1에 새 지문 `671c5f0b…`(NodeStatus.dhcp). 107-2가 OpenAPI·뷰를 더하면 지문이 또 바뀔 수 있다.

### 107-2 (2026-12-15)
- API `network_zones.rs`: `GET/POST /network-zones`, `GET/PUT/DELETE /network-zones/{key}`(key는 id나 이름). 경로표는 다섯 모두
  `Handler` — 읽기는 `require_root_or_member`(루트 `system.read` 또는 공간 구성원: 비관리자도 네트워크 만들기에서 영역을 본다),
  쓰기는 기능 `network-zones`(409 `cluster_upgrading`) → 루트 `cluster.admin`(403) → 이름·검증(400 `invalid_request`) 차례.
  - 만들기 본문 `CreateRequest<NetworkZoneSpec>` = `{name, labels?, spec:{backing:{kind,...}, description?, mtu?, tags?:{start,end}}}`,
    같은 뒷받침의 영역이 있으면 409 **`zone_backing_in_use`**(새 코드 — 계획표에 없던 것. Raft `zone-backing` 거절도 같은 코드로
    `error.rs`에서 바꿈; `vni` 거절은 `vni_in_use`).
  - 바꾸기는 `PUT`(계획표의 "description·mtu·tags만"을 통째 꼴로): 본문 `UpdateRequest<NetworkZoneSpec>` = `{labels?, spec}`, `If-Match`
    선택. `spec.backing`이 지금과 다르면 409 `zone_immutable`. 선언형(`Update::Whole`)이 같은 처리기를 쓴다.
  - 지우기: `zone_key`가 같은 네트워크가 있으면 409 `zone_in_use`, `details.networks` = 수.
  - 응답 `NetworkZoneView` = 리소스 칸 펼침(`id,name,labels,revision,spec,status:{}` …) + `networks`(u32)·`nodes_ready`·`nodes_total`
    (위트니스 빼고)·`vlan_aware?`(bridge만, bool)·`usable`(bool)·`reason?`(`sdn_not_ready`|`bridge_missing`|`physnet_missing`, enum
    `ZoneUnusable`). 목록은 `List<NetworkZoneView>` = `{revision, items}`. vxlan은 늘 usable(노드 준비 = underlay 있는 노드),
    overlay는 SDN Ready일 때, physnet은 SDN Ready이고 그 physnet이 준비된 노드가 하나 이상일 때, bridge는 브리지가 있는 노드가
    하나 이상일 때. **기능 `sdn`/`sdn-routing`은 usable에 넣지 않았다** — 네트워크 만들기의 기존 `require_feature`가 409로 본다.
- `POST /networks` 본문이 새 타입 `NetworkCreateRequest` = `{name, labels?, spec?, zone?, tag?}`(옛 꼴 `{name, spec}` 그대로 받음).
  **영역 꼴은 `{name, zone, tag?, spec?:{subnets?, folder?, mtu?}}`** — 계획표·설계 §3의 평평한 `{name, zone, tag, subnets, folder}`
  대신 서브넷·폴더·MTU는 `spec` 안(웹 107-4는 이 꼴로 보낸다). `network_zones::expand`: 기능 → `spec`에 뒷받침 칸(`bridge`·`vlan`·
  `vxlan`·`sdn`) 있으면 400 `zone_with_backing` → 없는 영역 404 `zone_not_found` → 못 쓰는 영역 409 `zone_unusable`
  (`details.reason` = 위 까닭) → vxlan 태그 없으면 `next_free_vni`(영역 `tags`, 없으면 1~16777215에서 가장 작은 빈 VNI; 다 차면 409
  `vni_in_use`) → `ZoneBacking::expand`(overlay+tag·범위 밖 태그 400) → `mtu`는 요청 값, 없으면 영역 `mtu`. 그 뒤는 지금 길
  그대로(권한: bridge·physnet 루트 admin, vxlan·overlay 폴더 `network.config`). `zone` 없이 `tag`만 주면 400, 둘 다 없으면 400.
  SDN 기능 문은 `is_sdn()`일 때만, 커널 네트워크 `subnets`는 기능 `kernel-ipam`.
- VNI 겹침: API `vni_in_use` 앞검사를 그대로 두고 Raft 키 `vni`(107-1)를 기능 문 뒤로 두지 **않았다**(앞 계획들처럼 겹침 키는 기능
  문 없음). 남는 경합은 섞인 판에서 같은 VNI를 동시에 만들 때뿐 — `create_network` 문서에 적음.
- 리더 `zone_keeper.rs` `ZoneKeeper`(30초 간격, `ZONE_KEEPER_INTERVAL`)·`ZoneTicker::tick_once() -> Vec<만든 이름>`: 리더·모든 노드가
  `network-zones`·`read_barrier` 뒤에 네트워크의 `zone_backing()`마다 영역이 없으면 `auto_name()`(쓰였으면 `-2`, `-3` …)으로, SDN
  Ready면 `overlay`도. 설명은 영어 `created automatically for existing networks`(설계의 한국어 문구 대신 — 서버 문구는 영어).
  거절(겹침·이름)은 debug 로그만. 감사 시스템 항목 `network-zone.auto`(웹 `auditOps.system.network-zone.auto` 두 언어 더함).
  `orbivisord/src/member.rs`가 `sdn_auto` 옆에 띄운다.
- IPAM(`ipam.rs`): `sdn_network` → `ipam_network`, 판정 `ipam::managed(spec) = is_sdn() || !subnets.is_empty()`(SDN은 서브넷이 없어도
  계획 65 그대로). 코드 `ips_without_sdn` → **`ips_without_subnet`**, `cloud_init_sdn_nic` → **`cloud_init_managed_nic`**(별칭 없음,
  `vm_checks` 칸 표도). `check_provider_ips`가 서브넷 있는 bridge 네트워크도(비관리자는 풀 안 주소만, 문구 "… of bridge network …").
  `strip_sdn_nic_config`는 IPAM NIC의 cloud-init 주소 항목을 빼고, 보안 그룹 빼기는 SDN NIC만. `assign_new` 경고 문구.
  VM 쓰기: 커널 NIC `ips`는 기능 `kernel-ipam`(409).
- `sdn.rs`: `PATCH /networks/{key}`가 커널 네트워크도(기능: SDN이면 `sdn`, 커널이면 `kernel-ipam`; **bridge 네트워크는 루트 admin** —
  만들기와 같은 규칙, 계획표에 없던 것). 본문은 서브넷뿐이라 `network_immutable`은 PATCH에서 없어졌다. `GET /networks/{key}/ips`는
  IPAM 네트워크 모두(서브넷 없는 커널 네트워크만 409 `network_immutable`), 커널 네트워크는 OVN `live`를 읽지 않는다(`live_error` null).
  `fill_empty`는 그대로 쓴다.
- 배치: `VmSpec::needs_simple_firewall(&nets)`(= `has_simple_firewall` ∨ 주소 있는 비 SDN NIC)·`VmSpec::uses_kernel_dhcp(&nets)`
  (커널 NIC·IPv4 `subnet_dhcp` 서브넷·IPv4 주소)를 `orbivisor-types/src/vm.rs`에. 스케줄러 `base_fits`·`vms.rs` `check_firewall`·
  `incoming.rs`가 `needs_simple_firewall`을, `scheduler::no_kernel_dhcp`(까닭 문구 `… (kernel_dhcp_unsupported: …)` — 코드는
  `no_node`)를 `base_fits`·`starts_on`·노드를 준 켜기(`--node`)가 본다. **reconciler `worker.rs` `simple_firewall`은 아직
  `has_simple_firewall`** — 107-3이 방화벽 대상과 함께 `needs_simple_firewall`로 바꾼다.
- CLI: `orbivisorctl zone list|show|create|update|delete`(`--bridge B|--vxlan|--overlay|--physnet P`, `--mtu`, `--tags A-B`,
  `--description`; update는 `--no-mtu`·`--no-tags`, PUT은 `If-Match`). `network create --zone Z [--tag N]`(뒷받침 칸과 함께 못 씀,
  `--tag`는 `--zone`과만),
  `--subnet`이 SDN 밖에서도(`requires sdn` 없앰), 서브넷 옵션에 낱말 `dhcp`·`static`과 `gw=`. **`network show`가 없어(JSON `get`뿐)
  영역은 `network list`의 새 `ZONE` 열**로 보인다(목록에서 `/network-zones`를 읽어 뒷받침 열쇠로 이름을 찾음, 못 읽으면 `-`).
  커널 네트워크의 SUBNETS 열도 채움.
- 선언형: `ManifestKind::NetworkZone`(ALL 30, `ORDER`에서 Network 앞), 어댑터 `declarative/kinds/network_zone.rs`, 스키마 이름
  `NetworkZoneSpec`, CLI 내보내기 파일 `network-zones`(끝 번호). Terraform `orbivisor_network_zone`(`backing` Dynamic·필수·바꾸면
  대체, `description`·`mtu`·`tags`), 예제·문서(`docs/resources/network_zone.md` 손으로 — tfplugindocs 형식), 네트워크 자원은 그대로.
- OpenAPI: 영역 다섯 경로·`NetworkZoneView`·`ZoneUnusable`·`NetworkCreateRequest`. 웹 `src/api/schema.d.ts`를 다시 만들었다(CI가
  `pnpm gen:api` 차이를 본다). 감사 라우트 이름 `POST /network-zones`·`PUT|DELETE /network-zones/{key}` 두 언어.
- data-format: 같은 번호 1에 새 지문 `9d7ed101…`(API 스키마만 바뀜 — 저장 자료형 그대로). Terraform `TestSchemasAreValid` 자원 수
  20 → 21, `TestSchemasMatchTheServer`(`ORBIVISOR_OPENAPI`) 통과.
- 시험: `tests/network_zones.rs` 여섯(영역 CRUD·권한·뷰, 키퍼, 영역으로 만들기 넷 종류·VNI 자동·범위·겹침·오류 셋, 커널 IPAM 자동·직접·
  풀 밖 비관리자·소진·같은 주소·PATCH 채우기·`/ips`·`ips_without_subnet`·`cloud_init_managed_nic`, 섞인 판 409, 방화벽·
  `kernel_dhcp_unsupported` 배치), 단위(뷰 셈·`next_free_vni`·이름 `-2`·`check_provider_ips` bridge·`VmSpec` 두 함수), CLI(영역
  꼴·`--subnet` 낱말·목록 ZONE 열·`zone` 명령 셋), Go `TestNetworkZoneKind`. `tests/sdn.rs`의 "단순 네트워크 PATCH 409" 단언은
  200으로 바꿈(뜻이 바뀜). 실패로 남는 것은 이 Mac 환경 탓뿐: `inventory::scale_counts_contents_search`(시간 한도 — 다른 빌드와
  겹친 부하), `acme`·`ldap_it`·`vcsim`(외부 도구 없음).
- `upgrade.rs` `mixed_checks`: 섞인 판에서 `POST /network-zones`·영역 꼴 `POST /networks`가 409(`network-zones`), 커널 vxlan 서브넷
  네트워크 만들기가 409(`kernel-ipam`).

107-4(웹)에 넘길 것:
- 새 오류 코드(웹 `errors.*` 아직 없음): `zone_in_use`(409, `details.networks`)·`zone_immutable`(409)·`zone_backing_in_use`(409)·
  `zone_with_backing`(400)·`zone_not_found`(404)·`zone_unusable`(409, `details.reason`)·`ips_without_subnet`(400, 옛 `ips_without_sdn`
  대신)·`cloud_init_managed_nic`(400, 옛 `cloud_init_sdn_nic` 대신). `kernel_dhcp_unsupported`는 `no_node` 문구 안의 까닭(괄호
  `(kernel_dhcp_unsupported: …)` — `errors.ts`의 `noNode*` 덧붙임 표에 더할 것).
- 영역 목록은 `GET /network-zones` → `{revision, items: NetworkZoneView[]}`, watch는 종류 `network-zone`(107-1).
- 네트워크 만들기 요청: `{name, zone, tag?, spec: {subnets, folder}}`(`spec`은 없어도 됨). 웹 `ips_without_sdn`·`cloud_init_sdn_nic`
  번역 키는 새 이름으로 옮길 것.

### 107-3 (2026-12-15)
- 드라이버 `orbivisor-driver/src/dhcp/`: `codec.rs`(BOOTP 고정부·쿠키·옵션 TLV, 같은 번호 반복은 RFC 3396처럼 이음, `sname`·`file`
  안 읽음 = 옵션 52 무시, 답은 300바이트까지 0, 255바이트 넘는 값은 나눔), `reply.rs`(`Lease`·`reply()`·`destination()` — NAK·
  브로드캐스트 비트는 브로드캐스트, ciaddr 있으면 그 주소, 아니면 yiaddr; MAC은 늘 클라이언트 MAC), `frame.rs`(IPv4 머리·UDP 체크섬
  채움, **푸는 쪽은 체크섬을 보지 않음** — virtio 오프로드로 tap의 UDP 체크섬이 덜 채워질 수 있음), `socket.rs`(Linux
  `AF_PACKET`+`ETH_P_ALL`, 거르개를 **bind 전에** 달고 bind 뒤 쌓인 것을 비움, `AsyncFd::register`(1.54에서 `new`는 deprecated),
  그 밖 OS `Unsupported`), `mod.rs`의 `answer(frame, lease)`(프레임 → 답 프레임, 순수)·`serve`. BPF는 계획표에 더해
  **`PACKET_OUTGOING`을 버린다**(브리지가 tap으로 내보내는 다른 VM의 DHCP를 ETH_P_ALL이 함께 보므로) — 13명령, 바이트 시험과 작은
  해석기로 뜻 시험(IHL 옵션·조각·ARP·TCP).
- **코덱 골든은 실제 캡처가 아니다**: 이 환경에 세 클라이언트·캡처할 망이 없어 dhclient·systemd-networkd·udhcpc가 보내는 옵션 구성을
  RFC 2131/2132와 알려진 동작에 맞춰 손으로 짠 hex다(시험 파일 주석에 그렇게 적음). 실험실에서 실제 게스트 패킷으로 다시 볼 것.
- `reply` 표: 계획표에 더해 **옵션 54가 우리 server_id가 아닌 REQUEST에는 답하지 않음**(RFC 2131 §4.3.2), 50·ciaddr 둘 다 없는
  REQUEST는 NAK, NAK 옵션은 54만, INFORM ACK는 51·58·59 없음. DECLINE은 `answer`가 경고 로그.
- 방화벽: 계획표의 `ips`·`dhcp_guard` 두 칸 대신 **`FirewallNic.port: Option<PortSecurity{ips, dhcp_guard, only}>`** 한 칸(`only` =
  그룹 없는 NIC — 같은 `rules: []`가 "그룹 있는데 규칙 없음"과 구별되어야 해서; 리터럴마다 `port: None` 한 줄). 줄은 `meta protocol
  ip ip saddr != { ips, 0.0.0.0 } drop`·`meta protocol arp arp saddr ip != {…} drop`·`meta protocol ip6 ip6 saddr != { ips, fe80::/10,
  :: } drop`·`udp dport 67 drop`(가드), 자리는 MAC 검사 다음·`meta protocol arp return` 앞(ARP 검사가 return보다 먼저). 그룹 없는
  주소 NIC는 `o_`: MAC+포트 줄+`return`, `i_`: `accept`(관측만 NIC면 기록 줄도). `port: None`이면 글이 바이트까지 그대로(기존 스냅샷
  시험 그대로 통과). orbivisord `firewall_nics`는 `NetworkSpec::kernel_dhcp`로 가드를 정하고, 방화벽 watch에 `Kind::Network` 더함.
- **`VmSpec::has_simple_firewall`이 "그룹 있음 ∪ ips 있음"(단순 NIC)으로 넓어짐**(설계 §6) — 워커가 주소 있는 커널 NIC VM도 켜기
  직전에 방화벽을 넣고, API·스케줄러(`vms.rs`·`scheduler.rs`·`incoming.rs`)는 nftables 없는 노드를 거른다. **107-2 합칠 때**: API 시험
  노드(FakeStorage)가 `status.firewall: false`면 커널 NIC에 주소가 있는 VM의 배치가 `no_node`가 될 수 있다 — 시험 노드에 방화벽을
  켜거나 기대를 고칠 것.
- 107-2와 나눌 순수 함수(`orbivisor-types`): `NetworkSpec::kernel_dhcp(&ips) -> Option<(Ipv4Addr, &Subnet)>`(SDN 아님·DHCP IPv4
  서브넷에 든 첫 IPv4), `VmSpec::has_kernel_dhcp(&networks)`(내장 DHCP NIC가 있는 VM — **스케줄러 배치 조건 `kernel_dhcp_unsupported`는
  107-2 몫으로 남김**, 이 함수와 노드 기능 `kernel-dhcp`로).
- 에이전트 `orbivisord/src/dhcp.rs`: 대상은 `targets(me, vms, networks, bridge_mtu)` — 계획표의 "이 노드에서 도는 VM" 대신 **"다른
  노드에 있다고 적히지 않은 VM"(`status.node`, 없으면 `spec.node`)의 NIC 가운데 tap이 이 노드에 실제로 있는 것**(`if_nametoindex`
  실패 = 조용히 건너뜀, 오류 아님). 그래서 꺼진·배치 안 된 VM의 tap 이름 장치에도 붙는다(통합 시험이 이것을 씀). 서버 MAC
  `ipam::server_mac(net.id)`, server_id = `subnet.gateway()`(준 게이트웨이 또는 첫 호스트), MTU는 `spec.mtu()` 없으면
  `/sys/class/net/<bridge>/mtu`. tap 작업이 끝나면(ENETDOWN — VM 꺼짐·다시 켬) 에이전트를 깨워 다시 연다. 깨우기는
  `ReconcilerConfig.dhcp_wake: Option<Arc<Notify>>`(켜기 성공 직후 `notify_one`; 리터럴 셋에 `dhcp_wake: None`). 노드 상태는 바뀔 때만
  (`written` 기억 + `update_node_status`의 같음 검사), 답하는 tap도 오류도 없으면 `None`. Linux에서만 띄움(`cfg!(target_os)`).
- 기능: `feature_list`가 Linux에서 끝에 `kernel-dhcp`. bootstrap 시험의 `on_this_host`도 Linux에서 끝에 붙임(Linux CI 대비),
  `the_layout_feature…` 길이 셈 고침, 새 시험 `kernel_dhcp_is_announced_on_linux_only`.
- reconciler: `sdn_subnets` → `managed_subnets` — 서브넷 있는 커널 네트워크를 `ManagedNic{routed: false}`로(라우터 목록은 SDN만
  읽음). instance-id는 이미 `ips`를 담음(107-1 그대로). 시험 `cloud_init_of_kernel_nics_with_subnets_uses_the_addresses`.
- 경보: 조건 **`dhcp_failing`**(`AlertCondition::DhcpFailing` — 기본 규칙 이름 `default-dhcp-failing`이 `default-<조건>` 규칙을 따르게
  `node_` 없이), 리더·대상 노드, `is_kernel_dhcp()`, 기능 문 **`kernel-ipam`**(모든 노드가 아는 기능 — `kernel-dhcp`는 노드별이라
  문으로 못 씀): API 만들기 `require_feature`, `install_defaults`의 `eligible`과 `done` 둘 다, 트리 잎(`trees.rs`), CLI 조건 목록.
  기본 규칙 warning·300초. 기본 규칙 수 32→33, `tests/alerts.rs` 목록 셋·수 고침(18→19 등), 발화·풀림 시험
  `a_node_whose_dhcp_cannot_open_a_tap_raises_dhcp_failing` 더함. **웹(107-4)**: `pnpm gen:api` 뒤 조건 이름 번역
  (`web/src/tasks/failures/i18n/*.json`의 `dhcp_failing`)·`rules/tree.ts` 조건 목록이 필요할 수 있다.
- data-format: 같은 번호 1에 새 지문 `b481d450…`(경보 조건 하나 더).
- linux-kvm 통합 `orbivisord/tests/kernel_dhcp.rs`(`qemu-it`+`net-it`+Linux): 게스트 OS 대신 VM tap 이름의 veth(다른 끝은 이름공간)를
  VXLAN 브리지에 붙여 busybox udhcpc로 받음 → `ip mask router dns mtu`가 `IPAM주소 24 none 10.79.0.53 1450`, dnsmasq가 있으면 같은
  브리지에서 `DHCPDISCOVER`를 하나도 못 봄(가드), 노드 상태 `dhcp.serving == 2`, nft 테이블에 `o_<tap>`·`udp dport 67 drop`, 위조
  주소 ping 실패·제 주소로 돌리면 성공. **107-2(VXLAN 서브넷·NIC 주소 자동 할당 API)가 합쳐져야 돈다.** 이 Mac에서는 못 돌림.
- Linux 타입 검사: docker `rust:1-bookworm`(rustc 1.100, aarch64)에서 `cargo clippy -p orbivisor-driver -p orbivisord -p
  orbivisor-reconciler --all-targets --features orbivisord/qemu-it,orbivisord/net-it,orbivisord/sdn-it,orbivisor-driver/net-it -- -D
  warnings` 통과(소켓·`kernel_dhcp.rs`·`sdn.rs`·드라이버 `tests/firewall.rs` 리터럴 포함). 실행은 하지 않음.
- 실험실이 볼 것: 실제 게스트(cloud-init `dhcp`)가 내장 DHCP로 주소·MTU를 받는지, 실제 dhclient·networkd·udhcpc 패킷으로 코덱
  다시 확인, 바깥 LAN DHCP가 있는 bridge 영역에서 가드, VM 다시 켜기·이주 뒤 같은 tap 이름에 다시 붙는지(ENETDOWN → 다시 열기),
  보안 그룹 없는 주소 NIC의 통신이 그대로인지. (포트 보안 줄의 문법은 docker `debian:13`의 nftables 1.1.3으로 bridge 테이블에
  실제로 넣어 받아들여짐을 확인함 — `arp saddr ip != {…}`·`ip6 saddr != { …, fe80::/10, :: }` 포함.)
- 시험(macOS): orbivisor-types lib 1233, orbivisor-driver lib 660(새 dhcp 22·방화벽 3), orbivisord bins 517, orbivisor-reconciler 모두,
  orbivisorctl alerts 14, orbivisor-api `tests/alerts.rs` 54 통과. api lib의 `inventory::tests::scale_counts_contents_search`는 시간
  문턱 시험이라 이 기계가 다른 빌드로 바쁠 때 떨어짐(counts 62ms > 50ms — 이 단계 변경과 무관). `cargo build --workspace --tests
  --all-features`·clippy `-D warnings`·fmt·`name-test.sh` 통과.

### 107-2·107-3 합침 (2026-12-15)
- 107-2의 `VmSpec::needs_simple_firewall`·`uses_kernel_dhcp`와 107-3의 `has_simple_firewall`(주소 있는 비 SDN NIC까지 넓힘)·
  `has_kernel_dhcp`가 같은 일을 했다 → 107-3 쪽 둘만 남김. `has_kernel_dhcp`는 노드 에이전트와 같은 `NetworkSpec::kernel_dhcp`를 써서
  배치(`kernel_dhcp_unsupported`)와 에이전트가 같은 NIC를 본다. API(`vms.rs`·`incoming.rs`·`scheduler.rs`)와 reconciler `worker.rs`가 같은
  함수를 부른다.
- 107-1 겹침 검사 고침(7999702b): 바꾸기에서 쥔 값을 빼기 전에 같은 spec 안 겹침을 본다(쥔 주소를 NIC 둘에 넣는 바꾸기 거절).
- data-format: 107-2·107-3 줄을 둘 다 두고 합친 지문을 한 줄 더함.

### 107-4 (2026-12-15)
- `pnpm gen:api`를 다시 돌림(cargo 바이너리 — 서버 없이 됨): 107-3의 경보 조건 `dhcp_failing`이 `schema.d.ts`에 들어옴(3줄).
- `networks/zones.ts`: `useZones`(`GET /network-zones`, 키 `network-zones`), `backingKey`·`autoZoneName`·`zoneKeyOf`(서버 `zone_key`와 같은
  셈)·`zoneOf`·`zoneNetworks`·`zoneKindOf`·`backingLabel`·`tagKind`·`tagRange`·`suggestVni`(영역 `tags`가 있으면 그 안의 가장 작은 빈
  VNI — 서버 `next_free_vni`, 없으면 지금처럼 쓰인 것 다음). watch: `network-zone`을 `VIEW_KINDS`에(사건마다 영역 보기를 다시 읽음),
  네트워크 사건도 영역 보기를 다시 읽는다(네트워크 수). 노드 사건은 잦아 넣지 않음(노드 준비 수는 화면을 다시 열 때). 권한 종류
  `network-zone`(읽기 `system.read`).
- 네트워크 화면: 화면 안 탭 **네트워크·영역**(`?tab=zones`, 영역 서랍 `?zone=<이름>`도 영역 탭 — 서랍 주소의 `tab` 키와 겹쳐 서랍을
  열면 `tab`이 지워지므로 `zone` 키로도 탭을 정함). 메뉴는 그대로. 네트워크 표의 "종류" 열 → **"영역"**(영역 이름 + 종류 칩), "서브넷"
  열 → **"주소"**(서브넷마다 CIDR · DHCP/고정 + 사용률, 없으면 "관리 안 함"; 모든 IPAM 네트워크의 `/ips`를 읽음). 머리 단추는 탭마다
  "네트워크 만들기"/"영역 만들기"(관리자).
- 영역 탭 `networks/zones/ZonesTab.tsx`: 표(이름·종류·뒷받침·네트워크·노드 준비 `n/m 준비`(+VLAN 인식 꺼짐)·상태(쓸 수 있음/까닭)),
  행 메뉴 지우기(네트워크가 있으면 까닭과 함께 막음), 상세 서랍(사실 줄 종류·뒷받침·MTU·태그 범위, 설명, 노드 준비·SDN 링크, 그
  영역의 네트워크 링크와 볼 수 없는 수, 지우기 — 409 `zone_in_use`는 확인 창에 번역). 영역 고치기(PUT)는 화면에 두지 않았다(계획표에
  없음 — CLI·선언형).
- 영역 만들기 `networks/zones/ZoneCreate.tsx`(작성기 서랍): 패널 **종류**(카드 넷 — vxlan·overlay는 이미 있으면 "이미 있음(영역 x)",
  OVN 둘은 SDN 준비 전 막고 `/sdn` 링크) · **뒷받침**(bridge·physnet만: 노드가 알린 목록에서 "노드 n/m에 있음", 모두에 없으면 노란 글,
  직접 쓰기 칸도) · **이름**(뒷받침 자동, 겹치면 `-2`) · **MTU·태그 범위**(+설명). 요청 `{name, spec:{backing, description?, mtu?, tags?}}`.
  네트워크 화면 머리와 네트워크 만들기의 영역 패널("영역 만들기")이 연다 — 영역 패널에서 만들면 새 목록을 읽어 그 영역을 고른다.
- `NetworkCreate.tsx` 개편(`KindCards` 없앰): 패널 **영역**(넓게, 카드 = 이름 · 종류·뒷받침 — 설명 · "노드 n/m 준비", 못 쓰면 까닭,
  위임자는 vxlan·overlay만, 쓸 수 있는 것이 하나면 자동, 관리자는 "영역 만들기", 영역이 없으면 안내) · **이름** · 태그 패널은 종류별
  **"태그(VLAN)"**(bridge·physnet, 비우면 태그 없음, `vlan_aware` 거짓이면 경고) / **"VNI와 MTU"**(vxlan, VNI 제안 자동 칩) / **"MTU"**
  (overlay) · **주소**(카드 셋 DHCP로 자동/고정 주소/관리 안 함 + `SubnetsEditor`; 기본 vxlan·overlay DHCP + 다음 빈 /24, bridge·physnet
  관리 안 함, 물리망에서 고정·DHCP 카드에 권고 글, 고정·DHCP인데 서브넷이 없으면 오류 "서브넷을 하나 더합니다") · **폴더**. 줄마다
  DHCP 체크는 숨김(`dhcpFixed` — 주소 셋이 정함), 커널 영역은 IPv6 알리기 칸 숨김(`kernel`). 요청 `{name, zone, tag?, spec?:{subnets?,
  folder?, mtu?}}`(빈 `spec`은 안 보냄, MTU는 vxlan·overlay만). 프리셋 셋: 격리된 사설망(overlay, 없으면 vxlan + DHCP /24)·물리망
  VLAN(첫 bridge/physnet + 관리 안 함)·물리망 고정 주소(bridge + 고정, 서브넷은 사람이 씀); 위임자는 첫 것만. 도우미 초안
  (`fromRequest`)은 영역 꼴과 옛 꼴(뒷받침 칸 → 그 영역) 둘 다 읽는다. 처음 설정 도우미(`?setup=network`)는 쓸 수 있는 overlay 영역을
  고른다. 라우터 만들기의 "외부 네트워크 만들기"(빠른 카드)는 옛 꼴 그대로(서버가 받음).
- NIC 주소: `sdn/ips.ts` `ipamNetwork`(= SDN ∨ 서브넷 있음, 서버 `ipam::managed`)·`ipamNetworkNamed`(옛 `sdnNetworkNamed` 대신 —
  VM 폼·빌더 패널·요청·복제·배포·가져오기 모두)·`subnetModes`. VM 폼 `nic-*-ips`·빌더 Inspector `vb-ips`가 서브넷 있는 모든
  네트워크에서 보이고 서브넷마다 "CIDR(DHCP로 줌/고정 — cloud-init이 넣음)" 한 줄. cloud-init NIC 칸은 그런 NIC에서 숨기고
  `vmForm.ciManaged`("NIC n의 주소는 네트워크가 관리합니다…" — 옛 `ciSdn`). 빌더의 "고정 주소" 칩도 IPAM NIC에 막음(`sdnStatic` 문구를
  "서브넷"으로). NIC QoS(DSCP)는 그대로 SDN만. VM 화면 포트 꺼짐 칩은 SDN만(커널 NIC는 주소 없어도 오감).
- 네트워크 서랍: 서브넷 구획(`SubnetsSection`)을 모든 네트워크에(커널 네트워크는 IPv6 알리기 없음, 브리지 네트워크의 바꾸기는 관리자만 —
  서버 107-2 규칙), "연결된 VM" 탭은 IPAM 네트워크면 주소 표. **조정자 추가 요청**: 커널 네트워크에 서브넷을 더할 때 붙은 NIC(주소 없는
  것 — VM 목록에서 셈, 서브넷이 없으면 `/ips`가 409라 읽지 않음)가 있으면 저장 전 경고 "이 네트워크에 붙은 NIC N개에 주소가 정해지고
  주소 위조 막기가 켜집니다. 게스트가 다른 주소(LAN DHCP·손으로 정한 주소)를 쓰고 있으면 통신이 끊깁니다. 정해진 주소는 저장한 뒤
  연결된 VM 탭에서 봅니다."(`sdn.subnets.fillKernelNotice`).
- 오류 번역(두 언어): `zone_in_use`·`zone_immutable`·`zone_backing_in_use`·`zone_with_backing`·`zone_not_found`·`zone_unusable`(
  `details.reason`이 있으면 `zones.reason.*` 쉬운 말)·`ips_without_subnet`·`cloud_init_managed_nic`(옛 두 키는 지움). `errors.ts`의 표를
  `NO_NODE_REASONS`로 이름을 바꾸고 `(kernel_dhcp_unsupported` → `errors.noNodeKernelDhcp`.
- 경보: `dhcp_failing` 조건 이름(`alerts.condition`)·원인/할 일(`tasks/failures`)·`rules/tree.ts` `subjectOf` → node. 트리 잎
  목록(`TREE_KINDS`)에는 넣지 않음(`node_untrusted`처럼 리더 조건 — 다른 노드 조건과 같게).
- 노드: 노드 상세 **네트워크 탭**에 "내장 DHCP" 구획(`NodeDhcpSection` — 기능 `kernel-dhcp`나 `status.dhcp`가 있는 노드만, 정상/오류 칩,
  답하는 tap 수, 오류 줄). 계획표의 "노드 개요 네트워크 칸"은 개요에 네트워크 칸이 없어 네트워크 탭에 둠.
- 용어 다이어그램(사용자 요청): 주제 **"영역(zone)"** 더함(다이어그램 — 영역 bridge-vmbr0 안의 네트워크 둘·서브넷, 영역 종류 넷),
  `topicOfZoneKind`. 고친 글: 전체 흐름(바깥으로 가는 길은 영역), 브리지(서브넷을 두면 Orbivisor가 주소), VXLAN(서브넷·내장 DHCP, 라우터
  없음), SDN 이름 "오버레이(SDN·OVN)", 외부 이름 "물리망(physnet)", 서브넷(어느 영역에나), 주소 받기(내장 DHCP는 VM tap에서 그 NIC의
  IPAM 주소만, LAN에 답하지 않음, DHCP 가드·주소 위조 막기; 네트워크 만들기의 주소 셋), 보안 그룹(주소 있는 NIC는 그룹 없어도 위조
  막기), 어떤 걸 고를까(고른 것이 영역 종류, 서브넷은 어느 종류에나). 영역 카드·영역 만들기 종류 카드·주소 패널에 "용어 쉽게 보기".
- 문서(107-5)와 이름 맞출 것: 화면 탭 **"영역"**, 네트워크 만들기 패널 **[영역]·[이름]·[태그(VLAN)]/[VNI와 MTU]/[MTU]·[주소]·[폴더]**
  (태그 패널 이름이 종류마다 다름 — vxlan은 "VNI와 MTU", overlay는 "MTU"), 주소 카드 "DHCP로 자동·고정 주소·관리 안 함", 영역 카드,
  영역 만들기 패널 [종류]·[뒷받침]·[이름]·[MTU·태그 범위].
- 시험: `network.test.ts`(요청 바이트 넷 종류·검사·영역 열쇠·위임자 목록·VNI 제안·기본값·비슷하게·초안 두 꼴), `NetworksPage.test.tsx`
  (`chooseKind` 시험 → 영역: 고르기·용어 주제, 하나면 자동·검사, VLAN 인식 경고·고정 주소 서브넷, VXLAN VNI·MTU·DHCP, 영역 범위·
  `vni_in_use`, 위임자, 막힌 영역·SDN 링크, overlay 고정+IPv6, 프리셋·되돌리기·axe, 비슷하게, 영역 패널에서 영역 만들기; 영역 탭 표,
  서랍·지우기 409, 영역 만들기 서랍(종류 넷·브리지 고르기·OVN 막힘); 커널 서브넷 더하기 경고), `vmNics.test.tsx`(VXLAN+서브넷 NIC 주소
  칸·서브넷 줄·cloud-init 관리 문구·요청), `i18n.test.ts`(영역 오류·`zone_unusable` 까닭·`kernel_dhcp_unsupported`), `NodeDhcpSection.test.tsx`,
  `NetworkGuide.test.tsx`(영역 주제·`topicOfZoneKind`), `CreateDraft.test.tsx`(옛 꼴 초안 → 영역 꼴 요청), `SdnAuto.test.tsx`(설정 도우미 →
  overlay 영역), `LiveProvider.test.tsx`(watch 종류에 `network-zone`), `BuilderPage.test.tsx`(주제 이름).
- 확인: `pnpm test` 356 파일·4213 시험 통과, `pnpm lint`·`pnpm build` 통과.
- 화면으로 직접 보지 못함(이 기계에 실험실 서버 없음 — jsdom 시험과 빌드만): 카드 줄바꿈·서랍 겹침(네트워크 만들기 서랍 위 영역 만들기
  서랍)·영역 다이어그램의 글자 넘침은 실험실(107-5)에서 볼 것.

### 107-5 (2026-12-15)
- `docs/guide/network.md` 머리에 "영역·네트워크·서브넷" 절: 개념 그림(코드 블록 글 그림 — 안내서에 그림 파일·mermaid가 없어 그 꼴), 영역 넷 표
  (뒷받침·태그·주소를 주는 것·쓸 수 있는 때·네트워크 만드는 권한), `zone` 명령 예와 목록 열, 키퍼의 자동 영역(이름 규칙·`-2`·감사
  `network-zone.auto`), 영역으로 만들기(펼침·태그·오류·VNI 겹침), 주소 셋(DHCP·고정·관리 안 함 표, `--subnet` 낱말, 커널 서브넷 제약,
  게이트웨이는 준 경우만, bridge 비관리자 풀 안, 이미 쓰는 네트워크에 서브넷을 더하면 포트 보안이 곧 켜진다는 주의), 내장 DHCP(tap 위·그 NIC
  주소만·옵션·DHCP 가드로 바깥 LAN DHCP와 함께·`status.dhcp`·`kernel_dhcp_unsupported`·경보), 포트 보안(nft 줄의 뜻, 주소 없는 체계는
  `0.0.0.0`·링크 로컬만, 배치 `status.firewall`), 요구·섞인 판(`network-zones`·`kernel-ipam` 409, `kernel-dhcp` 노드별), CLI·API·오류 코드 표,
  Proxmox·NSX 견주기 표, 아직 없는 것. 계획표의 평평한 `{name, zone, tag, subnets, folder}` 대신 실제 꼴 `{name, zone, tag?, spec?:{subnets,
  folder, mtu}}`, `network show` 대신 `network list` ZONE 열, 오류 `zone_backing_in_use`를 적음.
- 기존 절 고침: VXLAN 네트워크(영역 말, `--zone vxlan` 예, 목록 ZONE·SUBNETS 열, VNI Raft 키, 한계에서 IPAM·DHCP 뺌), 물리 네트워크(영역과
  사슬의 이음 한 단락 — 제목·앵커 그대로, 바깥 링크 둘), 보안 그룹(그룹 없는 주소 NIC는 검사만, 늘 막는 것에 IP·ARP 위조 한 줄, 한계,
  스케줄러), SDN 머리(영역 이름)·Neutron/Proxmox 표의 IPAM·DHCP 줄, 네트워크와 서브넷(`--zone overlay` 예·목록 ZONE 열·`PATCH`가 단순
  네트워크도·웹 문구), VM NIC 주소(`ips_without_subnet`·`cloud_init_managed_nic`, 커널 NIC cloud-init), 공급자 목록 ZONE 열, SDN NIC 보안
  그룹 표의 IP 위조 줄, 버전이 섞인 클러스터에 계획 107 단락.
- `cluster.md` 기본 안전 규칙 28 → 29, 깔리는 기능 문(`kernel-ipam`), 표에 `default-dhcp-failing`(warning·300초). `declarative.md` 표에
  `NetworkZone`(`300-network-zones.yaml`, 적용 차례 네트워크 앞 — `ORDER` 확인). `docs/index.md` 진행 줄·설계·계획 줄. README 그대로.
- 웹 문구(영역 탭·작성기 [영역]·[태그]·[주소] 패널, VXLAN·SDN 절의 "[영역] 카드")는 107-4 계획표대로 적었다 — 107-4가 합쳐진 뒤 화면 이름이
  다르면 고칠 것.
- 링크 검사: 이 저장소에 검사 스크립트가 없어 GitHub 앵커 규칙으로 상대 링크·앵커를 보는 작은 파이썬으로 `docs/guide/*.md`·`docs/index.md`·
  README를 봄 — 새로 깨진 것 0(전부터 있던 `web-ui.md`·`vms.md`의 5건은 그대로, 이 단계와 무관).

### 실험실 (2026-12-15, main 4944d0c0)
- svc02 → svc01 업그레이드 뒤 둘 다 active. 키퍼가 기존 네트워크 `lan`으로 `bridge-vmbr0` 영역, SDN Ready라 `overlay` 영역을 만듦
  (`zone list`, NODES 2/2). 기존 VM test-vm·san-vm 그대로 running.
- `zone create vx --vxlan` → `network create t107 --zone vx --subnet 10.77.0.0/24`(VNI 1 자동, MTU 1450, 브리지 `oplv1`) →
  `vm create t107vm --nic t107 --node svc01`에 IPAM 주소 10.77.0.2.
- 게스트 이미지가 alpine ISO뿐이라 통합 시험처럼 VM tap 이름(`opb36f6c4174n0`)의 veth를 `oplv1`에 붙이고 이름공간에서 **실제 클라이언트
  dhcpcd 10.0.6**(Rocky baseos)으로 요청: DISCOVER→OFFER→REQUEST→ACK, 10.77.0.2/24, 임대 86400, Server-ID 10.77.0.1, 호스트 이름
  `t107vm`, MTU(26) 1450, 게이트웨이를 주지 않은 커널 네트워크라 라우터 옵션 없음(설계대로). 노드 `status.dhcp {serving: 1}`, 기능
  `kernel-dhcp`.
- 포트 보안: nft `o_<tap>` 체인에 MAC·`ip saddr`·`arp saddr ip`·ip6·`udp dport 67` 규칙. 같은 브리지의 다른 포트(10.77.0.50)로 정상 주소
  ping 성공, 주소 10.77.0.99로 바꾸면 100% 손실, MAC 바꾸면 100% 손실. DHCP 가드: 게스트 요청 중 다른 포트의 tcpdump에 DHCP 0개.
- **실험 주의:** 이름공간의 dhcpcd도 hook(`20-resolv.conf`)이 공유 `/etc/resolv.conf`를 덮어쓴다 — svc01 DNS가 비어 `nmcli general reload
  dns-rc`로 되살림. 손 시험에는 `-c /bin/true`(hook 끔). 시험 뒤 VM·네트워크·영역·이름공간·dhcpcd 지움.
- 못 본 것: 실제 게스트 OS(이미지 없음)의 MTU 적용·갱신(RENEW)·이주 뒤 tap 다시 붙기, 웹 화면 눈 확인(주인에게 부탁).
