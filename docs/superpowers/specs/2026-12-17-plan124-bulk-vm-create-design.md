# 계획 124 설계 — 여러 VM 한꺼번에 만들기(묶음 만들기)

작성일: 2026-12-17
기준 트리: `023c04d1`(origin/main). 사용자 승인 2026-12-17.
상위 문서: 계획 71 VM 만들기 미리 확인(`POST /vm-checks`), 계획 73 선언형 적용 Task(`apply` — 받은 노드에서 처리기를 차례로 부름),
계획 65·107 IPAM(SDN·서브넷 있는 커널 네트워크), 계획 77-5 VM 만들기 한 화면(`vmBuilder`).

## 1. 목표와 지금 있는 것

VM 만들기 화면(`/vms/-new`)에서 **같은 모양의 VM을 여러 대(2~100) 한 번에** 만든다. 이름은 `web-{n}` 틀(시작 번호·0 채움 자리)로
짓고, 만들기 전에 **미리 보기 표**(대마다 이름·NIC 주소·놓일 노드·문제)를 보인다. 서버는 **묶음 API 하나 + Task 하나**로 모든 것을 먼저
검사하고(이름·주소·할당량 합계·권한) 차례로 만든다.

| 있는 것(코드로 확인) | 곳 |
|---|---|
| 한 대 만들기: 새 디스크마다 `POST /volumes`(이미지 복사는 `source`) → (영역이면) `POST /placement-rules` → `POST /vms` | 웹 `vmBuilder/model/requests.ts` `requests()`, 서버 `vms.rs` `create_vm`, `volumes.rs` `create_volume` |
| 만들기 미리 확인(만들 볼륨·규칙을 얹은 `prepare`, 문제를 자리마다) | `vm_checks.rs` `check_planned`, `vms.rs` `Planned`·`prepare_with` |
| NIC 주소: IPAM 네트워크(SDN, 서브넷 있는 bridge·vxlan — 계획 107)는 `prepare`가 빈 NIC에 가장 낮은 빈 주소를 채움, Raft가 겹침을 거절 | `ipam.rs` `assign`·`managed`·`is_ip_taken` |
| 서브넷 없는 커널 네트워크(LAN 다리)의 주소는 게스트 몫(DHCP) 또는 cloud-init 고정 주소 `cloud_init.networks[i]` `{ipv4: {mode: static, address, gateway}}` | `orbivisor-types/src/cloud_init.rs` `CloudInitNet`·`IpConfig` |
| cloud-init 호스트 이름은 비우면 VM 이름 | `CloudInit.hostname` |
| 할당량 사전 확인은 새 VM 여러 대(`count`)를 한 번에 셀 수 있음 | `quota.rs` `Change::Vm { count, usage }` |
| 배치 규칙 `soft-anti-affinity`(되도록 서로 다른 노드), 스케줄러가 규칙·부하로 노드를 고름 | `orbivisor-types/src/placement.rs` `RuleKind`, `scheduler.rs` `schedule_with` |
| 받은 노드에서 처리기를 사용자로 부르는 Task(계획을 메모리에 두고, 이어 가지 않음), 진행 `n/m …` | `declarative/apply.rs` `run`·`progress`·`wait_task`, `audit::as_principal` |
| Task 실패 코드·값(웹 "무엇이/왜/이렇게") | `orbivisor-types/src/task_failure.rs` `codes!` |

없는 것: 여러 대를 한 요청으로 검사·만드는 길, 이름 틀, LAN 고정 주소 범위 나누기, 노드에 고르게 나누기 선택.

## 2. 범위

