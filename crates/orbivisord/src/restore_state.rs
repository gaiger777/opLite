//! `orbivisord restore-state`(계획 143-3): 클러스터 상태 백업(`.osb`)에서 클러스터를 이 노드 하나로 되살린다. 데몬이 멈춘
//! 노드에서 root로 돈다.
//!
//! 순서: 복구 키로 풀고 머리·SHA-256·스키마 판을 확인 → 이 노드가 누구인지 정함(백업 안의 노드, 또는 `--as <이름>`으로
//! 새 하드웨어가 맡음) → 옆 파일(`cluster.redb.restoring`)에 새 저장소를 만들고 이 노드 하나만 투표 멤버로, 복구 보류를
//! 켬 → (여기까지는 지금 저장소를 건드리지 않는다) → 지금 저장소를 옆 사본으로 베끼고, 백업 안 CA로 낸 새 노드 인증서를
//! `pki.restoring`에 다 써 둔 뒤 지금 `pki`를 옆으로 밀고 새것을 들이고, `--as`면 `node-id`를 바꾸고, 마지막에 새 저장소를
//! `cluster.redb`로 이름 바꾼다. 마지막 이름 바꾸기 전에 실패하면 옛 `pki`·`node-id`를 되돌린다(옛 저장소에 새 인증서가 남지
//! 않게).
//!
//! 복구 키는 파일이나 표준 입력으로만 받는다(명령 줄 인자는 `ps`·셸 기록에 남는다). 내장 키 공급자의 KEK는 백업에 없다 —
//! 암호화 디스크가 있으면 키 공급자 복구를 따로 하라고 알린다.

use std::io::{BufRead, IsTerminal, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use openraft::{CommittedLeaderId, LogId, SnapshotMeta};
use orbivisor_cluster::restore::{check_schema, objects, restore_fresh};
use orbivisor_cluster::types::{NodeId, OrbNode, RawResource};
use orbivisor_peer::pki::lock::{RecoveryCode, unlock};
use orbivisor_peer::pki::{ClusterCa, NodeTls, PKI_DIR, node_key_and_csr};
use orbivisor_store::crypto::MasterKey;
use orbivisor_store::state_file::{self, StateFile, StateFileHeader};
use orbivisor_types::ca::LockedCaKey;
use orbivisor_types::cluster::{ClusterSpec, RestoreHold};
use orbivisor_types::disk_key::Kek;
use orbivisor_types::resource::Kind;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::bootstrap::NODE_ID_FILE;
use crate::member::cluster_dir_of;

/// 새 저장소를 다 만들기 전에 두는 옆 파일
const STAGING: &str = "cluster.redb.restoring";

/// 복구 요청(풀기 전의 파일 바이트와 키)
pub(crate) struct Request {
    pub bytes: Vec<u8>,
    /// 감사·보류에 남길 파일 이름(경로의 마지막 조각 또는 S3 키)
    pub file: String,
    pub key: MasterKey,
    /// 백업의 CA 키가 잠겼을 때만 부른다(계획 171).
    pub code: Box<dyn FnOnce() -> anyhow::Result<RecoveryCode>>,
    pub as_node: Option<String>,
    pub force: bool,
    pub yes: bool,
}

/// 복구할 노드: 데이터 디렉터리와 설정의 노드 간 링크·인증서 이름
pub(crate) struct Target<'a> {
    pub data_dir: &'a Path,
    pub links: Vec<String>,
    pub cert_names: Vec<String>,
}

/// 옆 파일에 새 저장소를 다 만든 상태(아직 지금 저장소·`pki`·`node-id`는 그대로)
pub(crate) struct Prepared {
    header: StateFileHeader,
    me: Uuid,
    /// `--as`면 `node-id`에 쓸 id
    new_node_id: Option<Uuid>,
    tls: NodeTls,
    /// 저장된 비밀을 푸는 키들(계획 172)
    secret_keys: Vec<Zeroizing<[u8; 32]>>,
    notes: Vec<String>,
}

fn db_path(data_dir: &Path) -> PathBuf {
    cluster_dir_of(data_dir).join(orbivisor_cluster::DB_FILE)
}

fn staging_path(data_dir: &Path) -> PathBuf {
    cluster_dir_of(data_dir).join(STAGING)
}

/// 데몬이 쥐고 있으면(redb 잠금) 아무것도 쓰지 않고 멈춘다. 망가진 저장소(redb가 망가졌다·옛 꼴이라 함)는 `--force`로 옆에
/// 밀어 둘 수 있게 넘기고, 그 밖의 여는 오류(권한·입출력)도 멈춘다 — 쓰이는지 모르는 저장소를 바꿔 넣지 않는다.
fn ensure_not_open(db: &Path) -> anyhow::Result<()> {
    use redb::{DatabaseError, StorageError};
    if !db.exists() {
        return Ok(());
    }
    match redb::Database::open(db) {
        Ok(_) => Ok(()),
        Err(DatabaseError::DatabaseAlreadyOpen) => bail!(
            "{} is in use; stop orbivisord first (systemctl stop orbivisord)",
            db.display()
        ),
        Err(
            DatabaseError::UpgradeRequired(_) | DatabaseError::Storage(StorageError::Corrupted(_)),
        ) => Ok(()),
        Err(DatabaseError::Storage(StorageError::Io(e)))
            if matches!(
                e.kind(),
                std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData
            ) =>
        {
            Ok(())
        }
        Err(e) => Err(e).with_context(|| {
            format!(
                "cannot open {} to check that orbivisord is not using it",
                db.display()
            )
        }),
    }
}

/// 백업 안에서 찾은 것
struct Contents {
    cluster_id: Uuid,
    cluster_name: String,
    ca: ClusterCa,
    /// 잠근 CA 키. 있으면 `ca.key_pem`은 비었다.
    ca_locked: Option<LockedCaKey>,
    /// (노드 id, 이름)
    nodes: Vec<(Uuid, String)>,
    /// 내장 키 공급자로 감싼 디스크·VM 수
    builtin_encrypted: usize,
    /// 노드의 커널을 함께 쓰는 컨테이너 이름
    shared_containers: Vec<String>,
}

