# 계획 139-2 — NIC 허용 주소(VNF VM의 포트 보안 예외)

가지 `plan139-2-allowed-addr`(작업 공간 `~/ai-pjt/opLite-wt/p139-2`). 설계는 `docs/superpowers/specs/2026-12-20-plan139-nfv-design.md`
§139-2·§보안·§시험.

## 지금 모습

- 주소가 있는 NIC(`ips`)는 포트 보안으로 제 주소만 보낼 수 있다: 커널 NIC는 nftables 나가기 체인(`PortSecurity`, 계획 107 §6),
  SDN NIC는 OVN `port_security`(계획 65). 켜진 채 주소를 바꾼 NIC는 전환의 옛 주소도 받는다(`NicSpec::allowed_ips`, 계획 128).
- NIC 칸 바꾸기는 모두 VM 스펙 쓰기(`POST /vms`·`PUT /vms/{key}`)다 — CLI `vm nic add`도 VM을 읽어 `PUT`한다. 따로 된 NIC 끝점은 없다.
- 스펙의 NIC를 새 VM으로 옮기는 길: 복제·템플릿 배포(`POST /vms/{key}/clone`), 스냅샷 되돌리기, 백업 복원, 다른 클러스터에서 옮겨 오기
  (`fleet_incoming` — `check_attachments`), 묶음 만들기(`create_vm`), 선언형 적용(`create_vm`·`update_vm`), 네트워크 옮기기(NIC의
  네트워크를 바꿈), 복구 시험 넘기기(시험 VM의 NIC를 운영 네트워크로).

## 설계

1. **칸** `NicSpec.allowed_addresses: Vec<Cidr>`(`ips` 바로 뒤, 비면 쓰지 않음 — 옛 VM 바이트 그대로). 검증(`VmSpec::validate`):
   16개까지, 서로 겹치거나 같은 대역 없음(400 `invalid_nic`). `0.0.0.0/0`·`::/0`도 된다. 주소 없는 NIC는 IPAM이 주소를 채운 뒤
   `check_allowed_addresses_have_ips`가 본다(400 `invalid_nic` "allowed addresses need NIC addresses") — 주소가 없으면 포트 보안이
   없으므로 이 칸은 뜻이 없다.
2. **기능 상수** `nic-allowed-addresses`(목록 끝). 허용 주소가 있는 스펙은 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading` —
   옛 노드는 NIC의 모르는 칸을 거절한다). 업그레이드 시험 `MIXED_CHECKED`에 단언을 더한다.
3. **권한** `vms::check_allowed_addresses(state, principal, spec, before)`: 허용 주소가 비지 않은 NIC 가운데 "넓힌" NIC(저장된 같은
   NIC — 같은 MAC·같은 네트워크 — 의 목록에 없는 대역이 하나라도 있음, 새 NIC는 늘 넓힌 것)마다 그 NIC 네트워크의 `network.config`.
   없으면 403 `forbidden` "allowed addresses on network X need network.config on it". 그대로 두거나 빼기만 하면 보지 않는다(줄이기는
   흉내 범위를 넓히지 않는다). 부르는 곳: `check_attachments`(만들기·고치기·옮겨 오기·묶음)·`attachment_problems`(미리 확인·선언형),
   복제·배포(원본 스펙을 `before` 없이 — 템플릿의 목록을 가져와도 본다), 스냅샷 되돌리기(지금 스펙이 `before`), 백업 복원(주체가 있을
   때, `before` 없이), 네트워크 옮기기(원본 네트워크에 허용 주소 NIC가 있으면 대상의 `network.config`도), 복구 시험 넘기기(시험 VM에
   허용 주소 NIC가 있으면 대상 네트워크마다 `network.config`).
4. **커널 NIC**(드라이버 `firewall.rs`): `PortSecurity.prefixes: Vec<Cidr>`. 보낸 주소 집합(IPv4·ARP·IPv6 세 줄)에 `ips`와 함께 대역을
   넣는다. 익명 집합의 원소가 겹치면 nft가 거절할 수 있으므로 다른 원소에 덮이는 원소(같은 것 포함)는 뺀다. 대역이 없으면 글은 바이트까지
   그대로. orbivisord `port_security()`가 `nic.allowed_addresses`를 넘긴다. MAC 줄·DHCP 가드는 그대로.
5. **OVN**(`ovn_sync/nb.rs`): `port_security` 글 끝에 대역(`IP/plen`)을 붙인다(`addresses`는 그대로 — DHCP·ARP 응답은 `ips`만).
   `VmInputs`의 NIC 칸에 허용 주소를 더해 바뀌면 다시 맞춘다.
6. **감사**: 기존 VM 만들기·고치기 감사에 `nic[i].allowed=…`(바뀐 NIC만) 설명을 더한다.
7. **CLI**: `vm nic add … --allowed-address CIDR`(여러 번), `vm nic set VM NIC [--allowed-address CIDR]… | --no-allowed-addresses`,
   `vm get` NIC 표에 허용 주소.
8. **웹**: NIC 편집의 주소 칸 아래 "허용 주소" 글 칸(쉼표로 여럿)과 경고 글. 그 네트워크의 `network.config`가 없으면 칸을 막는다(값은
   보인다). 폼이 NIC를 다시 만들 때 값을 잃지 않게 `NicRow.allowedAddresses`로 오간다.
9. **안내서** `docs/guide/network.md`: 포트 보안 절과 SDN NIC 절에 허용 주소, 보안 알림.

## 보안

- 허용 주소는 같은 네트워크의 남의 주소로 보내기(흉내)를 연다. 그래서 VM 설정 권한(`vm.config`)이 아니라 NIC 네트워크의
  `network.config`(네트워크 관리자)가 있어야 넣거나 넓힌다. 스펙을 새 VM·다른 네트워크로 나르는 모든 길(복제·배포·되돌리기·복원·
  네트워크 옮기기·복구 시험 넘기기·옮겨 오기)이 같은 검사를 지난다. 주체가 없는 길(DR 엔진·복구 시험 Task의 복원)은 실행을 시작한
  관리자를 대신하므로 보지 않는다(지금 네트워크 권한과 같다).
- MAC 검사는 그대로(VNF도 제 MAC으로 보낸다). 보안 그룹 규칙도 그대로 걸린다. DHCP·ARP 응답·IPAM·원격 그룹 구성원은 `ips`만.
- 상한 16개, 겹침 없음, 주소 있는 NIC만. 기본은 빈 목록(지금과 같음). 입력은 `Cidr`로 풀어 nft·OVN 글에 사용자 글자가 들어가지 않는다.

## 시험

- 단위(types): 왕복·빈 목록 생략, 16개 상한, 겹침·같은 대역 400, 주소 없는 NIC 400.
- 단위(드라이버): 대역이 든 nft 줄, 덮인 원소 빼기(`0.0.0.0/0`), 대역 없으면 그대로.
- 단위(orbivisord): 커널 NIC의 `PortSecurity.prefixes`.
- 단위(OVN): `port_security` 끝의 대역, `addresses`는 그대로, `VmInputs`가 바뀜. 가짜 OVSDB 왕복.
- API(`tests/nic_allowed_addresses.rs`, FakeStorage): 관리자 넣기·지우기, `network.assign`만 있는 사용자의 만들기·NIC 더하기·고치기
  403과 그대로 둔 편집 200·줄이기 200, 복제 403, 400(겹침·17개·주소 없음), 409 `cluster_upgrading`, 감사 설명.
- CLI 파싱·본문, 웹 폼 왕복·검사·권한 막기.
