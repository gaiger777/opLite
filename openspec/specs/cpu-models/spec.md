# cpu-models

> 기준 main `6f633c4b` (2026-12-24) · 도메인 compute · 계보 계획 63 · 안내서 `docs/guide/vms.md#cpu-모델과-플래그`

## Purpose

게스트가 보는 CPU(모델과 기능 플래그)를 VM마다 정한다. 노드의 CPU 카탈로그로 어느 노드가 어떤 CPU를 켤 수 있는지 판단하고, 켤 때 쓴 CPU를 기록해
옮길 때와 다시 켤 때 쓴다. VM을 만드는 사용자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 모든 노드가 cpu-models를 알릴 때만 새 CPU 값을 받는다

API는 `cpu-models`를 알리지 않은 노드가 하나라도 있으면 `host`·`max`가 아닌 모델이나 플래그가 든 VM과 설정 `cpu`의 변경을, 그 값을
노드 카탈로그와 맞춰 보기 전에 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** `cpu-models`를 알리지 않은 노드가 있다
- **WHEN** 모델 `x86-64-v3`·`cluster`·`Icelake-Server-v7`이나 `host`에 플래그 `-avx512vbmi`로 `POST /vms`를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `{"cpu": {"mask": ["avx512vbmi"]}}`로 `PATCH /settings`를 불러도 409 `cluster_upgrading`이다
- **AND** 루트 `cluster.admin`이 없는 사용자의 `+invtsc`는 권한을 먼저 보므로 403 `cpu_flag_restricted`다

#### Scenario: 플래그 없는 host와 max

- **WHEN** 모델 `host`나 `max`에 플래그 없이 VM을 만든다
- **THEN** 기능을 보지 않고 받는다

### Requirement: 모델은 노드 카탈로그의 버전 모델로 고정해 저장한다

API는 새로 정하거나 바꾼 QEMU 모델 이름을 VM의 아키텍처인 노드들이 알린 카탈로그에서 대소문자를 가리지 않고 찾아 버전 모델의 표기로 바꿔
저장하고, 찾지 못하거나 뜻이 하나로 정해지지 않으면 400으로 거절해야 한다(SHALL).

#### Scenario: 별칭과 대소문자

- **GIVEN** 노드의 카탈로그에서 `Icelake-Server`가 `Icelake-Server-v7`의 별칭이다
- **WHEN** 모델 `Icelake-Server`, 플래그 `-avx512vbmi`로 VM `web`을 만든다
- **THEN** 201이고 저장된 모델은 `Icelake-Server-v7`이다
- **AND** 감사 설명은 `vm create web cpu=Icelake-Server-v7 (from Icelake-Server) cpu.flags=-avx512vbmi`다
- **AND** `skylake-server-v5`는 `Skylake-Server-v5`로 저장된다

#### Scenario: 모르는 모델

- **WHEN** 어느 카탈로그에도 없는 `Icelake-Servr-v7`로 만든다
- **THEN** 400 `unknown_cpu_model`이고 `details.similar`는 비슷한 이름을 셋까지 담으며 첫 이름은 `Icelake-Server-v7`이다

#### Scenario: 노드마다 별칭의 뜻이 다르다

- **GIVEN** `Icelake-Server`가 한 노드에서는 `-v7`, 다른 노드에서는 `-v1`이다
- **WHEN** 모델 `Icelake-Server`로 만든다
- **THEN** 400 `cpu_model_ambiguous`이고 `details.candidates`는 `["Icelake-Server-v1", "Icelake-Server-v7"]`이다

#### Scenario: 다른 아키텍처의 모델

- **WHEN** aarch64 VM에 `x86-64-v3`이나 x86_64 카탈로그에만 있는 `Skylake-Server-v5`를 준다
- **THEN** 400 `cpu_model_arch`다

#### Scenario: 모델을 그대로 두는 바꾸기

- **GIVEN** VM을 만든 뒤 별칭의 뜻이 노드마다 갈렸다
- **WHEN** 저장된 모델 `Icelake-Server-v7`을 그대로 두고 코어 수만 바꾼다
- **THEN** 모델을 다시 해석하지 않고 200으로 받는다

#### Scenario: 이름의 문법

- **WHEN** `POST /vms`에 모델 `HOST`나 `X86-64-V3`을 준다
- **THEN** `host`와 `x86-64-v3`으로 다룬다(`max`·`cluster`도 대소문자를 가리지 않는다)
- **AND** `base`, 빈 이름, `a b`처럼 문법에 맞지 않는 이름, 64자를 넘는 이름은 400이다

### Requirement: 플래그는 부호가 붙은 겹치지 않는 이름 64개까지다

API는 VM 플래그를 `+이름`(켜기)이나 `-이름`(숨기기)으로만 받아 이름을 소문자로, `_`를 `-`로, `sse4-1`·`sse4-2`를 `sse4.1`·`sse4.2`로 맞추고,
64개를 넘거나 같은 이름이 두 번 있으면 400 `invalid_cpu_flags`로 거절해야 한다(SHALL).

#### Scenario: 이름 맞추기

- **WHEN** 플래그 `-sse4_1`과 `+lahf_lm`을 준다
- **THEN** `-sse4.1`과 `+lahf-lm`으로 다룬다

#### Scenario: 켜기와 숨기기를 함께 준다

- **WHEN** 플래그 `-aes`와 `+aes`로 VM을 만든다
- **THEN** 400 `invalid_cpu_flags`다

#### Scenario: 부호가 없다

