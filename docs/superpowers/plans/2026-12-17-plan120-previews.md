# 계획 120 — 나머지 미리보기: 백업 보관 달력, 배치 규칙, 보안 그룹 통신 확인, 경보 규칙 지금 평가, 홈 경보 줄

설계 `../specs/2026-12-17-operator-experience-design.md` §6 "미리보기가 붙는 화면"의 남은 것. 가지 `feat/plan120`(작업 공간
`~/ai-pjt/opLite-wt/ws120`). "이 화면" 안내·용량 시나리오(116), HA 장애 미리보기(117), 업그레이드 계획·이동 ETA(118)는 이미 됐다.

원칙(설계 공통 원칙): 미리보기는 **서버의 실제 판단 코드**를 모의 입력으로 부른다 — 웹은 같은 판단을 따로 흉내 내지 않는다. 저장하지
않은 값으로 돌리고, 아무것도 바꾸지 않는다. 화면은 기본값으로 채워 한 번에 뜻이 있게, 결과는 쉬운 문장으로.

## 지금 상태(조사)

- **백업 보존**: `orbivisor-types::backup_job::{next_run, prune}`(순수), `backup_jobs.rs::retention`(작업·VM·대상마다 `prune`, 실패 백업,
  증분 조상 지키기, 자식부터) — 리더가 실행이 끝날 때마다(`prune_after_run`) 부른다. 증분 체인은 노드 Task가 `max_chain`(`full_every`)으로
  정한다(앞 백업이 부모, 체인 증분 수가 한도면 전체).
- **배치**: `placement::hard_violations`·`soft_violations`, `balance::{Model, plan}`(규칙 바로잡기 `fix_rules` → 균형 옮기기). 부하는
  `score::scorer`(리더면 리스, 아니면 리더에 RPC). 규칙 검사 `placement_rules::check`(모순 422).
- **보안 그룹**: `security_group::{nic_policy, NicPolicy::decide, group_members}`(nftables·OVN이 같은 펼치기), 바뀜 얹기
  `flow_simulate::apply_change`. 저장 전 돌려 보기(89-7)는 기록된 흐름만 본다 — "이 VM에서 저 VM:443" 한 줄 물음은 없다.
- **경보 규칙**: 작성기(CX-7)의 rail이 간단 모드에서 `-preview`를 부르지만 "n곳이 울림" 문제 줄만 보인다(대상·값은 안 보임). 규칙 나무는
  조건 창 안 "지금 평가"를 눌러야 시작한다.
- **홈 "지금 처리할 것"**: 경보 줄 = `규칙 이름 · 대상 · 단계 · 시각` — 기본 안전 규칙도 `default-capacity-runway` 같은 id가 그대로,
  같은 규칙의 대상이 여럿이면 줄도 여럿. `capacity_runway` 경보는 `value`가 없다(남은 날을 모름).

## 결정

1. **백업 보관 미리보기** `POST /api/v1/backup-jobs/-preview` `{spec, days?}`(기본 90, 7~366). `retention`의 판단을 가벼운 항목
   (`Kept` — id·작업·VM·풀·저장소·단계·만든 때·부모)에 대해 도는 `retention_of`로 빼고, 실제 백업 목록은 그대로 그것을 부른다. 미리보기는
   한 VM의 모의 백업을 `next_run`으로 만들고(증분이면 앞 백업이 부모, 체인 증분이 `full_every`면 전체 — Task와 같은 셈) 실행마다
   `retention_of`로 지운다(리더가 실행 끝마다 지우는 것과 같은 차례). 답: 실행마다 `{at, full, deleted_at}`, 끝에 남는 수, 고른 VM 수,
   크기 추정(고른 VM의 최근 `ready` 백업 `stored_bytes` — 전체·증분 따로 평균, 없으면 없음). 복사본(`copy_to`)은 저장소 안에서 그 규칙으로
   따로(같은 함수). 권한: 백업 작업 쓰기와 같음(operator). 읽기만 — 기능 상수 없음(옛 노드는 404 → 웹 "업그레이드 뒤").
