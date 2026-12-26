# 계획 175 — 시스템 컨테이너(LXC 방식)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** systemd가 도는 권한 없는 리눅스 컨테이너를 VM과 같은 화면·권한·배치·백업으로 만들고 돌린다.

**Architecture:** `VmSpec.container`가 있는 VM을 `Hypervisor`의 새 구현 `ContainerHypervisor`가 `crun`으로 돌린다. 데몬은 `SplitHypervisor`로 VM id에 따라 QEMU와 컨테이너
구현에 나눠 보낸다. 컨테이너마다 systemd 서비스 하나와 그 주 프로세스인 지킴이(`orbivisord --container-monitor`)가 있다.

**Tech Stack:** Rust, `crun` 1.31, SELinux CIL, nftables, OVN, React, `@xterm/xterm`

**Spec:** [설계](../specs/2026-12-26-plan175-containers-design.md)

## Global Constraints

- 모든 노드가 기능 `containers`를 알릴 때만 만들 수 있다(409 `cluster_upgrading`). 새 칸은 없으면 쓰지 않아, 컨테이너가 없는 클러스터의 저장 형식은 그대로다. Task 9 전에는 노드가 이 기능을 알리지 않는다.
- 권한 있는 컨테이너는 없다. UID 범위는 컨테이너마다 65536개이고 겹치지 않는다. SELinux 범주도 컨테이너마다 다르다.
- 노드 커널은 Orbivisor가 만든 파일 시스템만 마운트한다: `Rootfs` 볼륨은 raw만, 올리기·VM에 붙이기·VM 백업에서 복원 불가.
- 컨테이너 루트에 쓰는 일은 모두 이름공간 안의 권한 없는 도우미가 한다. 데몬(root)은 그 안의 경로를 열지 않는다.
- 실험 스크립트는 `opLite-wt/lab/ct-spike`. 실물 시험은 버리는 VM에서 먼저 한다. GitHub CI를 시작하지 않는다. 노드에서 `JOBS=1`. `git commit -a` 금지.
- Task마다 실패하는 시험 먼저, `cargo clippy`, 커밋. Linux 전용 코드가 든 Task는 `deploy/p176/chk.sh` 꼴의 컨테이너 컴파일도 한다.
- 화면 글은 `ko`·`en` 둘 다. 사용자에게 보이는 이름은 "컨테이너".

## Review Focus

1. 만들기 도중 데몬이 죽음: 반쯤 푼 루트로 켜지지 않고, 다시 만들거나 지울 수 있다. → Task 6
2. 데몬이 다시 뜰 때 컨테이너가 이미 끝나 있음: 까닭(스스로 끔·죽음)이 남아 HA가 스스로 끈 것을 되살리지 않는다. → Task 5
3. 노드를 끔: 컨테이너가 90초 매달리지 않고 정상 종료된다. → Task 5
4. 실행 파일 감시를 이미 켠 노드에서 켬: 켜지지 않고 까닭과 할 일(노드 다시 켜기)이 보인다. → Task 4
5. 컨테이너가 못 하는 작업을 일괄 동작(노드 비우기, 일괄 이동)에 섞음: 나머지는 진행되고 컨테이너는 콜드 이동으로 바뀌거나 까닭과 함께 빠진다. → Task 11

## 175-1 자원과 관문

### Task 1: 풀지 못하는 봉인 키 다시 받기 (172의 남은 것)
**Files:** `crates/orbivisor-api/src/key_ring.rs`(`sync_once`), 시험은 `crates/orbivisor-api/tests/two_nodes.rs`
- TPM을 잃은 노드의 `.cred` 가운데 아무도 쓰지 않는 키도 다른 노드에게 받는다. 받지 못하면 그대로 둔다(지우지 않음).
- [ ] 시험 `a_sealed_key_nobody_uses_is_fetched_again`: 두 노드가 키를 갖고 한쪽 파일을 풀 수 없는 `.cred`로 바꾼 뒤 `sync_once` → `.key`가 다시 있고 `.cred`는 없다
- [ ] `sync_once`에서 `sealed()` 가운데 `get`이 None인 id마다 `kek(state, &id)`를 부름, 커밋

