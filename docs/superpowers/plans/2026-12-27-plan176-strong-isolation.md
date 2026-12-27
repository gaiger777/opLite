# 계획 176 — 컨테이너의 강한 격리

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 같은 컨테이너 이미지를 자기 커널을 가진 작은 VM에서 돌려, 믿지 못하는 코드도 컨테이너로 쓸 수 있게 한다.

**Architecture:** `ContainerSpec.isolation: vm`인 컨테이너를 `SplitHypervisor`가 QEMU 드라이버로 보낸다. QEMU는 파일 복원 도우미 이미지의 커널과 initramfs로 바로 켜고, 그 안의 에이전트가
PID 1로 루트를 붙인 뒤 이미지의 `/sbin/init`으로 바꿔 탄다. 손님이 켠 적 있는 루트는 볼륨 종류 `guest-rootfs`로 갈라 노드 커널이 마운트하지 않고, 고칠 일은 쓰기 도우미 VM이 한다.

**Tech Stack:** Rust, QEMU(`-kernel`), Debian 6.12 커널(`packaging/restore-image`), React, `@xterm/xterm`

**Spec:** [설계](../specs/2026-12-27-plan176-strong-isolation-design.md)

## Global Constraints

- 모든 노드가 기능 `container-vm`을 알릴 때만 `isolation: vm`을 받는다(409 `cluster_upgrading`). `shared`는 쓰지 않아 옛 저장 형식 그대로다. Task 8 전에는 알리지 않는다.
- 노드 커널은 `guest-rootfs` 볼륨을 마운트하지 않는다. 이름표 `opl-rootfs`는 손님이 쓸 수 있으므로 판단에 쓰지 않는다.
- 격리를 낮추지 못한다(`vm` → `shared`는 400 `container_isolation`). 켤 노드가 없으면 일반으로 대신 켜지 않는다(409 `container_unavailable`).
- KVM이 없는 노드는 준비되지 않은 것이다. `[containers] allow_emulated_isolation`(기본 false)만 예외이고 노드 상태에 보인다.
- 커널과 initramfs는 켤 때마다 manifest의 해시로 확인한다.
- Task마다 실패하는 시험 먼저, `cargo clippy`, 커밋. `git commit -a` 금지. GitHub CI를 시작하지 않는다. 노드에서 API 시험은 `JOBS=1`. 실물은 버리는 VM에서 먼저.
- 화면 글은 `ko`·`en` 둘 다. 보이는 이름은 "강한 격리"와 "일반".

## Review Focus

1. `shared`로 되돌리기 전에 찍은 스냅샷·백업·이력을 `vm`으로 바꾼 뒤 되살림: 격리는 지금 것(`vm`)이고 볼륨은 `guest-rootfs`다. → Task 2
2. 도우미 이미지가 없거나 옛 판인 노드: 켜지지 않고 까닭이 노드 상태에 보인다. 다른 노드로 배치된다. → Task 5
3. 데몬이 다시 뜸: 컨테이너와 콘솔이 살아 있고 다시 붙는다. → Task 6
4. 루트가 꽉 찼거나 ext4가 상함: 에이전트가 까닭을 콘솔에 적고 끝나며, 켜진 채로 매달리지 않는다. → Task 3
5. 이미지 판이 다른 노드로 비우기(drain): 라이브가 막히면 콜드로 옮기고 까닭을 보인다. → Task 9

## 176-1 자원과 규칙

### Task 1: 격리 칸, 볼륨 종류, 기능 이름
**Files:** `crates/orbivisor-types/src/{container,storage,node,runtime}.rs`, `crates/orbivisor-reconciler/src/resolve.rs`
**Produces:** `enum ContainerIsolation { Shared(기본), Vm }`(kebab-case), `ContainerSpec.isolation`(기본이면 쓰지 않음), `VolumeContent::GuestRootfs`(`guest-rootfs`), `VolumeContent::is_root(self) -> bool`,
`VmSpec::shares_kernel(&self) -> bool`, `VmSpec::root_content(&self) -> Option<VolumeContent>`, `node::CONTAINER_VM = "container-vm"`,
`NodeContainers.isolation: Option<NodeIsolation { ready: bool, reason: Option<String>, image: Option<String>, emulated: bool }>`
- [ ] 시험: `{"nesting":false}`와 빈 객체의 직렬화가 전과 바이트까지 같음, `isolation: vm`은 왕복됨, `vm`+`nesting`이면 `container_conflicts()`가 `["nesting"]`, `shares_kernel`은 컨테이너가 아니면 거짓
- [ ] 구현, 데이터 형식 지문 시험(`cargo test -p orbivisord --bin orbivisord data_format`), 커밋

