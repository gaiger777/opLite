<!-- 상태: 완료(2026-12-16) -->
# Orbivisor 계획 109: 실험실 장애 주입 — 실제 노드의 전원 끊김·망 끊김·디스크 오류

**Goal:** 실제 노드(svc01·svc02)에 전원 끊김(sysrq `b`)·망 끊김(nft)·디스크 오류(dm `error`)를 자동으로 넣고, 확인된 쓰기 보존·새 리더·HA
복구·자기 펜싱·두 벌 없음·경보·따라잡기·분명한 실패를 단언해 숫자로 남긴다. 찾은 결함은 고친다.

**설계:** `docs/superpowers/specs/2026-12-16-lab-fault-injection-design.md`(§ 번호는 이 문서). 주인 요청 2026-12-16(외부 일정 "[2차] 신뢰성
검증 체계" 1일차).

**Architecture:** 클러스터 밖 제어 호스트에서 도는 `scripts/fault-lab.py`(python3 표준 라이브러리) — 노드마다 따로 ssh(root 명령·QEMU 표본)와
HTTPS API. 위트니스는 실험실 svc01 위의 따로 도는 orbivisord(`cluster_listen` 8017). 고침은 Rust(driver·reconciler).

## 단계

| 단계 | 내용 | 시험 |
|---|---|---|
| 109-1 | 설계·`scripts/fault-lab.py`(결함 셋·단언·JSON 보고·트랩 정리·`--evacuate`) | `python3 -m py_compile`, 실험실 준비 단계(과반수·펜싱·남의 VM 검사) |
| 109-2 | 실험실 실행에서 찾은 결함 고침(설계 §4 — 실행 중 디스크 I/O 오류가 orbivisord에 보이지 않음이 확인되면) | 드라이버·재조정기 단위 시험, 실험실 다시 실행 |
| 109-3 | 실험실 결함마다 두 회차, `docs/reliability.md` "실험실 장애 주입" 절·최근 결과, `docs/guide/development.md` 명령, `docs/index.md` 줄 | 보고 JSON |

## 실행 기록

- **실험실 꾸밈.** 노드 둘(투표 멤버 둘) — Mac에 위트니스를 두려 했으나 macOS 로컬 네트워크 권한이 서명 없는 바이너리의 LAN 접속을
  막아(ssh만 됨) svc01 위에 따로 도는 위트니스(systemd 임시 유닛, `cluster_listen` 8017)를 두고 결함은 svc02에만 넣었다. 끝나고 탈퇴·지움.
  터널은 노드 하나가 죽어도 다른 노드에 닿게 노드마다 따로(launchd `com.mskim.opl.tunnel1`·`tunnel2`).
- **찾은 결함 1 — HA가 sanlock 노드에서 안 됨.** 첫 HA VM이 "cannot open the watchdog device: Device or resource busy"로 `starting`에 머묾.
  `wdmd`(sanlock, 공유 LVM 풀 `labsan`)가 softdog를 쥐고 있었다. libwdmd(dlopen)로 wdmd 클라이언트가 되게 고침(`orbivisor-reconciler/src/wdmd.rs`,
  `orbivisord` `HaSection::resolve_wdmd`·`node_ha`) — 노드 기록 `recover_after_secs` 92초, "watchdog armed", 노드 재시작 없음 확인.
- **찾은 결함 2 — 실행 중 디스크 EIO가 보이지 않음.** 고치기 전 실행: D2 실패(`last_error` 없음, VM `running`). `BLOCK_IO_ERROR`를 모니터가
  세고 `Hypervisor::io_errors` → 재조정기 상태 글로 고침. 고친 뒤 D2 22~28초.
- **시험 쪽 고침(실험실에서 배움).** 게스트 쓰기는 flush가 있어야 오류가 보인다(QEMU writeback 캐시) — busybox `dd conv=fsync`, cloud-init의
  bootcmd·runcmd에서 띄운 뒤 프로세스는 정리되므로 OpenRC `local.d` 스크립트로. dm 통계는 표를 바꾸면 멈춰 커널 오류 줄로 봄. XFS는 로그
  오류로 내려가므로 D5는 운영자 복구(끄기·다시 마운트·켜기). sysrq는 ssh가 끊겨도 돌게 `systemd-run`. 실험실 노드는 16초면 다시 떠서
  홀수 전원 회차는 orbivisord를 180초 붙잡음. QEMU 표본의 `pgrep -f`가 자기 셸을 세던 것(`uui[d]`). 그룹 목록이 한 번에 다 오지 않아
  정리가 첫 쪽만 지우던 것(실험실에 남은 1215개는 손으로 지움).
- **결과**(2026-12-16, 모두 통과): 전원 2회차(붙잡음 — HA 96.9초, 곧 돌아옴 — 제자리 20.4초), 망 2회차(자기 펜싱 12초, HA 92초, 소수 쪽
  503 10초·적용 없음, 따라잡기 5~11초), 디스크 2회차(상태 글 22~28초, 볼륨 Task 0.3~2초에 실패, 운영자 복구 63~68초), 확인된 쓰기 잃은 것
  0, 두 벌 0. 숫자: `docs/reliability.md` "실험실 장애 주입". 보고 JSON은 `~/ai-pjt/opLite-wt/lab/fl-power-net-1216.json`·`fl-disk-1216.json`.
- **기존 간헐 실패(이 계획과 무관).** `orbivisor-reconciler` `tests/numa.rs` `hugepages_are_limited_by_the_real_free_pages`가 origin/main
  42955a27에서도 이 Mac에서 세 번 중 두 번 실패(10초 기다림 넘김).

## 완료 기준
- [x] 109-1 스크립트
- [x] 109-2 찾은 결함 고침(wdmd watchdog, 실행 중 디스크 I/O 오류)
- [x] 109-3 실험실 두 회차·문서
- [ ] main 합침·CI
