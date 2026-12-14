//! 기밀 VM의 예상 launch measurement(계획 106 §5.2) — 순수 함수.
//!
//! - SEV-SNP [`snp_launch_digest`]: OVMF 끝의 GUID 표(SEV 메타데이터·SEV-ES reset block)를 읽어 펌웨어 페이지 → 메타데이터
//!   섹션 → vCPU마다 VMSA 페이지 차례로 SNP `PAGE_INFO`(SNP ABI 8.17.2) 해시를 잇는다. virtee/IBM `sev-snp-measure`의
//!   QEMU 셈(`--mode snp`, 커널 해시 없음)과 같다.
//! - TDX [`tdx_mrtd`]: TDVF 메타데이터("TDVF" 표)의 섹션마다 4 KiB 페이지씩 `MEM.PAGE.ADD`와(`MR_EXTEND` 속성이면) 그 페이지의
//!   `MR.EXTEND`(256바이트마다)를 SHA-384로 잇는다 — QEMU 9+·KVM `KVM_TDX_INIT_MEM_REGION`의 페이지마다 한 번에 하는 차례.
//!
//! 기댓값은 참조 도구로 뽑아 시험에 박았다(시험 주석) — 실기 검증 전에는 "계산값"이다(설계 §10.2).

use sha2::{Digest, Sha384};
use thiserror::Error;

/// SNP 게스트 정책(설계 §4, SMT 허용·예약 비트 17, DEBUG·MIGRATE_MA 끔)
pub const SNP_POLICY: u64 = 0x30000;

/// SNP VMSA의 `sev_features`(SNPActive). QEMU 10.x 기본이라고 본다(설계 §10.3-11).
pub const SNP_GUEST_FEATURES: u64 = 0x1;

const PAGE: usize = 4096;

/// 펌웨어 표를 읽지 못함
#[derive(Debug, Error, PartialEq, Eq)]
#[error("cannot measure the firmware: {0}")]
pub struct MeasureError(pub String);

fn bad(msg: impl Into<String>) -> MeasureError {
    MeasureError(msg.into())
}

/// CPUID(1).EAX(AMD CPUID 명세 #25481 Fn0000_0001_EAX): family·model·stepping으로 만든 서명
pub fn cpu_sig(family: u32, model: u32, stepping: u32) -> u32 {
    let (family_low, family_high) = if family > 0xf {
        (0xf, (family - 0xf) & 0xff)
    } else {
        (family, 0)
    };
    (family_high << 20)
        | (((model >> 4) & 0xf) << 16)
        | (family_low << 8)
        | ((model & 0xf) << 4)
        | (stepping & 0xf)
}

/// GUID 문자열의 디스크 꼴(앞 세 묶음은 리틀 엔디언)
const fn guid(s: &str) -> [u8; 16] {
    let b = s.as_bytes();
    let mut hex = [0u8; 16];
    let mut i = 0;
    let mut n = 0;
    while i < b.len() {
        let c = b[i];
        if c != b'-' {
            let v = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                _ => c - b'A' + 10,
            };
            hex[n / 2] |= if n % 2 == 0 { v << 4 } else { v };
            n += 1;
        }
        i += 1;
    }
    [
        hex[3], hex[2], hex[1], hex[0], hex[5], hex[4], hex[7], hex[6], hex[8], hex[9], hex[10],
        hex[11], hex[12], hex[13], hex[14], hex[15],
    ]
}

/// OVMF 표 꼬리(펌웨어 끝 32바이트 앞)
pub const TABLE_FOOTER_GUID: [u8; 16] = guid("96b582de-1fb2-45f7-baea-a366c55a082d");
/// SEV-ES AP reset 주소
pub const SEV_ES_RESET_BLOCK_GUID: [u8; 16] = guid("00f771de-1a7e-4fcb-890e-68c77e2fb44e");
/// SEV 메타데이터("ASEV") 자리
pub const SEV_METADATA_GUID: [u8; 16] = guid("dc886566-984a-4798-a75e-5585a7bf67cc");
/// TDVF 메타데이터("TDVF") 자리
pub const TDX_METADATA_GUID: [u8; 16] = guid("e47a6535-984a-4798-865e-4685a7bf8ec2");

