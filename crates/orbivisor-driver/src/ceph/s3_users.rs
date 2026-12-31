//! S3 버킷(계획 195 2부)의 mon 노드 쪽: 게이트웨이 사용자, 버킷의 제한과 사용량. 버킷의 나머지는 게이트웨이의 S3 API로 다룬다.
//!
//! 비밀 키는 게이트웨이가 만들어 명령의 표준 출력으로만 온다. 명령 줄에도 오류에도 싣지 않는다.

use std::collections::BTreeMap;

use orbivisor_types::bucket::{BucketKey, validate_name};
use orbivisor_types::bucket_policy::OWNER;
use orbivisor_types::ceph::{CephAdminReply, S3BucketUsage, S3Keys};
use orbivisor_types::secret::Secret;
use serde::Deserialize;

use super::host::{CephError, CephHost};

/// 없는 사용자에 대한 `radosgw-admin`의 말
const NO_USER: [&str; 3] = [
    "no user info saved",
    "user does not exist",
    "user not found",
];

#[derive(Deserialize)]
struct User {
    keys: Vec<UserKey>,
}

#[derive(Deserialize)]
struct UserKey {
    access_key: String,
    secret_key: Secret,
}

#[derive(Deserialize)]
struct Bucket {
    bucket: String,
    #[serde(default)]
    usage: BTreeMap<String, Usage>,
    bucket_quota: Quota,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    size_actual: u64,
    #[serde(default)]
    num_objects: u64,
}

#[derive(Deserialize)]
struct Quota {
    enabled: bool,
    max_size: i64,
    max_objects: i64,
}

/// 명령의 출력을 읽는다. serde의 오류에는 출력의 일부가 들 수 있어 싣지 않는다.
fn read<'a, T: Deserialize<'a>>(out: &'a [u8], what: &str) -> Result<T, CephError> {
    serde_json::from_slice(out)
        .map_err(|_| CephError::Command(format!("cannot read the answer of radosgw-admin: {what}")))
}

fn check_uid(uid: &str) -> Result<(), CephError> {
    match uid == OWNER || BucketKey::is_uid(uid) {
        true => Ok(()),
        false => Err(CephError::Command(format!("invalid gateway user {uid:?}"))),
    }
}

/// 접근 키의 사용자만. 버킷의 주인을 끄거나 지우면 모든 버킷이 멈춘다.
fn check_key_uid(uid: &str) -> Result<(), CephError> {
    match BucketKey::is_uid(uid) {
        true => Ok(()),
        false => Err(CephError::Command(format!(
            "invalid access key user {uid:?}"
        ))),
    }
}

fn keys(out: &[u8]) -> Result<CephAdminReply, CephError> {
    let user: User = read(out, "user")?;
    let key = user.keys.into_iter().next();
    let key = key.ok_or_else(|| CephError::Command("the gateway user has no key".into()))?;
    Ok(CephAdminReply {
        ok: true,
        keys: Some(S3Keys {
            access_key: key.access_key,
            secret_key: key.secret_key,
        }),
        ..Default::default()
    })
}

