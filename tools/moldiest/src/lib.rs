use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug)]
struct SelfHeader {
    magic: u32,
    header_ver: u32,
    flags: u16,
    kind: u16,
    meta: u32,
    header_size: u64,
    encrypted_size: u64,
    unknown: u64,
    app_info: u64,
    elf: u64,
    phdr: u64,
    shdr: u64,
    phdr_offsets: u64,
    sce_version: u64,
    digest: u64,
    digest_size: u64,
}

impl SelfHeader {
    const SIZE: usize = 104;

    fn pack(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.magic.to_be_bytes());
        out.extend_from_slice(&self.header_ver.to_be_bytes());
        out.extend_from_slice(&self.flags.to_be_bytes());
        out.extend_from_slice(&self.kind.to_be_bytes());
        out.extend_from_slice(&self.meta.to_be_bytes());
        out.extend_from_slice(&self.header_size.to_be_bytes());
        out.extend_from_slice(&self.encrypted_size.to_be_bytes());
        out.extend_from_slice(&self.unknown.to_be_bytes());
        out.extend_from_slice(&self.app_info.to_be_bytes());
        out.extend_from_slice(&self.elf.to_be_bytes());
        out.extend_from_slice(&self.phdr.to_be_bytes());
        out.extend_from_slice(&self.shdr.to_be_bytes());
        out.extend_from_slice(&self.phdr_offsets.to_be_bytes());
        out.extend_from_slice(&self.sce_version.to_be_bytes());
        out.extend_from_slice(&self.digest.to_be_bytes());
        out.extend_from_slice(&self.digest_size.to_be_bytes());
    }
}

#[derive(Clone, Copy, Debug)]
struct AppInfo {
    authid: u64,
    unknown: u32,
    app_type: u32,
    app_version: u64,
}

impl AppInfo {
    const SIZE: usize = 24;

    fn pack(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.authid.to_be_bytes());
        out.extend_from_slice(&self.unknown.to_be_bytes());
        out.extend_from_slice(&self.app_type.to_be_bytes());
        out.extend_from_slice(&self.app_version.to_be_bytes());
    }
}

#[derive(Clone, Copy, Debug)]
struct PhdrOffset {
    offset: u64,
    size: u64,
    unk1: u32,
    unk2: u32,
    unk3: u32,
    unk4: u32,
}

impl PhdrOffset {
    const SIZE: usize = 32;

    fn pack(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.offset.to_be_bytes());
        out.extend_from_slice(&self.size.to_be_bytes());
        out.extend_from_slice(&self.unk1.to_be_bytes());
        out.extend_from_slice(&self.unk2.to_be_bytes());
        out.extend_from_slice(&self.unk3.to_be_bytes());
        out.extend_from_slice(&self.unk4.to_be_bytes());
    }
}

#[derive(Clone, Copy, Debug)]
struct SceVersionInfo {
    subheader_type: u32,
    present: u32,
    size: u32,
    unknown: u32,
}

impl SceVersionInfo {
    const SIZE: usize = 16;

    fn pack(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.subheader_type.to_be_bytes());
        out.extend_from_slice(&self.present.to_be_bytes());
        out.extend_from_slice(&self.size.to_be_bytes());
        out.extend_from_slice(&self.unknown.to_be_bytes());
    }
}

#[derive(Clone, Copy, Debug)]
struct ControlInfoFlags {
    kind: u32,
    size: u32,
    next: u64,
    flags: [u8; 0x20],
}

impl ControlInfoFlags {
    const SIZE: usize = 0x30;

    fn pack(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.kind.to_be_bytes());
        out.extend_from_slice(&self.size.to_be_bytes());
        out.extend_from_slice(&self.next.to_be_bytes());
        out.extend_from_slice(&self.flags);
    }
}

#[derive(Clone, Copy, Debug)]
struct ControlInfoDigest {
    kind: u32,
    size: u32,
    next: u64,
    magic_bits: [u8; 0x14],
    digest: [u8; 0x14],
    padding: [u8; 0x08],
}

impl ControlInfoDigest {
    const SIZE: usize = 0x40;

