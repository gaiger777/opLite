# cpu-baseline

> 기준 main `6f633c4b` (2026-12-24) · 도메인 compute · 계보 계획 63 · 안내서 `docs/guide/cluster.md#클러스터-cpu-기준`

## Purpose

CPU 세대가 섞인 클러스터에서 모든 노드가 켤 수 있는 공통 CPU(클러스터 CPU 기준)를 정한다. 노드마다 자기 QEMU에 물어 만든 CPU 카탈로그를 올리고,
리더가 그 카탈로그와 설정 `cpu`로 기준을 셈해 기록한다. 클러스터 관리자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 노드는 자기 QEMU의 CPU 카탈로그를 해시 이름으로 올린다

노드는 자기 QEMU를 VM과 같은 머신·가속기로 띄워 읽은 모델과 플래그를 내용의 해시가 이름인 리소스 `cpu-catalog`로 하나만 올리고
`status.cpu.catalog`에 그 해시를 쓰되, 모든 노드가 `cpu-models`를 알리기 전에는 쓰지 않아야 한다(SHALL).

#### Scenario: 같은 CPU의 노드들

- **GIVEN** 다른 노드가 같은 카탈로그를 이미 올렸다
- **WHEN** 이 노드의 검사가 돈다
- **THEN** 새 리소스를 만들지 않고 그 해시를 알린다

#### Scenario: 옛 노드가 있다

- **GIVEN** `cpu-models`를 알리지 않은 노드가 있다
- **WHEN** 이 노드의 검사가 돈다
- **THEN** 카탈로그도 `status.cpu`도 쓰지 않고, 그 노드가 기능을 알린 뒤에 쓴다

#### Scenario: 올리지 못한다

- **WHEN** 새 카탈로그 리소스를 만들지 못한다
- **THEN** `status.cpu`는 앞 해시 그대로이고 다음 검사에서 다시 올린다

#### Scenario: 올린 카탈로그가 지워졌다

- **GIVEN** 노드가 알린 해시의 카탈로그 리소스가 지워졌다
- **WHEN** 이 노드의 검사가 돈다
- **THEN** 탐침을 다시 띄우지 않고 같은 카탈로그를 다시 만든다

### Requirement: QEMU 바이너리가 바뀌면 다시 읽고 실패하면 앞 카탈로그를 둔다

노드는 5초마다 도는 검사에서 QEMU 바이너리의 실제 파일·크기·수정 시각이 바뀌었으면 CPU를 다시 읽고, 읽기가 실패하면 앞 카탈로그를 두고
`status.cpu.error`만 쓰며 10분 뒤에 다시 읽어야 한다(SHALL).

#### Scenario: QEMU를 올렸다

- **WHEN** 바이너리 파일이 바뀐다
- **THEN** 다음 검사에서 탐침을 다시 띄우고 새 카탈로그의 해시로 바꾼다

#### Scenario: 탐침 실패

- **WHEN** 다시 읽기가 실패한다
- **THEN** `catalog`는 그대로이고 `error`는 `CPU probe failed: …`다

#### Scenario: 첫 읽기가 실패한다

- **GIVEN** 노드에 앞 카탈로그가 없다
- **WHEN** 읽기가 실패한다
- **THEN** `status.cpu`의 `catalog`는 비고 `error`가 있으며, 그 노드는 플래그 없는 `host`·`max`만 켠다

### Requirement: 관리자는 노드의 CPU를 다시 읽게 할 수 있다

API는 루트 `cluster.admin`이 있는 사용자의 `POST /nodes/{key}/cpu/refresh`를 그 노드에서 도는 Task `node-cpu-probe`로 만들어 202로 답하고, 끝나지 않은
다시 읽기가 있으면 그 Task를 답해야 한다(SHALL).

#### Scenario: 다시 읽기

