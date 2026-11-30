//! 메모리 백엔드. 시험과 가짜 S3의 바탕이다. 시계(`LastModified`)를 조종할 수 있다.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use async_trait::async_trait;
use orbivisor_types::backup_store::BucketVersioning;
use orbivisor_types::store_recover::ObjectVersion;

use super::{
    Backend, ListPage, ObjectInfo, ObjectMeta, StoreError, VersionPage, check_key, check_prefix,
    parse_version_token, version_token,
};

/// 버전 관리를 끈(켠 적 없거나 멈춘) 버킷의 버전 id(S3와 같다)
const NULL_VERSION: &str = "null";

/// 객체 버전 하나. `data`가 없으면 지우기 표식이다.
#[derive(Debug, Clone)]
struct MemVersion {
    id: String,
    data: Option<Vec<u8>>,
    modified: u64,
}

/// 키 하나의 버전들(옛것부터 — 마지막이 지금 버전)
type Versions = Vec<MemVersion>;

/// 내용의 ETag(S3처럼 MD5 16진 — 한 번에 올린 객체)
pub fn etag(data: &[u8]) -> String {
    hex::encode(super::md5::digest(data))
}

fn current(v: &Versions) -> Option<(&Vec<u8>, u64)> {
    v.last()
        .and_then(|c| c.data.as_ref().map(|d| (d, c.modified)))
}

#[derive(Debug)]
pub struct MemBackend {
    objects: Mutex<BTreeMap<String, Versions>>,
    /// 0이면 시스템 시계
    now: AtomicU64,
    page: AtomicUsize,
    /// 버킷 버전 관리(계획 78 — 가짜 S3의 시험 손잡이). 기본은 꺼짐(덮어쓰기·지우기가 마지막).
    versioning: Mutex<BucketVersioning>,
    next_version: AtomicU64,
}

impl Default for MemBackend {
    fn default() -> Self {
        MemBackend {
            objects: Mutex::new(BTreeMap::new()),
            now: AtomicU64::new(0),
            page: AtomicUsize::new(super::LIST_PAGE),
            versioning: Mutex::new(BucketVersioning::Disabled),
            next_version: AtomicU64::new(1),
        }
    }
}

impl MemBackend {
    pub fn new() -> MemBackend {
        MemBackend::default()
    }

    /// 저장소 시계를 정한다(0이면 시스템 시계로 돌아감).
    pub fn set_now(&self, now: u64) {
        self.now.store(now, Ordering::SeqCst);
    }

    /// 저장소 시계를 앞으로(정한 적 없으면 시스템 시계에서)
    pub fn advance(&self, secs: u64) {
        let n = self.now();
        self.now.store(n + secs, Ordering::SeqCst);
    }

    pub fn now(&self) -> u64 {
        match self.now.load(Ordering::SeqCst) {
            0 => super::unix_now(),
            n => n,
        }
    }

    /// 나열 쪽 크기(쪽 넘김 시험)
    pub fn set_page_size(&self, n: usize) {
        self.page.store(n.max(1), Ordering::SeqCst);
    }

    /// 버킷 버전 관리를 바꾼다(S3 `PutBucketVersioning`과 같다 — 있던 버전은 남는다). `Enabled`면 쓰기마다 새 버전,
    /// 지우기는 지우기 표식이다. 그 밖에는 버전 id `null` 하나를 덮어쓴다(`Suspended`의 지우기는 `null` 표식).
    pub fn set_versioning(&self, v: BucketVersioning) {
        *self.versioning.lock().unwrap() = v;
    }

    pub fn versioning(&self) -> BucketVersioning {
        *self.versioning.lock().unwrap()
    }

