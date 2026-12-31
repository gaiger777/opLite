# storage-balance

> 기준 main `439f0bb0` (2026-12-31) · 도메인 storage · 계보 계획 192, 199 · 안내서 `docs/guide/storage.md#스토리지-균형계획-192-기능-storage-balance`

## Purpose

관리자가 서로 대체할 수 있는 스토리지 풀을 그룹으로 묶으면 리더가 각 풀의 사용량과 증가 추세를 살핀다.
운영자는 풀이 가득 차기 전에 디스크를 옮길 곳을 추천받고, 조건을 만족하는 이동을 자동으로 시작할 수 있다.

## Requirements

### Requirement: 설정 변경 권한과 기능 검사

API는 `PATCH /settings`의 `storage_balance` 변경에 루트 `cluster.admin`을 요구하고 `storage-balance` 기능 검사를 값 범위 검사보다 먼저 해야 한다(SHALL).

#### Scenario: 운영자 권한만 있다

- **WHEN** 기본 `operator`가 모드를 `auto`로 바꾼다
- **THEN** 403이다

#### Scenario: 지원하지 않는 노드가 남았다

- **WHEN** 위트니스를 포함한 노드 중 하나가 기능을 알리지 않는 상태에서 관리자가 `storage-balance set --mode auto`를 실행한다
- **THEN** 409 `cluster_upgrading`이다. 진행 중인 롤백의 대상 판이 기능을 모를 때도 같다

### Requirement: 기본값과 부분 변경

API는 준 칸만 바꾸고 `groups`를 받으면 목록 전체를 교체하며 모든 값이 기본이면 설정의 `storage_balance`를 생략해야 한다(SHALL).

#### Scenario: 균형 설정만 부분 변경했다

- **WHEN** 그룹을 남겨 두고 모드만 요청한다
- **THEN** 감사 상세에는 저장된 네 칸을 모두 적는다. 그룹은 `ssd(a,b)`처럼 적고 없으면 `-`다

#### Scenario: 그룹을 유지하고 모드만 바꾼다

- **WHEN** `threshold=90`과 그룹 `ssd`를 저장한 뒤 `mode=auto`만 준다
- **THEN** 200이고 모드는 `auto`, 문턱은 90이며 `ssd`가 남는다

#### Scenario: 기본으로 복귀

- **WHEN** `mode=recommend`, `threshold=80`, `days=14`, `groups=[]`를 준다
- **THEN** `GET /settings`의 `spec`에 `storage_balance`가 없고 기본 균형 설정은 `{}`로 직렬화한다

### Requirement: 그룹 이름과 풀의 유효 범위

API는 사용률 문턱 50~95%, 예측 기간 0~90일, 고유한 이름의 그룹 최대 32개와 그룹당 풀 2~32개를 허용하고 풀 이름 중복과 존재하지 않는 풀의 신규 등록을 거절해야 한다(SHALL).

#### Scenario: 사라진 풀 이름을 다른 그룹으로 옮긴다

- **WHEN** 기존 설정의 다른 그룹에 있던 풀 이름을 새 그룹에 넣는다
- **THEN** 기존 전체 목록에 있던 이름이면 풀의 존재를 다시 검사하지 않는다. 계산에서는 사라진 풀을 뺀다

#### Scenario: 잘못된 범위나 중복

- **WHEN** `threshold=40`, `days=91`, 풀 `[a,a]`, 풀 `[a]`, 새 풀 `nope`를 각각 보낸다
- **THEN** 각 요청이 400이다

#### Scenario: 잘못된 그룹

- **WHEN** 그룹이 33개이거나 이름이 `no good`이거나 두 그룹의 이름이 `ssd`이거나 풀 `a`가 두 그룹에 든다
- **THEN** 설정 검사에 실패한다. 이름은 1~63자의 영문 소문자·숫자·하이픈만 허용하고 양끝에 하이픈을 허용하지 않는다

#### Scenario: 이미 등록된 풀을 지웠다

- **WHEN** 그룹 `ssd`의 `b`를 지운 뒤 문턱을 85로 바꾸고 그룹을 `[a,b,c]`로 갱신한다
- **THEN** 새로 넣은 `c`가 있으면 두 변경 모두 200이다

### Requirement: 리더의 계산 주기

리더는 복구 보류 중이 아니고 그룹이 있을 때 기본 10초마다 시각을 확인해 첫 대기 60초 뒤부터 15분 간격으로 계산하고 설정 변경을 감지하면 이전 추천을 비우고 즉시 다시 평가해야 한다(SHALL).

#### Scenario: 계산이나 읽기 장벽에서 실패했다

- **WHEN** 다음 계산을 예약한 뒤 이번 계산이 실패한다
- **THEN** 기본 주기인 15분 뒤 다시 시도한다. 이동 정리 대기의 60초와 구분한다

#### Scenario: 처음 그룹을 넣는다

- **WHEN** 그룹 없는 설정을 이미 읽은 리더가 다음 틱에 그룹 추가를 확인한다
- **THEN** 다음 15분까지 기다리지 않고 읽기 장벽을 거쳐 회차를 시도한다

#### Scenario: 그룹을 모두 뺀다

- **WHEN** 설정 변경을 반영한 뒤 상태를 읽는다
- **THEN** `next_run`이 없고 `moves=[]`다

#### Scenario: 리더 교체

- **WHEN** 회차를 예약했던 노드가 리더 자리를 잃은 것을 확인한다
- **THEN** 이전 회차 시각과 시작·거절 기록을 비우고 게시판의 `storage`를 초기화한다

### Requirement: 이동 직후 사용량 갱신 대기

리더는 온라인 실행 노드에서 이동이 끝나기 전에 이미 대상 풀로 기록한 볼륨이 있거나 이동 종료 시각과 현재의 차가 기본 60초 미만이면 새 계산을 미뤄야 한다(SHALL).

#### Scenario: 원본 사본 정리 중

- **WHEN** 온라인 노드의 `volume-move`가 `running`이고 볼륨의 풀이 이미 Task 대상과 같다
- **THEN** 첫 `last_run`을 쓰지 않으며 작업이 끝나고 대기 조건이 풀려야 계산한다

#### Scenario: 최근 종료

- **WHEN** 현재와 `finished_at`을 초로 바꾼 값의 차가 59초다
- **THEN** 기본 60초 뒤에 다시 확인한다

#### Scenario: 자동으로 시작한 작업이 모두 끝났다

- **WHEN** 리더가 추적한 Task가 모두 종료 또는 삭제됐다
- **THEN** 다음 시각을 기존 예약과 지금부터 60초 뒤 중 빠른 쪽으로 당긴다

### Requirement: 풀과 노드별 사용량

리더는 그룹의 공유 풀마다 한 자리, 로컬 풀마다 목록에 든 위트니스 이외 노드별 한 자리를 만들어 전체에서 가용량을 뺀 사용량에 두 자리가 확인되는 진행 중 이동을 반영해야 한다(SHALL).

