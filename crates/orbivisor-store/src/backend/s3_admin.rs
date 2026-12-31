//! S3 버킷의 관리(계획 195 2부): 이 노드의 게이트웨이에 버킷 주인으로 이어 버킷을 만들고, 설정을 맞추고, 비우고, 지운다.
//!
//! 비우기를 `radosgw-admin bucket rm --purge-objects`로 하지 않는다. 그 명령은 객체 잠금을 지나친다. 여기서는 잠긴 버전을 게이트웨이가
//! 스스로 지킨다.

use std::fmt::Write as _;
use std::time::Duration;

use bytes::Bytes;
use hyper::{Method, StatusCode};
use orbivisor_types::backup_store::{BucketVersioning, ObjectLockMode, S3Target};
use orbivisor_types::bucket_policy::same_policy;
use orbivisor_types::ceph::S3Keys;
use thiserror::Error;

use super::StoreError;
use super::s3::{
    Reply, S3Backend, child_text, error_code, error_text, parse_object_lock, parse_versioning,
    parse_versions,
};

/// 호출 하나를 기다리는 시간. OSD를 잃으면 게이트웨이가 40초 넘게 멈출 수 있다.
const LIMIT: Duration = Duration::from_secs(60);
/// 한 번에 지우는 객체 수(S3의 상한)
const PAGE: &str = "1000";

/// 새 ACL로 공개하는 것을 막고, 있는 공개 ACL은 듣지 않는다. 정책 쪽 둘은 켜지 않는다: 켜면 우리 정책도 막힌다.
const PUBLIC_ACCESS: &str = "<PublicAccessBlockConfiguration \
     xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
     <BlockPublicAcls>true</BlockPublicAcls><IgnorePublicAcls>true</IgnorePublicAcls>\
     <BlockPublicPolicy>false</BlockPublicPolicy>\
     <RestrictPublicBuckets>false</RestrictPublicBuckets></PublicAccessBlockConfiguration>";

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum S3AdminError {
    #[error("the S3 gateway does not answer: {0}")]
    Unreachable(String),
    #[error("the S3 gateway refused: {0}")]
    Refused(String),
    #[error("the bucket is not empty")]
    NotEmpty,
}

impl From<StoreError> for S3AdminError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Unavailable(t) => Self::Unreachable(t),
            StoreError::Denied(t) | StoreError::Rejected(t) | StoreError::Invalid(t) => {
                Self::Refused(t)
            }
            other => Self::Refused(other.to_string()),
        }
    }
}

type Result<T> = std::result::Result<T, S3AdminError>;

/// 버킷에 바라는 설정
#[derive(Clone, Copy, Debug)]
pub struct BucketConfig<'a> {
    pub policy: &'a str,
    pub versioning: bool,
    /// 객체 잠금(COMPLIANCE)의 기본 기간. 잠금을 켜서 만든 버킷만
    pub lock_days: Option<u16>,
    pub lifecycle: &'a str,
}

/// 이 노드의 게이트웨이에 있는 버킷 하나
#[derive(Debug)]
pub struct S3Admin {
    s3: S3Backend,
    /// `/버킷/`
    path: String,
}

fn refused(r: &Reply) -> S3AdminError {
    S3AdminError::Refused(error_text(r))
}

fn done(r: &Reply) -> Result<()> {
    if r.status.is_success() {
        Ok(())
    } else {
        Err(refused(r))
    }
}

impl S3Admin {
    /// 127.0.0.1의 `port`에 잇는다. 인증서는 이 노드의 게이트웨이가 쓰는 `cert_pem`과 꼭 같아야 한다.
    pub fn local(
        port: u16,
        host: &str,
        cert_pem: &str,
        keys: &S3Keys,
        bucket: &str,
    ) -> Result<Self> {
        let target = S3Target {
            endpoint: format!("https://{host}:{port}"),
            region: "us-east-1".into(),
            bucket: bucket.into(),
            prefix: None,
            path_style: true,
            ca_pem: None,
            access_key_id: keys.access_key.clone(),
            secret_access_key: keys.secret_key.expose().into(),
            insecure_http: false,
        };
        Ok(Self {
            s3: S3Backend::local(&target, cert_pem, LIMIT)?,
            path: format!("/{bucket}/"),
        })
    }

