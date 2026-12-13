//! QEMU `secret` 객체로 디스크 문구 넘기기(계획 103 §5, libvirt 방식). 평문 문구는 명령줄에 두지 않는다
//! (`/proc/<pid>/cmdline`은 누구나 읽음): 켤 때마다 무작위 실행 마스터 키를 0600 파일로 주고(`master0`), 디스크마다 문구를
//! 그 키로 AES-256-CBC(PKCS#7) 암호화한 `data`·`iv`를 `keyid=master0`으로 준다.

use std::path::PathBuf;

use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orbivisor_types::runtime::RuntimeDisk;
use zeroize::Zeroizing;

/// 실행 마스터 키 secret 객체의 id
pub const MASTER_SECRET: &str = "master0";
/// 실행 디렉터리 안 마스터 키 파일 이름
pub const MASTER_KEY_FILE: &str = "master.key";

type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;

/// 실행 마스터 키(무작위 32바이트). `Debug`는 값을 보이지 않고 버릴 때 지운다.
pub struct MasterKey(Zeroizing<[u8; 32]>);

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterKey(<redacted>)")
    }
}

impl MasterKey {
    pub fn generate() -> Self {
        let mut k = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *k).expect("system random source");
        Self(k)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// 파일(`format=raw`)에 쓸 날 바이트
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// `plain`을 이 키와 무작위 iv로 봉한다.
    pub fn seal(&self, plain: &str) -> SealedSecret {
        let mut iv = [0u8; 16];
        getrandom::fill(&mut iv).expect("system random source");
        self.seal_with_iv(plain.as_bytes(), iv)
    }

    /// `plain`을 AES-256-CBC(PKCS#7)로 봉한다(QEMU `secret`의 `keyid`·`iv` 꼴).
    pub fn seal_with_iv(&self, plain: &[u8], iv: [u8; 16]) -> SealedSecret {
        let data = Aes256CbcEnc::new(self.as_bytes().into(), &iv.into())
            .encrypt_padded_vec_mut::<Pkcs7>(plain);
        SealedSecret {
            data: STANDARD.encode(data),
            iv: STANDARD.encode(iv),
        }
    }
}

/// 마스터 키로 봉한 문구(base64 암호문과 iv)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedSecret {
    pub data: String,
    pub iv: String,
}

impl SealedSecret {
    /// `-object`·QMP `object-add` 값: `secret,id=<id>,data=…,keyid=master0,iv=…,format=base64`
    pub fn object(&self, id: &str) -> String {
        format!(
            "secret,id={id},data={},keyid={MASTER_SECRET},iv={},format=base64",
            self.data, self.iv
        )
    }
}

/// 디스크 하나의 봉한 문구들([`orbivisor_types::runtime::DiskSecrets`]와 같은 꼴)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SealedDisk {
    pub image: Option<SealedSecret>,
    /// backing 사슬의 층마다(위에서부터)
    pub backing: Vec<Option<SealedSecret>>,
}

/// 켤 때 QEMU에 넘기는 비밀: 마스터 키 파일과 디스크마다(디스크 순서) 봉한 문구
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSecrets {
    pub master_file: PathBuf,
    pub disks: Vec<SealedDisk>,
}

impl LaunchSecrets {
    /// 디스크들의 문구를 `master`로 봉한다. 암호화된 층이 없으면 None(명령줄이 지금과 같다).
    pub fn seal(master: &MasterKey, master_file: PathBuf, disks: &[RuntimeDisk]) -> Option<Self> {
        if !disks.iter().any(|d| d.secrets.any()) {
            return None;
        }
        let seal = |s: &Option<orbivisor_types::disk_key::DiskSecret>| {
            s.as_ref().map(|s| master.seal(s.expose()))
        };
        Some(Self {
            master_file,
            disks: disks
                .iter()
                .map(|d| SealedDisk {
                    image: seal(&d.secrets.image),
                    backing: d.secrets.backing.iter().map(seal).collect(),
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockDecryptMut;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn seal_matches_the_nist_cbc_vector_and_opens_again() {
        // NIST SP 800-38A F.2.5 CBC-AES256.Encrypt 첫 블록(그 뒤는 PKCS#7 채움 블록)
        let key: [u8; 32] =
            unhex("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4")
                .try_into()
                .unwrap();
        let iv: [u8; 16] = unhex("000102030405060708090a0b0c0d0e0f")
            .try_into()
            .unwrap();
        let plain = unhex("6bc1bee22e409f96e93d7e117393172a");
        let sealed = MasterKey::from_bytes(key).seal_with_iv(&plain, iv);
        let data = STANDARD.decode(&sealed.data).unwrap();
        assert_eq!(data.len(), 32);
        assert_eq!(data[..16], unhex("f58c4c04d6e5f1ba779eabfb5f7bfbd6")[..]);
        assert_eq!(STANDARD.decode(&sealed.iv).unwrap(), iv);
        let opened = cbc::Decryptor::<aes::Aes256>::new(&key.into(), &iv.into())
            .decrypt_padded_vec_mut::<Pkcs7>(&data)
            .unwrap();
        assert_eq!(opened, plain);
    }

    #[test]
    fn seal_uses_a_fresh_iv_and_round_trips_a_passphrase() {
        let master = MasterKey::generate();
        let a = master.seal("c2VjcmV0IHBhc3NwaHJhc2U=");
        let b = master.seal("c2VjcmV0IHBhc3NwaHJhc2U=");
        assert_ne!(a.iv, b.iv);
        assert!(!a.data.contains("c2VjcmV0"));
        let iv: [u8; 16] = STANDARD.decode(&a.iv).unwrap().try_into().unwrap();
        let opened = cbc::Decryptor::<aes::Aes256>::new(master.as_bytes().into(), &iv.into())
            .decrypt_padded_vec_mut::<Pkcs7>(&STANDARD.decode(&a.data).unwrap())
            .unwrap();
        assert_eq!(opened, b"c2VjcmV0IHBhc3NwaHJhc2U=");
        assert_eq!(format!("{master:?}"), "MasterKey(<redacted>)");
        assert_eq!(
            a.object("disk0-sec"),
            format!(
                "secret,id=disk0-sec,data={},keyid=master0,iv={},format=base64",
                a.data, a.iv
            )
        );
    }
}