- **WHEN** 플래그 `avx`로 `POST /vms`를 부른다
- **THEN** 스펙을 풀지 못해 400으로 거절된다

### Requirement: 플래그 이름은 노드의 QEMU가 알아야 하고 숨긴 이름은 켤 수 없다

API는 새로 더한 플래그의 이름을 그 아키텍처의 어느 노드 카탈로그도 모르면 400 `unknown_cpu_flag`로, 클러스터 숨김 목록(설정 `cpu.mask`)에 든
이름을 켜면 400 `cpu_flag_masked`로 거절하고, 이미 저장된 플래그는 다시 보지 않아야 한다(SHALL).

#### Scenario: 모르는 이름

- **WHEN** 플래그 `-nonexistent`로 VM을 만든다
- **THEN** 400 `unknown_cpu_flag`다

#### Scenario: 숨김 목록의 이름을 켠다

- **GIVEN** `cpu.mask`가 `["avx512vbmi"]`다
- **WHEN** 플래그 `+avx512vbmi`로 VM을 만든다
- **THEN** 400 `cpu_flag_masked`다

### Requirement: 클러스터 관리자가 아니면 허용 목록의 플래그만 켠다

API는 루트 `cluster.admin`이 없는 사용자가 허용 목록(`aes`, `amd-no-ssb`, `amd-ssbd`, `hv-evmcs`, `hv-tlbflush`, `ibpb`, `md-clear`, `pcid`,
`pdpe1gb`, `spec-ctrl`, `ssbd`, `virt-ssbd`) 밖의 플래그를 새로 켜면 403 `cpu_flag_restricted`로 거절하고, 숨기기와 이미 저장된 플래그는
막지 않아야 한다(SHALL).

#### Scenario: 폴더 사용자가 invtsc를 켠다

- **GIVEN** 사용자가 폴더에 VM을 만들 수 있지만 루트 `cluster.admin`은 없다
- **WHEN** 플래그 `+invtsc`로 VM을 만든다
- **THEN** 403 `cpu_flag_restricted`이고 `details.flags`는 `["+invtsc"]`, `details.allowed`는 허용 목록이다
- **AND** `-invtsc`나 `+pcid`는 이 까닭으로 막히지 않는다

### Requirement: 켤 때의 CPU는 모델, 숨김 목록, VM 플래그 차례로 정한다

노드는 VM을 새로 켤 때 모델을 펴고 숨김 목록의 이름을 끈 뒤 VM 플래그를 얹되 숨김 목록에 든 이름은 VM 플래그로 바꾸지 않은 CPU를 정해
`status.hardware.cpu_resolved`에 기록하고 그대로 켜야 한다(SHALL).

#### Scenario: 모델 펴기

- **WHEN** VM을 켠다
- **THEN** `host`는 `host`(TCG 노드는 `max`)이고, `x86-64-v3` 같은 수준은 `qemu64-v1`에 그 수준의 플래그를 켠 것이다
- **AND** `cluster`는 기록된 클러스터 기준의 모델과 플래그이고 `source`가 `cluster`이며, 기준이 없으면 `host`와 같다
- **AND** x86_64의 QEMU 모델과 수준은 `enforce`가 참이라 QEMU가 못 주는 기능이 있으면 켜지 않고, aarch64 모델은 거짓이다

#### Scenario: 숨김 목록과 VM 플래그

- **GIVEN** `cpu.mask`가 `["avx512vbmi", "sve"]`이고 노드의 카탈로그는 `sve`를 모른다
- **WHEN** 모델 `Skylake-Server-v5`, 플래그 `+aes`인 VM을 켠다
- **THEN** `cpu_resolved`는 모델 `Skylake-Server-v5`, 플래그 `aes` 켜짐·`avx512vbmi` 꺼짐, `enforce` 참이다

#### Scenario: 노드의 QEMU가 모르는 숨김 이름

- **GIVEN** 노드의 QEMU가 숨김 목록의 `gfni`를 모른다
- **WHEN** `host` VM을 켠다
- **THEN** 그 이름을 명령줄에서 빼고 `cpu_resolved.dropped_mask`에 `["gfni"]`로 남긴다

#### Scenario: 업그레이드 중

- **GIVEN** `cpu-models`를 알리지 않은 노드가 있다
- **WHEN** `host` VM을 켠다
- **THEN** 모델만 펴서 켜고 `cpu_resolved`는 남기지 않는다

### Requirement: 노드가 켤 수 있는 CPU는 그 노드의 카탈로그로 판단한다

스케줄러와 노드는 켤 CPU의 모든 플래그 이름을 노드의 카탈로그가 알고, QEMU 모델이면 카탈로그에 있으며 그 모델의 빠진 기능을 모두 끄고 켠 플래그를
모두 지원할 때만 그 노드가 켤 수 있다고 판단하고, 플래그 없는 `host`·`max`는 카탈로그 없이도 켤 수 있다고 판단해야 한다(SHALL).

#### Scenario: 빠진 기능이 있는 모델

- **GIVEN** 노드 `weak`의 `Icelake-Server-v7`에는 `avx512vbmi`가 빠져 있다
- **WHEN** 이 모델의 VM을 `weak`에서 켤 수 있는지 본다
- **THEN** 까닭 `node "weak" cannot run CPU model Icelake-Server-v7 (missing avx512vbmi)`로 켤 수 없다
- **AND** 플래그 `-avx512vbmi`를 더하면 켤 수 있다

#### Scenario: 카탈로그가 없는 노드