- **WHEN** 온라인 노드로 부른다
- **THEN** 202이고 `spec.op.kind`가 `node-cpu-probe`, `spec.node`가 그 노드인 Task다
- **AND** 새 탐침이 끝나면 카탈로그와 `status.cpu`를 쓰고, 탐침이 실패하면 Task도 실패한다

#### Scenario: 받을 수 없는 노드

- **WHEN** 위트니스 노드로 부른다
- **THEN** 400이고, 오프라인 노드면 409 `node_offline`, 옛 노드가 남았으면 409 `cluster_upgrading`이다

#### Scenario: 끝나지 않거나 올리지 못한다

- **WHEN** 75초 안에 새 탐침의 결과가 오지 않거나 카탈로그를 올리지 못한다
- **THEN** Task는 실패하고 노드는 앞 카탈로그를 둔다

#### Scenario: 웹의 노드 상세

- **WHEN** 루트 `cluster.admin`이 있는 사용자가 노드 상세의 CPU 칸을 연다
- **THEN** 다시 읽기 단추가 있고 노드가 오프라인이면 누를 수 없다
- **AND** 루트 `cluster.read`만 있으면 단추가 없고, 그것도 없거나 위트니스 노드면 CPU 칸이 없다

### Requirement: 쓰지 않는 카탈로그는 한 시간 뒤에 지운다

리더는 어느 노드도 알리지 않고 만든 지 1시간이 넘은 `cpu-catalog` 리소스를 지워야 한다(SHALL).

#### Scenario: QEMU를 올린 뒤의 옛 카탈로그

- **GIVEN** 어느 노드도 가리키지 않는 카탈로그가 둘 있고 하나는 만든 지 1시간이 넘었다
- **WHEN** 리더의 정리가 돈다
- **THEN** 1시간이 넘은 것만 지운다

### Requirement: 노드의 CPU 조회는 탐침 결과와 카탈로그를 펼쳐 보인다

API는 루트 `cluster.read`가 있는 사용자의 `GET /nodes/{key}/cpu`에 탐침 결과(`cpu`), 모델마다 `usable`·`missing`·`alias_of`, 플래그마다 `supported`와
이 노드가 클러스터 기준을 켤 수 없는 까닭(`baseline_problem`)을 답해야 한다(SHALL).

#### Scenario: 약한 노드

- **WHEN** `avx512vbmi`가 빠진 `n4`로 `GET /nodes/n4/cpu`를 부른다
- **THEN** `Icelake-Server-v7`은 `usable`이 거짓, `missing`이 `["avx512vbmi"]`이고, 별칭 `Icelake-Server`의 `alias_of`는 `Icelake-Server-v7`이다
- **AND** 플래그 `avx512vbmi`의 `supported`는 거짓이다

#### Scenario: 고정 기준을 켤 수 없는 노드

- **GIVEN** x86_64 기준을 `n4`가 켤 수 없다
- **WHEN** `GET /nodes/n4/cpu`를 부른다
- **THEN** `baseline_problem`에 그 까닭이 있다

### Requirement: auto 기준은 모든 x86_64 노드가 켤 수 있는 가장 좋은 모델이다

리더는 설정 `cpu.baseline`이 `auto`이고 고정이 없으면 위트니스가 아니고 카탈로그가 있는 x86_64 노드 모두가 켤 수 있는 후보 모델 가운데 기능이 가장 많은
것을, 그런 모델이 없거나 호스트 벤더가 다르거나 KVM이 아닌 노드가 있으면 가장 높은 수준을, 그것도 없으면 `qemu64-v1`을 기준으로 정해야 한다(SHALL).

#### Scenario: 약한 노드가 들어온다

- **GIVEN** 노드 셋의 기준이 `Icelake-Server-v7`이다
- **WHEN** `avx512vbmi`가 빠진 노드 `n4`가 들어온다
- **THEN** 기준은 `Skylake-Server-v5`가 되고 `limited_by`는 `n4`, `previous.model`은 `Icelake-Server-v7`이다

#### Scenario: 벤더가 섞였다

