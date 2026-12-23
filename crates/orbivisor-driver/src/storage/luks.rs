//! 암호화 볼륨을 qemu-img·qemu-nbd로 다루기(계획 103 §4·§5). 문구는 명령줄에 두지 않고 tmpfs의 비밀 파일
//! (`{run_dir}/secrets/<무작위>`, 0600)로 `--object secret,id=sec0,file=…,format=raw`에 넘기고 프로세스가 끝나면 지운다
//! ([`SecretFile`]). qcow2는 내장 LUKS(`encrypt.format=luks,encrypt.key-secret=sec0`), raw는 `luks` 형식 드라이버
//! (`key-secret=sec0`)다 — 블록 장치는 가상 크기에 LUKS 머리만큼 더 크게 만든다([`luks_device_bytes`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use orbivisor_types::disk_key::DiskSecret;
use orbivisor_types::runtime::ImageFormat;
use serde_json::Value;
use uuid::Uuid;

use super::{path_str, run_qemu_img};
use crate::error::DriverError;

/// qemu-img·qemu-nbd의 문구 secret 객체 id
pub const SECRET_ID: &str = "sec0";
/// LUKS 키 슬롯의 PBKDF 시간(ms). 문구가 무작위 32바이트(DEK)라 PBKDF로 늦출 까닭이 없다 — QEMU 기본(2초)이면 이미지를 열
/// 때마다(켜기·qemu-img) 2초가 든다(계획 103-3).
pub const ITER_TIME_MS: u32 = 10;

/// 쓰는 쪽(복사·가져오기 대상)이 원본과 다른 암호화 볼륨일 때 그 문구의 secret 객체 id
pub const TARGET_SECRET_ID: &str = "sec1";

/// 읽는 원본이 암호화 연결 복제일 때 그 기반 층의 문구 secret 객체 id(계획 145 낮음 — `storage::BackingKey`)
pub const BACKING_SECRET_ID: &str = "sec2";

/// 볼륨 id로 그 LUKS 문구를 찾는다(계획 103-3): 저장소가 있는 암호화 볼륨을 qemu-img로 열 때(스냅샷·비트맵·늘리기·복사·
/// 평탄화·`volume_source`) 부른다. opld는 클러스터 볼륨 기록과 노드 KEK 고리로 푸는 것을 한 번 정한다([`set_volume_keys`]).
/// 평문 볼륨은 None, 암호화 볼륨인데 풀지 못하면(KEK가 아직 없음) 오류 글이다.
pub trait VolumeKeys: Send + Sync {
    fn volume_key(&self, id: Uuid) -> Result<Option<DiskSecret>, String>;
}

/// 시험: 볼륨 id → 문구 표
impl VolumeKeys for std::collections::HashMap<Uuid, DiskSecret> {
    fn volume_key(&self, id: Uuid) -> Result<Option<DiskSecret>, String> {
        Ok(self.get(&id).cloned())
    }
}

/// 프로세스의 볼륨 문구 찾기들(opld는 하나 — 클러스터를 여럿 띄우는 시험은 클러스터마다)
static VOLUME_KEYS: std::sync::RwLock<Vec<Arc<dyn VolumeKeys>>> =
    std::sync::RwLock::new(Vec::new());

tokio::task_local! {
    static SCOPED_KEYS: Arc<dyn VolumeKeys>;
}

/// 프로세스에 볼륨 문구 찾기를 더한다(opld는 켤 때 한 번). 여럿이면 차례로 물어 처음 찾은 문구다.
pub fn add_volume_keys(keys: Arc<dyn VolumeKeys>) {
    VOLUME_KEYS.write().expect("volume keys lock").push(keys);
}

/// `f` 안의 저장소 호출이 `keys`로 문구를 찾는다(시험 — 프로세스 것보다 먼저).
pub async fn with_volume_keys<F: std::future::Future>(
    keys: Arc<dyn VolumeKeys>,
    f: F,
) -> F::Output {
    SCOPED_KEYS.scope(keys, f).await
}

/// 문구 찾기가 정해졌는가(아니면 암호화 볼륨을 열 일이 없다 — 시험·도구)
pub fn volume_keys_set() -> bool {
    SCOPED_KEYS.try_with(|_| ()).is_ok()
        || !VOLUME_KEYS.read().expect("volume keys lock").is_empty()
}