#### Scenario: 공유 풀과 로컬 풀

- **WHEN** 두 노드에서 공유 풀과 로컬 풀을 쓸 수 있고 모두 전체 용량을 보고했다
- **THEN** 공유 풀은 사용 가능한 온라인 노드 중 전체 용량이 양수인 최소 id의 보고 하나를 쓰고 로컬 풀은 2개 자리를 낸다

#### Scenario: 로컬 노드가 오프라인이다

- **WHEN** 해당 노드에 진행 중인 이동도 없다
- **THEN** 그 자리는 `ready=false`이고 `total_bytes`와 `used_bytes`는 0이다

#### Scenario: 양쪽 모두 그룹에 있는 진행 중 이동

- **WHEN** 사용량이 각각 90·10 GiB이고 20 GiB가 비고 30 GiB를 받는 미완료 이동이 있다
- **THEN** 서로 다른 저장 공간이면 70·40 GiB에서 새 추천을 계산한다

### Requirement: 하루 증가량의 중앙값

리더는 예측 기간이 양수이면 28일 예측을 요청하고 하루 차이가 나는 유효한 이웃 쌍이 13개 이상일 때만 차이의 중앙값을 0 이상으로 제한해 바이트로 환산해야 한다(SHALL).

#### Scenario: 조회에는 성공했지만 표본이 적다

- **WHEN** 13일치만 있어 유효한 이웃 간격이 13쌍 미만이다
- **THEN** `forecast=true`여도 해당 자리의 `growth_per_day`와 `full_in_days`는 없다. `days=0`이면 조회도 하지 않는다

#### Scenario: 한 번에 크게 증가

- **WHEN** 매일 10 MiB씩 늘던 28일 자료가 중간부터 한 번에 5000 MiB 증가한다
- **THEN** 하루 증가량은 10 MiB이고 계속 줄어드는 자료라면 0이다

#### Scenario: 자료 부족

- **WHEN** 14일치 중 하루가 비었거나 자료가 13일뿐이다
- **THEN** 하루 증가량을 알 수 없다

#### Scenario: 예측 조회 실패

- **WHEN** `days=14`인데 예측을 읽지 못한다
- **THEN** `forecast=false`이고 사용률만 본다

### Requirement: 이동이 필요한 자리와 목표량

리더는 준비된 자리의 사용률이 문턱 이상이면 `high`를 우선하고 예측 기간보다 남은 일수가 짧으면 `filling`으로 분류해 사용률이 높은 자리부터 비울 목표량을 계산해야 한다(SHALL).

#### Scenario: 사용률 문턱 초과

- **WHEN** 100 GiB 중 90 GiB를 쓰고 문턱이 80%이며 증가가 없다
- **THEN** `high`이고 문턱보다 5%p 낮은 75 GiB까지 15 GiB를 비워야 한다

#### Scenario: 빠른 증가

- **WHEN** 100 GiB 중 60 GiB를 쓰고 매일 4 GiB씩 늘며 `days=14`다
- **THEN** `full_in_days=10`이고 `filling`이며 14일 뒤 95 GiB를 넘지 않으려면 21 GiB를 비워야 한다

#### Scenario: 용량 예측 끄기

- **WHEN** 같은 자리에서 `days=0`으로 바꾼다
- **THEN** 문턱 아래이므로 이동 사유가 없다

#### Scenario: 지나치게 빠른 증가

- **WHEN** 100 GiB 중 60 GiB를 쓰고 매일 10 GiB씩 늘며 기본 문턱과 기간을 쓴다
- **THEN** 목표 사용량의 하한을 75 GiB의 절반으로 두어 22.5 GiB가 목표 이동량이다

### Requirement: 수신 풀의 용량과 저장 공간 중복

리더는 원본과 저장 공간 식별자가 겹치는 대상을 제외하고 받는 자리와 그 공간을 공유하는 모든 자리가 이동 뒤 문턱보다 5%p 낮은 상한과 예측 기간 뒤 95% 상한을 모두 지킬 때만 추천해야 한다(SHALL).

#### Scenario: 같은 노드의 ZFS 풀이다

- **WHEN** 서로 다른 zpool이 같은 장치 값을 보고한다
- **THEN** 장치 값만으로 합치지 않는다. ZFS의 비교 기준은 노드와 zpool이다

#### Scenario: 같은 장치

- **WHEN** 두 비ZFS 로컬 풀이 같은 노드에서 같은 `device`를 보고한다
- **THEN** 두 풀 사이 이동은 없고 받을 곳이 없으면 `no_room=true`다

#### Scenario: 목적지 둘이 공간을 함께 쓴다

- **WHEN** 각각 100 GiB 중 45 GiB를 쓰며 같은 공간으로 판정된 두 대상에 12 GiB와 10 GiB를 보낸다
- **THEN** 두 자리 모두 67 GiB로 계산하며 기본 문턱에서 추가 10 GiB는 받지 않는다

#### Scenario: 공간 판별

- **WHEN** 노드와 zpool이 같거나 같은 노드의 비ZFS 장치가 같거나 `ceph_fsid` 또는 공유 VG UUID가 같다
- **THEN** 그 식별자가 겹치는 자리의 사용량을 함께 조정한다

### Requirement: 수신 풀의 접근 범위와 정책

리더는 같은 그룹·폴더에서 디스크 형식과 노드 접근 범위를 유지하고 지우기 정책이 약해지지 않는 준비된 다른 비백업 풀만 대상으로 삼으며 연결되지 않은 볼륨은 풀별 직접 권한도 같아야 한다(SHALL).

#### Scenario: 공유 풀의 접근 범위

- **WHEN** 원본 공유 풀을 사용할 수 있는 온라인 노드나 목록에 있는 오프라인 노드가 대상에서 빠졌다
- **THEN** 대상에서 제외하며 로컬 풀로도 보내지 않는다

#### Scenario: 로컬 원본

- **WHEN** 같은 노드가 쓸 수 있는 공유 풀과 다른 노드의 로컬 풀이 있다
- **THEN** 공유 풀만 후보로 남는다

#### Scenario: 직접 권한 차이

- **WHEN** 두 풀에 직접 부여한 사용자 등의 주체와 역할 쌍이 다르다
- **THEN** 연결되지 않은 디스크는 제외하며 VM에 연결된 디스크는 이 차이만으로 제외하지 않는다

#### Scenario: 형식과 연결 제한

- **WHEN** qcow2를 ZFS로 보내거나 컨테이너 루트를 RBD로 보내야 한다
- **THEN** 두 대상 모두 제외한다

#### Scenario: 정책 차이

- **WHEN** 다른 폴더이거나 백업 풀이거나 원본보다 지우기 강도가 낮다
- **THEN** 남는 용량이 충분해도 받을 수 없다

