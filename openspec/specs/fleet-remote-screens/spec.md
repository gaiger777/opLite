# fleet-remote-screens

> 기준 main `6f633c4b` (2026-12-24) · 도메인 cluster · 계보 계획 90 · 안내서 `docs/guide/fleet.md#원격-화면에-들어가기`

## Purpose

허브(다른 클러스터를 원격으로 등록한 클러스터)의 웹 안에서 원격 클러스터의 화면을 여는 기능이다(`/fleet/c/*`). 웹은 이 클러스터의 화면을 원격의
중계(`remote-proxy`) 위에 그대로 그리므로 운영자는 허브를 떠나지 않고 원격의 VM·노드·스토리지 풀·네트워크·Task·경보를 본다. 중계로 열지 않는 화면은
원격의 웹으로 넘긴다.

## Requirements

### Requirement: 원격 화면은 허브의 중계 위에서 같은 화면으로 연다

웹은 `/fleet/c/<원격>/` 아래에서 홈·VM 목록과 상세와 콘솔·노드 목록과 상세·스토리지 풀·네트워크·Task·경보 화면을 그 원격의 중계 주소로 읽어 그리고,
화면 안의 링크를 같은 원격의 주소로 바꿔야 한다(SHALL).

#### Scenario: 원격의 VM 목록

- **GIVEN** 허브에는 VM `local-vm`이, 원격 `b`에는 `remote-vm`이 있다
- **WHEN** `/fleet/c/b/vms`를 연다
- **THEN** `remote-vm`만 보이고 링크는 `/fleet/c/b/vms/remote-vm`이며, 요청과 watch는 `/api/v1/remotes/b/api` 아래로 간다
- **AND** 위의 띠에 원격 이름과 판, 원격 웹의 같은 화면(`<원격 주소>/vms`)으로 가는 링크가 있다

#### Scenario: 상세의 탭

- **WHEN** 원격 VM의 상세와 원격 노드의 상세를 연다
- **THEN** VM에는 권한·GPU 탭이 없고, 노드에는 개요·모니터·하드웨어·VM·기록 탭만 있다

#### Scenario: 등록하지 않은 원격

- **WHEN** `/fleet/c/nope/vms`를 연다
- **THEN** 원격 클러스터 `nope`이 없다는 글과 전체 클러스터로 돌아가는 링크를 보인다

#### Scenario: 이동 경로

- **WHEN** `/fleet/c/site%20b/nodes/svc01`을 연다
- **THEN** 이동 경로에 전체 클러스터(`/fleet`), `site b`(`/fleet/c/site%20b`), 노드 목록(`/fleet/c/site%20b/nodes`), `svc01`이 차례로 있다

#### Scenario: 실시간 갱신

- **WHEN** 원격 화면이 중계의 watch를 연다
- **THEN** 구독하는 종류에 `vm`·`node`·`task`·`settings`는 있고 `router` 같은 보기 목록 종류와 지표는 없다

### Requirement: 웹은 원격 화면의 값을 원격마다 따로 둔다

웹은 원격 화면에서 읽은 값을 원격마다 따로인 화면 캐시에 두어 허브나 다른 원격에서 읽은 같은 종류의 값과 섞지 않아야 한다(SHALL).

#### Scenario: 허브의 VM과 원격의 VM

- **GIVEN** 허브의 VM 목록에 `local-vm`이 있다
- **WHEN** VM이 `remote-vm`뿐인 원격 `b`의 `/fleet/c/b/vms`를 연다
- **THEN** 목록에 `remote-vm`만 있고 `local-vm`은 없다

#### Scenario: 다른 원격으로 옮긴다

- **WHEN** `/fleet/c/b/vms`를 보다가 `/fleet/c/dr/vms`로 간다
- **THEN** `b`에서 읽은 값을 쓰지 않고 `dr`의 목록과 watch를 새로 읽는다

### Requirement: 중계로 열지 않는 화면은 원격 웹으로 넘긴다

웹은 `/fleet/c/<원격>/` 아래의 그 밖의 주소에서 화면을 그리지 않고, 중계로 열지 않는다는 안내와 원격 쪽 경로, 원격 웹의 같은 화면으로 가는
링크를 보여야 한다(SHALL).

#### Scenario: 설정 화면

- **WHEN** `/fleet/c/b/settings/users`를 연다
- **THEN** 중계로 열지 않는다는 제목과 경로 `/settings/users`를 보인다

#### Scenario: VM 만들기 화면

- **WHEN** `/fleet/c/b/vms/-new`를 연다
- **THEN** 이름이 `-new`인 VM의 상세나 만들기 화면이 아니라 같은 안내를 보인다

#### Scenario: 머리의 만들기 단추

