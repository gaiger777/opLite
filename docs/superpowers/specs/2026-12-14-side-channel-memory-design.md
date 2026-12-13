# 계획 99 설계: 부채널 막기와 메모리 오버헤드 줄이기

상태: 설계(2026-12-14). 보안 로드맵 2번(부채널)과 계획 99(메모리 오버헤드)를 함께 한다(로드맵 — `../plans/2026-12-04-remaining-work.md`).
주인 지침 "끝까지 추천방식으로 진행" — 물음은 권고안으로 정했다(§9).

## 1. 지금과 목표
- 지금: VM QEMU는 seccomp·권한 없는 사용자·SELinux MCS로 갈린다(계획 98). 그러나
  ① SMT(하이퍼스레딩) 형제 코어에서 서로 다른 VM의 vCPU가 동시에 돌 수 있다(L1TF·MDS 류 부채널),
  ② QEMU 기본 `mem-merge=on`이라 노드에서 KSM을 켜면 VM 사이 같은 페이지가 합쳐진다(쓰기 시간으로 남의 메모리 내용 추측),
  ③ 게스트가 비운 메모리가 노드로 돌아오지 않는다(balloon 없음), TCG 노드는 VM마다 번역 캐시 1 GiB까지 쓴다.
- 목표: 기본값만으로 ①② 막기, ③ 줄이기. 게스트가 보는 장치는 free page reporting 하나만 늘고 섞인 판에서도 이주가 깨지지 않는다.

## 2. core scheduling (부채널 ①)
- Linux 5.14+ `prctl(PR_SCHED_CORE, PR_SCHED_CORE_CREATE, 0, PIDTYPE_TGID, 0)`: 같은 쿠키의 태스크만 한 코어의 SMT 형제에서
  함께 돈다. QEMU를 띄우는 `pre_exec`(fork 뒤 exec 전, `setsid` 옆)에서 부르면 QEMU의 모든 스레드(vCPU·일꾼·vhost 일꾼 —
  6.4+는 QEMU 프로세스 안 스레드)가 그 쿠키를 물려받는다 → **VM마다 다른 쿠키**. 노드의 다른 프로세스(쿠키 없음)와도 갈린다.
- 설정 `[hypervisor] core_scheduling = true`(기본). 노드가 시작할 때 한 번 본다: SMT가 켜졌나(`/sys/devices/system/cpu/smt/active`),
  커널이 하나(`PR_SCHED_CORE_GET`이 `EINVAL`·`ENODEV`가 아님). SMT가 꺼졌으면 할 일이 없다(걸지 않음, 상태 "SMT 없음").
  커널이 못 하면 경고하고 걸지 않고 띄운다(seccomp·MCS와 같은 정책 — VM을 막지 않음).
- `pre_exec` 안에서 실패하면(드문 경우) 무시한다(VM은 뜸) — 상태는 노드 단위로만 보인다.
- 대상: 일반 VM QEMU, 이주 받는 QEMU, 라이브 복원. 파일 복원 도우미·복제 받는 QEMU는 손님 코드를 돌리지 않거나 잠깐이라
  이번 범위 밖. swtpm은 손님 코드가 아니므로 밖.
- 성능: SMT 형제를 같은 VM만 쓰므로 vCPU 1개 VM이 많은 노드는 처리량이 줄 수 있다(문서에 적음). VM 단위 끄기는 두지 않는다
  (VM마다 쿠키라 끌 까닭은 성능뿐 — 요청이 오면 그때).

## 3. KSM (부채널 ②)
- 설정 `[hypervisor] ksm = false`(기본). 거짓이면 모든 VM의 `-machine …,mem-merge=off` → QEMU가 게스트 메모리에
  `MADV_MERGEABLE`을 걸지 않아 노드의 KSM이 켜져 있어도 VM 메모리는 합쳐지지 않는다. 노드의 `/sys/kernel/mm/ksm/run`은
  건드리지 않는다(다른 용도일 수 있음).
- 참이면 `mem-merge=on`이고 opld가 시작할 때 `ksm/run`이 0이면 1로 쓴다(로그). VM 사이 부채널을 받아들이고 메모리를 아끼는
  선택 — 문서·설정 주석에 위험을 적는다.
- 명령줄만 바뀌고 게스트 상태는 같다 → 섞인 판 이주에 문제없음. 이미 돌던 VM은 다시 켤 때 바뀐다.
- 클러스터 설정의 메모리 배율 오류 문구("balloon이나 KSM이 없어")는 §4 뒤 사실에 맞게 고친다(배율 > 1.0은 그대로 위험 확인).

## 4. free page reporting (메모리 ③)
- `-device virtio-balloon-pci,id=balloon0,free-page-reporting=on`(QEMU 5.1+, 게스트 Linux 5.7+): 게스트가 비운 큰 덩어리
  (기본 4 MiB 차수)를 알리면 QEMU가 그 페이지를 노드에 돌려준다(RSS 줄어듦). 풍선을 부풀리는 동작은 쓰지 않는다(크기 명령 없음).
- 장치가 늘어 게스트 ABI가 바뀐다 → 켤 때 정해 `RunningHardware.free_page_reporting`에 적고, `VmRuntimeSpec`도 같은 값을
  쓴다(받는 쪽이 같은 장치를 만든다). 옛 기록(값 없음)은 거짓 → 지금 명령줄과 바이트까지 같다.
