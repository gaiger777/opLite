# 결함 의심 22건 추가 재현

2026-12-30 · [상태별 HTML 보고서](report.html) · [시험과 구현 근거](issues.tsv) · [격리 시험 패치](reproduce.patch) · [직전 판정](../a4202cbb/issues.tsv) · [차이 대장](../../README.md)

`Q-2002`~`Q-2023`을 다시 시험했다. 기존에 재현한 `Q-2022`와 `Q-2023`을 다시 확인했고, 코드만 대조했던 20건 중 10건의 현상을 새로 재현했다. 나머지 10건 중 9건은 일부 단계, 한 건은 대조 조건을 확인했다.

| 판정 | 건수 | 의미 |
|---|---:|---|
| 모의 재현 | 12 | 모의 API·노드 상태·웹에서 문제로 지적한 응답이나 표시가 관찰됐다. 정책이 의도한 동작인지와 실제 피해 여부는 별도다. |
| 부분 재현 | 9 | 실패 반환값, 지연, 보호 상태를 주입했거나 계산과 실행을 나눠 확인했다. 실제 환경에서 같은 결과에 이르는지는 확인이 더 필요하다. |
| 대조만 확인 | 1 | 한 프로세스의 잠금은 중복 접수를 막았다. 별도 프로세스에서 요청이 겹치는 경우는 열어 둔다. |

## 우선 검토할 결과

