<!-- 상태: 99-1~99-5 완료(실험실 SMT 없음 — 쿠키 확인은 SMT 있는 CI) -->
# Orbivisor 계획 99: 부채널 막기와 메모리 오버헤드 줄이기

**Goal:** 기본값만으로 SMT 형제 코어의 VM 사이 부채널(core scheduling)과 KSM 합치기 부채널을 막고, 게스트가 비운 메모리를 노드로
돌려받고(free page reporting) TCG 번역 캐시를 줄인다. 섞인 판 이주는 깨지지 않는다.

**설계:** `docs/superpowers/specs/2026-12-14-side-channel-memory-design.md`. 로드맵: `2026-12-04-remaining-work.md` "보안 로드맵" 2번.

## 단계
순서 원칙: 게스트 ABI가 그대로인 명령줄 바꾸기(99-1·99-2)를 먼저, 장치가 느는 free page reporting(99-3)은 기능 게이트와 함께.

| 단계 | 내용 | 시험 |
|---|---|---|
| 99-1 | `[hypervisor] ksm`(기본 끔 → `mem-merge=off`, 켜면 노드 `ksm/run=1`)·`tcg_tb_size_mib`(기본 128 → `-accel tcg,tb-size=`, 도우미도) | cmdline 단위(기본·켬·TCG·KVM·도우미) |
| 99-2 | `[hypervisor] core_scheduling`(기본 켬): 노드 판정(SMT `smt/active`·`PR_SCHED_CORE_GET`), 띄울 때 `pre_exec`에서 `PR_SCHED_CORE_CREATE`(일반·받는 쪽·라이브 복원), 상태 `qemu_isolation.core_scheduling`·`ksm` | 판정 단위(가짜 sysfs·결과 주입), qemu-it 쿠키(SMT 있는 러너) |
| 99-3 | `RunningHardware`·`VmRuntimeSpec.free_page_reporting`, 켜는 조건(노드 설정·GPU·hugepages 없음·클러스터 모든 노드 기능), `virtio-balloon-pci,free-page-reporting=on`, 기능 `free-page-reporting`(모든 노드가 알릴 때만 — 계획 54와 같음), 상태 `qemu_isolation.free_page_reporting` | 작업자(설정·모든 노드·GPU·hugepages)·cmdline, types·bootstrap 기능 목록, upgrade 섞인 판 |
| 99-4 | 웹(노드 격리 아래 줄 — 코어 스케줄링·KSM·빈 메모리 돌려주기), 배율 오류 문구, 안내서(`architecture.md` 격리·`guide/capacity.md` 메모리), `pnpm gen:api` | vitest |
| 99-5 | 실험실 RSS 전후·balloon·이주·`mem-merge`, 기록 | 실험실 |

## 완료 기준
- [x] VM QEMU가 기본으로 `mem-merge=off`, TCG면 `tb-size=128` — 99-1
- [x] SMT 노드에서 VM마다 다른 core scheduling 쿠키 — 99-2(qemu-it 시험, SMT 있는 러너에서만 돎)
- [x] 새로 켠 VM에 free page reporting, 섞인 판에서는 켜지 않음 — 99-3
- [x] 노드 화면에 셋이 보임, 안내서 — 99-4
- [x] fmt·clippy·전체 Rust·웹·main CI·실험실 배포 — 99-5

## 실행 후 기록
### 99-1~99-4 (2026-12-14)
- qcow2 L2 캐시 비우기 주기는 하지 않기로(설계 §6): 이득이 작고 모든 디스크 명령줄·시험이 바뀐다.
- core scheduling 판정은 `PR_SCHED_CORE_GET` 하나로 충분하다 — SMT가 없으면 커널이 `ENODEV`로 거절한다(sysfs를 따로 읽지 않음).
  쿠키는 `pre_exec`(setsid 옆)에서 `PR_SCHED_CORE_CREATE`(스레드 그룹) — `systemd-run --scope`·`runcon`은 exec로 이어지므로 쿠키가 남는다.
- free page reporting은 계획 54 핫플러그 배치처럼 "모든 노드가 기능을 알릴 때만 켬"으로 섞인 판을 지킨다(따로 이주 거르기 없음).
  장치는 TPM·GPU처럼 맨 뒤에 둬 다른 장치의 PCI 주소가 그대로다.
- 처음 main 합치기(47f6d402)에서 CI 여섯 작업이 실패: `qemu-it`·`devserver` 기능 뒤 시험 코드의 구조체 칸을 빠뜨림(로컬은
  `--all-features` 없이 빌드). 339c2d89로 고침. 교훈: 구조체 칸을 더하면 `cargo build --workspace --tests --all-features`.

### 99-5 실험실 (2026-12-14, svc01·svc02 Rocky 10 aarch64 TCG, 커널 6.12)
- 두 노드 `qemu_isolation`: `core_scheduling: no_smt`(SMT 없음 — 예상), `free_page_reporting: true`, 기능 `free-page-reporting`.
- 새 VM `p99-a`(512 MiB, UEFI, alpine ISO): QEMU 10.1이 `-machine virt,mem-merge=off`·`-accel tcg,tb-size=128`·
  `virtio-balloon-pci,id=balloon0,free-page-reporting=on`을 받아 뜸. `status.hardware.free_page_reporting: true`.
- svc01 → svc02 라이브 이주: 받는 쪽도 같은 세 인자로 떠서 이주 끝(RSS 원본 425 MiB → 받는 쪽 301 MiB — 건드린 페이지만 옮겨짐).
- 확인 못 함: 게스트 안에서 돌려주기 효과(alpine 라이브 ISO에 콘솔 접속 없이 virtio_balloon 실림을 볼 길이 없음),
  TCG 캐시 전후 RSS의 같은 조건 비교(옛 판 VM은 오래 돈 것뿐). 시험 VM은 지움.

