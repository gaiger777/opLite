# dr-failover

> 기준 main `79184548` (2026-12-27) · 도메인 protection · 계보 계획 76 · 안내서 `docs/guide/backup.md#장애-조치disasterplanned`

## Purpose

장애 조치는 복구 계획의 VM을 이 클러스터에서 원본 이름으로 되살린다. 운영 클러스터를 잃었을 때의 재해 장애 조치와 운영 VM을 끄고 옮기는 계획된 이전이 있고, 그 뒤에
되돌아온 운영 쪽 VM을 멈추고 반대 방향으로 다시 보호하는 일까지 맡는다. 운영 클러스터를 잃었거나 옮기려는 DR 쪽 관리자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 장애 조치는 계획 이름과 방식을 확인한다

API는 `POST /dr-plans/{key}/actions/failover`의 `confirm`이 계획 이름과 같지 않으면 400 `dr_confirm_mismatch`로, `mode: planned`에 `point_in_time`,
`skip_vms`, `allow_missing`을 주면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 확인 문구가 다르다

- **WHEN** 계획 `web-tier`에 `{"mode": "disaster", "confirm": "web"}`로 부른다
- **THEN** 400 `dr_confirm_mismatch`이고 실행이 생기지 않는다

#### Scenario: 운영 클러스터의 원격이 없다

- **GIVEN** 계획의 `source` 원격이 등록돼 있지 않다
- **WHEN** 이름을 맞게 주고 장애 조치를 부른다
- **THEN** 409 `dr_source_missing`이다

#### Scenario: CLI로 시작한다

- **WHEN** `orbivisorctl dr failover web-tier`를 `--mode`나 `--confirm` 없이 실행한다
- **THEN** 요청을 보내지 않고 사용법 오류로 끝난다
- **AND** 둘을 주면 `mode`와 `confirm`을 보내고, `--wait`는 `dr test --wait`처럼 끝까지 따라간다

### Requirement: 계획된 이전은 운영 VM을 끄기 전에 끝까지 갈 수 있는지 본다

API는 `mode: planned`를 받으면 운영 클러스터에 10초 안에 닿는지와 양쪽의 준비를 보고, 닿지 않으면 409 `dr_source_unreachable`, 준비가 하나라도 모자라면
409 `dr_planned_preflight`로 거절하며 어느 운영 VM도 끄지 않아야 한다(SHALL).

#### Scenario: 준비가 모자라다

- **GIVEN** 원격 토큰이 `admin`이 아니거나, 계획의 VM이 운영 쪽에 없거나, 이 클러스터에 받을 백업 풀이 없다
- **WHEN** 계획된 이전을 부른다
- **THEN** 409 `dr_planned_preflight`이고 `details.problems`에 `token_role`, `vm_missing`, `no_receiving_pool` 같은 `code`가 문제마다 있다
- **AND** 운영 쪽에 정지 요청이 가지 않는다

#### Scenario: 운영 쪽에 닿지 않는다

- **WHEN** 원격이 답하지 않는 때에 계획된 이전을 부른다
- **THEN** 409 `dr_source_unreachable`이다

#### Scenario: 나머지 문제

- **GIVEN** 운영 쪽에 이 클러스터의 원격이 없거나, `db1`의 백업도 `source_backup_pool`도 없거나, 운영 쪽 목록을 읽지 못한다
- **WHEN** 계획된 이전을 부른다
- **THEN** `problems`에 차례로 `no_remote_here`, `no_backup_pool`, `unreadable`이 있다
- **AND** 운영 VM의 지금 NIC로 본 네트워크·보안 그룹의 대상이나 복원 풀·노드가 이 클러스터에 없으면 `dr_readiness`, 이 계획이 되살리지 않은 같은 이름의 VM이 있으면
  `dr_name_taken`이다

#### Scenario: 등록한 뒤 CA를 교체했다

- **WHEN** 운영 쪽 원격 목록의 `cluster_identity` 또는 `ca_fingerprint`가 이 클러스터의 고정 식별자나 현재 CA 지문과 일치한다
- **THEN** 이 클러스터가 운영 쪽에 등록된 것으로 본다

### Requirement: 계획된 이전은 뒤 그룹부터 끄고 마지막 백업을 받은 뒤 되살린다

리더는 계획된 이전에서 운영 VM을 그룹의 역순으로 끄고, 꺼진 VM마다 새 백업을 떠 이 클러스터로 복제한 뒤, 모든 VM의 사본이 `ready`로 온 다음에만 첫 그룹의
복원을 시작해야 한다(SHALL).

#### Scenario: 준비의 차례

- **GIVEN** 그룹이 `db`, `web` 차례인 계획이다
- **WHEN** 계획된 이전이 돈다
- **THEN** `web`의 VM이 꺼진 뒤에 `db`의 VM에 정지를 보내고, 단계의 `prepare.stage`는 `shutdown`, `backup`, `replicate`, `done`으로 간다
- **AND** 복원은 `db`부터 시작하고 준비에 든 시간은 `prepare_secs`에 적힌다

