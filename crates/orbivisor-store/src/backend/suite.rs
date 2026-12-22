//! 백엔드 공통 시험 묶음: 메모리·로컬·S3(가짜 S3)가 같은 시험을 지난다. S3만의 다시 하기·실패 주입 시험도 여기.

use std::time::Duration;

use super::local::LocalBackend;
use super::mem::MemBackend;
use super::s3::S3Backend;
use super::{Backend, BucketProtection, StoreError, list_all};
use crate::fake_s3::{Conditional, FakeS3};
use orbivisor_types::backup_store::{BucketVersioning, ObjectLockMode};
use orbivisor_types::store_recover::{ObjectVersion, RecoverAction, plan};

/// 모든 버전을 쪽마다 모아 나열한다.
async fn all_versions(b: &dyn Backend, prefix: &str) -> Vec<ObjectVersion> {
    let mut out = Vec::new();
    let mut token = None;
    loop {
        let page = b.list_versions(prefix, token).await.unwrap();
        out.extend(page.versions);
        match page.next {
            Some(t) => token = Some(t),
            None => return out,
        }
    }
}

/// 버전 관리 갈래(계획 78): `clock`은 그 백엔드(가짜 S3면 그 바탕)의 시계·버전 관리 손잡이다. 쪽 크기 2.
async fn exercise_versions(b: &dyn Backend, clock: &MemBackend) {
    // 꺼진 버킷: 버전 id `null` 하나, 지우면 없어진다.
    clock.set_now(1000);
    b.put("v/off", b"1".to_vec()).await.unwrap();
    b.put("v/off", b"2".to_vec()).await.unwrap();
    let vs = all_versions(b, "v/").await;
    assert_eq!(vs.len(), 1, "{vs:?}");
    assert_eq!((vs[0].version_id.as_str(), vs[0].is_latest), ("null", true));
    b.delete("v/off").await.unwrap();
    assert!(all_versions(b, "v/").await.is_empty());

    // 켠 버킷: 쓰기마다 버전, 지우기는 표식
    clock.set_versioning(BucketVersioning::Enabled);
    b.put("v/m", b"one".to_vec()).await.unwrap();
    clock.set_now(1100);
    b.put("v/m", b"two".to_vec()).await.unwrap();
    b.put("v/n", b"n".to_vec()).await.unwrap();
    clock.set_now(1200);
    b.delete("v/m").await.unwrap();
    assert!(matches!(b.get("v/m").await, Err(StoreError::NotFound(_))));
    assert_eq!(b.head("v/m").await.unwrap(), None);
    assert_eq!(
        list_all(b, "v/")
            .await
            .unwrap()
            .iter()
            .map(|o| o.key.as_str())
            .collect::<Vec<_>>(),
        vec!["v/n"]
    );
    let vs = all_versions(b, "v/").await;
    let m: Vec<&ObjectVersion> = vs.iter().filter(|v| v.key == "v/m").collect();
    assert_eq!(m.len(), 3, "{vs:?}");
    // 새것부터: 표식(지금), 두 번째, 첫 번째
    assert!(m[0].delete_marker && m[0].is_latest && m[0].modified == 1200);
    assert!(!m[1].delete_marker && !m[1].is_latest && m[1].modified == 1100);
    assert_eq!(m[2].modified, 1000);
    assert_eq!(vs.len(), 4, "{vs:?}");
    // 그 시점(1050)의 버전을 되살린다 — 옛 버전은 남는다.
    let at_1050 = match plan(
        &vs.iter()
            .filter(|v| v.key == "v/m")
            .cloned()
            .collect::<Vec<_>>(),
        1050,
    ) {
        RecoverAction::Restore(id) => id,
        other => panic!("{other:?}"),
    };
    assert_eq!(at_1050, m[2].version_id);
    clock.set_now(1300);
    b.copy_version("v/m", &at_1050).await.unwrap();
    assert_eq!(b.get("v/m").await.unwrap(), b"one");
    assert_eq!(b.head("v/m").await.unwrap().unwrap().modified, 1300);
    let vs = all_versions(b, "v/m").await;
    assert_eq!(vs.len(), 4);
    assert!(vs[0].is_latest && !vs[0].delete_marker);
    // 되살린 버전은 그 시점의 버전과 내용(ETag)이 같다 — 다시 고르면 그대로 둔다(리뷰 1 I1).
    let then = vs.iter().find(|v| v.version_id == at_1050).unwrap();
    assert!(vs[0].etag.is_some() && vs[0].etag == then.etag, "{vs:?}");
    assert_eq!(plan(&vs, 1050), RecoverAction::Keep);
    // 없는 버전·지우기 표식은 복사하지 못한다.
    assert!(matches!(
        b.copy_version("v/m", "nope").await,
        Err(StoreError::NotFound(_))
    ));
    let marker = vs.iter().find(|v| v.delete_marker).unwrap();
    assert!(b.copy_version("v/m", &marker.version_id).await.is_err());
    assert!(matches!(
        b.copy_version("../x", "v").await,
        Err(StoreError::Invalid(_))
    ));
    // 접두사 밖은 빠진다.
    b.put("w", b"w".to_vec()).await.unwrap();
    assert!(
        all_versions(b, "v/")
            .await
            .iter()
            .all(|v| v.key.starts_with("v/"))
    );
    clock.set_now(0);
}