fn contents(objects: &[(Kind, RawResource)]) -> anyhow::Result<Contents> {
    let (cluster, spec) = objects
        .iter()
        .find(|(k, _)| *k == Kind::Cluster)
        .map(|(_, r)| (r, r.spec.clone()))
        .context("the backup has no cluster record")?;
    let spec: ClusterSpec = serde_json::from_value(spec).context("the cluster record")?;
    let nodes = objects
        .iter()
        .filter(|(k, _)| *k == Kind::Node)
        .map(|(_, r)| (r.id, r.name.clone()))
        .collect();
    let builtin: Vec<&str> = objects
        .iter()
        .filter(|(k, r)| *k == Kind::KeyProvider && r.spec["kind"].get("builtin").is_some())
        .map(|(_, r)| r.name.as_str())
        .collect();
    let builtin_encrypted = objects
        .iter()
        .filter(|(k, _)| matches!(k, Kind::Volume | Kind::Vm))
        .filter_map(|(_, r)| r.spec.get("encryption").filter(|e| !e.is_null()))
        .filter(|e| {
            let provider = e["provider"].as_str().unwrap_or_default();
            builtin.contains(&provider) || (provider.is_empty() && !builtin.is_empty())
        })
        .count();
    let shared_containers = objects
        .iter()
        .filter(|(k, r)| *k == Kind::Vm && r.spec.get("container").is_some_and(|c| !c.is_null()))
        .filter(|(_, r)| r.spec["container"]["isolation"].as_str() != Some("vm"))
        .map(|(_, r)| r.name.clone())
        .collect();
    Ok(Contents {
        cluster_id: cluster.id,
        cluster_name: spec.display_name.unwrap_or_else(|| cluster.name.clone()),
        ca: ClusterCa {
            cert_pem: spec.ca_cert_pem,
            key_pem: spec.ca_key_pem,
        },
        ca_locked: spec.ca_key_locked,
        nodes,
        builtin_encrypted,
        shared_containers,
    })
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 풀고 확인한 뒤 옆 파일에 새 저장소를 만든다. 지금 저장소·`pki`·`node-id`는 건드리지 않는다.
pub(crate) fn prepare(target: &Target, req: Request) -> anyhow::Result<Prepared> {
    let StateFile {
        header,
        plain,
        secret_keys,
    } = state_file::decode_with_keys(&req.bytes, &req.key)?;
    drop(req.bytes);
    check_schema(header.schema_version, &header.orbivisord_version)?;
    let objects = objects(&plain)?;
    let found = contents(&objects)?;
    drop(objects);
    if found.cluster_id != header.cluster_id {
        bail!("the backup header and its content name different clusters");
    }

    let db = db_path(target.data_dir);
    ensure_not_open(&db)?;
    if db.exists() && !req.force {
        bail!(
            "this node already has cluster state ({}); add --force to move it aside and restore",
            db.display()
        );
    }
    // 다른 클러스터의 노드면(CA가 다름) 한 번 더 묻는다. 인증서를 읽지 못해도 같은 클러스터인지 모르므로 묻는다.
    let pki = target.data_dir.join(PKI_DIR);
    let other = match NodeTls::load(&pki) {
        Ok(Some(tls)) if tls.ca_pem.trim() != found.ca.cert_pem.trim() => Some(format!(
            "this node belongs to another cluster (its CA is not the CA of {:?} {} in the backup)",
            found.cluster_name, found.cluster_id
        )),
        Ok(_) => None,
        Err(e) => Some(format!(
            "cannot read this node's certificates in {} ({e}), so it may belong to another cluster",
            pki.display()
        )),
    };
    if let Some(why) = other
        && !req.yes
    {
        bail!("{why}; add --yes to restore anyway");
    }

    let names = || {
        found
            .nodes
            .iter()
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (me, new_node_id) = match &req.as_node {
        Some(name) => {
            let id = found
                .nodes
                .iter()
                .find(|(_, n)| n == name)
                .map(|(id, _)| *id)
                .with_context(|| {
                    format!("no node named {name:?} in the backup (nodes: {})", names())
                })?;
            (id, Some(id))
        }
        None => {
            let id_file = target.data_dir.join(NODE_ID_FILE);
            let id = std::fs::read_to_string(&id_file)
                .ok()
                .and_then(|s| Uuid::try_parse(s.trim()).ok());
            match id {
                Some(id) if found.nodes.iter().any(|(n, _)| *n == id) => (id, None),
                _ => bail!(
                    "this node is not one of the nodes in the backup; run again with --as <name> to take \
                     over one of them (nodes: {})",
                    names()
                ),
            }
        }
    };

    // 백업 안 CA로 이 노드의 인증서를 새로 낸다(새 키).
    let (key_pem, csr) = node_key_and_csr()?;
    let unlocked = match &found.ca_locked {
        Some(locked) => Some(unlock(
            locked,
            &(req.code)()?,
            found.cluster_id,
            &found.ca.cert_pem,
        )?),
        None => None,
    };
    let cert_pem =
        unlocked
            .as_ref()
            .unwrap_or(&found.ca)
            .sign_node(&csr, me, &target.cert_names)?;
    let tls = NodeTls {
        ca_pem: found.ca.cert_pem.clone(),
        cert_pem,
        key_pem,
    };

    let cluster_dir = cluster_dir_of(target.data_dir);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&cluster_dir)
        .with_context(|| format!("cannot create {}", cluster_dir.display()))?;
    let staging = staging_path(target.data_dir);
    if staging.exists() {
        std::fs::remove_file(&staging)?;
    }
    let me_id = NodeId(me);
    let last_log_id = (header.last_log_index > 0 || header.last_log_term > 0).then(|| {
        LogId::new(
            CommittedLeaderId::new(header.last_log_term, me_id),
            header.last_log_index,
        )
    });
    let meta = SnapshotMeta {
        snapshot_id: format!("{}-restored", header.last_log_index),
        last_log_id,
        last_membership: Default::default(),
    };
    let hold = RestoreHold {
        file: req.file.clone(),
        created_at: header.created_at,
        restored_at: now(),
        as_node: req.as_node.clone(),
        audited: false,
        started: Vec::new(),
        running_on: Default::default(),
    };
    restore_fresh(
        &staging,
        &meta,
        &plain,
        me_id,
        OrbNode::new(target.links.clone()),
        hold,
    )?;
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o600))?;

    let mut notes = Vec::new();
    if found.ca_locked.is_none() {
        notes.push(
            "the cluster CA key in this backup is not locked: every node that joins can read it. When all nodes \
             are back, replace the CA (`orbivisorctl cluster ca rotate`), also if it was replaced after this backup."
                .into(),
        );
    }
    if let Some(name) = &req.as_node {
        notes.push(format!(
            "this machine takes over node {name:?}: its hardware facts and host trust record were cleared \
             (they are reported again when orbivisord starts). Check the fencing and PDU settings of {name:?} \
             before confirming the restore."
        ));
    }
    if found.builtin_encrypted > 0 {
        notes.push(format!(
            "{} encrypted disk(s) use the built-in key provider. Its key (KEK) is kept on the nodes, not in the \
             state backup: if every node was lost, restore the key provider with its recovery key \
             (`orbivisorctl key-provider restore <name> --recovery-key-file FILE`) before starting those VMs.",
            found.builtin_encrypted
        ));
    }
    if !found.shared_containers.is_empty() {
        notes.push(format!(
            "containers that share the kernel of their node in this backup: {}. If one of them was changed to \
             strong isolation after this backup, set it to strong isolation again (`orbivisorctl vm set <name> \
             --isolation vm`) before starting it: nodes must not mount a disk that ran with its own kernel.",
            found.shared_containers.join(", ")
        ));
    }
    Ok(Prepared {
        header,
        me,
        new_node_id,
        tls,
        secret_keys,
        notes,
    })
}