#### Scenario: 게스트가 꺼지지 않는다

- **GIVEN** 정지를 보낸 지 300초가 지나도 운영 VM이 켜져 있다
- **WHEN** 리더가 다시 본다
- **THEN** 강제 정지를 보내고, 처음부터 900초 안에 꺼지지 않으면 그 VM은 `failed`다

#### Scenario: 마지막 백업의 자리

- **GIVEN** 운영 쪽 `web1`의 가장 새 백업이 풀 `backups`에 있고, 이 클러스터의 지금 복구 지점은 풀 `bk`에 있다
- **WHEN** 꺼진 `web1`을 백업하고 복제한다
- **THEN** 백업은 `web1-dr-<실행 id 끝 8자>`라는 이름으로 `backups`에 증분을 청하고, 사본은 `bk`로 온다. 다시 불러도 백업은 하나다
- **AND** 운영 쪽 백업이 없으면 `source_backup_pool`에 뜨고, 이 클러스터에 복구 지점이 없으면 이름이 가장 앞선 백업 풀로 받는다

#### Scenario: 백업과 복제가 오래 걸린다

- **WHEN** 꺼진 VM의 백업과 복제가 86400초 안에 끝나지 않는다
- **THEN** 그 VM은 `failed`다. 답이 없는 부름은 60초마다 다시 한다
- **AND** 운영 쪽을 읽지 못하는 동안에는 상한으로 끝내지 않고 `last_error`를 적으며 기다린다

### Requirement: 계획된 이전의 준비는 전부 아니면 전무다

리더는 계획된 이전에서 어느 VM이든 준비에 실패하면 `on_timeout`과 상관없이 VM을 하나도 복원하지 않고, 이 실행이 끈 운영 VM 가운데 준비에 실패했거나 복원을
시작하지 않고 건너뛴 것을 다시 켜야 한다(SHALL).

#### Scenario: 한 VM의 정지가 실패한다

- **GIVEN** `web1`은 꺼졌고 `db1`의 준비가 실패했다
- **WHEN** 리더가 실행을 이어 간다
- **THEN** 복원 Task는 하나도 나가지 않고, 아직 끄지 않은 VM에는 정지를 보내지 않으며, `web1`에는 시작을 보낸다
- **AND** 실행은 `failed`이고 `error`에 "a planned failover recovers all VMs or none"이 있다

#### Scenario: 다시 켜지 못한다

- **GIVEN** 다시 켜기에 운영 쪽이 닿지 않거나, 5xx·429나 409 `vm_busy`로 답한다
- **WHEN** 60~300초 간격으로 다시 해서 1800초가 지난다
- **THEN** 단계의 `prepare.restart_error`에 까닭을 적고 실행이 끝난다. 그 밖의 4xx면 다시 하지 않고 곧 적는다

#### Scenario: 운영 쪽 토큰이 거절된다

- **GIVEN** 준비하는 중에 운영 클러스터가 401이나 403으로 답한다
- **WHEN** 리더가 운영 쪽을 읽는다
- **THEN** 준비 중이던 VM은 모두 `failed`다. 닿지 않음과 5xx는 실패가 아니라 `last_error`를 적고 기다린다

#### Scenario: 준비가 끝난 뒤 복원이 실패한다

- **GIVEN** 모든 VM의 사본이 왔고 이 클러스터에서 `web1`의 복원이나 시작이 실패했다
- **WHEN** 실행이 끝난다
- **THEN** `web1`은 `failed`이고 운영 쪽 `web1`은 다시 켜지 않는다(두 쪽 모두 꺼진 채 남는다)

#### Scenario: 이미 꺼져 있던 운영 VM

- **GIVEN** 운영 쪽 `db1`이 처음부터 꺼져 있다
- **WHEN** 준비가 `db1` 차례에 이른다
- **THEN** 정지를 보내지 않고 백업부터 하며, 준비가 실패해도 `db1`을 켜지 않는다

#### Scenario: 계획된 이전을 취소한다

- **GIVEN** 이 실행이 `web1`을 껐고 `web1`의 복원은 시작하지 않았다
- **WHEN** 취소한다
- **THEN** 운영 쪽 `web1`에 시작을 보내고 그것이 끝나야 실행이 `cancelled`가 된다
- **AND** 운영 쪽에 닿지 않으면 한 번만 해 보고 `restart_error`를 적으며, 409 `vm_busy`면 상한까지 다시 한다

### Requirement: 장애 조치는 원본 이름과 계획의 맵으로 되살린다

리더는 장애 조치에서 VM을 원본 이름과 라벨 `orbivisor.io/dr=<계획>`으로 계획의 `folder`에 복원하고, 백업이 쓰는 네트워크·보안 그룹·IP를 계획의 맵과 규칙으로
바꿔야 한다(SHALL).