| 포함 | 제외(§10) |
|---|---|
| `POST /vm-batch-checks`(미리 보기, 쓰지 않음) · `POST /vm-batches`(202 Task `vm-batch-create`) | 템플릿 배포(`/vms/{id}/clone`) 여러 대 — 템플릿 바탕은 한 대씩 |
| 이름 목록 2~100(웹·CLI가 틀 `{n}`·시작 번호·0 채움으로 펼침), 새 디스크는 VM마다 새 볼륨(빈 볼륨·이미지 복사) | 노드 로컬 풀 디스크를 노드마다 나눠 만들기(로컬 풀 디스크는 받은 노드에 생김 — 미리 보기 표가 보임) |
| 주소: IPAM 네트워크는 VM마다 자동, LAN(서브넷 없는 bridge·vxlan)은 DHCP(기본) 또는 **고정 IP 범위**(시작 주소/접두·게이트웨이 → 차례로 다음 빈 주소, cloud-init 고정) | IPv6 고정 범위(IPv4만), 범위 끝 주소 지정(시작 + 개수만) |
| **노드에 고르게 나누기**(기본 켬): 켜진 채 만드는 VM은 묶음 안 `soft-anti-affinity`로 노드를 고름, 규칙을 쓸 수 있는 사용자(admin)면 같은 규칙을 남김 | 묶음 자체를 리소스로 남기기(묶음 목록·묶음 지우기) |
| 한 Task가 대마다 볼륨 → VM 차례, 실패한 대는 그 대의 볼륨을 지우고 다음 대로, 만든 대는 남김, 끝에 실패 코드 `vm_batch_partial`(만든 수·실패 이름) | 실패한 대만 자동으로 다시(웹 "다시 만들기"가 남은 이름으로 다시 보냄) |
| 웹: 이름 칸 옆 **만들 개수**, 2 이상이면 이름 틀·시작 번호·자리, 만들기 → **미리 보기 창**(표·LAN 주소 방법·나누기·막는 문제), Task 진행, 다시 만들기 | 묶음 진행을 대마다 따로 보이는 화면(진행은 Task 단계 `3/10 web-03`) |
| CLI `vm create NAME --count N [--first 1] [--pad 2] [--new-disk POOL:GIB[:IMAGE]] [--static-ip nicN=A/P[,gw=G]] [--no-spread]`, `--dry-run`은 미리 보기 | Terraform 자원(VM 자원 종류는 그대로 — `count`는 Terraform 자체 기능) |

## 3. 자료형(orbivisor-types `vm_batch.rs`)

```jsonc
// POST /vm-batches · POST /vm-batch-checks 본문
{ "names": ["web-01", "web-02", "web-03"],     // 1~100, 서로 다름, 각각 VM 이름 규칙
  "labels": {},
  "spec": { /* POST /vms 의 spec. disks[].volume 은 "{name}-disk0" 처럼 {name} 자리를 써도 된다 */ },
  "volumes": [ { "name": "{name}-disk0", "spec": {…}, "source": {"volume": "rocky10"} } ],  // POST /volumes 본문, 16개까지, 이름에 {name} 필수(2대 이상)
  "static_ips": [ null, { "start": "192.168.0.150", "prefix": 24, "gateway": "192.168.0.1" } ],  // NIC 순번마다, LAN NIC만
  "spread": true }                                // 기본 참
```

- `{name}`은 그 대의 VM 이름으로 바뀐다(볼륨 이름·디스크 볼륨만). 그 밖의 `{`·`}`는 이름 검사에서 걸린다.
- 순수 함수: `expand_names(pattern, first, pad, count)`(틀에 `{n}`이 정확히 하나, 펼친 이름마다 VM 이름 규칙 — CLI가 씀, 웹은 같은 규칙의 TS),
  `fill(template, name)`, `static_addresses(range, count, used)`(접두 8~30, 시작이 서브넷 안·망 주소·브로드캐스트·게이트웨이 아님, 쓴 주소는
  건너뜀, 시작에서 4096개 안에서 못 채우면 오류).