/// 옆 사본을 남기고 바꿔 넣는다: 지금 저장소 사본 → 새 인증서를 `pki.restoring`에 → 지금 `pki`를 옆으로, 새것을 `pki`로 →
/// `node-id`(`--as`) → 새 저장소 이름 바꾸기. 마지막 이름 바꾸기 전에 실패하면 옛 `pki`·`node-id`를 되돌린다 — `cluster.redb`는
/// 옛것 그대로(또는 없음)이고 다시 돌리면 된다.
pub(crate) fn commit(target: &Target, p: Prepared) -> anyhow::Result<String> {
    let stamp = now();
    let db = db_path(target.data_dir);
    let mut out = Vec::new();
    if db.exists() {
        let aside = db.with_extension(format!("redb.before-restore-{stamp}"));
        std::fs::copy(&db, &aside)
            .with_context(|| format!("cannot copy to {}", aside.display()))?;
        std::fs::set_permissions(&aside, std::fs::Permissions::from_mode(0o600))?;
        out.push(format!(
            "the old cluster state is kept at {}",
            aside.display()
        ));
    }
    // 저장소보다 먼저 쓴다. 여기서 끊겨도 쓰지 않는 키 파일이 남을 뿐이다.
    let ring = orbivisor_api::KeyRing::open(target.data_dir.join("keys"));
    for key in &p.secret_keys {
        ring.store(&Kek::from_bytes(**key))
            .context("cannot write the keys of the stored secrets")?;
    }
    // 새 인증서를 옆 디렉터리에 다 써 둔다(지금 `pki`는 아직 그대로).
    let pki = target.data_dir.join(PKI_DIR);
    let restoring = target.data_dir.join(format!("{PKI_DIR}.restoring"));
    if restoring.exists() {
        std::fs::remove_dir_all(&restoring)?;
    }
    p.tls.save(&restoring)?;
    let pki_aside = pki.exists().then(|| {
        target
            .data_dir
            .join(format!("{PKI_DIR}.before-restore-{stamp}"))
    });
    if let Some(aside) = &pki_aside {
        std::fs::rename(&pki, aside)?;
    }
    let id_file = target.data_dir.join(NODE_ID_FILE);
    // `--as`면 되돌릴 옛 `node-id`(없었으면 None)
    let old_id = p.new_node_id.map(|_| std::fs::read(&id_file).ok());
    if let Err(e) = swap_in(target, &restoring, p.new_node_id, &db) {
        // 저장소는 옛것 그대로다 — 옛 `pki`·`node-id`를 되돌린다.
        let undo = (|| -> std::io::Result<()> {
            if pki.exists() {
                std::fs::remove_dir_all(&pki)?;
            }
            if let Some(aside) = &pki_aside {
                std::fs::rename(aside, &pki)?;
            }
            match &old_id {
                Some(Some(bytes)) => std::fs::write(&id_file, bytes)?,
                Some(None) if id_file.exists() => std::fs::remove_file(&id_file)?,
                _ => {}
            }
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&restoring);
        return Err(match undo {
            Ok(()) => e.context(
                "the restore did not finish; the old certificates and node id were put back",
            ),
            Err(u) => e.context(format!(
                "the restore did not finish and the old certificates could not be put back ({u}); \
                 they are kept at {}",
                pki_aside
                    .as_ref()
                    .map_or("-".into(), |a| a.display().to_string())
            )),
        });
    }
    if let Some(aside) = &pki_aside {
        out.push(format!(
            "the old certificates are kept at {}",
            aside.display()
        ));
    }
    std::fs::File::open(cluster_dir_of(target.data_dir))?.sync_all()?;

    let h = &p.header;
    let mut report = vec![format!(
        "restored cluster {:?} ({}) from a backup made at {} (log index {}); this node {} is its only member.",
        h.cluster_name,
        h.cluster_id,
        format_time(h.created_at),
        h.last_log_index,
        p.me
    )];
    report.extend(out);
    report.extend(p.notes);
    report.push(
        "start orbivisord: the cluster starts in restore hold — HA restarts, VM autostart, automatic placement and \
         scheduled jobs wait. Check where each VM really runs, then run `orbivisorctl cluster restore-confirm`. \
         VMs created after the backup time are not known."
            .into(),
    );
    report.push(
        "other nodes: stop orbivisord, move their cluster directory aside and join again with a new join token \
         (running VMs keep running)."
            .into(),
    );
    Ok(report.join("\n"))
}

/// 새 인증서를 `pki`로, `node-id`(`--as`), 마지막에 새 저장소를 `cluster.redb`로 이름 바꾼다.
fn swap_in(
    target: &Target,
    restoring: &Path,
    new_node_id: Option<Uuid>,
    db: &Path,
) -> anyhow::Result<()> {
    std::fs::rename(restoring, target.data_dir.join(PKI_DIR))
        .context("cannot move the new certificates into place")?;
    if let Some(id) = new_node_id {
        let tmp = target.data_dir.join(format!("{NODE_ID_FILE}.tmp"));
        let written = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp)?;
            writeln!(file, "{id}")?;
            file.sync_all()?;
            std::fs::rename(&tmp, target.data_dir.join(NODE_ID_FILE))
        })();
        written.with_context(|| format!("cannot write {}", tmp.display()))?;
    }
    std::fs::rename(staging_path(target.data_dir), db)
        .with_context(|| format!("cannot rename the restored store to {}", db.display()))
}

fn format_time(at: u64) -> String {
    orbivisor_api::ai::store::rfc3339(at * 1000)
}

// ---- 명령 줄 ----

/// S3에서 읽을 때의 버킷
#[derive(clap::Args, Debug, Default)]
pub(crate) struct S3Args {
    /// S3 끝점 URL(`https://host[:port]`). 주면 `--file`은 버킷 안 키다.
    #[arg(long)]
    pub s3: Option<String>,
    #[arg(long, requires = "s3")]
    pub bucket: Option<String>,
    #[arg(long, requires = "s3", default_value = "us-east-1")]
    pub region: String,
    /// 저장소의 버킷 안 접두사(백업 저장소 설정과 같게)
    #[arg(long, requires = "s3")]
    pub prefix: Option<String>,
    /// 경로 방식 주소(MinIO·Ceph RGW)
    #[arg(long, requires = "s3")]
    pub path_style: bool,
    /// 자격 파일(`access_key_id = …`, `secret_access_key = …`). 없으면 환경 변수 `AWS_ACCESS_KEY_ID`·
    /// `AWS_SECRET_ACCESS_KEY`
    #[arg(long, requires = "s3")]
    pub s3_credentials: Option<PathBuf>,
    /// 끝점 인증서를 낸 사설 CA(PEM) — 백업 저장소 설정의 `ca_pem`과 같게
    #[arg(long, requires = "s3")]
    pub s3_ca_file: Option<PathBuf>,
    /// `http://` 끝점을 받는다(백업 저장소 설정의 `insecure_http`와 같게 — 파일은 암호화돼 있지만 연결은 평문)
    #[arg(long, requires = "s3")]
    pub insecure_http: bool,
}