- **WHEN** 원격 화면에서 단축키 `c`를 누른다
- **THEN** 머리에 만들기 단추가 없고 만들기 판도 열리지 않는다

### Requirement: 허브 관리자가 아니면 원격 화면을 읽기 전용으로 보인다

웹은 허브의 역할이 admin이 아닌 사용자에게 원격 화면을 viewer의 권한으로 그려 쓰기 단추를 숨기고, admin에게는 원격이 알려 준 토큰 주인의 권한으로
단추를 정해야 한다(SHALL).

#### Scenario: 허브의 운영자

- **WHEN** 허브의 operator가 `/fleet/c/b/vms`를 연다
- **THEN** 읽기 전용이라는 글을 보이고 VM 만들기 단추가 없으며, 원격의 `/permissions/mine`을 묻지 않는다

#### Scenario: 허브의 관리자

- **WHEN** 허브의 admin이 같은 화면을 연다
- **THEN** 원격의 `/permissions/mine`을 묻고, 받지 못하면 viewer의 권한으로 그린다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 원격 화면은 허브의 중계 위에서 같은 화면으로 연다 | `web/src/fleet/RemoteScopeLayout.tsx::RemoteScopeLayout` `web/src/api/scope.tsx::RemoteScope` `web/src/fleet/remoteRoutes.ts::REMOTE_ROUTES` `web/src/fleet/paths.ts::scopedPath` `web/src/vms/detail/tabs.ts::REMOTE_VM_TABS` `web/src/nodes/NodeDetailPage.tsx::REMOTE_NODE_TABS` `web/src/api/LiveProvider.tsx::LiveProvider` `web/src/layout/nav.ts::crumbsOf` | `web/src/fleet/RemoteScope.test.tsx` `web/src/fleet/remoteRoutes.test.ts` `web/src/layout/nav.test.ts` | 시험 (실기 미확인) |
| 웹은 원격 화면의 값을 원격마다 따로 둔다 | `web/src/api/scope.tsx::RemoteScope` `web/src/api/scope.tsx::ApiScopeProvider` | `web/src/fleet/RemoteScope.test.tsx` | 시험 (실기 미확인) |
| 중계로 열지 않는 화면은 원격 웹으로 넘긴다 | `web/src/fleet/RemoteScopeLayout.tsx::RemoteElsewherePage` `web/src/App.tsx::withRemoteScope` `web/src/layout/HeaderTools.tsx::CreateMenu` | `web/src/fleet/RemoteScope.test.tsx` `web/src/fleet/remoteRoutes.test.ts` `web/src/layout/HeaderTools.test.tsx` | 시험 (실기 미확인) |
| 허브 관리자가 아니면 원격 화면을 읽기 전용으로 보인다 | `web/src/auth/usePermissions.ts::usePermissions` `web/src/auth/usePermissions.ts::scopedRole` `web/src/fleet/RemoteScopeLayout.tsx::RemoteBanner` | `web/src/fleet/RemoteScope.test.tsx` | 시험 (실기 미확인) |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-06-fleet-design.md`(§7.3, §7.4, §12)와 계획 90 가운데 90-4(원격 화면), 90-10(실험실). 안내서는
  `docs/guide/fleet.md`의 "쓸 수 있는 때와 권한", "원격 화면에 들어가기", "한계"를 읽었다.
- **실기 미확인의 근거**(1건):
  - 원격 화면에 들어가기: `docs/guide/fleet.md` "한계"가 웹 들어가기와 콘솔 중계를 실험실에서 확인하지 않았다고 적었다. 원격 화면의 네 요구사항에 붙였다.
    계획 90의 90-10 "하지 않은 것"도 "웹 화면(개요·들어가기 watch·콘솔 중계 — 브라우저 없음)"이라고 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/fleet.md` 원격 화면에 들어가기 — VM 상세는 개요·모니터·디스크·스냅샷·백업·작업이다 — 권한과 GPU를 뺀 탭이 모두 있어 게스트와 로그(`vm.console`이 있을
    때) 탭도 열린다. `web/src/vms/detail/tabs.ts::REMOTE_VM_TABS`
  - `docs/guide/fleet.md` 쓸 수 있는 때와 권한 — 원격 콘솔은 허브의 루트 `vm.console`이면 된다(operator 포함) — 웹의 콘솔 화면은 허브 admin에게만 열린다(아래
    "남은 의문"). `web/src/vms/ConsolePage.tsx::ConsolePage`
  - 설계 §7.3 — 원격 화면의 단추는 원격의 `GET /auth/whoami`로 정한다 — 원격의 `GET /permissions/mine`으로 정한다. `web/src/auth/usePermissions.ts::usePermissions`
  - 설계 §7.3 — watch 연결 상한을 넘으면 10초마다 다시 읽는다 — 1초에서 30초까지 늘리며 목록을 다시 읽고 연결을 다시 시도한다. `web/src/api/LiveProvider.tsx::LiveProvider`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 원격 화면은 허브의 중계 위에서 같은 화면으로 연다: "상세의 탭"의 GPU 탭과 노드 탭(시험은 VM의 권한 탭만 본다), 지표를 구독하지 않는 것.
  - 웹은 원격 화면의 값을 원격마다 따로 둔다: "다른 원격으로 옮긴다".
  - 중계로 열지 않는 화면은 원격 웹으로 넘긴다: "VM 만들기 화면"은 경로가 따로 있는 것만 시험한다.
  - 허브 관리자가 아니면 원격 화면을 읽기 전용으로 보인다: 원격 권한을 받지 못한 관리자의 화면.