### Requirement: 비울 크기와 차지할 크기의 구분

리더는 원본에서 비는 양을 할당량 또는 미보고 시 가상 크기로 보고 연결 복제·실행 중 또는 암호화한 raw·공유 LVM 대상·ZFS 원본의 수신량은 그 양과 가상 크기 중 큰 값으로 계산해야 한다(SHALL).

#### Scenario: 평탄화

- **WHEN** 할당량 20 GiB, 가상 크기 40 GiB인 연결 복제를 90 GiB 사용 풀에서 10 GiB 사용 풀로 옮긴다고 가정한다
- **THEN** 원본은 70 GiB, 대상은 50 GiB로 계산한다

#### Scenario: 빈 곳까지 복사

- **WHEN** 실행 중인 평문 raw 또는 정지한 암호화 raw다
- **THEN** `copies_holes`는 참이며 실행 중인 암호화 qcow2에는 거짓이다

#### Scenario: 공유 LVM 대상

- **WHEN** 일반 디스크가 20 GiB만 할당되고 가상 크기가 70 GiB다
- **THEN** 수신량은 70 GiB다

### Requirement: 이동 제외 사유 집계

리더는 추천이나 자동 모드에서 이동이 필요한 자리의 제외된 디스크에 대해 첫 사유별로 이름 없이 `blocked`에 개수와 바이트 합계를 내야 한다(SHALL).

#### Scenario: 게스트 파일 시스템과 시스템 컨테이너

- **WHEN** `GuestRootfs`와 `Rootfs`를 검사한다
- **THEN** 실행 중이라는 이유로 `container`로 거르는 대상은 `Rootfs`다. RBD 대상 제한은 둘 모두에 적용한다

#### Scenario: 여러 사유가 겹친다

- **WHEN** ISO, 준비 전 또는 반입 중, 공유, 연결 복제 기반, VM·볼륨 스냅샷이 겹친다
- **THEN** `iso`, `busy`, `shared`, `base`, `snapshots` 순으로 먼저 맞는 하나만 센다

#### Scenario: 보호·복제와 컨테이너

- **WHEN** 앞 조건이 없고 FT 보조 보유분·표시 또는 VM의 FT 설정·상태, VM 복제 설정, 실행 중인 컨테이너의 `Rootfs`가 각각 있다
- **THEN** 차례로 `fault_tolerance`, `replication`, `container`로 제외한다

#### Scenario: 변경 중인 디스크

- **WHEN** 볼륨이나 사용하는 VM에 끝나지 않은 Task가 있거나 VM이 마이그레이션·라이브 복원·클러스터 사이 이동 보류 상태다
- **THEN** `busy`이며 VM은 설정과 실제 하드웨어의 디스크를 함께 본다

### Requirement: 최근 이동 반복 방지

리더는 볼륨의 이동 Task 생성 시각에서 24시간이 지나지 않았으면 종료 결과와 무관하게 다시 추천하지 않아야 한다(SHALL).

#### Scenario: 방금 받은 풀이 찼다

- **WHEN** `spare` 30 GiB를 받은 풀이 90%가 됐다
- **THEN** `blocked`의 `recent`가 1개 30 GiB이고 되돌리는 추천이 없다

#### Scenario: 이동 실패 또는 취소

- **WHEN** 2시간 전에 만든 이동이 실패 또는 취소되고 다른 차단 조건이 없다
- **THEN** `recent`이며 생성 뒤 정확히 24시간부터 이 조건이 풀린다

#### Scenario: 종료 작업 수 초과

- **WHEN** 같은 볼륨의 3시간 전과 2시간 전 이동 뒤 1시간 전 다른 작업이 있고 보존 개수는 1이다
- **THEN** 정리 유예를 지나도 개수 기준으로는 3시간 전 이동만 지운다

### Requirement: 추천 단위와 우선순위

리더는 개별 디스크와 한 VM이 해당 자리에 둔 디스크 전체 중 처음 목표량의 2% 이상을 비우는 단위마다 이동 뒤 사용률이 가장 낮은 대상을 고르고 VM의 사용 풀 수가 늘지 않는 단위를 우선해야 한다(SHALL).

#### Scenario: 후보가 동점이다

- **WHEN** 이동 뒤 사용률을 0.1% 단위로 버린 값이 같다
- **THEN** 대상 풀 이름의 오름차순으로 고른다. 이동 후보의 분리·충족·크기까지 같으면 첫 디스크 이름을 비교한다

#### Scenario: 한 번에 충분한 경우

- **WHEN** 15 GiB를 비우려 하고 각각 16·20 GiB가 비지만 대상에 60·20 GiB를 쓴다
- **THEN** 혼자 목표량을 채우며 받는 양이 작은 20 GiB 쪽을 선택한다

#### Scenario: 여러 번 옮겨야 한다

- **WHEN** 15 GiB가 필요하고 6·8·2 GiB 단위가 있다
- **THEN** 남은 목표에 미달하면 가장 많이 비우는 것부터 골라 8·6·2 GiB 순이다

#### Scenario: VM 디스크 분리

- **WHEN** 같은 VM의 10·17 GiB를 함께 옮길 수 있고 대안은 연결되지 않은 40 GiB다
- **THEN** 목표 15 GiB면 두 디스크를 함께 추천한다. 10 GiB와 대안이 막히면 17 GiB만 `splits_vm=true`로 추천한다

#### Scenario: 작은 후보

- **WHEN** 150 GiB를 비워야 하는데 2·3 GiB만 있다
- **THEN** 3 GiB만 추천하고 `short_bytes`가 147 GiB이며 `no_room`은 거짓이다

#### Scenario: 받을 곳 선택

- **WHEN** 100 GiB 풀 둘이 30·10 GiB를 쓰고 수신량은 12 GiB다
- **THEN** 이동 뒤 22%가 되는 풀을 고른다

### Requirement: 추천 재검사와 회차 한도

리더는 회차당 새 추천을 최대 10개 고르고 일반 이동 계획이 문제로 보고한 디스크와 대상 쌍을 제외해 최대 50회 다시 고른 뒤 또 막히면 그 앞의 추천까지만 내야 한다(SHALL).

#### Scenario: 대상 하나가 막힌다

- **WHEN** 대상 `b`를 제외하고 `c`가 남는다
- **THEN** `c`로 바꾸고 호환되는 대상마저 모두 제외되면 `other`로 분류한다

#### Scenario: 반복 한도

- **WHEN** 51번째 거절이 세 번째 추천에서 나온다
- **THEN** 앞의 두 추천까지만 내며 한 추천에 여러 디스크가 들어갈 수 있다

### Requirement: 끄기와 추천 모드

리더는 `off`에서 사용량과 사유만 계산하고 `recommend`에서는 이동을 게시하되 직접 시작하지 않아야 한다(SHALL).

#### Scenario: 끄기