/// `restore-state` 인자
#[derive(clap::Args, Debug)]
pub(crate) struct Args {
    /// 상태 백업 파일(`--s3`면 버킷 안 키 — `state/<클러스터 id>/<시각>.osb`)
    #[arg(long, required_unless_present = "list")]
    pub file: Option<String>,
    /// 복구 키 파일. 없으면 표준 입력에서 한 줄
    #[arg(long)]
    pub recovery_key_file: Option<PathBuf>,
    /// 클러스터 CA의 복구 코드 파일(백업의 CA 키가 잠겼을 때). 없으면 터미널에서 묻는다
    #[arg(long)]
    pub ca_recovery_code_file: Option<PathBuf>,
    /// 이 기계가 백업 안의 이 노드를 맡는다(새 하드웨어)
    #[arg(long = "as", value_name = "NODE")]
    pub as_node: Option<String>,
    /// 이 노드의 지금 클러스터 상태를 옆 사본으로 밀어 두고 복구한다
    #[arg(long)]
    pub force: bool,
    /// 다른 클러스터의 노드여도 복구한다
    #[arg(long)]
    pub yes: bool,
    /// S3 버킷의 상태 백업 파일을 보인다(`--s3` 필요)
    #[arg(long, requires = "s3")]
    pub list: bool,
    #[command(flatten)]
    pub s3: S3Args,
}

fn s3_target(a: &S3Args) -> anyhow::Result<orbivisor_types::backup_store::S3Target> {
    let (access, secret) = match &a.s3_credentials {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            let mut access = None;
            let mut secret = None;
            for line in text.lines() {
                let Some((k, v)) = line.split_once('=') else {
                    continue;
                };
                let v = v.trim().to_string();
                match k.trim().to_ascii_lowercase().as_str() {
                    "access_key_id" | "aws_access_key_id" => access = Some(v),
                    "secret_access_key" | "aws_secret_access_key" => secret = Some(v),
                    _ => {}
                }
            }
            (access, secret)
        }
        None => (
            std::env::var("AWS_ACCESS_KEY_ID").ok(),
            std::env::var("AWS_SECRET_ACCESS_KEY").ok(),
        ),
    };
    let (Some(access_key_id), Some(secret_access_key)) = (access, secret) else {
        bail!(
            "S3 credentials are missing: give --s3-credentials FILE or set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY"
        );
    };
    let ca_pem = a
        .s3_ca_file
        .as_ref()
        .map(|p| std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display())))
        .transpose()?;
    Ok(orbivisor_types::backup_store::S3Target {
        endpoint: a.s3.clone().unwrap_or_default(),
        region: a.region.clone(),
        bucket: a.bucket.clone().context("--bucket is required with --s3")?,
        prefix: a.prefix.clone(),
        path_style: a.path_style,
        ca_pem,
        access_key_id,
        secret_access_key,
        insecure_http: a.insecure_http,
    })
}

fn s3_backend(a: &S3Args) -> anyhow::Result<orbivisor_store::backend::s3::S3Backend> {
    Ok(orbivisor_store::backend::s3::S3Backend::new(
        &s3_target(a)?,
        1,
    )?)
}

/// 버킷의 상태 백업 파일(`state/` 아래 `.osb`) 키와 크기
async fn list_s3(backend: &dyn orbivisor_store::Backend) -> anyhow::Result<Vec<(String, u64)>> {
    let mut out = Vec::new();
    let mut token = None;
    loop {
        let page = backend.list("state/", token).await?;
        out.extend(
            page.objects
                .into_iter()
                .filter(|o| o.key.ends_with(".osb"))
                .map(|o| (o.key, o.size)),
        );
        match page.next {
            Some(t) => token = Some(t),
            None => return Ok(out),
        }
    }
}

fn read_key(path: Option<&Path>) -> anyhow::Result<MasterKey> {
    let text = Zeroizing::new(match path {
        Some(p) => {
            std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display()))?
        }
        None => {
            if std::io::stdin().is_terminal() {
                eprint!("recovery key: ");
                std::io::stderr().flush()?;
            }
            let mut line = Zeroizing::new(String::new());
            std::io::stdin().lock().read_line(&mut line)?;
            std::mem::take(&mut *line)
        }
    });
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .context("the recovery key is empty")?;
    Ok(MasterKey::from_recovery_key(line)?)
}

fn read_code(path: Option<&Path>) -> anyhow::Result<RecoveryCode> {
    let text = Zeroizing::new(match path {
        Some(p) => {
            std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display()))?
        }
        None => rpassword::prompt_password("recovery code of the cluster CA: ")?,
    });
    Ok(RecoveryCode::parse(&text)?)
}