- **WHEN** Intel 노드에 AMD 노드가 더해진다
- **THEN** 기준은 모두 켤 수 있는 가장 높은 `x86-64-v*`다

#### Scenario: 공통 플래그

- **GIVEN** `auto_flags`가 참(기본)이다
- **WHEN** 기준을 셈한다
- **THEN** 모든 노드가 지원하고 어느 모델 정의에든 쓰이지만 고른 모델에 없는 플래그를 더하고, 끝으로 숨김 목록을 끈다

#### Scenario: 셈에서 빠지는 것

- **WHEN** 카탈로그가 없는 노드 `bare`가 있는 클러스터에서 셈한다
- **THEN** 카탈로그가 없는 노드는 빼고 경고 `node "bare" has no CPU catalog yet and is left out`을 남긴다
- **AND** 꺼진 노드와 유지보수 중인 노드는 빼지 않는다
- **AND** aarch64는 auto로 기준을 정하지 않는다

#### Scenario: 후보 모델

- **WHEN** 후보를 고른다
- **THEN** 별칭, `deprecated`인 모델, `migration_safe`가 아닌 모델, 벤더가 노드의 호스트 벤더와 다른 모델은 기능이 더 많아도 뽑지 않는다

### Requirement: 고정 기준을 켤 수 없는 노드가 있으면 force로만 저장한다

API는 `cpu.pinned`에 아키텍처마다 하나의 버전 모델이나 수준을 받아 고정이 있는 아키텍처에는 모드와 상관없이 그것을 기준으로 쓰게 하고, 켤 수 없는
노드가 있으면 `pinned`를 담고 `force`가 없는 저장을 409 `cpu_baseline_unsupported`로 거절해야 한다(SHALL).

#### Scenario: 약한 노드가 있는 고정

- **GIVEN** `n4`가 `Icelake-Server-v7`을 켤 수 없다
- **WHEN** `{"cpu": {"pinned": [{"arch": "x86_64", "model": "Icelake-Server"}]}}`로 `PATCH /settings`를 부른다
- **THEN** 409 `cpu_baseline_unsupported`이고 `details.nodes`는 `["n4"]`다
- **AND** `"force": true`를 더하면 200이고 `Icelake-Server-v7`로 저장하며 감사 설명에 `cpu.force=true`가 든다

#### Scenario: 고정할 수 없는 모델

- **WHEN** 모델 `host`·`max`·`cluster`를 고정하거나 한 아키텍처를 두 번 적는다
- **THEN** 400 `invalid_request`다
- **AND** aarch64에 `x86-64-v3` 같은 수준이나 x86_64 카탈로그에만 있는 모델을 고정하면 400 `cpu_model_arch`다

#### Scenario: force로 고정한 뒤

- **WHEN** 리더가 위 고정으로 기준을 셈한다
- **THEN** 기준은 `Icelake-Server-v7` 그대로이고 `limited_by`는 `n4`, `warnings`에 `node "n4" cannot run CPU model Icelake-Server-v7 (missing avx512vbmi)`가 든다

#### Scenario: 숨김 목록과 고정

- **GIVEN** `cpu.mask`가 `["avx512vbmi"]`라 `n4`도 `Icelake-Server-v7`을 켤 수 있다
- **WHEN** `force` 없이 그 모델을 고정한다
- **THEN** 200이다
- **AND** 뒤에 `pinned` 없이 `mask`만 `[]`로 바꾸면 `n4`가 켤 수 없게 되어도 409 없이 200이다

### Requirement: 설정 cpu는 맞춰 저장하고 영향 받는 실행 중 VM 수를 답한다

API는 `PATCH /settings`의 `cpu`에서 준 칸만 바꾸되 숨김 목록의 이름을 맞춰 겹침 없이 정렬하고 어느 카탈로그도 모르는 이름은 400 `unknown_cpu_flag`로
거절하며, 답의 `affected_running_vms`에 다음 전원 껐다 켜기에 CPU가 바뀌는 실행 중 VM 수를 실어야 한다(SHALL).