- **GIVEN** 노드가 카탈로그를 알리지 않았다
- **WHEN** 그 노드에서 켤 수 있는지 본다
- **THEN** QEMU 모델은 `node "none" has no CPU catalog; only the host and max CPU models can run there`로 켤 수 없다
- **AND** 숨김 목록이 있으면 이름을 확인할 수 없어 `host` VM도 켤 수 없다

#### Scenario: aarch64 KVM·HVF 노드

- **WHEN** 가속기가 `kvm`이나 `hvf`인 aarch64 노드에서 `neoverse-n1`을 켤 수 있는지 본다
- **THEN** 켤 수 없고, `tcg` 노드에서는 켤 수 있다

### Requirement: 켤 수 없는 CPU면 QEMU를 띄우지 않는다

노드는 VM을 새로 켜기 직전에 정한 CPU를 자기가 켤 수 없으면 QEMU를 띄우지 않고 `spec.power`를 `stopped`로 되돌리고 노드 이름을 뺀 까닭을
`status.last_error`에 남기며, 알린 카탈로그 리소스가 아직 없을 뿐이면 원하는 상태를 두고 기다려야 한다(SHALL).

#### Scenario: 켤 수 없는 모델

- **WHEN** `avx512vbmi`가 빠진 노드에서 `Icelake-Server-v7` VM을 켠다
- **THEN** `last_error`는 `failed to start: the VM's node cannot run CPU model Icelake-Server-v7 (missing avx512vbmi)`다

#### Scenario: 카탈로그 리소스를 기다린다

- **GIVEN** 노드가 알린 해시의 카탈로그 리소스가 아직 없다
- **WHEN** `Skylake-Server-v5` VM을 켠다
- **THEN** 켜지 않고 `spec.power`는 `running`으로 남으며, 리소스가 생기면 켠다

### Requirement: 노드가 스스로 다시 켤 때 새 CPU를 켤 수 없으면 쓰던 CPU로 켠다

노드는 크래시, 요청하지 않은 종료, 멈춘 게스트의 재시작 때문에 스스로 VM을 다시 켤 때 지금 스펙·기준·숨김 목록의 CPU를 켤 수 없으면, 꺼지기 전에
기록한 CPU를 켤 수 있고 숨긴 이름이 새로 드러나지 않는 한 그 CPU로 다시 켜고 바뀐 CPU는 보류로 두어야 한다(SHALL).

#### Scenario: 보류된 모델을 켤 수 없는 노드의 크래시

- **GIVEN** `Skylake-Server-v5`로 도는 VM의 스펙을 이 노드가 켤 수 없는 `Icelake-Server-v7`로 바꿨고 재시작 정책은 `on-failure`다
- **WHEN** QEMU가 크래시한다
- **THEN** 노드는 VM을 `Skylake-Server-v5`로 다시 켜고 `cpu_resolved`도 그대로다

#### Scenario: 사용자가 끈 뒤의 켜기

- **GIVEN** 위와 같이 켤 수 없는 모델이 보류된 VM을 사용자가 껐다
- **WHEN** 이 노드에 배정된 채 `spec.power`가 `running`으로 바뀌어 노드가 켜려 한다
- **THEN** 쓰던 CPU로 되돌아가지 않고, 새 모델을 켤 수 없는 까닭이 `last_error`에 남는다

### Requirement: 메모리 스냅샷은 담을 때의 CPU로만 되살린다

노드는 메모리 스냅샷을 불러오며 켤 때 담을 때 기록한 CPU를 그대로 쓰고, 이 노드가 그 CPU를 켤 수 없거나 켤 때 뺀 숨김 이름이 이 노드에서 드러나면
켜지 않고 까닭을 남겨야 한다(SHALL).

#### Scenario: 켤 수 없는 CPU로 담은 스냅샷

- **WHEN** `Icelake-Server-v7`로 담은 메모리 스냅샷을 `avx512vbmi`가 빠진 노드에서 되살린다
- **THEN** QEMU를 띄우지 않고 `last_error`는 `… (missing avx512vbmi); the memory snapshot was taken with that CPU`로 끝난다

#### Scenario: 숨긴 이름이 드러난다

- **GIVEN** 스냅샷의 `dropped_mask`에 `avx512vbmi`가 있고 이 노드의 QEMU는 그 이름을 안다
- **WHEN** 되살린다
- **THEN** 켜지 않고 까닭에 `would expose the hidden CPU flags avx512vbmi when the memory snapshot is restored`가 든다

#### Scenario: CPU를 기록하지 않은 옛 스냅샷

- **GIVEN** 스냅샷에 `cpu_resolved`가 없고 담을 때 스펙의 모델은 `host`였으며, 지금 스펙은 `Skylake-Server-v5`다
- **WHEN** 되살린다
- **THEN** 켤 수 있는 CPU인지 보지 않고 담을 때 스펙의 모델 `host`로 켠다

#### Scenario: 카탈로그 리소스가 아직 없다

- **GIVEN** 노드가 알린 해시의 카탈로그 리소스가 아직 없다
- **WHEN** 기록한 CPU가 `Skylake-Server-v5`이고 `dropped_mask`가 빈 스냅샷을 되살린다
- **THEN** 새로 켤 때와 달리 기다리지 않고 켠다
- **AND** `dropped_mask`가 비지 않았으면 드러나는지 확인할 수 없어 켜지 않는다

### Requirement: 스펙·기준·숨김 목록이 바뀌면 도는 VM에 보류를 남긴다

