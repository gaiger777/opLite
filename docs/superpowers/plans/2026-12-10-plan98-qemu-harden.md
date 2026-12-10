<!-- 상태: 구현 중(가지 feat/plan98-qemu-harden) -->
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
- [ ] QEMU가 디스크·tap·ISO를 경로로 열지 않는다 — 98-2~98-4
- [ ] QEMU가 root가 아니고, 넘기지 않은 파일을 못 연다 — 98-5
- [ ] SELinux 노드에서 VM끼리 라벨이 다르다 — 98-6
- [ ] fmt·clippy·전체 Rust·웹·svc01 일반 시험·탐침 `linux-kvm`·main CI·실험실 배포

## 실행 후 기록
### 98-1 (2026-12-10)
- 실험실 QEMU 10.1: `-sandbox on`만은 `-daemonize`와 됨, `spawn=deny`·`elevateprivileges=deny`를 더하면 조용히 종료 코드 1
  (daemonize의 fork·setsid). → 드라이버가 새 세션으로 띄움. `prealloc-threads`는 `resourcecontrol=deny`와 됨(예외 없음).
- 실험실 `qemu_driver` 넷(디스크 떼기 5초·펌웨어 60초)은 main에서도 똑같이 실패 — aarch64 TCG 시간 한도, 98-1과 무관.