### Task 2: 자원, 충돌, 기능 이름
**Files:** `crates/orbivisor-types/src/{container.rs(새), vm.rs, storage.rs, node.rs, authz.rs, runtime.rs}`
**Produces:**
- `ContainerSpec { nesting: bool }`, `VmSpec.container: Option<ContainerSpec>`, `VmSpec::container_conflicts(&self) -> Vec<&'static str>`
- `VolumeContent::Rootfs`, `node::CONTAINERS = "containers"`, `Privilege::VmContainer = "vm.container"`(기본 역할은 관리자만)
- `NodeStatus.containers: Option<NodeContainers { ready: bool, reason: Option<String>, lxcfs: bool }>`
- `VmRuntimeSpec.container: Option<RuntimeContainer { nesting: bool, uid_base: u32 }>`
- [ ] 시험: 충돌 칸(`tpm`, `secure_boot`, `cdroms`, `gpus`, `hugepages`, `max_memory_mib`, `max_vcpus`, `confidential`, `hardened`, `encryption`, `guest_agent`, `cloud_init`, `disks`(루트 말고 더 있음))마다 하나만 바꾼 스펙 → 그 이름만 나옴
- [ ] 시험: `container`가 없는 스펙의 JSON이 앞과 바이트까지 같음, `data_format` 지문 갱신
- [ ] 구현, 커밋

### Task 3: API 거절과 작업 표
**Files:** `crates/orbivisor-api/src/vms.rs`(`check_container`), `crates/orbivisor-types/src/container.rs`, `crates/orbivisor-api/src/volumes.rs`
**Produces:** `fn container_allows(op: &TaskOp) -> bool` — `match`에 `_`를 쓰지 않는다. VM 작업이 아닌 종류는 참.
- 거짓: 메모리 스냅샷, `VmMigrate`(라이브), `BackupLiveRestore`, `FileRestoreToGuest`, `VmTemplateTools`, `VmFirmwareReset`, `VmEncrypt`·`VmDecrypt`, `VmGuestAgentUpdate`, `VmReplicate`, `VmExport`, `VmFleetMigrate`·`VmFleetMove`, 켜진 채 `VolumeMove`
- [ ] 시험: 400 `container_conflicts`(`details.conflicts`), 403(`vm.container` 없음), 409 `cluster_upgrading`(옛 노드 하나), 409 `container_unsupported`(위 작업마다), 만든 뒤 `container`를 더하거나 뺌 → 400 `container_immutable`
- [ ] 시험: `Rootfs` 볼륨 올리기·VM에 붙이기·qcow2 → 400 `rootfs_volume`, 컨테이너에 `Disk` 볼륨 → 400 `rootfs_volume`
- [ ] 구현, 커밋

## 175-2 실행

### Task 4: 노드 준비 확인과 정책
**Files:** `crates/orbivisor-driver/src/container/probe.rs`, `crates/orbivisord/src/exec_watch.rs`, `packaging/deb/selinux/orbivisor.cil`, `packaging/rpm/orbivisor.spec`, `packaging/deb/control.in`
**Produces:** `probe(env: &ProbeEnv) -> NodeContainers`
- `ready`가 거짓인 까닭: `crun` 없음(1.8 아래 포함), cgroup v2 아님, `max_user_namespaces` 0, 강화 노드, 감시 규칙의 첫 줄이 `dont_measure obj_type=container_file_t`가 아님("restart this node").
- `RULES` 맨 앞에 그 줄을 더한다. 이미 옛 규칙이 든 커널에는 덧붙이지 않고 감시는 그대로 이어 간다(`ours` 판정이 옛 규칙과 새 규칙을 모두 받음).
- CIL: 도메인 `orbivisor_container_t`(`container_init_t`와 같은 속성 + 설계 5절의 허용 셋). `container-selinux`는 `Recommends`, `crun`도 `Recommends`.
- [ ] 시험: 까닭마다 가짜 `/proc`·`/sys` 하나, 옛 규칙 노드에서 감시가 계속되고 컨테이너만 `ready: false`
- [ ] 버리는 VM에서 `semodule -i`와 systemd `running`(실험의 `container_init_t` 대신 새 도메인으로), 커밋

