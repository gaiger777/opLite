# gpu-monitoring

> 기준 main `79184548` (2026-12-27) · 도메인 accel · 계보 계획 94, 95 · 안내서 `docs/guide/gpu.md#모니터링`

## Purpose

GPU 지표는 노드가 자기 GPU와 VM이 쓰는 GPU의 사용률·메모리·온도·전력·오류를 5초마다 재어 지표 표본, 기록, Prometheus에 싣고, 치명 Xid·
비정정 ECC 오류·과열을 경보로 알리는 기능이다. GPU 노드를 맡은 운영자가 장치의 상태를 보고, VM 사용자가 자기 VM의 GPU 쓰임을 API·CLI·웹에서 본다.

## Requirements

### Requirement: 노드는 자기가 알린 GPU만 잰다

노드는 5초 표본마다 자기 상태 `status.gpus`에 있는 장치의 지표만 읽고, 목록이 없거나 비었으면 NVML도 sysfs도 읽지 않아야 한다(SHALL).

#### Scenario: GPU 목록이 없는 노드

- **GIVEN** 노드의 `status.gpus`가 없다
- **WHEN** 5초 표본을 잰다
- **THEN** NVML을 부르지 않고 노드 표본과 VM 표본에 GPU가 없다

#### Scenario: NVML에는 있지만 알리지 않은 GPU

- **GIVEN** NVML이 GPU 둘을 답하고 `status.gpus`에는 `0000:41:00.0`만 있다
- **WHEN** 5초 표본을 잰다
- **THEN** 표본에는 `0000:41:00.0`만 있다

### Requirement: NVIDIA GPU는 NVML로 잰다

노드는 NVIDIA GPU의 사용률·메모리 사용률(%), 프레임버퍼 사용·전체(MiB), 온도와 최대 동작 온도(°C), 전력(W), SM 클럭(MHz), 드라이버를 올린 뒤의
정정·비정정 ECC 오류 수를 NVML에서 읽고, 장치가 답하지 않는 칸은 비워야 한다(SHALL).

#### Scenario: 값을 모두 답하는 GPU

- **WHEN** NVML이 전력 250000 mW와 프레임버퍼 사용 8589934592바이트를 답한다
- **THEN** 표본의 `power_w`는 250이고 `fb_used_mib`는 8192다

#### Scenario: ECC가 없는 GPU

- **GIVEN** NVML이 ECC 오류 수에 오류를 답한다
- **WHEN** 표본을 잰다
- **THEN** 표본은 있고 `ecc_corrected`와 `ecc_uncorrected` 칸만 없다

#### Scenario: NVML을 열 수 없는 노드

- **GIVEN** `libnvidia-ml.so.1`을 열 수 없다
- **WHEN** 표본을 잰다
- **THEN** NVIDIA GPU는 표본에 없고 나머지 노드 지표는 그대로다

### Requirement: NVIDIA가 아닌 장치는 sysfs로 잰다

노드는 NVIDIA가 아닌 장치의 지표를 그 장치의 sysfs 파일(`gpu_busy_percent`, `mem_info_vram_used`, `mem_info_vram_total`, hwmon `temp1_input`·
`power1_average`, `gt_act_freq_mhz`)에서만 읽고, 읽은 값이 하나도 없으면 그 장치를 표본에서 빼야 한다(SHALL).

#### Scenario: AMD GPU

- **GIVEN** `gpu_busy_percent`가 37이고 hwmon 온도와 평균 전력이 있다
- **WHEN** 표본을 잰다
- **THEN** `util`은 37이고 `fb_used_mib`·`fb_total_mib`·`temp_c`·`power_w`가 있다

#### Scenario: Intel GPU

- **WHEN** hwmon 온도 54 °C와 `gt_act_freq_mhz` 1650을 가진 장치를 잰다
- **THEN** `temp_c`는 54, `sm_clock_mhz`는 1650이고 `util`은 없다

#### Scenario: NPU

- **GIVEN** NPU의 `temp1_input`이 48500이고 `power1_average`가 75000000이다
- **WHEN** 표본을 잰다
- **THEN** `temp_c`는 48.5, `power_w`는 75이고 사용률과 메모리는 없다
- **AND** hwmon이 없는 NPU는 표본에 없다

### Requirement: NVML이 막히면 답하지 못한 GPU만 표본에서 뺀다

노드는 NVML 호출이 시간 제한(2초, `gpu-inventory`)을 넘겨 실패하면 답을 받지 못한 NVIDIA GPU만 이번 표본에서 빼고 나머지 지표는 그대로 재야 한다(SHALL).

#### Scenario: GPU 목록을 받지 못한다

- **WHEN** GPU 목록을 묻는 NVML 호출이 2초 안에 끝나지 않는다
- **THEN** 이번 표본에 NVIDIA GPU가 없다

#### Scenario: 둘째 GPU를 읽다가 막힌다

- **GIVEN** 노드가 NVIDIA GPU `0000:41:00.0`과 `0000:42:00.0`을 이 차례로 읽는다
- **WHEN** `0000:42:00.0`의 지표를 읽는 호출이 2초를 넘긴다
- **THEN** 이번 표본에 `0000:41:00.0`은 있고 `0000:42:00.0`은 없다

#### Scenario: 막혀도 나머지 지표는 남는다

- **GIVEN** NVIDIA GPU와 AMD GPU를 알린 노드에서 NVML이 답하지 않는다
- **WHEN** 5초 표본을 잰다
- **THEN** 노드와 VM의 CPU·메모리 같은 나머지 지표와 AMD GPU의 값은 표본에 남고 NVIDIA GPU만 없다

#### Scenario: 막힌 호출이 끝났다

- **WHEN** 막혔던 호출이 끝난 뒤 다시 잰다
- **THEN** NVML이 다시 답하고 표본에 GPU가 돌아온다

### Requirement: Xid는 GPU와 번호마다 센다

노드는 NVML의 치명 Xid 사건을 GPU 주소와 Xid 번호마다 노드 프로세스가 켜진 뒤의 수와 마지막으로 본 때로 쌓아 그 GPU의 표본 `xids`에 실어야 한다(SHALL).

#### Scenario: 같은 Xid가 거듭 난다

- **GIVEN** `0000:41:00.0`에 Xid 79가 한 번 났다
- **WHEN** 다음 표본에서 Xid 79가 또 온다
- **THEN** 그 GPU의 `xids`는 `xid` 79 한 줄이고 `count`는 2, `last_t`는 나중 표본의 때다

#### Scenario: 노드 프로세스를 다시 시작한다

- **WHEN** `orbivisord`를 다시 시작한다
- **THEN** 앞서 센 Xid는 표본에 없고 수는 0부터 다시 센다

#### Scenario: NVIDIA가 아닌 GPU

- **WHEN** AMD GPU를 잰다
- **THEN** 표본에 `xids`가 없다

### Requirement: vGPU 값은 할당으로 VM에 잇는다

노드는 NVML이 답한 활성 vGPU 인스턴스를, 물리 GPU 주소와 mdev UUID가 할당 `status.gpus`와 같거나 NVML이 아는 VM id가 같은 이 노드의 VM에 이어 그 VM의
표본 `gpus`에 `source`가 `host`인 값으로 실어야 한다(SHALL).

#### Scenario: mdev vGPU

- **GIVEN** VM `render`의 할당이 `0000:41:00.0`의 mdev UUID를 가졌고 NVML의 같은 UUID 인스턴스 사용률이 40 %다
- **WHEN** 표본을 잰다
- **THEN** `render`의 표본 `gpus[0]`은 `address`가 `0000:41:00.0`, `instance`가 그 UUID, `util`이 40이다

#### Scenario: mdev가 아닌 vGPU

- **GIVEN** 할당에 mdev UUID가 없고 NVML 인스턴스의 VM id가 그 VM의 id다
- **WHEN** 표본을 잰다
- **THEN** 그 인스턴스의 사용률과 `enc_util`·`dec_util`이 그 VM의 표본에 실린다

#### Scenario: 통째 넘긴 GPU

- **GIVEN** VM이 GPU를 통째로 받았고 `gpu_guest_metrics`가 꺼져 있다
- **WHEN** 표본을 잰다
- **THEN** 그 VM의 표본에 `gpus`가 없다

