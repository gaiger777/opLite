//! 명령 정의와 실행.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use orbivisor_types::node::CONTAINER_VM;
use orbivisor_types::replication::{DEFAULT_INTERVAL, parse_interval};
use reqwest::Method;
use serde_json::{Value, json};

use crate::access::{
    FolderCmd, FolderFilter, GrantCmd, GroupCmd, PermCmd, RoleCmd, folder, grant, group, perm,
    resolve_folder, role, scope_cell, token_scope,
};
use crate::alerts::{AlertCmd, NotifyCmd, alert, notify};
use crate::ceph::{CephCmd, ceph, node_disks};
use crate::client::{
    ApiError, BACKUP_WAIT, Client, DRAIN_WAIT, IMPORT_WAIT, MIGRATE_WAIT, NotLoggedIn,
    UPGRADE_WAIT, fetch_ca, fingerprint, local, seg, task_header, warning_header,
};
use crate::config::{CliConfig, clear_legacy_token, default_paths};
use crate::cpu::{CpuArgs, CpuCmd, cpu, cpu_lines, migrate_warnings, node_cpu, vm_cpu};
use crate::firmware::{
    FirmwareArgs, FirmwareCmd, GuestArgs, Preset, WINDOWS11_CORES, WINDOWS11_MEMORY,
    WINDOWS11_NOTE, apply_preset, caps_cell, check_preset, firmware, firmware_done,
    firmware_update, guest, node_firmware_line, reset_with_secure_boot, write_firmware_lines,
};
use crate::media::{
    CloudInitArgs, CloudInitClear, CloudInitInput, IsoCmd, VmCdromCmd, apply_boot, boot_line,
    cdrom_lines, cdroms_value, cloud_init_lines, cloud_init_update, iso, parse_boot, vm_cdrom,
};
use crate::metrics::{PrometheusCmd, RangeArgs, cluster_history, history, prometheus};
use crate::numa::{NumaArgs, ResourcesArgs, node_resources, node_topology, numa_lines, vm_numa};
use crate::output::{bytes, cell, json as print_json, table};
use crate::sdn::{NetworkIps, SdnCmd, SubnetCmd, network_ips, network_subnet, sdn};
use crate::template::{
    ImageCmd, TemplateCmd, VOLUME_HEADERS, image, linked_value, template, template_lines,
    volume_flatten, volume_reclaim, volume_row,
};
use crate::two_factor::{TwoFactorCmd, ask_terminal, second_step, two_factor};

#[derive(Parser)]
#[command(
    name = "orbivisorctl",
    version = orbivisor_types::version::BUILD,
    about = "Orbivisor command-line client"
)]
struct Cli {
    /// 로그인 정보 파일 (기본: ~/.config/orbivisor/orbivisorctl.json — 없으면 이전 ~/.config/opl/oplctl.json을 읽는다)
    #[arg(long, global = true, env = "ORBIVISOR_CONFIG")]
    config: Option<PathBuf>,
    /// API 주소. 로그인할 때 저장한 주소 대신 사용한다.
    #[arg(long, global = true, env = "ORBIVISOR_SERVER")]
    server: Option<String>,
    #[arg(short, long, global = true, value_enum, default_value = "table")]
    output: Output,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Output {
    Table,
    Json,
    /// HAProxy `server` 줄(`cluster api-endpoints`만)
    Haproxy,
    /// CSV(`usage`만 — 서버 내보내기 그대로)
    Csv,
}

#[derive(Subcommand)]
enum Cmd {
    /// 로그인해 API 토큰을 생성하고 저장한다.
    Login(LoginArgs),
    /// 저장한 API 토큰을 삭제한다(login이 생성한 토큰 `oplctl-…`이면 서버에서도).
    Logout,
    /// 클러스터 생성, 노드 합류와 탈퇴, 상태
    Cluster {
        #[command(subcommand)]
        cmd: ClusterCmd,
    },
    Node {
        #[command(subcommand)]
        cmd: NodeCmd,
    },
    /// 노드 그룹(계획 94): 이름을 지정한 노드 그룹(수동·레이블·GPU 자동). 배치 규칙·HA 그룹·GPU 풀·VM 배치가 참조하고, `--reserve`는
    /// 그룹 노드를 GPU VM용으로 예약한다.
    NodeGroup {
        #[command(subcommand)]
        cmd: crate::node_group::NodeGroupCmd,
    },
    /// 디스크 암호화 키 공급자(계획 103): 내장(노드의 KEK + 종이 복구 키)·KMIP(외부 KMS). 암호화 VM·볼륨은 `vm create
    /// --encrypt`·`volume create --encrypt`, 기존 VM은 `vm encrypt|decrypt`.
    KeyProvider {
        #[command(subcommand)]
        cmd: crate::key_provider::KeyProviderCmd,
    },
    /// 보안 기준 점검(계획 104): 노드·VM·클러스터 설정의 점수와 해결할 항목. 잠금 모드는 `settings lockdown`.
    Security {
        #[command(subcommand)]
        cmd: crate::security::SecurityCmd,
    },
    /// GPU(계획 94): 클러스터 GPU 표, GPU 풀(passthrough·vgpu·mig). VM은 `vm create --gpu POOL[:PROFILE]`로 요청한다.
    Gpu {
        #[command(subcommand)]
        cmd: crate::gpu::GpuCmd,
    },
    Pool {
        #[command(subcommand)]
        cmd: PoolCmd,
    },
    /// Orbivisor가 노드에 설치·구성하는 Ceph: 부트스트랩, 모니터·매니저·OSD 추가, RBD 풀 생성, 상태(변경은 admin만).
    /// 외부 Ceph는 `pool create --rbd`로 사용한다.
    Ceph {
        #[command(subcommand)]
        cmd: CephCmd,
    },
    /// Orbivisor가 노드에 설치·구성하는 OVN(SDN): 활성화·비활성화와 자동 관리, 첫 중앙 노드 구성, 중앙 노드 추가·제거, chassis 설치,
    /// 상태(변경은 admin만)
    Sdn {
        #[command(subcommand)]
        cmd: SdnCmd,
    },
    /// VM NIC가 연결하는 네트워크(노드에 미리 생성한 Linux 브리지, orbivisord가 생성하는 VXLAN 네트워크, OVN 논리 스위치인
    /// SDN 네트워크)
    Network {
        #[command(subcommand)]
        cmd: NetworkCmd,
    },
    /// 네트워크 영역(계획 107): 네트워크가 구성되는 범위 — 노드의 Linux 브리지(VLAN)·커널 VXLAN·OVN 오버레이·OVN 물리 네트워크.
    /// 네트워크는 `network create NAME --zone Z`로 영역 안에 생성한다. 기존 네트워크의 영역은 리더가 생성한다.
    Zone {
        #[command(subcommand)]
        cmd: crate::zone::ZoneCmd,
    },
    /// SDN 라우터(계획 66): 오버레이 SDN 네트워크를 연결하고 공급자 네트워크로 나가는 OVN 분산 라우터, 게이트웨이 HA, SNAT
    Router {
        #[command(subcommand)]
        cmd: crate::routing::RouterCmd,
    },
    /// 유동 IP(계획 66): 공급자 네트워크의 IPv4 주소를 VM NIC에 1:1로(OVN dnat_and_snat)
    Fip {
        #[command(subcommand)]
        cmd: crate::routing::FipCmd,
    },
    /// 로드 밸런서(계획 67): OVN Load_Balancer로 VIP 하나를 여러 VM NIC·주소에 L4(TCP·UDP)로 분산, 상태 검사·외부 VIP
    Lb {
        #[command(subcommand)]
        cmd: crate::lb::LbCmd,
    },
    /// VM NIC에 적용하는 방화벽 규칙 그룹. 단순 NIC는 nftables가 있는 노드가, SDN NIC는 OVN ACL이 적용한다.
    SecurityGroup {
        #[command(subcommand)]
        cmd: SecurityGroupCmd,
    },
    Volume {
        #[command(subcommand)]
        cmd: VolumeCmd,
    },
    /// 여러 VM이 함께 사용하는 공유 폴더(CephFS·NFS 풀): 목록, 생성, 크기 제한, 스냅샷, 삭제. VM에는 `vm share`로 추가한다.
    Share {
        #[command(subcommand)]
        cmd: crate::share::ShareCmd,
    },
    /// S3 버킷과 접근 키: 생성, 제한, 버전 관리, 객체 잠금, 자동 삭제, 키 교체. S3는 `ceph s3 enable`로 활성화한다.
    Bucket {
        #[command(subcommand)]
        cmd: crate::bucket::BucketCmd,
    },
    /// 설치 매체(ISO 이미지): 업로드, URL에서 다운로드, 목록과 사용 중인 VM, 삭제. VM에는 `vm cdrom`으로 연결한다.
    Iso {
        #[command(subcommand)]
        cmd: IsoCmd,
    },
    Vm {
        #[command(subcommand)]
        cmd: VmCmd,
    },
    /// 게스트 CPU 모델·플래그와 클러스터 CPU 기준: 사용할 수 있는 모델, 플래그, 기준
    Cpu {
        #[command(subcommand)]
        cmd: CpuCmd,
    },
    /// 템플릿(시작할 수 없는 원본 VM): 템플릿으로 전환·VM으로 되돌리기, 목록, 배포(연결 복제·여러 VM)
    Template {
        #[command(subcommand)]
        cmd: TemplateCmd,
    },
    /// 이미지 라이브러리: 잘 알려진 클라우드 이미지 카탈로그, 다운로드(→ 템플릿), 관리자 항목
    Image {
        #[command(subcommand)]
        cmd: ImageCmd,
    },
    /// HA 그룹: HA VM을 배치하고 복구할 노드와 우선순위
    HaGroup {
        #[command(subcommand)]
        cmd: HaGroupCmd,
    },
    /// HA 검사: 노드가 링크·핑·스토리지 풀 경로를 검사하고, 오래 실패하면 리더가 HA VM을 이동하거나 노드를
    /// 정지한다.
    HaCheck {
        #[command(subcommand)]
        cmd: HaCheckCmd,
    },
    /// 배치 규칙: VM끼리(같은 노드·다른 노드)나 VM과 노드(이 노드들 중에서만·이 노드들은 제외). hard 규칙은
    /// 필수 조건이고 soft 규칙은 벌점이다.
    PlacementRule {
        #[command(subcommand)]
        cmd: PlacementRuleCmd,
    },
    /// 최적 배치: 노드 부하(리더가 리스로 수신한 요약), 점수 정책과 최적 배치 설정
    Placement {
        #[command(subcommand)]
        cmd: PlacementCmd,
    },
    /// 스토리지 균형(계획 192): 풀이 가득 차기 전에 디스크를 같은 그룹의 다른 풀로 이동(추천 또는 자동)
    StorageBalance {
        #[command(subcommand)]
        cmd: crate::storage_balance::StorageBalanceCmd,
    },
    /// 보안 패치(계획 199): 노드와 게스트 OS의 보안 공지, 게스트 패치 설치, 폐쇄망의 패치 파일
    Patch {
        #[command(subcommand)]
        cmd: crate::patch::PatchCmd,
    },
    /// HA의 N+1 판정(계획 81): 노드마다 장애가 발생했을 때 시작할 수 없는 HA VM·용량을 초과하는 노드
    Ha {
        #[command(subcommand)]
        cmd: crate::simulate::HaCmd,
    },
    /// DPM(계획 93): 부하가 낮을 때 비투표 노드를 대기 상태로 전환하고 필요하면 깨운다 — 상태·설정·미리 보기·추천 적용
    Dpm {
        #[command(subcommand)]
        cmd: crate::dpm::DpmCmd,
    },
    /// AI 도우미에 질문한다(계획 84): 답변과 근거 목록(누르면 해당 화면), 변경은 서버 미리 보기로 생성한 제안 카드로만 —
    /// `ai approve`로 사용자가 승인해야 적용된다. 진행 표시는 표준 오류가 터미널일 때만, Ctrl-C는 질문을 중지한다.
    Ask(crate::ask::AskArgs),
    /// AI 도우미의 대화·제안·사용량·설정(계획 84)
    Ai {
        #[command(subcommand)]
        cmd: crate::ask::AiCmd,
    },
    /// 가정 분석(계획 81, 읽기 전용): 노드 장애·영역 장애·VM 추가·노드 추가·비우기, 여러 단계를 결합한 분석은 `-f steps.yaml`
    Simulate(crate::simulate::SimulateArgs),
    /// SAN 연결(계획 181): 노드 준비, 스토리지 배열의 LUN 검색, 공유 볼륨 그룹 생성
    San {
        #[command(subcommand)]
        cmd: crate::san::SanCmd,
    },
    /// 저장하기 전에 무엇이 끊기고 중지되는지 확인(계획 180, 읽기 전용): 노드 정지, 라우터·유동 IP·LB 삭제, 그 밖의 변경은
    /// `-f changes.yaml`. 종료 코드: 영향 없음 0, 있음 2(`--strict`면 알 수 없는 항목이 있어도 2)
    Rehearse(crate::rehearse::RehearseArgs),
    /// 노드마다 할당·사용(vCPU·오버커밋·CPU 사용률, 메모리, 로컬 풀 프로비저닝)과 공유 풀(계획 75 `GET /capacity`). 오버커밋
    /// 한도가 있으면(계획 86) 노드마다 "vCPU allocated 3 / 32 (8 threads × 4.0, cluster)"와 초과 여부
    Capacity,
    /// 오버커밋 한도(계획 86): 변경할 때의 영향 미리 보기(읽기 전용). 값을 변경하려면 `settings set overcommit.cpu=…`·
    /// `node overcommit`
    Overcommit {
        #[command(subcommand)]
        cmd: OvercommitCmd,
    },
    /// 용량 예측(계획 81 `GET /forecast`): 클러스터·노드·풀의 일별 값 추세와 주의(80 %)·가득 차는 날(80 % 구간)
    Forecast {
        /// 추세선 계산 기간(일): 14, 28, 56, 91
        #[arg(long, default_value_t = 28)]
        window: u32,
        /// 가정에 사용할 할당 vCPU 기준 = 공유 스레드 × 이 비율. 지정하지 않으면 설정 `overcommit`의 비율(설정이 없으면 4)
        #[arg(long)]
        vcpu_ratio: Option<f64>,
    },
    /// VM 백업(백업 풀에 저장한 디스크 복사본과 VM 설정)과 복원
    Backup {
        #[command(subcommand)]
        cmd: BackupCmd,
    },
    /// 백업 저장소(계획 68): 중복 제거 청크 저장소(백업 풀 안·S3), 암호화 키, GC·검증, DR(읽기 전용 연결·소유권 가져오기)
    BackupStore {
        #[command(subcommand)]
        cmd: crate::backup_store::BackupStoreCmd,
    },
    /// 백업 작업: 지정한 시각(UTC)에 선택한 VM들을 백업하고 보존 규칙대로 이전 백업을 삭제한다.
    BackupJob {
        #[command(subcommand)]
        cmd: BackupJobCmd,
    },
    /// DR 오케스트레이션(계획 76): 복구 계획(부팅 그룹·네트워크 맵·IP), 테스트 장애 조치·장애 조치·정리·취소, 실행 기록,
    /// RPO/RTO 보고, 페일백용 백업 작업
    Dr {
        #[command(subcommand)]
        cmd: crate::dr::DrCmd,
    },
    /// 복구 테스트(계획 108): 백업을 격리된 버블 네트워크에 복원해 시작한 테스트의 목록·보기·취소·정리·삭제, 켜 둔 VM(격리
    /// 복원)을 운영으로 전환. 시작은 `backup check`·`backup recovery-points --check`·`backup restore --isolated`.
    RecoveryCheck {
        #[command(subcommand)]
        cmd: crate::recovery_check::RecoveryCheckCmd,
    },
    /// 복구 증명(계획 202): 지정한 시각마다 백업을 격리된 네트워크에서 시작해 보고 결과를 서명한 보고서로 남긴다. 보고서 파일은
    /// `recovery-proof verify`로 서버 없이 확인한다.
    RecoveryProof {
        #[command(subcommand)]
        cmd: crate::recovery_proof::RecoveryProofCmd,
    },
    /// 랜섬웨어 대응(계획 203): 실행 중인 VM의 디스크 쓰기와 미끼 파일을 감시하고, 의심되면 복구 지점을 보호하고 VM을 격리한다.
    Ransomware {
        #[command(subcommand)]
        cmd: crate::ransomware::RansomwareCmd,
    },
    /// 승인형 AI 운영(계획 204): 경보가 발생하면 AI가 조사해 조치 하나를 제안하고, 사람이 웹 콘솔에서 승인하면 실행한다.
    Remediation {
        #[command(subcommand)]
        cmd: crate::remediation::RemediationCmd,
    },
    /// 라이브 마이그레이션 동시 실행 제한(계획 118): 실행·대기 중인 마이그레이션과 노드별 마이그레이션 네트워크,
    /// 설정(동시 수·비율·마이그레이션 네트워크)
    Migrations {
        #[command(subcommand)]
        cmd: crate::upgrade::MigrationsCmd,
    },
    /// 다른 하이퍼바이저(VMware)의 VM 가져오기(OVA, ESXi·vCenter)
    Import {
        #[command(subcommand)]
        cmd: ImportCmd,
    },
    /// VMware 이전(계획 72): 저장한 vCenter·ESXi 연결과 인벤토리, 여러 VM의 이전 계획·사전 점검
    Vmware {
        #[command(subcommand)]
        cmd: crate::vmware::VmwareCmd,
    },
    /// 클러스터 상태 백업(계획 143): 설정·봉인 키·지금 백업·파일 목록·다운로드(admin)
    StateBackup {
        #[command(subcommand)]
        cmd: crate::state_backup::StateBackupCmd,
    },
    /// 스마트 랙 PDU(계획 123): 콘센트 전력 읽기(SNMPv3·Redfish)와 노드 깨우기용 콘센트 제어 계정
    Pdu {
        #[command(subcommand)]
        cmd: crate::pdu::PduCmd,
    },
    /// ACME 인증서(계획 73): 계정·DNS-01 공급자·인증서(노드별·공유), 지금 갱신
    Cert {
        #[command(subcommand)]
        cmd: crate::cert::CertCmd,
    },
    /// 하위 명령 없이: 현재 클러스터를 매니페스트 YAML로 내보낸다(계획 73). 하위 명령은 VM 내보내기(OVA/OVF, 계획 72):
    /// 목록·보기·다운로드·삭제(생성은 `vm export`)
    #[command(args_conflicts_with_subcommands = true)]
    Export {
        #[command(subcommand)]
        cmd: Option<crate::vm_export::ExportCmd>,
        #[command(flatten)]
        manifests: crate::declarative::ExportArgs,
    },
    /// 매니페스트 파일의 계획을 표시하고 확인을 받아 적용한다(계획 73 — 서버가 계획한다, 다시 적용하면 변경된 것만).
    Apply(crate::declarative::ApplyArgs),
    /// 매니페스트와 클러스터의 차이(종료 코드 0 같음, 1 다름, 2 오류 — CI에서 사용한다)
    Diff(crate::declarative::Files),
    /// 적용하지 않고 계획만 표시한다(`--out`이면 저장해 `apply --plan`으로 그대로 적용한다).
    Plan(crate::declarative::PlanArgs),
    /// 적용 세트(계획 73): 마지막 선언을 기억하는 이름
    Set {
        #[command(subcommand)]
        cmd: crate::declarative::SetCmd,
    },
    /// 설정 이력(계획 73): 누가·언제·어디서·왜 변경했는지(`history show`는 이력 항목 하나의 비교)
    History(crate::history::HistoryArgs),
    /// 사용량(계획 87): VM별 기간 합계(vCPU·메모리·디스크 GiB·시간, CPU 초, 수신/송신 바이트·패킷), `usage vm`·`usage folders`·
    /// `usage volumes --unattached`, `-o csv`는 결정적 내보내기
    Usage(crate::usage::UsageArgs),
    /// 에너지(계획 93-2): 클러스터 현재 W·오늘/이번 달 kWh·탄소, `energy history [--node N] [--range …] [--recompute]`,
    /// `energy carbon set --intensity G [--timezone TZ] [--schedule-file F] [--pue X]`
    Energy(crate::energy::EnergyArgs),
    /// 흐름 관측(계획 89): `flow watch create|list|extend|delete`
    Flow {
        #[command(subcommand)]
        cmd: crate::flow::FlowCmd,
    },
    /// Kubernetes 연동(계획 88): `k8s credentials create <클러스터>`는 구성 요소 자격 증명(폴더·사용자·범위 제한 토큰·Secret YAML)
    K8s {
        #[command(subcommand)]
        cmd: crate::k8s::K8sCmd,
    },
    /// 설정 복원(계획 73): 리소스 하나를 이력 항목으로(삭제한 것은 같은 id로 복원), 또는 `--at`으로 여러 개를 한 시점으로
    Restore(crate::history::RestoreArgs),
    /// 적용 세트의 드리프트(선언과 실제의 차이·변경한 사용자) — 종료 코드 0 없음, 1 있음
    Drift {
        /// 이 세트만
        set: Option<String>,
    },
    Task {
        #[command(subcommand)]
        cmd: TaskCmd,
    },
    User {
        #[command(subcommand)]
        cmd: UserCmd,
    },
    Token {
        #[command(subcommand)]
        cmd: TokenCmd,
    },
    /// 인벤토리 폴더(VM·네트워크·스토리지 풀 트리), 리소스 이동, 할당량과 사용량
    Folder {
        #[command(subcommand)]
        cmd: FolderCmd,
    },
    /// 역할: 내장(admin·operator·viewer·auditor)과 권한 목록으로 생성한 사용자 정의 역할
    Role {
        #[command(subcommand)]
        cmd: RoleCmd,
    },
    /// 로컬 그룹: 멤버와 연결한 외부 그룹(LDAP·OIDC). grant의 주체가 된다.
    Group {
        #[command(subcommand)]
        cmd: GroupCmd,
    },
    /// 권한 부여: (사용자·그룹, 역할, 루트·폴더·객체). 하위로 상속된다(propagate).
    Grant {
        #[command(subcommand)]
        cmd: GrantCmd,
    },
    /// 유효 권한: 내 권한, 사용자의 대상 권한과 근거, 대상에 접근할 수 있는 사용자
    Perm {
        #[command(subcommand)]
        cmd: PermCmd,
    },
    /// 내 2단계 인증(TOTP·복구 코드). 패스키는 웹에서 등록한다.
    #[command(name = "2fa")]
    TwoFactor {
        #[command(subcommand)]
        cmd: TwoFactorCmd,
    },
    /// 인증 영역(admin만): 외부 LDAP 디렉터리나 OIDC IdP로 로그인할 수 있게 한다.
    Realm {
        #[command(subcommand)]
        cmd: RealmCmd,
    },
    /// 클러스터 설정(업데이트 채널)
    Settings {
        #[command(subcommand)]
        cmd: SettingsCmd,
    },
    /// 구독 키와 상태(이전 명령 — 키 하나). 여러 키·코어 기준은 `license`.
    Subscription {
        #[command(subcommand)]
        cmd: SubscriptionCmd,
    },
    /// 라이선스: 키 목록(여러 키의 합계), 사용/권리, 유예, 노드 추가 검사, 사용 보고서, 클러스터 ID
    License {
        #[command(subcommand)]
        cmd: crate::license::LicenseCmd,
    },
    /// 취약점 권고 파일(계획 143-5b): 서명된 파일 가져오기, 요약, 노드 버전 대조
    Advisories {
        #[command(subcommand)]
        cmd: crate::advisories::AdvisoriesCmd,
    },
    /// 옵트인 텔레메트리(기본 비활성화). 활성화하면 리더가 하루 한 번 클러스터 규모를 전송한다.
    Telemetry {
        #[command(subcommand)]
        cmd: TelemetryCmd,
    },
    /// 경보: 규칙(지표 임계값·지속 시간, 상태, 이벤트), 활성 경보, 보낸 알림 기록
    Alert {
        #[command(subcommand)]
        cmd: AlertCmd,
    },
    /// 알림 대상(SMTP, webhook·Slack·Teams·ntfy·Gotify)과 테스트 전송(admin만)
    Notify {
        #[command(subcommand)]
        cmd: NotifyCmd,
    },
    /// Prometheus 수집 엔드포인트 `GET /api/v1/metrics`(기본 비활성화)
    Prometheus {
        #[command(subcommand)]
        cmd: PrometheusCmd,
    },
    /// 사용량 지표 목록: `metrics vms`(VM마다 할당과 최근 사용)
    Metrics {
        #[command(subcommand)]
        cmd: MetricsCmd,
    },
    /// 감사 로그(admin만): 모든 노드의 변경 요청·로그인·콘솔 열기를 최신순으로. `audit verify`는 해시 체인 확인
    Audit(AuditArgs),
    /// 원격 클러스터: 다른 Orbivisor 클러스터를 등록해 상태를 모아 보고, 그 클러스터의 API를 이 클러스터를
    /// 거쳐 호출한다(저장한 그 클러스터의 API 토큰으로).
    Remote {
        #[command(subcommand)]
        cmd: RemoteCmd,
    },
    /// 여러 클러스터 통합 화면(허브): `fleet status`(클러스터 표 — 최신 여부), `fleet nodes`(노드별 상태), `fleet search <q>`
    /// (모든 클러스터 검색)
    Fleet {
        #[command(subcommand)]
        cmd: crate::fleet::FleetCmd,
    },
}

#[derive(Args)]
struct LoginArgs {
    #[arg(long, default_value = "admin", conflicts_with = "token_file")]
    user: String,
    /// 인증 영역. `local`이 아니면 그 영역의 사용자 이름(`@영역` 없이)으로 로그인한다.
    #[arg(long, default_value = "local", conflicts_with = "token_file")]
    realm: String,
    /// 비밀번호가 저장된 파일. 없으면 터미널에서 입력받는다.
    #[arg(long, conflicts_with = "token_file")]
    password_file: Option<PathBuf>,
    /// 2단계 인증 코드(인증 앱의 코드나 복구 코드). 없으면 필요할 때 터미널에서 입력받는다.
    #[arg(long, conflicts_with = "token_file")]
    code: Option<String>,
    /// 웹 UI에서 생성한 API 토큰이 저장된 파일(`-`면 표준 입력). 비밀번호 대신 이 토큰을 확인해 저장한다
    /// (SSO(OIDC) 사용자).
    #[arg(long)]
    token_file: Option<PathBuf>,
    /// HTTPS 서버의 클러스터 CA 지문(`sha256:...`). 처음 로그인할 때 필요하다.
    /// `orbivisorctl cluster init`의 출력이나 다른 노드의 `orbivisorctl cluster status`에서 확인한다.
    #[arg(long)]
    ca_fingerprint: Option<String>,
    /// 서버 인증서를 클러스터 CA 대신 OS 신뢰 저장소로 검증한다(관리자 인증서 `[api] tls_cert`를 설정한 노드,
    /// 공인 인증서로 TLS를 종료하는 프록시). 설정을 저장해 다음 명령에도 적용한다.
    #[arg(long, conflicts_with = "ca_fingerprint")]
    system_ca: bool,
}

/// 이 서버의 opld에 제어 소켓으로 보내는 명령의 공통 인자
#[derive(Args)]
struct LocalArgs {
    /// orbivisord 제어 소켓 (기본: /run/orbivisor/orbivisord.sock — 없고 이전 /run/opl/opld.sock이 있으면 그것)
    #[arg(long, env = "ORBIVISOR_SOCKET")]
    socket: Option<PathBuf>,
}

impl LocalArgs {
    fn socket(&self) -> PathBuf {
        self.socket.clone().unwrap_or_else(|| {
            default_socket(
                Path::new("/run/orbivisor/orbivisord.sock"),
                Path::new("/run/opl/opld.sock"),
            )
        })
    }
}

/// 제어 소켓 기본값: 새 자리, 그것이 없고 옛 자리가 있으면 옛 자리(옛 판 데몬이 도는 노드의 새 CLI)
fn default_socket(new: &Path, old: &Path) -> PathBuf {
    if !new.exists() && old.exists() {
        old.to_path_buf()
    } else {
        new.to_path_buf()
    }
}

#[derive(Subcommand)]
enum ClusterCmd {
    /// 이 노드 하나로 새 클러스터를 생성한다. 관리자 비밀번호와 다음 노드의 조인 URL을 출력한다. SDN(OVN)을 활성화한 상태로
    /// 생성하고(이 노드가 OVN을 실행할 수 있을 때 — 패키지는 백그라운드에서 배포판 저장소로 설치한다) 참여하는 노드는 자동으로 chassis가 된다.
    Init {
        /// 클러스터 이름
        #[arg(long)]
        name: String,
        /// SDN(OVN)을 활성화하지 않는다(나중에 `orbivisorctl sdn enable`로 활성화할 수 있다).
        #[arg(long)]
        no_sdn: bool,
        /// CA 키를 잠그지 않는다: 모든 노드가 키를 갖고, 조인 토큰에 노드 이름이 필요 없다. 테스트용.
        #[arg(long, hide = true)]
        unlocked_ca: bool,
        #[command(flatten)]
        local: LocalArgs,
    },
    /// 이 노드를 조인 URL의 클러스터에 추가한다.
    Join {
        url: String,
        #[command(flatten)]
        local: LocalArgs,
    },
    /// 이 노드를 클러스터에서 제거한다. 이 노드에 배정된 VM이 없어야 한다. 노드 2대 클러스터의 단독 투표 노드이면 대기 노드의
    /// 동기화가 완료될 때까지 기다린 뒤 투표 역할을 넘기고 제거된다(계획 142).
    Leave {
        #[command(flatten)]
        local: LocalArgs,
    },
    /// 클러스터 이름, CA 지문, 멤버
    Status,
    /// 클러스터 CA 인증서(PEM). 프런트엔드 프록시가 노드 인증서를 확인할 때 사용한다. 하위 명령은 CA 키를 잠근 클러스터용이다(계획 171).
    Ca {
        #[command(subcommand)]
        cmd: Option<crate::ca::CaCmd>,
    },
    /// 클러스터에 저장된 비밀번호·토큰·키를, 위트니스가 아닌 노드만 가진 키로 봉인(계획 172)
    Secrets {
        #[command(subcommand)]
        cmd: crate::secrets::SecretsCmd,
    },
    /// 프런트엔드(로드 밸런서)가 호출할 API 노드(`api` 역할)의 이름·주소·zone. `-o haproxy`면 HAProxy `server` 줄
    ApiEndpoints,
    /// 새 노드를 추가할 조인 URL을 생성한다. 한 번만 사용할 수 있다. CA 키를 잠근 클러스터에서는 새 노드의 `--name`·`--address`와 복구
    /// 코드가 필요하고, 인증서는 이 명령을 실행하는 컴퓨터에서 생성한다.
    JoinToken {
        /// 유효 시간(초)
        #[arg(long, default_value_t = 3600)]
        ttl: u64,
        #[command(flatten)]
        node: crate::ca::NewNodeArgs,
    },
    /// 장애 노드를 클러스터에서 제거한다. 되돌릴 수 없다.
    RemoveNode {
        node: String,
        /// 확인
        #[arg(long)]
        force: bool,
    },
    /// 노드 2대 자동 역할 인계(계획 142): 응답한 노드(`--server`)의 역할(주·대기·보류), 상대 노드의 응답 여부, 인계할 수 없는 사유
    Failover,
    /// 노드 2대 클러스터에서 상대 노드가 꺼졌다고 보증하고 응답한 노드(`--server`)를 단독 투표 노드로 승격한다. 상대가 응답하면
    /// 거부된다. 상대가 실제로 실행 중이면 두 노드가 함께 주 노드가 될 수 있으니 꺼진 것을 확인한 뒤에만 사용한다.
    Promote {
        /// 상대 노드 이름(확인)
        #[arg(long)]
        confirm: String,
    },
    /// 복구 보류를 해제한다(계획 143-3): `orbivisord restore-state`로 복원한 클러스터는 확인 전까지 HA·자동 시작·배치·예약 작업을
    /// 하지 않는다. VM이 실제로 실행 중인 노드를 확인한 뒤 실행한다.
    RestoreConfirm,
    /// 클러스터 업그레이드(계획 118): 사전 점검·계획, 노드를 하나씩(위트니스 처음, 리더 마지막) 유지보수 → 비우기 →
    /// 패키지 → 재시작 → 상태 확인 → 유지보수 해제, 일시 중지·재개·중단·재시도·건너뛰기
    Upgrade {
        #[command(subcommand)]
        cmd: crate::upgrade::UpgradeCmd,
    },
}

#[derive(Subcommand)]
enum NodeCmd {
    List,
    Get {
        node: String,
    },
    /// 노드의 CPU 검사 결과(QEMU·가속기·호스트 CPU)와 그 노드 QEMU의 CPU 모델(사용 가능 여부·누락된 플래그)
    Cpu {
        node: String,
        /// 먼저 노드 QEMU에서 다시 조회한다(Task가 완료될 때까지 기다린다). 보통은 QEMU를 업그레이드하면 자동으로 다시 읽는다.
        #[arg(long)]
        refresh: bool,
    },
    /// 노드의 NUMA 토폴로지(소켓·NUMA 노드·L3·거리·hugepages), 예약·전용·공유 CPU, 호스트 노드별 사용량, 실행 중인 VM의
    /// 고정과 경고
    Topology {
        node: String,
        /// 노드에서 직접 조회한 여유 메모리·여유 hugepages·orbivisord 친화도도 표시한다.
        #[arg(long)]
        live: bool,
    },
    /// 노드의 SDN 설정(계획 66): 공급자 네트워크가 사용하는 physnet(Linux 브리지)과 게이트웨이 우선순위를 표시하거나 변경한다.
    /// 지정한 항목만 변경한다(admin).
    Sdn(crate::routing::NodeSdnArgs),
    /// 노드의 호스트 리소스 설정(예약·전용 CPU, 실행 중 hugepages 예약, 호스트 예약 메모리)을 표시하거나 변경한다.
    /// 지정한 항목만 변경한다.
    Resources {
        node: String,
        #[command(flatten)]
        args: ResourcesArgs,
    },
    /// 노드의 업데이트 확인 결과(업그레이드할 수 있는 패키지)를 표시한다.
    Updates {
        node: String,
        /// 먼저 노드에서 다시 확인하고(Task가 완료될 때까지 기다린다) 결과를 표시한다.
        #[arg(long)]
        refresh: bool,
    },
    /// 노드의 패키지를 업그레이드한다(`apt-get dist-upgrade`). VM은 계속 실행되고 orbivisord가 잠깐 재시작된다. 한 번에
    /// 한 노드만 한다.
    Upgrade {
        node: String,
        /// 업그레이드 Task가 완료될 때까지 기다린다.
        #[arg(long)]
        wait: bool,
    },
    /// 노드를 유지보수로 전환하거나(`on` — 새 VM을 배치하지 않는다) 종료한다(`off`). 실행 중인 VM은 그대로다.
    Maintenance {
        node: String,
        state: Switch,
        /// Ceph가 지금 이 노드를 중지하면 안 된다고 해도(`ceph osd ok-to-stop`·`ceph mon ok-to-stop`) 유지보수로 전환한다.
        #[arg(long)]
        force: bool,
    },
    /// 노드의 역할을 변경한다. `api`(프런트엔드가 호출하는 API 노드), `none`(역할 없음), `default`(기본: 위트니스가
    /// 아니면 `api`). API 노드가 아니면 상태 검사(`GET /api/v1/health`)가 503이다.
    Roles {
        node: String,
        /// `api`, `none`, `default`
        roles: String,
    },
    /// 노드 레이블을 추가하거나 변경하고(`KEY=VALUE`) 삭제한다(`--rm KEY`). 배치 규칙의 `node_tag`(예:
    /// `zone=rack-a`)가 이 레이블을 참조한다.
    #[command(group(ArgGroup::new("change").required(true).multiple(true).args(["labels", "remove"])))]
    Label {
        node: String,
        #[arg(value_name = "KEY=VALUE", value_parser = parse_label)]
        labels: Vec<(String, String)>,
        /// 삭제할 레이블 키(여러 번 지정할 수 있다)
        #[arg(long = "rm", value_name = "KEY")]
        remove: Vec<String>,
    },
    /// 노드를 유지보수로 전환하고 실행 중인 VM을 하나씩 다른 노드로 라이브 마이그레이션한다. 로컬 풀
    /// 디스크 VM은 마이그레이션할 수 없다.
    Drain {
        node: String,
        /// 비우기 Task가 완료될 때까지 기다린다. 마이그레이션하지 못한 VM이 있으면 실패한다.
        #[arg(long)]
        wait: bool,
        /// Ceph가 지금 이 노드를 중지하면 안 된다고 해도 비운다.
        #[arg(long)]
        force: bool,
    },
    /// 노드별 최근 사용량 측정값(CPU, 메모리, 디스크, 네트워크, 데이터 파일 시스템). `-o json`은 보관 중인 모든
    /// 측정값(1시간)이다. `--range`·`--from`이면 NODE의 기록 요약이고, NODE가 없으면 클러스터 요약(클러스터 열, 노드 줄,
    /// 상위 VM, 풀)이다. NODE만 지정하면 지난 1시간의 기록 요약이다.
    Stats {
        node: Option<String>,
        #[command(flatten)]
        stats: StatsArgs,
    },
    /// 노드의 오버커밋 배수(계획 86): 지정하지 않으면 실효 배수와 그 출처(이 노드·클러스터)를 표시하고, `--cpu`·`--memory`는 이
    /// 노드만 재정의하며, `--reset`은 재정의를 삭제해 클러스터 값을 따르게 한다(admin). 클러스터 한도가 비활성화되어 있으면 먼저
    /// `settings set overcommit=on`.
    #[command(group(ArgGroup::new("ratio").multiple(true).args(["cpu", "memory"]).conflicts_with("reset")))]
    Overcommit {
        node: String,
        /// 공유 CPU 스레드 하나에 할당할 vCPU 배수(1.0~16.0)
        #[arg(long)]
        cpu: Option<String>,
        /// 일반 메모리 대비 배수(0.5~1.5). 1.0을 초과하면 `--acknowledge-memory-risk`
        #[arg(long)]
        memory: Option<String>,
        /// 이 노드의 재정의를 삭제한다.
        #[arg(long)]
        reset: bool,
        /// 메모리 배수 1.0 초과의 위험을 인지했음을 확인한다.
        #[arg(long)]
        acknowledge_memory_risk: bool,
    },
    /// 동결된 노드(호스트 종료 정책 `freeze`로 HA VM을 정지하고 꺼진 노드)의 표시를 삭제해 리더가 그 HA VM을 다른 노드로
    /// 이동하게 한다. 복귀하지 않는 노드에 사용한다(오프라인일 때만).
    Unfreeze {
        node: String,
    },
    /// 노드의 포트 기록을 삭제한다(계획 75 리뷰 2): NIC를 제거했거나 다른 이름의 NIC로 교체했거나 주소를 의도적으로 삭제한 포트가
    /// 사라짐(missing)·끊김으로 남아 링크 경보가 발생하는 것을 중지한다. 현재 사용하는 포트는 다음 수집 때 다시 기록된다.
    ForgetPorts {
        node: String,
        #[arg(required = true)]
        ports: Vec<String>,
    },
    /// 노드의 전원 끄기 강제 차단(IPMI·Redfish·명령). 리더가 리스를 잃은 노드의 전원을 끄고 꺼진 것을 확인하면 watchdog를
    /// 기다리지 않고 HA VM을 이동한다. admin만 사용할 수 있다.
    Fence {
        #[command(subcommand)]
        cmd: FenceCmd,
    },
    /// 노드의 강제 차단 방법마다 전원 상태를 읽는다(전원은 변경하지 않는다). 그 노드에 연결한 API면 이웃 노드가 읽는다.
    FenceTest {
        node: String,
    },
    /// 노드의 네트워크 인터페이스(종류·상태·carrier·속도·master·주소). 본딩이면 그 아래에 포트마다 한 줄이다.
    Interfaces {
        node: String,
    },
    /// 노드의 HA 검사 결과(노드가 5초마다 검사한다). 실패가 grace를 초과해 이어지면 리더가 검사의 대응을 실행한다.
    Checks {
        node: String,
    },
    /// 노드의 디스크와 Ceph OSD로 사용할 수 있는지 여부(`available`, 초기화해야 사용할 수 있는 `wipeable`, 사용할 수 없는 `in use`)
    Disks {
        node: String,
    },
    /// 노드의 하드웨어(계획 82): 전원 공급 장치·팬·온도·전압·메모리 ECC·디스크 SMART·RAID의 상태와 값
    Hardware {
        #[command(subcommand)]
        cmd: NodeHardwareCmd,
    },
    /// 노드 GPU(계획 94): 준비 점검(`check`)과 설정(`set` — SR-IOV VF 수·제외 장치)
    Gpu {
        #[command(subcommand)]
        cmd: crate::gpu::NodeGpuCmd,
    },
    /// 노드에 연결된 USB 장치(계획 187): 포트·번호·이름·일련번호·속도, 사용 중인 VM, VM에 추가할 수 없는 사유
    Usb {
        node: String,
    },
    /// 호스트 신뢰(계획 105): 판정·사유·PCR 비교 표. `approve <node>`(admin — 이름 확인)는 현재 TPM 상태를 승인하고
    /// `revoke <node>`는 승인을 철회한다.
    Trust(crate::host_trust::NodeTrustArgs),
    /// 노드 전력(계획 93-1): 현재 W·소스(BMC·IPMI·hwmon 전력계·RAPL·모델)·경과 시간, 유휴 W, 소스별 값, WoL 포트.
    /// 소스·유휴/최대 W는 `node hardware set --power-source|--idle-w|--max-w|--rapl-overhead-w`로 설정한다.
    Power {
        node: String,
    },
    /// 노드의 전원 관리 설정(계획 93): 깨우기 방법(WoL·BMC·명령)·DPM 포함/제외·대기 전력과 단계
    PowerSettings {
        #[command(subcommand)]
        cmd: crate::power::PowerSettingsCmd,
    },
    /// 노드를 대기 상태로 전환한다(admin): DPM과 같은 판정 뒤 유지보수·비우기·OS 종료. `--dry-run`은 판정과 미리 보기만,
    /// `--ignore-limits`는 켜 둘 최소 노드·제한·허용 시간대를 무시한다.
    Standby {
        node: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        ignore_limits: bool,
    },
    /// 대기·깨우기 실패 노드를 첫 번째 깨우기 방법부터 시도해 깨운다(admin). `--all`이면 해당 노드 모두.
    Wake {
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        node: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// 깨우기 테스트(admin): 대기 상태로 전환하고 `--wake-after`초(기본 60) 뒤 깨워 `wake_verified`를 기록한다.
    PowerTest {
        node: String,
        #[arg(long, value_name = "SECS")]
        wake_after: Option<u32>,
        #[arg(long)]
        ignore_limits: bool,
    },
}

/// `node hardware`
#[derive(Subcommand)]
enum NodeHardwareCmd {
    /// 전체 단계, 소스(hwmon·EDAC·SMART·mdraid·IPMI)별 상태, 전원 이중화, 메모리 오류 수, 마지막 하드웨어 이벤트와 부품
    /// 표(심각한 것 먼저 — 노드에서 조회한 값이 있으면 값까지)
    Show { node: String },
    /// BMC 연결과 소스를 설정한다(admin). `--redfish URL`·`--ipmi ADDRESS`·`--from-fence`(이 노드 강제 차단 설정의 첫 Redfish·IPMI
    /// 방법 — 전원 권한이 있는 계정이므로 읽기 전용 계정을 권장한다)·`--no-bmc` 중 하나, 지정하지 않으면 현재 BMC를 유지한다.
    /// 비밀번호는 `--password-stdin`(표준 입력 한 줄)으로만 받고, 지정하지 않으면 같은 종류·주소·사용자의 저장된 비밀번호를 사용한다.
    Set(crate::hardware::HardwareSetArgs),
    /// 저장된 BMC 설정으로 한 번 읽기를 테스트한다(그 노드가 직접 읽는다 — 롤업·전원, IPMI는 센서 목록).
    Test { node: String },
    /// 부품 id를 무시 목록에 추가한다(단계 `ok`·이유 `ignored` — 빈 PSU 슬롯·항상 빨간색인 센서, 32개까지). `--remove`면 제거한다.
    Ignore {
        node: String,
        #[arg(required = true, value_name = "PART")]
        parts: Vec<String>,
        #[arg(long)]
        remove: bool,
    },
}

/// `node fence`
#[derive(Subcommand)]
enum FenceCmd {
    /// 방법들을 표시한다(비밀번호는 저장 여부만).
    Get { node: String },
    /// 방법 전체를 교체한다. 파일은 `{"methods": [...]}` JSON(`-`면 표준 입력, `get --json`의 출력도 된다 — 그
    /// `revision`이 있으면 `If-Match`로 보낸다)이다.
    /// 방법의 `password`를 생략하면 같은 종류·주소·사용자의 저장된 비밀번호를 사용하고, 빈 문자열이면 삭제한다.
    Set {
        node: String,
        #[arg(short = 'f', long = "file", value_name = "FILE")]
        file: PathBuf,
    },
    /// 강제 차단 설정을 삭제한다(리더는 watchdog만 기다린다).
    Delete { node: String },
}

/// `node fence get`의 열
const FENCE_HEADERS: &[&str] = &["#", "KIND", "TARGET", "USER", "PASSWORD"];

/// `node fence get`의 행: 방법마다 종류, 대상(IPMI `주소:포트`, Redfish URL[`#시스템`], 명령은 `off`, PDU는 콘센트들), 사용자,
/// 비밀번호가 저장되어 있는지(`set`)
fn fence_rows(view: &Value) -> Vec<Vec<String>> {
    let methods = view["methods"].as_array().cloned().unwrap_or_default();
    methods
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let target = match m["kind"].as_str() {
                Some("ipmi") => format!("{}:{}", cell(&m["address"]), cell(&m["port"])),
                Some("redfish") => match m["system_id"].as_str() {
                    Some(id) => format!("{}#{id}", cell(&m["url"])),
                    None => cell(&m["url"]),
                },
                Some("pdu") => m["outlets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|o| format!("{}/{}", cell(&o["pdu"]), cell(&o["outlet"])))
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => cell(&m["off"]),
            };
            let password = if m["has_password"] == json!(true) {
                "set"
            } else {
                "-"
            };
            vec![
                (i + 1).to_string(),
                cell(&m["kind"]),
                target,
                cell(&m["user"]),
                password.into(),
            ]
        })
        .collect()
}

/// `node fence set -f`의 본문. `node fence get --json`의 출력도 받도록 그 읽기 전용 필드(`node`·`revision`, 방법의
/// `has_password`)를 뺀다.
fn fence_body(mut body: Value) -> Value {
    if let Some(top) = body.as_object_mut() {
        top.remove("node");
        top.remove("revision");
    }
    if let Some(methods) = body["methods"].as_array_mut() {
        for m in methods.iter_mut().filter_map(Value::as_object_mut) {
            m.remove("has_password");
        }
    }
    body
}

/// `node fence set -f`의 파일(`-`면 표준 입력)
fn read_fence_file(path: &PathBuf) -> anyhow::Result<Value> {
    let text = if path.as_os_str() == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut s)
            .context("cannot read standard input")?;
        s
    } else {
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?
    };
    serde_json::from_str(&text).with_context(|| format!("{} is not JSON", path.display()))
}

/// `node fence get|set|delete`
async fn node_fence(
    client: &Client,
    cmd: FenceCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        FenceCmd::Get { node } => {
            let view = client.get(&format!("/nodes/{}/fence", seg(&node))).await?;
            if json_out {
                print_json(out, &view)?;
            } else {
                table(out, FENCE_HEADERS, &fence_rows(&view))?;
            }
        }
        FenceCmd::Set { node, file } => {
            let file = read_fence_file(&file)?;
            let mut r = client
                .request(Method::PUT, &format!("/nodes/{}/fence", seg(&node)))
                .json(&fence_body(file.clone()));
            // `get --json`의 출력이면 읽은 revision으로 쓴다(그 사이 바뀌었으면 412).
            if let Some(revision) = file.get("revision").filter(|r| !r.is_null()) {
                r = r.header(reqwest::header::IF_MATCH, cell(revision));
            }
            let view = client.send(r).await?;
            let n = view["methods"].as_array().map_or(0, Vec::len);
            writeln!(out, "node {node}: power fencing set ({n} methods)")?;
        }
        FenceCmd::Delete { node } => {
            client
                .delete(&format!("/nodes/{}/fence", seg(&node)))
                .await?;
            writeln!(out, "node {node}: power fencing removed")?;
        }
    }
    Ok(())
}

/// `node interfaces`의 열
const INTERFACE_HEADERS: &[&str] = &[
    "NAME",
    "KIND",
    "STATE",
    "CARRIER",
    "SPEED",
    "MASTER",
    "ADDRESSES",
];

/// `node checks`의 열
const CHECK_HEADERS: &[&str] = &["NAME", "STATE", "SINCE", "ERROR"];

/// `node interfaces`·`node checks`: 노드 상태의 목록 `part`(`interfaces`·`checks`)를 `-o json`이면 그대로(없으면 빈
/// 목록), 아니면 표로 찍는다.
async fn node_part(
    client: &Client,
    node: &str,
    part: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let n = client.get(&format!("/nodes/{}", seg(node))).await?;
    let items = n["status"][part].as_array().cloned().unwrap_or_default();
    if json_out {
        return Ok(print_json(out, &Value::Array(items))?);
    }
    if part == "interfaces" {
        table(out, INTERFACE_HEADERS, &interface_rows(&items))?;
    } else {
        let rows: Vec<Vec<String>> = items.iter().map(check_row).collect();
        table(out, CHECK_HEADERS, &rows)?;
    }
    Ok(())
}

/// `node interfaces`의 행. 본딩이면 그 아래에 `  port <이름>` 행이 포트마다 붙는다(상태·속도).
fn interface_rows(interfaces: &[Value]) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for i in interfaces {
        let addresses: Vec<String> = i["addresses"]
            .as_array()
            .map(|a| a.iter().map(cell).collect())
            .unwrap_or_default();
        rows.push(vec![
            cell(&i["name"]),
            cell(&i["kind"]),
            cell(&i["state"]),
            cell(&i["carrier"]),
            cell(&i["speed_mbps"]),
            cell(&i["master"]),
            if addresses.is_empty() {
                "-".into()
            } else {
                addresses.join(",")
            },
        ]);
        for port in i["bond"]["ports"].as_array().into_iter().flatten() {
            rows.push(vec![
                format!("  port {}", cell(&port["name"])),
                "-".into(),
                cell(&port["state"]),
                "-".into(),
                cell(&port["speed_mbps"]),
                "-".into(),
                "-".into(),
            ]);
        }
    }
    rows
}

/// `node checks`의 행. SINCE는 노드 시계로 실패·degraded가 시작된 때다.
fn check_row(c: &Value) -> Vec<String> {
    vec![
        cell(&c["name"]),
        cell(&c["state"]),
        c["since"].as_i64().map_or_else(|| "-".into(), unix_time),
        cell(&c["error"]),
    ]
}

/// `node list`의 CHECKS: 보고가 없으면(옛 서버, 위트니스) `-`, 실패한 검사가 있으면 `failing:<이름,…>`, degraded가
/// 있으면 `degraded`, 아니면 `ok`다.
fn node_checks_cell(status: &Value) -> String {
    let checks = status["checks"].as_array().cloned().unwrap_or_default();
    if checks.is_empty() {
        return "-".into();
    }
    let failing: Vec<String> = checks
        .iter()
        .filter(|c| c["state"] == "failing")
        .map(|c| cell(&c["name"]))
        .collect();
    if !failing.is_empty() {
        format!("failing:{}", failing.join(","))
    } else if checks.iter().any(|c| c["state"] == "degraded") {
        "degraded".into()
    } else {
        "ok".into()
    }
}

/// `node fence-test`의 열
const FENCE_TEST_HEADERS: &[&str] = &["#", "KIND", "POWER", "ERROR"];

/// `node fence-test`: 읽은 노드와 방법마다의 전원·오류
async fn node_fence_test(
    client: &Client,
    node: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let result = client
        .post(&format!("/nodes/{}/fence-test", seg(node)), &json!({}))
        .await?;
    if json_out {
        return Ok(print_json(out, &result)?);
    }
    writeln!(out, "checked by {}", cell(&result["checked_by"]))?;
    let methods = result["methods"].as_array().cloned().unwrap_or_default();
    let rows: Vec<Vec<String>> = methods
        .iter()
        .enumerate()
        .map(|(i, m)| {
            vec![
                (i + 1).to_string(),
                cell(&m["kind"]),
                cell(&m["power"]),
                cell(&m["error"]),
            ]
        })
        .collect();
    table(out, FENCE_TEST_HEADERS, &rows)?;
    Ok(())
}

/// `node stats`·`vm stats`의 공통 인자
#[derive(Args)]
struct StatsArgs {
    /// 5초마다 다시 읽어 새 표를 이어서 출력한다(Ctrl-C로 종료한다).
    #[arg(long, conflicts_with_all = ["range", "from", "points"])]
    watch: bool,
    /// 기록 요약(`--range`·`--from`·`--until`·`--points`): 항목별 범위의 AVG·MAX·MIN·p50·p95. 근삿값이면 `P95~`이다.
    #[command(flatten)]
    range: RangeArgs,
}

/// `node maintenance`의 활성화·비활성화
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Switch {
    On,
    Off,
}

/// `node maintenance`: 노드를 읽어 라벨과 spec은 그대로 두고 `maintenance`만 바꿔 그 revision으로
/// (`If-Match`) 다시 쓴다. 읽은 뒤 status만 바뀌어도 revision이 달라지므로 `revision_mismatch`면 다시 한다.
/// 끄면 그 노드의 끝나지 않은 비우기가 멈춘다고 `err`(stderr)에 알린다(Task 목록을 읽지 못하면 그 경고).
async fn node_maintenance(
    client: &Client,
    node: &str,
    on: bool,
    force: bool,
    out: &mut (dyn Write + Send),
    err: &mut dyn Write,
) -> anyhow::Result<()> {
    let query = if force { "?force=true" } else { "" };
    let id = put_node_at(client, node, query, |current| {
        spec_update(current, "maintenance", json!(on))
    })
    .await?;
    let state = if on { "on" } else { "off" };
    writeln!(out, "node {node}: maintenance {state}")?;
    if !on {
        // 비우기 Task는 유지보수가 끝나면 멈춘다. 유지보수는 이미 꺼졌으므로 찾아보지 못해도 경고만 한다.
        let tasks = match client.get("/tasks").await {
            Ok(tasks) => tasks,
            Err(e) => {
                writeln!(err, "warning: cannot check for a running drain: {e}")?;
                return Ok(());
            }
        };
        let draining = tasks["items"].as_array().into_iter().flatten().find(|t| {
            t["spec"]["op"]["kind"] == "node-drain"
                && cell(&t["spec"]["node"]) == id
                && !matches!(t["status"]["state"].as_str(), Some("succeeded" | "failed"))
        });
        if let Some(task) = draining {
            writeln!(
                err,
                "warning: the running drain of {node} stops (task {})",
                cell(&task["id"])
            )?;
        }
    }
    Ok(())
}

/// 노드를 읽어 라벨과 spec은 그대로 두고 spec 필드 `field`만 바꿔 그 revision으로(`If-Match`) 다시 쓴다.
/// 읽은 뒤 status만 바뀌어도 revision이 달라지므로 `revision_mismatch`면 다시 한다. 노드 id를 돌려준다.
async fn put_node_spec(
    client: &Client,
    node: &str,
    field: &str,
    value: Value,
) -> anyhow::Result<String> {
    put_node(client, node, |current| {
        spec_update(current, field, value.clone())
    })
    .await
}

/// [`put_node_spec`]처럼 다시 쓰되 본문(라벨과 spec)을 `body`(읽은 노드 → 본문)로 만든다.
pub(crate) async fn put_node(
    client: &Client,
    node: &str,
    body: impl Fn(&Value) -> Value,
) -> anyhow::Result<String> {
    put_node_at(client, node, "", body).await
}

/// [`put_node`]와 같되 PUT에 쿼리 `query`(`?force=true` 같은)를 붙인다.
async fn put_node_at(
    client: &Client,
    node: &str,
    query: &str,
    body: impl Fn(&Value) -> Value,
) -> anyhow::Result<String> {
    let path = format!("/nodes/{}", seg(node));
    let mut retries = SpecRetries::default();
    loop {
        let current = client.get(&path).await?;
        let r = client
            .request(Method::PUT, &format!("{path}{query}"))
            .header(reqwest::header::IF_MATCH, cell(&current["revision"]))
            .json(&body(&current));
        match client.send(r).await {
            Err(e) => match retries.next(&e.to_string()) {
                Some(delay) => tokio::time::sleep(delay).await,
                None => return Err(e),
            },
            Ok(_) => return Ok(cell(&current["id"])),
        }
    }
}

/// `node label`의 본문: 읽은 노드의 spec은 그대로 두고 레이블에 `set`을 더하거나 바꾸고 `remove`의 키를 지운다.
fn node_labels_update(node: &Value, set: &[(String, String)], remove: &[String]) -> Value {
    let mut labels = node
        .get("labels")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (key, value) in set {
        labels.insert(key.clone(), json!(value));
    }
    for key in remove {
        labels.remove(key);
    }
    json!({ "labels": labels, "spec": node["spec"] })
}

/// `node roles`의 인자를 spec의 `roles` 값으로: `default`는 null(기본 역할), `none`은 빈 목록, `api`는 `["api"]`
fn roles_value(roles: &str) -> anyhow::Result<Value> {
    match roles {
        "default" => Ok(Value::Null),
        "none" => Ok(json!([])),
        "api" => Ok(json!(["api"])),
        other => bail!("unknown roles {other:?}: use api, none or default"),
    }
}

/// `node roles`: 노드의 `roles`만 바꾼다.
async fn node_roles(
    client: &Client,
    node: &str,
    roles: &str,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let value = roles_value(roles)?;
    put_node_spec(client, node, "roles", value).await?;
    writeln!(out, "node {node}: roles {roles}")?;
    Ok(())
}

/// `node drain`: 비우기 Task를 만든다(노드는 곧바로 유지보수가 된다). `wait`이면 끝날 때까지 기다리고,
/// 아니면 Task를 따라가는 방법을 알린다.
async fn node_drain(
    client: &Client,
    node: &str,
    wait: bool,
    force: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let query = if force { "?force=true" } else { "" };
    let task = client
        .post(&format!("/nodes/{}/drain{query}", seg(node)), &json!({}))
        .await?;
    if wait {
        client.wait_task_for(&task, DRAIN_WAIT).await?;
        writeln!(out, "node {node} drained")?;
    } else {
        let id = cell(&task["id"]);
        writeln!(
            out,
            "drain of {node} started (task {id}); follow it with `orbivisorctl task get {id}`"
        )?;
    }
    Ok(())
}

/// `node unfreeze`: 얼린 노드의 호스트 종료 표시를 지운다.
async fn node_unfreeze(
    client: &Client,
    node: &str,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    client
        .post(&format!("/nodes/{}/unfreeze", seg(node)), &json!({}))
        .await?;
    writeln!(
        out,
        "node {node}: shutdown mark cleared; HA moves its VMs to other nodes"
    )?;
    Ok(())
}

/// `overcommit` 하위 명령
#[derive(Subcommand)]
enum OvercommitCmd {
    /// 제안한 배수로 변경할 때의 영향(`POST /overcommit/preview`, 저장하지 않음): 노드별 할당 가능량 현재 → 제안, 즉시
    /// 초과하는 노드(실행 중인 VM은 그대로, 새로 시작하는 것만 차단), 더는 시작할 수 없는 꺼진 VM, HA N+1. 지정하지 않은 배수는
    /// 현재 값(한도가 비활성화되어 있으면 추천값 ×4.0·×1.0). `--node`를 지정하면 `--cpu`·`--memory`는 그 노드의 재정의다.
    Preview {
        /// 공유 CPU 스레드 하나에 할당할 vCPU 배수(1.0~16.0)
        #[arg(long)]
        cpu: Option<String>,
        /// 일반 메모리 대비 배수(0.5~1.5)
        #[arg(long)]
        memory: Option<String>,
        /// 이 노드의 재정의로 미리 보기한다(이름이나 id).
        #[arg(long)]
        node: Option<String>,
    },
}

/// `overcommit preview`의 노드 표 열
const OVERCOMMIT_PREVIEW_HEADERS: &[&str] = &["NODE", "VCPU", "MEMORY", "RATIO", "OVER"];

/// 한도 하나의 칸: `3/32`(켜기로 된 VM / 할당 가능), 메모리는 MiB 쌍
fn limit_cells(l: &Value) -> (String, String) {
    (
        format!(
            "{}/{}",
            cell(&l["vcpus_committed"]),
            cell(&l["vcpus_allocatable"])
        ),
        mib_pair_cell(&l["memory_committed_mib"], &l["memory_allocatable_mib"]),
    )
}

/// 한도의 배수 칸: `×4.0/×1.0`, 노드 덮어쓰기면 끝에 `*`
fn limit_ratio(l: &Value) -> String {
    format!(
        "{}/{}{}",
        ratio_text(l["cpu_pct"].as_u64().unwrap_or(0)),
        ratio_text(l["memory_pct"].as_u64().unwrap_or(0)),
        if l["source"] == "node" { "*" } else { "" }
    )
}

/// `overcommit preview`의 노드 행: 지금 → 제안(지금 한도가 없으면 `unlimited`)
fn overcommit_preview_row(n: &Value) -> Vec<String> {
    let (vcpu_after, mem_after) = limit_cells(&n["after"]);
    let (vcpu_before, mem_before) = if n["before"].is_object() {
        limit_cells(&n["before"])
    } else {
        ("unlimited".into(), "unlimited".into())
    };
    let over = |l: &Value| match (l["over_cpu"].as_bool(), l["over_memory"].as_bool()) {
        (Some(true), Some(true)) => "cpu,memory",
        (Some(true), _) => "cpu",
        (_, Some(true)) => "memory",
        _ => "-",
    };
    let ratio = if n["before"].is_object() {
        format!(
            "{} -> {}",
            limit_ratio(&n["before"]),
            limit_ratio(&n["after"])
        )
    } else {
        limit_ratio(&n["after"])
    };
    vec![
        cell(&n["node"]),
        format!("{vcpu_before} -> {vcpu_after}"),
        format!("{mem_before} -> {mem_after}"),
        ratio,
        over(&n["after"]).into(),
    ]
}

/// `overcommit preview`의 끝 줄들: 합, 바로 넘치는 노드, 켜지 못하게 되는 꺼진 VM, HA N+1
fn overcommit_preview_lines(p: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    let after = &p["totals_after"];
    let before = &p["totals_before"];
    let total = |t: &Value, key: &str| {
        if t.is_object() {
            cell(&t[key])
        } else {
            "unlimited".into()
        }
    };
    let total_mib = |t: &Value| {
        if t.is_object() {
            mib_cell(&t["memory_allocatable_mib"])
        } else {
            "unlimited".into()
        }
    };
    lines.push(format!(
        "allocatable vCPU {} -> {}, memory {} -> {}",
        total(before, "vcpus_allocatable"),
        total(after, "vcpus_allocatable"),
        total_mib(before),
        total_mib(after)
    ));
    let over: Vec<String> = p["over"]
        .as_array()
        .into_iter()
        .flatten()
        .map(cell)
        .collect();
    if over.is_empty() {
        lines.push("no node would be over its limit".into());
    } else {
        lines.push(format!(
            "over the limit at once: {} (running VMs keep running; new starts are refused)",
            over.join(", ")
        ));
    }
    for v in p["blocked_vms"].as_array().into_iter().flatten() {
        lines.push(format!(
            "could no longer start: {} ({})",
            cell(&v["name"]),
            cell(&v["reason"])
        ));
    }
    if let Some(n) = p["hidden_vms"].as_u64().filter(|n| *n > 0) {
        lines.push(format!("could no longer start: {n} VM(s) you cannot see"));
    }
    if p["ha_after"].is_string() {
        lines.push(format!(
            "HA N+1: {} -> {}",
            cell(&p["ha_before"]),
            cell(&p["ha_after"])
        ));
    }
    lines
}

/// `overcommit preview`
async fn overcommit_preview(
    client: &Client,
    cpu: Option<&str>,
    memory: Option<&str>,
    node: Option<&str>,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let mut ratios = json!({});
    if let Some(v) = cpu {
        ratios["cpu_pct"] = json!(overcommit_pct("--cpu", v)?);
    }
    if let Some(v) = memory {
        ratios["memory_pct"] = json!(overcommit_pct("--memory", v)?);
    }
    let body = match node {
        Some(node) => {
            let found = client.get(&format!("/nodes/{}", seg(node))).await?;
            let id = found["id"].as_str().context("node without id")?.to_string();
            json!({ "nodes": { id: ratios } })
        }
        None => ratios,
    };
    let p = client.post("/overcommit/preview", &body).await?;
    if json_out {
        print_json(out, &p)?;
        return Ok(());
    }
    let rows: Vec<_> = p["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(overcommit_preview_row)
        .collect();
    table(out, OVERCOMMIT_PREVIEW_HEADERS, &rows)?;
    for line in overcommit_preview_lines(&p) {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// `capacity`의 노드 한도 줄(계획 86): `svc01: vCPU allocated 3 / 32 (8 threads × 4.0, cluster); memory allocated
/// 12.0GiB / 16.0GiB (16.0GiB × 1.0, cluster)`, 넘치면 끝에 `— over (cpu)`. 한도가 없으면 None
fn capacity_limit_line(n: &Value) -> Option<String> {
    let l = &n["limits"];
    if !l.is_object() {
        return None;
    }
    let source = if l["source"] == "node" {
        "this node"
    } else {
        "cluster"
    };
    let ratio = |key: &str| {
        ratio_text(l[key].as_u64().unwrap_or(0))
            .trim_start_matches('×')
            .to_string()
    };
    let mut line = format!(
        "{}: vCPU allocated {} / {} ({} threads × {}, {source}); memory allocated {} / {} ({} × {}, {source})",
        cell(&n["node"]),
        cell(&l["vcpus_committed"]),
        cell(&l["vcpus_allocatable"]),
        cell(&l["shared_threads"]),
        ratio("cpu_pct"),
        mib_cell(&l["memory_committed_mib"]),
        mib_cell(&l["memory_allocatable_mib"]),
        mib_cell(&l["normal_memory_mib"]),
        ratio("memory_pct"),
    );
    let over: Vec<&str> = [("cpu", "over_cpu"), ("memory", "over_memory")]
        .into_iter()
        .filter(|(_, k)| l[*k].as_bool() == Some(true))
        .map(|(name, _)| name)
        .collect();
    if !over.is_empty() {
        line.push_str(&format!(" — over ({})", over.join(", ")));
    }
    Some(line)
}

/// `node overcommit`의 바꿀 값
struct NodeOvercommitChange {
    cpu: Option<String>,
    memory: Option<String>,
    reset: bool,
    acknowledge_memory_risk: bool,
}

/// 백분율을 "×4.0"·"×1.25"처럼
fn ratio_text(pct: u64) -> String {
    let (whole, frac) = (pct / 100, pct % 100);
    if frac.is_multiple_of(10) {
        format!("×{whole}.{}", frac / 10)
    } else {
        format!("×{whole}.{frac:02}")
    }
}

/// 설정 `overcommit`에서 노드 `id`의 실효 배수 한 줄: `CPU ×8.0 (this node), memory ×1.0 (cluster)`
fn node_overcommit_line(overcommit: &Value, id: &str) -> String {
    if !overcommit.is_object() {
        return "no overcommit limits (the cluster setting is off; `settings set overcommit=on`)"
            .to_string();
    }
    let own = &overcommit["nodes"][id];
    let part = |field: &str| match own[field].as_u64() {
        Some(p) => format!("{} (this node)", ratio_text(p)),
        None => format!(
            "{} (cluster)",
            ratio_text(overcommit[field].as_u64().unwrap_or(0))
        ),
    };
    format!("CPU {}, memory {}", part("cpu_pct"), part("memory_pct"))
}

/// `node overcommit`: 노드의 오버커밋 배수를 보이거나 이 노드만 덮어쓴다(설정 `overcommit.nodes.{id}` 병합).
async fn node_overcommit(
    client: &Client,
    node: &str,
    change: &NodeOvercommitChange,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let found = client.get(&format!("/nodes/{}", seg(node))).await?;
    let id = found["id"].as_str().context("node without id")?.to_string();
    let name = found["name"].as_str().unwrap_or(node).to_string();
    let settings = if change.cpu.is_none() && change.memory.is_none() && !change.reset {
        client.get("/settings").await?
    } else {
        let entry = if change.reset {
            Value::Null
        } else {
            let mut e = json!({});
            if let Some(v) = &change.cpu {
                e["cpu_pct"] = json!(overcommit_pct("--cpu", v)?);
            }
            if let Some(v) = &change.memory {
                e["memory_pct"] = json!(overcommit_pct("--memory", v)?);
            }
            e
        };
        let mut body = json!({ "overcommit": { "nodes": { id.clone(): entry } } });
        if change.acknowledge_memory_risk {
            body["acknowledge_memory_risk"] = json!(true);
        }
        client.patch("/settings", &body).await?
    };
    let overcommit = &settings["spec"]["overcommit"];
    if json_out {
        print_json(out, overcommit)?;
        return Ok(());
    }
    writeln!(
        out,
        "node {name}: {}",
        node_overcommit_line(overcommit, &id)
    )?;
    Ok(())
}

/// `node forget-ports`: 노드가 기억하는 포트를 잊는다.
async fn node_forget_ports(
    client: &Client,
    node: &str,
    ports: &[String],
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    client
        .post(
            &format!("/nodes/{}/forget-ports", seg(node)),
            &json!({ "ports": ports }),
        )
        .await?;
    writeln!(out, "node {node}: forgot {}", ports.join(", "))?;
    Ok(())
}

/// `node upgrade`: 업그레이드 Task를 만든다. `wait`이면 끝날 때까지 기다리고, 아니면 Task를 따라가는
/// 방법을 알린다.
async fn node_upgrade(
    client: &Client,
    node: &str,
    wait: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let task = client
        .post(&format!("/nodes/{}/upgrade", seg(node)), &json!({}))
        .await?;
    if wait {
        client.wait_task_for(&task, UPGRADE_WAIT).await?;
        writeln!(out, "node {node} upgraded")?;
    } else {
        let id = cell(&task["id"]);
        writeln!(
            out,
            "upgrade of {node} started (task {id}); follow it with `orbivisorctl task get {id}`"
        )?;
    }
    Ok(())
}

/// `node updates`의 패키지 표 열
const UPDATE_HEADERS: &[&str] = &["PACKAGE", "CURRENT", "CANDIDATE"];

/// `node updates`: `--refresh`면 다시 확인 Task를 기다린 뒤, 노드의 `status.updates`를 보인다. 확인 시각,
/// 오류, 패키지 표(새로 설치할 패키지는 CURRENT가 `-`), 잘렸는지. `-o json`이면 `status.updates` 그대로.
async fn node_updates(
    client: &Client,
    node: &str,
    refresh: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    if refresh {
        let task = client
            .post(&format!("/nodes/{}/updates/refresh", seg(node)), &json!({}))
            .await?;
        client.wait_task(&task).await?;
    }
    let found = client.get(&format!("/nodes/{}", seg(node))).await?;
    let updates = &found["status"]["updates"];
    if json_out {
        return Ok(print_json(out, updates)?);
    }
    if !updates.is_object() {
        bail!("node {node} does not check for updates");
    }
    let checked = updates["checked_at"]
        .as_i64()
        .map_or_else(|| "never".to_string(), unix_time);
    writeln!(out, "checked: {checked}")?;
    if let Some(error) = updates["error"].as_str() {
        writeln!(out, "error: {error}")?;
    }
    let packages = updates["packages"].as_array().cloned().unwrap_or_default();
    if packages.is_empty() {
        if updates["checked_at"].is_u64() && updates["error"].is_null() {
            writeln!(out, "no updates available")?;
        }
        return Ok(());
    }
    let rows: Vec<_> = packages
        .iter()
        .map(|p| vec![cell(&p["name"]), cell(&p["current"]), cell(&p["candidate"])])
        .collect();
    table(out, UPDATE_HEADERS, &rows)?;
    if updates["truncated"] == true {
        writeln!(out, "(only the first {} packages are shown)", rows.len())?;
    }
    Ok(())
}

#[derive(Subcommand)]
enum PoolCmd {
    List(FolderFilter),
    Get {
        pool: String,
    },
    /// 파일 풀의 가져오기 폴더(`<루트>/import/`)에 있는 파일(계획 97). `volume import NAME --pool P --pool-file POOL/FILE`로
    /// 가져온다.
    ImportFiles {
        pool: String,
    },
    /// 로컬 디렉터리 풀, NFS 풀, LVM-thin 풀, ZFS 풀, Ceph RBD 풀, 공유 LVM 풀을 생성한다.
    Create(Box<PoolCreate>),
    /// 디렉터리 풀을 공유 스토리지로 표시하거나 노드 로컬로 되돌린다. 백업을 저장하는 풀로 표시하거나 해제한다.
    Set(PoolSet),
    Delete {
        pool: String,
    },
    /// 풀 사용량 기록 요약(`pool_used`·`pool_total`, 기본 지난 1시간). `-o json`은 응답 그대로다.
    Stats {
        pool: String,
        #[command(flatten)]
        range: RangeArgs,
    },
}

/// iSCSI CHAP 자격 증명(계획 91). 비밀은 인자로 받지 않는다 — 파일이나 표준 입력 한 줄.
#[derive(Args, Default)]
pub(crate) struct ChapArgs {
    /// iSCSI CHAP 사용자 이름(공유 LVM 풀의 iSCSI 타깃). 모든 노드가 같은 자격 증명으로 로그인한다.
    #[arg(long)]
    chap_user: Option<String>,
    /// CHAP 비밀(12~255자, 출력 가능한 ASCII)이 저장된 파일(끝의 줄바꿈은 제거한다)
    #[arg(
        long,
        value_name = "FILE",
        requires = "chap_user",
        conflicts_with = "chap_secret_stdin"
    )]
    chap_secret_file: Option<PathBuf>,
    /// CHAP 비밀을 표준 입력 한 줄로 받는다.
    #[arg(long, requires = "chap_user")]
    chap_secret_stdin: bool,
    /// 상호 CHAP: 타깃이 노드에 자신을 인증하는 사용자 이름(가짜 타깃을 차단한다 — 권장)
    #[arg(long, requires = "chap_user")]
    mutual_chap_user: Option<String>,
    /// 상호 CHAP 비밀이 저장된 파일(단방향 비밀과 달라야 한다)
    #[arg(long, value_name = "FILE", requires = "mutual_chap_user")]
    mutual_chap_secret_file: Option<PathBuf>,
}

/// `--chap-…`의 `chap` 본문(`{user, secret, mutual?}`). 사용자가 없으면 없다. 비밀은 파일이나 `input`(표준 입력) 한 줄.
pub(crate) fn chap_body(
    args: &ChapArgs,
    input: &mut dyn std::io::BufRead,
) -> anyhow::Result<Option<Value>> {
    let Some(user) = &args.chap_user else {
        return Ok(None);
    };
    let secret = match (&args.chap_secret_file, args.chap_secret_stdin) {
        (Some(file), _) => read_password(Some(file), "")?,
        (None, true) => {
            let mut line = String::new();
            input
                .read_line(&mut line)
                .context("cannot read the chap secret from standard input")?;
            line.trim_end_matches(['\r', '\n']).to_string()
        }
        (None, false) => {
            anyhow::bail!("--chap-user needs --chap-secret-file or --chap-secret-stdin")
        }
    };
    let mut chap = json!({ "user": user, "secret": secret });
    if let Some(mutual) = &args.mutual_chap_user {
        let Some(file) = &args.mutual_chap_secret_file else {
            anyhow::bail!("--mutual-chap-user needs --mutual-chap-secret-file");
        };
        chap["mutual"] = json!({ "user": mutual, "secret": read_password(Some(file), "")? });
    }
    Ok(Some(chap))
}

#[derive(Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args(["shared", "no_shared", "backups", "backup_lock_days", "chap_user", "no_chap", "iscsi_extra_portal", "no_iscsi_extra_portals", "nvme_portal", "nvme_key_file", "no_nvme_auth", "wipe_on_delete"])))]
struct PoolSet {
    pool: String,
    /// 모든 노드가 이 경로에서 같은 파일을 보는 공유 스토리지다.
    #[arg(long, conflicts_with = "no_shared")]
    shared: bool,
    /// 노드 로컬 풀로 되돌린다. 볼륨은 생성한 노드에 있는 것으로 돌아간다(그 볼륨을 다른 노드에서
    /// 사용하는 VM이나 마이그레이션 중인 VM이 있으면 거부한다).
    #[arg(long)]
    no_shared: bool,
    /// VM 백업을 저장하는 풀로 표시한다(true, 디렉터리·NFS 풀만)거나 해제한다(false, 백업이 남아 있으면 거부한다).
    #[arg(long, value_name = "true|false")]
    backups: Option<bool>,
    /// 백업 잠금 정책(계획 78, 백업 풀만): 이 풀의 백업은 생성 후 이 일수(1~3650) 동안 누구도 삭제할 수 없다. 늘리기·활성화만
    /// 된다 — 줄이면 서버가 거부한다(409 `lock_policy_decrease`). 활성화하거나 늘리면 되돌릴 수 없으므로 `--confirm <풀 이름>`이
    /// 있어야 한다.
    #[arg(long, value_name = "N")]
    backup_lock_days: Option<u32>,
    /// `--backup-lock-days`로 정책을 활성화하거나 늘릴 때의 확인: 풀 이름
    #[arg(long, value_name = "NAME", requires = "backup_lock_days")]
    confirm: Option<String>,
    /// iSCSI CHAP 자격 증명 전체를 교체한다(계획 91 — 노드는 기록을 변경하지만 기존 세션은 끊지 않는다: 다음 재로그인부터).
    #[command(flatten)]
    chap: ChapArgs,
    /// iSCSI CHAP을 비활성화한다(세션은 끊지 않는다).
    #[arg(long, conflicts_with = "chap_user")]
    no_chap: bool,
    /// 추가로 로그인할 iSCSI 포털(다중 경로, 여러 번 — 목록 전체). 목록에서 제거한 포털의 세션은 끊지 않는다.
    #[arg(
        long,
        value_name = "HOST[:PORT]",
        conflicts_with = "no_iscsi_extra_portals"
    )]
    iscsi_extra_portal: Vec<String>,
    /// 추가 iSCSI 포털을 모두 제거한다.
    #[arg(long)]
    no_iscsi_extra_portals: bool,
    /// 연결할 NVMe/TCP 포털(여러 번 — 목록 전체, 계획 181). 목록에서 제거한 포털의 연결은 끊지 않는다.
    #[arg(long, value_name = "HOST[:PORT]")]
    nvme_portal: Vec<String>,
    /// NVMe DH-HMAC-CHAP 키 전체를 교체한다(기존 연결은 끊지 않는다: 다음에 다시 연결할 때부터).
    #[command(flatten)]
    nvme_auth: crate::san::NvmeAuthArgs,
    /// NVMe 인증을 비활성화한다(연결은 끊지 않는다).
    #[arg(long, conflicts_with = "nvme_key_file")]
    no_nvme_auth: bool,
    /// 볼륨을 삭제할 때 남은 데이터를 삭제하는 방법(계획 127-5): none(삭제하지 않음), zero(0으로 덮어쓰기), discard(블록 반환)
    #[arg(long, value_enum, value_name = "MODE")]
    wipe_on_delete: Option<WipeOnDelete>,
}

/// `--wipe-on-delete`의 값(API `wipe_on_delete`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum WipeOnDelete {
    None,
    Zero,
    Discard,
}

impl WipeOnDelete {
    fn as_str(self) -> &'static str {
        match self {
            WipeOnDelete::None => "none",
            WipeOnDelete::Zero => "zero",
            WipeOnDelete::Discard => "discard",
        }
    }
}

/// `pool set`의 요청 본문(`PATCH /storage-pools/{key}`). 주지 않은 값은 보내지 않는다. CHAP 자격(비밀을 읽어야 함)은
/// [`chap_body`]가 따로 넣는다.
fn pool_set_body(set: &PoolSet) -> Value {
    let mut body = json!({});
    if set.no_chap {
        body["iscsi_chap"] = Value::Null;
    }
    if !set.iscsi_extra_portal.is_empty() || set.no_iscsi_extra_portals {
        body["iscsi_portals"] = json!(set.iscsi_extra_portal);
    }
    if set.no_nvme_auth {
        body["nvme_auth"] = Value::Null;
    }
    if !set.nvme_portal.is_empty() {
        body["nvme_portals"] = json!(set.nvme_portal);
    }
    if set.shared || set.no_shared {
        body["shared"] = json!(set.shared);
    }
    if let Some(backups) = set.backups {
        body["backups"] = json!(backups);
    }
    if let Some(days) = set.backup_lock_days {
        body["backup_lock_days"] = json!(days);
    }
    if let Some(mode) = set.wipe_on_delete {
        body["wipe_on_delete"] = json!(mode.as_str());
    }
    body
}

/// `pool set`이 바꾼 것: `shared, backups on`
fn pool_set_summary(set: &PoolSet) -> String {
    let mut parts = Vec::new();
    if set.shared {
        parts.push("shared");
    } else if set.no_shared {
        parts.push("node-local");
    }
    match set.backups {
        Some(true) => parts.push("backups on"),
        Some(false) => parts.push("backups off"),
        None => {}
    }
    let lock = set
        .backup_lock_days
        .map(|d| format!("backups locked for {d} days"));
    parts.extend(lock.as_deref());
    if set.chap.chap_user.is_some() {
        parts.push("chap set");
    } else if set.no_chap {
        parts.push("chap off");
    }
    let portals = (!set.iscsi_extra_portal.is_empty() || set.no_iscsi_extra_portals).then(|| {
        if set.iscsi_extra_portal.is_empty() {
            "no extra iscsi portals".to_string()
        } else {
            format!("extra iscsi portals {}", set.iscsi_extra_portal.join(" "))
        }
    });
    parts.extend(portals.as_deref());
    if set.nvme_auth.nvme_key_file.is_some() {
        parts.push("nvme key set");
    } else if set.no_nvme_auth {
        parts.push("nvme authentication off");
    }
    let nvme = (!set.nvme_portal.is_empty())
        .then(|| format!("nvme portals {}", set.nvme_portal.join(" ")));
    parts.extend(nvme.as_deref());
    let wipe = set
        .wipe_on_delete
        .map(|m| format!("wipe on delete {}", m.as_str()));
    parts.extend(wipe.as_deref());
    parts.join(", ")
}

#[derive(Args)]
#[command(group(ArgGroup::new("kind").required(true).args(["path", "nfs", "lvm_thin", "zfs", "rbd", "lvm_shared", "cephfs"])))]
struct PoolCreate {
    name: String,
    /// 풀 디렉터리(절대 경로)
    #[arg(long, conflicts_with = "nfs")]
    path: Option<PathBuf>,
    /// NFS export `SERVER:/EXPORT`(IPv6는 `[ADDR]:/EXPORT`). 노드마다 마운트하는 공유 풀이다.
    #[arg(long, value_parser = parse_nfs)]
    nfs: Option<NfsSource>,
    /// `mount -o`에 전달할 쉼표 목록(예: hard,timeo=600)
    #[arg(long, requires = "nfs", conflicts_with = "path")]
    nfs_options: Option<String>,
    /// 관리자가 준비한 VG와 thin pool `VG/THINPOOL`. 노드 로컬 풀이고 볼륨은 raw만 저장한다.
    #[arg(long, value_parser = parse_lvm_thin, conflicts_with_all = ["path", "nfs", "nfs_options", "shared"])]
    lvm_thin: Option<LvmThinSource>,
    /// 관리자가 준비한 ZFS 데이터셋 `POOL/DATASET`. 노드 로컬 풀이고 볼륨은 raw zvol만 저장한다.
    #[arg(long, conflicts_with_all = ["path", "nfs", "nfs_options", "lvm_thin", "shared"])]
    zfs: Option<String>,
    /// 관리자가 준비한 Ceph 풀과 RBD 네임스페이스 `POOL[/NAMESPACE]`. 항상 공유 풀이고 볼륨은 raw
    /// 이미지만 저장한다.
    #[arg(long, value_parser = parse_rbd, conflicts_with_all = ["path", "nfs", "nfs_options", "lvm_thin", "zfs", "shared"])]
    rbd: Option<RbdSource>,
    /// RBD 풀에 사용할 Ceph 클라이언트 id(`client.` 없이). 생략하면 admin.
    #[arg(long, requires = "rbd", conflicts_with_all = ["path", "nfs", "lvm_thin", "zfs", "cephfs"])]
    rbd_user: Option<String>,
    /// RBD 풀에 사용할 ceph.conf 절대 경로. 생략하면 Ceph 기본(/etc/ceph/ceph.conf).
    #[arg(long, requires = "rbd", conflicts_with_all = ["path", "nfs", "lvm_thin", "zfs", "cephfs"])]
    rbd_conf: Option<String>,
    /// CephFS 파일 시스템과 풀로 사용할 디렉터리 `FS[:/PATH]`. 노드마다 마운트하는 공유 풀이다.
    #[arg(long, value_parser = parse_cephfs, value_name = "FS[:/PATH]", conflicts_with_all = ["path", "nfs", "nfs_options", "lvm_thin", "zfs", "rbd", "lvm_shared", "shared"])]
    cephfs: Option<CephfsSource>,
    /// CephFS 풀에 사용할 Ceph 클라이언트 id(`client.` 없이). 생략하면 admin.
    #[arg(long, requires = "cephfs", conflicts_with_all = ["path", "nfs", "lvm_thin", "zfs", "rbd", "lvm_shared"])]
    cephfs_user: Option<String>,
    /// CephFS 풀에 사용할 ceph.conf 절대 경로. 생략하면 Ceph 기본(/etc/ceph/ceph.conf). 키는 같은 디렉터리의
    /// `ceph.client.USER.secret`이 있으면 거기서, 없으면 키링에서 읽는다.
    #[arg(long, requires = "cephfs", conflicts_with_all = ["path", "nfs", "lvm_thin", "zfs", "rbd", "lvm_shared"])]
    cephfs_conf: Option<String>,
    /// 관리자가 준비한 공유 VG(lvmlockd). 항상 공유 풀이고 볼륨은 raw thick LV만 저장한다.
    #[arg(long, conflicts_with_all = ["path", "nfs", "nfs_options", "lvm_thin", "zfs", "rbd", "rbd_user", "rbd_conf", "shared"])]
    lvm_shared: Option<String>,
    /// 공유 VG가 있는 iSCSI 타깃의 포털 `HOST[:PORT]`(IPv6는 `[ADDR][:PORT]`). 노드가 로그인한다.
    #[arg(long, requires_all = ["lvm_shared", "iscsi_target"], conflicts_with_all = ["path", "nfs", "lvm_thin", "zfs", "rbd"])]
    iscsi_portal: Option<String>,
    /// 공유 VG가 있는 iSCSI 타깃 이름(IQN)
    #[arg(long, requires_all = ["lvm_shared", "iscsi_portal"], conflicts_with_all = ["path", "nfs", "lvm_thin", "zfs", "rbd"])]
    iscsi_target: Option<String>,
    /// 추가로 로그인할 iSCSI 포털(다중 경로, 여러 번 — 최대 7). 노드는 포털마다 세션을 열고, 세션이 2개 이상이면 VG가
    /// multipath 장치 위에 있어야 준비된다.
    #[arg(long, value_name = "HOST[:PORT]", requires = "iscsi_portal")]
    iscsi_extra_portal: Vec<String>,
    /// iSCSI CHAP 자격 증명(계획 91, `--iscsi-portal`과 함께)
    #[command(flatten)]
    chap: ChapArgs,
    /// 공유 VG가 있는 NVMe/TCP 서브시스템(계획 181, `--lvm-shared`와 함께). iSCSI와 함께 사용할 수 없다.
    #[command(flatten)]
    nvme: crate::san::NvmeArgs,
    /// `--path`가 모든 노드가 같은 데이터를 보는 공유 스토리지(외부에서 마운트한 공유 디렉터리)다.
    /// NFS·CephFS·RBD·공유 LVM 풀은 항상 공유다.
    #[arg(long, requires = "path", conflicts_with = "nfs")]
    shared: bool,
    /// 이 풀을 사용할 수 있는 노드 id. 생략하면 모든 노드.
    #[arg(long = "node")]
    nodes: Vec<String>,
    /// VM 백업을 저장하는 풀로 표시한다. 디렉터리·NFS·CephFS 풀만 된다.
    #[arg(long, conflicts_with_all = ["lvm_thin", "zfs", "rbd", "lvm_shared"])]
    backups: bool,
    /// 백업 잠금 정책(계획 78): 이 풀의 백업은 생성 후 이 일수(1~3650) 동안 누구도 삭제할 수 없다. 이후에는 늘리기만 된다.
    #[arg(long, value_name = "N", requires = "backups")]
    backup_lock_days: Option<u32>,
    /// 추가할 폴더(경로 `/teamA/prod`나 id). 없으면 트리의 최상위다(루트에 생성할 권한이 없으면 400 `folder_required`).
    #[arg(long)]
    folder: Option<String>,
    /// 볼륨을 삭제할 때 남은 데이터를 삭제하는 방법(계획 127-5): none(기본), zero(0으로 덮어쓰기), discard(블록 반환)
    #[arg(long, value_enum, value_name = "MODE")]
    wipe_on_delete: Option<WipeOnDelete>,
}

/// `pool create`의 요청 본문. NFS·CephFS·RBD·공유 LVM 풀의 `shared`는 적지 않는다(서버가 늘 공유로 둔다). CHAP 자격(비밀을 읽어야
/// 함)은 [`chap_body`]가 따로 넣는다.
fn pool_create_body(args: PoolCreate) -> Value {
    let PoolCreate {
        name,
        path,
        nfs,
        nfs_options,
        lvm_thin,
        zfs,
        rbd,
        rbd_user,
        rbd_conf,
        cephfs,
        cephfs_user,
        cephfs_conf,
        lvm_shared,
        iscsi_portal,
        iscsi_target,
        iscsi_extra_portal,
        chap: _,
        nvme: _,
        shared,
        nodes,
        backups,
        backup_lock_days,
        folder: _,
        wipe_on_delete,
    } = args;
    let backend = match (nfs, lvm_thin, zfs, rbd, lvm_shared) {
        (Some(n), _, _, _, _) => json!({
            "kind": "nfs", "server": n.server, "export": n.export, "options": nfs_options
        }),
        (None, Some(l), _, _, _) => {
            json!({ "kind": "lvm-thin", "vg": l.vg, "thinpool": l.thinpool })
        }
        (None, None, Some(dataset), _, _) => json!({ "kind": "zfs", "dataset": dataset }),
        (None, None, None, Some(r), _) => json!({
            "kind": "rbd", "pool": r.pool, "namespace": r.namespace,
            "user": rbd_user, "conf": rbd_conf
        }),
        (None, None, None, None, Some(vg)) => {
            // 포털과 타깃은 clap이 함께 받게 한다.
            let iscsi = iscsi_portal.zip(iscsi_target).map(|(portal, target)| {
                let mut iscsi = json!({ "portal": portal, "target": target });
                if !iscsi_extra_portal.is_empty() {
                    iscsi["portals"] = json!(iscsi_extra_portal);
                }
                iscsi
            });
            json!({ "kind": "lvm-shared", "vg": vg, "iscsi": iscsi })
        }
        (None, None, None, None, None) => match cephfs {
            Some(c) => json!({
                "kind": "cephfs", "fs": c.fs, "path": c.path,
                "user": cephfs_user, "conf": cephfs_conf
            }),
            None => json!({ "kind": "dir", "path": path }),
        },
    };
    let mut spec = json!({ "backend": backend, "nodes": nodes });
    if shared {
        spec["shared"] = json!(true);
    }
    if backups {
        spec["backups"] = json!(true);
    }
    if let Some(days) = backup_lock_days {
        spec["backup_lock_days"] = json!(days);
    }
    if let Some(mode) = wipe_on_delete.filter(|m| *m != WipeOnDelete::None) {
        spec["wipe_on_delete"] = json!(mode.as_str());
    }
    json!({ "name": name, "spec": spec })
}

/// `--nfs`로 받은 NFS 서버와 내보내기 경로
#[derive(Debug, Clone, PartialEq, Eq)]
struct NfsSource {
    server: String,
    export: String,
}

/// `nas:/srv/vm`, `[fd00::1]:/srv/vm`처럼 쓴다. 서버 이름의 나머지 검사는 API가 한다.
fn parse_nfs(s: &str) -> Result<NfsSource, String> {
    let split = match s.strip_prefix('[') {
        Some(rest) => rest.split_once("]:"),
        None => s.split_once(':'),
    };
    match split {
        Some((server, export)) if !server.is_empty() && export.starts_with('/') => Ok(NfsSource {
            server: server.into(),
            export: export.into(),
        }),
        _ => Err(format!(
            "invalid nfs source {s:?}: use SERVER:/EXPORT ([ADDR]:/EXPORT for IPv6)"
        )),
    }
}

/// `--lvm-thin`으로 받은 VG와 thin pool 이름
#[derive(Debug, Clone, PartialEq, Eq)]
struct LvmThinSource {
    vg: String,
    thinpool: String,
}

/// `vg0/tp`처럼 쓴다. 이름 규칙의 나머지 검사는 API가 한다.
fn parse_lvm_thin(s: &str) -> Result<LvmThinSource, String> {
    match s.split_once('/') {
        Some((vg, thinpool))
            if !vg.is_empty() && !thinpool.is_empty() && !thinpool.contains('/') =>
        {
            Ok(LvmThinSource {
                vg: vg.into(),
                thinpool: thinpool.into(),
            })
        }
        _ => Err(format!("invalid lvm-thin pool {s:?}: use VG/THINPOOL")),
    }
}

/// `--rbd`로 받은 Ceph 풀과 RBD 네임스페이스
#[derive(Debug, Clone, PartialEq, Eq)]
struct RbdSource {
    pool: String,
    namespace: Option<String>,
}

/// `rbd`, `rbd/opl`처럼 쓴다. 이름 규칙의 나머지 검사는 API가 한다.
fn parse_rbd(s: &str) -> Result<RbdSource, String> {
    let (pool, namespace) = match s.split_once('/') {
        Some((pool, namespace)) => (pool, Some(namespace)),
        None => (s, None),
    };
    let bad = |n: &str| n.is_empty() || n.contains('/');
    if bad(pool) || namespace.is_some_and(bad) {
        return Err(format!(
            "invalid rbd pool {s:?}: use POOL or POOL/NAMESPACE"
        ));
    }
    Ok(RbdSource {
        pool: pool.into(),
        namespace: namespace.map(Into::into),
    })
}

/// `--cephfs`로 받은 파일 시스템 이름과 그 안의 디렉터리
#[derive(Debug, Clone, PartialEq, Eq)]
struct CephfsSource {
    fs: String,
    path: Option<String>,
}

/// `files`, `files:/vms`처럼 쓴다. 이름 규칙의 나머지 검사는 API가 한다.
fn parse_cephfs(s: &str) -> Result<CephfsSource, String> {
    let (fs, path) = match s.split_once(':') {
        Some((fs, path)) => (fs, Some(path)),
        None => (s, None),
    };
    if fs.is_empty() || path.is_some_and(|p| !p.starts_with('/')) {
        return Err(format!("invalid cephfs source {s:?}: use FS or FS:/PATH"));
    }
    Ok(CephfsSource {
        fs: fs.into(),
        path: path.map(Into::into),
    })
}

#[derive(Subcommand)]
enum NetworkCmd {
    List(FolderFilter),
    Get {
        network: String,
    },
    /// 네트워크를 생성한다: 영역 내부에(`--zone`, 계획 107) 또는 기반 네트워크를 직접 지정(`--bridge`·`--vxlan`·`--sdn`).
    Create(NetworkCreate),
    Delete {
        network: String,
    },
    /// 네트워크의 서브넷(SDN, 계획 107부터 브리지·VXLAN도)
    Subnet {
        #[command(subcommand)]
        cmd: SubnetCmd,
    },
    /// 서브넷이 있는 네트워크의 주소(서브넷 사용량, NIC별 주소와 SDN이면 OVN 포트 상태)
    Ips(NetworkIps),
    /// 단순 네트워크(브리지·VLAN·VXLAN)의 VM NIC를 SDN 네트워크로 전환한다(계획 67): 계획을 표시하고 시작한다.
    Migrate(crate::migration::MigrateArgs),
    /// 단순 → SDN 네트워크 마이그레이션(목록·상태·시작·일시 중지·재개·완료·롤백·삭제)
    Migration {
        #[command(subcommand)]
        cmd: crate::migration::MigrationCmd,
    },
    /// 노드 간 암호화(계획 182): 노드 사이의 VM 네트워크 터널을 WireGuard로 암호화
    Encryption {
        #[command(subcommand)]
        cmd: crate::wire::WireCmd,
    },
    /// 포트 미러링(계획 183): VM NIC의 패킷을 센서 VM이나 외부 수집기로 복사
    Mirror {
        #[command(subcommand)]
        cmd: crate::port_mirror::MirrorCmd,
    },
    /// 네트워크·라우터·로드 밸런서·유동 IP·VM의 연결을 트리로 표시한다(읽을 수 있는 것만).
    Topology {
        /// 이 네트워크 폴더(경로나 id)와 그 아래만
        #[arg(long)]
        folder: Option<String>,
    },
}

#[derive(Args)]
#[command(group(ArgGroup::new("kind").required(true).args(["zone", "bridge", "vxlan", "sdn"])))]
struct NetworkCreate {
    name: String,
    /// 네트워크 영역(`zone list`, 계획 107). 서버가 영역의 기반 네트워크와 `--tag`로 변환한다.
    #[arg(long, conflicts_with_all = ["vlan", "provider"])]
    zone: Option<String>,
    /// 영역 내부의 태그: 브리지·물리 네트워크 영역은 VLAN(없으면 태그 없음), VXLAN 영역은 VNI(없으면 영역 범위의 미사용 VNI)
    #[arg(long, requires = "zone", conflicts_with_all = ["bridge", "vxlan", "sdn"])]
    tag: Option<u32>,
    /// 브리지 이름(예: vmbr0). 이 네트워크를 사용하는 VM은 이 브리지가 있는 노드에서만 실행된다.
    #[arg(long)]
    bridge: Option<String>,
    /// VLAN 태그(1-4094). 브리지가 VLAN-aware(vlan_filtering 1)여야 한다.
    #[arg(long, conflicts_with = "vxlan")]
    vlan: Option<u16>,
    /// VXLAN 네트워크 식별자(VNI, 1-16777215). orbivisord가 모든 노드에 브리지 oplv<VNI>를 생성한다.
    #[arg(long, value_name = "VNI")]
    vxlan: Option<u32>,
    /// SDN(OVN) 네트워크: OVN 논리 스위치(Geneve). `sdn init`으로 OVN을 구성한 뒤 생성한다.
    #[arg(long, conflicts_with = "vlan")]
    sdn: bool,
    /// 서브넷 `CIDR[,dhcp|static][,gw=IP][,dns=IP+IP][,pool=A-B+C-D][,floating=A-B+C-D]
    /// [,ipv6-mode=slaac|dhcpv6-stateful|dhcpv6-stateless]`(IPv4·IPv6 하나씩까지). NIC는 서브넷에서 주소를 할당받는다(SDN은 OVN
    /// DHCP, 브리지·VXLAN은 내장 DHCP(`dhcp`) 또는 cloud-init 고정 주소(`static`) — IPv6는 고정만). `ipv6-mode`가 있으면
    /// 라우터의 RA·DHCPv6, `floating`은 공급자 네트워크의 라우터 외부 주소·유동 IP 풀이다.
    #[arg(long = "subnet", value_name = "CIDR[,OPTION...]", value_parser = crate::sdn::parse_subnet)]
    subnets: Vec<orbivisor_types::network::Subnet>,
    /// 공급자(외부) SDN 네트워크: 노드의 물리 네트워크 PHYSNET(`node sdn --physnet`)에 연결된다. `:VLAN`이 없으면 태그 없음(flat).
    /// admin만 생성한다. 서브넷의 DHCP는 기본 비활성화, MTU는 기본 1500.
    #[arg(long, value_name = "PHYSNET[:VLAN]", requires = "sdn", value_parser = parse_provider)]
    provider: Option<Value>,
    /// VXLAN·SDN 네트워크의 MTU(1280-9000, 기본 영역 MTU, 없으면 VXLAN 1450·SDN 1442·공급자 1500)
    #[arg(long, conflicts_with = "bridge")]
    mtu: Option<u16>,
    /// 추가할 폴더(경로 `/teamA/prod`나 id). 없으면 트리의 최상위다(루트에 생성할 권한이 없으면 400 `folder_required`).
    #[arg(long)]
    folder: Option<String>,
}

/// `--provider PHYSNET[:VLAN]`의 `SdnNet.provider`(검증은 서버가 한다)
fn parse_provider(s: &str) -> Result<Value, String> {
    match s.split_once(':') {
        None => Ok(json!({ "physnet": s })),
        Some((physnet, vlan)) => {
            let vlan: u16 = vlan
                .parse()
                .map_err(|_| format!("invalid VLAN {vlan:?} in {s:?}; use PHYSNET[:VLAN]"))?;
            Ok(json!({ "physnet": physnet, "vlan": vlan }))
        }
    }
}

/// `network create`의 요청 본문(`POST /networks`). 주지 않은 값은 보내지 않는다.
fn network_create_body(c: &NetworkCreate) -> Value {
    let mut spec = serde_json::Map::new();
    let mut body = json!({ "name": c.name });
    if let Some(zone) = &c.zone {
        body["zone"] = json!(zone);
        if let Some(tag) = c.tag {
            body["tag"] = json!(tag);
        }
    }
    if let Some(bridge) = &c.bridge {
        spec.insert("bridge".into(), json!(bridge));
    }
    if let Some(vlan) = c.vlan {
        spec.insert("vlan".into(), json!(vlan));
    }
    if let Some(vni) = c.vxlan {
        spec.insert("vxlan".into(), json!({ "vni": vni }));
    }
    if c.sdn {
        let mut sdn = json!({});
        if let Some(p) = &c.provider {
            sdn["provider"] = p.clone();
        }
        spec.insert("sdn".into(), sdn);
    }
    if !c.subnets.is_empty() {
        spec.insert("subnets".into(), json!(c.subnets));
    }
    if let Some(mtu) = c.mtu {
        spec.insert("mtu".into(), json!(mtu));
    }
    body["spec"] = Value::Object(spec);
    body
}

#[derive(Subcommand)]
enum SecurityGroupCmd {
    List,
    Get {
        group: String,
    },
    /// 보안 그룹을 생성한다. 규칙은 지정한 순서대로 검사해 처음 일치하는 것을 적용한다. 일치하는 규칙이 없으면
    /// 인바운드는 차단하고 아웃바운드는 허용한다.
    Create {
        name: String,
        #[arg(long)]
        description: Option<String>,
        /// 규칙 `in|out accept|drop [tcp|udp|icmp|icmpv6] [PORTS] [CIDR|@GROUP]`
        /// (예: "in accept tcp 22 10.0.0.0/8", "in accept tcp 5432 @app" — 그룹 app을 적용한 SDN NIC의 주소).
        /// 여러 번 지정할 수 있다.
        #[arg(long = "rule", value_name = "RULE", value_parser = parse_rule)]
        rules: Vec<Value>,
        /// `audit`이면 차단 대상을 기록하고 통과시킨다(기록 전용 — 계획 89). 생략하면 집행.
        #[arg(long, value_parser = ["enforce", "audit"])]
        mode: Option<String>,
        /// 추가할 공간이나 네트워크 폴더(`/team-a`, 계획 102). 생략하면 루트(모든 공간 구성원이 사용하는 공용 그룹)
        #[arg(long)]
        folder: Option<String>,
    },
    /// 보안 그룹을 삭제한다. 그룹을 사용하는 VM NIC가 없어야 한다.
    Delete {
        group: String,
    },
    /// 규칙을 추가하거나 제거한다. 그룹을 사용하는 노드가 즉시 적용한다.
    Rule {
        #[command(subcommand)]
        cmd: RuleCmd,
    },
    /// 규칙별 허용·차단·차단 예상 수와 마지막 적중(관측 NIC에서만 집계 — 계획 89). 0인 규칙은 삭제 후보다.
    Hits {
        group: String,
        /// 이 시각부터: `24h`·`7d`, 유닉스 밀리초나 RFC 3339(기본 24시간 전)
        #[arg(long)]
        since: Option<String>,
    },
    /// 모드를 변경한다: `audit`(차단 대상을 기록하고 통과 — 계획 89) 또는 `enforce`(기록 전용에서 집행으로 전환).
    Mode {
        group: String,
        #[arg(value_parser = ["enforce", "audit"])]
        mode: String,
    },
    /// 규칙을 변경하기 전에 기록된 흐름으로 시뮬레이션한다(아무것도 변경하지 않음 — 계획 89): 차단될 흐름·허용될 흐름. 파일은 규칙 JSON
    /// 목록이나 `{"rules": [...]}`(`-`면 표준 입력, `get --json`의 출력도 된다). 없는 그룹이면 새 그룹으로 계산한다.
    Simulate {
        group: String,
        #[arg(short = 'f', long = "file", value_name = "FILE")]
        file: PathBuf,
        /// 이 시각부터: `24h`·`7d`, 유닉스 밀리초나 RFC 3339(기본 7일 전)
        #[arg(long)]
        since: Option<String>,
    },
}

#[derive(Subcommand)]
enum RuleCmd {
    /// 규칙 하나를 추가한다(RULE은 `security-group create --rule`과 같다).
    Add {
        group: String,
        #[arg(value_parser = parse_rule)]
        rule: Value,
        /// 이 번호(1부터) 위치에 추가한다. 생략하면 맨 끝이다.
        #[arg(long, value_name = "N")]
        at: Option<usize>,
    },
    /// N번 규칙(1부터, `security-group get`의 순서)을 제거한다.
    Rm { group: String, n: usize },
}

/// `security-group hits`의 표: 규칙마다, 그다음 기본 들어오기 막기 줄과 센 NIC 수
fn write_hits(out: &mut (dyn Write + Send), h: &Value) -> anyhow::Result<()> {
    let row = |name: String, c: &Value| {
        vec![
            name,
            c["allowed"].as_u64().unwrap_or(0).to_string(),
            c["denied"].as_u64().unwrap_or(0).to_string(),
            c["would_deny"].as_u64().unwrap_or(0).to_string(),
            c["last_ms"]
                .as_i64()
                .map_or_else(|| "-".into(), crate::metrics::ms_time),
        ]
    };
    let mut rows: Vec<Vec<String>> = h["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| row(cell(&r["rule"]), r))
        .collect();
    rows.push(row("default-in".into(), &h["default_in"]));
    table(
        out,
        &["RULE", "ALLOWED", "DENIED", "WOULD_DENY", "LAST"],
        &rows,
    )?;
    writeln!(
        out,
        "counted on {} of {} NICs (only observed NICs are counted)",
        cell(&h["counted_nics"]),
        cell(&h["total_nics"])
    )?;
    if let Some(nodes) = h["incomplete_nodes"].as_array()
        && !nodes.is_empty()
    {
        let names: Vec<String> = nodes.iter().map(cell).collect();
        eprintln!("warning: no answer from {}", names.join(", "));
    }
    Ok(())
}

/// `in accept tcp 22 10.0.0.0/8`처럼 쓴다: 방향과 동작, 그 뒤로 프로토콜·포트·원격(CIDR 또는 `@그룹` — 원격 그룹,
/// 계획 89)을 이 차례로(모두 생략할 수 있다). 값의 나머지 검사(포트 범위, 프로토콜과 포트·주소의 짝, 그룹이 있는지)는
/// API가 한다.
fn parse_rule(s: &str) -> Result<Value, String> {
    let bad = || {
        format!(
            "invalid rule {s:?}: use in|out accept|drop [tcp|udp|icmp|icmpv6] [PORTS] [CIDR|@GROUP]"
        )
    };
    let mut words = s.split_whitespace().peekable();
    let direction = words
        .next()
        .filter(|w| matches!(*w, "in" | "out"))
        .ok_or_else(bad)?;
    let action = words
        .next()
        .filter(|w| matches!(*w, "accept" | "drop"))
        .ok_or_else(bad)?;
    let mut rule = json!({ "direction": direction, "action": action });
    if let Some(protocol) = words.next_if(|w| matches!(*w, "tcp" | "udp" | "icmp" | "icmpv6")) {
        rule["protocol"] = json!(protocol);
    }
    if let Some(ports) = words.next_if(|w| is_ports(w)) {
        rule["ports"] = json!(ports);
    }
    if let Some(group) = words.next_if(|w| w.len() > 1 && w.starts_with('@')) {
        rule["remote_group"] = json!(&group[1..]);
    } else if let Some(remote) = words.next_if(|w| w.contains(['.', ':'])) {
        rule["remote"] = json!(remote);
    }
    if words.next().is_some() {
        return Err(bad());
    }
    Ok(rule)
}

/// `22`나 `8000-8080` 모양인지
fn is_ports(word: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match word.split_once('-') {
        Some((start, end)) => digits(start) && digits(end),
        None => digits(word),
    }
}

/// `security-group create`의 요청 본문(`POST /security-groups`). 모드는 준 때만 보낸다(옛 서버는 모르는 칸을 거절한다).
fn security_group_create_body(
    name: &str,
    description: Option<&str>,
    rules: &[Value],
    mode: Option<&str>,
) -> Value {
    let mut spec = json!({ "rules": rules });
    if let Some(description) = description {
        spec["description"] = json!(description);
    }
    if let Some(mode) = mode {
        spec["mode"] = json!(mode);
    }
    json!({ "name": name, "spec": spec })
}

/// 그룹의 규칙에 `rule`을 `at`번(1부터, 생략하면 맨 끝) 자리에 넣은 목록
fn rules_with(group: &Value, rule: Value, at: Option<usize>) -> anyhow::Result<Vec<Value>> {
    let mut rules = group["spec"]["rules"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let at = at.unwrap_or(rules.len() + 1);
    if at == 0 || at > rules.len() + 1 {
        bail!(
            "cannot add a rule at {at}: security group {} has {} rules (use 1 to {})",
            cell(&group["name"]),
            rules.len(),
            rules.len() + 1
        );
    }
    rules.insert(at - 1, rule);
    Ok(rules)
}

/// 그룹의 규칙에서 `n`번(1부터)을 뺀 목록
fn rules_without(group: &Value, n: usize) -> anyhow::Result<Vec<Value>> {
    let mut rules = group["spec"]["rules"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if n == 0 || n > rules.len() {
        bail!(
            "security group {} has no rule {n} ({} rules, numbered from 1)",
            cell(&group["name"]),
            rules.len()
        );
    }
    rules.remove(n - 1);
    Ok(rules)
}

/// 그룹을 읽어 `edit`으로 만든 규칙 목록으로 바꾼다. 읽은 revision을 `If-Match`로 보내므로 그 사이
/// 다른 사람이 바꿨으면 실패한다(규칙 번호가 달라졌을 수 있다).
async fn patch_rules(
    client: &Client,
    group: &str,
    edit: impl FnOnce(&Value) -> anyhow::Result<Vec<Value>>,
) -> anyhow::Result<()> {
    let path = format!("/security-groups/{}", seg(group));
    let current = client.get(&path).await?;
    let rules = edit(&current)?;
    let r = client
        .request(Method::PATCH, &path)
        .header(reqwest::header::IF_MATCH, cell(&current["revision"]))
        .json(&json!({ "rules": rules }));
    client.send(r).await?;
    Ok(())
}

/// `security-group list`의 열
const SECURITY_GROUP_HEADERS: &[&str] = &["NAME", "RULES", "DESCRIPTION"];

/// `security-group list`의 한 행
fn security_group_row(g: &Value) -> Vec<String> {
    vec![
        cell(&g["name"]),
        g["spec"]["rules"]
            .as_array()
            .map_or(0, Vec::len)
            .to_string(),
        cell(&g["spec"]["description"]),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Qcow2,
    Raw,
}

#[derive(Clone, Copy, ValueEnum)]
enum SourceFormat {
    Vmdk,
    Qcow2,
    Raw,
}

#[derive(Subcommand)]
enum VolumeCmd {
    List,
    Get {
        volume: String,
    },
    /// 빈 볼륨을, `--from-snapshot`·`--from-volume`이면 같은 풀의 원본을 전체 복사한 볼륨을 생성한다(계획 88).
    Create {
        name: String,
        /// 원본이 있으면 생략할 수 있다(원본의 풀).
        #[arg(long, required_unless_present_any = ["from_snapshot", "from_volume"])]
        pool: Option<String>,
        /// 크기. 단위 K, M, G, T(1024 배수)를 사용할 수 있다. 원본이 있으면 생략할 수 있다(원본 크기 — 그보다 작을 수 없다).
        #[arg(long, value_parser = parse_size, required_unless_present_any = ["from_snapshot", "from_volume"])]
        size: Option<u64>,
        /// 생략하면 풀 종류로 결정한다(LVM-thin, ZFS, RBD, 공유 LVM은 raw, 그 밖은 qcow2). 원본이 있으면 원본의 형식.
        #[arg(long, value_enum)]
        format: Option<Format>,
        /// 이 볼륨 스냅샷 시점의 내용으로
        #[arg(long, value_name = "SNAPSHOT", conflicts_with = "from_volume")]
        from_snapshot: Option<String>,
        /// 이 볼륨의 현재 내용으로
        #[arg(long, value_name = "VOLUME")]
        from_volume: Option<String>,
        /// 암호화 볼륨으로(계획 103 — 원본이 있으면 원본을 따른다: 암호화 볼륨의 복사본은 항상 암호화)
        #[command(flatten)]
        encrypt: crate::key_provider::EncryptArg,
        /// 공유 디스크로(계획 121 — 여러 VM에 함께 연결한다, 공유 풀의 raw만. 형식을 생략하면 raw)
        #[arg(long, conflicts_with_all = ["from_snapshot", "from_volume"])]
        shared: bool,
    },
    /// 볼륨 스냅샷(계획 88)
    Snapshot {
        #[command(subcommand)]
        cmd: crate::volume::VolumeSnapshotCmd,
    },
    /// 이미지 파일(VMDK 등)을 업로드해 새 볼륨으로 가져온다. `--pool-file`이면 업로드하지 않고 파일 풀의 가져오기 폴더(`<루트>/import/`)에
    /// 있는 파일을 가져온다(계획 97 — 같은 풀·같은 형식이면 이동만, 아니면 변환한 뒤 폴더에서 삭제한다).
    Import {
        name: String,
        #[arg(long)]
        pool: String,
        #[arg(
            long,
            required_unless_present = "pool_file",
            conflicts_with = "pool_file"
        )]
        file: Option<PathBuf>,
        /// 가져오기 폴더의 파일 `POOL/FILE`(`pool import-files POOL`이 표시하는 이름)
        #[arg(long, value_name = "POOL/FILE")]
        pool_file: Option<String>,
        /// 가져오기를 실행할 노드(`--pool-file`만 — 생략하면 파일에 접근할 수 있는 노드)
        #[arg(long, conflicts_with = "file")]
        node: Option<String>,
        /// ISO(설치 매체)로 가져온다(`--pool-file`만 — 업로드 ISO는 `iso upload`)
        #[arg(long, conflicts_with = "file")]
        iso: bool,
        /// 원본 형식. 업로드는 기본 vmdk, `--pool-file`은 노드가 감지한 형식
        #[arg(long, value_enum)]
        source_format: Option<SourceFormat>,
        /// 생략하면 풀 종류로 결정한다(LVM-thin, ZFS, RBD, 공유 LVM은 raw, 그 밖은 qcow2).
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// 노드가 http·https URL에서 이미지(클라우드 이미지 등)를 다운로드해 새 볼륨으로 가져온다. 그 노드가 URL에 연결할 수 있어야
    /// 한다.
    Download {
        name: String,
        #[arg(long)]
        pool: String,
        #[arg(long)]
        url: String,
        /// 다운로드한 파일의 SHA-256(16진 64자). 다르면 실패하고 삭제한다.
        #[arg(long, value_name = "HEX", conflicts_with_all = ["sha512", "checksum_url"])]
        sha256: Option<String>,
        /// 다운로드한 파일의 SHA-512(16진 128자). 다르면 실패하고 삭제한다.
        #[arg(long, value_name = "HEX", conflicts_with = "checksum_url")]
        sha512: Option<String>,
        /// 이미지와 같은 위치의 체크섬 파일(`SHA256SUMS`·`SHA512SUMS`·`CHECKSUM` 등). 다운로드하기 전에 이미지 파일 이름의 줄을
        /// 찾아 그 해시로 확인한다.
        #[arg(long, value_name = "URL")]
        checksum_url: Option<String>,
        /// 다운로드한 파일의 형식(기본 raw)
        #[arg(long, value_enum)]
        source_format: Option<SourceFormat>,
        /// 생략하면 풀 종류로 결정한다(LVM-thin, ZFS, RBD, 공유 LVM은 raw, 그 밖은 qcow2).
        #[arg(long, value_enum)]
        format: Option<Format>,
        /// 다운로드 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 볼륨 크기를 늘린다. 줄이지는 않는다.
    Resize {
        volume: String,
        /// 새 크기. 단위 K, M, G, T(1024 배수)를 사용할 수 있다.
        #[arg(long, value_parser = parse_size)]
        size: u64,
    },
    Delete {
        volume: String,
    },
    /// 연결 복제 볼륨을 기반에서 분리해 독립 볼륨으로 변환한다. 사용하는 VM은 꺼져 있어야 한다.
    Flatten {
        volume: String,
        /// 평탄화 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 삭제한 스냅샷용으로 할당된 공간을 풀에 반환한다(계획 190, 공유 LVM 풀의 qcow2 볼륨). 사용하는 VM은 꺼져 있어야 한다.
    Reclaim {
        volume: String,
        /// 회수 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 볼륨을 다른 풀로 이동한다(계획 121): 실행 중인 VM이 사용하면 VM을 정지하지 않고, 아니면 복사해서. id·이름은 그대로다.
    Move {
        volume: String,
        /// 대상 풀
        #[arg(long)]
        pool: String,
        /// 이동하지 않고 계획(방식·노드·필요 공간·불가 사유)만 표시한다.
        #[arg(long)]
        preview: bool,
        /// 이동 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 볼륨을 공유 디스크로 전환한다(계획 121 — 여러 VM에 함께 연결한다, 공유 풀의 raw만). `--off`면 되돌린다.
    Share {
        volume: String,
        #[arg(long)]
        off: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Machine {
    Virt,
    Q35,
}

#[derive(Clone, Copy, ValueEnum)]
enum Firmware {
    Uefi,
    Bios,
}

#[derive(Clone, Copy, ValueEnum)]
enum Restart {
    Never,
    OnFailure,
}

/// VM의 HA 상태(`ha.state`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum HaStateArg {
    /// 노드 장애 시 다른 노드에서 시작한다(기본).
    Started,
    /// 노드 장애 시 다른 노드로 이동만 하고 시작하지 않는다.
    Stopped,
    /// HA를 일시 중지한다(정책은 유지한다).
    Ignored,
}

/// `vm create|set`의 HA 정책 값. 하나라도 지정하면 HA VM이 되고 정책 객체를 보낸다(모든 노드가 업그레이드돼야
/// 함). 지정하지 않은 값은 현재 값(새 VM은 기본)이다.
#[derive(Debug, Default, Clone, PartialEq, Eq, Args)]
struct HaPolicy {
    /// HA 상태
    #[arg(long, value_enum)]
    ha_state: Option<HaStateArg>,
    /// HA 그룹 이름(`""`이면 그룹에서 제외한다)
    #[arg(long)]
    ha_group: Option<String>,
    /// 같은 노드에서 재시작하는 횟수(0~10, 기본 1). 초과하면 다른 노드로 이동한다.
    #[arg(long)]
    max_restart: Option<u8>,
    /// 다른 노드로 이동하는 횟수(0~10, 기본 1). 초과하면 정지하고 오류로 표시한다.
    #[arg(long)]
    max_relocate: Option<u8>,
    /// 복구 우선순위(0~100, 기본 50). 클수록 먼저 다른 노드에서 시작한다.
    #[arg(long)]
    ha_priority: Option<u8>,
    /// 게스트 에이전트 감시: 한 번 응답한 에이전트가 이 시간(초, 30~3600) 동안 응답하지 않으면 VM을 재시작한다.
    /// 다음 시작부터 적용되고 게스트에 qemu-guest-agent가 있어야 한다.
    #[arg(long, value_name = "SECS")]
    guest_watch: Option<u32>,
    /// 게스트 감시 대상: `agent`(기본, 에이전트의 응답) 또는 `app`(게스트의 상태 검사 `/etc/orbivisor-agent/health.d`도 —
    /// Orbivisor 에이전트가 있어야 한다). 감시가 비활성화되어 있으면 60초로 활성화한다.
    #[arg(long, value_name = "MODE", value_parser = ["agent", "app"], conflicts_with = "no_guest_watch")]
    guest_watch_mode: Option<String>,
    /// 게스트 에이전트 감시를 비활성화한다.
    #[arg(long, conflicts_with = "guest_watch")]
    no_guest_watch: bool,
}

impl HaPolicy {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// 지금 `ha`(옛 bool이나 정책 객체)에 준 값만 바꾼 `ha`. 모두 기본이면 옛 모양 `true`다.
    fn apply(&self, current: &Value) -> Value {
        let mut policy = current.as_object().cloned().unwrap_or_default();
        if let Some(state) = self.ha_state {
            policy.insert("state".into(), json!(value_name(state)));
        }
        match self.ha_group.as_deref() {
            Some("") => {
                policy.remove("group");
            }
            Some(group) => {
                policy.insert("group".into(), json!(group));
            }
            None => {}
        }
        if let Some(n) = self.max_restart {
            policy.insert("max_restart".into(), json!(n));
        }
        if let Some(n) = self.max_relocate {
            policy.insert("max_relocate".into(), json!(n));
        }
        if let Some(n) = self.ha_priority {
            policy.insert("priority".into(), json!(n));
        }
        if let Some(secs) = self.guest_watch {
            watch_of(&mut policy).insert("timeout_secs".into(), json!(secs));
        }
        if let Some(mode) = &self.guest_watch_mode {
            watch_of(&mut policy).insert("mode".into(), json!(mode));
        }
        if self.no_guest_watch {
            policy.remove("guest_watch");
        }
        if policy.is_empty() {
            json!(true)
        } else {
            Value::Object(policy)
        }
    }
}

/// 정책의 게스트 감시 객체(없으면 만든다 — 주지 않은 값은 그대로)
fn watch_of(policy: &mut serde_json::Map<String, Value>) -> &mut serde_json::Map<String, Value> {
    let watch = policy.entry("guest_watch").or_insert_with(|| json!({}));
    if !watch.is_object() {
        *watch = json!({});
    }
    watch.as_object_mut().expect("just made an object")
}

#[derive(Subcommand)]
enum VmCmd {
    List(FolderFilter),
    Get {
        vm: String,
    },
    Create(Box<VmCreate>),
    /// VM 설정을 변경한다. 실행 중이어도 된다.
    Set(VmSet),
    /// VM의 CPU(스펙·시작할 때 사용한 값·재시작(전원 껐다 켜기) 보류)와 노드별 시작 가능 여부·누락된 플래그·경고
    Cpu {
        vm: String,
    },
    /// VM의 CPU 배치와 NUMA(스펙·시작할 때 정한 구성·고정한 pCPU·보류)와 노드별 적합 여부·사유·계획
    Numa {
        vm: String,
    },
    /// 라이브 복원(계획 68) 진행률 표시와 취소
    LiveRestore {
        #[command(subcommand)]
        cmd: crate::backup_store::LiveRestoreCmd,
    },
    /// 꺼진 VM을 파일 풀(dir·NFS)에 OVF 패키지로 내보낸다(vSphere·Workstation·VirtualBox가 지원하는 OVA로 다운로드한다, `vm.export`).
    Export(crate::vm_export::VmExportArgs),
    /// 꺼진 VM을 다른 클러스터(원격)로 같은 id로 이동한다(QEMU 버전이 달라도 — 계획 90-8, `vm.fleet_move`). `--dry-run`은
    /// 미리 보기, `--shutdown`은 실행 중인 VM을 먼저 종료한다, `--start`는 이동한 뒤 대상에서 시작한다.
    FleetMove(crate::fleet_move::FleetMoveArgs),
    /// NIC의 보안 그룹을 변경한다. 실행 중이어도 즉시 적용된다. 그룹을 지정하지 않으면 모두 제거한다.
    NicSg {
        vm: String,
        /// NIC 번호(0부터, `vm get`의 nics 순서)
        index: usize,
        groups: Vec<String>,
    },
    /// NIC의 QoS(계획 67 — 속도 제한·DSCP)를 변경한다. 실행 중이어도 즉시 적용된다. 지정한 값만 변경하고 `--clear`는 모두 제거한다.
    /// DSCP는 SDN NIC만이다.
    NicQos {
        vm: String,
        /// NIC 번호(0부터, `vm get`의 nics 순서)
        index: usize,
        /// `out=MBPS`(VM 송신), `in=MBPS`(VM 수신), `burst=KBIT`, `dscp=0-63`
        #[arg(value_name = "KEY=N", value_parser = parse_qos_setting)]
        settings: Vec<(String, String)>,
        #[arg(long, conflicts_with = "settings")]
        clear: bool,
        /// 실행 중인 VM의 핫플러그 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// VM 디스크를 연결하거나 분리한다. 실행 중이면 바로 적용한다(끝에 연결, 실행 중 연결한 디스크 분리).
    Disk {
        #[command(subcommand)]
        cmd: VmDiskCmd,
    },
    /// VM NIC를 연결하거나 분리한다. 실행 중이면 바로 적용한다(끝에 연결, 실행 중 연결한 NIC 분리).
    Nic {
        #[command(subcommand)]
        cmd: VmNicCmd,
    },
    /// CD-ROM 드라이브: 미디어 삽입·꺼내기(실행 중에도), 드라이브 추가·제거(꺼진 VM)
    Cdrom {
        #[command(subcommand)]
        cmd: VmCdromCmd,
    },
    /// 실행 중인 VM의 하드웨어를 현재 설정에 다시 맞춘다(실패한 핫플러그를 재시도한다. 예: 게스트가 드라이버를
    /// 로드한 뒤).
    Hotplug {
        vm: String,
        /// 핫플러그 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 실행 중인 VM의 노드 로컬 풀 디스크를 복제 대상 노드로 지금 복제한다(처음은 전체, 다음부터는 변경된 블록만).
    Replicate {
        vm: String,
        /// 대상 노드 이름이나 id. 복제 대상이 1개면 생략할 수 있다.
        #[arg(long)]
        node: Option<String>,
        /// 복제 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// VM 복제본의 상태(대상 노드별 상태, 마지막 시점과 경과 시간, 마지막 회차, 크기, 오류)
    Replication {
        vm: String,
    },
    Start {
        vm: String,
    },
    Stop {
        vm: String,
        /// ACPI 응답을 기다리지 않고 즉시 전원을 끈다.
        #[arg(long)]
        force: bool,
    },
    Reboot {
        vm: String,
    },
    /// 실행 중인 VM을 정지하지 않고 다른 노드로 마이그레이션한다. 노드 로컬 풀의 디스크는 대상 노드에 복사한다
    /// (로컬 디스크가 있는 VM에 스냅샷이 있으면 마이그레이션할 수 없다).
    Migrate {
        vm: String,
        /// 대상 노드 이름이나 id
        node: String,
        /// 노드 로컬 풀의 디스크를 저장할 대상 노드의 풀. 없으면 디스크마다 같은 이름의 풀이다.
        #[arg(long)]
        pool: Option<String>,
        /// 디스크별 대상 풀(계획 121): `DISK=POOL`(디스크는 볼륨 이름), 여러 번. 지정하지 않은 디스크는 `--pool`을 따른다.
        #[arg(long = "disk-pool", value_name = "DISK=POOL", value_parser = crate::disk_move::parse_disk_pool)]
        disk_pools: Vec<(String, String)>,
        /// hard 배치 규칙을 무시하고 마이그레이션한다(관리자만, 감사 로그에 기록됨). 노드 조건과 메모리는 그대로 검사한다.
        #[arg(long)]
        force: bool,
    },
    /// VM을 정지하고 다른 노드로 이동해 다시 시작한다(계획 94 — 라이브 마이그레이션할 수 없는 GPU VM용, `--cold`만). 꺼진 VM은
    /// 노드만 변경한다. 공유 풀 디스크만 이동할 수 있다. 대상에서 시작하지 못하면 원래 노드에서 다시 시작한다.
    Move {
        vm: String,
        /// 대상 노드 이름이나 id
        node: String,
        /// 정지한 뒤 이동해 시작한다(지금은 이것만 — 라이브는 `vm migrate`).
        #[arg(long, required = true)]
        cold: bool,
    },
    /// 무중단 이중화(계획 177): 활성화·비활성화, 일시 중지, 테스트 장애 조치, 상태
    Ft {
        #[command(subcommand)]
        cmd: crate::ft::FtCmd,
    },
    /// 꺼진 VM을 암호화한다(계획 103): 디스크마다 같은 풀에 새 암호화 볼륨으로 복사해 교체하고 기존 볼륨을 삭제한다. vTPM도
    /// 암호화한다. 스냅샷이 있으면 먼저 삭제한다.
    Encrypt {
        vm: String,
        /// 키 공급자(생략하면 기본 공급자)
        #[arg(long)]
        provider: Option<String>,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 꺼진 암호화 VM의 암호화를 해제한다(디스크마다 새 평문 볼륨으로 복사, vTPM 상태도 평문으로).
    Decrypt {
        vm: String,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// VM의 USB 장치(계획 187): 목록과 연결 상태, 추가, 삭제. 장치는 다른 노드에 있어도 된다.
    Usb {
        #[command(subcommand)]
        cmd: crate::usb::VmUsbCmd,
    },
    /// VM의 공유 폴더(계획 194): 목록, 추가, 제거
    Share {
        #[command(subcommand)]
        cmd: crate::share::VmShareCmd,
    },
    /// VM의 GPU: 요청, 시작한 노드가 할당한 장치(풀·프로필·노드·주소·vGPU/MIG 인스턴스), GPU 지표 기록 요약(기본 지난 1시간)
    Gpu {
        vm: String,
        #[command(flatten)]
        range: crate::metrics::RangeArgs,
    },
    /// 실행 중인 VM을 다른 클러스터(원격)로 라이브 마이그레이션한다 — 같은 id·MAC·IP, 디스크는 복사하거나(같은 저장소면 복사 없음)
    /// 원본 클러스터에서 삭제한다(계획 90-7). `--wait`이면 단계·바이트를 표시하고, 확정 불명이면(`in_doubt`) 종료 코드 3.
    FleetMigrate(crate::fleet::FleetMigrateArgs),
    /// 확정 불명(`in_doubt`)인 클러스터 간 마이그레이션을 대상에 다시 확인해 해결한다(계획 90-7).
    FleetResolve {
        vm: String,
        /// 대상에 확인하지 않고 원본을 다시 실행한다(admin) — 대상이 확정했다면 VM이 두 클러스터에서 실행된다.
        #[arg(long)]
        force_keep_source: bool,
    },
    Delete {
        vm: String,
        /// 스냅샷을 하나씩 먼저 삭제한다.
        #[arg(long)]
        with_snapshots: bool,
    },
    /// VM을 복제해 새 VM(꺼짐)을 생성한다. 디스크는 새 볼륨에 복사하고 NIC는 새 MAC을 할당받는다. 템플릿이면 가능한
    /// 디스크는 연결 복제다(설정을 변경하는 배포는 `template deploy`).
    Clone {
        vm: String,
        /// 새 VM 이름. `--count`면 이름 패턴이다: `{n}` 위치에 번호(`{n}`이 없으면 끝에 `-{n}`).
        name: String,
        /// 동일한 VM을 여러 대(100까지) 일괄 복제한다. 스냅샷 하나에서 복제해 모두 같은 시점이다.
        #[arg(long, conflicts_with = "ips", value_parser = clap::value_parser!(u16).range(1..=100))]
        count: Option<u16>,
        /// 첫 번호(기본 1)
        #[arg(long, requires = "count", default_value_t = 1)]
        first: u32,
        /// 번호 자릿수(0 채움, 기본은 마지막 번호의 자릿수)
        #[arg(long, requires = "count", value_parser = clap::value_parser!(u8).range(0..=6))]
        pad: Option<u8>,
        /// 이 스냅샷(이름이나 id)의 상태에서 복제한다. 생략하면 현재 상태다(실행 중이어도 된다 — 임시 스냅샷을 생성해 복제하고 삭제한다).
        #[arg(long)]
        snapshot: Option<String>,
        /// 새 디스크를 저장할 풀. 생략하면 원본 볼륨과 같은 풀이다.
        #[arg(long)]
        pool: Option<String>,
        /// 모든 디스크를 연결 복제로(템플릿만, 불가능하면 실패)
        #[arg(long, conflicts_with = "full")]
        linked: bool,
        /// 모든 디스크를 전체 복사로
        #[arg(long)]
        full: bool,
        /// 새 VM의 CPU 배치(계획 64, `none`은 원본의 설정을 삭제한다)
        #[command(flatten)]
        numa: NumaArgs,
        /// NIC의 SDN 주소 `[nicN=]A[+B]`(계획 65, `nicN=`이 없으면 지정한 순서대로 NIC 0, 1, …). 지정하지 않은 NIC는 서브넷에서 할당받는다.
        #[arg(long = "ip", value_name = "[nicN=]ADDRESS[+ADDRESS]", value_parser = crate::sdn::parse_nic_ips)]
        ips: Vec<(Option<usize>, Vec<std::net::IpAddr>)>,
    },
    /// VM 스냅샷(디스크, 실행 중이면 메모리, VM 설정)
    Snapshot {
        #[command(subcommand)]
        cmd: SnapshotCmd,
    },
    /// VM의 최근 사용량 측정값(QEMU 프로세스의 CPU·RSS, 디스크, 네트워크). `-o json`은 보관 중인 모든 측정값(1시간)이다.
    /// `--range`·`--from`이면 VM이 실행 중인 노드의 기록 요약이다(마이그레이션 뒤에도 기록이 유지된다).
    Stats {
        vm: String,
        #[command(flatten)]
        stats: StatsArgs,
    },
    /// UEFI 변수·TPM 상태 초기화
    Firmware {
        #[command(subcommand)]
        cmd: FirmwareCmd,
    },
    /// 게스트 에이전트가 보고한 정보(OS·호스트 이름·NIC 주소·파일 시스템). `vm guest password VM --user U`는 게스트
    /// 사용자의 비밀번호를 변경한다.
    Guest(GuestArgs),
    /// 실행 중인 기밀 VM의 증명 데이터(계획 106): 예상 launch measurement(SNP)·MRTD(TDX), host_data·mrconfigid, 펌웨어 해시, vCPU 수.
    /// 검증 서비스가 게스트 보고서와 비교할 값이다. `-o json`은 `status.confidential` 그대로다.
    Attestation {
        vm: String,
    },
    /// 로컬 포트에서 VNC 연결을 받아 VM 콘솔로 연결한다. Ctrl-C로 종료한다.
    Console {
        vm: String,
        /// 0이면 비어 있는 포트를 선택한다.
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
}

#[derive(Args)]
struct VmCreate {
    name: String,
    /// 소켓 수(기본 1)
    #[arg(long)]
    sockets: Option<u16>,
    /// 소켓당 코어 수(기본 1, `--preset windows11`은 2)
    #[arg(long)]
    cores: Option<u16>,
    /// 메모리(MiB, 기본 1024, `--preset windows11`은 4096)
    #[arg(long)]
    memory: Option<u32>,
    /// 실행 중 늘릴 수 있는 vCPU 상한(`--sockets`의 배수, 256 이하). 실행 중에는 `--cores`를 이 범위에서 변경한다.
    #[arg(long)]
    max_vcpus: Option<u16>,
    /// 실행 중 늘릴 수 있는 메모리 상한(MiB). 지정하면 `--memory`와 함께 128의 배수여야 한다.
    #[arg(long)]
    max_memory: Option<u32>,
    /// 보장 메모리(MiB, 기본 메모리의 50 %). 노드의 메모리가 부족해도 이만큼은 회수하지 않는다.
    #[arg(long)]
    memory_guarantee: Option<u32>,
    /// 기본값은 노드 아키텍처에 맞춘다(aarch64: virt, x86_64: q35).
    #[arg(long, value_enum)]
    machine: Option<Machine>,
    /// 펌웨어(기본 uefi)
    #[arg(long, value_enum)]
    firmware: Option<Firmware>,
    /// 사전 설정. `windows11`은 q35·UEFI·Secure Boot·TPM 2.0·게스트 에이전트, vCPU 2, 4096 MiB, SATA 디스크,
    /// e1000e NIC다(드라이버 없이 설치). 별도로 지정한 값이 우선한다.
    #[arg(long, value_enum)]
    preset: Option<Preset>,
    #[command(flatten)]
    fw: FirmwareArgs,
    /// 연결할 볼륨 이름. 여러 번 지정할 수 있고 첫 디스크로 부팅한다.
    #[arg(long = "disk")]
    disks: Vec<String>,
    /// CD-ROM 드라이브에 삽입할 ISO(`none`은 빈 드라이브). 4번까지 지정할 수 있다. 부팅 순서는 디스크 뒤다.
    #[arg(long = "cdrom", value_name = "ISO|none")]
    cdroms: Vec<String>,
    #[command(flatten)]
    cpu: CpuArgs,
    #[command(flatten)]
    numa: NumaArgs,
    /// 부팅 순서(예: `cdrom,disk` — `disk`는 `disk0`, `cdrom`은 `cdrom0`). 목록에 없는 디스크로는 부팅하지 않는다(디스크를
    /// 하나도 지정하지 않으면 디스크는 목록 뒤에 차례로 온다).
    #[arg(long, value_name = "DEVICE,...")]
    boot: Option<String>,
    /// 연결할 네트워크 이름(`user`는 QEMU NAT). 여러 번 지정할 수 있다. `,sg=A+B`를 추가하면 그 NIC에
    /// 보안 그룹을 적용한다(예: `lan,sg=web+db`). 서브넷이 있는 네트워크(SDN·계획 107 커널 네트워크)면 `,ip=A[+B]`로 주소를
    /// 선택한다(없으면 서브넷에서 할당받는다).
    /// `,qos-out=MBPS,qos-in=MBPS,qos-burst=KBIT,dscp=N`은 속도 제한(VM 송신·수신)과 DSCP 표시(SDN NIC만)다.
    #[arg(long = "nic", value_name = "NETWORK[,sg=GROUP+...][,ip=ADDRESS+...][,qos-out=N][,qos-in=N][,qos-burst=N][,dscp=N]", value_parser = parse_nic)]
    nics: Vec<NicArg>,
    #[arg(long, value_enum, default_value = "never")]
    restart: Restart,
    /// 추가할 폴더(경로 `/teamA/prod`나 id). 없으면 트리의 최상위다(루트에 생성할 권한이 없으면 400 `folder_required`).
    #[arg(long)]
    folder: Option<String>,
    /// 노드 이름이나 id. 생략하면 시작할 때 스케줄러가 선택한다.
    #[arg(long)]
    node: Option<String>,
    /// 생성한 뒤 바로 시작하고 실행될 때까지 기다린다.
    #[arg(long)]
    start: bool,
    /// HA VM: 노드가 강제 차단되면 다른 노드에서 시작한다. 강제 차단이 활성화된 노드에서만 실행된다.
    #[arg(long)]
    ha: bool,
    #[command(flatten)]
    policy: HaPolicy,
    /// 최적 배치가 이동하지 않는다(HA 복구·비우기·수동 마이그레이션은 그대로).
    #[arg(long)]
    pinned: bool,
    /// 신뢰된 호스트에서만 시작한다(계획 205). 호스트가 신뢰를 잃으면 신뢰된 호스트로 이동한다. 호스트 신뢰가 활성화되어 있어야 한다.
    #[arg(long)]
    trusted_host: bool,
    #[command(flatten)]
    gpu: crate::gpu::VmGpuArgs,
    /// 암호화 VM으로(계획 103 — vTPM까지 암호화, `--disk`는 모두 암호화 볼륨이어야 한다: `volume create --encrypt`)
    #[command(flatten)]
    encrypt: crate::key_provider::EncryptArg,
    /// 노드 로컬 풀의 디스크를 이 노드로 주기적으로 복제한다(`*/N`은 N분마다, 기본 `*/15`; `pool=`은 그 노드에서
    /// 복제본을 저장할 풀, 기본은 같은 이름). 세 번까지 지정할 수 있다. HA는 복제본으로 다른 노드에서 재시작한다.
    #[arg(long = "replicate", value_name = "NODE[,*/N][,pool=POOL]", value_parser = parse_replica_target)]
    replicate: Vec<ReplicateArg>,
    #[command(flatten)]
    cloud_init: CloudInitArgs,
    /// 생성하지 않고 서버가 생성과 같은 검사를 실행한다(`POST /vm-checks`): 문제를 `AT  CODE  MESSAGE` 표로 출력하고(통과면 선택될
    /// 노드·CPU 모델·머신), 오류가 있으면 종료 코드 1이다. `--start`와 함께면 시작하는 것으로 확인해 배치할 노드·용량·배치 규칙까지
    /// 검사한다(시작하지도 않는다). `--count`면 일괄 생성 미리 보기(`POST /vm-batch-checks`)다.
    #[arg(long)]
    dry_run: bool,
    /// 같은 구성의 VM을 여러 대(2~100) 일괄 생성한다(계획 124). 이름은 패턴이다: `{n}` 위치에 번호(`web-{n}` → web-1, web-2…,
    /// `{n}`이 없으면 끝에 `-{n}`). 새 디스크는 `--new-disk`로(VM마다 `<이름>-diskK`), `--disk`는 받지 않는다.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=100))]
    count: Option<u16>,
    /// 첫 번호(기본 1)
    #[arg(long, requires = "count", default_value_t = 1)]
    first: u32,
    /// 번호 자릿수(0 채움, 기본은 마지막 번호의 자릿수 — web-01…web-10)
    #[arg(long, requires = "count", value_parser = clap::value_parser!(u8).range(0..=6))]
    pad: Option<u8>,
    /// VM마다 생성할 새 디스크 `POOL:GIB[:IMAGE]`(IMAGE는 복사할 같은 풀의 이미지 볼륨). 여러 번 지정할 수 있다.
    #[arg(long = "new-disk", value_name = "POOL:GIB[:IMAGE]", requires = "count", value_parser = parse_new_disk)]
    new_disks: Vec<NewDiskArg>,
    /// LAN NIC(서브넷 없는 브리지)의 고정 IPv4 범위 `nicN=ADDRESS/PREFIX[,gw=GATEWAY]`: VM마다 차례로 다음 미사용 주소를 cloud-init
    /// 고정 주소로 할당한다(클러스터가 아는 주소만 건너뛴다 — LAN에서 비어 있는 범위인지 확인할 것). 없으면 DHCP.
    #[arg(long = "static-ip", value_name = "nicN=ADDRESS/PREFIX[,gw=GATEWAY]", requires = "count", value_parser = parse_static_ip)]
    static_ips: Vec<(usize, Value)>,
    /// 노드에 균등 분산하지 않는다(기본은 생성 후 시작하는 VM을 서로 다른 노드에 — soft anti-affinity)
    #[arg(long, requires = "count")]
    no_spread: bool,
    /// VM 대신 시스템 컨테이너로 생성한다: 이미지의 루트 아카이브를 풀어 루트 볼륨을 생성한다. 노드의 커널을 공유한다(신뢰할 수 없는
    /// 사용자나 프로그램에는 VM을 사용한다). 호스트 이름, root의 비밀번호·SSH 키, 주소는 `--ci-*`로 지정한다.
    #[arg(long, requires_all = ["image", "pool", "size"], conflicts_with_all = ["disks", "count", "dry_run", "preset"])]
    container: bool,
    /// 컨테이너의 루트를 생성할 카탈로그 이미지의 id(종류 `rootfs`)
    #[arg(long, requires = "container")]
    image: Option<String>,
    /// 컨테이너의 루트 볼륨을 저장할 풀
    #[arg(long, requires = "container")]
    pool: Option<String>,
    /// 컨테이너의 루트 볼륨 크기(GiB)
    #[arg(long, value_name = "GIB", requires = "container")]
    size: Option<u32>,
    /// 컨테이너의 격리: `vm`은 자체 커널을 가진 작은 VM에서, `shared`는 노드의 커널로 실행된다. 없으면 시작할 수 있는 노드가 있을 때
    /// `vm`, 아니면(또는 `--nesting`이면) `shared`다.
    #[arg(long, value_enum, requires = "container")]
    isolation: Option<Isolation>,
    /// 컨테이너 내부에서 컨테이너를 실행할 수 있게 한다(격리가 약해진다). `--isolation vm`에서는 항상 가능하므로 지정하지 않는다.
    #[arg(long, requires = "container")]
    nesting: bool,
}

/// 컨테이너의 격리(계획 176)
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Isolation {
    Vm,
    Shared,
}

/// 격리를 고르지 않은 컨테이너의 것(화면과 같은 규칙). 노드를 읽을 권한이 없으면 안전한 쪽을 고르고 서버가 알린다.
async fn default_isolation(client: &Client, nesting: bool) -> anyhow::Result<Isolation> {
    if nesting {
        return Ok(Isolation::Shared);
    }
    let list = match client.get("/nodes").await {
        Ok(list) => list,
        Err(e)
            if e.downcast_ref::<ApiError>()
                .is_some_and(|api| api.code == "forbidden") =>
        {
            return Ok(Isolation::Vm);
        }
        Err(e) => return Err(e),
    };
    let nodes = list["items"].as_array().cloned().unwrap_or_default();
    let knows = |n: &Value| {
        n["status"]["features"]
            .as_array()
            .is_some_and(|f| f.iter().any(|f| f == CONTAINER_VM))
    };
    let ready = |n: &Value| {
        n["spec"]["witness"] != true && n["status"]["containers"]["isolation"]["ready"] == true
    };
    Ok(if nodes.iter().all(knows) && nodes.iter().any(ready) {
        Isolation::Vm
    } else {
        Isolation::Shared
    })
}

/// `POST /vms`의 본문을 `POST /containers`의 것으로: 디스크는 서버가 만들고, 게스트에 적을 값은 스펙 밖에 있다.
fn container_body(mut body: Value, args: &VmCreate, isolation: Isolation) -> Value {
    let spec = body["spec"].as_object_mut().expect("the spec is an object");
    let mut container = json!({ "nesting": args.nesting });
    if isolation == Isolation::Vm {
        container["isolation"] = json!("vm");
    }
    spec.insert("container".into(), container);
    if args.start {
        spec.insert("power".into(), json!("running"));
    }
    if let Some(ci) = spec.remove("cloud_init") {
        body["cloud_init"] = ci;
    }
    body["image"] = json!(args.image);
    body["pool"] = json!(args.pool);
    body["size_bytes"] = json!(args.size.map(|gib| u64::from(gib) << 30));
    body
}

/// `--new-disk POOL:GIB[:IMAGE]`
#[derive(Debug, Clone, PartialEq, Eq)]
struct NewDiskArg {
    pool: String,
    gib: u64,
    image: Option<String>,
}

fn parse_new_disk(s: &str) -> Result<NewDiskArg, String> {
    let bad = || format!("invalid --new-disk {s:?}: use POOL:GIB[:IMAGE]");
    let mut parts = s.split(':');
    let pool = parts.next().filter(|p| !p.is_empty()).ok_or_else(bad)?;
    let gib = parts
        .next()
        .and_then(|g| g.parse::<u64>().ok())
        .filter(|g| *g > 0)
        .ok_or_else(bad)?;
    let image = parts.next().filter(|i| !i.is_empty()).map(str::to_string);
    if parts.next().is_some() {
        return Err(bad());
    }
    Ok(NewDiskArg {
        pool: pool.to_string(),
        gib,
        image,
    })
}

/// `--static-ip nicN=ADDRESS/PREFIX[,gw=GATEWAY]` → (NIC 순번, 범위 본문). 범위 검사는 서버가 한다.
fn parse_static_ip(s: &str) -> Result<(usize, Value), String> {
    let bad = || format!("invalid --static-ip {s:?}: use nicN=ADDRESS/PREFIX[,gw=GATEWAY]");
    let (nic, rest) = s.split_once('=').ok_or_else(bad)?;
    let nic: usize = nic
        .strip_prefix("nic")
        .and_then(|n| n.parse().ok())
        .ok_or_else(bad)?;
    let mut parts = rest.split(',');
    let (addr, prefix) = parts
        .next()
        .and_then(|a| a.split_once('/'))
        .ok_or_else(bad)?;
    let start: std::net::IpAddr = addr.parse().map_err(|_| bad())?;
    let prefix: u8 = prefix.parse().map_err(|_| bad())?;
    let mut range = json!({ "start": start, "prefix": prefix });
    for part in parts {
        let gw = part.strip_prefix("gw=").ok_or_else(bad)?;
        let gw: std::net::IpAddr = gw.parse().map_err(|_| bad())?;
        range["gateway"] = json!(gw);
    }
    Ok((nic, range))
}

/// 이름 틀을 펼친다(`{n}`이 없으면 끝에 `-{n}`).
fn batch_names(
    pattern: &str,
    first: u32,
    pad: Option<u8>,
    count: u16,
) -> anyhow::Result<Vec<String>> {
    use orbivisor_types::vm_batch::{NUMBER_SLOT, default_pad, expand_names};
    let pattern = if pattern.contains(NUMBER_SLOT) {
        pattern.to_string()
    } else {
        format!("{pattern}-{NUMBER_SLOT}")
    };
    let count = usize::from(count);
    let pad = pad.map_or_else(|| default_pad(first, count), usize::from);
    Ok(expand_names(&pattern, first, pad, count)?)
}

/// `vm create --count`의 묶음 본문: 한 대 본문(`body`)의 spec에 새 디스크·고정 범위·나누기를 더한다.
fn batch_body(
    body: &Value,
    names: &[String],
    new_disks: &[(NewDiskArg, String)],
    static_ips: &[(usize, Value)],
    spread: bool,
    start: bool,
) -> Value {
    let mut spec = body["spec"].clone();
    let mut disks = spec["disks"].as_array().cloned().unwrap_or_default();
    let booted = disks.iter().any(|d| !d["boot_order"].is_null());
    let mut volumes = Vec::new();
    for (k, (d, format)) in new_disks.iter().enumerate() {
        let name = format!("{{name}}-disk{k}");
        let mut disk = json!({ "volume": name, "bus": "virtio-blk" });
        if k == 0 && !booted {
            disk["boot_order"] = json!(1);
        }
        disks.push(disk);
        let mut v = json!({ "name": name,
            "spec": { "pool": d.pool, "size_bytes": d.gib << 30, "format": format } });
        if let Some(image) = &d.image {
            v["source"] = json!({ "volume": image });
        }
        volumes.push(v);
    }
    spec["disks"] = Value::Array(disks);
    if start {
        spec["power"] = json!("running");
    }
    let mut ranges = vec![Value::Null; static_ips.iter().map(|(i, _)| i + 1).max().unwrap_or(0)];
    for (i, r) in static_ips {
        ranges[*i] = r.clone();
    }
    let mut out = json!({ "names": names, "spec": spec, "volumes": volumes, "spread": spread });
    if !ranges.is_empty() {
        out["static_ips"] = Value::Array(ranges);
    }
    if let Some(labels) = body.get("labels") {
        out["labels"] = labels.clone();
    }
    out
}

/// 묶음 미리 보기 답을 표로(대마다 이름·주소·노드·문제, 묶음 문제). 오류가 있으면 `Err`.
fn print_batch_check(out: &mut dyn Write, check: &Value, json_out: bool) -> anyhow::Result<()> {
    if json_out {
        print_json(out, check)?;
    } else {
        let rows: Vec<Vec<String>> = check["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| {
                let ips: Vec<String> = r["ips"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| {
                        let list: Vec<String> =
                            a.as_array().into_iter().flatten().map(cell).collect();
                        if list.is_empty() {
                            "dhcp".into()
                        } else {
                            list.join("+")
                        }
                    })
                    .collect();
                let node = if r["node"].is_string() {
                    cell(&r["node"])
                } else {
                    cell(&r["start_node"])
                };
                let problems: Vec<String> = r["problems"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| format!("{}: {}", cell(&p["at"]), cell(&p["message"])))
                    .collect();
                vec![cell(&r["name"]), ips.join(" "), node, problems.join("; ")]
            })
            .collect();
        table(out, &["NAME", "ADDRESSES", "NODE", "PROBLEMS"], &rows)?;
        for p in check["problems"].as_array().into_iter().flatten() {
            let level = if p["level"] == "warn" {
                "warning"
            } else {
                "error"
            };
            writeln!(out, "{level}: {}: {}", cell(&p["at"]), cell(&p["message"]))?;
        }
    }
    if check["ok"] != true {
        anyhow::bail!("the batch has problems; no VM would be created");
    }
    Ok(())
}

/// `vm create --count`: 미리 보기(`--dry-run`) 또는 묶음 Task를 보내고 진행(`3/10 web-03`)을 찍으며 기다린다.
async fn vm_batch(
    client: &Client,
    body: Value,
    dry_run: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    if dry_run {
        let check = client.post("/vm-batch-checks", &body).await?;
        return print_batch_check(out, &check, json_out);
    }
    let task = match client.post("/vm-batches", &body).await {
        Ok(task) => task,
        Err(e) => {
            if let Some(api) = e.downcast_ref::<ApiError>()
                && api.code == "vm_batch_invalid"
                && !api.details.is_null()
            {
                let _ = print_batch_check(out, &api.details, false);
            }
            return Err(e);
        }
    };
    let total = body["names"].as_array().map_or(0, Vec::len);
    let mut last = String::new();
    let result = client
        .wait_task_watch(&task, std::time::Duration::from_secs(4 * 3600), |t| {
            let stage = t["status"]["progress"]["stage"]
                .as_str()
                .unwrap_or_default();
            if !stage.is_empty() && stage != last {
                eprintln!("{stage}");
                last = stage.to_string();
            }
            Ok(())
        })
        .await;
    match result {
        Ok(_) => {
            writeln!(out, "{total} VMs created")?;
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// `vm create --dry-run`의 확인(`POST /vm-checks`)을 보낸다. 그 API가 없는 옛 서버(404 `no API at …`)와 아직 올리지 않은
/// 노드가 있는 클러스터(409 `cluster_upgrading`)는 그렇다고 알린다(리뷰 1 5 — "not found"는 VM이 없다는 뜻으로 읽힌다).
async fn post_vm_check(client: &Client, body: &Value) -> anyhow::Result<Value> {
    client.post("/vm-checks", body).await.map_err(|e| {
        let api = e.downcast_ref::<ApiError>();
        let old_server = match api {
            Some(a) => a.code == "not_found" && a.message.starts_with("no API at"),
            None => e.to_string().starts_with("404"),
        };
        if old_server {
            anyhow::anyhow!("the server does not support --dry-run (POST /vm-checks); upgrade it")
        } else if api.is_some_and(|a| a.code == "cluster_upgrading") {
            anyhow::anyhow!(
                "the cluster does not support --dry-run until every node is upgraded: {e}"
            )
        } else {
            e
        }
    })
}

/// `vm create --dry-run`의 답(`POST /vm-checks`)을 찍는다. 오류(`error`)가 있으면 `Err`(끝 코드 1).
fn print_vm_check(out: &mut dyn Write, check: &Value, json_out: bool) -> anyhow::Result<()> {
    let problems = check["problems"].as_array().cloned().unwrap_or_default();
    if json_out {
        print_json(out, check)?;
    } else {
        if !problems.is_empty() {
            let rows: Vec<Vec<String>> = problems
                .iter()
                .map(|p| {
                    let message = cell(&p["message"]);
                    let message = if p["level"] == "warn" {
                        format!("warning: {message}")
                    } else {
                        message
                    };
                    vec![cell(&p["at"]), cell(&p["code"]), message]
                })
                .collect();
            table(out, &["AT", "CODE", "MESSAGE"], &rows)?;
        }
        if check["ok"] == true {
            writeln!(
                out,
                "ok: node {}, cpu {}, machine {}",
                cell(&check["node"]),
                cell(&check["cpu_model"]),
                cell(&check["machine"])
            )?;
        }
    }
    if check["ok"] != true {
        let errors = problems.iter().filter(|p| p["level"] != "warn").count();
        anyhow::bail!("the check found {errors} problem(s); the VM would not be created");
    }
    Ok(())
}

/// `--nic`으로 받은 네트워크와 보안 그룹, SDN 주소
#[derive(Debug, Clone, PartialEq, Eq)]
struct NicArg {
    network: String,
    security_groups: Vec<String>,
    ips: Vec<std::net::IpAddr>,
    qos: NicQosArg,
}

/// NIC `qos`(계획 67 §8): 보내기·받기 속도(Mbit/s), 버스트(kbit), DSCP. 모두 없으면 `qos`를 보내지 않는다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NicQosArg {
    pub(crate) out_mbps: Option<u32>,
    pub(crate) in_mbps: Option<u32>,
    pub(crate) burst_kbit: Option<u32>,
    pub(crate) dscp: Option<u8>,
}

impl NicQosArg {
    /// 스펙의 `qos` 값(아무것도 없으면 None). 범위 검사는 서버가 한다.
    pub(crate) fn value(&self) -> Option<Value> {
        if *self == NicQosArg::default() {
            return None;
        }
        let mut q = json!({});
        for (k, v) in [
            ("out_mbps", self.out_mbps),
            ("in_mbps", self.in_mbps),
            ("burst_kbit", self.burst_kbit),
        ] {
            if let Some(v) = v {
                q[k] = json!(v);
            }
        }
        if let Some(d) = self.dscp {
            q["dscp"] = json!(d);
        }
        Some(q)
    }

    /// `KEY=N` 하나를 읽는다(`out`·`qos-out`, `in`·`qos-in`, `burst`·`qos-burst`, `dscp`). 모르는 키면 거짓
    pub(crate) fn set(&mut self, key: &str, value: &str) -> Result<bool, String> {
        let num = || {
            value
                .parse::<u32>()
                .map_err(|_| format!("{key}={value:?} is not a number"))
        };
        match key {
            "out" | "qos-out" => self.out_mbps = Some(num()?),
            "in" | "qos-in" => self.in_mbps = Some(num()?),
            "burst" | "qos-burst" => self.burst_kbit = Some(num()?),
            "dscp" => {
                self.dscp = Some(
                    value
                        .parse::<u8>()
                        .map_err(|_| format!("dscp={value:?} is not 0-63"))?,
                )
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// `vm nic-qos`의 알림 글(`out=100 in=200 dscp=46`)
    pub(crate) fn text(&self) -> String {
        let mut parts = Vec::new();
        for (k, v) in [
            ("out", self.out_mbps),
            ("in", self.in_mbps),
            ("burst", self.burst_kbit),
            ("dscp", self.dscp.map(u32::from)),
        ] {
            if let Some(v) = v {
                parts.push(format!("{k}={v}"));
            }
        }
        parts.join(" ")
    }
}

/// `lan`, `lan,sg=web+db`, `tenant,ip=10.0.0.5+fd00::5`처럼 쓴다. 그룹이 있는지와 주소가 서브넷 안인지는 API가 본다.
fn parse_nic(s: &str) -> Result<NicArg, String> {
    let bad = || {
        format!(
            "invalid nic {s:?}: use NETWORK[,sg=GROUP+GROUP][,ip=ADDRESS+ADDRESS][,qos-out=MBPS]\
             [,qos-in=MBPS][,qos-burst=KBIT][,dscp=N]"
        )
    };
    let mut parts = s.split(',');
    let network = parts.next().unwrap_or_default();
    let (mut groups, mut ips) = (None, None);
    let mut qos = NicQosArg::default();
    for part in parts {
        if let Some((k, v)) = part.split_once('=')
            && (k.starts_with("qos-") || k == "dscp")
        {
            if !qos.set(k, v)? {
                return Err(bad());
            }
            continue;
        }
        if let Some(list) = part.strip_prefix("sg=")
            && groups.is_none()
        {
            let list: Vec<String> = list.split('+').map(str::to_string).collect();
            if list.iter().any(String::is_empty) {
                return Err(bad());
            }
            groups = Some(list);
        } else if let Some(list) = part.strip_prefix("ip=")
            && ips.is_none()
        {
            let list: Vec<std::net::IpAddr> = list
                .split('+')
                .map(|a| a.parse().map_err(|_| bad()))
                .collect::<Result<_, _>>()?;
            ips = Some(list);
        } else {
            return Err(bad());
        }
    }
    if network.is_empty() {
        return Err(bad());
    }
    Ok(NicArg {
        network: network.into(),
        security_groups: groups.unwrap_or_default(),
        ips: ips.unwrap_or_default(),
        qos,
    })
}

/// `--replicate`로 받은 복제 대상
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReplicateArg {
    /// 노드 이름이나 id
    node: String,
    /// 주기 `*/N`
    schedule: String,
    pool: Option<String>,
}

/// `node2`, `node2,*/5`, `node2,*/5,pool=b`, `node2,pool=b`처럼 쓴다. 주기 문법은 서버와 같다(`*/N`, N은 1~1440분).
fn parse_replica_target(s: &str) -> Result<ReplicateArg, String> {
    let bad = || format!("invalid replication target {s:?}: use NODE[,*/N][,pool=POOL]");
    let mut parts = s.split(',');
    let node = parts.next().filter(|n| !n.is_empty()).ok_or_else(bad)?;
    let (mut schedule, mut pool) = (None, None);
    for part in parts {
        if part.starts_with("*/") && schedule.is_none() {
            parse_interval(part)?;
            schedule = Some(part.to_string());
        } else if let Some(p) = part.strip_prefix("pool=")
            && !p.is_empty()
            && pool.is_none()
        {
            pool = Some(p.to_string());
        } else {
            return Err(bad());
        }
    }
    Ok(ReplicateArg {
        node: node.into(),
        schedule: schedule.unwrap_or_else(|| DEFAULT_INTERVAL.into()),
        pool,
    })
}

/// 스펙의 `replication`: 노드 이름(또는 id)을 `nodes`(`/nodes`의 항목)에서 id로 바꾼다. 풀이 없으면 `pool`을 빼고
/// 보낸다.
fn replication_spec(targets: &[ReplicateArg], nodes: &[Value]) -> anyhow::Result<Value> {
    let items = targets
        .iter()
        .map(|t| {
            let node = nodes
                .iter()
                .find(|n| n["name"] == t.node.as_str() || n["id"] == t.node.as_str())
                .with_context(|| format!("node {} not found", t.node))?;
            let mut item = json!({ "node": node["id"], "schedule": t.schedule });
            if let Some(pool) = &t.pool {
                item["pool"] = json!(pool);
            }
            Ok(item)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(Value::Array(items))
}

/// `vm create`의 NIC 하나. 그룹이 없으면 `security_groups`를 보내지 않는다.
fn nic_body(nic: &NicArg) -> Value {
    let mut body = json!({ "network": nic.network, "model": "virtio" });
    if !nic.security_groups.is_empty() {
        body["security_groups"] = json!(nic.security_groups);
    }
    if !nic.ips.is_empty() {
        body["ips"] = json!(nic.ips);
    }
    if let Some(q) = nic.qos.value() {
        body["qos"] = q;
    }
    body
}

#[derive(Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args([
    "ha", "no_ha", "ha_state", "ha_group", "max_restart", "max_relocate", "ha_priority",
    "guest_watch", "guest_watch_mode", "no_guest_watch", "pinned", "no_pinned", "trusted_host", "sockets", "cores", "memory",
    "max_vcpus", "no_max_vcpus", "max_memory", "no_max_memory", "memory_guarantee",
    "no_memory_guarantee", "replicate", "no_replicate", "boot",
    "cloud_init", "ci_hostname", "ci_user", "ci_password_file", "ci_password_prompt",
    "ci_password_hash", "ci_ssh_keys", "ci_ip", "ci_ip6", "ci_dns", "ci_search", "ci_user_data",
    "ci_vendor_data", "no_cloud_init", "ci_no_password", "ci_clear_ssh_keys", "tpm", "secure_boot",
    "guest_agent", "agent_freeze", "agent_shutdown", "guest_agent_install", "guest_agent_kind",
    "cpu_model", "cpu_flags", "no_cpu_flags", "hardened", "confidential",
    "cpu_policy", "cpu_threads", "emulator_threads", "numa", "numa_memory", "hugepages", "gpus",
    "no_gpu", "node_group", "node_group_mode", "gpu_policy", "gpu_guest_metrics", "isolation"
])))]
struct VmSet {
    vm: String,
    /// HA VM으로 전환한다(이미 HA면 정책은 그대로, 일시 중지한 `ignored`는 `started`로). VM의 노드가 강제 차단이 활성화된 노드여야
    /// 한다. 실행 중인 VM이면 그 노드가 확인할 때까지 "보호 준비 중"이다(`vm get`의 `status.ha.protect_pending`, 계획 135 —
    /// 이전 버전 노드가 남은 클러스터에서는 정지된 VM에서만).
    #[arg(long)]
    ha: bool,
    /// HA를 비활성화한다.
    #[arg(long, conflicts_with_all = [
        "ha", "ha_state", "ha_group", "max_restart", "max_relocate", "ha_priority", "guest_watch",
        "guest_watch_mode", "no_guest_watch"
    ])]
    no_ha: bool,
    #[command(flatten)]
    policy: HaPolicy,
    /// 최적 배치가 이동하지 않는다. 실행 중이어도 된다.
    #[arg(long)]
    pinned: bool,
    /// 최적 배치가 다시 이동할 수 있다.
    #[arg(long, conflicts_with = "pinned")]
    no_pinned: bool,
    /// 신뢰된 호스트에서만 시작할지(계획 205). 실행 중이어도 되며, 지금 호스트가 신뢰되지 않으면 신뢰된 호스트로 이동한다.
    #[arg(long, value_name = "true|false")]
    trusted_host: Option<bool>,
    #[command(flatten)]
    gpu: crate::gpu::VmGpuArgs,
    /// GPU 요청을 모두 제거한다(실행 중이면 다음 시작 때 적용).
    #[arg(long, conflicts_with = "gpus")]
    no_gpu: bool,
    /// 꺼진 컨테이너를 강한 격리(자체 커널)로 전환한다. 되돌릴 수 없다.
    #[arg(long, value_parser = ["vm"])]
    isolation: Option<String>,
    /// 소켓 수. 실행 중이면 다음 재시작 때 적용한다.
    #[arg(long)]
    sockets: Option<u16>,
    /// 소켓당 코어 수. 실행 중이면 vCPU 상한 안에서 바로 변경한다(x86_64 노드).
    #[arg(long)]
    cores: Option<u16>,
    /// 메모리(MiB). 실행 중이면 메모리 상한 안에서 바로 변경한다(virtio-mem이 있는 노드).
    #[arg(long)]
    memory: Option<u32>,
    /// vCPU 상한. 실행 중이면 다음 재시작 때 적용한다.
    #[arg(long)]
    max_vcpus: Option<u16>,
    /// vCPU 상한을 제거한다(현재 수와 같음).
    #[arg(long, conflicts_with = "max_vcpus")]
    no_max_vcpus: bool,
    /// 메모리 상한(MiB). 실행 중이면 다음 재시작 때 적용한다.
    #[arg(long)]
    max_memory: Option<u32>,
    /// 메모리 상한을 제거한다(현재 메모리와 같음).
    #[arg(long, conflicts_with = "max_memory")]
    no_max_memory: bool,
    /// 보장 메모리(MiB). 노드의 메모리가 부족해도 이만큼은 회수하지 않는다. 메모리와 같으면 회수하지 않는다. 실행 중에도 바로 적용한다.
    #[arg(long)]
    memory_guarantee: Option<u32>,
    /// 보장 메모리를 기본값(메모리의 50 %)으로 되돌린다.
    #[arg(long, conflicts_with = "memory_guarantee")]
    no_memory_guarantee: bool,
    #[command(flatten)]
    cpu: CpuArgs,
    #[command(flatten)]
    numa: NumaArgs,
    /// 복제 대상 목록 전체를 이것으로 교체한다(`vm create --replicate`와 같은 형식, 세 번까지).
    #[arg(long = "replicate", value_name = "NODE[,*/N][,pool=POOL]", value_parser = parse_replica_target)]
    replicate: Vec<ReplicateArg>,
    /// 복제를 비활성화한다(복제본은 대상 노드가 삭제한다).
    #[arg(long, conflicts_with = "replicate")]
    no_replicate: bool,
    /// 부팅 순서(예: `cdrom,disk`). 목록에 없는 장치는 순서에서 제외한다. 실행 중이면 디스크 순서는 변경할 수 없고 CD-ROM
    /// 순서는 다음 재시작 때 적용한다.
    #[arg(long, value_name = "DEVICE,...")]
    boot: Option<String>,
    /// cloud-init 값. 지정한 값만 변경하고, 실행 중이면 다음 QEMU 시작(`vm reboot`) 때 적용한다.
    #[command(flatten)]
    cloud_init: Box<CloudInitArgs>,
    /// cloud-init 시드 드라이브를 분리한다(설정을 삭제한다).
    #[arg(long, conflicts_with_all = [
        "cloud_init", "ci_hostname", "ci_user", "ci_password_file", "ci_password_prompt",
        "ci_password_hash", "ci_ssh_keys", "ci_ip", "ci_ip6", "ci_dns", "ci_search", "ci_user_data",
        "ci_vendor_data", "ci_no_password", "ci_clear_ssh_keys"
    ])]
    no_cloud_init: bool,
    /// cloud-init 비밀번호를 삭제한다.
    #[arg(long, conflicts_with_all = ["ci_password_file", "ci_password_prompt", "ci_password_hash"])]
    ci_no_password: bool,
    /// cloud-init SSH 키를 모두 삭제한다(`--ci-ssh-key`가 있으면 그 키만 남긴다).
    #[arg(long)]
    ci_clear_ssh_keys: bool,
    #[command(flatten)]
    fw: FirmwareArgs,
    /// `--secure-boot`을 UEFI 변수 초기화와 함께 변경한다(UEFI 변수가 이미 있는 VM에 필요하다). 부팅 항목이 삭제된다.
    /// VM이 꺼져 있어야 한다.
    #[arg(long, requires = "secure_boot")]
    reset_uefi_vars: bool,
    /// 실행 중인 VM의 핫플러그 Task를 기다리지 않는다.
    #[arg(long)]
    no_wait: bool,
}

impl VmSet {
    /// HA 값을 바꾸는지
    fn changes_ha(&self) -> bool {
        self.ha || self.no_ha || !self.policy.is_empty()
    }

    /// 복제 대상을 바꾸는지
    fn changes_replication(&self) -> bool {
        !self.replicate.is_empty() || self.no_replicate
    }

    /// cloud-init 설정을 바꾸는지
    fn changes_cloud_init(&self) -> bool {
        self.cloud_init.wanted()
            || self.no_cloud_init
            || self.ci_no_password
            || self.ci_clear_ssh_keys
    }

    /// `vm set`만의 cloud-init 끄기·지우기
    fn cloud_init_clear(&self) -> CloudInitClear {
        CloudInitClear {
            off: self.no_cloud_init,
            password: self.ci_no_password,
            ssh_keys: self.ci_clear_ssh_keys,
        }
    }

    /// `--reset-uefi-vars`의 초기화 요청 말고 VM 수정(PUT)이 필요한지
    fn changes_spec(&self) -> bool {
        self.changes_ha()
            || self.pinned
            || self.no_pinned
            || self.trusted_host.is_some()
            || self.changes_replication()
            || self.changes_hardware()
            || self.boot.is_some()
            || self.changes_cloud_init()
            || self.fw.changes_other()
            || (self.fw.secure_boot.is_some() && !self.reset_uefi_vars)
            || self.cpu.given()
            || self.numa.given()
            || self.changes_gpu()
            || self.isolation.is_some()
    }

    /// GPU 청구·노드 그룹·GPU 정책을 바꾸는지
    fn changes_gpu(&self) -> bool {
        self.gpu.given() || self.no_gpu
    }

    /// CPU·메모리를 바꾸는지
    fn changes_hardware(&self) -> bool {
        self.sockets.is_some()
            || self.cores.is_some()
            || self.memory.is_some()
            || self.max_vcpus.is_some()
            || self.no_max_vcpus
            || self.max_memory.is_some()
            || self.no_max_memory
            || self.memory_guarantee.is_some()
            || self.no_memory_guarantee
    }
}

/// `vm set`의 수정 본문: 준 HA 값([`ha_set`])과 고정(`placement`)만 바꾼다. 고정을 풀면 `placement`를 뺀다.
fn vm_set_spec(current: &Value, args: &VmSet) -> Value {
    let ha = if args.changes_ha() {
        ha_set(&current["spec"]["ha"], args)
    } else {
        current["spec"]["ha"].clone()
    };
    let mut body = spec_update(current, "ha", ha);
    // 준 것만 바꾸고 노드 그룹(`placement.node_group`)은 그대로 둔다.
    if args.pinned || args.no_pinned || args.trusted_host.is_some() {
        let mut placement = body["spec"]["placement"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        if args.pinned || args.no_pinned {
            placement.insert("pinned".into(), json!(args.pinned));
        }
        match args.trusted_host {
            Some(true) => drop(placement.insert("trusted_host".into(), json!(true))),
            Some(false) => drop(placement.remove("trusted_host")),
            None => {}
        }
        crate::gpu::set_placement(&mut body["spec"], placement);
    }
    args.gpu.apply(&mut body["spec"]);
    if args.no_gpu
        && let Some(spec) = body["spec"].as_object_mut()
    {
        spec.remove("gpus");
    }
    let spec = &mut body["spec"];
    if let Some(isolation) = &args.isolation {
        // `nesting`은 함께 받지 않는다(자기 커널에서는 늘 된다).
        spec["container"] = json!({ "isolation": isolation });
    }
    if let Some(n) = args.sockets {
        spec["cpu"]["sockets"] = json!(n);
    }
    if let Some(n) = args.cores {
        spec["cpu"]["cores"] = json!(n);
    }
    if let Some(n) = args.max_vcpus {
        spec["cpu"]["max_vcpus"] = json!(n);
    }
    if args.no_max_vcpus
        && let Some(cpu) = spec["cpu"].as_object_mut()
    {
        cpu.remove("max_vcpus");
    }
    if let Some(n) = args.memory {
        spec["memory_mib"] = json!(n);
    }
    if let Some(n) = args.max_memory {
        spec["max_memory_mib"] = json!(n);
    }
    if args.no_max_memory
        && let Some(spec) = spec.as_object_mut()
    {
        spec.remove("max_memory_mib");
    }
    if let Some(n) = args.memory_guarantee {
        spec["memory_guarantee_mib"] = json!(n);
    }
    if args.no_memory_guarantee
        && let Some(spec) = spec.as_object_mut()
    {
        spec.remove("memory_guarantee_mib");
    }
    args.cpu.apply(spec);
    body
}

/// `vm set`의 수정 본문에 복제 대상을 넣는다: `--replicate`면 `replication`(노드 id로 바꾼 목록)으로 통째로 바꾸고,
/// `--no-replicate`면 필드를 뺀다. 둘 다 없으면 그대로다.
fn replication_set(body: &mut Value, replication: Option<&Value>, off: bool) {
    if let Some(targets) = replication {
        body["spec"]["replication"] = targets.clone();
    }
    if off && let Some(spec) = body["spec"].as_object_mut() {
        spec.remove("replication");
    }
}

/// `vm set`의 수정 본문에 부팅 순서(`--boot`)와 cloud-init(`--ci-*`, 끄기·지우기)을 넣는다. `current`는 읽은 VM,
/// `input`은 미리 읽은 비밀번호·키·파일이다.
fn media_set(
    body: &mut Value,
    current: &Value,
    args: &VmSet,
    input: &CloudInitInput,
) -> anyhow::Result<()> {
    if let Some(list) = &args.boot {
        apply_boot(&mut body["spec"], list)?;
    }
    firmware_update(&mut body["spec"], &args.fw, args.reset_uefi_vars)?;
    if args.changes_cloud_init() {
        let ci = cloud_init_update(
            &current["spec"]["cloud_init"],
            &args.cloud_init,
            input,
            args.cloud_init_clear(),
        );
        match (ci, body["spec"].as_object_mut()) {
            (Value::Null, Some(spec)) => {
                spec.remove("cloud_init");
            }
            (ci, _) => body["spec"]["cloud_init"] = ci,
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum VmDiskCmd {
    /// 볼륨을 디스크 목록 끝에 연결한다. 실행 중이면 바로 연결한다(virtio-blk만, 핫플러그 포트 8개까지).
    Add {
        vm: String,
        volume: String,
        #[arg(long, value_enum, default_value = "virtio-blk")]
        bus: DiskBus,
        /// 부팅 순서(1이 먼저). 실행 중이면 다음 부팅부터다.
        #[arg(long)]
        boot_order: Option<u8>,
        /// 실행 중인 VM의 핫플러그 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 디스크를 분리한다(볼륨은 남는다). 실행 중이면 실행 중 연결한 디스크와 scsi 디스크만 분리할 수 있다(계획 88 — 중간 순서도 가능).
    Remove {
        vm: String,
        volume: String,
        /// 실행 중인 VM의 핫플러그 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 볼륨을 연결한다(`POST /vms/{vm}/disks` — 멱등, 권한 `vm.disk`). serial·WWN을 지정하지 않으면 서버가 볼륨 id에서 생성한다.
    /// 버스를 지정하지 않으면 VM에 virtio-scsi 컨트롤러가 있으면 scsi, 아니면 virtio-blk다.
    Attach {
        vm: String,
        /// 볼륨 이름 또는 id
        volume: String,
        #[arg(long, value_enum)]
        bus: Option<AttachBus>,
        #[arg(long)]
        serial: Option<String>,
        /// NAA-5 WWN(`0x5…`, scsi만)
        #[arg(long)]
        wwn: Option<String>,
        #[arg(long)]
        read_only: bool,
        /// 실행 중인 VM의 핫플러그 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 디스크를 다른 풀로 이동한다(계획 121 — `volume move`와 같다, 실행 중인 VM이면 정지하지 않고).
    Move {
        vm: String,
        /// 디스크(볼륨 이름 또는 id)
        disk: String,
        /// 대상 풀
        #[arg(long)]
        pool: String,
        /// 이동하지 않고 계획만 표시한다.
        #[arg(long)]
        preview: bool,
        /// 이동 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 볼륨을 분리한다(`DELETE /vms/{vm}/disks/{volume}` — 멱등, 권한 `vm.disk`). 실행 중 연결한 디스크와 scsi 디스크는
    /// 중간 순서여도 분리한다.
    Detach {
        vm: String,
        /// 볼륨 이름 또는 id
        volume: String,
        /// 실행 중인 VM의 핫플러그 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
}

/// `vm disk attach`의 버스
#[derive(Clone, Copy, ValueEnum)]
enum AttachBus {
    Scsi,
    VirtioBlk,
}

/// `vm disk attach`의 본문
fn disk_attach_body(
    volume: &str,
    bus: Option<AttachBus>,
    serial: Option<&str>,
    wwn: Option<&str>,
    read_only: bool,
) -> Value {
    let mut body = json!({ "volume": volume });
    if let Some(bus) = bus {
        body["bus"] = json!(value_name(bus));
    }
    if let Some(serial) = serial {
        body["serial"] = json!(serial);
    }
    if let Some(wwn) = wwn {
        body["wwn"] = json!(wwn);
    }
    if read_only {
        body["read_only"] = json!(true);
    }
    body
}

#[derive(Subcommand)]
enum VmNicCmd {
    /// NIC를 목록 끝에 연결한다. 실행 중이면 바로 연결한다(핫플러그 포트 8개까지). `,sg=A+B`를 추가하면 그 NIC에
    /// 보안 그룹을 적용한다.
    Add {
        vm: String,
        #[arg(value_name = "NETWORK[,sg=GROUP+...][,ip=ADDRESS+...]", value_parser = parse_nic)]
        nic: NicArg,
        #[arg(long, value_enum, default_value = "virtio")]
        model: NicModel,
        /// 생략하면 서버가 할당한다.
        #[arg(long)]
        mac: Option<String>,
        /// virtio NIC의 큐 수(2~16, VM vCPU 수 이하). 생략하면 큐 1개다.
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=16))]
        queues: Option<u8>,
        /// 이 NIC가 할당된 주소 외에 송신할 수 있는 대역(계획 139-2 — 라우터·방화벽 VM, 여러 번, 16개까지). 주소 있는 NIC에만, 그
        /// 네트워크의 `network.config`가 있어야 한다.
        #[arg(long = "allowed-address", value_name = "CIDR", value_parser = parse_allowed_address)]
        allowed_address: Vec<String>,
        /// 실행 중인 VM의 핫플러그 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 기존 NIC를 변경한다(지정한 것만). 큐 수는 꺼진 VM에서만 변경한다. 허용 주소(계획 139-2 — 포트 보안이 할당된 주소 외에 추가로 허용하는
    /// 대역)는 실행 중에도 즉시 적용되고, 추가하거나 넓히려면 그 네트워크의 `network.config`가 있어야 한다.
    #[command(group(ArgGroup::new("change").required(true).multiple(true).args(["queues", "allowed_address", "no_allowed_addresses"])))]
    Set {
        vm: String,
        /// NIC 번호(0부터, `vm get`의 nics 순서)나 MAC 주소
        nic: String,
        /// virtio NIC의 큐 수(1~16, VM vCPU 수 이하). 1이면 큐 1개다.
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=16))]
        queues: Option<u8>,
        /// 송신할 수 있는 대역(여러 번, 예: `10.0.0.0/8`, `0.0.0.0/0`)
        #[arg(long = "allowed-address", value_name = "CIDR", value_parser = parse_allowed_address)]
        allowed_address: Vec<String>,
        /// 허용 주소를 모두 제거한다.
        #[arg(long, conflicts_with = "allowed_address")]
        no_allowed_addresses: bool,
    },
    /// NIC를 분리한다. 실행 중이면 실행 중 연결한 NIC만 끝에서부터 분리할 수 있다.
    Remove {
        vm: String,
        /// NIC 번호(0부터, `vm get`의 nics 순서)나 MAC 주소
        nic: String,
        /// 실행 중인 VM의 핫플러그 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
}

/// `--allowed-address` 하나: 대역(`10.0.0.0/8`, 주소만이면 /32·/128). 개수·겹침은 서버가 본다.
fn parse_allowed_address(s: &str) -> Result<String, String> {
    s.parse::<orbivisor_types::security_group::Cidr>()
        .map(|c| c.to_string())
        .map_err(|e| e.to_string())
}

/// VM 수정 본문: NIC `nic`(번호나 MAC)의 허용 주소를 `list`로 바꾼다(비면 칸을 뺀다).
fn nic_allowed_update(vm: &Value, nic: &str, list: &[String]) -> anyhow::Result<Value> {
    let mut nics = vm["spec"]["nics"].as_array().cloned().unwrap_or_default();
    let index = nic_index(vm, &nics, nic)?;
    let nic = &mut nics[index];
    match nic.as_object_mut() {
        Some(o) if list.is_empty() => {
            o.remove("allowed_addresses");
        }
        _ => nic["allowed_addresses"] = json!(list),
    }
    Ok(spec_update(vm, "nics", Value::Array(nics)))
}

/// VM 수정 본문: 볼륨 `volume`을 디스크 목록 끝에 붙인다.
fn disk_add_spec(vm: &Value, volume: &str, bus: DiskBus, boot_order: Option<u8>) -> Value {
    let mut disks = vm["spec"]["disks"].as_array().cloned().unwrap_or_default();
    disks.push(json!({ "volume": volume, "bus": value_name(bus), "boot_order": boot_order }));
    spec_update(vm, "disks", Value::Array(disks))
}

/// VM 수정 본문: 볼륨 `volume`의 디스크를 뺀다.
fn disk_remove_spec(vm: &Value, volume: &str) -> anyhow::Result<Value> {
    let mut disks = vm["spec"]["disks"].as_array().cloned().unwrap_or_default();
    let Some(i) = disks.iter().position(|d| d["volume"] == volume) else {
        bail!("VM {} has no disk on volume {volume}", cell(&vm["name"]));
    };
    disks.remove(i);
    Ok(spec_update(vm, "disks", Value::Array(disks)))
}

/// VM 수정 본문: NIC를 목록 끝에 붙인다. MAC을 주지 않으면 서버가 정한다. 큐 수(계획 139-1)는 둘 이상일 때만 싣는다.
fn nic_add_spec(
    vm: &Value,
    nic: &NicArg,
    model: NicModel,
    mac: Option<&str>,
    queues: Option<u8>,
) -> Value {
    let mut body = nic_body(nic);
    body["model"] = json!(value_name(model));
    if let Some(mac) = mac {
        body["mac"] = json!(mac);
    }
    if let Some(q) = queues.filter(|&q| q > 1) {
        body["queues"] = json!(q);
    }
    let mut nics = vm["spec"]["nics"].as_array().cloned().unwrap_or_default();
    nics.push(body);
    spec_update(vm, "nics", Value::Array(nics))
}

/// VM 수정 본문: 번호(0부터)나 MAC(대소문자 무시)으로 찾은 NIC의 큐 수를 `queues`로 둔다(1이면 칸을 지운다 — 계획 139-1).
fn nic_queues_spec(vm: &Value, nic: &str, queues: u8) -> anyhow::Result<Value> {
    let mut nics = vm["spec"]["nics"].as_array().cloned().unwrap_or_default();
    let index = nic_index(vm, &nics, nic)?;
    let entry = nics[index]
        .as_object_mut()
        .context("NIC entry is not an object")?;
    if queues > 1 {
        entry.insert("queues".into(), json!(queues));
    } else {
        entry.remove("queues");
    }
    Ok(spec_update(vm, "nics", Value::Array(nics)))
}

/// VM 수정 본문: 번호(0부터)나 MAC(대소문자 무시)으로 찾은 NIC를 뺀다.
fn nic_remove_spec(vm: &Value, nic: &str) -> anyhow::Result<Value> {
    let mut nics = vm["spec"]["nics"].as_array().cloned().unwrap_or_default();
    let index = nic_index(vm, &nics, nic)?;
    nics.remove(index);
    Ok(spec_update(vm, "nics", Value::Array(nics)))
}

/// 번호(0부터)나 MAC(대소문자 무시)으로 VM `vm`의 NIC `nics` 가운데 하나를 찾는다.
fn nic_index(vm: &Value, nics: &[Value], nic: &str) -> anyhow::Result<usize> {
    let name = cell(&vm["name"]);
    let index = match nic.parse::<usize>() {
        Ok(i) if i < nics.len() => i,
        Ok(i) => bail!(
            "VM {name} has no NIC {i} ({} NICs, numbered from 0)",
            nics.len()
        ),
        Err(_) => nics
            .iter()
            .position(|n| {
                n["mac"]
                    .as_str()
                    .is_some_and(|mac| mac.eq_ignore_ascii_case(nic))
            })
            .with_context(|| format!("VM {name} has no NIC with MAC {nic}"))?,
    };
    Ok(index)
}

/// `vm get`의 실행 중 하드웨어 줄: `hardware: vcpus 4/8, memory 4096/16384 MiB, hotplug ports 2/8 used`.
/// 꺼진 VM(기록 없음)은 `None`이다.
fn hardware_line(vm: &Value) -> Option<String> {
    let hw = &vm["status"]["hardware"];
    if hw.is_null() {
        return None;
    }
    let layout = &hw["layout"];
    if layout.is_null() {
        return Some("hardware: no hotplug (started without it)".into());
    }
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let cpu = &hw["cpu"];
    let max_vcpus = match cpu["max_vcpus"].as_u64() {
        Some(max) => max,
        None => cpu["sockets"].as_u64().unwrap_or(1) * n(&cpu["cores"]),
    };
    let used = [&layout["disk_ports"], &layout["nic_ports"]]
        .iter()
        .map(|p| p.as_array().map_or(0, Vec::len))
        .sum::<usize>();
    Some(format!(
        "hardware: vcpus {}/{max_vcpus}, memory {}/{} MiB, hotplug ports {used}/{} used",
        n(&layout["vcpus"]),
        n(&hw["memory_mib"]) + n(&layout["plugged_mib"]),
        n(&layout["max_memory_mib"]),
        n(&layout["ports"]),
    ))
}

/// 다음 재시작 때 적용할 변경마다 한 줄: `  memory_mib: 4096 -> 8192 (unsupported: this node has no virtio-mem)`
fn pending_lines(vm: &Value) -> Vec<String> {
    let pending = vm["status"]["hardware"]["pending"].as_array();
    pending
        .into_iter()
        .flatten()
        .map(|p| {
            let reason = match p["detail"].as_str() {
                Some(detail) => format!("{}: {detail}", cell(&p["reason"])),
                None => cell(&p["reason"]),
            };
            format!(
                "  {}: {} -> {} ({reason})",
                cell(&p["field"]),
                cell(&p["running"]),
                cell(&p["wanted"])
            )
        })
        .collect()
}

/// 하드웨어를 바꾼 뒤: PUT이 핫플러그 Task(`task`)를 만들었으면 기다려 바로 적용됐는지나 다음 재시작 때 적용할
/// 것을 알린다. Task가 없으면(꺼진 VM, 하드웨어가 그대로) 기다리지 않고 `done`만 알린다. Task가 실패하면 그 이유로
/// 실패한다.
pub(crate) async fn hotplug_result(
    client: &Client,
    vm: &str,
    task: Option<String>,
    no_wait: bool,
    done: &str,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let Some(id) = task else {
        writeln!(out, "{done}")?;
        return Ok(());
    };
    if no_wait {
        writeln!(out, "{done}")?;
        writeln!(out, "vm {vm}: hotplug task {id} started")?;
        return Ok(());
    }
    client.wait_task(&json!({ "id": id })).await?;
    writeln!(out, "{done}")?;
    let current = client.get(&format!("/vms/{}", seg(vm))).await?;
    let pending = pending_lines(&current);
    if pending.is_empty() {
        writeln!(out, "vm {vm}: applied while running")?;
    } else {
        writeln!(out, "vm {vm}: pending until restart:")?;
        for line in pending {
            writeln!(out, "{line}")?;
        }
    }
    Ok(())
}

/// `vm set`의 새 `ha`: `--no-ha`면 끔, 정책 값이 없으면(`--ha`만) 이미 HA인 정책은 그대로 두고 아니면 `true`,
/// 정책 값이 있으면 지금 정책에 그 값만 바꾼다. `--ha`는 잠시 끈(`ignored`) 정책을 `started`로 다시 켠다.
fn ha_set(current: &Value, args: &VmSet) -> Value {
    let mut ha = if args.no_ha {
        json!(false)
    } else if args.policy.is_empty() && current.is_object() {
        current.clone()
    } else if args.policy.is_empty() {
        json!(true)
    } else {
        args.policy.apply(current)
    };
    if args.ha && args.policy.ha_state.is_none() && ha["state"] == "ignored" {
        ha["state"] = json!("started");
    }
    ha
}

#[derive(Subcommand)]
enum SnapshotCmd {
    /// 스냅샷을 생성한다. 실행 중인 VM은 기본으로 메모리 상태까지 포함한다.
    Create {
        vm: String,
        name: String,
        #[arg(long)]
        description: Option<String>,
        /// 메모리 상태 없이 디스크만 포함한다.
        #[arg(long)]
        no_memory: bool,
    },
    /// 스냅샷을 트리로 표시한다. `*`가 VM의 현재 위치다.
    List {
        vm: String,
    },
    /// VM을 스냅샷 시점으로 복원한다. 실행 중이면 정지한다. 메모리 스냅샷이면 그 상태로 다시 시작한다.
    Revert {
        vm: String,
        name: String,
    },
    Delete {
        vm: String,
        name: String,
    },
    /// 예약 스냅샷을 설정하거나 비활성화한다. 옵션이 없으면 현재 예약과 마지막 예약 오류를 표시한다.
    Schedule(ScheduleArgs),
}

#[derive(Clone, Copy, ValueEnum)]
enum Every {
    Hourly,
    Daily,
    Weekly,
}

#[derive(Args)]
struct ScheduleArgs {
    vm: String,
    /// 스냅샷을 생성하는 주기
    #[arg(long, value_enum, requires = "keep")]
    every: Option<Every>,
    /// 보존할 예약 스냅샷 수(1-100). 초과하면 오래된 것부터 삭제한다.
    #[arg(long, requires = "every")]
    keep: Option<u32>,
    /// 실행 중이면 메모리 상태도 포함한다.
    #[arg(long, requires = "every")]
    memory: bool,
    /// 생성할 시각 `HH:MM`(UTC, 매일·매주만). 생략하면 마지막 예약 스냅샷에서 주기가 지났을 때 생성한다.
    #[arg(long, requires = "every")]
    at: Option<String>,
    /// 매주 생성할 요일(쉼표로 구분, UTC)
    #[arg(long, value_enum, value_delimiter = ',', requires = "at")]
    days: Vec<Day>,
    /// 예약을 비활성화한다. 이미 생성한 스냅샷은 남는다.
    #[arg(long, conflicts_with_all = ["every", "keep", "memory", "at"])]
    off: bool,
}

/// 설정할 예약(`snapshot_schedule` 값). 주기를 주지 않았으면 `None`이다.
fn schedule_value(args: &ScheduleArgs) -> Option<Value> {
    let (every, keep) = args.every.zip(args.keep)?;
    let mut schedule = json!({ "every": value_name(every), "keep": keep, "memory": args.memory });
    if let Some(at) = &args.at {
        schedule["time"] = json!({ "at": at, "days": days_value(&args.days) });
    }
    Some(schedule)
}

#[derive(Subcommand)]
enum BackupCmd {
    /// VM을 백업한다. 실행 중이면 디스크를 잠깐 스냅샷한 시점의 상태(crash-consistent)를 저장한다(저장소는 fleecing).
    #[command(group(ArgGroup::new("target").required(true).args(["pool", "store"])))]
    Create {
        vm: String,
        /// 백업 풀(`pool set NAME --backups true`로 표시한 풀)
        #[arg(long)]
        pool: Option<String>,
        /// 백업 저장소(계획 68 — 중복 제거·암호화·S3)
        #[arg(long)]
        store: Option<String>,
        /// 생략하면 `{VM 이름}-{yyyymmdd-HHMMSS}`(UTC)다.
        #[arg(long)]
        name: Option<String>,
        /// 가능하면 증분으로(같은 풀의 직전 백업을 부모로 변경된 블록만) 백업한다. 불가능하면
        /// 전체로 하고 그 이유를 표시한다.
        #[arg(long)]
        incremental: bool,
    },
    /// 백업 목록. 삭제된 VM의 백업도 표시한다.
    List {
        /// 이 VM(이름이나 id)의 백업만. 삭제된 VM은 백업에 남은 이름으로 검색한다.
        #[arg(long)]
        vm: Option<String>,
    },
    /// 백업(JSON). 증분 백업은 `chain`에 전체 백업부터 이 백업까지의 이름과 체인 파일 크기의 합, 원격
    /// 사본마다 체인의 백업 중 몇 개가 원격에 있는지(`replicas`의 "k of n copied")를 추가한다.
    Get { backup: String },
    /// 백업 파일과 기록을 삭제한다. 실패한 백업도 삭제한다.
    Delete {
        backup: String,
        /// 파일을 삭제할 노드가 없으면 기록만 삭제한다(파일은 백업 풀에 남는다).
        #[arg(long)]
        force: bool,
    },
    /// VM 하나의 백업을 최신 것부터 판정하고(정상·의심 이후·의심·검증 실패·부팅 실패·체인 손상) 권장 복구 지점을 표시한다
    /// (계획 108). 의심 백업이 있으면 그보다 앞선 백업만 권장한다. `--check`면 권장 지점부터 정상 후보로 복구 테스트를
    /// 시작한다(최신 것부터 차례로, 처음 통과한 것에서 중지).
    RecoveryPoints {
        /// VM 이름이나 id(삭제된 VM은 백업에 남은 이름)
        vm: String,
        /// 이 시각(RFC 3339) 이후의 백업은 의심 이후로 간주한다(공격 시각을 알 때).
        #[arg(long, value_name = "RFC3339", value_parser = crate::vmware::parse_time)]
        before: Option<u64>,
        /// 권장 지점부터 후보로 복구 테스트를 시작한다(`--pool`이 있어야 한다).
        #[arg(long, requires = "pool")]
        check: bool,
        /// `--check`의 후보 수(1~5)
        #[arg(long, default_value_t = crate::recovery_check::default_count(), requires = "check",
              value_parser = clap::value_parser!(u8).range(1..=5))]
        count: u8,
        #[command(flatten)]
        args: crate::recovery_check::CheckArgs,
    },
    /// 부팅 검증(계획 108): 백업을 외부와 격리된 버블 네트워크에 새 VM으로 복원해 시작하고(실행 유지·게스트 에이전트·주소),
    /// 결과를 백업에 기록한 뒤(`backup list`의 BOOT) 정리한다.
    Check {
        backup: String,
        #[command(flatten)]
        args: crate::recovery_check::CheckArgs,
    },
    /// 백업에서 새 VM(꺼짐)을 생성한다. 디스크는 새 볼륨에 복사하고 NIC는 새 MAC을 할당받는다.
    Restore {
        backup: String,
        /// 새 VM 이름(`--isolated`면 지정하지 않는다 — 테스트 VM 이름은 서버가 정한다)
        #[arg(long, required_unless_present = "isolated")]
        name: Option<String>,
        /// 새 디스크를 저장할 풀
        #[arg(long)]
        pool: String,
        /// 복원을 실행할 노드(이름이나 id). 생략하면 백업 풀과 대상 풀을 함께 사용할 수 있는 노드다.
        #[arg(long)]
        node: Option<String>,
        /// 라이브 복원: 새 VM을 즉시 시작하고 디스크는 백그라운드에서 복사한다(`vm live-restore status`로 확인한다).
        #[arg(long)]
        live: bool,
        /// 라이브 복원이 복사와 전환을 완료할 때까지 기다린다(일반 복원은 항상 기다린다).
        #[arg(long, requires = "live")]
        wait: bool,
        #[command(flatten)]
        map: crate::media::RestoreMapArgs,
        /// 격리 복원(계획 108): 외부와 격리된 버블 네트워크(또는 `--network`로 선택한 격리 네트워크)에서 VM을 실행 상태로 유지하는 복구
        /// 테스트를 시작한다. 부팅을 확인한 VM을 콘솔로 점검하고 `recovery-check promote`(운영으로 전환)나 `cleanup`을 한다.
        #[arg(long, conflicts_with_all = ["name", "live"])]
        isolated: bool,
    },
    /// 저장소 백업을 지금 검증한다(청크를 읽어 대조).
    Verify {
        backup: String,
        /// 완료될 때까지 기다리고 결과를 표시한다.
        #[arg(long)]
        wait: bool,
    },
    /// 기존 풀 백업을 백업 저장소로 변환한다(체인 포함). 원본은 남는다.
    #[command(group(ArgGroup::new("what").required(true).args(["backup", "all_in_pool"])))]
    Convert {
        backup: Option<String>,
        /// 이 백업 풀의 ready 백업을 생성된 순서로 하나씩
        #[arg(long, value_name = "POOL")]
        all_in_pool: Option<String>,
        #[arg(long)]
        store: String,
    },
    /// 저장소 백업을 다른 저장소로 복사한다(대상에 없는 청크만).
    Copy {
        backup: String,
        #[arg(long)]
        store: String,
        #[arg(long)]
        wait: bool,
    },
    /// 백업을 잠근다(계획 78, admin): 잠금이 만료될 때까지 누구도(관리자도) 백업을 삭제하거나 잠금을 앞당길 수 없다. 늘리기만
    /// 되고 해제할 수 없다. 저장소·풀의 잠금 정책보다 짧게는 설정할 수 없다.
    #[command(group(ArgGroup::new("how").required(true).args(["days", "until"])))]
    Lock {
        backup: String,
        /// 지금부터 이 일수(1~3650)
        #[arg(long, value_name = "N")]
        days: Option<u32>,
        /// 이 시각(RFC 3339)까지
        #[arg(long, value_name = "RFC3339", value_parser = crate::vmware::parse_time)]
        until: Option<u64>,
        /// 확인: 백업 이름을 다시 입력한다(잠금은 되돌릴 수 없다).
        #[arg(long, value_name = "NAME")]
        confirm: String,
    },
    /// 의심 백업(계획 78 — 변경량·압축률이 평소와 크게 다름)을 오탐으로 표시한다(admin): 경보가 해제되고 다음 판정의 기준에
    /// 다시 포함된다. 자동으로 설정된 잠금은 그대로다.
    DismissSuspicion { backup: String },
    /// 파일 단위 복원(계획 69): 백업을 도우미 VM에 연결한 세션으로 파일을 탐색하고 다운로드한다(`backup.file_restore`).
    Files {
        #[command(subcommand)]
        cmd: crate::file_restore::FilesCmd,
    },
    /// 백업을 원격 클러스터(`remote add`로 등록)의 백업 풀에 사본으로 전송한다. 원격 측 토큰 소유자는
    /// operator 이상이어야 한다.
    Replicate {
        backup: String,
        /// 원격 이름
        #[arg(long)]
        remote: String,
        /// 원격의 백업 풀
        #[arg(long)]
        pool: String,
        /// 복제 Task가 완료될 때까지 기다린다.
        #[arg(long)]
        wait: bool,
    },
}

#[derive(Subcommand)]
enum BackupJobCmd {
    /// 백업 작업을 생성한다. 지정한 요일의 시각(UTC)에 선택한 VM들을 백업하고 보존 규칙에 맞지 않는 이전
    /// 백업을 삭제한다.
    Create(BackupJobCreate),
    List,
    Get {
        job: String,
    },
    /// 지정한 값만 변경한다. 일정이나 보존 규칙의 일부만 지정하면 나머지는 현재 값을 유지한다.
    Set(BackupJobSet),
    /// 작업만 삭제한다. 작업이 생성한 백업은 남는다.
    Delete {
        job: String,
    },
    /// 지금 실행한다. 리더의 스케줄러가 다음 차례에 시작하며 완료를 기다리지 않는다.
    Run {
        job: String,
    },
}

/// 백업할 VM 선택. 3개 중 하나만 지정한다.
#[derive(Args)]
pub(crate) struct VmsArgs {
    /// 모든 VM
    #[arg(long)]
    all: bool,
    /// 이 이름의 VM(여러 번 지정할 수 있다)
    #[arg(long = "vm", value_name = "NAME")]
    vms: Vec<String>,
    /// 이 레이블을 모두 가진 VM(여러 번 지정할 수 있다)
    #[arg(long = "label", value_name = "KEY=VALUE", value_parser = parse_label)]
    labels: Vec<(String, String)>,
}

/// 보존 규칙. 모두 0이면 삭제하지 않는다.
#[derive(Args)]
pub(crate) struct KeepArgs {
    /// 최신 N개를 보존한다.
    #[arg(long, value_name = "N")]
    keep_last: Option<u32>,
    /// 그다음 하루(UTC)마다 최신 백업 하나씩 N일
    #[arg(long, value_name = "N")]
    keep_daily: Option<u32>,
    /// 그다음 ISO 주마다 최신 백업 하나씩 N주
    #[arg(long, value_name = "N")]
    keep_weekly: Option<u32>,
    /// 그다음 달마다 최신 백업 하나씩 N달
    #[arg(long, value_name = "N")]
    keep_monthly: Option<u32>,
}

impl KeepArgs {
    pub(crate) fn given(&self) -> bool {
        self.keep_last.is_some()
            || self.keep_daily.is_some()
            || self.keep_weekly.is_some()
            || self.keep_monthly.is_some()
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

#[derive(Args)]
#[command(group(ArgGroup::new("selector").required(true).args(["all", "vms", "labels"])))]
#[command(group(ArgGroup::new("target").required(true).args(["pool", "store"])))]
struct BackupJobCreate {
    name: String,
    /// 백업 풀(`pool set NAME --backups true`로 표시한 풀)
    #[arg(long)]
    pool: Option<String>,
    /// 백업 저장소(계획 68)
    #[arg(long)]
    store: Option<String>,
    /// 작업의 백업을 이 저장소에도 복사한다(저장소 작업만, 보존은 `--copy-keep-*`, 없으면 작업의 보존)
    #[arg(long, value_name = "STORE", requires = "store")]
    copy_to: Option<String>,
    #[command(flatten)]
    copy_keep: CopyKeepArgs,
    #[command(flatten)]
    vms: VmsArgs,
    /// 실행 시각(UTC)
    #[arg(long, value_name = "HH:MM")]
    at: String,
    /// 실행할 요일(쉼표로 구분). 생략하면 매일.
    #[arg(long, value_enum, value_delimiter = ',', value_name = "mon,tue,...")]
    days: Vec<Day>,
    #[command(flatten)]
    keep: KeepArgs,
    /// 예약 실행을 비활성화한 상태로 생성한다.
    #[arg(long)]
    disabled: bool,
    /// 작업이 생성한 백업을 원격의 백업 풀에 사본으로 전송한다.
    #[arg(long, value_name = "REMOTE/POOL", value_parser = parse_replicate)]
    replicate: Option<Value>,
    /// 1 이상이면 가능할 때 증분으로 백업하고, 체인의 증분이 N개가 되면 다음은 전체다. 0이면 항상 전체.
    #[arg(long, value_name = "N")]
    full_every: Option<u32>,
}

#[derive(Args)]
#[command(group(ArgGroup::new("selector").args(["all", "vms", "labels"])))]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args([
    "all", "vms", "labels", "pool", "at", "days",
    "keep_last", "keep_daily", "keep_weekly", "keep_monthly", "enabled",
    "replicate", "no_replicate", "full_every", "store", "copy_to", "no_copy",
])))]
struct BackupJobSet {
    job: String,
    #[arg(long)]
    pool: Option<String>,
    #[command(flatten)]
    vms: VmsArgs,
    /// 실행 시각(UTC)
    #[arg(long, value_name = "HH:MM")]
    at: Option<String>,
    /// 실행할 요일(쉼표로 구분). 모든 요일을 지정하면 매일이다.
    #[arg(long, value_enum, value_delimiter = ',', value_name = "mon,tue,...")]
    days: Vec<Day>,
    #[command(flatten)]
    keep: KeepArgs,
    /// 백업 저장소로 전환한다(그 뒤의 백업만 — 풀의 백업은 보존 규칙대로 줄어든다).
    #[arg(long, conflicts_with = "pool")]
    store: Option<String>,
    /// 복사본을 전송할 저장소(보존은 `--copy-keep-*`)
    #[arg(long, value_name = "STORE", conflicts_with = "no_copy")]
    copy_to: Option<String>,
    #[command(flatten)]
    copy_keep: CopyKeepArgs,
    /// 복사본 전송을 비활성화한다(이미 생성한 복사본은 남는다).
    #[arg(long)]
    no_copy: bool,
    /// 예약 실행을 활성화하거나(다음 실행 시각을 지금부터 다시 정한다) 비활성화한다. 진행 중인 실행은 끝까지 완료한다.
    #[arg(long, value_name = "true|false")]
    enabled: Option<bool>,
    /// 작업이 생성한 백업을 원격의 백업 풀에 사본으로 전송한다.
    #[arg(long, value_name = "REMOTE/POOL", value_parser = parse_replicate, conflicts_with = "no_replicate")]
    replicate: Option<Value>,
    /// 원격 복제를 비활성화한다. 이미 전송한 사본은 유지된다.
    #[arg(long)]
    no_replicate: bool,
    /// 1 이상이면 가능할 때 증분으로 백업하고, 체인의 증분이 N개가 되면 다음은 전체 백업이다. 0이면 항상 전체 백업.
    #[arg(long, value_name = "N")]
    full_every: Option<u32>,
}

/// 복사본의 보존 규칙(없으면 작업의 보존)
#[derive(Args)]
struct CopyKeepArgs {
    #[arg(long, value_name = "N")]
    copy_keep_last: Option<u32>,
    #[arg(long, value_name = "N")]
    copy_keep_daily: Option<u32>,
    #[arg(long, value_name = "N")]
    copy_keep_weekly: Option<u32>,
    #[arg(long, value_name = "N")]
    copy_keep_monthly: Option<u32>,
}

/// `copy_to` 값(`{ store, keep? }`)
fn copy_to_value(store: &str, k: &CopyKeepArgs) -> Value {
    let mut v = json!({ "store": store });
    if k.copy_keep_last.is_some()
        || k.copy_keep_daily.is_some()
        || k.copy_keep_weekly.is_some()
        || k.copy_keep_monthly.is_some()
    {
        v["keep"] = json!({
            "last": k.copy_keep_last.unwrap_or(0),
            "daily": k.copy_keep_daily.unwrap_or(0),
            "weekly": k.copy_keep_weekly.unwrap_or(0),
            "monthly": k.copy_keep_monthly.unwrap_or(0),
        });
    }
    v
}

/// `--replicate`의 `REMOTE/POOL`을 `replicate` 값(`{ remote, pool }`)으로
fn parse_replicate(s: &str) -> Result<Value, String> {
    match s.split_once('/') {
        Some((remote, pool)) if !remote.is_empty() && !pool.is_empty() && !pool.contains('/') => {
            Ok(json!({ "remote": remote, "pool": pool }))
        }
        _ => Err(format!("invalid target {s:?}: use REMOTE/POOL")),
    }
}

/// `--label`의 `KEY=VALUE`. 값에는 `=`가 있어도 된다.
fn parse_label(s: &str) -> Result<(String, String), String> {
    match s.split_once('=') {
        Some((key, value)) if !key.is_empty() => Ok((key.into(), value.into())),
        _ => Err(format!("invalid label {s:?}: use KEY=VALUE")),
    }
}

/// VM 고르기(`vms` 값). 주지 않았으면 `None`이다.
pub(crate) fn vms_value(args: &VmsArgs) -> Option<Value> {
    if args.all {
        Some(json!({ "all": true }))
    } else if !args.vms.is_empty() {
        Some(json!({ "names": args.vms }))
    } else if !args.labels.is_empty() {
        let labels: serde_json::Map<String, Value> = args
            .labels
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        Some(json!({ "labels": labels }))
    } else {
        None
    }
}

pub(crate) fn days_value(days: &[Day]) -> Value {
    json!(days.iter().map(|d| value_name(*d)).collect::<Vec<_>>())
}

/// 보존 규칙(`keep` 값). 주지 않은 단위는 `current`의 값, 거기도 없으면 0이다.
pub(crate) fn keep_value(args: &KeepArgs, current: &Value) -> Value {
    let pick = |arg: Option<u32>, field: &str| {
        arg.map_or_else(|| current[field].as_u64().unwrap_or(0), u64::from)
    };
    json!({
        "last": pick(args.keep_last, "last"),
        "daily": pick(args.keep_daily, "daily"),
        "weekly": pick(args.keep_weekly, "weekly"),
        "monthly": pick(args.keep_monthly, "monthly"),
    })
}

/// `backup-job create`의 요청 본문
fn backup_job_create_body(args: &BackupJobCreate) -> Value {
    let mut body = json!({
        "name": args.name,
        "spec": {
            "vms": vms_value(&args.vms),
            "schedule": { "at": args.at, "days": days_value(&args.days) },
            "keep": keep_value(&args.keep, &Value::Null),
            "enabled": !args.disabled,
        }
    });
    // 풀 작업은 지금과 같은 본문이다(옛 서버는 모르는 필드를 거절한다).
    match (&args.pool, &args.store) {
        (Some(pool), _) => body["spec"]["pool"] = json!(pool),
        (None, Some(store)) => body["spec"]["store"] = json!(store),
        (None, None) => {}
    }
    if let Some(copy) = &args.copy_to {
        body["spec"]["copy_to"] = copy_to_value(copy, &args.copy_keep);
    }
    // 복제하지 않으면 보내지 않는다(옛 서버는 모르는 필드를 거절한다).
    if let Some(replicate) = &args.replicate {
        body["spec"]["replicate"] = replicate.clone();
    }
    // 주지 않으면 보내지 않는다(옛 서버는 모르는 필드를 거절한다).
    if let Some(full_every) = args.full_every {
        body["spec"]["full_every"] = json!(full_every);
    }
    body
}

/// `backup-job set`의 요청 본문(`PATCH /backup-jobs/{key}`). 준 값만 보낸다. 서버는 일정과 보존
/// 규칙을 통째로 바꾸므로 그 일부만 주었으면 나머지는 읽은 작업(`current`)의 값으로 채운다.
fn backup_job_set_body(args: &BackupJobSet, current: &Value) -> Value {
    let mut body = json!({});
    if let Some(vms) = vms_value(&args.vms) {
        body["vms"] = vms;
    }
    if let Some(pool) = &args.pool {
        body["pool"] = json!(pool);
    }
    let schedule = &current["spec"]["schedule"];
    if args.at.is_some() || !args.days.is_empty() {
        body["schedule"] = json!({
            "at": args.at.as_ref().map_or_else(|| schedule["at"].clone(), |at| json!(at)),
            "days": if args.days.is_empty() {
                schedule["days"].as_array().map_or_else(|| json!([]), |d| json!(d))
            } else {
                days_value(&args.days)
            },
        });
    }
    if args.keep.given() {
        body["keep"] = keep_value(&args.keep, &current["spec"]["keep"]);
    }
    if let Some(enabled) = args.enabled {
        body["enabled"] = json!(enabled);
    }
    // `null`은 복제를 끈다(생략하면 그대로).
    if let Some(replicate) = &args.replicate {
        body["replicate"] = replicate.clone();
    } else if args.no_replicate {
        body["replicate"] = Value::Null;
    }
    if let Some(full_every) = args.full_every {
        body["full_every"] = json!(full_every);
    }
    if let Some(store) = &args.store {
        body["store"] = json!(store);
    }
    if let Some(copy) = &args.copy_to {
        body["copy_to"] = copy_to_value(copy, &args.copy_keep);
    } else if args.no_copy {
        body["copy_to"] = Value::Null;
    }
    body
}

#[derive(Subcommand)]
enum HaGroupCmd {
    List,
    Get {
        group: String,
    },
    /// HA 그룹을 생성한다. HA VM은 `ha.group`으로 지정하고, 우선순위가 큰 노드에 먼저 배치된다.
    Create {
        name: String,
        /// 그룹 노드와 우선순위(0~1000, 클수록 먼저, 기본 0). 여러 번 지정할 수 있다.
        #[arg(long = "node", value_name = "NAME[:PRIORITY]", required_unless_present = "node_group",
              conflicts_with = "node_group", value_parser = parse_group_node)]
        nodes: Vec<Value>,
        /// 노드 목록 대신 이 노드 그룹의 멤버(계획 94 — 우선순위는 모두 0)
        #[arg(long, value_name = "GROUP")]
        node_group: Option<String>,
        /// 그룹 외부 노드에는 배치하지 않는다.
        #[arg(long)]
        restricted: bool,
        /// 우선순위가 더 높은 노드가 복귀해도 페일백하지 않는다.
        #[arg(long)]
        nofailback: bool,
    },
    /// 지정한 값만 변경한다. `--node`를 지정하면 노드 목록 전체를 변경한다.
    Set(HaGroupSet),
    /// 그룹을 삭제한다. 그룹을 사용하는 VM이 없어야 한다.
    Delete {
        group: String,
    },
}

#[derive(Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args(["nodes", "node_group", "restricted", "nofailback"])))]
struct HaGroupSet {
    group: String,
    /// 그룹 노드와 우선순위(여러 번 지정 가능). 지정하면 노드 목록 전체를 변경한다(노드 그룹 대신).
    #[arg(long = "node", value_name = "NAME[:PRIORITY]", value_parser = parse_group_node, conflicts_with = "node_group")]
    nodes: Vec<Value>,
    /// 노드 목록 대신 이 노드 그룹의 멤버(계획 94)
    #[arg(long, value_name = "GROUP")]
    node_group: Option<String>,
    #[arg(long, value_name = "true|false")]
    restricted: Option<bool>,
    #[arg(long, value_name = "true|false")]
    nofailback: Option<bool>,
}

/// `--node`의 `NAME[:PRIORITY]`를 그룹 노드 값(`{ node, priority }`)으로
fn parse_group_node(s: &str) -> Result<Value, String> {
    let (node, priority) = match s.split_once(':') {
        Some((node, priority)) => (
            node,
            priority
                .parse::<u32>()
                .map_err(|_| format!("invalid priority in {s:?}: use NAME[:PRIORITY]"))?,
        ),
        None => (s, 0),
    };
    if node.is_empty() {
        return Err(format!("invalid node {s:?}: use NAME[:PRIORITY]"));
    }
    Ok(json!({ "node": node, "priority": priority }))
}

/// `ha-group set`의 새 spec: 준 값만 `current`(읽은 그룹)에서 바꾼다.
fn ha_group_set_spec(args: &HaGroupSet, current: &Value) -> Value {
    let mut spec = current["spec"].clone();
    if !args.nodes.is_empty() {
        spec["nodes"] = json!(args.nodes);
        if let Some(obj) = spec.as_object_mut() {
            obj.remove("node_group");
        }
    }
    if let Some(group) = &args.node_group {
        spec["nodes"] = json!([]);
        spec["node_group"] = json!(group);
    }
    if let Some(restricted) = args.restricted {
        spec["restricted"] = json!(restricted);
    }
    if let Some(nofailback) = args.nofailback {
        spec["nofailback"] = json!(nofailback);
    }
    spec
}

/// `ha-group list`의 열
const HA_GROUP_HEADERS: &[&str] = &["NAME", "NODES", "RESTRICTED", "NOFAILBACK"];

/// `ha-group list`의 한 행. 노드는 `이름:우선순위`.
fn ha_group_row(g: &Value) -> Vec<String> {
    let nodes: Vec<String> = g["spec"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|n| {
            format!(
                "{}:{}",
                cell(&n["node"]),
                n["priority"].as_u64().unwrap_or(0)
            )
        })
        .collect();
    vec![
        cell(&g["name"]),
        match g["spec"]["node_group"].as_str() {
            Some(group) => format!("group:{group}"),
            None => nodes.join(","),
        },
        cell(&g["spec"]["restricted"]),
        cell(&g["spec"]["nofailback"]),
    ]
}

#[derive(Subcommand)]
enum HaCheckCmd {
    List,
    Get {
        check: String,
    },
    /// HA 검사를 생성한다. 노드가 5초마다 대상을 검사하고, `--grace`초 넘게 실패하면 리더가 `--on-fail`대로
    /// 대응한다(기본: storage → restart-elsewhere, vm → migrate, management·node → warn). 대상 대신 `--when`으로
    /// 다중 조건을 지정한다(계획 82 — `'power_off or (link(bond0) and pool(ceph-rbd))'`). 위험 대응(fence·restart-elsewhere)은
    /// `--observe`로 먼저 관찰하기를 권장한다.
    #[command(alias = "add")]
    Create(Box<HaCheckCreate>),
    /// 지정한 값만 변경한다. 대상(`--link`·`--ping`·`--pool`·`--when`)을 지정하면 대상 전체를, `--node`를 지정하면
    /// 노드별 대상 전체를 변경한다.
    Set(Box<HaCheckSet>),
    Delete {
        check: String,
    },
    /// 다중 조건을 저장하지 않고 현재 값으로 평가한다(노드별 참·거짓·알 수 없음, 리더의 예상 대응).
    Preview(Box<HaCheckPreview>),
}

/// 검사 대상의 용도
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CheckRoleArg {
    Management,
    Storage,
    Vm,
    /// 노드 전체(그 노드의 모든 HA VM — 계획 82)
    Node,
}

/// `--when` 식을 조건 JSON으로(계획 82 §5.3)
fn parse_when(src: &str) -> Result<Value, String> {
    let c = orbivisor_types::ha_check::expr::parse(src).map_err(|e| e.to_string())?;
    serde_json::to_value(c).map_err(|e| e.to_string())
}

/// 검사가 실패했을 때의 대응
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CheckActionArg {
    Warn,
    Migrate,
    RestartElsewhere,
    Fence,
}

/// API의 대응 이름(`restart_elsewhere`)
fn check_action(action: CheckActionArg) -> String {
    value_name(action).replace('-', "_")
}

/// 검사 대상. 3가지 중 하나다.
#[derive(Args)]
struct CheckTargetArgs {
    /// 인터페이스(본딩이면 본딩)의 링크·carrier
    #[arg(long, value_name = "IFACE", value_parser = |s: &str| parse_check_target("link", s))]
    link: Option<Value>,
    /// 주소마다 ping 하나(쉼표로 여러 개, `@IFACE`로 송신 인터페이스 지정)
    #[arg(long, value_name = "ADDR[,ADDR...][@IFACE]", value_parser = |s: &str| parse_check_target("ping", s))]
    ping: Option<Value>,
    /// ping을 송신할 인터페이스(Linux만)
    #[arg(long, value_name = "IFACE", requires = "ping", conflicts_with_all = ["link", "pool"])]
    via: Option<String>,
    /// 이 수만큼의 주소가 응답하면 통과(기본 1)
    #[arg(long, value_name = "N", requires = "ping", conflicts_with_all = ["link", "pool"])]
    need: Option<u8>,
    /// 공유 스토리지 풀의 경로(역할 storage·node만)
    #[arg(long, value_name = "NAME", value_parser = |s: &str| parse_check_target("pool", s))]
    pool: Option<Value>,
    /// 다중 조건(대상 대신, 개별 조건이 참이면 실패): `power_off`, `link(IFACE)`, `ping(ADDR, need=N, via=IFACE)`,
    /// `pool(NAME[, degraded])`, `cluster_link(N)`, `hw.PART[(level=warning)]`을 and·or·not·괄호로 조합
    #[arg(long, value_name = "EXPR", value_parser = parse_when, conflicts_with_all = ["link", "ping", "pool", "via", "need"])]
    when: Option<Value>,
}

impl CheckTargetArgs {
    /// 준 대상(`--via`·`--need`는 ping 대상에 넣는다)
    fn target(&self) -> Option<Value> {
        let mut target = self
            .link
            .clone()
            .or_else(|| self.ping.clone())
            .or_else(|| self.pool.clone())?;
        if let Some(via) = &self.via {
            target["via"] = json!(via);
        }
        if let Some(need) = self.need {
            target["need"] = json!(need);
        }
        Some(target)
    }
}

#[derive(Args)]
#[command(group(ArgGroup::new("target").required(true).args(["link", "ping", "pool", "when"])))]
struct HaCheckCreate {
    name: String,
    #[arg(long, value_enum)]
    role: CheckRoleArg,
    #[command(flatten)]
    target: CheckTargetArgs,
    #[arg(long, value_enum)]
    on_fail: Option<CheckActionArg>,
    /// 이 시간(초, 10~600) 넘게 실패해야 대응한다(기본 10).
    #[arg(long, value_name = "SECS")]
    grace: Option<u32>,
    /// 이 노드의 대상(종류는 검사 대상과 같아야 한다). 여러 번 지정할 수 있다.
    #[arg(long = "node", value_name = "NAME=link:IFACE|ping:ADDR[,ADDR][@IFACE]|pool:NAME", value_parser = parse_node_override)]
    nodes: Vec<(String, Value)>,
    /// 비활성화 상태로 생성한다.
    #[arg(long)]
    disabled: bool,
    /// 관찰 모드(`--when`만 — 서버가 확인한다): 대응하지 않고 예상 대응만 기록한다.
    #[arg(long)]
    observe: bool,
}

#[derive(Args)]
#[command(group(ArgGroup::new("target").args(["link", "ping", "pool", "when"])))]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args([
    "role", "link", "ping", "pool", "when", "on_fail", "grace", "nodes", "no_node_overrides", "enable", "disable",
    "observe", "act",
])))]
struct HaCheckSet {
    check: String,
    #[arg(long, value_enum)]
    role: Option<CheckRoleArg>,
    #[command(flatten)]
    target: CheckTargetArgs,
    #[arg(long, value_enum)]
    on_fail: Option<CheckActionArg>,
    #[arg(long, value_name = "SECS")]
    grace: Option<u32>,
    /// 노드별 대상 전체를 변경한다(여러 번 지정 가능).
    #[arg(long = "node", value_name = "NAME=link:IFACE|ping:ADDR[,ADDR][@IFACE]|pool:NAME", value_parser = parse_node_override)]
    nodes: Vec<(String, Value)>,
    /// 노드별 대상을 모두 삭제한다.
    #[arg(long, conflicts_with = "nodes")]
    no_node_overrides: bool,
    #[arg(long, conflicts_with = "disable")]
    enable: bool,
    #[arg(long)]
    disable: bool,
    /// 관찰 모드로 전환한다(대응하지 않고 예상 대응만 기록).
    #[arg(long, conflicts_with = "act")]
    observe: bool,
    /// 관찰을 종료하고 대응한다.
    #[arg(long)]
    act: bool,
}

/// `ha-check preview`: 저장하지 않은 다중 조건 검사
#[derive(Args)]
struct HaCheckPreview {
    #[arg(long, value_name = "EXPR", value_parser = parse_when)]
    when: Value,
    #[arg(long, value_enum, default_value = "node")]
    role: CheckRoleArg,
    #[arg(long, value_enum)]
    on_fail: Option<CheckActionArg>,
    #[arg(long, value_name = "SECS")]
    grace: Option<u32>,
    /// 수정할 검사의 이름(같은 spec이면 노드가 측정한 그 검사의 결과를 사용한다)
    #[arg(long, value_name = "CHECK")]
    name: Option<String>,
}

/// 대상 종류(`link`·`ping`·`pool`)와 값을 검사 대상 값으로. ping 값은 `ADDR[,ADDR...][@IFACE]`.
fn parse_check_target(kind: &str, value: &str) -> Result<Value, String> {
    match kind {
        "link" if !value.is_empty() => Ok(json!({ "kind": "link", "iface": value })),
        "pool" if !value.is_empty() => Ok(json!({ "kind": "pool", "name": value })),
        "ping" => {
            let (addresses, via) = match value.split_once('@') {
                Some((addresses, via)) if !via.is_empty() => (addresses, Some(via)),
                Some(_) => return Err(format!("missing interface after '@' in {value:?}")),
                None => (value, None),
            };
            let addresses = addresses
                .split(',')
                .map(|a| {
                    a.parse::<std::net::IpAddr>()
                        .map(|a| a.to_string())
                        .map_err(|_| format!("invalid IP address {a:?} in {value:?}"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut target = json!({ "kind": "ping", "addresses": addresses });
            if let Some(via) = via {
                target["via"] = json!(via);
            }
            Ok(target)
        }
        "link" | "pool" => Err(format!("missing {kind} value")),
        _ => Err(format!(
            "unknown target kind {kind:?}: use link, ping or pool"
        )),
    }
}

/// `--node`의 `NAME=KIND:VALUE`를 (노드 이름, 대상)으로
fn parse_node_override(s: &str) -> Result<(String, Value), String> {
    let usage = || {
        format!(
            "invalid node target {s:?}: use NAME=link:IFACE, NAME=ping:ADDR[,ADDR][@IFACE] or NAME=pool:NAME"
        )
    };
    let (node, target) = s.split_once('=').ok_or_else(usage)?;
    let (kind, value) = target.split_once(':').ok_or_else(usage)?;
    if node.is_empty() {
        return Err(usage());
    }
    Ok((node.to_string(), parse_check_target(kind, value)?))
}

/// 노드별 대상 목록을 spec의 `nodes` 값으로
fn node_overrides(nodes: &[(String, Value)]) -> Value {
    Value::Object(nodes.iter().cloned().collect())
}

/// `ha-check create`의 요청 본문. 주지 않은 값은 보내지 않는다(서버 기본값).
fn ha_check_create_body(args: &HaCheckCreate) -> Value {
    let mut spec = match &args.target.when {
        Some(when) => json!({ "role": value_name(args.role), "when": when }),
        None => json!({
            "role": value_name(args.role),
            "target": args.target.target(),
        }),
    };
    if let Some(action) = args.on_fail {
        spec["on_fail"] = json!(check_action(action));
    }
    if let Some(grace) = args.grace {
        spec["grace_secs"] = json!(grace);
    }
    if !args.nodes.is_empty() {
        spec["nodes"] = node_overrides(&args.nodes);
    }
    if args.disabled {
        spec["enabled"] = json!(false);
    }
    if args.observe {
        spec["observe"] = json!(true);
    }
    json!({ "name": args.name, "spec": spec })
}

/// `ha-check preview`의 요청 본문
fn ha_check_preview_body(args: &HaCheckPreview) -> Value {
    let mut spec = json!({ "role": value_name(args.role), "when": args.when });
    if let Some(action) = args.on_fail {
        spec["on_fail"] = json!(check_action(action));
    }
    if let Some(grace) = args.grace {
        spec["grace_secs"] = json!(grace);
    }
    let mut body = json!({ "spec": spec });
    if let Some(name) = &args.name {
        body["name"] = json!(name);
    }
    body
}

/// `ha-check preview`의 열
pub(crate) const HA_PREVIEW_HEADERS: &[&str] =
    &["NODE", "TRUTH", "OUTCOME", "BRANCHES", "CONDITIONS"];

pub(crate) fn ha_preview_row(n: &Value) -> Vec<String> {
    let join = |v: &Value, key: Option<&str>, sep: &str| {
        let items: Vec<String> = v
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| key.map_or_else(|| cell(x), |k| cell(&x[k])))
            .collect();
        if items.is_empty() {
            "-".to_string()
        } else {
            items.join(sep)
        }
    };
    vec![
        cell(&n["node"]),
        cell(&n["truth"]),
        cell(&n["outcome"]),
        join(&n["branches"], None, "; "),
        join(&n["leaves"], Some("text"), "; "),
    ]
}

/// `ha-check set`의 새 spec: 준 값만 `current`(읽은 검사)에서 바꾼다.
fn ha_check_set_spec(args: &HaCheckSet, current: &Value) -> Value {
    let mut spec = current["spec"].clone();
    let Some(obj) = spec.as_object_mut() else {
        return spec;
    };
    if let Some(role) = args.role {
        obj.insert("role".into(), json!(value_name(role)));
    }
    if let Some(when) = &args.target.when {
        obj.remove("target");
        obj.insert("when".into(), when.clone());
    } else if let Some(target) = args.target.target() {
        obj.remove("when");
        obj.remove("observe");
        obj.insert("target".into(), target);
    }
    if args.observe {
        obj.insert("observe".into(), json!(true));
    } else if args.act {
        obj.remove("observe");
    }
    if let Some(action) = args.on_fail {
        obj.insert("on_fail".into(), json!(check_action(action)));
    }
    if let Some(grace) = args.grace {
        obj.insert("grace_secs".into(), json!(grace));
    }
    if !args.nodes.is_empty() {
        obj.insert("nodes".into(), node_overrides(&args.nodes));
    } else if args.no_node_overrides {
        obj.remove("nodes");
    }
    if args.enable || args.disable {
        obj.insert("enabled".into(), json!(args.enable));
    }
    spec
}

/// `ha-check list`의 열
const HA_CHECK_HEADERS: &[&str] = &[
    "NAME", "ROLE", "TARGET", "ON_FAIL", "GRACE", "NODES", "ENABLED",
];

/// 검사 대상 한 줄: `link:bond0`, `ping:10.0.0.1,10.0.0.2@bond1 need=2`, `pool:nas`
fn check_target_text(t: &Value) -> String {
    match t["kind"].as_str() {
        Some("link") => format!("link:{}", cell(&t["iface"])),
        Some("pool") => format!("pool:{}", cell(&t["name"])),
        Some("ping") => {
            let addresses: Vec<String> = t["addresses"]
                .as_array()
                .into_iter()
                .flatten()
                .map(cell)
                .collect();
            let mut s = format!("ping:{}", addresses.join(","));
            if let Some(via) = t["via"].as_str() {
                s = format!("{s}@{via}");
            }
            match t["need"].as_u64() {
                Some(need) if need > 1 => format!("{s} need={need}"),
                _ => s,
            }
        }
        _ => cell(t),
    }
}

/// `ha-check list`의 한 행. 대응·grace·켜짐은 빠졌으면 기본값이다. 다중 조건 검사의 대상 열은 식(`when:…`), 관찰 모드는
/// 대응 뒤에 `(observe)`.
fn ha_check_row(c: &Value) -> Vec<String> {
    let spec = &c["spec"];
    let target = if spec["when"].is_object() {
        serde_json::from_value::<orbivisor_types::ha_check::HaCondition>(spec["when"].clone())
            .map_or_else(
                |_| cell(&spec["when"]),
                |w| format!("when:{}", orbivisor_types::ha_check::expr::print(&w)),
            )
    } else {
        check_target_text(&spec["target"])
    };
    let on_fail = spec["on_fail"].as_str().map_or_else(
        || {
            match spec["role"].as_str() {
                Some("storage") => "restart_elsewhere",
                Some("vm") => "migrate",
                _ => "warn",
            }
            .to_string()
        },
        str::to_string,
    );
    let nodes: Vec<&str> = spec["nodes"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys().map(String::as_str))
        .collect();
    vec![
        cell(&c["name"]),
        cell(&spec["role"]),
        target,
        if spec["observe"].as_bool() == Some(true) {
            format!("{on_fail} (observe)")
        } else {
            on_fail
        },
        format!("{}s", spec["grace_secs"].as_u64().unwrap_or(10)),
        if nodes.is_empty() {
            "-".into()
        } else {
            nodes.join(",")
        },
        spec["enabled"].as_bool().unwrap_or(true).to_string(),
    ]
}

#[derive(Subcommand)]
enum PlacementRuleCmd {
    List,
    Get {
        rule: String,
    },
    /// 배치 규칙을 생성한다. 필수(hard) 규칙(`affinity`, `anti-affinity`, `node-affinity`, `node-anti-affinity`)은
    /// 조건이고 권장(`soft-`) 규칙은 벌점(`--weight`)이다. 이미 배치된 VM은 이동하지 않는다.
    Create(Box<PlacementRuleCreate>),
    /// 지정한 값만 변경한다. `--kind`를 변경하면 그 종류에 없는 값(노드, weight, ha-may-violate)은 제거한다.
    Set(Box<PlacementRuleSet>),
    /// 규칙을 활성화한다.
    Enable {
        rule: String,
    },
    /// 규칙을 비활성화한다(없는 것으로 간주한다).
    Disable {
        rule: String,
    },
    Delete {
        rule: String,
    },
}

/// 배치 규칙의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum RuleKindArg {
    Affinity,
    AntiAffinity,
    SoftAffinity,
    SoftAntiAffinity,
    NodeAffinity,
    NodeAntiAffinity,
    SoftNodeAffinity,
    SoftNodeAntiAffinity,
}

impl RuleKindArg {
    fn is_hard(self) -> bool {
        !value_name(self).starts_with("soft-")
    }

    fn is_vm_rule(self) -> bool {
        !value_name(self).contains("node")
    }
}

#[derive(Args)]
#[command(group(ArgGroup::new("vm_selector").required(true).args(["vms", "vm_tag"])))]
#[command(group(ArgGroup::new("node_selector").args(["nodes", "node_tag", "node_group"])))]
struct PlacementRuleCreate {
    name: String,
    #[arg(long, value_enum)]
    kind: RuleKindArg,
    /// 규칙의 VM(여러 번 지정 가능, 아직 없는 VM도 지정할 수 있다)
    #[arg(long = "vm", value_name = "NAME")]
    vms: Vec<String>,
    /// 이 레이블을 가진 VM들
    #[arg(long, value_name = "KEY=VALUE")]
    vm_tag: Option<String>,
    /// VM과 노드 규칙의 노드(여러 번 지정 가능)
    #[arg(long = "node", value_name = "NAME")]
    nodes: Vec<String>,
    /// 이 레이블을 가진 노드들(예: `zone=rack-a`)
    #[arg(long, value_name = "KEY=VALUE")]
    node_tag: Option<String>,
    /// 이 노드 그룹의 멤버(계획 94 — 예: GPU 노드 그룹)
    #[arg(long, value_name = "GROUP")]
    node_group: Option<String>,
    /// 권장(soft) 규칙의 벌점(1~100, 기본 50)
    #[arg(long, value_name = "1-100")]
    weight: Option<u8>,
    /// 필수(hard) 규칙만: HA 복구 때 규칙을 지킬 수 없으면 위반하고 시작한다.
    #[arg(long)]
    ha_may_violate: bool,
    /// 비활성화 상태로 생성한다.
    #[arg(long)]
    disabled: bool,
}

#[derive(Args)]
#[command(group(ArgGroup::new("vm_selector").args(["vms", "vm_tag"])))]
#[command(group(ArgGroup::new("node_selector").args(["nodes", "node_tag", "node_group"])))]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args([
    "kind", "vms", "vm_tag", "nodes", "node_tag", "node_group", "weight", "ha_may_violate",
])))]
struct PlacementRuleSet {
    rule: String,
    #[arg(long, value_enum)]
    kind: Option<RuleKindArg>,
    /// VM 목록 전체를 변경한다(태그 대신).
    #[arg(long = "vm", value_name = "NAME")]
    vms: Vec<String>,
    #[arg(long, value_name = "KEY=VALUE")]
    vm_tag: Option<String>,
    /// 노드 목록 전체를 변경한다(태그 대신).
    #[arg(long = "node", value_name = "NAME")]
    nodes: Vec<String>,
    #[arg(long, value_name = "KEY=VALUE")]
    node_tag: Option<String>,
    /// 노드 그룹으로 전환한다(목록·태그 대신).
    #[arg(long, value_name = "GROUP")]
    node_group: Option<String>,
    #[arg(long, value_name = "1-100")]
    weight: Option<u8>,
    #[arg(long, value_name = "true|false")]
    ha_may_violate: Option<bool>,
}

/// `placement-rule create`의 요청 본문. 주지 않은 값은 보내지 않는다.
fn placement_rule_create_body(args: &PlacementRuleCreate) -> Value {
    let mut spec = json!({ "kind": value_name(args.kind), "enabled": !args.disabled });
    if let Some(tag) = &args.vm_tag {
        spec["vm_tag"] = json!(tag);
    } else {
        spec["vms"] = json!(args.vms);
    }
    if let Some(tag) = &args.node_tag {
        spec["node_tag"] = json!(tag);
    } else if let Some(group) = &args.node_group {
        spec["node_group"] = json!(group);
    } else if !args.nodes.is_empty() {
        spec["nodes"] = json!(args.nodes);
    }
    if let Some(weight) = args.weight {
        spec["weight"] = json!(weight);
    }
    if args.ha_may_violate {
        spec["ha_may_violate"] = json!(true);
    }
    json!({ "name": args.name, "spec": spec })
}

/// `placement-rule set`의 새 spec: 준 값만 `current`(읽은 규칙)에서 바꾼다. 목록과 태그는 둘 중 하나만
/// 남긴다. 종류를 바꾸면 그 종류에 없는 값을 뺀다.
fn placement_rule_set_spec(args: &PlacementRuleSet, current: &Value) -> Value {
    let mut spec = current["spec"].clone();
    let Some(obj) = spec.as_object_mut() else {
        return spec;
    };
    if let Some(kind) = args.kind {
        obj.insert("kind".into(), json!(value_name(kind)));
        if kind.is_vm_rule() {
            obj.remove("nodes");
            obj.remove("node_tag");
            obj.remove("node_group");
        }
        if kind.is_hard() {
            obj.remove("weight");
        } else {
            obj.remove("ha_may_violate");
        }
    }
    if !args.vms.is_empty() {
        obj.insert("vms".into(), json!(args.vms));
        obj.remove("vm_tag");
    } else if let Some(tag) = &args.vm_tag {
        obj.insert("vm_tag".into(), json!(tag));
        obj.remove("vms");
    }
    if !args.nodes.is_empty() {
        obj.insert("nodes".into(), json!(args.nodes));
        obj.remove("node_tag");
        obj.remove("node_group");
    } else if let Some(tag) = &args.node_tag {
        obj.insert("node_tag".into(), json!(tag));
        obj.remove("nodes");
        obj.remove("node_group");
    } else if let Some(group) = &args.node_group {
        obj.insert("node_group".into(), json!(group));
        obj.remove("nodes");
        obj.remove("node_tag");
    }
    if let Some(weight) = args.weight {
        obj.insert("weight".into(), json!(weight));
    }
    if let Some(on) = args.ha_may_violate {
        obj.insert("ha_may_violate".into(), json!(on));
    }
    spec
}

/// `placement-rule list`의 열
const PLACEMENT_RULE_HEADERS: &[&str] = &["NAME", "KIND", "VMS", "NODES", "WEIGHT", "ENABLED"];

/// 이름 목록(`a,b`)이나 태그(`tag:k=v`), 둘 다 없으면 `-`
fn names_or_tag(list: &Value, tag: &Value) -> String {
    if let Some(tag) = tag.as_str() {
        return format!("tag:{tag}");
    }
    let names: Vec<String> = list.as_array().into_iter().flatten().map(cell).collect();
    if names.is_empty() {
        "-".into()
    } else {
        names.join(",")
    }
}

/// `placement-rule list`의 한 행. hard 규칙의 weight는 `-`, soft 규칙은 없으면 50.
fn placement_rule_row(r: &Value) -> Vec<String> {
    let spec = &r["spec"];
    let soft = spec["kind"]
        .as_str()
        .is_some_and(|k| k.starts_with("soft-"));
    let weight = if soft {
        spec["weight"].as_u64().unwrap_or(50).to_string()
    } else {
        "-".into()
    };
    vec![
        cell(&r["name"]),
        cell(&spec["kind"]),
        names_or_tag(&spec["vms"], &spec["vm_tag"]),
        match spec["node_group"].as_str() {
            Some(group) => format!("group:{group}"),
            None => names_or_tag(&spec["nodes"], &spec["node_tag"]),
        },
        weight,
        cell(&spec["enabled"]),
    ]
}

#[derive(Subcommand)]
enum ImportCmd {
    /// VMware 등에서 내보낸 OVA를 이 서버의 노드에 업로드하고, 원본 VM을 읽어 VM 설정을 제안받는다.
    /// 원본 파일은 그 노드에 유지되고 실행도 그 노드에서 한다.
    Ova {
        file: PathBuf,
        /// 가져오기 이름
        #[arg(long)]
        name: String,
    },
    /// ESXi·vCenter의 데이터스토어에 있는 VM을 표시한다. 비밀번호는 `--password-file`이나
    /// `ORBIVISOR_ESXI_PASSWORD`에서 읽고, 없으면 터미널에서 입력받는다. 지문을 지정하지 않으면 서버 인증서의
    /// 지문을 표시한다.
    EsxiBrowse {
        #[command(flatten)]
        conn: EsxiArgs,
        /// 신뢰할 서버 인증서의 SHA-256 지문
        #[arg(long)]
        fingerprint: Option<String>,
    },
    /// ESXi·vCenter의 꺼진 VM을 읽어 VM 설정을 제안받는다. 비밀번호는 `esxi-browse`처럼 입력받고 연결을
    /// 받은 노드의 메모리에만 유지되므로, 그 orbivisord를 재시작하면 가져오기를 다시 생성해야 한다.
    Esxi {
        /// 가져오기 이름
        name: String,
        #[command(flatten)]
        conn: EsxiArgs,
        /// 신뢰할 서버 인증서의 SHA-256 지문(`import esxi-browse`가 표시한다)
        #[arg(long)]
        fingerprint: String,
        #[arg(long)]
        datastore: String,
        /// 데이터스토어 내 `.vmx` 경로(예: `web01/web01.vmx`)
        #[arg(long)]
        vmx: String,
    },
    List,
    /// 원본 VM, 제안, 경고, 마지막 실행의 오류
    Get {
        import: String,
    },
    /// 원본 디스크를 볼륨으로 가져와 새 VM(꺼짐)을 생성한다. 지정하지 않은 값은 제안 값이다.
    Run(Box<ImportRunArgs>),
    /// 가져오기와 원본 파일을 삭제한다(생성한 VM은 유지된다).
    Delete {
        import: String,
        /// 원본 노드가 없거나 오프라인이면 기록만 삭제한다(원본 파일은 그 노드에 남는다).
        #[arg(long)]
        force: bool,
    },
}

/// ESXi·vCenter 연결. 비밀번호는 인자로 받지 않는다.
#[derive(Args)]
struct EsxiArgs {
    /// ESXi 호스트나 vCenter 주소
    #[arg(long)]
    host: String,
    #[arg(long, default_value_t = 443)]
    port: u16,
    #[arg(long)]
    user: String,
    /// vCenter면 데이터센터 이름
    #[arg(long, default_value = "ha-datacenter")]
    datacenter: String,
    /// 비밀번호가 저장된 파일. 없으면 `ORBIVISOR_ESXI_PASSWORD`, 그것도 없으면 터미널에서 입력받는다.
    #[arg(long)]
    password_file: Option<PathBuf>,
}

/// ESXi 비밀번호. `--password-file`, `ORBIVISOR_ESXI_PASSWORD` 순서로 보고, 둘 다 없으면 터미널에서 묻는다.
fn esxi_password(conn: &EsxiArgs) -> anyhow::Result<String> {
    if let Some(file) = &conn.password_file {
        return read_password(Some(file), "");
    }
    match orbivisor_types::legacy::env("ESXI_PASSWORD") {
        Some(password) => Ok(password),
        None => Ok(rpassword::prompt_password(format!(
            "password for {}@{}: ",
            conn.user, conn.host
        ))?),
    }
}

/// API의 `EsxiConnection`
fn esxi_connection(conn: &EsxiArgs, fingerprint: Option<&str>, password: &str) -> Value {
    json!({
        "host": conn.host,
        "port": conn.port,
        "user": conn.user,
        "password": password,
        "datacenter": conn.datacenter,
        "fingerprint": fingerprint,
    })
}

/// `import esxi`의 요청 본문
fn esxi_import_body(name: &str, connection: &Value, datastore: &str, vmx: &str) -> Value {
    json!({ "name": name, "connection": connection, "datastore": datastore, "vmx": vmx })
}

#[derive(Args)]
struct ImportRunArgs {
    import: String,
    /// 새 VM 이름
    #[arg(long)]
    name: String,
    /// 디스크 볼륨을 생성할 풀
    #[arg(long)]
    pool: String,
    /// 원본 네트워크를 Orbivisor 네트워크에 연결한다(예: `"VM Network=lan"`). 원본 NIC의 네트워크마다
    /// 지정한다. 원본 네트워크가 하나면 `NETWORK`만 지정해도 된다.
    #[arg(long = "net", value_name = "SOURCE=NETWORK", value_parser = parse_net)]
    nets: Vec<NetArg>,
    #[arg(long, value_enum)]
    disk_bus: Option<DiskBus>,
    #[arg(long, value_enum)]
    nic_model: Option<NicModel>,
    #[arg(long, value_enum)]
    firmware: Option<Firmware>,
    #[arg(long)]
    sockets: Option<u16>,
    #[arg(long)]
    cores: Option<u16>,
    /// 메모리(MiB)
    #[arg(long)]
    memory: Option<u32>,
    /// 원본 MAC 주소 대신 새 MAC을 할당받는다.
    #[arg(long)]
    new_macs: bool,
    /// 원본 NIC의 SDN 주소 `[nicN=]A[+B]`(계획 65, `nicN=`이 없으면 지정한 순서대로 NIC 0, 1, …). 없는 NIC는 서브넷에서 할당받는다.
    #[arg(long = "ip", value_name = "[nicN=]ADDRESS[+ADDRESS]", value_parser = crate::sdn::parse_nic_ips)]
    ips: Vec<(Option<usize>, Vec<std::net::IpAddr>)>,

    #[command(flatten)]
    cpu: CpuArgs,
    #[command(flatten)]
    numa: NumaArgs,
}

#[derive(Clone, Copy, ValueEnum)]
enum DiskBus {
    VirtioBlk,
    Sata,
}

#[derive(Clone, Copy, ValueEnum)]
enum NicModel {
    Virtio,
    E1000e,
}

/// `--net`으로 받은 매핑. `source`가 없으면 하나뿐인 원본 네트워크다.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NetArg {
    source: Option<String>,
    network: String,
}

fn parse_net(s: &str) -> Result<NetArg, String> {
    let bad = || format!("invalid network mapping {s:?}: use SOURCE=NETWORK or NETWORK");
    // 원본 네트워크 이름에 `=`가 있을 수 있다. Orbivisor 네트워크 이름에는 없다.
    let (source, network) = match s.rsplit_once('=') {
        Some(("", _)) => return Err(bad()),
        Some((source, network)) => (Some(source.to_string()), network),
        None => (None, s),
    };
    if network.is_empty() {
        return Err(bad());
    }
    Ok(NetArg {
        source,
        network: network.into(),
    })
}

/// 가져오기의 원본 네트워크(제안의 네트워크 매핑 키)
fn source_networks(import: &Value) -> Vec<String> {
    import["status"]["proposal"]["networks"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

/// `import run`의 요청 본문. `sources`는 `=` 없는 `--net`을 이을 원본 네트워크다.
fn import_run_body(args: &ImportRunArgs, sources: &[String]) -> anyhow::Result<Value> {
    let mut networks = serde_json::Map::new();
    for net in &args.nets {
        let source = match (&net.source, sources) {
            (Some(source), _) => source.clone(),
            (None, [only]) => only.clone(),
            (None, _) => bail!(
                "--net {} needs SOURCE=NETWORK: vm-import {} has {} source networks ({})",
                net.network,
                args.import,
                sources.len(),
                sources
                    .iter()
                    .map(|s| format!("{s:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        networks.insert(source, json!(net.network));
    }
    let mut body = json!({
        "name": args.name,
        "pool": args.pool,
        "networks": networks,
        "disk_bus": args.disk_bus.map(value_name),
        "nic_model": args.nic_model.map(value_name),
        "firmware": args.firmware.map(value_name),
        "sockets": args.sockets,
        "cores": args.cores,
        "memory_mib": args.memory,
        "keep_macs": !args.new_macs,
    });
    if !args.ips.is_empty() {
        body["ips"] = crate::sdn::ips_by_index(&args.ips);
    }
    args.cpu.request_fields(&mut body);
    args.numa.request_fields(&mut body, false)?;
    Ok(body)
}

#[derive(Subcommand)]
enum TaskCmd {
    List,
    Get {
        task: String,
    },
    /// 디스크 이동·디스크를 복사 중인 마이그레이션 Task를 취소한다(계획 121 — 원본은 그대로).
    Cancel {
        task: String,
    },
}

#[derive(Subcommand)]
enum SettingsCmd {
    /// 설정을 `키: 값` 줄로 표시한다.
    Get,
    /// 설정을 변경한다. 키: `updates.channel`(stable|testing|enterprise), `web_origins`(쿠키 요청을 허용할 다른
    /// 출처, 쉼표로 여러 개, 비우면 같은 출처만), `api_names`(노드 API 인증서에 추가할 DNS 이름·IP, 쉼표로 여러 개),
    /// `voters`(투표 멤버 상한 3|5, 위트니스도 포함, 항상 홀수 — 노드 2대 이하면 1), `shutdown_policy`(호스트를 종료할 때
    /// HA VM: conditional|freeze|failover|migrate), `ha_reserve`(HA 복구용으로 예약할 용량:
    /// none|nodes:N|percent:P), `ha_start_concurrency`(HA 복구 때 대상 노드당 동시 시작 수 1~32, 기본 4),
    /// `ha_flap.count`·`ha_flap.window_secs`·`ha_flap.premigrate`(불안정 노드 감지: 60~86400초의 감지 시간 안에 리스 끊김
    /// 2~20번이면 불안정, 기본 600초에 3번 — 지정한 항목만 변경하고 나머지는 현재 값, `premigrate=true`면 실행 중인
    /// HA VM을 미리 마이그레이션),
    /// `dr_max_parallel`(DR 실행 하나의 동시 복원·시작 수 1~32, 기본 4 — 새 실행부터),
    /// `cpu.baseline`(클러스터 CPU 기준 off|auto), `cpu.pinned`(아키텍처별 고정 기준 `x86_64:Haswell-v4,-hle`,
    /// `;`로 여러 개, 비우면 없음), `cpu.auto_flags`(true|false), `cpu.mask`(모든 VM에서 숨길 플래그, 쉼표로 여러 개,
    /// 비우면 없음 — 다음 재시작(전원 껐다 켜기)부터), `cpu.force=true`(고정 기준을 실행할 수 없는 노드가 있어도 적용),
    /// `overcommit.cpu`(공유 CPU 스레드 하나에 할당할 vCPU 배수 1.0~16.0), `overcommit.memory`(일반 메모리 대비
    /// 배수 0.5~1.5 — 1.0을 초과하면 `--acknowledge-memory-risk` 필요), `overcommit=on`(한도를 활성화 —
    /// 처음이면 추천값 ×4.0·×1.0), `overcommit=off`(한도 없는 이전 동작),
    /// `memory_reclaim`(on|off — 노드의 메모리가 부족하면 VM이 덜 쓰는 메모리를 보장 메모리까지 회수),
    /// `audit.on_failure`(감사 로그를 기록하지 못할 때 continue|block — 차단된 노드에서는 `audit.on_failure=continue`
    /// 하나만 지정한다),
    /// `audit.retention_days`(감사 로그 보존 90~3650일, 한 번 정하면 제거할 수 없음)
    Set {
        /// 예: `updates.channel=testing`, `web_origins=https://portal.example.com`,
        /// `api_names=orbivisor.example.com,192.168.0.200`, `voters=3`, `shutdown_policy=migrate`,
        /// `ha_reserve=nodes:1`, `ha_start_concurrency=8`, `ha_flap.count=5`, `dr_max_parallel=8`, `overcommit.cpu=4`
        #[arg(required = true, value_name = "KEY=VALUE")]
        values: Vec<String>,
        /// 메모리 배수 1.0 초과의 위험(VM들이 할당받은 메모리를 실제로 모두 사용하면 회수로도 부족해 VM이 강제 종료될 수 있음)을 이해했음을 확인한다.
        #[arg(long)]
        acknowledge_memory_risk: bool,
    },
    /// 잠금 모드(계획 104, admin): 모든 노드의 원격 셸을 비활성화한다. normal은 SSH·Cockpit, strict는 로컬 콘솔
    /// 로그인까지. 모든 노드가 기능 `lockdown`을 지원해야 한다. 비상 해제는 노드 콘솔에서 `orbivisord lockdown release`.
    Lockdown {
        #[arg(value_enum)]
        mode: crate::security::LockdownModeArg,
        /// SSH를 계속 사용할 노드 사용자(쉼표로 여러 개, 16명까지, root는 불가 — root 원격 로그인은 항상 비활성화).
        /// 지정하지 않으면 SSH를 비활성화한다. 항상 지정한 값 전체로 변경한다.
        #[arg(long = "except", value_name = "USER,...", value_delimiter = ',')]
        except: Vec<String>,
        /// strict가 로컬 콘솔까지 잠근다는 것(복구는 부트 로더의 rescue.target)을 이해했음을 확인한다.
        #[arg(long)]
        yes_strict: bool,
    },
    /// 호스트 신뢰(계획 105, admin): 리더가 노드 TPM quote를 검증한다. audit는 경보·점검만, enforce는 신뢰되지 않은 노드에
    /// VM을 새로 배치하지 않는다. 모든 노드가 기능 `host-trust`를 지원해야 한다.
    HostTrust {
        #[arg(long, value_enum)]
        mode: crate::host_trust::HostTrustModeArg,
        /// quote에 포함할 PCR(쉼표로, 0~23). 지정하지 않으면 현재 값(기본 0~7 — 펌웨어·부트 로더·Secure Boot 정책)
        #[arg(long, value_name = "N,...", value_delimiter = ',')]
        pcrs: Vec<u8>,
        /// 신뢰할 TPM 제조사 CA 인증서(PEM 번들 파일). 이 CA로 이어지는 TPM은 "제조사 확인"이 된다.
        #[arg(long, value_name = "FILE")]
        tpm_ca: Option<std::path::PathBuf>,
        /// 등록한 TPM 제조사 CA를 모두 삭제한다.
        #[arg(long, conflicts_with = "tpm_ca")]
        clear_tpm_ca: bool,
        /// 제조사가 확인된 TPM만 승인한다(true|false). 이미 승인한 노드는 그대로다.
        #[arg(long, value_name = "BOOL")]
        require_tpm_cert: Option<bool>,
        /// 실행 파일 감시를 활성화하고 신뢰할 RPM 서명 키를 지정한다(지문, 쉼표로). 노드의 키는 `node trust files <노드>`로
        /// 확인한다. 모드와 상관없이 활성화할 수 있다. 노드의 커널에 기록한 측정 규칙은 감시를 비활성화해도 노드를
        /// 재부팅할 때까지 유지된다.
        #[arg(long, value_name = "FINGERPRINT,...", value_delimiter = ',')]
        exec_watch_keys: Vec<String>,
        /// 실행 파일 감시를 비활성화한다.
        #[arg(long, conflicts_with = "exec_watch_keys")]
        no_exec_watch: bool,
        /// enforce로 전환할 때 신뢰되지 않은 노드에서 VM이 실행 중이어도 전환한다(그 VM은 계속 실행된다).
        #[arg(long)]
        force: bool,
    },
}

/// `settings set`이 아는 키
const SETTING_KEYS: &[&str] = &[
    "updates.channel",
    "web_origins",
    "api_names",
    "voters",
    "shutdown_policy",
    "ha_reserve",
    "ha_start_concurrency",
    "ha_flap.count",
    "ha_flap.window_secs",
    "ha_flap.premigrate",
    "dr_max_parallel",
    "two_factor",
    "two_factor.roles",
    "two_factor.realms",
    "two_factor.rp_id",
    "cpu.baseline",
    "cpu.pinned",
    "cpu.auto_flags",
    "cpu.mask",
    "cpu.force",
    "overcommit",
    "overcommit.cpu",
    "overcommit.memory",
    "memory_reclaim",
    "audit.on_failure",
    "audit.retention_days",
];

/// 오버커밋 배수(`4`, `4.0`, `1.25`, `x4`, `×1.5`)를 백분율 정수로. 서버는 1 % 단위로 저장하므로 소수 둘째 자리보다 잘게
/// 준 값(`1.234`)은 몰래 반올림하지 않고 거절한다(리뷰 M8). 범위는 API가 본다.
fn overcommit_pct(key: &str, v: &str) -> anyhow::Result<u16> {
    let t = v
        .trim()
        .trim_start_matches(['x', 'X', '×'])
        .trim_end_matches(['x', 'X']);
    let bad = || anyhow::anyhow!("{key} must be a ratio such as 4 or 1.25 (got {v:?})");
    let (whole, frac) = t.split_once('.').unwrap_or((t, ""));
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    if frac.trim_end_matches('0').len() > 2 {
        return Err(anyhow::anyhow!(
            "{key} takes at most two decimals (steps of 0.01 — the ratio is stored as a whole percent); got {v:?}"
        ));
    }
    let whole: u32 = whole.parse().map_err(|_| bad())?;
    let cents: u32 = format!("{:0<2}", &frac[..frac.len().min(2)])
        .parse()
        .map_err(|_| bad())?;
    let pct = whole
        .checked_mul(100)
        .and_then(|w| w.checked_add(cents))
        .filter(|p| *p > 0 && *p <= 10_000)
        .ok_or_else(bad)?;
    Ok(pct as u16)
}

/// `cpu.pinned` 값: `x86_64:Haswell-v4,-hle;aarch64:neoverse-n1`(빈 값은 없음)
fn cpu_pinned_value(v: &str) -> anyhow::Result<Value> {
    let mut out = Vec::new();
    for item in v.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (arch, rest) = item
            .split_once(':')
            .with_context(|| format!("cpu.pinned must be ARCH:MODEL[,±FLAG...] (got {item:?})"))?;
        let mut parts = rest.split(',').map(str::trim);
        let model = parts
            .next()
            .filter(|m| !m.is_empty())
            .with_context(|| format!("cpu.pinned {item:?} has no model"))?;
        let flags = crate::cpu::parse_flags(&parts.collect::<Vec<_>>().join(","))?;
        let mut pin = json!({ "arch": arch.trim(), "model": model });
        if !flags.is_empty() {
            pin["flags"] = json!(flags);
        }
        out.push(pin);
    }
    Ok(Value::Array(out))
}

/// `ha_reserve` 값: `none`, `nodes:N`, `percent:P`. 범위는 API가 본다.
fn ha_reserve_value(v: &str) -> anyhow::Result<Value> {
    let bad = || anyhow::anyhow!("ha_reserve must be none, nodes:N or percent:P (got {v:?})");
    let v = v.trim();
    if v == "none" {
        return Ok(json!("none"));
    }
    let (kind, n) = v.split_once(':').ok_or_else(bad)?;
    let n: u8 = n.trim().parse().map_err(|_| bad())?;
    match kind.trim() {
        "nodes" => Ok(json!({ "nodes": n })),
        "percent" => Ok(json!({ "percent": n })),
        _ => Err(bad()),
    }
}

/// `settings set`의 요청 본문(`PATCH /settings`). 준 키만 보낸다. 2단계 인증 정책은 통째로 바꾸므로
/// `two_factor.*`는 지금 정책(`current_two_factor`, 없으면 null)에 준 칸을 덮어 보낸다.
fn settings_set_body(values: &[String], current_two_factor: &Value) -> anyhow::Result<Value> {
    let mut body = json!({});
    let list = |v: &str| -> Vec<String> {
        v.split(',')
            .map(str::trim)
            .filter(|o| !o.is_empty())
            .map(str::to_string)
            .collect()
    };
    for value in values {
        let Some((key, v)) = value.split_once('=') else {
            bail!("expected KEY=VALUE, got {value:?}");
        };
        match key {
            "updates.channel" => body["updates"]["channel"] = json!(v),
            "web_origins" | "api_names" => {
                let list: Vec<&str> = v
                    .split(',')
                    .map(str::trim)
                    .filter(|o| !o.is_empty())
                    .collect();
                body[key] = json!(list);
            }
            "voters" => {
                let n: u8 = v
                    .trim()
                    .parse()
                    .map_err(|_| anyhow::anyhow!("voters must be 3 or 5 (got {v:?})"))?;
                body["voters"] = json!(n);
            }
            "shutdown_policy" => body["shutdown_policy"] = json!(v.trim()),
            "ha_reserve" => body["ha_reserve"] = ha_reserve_value(v)?,
            "ha_start_concurrency" => {
                let n: u8 = v.trim().parse().map_err(|_| {
                    anyhow::anyhow!("ha_start_concurrency must be a number 1-32 (got {v:?})")
                })?;
                body["ha_start_concurrency"] = json!(n);
            }
            "ha_flap.count" | "ha_flap.window_secs" => {
                let n: u64 = v.trim().parse().map_err(|_| {
                    anyhow::anyhow!(
                        "{key} must be a number ({}; got {v:?})",
                        if key == "ha_flap.count" {
                            "2-20"
                        } else {
                            "60-86400 seconds"
                        }
                    )
                })?;
                body["ha_flap"][&key["ha_flap.".len()..]] = json!(n);
            }
            "ha_flap.premigrate" => {
                let on: bool = v
                    .trim()
                    .parse()
                    .map_err(|_| anyhow::anyhow!("{key} must be true or false (got {v:?})"))?;
                body["ha_flap"]["premigrate"] = json!(on);
            }
            "dr_max_parallel" => {
                let n: u8 = v.trim().parse().map_err(|_| {
                    anyhow::anyhow!("dr_max_parallel must be a number 1-32 (got {v:?})")
                })?;
                body["dr_max_parallel"] = json!(n);
            }
            "two_factor" => match v.trim() {
                "off" => body["two_factor"] = json!({}),
                _ => bail!(
                    "two_factor=off clears the policy; set two_factor.roles, two_factor.realms or two_factor.rp_id"
                ),
            },
            "two_factor.roles" | "two_factor.realms" | "two_factor.rp_id" => {
                if !body["two_factor"].is_object() {
                    body["two_factor"] = match current_two_factor {
                        Value::Object(_) => current_two_factor.clone(),
                        _ => json!({}),
                    };
                }
                let field = &key["two_factor.".len()..];
                body["two_factor"][field] = match field {
                    "rp_id" if v.trim().is_empty() => Value::Null,
                    "rp_id" => json!(v.trim()),
                    _ => json!(list(v)),
                };
                if let Some(policy) = body["two_factor"].as_object_mut() {
                    policy.retain(|_, v| !v.is_null());
                }
            }
            "cpu.baseline" => body["cpu"]["baseline"] = json!(v.trim()),
            "cpu.pinned" => body["cpu"]["pinned"] = cpu_pinned_value(v)?,
            "cpu.mask" => body["cpu"]["mask"] = json!(list(v)),
            "cpu.auto_flags" | "cpu.force" => {
                let on: bool = v
                    .trim()
                    .parse()
                    .map_err(|_| anyhow::anyhow!("{key} must be true or false (got {v:?})"))?;
                body["cpu"][&key["cpu.".len()..]] = json!(on);
            }
            "overcommit" => match v.trim() {
                "off" => body["overcommit"] = Value::Null,
                "on" if !body["overcommit"].is_object() => body["overcommit"] = json!({}),
                "on" => {}
                _ => bail!("overcommit must be on or off (got {v:?})"),
            },
            "overcommit.cpu" | "overcommit.memory" => {
                if body.get("overcommit").is_some_and(Value::is_null) {
                    bail!("overcommit=off cannot be combined with {key}");
                }
                let field = if key == "overcommit.cpu" {
                    "cpu_pct"
                } else {
                    "memory_pct"
                };
                body["overcommit"][field] = json!(overcommit_pct(key, v)?);
            }
            "memory_reclaim" => {
                let on = match v.trim() {
                    "on" => true,
                    "off" => false,
                    _ => bail!("memory_reclaim must be on or off (got {v:?})"),
                };
                body["memory_reclaim"] = json!({ "enabled": on });
            }
            "audit.on_failure" => body["audit"]["on_failure"] = json!(v.trim()),
            "audit.retention_days" => {
                let n: u32 = v.trim().parse().map_err(|_| {
                    anyhow::anyhow!("audit.retention_days must be a number 90-3650 (got {v:?})")
                })?;
                body["audit"]["retention_days"] = json!(n);
            }
            _ => bail!("unknown setting {key}; known: {}", SETTING_KEYS.join(", ")),
        }
    }
    Ok(body)
}

/// 서버는 `ha_flap`을 통째로 바꾸므로(빠진 칸은 기본값) 준 칸 밖은 지금 값(`current`, 없으면 null)으로 채운다.
fn fill_ha_flap(body: &mut Value, current: &Value) {
    if let (Some(flap), Some(current)) = (
        body.get_mut("ha_flap").and_then(Value::as_object_mut),
        current.as_object(),
    ) {
        for (k, v) in current {
            flap.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

/// 객체의 값들을 `a.b: 값` 줄로 펼친다.
fn setting_lines(prefix: &str, value: &Value, lines: &mut Vec<String>) {
    match value.as_object() {
        Some(map) => {
            for (k, v) in map {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                setting_lines(&key, v, lines);
            }
        }
        None => lines.push(format!("{prefix}: {}", cell(value))),
    }
}

async fn settings(
    client: &Client,
    cmd: SettingsCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        SettingsCmd::Get => {
            let settings = client.get("/settings").await?;
            if json_out {
                print_json(out, &settings)?;
            } else {
                let mut lines = Vec::new();
                setting_lines("", &settings["spec"], &mut lines);
                for line in lines {
                    writeln!(out, "{line}")?;
                }
            }
        }
        SettingsCmd::Set {
            values,
            acknowledge_memory_risk,
        } => {
            let current = if values
                .iter()
                .any(|v| v.starts_with("two_factor.") || v.starts_with("ha_flap."))
            {
                client.get("/settings").await?["spec"].clone()
            } else {
                Value::Null
            };
            let mut body = settings_set_body(&values, &current["two_factor"])?;
            fill_ha_flap(&mut body, &current["ha_flap"]);
            if acknowledge_memory_risk {
                body["acknowledge_memory_risk"] = json!(true);
            }
            let written = client.patch("/settings", &body).await?;
            writeln!(out, "settings updated")?;
            // 설정 `cpu`(계획 63): 실행 중 VM은 다음 전원 껐다 켜기까지 그대로다.
            if let Some(n) = written["affected_running_vms"].as_u64().filter(|n| *n > 0) {
                writeln!(
                    out,
                    "{n} running VM(s) keep their CPU until their next power cycle (`vm reboot`; a reboot inside the guest does not apply it)"
                )?;
            }
        }
        SettingsCmd::Lockdown {
            mode,
            except,
            yes_strict,
        } => crate::security::set_lockdown(client, mode, &except, yes_strict, out).await?,
        SettingsCmd::HostTrust {
            mode,
            pcrs,
            tpm_ca,
            clear_tpm_ca,
            require_tpm_cert,
            exec_watch_keys,
            no_exec_watch,
            force,
        } => {
            let pem = match tpm_ca {
                Some(path) => Some(
                    std::fs::read_to_string(&path)
                        .with_context(|| format!("cannot read {}", path.display()))?,
                ),
                None => clear_tpm_ca.then(String::new),
            };
            let exec_keys =
                (no_exec_watch || !exec_watch_keys.is_empty()).then_some(exec_watch_keys);
            crate::host_trust::set_host_trust(
                client,
                mode,
                &pcrs,
                pem.as_deref(),
                require_tpm_cert,
                exec_keys.as_deref(),
                force,
                out,
            )
            .await?
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum PlacementCmd {
    /// 설정, 불균형, 노드별 부하(CPU 1분·5분, 실제·할당·전체 메모리, 점수 계산에 쓰는 사용률, 요약 경과 시간)
    Status,
    /// 최적 배치 설정을 변경한다(admin). 지정한 값만 변경한다.
    Set(PlacementSet),
    /// 최적 배치의 마지막 회차가 추천한 마이그레이션(auto면 시작한 마이그레이션)
    Recommendations,
    /// 추천을 적용한다: 그 VM을 추천한 노드로 이동하는 마이그레이션 Task를 생성하고 그 id를 표시한다.
    Apply {
        /// 추천 id(전체, 앞부분, 또는 `placement recommendations`가 표시하는 끝 12자)
        id: String,
    },
}

#[derive(Debug, Default, Args)]
struct PlacementSet {
    /// 최적 배치: off(계산하지 않음), recommend(추천만, 기본), auto(자동 마이그레이션)
    #[arg(long, value_enum)]
    mode: Option<PlacementModeArg>,
    /// 점수 정책: balance(균등 분산, 기본), pack(적은 노드에 집중 배치)
    #[arg(long, value_enum)]
    policy: Option<PlacementPolicyArg>,
    /// 불균형 임계값(백분율 1~50, 기본 15)
    #[arg(long, value_name = "PERCENT")]
    threshold: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum PlacementModeArg {
    Off,
    Recommend,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum PlacementPolicyArg {
    Balance,
    Pack,
}

/// `placement set`의 요청 본문(`PATCH /settings`). 준 값만 보내고, 아무것도 없으면 오류다. 범위는 API가 본다.
fn placement_set_body(args: &PlacementSet) -> anyhow::Result<Value> {
    let mut placement = serde_json::Map::new();
    if let Some(mode) = args.mode {
        placement.insert("mode".into(), json!(value_name(mode)));
    }
    if let Some(policy) = args.policy {
        placement.insert("policy".into(), json!(value_name(policy)));
    }
    if let Some(n) = args.threshold {
        placement.insert("threshold".into(), json!(n));
    }
    if placement.is_empty() {
        bail!("give --mode, --policy or --threshold");
    }
    Ok(json!({ "placement": placement }))
}

/// 0.1% 단위 값을 `21.0%`로(없으면 `-`)
fn permille_cell(v: &Value) -> String {
    v.as_u64()
        .map_or_else(|| "-".into(), |n| format!("{:.1}%", n as f64 / 10.0))
}

/// `placement status`의 머리 줄: 설정(빠진 값은 기본값), 불균형, 마지막·다음 실행, 쉬는 이유
fn placement_status_lines(status: &Value) -> Vec<String> {
    let settings = &status["settings"];
    let mode = settings["mode"].as_str().unwrap_or("recommend");
    let policy = settings["policy"].as_str().unwrap_or("balance");
    let threshold = settings["threshold"].as_u64().unwrap_or(15);
    let mut lines = vec![format!(
        "mode: {mode}  policy: {policy}  threshold: {threshold}%"
    )];
    let imbalance = &status["imbalance"];
    lines.push(if imbalance.is_null() {
        "imbalance: -".to_string()
    } else {
        format!(
            "imbalance: {} (cpu {}, memory {})",
            permille_cell(&imbalance["total_pct"]),
            permille_cell(&imbalance["cpu_pct"]),
            permille_cell(&imbalance["mem_pct"])
        )
    });
    let time = |v: &Value| v.as_i64().map_or_else(|| "-".to_string(), unix_time);
    lines.push(format!(
        "last run: {}  next run: {}",
        time(&status["last_run"]),
        time(&status["next_run"])
    ));
    if let Some(paused) = status["paused"].as_str() {
        lines.push(format!("paused: {paused}"));
    }
    lines
}

/// `placement status`의 노드 표 열
const PLACEMENT_NODE_HEADERS: &[&str] = &[
    "NODE",
    "CPU1",
    "CPU5",
    "MEM_USED",
    "MEM_ALLOC",
    "MEM_TOTAL",
    "CPU%",
    "MEM%",
    "VMS",
    "AGE",
];

/// 노드 하나의 부하 행. 요약이 없는 값은 `-`다.
fn placement_node_row(n: &Value) -> Vec<String> {
    vec![
        cell(&n["name"]),
        permille_cell(&n["cpu1_pct"]),
        permille_cell(&n["cpu5_pct"]),
        mib_cell(&n["mem_used_mib"]),
        mib_cell(&n["mem_allocated_mib"]),
        mib_cell(&n["mem_total_mib"]),
        permille_cell(&n["cpu_use_pct"]),
        permille_cell(&n["mem_use_pct"]),
        cell(&n["vms"]),
        n["age_secs"]
            .as_u64()
            .map_or_else(|| "-".into(), |s| format!("{s}s")),
    ]
}

/// `capacity`의 노드 표 열
const CAPACITY_NODE_HEADERS: &[&str] = &[
    "NODE",
    "ONLINE",
    "SHARED",
    "OVERCOMMIT",
    "DEDICATED",
    "CPU",
    "MEMORY",
    "MEM USED",
    "STORAGE",
];

/// `capacity`의 공유 풀 표 열
const CAPACITY_POOL_HEADERS: &[&str] =
    &["POOL", "PROVISIONED", "USED", "TOTAL", "VOLUMES", "NODES"];

/// `capacity`의 노드 행: SHARED는 공유 정책 VM의 vCPU/공유 스레드(`threads − reserved − dedicated_total` — 오버커밋과 같은
/// 셈, 웹 표의 CPU 막대와 같음), DEDICATED는 잡힌 전용 CPU/전용 CPU(리뷰 1), CPU는 노드 전체 사용률, MEMORY는 보통 메모리
/// 할당/보통 메모리(hugepages VM과 풀을 뺌 — 메모리 오버커밋과 같은 셈, 리뷰 2), STORAGE는 로컬 풀 프로비전 합/전체 합
fn capacity_node_row(n: &Value) -> Vec<String> {
    let cpu = &n["cpu"];
    let shared = cpu["threads"].as_u64().unwrap_or(0).saturating_sub(
        cpu["reserved"].as_u64().unwrap_or(0) + cpu["dedicated_total"].as_u64().unwrap_or(0),
    );
    let mem = &n["memory"];
    let normal = |a: &str, b: &str| -> Value {
        match mem[a].as_u64() {
            Some(x) => json!(x.saturating_sub(mem[b].as_u64().unwrap_or(0))),
            None => Value::Null,
        }
    };
    let pools = n["storage"].as_array().cloned().unwrap_or_default();
    let sum = |key: &str| pools.iter().filter_map(|p| p[key].as_u64()).sum::<u64>();
    let storage = if pools.is_empty() {
        "-".to_string()
    } else {
        format!(
            "{}/{}",
            bytes(&json!(sum("provisioned_bytes"))),
            bytes(&json!(sum("total_bytes")))
        )
    };
    let ratio = |v: &Value| {
        v.as_f64()
            .map_or_else(|| "-".into(), |r| format!("x{r:.2}"))
    };
    vec![
        cell(&n["node"]),
        if n["online"].as_bool() == Some(true) {
            "yes"
        } else {
            "no"
        }
        .into(),
        format!("{}/{shared}", cell(&cpu["vcpus_shared"])),
        ratio(&cpu["overcommit"]),
        format!(
            "{}/{}",
            cell(&cpu["dedicated_used"]),
            cell(&cpu["dedicated_total"])
        ),
        percent_cell(&cpu["use_pct"]),
        mib_pair_cell(
            &normal("allocated_mib", "allocated_hugepages_mib"),
            &normal("total_mib", "reserved_mib"),
        ),
        mib_cell(&mem["used_mib"]),
        storage,
    ]
}

/// `capacity`의 공유 풀 행
fn capacity_pool_row(p: &Value) -> Vec<String> {
    vec![
        cell(&p["pool"]),
        bytes(&p["provisioned_bytes"]),
        bytes(&p["used_bytes"]),
        bytes(&p["total_bytes"]),
        cell(&p["volumes"]),
        format!("{}/{}", cell(&p["nodes_ready"]), cell(&p["nodes"])),
    ]
}

async fn capacity(
    client: &Client,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let cap = client.get("/capacity").await?;
    if json_out {
        print_json(out, &cap)?;
        return Ok(());
    }
    let nodes = cap["nodes"].as_array().cloned().unwrap_or_default();
    let rows: Vec<_> = nodes.iter().map(capacity_node_row).collect();
    table(out, CAPACITY_NODE_HEADERS, &rows)?;
    let pools = cap["shared_pools"].as_array().cloned().unwrap_or_default();
    if !pools.is_empty() {
        writeln!(out)?;
        let rows: Vec<_> = pools.iter().map(capacity_pool_row).collect();
        table(out, CAPACITY_POOL_HEADERS, &rows)?;
    }
    // 계획 86: 오버커밋 한도(서버가 수를 보내고 여기서 글로 만든다)
    let limits: Vec<String> = nodes.iter().filter_map(capacity_limit_line).collect();
    if !limits.is_empty() {
        writeln!(out)?;
        for line in limits {
            writeln!(out, "{line}")?;
        }
    }
    if cap["overcommit_suggested"].as_bool() == Some(true) {
        writeln!(out)?;
        writeln!(
            out,
            "overcommit limits are off; see what the recommended ×4.0 / ×1.0 would change with `overcommit preview`"
        )?;
    }
    Ok(())
}

/// `forecast`의 표 열
const FORECAST_HEADERS: &[&str] = &[
    "SCOPE",
    "RESOURCE",
    "NOW",
    "CAPACITY",
    "PER DAY",
    "WARN",
    "FULL (80% RANGE)",
    "STATUS",
];

/// 유닉스 밀리초의 UTC 날(`2026-12-22`)
fn forecast_day(v: &Value) -> Option<String> {
    let ms = v.as_i64()?;
    let t = time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).ok()?;
    Some(t.date().to_string())
}

/// 예측 값 하나(단위에 맞게). `signed`면 앞에 `+`·`-`를 붙인다(하루 증가).
fn forecast_value(v: &Value, unit: &Value, signed: bool) -> String {
    let Some(n) = v.as_f64() else {
        return "-".into();
    };
    let sign = if !signed {
        ""
    } else if n < 0.0 {
        "-"
    } else {
        "+"
    };
    let a = if signed { n.abs() } else { n };
    let body = match unit.as_str() {
        Some("mib") => mib_cell(&json!(a.round() as u64)),
        Some("vcpus") if !signed => format!("{a:.0}"),
        _ => format!("{a:.2}"),
    };
    format!("{sign}{body}")
}

/// `forecast`의 한 줄(추세 하나)
fn forecast_row(scope: &str, resource: &str, t: &Value) -> Vec<String> {
    let unit = &t["unit"];
    let full = match forecast_day(&t["full_at"]) {
        Some(day) => {
            let early = forecast_day(&t["full_range"]["early"]).unwrap_or_else(|| "-".into());
            let late = forecast_day(&t["full_range"]["late"]).unwrap_or_else(|| "later".into());
            format!("{day} ({early} ~ {late})")
        }
        None => "-".into(),
    };
    let mut status = cell(&t["status"]);
    if let Some(n) = t["days_needed"].as_u64().filter(|n| *n > 0) {
        status.push_str(&format!(" ({n} more days)"));
    }
    if t["unsteady"].as_bool() == Some(true) {
        status.push_str(" (unsteady)");
    }
    vec![
        scope.to_string(),
        resource.to_string(),
        forecast_value(&t["current"], unit, false),
        forecast_value(&t["capacity"], unit, false),
        forecast_value(&t["slope_per_day"], unit, true),
        forecast_day(&t["warn_at"]).unwrap_or_else(|| "-".into()),
        full,
        status,
    ]
}

/// `forecast`의 모든 줄: 클러스터, 노드(이름 순), 풀(이름 순)
fn forecast_rows(f: &Value) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for r in ["cpu", "memory", "vcpus_alloc", "memory_alloc"] {
        rows.push(forecast_row("cluster", r, &f["cluster"][r]));
    }
    for n in f["nodes"].as_array().into_iter().flatten() {
        let name = cell(&n["node"]);
        for r in ["cpu", "memory", "vcpus_alloc", "memory_alloc", "data_fs"] {
            rows.push(forecast_row(&name, r, &n[r]));
        }
    }
    for p in f["pools"].as_array().into_iter().flatten() {
        let name = format!("pool {}", cell(&p["pool"]));
        for r in ["used", "provisioned"] {
            rows.push(forecast_row(&name, r, &p[r]));
        }
    }
    rows
}

async fn forecast(
    client: &Client,
    window: u32,
    vcpu_ratio: Option<f64>,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let ratio = vcpu_ratio.map_or_else(String::new, |r| format!("&vcpu_ratio={r}"));
    let f = client
        .get(&format!("/forecast?window={window}{ratio}"))
        .await?;
    if json_out {
        print_json(out, &f)?;
        return Ok(());
    }
    table(out, FORECAST_HEADERS, &forecast_rows(&f))?;
    let partial = &f["partial"];
    for (key, what) in [
        (
            "unreachable",
            "nodes that did not answer (their VMs are left out)",
        ),
        (
            "unsupported",
            "nodes without capacity forecasts (their VMs are left out)",
        ),
        ("unknown_pools", "pools with no node to read their history"),
    ] {
        let names: Vec<String> = partial[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(cell)
            .collect();
        if !names.is_empty() {
            writeln!(out, "{what}: {}", names.join(", "))?;
        }
    }
    Ok(())
}

/// `placement recommendations`의 표 열
const RECOMMENDATION_HEADERS: &[&str] = &["ID", "VM", "FROM", "TO", "REASON", "GAIN", "COST"];

/// 추천 하나의 행. id는 끝 12자다(UUIDv7의 앞부분은 만든 때라 한 회차의 추천끼리 같다).
fn recommendation_row(r: &Value) -> Vec<String> {
    let id = cell(&r["id"]);
    vec![
        id[id.len().saturating_sub(12)..].to_string(),
        cell(&r["vm_name"]),
        cell(&r["from_name"]),
        cell(&r["to_name"]),
        cell(&r["reason"]),
        permille_cell(&r["gain_pct"]),
        mib_cell(&r["cost_mib"]),
    ]
}

/// id가 `key`이거나 `key`로 시작하거나 끝나는 추천(대소문자 무시). 없거나 여럿이면 오류다.
fn find_recommendation<'a>(list: &'a [Value], key: &str) -> anyhow::Result<&'a Value> {
    let key = key.to_lowercase();
    if key.is_empty() {
        bail!("give the recommendation id");
    }
    let found: Vec<&Value> = list
        .iter()
        .filter(|r| {
            r["id"]
                .as_str()
                .is_some_and(|id| id.starts_with(&key) || id.ends_with(&key))
        })
        .collect();
    match found[..] {
        [one] => Ok(one),
        [] => bail!(
            "no recommendation {key}; recommendations are recomputed every run (see `placement recommendations`)"
        ),
        _ => bail!(
            "{} recommendations match {key}; give more of the id",
            found.len()
        ),
    }
}

async fn placement(
    client: &Client,
    cmd: PlacementCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        PlacementCmd::Status => {
            let status = client.get("/placement").await?;
            if json_out {
                print_json(out, &status)?;
            } else {
                for line in placement_status_lines(&status) {
                    writeln!(out, "{line}")?;
                }
                writeln!(out)?;
                let nodes = status["nodes"].as_array().cloned().unwrap_or_default();
                let rows: Vec<_> = nodes.iter().map(placement_node_row).collect();
                table(out, PLACEMENT_NODE_HEADERS, &rows)?;
            }
        }
        PlacementCmd::Set(args) => {
            client
                .patch("/settings", &placement_set_body(&args)?)
                .await?;
            writeln!(out, "placement settings updated")?;
        }
        PlacementCmd::Recommendations => {
            let list = client.get("/placement/recommendations").await?;
            if json_out {
                print_json(out, &list)?;
            } else {
                let items = list.as_array().cloned().unwrap_or_default();
                let rows: Vec<_> = items.iter().map(recommendation_row).collect();
                table(out, RECOMMENDATION_HEADERS, &rows)?;
            }
        }
        PlacementCmd::Apply { id } => {
            let list = client.get("/placement/recommendations").await?;
            let items = list.as_array().cloned().unwrap_or_default();
            let r = find_recommendation(&items, &id)?;
            let task = client
                .post(
                    &format!("/placement/recommendations/{}/apply", cell(&r["id"])),
                    &json!({}),
                )
                .await?;
            if json_out {
                print_json(out, &task)?;
            } else {
                writeln!(
                    out,
                    "vm {}: moving from {} to {} (task {})",
                    cell(&r["vm_name"]),
                    cell(&r["from_name"]),
                    cell(&r["to_name"]),
                    cell(&task["id"])
                )?;
            }
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum SubscriptionCmd {
    /// 구독 상태를 표시한다.
    Show,
    /// 구독 키를 등록한다(기존 키는 교체한다).
    #[command(group(ArgGroup::new("source").required(true).args(["key", "file"])))]
    Set {
        /// `opl2.<payload>.<signature>`(이전 `opl1`도 가능)
        key: Option<String>,
        /// 키가 저장된 파일(`-`면 표준 입력)
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// 구독 키를 삭제한다.
    Remove,
}

/// 구독 상태(`SubscriptionInfo`)를 `키: 값` 줄로. 없는 값은 줄을 쓰지 않는다.
fn subscription_lines(info: &Value) -> Vec<String> {
    let mut state = cell(&info["state"]);
    if info["development"] == true {
        state.push_str(" (development key)");
    }
    let mut lines = vec![format!("state: {state}")];
    for key in ["customer", "level"] {
        if !info[key].is_null() {
            lines.push(format!("{key}: {}", cell(&info[key])));
        }
    }
    let used = cell(&info["used_nodes"]);
    lines.push(match info["nodes"].as_u64() {
        Some(limit) => format!("nodes: {used}/{limit}"),
        None => format!("nodes: {used}"),
    });
    if let Some(at) = info["expires_at"].as_u64() {
        lines.push(format!(
            "expires: {}",
            orbivisor_types::subscription::date(at)
        ));
    }
    lines
}

fn print_subscription(
    out: &mut (dyn Write + Send),
    json_out: bool,
    info: &Value,
) -> anyhow::Result<()> {
    if json_out {
        print_json(out, info)?;
    } else {
        for line in subscription_lines(info) {
            writeln!(out, "{line}")?;
        }
    }
    Ok(())
}

async fn subscription(
    client: &Client,
    cmd: SubscriptionCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        SubscriptionCmd::Show => {
            let info = client.get("/subscription").await?;
            print_subscription(out, json_out, &info)?;
        }
        SubscriptionCmd::Set { key, file } => {
            let key = match key {
                Some(key) => key,
                None => match file {
                    Some(path) if path.as_os_str() == "-" => {
                        read_stdin_key(&mut std::io::stdin().lock())?
                    }
                    file => read_password(file.as_ref(), "")?,
                },
            };
            let info = client
                .put("/subscription", &json!({ "key": key.trim() }))
                .await?;
            print_subscription(out, json_out, &info)?;
        }
        SubscriptionCmd::Remove => {
            client.delete("/subscription").await?;
            writeln!(out, "subscription removed")?;
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum TelemetryCmd {
    /// 텔레메트리 설정과 마지막 전송을 표시한다.
    Show,
    /// 텔레메트리를 활성화한다. 전송 내용은 `preview`로 먼저 확인한다.
    Enable {
        /// 전송할 `https://` 주소. 없으면 현재 엔드포인트(설정 또는 빌드 기본값)
        #[arg(long)]
        endpoint: Option<String>,
    },
    /// 텔레메트리를 비활성화한다(id는 유지된다).
    Disable,
    /// 지금 전송할 보고를 JSON 그대로 표시한다(admin).
    Preview,
    /// 보고에 포함되는 id를 새로 생성한다.
    ResetId,
}

/// `telemetry enable|disable`의 요청 본문(`PATCH /settings`)
fn telemetry_body(enabled: bool, endpoint: Option<&str>) -> Value {
    let mut body = json!({ "telemetry": { "enabled": enabled } });
    if let Some(endpoint) = endpoint {
        body["telemetry"]["endpoint"] = json!(endpoint);
    }
    body
}

/// 설정 리소스의 텔레메트리 부분을 `키: 값` 줄로. 끝점이 없으면 이 oplctl 빌드의 기본 끝점을 보인다.
fn telemetry_lines(settings: &Value) -> Vec<String> {
    let spec = &settings["spec"]["telemetry"];
    let status = &settings["status"]["telemetry"];
    let endpoint = match spec["endpoint"].as_str() {
        Some(endpoint) => endpoint.to_string(),
        None if !orbivisor_types::version::TELEMETRY_URL.is_empty() => {
            format!(
                "{} (build default)",
                orbivisor_types::version::TELEMETRY_URL
            )
        }
        None => "none".into(),
    };
    let last_sent = match status["last_sent_at"].as_i64() {
        Some(at) => unix_time(at),
        None => "never".into(),
    };
    vec![
        format!("enabled: {}", spec["enabled"] == true),
        format!("endpoint: {endpoint}"),
        format!("id: {}", status["id"].as_str().unwrap_or("none")),
        format!("last sent: {last_sent}"),
        format!(
            "last error: {}",
            status["last_error"].as_str().unwrap_or("none")
        ),
    ]
}

async fn telemetry(
    client: &Client,
    cmd: TelemetryCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let settings = match cmd {
        TelemetryCmd::Show => client.get("/settings").await?,
        TelemetryCmd::Enable { endpoint } => {
            client
                .patch("/settings", &telemetry_body(true, endpoint.as_deref()))
                .await?
        }
        TelemetryCmd::Disable => {
            client
                .patch("/settings", &telemetry_body(false, None))
                .await?
        }
        TelemetryCmd::Preview => {
            // 보낼 JSON 그대로 보인다.
            let report = client.get("/telemetry/preview").await?;
            print_json(out, &report)?;
            return Ok(());
        }
        TelemetryCmd::ResetId => client.post("/telemetry/reset-id", &json!({})).await?,
    };
    if json_out {
        print_json(out, &settings)?;
    } else {
        for line in telemetry_lines(&settings) {
            writeln!(out, "{line}")?;
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum RemoteCmd {
    /// 원격 클러스터 목록과 마지막으로 수집한 상태(이름, 클러스터, 버전, 노드 online/total, VM running/total)
    List,
    /// 원격 하나의 설정과 상태를 표시한다(토큰은 id만).
    Show { name: String },
    /// 원격을 등록한다(admin). 서버가 그 클러스터에 연결해 CA 지문과 토큰을 확인한다.
    Add(RemoteAdd),
    /// 원격을 변경한다(admin). 지정한 값만 변경한다. 주소나 지문을 변경하면 토큰도 다시 지정한다.
    Set(RemoteSet),
    /// 원격을 삭제한다(admin). 원격 클러스터의 토큰은 그대로 유지된다.
    Remove { name: String },
    /// 원격 상태를 즉시 다시 수집해 표시한다(admin).
    Refresh { name: String },
    /// 원격 클러스터의 VM 목록(이 클러스터를 거쳐 읽는다)
    Vms { name: String },
    /// 원격 클러스터의 VM을 시작하거나(start) 정지한다(stop — 로컬 `vm stop`처럼 ACPI, `--force`면
    /// 즉시 전원 끄기). 원격 클러스터의 권한은 토큰 소유자의 역할이 정한다. Task를 기다리지 않는다.
    Vm {
        name: String,
        #[arg(value_enum)]
        action: RemoteVmAction,
        vm: String,
        /// stop에서 ACPI 응답을 기다리지 않고 즉시 전원을 끈다.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Args)]
struct RemoteAdd {
    name: String,
    /// 원격 클러스터 노드의 API 주소(`https://<호스트>[:포트]`)
    #[arg(long)]
    url: String,
    /// 원격 클러스터 CA의 지문(`sha256:...`, 원격 노드의 `orbivisorctl cluster status`). 없으면 CA를 가져와
    /// 지문을 표시하고 확인을 요청한다.
    #[arg(long)]
    ca_fingerprint: Option<String>,
    /// 원격 클러스터에서 생성한 API 토큰이 저장된 파일(`-`면 표준 입력 — 이때는 확인을 요청할 수 없으므로
    /// `--ca-fingerprint`나 `--yes`가 필요하다)
    #[arg(long)]
    token_file: PathBuf,
    /// 가져온 CA 지문을 확인 없이 신뢰한다.
    #[arg(long)]
    yes: bool,
}

#[derive(Args)]
struct RemoteSet {
    name: String,
    #[arg(long)]
    url: Option<String>,
    #[arg(long)]
    ca_fingerprint: Option<String>,
    /// 원격이 CA를 교체하는 동안 함께 신뢰할 새 CA의 지문(빈 문자열이면 삭제한다). 추가할 때는 토큰을 다시 지정한다.
    #[arg(long, value_name = "SHA256")]
    next_ca_fingerprint: Option<String>,
    /// 새 API 토큰이 저장된 파일(`-`면 표준 입력). 지정하지 않으면 저장된 토큰을 그대로 유지한다.
    #[arg(long)]
    token_file: Option<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
enum RemoteVmAction {
    Start,
    Stop,
}

/// 원격 VM 동작이 부르는 원격 API의 동작(`/vms/<VM>/actions/<동작>`)과 보일 이름
fn remote_vm_action(
    action: RemoteVmAction,
    force: bool,
) -> anyhow::Result<(&'static str, &'static str)> {
    Ok(match (action, force) {
        (RemoteVmAction::Start, false) => ("start", "start"),
        (RemoteVmAction::Start, true) => bail!("--force is only for stop"),
        (RemoteVmAction::Stop, false) => ("stop", "stop"),
        (RemoteVmAction::Stop, true) => ("stop?mode=force", "force stop"),
    })
}

/// 토큰 파일(`-`면 표준 입력)의 토큰. 앞뒤 공백을 뗀다.
fn read_remote_token(file: &PathBuf) -> anyhow::Result<String> {
    let token = read_secret_file(file)?.trim().to_string();
    if token.is_empty() {
        bail!("the token file is empty");
    }
    Ok(token)
}

/// 받은 CA 지문을 보이고 확인을 받는다. `--yes`면 묻지 않고, 터미널이 아니면 묻지 못하므로
/// `--ca-fingerprint`로 다시 실행하게 한다.
fn confirm_fingerprint(
    actual: &str,
    yes: bool,
    terminal: bool,
    input: &mut dyn std::io::BufRead,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    writeln!(out, "the remote cluster CA fingerprint is {actual}")?;
    if yes {
        return Ok(());
    }
    if !terminal {
        bail!(
            "check the fingerprint (`orbivisorctl cluster status` on a node of the remote cluster) and \
             run again with --ca-fingerprint {actual}"
        );
    }
    write!(out, "Is this the CA of the remote cluster? [y/N] ")?;
    out.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        bail!("cancelled");
    }
    Ok(())
}

/// `<a>/<b>` 모양의 수(`online/total` 등). 모르면 `-`.
fn remote_counts(v: &Value, part: &str) -> String {
    if v.is_null() {
        return "-".into();
    }
    format!("{}/{}", cell(&v[part]), cell(&v["total"]))
}

/// 원격의 상태 칸: 닿으면 `reachable`, 아니면 `unreachable: <이유>`
fn remote_state(status: &Value) -> String {
    if status["reachable"] == true {
        "reachable".into()
    } else {
        format!("unreachable: {}", cell(&status["error"]))
    }
}

/// `remote list`의 열(신선함 — 계획 90-2)
const REMOTE_LIST_HEADERS: &[&str] = &[
    "NAME",
    "CLUSTER",
    "VERSION",
    "NODES",
    "VMS",
    "STATUS",
    "FRESHNESS",
];

/// `remote list`의 한 행
fn remote_row(r: &Value) -> Vec<String> {
    let s = &r["status"];
    vec![
        cell(&r["name"]),
        cell(&s["cluster_name"]),
        cell(&s["version"]),
        remote_counts(&s["nodes"], "online"),
        remote_counts(&s["vms"], "running"),
        remote_state(s),
    ]
}

/// `remote show`의 `키: 값` 줄
fn remote_lines(r: &Value) -> Vec<String> {
    let s = &r["status"];
    let checked = match s["checked_at"].as_i64() {
        Some(at) => unix_time(at),
        None => "never".into(),
    };
    let memory = match s["memory_gib"].as_u64() {
        Some(gib) => format!("{gib} GiB"),
        None => "-".into(),
    };
    let next = r["next_ca_fingerprint"].as_str();
    let next = next.map_or_else(String::new, |n| {
        format!(", {} (next)", crate::ask::clean(n))
    });
    vec![
        format!("name: {}", cell(&r["name"])),
        format!("url: {}", cell(&r["url"])),
        format!("ca fingerprint: {}{next}", cell(&r["ca_fingerprint"])),
        format!("token id: {}", cell(&r["token_id"])),
        format!("status: {}", remote_state(s)),
        format!("changed at: {checked}"),
        format!("cluster: {}", cell(&s["cluster_name"])),
        format!("version: {}", cell(&s["version"])),
        format!("nodes online: {}", remote_counts(&s["nodes"], "online")),
        format!("vms running: {}", remote_counts(&s["vms"], "running")),
        format!("cpus: {}", cell(&s["cpus"])),
        format!("memory: {memory}"),
    ]
}

/// `remote set`의 본문: 지금 원격에 준 것만 바꾼다. 토큰을 주지 않으면 빼서 저장된 토큰을 둔다.
fn remote_set_body(current: &Value, args: &RemoteSet, token: Option<String>) -> Value {
    let mut body = json!({
        "url": args.url.as_deref().map_or_else(|| current["url"].clone(), |u| json!(u)),
        "ca_fingerprint": args
            .ca_fingerprint
            .as_deref()
            .map_or_else(|| current["ca_fingerprint"].clone(), |f| json!(f)),
    });
    if let Some(next) = &args.next_ca_fingerprint {
        body["next_ca_fingerprint"] = json!(next);
    }
    if let Some(token) = token {
        body["token"] = json!(token);
    }
    body
}

async fn remote(
    client: &Client,
    cmd: RemoteCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let show = |out: &mut (dyn Write + Send), r: &Value| -> anyhow::Result<()> {
        if json_out {
            print_json(out, r)?;
        } else {
            for line in remote_lines(r) {
                writeln!(out, "{line}")?;
            }
        }
        Ok(())
    };
    match cmd {
        RemoteCmd::List => {
            let list = client.get("/remotes").await?;
            if json_out {
                // 다른 목록처럼 항목 배열만(계획 90-2 전과 같게)
                print_json(out, &Value::Array(items(&list)))?;
            } else {
                // 신선함 열(계획 90-2): 허브의 fleet 캐시에서(읽지 못하면 `-`)
                let fresh = crate::fleet::freshness_by_remote(client).await;
                let rows: Vec<Vec<String>> = items(&list)
                    .iter()
                    .map(|r| {
                        let mut row = remote_row(r);
                        row.push(
                            r["name"]
                                .as_str()
                                .and_then(|n| fresh.get(n).cloned())
                                .unwrap_or_else(|| "-".into()),
                        );
                        row
                    })
                    .collect();
                table(out, REMOTE_LIST_HEADERS, &rows)?;
            }
        }
        RemoteCmd::Show { name } => {
            show(out, &client.get(&format!("/remotes/{}", seg(&name))).await?)?
        }
        RemoteCmd::Add(args) => {
            // 표준 입력은 토큰을 읽느라 다 썼으므로 지문 확인을 물을 수 없다.
            if args.token_file.as_os_str() == "-" && args.ca_fingerprint.is_none() && !args.yes {
                bail!("reading the token from stdin needs --ca-fingerprint or --yes");
            }
            let token = read_remote_token(&args.token_file)?;
            let fingerprint = match args.ca_fingerprint {
                Some(f) => f,
                None => {
                    let actual = fingerprint(&fetch_ca(&args.url).await?)?;
                    use std::io::IsTerminal;
                    let stdin = std::io::stdin();
                    let terminal = stdin.is_terminal();
                    confirm_fingerprint(&actual, args.yes, terminal, &mut stdin.lock(), out)?;
                    actual
                }
            };
            let body = json!({
                "name": args.name,
                "url": args.url,
                "ca_fingerprint": fingerprint,
                "token": token,
            });
            let created = client.post("/remotes", &body).await?;
            writeln!(
                out,
                "remote {} added ({})",
                args.name,
                remote_state(&created["status"])
            )?;
        }
        RemoteCmd::Set(args) => {
            let token = args
                .token_file
                .as_ref()
                .map(read_remote_token)
                .transpose()?;
            let path = format!("/remotes/{}", seg(&args.name));
            let current = client.get(&path).await?;
            // 읽은 뒤 다른 곳에서 바뀌었으면 412로 멈춘다.
            let r = client
                .request(Method::PUT, &path)
                .header(reqwest::header::IF_MATCH, cell(&current["revision"]))
                .json(&remote_set_body(&current, &args, token));
            client.send(r).await?;
            writeln!(out, "remote {} updated", args.name)?;
        }
        RemoteCmd::Remove { name } => {
            client.delete(&format!("/remotes/{}", seg(&name))).await?;
            writeln!(out, "remote {name} removed")?;
        }
        RemoteCmd::Refresh { name } => {
            let r = client
                .post(
                    &format!("/remotes/{}/actions/refresh", seg(&name)),
                    &json!({}),
                )
                .await?;
            show(out, &r)?;
        }
        RemoteCmd::Vms { name } => {
            let list = client
                .get(&format!("/remotes/{}/api/vms", seg(&name)))
                .await?;
            print_list(out, json_out, &list, VM_HEADERS, vm_row)?;
        }
        RemoteCmd::Vm {
            name,
            action,
            vm,
            force,
        } => {
            let (action, shown) = remote_vm_action(action, force)?;
            let task = client
                .send(client.request(
                    Method::POST,
                    // 동작은 이 파일이 정한 값이고 쿼리를 담으므로 인코딩하지 않는다.
                    &format!(
                        "/remotes/{}/api/vms/{}/actions/{}",
                        seg(&name),
                        seg(&vm),
                        action
                    ),
                ))
                .await?;
            writeln!(
                out,
                "vm {vm} on remote {name}: {shown} requested (task {})",
                cell(&task["id"])
            )?;
        }
    }
    Ok(())
}

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
struct AuditArgs {
    #[command(subcommand)]
    cmd: Option<AuditCmd>,
    /// 이 시각부터: `30m`·`1h`·`7d`(현재 시각 기준 이전)나 RFC 3339. 기본은 `--until`의 24시간 전
    #[arg(long)]
    since: Option<String>,
    /// 이 시각까지(RFC 3339). 기본은 현재 시각
    #[arg(long)]
    until: Option<String>,
    /// 사용자 이름(정확히 일치)
    #[arg(long)]
    user: Option<String>,
    /// 노드 이름
    #[arg(long)]
    node: Option<String>,
    /// 동작(`POST /vms/{key}`)이나 경로에 포함된 문자열
    #[arg(long)]
    action: Option<String>,
    /// 최대 개수(1~5000, 기본 200)
    #[arg(long)]
    limit: Option<u32>,
}

#[derive(Subcommand)]
enum AuditCmd {
    /// 감사 로그 해시 체인 확인(계획 127-1): 모든 노드의 체인과 앵커를 비교한다. 손상된 노드가 있으면 종료 코드 1
    Verify {
        /// 서버 없이 이 감사 로그 파일이나 디렉터리(`audit.log`, `audit.log.N`)를 확인한다(복사본·SIEM 사본)
        #[arg(long, value_name = "PATH")]
        path: Option<PathBuf>,
        /// 줄 서명을 이 클러스터 CA 인증서(`ca.crt`)로 확인한다(계획 151). 서명이 없으면 문제로 처리한다. `--path`와 함께 사용
        #[arg(long, value_name = "FILE", requires = "path")]
        ca: Option<PathBuf>,
        /// 마지막에 서명한 키의 지문이 이 값이어야 한다(`sha256:…` — 미리 확보해 둔 값). `--path`와 함께 사용
        #[arg(long, value_name = "SHA256", requires = "path")]
        key_fingerprint: Option<String>,
        /// 뒤 서명이 포함하는 앞 줄까지 모든 서명을 확인한다(느림). `--path`와 함께 사용
        #[arg(long, requires = "path")]
        every_signature: bool,
    },
}

/// `--since`: 기간(`30m`·`1h`·`7d`, 초 `s`도)이면 지금(`now_ms`)에서 뺀 유닉스 밀리초, 아니면
/// 그대로(RFC 3339나 밀리초) 보내 서버가 푼다.
fn audit_since(s: &str, now_ms: u64) -> String {
    match audit_duration_ms(s) {
        Some(ms) => now_ms.saturating_sub(ms).to_string(),
        None => s.to_string(),
    }
}

/// `30m`·`1h`·`7d`(초 `s`도) 같은 기간의 밀리초. 기간이 아니면 None
fn audit_duration_ms(s: &str) -> Option<u64> {
    let unit = match s.chars().last()? {
        's' => 1_000,
        'm' => 60_000,
        'h' => 3_600_000,
        'd' => 86_400_000,
        _ => return None,
    };
    let n = s[..s.len() - 1].parse::<u64>().ok()?;
    Some(n.saturating_mul(unit))
}

/// 유닉스 밀리초를 `2026-11-06T09:30:05Z`처럼(UTC)
fn unix_ms_time(ms: u64) -> String {
    match time::OffsetDateTime::from_unix_timestamp((ms / 1000) as i64) {
        Ok(t) => format!(
            "{}T{:02}:{:02}:{:02}Z",
            t.date(),
            t.hour(),
            t.minute(),
            t.second()
        ),
        Err(_) => ms.to_string(),
    }
}

/// `audit`의 표 한 줄
fn audit_row(e: &Value) -> Vec<String> {
    // 대상이 없으면 detail(예: `audit.dropped`의 수, 로그인의 `username=…`)
    let target = match (e["target"]["kind"].as_str(), e["target"]["key"].as_str()) {
        (Some(kind), Some(key)) => format!("{kind}/{key}"),
        _ => e["detail"].as_str().unwrap_or("-").to_string(),
    };
    vec![
        e["time"].as_u64().map_or_else(|| "-".into(), unix_ms_time),
        cell(&e["node"]),
        cell(&e["user"]),
        cell(&e["ip"]),
        cell(&e["action"]),
        target,
        cell(&e["status"]),
    ]
}

/// `GET /audit`를 부르고 표로 보인다. 읽지 못한 노드, 감사 로그를 끈 노드와 잘림은 표 뒤
/// `err`(stderr)에 알린다.
async fn audit(
    client: &Client,
    args: AuditArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut dyn Write,
) -> anyhow::Result<()> {
    if args.until.is_some()
        && args
            .since
            .as_deref()
            .is_some_and(|s| audit_duration_ms(s).is_some())
    {
        bail!("a relative --since cannot be combined with --until; give a time");
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let query: Vec<(&str, String)> = [
        ("since", args.since.map(|s| audit_since(&s, now_ms))),
        ("until", args.until),
        ("user", args.user),
        ("node", args.node),
        ("action", args.action),
        ("limit", args.limit.map(|n| n.to_string())),
    ]
    .into_iter()
    .filter_map(|(k, v)| v.map(|v| (k, v)))
    .collect();
    let mut r = client.request(Method::GET, "/audit");
    if !query.is_empty() {
        r = r.query(&query);
    }
    let resp = client.send(r).await?;
    if json_out {
        print_json(out, &resp)?;
        return Ok(());
    }
    let rows: Vec<Vec<String>> = resp["entries"]
        .as_array()
        .map(|a| a.iter().map(audit_row).collect())
        .unwrap_or_default();
    table(
        out,
        &["TIME", "NODE", "USER", "IP", "ACTION", "TARGET", "STATUS"],
        &rows,
    )?;
    let unreachable: Vec<&str> = resp["unreachable"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !unreachable.is_empty() {
        writeln!(
            err,
            "warning: no audit records from: {}",
            unreachable.join(", ")
        )?;
    }
    let disabled: Vec<&str> = resp["disabled"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !disabled.is_empty() {
        writeln!(
            err,
            "note: the audit log is disabled on: {}",
            disabled.join(", ")
        )?;
    }
    if resp["truncated"] == true {
        writeln!(
            err,
            "note: more entries match; narrow the range or raise --limit"
        )?;
    }
    Ok(())
}

/// `--watch`가 다시 읽는 간격(측정 간격과 같다)
const STATS_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// CPU 사용률 칸(`12.3%`)
fn percent_cell(v: &Value) -> String {
    v.as_f64()
        .map_or_else(|| "-".into(), |n| format!("{n:.1}%"))
}

/// MiB 값을 사람이 읽기 쉽게
fn mib_cell(v: &Value) -> String {
    v.as_u64()
        .map_or_else(|| "-".into(), |n| bytes(&json!(n.saturating_mul(1 << 20))))
}

/// 사용/전체 MiB 칸(`1.0GiB/4.0GiB`). 둘 중 하나라도 없으면 `-`
fn mib_pair_cell(used: &Value, total: &Value) -> String {
    if used.is_null() || total.is_null() {
        return "-".into();
    }
    format!("{}/{}", mib_cell(used), mib_cell(total))
}

/// 바이트/초 칸(`1.5KiB/s`)
fn rate_cell(v: &Value) -> String {
    v.as_f64().map_or_else(
        || "-".into(),
        |n| format!("{}/s", bytes(&json!(n.max(0.0).round() as u64))),
    )
}

/// 초당 횟수 칸
fn iops_cell(v: &Value) -> String {
    v.as_f64().map_or_else(|| "-".into(), |n| format!("{n:.1}"))
}

/// 점의 측정 시각 칸
fn sample_time(s: &Value) -> String {
    s["t"].as_u64().map_or_else(|| "-".into(), unix_ms_time)
}

/// 지표 요청을 보낸다. `--watch`면 일시 오류는 stderr에 찍고 `None`이다(다음 회차에 다시 읽는다).
/// 401·403·404(로그인·권한·없는 대상)는 다시 읽어도 같으므로 끝낸다.
async fn send_stats_request(
    client: &Client,
    r: reqwest::RequestBuilder,
    watch: bool,
    err: &mut dyn Write,
) -> anyhow::Result<Option<Value>> {
    match client.send(r).await {
        Ok(resp) => Ok(Some(resp)),
        Err(e) if watch && !ends_stats_watch(&e) => {
            writeln!(err, "error: {e:#}")?;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// `--watch`를 끝내는 오류(401·403·404)
fn ends_stats_watch(e: &anyhow::Error) -> bool {
    e.downcast_ref::<NotLoggedIn>().is_some()
        || e.downcast_ref::<ApiError>().is_some_and(|api| {
            matches!(
                api.code.as_str(),
                "unauthorized" | "forbidden" | "not_found"
            )
        })
}

/// `-o json`: 응답 그대로. `--watch`면 회차마다 한 줄(JSON Lines)이다.
fn print_stats_json(out: &mut dyn Write, resp: &Value, watch: bool) -> anyhow::Result<()> {
    if watch {
        writeln!(out, "{}", serde_json::to_string(resp)?)?;
    } else {
        print_json(out, resp)?;
    }
    Ok(())
}

/// 지표 응답의 `unreachable`(답하지 않은 노드)·`unsupported`(옛 노드)를 `err`(stderr)에 알린다.
fn metrics_warnings(resp: &Value, err: &mut dyn Write) -> std::io::Result<()> {
    let names = |key: &str| -> Vec<&str> {
        resp[key]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    };
    let unreachable = names("unreachable");
    if !unreachable.is_empty() {
        writeln!(err, "warning: no metrics from: {}", unreachable.join(", "))?;
    }
    let unsupported = names("unsupported");
    if !unsupported.is_empty() {
        writeln!(
            err,
            "note: these nodes do not report metrics yet: {}",
            unsupported.join(", ")
        )?;
    }
    Ok(())
}

/// `node stats`의 열
const NODE_STATS_HEADERS: &[&str] = &[
    "NODE",
    "TIME",
    "CPU",
    "MEMORY",
    "DISK READ",
    "DISK WRITE",
    "NET RX",
    "NET TX",
    "DATA FS",
];

/// `node stats`의 한 행. 점이 없으면(`null`) 이름 말고는 모두 `-`다.
fn node_stats_row(name: &str, s: &Value) -> Vec<String> {
    vec![
        name.to_string(),
        sample_time(s),
        percent_cell(&s["cpu"]),
        mib_pair_cell(&s["mem_used_mib"], &s["mem_total_mib"]),
        rate_cell(&s["disk_read_bps"]),
        rate_cell(&s["disk_write_bps"]),
        rate_cell(&s["net_rx_bps"]),
        rate_cell(&s["net_tx_bps"]),
        mib_pair_cell(&s["fs_used_mib"], &s["fs_total_mib"]),
    ]
}

/// `node stats`가 읽기마다 이어 쓰는 것
#[derive(Default)]
struct NodeStatsState {
    /// 노드 id → 이름
    names: std::collections::HashMap<String, String>,
    /// 노드 id → 받은 마지막 점
    last: std::collections::HashMap<String, Value>,
    /// 지금까지 응답에 나온 노드 id
    seen: std::collections::HashSet<String>,
    /// 지금까지 본 노드 가운데 직전 응답에 빠진 노드 id
    missing: std::collections::HashSet<String>,
    /// 다음 읽기의 `since`: 응답에 나온 노드의 마지막 `t` 가운데 가장 이른 것(빠진 노드는 셈에서 뺀다).
    /// 점이 없는 노드가 있거나 빠졌던 노드가 이번에 돌아왔으면 없음 — 돌아온 노드의 시계가 늦어도 그 줄이
    /// 멈추지 않게 한 번은 모든 점을 받는다.
    since: Option<i64>,
}

/// `node stats`: `GET /metrics/nodes`를 읽어 보인다. `watch`면 5초마다 새 점만 다시 읽어 새 표를 이어 찍는다.
async fn node_stats(
    client: &Client,
    watch: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut dyn Write,
) -> anyhow::Result<()> {
    let mut state = NodeStatsState::default();
    if !json_out {
        for n in items(&client.get("/nodes").await?) {
            state.names.insert(cell(&n["id"]), cell(&n["name"]));
        }
    }
    loop {
        node_stats_round(client, &mut state, watch, json_out, out, err).await?;
        if !watch {
            return Ok(());
        }
        tokio::time::sleep(STATS_EVERY).await;
        if !json_out {
            writeln!(out)?;
        }
    }
}

/// `node stats`의 읽기 한 번. 표는 응답의 노드마다 그 노드의 마지막 점이다(이번에 새 점이 없으면 전에 받은
/// 점). `-o json`은 응답 그대로이고 stderr에 쓰지 않는다.
async fn node_stats_round(
    client: &Client,
    state: &mut NodeStatsState,
    watch: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut dyn Write,
) -> anyhow::Result<()> {
    let mut r = client.request(Method::GET, "/metrics/nodes");
    if let Some(since) = state.since {
        r = r.query(&[("since", since)]);
    }
    let Some(resp) = send_stats_request(client, r, watch, err).await? else {
        return Ok(());
    };
    let nodes = resp["nodes"].as_array().cloned().unwrap_or_default();
    let ids: std::collections::HashSet<String> = nodes.iter().map(|n| cell(&n["node"])).collect();
    let returned = state.missing.iter().any(|id| ids.contains(id));
    state.missing = state.seen.difference(&ids).cloned().collect();
    state.seen.extend(ids);
    let mut since: Option<Option<i64>> = returned.then_some(None);
    for n in &nodes {
        let id = cell(&n["node"]);
        if let Some(s) = n["samples"].as_array().and_then(|a| a.last()) {
            state.last.insert(id.clone(), s.clone());
        }
        let t = state.last.get(&id).and_then(|s| s["t"].as_i64());
        since = Some(match since {
            None => t,
            Some(m) => m.zip(t).map(|(m, t)| m.min(t)),
        });
    }
    state.since = since.flatten();
    if json_out {
        return print_stats_json(out, &resp, watch);
    }
    let rows: Vec<Vec<String>> = nodes
        .iter()
        .map(|n| {
            let id = cell(&n["node"]);
            let name = state.names.get(&id).unwrap_or(&id);
            node_stats_row(name, state.last.get(&id).unwrap_or(&Value::Null))
        })
        .collect();
    table(out, NODE_STATS_HEADERS, &rows)?;
    metrics_warnings(&resp, err)?;
    Ok(())
}

/// `vm stats`의 열
const VM_STATS_HEADERS: &[&str] = &[
    "TIME",
    "CPU",
    "MEMORY",
    "DISK READ",
    "DISK WRITE",
    "READ IOPS",
    "WRITE IOPS",
    "NET RX",
    "NET TX",
];

/// `vm stats`의 한 행
fn vm_stats_row(s: &Value) -> Vec<String> {
    vec![
        sample_time(s),
        percent_cell(&s["cpu"]),
        mib_cell(&s["mem_rss_mib"]),
        rate_cell(&s["disk_read_bps"]),
        rate_cell(&s["disk_write_bps"]),
        iops_cell(&s["disk_read_iops"]),
        iops_cell(&s["disk_write_iops"]),
        rate_cell(&s["net_rx_bps"]),
        rate_cell(&s["net_tx_bps"]),
    ]
}

/// `vm stats`가 읽기마다 이어 쓰는 것
#[derive(Default)]
struct VmStatsState {
    /// 받은 마지막 점
    last: Option<Value>,
    /// 다음 읽기의 `since`(마지막 점의 `t`)
    since: Option<i64>,
}

#[derive(Subcommand)]
enum MetricsCmd {
    /// VM별 할당량(vCPU·메모리·디스크 크기 합계)과 최근 사용량(CPU·메모리 RSS·디스크 I/O·네트워크). 읽기 권한이 있는
    /// VM만, 꺼진 VM은 사용량이 `-`다(`GET /metrics/vms`).
    Vms(MetricsVmsArgs),
}

#[derive(Args, Debug)]
struct MetricsVmsArgs {
    /// 이 VM만(이름이나 id, 200개까지). 없으면 모든 VM
    vms: Vec<String>,
    /// 정렬: 이름순 또는 최근 값이 큰 순
    #[arg(long, value_enum, default_value = "name")]
    sort: UsageSort,
    /// 표시할 VM 수(1~100, 기본 25)
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=100))]
    limit: Option<u16>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum UsageSort {
    Name,
    Cpu,
    Memory,
    DiskIo,
    Network,
}

impl UsageSort {
    /// API 값(`sort=`)
    fn api(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::DiskIo => "disk_io",
            Self::Network => "network",
        }
    }
}

/// `metrics vms`의 열
const METRICS_VMS_HEADERS: &[&str] = &[
    "NAME", "STATE", "VCPU", "MEMORY", "DISK", "CPU", "MEM USED", "DISK I/O", "NET",
];

/// 두 비율 칸의 합(둘 다 없으면 `null`)
fn rate_sum(a: &Value, b: &Value) -> Value {
    match (a.as_f64(), b.as_f64()) {
        (None, None) => Value::Null,
        (a, b) => json!(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
    }
}

/// `metrics vms`의 한 행: 할당과 마지막 점. 사용을 읽지 못한 VM은 상태에 까닭을 붙인다.
fn metrics_vms_row(v: &Value) -> Vec<String> {
    let usage = v["usage"].as_str().unwrap_or("-");
    let phase = cell(&v["phase"]);
    let state = match usage {
        "unavailable" | "unsupported" => format!("{phase} ({usage})"),
        _ => phase,
    };
    let last = v["samples"]
        .as_array()
        .and_then(|a| a.last())
        .cloned()
        .unwrap_or(Value::Null);
    vec![
        cell(&v["name"]),
        state,
        cell(&v["alloc"]["vcpus"]),
        mib_cell(&v["alloc"]["memory_mib"]),
        bytes(&v["alloc"]["disk_bytes"]),
        percent_cell(&last["cpu"]),
        mib_cell(&last["mem_rss_mib"]),
        rate_cell(&rate_sum(&last["disk_read_bps"], &last["disk_write_bps"])),
        rate_cell(&rate_sum(&last["net_rx_bps"], &last["net_tx_bps"])),
    ]
}

/// `metrics vms`: `GET /metrics/vms`를 읽어 VM마다 한 줄로 보인다. `-o json`은 응답 그대로다.
async fn metrics_vms(
    client: &Client,
    args: &MetricsVmsArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut dyn Write,
) -> anyhow::Result<()> {
    let mut q = vec![("sort", args.sort.api().to_string())];
    if let Some(limit) = args.limit {
        q.push(("limit", limit.to_string()));
    }
    if !args.vms.is_empty() {
        q.push(("vms", args.vms.join(",")));
    }
    let resp = client
        .send(client.request(Method::GET, "/metrics/vms").query(&q))
        .await?;
    if json_out {
        print_json(out, &resp)?;
        return Ok(());
    }
    let vms = resp["vms"].as_array().cloned().unwrap_or_default();
    let rows: Vec<Vec<String>> = vms.iter().map(metrics_vms_row).collect();
    table(out, METRICS_VMS_HEADERS, &rows)?;
    metrics_warnings(&resp, err)?;
    let total = resp["total"].as_u64().unwrap_or(0);
    if total > vms.len() as u64 {
        writeln!(
            err,
            "note: showing {} of {total} VMs; use --limit or name the VMs",
            vms.len()
        )?;
    }
    Ok(())
}

/// `vm stats`: `GET /vms/{key}/metrics`를 읽어 보인다. `watch`면 5초마다 새 점만 다시 읽어 새 표를 이어 찍는다.
async fn vm_stats(
    client: &Client,
    vm: &str,
    watch: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut dyn Write,
) -> anyhow::Result<()> {
    let mut state = VmStatsState::default();
    loop {
        vm_stats_round(client, vm, &mut state, watch, json_out, out, err).await?;
        if !watch {
            return Ok(());
        }
        tokio::time::sleep(STATS_EVERY).await;
        if !json_out {
            writeln!(out)?;
        }
    }
}

/// `vm stats`의 읽기 한 번. 표는 마지막 점 한 줄이다(이번에 새 점이 없으면 전에 받은 점). 점이 하나도 없으면
/// 머리만 찍고 stderr에 알린다. `-o json`은 응답 그대로이고 stderr에 쓰지 않는다.
async fn vm_stats_round(
    client: &Client,
    vm: &str,
    state: &mut VmStatsState,
    watch: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut dyn Write,
) -> anyhow::Result<()> {
    let mut r = client.request(Method::GET, &format!("/vms/{}/metrics", seg(vm)));
    if let Some(since) = state.since {
        r = r.query(&[("since", since)]);
    }
    let Some(resp) = send_stats_request(client, r, watch, err).await? else {
        return Ok(());
    };
    if let Some(s) = resp["samples"].as_array().and_then(|a| a.last()) {
        state.since = s["t"].as_i64();
        state.last = Some(s.clone());
    }
    if json_out {
        return print_stats_json(out, &resp, watch);
    }
    let rows: Vec<Vec<String>> = state.last.iter().map(vm_stats_row).collect();
    table(out, VM_STATS_HEADERS, &rows)?;
    metrics_warnings(&resp, err)?;
    if state.last.is_none() {
        writeln!(
            err,
            "note: no metrics yet; the VM is off or started less than 10 seconds ago"
        )?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Role {
    Admin,
    Operator,
    Viewer,
    /// 읽기와 감사 로그 읽기(계획 151)
    Auditor,
    /// 전역 역할 없음: 권한은 grant로만 부여된다(계획 62).
    None,
}

#[derive(Subcommand)]
enum UserCmd {
    List,
    Create {
        name: String,
        #[arg(long, value_enum)]
        role: Role,
        #[arg(long)]
        password_file: Option<PathBuf>,
    },
    /// 비밀번호를 변경한다.
    Passwd {
        name: String,
        #[arg(long)]
        password_file: Option<PathBuf>,
        /// 본인 비밀번호를 변경할 때 현재 비밀번호가 저장된 파일. 없으면 터미널에서 입력받는다.
        #[arg(long)]
        current_password_file: Option<PathBuf>,
    },
    Delete {
        name: String,
    },
    /// 사용자의 2단계 인증 요소를 모두 삭제하고 세션을 종료한다(admin, 본인은 불가). API 토큰은 유지된다.
    #[command(name = "2fa-reset")]
    TwoFactorReset {
        name: String,
    },
    /// 연속 로그인 실패로 잠긴 계정을 잠금 해제한다(admin, 계획 127). `--local`은 로그인 없이 이 노드의 제어 소켓을 사용한다
    /// (노드 root — 관리자가 모두 잠겼을 때).
    Unlock {
        name: String,
        #[arg(long)]
        local: bool,
        #[command(flatten)]
        socket: LocalArgs,
    },
}

#[derive(Subcommand)]
enum TokenCmd {
    List,
    /// 새 토큰을 생성해 출력한다. 다시 확인할 수 없다.
    Create {
        name: String,
        /// 권한 범위 `PRIVILEGES@TARGET`(예: `vm.power,vm.console@/teamA`). 토큰의 권한은 내 권한과 이 범위의
        /// 교집합이다. 대상을 여러 개 지정하려면 같은 권한으로 여러 번 지정한다. 대상은 `root`, 폴더(`/teamA`, `network:/lan`),
        /// `vm/NAME`, `network/NAME`, `storage-pool/NAME`.
        #[arg(long, value_name = "PRIVILEGES@TARGET")]
        scope: Vec<String>,
        /// 만료: `30d`·`90d`·`1y`(일·년), RFC 3339 시각, `never`(클러스터 정책이 허용할 때만). 생략하면 서버 기본값(90일).
        #[arg(long, value_name = "30d|90d|1y|RFC3339|never")]
        expires: Option<String>,
        /// 자동 교체 가능 토큰(원격 연결용 — `POST /auth/tokens/self/rotate`). 만료 기한이 있어야 한다.
        #[arg(long)]
        rotatable: bool,
    },
    Delete {
        token: String,
    },
}

/// `token create --expires` → 요청 칸(`expires_at` 또는 `no_expiry`). `now`는 유닉스 초.
fn token_expiry(s: &str, now: u64) -> Result<(&'static str, Value), String> {
    if s == "never" {
        return Ok(("no_expiry", json!(true)));
    }
    let span = |n: &str, unit: u64| {
        n.parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .map(|n| now + n * unit)
    };
    let at = if let Some(d) = s.strip_suffix('d') {
        span(d, 86_400)
    } else if let Some(y) = s.strip_suffix('y') {
        span(y, 365 * 86_400)
    } else {
        None
    };
    match at {
        Some(at) => Ok(("expires_at", json!(at))),
        None => crate::vmware::parse_time(s)
            .map(|at| ("expires_at", json!(at)))
            .map_err(|_| {
                format!("--expires must be <days>d, <years>y, an RFC 3339 time or never, got {s:?}")
            }),
    }
}

#[derive(Subcommand)]
enum RealmCmd {
    List,
    /// 영역 설정을 표시한다(서비스 계정 비밀번호·클라이언트 비밀은 설정 여부만).
    Show {
        name: String,
    },
    /// LDAP 영역을 생성한다.
    AddLdap(RealmAdd),
    /// LDAP 영역을 변경한다. 지정한 값만 변경한다.
    SetLdap(RealmSet),
    /// OIDC 영역을 생성한다. IdP에는 `<노드 주소>/api/v1/auth/oidc/callback`을 리디렉트 URI로 등록한다.
    AddOidc(RealmAddOidc),
    /// OIDC 영역을 변경한다. 지정한 값만 변경한다.
    SetOidc(RealmSetOidc),
    /// SAML 영역을 생성한다. IdP에는 `realm show`의 서비스 공급자 값(또는 메타데이터 주소)을 등록한다.
    AddSaml(RealmAddSaml),
    /// SAML 영역을 변경한다. 지정한 값만 변경한다.
    SetSaml(RealmSetSaml),
    /// SCIM 프로비저닝: IdP가 이 영역의 사용자와 그룹을 관리한다(OIDC·SAML 영역).
    Scim {
        #[command(subcommand)]
        cmd: RealmScimCmd,
    },
    /// 영역을 삭제한다. 그 영역 사용자들의 세션과 토큰은 중지된다.
    Remove {
        name: String,
    },
    /// 영역을 테스트한다(사용자를 생성하지 않는다). LDAP은 사용자 이름과 비밀번호로 디렉터리를,
    /// OIDC는 입력 없이 IdP의 discovery 문서와 키를, SAML은 입력 없이 IdP 인증서와 만료일을 확인한다.
    Test {
        name: String,
        /// 영역 내 사용자 이름(`@영역` 없이). LDAP 영역에는 필수이고, OIDC·SAML 영역이면 무시한다(경고).
        #[arg(long)]
        user: Option<String>,
        /// 비밀번호가 저장된 파일(`-`면 표준 입력). 없으면 터미널에서 입력받는다.
        #[arg(long, requires = "user")]
        password_file: Option<PathBuf>,
    },
}

#[derive(Args)]
struct RealmAdd {
    name: String,
    /// `ldap://host[:port]`(StartTLS) 또는 `ldaps://host[:port]`
    #[arg(long)]
    url: String,
    /// 사용자를 검색할 기준 DN
    #[arg(long)]
    base_dn: String,
    #[command(flatten)]
    ldap: LdapArgs,
}

#[derive(Args)]
struct RealmSet {
    name: String,
    #[arg(long)]
    url: Option<String>,
    #[arg(long)]
    base_dn: Option<String>,
    #[command(flatten)]
    ldap: LdapArgs,
    /// 저장된 서비스 계정 비밀번호를 삭제한다. 서비스 계정 DN이 남아 있으면 안 된다(`--clear-bind-dn`).
    #[arg(long, conflicts_with = "bind_password_file")]
    clear_bind_password: bool,
    /// 서비스 계정 DN과 비밀번호를 삭제한다(익명 검색).
    #[arg(long, conflicts_with_all = ["bind_dn", "bind_password_file"])]
    clear_bind_dn: bool,
    /// CA를 삭제한다(시스템 루트 사용).
    #[arg(long, conflicts_with = "ca_file")]
    clear_ca: bool,
    /// 기본 역할을 삭제한다(일치하는 그룹이 없으면 로그인 거부).
    #[arg(long, conflicts_with = "default_role")]
    clear_default_role: bool,
    /// 그룹 → 역할 표를 비운다.
    #[arg(long, conflicts_with = "groups")]
    clear_groups: bool,
}

#[derive(Args)]
struct RealmAddOidc {
    name: String,
    /// IdP의 issuer(`https://...`). discovery 문서의 `issuer`와 정확히 일치해야 한다.
    #[arg(long)]
    issuer: String,
    /// IdP에 등록한 클라이언트 ID
    #[arg(long)]
    client_id: String,
    #[command(flatten)]
    oidc: OidcArgs,
}

#[derive(Args)]
struct RealmSetOidc {
    name: String,
    #[arg(long)]
    issuer: Option<String>,
    #[arg(long)]
    client_id: Option<String>,
    #[command(flatten)]
    oidc: OidcArgs,
    /// 저장된 클라이언트 비밀을 삭제한다(공개 클라이언트).
    #[arg(long, conflicts_with = "client_secret_file")]
    clear_client_secret: bool,
    /// CA를 삭제한다(시스템 루트 사용).
    #[arg(long, conflicts_with = "ca_file")]
    clear_ca: bool,
    /// 기본 역할을 삭제한다(일치하는 그룹이 없으면 로그인 거부).
    #[arg(long, conflicts_with = "default_role")]
    clear_default_role: bool,
    /// 그룹 → 역할 표를 비운다.
    #[arg(long, conflicts_with = "groups")]
    clear_groups: bool,
}

#[derive(Args)]
struct RealmAddSaml {
    name: String,
    #[command(flatten)]
    saml: SamlArgs,
}

#[derive(Args)]
struct RealmSetSaml {
    name: String,
    #[command(flatten)]
    saml: SamlArgs,
    /// 직접 지정한 서비스 공급자 entity ID를 삭제한다(기본값 사용).
    #[arg(long, conflicts_with = "sp_entity_id")]
    clear_sp_entity_id: bool,
    /// 사용자 이름 속성을 삭제한다(NameID 사용).
    #[arg(long, conflicts_with = "username_attribute")]
    clear_username_attribute: bool,
    /// 기본 역할을 삭제한다(일치하는 그룹이 없으면 로그인 거부).
    #[arg(long, conflicts_with = "default_role")]
    clear_default_role: bool,
    /// 그룹 → 역할 표를 비운다.
    #[arg(long, conflicts_with = "groups")]
    clear_groups: bool,
}

/// `realm add-saml`과 `set-saml`의 공통 옵션
#[derive(Args)]
struct SamlArgs {
    /// IdP 메타데이터(XML) 파일. entity ID·로그인 주소·서명 인증서를 여기서 읽는다.
    #[arg(long)]
    metadata_file: Option<PathBuf>,
    /// IdP의 entity ID(메타데이터 대신 직접 지정할 때)
    #[arg(long)]
    idp_entity_id: Option<String>,
    /// IdP의 로그인 주소(`https://...`, HTTP-Redirect)
    #[arg(long)]
    sso_url: Option<String>,
    /// IdP의 서명 인증서(PEM) 파일(여러 번 지정 가능). set-saml에서 지정하면 목록 전체를 변경한다.
    #[arg(long = "certificate-file", value_name = "FILE")]
    certificate_files: Vec<PathBuf>,
    /// IdP에 등록할 서비스 공급자 entity ID. 없으면 영역마다 다른 기본값
    #[arg(long)]
    sp_entity_id: Option<String>,
    /// 사용자 이름을 담은 속성. 없으면 NameID
    #[arg(long)]
    username_attribute: Option<String>,
    /// 그룹을 담은 속성(기본 groups)
    #[arg(long)]
    groups_attribute: Option<String>,
    /// 로그인 화면에 표시할 이름
    #[arg(long)]
    display: Option<String>,
    /// 그룹 속성 값을 가진 사용자의 역할(`<그룹>=<role>`, 여러 번 지정 가능). set-saml에서 지정하면 표 전체를 변경한다.
    #[arg(long = "group", value_name = "GROUP=ROLE", value_parser = parse_group_role)]
    groups: Vec<(String, Role)>,
    /// 일치하는 그룹이 없을 때의 역할. 없으면 해당 사용자의 로그인을 거부한다.
    #[arg(long, value_enum)]
    default_role: Option<Role>,
}

#[derive(Subcommand)]
enum RealmScimCmd {
    /// SCIM 주소, 토큰, 마지막 요청, 프로비저닝된 사용자와 그룹을 표시한다.
    Status { name: String },
    /// SCIM 토큰을 생성하고 값을 한 번 출력한다. 첫 토큰이면 SCIM이 활성화되고, 그때부터 IdP가 등록한 사용자만 로그인할 수 있다.
    /// 토큰은 2개까지 둘 수 있어, 새 토큰을 IdP에 등록한 후 이전 토큰을 삭제하면 중단 없이 교체된다.
    CreateToken {
        name: String,
        /// 만료(`365d`, `1y`, RFC 3339 시각). 기본 365일(클러스터의 API 토큰 정책이 더 짧으면 그 기간)
        #[arg(long)]
        expires: Option<String>,
    },
    /// SCIM 토큰을 삭제한다. 마지막 토큰이면 SCIM이 비활성화된다(사용자와 역할은 유지, IdP가 비활성화한 사용자는 계속 비활성).
    DeleteToken { name: String, token: String },
}

/// `realm add-oidc`와 `set-oidc`의 공통 옵션
#[derive(Args)]
struct OidcArgs {
    /// 클라이언트 비밀이 저장된 파일(`-`면 표준 입력). 없으면 공개 클라이언트(PKCE만)
    #[arg(long)]
    client_secret_file: Option<PathBuf>,
    /// 요청할 scope(여러 번 지정 가능, `openid` 필수). set-oidc에서 지정하면 목록 전체를 변경한다.
    #[arg(long = "scope", value_name = "SCOPE")]
    scopes: Vec<String>,
    /// 사용자 이름을 담은 클레임(기본 preferred_username)
    #[arg(long)]
    username_claim: Option<String>,
    /// 그룹(문자열 배열)을 담은 클레임(기본 groups)
    #[arg(long)]
    groups_claim: Option<String>,
    /// IdP 인증서를 확인할 CA(PEM) 파일. 없으면 시스템 루트
    #[arg(long)]
    ca_file: Option<PathBuf>,
    /// IdP 요청별 시간 제한(초)
    #[arg(long)]
    timeout: Option<u64>,
    /// 로그인 화면에 표시할 이름
    #[arg(long)]
    display: Option<String>,
    /// 그룹 클레임 값을 가진 사용자의 역할(`<그룹>=<role>`, 여러 번 지정 가능). set-oidc에서 지정하면 표 전체를 변경한다.
    #[arg(long = "group", value_name = "GROUP=ROLE", value_parser = parse_group_role)]
    groups: Vec<(String, Role)>,
    /// 일치하는 그룹이 없을 때의 역할. 없으면 해당 사용자의 로그인을 거부한다.
    #[arg(long, value_enum)]
    default_role: Option<Role>,
}

/// `realm add-ldap`과 `set-ldap`의 공통 옵션
#[derive(Args)]
struct LdapArgs {
    /// 사용자를 검색할 때 바인드할 서비스 계정. 없으면 익명으로 검색한다.
    #[arg(long)]
    bind_dn: Option<String>,
    /// 서비스 계정 비밀번호가 저장된 파일(`-`면 표준 입력)
    #[arg(long)]
    bind_password_file: Option<PathBuf>,
    /// 사용자 검색 필터. `{username}`이 로그인 이름으로 치환된다.
    #[arg(long)]
    user_filter: Option<String>,
    /// 그룹 DN을 담은 사용자 속성(기본 memberOf)
    #[arg(long)]
    group_attr: Option<String>,
    /// 서버 인증서를 확인할 CA(PEM) 파일. 없으면 시스템 루트
    #[arg(long)]
    ca_file: Option<PathBuf>,
    /// 연결과 작업별 시간 제한(초)
    #[arg(long)]
    timeout: Option<u64>,
    /// 로그인 화면에 표시할 이름
    #[arg(long)]
    display: Option<String>,
    /// 그룹에 속한 사용자의 역할(`<그룹 DN>=<role>`, 여러 번 지정 가능). set-ldap에서 지정하면 표 전체를 변경한다.
    #[arg(long = "group", value_name = "DN=ROLE", value_parser = parse_group_role)]
    groups: Vec<(String, Role)>,
    /// 일치하는 그룹이 없을 때의 역할. 없으면 해당 사용자의 로그인을 거부한다.
    #[arg(long, value_enum)]
    default_role: Option<Role>,
}

/// `--group`의 `<그룹 DN>=<role>`. DN에 `=`가 있으므로 마지막 `=`에서 나눈다.
fn parse_group_role(s: &str) -> Result<(String, Role), String> {
    let (group, role) = s
        .rsplit_once('=')
        .ok_or_else(|| format!("invalid group {s:?}: use <group DN>=<role>"))?;
    let role = Role::from_str(role, true).map_err(|_| {
        format!("invalid role {role:?} in {s:?}: use admin, operator, viewer, auditor or none")
    })?;
    if group.trim().is_empty() {
        return Err(format!("invalid group {s:?}: use <group DN>=<role>"));
    }
    Ok((group.to_string(), role))
}

/// 파일에서 읽은 영역 값들(서비스 계정 비밀번호, CA)
#[derive(Default)]
struct LdapFiles {
    bind_password: Option<String>,
    ca_pem: Option<String>,
}

impl LdapFiles {
    fn read(args: &LdapArgs) -> anyhow::Result<Self> {
        Ok(Self {
            bind_password: args
                .bind_password_file
                .as_ref()
                .map(read_secret_file)
                .transpose()?,
            ca_pem: args
                .ca_file
                .as_ref()
                .map(|f| {
                    std::fs::read_to_string(f)
                        .with_context(|| format!("cannot read {}", f.display()))
                })
                .transpose()?,
        })
    }
}

/// 비밀번호 파일(`-`면 표준 입력). 끝의 줄바꿈만 뗀다.
fn read_secret_file(path: &PathBuf) -> anyhow::Result<String> {
    if path.as_os_str() == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut s)
            .context("cannot read standard input")?;
        return Ok(s.trim_end_matches(['\r', '\n']).to_string());
    }
    read_password(Some(path), "")
}

fn group_roles(groups: &[(String, Role)]) -> Value {
    groups
        .iter()
        .map(|(group, role)| json!({ "group": group, "role": value_name(*role) }))
        .collect()
}

/// `realm add-ldap`의 `POST /realms` 본문. 주지 않은 선택은 서버 기본값이다.
fn realm_add_body(args: &RealmAdd, files: LdapFiles) -> Value {
    let l = &args.ldap;
    let mut backend = json!({ "kind": "ldap", "url": args.url, "base_dn": args.base_dn });
    let optional = [
        ("bind_dn", l.bind_dn.clone().map(Value::from)),
        ("bind_password", files.bind_password.map(Value::from)),
        ("user_filter", l.user_filter.clone().map(Value::from)),
        ("group_attr", l.group_attr.clone().map(Value::from)),
        ("ca_pem", files.ca_pem.map(Value::from)),
        ("timeout_secs", l.timeout.map(Value::from)),
    ];
    for (key, value) in optional {
        if let Some(value) = value {
            backend[key] = value;
        }
    }
    let mut body = json!({
        "name": args.name,
        "backend": backend,
        "roles": new_roles(&l.groups, l.default_role)
    });
    if let Some(display) = &l.display {
        body["display"] = json!(display);
    }
    body
}

/// 만들 영역의 그룹 → 역할 표와 기본 역할
fn new_roles(groups: &[(String, Role)], default: Option<Role>) -> Value {
    let mut roles = json!({ "groups": group_roles(groups) });
    if let Some(role) = default {
        roles["default"] = json!(value_name(role));
    }
    roles
}

/// 바꿀 영역의 역할: 지금 표(`current`)에 준 것만 바꾼다.
fn changed_roles(
    current: &Value,
    groups: &[(String, Role)],
    default: Option<Role>,
    clear_groups: bool,
    clear_default_role: bool,
) -> Value {
    let mut roles = current.clone();
    if !groups.is_empty() {
        roles["groups"] = group_roles(groups);
    }
    if clear_groups {
        roles["groups"] = json!([]);
    }
    if let Some(role) = default {
        roles["default"] = json!(value_name(role));
    }
    if clear_default_role && let Some(r) = roles.as_object_mut() {
        r.remove("default");
    }
    roles
}

/// `set-ldap`·`set-oidc`가 바꿀 영역의 종류가 맞는지
fn ensure_kind(current: &Value, name: &str, kind: &str) -> anyhow::Result<()> {
    if current["backend"]["kind"] != kind {
        anyhow::bail!(
            "realm {name} is not an {} realm (its kind is {})",
            kind.to_uppercase(),
            cell(&current["backend"]["kind"])
        );
    }
    Ok(())
}

/// 파일에서 읽은 OIDC 영역 값들(클라이언트 비밀, CA)
#[derive(Default)]
struct OidcFiles {
    client_secret: Option<String>,
    ca_pem: Option<String>,
}

impl OidcFiles {
    fn read(args: &OidcArgs) -> anyhow::Result<Self> {
        Ok(Self {
            client_secret: args
                .client_secret_file
                .as_ref()
                .map(read_secret_file)
                .transpose()?,
            ca_pem: args
                .ca_file
                .as_ref()
                .map(|f| {
                    std::fs::read_to_string(f)
                        .with_context(|| format!("cannot read {}", f.display()))
                })
                .transpose()?,
        })
    }
}

/// `realm add-oidc`·`set-oidc`가 준 선택 값들(이름과 값)
fn oidc_options(o: &OidcArgs, files: OidcFiles) -> [(&'static str, Option<Value>); 6] {
    [
        ("client_secret", files.client_secret.map(Value::from)),
        (
            "scopes",
            (!o.scopes.is_empty()).then(|| Value::from(o.scopes.clone())),
        ),
        ("username_claim", o.username_claim.clone().map(Value::from)),
        ("groups_claim", o.groups_claim.clone().map(Value::from)),
        ("ca_pem", files.ca_pem.map(Value::from)),
        ("timeout_secs", o.timeout.map(Value::from)),
    ]
}

/// `realm add-oidc`의 `POST /realms` 본문. 주지 않은 선택은 서버 기본값이다.
fn realm_add_oidc_body(args: &RealmAddOidc, files: OidcFiles) -> Value {
    let o = &args.oidc;
    let mut backend = json!({ "kind": "oidc", "issuer": args.issuer, "client_id": args.client_id });
    for (key, value) in oidc_options(o, files) {
        if let Some(value) = value {
            backend[key] = value;
        }
    }
    let mut body = json!({
        "name": args.name,
        "backend": backend,
        "roles": new_roles(&o.groups, o.default_role)
    });
    if let Some(display) = &o.display {
        body["display"] = json!(display);
    }
    body
}

/// `realm set-oidc`의 `PUT /realms/{name}` 본문: 지금 영역(`RealmView`)에 준 것만 바꾼다.
/// 클라이언트 비밀은 주지 않으면 빼서(서버가 저장된 값을 둔다 — issuer·client_id·CA를 바꾸면
/// 서버가 400으로 다시 달라고 한다) 보내고, 지울 때는 빈 글이다.
fn realm_set_oidc_body(
    current: &Value,
    args: &RealmSetOidc,
    files: OidcFiles,
) -> anyhow::Result<Value> {
    ensure_kind(current, &args.name, "oidc")?;
    let o = &args.oidc;
    let mut backend = current["backend"].clone();
    if let Some(b) = backend.as_object_mut() {
        b.remove("has_client_secret");
    }
    let mut changes = vec![
        ("issuer", args.issuer.clone().map(Value::from)),
        ("client_id", args.client_id.clone().map(Value::from)),
    ];
    changes.extend(oidc_options(o, files));
    if args.clear_client_secret {
        changes.push(("client_secret", Some(json!(""))));
    }
    for (key, value) in changes {
        if let Some(value) = value {
            backend[key] = value;
        }
    }
    if args.clear_ca
        && let Some(b) = backend.as_object_mut()
    {
        b.remove("ca_pem");
    }
    let roles = changed_roles(
        &current["roles"],
        &o.groups,
        o.default_role,
        args.clear_groups,
        args.clear_default_role,
    );
    let mut body = json!({ "backend": backend, "roles": roles });
    if let Some(display) = o
        .display
        .clone()
        .or_else(|| current["display"].as_str().map(str::to_string))
    {
        body["display"] = json!(display);
    }
    Ok(body)
}

/// `realm add-saml`·`set-saml`의 파일을 읽은 `backend` 칸들. 메타데이터를 주면 서버가 빈 칸을 거기서 채운다.
fn saml_options(s: &SamlArgs) -> anyhow::Result<Vec<(&'static str, Value)>> {
    let read = |f: &PathBuf| {
        std::fs::read_to_string(f).with_context(|| format!("cannot read {}", f.display()))
    };
    let mut out = Vec::new();
    if let Some(f) = &s.metadata_file {
        out.push(("metadata_xml", json!(read(f)?)));
        // 바꿀 때도 메타데이터의 값이 지금 값을 대신하게 비운다. 직접 준 값은 아래에서 다시 넣는다.
        out.push(("idp_entity_id", json!("")));
        out.push(("sso_url", json!("")));
        out.push(("certificates", json!([])));
    }
    if !s.certificate_files.is_empty() {
        let pems = s
            .certificate_files
            .iter()
            .map(read)
            .collect::<anyhow::Result<Vec<_>>>()?;
        out.push(("certificates", json!(pems)));
    }
    for (key, value) in [
        ("idp_entity_id", &s.idp_entity_id),
        ("sso_url", &s.sso_url),
        ("sp_entity_id", &s.sp_entity_id),
        ("username_attribute", &s.username_attribute),
        ("groups_attribute", &s.groups_attribute),
    ] {
        if let Some(v) = value {
            out.push((key, json!(v)));
        }
    }
    Ok(out)
}

/// `realm add-saml`의 `POST /realms` 본문
fn realm_add_saml_body(args: &RealmAddSaml) -> anyhow::Result<Value> {
    let s = &args.saml;
    let mut backend = json!({ "kind": "saml" });
    for (key, value) in saml_options(s)? {
        backend[key] = value;
    }
    let mut body = json!({
        "name": args.name,
        "backend": backend,
        "roles": new_roles(&s.groups, s.default_role)
    });
    if let Some(display) = &s.display {
        body["display"] = json!(display);
    }
    Ok(body)
}

/// `realm set-saml`의 `PUT /realms/{name}` 본문: 지금 영역(`RealmView`)에 준 것만 바꾼다.
fn realm_set_saml_body(current: &Value, args: &RealmSetSaml) -> anyhow::Result<Value> {
    ensure_kind(current, &args.name, "saml")?;
    let s = &args.saml;
    let mut backend = current["backend"].clone();
    for (key, value) in saml_options(s)? {
        backend[key] = value;
    }
    if let Some(b) = backend.as_object_mut() {
        // 보기에만 있는 칸
        b.remove("certificates_expire_at");
        b.remove("effective_sp_entity_id");
        if args.clear_sp_entity_id {
            b.remove("sp_entity_id");
        }
        if args.clear_username_attribute {
            b.remove("username_attribute");
        }
    }
    let roles = changed_roles(
        &current["roles"],
        &s.groups,
        s.default_role,
        args.clear_groups,
        args.clear_default_role,
    );
    let mut body = json!({ "backend": backend, "roles": roles });
    if let Some(display) = s
        .display
        .clone()
        .or_else(|| current["display"].as_str().map(str::to_string))
    {
        body["display"] = json!(display);
    }
    Ok(body)
}

/// `realm set-ldap`의 `PUT /realms/{name}` 본문: 지금 영역(`RealmView`)에 준 것만 바꾼다.
/// 서비스 계정 비밀번호는 주지 않으면 빼서(서버가 저장된 값을 둔다 — url·bind_dn·CA를 바꾸면
/// 서버가 400으로 다시 달라고 한다) 보내고, 지울 때는 빈 글이다.
fn realm_set_body(current: &Value, args: &RealmSet, files: LdapFiles) -> anyhow::Result<Value> {
    ensure_kind(current, &args.name, "ldap")?;
    let l = &args.ldap;
    let mut backend = current["backend"].clone();
    if let Some(b) = backend.as_object_mut() {
        b.remove("has_bind_password");
    }
    let changes = [
        ("url", args.url.clone().map(Value::from)),
        ("base_dn", args.base_dn.clone().map(Value::from)),
        ("bind_dn", l.bind_dn.clone().map(Value::from)),
        ("user_filter", l.user_filter.clone().map(Value::from)),
        ("group_attr", l.group_attr.clone().map(Value::from)),
        ("ca_pem", files.ca_pem.map(Value::from)),
        ("timeout_secs", l.timeout.map(Value::from)),
        (
            "bind_password",
            if args.clear_bind_password || args.clear_bind_dn {
                Some(json!(""))
            } else {
                files.bind_password.map(Value::from)
            },
        ),
    ];
    for (key, value) in changes {
        if let Some(value) = value {
            backend[key] = value;
        }
    }
    if let Some(b) = backend.as_object_mut() {
        if args.clear_bind_dn {
            b.remove("bind_dn");
        }
        if args.clear_ca {
            b.remove("ca_pem");
        }
        // 서비스 계정 DN에는 비밀번호가 있어야 한다.
        if args.clear_bind_password && b.get("bind_dn").is_some_and(Value::is_string) {
            anyhow::bail!(
                "--clear-bind-password needs --clear-bind-dn (or give --bind-password-file)"
            );
        }
    }
    let roles = changed_roles(
        &current["roles"],
        &l.groups,
        l.default_role,
        args.clear_groups,
        args.clear_default_role,
    );
    let mut body = json!({ "backend": backend, "roles": roles });
    if let Some(display) = l
        .display
        .clone()
        .or_else(|| current["display"].as_str().map(str::to_string))
    {
        body["display"] = json!(display);
    }
    Ok(body)
}

/// OIDC 영역의 콜백 경로. IdP에는 노드 주소 뒤에 붙여 리디렉트 URI로 등록한다.
const OIDC_CALLBACK_PATH: &str = "/api/v1/auth/oidc/callback";

/// `realm show`의 `키: 값` 줄
fn realm_lines(realm: &Value) -> Vec<String> {
    let b = &realm["backend"];
    let set = |v: bool| if v { "set" } else { "none" };
    let ca = if b["ca_pem"].is_string() {
        "custom (PEM)"
    } else {
        "system roots"
    };
    let mut lines = vec![
        format!("name: {}", cell(&realm["name"])),
        format!("display: {}", cell(&realm["display"])),
        format!("kind: {}", cell(&b["kind"])),
    ];
    if b["kind"] == "oidc" {
        let scopes: Vec<String> = b["scopes"]
            .as_array()
            .map(|a| a.iter().map(cell).collect())
            .unwrap_or_default();
        lines.extend([
            format!("issuer: {}", cell(&b["issuer"])),
            format!("client id: {}", cell(&b["client_id"])),
            format!("client secret: {}", set(b["has_client_secret"] == true)),
            format!("scopes: {}", scopes.join(" ")),
            format!("username claim: {}", cell(&b["username_claim"])),
            format!("groups claim: {}", cell(&b["groups_claim"])),
            format!("ca: {ca}"),
            format!("timeout: {}s", cell(&b["timeout_secs"])),
            // IdP에는 노드 주소 뒤에 이 경로를 붙여 리디렉트 URI로 등록한다.
            format!("callback path: {OIDC_CALLBACK_PATH}"),
        ]);
    } else if b["kind"] == "saml" {
        // IdP에는 노드 주소 뒤에 이 경로들을 붙여 등록한다.
        let path = format!("/api/v1/auth/saml/{}", cell(&realm["name"]));
        let expiries: Vec<String> = b["certificates_expire_at"]
            .as_array()
            .map(|a| a.iter().map(crate::cert::when).collect())
            .unwrap_or_default();
        lines.extend([
            format!("idp entity id: {}", cell(&b["idp_entity_id"])),
            format!("sso url: {}", cell(&b["sso_url"])),
            format!("certificates expire: {}", expiries.join(", ")),
            format!(
                "username attribute: {}",
                b["username_attribute"].as_str().unwrap_or("NameID")
            ),
            format!("groups attribute: {}", cell(&b["groups_attribute"])),
            format!("sp entity id: {}", cell(&b["effective_sp_entity_id"])),
            format!("acs path: {path}/acs"),
            format!("metadata path: {path}/metadata"),
        ]);
    } else {
        lines.extend([
            format!("url: {}", cell(&b["url"])),
            format!("base dn: {}", cell(&b["base_dn"])),
            format!("bind dn: {}", cell(&b["bind_dn"])),
            format!("bind password: {}", set(b["has_bind_password"] == true)),
            format!("user filter: {}", cell(&b["user_filter"])),
            format!("group attribute: {}", cell(&b["group_attr"])),
            format!("ca: {ca}"),
            format!("timeout: {}s", cell(&b["timeout_secs"])),
        ]);
    }
    let groups = realm["roles"]["groups"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if groups.is_empty() {
        lines.push("groups: none".into());
    } else {
        lines.push("groups:".into());
        for g in &groups {
            lines.push(format!("  {} = {}", cell(&g["group"]), cell(&g["role"])));
        }
    }
    lines.push(format!(
        "default role: {}",
        realm["roles"]["default"].as_str().unwrap_or("none")
    ));
    if realm["scim_enabled"] == true {
        lines.push("scim: enabled".into());
    }
    lines
}

/// `realm scim status`의 `키: 값` 줄
fn scim_lines(scim: &Value) -> Vec<String> {
    let mut lines = vec![
        format!(
            "scim: {}",
            if scim["enabled"] == true {
                "enabled"
            } else {
                "disabled"
            }
        ),
        format!("path: {}", cell(&scim["path"])),
        format!(
            "last request: {}",
            if scim["last_request_at"].is_null() {
                "never".into()
            } else {
                crate::cert::when(&scim["last_request_at"])
            }
        ),
        format!(
            "users: {} ({} disabled)",
            cell(&scim["users"]),
            cell(&scim["disabled_users"])
        ),
    ];
    if scim["unprovisioned_users"].as_u64().unwrap_or(0) > 0 {
        let names: Vec<String> = scim["unprovisioned"]
            .as_array()
            .map(|a| a.iter().map(cell).collect())
            .unwrap_or_default();
        lines.push(format!(
            "not provisioned: {} ({})",
            cell(&scim["unprovisioned_users"]),
            names.join(", ")
        ));
    }
    let list = |key: &str| scim[key].as_array().cloned().unwrap_or_default();
    lines.push("tokens:".into());
    for t in list("tokens") {
        lines.push(format!(
            "  {} expires {}",
            cell(&t["id"]),
            crate::cert::when(&t["expires_at"])
        ));
    }
    lines.push("groups:".into());
    for g in list("groups") {
        lines.push(format!(
            "  {}: {} members, role {}",
            cell(&g["display_name"]),
            cell(&g["members"]),
            g["role"].as_str().unwrap_or("none")
        ));
    }
    lines
}

async fn realm_scim(
    client: &Client,
    cmd: RealmScimCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        RealmScimCmd::Status { name } => {
            let scim = client.get(&format!("/realms/{}/scim", seg(&name))).await?;
            if json_out {
                print_json(out, &scim)?;
            } else {
                for line in scim_lines(&scim) {
                    writeln!(out, "{line}")?;
                }
            }
        }
        RealmScimCmd::CreateToken { name, expires } => {
            let mut body = json!({});
            if let Some(e) = &expires {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                match token_expiry(e, now).map_err(anyhow::Error::msg)? {
                    ("expires_at", at) => body["expires_at"] = at,
                    _ => bail!("a SCIM token must have an expiry"),
                }
            }
            let created = client
                .post(&format!("/realms/{}/scim-tokens", seg(&name)), &body)
                .await?;
            writeln!(out, "{}", cell(&created["secret"]))?;
        }
        RealmScimCmd::DeleteToken { name, token } => {
            client
                .delete(&format!(
                    "/realms/{}/scim-tokens/{}",
                    seg(&name),
                    seg(&token)
                ))
                .await?;
            writeln!(out, "SCIM token {token} deleted")?;
        }
    }
    Ok(())
}

async fn realm(
    client: &Client,
    cmd: RealmCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        RealmCmd::List => {
            let list = client.get("/realms").await?;
            print_list(
                out,
                json_out,
                &list,
                &["NAME", "DISPLAY", "KIND", "URL"],
                |r| {
                    vec![
                        cell(&r["name"]),
                        cell(&r["display"]),
                        cell(&r["backend"]["kind"]),
                        // OIDC 영역은 issuer, SAML 영역은 로그인 주소
                        cell(match r["backend"]["kind"].as_str() {
                            Some("oidc") => &r["backend"]["issuer"],
                            Some("saml") => &r["backend"]["sso_url"],
                            _ => &r["backend"]["url"],
                        }),
                    ]
                },
            )?;
        }
        RealmCmd::Show { name } => {
            let realm = client.get(&format!("/realms/{}", seg(&name))).await?;
            if json_out {
                print_json(out, &realm)?;
            } else {
                for line in realm_lines(&realm) {
                    writeln!(out, "{line}")?;
                }
            }
        }
        RealmCmd::AddLdap(args) => {
            let files = LdapFiles::read(&args.ldap)?;
            client
                .post("/realms", &realm_add_body(&args, files))
                .await?;
            writeln!(out, "realm {} created", args.name)?;
        }
        RealmCmd::SetLdap(args) => {
            let files = LdapFiles::read(&args.ldap)?;
            let path = format!("/realms/{}", seg(&args.name));
            let current = client.get(&path).await?;
            // 읽은 뒤 다른 곳에서 바뀌었으면 412로 멈춘다.
            let r = client
                .request(Method::PUT, &path)
                .header(reqwest::header::IF_MATCH, cell(&current["revision"]))
                .json(&realm_set_body(&current, &args, files)?);
            client.send(r).await?;
            writeln!(out, "realm {} updated", args.name)?;
        }
        RealmCmd::AddOidc(args) => {
            let files = OidcFiles::read(&args.oidc)?;
            client
                .post("/realms", &realm_add_oidc_body(&args, files))
                .await?;
            writeln!(out, "realm {} created", args.name)?;
        }
        RealmCmd::SetOidc(args) => {
            let files = OidcFiles::read(&args.oidc)?;
            let path = format!("/realms/{}", seg(&args.name));
            let current = client.get(&path).await?;
            // 읽은 뒤 다른 곳에서 바뀌었으면 412로 멈춘다.
            let r = client
                .request(Method::PUT, &path)
                .header(reqwest::header::IF_MATCH, cell(&current["revision"]))
                .json(&realm_set_oidc_body(&current, &args, files)?);
            client.send(r).await?;
            writeln!(out, "realm {} updated", args.name)?;
        }
        RealmCmd::AddSaml(args) => {
            client.post("/realms", &realm_add_saml_body(&args)?).await?;
            writeln!(out, "realm {} created", args.name)?;
        }
        RealmCmd::SetSaml(args) => {
            let path = format!("/realms/{}", seg(&args.name));
            let current = client.get(&path).await?;
            // 읽은 뒤 다른 곳에서 바뀌었으면 412로 멈춘다.
            let r = client
                .request(Method::PUT, &path)
                .header(reqwest::header::IF_MATCH, cell(&current["revision"]))
                .json(&realm_set_saml_body(&current, &args)?);
            client.send(r).await?;
            writeln!(out, "realm {} updated", args.name)?;
        }
        RealmCmd::Scim { cmd } => realm_scim(client, cmd, json_out, out).await?,
        RealmCmd::Remove { name } => {
            client.delete(&format!("/realms/{}", seg(&name))).await?;
            writeln!(out, "realm {name} removed")?;
        }
        RealmCmd::Test {
            name,
            user,
            password_file,
        } => {
            // OIDC·SAML 영역은 입력 없이 시험한다(LDAP 영역이면 서버가 사용자를 달라고 한다).
            let realm = client.get(&format!("/realms/{}", seg(&name))).await?;
            let kind = realm["backend"]["kind"].as_str().unwrap_or_default();
            let sso = kind == "oidc" || kind == "saml";
            if sso && user.is_some() {
                eprintln!(
                    "warning: --user is ignored for an {} realm",
                    kind.to_uppercase()
                );
            }
            let body = match &user {
                Some(user) if !sso => {
                    let password = match &password_file {
                        Some(f) => read_secret_file(f)?,
                        None => read_password(None, "Password: ")?,
                    };
                    json!({ "username": user, "password": password })
                }
                _ => json!({}),
            };
            let result = client
                .post(&format!("/realms/{}/actions/test", seg(&name)), &body)
                .await?;
            let steps = result["steps"].as_array().cloned().unwrap_or_default();
            if json_out {
                print_json(out, &result)?;
            } else {
                let rows: Vec<Vec<String>> = steps
                    .iter()
                    .map(|s| {
                        let ok = if s["ok"] == true { "ok" } else { "failed" };
                        vec![cell(&s["name"]), ok.into(), cell(&s["message"])]
                    })
                    .collect();
                table(out, &["STEP", "RESULT", "MESSAGE"], &rows)?;
            }
            // 사용자 결과(DN·그룹·역할)는 LDAP 시험에만 있다.
            if !json_out && kind == "ldap" {
                writeln!(out, "dn: {}", cell(&result["dn"]))?;
                let groups: Vec<String> = result["groups"]
                    .as_array()
                    .map(|a| a.iter().map(cell).collect())
                    .unwrap_or_default();
                writeln!(
                    out,
                    "groups: {}",
                    if groups.is_empty() {
                        "-".into()
                    } else {
                        groups.join(", ")
                    }
                )?;
                writeln!(out, "role: {}", result["role"].as_str().unwrap_or("none"))?;
            }
            if let Some(failed) = steps.iter().find(|s| s["ok"] != true) {
                bail!("realm {name}: the {} step failed", cell(&failed["name"]));
            }
        }
    }
    Ok(())
}

/// `1024`, `512M`, `10G`처럼 쓴다.
pub(crate) fn parse_size(s: &str) -> Result<u64, String> {
    let s = s.trim();
    let (num, shift) = match s.chars().last() {
        Some('K' | 'k') => (&s[..s.len() - 1], 10),
        Some('M' | 'm') => (&s[..s.len() - 1], 20),
        Some('G' | 'g') => (&s[..s.len() - 1], 30),
        Some('T' | 't') => (&s[..s.len() - 1], 40),
        _ => (s, 0),
    };
    let n: u64 = num.parse().map_err(|_| format!("invalid size {s:?}"))?;
    n.checked_mul(1 << shift)
        .ok_or_else(|| format!("size {s:?} is too large"))
}

pub(crate) fn read_password(file: Option<&PathBuf>, prompt: &str) -> anyhow::Result<String> {
    match file {
        Some(path) => Ok(std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?
            .trim_end_matches(['\r', '\n'])
            .to_string()),
        None => Ok(rpassword::prompt_password(prompt)?),
    }
}

/// 표준 입력의 구독 키(앞뒤 공백을 다듬음). 키를 명령줄에 두지 않으려고 쓴다.
pub(crate) fn read_stdin_key(input: &mut dyn std::io::Read) -> anyhow::Result<String> {
    let mut key = String::new();
    input
        .read_to_string(&mut key)
        .context("cannot read the key from standard input")?;
    Ok(key.trim().to_string())
}

fn value_name<T: ValueEnum>(v: T) -> String {
    v.to_possible_value().unwrap().get_name().to_string()
}

/// 볼륨 형식. 주지 않았으면 풀을 읽어 그 종류의 기본값으로 정한다. 공유 LVM 풀이면 클러스터 기능도 읽는다(모든 노드가
/// `lvm-shared-qcow2`를 알 때만 qcow2 — 읽지 못하면(옛 서버) raw).
async fn volume_format(
    client: &Client,
    pool: &str,
    format: Option<Format>,
) -> anyhow::Result<Format> {
    match format {
        Some(f) => Ok(f),
        None => {
            let read = client.get(&format!("/storage-pools/{}", seg(pool))).await;
            let pool = read.with_context(|| {
                format!(
                    "cannot read storage pool {pool:?} to choose a volume format; pass --format"
                )
            })?;
            let qcow2_ok = pool["spec"]["backend"]["kind"] == "lvm-shared"
                && client.get("/cluster/features").await.is_ok_and(|c| {
                    c["features"]
                        .as_array()
                        .is_some_and(|f| f.iter().any(|f| f == "lvm-shared-qcow2"))
                });
            Ok(pool_volume_format(&pool, qcow2_ok))
        }
    }
}

/// 풀 종류의 기본 볼륨 형식(서버의 `default_pool_format`): LVM-thin·ZFS·RBD는 raw(스냅샷은 블록 스냅샷), 공유 LVM은
/// `lvm_shared_qcow2`(모든 노드가 앎)면 qcow2 아니면 raw, 파일 풀은 qcow2
fn pool_volume_format(pool: &Value, lvm_shared_qcow2: bool) -> Format {
    let kind = &pool["spec"]["backend"]["kind"];
    if kind == "lvm-thin"
        || kind == "zfs"
        || kind == "rbd"
        || (kind == "lvm-shared" && !lvm_shared_qcow2)
    {
        Format::Raw
    } else {
        Format::Qcow2
    }
}

/// `volume import --pool-file POOL/FILE`의 본문(계획 97)
fn pool_file_body(
    name: &str,
    pool: &str,
    pool_file: &str,
    node: Option<String>,
    iso: bool,
    source_format: Option<SourceFormat>,
    format: Option<Format>,
) -> anyhow::Result<Value> {
    let Some((source_pool, file)) = pool_file
        .split_once('/')
        .filter(|(p, f)| !p.is_empty() && !f.is_empty())
    else {
        anyhow::bail!("--pool-file must be POOL/FILE, not {pool_file:?}");
    };
    let mut body = json!({ "name": name, "pool": pool, "source_pool": source_pool, "file": file });
    if let Some(node) = node {
        body["node"] = json!(node);
    }
    if iso {
        body["content"] = json!("iso");
    }
    if let Some(f) = source_format {
        body["source_format"] = json!(value_name(f));
    }
    if let Some(f) = format {
        body["format"] = json!(value_name(f));
    }
    Ok(body)
}

const IMPORT_FILE_HEADERS: &[&str] = &["NAME", "SIZE", "FORMAT", "MODIFIED", "NODES"];

fn import_file_rows(files: &Value) -> Vec<Vec<String>> {
    files
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| {
            let nodes: Vec<&str> = f["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            vec![
                f["name"].as_str().unwrap_or("").to_string(),
                bytes(&f["size_bytes"]),
                f["format"].as_str().unwrap_or("").to_string(),
                f["modified_ms"]
                    .as_u64()
                    .map(unix_ms_time)
                    .unwrap_or_default(),
                nodes.join(","),
            ]
        })
        .collect()
}

/// 이미지 파일을 `POST /volumes/import`(쿼리 `query`)로 올리고 가져오기 Task를 기다린다. 파일을 보내기 전에 서버가
/// 받을 수 있는지(`/volumes/import/check`) 확인한다.
pub(crate) async fn upload_volume(
    client: &Client,
    query: &[(&str, &str)],
    file: &std::path::Path,
) -> anyhow::Result<()> {
    let size = tokio::fs::metadata(file)
        .await
        .with_context(|| format!("cannot read {}", file.display()))?
        .len()
        .to_string();
    let mut check = query.to_vec();
    check.push(("size", size.as_str()));
    client
        .send(
            client
                .request(Method::POST, "/volumes/import/check")
                .query(&check),
        )
        .await?;
    let task = client.upload("/volumes/import", query, file).await?;
    client.wait_task(&task).await?;
    Ok(())
}

/// 명령을 실행하고 결과를 `out`에 쓴다. 인자 오류는 `clap::Error`로 돌려준다.
pub async fn run<I, T>(args: I, out: &mut (dyn Write + Send)) -> anyhow::Result<()>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = Cli::try_parse_from(args)?;
    // 명령 처리 future(명령마다의 future를 모두 품어 수 KB)는 힙에 둔다. 디버그 빌드에서는 이 future가 크면
    // 이 함수를 await하는 쪽(E2E 시험은 `ctl` 호출마다)의 스택 틀이 함께 커지고, clap의 명령 트리 만들기(디버그
    // 빌드에서 수백 KB)가 명령 처리의 큰 poll 틀 위에 쌓여 2 MiB 스레드 스택을 넘친다.
    Box::pin(run_cli(cli, out)).await
}

async fn run_cli(cli: Cli, out: &mut (dyn Write + Send)) -> anyhow::Result<()> {
    if cli.output == Output::Haproxy
        && !matches!(
            cli.cmd,
            Cmd::Cluster {
                cmd: ClusterCmd::ApiEndpoints
            }
        )
    {
        bail!("-o haproxy is only for `orbivisorctl cluster api-endpoints`");
    }
    if cli.output == Output::Csv && !matches!(cli.cmd, Cmd::Usage(_)) {
        bail!("-o csv is only for `orbivisorctl usage`");
    }
    let (load_path, config_path) = match cli.config.clone() {
        Some(path) => (path.clone(), path),
        None => default_paths(),
    };
    let mut config = CliConfig::load(&load_path)?;
    let server = cli.server.clone().or(config.server.clone());

    if let Cmd::Login(args) = &cli.cmd {
        let server = server.context("--server is required for the first login")?;
        let same_server = config.server.as_deref().map(|s| s.trim_end_matches('/'))
            == Some(server.trim_end_matches('/'));
        let system_ca = login_system_ca(args, same_server && config.system_ca);
        let ca_pem = if system_ca {
            None
        } else {
            server_ca(
                &server,
                args,
                same_server.then(|| config.ca_pem.clone()).flatten(),
            )
            .await?
        };
        let (token, name) = match &args.token_file {
            Some(file) => token_login(&server, file, ca_pem.clone()).await?,
            None => {
                let mut ask = ask_terminal;
                let err = &mut std::io::stderr();
                login(&server, args, ca_pem.clone(), &mut ask, err).await?
            }
        };
        let previous = config.token.take().zip(config.server.take());
        config.server = Some(server.clone());
        config.token = Some(token.clone());
        config.ca_pem = ca_pem.clone();
        config.system_ca = system_ca;
        config.save(&config_path)?;
        // 기본 위치면 옛 로그인 파일(`~/.config/opl/oplctl.json`)의 이전 토큰도 지운다(리뷰 1 M3).
        if cli.config.is_none()
            && let Err(e) = clear_legacy_token()
        {
            eprintln!("warning: cannot clear the token in the old login file: {e:#}");
        }
        // 새 토큰을 저장한 뒤, 같은 서버에 다시 로그인했으면 이전 토큰은 서버에서도 지운다(실패해도 무시).
        // 새 토큰과 같으면 두고, 이 CLI의 login이 만든 토큰(`oplctl-…`)만 지운다(`--token-file`로 넣은
        // 토큰은 사용자가 웹 UI에서 만든 것이다).
        if let Some((old, old_server)) = previous
            && old != token
            && old_server.trim_end_matches('/') == server.trim_end_matches('/')
            && let Some(id) = token_id(&old)
        {
            let client = Client::new(&server, Some(old), ca_pem)?;
            remove_login_token(&client, id).await;
        }
        writeln!(out, "logged in to {server} as {name}")?;
        return Ok(());
    }

    if let Cmd::Cluster { cmd } = &cli.cmd
        && let Some(done) = cluster_local(cmd, out).await
    {
        return done;
    }
    if let Cmd::User {
        cmd:
            UserCmd::Unlock {
                name,
                local: true,
                socket,
            },
    } = &cli.cmd
    {
        local(&socket.socket(), "/unlock-user", &json!({ "name": name })).await?;
        writeln!(out, "user {name} unlocked")?;
        return Ok(());
    }

    // 서버 없이 복사한 감사 로그를 확인한다(계획 127-1).
    if let Cmd::Audit(AuditArgs {
        cmd:
            Some(AuditCmd::Verify {
                path: Some(path),
                ca,
                key_fingerprint,
                every_signature,
            }),
        ..
    }) = &cli.cmd
    {
        let ca_pem = match ca {
            Some(f) => Some(
                std::fs::read_to_string(f)
                    .with_context(|| format!("cannot read {}", f.display()))?,
            ),
            None => None,
        };
        let trust = orbivisor_types::audit_chain::Trust {
            required: ca_pem.is_some(),
            ca_pem,
            past: Vec::new(),
            node: None,
            fingerprint: key_fingerprint.clone(),
            every_signature: *every_signature,
        };
        return crate::audit_verify::verify_path(path, trust, cli.output == Output::Json, out);
    }

    // 서버 없이 받아 둔 복구 증명 보고서를 확인한다(계획 202).
    if let Cmd::RecoveryProof {
        cmd: crate::recovery_proof::RecoveryProofCmd::Verify { files, ca },
    } = &cli.cmd
    {
        return crate::recovery_proof::verify(files, ca.as_deref(), out);
    }

    let server = server.context("not logged in; run `orbivisorctl login --server <url>`")?;
    let client = Client::new(&server, config.token.clone(), config.ca_pem.clone())?;
    let json_out = cli.output == Output::Json;
    match cli.cmd {
        Cmd::Login(_) => unreachable!(),
        Cmd::Cluster {
            cmd:
                ClusterCmd::Ca {
                    cmd: Some(crate::ca::CaCmd::Rotate(args)),
                },
        } => {
            let mut pin = |pem: &str| {
                config.ca_pem = Some(pem.to_string());
                config.save(&config_path)
            };
            let confirm = &mut crate::ask::confirm_stdin;
            crate::ca_rotate::run(&client, args, out, confirm, &mut pin).await?
        }
        Cmd::Cluster { cmd } => cluster(&client, cmd, cli.output, out).await?,
        Cmd::Logout => {
            // login이 만든 토큰(`oplctl-…`)만 서버에서 지운다. 이미 지워진 토큰이어도 로컬에서는 지운다.
            let kept = match config.token.as_deref().and_then(token_id) {
                Some(id) => remove_login_token(&client, id).await == Some(false),
                None => false,
            };
            config.token = None;
            config.save(&config_path)?;
            // 기본 위치면 옛 로그인 파일의 토큰도 지운다(새 파일만 비우면 옛 파일에 평문으로 남는다 — 리뷰 1 M3).
            // 서버 토큰과 새 파일은 이미 지웠으므로 실패는 login처럼 경고다(리뷰 2).
            if cli.config.is_none()
                && let Err(e) = clear_legacy_token()
            {
                eprintln!("warning: cannot clear the token in the old login file: {e:#}");
            }
            writeln!(out, "logged out")?;
            if kept {
                writeln!(
                    out,
                    "the token stays valid on the server; delete it in the web UI"
                )?;
            }
        }
        Cmd::Node { cmd } => match cmd {
            NodeCmd::List => node_list(&client, json_out, out).await?,
            NodeCmd::Get { node } => {
                let node = client.get(&format!("/nodes/{}", seg(&node))).await?;
                print_json(out, &node)?;
                if !json_out && let Some(line) = node_firmware_line(&node) {
                    eprintln!("{line}");
                }
                if !json_out && let Some(line) = crate::firmware::node_qemu_line(&node) {
                    eprintln!("{line}");
                }
                if !json_out && let Some(line) = crate::firmware::node_confidential_line(&node) {
                    eprintln!("{line}");
                }
                if !json_out && let Some(line) = crate::routing::node_sdn_line(&node) {
                    eprintln!("{line}");
                }
                if !json_out && let Some(line) = crate::firmware::node_components_line(&node) {
                    eprintln!("{line}");
                }
            }
            NodeCmd::Sdn(args) => {
                Box::pin(crate::routing::node_sdn(
                    &client,
                    &args,
                    json_out,
                    out,
                    &mut std::io::stderr(),
                ))
                .await?
            }
            NodeCmd::Cpu { node, refresh } => {
                node_cpu(&client, &node, refresh, json_out, out).await?
            }
            NodeCmd::Usb { node } => crate::usb::node_usb(&client, &node, json_out, out).await?,
            NodeCmd::Gpu { cmd } => {
                Box::pin(crate::gpu::node_gpu(&client, cmd, json_out, out)).await?
            }
            NodeCmd::Topology { node, live } => {
                Box::pin(node_topology(&client, &node, live, json_out, out)).await?
            }
            NodeCmd::Resources { node, args } => {
                Box::pin(node_resources(&client, &node, &args, json_out, out)).await?
            }
            NodeCmd::Updates { node, refresh } => {
                node_updates(&client, &node, refresh, json_out, out).await?
            }
            NodeCmd::Upgrade { node, wait } => node_upgrade(&client, &node, wait, out).await?,
            NodeCmd::Maintenance { node, state, force } => {
                node_maintenance(
                    &client,
                    &node,
                    state == Switch::On,
                    force,
                    out,
                    &mut std::io::stderr(),
                )
                .await?
            }
            NodeCmd::Roles { node, roles } => node_roles(&client, &node, &roles, out).await?,
            NodeCmd::Label {
                node,
                labels,
                remove,
            } => {
                put_node(&client, &node, |n| node_labels_update(n, &labels, &remove)).await?;
                writeln!(out, "node {node}: labels updated")?;
            }
            NodeCmd::Drain { node, wait, force } => {
                node_drain(&client, &node, wait, force, out).await?
            }
            NodeCmd::Stats {
                node: Some(node),
                stats,
            } => {
                if stats.watch {
                    bail!("--watch shows every node; leave out NODE");
                }
                let path = format!("/nodes/{}/metrics/history", seg(&node));
                history(&client, &path, &stats.range, json_out, out).await?
            }
            NodeCmd::Stats { node: None, stats } if stats.range.given() => {
                cluster_history(&client, &stats.range, json_out, out, &mut std::io::stderr())
                    .await?
            }
            NodeCmd::Stats { node: None, stats } => {
                node_stats(&client, stats.watch, json_out, out, &mut std::io::stderr()).await?
            }
            NodeCmd::Unfreeze { node } => node_unfreeze(&client, &node, out).await?,
            NodeCmd::Overcommit {
                node,
                cpu,
                memory,
                reset,
                acknowledge_memory_risk,
            } => {
                let change = NodeOvercommitChange {
                    cpu,
                    memory,
                    reset,
                    acknowledge_memory_risk,
                };
                node_overcommit(&client, &node, &change, json_out, out).await?
            }
            NodeCmd::ForgetPorts { node, ports } => {
                node_forget_ports(&client, &node, &ports, out).await?
            }
            NodeCmd::Fence { cmd } => node_fence(&client, cmd, json_out, out).await?,
            NodeCmd::FenceTest { node } => node_fence_test(&client, &node, json_out, out).await?,
            NodeCmd::Interfaces { node } => {
                node_part(&client, &node, "interfaces", json_out, out).await?
            }
            NodeCmd::Checks { node } => node_part(&client, &node, "checks", json_out, out).await?,
            NodeCmd::Disks { node } => node_disks(&client, &node, json_out, out).await?,
            NodeCmd::Power { node } => {
                crate::hardware::node_power_show(&client, &node, json_out, out).await?
            }
            NodeCmd::Trust(args) => {
                crate::host_trust::node_trust(&client, args, json_out, out, &mut std::io::stderr())
                    .await?
            }
            NodeCmd::Hardware { cmd } => match cmd {
                NodeHardwareCmd::Show { node } => {
                    crate::hardware::node_hardware_show(&client, &node, json_out, out).await?
                }
                NodeHardwareCmd::Set(args) => {
                    let password = if args.password_stdin {
                        let mut line = String::new();
                        std::io::stdin()
                            .read_line(&mut line)
                            .context("cannot read the BMC password from standard input")?;
                        Some(line.trim_end_matches(['\r', '\n']).to_string())
                    } else {
                        None
                    };
                    crate::hardware::node_hardware_set(&client, &args, password, json_out, out)
                        .await?
                }
                NodeHardwareCmd::Test { node } => {
                    crate::hardware::node_hardware_test(&client, &node, json_out, out).await?
                }
                NodeHardwareCmd::Ignore {
                    node,
                    parts,
                    remove,
                } => {
                    crate::hardware::node_hardware_ignore(&client, &node, &parts, remove, out)
                        .await?
                }
            },
            NodeCmd::PowerSettings { cmd } => {
                crate::power::power_settings(&client, cmd, json_out, out).await?
            }
            NodeCmd::Standby {
                node,
                dry_run,
                ignore_limits,
            } => {
                crate::power::standby(&client, &node, dry_run, ignore_limits, json_out, out).await?
            }
            NodeCmd::Wake { node: None, .. } => {
                crate::power::wake_all(&client, json_out, out).await?
            }
            NodeCmd::Wake {
                node: Some(node), ..
            } => crate::power::wake(&client, &node, None, false, json_out, out).await?,
            NodeCmd::PowerTest {
                node,
                wake_after,
                ignore_limits,
            } => {
                crate::power::wake(
                    &client,
                    &node,
                    Some(wake_after),
                    ignore_limits,
                    json_out,
                    out,
                )
                .await?
            }
        },
        Cmd::Pool { cmd } => match cmd {
            PoolCmd::List(filter) => {
                let list = client.get("/storage-pools").await?;
                let list = filter.apply(&client, "storage", list).await?;
                let nodes = if json_out {
                    Vec::new()
                } else {
                    items(&client.get("/nodes").await?)
                };
                print_list(out, json_out, &list, POOL_HEADERS, |p| pool_row(p, &nodes))?;
            }
            PoolCmd::Get { pool } => {
                let pool = client
                    .get(&format!("/storage-pools/{}", seg(&pool)))
                    .await?;
                if json_out {
                    print_json(out, &pool)?;
                } else {
                    let nodes = items(&client.get("/nodes").await?);
                    write!(out, "{}", describe_pool(&pool))?;
                    if pool["spec"]["backend"]["nvme"].is_object() {
                        let rows = pool_nvme_node_rows(&pool, &nodes);
                        table(out, POOL_NVME_NODE_HEADERS, &rows)?;
                    } else if pool["spec"]["backend"]["iscsi"].is_object() {
                        let rows = pool_iscsi_node_rows(&pool, &nodes);
                        table(out, POOL_ISCSI_NODE_HEADERS, &rows)?;
                    } else {
                        table(out, POOL_NODE_HEADERS, &pool_node_rows(&pool, &nodes))?;
                    }
                    write_shared_vg(out, &pool, &nodes)?;
                }
            }
            PoolCmd::ImportFiles { pool } => {
                let files = client
                    .get(&format!("/storage-pools/{}/import-files", seg(&pool)))
                    .await?;
                if json_out {
                    print_json(out, &files)?;
                } else {
                    table(out, IMPORT_FILE_HEADERS, &import_file_rows(&files))?;
                }
            }
            PoolCmd::Create(args) => {
                let name = args.name.clone();
                let folder = match &args.folder {
                    Some(f) => resolve_folder(&client, "storage", f).await?,
                    None => None,
                };
                if args.chap.chap_user.is_some() && args.iscsi_portal.is_none() {
                    anyhow::bail!("--chap-user needs --iscsi-portal and --iscsi-target");
                }
                let chap = chap_body(&args.chap, &mut std::io::stdin().lock())?;
                let nvme = args.nvme.body()?;
                if nvme.is_some() && (args.lvm_shared.is_none() || args.iscsi_portal.is_some()) {
                    anyhow::bail!("--nvme-portal needs --lvm-shared and no --iscsi-portal");
                }
                let mut body = pool_create_body(*args);
                if let Some(nvme) = nvme {
                    body["spec"]["backend"]["nvme"] = nvme;
                }
                if let Some(chap) = chap {
                    body["spec"]["backend"]["iscsi"]["chap"] = chap;
                }
                if let Some(id) = folder {
                    body["spec"]["folder"] = json!(id);
                }
                client.post("/storage-pools", &body).await?;
                writeln!(out, "storage pool {name} created")?;
            }
            PoolCmd::Set(set) => {
                if set.backup_lock_days.is_some() {
                    let pool = client
                        .get(&format!("/storage-pools/{}", seg(&set.pool)))
                        .await?;
                    let old = pool["spec"]["backup_lock_days"].as_u64().map(|d| d as u32);
                    crate::backup_store::confirm_policy(
                        "storage pool",
                        &set.pool,
                        old,
                        set.backup_lock_days,
                        set.confirm.as_deref(),
                    )?;
                }
                let mut body = pool_set_body(&set);
                if let Some(chap) = chap_body(&set.chap, &mut std::io::stdin().lock())? {
                    body["iscsi_chap"] = chap;
                }
                if let Some(auth) = set.nvme_auth.body()? {
                    body["nvme_auth"] = auth;
                }
                client
                    .patch(&format!("/storage-pools/{}", seg(&set.pool)), &body)
                    .await?;
                writeln!(out, "storage pool {}: {}", set.pool, pool_set_summary(&set))?;
            }
            PoolCmd::Delete { pool } => {
                client
                    .delete(&format!("/storage-pools/{}", seg(&pool)))
                    .await?;
                writeln!(out, "storage pool {pool} deleted")?;
            }
            PoolCmd::Stats { pool, range } => {
                let path = format!("/storage-pools/{}/metrics/history", seg(&pool));
                history(&client, &path, &range, json_out, out).await?
            }
        },
        Cmd::Ceph { cmd } => ceph(&client, cmd, json_out, out, &mut std::io::stderr()).await?,
        Cmd::San { cmd } => {
            crate::san::san(&client, cmd, json_out, out, &mut std::io::stderr()).await?
        }
        Cmd::Sdn { cmd } => sdn(&client, cmd, json_out, out, &mut std::io::stderr()).await?,
        Cmd::Network { cmd } => match cmd {
            NetworkCmd::List(filter) => {
                let list = client.get("/networks").await?;
                let list = filter.apply(&client, "network", list).await?;
                let zones = if json_out {
                    Default::default()
                } else {
                    crate::zone::names_by_key(&client).await
                };
                print_list(out, json_out, &list, NETWORK_HEADERS, |n| {
                    network_row(n, &zones)
                })?;
            }
            NetworkCmd::Get { network } => print_json(
                out,
                &client.get(&format!("/networks/{}", seg(&network))).await?,
            )?,
            NetworkCmd::Create(c) => {
                let mut body = network_create_body(&c);
                if let Some(f) = &c.folder
                    && let Some(id) = resolve_folder(&client, "network", f).await?
                {
                    body["spec"]["folder"] = json!(id);
                }
                client.post("/networks", &body).await?;
                writeln!(out, "network {} created", c.name)?;
            }
            NetworkCmd::Delete { network } => {
                client
                    .delete(&format!("/networks/{}", seg(&network)))
                    .await?;
                writeln!(out, "network {network} deleted")?;
            }
            NetworkCmd::Subnet { cmd } => network_subnet(&client, cmd, out).await?,
            NetworkCmd::Ips(args) => {
                network_ips(&client, &args, json_out, out, &mut std::io::stderr()).await?
            }
            NetworkCmd::Migrate(args) => {
                Box::pin(crate::migration::migrate(
                    &client,
                    args,
                    json_out,
                    out,
                    &mut std::io::stderr(),
                ))
                .await?
            }
            NetworkCmd::Encryption { cmd } => {
                let ask = &mut crate::ask::confirm_stdin;
                crate::wire::run(&client, cmd, json_out, out, ask).await?
            }
            NetworkCmd::Mirror { cmd } => {
                Box::pin(crate::port_mirror::run(&client, cmd, json_out, out)).await?
            }
            NetworkCmd::Migration { cmd } => {
                Box::pin(crate::migration::migration(
                    &client,
                    cmd,
                    json_out,
                    out,
                    &mut std::io::stderr(),
                ))
                .await?
            }
            NetworkCmd::Topology { folder } => {
                Box::pin(crate::routing::topology(
                    &client,
                    folder.as_deref(),
                    json_out,
                    out,
                ))
                .await?
            }
        },
        Cmd::Router { cmd } => {
            Box::pin(crate::routing::router(
                &client,
                cmd,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        Cmd::Fip { cmd } => Box::pin(crate::routing::fip(&client, cmd, json_out, out)).await?,
        Cmd::Lb { cmd } => {
            Box::pin(crate::lb::lb(
                &client,
                cmd,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        Cmd::SecurityGroup { cmd } => security_group(&client, cmd, json_out, out).await?,
        Cmd::Share { cmd } => crate::share::share(&client, cmd, json_out, out).await?,
        Cmd::Bucket { cmd } => crate::bucket::bucket(&client, cmd, json_out, out).await?,
        Cmd::Volume { cmd } => match cmd {
            VolumeCmd::List => {
                let list = client.get("/volumes").await?;
                let volumes = items(&list);
                print_list(out, json_out, &list, VOLUME_HEADERS, |v| {
                    volume_row(v, &volumes)
                })?;
            }
            VolumeCmd::Get { volume } => print_json(
                out,
                &client.get(&format!("/volumes/{}", seg(&volume))).await?,
            )?,
            VolumeCmd::Create {
                name,
                pool,
                size,
                format,
                from_snapshot,
                from_volume,
                encrypt,
                shared,
            } => {
                // 공유 디스크는 raw만이다(계획 121): 형식을 생략하면 raw로 만든다.
                let format = format.or(shared.then_some(Format::Raw));
                let from = match (from_snapshot, from_volume) {
                    (Some(s), _) => Some(crate::volume::CreateFrom::Snapshot(s)),
                    (None, Some(v)) => Some(crate::volume::CreateFrom::Volume(v)),
                    (None, None) => None,
                };
                let mut body = match (&from, pool, size) {
                    (Some(from), pool, size) => {
                        crate::volume::create_from_body(
                            &client,
                            &name,
                            from,
                            pool.as_deref(),
                            size,
                            format.map(value_name),
                        )
                        .await?
                    }
                    (None, Some(pool), Some(size)) => {
                        let format = volume_format(&client, &pool, format).await?;
                        json!({
                            "name": name,
                            "spec": { "pool": pool, "size_bytes": size, "format": value_name(format) }
                        })
                    }
                    _ => bail!(
                        "--pool and --size are required without --from-snapshot or --from-volume"
                    ),
                };
                encrypt.apply(&mut body["spec"]);
                if shared {
                    body["spec"]["shared"] = json!(true);
                }
                let task = client.post("/volumes", &body).await?;
                client.wait_task(&task).await?;
                writeln!(out, "volume {name} created")?;
            }
            VolumeCmd::Snapshot { cmd } => {
                crate::volume::volume_snapshot(&client, cmd, json_out, out).await?
            }
            VolumeCmd::Import {
                name,
                pool,
                file: None,
                pool_file: Some(pool_file),
                node,
                iso,
                source_format,
                format,
            } => {
                let body =
                    pool_file_body(&name, &pool, &pool_file, node, iso, source_format, format)?;
                let task = client.post("/volumes/import/pool-file", &body).await?;
                client.wait_task(&task).await?;
                writeln!(out, "volume {name} imported from {pool_file}")?;
            }
            VolumeCmd::Import {
                name,
                pool,
                file,
                source_format,
                format,
                ..
            } => {
                let file = file.expect("clap requires --file without --pool-file");
                let source_format = source_format.unwrap_or(SourceFormat::Vmdk);
                let format = volume_format(&client, &pool, format).await?;
                let (src, fmt) = (value_name(source_format), value_name(format));
                let query = [
                    ("name", name.as_str()),
                    ("pool", pool.as_str()),
                    ("source_format", src.as_str()),
                    ("format", fmt.as_str()),
                ];
                upload_volume(&client, &query, &file).await?;
                writeln!(out, "volume {name} imported")?;
            }
            VolumeCmd::Download {
                name,
                pool,
                url,
                sha256,
                sha512,
                checksum_url,
                source_format,
                format,
                no_wait,
            } => {
                let mut body = json!({ "name": name, "pool": pool, "url": url });
                if let Some(sum) = sha256 {
                    body["sha256"] = json!(sum);
                }
                if let Some(sum) = sha512 {
                    body["sha512"] = json!(sum);
                }
                if let Some(url) = checksum_url {
                    body["checksum_url"] = json!(url);
                }
                if let Some(f) = source_format {
                    body["source_format"] = json!(value_name(f));
                }
                if let Some(f) = format {
                    body["format"] = json!(value_name(f));
                }
                let err = &mut std::io::stderr();
                crate::media::download(&client, &body, "volume", no_wait, out, err).await?;
            }
            VolumeCmd::Resize { volume, size } => {
                let body = json!({ "size_bytes": size });
                let task = client
                    .post(&format!("/volumes/{}/resize", seg(&volume)), &body)
                    .await?;
                client.wait_task(&task).await?;
                writeln!(out, "volume {volume} resized to {}", bytes(&size.into()))?;
            }
            VolumeCmd::Delete { volume } => {
                let task = client.delete(&format!("/volumes/{}", seg(&volume))).await?;
                client.wait_task(&task).await?;
                writeln!(out, "volume {volume} deleted")?;
            }
            VolumeCmd::Flatten { volume, no_wait } => {
                volume_flatten(&client, &volume, no_wait, out).await?
            }
            VolumeCmd::Reclaim { volume, no_wait } => {
                volume_reclaim(&client, &volume, no_wait, out).await?
            }
            VolumeCmd::Move {
                volume,
                pool,
                preview,
                no_wait,
            } => {
                crate::disk_move::volume_move(
                    &client, &volume, &pool, preview, no_wait, json_out, out,
                )
                .await?
            }
            VolumeCmd::Share { volume, off } => {
                crate::disk_move::volume_share(&client, &volume, !off, out).await?
            }
        },
        Cmd::Iso { cmd } => iso(&client, cmd, json_out, out, &mut std::io::stderr()).await?,
        Cmd::Vm { cmd } => vm(&client, cmd, json_out, out).await?,
        Cmd::Cpu { cmd } => cpu(&client, cmd, json_out, out).await?,
        Cmd::Template { cmd } => {
            template(&client, cmd, json_out, out, &mut std::io::stderr()).await?
        }
        Cmd::Image { cmd } => image(&client, cmd, json_out, out, &mut std::io::stderr()).await?,
        Cmd::HaGroup { cmd } => ha_group(&client, cmd, json_out, out).await?,
        Cmd::HaCheck { cmd } => ha_check(&client, cmd, json_out, out).await?,
        Cmd::PlacementRule { cmd } => placement_rule(&client, cmd, json_out, out).await?,
        Cmd::Backup { cmd } => backup(&client, cmd, json_out, out).await?,
        Cmd::BackupJob { cmd } => backup_job(&client, cmd, json_out, out).await?,
        Cmd::BackupStore { cmd } => {
            Box::pin(crate::backup_store::backup_store(
                &client, cmd, json_out, out,
            ))
            .await?
        }
        Cmd::Dr { cmd } => {
            Box::pin(crate::dr::dr(
                &client,
                cmd,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        Cmd::Migrations { cmd } => {
            Box::pin(crate::upgrade::migrations(&client, cmd, json_out, out)).await?
        }
        Cmd::RecoveryProof { cmd } => {
            Box::pin(crate::recovery_proof::recovery_proof(
                &client, cmd, json_out, out,
            ))
            .await?
        }
        Cmd::Ransomware { cmd } => {
            Box::pin(crate::ransomware::ransomware(&client, cmd, json_out, out)).await?
        }
        Cmd::Remediation { cmd } => {
            Box::pin(crate::remediation::remediation(&client, cmd, json_out, out)).await?
        }
        Cmd::RecoveryCheck { cmd } => {
            Box::pin(crate::recovery_check::recovery_check(
                &client,
                cmd,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        Cmd::Import { cmd } => import(&client, cmd, json_out, out).await?,
        Cmd::Vmware { cmd } => Box::pin(crate::vmware::vmware(&client, cmd, json_out, out)).await?,
        Cmd::StateBackup { cmd } => {
            Box::pin(crate::state_backup::state_backup(
                &client, cmd, json_out, out,
            ))
            .await?
        }
        Cmd::Pdu { cmd } => Box::pin(crate::pdu::pdu(&client, cmd, json_out, out)).await?,
        Cmd::Cert { cmd } => Box::pin(crate::cert::cert(&client, cmd, json_out, out)).await?,
        Cmd::Export { cmd: Some(cmd), .. } => {
            Box::pin(crate::vm_export::export(
                &client,
                cmd,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        Cmd::Export {
            cmd: None,
            manifests,
        } => {
            Box::pin(crate::declarative::export(
                &client, manifests, json_out, out,
            ))
            .await?
        }
        Cmd::Apply(args) => {
            Box::pin(crate::declarative::apply(&client, args, json_out, out)).await?
        }
        Cmd::Diff(files) => {
            Box::pin(crate::declarative::diff(&client, files, json_out, out)).await?
        }
        Cmd::Plan(args) => Box::pin(crate::declarative::plan(&client, args, json_out, out)).await?,
        Cmd::Set { cmd } => Box::pin(crate::declarative::set(&client, cmd, json_out, out)).await?,
        Cmd::History(args) => {
            Box::pin(crate::history::history(&client, args, json_out, out)).await?
        }
        Cmd::Usage(args) => {
            let output = match cli.output {
                Output::Csv => crate::usage::UsageOut::Csv,
                Output::Json => crate::usage::UsageOut::Json,
                _ => crate::usage::UsageOut::Table,
            };
            Box::pin(crate::usage::usage(&client, args, output, out)).await?
        }
        Cmd::Energy(args) => Box::pin(crate::energy::energy(&client, args, json_out, out)).await?,
        Cmd::Flow { cmd } => Box::pin(crate::flow::flow(&client, cmd, json_out, out)).await?,
        Cmd::K8s { cmd } => Box::pin(crate::k8s::k8s(&client, cmd, out)).await?,
        Cmd::Restore(args) => {
            Box::pin(crate::history::restore(&client, args, json_out, out)).await?
        }
        Cmd::Drift { set } => Box::pin(crate::history::drift(&client, set, json_out, out)).await?,
        Cmd::Task { cmd } => match cmd {
            TaskCmd::List => {
                let list = client.get("/tasks").await?;
                print_list(
                    out,
                    json_out,
                    &list,
                    &["ID", "OP", "TARGET", "STATE", "ERROR"],
                    task_row,
                )?;
            }
            TaskCmd::Get { task } => {
                print_json(out, &client.get(&format!("/tasks/{}", seg(&task))).await?)?
            }
            TaskCmd::Cancel { task } => crate::disk_move::task_cancel(&client, &task, out).await?,
        },
        Cmd::User { cmd } => match cmd {
            UserCmd::List => {
                let list = client.get("/users").await?;
                print_list(out, json_out, &list, &["NAME", "ROLE", "2FA"], |u| {
                    let on = if u["two_factor"] == true { "on" } else { "-" };
                    vec![cell(&u["name"]), cell(&u["role"]), on.into()]
                })?;
            }
            UserCmd::Create {
                name,
                role,
                password_file,
            } => {
                let password = read_password(password_file.as_ref(), "New password: ")?;
                let body = json!({ "name": name, "password": password, "role": value_name(role) });
                client.post("/users", &body).await?;
                writeln!(out, "user {name} created")?;
            }
            UserCmd::Passwd {
                name,
                password_file,
                current_password_file,
            } => {
                let me = client.get("/auth/whoami").await?;
                let current = if me["name"] == name.as_str() {
                    Some(read_password(
                        current_password_file.as_ref(),
                        "Current password: ",
                    )?)
                } else {
                    None
                };
                let password = read_password(password_file.as_ref(), "New password: ")?;
                let body = json!({ "password": password, "current_password": current });
                client.put(&format!("/users/{}", seg(&name)), &body).await?;
                writeln!(out, "password of {name} changed")?;
            }
            UserCmd::Delete { name } => {
                client.delete(&format!("/users/{}", seg(&name))).await?;
                writeln!(out, "user {name} deleted")?;
            }
            UserCmd::TwoFactorReset { name } => {
                client
                    .delete(&format!("/users/{}/two-factor", seg(&name)))
                    .await?;
                writeln!(out, "two-factor authentication of {name} reset")?;
            }
            UserCmd::Unlock { name, .. } => {
                client
                    .post(&format!("/users/{}/unlock", seg(&name)), &json!({}))
                    .await?;
                writeln!(out, "user {name} unlocked")?;
            }
        },
        Cmd::Token { cmd } => match cmd {
            TokenCmd::List => {
                let list = client.get("/tokens").await?;
                print_list(
                    out,
                    json_out,
                    &list,
                    &["NAME", "ID", "USER", "SCOPE", "EXPIRES"],
                    |t| {
                        vec![
                            cell(&t["name"]),
                            cell(&t["id"]),
                            cell(&t["user"]),
                            scope_cell(&t["scope"]),
                            t["expires_at"]
                                .as_u64()
                                .map_or_else(|| "never".to_string(), crate::backup_store::rfc3339),
                        ]
                    },
                )?;
            }
            TokenCmd::Create {
                name,
                scope,
                expires,
                rotatable,
            } => {
                let mut body = json!({ "name": name });
                if let Some(e) = &expires {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                    let (key, value) = token_expiry(e, now).map_err(anyhow::Error::msg)?;
                    body[key] = value;
                }
                if rotatable {
                    body["rotatable"] = json!(true);
                }
                if let Some(scope) = token_scope(&client, &scope).await? {
                    body["scope"] = scope;
                }
                let created = client.post("/tokens", &body).await?;
                writeln!(out, "{}", cell(&created["secret"]))?;
            }
            TokenCmd::Delete { token } => {
                client.delete(&format!("/tokens/{}", seg(&token))).await?;
                writeln!(out, "token {token} deleted")?;
            }
        },
        Cmd::Folder { cmd } => folder(&client, cmd, json_out, out).await?,
        Cmd::Role { cmd } => role(&client, cmd, json_out, out).await?,
        Cmd::Group { cmd } => group(&client, cmd, json_out, out).await?,
        Cmd::Grant { cmd } => grant(&client, cmd, json_out, out).await?,
        Cmd::Perm { cmd } => perm(&client, cmd, json_out, out).await?,
        Cmd::TwoFactor { cmd } => {
            let mut ask = ask_terminal;
            two_factor(&client, cmd, json_out, out, &mut ask).await?
        }
        Cmd::Realm { cmd } => realm(&client, cmd, json_out, out).await?,
        Cmd::Settings { cmd } => settings(&client, cmd, json_out, out).await?,
        Cmd::Placement { cmd } => placement(&client, cmd, json_out, out).await?,
        Cmd::StorageBalance { cmd } => {
            crate::storage_balance::storage_balance(&client, cmd, json_out, out).await?
        }
        Cmd::Patch { cmd } => {
            Box::pin(crate::patch::patch(
                &client,
                cmd,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        Cmd::Ha { cmd } => crate::simulate::ha(&client, cmd, json_out, out).await?,
        Cmd::Dpm { cmd } => crate::dpm::dpm(&client, cmd, json_out, out).await?,
        Cmd::Gpu { cmd } => Box::pin(crate::gpu::gpu(&client, cmd, json_out, out)).await?,
        Cmd::NodeGroup { cmd } => {
            Box::pin(crate::node_group::node_group(&client, cmd, json_out, out)).await?
        }
        Cmd::Zone { cmd } => Box::pin(crate::zone::zone(&client, cmd, json_out, out)).await?,
        Cmd::Security { cmd } => crate::security::security(&client, cmd, json_out, out).await?,
        Cmd::KeyProvider { cmd } => {
            Box::pin(crate::key_provider::key_provider(
                &client, cmd, json_out, out,
            ))
            .await?
        }
        Cmd::Ask(args) => {
            use std::io::IsTerminal;
            let mut stderr = std::io::stderr();
            let tty = stderr.is_terminal();
            let progress: Option<&mut (dyn Write + Send)> =
                if tty { Some(&mut stderr) } else { None };
            let cancel = async {
                let _ = tokio::signal::ctrl_c().await;
            };
            Box::pin(crate::ask::ask(
                &client, args, json_out, out, progress, cancel,
            ))
            .await?
        }
        Cmd::Ai { cmd } => Box::pin(crate::ask::ai(&client, cmd, json_out, out)).await?,
        Cmd::Rehearse(args) => {
            Box::pin(crate::rehearse::rehearse(&client, args, json_out, out)).await?
        }
        Cmd::Simulate(args) => {
            Box::pin(crate::simulate::simulate(&client, args, json_out, out)).await?
        }
        Cmd::Capacity => capacity(&client, json_out, out).await?,
        Cmd::Overcommit {
            cmd: OvercommitCmd::Preview { cpu, memory, node },
        } => {
            overcommit_preview(
                &client,
                cpu.as_deref(),
                memory.as_deref(),
                node.as_deref(),
                json_out,
                out,
            )
            .await?
        }
        Cmd::Forecast { window, vcpu_ratio } => {
            forecast(&client, window, vcpu_ratio, json_out, out).await?
        }
        Cmd::Subscription { cmd } => subscription(&client, cmd, json_out, out).await?,
        Cmd::License { cmd } => crate::license::license(&client, cmd, json_out, out).await?,
        Cmd::Advisories { cmd } => {
            crate::advisories::advisories(&client, cmd, json_out, out).await?
        }
        Cmd::Telemetry { cmd } => telemetry(&client, cmd, json_out, out).await?,
        Cmd::Alert { cmd } => alert(&client, cmd, json_out, out, &mut std::io::stderr()).await?,
        Cmd::Notify { cmd } => notify(&client, cmd, json_out, out).await?,
        Cmd::Prometheus { cmd } => prometheus(&client, cmd, json_out, out).await?,
        Cmd::Metrics {
            cmd: MetricsCmd::Vms(args),
        } => metrics_vms(&client, &args, json_out, out, &mut std::io::stderr()).await?,
        Cmd::Audit(AuditArgs {
            cmd: Some(AuditCmd::Verify { .. }),
            ..
        }) => crate::audit_verify::verify(&client, json_out, out).await?,
        Cmd::Audit(args) => audit(&client, args, json_out, out, &mut std::io::stderr()).await?,
        Cmd::Remote { cmd } => remote(&client, cmd, json_out, out).await?,
        Cmd::Fleet { cmd } => crate::fleet::fleet(&client, cmd, json_out, out).await?,
    }
    Ok(())
}

async fn security_group(
    client: &Client,
    cmd: SecurityGroupCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        SecurityGroupCmd::List => {
            let list = client.get("/security-groups").await?;
            print_list(
                out,
                json_out,
                &list,
                SECURITY_GROUP_HEADERS,
                security_group_row,
            )?;
        }
        SecurityGroupCmd::Get { group } => print_json(
            out,
            &client
                .get(&format!("/security-groups/{}", seg(&group)))
                .await?,
        )?,
        SecurityGroupCmd::Create {
            name,
            description,
            rules,
            mode,
            folder,
        } => {
            let mut body =
                security_group_create_body(&name, description.as_deref(), &rules, mode.as_deref());
            if let Some(f) = &folder
                && let Some(id) = resolve_folder(client, "network", f).await?
            {
                body["spec"]["folder"] = json!(id);
            }
            client.post("/security-groups", &body).await?;
            writeln!(out, "security group {name} created")?;
        }
        SecurityGroupCmd::Delete { group } => {
            client
                .delete(&format!("/security-groups/{}", seg(&group)))
                .await?;
            writeln!(out, "security group {group} deleted")?;
        }
        SecurityGroupCmd::Rule {
            cmd: RuleCmd::Add { group, rule, at },
        } => {
            patch_rules(client, &group, |g| rules_with(g, rule, at)).await?;
            writeln!(out, "security group {group}: rule added")?;
        }
        SecurityGroupCmd::Rule {
            cmd: RuleCmd::Rm { group, n },
        } => {
            patch_rules(client, &group, |g| rules_without(g, n)).await?;
            writeln!(out, "security group {group}: rule {n} removed")?;
        }
        SecurityGroupCmd::Hits { group, since } => {
            let mut q = vec![];
            if let Some(since) = since {
                q.push((
                    "from",
                    crate::metrics::time_ms(&since, crate::metrics::now_ms())?.to_string(),
                ));
            }
            let path = format!("/security-groups/{}/hits", seg(&group));
            let h = client
                .send(client.request(reqwest::Method::GET, &path).query(&q))
                .await?;
            if json_out {
                print_json(out, &h)?;
            } else {
                write_hits(out, &h)?;
            }
        }
        SecurityGroupCmd::Mode { group, mode } => {
            client
                .patch(
                    &format!("/security-groups/{}", seg(&group)),
                    &json!({ "mode": mode }),
                )
                .await?;
            writeln!(out, "security group {group}: mode {mode}")?;
        }
        SecurityGroupCmd::Simulate { group, file, since } => {
            let current = client
                .get(&format!("/security-groups/{}", seg(&group)))
                .await
                .ok();
            let body = security_group_simulate_body(
                &group,
                current.as_ref(),
                read_fence_file(&file)?,
                since.as_deref(),
                crate::metrics::now_ms(),
            )?;
            let sim = client.post("/security-groups/-simulate", &body).await?;
            if json_out {
                print_json(out, &sim)?;
            } else {
                crate::flow::write_simulation(out, &sim)?;
            }
        }
    }
    Ok(())
}

/// `security-group simulate`의 본문: 지금 그룹(있으면)의 설명·모드에 파일의 규칙, 기간은 `since`(기본 7일)부터 지금까지
fn security_group_simulate_body(
    group: &str,
    current: Option<&Value>,
    file: Value,
    since: Option<&str>,
    now_ms: i64,
) -> anyhow::Result<Value> {
    let rules = match file {
        Value::Array(rules) => Value::Array(rules),
        Value::Object(mut o) if o.contains_key("rules") => o.remove("rules").unwrap(),
        Value::Object(mut o) if o.get("spec").is_some_and(|s| s.get("rules").is_some()) => {
            o.remove("spec").unwrap()["rules"].take()
        }
        _ => bail!("the file must hold a JSON list of rules or {{\"rules\": [...]}}"),
    };
    let mut spec = current
        .map(|g| g["spec"].clone())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    spec["rules"] = rules;
    let from_ms = match since {
        Some(s) => crate::metrics::time_ms(s, now_ms)?,
        None => now_ms - 7 * 86_400_000,
    };
    let to = (now_ms / 1000).max(0) as u64;
    Ok(json!({
        "groups": [{ "name": group, "spec": spec }],
        "window": { "from": (from_ms / 1000).max(0) as u64, "to": to },
    }))
}

async fn backup(
    client: &Client,
    cmd: BackupCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        BackupCmd::Create {
            vm,
            pool,
            store,
            name,
            incremental,
        } => {
            let target = match (&pool, &store) {
                (Some(p), _) => json!({ "pool": p }),
                (None, Some(s)) => json!({ "store": s }),
                (None, None) => bail!("give --pool or --store"),
            };
            backup_create(client, &vm, target, name, incremental, out).await?
        }
        BackupCmd::Verify { backup, wait } => {
            crate::backup_store::backup_verify(client, &backup, wait, out).await?
        }
        BackupCmd::Convert {
            backup,
            all_in_pool,
            store,
        } => {
            crate::backup_store::backup_convert(
                client,
                backup.as_deref(),
                all_in_pool.as_deref(),
                &store,
                out,
            )
            .await?
        }
        BackupCmd::Copy {
            backup,
            store,
            wait,
        } => crate::backup_store::backup_copy(client, &backup, &store, wait, out).await?,
        BackupCmd::Lock {
            backup,
            days,
            until,
            confirm,
        } => {
            crate::backup_store::backup_lock(client, &backup, days, until, &confirm, json_out, out)
                .await?
        }
        BackupCmd::DismissSuspicion { backup } => {
            crate::backup_store::backup_dismiss_suspicion(client, &backup, json_out, out).await?
        }
        BackupCmd::List { vm } => {
            let mut r = client.request(Method::GET, "/backups");
            if let Some(vm) = &vm {
                r = r.query(&[("vm", vm)]);
            }
            let list = client.send(r).await?;
            print_list(out, json_out, &list, BACKUP_HEADERS, backup_row)?;
        }
        BackupCmd::Get { backup } => {
            let mut b = client.get(&format!("/backups/{}", seg(&backup))).await?;
            if b["status"]["parent"].is_string() {
                b["chain"] = backup_chain(&b, &items(&client.get("/backups").await?));
            }
            print_json(out, &b)?
        }
        BackupCmd::Delete { backup, force } => backup_delete(client, &backup, force, out).await?,
        BackupCmd::Files { cmd } => {
            Box::pin(crate::file_restore::files(
                client,
                cmd,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        BackupCmd::RecoveryPoints {
            vm,
            before,
            check,
            count,
            args,
        } => {
            Box::pin(crate::recovery_check::recovery_points(
                client,
                &vm,
                before,
                check.then_some((usize::from(count), &args)),
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        BackupCmd::Check { backup, args } => {
            let body = args.body(&[backup], false)?;
            Box::pin(crate::recovery_check::start_check(
                client,
                &body,
                args.wait_done,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        BackupCmd::Restore {
            isolated: true,
            backup,
            pool,
            node,
            map,
            ..
        } => {
            let body = isolated_body(&backup, pool, node, &map)?;
            Box::pin(crate::recovery_check::start_check(
                client,
                &body,
                false,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        BackupCmd::Restore {
            backup,
            name,
            pool,
            node,
            live,
            wait,
            map,
            ..
        } => {
            let name = name.unwrap_or_default();
            let mut body = json!({ "name": name, "pool": pool, "node": node });
            // 청하지 않으면 보내지 않는다(옛 서버는 모르는 필드를 거절한다).
            if live {
                body["live"] = json!(true);
            }
            map.fill(client, &backup, &mut body).await?;
            let task = client
                .post(&format!("/backups/{}/restore", seg(&backup)), &body)
                .await?;
            if live && !wait {
                let id = cell(&task["id"]);
                writeln!(
                    out,
                    "live restore of backup {backup} to vm {name} started (task {id}); the VM runs as soon as it is wired, follow it with `orbivisorctl vm live-restore status {name}`"
                )?;
            } else {
                client.wait_task_for(&task, BACKUP_WAIT).await?;
                writeln!(out, "vm {name} restored from backup {backup}")?;
            }
        }
        BackupCmd::Replicate {
            backup,
            remote,
            pool,
            wait,
        } => backup_replicate(client, &backup, &remote, &pool, wait, out).await?,
    }
    Ok(())
}

/// `backup restore --isolated`: 켜 두는 복구 시험의 본문(계획 108). 격리 복원은 네트워크 맵만 받는다 — 보안 그룹·주소·GPU
/// 맵은 쓰지 않는다(클라이언트 오류).
fn isolated_body(
    backup: &str,
    pool: String,
    node: Option<String>,
    map: &crate::media::RestoreMapArgs,
) -> anyhow::Result<Value> {
    if !map.security_groups.is_empty()
        || !map.ips.is_empty()
        || !map.gpu_pools.is_empty()
        || map.no_gpu
        || map.no_shares
    {
        bail!(
            "--isolated takes only --network maps (no --security-group, --ip, --gpu-pool, --no-gpu or --no-shares)"
        );
    }
    let args = crate::recovery_check::CheckArgs {
        pool: Some(pool),
        node,
        networks: map.networks.clone(),
        ..Default::default()
    };
    args.body(&[backup.to_string()], true)
}

/// `backup create`: 백업 Task를 기다린다. 증분을 청했으면 증분이 됐는지, 아니면 전체로 한 이유를 보인다.
async fn backup_create(
    client: &Client,
    vm: &str,
    target: Value,
    name: Option<String>,
    incremental: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let store = target["store"].is_string();
    let mut body = target;
    body["name"] = json!(name);
    // 청하지 않으면 보내지 않는다(옛 서버는 모르는 필드를 거절한다).
    if incremental {
        body["incremental"] = json!(true);
    }
    let task = client
        .post(&format!("/vms/{}/backups", seg(vm)), &body)
        .await?;
    client.wait_task_for(&task, BACKUP_WAIT).await?;
    // 이름을 주지 않았거나 증분을 청했으면 만든 백업을 읽는다.
    let backup = if name.is_none() || incremental || store {
        let id = cell(&task["spec"]["op"]["backup"]);
        client.get(&format!("/backups/{}", seg(&id))).await?
    } else {
        Value::Null
    };
    let name = name.unwrap_or_else(|| cell(&backup["name"]));
    let kind = if !incremental {
        String::new()
    } else if backup["status"]["parent"].is_string() || backup["status"]["base"].is_string() {
        " (incremental)".into()
    } else {
        format!(" (full: {})", cell(&backup["status"]["full_reason"]))
    };
    // 저장소 백업은 새로 쓴 데이터와 논리 크기를 보인다.
    let kind = match &backup["status"]["store_stats"] {
        stats if store && stats.is_object() => format!(
            "{kind}: new {} of {}",
            bytes(&stats["new_bytes"]),
            bytes(&stats["logical_bytes"])
        ),
        _ => kind,
    };
    writeln!(out, "backup {name} of vm {vm} created{kind}")?;
    Ok(())
}

/// 증분 백업의 체인: 전체 백업부터 이 백업까지의 이름과 그 파일 크기의 합. `backups`는 백업 목록이고,
/// 거기 없는 조상은 id로 적고 거기서 멈춘다(이미 본 백업이 다시 나와도 멈춘다). 체인을 끝까지 따라가지
/// 못했거나 다 만들지 않은(`ready`가 아닌) 백업이 있으면 크기는 모르므로(부분 합은 보이지 않는다) 이름만
/// 적는다. 체인을 끝까지 따라갔으면 `replicas`에 체인 백업들의 원격 사본 (원격, 풀)마다 체인 n개 가운데
/// 사본이 ready로 적힌(사본 id가 있는) 백업 k개를 "k of n copied"로 적는다(복제 중이 아니어도 보이는
/// 상태).
fn backup_chain(backup: &Value, backups: &[Value]) -> Value {
    let stored = |b: &Value| -> u64 {
        b["status"]["disks"].as_array().map_or(0, |disks| {
            disks
                .iter()
                .filter_map(|d| d["stored_bytes"].as_u64())
                .sum()
        })
    };
    let ready = |b: &Value| b["status"]["phase"] == "ready";
    let mut names = vec![cell(&backup["name"])];
    let mut members = vec![backup];
    let mut total = stored(backup);
    let mut sized = ready(backup);
    let mut whole = true;
    let mut seen = std::collections::HashSet::from([backup["id"].clone()]);
    let mut parent = backup["status"]["parent"].clone();
    while let Some(id) = parent.as_str() {
        if !seen.insert(parent.clone()) {
            sized = false;
            whole = false;
            break;
        }
        let Some(b) = backups.iter().find(|b| b["id"] == id) else {
            names.push(id.to_string());
            sized = false;
            whole = false;
            break;
        };
        names.push(cell(&b["name"]));
        members.push(b);
        total += stored(b);
        sized &= ready(b);
        parent = b["status"]["parent"].clone();
    }
    names.reverse();
    members.reverse();
    let mut chain = json!({ "backups": names });
    if sized {
        chain["stored_bytes"] = total.into();
    }
    // 체인 백업들의 사본 (원격, 풀)을 전체 백업부터 처음 나온 차례로
    let mut targets: Vec<(&Value, &Value)> = Vec::new();
    for b in &members {
        for r in b["status"]["replicas"].as_array().into_iter().flatten() {
            let target = (&r["remote"], &r["pool"]);
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
    }
    if whole && !targets.is_empty() {
        let sent = |remote: &Value, pool: &Value| {
            members
                .iter()
                .filter(|b| {
                    b["status"]["replicas"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|r| {
                            r["remote"] == *remote
                                && r["pool"] == *pool
                                && r["state"] == "ready"
                                && r["backup"].is_string()
                        })
                })
                .count()
        };
        chain["replicas"] = targets
            .iter()
            .map(|&(remote, pool)| {
                json!({
                    "remote": remote,
                    "pool": pool,
                    "progress": format!("{} of {} copied", sent(remote, pool), members.len()),
                })
            })
            .collect();
    }
    chain
}

/// `backup replicate`: 복제 Task를 만든다. `wait`이면 끝날 때까지 기다리고, 아니면 Task를 따라가는
/// 방법을 알린다.
async fn backup_replicate(
    client: &Client,
    backup: &str,
    remote: &str,
    pool: &str,
    wait: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let task = client
        .post(
            &format!("/backups/{}/actions/replicate", seg(backup)),
            &json!({ "remote": remote, "pool": pool }),
        )
        .await?;
    if wait {
        client.wait_task_for(&task, BACKUP_WAIT).await?;
        writeln!(
            out,
            "backup {backup} replicated to pool {pool} of remote {remote}"
        )?;
    } else {
        let id = cell(&task["id"]);
        writeln!(
            out,
            "replication of backup {backup} to remote {remote} started (task {id}); follow it with `orbivisorctl task get {id}`"
        )?;
    }
    Ok(())
}

/// 백업을 지운다. `force`로 기록만 지웠으면(200) 서버의 알림을 보이고, 아니면 Task(202)를 기다린다.
async fn backup_delete(
    client: &Client,
    backup: &str,
    force: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let mut r = client.request(Method::DELETE, &format!("/backups/{}", seg(backup)));
    if force {
        r = r.query(&[("force", "true")]);
    }
    let got = client.send(r).await?;
    if let Some(message) = got["message"].as_str() {
        writeln!(out, "{message}")?;
    } else {
        let task = client.wait_task(&got).await?;
        writeln!(out, "backup {backup} deleted")?;
        // 원격 사본을 지우지 못했으면 성공한 Task에 경고가 남는다.
        if let Some(warning) = task["status"]["error"].as_str() {
            writeln!(out, "warning: {warning}")?;
        }
    }
    Ok(())
}

/// `backup list`의 열
const BACKUP_HEADERS: &[&str] = &[
    "NAME", "VM", "TARGET", "PHASE", "CREATED", "SIZE", "TYPE", "ORIGIN", "REPLICAS", "VERIFIED",
    "LOCKED", "SUSPECT", "BOOT",
];

/// `backup list`의 한 행. VM은 만든 때의 이름이고(VM을 지웠어도 남는다), SIZE는 백업 파일 크기의 합이다
/// (증분 백업은 증분 파일만). TYPE은 부모가 있으면 `incr`, 아니면 `full`이다. ORIGIN은 원격에서 받은
/// 사본의 `<보낸 클러스터>/<원본 id 앞 8자>`, REPLICAS는 원격 사본마다 `<원격>:<상태>`다. LOCKED는 지금 잠겼으면 끝나는
/// 날, SUSPECT는 의심 백업이면 `yes`(오탐으로 표시했으면 `dismissed`)다(계획 78). BOOT는 마지막 부팅 검증 결과
/// (`ok`·`failed`, 계획 108)다.
fn backup_row(b: &Value) -> Vec<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    backup_row_at(b, now)
}

fn backup_row_at(b: &Value, now: u64) -> Vec<String> {
    let status = &b["status"];
    let created = status["created_at"]
        .as_i64()
        .map_or_else(|| "-".to_string(), unix_time);
    let size = match status["disks"].as_array() {
        Some(disks) if status["phase"] == "ready" => bytes(
            &disks
                .iter()
                .filter_map(|d| d["stored_bytes"].as_u64())
                .sum::<u64>()
                .into(),
        ),
        _ => "-".into(),
    };
    let origin = &b["spec"]["origin"];
    let origin = match origin["backup"].as_str() {
        Some(id) => format!("{}/{}", cell(&origin["cluster"]), &id[..id.len().min(8)]),
        None => "-".into(),
    };
    let replicas = match status["replicas"].as_array() {
        Some(r) if !r.is_empty() => r
            .iter()
            .map(|r| format!("{}:{}", cell(&r["remote"]), cell(&r["state"])))
            .collect::<Vec<_>>()
            .join(","),
        _ => "-".into(),
    };
    // 저장소 백업(계획 68): 대상은 `store:S`, 크기는 새로 쓴 바이트, 종류는 base가 있으면 incr, 검증 결과
    let target = match b["spec"]["store"].as_str() {
        Some(s) => format!("store:{s}"),
        None => cell(&b["spec"]["pool"]),
    };
    let verified = match status["verify"]["state"].as_str() {
        Some(state) => state.to_string(),
        None if b["spec"]["store"].is_string() => "never".into(),
        None => "-".into(),
    };
    vec![
        cell(&b["name"]),
        cell(&b["spec"]["vm_name"]),
        target,
        cell(&status["phase"]),
        created,
        size,
        if status["parent"].is_string() || status["base"].is_string() {
            "incr"
        } else {
            "full"
        }
        .into(),
        origin,
        replicas,
        verified,
        crate::backup_store::lock_cell(b, now),
        crate::backup_store::suspect_cell(b),
        status["boot_check"]["state"]
            .as_str()
            .unwrap_or("-")
            .to_string(),
    ]
}

async fn backup_job(
    client: &Client,
    cmd: BackupJobCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        BackupJobCmd::Create(args) => {
            let job = client
                .post("/backup-jobs", &backup_job_create_body(&args))
                .await?;
            if args.disabled {
                writeln!(out, "backup job {} created (disabled)", args.name)?;
            } else {
                let next = job["status"]["next_run"]
                    .as_i64()
                    .map_or_else(|| "-".to_string(), unix_time);
                writeln!(out, "backup job {} created; next run {next}", args.name)?;
            }
        }
        BackupJobCmd::List => {
            let list = client.get("/backup-jobs").await?;
            print_list(out, json_out, &list, BACKUP_JOB_HEADERS, backup_job_row)?;
        }
        BackupJobCmd::Get { job } => print_json(
            out,
            &client.get(&format!("/backup-jobs/{}", seg(&job))).await?,
        )?,
        BackupJobCmd::Set(args) => {
            // If-Match 없이 보낸다: 스케줄러가 status를 자주 써서 revision이 곧잘 바뀐다.
            let path = format!("/backup-jobs/{}", seg(&args.job));
            let current = client.get(&path).await?;
            client
                .patch(&path, &backup_job_set_body(&args, &current))
                .await?;
            writeln!(out, "backup job {} updated", args.job)?;
        }
        BackupJobCmd::Delete { job } => {
            client
                .delete(&format!("/backup-jobs/{}", seg(&job)))
                .await?;
            writeln!(out, "backup job {job} deleted; its backups are kept")?;
        }
        BackupJobCmd::Run { job } => {
            client
                .send(client.request(Method::POST, &format!("/backup-jobs/{}/run", seg(&job))))
                .await?;
            writeln!(
                out,
                "backup job {job} will run at the scheduler's next check"
            )?;
        }
    }
    Ok(())
}

/// 리소스를 읽어 `edit`(읽은 리소스 → 새 spec)으로 바꾼 spec을 라벨과 함께 읽은 revision으로(`If-Match`) 다시
/// 쓴다(`UpdateRequest` 전체 바꾸기). HA 그룹·배치 규칙은 status를 쓰지 않으므로 다시 하지 않는다.
async fn replace_spec(
    client: &Client,
    path: &str,
    edit: impl FnOnce(&Value) -> Value,
) -> anyhow::Result<Value> {
    let current = client.get(path).await?;
    let labels = current.get("labels").cloned().unwrap_or_else(|| json!({}));
    let body = json!({ "labels": labels, "spec": edit(&current) });
    client
        .send(
            client
                .request(Method::PUT, path)
                .header(reqwest::header::IF_MATCH, cell(&current["revision"]))
                .json(&body),
        )
        .await
}

async fn ha_group(
    client: &Client,
    cmd: HaGroupCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        HaGroupCmd::List => {
            let list = client.get("/ha-groups").await?;
            print_list(out, json_out, &list, HA_GROUP_HEADERS, ha_group_row)?;
        }
        HaGroupCmd::Get { group } => print_json(
            out,
            &client.get(&format!("/ha-groups/{}", seg(&group))).await?,
        )?,
        HaGroupCmd::Create {
            name,
            nodes,
            node_group,
            restricted,
            nofailback,
        } => {
            let mut body = json!({
                "name": name,
                "spec": { "nodes": nodes, "restricted": restricted, "nofailback": nofailback }
            });
            if let Some(group) = node_group {
                body["spec"]["node_group"] = json!(group);
            }
            client.post("/ha-groups", &body).await?;
            writeln!(out, "HA group {name} created")?;
        }
        HaGroupCmd::Set(args) => {
            let path = format!("/ha-groups/{}", seg(&args.group));
            replace_spec(client, &path, |g| ha_group_set_spec(&args, g)).await?;
            writeln!(out, "HA group {} updated", args.group)?;
        }
        HaGroupCmd::Delete { group } => {
            client
                .delete(&format!("/ha-groups/{}", seg(&group)))
                .await?;
            writeln!(out, "HA group {group} deleted")?;
        }
    }
    Ok(())
}

async fn ha_check(
    client: &Client,
    cmd: HaCheckCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |check: &str| format!("/ha-checks/{}", seg(check));
    match cmd {
        HaCheckCmd::List => {
            let list = client.get("/ha-checks").await?;
            print_list(out, json_out, &list, HA_CHECK_HEADERS, ha_check_row)?;
        }
        HaCheckCmd::Get { check } => print_json(out, &client.get(&path(&check)).await?)?,
        HaCheckCmd::Create(args) => {
            client
                .post("/ha-checks", &ha_check_create_body(&args))
                .await?;
            writeln!(out, "HA check {} created", args.name)?;
        }
        HaCheckCmd::Set(args) => {
            replace_spec(client, &path(&args.check), |c| ha_check_set_spec(&args, c)).await?;
            writeln!(out, "HA check {} updated", args.check)?;
        }
        HaCheckCmd::Delete { check } => {
            client.delete(&path(&check)).await?;
            writeln!(out, "HA check {check} deleted")?;
        }
        HaCheckCmd::Preview(args) => {
            let res = client
                .post("/ha-checks/-preview", &ha_check_preview_body(&args))
                .await?;
            if json_out {
                print_json(out, &res)?;
            } else {
                writeln!(out, "when: {}", cell(&res["expression"]))?;
                let rows: Vec<Vec<String>> = res["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(ha_preview_row)
                    .collect();
                table(out, HA_PREVIEW_HEADERS, &rows)?;
                for note in res["notes"].as_array().into_iter().flatten() {
                    writeln!(out, "note: {}", cell(note))?;
                }
            }
        }
    }
    Ok(())
}

async fn placement_rule(
    client: &Client,
    cmd: PlacementRuleCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |rule: &str| format!("/placement-rules/{}", seg(rule));
    match cmd {
        PlacementRuleCmd::List => {
            let list = client.get("/placement-rules").await?;
            print_list(
                out,
                json_out,
                &list,
                PLACEMENT_RULE_HEADERS,
                placement_rule_row,
            )?;
        }
        PlacementRuleCmd::Get { rule } => print_json(out, &client.get(&path(&rule)).await?)?,
        PlacementRuleCmd::Create(args) => {
            client
                .post("/placement-rules", &placement_rule_create_body(&args))
                .await?;
            writeln!(out, "placement rule {} created", args.name)?;
        }
        PlacementRuleCmd::Set(args) => {
            replace_spec(client, &path(&args.rule), |r| {
                placement_rule_set_spec(&args, r)
            })
            .await?;
            writeln!(out, "placement rule {} updated", args.rule)?;
        }
        PlacementRuleCmd::Enable { rule } => {
            replace_spec(client, &path(&rule), |r| with_enabled(r, true)).await?;
            writeln!(out, "placement rule {rule} enabled")?;
        }
        PlacementRuleCmd::Disable { rule } => {
            replace_spec(client, &path(&rule), |r| with_enabled(r, false)).await?;
            writeln!(out, "placement rule {rule} disabled")?;
        }
        PlacementRuleCmd::Delete { rule } => {
            client.delete(&path(&rule)).await?;
            writeln!(out, "placement rule {rule} deleted")?;
        }
    }
    Ok(())
}

/// 읽은 규칙의 spec에서 `enabled`만 바꾼다.
fn with_enabled(rule: &Value, on: bool) -> Value {
    let mut spec = rule["spec"].clone();
    spec["enabled"] = json!(on);
    spec
}

/// `backup-job list`의 열
const BACKUP_JOB_HEADERS: &[&str] = &[
    "NAME", "POOL", "VMS", "SCHEDULE", "KEEP", "ENABLED", "NEXT", "LAST",
];

/// `backup-job list`의 한 행. 시각은 모두 UTC다. 끈 작업은 다음 실행이 없다.
fn backup_job_row(j: &Value) -> Vec<String> {
    let spec = &j["spec"];
    let status = &j["status"];
    let vms = &spec["vms"];
    let vms = if vms["all"] == true {
        "all".to_string()
    } else if let Some(names) = vms["names"].as_array() {
        names.iter().map(cell).collect::<Vec<_>>().join(",")
    } else if let Some(labels) = vms["labels"].as_object() {
        labels
            .iter()
            .map(|(k, v)| format!("{k}={}", cell(v)))
            .collect::<Vec<_>>()
            .join(",")
    } else {
        "-".to_string()
    };
    let days = match spec["schedule"]["days"].as_array() {
        Some(days) if !days.is_empty() => days.iter().map(cell).collect::<Vec<_>>().join(","),
        _ => "daily".to_string(),
    };
    let mut schedule = format!("{days} {} UTC", cell(&spec["schedule"]["at"]));
    if let Some(n) = spec["full_every"].as_u64().filter(|n| *n > 0) {
        schedule.push_str(&format!(", full every {n}"));
    }
    let keep: Vec<String> = ["last", "daily", "weekly", "monthly"]
        .iter()
        .filter_map(|unit| match spec["keep"][unit].as_u64() {
            Some(n) if n > 0 => Some(format!("{unit}={n}")),
            _ => None,
        })
        .collect();
    let keep = if keep.is_empty() {
        "all".to_string()
    } else {
        keep.join(",")
    };
    let enabled = spec["enabled"] != false;
    let next = match status["next_run"].as_i64() {
        Some(t) if enabled => unix_time(t),
        _ => "-".to_string(),
    };
    let last = if !status["run"].is_null() {
        "running".to_string()
    } else {
        let r = &status["last_run"];
        match r["finished_at"].as_i64() {
            Some(t) => format!(
                "{} ({} ok, {} failed)",
                unix_time(t),
                cell(&r["ok"]),
                cell(&r["failed"])
            ),
            None => "-".to_string(),
        }
    };
    vec![
        cell(&j["name"]),
        cell(&spec["pool"]),
        vms,
        schedule,
        keep,
        enabled.to_string(),
        next,
        last,
    ]
}

async fn import(
    client: &Client,
    cmd: ImportCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        ImportCmd::Ova { file, name } => {
            // 파일을 보내기 전에 서버가 받을 수 있는지 확인한다.
            let size = tokio::fs::metadata(&file)
                .await
                .with_context(|| format!("cannot read {}", file.display()))?
                .len()
                .to_string();
            client
                .send(
                    client
                        .request(Method::POST, "/vm-imports/ova/check")
                        .query(&[("name", name.as_str()), ("size", size.as_str())]),
                )
                .await?;
            let file_name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("{name}.ova"));
            let query = [("name", name.as_str()), ("file_name", file_name.as_str())];
            client.upload("/vm-imports/ova", &query, &file).await?;
            writeln!(
                out,
                "vm-import {name} uploaded; review it with `orbivisorctl import get {name}`"
            )?;
        }
        ImportCmd::EsxiBrowse { conn, fingerprint } => {
            let password = esxi_password(&conn)?;
            let connection = esxi_connection(&conn, fingerprint.as_deref(), &password);
            esxi_browse(client, &connection, json_out, out).await?;
        }
        ImportCmd::Esxi {
            name,
            conn,
            fingerprint,
            datastore,
            vmx,
        } => {
            let password = esxi_password(&conn)?;
            let connection = esxi_connection(&conn, Some(&fingerprint), &password);
            let body = esxi_import_body(&name, &connection, &datastore, &vmx);
            esxi_create(client, &body, out).await?;
        }
        ImportCmd::List => {
            let list = client.get("/vm-imports").await?;
            let (nodes, vms) = if json_out {
                (Vec::new(), Vec::new())
            } else {
                (
                    items(&client.get("/nodes").await?),
                    items(&client.get("/vms").await?),
                )
            };
            print_list(out, json_out, &list, IMPORT_HEADERS, |i| {
                import_row(i, &nodes, &vms)
            })?;
        }
        ImportCmd::Get { import } => {
            let import = client.get(&format!("/vm-imports/{}", seg(&import))).await?;
            if json_out {
                print_json(out, &import)?;
            } else {
                let nodes = items(&client.get("/nodes").await?);
                let vms = if import["status"]["vm"].is_null() {
                    Vec::new()
                } else {
                    items(&client.get("/vms").await?)
                };
                print_import(out, &import, &nodes, &vms)?;
            }
        }
        ImportCmd::Run(args) => {
            // `=` 없는 --net이 있을 때만 원본 네트워크를 읽는다.
            let sources = if args.nets.iter().any(|n| n.source.is_none()) {
                source_networks(
                    &client
                        .get(&format!("/vm-imports/{}", seg(&args.import)))
                        .await?,
                )
            } else {
                Vec::new()
            };
            let body = import_run_body(&args, &sources)?;
            let task = client
                .post(&format!("/vm-imports/{}/run", seg(&args.import)), &body)
                .await?;
            client.wait_task_for(&task, IMPORT_WAIT).await?;
            writeln!(out, "vm {} imported", args.name)?;
        }
        ImportCmd::Delete { import, force } => {
            let mut r = client.request(Method::DELETE, &format!("/vm-imports/{}", seg(&import)));
            if force {
                r = r.query(&[("force", "true")]);
            }
            let got = client.send(r).await?;
            // force로 기록만 지웠으면(200) 서버의 알림을 보이고, 아니면 Task(202)를 기다린다.
            if let Some(message) = got["message"].as_str() {
                writeln!(out, "{message}")?;
            } else {
                client.wait_task(&got).await?;
                writeln!(out, "vm-import {import} deleted")?;
            }
        }
    }
    Ok(())
}

/// ESXi 연결 오류. 믿을 지문이 없으면 서버 인증서의 지문을 확인하고 다시 하라고 알린다.
fn esxi_error(e: anyhow::Error) -> anyhow::Error {
    match e.downcast_ref::<ApiError>() {
        Some(api) if api.code == "untrusted_certificate" => {
            let fingerprint = cell(&api.details["fingerprint"]);
            anyhow::anyhow!(
                "the ESXi certificate fingerprint is {fingerprint}; check it and rerun with --fingerprint {fingerprint}"
            )
        }
        _ => e,
    }
}

/// `import esxi-browse`: 데이터스토어마다 VM 표
async fn esxi_browse(
    client: &Client,
    connection: &Value,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let got = client
        .post("/vm-imports/esxi/browse", connection)
        .await
        .map_err(esxi_error)?;
    if json_out {
        return Ok(print_json(out, &got)?);
    }
    let mut rows = Vec::new();
    for ds in got["datastores"].as_array().into_iter().flatten() {
        for vm in ds["vms"].as_array().into_iter().flatten() {
            rows.push(esxi_vm_row(&ds["name"], vm));
        }
    }
    table(out, ESXI_VM_HEADERS, &rows)?;
    Ok(())
}

/// `import esxi-browse`의 열
const ESXI_VM_HEADERS: &[&str] = &[
    "DATASTORE",
    "VMX",
    "NAME",
    "GUEST",
    "CPU",
    "MEMORY",
    "DISKS",
    "LOCKED",
];

/// `import esxi-browse`의 한 행. `.vmx`를 읽지 못한 VM은 NAME 자리에 오류를 보인다.
fn esxi_vm_row(datastore: &Value, vm: &Value) -> Vec<String> {
    let (name, guest, cpu, memory, disks) = match vm["error"].as_str() {
        Some(error) => (
            format!("error: {error}"),
            "-".into(),
            "-".into(),
            "-".into(),
            "-".into(),
        ),
        None => (
            cell(&vm["name"]),
            cell(&vm["guest_os"]),
            cell(&vm["vcpus"]),
            bytes(&vm["memory_mib"].as_u64().map(|m| m << 20).into()),
            cell(&vm["disks"]),
        ),
    };
    vec![
        cell(datastore),
        cell(&vm["vmx"]),
        name,
        guest,
        cpu,
        memory,
        disks,
        cell(&vm["locked"]),
    ]
}

/// `import esxi`: 가져오기를 만든다.
async fn esxi_create(
    client: &Client,
    body: &Value,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    client
        .post("/vm-imports/esxi", body)
        .await
        .map_err(esxi_error)?;
    writeln!(
        out,
        "vm-import {name} created; review it with `orbivisorctl import get {name}`",
        name = cell(&body["name"])
    )?;
    Ok(())
}

/// ESXi 원본의 표시(`esxi://호스트/데이터스토어/.vmx`). OVA 원본이면 `None`이다.
fn esxi_source(i: &Value) -> Option<String> {
    let esxi = &i["spec"]["source"]["esxi"];
    esxi.is_object().then(|| {
        format!(
            "esxi://{}/{}/{}",
            cell(&esxi["host"]),
            cell(&esxi["datastore"]),
            cell(&esxi["vmx"])
        )
    })
}

/// 목록에서 id가 `id`인 항목의 이름. 없으면 id다.
pub(crate) fn name_of(list: &[Value], id: &Value) -> String {
    list.iter()
        .find(|v| v["id"] == *id)
        .map_or_else(|| cell(id), |v| cell(&v["name"]))
}

/// `import list`의 열
const IMPORT_HEADERS: &[&str] = &["NAME", "NODE", "SOURCE", "PHASE", "VM"];

/// `import list`의 한 행. SOURCE는 원본 VM 이름이고, 원본을 읽지 못했으면 올린 파일 이름이다.
/// ESXi 원본이면 `esxi://호스트/데이터스토어/.vmx`다.
fn import_row(i: &Value, nodes: &[Value], vms: &[Value]) -> Vec<String> {
    let status = &i["status"];
    let source = match (esxi_source(i), status["source_vm"]["name"].as_str()) {
        (Some(esxi), _) => esxi,
        (None, Some(name)) => name.to_string(),
        (None, None) => cell(&i["spec"]["source"]["ova"]["file_name"]),
    };
    vec![
        cell(&i["name"]),
        name_of(nodes, &i["spec"]["node"]),
        source,
        cell(&status["phase"]),
        name_of(vms, &status["vm"]),
    ]
}

/// `import get`: 머리 줄들, 원본 디스크와 NIC 표, 경고
fn print_import(
    out: &mut (dyn Write + Send),
    i: &Value,
    nodes: &[Value],
    vms: &[Value],
) -> anyhow::Result<()> {
    let ova = &i["spec"]["source"]["ova"];
    let status = &i["status"];
    writeln!(out, "vm-import: {}", cell(&i["name"]))?;
    writeln!(out, "node: {}", name_of(nodes, &i["spec"]["node"]))?;
    match esxi_source(i) {
        Some(esxi) => writeln!(out, "source: {esxi}")?,
        None => writeln!(
            out,
            "source: {} ({})",
            cell(&ova["file_name"]),
            bytes(&ova["size_bytes"])
        )?,
    }
    writeln!(out, "phase: {}", cell(&status["phase"]))?;
    if !status["vm"].is_null() {
        writeln!(out, "vm: {}", name_of(vms, &status["vm"]))?;
    }
    if let Some(error) = status["error"].as_str() {
        writeln!(out, "error: {error}")?;
    }
    let src = &status["source_vm"];
    if src.is_object() {
        writeln!(
            out,
            "source vm: {} ({}, {}, {} vCPUs, {} cores per socket, {} MiB)",
            cell(&src["name"]),
            cell(&src["guest_os"]),
            cell(&src["firmware"]),
            cell(&src["vcpus"]),
            cell(&src["cores_per_socket"]),
            cell(&src["memory_mib"])
        )?;
    }
    let p = &status["proposal"];
    if p.is_object() {
        writeln!(
            out,
            "proposal: {} sockets x {} cores, {} MiB, {}, {} disks, {} NICs",
            cell(&p["sockets"]),
            cell(&p["cores"]),
            cell(&p["memory_mib"]),
            cell(&p["firmware"]),
            cell(&p["disk_bus"]),
            cell(&p["nic_model"])
        )?;
    }
    if src.is_object() {
        let disks: Vec<_> = src["disks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| {
                vec![
                    cell(&d["name"]),
                    cell(&d["file"]),
                    bytes(&d["capacity_bytes"]),
                    cell(&d["controller"]),
                ]
            })
            .collect();
        writeln!(out)?;
        table(out, &["DISK", "FILE", "SIZE", "CONTROLLER"], &disks)?;
        // PROPOSED는 이름이 같아 제안한 Orbivisor 네트워크다.
        let nics: Vec<_> = src["nics"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|n| {
                vec![
                    cell(&n["network"]),
                    cell(&n["adapter"]),
                    cell(&n["mac"]),
                    cell(&p["networks"][n["network"].as_str().unwrap_or_default()]),
                ]
            })
            .collect();
        writeln!(out)?;
        table(out, &["NETWORK", "ADAPTER", "MAC", "PROPOSED"], &nics)?;
    }
    if let Some(warnings) = status["warnings"].as_array().filter(|w| !w.is_empty()) {
        writeln!(out, "\nwarnings:")?;
        for w in warnings {
            writeln!(out, "  {}", cell(w))?;
        }
    }
    Ok(())
}

/// 이 기계의 opld에 보내는 클러스터 명령. 로그인이 필요 없다. 다른 명령이면 `None`이다.
async fn cluster_local(
    cmd: &ClusterCmd,
    out: &mut (dyn Write + Send),
) -> Option<anyhow::Result<()>> {
    let run = async {
        match cmd {
            ClusterCmd::Init {
                name,
                no_sdn,
                unlocked_ca,
                local: l,
            } => {
                let socket = l.socket();
                let body = init_body(name, *no_sdn, !unlocked_ca);
                let r = match local(&socket, "/init", &body).await {
                    // 계획 92 앞 orbivisord는 `sdn`을 모르는 칸으로 거절한다(본문 해석 실패 = 메시지 없는 422) — 그 판에는 SDN이
                    // 없으니 `sdn` 없이 다시 보낸다(롤링 업그레이드 시험·옛 데몬에 새 oplctl).
                    Err(e) if e.to_string() == OLD_INIT_REJECTION => {
                        local(&socket, "/init", &json!({ "cluster_name": name })).await?
                    }
                    r => r?,
                };
                writeln!(out, "cluster {name} created")?;
                writeln!(
                    out,
                    "admin password (shown only once): {}",
                    cell(&r["admin_password"])
                )?;
                writeln!(out, "CA fingerprint: {}", cell(&r["ca_fingerprint"]))?;
                if r["recovery_code"].is_string() {
                    writeln!(out, "\nrecovery code of the cluster CA (shown only once):")?;
                    writeln!(out, "  {}", cell(&r["recovery_code"]))?;
                    writeln!(
                        out,
                        "Keep it off the cluster. Adding a node and signing its certificate need it.\n\n\
                         to add a node, log in and run this on your computer:"
                    )?;
                    writeln!(
                        out,
                        "  orbivisorctl cluster join-token --name <node> --address <host>"
                    )?;
                } else {
                    writeln!(
                        out,
                        "join URL for the next node (single use, valid for 1 hour):"
                    )?;
                    writeln!(out, "  {}", cell(&r["join_url"]))?;
                    if !unlocked_ca {
                        writeln!(
                            out,
                            "warning: this orbivisord is older and did not lock the cluster CA key; after the \
                             upgrade run `orbivisorctl cluster ca rotate`"
                        )?;
                    }
                }
                writeln!(out, "log in with:")?;
                writeln!(
                    out,
                    "  orbivisorctl login --server https://{} --ca-fingerprint {}",
                    cell(&r["api_address"]),
                    cell(&r["ca_fingerprint"])
                )?;
                if let Some(line) = init_sdn_line(&r) {
                    writeln!(out, "{line}")?;
                }
            }
            ClusterCmd::Join { url, local: l } => {
                let r = local(&l.socket(), "/join", &json!({ "url": url })).await?;
                writeln!(
                    out,
                    "node {} joined cluster {}",
                    cell(&r["node"]),
                    cell(&r["cluster"])
                )?;
                if r["sdn_auto"] == true {
                    writeln!(
                        out,
                        "SDN (OVN): this node becomes an OVN chassis automatically; follow it with `orbivisorctl sdn status`"
                    )?;
                }
            }
            ClusterCmd::Leave { local: l } => {
                local(&l.socket(), "/leave", &json!({})).await?;
                writeln!(out, "this node left the cluster")?;
            }
            _ => return Ok(false),
        }
        anyhow::Ok(true)
    };
    match run.await {
        Ok(false) => None,
        Ok(true) => Some(Ok(())),
        Err(e) => Some(Err(e)),
    }
}

/// 옛 orbivisord가 `sdn` 칸 든 `/init` 본문을 거절할 때 [`local`]이 내는 오류(axum `Json` 거절 — JSON 메시지 없음)
const OLD_INIT_REJECTION: &str = "request failed: 422 Unprocessable Entity";

/// `cluster init`의 제어 소켓 본문(계획 92 §4.2 — 늘 `sdn`을 보낸다: 기본 켬, `--no-sdn`이면 끔)
fn init_body(name: &str, no_sdn: bool, lock_ca: bool) -> Value {
    json!({ "cluster_name": name, "sdn": !no_sdn, "lock_ca": lock_ca })
}

/// `cluster init` 출력 끝의 SDN 줄(응답의 `sdn` — 옛 orbivisord는 보내지 않는다)
fn init_sdn_line(r: &Value) -> Option<String> {
    let sdn = &r["sdn"];
    if !sdn.is_object() {
        return None;
    }
    Some(if sdn["on"] == true {
        format!(
            "SDN (OVN): setting up in the background on {}; follow it with `orbivisorctl sdn status`",
            cell(&r["node"])
        )
    } else {
        format!(
            "SDN (OVN): off ({}); turn it on later with `orbivisorctl sdn enable`",
            sdn["reason"].as_str().unwrap_or("--no-sdn")
        )
    })
}

/// `cluster status`의 SDN 제안 줄(계획 92 §8): 모든 노드가 `sdn-builtin`을 알고 SDN이 없을 때만. `sdn`은 `GET /sdn`(읽지
/// 못했으면 null — 그때는 없다)
fn sdn_off_line(nodes: &[Value], sdn: &Value) -> Option<String> {
    let all_know = !nodes.is_empty()
        && nodes.iter().all(|n| {
            n["status"]["features"]
                .as_array()
                .is_some_and(|f| f.iter().any(|x| x == "sdn-builtin"))
        });
    (all_know && sdn.is_object() && sdn["phase"].is_null()).then(|| {
        "SDN: off — preview turning it on with `orbivisorctl sdn enable --dry-run`".to_string()
    })
}

/// HAProxy가 노드 인증서를 확인할 클러스터 CA 파일(`GET /api/v1/cluster/ca`로 받는다)
const HAPROXY_CA_FILE: &str = "/etc/haproxy/orbivisor-ca.pem";

/// `cluster api-endpoints -o haproxy`: API 노드마다 HAProxy `server` 줄(TLS로 다시 암호화하고 클러스터 CA로
/// 확인, 헬스 체크는 backend의 `option httpchk GET /api/v1/health`)
fn haproxy_servers(list: &Value) -> Vec<String> {
    list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            format!(
                "server {} {} check ssl verify required ca-file {HAPROXY_CA_FILE}",
                cell(&e["name"]),
                cell(&e["address"])
            )
        })
        .collect()
}

/// 로그인한 서버의 API로 보내는 클러스터 명령
async fn cluster(
    client: &Client,
    cmd: ClusterCmd,
    output: Output,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let json_out = output == Output::Json;
    match cmd {
        ClusterCmd::Init { .. } | ClusterCmd::Join { .. } | ClusterCmd::Leave { .. } => {
            unreachable!("handled by cluster_local")
        }
        ClusterCmd::Upgrade { cmd } => {
            Box::pin(crate::upgrade::upgrade(
                client,
                cmd,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        ClusterCmd::Status => {
            let view = client.get("/cluster").await?;
            if json_out {
                print_json(out, &view)?;
                return Ok(());
            }
            print_cluster_status(out, &view)?;
            // SDN 제안은 읽을 수 있을 때만(옛 서버·권한 없음이면 줄이 없다)
            let nodes = match client.get("/nodes").await {
                Ok(list) => items(&list),
                Err(_) => Vec::new(),
            };
            let sdn = client.get("/sdn").await.unwrap_or(Value::Null);
            if let Some(line) = sdn_off_line(&nodes, &sdn) {
                writeln!(out, "{line}")?;
            }
        }
        ClusterCmd::Ca { cmd: Some(cmd) } => {
            crate::ca::run(client, cmd, json_out, out, &mut crate::ask::confirm_stdin).await?
        }
        ClusterCmd::Ca { cmd: None } => {
            let pem = client.get("/cluster/ca").await?;
            let pem = pem
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("the server did not send a PEM certificate"))?;
            write!(out, "{pem}")?;
            if !pem.ends_with('\n') {
                writeln!(out)?;
            }
        }
        ClusterCmd::Secrets { cmd } => {
            crate::secrets::run(client, cmd, json_out, out, &mut crate::ask::confirm_stdin).await?
        }
        ClusterCmd::ApiEndpoints => {
            let list = client.get("/cluster/api-endpoints").await?;
            if output == Output::Haproxy {
                for line in haproxy_servers(&list) {
                    writeln!(out, "{line}")?;
                }
            } else {
                print_list(out, json_out, &list, &["NAME", "ADDRESS", "ZONE"], |e| {
                    vec![cell(&e["name"]), cell(&e["address"]), cell(&e["zone"])]
                })?;
            }
        }
        ClusterCmd::JoinToken { ttl, node } if node.name.is_some() => {
            let url = crate::ca::signed_join_url(client, &node, ttl, || node.code.read()).await?;
            writeln!(out, "{}", *url)?;
        }
        ClusterCmd::JoinToken { ttl, .. } => {
            let created = client
                .post("/cluster/join-tokens", &json!({ "ttl_secs": ttl }))
                .await?;
            writeln!(out, "{}", cell(&created["url"]))?;
        }
        ClusterCmd::Failover => {
            let view = client.get("/cluster/failover").await?;
            if json_out {
                print_json(out, &view)?;
                return Ok(());
            }
            for line in failover_lines(&view) {
                writeln!(out, "{line}")?;
            }
        }
        ClusterCmd::Promote { confirm } => {
            client
                .post("/cluster/promote", &json!({ "confirm": confirm }))
                .await?;
            writeln!(
                out,
                "taking over from {confirm}: this node becomes the only voter (a standby restarts orbivisord first)"
            )?;
        }
        ClusterCmd::RestoreConfirm => {
            client.post("/cluster/restore-confirm", &json!({})).await?;
            writeln!(
                out,
                "restore confirmed: HA, VM autostart, placement and scheduled jobs run again"
            )?;
        }
        ClusterCmd::RemoveNode { node, force } => {
            if !force {
                bail!("removing a node cannot be undone; pass --force to confirm");
            }
            let resp = client.delete(&format!("/nodes/{}", seg(&node))).await?;
            writeln!(out, "node {node} removed from the cluster")?;
            for w in removal_warnings(&resp) {
                eprintln!("warning: {w}");
            }
        }
    }
    Ok(())
}

/// `cluster failover`의 줄들
fn failover_lines(view: &Value) -> Vec<String> {
    let role = view["role"].as_str().unwrap_or("off");
    let mut lines = vec![format!(
        "role: {}",
        match role {
            "primary" => "primary (the only voter)",
            "standby" => "standby (takes over when the primary stops answering)",
            "held" => "held (waiting to confirm the other node before electing)",
            _ => "off (not a two-node cluster)",
        }
    )];
    if role == "off" {
        return lines;
    }
    let peer = view["peer"].as_str().unwrap_or("?");
    let answers = match (
        view["peer_reachable"].as_bool(),
        view["unreachable_secs"].as_u64(),
    ) {
        (Some(true), _) => "answers".to_string(),
        (Some(false), Some(secs)) => format!("does not answer for {secs}s"),
        (Some(false), None) => "does not answer".to_string(),
        (None, _) => "not asked yet".to_string(),
    };
    lines.push(format!("peer: {peer} ({answers})"));
    if let Some(after) = view["takeover_after_secs"].as_u64()
        && role != "primary"
    {
        lines.push(format!("takes over after: {after}s without an answer"));
    }
    match view["problem"].as_str() {
        Some("no_fencing") => lines.push(format!(
            "problem: {peer} has no power fencing; set it with `orbivisorctl node fence set {peer} -f FILE`"
        )),
        Some("fence_failed") => {
            lines.push(format!("problem: cannot power off {peer} or confirm it is off"))
        }
        Some("not_seen") => lines.push(format!(
            "problem: {peer} has not answered since this node started, so this node does not take over on its own"
        )),
        Some("rejoin_old_leader") => lines.push(format!(
            "problem: {peer} runs an older version and cannot confirm this rejoining node caught up; upgrade {peer} to finish"
        )),
        _ => {}
    }
    if view["can_promote"] == true {
        lines.push(format!(
            "once {peer} is off: orbivisorctl cluster promote --confirm {peer}"
        ));
    }
    lines
}

/// 노드를 뺀 뒤 손으로 할 일(`DELETE /nodes/{key}`의 200 `warnings` — 예: Ceph 데몬 노드). 204면 없다.
fn removal_warnings(resp: &Value) -> Vec<String> {
    resp["warnings"]
        .as_array()
        .map(|w| {
            w.iter()
                .filter_map(|w| w.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// `vm migrate`: 마이그레이션 Task를 만들고 끝나기를 기다린다. `pool`과 `force`는 줄 때만 보낸다(옛 서버는
/// 모르는 필드를 거절한다). 기다리는 동안 디스크 복사 진행률과 메모리 단계를 `err`(stderr)에 알린다.
#[allow(clippy::too_many_arguments)]
async fn vm_migrate(
    client: &Client,
    vm: &str,
    node: &str,
    pool: Option<String>,
    disk_pools: &[(String, String)],
    force: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let mut body = json!({ "node": node });
    if let Some(pool) = pool {
        body["pool"] = json!(pool);
    }
    if !disk_pools.is_empty() {
        body["pools"] = json!(
            disk_pools
                .iter()
                .cloned()
                .collect::<std::collections::BTreeMap<_, _>>()
        );
    }
    if force {
        body["force"] = json!(true);
    }
    // `host` VM을 CPU가 다른 노드로 옮기면 경고한다(막지 않는다, 계획 63). 대상이 NUMA 모양을 받을 수 없으면 그
    // 까닭을 먼저 찍는다(계획 64 — API가 409로 막는다).
    migrate_warnings(client, vm, node, err).await?;
    crate::numa::migrate_reason(client, vm, node, err).await?;
    // 확정이 복제 방향을 뒤집으므로 복제 대상은 보내기 전에 읽는다. 읽지 못하면 POST가 오류를 알린다.
    let before = client.get(&format!("/vms/{}", seg(vm))).await.ok();
    let task = client
        .post(&format!("/vms/{}/migrate", seg(vm)), &body)
        .await?;
    let catch_up = before.is_some_and(|v| replicates_to(&v, &task["spec"]["op"]["node"]));
    // 마이그레이션은 일반 Task 제한(10분)보다 오래 걸릴 수 있다.
    let mut shown = None;
    client
        .wait_task_watch(&task, MIGRATE_WAIT, |t| {
            let progress = &t["status"]["progress"];
            let lines = if catch_up {
                catch_up_progress(vm, progress, &mut shown)
            } else {
                migrate_progress(vm, progress, &mut shown)
                    .into_iter()
                    .collect()
            };
            // 진행 줄을 쓰지 못해도(stderr가 닫힘) 마이그레이션은 계속 기다린다.
            for line in lines {
                let _ = writeln!(err, "{line}");
            }
            Ok(())
        })
        .await?;
    writeln!(out, "vm {vm}: migrated to {node}")?;
    Ok(())
}

/// 마지막으로 알린 마이그레이션 단계
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MigrateShown {
    /// 디스크 복사(퍼센트)
    Copying(u64),
    Memory,
}

/// 마이그레이션 Task의 `progress`에서 알릴 줄. 디스크 복사는 처음과 지난번보다 5퍼센트 포인트 넘게
/// 바뀌었을 때, 메모리 단계는 들어갈 때 한 번이다.
fn migrate_progress(
    vm: &str,
    progress: &Value,
    shown: &mut Option<MigrateShown>,
) -> Option<String> {
    match progress["stage"].as_str()? {
        "copying-disks" => {
            let done = progress["done_bytes"].as_u64().unwrap_or(0);
            let total = progress["total_bytes"].as_u64().unwrap_or(0);
            let percent = if total == 0 {
                0
            } else {
                (u128::from(done.min(total)) * 100 / u128::from(total)) as u64
            };
            let show = match *shown {
                None => true,
                Some(MigrateShown::Copying(last)) => percent.abs_diff(last) > 5,
                Some(MigrateShown::Memory) => false,
            };
            if !show {
                return None;
            }
            *shown = Some(MigrateShown::Copying(percent));
            Some(format!(
                "vm {vm}: copying disks {percent}% ({} of {})",
                gib(done),
                gib(total)
            ))
        }
        "migrating-memory" if *shown != Some(MigrateShown::Memory) => {
            *shown = Some(MigrateShown::Memory);
            Some(format!("vm {vm}: migrating memory"))
        }
        _ => None,
    }
}

/// VM의 복제 대상에 노드 `node`(id)가 있는지
fn replicates_to(vm: &Value, node: &Value) -> bool {
    !node.is_null()
        && vm["spec"]["replication"]
            .as_array()
            .is_some_and(|targets| targets.iter().any(|t| t["node"] == *node))
}

/// 복제본이 있는 노드로의 마이그레이션(복제 뒤 바뀐 것만 보낸다)에서 알릴 줄: 복사에 들어갈 때 한 번, 메모리
/// 단계에 들어갈 때 보낸 양과 함께 한 번이다. 진행률에 패스 번호가 없으므로 패스는 알리지 않는다.
fn catch_up_progress(vm: &str, progress: &Value, shown: &mut Option<MigrateShown>) -> Vec<String> {
    match progress["stage"].as_str() {
        Some("copying-disks") if shown.is_none() => {
            *shown = Some(MigrateShown::Copying(0));
            vec![format!("vm {vm}: copying the changes since the replica")]
        }
        Some("migrating-memory") if *shown != Some(MigrateShown::Memory) => {
            *shown = Some(MigrateShown::Memory);
            let sent = progress["done_bytes"].as_u64().unwrap_or(0);
            vec![
                format!("vm {vm}: sent {} of changes since the replica", mib(sent)),
                format!("vm {vm}: migrating memory"),
            ]
        }
        _ => Vec::new(),
    }
}

/// 바이트를 소수 한 자리 GiB로(`14.8 GiB`)
fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64)
}

/// 바이트를 소수 한 자리 MiB로(`12.0 MiB`)
fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64)
}

/// 지금 시각(유닉스 초)
pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 지난 시간을 두 단위로(`45s`, `4m12s`, `3h5m`, `2d3h`)
fn age(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m{}s", secs / 60, secs % 60),
        3600..86400 => format!("{}h{}m", secs / 3600, secs / 60 % 60),
        _ => format!("{}d{}h", secs / 86400, secs / 3600 % 24),
    }
}

/// 지난 시간을 가장 큰 단위 하나로(`45s`, `4m`, `3h`, `2d`)
pub(crate) fn ago(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

/// VM의 복제 대상마다 상태: `status.replication`의 항목들과, 아직 항목이 없는 `spec.replication`의 대상(`pending`)
fn replica_entries(vm: &Value) -> Vec<Value> {
    let mut entries = vm["status"]["replication"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for target in vm["spec"]["replication"].as_array().into_iter().flatten() {
        if !entries.iter().any(|e| e["node"] == target["node"]) {
            entries.push(json!({ "node": target["node"], "state": "pending" }));
        }
    }
    entries
}

/// `ready` 복제본을 HA·마이그레이션이 쓸 수 없는 이유(서버 `replica_ready`와 같은 규칙): VM의 지금 노드 로컬 풀
/// 디스크(볼륨 id와 `spec.size_bytes`) 가운데 그 회차에 같은 크기로 담기지 않은 것이 있다(더했거나 크기를 바꿨다).
/// `volumes`·`pools`는 `/volumes`·`/storage-pools`의 항목이다. 쓸 수 있거나 `ready`가 아니면 `None`이다.
fn replica_unusable(vm: &Value, e: &Value, volumes: &[Value], pools: &[Value]) -> Option<String> {
    if e["state"] != "ready" {
        return None;
    }
    let held = |volume: &Value| {
        e["volumes"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|v| v["id"] == volume["id"] && v["size_bytes"] == volume["spec"]["size_bytes"])
    };
    vm["spec"]["disks"].as_array()?.iter().find_map(|d| {
        let volume = volumes.iter().find(|v| v["name"] == d["volume"])?;
        let pool = pools.iter().find(|p| p["name"] == volume["spec"]["pool"])?;
        (node_local(pool) && !held(volume))
            .then(|| format!("HA cannot use it: disk {} changed", d["volume"]))
    })
}

/// 복제본으로 한 마지막 HA 복구(`status.last_recovery`)의 줄: `last recovery: 2026-11-16 10:05 UTC — node1 failed;
/// restarted on node2 from the replica taken at 2026-11-16 10:00 UTC (writes after that were lost)`. 없으면 `None`이다.
fn recovery_line(vm: &Value, nodes: &[Value]) -> Option<String> {
    let r = vm["status"]["last_recovery"].as_object()?;
    let time = |k: &str| {
        r.get(k)
            .and_then(Value::as_i64)
            .map_or_else(|| "-".into(), unix_time)
    };
    Some(format!(
        "last recovery: {} — {} failed; restarted on {} from the replica taken at {} (writes after that were lost)",
        time("at"),
        name_of(nodes, r.get("from").unwrap_or(&Value::Null)),
        name_of(nodes, r.get("node").unwrap_or(&Value::Null)),
        time("synced_at"),
    ))
}

/// `vm get`의 복제 줄: `replication: node2 ready 4m ago, node3 syncing`. 나이는 준비된 복제본만, HA가 쓸 수 없는 준비된
/// 복제본은 그 이유를([`replica_unusable`]), 마지막 회차가 실패했으면 그 이유를 붙인다. 복제 대상이 없으면 `None`이다.
fn replication_line(
    vm: &Value,
    nodes: &[Value],
    volumes: &[Value],
    pools: &[Value],
    now: u64,
) -> Option<String> {
    let entries = replica_entries(vm);
    if entries.is_empty() {
        return None;
    }
    let parts: Vec<String> = entries
        .iter()
        .map(|e| {
            let mut part = format!("{} {}", name_of(nodes, &e["node"]), cell(&e["state"]));
            if e["state"] == "ready"
                && let Some(at) = e["synced_at"].as_u64()
            {
                part.push_str(&format!(" {} ago", ago(now.saturating_sub(at))));
            }
            if let Some(why) = replica_unusable(vm, e, volumes, pools) {
                part.push_str(&format!(" ({why})"));
            }
            if let Some(error) = e["error"].as_str() {
                part.push_str(&format!(" (error: {error})"));
            }
            part
        })
        .collect();
    Some(format!("replication: {}", parts.join(", ")))
}

/// `vm replication`의 열
const REPLICATION_HEADERS: &[&str] = &["NODE", "STATE", "SYNCED", "AGE", "LAST", "SIZE", "ERROR"];

/// `vm replication`의 한 행: 마지막으로 끝난 회차의 시점·나이, 그 회차가 전체였는지와 보낸 양, 복제본 크기(담은
/// 디스크의 합), 마지막 실패 이유(없으면 HA가 쓸 수 없는 준비된 복제본의 이유 `unusable`)
fn replication_row(e: &Value, nodes: &[Value], unusable: Option<String>, now: u64) -> Vec<String> {
    let synced = e["synced_at"].as_u64();
    let done = e["generation"].is_string();
    let size: u64 = e["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["size_bytes"].as_u64())
        .sum();
    let how = if e["last_full"] == true {
        "full"
    } else {
        "incremental"
    };
    vec![
        name_of(nodes, &e["node"]),
        cell(&e["state"]),
        synced.map_or_else(|| "-".into(), |at| unix_time(at as i64)),
        synced.map_or_else(|| "-".into(), |at| age(now.saturating_sub(at))),
        if done {
            format!("{how} {}", bytes(&e["last_bytes"]))
        } else {
            "-".into()
        },
        if done {
            bytes(&json!(size))
        } else {
            "-".into()
        },
        match (e["error"].as_str(), unusable) {
            (None, Some(why)) => why,
            _ => cell(&e["error"]),
        },
    ]
}

/// `vm replicate`가 끝난 뒤 알릴 줄: `vm web: replicated to node2 (12.0 MiB, incremental)`
fn replicated_line(vm: &str, node: &str, entry: &Value) -> String {
    let how = if entry["last_full"] == true {
        "full"
    } else {
        "incremental"
    };
    let sent = mib(entry["last_bytes"].as_u64().unwrap_or(0));
    format!("vm {vm}: replicated to {node} ({sent}, {how})")
}

/// `vm replicate`: 복제 Task를 만들고(대상이 하나면 `node` 없이) 끝나기를 기다린 뒤 그 대상의 상태로 보낸 양과
/// 방식을 알린다. 회차를 건너뛰었으면(Task 경고) 그 경고를 알린다. 전체 복사는 오래 걸릴 수 있어 백업과 같은 한도로
/// 기다린다.
async fn vm_replicate(
    client: &Client,
    vm: &str,
    node: Option<&str>,
    no_wait: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let body = match node {
        Some(node) => json!({ "node": node }),
        None => json!({}),
    };
    let task = client
        .post(&format!("/vms/{}/replicate", seg(vm)), &body)
        .await?;
    let id = task["id"].as_str().context("response has no task id")?;
    if no_wait {
        writeln!(out, "vm {vm}: replication task {id} started")?;
        return Ok(());
    }
    let task = client
        .wait_task_watch(&task, BACKUP_WAIT, |_| Ok(()))
        .await?;
    // 건너뛴 회차는 보낸 것이 없다(대상의 상태는 앞 회차의 것이다).
    if let Some(warning) = task["status"]["error"].as_str() {
        writeln!(out, "vm {vm}: {warning}")?;
        return Ok(());
    }
    let current = client.get(&format!("/vms/{}", seg(vm))).await?;
    let list = client.get("/nodes").await?;
    let nodes = list["items"].as_array().cloned().unwrap_or_default();
    let target = &task["spec"]["op"]["node"];
    let entry = replica_entries(&current)
        .into_iter()
        .find(|e| e["node"] == *target)
        .unwrap_or(Value::Null);
    writeln!(
        out,
        "{}",
        replicated_line(vm, &name_of(&nodes, target), &entry)
    )?;
    Ok(())
}

/// `vm replication`: 복제 대상마다 상태 표. `-o json`은 항목들 그대로다.
async fn vm_replication(
    client: &Client,
    vm: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let current = client.get(&format!("/vms/{}", seg(vm))).await?;
    let entries = replica_entries(&current);
    if json_out {
        print_json(out, &Value::Array(entries))?;
        return Ok(());
    }
    let items = |list: Value| list["items"].as_array().cloned().unwrap_or_default();
    let nodes = items(client.get("/nodes").await?);
    let volumes = items(client.get("/volumes").await?);
    let pools = items(client.get("/storage-pools").await?);
    let now = now_secs();
    let rows: Vec<_> = entries
        .iter()
        .map(|e| {
            let unusable = replica_unusable(&current, e, &volumes, &pools);
            replication_row(e, &nodes, unusable, now)
        })
        .collect();
    table(out, REPLICATION_HEADERS, &rows)?;
    if let Some(line) = recovery_line(&current, &nodes) {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// HA를 켰는데 복제 대상이 없는지(잠시 끈 `ignored`는 켜지 않은 것으로 본다). 이중화(FT) VM은 복제와 함께 쓰지 못하므로 권하지
/// 않는다.
fn ha_without_replication(spec: &Value) -> bool {
    let ha = &spec["ha"];
    let on = *ha == true || (ha.is_object() && ha["state"] != "ignored");
    on && !spec["ft"].is_object()
        && spec["replication"]
            .as_array()
            .is_none_or(|targets| targets.is_empty())
}

/// 노드 로컬 풀인지(서버 `is_shared`의 반대): LVM-thin·ZFS 풀은 늘, 디렉터리 풀은 `shared`가 아니면 로컬이다.
pub(crate) fn node_local(pool: &Value) -> bool {
    match pool["spec"]["backend"]["kind"].as_str() {
        Some("lvm-thin" | "zfs") => true,
        Some("dir") => pool["spec"]["shared"] != true,
        _ => false,
    }
}

/// HA VM의 디스크가 노드 로컬 풀에 있는데 복제가 없으면 경고 줄(첫 디스크): 그 노드가 죽으면 HA가 다른 노드에서
/// 켤 수 없다. `volumes`·`pools`는 `/volumes`·`/storage-pools`의 항목이다.
fn ha_replica_warning(
    name: &str,
    spec: &Value,
    volumes: &[Value],
    pools: &[Value],
) -> Option<String> {
    if !ha_without_replication(spec) {
        return None;
    }
    spec["disks"].as_array()?.iter().find_map(|d| {
        let volume = volumes.iter().find(|v| v["name"] == d["volume"])?;
        let pool = &volume["spec"]["pool"];
        node_local(pools.iter().find(|p| p["name"] == *pool)?).then(|| {
            format!(
                "warning: HA cannot restart VM {name} elsewhere: disk {} is on node-local pool {pool} \
                 and has no replica (add --replicate)",
                d["volume"]
            )
        })
    })
}

/// [`ha_replica_warning`]을 `err`(stderr)에 쓴다. 볼륨·풀을 읽지 못하면 경고하지 않는다.
async fn warn_ha_without_replica(
    client: &Client,
    name: &str,
    spec: &Value,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    if !ha_without_replication(spec) {
        return Ok(());
    }
    let (Ok(volumes), Ok(pools)) = (
        client.get("/volumes").await,
        client.get("/storage-pools").await,
    ) else {
        return Ok(());
    };
    let items = |list: &Value| list["items"].as_array().cloned().unwrap_or_default();
    if let Some(line) = ha_replica_warning(name, spec, &items(&volumes), &items(&pools)) {
        writeln!(err, "{line}")?;
    }
    Ok(())
}

/// `vm get`: 표준 출력에는 VM JSON만 쓰고(스크립트가 그대로 읽는다), 실행 중 하드웨어(`hardware:`)와 다음 재시작 때
/// 적용할 변경(`pending:`) 요약은 `err`(stderr)에 쓴다. `-o json`이면 요약을 쓰지 않는다.
/// NIC `index`의 QoS 글(`qos out=100 in=200 dscp=46`), 없으면 None
fn nic_qos_line(vm: &Value, index: usize) -> Option<String> {
    let q = &vm["spec"]["nics"].get(index)?["qos"];
    if !q.is_object() {
        return None;
    }
    let qos = NicQosArg {
        out_mbps: q["out_mbps"].as_u64().map(|v| v as u32),
        in_mbps: q["in_mbps"].as_u64().map(|v| v as u32),
        burst_kbit: q["burst_kbit"].as_u64().map(|v| v as u32),
        dscp: q["dscp"].as_u64().map(|v| v as u8),
    };
    Some(format!("qos {}", qos.text()))
}

/// `vm get`의 NIC 큐 줄(계획 139-1, 큐가 둘 이상인 NIC만): `nic 0 (lan): queues 4`
fn nic_queue_lines(vm: &Value) -> Vec<String> {
    vm["spec"]["nics"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, n)| {
            let q = n["queues"].as_u64().filter(|&q| q > 1)?;
            Some(format!("nic {i} ({}): queues {q}", cell(&n["network"])))
        })
        .collect()
}

/// `vm get`의 NIC QoS 줄(계획 67, QoS가 있는 NIC만): `nic 0 (lan): qos out=100 in=200`
fn nic_qos_lines(vm: &Value) -> Vec<String> {
    let nics = vm["spec"]["nics"].as_array().cloned().unwrap_or_default();
    (0..nics.len())
        .filter_map(|i| {
            nic_qos_line(vm, i).map(|q| format!("nic {i} ({}): {q}", cell(&nics[i]["network"])))
        })
        .collect()
}

/// `vm get`의 허용 주소 줄(계획 139-2, 있는 NIC만): `nic 0 (lan): allowed 10.0.0.0/8, 0.0.0.0/0`
fn nic_allowed_lines(vm: &Value) -> Vec<String> {
    vm["spec"]["nics"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, n)| {
            let list: Vec<String> = n["allowed_addresses"]
                .as_array()?
                .iter()
                .map(cell)
                .collect();
            (!list.is_empty()).then(|| {
                format!(
                    "nic {i} ({}): allowed {}",
                    cell(&n["network"]),
                    list.join(", ")
                )
            })
        })
        .collect()
}

/// `vm get`의 SDN NIC 주소 줄(계획 65, 주소가 있는 NIC만): `nic 0 (tenant): 10.0.0.5, fd00::5`. 켜진 채 주소를 바꿔 옛
/// 주소도 받는 동안(계획 128)은 `(old 10.0.0.4 allowed for 27 min)`을 붙인다(`now_ms`는 지금 — 유닉스 ms).
fn nic_ip_lines(vm: &Value, now_ms: u64) -> Vec<String> {
    let started = vm["status"]["started_at"].as_u64();
    vm["spec"]["nics"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, n)| {
            let ips: Vec<String> = n["ips"].as_array()?.iter().map(cell).collect();
            if ips.is_empty() {
                return None;
            }
            let t = &n["ip_transition"];
            let old = match (t["boot"].as_u64(), t["expires_at"].as_u64()) {
                (Some(boot), Some(end)) if started == Some(boot) && end > now_ms => {
                    let olds: Vec<String> = t["old_ips"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(cell)
                        .collect();
                    format!(
                        " (old {} allowed for {} min)",
                        olds.join(", "),
                        (end - now_ms).div_ceil(60_000)
                    )
                }
                _ => String::new(),
            };
            Some(format!(
                "nic {i} ({}): {}{old}",
                cell(&n["network"]),
                ips.join(", ")
            ))
        })
        .collect()
}

/// `GET /vms/{key}/trust`의 한 줄. 신뢰된 호스트를 요구하지 않으면 없다.
fn trust_line(trust: &Value) -> Option<String> {
    let from = &trust["requirement"];
    let from = match from["from"].as_str()? {
        "folder" => format!("folder {}", cell(&from["name"])),
        "parent_folder" => "a parent folder".to_owned(),
        other => other.to_owned(),
    };
    let mut line = format!(
        "trusted host: required by {from}, {}",
        cell(&trust["state"])
    );
    if let Some(reason) = trust["reason"].as_str() {
        line += &format!(" (node {}: {reason})", cell(&trust["node"]));
    }
    if let Some(blocked) = trust["blocked"].as_str() {
        line += &format!("; cannot move: {blocked}");
    }
    Some(line)
}

async fn vm_get(
    client: &Client,
    vm: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let vm = client.get(&format!("/vms/{}", seg(vm))).await?;
    print_json(out, &vm)?;
    if !json_out {
        for line in cpu_lines(&vm).into_iter().chain(numa_lines(&vm)) {
            writeln!(err, "{line}")?;
        }
        if let Some(line) = hardware_line(&vm) {
            writeln!(err, "{line}")?;
        }
        write_firmware_lines(client, &vm, err).await?;
        for line in cdrom_lines(&vm)
            .into_iter()
            .chain(boot_line(&vm))
            .chain(cloud_init_lines(&vm))
            .chain(nic_ip_lines(&vm, now_secs() * 1000))
            .chain(nic_qos_lines(&vm))
            .chain(nic_queue_lines(&vm))
            .chain(nic_allowed_lines(&vm))
        {
            writeln!(err, "{line}")?;
        }
        // 요구는 폴더에서도 온다(계획 205). 이 자리를 모르는 옛 서버면 줄이 없다.
        if let Ok(trust) = client
            .get(&format!("/vms/{}/trust", cell(&vm["name"])))
            .await
            && let Some(line) = trust_line(&trust)
        {
            writeln!(err, "{line}")?;
        }
        // 볼륨을 읽을 권한이 없으면 템플릿 줄만 보인다.
        let volumes = match client.get("/volumes").await {
            Ok(list) => items(&list),
            Err(_) => Vec::new(),
        };
        for line in template_lines(&vm, &volumes) {
            writeln!(err, "{line}")?;
        }
        if !replica_entries(&vm).is_empty() || vm["status"]["last_recovery"].is_object() {
            let items = |list: Value| list["items"].as_array().cloned().unwrap_or_default();
            let nodes = items(client.get("/nodes").await?);
            let volumes = items(client.get("/volumes").await?);
            let pools = items(client.get("/storage-pools").await?);
            if let Some(line) = replication_line(&vm, &nodes, &volumes, &pools, now_secs()) {
                writeln!(err, "{line}")?;
            }
            if let Some(line) = recovery_line(&vm, &nodes) {
                writeln!(err, "{line}")?;
            }
        }
        let pending = pending_lines(&vm);
        if !pending.is_empty() {
            writeln!(err, "pending:")?;
            for line in pending {
                writeln!(err, "{line}")?;
            }
        }
    }
    Ok(())
}

async fn vm(
    client: &Client,
    cmd: VmCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        VmCmd::List(filter) => {
            let list = client.get("/vms").await?;
            let list = filter.apply(client, "vm", list).await?;
            print_list(out, json_out, &list, VM_HEADERS, vm_row)?;
        }
        VmCmd::Get { vm } => vm_get(client, &vm, json_out, out, &mut std::io::stderr()).await?,
        VmCmd::Cpu { vm } => vm_cpu(client, &vm, json_out, out).await?,
        VmCmd::Numa { vm } => Box::pin(vm_numa(client, &vm, json_out, out)).await?,
        VmCmd::LiveRestore { cmd } => {
            Box::pin(crate::backup_store::live_restore(
                client, cmd, json_out, out,
            ))
            .await?
        }
        VmCmd::FleetMove(args) => {
            Box::pin(crate::fleet_move::vm_fleet_move(
                client,
                args,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        VmCmd::Export(args) => {
            Box::pin(crate::vm_export::vm_export(
                client,
                args,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        VmCmd::Create(args) => {
            let node = match &args.node {
                Some(key) => Some(client.get(&format!("/nodes/{}", seg(key))).await?),
                None => None,
            };
            if let Some(preset) = args.preset {
                check_preset(
                    preset,
                    args.machine.map(|m| m == Machine::Q35),
                    args.firmware.map(|f| matches!(f, Firmware::Uefi)),
                )?;
            }
            let windows = args.preset == Some(Preset::Windows11);
            let machine = match args.machine {
                Some(m) => m,
                None if windows => Machine::Q35,
                None => {
                    // 폴더 권한만 있는 사용자는 노드 목록(루트 `cluster.read`)을 읽지 못한다.
                    let list = client.get("/nodes").await.map_err(|e| {
                        match e.downcast_ref::<ApiError>() {
                            Some(a) if a.code == "forbidden" => anyhow::anyhow!(
                                "cannot read the nodes to choose a machine type; pass --machine virt or --machine q35"
                            ),
                            _ => e,
                        }
                    })?;
                    let nodes = list["items"].as_array().cloned().unwrap_or_default();
                    default_machine(node.as_ref(), &nodes)?
                }
            };
            let node = node.map(|n| n["id"].clone());
            let boot = match &args.boot {
                Some(list) => Some(
                    parse_boot(list, args.disks.len(), args.cdroms.len())
                        .map_err(anyhow::Error::msg)?,
                ),
                None => None,
            };
            let ci_input = args.cloud_init.read()?;
            let disks: Vec<Value> = args
                .disks
                .iter()
                .enumerate()
                .map(|(i, volume)| {
                    let boot = match &boot {
                        Some((disks, _)) => disks[i],
                        None => (i == 0).then_some(1),
                    };
                    json!({ "volume": volume, "bus": "virtio-blk", "boot_order": boot })
                })
                .collect();
            let nics: Vec<Value> = args.nics.iter().map(nic_body).collect();
            let mut body = json!({
                "name": args.name,
                "spec": {
                    "cpu": {
                        "sockets": args.sockets.unwrap_or(1),
                        "cores": args.cores.unwrap_or(if windows { WINDOWS11_CORES } else { 1 }),
                    },
                    "memory_mib": args.memory.unwrap_or(if windows { WINDOWS11_MEMORY } else { 1024 }),
                    "machine": value_name(machine),
                    "firmware": value_name(args.firmware.unwrap_or(Firmware::Uefi)),
                    "disks": disks,
                    "nics": nics,
                    "restart": value_name(args.restart),
                    "node": node,
                    "ha": if args.policy.is_empty() {
                        json!(args.ha)
                    } else {
                        args.policy.apply(&Value::Null)
                    },
                }
            });
            if args.pinned {
                body["spec"]["placement"] = json!({ "pinned": true });
            }
            if args.trusted_host {
                body["spec"]["placement"]["trusted_host"] = json!(true);
            }
            args.gpu.apply(&mut body["spec"]);
            args.encrypt.apply(&mut body["spec"]);
            if let Some(f) = &args.folder
                && let Some(id) = resolve_folder(client, "vm", f).await?
            {
                body["spec"]["folder"] = json!(id);
            }
            if let Some(n) = args.max_vcpus {
                body["spec"]["cpu"]["max_vcpus"] = json!(n);
            }
            if let Some(n) = args.max_memory {
                body["spec"]["max_memory_mib"] = json!(n);
            }
            if let Some(n) = args.memory_guarantee {
                body["spec"]["memory_guarantee_mib"] = json!(n);
            }
            args.cpu.apply(&mut body["spec"]);
            args.numa.apply(&mut body["spec"])?;
            if !args.replicate.is_empty() {
                let list = client.get("/nodes").await?;
                let nodes = list["items"].as_array().cloned().unwrap_or_default();
                body["spec"]["replication"] = replication_spec(&args.replicate, &nodes)?;
            }
            if !args.cdroms.is_empty() {
                let mut cdroms = cdroms_value(&args.cdroms);
                if let Some((_, orders)) = &boot {
                    for (cdrom, order) in cdroms.iter_mut().zip(orders) {
                        if let Some(n) = order {
                            cdrom["boot_order"] = json!(n);
                        }
                    }
                }
                body["spec"]["cdroms"] = Value::Array(cdroms);
            }
            if args.cloud_init.wanted() {
                body["spec"]["cloud_init"] = cloud_init_update(
                    &Value::Null,
                    &args.cloud_init,
                    &ci_input,
                    CloudInitClear::default(),
                );
            }
            if let Some(preset) = args.preset {
                apply_preset(&mut body["spec"], preset);
            }
            firmware_update(&mut body["spec"], &args.fw, false)?;
            if let Some(count) = args.count {
                if !args.disks.is_empty() {
                    bail!(
                        "--disk attaches one existing volume; with --count give --new-disk POOL:GIB[:IMAGE] so that every VM gets its own disk"
                    );
                }
                let names = batch_names(&args.name, args.first, args.pad, count)?;
                let mut new_disks = Vec::with_capacity(args.new_disks.len());
                for d in &args.new_disks {
                    let format = value_name(volume_format(client, &d.pool, None).await?);
                    new_disks.push((d.clone(), format));
                }
                let batch = batch_body(
                    &body,
                    &names,
                    &new_disks,
                    &args.static_ips,
                    !args.no_spread,
                    args.start,
                );
                return vm_batch(client, batch, args.dry_run, json_out, out).await;
            }
            if args.dry_run {
                // 켤 VM은 켠 채로 확인해야 놓을 노드·용량·hard 배치 규칙을 본다(만들기는 꺼진 채 만들고 켠다).
                if args.start {
                    body["spec"]["power"] = json!("running");
                }
                let check = post_vm_check(client, &body).await?;
                return print_vm_check(out, &check, json_out);
            }
            if args.container {
                let isolation = match args.isolation {
                    Some(isolation) => isolation,
                    None => default_isolation(client, args.nesting).await?,
                };
                let body = container_body(body, &args, isolation);
                let task = client
                    .send(client.request(Method::POST, "/containers").json(&body))
                    .await?;
                // 이미지를 받아 푼다.
                client.wait_task_for(&task, IMPORT_WAIT).await?;
                let kernel = match isolation {
                    Isolation::Vm => "strong isolation, own kernel",
                    Isolation::Shared => "shares the kernel of its node",
                };
                writeln!(out, "container {} created ({kernel})", args.name)?;
                return Ok(());
            }
            let r = client.request(Method::POST, "/vms").json(&body);
            let (headers, _) = client.send_with_headers(r).await?;
            writeln!(out, "vm {} created", args.name)?;
            if let Some(warning) = warning_header(&headers) {
                eprintln!("warning: {warning}");
            }
            if windows {
                eprintln!("{WINDOWS11_NOTE}");
            }
            warn_ha_without_replica(client, &args.name, &body["spec"], &mut std::io::stderr())
                .await?;
            if args.start {
                act(client, &args.name, "start", out).await?;
            }
        }
        VmCmd::Set(args) => {
            let replication = if args.replicate.is_empty() {
                None
            } else {
                let list = client.get("/nodes").await?;
                let nodes = list["items"].as_array().cloned().unwrap_or_default();
                Some(replication_spec(&args.replicate, &nodes)?)
            };
            let ci_input = args.cloud_init.read()?;
            // Secure Boot는 UEFI 변수 초기화 Task와 한 요청으로 바꾼다(VM이 꺼져 있지 않으면 아무것도 바꾸기 전에 실패).
            if args.reset_uefi_vars
                && let Some(on) = args.fw.secure_boot
            {
                reset_with_secure_boot(client, &args.vm, on == Switch::On, out).await?;
            }
            let task = if args.changes_spec() {
                put_spec(client, &args.vm, |current| {
                    let mut body = vm_set_spec(current, &args);
                    args.numa.apply(&mut body["spec"])?;
                    replication_set(&mut body, replication.as_ref(), args.no_replicate);
                    media_set(&mut body, current, &args, &ci_input)?;
                    Ok(body)
                })
                .await?
            } else {
                None
            };
            if args.changes_ha() {
                let state = match args.policy.ha_state {
                    _ if args.no_ha => "off".to_string(),
                    Some(state) => value_name(state),
                    None => "on".to_string(),
                };
                writeln!(out, "vm {}: HA {state}", args.vm)?;
            }
            if args.pinned {
                writeln!(out, "vm {}: pinned", args.vm)?;
            }
            if args.no_pinned {
                writeln!(out, "vm {}: not pinned", args.vm)?;
            }
            if let Some(on) = args.trusted_host {
                let what = if on {
                    "requires a trusted host"
                } else {
                    "runs on any host"
                };
                writeln!(out, "vm {}: {what}", args.vm)?;
            }
            if !args.replicate.is_empty() {
                let names: Vec<&str> = args.replicate.iter().map(|t| t.node.as_str()).collect();
                writeln!(
                    out,
                    "vm {}: replication targets {}",
                    args.vm,
                    names.join(", ")
                )?;
            }
            if args.no_replicate {
                writeln!(out, "vm {}: replication off", args.vm)?;
            }
            if args.changes_ha() || args.changes_replication() {
                let current = client.get(&format!("/vms/{}", seg(&args.vm))).await?;
                warn_ha_without_replica(client, &args.vm, &current["spec"], &mut std::io::stderr())
                    .await?;
            }
            let mut done = Vec::new();
            if args.changes_hardware() {
                done.push(format!("vm {}: hardware updated", args.vm));
            }
            if args.cpu.given() {
                done.push(format!(
                    "vm {}: CPU updated (a running VM gets it at the next power cycle: `vm reboot`, not a reboot inside the guest)",
                    args.vm
                ));
            }
            if args.numa.given() {
                done.push(format!(
                    "vm {}: CPU placement updated (a running VM gets it at the next power cycle: `vm reboot`)",
                    args.vm
                ));
            }
            if let Some(list) = &args.boot {
                done.push(format!("vm {}: boot order {list}", args.vm));
            }
            if args.no_cloud_init {
                done.push(format!("vm {}: cloud-init off", args.vm));
            } else if args.changes_cloud_init() {
                done.push(format!("vm {}: cloud-init updated", args.vm));
            }
            if let Some(line) = firmware_done(&args.fw, args.reset_uefi_vars) {
                done.push(format!("vm {}: {line}", args.vm));
            }
            if args.changes_gpu() {
                done.push(format!(
                    "vm {}: GPU settings updated (a running VM gets GPU changes at its next start)",
                    args.vm
                ));
            }
            if !done.is_empty() {
                let done = done.join("\n");
                hotplug_result(client, &args.vm, task, args.no_wait, &done, out).await?;
            }
        }
        VmCmd::Cdrom { cmd } => vm_cdrom(client, cmd, out, &mut std::io::stderr()).await?,
        VmCmd::Disk { cmd } => match cmd {
            VmDiskCmd::Add {
                vm,
                volume,
                bus,
                boot_order,
                no_wait,
            } => {
                let task = put_spec(client, &vm, |current| {
                    Ok(disk_add_spec(current, &volume, bus, boot_order))
                })
                .await?;
                let done = format!("vm {vm}: disk {volume} added");
                hotplug_result(client, &vm, task, no_wait, &done, out).await?;
            }
            VmDiskCmd::Remove {
                vm,
                volume,
                no_wait,
            } => {
                let task =
                    put_spec(client, &vm, |current| disk_remove_spec(current, &volume)).await?;
                let done = format!("vm {vm}: disk {volume} removed");
                hotplug_result(client, &vm, task, no_wait, &done, out).await?;
            }
            VmDiskCmd::Attach {
                vm,
                volume,
                bus,
                serial,
                wwn,
                read_only,
                no_wait,
            } => {
                let body =
                    disk_attach_body(&volume, bus, serial.as_deref(), wwn.as_deref(), read_only);
                let r = client
                    .request(Method::POST, &format!("/vms/{}/disks", seg(&vm)))
                    .json(&body);
                let (headers, got) = client.send_with_headers(r).await?;
                let disk = &got["disk"];
                let done = format!(
                    "vm {vm}: disk {} attached ({}, serial {}{})",
                    cell(&disk["volume"]),
                    cell(&disk["bus"]),
                    cell(&disk["serial"]),
                    disk["wwn"]
                        .as_str()
                        .map(|w| format!(", WWN {w}"))
                        .unwrap_or_default()
                );
                hotplug_result(client, &vm, task_header(&headers), no_wait, &done, out).await?;
            }
            VmDiskCmd::Move {
                vm,
                disk,
                pool,
                preview,
                no_wait,
            } => {
                crate::disk_move::vm_disk_move(
                    client, &vm, &disk, &pool, preview, no_wait, json_out, out,
                )
                .await?
            }
            VmDiskCmd::Detach {
                vm,
                volume,
                no_wait,
            } => {
                let r = client.request(
                    Method::DELETE,
                    &format!("/vms/{}/disks/{}", seg(&vm), seg(&volume)),
                );
                let (headers, got) = client.send_with_headers(r).await?;
                if got.is_null() {
                    writeln!(out, "vm {vm}: disk {volume} is not attached")?;
                } else {
                    let done = format!("vm {vm}: disk {volume} detached");
                    hotplug_result(client, &vm, task_header(&headers), no_wait, &done, out).await?;
                }
            }
        },
        VmCmd::Nic { cmd } => match cmd {
            VmNicCmd::Add {
                vm,
                nic,
                model,
                mac,
                queues,
                allowed_address,
                no_wait,
            } => {
                let task = put_spec(client, &vm, |current| {
                    let mut body = nic_add_spec(current, &nic, model, mac.as_deref(), queues);
                    if let Some(added) = body["spec"]["nics"]
                        .as_array_mut()
                        .and_then(|n| n.last_mut())
                        .filter(|_| !allowed_address.is_empty())
                    {
                        added["allowed_addresses"] = json!(allowed_address);
                    }
                    Ok(body)
                })
                .await?;
                let done = format!("vm {vm}: NIC on network {} added", nic.network);
                hotplug_result(client, &vm, task, no_wait, &done, out).await?;
            }
            VmNicCmd::Remove { vm, nic, no_wait } => {
                let task = put_spec(client, &vm, |current| nic_remove_spec(current, &nic)).await?;
                let done = format!("vm {vm}: NIC {nic} removed");
                hotplug_result(client, &vm, task, no_wait, &done, out).await?;
            }
            VmNicCmd::Set {
                vm,
                nic,
                queues,
                allowed_address,
                no_allowed_addresses,
            } => {
                let allowed = !allowed_address.is_empty() || no_allowed_addresses;
                put_spec(client, &vm, |current| {
                    let mut body = current.clone();
                    if let Some(q) = queues {
                        body = nic_queues_spec(current, &nic, q)?;
                    }
                    if allowed {
                        body = nic_allowed_update(&body, &nic, &allowed_address)?;
                    }
                    Ok(body)
                })
                .await?;
                if let Some(q) = queues {
                    writeln!(out, "vm {vm}: NIC {nic} queues {q}")?;
                }
                if !allowed {
                } else if allowed_address.is_empty() {
                    writeln!(out, "vm {vm}: NIC {nic} has no allowed addresses")?;
                } else {
                    writeln!(
                        out,
                        "vm {vm}: NIC {nic} allowed addresses {}",
                        allowed_address.join(", ")
                    )?;
                }
            }
        },
        VmCmd::Hotplug { vm, no_wait } => {
            let task = client
                .send(client.request(Method::POST, &format!("/vms/{}/actions/hotplug", seg(&vm))))
                .await?;
            let id = task["id"].as_str().context("response has no task id")?;
            let done = format!("vm {vm}: hotplug done");
            hotplug_result(client, &vm, Some(id.to_string()), no_wait, &done, out).await?;
        }
        VmCmd::Ft { cmd } => crate::ft::run(client, cmd, json_out, out).await?,
        VmCmd::Encrypt {
            vm,
            provider,
            no_wait,
        } => {
            crate::key_provider::vm_crypt(client, &vm, true, provider.as_deref(), no_wait, out)
                .await?
        }
        VmCmd::Decrypt { vm, no_wait } => {
            crate::key_provider::vm_crypt(client, &vm, false, None, no_wait, out).await?
        }
        VmCmd::Replicate { vm, node, no_wait } => {
            vm_replicate(client, &vm, node.as_deref(), no_wait, out).await?
        }
        VmCmd::Replication { vm } => vm_replication(client, &vm, json_out, out).await?,
        VmCmd::NicQos {
            vm,
            index,
            settings,
            clear,
            no_wait,
        } => {
            if settings.is_empty() && !clear {
                bail!("give out=MBPS, in=MBPS, burst=KBIT or dscp=N, or --clear");
            }
            let task = put_spec(client, &vm, |current| {
                nic_qos_update(current, index, &settings, clear).map(|(body, _)| body)
            })
            .await?;
            let current = client.get(&format!("/vms/{}", seg(&vm))).await?;
            let now = nic_qos_line(&current, index).unwrap_or_else(|| "no QoS".into());
            let done = format!("vm {vm}: NIC {index} {now}");
            hotplug_result(client, &vm, task, no_wait, &done, out).await?;
        }
        VmCmd::NicSg { vm, index, groups } => {
            put_spec(client, &vm, |current| {
                nic_groups_update(current, index, &groups)
            })
            .await?;
            if groups.is_empty() {
                writeln!(out, "vm {vm}: NIC {index} has no security groups")?;
            } else {
                writeln!(
                    out,
                    "vm {vm}: NIC {index} security groups {}",
                    groups.join(", ")
                )?;
            }
        }
        VmCmd::Start { vm } => act(client, &vm, "start", out).await?,
        VmCmd::Stop { vm, force } => {
            act(
                client,
                &vm,
                if force { "stop?mode=force" } else { "stop" },
                out,
            )
            .await?
        }
        VmCmd::Reboot { vm } => act(client, &vm, "reboot", out).await?,
        VmCmd::Migrate {
            vm,
            node,
            pool,
            disk_pools,
            force,
        } => {
            vm_migrate(
                client,
                &vm,
                &node,
                pool,
                &disk_pools,
                force,
                out,
                &mut std::io::stderr(),
            )
            .await?
        }
        VmCmd::Move { vm, node, cold: _ } => crate::gpu::vm_move(client, &vm, &node, out).await?,
        VmCmd::Usb { cmd } => Box::pin(crate::usb::vm_usb(client, cmd, json_out, out)).await?,
        VmCmd::Share { cmd } => {
            Box::pin(crate::share::vm_share(client, cmd, json_out, out)).await?
        }
        VmCmd::Gpu { vm, range } => {
            Box::pin(crate::gpu::vm_gpu(
                client,
                &vm,
                range,
                json_out,
                out,
                &mut std::io::stderr(),
            ))
            .await?
        }
        VmCmd::FleetMigrate(args) => {
            crate::fleet::fleet_migrate(client, args, json_out, out, &mut std::io::stderr()).await?
        }
        VmCmd::FleetResolve {
            vm,
            force_keep_source,
        } => crate::fleet::fleet_resolve(client, &vm, force_keep_source, out).await?,
        VmCmd::Delete { vm, with_snapshots } => {
            if with_snapshots {
                // 내부 스냅샷은 서로 독립이라 차례는 상관없다. VM을 지울 수 없는데 스냅샷만
                // 지우지 않도록 먼저 모두 확인한다.
                let current = client.get(&format!("/vms/{}", seg(&vm))).await?;
                let list = client.get(&format!("/vms/{}/snapshots", seg(&vm))).await?;
                let mut items = list["items"].as_array().cloned().unwrap_or_default();
                check_deletable(&vm, &current, &items)?;
                // 지우는 사이 예약 스냅샷이 새로 생기지 않게 예약을 먼저 끄고 다시 확인한다.
                if schedule_is_on(&current) {
                    put_schedule(client, &vm, None).await?;
                    writeln!(out, "snapshot schedule of vm {vm} turned off")?;
                    let current = client.get(&format!("/vms/{}", seg(&vm))).await?;
                    let list = client.get(&format!("/vms/{}/snapshots", seg(&vm))).await?;
                    items = list["items"].as_array().cloned().unwrap_or_default();
                    check_deletable(&vm, &current, &items)?;
                }
                for s in items {
                    let name = cell(&s["spec"]["name"]);
                    let path = format!("/vms/{}/snapshots/{}", seg(&vm), seg(&cell(&s["id"])));
                    client.wait_task(&client.delete(&path).await?).await?;
                    writeln!(out, "snapshot {name} of vm {vm} deleted")?;
                }
            }
            client.delete(&format!("/vms/{}", seg(&vm))).await?;
            writeln!(out, "vm {vm} deleted")?;
        }
        VmCmd::Clone {
            vm,
            name,
            count,
            first,
            pad,
            snapshot,
            pool,
            linked,
            full,
            numa,
            ips,
        } => {
            let names = match count {
                Some(count) => batch_names(&name, first, pad, count)?,
                None => vec![name],
            };
            let mut body = json!({ "name": names[0], "snapshot": snapshot, "pool": pool });
            if names.len() > 1 {
                body["more"] = json!(names[1..]);
            }
            if !ips.is_empty() {
                body["ips"] = crate::sdn::ips_by_index(&ips);
            }
            if let Some(linked) = linked_value(linked, full) {
                body["linked"] = json!(linked);
            }
            numa.request_fields(&mut body, true)?;
            let task = client
                .post(&format!("/vms/{}/clone", seg(&vm)), &body)
                .await?;
            let done = client.wait_task_for(&task, IMPORT_WAIT).await?;
            for name in &names {
                writeln!(out, "vm {name} cloned from {vm}")?;
            }
            if let Some(warning) = done["status"]["error"].as_str() {
                eprintln!("warning: {warning}");
            }
        }
        VmCmd::Snapshot { cmd } => snapshot(client, cmd, json_out, out).await?,
        VmCmd::Firmware { cmd } => firmware(client, cmd, out, &mut std::io::stderr()).await?,
        VmCmd::Guest(args) => guest(client, args, json_out, out).await?,
        VmCmd::Attestation { vm } => {
            crate::firmware::attestation(client, &vm, json_out, out).await?
        }
        VmCmd::Stats { vm, stats } if stats.range.given() => {
            let path = format!("/vms/{}/metrics/history", seg(&vm));
            history(client, &path, &stats.range, json_out, out).await?
        }
        VmCmd::Stats { vm, stats } => {
            vm_stats(
                client,
                &vm,
                stats.watch,
                json_out,
                out,
                &mut std::io::stderr(),
            )
            .await?
        }
        VmCmd::Console { vm, port } => {
            // 콘솔을 열 수 있는지 먼저 확인한다(없는 VM, 권한).
            client.get(&format!("/vms/{}", seg(&vm))).await?;
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
                .await
                .with_context(|| format!("cannot listen on 127.0.0.1:{port}"))?;
            let port = listener.local_addr()?.port();
            writeln!(
                out,
                "console of {vm}: vnc://127.0.0.1:{port} (Ctrl-C to quit)"
            )?;
            out.flush()?;
            tokio::select! {
                result = crate::console::serve(client.clone(), vm, listener) => result?,
                _ = tokio::signal::ctrl_c() => {}
            }
        }
    }
    Ok(())
}

/// `task list`의 한 행. HA 복구면 OP에 죽은 노드를 붙인다(`vm-ha-recover (from A)`).
fn task_row(t: &Value) -> Vec<String> {
    let op = &t["spec"]["op"];
    let mut kind = cell(&op["kind"]);
    if op["kind"] == "vm-ha-recover" {
        kind = format!("{kind} (from {})", cell(&op["from"]));
    }
    vec![
        cell(&t["id"]),
        kind,
        cell(&t["spec"]["target"]),
        cell(&t["status"]["state"]),
        cell(&t["status"]["error"]),
    ]
}

/// `vm list`의 열
const VM_HEADERS: &[&str] = &["NAME", "POWER", "PHASE", "NODE", "HA", "PID", "ERROR"];

/// `vm list`의 한 행. 마이그레이션 중이면 NODE에 대상 노드를 붙인다(`A -> B`). 템플릿이면 PHASE가 `template`이다.
fn vm_row(v: &Value) -> Vec<String> {
    let mut node = cell(&v["status"]["node"]);
    let target = &v["status"]["migration"]["node"];
    if !target.is_null() {
        node = format!("{node} -> {}", cell(target));
    }
    // 템플릿은 켜지지 않으므로 PHASE 자리에 템플릿임을 보인다.
    let phase = if v["spec"]["template"] == true {
        "template".to_string()
    } else {
        cell(&v["status"]["phase"])
    };
    vec![
        cell(&v["name"]),
        cell(&v["spec"]["power"]),
        phase,
        node,
        ha_cell(&v["spec"]["ha"]),
        cell(&v["status"]["pid"]),
        cell(&v["status"]["last_error"]),
    ]
}

/// `vm list`의 HA 열: 옛 bool은 `true`/`false`, 정책 객체는 그 `state`(없으면 기본 `started`).
fn ha_cell(ha: &Value) -> String {
    match ha {
        Value::Object(policy) => policy
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("started")
            .to_string(),
        // 옛 서버는 보내지 않는다 — HA VM이 아니다.
        _ => (*ha == true).to_string(),
    }
}

/// `--machine`이 없을 때의 머신: 지정 노드의 arch, 아니면 arch를 아는 노드가 모두 같은 arch.
fn default_machine(node: Option<&Value>, nodes: &[Value]) -> anyhow::Result<Machine> {
    let machine = |n: &Value| match n["status"]["arch"].as_str() {
        Some("x86_64") => Some(Machine::Q35),
        Some("aarch64") => Some(Machine::Virt),
        _ => None,
    };
    if let Some(m) = node.and_then(machine) {
        return Ok(m);
    }
    let mut known = nodes.iter().filter_map(machine);
    match known.next() {
        Some(first) if known.all(|m| m == first) => Ok(first),
        _ => bail!(
            "cannot choose a machine type from the node architectures; pass --machine virt or --machine q35"
        ),
    }
}

/// 서버의 VM 삭제 조건(꺼짐을 바라고 멈췄거나 실패함)과 모든 스냅샷이 다 만들어졌는지 본다.
/// `vm delete --with-snapshots`가 아무것도 지우기 전에 쓴다.
fn check_deletable(vm: &str, current: &Value, snapshots: &[Value]) -> anyhow::Result<()> {
    let stopped = current["spec"]["power"] == "stopped"
        && matches!(
            current["status"]["phase"].as_str(),
            Some("stopped" | "failed")
        );
    if !stopped {
        bail!("VM {vm} is not stopped; stop it first");
    }
    if let Some(s) = snapshots.iter().find(|s| s["status"]["phase"] != "ready") {
        bail!(
            "snapshot {} of VM {vm} is still being created; try again later",
            cell(&s["spec"]["name"])
        );
    }
    Ok(())
}

async fn snapshot(
    client: &Client,
    cmd: SnapshotCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        SnapshotCmd::Create {
            vm,
            name,
            description,
            no_memory,
        } => {
            // 메모리를 담을지는 생략하면 서버가 정한다(실행 중이면 담는다).
            let body = json!({
                "name": name,
                "description": description.unwrap_or_default(),
                "memory": no_memory.then_some(false),
            });
            let task = client
                .post(&format!("/vms/{}/snapshots", seg(&vm)), &body)
                .await?;
            client.wait_task(&task).await?;
            writeln!(out, "snapshot {name} of vm {vm} created")?;
        }
        SnapshotCmd::List { vm } => {
            let list = client.get(&format!("/vms/{}/snapshots", seg(&vm))).await?;
            if json_out {
                return print_list(out, true, &list, &[], |_| vec![]);
            }
            let current =
                client.get(&format!("/vms/{}", seg(&vm))).await?["status"]["snapshot"].clone();
            let items = list["items"].as_array().cloned().unwrap_or_default();
            let rows = snapshot_rows(&items, current.as_str());
            table(out, SNAPSHOT_HEADERS, &rows)?;
        }
        SnapshotCmd::Revert { vm, name } => {
            let path = format!("/vms/{}/snapshots/{}/revert", seg(&vm), seg(&name));
            let task = client.send(client.request(Method::POST, &path)).await?;
            client.wait_task(&task).await?;
            writeln!(out, "vm {vm}: reverted to snapshot {name}")?;
        }
        SnapshotCmd::Delete { vm, name } => {
            let task = client
                .delete(&format!("/vms/{}/snapshots/{}", seg(&vm), seg(&name)))
                .await?;
            client.wait_task(&task).await?;
            writeln!(out, "snapshot {name} of vm {vm} deleted")?;
        }
        SnapshotCmd::Schedule(args) => schedule(client, args, json_out, out).await?,
    }
    Ok(())
}

/// 예약을 보거나 바꾼다([`put_schedule`]).
async fn schedule(
    client: &Client,
    args: ScheduleArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = format!("/vms/{}", seg(&args.vm));
    let schedule = schedule_value(&args);
    if schedule.is_none() && !args.off {
        let current = client.get(&path).await?;
        if json_out {
            let view = json!({
                "snapshot_schedule": current["spec"]["snapshot_schedule"],
                "schedule_error": current["status"]["schedule_error"],
            });
            print_json(out, &view)?;
        } else {
            write!(out, "{}", describe_schedule(&current))?;
        }
        return Ok(());
    }
    put_schedule(client, &args.vm, schedule.clone()).await?;
    match schedule {
        Some(_) => writeln!(out, "vm {}: snapshot schedule set", args.vm)?,
        None => writeln!(out, "vm {}: snapshot schedule off", args.vm)?,
    }
    Ok(())
}

/// VM `vm`의 예약을 `schedule`로 바꾼다(`None`이면 끈다).
async fn put_schedule(client: &Client, vm: &str, schedule: Option<Value>) -> anyhow::Result<()> {
    put_spec_field(
        client,
        vm,
        "snapshot_schedule",
        schedule.unwrap_or(Value::Null),
    )
    .await
}

/// VM `vm`의 spec 필드 `field`를 `value`로 바꾼다.
async fn put_spec_field(
    client: &Client,
    vm: &str,
    field: &str,
    value: Value,
) -> anyhow::Result<()> {
    put_spec(client, vm, |current| {
        Ok(spec_update(current, field, value.clone()))
    })
    .await?;
    Ok(())
}

/// VM `vm`을 읽어 `body`(읽은 VM → 수정 본문)로 만든 본문을 그 revision으로(`If-Match`) 다시 쓴다. 실행 중인
/// VM의 하드웨어를 바꿔 서버가 핫플러그 Task를 만들었으면 그 id(`orbivisor-task` 헤더)를 돌려준다.
pub(crate) async fn put_spec(
    client: &Client,
    vm: &str,
    body: impl Fn(&Value) -> anyhow::Result<Value>,
) -> anyhow::Result<Option<String>> {
    let path = format!("/vms/{}", seg(vm));
    let mut retries = SpecRetries::default();
    loop {
        let current = client.get(&path).await?;
        let r = client
            .request(Method::PUT, &path)
            .header(reqwest::header::IF_MATCH, cell(&current["revision"]))
            .json(&body(&current)?);
        match client.send_with_headers(r).await {
            Err(e) => match retries.next(&e.to_string()) {
                Some(delay) => tokio::time::sleep(delay).await,
                None => return Err(e),
            },
            Ok((headers, _)) => {
                if let Some(warning) = warning_header(&headers) {
                    eprintln!("warning: {warning}");
                }
                return Ok(task_header(&headers));
            }
        }
    }
}

/// VM에 예약이 있는지
fn schedule_is_on(vm: &Value) -> bool {
    !vm["spec"]["snapshot_schedule"].is_null()
}

/// VM 수정 PUT을 다시 할 횟수
#[derive(Default)]
pub(crate) struct SpecRetries {
    mismatch: u32,
    busy: u32,
}

impl SpecRetries {
    /// 오류 `error`면 얼마 뒤에 다시 할지. 읽은 뒤 status만 바뀌어도 revision이 달라지므로
    /// `revision_mismatch`는 바로 세 번까지, 스냅샷·복제 Task 중이면(`vm_busy`) 1초마다 30번까지.
    pub(crate) fn next(&mut self, error: &str) -> Option<std::time::Duration> {
        if error.ends_with("(revision_mismatch)") && self.mismatch < 3 {
            self.mismatch += 1;
            return Some(std::time::Duration::ZERO);
        }
        if error.ends_with("(vm_busy)") && self.busy < 30 {
            self.busy += 1;
            return Some(std::time::Duration::from_secs(1));
        }
        None
    }
}

/// VM 수정 본문: 라벨과 spec은 그대로 두고 spec 필드 `field`만 `value`로 바꾼다.
pub(crate) fn spec_update(vm: &Value, field: &str, value: Value) -> Value {
    let mut spec = vm["spec"].clone();
    spec[field] = value;
    // 라벨이 없으면 응답에 `labels`가 없다.
    let labels = vm.get("labels").cloned().unwrap_or_else(|| json!({}));
    json!({ "labels": labels, "spec": spec })
}

/// `vm nic-qos`의 `KEY=N` 하나(`out`·`in`·`burst`·`dscp`)
fn parse_qos_setting(s: &str) -> Result<(String, String), String> {
    let (k, v) = s
        .split_once('=')
        .ok_or_else(|| format!("invalid {s:?}: use out=MBPS, in=MBPS, burst=KBIT or dscp=N"))?;
    if !NicQosArg::default().set(k, v)? || k.starts_with("qos-") {
        return Err(format!(
            "unknown setting {k:?}: use out=MBPS, in=MBPS, burst=KBIT or dscp=N"
        ));
    }
    Ok((k.to_string(), v.to_string()))
}

/// VM 수정 본문: NIC `index`의 `qos`를 지금 값에 `settings`를 덮어 바꾼다(`clear`면 뺀다). 새 값도 돌려준다.
fn nic_qos_update(
    vm: &Value,
    index: usize,
    settings: &[(String, String)],
    clear: bool,
) -> anyhow::Result<(Value, NicQosArg)> {
    let mut nics = vm["spec"]["nics"].as_array().cloned().unwrap_or_default();
    let count = nics.len();
    let Some(nic) = nics.get_mut(index) else {
        bail!(
            "VM {} has no NIC {index} ({count} NICs, numbered from 0)",
            cell(&vm["name"])
        );
    };
    let mut qos = NicQosArg::default();
    if !clear {
        let now = &nic["qos"];
        qos = NicQosArg {
            out_mbps: now["out_mbps"].as_u64().map(|v| v as u32),
            in_mbps: now["in_mbps"].as_u64().map(|v| v as u32),
            burst_kbit: now["burst_kbit"].as_u64().map(|v| v as u32),
            dscp: now["dscp"].as_u64().map(|v| v as u8),
        };
        for (k, v) in settings {
            qos.set(k, v).map_err(anyhow::Error::msg)?;
        }
    }
    let obj = nic.as_object_mut().context("NIC is not an object")?;
    match qos.value() {
        Some(q) => {
            obj.insert("qos".into(), q);
        }
        None => {
            obj.remove("qos");
        }
    }
    Ok((spec_update(vm, "nics", Value::Array(nics)), qos))
}

/// VM 수정 본문: NIC `index`(0부터)의 보안 그룹만 `groups`로 바꾼다.
fn nic_groups_update(vm: &Value, index: usize, groups: &[String]) -> anyhow::Result<Value> {
    let mut nics = vm["spec"]["nics"].as_array().cloned().unwrap_or_default();
    let count = nics.len();
    let Some(nic) = nics.get_mut(index) else {
        bail!(
            "VM {} has no NIC {index} ({count} NICs, numbered from 0)",
            cell(&vm["name"])
        );
    };
    nic["security_groups"] = json!(groups);
    Ok(spec_update(vm, "nics", Value::Array(nics)))
}

/// `schedule: daily, keep 7, with memory`와 마지막 예약 오류가 있으면 그 줄
fn describe_schedule(vm: &Value) -> String {
    let s = &vm["spec"]["snapshot_schedule"];
    let mut text = if s.is_null() {
        "schedule: off\n".to_string()
    } else {
        let memory = if s["memory"] == true {
            ", with memory"
        } else {
            ""
        };
        let time = match s["time"]["at"].as_str() {
            Some(at) => match s["time"]["days"].as_array() {
                Some(days) if !days.is_empty() => {
                    let days: Vec<String> = days.iter().map(cell).collect();
                    format!(" on {} at {at} UTC", days.join(","))
                }
                _ => format!(" at {at} UTC"),
            },
            None => String::new(),
        };
        format!(
            "schedule: {}{time}, keep {}{memory}\n",
            cell(&s["every"]),
            cell(&s["keep"])
        )
    };
    let e = &vm["status"]["schedule_error"];
    if let Some(message) = e["message"].as_str() {
        text.push_str(&format!("last error: {}: {message}\n", cell(&e["code"])));
    }
    text
}

/// `vm snapshot list`의 열
const SNAPSHOT_HEADERS: &[&str] = &["", "NAME", "CREATED", "MEMORY", "SCHEDULED", "DESCRIPTION"];

/// 스냅샷 목록을 나무 모양의 표 행으로. 첫 칸은 현재 위치 표시(`*`), 형제는 만든 차례(id가 UUIDv7)다.
fn snapshot_rows(items: &[Value], current: Option<&str>) -> Vec<Vec<String>> {
    let mut items: Vec<&Value> = items.iter().collect();
    items.sort_by_key(|s| s["id"].as_str().unwrap_or_default().to_string());
    let mut rows = Vec::new();
    snapshot_subtree(&items, None, "", current, &mut rows);
    rows
}

/// `parent`의 자식들(목록에 없는 부모를 가리키면 뿌리)과 그 아래를 행으로 더한다.
fn snapshot_subtree(
    items: &[&Value],
    parent: Option<&str>,
    prefix: &str,
    current: Option<&str>,
    rows: &mut Vec<Vec<String>>,
) {
    let known = |p: &&str| items.iter().any(|i| i["id"] == *p);
    let children: Vec<&Value> = items
        .iter()
        .copied()
        .filter(|s| s["spec"]["parent"].as_str().filter(known) == parent)
        .collect();
    for (i, s) in children.iter().enumerate() {
        let (branch, next) = match (parent, i + 1 == children.len()) {
            (None, _) => ("", ""),
            (Some(_), true) => ("└─ ", "   "),
            (Some(_), false) => ("├─ ", "│  "),
        };
        let id = s["id"].as_str();
        let created = match s["status"]["created_at"].as_i64() {
            _ if s["status"]["phase"] != "ready" => "pending".to_string(),
            Some(t) => unix_time(t),
            None => "-".to_string(),
        };
        rows.push(vec![
            if id.is_some() && id == current {
                "*"
            } else {
                ""
            }
            .to_string(),
            format!("{prefix}{branch}{}", cell(&s["spec"]["name"])),
            created,
            cell(&s["spec"]["memory"]),
            (s["spec"]["scheduled"] == true).to_string(),
            cell(&s["spec"]["description"]),
        ]);
        snapshot_subtree(items, id, &format!("{prefix}{next}"), current, rows);
    }
}

/// 유닉스 초를 `2026-10-26 09:30 UTC`처럼
pub(crate) fn unix_time(secs: i64) -> String {
    match time::OffsetDateTime::from_unix_timestamp(secs) {
        Ok(t) => format!("{} {:02}:{:02} UTC", t.date(), t.hour(), t.minute()),
        Err(_) => secs.to_string(),
    }
}

/// VM 동작을 요청하고 Task가 끝날 때까지 기다린다.
async fn act(
    client: &Client,
    vm: &str,
    action: &str,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let task = client
        .send(client.request(
            Method::POST,
            // 동작은 이 파일이 정한 값이고 `stop?mode=force`처럼 쿼리를 담으므로 인코딩하지 않는다.
            &format!("/vms/{}/actions/{action}", seg(vm)),
        ))
        .await?;
    client.wait_task(&task).await?;
    let verb = action.split('?').next().unwrap_or(action);
    writeln!(out, "vm {vm}: {verb} done")?;
    Ok(())
}

pub(crate) fn print_list(
    out: &mut (dyn Write + Send),
    json_out: bool,
    list: &Value,
    headers: &[&str],
    row: impl Fn(&Value) -> Vec<String>,
) -> anyhow::Result<()> {
    let items = list["items"].as_array().cloned().unwrap_or_default();
    if json_out {
        print_json(out, &Value::Array(items))?;
    } else {
        let rows: Vec<_> = items.iter().map(row).collect();
        table(out, headers, &rows)?;
    }
    Ok(())
}

/// `node list`의 열
const NODE_HEADERS: &[&str] = &[
    "NAME",
    "ID",
    "ADDRESS",
    "VERSION",
    "UNDERLAY",
    "ONLINE",
    "CPUS",
    "MEMORY",
    "MAINTENANCE",
    "WITNESS",
    "VOTER",
    "ROLES",
    "FENCING",
    "FENCE",
    "SHUTDOWN",
    "CHECKS",
    "TPM",
    "SB",
];

/// `node list`. 투표 멤버인지는 클러스터 멤버십(`GET /cluster`)에 있다. 그것을 읽지 못해도(과반 없음 등) 목록은
/// 보이고 VOTER는 `-`다.
async fn node_list(
    client: &Client,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let list = client.get("/nodes").await?;
    let cluster = if json_out {
        Value::Null
    } else {
        client.get("/cluster").await.unwrap_or(Value::Null)
    };
    // 호스트 신뢰(계획 105)가 켜져 있으면 끝에 `TRUST` 열(판정, 위트니스·모르는 노드는 `-`)
    let trust = if json_out {
        None
    } else {
        crate::host_trust::trust_column(client).await
    };
    let Some(trust) = trust else {
        return print_list(out, json_out, &list, NODE_HEADERS, |n| {
            node_row(n, &cluster)
        });
    };
    let headers: Vec<&str> = NODE_HEADERS.iter().copied().chain(["TRUST"]).collect();
    print_list(out, json_out, &list, &headers, |n| {
        let mut row = node_row(n, &cluster);
        row.push(
            n["id"]
                .as_str()
                .and_then(|id| trust.get(id))
                .cloned()
                .unwrap_or_else(|| "-".into()),
        );
        row
    })
}

/// `node list`의 한 행. `cluster`는 `GET /cluster`의 답이다(투표 멤버인지).
fn node_row(n: &Value, cluster: &Value) -> Vec<String> {
    vec![
        cell(&n["name"]),
        cell(&n["id"]),
        cell(&n["spec"]["address"]),
        // 옛 버전 노드는 기록하지 않는다.
        cell(&n["status"]["version"]),
        // VXLAN 패킷을 주고받는 주소. 위트니스와 옛 서버는 없다.
        cell(&n["status"]["underlay"]),
        cell(&n["status"]["online"]),
        cell(&n["status"]["cpus"]),
        bytes(&n["status"]["memory_mib"].as_u64().map(|m| m << 20).into()),
        cell(&n["spec"]["maintenance"]),
        // 옛 서버는 보내지 않는다 — 일반 노드다.
        (n["spec"]["witness"] == true).to_string(),
        // 멤버십에 없으면(빠지는 중) `-`다.
        cluster["members"]
            .as_array()
            .and_then(|m| m.iter().find(|m| m["id"] == n["id"]))
            .map_or_else(|| "-".into(), |m| (m["voter"] == true).to_string()),
        node_roles_cell(&n["spec"]),
        // 펜싱이 꺼진 노드(옛 서버도)는 `ha`가 없다.
        cell(&n["status"]["ha"]["fencing"]),
        node_fence_cell(&n["status"]),
        node_shutdown_cell(&n["status"]),
        node_checks_cell(&n["status"]),
        // 계획 59 전 노드와 위트니스는 펌웨어 능력을 알리지 않는다.
        caps_cell(n, "tpm"),
        caps_cell(n, "secure_boot"),
    ]
}

/// 전원 끄기 강제 차단의 이웃 확인: 확인한 적이 없으면(강제 차단 없음, 옛 서버) `-`, 모든 방법이 전원을 읽지 못했으면
/// `unreachable`, 아니면 `ok`다.
fn node_fence_cell(status: &Value) -> String {
    let check = &status["fence_check"];
    if check.is_null() {
        "-".into()
    } else if check["error"].is_null() {
        "ok".into()
    } else {
        "unreachable".into()
    }
}

/// 호스트 종료 표시. 오프라인인 `freeze`는 얼린 노드(`frozen`, `node unfreeze`로 푼다)이고, 표시가 없으면 `-`다.
fn node_shutdown_cell(status: &Value) -> String {
    let action = &status["shutdown"]["action"];
    match action.as_str() {
        Some("freeze") if status["online"] != true => "frozen".into(),
        Some(_) => cell(action),
        None => "-".into(),
    }
}

/// 노드의 역할(쉼표로). `roles`가 없으면 기본(위트니스가 아니면 `api`)이고, 없으면 `-`다.
fn node_roles_cell(spec: &Value) -> String {
    let roles: Vec<String> = match spec["roles"].as_array() {
        Some(roles) => roles.iter().map(cell).collect(),
        None if spec["witness"] == true => Vec::new(),
        None => vec!["api".into()],
    };
    if roles.is_empty() {
        "-".into()
    } else {
        roles.join(",")
    }
}

/// `network list`의 열
const NETWORK_HEADERS: &[&str] = &[
    "NAME", "ZONE", "TYPE", "BRIDGE", "VLAN/VNI", "MTU", "SUBNETS",
];

/// VXLAN 네트워크의 기본 MTU(서버의 `DEFAULT_VXLAN_MTU`)
const DEFAULT_VXLAN_MTU: u64 = 1450;

/// `network list`의 한 행. 영역은 `zones`(뒷받침 열쇠 → 영역 이름, 계획 107)에서 찾는다. VXLAN 네트워크의 브리지는 opld가
/// 만드는 `oplv<vni>`다.
fn network_row(n: &Value, zones: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    let spec = &n["spec"];
    let subnets: Vec<String> = spec["subnets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| cell(&s["cidr"]))
        .collect();
    let subnets = if subnets.is_empty() {
        "-".to_string()
    } else {
        subnets.join(",")
    };
    let zone = crate::zone::zone_of(n, zones);
    if spec["sdn"].is_object() {
        // 공급자 네트워크(계획 66): VLAN/VNI 칸에 `physnet[:vlan]`
        let provider = &spec["sdn"]["provider"];
        let (kind, vlan, mtu) = if provider.is_object() {
            let at = match provider["vlan"].as_u64() {
                Some(v) => format!("{}:{v}", cell(&provider["physnet"])),
                None => cell(&provider["physnet"]),
            };
            ("provider", at, 1500)
        } else {
            ("sdn", "-".to_string(), 1442)
        };
        return vec![
            cell(&n["name"]),
            zone,
            kind.into(),
            "br-int".into(),
            vlan,
            spec["mtu"].as_u64().unwrap_or(mtu).to_string(),
            subnets,
        ];
    }
    let mut row = match spec["vxlan"]["vni"].as_u64() {
        Some(vni) => vec![
            cell(&n["name"]),
            zone,
            "vxlan".into(),
            format!("oplv{vni}"),
            vni.to_string(),
            spec["mtu"]
                .as_u64()
                .unwrap_or(DEFAULT_VXLAN_MTU)
                .to_string(),
        ],
        None => vec![
            cell(&n["name"]),
            zone,
            "bridge".into(),
            cell(&spec["bridge"]),
            cell(&spec["vlan"]),
            "-".into(),
        ],
    };
    row.push(subnets);
    row
}

/// `cluster status`의 표와 경고
fn print_cluster_status(out: &mut (dyn Write + Send), view: &Value) -> anyhow::Result<()> {
    writeln!(out, "cluster: {}", cell(&view["name"]))?;
    writeln!(out, "CA fingerprint: {}", cell(&view["ca_fingerprint"]))?;
    let leader = &view["leader"];
    let members = view["members"].as_array().cloned().unwrap_or_default();
    let rows: Vec<Vec<String>> = members
        .iter()
        .map(|m| {
            vec![
                cell(&m["name"]),
                cell(&m["id"]),
                cell(&m["address"]),
                // 옛 서버는 `role`을 보내지 않는다(투표 멤버가 아니면 learner).
                m["role"]
                    .as_str()
                    .unwrap_or(if m["voter"] == true {
                        "voter"
                    } else {
                        "learner"
                    })
                    .into(),
                cell(&m["online"]),
                (&m["id"] == leader).to_string(),
                (m["witness"] == true).to_string(),
                cell(&m["fencing"]),
            ]
        })
        .collect();
    table(
        out,
        &[
            "NAME", "ID", "ADDRESS", "ROLE", "ONLINE", "LEADER", "WITNESS", "FENCING",
        ],
        &rows,
    )?;
    let voters: Vec<&Value> = members.iter().filter(|m| m["voter"] == true).collect();
    if voters.len() == 2 {
        writeln!(
            out,
            "warning: a two-node cluster stops accepting changes when either node fails; add a third node"
        )?;
    } else if voters.len() >= 3 && voters.iter().filter(|m| m["witness"] != true).count() < 2 {
        // 위트니스는 VM을 돌리지 않으므로 VM을 옮겨 받을 일반 노드가 둘 이상이어야 한다.
        writeln!(out, "warning: HA needs at least two non-witness nodes")?;
    }
    // 버전을 모르는 멤버(옛 버전 노드, 합류 중)는 세지 않는다.
    let mut versions: Vec<&str> = members
        .iter()
        .filter_map(|m| m["version"].as_str())
        .collect();
    versions.sort_by(|a, b| orbivisor_types::version::compare(a, b));
    versions.dedup_by(|a, b| orbivisor_types::version::compare(a, b).is_eq());
    if versions.len() > 1 {
        writeln!(
            out,
            "warning: nodes run different Orbivisor versions ({}); finish the upgrade on every node",
            versions.join(", ")
        )?;
    }
    Ok(())
}

/// 목록 응답의 항목들
pub(crate) fn items(list: &Value) -> Vec<Value> {
    list["items"].as_array().cloned().unwrap_or_default()
}

/// `pool list`의 열
const POOL_HEADERS: &[&str] = &["NAME", "KIND", "LOCATION", "NODES", "READY"];

/// `pool list`의 한 행. READY는 이 풀을 쓸 수 있는 노드(없는 노드 포함) 가운데 온라인이고 준비된
/// 노드 수다.
fn pool_row(pool: &Value, nodes: &[Value]) -> Vec<String> {
    let listed = pool["spec"]["nodes"].as_array().map_or(0, Vec::len);
    let usable = pool_nodes(pool, nodes);
    let ready = usable
        .iter()
        .filter(|n| n.is_ok_and(|n| node_online(n) && pool_state(pool, n)["ready"] == true))
        .count();
    vec![
        cell(&pool["name"]),
        cell(&pool["spec"]["backend"]["kind"]),
        pool_location(pool),
        if listed == 0 {
            "all".into()
        } else {
            listed.to_string()
        },
        format!("{ready}/{}", usable.len()),
    ]
}

/// 디렉터리 풀은 경로, NFS 풀은 `server:/export`(IPv6는 `[addr]:/export`), LVM-thin 풀은
/// `vg/thinpool`, ZFS 풀은 데이터셋, RBD 풀은 `pool[/namespace]`, 공유 LVM 풀은 `vg`(iSCSI면
/// `vg @ portal target`, NVMe면 `vg @ portal… nqn`)
fn pool_location(pool: &Value) -> String {
    let b = &pool["spec"]["backend"];
    if b["kind"] == "lvm-shared" {
        let iscsi = &b["iscsi"];
        if iscsi.is_object() {
            return format!(
                "{} @ {} {}",
                cell(&b["vg"]),
                cell(&iscsi["portal"]),
                cell(&iscsi["target"])
            );
        }
        if let Some(portals) = b["nvme"]["portals"].as_array() {
            let portals: Vec<String> = portals.iter().map(cell).collect();
            return format!(
                "{} @ {} {}",
                cell(&b["vg"]),
                portals.join(","),
                cell(&b["nvme"]["nqn"])
            );
        }
        return cell(&b["vg"]);
    }
    if b["kind"] == "rbd" {
        return match b["namespace"].as_str() {
            Some(namespace) => format!("{}/{namespace}", cell(&b["pool"])),
            None => cell(&b["pool"]),
        };
    }
    if b["kind"] == "cephfs" {
        return format!("{}:{}", cell(&b["fs"]), b["path"].as_str().unwrap_or("/"));
    }
    if let Some(vg) = b["vg"].as_str() {
        return format!("{vg}/{}", cell(&b["thinpool"]));
    }
    if let Some(dataset) = b["dataset"].as_str() {
        return dataset.into();
    }
    match b["server"].as_str() {
        Some(server) if server.contains(':') => format!("[{server}]:{}", cell(&b["export"])),
        Some(server) => format!("{server}:{}", cell(&b["export"])),
        None => cell(&b["path"]),
    }
}

/// 풀을 쓸 수 있는 노드. 노드 목록이 비었으면 위트니스가 아닌 모든 노드이고, 아니면 목록의 노드를
/// 그 순서대로 본다. 목록에 있지만 없는 노드는 그 id(`Err`)다.
fn pool_nodes<'a>(pool: &'a Value, nodes: &'a [Value]) -> Vec<Result<&'a Value, &'a Value>> {
    match pool["spec"]["nodes"].as_array() {
        Some(listed) if !listed.is_empty() => listed
            .iter()
            .map(|id| nodes.iter().find(|n| n["id"] == *id).ok_or(id))
            .collect(),
        _ => nodes
            .iter()
            .filter(|n| n["spec"]["witness"] != true)
            .map(Ok)
            .collect(),
    }
}

fn node_online(node: &Value) -> bool {
    node["status"]["online"] == true
}

/// 노드가 알린 풀 상태. 알리지 않았거나 같은 이름의 다른 풀(`pool_id`가 다름)의 상태면 `null`이다.
fn pool_state<'a>(pool: &Value, node: &'a Value) -> &'a Value {
    let name = pool["name"].as_str().unwrap_or_default();
    let state = &node["status"]["pools"][name];
    if state["pool_id"] == pool["id"] {
        state
    } else {
        &Value::Null
    }
}

/// `pool get`의 머리 줄들
fn describe_pool(pool: &Value) -> String {
    let b = &pool["spec"]["backend"];
    let mut text = format!(
        "pool: {}\nkind: {}\nlocation: {}\n",
        cell(&pool["name"]),
        cell(&b["kind"]),
        pool_location(pool)
    );
    if let Some(options) = b["options"].as_str() {
        text.push_str(&format!("options: {options}\n"));
    }
    // RBD 풀의 Ceph 사용자·conf(생략하면 Ceph 기본이라 적지 않는다)
    for key in ["user", "conf"] {
        if let Some(value) = b[key].as_str() {
            text.push_str(&format!("{key}: {value}\n"));
        }
    }
    // iSCSI 추가 포털·CHAP 사용자(계획 91 — 비밀은 서버가 보내지 않는다)
    if let Some(portals) = b["iscsi"]["portals"].as_array() {
        let list: Vec<String> = portals.iter().map(cell).collect();
        text.push_str(&format!("extra portals: {}\n", list.join(", ")));
    }
    let chap = &b["iscsi"]["chap"];
    if chap.is_object() {
        let mutual = &chap["mutual"];
        if mutual.is_object() {
            text.push_str(&format!(
                "chap: {} (mutual: {})\n",
                cell(&chap["user"]),
                cell(&mutual["user"])
            ));
        } else {
            text.push_str(&format!("chap: {}\n", cell(&chap["user"])));
        }
    }
    text.push_str(&format!("shared: {}\n", cell(&pool["spec"]["shared"])));
    // 백업 풀만 적는다(옛 서버와 끈 풀은 보내지 않는다).
    if pool["spec"]["backups"] == true {
        text.push_str("backups: true\n");
    }
    text
}

/// `pool get`의 노드별 상태 열
const POOL_NODE_HEADERS: &[&str] = &["NODE", "READY", "SIZE", "AVAILABLE", "ERROR"];

/// 풀을 쓸 수 있는 노드마다 상태·용량·오류. 용량은 온라인이고 준비된 노드만 보인다.
fn pool_node_rows(pool: &Value, nodes: &[Value]) -> Vec<Vec<String>> {
    pool_nodes(pool, nodes)
        .into_iter()
        .map(|n| {
            let n = match n {
                Ok(n) => n,
                Err(id) => {
                    return vec![
                        cell(id),
                        "false".into(),
                        "-".into(),
                        "-".into(),
                        "node not found".into(),
                    ];
                }
            };
            let state = pool_state(pool, n);
            let online = node_online(n);
            let ready = online && state["ready"] == true;
            let size = |v: &Value| if ready { bytes(v) } else { "-".into() };
            let error = if !online {
                "node offline".into()
            } else if state.is_null() {
                "no status reported yet".into()
            } else {
                cell(&state["error"])
            };
            vec![
                cell(&n["name"]),
                ready.to_string(),
                size(&state["total_bytes"]),
                size(&state["available_bytes"]),
                error,
            ]
        })
        .collect()
}

/// iSCSI 풀의 `pool get` 노드별 열(이니시에이터 이름·세션 수 — 계획 91)
const POOL_ISCSI_NODE_HEADERS: &[&str] = &[
    "NODE",
    "READY",
    "SIZE",
    "AVAILABLE",
    "INITIATOR",
    "SESSIONS",
    "ERROR",
];

/// [`pool_node_rows`]에 노드가 알린 이니시에이터 이름과 그 타깃의 세션 수를 더한다(모르면 `-`). 추가 포털이 있으면 세션 수를
/// `세션/포털 수`로 보인다(노드는 포털 하나라도 붙으면 준비됨이라 빠진 경로는 이것만 보인다).
fn pool_iscsi_node_rows(pool: &Value, nodes: &[Value]) -> Vec<Vec<String>> {
    let extra = pool["spec"]["backend"]["iscsi"]["portals"]
        .as_array()
        .map_or(0, Vec::len);
    pool_node_rows(pool, nodes)
        .into_iter()
        .zip(pool_nodes(pool, nodes))
        .map(|(mut row, n)| {
            let iscsi = n.map_or(&Value::Null, |n| &pool_state(pool, n)["iscsi"]);
            let sessions = cell(&iscsi["sessions"]);
            row.insert(
                4,
                if extra > 0 && iscsi["sessions"].is_u64() {
                    format!("{sessions}/{}", extra + 1)
                } else {
                    sessions
                },
            );
            row.insert(4, cell(&iscsi["initiator"]));
            row
        })
        .collect()
}

/// NVMe/TCP 풀의 `pool get` 노드별 열(호스트 NQN·포털마다의 연결 — 계획 181)
const POOL_NVME_NODE_HEADERS: &[&str] = &[
    "NODE",
    "READY",
    "SIZE",
    "AVAILABLE",
    "HOST NQN",
    "PATHS",
    "ERROR",
];

/// [`pool_node_rows`]에 노드의 호스트 NQN과 포털마다의 상태(`10.0.0.5 live, 10.0.1.5 down`)를 더한다(모르면 `-`).
fn pool_nvme_node_rows(pool: &Value, nodes: &[Value]) -> Vec<Vec<String>> {
    pool_node_rows(pool, nodes)
        .into_iter()
        .zip(pool_nodes(pool, nodes))
        .map(|(mut row, n)| {
            let nvme = n.map_or(&Value::Null, |n| &pool_state(pool, n)["nvme"]);
            let paths: Vec<String> = nvme["paths"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| format!("{} {}", cell(&p["portal"]), cell(&p["state"])))
                .collect();
            let paths = if paths.is_empty() {
                "-".into()
            } else {
                paths.join(", ")
            };
            row.insert(4, paths);
            row.insert(4, cell(&nvme["host_nqn"]));
            row
        })
        .collect()
}

/// `pool get`의 공유 VG 열(계획 91-4 — 공유 LVM 풀만)
const SHARED_VG_HEADERS: &[&str] = &["NODE", "VG UUID", "LOCK", "HOST_ID"];

/// 공유 LVM 풀이면 노드마다 알린 VG UUID·잠금 종류·lvmlockd host_id 표와, 같은 sanlock VG에 같은 host_id를 알린 노드가 있으면
/// 경고 줄(계획 91-4 §9.6). VG를 알린 노드가 없거나 다른 풀이면 아무것도 쓰지 않는다.
fn write_shared_vg(out: &mut dyn Write, pool: &Value, nodes: &[Value]) -> anyhow::Result<()> {
    if pool["spec"]["backend"]["kind"] != "lvm-shared" {
        return Ok(());
    }
    let mut rows = Vec::new();
    let mut by_host: std::collections::BTreeMap<(String, u64), Vec<String>> = Default::default();
    for n in pool_nodes(pool, nodes).into_iter().flatten() {
        let vg = &pool_state(pool, n)["shared_vg"];
        if !vg.is_object() {
            continue;
        }
        if let (Some(id), "sanlock") = (
            vg["host_id"].as_u64(),
            vg["lock_type"].as_str().unwrap_or(""),
        ) {
            by_host
                .entry((cell(&vg["uuid"]), id))
                .or_default()
                .push(cell(&n["name"]));
        }
        rows.push(vec![
            cell(&n["name"]),
            cell(&vg["uuid"]),
            cell(&vg["lock_type"]),
            vg["host_id"].as_u64().map_or("-".into(), |h| h.to_string()),
        ]);
    }
    if rows.is_empty() {
        return Ok(());
    }
    writeln!(out)?;
    table(out, SHARED_VG_HEADERS, &rows)?;
    for ((_, id), names) in by_host.into_iter().filter(|(_, n)| n.len() > 1) {
        writeln!(
            out,
            "warning: host_id {id} is used by {}; give every host that sees the volume group its own host_id",
            names.join(", ")
        )?;
    }
    Ok(())
}

/// 토큰 문자열 `opl_<id>_<secret>`의 id
fn token_id(token: &str) -> Option<uuid::Uuid> {
    let rest = token.strip_prefix("opl_")?;
    uuid::Uuid::try_parse(rest.split_once('_')?.0).ok()
}

/// `--server`가 HTTPS인가. 스킴은 대소문자를 가리지 않으므로 URL로 해석해 확인한다.
fn is_https(server: &str) -> bool {
    reqwest::Url::parse(server).is_ok_and(|u| u.scheme() == "https")
}

/// 로그인이 서버 인증서를 OS 신뢰 저장소로 확인하는지: `--system-ca`이거나, 지문 없이 다시 로그인하는 같은
/// 서버에 지난번 그렇게 로그인했다(`saved`). `--ca-fingerprint`를 주면 클러스터 CA로 돌아간다.
fn login_system_ca(args: &LoginArgs, saved: bool) -> bool {
    args.system_ca || (saved && args.ca_fingerprint.is_none())
}

/// HTTPS 서버의 클러스터 CA. 처음이면 받아서 `--ca-fingerprint`와 맞는지 확인한다. 같은 서버에
/// 다시 로그인하면 저장한 CA를 그대로 쓴다. HTTP 서버면 없다.
async fn server_ca(
    server: &str,
    args: &LoginArgs,
    saved: Option<String>,
) -> anyhow::Result<Option<String>> {
    if !is_https(server) {
        return Ok(None);
    }
    if args.ca_fingerprint.is_none()
        && let Some(saved) = saved
    {
        return Ok(Some(saved));
    }
    let pem = fetch_ca(server).await?;
    let actual = fingerprint(&pem)?;
    match &args.ca_fingerprint {
        Some(expected) if expected.eq_ignore_ascii_case(&actual) => Ok(Some(pem)),
        Some(expected) => bail!(
            "the server's cluster CA does not match: expected {expected}, got {actual}; if the cluster \
             replaced its CA, check the new fingerprint with an administrator"
        ),
        None => bail!(
            "the server's cluster CA fingerprint is {actual}; check it (from `orbivisorctl cluster init` \
             or `orbivisorctl cluster status` on a node you trust) and log in again with --ca-fingerprint {actual}"
        ),
    }
}

/// 이 CLI의 login이 만든 토큰(이름 `oplctl-…`)이면 지운다. 토큰 자신으로 읽고 지운다(실패는 무시).
/// 지웠으면 `Some(true)`, 다른 토큰(웹 UI에서 만든 것)이라 두었으면 `Some(false)`, 목록을 읽지 못했거나
/// 목록에 없으면(이미 지워짐) `None`.
async fn remove_login_token(client: &Client, id: uuid::Uuid) -> Option<bool> {
    let tokens = client.get("/tokens").await.ok()?;
    let token = tokens["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| t["id"].as_str() == Some(id.to_string().as_str()))?;
    let made_by_login = token["name"]
        .as_str()
        .is_some_and(|n| n.starts_with(LOGIN_TOKEN_PREFIX));
    if made_by_login {
        let _ = client.delete(&format!("/tokens/{id}")).await;
    }
    Some(made_by_login)
}

/// 웹 UI에서 만든 API 토큰으로 로그인한다: 그 토큰으로 `GET /auth/whoami`를 불러 확인하고 사용자 이름을
/// 얻는다. 토큰과 사용자 이름을 돌려준다.
async fn token_login(
    server: &str,
    file: &PathBuf,
    ca_pem: Option<String>,
) -> anyhow::Result<(String, String)> {
    let token = read_secret_file(file)?.trim().to_string();
    if token.is_empty() {
        bail!("the token file is empty");
    }
    let client = Client::new(server, Some(token.clone()), ca_pem)?;
    let me = client
        .get("/auth/whoami")
        .await
        .context("the API token was not accepted")?;
    let name = me["name"]
        .as_str()
        .context("server did not return the user")?
        .to_string();
    Ok((token, name))
}

/// OIDC 영역은 브라우저로만 로그인하므로 비밀번호를 묻기 전에 거절한다. 로그인 화면의
/// 영역 목록(`GET /auth/realms`)을 읽지 못하면 그냥 지나간다(서버가 로그인에서 판단한다).
async fn oidc_login_refused(anon: &Client, server: &str, realm: &str) -> anyhow::Result<()> {
    let resp = anon
        .http
        .get(anon.url("/auth/realms"))
        .send()
        .await
        .with_context(|| format!("cannot reach {server}"))?;
    let list: Value = if resp.status().is_success() {
        resp.json().await.unwrap_or_default()
    } else {
        Value::Null
    };
    let oidc = list
        .as_array()
        .into_iter()
        .flatten()
        .any(|r| r["name"] == realm && (r["kind"] == "oidc" || r["kind"] == "saml"));
    if oidc {
        bail!(
            "sign in to {realm} in the web UI, create an API token there and run `orbivisorctl login --token-file`"
        );
    }
    Ok(())
}

/// `login`이 만드는 API 토큰 이름의 앞부분. 비교되는 문자열 — 바꾸지 않는다(`logout`이 옛 CLI가 만든 토큰도 알아보고 지운다).
const LOGIN_TOKEN_PREFIX: &str = "oplctl-";

/// 세션으로 로그인해 이 CLI가 쓸 API 토큰을 만든다. 세션은 바로 닫는다. 토큰과 서버가 정한
/// 사용자 이름(영역 사용자는 `<사용자>@<영역>`)을 돌려준다.
async fn login(
    server: &str,
    args: &LoginArgs,
    ca_pem: Option<String>,
    ask: crate::two_factor::Ask<'_>,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<(String, String)> {
    let anon = Client::new(server, None, ca_pem)?;
    if args.realm != orbivisor_types::realm::LOCAL_REALM {
        oidc_login_refused(&anon, server, &args.realm).await?;
    }
    let password = read_password(args.password_file.as_ref(), "Password: ")?;
    let mut body = json!({ "username": args.user, "password": password });
    if args.realm != orbivisor_types::realm::LOCAL_REALM {
        body["realm"] = json!(args.realm);
    }
    let resp = anon
        .http
        .post(anon.url("/auth/login"))
        .json(&body)
        .send()
        .await
        .with_context(|| format!("cannot reach {server}"))?;
    if !resp.status().is_success() {
        let body: Value = resp.json().await.unwrap_or_default();
        bail!("login failed: {}", cell(&body["message"]));
    }
    let cookie = resp
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .context("server did not return a session")?
        .to_string();
    let user: Value = resp.json().await.unwrap_or_default();
    // 2단계 인증: 쿠키는 대기 세션이고, 둘째 단계를 마치면 같은 쿠키가 정식 세션이 된다.
    if user["second_factor"].is_object() {
        second_step(
            &anon,
            &cookie,
            &user["second_factor"],
            args.code.as_deref(),
            ask,
            err,
        )
        .await?;
    }
    let user = user["name"].as_str().unwrap_or(&args.user).to_string();
    let name = format!(
        "{LOGIN_TOKEN_PREFIX}{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let with_cookie = |r: reqwest::RequestBuilder| r.header(reqwest::header::COOKIE, &cookie);
    let created = anon
        .send(with_cookie(anon.request(Method::POST, "/tokens")).json(&json!({ "name": name })))
        .await?;
    let _ = anon
        .send(with_cookie(anon.request(Method::POST, "/auth/logout")))
        .await;
    let token = created["secret"]
        .as_str()
        .map(str::to_string)
        .context("server did not return a token")?;
    Ok((token, user))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn failover_lines_say_why_a_standby_does_not_take_over() {
        assert_eq!(
            failover_lines(&json!({ "role": "off" })),
            ["role: off (not a two-node cluster)"]
        );
        let lines = failover_lines(&json!({
            "role": "standby", "peer": "n1", "peer_reachable": false, "unreachable_secs": 75,
            "takeover_after_secs": 60, "problem": "no_fencing", "can_promote": true
        }));
        assert_eq!(
            lines,
            [
                "role: standby (takes over when the primary stops answering)",
                "peer: n1 (does not answer for 75s)",
                "takes over after: 60s without an answer",
                "problem: n1 has no power fencing; set it with `orbivisorctl node fence set n1 -f FILE`",
                "once n1 is off: orbivisorctl cluster promote --confirm n1",
            ]
        );
        let primary = failover_lines(&json!({
            "role": "primary", "peer": "n2", "peer_reachable": true, "takeover_after_secs": 60
        }));
        assert_eq!(
            primary,
            ["role: primary (the only voter)", "peer: n2 (answers)"]
        );
    }

    #[tokio::test]
    async fn restore_confirm_posts() {
        let (client, seen) = crate::fake_api::fake_api(|_, _| (204, Value::Null)).await;
        let mut out = Vec::new();
        cluster(&client, ClusterCmd::RestoreConfirm, Output::Table, &mut out)
            .await
            .unwrap();
        let seen = seen.lock().unwrap();
        let last = seen.last().unwrap();
        assert_eq!(last.method(), "POST");
        assert_eq!(last.path(), "/api/v1/cluster/restore-confirm");
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("restore confirmed")
        );
    }

    #[test]
    fn token_expiry_forms() {
        let now = 1_000;
        assert_eq!(
            token_expiry("30d", now),
            Ok(("expires_at", json!(1_000 + 30 * 86_400)))
        );
        assert_eq!(
            token_expiry("1y", now),
            Ok(("expires_at", json!(1_000 + 365 * 86_400)))
        );
        assert_eq!(token_expiry("never", now), Ok(("no_expiry", json!(true))));
        assert_eq!(
            token_expiry("2027-01-01T00:00:00Z", now),
            Ok(("expires_at", json!(1_798_761_600u64)))
        );
        for bad in ["0d", "d", "soon", "-3d"] {
            assert!(token_expiry(bad, now).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_sizes() {
        assert_eq!(parse_size("1024"), Ok(1024));
        assert_eq!(parse_size("512M"), Ok(512 << 20));
        assert_eq!(parse_size("10g"), Ok(10 << 30));
        assert!(parse_size("ten").is_err());
        assert!(parse_size("99999999999T").is_err());
    }

    /// 노드를 뺀 뒤의 경고는 200의 `warnings`에만 있다(204는 null).
    #[test]
    fn node_removal_warnings() {
        assert!(removal_warnings(&Value::Null).is_empty());
        assert_eq!(
            removal_warnings(&json!({ "warnings": ["ceph mon remove node3"] })),
            ["ceph mon remove node3"]
        );
    }

    #[test]
    fn extracts_token_id() {
        let id = uuid::Uuid::now_v7();
        assert_eq!(token_id(&format!("opl_{}_abc", id.simple())), Some(id));
        assert_eq!(token_id("garbage"), None);
    }

    #[test]
    fn https_scheme_is_case_insensitive() {
        assert!(is_https("https://host:8443"));
        assert!(is_https("HTTPS://host"));
        assert!(!is_https("http://host"));
        assert!(!is_https("HTTP://host"));
    }

    /// `ceph` 명령의 인자. `pool create --size`는 clap이 1~3만 받는다(서버까지 가지 않는다).
    #[test]
    fn parses_ceph_commands() {
        use crate::ceph::{CephClientCmd, CephPoolCmd, OsdCmd};
        let ceph = |argv: &[&str]| {
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Ceph { cmd } => cmd,
                _ => panic!("{argv:?} is not a ceph command"),
            })
        };
        match ceph(&[
            "oplctl", "ceph", "osd", "add", "node2", "/dev/sdb", "--wipe", "--yes",
        ]) {
            Ok(CephCmd::Osd {
                cmd: OsdCmd::Add(a),
            }) => {
                assert_eq!((a.node.as_str(), a.device.as_str()), ("node2", "/dev/sdb"));
                assert!(a.wipe && a.yes && !a.no_wait);
            }
            _ => panic!("not osd add"),
        }
        match ceph(&[
            "oplctl",
            "ceph",
            "init",
            "node1",
            "--public-network",
            "10.0.0.0/24",
            "--no-wait",
        ]) {
            Ok(CephCmd::Init {
                node,
                public_network,
                cluster_network,
                no_wait,
            }) => {
                assert_eq!(node, "node1");
                assert_eq!(public_network.as_deref(), Some("10.0.0.0/24"));
                assert_eq!(cluster_network, None);
                assert!(no_wait);
            }
            _ => panic!("not init"),
        }
        let pool = |size: &str| ceph(&["oplctl", "ceph", "pool", "create", "vms", "--size", size]);
        for size in ["1", "2", "3"] {
            match pool(size) {
                Ok(CephCmd::Pool {
                    cmd: CephPoolCmd::Create { size: Some(n), .. },
                }) => assert_eq!(n.to_string(), size),
                _ => panic!("size {size}"),
            }
        }
        for size in ["0", "4", "x"] {
            assert!(pool(size).is_err(), "{size}");
        }
        // client install은 노드나 --all 하나다.
        assert!(ceph(&["oplctl", "ceph", "client", "install"]).is_err());
        assert!(ceph(&["oplctl", "ceph", "client", "install", "n1", "--all"]).is_err());
        match ceph(&["oplctl", "ceph", "client", "install", "n1", "n2"]) {
            Ok(CephCmd::Client {
                cmd: CephClientCmd::Install { nodes, all, .. },
            }) => assert!(nodes == ["n1", "n2"] && !all),
            _ => panic!("not client install"),
        }
        assert!(ceph(&["oplctl", "ceph", "client", "install", "--all"]).is_ok());
        assert!(ceph(&["oplctl", "ceph", "status"]).is_ok());
        assert!(ceph(&["oplctl", "ceph", "osd", "list"]).is_ok());
        assert!(ceph(&["oplctl", "ceph", "mon", "add", "node2"]).is_ok());
        assert!(ceph(&["oplctl", "ceph", "mgr", "add", "node2", "--no-wait"]).is_ok());
        assert!(matches!(
            Cli::try_parse_from(["oplctl", "node", "disks", "node1"]).map(|c| c.cmd),
            Ok(Cmd::Node {
                cmd: NodeCmd::Disks { .. }
            })
        ));
    }

    #[test]
    fn parses_snapshot_and_resize_commands() {
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "snapshot",
            "create",
            "web",
            "before",
            "--no-memory",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Snapshot { cmd: SnapshotCmd::Create { vm, name, description: None, no_memory: true } } }
                if vm == "web" && name == "before"
        ));
        let cli =
            Cli::try_parse_from(["oplctl", "vm", "delete", "web", "--with-snapshots"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Delete {
                    with_snapshots: true,
                    ..
                }
            }
        ));
        let cli =
            Cli::try_parse_from(["oplctl", "volume", "resize", "root", "--size", "20G"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Volume { cmd: VolumeCmd::Resize { size, .. } } if size == 20 << 30
        ));
        assert!(Cli::try_parse_from(["oplctl", "volume", "resize", "root"]).is_err());
        let cli = Cli::try_parse_from(["oplctl", "volume", "reclaim", "root"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Volume { cmd: VolumeCmd::Reclaim { ref volume, no_wait: false } } if volume == "root"
        ));
    }

    #[test]
    fn default_machine_follows_node_arch() {
        let node = |arch: Value| json!({ "status": { "arch": arch } });
        let (x86, arm, unknown) = (
            node(json!("x86_64")),
            node(json!("aarch64")),
            node(Value::Null),
        );
        // 지정 노드의 arch가 먼저다.
        let all = [x86.clone(), arm.clone()];
        assert_eq!(default_machine(Some(&arm), &all).unwrap(), Machine::Virt);
        assert_eq!(default_machine(Some(&x86), &all).unwrap(), Machine::Q35);
        // 지정 노드의 arch를 모르거나 지정하지 않았으면 arch를 아는 노드가 모두 같을 때 그것이다.
        let same = [arm.clone(), arm.clone(), unknown.clone()];
        assert_eq!(
            default_machine(Some(&unknown), &same).unwrap(),
            Machine::Virt
        );
        assert_eq!(default_machine(None, &same).unwrap(), Machine::Virt);
        assert_eq!(
            default_machine(None, std::slice::from_ref(&x86)).unwrap(),
            Machine::Q35
        );
        // 섞였거나 아는 노드가 없으면 --machine을 달라고 한다.
        for nodes in [&all[..], &[unknown.clone()][..], &[][..]] {
            let err = default_machine(None, nodes).unwrap_err().to_string();
            assert!(err.contains("--machine"), "{err}");
        }
        assert!(default_machine(Some(&unknown), &all).is_err());
    }

    #[test]
    fn parses_clone_and_schedule_commands() {
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "clone",
            "web",
            "copy",
            "--snapshot",
            "base",
            "--pool",
            "fast",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Clone { vm, name, snapshot: Some(s), pool: Some(p), linked: false, full: false, .. } }
                if vm == "web" && name == "copy" && s == "base" && p == "fast"
        ));
        let cli =
            Cli::try_parse_from(["oplctl", "vm", "clone", "tmpl", "web-1", "--linked"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Clone {
                    linked: true,
                    full: false,
                    ..
                }
            }
        ));
        assert!(
            Cli::try_parse_from(["oplctl", "vm", "clone", "t", "w", "--linked", "--full"]).is_err()
        );
        // 여러 대(계획 162)
        let clone = |args: &[&str]| {
            Cli::try_parse_from(["oplctl", "vm", "clone", "web"].iter().chain(args))
        };
        assert!(clone(&["w-{n}", "--count", "3", "--first", "4", "--pad", "2"]).is_ok());
        assert!(clone(&["w-{n}", "--count", "101"]).is_err());
        assert!(clone(&["w-{n}", "--first", "4"]).is_err());
        assert!(clone(&["w-{n}", "--count", "2", "--ip", "10.0.0.5"]).is_err());
        // SDN 주소(계획 65): NIC 순번별
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "clone",
            "t",
            "w",
            "--ip",
            "nic1=10.0.0.5",
            "--ip",
            "nic0=10.0.0.6",
        ])
        .unwrap();
        let Cmd::Vm {
            cmd: VmCmd::Clone { ips, .. },
        } = cli.cmd
        else {
            unreachable!()
        };
        assert_eq!(
            crate::sdn::ips_by_index(&ips),
            json!([["10.0.0.6"], ["10.0.0.5"]])
        );
        // 체크섬 방법은 하나만
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "volume",
                "download",
                "v",
                "--pool",
                "p",
                "--url",
                "http://h/x",
                "--sha256",
                "a",
                "--checksum-url",
                "http://h/SUMS",
            ])
            .is_err()
        );
        let cli = Cli::try_parse_from([
            "oplctl",
            "volume",
            "download",
            "v",
            "--pool",
            "p",
            "--url",
            "http://h/x",
            "--checksum-url",
            "http://h/SUMS",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Volume { cmd: VolumeCmd::Download { checksum_url: Some(u), sha256: None, sha512: None, .. } }
                if u == "http://h/SUMS"
        ));
        let schedule = |args: &[&str]| {
            let mut argv = vec!["oplctl", "vm", "snapshot", "schedule", "web"];
            argv.extend_from_slice(args);
            match Cli::try_parse_from(argv).map(|c| c.cmd) {
                Ok(Cmd::Vm {
                    cmd:
                        VmCmd::Snapshot {
                            cmd: SnapshotCmd::Schedule(s),
                        },
                }) => Ok(s),
                Ok(_) => panic!("not a schedule command"),
                Err(e) => Err(e),
            }
        };
        let s = schedule(&["--every", "daily", "--keep", "7", "--memory"]).unwrap();
        assert_eq!(
            schedule_value(&s),
            Some(json!({ "every": "daily", "keep": 7, "memory": true }))
        );
        let s = schedule(&["--every", "hourly", "--keep", "3"]).unwrap();
        assert_eq!(
            schedule_value(&s),
            Some(json!({ "every": "hourly", "keep": 3, "memory": false }))
        );
        // 시각(UTC)과 요일
        let weekly = ["--every", "weekly", "--keep", "4", "--at", "18:00"];
        let s = schedule(&[&weekly[..], &["--days", "sun,wed"]].concat()).unwrap();
        assert_eq!(
            schedule_value(&s),
            Some(json!({ "every": "weekly", "keep": 4, "memory": false,
                "time": { "at": "18:00", "days": ["sun", "wed"] } }))
        );
        assert!(schedule(&["--at", "18:00"]).is_err());
        // 옵션이 없으면 보기만 한다.
        let s = schedule(&[]).unwrap();
        assert!(!s.off && schedule_value(&s).is_none());
        assert!(schedule(&["--off"]).unwrap().off);
        // 주기와 보관 개수는 함께 준다. 끄기는 다른 옵션과 함께 쓸 수 없다.
        for bad in [
            &["--every", "daily"][..],
            &["--keep", "7"],
            &["--memory"],
            &["--off", "--every", "daily", "--keep", "7"],
            &["--every", "monthly", "--keep", "7"],
        ] {
            assert!(schedule(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn nic_ip_lines_show_sdn_addresses() {
        let vm = json!({ "spec": { "nics": [
            { "network": "lan" },
            { "network": "t", "ips": ["10.0.0.5", "fd00::5"] }
        ] } });
        assert_eq!(nic_ip_lines(&vm, 0), ["nic 1 (t): 10.0.0.5, fd00::5"]);
        // 계획 128: 살아 있는 주소 전환은 옛 주소와 남은 분을 붙인다(다시 켠 VM의 칸은 붙이지 않는다).
        let mut vm = json!({ "status": { "started_at": 7 }, "spec": { "nics": [
            { "network": "t", "ips": ["10.0.0.9"], "ip_transition": {
                "old_ips": ["10.0.0.5"], "boot": 7, "started_at": 0, "expires_at": 1_800_000 } }
        ] } });
        assert_eq!(
            nic_ip_lines(&vm, 200_000),
            ["nic 0 (t): 10.0.0.9 (old 10.0.0.5 allowed for 27 min)"]
        );
        vm["status"]["started_at"] = json!(8);
        assert_eq!(nic_ip_lines(&vm, 200_000), ["nic 0 (t): 10.0.0.9"]);
    }

    #[test]
    fn spec_update_keeps_the_rest_of_the_vm() {
        let vm = json!({
            "name": "web",
            "revision": 9,
            "labels": { "team": "a" },
            "spec": { "memory_mib": 256, "snapshot_schedule": null },
            "status": { "phase": "running" },
        });
        let schedule = json!({ "every": "weekly", "keep": 2, "memory": false });
        assert_eq!(
            spec_update(&vm, "snapshot_schedule", schedule.clone()),
            json!({
                "labels": { "team": "a" },
                "spec": { "memory_mib": 256, "snapshot_schedule": schedule },
            })
        );
        // 라벨이 없는 VM은 응답에 `labels`가 없다. 끄면 null이다.
        let mut vm = vm;
        vm.as_object_mut().unwrap().remove("labels");
        vm["spec"]["snapshot_schedule"] = schedule;
        assert_eq!(
            spec_update(&vm, "snapshot_schedule", Value::Null),
            json!({ "labels": {}, "spec": { "memory_mib": 256, "snapshot_schedule": null } })
        );
        // `vm set --ha`는 ha만 바꾼다.
        assert_eq!(
            spec_update(&vm, "ha", json!(true))["spec"],
            json!({ "memory_mib": 256, "snapshot_schedule": vm["spec"]["snapshot_schedule"], "ha": true })
        );
    }

    #[test]
    fn parses_vm_ha_commands() {
        let cli = Cli::try_parse_from(["oplctl", "vm", "create", "web", "--ha"]).unwrap();
        assert!(matches!(cli.cmd, Cmd::Vm { cmd: VmCmd::Create(c) } if c.ha));
        let cli = Cli::try_parse_from(["oplctl", "vm", "create", "web"]).unwrap();
        assert!(matches!(cli.cmd, Cmd::Vm { cmd: VmCmd::Create(c) } if !c.ha));
        let cli = Cli::try_parse_from(["oplctl", "vm", "set", "web", "--ha"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Set(VmSet { vm, ha: true, no_ha: false, .. }) } if vm == "web"
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "set", "web", "--no-ha"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Set(VmSet {
                    ha: false,
                    no_ha: true,
                    ..
                })
            }
        ));
        // 바꿀 것이 하나는 있어야 하고, 둘을 함께 줄 수 없다.
        assert!(Cli::try_parse_from(["oplctl", "vm", "set", "web"]).is_err());
        assert!(Cli::try_parse_from(["oplctl", "vm", "set", "web", "--ha", "--no-ha"]).is_err());

        // 정책 값은 HA 켜기와 함께 줄 수 있고, 끄기와는 함께 줄 수 없다.
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "create",
            "web",
            "--ha-state",
            "stopped",
            "--ha-group",
            "rack",
            "--max-restart",
            "3",
            "--max-relocate",
            "0",
        ])
        .unwrap();
        let Cmd::Vm {
            cmd: VmCmd::Create(c),
        } = cli.cmd
        else {
            panic!("not vm create");
        };
        assert_eq!(
            c.policy,
            HaPolicy {
                ha_state: Some(HaStateArg::Stopped),
                ha_group: Some("rack".into()),
                max_restart: Some(3),
                max_relocate: Some(0),
                ..Default::default()
            }
        );
        let cli = Cli::try_parse_from(["oplctl", "vm", "set", "web", "--ha", "--max-restart", "2"])
            .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Set(VmSet {
                    ha: true,
                    policy: HaPolicy {
                        max_restart: Some(2),
                        ..
                    },
                    ..
                })
            }
        ));
        assert!(
            Cli::try_parse_from(["oplctl", "vm", "set", "web", "--ha-state", "ignored"]).is_ok()
        );
        assert!(
            Cli::try_parse_from(["oplctl", "vm", "set", "web", "--no-ha", "--ha-group", "g"])
                .is_err()
        );
        assert!(Cli::try_parse_from(["oplctl", "vm", "set", "web", "--ha-state", "on"]).is_err());
    }

    /// `vm create|set`이 보내는 `ha`: 정책 값이 없으면 옛 bool, 있으면 지금 정책에 그 값만 바꾼 객체.
    #[test]
    fn ha_values_keep_the_old_shape_unless_a_policy_is_given() {
        let set = |args: &[&str]| -> VmSet {
            let mut argv = vec!["oplctl", "vm", "set", "web"];
            argv.extend(args);
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::Vm { cmd: VmCmd::Set(s) } => s,
                _ => panic!("not vm set"),
            }
        };
        let policy =
            json!({ "state": "stopped", "group": "rack", "max_restart": 3, "max_relocate": 1 });
        assert_eq!(ha_set(&json!(false), &set(&["--ha"])), json!(true));
        // 이미 HA면 `--ha`는 정책을 그대로 둔다.
        assert_eq!(ha_set(&policy, &set(&["--ha"])), policy);
        assert_eq!(ha_set(&policy, &set(&["--no-ha"])), json!(false));
        // 잠시 끈 정책은 `--ha`가 다시 켠다(나머지 정책은 그대로). `--ha-state`를 주면 그 값이다.
        let ignored = json!({ "state": "ignored", "group": "rack" });
        assert_eq!(
            ha_set(&ignored, &set(&["--ha"])),
            json!({ "state": "started", "group": "rack" })
        );
        assert_eq!(
            ha_set(&ignored, &set(&["--ha", "--max-restart", "2"])),
            json!({ "state": "started", "group": "rack", "max_restart": 2 })
        );
        assert_eq!(
            ha_set(&ignored, &set(&["--ha", "--ha-state", "ignored"])),
            ignored
        );
        // 준 값만 바꾸고, 그룹은 `""`로 뺀다.
        assert_eq!(
            ha_set(&policy, &set(&["--ha-state", "started", "--ha-group", ""])),
            json!({ "state": "started", "max_restart": 3, "max_relocate": 1 })
        );
        // 꺼진 VM에 정책 값을 주면 그 값만 담은 정책으로 켠다.
        assert_eq!(
            ha_set(&json!(false), &set(&["--max-relocate", "2"])),
            json!({ "max_relocate": 2 })
        );
        assert_eq!(
            ha_set(&json!(true), &set(&["--ha-group", "rack"])),
            json!({ "group": "rack" })
        );
        assert_eq!(HaPolicy::default().apply(&Value::Null), json!(true));
    }

    /// `--ha-priority`·`--guest-watch`·`--no-guest-watch`는 정책 객체의 그 값만 바꾼다.
    #[test]
    fn priority_and_guest_watch_flags_change_the_policy() {
        let set = |args: &[&str]| -> VmSet {
            let mut argv = vec!["oplctl", "vm", "set", "web"];
            argv.extend(args);
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::Vm { cmd: VmCmd::Set(s) } => s,
                _ => panic!("not vm set"),
            }
        };
        assert_eq!(
            ha_set(
                &json!(true),
                &set(&["--ha-priority", "80", "--guest-watch", "120"])
            ),
            json!({ "priority": 80, "guest_watch": { "timeout_secs": 120 } })
        );
        let watched = json!({ "group": "rack", "guest_watch": { "timeout_secs": 60 } });
        assert_eq!(
            ha_set(&watched, &set(&["--no-guest-watch"])),
            json!({ "group": "rack" })
        );
        // 모드와 시간은 서로를 지우지 않는다(계획 158).
        let app = json!({ "guest_watch": { "timeout_secs": 60, "mode": "app" } });
        assert_eq!(
            ha_set(&app, &set(&["--guest-watch", "90"])),
            json!({ "guest_watch": { "timeout_secs": 90, "mode": "app" } })
        );
        assert_eq!(
            ha_set(&json!(true), &set(&["--guest-watch-mode", "app"])),
            json!({ "guest_watch": { "mode": "app" } })
        );
        assert_eq!(
            ha_set(&json!(true), &set(&["--no-guest-watch"])),
            json!(true)
        );
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "create",
            "web",
            "--ha-priority",
            "90",
            "--guest-watch",
            "30",
        ])
        .unwrap();
        let Cmd::Vm {
            cmd: VmCmd::Create(c),
        } = cli.cmd
        else {
            panic!("not vm create");
        };
        assert_eq!(
            c.policy.apply(&Value::Null),
            json!({ "priority": 90, "guest_watch": { "timeout_secs": 30 } })
        );
        for bad in [
            &["--guest-watch", "30", "--no-guest-watch"][..],
            &["--guest-watch-mode", "os"],
            &["--no-ha", "--ha-priority", "1"],
            &["--ha-priority", "high"],
        ] {
            let mut argv = vec!["oplctl", "vm", "set", "web"];
            argv.extend(bad);
            assert!(Cli::try_parse_from(argv).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_vm_migrate() {
        let cli = Cli::try_parse_from(["oplctl", "vm", "migrate", "web", "n2"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Migrate { vm, node, pool: None, force: false, .. } } if vm == "web" && node == "n2"
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "migrate", "web", "n2", "--force"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Migrate { force: true, .. }
            }
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "migrate", "web", "n2", "--pool", "fast"])
            .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Migrate { pool: Some(pool), .. } } if pool == "fast"
        ));
        assert!(Cli::try_parse_from(["oplctl", "vm", "migrate", "web"]).is_err());
    }

    /// 디스크 복사 진행률은 처음과 5퍼센트 포인트 넘게 바뀔 때, 메모리 단계는 한 번 알린다.
    #[test]
    fn migrate_progress_lines() {
        let progress = |stage: &str, done: u64| json!({ "stage": stage, "done_bytes": done, "total_bytes": 40u64 << 30 });
        let copying = |done: u64| progress("copying-disks", done);
        let mut shown = None;
        let mut lines = Vec::new();
        for p in [
            json!(null),
            copying(0),
            copying(1 << 30),
            copying(14_800 << 20),
            copying(15 << 30),
            copying(40 << 30),
            progress("migrating-memory", 40 << 30),
            json!({ "stage": "migrating-memory" }),
            copying(40 << 30),
        ] {
            lines.extend(migrate_progress("web", &p, &mut shown));
        }
        assert_eq!(
            lines,
            [
                "vm web: copying disks 0% (0.0 GiB of 40.0 GiB)",
                "vm web: copying disks 36% (14.5 GiB of 40.0 GiB)",
                "vm web: copying disks 100% (40.0 GiB of 40.0 GiB)",
                "vm web: migrating memory",
            ]
        );
    }

    /// `vm migrate`는 `--pool`을 줄 때만 본문에 넣고, 기다리는 동안 진행률을 stderr에 알린다.
    #[tokio::test]
    async fn vm_migrate_sends_the_pool_and_shows_progress() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static POLLS: AtomicUsize = AtomicUsize::new(0);
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/tasks/t1" => {
                let (stage, done) = match POLLS.fetch_add(1, Ordering::SeqCst) {
                    0 => ("copying-disks", 0),
                    1 => ("copying-disks", 1u64 << 30),
                    2 => ("migrating-memory", 2 << 30),
                    _ => return json!({ "id": "t1", "status": { "state": "succeeded" } }),
                };
                let progress =
                    json!({ "stage": stage, "done_bytes": done, "total_bytes": 2u64 << 30 });
                json!({ "id": "t1", "status": { "state": "running", "progress": progress } })
            }
            _ => json!({ "id": "t1", "status": { "state": "pending" } }),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let mut out = Vec::new();
        let mut err = Vec::new();
        vm_migrate(
            &client,
            "web",
            "n2",
            Some("fast".into()),
            &[],
            false,
            &mut out,
            &mut err,
        )
        .await
        .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "vm web: migrated to n2\n");
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "vm web: copying disks 0% (0.0 GiB of 2.0 GiB)\n\
             vm web: copying disks 50% (1.0 GiB of 2.0 GiB)\n\
             vm web: migrating memory\n"
        );
        {
            // CPU 경고(계획 63)·NUMA 까닭(계획 64)과 복제 대상을 보려고 VM을 먼저 읽는다.
            let seen = seen.lock().unwrap();
            assert_eq!(seen[0].line, "GET /api/v1/vms/web/cpu HTTP/1.1");
            assert_eq!(seen[1].line, "GET /api/v1/vms/web/numa HTTP/1.1");
            assert_eq!(seen[2].line, "GET /api/v1/vms/web HTTP/1.1");
            assert_eq!(seen[3].line, "POST /api/v1/vms/web/migrate HTTP/1.1");
            assert_eq!(seen[3].body, json!({ "node": "n2", "pool": "fast" }));
        }

        // 풀을 주지 않으면 본문에 `pool`이 없다.
        seen.lock().unwrap().clear();
        let mut out = Vec::new();
        vm_migrate(
            &client,
            "web",
            "n2",
            None,
            &[],
            false,
            &mut out,
            &mut Vec::new(),
        )
        .await
        .unwrap();
        assert_eq!(seen.lock().unwrap()[3].body, json!({ "node": "n2" }));

        // `--force`는 줄 때만 보낸다.
        seen.lock().unwrap().clear();
        vm_migrate(
            &client,
            "web",
            "n2",
            None,
            &[],
            true,
            &mut Vec::new(),
            &mut Vec::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            seen.lock().unwrap()[3].body,
            json!({ "node": "n2", "force": true })
        );
    }

    /// 복제 대상 노드로 옮기면 디스크 복사 대신 복제 뒤 바뀐 것을 보낸다고 알리고, 메모리 단계에서 보낸 양을 알린다.
    #[tokio::test]
    async fn vm_migrate_to_a_replica_shows_the_changes_sent() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static POLLS: AtomicUsize = AtomicUsize::new(0);
        const N2: &str = "0190a000-0000-7000-8000-000000000002";
        let (base, _) = fake_api_bodies(|path| match path {
            "/api/v1/vms/web" => json!({ "name": "web", "spec": { "replication": [
                { "node": N2, "schedule": "*/15", "pool": "b" },
            ] } }),
            "/api/v1/tasks/t1" => {
                let (stage, done) = match POLLS.fetch_add(1, Ordering::SeqCst) {
                    0 => ("copying-disks", 0),
                    1 => ("copying-disks", 1u64 << 20),
                    2 => ("migrating-memory", 3 << 20),
                    _ => return json!({ "id": "t1", "status": { "state": "succeeded" } }),
                };
                let progress = json!({ "stage": stage, "done_bytes": done, "total_bytes": done });
                json!({ "id": "t1", "status": { "state": "running", "progress": progress } })
            }
            _ => json!({ "id": "t1", "spec": { "op": { "kind": "vm-migrate", "node": N2 } },
                         "status": { "state": "pending" } }),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        vm_migrate(&client, "web", "n2", None, &[], false, &mut out, &mut err)
            .await
            .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "vm web: migrated to n2\n");
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "vm web: copying the changes since the replica\n\
             vm web: sent 3.0 MiB of changes since the replica\n\
             vm web: migrating memory\n"
        );
    }

    /// 따라잡기 진행 줄은 복사에 들어갈 때와 메모리 단계에 들어갈 때 한 번씩이다. 복제 대상은 노드 id로 맞춘다.
    #[test]
    fn catch_up_progress_lines() {
        let mut shown = None;
        let mut lines = Vec::new();
        for p in [
            json!(null),
            json!({ "stage": "copying-disks", "done_bytes": 0, "total_bytes": 0 }),
            json!({ "stage": "copying-disks", "done_bytes": 5 << 20, "total_bytes": 8 << 20 }),
            json!({ "stage": "migrating-memory", "done_bytes": 12 << 20, "total_bytes": 12 << 20 }),
            json!({ "stage": "migrating-memory", "done_bytes": 12 << 20, "total_bytes": 12 << 20 }),
        ] {
            lines.extend(catch_up_progress("web", &p, &mut shown));
        }
        assert_eq!(
            lines,
            [
                "vm web: copying the changes since the replica",
                "vm web: sent 12.0 MiB of changes since the replica",
                "vm web: migrating memory",
            ]
        );
        let vm = json!({ "spec": { "replication": [{ "node": "n2-id", "schedule": "*/15" }] } });
        assert!(replicates_to(&vm, &json!("n2-id")));
        assert!(!replicates_to(&vm, &json!("n3-id")));
        assert!(!replicates_to(&vm, &Value::Null));
        assert!(!replicates_to(&json!({ "spec": {} }), &json!("n2-id")));
    }

    /// `--replicate`는 `NODE[,*/N][,pool=POOL]`이다. 주기의 기본은 `*/15`이고 문법은 서버와 같다.
    #[test]
    fn control_socket_falls_back_to_the_old_path() {
        let dir = tempfile::tempdir().unwrap();
        let new = dir.path().join("orbivisord.sock");
        let old = dir.path().join("opld.sock");
        assert_eq!(default_socket(&new, &old), new);
        std::fs::write(&old, "").unwrap();
        assert_eq!(default_socket(&new, &old), old);
        std::fs::write(&new, "").unwrap();
        assert_eq!(default_socket(&new, &old), new);
    }

    #[test]
    fn replicate_targets_parse() {
        let target = |node: &str, schedule: &str, pool: Option<&str>| ReplicateArg {
            node: node.into(),
            schedule: schedule.into(),
            pool: pool.map(str::to_string),
        };
        assert_eq!(
            parse_replica_target("node2").unwrap(),
            target("node2", "*/15", None)
        );
        assert_eq!(
            parse_replica_target("node2,*/5,pool=b").unwrap(),
            target("node2", "*/5", Some("b"))
        );
        assert_eq!(
            parse_replica_target("node2,pool=b,*/1440").unwrap(),
            target("node2", "*/1440", Some("b"))
        );
        assert_eq!(
            parse_replica_target("node2,pool=b").unwrap(),
            target("node2", "*/15", Some("b"))
        );
        assert_eq!(
            parse_replica_target("node2,*/0").unwrap_err(),
            "replication schedule must look like */N with N minutes from 1 to 1440"
        );
        for bad in [
            "",
            ",*/5",
            "node2,",
            "node2,15",
            "node2,pool=",
            "node2,*/5,*/6",
            "node2,pool=a,pool=b",
            "node2,x=y",
        ] {
            assert_eq!(
                parse_replica_target(bad).unwrap_err(),
                format!("invalid replication target {bad:?}: use NODE[,*/N][,pool=POOL]"),
                "{bad}"
            );
        }
        let Cmd::Vm {
            cmd: VmCmd::Create(c),
        } = Cli::try_parse_from([
            "oplctl",
            "vm",
            "create",
            "web",
            "--replicate",
            "node2,*/5",
            "--replicate",
            "node3,pool=b",
        ])
        .unwrap()
        .cmd
        else {
            panic!("not vm create");
        };
        assert_eq!(
            c.replicate,
            [
                target("node2", "*/5", None),
                target("node3", "*/15", Some("b"))
            ]
        );
        assert!(
            Cli::try_parse_from(["oplctl", "vm", "create", "web", "--replicate", "n2,*/x"])
                .is_err()
        );
    }

    /// 복제 대상의 노드 이름(이나 id)은 `/nodes`의 id로 바꾸고, 풀이 없으면 `pool`을 보내지 않는다.
    #[test]
    fn replication_spec_resolves_node_names() {
        let nodes = [
            json!({ "id": "id-1", "name": "node1" }),
            json!({ "id": "id-2", "name": "node2" }),
        ];
        let targets = [
            parse_replica_target("node2,*/5,pool=b").unwrap(),
            parse_replica_target("id-1").unwrap(),
        ];
        assert_eq!(
            replication_spec(&targets, &nodes).unwrap(),
            json!([
                { "node": "id-2", "schedule": "*/5", "pool": "b" },
                { "node": "id-1", "schedule": "*/15" },
            ])
        );
        assert_eq!(
            replication_spec(&[parse_replica_target("node9").unwrap()], &nodes)
                .unwrap_err()
                .to_string(),
            "node node9 not found"
        );
    }

    /// `vm set --replicate`는 복제 대상 목록을 통째로 바꾸고 `--no-replicate`는 필드를 뺀다. 둘은 함께 줄 수 없고,
    /// 다른 것은 바꾸지 않는다.
    #[test]
    fn vm_set_replaces_or_removes_the_replication_targets() {
        let vm = json!({
            "name": "web",
            "spec": {
                "ha": true,
                "replication": [{ "node": "id-2", "schedule": "*/15" }],
            },
        });
        let args = vm_set(&["--replicate", "node3", "--replicate", "node4,*/5"]);
        assert!(args.changes_replication());
        assert!(!args.changes_ha());
        let targets = json!([
            { "node": "id-3", "schedule": "*/15" },
            { "node": "id-4", "schedule": "*/5" },
        ]);
        let mut body = vm_set_spec(&vm, &args);
        replication_set(&mut body, Some(&targets), args.no_replicate);
        assert_eq!(
            body["spec"],
            json!({ "ha": true, "replication": targets.clone() })
        );

        let args = vm_set(&["--no-replicate"]);
        assert!(args.changes_replication());
        let mut body = vm_set_spec(&vm, &args);
        replication_set(&mut body, None, args.no_replicate);
        assert_eq!(body["spec"], json!({ "ha": true }));

        // 신뢰된 호스트 요구(계획 205)는 다른 배치 옵션을 건드리지 않는다.
        let pinned = json!({ "spec": { "placement": { "pinned": true } } });
        let on = vm_set_spec(&pinned, &vm_set(&["--trusted-host", "true"]));
        assert_eq!(
            on["spec"]["placement"],
            json!({ "pinned": true, "trusted_host": true })
        );
        let off = vm_set_spec(&on, &vm_set(&["--trusted-host", "false"]));
        assert_eq!(off["spec"]["placement"], json!({ "pinned": true }));

        // 복제를 바꾸지 않으면 그대로다.
        let mut body = vm_set_spec(&vm, &vm_set(&["--pinned"]));
        replication_set(&mut body, None, false);
        assert_eq!(body["spec"]["replication"], vm["spec"]["replication"]);
        assert!(!vm_set(&["--pinned"]).changes_replication());

        let mut argv = vec!["oplctl", "vm", "set", "web", "--replicate", "n2"];
        argv.push("--no-replicate");
        assert!(Cli::try_parse_from(argv).is_err());
    }

    /// 지난 시간: 표는 두 단위, `vm get`은 가장 큰 단위 하나
    #[test]
    fn ages_are_short() {
        assert_eq!(age(0), "0s");
        assert_eq!(age(59), "59s");
        assert_eq!(age(252), "4m12s");
        assert_eq!(age(3600 + 300 + 7), "1h5m");
        assert_eq!(age(2 * 86400 + 3 * 3600 + 59), "2d3h");
        assert_eq!(ago(45), "45s");
        assert_eq!(ago(252), "4m");
        assert_eq!(ago(3 * 3600 + 1), "3h");
        assert_eq!(ago(2 * 86400), "2d");
    }

    /// `vm get`의 복제 줄: 대상마다 상태, 준비된 복제본은 나이, 실패는 이유. 아직 항목이 없는 대상은 `pending`이다.
    #[test]
    fn replication_line_shows_each_target() {
        let nodes = [
            json!({ "id": "id-2", "name": "node2" }),
            json!({ "id": "id-3", "name": "node3" }),
            json!({ "id": "id-4", "name": "node4" }),
        ];
        let vm = json!({
            "spec": { "replication": [
                { "node": "id-2", "schedule": "*/15" },
                { "node": "id-3", "schedule": "*/15" },
                { "node": "id-4", "schedule": "*/15" },
            ] },
            "status": { "replication": [
                { "node": "id-2", "state": "ready", "generation": "g1", "synced_at": 1000 },
                { "node": "id-3", "state": "syncing", "synced_at": 900,
                  "error": "node \"node3\" is offline" },
            ] },
        });
        assert_eq!(
            replication_line(&vm, &nodes, &[], &[], 1000 + 252).unwrap(),
            "replication: node2 ready 4m ago, node3 syncing (error: node \"node3\" is offline), \
             node4 pending"
        );
        // HA 복구 뒤 옛 원본(스펙에도 있음)
        let vm = json!({
            "spec": { "replication": [{ "node": "id-2", "schedule": "*/15" }] },
            "status": { "replication": [{ "node": "id-2", "state": "stale" }] },
        });
        assert_eq!(
            replication_line(&vm, &nodes, &[], &[], 0).unwrap(),
            "replication: node2 stale"
        );
        assert_eq!(
            replication_line(&json!({ "spec": {}, "status": {} }), &nodes, &[], &[], 0),
            None
        );
    }

    /// 준비된 복제본이라도 VM의 로컬 디스크가 바뀌었으면(더했거나 크기를 바꿈) HA가 쓸 수 없다고 알린다. 공유 풀의
    /// 디스크는 보지 않는다.
    #[test]
    fn a_ready_replica_missing_a_changed_disk_is_marked_unusable() {
        let nodes = [json!({ "id": "id-2", "name": "node2" })];
        let volumes = [
            json!({ "id": "v1", "name": "root", "spec": { "pool": "local", "size_bytes": 100 } }),
            json!({ "id": "v2", "name": "data", "spec": { "pool": "local", "size_bytes": 200 } }),
            json!({ "id": "v3", "name": "nfs", "spec": { "pool": "shared", "size_bytes": 300 } }),
        ];
        let pools = [
            json!({ "name": "local", "spec": { "backend": { "kind": "dir", "path": "/a" } } }),
            json!({ "name": "shared", "spec": { "backend": { "kind": "dir", "path": "/s" }, "shared": true } }),
        ];
        let mut vm = json!({
            "spec": {
                "disks": [{ "volume": "root" }, { "volume": "nfs" }],
                "replication": [{ "node": "id-2", "schedule": "*/15" }],
            },
            "status": { "replication": [{
                "node": "id-2", "state": "ready", "generation": "g1", "synced_at": 1000,
                "volumes": [{ "id": "v1", "size_bytes": 100 }],
            }] },
        });
        assert_eq!(
            replication_line(&vm, &nodes, &volumes, &pools, 1060).unwrap(),
            "replication: node2 ready 1m ago"
        );
        vm["spec"]["disks"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "volume": "data" }));
        assert_eq!(
            replication_line(&vm, &nodes, &volumes, &pools, 1060).unwrap(),
            "replication: node2 ready 1m ago (HA cannot use it: disk \"data\" changed)"
        );
        let entry = &vm["status"]["replication"][0];
        let row = replication_row(
            entry,
            &nodes,
            replica_unusable(&vm, entry, &volumes, &pools),
            1060,
        );
        assert_eq!(row[6], "HA cannot use it: disk \"data\" changed");
        // 크기를 바꿨다.
        vm["spec"]["disks"].as_array_mut().unwrap().pop();
        let mut grown = volumes.to_vec();
        grown[0]["spec"]["size_bytes"] = json!(150);
        assert_eq!(
            replica_unusable(&vm, &vm["status"]["replication"][0], &grown, &pools).as_deref(),
            Some("HA cannot use it: disk \"root\" changed")
        );
    }

    /// 복제본으로 한 마지막 HA 복구의 줄
    #[test]
    fn the_last_recovery_shows_when_and_from_where() {
        let nodes = [
            json!({ "id": "id-1", "name": "node1" }),
            json!({ "id": "id-2", "name": "node2" }),
        ];
        let vm = json!({ "status": { "last_recovery": {
            "from": "id-1", "node": "id-2", "synced_at": 1_790_000_000, "at": 1_790_000_300,
        } } });
        assert_eq!(
            recovery_line(&vm, &nodes).unwrap(),
            "last recovery: 2026-09-21 14:18 UTC — node1 failed; restarted on node2 from the replica \
             taken at 2026-09-21 14:13 UTC (writes after that were lost)"
        );
        assert_eq!(recovery_line(&json!({ "status": {} }), &nodes), None);
    }

    /// `vm replication`의 표: 시점·나이·마지막 회차(전체/증분과 보낸 양)·복제본 크기·오류. 끝난 회차가 없으면 `-`다.
    #[test]
    fn replication_rows_show_the_last_run() {
        let nodes = [json!({ "id": "id-2", "name": "node2" })];
        let ready = json!({
            "node": "id-2", "state": "ready", "generation": "g2", "synced_at": 1_790_000_000,
            "volumes": [{ "id": "v1", "size_bytes": 128u64 << 20 }, { "id": "v2", "size_bytes": 64u64 << 20 }],
            "last_bytes": 12u64 << 20, "last_secs": 3, "last_full": false,
        });
        let pending =
            json!({ "node": "id-9", "state": "pending", "error": "node \"x\" is offline" });
        let mut out = Vec::new();
        let rows = vec![
            replication_row(&ready, &nodes, None, 1_790_000_252),
            replication_row(&pending, &nodes, None, 1_790_000_252),
        ];
        table(&mut out, REPLICATION_HEADERS, &rows).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NODE   STATE    SYNCED                AGE    LAST                 SIZE      ERROR\n\
             node2  ready    2026-09-21 14:13 UTC  4m12s  incremental 12.0MiB  192.0MiB  -\n\
             id-9   pending  -                     -      -                    -         node \"x\" is offline\n"
        );
        let full = json!({ "node": "id-2", "state": "ready", "generation": "g1",
                           "last_bytes": 128u64 << 20, "last_full": true });
        assert_eq!(replication_row(&full, &nodes, None, 0)[4], "full 128.0MiB");
        assert_eq!(
            replicated_line("web", "node2", &ready),
            "vm web: replicated to node2 (12.0 MiB, incremental)"
        );
        assert_eq!(
            replicated_line("web", "node2", &full),
            "vm web: replicated to node2 (128.0 MiB, full)"
        );
    }

    /// 건너뛴 회차(Task 경고)는 앞 회차의 상태 대신 그 경고를 알린다.
    #[tokio::test]
    async fn vm_replicate_reports_a_skipped_run() {
        let (base, _seen) = fake_api_bodies(|path| match path {
            "/api/v1/vms/web/replicate" => json!({
                "id": "t1", "spec": { "op": { "kind": "vm-replicate", "node": "id-2" } },
                "status": { "state": "pending" },
            }),
            "/api/v1/tasks/t1" => json!({
                "id": "t1", "spec": { "op": { "kind": "vm-replicate", "node": "id-2" } },
                "status": { "state": "succeeded",
                    "error": "replication run skipped: the VM is not running on this node" },
            }),
            "/api/v1/nodes" => json!({ "items": [{ "id": "id-2", "name": "node2" }] }),
            _ => json!({ "name": "web", "status": { "replication": [
                { "node": "id-2", "state": "ready", "generation": "t0", "last_bytes": 1u64 << 20,
                  "last_full": false },
            ] } }),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let mut out = Vec::new();
        vm_replicate(&client, "web", None, false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm web: replication run skipped: the VM is not running on this node\n"
        );
    }

    /// `vm replicate`는 `--node`를 줄 때만 본문에 넣고, Task가 끝나면 그 대상의 상태로 보낸 양과 방식을 알린다.
    /// `--no-wait`는 Task id만 알린다.
    #[tokio::test]
    async fn vm_replicate_waits_and_reports_the_run() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/vms/web/replicate" => json!({
                "id": "t1", "spec": { "op": { "kind": "vm-replicate", "node": "id-2" } },
                "status": { "state": "pending" },
            }),
            "/api/v1/tasks/t1" => json!({
                "id": "t1", "spec": { "op": { "kind": "vm-replicate", "node": "id-2" } },
                "status": { "state": "succeeded" },
            }),
            "/api/v1/nodes" => json!({ "items": [{ "id": "id-2", "name": "node2" }] }),
            _ => json!({ "name": "web", "status": { "replication": [
                { "node": "id-2", "state": "ready", "generation": "t1", "last_bytes": 1u64 << 20,
                  "last_full": false },
            ] } }),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let mut out = Vec::new();
        vm_replicate(&client, "web", None, false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm web: replicated to node2 (1.0 MiB, incremental)\n"
        );
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen[0].line, "POST /api/v1/vms/web/replicate HTTP/1.1");
            assert_eq!(seen[0].body, json!({}));
        }
        seen.lock().unwrap().clear();
        let mut out = Vec::new();
        vm_replicate(&client, "web", Some("node2"), true, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm web: replication task t1 started\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].body, json!({ "node": "node2" }));
        let cli =
            Cli::try_parse_from(["oplctl", "vm", "replicate", "web", "--node", "n2"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Replicate { vm, node: Some(node), no_wait: false } }
                if vm == "web" && node == "n2"
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "replication", "web"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Replication { vm } } if vm == "web"
        ));
    }

    /// HA VM의 디스크가 노드 로컬 풀(공유가 아닌 dir, LVM-thin, ZFS)에 있는데 복제가 없으면 경고한다. 복제가 있거나,
    /// HA가 꺼졌거나 잠시 꺼졌거나(`ignored`), 공유 풀이면 경고하지 않는다.
    #[test]
    fn ha_without_a_replica_warns() {
        let volumes = [
            json!({ "name": "web-disk", "spec": { "pool": "local" } }),
            json!({ "name": "shared-disk", "spec": { "pool": "shared" } }),
            json!({ "name": "thin-disk", "spec": { "pool": "thin" } }),
            json!({ "name": "nfs-disk", "spec": { "pool": "nfs" } }),
        ];
        let pools = [
            json!({ "name": "local", "spec": { "backend": { "kind": "dir", "path": "/a" } } }),
            json!({ "name": "shared", "spec": { "backend": { "kind": "dir", "path": "/s" }, "shared": true } }),
            json!({ "name": "thin", "spec": { "backend": { "kind": "lvm-thin", "vg": "v", "thinpool": "t" } } }),
            json!({ "name": "nfs", "spec": { "backend": { "kind": "nfs", "server": "h", "export": "/e" } } }),
        ];
        let spec = |ha: Value, disks: &[&str]| {
            let disks: Vec<Value> = disks.iter().map(|d| json!({ "volume": d })).collect();
            json!({ "ha": ha, "disks": disks })
        };
        let warning = "warning: HA cannot restart VM web elsewhere: disk \"web-disk\" is on \
                       node-local pool \"local\" and has no replica (add --replicate)";
        assert_eq!(
            ha_replica_warning(
                "web",
                &spec(json!(true), &["shared-disk", "web-disk"]),
                &volumes,
                &pools
            )
            .unwrap(),
            warning
        );
        let policy = json!({ "state": "started", "max_restart": 2 });
        assert_eq!(
            ha_replica_warning("web", &spec(policy, &["web-disk"]), &volumes, &pools).unwrap(),
            warning
        );
        assert!(
            ha_replica_warning("web", &spec(json!(true), &["thin-disk"]), &volumes, &pools)
                .unwrap()
                .contains("disk \"thin-disk\" is on node-local pool \"thin\"")
        );
        for quiet in [
            spec(json!(false), &["web-disk"]),
            spec(json!({ "state": "ignored" }), &["web-disk"]),
            spec(json!(true), &["shared-disk", "nfs-disk", "unknown"]),
            spec(json!(true), &[]),
        ] {
            assert_eq!(
                ha_replica_warning("web", &quiet, &volumes, &pools),
                None,
                "{quiet}"
            );
        }
        // 이중화 VM에는 서버가 거절할 복제를 권하지 않는다(Q-1972).
        let mut ft = spec(json!(true), &["web-disk"]);
        ft["ft"] = json!({});
        assert_eq!(ha_replica_warning("web", &ft, &volumes, &pools), None);
        let mut replicated = spec(json!(true), &["web-disk"]);
        replicated["replication"] = json!([{ "node": "id-2", "schedule": "*/15" }]);
        assert_eq!(
            ha_replica_warning("web", &replicated, &volumes, &pools),
            None
        );
    }

    /// `vm get`의 표준 출력은 JSON만이고 하드웨어·보류 요약은 stderr다. `-o json`은 요약이 없다.
    #[tokio::test]
    async fn vm_get_writes_the_summary_to_stderr() {
        fn web(_: &str) -> Value {
            json!({
                "name": "web",
                "status": { "hardware": {
                    "cpu": { "sockets": 1, "cores": 2, "max_vcpus": 4 }, "memory_mib": 1024,
                    "firmware": "uefi", "machine": "q35",
                    "layout": { "vcpus": 2, "max_memory_mib": 1024, "plugged_mib": 0, "ports": 8,
                                "boot_disks": 1, "boot_nics": 0 },
                    "pending": [{ "field": "firmware", "running": "uefi", "wanted": "bios",
                                  "reason": "restart" }],
                } },
            })
        }
        let vm = web("");
        let (base, _) = fake_api_bodies(web).await;
        let client = Client::new(&base, None, None).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        vm_get(&client, "web", false, &mut out, &mut err)
            .await
            .unwrap();
        let printed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(printed, vm);
        let err = String::from_utf8(err).unwrap();
        assert_eq!(
            err,
            format!(
                "{}\npending:\n{}\n",
                hardware_line(&vm).unwrap(),
                pending_lines(&vm).join("\n")
            )
        );
        assert!(err.starts_with("hardware: vcpus 2/4,"), "{err}");

        let mut err = Vec::new();
        vm_get(&client, "web", true, &mut Vec::new(), &mut err)
            .await
            .unwrap();
        assert!(err.is_empty());
    }

    #[test]
    fn a_trust_requirement_is_one_line() {
        assert_eq!(trust_line(&json!({ "state": "not_required" })), None);
        let violated = json!({
            "state": "violated", "node": "svc01", "reason": "PCR 4 changed", "blocked": "no node",
            "requirement": { "from": "folder", "id": "f", "name": "team" },
        });
        assert_eq!(
            trust_line(&violated).unwrap(),
            "trusted host: required by folder team, violated (node svc01: PCR 4 changed); cannot move: no node"
        );
        let met = json!({ "state": "met", "requirement": { "from": "vm" } });
        assert_eq!(
            trust_line(&met).unwrap(),
            "trusted host: required by vm, met"
        );
    }

    /// 계획 59 명령의 인자: 미리 채우기, `--reset-uefi-vars`는 `--secure-boot`과 함께, `vm guest`의 VM과 하위 명령,
    /// `vm firmware reset`은 무엇을 지울지 적어야 한다.
    #[test]
    fn firmware_and_guest_arguments_parse() {
        let parse = |args: &[&str]| {
            let mut argv = vec!["oplctl"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv)
        };
        let Cmd::Vm {
            cmd: VmCmd::Create(c),
        } = parse(&[
            "vm",
            "create",
            "win",
            "--preset",
            "windows11",
            "--tpm",
            "off",
        ])
        .unwrap()
        .cmd
        else {
            panic!("not vm create");
        };
        assert_eq!(c.preset, Some(Preset::Windows11));
        assert_eq!(c.fw.tpm, Some(Switch::Off));
        assert_eq!((c.sockets, c.cores, c.memory), (None, None, None));

        let Cmd::Vm { cmd: VmCmd::Set(s) } = parse(&[
            "vm",
            "set",
            "win",
            "--secure-boot",
            "on",
            "--reset-uefi-vars",
        ])
        .unwrap()
        .cmd
        else {
            panic!("not vm set");
        };
        assert!(s.reset_uefi_vars && !s.changes_spec());
        assert!(parse(&["vm", "set", "win", "--reset-uefi-vars"]).is_err());
        let Cmd::Vm { cmd: VmCmd::Set(s) } = parse(&[
            "vm",
            "set",
            "win",
            "--guest-agent",
            "on",
            "--agent-shutdown",
            "acpi",
        ])
        .unwrap()
        .cmd
        else {
            panic!("not vm set");
        };
        assert!(s.changes_spec());
        // Secure Boot만 바꾸는 PUT(초기화 없이)도 VM 수정이다.
        let Cmd::Vm { cmd: VmCmd::Set(s) } = parse(&["vm", "set", "win", "--secure-boot", "off"])
            .unwrap()
            .cmd
        else {
            panic!("not vm set");
        };
        assert!(s.changes_spec());

        let Cmd::Vm {
            cmd: VmCmd::Guest(g),
        } = parse(&["vm", "guest", "web", "--refresh"]).unwrap().cmd
        else {
            panic!("not vm guest");
        };
        assert_eq!(g.vm.as_deref(), Some("web"));
        assert!(g.refresh && g.cmd.is_none());
        let Cmd::Vm {
            cmd: VmCmd::Guest(g),
        } = parse(&["vm", "guest", "password", "web", "--user", "Administrator"])
            .unwrap()
            .cmd
        else {
            panic!("not vm guest");
        };
        assert!(matches!(
            g.cmd,
            Some(crate::firmware::GuestCmd::Password { vm, user }) if vm == "web" && user == "Administrator"
        ));
        assert!(parse(&["vm", "guest"]).is_err());
        // 비밀번호는 인자로 받지 않는다.
        assert!(
            parse(&[
                "vm",
                "guest",
                "password",
                "web",
                "--user",
                "a",
                "--password",
                "x"
            ])
            .is_err()
        );
        assert!(parse(&["vm", "firmware", "reset", "win"]).is_err());
        assert!(parse(&["vm", "firmware", "reset", "win", "--tpm", "--yes"]).is_ok());
    }

    /// `vm set --secure-boot on --reset-uefi-vars`는 초기화 요청 하나(`secure_boot` 포함)를 보내고 Task를 기다린다.
    /// 바꿀 것이 더 없으면 PUT하지 않는다.
    #[tokio::test]
    async fn vm_set_secure_boot_with_a_reset_sends_one_request() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/tasks/t1" => json!({ "id": "t1", "status": { "state": "succeeded" } }),
            _ => json!({ "id": "t1", "status": { "state": "pending" } }),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "set",
            "win",
            "--secure-boot",
            "on",
            "--reset-uefi-vars",
        ])
        .unwrap();
        let Cmd::Vm { cmd } = cli.cmd else {
            panic!("not vm");
        };
        let mut out = Vec::new();
        vm(&client, cmd, false, &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm win: UEFI variables reset, Secure Boot on\n"
        );
        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().map(|r| r.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "POST /api/v1/vms/win/firmware/reset HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1"
            ]
        );
        assert_eq!(
            seen[0].body,
            json!({ "uefi_vars": true, "secure_boot": true })
        );
    }

    /// `vm firmware reset --uefi-vars`는 두 값을 보내고 Task를 기다린다. `vm guest`는 `refresh`를 쿼리로 보내고
    /// 답하지 않은 상태를 알린다. `vm guest password`의 출력에는 비밀번호가 없다.
    #[tokio::test]
    async fn firmware_reset_and_guest_requests() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/tasks/t1" => json!({ "id": "t1", "status": { "state": "succeeded" } }),
            "/api/v1/vms/web/guest?refresh=true" => json!({ "state": "no_agent" }),
            "/api/v1/vms/web/guest/password" => json!({ "user": "orbi" }),
            _ => json!({ "id": "t1", "status": { "state": "pending" } }),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let run = |args: &[&str]| {
            let mut argv = vec!["oplctl"];
            argv.extend_from_slice(args);
            let Cmd::Vm { cmd } = Cli::try_parse_from(argv).unwrap().cmd else {
                panic!("not vm");
            };
            cmd
        };
        let mut out = Vec::new();
        vm(
            &client,
            run(&["vm", "firmware", "reset", "web", "--uefi-vars"]),
            false,
            &mut out,
        )
        .await
        .unwrap();
        vm(
            &client,
            run(&["vm", "guest", "web", "--refresh"]),
            false,
            &mut out,
        )
        .await
        .unwrap();
        crate::firmware::guest_password(&client, "web", "orbi", "s3cret".into(), &mut out)
            .await
            .unwrap();
        let out = String::from_utf8(out).unwrap();
        assert_eq!(
            out,
            "vm web: firmware reset (uefi vars)\n\
             vm web: the guest agent has not answered (turn on --guest-agent and install qemu-guest-agent in the guest)\n\
             vm web: password of guest user orbi set\n"
        );
        assert!(!out.contains("s3cret"));
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].line, "POST /api/v1/vms/web/firmware/reset HTTP/1.1");
        assert_eq!(seen[0].body, json!({ "uefi_vars": true, "tpm": false }));
        assert_eq!(
            seen[2].line,
            "GET /api/v1/vms/web/guest?refresh=true HTTP/1.1"
        );
        assert_eq!(seen[3].line, "POST /api/v1/vms/web/guest/password HTTP/1.1");
        assert_eq!(
            seen[3].body,
            json!({ "user": "orbi", "password": "s3cret" })
        );
    }

    /// `vm get`은 TPM(상태가 있는 노드와 사본)·Secure Boot·게스트 에이전트 줄을 stderr에 쓴다. 노드 이름은 TPM 상태가
    /// 있을 때만 읽는다.
    #[tokio::test]
    async fn vm_get_shows_tpm_secure_boot_and_the_guest_agent() {
        fn reply(path: &str) -> Value {
            match path {
                "/api/v1/nodes" => json!({ "items": [
                    { "id": "id-a", "name": "a" }, { "id": "id-b", "name": "b" },
                ] }),
                _ => json!({
                    "name": "win",
                    "spec": { "tpm": true, "secure_boot": true, "guest_agent": {} },
                    "status": { "tpm_sha256": "ab", "tpm_node": "id-a", "firmware_node": "id-a", "firmware_copies": ["id-b"] },
                }),
            }
        }
        let (base, _) = fake_api_bodies(reply).await;
        let client = Client::new(&base, None, None).unwrap();
        let mut err = Vec::new();
        vm_get(&client, "win", false, &mut Vec::new(), &mut err)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "tpm: on (state on node a, copies: b)\nsecure boot: on\nguest agent: on (freeze fs, shutdown agent)\n"
        );
    }

    /// `vm get`은 CD-ROM 드라이브·실제 부팅 순서·cloud-init 요약도 stderr에 쓴다.
    #[tokio::test]
    async fn vm_get_shows_cdroms_boot_order_and_cloud_init() {
        fn web(_: &str) -> Value {
            json!({
                "name": "web",
                "spec": {
                    "disks": [{ "volume": "root", "bus": "virtio-blk", "boot_order": 1 }],
                    "cdroms": [{ "iso": "inst" }],
                    "cloud_init": { "user": "orbi" },
                },
            })
        }
        let (base, _) = fake_api_bodies(web).await;
        let client = Client::new(&base, None, None).unwrap();
        let mut err = Vec::new();
        vm_get(&client, "web", false, &mut Vec::new(), &mut err)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "cdroms:\n  cdrom0: inst (boot 2)\nboot: disk0, cdrom0\ncloud-init: user orbi\n"
        );
    }

    /// 진행 줄을 쓰지 못해도(stderr가 닫힘) 마이그레이션이 끝나기를 기다린다.
    #[tokio::test]
    async fn vm_migrate_ignores_a_broken_stderr() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static POLLS: AtomicUsize = AtomicUsize::new(0);
        let (base, _) = fake_api_bodies(|path| match path {
            "/api/v1/tasks/t1" => match POLLS.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    let progress =
                        json!({ "stage": "migrating-memory", "done_bytes": 0, "total_bytes": 0 });
                    json!({ "id": "t1", "status": { "state": "running", "progress": progress } })
                }
                _ => json!({ "id": "t1", "status": { "state": "succeeded" } }),
            },
            _ => json!({ "id": "t1", "status": { "state": "pending" } }),
        })
        .await;
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let client = Client::new(&base, None, None).unwrap();
        let mut out = Vec::new();
        vm_migrate(
            &client,
            "web",
            "n2",
            None,
            &[],
            false,
            &mut out,
            &mut Broken,
        )
        .await
        .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "vm web: migrated to n2\n");
        assert!(POLLS.load(Ordering::SeqCst) >= 2);
    }

    /// 마이그레이션 중인 VM은 PHASE가 migrating이고 NODE에 대상 노드가 붙는다.
    #[test]
    fn vm_list_shows_migration_target() {
        let vm = json!({
            "name": "web",
            "spec": { "power": "running" },
            "status": {
                "phase": "migrating",
                "node": "id-a",
                "pid": 42,
                "migration": { "node": "id-b", "task": "t1" },
            },
        });
        assert_eq!(
            vm_row(&vm),
            [
                "web",
                "running",
                "migrating",
                "id-a -> id-b",
                "false",
                "42",
                "-"
            ]
        );
        // 마이그레이션이 없으면(필드 없음) 지금 노드만
        let mut vm = vm;
        vm["status"].as_object_mut().unwrap().remove("migration");
        vm["status"]["phase"] = json!("running");
        assert_eq!(
            vm_row(&vm),
            ["web", "running", "running", "id-a", "false", "42", "-"]
        );
        // HA VM
        vm["spec"]["ha"] = json!(true);
        assert_eq!(vm_row(&vm)[4], "true");
        // 정책 객체는 state를 보인다.
        vm["spec"]["ha"] = json!({ "state": "ignored", "max_restart": 1, "max_relocate": 1 });
        assert_eq!(vm_row(&vm)[4], "ignored");
        vm["spec"]["ha"] = json!({ "group": "rack-a" });
        assert_eq!(vm_row(&vm)[4], "started");
        // 템플릿(계획 58)
        vm["spec"]["template"] = json!(true);
        assert_eq!(vm_row(&vm)[2], "template");
    }

    #[test]
    fn task_row_shows_where_ha_moved_the_vm_from() {
        let task = json!({
            "id": "t1",
            "spec": { "op": { "kind": "vm-ha-recover", "from": "id-a" }, "target": "vm-1", "node": "id-b" },
            "status": { "state": "succeeded", "error": null },
        });
        assert_eq!(
            task_row(&task),
            ["t1", "vm-ha-recover (from id-a)", "vm-1", "succeeded", "-"]
        );
        // 다른 종류는 이름만
        let mut task = task;
        task["spec"]["op"] = json!({ "kind": "vm-start" });
        assert_eq!(task_row(&task)[1], "vm-start");
    }

    #[test]
    fn delete_with_snapshots_turns_a_schedule_off() {
        let on = json!({ "spec": { "snapshot_schedule": { "every": "daily", "keep": 7, "memory": false } } });
        assert!(schedule_is_on(&on));
        assert!(!schedule_is_on(
            &json!({ "spec": { "snapshot_schedule": null } })
        ));
        // 예약 필드가 없는(예약을 모르는) 서버
        assert!(!schedule_is_on(&json!({ "spec": {} })));
    }

    #[test]
    fn spec_update_retries_mismatch_and_busy() {
        use std::time::Duration;
        let mut r = SpecRetries::default();
        for _ in 0..3 {
            assert_eq!(r.next("changed (revision_mismatch)"), Some(Duration::ZERO));
        }
        assert_eq!(r.next("changed (revision_mismatch)"), None);
        // 바쁘면 1초마다 30번(30초)까지 기다린다.
        for _ in 0..30 {
            assert_eq!(
                r.next("VM web is busy (vm_busy)"),
                Some(Duration::from_secs(1))
            );
        }
        assert_eq!(r.next("VM web is busy (vm_busy)"), None);
        // 다른 오류는 다시 하지 않는다.
        let mut r = SpecRetries::default();
        assert_eq!(r.next("VM web not found (not_found)"), None);
        // 옛 노드가 남은 클러스터에서 실행 중인 VM의 HA 켜기는 서버의 409 문구를 그대로 보인다(계획 135).
        assert_eq!(
            r.next("cannot turn on HA for VM \"web\" while it is running until every node is upgraded; finish the upgrade or turn on HA while the VM is stopped (vm_running)"),
            None
        );
    }

    #[test]
    fn describes_the_schedule_and_its_last_error() {
        let vm = |schedule: Value, error: Value| json!({ "spec": { "snapshot_schedule": schedule }, "status": { "schedule_error": error } });
        assert_eq!(
            describe_schedule(&vm(Value::Null, Value::Null)),
            "schedule: off\n"
        );
        assert_eq!(
            describe_schedule(&vm(
                json!({ "every": "daily", "keep": 7, "memory": true }),
                Value::Null
            )),
            "schedule: daily, keep 7, with memory\n"
        );
        for (time, text) in [
            (json!({ "at": "18:00", "days": [] }), "daily at 18:00 UTC"),
            (
                json!({ "at": "18:00", "days": ["sun", "wed"] }),
                "daily on sun,wed at 18:00 UTC",
            ),
        ] {
            let schedule = json!({ "every": "daily", "keep": 7, "memory": false, "time": time });
            assert_eq!(
                describe_schedule(&vm(schedule, Value::Null)),
                format!("schedule: {text}, keep 7\n")
            );
        }
        // 마지막 예약 오류가 있으면 한 줄 더
        assert_eq!(
            describe_schedule(&vm(
                json!({ "every": "hourly", "keep": 1, "memory": false }),
                json!({ "code": "vm_busy", "message": "VM web is busy" })
            )),
            "schedule: hourly, keep 1\nlast error: vm_busy: VM web is busy\n"
        );
    }

    #[test]
    fn delete_with_snapshots_checks_everything_first() {
        let vm = |power: &str, phase: &str| json!({ "spec": { "power": power }, "status": { "phase": phase } });
        let snap = |name: &str, phase: &str| json!({ "spec": { "name": name }, "status": { "phase": phase } });
        let ready = [snap("a", "ready"), snap("b", "ready")];
        for (power, phase) in [("stopped", "stopped"), ("stopped", "failed")] {
            check_deletable("web", &vm(power, phase), &ready).unwrap();
        }
        // 서버의 VM 삭제 조건과 같다. 시작·정지 중도 지울 수 없다.
        for (power, phase) in [
            ("running", "running"),
            ("running", "stopped"),
            ("stopped", "running"),
            ("stopped", "stopping"),
            ("running", "starting"),
        ] {
            let err = check_deletable("web", &vm(power, phase), &ready).unwrap_err();
            assert!(
                err.to_string().contains("is not stopped"),
                "{power} {phase}: {err}"
            );
        }
        // 만드는 중인 스냅샷이 하나라도 있으면 지우지 않는다.
        let err = check_deletable(
            "web",
            &vm("stopped", "stopped"),
            &[snap("a", "ready"), snap("b", "pending")],
        )
        .unwrap_err();
        assert!(err.to_string().contains("snapshot b of VM web"), "{err}");
    }

    #[test]
    fn snapshot_list_is_a_tree_with_the_current_position() {
        let id = |n: u8| format!("01900000-0000-7000-8000-0000000000{n:02}");
        let snap = |n: u8, name: &str, parent: Option<u8>, memory: bool, description: &str| {
            json!({
                "id": id(n),
                "spec": { "name": name, "parent": parent.map(id), "memory": memory, "description": description },
                "status": { "phase": "ready", "created_at": 1_793_000_000 + u64::from(n) * 60 },
            })
        };
        let mut pending = snap(6, "new", Some(5), false, "");
        pending["status"] = json!({ "phase": "pending" });
        let mut auto = snap(7, "auto-20261026-0740", Some(2), false, "");
        auto["spec"]["scheduled"] = json!(true);
        // 순서를 섞어도 만든 차례로 놓는다. 목록에 없는 부모(4)는 뿌리로 본다.
        let items = [
            snap(3, "c", Some(1), false, ""),
            snap(2, "b", Some(1), true, ""),
            snap(1, "base", None, false, "clean install"),
            snap(5, "orphan", Some(4), true, ""),
            auto,
            pending,
        ];
        let rows = snapshot_rows(&items, Some(&id(2)));
        let mut out = Vec::new();
        table(&mut out, SNAPSHOT_HEADERS, &rows).unwrap();
        // 예약으로 만든 스냅샷은 SCHEDULED가 true다.
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "   NAME                      CREATED               MEMORY  SCHEDULED  DESCRIPTION\n\
             \x20  base                      2026-10-26 07:34 UTC  false   false      clean install\n\
             *  ├─ b                      2026-10-26 07:35 UTC  true    false\n\
             \x20  │  └─ auto-20261026-0740  2026-10-26 07:40 UTC  false   true\n\
             \x20  └─ c                      2026-10-26 07:36 UTC  false   false\n\
             \x20  orphan                    2026-10-26 07:38 UTC  true    false\n\
             \x20  └─ new                    pending               false   false\n"
        );
    }

    #[test]
    fn parses_pool_set() {
        let set = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "set", "nas"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Set(s),
                } => (s.pool.clone(), pool_set_body(&s), pool_set_summary(&s)),
                _ => unreachable!(),
            })
        };
        assert_eq!(
            set(&["--shared"]).unwrap(),
            ("nas".into(), json!({ "shared": true }), "shared".into())
        );
        assert_eq!(
            set(&["--no-shared"]).unwrap(),
            (
                "nas".into(),
                json!({ "shared": false }),
                "node-local".into()
            )
        );
        // 백업 표시는 따로 바꾸거나 공유 여부와 함께 바꾼다. 주지 않은 값은 보내지 않는다.
        assert_eq!(
            set(&["--backups", "true"]).unwrap(),
            (
                "nas".into(),
                json!({ "backups": true }),
                "backups on".into()
            )
        );
        assert_eq!(
            set(&["--no-shared", "--backups", "false"]).unwrap().1,
            json!({ "shared": false, "backups": false })
        );
        assert_eq!(
            set(&["--shared", "--backups", "false"]).unwrap().2,
            "shared, backups off"
        );
        // 하나는 꼭, 공유와 노드 로컬은 함께 못 준다, 백업은 true나 false
        assert!(set(&[]).is_err());
        assert!(set(&["--shared", "--no-shared"]).is_err());
        assert!(set(&["--backups"]).is_err());
        assert!(set(&["--backups", "yes"]).is_err());
        // 백업 잠금 정책(계획 78)은 그것만 줄 수도 있다.
        assert_eq!(
            set(&["--backup-lock-days", "30"]).unwrap(),
            (
                "nas".into(),
                json!({ "backup_lock_days": 30 }),
                "backups locked for 30 days".into()
            )
        );
        assert_eq!(
            set(&["--backups", "true", "--backup-lock-days", "7"])
                .unwrap()
                .2,
            "backups on, backups locked for 7 days"
        );
        // 확인(리뷰 1)은 정책과 함께만, 본문에는 넣지 않는다.
        assert_eq!(
            set(&["--backup-lock-days", "7", "--confirm", "nas"])
                .unwrap()
                .1,
            json!({ "backup_lock_days": 7 })
        );
        assert!(set(&["--shared", "--confirm", "nas"]).is_err());
        // 지울 때 지우기(계획 127-5)도 그것만 줄 수 있다.
        assert_eq!(
            set(&["--wipe-on-delete", "zero"]).unwrap(),
            (
                "nas".into(),
                json!({ "wipe_on_delete": "zero" }),
                "wipe on delete zero".into()
            )
        );
        assert_eq!(
            set(&["--wipe-on-delete", "none"]).unwrap().1,
            json!({ "wipe_on_delete": "none" })
        );
        assert!(set(&["--wipe-on-delete", "shred"]).is_err());
    }

    #[test]
    fn pool_create_marks_backup_pools() {
        let body = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "create", "bk"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                } => pool_create_body(*c),
                _ => unreachable!(),
            })
        };
        assert_eq!(
            body(&["--path", "/srv/bk", "--backups"]).unwrap()["spec"],
            json!({ "backend": { "kind": "dir", "path": "/srv/bk" }, "nodes": [], "backups": true })
        );
        assert_eq!(
            body(&["--nfs", "nas:/bk", "--backups"]).unwrap()["spec"]["backups"],
            json!(true)
        );
        // 백업 잠금 정책(계획 78)은 백업 풀에만
        assert_eq!(
            body(&["--path", "/srv/bk", "--backups", "--backup-lock-days", "14"]).unwrap()["spec"]
                ["backup_lock_days"],
            json!(14)
        );
        assert!(body(&["--path", "/srv/bk", "--backup-lock-days", "14"]).is_err());
        // 지울 때 지우기(계획 127-5): `none`(기본)은 보내지 않는다.
        assert_eq!(
            body(&["--lvm-thin", "vg0/tp", "--wipe-on-delete", "discard"]).unwrap()["spec"]["wipe_on_delete"],
            json!("discard")
        );
        assert!(
            body(&["--path", "/srv/bk", "--wipe-on-delete", "none"]).unwrap()["spec"]
                .get("wipe_on_delete")
                .is_none()
        );
        // 끈 풀은 보내지 않는다.
        assert!(body(&["--path", "/srv/bk"]).unwrap()["spec"]["backups"].is_null());
        // 블록 풀은 백업을 담지 못한다.
        for args in [
            &["--lvm-thin", "vg0/tp", "--backups"][..],
            &["--zfs", "tank/opl", "--backups"],
            &["--rbd", "rbd", "--backups"],
            &["--lvm-shared", "san", "--backups"],
        ] {
            assert!(body(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn describes_a_backup_pool() {
        let pool = json!({
            "name": "bk",
            "spec": { "backend": { "kind": "dir", "path": "/srv/bk" }, "backups": true }
        });
        assert_eq!(
            describe_pool(&pool),
            "pool: bk\nkind: dir\nlocation: /srv/bk\nshared: -\nbackups: true\n"
        );
    }

    #[test]
    fn parses_backup_commands() {
        let parse = |args: &[&str]| {
            let mut argv = vec!["oplctl", "backup"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Backup { cmd } => cmd,
                _ => unreachable!(),
            })
        };
        assert!(matches!(
            parse(&["create", "web", "--pool", "bk"]).unwrap(),
            BackupCmd::Create { vm, pool: Some(pool), store: None, name: None, incremental: false } if vm == "web" && pool == "bk"
        ));
        assert!(matches!(
            parse(&["create", "web", "--pool", "bk", "--incremental"]).unwrap(),
            BackupCmd::Create {
                incremental: true,
                ..
            }
        ));
        assert!(matches!(
            parse(&["create", "web", "--pool", "bk", "--name", "before-upgrade"]).unwrap(),
            BackupCmd::Create { name: Some(n), .. } if n == "before-upgrade"
        ));
        assert!(matches!(
            parse(&["list", "--vm", "web"]).unwrap(),
            BackupCmd::List { vm: Some(v) } if v == "web"
        ));
        assert!(matches!(
            parse(&["restore", "web-1", "--name", "web2", "--pool", "local", "--node", "n1"])
                .unwrap(),
            BackupCmd::Restore { backup, name: Some(name), pool, node: Some(node), live: false, wait: false, map, isolated: false }
                if backup == "web-1" && name == "web2" && pool == "local" && node == "n1"
                    && map == crate::media::RestoreMapArgs::default()
        ));
        assert!(matches!(
            parse(&["replicate", "web-1", "--remote", "dr", "--pool", "bk"]).unwrap(),
            BackupCmd::Replicate { backup, remote, pool, wait: false }
                if backup == "web-1" && remote == "dr" && pool == "bk"
        ));
        assert!(matches!(
            parse(&[
                "replicate",
                "web-1",
                "--remote",
                "dr",
                "--pool",
                "bk",
                "--wait"
            ])
            .unwrap(),
            BackupCmd::Replicate { wait: true, .. }
        ));
        // 복원 맵(계획 76 §3.3): `--network`·`--security-group`·`--ip`는 여러 번 준다.
        match parse(&[
            "restore",
            "web-1",
            "--name",
            "web2",
            "--pool",
            "local",
            "--network",
            "lan=dr-lan",
            "--network",
            "db=dr-db",
            "--security-group",
            "web=dr-web",
            "--ip",
            "0=10.0.0.5/24,gw=10.0.0.1",
            "--ip",
            "1=dhcp",
        ])
        .unwrap()
        {
            BackupCmd::Restore { map, .. } => {
                assert_eq!(
                    map.networks,
                    [
                        ("lan".to_string(), "dr-lan".to_string()),
                        ("db".to_string(), "dr-db".to_string())
                    ]
                );
                assert_eq!(
                    map.security_groups,
                    [("web".to_string(), "dr-web".to_string())]
                );
                assert_eq!(map.ips.len(), 2);
                assert!(map.ips[1].dhcp);
            }
            _ => panic!("not a restore"),
        }
        for args in [
            &[
                "restore",
                "web-1",
                "--name",
                "w",
                "--pool",
                "p",
                "--network",
                "lan",
            ][..],
            &[
                "restore", "web-1", "--name", "w", "--pool", "p", "--ip", "0=bad",
            ],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
        // 백업 풀과 복원의 새 이름·풀, 복제할 원격·풀은 꼭 준다.
        for args in [
            &["create", "web"][..],
            &["restore", "web-1", "--pool", "local"],
            &["restore", "web-1", "--name", "web2"],
            &["replicate", "web-1", "--pool", "bk"],
            &["replicate", "web-1", "--remote", "dr"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn backup_list_shows_the_vm_name_and_stored_size() {
        let ready = json!({
            "name": "web-20261104-030000",
            "spec": { "vm": "x", "vm_name": "web", "pool": "bk" },
            "status": {
                "phase": "ready", "created_at": 1_793_761_200,
                "disks": [
                    { "name": "disk0", "stored_bytes": 3u64 << 30 },
                    { "name": "disk1", "stored_bytes": 1u64 << 29 }
                ]
            }
        });
        assert_eq!(
            backup_row(&ready),
            [
                "web-20261104-030000",
                "web",
                "bk",
                "ready",
                "2026-11-04 03:00 UTC",
                "3.5GiB",
                "full",
                "-",
                "-",
                "-",
                "-",
                "-",
                "-"
            ]
        );
        // 만드는 중이거나 실패한 백업은 크기가 없다.
        let pending = json!({
            "name": "b", "spec": { "vm_name": "web", "pool": "bk" },
            "status": { "phase": "pending", "created_at": null, "disks": [] }
        });
        assert_eq!(backup_row(&pending)[3..6], ["pending", "-", "-"]);
        // 부모가 있으면 증분이고, 크기는 증분 파일만이다.
        let incr = json!({
            "name": "web-2", "spec": { "vm_name": "web", "pool": "bk", "incremental": true },
            "status": {
                "phase": "ready", "created_at": 1_793_761_200,
                "parent": "019a4f2c-1111-7000-8000-000000000000",
                "disks": [{ "name": "disk0", "stored_bytes": 1u64 << 20 }]
            }
        });
        assert_eq!(backup_row(&incr)[5..7], ["1.0MiB", "incr"]);
        // 증분을 청했어도 전체로 했으면 전체다.
        let full = json!({
            "name": "web-1", "spec": { "vm_name": "web", "pool": "bk", "incremental": true },
            "status": {
                "phase": "ready", "created_at": 1_793_761_200,
                "full_reason": "VM is stopped", "disks": []
            }
        });
        assert_eq!(backup_row(&full)[6], "full");
    }

    #[test]
    fn backup_chain_names_the_backups_from_the_full_one() {
        let backup = |id: &str, name: &str, parent: Option<&str>, bytes: u64| {
            json!({
                "id": id, "name": name,
                "status": { "phase": "ready", "parent": parent, "disks": [
                    { "name": "disk0", "stored_bytes": bytes },
                    { "name": "disk1", "stored_bytes": 1 }
                ] }
            })
        };
        let all = [
            backup("a", "full", None, 1000),
            backup("b", "incr-1", Some("a"), 100),
            backup("c", "incr-2", Some("b"), 10),
            backup("x", "other", None, 5),
        ];
        assert_eq!(
            backup_chain(&all[2], &all),
            json!({ "backups": ["full", "incr-1", "incr-2"], "stored_bytes": 1113 })
        );
        // 원격 사본: (원격, 풀)마다 체인에서 ready이고 사본 id가 있는 백업의 수
        let copy = |pool: &str, state: &str, backup: Option<&str>| json!({ "remote": "dr", "pool": pool, "state": state, "backup": backup, "at": 1 });
        let mut sent = all.clone();
        sent[0]["status"]["replicas"] = json!([
            copy("bk", "ready", Some("ra")),
            copy("other", "ready", Some("oa"))
        ]);
        sent[1]["status"]["replicas"] = json!([copy("bk", "ready", Some("rb"))]);
        sent[2]["status"]["replicas"] = json!([
            copy("bk", "copying", Some("rc")),
            copy("other", "ready", None)
        ]);
        assert_eq!(
            backup_chain(&sent[2], &sent),
            json!({
                "backups": ["full", "incr-1", "incr-2"], "stored_bytes": 1113,
                "replicas": [
                    { "remote": "dr", "pool": "bk", "progress": "2 of 3 copied" },
                    { "remote": "dr", "pool": "other", "progress": "1 of 3 copied" }
                ]
            })
        );
        // 기록이 이 백업의 실패 기록 하나뿐이어도(진행 중이 아니어도) 상태로 보인다.
        let mut failed = all.clone();
        failed[2]["status"]["replicas"] = json!([copy("bk", "failed", Some("rc"))]);
        assert_eq!(
            backup_chain(&failed[2], &failed),
            json!({
                "backups": ["full", "incr-1", "incr-2"], "stored_bytes": 1113,
                "replicas": [{ "remote": "dr", "pool": "bk", "progress": "0 of 3 copied" }]
            })
        );
        // 체인을 끝까지 따라가지 못하면 진행은 모른다.
        assert_eq!(
            backup_chain(&sent[2], &sent[1..]),
            json!({ "backups": ["a", "incr-1", "incr-2"] })
        );
        // 목록에 없는 조상은 id로 적고 멈춘다. 체인 크기는 모른다.
        assert_eq!(
            backup_chain(&all[2], &all[1..]),
            json!({ "backups": ["a", "incr-1", "incr-2"] })
        );
        // 다 만들지 않은 백업이 있으면 크기는 적지 않는다.
        let mut pending = all.clone();
        pending[0]["status"]["phase"] = json!("failed");
        assert_eq!(
            backup_chain(&pending[2], &pending),
            json!({ "backups": ["full", "incr-1", "incr-2"] })
        );
        // 잘못된 목록에서 고리를 이루어도 멈춘다. 전체 백업에 닿지 못했으므로 크기는 모른다.
        let mut ring = all.clone();
        ring[0]["status"]["parent"] = json!("c");
        assert_eq!(
            backup_chain(&ring[2], &ring),
            json!({ "backups": ["full", "incr-1", "incr-2"] })
        );
        // 고리면 사본 기록이 있어도 진행은 모른다.
        let mut ring = sent.clone();
        ring[0]["status"]["parent"] = json!("c");
        assert_eq!(
            backup_chain(&ring[2], &ring),
            json!({ "backups": ["full", "incr-1", "incr-2"] })
        );
    }

    /// `backup get`은 증분 백업에만 백업 목록으로 만든 `chain`을 붙인다.
    #[tokio::test]
    async fn backup_get_adds_the_chain_of_incremental_backups() {
        fn reply(path: &str) -> Value {
            let full = json!({ "id": "a", "name": "full", "status": { "phase": "ready",
                "disks": [{ "name": "disk0", "stored_bytes": 1000 }] } });
            let incr = json!({ "id": "b", "name": "incr", "status": { "phase": "ready",
                "parent": "a", "disks": [{ "name": "disk0", "stored_bytes": 10 }] } });
            match path {
                "/api/v1/backups/incr" => incr,
                "/api/v1/backups/full" => full,
                "/api/v1/backups" => json!({ "items": [full, incr] }),
                _ => json!({}),
            }
        }
        let get = |name: &'static str| async move {
            let (client, seen) = fake_api(reply).await;
            let mut out = Vec::new();
            backup(
                &client,
                BackupCmd::Get {
                    backup: name.into(),
                },
                false,
                &mut out,
            )
            .await
            .unwrap();
            let paths = seen.lock().unwrap().clone();
            (serde_json::from_slice::<Value>(&out).unwrap(), paths)
        };
        let (incr, paths) = get("incr").await;
        assert_eq!(
            incr["chain"],
            json!({ "backups": ["full", "incr"], "stored_bytes": 1010 })
        );
        assert_eq!(
            paths,
            [
                "GET /api/v1/backups/incr HTTP/1.1",
                "GET /api/v1/backups HTTP/1.1"
            ]
        );
        // 전체 백업에는 체인이 없고 목록도 읽지 않는다.
        let (full, paths) = get("full").await;
        assert!(full.get("chain").is_none(), "{full}");
        assert_eq!(paths, ["GET /api/v1/backups/full HTTP/1.1"]);
    }

    /// `backup create --incremental`은 `incremental`을 보내고 증분이 됐는지, 아니면 전체로 한 이유를
    /// 보인다. 청하지 않으면 보내지 않는다.
    #[tokio::test]
    async fn backup_create_reports_incremental_or_why_full() {
        let run = |reply: fn(&str) -> Value, name: Option<&'static str>, incremental: bool| async move {
            let (base, seen) = fake_api_bodies(reply).await;
            let client = Client::new(&base, None, None).unwrap();
            let mut out = Vec::new();
            backup_create(
                &client,
                "web",
                json!({ "pool": "bk" }),
                name.map(str::to_string),
                incremental,
                &mut out,
            )
            .await
            .unwrap();
            let seen = seen.lock().unwrap();
            let lines: Vec<String> = seen.iter().map(|r| r.line.clone()).collect();
            (String::from_utf8(out).unwrap(), lines, seen[0].body.clone())
        };
        fn task(path: &str) -> Option<Value> {
            match path {
                "/api/v1/vms/web/backups" => {
                    Some(json!({ "id": "t1", "spec": { "op": { "backup": "b1" } } }))
                }
                "/api/v1/tasks/t1" => {
                    Some(json!({ "id": "t1", "status": { "state": "succeeded" } }))
                }
                _ => None,
            }
        }

        let (out, lines, body) = run(
            |path| {
                task(path).unwrap_or_else(
                    || json!({ "id": "b1", "name": "web-1", "status": { "parent": "b0" } }),
                )
            },
            None,
            true,
        )
        .await;
        assert_eq!(out, "backup web-1 of vm web created (incremental)\n");
        assert_eq!(
            body,
            json!({ "pool": "bk", "name": null, "incremental": true })
        );
        assert_eq!(
            lines,
            [
                "POST /api/v1/vms/web/backups HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1",
                "GET /api/v1/backups/b1 HTTP/1.1"
            ]
        );

        let (out, _, _) = run(
            |path| {
                task(path).unwrap_or_else(|| {
                    json!({ "id": "b1", "name": "nightly", "status": { "full_reason": "VM is stopped" } })
                })
            },
            Some("nightly"),
            true,
        )
        .await;
        assert_eq!(
            out,
            "backup nightly of vm web created (full: VM is stopped)\n"
        );

        // 청하지 않고 이름을 주면 백업을 다시 읽지 않는다.
        let (out, lines, body) = run(|path| task(path).unwrap(), Some("nightly"), false).await;
        assert_eq!(out, "backup nightly of vm web created\n");
        assert_eq!(body, json!({ "pool": "bk", "name": "nightly" }));
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    #[test]
    fn backup_list_shows_the_origin_and_replicas() {
        // 원격에서 받은 사본은 보낸 클러스터와 원본 id 앞 8자
        let copy = json!({
            "name": "web-20261104-030000",
            "spec": {
                "vm_name": "web", "pool": "bk",
                "origin": {
                    "cluster": "prod", "ca_fingerprint": "sha256:aa",
                    "backup": "019a4f2c-1111-7000-8000-000000000000"
                }
            },
            "status": { "phase": "receiving", "created_at": 1_793_761_200, "disks": [] }
        });
        assert_eq!(backup_row(&copy)[7..9], ["prod/019a4f2c", "-"]);
        // 원격 사본마다 원격:상태
        let original = json!({
            "name": "web-20261104-030000",
            "spec": { "vm_name": "web", "pool": "bk" },
            "status": {
                "phase": "ready", "created_at": 1_793_761_200, "disks": [],
                "replicas": [
                    { "remote": "dr", "pool": "bk", "backup": "019a4f2c-1111-7000-8000-000000000000", "state": "ready", "at": 1 },
                    { "remote": "far", "pool": "bk", "state": "failed", "error": "boom", "at": 2 }
                ]
            }
        });
        assert_eq!(backup_row(&original)[7..9], ["-", "dr:ready,far:failed"]);
        // 저장소 백업(계획 68): 대상 `store:S`, base가 있으면 incr, 검증 결과
        let stored = json!({
            "name": "web-3", "spec": { "vm_name": "web", "store": "st" },
            "status": { "phase": "ready", "created_at": 1_793_761_200, "base": "019a4f2c-1111-7000-8000-000000000000",
                        "disks": [{ "name": "disk0", "stored_bytes": 4u64 << 20 }],
                        "verify": { "at": 1, "state": "failed", "bad_chunks": 1 } }
        });
        let row = backup_row(&stored);
        assert_eq!(row[2], "store:st");
        assert_eq!(row[6], "incr");
        assert_eq!(row[9], "failed");
    }

    /// 계획 108: BOOT는 마지막 부팅 검증 결과
    #[test]
    fn backup_rows_show_the_last_boot_check() {
        let mut b =
            json!({ "name": "b", "spec": { "pool": "bk" }, "status": { "phase": "ready" } });
        assert_eq!(backup_row_at(&b, 0)[12], "-");
        b["status"]["boot_check"] = json!({ "at": 1, "state": "failed", "wait": "agent",
                                            "detail": "VM stopped after 12s", "check": "x" });
        assert_eq!(backup_row_at(&b, 0)[12], "failed");
        assert_eq!(BACKUP_HEADERS.len(), backup_row_at(&b, 0).len());
    }

    /// 계획 108: `backup check`·`recovery-points --check`·`restore --isolated`의 인자
    #[test]
    fn recovery_check_arguments() {
        let parse = |args: &[&str]| {
            let mut argv = vec!["oplctl", "backup"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Backup { cmd } => cmd,
                _ => unreachable!(),
            })
        };
        let Ok(BackupCmd::Check { backup, args }) = parse(&[
            "check",
            "web-1",
            "--pool",
            "local",
            "--network",
            "lan=iso",
            "--wait",
            "running",
            "--timeout",
            "15m",
            "--settle",
            "30s",
            "--wait-done",
        ]) else {
            panic!("not a check");
        };
        assert_eq!(backup, "web-1");
        assert_eq!(
            args.body(std::slice::from_ref(&backup), false).unwrap(),
            json!({ "backups": ["web-1"], "pool": "local", "networks": { "lan": "iso" },
                    "wait": "running", "timeout_secs": 900, "settle_secs": 30 })
        );
        assert!(args.wait_done);
        let Ok(BackupCmd::RecoveryPoints {
            vm,
            before,
            check,
            count,
            ..
        }) = parse(&["recovery-points", "web", "--before", "2026-11-29T02:00:00Z"])
        else {
            panic!("not recovery-points");
        };
        assert_eq!(
            (vm.as_str(), before, check, count),
            ("web", Some(1_795_917_600), false, 3)
        );
        // --check에는 --pool, --count는 1~5이고 --check와 함께
        assert!(parse(&["recovery-points", "web", "--check"]).is_err());
        assert!(parse(&["recovery-points", "web", "--count", "2"]).is_err());
        assert!(
            parse(&[
                "recovery-points",
                "web",
                "--check",
                "--pool",
                "p",
                "--count",
                "6"
            ])
            .is_err()
        );
        assert!(matches!(
            parse(&[
                "recovery-points",
                "web",
                "--check",
                "--pool",
                "p",
                "--count",
                "5"
            ]),
            Ok(BackupCmd::RecoveryPoints {
                check: true,
                count: 5,
                ..
            })
        ));
        // 격리 복원: 이름은 서버가 정한다(`--name`과 함께 쓰면 오류), 라이브 복원과도 함께 쓰지 않는다.
        assert!(matches!(
            parse(&["restore", "web-1", "--pool", "p", "--isolated"]),
            Ok(BackupCmd::Restore {
                isolated: true,
                name: None,
                ..
            })
        ));
        assert!(
            parse(&[
                "restore",
                "web-1",
                "--pool",
                "p",
                "--isolated",
                "--name",
                "x"
            ])
            .is_err()
        );
        assert!(parse(&["restore", "web-1", "--pool", "p", "--isolated", "--live"]).is_err());
        assert!(
            parse(&["restore", "web-1", "--pool", "p"]).is_err(),
            "--name is needed"
        );
        let Ok(BackupCmd::Restore {
            backup,
            pool,
            node,
            map,
            ..
        }) = parse(&[
            "restore",
            "web-1",
            "--pool",
            "p",
            "--isolated",
            "--network",
            "lan=iso",
        ])
        else {
            panic!("not a restore");
        };
        assert_eq!(
            isolated_body(&backup, pool.clone(), node.clone(), &map).unwrap(),
            json!({ "backups": ["web-1"], "pool": "p", "networks": { "lan": "iso" }, "keep": true })
        );
        let mut with_ip = map.clone();
        with_ip.no_gpu = true;
        assert!(isolated_body(&backup, pool, node, &with_ip).is_err());
    }

    /// 계획 78: LOCKED는 지금 잠겼을 때만 끝나는 날(UTC), SUSPECT는 의심이면 yes·오탐으로 표시했으면 dismissed다.
    #[test]
    fn backup_rows_show_locks_and_suspicion() {
        let b = json!({
            "name": "web-1", "spec": { "vm_name": "web", "store": "st" },
            "status": { "phase": "ready", "created_at": 1_793_761_200, "disks": [],
                        "lock": { "until": 1_796_353_200u64, "source": "policy" },
                        "suspicion": { "at": 1, "change": 0.6, "ratio": 0.99, "baseline_change": 0.03,
                                       "baseline_ratio": 0.4, "reason": "62% of the disk changed" } }
        });
        assert_eq!(
            backup_row_at(&b, 1_793_761_300)[10..12],
            ["2026-12-04", "yes"]
        );
        // 끝난 잠금은 `-`(지울 수 있다)
        assert_eq!(backup_row_at(&b, 1_796_353_200)[10], "-");
        let mut dismissed = b.clone();
        dismissed["status"]["suspicion"]["dismissed_at"] = json!(5);
        dismissed["status"]["suspicion"]["dismissed_by"] = json!("admin");
        assert_eq!(backup_row_at(&dismissed, 0)[11], "dismissed");
        let plain =
            json!({ "name": "b", "spec": { "pool": "bk" }, "status": { "phase": "ready" } });
        assert_eq!(backup_row_at(&plain, 0)[10..12], ["-", "-"]);
    }

    /// 계획 78: `backup lock`은 --days나 --until 하나와 --confirm(백업 이름)이 있어야 하고, 이름이 다르면 보내지 않는다.
    #[tokio::test]
    async fn backup_lock_needs_the_name_and_sends_days_or_until() {
        let parse = |args: &[&str]| {
            let mut argv = vec!["oplctl", "backup", "lock", "b1"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Backup {
                    cmd:
                        BackupCmd::Lock {
                            days,
                            until,
                            confirm,
                            ..
                        },
                } => (days, until, confirm),
                _ => unreachable!(),
            })
        };
        assert_eq!(
            parse(&["--days", "30", "--confirm", "b1"]).unwrap(),
            (Some(30), None, "b1".into())
        );
        assert_eq!(
            parse(&["--until", "2026-12-30T00:00:00Z", "--confirm", "b1"])
                .unwrap()
                .1,
            Some(1_798_588_800)
        );
        assert!(parse(&["--days", "30"]).is_err());
        assert!(parse(&["--confirm", "b1"]).is_err());
        assert!(
            parse(&[
                "--days",
                "3",
                "--until",
                "2026-12-30T00:00:00Z",
                "--confirm",
                "b1"
            ])
            .is_err()
        );
        assert!(parse(&["--until", "tomorrow", "--confirm", "b1"]).is_err());

        let (client, seen) = crate::fake_api::fake_api(|_, _| {
            (
                200,
                json!({ "name": "b1", "status": { "phase": "ready",
                    "lock": { "until": 1_798_588_800u64, "source": "manual", "reason": "manual by admin" } } }),
            )
        })
        .await;
        let mut out = Vec::new();
        let e =
            crate::backup_store::backup_lock(&client, "b1", Some(30), None, "b2", false, &mut out)
                .await
                .unwrap_err();
        assert!(e.to_string().contains("does not match"), "{e}");
        assert!(seen.lock().unwrap().is_empty());
        crate::backup_store::backup_lock(&client, "b1", Some(30), None, "b1", false, &mut out)
            .await
            .unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen[0].line,
            "POST /api/v1/backups/b1/actions/lock HTTP/1.1"
        );
        assert_eq!(seen[0].body, json!({ "days": 30 }));
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "backup b1 is locked until 2026-12-30 00:00 UTC (manual by admin); nobody can delete it or shorten the lock before then\n"
        );
    }

    /// 계획 78: `backup dismiss-suspicion`
    #[tokio::test]
    async fn backup_dismiss_suspicion_posts_the_action() {
        let cli = Cli::try_parse_from(["oplctl", "backup", "dismiss-suspicion", "b1"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Backup {
                cmd: BackupCmd::DismissSuspicion { .. }
            }
        ));
        let (client, seen) = crate::fake_api::fake_api(|_, _| (200, json!({ "name": "b1" }))).await;
        let mut out = Vec::new();
        crate::backup_store::backup_dismiss_suspicion(&client, "b1", false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap()[0].line,
            "POST /api/v1/backups/b1/actions/dismiss-suspicion HTTP/1.1"
        );
        assert!(String::from_utf8(out).unwrap().contains("false positive"));
        // 서버의 거절(의심이 아님)은 그대로 오류다.
        let (client, _) = crate::fake_api::fake_api(|_, _| {
            (409, json!({ "code": "backup_not_suspicious", "message": "backup \"b1\" is not marked suspicious" }))
        })
        .await;
        let e =
            crate::backup_store::backup_dismiss_suspicion(&client, "b1", false, &mut Vec::new())
                .await
                .unwrap_err();
        assert!(e.to_string().contains("not marked suspicious"), "{e}");
    }

    /// `backup-job create`의 인자를 요청 본문으로
    fn backup_job_create(args: &[&str]) -> Result<Value, clap::Error> {
        let mut argv = vec!["oplctl", "backup-job", "create", "nightly"];
        argv.extend_from_slice(args);
        Cli::try_parse_from(argv).map(|cli| match cli.cmd {
            Cmd::BackupJob {
                cmd: BackupJobCmd::Create(c),
            } => backup_job_create_body(&c),
            _ => unreachable!(),
        })
    }

    #[test]
    fn backup_job_create_builds_the_spec() {
        assert_eq!(
            backup_job_create(&[
                "--pool",
                "bk",
                "--label",
                "tier=prod",
                "--label",
                "env=a=b",
                "--at",
                "03:00",
                "--days",
                "mon,wed",
                "--keep-last",
                "2",
                "--keep-weekly",
                "4",
            ])
            .unwrap(),
            json!({
                "name": "nightly",
                "spec": {
                    "vms": { "labels": { "tier": "prod", "env": "a=b" } },
                    "pool": "bk",
                    "schedule": { "at": "03:00", "days": ["mon", "wed"] },
                    "keep": { "last": 2, "daily": 0, "weekly": 4, "monthly": 0 },
                    "enabled": true
                }
            })
        );
        // 요일을 주지 않으면 매일, 보존 규칙을 주지 않으면 모두 0(지우지 않음)
        let all =
            backup_job_create(&["--pool", "bk", "--all", "--at", "00:00", "--disabled"]).unwrap();
        assert_eq!(all["spec"]["vms"], json!({ "all": true }));
        assert_eq!(
            all["spec"]["schedule"],
            json!({ "at": "00:00", "days": [] })
        );
        assert_eq!(
            all["spec"]["keep"],
            json!({ "last": 0, "daily": 0, "weekly": 0, "monthly": 0 })
        );
        assert_eq!(all["spec"]["enabled"], json!(false));
        // 복제하지 않으면 `replicate`를 보내지 않는다.
        assert!(all["spec"].get("replicate").is_none(), "{all}");
        assert_eq!(
            backup_job_create(&[
                "--pool",
                "bk",
                "--all",
                "--at",
                "03:00",
                "--replicate",
                "dr/bk"
            ])
            .unwrap()["spec"]["replicate"],
            json!({ "remote": "dr", "pool": "bk" })
        );
        assert_eq!(
            backup_job_create(&["--pool", "bk", "--vm", "web", "--vm", "db", "--at", "03:00"])
                .unwrap()["spec"]["vms"],
            json!({ "names": ["web", "db"] })
        );
        // 전체 백업 주기는 주었을 때만 보낸다.
        assert!(all["spec"].get("full_every").is_none(), "{all}");
        assert_eq!(
            backup_job_create(&[
                "--pool",
                "bk",
                "--all",
                "--at",
                "03:00",
                "--full-every",
                "6"
            ])
            .unwrap()["spec"]["full_every"],
            json!(6)
        );
        // VM 고르기는 셋 중 꼭 하나, 풀과 시각은 꼭, 라벨은 KEY=VALUE, 요일은 mon..sun
        for args in [
            &["--pool", "bk", "--at", "03:00"][..],
            &["--pool", "bk", "--all", "--vm", "web", "--at", "03:00"],
            &[
                "--pool", "bk", "--vm", "web", "--label", "a=b", "--at", "03:00",
            ],
            &["--all", "--at", "03:00"],
            &["--pool", "bk", "--all"],
            &["--pool", "bk", "--label", "tier", "--at", "03:00"],
            &["--pool", "bk", "--label", "=prod", "--at", "03:00"],
            &["--pool", "bk", "--all", "--at", "03:00", "--days", "monday"],
            &[
                "--pool",
                "bk",
                "--all",
                "--at",
                "03:00",
                "--keep-last",
                "-1",
            ],
            // 복제 대상은 REMOTE/POOL
            &[
                "--pool",
                "bk",
                "--all",
                "--at",
                "03:00",
                "--replicate",
                "dr",
            ],
            &[
                "--pool",
                "bk",
                "--all",
                "--at",
                "03:00",
                "--replicate",
                "dr/",
            ],
            &[
                "--pool",
                "bk",
                "--all",
                "--at",
                "03:00",
                "--replicate",
                "/bk",
            ],
            &[
                "--pool",
                "bk",
                "--all",
                "--at",
                "03:00",
                "--replicate",
                "dr/bk/x",
            ],
        ] {
            assert!(backup_job_create(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn backup_job_set_changes_only_what_is_given() {
        let current = json!({
            "name": "nightly",
            "revision": 9,
            "spec": {
                "vms": { "all": true }, "pool": "bk",
                "schedule": { "at": "03:00", "days": ["sat"] },
                "keep": { "last": 2, "daily": 7, "weekly": 0, "monthly": 0 },
                "enabled": true
            }
        });
        let set = |args: &[&str]| {
            let mut argv = vec!["oplctl", "backup-job", "set", "nightly"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::BackupJob {
                    cmd: BackupJobCmd::Set(s),
                } => backup_job_set_body(&s, &current),
                _ => unreachable!(),
            })
        };
        assert_eq!(
            set(&["--enabled", "false"]).unwrap(),
            json!({ "enabled": false })
        );
        assert_eq!(
            set(&["--vm", "web", "--pool", "bk2"]).unwrap(),
            json!({ "vms": { "names": ["web"] }, "pool": "bk2" })
        );
        // 일정과 보존 규칙은 통째로 바뀌므로 주지 않은 부분은 지금 값을 보낸다.
        assert_eq!(
            set(&["--at", "04:30"]).unwrap(),
            json!({ "schedule": { "at": "04:30", "days": ["sat"] } })
        );
        assert_eq!(
            set(&["--days", "sun,mon"]).unwrap(),
            json!({ "schedule": { "at": "03:00", "days": ["sun", "mon"] } })
        );
        assert_eq!(
            set(&["--keep-monthly", "6", "--keep-last", "1"]).unwrap(),
            json!({ "keep": { "last": 1, "daily": 7, "weekly": 0, "monthly": 6 } })
        );
        // 복제는 대상을 주면 바꾸고 --no-replicate면 null(끔)
        assert_eq!(
            set(&["--replicate", "dr/bk"]).unwrap(),
            json!({ "replicate": { "remote": "dr", "pool": "bk" } })
        );
        assert_eq!(
            set(&["--no-replicate"]).unwrap(),
            json!({ "replicate": null })
        );
        // 0이면 늘 전체로 돌아간다.
        assert_eq!(
            set(&["--full-every", "6"]).unwrap(),
            json!({ "full_every": 6 })
        );
        assert_eq!(
            set(&["--full-every", "0"]).unwrap(),
            json!({ "full_every": 0 })
        );
        // 바꿀 것은 꼭 하나, VM 고르기는 하나만, 사용 여부는 true나 false, 복제는 켜거나 끄거나
        for args in [
            &[][..],
            &["--all", "--vm", "web"],
            &["--enabled"],
            &["--enabled", "yes"],
            &["--replicate", "dr/bk", "--no-replicate"],
            &["--replicate", "dr"],
            &["--full-every", "-1"],
        ] {
            assert!(set(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn backup_job_list_shows_the_schedule_and_runs() {
        let job = json!({
            "name": "nightly",
            "spec": {
                "vms": { "labels": { "env": "a", "tier": "prod" } }, "pool": "bk",
                "schedule": { "at": "03:00", "days": ["mon", "wed"] },
                "keep": { "last": 2, "daily": 0, "weekly": 4, "monthly": 0 },
                "enabled": true
            },
            "status": {
                "next_run": 1_793_761_200, "run": null,
                "last_run": { "started_at": 1_793_674_800, "finished_at": 1_793_675_100, "ok": 3, "failed": 1 },
                "errors": [{ "vm": "db", "error": "boom" }]
            }
        });
        assert_eq!(
            backup_job_row(&job),
            [
                "nightly",
                "bk",
                "env=a,tier=prod",
                "mon,wed 03:00 UTC",
                "last=2,weekly=4",
                "true",
                "2026-11-04 03:00 UTC",
                "2026-11-03 03:05 UTC (3 ok, 1 failed)"
            ]
        );
        // 매일, 보존 규칙 없음, 진행 중
        let mut running = job.clone();
        running["spec"]["vms"] = json!({ "names": ["web", "db"] });
        running["spec"]["schedule"]["days"] = json!([]);
        running["spec"]["keep"] = json!({ "last": 0, "daily": 0, "weekly": 0, "monthly": 0 });
        running["status"]["run"] = json!({ "started_at": 1, "queue": [], "backups": [] });
        assert_eq!(
            backup_job_row(&running)[2..],
            [
                "web,db",
                "daily 03:00 UTC",
                "all",
                "true",
                "2026-11-04 03:00 UTC",
                "running"
            ]
        );
        // 끈 작업은 다음 실행이 없고, 한 번도 돌지 않았으면 마지막 실행도 없다.
        let mut off = job.clone();
        off["spec"]["vms"] = json!({ "all": true });
        off["spec"]["enabled"] = json!(false);
        off["status"]["last_run"] = Value::Null;
        assert_eq!(backup_job_row(&off)[2], "all");
        assert_eq!(backup_job_row(&off)[5..], ["false", "-", "-"]);
        // 증분 백업 작업은 전체 백업 주기를 함께 보인다(0은 늘 전체).
        let mut incremental = job.clone();
        incremental["spec"]["full_every"] = json!(6);
        assert_eq!(
            backup_job_row(&incremental)[3],
            "mon,wed 03:00 UTC, full every 6"
        );
        incremental["spec"]["full_every"] = json!(0);
        assert_eq!(backup_job_row(&incremental)[3], "mon,wed 03:00 UTC");
    }

    #[test]
    fn parses_pool_create_commands() {
        let create = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "create", "nas"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                } => (c.path, c.nfs, c.nfs_options, c.shared),
                _ => unreachable!(),
            })
        };
        let nfs = |server: &str, export: &str| NfsSource {
            server: server.into(),
            export: export.into(),
        };
        assert_eq!(
            create(&["--path", "/srv/pool"]).unwrap(),
            (Some(PathBuf::from("/srv/pool")), None, None, false)
        );
        // 디렉터리 풀은 공유 스토리지(밖에서 마운트한 공유 디렉터리)라고 적을 수 있다.
        assert!(create(&["--path", "/mnt/shared", "--shared"]).unwrap().3);
        assert_eq!(
            create(&["--nfs", "nas.lan:/srv/vm", "--nfs-options", "vers=4.2,hard"]).unwrap(),
            (
                None,
                Some(nfs("nas.lan", "/srv/vm")),
                Some("vers=4.2,hard".into()),
                false
            )
        );
        // IPv6는 대괄호로 감싼다.
        assert_eq!(
            create(&["--nfs", "[fd00::1]:/srv/vm"]).unwrap().1,
            Some(nfs("fd00::1", "/srv/vm"))
        );
        // 둘 중 하나만, 옵션은 --nfs와 함께, 내보내기는 절대 경로, NFS 풀은 늘 공유라 --shared가 없다
        for args in [
            &[][..],
            &["--nfs", "nas:/srv/vm", "--shared"],
            &["--shared"],
            &["--path", "/srv/pool", "--nfs", "nas:/srv/vm"],
            &["--path", "/srv/pool", "--nfs-options", "hard"],
            &["--nfs", "nas"],
            &["--nfs", "nas:srv"],
            &["--nfs", ":/srv"],
            &["--nfs", "fd00::1:/srv"],
            &["--nfs", "[fd00::1/srv"],
        ] {
            assert!(create(args).is_err(), "{args:?}");
        }
    }

    /// 브리지와 VXLAN 중 정확히 하나. VLAN은 브리지와, MTU는 VXLAN과만. 주지 않은 값은 보내지 않는다.
    #[test]
    fn parses_network_create() {
        let create = |args: &[&str]| {
            let mut argv = vec!["oplctl", "network", "create", "lan"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Network {
                    cmd: NetworkCmd::Create(c),
                } => network_create_body(&c),
                _ => unreachable!(),
            })
        };
        assert_eq!(
            create(&["--bridge", "vmbr0"]).unwrap(),
            json!({ "name": "lan", "spec": { "bridge": "vmbr0" } })
        );
        assert_eq!(
            create(&["--bridge", "vmbr0", "--vlan", "10"]).unwrap(),
            json!({ "name": "lan", "spec": { "bridge": "vmbr0", "vlan": 10 } })
        );
        assert_eq!(
            create(&["--vxlan", "100"]).unwrap(),
            json!({ "name": "lan", "spec": { "vxlan": { "vni": 100 } } })
        );
        assert_eq!(
            create(&["--vxlan", "100", "--mtu", "1400"]).unwrap(),
            json!({ "name": "lan", "spec": { "vxlan": { "vni": 100 }, "mtu": 1400 } })
        );
        assert_eq!(
            create(&["--sdn"]).unwrap(),
            json!({ "name": "lan", "spec": { "sdn": {} } })
        );
        assert_eq!(
            create(&[
                "--sdn",
                "--mtu",
                "1400",
                "--subnet",
                "10.0.0.0/24,dns=10.0.0.53"
            ])
            .unwrap(),
            json!({ "name": "lan", "spec": { "sdn": {}, "mtu": 1400,
                "subnets": [{ "cidr": "10.0.0.0/24", "dns_servers": ["10.0.0.53"] }] } })
        );
        for args in [
            &[][..],
            &["--bridge", "vmbr0", "--vxlan", "100"],
            &["--vxlan", "100", "--vlan", "10"],
            &["--bridge", "vmbr0", "--mtu", "1400"],
            &["--vlan", "10"],
            &["--mtu", "1400"],
            &["--vxlan", "-1"],
            &["--sdn", "--vxlan", "100"],
            &["--sdn", "--vlan", "10"],
            &["--sdn", "--subnet", "10.0.0.0/24,bad=1"],
            &["--zone", "lan", "--bridge", "vmbr0"],
            &["--zone", "lan", "--vlan", "10"],
            &["--tag", "10", "--bridge", "vmbr0"],
        ] {
            assert!(create(args).is_err(), "{args:?}");
        }
        // 계획 107: 영역 꼴(spec에는 서브넷·MTU만), 커널 네트워크 서브넷
        assert_eq!(
            create(&["--zone", "bridge-vmbr0", "--tag", "20"]).unwrap(),
            json!({ "name": "lan", "zone": "bridge-vmbr0", "tag": 20, "spec": {} })
        );
        assert_eq!(
            create(&[
                "--zone",
                "vxlan",
                "--subnet",
                "10.9.0.0/24,static,gw=10.9.0.1,dns=10.9.0.53"
            ])
            .unwrap(),
            json!({ "name": "lan", "zone": "vxlan", "spec": { "subnets": [{
                "cidr": "10.9.0.0/24", "dhcp": false, "gateway": "10.9.0.1", "dns_servers": ["10.9.0.53"]
            }] } })
        );
        assert_eq!(
            create(&["--bridge", "vmbr0", "--subnet", "192.168.0.0/24,dhcp"]).unwrap(),
            json!({ "name": "lan", "spec": { "bridge": "vmbr0",
                "subnets": [{ "cidr": "192.168.0.0/24", "dhcp": true }] } })
        );
    }

    /// 영역, 종류, 붙는 브리지(VXLAN은 관리 이름), VLAN이나 VNI, VXLAN MTU(없으면 기본값), 서브넷(커널 네트워크도)
    #[test]
    fn network_list_shows_kind_bridge_and_mtu() {
        let zones = std::collections::BTreeMap::from([
            ("bridge/vmbr0".to_string(), "bridge-vmbr0".to_string()),
            ("vxlan".to_string(), "vxlan".to_string()),
        ]);
        let rows: Vec<_> = [
            json!({ "name": "lan", "spec": { "bridge": "vmbr0", "subnets": [{ "cidr": "10.1.0.0/24" }] } }),
            json!({ "name": "dmz", "spec": { "bridge": "vmbr0", "vlan": 20 } }),
            json!({ "name": "ov", "spec": { "vxlan": { "vni": 100 } } }),
            json!({ "name": "jumbo", "spec": { "vxlan": { "vni": 7 }, "mtu": 8950 } }),
            json!({ "name": "t", "spec": { "sdn": {}, "subnets": [
                { "cidr": "10.0.0.0/24" }, { "cidr": "fd00::/64", "dhcp": false }
            ] } }),
        ]
        .iter()
        .map(|n| network_row(n, &zones))
        .collect();
        let mut out = Vec::new();
        table(&mut out, NETWORK_HEADERS, &rows).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME   ZONE          TYPE    BRIDGE   VLAN/VNI  MTU   SUBNETS\n\
             lan    bridge-vmbr0  bridge  vmbr0    -         -     10.1.0.0/24\n\
             dmz    bridge-vmbr0  bridge  vmbr0    20        -     -\n\
             ov     vxlan         vxlan   oplv100  100       1450  -\n\
             jumbo  vxlan         vxlan   oplv7    7         8950  -\n\
             t      -             sdn     br-int   -         1442  10.0.0.0/24,fd00::/64\n"
        );
    }

    #[test]
    fn parses_lvm_thin_pool_create() {
        let create = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "create", "fast"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                } => c.lvm_thin,
                _ => unreachable!(),
            })
        };
        assert_eq!(
            create(&["--lvm-thin", "vg0/tp"]).unwrap(),
            Some(LvmThinSource {
                vg: "vg0".into(),
                thinpool: "tp".into()
            })
        );
        // 다른 종류·--shared와 함께 못 쓰고, VG와 thin pool이 모두 있어야 한다
        for args in [
            &["--lvm-thin", "vg0/tp", "--path", "/srv/pool"][..],
            &["--lvm-thin", "vg0/tp", "--nfs", "nas:/srv/vm"],
            &["--lvm-thin", "vg0/tp", "--shared"],
            &["--lvm-thin", "vg0/tp", "--nfs-options", "hard"],
            &["--lvm-thin", "vg0"],
            &["--lvm-thin", "/tp"],
            &["--lvm-thin", "vg0/"],
            &["--lvm-thin", "vg0/tp/x"],
        ] {
            assert!(create(args).is_err(), "{args:?}");
        }
        // 종류(--path, --nfs, --lvm-thin, --zfs, --rbd, --lvm-shared) 중 하나가 있어야 한다.
        let err = create(&[]).expect_err("a pool kind is required");
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
        let msg = err.to_string();
        for kind in [
            "--path",
            "--nfs",
            "--lvm-thin",
            "--zfs",
            "--rbd",
            "--lvm-shared",
        ] {
            assert!(msg.contains(kind), "{msg}");
        }
        assert!(create(&["--node", "a"]).is_err());
        assert!(create(&["--path", "/srv/p"]).is_ok());
        assert!(create(&["--nfs", "nas:/srv/vm"]).is_ok());
    }

    #[test]
    fn parses_zfs_pool_create() {
        let create = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "create", "fast"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                } => c.zfs,
                _ => unreachable!(),
            })
        };
        assert_eq!(
            create(&["--zfs", "tank/opl"]).unwrap(),
            Some("tank/opl".to_string())
        );
        assert_eq!(
            create(&["--zfs", "tank"]).unwrap(),
            Some("tank".to_string())
        );
        // 다른 종류·--shared와 함께 못 쓴다. 데이터셋 이름의 검사는 API가 한다.
        for args in [
            &["--zfs", "tank/opl", "--path", "/srv/pool"][..],
            &["--zfs", "tank/opl", "--nfs", "nas:/srv/vm"],
            &["--zfs", "tank/opl", "--nfs-options", "hard"],
            &["--zfs", "tank/opl", "--lvm-thin", "vg0/tp"],
            &["--zfs", "tank/opl", "--shared"],
            &["--zfs"],
        ] {
            assert!(create(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn parses_rbd_pool_create() {
        let create = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "create", "ceph"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                } => (c.rbd, c.rbd_user, c.rbd_conf),
                _ => unreachable!(),
            })
        };
        let rbd = |pool: &str, namespace: Option<&str>| RbdSource {
            pool: pool.into(),
            namespace: namespace.map(Into::into),
        };
        assert_eq!(
            create(&["--rbd", "rbd"]).unwrap(),
            (Some(rbd("rbd", None)), None, None)
        );
        assert_eq!(
            create(&[
                "--rbd",
                "rbd/opl",
                "--rbd-user",
                "opl",
                "--rbd-conf",
                "/etc/ceph/opl.conf"
            ])
            .unwrap(),
            (
                Some(rbd("rbd", Some("opl"))),
                Some("opl".into()),
                Some("/etc/ceph/opl.conf".into())
            )
        );
        // 다른 종류·--shared(늘 공유)와 함께 못 쓰고, 사용자·conf는 --rbd와 함께만 쓴다.
        // 이름 규칙의 나머지 검사는 API가 한다.
        for args in [
            &["--rbd", "rbd", "--path", "/srv/pool"][..],
            &["--rbd", "rbd", "--nfs", "nas:/srv/vm"],
            &["--rbd", "rbd", "--nfs-options", "hard"],
            &["--rbd", "rbd", "--lvm-thin", "vg0/tp"],
            &["--rbd", "rbd", "--zfs", "tank/opl"],
            &["--rbd", "rbd", "--shared"],
            &["--path", "/srv/pool", "--rbd-user", "opl"],
            &["--path", "/srv/pool", "--rbd-conf", "/etc/ceph/ceph.conf"],
            &["--rbd"],
            &["--rbd", ""],
            &["--rbd", "/opl"],
            &["--rbd", "rbd/"],
            &["--rbd", "rbd/opl/x"],
        ] {
            assert!(create(args).is_err(), "{args:?}");
        }
    }

    /// `pool create`가 보내는 요청 본문. RBD 풀은 네임스페이스·사용자·conf를 담고 `shared`는 적지
    /// 않는다.
    #[test]
    fn pool_create_sends_the_backend() {
        let body = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "create", "ceph"];
            argv.extend_from_slice(args);
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                } => pool_create_body(*c),
                _ => unreachable!(),
            }
        };
        let args = [
            "--rbd",
            "rbd/opl",
            "--rbd-user",
            "opl",
            "--rbd-conf",
            "/etc/ceph/x.conf",
        ];
        assert_eq!(
            body(&args),
            json!({
                "name": "ceph",
                "spec": {
                    "backend": {
                        "kind": "rbd", "pool": "rbd", "namespace": "opl",
                        "user": "opl", "conf": "/etc/ceph/x.conf"
                    },
                    "nodes": []
                }
            })
        );
        assert_eq!(
            body(&["--rbd", "rbd", "--node", "n1"])["spec"],
            json!({
                "backend": {
                    "kind": "rbd", "pool": "rbd", "namespace": null, "user": null, "conf": null
                },
                "nodes": ["n1"]
            })
        );
    }

    #[test]
    fn creates_a_cephfs_pool() {
        let create = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "create", "files"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                } => pool_create_body(*c),
                _ => unreachable!(),
            })
        };
        assert_eq!(
            create(&["--cephfs", "files"]).unwrap()["spec"],
            json!({
                "backend": {
                    "kind": "cephfs", "fs": "files", "path": null, "user": null, "conf": null
                },
                "nodes": []
            })
        );
        assert_eq!(
            create(&[
                "--cephfs",
                "files:/vms",
                "--cephfs-user",
                "opl",
                "--cephfs-conf",
                "/etc/ceph/x.conf",
                "--backups"
            ])
            .unwrap()["spec"],
            json!({
                "backend": {
                    "kind": "cephfs", "fs": "files", "path": "/vms",
                    "user": "opl", "conf": "/etc/ceph/x.conf"
                },
                "nodes": [],
                "backups": true
            })
        );
        // 다른 종류·--shared(항상 공유)와 함께 사용할 수 없고, 사용자·conf는 --cephfs와 함께만 사용한다.
        for args in [
            &["--cephfs", "files", "--path", "/srv/pool"][..],
            &["--cephfs", "files", "--nfs", "nas:/srv/vm"],
            &["--cephfs", "files", "--rbd", "rbd"],
            &["--cephfs", "files", "--rbd-user", "opl"],
            &["--cephfs", "files", "--lvm-shared", "san"],
            &["--cephfs", "files", "--shared"],
            &["--path", "/srv/pool", "--cephfs-user", "opl"],
            &[
                "--path",
                "/srv/pool",
                "--cephfs-conf",
                "/etc/ceph/ceph.conf",
            ],
            &["--cephfs"],
            &["--cephfs", ""],
            &["--cephfs", ":/vms"],
            &["--cephfs", "files:vms"],
        ] {
            assert!(create(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn parses_lvm_shared_pool_create() {
        let create = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "create", "san"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                } => (c.lvm_shared, c.iscsi_portal, c.iscsi_target),
                _ => unreachable!(),
            })
        };
        assert_eq!(
            create(&["--lvm-shared", "san"]).unwrap(),
            (Some("san".into()), None, None)
        );
        assert_eq!(
            create(&[
                "--lvm-shared",
                "san",
                "--iscsi-portal",
                "10.0.0.5:3260",
                "--iscsi-target",
                "iqn.2003-01.org.example:san"
            ])
            .unwrap(),
            (
                Some("san".into()),
                Some("10.0.0.5:3260".into()),
                Some("iqn.2003-01.org.example:san".into())
            )
        );
        // 다른 종류·--shared(늘 공유)와 함께 못 쓰고, 포털·타깃은 --lvm-shared와 함께, 둘이 함께
        // 쓴다. 이름 규칙의 검사는 API가 한다.
        for args in [
            &["--lvm-shared", "san", "--path", "/srv/pool"][..],
            &["--lvm-shared", "san", "--nfs", "nas:/srv/vm"],
            &["--lvm-shared", "san", "--nfs-options", "hard"],
            &["--lvm-shared", "san", "--lvm-thin", "vg0/tp"],
            &["--lvm-shared", "san", "--zfs", "tank/opl"],
            &["--lvm-shared", "san", "--rbd", "rbd"],
            &["--lvm-shared", "san", "--rbd-user", "opl"],
            &["--lvm-shared", "san", "--shared"],
            &["--lvm-shared", "san", "--iscsi-portal", "nas"],
            &[
                "--lvm-shared",
                "san",
                "--iscsi-target",
                "iqn.2003-01.org.example:san",
            ],
            &[
                "--path",
                "/srv/pool",
                "--iscsi-portal",
                "nas",
                "--iscsi-target",
                "iqn.2003-01.org.example:san",
            ],
            &["--lvm-shared"],
        ] {
            assert!(create(args).is_err(), "{args:?}");
        }
    }

    /// 공유 LVM 풀은 VG와 iSCSI 타깃(없으면 null)을 담고 `shared`는 적지 않는다.
    #[test]
    fn pool_create_sends_the_lvm_shared_backend() {
        let body = |args: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "create", "san"];
            argv.extend_from_slice(args);
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                } => pool_create_body(*c),
                _ => unreachable!(),
            }
        };
        assert_eq!(
            body(&[
                "--lvm-shared",
                "san",
                "--iscsi-portal",
                "[fd00::5]:3260",
                "--iscsi-target",
                "iqn.2003-01.org.example:san"
            ]),
            json!({
                "name": "san",
                "spec": {
                    "backend": {
                        "kind": "lvm-shared", "vg": "san",
                        "iscsi": { "portal": "[fd00::5]:3260", "target": "iqn.2003-01.org.example:san" }
                    },
                    "nodes": []
                }
            })
        );
        assert_eq!(
            body(&["--lvm-shared", "san", "--node", "n1"])["spec"],
            json!({
                "backend": { "kind": "lvm-shared", "vg": "san", "iscsi": null },
                "nodes": ["n1"]
            })
        );
    }

    /// 계획 91: 추가 포털은 본문에, CHAP 비밀은 파일·표준 입력 한 줄로만(인자로 받지 않음). `pool set`은 CHAP 통째·끄기·포털 목록.
    #[test]
    fn pool_chap_and_extra_portals() {
        let parse = |argv: &[&str]| Cli::try_parse_from(argv).map(|cli| cli.cmd);
        let create = |extra: &[&str]| {
            let mut argv = vec![
                "oplctl",
                "pool",
                "create",
                "san",
                "--lvm-shared",
                "san",
                "--iscsi-portal",
                "10.0.0.5",
                "--iscsi-target",
                "iqn.2003-01.org.example:san",
            ];
            argv.extend_from_slice(extra);
            match parse(&argv) {
                Ok(Cmd::Pool {
                    cmd: PoolCmd::Create(c),
                }) => Ok(c),
                Ok(_) => unreachable!(),
                Err(e) => Err(e),
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("chap");
        std::fs::write(&secret, "Node-Chap-S3cret\n").unwrap();
        let mutual = dir.path().join("mutual");
        std::fs::write(&mutual, "Target-Chap-S3cret").unwrap();
        let (secret, mutual) = (secret.to_str().unwrap(), mutual.to_str().unwrap());
        let c = create(&[
            "--iscsi-extra-portal",
            "10.0.1.5",
            "--iscsi-extra-portal",
            "10.0.2.5",
            "--chap-user",
            "node",
            "--chap-secret-file",
            secret,
            "--mutual-chap-user",
            "san",
            "--mutual-chap-secret-file",
            mutual,
        ])
        .unwrap();
        assert_eq!(
            chap_body(&c.chap, &mut std::io::empty()).unwrap(),
            Some(json!({ "user": "node", "secret": "Node-Chap-S3cret",
                         "mutual": { "user": "san", "secret": "Target-Chap-S3cret" } }))
        );
        assert_eq!(
            pool_create_body(*c)["spec"]["backend"]["iscsi"],
            json!({ "portal": "10.0.0.5", "target": "iqn.2003-01.org.example:san",
                    "portals": ["10.0.1.5", "10.0.2.5"] })
        );
        let c = create(&["--chap-user", "node", "--chap-secret-stdin"]).unwrap();
        let mut input = std::io::Cursor::new("From-Stdin-S3cret\r\nrest\n");
        assert_eq!(
            chap_body(&c.chap, &mut input).unwrap(),
            Some(json!({ "user": "node", "secret": "From-Stdin-S3cret" }))
        );
        // 비밀 없는 사용자·상호 비밀 없는 상호 사용자는 실패, CHAP 없으면 없음
        let c = create(&["--chap-user", "node"]).unwrap();
        assert!(chap_body(&c.chap, &mut std::io::empty()).is_err());
        let c = create(&[
            "--chap-user",
            "node",
            "--chap-secret-file",
            secret,
            "--mutual-chap-user",
            "san",
        ])
        .unwrap();
        assert!(chap_body(&c.chap, &mut std::io::empty()).is_err());
        assert_eq!(
            chap_body(&create(&[]).unwrap().chap, &mut std::io::empty()).unwrap(),
            None
        );
        for bad in [
            &["--chap-secret-file", secret][..],
            &["--mutual-chap-user", "san"],
            &[
                "--chap-user",
                "u",
                "--chap-secret-file",
                secret,
                "--chap-secret-stdin",
            ],
            &["--chap-secret", "plain"],
        ] {
            assert!(create(bad).is_err(), "{bad:?}");
        }

        let set = |extra: &[&str]| {
            let mut argv = vec!["oplctl", "pool", "set", "san"];
            argv.extend_from_slice(extra);
            match parse(&argv) {
                Ok(Cmd::Pool {
                    cmd: PoolCmd::Set(s),
                }) => Ok((pool_set_body(&s), pool_set_summary(&s), s)),
                Ok(_) => unreachable!(),
                Err(e) => Err(e),
            }
        };
        let (body, summary, _) = set(&["--no-chap"]).unwrap();
        assert_eq!(
            (body, summary),
            (json!({ "iscsi_chap": null }), "chap off".into())
        );
        let (body, summary, _) = set(&[
            "--iscsi-extra-portal",
            "10.0.1.5",
            "--iscsi-extra-portal",
            "10.0.2.5",
        ])
        .unwrap();
        assert_eq!(body, json!({ "iscsi_portals": ["10.0.1.5", "10.0.2.5"] }));
        assert_eq!(summary, "extra iscsi portals 10.0.1.5 10.0.2.5");
        let (body, _, _) = set(&["--no-iscsi-extra-portals"]).unwrap();
        assert_eq!(body, json!({ "iscsi_portals": [] }));
        let (body, summary, s) =
            set(&["--chap-user", "node", "--chap-secret-file", secret]).unwrap();
        assert_eq!((body, summary), (json!({}), "chap set".into()));
        assert_eq!(
            chap_body(&s.chap, &mut std::io::empty()).unwrap(),
            Some(json!({ "user": "node", "secret": "Node-Chap-S3cret" }))
        );
        assert!(set(&["--no-chap", "--chap-user", "node"]).is_err());
        assert!(set(&[]).is_err());
    }

    /// iSCSI 풀의 `pool get`: 추가 포털·CHAP 사용자 줄, 노드 표에 이니시에이터 이름·세션 수
    #[test]
    fn pool_get_shows_iscsi_initiators_and_sessions() {
        let san = json!({
            "id": "id-san",
            "name": "san",
            "spec": {
                "backend": {
                    "kind": "lvm-shared", "vg": "san",
                    "iscsi": { "portal": "10.0.0.5", "portals": ["10.0.1.5"],
                               "target": "iqn.2003-01.org.example:san",
                               "chap": { "user": "node", "mutual": { "user": "san" } } }
                },
                "nodes": [],
                "shared": true,
            },
        });
        let node = |name: &str, state: Value| {
            json!({ "id": format!("id-{name}"), "name": name, "spec": {},
                    "status": { "online": true, "pools": { "san": state } } })
        };
        let nodes = [
            node(
                "a",
                json!({ "pool_id": "id-san", "ready": true, "total_bytes": 1u64 << 30,
                        "available_bytes": 1u64 << 29,
                        "iscsi": { "initiator": "iqn.1994-05.com.redhat:a", "sessions": 2 } }),
            ),
            node(
                "b",
                json!({ "pool_id": "id-san", "ready": false,
                        "error": "iscsi login to 10.0.0.5 failed: CHAP authentication rejected (check the chap user and secret on the target)",
                        "iscsi": { "initiator": "iqn.1994-05.com.redhat:b", "sessions": 0 } }),
            ),
            node("c", Value::Null),
        ];
        let mut out = describe_pool(&san).into_bytes();
        table(
            &mut out,
            POOL_ISCSI_NODE_HEADERS,
            &pool_iscsi_node_rows(&san, &nodes),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "pool: san\n\
             kind: lvm-shared\n\
             location: san @ 10.0.0.5 iqn.2003-01.org.example:san\n\
             extra portals: 10.0.1.5\n\
             chap: node (mutual: san)\n\
             shared: true\n\
             NODE  READY  SIZE    AVAILABLE  INITIATOR                 SESSIONS  ERROR\n\
             a     true   1.0GiB  512.0MiB   iqn.1994-05.com.redhat:a  2/2       -\n\
             b     false  -       -          iqn.1994-05.com.redhat:b  0/2       iscsi login to 10.0.0.5 failed: CHAP authentication rejected (check the chap user and secret on the target)\n\
             c     false  -       -          -                         -         no status reported yet\n"
        );
    }

    /// 받은 요청 줄을 `seen`에 남기고 경로에 맞는 JSON을 200으로 돌려주는 작은 HTTP 서버
    async fn fake_api(
        reply: fn(&str) -> Value,
    ) -> (Client, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        fake_api_status(move |path| (200, reply(path))).await
    }

    /// `fake_api`와 같고 응답 상태 코드도 정한다.
    async fn fake_api_status(
        reply: impl Fn(&str) -> (u16, Value) + Send + 'static,
    ) -> (Client, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0; 4096];
                let n = sock.read(&mut buf).await.unwrap();
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = head.lines().next().unwrap_or("").to_string();
                let path = line.split(' ').nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(line);
                let (status, body) = reply(&path);
                let body = body.to_string();
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });
        let client = Client::new(&format!("http://127.0.0.1:{port}"), None, None).unwrap();
        (client, seen)
    }

    /// `backup delete --force`는 `?force=true`로 보내고, 기록만 지웠으면 서버의 알림을 보인다.
    /// 아니면 Task를 기다린다.
    #[tokio::test]
    async fn backup_delete_force_shows_the_server_message() {
        let cli = Cli::try_parse_from(["oplctl", "backup", "delete", "b1", "--force"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Backup {
                cmd: BackupCmd::Delete { force: true, .. }
            }
        ));

        let (client, seen) =
            fake_api(|_| json!({ "message": "backup \"b1\" deleted; its files are left" })).await;
        let mut out = Vec::new();
        backup_delete(&client, "b1", true, &mut out).await.unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            ["DELETE /api/v1/backups/b1?force=true HTTP/1.1"]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "backup \"b1\" deleted; its files are left\n"
        );

        let (client, seen) = fake_api(|path| {
            if path.starts_with("/api/v1/tasks/") {
                json!({ "id": "t1", "status": { "state": "succeeded" } })
            } else {
                json!({ "id": "t1", "spec": {}, "status": { "state": "pending" } })
            }
        })
        .await;
        let mut out = Vec::new();
        backup_delete(&client, "b1", false, &mut out).await.unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "DELETE /api/v1/backups/b1 HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1"
            ]
        );
        assert_eq!(String::from_utf8(out).unwrap(), "backup b1 deleted\n");

        // 원격 사본을 지우지 못했으면 Task의 경고를 보인다.
        let (client, _) = fake_api(|path| {
            if path.starts_with("/api/v1/tasks/") {
                json!({ "id": "t1", "status": {
                    "state": "succeeded",
                    "error": "backup deleted, but remote copies may be left: dr: unreachable"
                } })
            } else {
                json!({ "id": "t1", "spec": {}, "status": { "state": "pending" } })
            }
        })
        .await;
        let mut out = Vec::new();
        backup_delete(&client, "b1", false, &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "backup b1 deleted\nwarning: backup deleted, but remote copies may be left: dr: unreachable\n"
        );
    }

    /// `backup replicate`는 원격·풀을 본문으로 복제 Task를 만들고 따라가는 방법을 알린다. `--wait`이면
    /// Task를 기다린다.
    #[tokio::test]
    async fn backup_replicate_starts_the_task() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/backups/web-1/actions/replicate" => json!({ "id": "t1" }),
            _ => json!({ "id": "t1", "status": { "state": "succeeded" } }),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let run = |args: &'static [&'static str]| {
            let client = client.clone();
            async move {
                let Cmd::Backup {
                    cmd:
                        BackupCmd::Replicate {
                            backup,
                            remote,
                            pool,
                            wait,
                        },
                } = Cli::try_parse_from(args).unwrap().cmd
                else {
                    unreachable!()
                };
                let mut out = Vec::new();
                backup_replicate(&client, &backup, &remote, &pool, wait, &mut out)
                    .await
                    .unwrap();
                String::from_utf8(out).unwrap()
            }
        };

        assert_eq!(
            run(&[
                "oplctl",
                "backup",
                "replicate",
                "web-1",
                "--remote",
                "dr",
                "--pool",
                "bk"
            ])
            .await,
            "replication of backup web-1 to remote dr started (task t1); follow it with `orbivisorctl task get t1`\n"
        );
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 1, "{seen:?}");
            assert_eq!(
                seen[0].line,
                "POST /api/v1/backups/web-1/actions/replicate HTTP/1.1"
            );
            assert_eq!(seen[0].body, json!({ "remote": "dr", "pool": "bk" }));
        }
        seen.lock().unwrap().clear();
        assert_eq!(
            run(&[
                "oplctl",
                "backup",
                "replicate",
                "web-1",
                "--remote",
                "dr",
                "--pool",
                "bk",
                "--wait"
            ])
            .await,
            "backup web-1 replicated to pool bk of remote dr\n"
        );
        let lines: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.line.clone())
            .collect();
        assert_eq!(
            lines,
            [
                "POST /api/v1/backups/web-1/actions/replicate HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1"
            ]
        );
    }

    /// `backup-job set`은 작업을 읽어 그 값에 맞춰 PATCH하고, `run`은 본문 없이 POST한다.
    #[tokio::test]
    async fn backup_job_set_reads_then_patches_and_run_posts() {
        let (client, seen) = fake_api(|_| {
            json!({
                "name": "nightly", "revision": 3,
                "spec": { "schedule": { "at": "03:00", "days": [] }, "keep": {} },
                "status": {}
            })
        })
        .await;
        let cli = Cli::try_parse_from(["oplctl", "backup-job", "set", "nightly", "--at", "04:00"])
            .unwrap();
        let Cmd::BackupJob { cmd } = cli.cmd else {
            unreachable!()
        };
        let mut out = Vec::new();
        backup_job(&client, cmd, false, &mut out).await.unwrap();
        let cli = Cli::try_parse_from(["oplctl", "backup-job", "run", "nightly"]).unwrap();
        let Cmd::BackupJob { cmd } = cli.cmd else {
            unreachable!()
        };
        backup_job(&client, cmd, false, &mut out).await.unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/backup-jobs/nightly HTTP/1.1",
                "PATCH /api/v1/backup-jobs/nightly HTTP/1.1",
                "POST /api/v1/backup-jobs/nightly/run HTTP/1.1"
            ]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "backup job nightly updated\nbackup job nightly will run at the scheduler's next check\n"
        );
    }

    /// 풀을 읽지 못하면 --format을 주라고 알린다. 주면 풀을 읽지 않는다.
    #[tokio::test]
    async fn volume_format_explains_an_unreadable_pool() {
        // 아무도 듣지 않는 포트
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let client = Client::new(&format!("http://127.0.0.1:{port}"), None, None).unwrap();
        let err = volume_format(&client, "fast", None).await.unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.starts_with(
                "cannot read storage pool \"fast\" to choose a volume format; pass --format: "
            ),
            "{msg}"
        );
        let format = volume_format(&client, "fast", Some(Format::Raw)).await;
        assert_eq!(format.unwrap(), Format::Raw);
    }

    #[test]
    fn volume_format_defaults_to_pool_kind() {
        let pool = |kind: &str| json!({ "spec": { "backend": { "kind": kind } } });
        for qcow2_ok in [false, true] {
            assert_eq!(pool_volume_format(&pool("lvm-thin"), qcow2_ok), Format::Raw);
            assert_eq!(pool_volume_format(&pool("zfs"), qcow2_ok), Format::Raw);
            assert_eq!(pool_volume_format(&pool("rbd"), qcow2_ok), Format::Raw);
            assert_eq!(pool_volume_format(&pool("dir"), qcow2_ok), Format::Qcow2);
            assert_eq!(pool_volume_format(&pool("nfs"), qcow2_ok), Format::Qcow2);
            assert_eq!(pool_volume_format(&pool("cephfs"), qcow2_ok), Format::Qcow2);
        }
        // 계획 91-2: 공유 LVM은 모든 노드가 LV 위 qcow2를 알 때만 qcow2다.
        assert_eq!(pool_volume_format(&pool("lvm-shared"), false), Format::Raw);
        assert_eq!(pool_volume_format(&pool("lvm-shared"), true), Format::Qcow2);
        // --format를 주지 않으면 풀을 읽어 정하고, 주면 그대로 쓴다.
        let cli = Cli::try_parse_from([
            "oplctl", "volume", "create", "root", "--pool", "fast", "--size", "1G",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Volume {
                cmd: VolumeCmd::Create { format: None, .. }
            }
        ));
        // 계획 88: 출처가 있으면 풀·크기를 생략할 수 있고, 없으면 둘 다 있어야 한다. 출처는 하나만.
        let cli = Cli::try_parse_from([
            "oplctl",
            "volume",
            "create",
            "pvc-2",
            "--from-snapshot",
            "snap-1",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Volume {
                cmd: VolumeCmd::Create { pool: None, size: None, from_snapshot: Some(s), from_volume: None, .. }
            } if s == "snap-1"
        ));
        assert!(Cli::try_parse_from(["oplctl", "volume", "create", "x", "--size", "1G"]).is_err());
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "volume",
                "create",
                "x",
                "--from-snapshot",
                "a",
                "--from-volume",
                "b",
            ])
            .is_err()
        );
        let cli = Cli::try_parse_from([
            "oplctl", "volume", "snapshot", "create", "pvc-1", "--name", "snap-1",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Volume {
                cmd: VolumeCmd::Snapshot {
                    cmd: crate::volume::VolumeSnapshotCmd::Create { volume, name, no_wait: false }
                }
            } if volume == "pvc-1" && name == "snap-1"
        ));
        for args in [
            &["oplctl", "volume", "snapshot", "list", "--volume", "pvc-1"][..],
            &["oplctl", "volume", "snapshot", "delete", "snap-1"],
        ] {
            assert!(Cli::try_parse_from(args).is_ok(), "{args:?}");
        }
        let cli = Cli::try_parse_from([
            "oplctl", "volume", "import", "root", "--pool", "fast", "--file", "a.vmdk", "--format",
            "raw",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Volume {
                cmd: VolumeCmd::Import {
                    format: Some(Format::Raw),
                    ..
                }
            }
        ));
    }

    /// 계획 97: `--pool-file`은 `--file`과 함께 쓰지 않고, 본문에 풀·파일·노드·ISO·형식을 싣는다. 목록은 표 한 줄씩.
    #[test]
    fn volume_import_from_a_pool_file() {
        let ok = |args: &[&str]| Cli::try_parse_from(args).is_ok();
        assert!(ok(&[
            "oplctl",
            "volume",
            "import",
            "a",
            "--pool",
            "p",
            "--pool-file",
            "p/a.qcow2"
        ]));
        assert!(!ok(&[
            "oplctl",
            "volume",
            "import",
            "a",
            "--pool",
            "p",
            "--pool-file",
            "p/a",
            "--file",
            "x"
        ]));
        assert!(!ok(&["oplctl", "volume", "import", "a", "--pool", "p"]));
        assert!(!ok(&[
            "oplctl", "volume", "import", "a", "--pool", "p", "--file", "x", "--iso"
        ]));
        assert!(ok(&["oplctl", "pool", "import-files", "local"]));
        let body = pool_file_body(
            "media",
            "local",
            "nas/ubuntu.iso",
            Some("node2".into()),
            true,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            body,
            json!({ "name": "media", "pool": "local", "source_pool": "nas", "file": "ubuntu.iso",
                    "node": "node2", "content": "iso" })
        );
        let body = pool_file_body(
            "d",
            "p",
            "p/d.bin",
            None,
            false,
            Some(SourceFormat::Raw),
            Some(Format::Raw),
        )
        .unwrap();
        assert_eq!(body["source_format"], "raw");
        assert_eq!(body["format"], "raw");
        assert!(pool_file_body("d", "p", "d.bin", None, false, None, None).is_err());
        assert!(pool_file_body("d", "p", "p/", None, false, None, None).is_err());
        let rows = import_file_rows(&json!([
            { "name": "a.qcow2", "size_bytes": 1073741824u64, "modified_ms": 0, "format": "qcow2",
              "nodes": ["n1", "n2"] }
        ]));
        assert_eq!(rows[0][0], "a.qcow2");
        assert_eq!(rows[0][2], "qcow2");
        assert_eq!(rows[0][3], "1970-01-01T00:00:00Z");
        assert_eq!(rows[0][4], "n1,n2");
    }

    #[test]
    fn pool_list_and_details_show_each_node() {
        let node = |name: &str, online: bool, pools: Value| {
            json!({
                "id": format!("id-{name}"),
                "name": name,
                "status": { "online": online, "pools": pools },
            })
        };
        let gib = 1u64 << 30;
        let state = |ready: bool, error: Value, total: u64, available: u64| json!({ "pool_id": "id-nas", "ready": ready, "error": error, "total_bytes": total, "available_bytes": available });
        let nodes = [
            node(
                "a",
                true,
                json!({ "nas": state(true, Value::Null, 100 * gib, 40 * gib) }),
            ),
            node(
                "b",
                true,
                json!({ "nas": state(false, json!("mount failed"), 0, 0) }),
            ),
            node("c", true, json!({})),
            // 준비됐다고 알렸지만 꺼진 노드는 준비로 세지 않는다.
            node(
                "d",
                false,
                json!({ "nas": state(true, Value::Null, 100 * gib, 40 * gib) }),
            ),
            // 같은 이름의 지워진 풀이 남긴 상태는 이 풀의 것이 아니다.
            node(
                "e",
                true,
                json!({ "nas": { "pool_id": "id-old", "ready": true, "error": null } }),
            ),
            // 위트니스는 풀을 쓰지 않으므로 "모든 노드"에 들지 않는다.
            json!({
                "id": "id-w",
                "name": "w",
                "spec": { "witness": true },
                "status": { "online": true, "pools": {} },
            }),
        ];
        let nas = json!({
            "id": "id-nas",
            "name": "nas",
            "spec": {
                "backend": { "kind": "nfs", "server": "fd00::1", "export": "/srv/vm", "options": "hard" },
                "nodes": [],
                "shared": true,
            },
        });
        // 노드 목록의 노드를 그 순서대로 본다. 없는 노드도 센다.
        let local = json!({
            "id": "id-local",
            "name": "local",
            "spec": {
                "backend": { "kind": "dir", "path": "/srv/pool" },
                "nodes": ["id-gone", "id-b"],
                "shared": false,
            },
        });
        assert_eq!(
            pool_row(&nas, &nodes),
            ["nas", "nfs", "[fd00::1]:/srv/vm", "all", "1/5"]
        );
        assert_eq!(
            pool_row(&local, &nodes),
            ["local", "dir", "/srv/pool", "2", "0/2"]
        );

        let mut out = describe_pool(&nas).into_bytes();
        table(&mut out, POOL_NODE_HEADERS, &pool_node_rows(&nas, &nodes)).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "pool: nas\n\
             kind: nfs\n\
             location: [fd00::1]:/srv/vm\n\
             options: hard\n\
             shared: true\n\
             NODE  READY  SIZE      AVAILABLE  ERROR\n\
             a     true   100.0GiB  40.0GiB    -\n\
             b     false  -         -          mount failed\n\
             c     false  -         -          no status reported yet\n\
             d     false  -         -          node offline\n\
             e     false  -         -          no status reported yet\n"
        );
        assert_eq!(
            describe_pool(&local),
            "pool: local\nkind: dir\nlocation: /srv/pool\nshared: false\n"
        );
        let fast = json!({
            "id": "id-fast",
            "name": "fast",
            "spec": {
                "backend": { "kind": "lvm-thin", "vg": "vg0", "thinpool": "tp" },
                "nodes": ["id-a"],
                "shared": false,
            },
        });
        assert_eq!(
            pool_row(&fast, &nodes),
            ["fast", "lvm-thin", "vg0/tp", "1", "0/1"]
        );
        assert_eq!(
            describe_pool(&fast),
            "pool: fast\nkind: lvm-thin\nlocation: vg0/tp\nshared: false\n"
        );
        let tank = json!({
            "id": "id-tank",
            "name": "tank",
            "spec": {
                "backend": { "kind": "zfs", "dataset": "tank/opl" },
                "nodes": ["id-a"],
                "shared": false,
            },
        });
        assert_eq!(
            pool_row(&tank, &nodes),
            ["tank", "zfs", "tank/opl", "1", "0/1"]
        );
        assert_eq!(
            describe_pool(&tank),
            "pool: tank\nkind: zfs\nlocation: tank/opl\nshared: false\n"
        );
        // RBD 풀의 위치는 `POOL[/NAMESPACE]`, 상세는 사용자·conf가 있으면 보인다.
        let ceph = json!({
            "id": "id-ceph",
            "name": "ceph",
            "spec": {
                "backend": { "kind": "rbd", "pool": "rbd" },
                "nodes": [],
                "shared": true,
            },
        });
        assert_eq!(
            pool_row(&ceph, &nodes),
            ["ceph", "rbd", "rbd", "all", "0/5"]
        );
        assert_eq!(
            describe_pool(&ceph),
            "pool: ceph\nkind: rbd\nlocation: rbd\nshared: true\n"
        );
        let opl = json!({
            "id": "id-opl",
            "name": "opl",
            "spec": {
                "backend": {
                    "kind": "rbd", "pool": "rbd", "namespace": "opl", "user": "opl",
                    "conf": "/etc/ceph/opl.conf"
                },
                "nodes": ["id-a"],
                "shared": true,
            },
        });
        assert_eq!(
            pool_row(&opl, &nodes),
            ["opl", "rbd", "rbd/opl", "1", "0/1"]
        );
        assert_eq!(
            describe_pool(&opl),
            "pool: opl\nkind: rbd\nlocation: rbd/opl\nuser: opl\nconf: /etc/ceph/opl.conf\n\
             shared: true\n"
        );
        // CephFS 풀의 위치는 `FS:/PATH`
        let files = json!({
            "id": "id-files",
            "name": "files",
            "spec": {
                "backend": {
                    "kind": "cephfs", "fs": "files", "path": null, "user": "opl",
                    "conf": "/etc/ceph/opl.conf"
                },
                "nodes": [],
                "shared": true,
            },
        });
        assert_eq!(
            pool_row(&files, &nodes),
            ["files", "cephfs", "files:/", "all", "0/5"]
        );
        assert_eq!(
            describe_pool(&files),
            "pool: files\nkind: cephfs\nlocation: files:/\nuser: opl\nconf: /etc/ceph/opl.conf\n\
             shared: true\n"
        );
        // 공유 LVM 풀의 위치는 `VG`, iSCSI면 `VG @ PORTAL TARGET`
        let fc = json!({
            "id": "id-fc",
            "name": "fc",
            "spec": {
                "backend": { "kind": "lvm-shared", "vg": "san", "iscsi": null },
                "nodes": [],
                "shared": true,
            },
        });
        assert_eq!(
            pool_row(&fc, &nodes),
            ["fc", "lvm-shared", "san", "all", "0/5"]
        );
        assert_eq!(
            describe_pool(&fc),
            "pool: fc\nkind: lvm-shared\nlocation: san\nshared: true\n"
        );
        let san = json!({
            "id": "id-san",
            "name": "san",
            "spec": {
                "backend": {
                    "kind": "lvm-shared", "vg": "san",
                    "iscsi": { "portal": "10.0.0.5:3260", "target": "iqn.2003-01.org.example:san" }
                },
                "nodes": ["id-a"],
                "shared": true,
            },
        });
        assert_eq!(
            pool_row(&san, &nodes),
            [
                "san",
                "lvm-shared",
                "san @ 10.0.0.5:3260 iqn.2003-01.org.example:san",
                "1",
                "0/1"
            ]
        );
        assert_eq!(
            describe_pool(&san),
            "pool: san\nkind: lvm-shared\nlocation: san @ 10.0.0.5:3260 \
             iqn.2003-01.org.example:san\nshared: true\n"
        );
        let mut out = Vec::new();
        table(&mut out, POOL_NODE_HEADERS, &pool_node_rows(&local, &nodes)).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NODE     READY  SIZE  AVAILABLE  ERROR\n\
             id-gone  false  -     -          node not found\n\
             b        false  -     -          no status reported yet\n"
        );
    }

    /// 계획 91-4: 공유 LVM 풀의 `pool get`은 노드마다 VG UUID·잠금·host_id를 따로 표로 보이고, 같은 sanlock VG에 같은
    /// host_id를 알린 노드가 있으면 경고 줄. 공유 VG를 알린 노드가 없거나 다른 풀이면 아무것도 쓰지 않는다.
    #[test]
    fn shared_vg_table_and_host_id_warning() {
        let pool = json!({
            "id": "p1", "name": "san",
            "spec": { "backend": { "kind": "lvm-shared", "vg": "san" }, "nodes": [], "shared": true },
        });
        let node = |name: &str, vg: Value| {
            json!({
                "id": format!("id-{name}"), "name": name, "spec": { "address": "a" },
                "status": { "online": true, "pools": { "san": { "pool_id": "p1", "ready": true, "shared_vg": vg } } },
            })
        };
        let nodes = vec![
            node(
                "a",
                json!({ "uuid": "U1", "lock_type": "sanlock", "host_id": 1 }),
            ),
            node(
                "b",
                json!({ "uuid": "U1", "lock_type": "sanlock", "host_id": 1 }),
            ),
            node("c", json!({ "uuid": "U1", "lock_type": "sanlock" })),
        ];
        let mut out = Vec::new();
        write_shared_vg(&mut out, &pool, &nodes).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\nNODE  VG UUID  LOCK     HOST_ID\n\
             a     U1       sanlock  1\n\
             b     U1       sanlock  1\n\
             c     U1       sanlock  -\n\
             warning: host_id 1 is used by a, b; give every host that sees the volume group its own host_id\n"
        );
        let mut out = Vec::new();
        write_shared_vg(&mut out, &pool, &[node("a", Value::Null)]).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn node_list_shows_witnesses_and_fencing() {
        let node = |name: &str, witness: Option<bool>| {
            let mut spec = json!({ "address": "10.0.0.1:8006", "maintenance": false });
            if let Some(w) = witness {
                spec["witness"] = json!(w);
            }
            json!({
                "id": format!("id-{name}"),
                "name": name,
                "spec": spec,
                "status": { "online": true, "cpus": 4, "memory_mib": 1024 },
            })
        };
        let mut a = node("a", Some(false));
        a["status"]["ha"] = json!({ "fencing": "watchdog", "recover_after_secs": 65 });
        a["status"]["underlay"] = json!("10.0.0.1");
        a["status"]["version"] = json!("0.2.0");
        a["status"]["fence_check"] = json!({ "at": 1, "by": "old" });
        a["status"]["firmware_caps"] = json!({ "tpm": true, "secure_boot": false });
        a["status"]["checks"] = json!([
            { "name": "cluster-link-1", "state": "ok" },
            { "name": "stor", "state": "failing", "error": "eth1 is down" },
            { "name": "vmnet", "state": "failing" },
        ]);
        let mut none = node("none", Some(false));
        none["spec"]["roles"] = json!([]);
        none["status"]["fence_check"] = json!({ "at": 1, "by": "a", "error": "ipmi: timed out" });
        none["status"]["checks"] = json!([{ "name": "bond", "state": "degraded" }]);
        // a·w는 투표 멤버, old는 learner, none은 멤버십에 없다.
        let cluster = json!({ "members": [
            { "id": "id-a", "voter": true },
            { "id": "id-w", "voter": true },
            { "id": "id-old", "voter": false },
        ] });
        let rows: Vec<_> = [a, node("w", Some(true)), node("old", None), none]
            .iter()
            .map(|n| node_row(n, &cluster))
            .collect();
        let mut out = Vec::new();
        table(&mut out, NODE_HEADERS, &rows).unwrap();
        // 옛 서버는 witness를 보내지 않는다 — 일반 노드다. 펜싱이 꺼진 노드는 `ha`가 없다.
        // underlay가 없는 노드(위트니스, 옛 서버)는 `-`다. 역할이 없으면 기본 역할(위트니스는 없음)이다.
        // HA 검사 보고가 없으면 CHECKS는 `-`다. 펌웨어 능력을 알리지 않은 노드(옛 노드, 위트니스)의 TPM·SB는 `-`다.
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME  ID       ADDRESS        VERSION  UNDERLAY  ONLINE  CPUS  MEMORY  MAINTENANCE  WITNESS  VOTER  ROLES  FENCING   FENCE        SHUTDOWN  CHECKS              TPM   SB\n\
             a     id-a     10.0.0.1:8006  0.2.0    10.0.0.1  true    4     1.0GiB  false        false    true   api    watchdog  ok           -         failing:stor,vmnet  true  false\n\
             w     id-w     10.0.0.1:8006  -        -         true    4     1.0GiB  false        true     true   -      -         -            -         -                   -     -\n\
             old   id-old   10.0.0.1:8006  -        -         true    4     1.0GiB  false        false    false  api    -         -            -         -                   -     -\n\
             none  id-none  10.0.0.1:8006  -        -         true    4     1.0GiB  false        false    -      -      -         unreachable  -         degraded            -     -\n"
        );
    }

    /// CHECKS: 보고가 없으면 `-`, 실패가 있으면 그 이름들, 아니면 degraded·ok(unknown은 ok)
    #[test]
    fn node_checks_cell_summarises_the_reports() {
        let checks = |c: Value| node_checks_cell(&json!({ "checks": c }));
        assert_eq!(node_checks_cell(&json!({})), "-");
        assert_eq!(checks(json!([])), "-");
        assert_eq!(
            checks(json!([{ "name": "a", "state": "ok" }, { "name": "b", "state": "unknown" }])),
            "ok"
        );
        assert_eq!(
            checks(json!([{ "name": "a", "state": "degraded" }, { "name": "b", "state": "ok" }])),
            "degraded"
        );
        assert_eq!(
            checks(json!([
                { "name": "a", "state": "failing" },
                { "name": "b", "state": "degraded" },
                { "name": "c", "state": "failing" },
            ])),
            "failing:a,c"
        );
    }

    /// `node interfaces`는 노드 상태의 인터페이스를 표로, 본딩 포트를 그 아래 줄로 보인다. `-o json`은 목록이다.
    #[tokio::test]
    async fn node_interfaces_lists_the_interfaces_and_bond_ports() {
        let (client, seen) = fake_api(|_| json!({ "name": "n1", "status": { "interfaces": [
            { "name": "eno1", "kind": "ethernet", "state": "up", "carrier": true, "speed_mbps": 10000,
              "master": "bond0" },
            { "name": "bond0", "kind": "bond", "state": "up", "carrier": true,
              "addresses": ["10.0.0.5/24", "fd00::5/64"],
              "bond": { "mode": "802.3ad", "state": "degraded", "ports": [
                  { "name": "eno1", "state": "up", "speed_mbps": 10000 },
                  { "name": "eno2", "state": "lacp_mismatch" },
              ] } },
        ] } }))
        .await;
        let Cmd::Node {
            cmd: NodeCmd::Interfaces { node },
        } = Cli::try_parse_from(["oplctl", "node", "interfaces", "n1"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        let mut out = Vec::new();
        node_part(&client, &node, "interfaces", false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME         KIND      STATE          CARRIER  SPEED  MASTER  ADDRESSES\n\
             eno1         ethernet  up             true     10000  bond0   -\n\
             bond0        bond      up             true     -      -       10.0.0.5/24,fd00::5/64\n\
             \x20 port eno1  -         up             -        10000  -       -\n\
             \x20 port eno2  -         lacp_mismatch  -        -      -       -\n"
        );
        // `-o json`은 목록이고, 없으면 빈 목록이다.
        let mut out = Vec::new();
        node_part(&client, &node, "checks", true, &mut out)
            .await
            .unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(), json!([]));
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/nodes/n1 HTTP/1.1",
                "GET /api/v1/nodes/n1 HTTP/1.1"
            ]
        );
    }

    /// `node checks`의 행: 시작 시각은 UTC, 없으면 `-`
    #[test]
    fn node_checks_rows() {
        let rows: Vec<Vec<String>> = [
            json!({ "name": "stor", "state": "failing", "error": "eth1 is down", "since": 1_793_000_000 }),
            json!({ "name": "cluster-link-1", "state": "ok" }),
        ]
        .iter()
        .map(check_row)
        .collect();
        assert_eq!(
            rows,
            [
                vec!["stor", "failing", "2026-10-26 07:33 UTC", "eth1 is down"],
                vec!["cluster-link-1", "ok", "-", "-"],
            ]
        );
    }

    /// 호스트 종료 표시: 오프라인인 `freeze`만 얼린 노드다.
    #[test]
    fn node_list_shows_frozen_nodes() {
        let status = |online: bool, action: Option<&str>| {
            let mut s = json!({ "online": online });
            if let Some(a) = action {
                s["shutdown"] = json!({ "action": a, "maintenance": false, "at": 1 });
            }
            s
        };
        assert_eq!(node_shutdown_cell(&status(false, Some("freeze"))), "frozen");
        assert_eq!(node_shutdown_cell(&status(true, Some("freeze"))), "freeze");
        assert_eq!(
            node_shutdown_cell(&status(false, Some("failover"))),
            "failover"
        );
        assert_eq!(
            node_shutdown_cell(&status(false, Some("migrate"))),
            "migrate"
        );
        assert_eq!(node_shutdown_cell(&status(false, None)), "-");
    }

    /// `node forget-ports`는 이름들을 노드의 잊기 경로로 보낸다(포트가 하나는 있어야 함).
    #[tokio::test]
    async fn node_forget_ports_posts_the_names() {
        let (client, seen) = fake_api(|_| json!({ "id": "n1" })).await;
        let Cmd::Node {
            cmd: NodeCmd::ForgetPorts { node, ports },
        } = Cli::try_parse_from(["oplctl", "node", "forget-ports", "n1", "eno2", "eno3"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        let mut out = Vec::new();
        node_forget_ports(&client, &node, &ports, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node n1: forgot eno2, eno3\n"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            ["POST /api/v1/nodes/n1/forget-ports HTTP/1.1"]
        );
        assert!(Cli::try_parse_from(["oplctl", "node", "forget-ports", "n1"]).is_err());
    }

    /// `node unfreeze`는 노드의 풀기 경로를 부른다.
    #[tokio::test]
    async fn node_unfreeze_posts_to_the_node() {
        let (client, seen) = fake_api(|_| json!({ "id": "n1" })).await;
        let Cmd::Node {
            cmd: NodeCmd::Unfreeze { node },
        } = Cli::try_parse_from(["oplctl", "node", "unfreeze", "n1"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        let mut out = Vec::new();
        node_unfreeze(&client, &node, &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node n1: shutdown mark cleared; HA moves its VMs to other nodes\n"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            ["POST /api/v1/nodes/n1/unfreeze HTTP/1.1"]
        );
    }

    /// `node fence set -f`는 파일을 그대로 PUT하고, `get`은 비밀번호 없이 표로 보인다.
    #[tokio::test]
    async fn node_fence_puts_the_file_and_shows_methods() {
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join("fence.json");
        std::fs::write(
            &file,
            r#"{"methods": [{"kind": "ipmi", "address": "10.0.0.9", "user": "admin", "password": "pw"}]}"#,
        )
        .unwrap();
        let view = json!({ "node": "n1", "revision": 7, "methods": [
            { "kind": "ipmi", "address": "10.0.0.9", "port": 623, "user": "admin", "lanplus": true, "has_password": true },
            { "kind": "redfish", "url": "https://bmc", "user": "root", "system_id": "1", "insecure": false, "has_password": false },
            { "kind": "command", "off": "pdu off 3", "status": "pdu status 3" },
            { "kind": "pdu", "outlets": [{ "pdu": "rack1-a", "outlet": "1" }, { "pdu": "rack1-b", "outlet": "1" }] },
        ]});
        assert_eq!(
            fence_rows(&view),
            [
                ["1", "ipmi", "10.0.0.9:623", "admin", "set"],
                ["2", "redfish", "https://bmc#1", "root", "-"],
                ["3", "command", "pdu off 3", "-", "-"],
                ["4", "pdu", "rack1-a/1 rack1-b/1", "-", "-"],
            ]
        );
        let (client, seen) =
            fake_api(|_| json!({ "node": "n1", "methods": [{ "kind": "ipmi" }] })).await;
        let argv = [
            "oplctl",
            "node",
            "fence",
            "set",
            "n1",
            "-f",
            file.to_str().unwrap(),
        ];
        let Cmd::Node {
            cmd: NodeCmd::Fence { cmd },
        } = Cli::try_parse_from(argv).unwrap().cmd
        else {
            unreachable!()
        };
        let mut out = Vec::new();
        node_fence(&client, cmd, false, &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node n1: power fencing set (1 methods)\n"
        );
        for (argv, expected) in [
            (
                vec!["oplctl", "node", "fence", "get", "n1"],
                "GET /api/v1/nodes/n1/fence HTTP/1.1",
            ),
            (
                vec!["oplctl", "node", "fence", "delete", "n1"],
                "DELETE /api/v1/nodes/n1/fence HTTP/1.1",
            ),
        ] {
            let Cmd::Node {
                cmd: NodeCmd::Fence { cmd },
            } = Cli::try_parse_from(argv).unwrap().cmd
            else {
                unreachable!()
            };
            node_fence(&client, cmd, false, &mut Vec::new())
                .await
                .unwrap();
            assert_eq!(seen.lock().unwrap().last().unwrap(), expected);
        }
        assert_eq!(
            seen.lock().unwrap()[0],
            "PUT /api/v1/nodes/n1/fence HTTP/1.1"
        );
        // 파일은 꼭 줘야 한다.
        assert!(Cli::try_parse_from(["oplctl", "node", "fence", "set", "n1"]).is_err());
    }

    /// 파일에 `revision`이 있으면(`get --json`의 출력) `If-Match`로 보내고 본문에서는 뺀다. 없으면 보내지 않는다.
    #[tokio::test]
    async fn node_fence_set_sends_the_revision_of_the_file_as_if_match() {
        let dir = tempfile::TempDir::new().unwrap();
        let (base, seen) =
            fake_api_bodies(|_| json!({ "node": "n1", "methods": [{ "kind": "ipmi" }] })).await;
        let client = Client::new(&base, None, None).unwrap();
        for (text, expected) in [
            (
                r#"{"node": "n1", "revision": 7, "methods": [{"kind": "command", "off": "o", "status": "s"}]}"#,
                Some("7"),
            ),
            (
                r#"{"methods": [{"kind": "command", "off": "o", "status": "s"}]}"#,
                None,
            ),
        ] {
            let file = dir.path().join("fence.json");
            std::fs::write(&file, text).unwrap();
            let cmd = FenceCmd::Set {
                node: "n1".into(),
                file,
            };
            node_fence(&client, cmd, false, &mut Vec::new())
                .await
                .unwrap();
            let seen = seen.lock().unwrap();
            let last = seen.last().unwrap();
            assert_eq!(last.line, "PUT /api/v1/nodes/n1/fence HTTP/1.1");
            assert_eq!(last.if_match.as_deref(), expected, "{text}");
            assert_eq!(
                last.body,
                json!({ "methods": [{ "kind": "command", "off": "o", "status": "s" }] })
            );
        }
    }

    /// `node fence get --json`의 출력을 그대로 `set -f`에 줄 수 있다: 읽기 전용 필드는 빼고 보낸다.
    #[test]
    fn fence_body_drops_the_read_only_fields_of_get() {
        let view = json!({ "node": "n1", "revision": 7, "methods": [
            { "kind": "ipmi", "address": "10.0.0.9", "port": 623, "user": "admin", "lanplus": true, "has_password": true },
            { "kind": "command", "off": "pdu off 3", "status": "pdu status 3" },
        ]});
        assert_eq!(
            fence_body(view),
            json!({ "methods": [
                { "kind": "ipmi", "address": "10.0.0.9", "port": 623, "user": "admin", "lanplus": true },
                { "kind": "command", "off": "pdu off 3", "status": "pdu status 3" },
            ]})
        );
        let file = json!({ "methods": [{ "kind": "ipmi", "address": "a", "user": "u", "password": "pw" }] });
        assert_eq!(fence_body(file.clone()), file);
    }

    #[tokio::test]
    async fn node_fence_test_shows_the_power_of_each_method() {
        let (client, seen) = fake_api(|_| {
            json!({ "checked_by": "n2", "methods": [
                { "kind": "ipmi", "power": "on" },
                { "kind": "command", "power": "unknown", "error": "exit status: 2" },
            ]})
        })
        .await;
        let Cmd::Node {
            cmd: NodeCmd::FenceTest { node },
        } = Cli::try_parse_from(["oplctl", "node", "fence-test", "n1"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        let mut out = Vec::new();
        node_fence_test(&client, &node, false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "checked by n2");
        assert_eq!(
            lines[2].split_whitespace().collect::<Vec<_>>(),
            ["1", "ipmi", "on", "-"]
        );
        assert_eq!(
            lines[3].split_whitespace().collect::<Vec<_>>(),
            ["2", "command", "unknown", "exit", "status:", "2"]
        );
        assert_eq!(
            *seen.lock().unwrap(),
            ["POST /api/v1/nodes/n1/fence-test HTTP/1.1"]
        );
    }

    #[test]
    fn cluster_status_shows_witnesses_and_warns() {
        let member = |name: &str, voter: bool, witness: bool| {
            json!({
                "id": format!("id-{name}"),
                "name": name,
                "address": format!("{name}:8006"),
                "cluster_address": format!("{name}:8007"),
                "voter": voter,
                "online": true,
                "witness": witness,
            })
        };
        let status = |members: Vec<Value>| {
            let view = json!({
                "name": "lab",
                "ca_fingerprint": "ab:cd",
                "leader": "id-a",
                "node": "id-a",
                "members": members,
            });
            let mut out = Vec::new();
            print_cluster_status(&mut out, &view).unwrap();
            String::from_utf8(out).unwrap()
        };
        // 일반 노드 둘과 위트니스면 투표 멤버가 셋이라 경고가 없다. 펜싱이 꺼졌으면(null) 또는 옛
        // 서버라 `fencing`이 없으면 `-`다.
        let mut a = member("a", true, false);
        a["fencing"] = json!("process");
        let mut b = member("b", true, false);
        b["fencing"] = Value::Null;
        assert_eq!(
            status(vec![a, b, member("w", true, true)]),
            "cluster: lab\nCA fingerprint: ab:cd\n\
             NAME  ID    ADDRESS  ROLE   ONLINE  LEADER  WITNESS  FENCING\n\
             a     id-a  a:8006   voter  true    true    false    process\n\
             b     id-b  b:8006   voter  true    false   false    -\n\
             w     id-w  w:8006   voter  true    false   true     -\n"
        );
        const TWO: &str = "warning: a two-node cluster";
        const HA: &str = "warning: HA needs at least two non-witness nodes";
        // 투표 멤버 둘이면 위트니스가 있어도 2노드 경고다.
        let out = status(vec![member("a", true, false), member("w", true, true)]);
        assert!(out.contains(TWO) && !out.contains(HA), "{out}");
        // 투표 멤버가 셋 이상이어도 일반 노드가 하나뿐이면 HA 경고다.
        let out = status(vec![
            member("a", true, false),
            member("w", true, true),
            member("v", true, true),
        ]);
        assert!(out.contains(HA) && !out.contains(TWO), "{out}");
        // learner는 투표 멤버로 세지 않는다.
        let out = status(vec![
            member("a", true, false),
            member("w", true, true),
            member("v", true, true),
            member("b", false, false),
        ]);
        assert!(out.contains(HA), "{out}");
        // 옛 서버는 witness를 보내지 않는다 — 모두 일반 노드로 본다.
        let mut old = member("c", true, false);
        old.as_object_mut().unwrap().remove("witness");
        let out = status(vec![
            member("a", true, false),
            member("b", true, false),
            old,
        ]);
        assert!(!out.contains("warning"), "{out}");
    }

    /// ROLE은 서버가 보낸 `role`(관찰 노드 포함)이고, `role`이 없는 옛 서버는 `voter`로 voter·learner를 가린다.
    #[test]
    fn cluster_status_shows_observers() {
        let member = |name: &str, voter: bool, role: Option<&str>| {
            let mut m = json!({
                "id": format!("id-{name}"),
                "name": name,
                "address": format!("{name}:8006"),
                "cluster_address": format!("{name}:8007"),
                "voter": voter,
                "online": true,
                "witness": false,
            });
            if let Some(role) = role {
                m["role"] = json!(role);
            }
            m
        };
        let view = json!({
            "name": "lab",
            "ca_fingerprint": "ab:cd",
            "leader": "id-a",
            "node": "id-a",
            "members": [
                member("a", true, Some("voter")),
                member("b", true, Some("voter")),
                member("c", true, Some("voter")),
                member("l", false, Some("learner")),
                member("o", false, Some("observer")),
                member("x", false, None),
            ],
        });
        let mut out = Vec::new();
        print_cluster_status(&mut out, &view).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("o     id-o  o:8006   observer  true"), "{out}");
        assert!(out.contains("l     id-l  l:8006   learner   true"), "{out}");
        assert!(out.contains("x     id-x  x:8006   learner   true"), "{out}");
    }

    /// 계획 92-3: `cluster init`은 늘 `sdn`을 보내고(`--no-sdn`이면 끔) 응답의 SDN 줄을 찍는다. `cluster status`의 SDN
    /// 제안 줄은 모든 노드가 `sdn-builtin`을 알고 SDN이 없을 때만이다.
    #[test]
    fn cluster_init_and_status_sdn_lines() {
        assert_eq!(
            init_body("prod", false, true),
            json!({ "cluster_name": "prod", "sdn": true, "lock_ca": true })
        );
        assert_eq!(
            init_body("prod", true, false),
            json!({ "cluster_name": "prod", "sdn": false, "lock_ca": false })
        );
        let parse = |args: &[&str]| match Cli::try_parse_from(args).unwrap().cmd {
            Cmd::Cluster {
                cmd: ClusterCmd::Init { no_sdn, .. },
            } => no_sdn,
            _ => unreachable!(),
        };
        assert!(!parse(&["oplctl", "cluster", "init", "--name", "p"]));
        assert!(parse(&[
            "oplctl", "cluster", "init", "--name", "p", "--no-sdn"
        ]));
        assert_eq!(
            init_sdn_line(&json!({ "node": "n1", "sdn": { "on": true } })).unwrap(),
            "SDN (OVN): setting up in the background on n1; follow it with `orbivisorctl sdn status`"
        );
        assert_eq!(
            init_sdn_line(&json!({ "node": "n1", "sdn": { "on": false, "reason": "this node runs macOS; SDN (OVN) needs Linux nodes" } }))
                .unwrap(),
            "SDN (OVN): off (this node runs macOS; SDN (OVN) needs Linux nodes); turn it on later with `orbivisorctl sdn enable`"
        );
        assert_eq!(
            init_sdn_line(&json!({ "sdn": { "on": false } })).unwrap(),
            "SDN (OVN): off (--no-sdn); turn it on later with `orbivisorctl sdn enable`"
        );
        assert_eq!(init_sdn_line(&json!({ "node": "n1" })), None);

        let node = |features: &[&str]| json!({ "status": { "features": features } });
        let new = [node(&["sdn", "sdn-builtin"]), node(&["sdn-builtin"])];
        let none = json!({ "centrals": [], "chassis": [], "tasks": [] });
        assert_eq!(
            sdn_off_line(&new, &none).unwrap(),
            "SDN: off — preview turning it on with `orbivisorctl sdn enable --dry-run`"
        );
        assert_eq!(sdn_off_line(&new, &json!({ "phase": "ready" })), None);
        assert_eq!(sdn_off_line(&new, &Value::Null), None);
        assert_eq!(
            sdn_off_line(&[node(&["sdn-builtin"]), node(&["sdn"])], &none),
            None
        );
        assert_eq!(sdn_off_line(&[], &none), None);
    }

    /// 버전을 아는 멤버의 버전이 둘 이상이면 낮은 것부터 한 번씩 적어 경고한다. 모르는 멤버는 세지 않는다.
    #[test]
    fn cluster_status_warns_about_mixed_versions() {
        let member = |name: &str, version: Option<&str>| {
            json!({
                "id": format!("id-{name}"),
                "name": name,
                "address": format!("{name}:8006"),
                "cluster_address": format!("{name}:8007"),
                "voter": true,
                "online": true,
                "witness": false,
                "version": version,
            })
        };
        let status = |members: Vec<Value>| {
            let view = json!({
                "name": "lab",
                "ca_fingerprint": "ab:cd",
                "leader": "id-a",
                "node": "id-a",
                "members": members,
            });
            let mut out = Vec::new();
            print_cluster_status(&mut out, &view).unwrap();
            String::from_utf8(out).unwrap()
        };
        let out = status(vec![
            member("a", Some("0.10.0")),
            member("b", Some("0.9.0")),
            member("c", Some("0.10.0")),
            member("d", Some("0.10.0~rc1")),
            member("e", None),
        ]);
        assert!(
            out.ends_with(
                "warning: nodes run different Orbivisor versions (0.9.0, 0.10.0~rc1, 0.10.0); \
                 finish the upgrade on every node\n"
            ),
            "{out}"
        );
        let out = status(vec![
            member("a", Some("0.10.0")),
            member("b", Some("0.10.0")),
            member("c", None),
        ]);
        assert!(!out.contains("warning"), "{out}");
    }

    /// 방향과 동작은 꼭, 프로토콜·포트·CIDR은 이 차례로 생략할 수 있다.
    #[test]
    fn parses_rules() {
        assert_eq!(
            parse_rule("in accept tcp 22 10.0.0.0/8"),
            Ok(json!({
                "direction": "in", "action": "accept", "protocol": "tcp",
                "ports": "22", "remote": "10.0.0.0/8"
            }))
        );
        assert_eq!(
            parse_rule("out drop tcp 25"),
            Ok(json!({ "direction": "out", "action": "drop", "protocol": "tcp", "ports": "25" }))
        );
        assert_eq!(
            parse_rule("in accept icmp"),
            Ok(json!({ "direction": "in", "action": "accept", "protocol": "icmp" }))
        );
        assert_eq!(
            parse_rule("  in   accept udp 8000-8080 "),
            Ok(json!({
                "direction": "in", "action": "accept", "protocol": "udp", "ports": "8000-8080"
            }))
        );
        assert_eq!(
            parse_rule("out accept 2001:db8::/32"),
            Ok(json!({ "direction": "out", "action": "accept", "remote": "2001:db8::/32" }))
        );
        assert_eq!(
            parse_rule("in drop"),
            Ok(json!({ "direction": "in", "action": "drop" }))
        );
        // 원격 그룹(계획 89): `@이름`은 CIDR 자리에
        assert_eq!(
            parse_rule("in accept tcp 5432 @app"),
            Ok(json!({
                "direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432",
                "remote_group": "app"
            }))
        );
        assert_eq!(
            parse_rule("out accept @dns"),
            Ok(json!({ "direction": "out", "action": "accept", "remote_group": "dns" }))
        );
        // 포트 범위와 프로토콜·포트의 짝은 서버가 본다.
        assert_eq!(
            parse_rule("in accept 99999"),
            Ok(json!({ "direction": "in", "action": "accept", "ports": "99999" }))
        );
        for bad in [
            "",
            "in",
            "accept in",
            "up accept",
            "in allow",
            "in accept sctp",
            "in accept tcp 22 10.0.0.0/8 extra",
            "in accept 10.0.0.0/8 tcp",
            "in accept tcp 10.0.0.0/8 22",
            "in accept tcp ssh",
            "in accept tcp 22-",
            "in accept tcp -22",
            "IN accept",
            "in accept @",
            "in accept @app 10.0.0.0/8",
            "in accept 10.0.0.0/8 @app",
            "in accept @app tcp",
        ] {
            let err = parse_rule(bad).unwrap_err();
            assert!(err.contains("in|out accept|drop"), "{bad:?}: {err}");
        }
    }

    #[test]
    fn parses_security_group_commands() {
        let parse = |args: &[&str]| {
            let mut argv = vec!["oplctl", "security-group"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::SecurityGroup { cmd } => cmd,
                _ => unreachable!(),
            })
        };
        let SecurityGroupCmd::Create {
            name,
            description,
            rules,
            mode,
            ..
        } = parse(&[
            "create",
            "web",
            "--description",
            "web servers",
            "--rule",
            "in accept tcp 443",
            "--rule",
            "in accept icmp",
        ])
        .unwrap()
        else {
            panic!("not create")
        };
        assert_eq!(
            security_group_create_body(&name, description.as_deref(), &rules, mode.as_deref()),
            json!({ "name": "web", "spec": {
                "description": "web servers",
                "rules": [
                    { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "443" },
                    { "direction": "in", "action": "accept", "protocol": "icmp" },
                ]
            }})
        );
        // 설명이 없으면 보내지 않는다. 규칙 없는 그룹도 된다.
        let SecurityGroupCmd::Create {
            name,
            description,
            rules,
            mode,
            ..
        } = parse(&["create", "empty"]).unwrap()
        else {
            panic!("not create")
        };
        assert_eq!(
            security_group_create_body(&name, description.as_deref(), &rules, mode.as_deref()),
            json!({ "name": "empty", "spec": { "rules": [] } })
        );
        assert!(parse(&["create", "web", "--rule", "in maybe"]).is_err());
        // 기록만(계획 89)
        let SecurityGroupCmd::Create {
            name,
            description,
            rules,
            mode,
            ..
        } = parse(&[
            "create",
            "db",
            "--mode",
            "audit",
            "--rule",
            "in accept tcp 5432 @app",
        ])
        .unwrap()
        else {
            panic!("not create")
        };
        assert_eq!(
            security_group_create_body(&name, description.as_deref(), &rules, mode.as_deref()),
            json!({ "name": "db", "spec": { "mode": "audit", "rules": [
                { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432", "remote_group": "app" }
            ] } })
        );
        assert!(parse(&["create", "db", "--mode", "log"]).is_err());
        assert!(matches!(
            parse(&["mode", "db", "enforce"]).unwrap(),
            SecurityGroupCmd::Mode { group, mode } if group == "db" && mode == "enforce"
        ));
        assert!(parse(&["mode", "db", "log"]).is_err());
        assert!(matches!(
            parse(&["rule", "add", "web", "out drop tcp 25", "--at", "2"]).unwrap(),
            SecurityGroupCmd::Rule { cmd: RuleCmd::Add { group, rule, at: Some(2) } }
                if group == "web" && rule["ports"] == "25"
        ));
        assert!(matches!(
            parse(&["rule", "rm", "web", "3"]).unwrap(),
            SecurityGroupCmd::Rule { cmd: RuleCmd::Rm { group, n: 3 } } if group == "web"
        ));
        assert!(parse(&["rule", "add", "web", "sideways accept"]).is_err());
        assert!(parse(&["rule", "rm", "web", "first"]).is_err());
        assert!(matches!(
            parse(&["get", "web"]).unwrap(),
            SecurityGroupCmd::Get { group } if group == "web"
        ));
        assert!(matches!(
            parse(&["delete", "web"]).unwrap(),
            SecurityGroupCmd::Delete { group } if group == "web"
        ));
        // 돌려 보기(계획 89-7): 지금 그룹의 모드는 두고 규칙만 파일의 것으로, 기간은 7일 전부터
        assert!(matches!(
            parse(&["simulate", "web", "-f", "-", "--since", "24h"]).unwrap(),
            SecurityGroupCmd::Simulate { group, since: Some(s), .. } if group == "web" && s == "24h"
        ));
        assert!(parse(&["simulate", "web"]).is_err());
        let rule =
            json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "443" });
        let current = json!({ "spec": { "mode": "audit", "rules": [] } });
        let now = 30 * 86_400_000;
        let want = json!({
            "groups": [{ "name": "web", "spec": { "mode": "audit", "rules": [rule] } }],
            "window": { "from": 23 * 86_400, "to": 30 * 86_400 },
        });
        for file in [
            json!([rule]),
            json!({ "rules": [rule] }),
            json!({ "name": "web", "spec": { "rules": [rule] } }),
        ] {
            assert_eq!(
                security_group_simulate_body("web", Some(&current), file, None, now).unwrap(),
                want
            );
        }
        let new = security_group_simulate_body("new", None, json!([]), Some("1d"), now).unwrap();
        assert_eq!(new["groups"][0]["spec"], json!({ "rules": [] }));
        assert_eq!(new["window"]["from"], 29 * 86_400);
        assert!(security_group_simulate_body("web", None, json!("x"), None, now).is_err());
    }

    /// 규칙 번호는 1부터다. 범위 밖이면 아무것도 바꾸지 않고 실패한다.
    #[test]
    fn adds_and_removes_rules_by_number() {
        let rule =
            |n: u16| json!({ "direction": "in", "action": "accept", "ports": n.to_string() });
        let group = json!({ "name": "web", "spec": { "rules": [rule(1), rule(2)] } });
        assert_eq!(
            rules_with(&group, rule(9), None).unwrap(),
            vec![rule(1), rule(2), rule(9)]
        );
        assert_eq!(
            rules_with(&group, rule(9), Some(1)).unwrap(),
            vec![rule(9), rule(1), rule(2)]
        );
        assert_eq!(
            rules_with(&group, rule(9), Some(3)).unwrap(),
            vec![rule(1), rule(2), rule(9)]
        );
        for at in [0, 4] {
            let err = rules_with(&group, rule(9), Some(at))
                .unwrap_err()
                .to_string();
            assert!(err.contains("use 1 to 3"), "{err}");
        }
        assert_eq!(rules_without(&group, 1).unwrap(), vec![rule(2)]);
        assert_eq!(rules_without(&group, 2).unwrap(), vec![rule(1)]);
        for n in [0, 3] {
            let err = rules_without(&group, n).unwrap_err().to_string();
            assert!(err.contains(&format!("has no rule {n}")), "{err}");
        }
        // 규칙이 없는 그룹은 응답에 rules가 비어 있다.
        let empty = json!({ "name": "e", "spec": { "rules": [] } });
        assert_eq!(rules_with(&empty, rule(1), None).unwrap(), vec![rule(1)]);
        assert!(rules_without(&empty, 1).is_err());
    }

    #[test]
    fn security_group_list_shows_rule_counts() {
        let rows: Vec<_> = [
            json!({ "name": "web", "spec": {
                "description": "web servers",
                "rules": [{ "direction": "in", "action": "accept" }, { "direction": "out", "action": "drop" }]
            }}),
            json!({ "name": "empty", "spec": { "rules": [] } }),
        ]
        .iter()
        .map(security_group_row)
        .collect();
        let mut out = Vec::new();
        table(&mut out, SECURITY_GROUP_HEADERS, &rows).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME   RULES  DESCRIPTION\n\
             web    2      web servers\n\
             empty  0      -\n"
        );
    }

    /// `--nic NETWORK[,sg=A+B]`. 그룹이 없으면 `security_groups`를 보내지 않는다.
    #[test]
    fn parses_nics_with_security_groups() {
        let nics = |args: &[&str]| {
            let mut argv = vec!["oplctl", "vm", "create", "web"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv).map(|cli| match cli.cmd {
                Cmd::Vm {
                    cmd: VmCmd::Create(c),
                } => c.nics.iter().map(nic_body).collect::<Vec<_>>(),
                _ => unreachable!(),
            })
        };
        assert_eq!(
            nics(&[
                "--nic",
                "user",
                "--nic",
                "lan,sg=web+db",
                "--nic",
                "dmz,sg=web"
            ])
            .unwrap(),
            vec![
                json!({ "network": "user", "model": "virtio" }),
                json!({ "network": "lan", "model": "virtio", "security_groups": ["web", "db"] }),
                json!({ "network": "dmz", "model": "virtio", "security_groups": ["web"] }),
            ]
        );
        for bad in [
            "",
            ",sg=web",
            "lan,",
            "lan,sg=",
            "lan,sg=web+",
            "lan,sg=+web",
            "lan,group=web",
            "lan,sg=web,sg=db",
            "t,ip=10.0.0",
            "t,ip=",
            "t,ip=10.0.0.5,ip=10.0.0.6",
        ] {
            assert!(nics(&["--nic", bad]).is_err(), "{bad:?}");
        }
        // SDN 주소(계획 65)
        assert_eq!(
            nics(&["--nic", "t,ip=10.0.0.5+fd00::5,sg=web"]).unwrap(),
            vec![
                json!({ "network": "t", "model": "virtio", "security_groups": ["web"],
                "ips": ["10.0.0.5", "fd00::5"] })
            ]
        );
    }

    #[test]
    fn nic_qos_parses_and_updates_one_nic() {
        let nic = parse_nic("lan,qos-out=100,qos-in=200,dscp=46").unwrap();
        assert_eq!(
            nic_body(&nic),
            json!({ "network": "lan", "model": "virtio",
                "qos": { "out_mbps": 100, "in_mbps": 200, "dscp": 46 } })
        );
        assert!(parse_nic("lan,qos-up=1").is_err());
        assert!(parse_nic("lan,dscp=300").is_err());
        assert!(nic_body(&parse_nic("lan").unwrap()).get("qos").is_none());
        let cli =
            Cli::try_parse_from(["oplctl", "vm", "nic-qos", "web", "1", "out=50", "burst=400"])
                .unwrap();
        let Cmd::Vm {
            cmd: VmCmd::NicQos { settings, .. },
        } = cli.cmd
        else {
            panic!("not nic-qos");
        };
        assert!(Cli::try_parse_from(["oplctl", "vm", "nic-qos", "web", "0", "up=1"]).is_err());
        assert!(
            Cli::try_parse_from(["oplctl", "vm", "nic-qos", "web", "0", "out=1", "--clear"])
                .is_err()
        );
        let vm = json!({ "name": "web", "spec": { "nics": [
            { "network": "a" },
            { "network": "b", "qos": { "in_mbps": 10, "dscp": 8 } }
        ] } });
        let (body, qos) = nic_qos_update(&vm, 1, &settings, false).unwrap();
        assert_eq!(
            body["spec"]["nics"][1]["qos"],
            json!({ "out_mbps": 50, "in_mbps": 10, "burst_kbit": 400, "dscp": 8 })
        );
        assert_eq!(qos.text(), "out=50 in=10 burst=400 dscp=8");
        assert!(body["spec"]["nics"][0].get("qos").is_none());
        let (cleared, _) = nic_qos_update(&vm, 1, &[], true).unwrap();
        assert!(cleared["spec"]["nics"][1].get("qos").is_none());
        assert!(nic_qos_update(&vm, 2, &settings, false).is_err());
        assert_eq!(
            nic_qos_lines(&vm),
            ["nic 1 (b): qos in=10 dscp=8".to_string()]
        );
    }

    #[test]
    fn parses_vm_nic_sg() {
        let cli = Cli::try_parse_from(["oplctl", "vm", "nic-sg", "web", "1", "a", "b"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::NicSg { vm, index: 1, groups } }
                if vm == "web" && groups == ["a", "b"]
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "nic-sg", "web", "0"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::NicSg { index: 0, groups, .. } } if groups.is_empty()
        ));
        assert!(Cli::try_parse_from(["oplctl", "vm", "nic-sg", "web"]).is_err());
        assert!(Cli::try_parse_from(["oplctl", "vm", "nic-sg", "web", "-1"]).is_err());
    }

    /// 그 NIC의 그룹만 바꾸고 나머지(다른 NIC, 다른 필드, 라벨)는 그대로 둔다.
    #[test]
    fn nic_groups_update_changes_one_nic() {
        let vm = json!({
            "name": "web",
            "revision": 4,
            "labels": { "team": "a" },
            "spec": {
                "memory_mib": 256,
                "nics": [
                    { "network": "user", "model": "virtio" },
                    { "network": "lan", "model": "virtio", "mac": "52:54:00:00:00:01", "security_groups": ["old"] },
                ],
            },
        });
        let groups = ["web".to_string(), "db".to_string()];
        assert_eq!(
            nic_groups_update(&vm, 1, &groups).unwrap(),
            json!({ "labels": { "team": "a" }, "spec": {
                "memory_mib": 256,
                "nics": [
                    { "network": "user", "model": "virtio" },
                    { "network": "lan", "model": "virtio", "mac": "52:54:00:00:00:01", "security_groups": ["web", "db"] },
                ],
            }})
        );
        assert_eq!(
            nic_groups_update(&vm, 1, &[]).unwrap()["spec"]["nics"][1]["security_groups"],
            json!([])
        );
        let err = nic_groups_update(&vm, 2, &groups).unwrap_err().to_string();
        assert_eq!(err, "VM web has no NIC 2 (2 NICs, numbered from 0)");
    }

    /// `import` 명령의 인자
    /// `vmware source …`·`vmware migration …`(계획 72)의 인자
    #[test]
    fn parses_vmware_commands() {
        use crate::vmware::{MigrationCmd, SourceCmd, VmwareCmd};
        let cli = Cli::try_parse_from([
            "oplctl",
            "vmware",
            "source",
            "add",
            "vc1",
            "--host",
            "vc",
            "--user",
            "u",
            "--fingerprint",
            "AB",
            "--vddk",
            "--vddk-libdir",
            "/opt/vddk",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vmware {
                cmd: VmwareCmd::Source {
                    cmd: SourceCmd::Add { .. }
                }
            }
        ));
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "vmware",
                "source",
                "add",
                "vc1",
                "--host",
                "vc",
                "--user",
                "u",
                "--vddk-libdir",
                "/x"
            ])
            .is_err()
        );
        let cli = Cli::try_parse_from([
            "oplctl",
            "vmware",
            "migration",
            "create",
            "wave1",
            "--source",
            "vc1",
            "--warm",
            "--vm",
            "DC1/vm/web01",
            "--vm",
            "vm-7",
            "--net",
            "VM Network=lan",
            "--datastore",
            "ds1=fast",
            "--sync-every",
            "2h",
            "--cutover-at",
            "2026-12-01T02:00:00Z",
            "--shutdown",
            "power-off",
            "--folders",
            "mirror",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vmware {
                cmd: VmwareCmd::Migration {
                    cmd: MigrationCmd::Create(_)
                }
            }
        ));
        // 따뜻한·차가운 가운데 하나, VM은 하나 이상
        for bad in [
            &["--source", "vc1", "--vm", "x"][..],
            &["--source", "vc1", "--warm", "--cold", "--vm", "x"],
            &["--source", "vc1", "--warm"],
            &[
                "--source",
                "vc1",
                "--warm",
                "--vm",
                "x",
                "--sync-every",
                "soon",
            ],
        ] {
            let mut argv = vec!["oplctl", "vmware", "migration", "create", "w"];
            argv.extend_from_slice(bad);
            assert!(Cli::try_parse_from(argv).is_err(), "{bad:?}");
        }
        for sub in [
            &["source", "list"][..],
            &["source", "browse", "vc1", "--path", "DC1/vm", "--refresh"],
            &["source", "set", "vc1", "--password", "--no-vddk"],
            &["source", "check", "vc1"],
            &["migration", "preflight", "w", "--vm", "web01"],
            &["migration", "start", "w"],
            &["migration", "pause", "w"],
            &["migration", "resume", "w"],
            &["migration", "cancel", "w"],
            &["migration", "delete", "w"],
            &["migration", "get", "w"],
            &["migration", "list"],
        ] {
            let mut argv = vec!["oplctl", "vmware"];
            argv.extend_from_slice(sub);
            assert!(Cli::try_parse_from(argv).is_ok(), "{sub:?}");
        }
    }

    /// `vm export`·`export …`(계획 72)의 인자
    #[test]
    fn parses_vm_export_and_export_commands() {
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "export",
            "web",
            "--pool",
            "nfs1",
            "--guest-os",
            "ubuntu64Guest",
            "--hw-version",
            "19",
            "--keep-macs",
            "--download",
            "web.ova",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Export(_)
            }
        ));
        assert!(Cli::try_parse_from(["oplctl", "vm", "export", "web"]).is_err());
        let cli = Cli::try_parse_from([
            "oplctl", "export", "download", "web-out", "-O", "x.ova", "--file", "web.ovf",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Export {
                cmd: Some(crate::vm_export::ExportCmd::Download { ref export, ref out_file, ref file }),
                ..
            } if export == "web-out" && out_file.as_deref() == Some("x.ova") && file.as_deref() == Some("web.ovf")
        ));
        for sub in [&["list"][..], &["get", "x"], &["delete", "x"]] {
            let mut argv = vec!["oplctl", "export"];
            argv.extend_from_slice(sub);
            assert!(Cli::try_parse_from(argv).is_ok(), "{sub:?}");
        }
        // 하위 명령 없는 `export`는 매니페스트 내보내기(계획 73) — 하위 명령과 섞을 수 없다.
        let cli = Cli::try_parse_from([
            "oplctl",
            "export",
            "--kind",
            "vm",
            "--folder",
            "/prod",
            "--minimal",
            "--dir",
            "out",
        ])
        .unwrap();
        assert!(matches!(cli.cmd, Cmd::Export { cmd: None, .. }));
        assert!(Cli::try_parse_from(["oplctl", "export", "--minimal", "list"]).is_err());
    }

    #[test]
    fn declarative_commands_parse() {
        for argv in [
            &[
                "oplctl",
                "apply",
                "-f",
                "a.yaml",
                "-f",
                "dir",
                "-R",
                "--set",
                "web",
                "--prune",
                "--prune-data",
                "--yes",
            ][..],
            &[
                "oplctl",
                "apply",
                "--plan",
                "plan.json",
                "--reason",
                "INC-1",
            ],
            &["oplctl", "plan", "-f", "a.yaml", "--out", "plan.json"],
            &["oplctl", "diff", "-f", "-"],
            &["oplctl", "set", "list"],
            &["oplctl", "set", "delete", "web"],
        ] {
            assert!(Cli::try_parse_from(argv).is_ok(), "{argv:?}");
        }
        // 가지치기는 묶음이, 데이터 가지치기는 가지치기가 있어야 한다. 저장한 계획과 파일은 함께 주지 않는다.
        for argv in [
            &["oplctl", "apply", "-f", "a", "--prune"][..],
            &["oplctl", "apply", "-f", "a", "--set", "s", "--prune-data"],
            &["oplctl", "apply", "--plan", "p", "-f", "a"],
        ] {
            assert!(Cli::try_parse_from(argv).is_err(), "{argv:?}");
        }
    }

    fn parse_import(args: &[&str]) -> Result<ImportCmd, clap::Error> {
        let mut argv = vec!["oplctl", "import"];
        argv.extend_from_slice(args);
        Cli::try_parse_from(argv).map(|cli| match cli.cmd {
            Cmd::Import { cmd } => cmd,
            _ => unreachable!(),
        })
    }

    /// `import run`의 인자를 요청 본문으로. `sources`는 가져오기의 원본 네트워크다.
    fn import_run(args: &[&str], sources: &[&str]) -> anyhow::Result<Value> {
        let mut argv = vec!["run", "web01"];
        argv.extend_from_slice(args);
        let ImportCmd::Run(run) = parse_import(&argv)? else {
            unreachable!()
        };
        let sources: Vec<String> = sources.iter().map(|s| s.to_string()).collect();
        import_run_body(&run, &sources)
    }

    #[test]
    fn parses_import_commands() {
        assert!(matches!(
            parse_import(&["ova", "/tmp/web01.ova", "--name", "web01"]).unwrap(),
            ImportCmd::Ova { file, name } if file == std::path::Path::new("/tmp/web01.ova") && name == "web01"
        ));
        assert!(matches!(parse_import(&["list"]).unwrap(), ImportCmd::List));
        assert!(matches!(
            parse_import(&["get", "web01"]).unwrap(),
            ImportCmd::Get { import } if import == "web01"
        ));
        assert!(matches!(
            parse_import(&["delete", "web01", "--force"]).unwrap(),
            ImportCmd::Delete { import, force: true } if import == "web01"
        ));
        // 가져오기 이름, 새 VM 이름과 풀은 꼭 준다.
        for args in [
            &["ova", "/tmp/web01.ova"][..],
            &["run", "web01", "--pool", "local"],
            &["run", "web01", "--name", "web"],
            &[
                "run",
                "web01",
                "--name",
                "web",
                "--pool",
                "local",
                "--disk-bus",
                "ide",
            ],
            &[
                "run",
                "web01",
                "--name",
                "web",
                "--pool",
                "local",
                "--net",
                "VM Network=",
            ],
            &[
                "run", "web01", "--name", "web", "--pool", "local", "--net", "=lan",
            ],
            &[
                "run", "web01", "--name", "web", "--pool", "local", "--net", "",
            ],
        ] {
            assert!(parse_import(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn import_run_builds_the_body() {
        // 주지 않은 값은 비워 두어 서버가 제안 값을 쓴다.
        assert_eq!(
            import_run(
                &[
                    "--name",
                    "web",
                    "--pool",
                    "local",
                    "--net",
                    "VM Network=lan",
                    "--net",
                    "DMZ=dmz",
                    "--net",
                    "a=b=lan"
                ],
                &["DMZ", "VM Network", "a=b"]
            )
            .unwrap(),
            json!({
                "name": "web", "pool": "local",
                "networks": { "VM Network": "lan", "DMZ": "dmz", "a=b": "lan" },
                "disk_bus": null, "nic_model": null, "firmware": null,
                "sockets": null, "cores": null, "memory_mib": null,
                "keep_macs": true
            })
        );
        assert_eq!(
            import_run(
                &[
                    "--name",
                    "web",
                    "--pool",
                    "local",
                    "--net",
                    "lan",
                    "--disk-bus",
                    "sata",
                    "--nic-model",
                    "e1000e",
                    "--firmware",
                    "bios",
                    "--sockets",
                    "2",
                    "--cores",
                    "4",
                    "--memory",
                    "8192",
                    "--new-macs"
                ],
                &["VM Network"]
            )
            .unwrap(),
            json!({
                "name": "web", "pool": "local",
                "networks": { "VM Network": "lan" },
                "disk_bus": "sata", "nic_model": "e1000e", "firmware": "bios",
                "sockets": 2, "cores": 4, "memory_mib": 8192,
                "keep_macs": false
            })
        );
        assert_eq!(
            import_run(
                &["--name", "web", "--pool", "p", "--disk-bus", "virtio-blk"],
                &[]
            )
            .unwrap()["disk_bus"],
            "virtio-blk"
        );
        // `=` 없는 --net은 원본 네트워크가 하나일 때만 쓴다.
        let err = import_run(
            &["--name", "web", "--pool", "p", "--net", "lan"],
            &["A", "B"],
        );
        assert_eq!(
            err.unwrap_err().to_string(),
            "--net lan needs SOURCE=NETWORK: vm-import web01 has 2 source networks (\"A\", \"B\")"
        );
        let err = import_run(&["--name", "web", "--pool", "p", "--net", "lan"], &[]);
        assert_eq!(
            err.unwrap_err().to_string(),
            "--net lan needs SOURCE=NETWORK: vm-import web01 has 0 source networks ()"
        );
    }

    fn sample_import() -> Value {
        json!({
            "id": "11111111-1111-1111-1111-111111111111",
            "name": "web01",
            "spec": {
                "node": "n-1",
                "source": { "ova": { "file_name": "web01.ova", "size_bytes": 3u64 << 29 } }
            },
            "status": {
                "phase": "ready",
                "source_vm": {
                    "name": "web01-src", "guest_os": "otherLinux64Guest", "firmware": "uefi",
                    "vcpus": 2, "cores_per_socket": 2, "memory_mib": 1024,
                    "disks": [
                        { "name": "disk0", "file": "web01-disk1.vmdk", "capacity_bytes": 10u64 << 30, "controller": "scsi" }
                    ],
                    "nics": [
                        { "network": "VM Network", "adapter": "vmxnet3", "mac": "00:50:56:aa:bb:cc" },
                        { "network": "DMZ", "adapter": "e1000" }
                    ]
                },
                "proposal": {
                    "sockets": 1, "cores": 2, "memory_mib": 1024, "firmware": "uefi",
                    "disk_bus": "virtio-blk", "nic_model": "virtio",
                    "networks": { "DMZ": null, "VM Network": "VM Network" }
                },
                "warnings": ["first warning", "second warning"],
                "error": "checksum mismatch for web01-disk1.vmdk"
            }
        })
    }

    #[test]
    fn source_networks_are_the_proposal_keys() {
        assert_eq!(source_networks(&sample_import()), ["DMZ", "VM Network"]);
        assert!(source_networks(&json!({ "status": {} })).is_empty());
    }

    #[test]
    fn import_list_shows_node_source_and_vm_names() {
        let nodes = [json!({ "id": "n-1", "name": "node1" })];
        let vms = [json!({ "id": "v-1", "name": "web" })];
        assert_eq!(
            import_row(&sample_import(), &nodes, &vms),
            ["web01", "node1", "web01-src", "ready", "-"]
        );
        // 만든 VM은 이름으로, 지운 VM·빠진 노드는 id로 보인다.
        let mut done = sample_import();
        done["status"]["phase"] = json!("done");
        done["status"]["vm"] = json!("v-1");
        assert_eq!(import_row(&done, &nodes, &vms)[3..], ["done", "web"]);
        assert_eq!(
            import_row(&done, &[], &[])[1..],
            ["n-1", "web01-src", "done", "v-1"]
        );
        // 원본을 읽지 못한 가져오기는 파일 이름을 보인다.
        let mut failed = sample_import();
        failed["status"] = json!({ "phase": "failed" });
        assert_eq!(import_row(&failed, &nodes, &vms)[2], "web01.ova");
    }

    #[test]
    fn import_get_shows_the_source_proposal_and_warnings() {
        let nodes = [json!({ "id": "n-1", "name": "node1" })];
        let mut out = Vec::new();
        print_import(&mut out, &sample_import(), &nodes, &[]).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\
vm-import: web01
node: node1
source: web01.ova (1.5GiB)
phase: ready
error: checksum mismatch for web01-disk1.vmdk
source vm: web01-src (otherLinux64Guest, uefi, 2 vCPUs, 2 cores per socket, 1024 MiB)
proposal: 1 sockets x 2 cores, 1024 MiB, uefi, virtio-blk disks, virtio NICs

DISK   FILE              SIZE     CONTROLLER
disk0  web01-disk1.vmdk  10.0GiB  scsi

NETWORK     ADAPTER  MAC                PROPOSED
VM Network  vmxnet3  00:50:56:aa:bb:cc  VM Network
DMZ         e1000    -                  -

warnings:
  first warning
  second warning
"
        );
        // 끝난 가져오기는 만든 VM을, 경고가 없으면 경고 줄을 뺀다.
        let mut done = sample_import();
        done["status"]["phase"] = json!("done");
        done["status"]["vm"] = json!("v-1");
        done["status"]["warnings"] = json!([]);
        done["status"]["error"] = Value::Null;
        let mut out = Vec::new();
        print_import(
            &mut out,
            &done,
            &nodes,
            &[json!({ "id": "v-1", "name": "web" })],
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("phase: done\nvm: web\nsource vm: "), "{text}");
        assert!(
            !text.contains("warnings") && !text.contains("error"),
            "{text}"
        );
    }

    /// `import ova`는 크기로 먼저 확인하고 실제 파일 이름과 함께 올린다.
    #[tokio::test]
    async fn import_ova_checks_then_uploads_with_the_file_name() {
        let dir = tempfile::tempdir().unwrap();
        // 본문이 없어야 작은 시험 서버가 요청 줄만 읽고 답할 수 있다.
        let file = dir.path().join("web01-export.ova");
        std::fs::write(&file, b"").unwrap();
        let (client, seen) = fake_api(|_| json!({ "name": "web01" })).await;
        let cmd = ImportCmd::Ova {
            file,
            name: "web01".into(),
        };
        let mut out = Vec::new();
        import(&client, cmd, false, &mut out).await.unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "POST /api/v1/vm-imports/ova/check?name=web01&size=0 HTTP/1.1",
                "POST /api/v1/vm-imports/ova?name=web01&file_name=web01-export.ova HTTP/1.1"
            ]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm-import web01 uploaded; review it with `orbivisorctl import get web01`\n"
        );
    }

    /// `=` 없는 `--net`이면 가져오기를 읽어 원본 네트워크를 찾고, 실행 Task를 기다린다.
    #[tokio::test]
    async fn import_run_reads_the_import_for_a_bare_net_and_waits() {
        let (client, seen) = fake_api(|path| {
            if path.starts_with("/api/v1/tasks/") {
                json!({ "id": "t1", "status": { "state": "succeeded" } })
            } else if path.ends_with("/run") {
                json!({ "id": "t1", "spec": {}, "status": { "state": "pending" } })
            } else {
                json!({ "status": { "proposal": { "networks": { "VM Network": null } } } })
            }
        })
        .await;
        let run = |args: &[&str]| {
            let mut argv = vec![
                "oplctl", "import", "run", "web01", "--name", "web", "--pool", "p",
            ];
            argv.extend_from_slice(args);
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::Import { cmd } => cmd,
                _ => unreachable!(),
            }
        };
        let mut out = Vec::new();
        import(&client, run(&["--net", "lan"]), false, &mut out)
            .await
            .unwrap();
        // SOURCE=NETWORK만 주면 읽지 않는다.
        import(&client, run(&["--net", "VM Network=lan"]), false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/vm-imports/web01 HTTP/1.1",
                "POST /api/v1/vm-imports/web01/run HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1",
                "POST /api/v1/vm-imports/web01/run HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1"
            ]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm web imported\nvm web imported\n"
        );
    }

    /// `import delete --force`는 `?force=true`로 보내고 서버의 알림을 보인다. 아니면 Task를 기다린다.
    #[tokio::test]
    async fn import_delete_force_shows_the_server_message() {
        let (client, seen) = fake_api(|_| {
            json!({ "message": "vm-import \"web01\" deleted; its files are left on node \"n1\" (x)" })
        })
        .await;
        let mut out = Vec::new();
        let cmd = ImportCmd::Delete {
            import: "web01".into(),
            force: true,
        };
        import(&client, cmd, false, &mut out).await.unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            ["DELETE /api/v1/vm-imports/web01?force=true HTTP/1.1"]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm-import \"web01\" deleted; its files are left on node \"n1\" (x)\n"
        );

        let (client, seen) = fake_api(|path| {
            if path.starts_with("/api/v1/tasks/") {
                json!({ "id": "t1", "status": { "state": "succeeded" } })
            } else {
                json!({ "id": "t1", "spec": {}, "status": { "state": "pending" } })
            }
        })
        .await;
        let mut out = Vec::new();
        let cmd = ImportCmd::Delete {
            import: "web01".into(),
            force: false,
        };
        import(&client, cmd, false, &mut out).await.unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "DELETE /api/v1/vm-imports/web01 HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1"
            ]
        );
        assert_eq!(String::from_utf8(out).unwrap(), "vm-import web01 deleted\n");
    }

    #[test]
    fn parses_import_esxi_commands() {
        let ImportCmd::EsxiBrowse { conn, fingerprint } =
            parse_import(&["esxi-browse", "--host", "esx1", "--user", "root"]).unwrap()
        else {
            unreachable!()
        };
        assert_eq!(fingerprint, None);
        // 포트와 데이터센터는 ESXi 기본값이다.
        assert_eq!(
            esxi_connection(&conn, fingerprint.as_deref(), "secret"),
            json!({
                "host": "esx1", "port": 443, "user": "root", "password": "secret",
                "datacenter": "ha-datacenter", "fingerprint": null
            })
        );
        let ImportCmd::Esxi {
            name,
            conn,
            fingerprint,
            datastore,
            vmx,
        } = parse_import(&[
            "esxi",
            "web01",
            "--host",
            "vc1",
            "--port",
            "8443",
            "--user",
            "admin@vsphere.local",
            "--datacenter",
            "DC1",
            "--datastore",
            "datastore1",
            "--vmx",
            "web01/web01.vmx",
            "--fingerprint",
            "AB:CD",
        ])
        .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(
            esxi_import_body(
                &name,
                &esxi_connection(&conn, Some(&fingerprint), "pw"),
                &datastore,
                &vmx
            ),
            json!({
                "name": "web01",
                "connection": {
                    "host": "vc1", "port": 8443, "user": "admin@vsphere.local", "password": "pw",
                    "datacenter": "DC1", "fingerprint": "AB:CD"
                },
                "datastore": "datastore1",
                "vmx": "web01/web01.vmx"
            })
        );
        // 만들기에는 지문·데이터스토어·.vmx가 꼭 있어야 하고, 비밀번호는 인자로 받지 않는다.
        let full = [
            "esxi",
            "web01",
            "--host",
            "esx1",
            "--user",
            "root",
            "--datastore",
            "ds",
            "--vmx",
            "a/a.vmx",
            "--fingerprint",
            "AB",
        ];
        assert!(parse_import(&full).is_ok());
        for skip in ["--datastore", "--vmx", "--fingerprint", "--host", "--user"] {
            let i = full.iter().position(|a| *a == skip).unwrap();
            let args: Vec<&str> = full[..i].iter().chain(&full[i + 2..]).copied().collect();
            assert!(parse_import(&args).is_err(), "{args:?}");
        }
        let mut with_password = full.to_vec();
        with_password.extend(["--password", "x"]);
        assert!(parse_import(&with_password).is_err());
        assert!(parse_import(&["esxi-browse", "--host", "esx1"]).is_err());

        // 비밀번호 파일(끝의 줄바꿈은 뺀다)
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("esxi-password");
        std::fs::write(&file, "VMware1!\n").unwrap();
        let mut with_file = full.to_vec();
        with_file.extend(["--password-file", file.to_str().unwrap()]);
        let ImportCmd::Esxi { conn, .. } = parse_import(&with_file).unwrap() else {
            unreachable!()
        };
        assert_eq!(esxi_password(&conn).unwrap(), "VMware1!");
    }

    fn sample_browse() -> Value {
        json!({
            "datastores": [
                {
                    "name": "datastore1",
                    "vms": [
                        {
                            "vmx": "web01/web01.vmx", "name": "web01", "guest_os": "ubuntu-64",
                            "vcpus": 2, "memory_mib": 1024, "disks": 1, "locked": false, "error": null
                        },
                        {
                            "vmx": "db/db.vmx", "name": "db", "guest_os": "", "vcpus": 0,
                            "memory_mib": 0, "disks": 0, "locked": true,
                            "error": "memsize is missing"
                        }
                    ]
                },
                { "name": "empty", "vms": [] }
            ]
        })
    }

    /// `import esxi-browse`는 연결을 보내고 데이터스토어의 VM을 표로 보인다. 읽지 못한 VM은 NAME
    /// 자리에 오류를 보인다.
    #[tokio::test]
    async fn import_esxi_browse_shows_the_vms() {
        let (client, seen) = fake_api(|_| sample_browse()).await;
        let mut out = Vec::new();
        let conn = json!({ "host": "esx1" });
        esxi_browse(&client, &conn, false, &mut out).await.unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            ["POST /api/v1/vm-imports/esxi/browse HTTP/1.1"]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\
DATASTORE   VMX              NAME                       GUEST      CPU  MEMORY  DISKS  LOCKED
datastore1  web01/web01.vmx  web01                      ubuntu-64  2    1.0GiB  1      false
datastore1  db/db.vmx        error: memsize is missing  -          -    -       -      true
"
        );
        // --json이면 응답 그대로
        let mut out = Vec::new();
        esxi_browse(&client, &conn, true, &mut out).await.unwrap();
        let printed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(printed, sample_browse());
    }

    /// 지문을 주지 않았거나(409 `untrusted_certificate`) 틀리면 서버 인증서의 지문으로 다시 하라고 알린다.
    #[tokio::test]
    async fn import_esxi_explains_an_untrusted_certificate() {
        let (client, _) = fake_api_status(|_| {
            (
                409,
                json!({
                    "code": "untrusted_certificate",
                    "message": "verify the ESXi certificate fingerprint",
                    "details": { "fingerprint": "AB:CD:EF" }
                }),
            )
        })
        .await;
        let conn = json!({ "host": "esx1" });
        let err = esxi_browse(&client, &conn, false, &mut Vec::new())
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "the ESXi certificate fingerprint is AB:CD:EF; check it and rerun with --fingerprint AB:CD:EF"
        );
        let body = esxi_import_body("web01", &conn, "ds", "a/a.vmx");
        let err = esxi_create(&client, &body, &mut Vec::new())
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "the ESXi certificate fingerprint is AB:CD:EF; check it and rerun with --fingerprint AB:CD:EF"
        );
        // 다른 오류는 서버의 메시지와 코드 그대로
        let (client, _) = fake_api_status(|_| {
            (
                400,
                json!({ "code": "esxi_auth", "message": "ESXi rejected the user name or password" }),
            )
        })
        .await;
        let err = esxi_browse(&client, &conn, false, &mut Vec::new())
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "ESXi rejected the user name or password (esxi_auth)"
        );
    }

    /// `import esxi`는 가져오기를 만들고 검토 명령을 알린다.
    #[tokio::test]
    async fn import_esxi_creates_the_import() {
        let (client, seen) = fake_api(|_| json!({ "name": "web01" })).await;
        let mut out = Vec::new();
        let body = esxi_import_body("web01", &json!({}), "ds", "a/a.vmx");
        esxi_create(&client, &body, &mut out).await.unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            ["POST /api/v1/vm-imports/esxi HTTP/1.1"]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm-import web01 created; review it with `orbivisorctl import get web01`\n"
        );
    }

    fn sample_esxi_import() -> Value {
        let mut i = sample_import();
        i["spec"]["source"] = json!({ "esxi": {
            "host": "esx1.example.com", "port": 443, "datacenter": "ha-datacenter",
            "datastore": "datastore1", "vmx": "web01/web01.vmx", "user": "root",
            "fingerprint": "AB:CD"
        } });
        i
    }

    /// ESXi에서 가져오면 SOURCE는 `esxi://호스트/데이터스토어/.vmx`다.
    #[test]
    fn import_list_and_get_show_an_esxi_source() {
        let url = "esxi://esx1.example.com/datastore1/web01/web01.vmx";
        assert_eq!(import_row(&sample_esxi_import(), &[], &[])[2], url);
        let mut out = Vec::new();
        print_import(&mut out, &sample_esxi_import(), &[], &[]).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with(&format!(
                "vm-import: web01\nnode: n-1\nsource: {url}\nphase: ready\n"
            )),
            "{text}"
        );
    }

    /// `node updates`는 확인 시각, 오류, 패키지 표, 잘렸는지를 보인다. `--refresh`면 다시 확인 Task를
    /// 기다린 뒤 읽는다.
    #[test]
    fn settings_set_takes_cpu_keys() {
        let body = settings_set_body(
            &[
                "cpu.baseline=auto".into(),
                "cpu.mask=avx512vbmi, aes".into(),
                "cpu.pinned=x86_64:Haswell-v4,-hle;aarch64:neoverse-n1".into(),
                "cpu.auto_flags=false".into(),
                "cpu.force=true".into(),
            ],
            &Value::Null,
        )
        .unwrap();
        assert_eq!(
            body,
            json!({ "cpu": {
                "baseline": "auto",
                "mask": ["avx512vbmi", "aes"],
                "pinned": [
                    { "arch": "x86_64", "model": "Haswell-v4", "flags": ["-hle"] },
                    { "arch": "aarch64", "model": "neoverse-n1" }
                ],
                "auto_flags": false,
                "force": true
            } })
        );
        assert_eq!(
            settings_set_body(&["cpu.mask=".into(), "cpu.pinned=".into()], &Value::Null).unwrap(),
            json!({ "cpu": { "mask": [], "pinned": [] } })
        );
        assert!(settings_set_body(&["cpu.pinned=Haswell".into()], &Value::Null).is_err());
        assert!(
            settings_set_body(&["cpu.pinned=x86_64:Haswell,hle".into()], &Value::Null).is_err()
        );
    }

    #[test]
    fn vm_cpu_options_parse() {
        let Cmd::Vm {
            cmd: VmCmd::Set(set),
        } = Cli::try_parse_from([
            "oplctl",
            "vm",
            "set",
            "web",
            "--cpu-model",
            "Icelake-Server",
            "--cpu-flags",
            "-avx512vbmi,+aes",
        ])
        .unwrap()
        .cmd
        else {
            unreachable!()
        };
        let vm = json!({ "spec": { "cpu": { "sockets": 1, "cores": 2 } } });
        assert_eq!(
            vm_set_spec(&vm, &set)["spec"]["cpu"],
            json!({ "sockets": 1, "cores": 2, "model": "Icelake-Server", "flags": ["-avx512vbmi", "+aes"] })
        );
        assert!(Cli::try_parse_from(["oplctl", "vm", "set", "web", "--cpu-flags", "avx"]).is_err());
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "vm",
                "set",
                "web",
                "--cpu-flags",
                "-aes",
                "--no-cpu-flags"
            ])
            .is_err()
        );
        let Cmd::Vm {
            cmd: VmCmd::Set(set),
        } = Cli::try_parse_from(["oplctl", "vm", "set", "web", "--no-cpu-flags"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        let vm = json!({ "spec": { "cpu": { "cores": 2, "flags": ["-aes"] } } });
        assert_eq!(vm_set_spec(&vm, &set)["spec"]["cpu"], json!({ "cores": 2 }));
        assert!(
            Cli::try_parse_from(["oplctl", "cpu", "models", "--arch", "x86_64", "--usable"])
                .is_ok()
        );
        assert!(Cli::try_parse_from(["oplctl", "node", "cpu", "n1", "--refresh"]).is_ok());
        assert!(Cli::try_parse_from(["oplctl", "vm", "cpu", "web"]).is_ok());
        // 계획 64
        assert!(Cli::try_parse_from(["oplctl", "vm", "numa", "web"]).is_ok());
        assert!(Cli::try_parse_from(["oplctl", "node", "topology", "n1", "--live"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "node",
                "resources",
                "n1",
                "--dedicated-cpus",
                "4-31",
                "--hugepages",
                "2M:1024@0",
                "--force"
            ])
            .is_ok()
        );
        let Cli {
            cmd: Cmd::Vm {
                cmd: VmCmd::Set(set),
            },
            ..
        } = Cli::try_parse_from(["oplctl", "vm", "set", "web", "--cpu-policy", "dedicated"])
            .unwrap()
        else {
            panic!("vm set");
        };
        let mut body = vm_set_spec(&json!({ "spec": { "cpu": { "cores": 2 } } }), &set);
        set.numa.apply(&mut body["spec"]).unwrap();
        assert_eq!(
            body["spec"]["cpu"],
            json!({ "cores": 2, "policy": "dedicated" })
        );
        for args in [
            vec![
                "oplctl",
                "vm",
                "create",
                "db",
                "--numa",
                "auto",
                "--hugepages",
                "1G",
            ],
            vec!["oplctl", "vm", "clone", "a", "b", "--numa", "none"],
            vec![
                "oplctl",
                "import",
                "run",
                "x",
                "--name",
                "y",
                "--pool",
                "p",
                "--cpu-policy",
                "dedicated",
            ],
            vec![
                "oplctl",
                "folder",
                "quota",
                "set",
                "/db",
                "--dedicated-vcpus",
                "8",
            ],
        ] {
            assert!(Cli::try_parse_from(&args).is_ok(), "{args:?}");
        }
    }

    #[tokio::test]
    async fn node_updates_shows_the_check() {
        fn reply(path: &str) -> Value {
            match path {
                "/api/v1/nodes/n1/updates/refresh" => json!({ "id": "t1" }),
                "/api/v1/tasks/t1" => json!({ "id": "t1", "status": { "state": "succeeded" } }),
                "/api/v1/nodes/n1" => json!({
                    "name": "n1",
                    "status": { "updates": {
                        "checked_at": 1_793_000_000,
                        "packages": [
                            { "name": "orbivisor", "current": "0.2.0", "candidate": "0.2.1" },
                            { "name": "linux-image-6.12.48+deb13-amd64", "current": null, "candidate": "6.12.48-1" }
                        ],
                        "truncated": true,
                        "error": null
                    } }
                }),
                "/api/v1/nodes/n2" => json!({
                    "name": "n2",
                    "status": { "updates": {
                        "checked_at": 1_793_000_000, "packages": [],
                        "error": "apt-get update -q failed (exit status: 100): E: no network"
                    } }
                }),
                "/api/v1/nodes/n3" => json!({
                    "name": "n3",
                    "status": { "updates": { "checked_at": 1_793_000_000, "packages": [], "error": null } }
                }),
                "/api/v1/nodes/n4" => json!({
                    "name": "n4",
                    "status": { "updates": { "checked_at": null, "packages": [], "error": null } }
                }),
                _ => json!({ "name": "w", "status": { "online": true } }),
            }
        }
        let (client, seen) = fake_api(reply).await;
        let run = |args: &'static [&'static str], json_out: bool| {
            let client = client.clone();
            async move {
                let Cmd::Node {
                    cmd: NodeCmd::Updates { node, refresh },
                } = Cli::try_parse_from(args).unwrap().cmd
                else {
                    unreachable!()
                };
                let mut out = Vec::new();
                node_updates(&client, &node, refresh, json_out, &mut out)
                    .await
                    .map(|()| String::from_utf8(out).unwrap())
            }
        };

        let text = run(&["oplctl", "node", "updates", "n1", "--refresh"], false)
            .await
            .unwrap();
        assert_eq!(
            text,
            "checked: 2026-10-26 07:33 UTC\n\
             PACKAGE                          CURRENT  CANDIDATE\n\
             orbivisor                        0.2.0    0.2.1\n\
             linux-image-6.12.48+deb13-amd64  -        6.12.48-1\n\
             (only the first 2 packages are shown)\n"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "POST /api/v1/nodes/n1/updates/refresh HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1",
                "GET /api/v1/nodes/n1 HTTP/1.1"
            ]
        );
        assert_eq!(
            run(&["oplctl", "node", "updates", "n2"], false)
                .await
                .unwrap(),
            "checked: 2026-10-26 07:33 UTC\n\
             error: apt-get update -q failed (exit status: 100): E: no network\n"
        );
        assert_eq!(
            run(&["oplctl", "node", "updates", "n3"], false)
                .await
                .unwrap(),
            "checked: 2026-10-26 07:33 UTC\nno updates available\n"
        );
        assert_eq!(
            run(&["oplctl", "node", "updates", "n4"], false)
                .await
                .unwrap(),
            "checked: never\n"
        );
        let err = run(&["oplctl", "node", "updates", "w"], false)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "node w does not check for updates");
        let shown: Value = serde_json::from_str(
            &run(&["oplctl", "node", "updates", "n3"], true)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(shown["packages"], json!([]));
    }

    /// `node upgrade`는 업그레이드 Task를 만들고 따라가는 방법을 알린다. `--wait`이면 Task를 기다린다.
    #[tokio::test]
    async fn node_upgrade_starts_the_task() {
        let (client, seen) = fake_api(|path| match path {
            "/api/v1/nodes/n1/upgrade" => json!({ "id": "t1" }),
            _ => json!({ "id": "t1", "status": { "state": "succeeded" } }),
        })
        .await;
        let run = |args: &'static [&'static str]| {
            let client = client.clone();
            async move {
                let Cmd::Node {
                    cmd: NodeCmd::Upgrade { node, wait },
                } = Cli::try_parse_from(args).unwrap().cmd
                else {
                    unreachable!()
                };
                let mut out = Vec::new();
                node_upgrade(&client, &node, wait, &mut out).await.unwrap();
                String::from_utf8(out).unwrap()
            }
        };

        assert_eq!(
            run(&["oplctl", "node", "upgrade", "n1"]).await,
            "upgrade of n1 started (task t1); follow it with `orbivisorctl task get t1`\n"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            ["POST /api/v1/nodes/n1/upgrade HTTP/1.1"]
        );
        seen.lock().unwrap().clear();
        assert_eq!(
            run(&["oplctl", "node", "upgrade", "n1", "--wait"]).await,
            "node n1 upgraded\n"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "POST /api/v1/nodes/n1/upgrade HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1"
            ]
        );
    }

    /// `node maintenance`는 on·off만 받는다. 노드를 읽어 라벨과 spec은 그대로 두고 `maintenance`만 바꿔
    /// 읽은 revision으로(`If-Match`) 다시 쓴다.
    #[tokio::test]
    async fn node_maintenance_puts_the_spec() {
        let run = |args: &'static [&'static str], base: String| async move {
            let Cmd::Node {
                cmd: NodeCmd::Maintenance { node, state, force },
            } = Cli::try_parse_from(args).unwrap().cmd
            else {
                unreachable!()
            };
            let client = Client::new(&base, None, None).unwrap();
            let mut out = Vec::new();
            let mut err = Vec::new();
            node_maintenance(
                &client,
                &node,
                state == Switch::On,
                force,
                &mut out,
                &mut err,
            )
            .await
            .unwrap();
            assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
            String::from_utf8(out).unwrap()
        };
        for args in [
            &["oplctl", "node", "maintenance", "n1"][..],
            &["oplctl", "node", "maintenance", "n1", "yes"][..],
        ] {
            assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
        }

        let (base, seen) = fake_api_bodies(|_| {
            json!({
                "name": "n1",
                "revision": 7,
                "labels": { "rack": "a" },
                "spec": { "address": "10.0.0.1:7443", "maintenance": false, "witness": false },
                "status": { "online": true }
            })
        })
        .await;
        assert_eq!(
            run(&["oplctl", "node", "maintenance", "n1", "on"], base.clone()).await,
            "node n1: maintenance on\n"
        );
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 2, "{seen:?}");
            assert_eq!(seen[0].line, "GET /api/v1/nodes/n1 HTTP/1.1");
            assert_eq!(seen[1].line, "PUT /api/v1/nodes/n1 HTTP/1.1");
            assert_eq!(seen[1].if_match.as_deref(), Some("7"));
            assert_eq!(
                seen[1].body,
                json!({
                    "labels": { "rack": "a" },
                    "spec": { "address": "10.0.0.1:7443", "maintenance": true, "witness": false }
                })
            );
        }
        seen.lock().unwrap().clear();
        assert_eq!(
            run(&["oplctl", "node", "maintenance", "n1", "off"], base).await,
            "node n1: maintenance off\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[1].body["spec"]["maintenance"], false);
        // 끄면 그 노드의 비우기 Task를 찾아본다(없으면 경고하지 않는다).
        assert_eq!(seen[2].line, "GET /api/v1/tasks HTTP/1.1");
    }

    /// `node roles`는 api·none·default만 받고, 노드의 spec에서 `roles`만 바꿔(default는 null) 다시 쓴다.
    #[tokio::test]
    async fn node_roles_puts_the_spec() {
        assert!(roles_value("observer").is_err());
        let (base, seen) = fake_api_bodies(|_| {
            json!({
                "name": "n1",
                "revision": 3,
                "spec": { "address": "10.0.0.1:7443", "maintenance": false, "witness": false },
                "status": { "online": true }
            })
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        for (arg, want) in [
            ("none", json!([])),
            ("api", json!(["api"])),
            ("default", Value::Null),
        ] {
            seen.lock().unwrap().clear();
            let Cmd::Node {
                cmd: NodeCmd::Roles { node, roles },
            } = Cli::try_parse_from(["oplctl", "node", "roles", "n1", arg])
                .unwrap()
                .cmd
            else {
                unreachable!()
            };
            let mut out = Vec::new();
            node_roles(&client, &node, &roles, &mut out).await.unwrap();
            assert_eq!(
                String::from_utf8(out).unwrap(),
                format!("node n1: roles {arg}\n")
            );
            let seen = seen.lock().unwrap();
            assert_eq!(seen[1].line, "PUT /api/v1/nodes/n1 HTTP/1.1");
            assert_eq!(seen[1].if_match.as_deref(), Some("3"));
            assert_eq!(
                seen[1].body,
                json!({
                    "labels": {},
                    "spec": {
                        "address": "10.0.0.1:7443", "maintenance": false, "witness": false,
                        "roles": want
                    }
                }),
                "{arg}"
            );
        }
        let err = node_roles(&client, "n1", "web", &mut Vec::new())
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("use api, none or default"),
            "{err}"
        );
    }

    /// `cluster ca`는 `GET /cluster/ca`의 PEM을 그대로 찍는다(끝 줄바꿈 하나).
    #[tokio::test]
    async fn cluster_ca_prints_the_pem() {
        let (client, seen) =
            fake_api(|_| json!("-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----\n"))
                .await;
        let mut out = Vec::new();
        cluster(
            &client,
            ClusterCmd::Ca { cmd: None },
            Output::Table,
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----\n"
        );
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            ["GET /api/v1/cluster/ca HTTP/1.1"]
        );
        assert!(matches!(
            Cli::try_parse_from(["oplctl", "cluster", "ca"])
                .unwrap()
                .cmd,
            Cmd::Cluster {
                cmd: ClusterCmd::Ca { cmd: None }
            }
        ));
    }

    /// `cluster api-endpoints`는 표, JSON, HAProxy `server` 줄로 찍는다. `-o haproxy`는 이 명령에만 쓴다.
    #[tokio::test]
    async fn api_endpoints_print_a_table_json_or_haproxy_servers() {
        let (client, seen) = fake_api(|_| {
            json!({ "items": [
                { "name": "n1", "address": "10.0.0.1:8006", "zone": "rack-a" },
                { "name": "n2", "address": "[fd00::2]:8006", "zone": null },
            ] })
        })
        .await;
        let print = |output: Output| {
            let client = client.clone();
            async move {
                let mut out = Vec::new();
                cluster(&client, ClusterCmd::ApiEndpoints, output, &mut out)
                    .await
                    .unwrap();
                String::from_utf8(out).unwrap()
            }
        };
        assert_eq!(
            print(Output::Table).await,
            "NAME  ADDRESS         ZONE\n\
             n1    10.0.0.1:8006   rack-a\n\
             n2    [fd00::2]:8006  -\n"
        );
        let json: Value = serde_json::from_str(&print(Output::Json).await).unwrap();
        assert_eq!(json[1]["address"], "[fd00::2]:8006");
        assert_eq!(
            print(Output::Haproxy).await,
            "server n1 10.0.0.1:8006 check ssl verify required ca-file /etc/haproxy/orbivisor-ca.pem\n\
             server n2 [fd00::2]:8006 check ssl verify required ca-file /etc/haproxy/orbivisor-ca.pem\n"
        );
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .all(|l| l == "GET /api/v1/cluster/api-endpoints HTTP/1.1")
        );
        let err = run(["oplctl", "-o", "haproxy", "node", "list"], &mut Vec::new())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("only for"), "{err}");
    }

    /// `GET /cluster`가 실패해도 `node list`는 목록을 보이고 VOTER는 `-`다.
    #[tokio::test]
    async fn node_list_survives_a_failing_cluster_view() {
        let (client, seen) = fake_api_status(|path| {
            if path == "/api/v1/cluster" {
                (503, json!({ "error": "no quorum" }))
            } else {
                (
                    200,
                    json!({ "items": [{
                        "id": "id-a",
                        "name": "a",
                        "spec": { "address": "10.0.0.1:8006", "maintenance": false, "witness": false },
                        "status": { "online": true, "cpus": 4, "memory_mib": 1024 },
                    }] }),
                )
            }
        })
        .await;
        let mut out = Vec::new();
        node_list(&client, false, &mut out).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        let row: Vec<&str> = text.lines().nth(1).unwrap().split_whitespace().collect();
        let voter = NODE_HEADERS.iter().position(|h| *h == "VOTER").unwrap();
        assert_eq!(row[voter], "-", "{text}");
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/nodes HTTP/1.1",
                "GET /api/v1/cluster HTTP/1.1",
                "GET /api/v1/node-trust HTTP/1.1"
            ]
        );
    }

    /// 유지보수를 끄면 그 노드의 끝나지 않은 비우기가 멈춘다고 stderr에 알린다.
    #[tokio::test]
    async fn node_maintenance_off_warns_about_a_running_drain() {
        let (base, _) = fake_api_bodies(|path| {
            if path == "/api/v1/tasks" {
                let drain = |id: &str, node: &str, state: &str| {
                    json!({
                        "id": id,
                        "spec": { "op": { "kind": "node-drain" }, "target": node, "node": node },
                        "status": { "state": state }
                    })
                };
                json!({ "items": [
                    drain("t1", "id-1", "failed"),
                    drain("t2", "id-2", "running"),
                    drain("t3", "id-1", "running"),
                ] })
            } else {
                json!({
                    "id": "id-1",
                    "name": "n1",
                    "revision": 7,
                    "spec": { "address": "10.0.0.1:7443", "maintenance": true, "witness": false },
                    "status": { "online": true }
                })
            }
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let mut out = Vec::new();
        let mut err = Vec::new();
        node_maintenance(&client, "n1", false, false, &mut out, &mut err)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node n1: maintenance off\n"
        );
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "warning: the running drain of n1 stops (task t3)\n"
        );
    }

    /// 유지보수는 이미 꺼졌으므로, 비우기 Task를 찾아보지 못해도 경고만 하고 성공한다.
    #[tokio::test]
    async fn node_maintenance_off_succeeds_when_tasks_cannot_be_read() {
        let (client, _) = fake_api_status(|path| {
            if path == "/api/v1/tasks" {
                (
                    500,
                    json!({ "code": "internal", "message": "tasks unavailable" }),
                )
            } else {
                (
                    200,
                    json!({
                        "id": "id-1",
                        "name": "n1",
                        "revision": 7,
                        "spec": { "address": "10.0.0.1:7443", "maintenance": true, "witness": false },
                        "status": { "online": true }
                    }),
                )
            }
        })
        .await;
        let mut out = Vec::new();
        let mut err = Vec::new();
        node_maintenance(&client, "n1", false, false, &mut out, &mut err)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node n1: maintenance off\n"
        );
        let err = String::from_utf8(err).unwrap();
        assert!(
            err.starts_with("warning: cannot check for a running drain: ")
                && err.contains("tasks unavailable"),
            "{err}"
        );
    }

    /// 읽은 뒤 노드가 바뀌어 PUT이 `revision_mismatch`면 다시 읽어 쓴다.
    #[tokio::test]
    async fn node_maintenance_retries_a_revision_mismatch() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let (client, seen) = fake_api_status(move |_| {
            // GET, PUT(409), GET, PUT 차례다.
            match calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                1 => (
                    409,
                    json!({ "code": "revision_mismatch", "message": "node n1 changed" }),
                ),
                _ => (
                    200,
                    json!({
                        "id": "id-1",
                        "name": "n1",
                        "revision": 7,
                        "spec": { "address": "10.0.0.1:7443", "maintenance": false, "witness": false },
                        "status": { "online": true }
                    }),
                ),
            }
        })
        .await;
        let mut out = Vec::new();
        node_maintenance(&client, "n1", true, false, &mut out, &mut Vec::new())
            .await
            .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "node n1: maintenance on\n");
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/nodes/n1 HTTP/1.1",
                "PUT /api/v1/nodes/n1 HTTP/1.1",
                "GET /api/v1/nodes/n1 HTTP/1.1",
                "PUT /api/v1/nodes/n1 HTTP/1.1",
            ]
        );
    }

    /// `node drain`은 비우기 Task를 만들고 따라가는 방법을 알린다. `--wait`이면 Task를 기다리고, Task가
    /// 실패하면(옮기지 못한 VM) 그 오류로 끝난다.
    #[tokio::test]
    async fn node_drain_starts_the_task() {
        let (client, seen) = fake_api(|path| match path {
            "/api/v1/nodes/n1/drain" => json!({ "id": "t1" }),
            "/api/v1/nodes/n2/drain" => json!({ "id": "t2" }),
            "/api/v1/tasks/t2" => json!({ "id": "t2", "status": {
                "state": "failed",
                "error": "1 VM(s) were not moved: db (disks on a local pool)"
            } }),
            _ => json!({ "id": "t1", "status": { "state": "succeeded" } }),
        })
        .await;
        let run = |args: &'static [&'static str]| {
            let client = client.clone();
            async move {
                let Cmd::Node {
                    cmd: NodeCmd::Drain { node, wait, force },
                } = Cli::try_parse_from(args).unwrap().cmd
                else {
                    unreachable!()
                };
                let mut out = Vec::new();
                node_drain(&client, &node, wait, force, &mut out)
                    .await
                    .map(|()| String::from_utf8(out).unwrap())
            }
        };

        assert_eq!(
            run(&["oplctl", "node", "drain", "n1"]).await.unwrap(),
            "drain of n1 started (task t1); follow it with `orbivisorctl task get t1`\n"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            ["POST /api/v1/nodes/n1/drain HTTP/1.1"]
        );
        seen.lock().unwrap().clear();
        assert_eq!(
            run(&["oplctl", "node", "drain", "n1", "--wait"])
                .await
                .unwrap(),
            "node n1 drained\n"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "POST /api/v1/nodes/n1/drain HTTP/1.1",
                "GET /api/v1/tasks/t1 HTTP/1.1"
            ]
        );
        let err = run(&["oplctl", "node", "drain", "n2", "--wait"])
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "task t2 failed: 1 VM(s) were not moved: db (disks on a local pool)"
        );
    }

    /// `placement set`은 준 값만 `placement`에 담고, 아무것도 없으면 오류다.
    #[test]
    fn placement_set_body_sends_only_given_values() {
        let parse = |args: &[&str]| -> PlacementSet {
            let mut argv = vec!["oplctl", "placement", "set"];
            argv.extend(args);
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::Placement {
                    cmd: PlacementCmd::Set(s),
                } => s,
                _ => panic!("not placement set"),
            }
        };
        assert_eq!(
            placement_set_body(&parse(&["--mode", "auto"])).unwrap(),
            json!({ "placement": { "mode": "auto" } })
        );
        assert_eq!(
            placement_set_body(&parse(&[
                "--mode",
                "off",
                "--policy",
                "pack",
                "--threshold",
                "20"
            ]))
            .unwrap(),
            json!({ "placement": { "mode": "off", "policy": "pack", "threshold": 20 } })
        );
        let err = placement_set_body(&parse(&[])).unwrap_err();
        assert_eq!(err.to_string(), "give --mode, --policy or --threshold");
        for bad in [
            &["--mode", "manual"][..],
            &["--policy", "spread"],
            &["--threshold", "x"],
        ] {
            let mut argv = vec!["oplctl", "placement", "set"];
            argv.extend(bad);
            assert!(Cli::try_parse_from(argv).is_err(), "{bad:?}");
        }
        assert!(Cli::try_parse_from(["oplctl", "placement", "status"]).is_ok());
    }

    /// `capacity` 행: 공유 vCPU/공유 스레드와 전용 잡힘/전용을 따로, 오버커밋·사용률·사용 메모리가 없으면 `-`, 로컬 풀은 합
    #[test]
    fn capacity_rows() {
        let node = json!({
            "node": "svc01", "online": true,
            "cpu": { "threads": 16, "reserved": 2, "dedicated_total": 4, "dedicated_used": 2,
                     "vcpus_allocated": 20, "vcpus_running": 12, "vcpus_shared": 18,
                     "overcommit": 1.8, "use_pct": 37.25 },
            "memory": { "total_mib": 65536, "reserved_mib": 8192, "allocated_mib": 40960,
                        "allocated_hugepages_mib": 8192, "used_mib": 16384 },
            "storage": [
                { "pool": "local", "ready": true, "total_bytes": 1u64 << 40, "used_bytes": 1u64 << 38,
                  "provisioned_bytes": 1u64 << 39, "volumes": 3 },
                { "pool": "fast", "ready": true, "total_bytes": 1u64 << 40, "used_bytes": 0,
                  "provisioned_bytes": 1u64 << 39, "volumes": 1 }
            ]
        });
        assert_eq!(
            capacity_node_row(&node),
            [
                "svc01",
                "yes",
                "18/10",
                "x1.80",
                "2/4",
                "37.2%",
                "32.0GiB/56.0GiB",
                "16.0GiB",
                "1.0TiB/2.0TiB"
            ]
        );
        let bare = json!({
            "node": "svc02", "online": false,
            "cpu": { "threads": 0, "reserved": 0, "dedicated_total": 0, "dedicated_used": 0,
                     "vcpus_allocated": 0, "vcpus_running": 0, "vcpus_shared": 0 },
            "memory": { "total_mib": 0, "reserved_mib": 0, "allocated_mib": 0 },
            "storage": []
        });
        assert_eq!(
            capacity_node_row(&bare),
            ["svc02", "no", "0/0", "-", "0/0", "-", "0B/0B", "-", "-"]
        );
        let pool = json!({ "pool": "ceph", "total_bytes": 1024, "used_bytes": 0,
                           "provisioned_bytes": 2048, "volumes": 2, "nodes_ready": 1, "nodes": 2 });
        assert_eq!(
            capacity_pool_row(&pool),
            ["ceph", "2.0KiB", "0B", "1.0KiB", "2", "1/2"]
        );
    }

    /// 계획 86: `capacity`의 한도 줄은 서버가 보낸 수로 "allocated 3 / 32 (8 threads × 4.0, cluster)"를 만들고 넘침을
    /// 붙인다. 한도가 없으면 줄이 없다.
    #[test]
    fn capacity_limit_lines_read_allocated_over_allocatable() {
        let node = json!({
            "node": "svc01",
            "limits": { "cpu_pct": 400, "memory_pct": 100, "source": "cluster", "shared_threads": 8,
                        "normal_memory_mib": 16384, "vcpus_allocatable": 32, "memory_allocatable_mib": 16384,
                        "vcpus_committed": 3, "memory_committed_mib": 12288, "over_cpu": false,
                        "over_memory": false }
        });
        assert_eq!(
            capacity_limit_line(&node).unwrap(),
            "svc01: vCPU allocated 3 / 32 (8 threads × 4.0, cluster); memory allocated 12.0GiB / 16.0GiB (16.0GiB × 1.0, cluster)"
        );
        let over = json!({
            "node": "svc02",
            "limits": { "cpu_pct": 125, "memory_pct": 90, "source": "node", "shared_threads": 8,
                        "normal_memory_mib": 1024, "vcpus_allocatable": 10, "memory_allocatable_mib": 921,
                        "vcpus_committed": 12, "memory_committed_mib": 1000, "over_cpu": true,
                        "over_memory": true }
        });
        assert!(
            capacity_limit_line(&over)
                .unwrap()
                .ends_with("(8 threads × 1.25, this node); memory allocated 1000.0MiB / 921.0MiB (1.0GiB × 0.9, this node) — over (cpu, memory)"),
            "{:?}",
            capacity_limit_line(&over)
        );
        assert_eq!(capacity_limit_line(&json!({ "node": "old" })), None);
    }

    /// 계획 86: `overcommit preview`의 인자(배수·노드)와 표·끝 줄(지금 한도가 없으면 unlimited)
    #[test]
    fn overcommit_preview_args_rows_and_lines() {
        let cli = Cli::try_parse_from([
            "oplctl",
            "overcommit",
            "preview",
            "--cpu",
            "4",
            "--memory",
            "1.2",
            "--node",
            "svc02",
        ])
        .unwrap();
        match cli.cmd {
            Cmd::Overcommit {
                cmd: OvercommitCmd::Preview { cpu, memory, node },
            } => {
                assert_eq!(
                    (cpu.as_deref(), memory.as_deref(), node.as_deref()),
                    (Some("4"), Some("1.2"), Some("svc02"))
                );
            }
            _ => panic!("not overcommit preview"),
        }
        assert!(Cli::try_parse_from(["oplctl", "overcommit", "preview"]).is_ok());
        // forecast의 비율은 주지 않으면 설정을 따른다(서버).
        let cli = Cli::try_parse_from(["oplctl", "forecast"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Forecast {
                vcpu_ratio: None,
                ..
            }
        ));

        let limits = |committed: u64, allocatable: u64, pct: u64, over: bool| {
            json!({ "cpu_pct": pct, "memory_pct": 100, "source": "cluster", "shared_threads": 8,
                    "normal_memory_mib": 8192, "vcpus_allocatable": allocatable,
                    "memory_allocatable_mib": 8192, "vcpus_committed": committed,
                    "memory_committed_mib": 1024, "over_cpu": over, "over_memory": false })
        };
        let row = json!({ "node": "svc01", "after": limits(10, 8, 100, true) });
        assert_eq!(
            overcommit_preview_row(&row),
            [
                "svc01",
                "unlimited -> 10/8",
                "unlimited -> 1.0GiB/8.0GiB",
                "×1.0/×1.0",
                "cpu"
            ]
        );
        let row = json!({ "node": "svc01", "before": limits(10, 32, 400, false),
                          "after": limits(10, 8, 100, true) });
        assert_eq!(overcommit_preview_row(&row)[1], "10/32 -> 10/8");
        assert_eq!(overcommit_preview_row(&row)[3], "×4.0/×1.0 -> ×1.0/×1.0");
        let p = json!({
            "totals_before": { "vcpus_allocatable": 64, "memory_allocatable_mib": 16384 },
            "totals_after": { "vcpus_allocatable": 16, "memory_allocatable_mib": 16384 },
            "over": ["svc01"],
            "blocked_vms": [{ "name": "db", "reason": "no node has room" }],
            "hidden_vms": 2,
            "ha_before": "ok", "ha_after": "degraded"
        });
        assert_eq!(
            overcommit_preview_lines(&p),
            [
                "allocatable vCPU 64 -> 16, memory 16.0GiB -> 16.0GiB",
                "over the limit at once: svc01 (running VMs keep running; new starts are refused)",
                "could no longer start: db (no node has room)",
                "could no longer start: 2 VM(s) you cannot see",
                "HA N+1: ok -> degraded",
            ]
        );
        let p = json!({ "totals_after": { "vcpus_allocatable": 16, "memory_allocatable_mib": 1024 },
                        "over": [], "blocked_vms": [] });
        assert_eq!(
            overcommit_preview_lines(&p),
            [
                "allocatable vCPU unlimited -> 16, memory unlimited -> 1.0GiB",
                "no node would be over its limit",
            ]
        );
    }

    /// `forecast`의 줄: 단위마다 값, 하루 증가의 부호, 날짜(UTC), 범위, 상태 꼬리표
    #[test]
    fn forecast_rows_show_values_dates_and_status() {
        let day = |d: i64| json!(d * 86_400_000);
        let f = json!({
            "cluster": {
                "cpu": { "status": "ok", "unit": "cores", "current": 4.7, "capacity": 8.0,
                         "slope_per_day": 0.1, "warn_at": day(20_000), "full_at": day(20_033),
                         "full_range": { "early": day(20_030), "late": day(20_040) }, "unsteady": true },
                "memory": { "status": "insufficient_data", "unit": "mib", "current": 2048.0,
                            "capacity": 16384.0, "days_needed": 3 },
                "vcpus_alloc": { "status": "no_growth", "unit": "vcpus", "current": 6.0, "capacity": 32.0,
                                 "slope_per_day": -0.5 },
                "memory_alloc": { "status": "ok", "unit": "mib", "current": 1024.0, "capacity": 16384.0,
                                  "slope_per_day": 512.0, "full_at": day(20_010),
                                  "full_range": { "early": day(20_005) } }
            },
            "nodes": [{ "node": "svc01", "cpu": {}, "memory": {}, "vcpus_alloc": {}, "memory_alloc": {},
                        "data_fs": { "status": "beyond_horizon", "unit": "mib" } }],
            "pools": [{ "pool": "ceph", "used": { "status": "already_full", "unit": "mib" }, "provisioned": {} }],
            "partial": { "unreachable": [], "unsupported": [], "unknown_pools": [] }
        });
        let rows = forecast_rows(&f);
        assert_eq!(rows.len(), 4 + 5 + 2);
        assert_eq!(
            rows[0],
            [
                "cluster",
                "cpu",
                "4.70",
                "8.00",
                "+0.10",
                "2024-10-04",
                "2024-11-06 (2024-11-03 ~ 2024-11-13)",
                "ok (unsteady)"
            ]
        );
        assert_eq!(
            rows[1],
            [
                "cluster",
                "memory",
                "2.0GiB",
                "16.0GiB",
                "-",
                "-",
                "-",
                "insufficient_data (3 more days)"
            ]
        );
        assert_eq!(rows[2][2..5], ["6", "32", "-0.50"]);
        assert_eq!(rows[3][4], "+512.0MiB");
        assert_eq!(rows[3][6], "2024-10-14 (2024-10-09 ~ later)");
        assert_eq!(rows[8][..2], ["svc01", "data_fs"]);
        assert_eq!(rows[8][7], "beyond_horizon");
        assert_eq!(rows[9][..2], ["pool ceph", "used"]);
        assert_eq!(rows[10][7], "-");
    }

    /// `placement status`의 머리 줄(빠진 설정은 기본값)과 노드 행(요약이 없으면 `-`)
    #[test]
    fn placement_status_lines_and_rows() {
        let status = json!({
            "leader": "00000000-0000-0000-0000-000000000001",
            "settings": {},
            "nodes": [],
            "recommendations": []
        });
        assert_eq!(
            placement_status_lines(&status),
            [
                "mode: recommend  policy: balance  threshold: 15%",
                "imbalance: -",
                "last run: -  next run: -"
            ]
        );
        let status = json!({
            "settings": { "mode": "auto", "policy": "pack", "threshold": 20 },
            "imbalance": { "cpu_pct": 182, "mem_pct": 238, "total_pct": 210 },
            "last_run": 1_793_000_000,
            "next_run": 1_793_000_300,
            "paused": "a node is in maintenance",
        });
        assert_eq!(
            placement_status_lines(&status),
            [
                "mode: auto  policy: pack  threshold: 20%",
                "imbalance: 21.0% (cpu 18.2%, memory 23.8%)",
                "last run: 2026-10-26 07:33 UTC  next run: 2026-10-26 07:38 UTC",
                "paused: a node is in maintenance"
            ]
        );
        let fresh = json!({
            "node": "00000000-0000-0000-0000-000000000001", "name": "n1",
            "cpu1_pct": 905, "cpu5_pct": 850, "mem_used_mib": 4096,
            "mem_allocated_mib": 2048, "mem_total_mib": 8192,
            "cpu_use_pct": 850, "mem_use_pct": 500, "vms": 2, "age_secs": 3
        });
        assert_eq!(
            placement_node_row(&fresh),
            [
                "n1", "90.5%", "85.0%", "4.0GiB", "2.0GiB", "8.0GiB", "85.0%", "50.0%", "2", "3s"
            ]
        );
        let unknown = json!({
            "node": "00000000-0000-0000-0000-000000000002", "name": "n2",
            "mem_allocated_mib": 0, "mem_total_mib": 8192,
            "cpu_use_pct": 850, "mem_use_pct": 0, "vms": 0
        });
        assert_eq!(
            placement_node_row(&unknown),
            [
                "n2", "-", "-", "-", "0B", "8.0GiB", "85.0%", "0.0%", "0", "-"
            ]
        );
    }

    /// `placement recommendations`의 행(id 끝 12자, 효과 0.1% 단위, 비용 MiB)
    #[test]
    fn recommendation_rows() {
        let r = json!({
            "id": "01a1d94a-4077-71cf-87cd-b31828a18c08",
            "vm": "01a1d949-c903-733a-9e5c-879b16c48048", "vm_name": "web",
            "from": "01a1d949-c559-72a7-ad90-8a2021b63e4a", "from_name": "n1",
            "to": "01a1d949-c574-70e0-9bc5-813969017b7e", "to_name": "n2",
            "reason": "balance", "gain_pct": 109, "cost_mib": 4096
        });
        assert_eq!(
            recommendation_row(&r),
            [
                "b31828a18c08",
                "web",
                "n1",
                "n2",
                "balance",
                "10.9%",
                "4.0GiB"
            ]
        );
        assert!(Cli::try_parse_from(["oplctl", "placement", "recommendations"]).is_ok());
        assert!(matches!(
            Cli::try_parse_from(["oplctl", "placement", "apply", "01a1"]).unwrap().cmd,
            Cmd::Placement { cmd: PlacementCmd::Apply { id } } if id == "01a1"
        ));
        assert!(Cli::try_parse_from(["oplctl", "placement", "apply"]).is_err());
    }

    /// `placement apply`는 id 전체·앞부분·끝부분(표의 ID)으로 추천을 찾는다(대소문자 무시). 없거나 여럿이면 오류다.
    /// 한 회차의 추천은 UUIDv7이라 앞부분이 같다.
    #[test]
    fn find_recommendation_by_prefix_or_suffix() {
        let list = [
            json!({ "id": "01a1d94a-4077-71cf-87cd-b31828a18c08", "vm_name": "web" }),
            json!({ "id": "01a1d94a-4077-72cf-91aa-0123456789ab", "vm_name": "db" }),
        ];
        let id =
            |key: &str| recommendation_row(find_recommendation(&list, key).unwrap())[0].clone();
        assert_eq!(id("B31828A18C08"), "b31828a18c08");
        assert_eq!(id("0123456789ab"), "0123456789ab");
        assert_eq!(id("01a1d94a-4077-71"), "b31828a18c08");
        assert_eq!(
            find_recommendation(&list, "01a1d94a-4077-72cf-91aa-0123456789ab").unwrap()["vm_name"],
            "db"
        );
        assert_eq!(
            find_recommendation(&list, "01a1d94a")
                .unwrap_err()
                .to_string(),
            "2 recommendations match 01a1d94a; give more of the id"
        );
        assert_eq!(
            find_recommendation(&list, "ff").unwrap_err().to_string(),
            "no recommendation ff; recommendations are recomputed every run (see `placement recommendations`)"
        );
        assert_eq!(
            find_recommendation(&list, "").unwrap_err().to_string(),
            "give the recommendation id"
        );
    }

    fn vm_set(args: &[&str]) -> VmSet {
        let mut argv = vec!["oplctl", "vm", "set", "web"];
        argv.extend(args);
        match Cli::try_parse_from(argv).unwrap().cmd {
            Cmd::Vm { cmd: VmCmd::Set(s) } => s,
            _ => panic!("not vm set"),
        }
    }

    /// 받은 VM을 고쳐 되보내는 `vm set --ci-hostname`은 가린 비밀번호(`********`)를 그대로 보낸다(서버가 저장된
    /// 해시를 지킨다). `--boot`는 디스크·CD-ROM의 순서를 바꾸고 `--no-cloud-init`은 필드를 뺀다.
    #[test]
    fn vm_set_cloud_init_and_boot_order() {
        let vm = json!({
            "name": "web",
            "spec": {
                "disks": [{ "volume": "root", "bus": "virtio-blk", "boot_order": 1 }],
                "cdroms": [{ "iso": "inst" }],
                "cloud_init": { "user": "orbi", "password": "********" },
            },
        });
        let body = |args: &[&str]| {
            let set = vm_set(args);
            let input = set.cloud_init.read().unwrap();
            let mut body = vm_set_spec(&vm, &set);
            media_set(&mut body, &vm, &set, &input).map(|()| body)
        };
        let b = body(&["--ci-hostname", "web2"]).unwrap();
        assert_eq!(
            b["spec"]["cloud_init"],
            json!({ "user": "orbi", "password": "********", "hostname": "web2" })
        );
        assert_eq!(b["spec"]["cdroms"], vm["spec"]["cdroms"]);
        let b = body(&["--boot", "cdrom,disk"]).unwrap();
        assert_eq!(b["spec"]["disks"][0]["boot_order"], 2);
        assert_eq!(b["spec"]["cdroms"][0]["boot_order"], 1);
        assert_eq!(b["spec"]["cloud_init"], vm["spec"]["cloud_init"]);
        let err = body(&["--boot", "disk1"]).unwrap_err();
        assert_eq!(err.to_string(), "the VM has no disk1");
        let b = body(&["--no-cloud-init"]).unwrap();
        assert!(b["spec"].get("cloud_init").is_none(), "{b}");
        let b = body(&["--ci-no-password", "--ci-ip", "nic0=10.0.0.5/24"]).unwrap();
        assert_eq!(
            b["spec"]["cloud_init"],
            json!({ "user": "orbi", "networks": [{ "ipv4": { "mode": "static", "address": "10.0.0.5/24" } }] })
        );
        // cloud-init 값만 줘도 `vm set`이 된다. 끄기와 다른 값은 함께 주지 못한다.
        assert!(vm_set(&["--cloud-init"]).changes_cloud_init());
        let parse = |args: &[&str]| {
            let mut argv = vec!["oplctl", "vm", "set", "web"];
            argv.extend(args);
            Cli::try_parse_from(argv).map(|_| ())
        };
        assert!(parse(&["--no-cloud-init", "--ci-user", "x"]).is_err());
        assert!(parse(&["--ci-password-hash", "$6$a$b", "--ci-no-password"]).is_err());
        assert!(parse(&["--ci-ip", "nic0=bogus"]).is_err());
    }

    /// `vm create`의 `--cdrom`·`--boot`·`--ci-*`와 `iso`·`vm cdrom`·`volume download` 명령의 인자
    #[test]
    fn parses_install_media_commands() {
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "create",
            "web",
            "--disk",
            "root",
            "--cdrom",
            "inst",
            "--cdrom",
            "none",
            "--boot",
            "cdrom,disk",
            "--ci-user",
            "orbi",
            "--ci-ip6",
            "nic0=slaac",
            "--ci-dns",
            "10.0.0.2",
            "--ci-ssh-key",
            "ssh-ed25519 AAAA",
        ])
        .unwrap();
        let Cmd::Vm {
            cmd: VmCmd::Create(args),
        } = cli.cmd
        else {
            panic!("not vm create")
        };
        assert_eq!(args.cdroms, ["inst", "none"]);
        assert_eq!(args.boot.as_deref(), Some("cdrom,disk"));
        assert!(args.cloud_init.wanted());
        assert_eq!(args.cloud_init.ci_ip6.len(), 1);
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "vm",
                "create",
                "web",
                "--ci-password-prompt",
                "--ci-password-hash",
                "$6$a$b"
            ])
            .is_err()
        );
        let cli = Cli::try_parse_from([
            "oplctl",
            "iso",
            "download",
            "alpine",
            "--pool",
            "isos",
            "--url",
            "https://example.com/a.iso",
            "--sha256",
            "ab",
            "--no-wait",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Iso {
                cmd: IsoCmd::Download { no_wait: true, .. }
            }
        ));
        let cli = Cli::try_parse_from([
            "oplctl", "vm", "cdrom", "insert", "web", "alpine", "--drive", "1",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Cdrom {
                    cmd: VmCdromCmd::Insert { drive: 1, .. }
                }
            }
        ));
        let cli = Cli::try_parse_from([
            "oplctl",
            "volume",
            "download",
            "noble",
            "--pool",
            "local",
            "--url",
            "https://example.com/noble.img",
            "--source-format",
            "qcow2",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Volume {
                cmd: VolumeCmd::Download {
                    source_format: Some(SourceFormat::Qcow2),
                    format: None,
                    ..
                }
            }
        ));
    }

    /// `vm set`의 CPU·메모리 플래그는 준 값만 바꾸고, `--no-max-*`는 상한 필드를 뺀다.
    #[test]
    fn vm_set_changes_only_the_given_cpu_and_memory_values() {
        let vm = json!({
            "name": "web",
            "spec": {
                "cpu": { "sockets": 1, "cores": 2, "model": "host", "max_vcpus": 8 },
                "memory_mib": 4096,
                "max_memory_mib": 16384,
                "ha": false,
            },
        });
        assert_eq!(
            vm_set_spec(&vm, &vm_set(&["--cores", "4"]))["spec"],
            json!({
                "cpu": { "sockets": 1, "cores": 4, "model": "host", "max_vcpus": 8 },
                "memory_mib": 4096,
                "max_memory_mib": 16384,
                "ha": false,
            })
        );
        assert_eq!(
            vm_set_spec(
                &vm,
                &vm_set(&["--sockets", "2", "--memory", "8192", "--max-vcpus", "16"])
            )["spec"],
            json!({
                "cpu": { "sockets": 2, "cores": 2, "model": "host", "max_vcpus": 16 },
                "memory_mib": 8192,
                "max_memory_mib": 16384,
                "ha": false,
            })
        );
        assert_eq!(
            vm_set_spec(&vm, &vm_set(&["--no-max-vcpus", "--no-max-memory"]))["spec"],
            json!({
                "cpu": { "sockets": 1, "cores": 2, "model": "host" },
                "memory_mib": 4096,
                "ha": false,
            })
        );
        assert_eq!(
            vm_set_spec(&vm, &vm_set(&["--max-memory", "32768"]))["spec"]["max_memory_mib"],
            32768
        );
        for change in [&["--memory-guarantee", "0"][..], &["--no-memory-guarantee"]] {
            assert!(vm_set(change).changes_spec(), "{change:?}");
        }
        let guaranteed = vm_set_spec(&vm, &vm_set(&["--memory-guarantee", "1024"]));
        assert_eq!(guaranteed["spec"]["memory_guarantee_mib"], 1024);
        let cleared = vm_set_spec(&guaranteed, &vm_set(&["--no-memory-guarantee"]));
        assert_eq!(cleared["spec"], vm["spec"]);
        assert!(vm_set(&["--cores", "4"]).changes_hardware());
        assert!(vm_set(&["--no-max-memory"]).changes_hardware());
        assert!(!vm_set(&["--pinned"]).changes_hardware());
        assert!(vm_set(&["--memory", "1024", "--no-wait"]).no_wait);
        for bad in [
            &["--max-vcpus", "4", "--no-max-vcpus"][..],
            &["--max-memory", "4096", "--no-max-memory"],
            // 바꿀 것 없이 `--no-wait`만 줄 수 없다.
            &["--no-wait"],
        ] {
            let mut argv = vec!["oplctl", "vm", "set", "web"];
            argv.extend(bad);
            assert!(Cli::try_parse_from(argv).is_err(), "{bad:?}");
        }
        let Cmd::Vm {
            cmd: VmCmd::Create(c),
        } = Cli::try_parse_from([
            "oplctl",
            "vm",
            "create",
            "web",
            "--max-vcpus",
            "8",
            "--max-memory",
            "16384",
        ])
        .unwrap()
        .cmd
        else {
            panic!("not vm create");
        };
        assert_eq!((c.max_vcpus, c.max_memory), (Some(8), Some(16384)));
    }

    /// `vm disk add|remove`는 디스크 목록 끝에 붙이거나 그 볼륨의 디스크를 뺀다. 없는 볼륨은 오류다.
    #[test]
    fn disk_commands_append_and_remove_disks() {
        let vm = json!({
            "name": "web",
            "labels": { "team": "a" },
            "spec": {
                "disks": [
                    { "volume": "root", "bus": "virtio-blk", "boot_order": 1 },
                    { "volume": "data", "bus": "virtio-blk", "boot_order": null },
                ],
            },
        });
        assert_eq!(
            disk_add_spec(&vm, "logs", DiskBus::VirtioBlk, None),
            json!({
                "labels": { "team": "a" },
                "spec": { "disks": [
                    { "volume": "root", "bus": "virtio-blk", "boot_order": 1 },
                    { "volume": "data", "bus": "virtio-blk", "boot_order": null },
                    { "volume": "logs", "bus": "virtio-blk", "boot_order": null },
                ] },
            })
        );
        assert_eq!(
            disk_add_spec(&vm, "cd", DiskBus::Sata, Some(2))["spec"]["disks"][2],
            json!({ "volume": "cd", "bus": "sata", "boot_order": 2 })
        );
        assert_eq!(
            disk_remove_spec(&vm, "root").unwrap()["spec"]["disks"],
            json!([{ "volume": "data", "bus": "virtio-blk", "boot_order": null }])
        );
        assert_eq!(
            disk_remove_spec(&vm, "logs").unwrap_err().to_string(),
            "VM web has no disk on volume logs"
        );
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "disk",
            "add",
            "web",
            "data",
            "--bus",
            "sata",
            "--boot-order",
            "2",
            "--no-wait",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Disk { cmd: VmDiskCmd::Add {
                vm, volume, bus: DiskBus::Sata, boot_order: Some(2), no_wait: true
            } } } if vm == "web" && volume == "data"
        ));
        // 계획 88: 붙이기·떼기 끝점
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "disk",
            "attach",
            "k8s-w1",
            "pvc-1",
            "--bus",
            "scsi",
            "--read-only",
        ])
        .unwrap();
        let Cmd::Vm {
            cmd:
                VmCmd::Disk {
                    cmd:
                        VmDiskCmd::Attach {
                            bus,
                            serial,
                            wwn,
                            read_only,
                            ..
                        },
                },
        } = cli.cmd
        else {
            panic!("not vm disk attach");
        };
        assert_eq!(
            disk_attach_body("pvc-1", bus, serial.as_deref(), wwn.as_deref(), read_only),
            json!({ "volume": "pvc-1", "bus": "scsi", "read_only": true })
        );
        assert_eq!(
            disk_attach_body(
                "pvc-1",
                None,
                Some("ov1"),
                Some("0x5000000000000001"),
                false
            ),
            json!({ "volume": "pvc-1", "serial": "ov1", "wwn": "0x5000000000000001" })
        );
        let cli =
            Cli::try_parse_from(["oplctl", "vm", "disk", "detach", "k8s-w1", "pvc-1"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Disk { cmd: VmDiskCmd::Detach { vm, volume, no_wait: false } } }
                if vm == "k8s-w1" && volume == "pvc-1"
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "disk", "remove", "web", "data"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Disk {
                    cmd: VmDiskCmd::Remove { no_wait: false, .. }
                }
            }
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "hotplug", "web"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Hotplug { vm, no_wait: false } } if vm == "web"
        ));
    }

    /// `vm nic add`는 `--nic`과 같은 `NETWORK[,sg=…]`로 끝에 붙이고, `vm nic remove`는 번호나 MAC(대소문자
    /// 무시)으로 찾아 뺀다.
    #[test]
    fn nic_commands_append_and_remove_nics() {
        let vm = json!({
            "name": "web",
            "spec": {
                "nics": [
                    { "network": "lan", "model": "virtio", "mac": "52:54:00:aa:bb:01" },
                    { "network": "dmz", "model": "e1000e", "mac": "52:54:00:aa:bb:02" },
                ],
            },
        });
        let nic = parse_nic("lan,sg=web+db").unwrap();
        assert_eq!(
            nic_add_spec(&vm, &nic, NicModel::E1000e, Some("52:54:00:aa:bb:03"), None)["spec"]["nics"]
                [2],
            json!({
                "network": "lan", "model": "e1000e", "mac": "52:54:00:aa:bb:03",
                "security_groups": ["web", "db"],
            })
        );
        assert_eq!(
            nic_add_spec(
                &vm,
                &parse_nic("user").unwrap(),
                NicModel::Virtio,
                None,
                Some(1)
            )["spec"]["nics"][2],
            json!({ "network": "user", "model": "virtio" })
        );
        // 계획 139-1: 큐 수는 둘 이상일 때만 싣고, `vm nic set --queues`는 칸을 두거나(1이면) 지운다.
        assert_eq!(
            nic_add_spec(
                &vm,
                &parse_nic("lan").unwrap(),
                NicModel::Virtio,
                None,
                Some(4)
            )["spec"]["nics"][2],
            json!({ "network": "lan", "model": "virtio", "queues": 4 })
        );
        let four = nic_queues_spec(&vm, "52:54:00:AA:BB:01", 4).unwrap();
        assert_eq!(four["spec"]["nics"][0]["queues"], 4);
        let one = nic_queues_spec(&four, "0", 1).unwrap();
        assert!(one["spec"]["nics"][0].get("queues").is_none());
        assert_eq!(nic_queue_lines(&four), ["nic 0 (lan): queues 4"]);
        assert!(nic_queue_lines(&vm).is_empty());
        let cli = Cli::try_parse_from(["oplctl", "vm", "nic", "set", "web", "0", "--queues", "8"])
            .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Nic {
                    cmd: VmNicCmd::Set {
                        queues: Some(8),
                        ..
                    }
                }
            }
        ));
        assert!(
            Cli::try_parse_from(["oplctl", "vm", "nic", "add", "web", "lan", "--queues", "17"])
                .is_err()
        );
        let dmz = json!([{ "network": "dmz", "model": "e1000e", "mac": "52:54:00:aa:bb:02" }]);
        assert_eq!(nic_remove_spec(&vm, "0").unwrap()["spec"]["nics"], dmz);
        assert_eq!(
            nic_remove_spec(&vm, "52:54:00:AA:BB:01").unwrap()["spec"]["nics"],
            dmz
        );
        assert_eq!(
            nic_remove_spec(&vm, "2").unwrap_err().to_string(),
            "VM web has no NIC 2 (2 NICs, numbered from 0)"
        );
        assert_eq!(
            nic_remove_spec(&vm, "52:54:00:aa:bb:09")
                .unwrap_err()
                .to_string(),
            "VM web has no NIC with MAC 52:54:00:aa:bb:09"
        );
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "nic",
            "add",
            "web",
            "lan,sg=web",
            "--model",
            "e1000e",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Nic { cmd: VmNicCmd::Add {
                nic, model: NicModel::E1000e, mac: None, no_wait: false, ..
            } } } if nic.network == "lan" && nic.security_groups == ["web"]
        ));
        assert!(Cli::try_parse_from(["oplctl", "vm", "nic", "add", "web", "lan,x"]).is_err());
    }

    /// 계획 139-2: `vm nic add --allowed-address`(여러 번)와 `vm nic set --allowed-address … | --no-allowed-addresses`,
    /// `vm get`의 허용 주소 줄.
    #[test]
    fn nic_allowed_addresses_commands() {
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "nic",
            "add",
            "fw",
            "lan",
            "--allowed-address",
            "10.0.0.0/8",
            "--allowed-address",
            "0.0.0.0/0",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Nic { cmd: VmNicCmd::Add { allowed_address, .. } } }
                if allowed_address == ["10.0.0.0/8", "0.0.0.0/0"]
        ));
        // 호스트 비트·틀린 꼴은 보내기 전에 거절한다.
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "vm",
                "nic",
                "add",
                "fw",
                "lan",
                "--allowed-address",
                "10.0.0.5/8"
            ])
            .is_err()
        );
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "nic",
            "set",
            "fw",
            "1",
            "--allowed-address",
            "10.1.0.0/16",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Nic { cmd: VmNicCmd::Set { nic, allowed_address, no_allowed_addresses: false, .. } } }
                if nic == "1" && allowed_address == ["10.1.0.0/16"]
        ));
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "nic",
            "set",
            "fw",
            "1",
            "--no-allowed-addresses",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Nic { cmd: VmNicCmd::Set { allowed_address, no_allowed_addresses: true, .. } } }
                if allowed_address.is_empty()
        ));
        // 하나는 주어야 하고, 둘을 함께 주지 못한다.
        assert!(Cli::try_parse_from(["oplctl", "vm", "nic", "set", "fw", "1"]).is_err());
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "vm",
                "nic",
                "set",
                "fw",
                "1",
                "--allowed-address",
                "10.0.0.0/8",
                "--no-allowed-addresses"
            ])
            .is_err()
        );

        let vm = json!({ "name": "fw", "spec": { "nics": [
            { "network": "user", "model": "virtio" },
            { "network": "lan", "model": "virtio", "ips": ["10.0.0.5"], "allowed_addresses": ["10.9.0.0/16"] }
        ] } });
        let list = ["0.0.0.0/0".to_string()];
        let body = nic_allowed_update(&vm, "1", &list).unwrap();
        assert_eq!(
            body["spec"]["nics"][1]["allowed_addresses"],
            json!(["0.0.0.0/0"])
        );
        let body = nic_allowed_update(&vm, "1", &[]).unwrap();
        assert!(
            body["spec"]["nics"][1].get("allowed_addresses").is_none(),
            "{body}"
        );
        assert_eq!(
            nic_allowed_update(&vm, "2", &list).unwrap_err().to_string(),
            "VM fw has no NIC 2 (2 NICs, numbered from 0)"
        );
        assert_eq!(
            nic_allowed_lines(&vm),
            ["nic 1 (lan): allowed 10.9.0.0/16".to_string()]
        );
    }

    /// `vm get`의 하드웨어 줄: 배치가 있으면 vCPU·메모리·포트, 없으면 핫플러그 없이 켰다는 줄, 꺼지면 없음.
    #[test]
    fn hardware_line_shows_the_running_layout() {
        let vm = json!({ "status": { "hardware": {
            "cpu": { "sockets": 1, "cores": 2, "model": "host", "max_vcpus": 8 },
            "memory_mib": 4096,
            "layout": {
                "vcpus": 4, "max_memory_mib": 16384, "plugged_mib": 2048, "ports": 8,
                "boot_disks": 1, "boot_nics": 1, "disk_ports": [0], "nic_ports": [1],
            },
        } } });
        assert_eq!(
            hardware_line(&vm).unwrap(),
            "hardware: vcpus 4/8, memory 6144/16384 MiB, hotplug ports 2/8 used"
        );
        // 상한이 없으면 켤 때 수다.
        let vm = json!({ "status": { "hardware": {
            "cpu": { "sockets": 2, "cores": 2, "model": "host" },
            "memory_mib": 1024,
            "layout": {
                "vcpus": 4, "max_memory_mib": 1024, "plugged_mib": 0, "ports": 8,
                "boot_disks": 1, "boot_nics": 0,
            },
        } } });
        assert_eq!(
            hardware_line(&vm).unwrap(),
            "hardware: vcpus 4/4, memory 1024/1024 MiB, hotplug ports 0/8 used"
        );
        let legacy = json!({ "status": { "hardware": {
            "cpu": { "sockets": 1, "cores": 2, "model": "host" }, "memory_mib": 1024,
        } } });
        assert_eq!(
            hardware_line(&legacy).unwrap(),
            "hardware: no hotplug (started without it)"
        );
        assert_eq!(hardware_line(&json!({ "status": {} })), None);
    }

    /// 보류 줄은 항목·지금 값 → 바랄 값·이유(있으면 자세한 설명)다.
    #[test]
    fn pending_lines_show_the_reason_and_detail() {
        let vm = json!({ "status": { "hardware": { "pending": [
            { "field": "memory_mib", "running": "4096", "wanted": "8192", "reason": "unsupported",
              "detail": "this node has no virtio-mem" },
            { "field": "firmware", "running": "uefi", "wanted": "bios", "reason": "restart" },
            { "field": "vcpus", "running": "4", "wanted": "2", "reason": "failed",
              "detail": "the guest did not release vCPU 3 within 60s" },
        ] } } });
        assert_eq!(
            pending_lines(&vm),
            [
                "  memory_mib: 4096 -> 8192 (unsupported: this node has no virtio-mem)",
                "  firmware: uefi -> bios (restart)",
                "  vcpus: 4 -> 2 (failed: the guest did not release vCPU 3 within 60s)",
            ]
        );
        assert!(pending_lines(&json!({ "status": { "hardware": {} } })).is_empty());
        assert!(pending_lines(&json!({ "status": {} })).is_empty());
    }

    /// PUT 응답에 `orbivisor-task`가 없으면(꺼진 VM 등) Task를 기다리지 않는다. 있으면 기다린 뒤 VM을 다시 읽어
    /// 바로 적용됐는지나 보류를 알린다.
    #[tokio::test]
    async fn hardware_changes_wait_only_for_a_hotplug_task() {
        let (client, seen) = fake_api(|_| {
            json!({ "id": "v1", "name": "web", "revision": 3, "spec": {
                "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 256, "disks": [],
            } })
        })
        .await;
        let task = put_spec(&client, "web", |current| {
            Ok(disk_add_spec(current, "data", DiskBus::VirtioBlk, None))
        })
        .await
        .unwrap();
        assert_eq!(task, None);
        let mut out = Vec::new();
        hotplug_result(
            &client,
            "web",
            task,
            false,
            "vm web: disk data added",
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/vms/web HTTP/1.1",
                "PUT /api/v1/vms/web HTTP/1.1"
            ]
        );
        assert_eq!(String::from_utf8(out).unwrap(), "vm web: disk data added\n");

        let (client, seen) = fake_api(|path| {
            if path.starts_with("/api/v1/tasks/") {
                json!({ "id": "t1", "status": { "state": "succeeded" } })
            } else {
                json!({ "name": "web", "status": { "hardware": { "pending": [
                    { "field": "memory_mib", "running": "256", "wanted": "512", "reason": "limit" },
                ] } } })
            }
        })
        .await;
        let mut out = Vec::new();
        hotplug_result(
            &client,
            "web",
            Some("t1".into()),
            false,
            "vm web: hardware updated",
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/tasks/t1 HTTP/1.1",
                "GET /api/v1/vms/web HTTP/1.1"
            ]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm web: hardware updated\nvm web: pending until restart:\n  memory_mib: 256 -> 512 (limit)\n"
        );
        // `--no-wait`는 Task id만 알린다.
        let mut out = Vec::new();
        hotplug_result(
            &client,
            "web",
            Some("t2".into()),
            true,
            "vm web: hardware updated",
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm web: hardware updated\nvm web: hotplug task t2 started\n"
        );
    }

    /// 핫플러그 Task가 실패하면 그 이유로 실패하고 바뀐 것을 알리지 않는다.
    #[tokio::test]
    async fn a_failed_hotplug_task_fails_the_command() {
        let (client, _) = fake_api(|_| {
            json!({ "id": "t1", "status": { "state": "failed",
                "error": "disk \"data\" was not added: no space; the change was undone" } })
        })
        .await;
        let mut out = Vec::new();
        let err = hotplug_result(
            &client,
            "web",
            Some("t1".into()),
            false,
            "vm web: disk data added",
            &mut out,
        )
        .await
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "task t1 failed: disk \"data\" was not added: no space; the change was undone"
        );
        assert!(out.is_empty());
    }

    /// `vm set --pinned`·`--no-pinned`는 `placement`만 바꾸고 HA는 그대로 둔다. `vm create --pinned`도 같다.
    #[test]
    fn pinned_flags_change_only_the_placement() {
        let set = |args: &[&str]| -> VmSet {
            let mut argv = vec!["oplctl", "vm", "set", "web"];
            argv.extend(args);
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::Vm { cmd: VmCmd::Set(s) } => s,
                _ => panic!("not vm set"),
            }
        };
        let vm = json!({
            "name": "web",
            "labels": { "team": "a" },
            "spec": { "memory_mib": 256, "ha": { "group": "rack" } },
        });
        assert_eq!(
            vm_set_spec(&vm, &set(&["--pinned"])),
            json!({
                "labels": { "team": "a" },
                "spec": { "memory_mib": 256, "ha": { "group": "rack" }, "placement": { "pinned": true } },
            })
        );
        let mut pinned = vm.clone();
        pinned["spec"]["placement"] = json!({ "pinned": true });
        assert_eq!(
            vm_set_spec(&pinned, &set(&["--no-pinned"])),
            json!({ "labels": { "team": "a" }, "spec": { "memory_mib": 256, "ha": { "group": "rack" } } })
        );
        // HA 값과 함께 주면 둘 다 바꾼다.
        assert_eq!(
            vm_set_spec(&pinned, &set(&["--no-ha", "--no-pinned"]))["spec"],
            json!({ "memory_mib": 256, "ha": false })
        );
        assert!(!set(&["--pinned"]).changes_ha());
        assert!(set(&["--ha-priority", "10"]).changes_ha());
        assert!(
            Cli::try_parse_from(["oplctl", "vm", "set", "web", "--pinned", "--no-pinned"]).is_err()
        );
        let Cmd::Vm {
            cmd: VmCmd::Create(c),
        } = Cli::try_parse_from(["oplctl", "vm", "create", "web", "--pinned"])
            .unwrap()
            .cmd
        else {
            panic!("not vm create");
        };
        assert!(c.pinned);
    }

    /// 계획 86: `overcommit.cpu`·`overcommit.memory`는 배수를 백분율 정수로, `overcommit=on|off`는 켬(`{}`)·끔(`null`)
    #[test]
    fn settings_set_body_maps_overcommit_ratios() {
        let body = |v: &[&str]| {
            settings_set_body(
                &v.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                &Value::Null,
            )
        };
        assert_eq!(
            body(&["overcommit.cpu=4", "overcommit.memory=1.0"]).unwrap(),
            json!({ "overcommit": { "cpu_pct": 400, "memory_pct": 100 } })
        );
        assert_eq!(
            body(&["overcommit.cpu=x1.25", "overcommit.memory=0.9"]).unwrap(),
            json!({ "overcommit": { "cpu_pct": 125, "memory_pct": 90 } })
        );
        assert_eq!(
            body(&["overcommit.cpu=×16"]).unwrap(),
            json!({ "overcommit": { "cpu_pct": 1600 } })
        );
        assert_eq!(
            body(&["overcommit=off"]).unwrap(),
            json!({ "overcommit": null })
        );
        assert_eq!(
            body(&["overcommit=on"]).unwrap(),
            json!({ "overcommit": {} })
        );
        assert_eq!(
            body(&["overcommit.cpu=8", "overcommit=on"]).unwrap(),
            json!({ "overcommit": { "cpu_pct": 800 } })
        );
        assert!(body(&["overcommit=maybe"]).is_err());
        assert!(body(&["overcommit.cpu=four"]).is_err());
        // 리뷰 M8: 1 % 단위보다 잘게 준 값은 반올림하지 않고 거절한다(끝의 0은 괜찮다).
        let fine = body(&["overcommit.memory=1.234"]).unwrap_err().to_string();
        assert!(fine.contains("at most two decimals"), "{fine}");
        assert_eq!(
            body(&["overcommit.memory=1.250"]).unwrap(),
            body(&["overcommit.memory=1.25"]).unwrap()
        );
        assert!(body(&["overcommit.cpu=0"]).is_err());
        assert!(body(&["overcommit.cpu=.5"]).is_err());
        assert!(body(&["overcommit.cpu=-1"]).is_err());
        assert!(body(&["overcommit=off", "overcommit.cpu=4"]).is_err());
    }

    /// `settings set --acknowledge-memory-risk`는 본문에 확인을 더한다.
    #[tokio::test]
    async fn settings_set_sends_the_memory_risk_acknowledgement() {
        let (client, seen) = crate::fake_api::fake_api(|_, _| (200, json!({ "spec": {} }))).await;
        let Cmd::Settings { cmd } = Cli::try_parse_from([
            "oplctl",
            "settings",
            "set",
            "overcommit.memory=1.3",
            "--acknowledge-memory-risk",
        ])
        .unwrap()
        .cmd
        else {
            unreachable!()
        };
        let mut out = Vec::new();
        settings(&client, cmd, false, &mut out).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].line, "PATCH /api/v1/settings HTTP/1.1");
        assert_eq!(
            seen[0].body,
            json!({ "overcommit": { "memory_pct": 130 }, "acknowledge_memory_risk": true })
        );
    }

    /// `node overcommit`: 값 없이는 실효 배수와 출처, `--cpu`·`--memory`는 이 노드만 덮어쓰고 `--reset`은 지운다(노드 id로).
    #[tokio::test]
    async fn node_overcommit_shows_and_overrides_one_node() {
        let settings = json!({ "spec": { "overcommit": { "cpu_pct": 400, "memory_pct": 100,
            "nodes": { "11111111-1111-1111-1111-111111111111": { "cpu_pct": 800 } } } } });
        let reply = settings.clone();
        let (client, seen) = crate::fake_api::fake_api(move |_, path| {
            if path.starts_with("/api/v1/nodes/") {
                (
                    200,
                    json!({ "id": "11111111-1111-1111-1111-111111111111", "name": "n1" }),
                )
            } else {
                (200, reply.clone())
            }
        })
        .await;
        let run = |args: &[&str]| {
            let mut all = vec!["oplctl", "node", "overcommit"];
            all.extend_from_slice(args);
            let Cmd::Node {
                cmd:
                    NodeCmd::Overcommit {
                        node,
                        cpu,
                        memory,
                        reset,
                        acknowledge_memory_risk,
                    },
            } = Cli::try_parse_from(all).unwrap().cmd
            else {
                unreachable!()
            };
            (
                node,
                NodeOvercommitChange {
                    cpu,
                    memory,
                    reset,
                    acknowledge_memory_risk,
                },
            )
        };
        let mut out = Vec::new();
        let (node, change) = run(&["n1"]);
        node_overcommit(&client, &node, &change, false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node n1: CPU ×8.0 (this node), memory ×1.0 (cluster)\n"
        );
        let (node, change) = run(&[
            "n1",
            "--cpu",
            "8",
            "--memory",
            "1.2",
            "--acknowledge-memory-risk",
        ]);
        node_overcommit(&client, &node, &change, false, &mut Vec::new())
            .await
            .unwrap();
        let (node, change) = run(&["n1", "--reset"]);
        node_overcommit(&client, &node, &change, false, &mut Vec::new())
            .await
            .unwrap();
        let seen = seen.lock().unwrap();
        let patches: Vec<&Value> = seen
            .iter()
            .filter(|s| s.method() == "PATCH")
            .map(|s| &s.body)
            .collect();
        assert_eq!(
            patches,
            [
                &json!({ "overcommit": { "nodes": { "11111111-1111-1111-1111-111111111111":
                    { "cpu_pct": 800, "memory_pct": 120 } } }, "acknowledge_memory_risk": true }),
                &json!({ "overcommit": { "nodes": { "11111111-1111-1111-1111-111111111111": null } } }),
            ]
        );
        // `--reset`과 값은 함께 줄 수 없다.
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "node",
                "overcommit",
                "n1",
                "--reset",
                "--cpu",
                "2"
            ])
            .is_err()
        );
        assert_eq!(
            node_overcommit_line(&Value::Null, "x"),
            "no overcommit limits (the cluster setting is off; `settings set overcommit=on`)"
        );
    }

    /// `settings set`은 KEY=VALUE를 PATCH 본문으로 바꾼다. 모르는 키와 `=` 없는 인자는 거절한다.
    #[test]
    fn settings_set_body_maps_known_keys() {
        assert_eq!(
            settings_set_body(&["updates.channel=testing".into()], &Value::Null).unwrap(),
            json!({ "updates": { "channel": "testing" } })
        );
        assert_eq!(
            settings_set_body(
                &["web_origins=https://a.example, https://b.example".into()],
                &Value::Null
            )
            .unwrap(),
            json!({ "web_origins": ["https://a.example", "https://b.example"] })
        );
        // 비우면 같은 출처만
        assert_eq!(
            settings_set_body(&["web_origins=".into()], &Value::Null).unwrap(),
            json!({ "web_origins": [] })
        );
        assert_eq!(
            settings_set_body(
                &["api_names=orbivisor.example.com, 192.168.0.200".into()],
                &Value::Null
            )
            .unwrap(),
            json!({ "api_names": ["orbivisor.example.com", "192.168.0.200"] })
        );
        assert_eq!(
            settings_set_body(&["voters=3".into()], &Value::Null).unwrap(),
            json!({ "voters": 3 })
        );
        assert_eq!(
            settings_set_body(&["dr_max_parallel=8".into()], &Value::Null).unwrap(),
            json!({ "dr_max_parallel": 8 })
        );
        assert!(settings_set_body(&["dr_max_parallel=many".into()], &Value::Null).is_err());
        assert_eq!(
            settings_set_body(&["shutdown_policy=migrate".into()], &Value::Null).unwrap(),
            json!({ "shutdown_policy": "migrate" })
        );
        assert_eq!(
            settings_set_body(
                &["ha_reserve=nodes:1".into(), "ha_start_concurrency=8".into()],
                &Value::Null
            )
            .unwrap(),
            json!({ "ha_reserve": { "nodes": 1 }, "ha_start_concurrency": 8 })
        );
        assert_eq!(
            settings_set_body(&["ha_reserve=percent:25".into()], &Value::Null).unwrap(),
            json!({ "ha_reserve": { "percent": 25 } })
        );
        assert_eq!(
            settings_set_body(&["ha_reserve=none".into()], &Value::Null).unwrap(),
            json!({ "ha_reserve": "none" })
        );
        for bad in [
            "ha_reserve=hosts:1",
            "ha_reserve=nodes",
            "ha_reserve=nodes:x",
        ] {
            let err = settings_set_body(&[bad.into()], &Value::Null).unwrap_err();
            assert!(
                err.to_string()
                    .starts_with("ha_reserve must be none, nodes:N or percent:P"),
                "{err}"
            );
        }
        let err =
            settings_set_body(&["ha_start_concurrency=many".into()], &Value::Null).unwrap_err();
        assert_eq!(
            err.to_string(),
            "ha_start_concurrency must be a number 1-32 (got \"many\")"
        );
        let err = settings_set_body(&["voters=five".into()], &Value::Null).unwrap_err();
        assert_eq!(err.to_string(), "voters must be 3 or 5 (got \"five\")");
        let err = settings_set_body(&["updates.mirror=x".into()], &Value::Null).unwrap_err();
        assert_eq!(
            err.to_string(),
            "unknown setting updates.mirror; known: updates.channel, web_origins, api_names, voters, shutdown_policy, ha_reserve, ha_start_concurrency, ha_flap.count, ha_flap.window_secs, ha_flap.premigrate, dr_max_parallel, two_factor, two_factor.roles, two_factor.realms, two_factor.rp_id, cpu.baseline, cpu.pinned, cpu.auto_flags, cpu.mask, cpu.force, overcommit, overcommit.cpu, overcommit.memory, memory_reclaim, audit.on_failure, audit.retention_days"
        );
        let err = settings_set_body(&["updates.channel".into()], &Value::Null).unwrap_err();
        assert_eq!(
            err.to_string(),
            "expected KEY=VALUE, got \"updates.channel\""
        );
    }

    /// 플랩 설정(계획 117)은 통째로 보내므로 준 칸 밖은 지금 값으로 채운다. 범위는 API가 본다.
    #[test]
    fn settings_set_ha_flap() {
        let mut body = settings_set_body(
            &["ha_flap.count=5".into(), "ha_flap.premigrate=true".into()],
            &Value::Null,
        )
        .unwrap();
        assert_eq!(
            body,
            json!({ "ha_flap": { "count": 5, "premigrate": true } })
        );
        fill_ha_flap(
            &mut body,
            &json!({ "count": 3, "window_secs": 1200, "premigrate": false }),
        );
        assert_eq!(
            body,
            json!({ "ha_flap": { "count": 5, "window_secs": 1200, "premigrate": true } })
        );
        // 저장된 값이 없으면(기본) 빠진 칸은 서버의 기본값이 된다.
        let mut body =
            settings_set_body(&["ha_flap.window_secs=900".into()], &Value::Null).unwrap();
        fill_ha_flap(&mut body, &Value::Null);
        assert_eq!(body, json!({ "ha_flap": { "window_secs": 900 } }));
        let err = settings_set_body(&["ha_flap.count=many".into()], &Value::Null).unwrap_err();
        assert_eq!(
            err.to_string(),
            "ha_flap.count must be a number (2-20; got \"many\")"
        );
        assert!(settings_set_body(&["ha_flap.premigrate=yes".into()], &Value::Null).is_err());
        // 다른 키만 주면 손대지 않는다.
        let mut body = settings_set_body(&["voters=3".into()], &Value::Null).unwrap();
        fill_ha_flap(&mut body, &json!({ "count": 4 }));
        assert_eq!(body, json!({ "voters": 3 }));
    }

    /// 2단계 인증 정책은 통째로 보내므로 지금 정책에 준 칸만 덮는다. `two_factor=off`는 지운다.
    #[test]
    fn settings_set_two_factor_policy() {
        let current = json!({ "roles": ["admin"], "rp_id": "opl.example.com" });
        assert_eq!(
            settings_set_body(&["two_factor.realms=local, corp".into()], &current).unwrap(),
            json!({ "two_factor": { "roles": ["admin"], "realms": ["local", "corp"], "rp_id": "opl.example.com" } })
        );
        assert_eq!(
            settings_set_body(
                &["two_factor.roles=".into(), "two_factor.rp_id=".into()],
                &current
            )
            .unwrap(),
            json!({ "two_factor": { "roles": [] } })
        );
        assert_eq!(
            settings_set_body(&["two_factor.roles=operator".into()], &Value::Null).unwrap(),
            json!({ "two_factor": { "roles": ["operator"] } })
        );
        assert_eq!(
            settings_set_body(&["two_factor=off".into()], &current).unwrap(),
            json!({ "two_factor": {} })
        );
        assert!(settings_set_body(&["two_factor=on".into()], &current).is_err());
        // 막힌 노드가 받는 본문 그대로여야 한다(계획 151-2).
        assert_eq!(
            settings_set_body(&["audit.on_failure=continue".into()], &Value::Null).unwrap(),
            json!({ "audit": { "on_failure": "continue" } })
        );
        assert_eq!(
            settings_set_body(&["audit.retention_days=180".into()], &Value::Null).unwrap(),
            json!({ "audit": { "retention_days": 180 } })
        );
        assert!(settings_set_body(&["audit.retention_days=".into()], &Value::Null).is_err());
    }

    /// `settings get`은 spec을 `키: 값` 줄로, `-o json`이면 리소스 그대로 보인다. `set`은 PATCH한다.
    #[tokio::test]
    async fn settings_get_and_set() {
        let (client, seen) = fake_api(|_| {
            json!({
                "id": "00000000-0000-0000-0000-000000000000", "name": "cluster", "revision": 0,
                "spec": { "updates": { "channel": "stable" } }, "status": {}
            })
        })
        .await;
        let mut out = Vec::new();
        for args in [
            &["oplctl", "settings", "get"][..],
            &["oplctl", "settings", "set", "updates.channel=testing"][..],
        ] {
            let Cmd::Settings { cmd } = Cli::try_parse_from(args).unwrap().cmd else {
                unreachable!()
            };
            settings(&client, cmd, false, &mut out).await.unwrap();
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/settings HTTP/1.1",
                "PATCH /api/v1/settings HTTP/1.1"
            ]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "updates.channel: stable\nsettings updated\n"
        );

        let Cmd::Settings { cmd } = Cli::try_parse_from(["oplctl", "settings", "get"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        let mut out = Vec::new();
        settings(&client, cmd, true, &mut out).await.unwrap();
        let shown: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(shown["spec"]["updates"]["channel"], "stable");

        // 모르는 키는 요청을 보내지 않는다.
        let Cmd::Settings { cmd } = Cli::try_parse_from(["oplctl", "settings", "set", "x=1"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        assert!(
            settings(&client, cmd, false, &mut Vec::new())
                .await
                .is_err()
        );
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    /// `subscription show`는 상태를 줄로 보인다. 한도가 없으면 쓰는 노드 수만.
    #[test]
    fn subscription_lines_show_the_state() {
        let active = json!({
            "state": "active", "id": "sub-1", "customer": "Example Corp", "level": "premium",
            "nodes": 3, "used_nodes": 2, "expires_at": 1_700_000_000u64, "development": true
        });
        assert_eq!(
            subscription_lines(&active),
            [
                "state: active (development key)",
                "customer: Example Corp",
                "level: premium",
                "nodes: 2/3",
                "expires: 2023-11-14",
            ]
        );
        let expired = json!({
            "state": "expired", "id": "sub-1", "customer": "C", "level": "standard",
            "nodes": 1, "used_nodes": 1, "expires_at": 0, "development": false
        });
        assert_eq!(subscription_lines(&expired)[0], "state: expired");
        assert_eq!(
            subscription_lines(&json!({ "state": "none", "used_nodes": 1 })),
            ["state: none", "nodes: 1"]
        );
    }

    /// `subscription set --file -`은 표준 입력에서 키를 읽는다(앞뒤 공백·줄바꿈을 다듬음).
    #[test]
    fn subscription_key_can_come_from_stdin() {
        let args = ["oplctl", "subscription", "set", "--file", "-"];
        let Cmd::Subscription {
            cmd: SubscriptionCmd::Set { key: None, file },
        } = Cli::try_parse_from(args).unwrap().cmd
        else {
            panic!("parse --file -")
        };
        assert_eq!(file.unwrap().to_str(), Some("-"));
        let mut input = std::io::Cursor::new(" opl1.a.b\r\n");
        assert_eq!(read_stdin_key(&mut input).unwrap(), "opl1.a.b");
    }

    /// `subscription set`은 키(인자나 파일)를 PUT하고 상태를 보인다. `remove`는 DELETE한다.
    #[tokio::test]
    async fn subscription_set_show_and_remove() {
        let (client, seen) = fake_api(|_| {
            json!({ "state": "active", "customer": "C", "level": "standard", "nodes": 2,
                    "used_nodes": 1, "expires_at": 1_700_000_000u64, "development": false })
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        std::fs::write(&file, "opl1.a.b\r\n").unwrap();
        let file = file.to_str().unwrap();
        let mut out = Vec::new();
        for args in [
            &["oplctl", "subscription", "show"][..],
            &["oplctl", "subscription", "set", "opl1.a.b"][..],
            &["oplctl", "subscription", "set", "--file", file][..],
            &["oplctl", "subscription", "remove"][..],
        ] {
            let Cmd::Subscription { cmd } = Cli::try_parse_from(args).unwrap().cmd else {
                unreachable!()
            };
            subscription(&client, cmd, false, &mut out).await.unwrap();
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/subscription HTTP/1.1",
                "PUT /api/v1/subscription HTTP/1.1",
                "PUT /api/v1/subscription HTTP/1.1",
                "DELETE /api/v1/subscription HTTP/1.1",
            ]
        );
        let shown =
            "state: active\ncustomer: C\nlevel: standard\nnodes: 1/2\nexpires: 2023-11-14\n";
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{shown}{shown}{shown}subscription removed\n")
        );

        // 키나 파일 중 하나만 준다.
        for args in [
            &["oplctl", "subscription", "set"][..],
            &["oplctl", "subscription", "set", "k", "--file", "f"][..],
        ] {
            assert!(Cli::try_parse_from(args).is_err());
        }
    }

    /// `telemetry show`는 켜짐·끝점·id·마지막 전송·오류를 줄로 보인다.
    #[test]
    fn telemetry_lines_show_the_state() {
        let settings = json!({
            "spec": { "telemetry": { "enabled": true, "endpoint": "https://t.example/r" } },
            "status": { "telemetry": {
                "id": "6f0c3b7e-8d2a-4c1e-9b5f-0a1b2c3d4e5f",
                "last_sent_at": 1_761_471_000, "last_error": "HTTP 500"
            } }
        });
        assert_eq!(
            telemetry_lines(&settings),
            [
                "enabled: true",
                "endpoint: https://t.example/r",
                "id: 6f0c3b7e-8d2a-4c1e-9b5f-0a1b2c3d4e5f",
                "last sent: 2025-10-26 09:30 UTC",
                "last error: HTTP 500",
            ]
        );
        let default_endpoint = if orbivisor_types::version::TELEMETRY_URL.is_empty() {
            "endpoint: none".to_string()
        } else {
            format!(
                "endpoint: {} (build default)",
                orbivisor_types::version::TELEMETRY_URL
            )
        };
        assert_eq!(
            telemetry_lines(&json!({ "spec": { "updates": {} }, "status": {} })),
            [
                "enabled: false".to_string(),
                default_endpoint,
                "id: none".into(),
                "last sent: never".into(),
                "last error: none".into(),
            ]
        );
    }

    #[test]
    fn telemetry_bodies_send_only_what_was_given() {
        assert_eq!(
            telemetry_body(true, None),
            json!({ "telemetry": { "enabled": true } })
        );
        assert_eq!(
            telemetry_body(true, Some("https://t.example/r")),
            json!({ "telemetry": { "enabled": true, "endpoint": "https://t.example/r" } })
        );
        assert_eq!(
            telemetry_body(false, None),
            json!({ "telemetry": { "enabled": false } })
        );
    }

    /// `telemetry`의 하위 명령이 부르는 API. preview는 받은 JSON을 그대로 예쁘게 보인다.
    #[tokio::test]
    async fn telemetry_commands_call_the_api() {
        let (client, seen) = fake_api(|path| {
            if path == "/api/v1/telemetry/preview" {
                json!({ "schema": 1, "vms": { "total": 2 } })
            } else {
                json!({
                    "spec": { "telemetry": { "enabled": true, "endpoint": "https://t.example/r" } },
                    "status": { "telemetry": { "id": "abc" } }
                })
            }
        })
        .await;
        let mut out = Vec::new();
        for args in [
            &["oplctl", "telemetry", "show"][..],
            &[
                "oplctl",
                "telemetry",
                "enable",
                "--endpoint",
                "https://t.example/r",
            ][..],
            &["oplctl", "telemetry", "disable"][..],
            &["oplctl", "telemetry", "reset-id"][..],
            &["oplctl", "telemetry", "preview"][..],
        ] {
            let Cmd::Telemetry { cmd } = Cli::try_parse_from(args).unwrap().cmd else {
                unreachable!()
            };
            telemetry(&client, cmd, false, &mut out).await.unwrap();
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/settings HTTP/1.1",
                "PATCH /api/v1/settings HTTP/1.1",
                "PATCH /api/v1/settings HTTP/1.1",
                "POST /api/v1/telemetry/reset-id HTTP/1.1",
                "GET /api/v1/telemetry/preview HTTP/1.1",
            ]
        );
        let shown = "enabled: true\nendpoint: https://t.example/r\nid: abc\nlast sent: never\nlast error: none\n";
        let preview = "{\n  \"schema\": 1,\n  \"vms\": {\n    \"total\": 2\n  }\n}\n";
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{shown}{shown}{shown}{shown}{preview}")
        );
    }

    /// `node stats`의 노드 점 하나
    fn node_sample(t: u64, cpu: f64) -> Value {
        json!({
            "t": t, "cpu": cpu, "mem_used_mib": 1024, "mem_total_mib": 4096,
            "disk_read_bps": 1536.0, "disk_write_bps": null, "net_rx_bps": 2048.5,
            "net_tx_bps": 0.0, "fs_used_mib": 10240, "fs_total_mib": 102400
        })
    }

    /// 계획 80-4: `metrics vms`는 VM마다 할당과 마지막 점(디스크·네트워크는 읽기 + 쓰기 합)을 한 줄로 보이고, 사용을 읽지
    /// 못한 VM은 상태에 까닭을 붙인다. 잘렸으면 stderr에 알린다. 정렬·수·VM은 질의로 보낸다.
    #[tokio::test]
    async fn metrics_vms_shows_allocation_and_the_last_sample() {
        let (client, seen) = fake_api(|_| {
            json!({
                "vms": [
                    { "vm": "id-a", "name": "db", "phase": "running", "node": "n1",
                      "alloc": { "vcpus": 4, "memory_mib": 8192, "disk_bytes": 107_374_182_400u64 },
                      "usage": "ok",
                      "samples": [
                        { "t": 1, "cpu": 90.0, "mem_rss_mib": 1, "disk_read_bps": null, "disk_write_bps": null,
                          "disk_read_iops": null, "disk_write_iops": null, "net_rx_bps": null, "net_tx_bps": null },
                        { "t": 2, "cpu": 41.25, "mem_rss_mib": 2048, "disk_read_bps": 1024.0, "disk_write_bps": 512.0,
                          "disk_read_iops": 1.0, "disk_write_iops": 1.0, "net_rx_bps": null, "net_tx_bps": 2048.0 }
                      ] },
                    { "vm": "id-b", "name": "web", "phase": "running", "node": "n2",
                      "alloc": { "vcpus": 1, "memory_mib": 512, "disk_bytes": 0 },
                      "usage": "unavailable", "samples": [] },
                    { "vm": "id-c", "name": "old", "phase": "stopped", "node": null,
                      "alloc": { "vcpus": 2, "memory_mib": 1024, "disk_bytes": 1_073_741_824u64 },
                      "usage": "stopped", "samples": [] }
                ],
                "total": 5,
                "unreachable": ["n2"],
                "unsupported": []
            })
        })
        .await;
        let args = MetricsVmsArgs {
            vms: vec!["db".into(), "web".into()],
            sort: UsageSort::DiskIo,
            limit: Some(3),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        metrics_vms(&client, &args, false, &mut out, &mut err)
            .await
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            ["GET /api/v1/metrics/vms?sort=disk_io&limit=3&vms=db%2Cweb HTTP/1.1"]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME  STATE                  VCPU  MEMORY    DISK      CPU    MEM USED  DISK I/O  NET\n\
             db    running                4     8.0GiB    100.0GiB  41.2%  2.0GiB    1.5KiB/s  2.0KiB/s\n\
             web   running (unavailable)  1     512.0MiB  0B        -      -         -         -\n\
             old   stopped                2     1.0GiB    1.0GiB    -      -         -         -\n"
        );
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "warning: no metrics from: n2\n\
             note: showing 3 of 5 VMs; use --limit or name the VMs\n"
        );
    }

    /// `node stats`는 노드마다 마지막 점을 노드 이름으로 보이고, 점이 없는 노드는 `-`다. 읽지 못한 노드와
    /// 옛 노드는 stderr에 알린다. `-o json`은 응답 그대로(모든 점)이고 노드 목록을 읽지 않는다.
    #[tokio::test]
    async fn node_stats_shows_the_last_sample_of_each_node() {
        let (client, seen) = fake_api(|path| match path {
            "/api/v1/nodes" => json!({ "items": [
                { "id": "id-a", "name": "node-a" }, { "id": "id-b", "name": "node-b" }
            ] }),
            _ => json!({
                "nodes": [
                    { "node": "id-a", "samples": [
                        node_sample(1_762_387_200_123, 99.0),
                        node_sample(1_762_387_205_123, 12.345)
                    ] },
                    { "node": "id-b", "samples": [] }
                ],
                "unreachable": ["node-c"],
                "unsupported": ["node-d"]
            }),
        })
        .await;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        node_stats(&client, false, false, &mut out, &mut err)
            .await
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/nodes HTTP/1.1",
                "GET /api/v1/metrics/nodes HTTP/1.1"
            ]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NODE    TIME                  CPU    MEMORY         DISK READ  DISK WRITE  NET RX    NET TX  DATA FS\n\
             node-a  2025-11-06T00:00:05Z  12.3%  1.0GiB/4.0GiB  1.5KiB/s   -           2.0KiB/s  0B/s    10.0GiB/100.0GiB\n\
             node-b  -                     -      -              -          -           -         -       -\n"
        );
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "warning: no metrics from: node-c\n\
             note: these nodes do not report metrics yet: node-d\n"
        );

        let (mut out, mut err) = (Vec::new(), Vec::new());
        node_stats(&client, false, true, &mut out, &mut err)
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap()[2],
            "GET /api/v1/metrics/nodes HTTP/1.1"
        );
        assert_eq!(seen.lock().unwrap().len(), 3);
        let shown: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(shown["nodes"][0]["samples"].as_array().unwrap().len(), 2);
        assert!(err.is_empty());
    }

    /// `node stats --watch`의 다음 읽기는 모든 노드의 마지막 점 가운데 가장 이른 `t`를 `since`로 보내고,
    /// 새 점이 없는 노드는 전에 받은 마지막 점을 보인다.
    #[tokio::test]
    async fn node_stats_watch_asks_only_for_new_samples() {
        let (client, seen) = fake_api_status(|path| {
            let body = if path.contains("since=") {
                json!({
                    "nodes": [
                        { "node": "id-a", "samples": [] },
                        { "node": "id-b", "samples": [node_sample(1_762_387_215_000, 3.0)] }
                    ],
                    "unreachable": [], "unsupported": []
                })
            } else {
                json!({
                    "nodes": [
                        { "node": "id-a", "samples": [node_sample(1_762_387_205_000, 1.0)] },
                        { "node": "id-b", "samples": [node_sample(1_762_387_210_000, 2.0)] }
                    ],
                    "unreachable": [], "unsupported": []
                })
            };
            (200, body)
        })
        .await;
        let mut state = NodeStatsState::default();
        state.names.insert("id-a".into(), "node-a".into());
        let mut out = Vec::new();
        node_stats_round(&client, &mut state, true, false, &mut out, &mut Vec::new())
            .await
            .unwrap();
        let mut out = Vec::new();
        node_stats_round(&client, &mut state, true, false, &mut out, &mut Vec::new())
            .await
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/metrics/nodes HTTP/1.1",
                "GET /api/v1/metrics/nodes?since=1762387205000 HTTP/1.1"
            ]
        );
        let out = String::from_utf8(out).unwrap();
        let rows: Vec<&str> = out.lines().skip(1).collect();
        // 이름을 모르는 노드는 id로 보인다.
        assert!(
            rows[0].starts_with("node-a  2025-11-06T00:00:05Z  1.0%"),
            "{out}"
        );
        assert!(
            rows[1].starts_with("id-b    2025-11-06T00:00:15Z  3.0%"),
            "{out}"
        );
        assert_eq!(state.since, Some(1_762_387_205_000));
    }

    /// `vm stats`는 VM의 마지막 점을 보이고, `--watch`의 다음 읽기는 그 `t`를 `since`로 보낸다. 점이 없으면
    /// 그 까닭을 stderr에 알린다. `-o json`은 응답 그대로다.
    #[tokio::test]
    async fn vm_stats_shows_the_last_sample() {
        let (client, seen) = fake_api_status(|path| {
            let samples = if path.contains("since=") {
                json!([])
            } else {
                json!([
                    { "t": 1_762_387_200_000u64, "cpu": 1.0, "mem_rss_mib": 1, "disk_read_bps": null,
                      "disk_write_bps": null, "disk_read_iops": null, "disk_write_iops": null,
                      "net_rx_bps": null, "net_tx_bps": null },
                    { "t": 1_762_387_205_123u64, "cpu": 104.25, "mem_rss_mib": 300,
                      "disk_read_bps": 10240.0, "disk_write_bps": 1048576.0, "disk_read_iops": 2.5,
                      "disk_write_iops": 40.0, "net_rx_bps": null, "net_tx_bps": null }
                ])
            };
            let body = json!({
                "vm": "019a0000-0000-7000-8000-000000000001",
                "samples": samples,
                "unreachable": ["node-c"],
                "unsupported": []
            });
            (200, body)
        })
        .await;
        let mut state = VmStatsState::default();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        vm_stats_round(
            &client, "web 1", &mut state, true, false, &mut out, &mut err,
        )
        .await
        .unwrap();
        let table = "TIME                  CPU     MEMORY    DISK READ  DISK WRITE  READ IOPS  WRITE IOPS  NET RX  NET TX\n\
                     2025-11-06T00:00:05Z  104.2%  300.0MiB  10.0KiB/s  1.0MiB/s    2.5        40.0        -       -\n";
        assert_eq!(String::from_utf8(out).unwrap(), table);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "warning: no metrics from: node-c\n"
        );
        // 다음 읽기에 새 점이 없으면 마지막 점을 다시 보인다.
        let mut out = Vec::new();
        vm_stats_round(
            &client,
            "web 1",
            &mut state,
            true,
            false,
            &mut out,
            &mut Vec::new(),
        )
        .await
        .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), table);
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/vms/web%201/metrics HTTP/1.1",
                "GET /api/v1/vms/web%201/metrics?since=1762387205123 HTTP/1.1"
            ]
        );

        // 점이 하나도 없다.
        let mut state = VmStatsState {
            since: Some(1),
            ..Default::default()
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        vm_stats_round(&client, "web", &mut state, true, false, &mut out, &mut err)
            .await
            .unwrap();
        assert_eq!(out.iter().filter(|&&b| b == b'\n').count(), 1);
        assert!(String::from_utf8(err).unwrap().ends_with(
            "note: no metrics yet; the VM is off or started less than 10 seconds ago\n"
        ));

        let (mut out, mut err) = (Vec::new(), Vec::new());
        vm_stats(&client, "web", false, true, &mut out, &mut err)
            .await
            .unwrap();
        let shown: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(shown["samples"].as_array().unwrap().len(), 2);
        assert!(err.is_empty());
    }

    /// 지금까지 본 노드가 응답에 빠진(닿지 않음·옛 버전) 동안은 남은 노드로 `since`를 셈하고, 그 노드가
    /// 돌아온 다음 읽기 한 번만 `since`를 보내지 않는다(돌아온 노드의 시계가 늦으면 그 줄이 멈춘다).
    #[tokio::test]
    async fn node_stats_watch_drops_since_once_after_a_missing_node_returns() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let (client, seen) = fake_api_status(move |_| {
            let a = json!({ "node": "id-a", "samples": [node_sample(1_762_387_210_000, 1.0)] });
            let b = json!({ "node": "id-b", "samples": [node_sample(1_762_387_205_000, 2.0)] });
            let nodes = match calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                1 | 2 => json!([a]),
                _ => json!([a, b]),
            };
            (
                200,
                json!({ "nodes": nodes, "unreachable": ["node-b"], "unsupported": [] }),
            )
        })
        .await;
        let mut state = NodeStatsState::default();
        for _ in 0..5 {
            node_stats_round(
                &client,
                &mut state,
                true,
                false,
                &mut Vec::new(),
                &mut Vec::new(),
            )
            .await
            .unwrap();
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/metrics/nodes HTTP/1.1",
                "GET /api/v1/metrics/nodes?since=1762387205000 HTTP/1.1",
                // id-b가 빠진 동안은 id-a의 마지막 `t`다.
                "GET /api/v1/metrics/nodes?since=1762387210000 HTTP/1.1",
                "GET /api/v1/metrics/nodes?since=1762387210000 HTTP/1.1",
                // id-b가 돌아온 다음 한 번만 `since`가 없다.
                "GET /api/v1/metrics/nodes HTTP/1.1",
            ]
        );
        assert_eq!(state.since, Some(1_762_387_205_000));
    }

    /// `--watch`에서 일시 오류는 stderr에 찍고 다음 회차를 계속한다(점은 그대로). 401·403·404는 끝낸다.
    /// `--watch`가 아니면 오류로 끝난다.
    #[tokio::test]
    async fn stats_watch_survives_transient_errors() {
        let (client, _) = fake_api_status(|path| {
            let status = path
                .rsplit_once("since=")
                .map_or(200, |(_, code)| code.parse().unwrap());
            let body = match status {
                200 => json!({
                    "vm": "019a0000-0000-7000-8000-000000000001",
                    "samples": [{ "t": 500u64, "cpu": 1.0 }],
                    "unreachable": [], "unsupported": []
                }),
                401 => json!({ "code": "unauthorized", "message": "authentication required" }),
                403 => json!({ "code": "forbidden", "message": "permission denied" }),
                404 => json!({ "code": "not_found", "message": "VM web not found" }),
                _ => json!({ "code": "internal", "message": "boom" }),
            };
            (status, body)
        })
        .await;
        // `since`에 상태 코드를 실어 시험 서버가 그 상태로 답하게 한다.
        let mut state = VmStatsState::default();
        vm_stats_round(
            &client,
            "web",
            &mut state,
            true,
            false,
            &mut Vec::new(),
            &mut Vec::new(),
        )
        .await
        .unwrap();
        state.since = Some(503);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        vm_stats_round(&client, "web", &mut state, true, false, &mut out, &mut err)
            .await
            .unwrap();
        assert!(out.is_empty());
        assert_eq!(String::from_utf8(err).unwrap(), "error: boom (internal)\n");
        assert_eq!(state.last.as_ref().unwrap()["t"], 500);
        assert_eq!(state.since, Some(503));
        for code in [401, 403, 404] {
            state.since = Some(code);
            let e = vm_stats_round(
                &client,
                "web",
                &mut state,
                true,
                false,
                &mut Vec::new(),
                &mut Vec::new(),
            )
            .await
            .unwrap_err();
            assert!(ends_stats_watch(&e), "{code}: {e:#}");
        }
        state.since = Some(503);
        vm_stats_round(
            &client,
            "web",
            &mut state,
            false,
            false,
            &mut Vec::new(),
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        let mut state = NodeStatsState {
            since: Some(500),
            ..Default::default()
        };
        let mut err = Vec::new();
        node_stats_round(&client, &mut state, true, false, &mut Vec::new(), &mut err)
            .await
            .unwrap();
        assert_eq!(String::from_utf8(err).unwrap(), "error: boom (internal)\n");
    }

    /// `-o json --watch`는 회차마다 한 줄 compact JSON(JSON Lines)이다.
    #[tokio::test]
    async fn stats_json_watch_prints_one_line_per_round() {
        let (client, _) = fake_api(|_| {
            json!({ "nodes": [{ "node": "id-a", "samples": [node_sample(1_000, 1.0)] }],
                    "unreachable": [], "unsupported": [] })
        })
        .await;
        let mut state = NodeStatsState::default();
        let mut out = Vec::new();
        for _ in 0..2 {
            node_stats_round(&client, &mut state, true, true, &mut out, &mut Vec::new())
                .await
                .unwrap();
        }
        let out = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2, "{out}");
        for line in lines {
            let v: Value = serde_json::from_str(line).unwrap();
            assert_eq!(v["nodes"][0]["node"], "id-a");
        }
    }

    /// `node stats`·`vm stats`는 `--watch`를 받고, 기록 범위(`--range`·`--from`·`--until`·`--points`)는 `--watch`와
    /// 함께 쓰지 않는다. `--until`은 `--from`과 함께만, `--range`는 `--from`과 함께 쓰지 않는다.
    #[test]
    fn parses_stats_commands() {
        let cli = Cli::try_parse_from(["oplctl", "node", "stats", "--watch"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Node {
                cmd: NodeCmd::Stats {
                    node: None,
                    stats: StatsArgs { watch: true, .. }
                }
            }
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "stats", "web"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Stats { vm, stats: StatsArgs { watch: false, ref range } } }
                if vm == "web" && !range.given()
        ));
        let cli =
            Cli::try_parse_from(["oplctl", "node", "stats", "n1", "--range", "week"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Node { cmd: NodeCmd::Stats { node: Some(n), stats } } if n == "n1" && stats.range.given()
        ));
        let cli = Cli::try_parse_from([
            "oplctl", "pool", "stats", "local", "--from", "2d", "--until", "1d", "--points", "10",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Pool { cmd: PoolCmd::Stats { pool, range } } if pool == "local" && range.points == Some(10)
        ));
        for bad in [
            &["oplctl", "node", "stats", "--watch", "--range", "day"][..],
            &["oplctl", "vm", "stats", "web", "--until", "1h"][..],
            &[
                "oplctl", "vm", "stats", "web", "--range", "day", "--from", "2h",
            ][..],
            &["oplctl", "pool", "stats", "local", "--points", "0"][..],
            &["oplctl", "node", "stats", "--range", "decade"][..],
        ] {
            assert!(Cli::try_parse_from(bad).is_err(), "{bad:?}");
        }
    }

    /// `node stats NODE`·`node stats --range`(NODE 없음, 클러스터 요약)·`vm stats --from`·`pool stats`가 부르는 기록 경로
    #[tokio::test]
    async fn stats_with_a_range_call_the_history_routes() {
        let (client, seen) = fake_api(|path| {
            if path.starts_with("/api/v1/metrics/cluster") {
                json!({ "tier": "min30", "step_ms": 1_800_000, "start": 0, "columns": {}, "nodes": [],
                        "node_count": 0, "top": [], "pools": [], "unreachable": [], "unsupported": [] })
            } else {
                json!({ "tier": "raw5s", "step_ms": 5000, "start": 0, "columns": {} })
            }
        })
        .await;
        let mut out = Vec::new();
        for args in [
            &["oplctl", "node", "stats", "n1"][..],
            &["oplctl", "node", "stats", "--range", "month"][..],
            &[
                "oplctl",
                "vm",
                "stats",
                "web",
                "--from",
                "1700000000000",
                "--points",
                "5",
            ][..],
            &["oplctl", "pool", "stats", "local", "--range", "year"][..],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            match cli.cmd {
                Cmd::Node {
                    cmd:
                        NodeCmd::Stats {
                            node: Some(node),
                            stats,
                        },
                } => {
                    let path = format!("/nodes/{}/metrics/history", seg(&node));
                    history(&client, &path, &stats.range, true, &mut out)
                        .await
                        .unwrap()
                }
                Cmd::Node {
                    cmd: NodeCmd::Stats { node: None, stats },
                } => {
                    assert!(stats.range.given());
                    cluster_history(&client, &stats.range, true, &mut out, &mut Vec::new())
                        .await
                        .unwrap()
                }
                Cmd::Vm { cmd } => vm(&client, cmd, true, &mut out).await.unwrap(),
                Cmd::Pool {
                    cmd: PoolCmd::Stats { pool, range },
                } => {
                    let path = format!("/storage-pools/{}/metrics/history", seg(&pool));
                    history(&client, &path, &range, true, &mut out)
                        .await
                        .unwrap()
                }
                _ => unreachable!(),
            }
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/nodes/n1/metrics/history HTTP/1.1",
                "GET /api/v1/metrics/cluster?range=month HTTP/1.1",
                "GET /api/v1/vms/web/metrics/history?from=1700000000000&points=5 HTTP/1.1",
                "GET /api/v1/storage-pools/local/metrics/history?range=year HTTP/1.1",
            ]
        );
    }

    /// `--since`의 기간(`30m`·`1h`·`7d`)은 지금에서 뺀 유닉스 밀리초로, 나머지는 그대로 보낸다.
    #[test]
    fn audit_since_turns_durations_into_milliseconds() {
        let now = 1_762_400_000_000;
        assert_eq!(audit_since("30m", now), (now - 30 * 60_000).to_string());
        assert_eq!(audit_since("1h", now), (now - 3_600_000).to_string());
        assert_eq!(audit_since("7d", now), (now - 7 * 86_400_000).to_string());
        assert_eq!(audit_since("90s", now), (now - 90_000).to_string());
        assert_eq!(
            audit_since("2026-11-06T00:00:00Z", now),
            "2026-11-06T00:00:00Z"
        );
        assert_eq!(audit_since("1762400000000", now), "1762400000000");
        assert_eq!(audit_since("xd", now), "xd");
    }

    /// `audit`는 거르기를 쿼리로 보내고 표를 보인다. 읽지 못한 노드와 잘림은 stderr에 알린다.
    /// `-o json`은 응답 그대로이고 stderr에 쓰지 않는다.
    #[tokio::test]
    async fn audit_shows_a_table_and_warnings() {
        let (client, seen) = fake_api(|_| {
            json!({
                "entries": [
                    { "id": "019a0000-0000-7000-8000-000000000002", "time": 1_762_387_205_123u64,
                      "node": "node-a", "user": "alice", "user_id": null, "role": "admin",
                      "auth": "token", "ip": "10.0.0.5", "method": "POST",
                      "path": "/vms/web-1/actions/start", "action": "POST /vms/{key}/actions/{action}",
                      "target": { "kind": "vms", "key": "web-1" }, "status": 202,
                      "duration_ms": 12, "detail": null },
                    { "id": "019a0000-0000-7000-8000-000000000001", "time": 1_762_387_200_000u64,
                      "node": "node-b", "user": null, "user_id": null, "role": null,
                      "auth": "none", "ip": "10.0.0.9", "method": "POST", "path": "/auth/login",
                      "action": "POST /auth/login", "target": null, "status": 401,
                      "duration_ms": 3, "detail": "username=bob" },
                    { "id": "019a0000-0000-7000-8000-000000000000", "time": 1_762_387_100_000u64,
                      "node": "node-a", "user": "alice", "user_id": null, "role": "admin",
                      "auth": "session", "ip": "10.0.0.5", "method": "POST", "path": "/auth/logout",
                      "action": "POST /auth/logout", "target": null, "status": 204,
                      "duration_ms": 1, "detail": null }
                ],
                "unreachable": ["node-c", "node-d"],
                "disabled": ["node-e"],
                "truncated": true
            })
        })
        .await;
        let args = [
            "oplctl",
            "audit",
            "--since",
            "2026-11-06T00:00:00Z",
            "--until",
            "1762400000000",
            "--user",
            "alice",
            "--node",
            "node-a",
            "--action",
            "start",
            "--limit",
            "5",
        ];
        let Cmd::Audit(a) = Cli::try_parse_from(args).unwrap().cmd else {
            unreachable!()
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        audit(&client, a, false, &mut out, &mut err).await.unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/audit?since=2026-11-06T00%3A00%3A00Z&until=1762400000000\
              &user=alice&node=node-a&action=start&limit=5 HTTP/1.1"
            ]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "TIME                  NODE    USER   IP        ACTION                            TARGET        STATUS\n\
             2025-11-06T00:00:05Z  node-a  alice  10.0.0.5  POST /vms/{key}/actions/{action}  vms/web-1     202\n\
             2025-11-06T00:00:00Z  node-b  -      10.0.0.9  POST /auth/login                  username=bob  401\n\
             2025-11-05T23:58:20Z  node-a  alice  10.0.0.5  POST /auth/logout                 -             204\n"
        );
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "warning: no audit records from: node-c, node-d\n\
             note: the audit log is disabled on: node-e\n\
             note: more entries match; narrow the range or raise --limit\n"
        );

        // 거르기가 없으면 쿼리도 없다(서버 기본값: 지난 24시간, 200개).
        let Cmd::Audit(a) = Cli::try_parse_from(["oplctl", "audit"]).unwrap().cmd else {
            unreachable!()
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        audit(&client, a, true, &mut out, &mut err).await.unwrap();
        assert_eq!(seen.lock().unwrap()[1], "GET /api/v1/audit HTTP/1.1");
        let shown: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(shown["unreachable"], json!(["node-c", "node-d"]));
        assert_eq!(shown["entries"][1]["detail"], "username=bob");
        assert!(err.is_empty());

        // 기간 --since는 --until과 함께 줄 수 없다(서버에 보내지 않는다).
        let args = [
            "oplctl",
            "audit",
            "--since",
            "1h",
            "--until",
            "1762400000000",
        ];
        let Cmd::Audit(a) = Cli::try_parse_from(args).unwrap().cmd else {
            unreachable!()
        };
        let e = audit(&client, a, false, &mut Vec::new(), &mut Vec::new())
            .await
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            "a relative --since cannot be combined with --until; give a time"
        );
        assert_eq!(seen.lock().unwrap().len(), 2);

        // `audit verify`는 하위 명령이고(계획 127-1), 목록 거르기와 함께 줄 수 없다.
        let Cmd::Audit(a) = Cli::try_parse_from(["oplctl", "audit", "verify", "--path", "/x"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        assert!(
            matches!(a.cmd, Some(AuditCmd::Verify { path: Some(p), .. }) if p == Path::new("/x"))
        );
        assert!(Cli::try_parse_from(["oplctl", "audit", "verify", "--ca", "/ca"]).is_err());
        assert!(Cli::try_parse_from(["oplctl", "audit", "--user", "a", "verify"]).is_err());
    }

    /// `fake_api_bodies`가 남긴 요청
    #[derive(Debug)]
    struct SeenRequest {
        line: String,
        if_match: Option<String>,
        body: Value,
    }

    /// `fake_api`와 같고 요청의 `if-match`와 JSON 본문도 남긴다. 응답에는 세션 쿠키를 붙인다.
    async fn fake_api_bodies(
        reply: fn(&str) -> Value,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<SeenRequest>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut chunk = vec![0; 4096];
                // 머리와 content-length만큼의 본문을 다 읽는다.
                let (head, body) = loop {
                    let n = sock.read(&mut chunk).await.unwrap();
                    assert!(n > 0, "connection closed mid-request");
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break (head.to_string(), body.to_string());
                    }
                };
                let line = head.lines().next().unwrap_or("").to_string();
                let path = line.split(' ').nth(1).unwrap_or("").to_string();
                let if_match = head.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("if-match")
                        .then(|| v.trim().to_string())
                });
                log.lock().unwrap().push(SeenRequest {
                    line,
                    if_match,
                    body: serde_json::from_str(&body).unwrap_or(Value::Null),
                });
                let body = reply(&path).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nset-cookie: orbivisor_session=s1; Path=/\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });
        (base, seen)
    }

    fn realm_cmd(args: &[&str]) -> Result<RealmCmd, clap::Error> {
        let mut all = vec!["oplctl", "realm"];
        all.extend_from_slice(args);
        match Cli::try_parse_from(all)?.cmd {
            Cmd::Realm { cmd } => Ok(cmd),
            _ => unreachable!(),
        }
    }

    /// `realm add-ldap`은 url·base DN이 필요하고, `--group`은 마지막 `=`에서 나눈다.
    #[test]
    fn parses_realm_commands() {
        let RealmCmd::AddLdap(add) = realm_cmd(&[
            "add-ldap",
            "corp",
            "--url",
            "ldaps://ldap.example.com",
            "--base-dn",
            "dc=example,dc=com",
            "--group",
            "cn=admins,dc=example,dc=com=admin",
            "--group",
            "cn=staff,dc=example,dc=com=Viewer",
        ])
        .unwrap() else {
            panic!("add-ldap")
        };
        assert_eq!(add.ldap.groups.len(), 2);
        assert_eq!(add.ldap.groups[0].0, "cn=admins,dc=example,dc=com");
        assert!(matches!(add.ldap.groups[0].1, Role::Admin));
        assert!(matches!(add.ldap.groups[1].1, Role::Viewer));

        assert_eq!(
            parse_group_role("cn=a,dc=x=root").unwrap_err(),
            "invalid role \"root\" in \"cn=a,dc=x=root\": use admin, operator, viewer, auditor or none"
        );
        assert!(matches!(
            parse_group_role("cn=audit,dc=x=auditor").unwrap().1,
            Role::Auditor
        ));
        assert!(parse_group_role("admins").is_err());
        assert!(parse_group_role("=admin").is_err());

        for args in [
            // url·base DN이 없다.
            &["add-ldap", "corp", "--url", "ldaps://h"][..],
            &["add-ldap", "corp", "--base-dn", "dc=x"][..],
            // 비밀번호를 주면서 지울 수는 없다.
            &[
                "set-ldap",
                "corp",
                "--clear-bind-password",
                "--bind-password-file",
                "f",
            ][..],
            // 지우기와 설정은 함께 줄 수 없다.
            &["set-ldap", "corp", "--clear-bind-dn", "--bind-dn", "cn=x"][..],
            &[
                "set-ldap",
                "corp",
                "--clear-bind-dn",
                "--bind-password-file",
                "f",
            ][..],
            &["set-ldap", "corp", "--clear-ca", "--ca-file", "f"][..],
            &[
                "set-ldap",
                "corp",
                "--clear-default-role",
                "--default-role",
                "viewer",
            ][..],
            &[
                "set-ldap",
                "corp",
                "--clear-groups",
                "--group",
                "cn=x=admin",
            ][..],
            // 비밀번호 파일은 사용자와 함께
            &["test", "corp", "--password-file", "f"][..],
        ] {
            assert!(realm_cmd(args).is_err(), "{args:?}");
        }
        let RealmCmd::Test { user, .. } = realm_cmd(&["test", "corp", "--user", "alice"]).unwrap()
        else {
            panic!("test")
        };
        assert_eq!(user.as_deref(), Some("alice"));
    }

    /// `add-ldap`의 본문은 준 것만 담는다(나머지는 서버 기본값).
    #[test]
    fn realm_add_body_sends_only_what_is_given() {
        let RealmCmd::AddLdap(add) = realm_cmd(&[
            "add-ldap",
            "corp",
            "--url",
            "ldap://ldap.example.com",
            "--base-dn",
            "dc=example,dc=com",
        ])
        .unwrap() else {
            unreachable!()
        };
        assert_eq!(
            realm_add_body(&add, LdapFiles::default()),
            json!({
                "name": "corp",
                "backend": { "kind": "ldap", "url": "ldap://ldap.example.com", "base_dn": "dc=example,dc=com" },
                "roles": { "groups": [] }
            })
        );

        let RealmCmd::AddLdap(add) = realm_cmd(&[
            "add-ldap",
            "corp",
            "--url",
            "ldaps://ldap.example.com",
            "--base-dn",
            "dc=example,dc=com",
            "--bind-dn",
            "cn=svc,dc=example,dc=com",
            "--user-filter",
            "(sAMAccountName={username})",
            "--group-attr",
            "isMemberOf",
            "--timeout",
            "5",
            "--display",
            "Corp",
            "--group",
            "cn=ops,dc=example,dc=com=operator",
            "--default-role",
            "viewer",
        ])
        .unwrap() else {
            unreachable!()
        };
        let files = LdapFiles {
            bind_password: Some("svc-pw".into()),
            ca_pem: Some("PEM".into()),
        };
        assert_eq!(
            realm_add_body(&add, files),
            json!({
                "name": "corp",
                "display": "Corp",
                "backend": {
                    "kind": "ldap", "url": "ldaps://ldap.example.com", "base_dn": "dc=example,dc=com",
                    "bind_dn": "cn=svc,dc=example,dc=com", "bind_password": "svc-pw",
                    "user_filter": "(sAMAccountName={username})", "group_attr": "isMemberOf",
                    "ca_pem": "PEM", "timeout_secs": 5
                },
                "roles": {
                    "groups": [{ "group": "cn=ops,dc=example,dc=com", "role": "operator" }],
                    "default": "viewer"
                }
            })
        );
    }

    fn sample_realm() -> Value {
        json!({
            "id": "019a0000-0000-7000-8000-000000000001", "name": "corp", "revision": 4,
            "display": "Corp",
            "backend": {
                "kind": "ldap", "url": "ldaps://ldap.example.com", "bind_dn": "cn=svc,dc=example,dc=com",
                "base_dn": "dc=example,dc=com", "user_filter": "(uid={username})",
                "group_attr": "memberOf", "timeout_secs": 10, "has_bind_password": true
            },
            "roles": {
                "groups": [{ "group": "cn=admins,dc=example,dc=com", "role": "admin" }],
                "default": "viewer"
            }
        })
    }

    /// `set-ldap`은 지금 영역에 준 것만 바꾼다. 비밀번호는 주지 않으면 빼고(서버가 둔다),
    /// `--clear-bind-password`면 빈 글이다. `--group`을 주면 표 전체를 바꾼다.
    #[test]
    fn realm_set_body_changes_only_what_is_given() {
        let RealmCmd::SetLdap(set) = realm_cmd(&["set-ldap", "corp", "--timeout", "3"]).unwrap()
        else {
            unreachable!()
        };
        let kept = json!({
            "display": "Corp",
            "backend": {
                "kind": "ldap", "url": "ldaps://ldap.example.com", "bind_dn": "cn=svc,dc=example,dc=com",
                "base_dn": "dc=example,dc=com", "user_filter": "(uid={username})",
                "group_attr": "memberOf", "timeout_secs": 3
            },
            "roles": {
                "groups": [{ "group": "cn=admins,dc=example,dc=com", "role": "admin" }],
                "default": "viewer"
            }
        });
        assert_eq!(
            realm_set_body(&sample_realm(), &set, LdapFiles::default()).unwrap(),
            kept
        );

        let RealmCmd::SetLdap(set) = realm_cmd(&[
            "set-ldap",
            "corp",
            "--url",
            "ldap://other.example.com",
            "--clear-bind-dn",
            "--clear-ca",
            "--group",
            "cn=ops,dc=example,dc=com=operator",
            "--default-role",
            "admin",
            "--display",
            "Corporate",
        ])
        .unwrap() else {
            unreachable!()
        };
        let mut with_ca = sample_realm();
        with_ca["backend"]["ca_pem"] = json!("PEM");
        let body = realm_set_body(&with_ca, &set, LdapFiles::default()).unwrap();
        assert_eq!(body["display"], "Corporate");
        assert_eq!(body["backend"]["url"], "ldap://other.example.com");
        // --clear-bind-dn은 저장된 비밀번호도 지운다.
        assert_eq!(body["backend"]["bind_password"], "");
        assert!(body["backend"].get("bind_dn").is_none(), "{body}");
        assert!(body["backend"].get("ca_pem").is_none(), "{body}");
        assert_eq!(
            body["roles"],
            json!({
                "groups": [{ "group": "cn=ops,dc=example,dc=com", "role": "operator" }],
                "default": "admin"
            })
        );

        // 새 비밀번호와 CA
        let RealmCmd::SetLdap(set) = realm_cmd(&["set-ldap", "corp"]).unwrap() else {
            unreachable!()
        };
        let files = LdapFiles {
            bind_password: Some("new-pw".into()),
            ca_pem: Some("PEM".into()),
        };
        let body = realm_set_body(&sample_realm(), &set, files).unwrap();
        assert_eq!(body["backend"]["bind_password"], "new-pw");
        assert_eq!(body["backend"]["ca_pem"], "PEM");

        // 그룹 표와 기본 역할 지우기
        let RealmCmd::SetLdap(set) =
            realm_cmd(&["set-ldap", "corp", "--clear-groups", "--clear-default-role"]).unwrap()
        else {
            unreachable!()
        };
        let body = realm_set_body(&sample_realm(), &set, LdapFiles::default()).unwrap();
        assert_eq!(body["roles"], json!({ "groups": [] }));

        // 서비스 계정 DN이 남는데 비밀번호만 지울 수는 없다(새 DN을 줘도).
        for args in [
            &["set-ldap", "corp", "--clear-bind-password"][..],
            &[
                "set-ldap",
                "corp",
                "--clear-bind-password",
                "--bind-dn",
                "cn=other",
            ][..],
        ] {
            let RealmCmd::SetLdap(set) = realm_cmd(args).unwrap() else {
                unreachable!()
            };
            let e = realm_set_body(&sample_realm(), &set, LdapFiles::default()).unwrap_err();
            assert_eq!(
                e.to_string(),
                "--clear-bind-password needs --clear-bind-dn (or give --bind-password-file)"
            );
        }
        // DN이 없는 영역이나 DN도 지우면 된다.
        let mut anon = sample_realm();
        anon["backend"].as_object_mut().unwrap().remove("bind_dn");
        let RealmCmd::SetLdap(set) =
            realm_cmd(&["set-ldap", "corp", "--clear-bind-password"]).unwrap()
        else {
            unreachable!()
        };
        let body = realm_set_body(&anon, &set, LdapFiles::default()).unwrap();
        assert_eq!(body["backend"]["bind_password"], "");
        let RealmCmd::SetLdap(set) = realm_cmd(&[
            "set-ldap",
            "corp",
            "--clear-bind-password",
            "--clear-bind-dn",
        ])
        .unwrap() else {
            unreachable!()
        };
        let body = realm_set_body(&sample_realm(), &set, LdapFiles::default()).unwrap();
        assert!(body["backend"].get("bind_dn").is_none(), "{body}");
    }

    /// url·bind_dn·CA를 바꾸면서 비밀번호를 주지 않으면 서버의 400을 그대로 보인다.
    #[tokio::test]
    async fn realm_set_shows_the_server_refusal() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let (client, seen) = fake_api_status(move |_| {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                (200, sample_realm())
            } else {
                (
                    400,
                    json!({
                        "code": "invalid_request",
                        "message": "bind_password must be given again when url, bind_dn or ca_pem changes"
                    }),
                )
            }
        })
        .await;
        let e = realm(
            &client,
            realm_cmd(&["set-ldap", "corp", "--url", "ldaps://other.example.com"]).unwrap(),
            false,
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert!(
            e.to_string()
                .contains("bind_password must be given again when url, bind_dn or ca_pem changes"),
            "{e}"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /api/v1/realms/corp HTTP/1.1",
                "PUT /api/v1/realms/corp HTTP/1.1"
            ]
        );
    }

    #[test]
    fn realm_show_lines() {
        assert_eq!(
            realm_lines(&sample_realm()).join("\n"),
            "name: corp\n\
             display: Corp\n\
             kind: ldap\n\
             url: ldaps://ldap.example.com\n\
             base dn: dc=example,dc=com\n\
             bind dn: cn=svc,dc=example,dc=com\n\
             bind password: set\n\
             user filter: (uid={username})\n\
             group attribute: memberOf\n\
             ca: system roots\n\
             timeout: 10s\n\
             groups:\n  cn=admins,dc=example,dc=com = admin\n\
             default role: viewer"
        );
        let mut bare = sample_realm();
        bare["backend"]["has_bind_password"] = json!(false);
        bare["backend"]["ca_pem"] = json!("PEM");
        bare["roles"] = json!({ "groups": [] });
        let lines = realm_lines(&bare);
        for line in [
            "bind password: none",
            "ca: custom (PEM)",
            "groups: none",
            "default role: none",
        ] {
            assert!(lines.contains(&line.to_string()), "{line}: {lines:?}");
        }
    }

    /// 계획 193: `set-saml`은 준 것만 바꾸고 보기에만 있는 칸을 빼며, 메타데이터를 주면 IdP 값을 비워 서버가 새로 채우게 한다(직접 준
    /// 값은 그대로 이긴다).
    #[test]
    fn saml_realm_bodies() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path.to_str().unwrap().to_string()
        };
        let (metadata, pem) = (file("idp.xml", "<x/>"), file("idp.pem", "PEM\n"));
        let RealmCmd::AddSaml(add) = realm_cmd(&[
            "add-saml",
            "corp",
            "--metadata-file",
            &metadata,
            "--group",
            "admins=admin",
        ])
        .unwrap() else {
            unreachable!()
        };
        assert_eq!(
            realm_add_saml_body(&add).unwrap(),
            json!({ "name": "corp",
                "backend": { "kind": "saml", "metadata_xml": "<x/>", "idp_entity_id": "", "sso_url": "", "certificates": [] },
                "roles": { "groups": [{ "group": "admins", "role": "admin" }] } })
        );

        let current = json!({ "name": "corp", "revision": 4, "display": "Corp", "scim_enabled": true,
            "backend": { "kind": "saml", "idp_entity_id": "https://idp", "sso_url": "https://idp/sso",
                "certificates": ["OLD"], "certificates_expire_at": [1_700_000_000], "sp_entity_id": "opl",
                "effective_sp_entity_id": "opl", "groups_attribute": "groups" },
            "roles": { "groups": [], "default": "viewer" } });
        let set = |args: &[&str]| {
            let args = [&["set-saml", "corp"], args].concat();
            let RealmCmd::SetSaml(set) = realm_cmd(&args).unwrap() else {
                unreachable!()
            };
            realm_set_saml_body(&current, &set).unwrap()
        };
        assert_eq!(
            set(&["--certificate-file", &pem, "--clear-sp-entity-id"]),
            json!({ "display": "Corp", "roles": { "groups": [], "default": "viewer" },
                "backend": { "kind": "saml", "idp_entity_id": "https://idp", "sso_url": "https://idp/sso",
                    "certificates": ["PEM\n"], "groups_attribute": "groups" } })
        );
        let backend = &set(&["--metadata-file", &metadata, "--sso-url", "https://new"])["backend"];
        assert_eq!(
            (
                &backend["idp_entity_id"],
                &backend["sso_url"],
                &backend["certificates"]
            ),
            (&json!(""), &json!("https://new"), &json!([]))
        );
        let lines = realm_lines(&current);
        for line in [
            "certificates expire: 2023-11-14 22:13",
            "username attribute: NameID",
            "sp entity id: opl",
            "acs path: /api/v1/auth/saml/corp/acs",
            "scim: enabled",
        ] {
            assert!(lines.contains(&line.to_string()), "{line}: {lines:?}");
        }
    }

    /// 계획 193: SCIM 상태와 토큰 명령이 부르는 API. 만료 없는 토큰은 보내지 않고 거절한다.
    #[tokio::test]
    async fn scim_commands_call_the_api() {
        const ID: &str = "019a0000-0000-7000-8000-000000000009";
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/realms/corp/scim" => json!({
                "enabled": true, "path": "/scim/v2/corp", "last_request_at": null,
                "tokens": [{ "id": ID, "created_at": 1, "expires_at": 1_700_000_000 }],
                "users": 3, "disabled_users": 1, "unprovisioned_users": 1, "unprovisioned": ["bob@corp"],
                "groups": [{ "id": ID, "display_name": "Admins", "external_id": null, "members": 2, "role": "admin" }]
            }),
            _ => json!({ "secret": "opl_scim_x" }),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let run = async |args: &[&str]| {
            let mut out = Vec::new();
            let args = [&["scim"], args].concat();
            realm(&client, realm_cmd(&args).unwrap(), false, &mut out)
                .await
                .map(|()| String::from_utf8(out).unwrap())
        };
        assert_eq!(
            run(&["status", "corp"]).await.unwrap(),
            format!(
                "scim: enabled\npath: /scim/v2/corp\nlast request: never\nusers: 3 (1 disabled)\n\
                 not provisioned: 1 (bob@corp)\ntokens:\n  {ID} expires 2023-11-14 22:13\n\
                 groups:\n  Admins: 2 members, role admin\n"
            )
        );
        let made = run(&["create-token", "corp", "--expires", "2027-06-01T00:00:00Z"]).await;
        assert_eq!(made.unwrap(), "opl_scim_x\n");
        run(&["delete-token", "corp", ID]).await.unwrap();
        assert!(
            run(&["create-token", "corp", "--expires", "never"])
                .await
                .is_err()
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[1].body, json!({ "expires_at": 1_811_808_000u64 }));
    }

    /// 영역 명령이 부르는 API: 파일의 비밀번호·CA는 본문에, `set-ldap`은 읽은 revision을
    /// If-Match로, `test`는 단계 표를 보이고 실패한 단계가 있으면 오류다.
    #[tokio::test]
    async fn realm_commands_call_the_api() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/realms" => json!({ "revision": 7, "items": [sample_realm()] }),
            "/api/v1/realms/corp/actions/test" => json!({
                "steps": [
                    { "name": "connect", "ok": true, "message": "connected to ldaps://ldap.example.com" },
                    { "name": "service_bind", "ok": true, "message": "bound as cn=svc,dc=example,dc=com" },
                    { "name": "search", "ok": true, "message": "found uid=alice,dc=example,dc=com" },
                    { "name": "user_bind", "ok": true, "message": "the password is correct" },
                    { "name": "groups", "ok": true, "message": "2 groups" }
                ],
                "dn": "uid=alice,dc=example,dc=com",
                "groups": ["cn=admins,dc=example,dc=com", "cn=staff,dc=example,dc=com"],
                "role": "admin"
            }),
            "/api/v1/realms/broken/actions/test" => json!({
                "steps": [{ "name": "connect", "ok": false, "message": "connection refused" }],
                "dn": null, "groups": [], "role": null
            }),
            _ => sample_realm(),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("pw");
        std::fs::write(&secret, "svc-pw\n").unwrap();
        let ca = dir.path().join("ca.pem");
        std::fs::write(&ca, "-----BEGIN CERTIFICATE-----\nX\n").unwrap();
        let (secret, ca) = (secret.to_str().unwrap(), ca.to_str().unwrap());

        let mut out = Vec::new();
        for args in [
            &["list"][..],
            &[
                "add-ldap",
                "corp",
                "--url",
                "ldaps://ldap.example.com",
                "--base-dn",
                "dc=example,dc=com",
                "--bind-dn",
                "cn=svc,dc=example,dc=com",
                "--bind-password-file",
                secret,
                "--ca-file",
                ca,
            ][..],
            &["set-ldap", "corp", "--bind-password-file", secret][..],
            &["remove", "corp"][..],
            &["test", "corp", "--user", "alice", "--password-file", secret][..],
        ] {
            realm(&client, realm_cmd(args).unwrap(), false, &mut out)
                .await
                .unwrap();
        }
        let e = realm(
            &client,
            realm_cmd(&["test", "broken", "--user", "a", "--password-file", secret]).unwrap(),
            false,
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(e.to_string(), "realm broken: the connect step failed");

        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().map(|r| r.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "GET /api/v1/realms HTTP/1.1",
                "POST /api/v1/realms HTTP/1.1",
                "GET /api/v1/realms/corp HTTP/1.1",
                "PUT /api/v1/realms/corp HTTP/1.1",
                "DELETE /api/v1/realms/corp HTTP/1.1",
                "GET /api/v1/realms/corp HTTP/1.1",
                "POST /api/v1/realms/corp/actions/test HTTP/1.1",
                "GET /api/v1/realms/broken HTTP/1.1",
                "POST /api/v1/realms/broken/actions/test HTTP/1.1",
            ]
        );
        assert_eq!(seen[1].body["backend"]["bind_password"], "svc-pw");
        assert_eq!(
            seen[1].body["backend"]["ca_pem"],
            "-----BEGIN CERTIFICATE-----\nX\n"
        );
        assert_eq!(seen[3].if_match.as_deref(), Some("4"));
        assert_eq!(seen[3].body["backend"]["bind_password"], "svc-pw");
        assert!(seen[3].body["backend"].get("has_bind_password").is_none());
        assert_eq!(
            seen[6].body,
            json!({ "username": "alice", "password": "svc-pw" })
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME  DISPLAY  KIND  URL\n\
             corp  Corp     ldap  ldaps://ldap.example.com\n\
             realm corp created\n\
             realm corp updated\n\
             realm corp removed\n\
             STEP          RESULT  MESSAGE\n\
             connect       ok      connected to ldaps://ldap.example.com\n\
             service_bind  ok      bound as cn=svc,dc=example,dc=com\n\
             search        ok      found uid=alice,dc=example,dc=com\n\
             user_bind     ok      the password is correct\n\
             groups        ok      2 groups\n\
             dn: uid=alice,dc=example,dc=com\n\
             groups: cn=admins,dc=example,dc=com, cn=staff,dc=example,dc=com\n\
             role: admin\n"
        );
    }

    /// `login --realm`은 로그인 본문에 영역을 넣고(local이면 넣지 않음) 서버가 정한 이름을 돌려준다.
    #[tokio::test]
    async fn login_sends_the_realm() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/auth/login" => json!({ "name": "alice@corp", "role": "admin" }),
            "/api/v1/tokens" => json!({ "secret": "opl_t_s" }),
            _ => json!({}),
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let pw = dir.path().join("pw");
        std::fs::write(&pw, "alice-pw\n").unwrap();
        let pw = pw.to_str().unwrap();
        for (realm, expected) in [(Some("corp"), Some("corp")), (None, None)] {
            let mut args = vec!["oplctl", "login", "--user", "Alice", "--password-file", pw];
            if let Some(realm) = realm {
                args.extend(["--realm", realm]);
            }
            let Cmd::Login(args) = Cli::try_parse_from(args).unwrap().cmd else {
                unreachable!()
            };
            assert_eq!(
                login(
                    &base,
                    &args,
                    None,
                    &mut |_: &str| -> anyhow::Result<String> { panic!("asked") },
                    &mut Vec::new()
                )
                .await
                .unwrap(),
                ("opl_t_s".to_string(), "alice@corp".to_string())
            );
            let seen = seen.lock().unwrap();
            let sent = &seen[seen.len() - 3];
            assert_eq!(sent.line, "POST /api/v1/auth/login HTTP/1.1");
            assert_eq!(sent.body["username"], "Alice");
            assert_eq!(sent.body["password"], "alice-pw");
            assert_eq!(sent.body.get("realm").and_then(Value::as_str), expected);
        }
    }

    /// 로그인 응답에 `second_factor`가 있으면 `--code`를 둘째 단계로 보낸 뒤(같은 쿠키) 토큰을 만든다.
    #[tokio::test]
    async fn login_sends_the_second_factor() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/auth/login" => json!({
                "name": "alice", "role": "operator",
                "second_factor": { "methods": ["totp", "recovery"], "enroll": false, "expires_at": 1 }
            }),
            "/api/v1/tokens" => json!({ "secret": "opl_t_s" }),
            _ => json!({ "name": "alice" }),
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let pw = dir.path().join("pw");
        std::fs::write(&pw, "alice-pw\n").unwrap();
        let argv = [
            "oplctl",
            "login",
            "--user",
            "alice",
            "--password-file",
            pw.to_str().unwrap(),
            "--code",
            "123 456",
        ];
        let Cmd::Login(args) = Cli::try_parse_from(argv).unwrap().cmd else {
            unreachable!()
        };
        assert_eq!(
            login(
                &base,
                &args,
                None,
                &mut |_: &str| -> anyhow::Result<String> { panic!("asked") },
                &mut Vec::new()
            )
            .await
            .unwrap(),
            ("opl_t_s".to_string(), "alice".to_string())
        );
        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().map(|r| r.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "POST /api/v1/auth/login HTTP/1.1",
                "POST /api/v1/auth/login/second-factor HTTP/1.1",
                "POST /api/v1/tokens HTTP/1.1",
                "POST /api/v1/auth/logout HTTP/1.1",
            ]
        );
        assert_eq!(seen[1].body, json!({ "totp": "123456" }));
        // 토큰 인자와 함께 줄 수 없다.
        assert!(
            Cli::try_parse_from(["oplctl", "login", "--token-file", "t", "--code", "1"]).is_err()
        );
    }

    /// `realm add-oidc`는 issuer·client ID가 필요하고, 지우기와 설정은 함께 줄 수 없다.
    /// `test`는 사용자 없이도 된다(OIDC).
    #[test]
    fn parses_oidc_realm_commands() {
        let RealmCmd::AddOidc(add) = realm_cmd(&[
            "add-oidc",
            "okta",
            "--issuer",
            "https://idp.example.com",
            "--client-id",
            "oplite",
            "--scope",
            "openid",
            "--scope",
            "groups",
            "--group",
            "opl-admins=admin",
        ])
        .unwrap() else {
            panic!("add-oidc")
        };
        assert_eq!(add.oidc.scopes, ["openid", "groups"]);
        assert_eq!(add.oidc.groups[0].0, "opl-admins");
        assert!(matches!(add.oidc.groups[0].1, Role::Admin));

        for args in [
            &["add-oidc", "okta", "--issuer", "https://idp"][..],
            &["add-oidc", "okta", "--client-id", "oplite"][..],
            &[
                "set-oidc",
                "okta",
                "--clear-client-secret",
                "--client-secret-file",
                "f",
            ][..],
            &["set-oidc", "okta", "--clear-ca", "--ca-file", "f"][..],
            &[
                "set-oidc",
                "okta",
                "--clear-default-role",
                "--default-role",
                "viewer",
            ][..],
            &["set-oidc", "okta", "--clear-groups", "--group", "g=admin"][..],
        ] {
            assert!(realm_cmd(args).is_err(), "{args:?}");
        }
        let RealmCmd::Test { user, .. } = realm_cmd(&["test", "okta"]).unwrap() else {
            panic!("test")
        };
        assert_eq!(user, None);
    }

    /// `add-oidc`의 본문은 준 것만 담는다(나머지는 서버 기본값).
    #[test]
    fn realm_add_oidc_body_sends_only_what_is_given() {
        let RealmCmd::AddOidc(add) = realm_cmd(&[
            "add-oidc",
            "okta",
            "--issuer",
            "https://idp.example.com",
            "--client-id",
            "oplite",
        ])
        .unwrap() else {
            unreachable!()
        };
        assert_eq!(
            realm_add_oidc_body(&add, OidcFiles::default()),
            json!({
                "name": "okta",
                "backend": { "kind": "oidc", "issuer": "https://idp.example.com", "client_id": "oplite" },
                "roles": { "groups": [] }
            })
        );

        let RealmCmd::AddOidc(add) = realm_cmd(&[
            "add-oidc",
            "okta",
            "--issuer",
            "https://idp.example.com/oauth2/default",
            "--client-id",
            "oplite",
            "--scope",
            "openid",
            "--scope",
            "groups",
            "--username-claim",
            "email",
            "--groups-claim",
            "roles",
            "--timeout",
            "5",
            "--display",
            "Okta",
            "--group",
            "opl-ops=operator",
            "--default-role",
            "viewer",
        ])
        .unwrap() else {
            unreachable!()
        };
        let files = OidcFiles {
            client_secret: Some("s3cret".into()),
            ca_pem: Some("PEM".into()),
        };
        assert_eq!(
            realm_add_oidc_body(&add, files),
            json!({
                "name": "okta",
                "display": "Okta",
                "backend": {
                    "kind": "oidc", "issuer": "https://idp.example.com/oauth2/default",
                    "client_id": "oplite", "client_secret": "s3cret", "scopes": ["openid", "groups"],
                    "username_claim": "email", "groups_claim": "roles", "ca_pem": "PEM",
                    "timeout_secs": 5
                },
                "roles": {
                    "groups": [{ "group": "opl-ops", "role": "operator" }],
                    "default": "viewer"
                }
            })
        );
    }

    fn sample_oidc_realm() -> Value {
        json!({
            "id": "019a0000-0000-7000-8000-000000000002", "name": "okta", "revision": 9,
            "display": "Okta",
            "backend": {
                "kind": "oidc", "issuer": "https://idp.example.com", "client_id": "oplite",
                "scopes": ["openid", "profile", "email"], "username_claim": "preferred_username",
                "groups_claim": "groups", "timeout_secs": 10, "has_client_secret": true
            },
            "roles": {
                "groups": [{ "group": "opl-admins", "role": "admin" }],
                "default": "viewer"
            }
        })
    }

    /// `set-oidc`는 지금 영역에 준 것만 바꾼다. 비밀은 주지 않으면 빼고(서버가 둔다),
    /// `--clear-client-secret`면 빈 글이다. 다른 종류의 영역은 바꾸지 않는다.
    #[test]
    fn realm_set_oidc_body_changes_only_what_is_given() {
        let RealmCmd::SetOidc(set) = realm_cmd(&["set-oidc", "okta", "--timeout", "3"]).unwrap()
        else {
            unreachable!()
        };
        assert_eq!(
            realm_set_oidc_body(&sample_oidc_realm(), &set, OidcFiles::default()).unwrap(),
            json!({
                "display": "Okta",
                "backend": {
                    "kind": "oidc", "issuer": "https://idp.example.com", "client_id": "oplite",
                    "scopes": ["openid", "profile", "email"], "username_claim": "preferred_username",
                    "groups_claim": "groups", "timeout_secs": 3
                },
                "roles": {
                    "groups": [{ "group": "opl-admins", "role": "admin" }],
                    "default": "viewer"
                }
            })
        );

        let RealmCmd::SetOidc(set) = realm_cmd(&[
            "set-oidc",
            "okta",
            "--issuer",
            "https://other.example.com",
            "--client-id",
            "opl2",
            "--scope",
            "openid",
            "--username-claim",
            "email",
            "--groups-claim",
            "roles",
            "--clear-client-secret",
            "--clear-ca",
            "--clear-groups",
            "--clear-default-role",
            "--display",
            "Other",
        ])
        .unwrap() else {
            unreachable!()
        };
        let mut with_ca = sample_oidc_realm();
        with_ca["backend"]["ca_pem"] = json!("PEM");
        assert_eq!(
            realm_set_oidc_body(&with_ca, &set, OidcFiles::default()).unwrap(),
            json!({
                "display": "Other",
                "backend": {
                    "kind": "oidc", "issuer": "https://other.example.com", "client_id": "opl2",
                    "client_secret": "", "scopes": ["openid"], "username_claim": "email",
                    "groups_claim": "roles", "timeout_secs": 10
                },
                "roles": { "groups": [] }
            })
        );

        // 새 비밀·CA와 그룹 표
        let RealmCmd::SetOidc(set) = realm_cmd(&[
            "set-oidc",
            "okta",
            "--group",
            "opl-ops=operator",
            "--default-role",
            "admin",
        ])
        .unwrap() else {
            unreachable!()
        };
        let files = OidcFiles {
            client_secret: Some("new-secret".into()),
            ca_pem: Some("PEM".into()),
        };
        let body = realm_set_oidc_body(&sample_oidc_realm(), &set, files).unwrap();
        assert_eq!(body["backend"]["client_secret"], "new-secret");
        assert_eq!(body["backend"]["ca_pem"], "PEM");
        assert_eq!(
            body["roles"],
            json!({
                "groups": [{ "group": "opl-ops", "role": "operator" }],
                "default": "admin"
            })
        );

        // 종류가 다른 영역
        let e = realm_set_oidc_body(&sample_realm(), &set, OidcFiles::default()).unwrap_err();
        assert_eq!(
            e.to_string(),
            "realm okta is not an OIDC realm (its kind is ldap)"
        );
        let RealmCmd::SetLdap(set) = realm_cmd(&["set-ldap", "corp"]).unwrap() else {
            unreachable!()
        };
        let e = realm_set_body(&sample_oidc_realm(), &set, LdapFiles::default()).unwrap_err();
        assert_eq!(
            e.to_string(),
            "realm corp is not an LDAP realm (its kind is oidc)"
        );
    }

    #[test]
    fn realm_show_lines_for_oidc() {
        assert_eq!(
            realm_lines(&sample_oidc_realm()).join("\n"),
            "name: okta\n\
             display: Okta\n\
             kind: oidc\n\
             issuer: https://idp.example.com\n\
             client id: oplite\n\
             client secret: set\n\
             scopes: openid profile email\n\
             username claim: preferred_username\n\
             groups claim: groups\n\
             ca: system roots\n\
             timeout: 10s\n\
             callback path: /api/v1/auth/oidc/callback\n\
             groups:\n  opl-admins = admin\n\
             default role: viewer"
        );
        let mut public = sample_oidc_realm();
        public["backend"]["has_client_secret"] = json!(false);
        public["backend"]["ca_pem"] = json!("PEM");
        let lines = realm_lines(&public);
        for line in ["client secret: none", "ca: custom (PEM)"] {
            assert!(lines.contains(&line.to_string()), "{line}: {lines:?}");
        }
    }

    /// OIDC 영역 명령이 부르는 API: 목록의 URL 칸은 issuer, 파일의 비밀·CA는 본문에,
    /// `set-oidc`는 읽은 revision을 If-Match로, `test`는 영역 종류를 읽고 입력 없이 단계 표만 보인다
    /// (`--user`를 줘도 비밀번호를 묻지 않고 DN·그룹·역할 줄이 없다).
    #[tokio::test]
    async fn realm_oidc_commands_call_the_api() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/realms" => json!({ "revision": 7, "items": [sample_oidc_realm()] }),
            "/api/v1/realms/okta/actions/test" => json!({
                "steps": [
                    { "name": "discovery", "ok": true, "message": "read https://idp.example.com/.well-known/openid-configuration" },
                    { "name": "jwks", "ok": true, "message": "2 signing keys (RS256 1, ES256 1)" }
                ],
                "dn": null, "groups": [], "role": null
            }),
            "/api/v1/realms/broken/actions/test" => json!({
                "steps": [{ "name": "discovery", "ok": false, "message": "issuer differs" }],
                "dn": null, "groups": [], "role": null
            }),
            _ => sample_oidc_realm(),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret");
        std::fs::write(&secret, "s3cret\n").unwrap();
        let ca = dir.path().join("ca.pem");
        std::fs::write(&ca, "-----BEGIN CERTIFICATE-----\nX\n").unwrap();
        let (secret, ca) = (secret.to_str().unwrap(), ca.to_str().unwrap());

        let mut out = Vec::new();
        for args in [
            &["list"][..],
            &[
                "add-oidc",
                "okta",
                "--issuer",
                "https://idp.example.com",
                "--client-id",
                "oplite",
                "--client-secret-file",
                secret,
                "--ca-file",
                ca,
            ][..],
            &["set-oidc", "okta", "--client-secret-file", secret][..],
            &["test", "okta", "--user", "alice"][..],
        ] {
            realm(&client, realm_cmd(args).unwrap(), false, &mut out)
                .await
                .unwrap();
        }
        let e = realm(
            &client,
            realm_cmd(&["test", "broken"]).unwrap(),
            false,
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(e.to_string(), "realm broken: the discovery step failed");

        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().map(|r| r.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "GET /api/v1/realms HTTP/1.1",
                "POST /api/v1/realms HTTP/1.1",
                "GET /api/v1/realms/okta HTTP/1.1",
                "PUT /api/v1/realms/okta HTTP/1.1",
                "GET /api/v1/realms/okta HTTP/1.1",
                "POST /api/v1/realms/okta/actions/test HTTP/1.1",
                "GET /api/v1/realms/broken HTTP/1.1",
                "POST /api/v1/realms/broken/actions/test HTTP/1.1",
            ]
        );
        assert_eq!(seen[1].body["backend"]["kind"], "oidc");
        assert_eq!(seen[1].body["backend"]["client_secret"], "s3cret");
        assert_eq!(
            seen[1].body["backend"]["ca_pem"],
            "-----BEGIN CERTIFICATE-----\nX\n"
        );
        assert_eq!(seen[3].if_match.as_deref(), Some("9"));
        assert_eq!(seen[3].body["backend"]["client_secret"], "s3cret");
        assert!(seen[3].body["backend"].get("has_client_secret").is_none());
        assert_eq!(seen[5].body, json!({}));
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME  DISPLAY  KIND  URL\n\
             okta  Okta     oidc  https://idp.example.com\n\
             realm okta created\n\
             realm okta updated\n\
             STEP       RESULT  MESSAGE\n\
             discovery  ok      read https://idp.example.com/.well-known/openid-configuration\n\
             jwks       ok      2 signing keys (RS256 1, ES256 1)\n"
        );
    }

    /// `login --realm <OIDC 영역>`은 비밀번호를 묻기 전에 웹 UI로 보낸다.
    #[tokio::test]
    async fn login_refuses_an_oidc_realm() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/auth/realms" => json!([
                { "name": "local", "display": null, "kind": "local" },
                { "name": "corp", "display": null, "kind": "ldap" },
                { "name": "okta", "display": "Okta", "kind": "oidc" }
            ]),
            _ => json!({}),
        })
        .await;
        // 비밀번호 파일이 없으므로 묻는다면 터미널이 없어 다른 오류가 난다.
        let Cmd::Login(args) = Cli::try_parse_from(["oplctl", "login", "--realm", "okta"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        let e = login(
            &base,
            &args,
            None,
            &mut |_: &str| -> anyhow::Result<String> { panic!("asked") },
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(
            e.to_string(),
            "sign in to okta in the web UI, create an API token there and run `orbivisorctl login --token-file`"
        );
        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().map(|r| r.line.as_str()).collect();
        assert_eq!(lines, ["GET /api/v1/auth/realms HTTP/1.1"]);
    }

    /// `login --token-file`은 비밀번호 로그인 인자와 함께 줄 수 없다.
    #[test]
    fn token_file_login_conflicts_with_password_login() {
        let parse = |extra: &[&str]| {
            let mut args = vec!["oplctl", "login", "--token-file", "t"];
            args.extend_from_slice(extra);
            Cli::try_parse_from(args).map(|_| ())
        };
        assert!(parse(&[]).is_ok());
        assert!(parse(&["--ca-fingerprint", "sha256:ab"]).is_ok());
        for extra in [
            &["--user", "bob"][..],
            &["--realm", "okta"][..],
            &["--password-file", "pw"][..],
        ] {
            let e = parse(extra).unwrap_err();
            assert_eq!(
                e.kind(),
                clap::error::ErrorKind::ArgumentConflict,
                "{extra:?}"
            );
        }
    }

    /// `login --system-ca`: 클러스터 CA를 받지 않고(핀 없음, OS 신뢰 저장소) 그 방식을 저장한다. 같은
    /// 서버에 다시 로그인하면 그대로, `--ca-fingerprint`나 다른 서버면 클러스터 CA로 돌아간다.
    #[tokio::test]
    async fn system_ca_login_is_remembered() {
        let login_args = |extra: &[&str]| {
            let mut args = vec!["oplctl", "login"];
            args.extend_from_slice(extra);
            match Cli::try_parse_from(args).unwrap().cmd {
                Cmd::Login(a) => a,
                _ => unreachable!(),
            }
        };
        assert!(login_system_ca(&login_args(&["--system-ca"]), false));
        assert!(login_system_ca(&login_args(&[]), true));
        assert!(!login_system_ca(&login_args(&[]), false));
        assert!(!login_system_ca(
            &login_args(&["--ca-fingerprint", "sha256:ab"]),
            true
        ));
        let both = ["oplctl", "login", "--system-ca", "--ca-fingerprint", "x"];
        assert_eq!(
            Cli::try_parse_from(both).map(|_| ()).unwrap_err().kind(),
            clap::error::ErrorKind::ArgumentConflict
        );

        let reply = |path: &str| match path {
            "/api/v1/auth/whoami" => (200, json!({ "name": "admin", "role": "admin" })),
            _ => (200, json!({ "revision": 1, "items": [] })),
        };
        let (client, _) = fake_api_status(reply).await;
        let (other, _) = fake_api_status(reply).await;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("oplctl.json");
        let file = dir.path().join("token");
        std::fs::write(&file, "opl_x_y\n").unwrap();
        let login_to = async |server: &str, extra: &[&str]| {
            let mut args = vec![
                "oplctl",
                "--config",
                config.to_str().unwrap(),
                "--server",
                server,
                "login",
                "--token-file",
                file.to_str().unwrap(),
            ];
            args.extend_from_slice(extra);
            run(args, &mut Vec::new()).await.unwrap();
            CliConfig::load(&config).unwrap()
        };
        let saved = login_to(&client.base, &["--system-ca"]).await;
        assert!(saved.system_ca);
        assert_eq!(saved.ca_pem, None);
        assert!(login_to(&client.base, &[]).await.system_ca);
        assert!(!login_to(&other.base, &[]).await.system_ca);
    }

    /// `login --token-file`: 토큰으로 whoami를 불러 확인하고 저장한다. 같은 토큰을 다시 넣으면 지우지 않고,
    /// 이전 토큰은 login이 만든 것(`oplctl-…`)만 지운다. 받지 않는 토큰은 저장하지 않는다.
    #[tokio::test]
    async fn token_file_login_checks_and_saves_the_token() {
        let ids = [
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
        ];
        let tokens = ids.map(|id| format!("opl_{}_secret", id.simple()));
        let listed = json!({ "revision": 1, "items": [
            { "id": ids[0], "name": "laptop", "revision": 1, "user": ids[2] },
            { "id": ids[1], "name": "oplctl-1a2b3c4d", "revision": 1, "user": ids[2] },
        ]});
        let (client, seen) = fake_api_status(move |path| match path {
            "/api/v1/auth/whoami" => (
                200,
                json!({ "name": "alice@corp.com@okta", "role": "admin" }),
            ),
            "/api/v1/tokens" => (200, listed.clone()),
            _ => (200, json!({})),
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("oplctl.json");
        let file = dir.path().join("token");
        let login_with = async |token: &str| {
            std::fs::write(&file, format!("{token}\n")).unwrap();
            let mut out = Vec::new();
            let args = [
                "oplctl",
                "--config",
                config.to_str().unwrap(),
                "--server",
                client.base.as_str(),
                "login",
                "--token-file",
                file.to_str().unwrap(),
            ];
            run(args, &mut out)
                .await
                .map(|()| String::from_utf8(out).unwrap())
        };
        let saved = || CliConfig::load(&config).unwrap().token;
        let lines = || std::mem::take(&mut *seen.lock().unwrap());

        // 웹 UI에서 만든 토큰(laptop)
        assert_eq!(
            login_with(&tokens[0]).await.unwrap(),
            format!("logged in to {} as alice@corp.com@okta\n", client.base)
        );
        assert_eq!(saved().as_deref(), Some(tokens[0].as_str()));
        assert_eq!(lines(), ["GET /api/v1/auth/whoami HTTP/1.1"]);
        // 같은 토큰을 다시 넣어도 지우지 않는다.
        login_with(&tokens[0]).await.unwrap();
        assert_eq!(lines(), ["GET /api/v1/auth/whoami HTTP/1.1"]);
        // 다른 토큰: 이전 토큰(laptop)은 login이 만든 것이 아니므로 두다.
        login_with(&tokens[1]).await.unwrap();
        assert_eq!(
            lines(),
            [
                "GET /api/v1/auth/whoami HTTP/1.1",
                "GET /api/v1/tokens HTTP/1.1"
            ]
        );
        // 이전 토큰(oplctl-…)은 지운다.
        login_with(&tokens[2]).await.unwrap();
        assert_eq!(
            lines(),
            [
                "GET /api/v1/auth/whoami HTTP/1.1".to_string(),
                "GET /api/v1/tokens HTTP/1.1".to_string(),
                format!("DELETE /api/v1/tokens/{} HTTP/1.1", ids[1]),
            ]
        );
        assert_eq!(saved().as_deref(), Some(tokens[2].as_str()));
    }

    /// 서버가 받지 않는 토큰(401)은 저장하지 않는다.
    #[tokio::test]
    async fn token_file_login_does_not_save_a_refused_token() {
        let (client, seen) = fake_api_status(|_| {
            (
                401,
                json!({ "code": "unauthorized", "message": "invalid token" }),
            )
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("oplctl.json");
        let file = dir.path().join("token");
        std::fs::write(&file, "opl_bad_token\n").unwrap();
        let args = [
            "oplctl",
            "--config",
            config.to_str().unwrap(),
            "--server",
            client.base.as_str(),
            "login",
            "--token-file",
            file.to_str().unwrap(),
        ];
        let e = run(args, &mut Vec::new()).await.unwrap_err();
        assert_eq!(e.to_string(), "the API token was not accepted");
        assert!(!config.exists());
        assert_eq!(*seen.lock().unwrap(), ["GET /api/v1/auth/whoami HTTP/1.1"]);
    }

    /// 시험 서버 쪽에서 경로 조각의 퍼센트 인코딩을 푼다.
    fn percent_decode(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    /// `vm stop --force`는 동작 뒤의 쿼리를 그대로 보낸다(VM 이름만 인코딩).
    #[tokio::test]
    async fn vm_stop_force_keeps_the_query() {
        let (client, seen) =
            fake_api(|_| json!({ "id": "t1", "status": { "state": "succeeded" } })).await;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("oplctl.json");
        let mut out = Vec::new();
        let args = [
            "oplctl",
            "--config",
            config.to_str().unwrap(),
            "--server",
            client.base.as_str(),
            "vm",
            "stop",
            "web 1",
            "--force",
        ];
        run(args, &mut out).await.unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "vm web 1: stop done\n");
        let lines = seen.lock().unwrap().clone();
        assert_eq!(
            lines[0],
            "POST /api/v1/vms/web%201/actions/stop?mode=force HTTP/1.1"
        );
    }

    /// 이름을 경로에 넣을 때 퍼센트 인코딩해, `+`·`@`가 든 OIDC 사용자 이름도 서버에서 같은 이름으로 풀린다.
    #[tokio::test]
    async fn user_delete_encodes_the_name_in_the_path() {
        let (client, seen) = fake_api(|_| json!({})).await;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("oplctl.json");
        let name = "alice+ops@corp.com@okta";
        let mut out = Vec::new();
        let args = [
            "oplctl",
            "--config",
            config.to_str().unwrap(),
            "--server",
            client.base.as_str(),
            "user",
            "delete",
            name,
        ];
        run(args, &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("user {name} deleted\n")
        );
        let lines = seen.lock().unwrap().clone();
        assert_eq!(
            lines,
            ["DELETE /api/v1/users/alice%2Bops%40corp.com%40okta HTTP/1.1"]
        );
        let path = lines[0].split(' ').nth(1).unwrap();
        assert_eq!(
            percent_decode(path.strip_prefix("/api/v1/users/").unwrap()),
            name
        );
    }

    /// `logout`은 login이 만든 토큰(`oplctl-…`)만 서버에서 지운다. 웹 UI에서 만든 토큰은 로컬 설정에서만
    /// 지우고 서버에서는 그대로라고 알린다.
    #[tokio::test]
    async fn logout_deletes_only_tokens_made_by_login() {
        let ids = [uuid::Uuid::now_v7(), uuid::Uuid::now_v7()];
        let tokens = ids.map(|id| format!("opl_{}_secret", id.simple()));
        let listed = json!({ "revision": 1, "items": [
            { "id": ids[0], "name": "laptop", "revision": 1, "user": ids[1] },
            { "id": ids[1], "name": "oplctl-1a2b3c4d", "revision": 1, "user": ids[1] },
        ]});
        let (client, seen) = fake_api_status(move |path| match path {
            "/api/v1/tokens" => (200, listed.clone()),
            _ => (200, json!({})),
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("oplctl.json");
        let logout_with = async |token: &str| {
            CliConfig {
                server: Some(client.base.clone()),
                token: Some(token.into()),
                ca_pem: None,
                system_ca: false,
            }
            .save(&config)
            .unwrap();
            let mut out = Vec::new();
            let args = ["oplctl", "--config", config.to_str().unwrap(), "logout"];
            run(args, &mut out).await.unwrap();
            assert_eq!(CliConfig::load(&config).unwrap().token, None);
            String::from_utf8(out).unwrap()
        };
        let lines = || std::mem::take(&mut *seen.lock().unwrap());

        // 웹 UI에서 만든 토큰(laptop)은 서버에서 지우지 않는다.
        assert_eq!(
            logout_with(&tokens[0]).await,
            "logged out\nthe token stays valid on the server; delete it in the web UI\n"
        );
        assert_eq!(lines(), ["GET /api/v1/tokens HTTP/1.1"]);
        // login이 만든 토큰은 지운다.
        assert_eq!(logout_with(&tokens[1]).await, "logged out\n");
        assert_eq!(
            lines(),
            [
                "GET /api/v1/tokens HTTP/1.1".to_string(),
                format!("DELETE /api/v1/tokens/{} HTTP/1.1", ids[1]),
            ]
        );
    }

    /// 하위 명령의 인자가 전역 인자(`-o` 등)와 이름이 같으면 clap이 실행 중에 멈춘다. `debug_assert`는 이것을 잡지 않는다.
    #[test]
    fn no_command_reuses_the_name_of_a_global_option() {
        use clap::CommandFactory;
        fn walk(c: &clap::Command, path: &str, bad: &mut Vec<String>) {
            for s in c.get_subcommands() {
                let path = format!("{path} {}", s.get_name());
                for a in s.get_arguments() {
                    if ["config", "server", "output"].contains(&a.get_id().as_str()) {
                        bad.push(format!("{path} --{}", a.get_id()));
                    }
                }
                walk(s, &path, bad);
            }
        }
        let mut bad = Vec::new();
        walk(&Cli::command(), "orbivisorctl", &mut bad);
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    fn remote_cmd(args: &[&str]) -> Result<RemoteCmd, clap::Error> {
        let mut all = vec!["oplctl", "remote"];
        all.extend_from_slice(args);
        match Cli::try_parse_from(all)?.cmd {
            Cmd::Remote { cmd } => Ok(cmd),
            _ => unreachable!(),
        }
    }

    /// `remote add`는 주소와 토큰 파일이 필요하다. `remote vm`의 stop은 로컬 `vm stop`처럼 ACPI이고
    /// `--force`면 곧바로 끈다.
    #[test]
    fn parses_remote_commands() {
        let RemoteCmd::Add(add) = remote_cmd(&[
            "add",
            "dr",
            "--url",
            "https://10.0.0.5:8443",
            "--token-file",
            "-",
            "--yes",
        ])
        .unwrap() else {
            panic!("not add");
        };
        assert_eq!(add.url, "https://10.0.0.5:8443");
        assert_eq!(add.token_file, PathBuf::from("-"));
        assert!(add.yes && add.ca_fingerprint.is_none());
        assert!(remote_cmd(&["add", "dr", "--url", "https://h"]).is_err());
        assert!(remote_cmd(&["add", "dr", "--token-file", "t"]).is_err());
        assert!(remote_cmd(&["vm", "dr", "reboot", "web"]).is_err());
        assert!(remote_cmd(&["vm", "dr", "shutdown", "web"]).is_err());
        let actions: Vec<_> = [
            &["start"][..],
            &["stop"][..],
            &["stop", "--force"][..],
            &["start", "--force"][..],
        ]
        .iter()
        .map(|a| {
            let mut args = vec!["vm", "dr"];
            args.extend_from_slice(&a[..1]);
            args.push("web");
            args.extend_from_slice(&a[1..]);
            match remote_cmd(&args).unwrap() {
                RemoteCmd::Vm { action, force, .. } => {
                    remote_vm_action(action, force).map_err(|e| e.to_string())
                }
                _ => unreachable!(),
            }
        })
        .collect();
        assert_eq!(
            actions,
            [
                Ok(("start", "start")),
                Ok(("stop", "stop")),
                Ok(("stop?mode=force", "force stop")),
                Err("--force is only for stop".to_string()),
            ]
        );
    }

    /// 토큰을 표준 입력으로 받으면 지문 확인을 물을 수 없으므로 `--ca-fingerprint`나 `--yes`가 없으면 곧바로
    /// 실패한다(표준 입력을 읽거나 원격에 연결하지 않고).
    #[tokio::test]
    async fn remote_add_from_stdin_needs_a_fingerprint_or_yes() {
        let client = Client::new("http://127.0.0.1:1", None, None).unwrap();
        let args = [
            "add",
            "dr",
            "--url",
            "https://10.0.0.5:8443",
            "--token-file",
            "-",
        ];
        let err = remote(&client, remote_cmd(&args).unwrap(), false, &mut Vec::new())
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "reading the token from stdin needs --ca-fingerprint or --yes"
        );
    }

    /// 원격이 저장한 토큰을 거절하면 중계가 502 `remote_unauthorized`를 주므로 그 메시지를 보이고, 이
    /// 클러스터에 다시 로그인하라고 하지 않는다.
    #[tokio::test]
    async fn a_refused_remote_token_is_not_a_login_problem() {
        let message = "the remote cluster refused the stored token; update it with `orbivisorctl remote set --token-file`";
        let (client, _) = fake_api_status(move |_| {
            (
                502,
                json!({ "code": "remote_unauthorized", "message": message }),
            )
        })
        .await;
        let err = remote(
            &client,
            remote_cmd(&["vms", "dr"]).unwrap(),
            false,
            &mut Vec::new(),
        )
        .await
        .unwrap_err()
        .to_string();
        assert_eq!(err, format!("{message} (remote_unauthorized)"));
        assert!(!err.contains("orbivisorctl login"), "{err}");
    }

    /// 받은 CA 지문은 보이고, `--yes`가 아니면 터미널에서 묻는다. 터미널이 아니면 지문을 달라고 한다.
    #[test]
    fn remote_fingerprint_needs_a_confirmation() {
        let fp = "sha256:ab";
        let confirm = |yes: bool, terminal: bool, answer: &str| {
            let mut out = Vec::new();
            let r = confirm_fingerprint(fp, yes, terminal, &mut answer.as_bytes(), &mut out);
            (
                r.map_err(|e| e.to_string()),
                String::from_utf8(out).unwrap(),
            )
        };
        let shown = "the remote cluster CA fingerprint is sha256:ab\n";
        assert_eq!(confirm(true, false, ""), (Ok(()), shown.to_string()));
        let (r, out) = confirm(false, false, "y\n");
        assert_eq!(out, shown);
        assert!(
            r.unwrap_err()
                .contains("run again with --ca-fingerprint sha256:ab"),
            "not a terminal"
        );
        let prompt = format!("{shown}Is this the CA of the remote cluster? [y/N] ");
        assert_eq!(confirm(false, true, "Yes\n"), (Ok(()), prompt.clone()));
        assert_eq!(
            confirm(false, true, "\n"),
            (Err("cancelled".to_string()), prompt)
        );
    }

    fn sample_remote() -> Value {
        json!({
            "id": "0190b9d4-0000-7000-8000-000000000001",
            "name": "dr",
            "revision": 9,
            "url": "https://10.0.0.5:8443",
            "ca_fingerprint": "sha256:aa",
            "token_id": "0190b9d4-0000-7000-8000-000000000002",
            "status": {
                "reachable": true,
                "checked_at": 1_793_000_000,
                "error": null,
                "cluster_name": "dr-site",
                "version": "0.37.0",
                "nodes": { "total": 3, "online": 2 },
                "vms": { "total": 5, "running": 4 },
                "cpus": 48,
                "memory_gib": 192
            }
        })
    }

    /// 목록의 노드·VM 칸은 `online/total`·`running/total`이고, 닿지 않는 원격은 이유를 보인다.
    #[test]
    fn remote_rows_and_lines() {
        assert_eq!(
            remote_row(&sample_remote()),
            ["dr", "dr-site", "0.37.0", "2/3", "4/5", "reachable"]
        );
        let down = json!({
            "name": "old",
            "status": { "reachable": false, "error": "connection refused" }
        });
        assert_eq!(
            remote_row(&down),
            ["old", "-", "-", "-", "-", "unreachable: connection refused"]
        );
        let lines = remote_lines(&sample_remote());
        for line in [
            "url: https://10.0.0.5:8443",
            "ca fingerprint: sha256:aa",
            "token id: 0190b9d4-0000-7000-8000-000000000002",
            "status: reachable",
            "nodes online: 2/3",
            "vms running: 4/5",
            "cpus: 48",
            "memory: 192 GiB",
        ] {
            assert!(lines.contains(&line.to_string()), "{line}: {lines:?}");
        }
        assert!(
            remote_lines(&down).contains(&"changed at: never".to_string()),
            "{:?}",
            remote_lines(&down)
        );
    }

    /// 원격 명령이 부르는 API: `add`는 토큰 파일과 준 지문을, `set`은 읽은 revision을 If-Match로 하고
    /// 토큰을 주지 않으면 빼서 보낸다. `vms`·`vm`은 중계 경로로 원격 API를 부른다.
    #[tokio::test]
    async fn remote_commands_call_the_api() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/remotes/dr/api/vms" => json!({
                "revision": 3,
                "items": [{
                    "name": "web",
                    "spec": { "power": "running", "ha": false },
                    "status": { "phase": "running", "node": "n1", "pid": 42 }
                }]
            }),
            "/api/v1/remotes/dr/api/vms/web/actions/stop?mode=force" => {
                json!({ "id": "t1", "status": { "state": "pending" } })
            }
            _ => sample_remote(),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let token = dir.path().join("token");
        let secret = format!("opl_{}_s3cret", uuid::Uuid::now_v7().simple());
        std::fs::write(&token, format!("{secret}\n")).unwrap();
        let token = token.to_str().unwrap();

        let mut out = Vec::new();
        for args in [
            &[
                "add",
                "dr",
                "--url",
                "https://10.0.0.5:8443",
                "--ca-fingerprint",
                "sha256:aa",
                "--token-file",
                token,
            ][..],
            &["set", "dr", "--url", "https://10.0.0.6:8443"][..],
            &["set", "dr", "--token-file", token][..],
            &["remove", "dr"][..],
            &["vms", "dr"][..],
            &["vm", "dr", "stop", "web", "--force"][..],
        ] {
            remote(&client, remote_cmd(args).unwrap(), false, &mut out)
                .await
                .unwrap();
        }

        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().map(|r| r.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "POST /api/v1/remotes HTTP/1.1",
                "GET /api/v1/remotes/dr HTTP/1.1",
                "PUT /api/v1/remotes/dr HTTP/1.1",
                "GET /api/v1/remotes/dr HTTP/1.1",
                "PUT /api/v1/remotes/dr HTTP/1.1",
                "DELETE /api/v1/remotes/dr HTTP/1.1",
                "GET /api/v1/remotes/dr/api/vms HTTP/1.1",
                "POST /api/v1/remotes/dr/api/vms/web/actions/stop?mode=force HTTP/1.1",
            ]
        );
        assert_eq!(
            seen[0].body,
            json!({
                "name": "dr",
                "url": "https://10.0.0.5:8443",
                "ca_fingerprint": "sha256:aa",
                "token": secret,
            })
        );
        assert_eq!(seen[2].if_match.as_deref(), Some("9"));
        assert_eq!(
            seen[2].body,
            json!({ "url": "https://10.0.0.6:8443", "ca_fingerprint": "sha256:aa" })
        );
        assert_eq!(
            seen[4].body,
            json!({
                "url": "https://10.0.0.5:8443",
                "ca_fingerprint": "sha256:aa",
                "token": secret,
            })
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "remote dr added (reachable)\n\
             remote dr updated\n\
             remote dr updated\n\
             remote dr removed\n\
             NAME  POWER    PHASE    NODE  HA     PID  ERROR\n\
             web   running  running  n1    false  42   -\n\
             vm web on remote dr: force stop requested (task t1)\n"
        );
    }

    /// `remote list`는 원격마다 한 줄(신선함은 허브의 `GET /fleet`에서), `show`·`refresh`는 `키: 값` 줄이다.
    #[tokio::test]
    async fn remote_list_and_refresh() {
        let (base, seen) = fake_api_bodies(|path| match path {
            "/api/v1/remotes" => json!({ "revision": 9, "items": [sample_remote()] }),
            "/api/v1/fleet" => json!({ "clusters": [
                { "name": "hub", "state": "fresh" },
                { "name": "dr-site", "remote": "dr", "state": "stale" }
            ] }),
            _ => sample_remote(),
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let mut out = Vec::new();
        remote(&client, remote_cmd(&["list"]).unwrap(), false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME  CLUSTER  VERSION  NODES  VMS  STATUS     FRESHNESS\n\
             dr    dr-site  0.37.0   2/3    4/5  reachable  stale\n"
        );
        let mut out = Vec::new();
        remote(
            &client,
            remote_cmd(&["refresh", "dr"]).unwrap(),
            false,
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            remote_lines(&sample_remote()).join("\n") + "\n"
        );
        let lines: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.line.clone())
            .collect();
        assert_eq!(
            lines,
            [
                "GET /api/v1/remotes HTTP/1.1",
                "GET /api/v1/fleet HTTP/1.1",
                "POST /api/v1/remotes/dr/actions/refresh HTTP/1.1",
            ]
        );
    }

    /// `--node NAME[:PRIORITY]`는 우선순위가 없으면 0이다.
    #[test]
    fn group_nodes_take_an_optional_priority() {
        assert_eq!(
            parse_group_node("n1").unwrap(),
            json!({ "node": "n1", "priority": 0 })
        );
        assert_eq!(
            parse_group_node("n2:500").unwrap(),
            json!({ "node": "n2", "priority": 500 })
        );
        for bad in ["n1:x", "n1:-1", ":5", ""] {
            assert!(parse_group_node(bad).is_err(), "{bad}");
        }
        // 만들 때 노드가 하나는 있어야 하고, 고칠 때는 바꿀 값이 있어야 한다.
        assert!(Cli::try_parse_from(["oplctl", "ha-group", "create", "g"]).is_err());
        assert!(Cli::try_parse_from(["oplctl", "ha-group", "set", "g"]).is_err());
    }

    /// `ha-group create`는 그대로 보내고, `set`은 읽은 그룹에서 준 값만 바꿔 읽은 revision으로 PUT한다.
    #[tokio::test]
    async fn ha_group_create_and_set_send_the_spec() {
        let (base, seen) = fake_api_bodies(|_| {
            json!({
                "name": "rack-a",
                "revision": 4,
                "labels": { "team": "a" },
                "spec": { "nodes": [{ "node": "n1", "priority": 0 }], "restricted": false, "nofailback": true },
                "status": {}
            })
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        let run = |argv: &'static [&'static str]| {
            let client = &client;
            async move {
                let Cmd::HaGroup { cmd } = Cli::try_parse_from(argv).unwrap().cmd else {
                    unreachable!()
                };
                let mut out = Vec::new();
                ha_group(client, cmd, false, &mut out).await.unwrap();
                String::from_utf8(out).unwrap()
            }
        };
        assert_eq!(
            run(&[
                "oplctl",
                "ha-group",
                "create",
                "rack-a",
                "--node",
                "n1:2",
                "--node",
                "n2",
                "--restricted",
            ])
            .await,
            "HA group rack-a created\n"
        );
        assert_eq!(
            run(&[
                "oplctl",
                "ha-group",
                "set",
                "rack-a",
                "--restricted",
                "true"
            ])
            .await,
            "HA group rack-a updated\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].line, "POST /api/v1/ha-groups HTTP/1.1");
        assert_eq!(
            seen[0].body,
            json!({
                "name": "rack-a",
                "spec": {
                    "nodes": [{ "node": "n1", "priority": 2 }, { "node": "n2", "priority": 0 }],
                    "restricted": true,
                    "nofailback": false
                }
            })
        );
        assert_eq!(seen[1].line, "GET /api/v1/ha-groups/rack-a HTTP/1.1");
        assert_eq!(seen[2].line, "PUT /api/v1/ha-groups/rack-a HTTP/1.1");
        assert_eq!(seen[2].if_match.as_deref(), Some("4"));
        assert_eq!(
            seen[2].body,
            json!({
                "labels": { "team": "a" },
                "spec": { "nodes": [{ "node": "n1", "priority": 0 }], "restricted": true, "nofailback": true }
            })
        );
    }

    #[test]
    fn ha_group_set_replaces_the_node_list() {
        let current =
            json!({ "spec": { "nodes": [{ "node": "n1", "priority": 1 }], "restricted": true } });
        let Cmd::HaGroup {
            cmd: HaGroupCmd::Set(args),
        } = Cli::try_parse_from(["oplctl", "ha-group", "set", "g", "--node", "n2:3"])
            .unwrap()
            .cmd
        else {
            unreachable!()
        };
        assert_eq!(
            ha_group_set_spec(&args, &current),
            json!({ "nodes": [{ "node": "n2", "priority": 3 }], "restricted": true })
        );
        assert_eq!(
            ha_group_row(&json!({
                "name": "g",
                "spec": { "nodes": [{ "node": "n1", "priority": 5 }, { "node": "n2", "priority": 0 }], "restricted": true, "nofailback": false }
            })),
            ["g", "n1:5,n2:0", "true", "false"]
        );
        // 노드 그룹(계획 94): 목록을 비우고 그룹을 둔다, 목록을 주면 그룹을 뺀다
        let set = |argv: &[&str], current: Value| {
            let mut full = vec!["oplctl", "ha-group", "set", "g"];
            full.extend_from_slice(argv);
            let Cmd::HaGroup {
                cmd: HaGroupCmd::Set(args),
            } = Cli::try_parse_from(full).unwrap().cmd
            else {
                unreachable!()
            };
            ha_group_set_spec(&args, &current)
        };
        assert_eq!(
            set(&["--node-group", "gpu"], current.clone()),
            json!({ "nodes": [], "node_group": "gpu", "restricted": true })
        );
        assert_eq!(
            set(
                &["--node", "n1"],
                json!({ "spec": { "nodes": [], "node_group": "gpu" } })
            ),
            json!({ "nodes": [{ "node": "n1", "priority": 0 }] })
        );
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "ha-group",
                "set",
                "g",
                "--node",
                "n1",
                "--node-group",
                "x"
            ])
            .is_err()
        );
        assert!(Cli::try_parse_from(["oplctl", "ha-group", "create", "g"]).is_err());
        assert!(
            Cli::try_parse_from(["oplctl", "ha-group", "create", "g", "--node-group", "gpu"])
                .is_ok()
        );
        assert_eq!(
            ha_group_row(&json!({ "name": "g", "spec": { "nodes": [], "node_group": "gpu" } }))[1],
            "group:gpu"
        );
    }

    #[test]
    fn check_targets_parse() {
        assert_eq!(
            parse_check_target("link", "bond0").unwrap(),
            json!({ "kind": "link", "iface": "bond0" })
        );
        assert_eq!(
            parse_check_target("pool", "nas").unwrap(),
            json!({ "kind": "pool", "name": "nas" })
        );
        assert_eq!(
            parse_check_target("ping", "10.0.0.1,fd00::1@bond1").unwrap(),
            json!({ "kind": "ping", "addresses": ["10.0.0.1", "fd00::1"], "via": "bond1" })
        );
        assert_eq!(
            parse_check_target("ping", "10.0.0.1").unwrap(),
            json!({ "kind": "ping", "addresses": ["10.0.0.1"] })
        );
        assert_eq!(
            parse_node_override("b=ping:10.0.0.1,10.0.0.2@bond1").unwrap(),
            (
                "b".to_string(),
                json!({ "kind": "ping", "addresses": ["10.0.0.1", "10.0.0.2"], "via": "bond1" })
            )
        );
        assert_eq!(
            parse_node_override("a=link:eth1").unwrap(),
            ("a".to_string(), json!({ "kind": "link", "iface": "eth1" }))
        );
        for bad in [
            ("ping", "10.0.0.1@"),
            ("ping", "10.0.0.300"),
            ("ping", "10.0.0.1,,10.0.0.2"),
            ("ping", ""),
            ("link", ""),
            ("pool", ""),
            ("arp", "x"),
        ] {
            assert!(parse_check_target(bad.0, bad.1).is_err(), "{bad:?}");
        }
        for bad in ["b", "b=link", "=link:eth0", "b=disk:sda", "b=ping:host"] {
            assert!(parse_node_override(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_check_target("ping", "nas").unwrap_err(),
            "invalid IP address \"nas\" in \"nas\""
        );
    }

    /// `ha-check create`의 인자를 요청 본문으로
    fn ha_check_create(args: &[&str]) -> Result<Value, clap::Error> {
        let mut argv = vec!["oplctl", "ha-check", "create", "c"];
        argv.extend_from_slice(args);
        Cli::try_parse_from(argv).map(|cli| match cli.cmd {
            Cmd::HaCheck {
                cmd: HaCheckCmd::Create(c),
            } => ha_check_create_body(&c),
            _ => unreachable!(),
        })
    }

    #[test]
    fn ha_check_create_builds_the_spec() {
        assert_eq!(
            ha_check_create(&["--role", "storage", "--pool", "nas"]).unwrap(),
            json!({ "name": "c", "spec": { "role": "storage", "target": { "kind": "pool", "name": "nas" } } })
        );
        assert_eq!(
            ha_check_create(&[
                "--role",
                "vm",
                "--ping",
                "10.0.0.1,10.0.0.2",
                "--via",
                "bond1",
                "--need",
                "2",
                "--on-fail",
                "restart-elsewhere",
                "--grace",
                "30",
                "--node",
                "b=ping:10.1.0.1@bond2",
                "--node",
                "a=ping:10.2.0.1",
                "--disabled",
            ])
            .unwrap(),
            json!({ "name": "c", "spec": {
                "role": "vm",
                "target": { "kind": "ping", "addresses": ["10.0.0.1", "10.0.0.2"], "via": "bond1", "need": 2 },
                "on_fail": "restart_elsewhere",
                "grace_secs": 30,
                "nodes": {
                    "a": { "kind": "ping", "addresses": ["10.2.0.1"] },
                    "b": { "kind": "ping", "addresses": ["10.1.0.1"], "via": "bond2" }
                },
                "enabled": false
            } })
        );
        for bad in [
            &["--role", "vm"][..],
            &["--link", "eth0"],
            &["--role", "vm", "--link", "eth0", "--pool", "nas"],
            &["--role", "vm", "--link", "eth0", "--via", "eth1"],
            &["--role", "vm", "--link", "eth0", "--on-fail", "reboot"],
            &["--role", "vm", "--ping", "a.example"],
            &["--role", "vm", "--link", "eth0", "--node", "b"],
        ] {
            assert!(ha_check_create(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn ha_check_set_changes_only_what_is_given() {
        let current = json!({ "spec": {
            "role": "vm",
            "target": { "kind": "link", "iface": "eth0" },
            "grace_secs": 30,
            "nodes": { "b": { "kind": "link", "iface": "eth1" } }
        } });
        let set = |args: &[&str]| {
            let mut argv = vec!["oplctl", "ha-check", "set", "c"];
            argv.extend_from_slice(args);
            let Cmd::HaCheck {
                cmd: HaCheckCmd::Set(args),
            } = Cli::try_parse_from(argv).unwrap().cmd
            else {
                unreachable!()
            };
            ha_check_set_spec(&args, &current)
        };
        assert_eq!(
            set(&["--on-fail", "fence"]),
            json!({
                "role": "vm",
                "target": { "kind": "link", "iface": "eth0" },
                "on_fail": "fence",
                "grace_secs": 30,
                "nodes": { "b": { "kind": "link", "iface": "eth1" } }
            })
        );
        assert_eq!(
            set(&[
                "--ping",
                "10.0.0.1",
                "--node",
                "c=ping:10.0.0.2",
                "--disable"
            ]),
            json!({
                "role": "vm",
                "target": { "kind": "ping", "addresses": ["10.0.0.1"] },
                "grace_secs": 30,
                "nodes": { "c": { "kind": "ping", "addresses": ["10.0.0.2"] } },
                "enabled": false
            })
        );
        assert_eq!(
            set(&[
                "--role",
                "management",
                "--no-node-overrides",
                "--enable",
                "--grace",
                "5"
            ]),
            json!({
                "role": "management",
                "target": { "kind": "link", "iface": "eth0" },
                "grace_secs": 5,
                "enabled": true
            })
        );
        // 바꿀 값이 있어야 하고, 켜기·끄기와 덮기 지우기는 함께 줄 수 없다.
        for bad in [
            &[][..],
            &["--enable", "--disable"],
            &["--node", "b=link:eth2", "--no-node-overrides"],
            &["--grace", "5", "--via", "eth1"],
            &["--link", "eth2", "--need", "1"],
        ] {
            let mut argv = vec!["oplctl", "ha-check", "set", "c"];
            argv.extend_from_slice(bad);
            assert!(Cli::try_parse_from(argv).is_err(), "{bad:?}");
        }
    }

    /// 다중 조건(계획 82): `create --when`(별칭 `add`)·`--observe`, `set --when`은 대상을 바꾸고 `--act`로 관찰을 끝내며,
    /// 목록은 식, `preview`의 본문
    #[test]
    fn ha_check_when_builds_the_tree() {
        let when = "power_off or (link(bond0) and pool(ceph-rbd))";
        let tree = json!({ "kind": "any", "of": [{ "kind": "power_off" }, { "kind": "all", "of": [
            { "kind": "link", "iface": "bond0" }, { "kind": "pool", "name": "ceph-rbd" }] }] });
        let parse = |argv: &[&str]| -> Result<Value, clap::Error> {
            match Cli::try_parse_from(argv)?.cmd {
                Cmd::HaCheck {
                    cmd: HaCheckCmd::Create(c),
                } => Ok(ha_check_create_body(&c)),
                _ => unreachable!(),
            }
        };
        assert_eq!(
            parse(&[
                "oplctl",
                "ha-check",
                "add",
                "rack",
                "--role",
                "node",
                "--on-fail",
                "fence",
                "--grace",
                "30",
                "--observe",
                "--when",
                when,
            ])
            .unwrap(),
            json!({ "name": "rack", "spec": { "role": "node", "when": tree, "on_fail": "fence",
                    "grace_secs": 30, "observe": true } })
        );
        // 대상과 같이 쓰지 못하고, 잘못된 식은 위치와 함께
        for bad in [
            &["--when", "power_off", "--link", "eth0"][..],
            &["--when", "link(bond0) and frob"],
        ] {
            let mut argv = vec!["oplctl", "ha-check", "create", "c", "--role", "node"];
            argv.extend_from_slice(bad);
            assert!(parse(&argv).is_err(), "{bad:?}");
        }
        let e = parse(&[
            "oplctl", "ha-check", "create", "c", "--role", "node", "--when", "hw.cpu",
        ])
        .err()
        .unwrap()
        .to_string();
        assert!(e.contains("at column 4: expected a part"), "{e}");

        let set = |current: &Value, args: &[&str]| {
            let mut argv = vec!["oplctl", "ha-check", "set", "c"];
            argv.extend_from_slice(args);
            let Cmd::HaCheck {
                cmd: HaCheckCmd::Set(args),
            } = Cli::try_parse_from(argv).unwrap().cmd
            else {
                unreachable!()
            };
            ha_check_set_spec(&args, current)
        };
        let single =
            json!({ "spec": { "role": "storage", "target": { "kind": "link", "iface": "eth0" } } });
        let multi = set(&single, &["--role", "node", "--when", when, "--observe"]);
        assert_eq!(
            multi,
            json!({ "role": "node", "when": tree, "observe": true })
        );
        let current = json!({ "spec": multi });
        assert_eq!(
            set(&current, &["--act"]),
            json!({ "role": "node", "when": tree })
        );
        assert_eq!(
            set(&current, &["--link", "eth1"]),
            json!({ "role": "node", "target": { "kind": "link", "iface": "eth1" } })
        );

        let row = ha_check_row(&json!({ "name": "rack", "spec": {
            "role": "node", "when": tree, "on_fail": "fence", "grace_secs": 30, "observe": true } }));
        assert_eq!(
            row,
            [
                "rack",
                "node",
                "when:power_off or (link(bond0) and pool(ceph-rbd))",
                "fence (observe)",
                "30s",
                "-",
                "true"
            ]
        );

        let Cmd::HaCheck {
            cmd: HaCheckCmd::Preview(p),
        } = Cli::try_parse_from([
            "oplctl",
            "ha-check",
            "preview",
            "--when",
            when,
            "--on-fail",
            "fence",
            "--grace",
            "30",
            "--name",
            "rack",
        ])
        .unwrap()
        .cmd
        else {
            unreachable!()
        };
        assert_eq!(
            ha_check_preview_body(&p),
            json!({ "name": "rack", "spec": { "role": "node", "when": tree, "on_fail": "fence", "grace_secs": 30 } })
        );
        assert_eq!(
            ha_preview_row(
                &json!({ "node": "svc01", "truth": "true", "outcome": "respond",
                "branches": ["link(bond0) and pool(ceph-rbd)"],
                "leaves": [{ "truth": "false", "text": "power_off: no (the lease is alive)" },
                           { "truth": "true", "text": "link(bond0): failing" }] })
            ),
            [
                "svc01",
                "true",
                "respond",
                "link(bond0) and pool(ceph-rbd)",
                "power_off: no (the lease is alive); link(bond0): failing"
            ]
        );
    }

    #[test]
    fn ha_check_rows() {
        assert_eq!(
            ha_check_row(&json!({
                "name": "stor",
                "spec": { "role": "storage", "target": { "kind": "pool", "name": "nas" } }
            })),
            [
                "stor",
                "storage",
                "pool:nas",
                "restart_elsewhere",
                "10s",
                "-",
                "true"
            ]
        );
        assert_eq!(
            ha_check_row(&json!({
                "name": "vmnet",
                "spec": {
                    "role": "vm",
                    "target": { "kind": "ping", "addresses": ["10.0.0.1", "10.0.0.2"], "via": "bond1", "need": 2 },
                    "on_fail": "fence",
                    "grace_secs": 30,
                    "nodes": { "a": { "kind": "ping", "addresses": ["10.1.0.1"] }, "b": { "kind": "ping", "addresses": ["10.2.0.1"] } },
                    "enabled": false
                }
            })),
            [
                "vmnet",
                "vm",
                "ping:10.0.0.1,10.0.0.2@bond1 need=2",
                "fence",
                "30s",
                "a,b",
                "false"
            ]
        );
        assert_eq!(
            ha_check_row(&json!({
                "name": "mgmt",
                "spec": { "role": "management", "target": { "kind": "link", "iface": "eth0" } }
            }))[2..4],
            ["link:eth0", "warn"]
        );
    }

    /// `ha-check set`은 읽은 검사에서 준 값만 바꿔 읽은 revision으로 PUT한다.
    #[tokio::test]
    async fn ha_check_create_and_set_send_the_spec() {
        let (base, seen) = fake_api_bodies(|_| {
            json!({
                "name": "vmnet",
                "revision": 7,
                "spec": { "role": "vm", "target": { "kind": "link", "iface": "eth0" } },
                "status": {}
            })
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        for (argv, said) in [
            (
                &[
                    "oplctl", "ha-check", "create", "vmnet", "--role", "vm", "--link", "eth0",
                ][..],
                "HA check vmnet created\n",
            ),
            (
                &["oplctl", "ha-check", "set", "vmnet", "--grace", "20"],
                "HA check vmnet updated\n",
            ),
            (
                &["oplctl", "ha-check", "delete", "vmnet"],
                "HA check vmnet deleted\n",
            ),
        ] {
            let Cmd::HaCheck { cmd } = Cli::try_parse_from(argv).unwrap().cmd else {
                unreachable!()
            };
            let mut out = Vec::new();
            ha_check(&client, cmd, false, &mut out).await.unwrap();
            assert_eq!(String::from_utf8(out).unwrap(), said);
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].line, "POST /api/v1/ha-checks HTTP/1.1");
        assert_eq!(
            seen[0].body,
            json!({ "name": "vmnet", "spec": { "role": "vm", "target": { "kind": "link", "iface": "eth0" } } })
        );
        assert_eq!(seen[1].line, "GET /api/v1/ha-checks/vmnet HTTP/1.1");
        assert_eq!(seen[2].line, "PUT /api/v1/ha-checks/vmnet HTTP/1.1");
        assert_eq!(seen[2].if_match.as_deref(), Some("7"));
        assert_eq!(
            seen[2].body,
            json!({
                "labels": {},
                "spec": { "role": "vm", "target": { "kind": "link", "iface": "eth0" }, "grace_secs": 20 }
            })
        );
        assert_eq!(seen[3].line, "DELETE /api/v1/ha-checks/vmnet HTTP/1.1");
    }

    /// `placement-rule create`의 인자를 요청 본문으로
    fn placement_rule_create(args: &[&str]) -> Result<Value, clap::Error> {
        let mut argv = vec!["oplctl", "placement-rule", "create", "r"];
        argv.extend_from_slice(args);
        Cli::try_parse_from(argv).map(|cli| match cli.cmd {
            Cmd::PlacementRule {
                cmd: PlacementRuleCmd::Create(c),
            } => placement_rule_create_body(&c),
            _ => unreachable!(),
        })
    }

    #[test]
    fn placement_rule_create_builds_the_spec() {
        assert_eq!(
            placement_rule_create(&["--kind", "anti-affinity", "--vm", "a", "--vm", "b"]).unwrap(),
            json!({
                "name": "r",
                "spec": { "kind": "anti-affinity", "vms": ["a", "b"], "enabled": true }
            })
        );
        assert_eq!(
            placement_rule_create(&[
                "--kind",
                "soft-node-affinity",
                "--vm-tag",
                "app=db",
                "--node-tag",
                "zone=rack-a",
                "--weight",
                "20",
                "--disabled",
            ])
            .unwrap(),
            json!({
                "name": "r",
                "spec": {
                    "kind": "soft-node-affinity",
                    "vm_tag": "app=db",
                    "node_tag": "zone=rack-a",
                    "weight": 20,
                    "enabled": false
                }
            })
        );
        assert_eq!(
            placement_rule_create(&[
                "--kind",
                "node-affinity",
                "--vm",
                "a",
                "--node",
                "n1",
                "--node",
                "n2",
                "--ha-may-violate",
            ])
            .unwrap()["spec"],
            json!({
                "kind": "node-affinity",
                "vms": ["a"],
                "nodes": ["n1", "n2"],
                "ha_may_violate": true,
                "enabled": true
            })
        );
        // VM 고르기는 둘 중 하나만, 반드시. 노드도 둘 중 하나만. 모르는 종류는 받지 않는다.
        for bad in [
            &["--kind", "affinity"][..],
            &["--kind", "affinity", "--vm", "a", "--vm-tag", "x=y"][..],
            &[
                "--kind",
                "node-affinity",
                "--vm",
                "a",
                "--node",
                "n1",
                "--node-tag",
                "z=a",
            ][..],
            &["--kind", "together", "--vm", "a"][..],
        ] {
            assert!(placement_rule_create(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn placement_rule_set_changes_only_what_is_given() {
        let set = |argv: &[&str], current: Value| {
            let mut full = vec!["oplctl", "placement-rule", "set", "r"];
            full.extend_from_slice(argv);
            let Cmd::PlacementRule {
                cmd: PlacementRuleCmd::Set(args),
            } = Cli::try_parse_from(full).unwrap().cmd
            else {
                unreachable!()
            };
            placement_rule_set_spec(&args, &json!({ "spec": current }))
        };
        assert!(Cli::try_parse_from(["oplctl", "placement-rule", "set", "r"]).is_err());
        let soft = json!({
            "kind": "soft-node-anti-affinity", "vm_tag": "app=db", "nodes": ["n1"],
            "weight": 10, "enabled": true, "ha_may_violate": false
        });
        // 목록을 주면 태그를 빼고, 태그를 주면 목록을 뺀다.
        assert_eq!(
            set(&["--vm", "a", "--node-tag", "zone=b"], soft.clone()),
            json!({
                "kind": "soft-node-anti-affinity", "vms": ["a"], "node_tag": "zone=b",
                "weight": 10, "enabled": true, "ha_may_violate": false
            })
        );
        // hard VM끼리 규칙으로 바꾸면 노드와 weight를 뺀다.
        assert_eq!(
            set(&["--kind", "anti-affinity"], soft.clone()),
            json!({ "kind": "anti-affinity", "vm_tag": "app=db", "enabled": true, "ha_may_violate": false })
        );
        // soft로 바꾸면 ha_may_violate를 뺀다.
        assert_eq!(
            set(&["--kind", "soft-node-affinity", "--weight", "70"], soft),
            json!({
                "kind": "soft-node-affinity", "vm_tag": "app=db", "nodes": ["n1"],
                "weight": 70, "enabled": true
            })
        );
        assert_eq!(
            placement_rule_row(&json!({
                "name": "r",
                "spec": { "kind": "soft-anti-affinity", "vm_tag": "app=web", "nodes": [], "enabled": true }
            })),
            ["r", "soft-anti-affinity", "tag:app=web", "-", "50", "true"]
        );
        assert_eq!(
            placement_rule_row(&json!({
                "name": "r",
                "spec": { "kind": "node-affinity", "vms": ["a", "b"], "nodes": ["n1"], "enabled": false }
            })),
            ["r", "node-affinity", "a,b", "n1", "-", "false"]
        );
        // 노드 그룹(계획 94): 목록·태그를 빼고 그룹을 넣는다, 표에는 `group:`
        assert_eq!(
            set(
                &["--node-group", "gpu"],
                json!({ "kind": "node-affinity", "vms": ["a"], "node_tag": "zone=b", "enabled": true })
            ),
            json!({ "kind": "node-affinity", "vms": ["a"], "node_group": "gpu", "enabled": true })
        );
        assert_eq!(
            set(
                &["--node", "n1"],
                json!({ "kind": "node-affinity", "vms": ["a"], "node_group": "gpu", "enabled": true })
            ),
            json!({ "kind": "node-affinity", "vms": ["a"], "nodes": ["n1"], "enabled": true })
        );
        assert!(
            Cli::try_parse_from([
                "oplctl",
                "placement-rule",
                "set",
                "r",
                "--node",
                "n1",
                "--node-group",
                "g"
            ])
            .is_err()
        );
        assert_eq!(
            placement_rule_row(&json!({
                "name": "r",
                "spec": { "kind": "node-affinity", "vms": ["a"], "nodes": [], "node_group": "gpu", "enabled": true }
            })),
            ["r", "node-affinity", "a", "group:gpu", "-", "true"]
        );
        let Cmd::PlacementRule {
            cmd: PlacementRuleCmd::Create(args),
        } = Cli::try_parse_from([
            "oplctl",
            "placement-rule",
            "create",
            "r",
            "--kind",
            "node-affinity",
            "--vm",
            "a",
            "--node-group",
            "gpu",
        ])
        .unwrap()
        .cmd
        else {
            unreachable!()
        };
        assert_eq!(
            placement_rule_create_body(&args)["spec"],
            json!({ "kind": "node-affinity", "enabled": true, "vms": ["a"], "node_group": "gpu" })
        );
    }

    /// `placement-rule enable|disable`은 읽은 규칙에서 `enabled`만 바꿔 읽은 revision으로 PUT한다.
    #[tokio::test]
    async fn placement_rule_enable_and_disable_put_the_spec() {
        let (base, seen) = fake_api_bodies(|_| {
            json!({
                "name": "r",
                "revision": 9,
                "spec": { "kind": "affinity", "vms": ["a", "b"], "enabled": false },
                "status": {}
            })
        })
        .await;
        let client = Client::new(&base, None, None).unwrap();
        for (verb, on) in [("enable", true), ("disable", false)] {
            seen.lock().unwrap().clear();
            let Cmd::PlacementRule { cmd } =
                Cli::try_parse_from(["oplctl", "placement-rule", verb, "r"])
                    .unwrap()
                    .cmd
            else {
                unreachable!()
            };
            let mut out = Vec::new();
            placement_rule(&client, cmd, false, &mut out).await.unwrap();
            assert_eq!(
                String::from_utf8(out).unwrap(),
                format!("placement rule r {verb}d\n")
            );
            let seen = seen.lock().unwrap();
            assert_eq!(seen[1].line, "PUT /api/v1/placement-rules/r HTTP/1.1");
            assert_eq!(seen[1].if_match.as_deref(), Some("9"));
            assert_eq!(
                seen[1].body,
                json!({
                    "labels": {},
                    "spec": { "kind": "affinity", "vms": ["a", "b"], "enabled": on }
                })
            );
        }
    }

    /// `node label`은 레이블을 더하고 바꾸고 지우며 spec은 그대로 둔다.
    #[tokio::test]
    async fn node_label_puts_the_labels() {
        assert!(Cli::try_parse_from(["oplctl", "node", "label", "n1"]).is_err());
        assert!(Cli::try_parse_from(["oplctl", "node", "label", "n1", "zone"]).is_err());
        let (base, seen) = fake_api_bodies(|_| {
            json!({
                "name": "n1",
                "revision": 5,
                "labels": { "zone": "rack-a", "old": "x" },
                "spec": { "address": "10.0.0.1:7443", "maintenance": false, "witness": false },
                "status": { "online": true }
            })
        })
        .await;
        let Cmd::Node {
            cmd:
                NodeCmd::Label {
                    node,
                    labels,
                    remove,
                },
        } = Cli::try_parse_from([
            "oplctl",
            "node",
            "label",
            "n1",
            "zone=rack-b",
            "tier=gold",
            "--rm",
            "old",
        ])
        .unwrap()
        .cmd
        else {
            unreachable!()
        };
        let client = Client::new(&base, None, None).unwrap();
        put_node(&client, &node, |n| node_labels_update(n, &labels, &remove))
            .await
            .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[1].line, "PUT /api/v1/nodes/n1 HTTP/1.1");
        assert_eq!(seen[1].if_match.as_deref(), Some("5"));
        assert_eq!(
            seen[1].body,
            json!({
                "labels": { "zone": "rack-b", "tier": "gold" },
                "spec": { "address": "10.0.0.1:7443", "maintenance": false, "witness": false }
            })
        );
    }

    /// `vm create --count`(계획 124)는 이름 틀을 펼쳐 묶음 본문을 짓는다: 대마다 새 디스크(`{name}-diskK`, 풀 종류의 형식,
    /// 이미지 복사), LAN 고정 범위, 나누기. `--dry-run`은 `/vm-batch-checks`로만 보내고 표를 찍으며 오류면 실패다.
    #[tokio::test]
    async fn vm_create_count_sends_one_batch() {
        let answer = json!({ "ok": false, "spread_rule": null,
            "problems": [{ "at": "static_ips.0", "code": "lan_unverified", "message": "check the LAN", "level": "warn" }],
            "rows": [
                { "name": "web-08", "ok": true, "problems": [], "node": null, "start_node": "n1",
                  "ips": [["192.168.0.150"]], "volumes": ["web-08-disk0"] },
                { "name": "web-09", "ok": true, "problems": [], "node": null, "start_node": "n2",
                  "ips": [["192.168.0.151"]], "volumes": ["web-09-disk0"] },
                { "name": "web-10", "ok": false, "node": null, "start_node": null, "ips": [[]], "volumes": [],
                  "problems": [{ "at": "name", "code": "name_taken", "message": "VM web-10 exists", "level": "error" }] }] });
        let (client, seen) = crate::fake_api::fake_api(move |method, path| match (method, path) {
            ("GET", "/api/v1/storage-pools/local") => {
                (200, json!({ "spec": { "backend": { "kind": "dir" } } }))
            }
            ("POST", "/api/v1/vm-batch-checks") => (200, answer.clone()),
            _ => (500, json!({ "code": "internal", "message": "unexpected" })),
        })
        .await;
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "create",
            "web",
            "--machine",
            "virt",
            "--count",
            "3",
            "--first",
            "8",
            "--new-disk",
            "local:8:rocky10",
            "--nic",
            "lan",
            "--static-ip",
            "nic0=192.168.0.150/24,gw=192.168.0.1",
            "--start",
            "--dry-run",
        ])
        .unwrap();
        let Cmd::Vm { cmd } = cli.cmd else {
            panic!("not a vm command");
        };
        let mut out = Vec::new();
        let err = vm(&client, cmd, false, &mut out).await.unwrap_err();
        assert!(err.to_string().contains("no VM would be created"), "{err}");
        let seen = seen.lock().unwrap().clone();
        let body = &seen.last().unwrap().body;
        assert_eq!(body["names"], json!(["web-08", "web-09", "web-10"]));
        assert_eq!(body["spread"], true);
        assert_eq!(body["spec"]["power"], "running");
        assert_eq!(body["spec"]["disks"][0]["volume"], "{name}-disk0");
        assert_eq!(
            body["volumes"],
            json!([{ "name": "{name}-disk0", "source": { "volume": "rocky10" },
                "spec": { "pool": "local", "size_bytes": 8u64 << 30, "format": "qcow2" } }])
        );
        assert_eq!(
            body["static_ips"],
            json!([{ "start": "192.168.0.150", "prefix": 24, "gateway": "192.168.0.1" }])
        );
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("web-09  192.168.0.151  n2"), "{text}");
        assert!(
            text.contains("warning: static_ips.0: check the LAN"),
            "{text}"
        );
        // `--disk`는 묶음에 받지 않고, 틀린 범위·디스크 꼴은 파싱에서 거절한다.
        assert!(parse_static_ip("nic0=192.168.0.150").is_err());
        assert!(parse_new_disk("local:0").is_err());
        assert_eq!(
            batch_names("db-{n}-x", 1, Some(2), 2).unwrap(),
            ["db-01-x", "db-02-x"]
        );
    }

    /// `vm create --dry-run`(계획 71)은 만들기와 같은 본문을 `/vm-checks`로만 보내고(VM을 만들지 않음) 문제를 표로, 통과면
    /// 고를 노드를 찍으며, 오류가 있으면 실패(끝 코드 1)다. `-o json`은 답 그대로다. `--start`면 켠 채로(`power: running`)
    /// 확인해 서버가 놓을 노드를 고른다. 그 API가 없는 옛 서버·올리는 중인 클러스터는 그렇게 알린다.
    #[tokio::test]
    async fn vm_create_container_builds_it_from_an_image() {
        let (client, seen) = crate::fake_api::fake_api(|method, path| match (method, path) {
            ("POST", "/api/v1/containers") => (
                202,
                json!({ "id": "t1", "status": { "state": "succeeded" } }),
            ),
            ("GET", "/api/v1/tasks/t1") => (
                200,
                json!({ "id": "t1", "status": { "state": "succeeded" } }),
            ),
            _ => (500, json!({ "code": "internal", "message": "unexpected" })),
        })
        .await;
        let base = "oplctl vm create ct --container --machine virt --memory 512 --nic lan";
        let run = |more: &str| {
            let argv: Vec<String> = format!("{base} {more}")
                .split_whitespace()
                .map(String::from)
                .collect();
            Cli::try_parse_from(argv)
        };
        let cli = run(
            "--image ubuntu-24.04-rootfs --pool local --size 8 --nesting --start --ci-hostname web",
        );
        let Ok(Cli {
            cmd: Cmd::Vm { cmd },
            ..
        }) = cli
        else {
            panic!("not a vm command");
        };
        let mut out = Vec::new();
        vm(&client, cmd, false, &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "container ct created (shares the kernel of its node)\n"
        );
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen[0].line, "POST /api/v1/containers HTTP/1.1");
        let body = &seen[0].body;
        assert_eq!(body["image"], "ubuntu-24.04-rootfs");
        assert_eq!(body["pool"], "local");
        assert_eq!(body["size_bytes"], 8u64 << 30);
        assert_eq!(body["cloud_init"], json!({ "hostname": "web" }));
        assert_eq!(body["spec"]["container"], json!({ "nesting": true }));
        assert_eq!(body["spec"]["power"], "running");
        assert_eq!(body["spec"]["disks"], json!([]));
        assert!(body["spec"].get("cloud_init").is_none());

        for bad in [
            "",
            "--image i --pool local",
            "--image i --pool local --size 8 --count 3",
            "--image i --pool local --size 8 --dry-run",
            "--image i --pool local --size 8 --disk d",
        ] {
            assert!(run(bad).is_err(), "{bad}");
        }
        assert!(Cli::try_parse_from(["oplctl", "vm", "create", "w", "--image", "i"]).is_err());
    }

    /// 고르지 않으면 화면과 같은 규칙이고, 고르면 노드를 묻지 않는다.
    #[tokio::test]
    async fn vm_create_container_prefers_strong_isolation() {
        let node = |features: Value, ready: bool| {
            json!({ "name": "n1", "spec": { "witness": false }, "status": { "features": features,
                "containers": { "ready": true, "isolation": { "ready": ready } } } })
        };
        let new = json!(["containers", "container-vm"]);
        let old = json!(["containers"]);
        let forbidden = (403, json!({ "code": "forbidden", "message": "no" }));
        let nodes = |list: Vec<Value>| (200, json!({ "items": list }));
        let strong = json!({ "nesting": false, "isolation": "vm" });
        let shared = json!({ "nesting": false });
        for (answer, more, want, asks) in [
            (nodes(vec![node(new.clone(), true)]), "", &strong, true),
            (nodes(vec![node(new.clone(), false)]), "", &shared, true),
            (
                nodes(vec![node(new.clone(), true), node(old, false)]),
                "",
                &shared,
                true,
            ),
            (forbidden, "", &strong, true),
            (nodes(vec![]), "--isolation vm", &strong, false),
            (nodes(vec![]), "--isolation shared", &shared, false),
        ] {
            let (client, seen) =
                crate::fake_api::fake_api(move |method, path| match (method, path) {
                    ("GET", "/api/v1/nodes") => answer.clone(),
                    ("POST", "/api/v1/containers") | ("GET", "/api/v1/tasks/t1") => (
                        200,
                        json!({ "id": "t1", "status": { "state": "succeeded" } }),
                    ),
                    _ => (500, json!({ "code": "internal", "message": "unexpected" })),
                })
                .await;
            let argv = format!(
                "oplctl vm create ct --container --machine virt --memory 512 --image i --pool p --size 8 {more}"
            );
            let Cmd::Vm { cmd } = Cli::try_parse_from(argv.split_whitespace()).unwrap().cmd else {
                panic!("not a vm command");
            };
            vm(&client, cmd, false, &mut Vec::new()).await.unwrap();
            let seen = seen.lock().unwrap().clone();
            assert_eq!(seen[0].line.contains("/nodes"), asks, "{more}");
            let post = seen.iter().find(|r| r.line.starts_with("POST")).unwrap();
            assert_eq!(&post.body["spec"]["container"], want, "{more}");
        }
    }

    #[test]
    fn vm_set_raises_the_isolation_only() {
        let ct = json!({ "spec": { "cpu": {}, "container": { "nesting": true } } });
        let args = vm_set(&["--isolation", "vm"]);
        assert!(args.changes_spec());
        assert_eq!(
            vm_set_spec(&ct, &args)["spec"]["container"],
            json!({ "isolation": "vm" })
        );
        let lower = ["oplctl", "vm", "set", "ct", "--isolation", "shared"];
        assert!(Cli::try_parse_from(lower).is_err());
    }

    #[tokio::test]
    async fn vm_create_dry_run_checks_without_creating() {
        let passed = json!({ "ok": true, "node": "n3", "machine": "virt", "cpu_model": "host",
            "ips": [[]], "problems": [{ "at": "disks.0", "code": "pool_space",
            "message": "storage pool \"local\" is nearly full", "level": "warn" }] });
        let stopped = json!({ "ok": true, "node": null, "machine": "virt", "cpu_model": "host",
            "ips": [[]], "problems": [] });
        let failed = json!({ "ok": false, "node": null, "machine": null, "cpu_model": null, "ips": [],
            "problems": [
                { "at": "nics.0", "code": "forbidden", "message": "permission denied", "level": "error" },
                { "at": "quota", "code": "quota_exceeded", "message": "folder /team would use 3 of 2 VMs", "level": "error" }] });
        let run = |status: u16, answer: Value, json_out: bool, start: bool| async move {
            let (client, seen) =
                crate::fake_api::fake_api(move |method, path| match (method, path) {
                    ("POST", "/api/v1/vm-checks") => (status, answer.clone()),
                    _ => (500, json!({ "code": "internal", "message": "unexpected" })),
                })
                .await;
            let mut argv = vec![
                "oplctl",
                "vm",
                "create",
                "web",
                "--machine",
                "virt",
                "--disk",
                "web-disk0",
                "--nic",
                "lan",
                "--dry-run",
            ];
            if start {
                argv.push("--start");
            }
            let cli = Cli::try_parse_from(argv).unwrap();
            let Cmd::Vm { cmd } = cli.cmd else {
                panic!("not a vm command");
            };
            let mut out = Vec::new();
            let result = vm(&client, cmd, json_out, &mut out).await;
            let seen = seen.lock().unwrap().clone();
            (result, String::from_utf8(out).unwrap(), seen)
        };

        // `--start`: 켠 채로 확인하고(서버가 노드를 고른다) 켜지 않는다.
        let (result, text, seen) = run(200, passed.clone(), false, true).await;
        result.unwrap();
        assert_eq!(
            seen.iter().map(|s| s.line.as_str()).collect::<Vec<_>>(),
            ["POST /api/v1/vm-checks HTTP/1.1"]
        );
        assert_eq!(seen[0].body["name"], "web");
        assert_eq!(seen[0].body["spec"]["power"], "running");
        assert_eq!(seen[0].body["spec"]["machine"], "virt");
        assert_eq!(seen[0].body["spec"]["disks"][0]["volume"], "web-disk0");
        assert_eq!(seen[0].body["spec"]["nics"][0]["network"], "lan");
        assert_eq!(
            text,
            "AT       CODE        MESSAGE\n\
             disks.0  pool_space  warning: storage pool \"local\" is nearly full\n\
             ok: node n3, cpu host, machine virt\n"
        );

        // `--start` 없이는 만들기처럼 꺼진 채(`power`를 보내지 않음)라 고를 노드가 없다.
        let (result, text, seen) = run(200, stopped, false, false).await;
        result.unwrap();
        assert_eq!(
            seen[0].body["spec"].get("power"),
            None,
            "{:?}",
            seen[0].body
        );
        assert_eq!(text, "ok: node -, cpu host, machine virt\n");

        let (result, text, _) = run(200, failed.clone(), false, false).await;
        let err = result.unwrap_err().to_string();
        assert!(err.contains("2 problem"), "{err}");
        assert!(
            text.contains("nics.0  forbidden       permission denied"),
            "{text}"
        );
        assert!(
            text.contains("quota   quota_exceeded  folder /team"),
            "{text}"
        );
        assert!(!text.contains("ok:"), "{text}");

        let (result, text, _) = run(200, failed.clone(), true, false).await;
        assert!(result.is_err());
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), failed);

        // 옛 서버(그 API가 없음)와 올리는 중인 클러스터
        let old = json!({ "code": "not_found", "message": "no API at /api/v1/vm-checks" });
        let (result, _, _) = run(404, old, false, false).await;
        let err = result.unwrap_err().to_string();
        assert!(err.contains("does not support --dry-run"), "{err}");
        let upgrading =
            json!({ "code": "cluster_upgrading", "message": "node n2 does not support vm-check" });
        let (result, _, _) = run(409, upgrading, false, false).await;
        let err = result.unwrap_err().to_string();
        assert!(err.contains("until every node is upgraded"), "{err}");
        // 다른 404(볼 수 없는 폴더)는 그대로다.
        let folder = json!({ "code": "not_found", "message": "folder not found" });
        let (result, _, _) = run(404, folder, false, false).await;
        let err = result.unwrap_err().to_string();
        assert!(err.contains("folder not found"), "{err}");
    }

    /// 계획 94-7 GPU 명령의 파서: `gpu …`·`node gpu …`·`node-group …`·`vm move --cold`·`vm gpu`·VM의 GPU 값과 `vm set`
    #[test]
    fn parses_gpu_commands() {
        let ok = |args: &[&str]| {
            let argv: Vec<&str> = std::iter::once("oplctl")
                .chain(args.iter().copied())
                .collect();
            Cli::try_parse_from(argv).map(|c| c.cmd)
        };
        for good in [
            &["gpu", "list"][..],
            &["gpu", "pools"],
            &[
                "gpu",
                "pool",
                "create",
                "a100",
                "--mode",
                "passthrough",
                "--vendor",
                "10de",
                "--device",
                "20b5",
            ],
            &["gpu", "pool", "get", "a100"],
            &["gpu", "pool", "set", "a100", "--disable", "--dry-run"],
            &["gpu", "pool", "delete", "a100"],
            &["node", "gpu", "check", "svc01"],
            &[
                "node",
                "gpu",
                "set",
                "svc01",
                "--vfs",
                "0000:41:00.0=8",
                "--exclude",
                "0000:03:00.0",
            ],
            &[
                "node-group",
                "create",
                "gpu",
                "--auto-gpu",
                "--reserve",
                "gpu",
                "--mode",
                "soft",
            ],
            &["node-group", "list"],
            &["node-group", "get", "gpu"],
            &["node-group", "set", "gpu", "--node", "svc01"],
            &["node-group", "delete", "gpu"],
            &["vm", "move", "train", "svc02", "--cold"],
            &["vm", "gpu", "train"],
            &["vm", "gpu", "train", "--range", "day"],
            &["vm", "set", "train", "--no-gpu"],
            &["vm", "set", "train", "--gpu-policy", "stop"],
            &[
                "backup",
                "restore",
                "b1",
                "--name",
                "n",
                "--pool",
                "p",
                "--gpu-pool",
                "a100=b100",
            ],
            &[
                "backup", "restore", "b1", "--name", "n", "--pool", "p", "--no-gpu",
            ],
        ] {
            assert!(ok(good).is_ok(), "{good:?}: {:?}", ok(good).err());
        }
        for bad in [
            &["gpu", "pool", "create", "a100", "--mode", "passthrough"][..],
            &["vm", "move", "train", "svc02"],
            &["vm", "set", "train", "--gpu", "a100", "--no-gpu"],
            &["node-group", "create", "gpu"],
            &[
                "backup",
                "restore",
                "b1",
                "--name",
                "n",
                "--pool",
                "p",
                "--no-gpu",
                "--gpu-pool",
                "a=b",
            ],
        ] {
            assert!(ok(bad).is_err(), "{bad:?}");
        }
        let Cmd::Vm {
            cmd: VmCmd::Create(c),
        } = ok(&[
            "vm",
            "create",
            "train",
            "--gpu",
            "a100x2",
            "--node-group",
            "gpu",
            "--gpu-policy",
            "restart",
            "--gpu-guest-metrics",
            "on",
        ])
        .unwrap()
        else {
            panic!("not vm create");
        };
        assert_eq!(c.gpu.gpus.len(), 1);
        assert_eq!(c.gpu.gpus[0].count, 2);
        assert_eq!(c.gpu.node_group.as_deref(), Some("gpu"));
    }

    /// `vm set`: `--gpu`는 청구 목록 전체를 바꾸고 `--no-gpu`는 뺀다. 고정(`--pinned`·`--no-pinned`)은 노드 그룹을 그대로 둔다.
    #[test]
    fn vm_set_gpu_values_and_pinning_keep_the_node_group() {
        let set = |args: &[&str]| -> VmSet {
            let mut argv = vec!["oplctl", "vm", "set", "train"];
            argv.extend(args);
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::Vm { cmd: VmCmd::Set(s) } => s,
                _ => panic!("not vm set"),
            }
        };
        let vm = json!({
            "labels": {},
            "spec": {
                "memory_mib": 4096, "ha": false,
                "gpus": [{ "pool": "a100" }],
                "placement": { "pinned": false, "node_group": "gpu", "mode": "soft" }
            }
        });
        let a = set(&["--gpu", "l40s:L40S-4Qx2", "--pinned"]);
        assert!(a.changes_spec() && a.changes_gpu());
        assert_eq!(
            vm_set_spec(&vm, &a)["spec"],
            json!({
                "memory_mib": 4096, "ha": false,
                "gpus": [{ "pool": "l40s", "profile": "L40S-4Q", "count": 2 }],
                "placement": { "pinned": true, "node_group": "gpu", "mode": "soft" }
            })
        );
        assert_eq!(
            vm_set_spec(&vm, &set(&["--no-gpu", "--no-pinned"]))["spec"],
            json!({
                "memory_mib": 4096, "ha": false,
                "placement": { "pinned": false, "node_group": "gpu", "mode": "soft" }
            })
        );
        // 그룹이 없으면 `--no-pinned`는 옛날처럼 `placement`를 뺀다.
        let plain = json!({ "spec": { "ha": false, "placement": { "pinned": true } } });
        assert_eq!(
            vm_set_spec(&plain, &set(&["--no-pinned"]))["spec"],
            json!({ "ha": false })
        );
        assert_eq!(
            vm_set_spec(
                &plain,
                &set(&["--node-group", "gpu", "--node-group-mode", "hard"])
            )["spec"],
            json!({ "ha": false, "placement": { "pinned": true, "node_group": "gpu" } })
        );
    }

    /// 계획 106: `vm create --confidential sev-snp`·`vm set --confidential off`·`vm attestation`의 인자
    #[test]
    fn confidential_commands_parse() {
        use crate::firmware::ConfidentialArg;
        let cli = Cli::try_parse_from([
            "oplctl",
            "vm",
            "create",
            "web",
            "--disk",
            "w",
            "--confidential",
            "sev-snp",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Create(c) } if c.fw.confidential == Some(ConfidentialArg::SevSnp)
        ));
        let cli =
            Cli::try_parse_from(["oplctl", "vm", "set", "web", "--confidential", "off"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Set(s) }
                if s.fw.confidential == Some(ConfidentialArg::Off) && s.changes_spec()
        ));
        assert!(
            Cli::try_parse_from(["oplctl", "vm", "set", "web", "--confidential", "sev"]).is_err()
        );
        let cli = Cli::try_parse_from(["oplctl", "vm", "attestation", "web"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Attestation { vm } } if vm == "web"
        ));
    }

    /// 계획 104: `vm create --hardened`·`vm set --hardened[=false]`·`settings lockdown`·`security baseline`의 인자
    #[test]
    fn lockdown_and_hardened_commands_parse() {
        let cli =
            Cli::try_parse_from(["oplctl", "vm", "create", "web", "--disk", "w", "--hardened"])
                .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Create(c) } if c.fw.hardened == Some(true)
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "set", "web", "--hardened=false"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Set(s) } if s.fw.hardened == Some(false) && s.changes_spec()
        ));
        let cli = Cli::try_parse_from([
            "oplctl",
            "settings",
            "lockdown",
            "strict",
            "--except",
            "admin,ops",
            "--yes-strict",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Settings { cmd: SettingsCmd::Lockdown { mode: crate::security::LockdownModeArg::Strict, except, yes_strict: true } }
                if except == ["admin", "ops"]
        ));
        let cli = Cli::try_parse_from(["oplctl", "security", "baseline", "--failed"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Security {
                cmd: crate::security::SecurityCmd::Baseline { failed: true }
            }
        ));
    }

    /// 계획 105: `node trust <node>`·`node trust approve|revoke <node>`·`settings host-trust`의 인자
    #[test]
    fn host_trust_commands_parse() {
        use crate::host_trust::{HostTrustModeArg, NodeTrustArgs, TrustCmd};
        let cli = Cli::try_parse_from(["oplctl", "node", "trust", "svc02"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Node { cmd: NodeCmd::Trust(NodeTrustArgs { cmd: None, node: Some(n) }) } if n == "svc02"
        ));
        let cli =
            Cli::try_parse_from(["oplctl", "node", "trust", "approve", "svc02", "--yes"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Node { cmd: NodeCmd::Trust(NodeTrustArgs { cmd: Some(TrustCmd::Approve { node, yes: true, accept_unverified_tpm: false }), .. }) }
                if node == "svc02"
        ));
        let cli = Cli::try_parse_from(["oplctl", "node", "trust", "revoke", "svc02"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Node {
                cmd: NodeCmd::Trust(NodeTrustArgs {
                    cmd: Some(TrustCmd::Revoke { .. }),
                    ..
                })
            }
        ));
        assert!(Cli::try_parse_from(["oplctl", "node", "trust"]).is_err());
        let cli = Cli::try_parse_from([
            "oplctl",
            "settings",
            "host-trust",
            "--mode",
            "enforce",
            "--pcrs",
            "0,4,7",
            "--force",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Settings { cmd: SettingsCmd::HostTrust { mode: HostTrustModeArg::Enforce, pcrs, force: true, .. } }
                if pcrs == [0, 4, 7]
        ));
        assert!(
            Cli::try_parse_from(["oplctl", "settings", "host-trust", "--mode", "strict"]).is_err()
        );
    }

    /// 계획 103: `vm create --encrypt[=P]`·`volume create --encrypt[=P]`·`vm encrypt|decrypt`·`key-provider …`의 인자
    #[test]
    fn encryption_commands_parse() {
        let cli =
            Cli::try_parse_from(["oplctl", "vm", "create", "web", "--disk", "w", "--encrypt"])
                .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Create(c) } if c.encrypt.request() == Some(json!({}))
        ));
        let cli = Cli::try_parse_from([
            "oplctl",
            "volume",
            "create",
            "w",
            "--pool",
            "p",
            "--size",
            "1G",
            "--encrypt=kms",
        ])
        .unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Volume { cmd: VolumeCmd::Create { encrypt, .. } }
                if encrypt.request() == Some(json!({ "provider": "kms" }))
        ));
        let cli =
            Cli::try_parse_from(["oplctl", "vm", "encrypt", "web", "--provider", "kms"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm { cmd: VmCmd::Encrypt { vm, provider: Some(p), no_wait: false } }
                if vm == "web" && p == "kms"
        ));
        let cli = Cli::try_parse_from(["oplctl", "vm", "decrypt", "web", "--no-wait"]).unwrap();
        assert!(matches!(
            cli.cmd,
            Cmd::Vm {
                cmd: VmCmd::Decrypt { no_wait: true, .. }
            }
        ));
        for args in [
            &["oplctl", "key-provider", "list"][..],
            &["oplctl", "key-provider", "show", "local"],
            &["oplctl", "key-provider", "create", "builtin", "local"],
            &["oplctl", "key-provider", "default", "local"],
            &["oplctl", "key-provider", "rotate", "local"],
            &[
                "oplctl",
                "key-provider",
                "restore",
                "local",
                "--recovery-key-file",
                "k.txt",
            ],
            &["oplctl", "key-provider", "delete", "local"],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert!(matches!(cli.cmd, Cmd::KeyProvider { .. }), "{args:?}");
        }
        assert!(Cli::try_parse_from(["oplctl", "key-provider", "restore", "local"]).is_err());
    }
}
