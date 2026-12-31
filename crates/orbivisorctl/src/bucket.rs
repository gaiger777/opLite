//! S3 버킷과 접근 키(계획 195 2부): `bucket …`, `bucket key …`.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Args, Subcommand, ValueEnum};
use orbivisor_types::bucket::{BucketKey, BucketLifecycle, KeyAccess, S3Bucket};
use orbivisor_types::task::now_ms;
use serde_json::{Value, json};

use crate::access::resolve_folder;
use crate::cli::parse_size;
use crate::client::{Client, seg};
use crate::output::{bytes, cell, json as print_json, table};

const DAY_MS: u64 = 24 * 3_600_000;

/// `bucket`
#[derive(Debug, Subcommand)]
pub(crate) enum BucketCmd {
    /// 버킷 목록
    List,
    /// 버킷 하나(JSON)
    Get { bucket: String },
    /// 버킷을 생성한다. S3가 활성화되어 있어야 한다(`ceph s3 enable`).
    Create {
        name: String,
        #[command(flatten)]
        settings: SettingArgs,
        /// 버전 관리를 켠다.
        #[arg(long)]
        versioning: bool,
        /// 객체 잠금을 켠다. 모든 새 객체는 이 기간(일) 동안 삭제할 수 없다. 생성할 때만 켤 수 있으며 버전 관리가 함께 켜진다.
        #[arg(long, value_name = "DAYS")]
        lock_days: Option<u16>,
        /// 스토리지 폴더(기본: 루트)
        #[arg(long)]
        folder: Option<String>,
    },
    /// 제한, 버전 관리, 자동 삭제 규칙을 수정한다.
    Set {
        bucket: String,
        #[command(flatten)]
        settings: SettingArgs,
        /// 크기 제한을 해제한다.
        #[arg(long, conflicts_with = "quota")]
        no_quota: bool,
        /// 객체 수 제한을 해제한다.
        #[arg(long, conflicts_with = "max_objects")]
        no_max_objects: bool,
        /// 버전 관리를 켜거나 끈다. 꺼도 기존 버전은 유지된다.
        #[arg(long, value_enum)]
        versioning: Option<OnOff>,
        /// 객체 잠금 기간(일). 이후에 업로드하는 객체부터 적용된다.
        #[arg(long, value_name = "DAYS")]
        lock_days: Option<u16>,
        /// 자동 삭제 규칙을 모두 해제한다.
        #[arg(long, conflicts_with_all = ["expire_days", "old_versions_days"])]
        no_expire: bool,
    },
    /// 버킷과 접근 키를 삭제한다. 비어 있지 않은 버킷은 `--purge`가 필요하다.
    Delete {
        bucket: String,
        /// 버킷 안의 모든 객체와 버전까지 삭제한다.
        #[arg(long)]
        purge: bool,
        /// 삭제를 확인한다.
        #[arg(long)]
        yes: bool,
    },
    /// S3 클라이언트에 입력할 엔드포인트와 리전
    Connection {
        bucket: String,
        /// 클라이언트가 신뢰해야 하는 CA 인증서(PEM)를 이 파일에 저장한다.
        #[arg(long, value_name = "FILE")]
        ca_file: Option<PathBuf>,
    },
    /// 버킷의 접근 키
    Key {
        #[command(subcommand)]
        cmd: KeyCmd,
    },
}

