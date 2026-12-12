# 계획 98 설계: QEMU 보안 강화(seccomp·root 내리기·VM끼리 가르기)

상태: 설계(2026-12-10). 주인 요청: "QEMU는 그대로 쓰고 나머지 작업 진행해줘" — VMM은 바꾸지 않고 QEMU를 단단하게(A).
메모리 오버헤드 줄이기는 계획 99로 따로.

## 1. 지금과 목표
- 지금: VM의 QEMU는 **root**, seccomp 없음, VM마다 systemd 스코프(cgroup)만. 뚫리면 노드 root → 다른 VM·클러스터 비밀.
  파일 복원 도우미 VM(계획 69)만 `-sandbox`·`-run-with user=`를 쓴다.
- 목표: QEMU가 뚫려도 ① 새 프로그램·권한 올리기 불가(seccomp), ② 넘겨받은 것 말고는 파일·장치를 열 수 없음(권한 없는
  사용자 + fd 넘기기), ③ 다른 VM의 프로세스·파일에 닿지 않음(SELinux MCS). 게스트가 보는 장치·성능·이주는 그대로.

## 2. 1단계 — seccomp (98-1)
- 모든 VM QEMU에 `-sandbox on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny`(도우미와 같은 값,
  `VM_SANDBOX`).
- **`-daemonize`를 뺀다.** 실험실 QEMU 10.1에서 `spawn=deny`·`elevateprivileges=deny`는 `-daemonize`의 fork·setsid를 막아
  QEMU가 뜨지 못한다(조용히 종료 코드 1). 대신 opld가 QEMU를 새 세션(`setsid`)으로 띄우고, QMP 인사(초기화가 끝난 뒤에야
  옴)를 받으면 뜬 것으로 본다. 그 전에 끝나면 `<실행 디렉터리>/qemu.log`(QEMU 오류 출력)가 까닭(이미지 잠김 구분 그대로).
  opld가 다시 시작해도 QEMU는 남는다(`kill_on_drop` 없음). 복제 받는 QEMU(`launch_receiver`)는 이번 범위 밖(그대로 daemonize).
- 미리 잡는 메모리(`prealloc=on,prealloc-threads`, 계획 64)는 `resourcecontrol=deny`와 함께 된다(QEMU 10.1, 256 MiB로 확인)
  → 예외 없음. vCPU 고정은 opld가 바깥에서 하므로 상관없다.
- 2단계에서 사용자를 내리면 `elevateprivileges=deny`는 뺀다(도우미와 같은 까닭 — QEMU 자신의 setuid가 SIGSYS).
- 지원 확인: 노드가 시작할 때 `qemu -sandbox <VM_SANDBOX> -version`으로 한 번 묻는다(파일 복원의 `qemu_accepts` 공용,
  `orbivisor_driver::sandbox_supported`). Linux가 아니면 쓰지 않는다.
- 설정 `[hypervisor] sandbox = true`(기본). 켰는데 QEMU가 못 하면 경고하고 없이 띄운다(상태 표시는 98-5).
- 마이그레이션: 명령줄만 바뀌고 장치 상태는 같다 → 섞인 판도 문제없음(기능 게이트 불필요).

## 3. 2단계 — root에서 내리기 (98-2~98-5)
### 3.1 사용자
- 패키지 postinst가 시스템 사용자·그룹 `orbivisor-qemu`(로그인 없음)를 만든다. 설정 `[qemu] user = "orbivisor-qemu"`
  (빈 문자열 = root 그대로). QEMU 10+는 `-run-with user=`, 옛 QEMU는 `-runas`(도우미의 `HelperDrop` 공용).
- 사용자가 없거나 QEMU가 못 내리면 VM을 **켜지 않는다**(몰래 root로 돌리지 않음 — 도우미와 같음), 오류 `qemu_user_unavailable`.