/// 쪽 크기를 3으로 둔 백엔드에서 돈다.
async fn exercise(b: &dyn Backend) {
    // 쓰기·읽기·있음
    assert_eq!(b.head("a/x").await.unwrap(), None);
    assert!(matches!(b.get("a/x").await, Err(StoreError::NotFound(_))));
    b.put("a/x", b"one".to_vec()).await.unwrap();
    assert_eq!(b.get("a/x").await.unwrap(), b"one");
    let m = b.head("a/x").await.unwrap().unwrap();
    assert_eq!(m.size, 3);
    assert!(m.modified > 1_600_000_000, "{m:?}");
    b.put("a/x", b"two!".to_vec()).await.unwrap();
    assert_eq!(b.get("a/x").await.unwrap(), b"two!");
    // 앞부분만 읽기
    assert_eq!(b.get_prefix("a/x", 2).await.unwrap(), b"tw");
    assert_eq!(b.get_prefix("a/x", 10).await.unwrap(), b"two!");
    assert!(matches!(
        b.get_prefix("a/none", 2).await,
        Err(StoreError::NotFound(_))
    ));
    // 빈 객체
    b.put("a/empty", Vec::new()).await.unwrap();
    assert_eq!(b.get("a/empty").await.unwrap(), b"");
    assert_eq!(b.get_prefix("a/empty", 4).await.unwrap(), b"");
    assert_eq!(b.head("a/empty").await.unwrap().unwrap().size, 0);

    // 없을 때만 쓰기
    assert!(b.put_if_absent("owner.json", b"me".to_vec()).await.unwrap());
    assert!(
        !b.put_if_absent("owner.json", b"you".to_vec())
            .await
            .unwrap()
    );
    assert_eq!(b.get("owner.json").await.unwrap(), b"me");

    // 지우기(없어도 성공)
    b.delete("a/empty").await.unwrap();
    b.delete("a/empty").await.unwrap();
    assert_eq!(b.head("a/empty").await.unwrap(), None);

    // 나열: 이름 차례, 쪽 넘김, 접두사 밖은 빠짐
    let mut want = Vec::new();
    for i in 0..10u32 {
        let k = format!("chunks/{:04x}/{:08x}", i % 3, i);
        b.put(&k, vec![i as u8; i as usize]).await.unwrap();
        want.push(k);
    }
    b.put("chunksx", b"no".to_vec()).await.unwrap();
    b.put("snapshots/v/b/index.json", b"{}".to_vec())
        .await
        .unwrap();
    b.put("snapshots/v/b/disk0.fidx", b"ix".to_vec())
        .await
        .unwrap();
    want.sort();
    let page = b.list("chunks/", None).await.unwrap();
    assert_eq!(page.objects.len(), 3);
    assert!(page.next.is_some());
    let all = list_all(b, "chunks/").await.unwrap();
    let keys: Vec<_> = all.iter().map(|o| o.key.clone()).collect();
    assert_eq!(keys, want);
    assert_eq!(
        all.iter()
            .find(|o| o.key.ends_with("00000009"))
            .unwrap()
            .size,
        9
    );
    let snaps = list_all(b, "snapshots/").await.unwrap();
    assert_eq!(
        snaps.iter().map(|o| o.key.as_str()).collect::<Vec<_>>(),
        vec!["snapshots/v/b/disk0.fidx", "snapshots/v/b/index.json"]
    );
    let one = list_all(b, "chunks/0001/").await.unwrap();
    assert_eq!(one.len(), 3);
    assert!(list_all(b, "nothing/").await.unwrap().is_empty());

    // 옮기기
    b.rename("chunks/0000/00000000", "bad/00000000.5")
        .await
        .unwrap();
    assert_eq!(b.head("chunks/0000/00000000").await.unwrap(), None);
    assert_eq!(b.get("bad/00000000.5").await.unwrap(), b"");
    assert!(matches!(
        b.rename("chunks/0000/00000000", "bad/x").await,
        Err(StoreError::NotFound(_))
    ));

    // 만지기
    b.touch("a/x").await.unwrap();
    assert_eq!(b.get("a/x").await.unwrap(), b"two!");
    assert!(matches!(
        b.touch("a/none").await,
        Err(StoreError::NotFound(_))
    ));

    // 이름 검사
    assert!(matches!(
        b.put("../x", vec![]).await,
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(b.get("/x").await, Err(StoreError::Invalid(_))));

    // 스냅샷 지우기
    b.delete("snapshots/v/b/index.json").await.unwrap();
    b.delete("snapshots/v/b/disk0.fidx").await.unwrap();
    assert!(list_all(b, "snapshots/").await.unwrap().is_empty());
}

#[tokio::test]
async fn mem_backend() {
    let b = MemBackend::new();
    b.set_page_size(3);
    exercise(&b).await;
    // 시계
    b.set_now(1000);
    b.put("t", vec![]).await.unwrap();
    assert_eq!(b.head("t").await.unwrap().unwrap().modified, 1000);
    b.advance(5);
    b.touch("t").await.unwrap();
    assert_eq!(b.head("t").await.unwrap().unwrap().modified, 1005);
    // 메모리 백엔드는 버킷 보호를 모른다.
    assert_eq!(b.protection().await.unwrap(), None);
}

#[tokio::test]
async fn mem_backend_versions() {
    let b = MemBackend::new();
    b.set_page_size(2);
    exercise_versions(&b, &b).await;
    // 버전 관리를 켠 버킷에서도 보통 시험 묶음이 그대로 지난다.
    let v = MemBackend::new();
    v.set_page_size(3);
    v.set_versioning(BucketVersioning::Enabled);
    exercise(&v).await;
    // 멈춘 버전 관리: 있던 버전은 남고 새 쓰기는 `null` 하나, 지우기는 `null` 표식
    b.set_versioning(BucketVersioning::Enabled);
    b.put("s", b"1".to_vec()).await.unwrap();
    b.set_versioning(BucketVersioning::Suspended);
    b.put("s", b"2".to_vec()).await.unwrap();
    b.put("s", b"3".to_vec()).await.unwrap();
    b.delete("s").await.unwrap();
    let vs = all_versions(&b, "s").await;
    assert_eq!(vs.len(), 2, "{vs:?}");
    assert!(vs[0].delete_marker && vs[0].version_id == "null");
    assert_eq!(b.get_version("s", &vs[1].version_id).unwrap(), b"1");
}

#[tokio::test]
async fn local_backend() {
    let dir = tempfile::tempdir().unwrap();
    let b = LocalBackend::new(dir.path().join("store")).with_page_size(3);
    exercise(&b).await;
    // 임시 파일이 남지 않는다
    let leftovers: Vec<_> = list_all(&b, "")
        .await
        .unwrap()
        .into_iter()
        .filter(|o| o.key.contains(".tmp."))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    // 빈 스냅샷 디렉터리는 치워진다(snapshots/ 자체는 남음)
    assert!(dir.path().join("store/snapshots").exists());
    assert!(!dir.path().join("store/snapshots/v").exists());
    // 만지기는 mtime을 지금으로
    let p = dir.path().join("store/a/x");
    let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    std::fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(
        b.head("a/x").await.unwrap().unwrap().modified,
        1_000_000_000
    );
    b.touch("a/x").await.unwrap();
    assert!(b.head("a/x").await.unwrap().unwrap().modified > 1_600_000_000);
}

#[tokio::test]
async fn local_prepare_makes_chunk_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let b = LocalBackend::new(dir.path().join("store"));
    b.prepare().await.unwrap();
    assert!(dir.path().join("store/chunks/0000").is_dir());
    assert!(dir.path().join("store/chunks/ffff").is_dir());
    assert_eq!(
        std::fs::read_dir(dir.path().join("store/chunks"))
            .unwrap()
            .count(),
        65536
    );
    // 다시 해도 된다
    b.prepare().await.unwrap();
    assert!(list_all(&b, "chunks/").await.unwrap().is_empty());
}