- **WHEN** `off`에서 90% 찬 풀을 읽는다
- **THEN** `reason=high`를 보여도 `moves=[]`이고 `short_bytes`가 없다

#### Scenario: 수동 적용

- **WHEN** `recommend`에서 `a`의 `spare`를 `b`로 옮기도록 추천받고 `POST /volumes/spare/move`에 `{"pool":"b"}`를 보낸다
- **THEN** 요청 전에는 `a`에 있고 요청은 202이며 성공 뒤 `spare`는 추천에서 빠진다

### Requirement: 자동 시작 보류

리더는 `auto`에서 `scheduled`가 아닌 미완료 클러스터 업그레이드·유지보수·종료 중인 노드 순으로 사유를 골라 `paused`와 추천만 내고 계산 후 확인한 설정이 달라졌을 때도 시작하지 않아야 한다(SHALL).

#### Scenario: 시작을 기다리는 예약 업그레이드

- **WHEN** 클러스터 업그레이드가 `scheduled` 상태로만 남아 있다
- **THEN** 업그레이드 사유로 자동 이동을 보류하지 않는다. 유지보수 및 노드 종료 여부는 별도로 확인한다

#### Scenario: 업그레이드가 진행 중이다

- **WHEN** 유지보수 노드 없이 업그레이드가 진행 중이다
- **THEN** `paused.code=upgrading`이며 노드 이름은 없다

#### Scenario: 유지보수 중

- **WHEN** 유지보수 노드가 있는 상태에서 VM `web`의 두 디스크를 추천한다
- **THEN** `paused.code=maintenance`이고 원본에 머문다

#### Scenario: 종료 중인 노드 둘

- **WHEN** 상위 사유 없이 `n2`와 `n1`이 종료 중이다
- **THEN** `paused`에 `shutting_down`과 이름순 첫 `n1`을 싣는다

#### Scenario: 계산 중 모드 변경

- **WHEN** 시작 목록을 정하기 전에 다시 읽은 모드가 `off`다
- **THEN** 이 회차의 자동 이동을 시작하지 않는다

### Requirement: 자동 이동의 동시 실행 한도

리더는 한도 2에서 이동 중인 VM 수와 이동 중인 미연결 볼륨 수를 뺀 만큼만, 원본·대상 저장 공간이 겹치지 않고 현재 배치에서도 공간이 충분하며 VM의 사용 풀 수가 늘지 않는 선언형 관리 밖의 추천을 시작 대상으로 골라야 한다(SHALL).

#### Scenario: 독립적인 세 그룹

- **WHEN** 첫 그룹에서 2건, 나머지에서 1건씩 추천한다
- **THEN** 진행 중인 이동이 없다면 첫 그룹 한 건과 다음 그룹 한 건을 고르고 같은 저장 공간을 쓰는 두 대상에 동시 시작하지 않는다

#### Scenario: 앞선 추천에 의존

- **WHEN** 현재 74%인 대상이 앞선 추천을 옮겨야만 75% 이하로 받을 수 있다
- **THEN** 이번 자동 시작에서 제외한다

#### Scenario: 선언형 관리

- **WHEN** 볼륨에 `orbivisor.io/apply-set` 또는 `orbivisor.io/managed-by` 레이블이 있다
- **THEN** 추천에 `declared=true`를 붙이고 시작하지 않는다

### Requirement: 디스크별 자동 이동과 감사

리더는 VM 잠금 안에서 추천의 모든 디스크를 사전 검사하고 개별 `volume-move` Task 생성에 성공할 때마다 `storage.balance-move` 감사를 남겨야 한다(SHALL).

#### Scenario: 두 디스크 이동

- **WHEN** `web`의 `boot`와 `data`를 `a`에서 `b`로 자동 이동한다
- **THEN** 두 볼륨이 `b`로 옮겨지고 감사 대상에 두 이름이 모두 있다

#### Scenario: 사전 검사 거절

- **WHEN** 하나가 원본에서 사라졌거나 삭제 중이거나 이동 계획에 문제가 있다
- **THEN** 해당 추천을 시작하지 않고 같은 리더는 거절된 디스크를 회차 기준 시각부터 3600초 동안 다시 고르지 않는다

#### Scenario: 감사 내용

- **WHEN** 자동 이동 Task가 생성됐다
- **THEN** 대상 종류 `volumes`에 디스크 이름과 두 풀의 이동 전후 사용률 및 노드 이름을 기록한다

### Requirement: 리더 상태 읽기

API는 루트 `cluster.read`가 있는 `GET /storage-balance`에 리더의 설정과 회차 상태를 반환하고 `GET /placement` 응답에서는 `storage`를 빼야 한다(SHALL).

#### Scenario: 모드를 끈 직후 읽는다

- **WHEN** 마지막 추천 이후 다음 계산 전에 설정을 `off`로 바꾼다
- **THEN** 현재 모드와 이전에 게시한 추천이 한 응답에 함께 나올 수 있다

#### Scenario: 권한 부족

- **WHEN** 루트 읽기 권한이 없는 사용자가 조회한다
- **THEN** 403이다

#### Scenario: 아직 회차가 없다

- **WHEN** 그룹이 없는 초기 상태를 조회한다
- **THEN** 200이고 `groups=[]`이며 `last_run`이 없다. `GET /placement`에도 `storage`가 없다

#### Scenario: 다른 노드에서 조회

- **WHEN** 리더에 `ReadPlacement`로 물었으나 실패했다
- **THEN** 503 `placement_unavailable`이다. 상태는 받았지만 `storage`가 없으면 409 `cluster_upgrading`이다

### Requirement: 추천 갱신과 가림

API는 원본 풀을 떠났거나 삭제된 디스크를 빼고 비어 버린 추천을 제거한 뒤 읽을 수 없는 자리를 숨기고 권한으로 제외한 추천은 `hidden_moves`로 세야 한다(SHALL).

#### Scenario: 추천과 다른 곳으로 수동 이동을 시작했다

- **WHEN** `a`에서 `b`로 이동을 추천한 디스크에 `c`로 옮기는 미완료 Task가 있고 원본 풀은 여전히 `a`다
- **THEN** 추천에 연결할 작업을 볼륨 id로 찾는다. 이때 추천의 대상 풀은 바뀌지 않는다

#### Scenario: 그룹 안의 풀이나 추천이 가려진다

- **WHEN** 조회 권한은 있지만 모든 풀과 볼륨을 볼 수는 없다
- **THEN** 설정 그룹의 풀 이름은 그대로다. `hidden_moves`는 숨긴 추천 수를 세며 0이면 생략한다

#### Scenario: 루트에만 읽기 권한

- **WHEN** 풀과 볼륨을 볼 수 없고 추천이 1건이다
- **THEN** `places=[]`, `moves=[]`, `hidden_moves=1`이고 볼륨 이름은 없다