/// 제한과 자동 삭제 규칙
#[derive(Debug, Default, Args)]
pub(crate) struct SettingArgs {
    /// 크기 제한. 단위 K, M, G, T(1024 배수)
    #[arg(long, value_parser = parse_size)]
    quota: Option<u64>,
    /// 객체 수 제한
    #[arg(long, value_name = "N")]
    max_objects: Option<u64>,
    /// 업로드한 지 이 기간(일)이 지난 객체를 자동으로 삭제한다.
    #[arg(long, value_name = "DAYS")]
    expire_days: Option<u16>,
    /// 이전 버전이 된 지 이 기간(일)이 지난 객체를 자동으로 삭제한다.
    #[arg(long, value_name = "DAYS")]
    old_versions_days: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum OnOff {
    On,
    Off,
}

/// `bucket key`
#[derive(Debug, Subcommand)]
pub(crate) enum KeyCmd {
    List {
        bucket: String,
    },
    /// 접근 키를 생성한다. 비밀 키는 한 번만 출력된다.
    Create {
        bucket: String,
        name: String,
        #[arg(long, value_enum, default_value_t = Access::ReadWrite)]
        access: Access,
        /// 이 기간(일)이 지나면 만료된다.
        #[arg(long, value_name = "DAYS", value_parser = clap::value_parser!(u32).range(1..=3650))]
        expires_in: Option<u32>,
        /// 이 주소(CIDR)에서만 사용할 수 있다. 쉼표로 구분한다.
        #[arg(long = "source", value_name = "CIDR", value_delimiter = ',')]
        sources: Vec<String>,
        #[command(flatten)]
        output: SecretFile,
    },
    /// 접근 키의 권한, 만료, 허용 주소를 수정하거나 비활성화한다.
    Set {
        bucket: String,
        name: String,
        #[arg(long, value_enum)]
        access: Option<Access>,
        /// 지금부터 이 기간(일)이 지나면 만료된다.
        #[arg(long, value_name = "DAYS", value_parser = clap::value_parser!(u32).range(1..=3650))]
        expires_in: Option<u32>,
        /// 만료를 해제한다.
        #[arg(long, conflicts_with = "expires_in")]
        no_expiry: bool,
        /// 허용 주소(CIDR)를 이 목록으로 바꾼다. 쉼표로 구분한다.
        #[arg(long = "source", value_name = "CIDR", value_delimiter = ',')]
        sources: Vec<String>,
        /// 모든 주소에서 사용할 수 있게 한다.
        #[arg(long, conflicts_with = "sources")]
        any_source: bool,
        /// 접근 키를 비활성화한다.
        #[arg(long)]
        disable: bool,
        /// 비활성화한 접근 키를 다시 활성화한다.
        #[arg(long, conflicts_with = "disable")]
        enable: bool,
    },
    /// 같은 권한의 새 키로 교체한다. 이전 키는 중복 기간 동안 `이름-old`로 유지된다.
    Rotate {
        bucket: String,
        name: String,
        /// 이전 키를 유지할 시간(0~168)
        #[arg(long, value_name = "HOURS", default_value_t = 24)]
        overlap: u16,
        #[command(flatten)]
        output: SecretFile,
    },
    /// 접근 키를 즉시 삭제한다. 업로드한 객체는 유지된다.
    Delete {
        bucket: String,
        name: String,
        /// 삭제를 확인한다.
        #[arg(long)]
        yes: bool,
    },
}

/// 비밀 키를 받을 곳
#[derive(Debug, Default, Args)]
pub(crate) struct SecretFile {
    /// 접근 키를 화면에 출력하지 않고 새 파일(권한 0600)에 AWS 자격 증명 형식으로 저장한다.
    #[arg(short = 'O', long = "out", value_name = "FILE")]
    out: Option<PathBuf>,
}

/// 접근 키로 할 수 있는 작업
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Access {
    /// 목록, 다운로드, 업로드, 삭제
    ReadWrite,
    /// 목록과 다운로드
    ReadOnly,
    /// 업로드만
    WriteOnly,
}

impl From<Access> for KeyAccess {
    fn from(a: Access) -> Self {
        match a {
            Access::ReadWrite => Self::ReadWrite,
            Access::ReadOnly => Self::ReadOnly,
            Access::WriteOnly => Self::WriteOnly,
        }
    }
}

fn typed<T: serde::de::DeserializeOwned>(v: &Value) -> anyhow::Result<T> {
    serde_json::from_value(v.clone()).context("unexpected bucket in the API reply")
}

fn path(bucket: &str) -> String {
    format!("/buckets/{}", seg(bucket))
}

fn key_path(bucket: &str, name: &str) -> String {
    format!("{}/keys/{}", path(bucket), seg(name))
}

fn state(b: &S3Bucket) -> String {
    match (&b.status.error, b.status.deleting, b.status.ready) {
        (Some(e), ..) => format!("error: {e}"),
        (_, true, _) => "deleting".into(),
        (_, _, true) => "ready".into(),
        _ => "creating".into(),
    }
}

fn key_state(k: &BucketKey, now: u64) -> &'static str {
    match () {
        () if k.access_key.is_none() => "creating",
        () if k.disabled => "disabled",
        () if k.expired(now) => "expired",
        () if k.replaced => "rotated out",
        () => "active",
    }
}