- 답 `VmBatchCheck { ok, problems: [VmCheckProblem], rows: [{ name, ok, problems, node, start_node, ips: [[ip]], volumes: [name] }], spread_rule }`.
  `problems`의 자리는 `names`·`quota`·`static_ips.N`·`spread`, 줄의 문제 자리는 `POST /vm-checks`와 같다(`nics.0`·`disks.1`…).
- Task 종류 `TaskOp::VmBatchCreate { batch: Uuid, names: Vec<String> }`(대상 = 묶음 id, 계획은 받은 노드 메모리).

## 4. 검사(미리 보기와 만들기가 같은 함수)

1. 기능 `vm-batch`(모든 노드, 아니면 **409 `cluster_upgrading`** — 본문 검사보다 먼저), 개수 1~100·이름 겹침·볼륨 16개·`{name}` 없는 볼륨
   이름(2대 이상) → 400.
2. 대마다 `check_planned`(계획 71)를 **앞 대를 얹어** 돈다: 새 `Planned.vms`(앞 대의 MAC·주소·놓일 노드)가 `prepare_with`의 목록에 들어가므로
   MAC·IPAM 주소가 겹치지 않고, 스케줄러는 앞 대가 놓인 노드를 본다. 나누기면 `Planned.rules`에 묶음의 `soft-anti-affinity` 규칙(메모리)을 얹는다.
   대마다 할당량 검사는 끄고(3), 권한·첨부·이름·볼륨·주소·배치는 그대로.
3. **할당량은 합계로**: 모든 대의 사용량(새 볼륨 크기 포함)을 더해 `Change::Vm { count: N }` 한 번 — 넘으면 자리 `quota` 오류.
4. LAN 고정 범위: NIC가 IPAM 네트워크나 `user`면 400(`static_ip_managed`). 쓴 주소 = 그 네트워크를 쓰는 다른 VM의 `nics[i].ips`와
   cloud-init 고정 주소(`networks[i]`), 그리고 앞 대가 받은 주소. 모자라면 자리 `static_ips.N` 오류 `ip_exhausted`. 늘 경고
   `lan_unverified`: "서버는 클러스터가 아는 주소만 본다 — 회사망에서 비어 있는 범위인지 확인".
5. 나누기: 2대 이상이고 `spread`면 규칙 이름 `<첫 이름>-spread`. 규칙을 쓸 권한(루트 `cluster.admin`)이 없거나 그 이름이 있으면 경고
   `spread_rule_skipped`(만들 때만 나눔 — 나중의 켜기·균형 조정은 모른다). 로컬 풀 디스크면 노드가 디스크를 따른다(표에 그대로 보임).
6. cloud-init이 있으면 대마다 `hostname`을 비운다(= VM 이름). 평문 비밀번호는 **요청을 받을 때 한 번 SHA-512 crypt로** 바꾼다(메모리 계획에도
   평문을 두지 않음, 응답·Task·감사에 없음).

## 5. 만들기(Task `vm-batch-create`)

- `POST /vm-batches`: 4의 검사 → 오류가 있으면 **409 `vm_batch_invalid`**(`details` = 미리 보기 답, 아무것도 만들지 않음). 끝나지 않은 묶음 Task가
  클러스터에 3개면 **409 `too_many_batches`**. 통과하면 계획(주체·출처·대마다 요청)을 받은 노드 메모리에 두고 Task를 받은 노드에 만든다(202).
- Task는 `apply`와 같은 틀: 계획을 가져가(한 번만), **만든 사용자로**(`as_principal` — 처리기가 권한을 다시 본다) 대마다
  1. 진행 `i/N 이름`, 2. 새 볼륨마다 `create_volume` 처리기 → 그 Task를 기다림, 3. 나누기·켜짐이면 묶음 규칙으로 노드를 골라 `spec.node`에,
  4. `create_vm` 처리기(주소는 그때 IPAM이 채움, Raft 겹침이면 다시 고름), 5. 감사 줄 `vm-batch.create`(성공)·`vm-batch.failed`(이유).
  한 대가 실패하면 그 대가 만든 볼륨을 지우고(그 Task를 기다림) **다음 대로 간다**. 첫 대 앞에 나누기 규칙(admin)을 만든다.