fn u16_at(d: &[u8], at: usize) -> Result<u16, MeasureError> {
    d.get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| bad("table is outside the image"))
}

fn u32_at(d: &[u8], at: usize) -> Result<u32, MeasureError> {
    d.get(at..at + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| bad("table is outside the image"))
}

fn u64_at(d: &[u8], at: usize) -> Result<u64, MeasureError> {
    d.get(at..at + 8)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| bad("table is outside the image"))
}

/// OVMF GUID 표의 항목(GUID, 값). 끝에서 앞으로 읽는다: 항목은 `값 ‖ 크기(u16, 머리 포함) ‖ GUID`.
/// GUID 표 항목(GUID, 값)
type TableEntry<'a> = ([u8; 16], &'a [u8]);

fn footer_table(fw: &[u8]) -> Result<Vec<TableEntry<'_>>, MeasureError> {
    const HEAD: usize = 18;
    let footer = fw
        .len()
        .checked_sub(32 + HEAD)
        .ok_or_else(|| bad("the image is too small"))?;
    if fw[footer + 2..footer + HEAD] != TABLE_FOOTER_GUID {
        return Err(bad("no OVMF GUID table"));
    }
    let size = usize::from(u16_at(fw, footer)?);
    let table_len = size
        .checked_sub(HEAD)
        .filter(|&n| n <= footer)
        .ok_or_else(|| bad("bad GUID table size"))?;
    let mut table = &fw[footer - table_len..footer];
    let mut entries = Vec::new();
    while table.len() >= HEAD {
        let at = table.len() - HEAD;
        let len = usize::from(u16_at(table, at)?);
        if len < HEAD || len > table.len() {
            return Err(bad("bad GUID table entry size"));
        }
        let id: [u8; 16] = table[at + 2..].try_into().unwrap();
        entries.push((id, &table[table.len() - len..at]));
        table = &table[..table.len() - len];
    }
    Ok(entries)
}