#### Scenario: 맵으로 되살린다

- **GIVEN** 계획의 `networks`가 `lan`을 `dr-lan`으로 보낸다
- **WHEN** 재해 장애 조치가 `web1`을 복원한다
- **THEN** 새 VM의 이름은 `web1`이고 NIC는 `dr-lan`에 붙으며 라벨은 `orbivisor.io/dr=web-tier`다
- **AND** 계획의 `folder`가 그사이 지워졌으면 경고 로그를 남기고 복원의 기본 폴더에 둔다

#### Scenario: 같은 이름의 VM이 이미 있다

- **GIVEN** 이 계획의 라벨이 없는 VM `web1`이 이 클러스터에 있다
- **WHEN** 재해 장애 조치가 `web1` 차례에 이른다
- **THEN** 그 VM의 단계만 `failed`이고 오류는 `dr_name_taken`으로 시작한다. 있던 VM은 그대로다

#### Scenario: 백업에 없는 NIC의 규칙과 GPU 풀

- **GIVEN** 백업한 `web1`의 NIC는 하나인데 계획의 IP 규칙은 NIC 0과 1의 것이고, `gpu_pools`가 `gpu-a`를 `gpu-b`로 보낸다
- **WHEN** `web1`을 복원한다
- **THEN** NIC 1의 규칙은 경고 로그를 남기고 버리며, `web1`이 `gpu-a`를 쓰면 새 VM은 `gpu-b`를 쓴다

### Requirement: 다시 돌린 장애 조치는 이미 되살린 VM을 다시 만들지 않는다

리더는 모두 되살리지는 못하고 끝난 장애 조치를 그사이 되돌리지 않고 다시 돌릴 때, 이 계획의 라벨을 가진 같은 이름의 VM이 있으면 복원하지 않고, 지난 실행에서
`ready`였던 VM은 `skipped`로 지나고 `ready`가 되지 못한 VM은 이어 받아 시작해야 한다(SHALL).

#### Scenario: 일부만 된 뒤 다시 돌린다

- **GIVEN** 지난 장애 조치에서 `db1`은 `ready`였고 `web1`은 복원만 되고 켜지지 못했다
- **WHEN** 장애 조치를 다시 시작한다
- **THEN** `db1`은 "already recovered by this plan"으로 `skipped`이고 `web1`은 새 복원 없이 켜져 그룹의 기다림으로 간다
- **AND** 나머지가 모두 `ready`면 실행은 `succeeded`다

### Requirement: 장애 조치는 도는 시험을 끊고 시작한다

API는 시험이 도는 계획에 장애 조치를 받으면 거절하지 않고 그 시험을 `cancelled`와 `preempted: true`로 끝낸 뒤 장애 조치를 시작해야 한다(SHALL).

#### Scenario: 시험 도중 장애 조치를 누른다

- **GIVEN** 계획 `web-tier`의 시험이 `running`이다
- **WHEN** 이름을 맞게 주고 장애 조치를 부른다
- **THEN** 202이고 시험의 `preempted_by`와 장애 조치의 `preempted_test`가 서로를 가리킨다
- **AND** 끊긴 시험의 켜진 시험 VM은 강제로 꺼지고, 자동 뒷정리는 장애 조치가 끝난 뒤에 시작된다

#### Scenario: 다른 장애 조치가 돌고 있다

- **WHEN** 장애 조치가 도는 동안 장애 조치를 또 부른다
- **THEN** 409 `dr_run_active`다

### Requirement: 재해 장애 조치가 끝나면 멈춰야 할 운영 VM을 적는다

리더는 재해 장애 조치가 끝나면 그 실행이 만들거나 이어 받아 지금 있는 VM마다 이름, 운영 쪽 VM id, 운영 원격의 고정 식별자(없으면 CA 지문)를 계획의
`status.source_fence_pending`에 더해야 한다(SHALL).

#### Scenario: 재해 장애 조치가 끝난다

- **GIVEN** 재해 장애 조치가 `db1`과 `web1`을 되살렸다
- **WHEN** 실행이 끝난다
- **THEN** 목록에 `db1`과 `web1`이 `source_id`, `ca_fingerprint`와 함께 있다. 뒤 칸은 원격의 식별자다. 켜지지 못한 VM도 있으면 든다

### Requirement: 운영 클러스터가 돌아오면 두 벌을 알린다

경보 엔진은 `source_fence_pending`이 비지 않은 계획의 `source` 원격에 닿으면 `dr_source_returned`를 울리고, 목록이 비거나 원격에 다시 닿지 않으면 풀어야 한다(SHALL).

#### Scenario: 운영 쪽이 다시 켜진다