### Requirement: 게스트 GPU 지표는 켠 VM에서만 읽는다

노드는 `gpu_guest_metrics`가 켜져 있고 게스트 에이전트 채널과 GPU 할당이 있는 실행 중인 VM에서만 앱 건강 검사 호출이 진행 중인 때를 피해 30초마다 에이전트로 `nvidia-smi`(Windows 게스트는
`nvidia-smi.exe`)를 돌려야 한다(SHALL).

#### Scenario: 켠 VM과 끈 VM

- **GIVEN** 통째 넘긴 GPU를 받은 VM `on`은 `gpu_guest_metrics`가 참이고 `off`는 아니다
- **WHEN** 두 VM이 돈다
- **THEN** `on`의 게스트에서 `nvidia-smi --query-gpu=utilization.gpu,utilization.memory,memory.used,memory.total --format=csv,noheader,nounits`를 돌린다
- **AND** `off`의 게스트에서는 아무 명령도 돌리지 않는다

#### Scenario: 에이전트 채널이 없는 VM

- **GIVEN** `gpu_guest_metrics`가 참이지만 VM에 게스트 에이전트 채널이 없다
- **WHEN** VM이 돈다
- **THEN** 게스트에서 명령을 돌리지 않고 VM 표본에 게스트 GPU 값이 없다

#### Scenario: 게스트에 NVIDIA 드라이버가 없다

- **WHEN** 게스트의 `nvidia-smi`가 실패하거나 답하지 않는다
- **THEN** 앞서 읽은 값을 바꾸지 않고, 30초 뒤 다시 돌린다

#### Scenario: 앱 건강 검사를 실행 중이다

- **WHEN** 게스트 GPU를 읽을 때가 됐지만 에이전트가 앱 건강 검사 호출을 처리하고 있다
- **THEN** 이번에는 GPU 조회를 시작하지 않는다

### Requirement: 게스트 값은 통째 넘긴 할당의 차례로 붙인다

노드는 게스트 `nvidia-smi`의 출력 줄을 차례대로 통째 넘긴 할당에 하나씩 붙이고, 할당보다 많은 줄은 버리며 숫자가 아닌 칸은 비워야 한다(SHALL).

#### Scenario: GPU 둘을 받은 VM

- **GIVEN** VM이 vGPU 하나와 통째 넘긴 `0000:41:00.0`, `0000:42:00.0`을 이 차례로 받았다
- **WHEN** 게스트가 `45, 12, 2048, 81920`, `[N/A], 0, 10, 81920`, `7, 7, 7, 7`을 답한다
- **THEN** `0000:41:00.0`은 `util` 45와 `fb_used_mib` 2048, `0000:42:00.0`은 `util` 없이 `fb_used_mib` 10이고 셋째 줄은 버린다
- **AND** 두 값의 `source`는 `guest`다

### Requirement: 오래된 게스트 값은 싣지 않는다

노드는 받은 지 90초가 지난 게스트 GPU 값을 VM 표본에 싣지 않아야 한다(SHALL).

#### Scenario: 에이전트가 멈췄다

- **GIVEN** 게스트 GPU 값을 마지막으로 받은 뒤 에이전트가 답하지 않는다
- **WHEN** 90초가 지나 표본을 잰다
- **THEN** 그 VM의 표본에 게스트 GPU 값이 없다

#### Scenario: VM이 꺼졌다

- **WHEN** VM의 QEMU가 끝난다
- **THEN** 노드는 그 VM의 게스트 GPU 값을 곧바로 버린다

### Requirement: 표본의 GPU 칸은 잰 GPU만 담는다

노드는 노드 표본의 `gpus`에 이번에 읽은 GPU만 주소 순으로 담고, 하나도 없으면 `gpus` 칸을 쓰지 않아야 한다(SHALL).

#### Scenario: NVIDIA와 AMD가 함께 있다

- **GIVEN** `0000:41:00.0`(NVIDIA)과 `0000:c1:00.0`(AMD)을 알린 노드다
- **WHEN** `GET /nodes/{key}/metrics`를 부른다
- **THEN** 마지막 점의 `gpus`는 `0000:41:00.0`, `0000:c1:00.0` 차례다

#### Scenario: GPU 하나만 읽지 못한다

- **GIVEN** NVIDIA GPU `0000:41:00.0`·`0000:42:00.0`과 AMD GPU `0000:c1:00.0`을 알린 노드다
- **WHEN** NVML이 GPU 목록은 답하고 `0000:42:00.0`의 지표에만 곧바로 오류를 답한다
- **THEN** 표본의 `gpus`는 `0000:41:00.0`과 `0000:c1:00.0`이다

#### Scenario: 통째로 넘긴 GPU

- **GIVEN** 노드가 알린 `0000:42:00.0`을 VM에 통째로 넘겨 NVML의 목록에 그 GPU가 없다
- **WHEN** 5초 표본을 잰다
- **THEN** 노드 표본에 그 GPU가 없고, 그 GPU의 기록에 새 점이 없으며, `orbivisor_gpu_utilization_ratio`를 비롯한 사용률·메모리·온도·전력·오류 지표에 그 주소의 줄이 없다

#### Scenario: GPU 없는 노드

- **WHEN** GPU를 알리지 않은 노드의 표본을 JSON으로 읽는다
- **THEN** `gpus` 칸도 `power_gpu_w` 칸도 없다

### Requirement: GPU마다 기록 파일을 따로 둔다

노드는 GPU의 `util`, `mem_util`, `fb_used_mib`, `fb_total_mib`, `temp_c`, `power_w`, `sm_clock_mhz`, `ecc_corrected`, `ecc_uncorrected`를 장치마다 따로 둔
기록 `metrics/gpu/<주소>.rrd`에, 그 GPU를 잰 점만 써야 한다(SHALL).

#### Scenario: 기록을 쓴다

- **GIVEN** `0000:41:00.0`의 `util`이 0부터 23까지인 점 24개를 쟀다
- **WHEN** 기록을 쓰고 그 GPU의 기록을 읽는다
- **THEN** `metrics/gpu/0000:41:00.0.rrd`가 있고 `util`의 넷째 칸 평균은 3이다

#### Scenario: GPU가 없는 노드

- **WHEN** GPU를 잰 점이 없는 노드가 기록을 쓴다
- **THEN** `metrics/gpu`와 `metrics/vm-gpu` 디렉터리를 만들지 않는다

### Requirement: VM의 GPU 기록은 모든 GPU의 합이다

노드는 VM마다 그 VM의 모든 GPU를 칸마다 아는 값만 더한 `util`, `mem_util`, `fb_used_mib`, `enc_util`, `dec_util`을 `metrics/vm-gpu/<VM id>.rrd`에 써야 한다(SHALL).

#### Scenario: GPU 둘을 쓰는 VM

- **GIVEN** VM의 두 GPU 사용률이 80 %와 60 %이고 인코더 사용률은 첫 GPU만 5 %로 안다
- **WHEN** 그 점을 기록한다
- **THEN** `util`은 140이고 `enc_util`은 5다

#### Scenario: 아무 GPU도 모르는 칸

- **GIVEN** 게스트에서 읽은 GPU만 있는 VM이다
- **WHEN** 그 점을 기록한다
- **THEN** `enc_util`과 `dec_util`은 값이 없다

### Requirement: 목록에서 빠진 GPU의 기록은 두 차례 뒤에 지운다

노드는 자기가 알린 GPU 목록에 없는 장치의 기록을 두 차례 연속 정리에서 후보였고 리더에게 상태를 확인했을 때만 지우고, 목록을 알리지 않은 동안에는
지우지 않아야 한다(SHALL).

#### Scenario: GPU를 뺐다

- **GIVEN** `0000:42:00.0`의 기록이 있고 노드의 GPU 목록에는 `0000:41:00.0`만 있다
- **WHEN** 기록 정리가 두 차례 돈다
- **THEN** 첫 차례에는 두 기록이 모두 남고 둘째 차례에 `0000:42:00.0`의 기록만 지운다

#### Scenario: 목록을 아직 알리지 않았다

