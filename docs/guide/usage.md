# 사용량(계량)

VM마다 **무엇을 얼마나 가졌나**(vCPU·메모리·붙은 볼륨 크기·전원 — 할당 구간)와 **얼마나 썼나**(CPU 초·디스크 바이트·게스트가 받은/보낸 바이트와
**패킷**)를 원장에 쌓고, 기간(1시간·1일·1주·1달·1년·달력·사용자 지정)별 합을 화면·CLI·API·CSV로 본다. VM을 지워도 남는다. 요금·청구서는 만들지
않는다 — 원장은 청구 기준 셋을 모두 담고 무엇에 얼마를 매길지는 요금 쪽(사내 쇼백·청구 도구)이 고른다.
웹은 **가상 머신 › 사용량**(`/usage`)과 VM 상세 **모니터 › 사용량**, CLI는 `orbivisorctl usage`다. 설계는 [계량 설계](../superpowers/specs/2026-12-03-metering-design.md).

- [쓸 수 있는 때와 권한](#쓸-수-있는-때와-권한)
- [무엇을 재나](#무엇을-재나)
- [청구 기준 셋](#청구-기준-셋)
- [실효와 보류](#실효와-보류)
- [덮음과 품질 표시](#덮음과-품질-표시)
- [전력량과 탄소](#전력량과-탄소)
- [확정](#확정)
- [기간과 시간대](#기간과-시간대)
- [화면](#화면)
- [CLI와 API](#cli와-api)
- [CSV 열 사전](#csv-열-사전)
- [OpenStack·VMware와 견줌](#openstackvmware와-견줌)
- [설정·보존·크기](#설정보존크기)
- [한계](#한계)

## 쓸 수 있는 때와 권한

- **모든 노드가 이 판(기능 `metering`)이어야** 계량이 시작된다. 리더가 그것을 보면 설정 `metering.enabled = true`를 한 번 쓰고(감사 로그에 시스템),
  그 순간이 **계량 시작**이며 그때 있던 모든 VM·볼륨이 첫 구간(`baseline`)을 받는다. 업그레이드한 클러스터도 마찬가지다. 섞인 판 동안은 아무것도
  쓰지 않으며 그동안의 사용은 장부에 없다(되찾을 수 없다). 웹은 "사용량 계량이 시작되지 않았습니다 — 모든 노드를 올리면 시작" 빈 화면을, API는 404
  `metering_unavailable`을 낸다. 노드 하나라도 기능이 없으면 사이드바의 사용량 메뉴도 숨는다.
- **권한은 새로 없다** — 그 구간의 **그때 폴더**에 `system.read`가 있으면 그 구간을 본다. 지금 VM이 있는 폴더가 아니라 그 구간 동안 있던 폴더다:
  달 중간에 `/teamA`에서 `/teamB`로 옮긴 VM은 teamA 사용자에게는 옮기기 전까지만, teamB 사용자에게는 옮긴 뒤만 보인다(쇼백이 맞다). 지운 폴더에
  있던 구간은 루트 `system.read`가 있는 사람만 본다. 볼 수 없는 구간은 합에서 빠지고 응답 `hidden_segments`(화면 "볼 수 없는 폴더의 구간 n개가 빠졌습니다")로
  알린다. 볼륨은 그 풀의 폴더를 따른다.
- 지운 VM도 그 규칙 그대로 보인다(VM 상세가 없으므로 `/usage`의 넓은 서랍이 대신한다).

## 무엇을 재나

**할당 구간(사건)** — Raft에 기록된 VM·볼륨 상태가 바뀌는 순간마다 "청구 모양" 하나를 남긴다. 리더가 시각을 찍으므로 노드 시계와 무관하고 노드가
죽어도 잃지 않는다. 같은 값을 다시 써도 구간이 생기지 않는다.

| 칸 | 뜻 |
|---|---|
| 전원 | `running`(QEMU가 돎 — 일시 정지·마이그레이션 중 포함) / `stopped` / `deleted` |
| vCPU·메모리 | **실효 값**(도는 VM은 지금 QEMU가 가진 값, 꺼진 VM은 설정 값) + 다르면 **보류 값**(다음 재시작 때 될 설정 값) |
| 디스크 | 붙은 볼륨 목록. 크기는 볼륨 자신의 구간(늘린 순간)에서 — VM의 디스크 GiB·시간 = 붙어 있던 구간 ∩ 볼륨 크기 구간 |
| NIC | NIC 수(사용자 모드 제외 수도) |
| CPU 정책·hugepages | 공유/전용 CPU(계획 64), hugepages — 다르게 매길 수 있게 |
| 폴더·이름·템플릿 | 그때 폴더 경로, 그때 이름, 템플릿이었는지 |
| 노드 | 돌던 노드(정보용 — 청구 기준이 아님) |
| 누가·무엇으로 | 바꾼 사람, 출처(웹·CLI·API·YAML 적용·Terraform·AI 도우미·자동 작업·시스템), 작업 id, 요청(감사 줄) id |

**사용 합(카운터)** — VM을 돌리는 노드가 5초 표본(차트와 같은 읽기)에서 누적 카운터의 **차이**를 UTC 정시 칸에 더해, 그 시간이 끝나고 2분 뒤 리더에
보낸다(`Command::Meter`). 아직 닫지 않은 지금 시간은 질의 때 노드에 물어 더한다.

| 값 | 단위 | 출처 |
|---|---|---|
| CPU 초 | 초 | QEMU 프로세스 전체의 CPU 시간(`/proc/<pid>/stat`) — 게스트 안 CPU 시간이 아니다(에뮬레이션·I/O 스레드 포함) |
| 디스크 읽기/쓰기 | 바이트·횟수 | QEMU `query-blockstats` 장치별 |
| 받은/보낸 바이트·**패킷** | 바이트·패킷 | VM tap 장치의 카운터를 **게스트 기준**으로(호스트의 tx = 게스트가 받음) |

재지 않는 것: 메모리 사용량(RSS — 게이지라 합이 아니다, 차트에 있음), 패킷 버림·오류, 노드 인터페이스의 패킷, 사용자 모드 NIC(`network: user` —
tap이 없음, 품질 `no_tap`), 스냅샷·백업이 차지한 저장소, thin 볼륨의 실제 쓴 바이트, 떠 있는 IP·부하 분산기.

카운터가 처음부터 다시 세는 일(QEMU 재시작, NIC·디스크 핫플러그, tap을 다시 만듦)은 그때 값을 통째로 차이로 더해 견딘다(`counter_reset` — 값은 맞다).
QEMU를 끄기 직전(멈춤·강제 정지·HA 강제 차단·마이그레이션 원본) 마지막으로 한 번 더 읽는다. 데몬을 다시 켜도 1분마다 쓰는 체크포인트로 이어 센다.
마이그레이션 중에는 원본·대상 노드가 같은 시간에 따로 칸을 내고 질의가 더한다(겹치지 않는다).

## 청구 기준 셋

| 기준 | 셈 | 열 |
|---|---|---|
| **할당** | 있는 동안 × 값(전원 무관) | vCPU·시간(할당), 메모리 GiB·시간(할당) |
| **실행** | 돌던 동안 × 값 | 실행 시간, vCPU·시간(실행), 메모리 GiB·시간(실행) |
| **사용** | 카운터 합 | CPU 초, 디스크 읽기/쓰기, 받은/보낸 바이트·패킷 |

디스크 GiB·시간은 기준과 무관하게 **붙어 있던 동안**(꺼진 VM도 — 저장소는 차지하므로)이고, 어디에도 붙지 않은 볼륨은 **연결되지 않은 볼륨** 탭에 따로
나온다. 화면은 기본이 **실행**이고 위의 "기준 실행 | 할당" 전환이 vCPU·메모리 열을 바꾼다(그 아래에 두 기준의 뜻이 늘 보이고, VM별에서 기간 내내 켜져 있던 VM만 있어 두 값이 같으면 그렇다고 말한다). API·CSV는 늘 둘 다 낸다. GiB = 1024 MiB.
속에서는 정수(vCPU·ms, MiB·ms, 바이트·ms)로 셈하고 **반올림은 마지막 한 번**(소수 셋째 자리)이다 — 반올림한 줄을 다시 더한 값은 합계 줄과 조금
다를 수 있으니, 다시 셈하려면 CSV의 원 정수 열을 쓴다.

## 실효와 보류

도는 VM의 vCPU·메모리를 바꾸면 바로 붙는 것(핫플러그)과 다음 재시작 때 붙는 것이 있다(노드·아키텍처·상한에 따라 — [VM 하드웨어 바꾸기](vms.md)).
장부는 **실효 값**(QEMU가 지금 가진 것)으로 셈한다. 설정만 바뀌고 아직 붙지 않은 값은 **보류**로 같이 남는다 — 화면 계단의 ◇ "다음 재시작 때",
API 구간의 `configured_vcpus`·`configured_memory_mib`. 다시 켜면 그때 실효 구간이 시작된다. 메모리 줄이기를 게스트가 받지 않아 설정보다 많이 도는
동안도 실효(많은 쪽)로 셈한다. 볼륨은 늘리기만 된다 — "줄이기"는 새 볼륨으로 바꾸기·떼기·지우기로 장부에 나타난다.

## 덮음과 품질 표시

**측정률**(coverage) = 측정이 덮은 시간 ÷ 그 기간에 VM이 돌던 시간(0~100 %). 노드가 갑자기 죽으면 그 노드의 열린 시간 칸은 잃는다 — 지어내 채우지
않고 덮음으로 드러낸다. 화면은 99 % 아래면 ⚠와 풍선(품질 목록)을 단다.

| 표시 | 뜻 |
|---|---|
| `partial` | 돌던 시간의 일부를 재지 못함(노드가 꺼졌거나 보고하지 않음) — 덮음 < 99 % |
| `counter_reset` | 카운터가 다시 세기 시작해 다시 잡음(값은 맞음) |
| `estimated` | 데몬 재시작 뒤 되찾은 몫이 정시를 넘어 시간 비율로 나눔 |
| `late` | 그 시간을 닫은 뒤 고쳐짐(같은 칸을 더 높은 판으로 다시 냄 — 한 번만 셈) |
| `clock_skew` | 노드 시계가 리더와 60초 넘게 다름(정시 칸 귀속이 그만큼 어긋날 수 있음) |
| `no_tap` | 사용자 모드 NIC라 네트워크를 잴 수 없음 |
| `no_blockstats` | 디스크 카운터를 읽지 못함 |
| `before_start` | 기간 일부가 계량 시작 전 |
| `power_estimated` | 그 시간 전력 원천이 추정(RAPL·모델) — 전력량·탄소가 거칠다. **`include=energy` 없는 내보내기에는 싣지 않는다**(바이트 그대로) |

## 전력량과 탄소

계획 93(기능 `usage-energy` — 모든 노드가 알 때만 쓴다). VM을 돌리는 노드가 5초마다 셈한 **VM 추정 전력 몫**(동적 = CPU 시간 비, 유휴 = 할당 메모리 비 —
공식은 [에너지와 전원 관리](energy.md#vm-전력-몫))을 다른 사용 합과 같은 정시 칸에 적분해 `energy_mwh`(밀리와트시)·`co2_mg`(그 표본 시각의 탄소 강도 —
[탄소](energy.md#탄소와-pue))를 쌓는다. 1 mWh·1 mg 아래 나머지는 VM마다 넘겨 이어 센다(작은 VM도 덜 세지 않게).

- **답.** `/usage/vms`·`/usage/vms/{key}`(합·막대)·`/usage/folders`의 합에 `energy_kwh`·`co2_kg`(셋째 자리, 0이면 빠짐), 정렬 키 `energy_kwh`·`co2_kg`.
  화면 **가상 머신 › 사용량**에 전력량(kWh)·CO₂(kg) 열.
- **내보내기.** `include=energy`일 때만 `vms`·`vm`·`folders` 끝에 `energy_kwh`·`co2_kg` 두 열(`volumes`에는 없음). 없으면 바이트까지 전과 같다(같은 장부에 전력 칸이
  있어도). CLI `orbivisorctl usage [vm|folders] --include energy`(표는 `TX_PKT` 뒤 `KWH`·`CO2_KG`, `-o csv`는 내보내기 그대로).
- **PUE를 곱하지 않는다**(VM 몫은 IT 부하). 노드 몫(`P_host` — 빈 자리·호스트)은 VM 장부에 없다 — 노드 kWh는 `orbivisorctl energy`.
- **추정이다.** 원천이 RAPL·모델이면 품질 `power_estimated`. 탄소 설정이 없던 시간은 탄소 0. 전력 원천이 없는 노드에서 돈 시간은 0이다.
- 곁 장부의 날 줄·날 합은 전력 칸이 있을 때만 새 형식(판 2)으로 쓴다 — 기능을 쓰지 않으면 바이트·`digest` 그대로. 전력 칸을 쓴 뒤 옛 판으로 되돌리기는 지원하지 않는다.

## 확정

기간 끝 + 7일이 지났고 그 기간의 시간 칸이 모두 닫혔으면 **확정**(`final: true`, 화면 "확정" 칩)이다 — 숫자가 더 바뀌지 않는다. 늦게 온 몫(노드가
꺼져 있다 돌아와 대기열을 보냄)은 기한 없이 받으므로, **청구서에는 확정된 기간만** 쓴다. 지금 시간이 든 기간은 "현재 시간 포함 — 미확정"이다.

## 기간과 시간대

- 고정 기간: 지금까지 **1시간·24시간·7일·30일·365일**(롤링)과 달력 **오늘·어제·이번 주·지난주·이번 달·지난달·올해·작년**, 그리고 사용자 지정
  (시작·끝). 화면은 고른 창을 늘 **연도 포함 절대 시각**과 시간대로 한 줄에 보인다(`2026-12-01 00:00 ~ 2026-12-04 14:27 (Asia/Seoul)`).
- 저장은 모두 UTC다. 달력 경계(날·주·달·해)는 요청의 시간대(IANA 이름 — 웹은 이 브라우저, CLI는 이 컴퓨터, API는 `tz`, 없으면 UTC)로 서버가
  자른다. 주는 월요일 시작(ISO). 여름 시간(DST)으로 23·25시간인 날도 그대로다.
- 할당 구간은 ms까지 정확히 자른다. 사용 칸은 **UTC 정시 칸**이라 롤링 기간이나 정시가 아닌 시간대(+05:30 등)의 경계는 정시로 맞춰진다 — 응답
  `window`(사용 칸이 덮은 창)와 `hour_aligned: false`가 알리고, 화면은 창이 다르면 풍선으로 보인다. 날 합으로 접힌 오래된 기간(기본 400일 넘음)은
  날 단위다.

## 화면

- **가상 머신 › 사용량**(`/usage`) — 탭 **VM별 · 폴더별 · 붙지 않은 볼륨**. 기간 고르기, 기준 실행 | 할당, 찾기·폴더 칩·"삭제된 VM 포함"·"템플릿 포함"
  (서버 질의 — 합계 줄이 거른 줄의 합), 열 머리를 눌러 정렬, 큰 수는 `12.4 M`·`3.2 GiB`로 묶고 풍선에 정확한 값, 아래 합계 줄. 좁은 화면에서는
  덜 중요한 열(메모리·디스크·바이트·CPU 초·디스크 읽기/쓰기 순)이 숨고 휴대폰은 카드다. **내보내기**(CSV·JSON)는 지금 화면의 질의 그대로다.
  살아 있는 VM 이름은 그 VM의 모니터 › 사용량으로, 지운 VM은 넓은 서랍으로 연다. 폴더별은 경로 트리(하위 포함, 지운 폴더 꼬리표).
- **VM 상세 › 모니터 › 사용량**(`?tab=monitor&view=usage`, 보기 전환 "지표 | 사용량") — 할당 계단(vCPU·메모리·디스크 볼륨마다, 꺼진 구간 빗금,
  보류 ◇), 바뀐 곳 세로 줄을 누르면 판(언제·누가·무엇으로·작업 링크·감사 줄 id), 합계 한 줄, 네트워크 막대(시간·날·주·달, 패킷/바이트, 받음·보냄,
  풍선에 정확한 값·품질), CPU 초·디스크 막대(접힘), "표로 보기"(구간 표·막대 표), CSV. 기간은 지표 보기와 같은 범위(1시간~1년)를 나눈다.
- **지표 보기의 네트워크 차트 머리** — "이 기간 받음 n 패킷 · n GiB / 보냄 …"(장부 합계, 풍선에 실제 창).

## CLI와 API

```bash
orbivisorctl usage                                   # 이번 달(이 컴퓨터 시간대) VM별 표
orbivisorctl usage --period prev-month --tz Asia/Seoul -o csv > 2026-11.csv
orbivisorctl usage --from 2026-11-01T00:00:00+09:00 --until 2026-12-01T00:00:00+09:00 --folder /prod --deleted
orbivisorctl usage vm web-01 --period 1w             # 할당 구간 표 + 단계 막대(지운 VM은 id로)
orbivisorctl usage folders --period this-month
orbivisorctl usage volumes --unattached
orbivisorctl usage ledger                            # 구성원마다 장부 요약 — 같은지(클러스터 읽기 권한)
orbivisorctl usage --include energy -o csv > energy.csv   # 끝에 energy_kwh·co2_kg(계획 93)
orbivisorctl usage --include energy,gpu -o csv > all.csv  # 그 뒤에 gpu_hours_*(계획 94)
```

표의 시각은 연도 포함 절대 시각이다. `-o csv`는 서버 내보내기를 그대로 받는다(아래 열). `-o json`은 API 답 그대로.

| 끝점 | 답 |
|---|---|
| `GET /api/v1/usage/vms` | VM 줄마다 기간 합 + `totals`·`total_rows`(`q`·`folder`·`include=deleted,templates`·`sort`·`page`·`per_page` ≤ 1000) |
| `GET /api/v1/usage/vms/{id 또는 이름}` | 한 VM(지운 것도): 할당 구간(`segments` — 실효·보류·노드·`changed_by`), 디스크 크기 구간(`disks`), 단계 막대(`step=hour\|day\|week\|month\|year`, 점 ≤ 1000), 합계 |
| `GET /api/v1/usage/folders` | 폴더(하위 포함)별 — 구간마다 그때 폴더로 나눔 |
| `GET /api/v1/usage/volumes?attached=false` | 붙지 않은 동안의 볼륨 GiB·시간(`true`면 붙은 동안, 없으면 전부) |
| `GET /api/v1/usage/ledger` | 구성원마다 장부 요약(`digest` — FNV-1a 64, 16진수)과 그 순간 적용한 Raft `index`·메우지 못한 `gaps`·잃은 `lost`·답하지 못한 `error`, 모두 같으면 `agree: true`(아래) |
| `GET /api/v1/usage/export?kind=vms\|vm\|folders\|volumes&format=csv\|json` | 위와 같은 질의를 흘려 냄(감사 `usage.export`), `include=energy`면 끝에 전력 두 열, `include=gpu`면 GPU 시간 열(아래) |

기간은 모두 같은 매개변수다: `period`(`1h`·`1d`·`1w`·`1mo`·`1y`·`today`·`yesterday`·`this_week`·`prev_week`·`this_month`(기본)·`prev_month`·`this_year`·
`prev_year`·`custom`) 또는 `from`·`until`(유닉스 ms 또는 RFC 3339), `tz`. 모든 답의 머리: `from_ms`·`until_ms`·`tz`·`window`·`hour_aligned`·`open`·
`final`·`started_ms`(계량 시작)·`hidden_segments`. 128비트 원 정수(`*_ms_*`·`disk_byte_ms`)는 JSON에서 글이다.

**장부 요약**(`usage ledger`)은 구성원(투표 멤버·learner — 관찰 노드는 장부가 없다)의 장부가 같은지 보는 진단이다. 답한 노드가 모든 구성원에게
노드 사이 RPC로 함께 묻고, 각 구성원은 적용 위치와 장부 읽기를 저장소 스레드에서 한 순간에 잡는다. 적용 위치는 다른 쓰기(도는 VM 상태)로 계속
오르므로 요약이 다르면 세 번까지 다시 묻는다. `gaps`가 있는 구성원은 이웃에서 메우는 중이라(몇 분) 다를 수 있다. 옛 판 노드는 `error`로 보인다.
`lost`는 어느 구성원에게도 없어 메울 수 없던 Raft index 구간이다 — 그 구간에 생긴 바뀜 사건·시간 칸이 장부에 없어 그때의 사용량이 빠진다(아래).

## CSV 열 사전

RFC 4180, UTF-8(BOM 없음), 줄 끝 LF, 열 이름·차례 고정(영어 snake_case). 시각은 ISO 8601 UTC(`2026-12-03T05:00:00Z`)이고 요청 시간대 열이 하나
붙는다. 소수는 고정 셋째 자리. **같은 질의·같은 장부면 바이트까지 같다** — 만든 시각은 본문이 아니라 응답 머리 `Orbivisor-Generated-At`, 장부
위치는 `Orbivisor-Metering-Index`(답한 구성원이 적용한 Raft index). 칸이 `=`·`+`·`-`·`@`로 시작하면 앞에 `'`를 붙인다(표 계산기 수식 주입 막기).

앞 열(종류마다):

| 종류 | 열 | 줄 차례 |
|---|---|---|
| `vms` | `period_from`·`period_until`·`tz`·`vm`·`name`·`folder`·`folder_path`·`deleted`·`template` | 폴더 경로, 이름, id |
| `vm` | `period_from`·`period_until`(막대 하나)·`tz`·`label`(지역 날짜·시각)·`vm`·`name` | 시간 차례 |
| `folders` | `period_from`·`period_until`·`tz`·`folder`(루트는 빈 칸)·`folder_path`·`deleted`·`vms` | 경로 |
| `volumes` | `period_from`·`period_until`·`tz`·`volume`·`name`·`pool`·`pool_backend`·`folder`·`deleted`·`size_bytes`·`ms`·`gib_hours`·`byte_ms` | 풀 이름, 이름, id |

합 열(`vms`·`vm`·`folders` 뒤에 이 차례로):

| 열 | 단위 | 뜻 |
|---|---|---|
| `running_hours` | 시간 | 돌던 시간 |
| `vcpu_hours_allocated` · `vcpu_hours_running` | vCPU·시간 | 할당(있는 동안) · 실행(돌던 동안) |
| `memory_gib_hours_allocated` · `memory_gib_hours_running` | GiB·시간 | 같은 둘, GiB = 1024 MiB |
| `disk_gib_hours` | GiB·시간 | 붙어 있던 볼륨(전원 무관) |
| `cpu_seconds` | 초 | QEMU 프로세스 CPU 시간 |
| `disk_read_bytes` · `disk_write_bytes` · `disk_read_ops` · `disk_write_ops` | 바이트 · 횟수 | |
| `net_rx_bytes` · `net_tx_bytes` · `net_rx_packets` · `net_tx_packets` | 바이트 · 패킷 | 게스트 기준 받음(rx)·보냄(tx) |
| `coverage` | 0~1 | 덮음 |
| `quality` | 글 | 품질 표시, `;`로 여럿 |
| `present_ms` · `running_ms` | ms | 있던 시간 · 돌던 시간(원 정수) |
| `vcpu_ms_allocated` · `vcpu_ms_running` | vCPU·ms | 원 정수(128비트) |
| `memory_mib_ms_allocated` · `memory_mib_ms_running` | MiB·ms | 원 정수 |
| `disk_byte_ms` | 바이트·ms | 원 정수 |
| `cpu_ns` | ns | 원 정수 |
| `measured_ms` | ms | 측정이 덮은 시간 |

`include=energy`일 때만 끝에 두 열이 더 붙는다(`vms`·`vm`·`folders`):

| 열 | 단위 | 뜻 |
|---|---|---|
| `energy_kwh` | kWh | 추정 전력량(셋째 자리, PUE 곱하지 않음) |
| `co2_kg` | kg CO₂e | 잰 때의 강도로 셈한 탄소(셋째 자리) |

`include=gpu`(계획 94)면 그 뒤에 표에 나온 GPU (풀, 프로필)마다 `gpu_hours_<풀>_<프로필>`(passthrough는 `gpu_hours_<풀>`, GPU 시간 — 셋째 자리, 할당 하나 = 1)
열이 붙는다(`vms`·`vm`·`folders`). GPU를 쓰지 않으면 열이 없다. CLI는 `usage --include gpu`(`energy,gpu`로 함께 — 표에는 GPU 단위·시간 합 `GPU_H`), 질의 답의
합에는 `gpu: [{pool, profile?, hours}]`가 든다([GPU 할당량·계량](gpu.md#할당량계량)).

요금 쪽이 다른 반올림·단위로 다시 셈하려면 원 정수 열을 쓴다(예: vCPU·시간 = `vcpu_ms_running` ÷ 3,600,000).

## OpenStack·VMware와 견줌

| | Orbivisor | OpenStack | VMware(vCenter + Aria) |
|---|---|---|---|
| 할당 | 사건 구간(Raft — 리더 시각, 누가·무엇으로) | Nova `os-simple-tenant-usage`(켠·끝난 시각), Gnocchi 리소스 이력 | Aria Operations 가격 정책의 할당 기준 |
| 사용 | 누적 카운터 차이, UTC 시간 칸, 패킷 포함 | Ceilometer 누적 카운터 폴링(`network.incoming.packets` 등) → Gnocchi | vCenter 성능 카운터(`net.packetsRx/Tx`) |
| 요금 | 없음(장부만 — CSV로 넘김) | CloudKitty 요금표 | Aria 가격 카드·정책 |
| 기준 | 할당·실행·사용 모두 냄 | 요금 쪽이 고름 | 할당·사용 기준을 고름, 꺼진 VM은 저장소만 등 |
| 빈틈 | 덮음·품질로 드러냄(지어내지 않음) | 폴링이 빠지면 빈 점 | 수집 간격의 빈 점 |
| 지운 VM | 남음(설정한 해만큼) | 이력에 남음(보존은 Gnocchi 정책) | 보존 기간 동안 |

공통점은 **할당은 바뀜 사건의 구간으로, 사용은 누적 카운터의 차이로 재고, 무엇으로 매길지는 요금 쪽이 고른다**는 것이다. Orbivisor는 따로
설치할 수집기·시계열 DB 없이 클러스터 안에(구성원마다 한 벌) 두고, 사용 칸을 Raft로 옮겨 같은 칸을 두 번 받아도 한 번만 셈한다.

## 설정·보존·크기

설정 `metering`(`PATCH /api/v1/settings`의 `{"metering": {...}}` 또는 선언형 `kind: Settings`의 `spec.metering`):

| 키 | 기본 | 범위 | 뜻 |
|---|---|---|---|
| `enabled` | `true`(리더가 처음 켬) | | 끄면 그동안 사건·사용 칸을 내지 않는다(빈 구간). 다시 켜면 새 시작 |
| `hourly_retention_days` | 400 | 31~1100 | 시간 칸을 남기는 날 수. 지나면 날 합으로 접는다 |
| `retention_years` | 5 | 1~10 | 날 합과 바뀜 사건을 남기는 해 수 |

- 장부는 Raft 스냅샷 밖의 곁 파일 `{data_dir}/metering.redb`에 구성원마다 한 벌이다(관찰 노드는 없음 — 질의는 구성원으로 넘긴다). 스냅샷·설정 이력의
  크기는 계량 전과 같다. 스냅샷으로 따라잡은 구성원은 빈 구간을 이웃에서 받아 메우고, 그동안의 질의는 빈틈 없는 구성원이 답한다. 구성원마다 아직 못
  받은 부분만 묻고(그 구성원에게도 없는 부분은 다음 구성원에게), **모든 구성원이 답했는데도 아무에게도 없는 부분은 잃은 구간(`lost`)으로 옮긴다**
  (로그 경고 `that part is lost`). 모든 구성원이 빈 저장소로 다시 합류했거나(2노드 넘겨받기를 거듭함) 상태 복원(`orbivisord restore-state`)으로
  모든 장부가 그 앞을 모를 때다 — 그러지 않으면 모든 구성원이 빈 구간을 안은 채 사용량 질의에 영영 답하지 못한다(`metering_unavailable`). 꺼진
  구성원·옛 판 구성원이 있으면 그 구성원에게 있을 수 있으니 잃었다고 하지 않고 기다린다.
  알려진 한계: 2노드 넘겨받기나 상태 복원으로 `cluster.redb`만 바뀌고 `metering.redb`는 남은 구성원은 장부 내용이 있어도 index 1부터 빈 구간으로
  적는다. 그 구성원도 가진 사건은 내주므로 빠지지는 않지만, 그 구간이 `lost`로도 표시되고 다시 확인하지 않는다 — 그 구간의 사용량은 장부대로 맞고
  `lost` 표시만 실제보다 넓다. 한 구성원이 알리는 없는 구간은 1,024개까지만 받는다(넘으면 대답이 없는 것으로 쳐 잃었다고 하지 않는다).
- 보존 정리는 구성원마다 하루 한 번이다. 크기: VM 1,000개 정상 상태(시간 칸 400일 + 날 합 5년 + VM마다 사건 50개)가 약 360 MiB(파일은 redb가 두 배씩
  늘려 약 0.5 GiB 계단). 하루 여러 번 껐다 켜는 VM이 많으면 사건 몫이 늘어난다. 장시간 측정(`scripts/soak-lab.sh`)이 노드마다 `ledger_mib`로 잰다
  ([신뢰성](../reliability.md)).
- 노드 쪽 파일: `{data_dir}/metering/open.json`(1분 체크포인트), `{data_dir}/metering/outbox/`(보낼 시간 칸 — 커밋되면 지움).

## 한계

- 노드가 갑자기 죽으면 그 노드의 열린 시간 칸(체크포인트 뒤 최대 1분 + 닫기 전 몫)은 잃는다 — 덮음으로 보인다. 6시간보다 늦은 몫도 잃는다.
- 사용 칸은 시간 단위다 — 롤링 기간·정시가 아닌 시간대 오프셋의 경계는 정시로 맞춰진다(`window`·`hour_aligned`). 할당 구간은 ms 정확.
- CPU 초는 QEMU 프로세스 전체다(TCG 노드에서는 게스트 안 CPU 시간과 크게 다르다).
- 계량을 켠 뒤 옛 판으로 되돌리기는 지원하지 않는다. 계량 시작 전과 섞인 판 동안의 과거는 없다.
- 요금표·청구서·통화·기간 잠금, 폴더 비용(쇼백 금액), 바깥 시계열 DB로 보내기, Prometheus 누적 카운터는 없다(후속).