async fn fake() -> (FakeS3, S3Backend) {
    let f = FakeS3::start("bk", "AKIDTEST", "secret/key+1").await;
    let b = S3Backend::new(&f.target(Some("orbi/")), 4)
        .unwrap()
        .with_retry_budget(Duration::from_secs(5));
    (f, b)
}

#[tokio::test]
async fn s3_backend() {
    let (f, b) = fake().await;
    f.set_page_size(3);
    exercise(&b).await;
    // 접두사 아래에 쓴다
    assert!(
        f.objects().keys().iter().all(|k| k.starts_with("orbi/")),
        "{:?}",
        f.objects().keys()
    );
    // 만지기는 같은 키 복사로 시각을 새로
    f.objects().set_now(2_000_000_000);
    b.touch("a/x").await.unwrap();
    assert_eq!(
        b.head("a/x").await.unwrap().unwrap().modified,
        2_000_000_000
    );
    // 접두사 없이도
    let b2 = S3Backend::new(&f.target(None), 2).unwrap();
    b2.put("top", b"t".to_vec()).await.unwrap();
    assert!(f.objects().keys().contains(&"top".to_string()));
    assert_eq!(list_all(&b2, "top").await.unwrap().len(), 1);
}

/// 버전 관리 버킷(계획 78): 버전 나열(쪽 넘김 — `key-marker`·`version-id-marker` 서명), 옛 버전 복사(`x-amz-copy-source
/// …?versionId=` 서명), 보호 상태 읽기.
#[tokio::test]
async fn s3_backend_versions() {
    let (f, b) = fake().await;
    f.set_page_size(2);
    exercise_versions(&b, f.objects()).await;
    assert!(f.count("versions") > 3, "pages were listed");
    // 버전 관리를 켠 버킷에서도 보통 시험 묶음이 그대로 지난다.
    let (f2, b2) = fake().await;
    f2.set_page_size(3);
    f2.set_versioning(BucketVersioning::Enabled);
    exercise(&b2).await;
    // 접두사 아래의 버전만 저장소 키로 돌려준다.
    f.set_versioning(BucketVersioning::Enabled);
    let other = S3Backend::new(&f.target(Some("other/")), 2).unwrap();
    other.put("v/m", b"x".to_vec()).await.unwrap();
    assert!(
        all_versions(&b, "")
            .await
            .iter()
            .all(|v| !v.key.starts_with("orbi/") && !v.key.starts_with("other/"))
    );
    assert_eq!(all_versions(&other, "").await.len(), 1);
    // 한 쪽 안에서 `Version`을 모두 보낸 뒤 `DeleteMarker`를 보내는 구현도 키 차례로 받는다(리뷰 1 I4).
    let (f3, b3) = fake().await;
    f3.set_versioning(BucketVersioning::Enabled);
    f3.set_split_markers(true);
    for k in ["a", "b", "c"] {
        b3.put(k, k.as_bytes().to_vec()).await.unwrap();
    }
    b3.delete("a").await.unwrap();
    b3.delete("c").await.unwrap();
    let page = b3.list_versions("", None).await.unwrap();
    let got: Vec<(&str, bool)> = page
        .versions
        .iter()
        .map(|v| (v.key.as_str(), v.delete_marker))
        .collect();
    assert_eq!(
        got,
        [
            ("a", true),
            ("a", false),
            ("b", false),
            ("c", true),
            ("c", false)
        ]
    );
}