### Task 2: API 규칙 가르기
**Files:** `crates/orbivisor-api/src/{containers,scheduler,snapshots,backups,disk_move,backup_receive}.rs`, `tasks/{snapshot,backup,backup_store,clone,container}.rs`, `crates/orbivisor-types/src/{baseline,hotplug}.rs`, 시험 `crates/orbivisor-api/tests/containers.rs`
**Consumes:** Task 1의 모두. **Produces:** `containers::check_isolation(spec, current)`, `container_allows(op, isolation)`
- `container.is_some()`과 `VolumeContent::Rootfs`를 쓰는 자리를 모두 하나씩 정하고 원장에 표로 남긴다. `shares_kernel()`로 바꾸는 것: `vm.container` 권한, 강화 VM과의 분리, 준비 확인, 스냅샷·백업의 길, `cold_only`, 다른 클러스터 백업 거절, 보안 점검의 `container-*`.
- [ ] 시험 `isolation_never_goes_down`: PUT, 스냅샷 되돌리기, 이력 되돌리기 각각에서 `vm`이 `shared`로 가지 않음. PUT은 400 `container_isolation`
- [ ] 시험 `raising_isolation_changes_the_volume_in_the_same_commit`: 멈춘 컨테이너를 `vm`으로 → 볼륨이 `guest-rootfs`. 켜져 있으면 409 `vm_running`
- [ ] 시험 `a_guest_root_never_backs_a_shared_container`: 복원·복제·볼륨 바꿔 달기에서 400 `rootfs_volume`
- [ ] 시험 `strong_isolation_needs_no_container_privilege`: `vm.create`만 가진 사용자가 `vm`은 만들고 `shared`는 403
- [ ] 시험 `an_old_node_blocks_strong_isolation`: 409 `cluster_upgrading`이고 저장소가 그대로
- [ ] 구현, `containers·vms·snapshots·backups·clones·disk_move·permissions` 시험, 커밋

## 176-2 이미지

### Task 3: 상자 모드
**Files:** Create `crates/orbivisor-restore/src/agent/boxed.rs`; Modify `agent/linux.rs`, `packaging/restore-image/{imagetool.py,build.sh}`, `packaging/tests/restore-image-test.sh`
**Produces:** 명령줄 `opl.box=1`이면 `boxed::run() -> !`. initramfs의 `/lib/modules/<판>/modules.box`(의존이 먼저). manifest의 `box: 1`
- 순서: proc·sys·dev → `modules.box`를 올림 → `/dev/vda`를 기다림(10초) → ext4로 붙임(`discard`) → 장치가 더 크면 `EXT4_IOC_RESIZE_FS` → `kernel.modules_disabled=1` → `/dev`를 옮기고 루트를 바꿔 `/sbin/init` 실행. 실패하면 까닭을 콘솔에 적고 전원을 끈다.
- 모듈: `virtio_blk virtio_net virtio_rng virtio_balloon ext4 crc32c_generic gpio_keys evdev overlay tun veth bridge br_netfilter vxlan macvlan ipvlan wireguard nf_tables nft_compat nft_chain_nat nft_ct nft_masq nft_reject_inet nft_fib_inet xt_conntrack xt_MASQUERADE xt_addrtype xt_comment xt_mark xt_multiport xt_nat ip_tables ip6_tables iptable_nat iptable_filter ip6table_nat ip6table_filter ip_set ip_vs`(내장이면 건너뜀, 없으면 빌드 실패)
- [ ] 시험(단위): `modules.box` 읽기, 크기 비교(블록 수 계산), 명령줄 갈림
- [ ] 시험(빌더): 목록의 모듈과 의존이 모두 있고 복원 모드의 `modules.order`는 그대로
- [ ] 실물(맥 HVF, 스크래치의 `run.py`를 고쳐 씀): Ubuntu 루트가 `running`(실패한 유닛 0), 4→6GiB로 늘린 볼륨이 안에서 6GiB, 상한 ext4는 60초 안에 꺼짐, `insmod` 거절
- [ ] 커밋

