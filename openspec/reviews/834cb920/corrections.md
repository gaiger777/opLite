# 요구사항 77개 보완 결과

2026-12-28 · main `834cb920` · [검토 당시 판정표](requirements.tsv) · [705개 후보 재검증](README.md) · [스펙과 차이 대장](../../README.md)

**47개 스펙의 77개 요구사항을 모두 보완했다.** 기존 요구사항의 제목과 수는 유지했다. 규칙과 시나리오를 함께 수정한 항목은 76개다.
`R203`은 기존 규칙을 유지하고 watchdog 인수 시 확인할 대상을 시나리오와 근거 표에 보완했다.

| 항목 | 보완 전 | 보완 후 |
|---|---:|---:|
| 스펙 | 216 | 216 |
| 요구사항 | 5,296 | 5,296 |
| 시나리오 | 16,701 | 16,787 |
| 반영이 남은 요구사항 | 77 | 0 |

## 읽는 법

- 번호는 문서 커밋 `bcdbc0d2`에서 `보완 필요`로 판정한 항목과 같다. 해당 판정표의 위치와 판정은 당시 기록으로 보존했다. 제목을 누르면 보완한 요구사항으로 이동한다.
- **근거**는 규칙의 핵심을 직접 단언하는 시험이 있는 경우 `시험`(66개), 코드로 확인한 경우 `코드`(11개)다. `＊`가 붙은 8개는 실장비 확인이 남아 있다.
  실장비 확인 대상은 `R091`·`R211`·`R218`·`R222`·`R494`·`R497`·`R498`·`R501`이다. 각 근거는 요구사항 단위다. 시험에서 다루지 않는 예외는 해당 스펙의 확인 메모에 구분했다. **증가**는 시나리오 순증 수다. 0인 항목도 기존 시나리오를 고쳤다.
- `R055`의 복원 사전 계산 차이는 `Q-1958`에 남겼다. `R165`·`R270`에서 확인한 두 대상은 `Q-923`의 범위에서 제외했다. 두 응답의 예행과 실제 저장을 구분했다.
  `R498`의 보호 중 크래시 시험은 `crates/orbivisor-reconciler/tests/ft.rs`에 있다.
- `vm-ft`의 보조 노드 권한 설명과 `folder-members`의 `Q-923` 참조도 정리했다. 이 두 문서는 47개 대상 스펙 집계에서 제외했다. 제품 코드와 주 계약의 소유권은 그대로다.

## 항목별 반영 결과

