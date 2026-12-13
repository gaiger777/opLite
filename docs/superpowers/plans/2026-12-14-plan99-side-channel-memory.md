<!-- 상태: 진행 중 -->
# Orbivisor 계획 99: 부채널 막기와 메모리 오버헤드 줄이기

**Goal:** 기본값만으로 SMT 형제 코어의 VM 사이 부채널(core scheduling)과 KSM 합치기 부채널을 막고, 게스트가 비운 메모리를 노드로
돌려받고(free page reporting) TCG 번역 캐시·qcow2 L2 캐시를 줄인다. 섞인 판 이주는 깨지지 않는다.

**설계:** `docs/superpowers/specs/2026-12-14-side-channel-memory-design.md`. 로드맵: `2026-12-04-remaining-work.md` "보안 로드맵" 2번.

## 단계
순서 원칙: 게스트 ABI가 그대로인 명령줄 바꾸기(99-1·99-2)를 먼저, 장치가 느는 free page reporting(99-3)은 기능 게이트와 함께.

| 단계 | 내용 | 시험 |
|---|---|---|
| 99-1 | `[hypervisor] ksm`(기본 끔 → `mem-merge=off`, 켜면 노드 `ksm/run=1`)·`tcg_tb_size_mib`(기본 128 → `-accel tcg,tb-size=`, 도우미도)·qcow2 `cache-clean-interval=60` | cmdline 단위(기본·켬·TCG·KVM·도우미·qcow2만) |
| 99-2 | `[hypervisor] core_scheduling`(기본 켬): 노드 판정(SMT `smt/active`·`PR_SCHED_CORE_GET`), 띄울 때 `pre_exec`에서 `PR_SCHED_CORE_CREATE`(일반·받는 쪽·라이브 복원), 상태 `qemu_isolation.core_scheduling`·`ksm` | 판정 단위(가짜 sysfs·결과 주입), qemu-it 쿠키(SMT 있는 러너) |
| 99-3 | `RunningHardware`·`VmRuntimeSpec.free_page_reporting`, 켜는 조건(노드 설정·GPU·hugepages 없음·클러스터 모든 노드 기능), `virtio-balloon-pci,free-page-reporting=on`, 기능 `free-page-reporting`, 배치·이주 거르기, 상태 `qemu_isolation.free_page_reporting` | 작업자·배치·이주 409·cmdline, types·bootstrap 기능 목록, upgrade 섞인 판 |
| 99-4 | 웹(노드 격리 줄 셋, VM 하드웨어 balloon), 배율 오류 문구, 안내서(`architecture.md` 격리·`guide/capacity.md` 메모리), `pnpm gen:api` | vitest |
| 99-5 | 실험실 RSS 전후·balloon·이주·`mem-merge`, 기록 | 실험실 |

## 완료 기준
- [ ] VM QEMU가 기본으로 `mem-merge=off`, TCG면 `tb-size=128` — 99-1
- [ ] SMT 노드에서 VM마다 다른 core scheduling 쿠키 — 99-2
- [ ] 새로 켠 VM에 free page reporting, 섞인 판에서는 켜지 않고 기능 없는 노드로 이주하지 않음 — 99-3
- [ ] 노드 화면에 셋이 보임, 안내서 — 99-4
- [ ] fmt·clippy·전체 Rust·웹·main CI·실험실 배포 — 99-5

## 실행 후 기록