노드는 5초마다 도는 검사에서 자기 노드의 실행 중 VM마다 지금 켜면 쓸 CPU를 켤 때 기록과 견주어, 다르면 실행 중 CPU를 그대로 둔 채
`status.hardware.pending`에 `field`가 `cpu`, `reason`이 `restart`인 항목을 쓰고 같아지면 지워야 한다(SHALL).

#### Scenario: 기준과 숨김 목록이 바뀐다

- **GIVEN** `cluster` VM이 기준 `Skylake-Server-v5`로 돈다
- **WHEN** 기준이 `Icelake-Server-v7`로, 숨김 목록이 `["avx512vbmi"]`로 바뀐다
- **THEN** 보류의 `running`은 `Skylake-Server-v5`, `wanted`는 `Icelake-Server-v7 -avx512vbmi`다
- **AND** `detail`은 `Skylake-Server-v5 → Icelake-Server-v7 (cluster baseline changed)`로 시작하고
  `power cycle required; a reboot inside the guest does not apply it`로 끝난다
- **AND** 둘을 되돌리면 보류가 지워진다

#### Scenario: 업그레이드 전에 켠 VM

- **GIVEN** `cpu_resolved` 기록이 없는 `host` VM이 돈다
- **WHEN** 숨김 목록에 `avx512vbmi`를 더한다
- **THEN** 보류 `host` → `host -avx512vbmi`가 생긴다

#### Scenario: 도는 VM의 모델을 바꾼다

- **GIVEN** 소켓 1개·코어 4개인 VM이 `Skylake-Server-v5`로 돈다
- **WHEN** 스펙의 모델을 `Icelake-Server-v7`로 바꾼다
- **THEN** 도는 CPU는 그대로이고 보류의 `running`은 `1x4 Skylake-Server-v5`, `wanted`는 `1x4 Icelake-Server-v7`이다

### Requirement: 도는 VM을 받을 수 있는지는 켤 때 기록한 CPU로 판단한다

스케줄러는 도는 VM을 옮길 대상 노드를 스펙이 아니라 켤 때 기록한 CPU로 판단하고, 그 CPU가 `invtsc`를 켰거나 대상이 뺀 숨김 이름을 드러내면 받을 수
없다고 판단해야 한다(SHALL).

#### Scenario: 기준이 내려간 뒤

- **GIVEN** 앞 기준 `Icelake-Server-v7`로 도는 `cluster` VM이 있고 기준은 `Skylake-Server-v5`로 내려갔다
- **WHEN** `avx512vbmi`가 빠진 노드가 받을 수 있는지 본다
- **THEN** 옮기기는 안 되지만, 같은 스펙을 그 노드에서 새로 켜는 것은 된다

#### Scenario: invtsc를 켠 VM

- **GIVEN** 플래그 `+invtsc`로 도는 VM
- **WHEN** 다른 노드가 받을 수 있는지 본다
- **THEN** 어느 노드도 받지 못하고 까닭에 `+invtsc that QEMU cannot live-migrate`가 든다
- **AND** 꺼진 뒤 다른 노드에서 새로 켜는 것은 막지 않는다

#### Scenario: 뺀 숨김 이름

- **GIVEN** `dropped_mask`에 `avx512vbmi`가 있는 `host` VM이 돈다
- **WHEN** 다른 노드가 받을 수 있는지 본다
- **THEN** 그 이름을 아는 노드와 카탈로그를 모르는 노드는 받지 못한다

### Requirement: host와 max VM은 CPU가 다른 노드로 옮겨도 경고만 한다

API는 `host`·`max`로 도는 VM의 원본 노드가 지원하고 VM이 끄지 않은 플래그가 대상 노드에 없으면 막지 않고
`target node "…" lacks … that the guest may be using` 경고를 내야 한다(SHALL).

#### Scenario: 대상에 없는 플래그

- **GIVEN** 원본은 `avx512vbmi`를 지원하고 대상 `n4`는 지원하지 않는다
- **WHEN** `host` VM의 옮기기를 본다
- **THEN** 경고는 `target node "n4" lacks avx512vbmi that the guest may be using`이다
- **AND** 대상이 원본의 플래그를 모두 지원하거나, VM이 그 플래그를 껐거나, 모델이 QEMU 모델이면 경고가 없다

### Requirement: VM의 CPU 조회는 노드마다 받을 수 있는지 보인다

API는 `GET /vms/{key}/cpu`에 저장된 스펙(`spec`), 지금 켜면 쓸 CPU(`resolved`), 켤 때 기록(`running`), 보류(`pending`)와 VM 아키텍처의 위트니스가
아닌 노드마다 `can_run`·`missing`·`reason`·`warnings`를 이름순으로 싣고, 루트 `cluster.read`가 없으면 `nodes`를 비워야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** `n1`은 `Icelake-Server-v7`을 켤 수 있고 `n4`는 `avx512vbmi`가 빠져 있다
- **WHEN** 이 모델의 꺼진 VM으로 `GET /vms/web/cpu`를 부른다
- **THEN** `n1`은 `can_run`이 참이고 `n4`는 거짓이며 `missing`이 `["avx512vbmi"]`다

#### Scenario: 도는 VM

- **GIVEN** 스펙과 다른 CPU로 도는 VM
- **WHEN** 같은 경로를 부른다
- **THEN** `can_run`은 스펙이 아니라 켤 때 기록한 CPU로 정하고, `host` VM이면 다른 노드의 `warnings`에 빠진 플래그 경고가 든다
- **AND** 그 CPU를 켤 수 있는 노드라도 VM을 켠 QEMU보다 옛 판이면 `can_run`이 거짓이고 `reason`은 QEMU 판이다

