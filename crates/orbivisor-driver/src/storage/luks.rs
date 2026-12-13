//! 암호화 볼륨을 qemu-img·qemu-nbd로 다루기(계획 103 §4·§5). 문구는 명령줄에 두지 않고 tmpfs의 비밀 파일
//! (`{run_dir}/secrets/<무작위>`, 0600)로 `--object secret,id=sec0,file=…,format=raw`에 넘기고 프로세스가 끝나면 지운다
//! ([`SecretFile`]). qcow2는 내장 LUKS(`encrypt.format=luks,encrypt.key-secret=sec0`), raw는 `luks` 형식 드라이버
//! (`key-secret=sec0`)다 — 블록 장치는 가상 크기에 LUKS 머리만큼 더 크게 만든다([`luks_device_bytes`]).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use orbivisor_types::disk_key::DiskSecret;
use orbivisor_types::runtime::ImageFormat;
use serde_json::Value;

use super::{path_str, run_qemu_img};
use crate::error::DriverError;

/// qemu-img·qemu-nbd의 문구 secret 객체 id
pub const SECRET_ID: &str = "sec0";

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
        Ok(format!(
            "secret,id={SECRET_ID},file={},format=raw",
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
            let mut o = format!("encrypt.format=luks,encrypt.key-secret={SECRET_ID}");
            if let Some(extra) = opts {
                o = format!("{extra},{o}");
            }
            args.extend(["-f".into(), "qcow2".into(), "-o".into(), o]);
        }
        ImageFormat::Raw => args.extend([
            "-f".into(),
            "luks".into(),
            "-o".into(),
            format!("key-secret={SECRET_ID}"),
        ]),
    }
    Ok(args)
}

/// 있는 암호화 볼륨을 `--image-opts`로 여는 옵션 문자열의 형식 부분(파일 옵션 앞): qcow2는
/// `driver=qcow2,encrypt.key-secret=sec0`, raw는 `driver=luks,key-secret=sec0`.
pub fn open_opts(format: ImageFormat) -> String {
    match format {
        ImageFormat::Qcow2 => format!("driver=qcow2,encrypt.key-secret={SECRET_ID}"),
        ImageFormat::Raw => format!("driver=luks,key-secret={SECRET_ID}"),
    }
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
                "cluster_size=1M,encrypt.format=luks,encrypt.key-secret=sec0"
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
                "key-secret=sec0"
            ]
        );
        assert_eq!(
            open_opts(ImageFormat::Qcow2),
            "driver=qcow2,encrypt.key-secret=sec0"
        );
        assert_eq!(open_opts(ImageFormat::Raw), "driver=luks,key-secret=sec0");
    }
}
