# 계획 128 — 켜진 VM의 NIC 주소 바꾸기 (구현 계획)

지금은 켜진 VM의 NIC 고정 주소(`ips`, IPAM)를 바꾸면 409 `vm_running`이다 — 포트 보안이 곧바로 새 주소만 받아 게스트가 아직 쓰는
옛 주소가 끊기기 때문이다. OpenStack Neutron처럼 켜진 채 바꾸게 하되, **옮겨 가는 동안(전환)** 옛 주소와 새 주소를 함께 받는다.
브랜치 `feat/plan128-live-nic-ip`(작업 트리 `~/ai-pjt/opLite-wt/ws128`), 한 번에 병합한다.

## 1. 전환 상태

- **NIC 스펙 칸 `ip_transition`**(`NicIpTransition {old_ips, boot, started_at, expires_at}`, 시각은 유닉스 ms). API만 쓴다 —
  클라이언트가 보낸 값은 버리고 서버가 정한다(`PUT`이 지금 값을 그대로 보내도, 옛 클라이언트가 빼고 보내도 같다).
  - `old_ips`: 함께 받는 옛 주소. `boot`: 전환을 시작할 때 VM의 `status.started_at`(도는 QEMU의 켠 시각).
  - **살아 있는 전환** = `boot`가 있고 VM의 지금 `status.started_at`과 같다. 복제·복원·스냅샷 되돌리기·가져오기가 스펙을 옮겨도 새
    VM(또는 다시 켠 VM)의 `started_at`과 다르므로 아무 일도 하지 않는다(Raft 겹침 키·포트 보안·IPAM 모두). 관리자가 치운다(§3).
  - 스펙에 두는 까닭: 상태는 노드가 통째로 덮어쓰므로(리비전 없이) 칸이 사라질 수 있다. 스펙은 API만 리비전으로 쓴다.
- **Raft 겹침 키**: 살아 있는 전환의 옛 주소도 `ip` 키(`{네트워크}/{주소}`)다 — `exclusive_values`가 스펙과 상태를 함께 보므로
  결정적으로 셈한다(시각은 보지 않는다). 그래서 전환 동안 다른 NIC·라우터·유동 IP·부하 분산기가 옛 주소를 잡으면 Raft가 거절하고 API는
  409 `ip_in_use`.
- **IPAM**(`ipam.rs`): 쓰인 주소(`used_ips`)와 주인 찾기(`holder`)에 살아 있는 전환의 옛 주소를 더한다.

## 2. 바꾸기(`PUT /vms/{key}`)

`write_spec`의 `check_running_ips`를 `ip_transition::apply`로 바꾼다. 켜진 VM의 있던 NIC(같은 MAC·네트워크)의 주소가 바뀌면:

- 모든 노드가 기능 **`live-nic-ip`**를 알리지 않으면 지금처럼 409 `vm_running`(옛 노드는 `NicSpec`의 모르는 칸을 거절한다 —
  `deny_unknown_fields`).
- VM이 `running`이 아니거나(켜는 중·끄는 중·마이그레이션 중) `started_at`이 없으면(이 칸 전에 켠 VM) 409 `vm_running`(한 번 다시 켜라).
- 아니면 `old_ips` = (지금 살아 있는 전환의 옛 주소 ∪ 지금 주소) − 새 주소, `boot` = `started_at`, `expires_at` = 지금 + **30분**
  (`TRANSITION_TIMEOUT`, 상수). 옛 주소가 체계마다 둘을 넘으면(전환 중 두 번째로 또 바꿈) 409 `ip_transition_busy`.
- 같은 PUT에서 주소를 바꾸지 않은 NIC는 살아 있는 전환을 그대로 둔다. 꺼진 VM·템플릿·새 NIC·네트워크를 바꾼 NIC는 전환이 없다.
- 감사: `vm set web nic0 ips 10.0.0.5 -> 10.0.0.9 (old allowed until …)`.

## 3. 끝내기 — 리더의 `IpTransitionKeeper`(15초마다)

모든 노드가 `live-nic-ip`를 알릴 때, 전환이 있는 VM마다 다음 가운데 하나면 그 NIC의 `ip_transition`을 지운다(리비전으로 쓰기,
어긋나면 다음 고리). 지우면 Raft 키가 풀리고(옛 주소 반납) 포트 보안이 옛 주소를 막는다.

| 까닭 | 조건 |
|---|---|
| `guest` | 게스트 에이전트(캐시, 60초마다 모음)가 그 MAC의 NIC에 새 주소를 모두 알림 |
| `restarted` | 살아 있지 않음 — 꺼짐·실패·다시 켬(재부팅·HA 재시작은 QEMU를 새로 띄워 `started_at`이 바뀜), 복제·복원으로 옮겨 온 칸 |
| `timeout` | `expires_at`이 지남 |

