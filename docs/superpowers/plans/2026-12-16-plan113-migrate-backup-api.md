# 계획 113: VMware 대량 이전 마무리 + 공개 백업 API

설계: [계획 113 설계](../specs/2026-12-16-plan113-migrate-backup-api-design.md). 코드를 읽어 보니 대량 이전(원본 등록·인벤토리·매핑·물결·동시 수·VM별 진행률·항목 다시 하기·따뜻한 이전·전환·되돌림)은 계획 72에 이미 있다. 이 계획은 빈 곳만 채운다.

## 113-1 이전 보고서와 실패 한꺼번에 다시

- `crates/orbivisor-api/src/vmware_migrations/report.rs`: `build`(상태별 수·용량·복사·마지막 델타 합·내린 시간 수·평균·최대, 대상 이름순), `csv`(RFC 4180, 수식 막기 — `usage::export::csv_text` 공유). 단위 시험 셋.
- `vmware_migrations.rs`: `GET /vmware-migrations/{key}/report?format=json|csv`, `POST /vmware-migrations/{key}/actions/retry-failed`(항목마다 `retry_item`, 감사는 요청 하나 — `AuditNote::none`).
- 경로표: 보고서 루트 `system.read`, retry-failed 루트 `vm.create`.
- CLI `vmware migration report [--csv]`·`vmware migration retry-failed`.
- 웹 이전 화면: "보고서 (CSV)" 내려받기, 실패가 있으면 "실패 N대 다시".

## 113-2 백업 세션(읽기)

- 타입 `orbivisor-types/src/backup_api.rs`(요청·답·상태, 체크포인트 비트맵 `opl-ext-…`, 티켓 해시, Range·Content-Range 해석, 구역 자르기 — 단위 시험), `TaskOp::BackupApiSession`, 기능 `backup-api`(FEATURES 끝).
- `crates/orbivisor-api/src/backup_api.rs`: 등록부·제어 평면(열기·목록·보기·abort 레이블)·데이터 평면(정보·keepalive·구역·Range 읽기·끝내기).
- `tasks/backup_api.rs`: 실행 중이면 fleecing(부모 = 살아 있는 체크포인트), 꺼졌으면 읽기 전용 qemu-nbd, 기다림(끝내기·레이블·리스·24시간), 닫기와 결과 레이블.
- Task 줄: 읽기 = VM 줄, 시간 제한 없음.
- 시험 `tests/backup_api.rs`.

## 113-3 복원 세션(쓰기)

- `POST /volumes/{key}/restore-sessions`, 데이터 평면 `PUT`·`zero`(연결 하나 — `qemu-nbd --shared=1`), commit이면 flush. 볼륨 줄.

## 113-4 예제 클라이언트·안내서

- `scripts/backup-api-client.py`(backup·restore·`--self-test`), `docs/guide/backup-api.md`, `docs/index.md`.

## 113-5 실험실 확인

- 부모와 배포 시점을 맞춘 뒤: 실행 중 VM 전체 → 게스트 쓰기 → 증분(바뀐 구역 크기) → 복원 볼륨 내용 비교. 결과를 설계 §11에.