### Task 5: 설정 만들기와 지킴이
**Files:** `crates/orbivisor-driver/src/container/{config.rs, monitor.rs, ids.rs}`, `crates/orbivisord/src/main.rs`(`--container-monitor <id>`)
**Produces:**
- `oci_config(spec: &VmRuntimeSpec, paths: &ContainerPaths, label: &str) -> serde_json::Value`
- `UidRanges::allocate(id: Uuid, used: &BTreeSet<u32>) -> Option<u32>`(1,000,000부터 65536씩, `/etc/subuid`·`/etc/subgid`와 겹치면 건너뜀)
- `enum Ended { Halt, Reboot, Died { signal: Option<i32> } }` → 상태 디렉터리의 `ended.json`
- 지킴이: 하위 거두기(`PR_SET_CHILD_SUBREAPER`) → 자기를 cgroup `mon`으로 → `crun create` → veth 쪽을 netlink로 옮김 → `crun start`. `SIGHUP`이면 다시 띄움, `SIGINT`면 `Halt`, 나머지는 `Died`. `SIGTERM`을 받으면 첫 프로세스에 `SIGRTMIN+3`.
- 콘솔: pty를 쥐고 유닉스 소켓 `console.sock`(0600)으로 내보낸다. 마지막 64KiB를 붙는 쪽에 먼저 보낸다. 읽는 이가 없거나 느려도 컨테이너를 막지 않는다.
- seccomp는 허용 목록(`containers-common`의 기본 목록을 저장소에 고정해 둔다), capability는 실험의 18개. `nesting`이면 `/proc` 가리기만 푼다.
- [ ] 시험: 설정에서 보안 칸 하나씩(사용자 이름공간, seccomp, 라벨, `maskedPaths`, 장치 목록, `noNewPrivileges` 값, UID 표) 빠지면 실패하는 확인 `assert_hardened`
- [ ] 시험: 끝난 신호 셋 → `Ended`, UID 범위 1000개가 겹치지 않고 `524288:65536` 같은 범위를 피함
- [ ] 버리는 VM 시험 `container-it`: 켜기, 재부팅, 스스로 끄기, 강제 종료, 서비스 멈춤이 60초 안에 `Halt`, 데몬이 죽은 동안 끝난 까닭이 남음
- [ ] 커밋

### Task 6: `ContainerHypervisor`와 나눠 보내기
**Files:** `crates/orbivisor-driver/src/container/{mod.rs, rootfs.rs}`, `crates/orbivisor-driver/src/split.rs`, `crates/orbivisord/src/member.rs:684`
**Produces:** `ContainerHypervisor::new(ContainerConfig)`, `SplitHypervisor::new(qemu: Arc<dyn Hypervisor>, containers: Arc<ContainerHypervisor>)`
- `SplitHypervisor`: `start`는 `spec.container`로, 나머지는 id가 컨테이너 상태 디렉터리에 있는지로 고른다. `list`·`subscribe`는 합친다. 트레이트의 기본 구현도 모두 넘긴다.
- 컨테이너가 구현하는 것: `start` `stop` `inspect` `list` `console_endpoint` `pause` `resume`(cgroup freezer) `set_vcpus` `set_memory` `disk_stats` `freeze_guest`(`FIFREEZE`) `add_nic` `remove_nic` `relink_nic` `set_nic_qos` `read_log` `subscribe`. 나머지는 `DriverError::Unsupported`.
- `rootfs.rs`: 마운트(`nodev`, idmap, `context=`)는 노드의 비공개 이름공간에. 볼륨에 완성 표시(Task 7)가 없으면 켜지 않는다.
- [ ] 시험: 나눠 보내기(가짜 둘), 완성 표시 없는 루트 → 오류 `rootfs is not finished`, 두 번 켜기는 한 번과 같음
- [ ] 버리는 VM: 켠 채 데몬 다시 시작 뒤 `list`에 나오고 `stop`이 됨. 커밋

## 175-3 이미지와 만들기

### Task 7: 루트 만들기 도우미
**Files:** `crates/orbivisor-driver/src/container/unpack.rs`, `crates/orbivisord/src/main.rs`(`--container-unpack`)
**Produces:** `build_rootfs(req: RootfsRequest) -> Result<(), DriverError>`; `RootfsRequest { archive, volume, uid_base, hostname, ssh_keys, password_hash, nics }`
- 순서: `mkfs.ext4` → idmap 마운트 → 도우미가 이름공간 안에서 풀기 → `/etc/hostname`·networkd·`authorized_keys`·`fstab` 비우기·cloud-init 끄기 → 내리기 → 완성 표시(ext4 이름표 `opl-rootfs`)
- 막음: `..`·절대 경로·링크를 거친 쓰기·장치 파일, 파일 200만 개, 푼 크기가 볼륨을 넘음. 도우미는 네트워크 없음, seccomp, 시간 한도 10분.
- [ ] 시험: 위의 나쁜 묶음마다 거절되고 밖에 파일이 없음, 도중에 죽으면 이름표가 없음
- [ ] 커밋

