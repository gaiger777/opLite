<!-- 상태: 98-1~98-6 완료 -->
# Orbivisor 계획 98: QEMU 보안 강화

**Goal:** QEMU가 뚫려도 새 프로그램·권한 올리기 불가(seccomp), 넘겨받은 것 말고는 파일·장치를 못 엶(권한 없는 사용자 + fd
넘기기), 다른 VM에 닿지 않음(VM마다 uid·SELinux MCS). 게스트가 보는 장치·성능·이주는 그대로.

**설계:** `docs/superpowers/specs/2026-12-10-qemu-hardening-design.md`. 로드맵: `2026-12-04-remaining-work.md` "보안 로드맵".

## 단계
순서 원칙: fd 넘기기는 root로도 그대로 되므로 **모든 경로를 fd로 바꾼 뒤 마지막에 사용자를 내린다** — 중간 배포에서 VM이
"권한 없음"으로 못 켜지는 회귀가 없다.

| 단계 | 내용 | 시험 |
|---|---|---|
| 98-1 | seccomp `VM_SANDBOX`, `-daemonize` 대신 새 세션(`setsid`)·QMP 인사로 뜬 것을 앎·`qemu.log`, `[hypervisor] sandbox` | 단위(가짜 QEMU), qemu-it `Seccomp: 2`·세션, e2e·declarative·opld 재시작 |
| 98-2 | QMP SCM_RIGHTS(`add-fd`·`getfd`·`remove-fd`), 켤 때 디스크를 opld가 열어 `-add-fd` + `/dev/fdset/N` | 가짜 QMP가 받은 fd, qemu-it 켜기·스냅샷·이주 |
| 98-3 | 실행 중 디스크(핫플러그·`vm.disk`·스냅샷 overlay·백업 대상·라이브 복원·템플릿 base)·ISO·씨앗을 fd로 | qemu-it 핫플러그·백업·라이브 복원 |
| 98-4 | tap `fd=`(핫플러그 `getfd`), RBD `secret` 객체, vfio 소유권·`LimitMEMLOCK` | net-it, rbd-it, vfio-it(가짜) |
| 98-5 | 사용자 `orbivisor-qemu`(postinst), VM마다 uid(선택), 실행 디렉터리 권한, `-run-with`, 기능 `qemu-unprivileged`, 상태 `qemu_isolation`·웹·CLI·안내서 | qemu-it uid·넘기지 않은 파일 못 엶, 롤링 업그레이드 |
| 98-6 | SELinux MCS(`svirt_t`·VM마다 범주) | 실험실 Rocky enforcing |

## 완료 기준
- [x] VM QEMU가 seccomp로 돈다(`Seccomp: 2`) — 98-1
- [x] QEMU가 디스크·tap·ISO를 경로로 열지 않는다 — 98-2~98-4
- [x] QEMU가 root가 아니고, 넘기지 않은 파일을 못 연다 — 98-5
- [x] SELinux 노드에서 VM끼리 라벨이 다르다 — 98-6
- [ ] fmt·clippy·전체 Rust·웹·svc01 일반 시험·탐침 `linux-kvm`·main CI·실험실 배포

## 실행 후 기록
### 98-1 (2026-12-10)
- 실험실 QEMU 10.1: `-sandbox on`만은 `-daemonize`와 됨, `spawn=deny`·`elevateprivileges=deny`를 더하면 조용히 종료 코드 1
  (daemonize의 fork·setsid). → 드라이버가 새 세션으로 띄움. `prealloc-threads`는 `resourcecontrol=deny`와 됨(예외 없음).
- 실험실 `qemu_driver` 넷(디스크 떼기 5초·펌웨어 60초)은 main에서도 똑같이 실패 — aarch64 TCG 시간 한도, 98-1과 무관.

### 98-2 (2026-12-10)
- 실험실 QEMU 10.1: `-add-fd` + `filename=/dev/fdset/N`은 seccomp(`VM_SANDBOX`) 아래에서도, `systemd-run --scope`을 거쳐도
  된다(fd를 물려준다). sudo는 fd를 닫으므로 시험은 root 셸에서.
- qcow2 헤더의 **상대 backing 이름은 fdset에서 풀리지 않는다**(`Could not parse fdset /dev/fdset/base.qcow2`) → 연결 복제는
  98-2에서 바로 opld가 헤더를 읽어 체인을 열고 노드(`disk{n}-b{k}`)로 명시한다. 끝 노드엔 `backing`을 적지 않는다
  (명령줄 keyval의 `backing=null`은 노드 이름으로 읽힌다). json·프로토콜 backing·외부 데이터 파일은 경로로 둔다(경고).