#### Scenario: 사용률 단위

- **WHEN** 100 GiB 중 90·10 GiB를 쓰는 풀 사이에 30 GiB를 추천한다
- **THEN** `from_before=900`, `from_after=600`, `to_after=400`으로 0.1% 단위를 쓴다

#### Scenario: 진행 중인 추천

- **WHEN** 원본에 남은 디스크에 끝나지 않은 이동 Task가 있다
- **THEN** `disks[].task`에 그 id를 싣고 다음 회차에도 진행 중인 추천을 유지한다

### Requirement: CLI의 상태와 설정

CLI는 `storage-balance status`로 상태를 표 또는 JSON으로 보여 주고 `storage-balance set`으로 지정한 옵션만 보내야 한다(SHALL).

#### Scenario: 상태 표

- **WHEN** 한 추천에 디스크가 둘이고 하나는 진행 중이다
- **THEN** 두 행을 출력하고 진행 중인 디스크에 Task id를 표시한다

#### Scenario: 일부 옵션만 지정

- **WHEN** `--mode auto --days 0`을 준다
- **THEN** `storage_balance` 안에 `mode`와 `days`만 보내며 옵션이 하나도 없으면 오류다

### Requirement: CLI의 그룹 변경 충돌 처리

CLI는 `storage-balance group` 변경 시 읽은 설정 판을 `If-Match`로 보내고 `revision_mismatch`일 때만 다시 읽어 최대 세 번 재시도해야 한다(SHALL).

#### Scenario: 추가와 교체

- **WHEN** `storage-balance group set`에 `ssd a b`를 준다
- **THEN** 같은 이름의 그룹을 교체하거나 끝에 추가한다

#### Scenario: 삭제

- **WHEN** `storage-balance group delete`로 `ssd`를 지운다
- **THEN** 해당 그룹을 제외한 목록을 보내며 이름이 없으면 오류다

#### Scenario: 판 충돌

- **WHEN** 판 4에 쓰는 사이 다른 그룹이 추가돼 판 5가 된다
- **THEN** 판 5의 그룹을 유지한 채 `If-Match` 값 5로 다시 보낸다

### Requirement: 웹에서 추천 적용

웹 균형 보기는 이동을 적용할 때 진행 중인 Task가 없는 디스크마다 `POST /volumes/{key}/move`를 순서대로 보내고 받은 Task를 추적해야 한다(SHALL).

#### Scenario: 두 디스크 적용

- **WHEN** `web-os`와 `web-data`를 `b`로 옮기는 추천을 적용한다
- **THEN** 각 볼륨 id에 `{"pool":"b"}`를 순서대로 보낸다

#### Scenario: 이미 모두 이동 중

- **WHEN** 추천의 디스크마다 `task`가 있다
- **THEN** 이동 단추 대신 진행 중 표시를 보인다

#### Scenario: 요청 실패

- **WHEN** 두 번째 요청이 실패한다
- **THEN** 후속 요청을 멈추고 오류를 보인 뒤 상태를 다시 읽는다

### Requirement: 웹의 설정 저장

웹 설정 서랍은 문턱과 일수의 정수 범위·그룹 이름과 중복·최소 풀 수를 검사해 바뀐 칸만 보내야 한다(SHALL).

#### Scenario: 편집 중 설정을 다시 읽었다

- **WHEN** 변경본이 있고 화면에 새 설정 판이 도착한 뒤 저장한다
- **THEN** 현재 읽은 판을 `If-Match`로 보낸다. 설정이 도착하지 않았거나 변경이 없으면 저장할 수 없다

#### Scenario: 입력 오류

- **WHEN** 문턱 49, 기간 91 또는 풀 하나짜리 그룹을 넣는다
- **THEN** 각각 `threshold`, `days`, `groupPools` 오류가 난다

#### Scenario: 다른 그룹의 풀

- **WHEN** 그룹을 추가한다
- **THEN** 다른 그룹에 있는 풀은 선택할 수 없고 백업 풀은 후보에 없다

#### Scenario: 모드만 바꾸기

- **WHEN** 다른 값은 유지하고 자동 모드로 저장한다
- **THEN** `{"storage_balance":{"mode":"auto"}}`만 보낸다

### Requirement: 웹의 조회 주기와 적용 단추

웹은 균형 상태를 주기적으로 읽고 양쪽 풀의 할당 권한에 따라 이동 단추를 표시해야 한다(SHALL).

#### Scenario: 이동을 하나 접수 중이다

- **WHEN** 원본과 대상에 `storage.allocate`가 있는 사용자가 한 추천을 적용한다
- **THEN** 접수 동안 다른 추천의 적용도 비활성화한다

#### Scenario: 사용자가 균형 보기를 열었다