감사 `vm.ip-transition.end`(시스템). 노드 포트 보안·OVN도 `expires_at`이 지난 전환은 보지 않는다(키퍼가 멈춰도 30분을 넘지 않게).

## 4. 집행

- **OVN**(`ovn_sync/nb.rs`): `addresses`는 MAC + 새 주소(DHCP는 새 주소를 주고 ARP 응답도 새 주소만), `port_security`는 MAC + 새 + 옛
  주소. 동기화 지문(`VmInputs`)에 살아 있는 옛 주소를 넣는다.
- **커널 nftables**(`orbivisord/src/firewall.rs`): 포트 보안의 주소에 옛 주소를 더한다. 내장 DHCP는 새 주소만 준다 — 게스트가 옛
  주소로 갱신을 청하면 NAK(OVN도 같다) → 게스트가 처음부터 받는다.
- 원격 그룹 구성원(`group_members`)은 그대로(새 주소) — 전환은 30분까지이고 그룹 규칙은 받는 쪽에서 본다.

## 5. 다른 동작과 함께

| 동작 | 뜻 |
|---|---|
| 전환 중 또 바꿈 | 옛 주소 = 앞 옛 주소 ∪ 지금 주소 − 새 주소, 시한을 새로 30분. 체계마다 둘 넘으면 409 `ip_transition_busy` |
| 되돌리기(새 주소를 옛 주소로) | 그 주소는 옛 목록에서 빠진다(자기 NIC의 것이라 409가 아님) |
| 라이브 마이그레이션 | `started_at`이 이어지므로 전환도 이어진다(포트 보안은 모든 노드·OVN이 같은 스펙을 본다) |
| HA 재시작·재부팅·끄기·켜기 | 새 QEMU → 살아 있지 않음 → 끝(`restarted`). 게스트는 새로 켜며 DHCP·cloud-init(instance-id가 바뀜)으로 새 주소 |
| 스냅샷 되돌리기 | VM을 다시 켜므로 끝. 스냅샷 스펙에 남은 전환 칸은 살아 있지 않아 키퍼가 치운다 |
| 복제·백업 복원·템플릿 | 새 VM은 전환이 없다(살아 있지 않은 칸은 치움, `assign_new`·템플릿은 지움) |
| NIC 빼기·VM 지우기 | 칸이 함께 사라져 옛 주소도 풀린다 |
| 네트워크 옮기기·NIC 네트워크 바꾸기 | 전환을 지운다(옛 주소는 옛 네트워크의 것) |
| 버전이 섞인 클러스터 | 지금처럼 409 `vm_running`, 키퍼는 쉰다, 에이전트로 적용 409 `cluster_upgrading` |

## 6. 에이전트로 적용 — `POST /vms/{key}/nics/{index}/guest-apply`

권한은 `PUT /vms/{key}`와 같은 `vm.config`. 서버가 고른 정해진 일만 하고 사용자 글은 받지 않는다. 주소·접두사·게이트웨이·DNS는
IPAM·서브넷에서 서버가 정한다. 감사 `vm nic apply VM nicN via … 방법`.

1. **Orbivisor 에이전트**가 `orbivisor-net-apply`를 알리면(`guest-info`의 `enabled`) 그것을 부른다 — 인자 `{mac, dhcp, addresses,
   gateway, dns}`. 에이전트가 MAC으로 NIC를 찾아:
   - Linux DHCP: NetworkManager가 그 장치를 다루면 `nmcli device up IF`, systemd-networkd면 `networkctl renew IF`, `dhclient`가 있으면
     `dhclient -r IF` → `dhclient IF`. 정적: NetworkManager면 `nmcli device modify IF ipv4.method manual ipv4.addresses A/P …`(이번
     켜짐에만), 아니면 `ip -4 addr flush dev IF scope global`·`ip addr add`·`ip -4 route replace default via`(이번 켜짐에만 — 다시 켜면
     게스트 설정·cloud-init).
   - Windows: DHCP `ipconfig /renew <이름>`, 정적 `netsh interface ipv4 set address name=<번호> static …`·`set dnsservers`.
   - 셸 없이 고정 argv, 값은 에이전트가 다시 검사(`IpAddr` 파싱, 접두사 범위, 이름 글자). 기본 정책이 연다(제 NIC에 Orbivisor IPAM 주소만
     넣는 일) — 막으려면 `policy.toml`의 `deny = ["orbivisor-net-apply"]`.
