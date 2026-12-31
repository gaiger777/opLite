//! Orbivisor REST API(`/api/v1`), Task 실행기, 인증.
//!
//! API는 원하는 상태(spec)를 Raft에 기록하고 Task를 만들기만 한다. VM을 실제로 움직이는 것은
//! 각 노드의 reconciler이고, Task의 진행은 대상 노드의 [`TaskRunner`]가 기록한다.

pub mod acme;
pub mod admission;
mod advisories;
pub mod ai;
pub mod alerts;
mod api_cert;
pub mod audit;
pub mod audit_anchor;
pub mod auth;
pub mod authz;
mod authz_routes;
pub mod backup_api;
mod backup_jobs;
mod backup_locks;
mod backup_preview;
mod backup_receive;
mod backup_stores;
mod backup_suspicion;
mod backups;
pub mod balance;
mod balancer;
mod bubble;
mod bucket_keeper;
mod buckets;
pub mod ca_requests;
pub mod ca_rotation;
mod ceph;
mod ceph_agent;
mod ceph_crush;
mod ceph_fs;
mod ceph_keys;
mod ceph_pools;
mod ceph_s3;
pub mod cert_keeper;
pub mod cluster;
pub mod cluster_upgrades;
mod console;
mod containers;
mod cpu;
mod cpu_baseline;
mod dashboard;
pub mod failover;
// 원인 찾기(계획 138-3)
mod declarative;
mod diagnose;
mod disk_move;
mod dpm_api;
pub mod dr;
mod drain;
mod drift;
mod encryption;
mod energy;
pub mod error;
mod fan_out;
mod fence;
pub mod file_restore;
mod firmware;
mod fleet;
mod fleet_collector;
mod fleet_commit;
mod fleet_incoming;
mod fleet_move;
mod fleet_search;
pub mod fleet_tunnel;
mod flow_apply;
mod flow_suggestions;
mod flow_watches;
mod flows;
mod folders;
mod forecast;
pub mod ft;
mod ft_api;
mod ft_secondary;
#[cfg(test)]
mod gpu_equivalence;
// GPU 풀·클러스터 GPU 표·준비 점검(계획 94-7)
mod gpu_api;
// GPU 풀·노드 그룹 상태(계획 94-3 — 리더 관리자)
pub mod exec_log;
mod flap;
pub mod gpu_status;
mod guest;
mod guest_patches;
mod h2;
mod ha;
mod ha_checks;
mod ha_groups;
mod ha_health;
mod ha_sim;
mod ha_tree;
pub mod health;
mod history;
mod host_trust;
mod images;
mod incoming;
pub mod inventory;
mod ip_map;
mod ipam;
mod janitor;
pub mod key_providers;
pub mod key_ring;
pub mod kmip;
mod lb_autoscale;
mod lb_proxy;
pub mod ldap;
pub mod limit;
mod load_balancers;
pub mod log_reads;
pub mod login_policy;
mod metering;
mod metrics;
mod metrics_history;
mod metrics_stream;
mod migration_disks;
mod network_migrations;
mod network_zones;
mod node_fence;
mod node_hardware;
pub mod node_logs;
mod tpm_cert;
mod trust_placement;
// 노드 그룹(계획 94-7)
mod node_groups;
// 노드 전원 관리(계획 93-5 — DPM 대기·깨우기)
mod ip_transition;
pub mod node_power;
mod numa;
pub mod oidc;
mod oidc_login;
mod os_patch_files;
mod os_patches;
mod overcommit_api;
#[cfg(test)]
mod overcommit_equivalence;
pub mod ovn_pins;
pub mod ovn_sync;
pub mod pdu;
pub mod pdus;
mod permissions;
pub mod placement;
mod placement_api;
pub mod placement_board;
mod placement_preview;
mod placement_rules;
mod pool_import;
mod pools;
pub mod port_mirrors;
pub mod power_fence;
pub mod power_manager;
mod principals;
mod prometheus;
pub mod proxy;
mod quota;
mod ransomware;
pub mod realms;
mod recovery_checks;
mod recovery_proofs;
mod rehearsals;
mod remediations;
pub mod remote_client;
mod remote_login;
mod remote_proxy;
mod remote_tokens;
mod remotes;
mod replica_receive;
mod replication;
pub mod resources;
pub mod restore_hold;
pub mod revision;
mod rollback_check;
mod routing;
mod s3_agent;
mod saml;
mod saml_login;
mod saml_xml;
mod san;
mod schedule;
pub mod scheduler;
mod scim;
mod scim_sync;
mod scim_tokens;
pub mod score;
mod sdn;
mod sdn_auto;
mod sdn_ops;
mod security_baseline;
mod security_groups;
mod settings;
mod shared_disks;
mod simulate;
mod simulate_api;
mod snapshot_reserve;
mod snapshots;
mod spaces;
mod state;
pub mod state_backup;
mod storage_balance;
mod storage_balancer;
pub mod stored_secrets;
pub mod stores;
mod subscription;
mod tasks;
mod telemetry;
mod tls_certificates;
mod token_rotation;
mod topology;
pub mod two_factor;
mod update_bundles;
mod updates;
mod uploads;
mod usage;
mod usb;
pub mod usb_agent;
pub mod user_prefs;
pub mod users;
pub mod vip;
mod vm_batches;
mod vm_checks;
mod vm_disks;
mod vm_encrypt;
pub mod vm_exports;
mod vm_firmware;
// VM 로그 읽기(계획 138-2)
mod share_keeper;
mod shares;
pub mod vm_imports;
mod vm_logs;
mod vms;
pub mod vmware;
pub mod vmware_migrations;
mod vmware_scheduler;
pub mod vmware_sources;
mod volume_snapshots;
pub mod volume_usage;
mod volumes;
mod watch;
pub mod webauthn;
mod wire_encryption;
mod zone_keeper;