- **WHEN** 상태 조회가 활성화돼 있다
- **THEN** 조회 간격은 15초이며 요청 실패 시 즉시 재시도하지 않는다. 그룹이 없거나 숨긴 추천이 있는 경우와 보류·선언형 관리 상태를 구분해 표시한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 설정 변경 권한과 기능 검사 | `crates/orbivisor-api/src/settings.rs::check_storage_balance` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` | `crates/orbivisor-api/tests/storage_balance.rs::settings_are_checked_and_merged` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 기본값과 부분 변경 | `crates/orbivisor-api/src/settings.rs::StorageBalancePatch::apply` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/storage_balance.rs::StorageBalanceSettings` | `crates/orbivisor-api/tests/storage_balance.rs::settings_are_checked_and_merged` `crates/orbivisor-types/src/storage_balance.rs::defaults_are_not_written` | 시험 |
| 그룹 이름과 풀의 유효 범위 | `crates/orbivisor-types/src/storage_balance.rs::StorageBalanceSettings::check` `crates/orbivisor-api/src/settings.rs::check_storage_balance` `crates/orbivisor-types/src/resource.rs::validate_name` | `crates/orbivisor-api/tests/storage_balance.rs::settings_are_checked_and_merged` `crates/orbivisor-types/src/storage_balance.rs::check_refuses_bad_ranges_and_groups` | 시험 |
| 리더의 계산 주기 | `crates/orbivisor-api/src/storage_balancer.rs::tick` `crates/orbivisor-api/src/storage_balancer.rs::run` `crates/orbivisor-api/src/storage_balancer.rs::StorageBalancerConfig::default` `crates/orbivisor-api/src/storage_balancer.rs::run_once` | — | 코드 |
| 이동 직후 사용량 갱신 대기 | `crates/orbivisor-api/src/storage_balancer.rs::tick` `crates/orbivisor-api/src/storage_balancer.rs::settling` `crates/orbivisor-api/src/storage_balancer.rs::finished` `crates/orbivisor-api/src/storage_balancer.rs::run_once` | `crates/orbivisor-api/tests/storage_balance.rs::rounds_wait_until_the_old_copy_is_gone` | 시험 |
| 풀과 노드별 사용량 | `crates/orbivisor-api/src/storage_balance.rs::places` `crates/orbivisor-api/src/storage_balance.rs::Model::load` `crates/orbivisor-api/src/storage_balance.rs::Model::count_running` `crates/orbivisor-api/src/storage_balancer.rs::Round::groups` | — | 코드 |
| 하루 증가량의 중앙값 | `crates/orbivisor-api/src/storage_balance.rs::daily_growth` `crates/orbivisor-api/src/storage_balancer.rs::run_once` `crates/orbivisor-types/src/forecast.rs::DEFAULT_WINDOW` | `crates/orbivisor-api/src/storage_balance.rs::a_step_in_the_history_is_not_growth` | 시험 |
| 이동이 필요한 자리와 목표량 | `crates/orbivisor-api/src/storage_balance.rs::Model::pressure` `crates/orbivisor-api/src/storage_balance.rs::Place::full_in_days` `crates/orbivisor-api/src/storage_balance.rs::Model::ceiling` `crates/orbivisor-api/src/storage_balance.rs::Model::need` `crates/orbivisor-api/src/storage_balance.rs::Model::plan` | `crates/orbivisor-api/src/storage_balance.rs::a_pool_filling_within_the_days_is_relieved_early` `crates/orbivisor-api/src/storage_balance.rs::a_pool_that_grows_too_fast_is_not_emptied` `crates/orbivisor-api/tests/storage_balance.rs::a_recommended_move_is_applied_by_the_volume_api` | 시험 |
| 수신 풀의 용량과 저장 공간 중복 | `crates/orbivisor-api/src/storage_balance.rs::places` `crates/orbivisor-api/src/storage_balance.rs::Model::same_space` `crates/orbivisor-api/src/storage_balance.rs::Model::moved` `crates/orbivisor-api/src/storage_balance.rs::Model::has_room` `crates/orbivisor-api/src/storage_balance.rs::Model::compatible` | `crates/orbivisor-api/src/storage_balance.rs::pools_on_the_same_space_share_their_room` `crates/orbivisor-api/tests/storage_balance.rs::off_and_same_device_recommend_nothing` `crates/orbivisor-api/src/storage_balance.rs::a_pool_filling_within_the_days_is_relieved_early` | 시험 |
| 수신 풀의 접근 범위와 정책 | `crates/orbivisor-api/src/storage_balance.rs::Model::compatible` `crates/orbivisor-api/src/storage_balance.rs::grants_on` `crates/orbivisor-api/src/storage_balance.rs::knows_lvm_qcow2` `crates/orbivisor-types/src/storage.rs::pool_formats` | `crates/orbivisor-api/src/storage_balance.rs::places_that_cannot_take_the_disk_are_skipped` `crates/orbivisor-api/src/storage_balance.rs::a_shared_disk_never_moves_to_a_local_pool` `crates/orbivisor-api/src/storage_balance.rs::a_refused_target_is_replaced_by_another` `crates/orbivisor-api/tests/storage_balance.rs::a_pool_in_another_folder_does_not_take_the_disk` | 시험 |
| 비울 크기와 차지할 크기의 구분 | `crates/orbivisor-api/src/storage_balance.rs::Model::cost` `crates/orbivisor-api/src/storage_balance.rs::Model::load` `crates/orbivisor-api/src/disk_move.rs::copies_holes` | `crates/orbivisor-api/src/storage_balance.rs::the_target_needs_the_size_it_will_take` `crates/orbivisor-api/src/storage_balance.rs::a_raw_copy_of_a_running_or_encrypted_disk_takes_its_holes` | 시험 |
| 이동 제외 사유 집계 | `crates/orbivisor-api/src/storage_balance.rs::block` `crates/orbivisor-api/src/storage_balance.rs::disk_names` `crates/orbivisor-api/src/storage_balance.rs::Model::load` `crates/orbivisor-api/src/storage_balance.rs::Model::blocked` `crates/orbivisor-api/src/storage_balancer.rs::Round::groups` | — | 코드 |
| 최근 이동 반복 방지 | `crates/orbivisor-api/src/storage_balance.rs::block` `crates/orbivisor-api/src/storage_balance.rs::created` `crates/orbivisor-api/src/storage_balance.rs::DISK_COOLDOWN` `crates/orbivisor-api/src/janitor.rs::expired_tasks` | `crates/orbivisor-api/tests/storage_balance.rs::a_recommended_move_is_applied_by_the_volume_api` `crates/orbivisor-api/src/janitor.rs::the_last_disk_move_of_a_volume_stays_for_a_day` | 시험 |
| 추천 단위와 우선순위 | `crates/orbivisor-api/src/storage_balance.rs::Model::units` `crates/orbivisor-api/src/storage_balance.rs::Model::splits` `crates/orbivisor-api/src/storage_balance.rs::Model::plan` `crates/orbivisor-api/src/storage_balance.rs::Model::target` `crates/orbivisor-api/src/storage_balance.rs::Rank` | `crates/orbivisor-api/src/storage_balance.rs::the_disks_of_a_vm_move_together` `crates/orbivisor-api/src/storage_balance.rs::the_cheapest_copy_that_is_enough_goes_first` `crates/orbivisor-api/src/storage_balance.rs::several_disks_move_when_none_is_enough` `crates/orbivisor-api/src/storage_balance.rs::the_smallest_disk_that_is_enough_moves_to_the_emptiest_pool` `crates/orbivisor-api/src/storage_balance.rs::tiny_disks_are_not_worth_moving` | 시험 |
| 추천 재검사와 회차 한도 | `crates/orbivisor-api/src/storage_balancer.rs::compute` `crates/orbivisor-api/src/storage_balance.rs::Model::refuse` `crates/orbivisor-api/src/storage_balance.rs::Model::plan` `crates/orbivisor-api/src/storage_balance.rs::MAX_MOVES` `crates/orbivisor-api/src/storage_balancer.rs::MAX_RETRIES` `crates/orbivisor-api/src/disk_move.rs::plan_move` | `crates/orbivisor-api/src/storage_balance.rs::a_refused_target_is_replaced_by_another` `crates/orbivisor-api/src/storage_balance.rs::several_disks_move_when_none_is_enough` | 시험 |
| 끄기와 추천 모드 | `crates/orbivisor-api/src/storage_balancer.rs::compute` `crates/orbivisor-api/src/storage_balancer.rs::Round::groups` `crates/orbivisor-api/src/storage_balancer.rs::run_once` `crates/orbivisor-api/src/disk_move.rs::move_volume` | `crates/orbivisor-api/tests/storage_balance.rs::off_and_same_device_recommend_nothing` `crates/orbivisor-api/tests/storage_balance.rs::a_recommended_move_is_applied_by_the_volume_api` | 시험 |
| 자동 시작 보류 | `crates/orbivisor-api/src/storage_balancer.rs::run_once` `crates/orbivisor-api/src/storage_balancer.rs::paused` `crates/orbivisor-api/src/storage_balancer.rs::upgrading` `crates/orbivisor-types/src/upgrade.rs::is_active` | `crates/orbivisor-api/tests/storage_balance.rs::auto_moves_the_disks_of_a_vm_together` `crates/orbivisor-api/tests/storage_balance.rs::auto_waits_for_an_upgrade_and_leaves_declared_disks` | 시험 |
| 자동 이동의 동시 실행 한도 | `crates/orbivisor-api/src/storage_balance.rs::Model::startable` `crates/orbivisor-api/src/storage_balance.rs::Model::count_running` `crates/orbivisor-api/src/storage_balance.rs::declared` `crates/orbivisor-api/src/storage_balancer.rs::run_once` `crates/orbivisor-api/src/storage_balancer.rs::MAX_RUNNING` | `crates/orbivisor-api/src/storage_balance.rs::auto_starts_one_move_per_place` `crates/orbivisor-api/src/storage_balance.rs::pools_on_the_same_space_share_their_room` `crates/orbivisor-api/src/storage_balance.rs::the_disks_of_a_vm_move_together` `crates/orbivisor-api/tests/storage_balance.rs::auto_waits_for_an_upgrade_and_leaves_declared_disks` | 시험 |
| 디스크별 자동 이동과 감사 | `crates/orbivisor-api/src/storage_balancer.rs::start` `crates/orbivisor-api/src/storage_balancer.rs::movable` `crates/orbivisor-api/src/storage_balancer.rs::refused` `crates/orbivisor-api/src/disk_move.rs::begin_move` `crates/orbivisor-api/src/storage_balancer.rs::run_once` | `crates/orbivisor-api/tests/storage_balance.rs::auto_moves_the_disks_of_a_vm_together` | 시험 |
| 리더 상태 읽기 | `crates/orbivisor-api/src/storage_balancer.rs::get_storage_balance` `crates/orbivisor-api/src/storage_balancer.rs::board_status` `crates/orbivisor-api/src/placement_board.rs::placement_status` `crates/orbivisor-api/src/score.rs::status` `crates/orbivisor-api/src/placement_api.rs::get_placement` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/storage_balance.rs::hidden_volumes_are_only_counted` `crates/orbivisor-api/tests/storage_balance.rs::a_recommended_move_is_applied_by_the_volume_api` | 시험 |
| 추천 갱신과 가림 | `crates/orbivisor-api/src/storage_balancer.rs::get_storage_balance` `crates/orbivisor-api/src/storage_balancer.rs::Round::moves` `crates/orbivisor-api/src/storage_balancer.rs::run_once` `crates/orbivisor-api/src/authz/owners.rs::volume` `crates/orbivisor-types/src/storage_balance.rs::StorageBalanceStatus` | `crates/orbivisor-api/tests/storage_balance.rs::hidden_volumes_are_only_counted` `crates/orbivisor-api/tests/storage_balance.rs::a_recommended_move_is_applied_by_the_volume_api` | 시험 |
| CLI의 상태와 설정 | `crates/orbivisorctl/src/storage_balance.rs::storage_balance` `crates/orbivisorctl/src/storage_balance.rs::status_lines` `crates/orbivisorctl/src/storage_balance.rs::move_rows` `crates/orbivisorctl/src/storage_balance.rs::set_body` | `crates/orbivisorctl/src/storage_balance.rs::status_rows_show_usage_shortage_and_moves` `crates/orbivisorctl/src/storage_balance.rs::set_sends_only_given_values` | 시험 |
| CLI의 그룹 변경 충돌 처리 | `crates/orbivisorctl/src/storage_balance.rs::GroupCmd` `crates/orbivisorctl/src/storage_balance.rs::groups_body` `crates/orbivisorctl/src/storage_balance.rs::change_groups` | `crates/orbivisorctl/src/storage_balance.rs::groups_are_added_replaced_and_deleted` `crates/orbivisorctl/src/storage_balance.rs::a_group_change_does_not_overwrite_another` | 시험 |
| 웹에서 추천 적용 | `web/src/storage/balance/BalanceView.tsx::BalanceView` | `web/src/storage/balance/BalanceView.test.tsx` | 시험 |
| 웹의 설정 저장 | `web/src/storage/balance/BalanceSettings.tsx::BalanceSettings` `web/src/storage/balance/balance.ts::balanceForm` `web/src/storage/balance/balance.ts::balanceErrors` `web/src/storage/balance/balance.ts::balancePatch` | `web/src/storage/balance/BalanceView.test.tsx` | 시험 |
| 웹의 조회 주기와 적용 단추 | `web/src/storage/balance/BalanceView.tsx::BalanceView` | `web/src/storage/balance/BalanceView.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 시작 예약과 실행 중인 업그레이드를 구분했다. 예약만 있을 때의 동시 동작은 코드 대조다.