    /// 모든 객체 이름(지금 버전이 있는 것)
    pub fn keys(&self) -> Vec<String> {
        self.objects
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, v)| current(v).is_some())
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// 객체 내용을 바꾼다(시험: 깨진 청크). 시각은 그대로.
    pub fn tamper(&self, key: &str, f: impl FnOnce(&mut Vec<u8>)) -> bool {
        match self
            .objects
            .lock()
            .unwrap()
            .get_mut(key)
            .and_then(|v| v.last_mut())
            .and_then(|c| c.data.as_mut())
        {
            Some(data) => {
                f(data);
                true
            }
            None => false,
        }
    }

    /// 객체의 시각을 바꾼다
    pub fn set_modified(&self, key: &str, at: u64) {
        if let Some(c) = self
            .objects
            .lock()
            .unwrap()
            .get_mut(key)
            .and_then(|v| v.last_mut())
            && c.data.is_some()
        {
            c.modified = at;
        }
    }

    /// 버전 `version_id`의 내용(지우기 표식이거나 없으면 [`StoreError::NotFound`])
    pub fn get_version(&self, key: &str, version_id: &str) -> Result<Vec<u8>, StoreError> {
        check_key(key)?;
        self.objects
            .lock()
            .unwrap()
            .get(key)
            .and_then(|v| v.iter().find(|x| x.id == version_id))
            .and_then(|x| x.data.clone())
            .ok_or_else(|| StoreError::NotFound(format!("{key} version {version_id}")))
    }

    fn page_size(&self) -> usize {
        self.page.load(Ordering::SeqCst)
    }

    /// 새 버전(`data`가 없으면 지우기 표식)을 쓴다 — 버전 관리 상태대로.
    fn write(&self, m: &mut BTreeMap<String, Versions>, key: &str, data: Option<Vec<u8>>) {
        let modified = self.now();
        let versioning = self.versioning();
        let versions = m.entry(key.to_string()).or_default();
        if versioning == BucketVersioning::Enabled {
            let n = self.next_version.fetch_add(1, Ordering::SeqCst);
            versions.push(MemVersion {
                id: format!("v{n:08}"),
                data,
                modified,
            });
        } else {
            versions.retain(|v| v.id != NULL_VERSION);
            if data.is_some() || versioning == BucketVersioning::Suspended {
                versions.push(MemVersion {
                    id: NULL_VERSION.into(),
                    data,
                    modified,
                });
            }
        }
        if versions.is_empty() {
            m.remove(key);
        }
    }
}

#[async_trait]
impl Backend for MemBackend {
    fn describe(&self) -> String {
        "memory".into()
    }

    fn max_streams(&self) -> usize {
        8
    }

    async fn put(&self, key: &str, data: Vec<u8>) -> Result<(), StoreError> {
        check_key(key)?;
        let mut m = self.objects.lock().unwrap();
        self.write(&mut m, key, Some(data));
        Ok(())
    }

    async fn put_if_absent(&self, key: &str, data: Vec<u8>) -> Result<bool, StoreError> {
        check_key(key)?;
        let mut m = self.objects.lock().unwrap();
        if m.get(key).and_then(current).is_some() {
            return Ok(false);
        }
        self.write(&mut m, key, Some(data));
        Ok(true)
    }

    async fn get(&self, key: &str) -> Result<Vec<u8>, StoreError> {
        check_key(key)?;
        self.objects
            .lock()
            .unwrap()
            .get(key)
            .and_then(current)
            .map(|(d, _)| d.clone())
            .ok_or_else(|| StoreError::NotFound(key.into()))
    }

    async fn head(&self, key: &str) -> Result<Option<ObjectMeta>, StoreError> {
        check_key(key)?;
        Ok(self
            .objects
            .lock()
            .unwrap()
            .get(key)
            .and_then(current)
            .map(|(d, at)| ObjectMeta {
                size: d.len() as u64,
                modified: at,
            }))
    }