- 켜는 조건(모두): 노드 설정 `[hypervisor] free_page_reporting = true`(기본), VM에 GPU 없음(vfio가 모든 메모리를 고정),
  hugepages 없음(돌려줄 수 없음), 그리고 클러스터의 모든 노드가 기능 `free-page-reporting`을 알림(업그레이드 중에는 켜지
  않음 — 새로 켜는 VM부터).
- 이주·HA·복원: 값이 참인 VM은 기능을 알리는 노드로만 간다(배치기 거르기 + 이주 요청 409 `feature_missing`). Windows 게스트는
  balloon 드라이버가 없으면 장치를 무시한다(문제없음).
- 위치: q35·virt 모두 루트 버스(핫플러그 배치가 있으면 그 규칙대로 내장 장치 자리).

## 5. TCG 번역 캐시 (메모리 ③)
- TCG 노드(실험실 aarch64)는 `-machine …,accel=tcg` 대신 `-accel tcg,tb-size=<MiB>`를 쓴다. 설정
  `[hypervisor] tcg_tb_size_mib = 128`(기본, 0이면 QEMU 기본). 이주 상태와 무관 → 섞인 판 문제없음. KVM·HVF는 그대로.
- 파일 복원 도우미도 TCG면 같은 값(작은 VM이라 효과가 큼).

## 6. qcow2 L2 캐시
- QEMU 기본(최대 32 MiB, 600초 뒤 비우기)은 바꾸지 않는다. 디스크마다 `cache-clean-interval=60`만 qcow2 형식 노드에 단다
  (한가한 디스크의 캐시를 1분 뒤 돌려줌). 명령줄만 바뀜.

## 7. 보이기
- 노드 상태 `qemu_isolation`(계획 98)에 더한다: `core_scheduling: on|no_smt|unsupported|off`, `ksm: bool`(VM 메모리 합치기 켬),
  `free_page_reporting: bool`. 옛 노드는 없음.
- 웹 노드 화면의 격리 줄(계획 98-5 자리)에 "코어 스케줄링"·"KSM"·"빈 메모리 돌려주기"를 더한다. VM 개요 하드웨어에는
  balloon 장치 표시(켜진 VM만).
- 문서: `docs/guide/security.md`(없으면 `architecture.md` 격리 절)에 부채널·KSM 위험, `docs/guide/capacity.md`에 메모리 절.

## 8. 시험
- 명령줄 단위: `mem-merge=off` 기본·`ksm=true`면 on, `-accel tcg,tb-size=`, balloon 장치는 `free_page_reporting`일 때만,
  옛 스펙은 바이트까지 같음, `cache-clean-interval`.
- 작업자: 켜는 조건(GPU·hugepages·기능 없는 노드 있음이면 거짓), `RunningHardware`에 기록, 이주 받는 쪽이 같은 값.
- 배치·이주: 기능 없는 노드로 이주 409, 배치기가 거름.
- 노드 상태: SMT·커널 판정(가짜 sysfs·prctl 결과 주입).
- 기능 `free-page-reporting`: types 기능 목록·`FEATURES.last()`, `bootstrap.rs` 목록, `upgrade.rs` 섞인 판 확인 + `MIXED_CHECKED`.
- 실험실(svc01·svc02 aarch64 TCG, SMT 없음): VM RSS 전후(TB 128 MiB, 게스트에서 큰 파일 캐시 비운 뒤 RSS 감소), balloon 장치,
  이주, `mem-merge=off`(`/proc/<pid>/smaps`의 Mergeable 없음 — 실험실 커널이 KSM을 가지면). core scheduling은 SMT 없는
  실험실에서 "no_smt"만 확인, 실제 쿠키는 CI(x86 GitHub 러너는 SMT 있음 — `linux-kvm` 탐침에서 `/proc/<pid>/sched`의
  `core_cookie`)로 본다.

## 9. 정한 것(권고안)
1. 설정 자리: 클러스터 설정이 아니라 노드 `[hypervisor]`(계획 98의 seccomp·MCS와 같은 자리, 노드마다 하드웨어가 다름).
2. core scheduling 기본 켬, VM 단위 끄기 없음.
3. KSM 기본 끔(VM 메모리 합치지 않음), 켜면 노드 KSM도 켬.
4. free page reporting 기본 켬(GPU·hugepages 빼고), 기능 게이트로 섞인 판 보호.
5. 풍선 크기 조절(자동 회수)은 하지 않음 — 오버커밋 배율 > 1.0의 위험 확인은 그대로.
6. TCG 번역 캐시 128 MiB, L2 캐시는 비우기 주기만 60초.

## 10. 단계
- 99-1 명령줄: `mem-merge`·`-accel tcg,tb-size`·`cache-clean-interval`·설정 셋(`ksm`·`tcg_tb_size_mib`·`core_scheduling` 자리).
- 99-2 core scheduling: `pre_exec` prctl, 노드 판정, `qemu_isolation` 상태.
- 99-3 free page reporting: `RunningHardware`·`VmRuntimeSpec` 값, 켜는 조건, 기능 게이트, 배치·이주 거르기, 업그레이드 시험.
- 99-4 웹·문서(노드 격리 줄, VM 하드웨어, 안내서), `pnpm gen:api`.
- 99-5 실험실 확인·기록.
