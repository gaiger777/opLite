# 기술 부채 정리 (설계) — 계획 111

로드맵(2026-12-16)의 3번: soak RSS, 간헐 실패, Raft 공동 구성(joint), 경보 무음, steal·디스크 지연 지표, 이주 TLS. 먼저 코드를 읽어
이미 있는 것은 빼고(근거를 남김) 남은 것만 한다.

## 이미 있는 것 — 하지 않음

- **이주 TLS.** 클러스터 안 TCP 이주는 늘 QEMU `tls-creds-x509`(`verify-peer: true`, `{state_dir}/migration-tls`, 클러스터 CA)로
  암호화한다 — `crates/orbivisor-driver/src/qemu.rs` `setup_migration`(TLS를 끄는 것은 유닉스 소켓 통로뿐이고 그 통로는 HTTPS
  Upgrade 위다 — `docs/guide/fleet.md` 99행), 시험 `qemu.rs`의 `tls-creds`·`tls-hostname` 단언, `orbivisor-qemu` `add_tls_creds`.
  사용자를 내린 QEMU·SELinux 범주(계획 98)에서도 복사본을 준다(`tls_dir`). 남은 일 없음.
- **soak RSS의 원인.** `docs/reliability.md` "답(12-12)": glibc arena — `limit_malloc_arenas`(arena 2), 계량 장부 캐시 상한. 원인 찾기는
  끝났다. 남은 것은 **결과 숫자**(배포 서버 수 시간 "아직 돌리지 않음", 고친 판의 실험실 12시간 다시 돌리기)와 문서의 옛 문장
  ("원인은 아직 모른다", 문턱 280)뿐이다 → 111-5.
- **joint 마무리.** `voters.rs` `finish_joint`가 끊긴 두 단계 변경의 joint를 uniform으로 마무리한다. 남은 것은 리더를 **영영** 잃은
  경우다 → 111-4.

## 111-1 간헐 실패의 원인 없애기

- `failed_start_fails_the_task`: reconciler `write_power_off`가 spec.power(stopped)를 먼저, status(오류)를 나중에 써서 그 사이를 읽은
  시작 Task가 까닭 없는 "VM was stopped"가 됐다(계획 79-2는 Task가 5초 더 기다리는 우회). **차례를 바꾼다: status(오류·phase)를 먼저,
  spec.power를 나중에.** 그러면 spec이 stopped로 보이는 순간 오류는 이미 있다. 사이 상태(spec running + phase failed)는 이미 있는
  상태다(되풀이 실패 뒤 물러남 중). Task의 5초 기다림은 "사용자가 켜는 중에 끔"을 가리는 데 남긴다.
  시험: reconciler 시험에서 VM의 모든 바뀜을 지켜(watch) "spec.power = stopped인데 last_error 없음"인 판이 한 번도 없음을 단언.
  **결과: 되돌림.** 오류를 본 사용자가 곧바로 다시 켜면 뒤따른 spec 쓰기가 그 켜기를 지웠다(numa 시험이 세 번에 두 번 실패). 바른 고침은
  spec·status를 한 Raft 명령으로 쓰는 것이고 이번에는 하지 않는다(5초 기다림 우회 유지).
- 웹 시간 시험(ClusterMapScene.perf, MapScene.dom 30노드 시간, routes.test)이 병렬 부하에서 깨진다: 시간 문턱을 부하에 따라 늘리지
  않고, 시간 단언을 `PERF=1`일 때만 엄격하게(아니면 넉넉한 상한) 하는 식으로 원인(공유 CPU)에 맞춘다 — 각 시험을 읽고 정한다.

## 111-2 경보 무음(silence)

Alertmanager의 silence와 같은 것. 유지보수 모드(노드)는 이미 그 노드의 평가를 끈다 — 무음은 **규칙·대상을 골라 정한 시간 동안
알림만 보내지 않는다**(경보는 화면에 그대로, "무음" 표시).

- 리소스 `AlertSilence`(Raft, 이름 있음): `rules`(규칙 이름, 비면 모두), `subject_kind`(없으면 모두), `subjects`(대상 이름, 비면 모두),
  `nodes`(비면 모두), `starts_at`·`ends_at`(유닉스 ms, 최대 30일), `comment`(필수, 512자), 만든 사람(status). 끝난 무음은 7일 뒤
  리더 청소가 지운다.
- 평가는 그대로 하고, **보내기 직전**(`Fire`·`Repeat`)에 맞는 무음이 있으면 보내지 않는다(`Resolve`는 그 경보의 `Fire`를 무음으로
  삼켰으면 보내지 않음 — `last_sent` 없음으로 안다). 무음이 끝났는데 아직 울리면 다음 반복 때가 아니라 **곧바로** 한 번 보낸다
  (`last_sent`가 없으니 `Fire`처럼).
- API `GET/POST /alert-silences`, `DELETE /alert-silences/{name}`(= 끝내기), `GET /alerts`의 경보마다 `silenced_by`(무음 이름).
  권한은 경보 규칙과 같다. 감사에 남는다. 기능 이름 `alert-silence`(모든 노드가 알 때만 만들기 허용 — 섞인 판).