use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub use alerts::{ALERTS_DIR, AlertBook, AlertEngine, AlertEngineConfig, SenderConfig};
pub use api_cert::{ApiCertAgent, ApiCertError};
pub use audit::{AuditConfig, AuditLog, AuditSigning};
pub use audit_anchor::{AuditAnchorKeeper, AuditAnchorKeeperConfig};
pub use auth::{Action, Authorizer, Principal, RoleAuthorizer, hash_password, random_hex};
pub use backup_jobs::{BackupJobScheduler, BackupJobSchedulerConfig};
pub use balancer::{Balancer, BalancerConfig};
pub use bucket_keeper::{BUCKET_KEEPER_INTERVAL, BucketKeeper};
pub use ceph::CephPeerSource;
pub use ceph_agent::CephAgent;
pub use cluster_upgrades::{UpgradeManager, UpgradeManagerConfig};
pub use cpu::CpuRefresher;
pub use dr::{
    DrProtection, DrProtectionConfig, DrScheduler, DrSchedulerConfig, ReplicaAgent,
    ReplicaAgentConfig, ReplicaKeeper, ReplicaKeeperConfig,
};
pub use drain::start_drain;
pub use drift::{DriftChecker, DriftCheckerConfig};
pub use exec_log::{ExecLogTicker, ExecLogTiming};
pub use file_restore::FileRestoreSessions;
pub use firmware::UefiVarsFetcher;
pub use fleet_collector::{FleetCache, FleetCacheSource, RemotePollerConfig};
pub use fleet_tunnel::{FleetTunnels, Tunnel, TunnelTarget};
pub use flow_suggestions::{RecordedFlows, SuggestSource};
pub use gpu_status::{GpuStatusKeeper, GpuStatusKeeperConfig, GpuStatusTicker};
pub use guest_patches::{GuestPatchAgent, GuestPatchConfig, GuestPatches, OsPackageNames};
pub use h2::h2_compatible;
pub use ha::{HaManager, HaManagerConfig, LEASE_EXPIRED, RecoveryWriter};
pub use health::RuntimeProbe;
pub use host_trust::{HostTrustKeeper, HostTrustKeeperConfig, HostTrustTicker, TrustTiming};
pub use incoming::{IncomingConfig, IncomingMigrations};
pub use ip_transition::{
    EndReason, IP_TRANSITION_INTERVAL, IpTransitionKeeper, IpTransitionTicker, TRANSITION_TIMEOUT,
};
pub use janitor::{ClusterJanitor, ClusterJanitorConfig};
pub use key_ring::TpmSeal;
pub use key_ring::{KeyRing, KeyRingKeeper, KeyRingKeeperConfig};
pub use lb_autoscale::{AUTOSCALE_INTERVAL, AutoscaleKeeper, AutoscaleTicker};
pub use lb_proxy::ProxyTicker;
pub use migration_disks::recheck_disk_record;
pub use os_patch_files::PatchFiles;
pub use os_patches::{LastOsPatches, OsPatchAgent, OsPatchConfig, OsPatches};
pub use overcommit_api::install_new_cluster_overcommit;
pub use ovn_pins::{
    problems as ovn_pin_problems, publish as publish_ovn_pins, trusted_pins as trusted_ovn_pins,
};
pub use ovn_sync::{CentralHost, OvnSync, OvnSyncConfig, OvnSyncer, OvnTransport, SyncOutcome};
pub use placement_board::{PlacementBoard, PlacementStatusSource};
pub use power_fence::{FenceStatusSource, Fencer, PowerFence, PowerOff, power_off};
pub use power_manager::{PowerManager, PowerManagerConfig, PowerTicker};
pub use ransomware::{
    RansomwareResponder, RansomwareResponderConfig, RansomwareWatch, RansomwareWatchConfig,
    WriteWatchBook,
};
pub use recovery_checks::{RecoveryCheckScheduler, RecoveryCheckSchedulerConfig};
pub use recovery_proofs::{RecoveryProofScheduler, RecoveryProofSchedulerConfig};
pub use remediations::{RemediationRunner, RemediationRunnerConfig};
pub use remotes::RemotePoller;
pub use replica_receive::{IncomingReplicas, REPLICA_SWEEP_INTERVAL, ReplicaConfig};
pub use replication::{ReplicationScheduler, ReplicationSchedulerConfig};
pub use rollback_check::{LocalState, Snapshot};
pub use s3_agent::{LocalProbe, S3Agent, S3Gateway, S3Health, S3Probe};
pub use schedule::{SnapshotScheduler, SnapshotSchedulerConfig};
pub use sdn_auto::{SdnAutoKeeper, SdnAutoKeeperConfig, SdnAutoTicker};
pub use sdn_ops::install_new_cluster_sdn;
pub use share_keeper::{SHARE_KEEPER_INTERVAL, ShareKeeper};
pub use state::AppState;
pub use state_backup::StateBackupFiles;
pub use storage_balancer::{StorageBalancer, StorageBalancerConfig};
pub use tasks::live_restore::request_cancel as request_live_restore_cancel;
pub use tasks::restart::RestartMethod;
pub use tasks::sdn::update_sdn as update_sdn_status;
pub use tasks::sdn::{ensure_ovn_tls, keep_ovn_ca, remove_node_key_copy};
pub use tasks::{TaskRunner, TaskRunnerConfig};
pub use telemetry::{TelemetryConfig, TelemetryReporter};
pub use update_bundles::{BundleFiles, BundleInstaller, BundleTools, RPM_KEY};
pub use updates::{AUTH_FILE, KEYRING, UpdateAgent, Updates, UpdatesConfig};
pub use vip::{VipAgent, VipAgentConfig, VipManager, VipManagerConfig};
pub use vm_exports::ExportFiles;
pub use vmware_scheduler::{VmwareScheduler, VmwareSchedulerConfig};
pub use wire_encryption::{WIRE_KEEPER_INTERVAL, WireKeeper, advance_wire_encryption};
pub use zone_keeper::{ZONE_KEEPER_INTERVAL, ZoneKeeper, ZoneTicker};

use crate::declarative::ManifestSchemas;
use crate::resources as r;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Orbivisor API",
        description = "Orbivisor REST API (`/api/v1`). Every authenticated response carries `Orbivisor-Revision`, \
            the revision the answering node had applied when it answered. An authenticated request with \
            `Orbivisor-Min-Revision: <revision>` is answered once the node has applied that revision (503 \
            `revision_unavailable` after 5 seconds); pass the `revision` of a resource written elsewhere to read it. \
            Writes may carry `Orbivisor-Client: <tool>/<version>` (`cli`, `terraform`, `web`) and \
            `Orbivisor-Change-Reason: <text>` (UTF-8, at most 200 characters); both are kept in the configuration \
            history next to the change."
    ),
    servers((url = "/api/v1")),
    modifiers(&Security, &ManifestSchemas),
    security(("token" = []), ("session" = [])),
    // 오류 본문 `details`에만 나오는 모양(계획 76 리뷰 2 — 웹이 타입으로 쓴다)
    // 미리 보기(`dry_run`) 답의 타입: 같은 끝점의 202(Task)와 한 응답 타입으로 묶이지 않게 스키마로만 싣는다.
    // `ReportBody`는 서명한 보고서(`SignedReport.payload`)의 base64 안에 있다.
    components(schemas(
        orbivisor_types::recovery_proof::report::ReportBody,
        dr::PreflightProblem,
        vms::VmActionPreview,
        vms::VmMigratePreview,
        snapshots::SnapshotPreview
    )),
)]
struct ApiDoc;

/// API 토큰(`Authorization: Bearer opl_...`)과 세션 쿠키
struct Security;

impl Modify for Security {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "token",
            SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()),
        );
        components.add_security_scheme(
            "session",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new(auth::SESSION_COOKIE))),
        );
    }
}