### 3.2 QEMU가 직접 여는 것 → opld가 열어 fd로 넘김
| 자원 | 지금 | 바꿈 |
|---|---|---|
| 파일 디스크(dir·NFS), 블록 디스크(LVM·ZFS zvol·iSCSI LVM) | `filename=<경로>` | opld가 열어 `-add-fd fd=N,set=S` + `filename=/dev/fdset/S`. 읽기 전용이면 O_RDONLY |
| 실행 중 디스크(핫플러그·`vm.disk`·스냅샷 overlay·백업 대상·라이브 복원 overlay·템플릿 base 파일) | QMP `blockdev-add` 경로 | QMP `add-fd`(SCM_RIGHTS) 뒤 `/dev/fdset/S`. 파일은 opld가 먼저 만든다(`qemu-img create`) |
| 설치 ISO·게스트 도구 ISO·cloud-init seed | 경로 | 읽기 전용 fd |
| tap | `ifname=` | opld가 `/dev/net/tun`으로 열어 `fd=`(멀티큐면 `fds=`); 핫플러그는 QMP `getfd` |
| Ceph RBD | QEMU의 librbd가 keyring을 읽음 | opld가 키를 읽어 `-object secret,id=…,data=<base64>,format=base64` + `key-secret=` (QMP는 `object-add`) |
| vfio(`/dev/vfio/N`) | root | 켜기 전 `chown orbivisor-qemu`, 끈 뒤 root로 되돌림. 스코프 `-p LimitMEMLOCK=infinity` |
| VM 실행 디렉터리(QMP·에이전트·VNC 소켓, pidfile, UEFI 변수, 직렬 로그), swtpm 소켓 | root 0700 | 디렉터리 `root:orbivisor-qemu 0770`, UEFI 변수 파일 `0660` |
| hugepages | memfd | 그대로(경로 없음) |
| 이주(tcp·TLS), NBD(tcp) | | 그대로. TLS 인증서 파일은 opld가 `object-add tls-creds-x509`로 읽게 하던 경로 → 디렉터리 그룹 읽기 |
- fd 넘기기는 NFS에서도 노드마다 uid를 맞출 필요가 없다(파일을 연 쪽은 root인 opld).
- QMP 클라이언트에 SCM_RIGHTS 보내기(`add-fd`·`getfd`)를 더한다. fdset은 디스크를 떼면 `remove-fd`.

### 3.3 섞인 판·업그레이드
- 기능 `qemu-unprivileged`(점검표 전부). 이주 받는 쪽은 자기 설정대로 띄운다 — 받는 QEMU가 내려도 원본과 장치가 같으므로
  상관없다. 기능은 "이 노드가 fd로 디스크를 열 수 있다"를 알리는 데만 쓴다(옛 노드로 옮길 때 경고 없음).
- 이미 돌고 있는 VM은 root로 남는다(다시 켜거나 옮길 때 바뀜). VM 상태 `qemu_isolation`으로 보인다.
- 실패하면 되돌리기: 설정 `user = ""`.

## 4. 3단계 — VM끼리 가르기 (98-6)
- SELinux가 켜진 노드(`/sys/fs/selinux/enforce`)에서 VM마다 MCS 범주 두 개(`s0:cA,cB`, 클러스터 안 VM id에서 셈·겹치면
  다음)를 정하고: QEMU를 `runcon`(또는 `setexeccon`)으로 `svirt_t:s0:cA,cB`, 실행 디렉터리·넘기는 파일을
  `svirt_image_t:s0:cA,cB`로. 정책은 배포판의 `svirt` 정책(Rocky `container-selinux`/`libvirt` 정책 모듈)을 쓰고, 없으면 건너뜀.
- AppArmor(Debian)는 이번 범위 밖 — 노드 상태에 `mcs = false`로 보임.
- 구현(98-6): `runcon`으로 감싸고(스코프 안), TCG는 `svirt_tcg_t`. 범주는 VM id에서 셈(노드 안에서 겹치면 다음). 정책 모듈은
  CIL(`packaging/deb/selinux/orbivisor.cil`, 컴파일 도구 없이 `semodule -i`)이고 표시 타입 `orbivisor_policy_t`로 들었는지 안다.
  가를 수 없으면(모듈·runcon 없음) 경고하고 가르지 않고 띄운다(`qemu_isolation.mcs_error`) — 사용자 내리기와 달리 VM을 막지 않는다.

## 5. 보이기
- 노드 상태 `NodeStatus.qemu_isolation { seccomp, user, mcs }`(비면 안 씀), VM 상태 `VmStatus.qemu_isolation`(켤 때의 값).
- 웹 노드 개요·VM 상세 개요의 사실 한 줄 "QEMU 격리: seccomp · 사용자 orbivisor-qemu · SELinux". CLI `node get`·`vm get`.
- 경보 없음(설정으로 끈 것은 운영자의 선택).

## 6. 시험
- 단위: 명령줄(sandbox 옵션·prealloc 예외·`/dev/fdset`·`fd=`·secret), 설정, 상태 직렬화.
- qemu-it(실제 QEMU, 실험실·CI `linux-kvm`): 켠 QEMU의 `/proc/<pid>/status` `Seccomp: 2`·uid, 넘기지 않은 파일을 못 엶(가짜
  QMP 명령으로 `blockdev-add filename=/etc/shadow` 거절), 핫플러그·스냅샷·백업·라이브 이주·tap NIC 핫플러그가 그대로 됨.
- 롤링 업그레이드 시험: 옛 노드의 root VM ↔ 새 노드 이주.
- 실험실(Rocky SELinux enforcing): 두 VM의 라벨이 다르고 서로의 디스크를 못 엶.

## 7. 단계
98-1 seccomp → 98-2 QMP fd 넘기기·사용자·실행 디렉터리 → 98-3 디스크·ISO fd(켤 때·실행 중) → 98-4 tap·RBD secret·vfio →
98-5 기능·상태·웹·CLI·안내서 → 98-6 SELinux MCS.