- **WHEN** 노드의 `status.gpus`가 없는 채로 정리가 두 차례 돈다
- **THEN** GPU 기록을 모두 둔다

### Requirement: VM GPU 기록은 VM을 따라간다

노드는 다른 노드가 주인이 된 VM의 GPU 기록을 그 노드가 켜져 있고 기능 `gpu`를 알릴 때만 넘기고, 지운 VM의 GPU 기록은 VM 기록과 같은 규칙으로 지워야
한다(SHALL).

#### Scenario: 새 주인이 GPU 기록을 안다

- **GIVEN** VM의 주인이 `gpu`를 알리는 켜진 노드로 바뀌었다
- **WHEN** 기록 정리가 돈다
- **THEN** 그 VM의 GPU 기록을 새 주인에게 보내고, 받은 쪽은 자기 `metrics/vm-gpu/<VM id>.rrd`에 합친다

#### Scenario: 새 주인이 옛 판이다

- **GIVEN** 새 주인이 `metrics-history`만 알리고 `gpu`는 알리지 않는다
- **WHEN** 기록 정리가 돈다
- **THEN** GPU 기록을 보내지 않고 이 노드에 둔다

#### Scenario: VM을 지웠다

- **GIVEN** 클러스터에 없는 VM의 GPU 기록이 남아 있다
- **WHEN** 기록 정리가 두 차례 돈다
- **THEN** 그 기록을 지운다

### Requirement: 노드 GPU 기록은 그 GPU를 잰 노드에 묻는다

API는 `GET /metrics/gpu/{key}/{address}`에 그 노드가 가진 그 GPU의 기록으로 답하고, 노드를 읽을 권한이 어디에도 없는 주체는 403으로 거절해야 한다(SHALL).

#### Scenario: 지난 하루를 묻는다

- **WHEN** 루트의 `cluster.read`가 있는 사용자가 `GET /metrics/gpu/svc01/0000:41:00.0?range=day`를 부른다
- **THEN** `svc01`의 기록으로 200이고 `columns`에 `util`·`temp_c`·`power_w`를 비롯한 GPU 기록 칸 아홉이 있다

#### Scenario: 주소 꼴이 아니다

- **WHEN** 주소 자리에 `41:00.0`이나 대문자 `0000:3B:00.0`을 준다
- **THEN** 400 `invalid_request`다

#### Scenario: 잰 적이 없는 GPU

- **WHEN** 기능 `gpu`를 알리는 노드에 그 노드가 잰 적이 없는 주소 `0000:99:00.0`을 묻는다
- **THEN** 200이고 모든 칸의 값이 비어 있다

#### Scenario: 노드를 볼 권한이 없다

- **WHEN** VM 폴더의 권한만 받은 사용자가 `GET /metrics/gpu/svc01/0000:41:00.0`을 부른다
- **THEN** 403 `forbidden`이다

### Requirement: VM GPU 기록은 VM의 주인 노드에 묻는다

API는 `GET /metrics/vm-gpu/{key}`를 그 VM을 읽을 수 있는 주체에게, VM의 `status.node`(없으면 `spec.node`, 둘 다 없으면 요청을 받은 노드)가 가진 기록으로 답해야
한다(SHALL).

#### Scenario: 도는 VM

- **GIVEN** VM `render`가 노드 `svc02`에서 돈다
- **WHEN** `svc01`에 `GET /metrics/vm-gpu/render?range=hour`를 부른다
- **THEN** `svc02`의 기록으로 200이고 `columns`는 `util`, `mem_util`, `fb_used_mib`, `enc_util`, `dec_util`이다

#### Scenario: 볼 수 없는 VM

- **WHEN** 그 VM을 읽을 수 없는 사용자가 부른다
- **THEN** VM이 없는 것과 같은 404다

#### Scenario: GPU를 쓴 적이 없는 VM

- **GIVEN** VM `web`은 GPU를 쓴 적이 없고 기능 `gpu`를 알리는 노드에서 돈다
- **WHEN** `GET /metrics/vm-gpu/web`을 부른다
- **THEN** 200이고 모든 칸의 값이 비어 있다

#### Scenario: 주인 노드의 기록이 없다

- **GIVEN** VM의 주인으로 적힌 노드가 클러스터에 없다
- **WHEN** 그 VM의 GPU 기록을 묻는다
- **THEN** 503 `node_unreachable`이다

### Requirement: GPU 기록을 모르는 노드에는 묻지 않는다

API는 물을 노드가 기능 `gpu`를 알리지 않으면 GPU 기록 조회를 그 노드에 보내지 않고 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 판 노드의 GPU

- **GIVEN** 롤링 업그레이드 중이고 `svc03`은 `metrics-history`만 알린다
- **WHEN** `GET /metrics/gpu/svc03/0000:41:00.0`을 부른다
- **THEN** 409 `cluster_upgrading`이고 메시지는 `node "svc03" does not keep GPU metrics yet; upgrade it first`다

#### Scenario: 옛 판 노드의 VM

- **WHEN** `svc03`에서 도는 VM의 `GET /metrics/vm-gpu/{key}`를 부른다
- **THEN** 같은 409 `cluster_upgrading`이다

### Requirement: CLI는 GPU 하나의 기록을 요약한다

CLI `node gpu history NODE ADDRESS`는 범위를 주지 않으면 지난 1시간의 GPU 기록을 물어 칸마다 평균·최대·최소·p50·p95 표로 보이고, JSON 출력이면 서버의 답을
그대로 내야 한다(SHALL).

#### Scenario: 하루 요약

- **WHEN** `node gpu history svc01 0000:41:00.0 --range day`를 돌린다
- **THEN** `GET /metrics/gpu/svc01/0000%3A41%3A00.0?range=day`를 부르고 칸이 `FIELD`, `AVG`, `MAX`, `MIN`, `P50~`, `P95~`인 표를 낸다. 하루의 백분위는 근사값이라 머리에 `~`가 붙는다

#### Scenario: 범위를 주지 않는다

- **WHEN** `node gpu history svc01 0000:41:00.0`을 돌린다
- **THEN** `range=hour`로 묻고, 5초 원본으로 셈한 백분위의 머리는 `~` 없는 `P50`과 `P95`다

### Requirement: Prometheus는 노드 GPU의 지금 값을 기본 단위로 낸다

API는 이 노드의 마지막 표본에 있는 GPU마다 사용률을 0~1의 `orbivisor_gpu_utilization_ratio`로, 메모리를 바이트의 `orbivisor_gpu_memory_used_bytes`·
`orbivisor_gpu_memory_total_bytes`로, 온도와 전력을 `orbivisor_gpu_temperature_celsius`·`orbivisor_gpu_power_watts`로 레이블 `node`·`gpu`(PCI 주소)·`model`·`pool`과 함께 내야
한다(SHALL).

#### Scenario: 풀에 든 GPU

- **GIVEN** 노드 `node1`의 `0000:41:00.0`(모델 `NVIDIA L40S`, 풀 `pt`)이 사용률 80 %, 메모리 1 MiB 사용, 온도 70 °C, 전력 250 W다
- **WHEN** 그 노드의 `GET /metrics`를 긁는다
- **THEN** `orbivisor_gpu_utilization_ratio{node="node1",gpu="0000:41:00.0",model="NVIDIA L40S",pool="pt"} 0.8`이 있다
- **AND** 같은 레이블로 `orbivisor_gpu_memory_used_bytes`는 1048576, `orbivisor_gpu_temperature_celsius`는 70, `orbivisor_gpu_power_watts`는 250이다

#### Scenario: 어느 풀에도 들지 않은 GPU

- **WHEN** 풀에 들지 않은 GPU가 있는 노드를 긁는다
- **THEN** 그 GPU의 줄은 `pool=""`다

#### Scenario: 모르는 값

- **GIVEN** 사용률을 답하지 않는 Intel GPU가 있다
- **WHEN** 그 노드를 긁는다
- **THEN** 그 GPU의 `orbivisor_gpu_utilization_ratio` 줄은 없고 온도 줄은 있다

### Requirement: Prometheus는 GPU 오류를 누적 수로 낸다

