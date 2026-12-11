# 계획 101 — 호스트 폴더와 공간 전용 노드 그룹 (설계)

날짜 2026-12-12. 상태: 설계(사용자가 "추천 방향으로 설계해서 자동으로 진행, 결과 보고 바꾼다"고 함 — 승인 관문 없이 구현까지).
앞선 것: 계획 62(폴더·grant·상속), 계획 83(공간 = 여러 종류를 담는 폴더), 계획 94(노드 그룹·`reserve`).

## 1. 왜

- vCenter의 "호스트 및 클러스터" 폴더처럼 노드를 폴더에 담고, 폴더에 준 권한으로 **노드 운영을 위임**하고 싶다. 지금 노드는 모두 루트
  `cluster.read`/`cluster.admin`이라 팀 운영자에게 노드 하나의 유지보수만 맡길 길이 없다.
- 팀(공간)에 **전용 노드**를 주고 싶다. 지금 노드 그룹(계획 94)은 배치에 쓰이지만, 누구나(operator 이상) 아무 그룹에 VM을 놓을 수 있고
  "다른 팀 VM은 못 들어옴"은 레이블 `reserve`로만 흉내 낸다(레이블은 VM 주인이 마음대로 붙인다 — 막는 수단이 못 된다).

## 2. 지금 (main f4430cf9, 코드 근거)

| 면 | 지금 | 근거 |
|---|---|---|
| 폴더 종류 | `Vm`·`Network`·`Storage`·`Workspace`. 리소스 → 트리는 `FolderKind::of`, 공간은 모든 종류를 받음 | `orbivisor-types/src/folder.rs:55-140` |
| 폴더 색인 | 종류마다 `spec.folder`를 읽는 곳: `Owners::load/apply/of_event`, `object_in_folder!`, `grant_target`, `auth.rs folder_kind`, `resources.rs in_folder!`, `inventory.rs entry_of`, `folders.rs move_one` | Explore 조사(§11 목록) |
| 노드 권한 | `kind_privilege`의 기본 갈래: 읽기 `cluster.read`, 쓰기·동작 `cluster.admin`. `/nodes/*` 길은 모두 `Root(…)`. 목록은 전부 아니면 없음 | `authz.rs:335-394`, `authz_routes.rs:141-189` |
| 유지보수 | 전용 길 없음 — `PUT /nodes/{key}`의 `maintenance` 칸, `POST /nodes/{key}/drain`·`/unfreeze` | `resources.rs:1184`, `drain.rs` |
| 노드 전원 | `/standby`·`/wake`·`/power-test` 루트 admin | `node_power.rs` |
| VM → 그룹 | `placement.node_group`은 그룹이 있는지만 본다(**권한 검사 없음**) | `vms.rs:462-468` |
| 그룹 막기 | `reserve {for: gpu | labels, mode, weight}` — hard는 `gpu_step`, soft는 `placement::soft` | `group.rs:63-103,232`, `scheduler.rs:659` |
| HA 예약 | `ha_reserve`(N대·%)는 **클러스터 전체** — 켤 때 `ha_capacity`, N+1 판정 `ha.rs readiness` | `scheduler.rs:1843-1930`, `ha.rs:257,754` |
| 선례 | GPU 풀 `allowed_folders` + `gpu.use`(바꾼 청구만 검사) | `vms.rs:994-1060` |

## 3. 결정

### 3.1 트리 — 새 종류 `host`(고른 안)

| | (A) 새 폴더 종류 `host` | (B) 노드 그룹 자체를 폴더로 | (C) 공간에만 넣기 |
|---|---|---|---|
| vCenter와 닮음 | 호스트 폴더 = 그대로 | 클러스터 = 그룹이지만 노드는 여러 그룹에 듦(셀렉터·GPU 자동) → 트리가 아님 | 팀 밖 운영 묶음(랙·사이트)을 못 만듦 |
| 서버 변경 | 계획 83이 이미 종류와 무관하게 만든 색인에 갈래 추가 | 그룹 멤버가 바뀔 때마다 권한이 바뀜 — 위험 | (A)의 부분 |

- `FolderKind::Host`(직렬화 `"host"`, ko **호스트** / en **Hosts**, 아이콘 서버). 담는 것: `Node`·`NodeGroup`. 공간도 둘을 받는다
  (`Workspace.member_kinds`에 더함). 할당량 차원 없음.
- 노드와 노드 그룹은 **따로** 폴더에 든다. 그룹을 폴더에 넣어도 멤버 노드의 권한은 바뀌지 않는다(멤버는 레이블·GPU로 저절로 바뀌므로
  권한을 거기에 묶지 않는다).