    async fn send(
        &self,
        method: Method,
        query: &[(&str, &str)],
        headers: &[(String, String)],
        body: Bytes,
    ) -> Result<Reply> {
        self.send_to(method, &self.path, query, headers, body).await
    }

    async fn send_to(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        headers: &[(String, String)],
        body: Bytes,
    ) -> Result<Reply> {
        let query: Vec<_> = query
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Ok(self.s3.request(method, path, &query, headers, body).await?)
    }

    /// 우리 것인 버킷이 있는지. 다른 사용자의 것이면 오류다.
    pub async fn exists(&self) -> Result<bool> {
        let r = self.send(Method::HEAD, &[], &[], Bytes::new()).await?;
        match r.status {
            StatusCode::NOT_FOUND => Ok(false),
            StatusCode::FORBIDDEN => Err(S3AdminError::Refused(
                "another gateway user owns a bucket with this name".into(),
            )),
            _ => done(&r).map(|()| true),
        }
    }

    /// 버킷을 만든다. `lock`이면 객체 잠금을 켠다(만들 때만 된다).
    pub async fn create(&self, lock: bool) -> Result<()> {
        let mut headers = Vec::new();
        if lock {
            headers.push((
                "x-amz-bucket-object-lock-enabled".to_string(),
                "true".to_string(),
            ));
        }
        done(&self.send(Method::PUT, &[], &headers, Bytes::new()).await?)
    }

    /// 버킷 설정 `what`의 지금 문서. 없으면 None
    async fn document(&self, what: &str) -> Result<Option<String>> {
        let r = self
            .send(Method::GET, &[(what, "")], &[], Bytes::new())
            .await?;
        if r.status == StatusCode::NOT_FOUND
            && error_code(&r.body).is_some_and(|c| c != "NoSuchBucket")
        {
            return Ok(None);
        }
        done(&r)?;
        String::from_utf8(r.body.to_vec())
            .map(Some)
            .map_err(|_| S3AdminError::Refused(format!("unreadable {what} document")))
    }

    async fn put(&self, what: &str, document: String) -> Result<()> {
        let r = self
            .send(Method::PUT, &[(what, "")], &[], document.into())
            .await?;
        done(&r).map_err(|e| match e {
            S3AdminError::Refused(t) => S3AdminError::Refused(format!("{what}: {t}")),
            e => e,
        })
    }

    /// 객체 잠금을 켜서 만든 버킷인지
    pub async fn has_lock(&self) -> Result<bool> {
        Ok(self.document("object-lock").await?.is_some())
    }

    /// 정책만 맞춘다. 바꿨으면 참이다.
    pub async fn set_policy(&self, policy: &str) -> Result<bool> {
        let now = self.document("policy").await?;
        if now.is_some_and(|p| same_policy(&p, policy)) {
            return Ok(false);
        }
        self.put("policy", policy.into()).await.map(|()| true)
    }

