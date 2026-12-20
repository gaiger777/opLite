# 계획 139-1 — vhost-net·NIC 멀티큐

가지 `plan139-1-vhost-mq`(작업 공간 `~/ai-pjt/opLite-wt/p139-1`). 설계 `docs/superpowers/specs/2026-12-20-plan139-nfv-design.md`
§139-1·§보안·§시험. VNF VM의 패킷 처리를 QEMU 사용자 공간에서 커널(vhost-net)로 옮기고, virtio NIC 하나가 큐를 여럿 갖게 한다.

원칙
- vhost-net은 칸 없이 저절로: 가속이 KVM이고 노드가 `/dev/vhost-net`을 열 수 있을 때만, tap fd를 넘기는 NIC에. 열지 못하면
  vhost 없이 켜고 노드 로그에 경고(VM 켜기를 막지 않는다). TCG·e1000e·사용자 NIC는 지금 그대로.
- 큐 칸이 없거나 1이면 명령줄·스펙·런타임 정의가 바이트까지 지금과 같다.
- `queues`는 모든 노드가 `nic-multiqueue`를 알릴 때만 받는다(409 `cluster_upgrading`).

## 단계

1. **형식(orbivisor-types)** — `NicSpec.queues: Option<u8>`(`model` 바로 뒤). 검사: 2~16, virtio만, VM 최대 vCPU(`max_vcpus`,
   없으면 vCPU 수) 이하 → `ValidationError::NicQueues`(API 400 `invalid_nic`). 1은 없음과 같다(그대로 둔다). `RuntimeNic.queues: u8`
   (없으면 1, 1이면 쓰지 않음). `NodeStatus.vhost_net: bool`(`qos` 뒤). 기능 `NIC_MULTIQUEUE = "nic-multiqueue"`(`LIVE_NIC_IP` 뒤).
   핫플러그 `same_nic`이 큐 수도 본다(실행 중 기록과 다르면 다른 장치).
2. **풀기(orbivisor-reconciler)** — 스펙 `queues` → `RuntimeNic.queues`.
3. **명령 줄(orbivisor-qemu)** — `PassedFds.taps: &[Option<PassedTap>]`(`PassedTap{fds, vhostfds}`). 큐 하나: `fd=`·`vhostfd=`,
   여럿: `fds=a:b`·`vhostfds=c:d`, fd 없이 이름으로 열 때 `queues=N`. virtio 장치는 큐가 둘 이상이면 `mq=on,vectors=2N+2`.
   vhost fd가 있으면 `vhost=on`.
4. **드라이버(orbivisor-driver)** — `Tap.queues`: 둘 이상이면 `ip tuntap add … multi_queue`(OVS tap도 같다). `HostNet::open_tap(ifname,
   queues)`가 큐마다 `IFF_MULTI_QUEUE`로 연다. `HostNet::open_vhost()`가 `/dev/vhost-net`을 연다(Linux `IpRoute`). 켜기·핫플러그에서
   가속이 KVM이고 tap fd를 넘기는 virtio NIC면 큐마다 vhost fd를 연다 — 하나라도 실패하면 그 NIC는 vhost 없이 + 경고. vhost fd는
   tap처럼 SELinux 라벨을 붙이지 않는다(장치). 핫플러그: 큐마다 `getfd`(`netI-tap`·`netI-tapQ`, `netI-vhost`·`netI-vhostQ`) 뒤
   `netdev_add {type: tap, fd|fds, vhost, vhostfd|vhostfds}`, 실패하면 넘긴 이름을 모두 `closefd`.
5. **데몬(orbivisord)** — 시작할 때 Linux·KVM에서 `/dev/vhost-net`을 열어 보고 `NodeStatus.vhost_net`에 쓴다. 롤링 업그레이드 시험의
   섞인 판 단언(`queues` 있는 VM 만들기 409 `cluster_upgrading`).
6. **API(orbivisor-api)** — `queues`가 있으면 `nic-multiqueue` 확인(검증보다 먼저), 사용자 네트워크 NIC의 큐 400 `invalid_nic`,
   켜진 VM의 큐 바꾸기 409 `vm_running`. OpenAPI·`web/src/api/schema.d.ts` 다시 만들기, data-format 줄.
7. **CLI(orbivisorctl)** — `vm nic add … --queues N`, `vm nic set VM NIC --queues N`(꺼진 VM만 — 서버가 409), `vm get`의 NIC 줄에
   `queues=N`.
8. **웹** — NIC 편집에 "큐" 숫자 칸(virtio일 때만, 1~16, 도움말: 게스트 Linux는 vCPU 수까지 저절로 켠다), 노드 목록 하이퍼바이저 칸에 vhost-net.
   ko·en.
9. **문서** — `docs/guide/network.md` "vhost-net과 멀티큐" 절(보안 포함).

넣지 않는 것: NIC마다 vhost 켜고 끄기(설계 (나)), SR-IOV·DPDK(장비 필요), 켜진 VM의 큐 바꾸기.

## 보안

- 새 권한·새 API 경로 없음. 큐 수는 VM 스펙을 바꾸는 지금 권한(`PUT /vms/{key}`)으로만 바뀌고 16·vCPU 수로 묶인다(노드 fd 고갈 막기:
  NIC 16 × 큐 16 × 2 = 512 fd가 VM 하나의 상한).
- 노드가 여는 장치가 `/dev/vhost-net` 하나 늘 뿐(orbivisord 권한). 넘기는 fd는 그 VM의 tap 큐와 그 VM을 위해 연 vhost fd뿐이고,
  자식에 넘긴 뒤 노드 쪽 사본은 닫는다(`O_CLOEXEC`로 열어 다른 자식에 새지 않음).
- SELinux 정책 모듈에는 넘긴 vhost fd의 읽기·쓰기·ioctl만 더한다(`open`은 주지 않는다 — QEMU가 장치를 스스로 열지 못한다).
- tap 이름은 지금처럼 VM 접두사 검사를 지난 것만 연다. `ip tuntap` 인자는 배열(셸 없음).

## 시험

- 단위(types): 큐 검사(0·1·2·16·17, e1000e, vCPU 넘음, `max_vcpus`), 직렬화(없음·1은 쓰지 않음), `same_nic`.
- 단위(qemu): 명령 줄 — 큐 하나 `fd`+`vhostfd`, 여럿 `fds`/`vhostfds`/`mq=on,vectors=`, 이름으로 열 때 `queues=`, e1000e 그대로.
- 단위(driver): `tuntap … multi_queue`(Linux 브리지·OVS), 켜기 fd 넘기기(가짜 `HostNet`), 핫플러그 `getfd` 이름·`netdev_add`·
  실패 때 `closefd`, vhost 실패 → vhost 없이.
- API: 409 `cluster_upgrading`, 400 `invalid_nic`(e1000e·user·vCPU 넘음), 켜진 VM 큐 바꾸기 409 `vm_running`.
- CLI: `--queues` 본문, `vm get` 줄. 웹: 칸 보이기(virtio만)·검사·본문.
- 이 Mac에서 돌리지 못하는 것: Linux 전용 `open_tap_device`(IFF_MULTI_QUEUE)·`open_vhost_net`, 실제 QEMU 부팅(랩 svc01/svc02 TCG에서
  멀티큐 tap과 `mq=on` 게스트 부팅, vhost 길은 KVM 장비가 들어온 뒤).