- **계보** — `docs/superpowers/specs/2026-12-30-plan192-storage-balance-design.md`의 계획 192가 계획 53의 게시판, 계획 81의 예측, 계획 121·145·150의 디스크 이동을 연결했다. `07e2fcaf`에서 제7절에 0.1.51 실험실 결과가 추가됐다. 두 디스크를 옮긴 뒤 게스트 파일과 전체 디스크의 해시가 유지됐다고 기록한다. 이 검토에서 실장비 시험을 반복하지 않았다. 같은 VG로의 수동 이동 제한은 [디스크 옮기기](../volume-move/spec.md)에 적었다.
- **문서와 코드의 차이**
  - `D-1455` 계획 192 설계 제3절은 가득 차기까지 기간이 `days` 이하면 `filling`으로 분류한다고 설명한다. 정수 일수가 `days` 미만이어야 한다. 정확히 14일이고 기준이 14면 이 사유가 없다. `crates/orbivisor-api/src/storage_balance.rs::Model::pressure`.
  - `D-1456` 안내서 스토리지 균형 및 계획 192 설계 제3절은 목표 사용률 절반 아래로 비우지 않는다고 설명한다. 하한은 목표량 계산에만 적용한다. 시험은 37.5%를 목표로 5 GiB씩 옮겨 35%가 되는 결과를 단언한다. `crates/orbivisor-api/src/storage_balance.rs::Model::need` `crates/orbivisor-api/src/storage_balance.rs::Model::plan` `crates/orbivisor-api/src/storage_balance.rs::a_pool_that_grows_too_fast_is_not_emptied`.
  - 공유 LVM으로 이동하는 미리보기는 `volume-move`의 `D-1457`과 `Q-2013`을 참조한다.