2. **배치 규칙 미리보기** `POST /api/v1/placement-rules/-preview` `{name, spec}`. `placement_rules::check`와 같은 검사(400·422)를
   지나면 규칙 목록에 넣은(같은 이름은 바꾼) 인벤토리로: 켜진 VM마다 지금 노드에서 이 규칙을 어기는지(`hard_violations`·
   `soft_violations`에서 이 규칙 이름), 그리고 `balance::plan`(규칙 바로잡기 → 균형)을 지금 부하로 돌려 이 규칙을 바로잡는 옮기기와
   옮길 곳이 없는 VM. 살아 있음은 온라인 노드 모두(리더 메모리의 "살아 있음을 본 때"는 미리보기에 없다 — `warnings`). 꺼진 VM은
   "다음에 켤 때 맞는 노드로". 볼 수 없는 VM은 수로만(`hidden_vms`). 권한: 배치 규칙 쓰기(admin).
3. **보안 그룹 통신 확인** `POST /api/v1/security-groups/-check` `{from, to, protocol, port, change?}`. 끝은 `{vm, nic?}`(이름·id) 또는
   `{address}`. 순수 함수 `flow_simulate::check_path`가 보낸 NIC의 나가기와 받는 NIC의 들어오기를 `NicPolicy::decide`로 판정(`change`는
   `apply_change`로 얹음 — 저장 안 한 고침). 답: 결과(`allow`·`deny`·`would_deny`·`unknown`), 쪽마다 판정·규칙(그룹·번호)·주소. VM 주소는
   NIC `ips`(SDN), 없으면 그 쪽 규칙에 주소 조건이 있을 때만 `unknown`. 권한: 보안 그룹 읽기 + 끝 VM을 볼 수 있어야(아니면 404).
4. **경보 규칙** 작성기 rail에 "지금 평가" 결과 칸(울리는 대상과 값 — 처음 여섯, 나머지 수)을 둔다(서버 확인 결과를 그리는 `view`를
   작성기 계약 `ServerCheckSpec`에 더함 — 백업·배치 미리보기도 같은 자리). 규칙 나무의 "지금 평가"는 그대로(누르면 시작, 그 뒤 바꿀 때마다 —
   자동 시작은 5초 한도와 부딪혀 빌더 시험의 차례가 깨지므로 두지 않음).
5. **홈 경보 줄**: 기본 안전 규칙(`default-` + 조건 종류)은 조건 이름으로("용량 여유 부족"), 같은 규칙의 경보는 한 줄로 묶음("용량 여유
   부족 2곳" — 원인 칸에 대상들). `capacity_runway` 경보의 `value`에 남은 날(가장 이른 것, 이미 가득이면 0)을 적어 "약 N일 남음".
6. **화면 자리**(탭 막대 규칙): 새 탭 없음. 백업·배치·경보는 작성기 rail, 통신 확인은 보안 그룹 화면 안 카드.

## 단계

1. 서버 백업 미리보기: `retention_of` 빼기(기존 시험 그대로 통과), 미리보기 셈 단위 시험, API 시험(FakeStorage). → `cargo test -p orbivisor-api backup_job`
2. 서버 배치 미리보기: 순수 셈 단위 시험(부하 있는 모델), API 시험(위반·422·권한).
3. 서버 통신 확인: `check_path` 단위 시험(규칙·기본·주소 모름·저장 안 한 고침), API 시험.
4. 서버 경보 `capacity_runway` 값. 데이터 형식 지문 줄(응답 자료형만 — 같은 번호).
5. 웹: `gen:api`, 작성기 `view`(+ `always` — 브라우저 오류가 있어도 묻기), 백업 달력, 배치 미리보기, 경보 rail, 통신 확인 카드, 홈 줄. vitest.
6. 안내서(backup.md, ha.md, network.md, cluster.md 경보, web-ui.md).
7. 마무리: rebase, svc01 전체 시험, 합치기, CI, 실험실 배포·사진.

## 결과

- 서버: `backup_preview.rs`(+ `backup_jobs::retention_of`), `placement_preview.rs`(+ `placement_rules::with_rule`),
  `flow_simulate/path.rs`(`check_path`) + `security_groups::check_security_groups`, 경보 엔진 `runway_left`(값 = 남은 날). 경로표(`authz_routes`)에
  세 끝점. 데이터 형식 지문 같은 번호 1.
- 웹: `composer`의 `view`·`always`, `RetentionPreview`·`PlacementPreview`·`alerts/create/RulePreview`, `security-groups/PathCheck`, 홈 경보 줄
  (`groupAlerts`·`isDefaultRule`·`runwayDays`). 탭 막대는 그대로.
- 해 보다 알게 된 것: 새 정적 경로는 `authz_routes` 표에 없으면 admin도 403이다(표에 없는 경로는 거절). 배치 미리보기 단위 시험의 노드는
  아키텍처가 맞아야 목표가 된다.