### Requirement: 모델 목록은 쓸 수 있는 이름과 켤 수 있는 노드 수를 답한다

API는 `GET /cpu/models`에 `host`, `max`, `cluster`, x86_64면 수준 넷, 카탈로그의 QEMU 모델(이름순, 별칭 포함)을 차례로 싣고 모델마다 지금 숨김
목록과 기준으로 켤 수 있는 노드 수(`usable`)를, `cluster`에는 기준이 있을 때만 `current`를 답해야 한다(SHALL).

#### Scenario: x86_64 목록

- **GIVEN** `avx512vbmi`를 지원하는 노드와 하지 않는 노드가 하나씩 있다
- **WHEN** `GET /cpu/models?arch=x86_64`를 부른다
- **THEN** `nodes`는 2이고 처음 일곱 이름은 `host`, `max`, `cluster`, `x86-64-v2`, `x86-64-v2-aes`, `x86-64-v3`, `x86-64-v4`다
- **AND** `Icelake-Server-v7`의 `usable`은 1, `Skylake-Server-v5`는 2다
- **AND** `node`를 주면 그 노드만 보고, `usable=true`면 켤 수 있는 노드가 있는 모델만 답한다

#### Scenario: 기준이 없거나 업그레이드 중

- **WHEN** 기록된 기준이 없거나 `cpu-models`를 알리지 않은 노드가 있을 때 부른다
- **THEN** `cluster` 항목에 `current`가 없다

#### Scenario: 아키텍처가 섞였다

- **GIVEN** 위트니스가 아닌 노드의 아키텍처가 둘 이상이다
- **WHEN** `arch` 없이 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 플래그 목록은 지원과 제한을 함께 답한다

API는 `GET /cpu/flags`에 그 아키텍처의 노드들이 아는 플래그마다 지원하는 노드 수(`supported`), 이름을 아는 노드 수(`known`), 숨김 목록에 든 것(`masked`),
클러스터 관리자만 켤 수 있는 것(`restricted`), 라이브 마이그레이션을 막는 것(`blocks_migration`)을 답해야 한다(SHALL).

#### Scenario: 한 노드만 지원하는 플래그

- **GIVEN** 두 노드가 `avx512vbmi`를 알고 하나만 지원한다
- **WHEN** `GET /cpu/flags?arch=x86_64`를 부른다
- **THEN** 그 항목은 `{"name": "avx512vbmi", "supported": 1, "known": 2, "restricted": true}`다

#### Scenario: invtsc

- **GIVEN** 노드의 카탈로그가 `invtsc`를 안다
- **WHEN** `GET /cpu/flags?arch=x86_64`를 부른다
- **THEN** 그 항목은 `restricted`와 `blocks_migration`이 참이다

#### Scenario: 제한된 플래그를 켤 수 있는 사용자

- **WHEN** 루트 `cluster.admin`이 있는 사용자와 없는 사용자가 `GET /cpu/flags`를 부른다
- **THEN** 응답의 `turn_on_restricted`는 있는 사용자에게 참, 없는 사용자에게 거짓이다

### Requirement: 모델과 플래그 목록은 VM을 다룰 수 있으면 읽는다

API는 `GET /cpu/models`와 `GET /cpu/flags`를 루트 `cluster.read`가 있거나 어디서든 `vm.create`나 `vm.config`가 있는 사용자에게 열고, 루트 `cluster.read`가
없으면 노드별 내용을 빼고 노드로 거르는 요청을 403으로 거절해야 한다(SHALL).

#### Scenario: 폴더 사용자

- **GIVEN** 사용자가 폴더에서만 VM을 만들 수 있다
- **WHEN** `GET /cpu/models`를 부른다
- **THEN** 200이고 모델에 `nodes`가 없다
- **AND** `?node=`에 있는 노드나 없는 노드를 적으면 모두 403이다

#### Scenario: 권한이 없는 사용자

- **WHEN** 어떤 VM 권한도 없는 사용자가 `GET /cpu/models`를 부른다
- **THEN** 403이다

### Requirement: CLI는 VM의 CPU를 정하고 쓸 수 있는 모델과 플래그를 보인다

CLI는 `vm create`·`vm set`의 `--cpu-model`·`--cpu-flags`·`--no-cpu-flags`를 VM 스펙의 `cpu`로 보내고, `cpu models`·`cpu flags`·`vm cpu`로 모델 목록,
플래그 목록, VM의 CPU를 표로 보여야 한다(SHALL).

#### Scenario: 모델과 플래그 바꾸기

- **GIVEN** 플래그가 `-aes`인 VM
- **WHEN** `vm set`에 `--cpu-model Icelake-Server-v7 --cpu-flags=-avx512vbmi`를 준다
- **THEN** 모델은 `Icelake-Server-v7`이고 플래그는 더해지지 않고 `["-avx512vbmi"]`로 통째로 바뀐다
- **AND** `--no-cpu-flags`를 주면 스펙에서 `flags`가 빠진다

#### Scenario: 잘못 준 플래그

- **WHEN** `--cpu-flags avx`처럼 부호 없는 이름을 주거나 `--cpu-flags`와 `--no-cpu-flags`를 함께 준다
- **THEN** 요청을 보내지 않고 오류로 끝난다

### Requirement: 웹은 기준이 있으면 새 VM을 cluster로 시작한다

