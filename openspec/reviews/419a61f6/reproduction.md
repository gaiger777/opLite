# 검증과 재현 조건

2026-12-30 · 제품 기준 `419a61f6` · 이전 빌드 `3be0393c`

두 커밋을 각각 `git archive`로 풀어 분리했다. 저장소의 시험을 실행한 뒤 경계값이나 입력을 추가한 모의 시험은 임시 복사본에서만 실행했다. 아래의 모의 시험은 관찰한 동작을 단언한다. 통과는 해당 동작이 재현됐다는 뜻이다. 실제 사용자 데이터와 운영 클러스터에는 접근하지 않았다.

## Q-2026

[생성 화면](../../../web/src/ceph/create/quick.tsx)의 `FsCard`를 `quick.test.tsx`의 세 호스트, 빈 풀 목록, 자동 MDS 선택으로 렌더링했다. 이름을 모두 지우고 소문자 `f` 60개를 붙여 넣어 생성하자 모의 `POST /ceph/fs`에 길이 60의 이름과 `size=3`이 들어왔다.

별도로 [API 시험](../../../crates/orbivisor-api/tests/ceph.rs)에서 두 노드를 등록하고 정상 상태를 보고했다. `mds=["node1"]`로 고정하고 이름만 바꿔 순서대로 전송했다.

| 입력 길이 | 파생 풀 이름 길이 | 관찰한 응답 |
|---|---|---|
| 60 | 65 | 400 `invalid_request` |
| 59 | 64 | 400 `invalid_request` |
| 58 | 63 | 202, 생성 작업의 MDS 목록에 node1 한 대 |

`-meta`와 `-data`를 붙인 뒤 63바이트 제한을 넘는다. 관리형 생성과 기존 파일 시스템을 외부 풀로 등록하는 입력을 구분해야 한다. `D-1471`의 한 대 허용도 이 시험에서 확인했다. 202는 작업 접수를 의미한다.

## Q-2027

[Ceph 화면 시험](../../../web/src/ceph/CephPage.test.tsx)의 `FS_NODES`와 빈 저장소 목록을 사용했다. 상태는 `fs="files"`, `mds=["n1"]`로 두고 미완료 안내와 생성 버튼 활성화를 확인했다. MDS 표의 node-a 작업을 열자 Remove의 `aria-disabled`가 `true`였다.

API 시험 `an_unfinished_file_system_is_filled_or_given_up`는 이름만 있고 마운트 키가 없는 상태로 다시 만들기를 시도한다. 작업을 실패로 바꾼 뒤 `DELETE /ceph/mds/node1`을 보내면 202다. `the_last_mds_cannot_be_removed_while_the_file_system_exists`는 완성된 경우의 제거 금지를 별도로 확인한다.

## Q-2028

[마운트 분류](../../../crates/orbivisor-driver/src/mounts.rs)의 합성 입력에서 `nfs4` 경로와 `ceph` 경로를 따로 만들었다. 개별 함수는 서로의 경로를 제외하지만 `pool_mount_points`에는 두 경로 모두 남는다.

[드라이버 시험](../../../crates/orbivisor-driver/src/storage.rs)의 `nfs_pool`과 임시 마운트 루트를 사용했다. 마운트 지점은 실제 루트 경로에 풀 ID를 붙였다. `mountinfo_with`의 한 줄에서 종류와 원본을 `nfs4 nas:/srv/vm` 또는 `ceph 10.0.0.1:6789:/`로 교체해 `check_pool_root_with`에 주입했다.

| 설정 | 합성 마운트 | 경로 검사 |
|---|---|---|
| NFS, CephFS 각각 | 없음 | 둘 다 `PoolNotMounted` |
| NFS | CephFS만 존재 | 통과 |
| CephFS | NFS만 존재 | 통과 |
| CephFS | CephFS만 존재 | 통과 |