fn optional<T: ToString>(n: Option<T>) -> String {
    n.map_or("-".into(), |n| n.to_string())
}

fn size(n: Option<u64>) -> String {
    n.map_or("-".into(), |n| bytes(&n.into()))
}

fn in_days(days: u32) -> u64 {
    now_ms() + u64::from(days) * DAY_MS
}

/// `bucket`
pub(crate) async fn bucket(
    client: &Client,
    cmd: BucketCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        BucketCmd::List => {
            let list = client.get("/buckets").await?;
            if json_out {
                print_json(out, &list)?;
                return Ok(());
            }
            let buckets: Vec<S3Bucket> = typed(&list["items"])?;
            let rows: Vec<Vec<String>> = buckets
                .iter()
                .map(|b| {
                    vec![
                        b.name.clone(),
                        size(b.status.used_bytes),
                        size(b.spec.quota_bytes),
                        optional(b.status.objects),
                        if b.spec.versioning { "on" } else { "off" }.into(),
                        b.spec.lock_days.map_or("-".into(), |d| format!("{d}d")),
                        b.spec.keys.len().to_string(),
                        state(b),
                    ]
                })
                .collect();
            let head = [
                "NAME", "USED", "LIMIT", "OBJECTS", "VERSIONS", "LOCK", "KEYS", "STATE",
            ];
            table(out, &head, &rows)?;
        }
        BucketCmd::Get { bucket } => print_json(out, &client.get(&path(&bucket)).await?)?,
        BucketCmd::Create {
            name,
            settings,
            versioning,
            lock_days,
            folder,
        } => {
            let mut spec = json!({
                "versioning": versioning || lock_days.is_some(),
                "lifecycle": BucketLifecycle {
                    expire_days: settings.expire_days,
                    old_versions_days: settings.old_versions_days,
                },
            });
            let limits = [
                ("quota_bytes", settings.quota),
                ("quota_objects", settings.max_objects),
                ("lock_days", lock_days.map(Into::into)),
            ];
            for (field, value) in limits {
                if let Some(v) = value {
                    spec[field] = json!(v);
                }
            }
            if let Some(folder) = folder {
                spec["folder"] = json!(resolve_folder(client, "storage", &folder).await?);
            }
            let body = json!({ "name": name, "spec": spec });
            let task = client.post("/buckets", &body).await?;
            client.wait_task(&task).await?;
            writeln!(out, "bucket {name} created")?;
            writeln!(
                out,
                "next: orbivisorctl bucket key create {name} <key name>"
            )?;
        }
        BucketCmd::Set {
            bucket,
            settings,
            no_quota,
            no_max_objects,
            versioning,
            lock_days,
            no_expire,
        } => {
            let mut body = json!({});
            if settings.quota.is_some() || no_quota {
                body["quota_bytes"] = json!(settings.quota);
            }
            if settings.max_objects.is_some() || no_max_objects {
                body["quota_objects"] = json!(settings.max_objects);
            }
            if let Some(v) = versioning {
                body["versioning"] = json!(v == OnOff::On);
            }
            if lock_days.is_some() {
                body["lock_days"] = json!(lock_days);
            }
            let rules = (settings.expire_days, settings.old_versions_days);
            if no_expire {
                body["lifecycle"] = json!({});
            } else if rules != (None, None) {
                // API는 규칙을 통째로 바꾼다. 적지 않은 규칙은 그대로 둔다.
                let now: S3Bucket = typed(&client.get(&path(&bucket)).await?)?;
                body["lifecycle"] = json!(BucketLifecycle {
                    expire_days: rules.0.or(now.spec.lifecycle.expire_days),
                    old_versions_days: rules.1.or(now.spec.lifecycle.old_versions_days),
                });
            }
            if body == json!({}) {
                bail!("give a setting to change; see orbivisorctl bucket set --help");
            }
            let task = client.patch(&path(&bucket), &body).await?;
            client.wait_task(&task).await?;
            writeln!(out, "bucket {bucket} updated")?;
        }
        BucketCmd::Delete { bucket, purge, yes } => {
            if !yes {
                let what = if purge { " and every object in it" } else { "" };
                bail!("this deletes bucket {bucket}{what} and its access keys; add --yes to go on");
            }
            let query = if purge { "?purge=true" } else { "" };
            let task = client.delete(&format!("{}{query}", path(&bucket))).await?;
            client.wait_task(&task).await?;
            writeln!(out, "bucket {bucket} deleted")?;
        }
        BucketCmd::Connection { bucket, ca_file } => {
            let c = client.get(&format!("{}/connection", path(&bucket))).await?;
            if let Some(file) = &ca_file {
                let pem = c["ca_pem"].as_str();
                let pem = pem.context(
                    "the S3 certificate is not from the cluster CA, so there is no CA file to save",
                )?;
                std::fs::write(file, pem)
                    .with_context(|| format!("cannot write {}", file.display()))?;
            }
            if json_out {
                print_json(out, &c)?;
                return Ok(());
            }
            writeln!(out, "endpoint: {}", cell(&c["endpoint"]))?;
            writeln!(out, "region:   {}", cell(&c["region"]))?;
            writeln!(out, "bucket:   {bucket}")?;
            match &ca_file {
                Some(file) => writeln!(out, "CA file:  {}", file.display())?,
                None if c["ca_pem"].is_string() => writeln!(
                    out,
                    "the certificate is from the cluster CA; save it for your client with --ca-file FILE"
                )?,
                None => {}
            }
        }
        BucketCmd::Key { cmd } => key(client, cmd, json_out, out).await?,
    }
    Ok(())
}

