# 실험실 장애 주입 — 실제 노드의 전원 끊김·망 끊김·디스크 오류 (설계)

주인 요청 2026-12-16(외부 일정 "[2차] Orbivisor 고도화 - 신뢰성 검증 체계" 1일차: "장애 주입 시험을 자동화합니다(노드 전원 끄기, 네트워크 단절,
디스크 장애)"). 계획 79의 `chaos-it`는 한 기계 안의 orbivisord 프로세스들에 흉내 낸 결함(SIGKILL·시험 고리로 통신 버리기·가짜 qemu-img)을
넣는다. 이 계획은 **실제 노드**(커널·systemd·watchdog·QEMU·nftables·블록 장치)에 결함을 넣고 같은 질문 — 확인된 것을 잃지 않는가, 분명하게
실패하는가, HA가 제때 옮기는가, 돌아오면 따라잡는가 — 에 숫자로 답한다.

## 1. 지금 있는 것(조사 2026-12-16)

- 실험실: svc01·svc02(Rocky 10.3 aarch64, KVM 없음 → TCG, 4 vCPU·8 GB, softdog watchdog — `soft_noboot` 아님, 즉 진짜 재부팅),
  클러스터 `lab` 투표 멤버 둘(위트니스 없음). `[ha]`를 적지 않아 `fast` 프로필·watchdog 펜싱(`fence_after` 10초, `recover_after` 22초).
  전원 끄기 펜싱 장치(BMC) 없음. svc01에 iSCSI 대상(공유 LVM 풀 `labsan`)과 주인의 `test-vm`, svc02에 `san-vm`(공유 LVM).
- 노드는 다른 하이퍼바이저 위의 VM이라 꺼지면 다시 켤 수단이 없다 — `poweroff` 금지. 커널 sysrq `b`(sync 없는 즉시 재설정)는 전원을
  뽑은 것과 같은 효과(페이지 캐시·진행 중 쓰기 버림)이고 기계는 저절로 다시 부팅한다.
- 디스크 오류: QEMU 기본 `werror=enospc`·`rerror=report` — ENOSPC만 VM을 멈추고(계획 91이 `io-error`의 "ran out of space" 글을 냄),
  그 밖의 EIO는 게스트에 오류로 돌려줄 뿐 orbivisord는 모른다(QMP `BLOCK_IO_ERROR`를 듣지 않음 — `monitor()`는 SHUTDOWN·RESET·STOP·RESUME만).
  이것이 이번 시험이 확인할 첫 가설이다.
- 경보: 기본 규칙 `default-node-offline`(60초), `default-vm-failed`. `GET /alerts`가 울리는 경보를 준다.

## 2. 고른 것

- **실행 위치: 클러스터 밖 제어 호스트(채택).** 결함을 넣는 노드에서 돌면 그 노드와 함께 죽는다. `scripts/fault-lab.py`(python3 표준
  라이브러리만)를 운영자 기계(이 Mac)에서 돌리고, 노드마다 **따로** ssh(노드 하나가 죽어도 다른 노드에 닿게 — 실험실은 노드마다 터널)와
  API(노드마다 HTTPS, API 토큰)를 쓴다. 대안 Rust 시험(`#[ignore]`)은 ssh·sudo·실험실 주소를 시험 코드에 넣어야 해서 버림.
- **위트니스.** 노드 둘은 한 노드만 잃어도 과반수를 잃어 HA가 아예 돌 수 없다(정직한 기대값: "아무것도 바꾸지 못한다"). 이번 시험은 세 번째
  투표 멤버가 있어야 뜻이 있다. 실험실에는 셋째 기계가 없고 Mac은 macOS 로컬 네트워크 권한이 서명 없는 바이너리의 LAN 접속을 막아(ssh만 됨)
  위트니스를 둘 수 없었다 — **svc01 위에 따로 도는 위트니스**(`orbivisord witness = true`, `cluster_listen 0.0.0.0:8017`, 데이터
  `/var/lib/orbivisor-witness`, systemd 임시 유닛)를 둔다. 위트니스는 svc01과 장애 영역을 함께 쓰므로 **결함은 svc02에만** 넣는다(svc01은
  iSCSI 대상·주인의 VM·터널이 있어 어차피 넣지 않는다). 스크립트는 시작할 때 "대상이 아닌 투표 멤버가 과반수인가"를 확인하고 아니면 멈춘다.