같은 경로에서 종류가 다를 때를 구분하지 못한다. HA의 `pool_pending`과 마운트 관리도 같은 집합을 쓰는 점은 코드로 확인했다. 실제 마운트나 파일 쓰기, HA의 최종 상태는 시험하지 않았다.

## Q-2029

[상태 백업 화면 시험](../../../web/src/settings/StateBackupSection.test.tsx)에서 저장소 `local`이 가리키는 `bk` 풀을 `kind=cephfs`, `fs=external`, `user=external`, `conf=/external/ceph.conf`로 바꾸었다. 이 저장소를 고르자 클러스터 외부 저장소를 권하는 안내가 보이고, NFS를 고르면 사라졌다. 판정은 `kind !== "nfs"`에만 의존한다. 실제 백업과 복구는 실행하지 않았다.

## Q-2030

[드라이버의 임시 디렉터리 시험](../../../crates/orbivisor-driver/src/ceph/host.rs) `writes_config_files_and_keyrings`에 내용이 `fixture`인 파일 `ceph.client.orbivisor-fs-lab.secret`을 추가했다. 1·2세대 상태를 동기화한 뒤 두 세대 파일과 기존 비교용 `ceph.client.someone.secret`은 남았다. 0세대 파일과 추가한 `lab` 파일은 모두 사라졌다.

`write_mount_secrets`는 접두사와 확장자 및 보존 목록을 비교한다. 관리 디렉터리를 다른 고객 파일과 함께 사용할 때에만 겹칠 수 있다. 실제 배포에서 파일이 겹치는지 또는 손실이 있었는지는 확인하지 않았다.

## D-135

`default_safety_rules` 반환 목록에 규칙 59개가 있고 심각도별로 critical 23개, warning 36개임을 단언했다. `ceph_fs_conditions`에서 두 조건의 리더 평가, 풀 대상, 노드 거절과 60초·300초를 확인했다. [안내서](../../../docs/guide/cluster.md#기본-안전-규칙)는 본문 29개, 표 36행에 이름 37개다.

## Q-1991

이전 커밋에서 `orbivisord`를 먼저 빌드했다. 그 바이너리가 있는 디렉터리를 `ORBIVISOR_UPGRADE_FROM`으로 지정하고 새 커밋에서 `orbivisord/upgrade-it`의 `upgrade` 시험을 단일 스레드로 실행했다. 차집합은 `ceph-fs` 하나였다. 구버전이 남은 두 단계에서 새 노드에 `pool create files --cephfs files`를 요청하면 `cluster_upgrading`으로 거절한다. 세 번째 교체와 더 새 데이터 형식의 디렉터리 거절 시험까지 통과했다. `alert-safety`는 이미 공통이어서 이 기능에 대한 혼용 단언은 건너뛰었다.

## 시험 범위와 제한

- [실행표](tests.tsv)의 Rust 시험은 `--locked --offline`으로 실행했다. 기본 묶음과 `storage-it`을 켠 저장소 통합 시험, 별도 순차 업그레이드 시험으로 나눴다. 기본 실행에서 활성화되지 않는 `volumes`는 추가 실행의 10건만 계수했다. 규모·시뮬레이션 3건과 시간 측정 1건은 기본 제외 상태다.
- 웹은 Node.js 24에서 `pnpm install --offline --frozen-lockfile`과 `pnpm typecheck` 후 Vitest를 두 작업자로 실행했다. Go는 `go test -p 2 -count=1`로 두 패키지를 실행했다.
- 패키징 스크립트 두 개와 Python 3.14.6 환경의 보완 함수를 점검했다. 빈 그룹, 등록 그룹의 반환 결과와 재적용 시 기존 함수 보존을 확인했다. 배포판별 설치와 부팅을 확인한 범위는 아니다.
- 추가 드라이버 시험 작성 중 합성 마운트 문자열의 수명 오류가 나서 임시 시험의 클로저가 문자열을 소유하도록 고쳤다. 두 시험이 모두 통과했다. 제품 소스는 변경하지 않았다.
