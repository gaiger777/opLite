//! `orbivisord check-state`(계획 179): 지금 판이 표준 입력으로 준 상태를 **이 바이너리의** 자료형으로 읽어 보고, 읽지 못하는 기록과 다시 쓰면
//! 잃을 칸을 표준 출력에 JSON으로 답한다. 앞 판으로 내려가기 전에 그 판의 바이너리로 돌린다. 상태에는 비밀이 있으므로 답에도 오류에도 값을
//! 싣지 않고, 디스크에 쓰지 않으며, 읽기 전에 권한과 네트워크를 버린다.

use std::io::{BufRead, Write};

use anyhow::Context;
use orbivisor_types as types;
use orbivisor_types::resource::{Kind, Resource, ResourceSpec};
use orbivisor_types::state_check::{
    CHECK_FORMAT, CheckItem, LocalFile, MAX_REPORTED, StateProblem, StateProblemLevel, StateReport,
    lost_paths, rewrite, safe_reason,
};
use serde_json::{Result, Value};
use uuid::Uuid;

use crate::data_format::DATA_FORMAT;

pub fn run() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    drop_privileges().context("cannot drop privileges")?;
    let report = check(std::io::stdin().lock()).context("cannot read the state")?;
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &report)?;
    Ok(out.flush()?)
}

/// 메모리가 모자라면 손님 VM보다 이 확인이 먼저 죽게 하고(데몬에서 물려받은 점수는 가장 늦게 죽는 쪽이다), 죽어도 상태가 든 메모리를 디스크에
/// 남기지 않는다. root로 떴으면 빈 네트워크 이름 공간에서 권한 없는 사용자가 된다. 되돌릴 수 없다.
#[cfg(target_os = "linux")]
fn drop_privileges() -> std::io::Result<()> {
    const NOBODY: libc::id_t = 65534;
    std::fs::write("/proc/self/oom_score_adj", "1000")?;
    let none = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: 부르는 동안 살아 있는 값의 포인터다.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: 포인터를 넘기지 않는(그룹 목록은 비움) 시스템 호출이고, 다른 스레드가 뜨기 전이다.
    let done = unsafe {
        libc::geteuid() != 0
            || (libc::unshare(libc::CLONE_NEWNET) == 0
                && libc::setgroups(0, std::ptr::null()) == 0
                && libc::setresgid(NOBODY, NOBODY, NOBODY) == 0
                && libc::setresuid(NOBODY, NOBODY, NOBODY) == 0)
    };
    // 가변 인자라 커널이 읽는 너비(unsigned long)로 넘긴다.
    let (on, off): (libc::c_ulong, libc::c_ulong) = (1, 0);
    // SAFETY: 위와 같다.
    if done && unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, on, off, off, off) } == 0 {
        return Ok(());
    }
    Err(std::io::Error::last_os_error())
}

fn check(input: impl BufRead) -> std::io::Result<StateReport> {
    let mut report = StateReport {
        format: CHECK_FORMAT,
        version: types::version::BUILD.into(),
        data_format: DATA_FORMAT,
        schema_version: orbivisor_cluster::store::SCHEMA_VERSION,
        features: types::node::FEATURES
            .iter()
            .map(|f| f.to_string())
            .collect(),
        ..Default::default()
    };
    for (n, line) in input.split(b'\n').enumerate() {
        let line = line?;
        let found = match serde_json::from_slice(&line) {
            Ok(CheckItem::Head {
                format,
                data_format,
                schema_version,
            }) => head(format, data_format, schema_version),
            Ok(item) => {
                report.checked += 1;
                one_item(item)
            }
            Err(e) => {
                report.checked += 1;
                Some(unreadable(
                    "input",
                    &format!("line {}", n + 1),
                    None,
                    &e.to_string(),
                ))
            }
        };
        report.problems.extend(found);
    }
    report.cap(MAX_REPORTED);
    Ok(report)
}

