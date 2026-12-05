# 흐름 관측 → 보안 그룹 제안 — "VM이 실제로 누구와 어느 포트로 말하는지 보고, 그만큼만 여는 보안 그룹을 제안·검증·적용한다" (설계)

상위 설계: 계획 60 지표·경보, 계획 62·83 폴더·권한, 계획 65~67 SDN(OVN)·보안 그룹(OVN ACL)·부하 분산, 계획 73 선언형 적용·설정 이력·Terraform,
계획 79 데이터 형식·섞인 판, 계획 84 AI 운영 도우미(도구·승인 카드), 계획 85 화면 틀(T1~T5), 계획 87 계량(노드 수집기·곁 장부).

주인의 방향(2026-11-25 로드맵, 고정): **"flow observability → auto security-group suggestions"** — VMware NSX Intelligence·vRealize Network Insight가
관측한 흐름에서 마이크로 세그멘테이션 규칙을 권하는 자리. Proxmox VE에는 견줄 것이 없다. 남은 작업 문서의 다음 로드맵 "K8s → flow→SG → fleet → energy"의 둘째.
주인은 물음 없이 권고안으로 끝까지 나아가길 바란다 — 결정은 이 문서에 적고 물음은 §18에 둔다.

목표: (1) 고른 범위(VM·폴더·네트워크)의 VM NIC마다 **새 연결의 머리**(방향·상대 주소·프로토콜·목적지 포트)와 **판정**(허용·막힘·어느 규칙)을
단순 NIC(nftables)와 SDN NIC(OVN ACL) 모두에서 같은 꼴로 모으고, (2) 노드에 30일 묶어 두어 화면·API·CLI로 "이 VM은 누구에게서 무엇을 받고 누구에게 무엇을
보내나"를 보며, (3) 그 흐름에서 **VM 묶음(계층)과 묶음 사이 규칙**을 근거·확신도와 함께 제안하고, (4) 제안을 **기록된 흐름에 돌려 보아**(무엇이 막히나)
**사람이 승인**하면 "기록만" 모드로 걸었다가 막힐 뻔한 것이 없음을 본 뒤 집행으로 올리고, (5) 걸린 규칙의 **맞은 수·막은 수**를 계속 보여 준다.
패킷 내용(페이로드)은 모으지 않는다(§13).

## 1. 지금 있는 것(조사 2026-12-06, main `600560ad`)

### 1.1 보안 그룹 — 규칙은 CIDR뿐, 로그·카운터 없음
- 리소스 `SecurityGroup`(`crates/orbivisor-types/src/security_group.rs`): `SecurityGroupSpec{description, rules[≤200]}`(:22, `MAX_RULES` :12),
  `Rule{direction in|out, action accept|drop, protocol?: tcp|udp|icmp|icmpv6, ports?: "22"|"8000-8080", remote?: CIDR}`(:58, `deny_unknown_fields`).
  **원격은 CIDR 하나뿐** — 다른 그룹을 원격으로 가리키는 규칙(OpenStack `remote_group_id`, AWS SG 참조, NSX 그룹)이 없다. 그룹에 폴더가 없다(클러스터 하나의 이름 공간).
- 뜻: NIC의 그룹 순서 → 그룹 안 순서로 **처음 맞는 규칙**, 맞는 것이 없으면 **들어오기 막기·나가기 보내기**, 맺은 연결의 응답은 늘 허용
  (`nic_policy` :148이 펼침, 없는 그룹이면 끝에 나가기 막기). 같은 그룹 목록의 NIC는 `NicPolicy::key`(:123)로 묶인다.
  `NicPolicy::admits_in`(:134)이 "이 들어오는 패킷을 받나"를 순수 함수로 셈한다 — 부하 분산기의 보안 그룹 경고(`orbivisor-api/src/load_balancers.rs:493`)가 쓴다.
  **나가기 판정·원격 그룹·여러 흐름 한꺼번에 돌려 보기는 없다.**
- 끝점 `/security-groups`(`orbivisor-api/src/security_groups.rs` — 만들기·`PATCH`·지우기, 쓰기는 종류 `SecurityGroup`의 `Write` = `network.config` 루트),
  NIC에 걸기는 VM 스펙 `NicSpec.security_groups[≤8]`(`orbivisor-types/src/vm.rs:1034`, `vm.config`). 도는 VM도 그룹만 바꾸면 몇 초 안에 적용.
  선언형 종류(`orbivisor-api/src/declarative/kinds/security_group.rs`)·Terraform `orbivisor_security_group`(`terraform/docs/resources/security_group.md`)·
  CLI `security-group`·웹 `web/src/security-groups/{SecurityGroupsPage,SecurityGroupPage,rules}.tsx`(메뉴 "방화벽" 하나 — `web/src/layout/nav.ts` `one("securityGroups", …)`).
- 안내서 `docs/guide/network.md:74`(보안 그룹)·:149 "한계 — 다른 그룹을 원격으로 가리키는 규칙, **로그·카운터**, 속도 제한, 기본 정책 바꾸기는 없다".

### 1.2 집행 평면 둘
- **단순 NIC**(브리지·VLAN·VXLAN): 노드 에이전트 `orbivisord/src/firewall.rs`(`firewall_nics` :38, 0.5초 모아 :28, 60초마다 다시 :26)가 클러스터의 모든 방화벽 NIC를
  `orbivisor-driver/src/firewall.rs` `ruleset`(:30)으로 `table bridge opl_<태그>` 하나로 만들어 `nft -f -`(원자). NIC마다 체인 `o_<tap>`·`i_<tap>`(:58-87):
  `ct state established,related return|accept` → `ct state invalid drop` → 규칙 줄(`rule_line` :128) → `i_`는 끝에 `drop`. 맵 `out_nics`·`in_nics`(`ifname : verdict`, :89)와
  훅 체인 `forward`·`input`·`output`(:99). **그룹이 없는 NIC는 맵에 없어 conntrack·규칙을 타지 않는다.** 로그·카운터 문장 없음. 시험: `orbivisor-driver/tests/firewall.rs`
  (`net-it`, 이름공간 브리지 — CI `linux-kvm`, `.github/workflows/ci.yml:485`).
- **SDN NIC**: 리더 `OvnSync`(`orbivisor-api/src/ovn_sync/mod.rs`)가 `ovn_sync/acl.rs`로 그룹 목록마다 `Port_Group` 하나(`port_group` :122, 이름 `opl_<태그>_<h16>`)와
  ACL을 쓴다: DHCP 허용 32767(:35), 펼친 규칙 i번째 `32000 − i`(:37, `allow-related`|`drop`), 들어오기 기본 막기·나가기 기본 보내기 1000(:39).
  ACL `external_ids`에 `orbivisor:sg`·`orbivisor:rule`(:28-33)이 있지만 **`log`·`meter`·`name`·`label` 칸은 쓰지 않는다.** `Address_Set`도 쓰지 않는다.
  시험: 단위 `acl_tests.rs`, 실제 OVN `orbivisord --test sdn`(`sdn-it`, CI `ovn` :662)·`sdn_multinode`(CI `sdn-multinode` :698 — 컨테이너 셋, Geneve).
- OVN은 배포판 꾸러미(`ovn-controller.service` — `orbivisor-driver/src/ovn/host.rs:49`, 판 읽기 :629). 실험실은 **OVN 24.03.8**(`docs/guide/network.md:345`, `architecture.md:2131`).
  Orbivisor가 띄우는 중앙 단위는 `-vfile:info --log-file=…`(`ovn/units.rs:132-135`), chassis의 `ovn-controller` 로그는 배포판 자리(`/var/log/ovn/ovn-controller.log`).

### 1.3 주소·정체
- SDN NIC는 IPAM 주소 `NicSpec.ips`(vm.rs:1039)가 있고 OVN 포트 보안이 MAC·IP 위조를 막는다. **단순 NIC는 스펙에 주소가 없다**(게스트 에이전트 살아 있는 질의
  `GET /vms/{key}/guest`뿐, `VmStatus`에 IP 칸 없음). MAC은 모든 NIC의 스펙에 있다(`NicSpec.mac`). 부하 분산기 VIP·검사 주소(`lb-monitor` IPAM 행)·유동 IP·라우터 포트 주소는 Raft에 있다.

### 1.4 노드 쪽 수집·노드 로컬 자료
- 계획 87 계량: 노드 수집기 `orbivisord/src/metering/collector.rs`가 표본기의 5초 읽기를 받아 시간 칸을 만들고 Raft 명령 `Meter`로 내 **곁 장부 `metering.redb`**
  (Raft 스냅샷 밖, 구성원마다 한 벌)에 쌓는다(설계 `2026-12-03-metering-design.md` §4.1). 까닭은 "Raft 상태에 쌓으면 스냅샷·합류가 무너진다"(같은 설계 §1.3·§4.2 거절 a).
- 지표 기록은 노드마다 파일(RRD), 읽기는 그 노드에 RPC(`orbivisor-peer/src/metrics.rs` `ReadMetricsHistory`), 클러스터 모으기는 `orbivisor-api/src/fan_out.rs`
  `gather`(동시 32 :9)로 위트니스 뺀 노드에 묻고 합친다(`metrics_history.rs` 머리말).