2. 아니면 **qemu-ga `guest-exec`**가 열려 있을 때만(caps) 정해진 명령: Linux DHCP `networkctl renew IF` → `nmcli device up IF` →
   `dhclient` 차례로(없는 프로그램은 건너뜀), 정적은 `nmcli device modify`만. Windows DHCP `ipconfig /renew`, 정적 `netsh`. Orbivisor
   에이전트의 `guest-exec`는 `allow_exec`가 막으면 거절 — 기본을 넓히지 않는다. 관리자가 여는 법은 guest-tools 문서.
3. 막히면 409 `guest_apply_refused`(까닭), 에이전트가 없으면 409 `guest_agent_unavailable` — 웹은 까닭과 콘솔 안내를 보인다.

인터페이스 이름은 게스트가 알린 값(믿지 않음)이라 `[A-Za-z0-9_.:@-]{1,15}`(Windows는 번호·이름 256자, 제어 글자 없음)만 argv로 넘긴다.

## 7. 웹

- **NIC 주소 칸**: 켜진 VM에서도 고칠 수 있다(`live-nic-ip`를 모든 노드가 알 때). 바꾸면 칸 아래 알림 — 무엇이 일어나는지(30분까지
  옛 주소도 받음, 끝나는 조건), "콘솔에서 네트워크를 다시 올리세요", 서브넷 방식별 명령(DHCP: `networkctl renew`·`nmcli device up`·
  `dhclient`·Windows `ipconfig /renew`, 정적: netplan·`nmcli`·ifupdown·Windows `netsh`, cloud-init은 다시 켜면 다시 적용).
- **VM 상세 하드웨어 탭 NIC 표**: 주소 옆 "옛 주소 함께 허용 중 · n분 남음" 칩(옛 주소·끝나는 조건은 풀이), "에이전트로 적용" 단추
  (`vm.config`이고 게스트 에이전트가 답하고 caps가 `net_apply` 또는 `exec`일 때). 실패면 까닭과 콘솔 안내.

## 8. CLI·API·문서

- `vm get`: `nic 0 (tenant-a): 10.10.0.9 (old 10.10.0.5 allowed for 27 min)`. `orbivisorctl vm guest net-apply web --nic 0`(에이전트로
  적용 — 다른 게스트 에이전트 명령과 같은 자리).
- 문서: network.md "VM NIC 주소"·"포트 보안", guest-tools.md(`orbivisor-net-apply`, qemu-ga 여는 법), cli/api 표.

## 9. 시험

- types: 살아 있는 전환·`allowed_ips`, Raft 겹침 키(살아 있을 때만).
- api 단위: `ip_transition::apply`(계산·409·되돌리기·두 번째 바꿈), 키퍼 판단.
- api 통합(`tests/live_nic_ip.rs`, FakeStorage): 켜진 VM 주소 바꾸기 200·전환 칸, 다른 VM이 옛 주소 409 `ip_in_use`, 끄면 끝나고 옛 주소
  풀림, 시한 끝, 게스트 에이전트(mock) 알림으로 끝, 기능 없으면 409 `vm_running`, 에이전트로 적용(mock 에이전트 caps·답·거절·감사).
- OVN 바라는 상태: port_security에 옛 주소, addresses는 새 주소. 노드 방화벽: 포트 보안 주소에 옛 주소.
- 에이전트: 인자 검사·argv 만들기·정책 deny. 웹 vitest: 알림·칩·단추.
- bootstrap 기능 목록, upgrade `MIXED_CHECKED`(에이전트로 적용 409 `cluster_upgrading`).

## 보안

- **포트 보안 틈**: 옛 주소를 받는 것은 그 VM의 그 NIC뿐이고, 옛 주소는 Raft 키로 그 NIC에 묶여 다른 VM이 잡을 수 없다 — 위조 범위가
  늘지 않는다(원래 이 VM의 주소). 30분(키퍼 + 노드·OVN의 시각 검사)과 재시작에서 끝난다. DHCP는 옛 주소를 주지 않는다.
- **IPAM 경합**: 겹침은 Raft 상태 머신이 커밋 순서대로 막는다(API 검사만이 아님). 전환을 끝내는 쓰기와 새 할당이 겹쳐도 하나만 된다.
- **칸 위조**: 클라이언트가 보낸 `ip_transition`은 버린다(남의 주소를 옛 주소로 적어 포트 보안을 여는 길을 막음). 공급자·브리지 네트워크의
  풀 검사(`check_provider_ips`)는 새 주소에 그대로다.
- **게스트 실행**: 서버가 고른 고정 명령만, 셸 없음, 값은 서버(IPAM)가 정하고 에이전트가 다시 검사. 기본 정책을 넓히지 않는다(qemu-ga
  `guest-exec`는 이미 열린 경우만). 권한 `vm.config`, 감사.
- **버전 섞임**: 기능 문으로 옛 노드가 새 칸을 보지 않는다.