- **GIVEN** 목록에 `db1`이 있다
- **WHEN** 원격이 닿는다. 끊긴 적이 없어도 같다
- **THEN** `dr_source_returned`가 그 계획을 대상으로 울리고, 엔진이 운영 VM을 스스로 끄지는 않는다
- **AND** 목록이 비워지면 풀린다

### Requirement: 운영 쪽 VM 막기는 기록한 id가 맞는 VM을 끈다

API는 `POST /dr-plans/{key}/actions/fence-source`를 받으면 목록에 `source_id`가 있는 VM을 운영 클러스터에서 이름으로 찾아 id가 같을 때만 강제로 끄고 원하는 상태를
`stopped`로 두며, 기록한 식별자가 있고 원격의 고정 식별자(없으면 CA 지문)와 다르면 끄지 않아야 한다(SHALL).

#### Scenario: 돌아온 운영 VM을 끈다

- **GIVEN** 목록에 `db1`과 `web1`이 있고, 운영 쪽 `web1`은 그 뒤에 새로 만든 다른 VM이다
- **WHEN** `fence-source`를 부른다
- **THEN** 200이고 `results`는 `db1`이 `stopped`, `web1`이 `different_vm`이며 둘 다 목록에서 빠진다
- **AND** 원격의 식별자가 장애 조치 때와 다르면 `different_cluster`로 끄지 않고 목록에 둔다

#### Scenario: 시작할 수 없다

- **WHEN** 목록이 비었거나, 원격에 닿지 않거나, 원격 토큰의 역할이 `viewer`인 때에 부른다
- **THEN** 차례로 409 `dr_nothing_to_fence`, 409 `dr_source_unreachable`, 409 `dr_fence_preflight`다

#### Scenario: 운영 쪽에 없거나 끄지 못한다

- **GIVEN** 원격 토큰의 역할이 `operator`이고, 운영 쪽에 `db1`이 없으며 `web1`의 정지는 거절된다
- **WHEN** `fence-source`를 부른다
- **THEN** `db1`은 `not_found`로 목록에서 빠지고, `web1`은 `failed`로 `pending`에 남는다
- **AND** `orbivisorctl dr fence-source`는 남은 VM이 있으면 끝 코드 1이다. `-o json`이면 답을 찍고 0이다

#### Scenario: 같은 운영 클러스터에서 CA를 바꿨다

- **WHEN** CA 지문은 바뀌었지만 저장한 식별자가 원격의 `cluster_identity`와 같고 VM의 이름과 id가 일치한다
- **THEN** CA 교체만으로는 `different_cluster`에 해당하지 않는다

### Requirement: 막기 목록은 운영 쪽을 건드리지 않고 비울 수 있다

API는 `POST /dr-plans/{key}/actions/clear-fence`를 받으면 운영 클러스터에 아무 요청도 보내지 않고 `source_fence_pending`을 비운 뒤 200으로 계획을 돌려주고, 비운 VM
이름을 감사 기록에 남겨야 한다(SHALL).

#### Scenario: 손으로 확인한 뒤 비운다

- **GIVEN** 목록에 `web1`이 있다
- **WHEN** 관리자가 `clear-fence`를 부른다
- **THEN** 200이고 목록은 비며 감사 기록은 `dr-plan clear-fence web-tier (web1)`이다
- **AND** 이미 빈 목록이어도 200이다. CLI는 `dr clear-fence`다

### Requirement: 다시 보호는 되살린 VM을 원격으로 복제하는 백업 작업을 둔다

API는 `POST /dr-plans/{key}/actions/reprotect`를 받으면 라벨 `orbivisor.io/dr=<계획>`의 VM을 고르고 요청의 `remote`·`pool`로 복제하는 백업 작업
`dr-reprotect-<계획>`을 만들거나 바꿔야 한다(SHALL).

#### Scenario: 처음 만들고 다시 부른다

- **GIVEN** 계획이 되살린 VM이 있고 이 클러스터에 백업 풀 `bk`가 있다
- **WHEN** `remote`, `pool`, `schedule`과 `backup_pool: "bk"`를 주고 부른다. CLI는 `dr reprotect`다
- **THEN** 201이고 백업 작업이 켜진 채 생긴다
- **AND** 다시 부르면 200이고, 주지 않은 `schedule`과 `keep`은 있던 값 그대로다

#### Scenario: 되살린 VM이 없다

- **WHEN** 이 계획의 라벨을 가진 VM이 없는 때에 부른다
- **THEN** 409 `dr_no_recovered_vms`다. 새 작업인데 `schedule`이 없으면 400이다

#### Scenario: 백업 풀을 주지 않는다

- **WHEN** 처음 만들면서 `backup_pool`을 주지 않는다
- **THEN** 계획의 `pool`을 쓰고, 그것이 백업 풀이 아니면 400이다. 이미 있는 작업이면 그 작업의 풀을 그대로 쓴다

#### Scenario: 꺼 둔 작업이 있다