async fn key(
    client: &Client,
    cmd: KeyCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        KeyCmd::List { bucket } => {
            let b: S3Bucket = typed(&client.get(&path(&bucket)).await?)?;
            if json_out {
                print_json(out, &json!(b.spec.keys))?;
                return Ok(());
            }
            let now = now_ms();
            let rows: Vec<Vec<String>> = b
                .spec
                .keys
                .iter()
                .map(|k| {
                    let sources: Vec<String> = k.sources.iter().map(ToString::to_string).collect();
                    vec![
                        k.name.clone(),
                        optional(k.access_key.as_deref()),
                        k.access.as_str().replace('_', "-"),
                        k.expires_at
                            .map_or("never".into(), |t| crate::alerts::ms_time(&json!(t))),
                        if sources.is_empty() {
                            "any".into()
                        } else {
                            sources.join(",")
                        },
                        key_state(k, now).into(),
                    ]
                })
                .collect();
            let head = ["NAME", "ACCESS KEY", "ACCESS", "EXPIRES", "FROM", "STATE"];
            table(out, &head, &rows)?;
        }
        KeyCmd::Create {
            bucket,
            name,
            access,
            expires_in,
            sources,
            output,
        } => {
            let mut body =
                json!({ "name": name, "access": KeyAccess::from(access), "sources": sources });
            if let Some(days) = expires_in {
                body["expires_at"] = json!(in_days(days));
            }
            let file = output.open()?;
            let at = format!("{}/keys", path(&bucket));
            let made = output.keep(client.post(&at, &body).await, &file)?;
            show(&made, file, &output, json_out, out)?;
        }
        KeyCmd::Set {
            bucket,
            name,
            access,
            expires_in,
            no_expiry,
            sources,
            any_source,
            disable,
            enable,
        } => {
            let mut body = json!({});
            if let Some(access) = access {
                body["access"] = json!(KeyAccess::from(access));
            }
            if expires_in.is_some() || no_expiry {
                body["expires_at"] = json!(expires_in.map(in_days));
            }
            if !sources.is_empty() || any_source {
                body["sources"] = json!(sources);
            }
            if disable || enable {
                body["disabled"] = json!(disable);
            }
            if body == json!({}) {
                bail!("give a setting to change; see orbivisorctl bucket key set --help");
            }
            let task = client.patch(&key_path(&bucket, &name), &body).await?;
            client.wait_task(&task).await?;
            writeln!(out, "access key {name} of bucket {bucket} updated")?;
        }
        KeyCmd::Rotate {
            bucket,
            name,
            overlap,
            output,
        } => {
            let file = output.open()?;
            let at = format!("{}/rotate", key_path(&bucket, &name));
            let made = client.post(&at, &json!({ "overlap_hours": overlap })).await;
            let until = made.as_ref().ok().map(|m| m["old_expires_at"].clone());
            show(&output.keep(made, &file)?, file, &output, json_out, out)?;
            if let Some(until) = until.filter(|u| overlap > 0 && u.is_u64()) {
                writeln!(
                    std::io::stderr(),
                    "the old key works until {} as {name}-old",
                    crate::alerts::ms_time(&until)
                )?;
            }
        }
        KeyCmd::Delete { bucket, name, yes } => {
            if !yes {
                bail!(
                    "programs that use access key {name} stop working at once; add --yes to go on"
                );
            }
            let task = client.delete(&key_path(&bucket, &name)).await?;
            client.wait_task(&task).await?;
            writeln!(out, "access key {name} of bucket {bucket} deleted")?;
        }
    }
    Ok(())
}