fn api() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .routes(routes!(users::login))
        .routes(routes!(users::logout))
        .routes(routes!(users::whoami))
        .routes(routes!(
            user_prefs::get_preferences,
            user_prefs::update_preferences
        ))
        .routes(routes!(token_rotation::rotate_token))
        .routes(routes!(two_factor::second_factor))
        .routes(routes!(two_factor::get_two_factor))
        .routes(routes!(two_factor::enroll_totp, two_factor::disable_totp))
        .routes(routes!(two_factor::confirm_totp))
        .routes(routes!(two_factor::regenerate_recovery))
        .routes(routes!(two_factor::start_passkey))
        .routes(routes!(two_factor::finish_passkey))
        .routes(routes!(two_factor::delete_passkey))
        .routes(routes!(two_factor::reset_two_factor))
        .routes(routes!(realms::list_login_realms))
        .routes(routes!(login_policy::login_notice))
        .routes(routes!(login_policy::password_policy))
        .routes(routes!(login_policy::unlock_user))
        .routes(routes!(oidc_login::oidc_start))
        .routes(routes!(oidc_login::oidc_callback))
        .routes(routes!(saml_login::saml_start))
        .routes(routes!(saml_login::saml_metadata))
        .routes(routes!(saml_login::saml_acs))
        .routes(routes!(users::list_users, users::create_user))
        .routes(routes!(users::update_user, users::delete_user))
        .routes(routes!(users::list_tokens, users::create_token))
        .routes(routes!(users::delete_token))
        .routes(routes!(realms::list_realms, realms::create_realm))
        .routes(routes!(
            realms::get_realm,
            realms::update_realm,
            realms::delete_realm
        ))
        .routes(routes!(realms::test_realm))
        .routes(routes!(scim_tokens::get_scim))
        .routes(routes!(scim_tokens::create_scim_token))
        .routes(routes!(scim_tokens::delete_scim_token))
        // 표준 규약(RFC 7644)이라 API 문서에 넣지 않는다.
        .merge(scim::routes().into())
        .routes(routes!(remotes::list_remotes, remotes::create_remote))
        .routes(routes!(remotes::probe_remote))
        .routes(routes!(remote_login::remote_token))
        .routes(routes!(
            remotes::get_remote,
            remotes::update_remote,
            remotes::delete_remote
        ))
        .routes(routes!(remotes::refresh_remote))
        // 클러스터 사이 옮기기 통로(계획 90-6 — 날 바이트 HTTP Upgrade)는 API 문서에 넣지 않는다.
        .route(
            "/fleet/incoming/{vm}/tunnel/{channel}",
            get(fleet_tunnel::tunnel),
        )
        // 모든 메서드를 받는 중계는 API 문서에 넣지 않는다.
        .route(
            "/remotes/{key}/api/{*path}",
            axum::routing::any(remote_proxy::proxy),
        )
        .routes(routes!(r::list_nodes))
        .routes(routes!(r::get_node, r::update_node, cluster::delete_node))
        .routes(routes!(ceph::list_node_disks))
        .routes(routes!(san::prepare))
        .routes(routes!(san::scan))
        .routes(routes!(san::create_volume_group))
        .routes(routes!(san::grow_volume_group))
        .routes(routes!(san::accept_paths))
        .routes(routes!(san::add_lun))
        .routes(routes!(updates::refresh_updates))
        .routes(routes!(cpu::get_node_cpu))
        .routes(routes!(cpu::refresh_node_cpu))
        .routes(routes!(numa::get_node_topology))
        .routes(routes!(numa::topology_usage))
        // 운영자 대시보드(계획 75)
        .routes(routes!(dashboard::physical_topology))
        .routes(routes!(dashboard::get_capacity))
        .routes(routes!(overcommit_api::preview))
        // 용량 예측(계획 81)
        .routes(routes!(forecast::get_forecast))
        .routes(routes!(dashboard::forget_ports))
        .routes(routes!(updates::upgrade_node))
        .routes(routes!(os_patches::get_node_os_patches))
        .routes(routes!(os_patches::check_os_patches))
        .routes(routes!(os_patches::get_patch_script))
        .routes(routes!(guest_patches::patch_vms))
        .routes(routes!(guest_patches::get_vm_os_patches))
        .routes(routes!(guest_patches::check_vm_os_patches))
        .routes(routes!(drain::drain_node))
        .routes(routes!(drain::unfreeze_node))
        .routes(routes!(drain::set_node_maintenance))
        .routes(routes!(
            node_fence::get_node_fence,
            node_fence::put_node_fence,
            node_fence::delete_node_fence
        ))
        .routes(routes!(node_fence::test_node_fence))
        // 노드 하드웨어(계획 82)
        .routes(routes!(node_hardware::get_node_hardware))
        .routes(routes!(node_hardware::get_node_power))
        .routes(routes!(node_logs::get_node_logs))
        .routes(routes!(node_logs::get_node_log_sources))
        .routes(routes!(diagnose::get_diagnose))
        .routes(routes!(
            node_hardware::get_hardware_settings,
            node_hardware::put_hardware_settings,
            node_hardware::delete_hardware_settings
        ))
        .routes(routes!(node_hardware::test_hardware_settings))
        // 호스트 신뢰(계획 105)
        .routes(routes!(host_trust::get_node_trust))
        .routes(routes!(host_trust::list_node_trust))
        .routes(routes!(
            host_trust::approve_node_trust,
            host_trust::revoke_node_trust
        ))
        .routes(routes!(host_trust::approve_node_files))
        .routes(routes!(host_trust::revoke_node_file))
        // 노드 전원 관리(계획 93-5)
        .routes(routes!(
            node_power::get_power_settings,
            node_power::put_power_settings,
            node_power::delete_power_settings
        ))
        .routes(routes!(node_power::standby_node))
        .routes(routes!(node_power::wake_node))
        .routes(routes!(node_power::power_test_node))
        .routes(routes!(dpm_api::get_dpm))
        .routes(routes!(dpm_api::preview_dpm))
        .routes(routes!(dpm_api::apply_dpm_recommendation))
        // AI 운영 도우미(계획 84)
        .routes(routes!(
            ai::api::get_ai_settings,
            ai::api::put_ai_settings,
            ai::api::delete_ai_settings
        ))
        .routes(routes!(ai::api::test_ai_settings))
        .routes(routes!(ai::api::test_mcp_server))
        .routes(routes!(ai::api::get_ai_disclosure))
        .routes(routes!(
            ai::api::list_conversations,
            ai::api::create_conversation
        ))
        .routes(routes!(
            ai::api::get_conversation,
            ai::api::delete_conversation
        ))
        .routes(routes!(ai::api::get_conversation_sent))
        .routes(routes!(ai::api::post_message))
        .routes(routes!(ai::api::stream_conversation))
        .routes(routes!(ai::api::cancel_conversation))
        .routes(routes!(ai::api::get_proposal))
        .routes(routes!(ai::api::approve_proposal))
        .routes(routes!(ai::api::reject_proposal))
        .routes(routes!(ai::api::get_ai_usage))
        // MCP 서버(계획 125-2)
        .routes(routes!(ai::mcp_server::mcp))
        .routes(routes!(metrics::get_node_metrics))
        .routes(routes!(metrics::list_node_metrics))
        .routes(routes!(metrics::list_vm_metrics))
        .routes(routes!(metrics_history::get_node_history))
        .routes(routes!(metrics_history::get_cluster_history))
        .routes(routes!(energy::get_energy))
        .routes(routes!(energy::get_energy_history))
        .routes(routes!(prometheus::get_prometheus))
        .routes(routes!(r::list_alert_rules, alerts::create_alert_rule))
        .routes(routes!(alerts::preview::preview_alert_rule))
        .routes(routes!(alerts::create_sdn_default_rules))
        .routes(routes!(alerts::create_link_default_rules))
        .routes(routes!(alerts::create_dr_default_rules))
        .routes(routes!(alerts::attach_default_targets))
        .routes(routes!(
            r::get_alert_rule,
            alerts::update_alert_rule,
            alerts::delete_alert_rule
        ))
        .routes(routes!(
            r::list_alert_silences,
            alerts::silences::create_alert_silence
        ))
        .routes(routes!(
            r::get_alert_silence,
            alerts::silences::end_alert_silence
        ))
        .routes(routes!(alerts::list_alerts))
        .routes(routes!(alerts::list_alert_history))
        .routes(routes!(
            alerts::list_notification_targets,
            alerts::create_notification_target
        ))
        .routes(routes!(
            alerts::get_notification_target,
            alerts::update_notification_target,
            alerts::delete_notification_target
        ))
        .routes(routes!(alerts::test_notification_target))
        .routes(routes!(cluster::get_cluster))
        .routes(routes!(cluster::rename_cluster))
        .routes(routes!(cluster::get_ca))
        .routes(routes!(cluster::get_cluster_features))
        .routes(routes!(failover::get_failover))
        .routes(routes!(failover::promote))
        // 복구 보류 풀기(계획 143-3)
        .routes(routes!(restore_hold::confirm_restore))
        .routes(routes!(cluster::get_version))
        .routes(routes!(health::get_health))
        .routes(routes!(cluster::list_api_endpoints))
        .routes(routes!(cluster::create_join_token))
        .routes(routes!(cluster::create_signed_token))
        .routes(routes!(cluster::join_node_id))
        .routes(routes!(cluster::get_ca_lock))
        .routes(routes!(ca_requests::list_requests))
        .routes(routes!(ca_requests::answer_request))
        .routes(routes!(
            ca_rotation::get_rotation,
            ca_rotation::start_rotation
        ))
        .routes(routes!(ca_rotation::advance_rotation))
        .routes(routes!(stored_secrets::get_secrets))
        .routes(routes!(stored_secrets::list_stored_secrets))
        .routes(routes!(stored_secrets::seal_secrets))
        .routes(routes!(stored_secrets::rotate_secrets))
        .routes(routes!(
            wire_encryption::get_wire_encryption,
            wire_encryption::set_wire_encryption
        ))
        .routes(routes!(ca_rotation::abort_rotation))
        .routes(routes!(ca_rotation::get_next_ca))
        .routes(routes!(ca_rotation::get_ca_trust))
        .routes(routes!(cluster::join))
        .routes(routes!(settings::get_settings, settings::patch_settings))
        .routes(routes!(security_baseline::get_security_baseline))
        .routes(routes!(
            advisories::get_advisories,
            advisories::import_advisories
        ))
        .routes(routes!(advisories::get_advisory_findings))
        .routes(routes!(settings::reset_telemetry_id))
        .routes(routes!(cpu::list_cpu_models))
        .routes(routes!(cpu::list_cpu_flags))
        .routes(routes!(cpu::get_cpu_baseline))
        .routes(routes!(telemetry::preview_telemetry))
        .routes(routes!(
            subscription::get_subscription,
            subscription::put_subscription,
            subscription::delete_subscription
        ))
        .routes(routes!(subscription::get_license))
        .routes(routes!(subscription::add_license_key))
        .routes(routes!(subscription::preview_license_key))
        .routes(routes!(subscription::delete_license_key))
        .routes(routes!(subscription::license_join_check))
        .routes(routes!(subscription::license_report))
        .routes(routes!(ceph::get_ceph, ceph::init_ceph))
        .routes(routes!(ceph::get_ceph_status))
        .routes(routes!(ceph::add_mon))
        .routes(routes!(ceph::add_mgr))
        .routes(routes!(ceph::add_osd))
        .routes(routes!(ceph::remove_osd))
        .routes(routes!(ceph::replace_osd))
        .routes(routes!(ceph::remove_mon))
        .routes(routes!(ceph::remove_mgr))
        .routes(routes!(ceph::restart_ceph))
        .routes(routes!(ceph::create_ceph_pool))
        .routes(routes!(ceph_fs::add_mds))
        .routes(routes!(ceph_fs::remove_mds))
        .routes(routes!(ceph_fs::create_fs))
        .routes(routes!(
            ceph_s3::get_s3,
            ceph_s3::enable_s3,
            ceph_s3::set_s3,
            ceph_s3::disable_s3
        ))
        .routes(routes!(ceph_s3::add_rgw))
        .routes(routes!(ceph_s3::remove_rgw))
        .routes(routes!(ceph_pools::preview_pool_change))
        .routes(routes!(ceph_pools::change_pool))
        .routes(routes!(ceph_crush::get_crush, ceph_crush::sync_crush))
        .routes(routes!(ceph_keys::rotate_key))
        .routes(routes!(ceph_keys::revoke_key))
        .routes(routes!(ceph::install_client))
        .routes(routes!(r::list_pools, r::create_pool))
        .routes(routes!(r::get_pool, r::patch_pool, r::delete_pool))
        .routes(routes!(metrics_history::get_pool_history))
        .routes(routes!(r::list_networks, r::create_network))
        .routes(routes!(
            r::get_network,
            r::delete_network,
            sdn::patch_network
        ))
        .routes(routes!(sdn::network_ips))
        .routes(routes!(ip_map::network_ip_map))
        // 라이브 마이그레이션 입장 제어(계획 118)
        .routes(routes!(admission::list_migrations))
        // 클러스터 업그레이드(계획 118)
        // 클러스터 상태 백업(계획 143-2)
        .routes(routes!(
            state_backup::get_state_backup,
            state_backup::put_state_backup
        ))
        .routes(routes!(state_backup::create_state_backup_key))
        .routes(routes!(state_backup::run_state_backup))
        .routes(routes!(state_backup::list_state_backup_files))
        .routes(routes!(state_backup::download_state_backup_file))
        .routes(routes!(
            update_bundles::list_bundles,
            update_bundles::upload_bundle
        ))
        .routes(routes!(update_bundles::delete_bundle))
        .routes(routes!(update_bundles::prepare_bundle))
        .routes(routes!(update_bundles::check_bundle_rollback))
        .routes(routes!(cluster_upgrades::check_upgrade))
        .routes(routes!(cluster_upgrades::preview_upgrade))
        .routes(routes!(
            cluster_upgrades::list_upgrades,
            cluster_upgrades::create_upgrade
        ))
        .routes(routes!(
            cluster_upgrades::get_upgrade,
            cluster_upgrades::delete_upgrade
        ))
        .routes(routes!(cluster_upgrades::pause_upgrade))
        .routes(routes!(cluster_upgrades::resume_upgrade))
        .routes(routes!(cluster_upgrades::abort_upgrade))
        .routes(routes!(cluster_upgrades::retry_upgrade))
        .routes(routes!(cluster_upgrades::skip_upgrade_node))
        // 네트워크 영역(계획 107)
        .routes(routes!(
            network_zones::list_network_zones,
            network_zones::create_network_zone
        ))
        .routes(routes!(
            network_zones::get_network_zone,
            network_zones::update_network_zone,
            network_zones::delete_network_zone
        ))
        .routes(routes!(topology::network_topology))
        .routes(routes!(routing::detach_network_router))
        .routes(routes!(routing::list_routers, routing::create_router))
        .routes(routes!(
            routing::get_router,
            routing::patch_router,
            routing::delete_router
        ))
        .routes(routes!(
            routing::list_floating_ips,
            routing::create_floating_ip
        ))
        .routes(routes!(
            routing::get_floating_ip,
            routing::patch_floating_ip,
            routing::delete_floating_ip
        ))
        .routes(routes!(
            load_balancers::list_load_balancers,
            load_balancers::create_load_balancer
        ))
        .routes(routes!(
            load_balancers::get_load_balancer,
            load_balancers::patch_load_balancer,
            load_balancers::delete_load_balancer
        ))
        .routes(routes!(load_balancers::metrics::get_load_balancer_metrics))
        .routes(routes!(load_balancers::metrics::list_load_balancer_rates))
        .routes(routes!(buckets::list_buckets, buckets::create_bucket))
        .routes(routes!(
            buckets::get_bucket,
            buckets::patch_bucket,
            buckets::delete_bucket
        ))
        .routes(routes!(buckets::get_bucket_connection))
        .routes(routes!(buckets::create_bucket_key))
        .routes(routes!(
            buckets::patch_bucket_key,
            buckets::delete_bucket_key
        ))
        .routes(routes!(buckets::rotate_bucket_key))
        .routes(routes!(shares::list_shares, shares::create_share))
        .routes(routes!(
            shares::get_share,
            shares::patch_share,
            shares::delete_share
        ))
        .routes(routes!(shares::create_share_snapshot))
        .routes(routes!(shares::delete_share_snapshot))
        .routes(routes!(
            tls_certificates::list_tls_certificates,
            tls_certificates::create_tls_certificate
        ))
        .routes(routes!(
            tls_certificates::get_tls_certificate,
            tls_certificates::patch_tls_certificate,
            tls_certificates::delete_tls_certificate
        ))
        .routes(routes!(
            network_migrations::list_network_migrations,
            network_migrations::create_network_migration
        ))
        .routes(routes!(
            network_migrations::get_network_migration,
            network_migrations::delete_network_migration
        ))
        .routes(routes!(network_migrations::start_network_migration))
        .routes(routes!(network_migrations::resume_network_migration))
        .routes(routes!(network_migrations::pause_network_migration))
        .routes(routes!(network_migrations::finish_network_migration))
        .routes(routes!(network_migrations::rollback_network_migration))
        .routes(routes!(sdn::get_sdn, sdn::init_sdn, sdn::delete_sdn))
        .routes(routes!(sdn::set_auto, sdn::delete_auto))
        .routes(routes!(sdn::add_central))
        .routes(routes!(sdn::remove_central))
        .routes(routes!(sdn::install_chassis))
        .routes(routes!(sdn::set_lockdown))
        .routes(routes!(
            r::list_security_groups,
            security_groups::create_security_group
        ))
        .routes(routes!(
            r::get_security_group,
            security_groups::patch_security_group,
            security_groups::delete_security_group
        ))
        .routes(routes!(
            flow_watches::list_flow_watches,
            flow_watches::create_flow_watch
        ))
        .routes(routes!(
            port_mirrors::list_port_mirrors,
            port_mirrors::create_port_mirror
        ))
        .routes(routes!(
            port_mirrors::get_port_mirror,
            port_mirrors::put_port_mirror,
            port_mirrors::delete_port_mirror
        ))
        .routes(routes!(port_mirrors::list_vm_mirrors))
        .routes(routes!(flows::list_flows))
        .routes(routes!(flows::live_flows))
        .routes(routes!(flows::security_group_hits))
        .routes(routes!(security_groups::simulate_security_groups))
        .routes(routes!(security_groups::check_security_groups))
        .routes(routes!(
            flow_watches::get_flow_watch,
            flow_watches::patch_flow_watch,
            flow_watches::delete_flow_watch
        ))
        .routes(routes!(
            flow_suggestions::list_flow_suggestions,
            flow_suggestions::create_flow_suggestion
        ))
        .routes(routes!(
            flow_suggestions::get_flow_suggestion,
            flow_suggestions::patch_flow_suggestion,
            flow_suggestions::delete_flow_suggestion
        ))
        .routes(routes!(flow_suggestions::simulate_flow_suggestion))
        .routes(routes!(flow_apply::apply_flow_suggestion))
        .routes(routes!(flow_apply::enforce_flow_suggestion))
        .routes(routes!(flow_apply::flow_suggestion_manifest))
        .routes(routes!(r::list_ha_groups, ha_groups::create_ha_group))
        .routes(routes!(
            r::get_ha_group,
            ha_groups::update_ha_group,
            ha_groups::delete_ha_group
        ))
        .routes(routes!(ha_checks::preview_ha_check))
        .routes(routes!(ha_checks::observed_ha_checks))
        .routes(routes!(r::list_ha_checks, ha_checks::create_ha_check))
        .routes(routes!(
            r::get_ha_check,
            ha_checks::update_ha_check,
            ha_checks::delete_ha_check
        ))
        .routes(routes!(placement_api::get_placement))
        // HA 시뮬레이션·N+1 판정(계획 81)
        .routes(routes!(simulate_api::simulate))
        .routes(routes!(rehearsals::rehearse))
        .routes(routes!(simulate_api::get_readiness))
        .routes(routes!(ha_sim::simulate_ha))
        .routes(routes!(placement_api::list_recommendations))
        .routes(routes!(storage_balancer::get_storage_balance))
        .routes(routes!(placement_api::apply_recommendation))
        .routes(routes!(placement_preview::preview_placement_rule))
        .routes(routes!(
            r::list_placement_rules,
            placement_rules::create_placement_rule
        ))
        .routes(routes!(
            r::get_placement_rule,
            placement_rules::update_placement_rule,
            placement_rules::delete_placement_rule
        ))
        // GPU 풀·노드 그룹·클러스터 GPU 표(계획 94-7)
        .routes(routes!(r::list_gpu_pools, gpu_api::create_gpu_pool))
        .routes(routes!(
            r::get_gpu_pool,
            gpu_api::update_gpu_pool,
            gpu_api::delete_gpu_pool
        ))
        .routes(routes!(gpu_api::list_gpus))
        .routes(routes!(gpu_api::node_gpu_check))
        .routes(routes!(r::list_node_groups, node_groups::create_node_group))
        .routes(routes!(
            r::get_node_group,
            node_groups::update_node_group,
            node_groups::delete_node_group
        ))
        // 키 공급자(계획 103)
        .routes(routes!(
            r::list_key_providers,
            key_providers::create_key_provider
        ))
        .routes(routes!(key_providers::restore_key_provider))
        .routes(routes!(
            r::get_key_provider,
            key_providers::update_key_provider,
            key_providers::delete_key_provider
        ))
        .routes(routes!(key_providers::rotate_key_provider))
        .routes(routes!(metrics_history::get_gpu_history))
        .routes(routes!(metrics_history::get_vm_gpu_history))
        .routes(routes!(r::list_tasks))
        .routes(routes!(r::get_task))
        .routes(routes!(r::list_vms, vms::create_vm))
        .routes(routes!(vm_checks::check_vm))
        .routes(routes!(vm_batches::check_vm_batch))
        .routes(routes!(vm_batches::create_vm_batch))
        .routes(routes!(r::get_vm, vms::update_vm, vms::delete_vm))
        .routes(routes!(vms::vm_action))
        .routes(routes!(vms::migrate_vm))
        .routes(routes!(vms::move_vm))
        .routes(routes!(vms::cdrom_media))
        .routes(routes!(vms::set_vm_ha))
        .routes(routes!(ft_api::enable_ft, ft_api::disable_ft))
        .routes(routes!(ft_api::pause_ft))
        .routes(routes!(ft_api::resume_ft))
        .routes(routes!(ft_api::test_ft_failover))
        .routes(routes!(ft_api::take_over_ft))
        .routes(routes!(trust_placement::get_vm_trust))
        .routes(routes!(vm_disks::attach_disk))
        .routes(routes!(vm_disks::detach_disk))
        .routes(routes!(vms::replicate_vm))
        .routes(routes!(vms::convert_template, vms::untemplate_vm))
        .routes(routes!(vm_firmware::reset_firmware))
        .routes(routes!(vm_encrypt::encrypt_vm))
        .routes(routes!(vm_encrypt::decrypt_vm))
        .routes(routes!(cpu::get_vm_cpu))
        .routes(routes!(numa::get_vm_numa))
        .routes(routes!(guest::get_guest))
        .routes(routes!(guest::set_guest_password))
        .routes(routes!(guest::reinstall_guest_tools))
        .routes(routes!(guest::update_guest_tools))
        .routes(routes!(guest::list_guest_tools))
        .routes(routes!(guest::restore_caps))
        .routes(routes!(guest::guest_apply))
        .routes(routes!(vm_logs::get_vm_logs))
        .routes(routes!(metrics::get_vm_metrics))
        .routes(routes!(metrics_history::get_vm_history))
        .routes(routes!(snapshots::list_snapshots))
        .routes(routes!(
            snapshots::list_vm_snapshots,
            snapshots::create_snapshot
        ))
        .routes(routes!(snapshots::get_snapshot, snapshots::delete_snapshot))
        .routes(routes!(snapshots::revert_snapshot))
        .routes(routes!(snapshots::clone_vm))
        .routes(routes!(backups::list_backups))
        .routes(routes!(recovery_checks::recovery_points_of))
        .routes(routes!(backups::get_backup, backups::delete_backup))
        .routes(routes!(backups::create_backup))
        .routes(routes!(backups::restore_backup))
        .routes(routes!(backups::replicate_backup))
        .routes(routes!(backup_locks::lock_backup))
        .routes(routes!(backup_suspicion::dismiss_suspicion))
        .routes(routes!(backup_receive::receive_backup))
        .routes(routes!(backup_receive::put_backup_file))
        .routes(routes!(backup_receive::complete_backup))
        .routes(routes!(backup_receive::missing_chunks))
        .routes(routes!(backup_receive::put_chunk))
        .routes(routes!(backups::verify_backup))
        .routes(routes!(backups::convert_backup))
        .routes(routes!(backups::copy_backup))
        .routes(routes!(backup_api::open_backup_session))
        .routes(routes!(backup_api::open_restore_session))
        .routes(routes!(backup_api::list_backup_sessions))
        .routes(routes!(
            backup_api::get_backup_session,
            backup_api::abort_backup_session
        ))
        .routes(routes!(backup_api::data_info))
        .routes(routes!(backup_api::data_keepalive))
        .routes(routes!(backup_api::data_extents))
        .routes(routes!(backup_api::data_hashes))
        .routes(routes!(backup_api::data_firmware))
        .routes(routes!(backup_api::data_read, backup_api::data_write))
        .routes(routes!(backup_api::data_zero))
        .routes(routes!(backup_api::data_finish))
        .routes(routes!(file_restore::open_session))
        .routes(routes!(file_restore::list_sessions))
        .routes(routes!(
            file_restore::get_session,
            file_restore::close_session_route
        ))
        .routes(routes!(file_restore::list_entries))
        .routes(routes!(file_restore::stat_entry))
        .routes(routes!(file_restore::download_link))
        .routes(routes!(file_restore::download))
        .routes(routes!(file_restore::restore_to_vm))
        .routes(routes!(vms::cancel_live_restore))
        .routes(routes!(
            backup_stores::list_stores,
            backup_stores::create_store
        ))
        .routes(routes!(
            backup_stores::get_store,
            backup_stores::patch_store,
            backup_stores::delete_store
        ))
        .routes(routes!(backup_stores::gc_store))
        .routes(routes!(backup_stores::verify_store))
        .routes(routes!(backup_stores::check_store))
        .routes(routes!(backup_stores::scan_store))
        .routes(routes!(backup_stores::recover_store))
        .routes(routes!(backup_stores::take_over))
        .routes(routes!(backup_stores::export_key))
        .routes(routes!(backup_stores::escrow_key_handler))
        .routes(routes!(r::list_backup_jobs, backup_jobs::create_backup_job))
        .routes(routes!(
            r::get_backup_job,
            backup_jobs::patch_backup_job,
            backup_jobs::delete_backup_job
        ))
        .routes(routes!(backup_jobs::run_backup_job))
        .routes(routes!(backup_preview::preview_backup_job))
        .routes(routes!(r::list_vm_imports))
        .routes(routes!(r::get_vm_import, vm_imports::delete_import))
        .routes(routes!(vm_imports::run_import))
        .routes(routes!(vm_imports::upload_ova))
        .routes(routes!(vm_imports::check_ova))
        .routes(routes!(vm_imports::browse_esxi))
        .routes(routes!(vm_imports::create_esxi))
        .routes(routes!(
            vmware_sources::list_sources,
            vmware_sources::create_source
        ))
        .routes(routes!(
            vmware_sources::get_source,
            vmware_sources::patch_source,
            vmware_sources::delete_source
        ))
        .routes(routes!(vmware_sources::check_source))
        .routes(routes!(vmware_sources::source_inventory))
        // 스마트 PDU(계획 123 §9)
        .routes(routes!(pdus::list_pdus, pdus::create_pdu))
        .routes(routes!(pdus::probe_pdu))
        .routes(routes!(pdus::get_pdu, pdus::put_pdu, pdus::delete_pdu))
        .routes(routes!(pdus::test_pdu))
        // ACME 인증서(계획 73 §13)
        .routes(routes!(acme::api::list_accounts, acme::api::create_account))
        .routes(routes!(
            acme::api::get_account,
            acme::api::patch_account,
            acme::api::delete_account
        ))
        .routes(routes!(acme::api::check_account))
        .routes(routes!(acme::api::list_dns, acme::api::create_dns))
        .routes(routes!(
            acme::api::get_dns,
            acme::api::patch_dns,
            acme::api::delete_dns
        ))
        .routes(routes!(
            acme::api::list_certificates,
            acme::api::create_certificate
        ))
        .routes(routes!(
            acme::api::get_certificate,
            acme::api::patch_certificate,
            acme::api::delete_certificate
        ))
        .routes(routes!(acme::api::renew_certificate))
        .routes(routes!(
            r::list_vmware_migrations,
            vmware_migrations::create_migration
        ))
        .routes(routes!(
            r::get_vmware_migration,
            vmware_migrations::patch_migration,
            vmware_migrations::delete_migration
        ))
        .routes(routes!(vmware_migrations::preflight_migration))
        .routes(routes!(vmware_migrations::start_migration))
        .routes(routes!(vmware_migrations::pause_migration))
        .routes(routes!(vmware_migrations::resume_migration))
        .routes(routes!(vmware_migrations::cancel_migration))
        .routes(routes!(vmware_migrations::migration_report))
        .routes(routes!(vmware_migrations::retry_failed))
        .routes(routes!(vmware_migrations::list_items))
        .routes(routes!(vmware_migrations::get_item))
        .routes(routes!(vmware_migrations::retry_item))
        .routes(routes!(vmware_migrations::cancel_item))
        .routes(routes!(vmware_migrations::cutover_item))
        .routes(routes!(vmware_migrations::revert_item))
        .routes(routes!(vmware_migrations::finalize_item))
        // DR 오케스트레이션(계획 76 §3)
        .routes(routes!(r::list_dr_plans, dr::create_plan))
        .routes(routes!(r::get_dr_plan, dr::update_plan, dr::delete_plan))
        .routes(routes!(dr::plan_report))
        .routes(routes!(dr::list_runs))
        .routes(routes!(dr::get_run))
        .routes(routes!(dr::test_plan))
        .routes(routes!(dr::failover_plan))
        .routes(routes!(dr::cleanup_plan))
        .routes(routes!(dr::cancel_plan))
        .routes(routes!(dr::reprotect_plan))
        .routes(routes!(dr::fence_source))
        .routes(routes!(dr::clear_fence))
        .routes(routes!(dr::replica::list_dr_replicas))
        .routes(routes!(dr::replica::get_dr_replica))
        .routes(routes!(dr::replica::pause_dr_replica))
        .routes(routes!(dr::replica::resume_dr_replica))
        .routes(routes!(dr::replica::sync_dr_replica))
        // 복구 시험(계획 108)
        .routes(routes!(
            recovery_checks::list_checks,
            recovery_checks::create_check
        ))
        .routes(routes!(
            recovery_checks::get_check,
            recovery_checks::delete_check
        ))
        .routes(routes!(recovery_checks::cancel_check))
        .routes(routes!(recovery_checks::cleanup_check))
        .routes(routes!(recovery_checks::promote_check))
        // 랜섬웨어 자동 대응(계획 203)
        .routes(routes!(
            ransomware::list_ransomware_policies,
            ransomware::create_ransomware_policy
        ))
        .routes(routes!(
            ransomware::get_ransomware_policy,
            ransomware::update_ransomware_policy,
            ransomware::delete_ransomware_policy
        ))
        .routes(routes!(ransomware::list_ransomware_watch))
        .routes(routes!(r::list_ransomware_incidents))
        .routes(routes!(r::get_ransomware_incident))
        .routes(routes!(ransomware::contain_ransomware_incident))
        .routes(routes!(ransomware::release_ransomware_incident))
        .routes(routes!(ransomware::close_ransomware_incident))
        .routes(routes!(
            remediations::list_remediation_policies,
            remediations::create_remediation_policy
        ))
        .routes(routes!(
            remediations::get_remediation_policy,
            remediations::update_remediation_policy,
            remediations::delete_remediation_policy
        ))
        .routes(routes!(remediations::list_remediations))
        .routes(routes!(remediations::get_remediation))
        .routes(routes!(remediations::preview_remediation))
        .routes(routes!(remediations::approve_remediation))
        .routes(routes!(remediations::reject_remediation))
        // 복구 증명(계획 202)
        .routes(routes!(
            recovery_proofs::list_proofs,
            recovery_proofs::create_proof
        ))
        .routes(routes!(
            recovery_proofs::get_proof,
            recovery_proofs::update_proof,
            recovery_proofs::delete_proof
        ))
        .routes(routes!(recovery_proofs::run_proof))
        .routes(routes!(recovery_proofs::proof_coverage))
        .routes(routes!(recovery_proofs::list_proof_reports))
        .routes(routes!(recovery_proofs::get_proof_report))
        .routes(routes!(vm_exports::export_vm))
        .routes(routes!(r::list_vm_exports))
        .routes(routes!(r::get_vm_export, vm_exports::delete_export))
        .routes(routes!(vm_exports::export_download_link))
        .routes(routes!(vm_exports::download_export))
        .routes(routes!(r::list_volumes, volumes::create_volume))
        .routes(routes!(volumes::import_volume))
        .routes(routes!(volumes::check_import_volume))
        .routes(routes!(pool_import::import_pool_file))
        .routes(routes!(pool_import::list_import_files))
        .routes(routes!(volumes::download_volume))
        .routes(routes!(uploads::list_uploads, uploads::create_upload))
        .routes(routes!(
            uploads::get_upload,
            uploads::put_upload_chunk,
            uploads::delete_upload
        ))
        .routes(routes!(uploads::complete_upload))
        .routes(routes!(r::get_volume, volumes::delete_volume))
        .routes(routes!(volumes::resize_volume))
        .routes(routes!(volumes::flatten_volume))
        .routes(routes!(volumes::reclaim_volume))
        .routes(routes!(volumes::set_volume_role))
        .routes(routes!(disk_move::move_volume))
        .routes(routes!(disk_move::preview_move))
        .routes(routes!(disk_move::cancel_task))
        .routes(routes!(shared_disks::set_volume_shared))
        .routes(routes!(
            r::list_volume_snapshots,
            volume_snapshots::create_volume_snapshot
        ))
        .routes(routes!(
            r::get_volume_snapshot,
            volume_snapshots::delete_volume_snapshot
        ))
        .routes(routes!(images::list_catalog, images::add_catalog_image))
        .routes(routes!(images::remove_catalog_image))
        .routes(routes!(images::catalog_reachability))
        .routes(routes!(images::download_catalog_image))
        .routes(routes!(containers::create_container))
        .routes(routes!(console::console))
        .routes(routes!(watch::watch))
        .routes(routes!(audit::list_audit))
        .routes(routes!(audit::verify_audit))
        .routes(routes!(folders::list_folders, folders::create_folder))
        .routes(routes!(
            folders::get_folder,
            folders::patch_folder,
            folders::delete_folder
        ))
        .routes(routes!(folders::move_members))
        .routes(routes!(inventory::folder_counts))
        .routes(routes!(inventory::folder_contents))
        .routes(routes!(inventory::inventory_search))
        .routes(routes!(principals::list_principals))
        .routes(routes!(quota::folder_usage))
        .routes(routes!(
            permissions::list_access_roles,
            permissions::create_access_role
        ))
        .routes(routes!(
            permissions::get_access_role,
            permissions::update_access_role,
            permissions::delete_access_role
        ))
        .routes(routes!(permissions::list_groups, permissions::create_group))
        .routes(routes!(
            permissions::get_group,
            permissions::update_group,
            permissions::delete_group
        ))
        .routes(routes!(permissions::list_grants, permissions::create_grant))
        .routes(routes!(permissions::get_grant, permissions::delete_grant))
        .routes(routes!(permissions::my_permissions))
        .routes(routes!(permissions::effective_permissions))
        .routes(routes!(permissions::who_permissions))
        .routes(routes!(declarative::apply))
        .routes(routes!(declarative::list_manifests))
        .routes(routes!(
            declarative::get_manifest,
            declarative::delete_manifest
        ))
        .routes(routes!(declarative::list_apply_sets))
        .routes(routes!(
            declarative::get_apply_set,
            declarative::delete_apply_set
        ))
        .routes(routes!(drift::adopt))
        .routes(routes!(history::timeline))
        .routes(routes!(history::restore_point))
        .routes(routes!(history::resource_history))
        .routes(routes!(history::history_row))
        .routes(routes!(history::restore_one))
        // 사용량 계량(계획 87-4)
        .routes(routes!(usage::usage_vms))
        .routes(routes!(usage::usage_vm))
        .routes(routes!(usage::usage_folders))
        .routes(routes!(usage::usage_volumes))
        .routes(routes!(usage::usage_export))
        .routes(routes!(usage::ledger::usage_ledger))
        // 여러 클러스터 한 화면 — 회원 쪽(계획 90-1)
        .routes(routes!(fleet::fleet_summary))
        .routes(routes!(fleet::fleet_inventory))
        // 여러 클러스터 한 화면 — 허브 쪽(계획 90-2)
        .routes(routes!(fleet::fleet_overview))
        .routes(routes!(fleet::fleet_cluster))
        .routes(routes!(fleet::fleet_search))
        .routes(routes!(fleet::fleet_moves))
        .routes(routes!(fleet_move::resolve_fleet_migrate))
        // 클러스터 사이 옮기기(계획 90-5): 받는 쪽 예약·원본 쪽 미리 보기
        .merge(fleet_incoming::routes(OpenApiRouter::new()))
}