- 끝: 모두 되면 성공. 아니면 실패 코드 `vm_batch_partial { created, failed, total, reason }`(첫 이유). 노드가 도중에 다시 시작하면 계획이 없어
  `vm_batch_expired` — 만든 대는 남는다. 웹은 VM 목록에 없는 이름만 골라 **다시 만들기**(같은 본문 + 남은 이름 — LAN 주소는 그때 다시 빈 주소로).

## 6. API·CLI·웹

| 할 일 | API | CLI |
|---|---|---|
| 미리 보기 | `POST /vm-batch-checks` → 200 `VmBatchCheck`(감사에 적지 않음 — `vm-checks`와 같음) | `vm create web-{n} --count 3 --dry-run` |
| 만들기 | `POST /vm-batches` → 202 Task, 409 `vm_batch_invalid`·`too_many_batches`·`cluster_upgrading` | `vm create web-{n} --count 3 --new-disk local:8:rocky10 --nic lan --static-ip nic0=192.168.0.150/24,gw=192.168.0.1 [--start]` |

- 경로표: 두 끝점 모두 `Handler`(대상 폴더 `vm.create`, NIC `network.assign`, 풀 `storage.allocate` — `POST /vms`·`/volumes`와 같은 처리기 검사).
- CLI: 이름에 `{n}`이 있고 `--count`가 있으면 묶음(`--first` 기본 1, `--pad` 기본 개수의 자릿수). `--disk`(있는 볼륨)는 묶음에서 받지 않음.
  `--new-disk POOL:GIB[:IMAGE]`는 `{name}-diskK`. Task를 기다리며 `3/10 web-03`을 찍고, 실패면 만든 수·실패 이름과 끝 코드 1.
- 웹(VM 만들기 한 화면):
  - 이름 칸 아래 **만들 개수**(1~100, 기본 1). 2 이상이면 이름 칸이 **이름 틀**(`{n}` 없으면 끝에 `-{n}`을 붙여 보임), **시작 번호**, **자릿수**(자동·1~4),
    펼친 첫·끝 이름 보기. 새 디스크 이름은 `{name}-diskK`로 따라감(직접 고친 디스크 이름·있는 볼륨 디스크·템플릿 바탕은 막는 문제).
  - 만들기 → **미리 보기 창**: LAN NIC마다 **DHCP / 고정 IP 범위**(시작 주소·접두·게이트웨이 — DNS는 cloud-init 칸) + 노란 경고, **노드에 고르게 나누기**
    (기본 켬), 표(이름·NIC 주소·놓일 노드·문제, 문제 있는 줄 빨강), 위쪽에 묶음 문제(할당량 합계·주소 모자람). 문제가 있으면 만들기 막힘.
  - 만들면 Task 알림(`VM 3대 만들기 — web-01 … web-03`), VM 목록으로. 실패로 끝나면 창이 "만든 2대 / 못 만든 1대(web-03): 이유"와 **다시 만들기**.
- 감사 이름: `POST /vm-batches` "VM 여러 대 만들기", `POST /vm-batch-checks` "VM 여러 대 만들기 미리 확인", 시스템 줄 `vm-batch.create`·`vm-batch.failed`.

### 6.1 IP 지도 고르기(2026-12-17 사용자 더함)

고정 주소를 넣는 칸(VM 만들기 NIC 주소 — IPAM 네트워크, 묶음 미리 보기의 LAN 고정 범위 시작)에 **IP 지도** 단추. 서브넷의 주소마다 칸 하나
(/22 = 1024칸까지, 더 크면 /24 덩어리를 먼저 고름), 칸 상태: 쓰는 중(VM NIC 주소·cloud-init 고정 주소·라우터·유동 IP·부하 분산기),
예약(망 주소·브로드캐스트·게이트웨이), 빈 주소. 칸에 올리거나 고르면 `.37 / 192.168.0.37`과 쓰는 VM 이름(볼 수 있는 VM만 — 아니면 "쓰는 중").
빈 칸을 누르면 칸이 채워진다. 묶음이면 고른 시작에서 차례로 잡힐 N개를 밝히고, 그 사이 쓰는 주소는 건너뛴다는 것을 보인다. "클러스터가 아는
주소만 보인다" 안내.

