# 변경 스펙 교차 검토

`419a61f6`에서 새 문서 1개와 기존 문서 37개의 변경 부분을 작성자와 다른 검토자가 대조했다. 전체 과거 요구사항을 다시 검증한 범위는 아니다. [실행한 시험](tests.tsv)과 [항목별 검증 한계](independent.tsv)를 별도로 기록했다.

| 기능 | 대조한 동작 | 확인 및 보완 |
|---|---|---|
| [`alert-defaults`](../../specs/alert-defaults/spec.md) | 기본 59개 중 심각 23개와 경고 36개, 혼용 중 두 규칙의 설치 보류 | default_safety_rules와 install_defaults를 확인했다. ceph_fs_conditions는 심각 60초와 경고 300초, default_safety_rules_are_named_after_their_conditions는 전체 개수를 단언한다. 혼용 때 설치 시점은 코드 근거다. |
| [`alert-rule-builder`](../../specs/alert-rule-builder/spec.md) | 풀 대상 식의 왕복, 노드 선택 불가, 트리 목록 제외 | web/src/rules/tree.ts의 subjectOf·OTHER_KINDS·TREE_KINDS와 alerts/rules.ts의 takesNodes를 확인했다. expr.test.ts와 alerts/rules.test.ts가 식과 노드 선택을 검사한다. |
| [`alert-rules`](../../specs/alert-rules/spec.md) | 두 CephFS 단독·트리 조건의 기능 요구, 풀과 사용자 일치, MDS 장애 상호 배제, CLI 인자 | CLI는 nodes를 전송하고 서버가 풀 조건의 노드 지정을 거절한다. 두 상태와 외부 풀 제외 시험의 범위를 명시했다. |
| [`backup-api`](../../specs/backup-api/spec.md) | 읽기 체크포인트가 꺼진 디스크 확장으로 없어진 뒤의 증분 판정 | backup_api.rs의 checkpoint_bitmap 시험과 tasks/backup_api.rs의 전체 디스크 검사에서 opl-ext- 비트맵이 하나라도 없으면 incremental이 false임을 확인. |
| [`backup-stores`](../../specs/backup-stores/spec.md) | 풀 백엔드 저장소 생성과 실제 디렉터리 선택 | create_store와 stores.rs의 open_backend, store_dir에서 backups 미설정 시 400, 새 저장소의 마운트 아래 store/<id> 확인. |
| [`backups`](../../specs/backups/spec.md) | CephFS 풀 백업과 저장소 백업의 실행 중 raw 디스크 처리 | backups.rs의 check_backup에서 풀 백업의 vm_running과 저장소 백업의 스냅샷 검사 생략 확인. |
| [`ceph-fs`](../../specs/ceph-fs/spec.md) | 관리 Ceph에서 파일 시스템 생성과 재시도, MDS 선택·마지막 제거, RBD 권한 정리 순서, 마운트 확인과 재연결, CLI·웹 표시 | ceph_fs.rs의 made·mds_nodes, tasks/ceph/fs.rs의 create_fs, pools.rs의 unmount_unused를 file_system_routes·an_unfinished_file_system_is_filled_or_given_up·adding_and_removing_an_mds·cephfs_is_mounted_again_with_the_new_key_in_maintenance 및 CephPage.test.tsx와 대조했다. 미완료 상태의 마지막 MDS 제거에 대한 웹과 API 차이는 문서에 기록돼 있다. |
| [`ceph-keys`](../../specs/ceph-keys/spec.md) | 옛 RBD 키 부재와 생성 중 충돌의 검사 순서, 권한 재계산과 대표 선출, 별도 마운트 키의 기록·교체·세션 검사·폐기 | 임시 파일 삭제 실패는 경고로 남기고 가져오기 결과를 유지한다. 세대별 파일 정리 범위는 Q-2030으로 분리했다. |
| [`ceph-lifecycle`](../../specs/ceph-lifecycle/spec.md) | MDS 전용 노드의 관리자 키링 정리와 유지보수 거절, 불완전한 파일 시스템과 정상 구성의 MDS 순서·대기 차이, 노드당 첫 업그레이드 | tasks/ceph/fs.rs::restart_mds와 드라이버 wait_mds가 첫 상태의 대기 수+1과 활성 여부를 사용한다. rolling_restart_ends_with_the_metadata_servers는 한 노드 순서와 업그레이드 횟수, maintenance_of_a_metadata_server_node는 이관 대상이 없을 때 호출 전 거절을 확인한다. |
| [`ceph-osds`](../../specs/ceph-osds/spec.md) | ceph-volume 공통 환경과 루프 장치, Python get 보완 조건, RPM·DEB의 서비스 덧붙임, 디스크 교체와 aes256k 검사의 순서 | host.rs::volume·python_fix와 packaging/ceph-volume의 두 파일, build-rpm.sh·build-deb.sh 및 replace_osd→install_daemon→install→check_key_type 순서가 일치한다. Python 함수 실행과 부팅은 시험의 단언 밖이다. |
| [`ceph-pools`](../../specs/ceph-pools/spec.md) | 파일 시스템 생성 중 RBD 풀 요청 거절, Ceph 풀 생성 이후 등록 전 현재·옛 RBD 사용자 권한 갱신과 실패 시 등록 중단 | ceph.rs::create_ceph_pool, tasks/ceph.rs::create_pool, tasks/ceph/fs.rs::narrow_rbd_keys와 ceph_fs.rs::rbd_entities가 일치한다. new_rbd_pools_are_added_to_the_narrow_key는 현재 사용자에 두 풀 이름이 실리는지 확인한다. |
| [`ceph-setup`](../../specs/ceph-setup/spec.md) | 첫 mon의 aes256k 전환·기존 저장소 거절, 노드 판과 키 검사, MDS 디렉터리·관리 키링·설정, wide_vms 필터, 병렬 상태와 CLI 추가 요청 및 혼합 판 웹 메뉴 | clients가 비면 fs가 없고 rank 0이 정확히 active일 때만 fs.active가 포함된다. 상태 조회 시나리오에 반영했다. |
| [`cluster-membership`](../../specs/cluster-membership/spec.md) | 노드 제거 때 네 역할 기록 정리와 명령 순서, 숫자로 시작하는 이름 | forget_node와 removing_a_ceph_node_forgets_its_daemons에서 dead에 대한 네 역할과 명령 순서가 일치한다. 숫자 이름의 접두사는 mds_name 근거다. |
| [`cluster-upgrade`](../../specs/cluster-upgrade/spec.md) | 신·구 노드가 섞일 때 CephFS 풀 생성 거절과 업그레이드 자체의 조건 | upgrade.rs의 rolling_upgrade가 마지막 노드 전 새 기능이 생긴 경우 pool create의 cluster_upgrading을 확인한다. create_upgrade·manager.rs의 tick에 별도 CephFS 요구는 없다. |
| [`declarative-compare`](../../specs/declarative-compare/spec.md) | 형식 명시 여부와 기존 풀·계획 내 CephFS 풀의 형식 기본값 | kinds/volume.rs의 create_defaults에서 형식이 있으면 유지하고 기존 풀에는 pool_default, 같은 계획의 cephfs에는 qcow2를 쓴다. 일반 재적용 시험에 이 조합의 단언은 없다. |
| [`diagnose`](../../specs/diagnose/spec.md) | 두 MDS 장애와 FC 포트 단절의 증상 분류 | orbivisor-types/src/diagnose.rs의 alert_symptom에서 세 조건 모두 StorageProblem으로 간다. 조건별 시험 단언은 확인하지 못했다. |
| [`disk-encryption`](../../specs/disk-encryption/spec.md) | 암호화 연결 복제의 기반과 겹층 키 | resolve.rs의 secrets와 volume_secret이 파일 풀 겹층과 암호화된 기반을 따로 처리하는 분기 확인. |
| [`fleet-incoming`](../../specs/fleet-incoming/spec.md) | 등록된 원격과 같은 경로의 공유 처리, 다른 경로의 복사량 | fleet_incoming.rs의 plan과 target_format에서 같은 정체와 원본 등록이 모두 있을 때 shared와 0바이트, 경로가 다르면 copy와 원본 가상 크기 확인. |
| [`fleet-move`](../../specs/fleet-move/spec.md) | 원본 노드의 CephFS 정체 구성과 식별자 누락 | base_incoming_request, identity_table 및 FleetIncomingDisk 직렬화에서 fsid와 경로 정규화, 식별자 미보고 시 pool_identity 생략 확인. |
| [`fleet-receive`](../../specs/fleet-receive/spec.md) | 꺼진 VM의 raw 디스크를 별도 CephFS 경로에 받는 과정 | tasks/fleet_receive.rs의 open_disk 및 드라이버 volume_path와 volume_path_uses_id_and_format에서 copy 확인과 <id>.raw 경로 확인. 기존 Q-535 재현은 하지 않았다. |
| [`ha-checks`](../../specs/ha-checks/spec.md) | 공유 풀 오류, Linux의 NFS·CephFS 마운트 경로 합집합, 파일 probe | ha_checks.rs에서 400 문구를 대조했다. checks.rs의 pool_pending과 mounts.rs의 pool_mount_points에서 Q-2028과 일치한다. finds_cephfs_mounts_and_their_cluster는 마운트 자료 해석을 검사한다. |
| [`image-library`](../../specs/image-library/spec.md) | 설정이 없을 때 공유 파일 풀 추천 순위와 백업 풀 배제 | library.ts의 recommendStore와 storeRank, pools.test.ts의 파일 판정이 CephFS 우선과 일반 후보가 있을 때 백업 후보 제외를 뒷받침한다. |
| [`incremental-backups`](../../specs/incremental-backups/spec.md) | 꺼진 qcow2의 크기 변경과 비트맵 제거 범위 | 드라이버 storage.rs의 resize_volume과 Image::remove_backup_bitmaps가 크기를 변경하기 전에 opl- 접두사의 비트맵을 모두 지운다. |
| [`kubernetes-csi`](../../specs/kubernetes-csi/spec.md) | CephFS 공유 파일 분류, 기본 형식, region만 반환 | TestPoolKinds가 IsShared 참과 IsBlock 거짓을 직접 본다. CreateVolume·volumeTopology와 TestTopology를 대조했다. CephFS 전용 토폴로지 단언은 아니다. |
| [`pool-import-folder`](../../specs/pool-import-folder/spec.md) | 온라인 노드별 import/ 보고와 같은 이름 합치기 | orbivisord의 check_all과 pool_import.rs의 gather 및 is_file_pool에서 CephFS 포함, 노드 합치기와 블록 풀 거절 확인. |
| [`shared-disks`](../../specs/shared-disks/spec.md) | 공유 파일 풀과 개별 볼륨의 공유 조건, 실행 중 복사 | storage.rs의 shared_volume_problem과 volumes.rs의 복사 검사에서 독립 raw 허용, qcow2 거절, 사용 중 raw 복사의 vm_running 확인. |
| [`state-backup`](../../specs/state-backup/spec.md) | 웹의 풀 종류별 외부 저장소 안내 | StateBackupSection.tsx의 inside는 풀을 읽었고 NFS가 아닐 때 참이다. 관리형 CephFS 시나리오와 외부 CephFS까지 안내하는 확인 메모가 각각 코드와 일치한다. |
| [`storage-pools`](../../specs/storage-pools/spec.md) | ceph-fs 기능 검사와 공유 강제, 마운트 인자·오류·유지보수, CLI와 웹의 생략 값 | cephfs_pools_are_always_shared, builds_cephfs_mount_arguments_without_the_key, pool.test.ts에서 409·400·201 및 선택 인자 확인. CLI는 null이고 웹은 생략한다. |
| [`stored-secrets`](../../specs/stored-secrets/spec.md) | CephFS 현재·교체 중·옛 세대 값의 저장과 복원 | sealed.rs의 fields에서 기존 key 처리와 fs/next 지정을 확인했다. every_secret_is_sealed_and_opens_again은 합성 값의 저장과 복원 결과를 직접 단언한다. |
| [`tasks`](../../specs/tasks/spec.md) | 세 신규 작업과 MDS가 있는 재시작의 기능 요구, OSD만 있을 때 제외 | 공개 API는 직접 검사 후 create_exclusive로 저장한다. 원격 하위 작업은 create_task_with_id에서 검사하는 점을 구별했다. |
| [`templates-clones`](../../specs/templates-clones/spec.md) | 파일 풀 연결 복제와 블록·파일 원본별 전체 복사 형식 | tasks/clone.rs의 linked_format과 copy_format, templates.ts에서 CephFS 겹층은 qcow2, RBD raw의 전체 복사는 qcow2, NFS raw의 전체 복사는 raw임을 확인. |
| [`version-compat`](../../specs/version-compat/spec.md) | ceph-fs 기능 공통 여부와 풀 생성 제한, 데이터 형식 1 유지 | 노드 기능 목록과 데이터 형식 번호를 대조했다. cephfs_pools_are_always_shared가 확인하는 기능 누락 시 409와 회복 후 생성을 근거에 추가했다. |
| [`vm-export`](../../specs/vm-export/spec.md) | 백업 표시 없는 CephFS에 내보내기, 웹 후보 권한 | vm_exports.rs의 export_vm과 is_file_pool, ExportCard.tsx 및 exports.ts에서 파일 풀과 할당 권한 조건, 202 응답 확인. |
| [`vm-snapshots`](../../specs/vm-snapshots/spec.md) | 여러 풀을 쓰는 VM의 디스크별 스냅샷 방식 검사 | snapshots.rs의 block_snapshot_kind와 check_disks가 CephFS와 NFS의 qcow2를 같은 방식으로 분류하고 RBD 혼용과 CephFS raw를 409로 거절한다. |
| [`volume-import`](../../specs/volume-import/spec.md) | ISO 허용 풀과 형식, 조각 업로드의 직접 기록 조건 | volumes.rs의 check_iso와 uploads.rs의 direct_root, isoPools에서 파일 풀·raw·마운트 조건 확인. iso_volumes_follow_the_iso_rules는 거절 문구를 확인한다. |
| [`volume-snapshots`](../../specs/volume-snapshots/spec.md) | 형식별 허용 여부와 실행 노드 선택 | cephfs_is_a_shared_file_pool과 check_snapshot_support, volume_task_node, volumes.rs의 pool_node에서 qcow2 허용 및 raw 400, 공유 파일 풀의 요청 노드 우선 확인. |
| [`volumes`](../../specs/volumes/spec.md) | CephFS 볼륨 생성과 기본 형식 | pools.rs의 cephfs_pools_are_always_shared는 1 MiB qcow2 요청의 202를 확인한다. pool_volume_format과 pools.test.ts는 qcow2 기본과 웹 형식 순서를 뒷받침한다. |
| [`web-shell`](../../specs/web-shell/spec.md) | cephfs 검색의 두 항목과 권한, 이동 경로 | composer/catalog.ts의 CATALOG에서 저장소 풀과 Ceph 구성의 검색어, 루트 cluster.admin과 Ceph 쓰기 권한, 두 create=1 이동 경로를 대조했다. CephFS 검색 전용 시험은 확인하지 못했다. |