#### Scenario: 숨김 목록 더하기

- **GIVEN** `host`와 `Skylake-Server-v5`로 도는 VM이 하나씩 있다
- **WHEN** `{"cpu": {"mask": ["AVX512VBMI", "aes", "aes"]}}`를 보낸다
- **THEN** 저장된 `mask`는 `["aes", "avx512vbmi"]`이고 `affected_running_vms`는 2다
- **AND** 감사 설명은 `settings cpu.mask=aes,avx512vbmi`다

#### Scenario: 모두 기본값으로 되돌린다

- **WHEN** 남은 값인 `pinned`를 `[]`로 바꾼다
- **THEN** 저장된 설정에서 `cpu`가 빠지고 `affected_running_vms`는 0이다

### Requirement: 리더는 기준이 바뀔 때만 기록하고 흔적을 남긴다

리더는 정리 작업마다(기본 10초) 기준을 다시 셈해 클러스터 상태의 `cpu_baselines`와 다를 때만 쓰고, 모델이나 플래그가 바뀐 아키텍처마다 끝난 기록 Task
`cpu-baseline`과 감사 항목 `cpu.baseline`을 남겨야 한다(SHALL).

#### Scenario: 기준이 내려간다

- **WHEN** 기준이 `Icelake-Server-v7`에서 `Skylake-Server-v5`로 바뀐다
- **THEN** Task의 `previous`·`current`는 그 둘이고 `limited_by`는 `["n4"]`, `running_vms`는 실행 중인 `cluster` VM 수다
- **AND** 감사 설명은 `cpu baseline x86_64 auto: Icelake-Server-v7 -> Skylake-Server-v5 (node n4)`다

#### Scenario: 노드 목록만 바뀐다

- **WHEN** 모델과 플래그가 같고 셈에 든 노드나 경고만 다르다
- **THEN** 기록은 고치되 `since`는 그대로이고 Task를 남기지 않는다

#### Scenario: 업그레이드 중

- **GIVEN** `cpu-models`를 알리지 않은 노드가 있다
- **WHEN** 리더의 정리가 돈다
- **THEN** 기준을 셈하지도 쓰지도 않는다

#### Scenario: 기준이 없어진다

- **WHEN** 설정을 끄거나 고정을 빼서 있던 기준이 없어진다
- **THEN** `current`가 없는 Task와 새 값이 `none`인 감사 항목을 남긴다

### Requirement: 카탈로그 리소스가 사라진 동안 auto 기준을 10분까지 붙잡는다

리더는 노드가 알린 해시의 카탈로그 리소스가 없으면 그 노드가 온라인이고 탐침이 10분 안일 때만 그 아키텍처의 auto 기준을 앞 모델로 붙잡고, 그 뒤에는
그 노드를 빼고 셈하며 경고를 남겨야 한다(SHALL).

#### Scenario: 방금 읽은 노드

- **GIVEN** 앞 기준이 `Cascadelake-Server-v5`이고 온라인 노드 `n5`가 30초 전에 읽은 카탈로그의 리소스가 없다
- **WHEN** 리더가 기준을 다시 셈한다
- **THEN** 모델은 그대로이고 경고에 `the previous baseline is kept for up to 10 minutes`가 든다

#### Scenario: 붙잡지 않는 때

- **WHEN** 탐침이 10분이 지났거나 노드가 꺼졌거나, 설정을 끔이나 고정으로 바꾼다
- **THEN** 앞 기준을 붙잡지 않고 지금 노드와 설정으로 정한다

### Requirement: 기준 조회는 설정과 아키텍처마다 기록한 기준을 답한다

API는 루트 `cluster.read`가 있는 사용자의 `GET /cpu/baseline`에 설정의 모드·`auto_flags`·`mask`와, 노드나 기준이 있는 아키텍처마다 기록한 기준,
셈에 든 노드, 기준을 낮춘 노드(`limited_by`)와 `cluster` 모델 VM 수(`cluster_vms`)를 답해야 한다(SHALL).