impl SecretFile {
    /// 키를 만들기 전에 연다: 만든 뒤에 쓰지 못하면 비밀 키를 다시 볼 수 없다. 있는 파일은 덮어쓰지 않는다.
    fn open(&self) -> anyhow::Result<Option<std::fs::File>> {
        use std::os::unix::fs::OpenOptionsExt;
        let Some(path) = &self.out else {
            return Ok(None);
        };
        let mut options = std::fs::OpenOptions::new();
        let file = options.write(true).create_new(true).mode(0o600).open(path);
        file.map(Some)
            .with_context(|| format!("cannot create {}", path.display()))
    }

    /// 키를 만들지 못했으면 빈 파일을 남기지 않는다.
    fn keep(
        &self,
        made: anyhow::Result<Value>,
        file: &Option<std::fs::File>,
    ) -> anyhow::Result<Value> {
        if let (Err(_), Some(_), Some(path)) = (&made, file, &self.out) {
            let _ = std::fs::remove_file(path);
        }
        made
    }
}

/// 만든 키를 한 번 보인다. 파일로 받으면 화면에는 비밀 키가 없다.
fn show(
    made: &Value,
    file: Option<std::fs::File>,
    output: &SecretFile,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let text = |field: &str| made[field].as_str().context("unexpected API reply");
    let (id, secret) = (text("access_key")?, text("secret_key")?);
    if let (Some(mut file), Some(path)) = (file, output.out.as_deref()) {
        write!(
            file,
            "[default]\naws_access_key_id = {id}\naws_secret_access_key = {secret}\n"
        )
        .with_context(|| lost(path))?;
        writeln!(out, "access key {id} saved to {}", path.display())?;
    } else if json_out {
        print_json(out, made)?;
    } else {
        writeln!(out, "access key: {id}")?;
        writeln!(out, "secret key: {secret}")?;
        writeln!(
            std::io::stderr(),
            "save the secret key now; it cannot be shown again"
        )?;
    }
    if made["applied"] != true {
        writeln!(
            std::io::stderr(),
            "the gateway does not accept this key yet; it will within 10 minutes"
        )?;
    }
    Ok(())
}