    fn pack(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.kind.to_be_bytes());
        out.extend_from_slice(&self.size.to_be_bytes());
        out.extend_from_slice(&self.next.to_be_bytes());
        out.extend_from_slice(&self.magic_bits);
        out.extend_from_slice(&self.digest);
        out.extend_from_slice(&self.padding);
    }
}

#[derive(Clone, Copy, Debug)]
struct Elf64Ehdr {
    ident: [u8; 16],
    kind: u16,
    machine: u16,
    version: u32,
    entry: u64,
    phoff: u64,
    shoff: u64,
    flags: u32,
    ehsize: u16,
    phentsize: u16,
    phnum: u16,
    shentsize: u16,
    shnum: u16,
    shstrndx: u16,
}

impl Elf64Ehdr {
    const SIZE: usize = 64;

    fn unpack(data: &[u8]) -> Result<Self, String> {
        if data.len() < Self::SIZE {
            return Err(format!("ELF header too short ({} < {})", data.len(), Self::SIZE));
        }
        if &data[0..4] != b"\x7fELF" {
            return Err("Not an ELF file (missing 0x7fELF magic)".to_string());
        }
        let mut ident = [0u8; 16];
        ident.copy_from_slice(&data[0..16]);

        Ok(Self {
            ident,
            kind: read_be_u16(data, 16),
            machine: read_be_u16(data, 18),
            version: read_be_u32(data, 20),
            entry: read_be_u64(data, 24),
            phoff: read_be_u64(data, 32),
            shoff: read_be_u64(data, 40),
            flags: read_be_u32(data, 48),
            ehsize: read_be_u16(data, 52),
            phentsize: read_be_u16(data, 54),
            phnum: read_be_u16(data, 56),
            shentsize: read_be_u16(data, 58),
            shnum: read_be_u16(data, 60),
            shstrndx: read_be_u16(data, 62),
        })
    }

    fn pack(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.ident);
        out.extend_from_slice(&self.kind.to_be_bytes());
        out.extend_from_slice(&self.machine.to_be_bytes());
        out.extend_from_slice(&self.version.to_be_bytes());
        out.extend_from_slice(&self.entry.to_be_bytes());
        out.extend_from_slice(&self.phoff.to_be_bytes());
        out.extend_from_slice(&self.shoff.to_be_bytes());
        out.extend_from_slice(&self.flags.to_be_bytes());
        out.extend_from_slice(&self.ehsize.to_be_bytes());
        out.extend_from_slice(&self.phentsize.to_be_bytes());
        out.extend_from_slice(&self.phnum.to_be_bytes());
        out.extend_from_slice(&self.shentsize.to_be_bytes());
        out.extend_from_slice(&self.shnum.to_be_bytes());
        out.extend_from_slice(&self.shstrndx.to_be_bytes());
    }
}

#[derive(Clone, Copy, Debug)]
struct Elf64Phdr {
    kind: u32,
    flags: u32,
    offset: u64,
    vaddr: u64,
    paddr: u64,
    filesz: u64,
    memsz: u64,
    align: u64,
}

impl Elf64Phdr {
    const SIZE: usize = 56;

    fn unpack(data: &[u8], off: usize) -> Result<Self, String> {
        if off + Self::SIZE > data.len() {
            return Err(format!("ELF program header out of bounds at {off}"));
        }
        let s = &data[off..off + Self::SIZE];
        Ok(Self {
            kind: read_be_u32(s, 0),
            flags: read_be_u32(s, 4),
            offset: read_be_u64(s, 8),
            vaddr: read_be_u64(s, 16),
            paddr: read_be_u64(s, 24),
            filesz: read_be_u64(s, 32),
            memsz: read_be_u64(s, 40),
            align: read_be_u64(s, 48),
        })
    }

    fn pack(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.kind.to_be_bytes());
        out.extend_from_slice(&self.flags.to_be_bytes());
        out.extend_from_slice(&self.offset.to_be_bytes());
        out.extend_from_slice(&self.vaddr.to_be_bytes());
        out.extend_from_slice(&self.paddr.to_be_bytes());
        out.extend_from_slice(&self.filesz.to_be_bytes());
        out.extend_from_slice(&self.memsz.to_be_bytes());
        out.extend_from_slice(&self.align.to_be_bytes());
    }
}