#### Scenario: 설정하지 않은 클러스터

- **GIVEN** 설정 `cpu`가 없고 `cluster` 모델 VM도 없다
- **WHEN** `GET /cpu/baseline`을 부른다
- **THEN** `mode`는 `off`이고 `arches`의 `cluster_vms`는 0이다

### Requirement: CLI는 클러스터 CPU 기준과 노드의 CPU를 보고 바꾼다

CLI는 `cpu baseline`과 `node cpu`로 기준과 노드의 CPU를 표로 보이고 `node cpu --refresh`는 다시 읽기 Task가 끝난 뒤 보이며, `settings set cpu.*`를
설정 `cpu`의 변경으로 보내야 한다(SHALL).

#### Scenario: 고정 기준을 CLI로 쓴다

- **WHEN** `settings set cpu.pinned='x86_64:Haswell-v4,-hle;aarch64:neoverse-n1'`를 돌린다
- **THEN** 아키텍처마다 모델과 플래그인 `cpu.pinned` 항목 둘을 보내고, 아키텍처나 모델이 없거나 플래그에 부호가 없으면 보내지 않고 오류로 끝난다

#### Scenario: 기준 보기

- **WHEN** `cpu baseline`을 돌린다
- **THEN** `ARCH`·`CPU`·`MODE`·`LIMITED-BY`·`CLUSTER-VMS` 열이 보이고, 기준이 없는 아키텍처의 CPU는 `host (no baseline)`이다

### Requirement: 웹 설정은 켤 수 없는 노드가 있는 고정을 확인받아 저장한다

웹 화면은 설정의 CPU 칸에서 바꾼 칸만 `PATCH /settings`로 보내고, 409 `cpu_baseline_unsupported`면 켤 수 없는 노드와 까닭을 보인 뒤 사용자가 "그래도 고정"을
누를 때만 `force`를 붙여 다시 보내야 한다(SHALL).

#### Scenario: 그래도 고정

- **GIVEN** `n4`가 `Icelake-Server-v7`을 켤 수 없다
- **WHEN** 이 모델을 고정해 저장한다
- **THEN** 노드 `n4`와 까닭이 보이고, "그래도 고정"을 누르면 같은 변경에 `force: true`를 붙여 보낸다

#### Scenario: 고정으로 바꾼다

- **GIVEN** 지금 기준이 있다
- **WHEN** 기준을 "고정"으로 바꾼다
- **THEN** 고정 모델과 플래그가 지금 기준으로 미리 차고, 저장된 숨김 목록이 끈 이름은 넣지 않는다

#### Scenario: 저장한 뒤

- **WHEN** 저장의 답이 `affected_running_vms` 2다
- **THEN** 실행 중 VM 2대가 지금 CPU를 유지한다고 알리고 `/vms?cpu=pending` 링크를 보인다

#### Scenario: 다른 사람이 먼저 바꿨다