/// API 문서. 라우터와 같은 정의에서 만들므로 경로가 어긋나지 않는다.
pub fn openapi() -> utoipa::openapi::OpenApi {
    api_parts().1
}

/// [`api_parts`]가 쓰는 스레드의 스택(16 MiB)
const API_STACK: usize = 16 << 20;

/// 라우트 표와 API 문서. 경로·스키마가 많아 만들 때 디버그 빌드에서 스택을 많이 쓰므로(계획 66 스테이지 1에서 2 MiB 시험
/// 스레드가 넘쳤다) 넉넉한 스택의 스레드에서 만든다.
fn api_parts() -> (Router<Arc<AppState>>, utoipa::openapi::OpenApi) {
    std::thread::Builder::new()
        .name("orbivisor-api-routes".into())
        .stack_size(API_STACK)
        .spawn(|| api().split_for_parts())
        .expect("spawn the API route builder thread")
        .join()
        .expect("building the API routes panicked")
}

/// `/api/v1` 아래의 API와 인증 없이 읽는 `/api/v1/openapi.json`
pub fn router(state: Arc<AppState>) -> Router {
    let (api, doc) = api_parts();
    let doc = Arc::new(doc);
    // 라우트가 맞은 요청만 경로표대로 권한을 보고(계획 62), 감사 로그에 적는다(라우트 템플릿이 동작 이름이다).
    // 감사가 바깥이라 권한 거절(403·404)도 적는다.
    let api = api
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            authz_routes::layer,
        ))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            audit::layer,
        ))
        .route(
            "/openapi.json",
            get(move || {
                let doc = doc.clone();
                async move { axum::Json(doc.as_ref().clone()) }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            revision::layer,
        ))
        // 두 이름의 세션 쿠키 값이 다르면 고른 쪽으로 새 이름을 맞춘다(계획 74 리뷰 2, 다음 판에서 뺌).
        .layer(axum::middleware::from_fn(auth::resync_session_cookie));
    // 믿는 프록시의 헤더와 허용 출처(CORS)는 라우트를 찾기 전에 본다(preflight는 라우트가 없다).
    let router = Router::new()
        .nest("/api/v1", api)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            proxy::layer,
        ))
        .with_state(state.clone());
    // 도우미의 도구가 이 라우터를 그 사용자의 주체로 부른다(계획 84 §5.2 — 경로표·처리기 검사가 REST와 한 길).
    state.ai.attach(&state, router.clone());
    router
}