fn read_be_u16(b: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([b[off], b[off + 1]])
}

fn read_be_u32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn read_be_u64(b: &[u8], off: usize) -> u64 {
    u64::from_be_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

/// Standard power-of-two round-up alignment.
fn align_to(address: u64, alignment: u64) -> u64 {
    let rem = address % alignment;
    if rem == 0 {
        address
    } else {
        address + (alignment - rem)
    }
}

fn pad_to(out: &mut Vec<u8>, target_len: usize) {
    if out.len() < target_len {
        out.resize(target_len, 0);
    }
}

/// Pure-Rust SHA-1 (FIPS 180-4) for the SELF ELF digest control info.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = read_be_u32(chunk, i * 4);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

pub fn create_fself_bytes(elf: &[u8]) -> Result<Vec<u8>, String> {
    let ehdr = Elf64Ehdr::unpack(elf)?;
    let mut phdrs = Vec::with_capacity(ehdr.phnum as usize);
    let mut offset = ehdr.phoff as usize;
    for _ in 0..ehdr.phnum {
        phdrs.push(Elf64Phdr::unpack(elf, offset)?);
        offset += Elf64Phdr::SIZE;
    }

    let app_info_off = align_to(SelfHeader::SIZE as u64, 0x10);
    let elf_hdr_off = align_to(app_info_off + AppInfo::SIZE as u64, 0x10);
    let phdr_off = elf_hdr_off + Elf64Ehdr::SIZE as u64;
    let phdr_offsets_off = align_to(phdr_off + (Elf64Phdr::SIZE * phdrs.len()) as u64, 0x10);
    let sce_version_off = align_to(phdr_offsets_off + (PhdrOffset::SIZE * phdrs.len()) as u64, 0x10);
    let digest_off = sce_version_off + SceVersionInfo::SIZE as u64;
    let digest_size = (ControlInfoFlags::SIZE + ControlInfoDigest::SIZE) as u64; // 0x70
    let meta_abs = digest_off + digest_size;

    // Reserve standard metadata + signature block (0x40 MetaInfo + 0x20 MetaHdr + phnum*0x30 + 0x180 keys/sig)
    // aligned up to 0x80, matching Sony make_fself's headerSize layout.
    let meta_block_min = 0x40u64 + 0x20 + (phdrs.len() as u64) * 0x30 + 0x180;
    let elf_offset = align_to(meta_abs + meta_block_min, 0x80);

    let header = SelfHeader {
        magic: 0x5343_4500,
        header_ver: 2,
        flags: 0x8000,
        kind: 1,
        meta: (meta_abs - 0x20) as u32,
        header_size: elf_offset,
        encrypted_size: elf.len() as u64,
        unknown: 3,
        app_info: app_info_off,
        elf: elf_hdr_off,
        phdr: phdr_off,
        shdr: if ehdr.shoff != 0 { elf_offset + ehdr.shoff } else { 0 },
        phdr_offsets: phdr_offsets_off,
        sce_version: sce_version_off,
        digest: digest_off,
        digest_size,
    };

    let app_info = AppInfo {
        authid: 0x1010_0000_0100_0003,
        unknown: 0x0100_0002,
        app_type: 0x4,
        app_version: 0x0001_0000_0000_0000,
    };

    let sce_version = SceVersionInfo {
        subheader_type: 1,
        present: 0,
        size: SceVersionInfo::SIZE as u32,
        unknown: 0,
    };

    let ctrl_flags = ControlInfoFlags {
        kind: 1,
        size: ControlInfoFlags::SIZE as u32,
        next: 1,
        flags: [0u8; 0x20],
    };

    let ctrl_digest = ControlInfoDigest {
        kind: 2,
        size: ControlInfoDigest::SIZE as u32,
        next: 0,
        magic_bits: [
            0x62, 0x7c, 0xb1, 0x80, 0x8a, 0xb9, 0x38, 0xe3, 0x2c, 0x8c,
            0x09, 0x17, 0x08, 0x72, 0x6a, 0x57, 0x9e, 0x25, 0x86, 0xe4,
        ],
        digest: sha1(elf),
        padding: [0u8; 0x08],
    };

    let mut phdr_offsets = Vec::with_capacity(phdrs.len());
    for p in &phdrs {
        phdr_offsets.push(PhdrOffset {
            offset: p.offset + elf_offset,
            size: p.filesz,
            unk1: 1,
            unk2: 0,
            unk3: 0,
            unk4: if p.kind == 1 { 2 } else { 0 },
        });
    }

    let mut out = Vec::with_capacity(elf_offset as usize + elf.len());
    header.pack(&mut out);
    pad_to(&mut out, app_info_off as usize);
    app_info.pack(&mut out);
    pad_to(&mut out, elf_hdr_off as usize);
    ehdr.pack(&mut out);
    for p in &phdrs {
        p.pack(&mut out);
    }
    pad_to(&mut out, phdr_offsets_off as usize);
    for po in &phdr_offsets {
        po.pack(&mut out);
    }
    pad_to(&mut out, sce_version_off as usize);
    sce_version.pack(&mut out);
    ctrl_flags.pack(&mut out);
    ctrl_digest.pack(&mut out);
    pad_to(&mut out, elf_offset as usize);
    out.extend_from_slice(elf);

    Ok(out)
}

pub fn create_fself(input: &Path, output: &Path) -> io::Result<()> {
    let elf = fs::read(input)?;
    let fself = create_fself_bytes(&elf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    fs::write(output, fself)
}

pub fn default_output_path(input: &Path) -> PathBuf {
    input.with_file_name("EBOOT.BIN")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_standard_test_vector() {
        let digest = sha1(b"abc");
        assert_eq!(
            digest,
            [
                0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e,
                0x25, 0x71, 0x78, 0x50, 0xc2, 0x6c, 0x9c, 0xd0, 0xd8, 0x9d,
            ]
        );
    }

    #[test]
    fn builds_valid_fself_from_minimal_elf64() {
        // Minimal ELF64 BE with 4 program headers (matching real PS3 ELF layout).
        let mut elf = vec![0u8; 512];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2; // 64-bit
        elf[5] = 2; // big-endian
        elf[6] = 1;
        elf[16..18].copy_from_slice(&2u16.to_be_bytes());
        elf[18..20].copy_from_slice(&21u16.to_be_bytes());
        elf[20..24].copy_from_slice(&1u32.to_be_bytes());
        elf[32..40].copy_from_slice(&64u64.to_be_bytes()); // e_phoff = 64
        elf[52..54].copy_from_slice(&64u16.to_be_bytes());
        elf[54..56].copy_from_slice(&56u16.to_be_bytes());
        elf[56..58].copy_from_slice(&4u16.to_be_bytes()); // e_phnum = 4
        // phdr[0]: PT_LOAD
        elf[64..68].copy_from_slice(&1u32.to_be_bytes());
        elf[96..104].copy_from_slice(&512u64.to_be_bytes());

        let out = create_fself_bytes(&elf).expect("should pack fself");
        assert_eq!(&out[0..4], b"SCE\0");
        assert_eq!(read_be_u32(&out, 12), 0x290); // meta
        assert_eq!(read_be_u64(&out, 16), 0x580); // headerSize
        assert_eq!(read_be_u64(&out, 72), 0x1b0); // phdrOffsets
        assert_eq!(read_be_u64(&out, 80), 0x230); // sceversion
        assert_eq!(read_be_u64(&out, 88), 0x240); // digest
        assert_eq!(read_be_u64(&out, 96), 0x70);  // digestSize
        assert_eq!(out.len(), 0x580 + elf.len());
        assert_eq!(&out[0x580..], elf.as_slice());
        // Verify SHA-1 digest embedded in ControlInfo type=2
        let expected_sha1 = sha1(&elf);
        assert_eq!(&out[0x240 + 0x30 + 16 + 20..0x240 + 0x30 + 16 + 40], &expected_sha1);
    }

    #[test]
    fn default_output_uses_input_parent_dir() {
        assert_eq!(
            default_output_path(Path::new("/tmp/foo/bar/EBOOT.ELF")),
            PathBuf::from("/tmp/foo/bar/EBOOT.BIN")
        );
        assert_eq!(
            default_output_path(Path::new("EBOOT.ELF")),
            PathBuf::from("EBOOT.BIN")
        );
    }
}