- 패킷·바이트 합은 계량 장부에 VM 단위로 이미 있다(계획 87 — tap 카운터). **흐름(상대·포트) 단위 기록은 아무 데도 없다.**

### 1.5 권한·감사·이력·경보·AI
- 권한 31개(`orbivisor-types/src/authz.rs` `privileges!` :67~, `network.config` :98 = 네트워크·보안 그룹 쓰기), operator 역할(:274)에 `network.*` 쓰기는 `network.assign`뿐.
- 설정 이력(계획 73)은 spec 바뀜을 출처(`ChangeSource` — `orbivisor-types/src/history.rs:29`: api·web·cli·apply·terraform·task·system·assistant)와 함께 남긴다 — 보안 그룹·
  NIC 그룹 바꾸기도 이미 남는다. 감사 로그는 사람이 한 요청.
- 경보 조건(`orbivisor-types/src/alert.rs:295` `AlertCondition` — 노드·VM 지표, SDN 여럿, 하드웨어 …)에 흐름·방화벽 조건은 없다.
- AI 도우미 도구 13개(`orbivisor-api/src/ai/tools/mod.rs` :84~:357, 묶음 `AiToolGroup` `orbivisor-types/src/ai.rs:247`) — 흐름 도구 없음. 바꾸기는 `propose_change`
  (선언형 문서·되돌리기·VM 동작·비우기)로만, 사람이 승인 카드로 적용.

### 1.6 웹
- 방화벽 메뉴 하나(`/security-groups`, `/security-groups/:name` — `web/src/App.tsx:228-237`, 늦게 받는 조각). VM 상세 모니터는 "지표·사용량" 보기 둘
  (`web/src/vms/VmMetrics.tsx:17`). 2.5D 네트워크 토폴로지(`/networks/topology`, 계획 67)·인프라 지도(계획 75)에 흐름 선은 없다.

**결론**: 집행 평면 둘은 이미 conntrack 위의 "처음 맞는 규칙"이라 **새 연결의 첫 패킷이 규칙 하나에서 판정되는 자리**가 있다. 거기에 기록(로그)을 달면 판정·규칙까지
아는 흐름 기록을 두 평면에서 같은 꼴로 얻는다(§4). 모자란 것은 원격 그룹 규칙(제안이 IP 목록이 아니라 묶음을 가리키게)과 "막지 않고 기록만" 모드(안전한 적용)다.

## 2. 조사 — 다른 곳은 어떻게 하나 (2026-12-06)

| | NSX Intelligence (VMware) | Calico Enterprise/Cloud | Cilium Hubble | AWS | Orbivisor 계획 89 |
|---|---|---|---|---|---|
| 흐름 수집 | 호스트 전송 노드의 흐름(분산 방화벽 IPFIX 꼴)을 NSX Intelligence(별도 앱)로 | Felix 흐름 로그(정책 판정·`policies.pending` 포함, 집계 창) | eBPF 흐름(판정·정책 이름) | VPC Flow Logs(ENI마다 ACCEPT/REJECT, 1·10분 집계) | 집행 평면의 **새 연결 첫 패킷 로그**(판정·규칙 포함, §4) |
| 제안 | 경계(그룹·VM)와 기간을 골라 "Start New Recommendation" → 보호 안 된 들어오기·나가기·안쪽 흐름을 서비스(포트)별로 묶어 **그룹·정책·서비스** 제안, 기존 DFW 섹션의 원본·대상 고치기도 | 네임스페이스·호스트마다 **스테이지 정책**을 자동 생성, 안정화 기간·처리 간격, 허용 항목만 봄 | 오픈소스는 생성기 없음 — 정책 편집기(editor.cilium.io)에 흐름을 올려 손으로, 엔터프라이즈는 화면에서 흐름을 골라 정책 | SG 제안 기능 없음(Network Access Analyzer는 뜻밖의 경로 찾기) | 범위·기간 → **묶음(레이블·폴더·행동)과 묶음 사이 규칙**(원격 그룹), 확신도·근거 흐름, 기존 규칙 좁히기·안 쓰는 규칙 |
| 검토·적용 | Ready to Publish → 고치기 → 기존 규칙과의 차례를 정해 게시 | 받아들이기(엔진이 더 안 바꿈)·무시 → 스테이지 정책이 실제 흐름에 맞는지 본 뒤 **집행**으로 바꿈 | YAML을 사용자가 적용 | — | **돌려 보기**(기록된 흐름 중 막힐 것) → 승인 → **기록만**(audit) → 막힐 뻔한 것 0 확인 → 집행 |
| 적용 뒤 | 흐름 화면에 보호됨/안 됨 | 흐름 로그에 정책 판정 | 판정 | 흐름 로그 REJECT | 규칙 맞은 수·막은 수·막힐 뻔한 수, 안 쓰는 규칙, 경보 `flow_denied` |

OVN·OVS에서 흐름을 얻는 길:
- **ACL 로그**(`log`·`meter`·`name`·`severity` 칸): `ovn-controller`가 `acl_log` 모듈로 `name="…", verdict=allow|drop, severity=…, direction=…: tcp,…,dl_src=…,dl_dst=…,nw_src=…,nw_dst=…,tp_src=…,tp_dst=…`
  한 줄을 남긴다. 미터(`Meter`, `fair=true`, pktps 띠)로 묶음마다 상한. OpenStack Neutron ML2/OVN "network logging"이 이 길이다. `allow-related` ACL은 새 연결만 ACL 단계를 타므로 연결마다 한 줄.
- **ACL 샘플링**(`sample_new`·`sample_est` → `Sample`·`Sample_Collector`, IPFIX/psample): OVN **24.09**부터(실험실 24.03.8에는 없음) — 바이트 수까지 되나 판 요구가 높다(§4.2 거절).
- **OVS IPFIX/sFlow**(브리지 단위 표본): 판정·규칙을 모르고, OVS를 타지 않는 단순 NIC(리눅스 브리지)는 못 본다.
- **conntrack 사건**(ctnetlink NEW·DESTROY + `nf_conntrack_acct`): OVS 커널 경로의 `ct()`·브리지 nftables 모두 같은 커널 conntrack을 써서 바이트까지 오지만 **막힌 연결은 항목이 없다**(막은 것을 못 봄) — 후속 보강(§17).
- 리눅스 nftables: `log group N`(NFLOG — `nfnetlink_log`로 사용자 공간에, 브리지 family는 물리 들어온/나간 장치(tap)를 줌), `limit rate`, 이름 있는 `counter`, 이름 있는 집합(`set … flags interval`).