- **GIVEN** 고치는 동안 다른 관리자가 설정 `cpu`를 바꿨다
- **WHEN** 저장한다
- **THEN** 고치기 시작할 때의 revision을 `If-Match`로 보내 412를 받고, 바꾼 것을 버리고 다시 읽는 단추를 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드는 자기 QEMU의 CPU 카탈로그를 해시 이름으로 올린다 | `crates/orbivisord/src/cpu.rs::publish` `crates/orbivisor-qemu/src/cpu.rs::build_catalog` `crates/orbivisor-types/src/cpu.rs::CpuCatalogSpec` | `crates/orbivisord/src/checks.rs::the_cpu_catalog_is_published_by_hash` `crates/orbivisord/src/checks.rs::a_catalog_another_node_published_is_reused` `crates/orbivisord/src/checks.rs::the_cpu_probe_waits_for_the_feature_and_keeps_the_last_catalog` | 시험 |
| QEMU 바이너리가 바뀌면 다시 읽고 실패하면 앞 카탈로그를 둔다 | `crates/orbivisord/src/cpu.rs::poll` `crates/orbivisord/src/cpu.rs::RETRY_FAILED` | `crates/orbivisord/src/cpu.rs::the_watch_probes_again_when_the_binary_changes` `crates/orbivisord/src/cpu.rs::a_failed_probe_is_retried_later` `crates/orbivisord/src/cpu.rs::a_failure_keeps_the_last_catalog` `crates/orbivisord/src/checks.rs::the_cpu_probe_waits_for_the_feature_and_keeps_the_last_catalog` | 시험 |
| 관리자는 노드의 CPU를 다시 읽게 할 수 있다 | `crates/orbivisor-api/src/cpu.rs::refresh_node_cpu` `crates/orbivisord/src/cpu.rs::CpuRefresh` `web/src/cpu/NodeCpuSection.tsx` | `crates/orbivisor-api/tests/cpu_models.rs::a_node_cpu_refresh_is_a_task_on_that_node` `crates/orbivisord/src/checks.rs::a_refresh_reads_again_through_the_checker` | 시험 |
| 쓰지 않는 카탈로그는 한 시간 뒤에 지운다 | `crates/orbivisor-api/src/janitor.rs::unused_catalogs` | `crates/orbivisor-api/src/janitor.rs::unused_cpu_catalogs_go_after_an_hour` | 시험 |
| 노드의 CPU 조회는 탐침 결과와 카탈로그를 펼쳐 보인다 | `crates/orbivisor-api/src/cpu.rs::get_node_cpu` `crates/orbivisor-api/src/cpu.rs::node_cpu_info` | `crates/orbivisor-api/tests/cpu_models.rs::cpu_views_show_what_each_node_can_run` | 시험 |
| auto 기준은 모든 x86_64 노드가 켤 수 있는 가장 좋은 모델이다 | `crates/orbivisor-types/src/cpu.rs::baseline` `crates/orbivisor-types/src/cpu.rs::auto` | `crates/orbivisor-types/src/cpu.rs::auto_baseline_picks_the_best_common_model` `crates/orbivisor-types/src/cpu.rs::auto_flags_add_what_every_node_supports` | 시험 (실기 미확인) |
| 고정 기준을 켤 수 없는 노드가 있으면 force로만 저장한다 | `crates/orbivisor-api/src/cpu.rs::apply_settings` `crates/orbivisor-types/src/cpu.rs::pinned` | `crates/orbivisor-api/tests/cpu_models.rs::cpu_settings_are_checked_and_count_the_affected_vms` `crates/orbivisor-types/src/cpu.rs::pinned_baseline_keeps_its_model_and_names_weak_nodes` | 시험 |
| 설정 cpu는 맞춰 저장하고 영향 받는 실행 중 VM 수를 답한다 | `crates/orbivisor-api/src/cpu.rs::apply_settings` `crates/orbivisor-api/src/cpu.rs::affected_running_vms` | `crates/orbivisor-api/tests/cpu_models.rs::cpu_settings_are_checked_and_count_the_affected_vms` | 시험 |
| 리더는 기준이 바뀔 때만 기록하고 흔적을 남긴다 | `crates/orbivisor-api/src/cpu_baseline.rs::try_record` `crates/orbivisor-api/src/cpu_baseline.rs::merge` | `crates/orbivisor-api/tests/cpu_models.rs::a_weaker_node_lowers_the_auto_baseline_and_running_vms_avoid_it` `crates/orbivisor-api/tests/cpu_models.rs::the_leader_does_not_record_a_baseline_during_an_upgrade` `crates/orbivisor-api/src/cpu_baseline.rs::the_same_cpu_keeps_since_and_previous_but_takes_new_nodes_and_warnings` `crates/orbivisor-api/src/cpu_baseline.rs::a_lower_baseline_records_the_previous_cpu_and_a_removed_one_is_a_change` | 시험 |
| 카탈로그 리소스가 사라진 동안 auto 기준을 10분까지 붙잡는다 | `crates/orbivisor-api/src/cpu_baseline.rs::compute` `crates/orbivisor-api/src/cpu_baseline.rs::CATALOG_HOLD_SECS` | `crates/orbivisor-api/src/cpu_baseline.rs::a_missing_catalog_holds_the_auto_baseline_only_briefly_and_only_for_its_arch` | 시험 |
| 기준 조회는 설정과 아키텍처마다 기록한 기준을 답한다 | `crates/orbivisor-api/src/cpu.rs::get_cpu_baseline` `crates/orbivisor-api/src/cpu.rs::cpu_baselines` | — | 코드 |
| CLI는 클러스터 CPU 기준과 노드의 CPU를 보고 바꾼다 | `crates/orbivisorctl/src/cpu.rs::cpu` `crates/orbivisorctl/src/cpu.rs::node_cpu` `crates/orbivisorctl/src/cli.rs::cpu_pinned_value` | `crates/orbivisorctl/src/cpu.rs::commands_print_tables` `crates/orbivisorctl/src/cli.rs::settings_set_takes_cpu_keys` | 시험 |
| 웹 설정은 켤 수 없는 노드가 있는 고정을 확인받아 저장한다 | `web/src/cpu/CpuSettingsSection.tsx::cpuPatch` `web/src/cpu/CpuSettingsSection.tsx::CpuSettingsSection` | `web/src/cpu/cpu.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-19-cpu-models-design.md`와 계획 63이 전부를 만들었다. 코드 주석의 "리뷰 1·2"는 계획 63의
  검토에서 고친 것이다(10분 붙잡기).