웹 화면은 VM 만들기에서 지금 기준이 있으면 모델 `cluster`를, 없으면 `host`를 미리 고르고, 루트 `cluster.admin`이 아닌 사용자에게는 허용 목록 밖의 플래그
켜기를 받지 않아야 한다(SHALL).

#### Scenario: 기준이 있는 클러스터

- **GIVEN** 모델 목록의 `cluster`에 `current`가 있다
- **WHEN** VM 만들기 화면을 연다
- **THEN** 모델은 `cluster`이고, 기준이 없으면 `host`로 남는다

### Requirement: 웹은 전원 껐다 켜기를 기다리는 CPU 변경을 모아 보인다

웹 화면은 보류에 `cpu`나 `numa`가 있는 VM을 VM 목록에 배지로 표시하고 `/vms?cpu=pending`에서 그 VM만 보이며, VM 상세에 전원 껐다 켜기가 필요하다는 말과
`vm.power` 권한이 있는 사용자에게만 그 단추를 보여야 한다(SHALL).

#### Scenario: 기다리는 VM만 보기

- **GIVEN** 실행 중인 `web`에는 보류 `cpu`가 있고 `db`에는 없다
- **WHEN** `/vms?cpu=pending`을 연다
- **THEN** 목록에 `web`만 배지와 함께 있고 `db`는 없다

#### Scenario: 상세에서 껐다 켜기