/// 볼륨 `id`의 문구(평문 볼륨이거나 찾기가 정해지지 않았으면 None)
pub fn volume_key(id: Uuid) -> Result<Option<DiskSecret>, DriverError> {
    if let Ok(k) = SCOPED_KEYS.try_with(Arc::clone) {
        return k.volume_key(id).map_err(DriverError::InvalidSpec);
    }
    let all = VOLUME_KEYS.read().expect("volume keys lock").clone();
    for k in all {
        if let Some(key) = k.volume_key(id).map_err(DriverError::InvalidSpec)? {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

static SECRET_DIR: OnceLock<PathBuf> = OnceLock::new();

/// 비밀 파일을 둘 디렉터리(opld는 `{run_dir}/secrets` — tmpfs). 처음 한 번만 정한다. 정하지 않으면(시험) 임시 디렉터리
/// 아래 `orbivisor-secrets`다.
pub fn set_secret_dir(dir: PathBuf) {
    let _ = SECRET_DIR.set(dir);
}

fn secret_dir() -> PathBuf {
    SECRET_DIR
        .get()
        .cloned()
        .unwrap_or_else(|| std::env::temp_dir().join("orbivisor-secrets"))
}

/// 문구를 담은 비밀 파일(0600, 디렉터리 0700). 버릴 때 지운다 — 쓰는 프로세스가 끝날 때까지(qemu-nbd는 뜰 때까지) 쥔다.
#[derive(Debug)]
pub struct SecretFile(PathBuf);

impl SecretFile {
    pub fn write(key: &DiskSecret) -> Result<Self, DriverError> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let dir = secret_dir();
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let path = dir.join(uuid::Uuid::new_v4().simple().to_string());
        let file = SecretFile(path);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file.0)?;
        f.write_all(key.expose().as_bytes())?;
        Ok(file)
    }

    /// 볼륨 문구가 있으면 그 비밀 파일
    pub fn for_key(key: Option<&DiskSecret>) -> Result<Option<Self>, DriverError> {
        key.map(Self::write).transpose()
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// `--object`의 값
    pub fn object(&self) -> Result<String, DriverError> {
        self.object_as(SECRET_ID)
    }

    /// secret 객체 id가 `id`인 `--object`의 값
    pub fn object_as(&self, id: &str) -> Result<String, DriverError> {
        Ok(format!(
            "secret,id={id},file={},format=raw",
            path_str(&self.0)?.replace(',', ",,")
        ))
    }
}

impl Drop for SecretFile {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.0)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %self.0.display(), error = %e, "cannot remove a secret file");
        }
    }
}

/// 암호화 볼륨을 만드는 `qemu-img create`의 앞 인자(이미지 이름과 크기 앞). `opts`는 qcow2에 더할 생성 옵션.
pub fn create_args(
    format: ImageFormat,
    opts: Option<&str>,
    secret: &SecretFile,
) -> Result<Vec<String>, DriverError> {
    let mut args = vec![
        "create".to_string(),
        "-q".into(),
        "--object".into(),
        secret.object()?,
    ];
    match format {
        ImageFormat::Qcow2 => {
            let mut o = format!(
                "encrypt.format=luks,encrypt.key-secret={SECRET_ID},encrypt.iter-time={ITER_TIME_MS}"
            );
            if let Some(extra) = opts {
                o = format!("{extra},{o}");
            }
            args.extend(["-f".into(), "qcow2".into(), "-o".into(), o]);
        }
        ImageFormat::Raw => args.extend([
            "-f".into(),
            "luks".into(),
            "-o".into(),
            format!("key-secret={SECRET_ID},iter-time={ITER_TIME_MS}"),
        ]),
    }
    Ok(args)
}

/// 새 암호화 볼륨 파일을 쓰는 `qemu-img convert`의 대상 인자(원본 이름 앞에 둔다): 문구 객체 [`TARGET_SECRET_ID`]와
/// `-O qcow2 -o encrypt.format=luks,…`(raw는 `-O luks -o key-secret=…`).
pub fn target_args(format: ImageFormat, secret: &SecretFile) -> Result<Vec<String>, DriverError> {
    let (driver, opts) = match format {
        ImageFormat::Qcow2 => (
            "qcow2",
            format!(
                "encrypt.format=luks,encrypt.key-secret={TARGET_SECRET_ID},encrypt.iter-time={ITER_TIME_MS}"
            ),
        ),
        ImageFormat::Raw => (
            "luks",
            format!("key-secret={TARGET_SECRET_ID},iter-time={ITER_TIME_MS}"),
        ),
    };
    Ok(vec![
        "--object".into(),
        secret.object_as(TARGET_SECRET_ID)?,
        "-O".into(),
        driver.into(),
        "-o".into(),
        opts,
    ])
}