출처: [NSX Intelligence 제안](https://docs.vmware.com/en/VMware-NSX-Intelligence/4.1/user-guide/GUID-301C25CB-211D-4F4A-9091-2F620FE397CB.html),
[Calico 정책 제안](https://docs.tigera.io/calico-cloud/network-policy/recommendations/policy-recommendations),
[Calico 스테이지 정책](https://docs.tigera.io/calico/latest/network-policy/staged-network-policies),
[Cilium 정책 편집기](https://cilium.io/blog/2021/02/10/network-policy-editor),
[Neutron ML2/OVN 네트워크 로깅](https://docs.openstack.org/neutron/latest/contributor/internals/ovn/ovn_network_logging.html),
[OVN ACL 샘플링 패치(ovs-dev)](https://mail-archive.com/ovs-dev@openvswitch.org/msg87106.html).
공통 모양이 이 설계의 모양이다: **(1) 판정이 붙은 흐름을 모으고, (2) 기간·범위를 정해 묶음과 서비스로 접고, (3) 사람이 고친 뒤, (4) 막지 않는 단계에서 실제 흐름과 맞춰 보고, (5) 집행한다.**

## 3. 목표·목표 아님

### 3.1 목표
1. **흐름 관측**: 관측 범위(`FlowWatch` — §5.1)의 NIC는 그룹이 있든 없든 새 연결마다 `(NIC, 방향, 상대 IP, 프로토콜, 목적지 포트|ICMP 형, 판정, 규칙)`를 기록. 단순 NIC·SDN NIC
   같은 꼴, x86·aarch64(TCG 실험실 포함) 모두.
2. **보관·질의**: 노드 로컬 `flows.redb`에 시간 칸 30일(설정 1~90), 노드에 묻고 합치는 `GET /flows`(VM·폴더·네트워크·그룹 범위, 상대·포트·VM 쌍으로 묶기), 상대 주소를 VM·LB·유동 IP·라우터·
   바깥으로 풀기.
3. **보안 그룹 확장**: 원격 그룹 규칙 `Rule.remote_group`(§7.1), "기록만" 모드 `SecurityGroupSpec.mode: audit`(§7.2), 규칙별 맞은 수·막은 수(`GET /security-groups/{key}/hits`).
4. **제안**: `FlowSuggestion`(§8) — 묶음(레이블·폴더·행동 닮음), 묶음 사이·바깥과의 들어오기 규칙(나가기는 고르면), 원격 그룹, 포트 범위 접기, 확신도·근거, 기존 그룹의
   좁히기·안 쓰는 규칙. 고치기(묶음 이름·VM 옮기기·규칙 빼기).
5. **돌려 보기·적용·지켜보기**: 기록된 흐름에 제안(또는 손으로 고친 그룹)을 돌려 막힐 흐름 목록(§9), 승인 → Task로 그룹 만들기·NIC에 걸기(`audit` 먼저) → 막힐 뻔한 흐름 0 확인 →
   집행, 적용 뒤 14일 관측을 저절로 이어 맞은 수·막은 수.
6. **표면**: API·OpenAPI·CLI `orbivisorctl flow …`·웹(방화벽 메뉴 안 탭 "흐름"·"제안", VM 모니터 "흐름" 보기, 그룹 화면의 맞은 수·돌려 보기)·경보 `flow_denied`·AI 읽기 도구 `flows`.
7. 시험: 순수 함수(파서·판정·제안·돌려 보기) 단위, FakeStorage API, nft 이름공간·실제 OVN(CI 탐침), 실험실 svc01·svc02 두 노드(VXLAN 단순 NIC + SDN Geneve).

### 3.2 목표 아님
- 패킷 내용·L7(HTTP 경로·DNS 이름) — 머리만(§13). NSX의 L7 규칙·Cilium의 DNS 정책은 없다.
- 흐름별 바이트·지속 시간(conntrack 회계) — VM 합은 계량(계획 87)이 이미 한다. 흐름 바이트는 후속(§17).
- 모든 VM을 늘 관측(기본 꺼짐 — 관측은 범위·기간을 정해 켬. §18 물음 3).
- 계속 도는 자동 제안 엔진(Calico처럼 스스로 갱신) — 사람이 기간을 정해 한 번 셈, 다시 셈은 단추(§8.6).
- 사람 승인 없는 자동 적용·자동 집행 올리기.
- 노드 자신(호스트)·물리 장비의 흐름, 노드 사이 Raft·마이그레이션 트래픽.
- 그룹의 폴더·위임(그룹은 지금처럼 클러스터 하나의 이름 공간, 쓰기는 `network.config`).
- 바깥 SIEM으로 내보내기(syslog·IPFIX 내보내기) — 후속.

## 4. 수집 길 (결정 1)

### 4.1 채택 — "집행 평면에서 새 연결의 첫 패킷을 기록한다"

```
 단순 NIC: nftables bridge opl_<태그>                       SDN NIC: OVN ACL (Port_Group)
   o_<tap>/i_<tap> 체인: ct new 규칙 줄에 log group 4211          관측 NIC의 Port_Group ACL에 log=true, meter=orbivisor_flowlog,
   prefix "ov1:<판정>:<규칙 꼬리표>" + limit + 카운터              name="ov1:<판정>:<규칙 꼬리표>"
          │ NFLOG(netlink, 머리 128바이트, physin/physout = tap)            │ ovn-controller acl_log 한 줄(그 chassis의 ovn-controller.log)
          ▼                                                                   ▼
 orbivisord flows 수집기: 파싱 → NIC 찾기(tap·MAC) → 상대 풀기(§6.3) → 분 칸 모으기(메모리) → 시간 칸 → flows.redb(노드 로컬)
```

1. **관측 NIC**(`FlowWatch`가 덮는 NIC, §5.1)만 기록한다. 관측 아닌 NIC의 규칙 줄·ACL은 지금과 바이트까지 같다(고정물 시험).
2. **단순 NIC**: `ruleset`에 관측 NIC 표시를 더한다.
   - 그룹이 있는 관측 NIC: 각 규칙 줄 앞에 `limit rate <r>/second burst <b> packets log group 4211 snaplen 128 prefix "ov1:<a|d|w>:<꼬리표>"`을 같은 맞춤 조건으로 둔 줄을 하나 더
     (nft 한 줄에 `limit`가 걸리면 넘친 패킷은 그 줄의 판정까지 건너뛰므로 기록 줄과 판정 줄을 나눈다). 끝 `drop`(들어오기 기본)도 기록 줄 `ov1:d:default-in`.
     나가기 기본 보내기는 `ov1:a:default-out`.
   - 그룹이 없는 관측 NIC: 맵에 넣고 체인은 `ct state established,related return` → `ct state invalid return`(지금 거르지 않는 NIC이므로 막지 않음) →
     `ct state new limit … log … prefix "ov1:o:observe"` → `return`/`accept`. **뜻은 지금과 같다(모두 통과)**, 비용은 그 NIC의 conntrack.
   - NIC마다 이름 있는 카운터 `fl_<tap>`(ct new 패킷 수) — 수집기가 1분마다 읽어 기록 수와 견주어 **표본 비율**(`sampled`, §6.2)을 셈.
3. **SDN NIC**: `OvnSync`가 관측 NIC를 **관측 표시가 붙은 따로 된 Port_Group**에 넣는다(`NicPolicy::key()` + `",observe"` — 같은 그룹 목록이라도 관측 NIC만 로그가 켜짐).
   그 Port_Group의 ACL에 `log=true`, `meter="orbivisor_flowlog"`, `severity=info`, `name="ov1:<판정>:<꼬리표>"`(63자 안). 그룹 없는 관측 NIC는 "관측만" Port_Group
   (`to-lport`·`from-lport` `ip` `allow-related` + 로그, 우선순위 1000 — 모두 통과). NB `Meter` 행 `orbivisor_flowlog{fair: true, unit: pktps, bands: [{action: drop, rate, burst_size}]}`.
   노드의 SDN 에이전트가 시작·60초마다 `ovn-appctl -t ovn-controller vlog/set acl_log:file:info`(멱등)를 하고, 수집기가 `ovn-controller.log`의 `acl_log` 줄을 꼬리 읽기한다
   (inode 바뀜 = logrotate, 줄 앞부분 시각 검사, 우리 `ov1:` 이름만). 로그 자리는 배포판마다 설정(`[flows] ovn_log`, 기본 `/var/log/ovn/ovn-controller.log`).
4. **어디서 찍히나**: OVN은 들어오기 파이프라인(from-lport ACL)을 보낸 VM의 chassis에서, 나가기 파이프라인(to-lport ACL)을 받는 VM의 chassis에서 돈다 — 그래서
   NIC마다 자기 노드의 ovn-controller가 자기 쪽 판정을 남긴다. nftables도 tap이 그 노드에 있다. **흐름 기록은 늘 그 NIC를 돌리는 노드에 생긴다**(§6).
5. **꼬리표**(`orbivisor-types/src/flow.rs` `LogTag`, 89-1): `ov1:<판정>:<그룹 id 앞 12자>.<그룹 안 순번>|default-in|default-out|missing|observe`.
   판정 `a`(허용)·`d`(막음)·`w`(막을 뻔함 — 기록만 모드 §7.2)·`o`(관측만). 판 `ov1`이 바뀌면 파서가 둘 다 읽는다. 사용자 글자는 들어가지 않는다(지금 규칙 글과 같은 원칙).

### 4.2 거절한 것
| 안 | 거절 까닭 |
|---|---|
| (a) conntrack 사건(ctnetlink)만 | 두 평면을 한 길로 보고 바이트까지 오지만 **막힌 연결을 못 본다**(항목이 확정되지 않음) — "막힘·막힐 뻔함"이 이 기능의 절반이다. 단순 NIC는 bridge conntrack 항목 하나를 두 NIC 체인이 함께 지나 NIC 귀속이 흐려지고, OVN은 영역(zone) → 포트 표를 OVS에서 따로 읽어야 함. 바이트 보강용 후속(§17) |
| (b) OVN ACL 샘플링(`sample_new`·IPFIX) | OVN 24.09·OVS 3.4 이상 — 실험실·지원 배포판(24.03)에 없음. 단순 NIC는 따로 길이 필요. 판이 오르면 SDN 쪽만 갈아 끼움(§17) |
| (c) OVS IPFIX/sFlow 브리지 표본 | 판정·규칙을 모름, 표본 패킷에서 방향·서버 포트를 짐작해야 함, 리눅스 브리지 단순 NIC는 못 봄 |
| (d) tap에 eBPF(tc) | 두 평면에 같은 자리지만 판정을 모르고(나가는 쪽은 결정 전, 들어오는 쪽은 결정 뒤), BPF 빌드 도구·CAP_BPF·커널 판 차이를 CI·두 아키텍처에 들임 |
| (e) tap에 nft `netdev` family(ingress·egress)로 SYN·새 UDP 기록 | 평면 하나로 되나 판정을 모르고, UDP "새 연결"을 상태 없이 짐작(동적 집합 + 시간 제한)해야 함 |
| (f) 게스트 안 에이전트(`ss`·eBPF) | 게스트 협조가 필요, 믿을 수 없음, Windows |
| (g) 계량(계획 87) 표본기에 덧붙임 | 계량은 tap 카운터(바이트·패킷 합)뿐 — 상대·포트가 없음 |

### 4.3 기록 양과 상한
- 로그는 **새 연결마다 한 줄**(맺은 연결의 패킷은 ACL·규칙 줄을 타지 않는다 — 단순 NIC는 `ct state established,related`가 규칙 앞, OVN은 맺은 연결이 ACL 단계를 건너뜀).
  막힌 패킷은 다시 보낼 때마다 한 줄(TCP SYN 재전송) — 상한이 막는다.
  **89-4 실험 결과**: OVN은 맺은 연결의 원래 방향 패킷도 ACL로 다시 판정한다(`acl_hint` `reg0[8]` — ACL이 바뀌면 맺은 연결도 막으려고).
  그래서 `allow-related` + `log` ACL 하나는 **패킷마다** 한 줄을 남긴다(실험실 OVN 26.03.4에서 확인). 기록하는 허용 ACL은 `ct.new && (…)`에 기록을 단 행과
  그 바로 아래 우선순위의 기록 없는 짝으로 나눈다 — 새 연결마다 한 줄, 뜻은 그대로. 답을 받기 전 UDP·다시 보낸 SYN은 아직 "새 연결"이라 수집기가 같은 5튜플을
  1초 안에 하나로 센다.
- 상한(설정 `[flows]`, 클러스터 설정 `flows.log_rate`로 덮음): 단순 NIC는 **NIC마다 규칙 줄마다 200/초·burst 100**, OVN은 미터 **ACL마다 chassis마다 200 pktps·burst 100**(`fair`).
  넘친 것은 기록하지 않고 카운터·미터 통계(`ovs-ofctl -O OpenFlow15 meter-stats br-int`)로 "몇 개를 놓쳤나"를 셈해 그 분 칸에 `sampled`(§6.2).
- 수집기 예산: 노드당 **초당 기록 1만 줄을 CPU 0.5코어·메모리 64 MiB 아래**(분 칸 표 상한 20만 열쇠, 넘으면 상대 IP를 접음 §6.2). 이 예산을 넘는 노드는 상한을 낮추라는 경고(노드 status
  `flows.overloaded`, 경보 아님).
- OVN 로그 파일 증가: 초당 200줄 × ~300바이트 ≈ 60 KB/s(상한에서) — 배포판 logrotate(하루·압축)에 맡기고 안내서에 적음. 관측이 끝나면 `log=false`로 돌아가 늘지 않는다.

## 5. 관측 범위 — `FlowWatch` (결정 2)

### 5.1 리소스
- 새 Kind **`FlowWatch`**(Raft — 작다): `spec{scope, until: 유닉스 초, log: {allowed: true, denied: true}, note?}`,
  `scope = {vms: [id]} | {folder: id, recursive: true} | {network: id} | {security_group: id} | {labels: {k: v}}`(하나만), `until`은 만들 때부터 **최대 30일**(기본 7일 — §18 물음 2),
  `status{nics: n, nodes: [{node, nics, last_record_ms, sampled_pct}], expired: bool}`(status는 리더가 60초에 한 번, 바뀔 때만).
- 범위는 **켤 때가 아니라 늘 다시 셈**한다(폴더에 새로 든 VM도 관측). NIC 하나라도 덮는 관측이 있으면 그 NIC는 관측 NIC. 관측의 `log.allowed=false`면 허용 줄은 기록하지
  않음(막힌 것만 — 적용 뒤 지켜보기에 알맞음).
- 끝난 관측(`until` 지남)은 리더 정리 작업이 `expired`로 두고 7일 뒤 지운다. 기록은 보존 기간대로 남는다.
- 상한: 관측 64개, 관측 NIC 합 5,000(넘으면 409 `flow_watch_limit`).

### 5.2 왜 Raft 리소스인가
- 두 평면의 규칙을 만드는 쪽(노드 방화벽 에이전트·리더 `OvnSync`)이 모두 Raft를 보고 맞추므로, 관측도 Raft에 있으면 지금 맞춤 고리(0.5초 모아·60초마다)를 그대로 탄다.
- 거절: 노드마다 로컬 설정 — VM이 옮겨 가면 따라가지 않는다. 거절: NIC 스펙 칸(`NicSpec.observe`) — VM 스펙을 바꾸면 설정 이력·리비전·선언형 드리프트가 생기고 `vm.config`가 필요하다.

## 6. 모으기·보관 (결정 3)

### 6.1 열쇠와 값
`FlowKey`(`orbivisor-types/src/flow.rs`):

| 칸 | 뜻 |
|---|---|
| `vm`·`nic` | 기록한 NIC(VM id, NIC 순번) — 단순 NIC는 NFLOG의 physin/physout tap → `tap_name`, OVN은 `to-lport`면 `dl_dst`, `from-lport`면 `dl_src` MAC → NIC |
| `dir` | `in`(이 NIC로 들어오는 새 연결 — 이 VM이 서버) · `out`(나가는 — 이 VM이 손님) |
| `peer` | 상대 IP(들어오기면 보낸 주소, 나가기면 받는 주소) |
| `proto`·`port` | tcp·udp는 **목적지 포트**(서버 포트 — 보낸 쪽 임시 포트는 버림), icmp·icmpv6은 형, 그 밖은 IP 프로토콜 번호 |
| `verdict` | `allow`·`deny`·`would_deny`·`observe` |
| `rule` | 꼬리표의 규칙(그룹 id + 순번, `default-in`·`default-out`·`missing`·`observe`) |

값: `count`(기록된 새 연결 수), `first_ms`·`last_ms`, `peer_ref`(풀린 상대 — §6.3), `sampled`(그 칸 동안 놓친 기록이 있었음).

### 6.2 칸·접기·상한
- 메모리 **분 칸**(최근 60분, 화면 "지금" 보기) → 정시마다 **시간 칸**으로 접어 `flows.redb`에 쓴다(열린 시간 칸은 1분마다 덮어쓰기 — 데몬이 죽으면 ≤1분 잃음).
- VM·시간마다 열쇠 상한 **2,000** — 넘으면 `peer`를 /24(IPv6 /64)로 접은 열쇠로, 그래도 넘으면 `peer = *`로(방향·프로토콜·포트·판정은 늘 남김). 접힌 칸은 `folded`.
- `sampled`: 단순 NIC는 카운터(ct new 수) − 기록 수 > 0, OVN은 미터 띠의 버린 수 > 0인 분이 그 칸에 하나라도 있으면.

### 6.3 상대 풀기
기록 때(그 시각의 Raft로) 상대 IP·MAC을 푼다 — 주소가 나중에 다른 VM에 가도 기록은 그때의 정체를 지닌다:
1. 같은 L2의 MAC → VM NIC(단순 NIC 상대는 이것이 거의 전부 — 스펙의 MAC), 2. SDN IPAM 주소(`NicSpec.ips`) → VM NIC, 3. LB VIP·검사 주소, 유동 IP(→ 그 VM),
4. 라우터·게이트웨이 포트, 노드 주소(`node`), 5. 그 밖은 `external`(사설 대역이면 `external_private`). `peer_ref = {kind: vm|lb|lb_monitor|router|node|external|external_private, id?, nic?}`.
- 풀기 표는 수집기가 Raft watch로 메모리에 두고(VM·네트워크·LB·유동 IP·라우터·노드 바뀜에 0.5초 모아 다시 만듦), 노드 메모리 상한 16 MiB(5,000 VM 기준 ~4 MiB).

### 6.4 보관 — 노드 로컬 `flows.redb` (결정 3)
- `{data_dir}/flows.redb`(자체 판 1, 메타 표에 판·보존 정리 시각): 표 `flow_hour`(열쇠 (vm u128, hour u32) → 그 VM·시간의 칸 목록, varint + lz4), `rule_hour`(열쇠 (그룹 id, hour)
  → 규칙 순번마다 맞은 수·막은 수 — 맞은 수 질의를 빠르게), `meta`.
- **크기 예산**: 노드에 관측 VM 30대, VM·시간마다 열쇠 평균 30개 × ~24바이트(압축 전) → 30 × 24 × 30일 × 30 × 24 B ≈ **16 MiB/노드/30일**. 위쪽(VM·시간마다 2,000 열쇠, 관측 VM 100대):
  100 × 720 × 2,000 × 24 B ≈ 3.3 GiB — 그래서 **노드 파일 상한 512 MiB**(설정), 넘으면 오래된 시간부터 지우고 `meta.truncated_before`(질의 답에 `incomplete`).
- 보존: 하루 한 번 30일(설정 1~90) 넘은 시간 칸을 지움. redb 작은 줄이라 계획 87 §4.3처럼 풀린 페이지를 다시 씀 — 시험이 31일치를 넣고 지우기를 되풀이해 파일이 상한 안에 머무는지 본다.
- **거절 — Raft 상태·곁 장부(계획 87)**: 흐름은 양이 계량의 수십~수백 배이고 장부(한 번만 셈·몇 년)가 아니라 관측 자료다. 노드를 잃으면 그 노드의 흐름도 잃는 것을 받아들인다
  (제안은 Raft에 남음 — §8.5). 곁 장부처럼 모든 구성원이 한 벌씩 들면 크기가 구성원 수만큼 곱해진다.
- **거절 — VM을 따라 기록을 옮기기**(지표 기록의 `PushMetricsHistory`처럼): 흐름 질의는 어차피 범위의 모든 VM을 노드마다 물어야 하므로 옮기지 않고 질의 때 모든 노드에 묻는다(§6.5).

### 6.5 질의 — 노드에 묻고 합치기
- 새 피어 RPC `ReadFlows{scope: [vm id], from_hour, to_hour, group_by, filters, limit}` → 각 노드가 **자기 파일에서 먼저 합쳐**(기간 전체를 열쇠로 접고 count 더함, first·last
  최소·최대) 답(답 상한 16 MiB, 넘으면 `truncated`). API 노드는 `fan_out::gather`로 위트니스 뺀 모든 노드에 묻고 합친다. 답하지 않은 노드는 `incomplete_nodes`.
- 지금 시간(열린 칸)·"지금" 보기는 노드 메모리에서. 같은 질의는 API 노드에서 10초 캐시(지표 클러스터 모으기와 같은 방법).
- 시간 경계: 시간 칸(UTC 정시) 단위로 자른다 — 30분 범위를 물어도 시간 칸 단위(화면이 알림).

## 7. 보안 그룹 확장

### 7.1 원격 그룹 `Rule.remote_group` (기능 `sg-remote-group`)
- `Rule`에 `remote_group: Option<String>`(그룹 이름, `remote`와 함께 쓸 수 없음 — 400 `remote_conflict`). 뜻: "그 그룹을 건 NIC들의 주소"(OpenStack `remote_group_id`·AWS SG 참조와 같음).
  자기 그룹 이름도 됨(같은 계층 안).
- 주소 모으기(`orbivisor-types` `group_members(groups, vms)` — 순수 함수): 그 그룹을 건 **SDN NIC의 `ips`**. **단순 NIC는 넣지 않는다**(스펙에 주소가 없고 보낸 IP 위조를
  막지 않아 정체가 약함 — §1.2·§1.3). 단순 NIC 구성원이 있는 그룹을 원격으로 쓰면 그 그룹 status에 `unresolved_members: n`·경고, 제안은 그 경우 CIDR로 씀(§8.3).
- 집행: OVN은 그룹마다 `Address_Set` `opl_<태그>_sg_<h12>_ip4`·`_ip6`(주인 표시 `external_ids`), ACL match `ip4.src == $opl_…_ip4`. 단순 NIC는 테이블 안 이름 있는 집합
  `set sg_<h12>_v4 { type ipv4_addr; flags interval; }`·`_v6`, 규칙 `ip saddr @sg_<h12>_v4`. 구성원이 바뀌면 주소 집합만 바뀐다(ACL·규칙 줄은 그대로).
- 지우기: 다른 그룹의 규칙이 가리키는 그룹은 409 `security_group_in_use{by_rule}`. 이름 바꾸기는 없음(지금도 없음).
- `NicPolicy`·`admits_in`·새 `admits_out`이 구성원 주소 표를 받아 판정(LB 경고·돌려 보기·두 평면이 한 함수).
- 선언형 종류·Terraform 스키마(`rule.remote_group`)·CLI 규칙 글(`in accept tcp 5432 @app` — `@이름`)·웹 규칙 편집기(원격 칸에 CIDR|그룹 고르기).

### 7.2 "기록만" 모드 `SecurityGroupSpec.mode` (기능 `sg-audit`)
- `mode: enforce`(기본, 비면 쓰지 않음) | `audit`. `audit` 그룹의 **`drop` 규칙은 "기록하고 통과"**(판정 `would_deny`): 단순 NIC는 `log … prefix "ov1:w:…"` + `accept`(`in`)·`return`(`out`),
  OVN은 `allow-related` + `log` + `name="ov1:w:…"`. 처음 맞는 규칙의 뜻은 그대로다 — 집행이었다면 거기서 막혔을 패킷이 거기서 통과할 뿐이라 뒤 규칙은 상관없다.
- NIC 기본 들어오기 막기도: **NIC의 그룹이 모두 `audit`일 때만** `would_deny` + 통과. 하나라도 `enforce`면 기본 막기는 그대로(이미 집행 중인 NIC를 느슨하게 하지 않음).
- `audit` 그룹을 건 NIC는 저절로 관측 NIC(막힐 뻔한 것을 기록 — `log.allowed`는 관측 범위가 따로 켜야). 웹·CLI·`node get`에 "기록만" 표시, 경보 없음(돌려 보기·화면이 몫).
- `audit` → `enforce` 바꾸기는 그냥 `PATCH`(§9.3의 "집행으로 올리기"가 부름).

### 7.3 규칙 맞은 수
- `GET /security-groups/{key}/hits?from&to` → 규칙 순번마다 `{allowed, denied, would_deny, last_ms}`·기본 들어오기 막은 수 — 노드의 `rule_hour`를 모음(§6.5와 같은 길).
  **관측 NIC에서만 센다**(로그가 켜진 곳) — 답에 "센 NIC 수/그 그룹을 건 NIC 수"를 함께.
- "안 쓰는 규칙": 기간 동안 모든 NIC가 관측되었는데 맞은 수 0인 규칙(제안 §8.4가 씀).

## 8. 제안 (결정 4)

### 8.1 요청
`POST /flow-suggestions {name?, scope(§5.1 꼴), window: {from, to}, group_by: auto|label:<키>|folder|behavior|none, egress: false, include_denied: false}` → 리소스 `FlowSuggestion`
(Raft) + Task `flow-suggest`(202). 셈은 API 노드에서(흐름 모으기 §6.5 + 아래 순수 함수 `orbivisor-types/src/flow_suggest.rs`), 결과를 status에 쓴다.

### 8.2 묶음(계층) 정하기
입력: 범위의 VM마다 기간 동안 `(dir, proto, port, peer_ref)` 모음과 본 날 수.
1. `label:<키>`: 그 레이블 값마다 한 묶음(레이블 없는 VM은 `unlabeled`).
2. `folder`: VM 폴더마다.
3. `behavior`: VM마다 **서명** = 2일 이상 본 들어오기 `(proto, port)` 집합. 서명이 빈 VM(서버 아님)은 나가기 `(proto, port, 상대 묶음)` 집합으로. 자카드 닮음 ≥ 0.75면 한 묶음(단일 연결,
   이름 순으로 결정적). 묶음 이름 = 구성원 이름의 가장 긴 공통 머리(끝 숫자·`-` 뗌, 예 `web-01`·`web-02` → `web`), 없으면 `group-<n>`.
4. `auto`: (a) 범위 VM의 80 % 이상이 가진 레이블 키 중 값이 2개 이상·VM 수의 절반 이하인 것(선호 차례 `tier`·`role`·`app`·`k8s.orbivisor.io/role`, 그다음 이름 순) → 그 키,
   (b) 없으면 VM이 폴더 둘 이상에 있으면 `folder`, (c) 아니면 `behavior`.
5. `none`: VM마다 한 묶음(작은 범위·손으로 묶을 때).
- 상한: 묶음 64, 묶음 이름은 그룹 이름 규칙(`sg-<묶음>`, 겹치면 꼬리 숫자). 웹·`PATCH`로 VM을 다른 묶음으로 옮기거나 묶음 이름을 바꾸면 규칙을 다시 셈(같은 입력 → 같은 답).

### 8.3 규칙 만들기
묶음 G마다 **들어오기** 규칙(기본) — `allow` 또는 `observe` 판정의 흐름만(막힌 흐름은 `include_denied`일 때 확신도 낮음으로):
1. 서비스로 접기: G 구성원이 받은 `(proto, port)`마다 보낸 쪽 모음.
2. 보낸 쪽 → 원격: 범위 안 VM이면 그 묶음(원격 그룹 `sg-<묶음>` — 그 묶음 구성원이 모두 SDN NIC일 때. 단순 NIC 구성원이 있으면 그 VM들의 관측된 주소로 CIDR),
   범위 밖 VM으로 이미 그룹을 건 것이면 그 그룹(모든 보낸 VM이 같은 그룹일 때), LB 검사 주소·LB VIP(멤버면 저절로 — 계획 67 §7.3 경고와 같은 셈), 라우터(유동 IP로 들어온 것 =
   바깥으로 봄), 바깥: 서로 다른 주소 ≥ 16개이거나 /16 넷 이상에 퍼지면 `0.0.0.0/0`(·`::/0`, 표시 "어디서나"), 아니면 같은 /24에 둘 이상이면 /24, 나머지 /32. 사설 대역 바깥은 그대로.
3. 포트 접기: 같은 원격 모음의 이어진 포트는 범위로. 1024 이상 서로 다른 포트가 32개 넘게 같은 원격에서 오면 `최소-최대` 범위 하나 + 표시 "동적 포트(FTP·RPC?)" + 확신도 낮음.
4. 같은 묶음 안 흐름은 `remote_group = 자기`.
5. ICMP: 본 것만(echo-request 형 8 → `icmp` 전체로 접음 — 지금 규칙에 형 칸이 없음).
- **나가기**(`egress: true`일 때만 — 지금 기본 "나가기 보내기"를 지키는 것이 기본, §18 물음 4): 같은 방법으로 나가기 accept 규칙 + 끝에 `out drop`. DNS·NTP·DHCP는 본 것만이고
  보지 못했으면 경고 "DNS 나가기를 못 봄 — 막히면 이름 풀이가 안 됨".
- 순서: 같은 그룹 안 차례는 (확신도 높음 먼저, 그다음 포트 순) — 모두 accept라 차례가 뜻을 바꾸지 않는다(제안은 drop을 만들지 않는다; 기본 막기가 막음). 그룹당 200 넘으면 원격을 더
  넓은 CIDR로 접고 경고.

### 8.4 기존 그룹이 있는 VM
- 그룹을 이미 건 NIC는 새 그룹을 만들지 않고 **고치기 제안** 두 갈래를 낸다(NSX가 기존 DFW 섹션의 원본·대상을 고치는 자리):
  - **좁히기**: 맞은 흐름의 보낸 쪽이 규칙 원격보다 좁으면(예 `in accept tcp 22 0.0.0.0/0`인데 기간 내내 10.0.5.0/24에서만) 좁힌 규칙.
  - **안 쓰는 규칙**: §7.3 — 기간 내내 관측되었는데 맞은 수 0인 accept 규칙(빼기 제안, 확신도는 기간 길이로).
- 기존 그룹은 여러 VM이 함께 쓰므로 고치기는 그 그룹을 건 **모든 NIC가 관측되었을 때만** 낸다(아니면 "관측 안 된 NIC 3개 — 좁히기 못 함").

### 8.5 확신도·근거·크기
- 규칙마다 점수 = 0.5 × min(1, 본 날 수 / 7) + 0.3 × (그 흐름이 있는 구성원 / 구성원) + 0.2 × min(1, log10(연결 수) / 3). **높음 ≥ 0.7, 보통 ≥ 0.4, 낮음** 그 밖.
  기간이 7일보다 짧으면 제안 전체에 "한 주 주기(주말 일·백업)를 못 봄" 경고와 높음을 보통으로 내림. `sampled`·`folded` 칸에서 나온 규칙은 표시.
- 근거: 규칙마다 위쪽 흐름 20개(상대·포트·수·처음·마지막) — 제안 하나의 근거 합 상한 64 KiB. 제안 status 상한 **256 KiB**(묶음 64 × 규칙 수십), 넘으면 근거를 줄임.
- **Raft 리소스**(`FlowSuggestion`): 사람 A가 만들고 관리자 B가 승인하는 흐름이라 클러스터 어디서나 보여야 한다(계획 84 제안이 노드 로컬 대화 파일인 것과 다름 — 그것은 한 사람 일).
  상한 활성 16개, `applied`·`dismissed`는 30일 뒤 리더가 지움. 크기: 16 × 256 KiB = 4 MiB가 Raft 스냅샷 위쪽 — 계획 87 §1.3의 교훈대로 근거를 잘라 이 상한을 지킴.

### 8.6 상태
`computing → ready → applied(audit) → enforced`, 그 밖 `failed`·`dismissed`·`stale`(만들 때 적은 VM·NIC·그룹 리비전이 바뀌면 — 적용은 409 `suggestion_stale`, "다시 셈" 단추 =
같은 요청으로 새 계산, 고친 것(묶음 옮기기·뺀 규칙)은 이름·열쇠가 같으면 이어받음).

## 9. 돌려 보기·적용·지켜보기 (결정 5)

### 9.1 돌려 보기(시뮬레이션)
- 순수 함수 `simulate(policy_by_nic, members, records) → [{record, now, then}]`: 기록 하나는 **그 NIC 쪽** 판정만 새로 셈한다(`in`이면 `admits_in`, `out`이면 `admits_out`) — 흐름이 A→B면
  A의 `out` 기록과 B의 `in` 기록이 따로 있으므로 양쪽이 각자 셈해져 "보낸 쪽 out, 받는 쪽 in 둘 다 통과" 뜻과 같다.
- `POST /flow-suggestions/{key}/simulate {window?}`(기본 제안 기간, 다른 기간도 — "지난주로 만든 제안을 이번 주 흐름에") → 묶음마다 `{would_block: [흐름…], newly_allowed: n}`.
- 손으로 고칠 때도: `POST /security-groups/simulate {groups: [{name, spec}], nics: [{vm, nic, security_groups}], window}` → 같은 답. 웹 그룹 화면의 "저장 전 돌려 보기"가 부른다
  ("이 바뀜으로 지난 7일 흐름 중 12개가 막힘" — 관측 NIC 것만이라는 표시와 함께).
- 상한: 기록 100만 줄을 5초 안(API 노드, 메모리 256 MiB). 관측되지 않은 NIC는 "모름"으로 셈.

### 9.2 적용
- `POST /flow-suggestions/{key}/apply {mode: audit(기본)|enforce, monitor_days: 14, groups?: [묶음 이름](일부만)}` → Task `flow-suggestion-apply`(202):
  1. 리비전 확인(만들 때 적은 VM·그룹 리비전 — 다르면 실패 `suggestion_stale`, 아무것도 안 바꿈),
  2. 새 그룹 `sg-<묶음>` 만들기(`mode`, 원격 그룹은 서로 가리키므로 먼저 규칙 없이 모두 만들고 다음에 규칙 넣기),
  3. 고치기 제안 중 고른 것을 기존 그룹에 `PATCH`(If-Match),
  4. NIC마다 VM `security_groups`를 새 그룹 하나로(그룹 없던 NIC만 — 있던 NIC는 3번으로만) `If-Match`로 바꿈(도는 VM도 몇 초 안 — 지금 규칙),
  5. 적용한 VM에 관측 `FlowWatch{scope: {vms}, until: +monitor_days, log: {allowed: false, denied: true}, note: "suggestion <이름>"}`.
  중간 실패: 이미 만든 그룹·바꾼 NIC를 되돌리는 보상 단계(만든 그룹 지우기·NIC 원래 목록) — 되돌리지 못한 것은 Task 오류에 목록. **열린 순간이 없다**: NIC는 그룹 쓰기 뒤에 바뀌고
  두 평면은 이미 "그룹 먼저, 포트 나중"(계획 66 §11.3)이다.
- 권한: 적용하는 사람에게 `network.config`(그룹 쓰기 — 루트) + NIC를 바꾸는 VM마다 `vm.config`. 감사 줄·설정 이력은 각 쓰기에 출처 `task`(Task id → 제안 이름)로 남는다.
  `ChangeSource`에 새 값을 두지 않는다(저장 자료형을 넓히지 않으려고 — Task가 무엇인지 이미 말함).
- 선언형 내보내기: `GET /flow-suggestions/{key}/manifest` → SecurityGroup 문서들 + "NIC에 걸 그룹" 표(VM 문서 전체를 만들지 않음 — 선언형 VM은 스펙 통째라) — GitOps·Terraform 쓰는 곳이 손으로 옮김.

### 9.3 기록만 → 집행
- `POST /flow-suggestions/{key}/enforce` → 그 제안이 만든 그룹을 `enforce`로(`PATCH`). 웹은 기록만 기간의 **막힐 뻔한 흐름**(`would_deny`) 수·목록을 보여 주고, 0이 아니면
  "규칙에 더하기"(그 흐름을 accept 규칙으로 — 돌려 보기 다시) 또는 "그래도 집행"(확인 글 입력)을 고르게 한다. **저절로 올리지 않는다**(§18 물음 5).

### 9.4 지켜보기
- 적용 뒤 관측(§9.2-5)이 막힌 것을 기록 → 그룹 화면 맞은 수·막은 수, VM 흐름 보기의 "막힘" 거르기.
- 경보 조건 `flow_denied{verdict: deny|would_deny, min: n, within_secs}`(VM 대상 — VM을 돌리는 노드가 1분마다 평가, 기본 규칙은 만들지 않음, 규칙 빌더에서 고름).
- AI 도우미 읽기 도구 `flows`(묶음 `Topology` — 새 묶음 값을 두지 않음): 범위·기간·묶기로 흐름 표, 그룹 맞은 수. 바꾸기는 지금처럼 `propose_change`(선언형 SecurityGroup 문서)로만 —
  제안 적용을 도우미가 하지 않는다.

## 10. API·CLI 요약

| 끝점 | 무엇 | 권한 |
|---|---|---|
| `GET/POST/DELETE /flow-watches[/{key}]`, `PATCH`(until 늘리기·note) | 관측 | 범위의 VM마다 `network.flows` |
| `GET /flows?vm=\|folder=\|network=\|security_group=&from&to&dir&verdict&proto&port&group_by=peer\|port\|vm_pair\|group&limit` | 흐름 표 | VM마다 `network.flows`(볼 수 없는 VM 줄은 빠짐) |
| `GET /flows/live?vm=` | 최근 60분 분 칸 | 같음 |
| `GET /security-groups/{key}/hits` | 규칙 맞은 수 | `cluster.read` + 그룹 읽기 |
| `POST /security-groups/simulate` | 손 고침 돌려 보기 | `network.flows`(덮는 VM) |
| `POST/GET/PATCH/DELETE /flow-suggestions[/{key}]` | 제안 만들기·보기·고치기·버리기 | 범위 VM마다 `network.flows` |
| `POST /flow-suggestions/{key}/{simulate\|apply\|enforce}`, `GET …/manifest` | 돌려 보기·적용·집행 | 돌려 보기 `network.flows`, 적용·집행 `network.config` + VM `vm.config` |

CLI: `orbivisorctl flow watch create --folder /prod --days 7 | list | extend | delete`, `flow list --vm web-01 --since 24h [--group-by peer]`, `flow top --folder /prod`,
`flow suggest --folder /prod --since 7d [--group-by label:tier] [--egress]`, `flow suggestion get|simulate|apply [--enforce]|enforce|manifest|dismiss`,
`security-group hits web`, `security-group simulate web -f new-rules.json`. 출력은 표·`-o json`.

## 11. 웹 (결정 6)
- 메뉴 항목을 늘리지 않는다(주인: 메뉴 적게). "방화벽" 한 항목 → 화면 머리에 탭 셋 **보안 그룹 · 흐름 · 제안**(`/security-groups`, `/flows`, `/flow-suggestions`) — 흐름·제안 탭은
  기능 `flow-observe`가 있을 때만. 새 화면은 늦게 받는 조각 `web/src/flows/pages`, 문구는 늦게 받는 묶음(`flows/i18n`).
- **흐름**(T1 목록 + 모니터): 범위 고르기(폴더·네트워크·VM·그룹) + 기간, 관측 띠("관측 중 3 — /prod 7일 남음", 관측 만들기 대화상자), 표(상대·방향·포트·판정·수·마지막),
  묶기 바꾸기, "그래프" 보기 — **2D SVG 묶음 그림**(묶음 = 상자, 선 = 포트 이름표, 바깥은 구름 하나; 새 그림 라이브러리 없이 계획 70의 2D 방법, VM 200개·선 1,000개 상한, 넘으면 묶음만).
- **제안**(T3 만들기 단계 + T2 상세): 범위·기간·묶기 → 셈(Task 진행) → 상세: 묶음 표(VM 끌어 옮기기 대신 "옮기기" 메뉴 — 휴대폰에서도), 규칙 표(확신도 칩·근거 서랍·빼기),
  고치기 제안(좁히기·안 쓰는 규칙), 돌려 보기 결과(막힐 흐름), 적용 단추(기록만/집행, 지켜보기 일수) → 적용 뒤 "막힐 뻔한 것 n" 띠와 "집행으로 올리기".
- **보안 그룹 화면**: 규칙 표에 맞은 수·마지막 맞음 열(관측된 NIC가 있을 때만), "기록만" 칩, 원격 칸에 그룹 고르기, 저장 앞 "돌려 보기" 결과 띠.
- **VM 모니터**: 보기 셋째 "흐름"(`VmMetrics.tsx`의 `VIEWS`에 하나 — 늦게 받는 조각), 그 VM의 흐름 표·막힘 거르기, "이 VM 관측" 단추.
- 낱말(ko/en): 흐름 Flow · 관측 Watch · 제안 Suggestion · 묶음 Group(tier) · 상대 Peer · 판정 Verdict · 허용 Allowed · 막힘 Denied · 막힐 뻔함 Would deny · 기록만 Audit ·
  집행 Enforce · 돌려 보기 Simulate · 확신도 Confidence · 근거 Evidence · 맞은 수 Hits.

## 12. 권한 (결정 7)
- 새 권한 **`network.flows`**(32번째): "흐름 보기·관측 켜기·제안 만들기·돌려 보기" — VM 객체에 걸림(폴더 상속). **operator 역할에 넣고 viewer에는 넣지 않는다**(누가 누구와 말하는지는
  지표보다 민감, §18 물음 6). 그룹 쓰기는 그대로 `network.config`(루트, admin).
- 상대가 볼 수 없는 VM이면 흐름 줄에 상대 **이름·id를 지우고 IP만**(`peer_ref.kind = vm_hidden`). 제안·근거도 같은 규칙(만든 사람 권한으로 셈, 보는 사람 권한으로 가림).
- 범위 토큰(계획 62·88)은 `network.flows`를 범위 권한으로 받을 수 있다. 레이블 울타리(계획 88)는 쓰기만 좁히므로 관측 만들기도 울타리 안 VM만(만들기 = 쓰기).

## 13. 사생활·보안
- **페이로드 없음**: NFLOG는 `snaplen 128`(IP·L4 머리)로 받고 파서가 포트까지만 꺼내고 버퍼를 버린다. OVN 로그 줄에는 머리 칸만 있다. 저장하는 것은 §6.1 칸뿐.
- 보존 기본 30일·상한 90일, VM을 지우면 그 VM 열쇠를 다음 보존 정리에서 지움(장부가 아님 — 계획 87과 다름).
- 감사: 관측 만들기·늘리기·지우기, 제안 만들기·적용·집행·버리기는 감사 줄. 흐름 읽기는 감사하지 않는다(지표 읽기와 같음).
- 로그 위조: 단순 NIC 게스트는 보낸 IP를 위조할 수 있다(지금 한계) → 흐름의 `peer`도 위조될 수 있음. 제안이 단순 NIC 상대를 원격 그룹으로 쓰지 않는 까닭이기도 하다(§7.1).
  OVN 로그는 포트 보안 뒤라 믿을 만하다.
- 수집기 입력(NFLOG·로그 줄)은 믿지 않는 자료로 다룬다: 길이 검사, 모르는 꼬리표 버림, 파서는 fuzz 시험(`cargo fuzz` 없이 `proptest` 무작위 줄).
- 서비스 거부: 게스트가 새 연결을 퍼부어도 상한(§4.3)이 로그를, 열쇠 상한(§6.2)이 메모리·파일을 묶는다. 경보는 `flows.overloaded` 노드 표시.

## 14. 판·호환·업그레이드

### 14.1 기능·섞인 판
- 새 기능 상수 넷(`FEATURES` 끝): `sg-remote-group`(Rule.remote_group), `sg-audit`(SecurityGroupSpec.mode), `flow-observe`(Kind `FlowWatch`·흐름 수집·`/flows`·권한 `network.flows`·
  경보 조건 `flow_denied`·피어 RPC `ReadFlows`), `flow-suggestions`(Kind `FlowSuggestion`·Task 둘·제안 끝점). 모든 노드가 알릴 때만 받음(`require_feature`, 아니면 409 `cluster_upgrading`).
- `Rule`은 `deny_unknown_fields`라 옛 노드가 `remote_group`을 풀지 못한다 — 기능 게이트가 섞인 판에서 쓰기를 막는다(계획 88-4와 같은 판단). 새 Kind 둘·Task·권한 이름도 같다.
- `data-format.txt`(계획 79 규칙): 저장 자료형이 바뀌는 단계마다 **같은 번호 1**로 새 지문 한 줄 + 판단 주석("앞 판이 풀지 못하지만 기능 상수 … 뒤에서만 쓰므로 섞인 판에서 생기지 않음,
  쓴 뒤 옛 판으로 되돌리기는 지원하지 않음"). 응답 자료형만 바뀐 단계도 같은 번호. `flows.redb`는 `cluster.redb` 밖 새 파일, 자체 판 1(모르는 판이면 옆으로 치우고 새로 — 관측 자료라 잃어도 됨).
  번호를 올릴 일은 없다고 본다 — 올려야 하면 그 단계 리뷰에서 판단을 적는다.
- 옛 노드에 도는 관측 NIC의 VM이 있으면: 기능 게이트 때문에 관측을 만들 수 없으므로 생기지 않음.

### 14.2 OVN 판
- ACL `log`·`meter`·`name`·`severity`와 `Meter`(fair)는 OVN 20.x부터 있다. `Address_Set`은 오래전부터. 24.03(실험실)·Ubuntu 24.04(CI `ovn`)의 로그 줄 꼴을 파서 고정물로 둔다.
  다른 판에서 줄 꼴이 바뀌면 파서가 못 읽은 줄 수를 노드 status `flows.parse_errors`로 알림(조용히 비지 않게).
- ovn-controller가 `acl_log`를 파일에 쓰지 않는 배포판 설정(syslog만)이면 `vlog/set`이 고쳐 둔다. 로그 파일 자리가 다르면 `[flows] ovn_log`.

### 14.3 업그레이드 중
- 롤링 업그레이드 동안 새 끝점은 409, 이미 만든 관측은 옛 노드에서 기록하지 않을 뿐(그 노드 VM은 `incomplete`). 끝나면 저절로.

## 15. 시험

| 층 | 무엇 | 어디서 |
|---|---|---|
| Rust 단위 | 꼬리표 만들기·읽기, NFLOG 메시지 파서(고정물 — IPv4·IPv6·TCP·UDP·ICMP, 브리지 physin/out), OVN `acl_log` 줄 파서(24.03·24.09 꼴, 깨진 줄·남의 이름), 열쇠 접기·상한, 상대 풀기 표, 원격 그룹 구성원·`admits_in/out` 표, 기록만 펼치기, nft 규칙 글 고정물(관측 아닌 NIC는 지금 바이트 그대로), OVN ACL·Address_Set·Meter 행 고정물, 묶음 정하기·규칙 만들기·포트 접기·확신도(고정 입력 → 고정 제안, 결정적), 돌려 보기, `flows.redb` 쓰기·보존·상한 되풀이 | 이 Mac·svc01 |
| Rust API(FakeStorage) | `/flow-watches` 범위·상한·권한(`network.flows` 없는 토큰 403, 볼 수 없는 상대 가림), `/flows` 노드 둘 합치기(가짜 수집기 입력), `remote_group` 검사·지우기 409, `mode: audit`, 제안 만들기(가짜 흐름) → 고치기 → 돌려 보기 → 적용(리비전 바뀜 409 `suggestion_stale`, 중간 실패 되돌림) → 집행, 섞인 판 409, OpenAPI 경로표, 경보 조건 평가 | 이 Mac·svc01·CI |
| nft 이름공간(`net-it`) | 브리지 + 이름공간 VM 셋: 관측 NIC의 NFLOG 기록이 수집기에 들어옴(허용·막힘·관측만), `limit` 넘침 → `sampled`, 기록만 그룹이 막지 않고 `would_deny`, 원격 그룹 집합, 관측 아닌 NIC는 conntrack·로그 없음 | GitHub 탐침 `linux-kvm` |
| 실제 OVN(`sdn-it`·`sdn-multinode-it`) | 관측 Port_Group 로그 → `ovn-controller.log` → 수집기, 미터 상한, Address_Set 원격 그룹, 기록만, 두 chassis Geneve 너머 흐름이 각 쪽 노드에 기록 | GitHub 탐침 `ovn`·`sdn-multinode` |
| 웹 vitest | 탭 문(기능 없음 숨김), 흐름 표·묶기, 그래프 상한, 제안 단계·확신도 칩·근거 서랍·돌려 보기 띠·적용·집행 확인, 그룹 화면 맞은 수 열·기록만 칩·원격 그룹 고르기, VM 모니터 흐름 보기, 빈 상태·옛 서버. 스크린샷 1440·390 × ko/en 넘침 0·axe 0 | 이 Mac |
| 실험실 | §15.1 | svc01·svc02 |

### 15.1 실험실 확인 (89-9)
- 망: 실험실 `lan`(vmbr0)은 노드마다 따로인 브리지라 노드 사이가 닿지 않는다(계획 87 실험실 기록) → **VXLAN 단순 네트워크**(nftables 길) 하나와 **SDN 네트워크**(OVN, Geneve) 하나를
  두 노드에 걸쳐 만든다.
- VM 다섯(Debian 12 arm64 클라우드 이미지, TCG — 각 512 MiB): SDN에 `web-1`(svc01)·`web-2`(svc02) nginx :80, `app-1` :8080, `db-1` :5432(`nc -lk`), VXLAN에 `cli-1`(손님, 1분마다
  web에 curl, web은 app에, app은 db에). 레이블 `tier=web|app|db|client`.
- 순서: 관측 `--folder /flow-lab --days 1` → 40분 흐름 → `flow list`·`flow top`이 두 노드 기록을 합침(사이에 `web-2`를 svc01로 라이브 마이그레이션해 기록이 노드를 넘어 이어짐) →
  제안 `--group-by auto`(= `tier`) → 묶음 넷·규칙(web ← 0.0.0.0/0? 아니면 cli 주소 /32, app ← @sg-web :8080, db ← @sg-app :5432)·"한 주 못 봄" 경고 → 레이블을 빼고 `behavior`로 다시 셈해
  같은 묶음인지 → 돌려 보기 0 → `cli-1`에서 db :5432로 새 연결을 넣고 돌려 보기 = 막힐 1 → 기록만 적용 → `would_deny` 기록 1 이상, 연결은 됨 → 집행 → 그 연결 막힘(`deny` 기록),
  정상 흐름은 그대로 → 그룹 `hits`가 0 아님 → 경보 `flow_denied` 한 번 → 치우기(VM·네트워크 둘·그룹·관측·제안·폴더).
- 잴 것: 수집기 CPU·메모리(`ps`), 초당 새 연결 넘침(`cli-1`에서 짧은 연결 1,000/초 `curl` 반복 — 상한 200/초에서 `sampled`), `ovn-controller.log` 증가, nginx 처리량 관측 켬/끔(TCG라 참고 값).
- **한계**: aarch64 TCG라 처리량 숫자는 참고만. x86 숫자는 탐침 `ovn`·`sdn-multinode` 로그의 "PROBE" 줄.

## 16. 위험
| 위험 | 대응 |
|---|---|
| OVN `allow-related` + `log`가 정말 연결마다 한 줄인지(관련 패킷·`ct.rel`·ACL 층 차이) | **확인됨(89-4, 실험실 OVN 26.03.4): 아니다 — 맺은 연결의 원래 방향 패킷마다 한 줄.** 기록 허용 ACL을 `ct.new` 짝으로 나눠 연결마다 한 줄(§4.3), 답 전 되풀이는 수집기가 같은 5튜플을 1초 안에 하나로 셈 |
| `ovn-controller.log` 꼬리 읽기의 취약함(logrotate·판마다 줄 꼴·권한 — RHEL은 `openvswitch` 사용자 파일) | inode 따라가기, 판 고정물, `parse_errors` 노출, 읽기 권한은 orbivisord(root). 장기: OVN 24.09+ 샘플링 길(§4.2 b)로 SDN만 갈아 끼움 |
| 관측이 conntrack을 새로 켬(그룹 없는 단순 NIC·OVN 스위치의 상태 있는 ACL) — 처리량·conntrack 표 | 관측은 범위·기간을 정해 켬, 기본 꺼짐, 상한, 안내서에 비용. x86 탐침에서 iperf3 관측 켬/끔 차이를 PROBE로 남김(목표 5 % 안) |
| 새 연결 폭주(스캔·DDoS)로 로그가 넘침 | 규칙 줄·ACL마다 상한 + `sampled`, 열쇠 접기, `flows.overloaded` |
| 단순 NIC의 IP 위조로 흐름·원격 그룹이 속음 | 단순 NIC는 원격 그룹 구성원에 넣지 않음, 제안은 CIDR, 안내서 "단순 NIC의 제안은 L3 위조를 못 막음 — SDN 권함" |
| 관측 기간에 없던 드문 흐름(월말 일·백업·장애 넘김)이 적용 뒤 막힘 | 기본 기록만 → 집행은 사람이, 7일 미만 경고, 적용 뒤 14일 막은 수 지켜보기·경보, 돌려 보기를 다른 기간에 |
| 노드를 잃으면 그 노드 흐름도 잃음 | 받아들임(관측 자료) — 제안은 Raft. 답에 `incomplete_nodes` |
| 제안 리소스가 Raft를 키움 | 256 KiB·16개 상한·30일 정리, 근거 자르기 |
| 원격 그룹 주소 집합이 바뀔 때마다 두 평면 다시 쓰기(VM 많이 켜고 끔) | 주소 집합만 바꿈(규칙·ACL 그대로), 0.5초 모아 한 번 — 지금 맞춤 고리 |
| 기록만 그룹이 이미 집행 중인 NIC를 느슨하게 함 | NIC의 그룹이 **모두** 기록만일 때만 기본 막기를 늦춤(§7.2), 적용은 그룹 없던 NIC에만 새 그룹 |

## 17. 범위 밖·후속
- 흐름 바이트·지속 시간(conntrack DESTROY 회계), 흐름 내보내기(IPFIX·syslog·SIEM), L7(HTTP·DNS 이름) 규칙.
- OVN 24.09+ ACL 샘플링으로 SDN 수집 바꾸기, 2.5D 토폴로지·인프라 지도 위 흐름 선.
- 계속 도는 제안(자동 다시 셈·바뀐 흐름 알림), 그룹 폴더·위임, 기본 정책 바꾸기(나가기 기본 막기 그룹 칸).
- 단순 NIC 주소 배우기(게스트 에이전트·ARP로 원격 그룹 구성원에 넣기), ICMP 형 칸.

## 18. 주인에게 물을 것 (권고 기본값과 함께)
1. **수집 길** — 집행 평면의 새 연결 첫 패킷 로그(nftables NFLOG + OVN ACL 로그). 대안: conntrack 사건(막힌 것 못 봄), OVN 24.09 샘플링(판 요구). 권고: **로그 길**(§4).
2. **관측 기간 기본·상한** — 기본 7일, 상한 30일, 보존 30일(1~90). 권고: **그대로**.
3. **늘 켬** — 관측은 범위를 정해 켬(기본 꺼짐). 대안: 그룹을 건 NIC의 막힘만은 늘 기록(낮은 상한). 권고: **기본 꺼짐**(적용한 제안 VM은 14일 저절로).
4. **나가기 규칙** — 제안은 들어오기만(지금 기본 "나가기 보내기" 유지), 나가기 막기는 고르면. 권고: **들어오기만 기본**.
5. **집행으로 올리기** — 사람이 단추로(막힐 뻔한 것 0을 보고). 대안: 기록만 N일 동안 0이면 저절로. 권고: **사람이**.
6. **권한 `network.flows`** — 새 권한, operator에 넣고 viewer에는 안 넣음. 권고: **그대로**.
7. **원격 그룹** — `Rule.remote_group`을 더함(SDN NIC 주소만). 대안: 제안을 CIDR로만(서버 바뀜 없음, 제안이 IP 목록이 됨). 권고: **더함**.
8. **웹 자리** — 메뉴를 늘리지 않고 "방화벽" 안 탭 셋 + VM 모니터 "흐름" 보기. 권고: **그대로**.
9. **탐침** — `ovn`·`sdn-multinode`·`linux-kvm` 탐침에 흐름 시험을 더해 돌림(시간 몇 분 늘어남). 권고: **씀**.

**결정(추천안 채택, 2026-12-06)** — 주인의 답이 없어 위 권고를 그대로 따른다(계획 89 단계의 기준). 답이 오면 해당 단계 앞에서 바꾼다.