    /// 설정을 맞추고 바꾼 것의 이름을 돌려준다. 이미 같은 것은 쓰지 않는다.
    pub async fn sync(&self, want: &BucketConfig<'_>) -> Result<Vec<&'static str>> {
        let mut changed = Vec::new();
        if self.set_policy(want.policy).await? {
            changed.push("policy");
        }
        let now = self.document("versioning").await?.unwrap_or_default();
        let status = match (want.versioning, parse_versioning(now.as_bytes())?) {
            (true, BucketVersioning::Enabled) => None,
            // 한 번도 켜지 않은 것과 꺼 둔 것은 새 버전을 만들지 않는 점이 같다.
            (false, BucketVersioning::Disabled | BucketVersioning::Suspended) => None,
            (true, _) => Some("Enabled"),
            (false, _) => Some("Suspended"),
        };
        if let Some(status) = status {
            let doc = format!(
                "<VersioningConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
                 <Status>{status}</Status></VersioningConfiguration>"
            );
            self.put("versioning", doc).await?;
            changed.push("versioning");
        }
        if let Some(days) = want.lock_days {
            let now = self.document("object-lock").await?;
            let now = now.map(|d| parse_object_lock(d.as_bytes())).transpose()?;
            if now != Some((Some(ObjectLockMode::Compliance), Some(days.into()))) {
                let doc = format!(
                    "<ObjectLockConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
                     <ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention>\
                     <Mode>COMPLIANCE</Mode><Days>{days}</Days></DefaultRetention></Rule>\
                     </ObjectLockConfiguration>"
                );
                self.put("object-lock", doc).await?;
                changed.push("object-lock");
            }
        }
        for (what, want) in [
            ("lifecycle", want.lifecycle),
            ("publicAccessBlock", PUBLIC_ACCESS),
        ] {
            let now = self.document(what).await?;
            if !now.is_some_and(|d| same_xml(&d, want)) {
                self.put(what, want.into()).await?;
                changed.push(what);
            }
        }
        Ok(changed)
    }

    /// 객체나 옛 버전, 삭제 표시, 끝나지 않은 나눠 올리기가 남았는지
    pub async fn is_empty(&self) -> Result<bool> {
        Ok(self.versions("1").await?.is_empty() && self.uploads("1").await?.is_empty())
    }

    /// (키, 버전) 한 쪽. 처음부터 읽는다.
    async fn versions(&self, max: &str) -> Result<Vec<(String, String)>> {
        let xml = self.list(&[("versions", ""), ("max-keys", max)]).await?;
        let (list, _) = parse_versions(&xml)?;
        list.into_iter()
            .map(|v| Ok((decoded(&v.key)?, v.version_id)))
            .collect()
    }

    /// 끝나지 않은 나눠 올리기의 (키, 번호) 한 쪽
    async fn uploads(&self, max: &str) -> Result<Vec<(String, String)>> {
        let xml = self.list(&[("uploads", ""), ("max-uploads", max)]).await?;
        let doc = document(&xml)?;
        let list = doc.root_element().children();
        list.filter(|n| n.tag_name().name() == "Upload")
            .map(|n| {
                let field = |name| {
                    child_text(n, name).ok_or_else(|| S3AdminError::Refused(UNREADABLE.into()))
                };
                Ok((decoded(&field("Key")?)?, field("UploadId")?))
            })
            .collect()
    }

    async fn list(&self, query: &[(&str, &str)]) -> Result<String> {
        // 키에는 XML에 적을 수 없는 글자도 들 수 있다.
        let query = [query, &[("encoding-type", "url")]].concat();
        let r = self.send(Method::GET, &query, &[], Bytes::new()).await?;
        done(&r)?;
        String::from_utf8(r.body.to_vec()).map_err(|_| S3AdminError::Refused(UNREADABLE.into()))
    }

    /// 객체와 옛 버전, 삭제 표시, 끝나지 않은 나눠 올리기를 한 쪽 지우고 그 목록을 돌려준다. 비었으면 빈 목록이다. 잠긴 버전이 있으면 오류다.
    pub async fn clear_page(&self) -> Result<Vec<(String, String)>> {
        let mut uploads = self.uploads(PAGE).await?;
        for (key, id) in &uploads {
            self.delete_one(key, ("uploadId", id)).await?;
        }
        let versions = self.versions(PAGE).await?;
        let (plain, odd): (Vec<_>, Vec<_>) = versions.iter().partition(|(k, _)| xml_safe(k));
        for (key, id) in odd {
            self.delete_one(key, ("versionId", id)).await?;
        }
        if !plain.is_empty() {
            let mut body = String::from("<Delete><Quiet>true</Quiet>");
            for (key, id) in &plain {
                let _ = write!(
                    body,
                    "<Object><Key>{}</Key><VersionId>{}</VersionId></Object>",
                    xml_escape(key),
                    xml_escape(id)
                );
            }
            body.push_str("</Delete>");
            let r = self
                .send(Method::POST, &[("delete", "")], &[], body.into())
                .await?;
            done(&r)?;
            let xml = std::str::from_utf8(&r.body).unwrap_or_default();
            let doc = document(xml)?;
            let mut nodes = doc.root_element().children();
            if let Some(e) = nodes.find(|n| n.tag_name().name() == "Error") {
                let code = child_text(e, "Code").unwrap_or_default();
                return Err(S3AdminError::Refused(format!(
                    "cannot delete an object: {code}"
                )));
            }
        }
        uploads.extend(versions);
        Ok(uploads)
    }

    async fn delete_one(&self, key: &str, id: (&str, &str)) -> Result<()> {
        let path = format!("{}{key}", self.path);
        let r = self
            .send_to(Method::DELETE, &path, &[id], &[], Bytes::new())
            .await?;
        if r.status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        done(&r)
    }

    /// 빈 버킷을 지운다. 없으면 된 것으로 본다.
    pub async fn delete(&self) -> Result<()> {
        let r = self.send(Method::DELETE, &[], &[], Bytes::new()).await?;
        match error_code(&r.body).as_deref() {
            Some("NoSuchBucket") => Ok(()),
            Some("BucketNotEmpty") => Err(S3AdminError::NotEmpty),
            _ => done(&r),
        }
    }
}

const UNREADABLE: &str = "unreadable list";

fn document(xml: &str) -> Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse(xml).map_err(|_| S3AdminError::Refused(UNREADABLE.into()))
}