fn table_u32(entries: &[TableEntry<'_>], id: [u8; 16], what: &str) -> Result<u32, MeasureError> {
    let (_, value) = entries
        .iter()
        .find(|(g, _)| *g == id)
        .ok_or_else(|| bad(format!("no {what} in the GUID table")))?;
    u32_at(value, 0)
}

/// SNP 셈의 launch digest(`PAGE_INFO`를 잇는 SHA-384)
struct Gctx([u8; 48]);

impl Gctx {
    const VMSA_GPA: u64 = 0xFFFF_FFFF_F000;

    fn update(&mut self, page_type: u8, gpa: u64, contents: &[u8; 48]) {
        let mut info = [0u8; 0x70];
        info[..48].copy_from_slice(&self.0);
        info[48..96].copy_from_slice(contents);
        info[96..98].copy_from_slice(&0x70u16.to_le_bytes());
        info[98] = page_type;
        // is_imi·vmpl3·vmpl2·vmpl1 권한·예약은 0
        info[104..112].copy_from_slice(&gpa.to_le_bytes());
        self.0 = sha384(&info);
    }

    fn normal_pages(&mut self, gpa: u64, data: &[u8]) {
        for (i, page) in data.chunks(PAGE).enumerate() {
            self.update(0x01, gpa + (i * PAGE) as u64, &sha384(page));
        }
    }

    fn pages(&mut self, page_type: u8, gpa: u64, len: u64) -> Result<(), MeasureError> {
        if !len.is_multiple_of(PAGE as u64) {
            return Err(bad("a SEV metadata section is not page sized"));
        }
        for off in (0..len).step_by(PAGE) {
            self.update(page_type, gpa + off, &[0; 48]);
        }
        Ok(())
    }
}

fn sha384(data: &[u8]) -> [u8; 48] {
    Sha384::digest(data).into()
}

/// SNP 예상 launch measurement: QEMU가 `-bios`로 올린 OVMF(`firmware` 파일 내용, 4 GiB 아래 끝에 놓임), vCPU `vcpus`개,
/// CPUID 서명 `cpu_sig`, [`SNP_GUEST_FEATURES`]. 커널 해시는 없다(섹션은 0 페이지).
pub fn snp_launch_digest(
    firmware: &[u8],
    vcpus: u32,
    cpu_sig: u32,
) -> Result<[u8; 48], MeasureError> {
    if firmware.is_empty()
        || !firmware.len().is_multiple_of(PAGE)
        || firmware.len() as u64 > 1 << 32
    {
        return Err(bad("the image size is not a multiple of 4 KiB"));
    }
    let table = footer_table(firmware)?;
    let reset_eip = table_u32(&table, SEV_ES_RESET_BLOCK_GUID, "SEV-ES reset block")?;
    let meta = firmware
        .len()
        .checked_sub(table_u32(&table, SEV_METADATA_GUID, "SEV metadata")? as usize)
        .ok_or_else(|| bad("the SEV metadata is outside the image"))?;
    if firmware.get(meta..meta + 4) != Some(b"ASEV") || u32_at(firmware, meta + 8)? != 1 {
        return Err(bad("bad SEV metadata header"));
    }
    let count = u32_at(firmware, meta + 12)? as usize;
    let size = u32_at(firmware, meta + 4)? as usize;
    if 16 + count * 12 > size {
        return Err(bad("the SEV metadata is shorter than its sections"));
    }
    let mut ld = Gctx([0; 48]);
    ld.normal_pages((1u64 << 32) - firmware.len() as u64, firmware);
    for i in 0..count {
        let at = meta + 16 + i * 12;
        let gpa = u64::from(u32_at(firmware, at)?);
        let len = u64::from(u32_at(firmware, at + 4)?);
        match u32_at(firmware, at + 8)? {
            // SNP_SEC_MEM·SVSM_CAA·커널 해시(커널 없음)는 0 페이지
            1 | 4 | 0x10 => ld.pages(0x03, gpa, len)?,
            // 비밀 페이지·CPUID 페이지는 한 쪽
            2 => ld.update(0x05, gpa, &[0; 48]),
            3 => ld.update(0x06, gpa, &[0; 48]),
            t => return Err(bad(format!("unknown SEV metadata section type {t}"))),
        }
    }
    if vcpus > 1 && reset_eip == 0 {
        return Err(bad(
            "no SEV-ES reset address for the application processors",
        ));
    }
    let bsp = vmsa(0xffff_fff0, cpu_sig);
    let ap = vmsa(reset_eip, cpu_sig);
    for i in 0..vcpus {
        let page = if i == 0 { &bsp } else { &ap };
        ld.update(0x02, Gctx::VMSA_GPA, &sha384(page));
    }
    Ok(ld.0)
}

/// QEMU가 만드는 처음 VMSA(SEV-ES save area, AMD APM 2권 표 B-4): 리얼 모드, `eip`에서 시작
fn vmsa(eip: u32, cpu_sig: u32) -> Vec<u8> {
    let mut p = vec![0u8; PAGE];
    let mut seg = |at: usize, selector: u16, attrib: u16, base: u64| {
        p[at..at + 2].copy_from_slice(&selector.to_le_bytes());
        p[at + 2..at + 4].copy_from_slice(&attrib.to_le_bytes());
        p[at + 4..at + 8].copy_from_slice(&0xffffu32.to_le_bytes());
        p[at + 8..at + 16].copy_from_slice(&base.to_le_bytes());
    };
    seg(0x00, 0, 0x93, 0); // es
    seg(0x10, 0xf000, 0x9b, u64::from(eip & 0xffff_0000)); // cs
    seg(0x20, 0, 0x93, 0); // ss
    seg(0x30, 0, 0x93, 0); // ds
    seg(0x40, 0, 0x93, 0); // fs
    seg(0x50, 0, 0x93, 0); // gs
    seg(0x60, 0, 0, 0); // gdtr
    seg(0x70, 0, 0x82, 0); // ldtr
    seg(0x80, 0, 0, 0); // idtr
    seg(0x90, 0, 0x8b, 0); // tr
    let mut put =
        |at: usize, v: u64, n: usize| p[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
    put(0xd0, 0x1000, 8); // efer(SVME)
    put(0x148, 0x40, 8); // cr4(MCE)
    put(0x158, 0x10, 8); // cr0
    put(0x160, 0x400, 8); // dr7
    put(0x168, 0xffff_0ff0, 8); // dr6
    put(0x170, 0x2, 8); // rflags
    put(0x178, u64::from(eip & 0xffff), 8); // rip
    put(0x268, 0x0007_0406_0007_0406, 8); // g_pat
    put(0x310, u64::from(cpu_sig), 8); // rdx
    put(0x3b0, SNP_GUEST_FEATURES, 8); // sev_features
    put(0x3e8, 0x1, 8); // xcr0
    put(0x408, 0x1f80, 4); // mxcsr
    put(0x410, 0x37f, 2); // x87 fcw
    p
}

/// TDX 예상 MRTD: TDVF(`firmware` 파일 내용)의 메타데이터 섹션 차례로, 섹션의 페이지마다 `MEM.PAGE.ADD`(`PAGE_AUG` 속성이면
/// 없음)와 `MR_EXTEND` 속성이면 그 페이지의 `MR.EXTEND` 열여섯 번.
pub fn tdx_mrtd(firmware: &[u8]) -> Result<[u8; 48], MeasureError> {
    const MR_EXTEND: u32 = 1;
    const PAGE_AUG: u32 = 2;
    /// 잴 페이지 수 상한(실제 TDVF는 1천 쪽 남짓 — 깨진 표가 끝없이 해시하지 않게)
    const MAX_PAGES: u64 = 0x1_0000;
    let table = footer_table(firmware)?;
    let back = table_u32(&table, TDX_METADATA_GUID, "TDVF metadata")? as usize;
    let meta = firmware
        .len()
        .checked_sub(back)
        .ok_or_else(|| bad("the TDVF metadata is outside the image"))?;
    if firmware.get(meta..meta + 4) != Some(b"TDVF") || u32_at(firmware, meta + 8)? != 1 {
        return Err(bad("bad TDVF metadata header"));
    }
    let count = u32_at(firmware, meta + 12)? as usize;
    if count > 64 {
        return Err(bad("the TDVF metadata has too many sections"));
    }
    let mut h = Sha384::new();
    let mut pages = 0u64;
    for i in 0..count {
        let at = meta + 16 + i * 32;
        let offset = u32_at(firmware, at)? as usize;
        let raw = u32_at(firmware, at + 4)? as u64;
        let gpa = u64_at(firmware, at + 8)?;
        let len = u64_at(firmware, at + 16)?;
        let attrs = u32_at(firmware, at + 28)?;
        if !gpa.is_multiple_of(PAGE as u64) || !len.is_multiple_of(PAGE as u64) || len < raw {
            return Err(bad(format!("bad TDVF section {i}")));
        }
        gpa.checked_add(len)
            .ok_or_else(|| bad(format!("TDVF section {i} wraps")))?;
        pages += len / PAGE as u64;
        if pages > MAX_PAGES {
            return Err(bad("the TDVF metadata measures too many pages"));
        }
        if attrs & MR_EXTEND != 0 && firmware.len() < offset.saturating_add(len as usize) {
            return Err(bad(format!("TDVF section {i} is outside the image")));
        }
        for page in 0..len / PAGE as u64 {
            let page_gpa = gpa + page * PAGE as u64;
            if attrs & PAGE_AUG == 0 {
                let mut buf = [0u8; 128];
                buf[..12].copy_from_slice(b"MEM.PAGE.ADD");
                buf[16..24].copy_from_slice(&page_gpa.to_le_bytes());
                h.update(buf);
            }
            if attrs & MR_EXTEND != 0 {
                for chunk in 0..PAGE / 256 {
                    let mut buf = [0u8; 128];
                    buf[..9].copy_from_slice(b"MR.EXTEND");
                    buf[16..24].copy_from_slice(&(page_gpa + (chunk * 256) as u64).to_le_bytes());
                    h.update(buf);
                    let from = offset + page as usize * PAGE + chunk * 256;
                    h.update(&firmware[from..from + 256]);
                }
            }
        }
    }
    Ok(h.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEN: usize = 16 * PAGE;

    /// 알아보기 쉬운 바이트(페이지마다 해시가 다르게)
    fn filled() -> Vec<u8> {
        (0..LEN).map(|i| (i * 7 % 251) as u8).collect()
    }

    /// 펌웨어 끝 32바이트 앞에 GUID 표를 쓴다(`entries`는 표 앞에서부터, 꼬리 항목은 이 함수가 붙임).
    fn put_table(fw: &mut [u8], entries: &[([u8; 16], Vec<u8>)]) {
        let mut table = Vec::new();
        for (id, value) in entries {
            table.extend_from_slice(value);
            table.extend_from_slice(&((value.len() + 18) as u16).to_le_bytes());
            table.extend_from_slice(id);
        }
        table.extend_from_slice(&((table.len() + 18) as u16).to_le_bytes());
        table.extend_from_slice(&TABLE_FOOTER_GUID);
        let end = fw.len() - 32;
        fw[end - table.len()..end].copy_from_slice(&table);
    }

    /// 합성 OVMF(SNP): 16쪽, SEV 메타데이터(끝에서 0x800)에 섹션 다섯(SNP_SEC_MEM 3쪽·SECRETS·CPUID·커널 해시·SVSM_CAA),
    /// SEV-ES reset 주소 0x0080_8004.
    fn snp_ovmf() -> Vec<u8> {
        let mut fw = filled();
        let meta = LEN - 0x800;
        let sections: [(u32, u32, u32); 5] = [
            (0x80_0000, 0x3000, 1),
            (0x80_3000, 0x1000, 2),
            (0x80_4000, 0x1000, 3),
            (0x80_5000, 0x1000, 0x10),
            (0x80_6000, 0x1000, 4),
        ];
        let mut head = Vec::new();
        head.extend_from_slice(b"ASEV");
        head.extend_from_slice(&((16 + 12 * sections.len()) as u32).to_le_bytes());
        head.extend_from_slice(&1u32.to_le_bytes());
        head.extend_from_slice(&(sections.len() as u32).to_le_bytes());
        for (gpa, size, kind) in sections {
            for v in [gpa, size, kind] {
                head.extend_from_slice(&v.to_le_bytes());
            }
        }
        fw[meta..meta + head.len()].copy_from_slice(&head);
        put_table(
            &mut fw,
            &[
                (
                    SEV_ES_RESET_BLOCK_GUID,
                    0x0080_8004u32.to_le_bytes().to_vec(),
                ),
                (SEV_METADATA_GUID, 0x800u32.to_le_bytes().to_vec()),
            ],
        );
        fw
    }

    /// 합성 TDVF: 16쪽, TDVF 메타데이터(끝에서 0x800)에 섹션 다섯 — CFV(0~2쪽, 재지 않음)·BFV(2~16쪽, `MR_EXTEND`)·TD_HOB
    /// 2쪽·TempMem 3쪽·`PAGE_AUG` TempMem 2쪽(더하지 않음).
    fn tdvf() -> Vec<u8> {
        let mut fw = filled();
        let meta = LEN - 0x800;
        let top = (1u64 << 32) - LEN as u64;
        // (data_offset, raw, gpa, size, type, attributes)
        let sections: [(u32, u32, u64, u64, u32, u32); 5] = [
            (0, 0x2000, top, 0x2000, 1, 0),
            (0x2000, 0xe000, top + 0x2000, 0xe000, 0, 1),
            (0, 0, 0x80_9000, 0x2000, 2, 0),
            (0, 0, 0x80_b000, 0x3000, 3, 0),
            (0, 0, 0x81_0000, 0x2000, 3, 2),
        ];
        let mut head = Vec::new();
        head.extend_from_slice(b"TDVF");
        head.extend_from_slice(&((16 + 32 * sections.len()) as u32).to_le_bytes());
        head.extend_from_slice(&1u32.to_le_bytes());
        head.extend_from_slice(&(sections.len() as u32).to_le_bytes());
        for (offset, raw, gpa, size, kind, attrs) in sections {
            head.extend_from_slice(&offset.to_le_bytes());
            head.extend_from_slice(&raw.to_le_bytes());
            head.extend_from_slice(&gpa.to_le_bytes());
            head.extend_from_slice(&size.to_le_bytes());
            head.extend_from_slice(&kind.to_le_bytes());
            head.extend_from_slice(&attrs.to_le_bytes());
        }
        fw[meta..meta + head.len()].copy_from_slice(&head);
        put_table(
            &mut fw,
            &[(TDX_METADATA_GUID, 0x800u32.to_le_bytes().to_vec())],
        );
        fw
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// 참조 도구에 넣을 합성 펌웨어를 떨군다: `ORBIVISOR_CVM_DUMP=<디렉터리> cargo test -p orbivisor-qemu cvm_measure`.
    #[test]
    fn dump_synthetic_firmware_for_reference_tools() {
        let Some(dir) = std::env::var_os("ORBIVISOR_CVM_DUMP") else {
            return;
        };
        let dir = std::path::Path::new(&dir);
        std::fs::write(dir.join("snp-ovmf.fd"), snp_ovmf()).unwrap();
        std::fs::write(dir.join("tdvf.fd"), tdvf()).unwrap();
    }

    /// 골든 값은 참조 도구로 뽑았다(우리 코드가 아님): 위 dump 시험으로 떨군 `snp-ovmf.fd`(SHA-256 `ca0e2900…c31bc7d0`)에
    /// IBM/virtee `sev-snp-measure` 0.0.13(PyPI, Python 3.14 venv)을 돌림 —
    /// `sev-snp-measure --mode snp --vcpus {1,4} --vcpu-family 25 --vcpu-model 17 --vcpu-stepping 1 --ovmf snp-ovmf.fd`,
    /// `sev-snp-measure --mode snp --vcpus 2 --vcpu-sig 0x00830f10 --ovmf snp-ovmf.fd`(기본 `--vmm-type QEMU`·
    /// `--guest-features 0x1`).
    #[test]
    fn snp_launch_digest_matches_sev_snp_measure() {
        let fw = snp_ovmf();
        let genoa = cpu_sig(25, 17, 1);
        assert_eq!(
            hex(&snp_launch_digest(&fw, 1, genoa).unwrap()),
            "37b9b0e7a1fd77fa894e68fa9b25d85beee877247f3108cbad7905c1caefe3a62931642a0963f783ff1aaf76e190d7df"
        );
        assert_eq!(
            hex(&snp_launch_digest(&fw, 4, genoa).unwrap()),
            "2186f869fed6d030934793a79c8a1a2f2a237afcffd862cf12e84a9d566450a785be11d4aafbf557108f7b16a049a4e8"
        );
        assert_eq!(
            hex(&snp_launch_digest(&fw, 2, 0x0083_0f10).unwrap()),
            "9bda63c174f191c0078c488ca9d92b356f1c53b93692021350c6c93b6cd83e27c964637acc0aaf7b20e12a8534c1494e"
        );
    }

    /// 골든 값은 참조 구현으로 뽑았다(우리 코드가 아님): 위 dump 시험으로 떨군 `tdvf.fd`(SHA-256 `520abb1a…f662b8`)를
    /// Phala/dstack `dstack-mr` 0.6.8(github.com/Dstack-TEE/dstack 3e057829 — 실기 TDX quote로 맞춘 구현)의
    /// `Tdvf::parse(..).mrtd_single_pass()`(QEMU 9+·KVM의 페이지마다 ADD 뒤 EXTEND 차례)에 넣음. 같은 도구의 `mrtd_two_pass`
    /// (QEMU 8.x Intel 트리)는 `1bebb6e8…fab15c`로 다르다 — 우리 셈은 single pass다.
    #[test]
    fn tdx_mrtd_matches_dstack_mr() {
        assert_eq!(
            hex(&tdx_mrtd(&tdvf()).unwrap()),
            "aaf878c4c36bb63b07313ed4213713ee8ff1b5a999cf7b81c8c8b90938750a9567432583a0a64f591f84a2d9e758f8df"
        );
    }

    /// 표가 깨지면 셈하지 않는다(오류 — VM은 measurement 없이 켠다).
    #[test]
    fn broken_tables_are_errors() {
        let genoa = cpu_sig(25, 17, 1);
        // 꼬리 GUID가 없음
        let mut fw = snp_ovmf();
        let end = LEN - 32;
        fw[end - 16..end].fill(0);
        assert_eq!(
            snp_launch_digest(&fw, 1, genoa).unwrap_err(),
            MeasureError("no OVMF GUID table".into())
        );
        assert_eq!(
            tdx_mrtd(&fw).unwrap_err(),
            MeasureError("no OVMF GUID table".into())
        );
        // 4 KiB 배수가 아님·빈 파일
        assert!(snp_launch_digest(&snp_ovmf()[1..], 1, genoa).is_err());
        assert!(snp_launch_digest(&[], 1, genoa).is_err());
        assert!(tdx_mrtd(&[]).is_err());
        // 서로 다른 기술의 펌웨어: SNP 표가 없거나 TDVF 표가 없다.
        assert_eq!(
            snp_launch_digest(&tdvf(), 1, genoa).unwrap_err(),
            MeasureError("no SEV-ES reset block in the GUID table".into())
        );
        assert_eq!(
            tdx_mrtd(&snp_ovmf()).unwrap_err(),
            MeasureError("no TDVF metadata in the GUID table".into())
        );
        // 서명이 틀림
        let mut fw = snp_ovmf();
        fw[LEN - 0x800] = b'X';
        assert_eq!(
            snp_launch_digest(&fw, 1, genoa).unwrap_err(),
            MeasureError("bad SEV metadata header".into())
        );
        let mut fw = tdvf();
        fw[LEN - 0x800] = b'X';
        assert_eq!(
            tdx_mrtd(&fw).unwrap_err(),
            MeasureError("bad TDVF metadata header".into())
        );
        // 모르는 섹션 종류·크기가 페이지가 아님
        let mut fw = snp_ovmf();
        fw[LEN - 0x800 + 16 + 8] = 9;
        assert_eq!(
            snp_launch_digest(&fw, 1, genoa).unwrap_err(),
            MeasureError("unknown SEV metadata section type 9".into())
        );
        // TDVF 섹션이 펌웨어 밖을 잼
        let mut fw = tdvf();
        let bfv = LEN - 0x800 + 16 + 32;
        fw[bfv + 16..bfv + 24].copy_from_slice(&0x2_0000u64.to_le_bytes());
        assert_eq!(
            tdx_mrtd(&fw).unwrap_err(),
            MeasureError("TDVF section 1 is outside the image".into())
        );
        // 섹션 수가 터무니없음
        let mut fw = tdvf();
        fw[LEN - 0x800 + 12..LEN - 0x800 + 16].copy_from_slice(&1000u32.to_le_bytes());
        assert!(tdx_mrtd(&fw).is_err());
    }

    #[test]
    fn cpu_sig_matches_the_cpuid_layout() {
        // EPYC Genoa(family 25 model 17 stepping 1)·Milan(25/1/1)·Rome(23/49/0)
        assert_eq!(cpu_sig(25, 17, 1), 0x00a1_0f11);
        assert_eq!(cpu_sig(25, 1, 1), 0x00a0_0f11);
        assert_eq!(cpu_sig(23, 49, 0), 0x0083_0f10);
        assert_eq!(cpu_sig(6, 143, 8), 0x0008_06f8);
    }
}