API는 `orbivisor_gpu_ecc_errors_total`을 레이블 `kind`(`corrected`·`uncorrected`)로, `orbivisor_gpu_xid_errors_total`을 레이블 `xid`로 나눠 TYPE `counter`로 내야 한다(SHALL).

#### Scenario: 정정 오류 셋과 Xid 79 두 번

- **WHEN** 정정 오류 3, 비정정 0, Xid 79를 두 번 본 GPU가 있는 노드를 긁는다
- **THEN** `kind="corrected"` 줄은 3, `kind="uncorrected"` 줄은 0, `orbivisor_gpu_xid_errors_total`의 `xid="79"` 줄은 2다

#### Scenario: GPU가 없는 노드

- **WHEN** GPU를 재지 않는 노드를 긁는다
- **THEN** 본문에 노드 GPU 지표의 줄과 HELP·TYPE이 없다

### Requirement: Prometheus는 VM이 쓰는 GPU의 값을 낸다

API는 이 노드에서 도는 VM의 마지막 표본에 있는 GPU마다 `orbivisor_vm_gpu_utilization_ratio`(0~1)와 `orbivisor_vm_gpu_memory_used_bytes`를 레이블 `vm_id`·`gpu`·`pool`·`profile`로 내고,
VM 이름은 붙이지 않아야 한다(SHALL).

#### Scenario: 통째 넘긴 GPU

- **GIVEN** VM이 풀 `pt`의 `0000:41:00.0`을 통째로 받았고 게스트 지표의 사용률이 50 %다
- **WHEN** 그 노드를 긁는다
- **THEN** `orbivisor_vm_gpu_utilization_ratio{vm_id="<VM id>",gpu="0000:41:00.0",pool="pt",profile=""} 0.5`가 있다

#### Scenario: 잰 값이 없는 VM

- **GIVEN** 통째 넘긴 GPU를 받은 VM의 `gpu_guest_metrics`가 꺼져 있다
- **WHEN** 그 노드를 긁는다
- **THEN** 그 VM의 `orbivisor_vm_gpu_*` 줄이 없다

### Requirement: gpu_xid는 지난 1시간의 치명 Xid를 본다

노드는 `gpu_xid` 조건을, GPU의 `xids`에 마지막으로 본 때가 지금부터 1시간 안인 `critical_set`의 번호(비었으면 48·63·64·74·79·92·94·95)가 있을 때 참으로 하고 가장
최근 번호를 값으로 해야 한다(SHALL).

#### Scenario: 치명 Xid가 났다

- **GIVEN** `critical_set`이 빈 `gpu_xid` 규칙이 있다
- **WHEN** 1분 앞서 `0000:41:00.0`에 Xid 79가 났다
- **THEN** 그 GPU에 경보가 울리고 값은 79다

#### Scenario: 표에 없는 번호

- **WHEN** Xid 13만 났다
- **THEN** 빈 `critical_set`의 규칙은 울리지 않고 `critical_set: [13]`인 규칙은 값 13으로 울린다

#### Scenario: 1시간이 지났다

- **WHEN** 마지막 Xid 79를 본 지 1시간이 넘었다
- **THEN** 조건은 거짓이다

### Requirement: gpu_ecc_uncorrectable은 비정정 오류가 하나라도 있으면 참이다

노드는 `gpu_ecc_uncorrectable` 조건을 드라이버를 올린 뒤의 비정정 ECC 오류 수가 0보다 클 때 참으로 하고, 그 수를 값으로 해야 한다(SHALL).

#### Scenario: 비정정 오류 셋

- **WHEN** GPU의 `ecc_uncorrected`가 3이다
- **THEN** 조건은 참이고 값은 3이다

#### Scenario: ECC를 알리지 않는 GPU

- **WHEN** GPU 표본에 `ecc_uncorrected`가 없다
- **THEN** 값을 모르는 것으로 보고 새로 울리지 않는다

### Requirement: gpu_temperature의 문턱은 장치의 최대 동작 온도를 따른다

노드는 `gpu_temperature` 조건을 GPU 온도가 문턱을 넘을 때 참으로 하고, 문턱은 `celsius`, 없으면 NVML 최대 동작 온도에서 5 °C를 뺀 값, 그것도 모르면 85 °C로
해야 한다(SHALL).

#### Scenario: 장치가 최대 온도를 알린다

- **GIVEN** `celsius`가 없는 규칙이고 GPU의 `max_temp_c`가 83이다
- **WHEN** 온도가 80 °C다
- **THEN** 문턱은 78 °C이고 조건은 참이다

#### Scenario: 최대 온도를 모르는 장치

- **GIVEN** `celsius`가 없는 규칙이고 GPU 표본에 `max_temp_c`가 없다
- **WHEN** 온도가 80 °C다
- **THEN** 문턱은 85 °C이고 조건은 거짓이다

#### Scenario: 규칙이 문턱을 정한다

- **GIVEN** `celsius: 90`인 규칙이고 `max_temp_c`는 83이다
- **WHEN** 온도가 80 °C다
- **THEN** 조건은 거짓이다

### Requirement: 세 조건은 노드가 GPU마다 따로 본다

노드는 `gpu_xid`·`gpu_ecc_uncorrectable`·`gpu_temperature`를 자기가 알린 물리 GPU마다 평가해, 대상은 노드이고 `subject.component`가 PCI 주소인 경보로 내야 한다(SHALL).

#### Scenario: 한 GPU만 이상하다

- **GIVEN** 노드 `node1`이 GPU 둘을 알렸고 `0000:41:00.0`에만 치명 Xid가 났다
- **WHEN** 규칙을 평가한다
- **THEN** 경보는 하나이고 대상은 `node1`, `component`는 `0000:41:00.0`이다

#### Scenario: 이번에 재지 못한 GPU

- **GIVEN** 경보가 울리는 GPU가 다음 표본에 없다(통째로 넘겼거나 읽기에 실패했다)
- **WHEN** 규칙을 평가한다
- **THEN** 값을 모르는 것으로 보고 경보의 단계를 그대로 둔다

#### Scenario: 울리던 GPU가 목록에서 빠진다

- **GIVEN** `0000:41:00.0`에 `gpu_xid` 경보가 울리고 있다
- **WHEN** 노드의 `status.gpus`에서 `0000:41:00.0`이 빠진 뒤 규칙을 평가한다
- **THEN** 그 경보는 해제 알림 없이 활성 경보에서 빠진다

#### Scenario: 가상 기능

- **WHEN** SR-IOV VF(`vf_of`가 있는 장치)가 목록에 있다
- **THEN** VF는 평가하지 않는다

#### Scenario: 유지 보수 중인 노드

- **WHEN** 노드가 유지 보수에 들어간다
- **THEN** 세 조건을 보지 않고 울리던 경보는 알림 없이 뺀다

### Requirement: GPU 조건은 모든 노드가 알 때 범위 안의 값으로만 받는다

API는 GPU 조건의 경보 규칙을 기능 `gpu`를 알리지 않은 노드가 하나라도 있으면 409 `cluster_upgrading`으로, `celsius`가 1~150 밖이거나 `critical_set`이 64개를 넘으면
400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 문턱이 범위를 넘는다

- **WHEN** `{"kind": "gpu_temperature", "celsius": 500}`인 규칙을 만든다
- **THEN** 400 `invalid_request`다

#### Scenario: 옛 판 노드가 남아 있다

- **WHEN** 기능 `gpu`를 알리지 않은 노드가 있는 클러스터에서 `gpu_xid` 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 노드 GPU 탭은 고른 장치의 차트 넷을 보인다

웹 화면은 노드 상세의 GPU 탭에서 고른 장치 하나의 기록만 묻고, 그것으로 사용률·메모리·온도·전력 차트를 그려야 한다(SHALL).

#### Scenario: 장치를 고른다

- **GIVEN** 노드 `n1`이 `0000:41:00.0`과 `0000:42:00.0`을 알렸다
- **WHEN** GPU 탭을 연다
- **THEN** `0000:41:00.0`의 기록만 묻고 차트 넷을 그린다
- **AND** 장치 고르기에서 `0000:42:00.0`을 고르면 그 장치의 기록을 묻는다

### Requirement: VM GPU 탭은 보일 값이 있을 때만 차트를 묻는다