### Task 4: `Personalise`
**Files:** Move `container/unpack.rs`의 `personalise`와 그 도움 함수 → `crates/orbivisor-restore/src/personalise.rs`; Modify `proto.rs`(`PROTO_VERSION` 4, `Request::Personalise`), `agent/{mod,linux}.rs`, `crates/orbivisor-qemu/src/cmdline.rs`(`HELPER_PROTO` 4), `crates/orbivisor-driver/src/file_restore.rs`
**Produces:** `personalise::Settings { hostname, ssh_keys, password_hash, networks, fresh: bool, own_kernel: bool }`, `personalise(root: &Path, &Settings) -> io::Result<()>`, `HelperClient::personalise(&Settings)`
- `own_kernel`이면 `multipathd.service`·`multipathd.socket`도 가리고, 아니면 전과 같다. 도우미는 디스크 전체가 ext4일 때만 붙이고(파티션·LVM을 찾지 않음) 그 안으로 `chroot`한 자식이 고친다.
- [ ] 옮긴 시험이 그대로 통과, 새 시험 `a_guest_root_cannot_lead_the_helper_outside`(절대 링크 `etc`, FIFO `etc/hosts`), 통신 규약 왕복
- [ ] 지금의 파일 복원·에이전트 넣기 시험이 새 이미지로 통과, 커밋

## 176-3 켜기

### Task 5: 노드 준비와 배치
**Files:** Create `crates/orbivisor-driver/src/container/isolation.rs`; Modify `crates/orbivisord/src/{config,checks,member,host}.rs`, `crates/orbivisor-api/src/scheduler.rs`
**Produces:** `isolation::probe(accel: Accel, image: Result<&HelperImage, String>, allow_emulated: bool) -> NodeIsolation`, `[containers] allow_emulated_isolation: bool`
- [ ] 시험: KVM 없음 / 이미지 없음 / manifest에 `box` 없음 / 해시 다름마다 까닭, `allow_emulated`면 `ready`이고 `emulated: true`
- [ ] 시험(배치): `vm`은 `isolation.ready`만, `shared`는 `ready`만 본다. 강화 VM과 `vm` 컨테이너는 한 노드에 놓인다
- [ ] 보안 점검 `container-isolation-emulated`(경고), 구현, 커밋

### Task 6: QEMU로 켜기
**Files:** `crates/orbivisor-types/src/runtime.rs`(`VmRuntimeSpec.kernel_boot: bool`), `crates/orbivisor-qemu/src/cmdline.rs`, `crates/orbivisor-driver/src/{qemu,split,mock}.rs`, `crates/orbivisor-reconciler/src/resolve.rs`
**Produces:** `HostProfile.box_image: Option<BoxImage { kernel, initrd }>`; `kernel_boot`일 때 명령줄에 `-kernel`·`-initrd`·`-append "console=<tty> quiet panic=-1 net.ifnames=0 opl.box=1"`, 직렬 포트 소켓 `serial.sock`, balloon
- 펌웨어(pflash·`-bios`), `-vnc`, 화면·USB 장치, `cidata.iso`, 직렬 기록 파일은 없다. `split.rs`의 `start`와 `start_incoming`은 `shares_kernel`일 때만 `containers`로 보낸다.
- [ ] 시험: 두 아키텍처의 명령줄에 위의 것이 있고 없음, 일반 VM의 명령줄은 바이트까지 그대로
- [ ] 시험: 이미지 해시가 틀리면 `StartFailed`, UEFI 변수 파일이 생기지 않음, 드라이버를 새로 만들어도 다시 붙음
- [ ] 실물(맥 HVF 데몬): 켜기, 정상 종료, 안에서 재부팅, 강제 종료, 데몬 재시작 중 생존, 커밋