/// 리뷰 1 I5: 올리기에 `Content-MD5`를 담는다 — 객체 잠금 기본 보존 버킷은 없으면 거절한다(가짜 S3도 AWS처럼).
#[tokio::test]
async fn s3_uploads_carry_content_md5() {
    let (f, b) = fake().await;
    f.set_versioning(BucketVersioning::Enabled);
    f.set_object_lock(Some((ObjectLockMode::Compliance, 1)));
    b.put("a/x", b"hello".to_vec()).await.unwrap();
    assert!(b.put_if_absent("a/y", b"y".to_vec()).await.unwrap());
    b.put("a/empty", Vec::new()).await.unwrap();
    assert_eq!(b.get("a/x").await.unwrap(), b"hello");
    // 복사(이름 바꾸기·옛 버전 되살리기)는 본문이 없다.
    b.rename("a/x", "a/z").await.unwrap();
    assert_eq!(b.get("a/z").await.unwrap(), b"hello");
    let v = all_versions(&b, "a/z").await;
    b.copy_version("a/z", &v[0].version_id).await.unwrap();
    // 머리글이 없거나 틀린 올리기는 거절된다(서명은 맞게).
    let raw = |md5: Option<&str>| {
        let target = f.target(None);
        let md5 = md5.map(str::to_string);
        async move { raw_put(&target, "orbi/a/w", b"w", md5.as_deref()).await }
    };
    assert_eq!(raw(None).await, 400);
    assert_eq!(raw(Some("AAAAAAAAAAAAAAAAAAAAAA==")).await, 400);
    assert_eq!(raw(Some("8SkBhqXQsc6rJ/TnfAxdaA==")).await, 200);
}