- **WHEN** 보류 `cpu`가 있는 VM의 상세에서 단추를 누르고 확인한다
- **THEN** 확인 창은 게스트 안의 재부팅으로는 적용되지 않는다고 알리고, `reboot`을 보낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 cpu-models를 알릴 때만 새 CPU 값을 받는다 | `crates/orbivisor-api/src/cpu.rs::require_cpu_feature` `crates/orbivisor-types/src/node.rs::CPU_MODELS` | `crates/orbivisor-api/tests/cpu_models.rs::cpu_models_and_flags_are_gated` | 시험 |
| 모델은 노드 카탈로그의 버전 모델로 고정해 저장한다 | `crates/orbivisor-api/src/cpu.rs::pin_model` `crates/orbivisor-api/src/cpu.rs::check_cpu` `crates/orbivisor-api/src/cpu.rs::audit_cpu` | `crates/orbivisor-api/tests/cpu_models.rs::models_are_pinned_and_checked_against_the_node_catalogs` | 시험 |
| 플래그는 부호가 붙은 겹치지 않는 이름 64개까지다 | `crates/orbivisor-types/src/cpu.rs::normalize_flag` `crates/orbivisor-types/src/cpu.rs::validate_flags` | `crates/orbivisor-types/src/cpu.rs::flags_are_signed_normalized_names` | 시험 |
| 플래그 이름은 노드의 QEMU가 알아야 하고 숨긴 이름은 켤 수 없다 | `crates/orbivisor-api/src/cpu.rs::check_flags` | `crates/orbivisor-api/tests/cpu_models.rs::models_are_pinned_and_checked_against_the_node_catalogs` | 시험 |
| 클러스터 관리자가 아니면 허용 목록의 플래그만 켠다 | `crates/orbivisor-api/src/cpu.rs::check_flag_privilege` `crates/orbivisor-types/src/cpu.rs::USER_FLAGS` | `crates/orbivisor-api/tests/permissions.rs::only_cluster_admins_turn_on_restricted_cpu_flags` | 시험 |
| 켤 때의 CPU는 모델, 숨김 목록, VM 플래그 차례로 정한다 | `crates/orbivisor-types/src/cpu.rs::resolve` `crates/orbivisor-reconciler/src/worker.rs::cpu_at_start` `crates/orbivisor-qemu/src/cmdline.rs::cpu_option` | `crates/orbivisor-types/src/cpu.rs::resolve_expands_models_then_masks_then_vm_flags` `crates/orbivisor-reconciler/tests/cpu.rs::the_cpu_is_resolved_at_start_and_recorded` `crates/orbivisor-reconciler/tests/cpu.rs::nothing_is_recorded_while_the_cluster_is_upgrading` | 시험 |
| 노드가 켤 수 있는 CPU는 그 노드의 카탈로그로 판단한다 | `crates/orbivisor-types/src/cpu.rs::can_run` `crates/orbivisor-reconciler/src/cpu.rs::check` | `crates/orbivisor-types/src/cpu.rs::can_run_checks_models_missing_and_supported_flags` `crates/orbivisor-api/src/scheduler.rs::named_cpu_models_need_a_node_whose_catalog_can_run_them` `crates/orbivisor-qemu/src/cpu.rs::aarch64_hvf_catalog` | 시험 |
| 켤 수 없는 CPU면 QEMU를 띄우지 않는다 | `crates/orbivisor-reconciler/src/cpu.rs::start` `crates/orbivisor-reconciler/src/cpu.rs::without_node_name` | `crates/orbivisor-reconciler/tests/cpu.rs::a_model_the_node_cannot_run_is_refused` `crates/orbivisor-reconciler/tests/cpu.rs::start_waits_for_the_catalog_resource` | 시험 |
| 노드가 스스로 다시 켤 때 새 CPU를 켤 수 없으면 쓰던 CPU로 켠다 | `crates/orbivisor-reconciler/src/worker.rs::restart_fallback` `crates/orbivisor-reconciler/src/worker.rs::keep_restart_cpu` | `crates/orbivisor-reconciler/tests/cpu.rs::a_crash_restarts_with_the_running_cpu_when_the_new_one_cannot_run_here` | 시험 |
| 메모리 스냅샷은 담을 때의 CPU로만 되살린다 | `crates/orbivisor-reconciler/src/worker.rs::cpu_restorable` `crates/orbivisor-reconciler/src/cpu.rs::check_exposed` | `crates/orbivisor-reconciler/tests/cpu.rs::a_memory_snapshot_restore_checks_its_recorded_cpu` `crates/orbivisor-reconciler/tests/cpu.rs::a_memory_snapshot_with_dropped_mask_names_is_not_restored_where_qemu_knows_them` | 시험 |
| 스펙·기준·숨김 목록이 바뀌면 도는 VM에 보류를 남긴다 | `crates/orbivisor-reconciler/src/cpu.rs::refresh_pending` `crates/orbivisor-types/src/cpu.rs::pending_change` | `crates/orbivisor-reconciler/tests/cpu.rs::the_check_loop_refreshes_the_pending_cpu_change` `crates/orbivisor-reconciler/tests/cpu.rs::a_mask_marks_vms_started_before_the_upgrade` `crates/orbivisor-types/src/cpu.rs::pending_cpu_compares_spec_then_resolution` | 시험 |
| 도는 VM을 받을 수 있는지는 켤 때 기록한 CPU로 판단한다 | `crates/orbivisor-api/src/scheduler.rs::cpu_fits` `crates/orbivisor-api/src/scheduler.rs::cpu_receives` | `crates/orbivisor-api/src/scheduler.rs::running_vms_move_only_where_their_recorded_cpu_runs` `crates/orbivisor-api/src/scheduler.rs::a_vm_running_with_invtsc_is_not_live_migratable` `crates/orbivisor-api/src/scheduler.rs::hidden_flags_unknown_to_an_old_qemu_neither_break_starts_nor_leak_on_migration` | 시험 (실기 미확인) |
| host와 max VM은 CPU가 다른 노드로 옮겨도 경고만 한다 | `crates/orbivisor-api/src/scheduler.rs::host_cpu_warning` | `crates/orbivisor-api/src/scheduler.rs::host_vms_warn_when_the_target_lacks_flags_of_the_source` | 시험 (실기 미확인) |
| VM의 CPU 조회는 노드마다 받을 수 있는지 보인다 | `crates/orbivisor-api/src/cpu.rs::get_vm_cpu` `crates/orbivisor-api/src/cpu.rs::vm_cpu_info` | `crates/orbivisor-api/tests/cpu_models.rs::cpu_views_show_what_each_node_can_run` | 시험 |
| 모델 목록은 쓸 수 있는 이름과 켤 수 있는 노드 수를 답한다 | `crates/orbivisor-api/src/cpu.rs::list_cpu_models` `crates/orbivisor-api/src/cpu.rs::pick_arch` | `crates/orbivisor-api/tests/cpu_models.rs::cpu_views_show_what_each_node_can_run` `crates/orbivisor-api/tests/cpu_models.rs::the_cluster_entry_has_no_current_baseline_during_an_upgrade` | 시험 |
| 플래그 목록은 지원과 제한을 함께 답한다 | `crates/orbivisor-api/src/cpu.rs::list_cpu_flags` `crates/orbivisor-api/src/cpu.rs::cpu_flags` | `crates/orbivisor-api/tests/cpu_models.rs::cpu_views_show_what_each_node_can_run` `crates/orbivisor-api/tests/permissions.rs::only_cluster_admins_turn_on_restricted_cpu_flags` | 시험 |
| 모델과 플래그 목록은 VM을 다룰 수 있으면 읽는다 | `crates/orbivisor-api/src/cpu.rs::sees_nodes` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` | 시험 |
| CLI는 VM의 CPU를 정하고 쓸 수 있는 모델과 플래그를 보인다 | `crates/orbivisorctl/src/cpu.rs::CpuArgs` `crates/orbivisorctl/src/cpu.rs::parse_flags` `crates/orbivisorctl/src/cpu.rs::cpu` `crates/orbivisorctl/src/cpu.rs::vm_cpu` | `crates/orbivisorctl/src/cpu.rs::args_change_the_spec` `crates/orbivisorctl/src/cpu.rs::flags_are_signed_names` `crates/orbivisorctl/src/cpu.rs::commands_print_tables` | 시험 |
| 웹은 기준이 있으면 새 VM을 cluster로 시작한다 | `web/src/vmBuilder/BuilderPage.tsx` `web/src/cpu/CpuFlagsInput.tsx` | `web/src/cpu/cpu.test.tsx` | 시험 |
| 웹은 전원 껐다 켜기를 기다리는 CPU 변경을 모아 보인다 | `web/src/cpu/cpu.ts::cpuPending` `web/src/vms/VmListPage.tsx` `web/src/vms/detail/PendingChanges.tsx` | `web/src/cpu/cpu.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-19-cpu-models-design.md`와 계획 63이 전부를 만들었다. 코드 주석의 "리뷰 1·2"는 계획 63의
  검토에서 고친 것이다(노드 이름 감추기, 뺀 숨김 이름, 쓰던 CPU로 다시 켜기).
- **실기 확인**: 계획 63은 x86 KVM의 못 쓰는 기능, x86 auto 기준, `host`의 교차 CPU 경고를 배포 서버에서 볼 수 없었고 약한 노드는 합성 카탈로그로만
  봤다고 적었다. CPU가 서로 다른 x86 KVM 노드가 섞인 클러스터에서 확인되지 않은 요구사항 셋 가운데 이 스펙의 둘에 "(실기 미확인)"을 붙였다(남은 하나는
  `cpu-baseline`의 auto 기준이다).
- **문서와 코드의 차이**:
  - `docs/guide/vms.md` "이름 확인" — 어느 노드도 켤 수 없는 모델의 켜기는 409 `no_capacity`에 노드마다의 까닭 — 노드가 정해지지 않은 VM은
    409 `no_node`이고 노드마다의 까닭은 `details.nodes`와 메시지 뒤에 붙는다(`crates/orbivisor-api/src/vms.rs::no_node_error`).
  - `docs/guide/cluster.md` "마이그레이션·HA·배치가 기준을 쓰는 법" — 고정된 노드도 다른 노드도 켤 수 없으면 409 `no_capacity`와 노드마다의 까닭
    — 까닭은 고정된 노드의 것 하나다(`crates/orbivisor-api/src/vms.rs::start_spec`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 모든 노드가 cpu-models를 알릴 때만 새 CPU 값을 받는다: 기능보다 먼저 보는 403.
  - 플래그 이름은 노드의 QEMU가 알아야 하고 숨긴 이름은 켤 수 없다: 이미 저장된 숨김 이름의 `+`를 그대로 두는 바꾸기.
  - 노드가 스스로 다시 켤 때 새 CPU를 켤 수 없으면 쓰던 CPU로 켠다: 크래시만 시험이 있다. 요청하지 않은 종료와 멈춘 게스트, 숨긴 이름이 드러나 되돌아가지
    않는 때는 코드로 확인했다.
  - 메모리 스냅샷은 담을 때의 CPU로만 되살린다: "카탈로그 리소스가 아직 없다".
  - VM의 CPU 조회는 노드마다 받을 수 있는지 보인다: "도는 VM"의 `can_run`·`warnings`와 QEMU 판. 루트 `cluster.read`가 없을 때는 권한 시험이 본다.
  - 모델 목록은 쓸 수 있는 이름과 켤 수 있는 노드 수를 답한다: "아키텍처가 섞였다".
  - 플래그 목록은 지원과 제한을 함께 답한다: "invtsc"의 `blocks_migration`, `masked`.
- **다루지 않는 것**:
  - 클러스터 CPU 기준의 셈·고정·기록과 `GET /cpu/baseline`, 설정 `cpu`의 저장(기준, 고정, 숨김 목록), 노드 CPU 카탈로그의 탐침·올리기·다시 읽기·지우기와
    `GET /nodes/{key}/cpu`, CLI의 `cpu baseline`·`node cpu`·`settings set cpu.*`, 웹 설정의 CPU 칸 — `cpu-baseline`
  - 켜기가 고정된 노드의 CPU를 보고 다른 노드를 고르거나 409 `no_capacity`로 거절하는 것, 재시작의 409, 켤 노드를 고르는 차례 — `vm-power`, HA 복구 — `ha-recovery`
  - 복제·템플릿 배포, 이미지 템플릿, 가져오기에서 CPU를 바꾸는 요청 — `templates-clones`, `image-library`, `vm-import`
  - `POST /vms/{key}/migrate`의 409·`migration_unsupported`, `dry_run`의 `cpu_differs`, 감사의 `cpu-warning`, 받는 쪽 확인, QEMU 판으로 받을 노드를 거르는 규칙 — `live-migration`
  - vCPU 수·소켓·상한의 실행 중 변경과 보류의 공통 규칙 — `vm-hotplug`, 만들기 전 미리 확인의 `cpu_model` — `vm-create-check`
  - 선언형 비교에서 별칭과 저장된 버전 모델을 같게 보는 것 — `declarative-compare`
  - 클러스터 사이로 옮길 때 받는 클러스터의 CPU 확인 — `fleet-move`, `fleet-incoming`
  - 만들기 화면의 나머지 — `vm-create-wizard`, VM 만들기·바꾸기의 공통 규칙 — `vm-config`, NUMA·전용 CPU·hugepages — `numa-pinning`, 스냅샷의 만들기와 되돌리기 — `vm-snapshots`
- **남은 의문**(결함 의심은 코드로만 확인, 재현하지 않음):
  - 결함 의심: 카탈로그를 기다리는 VM의 `last_error`에 노드 이름이 드러난다. 지금 동작 — `waiting for the CPU catalog <해시> of node "n1"`이 그대로
    `status.last_error`에 남고, VM 읽기는 상태를 가리지 않아 루트 `cluster.read`가 없는 폴더 사용자도 본다. 의심하는 까닭 — 켤 수 없을 때의 까닭은 그런
    사용자가 읽는다며 노드 이름을 빼고, 안내서도 VM 상태에 노드 이름을 적지 않는다고 한다. 앵커 — `crates/orbivisor-reconciler/src/cpu.rs::check`,
    `crates/orbivisor-reconciler/src/worker.rs::start`.
  - 대장 `Q-264`(`numa-pinning`·`vm-snapshots`와 같은 뿌리): 스냅샷 되돌리기가 제한된 CPU 플래그의 권한을 보지 않는다. 지금 동작 — 관리자가 켰다가 뺀 제한
    플래그가 든 스냅샷으로 되돌리면 루트 `cluster.admin`이 없는 사용자도 403 `cpu_flag_restricted` 없이 그 플래그를 되살린다. 의심하는 까닭 — 만들기·바꾸기·복제·
    가져오기·이미지 템플릿은 이 권한을 본다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::revert_snapshot`, `crates/orbivisor-api/src/cpu.rs::check_flag_privilege`.