### Task 8: 카탈로그와 만들기 흐름
**Files:** `crates/orbivisor-types/src/image_catalog.rs`(`CatalogImage.kind: ImageKind { Disk, Rootfs }`), `crates/orbivisor-api/src/{images.rs, vms.rs, volumes.rs}`, `crates/orbivisor-api/src/tasks`
- 내장 항목: Ubuntu 24.04 `ubuntu-24.04-server-cloudimg-{arm64,amd64}-root.tar.xz`, `Checksum::Sums`(같은 곳의 `SHA256SUMS`)
- [ ] 시험: 만들기 한 번에 받기 → 볼륨 → 풀기 → 켜기, 체크섬이 틀리면 볼륨이 남지 않음, 배치가 `containers.ready`인 노드만 고르고 없으면 409 `container_unavailable`에 노드마다의 까닭
- [ ] 커밋

### Task 9: 기능 알리기
- [ ] 노드가 `CONTAINERS`를 알림. 옛 판과 섞인 두 노드 시험에서 만들기가 409, 저장 형식이 그대로. 커밋

## 175-4 네트워크

### Task 10: veth
**Files:** `crates/orbivisor-driver/src/net.rs`(`Tap.kind: PortKind { Tap, Veth }`, `veth_commands`), `crates/orbivisor-driver/src/container/netlink.rs`
- 호스트 쪽 이름·브리지·VLAN·OVS 칸·tc는 tap과 같은 함수를 쓴다. 청소(`oplx` 등)가 veth도 지운다.
- [ ] 시험: 명령 목록이 tap과 장치 만들기 한 줄만 다름
- [ ] 버리는 VM: 보안 그룹 허용·거절, MAC·IP 위조 버려짐, 속도 제한
- [ ] **OVN 포트 확인은 실험실 배포 뒤 Task 15에서**. 커밋

## 175-5 스냅샷·백업·옮기기·HA

### Task 11: 저장과 이동
**Files:** `crates/orbivisor-api/src/tasks/{snapshot.rs, backup*.rs}`, 노드 비우기·일괄 이동·배치
- 켜진 컨테이너의 시점은 `FIFREEZE`로 얼리고 찍는다(한도 10초, 넘으면 녹이고 `Skipped`). 일관성은 `FileSystem`.
- 옮기기는 꺼서 옮기고 다시 켠다. 노드 비우기와 최적 배치는 컨테이너를 콜드로 다룬다.
- [ ] 시험: 얼린 뒤 오류가 나도 녹음, 노드 비우기에 VM과 섞어 모두 옮겨짐, HA가 `Died`는 되살리고 `Halt`는 되살리지 않음, 컨테이너 백업이 VM으로 복원되지 않음
- [ ] 커밋

## 175-6 화면과 CLI

### Task 12: 콘솔
**Files:** `crates/orbivisor-api/src/console.rs`(소켓만 다름, 크기 바꾸기 메시지), `web/src/vms`(xterm)
- [ ] 시험: 권한을 거두면 끊김(지금 시험을 컨테이너로도), 다른 노드의 컨테이너, 크기 바꾸기 값 상한 1000×1000. 커밋

### Task 13: 만들기·목록·상세·CLI
**Files:** `web/src/{composer,vms}`, `crates/orbivisorctl`
- 설계 6절의 글 그대로: "노드의 커널을 함께 씁니다. 믿지 못하는 사용자나 프로그램에는 VM을 쓰세요."
- 만들기 화면의 첫 칸 `VM`·`컨테이너`, 목록의 표시, 되지 않는 탭·동작은 까닭과 함께 흐리게. CLI `orbivisorctl vm create --container --image <이름>`.
- 보안 점검에 컨테이너가 도는 노드와 `nesting` 컨테이너, 호스트 신뢰 화면에 "컨테이너 안의 프로그램은 감시하지 않습니다".
- [ ] 시험: vitest(권한 없으면 고르지 못함, 충돌 칸이 숨음), CLI, 커밋

## 175-7 끝내기

### Task 14: 보안 검토와 전체 시험
- [ ] 새 검토자가 설계 7절의 막음마다 코드와 시험을 짝지음. 고침
- [ ] 두 노드 전체 시험, 맥에서 `web`, Linux 컴파일. 안내서 `docs/guide/containers.md`와 `docs/index.md`
### Task 15: 배포와 실물
- [ ] main 합치기, 새 판 배포. **두 노드의 감시 규칙을 바꾸려면 노드를 다시 켜야 하므로 사용자에게 먼저 묻는다**
- [ ] 실험실: 만들기~지우기, OVN 네트워크와 보안 그룹, 백업·복원, svc01 → svc02 옮기기, 데몬 재시작. 보고
