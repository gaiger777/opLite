use clap::Parser;
use orbivisor_types::audit_sign::LineSigner;
use orbivisor_types::recovery_proof::ProofLevel;
use orbivisor_types::recovery_proof::report::ReportBody;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use uuid::Uuid;

use super::*;
use crate::client::fingerprint;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: RecoveryProofCmd,
}

fn opts(args: &str) -> ProofOpts {
    let words = format!("x set nightly {args}");
    match Cli::parse_from(words.split_whitespace()).cmd {
        RecoveryProofCmd::Set { opts, .. } => opts,
        _ => unreachable!(),
    }
}

/// 지정한 값만 바꾸고 나머지는 그대로 둔다.
#[test]
fn set_changes_only_the_given_values() {
    let mut spec = json!({
        "vms": { "all": true }, "schedule": { "at": "03:00", "days": ["mon"] }, "pool": "local",
        "per_run": 10, "enabled": true,
    });
    opts("--at 04:30 --level app --network lan=iso --target-rto 600 --enabled false")
        .apply(&mut spec);
    assert_eq!(
        spec,
        json!({
            "vms": { "all": true }, "schedule": { "at": "04:30", "days": ["mon"] }, "pool": "local",
            "per_run": 10, "enabled": false, "level": "app", "networks": { "lan": "iso" },
            "target_rto_secs": 600,
        })
    );
    opts("--vm web --vm db").apply(&mut spec);
    assert_eq!(spec["vms"], json!({ "names": ["web", "db"] }));
}

/// CA와 그 CA가 낸 노드 키로 서명한 보고서
struct Signer {
    ca: String,
    signer: LineSigner,
}

fn signer() -> Signer {
    let key = KeyPair::generate().unwrap();
    let mut p = CertificateParams::default();
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    p.distinguished_name.push(DnType::CommonName, "prod");
    let ca = p.self_signed(&key).unwrap().pem();
    let issuer = Issuer::new(p, key);
    let node = KeyPair::generate().unwrap();
    let mut p = CertificateParams::default();
    p.distinguished_name
        .push(DnType::CommonName, Uuid::now_v7().to_string());
    let cert = p.signed_by(&node, &issuer).unwrap().pem();
    let signer = LineSigner::new(&node.serialize_pem(), &cert).unwrap();
    Signer { ca, signer }
}

/// 보고서 파일을 쓴다 → (길, 본문의 해시)
fn write(dir: &Path, s: &Signer, number: u64, previous: Option<String>) -> (PathBuf, String) {
    let body = ReportBody {
        schema: ReportBody::SCHEMA,
        cluster_id: "c1".into(),
        cluster: "prod\u{1b}[2J".into(),
        version: "0.1.65".into(),
        proof: Uuid::from_u128(7),
        proof_name: "nightly".into(),
        number,
        previous,
        started_at: 1_798_800_000,
        finished_at: 1_798_800_600,
        level: ProofLevel::Auto,
        max_age_days: 30,
        target_rto_secs: None,
        covered: 3,
        items: vec![],
        overdue: vec!["db".into()],
    };
    let (signed, hash) = body.sign(&s.signer, &s.ca).unwrap();
    let path = dir.join(format!("{number}.json"));
    std::fs::write(&path, serde_json::to_vec(&signed).unwrap()).unwrap();
    (path, hash)
}

fn check(files: &[&PathBuf], ca: Option<&Path>) -> (bool, String) {
    let files: Vec<PathBuf> = files.iter().map(|f| (*f).clone()).collect();
    let mut out = Vec::new();
    let ok = verify(&files, ca, &mut out).is_ok();
    (ok, String::from_utf8(out).unwrap())
}

#[test]
fn verify_needs_no_server_and_shows_what_is_wrong() {
    let dir = tempfile::tempdir().unwrap();
    let s = signer();
    let ca = dir.path().join("ca.pem");
    std::fs::write(&ca, &s.ca).unwrap();
    let (one, hash) = write(dir.path(), &s, 1, None);
    let (two, hash) = write(dir.path(), &s, 2, Some(hash));
    let (three, _) = write(dir.path(), &s, 3, Some(hash));

    let (ok, text) = check(&[&one, &two, &three], Some(&ca));
    assert!(ok, "{text}");
    assert!(
        text.contains("report 2 of nightly in cluster prod[2J"),
        "{text}"
    );
    assert!(text.contains("overdue: db"), "{text}");
    assert!(!text.contains('\u{1b}') && !text.contains("fingerprint"));
    // CA를 주지 않으면 무엇을 확인하지 못했는지 알린다.
    let (ok, text) = check(&[&one], None);
    assert!(ok && text.contains(&fingerprint(&s.ca).unwrap()), "{text}");

    let (ok, text) = check(&[&one, &three], Some(&ca));
    assert!(!ok && text.contains("reports 2 to 2 are missing"), "{text}");

    let mut file: Value = serde_json::from_slice(&std::fs::read(&two).unwrap()).unwrap();
    file["payload"] = json!("e30=");
    std::fs::write(&two, file.to_string()).unwrap();
    let (ok, text) = check(&[&two], Some(&ca));
    assert!(!ok && text.contains("the report was changed"), "{text}");

    // 파일 속의 이름은 단말을 움직이지 못한다.
    file["\r\u{1b}[2Ksignature ok"] = json!(1);
    std::fs::write(&two, file.to_string()).unwrap();
    let (ok, text) = check(&[&two], Some(&ca));
    assert!(!ok && text.contains("NOT VALID"), "{text}");
    assert!(!text.contains('\u{1b}') && !text.contains('\r'), "{text:?}");

    // 다른 클러스터가 만든 보고서
    let (forged, _) = write(dir.path(), &signer(), 9, None);
    assert!(check(&[&forged], None).0);
    assert!(!check(&[&forged], Some(&ca)).0);
}

#[tokio::test]
async fn coverage_and_reports_are_listed() {
    let (client, seen) = crate::fake_api::fake_api(|_, path| {
        if path.ends_with("/coverage") {
            return (200, json!({ "proven": 1, "overdue": 1, "missing": ["gone"], "vms": [
                { "vm": "v1", "name": "db", "overdue": true,
                  "last": { "result": "no-point", "at": 1, "detail": "the VM has no backup" } },
                { "vm": "v2", "name": "web", "overdue": false,
                  "proven": { "at": 1_798_800_000, "point_at": 1, "level": "app", "secs": 95 },
                  "last": { "result": "proven", "at": 1, "detail": "ok" } },
            ] }));
        }
        (200, json!([{ "number": 2, "finished_at": 1_798_800_600, "proven": 1, "failed": 0, "no_point": 1, "skipped": 0 }]))
    })
    .await;
    let mut out = Vec::new();
    for cmd in [
        RecoveryProofCmd::Get {
            proof: "nightly".into(),
        },
        RecoveryProofCmd::Reports {
            proof: "nightly".into(),
        },
    ] {
        recovery_proof(&client, cmd, false, &mut out).await.unwrap();
    }
    let text = String::from_utf8(out).unwrap();
    for want in [
        "2 VMs: 1 proven, 1 overdue",
        "the VM has no backup",
        "never",
        "no VM named gone",
        "NO BACKUP",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    assert_eq!(seen.lock().unwrap().len(), 2);
}