- **대상 노드의 남의 VM.** 대상에 시험이 만들지 않은 VM이 있으면 멈춘다. `--evacuate`면 시작 전에 다른 노드로 라이브 마이그레이션하고 끝에
  원래 노드로 되돌린다(실험실 `san-vm` — 공유 LVM이라 디스크 복사 없음).
- **시험이 만드는 것(접두 `fl-<실행>`)**: HA VM 하나(디스크 없음, 256 MiB — 펌웨어에서 멈춰도 `running`), HA 아닌 VM 하나(같은 꼴, 기록만),
  디스크 시험 VM 하나(부팅 디스크는 `local` 풀, 데이터 디스크는 결함 풀), 결함 풀(dir), 쓰기 표지 그룹(`/groups` — 값싼 Raft 쓰기, `chaos-it`와
  같음), 노드의 nft 표 `inet orbivisor_fault`, dm 장치 `orbivisor-fault`·루프 파일. 끝나거나 멈추면(트랩) 모두 지운다.

## 3. 결함과 기대(단언)

모든 결함 동안 쓰기 일꾼이 살아 있는 노드의 API로 그룹을 20 ms 간격으로 만든다(5초 한도). 201을 받은 이름이 "확인된 쓰기"다.

### 3.1 전원 끊김(`power`)

넣기: 대상에서 `echo b > /proc/sysrq-trigger`(sync 없음, `echo 1 > /proc/sys/kernel/sysrq` 먼저, ssh가 끊겨도 돌게 `systemd-run`으로).
실험실 노드는 약 16초 만에 다시 떠서 `recover_after`(92초, §4.1)보다 빨리 돌아온다 — 그래서 **홀수 회차는 재부팅 뒤 orbivisord를
`--power-down-secs`(기본 180초) 동안 띄우지 않는다**(`/etc/systemd/system/orbivisord.service.d/fl-hold.conf`의 `ConditionPathExists=!`
표시 파일 — sysrq 앞에 `sync`, 끝나거나 멈추면 지운다). 오래 꺼진 노드(HA가 옮김)와 곧 돌아온 노드(HA VM이 제자리에서 다시 켜짐)를
모두 잰다. 기대:

| 번호 | 단언 | 한도 |
|---|---|---|
| P1 | 확인된 쓰기를 잃지 않음 — 살아 있는 노드와, 돌아온 대상 둘 다에서 모두 보임 | 0 |
| P2 | 대상이 리더였으면 남은 쪽이 새 리더를 뽑음(`GET /cluster` leader) | 30초 |
| P3 | 붙잡은 회차: HA VM이 다른 노드에서 `running` / 곧 돌아온 회차: 돌아온 뒤 HA VM이 (어느 노드든) 다시 `running` | `recover_after` + 60초 / 120초 |
| P4 | `node_offline` 경보가 울림(규칙의 `for_secs` 뒤), 대상이 돌아온 뒤 풀림 — 꺼진 시간이 `for_secs`+15초보다 짧으면 건너뜀 | `for_secs`+30초 / 돌아온 뒤 90초 |
| P5 | 대상이 다시 온라인(재부팅·orbivisord 시작·합류) | 600초 |
| P6 | 돌아온 대상에 HA VM의 QEMU가 없음(두 벌 없음) — 1초마다 두 노드의 QEMU를 셈 | 0 |
| 기록 | HA 아닌 VM의 돌아온 뒤 상태(`phase`·노드·`last_error`) — 기대를 단정하지 않고 적는다 | |

### 3.2 망 끊김(`net`)

넣기: 대상에 nft 표 `inet orbivisor_fault`(우선순위 −300 input·output, 다른 투표 멤버 주소와 오가는 모든 패킷 버림 — 제어 호스트의
ssh·API는 노드마다 터널로 각자 노드에 닿으므로 끊기지 않는다). **먼저** `systemd-run --on-active=<끊는 시간+60>` 으로 표 지우기를 예약한다
(스크립트가 죽어도 풀림). 기본 90초 끊은 뒤 표를 지운다. 기대:

| 번호 | 단언 | 한도 |
|---|---|---|
| N1 | 확인된 쓰기 잃지 않음(다시 이은 뒤 대상 포함) | 0 |
| N2 | 끊긴 동안 대상의 API로 보낸 쓰기는 거절(503)되고 다시 이은 뒤 어느 노드에도 적용되지 않음 | 15초 안 거절 |
| N3 | 대상의 HA VM이 대상에서 꺼짐(자기 펜싱) | `fence_after`+15초 |
| N4 | 그 VM이 다른 노드에서 `running` | `recover_after`+60초 |
| N5 | 어느 순간에도 두 노드에서 함께 돌지 않음(1초 표본) | 0 |
| N6 | `node_offline` 경보가 끊긴 동안 울리고 다시 이은 뒤 풀림 | |
| N7 | 다시 이은 뒤 대상이 따라잡음(대상 API가 확인된 쓰기를 모두 봄), HA VM은 다른 노드에 그대로 | 60초 |

### 3.3 디스크 오류(`disk`)

준비: 대상에 루프 파일(1 GiB) → dm `linear`(`orbivisor-fault`) → XFS → `/var/lib/orbivisor-fault/pool`(SELinux 문맥은 노드의 `local` 풀
디렉터리와 같게) → dir 풀 `fl-<실행>-pool`(노드 대상만). 디스크 시험 VM: 부팅 디스크 = Alpine nocloud cloud-init 이미지(`local` 풀, 풀
가져오기 폴더로), 데이터 디스크 = 결함 풀의 qcow2 256 MiB, cloud-init `runcmd`가 데이터 디스크에 0.2초마다 512바이트 직접 쓰기(`oflag=direct`)를
되풀이한다(`oflag=direct,dsync` — QEMU는 디스크를 writeback 캐시로 여므로 게스트가 flush하지 않는 쓰기의 오류는 호스트 페이지
캐시에 묻혀 아무에게도 보이지 않는다. 실험실에서 dsync 없이 돌린 첫 시도가 그랬다. `bootcmd`라 VM을 다시 켜도 쓴다).
넣기: `dmsetup reload … error` + `resume`(모든 I/O가 EIO), 기본 60초 뒤 `linear`로 되돌림. **XFS는 로그 쓰기 오류로 스스로 내려간다
(shutdown)** — 장치가 돌아와도 그 파일 시스템은 다시 마운트하기 전까지 EIO다. 그래서 D5는 운영자 복구(VM 강제 끄기 → umount·mount(로그
다시 적용) → VM 켜기)를 하고 VM이 오류 글 없이 돌며 게스트가 다시 쓰는지를 본다. 장치 도달은 dm 통계가 아니라(표를 바꾸면 셈이
멈췄다) 커널이 그 dm 장치에 남긴 오류 줄 수로 본다. 기대:

| 번호 | 단언 | 한도 |
|---|---|---|
| D1 | 오류가 실제로 장치에 닿음 — 커널 로그의 `dm-N` 오류 줄이 늘어남 | |
| D2 | VM에 디스크 오류가 보임(`status.last_error`에 디스크·볼륨·풀 이름) | 45초(재조정 30초 주기) |
| D3 | 결함 풀에 볼륨 만들기 → Task가 분명한 오류로 실패(걸려 있지 않음) | 120초 |
| D4 | orbivisord가 살아 있고(API 200) 같은 노드의 다른 VM은 계속 `running`, 디스크 VM도 `running`, 클러스터 쓰기 계속 됨 | |
| D5 | 되돌린 뒤(파일 시스템이 내려갔으면 운영자 복구 뒤) VM이 오류 글 없이 `running`이고 게스트가 데이터 디스크에 다시 씀 | 900초 |

D2는 고치기 전 코드에서 실패했다(§1) — §4로 고쳤다.

## 4. 예상 고침 — 실행 중 디스크 I/O 오류 알리기