    /// 지운다. 버전 관리를 켠 버킷에서는 지우기 표식을 남긴다(지금 버전이 없으면 할 일이 없다).
    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        check_key(key)?;
        let mut m = self.objects.lock().unwrap();
        if m.get(key).and_then(current).is_some() {
            self.write(&mut m, key, None);
        }
        Ok(())
    }

    async fn list(&self, prefix: &str, token: Option<String>) -> Result<ListPage, StoreError> {
        check_prefix(prefix)?;
        let m = self.objects.lock().unwrap();
        let page = self.page_size();
        let lower = match &token {
            Some(t) if t.as_str() >= prefix => std::ops::Bound::Excluded(t.clone()),
            _ => std::ops::Bound::Included(prefix.to_string()),
        };
        let mut objects = Vec::new();
        let mut next = None;
        for (k, versions) in m.range::<String, _>((lower, std::ops::Bound::Unbounded)) {
            if !k.starts_with(prefix) {
                break;
            }
            let Some((data, at)) = current(versions) else {
                continue;
            };
            if objects.len() == page {
                next = objects.last().map(|o: &ObjectInfo| o.key.clone());
                break;
            }
            objects.push(ObjectInfo {
                key: k.clone(),
                size: data.len() as u64,
                modified: at,
            });
        }
        Ok(ListPage { objects, next })
    }

    /// 옮긴다: 새 이름으로 쓰고 옛 이름을 지운다(버전 관리 버킷에서는 S3 복사 + 지우기와 같이 옛 이름에 표식).
    async fn rename(&self, from: &str, to: &str) -> Result<(), StoreError> {
        check_key(from)?;
        check_key(to)?;
        let mut m = self.objects.lock().unwrap();
        let data = m
            .get(from)
            .and_then(current)
            .map(|(d, _)| d.clone())
            .ok_or_else(|| StoreError::NotFound(from.into()))?;
        self.write(&mut m, to, Some(data));
        self.write(&mut m, from, None);
        Ok(())
    }

    async fn touch(&self, key: &str) -> Result<(), StoreError> {
        check_key(key)?;
        let now = self.now();
        match self
            .objects
            .lock()
            .unwrap()
            .get_mut(key)
            .and_then(|v| v.last_mut())
            .filter(|c| c.data.is_some())
        {
            Some(c) => {
                c.modified = now;
                Ok(())
            }
            None => Err(StoreError::NotFound(key.into())),
        }
    }

    async fn list_versions(
        &self,
        prefix: &str,
        token: Option<String>,
    ) -> Result<VersionPage, StoreError> {
        check_prefix(prefix)?;
        let m = self.objects.lock().unwrap();
        let page = self.page_size();
        let after = token.as_deref().and_then(parse_version_token);
        let all = m
            .range::<String, _>(prefix.to_string()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .flat_map(|(k, versions)| {
                let n = versions.len();
                versions
                    .iter()
                    .enumerate()
                    .rev()
                    .map(move |(i, v)| ObjectVersion {
                        key: k.clone(),
                        version_id: v.id.clone(),
                        modified: v.modified,
                        is_latest: i + 1 == n,
                        delete_marker: v.data.is_none(),
                        etag: v.data.as_deref().map(etag),
                    })
            });
        let mut versions = Vec::new();
        let mut skipping = after.is_some();
        for v in all {
            if skipping {
                if after == Some((v.key.as_str(), v.version_id.as_str())) {
                    skipping = false;
                }
                continue;
            }
            if versions.len() == page {
                let last: &ObjectVersion = versions.last().expect("a full page");
                return Ok(VersionPage {
                    next: Some(version_token(&last.key, &last.version_id)),
                    versions,
                });
            }
            versions.push(v);
        }
        Ok(VersionPage {
            versions,
            next: None,
        })
    }

    async fn copy_version(&self, key: &str, version_id: &str) -> Result<(), StoreError> {
        let data = self.get_version(key, version_id)?;
        let mut m = self.objects.lock().unwrap();
        self.write(&mut m, key, Some(data));
        Ok(())
    }
}