### 보안 검토(머지 전, diff 전체)

| # | 본 것 | 결과 |
| --- | --- | --- |
| S1 | 요청의 `ip_transition` 위조(남의 주소를 옛 주소로, `boot`를 지금 `started_at`으로) | **고침**: `PUT`만 버리던 것을 `vms::prepare_with`(만들기·고치기·스냅샷 되돌리기·묶음 확인·다른 클러스터에서 받기가 모두 지남)에서 저장된 같은 NIC의 전환과 다르면 버리게 했다. 시험 `a_running_vm_changes_its_address…`의 꾸민 `PUT` |
| S2 | 포트 보안 틈 | 그 NIC의 옛 주소(원래 이 VM 것)만, 체계마다 둘까지, 30분·재시작에서 끝. OVN `addresses`·내장 DHCP는 새 주소만 — 옛 주소를 다시 빌려 주지 않는다. 시한 뒤에는 리더가 15초 안에 지우고 다시 그리는 규칙도 시각을 본다 |
| S3 | IPAM 경합 | 옛 주소는 Raft 겹침 키(상태 머신이 커밋 차례로 검사, `started_at`이 맞을 때만)라 API 검사를 동시에 지나도 하나만 커밋된다. 끈 VM은 키가 곧바로 풀린다(값은 매 검사마다 스펙·상태에서 다시 셈) |
| S4 | 게스트 실행 남용 | 사용자 글 없음 — 본문을 받지 않고 값은 IPAM에서. `orbivisor-net-apply`는 에이전트가 다시 검사(MAC 꼴, 4개, CIDR·IP 파싱, 멀티캐스트·미지정 거절)하고 셸 없이 절대 경로 프로그램, 단계마다 30초, stderr 512바이트. qemu-ga 길은 정해진 argv만, 게스트가 알린 인터페이스 이름은 `valid_ifname`(앞 `-`·`/` 금지, Linux 15자 글자 모음)으로 거름 — 이상한 이름이면 돌리지 않는다(시험). 기본 정책을 넓히지 않았다(`allow_exec` 그대로, qemu-ga는 열린 때만) |
| S5 | 게스트가 거짓 주소를 알림 | 전환을 일찍 끝낼 뿐(제 옛 주소를 잃음) — 늘릴 수는 없다(시한은 서버 시각) |
| S6 | 권한·감사 | `guest-apply`는 `vm.config`(authz 표, 읽기 사용자 403 시험), 감사 `vm nic apply … via … 방법`. 주소 바꾸기 감사에 `old … allowed for 30 min`, 끝내기는 시스템 감사 `vm.ip-transition.end`(까닭) |
| S7 | 섞인 판 | `live-nic-ip`가 없으면 전환을 만들지 않으므로(409 `vm_running`) 옛 노드가 `deny_unknown_fields`로 NIC를 못 푸는 일이 없다. `guest-apply`는 409 `cluster_upgrading`(upgrade 시험) |
| S8 | 에이전트 정적 주소(`ip` 길)가 장치의 다른 전역 IPv4를 지움 | 받아들임 — `vm.config`(게스트 설정과 같은 무게)이고 이번 켜짐에만. guest-tools 문서에 "지금만"으로 적음 |
| S9 | 같은 MAC 장치가 여럿(본딩·VLAN)일 때 첫 것을 고름 | **고침**: `pick_device`가 실제 장치(`/sys/class/net/X/device`) 하나를 고르고, 여럿이면 거절(시험 `pick_device_prefers_the_one_real_device_and_refuses_ambiguity`) |

알려진 한계(낮음, 문서로 둠):

- 어느 노드가 `live-nic-ip`를 알리지 않으면 키퍼가 멈춰 전환 칸이 30분을 넘어 남는다(포트 보안·OVN은 시각을 보므로 30분 뒤 옛 주소를
  막는다). 옛 판으로 되돌리기 전에는 전환이 모두 끝나기를 기다린다 — 옛 노드는 `deny_unknown_fields`로 칸이 남은 NIC를 풀지 못한다.
- 전환을 끝낼 때 IPAM 반납과 방화벽 갱신 사이에 몇 초 틈이 있다(옛 주소를 잠깐 더 받을 뿐, 다른 VM이 잡아도 그쪽 포트 보안이 먼저다).
- 게스트가 거절한 까닭(`Refused`)을 409 본문에 길이 제한 없이 싣는다(게스트 에이전트가 이미 stderr 512바이트로 자름).
- `dhclient` 길은 두 단계에 60초까지 걸릴 수 있어 호스트 시한 45초(`NET_APPLY_TIMEOUT`)보다 길다 — 시한이 지나면 호스트는 실패로 알리고
  게스트에서는 끝까지 돈다.