- **시험이 없는 시나리오** — 아래는 시험이 핵심을 확인한 요구사항 중 코드로만 본 조건이다.
  - 기능 검사 순서와 HTTP 409 숫자, 롤백 제한, 그룹 이름 길이와 하이픈 위치. `rolling_upgrade_from_the_previous_build`는 이전 바이너리가 제공되고 이전 판이 이 기능을 모를 때만 CLI 오류 코드 끝을 확인한다.
  - 종료 후 60초와 자동 작업 종료 후 일정 조정. 통합 시험은 `settle=0`이다. 예측 실패, 예측 기간의 기본 창과 경계값, 정확한 목표량 산식과 원본 정렬도 코드로 봤다.
  - 저장 공간 식별자 구성, 공유 LVM 수신량과 실제 연결 복제에서 `whole`을 정하는 조건, 최근 실패·취소와 24시간 경계, 회차당 10건과 거절 50회 상한.
  - 종료 중인 노드 이름 순서, 계산 중 모드 변경, `managed-by`만 있는 경우, 사전 검사 거절과 3600초, 감사 설명, 다른 노드에서 읽기 오류, 진행 중 추천 유지와 Task id.
  - CLI의 JSON 출력과 재시도 상한, 웹에서 전부 이동 중이거나 요청이 실패한 경우와 Task 추적.
- **다루지 않는 것** — 설정 일반 규칙은 `cluster-settings`, 선언형 설정 비교는 `declarative-compare`, 예측 자료는 `capacity`, 일반 배치 응답은 `optimal-placement`, 균형 보기 진입은 `storage-pools`, 이동 실행과 취소는 `volume-move`, 종료 작업 정리는 `tasks`에서 다룬다.
- **남은 의문** — 모의 환경에서 추천 조회·권한·진행 작업·부족량 표시·설정 저장을 재현했다. `Q-2014`·`Q-2017`은 계산과 시작을 분리하고 `Q-2020`은 모델과 드라이버의 요청량을 대조해 부분 재현했다.
  - `Q-2014` 결함 의심 — 자동 이동 일부만 접수. 모든 디스크의 사전 검사 후 `begin_move`를 순서대로 실행하며 도중 실패 시 이미 만든 Task를 취소하지 않는다. 첫 디스크만 이동하면 VM의 디스크를 여러 풀로 나누지 않으려는 자동 시작 조건을 지키지 못할 수 있다. `crates/orbivisor-api/src/storage_balancer.rs::start` `crates/orbivisor-api/src/storage_balancer.rs::movable` `crates/orbivisor-api/src/disk_move.rs::begin_move`.
  - `Q-2015` 결함 의심 — 복수 디스크 추천의 조회 권한. 두 풀과 남은 첫 디스크 소유자만 검사한 뒤 추천 전체와 회차 당시 `vm_name`을 돌려준다. 게시 후 디스크 일부를 다른 VM에 연결하면 나머지 디스크나 이전 VM을 볼 권한과 달라질 수 있다. `crates/orbivisor-api/src/storage_balancer.rs::get_storage_balance` `crates/orbivisor-api/src/authz/owners.rs::volume`.
  - `Q-2016` 결함 의심 — 균형 보기 이동 권한 불일치. 웹은 원본·대상 두 풀의 `storage.allocate`로 단추를 결정한다. 일반 이동 API는 VM에 붙은 비공유 볼륨에 대해 해당 VM과 대상 풀을 본다. 가능한 이동 단추가 숨거나 실패할 단추가 보일 수 있다. `web/src/storage/balance/BalanceView.tsx::BalanceView` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz/owners.rs::volume` `crates/orbivisor-api/src/disk_move.rs::require_target`.
  - `Q-2017` 결함 의심 — 계산 후 정책 변경. 자동 시작 시 원본 이름과 일반 이동 가능 여부를 확인하지만 그룹에 특유한 권한·지우기 강도·선언형 레이블 조건을 다시 평가하지 않는다. 계산 후 작업 생성 전 풀 권한이나 정책이 변경되면 계산 시의 보호가 유지되지 않을 수 있다. `crates/orbivisor-api/src/storage_balance.rs::Model::compatible` `crates/orbivisor-api/src/storage_balance.rs::Model::startable` `crates/orbivisor-api/src/storage_balancer.rs::movable` `crates/orbivisor-api/src/storage_balancer.rs::start`.
  - `Q-2018` 결함 의심 — 그룹 밖에서 들어오는 이동의 공간. 미완료 이동 수는 세지만 원본이나 대상 자리가 모델에 없으면 사용량과 작업 중인 자리 표시를 모두 건너뛴다. 그룹 밖 원본에서 같은 그룹 안 대상으로 진행하는 수동 이동이 있으면 같은 자리를 자동 이동이 동시에 사용할 수 있다. `crates/orbivisor-api/src/storage_balance.rs::Model::count_running` `crates/orbivisor-api/src/storage_balance.rs::Model::startable`.
  - `Q-2019` 결함 의심 — 같은 공간의 남은 필요량. 원본마다 그 차례가 끝나면 `short`를 기록하고 후속 이동이 동일 공간의 `after`를 바꾸어도 갱신하지 않는다. 저장 공간을 공유하는 두 원본 중 뒤쪽에서 충분히 비워도 앞쪽의 `short_bytes`가 남을 수 있다. `crates/orbivisor-api/src/storage_balance.rs::Model::plan` `crates/orbivisor-api/src/storage_balance.rs::Model::moved` `crates/orbivisor-api/src/storage_balancer.rs::Round::groups`.
  - `Q-2020` 결함 의심 — 자동 이동의 공유 LVM 여유분. 수신량을 가상 크기와 할당량 중 큰 값으로 잡는다. 공유 LVM qcow2의 완전 할당치와 추가 여유분을 반영하지 않아 예상보다 많이 쓸 수 있다. 일반 이동 검사는 `Q-2013` 참조. `crates/orbivisor-api/src/storage_balance.rs::Model::cost` `crates/orbivisor-driver/src/storage/lvm.rs::lv_bytes` `crates/orbivisor-driver/src/storage/lvm.rs::qcow2_lv_bytes`.
  - `Q-2021` 결함 의심 — 그룹 편집 중 다른 변경 덮어쓰기. 웹은 편집본을 고정하지만 변경분과 저장 판은 현재 설정에서 다시 읽는다. 편집 도중 다른 관리자의 변경이 화면에 갱신되면 새 판으로 예전 값을 덮어쓸 수 있다. `web/src/storage/balance/BalanceSettings.tsx::BalanceSettings` `web/src/storage/balance/balance.ts::balancePatch`.

- **추가 대조** — 그룹 이동·계산 실패·예측 결측·동점·비동기 갱신·웹 조회 주기는 코드로 확인했다. 안내서의 95%와 루트 제한은 `D-1459`·`D-1460`, 이동 대상과 추천이 엇갈리는 경우는 `Q-2022`에 구분했다.
- **후속 시험** — [`Q-2014~Q-2022` 검증 결과](../../reviews/73ce2e6f/README.md#q-2014) · `73ce2e6f`.
