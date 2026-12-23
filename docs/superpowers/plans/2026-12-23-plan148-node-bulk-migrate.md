<!-- 상태: 완료 -->
# Orbivisor 계획 148: 노드 상세에서 VM 여러 대 한 번에 옮기기

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans (Native). 단계는 `- [ ]`로 센다.

**Goal:** 노드 상세 VM 탭에서 VM을 골라(모두 고르기) 원하는 노드로 한 번에 라이브 마이그레이션한다. 설계는
[2026-12-23-plan148-node-bulk-migrate-design.md](../specs/2026-12-23-plan148-node-bulk-migrate-design.md).

**배경(12-23):** 사용자 요청 — "호스트 상세에서 VM 목록들을 다 선택 후 선택된 VM들을 원하는 호스트로 한번에 마이그레이션".
VM 목록에는 일괄 옮기기가 있지만 노드에서 시작하려면 거름을 걸어야 했다.

**Architecture:** 웹만 바꾼다. `NodeVms`(`web/src/nodes/NodeDetailPage.tsx`)가 고르기(id 집합)와 일괄 막대를 갖고, 단추는
`bulkReason(vm, "migrate")`로 가능 수를 센다. 누르면 `VmBulkDialog`에 `source`(이 노드)를 주어 대상 목록에서 뺀다.

**Tech Stack:** React/TS(web, i18next, vitest + msw).

## 할 일

- [x] 1. `VmBulkDialog`에 `source?: string` — 옮기기 대상 후보에서 그 노드를 뺀다.
- [x] 2. `NodeVms`: 체크박스 열·모두 고르기, 일괄 막대("N개 고름" + "옮기기 (가능 a, 불가 b)"), `vm.migrate`가 어딘가에 있고
  노드를 읽을 수 있을 때만. 시작하면 고르기를 푼다. 새 문구 없음(기존 `table.*`·`vms.bulk.*`).
- [x] 3. 시험(`NodeDetailPage.test.tsx`): 모두 고르기 → 대상 목록(이 노드·유지보수 노드 없음) → 꺼진 VM 건너뜀 → 고른 노드로 요청 →
  끝나면 고르기 풀림 / 권한이 없는 VM은 건너뜀 / 보는 사람에게 체크박스 없음.
- [x] 4. 문서: `web-ui.md`(노드 상세 VM 탭, 한계 줄), `vms.md`(이동 입장 제어에 한 줄), `cluster.md`(비우기보다 빠른 길, 유지보수 아님).
- [x] 5. 검증: `pnpm tsc -b`, `pnpm vitest run`(전체), `pnpm lint`.

## 보안 검토(자체)

- 서버·API 변경 없음, 새 엔드포인트 없음. 요청은 VM마다 기존 `POST /vms/{key}/migrate` — 서버가 VM마다 `vm.migrate`와 대상 노드를
  다시 확인한다. 웹의 권한 거름(`perms.anywhere("vm.migrate")`, VM마다 `perms.has(..., objectTarget("vm", vm))`)은 화면만 가린다.
- 동시 요청은 `BULK_LIMIT`(4) 그대로, 서버의 이동 입장 제어(계획 118)가 노드당 수를 지킨다 — 이 화면이 부하를 더 키우지 않는다.
- 원격 들어가기(계획 90-4)에서는 권한이 viewer로 보여 고르기 열이 없다(VM 목록과 같음).
- 사용자 입력은 대상 노드 선택(목록 값)뿐이고 경로 키는 VM id다(이름 문자열을 경로에 넣지 않음). XSS 면: 새로 그리는 값은 React 글뿐.
- 발견 사항 없음.

## 남은 것

- macOS(HVF) 노드는 일괄 대화상자의 대상 목록에서 뺀다(비우기와 같음 — 12-23 결정). 일괄 단추 이름은 두 화면 모두 "마이그레이션".