- **GIVEN** `dr-reprotect-web-tier`가 꺼져 있고 `store`, `copy_to`, `full_every`가 정해져 있다
- **WHEN** 다시 부른다
- **THEN** 작업은 켜지고 그 세 칸은 그대로다

### Requirement: 웹 장애 조치 창은 방식을 고르고 계획 이름을 쳐야 열린다

웹의 장애 조치 창은 방식을 기본값 없이 고르게 하고, 방식을 고르고 계획 이름을 그대로 친 뒤에만 확정 단추를 열며, `skip_vms`와 `point_in_time`은 `disaster`에만 실어야 한다(SHALL).

#### Scenario: 재해 방식을 고른다

- **GIVEN** `web2`에 복구 지점이 없고 `web1`이 RPO 목표를 넘었다
- **WHEN** `disaster`를 고른다
- **THEN** 마지막 복제 뒤의 데이터를 잃는다는 경고와 두 VM의 이름이 보이고, 계획 이름을 치기 전에는 "Fail over"가 꺼져 있다

#### Scenario: 계획된 이전이 사전 검사에 걸린다

- **WHEN** `planned`를 고른다
- **THEN** 운영 쪽에서 끌 VM의 이름이 보인다
- **AND** 409 `dr_planned_preflight`가 오면 문제마다 고칠 곳을 문장으로 보이고, 모르는 `code`는 서버의 글을 그대로 보인다

#### Scenario: 다른 실행이 돌고 있다

- **WHEN** 시험이 도는 계획에서 "Failover"를 누른다
- **THEN** 창이 도는 시험을 끊는다고 알린다. 도는 것이 장애 조치나 뒷정리면 단추가 꺼져 있다

### Requirement: 웹 계획 화면은 막아야 할 운영 VM을 띠로 알리고 막기와 다시 보호를 받는다

웹 화면의 복구 계획은 `source_fence_pending`이 비지 않으면 그 VM을 띠로 누구에게나 보이고, 막기는 계획 이름을 친 뒤에, 비우기는 확인을 받은 뒤에 관리자만 보내게 해야 한다(SHALL).

#### Scenario: 막고 결과를 본다

- **GIVEN** 목록에 `db1`과 `web1`이 있다
- **WHEN** 관리자가 막기를 눌러 계획 이름을 치고 확정한다
- **THEN** `fence-source`가 나가고, VM마다의 결과와 아직 남은 VM이 화면에 보인다
- **AND** 비우기의 확인 창은 운영 쪽에 아무것도 하지 않는다고 적는다

#### Scenario: 다시 보호 창을 연다