- `NodeSpec.folder`, `NodeGroupSpec.folder`(`Option<Uuid>`, 없으면 쓰지 않아 옛 노드도 푼다). 바꾸기는 `POST /folders/{id}/members`로만
  (VM과 같이 `PUT`으로 `folder`를 바꾸면 400).
- 새 기능 상수 `folder-hosts`: 모든 노드가 알 때만 호스트 폴더 만들기·노드/그룹 옮기기(409 `cluster_upgrading`).

### 3.2 권한

새 권한 셋(폴더 상속):

| 권한 | 대상 | 하는 일 | 내장 역할 |
|---|---|---|---|
| `node_group.assign` | 노드 그룹(그 폴더) | VM `placement.node_group`을 이 그룹으로 넣기·바꾸기(바꾼 때만 검사 — `gpu.use`와 같음) | operator·admin (지금 operator가 하던 일 그대로) |
| `node.maintain` | 노드(그 폴더) | 유지보수 들어가기·나오기, 비우기(`drain`), 얼림 풀기(`unfreeze`) | admin만 |
| `node.power` | 노드(그 폴더) | 대기(`standby`)·깨우기(`wake`)·전원 시험 | admin만 |

- 노드·그룹 **보기**는 기존 `system.read`(어떤 권한이든 그 객체의 보기를 품는다). 따로 `node.read`를 두지 않는다.
- **루트에만 남는 것**: 노드 넣기·빼기, 투표자, 펜싱·하드웨어 설정(BMC 비밀), 노드 설정(`PUT /nodes` — 역할·CPU 예약·SDN·GPU),
  업그레이드, 노드 그룹 만들기·바꾸기·지우기(**멤버 편집은 루트**), 전원 설정, DPM, 클러스터 합계·용량·예측·물리 토폴로지.
- 위임자(`node.maintain`만 가진 사람)가 보는 것: 자기 폴더의 노드 목록·상세·지표·하드웨어 건강(읽기)·그 노드의 VM 이름은 VM 권한대로.
  남의 노드는 404(계획 62의 "볼 수 없으면 없음").

### 3.3 공간 전용 노드 그룹

- `ReserveFor::Folder`(직렬화 `"folder"`): **그룹 폴더의 하위 트리에 있는 VM**만 반긴다. 나머지 VM은 soft면 벌점, hard면 못 들어감.
  그룹에 `folder`가 없으면 400. 화면의 "이 공간 전용" 칸 = `reserve {for: folder, mode: hard}`.
- 다른 공간끼리 겹침 금지: `for: folder` 그룹 둘이 서로 조상·자손이 아닌 폴더에 있으면 **지금 멤버**가 겹칠 수 없다 — 그룹 쓰기·옮기기에서
  409 `node_group_overlap`(`details.node`, `details.group`). 셀렉터·GPU 자동 멤버가 나중에 겹치게 되면 리더가 `status.overlaps`에
  그룹 이름을 쓰고 화면이 경고한다(그 노드는 두 hard 예약에 모두 걸려 둘 다 못 쓴다 — 조용히 한쪽에 주지 않는다).
- 팀 VM을 그룹에 **가두지는 않는다**(팀은 `placement.node_group`으로 고른다). 가두기는 배치 규칙으로 이미 된다.

### 3.4 그룹별 N+1

- `NodeGroupSpec.ha_reserve: Option<HaReserve>`(N대·%, 클러스터 설정과 같은 모양).
- 켤 때(`check_ha_capacity`): VM의 `placement`가 **hard로 그 그룹**이면 클러스터 검사에 더해 그룹 멤버만으로 같은 셈(`ha_room`의 대상
  노드 = 그룹 멤버, 쓰는 메모리 = 그 노드들의 켜진 VM) — 모자라면 409 `ha_capacity`(`details.group`).
- 그룹 상세의 지금 N+1 상태(`status.ha`)는 이번에 넣지 않는다(켤 때 검사만) — 다음에.

## 4. API

- `GET /nodes`, `GET /node-groups`: 루트 `cluster.read`면 전부, 아니면 `system.read`가 닿는 것만(목록 거르기 — `SCOPED`).
- `GET /nodes/{key}`·`/metrics/history`·`/hardware`·`/power`: `Object(Node, SystemRead)`. 나머지 노드 읽기(`disks`·`cpu`·`topology`)는 루트 그대로.
- 새 길 `POST /nodes/{key}/maintenance {"enabled": bool}` — `Object(Node, NodeMaintain)`. 들어가기는 비우기 없이 표시만(비우기는 `drain`).
  `PUT /nodes/{key}`의 `maintenance` 칸도 그대로 둔다(루트).
