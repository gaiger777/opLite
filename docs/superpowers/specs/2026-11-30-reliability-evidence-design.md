# 신뢰성 증거 — 기본 경보 안전망·간헐 실패 없애기·장애 주입·장시간 측정·롤링 업그레이드 시험 (설계)

로드맵(2026-11-16·11-25): "operational-reliability work: long-run memory measurement, fault injection, performance and upgrade tests" — 기능 목록이 아니라
**믿을 수 있다는 증거**가 Proxmox VE·VMware와의 가장 큰 격차(성숙도)다. 계획 76·78의 실험실·탐침이 남긴 숙제도 여기서 닫는다.

## 0. 이번에 닫을 숙제(계획 76·78 기록)

1. 새 클러스터(특히 DR 클러스터)에는 경보 규칙이 하나도 없어 `dr_source_returned`(같은 VM 두 벌)·`backup_suspicious` 같은 안전 경보가 울리지 않는다. 규칙은 알림 대상이 1~16개 있어야
   만들어진다(계획 76 실험실).
2. 간헐 실패 둘: `failed_start_fails_the_task`("VM was stopped" — reconciler가 `spec.power=stopped`와 `status.last_error`를 따로 써서 그 사이를 Task가 읽음),
   `running_vm_snapshot_clone_starts`(QMP `query-jobs`가 2초 안에 답하지 않아 540초 기다림 — GitHub 실행기).
3. 노드 합류 토큰은 노드 루트와 같다(계획 78 리뷰 A I1) — 합류를 아무도 모른다. escrow 키(`keys/<지문>.json`)가 확인 없이 덮어써진다(A I3).

## 1. 지금 있는 것(조사 2026-11-30)

- 시험 틀: `crates/orbivisord/tests/common`(`Daemon` — 실제 orbivisord 여럿을 띄움, `kill`·`stop`, 제어 소켓 `/v1/test/*`), 기능 `starve-it`(실행기 굶김), `scale-it`(100노드),
  `orbivisor-cluster` 시험(`links`·`lease`·`voters`·`witness`·`three_nodes`), qemu-it·storage-it·net-it 따위. 장애를 일부러 넣는 묶음·장시간 측정·업그레이드 시험은 없다.
- CI: check·web·shell·package·linux-kvm·file-restore·ceph·ovn·sdn-multinode·install-media·backup-s3·ldap·vmware-sim·acme·terraform·deny.
- 경보: `AlertRuleSpec{condition, severity, targets(1~16)}`, 권하는 묶음 API(`dr-defaults`·`link-defaults`), 웹 경보 화면은 울리는 경보를 보인다(대상과 무관하게 엔진이 평가).

## 2. 고른 것

- **대상 없는 규칙 허용 + 기본 안전 규칙(채택)** vs 계획 만들 때 경고만. 규칙의 `targets`를 0~16으로 넓혀 "화면에만 울리는" 규칙을 허락하고, 클러스터 만들 때(그리고 업그레이드로 처음 이 판이
  될 때 한 번) **기본 안전 규칙** 묶음을 깐다: `node_offline`, `vm_failed`, `dr_source_returned`, `dr_rpo_exceeded`, `backup_suspicious`, `backup_verify_failed`,
  `backup_store_unavailable`, `node_link_down`, `bond_degraded`, `certificate_expiring`, `sdn_quorum_lost`, `node_joined`(새). 이름 접두 `default-`, 라벨 `orbivisor.io/default`,
  지우면 다시 깔지 않는다(설정 `alerts.defaults_installed`). 웹·CLI에 "기본 규칙에 알림 대상 붙이기" 한 번 동작. DR 계획을 만들 때 DR 규칙이 꺼져 있으면 응답 `warnings`에.
- **간헐 실패는 원인을 고친다**(시험만 늘리지 않음): reconciler가 포기할 때 `power`·`last_error`를 한 번의 쓰기로(또는 Task가 `last_error` 없는 stopped를 짧게 더 기다림),
  QMP `query-jobs` 무응답은 다시 묻기(고정 2초 → 지수 뒤로 물림, 총 기한 안). 같은 시험 N번 반복 스크립트로 확인.
- **장애 주입 묶음 `chaos-it`(채택)**: 기존 `Daemon` 틀 위에 시험 빌드 제어 소켓으로 결함을 넣는다 — (a) 리더 SIGKILL 반복(쓰기 손실 0·새 리더 시간), (b) 클러스터 링크 끊기(시험 빌드
  전용 `POST /v1/test/drop-peer` — 보내기·받기를 버림, 분할 → 소수 쪽 쓰기 거절·다시 이으면 따라잡음), (c) 저장소 가득(FakeStorage ENOSPC → Task 실패 코드·데몬 생존), (d) 느린 디스크
  (FakeStorage 지연 → API p99), (e) 시계 건너뜀(시험 시계 앞으로 — 리스·잠금), (f) Raft 데이터 폴더의 마지막 로그 조각 잘림 → 다시 켜면 다른 노드에서 따라잡음. 모두 qemu 없이 CI check 옆 새
  작업 `chaos`에서.
- **장시간 측정 `soak`**: 3노드 + 가짜 하이퍼바이저로 VM 만들기·켜기·끄기·스냅샷·지우기·백업을 반복하며 1분마다 각 노드 RSS·열린 FD·tokio 작업 수·Raft 스냅샷 크기·API p99를 적고,
  최소제곱 기울기가 문턱(예: RSS 1 MiB/시간·FD 0)을 넘으면 실패. CI는 20분, 실험실은 12시간(systemd 임시 유닛), 결과 CSV·요약을 `docs/reliability.md`에.
- **롤링 업그레이드 시험 `upgrade`**: 앞 릴리스(지난 main 태그 또는 고정한 커밋의 빌드 바이너리를 CI 캐시·아티팩트로)로 3노드를 띄우고 VM(가짜)·백업·SDN 없는 일반 설정을 만든 뒤 한 노드씩
  지금 판으로 바꾼다. 각 단계에서 API 읽기·쓰기, 섞인 판 기능 막힘(409 `cluster_upgrading`), 마지막에 모든 기능 알림. 되돌리기(새 → 옛 바이너리)는 지원하지 않음을 시험으로 못 박음(데몬이
  분명한 오류로 거절).
- **합류 경보·escrow**: 노드가 합류하면 이벤트 경보 `node_joined`(대상 노드, 기본 규칙에 포함, 감사에도). escrow 키 쓰기는 `put_if_absent`, 이미 있고 내용이 다르면 409 `escrow_exists`
  (`--force`는 관리자 + 확인 문구).
- 성능 기준: 이번에는 측정·기록만(API p99, VM 시작 시간 — 가짜 하이퍼바이저)하고 회귀 문턱은 `soak` 기울기만. 성능 회귀 게이트는 다음 계획.

## 3. 시험·완료 기준

- 기본 규칙: 새 클러스터·업그레이드 뒤 규칙 12개, 지운 규칙은 다시 안 생김, 대상 없는 규칙이 울리고 웹에 보임, DR 계획 경고.
- 간헐 실패 둘: 고친 뒤 이 Mac·svc01에서 각 50번 반복 통과.
- chaos 여섯, soak 20분 CI·12시간 실험실, upgrade 3노드 CI.
- `docs/reliability.md`: 무엇을 어떻게 재는지와 최근 결과(숫자).
