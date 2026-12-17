# 계획 124 — 여러 VM 한꺼번에 만들기 (구현 계획)

설계: [2026-12-17-plan124-bulk-vm-create-design.md](../specs/2026-12-17-plan124-bulk-vm-create-design.md). 브랜치 `feat/plan124`.

## 정한 것(설계에 없던 세부)

- **서버는 이름 목록만 받는다.** 틀 펼치기는 CLI(`orbivisor_types::vm_batch::expand_names`)와 웹(같은 규칙의 TS)이 한다 — 서버가 틀 문법을 풀지 않아
  주입 걱정이 없다.
- **미리 보기는 `check_planned`를 대마다 앞 대를 얹어 돈다.** `Planned`에 `vms`(앞 대)를 더해 `prepare_with`·켜면 놓일 노드 셈이 본다. 새 검사 길을 만들지 않는다.
- **Task는 `apply` 틀을 따른다.** 계획은 받은 노드 메모리(`AppState.vm_batches`, 30분·16개), 같은 사용자로 처리기(`create_volume`·`create_vm`·`delete_volume`)를 부른다.
- **나누기는 두 겹**: 켜진 채 만드는 대는 Task가 묶음 `soft-anti-affinity`(메모리)로 노드를 골라 `spec.node`에 넣고, 규칙 쓰기 권한이 있으면 같은 규칙을 남긴다.

## 124-1 자료형(orbivisor-types)

- `vm_batch.rs`: `MAX_BATCH`·`MAX_BATCH_VOLUMES`·`MAX_RUNNING`, `StaticRange`, `expand_names`, `fill`, `static_addresses`, `VmBatchCheck`·`VmBatchRow`.
- `TaskOp::VmBatchCreate { batch, names }`, 기능 `vm-batch`(목록·시험), 실패 코드 `vm_batch_partial`·`vm_batch_expired`.
- 단위 시험: 펼치기·채우기·주소 나누기.

## 124-2 API

- `vms.rs` `Planned.vms`, `vm_checks.rs` `check_planned_in`(앞 대·할당량 끄기·만든 VM 돌려줌), `quota.rs` `precheck_new_vms`.
- `vm_batches.rs`: 본문, 검사(`check_batch`), `POST /vm-batch-checks`, `POST /vm-batches`, 계획 저장, Task 실행(`run`), 감사 줄.
- 경로표·OpenAPI·`tasks.rs` 실행 연결·감사 조용한 경로(`/vm-batch-checks`).
- API 시험 `tests/vm_batches.rs`(FakeStorage).

## 124-3 CLI

- `vm create --count/--first/--pad/--new-disk/--static-ip/--no-spread`, `--dry-run` 미리 보기 표, Task 진행·결과.

## 124-4 웹

- OpenAPI 다시 만들기, `vmBuilder/model/batch.ts`(틀 펼치기·본문·다시 만들 이름), 이름 칸의 개수·틀, 미리 보기 창 `BatchDialog`, Task 이름·실패 문구·감사 이름, ko/en.
- IP 지도(§6.1): `GET /networks/{key}/ip-map`, `IpMapPicker`(NIC 주소 칸·고정 범위 시작).

## 124-5 문서·섞인 판·실험실

- `docs/guide/vms.md` "여러 대 한꺼번에", `docs/index.md`, `upgrade.rs` 섞인 판 409.
- 실험실 svc01·svc02: SDN 3대·bridge DHCP 3대·고정 범위, 화면 `shots-p124/`.

## 124-6 보안 검토·합치기

- 설계 §8 표를 diff에 맞춰 하나씩, 고친 것 기록, `--no-ff` 합치기, 실험실 배포, CI.