/// 블록 풀(LVM-thin·공유 LVM·ZFS·RBD)로 복사·가져오기의 쓰는 쪽(계획 144). 대상 볼륨이 암호화면 LUKS 머리를 먼저 쓴 볼륨에
/// `qemu-img convert -n`이 문구 객체(`sec1`)와 `--target-image-opts`로 연 LUKS를 거쳐 쓴다 — 장치에 평문이 닿지 않는다.
/// 그때 `-O`·`--target-is-zero`는 쓰지 않는다(형식은 옵션 문자열 안에 있고, 머리 뒤 장치는 0으로 읽히지 않는다).
pub struct Target {
    secret: Option<SecretFile>,
}

impl Target {
    /// 대상 볼륨 `id`의 문구로(평문 볼륨이면 평문 대상)
    pub fn of(id: Uuid) -> Result<Self, DriverError> {
        Self::for_key(volume_key(id)?.as_ref())
    }

    /// 문구 `key`로(None이면 평문 대상)
    pub fn for_key(key: Option<&DiskSecret>) -> Result<Self, DriverError> {
        Ok(Self {
            secret: SecretFile::for_key(key)?,
        })
    }

    /// 암호화 대상인지
    pub fn encrypted(&self) -> bool {
        self.secret.is_some()
    }

    /// 대상의 문구 비밀 파일(볼륨을 만들 때 LUKS 머리를 쓴다)
    pub fn secret(&self) -> Option<&SecretFile> {
        self.secret.as_ref()
    }

    /// 원본 인자에 줄 출력 형식: 평문이면 `format`(`-O`), 암호화면 None
    pub fn out_format(&self, format: ImageFormat) -> Option<ImageFormat> {
        (!self.encrypted()).then_some(format)
    }

    /// `convert -q -n` 뒤 원본 인자 앞에 둘 것: 평문은 `zero`면 `--target-is-zero`, 암호화면 문구 객체와
    /// `--target-image-opts`
    pub fn flags(&self, zero: bool) -> Result<Vec<String>, DriverError> {
        Ok(match &self.secret {
            Some(s) => vec![
                "--object".into(),
                s.object_as(TARGET_SECRET_ID)?,
                "--target-image-opts".into(),
            ],
            None if zero => vec!["--target-is-zero".into()],
            None => Vec::new(),
        })
    }

    /// 맨 끝 대상 인자: 평문은 `plain`(장치 경로나 RBD 옵션 문자열 그대로), 암호화면 `format`의 LUKS 여는 옵션에
    /// `file_opts`(장치의 `file.driver=host_device,file.filename=…` 또는 RBD의 `file.driver=rbd,…`)를 붙인 것
    pub fn arg(&self, format: ImageFormat, plain: String, file_opts: String) -> String {
        match &self.secret {
            Some(_) => format!("{},{file_opts}", open_opts_as(format, TARGET_SECRET_ID)),
            None => plain,
        }
    }
}

/// 볼륨 경로 `path`(블록 장치 또는 파일)를 옵션 문자열의 `file` 층으로
pub fn device_file_opts(path: &Path) -> Result<String, DriverError> {
    Ok(format!(
        "file.driver={},file.filename={}",
        if super::is_block_device(path) {
            "host_device"
        } else {
            "file"
        },
        path_str(path)?.replace(',', ",,")
    ))
}

/// 블록 장치 위 raw 볼륨 `id`의 LUKS 머리 크기(평문 볼륨은 0) — 장치 크기와 가상 크기의 차
pub async fn device_header(qemu_img: &Path, id: Uuid) -> Result<u64, DriverError> {
    match volume_key(id)? {
        Some(key) => luks_header_bytes(qemu_img, &SecretFile::write(&key)?).await,
        None => Ok(0),
    }
}

tokio::task_local! {
    static SOURCE_KEY: DiskSecret;
}

/// `f` 안의 가져오기([`Storage::import_chain`](super::Storage::import_chain))가 원본 백업 파일을 문구 `key`로 연다(암호화 풀
/// 백업 — 계획 103-3).
pub async fn with_source_key<F: std::future::Future>(key: DiskSecret, f: F) -> F::Output {
    SOURCE_KEY.scope(key, f).await
}

/// [`with_source_key`]로 정한 원본 문구
pub fn source_key() -> Option<DiskSecret> {
    SOURCE_KEY.try_with(Clone::clone).ok()
}

/// 있는 암호화 볼륨을 `--image-opts`로 여는 옵션 문자열의 형식 부분(파일 옵션 앞): qcow2는
/// `driver=qcow2,encrypt.key-secret=sec0`, raw는 `driver=luks,key-secret=sec0`.
pub fn open_opts(format: ImageFormat) -> String {
    open_opts_as(format, SECRET_ID)
}