fn lost(path: &Path) -> String {
    format!(
        "the key was made but {} could not be written; rotate the key to get a new secret",
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::fake_api::{SeenLog, fake_api};

    const SECRET: &str = "s3cretS3CRET";

    async fn api() -> (Client, SeenLog) {
        fake_api(|method, path| {
            let key = |name: &str, extra: Value| {
                let mut key = json!({ "name": name, "uid": "ork-1", "access_key": "AK1",
                    "access": "write_only", "created_by": "admin", "created_at": 1 });
                for (k, v) in extra.as_object().unwrap() {
                    key[k] = v.clone();
                }
                key
            };
            let bucket = json!({
                "id": "00000000-0000-0000-0000-000000000007", "name": "logs", "revision": 1,
                "spec": { "quota_bytes": 1u64 << 30, "versioning": true, "lock_days": 30,
                    "lifecycle": { "expire_days": 90 },
                    "keys": [key("app", json!({ "sources": ["10.0.0.0/8"] })),
                        key("late", json!({ "expires_at": 1_700_000_000_000u64 })), key("off", json!({ "disabled": true }))] },
                "status": { "ready": true, "used_bytes": 1u64 << 29, "objects": 12 } });
            let task =
                json!({ "id": "t1", "name": "t1", "spec": {}, "status": { "state": "succeeded" } });
            let made = json!({ "name": "app", "access_key": "AK9", "secret_key": SECRET, "applied": true });
            let path = path.trim_start_matches("/api/v1");
            let body = match (method, path) {
                ("GET", "/buckets") => json!({ "items": [bucket] }),
                ("GET", "/buckets/logs/connection") => json!({
                    "endpoint": "https://s3.example.com", "region": "us-east-1", "ca_pem": "PEM" }),
                ("GET", p) if p.starts_with("/buckets") => bucket,
                ("POST", p) if p.contains("/keys") => made,
                _ => task,
            };
            (200, body)
        })
        .await
    }

    async fn run(client: &Client, line: &str) -> anyhow::Result<String> {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(subcommand)]
            cmd: BucketCmd,
        }
        let words = std::iter::once("bucket").chain(line.split_whitespace());
        let cmd = Cli::try_parse_from(words)?.cmd;
        let mut out = Vec::new();
        bucket(client, cmd, false, &mut out).await?;
        Ok(String::from_utf8(out).unwrap())
    }

    #[tokio::test]
    async fn lists_buckets_and_their_keys() {
        let (client, _) = api().await;
        let text = run(&client, "list").await.unwrap();
        for want in ["logs", "512", "12", "30d", "ready"] {
            assert!(text.contains(want), "{text}");
        }
        let text = run(&client, "key list logs").await.unwrap();
        for want in [
            "AK1",
            "write-only",
            "10.0.0.0/8",
            "2023-11-14T22:13:20Z",
            "expired",
            "disabled",
            "active",
        ] {
            assert!(text.contains(want), "{text}");
        }
        let text = run(&client, "connection logs").await.unwrap();
        assert!(text.contains("https://s3.example.com") && text.contains("--ca-file"));
    }

    /// 적지 않은 규칙은 그대로 두고, 적은 것만 보낸다.
    #[tokio::test]
    async fn a_change_sends_only_what_was_given() {
        let (client, seen) = api().await;
        run(&client, "set logs --old-versions-days 7 --no-quota")
            .await
            .unwrap();
        run(
            &client,
            "key set logs app --any-source --disable --no-expiry",
        )
        .await
        .unwrap();
        let sent: Vec<Value> = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.method() == "PATCH")
            .map(|s| s.body.clone())
            .collect();
        assert_eq!(
            sent,
            [
                json!({ "quota_bytes": null,
                    "lifecycle": { "expire_days": 90, "old_versions_days": 7 } }),
                json!({ "sources": [], "disabled": true, "expires_at": null }),
            ]
        );
        assert!(run(&client, "set logs").await.is_err());
        assert!(run(&client, "key set logs app").await.is_err());
    }

    #[tokio::test]
    async fn deleting_needs_yes() {
        let (client, seen) = api().await;
        for line in ["delete logs", "delete logs --purge", "key delete logs app"] {
            assert!(run(&client, line).await.is_err());
            run(&client, &format!("{line} --yes")).await.unwrap();
        }
        let seen = seen.lock().unwrap();
        let deletes: Vec<&str> = seen
            .iter()
            .filter(|s| s.method() == "DELETE")
            .map(|s| s.path().trim_start_matches("/api/v1"))
            .collect();
        assert_eq!(deletes.len(), 3, "{deletes:?}");
        assert!(!deletes[0].contains("purge") && deletes[1].contains("purge=true"));
    }

    /// 비밀 키는 화면에 한 번 나오거나 0600 새 파일에만 있다. 있는 파일은 건드리지 않고 키도 만들지 않는다.
    #[tokio::test]
    async fn the_secret_goes_to_one_place() {
        let (client, seen) = api().await;
        let text = run(&client, "key create logs app --access write-only")
            .await
            .unwrap();
        assert!(text.contains(SECRET), "{text}");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        let line = format!("key rotate logs app -O {}", file.display());
        let text = run(&client, &line).await.unwrap();
        assert!(text.contains("AK9") && !text.contains(SECRET), "{text}");
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(saved.contains(&format!("aws_secret_access_key = {SECRET}")));
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let before = seen.lock().unwrap().len();
        assert!(run(&client, &line).await.is_err());
        assert_eq!(seen.lock().unwrap().len(), before);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
    }
}