- `blockdev-snapshot-sync`는 겹층 헤더에 `/dev/fdset` json을 backing 이름으로 적는다 → 실행 중 겹층(98-3)은 opld가 만들고
  `blockdev-add`로 잇는다(헤더에 그런 이름을 남기지 않는다).
- fdset 번호: 디스크 노드 n이면 `(n+1)*100 + k`(k=0 디스크, 1.. 체인). 실행 중 붙이기(98-3)는 다른 범위를 쓴다.
- 넘긴 원본 fd가 fdset에 남으면 그 파일 설명(OFD 잠금)도 남아 **노드를 닫아도 잠금이 풀리지 않는다**. `remove-fd`는 멈춘 VM에서도
  원본을 바로 닫고, 노드는 복제한 fd로 그대로 돈다(내부 스냅샷·`blockdev-reopen`으로 크기 다시 읽기 됨). → 켠 뒤 QMP에 붙으면
  시작 때 fdset을 모두 지운다. 실행 중 붙이기(98-3)도 `add-fd`(번호는 QEMU가 정함) → `blockdev-add` → `remove-fd`.

### 98-3 (2026-12-10)
- 실행 중: 디스크 핫플러그(연결 복제 체인 포함)·백업 대상·플리싱 이미지는 `add-fd`(번호는 QEMU) → `blockdev-add` →
  `remove-fd`. `blockdev-reopen`(공유 LVM 크기 다시 읽기)은 묶음을 지운 뒤에도 같은 `/dev/fdset/N` 이름으로 된다(실험실).
- CD 매체(켤 때 `-add-fd`, 실행 중 `add-fd`)는 묶음 이름표 `medium:<드라이브>:<경로>`를 **꺼낼 때까지 남긴다**:
  `query-block`의 파일 이름이 `/dev/fdset/N`이라 `query_block_media`가 이름표로 경로를 되찾는다(같은 매체면 바꾸지 않음).
  읽기 전용이라 남은 원본은 공유 읽기 잠금뿐이다. 켠 뒤 묶음 지우기는 매체 묶음을 건너뛴다.
- 켤 때: CD·씨앗(`cidata`)·도구 CD, 라이브 복원의 옛 qcow2 백업 체인을 넘긴다. 남은 경로: UEFI pflash(코드는
  누구나 읽는 펌웨어, 변수는 VM 상태 디렉터리)·라이브 복원 겹층(VM 상태 디렉터리) — 98-5에서 VM 디렉터리 소유권으로
  다룬다. 복제 받는 QEMU(`-machine none`, 따로 띄움)는 98-5에서 함께 본다.

### 98-4 (2026-12-10)
- tap: opld가 영속 tap을 만든 뒤 `/dev/net/tun`을 열어 `TUNSETIFF`(`IFF_TAP|IFF_NO_PI`, 되면 `IFF_VNET_HDR` — QEMU가 이름으로
  열 때와 같은 깃발)로 붙여 넘긴다. 켤 때 `-netdev tap,id=net{i},fd=N`(fd엔 ifname·script를 못 준다), 실행 중
  `getfd net{i}-tap` → `netdev_add {fd: net{i}-tap}`(백엔드가 fd를 가져간다 — 못 만들면 `closefd`). 실험실 QEMU 10.1에서
  켜기·핫플러그·vnet_hdr on 확인. 켤 때 tap을 명령줄보다 먼저 만든다(실패하면 `kill_and_cleanup`이 지운다).
- RBD 키·vfio 장치는 파일 권한 문제라 사용자를 내리는 98-5에서 함께 한다: RBD는 VM 실행 디렉터리의 secret 파일
  (`-object secret,file=` + `key-secret`, QEMU의 secret 암호화는 aes-256-cbc뿐이라 ring으로는 못 감쌈) 또는 QEMU 그룹이
  읽는 키링, vfio는 그룹 장치 소유권·`LimitMEMLOCK`.

### 98-5 (2026-12-10)
- `[hypervisor] qemu_user`(기본 `orbivisor-qemu`, postinst가 `useradd --system`). opld가 root인 Linux에서만 내리고
  (`-run-with user=`, 옛 QEMU `-runas`), seccomp는 `elevateprivileges=deny`를 뺀다. 사용자가 없거나 QEMU가 못 내리면 VM을 켜지
  않는다(`qemu_user_unavailable`, 노드 상태 `qemu_isolation.error`).