/// 이 판이 아는 것보다 새 형식
fn head(format: u32, data_format: u32, schema_version: u32) -> Option<StateProblem> {
    let newer = [
        ("check", format, CHECK_FORMAT),
        ("data", data_format, DATA_FORMAT),
        (
            "schema",
            schema_version,
            orbivisor_cluster::store::SCHEMA_VERSION,
        ),
    ];
    let (name, found, known) = newer.into_iter().find(|(_, found, known)| found > known)?;
    Some(StateProblem {
        reason: format!("format {found} is newer than {known}"),
        ..unreadable("data-format", name, None, "")
    })
}

fn one_item(item: CheckItem) -> Option<StateProblem> {
    let (what, name, id, input, output) = match item {
        CheckItem::Head { .. } => return None,
        CheckItem::Object { kind, resource } => {
            let text = |k: &str| resource.get(k).and_then(Value::as_str).unwrap_or_default();
            let (name, id) = (text("name").to_string(), Uuid::parse_str(text("id")).ok());
            let output = rewrite::<Kind>(&Value::String(kind.clone()))
                .and_then(serde_json::from_value)
                .and_then(|k| object(k, &resource));
            (kind, name, id, resource, output)
        }
        CheckItem::History { row } => {
            let output = orbivisor_cluster::recheck::history_row(&row);
            let name = row.get(2).map(Value::to_string).unwrap_or_default();
            ("history".into(), name, None, row, output)
        }
        CheckItem::Log { index, entry } => {
            let output = orbivisor_cluster::recheck::log_entry(&entry);
            ("raft-log".into(), index.to_string(), None, entry, output)
        }
        CheckItem::Config { text } => {
            let e = toml::from_str::<crate::config::Config>(&text).err()?;
            return Some(unreadable("config", "orbivisord.toml", None, e.message()));
        }
        CheckItem::File { file, owner, body } => {
            let output = local(file, &body);
            let id = Uuid::parse_str(&owner).ok();
            (file.as_str().into(), owner, id, body, output)
        }
    };
    match output {
        Err(e) => Some(unreadable(&what, &name, id, &e.to_string())),
        Ok(output) => {
            let paths = lost_paths(&input, &output);
            (!paths.is_empty()).then(|| StateProblem {
                level: StateProblemLevel::Lossy,
                what,
                name,
                id,
                paths,
                reason: String::new(),
            })
        }
    }
}

fn unreadable(what: &str, name: &str, id: Option<Uuid>, error: &str) -> StateProblem {
    StateProblem {
        level: StateProblemLevel::Unreadable,
        what: what.into(),
        name: name.into(),
        id,
        paths: Vec::new(),
        reason: safe_reason(error),
    }
}

fn local(file: LocalFile, body: &Value) -> Result<Value> {
    use orbivisor_cluster::twonode::PromoteMark;
    match file {
        LocalFile::FtSeat => rewrite::<orbivisor_driver::qemu::ft::FtSeat>(body),
        LocalFile::Container => rewrite::<orbivisor_driver::container::Launch>(body),
        LocalFile::LiveRestore => rewrite::<Vec<orbivisor_driver::LiveRestoreDisk>>(body),
        LocalFile::Replica => rewrite::<orbivisor_reconciler::replicas::ReplicaRecord>(body),
        LocalFile::Promote | LocalFile::Promoted => rewrite::<PromoteMark>(body),
        LocalFile::MeteringOpen => crate::metering::collector::recheck(body),
        LocalFile::Hardware => rewrite::<types::vm::RunningHardware>(body),
        LocalFile::Confidential => rewrite::<types::cvm::VmConfidentialStatus>(body),
        LocalFile::DiskMove => orbivisor_driver::qemu::recheck_disk_move(body),
        LocalFile::Pinning => rewrite::<types::runtime::RuntimePinning>(body),
        LocalFile::Lockdown => crate::lockdown::recheck(body),
        LocalFile::MigrationDisks => orbivisor_api::recheck_disk_record(body),
        LocalFile::ContainerEnded => rewrite::<orbivisor_driver::container::Ended>(body),
    }
}