fn decoded(key: &str) -> Result<String> {
    percent_decode(key).ok_or_else(|| S3AdminError::Refused(UNREADABLE.into()))
}

/// XML 1.0에 그대로 적을 수 있는지(줄바꿈은 읽는 쪽이 바꿀 수 있다)
fn xml_safe(s: &str) -> bool {
    !s.chars()
        .any(|c| c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}'))
}

pub(crate) fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(crate) fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// 두 설정이 같은 뜻인지: 차례와 빈 요소, 이름 공간을 보지 않는다.
fn same_xml(a: &str, b: &str) -> bool {
    fn shape(n: roxmltree::Node<'_, '_>) -> Option<String> {
        let mut inner: Vec<String> = n
            .children()
            .filter(|c| c.is_element())
            .filter_map(shape)
            .collect();
        if inner.is_empty() {
            let text = n.text().unwrap_or_default().trim();
            return (!text.is_empty()).then(|| format!("{}={text}", n.tag_name().name()));
        }
        inner.sort();
        Some(format!("{}({})", n.tag_name().name(), inner.join(",")))
    }
    let read = |s| {
        let doc = roxmltree::Document::parse(s).ok()?;
        Some(shape(doc.root_element()))
    };
    let a = read(a);
    a.is_some() && a == read(b)
}

#[cfg(test)]
mod tests {
    use orbivisor_types::bucket::{BucketLifecycle, BucketSpec};
    use orbivisor_types::bucket_policy::bucket_policy;
    use orbivisor_types::secret::Secret;

    use super::*;
    use crate::fake_gateway::FakeGateway;

    const HOST: &str = "s3.example.com";

    fn keys() -> S3Keys {
        S3Keys {
            access_key: "AK".into(),
            secret_key: Secret::new("s3cret-s3cret"),
        }
    }

    fn cert() -> (String, String) {
        let c = rcgen::generate_simple_self_signed([HOST.to_string()]).unwrap();
        (c.cert.pem(), c.signing_key.serialize_pem())
    }

    async fn gateway() -> (FakeGateway, String) {
        let (cert, key) = cert();
        (FakeGateway::start(&cert, &key, &keys()).await, cert)
    }

    fn admin(gw: &FakeGateway, cert: &str) -> S3Admin {
        S3Admin::local(gw.port(), HOST, cert, &keys(), "docs").unwrap()
    }

    #[tokio::test]
    async fn the_client_refuses_another_certificate() {
        let (gw, cert_pem) = gateway().await;
        let (other, _) = cert();
        let e = admin(&gw, &other).exists().await.unwrap_err();
        assert!(matches!(e, S3AdminError::Unreachable(_)), "{e}");
        assert!(gw.requests().is_empty());
        assert!(!admin(&gw, &cert_pem).exists().await.unwrap());
    }