- **GIVEN** 지난 장애 조치가 있는 계획이다. 없으면 "다시 보호" 단추가 없다
- **WHEN** 창을 연다
- **THEN** 있는 `dr-reprotect-<계획>`의 원격·풀·시각·요일·보존을 채워 그대로 보내고, 새 작업이면 시각 `03:00`과 최근 7개를 제안한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 장애 조치는 계획 이름과 방식을 확인한다 | `crates/orbivisor-api/src/dr/mod.rs::failover_plan` `crates/orbivisorctl/src/dr.rs::act` | `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` `crates/orbivisorctl/src/dr.rs::failover_sends_mode_and_confirm` `crates/orbivisorctl/src/dr.rs::parses_flags_and_requires_what_is_needed` | 시험 |
| 계획된 이전은 운영 VM을 끄기 전에 끝까지 갈 수 있는지 본다 | `crates/orbivisor-api/src/dr/mod.rs::planned_preflight` `crates/orbivisor-api/src/dr/mod.rs::reach` `crates/orbivisor-api/src/dr/scheduler.rs::is_here` `crates/orbivisor-api/src/cluster.rs::identities` | `crates/orbivisor-api/tests/dr.rs::planned_failovers_check_the_source_before_stopping_anything` `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` | 시험 |
| 계획된 이전은 뒤 그룹부터 끄고 마지막 백업을 받은 뒤 되살린다 | `crates/orbivisor-types/src/dr.rs::advance_prepare` `crates/orbivisor-types/src/dr.rs::prepare_step` `crates/orbivisor-api/src/dr/scheduler.rs::SourceSide` | `crates/orbivisor-api/tests/dr.rs::a_planned_failover_stops_backs_up_and_replicates_the_source_first` `crates/orbivisor-types/src/dr/tests.rs::planned_failover_prepares_the_source_first` | 시험 |
| 계획된 이전의 준비는 전부 아니면 전무다 | `crates/orbivisor-types/src/dr.rs::advance_prepare` `crates/orbivisor-types/src/dr.rs::source_tail` `crates/orbivisor-types/src/dr.rs::not_recovered` `crates/orbivisor-api/src/dr/scheduler.rs::classify` | `crates/orbivisor-types/src/dr/tests.rs::planned_stop_spares_the_rest_and_restarts_what_it_stopped` `crates/orbivisor-types/src/dr/tests.rs::source_restarts_retry_until_done_or_given_up` `crates/orbivisor-types/src/dr/tests.rs::a_denied_source_read_fails_the_preparation` `crates/orbivisor-types/src/dr/tests.rs::a_cancelled_planned_failover_restarts_once` | 시험 |
| 장애 조치는 원본 이름과 계획의 맵으로 되살린다 | `crates/orbivisor-types/src/dr.rs::restore_action` `crates/orbivisor-api/src/dr/scheduler.rs::restore` | `crates/orbivisor-api/tests/dr.rs::a_disaster_failover_uses_source_names_and_maps` | 시험 |
| 다시 돌린 장애 조치는 이미 되살린 VM을 다시 만들지 않는다 | `crates/orbivisor-api/src/dr/scheduler.rs::restore` `crates/orbivisor-api/src/dr/scheduler.rs::ready_before` | `crates/orbivisor-api/tests/dr.rs::a_disaster_failover_uses_source_names_and_maps` `crates/orbivisor-types/src/dr/tests.rs::a_rerun_takes_over_vms_that_never_started` | 시험 |
| 장애 조치는 도는 시험을 끊고 시작한다 | `crates/orbivisor-api/src/dr/mod.rs::preempt_test` `crates/orbivisor-api/src/dr/scheduler.rs::stop_preempted` | `crates/orbivisor-api/tests/dr.rs::a_failover_preempts_a_running_test` | 시험 |
| 재해 장애 조치가 끝나면 멈춰야 할 운영 VM을 적는다 | `crates/orbivisor-api/src/dr/scheduler.rs::settle` `crates/orbivisor-types/src/dr.rs::FencePending` `crates/orbivisor-types/src/remote.rs::identity` | `crates/orbivisor-api/tests/dr.rs::a_disaster_failover_uses_source_names_and_maps` | 시험 |
| 운영 클러스터가 돌아오면 두 벌을 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::source_returned` | `crates/orbivisor-api/tests/alerts.rs::a_returning_source_after_a_disaster_alerts` | 시험 |
| 운영 쪽 VM 막기는 기록한 id가 맞는 VM을 끈다 | `crates/orbivisor-api/src/dr/mod.rs::fence_source` `crates/orbivisor-api/src/dr/mod.rs::update_fence` `crates/orbivisor-types/src/remote.rs::identity` | `crates/orbivisor-api/tests/dr.rs::fence_source_stops_the_recovered_vms_on_the_returned_source` | 시험 |
| 막기 목록은 운영 쪽을 건드리지 않고 비울 수 있다 | `crates/orbivisor-api/src/dr/mod.rs::clear_fence` | `crates/orbivisor-api/tests/dr.rs::fence_source_stops_the_recovered_vms_on_the_returned_source` | 시험 |
| 다시 보호는 되살린 VM을 원격으로 복제하는 백업 작업을 둔다 | `crates/orbivisor-api/src/dr/mod.rs::reprotect_plan` `crates/orbivisor-types/src/dr.rs::reprotect_job_name` | `crates/orbivisor-api/tests/dr.rs::reprotect_makes_a_replicating_backup_job_for_recovered_vms` | 시험 |
| 웹 장애 조치 창은 방식을 고르고 계획 이름을 쳐야 열린다 | `web/src/dr/dialogs.tsx::FailoverDialog` `web/src/dr/api.ts::drErrorText` | `web/src/dr/PlanPage.test.tsx` | 시험 |
| 웹 계획 화면은 막아야 할 운영 VM을 띠로 알리고 막기와 다시 보호를 받는다 | `web/src/dr/PlanPage.tsx::FenceResult` `web/src/dr/dialogs.tsx::FenceDialog` `web/src/dr/dialogs.tsx::ReprotectDialog` | `web/src/dr/PlanPage.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 76(DR 조율)이 실행·시험·장애 조치·뒷정리를 만들었고 설계는 `docs/superpowers/specs/2026-11-27-dr-orchestration-design.md`다. 안내서의 절은
  `docs/guide/backup.md`의 `#장애-조치disasterplanned`, `#되돌리기failback와-reprotect`, `#재해-뒤-prod가-돌아올-때두-벌-막기`다. 계획 76은 실험실에서 시험과 재해 장애 조치,
  `clear-fence`를 돌렸다고 적었고, 계획된 이전을 실험실에서 돌린 기록은 그 절에서 찾지 못했다(못 했다고 적은 곳도 없어 요구사항에 표시하지 않았다). 이 스펙은 `dr-runs`에서 나눴다.