- **다루지 않는 것**:
  - 원격의 등록·고치기·지우기, 토큰과 그 기한·자동 교체, 원격 상태(`status`)의 기록, 화면 `/fleet/connections`·`/remotes` — `remotes`
  - 중계의 허용 경로와 watch·콘솔 WebSocket 중계(권한, 원격마다 32개 상한, 감사 `remote.console`) — `remote-proxy`. 콘솔 화면의 동작 — `vm-console`
  - 여러 클러스터의 개요와 찾기, 카드·노드 칸·찾은 줄에서 이 화면으로 오는 링크 — `fleet-view`
  - 원격 화면 안의 각 화면 — 그 자원의 capability. watch — `watch-stream`
  - 역할과 grant의 셈 — `effective-permissions`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 허브의 operator는 웹에서 원격 콘솔을 열 수 없다. 지금 동작 — 원격 화면은 허브 admin이 아니면 viewer의 권한으로 그리므로 콘솔 화면이 권한이 없다고 막는다. 의심하는
    까닭 — 서버의 중계는 루트 `vm.console`이면 열고, 안내서와 설계 §12는 operator도 된다고 한다. 앵커 — `web/src/auth/usePermissions.ts::usePermissions`,
    `web/src/vms/ConsolePage.tsx::ConsolePage`, `crates/orbivisor-api/src/remote_proxy.rs::relay`.
  - 결함 의심: 원격 화면의 일부 조각이 원격이 아니라 허브의 API를 부른다. 지금 동작 — 노드의 호스트 신뢰 카드와 목록 열, VM 암호화 대화상자의 키 공급자
    목록, 노드 비우기의 GPU 정책 바꾸기, 노드 배율 대화상자의 저장(`PATCH /settings`), 다른 클러스터로 옮기기의 대상 목록(`GET /fleet`)이 중계 대신 허브에 묻거나 쓴다. 배율 저장은
    원격에서 읽은 설정의 `revision`을 `If-Match`로 보내므로 보통 허브의 412로 끝난다. 신뢰 카드는 허브에 없는 노드라 404를 받아 읽지 못했다고만 보이고 승인·승인 취소 단추는 나오지 않는다. 템플릿 배포(`POST /vms/{key}/clone`),
    네트워크의 권한 탭, 경보 규칙의 조건 미리 보기(`POST /alert-rules/-preview`)도 전역 클라이언트를 쓴다. 코드에서 끌어낸 결론이고 화면을 띄워 보지 않았다. 의심하는 까닭 — 설계 §7.3은 들어가기로 쓰는 화면이 범위의 클라이언트를 쓴다고 하고, 90-4의 "미룬 것"에 적힌 전역 `api` 목록에 이 조각들이 없다.
    앵커 — `web/src/nodes/trust.ts::useNodeTrust`, `web/src/nodes/trust.ts::useNodeTrustList`, `web/src/encryption/model.ts::useKeyProviders`,
    `web/src/gpu/use/DrainGpu.tsx::DrainGpu`, `web/src/settings/save.ts::patchSettings`, `web/src/settings/NodeOvercommitDialog.tsx::NodeOvercommitDialog`,
    `web/src/fleet/FleetPage.tsx::useFleet`, `web/src/nodes/NodeTrustCard.tsx::NodeTrustCard`, `web/src/templates/create/DeployCreate.tsx`,
    `web/src/permissions/PermissionsPanel.tsx`, `web/src/rules/RuleTree.tsx`.
  - 의문: 허브 admin이 아닌 사용자의 원격 네트워크 화면은 중계가 admin에게만 여는 `GET /network-zones`를 읽어 403을 받는다. 주석은 읽지 못하면 영역 없이 그린다고 적었다. 화면이
    어떻게 보이는지는 확인하지 않았다. `web/src/networks/zones.ts::useZones`, `crates/orbivisor-api/src/remote_proxy.rs::READABLE`