- CLI `orbivisorctl alert silence add|list|end`. 웹 경보 화면: 경보 줄 ⋯ "무음…"(이 규칙·이 대상, 1시간/4시간/1일/직접), 무음 탭(활성·
  예정·끝남), 무음인 경보에 칩.

## 111-3 CPU steal·iowait·디스크 지연 지표

AI 도우미가 "steal·iowait·디스크 지연은 없다"고 말하게 해 두었던 빈칸이다(`ai/prompt.rs`).

- 노드 표본 `NodeSample`: `cpu_steal`(%), `cpu_iowait`(%) — `/proc/stat`의 steal·iowait 몫. `disk_latency_ms` — `/proc/diskstats`의
  실제 디스크(지금 바이트를 세는 것과 같은 고르기)에서 Δ(읽기 ms + 쓰기 ms) ÷ Δ(읽기 + 쓰기 수). 그 사이 I/O가 없으면 없음.
- VM 표본 `VmSample`: `cpu_wait`(%) — vCPU가 돌 준비가 됐는데 호스트 CPU를 기다린 몫(VMware "CPU ready"): QEMU 프로세스 모든
  스레드의 `/proc/<pid>/task/*/schedstat` 둘째 값(run delay ns)의 Δ ÷ 경과 ÷ vCPU 수. `disk_latency_ms` — QMP `query-blockstats`의
  `rd_total_time_ns + wr_total_time_ns`의 Δ ÷ Δ(읽기 + 쓰기 수)(QEMU가 이미 센다 — 추가 설정 없음).
- macOS(개발)는 없음. 이력(RRD)·스트림·Prometheus(`orbivisor_node_cpu_steal_ratio` …)·경보 지표(`node.cpu_steal`, `node.disk_latency`,
  `vm.cpu_wait`, `vm.disk_latency`)·웹 차트(노드·VM 성능 탭에 선 하나씩)·AI 도구·프롬프트(이제 있다고)에 잇는다.
- 저장 형식이 바뀌지 않게 모두 `Option`, `skip_serializing_if` — 옛 노드가 모르는 칸을 버린다. 데이터 형식 지문이 바뀌면 같은
  번호로 한 줄(앞 판이 풀 수 있음).

## 111-4 정족수를 잃은 클러스터 되살리기(joint 포함)

리더가 새 투표 멤버를 올리는 중(joint)에 리더를 영영 잃거나, 투표 멤버 과반을 영영 잃으면 지금은 되살릴 길이 없다(Raft 그대로,
`docs/reliability.md` "알려진 한계"). Proxmox `pvecm expected 1`, etcd `--force-new-cluster`에 해당하는 **손으로 하는 비상 길**을 둔다.

- `orbivisord recover-quorum [--yes]`(멈춘 노드에서 root로, API·Raft 없이): 데이터 디렉터리의 `cluster.redb`를 열어 지금 상태를
  보이고(마지막 로그 id, 투표, 멤버십 — joint면 두 구성), `--yes`면 **이 노드 하나만 투표 멤버**인 uniform 멤버십 항목을 마지막
  로그 다음에 붙이고(임기 = 투표 임기 + 1), 투표를 그 임기로 적는다. 다른 노드는 learner로 남긴다(링크 그대로).
- 다시 켜면 이 노드 혼자 과반이라 리더가 되고, 붙인 항목과 그 앞의 커밋되지 않았던 항목을 커밋한다. VoterKeeper가 살아 돌아온
  learner를 다시 투표 멤버로 올린다(계획 그대로).
- 안전: 데몬이 도는 중이면 거절(redb 잠금 + 제어 소켓 확인). 먼저 `cluster.redb`를 `cluster.redb.before-recover-<시각>`으로 복사.
  **로그가 가장 긴 노드에서** 하라고 보이는 출력과 문서에 적고(각 노드에서 `recover-quorum`만 — 바꾸지 않고 마지막 로그 id를 보임),
  다른 노드가 더 긴 커밋 로그를 가졌다면 그 노드는 돌아와 충돌하므로 데이터 디렉터리를 옮기고 다시 합류해야 함을 알린다.
- 시험: 클러스터 crate에서 세 노드 → 둘 멈춤(정족수 없음) → 남은 하나에 recover → 다시 열면 리더·쓰기 됨, 앞의 자료 그대로.
  joint 상태(리더가 joint를 커밋한 직후 멈춤)에서도 같다.

## 111-5 soak 숫자 채우기

- 배포 서버(svc01, 제 디렉터리, 가짜 하이퍼바이저 — 실행 중 orbivisord와 무관)에서 `soak-it` 180분, 결과를 `docs/reliability.md`
  표에 넣고 "아직 돌리지 않음"을 지운다. 문턱 230이 맞는지 본다.
- "soak의 범위"의 옛 문장(원인 모름, 280)을 지금 판(arena, 230)으로 고친다.
- 실험실 12시간 다시 돌리기는 실험실이 계획 109에 쓰이는 동안 하지 않는다 — 문서에 "남은 것"으로 둔다.

## 하지 않는 것

pre-vote(openraft 0.9에 없음 — 0.10 올리기는 따로), 벽시계 시험, HA 실제 펜싱 경로(계획 109가 맡음).