웹 화면은 VM GPU 탭에서 할당이 없거나, 할당이 모두 통째 넘긴 GPU인데 `gpu_guest_metrics`가 꺼져 있으면 기록을 묻지 않고, 할당이 모두 통째 넘긴 GPU이면
게스트 지표를 켜고 끄는 스위치를 `vm.config` 권한이 있는 사용자에게만 보여야 한다(SHALL).

#### Scenario: vGPU를 쓰는 VM

- **WHEN** vGPU 할당이 있는 VM의 GPU 탭을 연다
- **THEN** 그 VM의 GPU 기록을 묻고 사용률, 메모리, 인코더·디코더 차트를 그린다

#### Scenario: 할당이 없는 VM

- **GIVEN** GPU를 청했지만 꺼져 있어 할당이 없는 VM이다
- **WHEN** GPU 탭을 연다
- **THEN** 기록을 묻지 않고, 차트 자리에 VM이 도는 동안 지표가 보인다는 글이 있다

#### Scenario: 기록을 읽지 못한다

- **WHEN** vGPU를 쓰는 VM의 기록 조회가 409 `cluster_upgrading`으로 실패한다
- **THEN** 차트 자리에 그 오류의 글이 보인다

#### Scenario: 게스트 지표를 켠다

- **GIVEN** 통째 넘긴 GPU만 쓰고 게스트 지표가 꺼진 VM이다
- **WHEN** GPU 탭을 열면 호스트에서 보이지 않으니 게스트 지표를 켜라는 안내가 있고, 그 아래 스위치를 켠다
- **THEN** 다른 스펙 칸을 그대로 둔 채 `gpu_guest_metrics`가 참인 `PUT /vms/{key}`를 보낸다

#### Scenario: 권한이 없다

- **WHEN** `vm.config`가 없는 사용자가 같은 탭을 연다
- **THEN** 안내만 있고 스위치는 없다

### Requirement: 홈 GPU 카드는 평균 사용률과 GPU 경보 수를 보인다

웹 화면은 루트의 `cluster.read`가 있는 사용자의 홈에 GPU를 알린 노드가 있을 때만 GPU 카드를 두고, 최근 표본에 사용률이 있는 GPU의 평균과 GPU 조건(`gpu_*`)
경보의 수를 보여야 한다(SHALL).

#### Scenario: GPU 노드가 있다

- **GIVEN** 사용률을 아는 GPU의 평균이 50 %이고 GPU 경보 하나가 울린다
- **WHEN** 홈을 연다
- **THEN** 카드에 `50 %`와 GPU 경보 1건이 보인다

#### Scenario: GPU 노드가 없다

