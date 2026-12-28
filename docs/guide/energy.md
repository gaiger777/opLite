# 에너지와 전원 관리

노드가 지금 몇 W를 쓰는지 읽어 기록하고(기간 kWh·탄소), VM마다 추정 몫을 보이며 계량 장부에 VM의 kWh·탄소를 쌓는다. **DPM**(분산 전원 관리)은
클러스터가 한가하면 안전한 노드 하나를 비워 OS로 끄고(**대기**), 부하·HA 대비·노드 장애·자리 모자람에 Wake-on-LAN·BMC·명령으로 깨운다(계획 93).
BMC가 없는 노드도 **스마트 랙 PDU**의 콘센트 계량으로 벽 전력을 정확히 읽고, 원하면 그 콘센트를 끄고 켜 깨운다(계획 123).
처음 보는 사람은 [README](../../README.md)의 빠른 시작부터. 하드웨어 읽기 일반은 [하드웨어 감시](hardware.md), HA 대비(N+1)는
[용량 계획](capacity.md#ha-대비n1), VM 사용량 장부는 [사용량(계량)](usage.md)에 있다. 설계는 [에너지 설계](../superpowers/specs/2026-12-07-energy-design.md).

- [쓸 수 있는 때와 권한](#쓸-수-있는-때와-권한)
- [전력 읽기: 원천과 차례](#전력-읽기-원천과-차례)
- [스마트 PDU](#스마트-pdu)
- [기록과 kWh](#기록과-kwh)
- [VM 전력 몫](#vm-전력-몫)
- [탄소와 PUE](#탄소와-pue)
- [계량에 걸기](#계량에-걸기)
- [DPM: 모드와 설정](#dpm-모드와-설정)
- [언제 끄고 언제 깨우나](#언제-끄고-언제-깨우나)
- [안전 규칙](#안전-규칙)
- [깨우기 준비](#깨우기-준비)
- [깨우기 시험](#깨우기-시험)
- [손으로 대기·깨우기](#손으로-대기깨우기)
- [단계와 리더 바뀜](#단계와-리더-바뀜)
- [대기 노드와 업그레이드](#대기-노드와-업그레이드)
- [경보·감사·Prometheus](#경보감사prometheus)
- [CLI·API 요약](#cliapi-요약)
- [웹](#웹)
- [시험](#시험)
- [한계](#한계)

```bash
orbivisorctl node power svc01                    # 지금 W·원천·나이, 유휴 W, 원천마다 값, WoL 포트
# node svc01: 238 W (bmc_redfish, 41 s old)
# idle: 142 W (learned)
# sources: bmc_redfish 238 W · rapl 61 W · ipmi_inband - (ipmitool not found: install ipmitool)
# wake-on-lan: eno1 3c:ec:ef:00:00:01 off
orbivisorctl energy                              # 클러스터 지금 W, 오늘·이번 달 kWh·탄소, 노드마다
orbivisorctl energy history --node svc01 --range week
orbivisorctl energy carbon set --intensity 424 --timezone Asia/Seoul --pue 1.4
orbivisorctl dpm status                          # 모드, 리더의 마지막 판단(끄기를 멈춘 까닭·추천), 노드마다 단계
orbivisorctl dpm preview mode=auto               # 이 설정이면 무엇을 끄나 — 아무것도 바꾸지 않는다
orbivisorctl node standby svc04 --dry-run        # 손 대기의 판정만
```

## 쓸 수 있는 때와 권한

- **기능 셋.** 모든 노드가 이 판이어야 쓴다 — 아니면 **409** `cluster_upgrading`.
  - `power-metrics`: 표본의 전력 칸, `NodeStatus.power`, 기록(`metrics/power/`), `GET /energy*`, `node hardware set --power-…`, 탄소 설정, 경보 지표 `power_w`.
  - `dpm`: 노드 전원 관리 설정(`NodePower`), DPM 설정, 대기·깨우기 Task, 강제 차단 명령 방법의 `on` 칸, 경보 `node_wake_failed`, 리더 전원 관리자.
  - `usage-energy`: 계량 장부의 kWh·탄소 칸, 사용량 응답 칸, 내보내기 `include=energy`.
- **기능을 쓰지 않는 클러스터는 그대로다.** 전력 원천이 없고 탄소 설정이 없고 DPM이 `off`(기본)면 Raft 바이트·기존 RRD 파일·계량 내보내기 바이트·웹 요청이
  계획 93 앞과 같다.
- **되돌리기.** 0.1.24부터는 [되돌리기 확인](patching.md#되돌리기)이 지울 기록을 알려 준다. 데이터 형식 번호는 그대로 1이라 업그레이드하는 동안은 앞 판으로 되돌려도 된다. 업그레이드를 마치고 기능을 쓴 뒤 노드를 앞 판으로 내려 깔려면 먼저
  대기 노드를 깨우고 전원 관리 설정(`NodePower`)·`energy` 설정·`node_wake_failed` 규칙을 지운다([되돌리기 전에 지울 것](cluster.md#되돌리기-전에-지울-것)). 계량 장부에
  전력 칸이 쌓였으면 되돌릴 수 없다(계획 87과 같은 규칙).
- **권한.** 새 권한은 없다. 읽기(`GET /energy*`·`/nodes/{key}/power`·`/nodes/{key}/power-settings`·`/dpm`·`POST /dpm/preview`)는 루트 `cluster.read`(viewer도
  된다), 바꾸기(전원 관리 설정·대기·깨우기·깨우기 시험·추천 적용·`PATCH /settings`의 `energy`)는 루트 `cluster.admin`(admin)이다. 노드를 끄는 일이라 operator에
  없다. 위트니스는 전원 관리 설정을 둘 수 없다(**400**).

## 전력 읽기: 원천과 차례

노드가 **자기** 전력을 읽어 5초 표본(`NodeSample.power_w`·`power_source`·`power_age_s`·`power_estimated`)에 싣는다. 원천은 위에서부터 차례로, 값을
내는 첫 원천(설정·장치가 있고 마지막 읽기가 원천 간격의 세 배 안)을 쓴다.

| 원천(`source`) | 무엇을 | 어디서 | 간격 | 품질 |
|---|---|---|---|---|
| `pdu` | 노드 콘센트의 실효 전력(벽 전력, 이중 전원은 합) | 리더가 [스마트 PDU](#스마트-pdu)를 읽어 노드에 보냄(PDU 누적 kWh 카운터로 맞춤) | 30초 | 잼 |
| `bmc_redfish` | 시스템 입력 전력(벽 전력) | `Chassis/{id}/EnvironmentMetrics`의 `PowerWatts` → 없으면 옛 `Power`의 `PowerControl[0].PowerConsumedWatts` → 없으면 PSU `PowerInputWatts` 합 | 60초 | 잼 |
| `bmc_ipmi` | 〃 | IPMI over LAN `dcmi power reading` → 없으면 `sdr elist`의 W 센서(합계 센서 먼저, 없으면 PSU 입력 합) | 60초 | 잼 |
| `ipmi_inband` | 〃 | `/dev/ipmi0`로 같은 두 명령(BMC를 두지 않은 노드만) | 30초 | 잼 |
| `hwmon_meter` | 시스템 전력계 | hwmon `name == power_meter`(ACPI `acpi_power_meter`)의 `power1_average`(µW) | 5초 | 잼 |
| `rapl` | CPU 패키지 + DRAM만 | `/sys/class/powercap/intel-rapl:*`(AMD도 같은 이름)의 `energy_uj` 차이(감김 처리), 하위 영역은 빼고 `dram`만 더함, `psys`는 뺌 | 5초 | **추정**(+ `rapl_overhead_w`) |
| `model` | 직선 추정 | `idle_w + (max_w − idle_w) × CPU 사용률` — 둘 다 설정했을 때만 | 5초 | **추정** |

- **설정.** `orbivisorctl node hardware set NODE --power-source auto|pdu|bmc|ipmi_inband|hwmon|rapl|model|none [--idle-w W] [--max-w W] [--rapl-overhead-w W] [--pdu-outlet PDU/콘센트 …]`
  (`0`은 그 칸을 지움, 다른 `hardware set`은 전력 설정을 그대로 둔다). API는 `PUT /nodes/{key}/hardware-settings`의 `power{source, idle_w?, max_w?, rapl_overhead_w?, outlets?}`.
  `auto`(기본)는 위 차례, 나머지는 그 원천만, `none`은 읽지 않는다. W는 1~20,000, `idle_w < max_w`, `model`은 둘 다 있어야 한다. 웹은 하드웨어 탭의 **전력 소스** 대화상자.
- **BMC는 하드웨어 감시의 것을 쓴다**([BMC 연결](hardware.md#bmc-연결)) — 전력을 위해 따로 적지 않는다. 전력 읽기 때문에 Redfish 시간당 요청 상한이 120 → **180**이
  되었고, 전력은 회차 끝에 예산 여유가 있을 때만 읽는다(상세·이벤트 기록을 굶기지 않음).
- **in-band DCMI**는 BMC를 두지 않은 노드에서만 읽고, 한 번 값이 없으면 지원 안 함으로 보고 SDR W 센서로 간다.
- **RAPL은 벽 전력이 아니다.** 팬·디스크·NIC·전원 손실이 없다 — 화면 꼬리표 "RAPL(CPU·메모리)", 표본 `power_estimated: true`. 노드의 나머지 몫을 아는 만큼
  `--rapl-overhead-w`로 더한다. RAPL 카운터는 root만 읽는다(orbivisord는 root). 가상 머신(실험실·CI 러너)과 ARM 서버에는 대개 없다.
- **유휴 전력.** `idle_w`를 두면 그것, 없으면 **배운다**: 노드가 자기 전력 기록의 지난 1주 30분 칸(48개 이상)에서 MIN의 5번째 백분위(AVG 중앙값 이하로
  자름)를 셈한다. 배우면 24시간, 못 배우면 1시간 뒤 다시 본다. 지금 원천이 추정(RAPL·모델)이면 배우지 않는다. 노드 상태 `power.idle_w`·`idle_learned`.
- **원천이 바뀌면**(BMC가 끊겨 RAPL로) 표본의 원천 꼬리표와 노드 상태의 요약(`NodeStatus.power{source, sources, idle_w, idle_learned}`, 바뀔 때만 씀)이 바뀐다.
  원천이 하나도 없는 노드는 노드 상태에 쓰지 않는다(WoL 포트는 `GET /nodes/{key}/power`의 지금 값에만).
- **WoL 포트.** 노드가 물리 이더넷 포트마다 `ethtool`로 `Supports Wake-on`·`Wake-on`을 읽는다(본딩은 포트마다, 영구 MAC). `ethtool`이 없거나 virtio NIC면
  빈 목록이다. 전원 관리 대화상자의 포트 고르기가 이것으로 MAC을 채운다.
- **보기.** `orbivisorctl node power NODE`, `GET /api/v1/nodes/{key}/power`(`{node, summary, live, live_missing}` — 지금 값은 노드 사이 RPC로 물음, 옛 노드·오프라인이면
  `live_missing`), 노드 개요의 **전력** 구획.

## 스마트 PDU

콘센트마다 전력을 재는 랙 PDU(metered/switched)가 있으면 BMC 없이 노드 벽 전력을 정확히 읽는다(계획 123). 리더가 PDU마다 한 질의로 모든 콘센트를 읽고,
노드에 매핑한 콘센트를 더해(이중 전원이면 두 콘센트의 합) 그 노드에 보낸다 — 원천 `pdu`는 `auto` 차례의 맨 앞이다.

```bash
# SNMPv3 authPriv(SHA-256·AES) — 비밀번호는 파일(줄마다 password=… priv_password=…)이나 터미널에서
orbivisorctl pdu add rack1-a --address 10.0.9.21 --protocol snmp --user orbi-ro --secrets-file pdu.secrets
orbivisorctl pdu test rack1-a          # API 노드에서 한 번 읽기: 제조사·모델·입력 W·콘센트마다 W·kWh·켜짐
# pdu rack1-a: read from svc01 (apc, APC Web/SNMP Management Card (AP8858)), input 420.0 W
# OUTLET  NAME     POWER    ENERGY    STATE
# 1       svc01-a  120.0 W  100.0 kWh on
# Redfish 랙 PDU(DMTF PowerEquipment) — 먼저 인증서 지문을 재어 PDU 화면의 것과 견준다
orbivisorctl pdu probe 10.0.9.22
orbivisorctl pdu add rack2 --address 10.0.9.22 --protocol redfish --user pdu-ro --fingerprint AB:CD:… --secrets-file pdu2.secrets
orbivisorctl node hardware set svc01 --pdu-outlet rack1-a/1 --pdu-outlet rack1-b/1     # 이중 전원
orbivisorctl pdu list                  # 읽힘·콘센트 수·제어·오류
```

- **프로토콜과 제조사.** SNMP는 sysObjectID로 프로필을 찾는다(`--vendor auto`, 기본): APC PowerNet-MIB `rPDU2`(콘센트 W·0.1 kWh, 장치 입력), Raritan PDU2-MIB
  (센서 `activePower`·`activeEnergy`, 소수 자리 반영), Eaton EATON-EPDU-MIB(`outletWatts`·`outletWh`, 입력 total), Vertiv/Geist VERTIV-V5-MIB(`pduOutletMeterRealPower`·
  `pduOutletMeterEnergy`). 모르는 PDU면 "unknown vendor (sysObjectID …)"라 알리니 `--vendor`로 고른다. Redfish는 `/redfish/v1/PowerEquipment/RackPDUs/{id}/Outlets`의
  `PowerWatts.Reading`·`EnergykWh.Reading`·`PowerState`(`$expand`가 되면 한 번에, 아니면 매핑한 콘센트만 하나씩 — 32개까지), `--rack-pdu`가 없으면 첫 멤버.
- **콘센트 id.** SNMP는 콘센트 번호(APC·Vertiv `1`), 장치가 여럿이면 `장치.콘센트`(Raritan 둘째 PDU `2.3`, Eaton 둘째 장치 `1.3` — 첫 장치는 번호만). Redfish는 콘센트
  리소스 `Id`(`OUTLET3`·`A3`). `pdu test`가 쓸 id를 보인다. 노드마다 8개까지, 한 콘센트는 한 노드만(**409** `outlet_in_use`), 없는 PDU는 **400**.
- **읽기.** 리더가 PDU마다 `poll_secs`(15~30초, 기본 20 + PDU마다 0~2초 흔들기)로 한 회차를 읽는다(SNMP는 GETBULK로 열을 함께 걷기 — 요청 32개까지, UDP 3초 × 3번;
  회차 전체 15초). 실패하면 30초 → 60 → … 5분까지 물러난다. PDU 상태(`status{reachable, vendor, model, outlets, error}`)는 바뀔 때만 Raft에 쓴다(W 값은 쓰지 않음).
  노드 합은 매핑한 콘센트가 모두 새 값일 때만 보낸다(반쪽 합은 보내지 않음) — 받지 못하면 노드는 90초 뒤 다음 원천으로 내려간다.
- **누적 kWh로 맞춤.** 콘센트 W는 순간 값이라 회차 사이를 놓친다. 리더가 PDU의 누적 카운터 차이(감김 — APC 2³¹×0.1 kWh, 다른 제조사 2³² Wh — 과 초기화·교체를
  처리: 줄었거나 20 kW로 그동안 쓸 수 있는 것보다 크면 그 회차만 버림)와 보낸 W의 적분을 견주어, 보내는 W를 15분 시간 상수로 ±10%까지 고친다. 그래서 기록의 kWh가
  PDU 계량과 거의 같다. 카운터 한 눈금보다 작은 차이는 고치지 않는다(APC는 100 Wh). 리더가 바뀌면 새로 센다.
- **매핑 확인.** 노드가 받은 PDU W를 자기 다른 측정 원천과 견준다 — 벽 원천(BMC·IPMI·전력계)과 `max(40 W, 30%)` 넘게 다르거나, RAPL보다 20 W 넘게 작거나, 켜진
  노드인데 5 W 아래(빈 콘센트·다른 서버의 콘센트)면 어긋남이다. **5분 이어질 때만** 노드 상태 `power.pdu_check{pdu_w, other, other_w, since}`에 쓰고(맞으면 5분 뒤
  지움) `node power`·전력 원천 대화상자가 "콘센트 매핑을 보세요"로 알린다. 새 경보 종류는 없다.
- **보안.** SNMP는 v3 authPriv만 기본이다(인증 SHA-256·384·512, 암호 AES-128 — noAuth·DES 없음, 비밀번호 8자 이상). v2c 커뮤니티나 SHA-1은 `--allow-legacy`를 함께
  줄 때만 받고 보안 점검 `pdu-legacy`가 경고한다. Redfish는 HTTPS만이고 인증서 SHA-256 지문을 고정한다(지문이 다르면 TLS 안에서 끊어 Basic 자격 증명을 보내지
  않는다, 리다이렉트 따르지 않음, 답 1 MiB·10초). 지문 없이 더하면 **409** `untrusted_certificate`(`details.fingerprint`)로 알려 준다. 읽기 계정은 읽기 전용을 권한다.
  비밀번호는 BMC·강제 차단 자격 증명과 같이 Raft에만 있고(데이터 디렉터리 0700) 응답·watch·감사·로그에 없다(`has_password`만). 빠진 비밀번호는 같은 곳(프로토콜·주소·판·
  인증·지문·사용자)일 때만 저장된 것을 쓴다 — 주소를 바꾸면 다시 줘야 한다(**400** `password_required`, 저장된 비밀을 다른 곳으로 보내지 못하게). 주소는 호스트[:포트]만
  받는다(URL·경로·사용자 정보 없음). PDU는 읽기도 `cluster.admin`이다. 시험·지문 재기는 PDU·주소마다 5초에 한 번(**429** `rate_limited`). SNMP 비밀번호는 명령 인자로
  넘기지 않는다(외부 `snmpget`을 쓰지 않는 내장 클라이언트).
- **콘센트로 깨우기(선택, 기본 꺼짐).** PDU에 따로 쓰기 계정(`--control-user`, 비밀번호는 `control_password`·`control_priv_password`)을 두고 노드 전원 관리의 깨우기
  방법에 `{"kind": "pdu"}`를 넣는다(관리자만, PDU 모두에 쓰기 계정이 있어야 — 아니면 **400**). 노드가 대기에 들어가면 리더가 매핑한 콘센트를 끄고, 깨울 때 끄고 5초
  뒤 켠다. **BIOS의 AC 전원 복구(AC Power Recovery)를 "켜짐(Power On)"으로 둬야** 전원이 들어올 때 서버가 켜진다. 끄기 전에 늘 잠금 확인을 한다 — 노드가 온라인이거나 콘센트 W 합이
  `max(2 × 대기 W, 40 W)`(100 W까지)를 넘으면(서버가 아직 켜져 있거나 매핑이 틀림) 켜고 끄지 않는다. 켜고 끈 시도마다(실패도) 감사 시스템 줄
  `pdu.outlet`(`dpm: rack1-a/1 off (node svc04)`). PDU 값은 리더가 보낸 것만 노드가 받는다.
  콘센트 제어는 API·CLI에 따로 없다(깨우기·대기와 [강제 차단 방법 `pdu`](ha.md)만 쓴다). APC는 `rPDU2OutletSwitchedControlCommand`, Raritan `switchingOperation`, Eaton `outletControlOffCmd`·`OnCmd`,
  Vertiv `pduOutletSwitchControl`, Redfish `#Outlet.PowerControl`(`PowerControlLocked`면 거절).
- **버전이 섞인 클러스터.** 기능 `pdu-power` — 모든 노드가 알아야 PDU를 등록하고(**409** `cluster_upgrading`) 콘센트를 매핑하고 깨우기 `pdu`를 둔다.

## 기록과 kWh

- **따로 둔 기록 파일.** 전력은 `{data_dir}/metrics/power/node.rrd`(칸 `power_w` W·`co2_rate` g/h)에 쌓인다 — 기존 `metrics/node.rrd`의 칸 목록은 그대로다
  (앞 판이 모르는 칸이 든 파일을 깨진 것으로 보지 않게 — 계획 81 `alloc/`과 같은 규칙). 전력이 있는 표본만 쓰므로 원천이 없는 노드에는 파일이 없다.
  층은 다른 기록과 같다(5초 1시간·1분 1일·30분 1주·6시간 1년 — [기록 파일](cluster.md#기록-파일)). VM 전력은 RRD에 두지 않는다(기간 합은 계량 장부).
- **kWh 셈.** 기간을 덮는 가장 촘촘한 층의 칸마다 AVG × 칸 길이를 더한다. 노드는 전 해상도 칸을 돌려주고 API가 적분한다(줄인 그래프 점으로 셈하지 않음).
  답의 칸:

| 칸 | 뜻 |
|---|---|
| `kwh` · `co2_g` | 기간 전력량·탄소(PUE 곱함). 탄소 설정이 없던 칸은 탄소가 없다 |
| `coverage` | 값이 있는 칸 시간 ÷ (기간 − 대기 시간). 빈 칸(꺼짐·읽기 실패)은 지어내지 않고 이 값으로 드러낸다 |
| `standby_s` · `standby_kwh` | 노드가 대기였던 시간(전원 관리 단계 기록의 대기 구간)과 그 동안의 `standby_w` × 시간 — **`kwh`에 더하지 않는다** |
| `estimated` | 추정 원천(RAPL·모델)이 섞임 — 칸마다 원천은 기록하지 않아 지금 원천으로 근사 |
| `approx` | 6시간 층을 씀(오래된 기간) |

- **API.** `GET /api/v1/energy` — 지금 클러스터 W(`power_w`, **PUE 곱하지 않은 IT 전력**), 지금 강도·PUE·시간대, 오늘(지역 자정부터)·이번 달 합(PUE 곱함), 노드 줄
  (W·원천·추정·전원 관리 단계·오늘·이번 달), `standby_nodes`, 답하지 않은 노드(`unreachable`), 옛 노드(`unsupported`). `GET /api/v1/energy/history?range=hour|day|week|month|year`
  (또는 `from`·`until`)`&points&node&recompute=current` — 노드 하나나 클러스터 합의 전력 열과 위 합. 클러스터 합에서 시계가 크게 어긋난 노드는 `skewed`. 노드를 주면
  위트니스는 409 `node_unavailable`, 옛 노드는 409 `cluster_upgrading`, 닿지 않으면 503 `node_unreachable`.
- **CLI.** `orbivisorctl energy [--json]`, `orbivisorctl energy history [--node N] [--range hour|day|week|month|year] [--recompute]`(기본 지난 하루, 노드를 주지 않으면
  클러스터 합과 노드마다) — 한 줄 꼴 `12.345 kWh · 5.200 kg CO2e · coverage 98% · standby 1 h (0.010 kWh) · approx · estimated`.

## VM 전력 몫

노드 측정기가 5초마다 노드 전력을 VM에 나눈다(추정 — 화면 꼬리표 "추정"):

```
P      = 노드 전력                P_idle = 유휴 전력(P보다 크면 P, 모르면 0)
P_dyn  = max(0, P − P_idle)
cpu_v  = VM v의 CPU 시간(직전 표본과의 차)      cpu_all = 노드 전체 바쁜 CPU 시간(같은 간격, /proc/stat)
mem_v  = VM v의 할당 메모리(MiB, 핫플러그 포함)  M = 노드 메모리
P_v    = P_dyn × cpu_v / cpu_all  +  P_idle × mem_v / M
P_host = P − Σ P_v                // "호스트·빈 자리" 몫, 0 이상
```

- 동적 몫은 **CPU 시간 비**(Kepler·Scaphandre와 같음 — 디스크·망 I/O의 전력은 CPU 시간에 묻어 간다), 유휴 몫은 **할당 메모리 비**(노드를 켜 두는 까닭은
  대개 메모리 자리 — 놀고 있는 큰 VM도 몫을 진다). 할당되지 않은 자리의 유휴는 `P_host`로 남아 합이 맞는다(Σ P_v + P_host = P).
- `cpu_all`이 0이면 동적 몫 0, 이 간격에 막 켜진 VM(기준 없음)은 몫이 없다. `/proc/stat`의 USER_HZ는 100으로 가정한다.
- 보는 곳: `VmSample.power_w`(5초, 실시간만), Prometheus `orbivisor_vm_power_watts`, VM 개요의 사용량 칸 아래 "추정 W".

## 탄소와 PUE

```bash
# 기본 강도 424 g/kWh, 평일 낮 480, 주말 390 (시간대 Asia/Seoul), 시설 몫 PUE 1.4
cat > schedule.json <<'EOF'
[{"days": ["mon","tue","wed","thu","fri"], "from": "09:00", "until": "18:00", "intensity_g_per_kwh": 480},
 {"days": ["sat","sun"], "from": "00:00", "until": "24:00", "intensity_g_per_kwh": 390}]
EOF
orbivisorctl energy carbon set --intensity 424 --timezone Asia/Seoul --schedule-file schedule.json --pue 1.4
# carbon: 424 g/kWh (Asia/Seoul, 2 schedule rows, PUE 1.4) — applies to new samples
```

- **설정** `energy.carbon{intensity_g_per_kwh 0~2000, timezone?, schedule[≤ 64]{days, from, until, intensity_g_per_kwh}, pue? 1.0~3.0}`(`PATCH /settings` — 통째로
  바꾸고 `null`이면 지움, 기능 `power-metrics`). 시간대는 IANA 이름(없으면 UTC, 일광 절약 포함). 일정 줄은 자정을 넘을 수 있고(`22:00`~`06:00`) `from == until`은
  거절, 겹치면 **뒤 줄이 이긴다**. 기본값이 없다 — 설정이 없으면 탄소는 "알 수 없음"이고 화면은 "탄소 강도 설정"으로 안내한다. 나라별 기본 강도 표는 두지 않는다
  (해마다 바뀜) — 나라·전력 회사가 낸 값을 넣는다.
- **잰 때의 강도로 기록한다.** 측정기가 표본마다 `co2_rate = W × 그 시각의 강도 ÷ 1000`(g/h)을 기록에 넣는다 — 강도를 바꿔도 **지난 기록은 바뀌지 않는다**(앞으로의
  표본부터). 지난 기간을 지금 강도로 다시 보려면 `recompute=current`(CLI `--recompute`, 탄소 설정이 없으면 400).
- **PUE**는 기록에 곱하지 않고 답할 때 곱한다(kWh·탄소 합, 대시보드). `GET /energy`의 지금 W는 곱하지 않은 IT 전력이다. 사용량(VM) kWh·탄소에도 곱하지 않는다.
- DPM 끄기 허용 시간대도 이 `timezone`이다(없으면 UTC).

## 계량에 걸기

모든 노드가 `usage-energy`이면 계량 수집기가 VM 몫(위)을 시간 칸 안에서 적분해 장부에 `energy_mwh`·`co2_mg`(그 표본 시각의 강도)를 쌓는다. 1 mWh·1 mg 아래
나머지는 VM마다 넘겨 다음 표본에 더한다(작은 VM도 덜 세지 않게). 자세한 것은 [사용량 › 전력량과 탄소](usage.md#전력량과-탄소).

- 사용량 답(`/usage/vms`·`/usage/vms/{key}`·`/usage/folders`)의 합에 `energy_kwh`·`co2_kg`(셋째 자리, 0이면 빠짐), 품질 표시 `power_estimated`(그 시간 원천이 추정).
- 내보내기 CSV·JSON은 `include=energy`일 때만 끝에 `energy_kwh,co2_kg` 두 열 — 없으면 바이트까지 계획 87 그대로다.

## DPM: 모드와 설정

| 모드 | 하는 일 |
|---|---|
| `off`(기본) | 아무것도 끄지 않는다. DPM이 대기에 넣은 노드는 깨운다(손으로 넣은 대기는 그대로) |
| `recommend` | 끄기·깨우기를 **추천**으로만 게시한다(`GET /dpm`, 용량 계획 › 전원 탭의 "적용"). 다만 HA 대비·노드 장애 깨우기는 스스로 한다(`auto_wake_for_ha`) |
| `auto` | 판단대로 노드 하나를 끄고 필요하면 깨운다. **깨우기 시험을 지난 노드만** 끈다 |

권하는 순서: 노드마다 깨우기 방법을 두고 [깨우기 시험](#깨우기-시험) → `recommend`로 며칠 추천을 본다 → `auto`.

```bash
orbivisorctl dpm set mode=recommend                         # 준 칸만 바꾼다(값은 JSON, 아니면 글)
orbivisorctl dpm set target_low_pct=40 min_on_hosts=4 require_history=false
orbivisorctl dpm preview mode=auto off_window_mins=20       # 바꿀 설정을 미리 넣어 같은 판단을 돌려 봄
orbivisorctl dpm apply r1                                   # 추천 적용(리더가 다시 확인한 뒤)
```

설정 `energy.dpm`(`PATCH /settings` — 준 칸만 지금 설정에 합쳐 검사, 기본값과 같은 칸은 쓰지 않음, 기능 `dpm`):

| 칸 | 기본 | 범위 | 뜻 |
|---|---|---|---|
| `mode` | `off` | `off`·`recommend`·`auto` | |
| `target_low_pct` · `target_high_pct` | 45 · 81 | 20~95, 하한 + 10 ≤ 상한 | 사용률 임계값(하한·상한)(vSphere DPM 63 ± 18과 같음) |
| `off_window_mins` | 40 | 20~240 | 이만큼 모든 켜진 노드가 낮음 아래여야 끔 |
| `on_window_mins` | 5 | 2~30 | 이만큼 높음 위면 깨움 |
| `lookahead_hours` | 2 | 1~12 | 어제·지난주 같은 시각부터 내다볼 시간 |
| `require_history` | `true` | | 내다볼 기록이 없으면(새 클러스터 첫 1주) 끄지 않음 |
| `min_on_hosts` | 3 | 2~64 | 늘 켜 둘 노드 수(위트니스 빼고) |
| `off_cooldown_mins` | 30 | 5~1440 | 끄기와 끄기 사이 |
| `min_on_mins` | 60 | 10~1440 | 깨어난 노드를 다시 끄기까지 |
| `max_cycles_per_day` | 2 | 1~10 | 노드마다 24시간 안 끄기 수 |
| `auto_wake_for_ha` | `true` | | `recommend`에서도 HA 대비·노드 장애 깨우기는 스스로 |
| `windows` | 없음(아무 때나) | 16줄까지 `{days, from, until}` | 끄기 허용 시간대(탄소 설정의 시간대, 자정 넘김 됨) |

노드마다 전원 관리 설정(`NodePower` — 선언형 종류 `NodePower`, 파일 `270-node-power.yaml`):

```bash
cat > svc04-power.json <<'EOF'
{"wake": [{"kind": "wol", "mac": "3c:ec:ef:12:34:56", "iface": "eno1"},
          {"kind": "bmc"}],
 "dpm": "auto", "standby_w": 6}
EOF
orbivisorctl node power-settings set svc04 -f svc04-power.json   # 통째로 둠(admin), `-`면 표준 입력
orbivisorctl node power-settings get svc04                       # 설정과 단계·깨우기 시험·기록
orbivisorctl node power-settings delete svc04                    # 끄는·대기·깨우는 중이면 409 node_power_busy
```

- `wake`(1~3개, 앞에서부터): `wol{mac, iface?}`(`iface`는 대기에 들어갈 때 WoL을 켤 이 노드의 포트 — 없으면 MAC으로 찾음), `bmc`(하드웨어 감시의 BMC, 없으면
  강제 차단의 첫 Redfish·IPMI 방법 — 둘 다 없으면 400), `command{on, status}`(리더 노드에서 `/bin/sh -c`, 강제 차단 명령 방법과 같은 환경 변수, `status`는 첫 줄에
  `on`·`off`). 같은 방법 둘·잘못된 MAC(0·FF·멀티캐스트)·제어 문자·1024바이트 넘는 명령은 400.
- `dpm`: `auto`(조건이 맞으면 후보, 기본) | `exclude`(DPM이 끄지 않음 — 손 대기는 됨). `standby_w`: 대기 중 전력 0~200 W(기본 0 — 재지 못하므로 모름은 0).
- **깨우기 방법을 바꾸면 깨우기 시험 기록(`wake_verified`)이 지워진다** — 다시 시험해야 auto가 끈다.

## 언제 끄고 언제 깨우나

리더의 **전원 관리자**(`PowerManager`)가 바뀌면 2초 안에, 아니어도 30초마다 판단한다. 판단은 순수 함수 하나(`dpm::plan`)라 같은 입력이면 같은 답이다.

- **사용률** `U(노드) = max(CPU %, 메모리 할당 ÷ 할당 가능 %)`. CPU는 1분 칸 평균의 창 안 최댓값(물리 스레드 기준), 메모리는 할당(사용량이 아님 —
  [오버커밋](capacity.md#오버커밋할당-배율)의 할당 가능). 클러스터 U는 켜진 노드의 용량 가중 평균. 부하 기록은 5분마다 노드에서 모은다.
- **끄기 — 모두 참일 때만, 한 번에 노드 하나.** ① 모드가 `recommend`·`auto`이고 모든 노드가 `dpm`, 다른 노드가 끄는·깨우는 중이 아님, 업그레이드 Task 없음
  ② 지난 `off_window_mins` 동안 모든 켜진 노드가 낮음 아래 ③ 어제·지난주 같은 시각부터 `lookahead_hours`의 클러스터 U도 낮음 아래(기록이 없으면 `require_history`가
  막음) ④ 후보 = [안전 규칙](#안전-규칙)을 모두 지난 노드 가운데 옮길 할당 메모리가 적은 순 → 유휴 W가 큰 순 → 이름 순 ⑤ 그 노드를 시뮬레이션으로 비운 뒤
  남은 노드가 모두 `높음 − 10` 아래, 클러스터가 `(낮음+높음)/2` 아래, N+1 `ok`·HA 예약·오버커밋 보통 입장.
- **클러스터 전체가 끄기를 멈춘 까닭**(`hold`): `mode_off`·`mixed_versions`·`upgrading`·`in_transition`·`waking`·`not_idle`·`lookahead`·`no_history`. 노드마다 후보가
  아닌 까닭은 `skipped[{node, code, detail}]`(아래 표의 코드).
- **깨우기 — 하나라도 참이면.**

| 까닭(`reason`) | 조건 | 몇 대 |
|---|---|---|
| `load` | 켜진 노드 하나라도 `on_window_mins` 동안 높음 위, 또는 클러스터가 그동안 `(낮음+높음)/2` 위 | 하나 |
| `lookahead` | 앞으로 `lookahead_hours` 안 어제·지난주 같은 시각 클러스터 U가 높음 위 | 하나 |
| `ha_readiness` | N+1이 `ok`가 아니거나 HA 예약이 지켜지지 않음 | `ok`가 될 때까지 차례로 |
| `node_failure` | 대기가 아닌 노드가 오프라인 | 하나 이상 |
| `shortfall` | 지난 5분에 VM 배치가 자리 없음(`no_node`·HA 용량)으로 거절됨(요청을 받은 노드가 리더에 알림) | 하나 |
| `mode_off` · `excluded` | 모드를 `off`로, 노드를 `dpm: exclude`로 바꿈 | DPM이 넣은 대기 노드 모두 / 그 노드 |

- 깨울 노드 고르기: 깨우기 시험을 지난 노드 먼저 → 용량 큰 순 → 유휴 W 작은 순 → 이름 순. `wake_failed` 노드는 손으로 깨울 때까지 고르지 않는다.
- **비우는 동안에도 다시 본다.** `evacuating` 동안 틱마다 시뮬레이션·클러스터 상태를 다시 보고 깨지면 비우기를 취소하고 `active`로 되돌린다(감사 `power.standby`
  "standby cancelled"). `powering_off`부터는 되돌리지 않는다.
- **수동 대기는 건드리지 않는다.** 모드 `off`·`dpm: exclude`의 깨우기는 DPM이 넣은 대기(`by: dpm`)만 깨운다 — `node standby`·깨우기 시험으로 넣은 노드는 그대로
  (깨우기 시험은 정해진 시간 뒤 스스로 깨어난다).

## 안전 규칙

끄기 후보마다, 끄기 시작 전과 `evacuating` 동안 틱마다 같은 규칙을 본다. **모드와 상관없이 같고 손 대기도 같다**(손 대기에는 `force`가 없다). 값싼 규칙을
먼저 보고 지난 후보만 시뮬레이션한다(8·11). 첫 거절 코드와 사람 글이 미리 보기·화면·409 `dpm_refused{code, detail}`에 나온다.

| # | 규칙 | 거절 코드 |
|---|---|---|
| 1 | 투표 멤버·Raft 리더·위트니스가 아님(투표 멤버를 끄면 `VoterKeeper`가 그것을 죽은 멤버로 보고 바꾼다, 리더를 끄면 전원 관리자가 사라진다) | `voter`·`leader`·`witness` |
| 2 | 모든 투표 멤버가 살아 있고, 대기가 아닌 노드 가운데 오프라인이 없고, 멤버 바꾸는 중(joint)이 아님 | `cluster_degraded` |
| 3 | 끈 뒤에도 살아 있는 다른 비투표 구성원(learner·관찰 노드)이 **하나 이상** 남음 — 죽은 투표 멤버를 바꿀 후보 | `standby_learner` |
| 4 | SDN 중앙(OVN NB/SB)이 아님, SDN 게이트웨이면 그 라우터의 남는 게이트웨이 ≥ 2, Ceph mon·mgr·OSD가 없음 | `sdn_central`·`sdn_gateway`·`ceph` |
| 5 | `dpm: exclude`가 아님, 관리자가 켠 유지보수가 아님, 그 노드의 끝나지 않은 Task 없음(그리고 다른 노드가 전원을 바꾸는 중이 아님) | `excluded`·`maintenance`·`busy` |
| 6 | 깨우기 방법이 있음, 첫 방법이 BMC면 BMC가 닿음, **auto는 깨우기 시험을 지남**(recommend 미리 보기는 "시험 필요"를 덧붙임) | `no_wake`·`bmc_unreachable`·`wake_unverified` |
| 7 | 하드웨어 전체 단계가 `critical`이 아님, 지난 24시간 깨우기 실패 없음 | `hardware`·`wake_failed` |
| 8 | 시뮬레이션 비우기에서 옮기지 못하는 VM이 0(hard affinity·로컬 CD·TPM·CPU 모델·브리지·SG — 지금 비우기와 같은 판정) | `unmovable_vm` |
| 9 | 이 노드의 **노드 로컬 풀 볼륨을 쓰는 VM이 없음**(켜진 것도 꺼진 것도 — DPM은 디스크를 복사하지 않고, 꺼진 VM은 노드가 자면 켤 수 없음) | `local_disks` |
| 10 | 로컬 디스크 복제의 복제 대상이 아님, 노드 로컬 백업 저장소·파일 복원 세션·도는 백업·복제 없음 | `replica_target`·`backup` |
| 11 | 끈 뒤 N+1 `ok`·HA 예약·오버커밋 보통 입장·사용률(`높음 − 10`) | `ha_readiness`·`ha_reserve`·`overcommit`·`load` |
| 12 | 켜진 노드 − 1 ≥ `min_on_hosts`이고 ≥ 투표 멤버 수 + 1, 조절(끄기 사이·깨운 뒤·하루 수), 허용 시간대 | `min_hosts`·`cooldown`·`window` |

- **손 대기가 넘을 수 있는 것**은 규칙 6의 "시험 안 됨"(손 대기가 곧 시험)과, `--ignore-limits`를 주면 규칙 12뿐이다. 다른 규칙을 넘어 끄고 싶으면 지금처럼
  `node drain` 뒤 손으로 끈다.
- **작은 클러스터에서는 대개 끌 노드가 없다.** 노드 셋이 모두 투표 멤버면 규칙 1로 늘 거절이다 — learner(넷째 노드부터)가 있어야 하고, 규칙 3 때문에 끈 뒤에도
  다른 비투표 노드가 하나 남아야 한다. 투표 셋인 다섯 노드 클러스터에서 learner 하나를 끌 수 있다.

## 깨우기 준비

끄고 못 깨우는 것이 가장 나쁜 실패다. 노드마다 한 번 확인하고 [깨우기 시험](#깨우기-시험)으로 증명한다.

- **BIOS·펌웨어 WoL.** 서버 설정에서 Wake-on-LAN(이름은 "Wake on LAN"·"Power On By PCI-E"·"Remote Wake Up" 등)을 켜고, ErP·Deep Sleep(대기 중 NIC 전원을 끄는
  절전)을 끈다. 쓸 포트가 온보드 NIC인지(애드온 NIC는 대개 대기 전원을 받지 않음) 확인한다. OS 쪽 `ethtool -s IF wol g`는 `node-standby` Task가 끄기 직전에 켠다
  (실패하면 끄지 않는다). `orbivisorctl node power NODE`의 `wake-on-lan` 줄이 지원 여부를 보인다.
- **스위치 포트.** 대기 중 링크가 10/100으로 내려가도 포트가 살아 있어야 한다(포트 절전·EEE 정책이 링크를 끊지 않게, 속도 고정 포트면 자동 협상). 매직 패킷은
  **같은 브로드캐스트 영역**에서 보낸다 — 대상 포트와 같은 서브넷에 주소가 있는 켜진 노드(기능 `dpm`, 리더 먼저 → 이름 순)가 UDP 9번으로 3번(1초 간격) 보낸다
  (IPv4 먼저, IPv6는 `ff02::1`, 링크 로컬은 쓰지 않음). 같은 서브넷 노드가 없으면 이 방법은 실패한다("no awake node shares a subnet …"). 태그 VLAN이면
  보내는 노드도 그 VLAN에 주소가 있어야 한다. WoL은 닿았는지 알 수 없어 방법마다 5분 기다린다.
- **BMC 계정.** `bmc` 방법은 리더가 BMC에 켜기를 보낸다(Redfish `ComputerSystem.Reset` `On`, BMC가 `On`을 모르면 `PushPowerButton`, IPMI `chassis power on`).
  **강제 차단의 첫 Redfish·IPMI 방법(전원 권한이 있는 계정)을 먼저 쓰고**, 강제 차단이 없을 때만 하드웨어 감시의 BMC 설정을 쓴다 — [하드웨어 감시](hardware.md#bmc-연결)가
  권하는 읽기 전용 계정(Redfish `ReadOnly`, IPMI `USER`)은 전원을 켤 수 없으니, 강제 차단이 없으면 전원 권한이 있는 계정으로 두고 깨우기 시험으로 확인한다.
  리더가 BMC 관리망에 닿아야 한다.
- **명령.** `command{on, status}`는 리더 노드에서 돈다(PDU·스마트 콘센트 스크립트 등). 0이 아닌 종료는 실패다.
- **PDU 콘센트.** `pdu`는 [스마트 PDU](#스마트-pdu)의 콘센트를 대기에 들어갈 때 끄고 깨울 때 끄고 켠다(쓰기 계정·BIOS AC 복구 켜짐이 있어야).
- WoL 매직 패킷에는 인증이 없다 — 같은 L2의 누구나 대기 노드를 켤 수 있다. 켜진 노드는 유지보수 그대로 들어오고 리더가 받아 `active`로 돌린다(해는 전력뿐).

## 깨우기 시험

```bash
orbivisorctl node power-test svc04                    # 지금 대기에 넣고 대기에 들어간 뒤 60초에 깨움
orbivisorctl node power-test svc04 --wake-after 300 --ignore-limits
orbivisorctl node power-settings get svc04            # wake_verified: wol, 142 s
```

- 손 대기와 같은 판정(규칙 6의 "시험 안 됨"만 넘음) → 비우기 → OS 종료 → `wake_after_secs`(1~3600, 기본 60) 뒤 첫 방법부터 깨움. 깨어나면
  `wake_verified{method, at, secs}`(깨어나기까지 걸린 초)를 쓰고, 실패하면 `wake_failed`와 경보. 시험이 아닌 깨우기도 성공하면 그 방법으로 `wake_verified`를 새로 쓴다.
- **auto는 이 기록이 있는 노드만 끈다.** 깨우기 방법을 바꾸면 기록이 지워진다.
- 비우는 동안 VM이 다른 노드로 옮겨진다(돌아오지 않는다). 한가한 때 한다.

## 손으로 대기·깨우기

```bash
orbivisorctl node standby svc04 --dry-run     # 판정과 미리 보기(옮길 VM·끈 뒤 N+1)만
orbivisorctl node standby svc04               # 유지보수 → 비우기 → node-standby(OS 종료)
orbivisorctl node standby svc04 --ignore-limits   # 규칙 12(최소 노드·조절·허용 시간대)를 넘음
orbivisorctl node wake svc04                  # 대기·깨우기 실패 노드를 첫 방법부터
orbivisorctl node wake --all                  # 그런 노드 모두(업그레이드 전)
```

- `POST /api/v1/nodes/{key}/standby?dry_run&ignore_limits` — 거절은 **409** `dpm_refused`(`details`에 `code`·`detail`), 미리 보기 200 `{node, plan}`, 아니면 202와 비우기 Task.
  `POST /nodes/{key}/wake` — 대기·`wake_failed`가 아니면 **409** `node_not_standby`, 202와 첫 깨우기 시도의 Task(WoL은 보내는 노드의 Task, BMC·명령은 끝난 기록 Task).
  `POST /nodes/{key}/power-test?wake_after_secs&ignore_limits`.
- 손 대기는 DPM 모드와 상관없이 된다(DPM `off`인 클러스터도) — 그리고 모드 `off`는 그 노드를 깨우지 않는다(위). 손으로 넣은 대기는 손으로 깨운다.
- 대기에 들어가도 Raft 멤버십에서 빼지 않는다 — 깨어나면 따라잡는다. 대기 노드는 **유지보수** 그대로라 `node_offline`·노드 경보·오프라인 전원 읽기가 조용하다.
- 끄기는 늘 **OS 정상 종료**(`systemctl poweroff`)다. BMC 강제 끄기(`ForceOff`)·정상 끄기 단추는 쓰지 않는다. `node-standby` Task는 그 노드에서 "VM 없음·들어오는
  마이그레이션 없음·다른 Task 없음·유지보수·단계 `powering_off`"를 스스로 확인하고, 성공 기록이 Raft에 닿은 뒤 끈다.

## 단계와 리더 바뀜

```
active ─▶ evacuating ─(비우기 끝, VM 0)─▶ powering_off ─(리스 끊김·BMC 꺼짐 확인)─▶ standby ─(깨우기)─▶ waking ─(등록·리스)─▶ active
   ▲          │ 안전 규칙 깨짐·깨울 일·모드 off           │ 10분 넘게 온라인 그대로                         │ 15분 넘음
   └──────────┴──────── active로 되돌림(전원 관리가 켠 유지보수 풀기) ◀┘                                    ▼
                                                                                                    wake_failed(경보)
```

| 단계(`phase`) | 화면 | 뜻 |
|---|---|---|
| `active` | 켜짐 | |
| `evacuating` | 비우는 중 | 유지보수 + `node-drain`. 이미 관리자가 유지보수로 둔 노드는 후보가 아니다 |
| `powering_off` | 끄는 중 | `node-standby` Task. 10분 안에 리스가 끊기지 않으면 실패 → `active` |
| `standby` | 대기 | 유지보수 그대로. BMC가 있으면 리더가 5분마다 전원만 읽는다 |
| `waking` | 깨우는 중 | 방법마다 5분, 모두 15분. 등록·리스가 돌아오면 전원 관리가 켠 유지보수를 풀고 `active` |
| `wake_failed` | 깨우기 실패 | 15분 넘음 — 경보, 필요가 남았으면 다른 대기 노드를 깨움. `node wake`로 다시 |

- 진행(단계·`since`·Task)은 Raft(`NodePower.status`)에 있어 **리더가 바뀌면 새 리더가 다음 틱에 잇거나 안전하게 되돌린다.** 여러 데몬 시험(`dpm-it`)에서
  비우는 중에 리더(투표 멤버)를 죽이면 새 리더가 규칙 2(`cluster_degraded: voter … is offline`)로 비우기를 되돌렸다 — 노드는 `evacuating`·`powering_off`에 남지 않는다.
- 단계 기록 `cycles`(최근 50개 — 끈 때·깬 때·방법·아낀 Wh)가 `/energy`의 대기 시간과 `GET /dpm`의 아낀 Wh가 된다. **아낀 Wh** = 대기 시간 × (유휴 W − `standby_w`)
  (근사 — 유휴 W를 모르면 0).
- 손으로 `evacuating` 노드의 유지보수를 끄면 비우기가 멈추고 되돌아간다. 관리자가 `node drain`한 노드는 DPM이 건드리지 않는다(규칙 5).

## 대기 노드와 업그레이드

- 끝나지 않은 `node-upgrade` Task가 있으면 **끄기만 멈춘다**(`hold: upgrading`) — 깨우지는 않는다.
- 대기 노드는 꺼져 있어 업그레이드되지 않는다. 깨어나면 업데이트 확인이 뒤처진 판으로 보이고 관리자가 올린다. 롤링 업그레이드 **전에** 대기 노드를 깨운다 —
  `orbivisorctl node wake --all`(대기·깨우기 실패 노드 모두), 또는 `dpm set mode=off`(DPM이 넣은 대기는 모두 깨움).
- 기능 판정(`require_feature`)은 대기 노드도 센다(마지막으로 알린 기능) — 옛 판 대기 노드가 남으면 새 기능이 켜지지 않는다. 섞인 판에서 관리자는 쉬고
  (`hold: mixed_versions`) 깨우기만 한다.

## 경보·감사·Prometheus

- **경보 `node_wake_failed`**(리더 평가): 단계 `wake_failed`, 또는 대기 노드가 BMC로 켜졌는데 15분 넘게 들어오지 않음("powered on but did not join"). 기본 안전 규칙
  `default-node-wake-failed`(critical, 지속 0)는 모든 노드가 `dpm`을 알 때 한 번 깔린다([기본 안전 규칙](cluster.md#기본-안전-규칙)). 만들기:
  `orbivisorctl alert rule create wake --when 'node_wake_failed' --severity critical --target phone`.
- **노드 지표 `power_w`**(노드가 5초 표본으로 평가): `orbivisorctl alert rule create watts --when 'node.power_w > 600 for 5m' --target ops-mail`.
- **감사**: 사람의 요청은 보통 줄(`PUT /nodes/{key}/power-settings`·`POST /nodes/{key}/standby` …), 전원 관리자의 일은 시스템 줄(`user` 없음) `power.standby`·`power.wake` —
  `detail`이 `dpm: standby started (evacuating)`·`dpm: in standby`·`manual: active (back)`·`dpm: wake failed (…)`·`dpm: standby cancelled (…)`처럼 누가(`dpm`·`manual`)와 무엇을 적는다.
- **Prometheus**(`GET /api/v1/metrics`, 노드마다): `orbivisor_node_power_watts{node, source}`, `orbivisor_node_power_estimated{node}`(1 = 추정), `orbivisor_vm_power_watts{vm_id}`,
  `orbivisor_cluster_power_watts`(리더 노드만 — 겹쳐 더하지 않게), `orbivisor_node_standby{node}`(리더 노드만 — 전원 관리 설정이 있는 노드마다 대기·깨우기 실패면 1,
  아니면 0; 대기 노드 수는 `sum(orbivisor_node_standby)`). 스마트 PDU(리더 노드만): `orbivisor_pdu_up{pdu}`(마지막 회차를 읽었으면 1), `orbivisor_pdu_outlets{pdu}`,
  `orbivisor_pdu_node_energy_kwh_total{node}`(PDU 카운터로 센 kWh — 이 리더가 센 것부터, counter). PDU 원천의 노드 W는 `orbivisor_node_power_watts{source="pdu"}`.

## CLI·API 요약

| 할 일 | CLI | API |
|---|---|---|
| 노드 전력 보기 | `node power NODE` | `GET /nodes/{key}/power` |
| 전력 원천 두기 | `node hardware set NODE --power-source … --idle-w --max-w --rapl-overhead-w --pdu-outlet PDU/콘센트` | `PUT /nodes/{key}/hardware-settings`의 `power` |
| 스마트 PDU | `pdu list\|show\|add\|set\|test\|probe\|remove` | `GET`·`POST /pdus`, `GET`·`PUT`·`DELETE /pdus/{key}`, `POST /pdus/{key}/test`, `POST /pdus/probe` |
| 클러스터 요약 | `energy [--json]` | `GET /energy` |
| 기간 kWh·탄소 | `energy history [--node N] [--range …] [--recompute]` | `GET /energy/history` |
| 탄소 설정 | `energy carbon set --intensity G [--timezone TZ] [--schedule-file F\|-] [--pue X]` | `PATCH /settings` `energy.carbon` |
| 전원 관리 설정 | `node power-settings get\|set -f FILE\|delete NODE` | `GET`·`PUT`·`DELETE /nodes/{key}/power-settings` |
| 대기·깨우기·시험 | `node standby NODE [--dry-run] [--ignore-limits]`, `node wake NODE`, `node power-test NODE [--wake-after S]` | `POST /nodes/{key}/standby`·`wake`·`power-test` |
| DPM 상태·설정 | `dpm status`, `dpm set KEY=VALUE…` | `GET /dpm`, `PATCH /settings` `energy.dpm` |
| 미리 보기·추천 적용 | `dpm preview [KEY=VALUE…]`, `dpm apply ID` | `POST /dpm/preview` `{settings?}`, `POST /dpm/recommendations/{id}/apply` |
| VM kWh·탄소 | `usage … --include energy` | `/usage/*` 합의 `energy_kwh`·`co2_kg`, 내보내기 `include=energy` |

- `GET /dpm`: 설정, 리더 게시판(마지막 판단 시각·클러스터 U·`hold`·`skipped`·추천·최근 행동 20개), 노드마다 단계·`dpm`·깨우기 시험·대기 수·아낀 Wh, 대기 수·아낀 Wh 합.
- 추천 적용은 리더만 하고 한 번에 하나다 — 모드·`hold`·그 노드 판정·단계를 다시 본 뒤 비우기·깨우기 Task 202. 클러스터가 바뀌었으면 **409** `recommendation_stale`,
  사라진 추천은 **404** `recommendation_not_found`. 같은 노드·같은 일의 추천은 id가 그대로다. 리더가 바뀌면 게시판은 비고 다음 틱에 다시 선다.

## 웹

- **홈 에너지 위젯**(전력 원천이 있는 노드가 있으면 용량 위젯 뒤): 지금 클러스터 W(추정 섞이면 "일부 추정", PUE 곱셈 표시), 오늘·이번 달 전력량·탄소(강도가 없으면
  "탄소 강도 설정"), DPM 줄("노드 n대 대기 · 지금까지 아낀 약 n kWh" / "DPM 사용 안 함"), 24시간 작은 선.
- **노드 상세**: 개요의 **전력** 구획(지금 W·원천 꼬리표·유휴 W·24시간/7일 차트·kWh·탄소), 대기·깨우는 중·깨우기 실패 노드의 머리 띠와 **깨우기** 단추, 하드웨어
  탭의 **전력 소스** 대화상자와 **전원 관리** 대화상자(깨우기 방법 — WoL 포트를 고르면 MAC이 채워짐·BMC·명령(루트 `cluster.admin`만), DPM 넣기/빼기, 대기 전력,
  깨우기 시험 단추와 결과).
- **노드 목록·인프라 맵**: 단계 칩(대기·깨우는 중·비우는 중·끄는 중·깨우기 실패), 맵의 대기 노드는 흐리게 + 달(☾) 표시(오프라인 빨강과 다름).
- **설정 › 일반**의 **스마트 PDU** 카드(관리자 — PDU마다 읽힘·콘센트 수·제어·레거시 경고·매핑한 노드, 더하기·고치기(지문 재기 단추)·시험(콘센트 표)·지우기),
  하드웨어 탭 **전력 소스** 대화상자의 **PDU 콘센트** 줄(PDU 고르기·콘센트 id, 어긋남 경고), 전원 관리 대화상자의 깨우기 방법 **PDU 콘센트**(관리자).
- **설정 › 일반**의 **탄소** 카드(강도·시간대·주간 일정 표·PUE)와 **전원 관리(DPM)** 카드(모드·임계값·판단 시간·예측 범위·최소 노드·조절·허용 시간대·HA 자동 깨우기) + **미리 보기**(끌 노드와
  옮길 VM·끈 뒤 N+1·아낄 W, 또는 노드마다 거절 까닭 표). 저장 막대로 저장(탄소는 통째, DPM은 바뀐 칸만).
- **용량 계획 › 전원** 탭(`/capacity-planning?tab=power`): 추천 카드와 **적용**, 마지막 판단(멈춘 까닭·클러스터 사용률), 전원 관리 설정이 있는 노드의 단계·깨우기
  시험·대기 수·아낌, 최근 행동.
- **VM**: 개요의 사용량 칸 아래 추정 W, **가상 머신 › 사용량**의 전력량·CO₂ 열(기능 `usage-energy`일 때).
- 옛 서버(기능 없음)면 모두 숨는다. 자세한 화면 안내는 [웹 화면](web-ui.md#에너지와-전원-관리-화면).

## 시험

- **단위·API**(이 Mac·svc01 일반 시험): 원천 파서(Redfish 새·옛·PSU 합, DCMI, SDR W, hwmon·RAPL 가짜 sysfs), 원천 차례, 모델·VM 몫·유휴 배우기, `intensity_at`·`integrate`,
  `dpm::plan`(§10 코드마다 거절·지나는 경우, 비대칭 판단 시간, 예측 범위, 한 번에 하나, 깨우기 고르기), `advance`, WoL 패킷·서브넷 고르기, API(가짜 BMC·가짜 WoL — 손 대기 끝까지,
  BMC `Reset On`, 깨우기 시험, 15분 실패, 리더 바뀜을 두 Raft 구성원으로).
- **여러 데몬 `dpm-it`**(`cargo test -p orbivisord --features dpm-it --test dpm`, CI `linux-kvm`): 한 호스트 opld 다섯(투표 셋 + learner 둘), QEMU TCG VM 넷, 가짜
  WoL 수신기·가짜 Redfish(켜기 → 그 데몬 다시 띄움), `[test] host_poweroff = "exit"`. 차례: 깨우기 시험(WoL·BMC) → auto → learner 대기 → 자리 모자람 → 깨움 →
  투표 멤버·로컬 디스크 노드는 후보 아님 → 노드 kill -9 → HA 대비 깨우기 → 비우는 중 리더 kill → 새 리더가 되돌림 → 모드 off → 깨움. 이 Mac에서 약 2.5분.
- 시험 빌드 고리(`[test]`, 배포 빌드에 없음): `host_poweroff`, `wol_target`, `power_w`(고정 W — 모델 원천), `dpm_tick_secs`, `dpm_minute_secs`(설정의 "분"을 초로),
  `dpm_load_pct`(부하 기록을 고정 CPU %로).
- **스마트 PDU**(계획 123): SNMP BER·USM 키 지역화(RFC 3414 A.3 시험 벡터)·HMAC·AES-CFB(NIST 벡터), 제조사마다 걷기 해석, Redfish 콘센트 해석, 카운터 감김·초기화,
  kWh 맞춤, 매핑 확인 판정. API 시험(`tests/pdu.rs`)은 프로세스 안 가짜 SNMPv3 에이전트(SHA-256·AES)와 HTTPS 가짜 Redfish PDU로 등록·비밀 가리기·지문 흐름·리더
  회차·노드에 W 보내기·깨우기 잠금 확인과 콘센트 끄고 켜기를 본다. 실험실은 svc02의 net-snmp `snmpd`(SNMPv3 SHA-256·AES)에 APC 콘센트 표를 흉내 내는
  `pass_persist` 스크립트(`scripts/fake-pdu.py`)와 svc01의 가짜 Redfish PDU로 진짜 상호 운용을 본다.
- **실험실**(svc01·svc02, 2026-12-14 뒤): UTM VM이라 BMC·RAPL·WoL이 없고 두 노드 모두 투표 멤버 — 원천 `none` 안내 → 모델 원천 → 기록·kWh·Prometheus → 탄소 →
  위젯 → VM W·계량 → DPM 미리 보기의 `voter`·`min_hosts` 거절 글 → `node standby --dry-run` 거절 → `ethtool` 출력 확인. 진짜 대기·깨우기는 `dpm-it`가 맡는다.

## 한계

- **실제 하드웨어는 확인하지 않았다.** BMC(iDRAC·iLO·XCC)의 전력 경로, `ipmitool dcmi`, `acpi_power_meter`, RAPL, `ethtool` WoL, 실제 매직 패킷으로 깨우기는 가짜와
  문서로만 시험했다. 실험실은 VM이라 진짜 대기·깨우기를 할 수 없다.
- RAPL은 CPU+메모리만이라 벽 전력보다 작고, 모델은 설정한 두 값의 직선 추정이다. 칸마다 원천을 기록하지 않아 `estimated`는 근사다.
- **VM 몫은 추정이다**(동적 = CPU 시간, 유휴 = 할당 메모리) — 청구에 쓰면 품질 표시 `power_estimated`와 함께. 계량의 마지막 읽기(VM이 꺼질 때)에는 전력 몫이 없어
  마지막 몇 초가 빠진다.
- 대기 중 전력은 재지 못한다(`standby_w` 설정값, 기본 0). 아낀 Wh도 유휴 W로 셈한 근사다.
- 탄소는 설정한 고정값·주간 일정뿐이다(ElectricityMaps·WattTime 같은 실시간 강도 없음, 탄소를 보고 끄기 창 정하기 없음).
- DPM은 투표 멤버·리더·위트니스·SDN 중앙·Ceph·로컬 디스크 VM·복제 대상 노드를 끄지 않는다 — 투표를 넘긴 뒤 끄기, 디스크를 옮겨 비우기, S3 suspend(얕은 대기)는
  없다. 메모리 U는 지금 할당을 창 전체에 쓴다(CPU만 기록에서 읽음).
- WoL은 닿았는지 알 수 없다(5분 기다림). 대기 노드는 업그레이드를 놓칠 수 있다. 노드 머리에는 대기 노드에도 "오프라인" 칩이 대기 칩과 함께 보인다(목록은 대기 칩만).
- **스마트 PDU는 가짜와 net-snmp로만 시험했다**(실제 APC·Raritan·Eaton·Vertiv·Redfish PDU 없음). 입력(inlet)만 재는 PDU를 노드에 나누는 일, SNMP 트랩, Redfish CA
  검증(지문 고정만), AES-192/256·DES, 콘센트마다의 기록 파일, 선언형·Terraform PDU는 없다.
- 전력 상한(Redfish `PowerLimit`·RAPL 제한)·CPU 주파수·C-state 정책, Terraform 자원은 없다(후속).