/// 서명한 PutObject 하나를 직접 보내고 상태를 돌려준다(`content-md5`는 서명하지 않는다).
async fn raw_put(
    t: &orbivisor_types::backup_store::S3Target,
    key: &str,
    body: &[u8],
    md5: Option<&str>,
) -> u16 {
    use super::sigv4::{self, SignInput};
    let host = t.endpoint.trim_start_matches("http://").to_string();
    let path = format!("/{}/{key}", t.bucket);
    let hash = sigv4::sha256_hex(body);
    let date = sigv4::amz_date(super::unix_now());
    let headers = vec![
        ("host".to_string(), host.clone()),
        ("x-amz-content-sha256".to_string(), hash.clone()),
        ("x-amz-date".to_string(), date.clone()),
    ];
    let auth = sigv4::authorization(
        &SignInput {
            method: "PUT",
            canonical_uri: &path,
            query: &[],
            headers: &headers,
            payload_hash: &hash,
            amz_date: &date,
            region: &t.region,
            service: "s3",
        },
        &t.access_key_id,
        &t.secret_access_key,
    );
    let mut req = format!(
        "PUT {path} HTTP/1.1\r\nhost: {host}\r\nx-amz-content-sha256: {hash}\r\nx-amz-date: {date}\r\nauthorization: {auth}\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    if let Some(m) = md5 {
        req.push_str(&format!("content-md5: {m}\r\n"));
    }
    req.push_str("\r\n");
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(&host).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    s.write_all(body).await.unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out);
    text.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn s3_protection_reads_versioning_and_object_lock() {
    let (f, b) = fake().await;
    let p = |versioning, object_lock_mode, object_lock_days| BucketProtection {
        versioning,
        object_lock_mode,
        object_lock_days,
    };
    assert_eq!(
        b.protection().await.unwrap(),
        Some(p(BucketVersioning::Disabled, None, None))
    );
    f.set_versioning(BucketVersioning::Suspended);
    assert_eq!(
        b.protection().await.unwrap().unwrap().versioning,
        BucketVersioning::Suspended
    );
    f.set_versioning(BucketVersioning::Enabled);
    f.set_object_lock(Some((ObjectLockMode::Compliance, 30)));
    assert_eq!(
        b.protection().await.unwrap(),
        Some(p(
            BucketVersioning::Enabled,
            Some(ObjectLockMode::Compliance),
            Some(30)
        ))
    );
    f.set_object_lock(Some((ObjectLockMode::Governance, 7)));
    assert_eq!(
        b.protection().await.unwrap().unwrap().object_lock_mode,
        Some(ObjectLockMode::Governance)
    );
    // 키에 읽기 권한이 없으면 알 수 없음
    f.deny_bucket_config(true);
    assert_eq!(
        b.protection().await.unwrap(),
        Some(p(
            BucketVersioning::Unknown,
            Some(ObjectLockMode::Unknown),
            None
        ))
    );
    assert_eq!(f.count("versioning"), 5);
    assert_eq!(f.count("object-lock"), 5);
}