- **WHEN** GPU를 알린 노드가 없는 클러스터의 홈을 연다
- **THEN** GPU 카드가 없고 GPU API를 부르지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드는 자기가 알린 GPU만 잰다 | `crates/orbivisord/src/metrics/gpu.rs::read` `crates/orbivisord/src/metrics/sampler.rs::tick` | — | 코드 (실기 미확인) |
| NVIDIA GPU는 NVML로 잰다 | `crates/orbivisor-driver/src/gpu/nvml.rs::sample` `crates/orbivisor-driver/src/gpu/mod.rs::open_nvml` `crates/orbivisord/src/metrics/gpu.rs::gpu_sample` | — | 코드 (실기 미확인) |
| NVIDIA가 아닌 장치는 sysfs로 잰다 | `crates/orbivisor-driver/src/gpu/sysfs_metrics.rs::read` `crates/orbivisord/src/metrics/gpu.rs::read` | `crates/orbivisor-driver/tests/gpu.rs::sysfs_metrics_of_amd_and_intel` `crates/orbivisor-driver/tests/gpu_models.rs::npu_hwmon_metrics` | 시험 (실기 미확인) |
| NVML이 막히면 답하지 못한 GPU만 표본에서 뺀다 | `crates/orbivisord/src/metrics/gpu.rs::read` `crates/orbivisord/src/metrics/sampler.rs::tick` `crates/orbivisor-driver/src/gpu/timed.rs::call` | `crates/orbivisord/src/metrics/gpu.rs::no_gpus_read_nothing_and_a_stuck_nvml_is_dropped` `crates/orbivisor-driver/src/gpu/timed.rs::a_stuck_call_is_cut_at_the_limit` | 시험 (실기 미확인) |
| Xid는 GPU와 번호마다 센다 | `crates/orbivisord/src/metrics/gpu.rs::read` `crates/orbivisor-driver/src/gpu/nvml.rs::xid_events` | `crates/orbivisord/src/metrics/gpu.rs::reads_samples_links_vgpus_and_counts_xids` | 시험 (실기 미확인) |
| vGPU 값은 할당으로 VM에 잇는다 | `crates/orbivisord/src/metrics/gpu.rs::link_vms` `crates/orbivisor-driver/src/gpu/nvml.rs::vgpu_samples` | `crates/orbivisord/src/metrics/gpu.rs::reads_samples_links_vgpus_and_counts_xids` | 시험 (실기 미확인) |
| 게스트 GPU 지표는 켠 VM에서만 읽는다 | `crates/orbivisor-reconciler/src/worker.rs::poll_guest` `crates/orbivisor-reconciler/src/worker.rs::poll_guest_gpus` `crates/orbivisor-reconciler/src/guest.rs::GPU_GUEST_INTERVAL` | `crates/orbivisor-reconciler/tests/gpu.rs::guest_gpu_metrics_come_from_nvidia_smi_in_the_guest` | 시험 (실기 미확인) |
| 게스트 값은 통째 넘긴 할당의 차례로 붙인다 | `crates/orbivisor-reconciler/src/guest.rs::parse_nvidia_smi` | `crates/orbivisor-reconciler/src/guest.rs::parses_nvidia_smi_lines_onto_the_passthrough_assignments` | 시험 (실기 미확인) |
| 오래된 게스트 값은 싣지 않는다 | `crates/orbivisord/src/guest.rs::GUEST_GPU_MAX_AGE` `crates/orbivisord/src/guest.rs::guest_gpus` `crates/orbivisor-reconciler/src/worker.rs::forget_guest` | — | 코드 |
| 표본의 GPU 칸은 잰 GPU만 담는다 | `crates/orbivisor-types/src/metrics.rs::NodeSample` `crates/orbivisord/src/metrics/gpu.rs::read` `crates/orbivisord/src/metrics/sampler.rs::attach_gpus` `crates/orbivisor-api/src/prometheus.rs::snapshot` | `crates/orbivisord/src/metrics/gpu.rs::reads_samples_links_vgpus_and_counts_xids` `crates/orbivisord/src/metrics/gpu.rs::samples_without_gpus_keep_their_bytes` | 시험 |
| GPU마다 기록 파일을 따로 둔다 | `crates/orbivisor-types/src/metrics.rs::GPU_FIELDS` `crates/orbivisord/src/metrics/history.rs::flush` `crates/orbivisord/src/metrics/rrd.rs::gpu_path` | `crates/orbivisord/src/metrics/history.rs::gpu_points_are_written_apart_and_read` `crates/orbivisord/src/metrics/history.rs::a_node_without_gpus_writes_the_same_files` | 시험 |
| VM의 GPU 기록은 모든 GPU의 합이다 | `crates/orbivisor-types/src/metrics.rs::vm_gpu_values` `crates/orbivisor-types/src/metrics.rs::VM_GPU_FIELDS` `crates/orbivisord/src/metrics/history.rs::flush` | — | 코드 |
| 목록에서 빠진 GPU의 기록은 두 차례 뒤에 지운다 | `crates/orbivisord/src/metrics/history.rs::scan` `crates/orbivisord/src/metrics/history.rs::gpu_gone` `crates/orbivisord/src/metrics/history.rs::remove_gone` | `crates/orbivisord/src/metrics/history.rs::gpu_files_follow_the_node_list_and_the_vm` | 시험 |
| VM GPU 기록은 VM을 따라간다 | `crates/orbivisord/src/metrics/history.rs::scan` `crates/orbivisord/src/metrics/history.rs::receive` | `crates/orbivisord/src/metrics/history.rs::gpu_files_follow_the_node_list_and_the_vm` `crates/orbivisord/src/metrics/history.rs::gpu_points_are_written_apart_and_read` | 시험 |
| 노드 GPU 기록은 그 GPU를 잰 노드에 묻는다 | `crates/orbivisor-api/src/metrics_history.rs::get_gpu_history` `crates/orbivisord/src/metrics/history.rs::series` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/gpu/mod.rs::is_pci_address` | — | 코드 |
| VM GPU 기록은 VM의 주인 노드에 묻는다 | `crates/orbivisor-api/src/metrics_history.rs::get_vm_gpu_history` `crates/orbivisor-api/src/metrics_history.rs::owner` `crates/orbivisord/src/metrics/history.rs::series` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | — | 코드 |
| GPU 기록을 모르는 노드에는 묻지 않는다 | `crates/orbivisor-api/src/metrics_history.rs::require_gpu` | — | 코드 |
| CLI는 GPU 하나의 기록을 요약한다 | `crates/orbivisorctl/src/gpu.rs::node_gpu` `crates/orbivisorctl/src/metrics.rs::history_table` `crates/orbivisor-types/src/metrics_math.rs::choose_tier` | `crates/orbivisorctl/src/gpu.rs::node_gpu_history_summarises_one_gpu` `crates/orbivisorctl/src/metrics.rs::history_tables_show_each_field_with_units` | 시험 |
| Prometheus는 노드 GPU의 지금 값을 기본 단위로 낸다 | `crates/orbivisor-api/src/prometheus.rs::gpu_families` `crates/orbivisor-api/src/prometheus.rs::snapshot` | `crates/orbivisor-api/src/prometheus.rs::renders_gpu_lines` | 시험 |
| Prometheus는 GPU 오류를 누적 수로 낸다 | `crates/orbivisor-api/src/prometheus.rs::gpu_families` | `crates/orbivisor-api/src/prometheus.rs::renders_gpu_lines` | 시험 |
| Prometheus는 VM이 쓰는 GPU의 값을 낸다 | `crates/orbivisor-api/src/prometheus.rs::vm_gpu_families` `crates/orbivisor-api/src/prometheus.rs::snapshot` | `crates/orbivisor-api/src/prometheus.rs::renders_gpu_lines` | 시험 |
| gpu_xid는 지난 1시간의 치명 Xid를 본다 | `crates/orbivisor-types/src/alert.rs::observe_gpu` `crates/orbivisor-types/src/alert.rs::CRITICAL_XIDS` `crates/orbivisor-types/src/alert.rs::GPU_XID_WINDOW_MS` | `crates/orbivisor-types/src/alert.rs::gpu_conditions` `crates/orbivisor-api/tests/alerts.rs::gpu_xid_and_missing_gpus_raise_alerts` | 시험 |
| gpu_ecc_uncorrectable은 비정정 오류가 하나라도 있으면 참이다 | `crates/orbivisor-types/src/alert.rs::observe_gpu` | `crates/orbivisor-types/src/alert.rs::gpu_conditions` | 시험 |
| gpu_temperature의 문턱은 장치의 최대 동작 온도를 따른다 | `crates/orbivisor-types/src/alert.rs::observe_gpu` `crates/orbivisor-types/src/alert.rs::GPU_TEMP_FALLBACK_C` | `crates/orbivisor-types/src/alert.rs::gpu_conditions` | 시험 |
| 세 조건은 노드가 GPU마다 따로 본다 | `crates/orbivisor-api/src/alerts/engine.rs::observe` `crates/orbivisor-api/src/alerts/engine.rs::step_node_alerts` | `crates/orbivisor-api/tests/alerts.rs::gpu_xid_and_missing_gpus_raise_alerts` | 시험 |
| GPU 조건은 모든 노드가 알 때 범위 안의 값으로만 받는다 | `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::validate` `crates/orbivisor-types/src/alert.rs::is_gpu` | — | 코드 |
| 노드 GPU 탭은 고른 장치의 차트 넷을 보인다 | `web/src/gpu/NodeGpuTab.tsx::NodeGpuTab` `web/src/gpu/GpuCharts.tsx::GPU_CHARTS` `web/src/gpu/api.ts::useGpuHistory` | `web/src/gpu/NodeGpuTab.test.tsx` | 시험 |
| VM GPU 탭은 보일 값이 있을 때만 차트를 묻는다 | `web/src/gpu/VmGpuTab.tsx::VmGpuTab` `web/src/gpu/VmGpuTab.tsx::GuestMetrics` `web/src/gpu/GpuCharts.tsx::VM_GPU_CHARTS` `web/src/gpu/GpuCharts.tsx::GpuCharts` | `web/src/gpu/VmGpuTab.test.tsx` | 시험 |
| 홈 GPU 카드는 평균 사용률과 GPU 경보 수를 보인다 | `web/src/gpu/use/GpuWidget.tsx::GpuWidget` `web/src/dashboard/layout.ts::withGpuCard` `web/src/gpu/use/gate.ts::hasGpus` `web/src/pages/DashboardPage.tsx::DashboardPage` | `web/src/gpu/use/GpuWidget.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-08-gpu-design.md` §10과 계획 94의 94-6이 표본·기록·Prometheus·경보 조건을 만들고, 94-7이 기록 API의 권한과 CLI,
    94-8이 노드·VM GPU 탭과 홈 카드를 만들었다. 계획 95가 sysfs 읽기를 NVIDIA가 아닌 모든 장치(NPU 포함)로 넓혔다.
  - 94-6의 실행 기록이 설계와 다르게 한 것을 적었다: 레이블 `vm` 대신 `vm_id`, VM 줄의 레이블 `gpu`, ECC는 드라이버를 올린 뒤의 누적, 온도는 5분 평균 대신
    기본 규칙의 `for_secs` 300, 팬·메모리 클럭·PCIe·스로틀·MIG 인스턴스별 메모리·GPM은 읽지 않음, 진짜 NVML의 Xid는 Linux에서만.
- **실기 확인**: `docs/guide/gpu.md` 한계 절이 진짜 GPU·NPU로 확인하지 않았고 sysfs·NVML의 모양을 가짜 트리와 가짜 NVML로만 시험했다고 적었다. 장치와 게스트에서
  값을 읽는 요구사항에만 `(실기 미확인)`을 붙였다. 경보와 Prometheus의 시험도 손으로 만든 표본을 쓴다.
- **문서와 코드의 차이**:
  - 설계 §17 위험 표, 계획 94-6(할 일과 실행 기록), `crates/orbivisord/src/metrics/gpu.rs`와 `crates/orbivisord/src/metrics/sampler.rs`의 주석 — Xid 사건을 1초 기다려 받는다 —
    `XID_WAIT_MS`는 0이라 기다리지 않고 쌓인 사건만 가져온다(설계 §10.1의 "1초 넘게 막지 않음"과는 어긋나지 않는다).
  - 설계 §10.1과 계획 94-6의 할 일 — vGPU 인스턴스를 mdev UUID나 VF 주소로 VM에 잇는다 — mdev UUID나 NVML이 아는 VM id로 잇고 VF 주소는 보지 않는다(안내서와 계획의
    실행 기록은 코드와 같다).
  - `crates/orbivisor-types/src/metrics.rs`의 `VmGpuSample.instance` 주석(API 설명에도 나온다) — mdev UUID 또는 VF 주소다 — mdev UUID가 없으면 NVML 인스턴스 번호다.
  - `docs/guide/gpu.md` 차트와 기록 — NVML 호출이 2초를 넘으면 표본을 버리고 `gpus.error`를 쓴다 — 측정기는 표본만 버리고 오류를 디버그 로그에만 남긴다. `gpus.error`는
    장치를 찾는 쪽(`gpu-inventory`)이 자기 호출에서 만난 오류를 쓴다. 둘이 같은 NVML 스레드를 쓰므로 막힘이 이어지면 다음 찾기가 같은 오류를 만난다.
  - 설계 §10.4 — Xid 79의 알림에 노드를 다시 시작하라는 말을 붙인다 — 알림에는 값 79만 있고 그 안내는 없다(안내서의 표에만 있다).
  - 설계 §10.4 — 비정정 ECC가 늘면 critical이다 — 수가 늘지 않아도 드라이버를 올린 뒤의 수가 0보다 크면 계속 참이다(안내서는 코드와 같다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - NVML이 막히면 답하지 못한 GPU만 표본에서 뺀다: "GPU 목록을 받지 못한다", "둘째 GPU를 읽다가 막힌다", "막혀도 나머지 지표는 남는다"(시험은 GPU 하나짜리 측정기만 본다). "막힌 호출이 끝났다"는 NVML이
    다시 답하는 것까지만 시험이 있다. 시험은 제한을 100 ms로 줄여 본다.
  - Xid는 GPU와 번호마다 센다: "노드 프로세스를 다시 시작한다", 거듭 난 뒤 `last_t`가 나중 표본의 때로 바뀌는 것.
  - vGPU 값은 할당으로 VM에 잇는다: "통째 넘긴 GPU", 값의 `address`와 `source`, `dec_util`.
  - VM GPU 기록은 VM을 따라간다: 새 주인이 꺼져 있을 때, 받은 쪽이 이미 가진 기록과 합치는 것.
  - gpu_xid는 지난 1시간의 치명 Xid를 본다: 맞는 번호가 둘일 때 가장 최근 것을 값으로 하는 것.
  - 게스트 GPU 지표는 켠 VM에서만 읽는다: "에이전트 채널이 없는 VM", "게스트에 NVIDIA 드라이버가 없다", 30초 간격, Windows의 `nvidia-smi.exe`를 고르는 것(이름만 시험이 있다).
  - 표본의 GPU 칸은 잰 GPU만 담는다: "GPU 하나만 읽지 못한다", "통째로 넘긴 GPU", `GET /nodes/{key}/metrics`로 읽는 것(시험은 측정기의 결과와 표본 JSON을 본다).
    통째 넘긴 GPU를 NVML이 정말 답하지 않는지는 저장소 밖의 사실이고 안내서가 호스트는 사용률을 못 본다고 적었다.
  - 목록에서 빠진 GPU의 기록은 두 차례 뒤에 지운다: 리더에게 확인하지 못한 차례에 지우지 않는 것.
  - CLI는 GPU 하나의 기록을 요약한다: "범위를 주지 않는다", JSON 출력. `node_gpu_history_summarises_one_gpu`의 가짜 답은 1분 층인데 백분위가 정확하다고 적혀 있어 `~` 없는
    머리를 단언한다. 서버는 5초 층이 아니면 늘 근사로 답하므로 실제로는 나오지 않는 답이다. `~`가 붙는 머리는 `history_tables_show_each_field_with_units`가 본다.
  - Prometheus는 노드 GPU의 지금 값을 기본 단위로 낸다: "어느 풀에도 들지 않은 GPU", "모르는 값". 시험은 만들어 둔 값을 글로 그리는 것만 보고 모델·풀 이름을 붙이는 길은 보지 않는다.
  - Prometheus는 VM이 쓰는 GPU의 값을 낸다: "잰 값이 없는 VM".
  - gpu_ecc_uncorrectable은 비정정 오류가 하나라도 있으면 참이다: "ECC를 알리지 않는 GPU", "비정정 오류 셋"의 값 3(시험은 참인 것만 단언한다).
  - 세 조건은 노드가 GPU마다 따로 본다: "이번에 재지 못한 GPU", "울리던 GPU가 목록에서 빠진다", "가상 기능", "유지 보수 중인 노드". 시험은 장치 하나의 `component`만 보고, 세 조건 가운데 경보 엔진을 지나는 것은 `gpu_xid`뿐이다(ECC·온도 경보는 셈만 시험한다).
  - VM GPU 탭은 보일 값이 있을 때만 차트를 묻는다: "할당이 없는 VM", "vGPU를 쓰는 VM"의 사용률·메모리 차트, "게스트 지표를 켠다"에서 `gpus` 밖의 칸이 그대로인 것, 스위치로 끄기.
  - 홈 GPU 카드는 평균 사용률과 GPU 경보 수를 보인다: `cluster.read`가 없는 사용자의 홈.
- **근거가 `코드`인데 일부만 보는 시험이 있는 것**: NVML은 드라이버가 없는 호스트에서 열지 못하는 것과 버스 id 바꾸기만 시험이 있고
  (`crates/orbivisor-driver/src/gpu/nvml.rs::opening_without_the_driver_is_none`, `crates/orbivisor-driver/src/gpu/nvml.rs::parses_bus_ids_and_mig_names`) 값과 단위는 없다. GPU 조건을 받는 검사는
  `crates/orbivisor-types/src/alert.rs::gpu_conditions`가 `celsius` 500의 거절만 단언하고 HTTP 상태, 409, 64개 상한은 없다. VM GPU 합은 GPU 하나짜리 VM만 시험한다.
  알린 GPU만 재는 것은 `crates/orbivisord/src/metrics/gpu.rs::no_gpus_read_nothing_and_a_stuck_nvml_is_dropped`가 목록이 없는 노드의 결과가 빈 것만 단언한다(가짜 NVML이 오류를 돌려주므로 NVML을 불러도 결과가
  같다).
- **다루지 않는 것**:
  - GPU를 찾고 준비를 점검하는 것, `status.gpus`와 그 오류, `GET /gpus`의 표(그 표에 붙는 최근 표본 포함), 기능 `gpu`, GPU를 알린 노드에만 GPU 탭을 두는 것과 탭의 점검·MIG
    그림, NVML 호출의 2초 제한과 그 오류 글과 막힌 동안의 다음 호출이 곧바로 실패하는 것 — `gpu-inventory`
  - `gpu_missing`·`gpu_pool_exhausted`, `orbivisor_gpu_pool_*`, 풀 관리와 자리 통계, GPU 화면 `/gpu` — `gpu-pools`
  - VM의 GPU 청구와 할당이 서고 풀리는 규칙, `orbivisor_gpu_assigned`, `vm gpu`(이 명령이 붙이는 GPU 기록 요약 포함), GPU를 청했거나 받은 VM에만
    GPU 탭을 두는 것과 탭의 청구·할당 표 — `vm-gpus`
  - `gpu_guest_metrics` 칸을 받는 조건 — `gpu-inventory`
  - 5초 표본의 틀과 노드·VM 지표 조회 — `metrics`, 기록의 층·보존·범위·점 수·`node_unreachable` — `metrics-history`, `GET /metrics`의 권한·켜기·캐시와 리더만 내는 지표 — `prometheus`
  - 추정 전력에 GPU 전력을 더하는 것 — `energy`(GPU를 더하지 않는 지금 W의 결함 의심도 그 스펙에 있다)
  - 규칙의 공통 칸과 조건 트리(GPU 조건을 거절하는 것 포함) — `alert-rules`, 울림과 풀림·무음·알림과 볼 대상이 없어진 경보를 빼는 공통 규칙 — `alerts`, 기본 규칙 `default-gpu-*` — `alert-defaults`
  - 게스트 에이전트의 연결과 정보 — `guest-agent`, 사용량의 GPU 시간 — `usage-metering`·`usage-reports`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: NVML이 장치 하나에 오류를 답하면 그 노드의 모든 NVIDIA GPU가 표본에서 빠지고 Xid도 읽지 않는다. 지금 동작 — 장치 목록 읽기는 장치 하나의 핸들이나 PCI 정보가
    오류이면 통째로 실패하고, 목록이 비면 Xid 사건을 가져오지 않는다. 그러면 `gpu_xid`는 모든 GPU에서 값을 모르는 것으로 보고 새로 울리지 않는다. 목록 뒤에 그 GPU의 핸들만
    얻지 못하면(두 호출 사이에 떨어졌거나 시간 제한) Xid는 세지만 실을 표본이 없어 그 GPU의 `gpu_xid`만 모름이 된다. 핸들을 얻으면 값이 모두 오류여도 빈 칸의 표본에 Xid가 실려
    울린다. 의심하는 까닭 — 치명 표의 79는 GPU가 버스에서 떨어진 사건이라 바로 그 GPU의 호출이 실패할 수 있는 때이고, 멀쩡한 GPU의 지표까지 끊긴다. 측정기의 머리 주석은 읽지 못한
    GPU를 이번 표본에서 뺀다고만 적었다. 떨어진 GPU에 NVML이 실제로 무엇을 답하는지는 저장소 밖의 사실이라 확인하지 못했다. 앵커 — `crates/orbivisor-driver/src/gpu/nvml.rs::gpus`,
    `crates/orbivisor-driver/src/gpu/nvml.rs::sample`, `crates/orbivisord/src/metrics/gpu.rs::read`, `crates/orbivisor-types/src/alert.rs::observe_gpu`.
  - 결함 의심: 장치 번호를 얻지 못한 Xid 사건은 흔적 없이 버린다. 지금 동작 — 사건의 장치 번호 읽기가 실패하면 있을 수 없는 번호를 넣고, 측정기는 맞는 GPU가 없어 로그 없이
    지나간다. 의심하는 까닭 — 치명 사건을 받고도 세지도 알리지도 않는다. 떨어진 GPU에서 번호 읽기가 실패하는지는 저장소 밖의 사실이다. 앵커 —
    `crates/orbivisor-driver/src/gpu/nvml.rs::xid_events`, `crates/orbivisord/src/metrics/gpu.rs::read`.
  - 결함 의심: Xid 사건을 받을 GPU의 목록을 처음 한 번만 만든다. 지금 동작 — 처음 읽을 때 있던 GPU만 넣고, 지원하지 않는다는 답이 아닌 오류로 만들기가 실패하면 그 오류를 기억해
    `orbivisord`를 다시 시작할 때까지 Xid를 받지 못한다. 처음 읽은 뒤에 NVML에 나타난 GPU의 Xid도 받지 못한다. 의심하는 까닭 — 처음의 잠깐 오류 하나로 `gpu_xid`가 조용히 꺼지고
    흔적은 디버그 로그뿐이다. VM에 넘겼다가 돌려받은 GPU를 NVML이 어떻게 다루는지는 저장소 밖의 사실이다. 앵커 — `crates/orbivisor-driver/src/gpu/nvml.rs::event_set`,
    `crates/orbivisor-driver/src/gpu/nvml.rs::xid_events`.
  - 결함 의심: NVML 호출이 제한 시간과 거의 같은 때에 끝나면 막힌 호출이 없는데도 막힘 표시가 남을 수 있다. 지금 동작 — 기다리던 쪽이 시간이 지났다고 판단한 뒤 표시를 켜기 전에 일
    스레드가 호출을 마치고 표시를 끄면, 켜진 표시를 끌 호출이 다시 없어 `orbivisord`를 다시 시작할 때까지 모든 NVML 호출이 곧바로 실패한다. 의심하는 까닭 — 머리 주석은 막힌 호출이
    끝날 때까지만 실패한다고 적었다. 틈은 아주 좁다. 장치 찾기(`gpu-inventory`)도 같은 NVML을 쓴다. 앵커 — `crates/orbivisor-driver/src/gpu/timed.rs::call`,
    `crates/orbivisor-driver/src/gpu/timed.rs::with_limit`.
  - 결함 의심: 한 VM이 같은 물리 GPU의 vGPU 둘을 쓰면 Prometheus에 레이블이 같은 줄이 둘 나온다. 지금 동작 — `orbivisor_vm_gpu_*`의 레이블은 `vm_id`·`gpu`·`pool`·`profile`뿐이고
    인스턴스를 가르는 레이블이 없다. `profile`은 주소가 같은 첫 할당의 것을 붙이므로 프로필이 다르면(MIG 바탕 vGPU) 둘째 값의 이름이 틀린다. `orbivisor_gpu_assigned`도 같은
    줄이 겹친다(`vm-gpus`). 의심하는 까닭 — 표본에는 `instance`가 있어 값이 갈리는데 글로 낼 때 사라지고, 자리 셈은 같은 형식이 있는 GPU를 먼저 채우므로 `count: 2`인 vGPU
    청구는 자리가 있으면 한 GPU로 간다. 겹친 줄을 긁는 쪽이 어떻게 다루는지는 확인하지 않았다. 앵커 — `crates/orbivisor-api/src/prometheus.rs::vm_gpu_families`, `crates/orbivisor-api/src/prometheus.rs::snapshot`, `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits`.
  - 결함 의심: 한 VM이 서로 다른 GPU에서 vGPU를 둘 받으면 값에 붙는 `address`가 서로 바뀔 수 있다. 지금 동작 — NVML이 인스턴스의 VM id를 답하면 mdev 할당이든 아니든 GPU 주소와 mdev
    UUID를 견주지 않고 아직 잇지 않은 첫 인스턴스를 고르고, 값의 `address`에는 할당의 주소를 쓴다. 할당의 차례가 NVML의 GPU 차례와 다르면 바뀐다. VM의 합은 맞고 GPU마다의 값과
    Prometheus의 `gpu`·`pool`·`profile`만 틀린다. 의심하는 까닭 — 같은 함수의 주석은 mdev는 같은 물리 GPU의 같은 UUID로 찾는다고 적었다. mdev 인스턴스에도 NVML이 VM id를 답하는지는
    저장소 밖의 사실이다. 앵커 — `crates/orbivisord/src/metrics/gpu.rs::link_vms`.
  - 결함 의심: 홈 GPU 카드가 아직 울리지 않은 경보까지 울리는 경보로 센다. 지금 동작 — `GET /alerts`는 `for_secs`를 기다리는 `pending` 경보도 돌려주는데 카드는 상태를 보지 않고 조건
    이름이 `gpu_`로 시작하는 경보를 모두 센다. 기본 온도 규칙은 300초를 기다리므로 그동안에도 1건으로 보인다. 의심하는 까닭 — 카드의 영어 문구가 `GPU alert firing`이고 코드의 변수
    이름도 `firing`이다. 시험의 경보는 모두 `firing`이다. 앵커 — `web/src/gpu/use/GpuWidget.tsx::GpuWidget`, `crates/orbivisor-api/src/alerts/mod.rs::list_alerts`.
  - 의문: 폴더로 노드를 맡은 사용자는 노드 GPU의 지금 값은 보지만 기록은 보지 못한다. `GET /nodes/{key}/metrics`와 `GET /nodes/{key}/metrics/history`는 그 노드의 읽기 권한이면 되고 앞의
    답에 `gpus`가 들어 있지만, `GET /metrics/gpu/{key}/{address}`는 루트의 `cluster.read`를 요구해 403이다. 그 사용자에게도 GPU 탭은 보인다. 권한표의 주석은 GPU 지표를 노드
    읽기라고 적었지만, 노드 폴더 설계(`docs/superpowers/specs/2026-12-12-node-folders-design.md`)는 노드 기록 등을 뺀 나머지 노드 읽기를 루트에 둔다고 했고 GPU 기록은 이름을 들지 않아
    의도인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-api/src/metrics_history.rs::get_gpu_history`.
  - 의문: `orbivisord`를 다시 시작하면 Xid 수가 0이 되므로, 1시간이 지나지 않았어도 `gpu_xid`가 거짓이 되어 울리던 경보가 풀린다. 안내서는 수가 0부터라고만 적고 경보가 풀리는 것은
    적지 않았다. 의도인지 정하지 못했다. 앵커 — `crates/orbivisord/src/metrics/gpu.rs::GpuReader`, `crates/orbivisor-types/src/alert.rs::observe_gpu`.
  - 의문: 게스트 줄과 할당을 잇는 것은 게스트가 보는 GPU 차례가 붙인 차례와 같다는 주석의 가정에 기댄다. 실제 게스트에서 확인했다는 기록이 없다. 앵커 —
    `crates/orbivisor-reconciler/src/guest.rs::parse_nvidia_smi`.
  - 이미 대장에 있는 것: `Q-1428`(`metrics`)과 같은 드러남이 `GET /metrics/vm-gpu/{key}`에도 있다. 조건 — VM은 읽을 수 있지만 노드는 볼 수 없는 사용자가 부르고, 주인 노드가 기능
    `gpu`를 모르거나(409) 답하지 않는다(503). 결과 — 오류 글에 노드 이름이 있다. 앵커 — `crates/orbivisor-api/src/metrics_history.rs::require_gpu`,
    `crates/orbivisor-api/src/metrics_history.rs::history_error`.