- 내린 뒤 QEMU가 경로로 여는 것: 이주·NBD TLS → 실행 디렉터리 `qemu-tls`에 그룹 복사(데이터 디렉터리 0700은 그대로), 받는 소켓
  디렉터리(통로 90-7)·보내는 통로 소켓 → 그룹에 열고 조상은 g+x, 저장소 백업 NBD 서버 → opld가 만든 듣는 소켓을 `getfd`로
  (`nbd-server-start addr.type=fd`), 실행 중 RBD → `secret` 객체 + `key-secret`(키는 `ceph-conf --lookup keyring`의 키링),
  GPU VM → `RLIMIT_MEMLOCK` 없앰(vfio).
- 실험실 QEMU 10.1(`nobody`): **이주를 마칠 때 노드 비활성화가 `-drive`(기본 auto-read-only=on) pflash 변수를 경로로 읽기 전용
  다시 연다** → 데이터 디렉터리에 닿지 못해 `bdrv_inactivate_all() failed`. `-blockdev` 디스크(auto-read-only 꺼짐)는 다시 열지
  않는다. → 변수 pflash에 `auto-read-only=off`.
- 98-1부터의 경쟁: QMP 소켓 파일은 bind 때 생기고 listen은 그 뒤 → 그 사이에 붙으면 거절(CI `qemu_migration` 한 번) → 기한
  안에서 다시 붙는다.
- 기능 상수는 두지 않았다: 받는 노드가 자기 설정대로 띄우므로 섞인 판 이주에 차이가 없다(설계 §3.3의 "알리기만"은 상태
  `qemu_isolation`이 한다). VM별 상태·VM마다 uid는 98-6(SELinux MCS)과 함께 본다.
- 복제 받는 QEMU(`launch_receiver`)는 root 그대로(따로 띄우는 `-machine none` NBD 서버).
- 실험실 root(내림 `nobody`) 시험: e2e·백업·설치 매체·이주 11개 중 10 통과. 남은 것(핫플러그 NIC 5초, 이주 뒤 디스크 떼기
  60초)은 내리지 않고도 같은 비율로 실패한다(같은 시험 내림 2/2 통과, 안 내림 1/2 실패) — aarch64 TCG 떼기 시간, 98-5와 무관.

### 98-6 (2026-12-12)
- 실험실 Rocky 10.3(enforcing, `selinux-policy-targeted` 42.1, libvirt·container-selinux 없음): 기본 정책의 virt 모듈에
  `svirt_t`·`svirt_tcg_t`·`svirt_image_t`가 있다. `unconfined_service_t`(opld)에서 `svirt_t`로의 전이는 실행 파일이
  `qemu_exec_t`일 때만 된다(`/opt/qemu/bin`은 `bin_t`·`usr_t` → 모듈의 `filecon`, 다른 경로는 opld가 시작할 때 라벨을 붙인다).
  TCG는 JIT에 execmem이 필요해 libvirt처럼 `svirt_tcg_t`.
- QEMU는 `systemd-run --scope -- runcon <문맥> qemu …`로 띄운다(`setexeccon`은 다음 exec인 systemd-run에 걸린다).
- 넘기는 fd는 `fsetxattr`로 라벨을 붙인다(공유 LVM의 LV 장치 노드도 됨). tap은 `/dev/net/tun`이라 붙이지 않는다(정책이 이미 허용).
  NFS처럼 라벨이 없는 파일 시스템은 `EOPNOTSUPP`를 건너뛴다.
- permissive로 모은 거부(이주·스냅샷·백업·핫플러그·정지/켜기·tap NIC): ① `-run-with user=이름`의 NSS(systemd userdb) →
  숫자 `uid:gid`로 바꿈, ② 내리기의 setuid·setgid → 모듈, ③ 이주 TLS(`qemu-tls`, `var_run_t`) → 공유 라벨, ④ eBPF·seccomp
  탐침(bpf·sys_admin, 성공함) → dontaudit. fd use·swtpm·통로 소켓의 connectto는 모듈에 미리 넣었다.
- enforcing 확인(svc02): VM 셋이 범주 `c24,c767`·`c271,c980`·`c84,c1020`. se-a 문맥(root)으로 자기 디스크는 읽고 se-b의 LV,
  Raft 저장소(`cluster.redb`), CA 키는 거부. 스냅샷·백업·정지/켜기·svc01↔svc02 라이브 이주(디스크 복사 없음) 모두 성공.
- 남은 것: AppArmor 노드(Debian·Ubuntu)의 VM별 프로필, VM 상태에 범주 보이기, 멈춘 VM 디스크의 라벨 되돌리기(지금은 남긴다 —
  다음에 켜는 VM이 다시 붙인다).