- `POST /nodes/{key}/drain`·`/unfreeze`: `Object(Node, NodeMaintain)`. `standby`·`wake`·`power-test`: `Object(Node, NodePower)`.
- `GET /node-groups/{key}`: `Object(NodeGroup, SystemRead)`.
- 옮기기: `POST /folders/{id}/members {items:[{kind:"node"|"node_group", key}]}` — 원본·대상 `inventory.move`(기존 규칙).
- 감사: `folder move node svc01 -> /team-a`, `node.maintenance svc01 on`.

## 5. 웹

- 폴더 화면(계획 83): 트리 종류 칩에 **호스트**, 공간·호스트 폴더의 "자원 추가"에 노드·노드 그룹, 내용 목록에 노드(상태·VM 수)·그룹(멤버 수).
- 노드 그룹 대화상자: "폴더" 고르기, "이 공간 전용(다른 VM 막기)" 칸, "N+1 예약(노드 N대 / %)" 칸. 상세에 N+1 줄·겹침 경고.
- 노드 화면: 루트가 아닌 사람도 볼 노드가 있으면 사이드바에 "노드"가 보이고, 동작 단추는 권한대로(`/permissions/mine`). 클러스터 합계 카드는
  `cluster.read`일 때만.
- VM 만들기·바꾸기: 노드 그룹 고르기는 `node_group.assign`이 닿는 그룹만.

## 6. 목표 아님

- 노드 할당량, 폴더별 용량 합계 카드(다음에).
- 노드 그룹 멤버를 폴더 사람이 고치기(루트만 — 사용자 결정 2026-12-12).
- 팀 VM을 전용 그룹 밖으로 못 나가게 하는 자동 규칙(배치 규칙으로 됨).

## 7. 단계

1. **101-1 타입**: `FolderKind::Host`, `folder` 칸 둘, 권한 셋, `ReserveFor::Folder`, `ha_reserve`, 기능 `folder-hosts`, 상태 머신의 부모·종류 검사.
2. **101-2 색인·옮기기·목록**: §2의 색인 갈래, `move_one` 갈래, 길 표, 목록 거르기, inventory 항목.
3. **101-3 노드 동작 위임**: `maintenance` 길, drain·unfreeze·전원 길의 객체 권한.
4. **101-4 배치**: `node_group.assign` 검사(VM 만들기·바꾸기·복제·배포·가져오기·시뮬레이션), `for: folder` 예약, 겹침 409·`status.overlaps`, 그룹 N+1.
5. **101-5 웹**, **101-6 안내서**(`docs/guide/folders.md`·`nodes.md`).

## 8. 시험

- 타입: 종류 받기 표, `reserve_effect`의 folder 갈래(하위 트리·밖·폴더 없음), 겹침 판정.
- API: 위임자가 자기 노드만 목록에 보고 남의 노드 404, `maintenance`·`drain` 200/403, 노드 설정 `PUT` 403, 그룹 쓰기 403;
  operator가 assign 없는 그룹에 VM 놓기 403·있는 그룹 200; `for: folder` hard 그룹에 다른 공간 VM 켜기 실패; 겹치는 그룹 409;
  그룹 N+1 모자라면 409 `ha_capacity`; 옛 노드가 있으면 호스트 폴더 409.
- 웹: 트리·자원 추가·그룹 대화상자 칸·권한별 단추(vitest), 계획 80 기준 화면.

## 9. 위험

- 노드 `spec`을 노드 자신이 다시 쓰는 길이 `folder`를 지우면 안 된다 → 노드가 쓰는 곳은 `update_spec`에 기존 스펙을 읽어 고치는지 확인(시험).
- 목록 거르기가 노드 이름을 다른 응답(VM `status.node`, 경보)으로 새는 것은 막지 않는다 — 이름은 비밀이 아니고, 계획 62의 VM 노드 표시와 같다.
- 노드 보기가 `system.read`라서 루트에 어떤 권한이든(예: 백업만 주는 사용자 정의 역할) 받은 사람은 노드 목록도 본다 — VM·풀과 같은
  규칙(어떤 권한이든 보기를 품는다)이고, 전에는 `cluster.read`가 필요했다.
- AI 도우미의 노드 비우기 제안도 경로표를 따른다: 볼 수 없는 노드는 없는 노드와 같은 404다.