#[tokio::test]
async fn local_backend_keeps_no_versions() {
    let dir = tempfile::tempdir().unwrap();
    let b = LocalBackend::new(dir.path().join("store"));
    assert_eq!(b.protection().await.unwrap(), None);
    assert!(matches!(
        b.list_versions("", None).await,
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(
        b.copy_version("a", "v").await,
        Err(StoreError::Invalid(_))
    ));
}

#[tokio::test]
async fn s3_retries_then_gives_up() {
    let (f, b) = fake().await;
    // 503 두 번 뒤 성공
    f.fail_next(2, 503);
    b.put("k", b"v".to_vec()).await.unwrap();
    assert_eq!(f.count("put"), 1);
    // 500도
    f.fail_next(1, 500);
    assert_eq!(b.get("k").await.unwrap(), b"v");
    // 응답 도중 끊김
    f.cut_next(1);
    assert_eq!(b.get("k").await.unwrap(), b"v");
    // 계속 실패하면 다시 하기 시간 뒤 Unavailable
    let b = b.with_retry_budget(Duration::from_millis(700));
    f.fail_next(1000, 503);
    let start = std::time::Instant::now();
    let e = b.get("k").await.unwrap_err();
    assert!(
        matches!(e, StoreError::Unavailable(ref m) if m.contains("SlowDown")),
        "{e}"
    );
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn s3_client_errors_fail_at_once() {
    let f = FakeS3::start("bk", "AKIDTEST", "right").await;
    let mut t = f.target(None);
    t.secret_access_key = "wrong".into();
    let b = S3Backend::new(&t, 2).unwrap();
    let e = b.put("k", vec![1]).await.unwrap_err();
    assert!(
        matches!(e, StoreError::Denied(ref m) if m.contains("SignatureDoesNotMatch")),
        "{e}"
    );
    let mut t = f.target(None);
    t.bucket = "other".into();
    let b = S3Backend::new(&t, 2).unwrap();
    let e = b.put("k", vec![1]).await.unwrap_err();
    assert!(
        matches!(e, StoreError::Rejected(ref m) if m.contains("NoSuchBucket")),
        "{e}"
    );
    // 오지 않는 끝점: 다시 하기 뒤 Unavailable
    let mut t = f.target(None);
    t.endpoint = "http://127.0.0.1:1".into();
    let b = S3Backend::new(&t, 2)
        .unwrap()
        .with_retry_budget(Duration::from_millis(300));
    assert!(matches!(b.head("k").await, Err(StoreError::Unavailable(_))));
}

#[tokio::test]
async fn s3_conditional_write_modes() {
    let (f, b) = fake().await;
    for mode in [
        Conditional::Supported,
        Conditional::Ignored,
        Conditional::NotImplemented,
    ] {
        f.set_conditional(mode);
        let k = format!("owner-{mode:?}");
        assert!(
            b.put_if_absent(&k, b"a".to_vec()).await.unwrap(),
            "{mode:?}"
        );
        assert!(
            !b.put_if_absent(&k, b"b".to_vec()).await.unwrap(),
            "{mode:?}"
        );
        assert_eq!(b.get(&k).await.unwrap(), b"a");
    }
}

#[tokio::test]
async fn s3_https_with_user_ca() {
    // 사용자 CA로 서명한 서버 인증서를 믿는다(이름 확인 포함). 서버는 rustls + 같은 가짜 S3를 앞에서 TLS로 감싼다.
    use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let srv_key = KeyPair::generate().unwrap();
    let issuer = Issuer::from_ca_cert_pem(
        &ca.pem(),
        KeyPair::from_pem(&ca_key.serialize_pem()).unwrap(),
    )
    .unwrap();
    let srv = CertificateParams::new(vec!["localhost".to_string()])
        .unwrap()
        .signed_by(&srv_key, &issuer)
        .unwrap();

    let f = FakeS3::start("bk", "AK", "SK").await;
    let backend_addr = f.endpoint().trim_start_matches("http://").to_string();
    let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![srv.der().clone()],
        rustls_pki_types::PrivateKeyDer::try_from(srv_key.serialize_der()).unwrap(),
    )
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let proxy = tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            let backend_addr = backend_addr.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let Ok(mut up) = tokio::net::TcpStream::connect(backend_addr).await else {
                    return;
                };
                let _ = tokio::io::copy_bidirectional(&mut tls, &mut up).await;
            });
        }
    });

    let mut t = f.target(None);
    t.endpoint = format!("https://localhost:{port}");
    t.insecure_http = false;
    t.ca_pem = Some(ca.pem());
    let b = S3Backend::new(&t, 2).unwrap();
    b.put("tls", b"ok".to_vec()).await.unwrap();
    assert_eq!(b.get("tls").await.unwrap(), b"ok");

    // 다른 CA는 믿지 않는다
    let other_key = KeyPair::generate().unwrap();
    let mut op = CertificateParams::new(Vec::<String>::new()).unwrap();
    op.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    t.ca_pem = Some(op.self_signed(&other_key).unwrap().pem());
    let b = S3Backend::new(&t, 2)
        .unwrap()
        .with_retry_budget(Duration::from_millis(300));
    let e = b.get("tls").await.unwrap_err();
    assert!(
        matches!(e, StoreError::Unavailable(ref m) if m.contains("TLS")),
        "{e}"
    );
    proxy.abort();
}