- **실기 확인**: 계획 63은 x86 KVM의 못 쓰는 기능, x86 auto 기준, `host`의 교차 CPU 경고를 배포 서버에서 볼 수 없었고 약한 노드는 합성 카탈로그로만
  봤다고 적었다. CPU가 서로 다른 x86 KVM 노드가 섞인 클러스터에서 확인되지 않은 요구사항 셋 가운데 이 스펙의 하나(auto 기준)에 "(실기 미확인)"을
  붙였다(남은 둘은 `cpu-models`의 도는 VM 받기와 `host`·`max` 경고다).
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` "클러스터 CPU 기준" — "CPU 기준" 카드가 인프라 › 노드·클러스터의 클러스터 보기에 있다 — 관리 › 설정의 CPU 칸 안에만
    있다(`web/src/cpu/CpuSettingsSection.tsx`). `docs/guide/web-ui.md`는 맞다.
  - `docs/guide/cluster.md` "리더가 기록한다"와 `docs/guide/web-ui.md` 기록 작업 줄 — Task `cpu-baseline`에 영향 받는 실행 중 `cluster` VM 수가 있다 —
    그 아키텍처의 실행 중 `cluster` VM 전부의 수라, 이미 새 기준과 같은 CPU로 도는 VM도 센다
    (`crates/orbivisor-api/src/cpu_baseline.rs::running_cluster_vms`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 관리자는 노드의 CPU를 다시 읽게 할 수 있다: 끝나지 않은 Task 돌려주기, 위트니스 400, 오프라인 409, "끝나지 않거나 올리지
    못한다", "웹의 노드 상세"의 단추 조건(시험은 `cluster.read`가 없을 때 칸이 없는 것만 본다).
  - 고정 기준을 켤 수 없는 노드가 있으면 force로만 저장한다: `host` 고정의 오류 코드(시험은 400만 본다), 다른 아키텍처의 고정,
    "숨김 목록과 고정".
  - 노드는 자기 QEMU의 CPU 카탈로그를 해시 이름으로 올린다: "올리지 못한다".
  - 노드의 CPU 조회는 탐침 결과와 카탈로그를 펼쳐 보인다: "고정 기준을 켤 수 없는 노드".
  - auto 기준은 모든 x86_64 노드가 켤 수 있는 가장 좋은 모델이다: 꺼진 노드와 유지보수 노드, "후보 모델".
  - 리더는 기준이 바뀔 때만 기록하고 흔적을 남긴다: "기준이 없어진다"의 감사 글.
  - CLI는 클러스터 CPU 기준과 노드의 CPU를 보고 바꾼다: 기준이 없는 아키텍처의 `host (no baseline)`, 모델이 없는 `cpu.pinned` 값의 거절, `node cpu --refresh`가
    Task의 끝을 기다리는 것.
- **다루지 않는 것**:
  - 기능 `cpu-models`를 모든 노드가 알리기 전에 설정 `cpu`의 변경을 409로 거절하는 것, 모델과 플래그 이름의 문법과 확인, 켤 때 모델 `cluster`와 숨김 목록을 CPU로
    펴는 것, 노드가 그 CPU를 켤 수 있는지의 판단, 기준이나 숨김 목록이 바뀐 뒤 도는 VM의 보류와 옮기기, 모델·플래그 목록 — `cpu-models`
  - 노드 합류의 규칙 — `cluster-membership`(기준보다 약한 노드가 들어오면 기준이 내려가는 것은 위 "약한 노드가 들어온다"), Task의 조회와 공통 규칙 — `tasks`
- **남은 의문**(결함 의심은 코드로만 확인, 재현하지 않음):
  - 결함 의심: 고정 기준이 켠 플래그를 숨김 목록에 더하면 뒤의 `cpu` 설정 변경이 막힌다. 지금 동작 — `pinned`에 `+aes`가 있을 때 `mask`에 `aes`를
    더하는 것은 받지만, 그 뒤에는 `pinned`를 함께 바꾸지 않는 모든 `cpu` 변경(`mask`를 `[]`로 되돌리기도)이 400 `cpu_flag_masked`다. 의심하는 까닭 —
    고정 플래그를 바꿀 숨김 목록이 아니라 저장된 숨김 목록으로 보며, VM 플래그는 저장된 것을 다시 보지 않는다. 같은 까닭으로 `pinned`에 그 플래그를 둔 채 함께 보내도 400이고, 고정에서
    플래그를 빼야 풀린다. 앵커 —
    `crates/orbivisor-api/src/cpu.rs::apply_settings`, `crates/orbivisor-api/src/cpu.rs::check_flags`.
  - 결함 의심: 고정 기준에서 숨김 이름을 모르는 QEMU의 노드를 켤 수 없는 노드로 센다. 지금 동작 — 다른 노드가 아는 숨김 이름을 기준에 끄고 그대로
    판단해, 그 이름을 모르는 노드를 `limited_by`와 409 `cpu_baseline_unsupported`에 넣는다. 의심하는 까닭 — 실제로 켤 때는 모르는 숨김 이름을 빼므로 그
    노드는 `cluster` VM을 켤 수 있다. 앵커 — `crates/orbivisor-types/src/cpu.rs::mask_flags`, `crates/orbivisor-types/src/cpu.rs::node_runs`,
    `crates/orbivisor-types/src/cpu.rs::resolve`.
  - 의문: 기준을 쓴 뒤 Task `cpu-baseline`을 만들지 못하면 로그 경고만 남기고 다시 만들지 않는다(다음 셈에서는 달라진 것이 없다). 감사 항목은 남고, HA 검사의
    기록 Task도 실패하면 경고만 남긴다. 의도인지 정하지 못했다(`crates/orbivisor-api/src/cpu_baseline.rs::try_record`).
  - 결함 의심(대장 `Q-560`, 주인은 `raft-voters`): 리더가 관찰 노드 목록을 쓸 때 기준이 지워지고, 다음 정리 작업(기본 10초)이 다시 셈할 때까지 `cluster` 모델 VM이 기준 없이 켜진다.
    앵커 — `crates/orbivisor-cluster/src/voters.rs::write_observers`.