impl CephHost {
    /// 사용자 명령. 그 사용자가 없으면 `None`이다.
    async fn user_command(&self, args: &[&str]) -> Result<Option<Vec<u8>>, CephError> {
        match self.radosgw_admin(args).await {
            Ok(out) => Ok(Some(out)),
            Err(CephError::Command(e)) if NO_USER.iter().any(|t| e.contains(t)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub(super) async fn create_s3_user(&self, uid: &str) -> Result<CephAdminReply, CephError> {
        check_uid(uid)?;
        // 0은 수의 제한이 없음이고, 음수는 버킷을 만들지 못함이다.
        let max = if uid == OWNER { 0 } else { -1 };
        let out = self
            .radosgw_admin(&[
                "user",
                "create",
                &format!("--uid={uid}"),
                &format!("--display-name={uid}"),
                &format!("--max-buckets={max}"),
            ])
            .await?;
        keys(&out)
    }

    pub(super) async fn s3_user_key(&self, uid: &str) -> Result<CephAdminReply, CephError> {
        check_uid(uid)?;
        match self
            .user_command(&["user", "info", &format!("--uid={uid}")])
            .await?
        {
            Some(out) => keys(&out),
            None => Ok(CephAdminReply {
                detail: format!("gateway user {uid} does not exist"),
                ..Default::default()
            }),
        }
    }

    pub(super) async fn enable_s3_user(&self, uid: &str, on: bool) -> Result<(), CephError> {
        check_key_uid(uid)?;
        let verb = if on { "enable" } else { "suspend" };
        let done = self
            .user_command(&["user", verb, &format!("--uid={uid}")])
            .await?;
        if on && done.is_none() {
            return Err(CephError::Command(format!(
                "gateway user {uid} does not exist"
            )));
        }
        Ok(())
    }

    pub(super) async fn remove_s3_user(&self, uid: &str) -> Result<(), CephError> {
        check_key_uid(uid)?;
        self.user_command(&["user", "rm", &format!("--uid={uid}")])
            .await
            .map(drop)
    }

    pub(super) async fn set_s3_quota(
        &self,
        bucket: &str,
        bytes: Option<u64>,
        objects: Option<u64>,
    ) -> Result<(), CephError> {
        validate_name(bucket).map_err(|e| CephError::Command(e.to_string()))?;
        let target = ["--quota-scope=bucket", &format!("--bucket={bucket}")];
        if bytes.is_none() && objects.is_none() {
            let args = [&["quota", "disable"], &target[..]].concat();
            return self.radosgw_admin(&args).await.map(drop);
        }
        let limit = |n: Option<u64>| n.map_or("-1".into(), |n| n.to_string());
        let (size, count) = (
            format!("--max-size={}", limit(bytes)),
            format!("--max-objects={}", limit(objects)),
        );
        let args = [&["quota", "set"], &target[..], &[&size, &count]].concat();
        self.radosgw_admin(&args).await?;
        let args = [&["quota", "enable"], &target[..]].concat();
        self.radosgw_admin(&args).await.map(drop)
    }

    pub(super) async fn s3_usage(&self) -> Result<Vec<S3BucketUsage>, CephError> {
        let owner = format!("--uid={OWNER}");
        let Some(out) = self.user_command(&["bucket", "stats", &owner]).await? else {
            return Ok(Vec::new());
        };
        let buckets: Vec<Bucket> = read(&out, "bucket stats")?;
        let limit = |on: bool, n: i64| u64::try_from(n).ok().filter(|_| on);
        let usage = |b: Bucket| S3BucketUsage {
            bytes: b.usage.values().map(|u| u.size_actual).sum(),
            objects: b.usage.values().map(|u| u.num_objects).sum(),
            quota_bytes: limit(b.bucket_quota.enabled, b.bucket_quota.max_size),
            quota_objects: limit(b.bucket_quota.enabled, b.bucket_quota.max_objects),
            name: b.bucket,
        };
        Ok(buckets.into_iter().map(usage).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use orbivisor_types::ceph::CephAdminOp;

    use super::super::host::{CephOptions, CephPaths};
    use super::super::runner::{CmdOutput, FakeRunner};
    use super::*;

    const UID: &str = "ork-0123456789abcdef0123456789abcdef";
    const SECRET: &str = "s3cretS3CRETs3cretS3CRETs3cretS3CRETs3cr";

    fn env() -> (Arc<FakeRunner>, CephHost) {
        let fake = Arc::new(FakeRunner::new());
        let host = CephHost::new(fake.clone(), CephPaths::default(), CephOptions::default());
        (fake, host)
    }

    fn user() -> CmdOutput {
        CmdOutput::ok(format!(
            r#"{{"user_id":"{UID}","suspended":0,"max_buckets":-1,"keys":[{{"user":"{UID}","access_key":"AK1","secret_key":"{SECRET}"}}]}}"#
        ))
    }

    #[tokio::test]
    async fn a_secret_never_shows_in_debug_or_errors() {
        let (fake, host) = env();
        fake.reply("radosgw-admin user create", user());
        let op = CephAdminOp::S3UserCreate { uid: UID.into() };
        let reply = host.admin(&op).await.unwrap();
        assert_eq!(reply.keys.as_ref().unwrap().secret_key.expose(), SECRET);
        assert!(!format!("{reply:?}").contains(SECRET));
        // 모양이 다른 답을 읽지 못한 오류에도 없다.
        let odd = format!(r#"{{"keys":"{SECRET}"}}"#);
        fake.reply("radosgw-admin user create", CmdOutput::ok(odd));
        let error = host.admin(&op).await.unwrap_err();
        assert!(!format!("{error} {error:?}").contains(SECRET));
        assert!(fake.calls().iter().all(|c| !c.contains("secret")));
    }

    #[tokio::test]
    async fn key_users_cannot_make_buckets_and_the_owner_has_no_limit() {
        let (fake, host) = env();
        fake.reply("radosgw-admin user create", user());
        for uid in [UID, OWNER] {
            let op = CephAdminOp::S3UserCreate { uid: uid.into() };
            host.admin(&op).await.unwrap();
        }
        assert_eq!(
            fake.calls(),
            [
                format!(
                    "radosgw-admin user create --uid={UID} --display-name={UID} --max-buckets=-1"
                ),
                format!(
                    "radosgw-admin user create --uid={OWNER} --display-name={OWNER} --max-buckets=0"
                ),
            ]
        );
    }

    #[tokio::test]
    async fn names_are_checked_before_the_command() {
        let (fake, host) = env();
        let quota = |bucket: &str| CephAdminOp::S3BucketQuota {
            bucket: bucket.into(),
            bytes: None,
            objects: None,
        };
        let enable = |uid: &str| CephAdminOp::S3UserEnable {
            uid: uid.into(),
            on: false,
        };
        for op in [
            CephAdminOp::S3UserCreate { uid: "x".into() },
            CephAdminOp::S3UserKey {
                uid: format!("{UID} --yes"),
            },
            CephAdminOp::S3UserRemove { uid: OWNER.into() },
            enable(OWNER),
            enable("--all"),
            quota("--all"),
            quota("A"),
        ] {
            assert!(host.admin(&op).await.is_err(), "{op:?}");
        }
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn a_missing_user_is_only_an_error_when_it_is_needed() {
        let (fake, host) = env();
        for (verb, error) in [
            ("info", "could not fetch user info: no user info saved"),
            (
                "rm",
                "could not remove user: unable to remove user, user does not exist",
            ),
            (
                "suspend",
                "could not modify user: unable to modify user, user not found",
            ),
            (
                "enable",
                "could not modify user: unable to modify user, user not found",
            ),
        ] {
            let prefix = format!("radosgw-admin user {verb}");
            fake.reply(&prefix, CmdOutput::fail(22, error));
        }
        let uid = || UID.to_string();
        let info = host.admin(&CephAdminOp::S3UserKey { uid: uid() }).await;
        assert!(!info.unwrap().ok);
        let remove = CephAdminOp::S3UserRemove { uid: uid() };
        assert!(host.admin(&remove).await.unwrap().ok);
        let enable = |on| CephAdminOp::S3UserEnable { uid: uid(), on };
        assert!(host.admin(&enable(false)).await.unwrap().ok);
        assert!(host.admin(&enable(true)).await.is_err());
        // 다른 실패는 늘 오류다.
        fake.reply(
            "radosgw-admin user rm",
            CmdOutput::fail(1, "rados: timed out"),
        );
        assert!(host.admin(&remove).await.is_err());
    }

    #[tokio::test]
    async fn limits_are_set_together_and_turned_off_together() {
        let (fake, host) = env();
        let set = async |bytes, objects| {
            let op = CephAdminOp::S3BucketQuota {
                bucket: "docs".into(),
                bytes,
                objects,
            };
            host.admin(&op).await.unwrap();
        };
        set(Some(1 << 30), None).await;
        set(None, None).await;
        let at = "--quota-scope=bucket --bucket=docs";
        assert_eq!(
            fake.calls(),
            [
                format!("radosgw-admin quota set {at} --max-size=1073741824 --max-objects=-1"),
                format!("radosgw-admin quota enable {at}"),
                format!("radosgw-admin quota disable {at}"),
            ]
        );
    }

    #[tokio::test]
    async fn usage_counts_every_kind_of_object() {
        let (fake, host) = env();
        fake.reply(
            "radosgw-admin bucket stats --uid=orbivisor",
            CmdOutput::ok(
                r#"[{"bucket":"docs","owner":"orbivisor","usage":{"rgw.main":{"size":10,"size_actual":4096,"num_objects":2},"rgw.multimeta":{"size":0,"size_actual":4096,"num_objects":1}},"bucket_quota":{"enabled":true,"check_on_raw":false,"max_size":1048576,"max_size_kb":1024,"max_objects":-1}},
                {"bucket":"empty","usage":{},"bucket_quota":{"enabled":false,"max_size":5,"max_objects":5}}]"#,
            ),
        );
        let reply = host.admin(&CephAdminOp::S3Buckets).await.unwrap();
        assert_eq!(
            reply.buckets,
            [
                S3BucketUsage {
                    name: "docs".into(),
                    bytes: 8192,
                    objects: 3,
                    quota_bytes: Some(1 << 20),
                    quota_objects: None,
                },
                S3BucketUsage {
                    name: "empty".into(),
                    ..Default::default()
                },
            ]
        );
    }
}