- 서버: `GET /networks/{key}/ip-map?cidr=…`(네트워크 읽기 권한 — 경로표 `Read(Network)`): `{cidr, gateway, used: [{ip, vm?, kind}]}` —
  IPAM 네트워크는 서브넷(cidr 생략 가능), LAN은 `cidr` 필수(접두 /16~/30, IPv4). 읽기 전용이라 섞인 판 검사는 없다(옛 노드로 가면 404 — 웹은
  지도 단추를 숨김이 아니라 "이 서버는 지도를 모름"으로 알림).

## 7. 섞인 판

기능 상수 `vm-batch`. 옛 노드는 Task 종류 `vm-batch-create`를 풀지 못하므로 모든 노드가 알릴 때만 받는다 — `POST /vm-batches`·`/vm-batch-checks`는
본문 검사보다 먼저 **409 `cluster_upgrading`**. `upgrade.rs`의 섞인 판 단계에 `POST /vm-batches` 409를 넣고 `MIXED_CHECKED`에 더한다. 새 칸·종류는
없다(데이터 형식 번호 그대로). 되돌리기 전에 끝나지 않은 묶음 Task가 없어야 한다(있으면 실패로 끝남 — 계획이 메모리에만 있음).

## 8. 보안

| 위협 | 막는 것 |
|---|---|
| 권한 넘기(묶음으로 한 대 만들기보다 많이) | 같은 검사: 대마다 `check_planned`(폴더 `vm.create`·NIC `network.assign`·풀 `storage.allocate`·CPU 플래그·NUMA 권한), Task도 같은 사용자로 처리기를 불러 **다시 본다**. 나누기 규칙은 규칙 쓰기 권한이 있을 때만 남긴다 |
| 할당량 우회(한 대씩은 되지만 합치면 넘침) | 합계로 한 번(`count: N`) + 대마다 만들 때 상태 머신이 다시 막음(경쟁에서 지키는 쪽) |
| 서비스 거부(큰 묶음·연속 묶음) | 한 요청 100대, 볼륨 16개/대, 끝나지 않은 묶음 Task 클러스터에 3개(409), 미리 보기도 100대 상한, LAN 범위 훑기 4096 주소 상한, 본문 크기는 기존 API 상한 |
| 이름 틀 주입 | 서버는 펼친 **이름 목록**만 받는다(틀을 풀지 않음). 이름·볼륨 이름은 각각 기존 규칙(`check_name`·`check_volume_name`)으로, `{name}` 바꾸기 뒤에 검사 |
| 주소 가로채기(LAN 게이트웨이·DNS 주소를 VM에) | 고정 범위는 망 주소·브로드캐스트·게이트웨이를 건너뛰고 IPv4 /8~/30만. IPAM 네트워크에는 고정 범위를 받지 않음(그쪽은 기존 공급자 주소 검사 그대로). LAN 겹침은 클러스터가 아는 주소만 본다는 경고 |
| 비밀 새어 나감 | cloud-init 평문 비밀번호는 받자마자 crypt 해시, 계획(메모리)·Task·감사·미리 보기 답 어디에도 평문 없음(미리 보기는 한 대 미리 보기처럼 해시하지 않고 검사만) |
| 감사 | 묶음 요청 한 줄(이름 수·첫·끝 이름) + 대마다 `vm-batch.create`/`vm-batch.failed`(사용자·Task id), 볼륨·VM은 처리기 길이라 설정 이력에 남음 |