/// 새 종류를 더하면 여기서 컴파일이 실패해야 한다: `_` 팔을 두지 않는다.
fn object(kind: Kind, v: &Value) -> Result<Value> {
    fn one<S: ResourceSpec>(v: &Value) -> Result<Value> {
        rewrite::<Resource<S, S::Status>>(v)
    }
    match kind {
        Kind::Vm => one::<types::vm::VmSpec>(v),
        Kind::StoragePool => one::<types::storage::StoragePoolSpec>(v),
        Kind::Volume => one::<types::storage::VolumeSpec>(v),
        Kind::Node => one::<types::node::NodeSpec>(v),
        Kind::Task => one::<types::task::TaskSpec>(v),
        Kind::User => one::<types::auth::UserSpec>(v),
        Kind::ApiToken => one::<types::auth::ApiTokenSpec>(v),
        Kind::Cluster => one::<types::cluster::ClusterSpec>(v),
        Kind::JoinToken => one::<types::cluster::JoinTokenSpec>(v),
        Kind::Network => one::<types::network::NetworkSpec>(v),
        Kind::Snapshot => one::<types::snapshot::SnapshotSpec>(v),
        Kind::SecurityGroup => one::<types::security_group::SecurityGroupSpec>(v),
        Kind::Backup => one::<types::backup::BackupSpec>(v),
        Kind::BackupJob => one::<types::backup_job::BackupJobSpec>(v),
        Kind::VmImport => one::<types::vm_import::VmImportSpec>(v),
        Kind::Settings => one::<types::settings::SettingsSpec>(v),
        Kind::Realm => one::<types::realm::RealmSpec>(v),
        Kind::Remote => one::<types::remote::RemoteSpec>(v),
        Kind::Session => one::<types::auth::SessionSpec>(v),
        Kind::VipHolder => one::<types::vip::VipHolderSpec>(v),
        Kind::HaGroup => one::<types::placement::HaGroupSpec>(v),
        Kind::PlacementRule => one::<types::placement::PlacementRuleSpec>(v),
        Kind::NodeFence => one::<types::fence::NodeFenceSpec>(v),
        Kind::HaCheck => one::<types::ha_check::HaCheckSpec>(v),
        Kind::Ceph => one::<types::ceph::CephSpec>(v),
        Kind::AlertRule => one::<types::alert::AlertRuleSpec>(v),
        Kind::NotificationTarget => one::<types::alert::NotificationTargetSpec>(v),
        Kind::Folder => one::<types::folder::FolderSpec>(v),
        Kind::Grant => one::<types::authz::GrantSpec>(v),
        Kind::AccessRole => one::<types::authz::AccessRoleSpec>(v),
        Kind::Group => one::<types::authz::GroupSpec>(v),
        Kind::TwoFactor => one::<types::two_factor::TwoFactorSpec>(v),
        Kind::CpuCatalog => one::<types::cpu::CpuCatalogSpec>(v),
        Kind::Sdn => one::<types::sdn::SdnSpec>(v),
        Kind::Router => one::<types::router::RouterSpec>(v),
        Kind::FloatingIp => one::<types::floating_ip::FloatingIpSpec>(v),
        Kind::LoadBalancer => one::<types::load_balancer::LoadBalancerSpec>(v),
        Kind::TlsCertificate => one::<types::tls_certificate::TlsCertificateSpec>(v),
        Kind::NetworkMigration => one::<types::network_migration::NetworkMigrationSpec>(v),
        Kind::BackupStore => one::<types::backup_store::BackupStoreSpec>(v),
        Kind::VmwareSource => one::<types::vmware::VmwareSourceSpec>(v),
        Kind::VmwareMigration => one::<types::vmware::VmwareMigrationSpec>(v),
        Kind::VmwareVm => one::<types::vmware::VmwareVmSpec>(v),
        Kind::VmExport => one::<types::vm_export::VmExportSpec>(v),
        Kind::ApplySet => one::<types::apply_set::ApplySetSpec>(v),
        Kind::AcmeAccount => one::<types::acme::AcmeAccountSpec>(v),
        Kind::AcmeDns => one::<types::acme::AcmeDnsSpec>(v),
        Kind::Certificate => one::<types::acme::CertificateSpec>(v),
        Kind::RecoveryPlan => one::<types::dr::RecoveryPlanSpec>(v),
        Kind::DrRun => one::<types::dr::DrRunSpec>(v),
        Kind::VmReplica => one::<types::dr::replica::VmReplicaSpec>(v),
        Kind::RecoveryProof => one::<types::recovery_proof::RecoveryProofSpec>(v),
        Kind::RecoveryReport => one::<types::recovery_proof::report::RecoveryReportSpec>(v),
        Kind::RansomwarePolicy => one::<types::ransomware::RansomwarePolicySpec>(v),
        Kind::RansomwareIncident => one::<types::ransomware::RansomwareIncidentSpec>(v),
        Kind::RemediationPolicy => one::<types::remediation::RemediationPolicySpec>(v),
        Kind::Remediation => one::<types::remediation::RemediationSpec>(v),
        Kind::NodeHardware => one::<types::node_hardware::NodeHardwareSpec>(v),
        Kind::AiAssistant => one::<types::ai::AiAssistantSpec>(v),
        Kind::VolumeSnapshot => one::<types::storage::VolumeSnapshotSpec>(v),
        Kind::FlowWatch => one::<types::flow_watch::FlowWatchSpec>(v),
        Kind::PortMirror => one::<types::port_mirror::PortMirrorSpec>(v),
        Kind::FlowSuggestion => one::<types::flow_suggestion::FlowSuggestionSpec>(v),
        Kind::NodePower => one::<types::dpm::NodePowerSpec>(v),
        Kind::GpuPool => one::<types::gpu::pool::GpuPoolSpec>(v),
        Kind::NodeGroup => one::<types::gpu::group::NodeGroupSpec>(v),
        Kind::KeyProvider => one::<types::key_provider::KeyProviderSpec>(v),
        Kind::NodeTrust => one::<types::host_trust::NodeTrustSpec>(v),
        Kind::NetworkZone => one::<types::network_zone::NetworkZoneSpec>(v),
        Kind::RecoveryCheck => one::<types::recovery_check::RecoveryCheckSpec>(v),
        Kind::AlertSilence => one::<types::alert::silence::AlertSilenceSpec>(v),
        Kind::ClusterUpgrade => one::<types::upgrade::ClusterUpgradeSpec>(v),
        Kind::Pdu => one::<types::pdu::PduSpec>(v),
        Kind::Advisories => one::<types::advisory::AdvisoriesSpec>(v),
        Kind::StateBackup => one::<types::state_backup::StateBackupSpec>(v),
        Kind::UpdateBundle => one::<types::update_bundle::UpdateBundleSpec>(v),
        Kind::UserPrefs => one::<types::user_prefs::UserPrefsSpec>(v),
        Kind::CaRequest => one::<types::ca::CaRequestSpec>(v),
        Kind::ScimGroup => one::<types::auth::ScimGroupSpec>(v),
        Kind::SharedFolder => one::<types::share::ShareSpec>(v),
        Kind::S3Bucket => one::<types::bucket::BucketSpec>(v),
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::vm::VmSpec;
    use serde_json::json;

    use super::*;

    fn run(items: &[Value]) -> StateReport {
        let mut text = Vec::new();
        for i in items {
            writeln!(text, "{i}").unwrap();
        }
        check(&text[..]).unwrap()
    }

    fn only(items: &[Value]) -> StateProblem {
        let mut r = run(items);
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        r.problems.remove(0)
    }

    fn vm() -> Value {
        let spec: VmSpec = serde_json::from_value(json!({
            "cpu": {"cores": 1}, "memory_mib": 512, "machine": "virt", "disks": [], "nics": [],
        }))
        .unwrap();
        serde_json::to_value(types::vm::Vm::new("web", spec)).unwrap()
    }

    fn task(op: Value) -> Value {
        json!({"id": Uuid::nil(), "name": "t", "revision": 1,
            "spec": {"op": op, "target": Uuid::nil(), "node": Uuid::nil()}, "status": {}})
    }

    fn object(kind: &str, resource: Value) -> Value {
        json!({"object": {"kind": kind, "resource": resource}})
    }

    fn log(payload: Value) -> Value {
        let id = json!({"leader_id": {"term": 1, "node_id": Uuid::nil()}, "index": 7});
        json!({"log": {"index": 7, "entry": {"log_id": id, "payload": payload}}})
    }

    #[test]
    fn known_state_has_no_problems() {
        let head = json!({"head": {"format": 1, "data_format": DATA_FORMAT, "schema_version": 1}});
        let create = json!({"Normal": {"op": "nothing"}});
        assert!(!run(&[log(create)]).problems.is_empty());
        let r = run(&[
            head,
            object("vm", vm()),
            log(json!("Blank")),
            json!({"history": {"row": ["vm", Uuid::nil(), 3, 4, "eA=="]}}),
            json!({"config": {"text": "name = \"n\"\naddress = \"h\""}}),
        ]);
        assert_eq!((r.problems, r.checked), (vec![], 4));
        assert!(r.features.iter().any(|f| f == types::node::VM_FT));
    }

    #[test]
    fn an_unknown_kind_is_unreadable() {
        let p = only(&[object("future-thing", json!({"name": "x", "spec": {}}))]);
        assert_eq!(p.level, StateProblemLevel::Unreadable);
        assert_eq!((&*p.what, &*p.name), ("future-thing", "x"));
    }

    #[test]
    fn an_unknown_variant_is_unreadable() {
        let p = only(&[object("task", task(json!({"kind": "future-op"})))]);
        assert_eq!(p.level, StateProblemLevel::Unreadable);
        assert_eq!(p.reason, "unknown variant `future-op`");
    }

    #[test]
    fn an_unknown_field_is_lossy() {
        let mut vm = vm();
        vm["status"]["future"] = json!(1);
        let p = only(&[object("vm", vm.clone())]);
        assert_eq!(p.level, StateProblemLevel::Lossy);
        assert_eq!(p.paths, ["status.future"]);
        assert_eq!(p.id.unwrap().to_string(), vm["id"]);
    }

    #[test]
    fn an_unknown_log_command_is_unreadable() {
        let p = only(&[log(json!({"Normal": {"future-command": {}}}))]);
        assert_eq!(
            (p.level, &*p.what, &*p.name),
            (StateProblemLevel::Unreadable, "raft-log", "7")
        );
    }

    #[test]
    fn a_newer_data_format_is_unreadable() {
        for (key, name) in [
            ("format", "check"),
            ("data_format", "data"),
            ("schema_version", "schema"),
        ] {
            let mut head = json!({"head": {"format": 1, "data_format": 1, "schema_version": 1}});
            head["head"][key] = json!(99);
            let p = only(&[head]);
            assert_eq!((&*p.what, &*p.name), ("data-format", name));
            assert_eq!(p.reason, "format 99 is newer than 1");
        }
    }

    #[test]
    fn an_unknown_config_section_names_the_section_only() {
        let text = "name = \"n\"\naddress = \"h\"\n[future]\npassword = \"hunter2\"";
        let p = only(&[json!({"config": {"text": text}})]);
        assert_eq!((&*p.what, &*p.reason), ("config", "unknown field `future`"));
    }

    #[test]
    fn a_future_file_body_is_unreadable() {
        for file in LocalFile::ALL {
            let p = only(&[json!({"file": {"file": file, "owner": "x", "body": "hunter2"}})]);
            assert_eq!(
                (p.level, &*p.what),
                (StateProblemLevel::Unreadable, file.as_str())
            );
            assert!(!serde_json::to_string(&p).unwrap().contains("hunter2"));
        }
    }

    #[test]
    fn a_line_nobody_knows_is_unreadable() {
        let p = only(&[json!({"future": {}})]);
        assert_eq!(
            (&*p.what, &*p.name, &*p.reason),
            ("input", "line 1", "unknown variant `future`")
        );
    }
}