/// `orbivisord restore-state`
pub(crate) fn run(config: &crate::config::Config, args: Args) -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    if args.list {
        let backend = s3_backend(&args.s3)?;
        for (key, size) in rt.block_on(list_s3(&backend))? {
            println!("{key}\t{size}");
        }
        return Ok(());
    }
    let file = args.file.clone().context("--file is required")?;
    let (bytes, label) = match &args.s3.s3 {
        Some(_) => {
            let backend = s3_backend(&args.s3)?;
            let bytes = rt
                .block_on(orbivisor_store::Backend::get(&backend, &file))
                .with_context(|| format!("cannot read {file} from the bucket"))?;
            (bytes, file.clone())
        }
        None => {
            let bytes = std::fs::read(&file).with_context(|| format!("cannot read {file}"))?;
            let label = Path::new(&file)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.clone());
            (bytes, label)
        }
    };
    // 키 없이 머리부터 보인다(무엇을 복구하는지).
    let header = state_file::read_header(&bytes)?;
    eprintln!(
        "backup of cluster {:?} ({}) made at {} by orbivisord {}",
        header.cluster_name,
        header.cluster_id,
        format_time(header.created_at),
        header.orbivisord_version
    );
    let key = read_key(args.recovery_key_file.as_deref())?;
    // 데몬이 같은 데이터 디렉터리로 떠 있으면 잠금에서 멈춘다(끝날 때까지 쥔다).
    let _lock = crate::lock_data_dir(&config.data_dir)
        .context("stop orbivisord first (systemctl stop orbivisord)")?;
    let target = Target {
        data_dir: &config.data_dir,
        links: config.cluster_links(),
        cert_names: config.cert_names(),
    };
    let prepared = prepare(
        &target,
        Request {
            bytes,
            file: label,
            key,
            code: Box::new(move || read_code(args.ca_recovery_code_file.as_deref())),
            as_node: args.as_node,
            force: args.force,
            yes: args.yes,
        },
    )?;
    println!("{}", commit(&target, prepared)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orbivisor_cluster::memnet::MemRouter;
    use orbivisor_cluster::{Cluster, ClusterConfig};
    use orbivisor_types::host_trust::NodeTrustSpec;
    use orbivisor_types::key_provider::{KeyProviderKind, KeyProviderSpec, VolumeEncryption};
    use orbivisor_types::node::NodeSpec;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::storage::VolumeSpec;
    use serde_json::json;

    use super::*;

    struct Backup {
        bytes: Vec<u8>,
        key: MasterKey,
        nodes: Vec<(Uuid, String)>,
        ca_pem: String,
        /// CA 키를 잠근 백업의 복구 코드
        code: String,
    }

    /// 노드 둘(a, b), b의 호스트 신뢰 기록, 키 공급자를 쓰면 내장 공급자로 감싼 볼륨 하나가 있는 클러스터의 상태 백업
    async fn backup(encrypted: bool) -> Backup {
        backup_with(encrypted, false).await
    }

    async fn backup_with(encrypted: bool, locked: bool) -> Backup {
        let dir = tempfile::tempdir().unwrap();
        let router = MemRouter::default();
        let id = NodeId(Uuid::now_v7());
        let c = Cluster::open(ClusterConfig::new(id, dir.path()), router.network(id))
            .await
            .unwrap();
        router.register(id, &c);
        c.initialize(BTreeMap::from([(id, OrbNode::single("x"))]))
            .await
            .unwrap();
        c.raft()
            .unwrap()
            .wait(Some(std::time::Duration::from_secs(10)))
            .metrics(|m| m.state == openraft::ServerState::Leader, "leader")
            .await
            .unwrap();
        let ca = ClusterCa::generate("prod").unwrap();
        let mut info = Resource::new(
            "prod",
            ClusterSpec {
                ca_cert_pem: ca.cert_pem.clone(),
                ca_key_pem: ca.key_pem.clone(),
                ..Default::default()
            },
        );
        let code = RecoveryCode::generate();
        if locked {
            info.spec.ca_key_pem.clear();
            info.spec.ca_key_locked =
                Some(orbivisor_peer::pki::lock::lock(&ca, &code, info.id).unwrap());
        }
        info.revision = c.create(&info).await.unwrap();
        let mut nodes = Vec::new();
        for name in ["node-a", "node-b"] {
            let spec: NodeSpec =
                serde_json::from_value(json!({ "address": format!("{name}:8006") })).unwrap();
            let mut n: orbivisor_types::node::Node = Resource::new(name, spec);
            n.status.version = Some("0.1.0".into());
            c.create(&n).await.unwrap();
            c.update_status::<NodeSpec>(n.id, &n.status).await.unwrap();
            nodes.push((n.id, name.to_string()));
        }
        let mut trust = Resource::new(nodes[1].0.to_string(), NodeTrustSpec::default());
        trust.id = nodes[1].0;
        c.create(&trust).await.unwrap();
        if encrypted {
            c.create(&Resource::new(
                "local",
                KeyProviderSpec {
                    kind: KeyProviderKind::Builtin {},
                    default: true,
                    kek_id: "kek-1".into(),
                },
            ))
            .await
            .unwrap();
            c.create(&Resource::new(
                "secret-disk",
                VolumeSpec {
                    shared: false,
                    encryption: Some(VolumeEncryption {
                        provider: "local".into(),
                        kek_id: "kek-1".into(),
                        wrapped: "w".into(),
                        nonce: "n".into(),
                        shared_from: None,
                    }),
                    pool: "local".into(),
                    size_bytes: 1 << 30,
                    format: orbivisor_types::runtime::ImageFormat::Qcow2,
                    content: Default::default(),
                    base: None,
                    replica_of: None,
                },
            ))
            .await
            .unwrap();
        }
        for (name, isolation) in [("ct-shared", "shared"), ("ct-own", "vm")] {
            let spec = json!({
                "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt", "firmware": "uefi",
                "power": "stopped", "disks": [], "nics": [],
                "container": { "isolation": isolation },
            });
            let spec: orbivisor_types::vm::VmSpec = serde_json::from_value(spec).unwrap();
            c.create(&Resource::new(name, spec)).await.unwrap();
        }
        let (meta, plain) = c.export_state().unwrap();
        c.shutdown().await.unwrap();
        let key = MasterKey::generate();
        let header = StateFileHeader {
            format: state_file::FORMAT,
            cluster_id: info.id,
            cluster_name: "prod".into(),
            created_at: 1_766_370_600,
            last_log_index: meta.last_log_id.unwrap().index,
            last_log_term: meta.last_log_id.unwrap().leader_id.term,
            schema_version: orbivisor_cluster::store::SCHEMA_VERSION,
            orbivisord_version: "0.1.0".into(),
            sha256: String::new(),
            key_fingerprint: String::new(),
        };
        Backup {
            bytes: state_file::encode(&header, &plain, &key),
            key,
            nodes,
            ca_pem: ca.cert_pem,
            code: code.reveal().to_string(),
        }
    }

    fn target(dir: &Path) -> Target<'_> {
        Target {
            data_dir: dir,
            links: vec!["10.0.0.9:8007".into()],
            cert_names: vec!["10.0.0.9".into()],
        }
    }

    fn request(b: &Backup) -> Request {
        Request {
            bytes: b.bytes.clone(),
            file: "20261222T023000Z.osb".into(),
            key: MasterKey::from_bytes(*b.key.as_bytes()),
            code: {
                let code = b.code.clone();
                Box::new(move || Ok(RecoveryCode::parse(&code)?))
            },
            as_node: None,
            force: false,
            yes: false,
        }
    }

    const MARKER: redb::TableDefinition<&str, &str> = redb::TableDefinition::new("old-marker");

    /// 옛 저장소 자리에 표시 하나를 둔 redb 파일(바이트는 열고 닫을 때 바뀌므로 표시로 견준다)
    fn old_store(db: &Path) -> redb::Database {
        let d = redb::Database::create(db).unwrap();
        let txn = d.begin_write().unwrap();
        txn.open_table(MARKER)
            .unwrap()
            .insert("old", "yes")
            .unwrap();
        txn.commit().unwrap();
        d
    }

    fn is_old_store(db: &Path) -> bool {
        use redb::ReadableDatabase;
        let d = redb::Database::open(db).unwrap();
        let txn = d.begin_read().unwrap();
        txn.open_table(MARKER)
            .ok()
            .and_then(|t| t.get("old").unwrap())
            .is_some()
    }

    fn set_node_id(dir: &Path, id: Uuid) {
        std::fs::write(dir.join(NODE_ID_FILE), format!("{id}\n")).unwrap();
    }

    async fn open(dir: &Path) -> Cluster {
        let id = NodeId(
            Uuid::try_parse(
                std::fs::read_to_string(dir.join(NODE_ID_FILE))
                    .unwrap()
                    .trim(),
            )
            .unwrap(),
        );
        let c = Cluster::open(
            ClusterConfig::new(id, cluster_dir_of(dir)),
            MemRouter::default().network(id),
        )
        .await
        .unwrap();
        c.raft()
            .unwrap()
            .wait(Some(std::time::Duration::from_secs(10)))
            .metrics(|m| m.state == openraft::ServerState::Leader, "leader")
            .await
            .unwrap();
        c
    }

    #[tokio::test]
    async fn restores_a_node_in_the_backup() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        let p = prepare(&target(dir.path()), request(&b)).unwrap();
        let report = commit(&target(dir.path()), p).unwrap();
        assert!(report.contains("restore-confirm"), "{report}");
        assert!(!report.contains("encrypted"), "{report}");
        let tls = NodeTls::load(&dir.path().join(PKI_DIR)).unwrap().unwrap();
        assert_eq!(tls.ca_pem, b.ca_pem);
        assert_eq!(
            orbivisor_peer::pki::node_id_of(
                orbivisor_peer::pki::first_cert(&tls.cert_pem)
                    .unwrap()
                    .as_ref()
            ),
            Some(b.nodes[0].0)
        );
        let c = open(dir.path()).await;
        let info = c.get_by_name::<ClusterSpec>("prod").unwrap().unwrap();
        let hold = info.spec.restore_hold.unwrap();
        assert_eq!(hold.file, "20261222T023000Z.osb");
        assert_eq!(hold.created_at, 1_766_370_600);
        assert_eq!(hold.as_node, None);
        c.shutdown().await.unwrap();
    }

    /// 비밀을 잠근 클러스터(계획 172): 백업 하나만으로 빈 노드에서 비밀을 읽는다.
    #[tokio::test]
    async fn the_keys_of_the_stored_secrets_come_back_with_the_state() {
        use orbivisor_types::cluster::SecretKeys;
        let dir = tempfile::tempdir().unwrap();
        let ring = std::sync::Arc::new(orbivisor_api::KeyRing::open(dir.path().join("keys")));
        let key_id = ring.store(&Kek::generate()).unwrap();
        let router = MemRouter::default();
        let id = NodeId(Uuid::now_v7());
        let c = Cluster::open(
            ClusterConfig::new(id, dir.path().join("cluster")),
            router.network(id),
        )
        .await
        .unwrap()
        .with_secret_keys(ring);
        router.register(id, &c);
        c.initialize(BTreeMap::from([(id, OrbNode::single("x"))]))
            .await
            .unwrap();
        let ca = ClusterCa::generate("prod").unwrap();
        let info = Resource::new(
            "prod",
            ClusterSpec {
                ca_cert_pem: ca.cert_pem.clone(),
                ca_key_pem: ca.key_pem.clone(),
                shared_key: Some(orbivisor_types::ca::SharedKey::new("MARK-shared")),
                secrets: Some(SecretKeys {
                    current: Some(key_id.clone()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        c.create(&info).await.unwrap();
        let spec: NodeSpec = serde_json::from_value(json!({ "address": "node-a:8006" })).unwrap();
        let mut node: orbivisor_types::node::Node = Resource::new("node-a", spec);
        node.id = id.0;
        c.create(&node).await.unwrap();
        let (meta, plain) = c.export_state().unwrap();
        assert!(!plain.windows(11).any(|w| w == b"MARK-shared"));
        let keys: Vec<_> = c
            .secret_keys_in_use()
            .unwrap()
            .iter()
            .map(|k| Zeroizing::new(*k.as_bytes()))
            .collect();
        c.shutdown().await.unwrap();
        let key = MasterKey::generate();
        let header = StateFileHeader {
            format: state_file::FORMAT,
            cluster_id: info.id,
            cluster_name: "prod".into(),
            created_at: 1,
            last_log_index: meta.last_log_id.unwrap().index,
            last_log_term: meta.last_log_id.unwrap().leader_id.term,
            schema_version: orbivisor_cluster::store::SCHEMA_VERSION,
            orbivisord_version: "0.1.0".into(),
            sha256: String::new(),
            key_fingerprint: String::new(),
        };
        let b = Backup {
            bytes: state_file::encode_with_keys(&header, &plain, &keys, &key),
            key,
            nodes: vec![(id.0, "node-a".into())],
            ca_pem: ca.cert_pem,
            code: String::new(),
        };

        let empty = tempfile::tempdir().unwrap();
        let mut req = request(&b);
        req.as_node = Some("node-a".into());
        let p = prepare(&target(empty.path()), req).unwrap();
        commit(&target(empty.path()), p).unwrap();
        let ring = orbivisor_api::KeyRing::open(empty.path().join("keys"));
        assert_eq!(ring.ids(), [key_id]);
        let c = open(empty.path())
            .await
            .with_secret_keys(std::sync::Arc::new(ring));
        let info = c.get_by_name::<ClusterSpec>("prod").unwrap().unwrap();
        assert_eq!(info.spec.shared_secret(), Some(&b"MARK-shared"[..]));
        c.shutdown().await.unwrap();
    }

    /// CA 키를 잠근 백업은 복구 코드가 있어야 되살린다. 잠그지 않은 백업이면 교체를 권한다.
    #[tokio::test]
    async fn a_locked_backup_needs_the_recovery_code() {
        let b = backup_with(false, true).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        let wrong = Request {
            code: Box::new(|| Ok(RecoveryCode::generate())),
            ..request(&b)
        };
        let e = prepare(&target(dir.path()), wrong).err().unwrap();
        assert!(e.to_string().contains("recovery code"), "{e:#}");
        assert!(!db_path(dir.path()).exists());
        let p = prepare(&target(dir.path()), request(&b)).unwrap();
        assert!(!p.notes.iter().any(|n| n.contains("not locked")));
        commit(&target(dir.path()), p).unwrap();
        let tls = NodeTls::load(&dir.path().join(PKI_DIR)).unwrap().unwrap();
        assert!(orbivisor_peer::pki::signed_node_cert(
            &b.ca_pem,
            &tls.cert_pem,
            b.nodes[0].0
        ));

        let plain = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), plain.nodes[0].0);
        let p = prepare(&target(dir.path()), request(&plain)).unwrap();
        assert!(p.notes.iter().any(|n| n.contains("not locked")));
    }

    #[tokio::test]
    async fn wrong_key_is_refused() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        let mut req = request(&b);
        req.key = MasterKey::generate();
        let err = prepare(&target(dir.path()), req).err().unwrap();
        assert!(err.to_string().contains("recovery key"), "{err}");
        assert!(!staging_path(dir.path()).exists());
    }

    #[tokio::test]
    async fn a_node_not_in_the_backup_needs_as() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        let err = prepare(&target(dir.path()), request(&b)).err().unwrap();
        let msg = err.to_string();
        assert!(
            msg.contains("--as") && msg.contains("node-a") && msg.contains("node-b"),
            "{msg}"
        );
    }

    #[tokio::test]
    async fn refuses_while_daemon_holds_lock() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        std::fs::create_dir_all(cluster_dir_of(dir.path())).unwrap();
        let db = db_path(dir.path());
        let held = old_store(&db);
        let mut req = request(&b);
        req.force = true;
        let err = prepare(&target(dir.path()), req).err().unwrap();
        assert!(err.to_string().contains("stop orbivisord first"), "{err}");
        drop(held);
        assert!(is_old_store(&db));
        assert!(!staging_path(dir.path()).exists());
        assert!(!dir.path().join(PKI_DIR).exists());
    }

    #[tokio::test]
    async fn force_moves_current_aside() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        std::fs::create_dir_all(cluster_dir_of(dir.path())).unwrap();
        let db = db_path(dir.path());
        drop(old_store(&db));
        // --force 없이는 거절
        let err = prepare(&target(dir.path()), request(&b)).err().unwrap();
        assert!(err.to_string().contains("--force"), "{err}");

        let mut req = request(&b);
        req.force = true;
        let p = prepare(&target(dir.path()), req).unwrap();
        commit(&target(dir.path()), p).unwrap();
        let aside: Vec<_> = std::fs::read_dir(cluster_dir_of(dir.path()))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("cluster.redb.before-restore-"))
            .collect();
        assert_eq!(aside.len(), 1, "{aside:?}");
        assert!(is_old_store(&cluster_dir_of(dir.path()).join(&aside[0])));
        let c = open(dir.path()).await;
        assert!(c.get_by_name::<ClusterSpec>("prod").unwrap().is_some());
        c.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn other_cluster_needs_yes() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        let other = ClusterCa::generate("other").unwrap();
        let (key_pem, csr) = node_key_and_csr().unwrap();
        NodeTls {
            cert_pem: other.sign_node(&csr, Uuid::now_v7(), &[]).unwrap(),
            ca_pem: other.cert_pem.clone(),
            key_pem,
        }
        .save(&dir.path().join(PKI_DIR))
        .unwrap();
        let err = prepare(&target(dir.path()), request(&b)).err().unwrap();
        assert!(
            err.to_string().contains("another cluster") && err.to_string().contains("--yes"),
            "{err}"
        );
        let mut req = request(&b);
        req.yes = true;
        let p = prepare(&target(dir.path()), req).unwrap();
        commit(&target(dir.path()), p).unwrap();
        let tls = NodeTls::load(&dir.path().join(PKI_DIR)).unwrap().unwrap();
        assert_eq!(tls.ca_pem, b.ca_pem);
        assert!(std::fs::read_dir(dir.path()).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("pki.before-restore-")
        }));
    }

    #[tokio::test]
    async fn as_rewrites_node_id_and_clears_status() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        // 새 하드웨어: 백업에 없는 node-id
        set_node_id(dir.path(), Uuid::now_v7());
        let (b_id, b_name) = b.nodes[1].clone();
        let mut req = request(&b);
        req.as_node = Some(b_name.clone());
        let p = prepare(&target(dir.path()), req).unwrap();
        let report = commit(&target(dir.path()), p).unwrap();
        assert!(report.contains("fencing and PDU"), "{report}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(NODE_ID_FILE))
                .unwrap()
                .trim(),
            b_id.to_string()
        );
        let tls = NodeTls::load(&dir.path().join(PKI_DIR)).unwrap().unwrap();
        assert_eq!(
            orbivisor_peer::pki::node_id_of(
                orbivisor_peer::pki::first_cert(&tls.cert_pem)
                    .unwrap()
                    .as_ref()
            ),
            Some(b_id)
        );
        let c = open(dir.path()).await;
        assert_eq!(c.members().leader, Some(NodeId(b_id)));
        let node = c.get::<NodeSpec>(b_id).unwrap().unwrap();
        assert_eq!(node.status, Default::default());
        // 다른 노드의 상태는 그대로
        let a = c.get::<NodeSpec>(b.nodes[0].0).unwrap().unwrap();
        assert_eq!(a.status.version.as_deref(), Some("0.1.0"));
        assert!(c.get::<NodeTrustSpec>(b_id).unwrap().is_none());
        let hold = c
            .get_by_name::<ClusterSpec>("prod")
            .unwrap()
            .unwrap()
            .spec
            .restore_hold
            .unwrap();
        assert_eq!(hold.as_node, Some(b_name));
        c.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn warns_about_encrypted_disks() {
        let b = backup(true).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        let p = prepare(&target(dir.path()), request(&b)).unwrap();
        let report = commit(&target(dir.path()), p).unwrap();
        assert!(
            report.contains("1 encrypted disk(s)") && report.contains("key-provider restore"),
            "{report}"
        );
    }

    /// 백업 뒤에 강한 격리로 올렸다면 옛 기록대로 켰을 때 노드 커널이 그 루트를 마운트한다.
    #[tokio::test]
    async fn names_the_containers_that_share_the_kernel() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        let p = prepare(&target(dir.path()), request(&b)).unwrap();
        let report = commit(&target(dir.path()), p).unwrap();
        assert!(
            report.contains("in this backup: ct-shared.") && report.contains("--isolation vm"),
            "{report}"
        );
    }

    /// 새 저장소를 옆 파일에 다 만든 뒤(바꿔 넣기 전) 죽으면 옛 저장소·`pki`·`node-id`가 그대로다. 다시 돌리면 된다.
    #[tokio::test]
    async fn crash_midway_leaves_old_store() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        std::fs::create_dir_all(cluster_dir_of(dir.path())).unwrap();
        let db = db_path(dir.path());
        drop(old_store(&db));
        let mut req = request(&b);
        req.force = true;
        let prepared = prepare(&target(dir.path()), req).unwrap();
        drop(prepared); // 여기서 죽음
        assert!(staging_path(dir.path()).exists());
        assert!(is_old_store(&db));
        assert!(!dir.path().join(PKI_DIR).exists());
        // 다시 돌리면 남은 옆 파일을 지우고 끝까지 간다.
        let mut req = request(&b);
        req.force = true;
        let p = prepare(&target(dir.path()), req).unwrap();
        commit(&target(dir.path()), p).unwrap();
        assert!(!staging_path(dir.path()).exists());
        let c = open(dir.path()).await;
        assert!(c.get_by_name::<ClusterSpec>("prod").unwrap().is_some());
        c.shutdown().await.unwrap();
    }

    /// 바꿔 넣기가 저장소 이름 바꾸기 전에 실패하면(여기서는 `node-id`를 쓰지 못함) 옛 `pki`·`node-id`가 돌아오고 새 저장소는
    /// 들어가지 않는다. 다시 돌리면 끝까지 간다.
    #[tokio::test]
    async fn failed_swap_puts_old_certificates_back() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        let old_id = Uuid::now_v7();
        set_node_id(dir.path(), old_id);
        let other = ClusterCa::generate("other").unwrap();
        let (key_pem, csr) = node_key_and_csr().unwrap();
        NodeTls {
            cert_pem: other.sign_node(&csr, old_id, &[]).unwrap(),
            ca_pem: other.cert_pem.clone(),
            key_pem,
        }
        .save(&dir.path().join(PKI_DIR))
        .unwrap();
        let mut req = request(&b);
        req.as_node = Some(b.nodes[1].1.clone());
        req.yes = true;
        let p = prepare(&target(dir.path()), req).unwrap();
        // `node-id.tmp` 자리에 디렉터리가 있어 `node-id`를 쓰지 못한다.
        let blocker = dir.path().join(format!("{NODE_ID_FILE}.tmp"));
        std::fs::create_dir_all(blocker.join("x")).unwrap();
        let err = commit(&target(dir.path()), p).err().unwrap();
        assert!(format!("{err:#}").contains("put back"), "{err:#}");
        let tls = NodeTls::load(&dir.path().join(PKI_DIR)).unwrap().unwrap();
        assert_eq!(tls.ca_pem, other.cert_pem);
        assert_eq!(
            std::fs::read_to_string(dir.path().join(NODE_ID_FILE))
                .unwrap()
                .trim(),
            old_id.to_string()
        );
        assert!(!db_path(dir.path()).exists());
        assert!(staging_path(dir.path()).exists());
        assert!(!dir.path().join(format!("{PKI_DIR}.restoring")).exists());

        std::fs::remove_dir_all(&blocker).unwrap();
        let mut req = request(&b);
        req.as_node = Some(b.nodes[1].1.clone());
        req.yes = true;
        let p = prepare(&target(dir.path()), req).unwrap();
        commit(&target(dir.path()), p).unwrap();
        let tls = NodeTls::load(&dir.path().join(PKI_DIR)).unwrap().unwrap();
        assert_eq!(tls.ca_pem, b.ca_pem);
        assert!(db_path(dir.path()).exists());
    }

    /// 인증서를 읽지 못하면(같은 클러스터인지 모름) `--yes`가 있어야 한다.
    #[tokio::test]
    async fn unreadable_pki_needs_yes() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        // `pki`는 있는데 파일이 없다.
        std::fs::create_dir_all(dir.path().join(PKI_DIR)).unwrap();
        let err = prepare(&target(dir.path()), request(&b)).err().unwrap();
        let msg = err.to_string();
        assert!(
            msg.contains("cannot read this node's certificates") && msg.contains("--yes"),
            "{msg}"
        );
        let mut req = request(&b);
        req.yes = true;
        let p = prepare(&target(dir.path()), req).unwrap();
        commit(&target(dir.path()), p).unwrap();
        let tls = NodeTls::load(&dir.path().join(PKI_DIR)).unwrap().unwrap();
        assert_eq!(tls.ca_pem, b.ca_pem);
    }

    /// 망가진 저장소는 `--force`로 옆에 밀어 두고 복구하지만, 열지 못하는 다른 까닭(여기서는 디렉터리)이면 멈춘다.
    #[tokio::test]
    async fn store_open_errors_fail_closed() {
        let b = backup(false).await;
        let dir = tempfile::tempdir().unwrap();
        set_node_id(dir.path(), b.nodes[0].0);
        std::fs::create_dir_all(cluster_dir_of(dir.path())).unwrap();
        let db = db_path(dir.path());
        std::fs::create_dir_all(&db).unwrap();
        let mut req = request(&b);
        req.force = true;
        let err = prepare(&target(dir.path()), req).err().unwrap();
        assert!(err.to_string().contains("cannot open"), "{err:#}");
        assert!(!staging_path(dir.path()).exists());

        std::fs::remove_dir(&db).unwrap();
        std::fs::write(&db, vec![0x5au8; 8192]).unwrap();
        let mut req = request(&b);
        req.force = true;
        let p = prepare(&target(dir.path()), req).unwrap();
        commit(&target(dir.path()), p).unwrap();
        let c = open(dir.path()).await;
        assert!(c.get_by_name::<ClusterSpec>("prod").unwrap().is_some());
        c.shutdown().await.unwrap();
    }

    /// 명령 줄: 복구 키는 인자로 받지 않고(파일·표준 입력), `--list`·S3 칸은 `--s3`가 있어야 한다.
    #[test]
    fn command_line() {
        use clap::Parser;
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        let parse = |a: &[&str]| Cli::try_parse_from([&["x"], a].concat()).map(|c| c.args);
        let a = parse(&["--file", "f.osb", "--as", "node-b", "--force"]).unwrap();
        assert_eq!(a.file.as_deref(), Some("f.osb"));
        assert_eq!(a.as_node.as_deref(), Some("node-b"));
        assert!(a.force && !a.yes && a.recovery_key_file.is_none());
        assert!(parse(&["--file", "f", "--recovery-key", "OPK1-X"]).is_err());
        assert!(parse(&[]).is_err());
        assert!(parse(&["--list"]).is_err());
        assert!(parse(&["--file", "f", "--bucket", "b"]).is_err());
        let a = parse(&["--list", "--s3", "https://s3", "--bucket", "b"]).unwrap();
        assert!(a.list && a.s3.bucket.as_deref() == Some("b"));
    }

    /// S3 버킷에서(접두사·경로 방식·http): `--list`로 키를 보고 `--file` 키로 복구한다 — 명령 그대로(`run`).
    #[test]
    fn restores_from_an_s3_bucket() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let b = rt.block_on(backup(false));
        let s3 = rt.block_on(orbivisor_store::fake_s3::FakeS3::start(
            "bk", "AKID", "SECRET",
        ));
        let key = "state/0190a5b2-0000-7000-8000-000000000001/20261222T023000Z.osb";
        rt.block_on(orbivisor_store::Backend::put(
            &orbivisor_store::backend::s3::S3Backend::new(&s3.target(Some("site-a")), 1).unwrap(),
            key,
            b.bytes.clone(),
        ))
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        set_node_id(&data, b.nodes[0].0);
        let creds = dir.path().join("s3.cred");
        std::fs::write(&creds, "access_key_id = AKID\nsecret_access_key = SECRET\n").unwrap();
        let rk = dir.path().join("rk");
        std::fs::write(&rk, format!("{}\n", b.key.recovery_key())).unwrap();
        let config: crate::config::Config = toml::from_str(&format!(
            "name = \"n\"\naddress = \"10.0.0.9\"\ndata_dir = {:?}",
            data.display().to_string()
        ))
        .unwrap();
        let s3_args = |insecure_http: bool| S3Args {
            s3: Some(s3.endpoint()),
            bucket: Some("bk".into()),
            region: "us-east-1".into(),
            prefix: Some("site-a".into()),
            path_style: true,
            s3_credentials: Some(creds.clone()),
            s3_ca_file: None,
            insecure_http,
        };
        let args = |list: bool, insecure_http: bool| Args {
            file: (!list).then(|| key.to_string()),
            recovery_key_file: Some(rk.clone()),
            ca_recovery_code_file: None,
            as_node: None,
            force: false,
            yes: false,
            list,
            s3: s3_args(insecure_http),
        };
        // http 끝점은 `--insecure-http`가 있어야 한다.
        assert!(run(&config, args(true, false)).is_err());
        assert_eq!(
            rt.block_on(list_s3(&s3_backend(&s3_args(true)).unwrap()))
                .unwrap(),
            vec![(key.to_string(), b.bytes.len() as u64)]
        );
        run(&config, args(true, true)).unwrap();
        run(&config, args(false, true)).unwrap();
        let c = rt.block_on(open(&data));
        let hold = c
            .get_by_name::<ClusterSpec>("prod")
            .unwrap()
            .unwrap()
            .spec
            .restore_hold
            .unwrap();
        assert_eq!(hold.file, key);
        rt.block_on(c.shutdown()).unwrap();
    }

    #[test]
    fn times_are_shown_in_utc() {
        assert_eq!(format_time(1_766_370_600), "2025-12-22T02:30:00Z");
    }
}