QEMU `BLOCK_IO_ERROR`(data: `device`, `node-name`, `operation`, `action`, `nospace`, `reason`)를 `monitor()`가 받아 VM 핸들에 디스크(노드
이름)별 마지막 오류(시각·읽기/쓰기·까닭)를 둔다. `Hypervisor::io_errors(id) -> Vec<DiskIoError{position, operation, reason, age}>`(순번은
`nospace_disks`와 같은 차례), 재조정기는 도는 VM을 볼 때 최근(60초 안) 오류가 있으면 `status.last_error`를 "disk N (volume V) in storage pool P
failed I/O: <reason> (write); the guest sees the errors" 꼴로 쓰고, 60초 동안 새 오류가 없으면 자기가 쓴 그 글만 지운다(다른 글은 건드리지 않음).
경보는 기존 `vm_failed`가 `last_error`를 보는지 확인하고, 아니면 이번에는 상태 글만 둔다(새 경보 조건은 기능 목록·기본 규칙이 따라와 범위 밖).
VM을 멈추지는 않는다(QEMU 기본 그대로 — 게스트가 오류를 처리; Proxmox도 `werror` 기본 `enospc`).

### 4.1 실험실에서 찾은 다른 결함 — sanlock의 wdmd가 watchdog를 쥔 노드에서 HA VM이 켜지지 않음

공유 LVM 풀(`labsan`)을 쓰는 실험실 두 노드는 sanlock의 `wdmd`가 하나뿐인 softdog 장치를 쥐고 있어, orbivisord가 장치를 열면
`EBUSY`였다 — HA VM은 "cannot open the watchdog device: Device or resource busy"로 `starting`에 머물렀다(안내서가 시키는 대로 SAN을
꾸린 모든 노드가 그렇다). 고침: `watchdog_device`가 기본값이고 `/run/wdmd/wdmd.sock`이 있거나 `"wdmd"`로 적으면 `libwdmd`(dlopen)로
wdmd의 클라이언트가 되어 같은 장치를 쓴다(oVirt와 같은 길). 1초마다 `test_live(지금, 지금 + max(watchdog_timeout, 2 × 검사 간격))`,
`refcount_set`, 정상 종료는 `test_live(0, 0)`·`refcount_clear`. 쓰다듬기를 멈추면 기한 뒤 wdmd 장치 제한 시간 안에 재시작되므로
노드가 알리는 `recover_after_secs` = `fence_after + 기한 + fire_timeout + 2`(실험실 10 + 20 + 60 + 2 = 92초). 열 때 wdmd의 시간이
알린 값보다 길어졌으면 받아들이지 않는다. 장치가 바쁘면 오류 글에 무엇을 할지 덧붙인다.

## 5. 보고

`--report out.json`: 실행 정보(대상·리더·멤버·`recover_after`·시작 시각), 결함·회차마다 숫자(ms)와 단언 결과(`pass`/`fail`/`skip` + 까닭),
끝 요약. 단언이 하나라도 `fail`이면 끝 상태 1. 결과를 `docs/reliability.md` "실험실 장애 주입" 절에 적는다.

## 6. 한계

- 위트니스가 svc01에 있어 svc01 결함은 시험하지 않는다(셋째 기계가 생기면 `--target svc01`).
- sysrq `b`는 전원 뽑기와 같지만 노드는 VM이라 디스크 쓰기 캐시는 바깥 하이퍼바이저의 것이다(진짜 디스크의 휘발성 캐시는 시험하지 않음).
- 전원 끄기 펜싱(BMC)이 없어 watchdog 기다림 경로만 잰다. 실험실의 watchdog는 wdmd를 거치므로 복구 기다림이 92초다(장치를 직접
  쓰는 노드는 22초).
- 망 끊기는 대상과 다른 멤버 사이만 끊는다 — iSCSI 대상이 svc01에 있으므로 대상의 공유 LVM 경로도 함께 끊긴다(대상에 잠근 LV가
  없어 sanlock이 노드를 재시작하지는 않았다).
- TCG라 VM 시작 시간이 KVM보다 길다 — HA 시간 한도에 60초 여유를 둔다. x86 KVM 수치는 장비가 오면 다시 잰다.