    #[tokio::test]
    async fn settings_are_written_once_and_put_back() {
        let (gw, cert) = gateway().await;
        let a = admin(&gw, &cert);
        a.create(true).await.unwrap();
        assert!(a.exists().await.unwrap() && a.has_lock().await.unwrap());
        let spec = BucketSpec {
            versioning: true,
            lock_days: Some(30),
            lifecycle: BucketLifecycle {
                expire_days: Some(90),
                old_versions_days: Some(7),
            },
            ..Default::default()
        };
        let (policy, lifecycle) = (bucket_policy("docs", &[], 0), spec.lifecycle_xml());
        let want = BucketConfig {
            policy: &policy,
            versioning: true,
            lock_days: Some(30),
            lifecycle: &lifecycle,
        };
        let all = ["policy", "object-lock", "lifecycle", "publicAccessBlock"];
        assert_eq!(a.sync(&want).await.unwrap(), all);
        assert!(a.sync(&want).await.unwrap().is_empty());
        gw.with("docs", |b| {
            b.documents.remove("policy");
            let looser = b.documents["publicAccessBlock"].replace("true", "false");
            b.documents.insert("publicAccessBlock".into(), looser);
        });
        assert_eq!(
            a.sync(&want).await.unwrap(),
            ["policy", "publicAccessBlock"]
        );
        assert!(a.sync(&want).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn versioning_that_was_never_on_is_left_alone() {
        let (gw, cert) = gateway().await;
        let a = admin(&gw, &cert);
        a.create(false).await.unwrap();
        let lifecycle = BucketSpec::default().lifecycle_xml();
        let want = |versioning| BucketConfig {
            policy: "{}",
            versioning,
            lock_days: None,
            lifecycle: &lifecycle,
        };
        let changed = a.sync(&want(false)).await.unwrap();
        assert!(!changed.contains(&"versioning"));
        assert_eq!(a.sync(&want(true)).await.unwrap(), ["versioning"]);
        assert_eq!(a.sync(&want(false)).await.unwrap(), ["versioning"]);
        assert!(gw.with("docs", |b| b.documents["versioning"].contains("Suspended")));
        assert!(a.sync(&want(false)).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn clearing_takes_versions_markers_and_uploads() {
        let (gw, cert) = gateway().await;
        let a = admin(&gw, &cert);
        a.create(false).await.unwrap();
        assert!(a.is_empty().await.unwrap());
        gw.with("docs", |b| {
            for i in 0..1500 {
                b.objects.insert((format!("a/{i}"), "null".into()), false);
            }
            b.objects
                .insert(("<&\"한글> +%.txt".into(), "v1".into()), false);
            b.objects.insert(("\u{1}odd\n".into(), "v1".into()), false);
            b.uploads.insert(("big file".into(), "u-1".into()));
        });
        assert_eq!(a.delete().await, Err(S3AdminError::NotEmpty));
        assert!(!a.is_empty().await.unwrap());
        let mut pages = Vec::new();
        loop {
            match a.clear_page().await.unwrap().len() {
                0 => break,
                n => pages.push(n),
            }
        }
        assert_eq!(pages, [1001, 502]);
        a.delete().await.unwrap();
        assert!(!a.exists().await.unwrap());
        a.delete().await.unwrap();
    }

    #[tokio::test]
    async fn a_locked_version_stops_the_clearing() {
        let (gw, cert) = gateway().await;
        let a = admin(&gw, &cert);
        a.create(true).await.unwrap();
        gw.with("docs", |b| {
            b.objects.insert(("kept".into(), "v1".into()), true);
        });
        let e = a.clear_page().await.unwrap_err();
        assert_eq!(
            e.to_string(),
            "the S3 gateway refused: cannot delete an object: AccessDenied"
        );
        assert!(gw.with("docs", |b| b.objects.len()) == 1);
    }

    #[test]
    fn xml_that_means_the_same_is_the_same() {
        let ours = BucketSpec::default().lifecycle_xml();
        // 게이트웨이는 차례를 바꾸고 이름 공간과 빈 요소를 다르게 적는다.
        let theirs = "<LifecycleConfiguration xmlns=\"x\"><Rule><Status>Enabled</Status>\
             <ID>orbivisor</ID><Prefix/><AbortIncompleteMultipartUpload>\
             <DaysAfterInitiation>7</DaysAfterInitiation></AbortIncompleteMultipartUpload>\
             </Rule></LifecycleConfiguration>";
        assert!(same_xml(&ours, theirs));
        assert!(!same_xml(&ours, &theirs.replace('7', "8")));
        assert!(!same_xml(&ours, "not xml"));
        assert!(!same_xml("not xml", "not xml"));
    }
}