### Task 7: 콘솔
**Files:** Create `crates/orbivisor-driver/src/qemu/serial_console.rs`; Modify `container/console.rs`(`Console`을 드라이버 안에서 함께 씀), `qemu.rs`(`console_endpoint`)
**Produces:** `serial_console::attach(serial: &Path, listen: &Path) -> io::Result<JoinHandle<()>>` — QEMU의 직렬 소켓 하나를 `Console`로 여럿에게 나눈다. `Input::Size`는 버린다.
- [ ] 시험: 두 붙은 쪽이 같은 출력을 봄, 크기 틀의 바이트가 직렬 쪽에 나오지 않음, 직렬 소켓이 끊기면 다시 붙음, 읽지 않는 쪽이 있어도 QEMU 쪽이 막히지 않음
- [ ] 구현, 커밋

## 176-4 저장과 이동

### Task 8: 만들기·복제·복원·백업, 기능 알리기
**Files:** `crates/orbivisor-api/src/tasks/{container,clone,backup,backup_store,agent_inject}.rs`, `crates/orbivisor-types/src/node.rs`, `crates/orbivisord/tests/upgrade.rs`
- `inject`에서 도우미를 띄우는 부분을 `with_writable_helper(ctx, id, disks, work)`로 빼 `Personalise`와 함께 쓴다. 만들기는 지금 길로 풀고 볼륨을 `guest-rootfs`로 적는다.
- [ ] 시험: 만든 볼륨의 종류, 복제·복원이 `build_rootfs`를 부르지 않고 도우미를 부름, 도우미가 실패하면 새 컨테이너와 볼륨이 남지 않음
- [ ] 시험: 켜진 채 백업이 dir 풀에서도 플리싱으로 됨, 다른 클러스터의 `vm` 백업은 받고 `shared`는 409
- [ ] `ALL_FEATURES`에 `CONTAINER_VM`, 섞인 판 시험(직전 main의 실제 데몬), 커밋

### Task 9: 라이브 마이그레이션
**Files:** `crates/orbivisor-api/src/{scheduler,containers}.rs`, `tasks/migrate.rs`(지금 자리를 따름)
- `cold_only(vm)`은 `shares_kernel`일 때만 `container`. 대상 노드의 `isolation.image`가 원본과 다르면 후보에서 빠진다(까닭 `container_image_differs`에 두 판).
- [ ] 시험: 판이 같으면 옮겨짐, 다르면 409와 까닭, 비우기는 콜드로 바꿈
- [ ] 실물(QEMU 두 개, 맥 HVF): 켜진 채 옮긴 뒤 안의 카운터가 이어지고 재부팅도 됨, 커밋

## 176-5 보이는 것과 마무리

### Task 10: 화면, CLI, 안내서
**Files:** `web/src/vmBuilder/ContainerCreate.tsx`, `web/src/vms/{ContainerConsole,VmListPage}.tsx`, `web/src/vms/form/GeneralSection.tsx`, `web/src/vms/detail/{OverviewTab,VmHeader}.tsx`, `web/src/vms/actions.ts`, 노드 상세, `crates/orbivisorctl/src/cli.rs`, `docs/guide/containers.md`
- 기본값: 준비된 노드가 있으면 `강한 격리`. 80×24 고정 콘솔과 SSH 안내. CLI `--isolation vm|shared`(없으면 화면과 같은 규칙).
- [ ] 시험: 기본값 두 경우, `vm`이면 nesting 칸이 없음, 격리 올리기는 있고 내리기는 없음, 백업 시점 안내, CLI 본문
- [ ] 웹 전체 단계(부분별로 동시에), 커밋

### Task 11: 보안 검토와 전체 시험
- [ ] 새 검토자 한 번(Review Focus 다섯 줄을 줌), 고침, 두 노드 전체 시험과 웹 단계를 함께

### Task 12: 배포와 실물
- 실험실 노드에는 KVM이 없다. `allow_emulated_isolation`은 시험 동안만 켜고 끝나면 끈다.
- [ ] 새 판 배포(도우미 이미지도 함께: `deploy.sh`가 빠뜨린다), 만들기 → 콘솔 → 안에서 컨테이너 실행 → 백업·복원·복제 → 콜드·라이브 이동 → 노드의 `/proc/mounts`에 이 볼륨이 없음
- [ ] 끈 뒤 두 노드가 준비되지 않음을 알리고 만들기가 409, 치우기, main 빨리 감기 푸시, 보고