### 8.1 보안 리뷰 반영(머지 전)

| # | 무게 | 찾은 것 | 고침 |
|---|---|---|---|
| 1 | 중 | 실패한 대의 볼륨 지우기가 처리기를 바로 불러 경로표 권한을 건너뛰고, 이름으로 다시 찾아 그사이 같은 이름의 남의 볼륨을 지울 수 있음 | 만들기 Task 대상 id를 들고 id·이름이 같을 때만, 만든 사용자의 풀 `storage.allocate`를 보고 지움 |
| 2 | 낮-중 | 묶음 한도를 검사 전에 세어 동시 요청이 함께 지나감, 클러스터 한도 하나라 한 사용자가 막을 수 있음, 계획 저장소가 차면 남의 계획을 밀어냄 | 한도 다시 세기·계획·Task를 한 잠금 안에서, 사용자마다 2개, 가득 차면 거절 |
| 3 | 낮-중 | 미리 보기의 LAN 고정 범위가 네트워크 권한 전에 셈해 볼 수 없는 네트워크의 쓰는 주소·서브넷 유무가 드러남 | 고정 범위를 주는 NIC의 네트워크에 `network.assign`(없으면 403, 못 보면 404)을 먼저 봄 |
| 4 | 낮 | 볼륨 만들기·지우기·남긴 규칙의 감사 줄 없음 | `vm-batch.volume`·`vm-batch.volume-delete`·`vm-batch.rule` |
| 5 | 낮 | 100대 미리 보기를 한 사용자가 겹쳐 돌릴 수 있음 | 사용자마다 검사 한 줄(미리 보기·만들기) |
| 6 | 낮 | 고정 주소를 만들 때 다시 보지 않음 | 대마다 만들기 직전 다시 보고 `ip_in_use` |
| 7 | 낮 | 나누기 규칙이 실패한 VM 이름까지 남음 | 끝난 뒤 만든 대(둘 이상)로만 규칙을 남김 |

## 9. 시험

- 순수: 이름 펼치기(자리·시작 번호·잘못된 틀), `{name}` 채우기, 고정 주소 나누기(건너뛰기·게이트웨이·브로드캐스트·모자람·4096 상한·접두 범위).
- API(FakeStorage): 미리 보기 3대 — 서로 다른 MAC·SDN 주소(앞 대를 봄)·이름 겹침·할당량 합계 넘침(한 대씩은 됨)·LAN 고정 범위(다른 VM의
  cloud-init 주소 건너뜀)·볼륨 이름 `{name}` 없음 400·101대 400·권한 없는 폴더 403. 만들기 — Task가 볼륨·VM을 만들고 진행을 씀, 한 대 실패면
  나머지는 만들고 `vm_batch_partial`, 끝나지 않은 묶음 3개면 409, 평문 비밀번호가 Task·VM에 없음, 섞인 판 409.
- 웹(vitest): 이름 틀 펼치기, 묶음 본문(디스크 `{name}`·고정 범위), 미리 보기 창(문제 막음·다시 만들기 이름), 개수 칸.
- 실험실: SDN 네트워크 3대(주소 서로 다름)·bridge DHCP 3대·고정 범위, 나누기 확인, 화면 찍기.

## 10. 한계

- 템플릿 바탕 여러 대, 로컬 풀 디스크의 노드 나누기, IPv6 고정 범위, 묶음 리소스(목록·한꺼번에 지우기)는 뺐다.
- LAN 고정 범위는 클러스터 밖 장비를 모른다(ARP 확인 없음 — 경고로 알림).
- 미리 보기의 IPAM 주소와 놓일 노드는 예상이다(그사이 다른 요청이 가져가면 만들 때 다른 주소·노드가 된다).
- 계획은 받은 노드 메모리에 있다: 그 노드가 도중에 다시 시작하면 남은 대는 만들지 않는다(만든 대는 남고 다시 만들기로 잇는다).