| 번호 | 스펙 · 요구사항 | 반영 내용 | 근거 | 증가 |
|---|---|---|---|---:|
| R021 | `alert-rules` · [모든 노드가 규칙을 풀 수 있을 때만 저장한다](../../specs/alert-rules/spec.md#requirement-모든-노드가-규칙을-풀-수-있을-때만-저장한다) | 이중화 경보가 한 개이거나 조건 트리에 들어갈 때 모든 노드와 롤백 대상 판의 기능을 확인한다. | 시험 | 1 |
| R023 | `alert-rules` · [노드·VM 거르기는 뜻이 있는 조건에만 받는다](../../specs/alert-rules/spec.md#requirement-노드vm-거르기는-뜻이-있는-조건에만-받는다) | 이중화 경보 세 종류는 VM으로 거를 수 있고 노드로는 거를 수 없다. | 시험 | 1 |
| R025 | `alerts` · [일이 일어난 자리가 5초마다 평가한다](../../specs/alerts/spec.md#requirement-일이-일어난-자리가-5초마다-평가한다) | 이중화 경보는 각 노드가 따로 평가하지 않고 리더가 클러스터 상태를 보고 평가한다. | 코드 | 1 |
| R049 | `backup-api` · [모든 노드가 기능을 알 때만 세션을 연다](../../specs/backup-api/spec.md#requirement-모든-노드가-기능을-알-때만-세션을-연다) | 이중화 편집 제한이 적용되면 백업·복원 세션 작업을 만들지 않고 `ft_active`로 거절한다. | 시험 | 2 |
| R053 | `backup-copies` · [받은 VM 스펙은 이 클러스터에 맞게 고쳐 적는다](../../specs/backup-copies/spec.md#requirement-받은-vm-스펙은-이-클러스터에-맞게-고쳐-적는다) | 다른 클러스터에서 풀이나 저장소로 받은 백업 사본에는 원본의 이중화 설정을 남기지 않는다. | 시험 | 1 |
| R055 | `backup-restore` · [폴더 할당량을 요청 때 본다](../../specs/backup-restore/spec.md#requirement-폴더-할당량을-요청-때-본다) | 일반 백업의 폴더 한도 검사와 이중화 백업의 사전 계산 의심 사례 `Q-1958`을 분리했다. | 시험 | 0 |
| R056 | `backup-restore` · [새 VM은 원본의 MAC·노드·HA·예약·복제·GPU 장치를 물려받지 않는다](../../specs/backup-restore/spec.md#requirement-새-vm은-원본의-mac노드ha예약복제gpu-장치를-물려받지-않는다) | 일반 복원은 새 VM에서 이중화 설정과 원본 노드 지정을 지우고 전원을 끈 상태로 만든다. | 시험 | 1 |
| R062 | `backup-store-dr` · [가져온 백업은 원래 클러스터의 폴더와 복제 대상을 버린다](../../specs/backup-store-dr/spec.md#requirement-가져온-백업은-원래-클러스터의-폴더와-복제-대상을-버린다) | 저장소 스캔으로 새 백업을 만들 때는 이중화 설정을 빼고, 기존 실패 기록을 복구할 때는 VM 스펙을 다시 쓰지 않는다. | 시험 | 2 |
| R091 | `cluster-restore` · [다른 노드에서 도는 VM은 도는 노드가 적고 두 번 켜지 않는다](../../specs/cluster-restore/spec.md#requirement-다른-노드에서-도는-vm은-도는-노드가-적고-두-번-켜지-않는다) | 정상 보조가 실행하는 QEMU는 다른 노드에서 실행된 VM으로 `running_on`에 기록하지 않는다. | 시험＊ | 1 |
| R098 | `cluster-upgrade` · [꺼진 노드나 끝나지 않은 일이 있으면 시작하지 않는다](../../specs/cluster-upgrade/spec.md#requirement-꺼진-노드나-끝나지-않은-일이-있으면-시작하지-않는다) | 끝나지 않은 `vm-ft-protect` 작업도 업그레이드를 막으며, 작업 종류는 중복 없이 정렬한다. | 코드 | 1 |
| R100 | `cluster-upgrade` · [시작을 막지 않는 사정은 주의로 알린다](../../specs/cluster-upgrade/spec.md#requirement-시작을-막지-않는-사정은-주의로-알린다) | 업그레이드와 롤백의 기준 판 선택, 상태 백업 경고의 시간 기준, 건너뛴 판 검사를 구분했다. | 코드 | 1 |
| R104 | `cluster-upgrade` · [계획은 노드마다 예상 시간을 알린다](../../specs/cluster-upgrade/spec.md#requirement-계획은-노드마다-예상-시간을-알린다) | 보조로 인계할 수 있는 VM은 5초로 추정하며, 다시 옮기는 시간도 계획에 반영한다. | 시험 | 1 |
| R111 | `cluster-upgrade` · [건강이 5초 이어져야 유지보수를 푼다](../../specs/cluster-upgrade/spec.md#requirement-건강이-5초-이어져야-유지보수를-푼다) | 롤백 후에는 시작 시 공지한 기능과 대상 판이 지원하는 기능의 교집합을 확인한다. | 시험 | 1 |
| R117 | `cluster-upgrade` · [끝나면 한 줄 요약을 남긴다](../../specs/cluster-upgrade/spec.md#requirement-끝나면-한-줄-요약을-남긴다) | 롤백 완료 시 요약과 감사 기록에 남는 판, 노드 수, 이동 수와 경과 분을 명시했다. | 시험 | 1 |
| R121 | `cold-move` · [이동 정책은 라이브로 옮길 수 없는 VM에만 쓴다](../../specs/cold-move/spec.md#requirement-이동-정책은-라이브로-옮길-수-없는-vm에만-쓴다) | 비우기 중 보호 대기 조건과 시간 한도, 보조 인계 실패 사유, 자동 복귀 제외를 명시했다. | 시험 | 1 |
| R139 | `declarative-compare` · [레이블은 얹되 Terraform은 통째로 맡는다](../../specs/declarative-compare/spec.md#requirement-레이블은-얹되-terraform은-통째로-맡는다) | 선언과 Terraform으로 레이블을 바꿔도 `orbivisor.io/ft-vm`은 서버에 있던 값만 유지한다. | 시험 | 1 |
| R142 | `disk-encryption` · [VM 고치기는 암호화 상태를 바꾸지 않는다](../../specs/disk-encryption/spec.md#requirement-vm-고치기는-암호화-상태를-바꾸지-않는다) | 이중화 VM의 암호화 설정 충돌은 기존 암호화 값을 복원하기 전에 검사한다. | 시험 | 1 |
| R149 | `dpm` · [다른 일을 맡은 노드는 끄지 않는다](../../specs/dpm/spec.md#requirement-다른-일을-맡은-노드는-끄지-않는다) | 절전 대상에서 뺄 보조는 기록을 우선하고 지정값을 다음에 본다. 전원이 꺼진 경우도 포함한다. | 시험 | 1 |
| R153 | `dr-runs` · [실행을 바꾸는 동작은 루트 관리자와 모든 노드의 기능을 요구한다](../../specs/dr-runs/spec.md#requirement-실행을-바꾸는-동작은-루트-관리자와-모든-노드의-기능을-요구한다) | 롤백 대상 판이 `dr-plans`를 지원하지 않으면 복구 계획을 찾기 전에 실행 요청을 거절한다. | 시험 | 1 |
| R154 | `effective-permissions` · [본문이 가리키는 객체도 그 객체의 권한으로 본다](../../specs/effective-permissions/spec.md#requirement-본문이-가리키는-객체도-그-객체의-권한으로-본다) | 보조 노드를 직접 지정할 때 VM의 `vm.migrate`를 확인한다. 풀 지정 여부에 따른 `storage.allocate` 검사와 공용 풀 예외를 구분했다. | 시험 | 2 |
| R161 | `fleet-view` · [요약은 답하는 노드가 아는 클러스터 전체를 센다](../../specs/fleet-view/spec.md#requirement-요약은-답하는-노드가-아는-클러스터-전체를-센다) | 여러 클러스터의 요약에서 공통 기능은 진행 중인 롤백 대상 판이 지원하는 범위로 제한한다. | 시험 | 1 |
| R165 | `floating-ips` · [붙이려면 대상 VM의 설정 권한이 있어야 한다](../../specs/floating-ips/spec.md#requirement-붙이려면-대상-vm의-설정-권한이-있어야-한다) | 유동 IP 대상 VM을 볼 수 없으면 요청한 VM id로 404를 응답하고 기존 연결은 바꾸지 않는다. | 코드 | 0 |
| R184 | `ha-checks` · [그 노드에서 검사가 영향을 주는 HA VM에만 대응한다](../../specs/ha-checks/spec.md#requirement-그-노드에서-검사가-영향을-주는-ha-vm에만-대응한다) | HA 상태 검사 실패 시 보호 중이거나 덧씌움이 남은 VM은 대응과 비HA 집계에서 모두 뺀다. | 시험 | 1 |
| R185 | `ha-checks` · [노드는 끄기 요청을 받으면 디스크를 놓은 뒤에 VM을 넘긴다](../../specs/ha-checks/spec.md#requirement-노드는-끄기-요청을-받으면-디스크를-놓은-뒤에-vm을-넘긴다) | 이중화가 실행 주체를 정하는 VM의 이전 `evict` 요청은 종료나 디스크 해제 없이 지운다. | 시험 | 1 |
| R190 | `ha-flap` · [미리 옮기기는 켰을 때만 켜진 HA VM에 한다](../../specs/ha-flap/spec.md#requirement-미리-옮기기는-켰을-때만-켜진-ha-vm에-한다) | 노드 불안정으로 미리 옮길 후보에서 보호 중이거나 덧씌움이 남은 VM을 뺀다. | 코드 | 1 |
| R192 | `ha-groups` · [더 우선인 노드가 돌아오면 라이브 마이그레이션으로 되돌린다](../../specs/ha-groups/spec.md#requirement-더-우선인-노드가-돌아오면-라이브-마이그레이션으로-되돌린다) | 우선 노드 복귀 대상에서 `spec.ft`가 남은 VM을 뺀다. 보호 전과 일시 해제 상태도 포함한다. | 시험 | 1 |
| R201 | `ha-recovery` · [HA VM을 켤 때 복구용 자리를 남긴다](../../specs/ha-recovery/spec.md#requirement-ha-vm을-켤-때-복구용-자리를-남긴다) | 복구 용량 계산에 보조의 실행분과 체크포인트를 반영하고 중복 노드·큰 페이지·자원 한도 조건을 구분했다. | 시험 | 1 |
| R202 | `ha-recovery` · [리스를 잃은 노드는 자기 HA VM을 끈다](../../specs/ha-recovery/spec.md#requirement-리스를-잃은-노드는-자기-ha-vm을-끈다) | 리스 만료 시 상대와의 연락, 단독 실행 요청, 출력 차단과 디스크 위치를 확인한다. 정상 보조의 미배정 경고 예외도 구분했다. | 시험 | 2 |
| R203 | `ha-recovery` · [sanlock의 wdmd가 도는 노드는 wdmd로 watchdog를 나눠 쓴다](../../specs/ha-recovery/spec.md#requirement-sanlock의-wdmd가-도는-노드는-wdmd로-watchdog를-나눠-쓴다) | 감시 장치 인수 전 실행 목록과 개별 종료 확인 대상에서 이중화 상태에 따른 예외를 구분했다. | 시험 | 1 |
| R205 | `ha-recovery` · [게스트 감시는 답하다 멈춘 게스트를 다시 켠다](../../specs/ha-recovery/spec.md#requirement-게스트-감시는-답하다-멈춘-게스트를-다시-켠다) | 강제 종료 전에 짝을 풀고 소유권을 다시 확인한다. 상대가 이어 갔다면 크래시로 세지 않는다. | 시험 | 1 |
| R207 | `ha-simulation` · [받는 노드의 넘침과 메모리 위험을 따로 적는다](../../specs/ha-simulation/spec.md#requirement-받는-노드의-넘침과-메모리-위험을-따로-적는다) | 장애 모의에서 보조의 vCPU·체크포인트·보통 메모리를 더하되 복구된 주와 보조의 자리는 중복 계산하지 않는다. | 시험 | 1 |
| R211 | `ha-simulation` · [장애 미리보기는 장애 하나를 모의 시계로 돌린다](../../specs/ha-simulation/spec.md#requirement-장애-미리보기는-장애-하나를-모의-시계로-돌린다) | 장애 미리보기에는 실행 희망 상태와 실제 상태가 모두 실행 중이고, 노드를 알 수 있으며 이중화가 실행 주체를 정하지 않는 VM만 넣는다. | 시험＊ | 1 |
| R218 | `hardened-vm` · [도는 VM도 강화를 켜고 끈다](../../specs/hardened-vm/spec.md#requirement-도는-vm도-강화를-켜고-끈다) | 강화 설정 충돌로 인한 `ft_conflict`와 이중화 중의 편집 제한에 따른 `ft_active`를 구분했다. | 코드＊ | 2 |
| R222 | `home-usage` · [한도가 있으면 할당은 켜기로 된 VM을 할당 가능으로 나눈 것이다](../../specs/home-usage/spec.md#requirement-한도가-있으면-할당은-켜기로-된-vm을-할당-가능으로-나눈-것이다) | 전체 VM 할당은 꺼진 VM의 보조도 센다. 주 노드가 비었거나 보조와 같은 경우의 계산을 구분했다. | 시험＊ | 1 |
| R230 | `host-trust` · [위트니스가 아닌 모든 노드가 기능을 알려야 켠다](../../specs/host-trust/spec.md#requirement-위트니스가-아닌-모든-노드가-기능을-알려야-켠다) | 호스트 신뢰 설정 저장 시 위트니스를 포함한 전체 노드와 롤백 대상 판의 기능 지원을 확인한다. | 시험 | 1 |
| R256 | `live-nic-ip` · [켜진 VM의 주소를 바꾸면 옛 주소를 함께 받는 전환을 둔다](../../specs/live-nic-ip/spec.md#requirement-켜진-vm의-주소를-바꾸면-옛-주소를-함께-받는-전환을-둔다) | 실행 중 주소 변경으로 이전 IP를 기록하는 조건에 이중화 편집 제한이 없다는 전제를 추가했다. | 시험 | 0 |
| R259 | `live-nic-ip` · [QEMU가 안정되게 도는 VM만 켜진 채 주소를 바꾼다](../../specs/live-nic-ip/spec.md#requirement-qemu가-안정되게-도는-vm만-켜진-채-주소를-바꾼다) | 이중화 편집 제한이 있으면 주소 전환을 계산하기 전에 거절하고 새 전환 기록을 만들지 않는다. | 시험 | 1 |
| R262 | `live-restore` · [Task는 빈 대상 볼륨과 켜진 VM을 자기 노드에 만든다](../../specs/live-restore/spec.md#requirement-task는-빈-대상-볼륨과-켜진-vm을-자기-노드에-만든다) | 라이브 복원은 실행 노드를 지정하고 전원을 켜지만 원본 이중화 설정은 지운다. | 시험 | 1 |
| R270 | `load-balancers` · [새 멤버는 그 멤버의 VM이나 네트워크의 권한을 요구한다](../../specs/load-balancers/spec.md#requirement-새-멤버는-그-멤버의-vm이나-네트워크의-권한을-요구한다) | 멤버 설정이 유효하고 VM 권한 검사가 필요한 경우, 보이지 않는 VM의 404에는 요청한 id를 쓴다. | 시험 | 1 |
| R271 | `load-balancers` · [VM을 고쳐 멤버 NIC의 네트워크가 바뀌면 출발 주소를 다시 고른다](../../specs/load-balancers/spec.md#requirement-vm을-고쳐-멤버-nic의-네트워크가-바뀌면-출발-주소를-다시-고른다) | 이중화 제한으로 멤버 NIC 변경을 거절하면 상태 확인용 출발 주소도 다시 고르지 않는다. | 시험 | 1 |
| R275 | `local-replication` · [복제할 수 없는 동안은 회차를 만들지 않는다](../../specs/local-replication/spec.md#requirement-복제할-수-없는-동안은-회차를-만들지-않는다) | 보호 시작 작업이 끝나지 않은 VM에는 새 정기 복제 작업을 만들지 않는다. | 시험 | 1 |
| R283 | `login-sessions` · [세션 공유를 모르는 노드가 있으면 로그인한 노드에서만 쓴다](../../specs/login-sessions/spec.md#requirement-세션-공유를-모르는-노드가-있으면-로그인한-노드에서만-쓴다) | 롤백 대상 판이 공유 세션을 지원하지 않으면 새 세션은 로그인한 노드의 메모리에만 둔다. | 시험 | 1 |
| R294 | `node-fencing` · [리더는 리스가 끝난 HA 노드의 전원을 한 번 끈다](../../specs/node-fencing/spec.md#requirement-리더는-리스가-끝난-ha-노드의-전원을-한-번-끈다) | 노드 전원 차단 판단에서 이중화가 맡은 VM을 빼고, 다른 HA VM이 있으면 별도로 판단한다. | 시험 | 1 |
| R312 | `node-maintenance` · [hard affinity 묶음은 한 노드로 함께 간다](../../specs/node-maintenance/spec.md#requirement-hard-affinity-묶음은-한-노드로-함께-간다) | 함께 옮겨야 하는 VM에 이중화 설정이 있으면 묶음 이동을 시작하지 않는다. 대상 선택과 비우기의 오류 표현을 구분했다. | 시험 | 1 |
| R315 | `node-maintenance` · [다시 나타난 VM을 끝없이 옮기지 않는다](../../specs/node-maintenance/spec.md#requirement-다시-나타난-vm을-끝없이-옮기지-않는다) | 비우기는 이전 이동 기록을 검사하기 전에 보조 인계를 시도하며, 같은 작업에서 실패한 인계를 반복하지 않는다. | 코드 | 1 |
| R329 | `numa-pinning` · [자리가 있는 노드에서만 켠다](../../specs/numa-pinning/spec.md#requirement-자리가-있는-노드에서만-켠다) | NUMA 배치 계산은 현재 보조를 우선하고 기록이 없으면 지정한 보조를 쓴다. 꺼진 VM의 보조는 세지 않는다. | 시험 | 1 |
| R343 | `placement-scoring` · [사용률은 30초 안의 요약과 할당으로 센다](../../specs/placement-scoring/spec.md#requirement-사용률은-30초-안의-요약과-할당으로-센다) | 노드 요약 30초와 VM 부하 5분의 차이, 보조의 할당과 실제 사용량 보정, 목록이 256개로 찼을 때의 예외를 구분했다. | 시험 | 1 |
| R348 | `qemu-isolation` · [격리는 노드가 시작할 때 한 번 정해 그 뒤에 띄우는 QEMU에 건다](../../specs/qemu-isolation/spec.md#requirement-격리는-노드가-시작할-때-한-번-정해-그-뒤에-띄우는-qemu에-건다) | 이중화 보조를 새로 띄울 때도 전용 사용자와 샌드박스 설정을 적용한다. 기존 QEMU에 다시 붙을 때는 격리 방식을 유지한다. | 코드 | 1 |
| R369 | `security-groups` · [실행 중인 VM의 그룹은 Task 없이 바꾼다](../../specs/security-groups/spec.md#requirement-실행-중인-vm의-그룹은-task-없이-바꾼다) | 보안 그룹만 바꿔도 이중화 편집 제한이 있으면 거절한다. 허용 시에는 핫플러그 작업이 없다. | 시험 | 1 |
| R374 | `shared-disks` · [스냅샷이 있거나 템플릿이 쓰는 볼륨은 공유로 바꾸지 않는다](../../specs/shared-disks/spec.md#requirement-스냅샷이-있거나-템플릿이-쓰는-볼륨은-공유로-바꾸지-않는다) | 공유 디스크로 바꿀 때 이중화 편집 제한을 템플릿 여부와 VM 스냅샷보다 먼저 검사한다. | 코드 | 1 |
| R386 | `shared-lvm` · [켜진 채 남은 LV는 정리가 끈다](../../specs/shared-lvm/spec.md#requirement-켜진-채-남은-lv는-정리가-끈다) | 이중화 사본과 덧씌움에 남은 볼륨은 작업이 없어도 공유 LVM의 논리 볼륨을 켜 둔다. | 시험 | 1 |
| R407 | `templates-clones` · [꺼지고 딸린 것이 없는 VM만 템플릿으로 바꾼다](../../specs/templates-clones/spec.md#requirement-꺼지고-딸린-것이-없는-vm만-템플릿으로-바꾼다) | 템플릿 전환 시 일반 변환의 `ft_conflict`와 게스트 도구 설치 작업 생성 시의 `ft_active`를 구분했다. | 시험 | 1 |
| R409 | `templates-clones` · [복제는 지정한 스냅샷이나 현재 상태를 쓴다](../../specs/templates-clones/spec.md#requirement-복제는-지정한-스냅샷이나-현재-상태를-쓴다) | 보호를 잠시 풀어도 설정이 남아 있으면 복제 작업을 만들 때 거절한다. | 시험 | 1 |
| R410 | `templates-clones` · [새 VM은 정체와 배치를 새로 받는다](../../specs/templates-clones/spec.md#requirement-새-vm은-정체와-배치를-새로-받는다) | 새 복제 VM은 스냅샷 예약과 복제 대상, 이중화 설정을 물려받지 않는다. | 시험 | 1 |
| R426 | `update-bundles` · [CLI는 묶음과 업그레이드를 구분해 요청한다](../../specs/update-bundles/spec.md#requirement-cli는-묶음과-업그레이드를-구분해-요청한다) | CLI의 롤백 열은 읽지 못한 기록 수를 손실 수보다 먼저 표시하고 `more`는 더하지 않는다. | 코드 | 1 |
| R445 | `vm-config` · [guest_os는 Arm용 Windows의 장치를 정한다](../../specs/vm-config/spec.md#requirement-guest_os는-arm용-windows의-장치를-정한다) | 게스트 OS 변경에서 이중화 편집 제한은 실행 상태보다 먼저 확인한다. | 시험 | 1 |
| R449 | `vm-config` · [켜진 VM의 노드는 바꾸기로 옮기지 않는다](../../specs/vm-config/spec.md#requirement-켜진-vm의-노드는-바꾸기로-옮기지-않는다) | 기존 노드를 바꾸는 요청과 비어 있는 노드에 처음 배정하는 요청을 구분했다. | 시험 | 1 |
| R450 | `vm-config` · [켜진 VM의 하드웨어 변경은 Task로 적용한다](../../specs/vm-config/spec.md#requirement-켜진-vm의-하드웨어-변경은-task로-적용한다) | 이중화 편집 제한은 핫플러그 가능 여부보다 먼저 확인한다. 거절 시 스펙을 쓰거나 작업을 만들지 않는다. | 시험 | 1 |
| R453 | `vm-config` · [지우기는 볼륨과 백업을 남긴다](../../specs/vm-config/spec.md#requirement-지우기는-볼륨과-백업을-남긴다) | VM 삭제 시 일반 볼륨은 남기고 이중화 사본은 별도로 삭제를 예약한다. 예약 실패와 중복 처리도 명시했다. | 시험 | 1 |
| R460 | `vm-disks` · [준비된 디스크 볼륨만 붙인다](../../specs/vm-disks/spec.md#requirement-준비된-디스크-볼륨만-붙인다) | 이중화 사본과 덧씌움의 볼륨은 준비 상태를 보기 전에 `volume_in_use`로 거절한다. | 시험 | 2 |
| R461 | `vm-disks` · [실행 중에는 핫플러그 Task로 적용한다](../../specs/vm-disks/spec.md#requirement-실행-중에는-핫플러그-task로-적용한다) | 호환되는 디스크 추가도 이중화 편집 제한이 있으면 핫플러그 판정 전에 거절한다. | 시험 | 1 |
| R463 | `vm-disks` · [다른 작업이 걸린 VM의 디스크는 바꾸지 않는다](../../specs/vm-disks/spec.md#requirement-다른-작업이-걸린-vm의-디스크는-바꾸지-않는다) | 디스크 변경 시 이중화 편집 제한과 시작·종료 중 상태, 앞선 핫플러그 작업의 충돌 검사 순서를 구분했다. | 시험 | 2 |
| R464 | `vm-disks` · [디스크 목록이 고정된 VM에는 붙이거나 떼지 않는다](../../specs/vm-disks/spec.md#requirement-디스크-목록이-고정된-vm에는-붙이거나-떼지-않는다) | 마지막 디스크를 빼는 스펙의 `ft_conflict`와 호환 디스크를 더하는 편집의 `ft_active`를 구분했다. | 시험 | 2 |
| R466 | `vm-export` · [꺼지고 자리 잡은 VM만 내보낸다](../../specs/vm-export/spec.md#requirement-꺼지고-자리-잡은-vm만-내보낸다) | 내보내기 작업 생성을 거절하면 먼저 만든 대기 리소스의 삭제를 시도한다. | 시험 | 1 |
| R467 | `vm-firmware` · [Secure Boot는 꺼져 있고 UEFI 변수가 없을 때만 바로 바꾼다](../../specs/vm-firmware/spec.md#requirement-secure-boot는-꺼져-있고-uefi-변수가-없을-때만-바로-바꾼다) | 펌웨어 변경은 이중화 편집 제한을 실행 상태와 UEFI 변수 검사보다 먼저 확인한다. | 시험 | 2 |
| R476 | `vm-hotplug` · [실행 중인 VM의 하드웨어를 바꾸면 핫플러그 Task를 만든다](../../specs/vm-hotplug/spec.md#requirement-실행-중인-vm의-하드웨어를-바꾸면-핫플러그-task를-만든다) | 코어 변경과 재시작 정책만 바꾸는 경우 모두 이중화 편집 제한을 먼저 적용한다. | 시험 | 1 |
| R478 | `vm-hotplug` · [하드웨어는 자리 잡은 VM에서만 바꾼다](../../specs/vm-hotplug/spec.md#requirement-하드웨어는-자리-잡은-vm에서만-바꾼다) | 핫플러그 대상 변경이 없는 경우와 전원 상태 검사 전에 이중화 제한으로 거절하는 경우를 구분했다. | 시험 | 1 |
| R479 | `vm-hotplug` · [도는 QEMU가 없거나 끄면서 바꾸면 다음 시작부터 쓴다](../../specs/vm-hotplug/spec.md#requirement-도는-qemu가-없거나-끄면서-바꾸면-다음-시작부터-쓴다) | QEMU가 없는 경우와 끄기를 함께 요청하는 경우에도 이중화 VM의 코어 변경은 거절한다. | 시험 | 1 |
| R482 | `vm-import` · [가져온 VM은 원본의 보안 표시를 옮기지 않은 꺼진 VM이다](../../specs/vm-import/spec.md#requirement-가져온-vm은-원본의-보안-표시를-옮기지-않은-꺼진-vm이다) | 가져온 VM은 원본 노드·HA·이중화·복제 설정을 초기화하고 꺼진 상태로 만든다. | 코드 | 1 |
| R487 | `vm-nics` · [큐 수는 꺼진 VM에서만 바꾼다](../../specs/vm-nics/spec.md#requirement-큐-수는-꺼진-vm에서만-바꾼다) | 다중 큐의 `ft_conflict`와 유효한 NIC 추가 시의 `ft_active`를 구분했다. | 시험 | 1 |
| R491 | `vm-nics` · [SDN NIC의 VM은 OVN이 포트를 깐 뒤에 받는다](../../specs/vm-nics/spec.md#requirement-sdn-nic의-vm은-ovn이-포트를-깐-뒤에-받는다) | 포트는 이중화 주 노드를 따른다. 인계 후 덧씌움이 남은 경우와 전원이 꺼진 경우를 구분했다. | 시험 | 1 |
| R493 | `vm-power` · [노드는 자기에게 배정된 VM만 켜고 실제 상태를 적는다](../../specs/vm-power/spec.md#requirement-노드는-자기에게-배정된-vm만-켜고-실제-상태를-적는다) | 보조의 중복 기동과 미배정 경고를 막고, 인계 후에는 최신 실행 소유권을 따른다. | 시험 | 2 |
| R494 | `vm-power` · [끄기는 게스트에 종료를 요청하고 시간이 지나면 강제로 끈다](../../specs/vm-power/spec.md#requirement-끄기는-게스트에-종료를-요청하고-시간이-지나면-강제로-끈다) | 종료 전 짝 해제와 소유권 재확인, QMP 작업 중 일반 종료 대기, 강제 종료를 구분했다. | 시험＊ | 1 |
| R497 | `vm-power` · [요청하지 않은 종료는 게스트가 껐는지로 가른다](../../specs/vm-power/spec.md#requirement-요청하지-않은-종료는-게스트가-껐는지로-가른다) | 게스트가 스스로 꺼져도 소유권을 넘긴 원래 주 노드는 전원이나 상태를 덮어쓰지 않는다. | 시험＊ | 1 |
| R498 | `vm-power` · [크래시한 VM은 재시작 정책대로 다룬다](../../specs/vm-power/spec.md#requirement-크래시한-vm은-재시작-정책대로-다룬다) | 보호 중 크래시가 나면 보조 인계를 위해 10초간 기다리고 같은 회차의 주가 단독 실행을 기록한 뒤에만 다시 켠다. | 시험＊ | 1 |
| R501 | `vm-power` · [orbivisord가 다시 시작해도 VM은 계속 돈다](../../specs/vm-power/spec.md#requirement-orbivisord가-다시-시작해도-vm은-계속-돈다) | 데몬 재시작 후 기존 QEMU에 다시 붙는 경우와 새 기동 전 과반 기록·덧씌움을 확인하는 경우를 구분했다. | 시험＊ | 2 |
| R502 | `vm-power` · [과반수를 잃어도 VM을 다시 켠다](../../specs/vm-power/spec.md#requirement-과반수를-잃어도-vm을-다시-켠다) | 기동 보류와 실패 횟수를 구분하고, 상태 쓰기 충돌 시 최신 이중화 기록을 보존하며 배정이 바뀌면 쓰지 않는다. | 시험 | 2 |

## 이번 보완에서 다시 확인한 범위

문서 커밋 `bcdbc0d2`의 판정표에서 보완 대상으로 뽑은 77개 번호·기능·제목과 위 표를 대조했다. 모두 해당 요구사항의 시나리오가 달라졌고 제목 변경과 누락은 없었다.
`main`의 `834cb920`을 임시 폴더에 풀어 제품 코드를 수정하거나 재현 패치를 적용하지 않고 시험했다.

| 검사 | 결과 |
|---|---|
| 계약과 문서 | 새로 빌드한 CLI로 재추출한 계약 목록이 저장본과 일치했다. 주 계약 2,069개 모두 배정됐고 `check.py`에서 오류와 경고가 없었다. |
| OpenSpec | `openspec validate --all --strict`에서 216개가 통과했다. |
| API 통합 시험 | 119개 통과. `cluster_upgrades` 4개, `drain` 22개, `ft` 46개, `ft_api` 10개, `rehearsals` 16개, `update_bundles` 21개다. |
| VM 상태 조정 | `orbivisor-reconciler`의 `ft` 통합 시험 8개가 통과했다. |
| Rust 단위 시험 | 중복을 뺀 144개 통과. `orbivisor-api` 91개와 `orbivisor-types` 53개다. |

단위 시험은 이름에 `ft`가 들어간 102개와 두 라이브러리의 근거 표에서 추린 시험명 46개로 찾은 47개를 실행했다.
둘 사이에 겹친 5개는 한 번만 셌다. `validates_rules`는 이름이 같은 시험 두 개가 실행돼, 근거에 해당하는 `alert` 모듈을 별도로 확인했다.
통합·단위 시험 271개는 실행한 시험 수다. 77개 요구사항의 모든 분기를 재현한 것은 아니다. 이번에는 테스트 환경에서 장애 전환이나 롤백을 실행하지 않았다.