/// [`open_opts`]의 secret 객체 id가 `id`인 것
pub fn open_opts_as(format: ImageFormat, id: &str) -> String {
    match format {
        ImageFormat::Qcow2 => format!("driver=qcow2,encrypt.key-secret={id}"),
        ImageFormat::Raw => format!("driver=luks,key-secret={id}"),
    }
}

/// raw LUKS 볼륨의 머리 크기(장치 크기 − 가상 크기, [`luks_device_bytes`]로 1 MiB에 대해 셈 — 머리는 가상 크기와 상관없다)
pub async fn luks_header_bytes(qemu_img: &Path, secret: &SecretFile) -> Result<u64, DriverError> {
    const PROBE: u64 = 1 << 20;
    Ok(luks_device_bytes(qemu_img, PROBE, secret).await? - PROBE)
}

/// 가상 크기 `virtual_bytes`인 raw LUKS 볼륨에 드는 장치 크기: `qemu-img measure -O luks`(QEMU 기본 암호 aes-256-xts에서
/// 머리 2 068 480바이트 — 64 MiB 볼륨이면 69 177 344바이트, 실험실 QEMU 10.1). 상수로 박지 않고 그 노드의 QEMU에 묻는다.
pub async fn luks_device_bytes(
    qemu_img: &Path,
    virtual_bytes: u64,
    secret: &SecretFile,
) -> Result<u64, DriverError> {
    let (object, size, opts) = (
        secret.object()?,
        virtual_bytes.to_string(),
        format!("key-secret={SECRET_ID}"),
    );
    let args = [
        "measure",
        "--output=json",
        "--object",
        &object,
        "-O",
        "luks",
        "-o",
        &opts,
        "--size",
        &size,
    ];
    let out = run_qemu_img(qemu_img, &args).await?;
    serde_json::from_slice::<Value>(&out)
        .ok()
        .and_then(|v| v["required"].as_u64())
        .ok_or_else(|| DriverError::ToolFailed {
            tool: "qemu-img",
            stderr: "qemu-img measure did not report the required size".into(),
        })
}

/// 만들어 둔 블록 장치(또는 `rbd:` 이름 — QEMU가 이미지를 만든다) `target`에 가상 크기 `virtual_bytes`인 LUKS 머리를
/// 쓴다(`qemu-img create -f luks`). 블록 장치는 그 크기가 [`luks_device_bytes`] 이상이어야 한다.
pub async fn format_luks(
    qemu_img: &Path,
    target: &str,
    virtual_bytes: u64,
    secret: &SecretFile,
) -> Result<(), DriverError> {
    let mut args = create_args(ImageFormat::Raw, None, secret)?;
    args.extend([target.to_string(), virtual_bytes.to_string()]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run_qemu_img(qemu_img, &args).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::disk_key::Dek;

    fn key() -> DiskSecret {
        DiskSecret::from(&Dek::from_bytes([7; 32]))
    }

    #[test]
    fn secret_file_is_private_and_removed_on_drop() {
        use std::os::unix::fs::PermissionsExt;
        let file = SecretFile::write(&key()).unwrap();
        let path = file.path().to_path_buf();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), key().expose());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let object = file.object().unwrap();
        assert!(object.starts_with("secret,id=sec0,file="), "{object}");
        assert!(object.ends_with(",format=raw"), "{object}");
        assert!(!object.contains(key().expose()));
        drop(file);
        assert!(!path.exists());
        assert!(SecretFile::for_key(None).unwrap().is_none());
    }

    #[test]
    fn create_and_open_options_name_the_secret_only() {
        let file = SecretFile::write(&key()).unwrap();
        let object = file.object().unwrap();
        assert_eq!(
            create_args(ImageFormat::Qcow2, Some("cluster_size=1M"), &file).unwrap(),
            [
                "create",
                "-q",
                "--object",
                &object,
                "-f",
                "qcow2",
                "-o",
                "cluster_size=1M,encrypt.format=luks,encrypt.key-secret=sec0,encrypt.iter-time=10"
            ]
        );
        assert_eq!(
            create_args(ImageFormat::Raw, None, &file).unwrap(),
            [
                "create",
                "-q",
                "--object",
                &object,
                "-f",
                "luks",
                "-o",
                "key-secret=sec0,iter-time=10"
            ]
        );
        assert_eq!(
            open_opts(ImageFormat::Qcow2),
            "driver=qcow2,encrypt.key-secret=sec0"
        );
        assert_eq!(open_opts(ImageFormat::Raw), "driver=luks,key-secret=sec0");
    }
}