1. [Q-2021](#q-2021)에서 모드만 저장해도 다른 관리자가 갱신한 임계값이 이전 값으로 돌아갔다. 편집을 시작한 판 번호로 충돌을 감지하거나 사용자가 실제로 바꾼 필드만 보내는 방식을 검토한다.
2. [Q-2018](#q-2018)에서 외부 풀의 수동 이동이 끝나기 전에 같은 대상으로 자동 이동이 접수됐다. 원본이 그룹 밖인 경우에도 대상의 예정 사용량과 작업 중 표시를 반영하는지 확인한다.
3. [Q-2015](#q-2015)와 [Q-2016](#q-2016)에서 추천 목록과 이동 단추의 권한 판단이 개별 볼륨 API와 달랐다. 각 디스크의 현재 소유자에 맞춰 조회와 작업 가능 여부를 함께 검토한다.
4. [Q-2013](#q-2013)과 [Q-2020](#q-2020)에서 공유 LVM의 공간 산정이 달랐다. 가상 8 GiB, 할당 2 GiB인 예에서 미리보기는 2 GiB, 균형 계산은 8 GiB, 모의 드라이버는 8 GiB에 66 MiB를 더한 양을 요청했다.

## 검증 범위와 재실행

최초 기준 `9b51a312`와 후속 기준 `73ce2e6f`를 각각 별도 디렉터리에 풀었다. 후속 기준에 추가된 인증 기능 전체를 검토한 기록은 아니다. 첫 준비 빌드는 컴파일 중 시험 도우미가 추가돼 실패했다. 소스 구성을 완료한 뒤 다시 빌드했다. macOS 링커가 예외 처리 정보의 크기(16 MiB 초과)를 경고했다. 예외 처리 성능은 측정하지 않았다.

| 기준 | Rust 관찰 시험 | 웹 시험 | 비고 |
|---|---:|---:|---|
| `9b51a312` | 26 통과 | 5 통과 | 해당 관찰 시험만 선택 |
| `73ce2e6f` | 26 통과 | 46 통과 | 웹 3개 파일의 기존 시험 41개 포함. 타입 검사 통과 |

통과는 표에 기록한 관찰값과 대조 조건이 시험의 단언과 일치했다는 의미다. 두 기준의 결과를 별개의 현상으로 중복 집계하지 않았다. 일부 항목은 웹과 서버를 따로 시험했고, 웹은 모의 HTTP 응답을 사용했다. 실제 클러스터나 SAN·USB 장치에는 접속하지 않았다.

아래 명령은 저장소 루트의 Bash에서 실행한다. macOS arm64, Cargo 1.100.0, Node 24.12.0, pnpm 10.33.2, 로컬 의존성 캐시를 사용했다. `Q-2006`은 `/sys/class/fc_host`가 없는 환경이 필요하다. 패치는 내부 시작 함수를 호출하는 어댑터와 가짜 장치의 반환값을 제어하는 시험 코드를 포함한다. 배포용 트리에 적용하지 않는다.

```bash
set -euo pipefail
rev=73ce2e6f
patch="$PWD/openspec/reviews/73ce2e6f/reproduce.patch"
work=$(mktemp -d)
git archive "$rev" | tar -x -C "$work"
(
  cd "$work"
  git apply --check "$patch"
  git apply "$patch"
  export CARGO_TARGET_DIR="$work/target" CARGO_INCREMENTAL=0
  export CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
  cargo test --locked --offline -j5 --no-fail-fast \
    -p orbivisor-api -p orbivisor-driver -p orbivisord -p orbivisor-reconciler \
    --lib --bin orbivisord --test storage_balance --test two_nodes \
    --test volume_reclaim --test san --test disk_move --test reconcile \
    q20 -- --nocapture --test-threads=1
  cd web
  pnpm install --offline --frozen-lockfile
  pnpm typecheck
  pnpm exec vitest run --maxWorkers=1 src/storage/fc.test.tsx \
    src/storage/VolumesPage.test.tsx src/storage/balance/BalanceView.test.tsx
)
```

## 항목별 결과

### Q-2002

**같은 풀의 동시 변경 · 대조만 확인**

같은 프로세스에서 같은 풀에 서로 다른 WWID 두 개를 동시에 요청했다. 하나는 202, 다른 하나는 409 san_busy였다. 잠금을 공유하지 않는 두 프로세스에서의 동시 접수 여부는 미확인이다.

`q2002_single_process_parallel_luns`

### Q-2003

**두 번째 PV 확장 실패 · 부분 재현**

모의 명령 실행기가 첫 pvresize는 성공시키고 두 번째는 실패시켰다. 오류를 반환한 뒤 추가 명령은 없었다. 첫 PV의 실제 크기와 노드별 용량이 일치하는 시점은 측정하지 않았다.

`q2003_second_resize_fails`

### Q-2004

**경로 재조회 실패 중 수락 · 부분 재현**

모의 조회가 이전 경로를 그대로 반환하면 수락 응답 1건과 accepted=true가 저장됐다. 새 조회에서 사용 중으로 거부하면 0건이었다. pvs 오류 때의 반환값을 주입했다. 실제 명령 실패나 다른 LUN의 사용 상태는 만들지 않았다.

`q2004_on_read_error_returning_previous_paths`

### Q-2005

**수락 응답 만료 뒤 저장 · 부분 재현**

확인 전에 대기자가 떠나면 수락하지 않았다. SAN 상태를 읽는 동안 대기가 만료되면 응답을 받을 수 없어도 수락 상태가 저장됐다. 모의 대기 시간을 0으로 줄여 순서만 재현했다. 실제 50초 지연의 발생 빈도는 알 수 없다.

`q2005_reply_expires_during_san_read`

### Q-2006

**FC 클래스 부재 · 부분 재현**

FC 클래스가 없는 호스트에서 SystemMount에 이전 정상 경로 1개를 전달하자 빈 목록이 반환됐다. HBA를 제거하거나 실제 경보가 누락되는지 확인하지 않았다.

`q2006_absent_fc_host_discards_before`

### Q-2007

**수락 취소 때 경로 상한 초과 · 모의 재현**

조회가 진행되는 동안 수락 요청을 닫고 새 경로 256개를 보고했다. 사라진 기존 경로가 한 번 복구돼 노드 상태에서 257개를 다시 읽었다. 다음 주기에도 257개가 유지되는지와 실제 장비의 영향은 미확인이다.

`q2007_restoring_a_path_at_capacity`

### Q-2008

**잘린 목록을 완전한 목록으로 안내 · 모의 재현**

두 대상 중 하나만 보고하고 목록 잘림을 표시한 노드에 웹이 모든 배열 포트를 본다고 안내했다. 같은 목록에서 잘림 표시가 없으면 누락된 대상을 찾았다. 조닝과 매핑 중 실제 원인은 이 정보로 판별할 수 없다.

`q2008_대상 일부만 보고해도 모든 배열 포트가 보인다고 표시한다`

### Q-2009

**직접 회수와 확장의 권한 차이 · 모의 재현**

읽기 전용이면 두 요청 모두 403이었다. VM에만 할당 권한을 주면 회수는 완료되고 확장은 403이었다. 풀 권한도 주면 확장은 202였다. 권한 차이는 확인했다. 회수에도 풀 권한을 요구할지는 정책 결정이 필요하다.

`q2009_vm_grant_and_pool_grant_have_different_effects_on_resize_and_reclaim`

### Q-2010

**자동 확장 뒤 보호 상태 변경 · 부분 재현**

확장 후 재개가 보류된 동안 FT 보호 또는 라이브 복원 상태를 주입하면 재시도에서 재개를 호출했다. 같은 보호 상태에서 새 공간 부족 이벤트는 보류했다. 실제 전환 가능성과 QEMU의 최종 재개 허용 여부는 미확인이다.

`q2010_live_restore_after_growth_allows_mock_resume_on_retry` · `q2010_ft_after_growth_allows_mock_resume_on_retry`

### Q-2011

**분리 중 회수 메뉴 · 모의 재현**

실행 상태에만 남긴 디스크의 웹 메뉴가 활성화됐다. 별도 API 시험에서는 409 vm_running으로 거부했고 실행 상태에서도 제거하면 성공했다. 화면과 API에서 같은 조건을 따로 구성했다. 실제 분리 작업의 시간 구간은 측정하지 않았다.

`q2011_running_disk_only_in_hardware_blocks_reclaim_until_detached` · `q2011_running_disk_only_in_hardware_still_offers_reclaim`

### Q-2012

**같은 볼륨의 중복 회수 · 모의 재현**

실행기를 멈추고 연속 요청하자 각각 202와 다른 작업 ID를 받았다. 실행기를 재개하면 하나만 성공하고 하나는 nothing to reclaim으로 실패했다. 미완료 작업이 있으면 자동 접수는 건너뛰었다. 실제 장치에서의 동시 쓰기는 시험하지 않았다.

`q2012_two_manual_requests_queue_before_the_first_finishes` · `q2012_auto_offer_skips_a_pending_reclaim_but_manual_admission_does_not`

### Q-2013

**공유 LVM 이동의 공간 과소 산정 · 부분 재현**

가상 8 GiB, 할당 2 GiB인 qcow2를 옮길 때 여유 4 GiB에서 미리보기는 2 GiB를 요구하고 이동은 202였다. 모의 드라이버의 LV 요청량은 8,659,140,608바이트였다. 여유가 2 GiB보다 1바이트 작으면 409였다. 실제 LV 생성 실패는 유발하지 않았다.

`q2013_live_sparse_qcow2_passes_shared_lvm_preview_and_admission` · `q2013_q2020_shared_linear_lv_request_exceeds_virtual_for_qcow2_only`

### Q-2014

**두 디스크 중 하나만 자동 접수 · 부분 재현**

추천을 계산한 뒤 두 번째 디스크에 다른 이동을 접수했다. 기존 추천의 시작 함수를 호출하면 첫 작업이 대기 상태로 남고 두 번째는 거부됐다. 시험 도우미로 계산과 시작을 나눴다. 자연 발생 빈도나 이동 후 실제 디스크 분산은 확인하지 않았다.

`q2014_partial_auto_start_after_second_disk_acquires_a_task`

### Q-2015

**소유자가 바뀐 디스크의 추천 표시 · 모의 재현**

두 번째 디스크를 다른 VM으로 옮기자 같은 사용자의 볼륨 목록에서는 사라졌지만 다음 계산 전의 추천에는 두 이름과 이전 VM 이름이 남았다. 회차를 멈춰 조회 시점을 고정했다. 이름 표시만 확인했으며 디스크 내용 접근은 시험하지 않았다.

`q2015_recommendation_after_data_changes_owner`

### Q-2016

**이동 단추와 서버 권한 판정 차이 · 모의 재현**

비공유 디스크에서 두 풀에만 할당 권한이 있으면 단추가 보이고 API는 403이었다. VM과 대상 풀에만 권한이 있으면 단추가 숨고 API는 202였다. 웹과 서버의 권한 조합을 따로 대조했다. 공유 디스크에는 일반화하지 않는다.

`q2016_move_allocation_matrix` · `q2016_두 풀 할당 여부와 이동 단추 (원본 할당 %s)`

### Q-2017

**계산 후 선언형 관리 표시 추가 · 부분 재현**

추천을 계산한 뒤 선언형 관리 레이블을 붙이면 새 계산에서는 빠지지만 기존 추천의 시작 함수는 이동 작업을 1건 만들었다. 계산과 시작을 나눠 레이블 변경만 시험했다. 풀 권한과 지우기 정책 변경은 미검증이다.

`q2017_label_after_calculation`

### Q-2018

**그룹 밖에서 들어오는 이동 누락 · 모의 재현**

수동 c → b 이동을 진행 중으로 고정했다. c가 그룹 안이면 자동 이동을 보류했지만 c를 빼자 수동 작업이 끝나기 전에 a → b 자동 작업도 생성됐다. 모의 장치에서 두 작업 모두 끝까지 성공했다. 같은 대상 사용은 확인했으나 실제 용량 부족은 없었다.

`q2018_running_inbound_from_unlisted_pool_leaves_target_startable` · `q2018_auto_task_is_created_while_outside_manual_mirror_is_held`

### Q-2019

**공유 공간의 부족량 표시 오류 · 모의 재현**

같은 장치를 쓰는 두 풀이 90 GiB에서 60 GiB로 줄어들 것으로 계산됐다. 목표 75 GiB를 충족해도 한쪽에 부족량 15 GiB가 표시됐다. 추천 응답의 계산값이다. 실제 공간 부족을 뜻하지 않는다.

`q2019_later_move_relieves_shared_space_but_leaves_earlier_short` · `q2019_api_reports_short_bytes_after_shared_device_is_relieved`

### Q-2020

**자동 이동의 공유 LVM 여유분 누락 · 부분 재현**

67 GiB 사용 중인 대상에 8 GiB를 더하면 75 GiB 한도에서 추천됐다. 모의 드라이버 요청량을 반영하면 한도보다 69,206,016바이트 많다. 공간 산정과 드라이버 호출을 따로 검증했다. 물리 용량 100 GiB를 넘지는 않는다.

`q2020_auto_accepts_shared_qcow2_at_ceiling_without_lv_slack` · `q2013_q2020_shared_linear_lv_request_exceeds_virtual_for_qcow2_only`

### Q-2021

**편집하지 않은 임계값 덮어쓰기 · 모의 재현**

모드만 편집하는 중 임계값이 80에서 90으로 갱신되자 웹이 새 판 번호와 80을 전송했다. API는 옛 판을 412로 거부하고 새 판을 200으로 저장해 80으로 돌아갔다. 웹의 캐시 갱신과 서버 저장을 따로 검증했다. 두 브라우저를 실시간으로 연결하지 않았다.

`q2021_revision_on_refreshed_edit` · `q2021_모드만 편집하는 동안 갱신된 임계값도 이전 값으로 보낸다`

### Q-2022

**다른 목적지의 이동 작업 표시 · 모의 재현**

a → b 추천을 유지한 채 a → c 이동을 접수했다. 조회 응답에는 대상 b와 c로 가는 작업 ID가 함께 표시됐다. 기존 현상을 다시 확인했다. 실행기를 멈춰 디스크는 a에 남았고 실제 오이동은 확인되지 않았다.

`q2022_different_target_during_recommendation`

### Q-2023

**USB 일련번호가 중복된 뒤 포트 재등록 · 모의 재현**

연결 후 같은 일련번호의 장치를 하나 더 보고하자 첫 VM의 스트림이 유지된 채 두 번째 VM에도 같은 포트 설정이 저장됐다. 생성 응답은 201이었다. 기존 현상을 다시 확인했다. 두 번째 VM의 기동이나 실장치 동시 입출력은 시험하지 않았다.

`q2023_reservation_after_a_second_serial_appears`