- **문서와 코드의 차이**:
  - 안내서는 목록이 비면 409 `dr_nothing_to_fence`라는 사전 검사를 `clear-fence` 항목에 이어 적었지만, 코드에서 그 검사는 `fence-source`의 것이고 `clear-fence`는 빈 목록에도 200이다.
  - `docs/guide/web-ui.md`의 DR 화면 절은 단추를 늘어놓으면서 막기 띠와 막기·비우기 단추를 적지 않았다(`web/src/dr/PlanPage.tsx::PlanView`).
  - 안내서의 DR 오류 표에 409 `busy`가 없다. 취소, 시험 끊기, 막기 목록 쓰기가 열 번 이어서 겹치면 난다(`crates/orbivisor-api/src/dr/mod.rs::cancel_plan`).
  - 안내서는 운영 쪽을 읽지 못하는 동안 단계 상한을 세지 않는다고 적었지만, 코드는 그동안 상한을 보지 않을 뿐 시작한 때부터 재므로 다시 읽히면 그 시간도 상한에 든다
    (`crates/orbivisor-types/src/dr.rs::prepare_step`).
- **시험이 없는 시나리오**(핵심을 직접 단언하는 시험을 찾지 못해 코드로만 확인): 준비가 끝난 뒤의 복원 실패, 이미 꺼져 있던 운영 VM, 86400초 상한, 백업에 없는 NIC의 규칙과 `gpu_pools`, 끊긴 시험의 켜진 VM을 강제로 끄는 것, `dr_fence_preflight`,
  `fence-source`의 `failed`와 끝 코드, `clear-fence`의 감사 문구·빈 목록의 200, `dr_source_returned`가 끊긴 적이 없는 원격에도 울리는 것과 풀리는 것(풀리는 것은 계획 76의 실험실 기록에는 있다), 꺼 둔 다시 보호 작업.
