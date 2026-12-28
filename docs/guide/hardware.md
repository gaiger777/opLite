# 하드웨어 감시

노드의 전원 공급 장치(PSU)·팬·온도·전압·메모리 ECC·디스크 SMART·소프트웨어 RAID·BMC를 읽어 부품마다 건강 단계를 정하고, 나빠지면
경보로 알린다(계획 82). 노드가 **자기 것을** 읽는다 — 호스트 안 원천(hwmon·EDAC·SMART·mdraid·`/dev/ipmi0`)과 그 노드의 BMC(Redfish·IPMI
over LAN)다. 처음 보는 사람은 [README](../../README.md)의 빠른 시작부터. 경보 규칙 일반(알림 대상·상태·보내기)은
[알림](cluster.md#알림), 여러 조건을 묶는 규칙은 [여러 조건 규칙](cluster.md#여러-조건-규칙조건-트리)에 있다. 노드 전력(W)·kWh·DPM은
[에너지와 전원 관리](energy.md)에 있다. 어떤 하드웨어를 시험했고 무엇이 미시험인지는 [하드웨어 호환 목록](../hcl.md)에 있다.

- [무엇을 읽나](#무엇을-읽나)
- [건강 단계](#건강-단계)
- [BMC 연결](#bmc-연결)
- [전력 원천](#전력-원천)
- [보기: CLI·API·웹](#보기-cliapi웹)
- [하드웨어 경보](#하드웨어-경보)
- [노드가 꺼졌을 때 전원](#노드가-꺼졌을-때-전원)
- [실험실에서 시험하기](#실험실에서-시험하기)
- [버전이 섞인 클러스터](#버전이-섞인-클러스터)
- [한계](#한계)

```bash
orbivisorctl node hardware show svc01            # 전체 단계, 원천 줄, 이중화·메모리 오류·BMC·마지막 이벤트, 부품 표
# node svc01: warning
# sources: hwmon ok · edac ok · smart ok · mdraid unavailable · redfish ok
# psu redundancy: lost
# KIND         ID         HEALTH    VALUE     REASON          SOURCE
# psu          PSU2       critical  -         no input power  redfish
# temperature  CPU1 Temp  ok        52 °C     -               redfish
# BMC에 읽기 전용 계정으로(비밀번호는 표준 입력 한 줄)
printf '%s\n' "$BMC_PW" | orbivisorctl node hardware set svc01 --redfish https://10.0.9.11 --user monitor --password-stdin --insecure
orbivisorctl node hardware test svc01            # 저장한 설정으로 한 번 읽기(그 노드가 읽는다)
orbivisorctl node hardware ignore svc01 PSU3     # 빈 슬롯·늘 빨간 센서를 무시(--remove로 뺌)
```

## 무엇을 읽나

| 원천 | 읽는 것 | 어떻게 | 간격 |
|---|---|---|---|
| hwmon | 온도·팬·전압·전력과 칩이 주는 임계값(`_crit`·`_max`·`_min`·`_alarm`) | `/sys/class/hwmon/hwmon*/` 파일 | 10초 |
| mdraid | 소프트웨어 RAID 저하·재구성 | `/proc/mdstat`, `/sys/block/md*/md/` | 30초 |
| EDAC | 메모리 정정(CE)·정정 불가(UE) 오류 수, DIMM 이름 | `/sys/devices/system/edac/mc/` | 60초(정정 오류는 지난 1시간 창으로 셈) |
| 호스트 안 IPMI | PSU·팬·온도·전압·이중화 센서, 이벤트 기록(SEL) | `/dev/ipmi0`가 있으면 `ipmitool sdr elist`·`sel elist`(자격 증명 없음) | 센서 60초, 이벤트 기록 5분 |
| SMART | 전체 판정, ATA 5·197·198(재할당·대기·오프라인 정정 불가 섹터), 온도, NVMe `critical_warning`·마모(`percentage_used`) | `smartctl --scan-open`, 디스크마다 `smartctl --json -a -n standby`(smartmontools 7.0 이상) | 30분 |
| BMC Redfish | 시스템 롤업·전원 상태·메모리 요약, PSU와 이중화·팬·온도(옛 `Power`/`Thermal`과 새 `PowerSubsystem`/`ThermalSubsystem` 모두), 저장 장치 컨트롤러, 이벤트 기록 | HTTPS Basic(강제 차단과 같은 클라이언트) | 롤업 60초, 상세는 10분 또는 롤업이 바뀔 때, 이벤트 기록 5분 |
| BMC IPMI over LAN | 호스트 안 IPMI와 같음 | `ipmitool -I lanplus … sdr elist`(비밀번호는 `IPMI_PASSWORD` 환경 변수) | 센서 60초, 이벤트 기록 5분 |

- **없으면 조용하다.** 장치·커널 모듈·명령(`smartctl`·`ipmitool`)이 없으면 그 원천은 `unavailable`이고 로그를 남기지 않는다(실험실 VM,
  도구를 깔지 않은 호스트). 오류는 같은 이유를 회차마다 적지 않고 바뀔 때만 적는다. `smartctl`·`ipmitool`은 패키지 의존이 아니다 —
  쓰려면 `apt install smartmontools ipmitool`.
- **바깥 명령.** `PATH`가 아니라 찾은 절대 경로(`/usr/sbin` 등)로, 시한(ipmitool 30초, smartctl 디스크마다 30초) 안에, 출력 1 MiB까지만
  받는다. 원천마다 작업 하나가 따로 돌아 느린 디스크가 다른 원천을 막지 않는다. `-n standby`라 잠든 디스크는 깨우지 않고 건너뛴다.
- **BMC가 있으면 호스트 안 IPMI는 건너뛴다**(같은 부품을 두 번 세지 않게).
- **위트니스·macOS 노드는 읽지 않는다.**
- **Raft에는 단계만.** 노드 상태(`status.hardware`)에는 부품별 건강 단계·이유·원천 상태·PSU 이중화·BMC 닿음·메모리 오류 수·마지막 이벤트만
  쓰고, 바뀔 때만 쓴다(메모리 오류 수만 바뀌면 많아야 1분에 한 번 — ECC 폭풍이 Raft 쓰기 폭풍이 되지 않게). 온도·RPM 같은 값은 노드
  메모리에만 있고 API가 노드에 물어 읽는다. 부품은 128개까지(나쁜 것 먼저).

## 건강 단계

부품마다 `ok` < `unknown` < `warning` < `critical`이고 노드 전체 단계(`overall`)는 가장 나쁜 부품의 것이다.

- **BMC·IPMI가 판정을 주면 그대로 따른다**(Redfish `Health: OK|Warning|Critical`, IPMI 상태 `ok`·`nc`·`cr`·`nr`, 이산 센서는 사건 글 —
  `Power Supply AC lost`·`Failure detected`·`Drive Fault` …). `ns`(읽기 없음)는 뺀다.
- **hwmon은 칩이 임계값을 줄 때만** 판정한다: `input ≥ crit` → critical, `≥ max` → warning, 팬 `alarm`이거나 `input < min` → critical.
  `min`이 없는 팬의 0 RPM은 무시한다(꽂히지 않은 팬 헤더가 많다). 임계값이 없는 온도는 값만 보이고 `ok`다.
- **SMART**: 전체 판정 실패 → critical, ATA 5·197·198이 **늘어남**(처음 본 값을 `{data_dir}/hardware/smart.json`에 기억 — 이미 0이 아닌 채
  온 디스크가 늘 울리지 않게) 또는 NVMe `critical_warning ≠ 0` → warning, 마모 100 % 이상 → critical. 장치가 SMART를 지원하지 않으면 그
  디스크는 `unknown`.
- **EDAC**: 정정 불가 오류가 있는 DIMM → critical, 지난 1시간 정정 오류가 있으면 warning(몇 개부터 알릴지는 경보 규칙이 정한다).
- **mdraid**: 저하 → warning, 재구성 중이면 이유에 적는다.
- **무시 목록**(`ignore`, 32개까지)에 든 부품 id는 `ok`·이유 `ignored`로 적는다 — 빈 PSU 슬롯, 센서 오류로 늘 빨간 것.

## BMC 연결

노드가 자기 BMC를 관리망으로 읽는다(리더가 모든 BMC를 돌지 않는다 — 부하가 노드 수로 나뉘고 리더가 바뀌어도 그대로다). 설정은 노드마다
리소스 `NodeHardware` 하나(이름 = 노드 이름)다.

```bash
# Redfish(자체 서명 BMC면 --insecure, 아니면 --ca-file bmc-ca.pem). 여러 시스템을 가진 BMC는 --system-id
printf '%s\n' "$PW" | orbivisorctl node hardware set svc01 --redfish https://10.0.9.11 --user monitor --password-stdin --insecure
# IPMI over LAN(포트 기본 623, --no-lanplus면 IPMI 1.5)
printf '%s\n' "$PW" | orbivisorctl node hardware set svc02 --ipmi 10.0.9.12 --user monitor --password-stdin
# 강제 차단 설정의 첫 Redfish·IPMI 방법을 그대로 씀(따로 계정을 만들기 어려울 때)
orbivisorctl node hardware set svc03 --from-fence
orbivisorctl node hardware set svc03 --no-bmc --smart false   # BMC를 읽지 않고 SMART도 끔(--inband-ipmi false도 있음)
```

- **읽기 전용 계정을 권한다**(Redfish `ReadOnly` 역할, IPMI `USER` 권한). 강제 차단 계정은 전원 권한이 있다. `--from-fence`를 고르면 웹이 노란 글
  "전원 권한이 있는 계정으로 센서를 읽습니다"를 보인다. 강제 차단 설정에 Redfish·IPMI 방법이 없으면 **400**("from_fence needs an IPMI or Redfish
  power fencing method").
- **비밀.** 비밀번호는 Raft에만 있고 응답은 `has_password`뿐이며 watch·설정 기록·로그·오류 문구에 나오지 않는다(강제 차단과 같은 틀). CLI는
  `--password-stdin`으로만 받는다. 비밀번호를 빼고 다시 두면 같은 BMC(종류·주소·포트·사용자, Redfish는 CA·`insecure`까지)의 저장된 것을
  쓰고, 종류(Redfish ↔ IPMI)·주소·사용자를 바꾸면서 빼면 **400**("password must be given again …") — 저장된 비밀번호를 다른 BMC로 보내지 않는다.
  선언 적용(`NodeHardware` 문서)의 `secretRef`도 같다 — 대상이 바뀌면 계획이 `secret_target_changed`로 막는다(영역·원격·알림 대상·ACME DNS도 같다).
- **읽기 규칙(리뷰 1).** 롤업을 읽으면 BMC는 닿는 것이다(상세·기록 실패는 원천 칸에만). 이 노드의 HA 리스가 오래되면 BMC를 읽지
  않는다. `from_fence`면 원천 칸에 강제 차단 계정으로 읽는다고 적는다. 사라진 디스크·팬·PSU는 `warning`·`absent`로 남는다(본 적 없는 빈 PSU 슬롯은 부품이 아니다 — 리뷰 2). 이유 글에는 값이
  없다(값만 바뀌면 Raft에 쓰지 않는다). 시한을 넘긴 명령은 SIGTERM 뒤 2초에 SIGKILL, Redfish 응답은 1 MiB까지(JSON이 아닌 GET 200은 실패).
- **BMC 부하.** 한 BMC에 동시에 요청 하나(연결 시험도 같은 자물쇠), Redfish는 시간당 요청 180개 상한(전력 읽기 60번 포함 — 계획 93, 전력은 회차 끝에 예산 여유가 있을 때만), IPMI LAN은 명령마다 세션을 닫는다
  (세션이 4~8개뿐인 BMC가 많다 — 강제 차단 명령과 겹쳐도 세션을 다 먹지 않게). 실패하면 1분 → 2 → 4 … 10분까지 물러나고, **세 번 이어**
  실패하면 BMC가 닿지 않음(`hw_bmc_unreachable`)이다.
- **연결 테스트**(`node hardware test`, 웹 "연결 테스트")은 저장한 설정으로 **그 노드 자신이** 한 번 읽는다(롤업·전원, IPMI는 센서 목록). BMC
  설정이 없으면 **404**, 노드가 오프라인이면 **409** `node_offline`, 하드웨어를 읽지 않는 노드(macOS·옛 판)는 **409** `hardware_unsupported`,
  읽지 못하면 **502** `bmc_test_failed`(일반 이유만 — 주소·비밀번호 없이).
- API: `GET`·`PUT`(If-Match)·`DELETE /api/v1/nodes/{key}/hardware-settings`, `POST …/hardware-settings/test`(모두 admin). 몸은
  `{"bmc": {"kind": "redfish", "url", "user", "password", "system_id"?, "ca_pem"?, "insecure"} | {"kind": "ipmi", "address", "port", "user",
  "password", "lanplus"} | {"kind": "from_fence"}, "inband_ipmi": true, "smart": true, "ignore": ["PSU3"]}`. 위트니스는 **400**, 노드를
  지우면 설정도 지운다. 선언형 종류 `NodeHardware`(`bmc.password`는 비밀 칸, [선언형 운영](declarative.md#매니페스트))와 Terraform
  `orbivisor_node_hardware`(비밀번호는 write-only `bmc_password_wo`)로도 둔다.

## 전력 원천

같은 BMC·호스트 안 IPMI·hwmon으로 노드의 **전력(W)**도 읽는다(계획 93 — 기능 `power-metrics`). 차례는 스마트 PDU 콘센트(계획 123 — 리더가 읽어 보냄) →
BMC(Redfish `EnvironmentMetrics`·`PowerControl`·PSU 합,
IPMI `dcmi power reading`·SDR W 센서) → 호스트 안 IPMI → hwmon 전력계(`power_meter`) → RAPL(CPU·메모리만 — 추정) → 모델(유휴~최대 W 직선 — 추정)이고,
값을 내는 첫 원천을 5초 표본에 싣는다. 원천은 이 노드의 하드웨어 설정에 함께 둔다:

```bash
orbivisorctl node hardware set svc01 --power-source auto              # 기본: 차례대로(pdu·bmc·ipmi_inband·hwmon·rapl·model·none 중 하나로 고정할 수도)
orbivisorctl node hardware set svc04 --pdu-outlet rack1-a/7 --pdu-outlet rack1-b/7   # 이중 전원의 두 PDU 콘센트(합)
orbivisorctl node hardware set svc02 --power-source model --idle-w 40 --max-w 90   # 원천이 없는 노드(VM·ARM)
orbivisorctl node hardware set svc03 --power-source rapl --rapl-overhead-w 60      # RAPL + 팬·디스크·NIC·PSU 손실 덧셈
orbivisorctl node power svc01                                         # 지금 W·원천·유휴 W·원천마다 값·WoL 포트
```

- API는 `PUT /nodes/{key}/hardware-settings`의 `power{source, idle_w?, max_w?, rapl_overhead_w?, outlets?}`(W 1~20,000, `idle_w < max_w`, `0`은 CLI에서 지움,
  `outlets`는 `[{pdu, outlet}]` 8개까지 — `--no-pdu-outlets`로 지움) — 모든 노드가 `power-metrics`를 알아야 한다(409 `cluster_upgrading`), 콘센트·원천 `pdu`는
  `pdu-power`도. PDU 등록·콘센트 id·매핑 확인·콘센트로 깨우기는 [스마트 PDU](energy.md#스마트-pdu). `power`를 주지 않은 다른 `hardware set`·BMC 대화상자는 전력 설정을 그대로 둔다.
- 웹은 하드웨어 탭의 **전력 소스** 대화상자(지금 쓰는 원천·원천마다 지금 값·배운 유휴 W)와 **전원 관리** 대화상자(DPM 깨우기 방법 — [깨우기 준비](energy.md#깨우기-준비)).
- **BMC로 깨우기(DPM)는 이 BMC 설정의 계정을 먼저 쓴다** — 위 [BMC 연결](#bmc-연결)이 권하는 읽기 전용 계정은 전원을 켤 수 없다. BMC로 깨울 노드는 `--from-fence`나 전원 권한
  계정으로 두고 깨우기 시험을 한다.
- 원천마다 간격·RAPL 한계·유휴 W 배우기·kWh·탄소는 [에너지와 전원 관리](energy.md#전력-읽기-원천과-차례).

## 보기: CLI·API·웹

- **CLI.** `orbivisorctl [-o json] node hardware show NODE` — 노드에 닿으면 지금 값(온도 °C·RPM·V·SMART 요약)까지, 닿지 않으면 노드 상태의
  단계만(`live values: …`에 까닭).
- **API.** `GET /api/v1/nodes/{key}/hardware`(클러스터 읽기 권한) → `{node, hardware, live, live_missing}`. `hardware`는 Raft의 요약, `live`는 노드
  사이 RPC로 물은 지금 값(이 노드면 직접)이고, 오프라인·답 없음·옛 노드면 `live_missing`에 까닭이 온다.
- **웹.** 노드 상세의 **하드웨어** 탭(전체 칩, 원천 줄, 부품 묶음 — 전원·팬·온도·전압·메모리·디스크·RAID·그 밖, PSU "2개 중 1개 정상 ·
  이중화 상실" 띠, 디스크 줄의 SMART 요약, ECC 줄, 최근 하드웨어 이벤트, 탭이 보일 때만 10초마다 다시 읽음)와 admin의 **BMC 설정** 대화상자,
  부품마다 **"이 부품 경보 만들기"**, 대시보드 노드 칩·KPI "하드웨어 이상 n", 인프라 맵 노드 표. 자세한 것은
  [웹 화면](web-ui.md#규칙-빌더ha-검사-편집기하드웨어-화면).

## 하드웨어 경보

조건은 노드 레코드의 요약만 보는 순수 판정이라 노드·리더 어느 쪽에서나 같은 답이다(평가 자리 `either`). 오프라인·유지보수 노드, 요약이 없는
노드(옛 판·위트니스·macOS·아직 읽지 않음)는 **알 수 없음**이다 — 거짓이 아니므로 울리지도 풀리지도 않는다.

| 조건(`kind`, 식) | 참일 때 | 칸 |
|---|---|---|
| `hw_psu_redundancy_lost` (`hw.psu_redundancy_lost`) | BMC·IPMI가 이중화 상실을 알림, 또는 PSU가 둘 이상인데 `ok`가 하나 이하 | — |
| `hw_psu_failed` (`hw.psu_failed`) | PSU가 critical | — |
| `hw_fan_failed` (`hw.fan_failed`) | 팬이 critical | — |
| `hw_temperature` (`hw.temperature(level=…)`) | 온도 부품이 `level` 이상(BMC·칩의 임계값) | `level`: `warning`·`critical`(기본) |
| `hw_disk_failing` (`hw.disk_failing(…)`) | 디스크가 `level` 이상(SMART 실패·섹터 증가·NVMe 경고), 또는 마모가 `wear_percent` 이상 | `level`, `wear_percent` 1~100(기본 90) |
| `hw_memory_errors` (`hw.memory_errors(corrected_per_hour=…)`) | 정정 불가 오류가 있음, 또는 지난 1시간 정정 오류가 `corrected_per_hour` 이상 | `corrected_per_hour` 0~100000(기본 10, 0이면 정정 불가만) |
| `hw_raid_degraded` (`hw.raid_degraded`) | RAID(mdraid·BMC 저장 장치)가 warning 이상 | — |
| `hw_bmc_unreachable` (`hw.bmc_unreachable`) | 설정한 BMC를 세 번 이어 읽지 못함 | — |
| `hw_sensor` (`hw.sensor(kinds=[…], level=…)`) | 그 밖의 센서가 `level` 이상 | `kinds`: `voltage`·`processor`·`chassis`·`other`(비면 넷 모두), `level` |
| `hw_event` (`hw.event(level=…)`, 이벤트) | 이벤트 기록(SEL·Redfish 로그)에 `level` 이상 새 항목 — 문구에 항목 글 | `level`(기본 critical) |
| `node_power_off` (`node_power_off`) | 오프라인 노드의 BMC가 전원 꺼짐이라고 답함(리더 — [아래](#노드가-꺼졌을-때-전원)) | — |

- **부품마다 경보.** 조건 하나짜리 하드웨어 규칙은 리더가 평가하고 부품마다 경보 하나다(경보 키와 알림 이름에 부품 — `svc01/PSU2`, webhook
  JSON `subject.component`). 하나만 고쳐지면 그 경보만 풀린다. [여러 조건 규칙](cluster.md#여러-조건-규칙조건-트리) 안에서는 노드 하나로
  접혀 "맞는 부품이 하나라도 있으면 참"이고 그 부품이 `Matched:` 줄에 간다(`PSU redundancy lost (1 of 2 PSUs ok): PSU2: no input power`).
- **노드 지표 둘**(노드가 5초 표본으로 평가): `node_metric` `temp_max`(°C — hwmon CPU·보드 온도의 최댓값, 식 `node.temp_max > 80`)와
  `net_errors`(물리 이더넷 포트의 받기·보내기 오류 합/초 — 본딩·VLAN·브리지는 빼고 셈, 식 `node.net_errors > 10 for 1m`).
- **포트 속도 낮아짐.** 링크 경보 `node_link_down`에 `speed_drop: true`(식 `node_link_down(role=uplink, speed_drop=true)`)를 주면 끊긴 포트에
  더해 **기억한 속도보다 낮게 붙은 포트**도 참이다(노드가 링크가 있을 때 본 가장 높은 속도를 포트마다 기억 — 25G 포트가 10G로 붙은 경우).
  [링크 경보](cluster.md#링크-경보)의 나머지 규칙은 그대로다.
- **기본 규칙 넷**(대상 없음 — 화면에만, [기본 안전 규칙](cluster.md#기본-안전-규칙)): `default-hw-psu-redundancy-lost`(warning),
  `default-hw-disk-failing`(warning, `level: warning`), `default-hw-memory-errors`(critical, 정정 불가만), `default-hw-raid-degraded`(warning).
  하드웨어 원천이 없는 노드에서는 늘 거짓이라 시끄럽지 않다. 온도·팬은 BMC마다 임계값 품질이 달라 기본에서 뺐다 — 템플릿 "하드웨어 위험"으로
  만든다.
- **CLI.** `orbivisorctl alert rule create psu --when 'hw.psu_redundancy_lost' --severity critical --target phone`,
  `alert rule create hot --when 'node.temp_max > 85 for 2m' --target ops-mail`. 웹은 규칙 빌더의 "하드웨어" 묶음과 템플릿(하드웨어 위험·
  디스크 고장 징후·메모리 오류), 하드웨어 탭의 "이 부품 경보 만들기"(그 노드·그 부품 조건으로 채운 새 규칙).

## 노드가 꺼졌을 때 전원

노드가 오프라인이 되면 리더가 그 노드의 **강제 차단 설정**(`NodeFence`, [전원 끄기 강제 차단](ha.md#ha-vm과-자기-강제-차단))으로 **전원만 읽는다**(끄지
않는다 — 방법마다 15초 시한, 노드마다 백그라운드로, 오프라인인 동안 5분마다 다시). 결과는:

- `node_offline` 알림의 `detail`: `power: off (BMC — ipmi)` / `power: on — network or OS problem` / `power: unknown (…)`. 당직자가 "꺼졌나,
  망이 끊겼나"를 알림에서 바로 안다.
- 조건 `node_power_off`(리더 자리): 꺼짐이면 참, 켜짐이면 거짓, 읽지 못하면(강제 차단 설정 없음 포함) 모름. 지금 평가에는 "리더만 읽는다"는 덧말이
  붙는다.

HA 검사의 `power_off` 잎도 같은 읽기를 쓴다(리스가 오래된 노드를 5초마다 — [다중 조건 검사](ha.md#다중-조건-검사)).

## 실험실에서 시험하기

센서도 BMC도 없는 VM 실험실에서 쓰는 가짜(기능 `metrics-it`로 빌드한 orbivisord의 `[test]` 고리 — 배포 빌드에는 없다):

- `[test] hardware_root = "/var/lib/orbivisor-test/hw"`: 수집기가 `/sys`·`/dev` 대신 `{hardware_root}/sys`·`{hardware_root}/dev`를 읽는다(있으면
  Linux가 아니어도 수집기를 띄운다). `[test] hardware_path`는 `smartctl`·`ipmitool`을 `PATH`보다 먼저 찾는 디렉터리(`scripts/fakehw/bin`)다.
- `scripts/fakehw/`: 시나리오 여덟(`ok`·`fan-fail`·`hot`·`ecc`·`md-degraded`·`nvme-wear`·`psu-fail`·`smart-fail`), 가짜 `smartctl`·`ipmitool`
  (`bin/`), `switch.sh <시나리오>`(심볼릭 링크 바꾸기), `ecc-bump.sh`(정정 오류 늘리기).
- `scripts/fake-redfish.py`(표준 라이브러리만, `--tls`면 자체 서명 HTTPS): 옛·새 스키마, Basic 인증, `POST /_scenario`로 PSU2 빼기·팬 고장·
  로그 넣기, `GET /_stats`로 요청 수 세기(BMC 부하 확인).

## 버전이 섞인 클러스터

하드웨어 상태·`NodeHardware`·`hw_*`·`node_power_off`·`temp_max`·`net_errors`·`speed_drop`·`GET /nodes/{key}/hardware`는 모든 노드가 기능
`hardware-health`를 알아야 쓴다(아니면 **409** `cluster_upgrading`). 그 전에는 노드가 상태에 하드웨어를 쓰지 않고, 웹 하드웨어 탭은 "모든
노드를 업그레이드한 뒤"를 보이며 규칙 빌더의 하드웨어 조건은 흐리다. 기본 하드웨어 규칙 넷은 모든 노드가 알게 된 뒤 한 번 깔린다.
**되돌리기 전에** 하드웨어 규칙·`NodeHardware` 설정을 지운다 — [되돌리기 전에 지울 것](cluster.md#되돌리기-전에-지울-것).

## 한계

- **실제 BMC는 확인하지 않았다.** Redfish는 가짜 서버(DMTF 옛 `Power`/`Thermal`과 새 `PowerSubsystem`/`ThermalSubsystem` 모양)로, IPMI는 가짜
  `ipmitool` 출력으로만 시험했다. 실제 iDRAC·iLO·XCC·Supermicro의 경로 차이·센서 이름·이벤트 글, BMC가 시간당 180요청을 견디는지는 손
  확인이 남았다. 실험실(svc01·svc02)은 VM이라 hwmon·EDAC·SMART·IPMI가 모두 가짜다.
- **정정 불가 ECC는 누적이다.** EDAC의 정정 불가 수는 부팅 뒤로 쌓이는 값이라, 한 번 생기면 `hw_memory_errors`(기본 규칙 포함)는 DIMM을
  바꾸고 **다시 부팅해** 카운터가 0이 될 때까지 참이다(풀리지 않는다). 정정 오류만 지난 1시간 창이다.
- SMART는 30분 간격이라 디스크 판정이 그만큼 늦을 수 있다. 하드웨어 RAID 뒤 디스크는 `smartctl --scan-open`이 주는 장치(`-d megaraid,N` 등)만
  읽는다 — 컨트롤러 전용 도구(`storcli`·`ssacli`)는 쓰지 않는다(BMC Redfish 저장 장치로 대신).
- hwmon 임계값은 칩 드라이버가 줄 때만 쓴다. BMC·IPMI가 주는 판정이 틀리면(늘 빨간 센서) `ignore`로 끈다.
- 최근 하드웨어 이벤트 목록은 노드 메모리에만 있어 orbivisord를 다시 시작하면 비어 시작한다(새 항목만 알린다).
- 스마트 PDU는 전력 원천(콘센트 W·kWh)으로만 읽는다 — PDU 자체의 온도·습도 센서·회로 차단기 경보·입력 전압은 하드웨어 상태에 넣지 않는다.
- 스위치(상대 장비) 감시(SNMP·gNMI), 광 모듈 진단(`ethtool -m`), GPU, 펌웨어 판 목록·업데이트, 하드웨어 예측으로 자동 대응은 없다.