- **다루지 않는 것**:
  - 장애 조치도 함께 쓰는 실행의 규칙 — `dr-runs`: 한 계획에 도는 실행 하나, 계획 사본과 실행 기록, 그룹 차례와 기다림, 동시 작업 상한, 라이브 복원의 셈, 취소, 결과와 복구 시간,
    새 리더의 이어 가기, CLI의 `--wait`
  - 두 쪽의 문장이 섞여 `dr-runs`에 둔 요구사항 — "실행을 바꾸는 동작은 루트 관리자와 모든 노드의 기능을 요구한다"(장애 조치·막기·비우기·다시 보호의 권한과 기능 `dr-plans`도 여기),
    "복구 지점이 없는 VM은 명시해야 건너뛴다"(재해 장애 조치도), "실패한 복원은 다시 하거나 더 오래된 사본으로 한다"(계획된 이전은 같은 사본만), "실패하거나 멈춘 실행은 한 번 알린다"(운영 VM을
    꺼진 채 남긴 취소도), "웹 실행 화면은 단계를 따라가고 취소하게 한다", "웹 계획 화면은 시험·뒷정리·취소 단추를 실행 상태에 맞게 연다"
  - 시험 장애 조치와 뒷정리 — `dr-runs`
  - 계획의 만들기·바꾸기·지우기, 도는 동안 계획을 바꾼 때 실행이 옛 사본으로 가는 것, 보호 상태와 RPO, 보고, `failover_readiness`의 셈과 문제 종류, 한 VM이 한 계획에만 드는 것,
    웹의 계획 목록·편집 — `dr-plans`
  - 복원 자체와 복원 맵의 검사·권한 — `backup-restore`(`Q-1026` `Q-1027`), 라이브 복원 — `live-restore`, 사본 복제 — `backup-copies`
  - 저장소를 읽기 전용으로 붙이고 넘겨받는 것 — `backup-store-dr`(되돌리기가 만든 백업이 복구 지점이 되지 않는 것은 `D-758`)
  - 백업 작업의 일정·보존 — `backup-jobs`. 원격 등록과 닿음 — `remotes`
  - 되살린 VM의 신뢰·기밀·강화 배치 검사 — `host-trust`, `confidential-vm`, `hardened-vm`(`Q-851` `Q-881` `Q-882`). 받은 사본의 강화·기밀 표시 — `backup-copies`(`Q-918`)
  - 경보 규칙의 만들기와 기본 규칙 — `alert-rules`, `alert-defaults`. `dr_run_active`처럼 상수로 넘긴 `dr_*` 오류 코드가 계약 목록에 없는 것은 `Q-676`이다
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 계획된 이전은 복원 앞에서 운영 VM이 꺼져 있는지 다시 보지 않는다. 지금 동작 — 꺼진 것을 한 번 본 뒤 백업·복제·복원 앞에서는 보지 않고 막기 목록에도 적지 않아, 그사이 운영
    쪽에서 VM이 켜지면 두 벌이 함께 돌아도 알림이 없고 켜진 뒤 쓴 데이터는 사본에 없다. 의심하는 까닭 — 계획된 이전은 데이터를 잃지 않고 한쪽에서만 돌게 하려는 길이고, 의도로 적은 문서를 찾지
    못했다. 앵커 — `crates/orbivisor-types/src/dr.rs::prepare_step`, `crates/orbivisor-api/src/dr/scheduler.rs::settle`.
  - 결함 의심: 백업 저장소에 백업하는 운영 VM의 계획된 이전은 운영 VM을 끈 뒤에야 실패한다. 지금 동작 — 가장 새 운영 쪽 백업이 저장소에 있으면 마지막 백업도 저장소에 뜨는데, 복제에는 이
    클러스터의 백업 풀 이름을 주고 받는 쪽은 그것을 저장소 이름으로 찾는다. 같은 이름의 저장소가 없으면 준비가 실패해 하나도 되살리지 않는다. 의심하는 까닭 — 사전 검사는 끄기 전에 끝까지 갈 수
    있는지 보려고 있는데 이 경우를 지나치고, 안내서도 저장소 백업은 원격의 저장소 이름으로 보낸다고 한다. 앵커 — `crates/orbivisor-api/src/dr/scheduler.rs::SourceSide`,
    `crates/orbivisor-api/src/dr/mod.rs::planned_preflight`, `crates/orbivisor-api/src/tasks/replicate.rs::send_store`.
  - 결함 의심: 계획된 이전의 사전 검사가 GPU 풀을 보지 않는다. 지금 동작 — GPU를 쓰는 VM의 대상 풀이 이 클러스터에 없어도 지나가 운영 VM이 꺼지고, 복원이 `gpu_pool_missing`으로 거절되어
    `failed`가 되며 운영 쪽도 다시 켜지 않는다. 의심하는 까닭 — 문제 글에 GPU 풀 갈래가 있는데 GPU 목록을 늘 비워 넘겨 닿지 않는다. 앵커 — `crates/orbivisor-types/src/dr.rs::planned_readiness`,
    `crates/orbivisor-api/src/dr/mod.rs::planned_preflight`.
  - 결함 의심(대장 `Q-1097` — 요구사항 "다시 돌린 장애 조치는 …"은 이 경우를 덮지 않는다): 되돌린 뒤 지우지 않은 복구 VM이 다음 장애 조치에서 되살린 것으로 세어진다. 지금 동작 — 지난 장애 조치의 VM이 라벨과 함께 남고 그 기록이 `ready`면 새 장애 조치는 새 사본을 쓰지 않고
    `skipped`로 지나며, VM이 꺼져 있어도 켜지 않고 `succeeded`가 될 수 있다. 계획된 이전이면 운영 VM은 꺼진 채다. 의심하는 까닭 — 부분 실패 뒤 다시 돌리기를 위한 규칙인데 그사이의
    되돌리기를 가리지 않는다. 안내서는 되돌린 뒤 그 VM을 지우라고만 적었다. 앵커 — `crates/orbivisor-api/src/dr/scheduler.rs::ready_before`, `crates/orbivisor-types/src/dr.rs::finish`.
  - 결함 의심: 새 막기 기록에도 운영 쪽 id가 비면 이름으로 끈다. 지금 동작 — 실행이 끝날 때 그 단계의 사본이 이미 지워졌으면 `source_id`가 비고, `fence-source`는 그 이름의 VM을 id를 보지 않고
    끈다. 그 이름으로 새로 만든 운영 VM도 꺼질 수 있다. 원격이 없던 때면 CA 지문도 비어 클러스터도 견주지 않는다. 의심하는 까닭 — 안내서는 이름으로 끄는 것을 옛 기록에만 적었고 같은 이름으로 새로
    만든 VM은 끄지 않는다고 한다. 앵커 — `crates/orbivisor-api/src/dr/mod.rs::fence_source`, `crates/orbivisor-api/src/dr/scheduler.rs::settle`.
  - 의문: 재해 장애 조치가 끝나기 전에는 두 벌을 알리지 않는다. 앞선 실행이 남긴 목록이 없으면, 되살린 VM이 켜진 뒤에도 실행이 끝날 때까지 `dr_source_returned`가 울리지 않고 `fence-source`는 409다.
    안내서가 끝나면 적는다고 밝혀 의문으로 둔다. 앵커 — `crates/orbivisor-api/src/dr/scheduler.rs::settle`, `crates/orbivisor-api/src/alerts/engine.rs::source_returned`.
  - 의문: 재해 장애 조치는 운영 쪽이 살아 있어도 묻지 않고 시작한다. 안내서는 먼저 끄라고 적었으므로 의도로 보인다. 앵커 — `crates/orbivisor-api/src/dr/mod.rs::failover_plan`.
  - 의문: 장애 조치가 끊은 시험의 VM은 장애 조치가 끝난 뒤에도 라벨이 있는 한 주기마다 다시 꺼진다. 주석의 까닭은 장애 조치에 자원을 넘기는 것인데 장애 조치가 도는지 보지 않는다. 앵커 —
    `crates/orbivisor-api/src/dr/scheduler.rs::stop_preempted`.
